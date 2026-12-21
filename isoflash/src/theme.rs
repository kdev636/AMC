//! Windows 11-style design system: Fluent colours, rounded cards, animated controls.
//!
//! This is styling only. It uses no Microsoft logos or trademarks.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Margin, Response, RichText, Sense, Stroke,
    StrokeKind, Vec2, Visuals,
};

static DARK: AtomicBool = AtomicBool::new(true);

pub fn set_dark(dark: bool) {
    DARK.store(dark, Ordering::Relaxed);
}

pub fn is_dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

fn pick(light: Color32, dark: Color32) -> Color32 {
    if is_dark() { dark } else { light }
}

/// Mica-style window background.
pub fn mica() -> Color32 {
    pick(Color32::from_rgb(0xF3, 0xF3, 0xF3), Color32::from_rgb(0x20, 0x20, 0x20))
}
pub fn card() -> Color32 {
    pick(Color32::from_rgb(0xFF, 0xFF, 0xFF), Color32::from_rgb(0x2B, 0x2B, 0x2B))
}
pub fn card_hover() -> Color32 {
    pick(Color32::from_rgb(0xFA, 0xFA, 0xFA), Color32::from_rgb(0x32, 0x32, 0x32))
}
pub fn stroke() -> Color32 {
    pick(Color32::from_rgb(0xE5, 0xE5, 0xE5), Color32::from_rgb(0x3A, 0x3A, 0x3A))
}
pub fn text() -> Color32 {
    pick(Color32::from_rgb(0x1A, 0x1A, 0x1A), Color32::WHITE)
}
pub fn text2() -> Color32 {
    pick(Color32::from_rgb(0x5C, 0x5C, 0x5C), Color32::from_rgb(0xC5, 0xC5, 0xC5))
}
pub fn text3() -> Color32 {
    pick(Color32::from_rgb(0x8A, 0x8A, 0x8A), Color32::from_rgb(0x8F, 0x8F, 0x8F))
}
pub fn accent() -> Color32 {
    pick(Color32::from_rgb(0x00, 0x5F, 0xB8), Color32::from_rgb(0x60, 0xCD, 0xFF))
}
pub fn accent_hover() -> Color32 {
    pick(Color32::from_rgb(0x00, 0x4E, 0x98), Color32::from_rgb(0x88, 0xDA, 0xFF))
}
pub fn accent_soft() -> Color32 {
    pick(Color32::from_rgb(0xE5, 0xF1, 0xFB), Color32::from_rgb(0x1E, 0x3A, 0x4D))
}
pub fn on_accent() -> Color32 {
    pick(Color32::WHITE, Color32::from_rgb(0x00, 0x1C, 0x2E))
}
pub fn success() -> Color32 {
    pick(Color32::from_rgb(0x0F, 0x7B, 0x0F), Color32::from_rgb(0x6C, 0xCB, 0x5F))
}
pub fn success_soft() -> Color32 {
    pick(Color32::from_rgb(0xDF, 0xF6, 0xDD), Color32::from_rgb(0x1F, 0x3A, 0x1C))
}
pub fn danger() -> Color32 {
    pick(Color32::from_rgb(0xC4, 0x2B, 0x1C), Color32::from_rgb(0xFF, 0x99, 0xA4))
}
pub fn danger_soft() -> Color32 {
    pick(Color32::from_rgb(0xFD, 0xE7, 0xE9), Color32::from_rgb(0x4A, 0x22, 0x27))
}
pub fn warning() -> Color32 {
    pick(Color32::from_rgb(0x9D, 0x5D, 0x00), Color32::from_rgb(0xFC, 0xE1, 0x00))
}
pub fn warning_soft() -> Color32 {
    pick(Color32::from_rgb(0xFF, 0xF4, 0xCE), Color32::from_rgb(0x44, 0x3A, 0x10))
}

/// Corner radius for cards (Windows 11 uses 8 px).
pub const CARD_RADIUS: u8 = 8;
/// Corner radius for controls (4 px).
pub const CONTROL_RADIUS: u8 = 4;

pub fn medium() -> FontFamily {
    FontFamily::Name("medium".into())
}

