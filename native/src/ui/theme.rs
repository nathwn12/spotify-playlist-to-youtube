use std::path::PathBuf;

use rune::Color;

pub fn canvas() -> Color {
    Color::srgb_u8(0x10, 0x11, 0x14)
}
pub fn surface() -> Color {
    Color::srgb_u8(0x16, 0x18, 0x1C)
}
pub fn raised() -> Color {
    Color::srgb_u8(0x1C, 0x1F, 0x24)
}
pub fn line() -> Color {
    Color::srgb_u8(0x62, 0x67, 0x6F)
}
pub fn ink() -> Color {
    Color::srgb_u8(0xE9, 0xEA, 0xEC)
}
pub fn muted() -> Color {
    Color::srgb_u8(0x9A, 0xA0, 0xA8)
}
pub fn attention() -> Color {
    Color::srgb_u8(0xE0, 0xA0, 0x40)
}
pub fn failed() -> Color {
    Color::srgb_u8(0xE0, 0x6C, 0x6C)
}
pub fn done() -> Color {
    Color::srgb_u8(0x7F, 0xBF, 0x8F)
}
pub const FALLBACK_ACCENT: [u8; 3] = [0xD8, 0xB2, 0x6A];

pub const ROW_HEIGHT: f32 = 34.0;

pub fn focus_ring() -> Color {
    accent_color(FALLBACK_ACCENT)
}

pub fn accent_color(rgb: [u8; 3]) -> Color {
    Color::srgb_u8(rgb[0], rgb[1], rgb[2])
}

pub fn font_families(
    ui_candidates: &[PathBuf],
    mono_candidates: &[PathBuf],
) -> (Option<PathBuf>, Option<PathBuf>) {
    let ui = ui_candidates.iter().find(|path| path.is_file()).cloned();
    let mono = mono_candidates.iter().find(|path| path.is_file()).cloned();
    (ui, mono)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_fonts_fall_back_when_system_paths_are_missing() {
        let (ui, mono) = font_families(&[], &[]);
        assert!(ui.is_none());
        assert!(mono.is_none());
    }

    #[test]
    fn palettes_keep_the_calm_base() {
        assert_eq!(canvas(), Color::srgb_u8(0x10, 0x11, 0x14));
        assert_eq!(FALLBACK_ACCENT, [0xD8, 0xB2, 0x6A]);
        assert_eq!(focus_ring(), Color::srgb_u8(0xD8, 0xB2, 0x6A));
    }
}
