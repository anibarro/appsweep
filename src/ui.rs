use appsweep::apps::{read_app, scan_apps, AppInfo};
use appsweep::env::Env;
use appsweep::leftovers::{find_leftovers, Confidence, Identity, Leftover};
use appsweep::orphans::{find_orphans, OrphanGroup, OrphanReport};
use appsweep::remove::{quit_app, remove_items, Mode, Report};
use appsweep::util::{dir_size, human_size};
use eframe::egui::{self, Color32, RichText};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

enum Msg {
    Apps(Vec<AppInfo>),
    AppLeftovers(u64, Vec<Leftover>),
    AppSize(PathBuf, u64),
    Progress(String),
    Orphans(OrphanReport),
    Query(String, Vec<Leftover>),
    Removed(Report, bool),
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Apps,
    Orphans,
}

struct Pending {
    items: Vec<(PathBuf, u64)>,
    quit_id: Option<String>,
    title: String,
    mode: Mode,
}

pub struct SweepApp {
    env: Env,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    tab: Tab,

    apps: Vec<AppInfo>,
    apps_loading: bool,
    filter: String,
    show_system: bool,
    selected: Option<PathBuf>,
    app_size: HashMap<PathBuf, u64>,
    req: u64,
    rows: Vec<Leftover>,
    rows_loading: bool,

    orphans: Option<OrphanReport>,
    scanning: bool,
    query: String,
    show_guesses: bool,

    checked: HashSet<PathBuf>,
    pending: Option<Pending>,
    removing: bool,
    status: String,
    last_report: Option<Report>,
    icons: HashMap<PathBuf, Option<egui::TextureHandle>>,
}

