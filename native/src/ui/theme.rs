use std::path::{Path, PathBuf};

use eframe::egui::{
    self, style::WidgetVisuals, Color32, CornerRadius, FontData, FontDefinitions, FontFamily,
    Margin, Sense, Stroke, TextStyle,
};

pub const CANVAS: Color32 = Color32::from_rgb(0x10, 0x11, 0x14);
pub const SURFACE: Color32 = Color32::from_rgb(0x16, 0x18, 0x1C);
pub const RAISED: Color32 = Color32::from_rgb(0x1C, 0x1F, 0x24);
pub const LINE: Color32 = Color32::from_rgb(0x24, 0x27, 0x2D);
pub const INK: Color32 = Color32::from_rgb(0xE9, 0xEA, 0xEC);
pub const MUTED: Color32 = Color32::from_rgb(0x9A, 0xA0, 0xA8);
pub const FAINT: Color32 = Color32::from_rgb(0x6C, 0x72, 0x7B);
pub const ATTENTION: Color32 = Color32::from_rgb(0xE0, 0xA0, 0x40);
pub const FAILED: Color32 = Color32::from_rgb(0xE0, 0x6C, 0x6C);
pub const DONE: Color32 = Color32::from_rgb(0x7F, 0xBF, 0x8F);
pub const FALLBACK_ACCENT: [u8; 3] = [0xD8, 0xB2, 0x6A];

pub const WINDOW_RADIUS: u8 = 10;
pub const CONTROL_RADIUS: u8 = 6;
pub const CHIP_RADIUS: u8 = 4;
pub const ROW_HEIGHT: f32 = 34.0;
pub const HIT: f32 = 40.0;

pub fn accent_color(rgb: [u8; 3]) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

pub fn font_families(
    ui_candidates: &[PathBuf],
    mono_candidates: &[PathBuf],
) -> (Option<PathBuf>, Option<PathBuf>) {
    let ui = ui_candidates.iter().find(|path| path.is_file()).cloned();
    let mono = mono_candidates.iter().find(|path| path.is_file()).cloned();
    (ui, mono)
}

pub fn font_definitions(ui_path: Option<&Path>, mono_path: Option<&Path>) -> FontDefinitions {
    let mut definitions = FontDefinitions::default();
    let fallback_ui = definitions
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let fallback_mono = definitions
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();
    if let Some(path) = ui_path {
        if let Ok(bytes) = std::fs::read(path) {
            definitions
                .font_data
                .insert("ui".to_owned(), FontData::from_owned(bytes).into());
            let mut families = vec!["ui".to_owned()];
            families.extend(fallback_ui);
            definitions
                .families
                .insert(FontFamily::Proportional, families);
        }
    }
    if let Some(path) = mono_path {
        if let Ok(bytes) = std::fs::read(path) {
            definitions
                .font_data
                .insert("num".to_owned(), FontData::from_owned(bytes).into());
            let mut families = vec!["num".to_owned()];
            families.extend(fallback_mono);
            definitions.families.insert(FontFamily::Monospace, families);
        }
    }
    definitions
}

pub fn system_fonts() -> FontDefinitions {
    let ui_candidates = [
        PathBuf::from(r"C:WindowsFontsSegUIVar.ttf"),
        PathBuf::from(r"C:WindowsFontssegoeui.ttf"),
        PathBuf::from(r"C:WindowsFontssegoeuib.ttf"),
    ];
    let mono_candidates = [
        PathBuf::from(r"C:WindowsFontsconsola.ttf"),
        PathBuf::from(r"C:WindowsFontsCascadiaMono.ttf"),
    ];
    let (ui, mono) = font_families(&ui_candidates, &mono_candidates);
    font_definitions(ui.as_deref(), mono.as_deref())
}

