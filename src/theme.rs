//! Look and feel: palette, fonts, spacing, and a few reusable widgets.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Response,
    RichText, Sense, Shadow, Stroke, TextStyle, Theme, Ui, Vec2,
};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub sidebar: Color32,
    pub card: Color32,
    pub hover: Color32,
    pub border: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub green: Color32,
    pub amber: Color32,
    pub red: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const DARK: Palette = Palette {
    bg: hex(0x1C1C1E),
    sidebar: hex(0x242427),
    card: hex(0x2B2B2F),
    hover: hex(0x34343A),
    border: hex(0x3A3A40),
    text: hex(0xEDEDF0),
    weak: hex(0x9A9AA3),
    accent: hex(0x0A84FF),
    accent_soft: Color32::from_rgba_premultiplied(10, 60, 120, 140),
    green: hex(0x32D74B),
    amber: hex(0xFFB340),
    red: hex(0xFF5A50),
};

pub const LIGHT: Palette = Palette {
    bg: hex(0xF5F5F7),
    sidebar: hex(0xECECF0),
    card: hex(0xFFFFFF),
    hover: hex(0xEFEFF3),
    border: hex(0xDCDCE2),
    text: hex(0x1D1D1F),
    weak: hex(0x6E6E76),
    accent: hex(0x007AFF),
    accent_soft: Color32::from_rgba_premultiplied(0, 90, 200, 40),
    green: hex(0x1F8A3B),
    amber: hex(0xB35C00),
    red: hex(0xD70015),
};

pub fn palette(ui: &Ui) -> Palette {
    if ui.visuals().dark_mode { DARK } else { LIGHT }
}

pub fn bold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// Text in the semibold face.
pub fn strong(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).family(bold()).size(size)
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "inter".into(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/Inter-Regular.ttf"))),
    );
    fonts.font_data.insert(
        "inter-semibold".into(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/Inter-SemiBold.ttf"))),
    );
    // Keep egui's bundled fonts as fallbacks (emoji, symbols).
    let fallbacks = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "inter".into());
    let mut b = vec!["inter-semibold".to_string()];
    b.extend(fallbacks);
    fonts.families.insert(bold(), b);
    ctx.set_fonts(fonts);

    for (theme, p) in [(Theme::Dark, DARK), (Theme::Light, LIGHT)] {
        ctx.style_mut_of(theme, |s| {
            s.text_styles = [
                (TextStyle::Small, FontId::proportional(11.5)),
                (TextStyle::Body, FontId::proportional(13.5)),
                (TextStyle::Button, FontId::proportional(13.5)),
                (TextStyle::Heading, FontId::new(22.0, bold())),
                (TextStyle::Monospace, FontId::monospace(12.5)),
            ]
            .into();

            let sp = &mut s.spacing;
            sp.item_spacing = Vec2::new(8.0, 8.0);
            sp.button_padding = Vec2::new(12.0, 6.0);
            sp.interact_size = Vec2::new(28.0, 28.0);
            sp.window_margin = Margin::same(20);
            sp.menu_margin = Margin::same(8);
            sp.icon_width = 16.0;
            sp.icon_width_inner = 9.0;
            sp.scroll.bar_width = 8.0;
            sp.scroll.floating = true;

            let v = &mut s.visuals;
            v.panel_fill = p.bg;
            v.window_fill = p.card;
            v.window_stroke = Stroke::new(1.0, p.border);
            v.window_corner_radius = CornerRadius::same(14);
            v.window_shadow = Shadow { offset: [0, 12], blur: 40, spread: 0, color: Color32::from_black_alpha(90) };
            v.popup_shadow = Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(60) };
            v.menu_corner_radius = CornerRadius::same(10);
            v.extreme_bg_color = if v.dark_mode { hex(0x161618) } else { hex(0xFFFFFF) };
            v.faint_bg_color = p.hover;
            v.selection.bg_fill = p.accent_soft;
            v.selection.stroke = Stroke::new(1.0, p.accent);
            v.hyperlink_color = p.accent;

            let r = CornerRadius::same(7);
            let w = &mut v.widgets;
            w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
            w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
            w.noninteractive.corner_radius = r;
            for (wv, fill) in [
                (&mut w.inactive, p.card),
                (&mut w.hovered, p.hover),
                (&mut w.active, p.hover),
                (&mut w.open, p.hover),
            ] {
                wv.weak_bg_fill = fill;
                wv.bg_fill = fill;
                wv.corner_radius = r;
                wv.expansion = 0.0;
                wv.bg_stroke = Stroke::new(1.0, p.border);
                wv.fg_stroke = Stroke::new(1.0, p.text);
            }
            w.hovered.bg_stroke = Stroke::new(1.0, p.weak.gamma_multiply(0.6));
            w.active.bg_stroke = Stroke::new(1.0, p.accent);
        });
    }
}

/// A rounded panel.
pub fn card(p: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(16))
}

/// Small rounded label.
pub fn pill(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::new(11.0, bold()), color);
    let size = galley.size() + Vec2::new(16.0, 6.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(255), color.gamma_multiply(0.16));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    resp
}

/// The blue call-to-action button.
pub fn primary(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    let p = palette(ui);
    let fill = if enabled { p.accent } else { p.accent.gamma_multiply(0.35) };
    ui.add_enabled(
        enabled,
        egui::Button::new(strong(text, 13.5).color(Color32::WHITE))
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(8))
            .min_size(Vec2::new(0.0, 32.0)),
    )
}

/// Red button for irreversible actions.
pub fn danger(ui: &mut Ui, text: &str) -> Response {
    let p = palette(ui);
    ui.add(
        egui::Button::new(strong(text, 13.5).color(Color32::WHITE))
            .fill(p.red)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(8))
            .min_size(Vec2::new(0.0, 32.0)),
    )
}