impl SweepApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_theme(egui::ThemePreference::System);
        let (tx, rx) = channel();
        let mut s = SweepApp {
            env: Env::system(),
            tx,
            rx,
            tab: Tab::Apps,
            apps: vec![],
            apps_loading: false,
            filter: String::new(),
            show_system: false,
            selected: None,
            app_size: HashMap::new(),
            req: 0,
            rows: vec![],
            rows_loading: false,
            orphans: None,
            scanning: false,
            query: String::new(),
            show_guesses: false,
            checked: HashSet::new(),
            pending: None,
            removing: false,
            status: String::new(),
            last_report: None,
            icons: HashMap::new(),
        };
        s.reload_apps(&cc.egui_ctx);
        s
    }

    fn spawn<F: FnOnce(Env, Sender<Msg>) + Send + 'static>(&self, ctx: &egui::Context, f: F) {
        let (env, tx, ctx) = (self.env.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            f(env, tx);
            ctx.request_repaint();
        });
    }

    fn reload_apps(&mut self, ctx: &egui::Context) {
        self.apps_loading = true;
        self.spawn(ctx, |env, tx| {
            let _ = tx.send(Msg::Apps(scan_apps(&env, false)));
        });
    }

    fn select_app(&mut self, ctx: &egui::Context, app: &AppInfo) {
        self.selected = Some(app.path.clone());
        self.rows.clear();
        self.rows_loading = true;
        self.req += 1;
        let (id, app, all) = (self.req, app.clone(), self.apps.clone());
        self.spawn(ctx, move |env, tx| {
            let who = Identity::from_app(&app, &all);
            let _ = tx.send(Msg::AppLeftovers(id, find_leftovers(&env, &who)));
        });
        if !self.app_size.contains_key(&app_path(&self.selected)) {
            let p = app_path(&self.selected);
            self.spawn(ctx, move |_, tx| {
                let _ = tx.send(Msg::AppSize(p.clone(), dir_size(&p)));
            });
        }
    }

    fn drain(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Apps(a) => {
                    self.apps = a;
                    self.apps_loading = false;
                }
                Msg::AppLeftovers(id, rows) => {
                    if id == self.req {
                        for r in &rows {
                            if r.default_selected() {
                                self.checked.insert(r.path.clone());
                            }
                        }
                        self.rows = rows;
                        self.rows_loading = false;
                    }
                }
                Msg::AppSize(p, s) => {
                    self.app_size.insert(p, s);
                }
                Msg::Progress(s) => self.status = s,
                Msg::Orphans(mut rep) => {
                    for g in &rep.groups {
                        for i in &g.items {
                            if i.default_selected() {
                                self.checked.insert(i.path.clone());
                            }
                        }
                    }
                    // Keep any manual search groups the user already ran.
                    if let Some(old) = self.orphans.take() {
                        let mut manual: Vec<_> =
                            old.groups.into_iter().filter(|g| g.key.starts_with("search:")).collect();
                        manual.append(&mut rep.groups);
                        rep.groups = manual;
                    }
                    self.status = format!(
                        "Scan finished: {} possible leftover group(s) ({} installed apps checked).",
                        rep.groups.len(),
                        rep.installed_count
                    );
                    self.orphans = Some(rep);
                    self.scanning = false;
                }
                Msg::Query(q, items) => {
                    for i in &items {
                        if i.default_selected() && i.kind != appsweep::env::Kind::Application {
                            self.checked.insert(i.path.clone());
                        }
                    }
                    let rep = self.orphans.get_or_insert_with(OrphanReport::default);
                    rep.groups.retain(|g| g.key != format!("search:{q}"));
                    let n = items.len();
                    if n == 0 {
                        self.status = format!("Nothing found for “{q}”.");
                    } else {
                        self.status = format!("Found {n} item(s) for “{q}”.");
                        rep.groups.insert(
                            0,
                            OrphanGroup {
                                key: format!("search:{q}"),
                                title: format!("Search: {q}"),
                                confidence: Confidence::High,
                                items,
                            },
                        );
                    }
                    self.scanning = false;
                }
                Msg::Removed(rep, was_app_tab) => {
                    self.removing = false;
                    let gone: HashSet<&PathBuf> = rep.removed.iter().collect();
                    self.rows.retain(|r| !gone.contains(&r.path));
                    if let Some(o) = &mut self.orphans {
                        for g in &mut o.groups {
                            g.items.retain(|i| !gone.contains(&i.path));
                        }
                        o.groups.retain(|g| !g.items.is_empty());
                    }
                    for p in &rep.removed {
                        self.checked.remove(p);
                    }
                    self.status = format!(
                        "Removed {} item(s), freed {}.{}",
                        rep.removed.len(),
                        human_size(rep.freed),
                        if rep.failed.is_empty() { String::new() } else { format!(" {} failed.", rep.failed.len()) }
                    );
                    self.last_report = Some(rep);
                    if was_app_tab {
                        self.selected = None;
                        self.rows.clear();
                    }
                    self.reload_apps(ctx);
                }
            }
        }
    }

    fn icon(&mut self, ctx: &egui::Context, app: &AppInfo) -> Option<egui::TextureHandle> {
        let p = app.icon.clone()?;
        self.icons
            .entry(p.clone())
            .or_insert_with(|| {
                let img = load_icns(&p)?;
                Some(ctx.load_texture(p.to_string_lossy(), img, egui::TextureOptions::LINEAR))
            })
            .clone()
    }

    fn selected_app(&self) -> Option<AppInfo> {
        let p = self.selected.as_ref()?;
        self.apps.iter().find(|a| &a.path == p).cloned()
    }

    fn ask_remove(&mut self, items: Vec<(PathBuf, u64)>, quit_id: Option<String>, title: String) {
        if items.is_empty() {
            return;
        }
        self.pending = Some(Pending { items, quit_id, title, mode: Mode::Trash });
    }

    // ───────────────────────── UI pieces ─────────────────────────

    fn apps_tab(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        egui::Panel::left("apps").default_size(290.0).show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter applications…").desired_width(170.0));
                if ui.button("Open…").on_hover_text("Choose an .app anywhere on disk").clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .set_directory("/Applications")
                        .add_filter("Application", &["app"])
                        .pick_file()
                    {
                        self.open_app_path(ctx, &p);
                    }
                }
            });
            ui.checkbox(&mut self.show_system, "Show built-in macOS apps");
            ui.separator();
            if self.apps_loading && self.apps.is_empty() {
                ui.spinner();
            }
            let f = self.filter.to_lowercase();
            let list: Vec<AppInfo> = self
                .apps
                .iter()
                .filter(|a| f.is_empty() || a.name.to_lowercase().contains(&f))
                .filter(|a| self.show_system || !a.system)
                .cloned()
                .collect();
            egui::ScrollArea::vertical().auto_shrink([false; 2]).show_rows(ui, 34.0, list.len(), |ui, range| {
                for app in &list[range] {
                    let is_sel = self.selected.as_ref() == Some(&app.path);
                    let tex = self.icon(ctx, app);
                    let resp = ui
                        .horizontal(|ui| {
                            ui.set_height(30.0);
                            match &tex {
                                Some(t) => {
                                    ui.add(egui::Image::new(t).fit_to_exact_size(egui::vec2(26.0, 26.0)));
                                }
                                None => placeholder_icon(ui, &app.name, 26.0),
                            }
                            ui.selectable_label(is_sel, &app.name)
                        })
                        .inner;
                    if resp.clicked() {
                        self.select_app(ctx, app);
                    }
                }
            });
        });

        egui::CentralPanel::default().show(ui, |ui| {
            let Some(app) = self.selected_app() else {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() / 3.0);
                    ui.heading("Drop an application here");
                    ui.label("…or pick one from the list. AppSweep will find everything it left on your Mac.");
                });
                return;
            };
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                match self.icon(ctx, &app) {
                    Some(t) => {
                        ui.add(egui::Image::new(&t).fit_to_exact_size(egui::vec2(56.0, 56.0)));
                    }
                    None => placeholder_icon(ui, &app.name, 56.0),
                }
                ui.vertical(|ui| {
                    ui.heading(&app.name);
                    ui.label(
                        RichText::new(format!(
                            "{}  ·  {}{}",
                            app.bundle_id.as_deref().unwrap_or("no bundle id"),
                            app.version.as_deref().map(|v| format!("v{v}")).unwrap_or_default(),
                            if app.mas { "  ·  Mac App Store" } else { "" },
                        ))
                        .weak(),
                    );
                    ui.label(RichText::new(app.path.display().to_string()).weak().small());
                });
            });
            ui.separator();
            if self.rows_loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Looking for files…");
                });
                return;
            }
            let rows = self.rows.clone();
            self.results_table(ui, &rows);
            ui.add_space(6.0);
            let sel: Vec<(PathBuf, u64)> = rows
                .iter()
                .filter(|r| self.checked.contains(&r.path))
                .map(|r| (r.path.clone(), r.size))
                .collect();
            let total: u64 = sel.iter().map(|s| s.1).sum();
            ui.horizontal(|ui| {
                let label = format!("Remove {} selected ({})…", sel.len(), human_size(total));
                if ui
                    .add_enabled(!sel.is_empty() && !self.removing, egui::Button::new(RichText::new(label).strong()))
                    .clicked()
                {
                    self.ask_remove(sel, app.bundle_id.clone(), format!("Uninstall {}", app.name));
                }
                if ui.button("Select all").clicked() {
                    self.checked.extend(rows.iter().map(|r| r.path.clone()));
                }
                if ui.button("Select none").clicked() {
                    for r in &rows {
                        self.checked.remove(&r.path);
                    }
                }
            });
        });
    }

    fn results_table(&mut self, ui: &mut egui::Ui, rows: &[Leftover]) {
        egui::ScrollArea::both().id_salt("rows").auto_shrink([false; 2]).max_height(ui.available_height() - 40.0).show(ui, |ui| {
            egui::Grid::new("grid").num_columns(5).striped(true).spacing([10.0, 6.0]).show(ui, |ui| {
                for h in ["", "Type", "Size", "Match", "Location"] {
                    ui.label(RichText::new(h).strong());
                }
                ui.end_row();
                for r in rows {
                    self.result_row(ui, r);
                    ui.end_row();
                }
            });
        });
    }

    fn result_row(&mut self, ui: &mut egui::Ui, r: &Leftover) {
        let mut on = self.checked.contains(&r.path);
        if ui.checkbox(&mut on, "").changed() {
            if on { self.checked.insert(r.path.clone()); } else { self.checked.remove(&r.path); }
        }
        ui.label(r.kind.label());
        ui.label(human_size(r.size));
        let (txt, col) = match r.confidence {
            Confidence::High => ("certain", Color32::from_rgb(60, 160, 90)),
            Confidence::Medium => ("likely", Color32::from_rgb(200, 150, 40)),
            Confidence::Low => ("possible", Color32::from_rgb(190, 90, 70)),
        };
        ui.label(RichText::new(txt).color(col)).on_hover_text(&r.reason);
        let resp = ui
            .add(
                egui::Label::new(RichText::new(pretty_path(&r.path)).monospace())
                    .wrap_mode(egui::TextWrapMode::Extend)
                    .sense(egui::Sense::click()),
            )
            .on_hover_text(format!("{}\n\nClick to reveal in Finder", r.path.display()));
        if resp.clicked() {
            reveal(&r.path);
        }
    }

    fn orphans_tab(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        egui::CentralPanel::default().show(ui, |ui| {
            ui.add_space(6.0);
            ui.heading("Leftovers of apps you already removed");
            ui.label("AppSweep compares your Library folders with the apps installed now and lists what nothing owns anymore. Review before deleting.");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!self.scanning, egui::Button::new("Scan for orphaned files")).clicked() {
                    self.scanning = true;
                    self.status = "Scanning…".into();
                    self.spawn(ctx, |env, tx| {
                        let tx2 = tx.clone();
                        let rep = find_orphans(&env, |m| {
                            let _ = tx2.send(Msg::Progress(m.to_string()));
                        });
                        let _ = tx.send(Msg::Orphans(rep));
                    });
                }
                if self.scanning {
                    ui.spinner();
                }
                ui.separator();
                ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("App name or bundle id, e.g. Slack or com.tinyspeck.slackmacgap").desired_width(380.0));
                let q = self.query.trim().to_string();
                if ui.add_enabled(!q.is_empty() && !self.scanning, egui::Button::new("Find its leftovers")).clicked() {
                    self.scanning = true;
                    let apps = self.apps.clone();
                    self.spawn(ctx, move |env, tx| {
                        let who = Identity::from_query(&q, &apps);
                        let _ = tx.send(Msg::Query(q, find_leftovers(&env, &who)));
                    });
                }
            });
            ui.checkbox(&mut self.show_guesses, "Also show weaker guesses (folder-name matches, vendors still installed)");

            let Some(rep) = self.orphans.as_ref() else {
                return;
            };
            if !rep.unreadable.is_empty() {
                ui.colored_label(Color32::from_rgb(200, 150, 40), format!("{} folder(s) could not be read – grant Full Disk Access for a complete scan.", rep.unreadable.len()));
                if ui.link("Open Full Disk Access settings").clicked() {
                    let _ = std::process::Command::new("open")
                        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
                        .spawn();
                }
            }
            ui.separator();

            let groups: Vec<OrphanGroup> = rep
                .groups
                .iter()
                .map(|g| {
                    let mut g = g.clone();
                    if !self.show_guesses && !g.key.starts_with("search:") {
                        g.items.retain(|i| i.confidence > Confidence::Low);
                    }
                    g
                })
                .filter(|g| !g.items.is_empty())
                .collect();

            let all: Vec<&Leftover> = groups.iter().flat_map(|g| g.items.iter()).collect();
            let sel: Vec<(PathBuf, u64)> = all
                .iter()
                .filter(|i| self.checked.contains(&i.path))
                .map(|i| (i.path.clone(), i.size))
                .collect();
            let total: u64 = sel.iter().map(|s| s.1).sum();

            egui::ScrollArea::both().id_salt("orph").auto_shrink([false; 2]).max_height(ui.available_height() - 40.0).show(ui, |ui| {
                if groups.is_empty() {
                    ui.label("Nothing to show.");
                }
                for g in &groups {
                    let size: u64 = g.items.iter().map(|i| i.size).sum();
                    let n_sel = g.items.iter().filter(|i| self.checked.contains(&i.path)).count();
                    let mut all_on = n_sel == g.items.len();
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut all_on, "").changed() {
                            for i in &g.items {
                                if all_on { self.checked.insert(i.path.clone()); } else { self.checked.remove(&i.path); }
                            }
                        }
                        egui::CollapsingHeader::new(
                            RichText::new(format!("{}   —   {} item(s), {}", g.title, g.items.len(), human_size(size))).strong(),
                        )
                        .id_salt(&g.key)
                        .show(ui, |ui| {
                            egui::Grid::new(format!("g-{}", g.key)).num_columns(5).striped(true).spacing([10.0, 6.0]).show(ui, |ui| {
                                for r in &g.items {
                                    self.result_row(ui, r);
                                    ui.end_row();
                                }
                            });
                        });
                    });
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let label = format!("Remove {} selected ({})…", sel.len(), human_size(total));
                if ui.add_enabled(!sel.is_empty() && !self.removing, egui::Button::new(RichText::new(label).strong())).clicked() {
                    self.ask_remove(sel, None, "Remove leftovers".into());
                }
                if ui.button("Select none").clicked() {
                    for i in &all {
                        self.checked.remove(&i.path);
                    }
                }
            });
        });
    }

    fn confirm_window(&mut self, ctx: &egui::Context) {
        let Some(p) = &mut self.pending else { return };
        let mut action: Option<bool> = None;
        let total: u64 = p.items.iter().map(|i| i.1).sum();
        egui::Window::new(&p.title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(format!("{} item(s), {} in total.", p.items.len(), human_size(total)));
                if p.items.iter().any(|(path, _)| !path.starts_with(&self.env.home)) {
                    ui.label("Some items are system-wide and will ask for your administrator password.");
                }
                ui.add_space(4.0);
                ui.radio_value(&mut p.mode, Mode::Trash, "Move to Trash (can be undone)");
                ui.radio_value(&mut p.mode, Mode::Permanent, "Delete immediately (cannot be undone)");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Remove").strong()).clicked() {
                        action = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        action = Some(false);
                    }
                });
            });
        match action {
            Some(true) => {
                let p = self.pending.take().unwrap();
                self.removing = true;
                self.status = "Removing…".into();
                let was_app_tab = self.tab == Tab::Apps;
                self.spawn(ctx, move |env, tx| {
                    if let Some(id) = &p.quit_id {
                        quit_app(id);
                    }
                    let tx2 = tx.clone();
                    let rep = remove_items(&env, &p.items, p.mode, |m| {
                        let _ = tx2.send(Msg::Progress(m.to_string()));
                    });
                    let _ = tx.send(Msg::Removed(rep, was_app_tab));
                });
            }
            Some(false) => self.pending = None,
            None => {}
        }
    }

    fn open_app_path(&mut self, ctx: &egui::Context, p: &Path) {
        if let Some(app) = read_app(p, false) {
            if !self.apps.iter().any(|a| a.path == app.path) {
                self.apps.push(app.clone());
                self.apps.sort_by_key(|a| a.name.to_lowercase());
            }
            self.tab = Tab::Apps;
            self.select_app(ctx, &app);
        } else {
            self.status = format!("{} is not a valid application bundle.", p.display());
        }
    }
}

