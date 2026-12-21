//! Visual language: Material 3-style themes (light and dark) with a four-colour accent.
//!
//! This is styling only. The app carries no Google logo or trademarks.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Margin, RichText, Stroke, Visuals,
    style::{Selection, WidgetVisuals},
};

static DARK: AtomicBool = AtomicBool::new(false);

/// Switches the palette used by every helper in this module.
pub fn set_dark(dark: bool) {
    DARK.store(dark, Ordering::Relaxed);
}

pub fn is_dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

/// Picks the light or dark value of a colour pair.
fn pick(light: Color32, dark: Color32) -> Color32 {
    if is_dark() { dark } else { light }
}

pub fn background() -> Color32 {
    pick(Color32::from_rgb(0xF8, 0xF9, 0xFA), Color32::from_rgb(0x1B, 0x1C, 0x1F))
}
pub fn surface() -> Color32 {
    pick(Color32::WHITE, Color32::from_rgb(0x26, 0x27, 0x2B))
}
pub fn outline() -> Color32 {
    pick(Color32::from_rgb(0xDA, 0xDC, 0xE0), Color32::from_rgb(0x44, 0x47, 0x4D))
}
pub fn text() -> Color32 {
    pick(Color32::from_rgb(0x20, 0x21, 0x24), Color32::from_rgb(0xE8, 0xEA, 0xED))
}
pub fn text_muted() -> Color32 {
    pick(Color32::from_rgb(0x5F, 0x63, 0x68), Color32::from_rgb(0x9A, 0xA0, 0xA6))
}
pub fn blue() -> Color32 {
    pick(Color32::from_rgb(0x1A, 0x73, 0xE8), Color32::from_rgb(0x8A, 0xB4, 0xF8))
}
pub fn blue_container() -> Color32 {
    pick(Color32::from_rgb(0xE8, 0xF0, 0xFE), Color32::from_rgb(0x1F, 0x35, 0x52))
}
pub fn red() -> Color32 {
    pick(Color32::from_rgb(0xEA, 0x43, 0x35), Color32::from_rgb(0xF2, 0x8B, 0x82))
}
pub fn red_container() -> Color32 {
    pick(Color32::from_rgb(0xFC, 0xE8, 0xE6), Color32::from_rgb(0x5A, 0x2A, 0x27))
}
pub fn yellow() -> Color32 {
    pick(Color32::from_rgb(0xF9, 0xAB, 0x00), Color32::from_rgb(0xFD, 0xD6, 0x63))
}
pub fn yellow_container() -> Color32 {
    pick(Color32::from_rgb(0xFE, 0xF7, 0xE0), Color32::from_rgb(0x4D, 0x40, 0x18))
}
pub fn green() -> Color32 {
    pick(Color32::from_rgb(0x1E, 0x8E, 0x3E), Color32::from_rgb(0x81, 0xC9, 0x95))
}
pub fn green_container() -> Color32 {
    pick(Color32::from_rgb(0xE6, 0xF4, 0xEA), Color32::from_rgb(0x1E, 0x43, 0x2A))
}
/// Text drawn on top of a filled accent colour.
pub fn on_accent() -> Color32 {
    pick(Color32::WHITE, Color32::from_rgb(0x10, 0x1B, 0x2E))
}

/// Corner radius for cards and dialogs.
pub const CARD_RADIUS: u8 = 16;
/// Corner radius that makes buttons fully rounded pills.
pub const PILL_RADIUS: u8 = 20;

/// Medium weight of the bundled Roboto, used for headings and emphasis.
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

/// Installs fonts and the current palette on the egui context.
pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    let mut visuals = if is_dark() { Visuals::dark() } else { Visuals::light() };
    visuals.panel_fill = background();
    visuals.window_fill = surface();
    visuals.override_text_color = Some(text());
    visuals.selection = Selection {
        bg_fill: blue_container(),
        stroke: Stroke::new(1.0, blue()),
    };
    visuals.hyperlink_color = blue();

    let radius = CornerRadius::same(PILL_RADIUS);
    let widget = |fill: Color32, stroke: Color32| WidgetVisuals {
        bg_fill: fill,
        weak_bg_fill: fill,
        bg_stroke: Stroke::new(1.0, stroke),
        corner_radius: radius,
        fg_stroke: Stroke::new(1.0, text()),
        expansion: 0.0,
    };
    visuals.widgets.noninteractive = widget(surface(), outline());
    visuals.widgets.inactive = widget(surface(), outline());
    visuals.widgets.hovered = widget(blue_container(), blue());
    visuals.widgets.active = widget(blue_container(), blue());
    visuals.widgets.open = widget(surface(), outline());
    ctx.set_visuals(visuals);

    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = egui::vec2(12.0, 12.0);
    style.spacing.button_padding = egui::vec2(20.0, 10.0);
    ctx.set_global_style(style);
}

/// White rounded surface with a hairline border.
pub fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(surface())
        .stroke(Stroke::new(1.0, outline()))
        .corner_radius(CARD_RADIUS)
        .inner_margin(Margin::same(24))
}

/// Filled blue pill, the primary call to action.
pub fn primary_button(label: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label.to_string()).color(on_accent()).family(medium()))
        .fill(blue())
        .stroke(Stroke::NONE)
        .corner_radius(PILL_RADIUS)
        .min_size(egui::vec2(120.0, 40.0))
}

/// Filled red pill for destructive actions.
pub fn danger_button(label: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label.to_string()).color(on_accent()).family(medium()))
        .fill(red())
        .stroke(Stroke::NONE)
        .corner_radius(PILL_RADIUS)
        .min_size(egui::vec2(120.0, 40.0))
}

/// Outlined pill for secondary actions.
pub fn outlined_button(label: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label.to_string()).color(blue()).family(medium()))
        .fill(surface())
        .stroke(Stroke::new(1.0, outline()))
        .corner_radius(PILL_RADIUS)
        .min_size(egui::vec2(120.0, 40.0))
}

/// Small coloured banner used for notices and warnings.
pub fn banner(fill: Color32, accent: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, accent.gamma_multiply(0.5)))
        .corner_radius(12)
        .inner_margin(Margin::symmetric(16, 12))
}

pub fn heading(label: &str) -> RichText {
    RichText::new(label).size(26.0).family(medium()).color(text())
}

pub fn body(label: &str) -> RichText {
    RichText::new(label).size(15.0).color(text_muted())
}

pub fn caption(label: &str) -> RichText {
    RichText::new(label).size(13.0).color(text_muted())
}
