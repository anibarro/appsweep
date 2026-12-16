use appsweep::apps::{read_app, scan_apps, AppInfo};
use appsweep::env::Env;
use appsweep::leftovers::{find_leftovers, Confidence, Identity, Leftover};
use appsweep::orphans::{find_orphans, OrphanGroup, OrphanReport};
use appsweep::junk::{removal_paths, scan_junk, Category, JunkItem, JunkReport, Safety};
use appsweep::remove::{quit_app, remove_items, Mode, Policy, Report};
use appsweep::util::human_size;
use crate::theme::{self, Icon};
use appsweep::env::Kind;
use eframe::egui::{self, vec2, Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, RichText, Sense, Stroke};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

enum Msg {
    Apps(Vec<AppInfo>),
    AppLeftovers(u64, Vec<Leftover>),
    Progress(String),
    Orphans(OrphanReport),
    Query(String, Vec<Leftover>),
    Junk(JunkReport),
    Removed(Report, Tab),
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Apps,
    Orphans,
    Junk,
}

struct Pending {
    items: Vec<(PathBuf, u64)>,
    /// Junk items whose folders are emptied rather than removed (expanded in the worker).
    junk: Vec<JunkItem>,
    quit_id: Option<String>,
    title: String,
    mode: Mode,
    policy: Policy,
}

pub struct SweepApp {
    /// Checked when a scan finishes: whether AppSweep has Full Disk Access.
    fda: Option<bool>,
    logo: egui::TextureHandle,
    env: Env,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    tab: Tab,

    apps: Vec<AppInfo>,
    apps_loading: bool,
    filter: String,
    show_system: bool,
    selected: Option<PathBuf>,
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
    expanded: HashSet<String>,
    junk: Option<JunkReport>,
    junk_scanning: bool,
}

