//! Visual language: Material 3-style light theme with a four-colour accent.
//!
//! This is styling only. The app carries no Google logo or trademarks.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Margin, RichText, Stroke, Visuals,
    style::{Selection, WidgetVisuals},
};

pub const BACKGROUND: Color32 = Color32::from_rgb(0xF8, 0xF9, 0xFA);
pub const SURFACE: Color32 = Color32::WHITE;
pub const OUTLINE: Color32 = Color32::from_rgb(0xDA, 0xDC, 0xE0);
pub const TEXT: Color32 = Color32::from_rgb(0x20, 0x21, 0x24);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x5F, 0x63, 0x68);

pub const BLUE: Color32 = Color32::from_rgb(0x1A, 0x73, 0xE8);
pub const BLUE_CONTAINER: Color32 = Color32::from_rgb(0xE8, 0xF0, 0xFE);
pub const RED: Color32 = Color32::from_rgb(0xEA, 0x43, 0x35);
pub const RED_CONTAINER: Color32 = Color32::from_rgb(0xFC, 0xE8, 0xE6);
pub const YELLOW: Color32 = Color32::from_rgb(0xFB, 0xBC, 0x04);
pub const YELLOW_CONTAINER: Color32 = Color32::from_rgb(0xFE, 0xF7, 0xE0);
pub const GREEN: Color32 = Color32::from_rgb(0x34, 0xA8, 0x53);
pub const GREEN_CONTAINER: Color32 = Color32::from_rgb(0xE6, 0xF4, 0xEA);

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

/// Installs the theme on the egui context.
pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    let mut visuals = Visuals::light();
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = SURFACE;
    visuals.override_text_color = Some(TEXT);
    visuals.selection = Selection {
        bg_fill: BLUE_CONTAINER,
        stroke: Stroke::new(1.0, BLUE),
    };
    visuals.hyperlink_color = BLUE;

    let radius = CornerRadius::same(PILL_RADIUS);
    let widget = |fill: Color32, stroke: Color32| WidgetVisuals {
        bg_fill: fill,
        weak_bg_fill: fill,
        bg_stroke: Stroke::new(1.0, stroke),
        corner_radius: radius,
        fg_stroke: Stroke::new(1.0, TEXT),
        expansion: 0.0,
    };
    visuals.widgets.noninteractive = widget(SURFACE, OUTLINE);
    visuals.widgets.inactive = widget(SURFACE, OUTLINE);
    visuals.widgets.hovered = widget(BLUE_CONTAINER, BLUE);
    visuals.widgets.active = widget(BLUE_CONTAINER, BLUE);
    visuals.widgets.open = widget(SURFACE, OUTLINE);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = egui::vec2(12.0, 12.0);
    style.spacing.button_padding = egui::vec2(20.0, 10.0);
    ctx.set_global_style(style);
}

/// White rounded surface with a hairline border.
pub fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, OUTLINE))
        .corner_radius(CARD_RADIUS)
        .inner_margin(Margin::same(24))
}

/// Filled blue pill, the primary call to action.
pub fn primary_button(label: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label.to_string()).color(SURFACE).family(medium()))
        .fill(BLUE)
        .stroke(Stroke::NONE)
        .corner_radius(PILL_RADIUS)
        .min_size(egui::vec2(120.0, 40.0))
}

/// Filled red pill for destructive actions.
pub fn danger_button(label: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label.to_string()).color(SURFACE).family(medium()))
        .fill(RED)
        .stroke(Stroke::NONE)
        .corner_radius(PILL_RADIUS)
        .min_size(egui::vec2(120.0, 40.0))
}

/// Outlined pill for secondary actions.
pub fn outlined_button(label: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label.to_string()).color(BLUE).family(medium()))
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, OUTLINE))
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

pub fn heading(text: &str) -> RichText {
    RichText::new(text).size(26.0).family(medium()).color(TEXT)
}

pub fn body(text: &str) -> RichText {
    RichText::new(text).size(15.0).color(TEXT_MUTED)
}

pub fn caption(text: &str) -> RichText {
    RichText::new(text).size(13.0).color(TEXT_MUTED)
}