/// Loads the bundled Roboto fonts (Apache-2.0, see assets/ROBOTO-LICENSE.txt).
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "roboto".into(),
        Arc::new(FontData::from_static(include_bytes!("../assets/Roboto-Regular.ttf"))),
    );
    fonts.font_data.insert(
        "roboto-medium".into(),
        Arc::new(FontData::from_static(include_bytes!("../assets/Roboto-Medium.ttf"))),
    );
    if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
        list.insert(0, "roboto".into());
    }
    fonts
        .families
        .insert(medium(), vec!["roboto-medium".into(), "roboto".into()]);
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    let mut visuals = if is_dark() { Visuals::dark() } else { Visuals::light() };
    visuals.panel_fill = mica();
    visuals.window_fill = card();
    visuals.window_stroke = Stroke::new(1.0, stroke());
    visuals.window_corner_radius = CornerRadius::same(CARD_RADIUS);
    visuals.override_text_color = Some(text());
    visuals.selection.bg_fill = accent_soft();
    visuals.selection.stroke = Stroke::new(1.0, accent());
    visuals.hyperlink_color = accent();
    ctx.set_visuals(visuals);

    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = egui::vec2(10.0, 10.0);
    ctx.set_global_style(style);
}

/// A Fluent card: rounded, hairline border, lifts its border on hover.
/// Paints into `rect` and returns the rect's hover response; `body` lays out the content.
pub fn paint_card(ui: &mut egui::Ui, rect: egui::Rect, id: &str, body: impl FnOnce(&mut egui::Ui)) -> Response {
    let response = ui.interact(rect, ui.make_persistent_id(id), Sense::hover());
    let hover = ui.ctx().animate_bool_with_time(response.id.with("hover"), response.hovered(), 0.14);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(CARD_RADIUS), card());
    let border = lerp_color(stroke(), accent().gamma_multiply(0.6), hover);
    painter.rect_stroke(
        rect,
        CornerRadius::same(CARD_RADIUS),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink(18.0))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    body(&mut child);
    response
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()), mix(a.a(), b.a()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    Danger,
    Subtle,
}

/// Animated Fluent button. Hover and press colours fade over a short time.
pub fn button(ui: &mut egui::Ui, label: &str, kind: Kind, enabled: bool, min_size: Vec2) -> Response {
    let (rect, response) = ui.allocate_exact_size(min_size, if enabled { Sense::click() } else { Sense::hover() });
    let hover = ui.ctx().animate_bool_with_time(response.id.with("hover"), response.hovered() && enabled, 0.12);
    let (fill, fg, border) = match kind {
        Kind::Primary => {
            let base = accent();
            (lerp_color(base, accent_hover(), hover), on_accent(), Color32::TRANSPARENT)
        }
        Kind::Danger => {
            let base = danger();
            (lerp_color(base, base.gamma_multiply(0.85), hover), Color32::WHITE, Color32::TRANSPARENT)
        }
        Kind::Secondary => (
            lerp_color(card(), card_hover(), hover),
            text(),
            lerp_color(stroke(), text3(), hover * 0.5),
        ),
        Kind::Subtle => (
            lerp_color(Color32::TRANSPARENT, pick(Color32::from_black_alpha(14), Color32::from_white_alpha(18)), hover),
            text(),
            Color32::TRANSPARENT,
        ),
    };
    let (fill, fg) = if enabled {
        (fill, fg)
    } else {
        (
            fill.gamma_multiply(0.45),
            fg.gamma_multiply(0.5),
        )
    };
    let painter = ui.painter_at(rect);
    let radius = CornerRadius::same(CONTROL_RADIUS);
    painter.rect_filled(rect, radius, fill);
    if border != Color32::TRANSPARENT {
        painter.rect_stroke(rect, radius, Stroke::new(1.0, border), StrokeKind::Inside);
    }
    let press_offset = if response.is_pointer_button_down_on() && enabled { 1.0 } else { 0.0 };
    painter.text(
        rect.center() + Vec2::new(0.0, press_offset),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::new(15.0, medium()),
        fg,
    );
    if enabled {
        ui.ctx().set_cursor_icon(if response.hovered() {
            egui::CursorIcon::PointingHand
        } else {
            egui::CursorIcon::Default
        });
    }
    response
}

pub fn heading(label: &str) -> RichText {
    RichText::new(label).size(22.0).family(medium()).color(text())
}

pub fn body(label: &str) -> RichText {
    RichText::new(label).size(14.0).color(text2())
}

pub fn caption(label: &str) -> RichText {
    RichText::new(label).size(12.5).color(text2())
}

pub fn label_strong(label: &str) -> RichText {
    RichText::new(label).size(15.0).family(medium()).color(text())
}

/// Small pill for statuses.
pub fn chip(ui: &mut egui::Ui, label: &str, fill: Color32, fg: Color32) {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(label).size(12.0).family(medium()).color(fg));
        });
}