impl SweepApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_theme(egui::ThemePreference::System);
        theme::install(&cc.egui_ctx);
        let (tx, rx) = channel();
        let logo = cc.egui_ctx.load_texture(
            "logo",
            egui::ColorImage::from_rgba_unmultiplied([64, 64], include_bytes!("../assets/icon/icon-64.rgba")),
            egui::TextureOptions::LINEAR,
        );
        let mut s = SweepApp {
            fda: None,
            logo,
            env: Env::system(),
            tx,
            rx,
            tab: Tab::Apps,
            apps: vec![],
            apps_loading: false,
            filter: String::new(),
            show_system: false,
            selected: None,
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
            expanded: HashSet::new(),
            junk: None,
            junk_scanning: false,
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
            let _ = tx.send(Msg::Apps(scan_apps(&env, true)));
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
                Msg::Progress(s) => self.status = s,
                Msg::Orphans(mut rep) => {
                    self.fda = self.env.full_disk_access();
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
                        if i.default_selected() && i.kind != Kind::Application {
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
                Msg::Junk(rep) => {
                    self.fda = self.env.full_disk_access();
                    for (_, items) in &rep.groups {
                        for i in items {
                            if i.default_selected() {
                                self.checked.insert(i.path.clone());
                            } else {
                                self.checked.remove(&i.path);
                            }
                        }
                    }
                    self.status = format!("Found {} of junk.", human_size(rep.total()));
                    self.junk = Some(rep);
                    self.junk_scanning = false;
                }
                Msg::Removed(rep, from_tab) => {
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
                    if from_tab == Tab::Apps {
                        self.selected = None;
                        self.rows.clear();
                    }
                    if from_tab == Tab::Junk {
                        self.start_junk_scan(ctx);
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
        self.pending = Some(Pending { items, junk: vec![], quit_id, title, mode: Mode::Trash, policy: Policy::Uninstall });
    }

    fn start_junk_scan(&mut self, ctx: &egui::Context) {
        self.junk_scanning = true;
        self.status = "Measuring junk…".into();
        self.spawn(ctx, |env, tx| {
            let tx2 = tx.clone();
            let rep = scan_junk(&env, |m| {
                let _ = tx2.send(Msg::Progress(m.to_string()));
            });
            let _ = tx.send(Msg::Junk(rep));
        });
    }

    // ───────────────────────── views ─────────────────────────

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        egui::Panel::top("top")
            .frame(egui::Frame::new().fill(p.sidebar).inner_margin(Margin::symmetric(18, 10)).stroke(Stroke::new(1.0, p.border)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // Brand mark.
                    ui.add(egui::Image::new(&self.logo).fit_to_exact_size(vec2(30.0, 30.0)));
                    ui.label(theme::strong("AppSweep", 15.0));
                    let full = ui.max_rect().width();
                    let used = full - ui.available_width();
                    let seg_w = 3.0 * 170.0 + 14.0;
                    ui.add_space(((full - seg_w) / 2.0 - used).max(12.0));
                    theme::segmented(
                        ui,
                        &mut self.tab,
                        &[(Tab::Apps, "Applications"), (Tab::Orphans, "Leftovers of removed apps"), (Tab::Junk, "System Junk")],
                    );
                });
            });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        let ctx = ui.ctx().clone();
        egui::Panel::left("apps")
            .default_size(300.0)
            .size_range(240.0..=420.0)
            .frame(egui::Frame::new().fill(p.sidebar).inner_margin(Margin { left: 12, right: 12, top: 14, bottom: 8 }).stroke(Stroke::new(1.0, p.border)))
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text("Search applications")
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(10, 7)),
                );
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.show_system, RichText::new("Show macOS apps").size(12.5).color(p.weak));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("Open…").size(12.5)).corner_radius(CornerRadius::same(7))).on_hover_text("Choose an .app anywhere on disk").clicked() {
                            if let Some(path) = rfd::FileDialog::new().set_directory("/Applications").add_filter("Application", &["app"]).pick_file() {
                                self.open_app_path(&ctx, &path);
                            }
                        }
                    });
                });
                let f = self.filter.to_lowercase();
                let list: Vec<AppInfo> = self
                    .apps
                    .iter()
                    .filter(|a| f.is_empty() || a.name.to_lowercase().contains(&f))
                    .filter(|a| self.show_system || !a.system)
                    .cloned()
                    .collect();
                ui.add_space(4.0);
                ui.label(RichText::new(format!("{} APPLICATIONS", list.len())).size(10.5).color(p.weak).family(theme::bold()));
                ui.add_space(2.0);
                if self.apps_loading && self.apps.is_empty() {
                    ui.horizontal(|ui| { ui.spinner(); ui.label(RichText::new("Reading /Applications…").color(p.weak)); });
                }
                ui.spacing_mut().item_spacing.y = 2.0;
                egui::ScrollArea::vertical().auto_shrink([false; 2]).show_rows(ui, 48.0, list.len(), |ui, range| {
                    for app in &list[range] {
                        if self.app_row(ui, app, &p).clicked() {
                            self.select_app(&ctx, app);
                        }
                    }
                });
            });
    }

    fn app_row(&mut self, ui: &mut egui::Ui, app: &AppInfo, p: &theme::Palette) -> egui::Response {
        let sel = self.selected.as_ref() == Some(&app.path);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        if sel {
            ui.painter().rect_filled(rect, CornerRadius::same(9), p.accent);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(9), p.hover);
        }
        let tex = self.icon(ui.ctx(), app);
        let ir = egui::Rect::from_min_size(rect.min + vec2(8.0, 7.0), vec2(32.0, 32.0));
        paint_icon(ui, ir, tex.as_ref(), &app.name, p);
        let (fg, sub) = if sel { (Color32::WHITE, Color32::from_white_alpha(190)) } else { (p.text, p.weak) };
        let x = ir.right() + 10.0;
        let max_w = rect.right() - x - 8.0;
        let name = ui.painter().layout(app.name.clone(), FontId::new(13.5, theme::bold()), fg, max_w);
        let subtitle = app.version.as_deref().map(|v| format!("Version {v}")).unwrap_or_else(|| "—".into());
        let subtitle = if app.system { format!("{subtitle} · macOS") } else { subtitle };
        let sub_g = ui.painter().layout(subtitle, FontId::proportional(11.5), sub, max_w);
        ui.painter().galley(egui::pos2(x, rect.center().y - 15.0), name, fg);
        ui.painter().galley(egui::pos2(x, rect.center().y + 2.0), sub_g, sub);
        resp
    }

    fn apps_tab(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.sidebar(ui);
        let p = theme::palette(ui);
        let app = self.selected_app();

        if app.as_ref().is_some_and(|a| a.system) {
            egui::Panel::bottom("actions")
                .frame(egui::Frame::new().fill(p.sidebar).inner_margin(Margin::symmetric(24, 16)).stroke(Stroke::new(1.0, p.border)))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        theme::icon_tile(ui, 24.0, Icon::Info, p.weak);
                        ui.label(RichText::new("This app is part of macOS and is protected by the system, so it can't be removed. Its files are shown for reference.").color(p.weak));
                    });
                });
        } else if let Some(app) = &app {
            if !self.rows_loading {
                let sel: Vec<(PathBuf, u64)> = self.rows.iter().filter(|r| self.checked.contains(&r.path)).map(|r| (r.path.clone(), r.size)).collect();
                let total = self.rows.len();
                if let Some(true) = self.action_bar(ui, &sel, total) {
                    self.ask_remove(sel, app.bundle_id.clone(), format!("Uninstall {}?", app.name));
                }
            }
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg).inner_margin(Margin::symmetric(24, 20)))
            .show(ui, |ui| {
                let Some(app) = app else {
                    self.drop_zone(ui, &ctx);
                    return;
                };
                // Header card.
                theme::card(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (ir, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
                        let tex = self.icon(&ctx, &app);
                        paint_icon(ui, ir, tex.as_ref(), &app.name, &p);
                        ui.add_space(8.0);
                        // Right column first, so the left one truncates instead of squeezing it.
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if !self.rows_loading {
                                let total: u64 = self.rows.iter().map(|r| r.size).sum();
                                ui.allocate_ui_with_layout(vec2(130.0, 60.0), Layout::top_down(Align::Max), |ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.label(theme::strong(human_size(total), 22.0));
                                    ui.label(RichText::new(format!("in {} {}", self.rows.len(), if self.rows.len() == 1 { "place" } else { "places" })).color(p.weak));
                                });
                            }
                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.add(egui::Label::new(theme::strong(&app.name, 20.0)).truncate());
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(RichText::new(app.bundle_id.as_deref().unwrap_or("No bundle identifier")).color(p.weak));
                                    if let Some(v) = &app.version {
                                        theme::pill(ui, &format!("v{v}"), p.accent);
                                    }
                                    if app.mas {
                                        theme::pill(ui, "Mac App Store", p.green);
                                    }
                                    if app.system {
                                        theme::pill(ui, "Part of macOS", p.amber);
                                    }
                                });
                                ui.add(egui::Label::new(RichText::new(pretty_path(&app.path)).size(11.5).color(p.weak)).truncate());
                            });
                        });
                    });
                });
                ui.add_space(18.0);

                if self.rows_loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Searching your Library for related files…").color(p.weak));
                    });
                    return;
                }
                let rows = self.rows.clone();
                self.section_header(ui, "Found files", &rows);
                ui.add_space(6.0);
                theme::card(&p).inner_margin(Margin::same(6)).show(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt("rows").auto_shrink([false, true]).show(ui, |ui| {
                        self.file_rows(ui, &rows, &p);
                    });
                });
            });
    }

    fn section_header(&mut self, ui: &mut egui::Ui, title: &str, rows: &[Leftover]) {
        let p = theme::palette(ui);
        ui.horizontal(|ui| {
            ui.label(theme::strong(title, 14.0));
            ui.label(RichText::new(format!("{}", rows.len())).color(p.weak));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.link("Select none").clicked() {
                    for r in rows {
                        self.checked.remove(&r.path);
                    }
                }
                ui.label(RichText::new("·").color(p.weak));
                if ui.link("Select all").clicked() {
                    self.checked.extend(rows.iter().map(|r| r.path.clone()));
                }
                ui.add_space(12.0);
                legend(ui, &p);
            });
        });
    }

    fn file_rows(&mut self, ui: &mut egui::Ui, rows: &[Leftover], p: &theme::Palette) {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, r) in rows.iter().enumerate() {
            if i > 0 {
                let w = ui.available_width();
                let (line, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
                ui.painter().hline(line.x_range().shrink(12.0), line.center().y, Stroke::new(1.0, p.border.gamma_multiply(0.7)));
            }
            self.file_row(ui, r, p);
        }
    }

    fn file_row(&mut self, ui: &mut egui::Ui, r: &Leftover, p: &theme::Palette) {
        let (txt, col) = conf_style(r.confidence, p);
        let icon = if r.kind == Kind::Application { Icon::App } else if r.is_dir { Icon::Folder } else { Icon::File };
        self.row(
            ui,
            p,
            RowSpec {
                path: &r.path,
                title: r.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                subtitle: r.path.parent().map(pretty_path).unwrap_or_default(),
                kind: r.kind.label(),
                pill: (txt, col),
                pill_tip: &r.reason,
                size: r.size,
                icon,
            },
        );
    }

    fn junk_row(&mut self, ui: &mut egui::Ui, j: &JunkItem, p: &theme::Palette) {
        let (txt, col) = safety_style(j.safety, p);
        let where_ = j.path.parent().map(pretty_path).unwrap_or_default();
        let subtitle = if j.contents_only {
            format!("contents of {}", pretty_path(&j.path))
        } else if j.detail.is_empty() {
            where_
        } else {
            format!("{} · {}", j.detail, where_)
        };
        self.row(
            ui,
            p,
            RowSpec {
                path: &j.path,
                title: j.title.clone(),
                subtitle,
                kind: "",
                pill: (txt, col),
                pill_tip: safety_tip(j.safety),
                size: j.size,
                icon: if j.is_dir { Icon::Folder } else { Icon::File },
            },
        );
    }

    fn row(&mut self, ui: &mut egui::Ui, p: &theme::Palette, r: RowSpec<'_>) {
        let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
        if row.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(8), p.hover);
        }
        let mut on = self.checked.contains(r.path);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(12.0, 0.0))).layout(Layout::right_to_left(Align::Center)));
        child.spacing_mut().item_spacing.x = 10.0;

        // Right side, laid out right-to-left.
        if theme::icon_button(&mut child, Icon::Search, 26.0, p.weak).on_hover_text("Reveal in Finder").clicked() {
            reveal(r.path);
        }
        child.allocate_ui_with_layout(vec2(70.0, 20.0), Layout::right_to_left(Align::Center), |ui| {
            ui.label(theme::strong(human_size(r.size), 13.0));
        });
        theme::pill(&mut child, r.pill.0, r.pill.1).on_hover_text(r.pill_tip);
        if !r.kind.is_empty() {
            child.allocate_ui_with_layout(vec2(130.0, 20.0), Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(r.kind).size(12.0).color(p.weak));
            });
        }

        // Left side fills the rest.
        child.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if ui.checkbox(&mut on, "").changed() {
                toggle(&mut self.checked, r.path, on);
            }
            let tint = if r.icon == Icon::File { p.weak } else { p.accent };
            theme::icon_tile(ui, 30.0, r.icon, tint);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(egui::Label::new(theme::strong(r.title, 13.5)).truncate().selectable(false));
                ui.add(egui::Label::new(RichText::new(r.subtitle).size(11.5).color(p.weak)).truncate().selectable(false));
            });
        });
        let row = row.on_hover_text(r.path.display().to_string());
        if row.clicked() {
            let on = !self.checked.contains(r.path);
            toggle(&mut self.checked, r.path, on);
        }
    }

    /// Bottom bar with the selection summary. Returns Some(true) when "Remove…" was clicked.
    fn action_bar(&mut self, ui: &mut egui::Ui, sel: &[(PathBuf, u64)], total: usize) -> Option<bool> {
        let p = theme::palette(ui);
        let size: u64 = sel.iter().map(|s| s.1).sum();
        let mut clicked = None;
        egui::Panel::bottom("actions")
            .frame(egui::Frame::new().fill(p.sidebar).inner_margin(Margin::symmetric(24, 12)).stroke(Stroke::new(1.0, p.border)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(theme::strong(format!("{} of {} selected", sel.len(), total), 13.5));
                        ui.label(RichText::new(format!("{} will be freed", human_size(size))).size(12.0).color(p.weak));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let label = if self.removing { "Removing…" } else { "Remove…" };
                        if theme::primary(ui, label, !sel.is_empty() && !self.removing).clicked() {
                            clicked = Some(true);
                        }
                        if self.removing {
                            ui.spinner();
                        }
                    });
                });
            });
        clicked
    }

    fn drop_zone(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let p = theme::palette(ui);
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let avail = ui.available_rect_before_wrap();
        let size = vec2(avail.width().min(520.0), 300.0);
        let rect = egui::Rect::from_center_size(avail.center() - vec2(0.0, 20.0), size);
        let stroke = Stroke::new(1.5, if hovering { p.accent } else { p.border });
        ui.painter().rect_filled(rect, CornerRadius::same(18), if hovering { p.accent_soft } else { p.card });
        dashed_rect(ui, rect, stroke);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(28.0)).layout(Layout::top_down(Align::Center)));
        child.add_space(34.0);
        theme::icon_tile(&mut child, 64.0, Icon::ArrowDown, p.accent);
        child.add_space(12.0);
        child.label(theme::strong("Drop an app here", 18.0));
        child.label(RichText::new("or pick one from the list to see every file it keeps on your Mac").color(p.weak));
        child.add_space(10.0);
        if theme::secondary(&mut child, "Choose an app…").clicked() {
            if let Some(path) = rfd::FileDialog::new().set_directory("/Applications").add_filter("Application", &["app"]).pick_file() {
                self.open_app_path(ctx, &path);
            }
        }
    }

    fn orphans_tab(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let p = theme::palette(ui);

        // Visible groups after the "weaker guesses" filter.
        let groups: Vec<OrphanGroup> = self
            .orphans
            .as_ref()
            .map(|rep| {
                rep.groups
                    .iter()
                    .map(|g| {
                        let mut g = g.clone();
                        if !self.show_guesses && !g.key.starts_with("search:") {
                            g.items.retain(|i| i.confidence > Confidence::Low);
                        }
                        g
                    })
                    .filter(|g| !g.items.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let all: Vec<&Leftover> = groups.iter().flat_map(|g| g.items.iter()).collect();
        let sel: Vec<(PathBuf, u64)> = all.iter().filter(|i| self.checked.contains(&i.path)).map(|i| (i.path.clone(), i.size)).collect();
        if self.orphans.is_some() {
            if let Some(true) = self.action_bar(ui, &sel, all.len()) {
                self.ask_remove(sel, None, "Remove leftovers?".into());
            }
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg).inner_margin(Margin::symmetric(28, 22)))
            .show(ui, |ui| {
                ui.label(RichText::new("Leftovers of removed apps").heading());
                ui.label(RichText::new("AppSweep compares your Library folders with the apps installed right now and lists files nothing owns anymore. Review the list before removing anything.").color(p.weak));
                ui.add_space(14.0);

                theme::card(&p).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let label = if self.scanning { "Scanning…" } else { "Scan this Mac" };
                        if theme::primary(ui, label, !self.scanning).clicked() {
                            self.scanning = true;
                            self.status = "Scanning…".into();
                            self.spawn(&ctx, |env, tx| {
                                let tx2 = tx.clone();
                                let rep = find_orphans(&env, |m| {
                                    let _ = tx2.send(Msg::Progress(m.to_string()));
                                });
                                let _ = tx.send(Msg::Orphans(rep));
                            });
                        }
                        ui.add_space(8.0);
                        let (r, _) = ui.allocate_exact_size(vec2(1.0, 28.0), Sense::hover());
                        ui.painter().rect_filled(r, 0.0, p.border);
                        ui.add_space(8.0);
                        let w = (ui.available_width() - 120.0).clamp(160.0, 420.0);
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.query)
                                .hint_text("Or look up one app: name or bundle id (e.g. Slack)")
                                .desired_width(w)
                                .margin(Margin::symmetric(10, 7)),
                        );
                        let q = self.query.trim().to_string();
                        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (theme::secondary(ui, "Find leftovers").clicked() || enter) && !q.is_empty() && !self.scanning {
                            self.scanning = true;
                            let apps = self.apps.clone();
                            self.spawn(&ctx, move |env, tx| {
                                let who = Identity::from_query(&q, &apps);
                                let _ = tx.send(Msg::Query(q, find_leftovers(&env, &who)));
                            });
                        }
                    });
                    ui.add_space(4.0);
                    ui.checkbox(&mut self.show_guesses, RichText::new("Include weaker guesses (folder-name matches, vendors that are still installed)").size(12.5).color(p.weak));
                    if self.scanning {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.add(egui::Label::new(RichText::new(&self.status).size(12.0).color(p.weak)).truncate());
                        });
                    }
                });
                ui.add_space(14.0);

                let Some(rep) = self.orphans.as_ref() else {
                    empty_state(ui, &p, Icon::Search, "Nothing scanned yet", "Run a scan to find caches, preferences and support files left behind by apps you deleted.");
                    return;
                };
                if !rep.unreadable.is_empty() {
                    fda_banner(ui, &p, &rep.unreadable, &self.env.home, self.fda == Some(true));
                    ui.add_space(10.0);
                }
                if groups.is_empty() {
                    empty_state(ui, &p, Icon::Check, "All clean", "No leftovers found. Tick “Include weaker guesses” to see less certain matches.");
                    return;
                }
                let total: u64 = all.iter().map(|i| i.size).sum();
                ui.horizontal(|ui| {
                    ui.label(theme::strong(format!("{} {} left files behind", groups.len(), if groups.len() == 1 { "app" } else { "apps" }), 14.0));
                    ui.label(RichText::new(format!("{} in total", human_size(total))).color(p.weak));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.link("Select none").clicked() {
                            for i in &all {
                                self.checked.remove(&i.path);
                            }
                        }
                        ui.add_space(12.0);
                        legend(ui, &p);
                    });
                });
                ui.add_space(6.0);
                egui::ScrollArea::vertical().id_salt("orph").auto_shrink([false; 2]).show(ui, |ui| {
                    for g in &groups {
                        self.group_card(ui, g, &p);
                        ui.add_space(8.0);
                    }
                });
            });
    }

    fn group_card(&mut self, ui: &mut egui::Ui, g: &OrphanGroup, p: &theme::Palette) {
        let open = self.expanded.contains(&g.key);
        theme::card(p).inner_margin(Margin::same(6)).show(ui, |ui| {
            let (rect, head) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
            if head.hovered() {
                ui.painter().rect_filled(rect, CornerRadius::same(8), p.hover);
            }
            let n_sel = g.items.iter().filter(|i| self.checked.contains(&i.path)).count();
            let mut all_on = n_sel == g.items.len();
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(12.0, 0.0))).layout(Layout::right_to_left(Align::Center)));
            child.spacing_mut().item_spacing.x = 10.0;
            let size: u64 = g.items.iter().map(|i| i.size).sum();
            child.label(theme::strong(human_size(size), 13.5));
            let best = g.items.iter().map(|i| i.confidence).max().unwrap_or(Confidence::Low);
            let (txt, col) = conf_style(best, p);
            theme::pill(&mut child, txt, col);
            child.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let partial = n_sel > 0 && n_sel < g.items.len();
                if ui.add(egui::Checkbox::new(&mut all_on, "").indeterminate(partial)).changed() {
                    for i in &g.items {
                        toggle(&mut self.checked, &i.path, all_on);
                    }
                }
                let (cr, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                theme::draw(ui.painter(), cr, if open { Icon::ChevronDown } else { Icon::ChevronRight }, p.weak);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(egui::Label::new(theme::strong(&g.title, 14.0)).truncate().selectable(false));
                    let partial = if n_sel > 0 && n_sel < g.items.len() { format!(" · {n_sel} selected") } else { String::new() };
                    ui.label(RichText::new(format!("{} {}{partial}", g.items.len(), if g.items.len() == 1 { "item" } else { "items" })).size(11.5).color(p.weak));
                });
            });
            if head.clicked() {
                if open { self.expanded.remove(&g.key); } else { self.expanded.insert(g.key.clone()); }
            }
            if open {
                ui.add_space(2.0);
                theme::rule(ui);
                self.file_rows(ui, &g.items, p);
            }
        });
    }

    fn junk_tab(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let p = theme::palette(ui);
        let groups: Vec<(Category, Vec<JunkItem>)> = self.junk.as_ref().map(|r| r.groups.clone()).unwrap_or_default();
        let all: Vec<&JunkItem> = groups.iter().flat_map(|g| g.1.iter()).collect();
        let chosen: Vec<JunkItem> = all.iter().filter(|i| self.checked.contains(&i.path)).map(|i| (*i).clone()).collect();
        let sel: Vec<(PathBuf, u64)> = chosen.iter().map(|i| (i.path.clone(), i.size)).collect();
        if self.junk.is_some() {
            if let Some(true) = self.action_bar(ui, &sel, all.len()) {
                let n = sel.len();
                self.pending = Some(Pending {
                    items: sel,
                    junk: chosen,
                    quit_id: None,
                    title: format!("Clean up {n} {}?", if n == 1 { "item" } else { "items" }),
                    mode: Mode::Permanent,
                    policy: Policy::Junk,
                });
            }
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg).inner_margin(Margin::symmetric(28, 22)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new("System Junk").heading());
                        ui.label(RichText::new("Caches, logs, developer leftovers and other files macOS and your apps can recreate. Safe items are pre-selected; everything else is up to you.").color(p.weak));
                    });
                });
                ui.add_space(14.0);

                theme::card(&p).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let label = if self.junk_scanning { "Measuring…" } else if self.junk.is_some() { "Scan again" } else { "Scan for junk" };
                        if theme::primary(ui, label, !self.junk_scanning && !self.removing).clicked() {
                            self.start_junk_scan(&ctx);
                        }
                        ui.add_space(8.0);
                        if self.junk_scanning {
                            ui.spinner();
                            ui.add(egui::Label::new(RichText::new(&self.status).size(12.0).color(p.weak)).truncate());
                        } else if let Some(r) = &self.junk {
                            let selected: u64 = all.iter().filter(|i| self.checked.contains(&i.path)).map(|i| i.size).sum();
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(theme::strong(format!("{} can be freed", human_size(r.total())), 15.0));
                                ui.label(RichText::new(format!("{} selected · quit other apps first for the best result", human_size(selected))).size(12.0).color(p.weak));
                            });
                        } else {
                            ui.label(RichText::new("Nothing is deleted until you review the results and confirm.").color(p.weak));
                        }
                    });
                });
                ui.add_space(14.0);

                let Some(rep) = self.junk.as_ref() else {
                    empty_state(ui, &p, Icon::Sparkle, "Reclaim disk space", "Scan to measure caches, logs, Xcode data, old installers, the Trash and device backups.");
                    return;
                };
                if !rep.unreadable.is_empty() {
                    fda_banner(ui, &p, &rep.unreadable, &self.env.home, self.fda == Some(true));
                    ui.add_space(10.0);
                }
                if groups.is_empty() {
                    empty_state(ui, &p, Icon::Check, "Nothing to clean", "Your Mac has no junk in the places AppSweep looks.");
                    return;
                }
                egui::ScrollArea::vertical().id_salt("junk").auto_shrink([false; 2]).show(ui, |ui| {
                    for (cat, items) in &groups {
                        self.junk_card(ui, *cat, items, &p);
                        ui.add_space(8.0);
                    }
                });
            });
    }

    fn junk_card(&mut self, ui: &mut egui::Ui, cat: Category, items: &[JunkItem], p: &theme::Palette) {
        let key = format!("junk:{cat:?}");
        let open = self.expanded.contains(&key);
        theme::card(p).inner_margin(Margin::same(6)).show(ui, |ui| {
            let (rect, head) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::click());
            if head.hovered() {
                ui.painter().rect_filled(rect, CornerRadius::same(8), p.hover);
            }
            let n_sel = items.iter().filter(|i| self.checked.contains(&i.path)).count();
            let mut all_on = n_sel == items.len();
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(12.0, 0.0))).layout(Layout::right_to_left(Align::Center)));
            child.spacing_mut().item_spacing.x = 10.0;
            let size: u64 = items.iter().map(|i| i.size).sum();
            child.allocate_ui_with_layout(vec2(80.0, 20.0), Layout::right_to_left(Align::Center), |ui| {
                ui.label(theme::strong(human_size(size), 14.0));
            });
            let (txt, col) = safety_style(cat.safety(), p);
            theme::pill(&mut child, txt, col).on_hover_text(safety_tip(cat.safety()));
            child.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let partial = n_sel > 0 && n_sel < items.len();
                if ui.add(egui::Checkbox::new(&mut all_on, "").indeterminate(partial)).changed() {
                    for i in items {
                        toggle(&mut self.checked, &i.path, all_on);
                    }
                }
                let (cr, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                theme::draw(ui.painter(), cr, if open { Icon::ChevronDown } else { Icon::ChevronRight }, p.weak);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let count = format!("  {} {}", items.len(), if items.len() == 1 { "item" } else { "items" });
                    let partial = if n_sel > 0 && n_sel < items.len() { format!(", {n_sel} selected") } else { String::new() };
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.label(theme::strong(cat.title(), 14.0));
                        ui.label(RichText::new(format!("{count}{partial}")).size(12.0).color(p.weak));
                    });
                    ui.add(egui::Label::new(RichText::new(cat.description()).size(12.0).color(p.weak)).truncate().selectable(false));
                });
            });
            if head.clicked() {
                if open { self.expanded.remove(&key); } else { self.expanded.insert(key.clone()); }
            }
            if open {
                ui.add_space(2.0);
                theme::rule(ui);
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        let w = ui.available_width();
                        let (line, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
                        ui.painter().hline(line.x_range().shrink(12.0), line.center().y, Stroke::new(1.0, p.border.gamma_multiply(0.7)));
                    }
                    self.junk_row(ui, it, p);
                }
            }
        });
    }

    fn confirm_modal(&mut self, ctx: &egui::Context) {
        if self.pending.is_none() {
            return;
        }
        let p = if ctx.global_style().visuals.dark_mode { theme::DARK } else { theme::LIGHT };
        let mut action: Option<bool> = None;
        let admin_roots = [self.env.sys_lib(), self.env.root.join("private")];
        let pend = self.pending.as_mut().unwrap();
        let total: u64 = pend.items.iter().map(|i| i.1).sum();
        let resp = egui::Modal::new(egui::Id::unique("confirm"))
            .frame(theme::card(&p).inner_margin(Margin::same(24)).corner_radius(CornerRadius::same(16)))
            .show(ctx, |ui| {
                ui.set_width(460.0);
                ui.label(RichText::new(&pend.title).heading());
                ui.label(RichText::new(format!("{} {} · {}", pend.items.len(), if pend.items.len() == 1 { "item" } else { "items" }, human_size(total))).color(p.weak));
                ui.add_space(14.0);
                let junk = pend.policy == Policy::Junk;
                for (mode, title, sub) in [
                    (
                        Mode::Trash,
                        "Move to Trash",
                        if junk { "Keeps a copy until you empty the Trash, so no space is freed yet." } else { "Recommended. You can put things back from the Trash." },
                    ),
                    (
                        Mode::Permanent,
                        "Delete immediately",
                        if junk { "Recommended for junk. Frees the space now; this cannot be undone." } else { "Frees the space now. This cannot be undone." },
                    ),
                ] {
                    let on = pend.mode == mode;
                    let fr = egui::Frame::new()
                        .fill(if on { p.accent_soft } else { Color32::TRANSPARENT })
                        .stroke(Stroke::new(1.0, if on { p.accent } else { p.border }))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.radio_value(&mut pend.mode, mode, "");
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.label(theme::strong(title, 13.5));
                                    ui.label(RichText::new(sub).size(12.0).color(p.weak));
                                });
                            });
                        });
                    if fr.response.interact(Sense::click()).clicked() {
                        pend.mode = mode;
                    }
                    ui.add_space(6.0);
                }
                if junk && pend.junk.iter().any(|j| j.category == Category::Trash) {
                    ui.label(RichText::new("Items already in the Trash are always deleted for good.").size(12.0).color(p.weak));
                }
                if pend.items.iter().any(|(path, _)| admin_roots.iter().any(|r| path.starts_with(r))) {
                    ui.add_space(4.0);
                    ui.label(RichText::new("Some files are system-wide, so macOS will ask for your password.").size(12.0).color(p.amber));
                }
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let go = if pend.mode == Mode::Permanent { theme::danger(ui, "Delete") } else { theme::primary(ui, "Move to Trash", true) };
                        if go.clicked() {
                            action = Some(true);
                        }
                        if theme::secondary(ui, "Cancel").clicked() {
                            action = Some(false);
                        }
                    });
                });
            });
        if resp.should_close() && action.is_none() {
            action = Some(false);
        }
        match action {
            Some(true) => {
                let p = self.pending.take().unwrap();
                self.removing = true;
                self.status = "Removing…".into();
                let from_tab = self.tab;
                self.spawn(ctx, move |env, tx| {
                    if let Some(id) = &p.quit_id {
                        quit_app(id);
                    }
                    // Folders that are emptied rather than removed (sandboxed app caches).
                    let items: Vec<(PathBuf, u64)> = if p.junk.is_empty() {
                        p.items.clone()
                    } else {
                        p.junk.iter().flat_map(removal_paths).collect()
                    };
                    let tx2 = tx.clone();
                    let rep = remove_items(&env, &items, p.mode, p.policy, |m| {
                        let _ = tx2.send(Msg::Progress(m.to_string()));
                    });
                    let _ = tx.send(Msg::Removed(rep, from_tab));
                });
            }
            Some(false) => self.pending = None,
            None => {}
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        if self.status.is_empty() && self.last_report.is_none() {
            return;
        }
        egui::Panel::bottom("status")
            .frame(egui::Frame::new().fill(p.bg).inner_margin(Margin::symmetric(18, 6)).stroke(Stroke::new(1.0, p.border)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(&self.status).size(12.0).color(p.weak)).truncate());
                    if let Some(r) = &self.last_report {
                        if !r.failed.is_empty() {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.menu_button(RichText::new(format!("{} could not be removed", r.failed.len())).size(12.0).color(p.red), |ui| {
                                    for (path, why) in &r.failed {
                                        ui.label(RichText::new(format!("{}\n{}", path.display(), why)).size(12.0));
                                        ui.separator();
                                    }
                                });
                            });
                        }
                    }
                });
            });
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
        self.drain(&ctx);
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        for p in dropped {
            self.open_app_path(&ctx, &p);
        }
        if self.scanning || self.rows_loading || self.removing || self.junk_scanning {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        self.top_bar(ui);
        self.status_bar(ui);
        match self.tab {
            Tab::Apps => self.apps_tab(ui),
            Tab::Orphans => self.orphans_tab(ui),
            Tab::Junk => self.junk_tab(ui),
        }
        self.confirm_modal(&ctx);

        // Whole-window highlight while an app is dragged over the window.
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) && self.tab != Tab::Apps {
            let p = theme::palette(ui);
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop")));
            let r = ctx.content_rect().shrink(10.0);
            painter.rect_filled(r, CornerRadius::same(16), p.accent_soft);
            painter.text(r.center(), Align2::CENTER_CENTER, "Drop to inspect this app", FontId::new(20.0, theme::bold()), p.text);
        }
    }
}