pub fn secondary(ui: &mut Ui, text: &str) -> Response {
    ui.add(
        egui::Button::new(text)
            .corner_radius(CornerRadius::same(8))
            .min_size(Vec2::new(0.0, 32.0)),
    )
}

/// iOS-style segmented control. Returns true when the selection changed.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let p = palette(ui);
    let mut changed = false;
    egui::Frame::new()
        .fill(p.sidebar)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                for (v, label) in options {
                    let on = *value == *v;
                    let text = if on { strong(*label, 13.0) } else { RichText::new(*label).size(13.0).color(p.weak) };
                    let b = egui::Button::new(text)
                        .fill(if on { p.card } else { Color32::TRANSPARENT })
                        .stroke(if on { Stroke::new(1.0, p.border) } else { Stroke::NONE })
                        .corner_radius(CornerRadius::same(7))
                        .min_size(Vec2::new(170.0, 28.0));
                    if ui.add(b).clicked() && !on {
                        *value = *v;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// Thin horizontal rule in the border colour.
pub fn rule(ui: &mut Ui) {
    let p = palette(ui);
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, p.border);
}

/// Vector icons (fonts on hand don't carry these symbols).
#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Search,
    Folder,
    File,
    App,
    ArrowDown,
    Check,
    Info,
    Warn,
    ChevronRight,
    ChevronDown,
    Sparkle,
}

pub fn draw(painter: &egui::Painter, rect: egui::Rect, icon: Icon, color: Color32) {
    use egui::{pos2, Shape};
    let c = rect.center();
    let s = rect.width().min(rect.height());
    let st = Stroke::new((s * 0.09).max(1.4), color);
    let at = |x: f32, y: f32| pos2(c.x + x * s, c.y + y * s);
    match icon {
        Icon::Search => {
            painter.circle_stroke(at(-0.08, -0.08), s * 0.26, st);
            painter.line_segment([at(0.12, 0.12), at(0.34, 0.34)], st);
        }
        Icon::Folder => {
            let body = egui::Rect::from_min_max(at(-0.40, -0.22), at(0.40, 0.32));
            painter.add(Shape::convex_polygon(
                vec![at(-0.40, -0.30), at(-0.10, -0.30), at(0.0, -0.20), at(-0.40, -0.20)],
                color,
                Stroke::NONE,
            ));
            painter.rect_filled(body, CornerRadius::same((s * 0.08) as u8), color);
        }
        Icon::File => {
            let pts = vec![at(-0.28, -0.38), at(0.10, -0.38), at(0.30, -0.18), at(0.30, 0.38), at(-0.28, 0.38), at(-0.28, -0.38)];
            painter.add(Shape::line(pts, st));
            painter.add(Shape::line(vec![at(0.10, -0.38), at(0.10, -0.18), at(0.30, -0.18)], st));
        }
        Icon::App => {
            let r = egui::Rect::from_center_size(c, Vec2::splat(s * 0.72));
            painter.rect_stroke(r, CornerRadius::same((s * 0.18) as u8), st, egui::StrokeKind::Middle);
            painter.circle_filled(c, s * 0.12, color);
        }
        Icon::ArrowDown => {
            painter.line_segment([at(0.0, -0.34), at(0.0, 0.26)], st);
            painter.add(Shape::line(vec![at(-0.24, 0.04), at(0.0, 0.28), at(0.24, 0.04)], st));
            painter.line_segment([at(-0.34, 0.40), at(0.34, 0.40)], st);
        }
        Icon::Check => {
            painter.add(Shape::line(vec![at(-0.28, 0.0), at(-0.08, 0.22), at(0.30, -0.22)], st));
        }
        Icon::Info => {
            painter.circle_stroke(c, s * 0.40, st);
            painter.line_segment([at(0.0, -0.04), at(0.0, 0.22)], st);
            painter.circle_filled(at(0.0, -0.20), st.width * 0.7, color);
        }
        Icon::Warn => {
            painter.add(Shape::convex_polygon(vec![at(0.0, -0.40), at(0.40, 0.34), at(-0.40, 0.34)], color.gamma_multiply(0.25), st));
            painter.line_segment([at(0.0, -0.12), at(0.0, 0.10)], st);
            painter.circle_filled(at(0.0, 0.22), st.width * 0.7, color);
        }
        Icon::ChevronRight => {
            painter.add(Shape::line(vec![at(-0.10, -0.24), at(0.14, 0.0), at(-0.10, 0.24)], st));
        }
        Icon::ChevronDown => {
            painter.add(Shape::line(vec![at(-0.24, -0.10), at(0.0, 0.14), at(0.24, -0.10)], st));
        }
        Icon::Sparkle => {
            let k = 0.11;
            painter.add(Shape::convex_polygon(
                vec![at(0.0, -0.40), at(k, -k), at(0.40, 0.0), at(k, k), at(0.0, 0.40), at(-k, k), at(-0.40, 0.0), at(-k, -k)],
                color,
                Stroke::NONE,
            ));
        }
    }
}

/// An icon-only button.
pub fn icon_button(ui: &mut Ui, icon: Icon, size: f32, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let p = palette(ui);
    if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(6), p.hover.gamma_multiply(1.6));
    }
    draw(ui.painter(), rect.shrink(size * 0.18), icon, if resp.hovered() { p.text } else { color });
    resp
}

/// An icon in a tinted rounded tile.
pub fn icon_tile(ui: &mut Ui, size: f32, icon: Icon, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same((size * 0.25) as u8), color.gamma_multiply(0.15));
    draw(ui.painter(), rect.shrink(size * 0.24), icon, color);
    resp
}