pub fn apply(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals.dark_mode = true;
    style.visuals.window_fill = CANVAS;
    style.visuals.panel_fill = SURFACE;
    style.visuals.extreme_bg_color = RAISED;
    style.visuals.faint_bg_color = RAISED;
    style.visuals.code_bg_color = RAISED;
    style.visuals.override_text_color = Some(INK);
    style.visuals.weak_text_color = Some(FAINT);
    style.visuals.warn_fg_color = ATTENTION;
    style.visuals.error_fg_color = FAILED;
    style.visuals.hyperlink_color = accent_color(FALLBACK_ACCENT);
    style.visuals.selection.bg_fill = RAISED;
    style.visuals.selection.stroke = Stroke::new(1.0_f32, accent_color(FALLBACK_ACCENT));
    style.visuals.window_corner_radius = CornerRadius::same(WINDOW_RADIUS);
    style.visuals.menu_corner_radius = CornerRadius::same(WINDOW_RADIUS);

    let base = WidgetVisuals {
        bg_fill: RAISED,
        weak_bg_fill: RAISED,
        bg_stroke: Stroke::new(1.0_f32, LINE),
        corner_radius: CornerRadius::same(CONTROL_RADIUS),
        fg_stroke: Stroke::new(1.0_f32, INK),
        expansion: 0.0,
    };
    style.visuals.widgets.noninteractive = WidgetVisuals {
        bg_stroke: Stroke::new(1.0_f32, LINE),
        fg_stroke: Stroke::new(1.0_f32, MUTED),
        ..base
    };
    style.visuals.widgets.inactive = base;
    style.visuals.widgets.hovered = WidgetVisuals {
        weak_bg_fill: RAISED,
        bg_stroke: Stroke::new(1.0_f32, MUTED),
        fg_stroke: Stroke::new(1.0_f32, INK),
        ..base
    };
    style.visuals.widgets.active = WidgetVisuals {
        weak_bg_fill: RAISED,
        bg_stroke: Stroke::new(1.0_f32, accent_color(FALLBACK_ACCENT)),
        fg_stroke: Stroke::new(1.0_f32, accent_color(FALLBACK_ACCENT)),
        ..base
    };
    style.visuals.widgets.open = style.visuals.widgets.active;

    style
        .text_styles
        .insert(TextStyle::Body, eframe::egui::FontId::proportional(13.5));
    style
        .text_styles
        .insert(TextStyle::Button, eframe::egui::FontId::proportional(13.5));
    style
        .text_styles
        .insert(TextStyle::Small, eframe::egui::FontId::proportional(11.0));
    style
        .text_styles
        .insert(TextStyle::Heading, eframe::egui::FontId::proportional(19.0));
    style
        .text_styles
        .insert(TextStyle::Monospace, eframe::egui::FontId::monospace(12.0));
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    ctx.set_style(style);
}

pub fn card(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0_f32, LINE))
        .corner_radius(CornerRadius::same(WINDOW_RADIUS))
        .inner_margin(Margin::same(12))
        .outer_margin(Margin::symmetric(0, 6))
        .show(ui, body);
}

pub fn pill(ui: &mut egui::Ui, text: &str, fill: Color32, ink: Color32) {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(CHIP_RADIUS))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(eframe::egui::RichText::new(text).small().color(ink));
        });
}

pub fn label(ui: &mut egui::Ui, text: &str) {
    ui.label(eframe::egui::RichText::new(text).color(MUTED));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_fonts_fall_back_when_system_paths_are_missing() {
        let (ui, mono) = font_families(&[], &[]);
        assert!(ui.is_none());
        assert!(mono.is_none());
        let definitions = font_definitions(None, None);
        assert!(!definitions
            .families
            .get(&FontFamily::Proportional)
            .unwrap()
            .is_empty());
        assert!(!definitions
            .families
            .get(&FontFamily::Monospace)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn palettes_keep_the_calm_base() {
        assert_eq!(CANVAS, Color32::from_rgb(0x10, 0x11, 0x14));
        assert_eq!(FALLBACK_ACCENT, [0xD8, 0xB2, 0x6A]);
    }
}

pub fn mono(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.label(eframe::egui::RichText::new(text).monospace().color(color));
}