// ───────────────────────── helpers ─────────────────────────

struct RowSpec<'a> {
    path: &'a Path,
    title: String,
    subtitle: String,
    kind: &'a str,
    pill: (&'static str, Color32),
    pill_tip: &'a str,
    size: u64,
    icon: Icon,
}

fn safety_style(s: Safety, p: &theme::Palette) -> (&'static str, Color32) {
    match s {
        Safety::Safe => ("Safe", p.green),
        Safety::Review => ("Review", p.amber),
        Safety::Caution => ("Caution", p.red),
    }
}

fn safety_tip(s: Safety) -> &'static str {
    match s {
        Safety::Safe => "Recreated automatically. Pre-selected.",
        Safety::Review => "Probably not needed, but check first. Not pre-selected.",
        Safety::Caution => "May be the only copy of something. Not pre-selected.",
    }
}

fn fda_banner(ui: &mut egui::Ui, p: &theme::Palette, dirs: &[PathBuf], home: &Path, has_access: bool) {
    let n = dirs.len();
    let what = if n == 1 { "1 folder".to_string() } else { format!("{n} folders") };
    // With Full Disk Access granted, what is still refused is locked by macOS itself:
    // a quiet note, not a warning that asks for something already given.
    let (fill, stroke, icon, tint) = if has_access {
        (p.weak.gamma_multiply(0.08), p.border, Icon::Info, p.weak)
    } else {
        (p.amber.gamma_multiply(0.12), p.amber.gamma_multiply(0.5), Icon::Warn, p.amber)
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                theme::icon_tile(ui, 22.0, icon, tint);
                if has_access {
                    ui.label(format!("{what} protected by macOS were skipped. No other app can read them, even with Full Disk Access."));
                } else {
                    ui.label(format!("{what} could not be read. Grant Full Disk Access for a complete scan."));
                    if ui.link("Open settings").clicked() {
                        let _ = std::process::Command::new("open")
                            .arg("x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles")
                            .spawn();
                    }
                }
            });
            if !has_access {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(
                        "On macOS 27.3 and later, choosing only some protected folders is not enough: in Full Disk Access, \
                         turn AppSweep on, choose Bypass System Protections, confirm and enter your password, then restart AppSweep. \
                         Each AppSweep update needs this again, because the app is not signed by a registered Apple developer.",
                    )
                    .color(p.weak),
                );
            }
            egui::CollapsingHeader::new(egui::RichText::new("Show folders").color(p.weak))
                .id_salt("fda_dirs")
                .show(ui, |ui| {
                    for d in dirs {
                        let shown = match d.strip_prefix(home) {
                            Ok(rest) => format!("~/{}", rest.display()),
                            Err(_) => d.display().to_string(),
                        };
                        ui.label(egui::RichText::new(shown).monospace().color(p.weak));
                    }
                });
        });
}