impl eframe::App for SweepApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        self.drain(ctx);
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        for p in dropped {
            self.open_app_path(ctx, &p);
        }
        if self.scanning || self.rows_loading || self.removing {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }

        egui::Panel::top("tabs").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Apps, "Applications");
                ui.selectable_value(&mut self.tab, Tab::Orphans, "Leftovers of removed apps");
            });
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                if self.removing || self.scanning {
                    ui.spinner();
                }
                ui.label(RichText::new(&self.status).weak());
                if let Some(r) = &self.last_report {
                    if !r.failed.is_empty() {
                        ui.menu_button(RichText::new(format!("{} failed", r.failed.len())).color(Color32::from_rgb(200, 80, 60)), |ui| {
                            for (p, why) in &r.failed {
                                ui.label(format!("{}: {}", p.display(), why));
                            }
                        });
                    }
                }
            });
        });
        match self.tab {
            Tab::Apps => self.apps_tab(ui),
            Tab::Orphans => self.orphans_tab(ui),
        }
        self.confirm_window(ctx);
    }
}

// ───────────────────────── helpers ─────────────────────────

fn app_path(p: &Option<PathBuf>) -> PathBuf {
    p.clone().unwrap_or_default()
}

fn pretty_path(p: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME") {
        if let Ok(rest) = p.strip_prefix(home) {
            return format!("~/{}", rest.display());
        }
    }
    p.display().to_string()
}

fn reveal(p: &Path) {
    let _ = std::process::Command::new("open").arg("-R").arg(p).spawn();
}

fn placeholder_icon(ui: &mut egui::Ui, name: &str, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    ui.painter().rect_filled(rect, size * 0.22, ui.visuals().widgets.inactive.bg_fill);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        name.chars().next().unwrap_or('?').to_uppercase().to_string(),
        egui::FontId::proportional(size * 0.5),
        ui.visuals().text_color(),
    );
}

/// Decode a ~128px representation of an .icns file.
fn load_icns(path: &Path) -> Option<egui::ColorImage> {
    let f = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let fam = icns::IconFamily::read(f).ok()?;
    let mut types = fam.available_icons();
    types.sort_by_key(|t| t.pixel_width());
    let t = types.iter().find(|t| t.pixel_width() >= 64).or(types.last())?;
    let img = fam.get_icon_with_type(*t).ok()?.convert_to(icns::PixelFormat::RGBA);
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.data(),
    ))
}
