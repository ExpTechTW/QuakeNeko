//! The basemap's look: DPIP's `MapColors` palettes (`lib/shared/map/map_style.dart`)
//! and the township label rules.

use egui::Color32;
use serde::{Deserialize, Serialize};

/// Which palette the map uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MapTheme {
    /// Follow the egui theme (`Visuals::dark_mode`).
    #[default]
    Auto,
    /// Always dark.
    Dark,
    /// Always light.
    Light,
}

impl MapTheme {
    /// Whether the map is dark under `ui_dark` (the egui theme).
    pub fn is_dark(self, ui_dark: bool) -> bool {
        match self {
            MapTheme::Auto => ui_dark,
            MapTheme::Dark => true,
            MapTheme::Light => false,
        }
    }
}

/// One brightness's cartographic colours (DPIP `MapPalette`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapPalette {
    /// Sea / canvas behind the land.
    pub background: Color32,
    /// Land, county and town fills.
    pub fill: Color32,
    /// County borders.
    pub outline: Color32,
    /// Township borders (drawn at 0.7 opacity).
    pub town_outline: Color32,
    /// Township name text.
    pub label: Color32,
    /// Township name halo.
    pub label_halo: Color32,
}

impl MapPalette {
    /// Dark-mode cartography (the default disaster-map look).
    pub const DARK: MapPalette = MapPalette {
        background: Color32::from_rgb(0x1f, 0x20, 0x25),
        fill: Color32::from_rgb(0x3F, 0x40, 0x45),
        outline: Color32::from_rgb(0xa9, 0xb4, 0xbc),
        town_outline: Color32::from_rgb(0x6A, 0x6B, 0x72),
        label: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        label_halo: Color32::from_rgb(0x00, 0x00, 0x00),
    };

    /// Light-mode cartography: pale sea, mid-grey land.
    pub const LIGHT: MapPalette = MapPalette {
        background: Color32::from_rgb(0xE0, 0xE0, 0xE0),
        fill: Color32::from_rgb(0xAD, 0xAD, 0xAD),
        outline: Color32::from_rgb(0x6B, 0x6B, 0x6B),
        town_outline: Color32::from_rgb(0x9A, 0x9A, 0x9A),
        label: Color32::from_rgb(0x14, 0x14, 0x14),
        label_halo: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    };

    /// The palette for a brightness.
    pub fn of(dark: bool) -> MapPalette {
        if dark { Self::DARK } else { Self::LIGHT }
    }
}

/// Township outline width (logical px) and opacity (DPIP's base style).
pub const TOWN_OUTLINE: (f32, f32) = (0.4, 0.7);
/// County outline width (logical px).
pub const COUNTY_OUTLINE_WIDTH: f32 = 1.0;
/// Township labels start placing at this zoom…
pub const TOWN_LABEL_MIN_ZOOM: f64 = 8.5;
/// …and are fully opaque from this one.
pub const TOWN_LABEL_FADE_ZOOM: f64 = 9.5;
/// Township label halo width, logical px.
pub const TOWN_LABEL_HALO: f32 = 1.2;
/// Space kept clear around each placed label, logical px.
pub const LABEL_PADDING: f32 = 2.0;

/// Township label size at `zoom`: 10 px at 8.5 growing to 12.5 px at 12.
pub fn town_label_size(zoom: f64) -> f32 {
    let t = ((zoom - TOWN_LABEL_MIN_ZOOM) / (12.0 - TOWN_LABEL_MIN_ZOOM)).clamp(0.0, 1.0);
    (10.0 + t * 2.5) as f32
}

/// Township label opacity at `zoom` (0 below the minimum).
pub fn town_label_opacity(zoom: f64) -> f32 {
    ((zoom - TOWN_LABEL_MIN_ZOOM) / (TOWN_LABEL_FADE_ZOOM - TOWN_LABEL_MIN_ZOOM)).clamp(0.0, 1.0)
        as f32
}

/// `0xRRGGBB` as an opaque colour.
pub fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// A colour as premultiplied gamma-space floats with `opacity` applied.
pub fn premul(c: Color32, opacity: f32) -> [f32; 4] {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    let alpha = f32::from(a) / 255.0 * opacity.clamp(0.0, 1.0);
    [
        f32::from(r) / 255.0 * alpha,
        f32::from(g) / 255.0 * alpha,
        f32::from(b) / 255.0 * alpha,
        alpha,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palettes_are_dpips() {
        assert_eq!(MapPalette::of(true).background, hex(0x1f2025));
        assert_eq!(MapPalette::of(true).fill, hex(0x3F4045));
        assert_eq!(MapPalette::of(false).fill, hex(0xADADAD));
        assert_eq!(MapPalette::of(false).label, hex(0x141414));
        assert!(MapTheme::Auto.is_dark(true) && !MapTheme::Auto.is_dark(false));
        assert!(MapTheme::Dark.is_dark(false) && !MapTheme::Light.is_dark(true));
    }

    #[test]
    fn town_labels_fade_in_and_grow() {
        assert_eq!(town_label_opacity(8.0), 0.0);
        assert!((town_label_opacity(9.0) - 0.5).abs() < 1e-6);
        assert_eq!(town_label_opacity(10.0), 1.0);
        assert_eq!(town_label_size(8.0), 10.0);
        assert_eq!(town_label_size(12.0), 12.5);
        assert_eq!(town_label_size(15.0), 12.5);
    }

    #[test]
    fn premultiplied_colours() {
        let c = premul(Color32::from_rgb(255, 0, 0), 0.25);
        assert!((c[0] - 0.25).abs() < 1e-6 && (c[3] - 0.25).abs() < 1e-6);
        assert_eq!(premul(Color32::WHITE, 2.0)[3], 1.0);
    }
}