fn toggle(set: &mut HashSet<PathBuf>, p: &Path, on: bool) {
    if on {
        set.insert(p.to_path_buf());
    } else {
        set.remove(p);
    }
}

fn conf_style(c: Confidence, p: &theme::Palette) -> (&'static str, Color32) {
    match c {
        Confidence::High => ("Certain", p.green),
        Confidence::Medium => ("Likely", p.amber),
        Confidence::Low => ("Possible", p.red),
    }
}

fn legend(ui: &mut egui::Ui, p: &theme::Palette) {
    let (r, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
    theme::draw(ui.painter(), r, Icon::Info, p.weak);
    resp.on_hover_ui(|ui| {
        ui.set_max_width(320.0);
        for c in [Confidence::High, Confidence::Medium, Confidence::Low] {
            ui.horizontal(|ui| {
                let (t, col) = conf_style(c, p);
                theme::pill(ui, t, col);
                ui.label(match c {
                    Confidence::High => "exact identifier match — pre-selected",
                    Confidence::Medium => "closely related — pre-selected",
                    Confidence::Low => "a guess by name — review before ticking",
                });
            });
        }
    });
}

fn empty_state(ui: &mut egui::Ui, p: &theme::Palette, icon: Icon, title: &str, body: &str) {
    ui.add_space(40.0);
    ui.vertical_centered(|ui| {
        theme::icon_tile(ui, 56.0, icon, p.accent);
        ui.add_space(8.0);
        ui.label(theme::strong(title, 16.0));
        ui.label(RichText::new(body).color(p.weak));
    });
}

fn paint_icon(ui: &egui::Ui, rect: egui::Rect, tex: Option<&egui::TextureHandle>, name: &str, p: &theme::Palette) {
    match tex {
        Some(t) => {
            ui.painter().image(t.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
        None => {
            let r = rect.shrink(rect.width() * 0.06);
            ui.painter().rect_filled(r, CornerRadius::same((r.width() * 0.24) as u8), p.hover);
            ui.painter().rect_stroke(r, CornerRadius::same((r.width() * 0.24) as u8), Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
            ui.painter().text(
                r.center(),
                Align2::CENTER_CENTER,
                name.chars().next().unwrap_or('?').to_uppercase().to_string(),
                FontId::new(r.width() * 0.46, theme::bold()),
                p.weak,
            );
        }
    }
}

fn dashed_rect(ui: &egui::Ui, r: egui::Rect, stroke: Stroke) {
    let rr = r.shrink(1.0);
    let pts = [rr.left_top(), rr.right_top(), rr.right_bottom(), rr.left_bottom(), rr.left_top()];
    for w in pts.windows(2) {
        ui.painter().extend(egui::Shape::dashed_line(&[w[0], w[1]], stroke, 8.0, 6.0));
    }
}

fn pretty_path(p: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME") {
        if let Ok(rest) = p.strip_prefix(&home) {
            return if rest.as_os_str().is_empty() { "~".into() } else { format!("~/{}", rest.display()) };
        }
    }
    p.display().to_string()
}

fn reveal(p: &Path) {
    let _ = std::process::Command::new("open").arg("-R").arg(p).spawn();
}

/// Decode a ~128px representation of an .icns file.
fn load_icns(path: &Path) -> Option<egui::ColorImage> {
    let f = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let fam = icns::IconFamily::read(f).ok()?;
    let mut types = fam.available_icons();
    types.sort_by_key(|t| t.pixel_width());
    // Prefer the smallest image of at least 64 px, but some encodings (JPEG 2000 in older icons)
    // cannot be decoded: fall back to whatever size does decode.
    let (big, small): (Vec<_>, Vec<_>) = types.into_iter().partition(|t| t.pixel_width() >= 64);
    big.into_iter().chain(small.into_iter().rev()).find_map(|t| {
        let img = fam.get_icon_with_type(t).ok()?.convert_to(icns::PixelFormat::RGBA);
        Some(egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.data()))
    })
}
