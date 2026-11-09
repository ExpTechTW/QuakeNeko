//! Perceptual colour maps as exact 256-entry lookup tables.
//!
//! The tables for viridis, magma, inferno, plasma and cividis are matplotlib's
//! (`_cm_listed.py`), turbo is Google's published 256-entry table; grayscale is
//! a linear ramp in sRGB. Entries are sRGB components in `0..=1`; byte values
//! are rounded (`(v * 255).round()`), which reproduces the well-known hex codes
//! (viridis starts at `#440154` and ends at `#fde725`).

use crate::colormap_data::{CIVIDIS, INFERNO, MAGMA, PLASMA, TURBO, VIRIDIS};
use egui::Color32;
use serde::{Deserialize, Serialize};

/// Number of entries in every lookup table.
pub const LUT_SIZE: usize = 256;

/// A named colour map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ColorMap {
    #[default]
    Viridis,
    Magma,
    Inferno,
    Plasma,
    Turbo,
    Cividis,
    Grayscale,
}

impl ColorMap {
    /// Every colour map, in menu order.
    pub const ALL: [ColorMap; 7] = [
        ColorMap::Viridis,
        ColorMap::Magma,
        ColorMap::Inferno,
        ColorMap::Plasma,
        ColorMap::Turbo,
        ColorMap::Cividis,
        ColorMap::Grayscale,
    ];

    /// Lower-case display name (`"viridis"`, …).
    pub fn name(self) -> &'static str {
        match self {
            ColorMap::Viridis => "viridis",
            ColorMap::Magma => "magma",
            ColorMap::Inferno => "inferno",
            ColorMap::Plasma => "plasma",
            ColorMap::Turbo => "turbo",
            ColorMap::Cividis => "cividis",
            ColorMap::Grayscale => "grayscale",
        }
    }

    /// Parses a name as returned by [`ColorMap::name`] (case-insensitive;
    /// `"gray"`/`"grey"`/`"greyscale"` are accepted for grayscale).
    pub fn from_name(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        match s.as_str() {
            "gray" | "grey" | "greyscale" => Some(ColorMap::Grayscale),
            _ => Self::ALL.into_iter().find(|c| c.name() == s),
        }
    }

    /// Entry `i` (clamped to `0..=255`) as sRGB floats in `0..=1`.
    pub fn entry_f32(self, i: usize) -> [f32; 3] {
        let i = i.min(LUT_SIZE - 1);
        match self {
            ColorMap::Viridis => VIRIDIS[i],
            ColorMap::Magma => MAGMA[i],
            ColorMap::Inferno => INFERNO[i],
            ColorMap::Plasma => PLASMA[i],
            ColorMap::Turbo => TURBO[i],
            ColorMap::Cividis => CIVIDIS[i],
            ColorMap::Grayscale => {
                let v = i as f32 / (LUT_SIZE - 1) as f32;
                [v, v, v]
            }
        }
    }

    /// Entry `i` (clamped) as sRGB bytes.
    pub fn entry_u8(self, i: usize) -> [u8; 3] {
        self.entry_f32(i).map(to_byte)
    }

    /// The full table as opaque sRGB bytes, `[r, g, b, 255]` per entry — the
    /// layout uploaded to the GPU as a 256×1 texture.
    pub fn lut_rgba8(self) -> [[u8; 4]; LUT_SIZE] {
        std::array::from_fn(|i| {
            let [r, g, b] = self.entry_u8(i);
            [r, g, b, 255]
        })
    }

    /// The table entry nearest to `t` in `0..=1` (clamped; NaN maps to 0).
    pub fn sample(self, t: f32) -> Color32 {
        let [r, g, b] = self.entry_u8(lut_index(t));
        Color32::from_rgb(r, g, b)
    }

    /// Like [`ColorMap::sample`] but linearly interpolated between entries.
    pub fn sample_smooth(self, t: f32) -> Color32 {
        let t = if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) };
        let x = t * (LUT_SIZE - 1) as f32;
        let i = (x.floor() as usize).min(LUT_SIZE - 2);
        let f = x - i as f32;
        let a = self.entry_f32(i);
        let b = self.entry_f32(i + 1);
        let c: [u8; 3] = std::array::from_fn(|k| to_byte(a[k] + (b[k] - a[k]) * f));
        Color32::from_rgb(c[0], c[1], c[2])
    }
}

/// The LUT index for `t` in `0..=1`: `round(t * 255)`, clamped; NaN → 0.
pub fn lut_index(t: f32) -> usize {
    if t.is_nan() {
        return 0;
    }
    (t.clamp(0.0, 1.0) * (LUT_SIZE - 1) as f32).round() as usize
}

fn to_byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(c: [u8; 3]) -> String {
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    }

    #[test]
    fn known_endpoints_and_midpoints() {
        // (map, first, entry 128, last) — matplotlib `cmap(i, bytes)` rounded.
        let cases = [
            (ColorMap::Viridis, "#440154", "#21918c", "#fde725"),
            (ColorMap::Magma, "#000004", "#b73779", "#fcfdbf"),
            (ColorMap::Inferno, "#000004", "#bc3754", "#fcffa4"),
            (ColorMap::Plasma, "#0d0887", "#cc4778", "#f0f921"),
            (ColorMap::Cividis, "#00224e", "#7d7c78", "#fee838"),
            (ColorMap::Turbo, "#30123b", "#a4fc3c", "#7a0403"),
            (ColorMap::Grayscale, "#000000", "#808080", "#ffffff"),
        ];
        for (m, first, mid, last) in cases {
            assert_eq!(hex(m.entry_u8(0)), first, "{m:?} first");
            assert_eq!(hex(m.entry_u8(128)), mid, "{m:?} mid");
            assert_eq!(hex(m.entry_u8(255)), last, "{m:?} last");
        }
    }

    #[test]
    fn exact_float_entries() {
        assert_eq!(
            ColorMap::Viridis.entry_f32(0),
            [0.267004, 0.004874, 0.329415]
        );
        assert_eq!(
            ColorMap::Viridis.entry_f32(255),
            [0.993248, 0.906157, 0.143936]
        );
        assert_eq!(ColorMap::Magma.entry_f32(0), [0.001462, 0.000466, 0.013866]);
        assert_eq!(ColorMap::Turbo.entry_f32(0), [0.18995, 0.07176, 0.23217]);
        assert_eq!(ColorMap::Grayscale.entry_f32(51), [0.2, 0.2, 0.2]);
        // Out-of-range indices clamp.
        assert_eq!(
            ColorMap::Viridis.entry_f32(9999),
            ColorMap::Viridis.entry_f32(255)
        );
    }

    #[test]
    fn sample_clamps_and_handles_nan() {
        let m = ColorMap::Viridis;
        assert_eq!(m.sample(-1.0), m.sample(0.0));
        assert_eq!(m.sample(2.0), m.sample(1.0));
        assert_eq!(m.sample(f32::NAN), m.sample(0.0));
        assert_eq!(m.sample(0.5), {
            let [r, g, b] = m.entry_u8(128);
            Color32::from_rgb(r, g, b)
        });
        assert_eq!(lut_index(0.0), 0);
        assert_eq!(lut_index(1.0), 255);
        assert_eq!(lut_index(0.5), 128);
    }

    #[test]
    fn smooth_sampling_interpolates() {
        let m = ColorMap::Grayscale;
        assert_eq!(m.sample_smooth(0.0), Color32::from_rgb(0, 0, 0));
        assert_eq!(m.sample_smooth(1.0), Color32::from_rgb(255, 255, 255));
        // A grayscale ramp interpolates to within one byte of t·255.
        for k in 0..=100 {
            let t = k as f32 / 100.0;
            let c = m.sample_smooth(t);
            assert!((c.r() as f32 - t * 255.0).abs() <= 1.0, "t = {t}");
        }
        assert_eq!(m.sample_smooth(f32::NAN), m.sample_smooth(0.0));
        assert_eq!(
            ColorMap::Viridis.sample_smooth(1.0),
            ColorMap::Viridis.sample(1.0)
        );
    }

    #[test]
    fn names_round_trip() {
        for m in ColorMap::ALL {
            assert_eq!(ColorMap::from_name(m.name()), Some(m));
            assert_eq!(ColorMap::from_name(&m.name().to_uppercase()), Some(m));
        }
        assert_eq!(ColorMap::from_name("grey"), Some(ColorMap::Grayscale));
        assert_eq!(ColorMap::from_name("jet"), None);
    }

    #[test]
    fn lut_rgba8_layout() {
        let lut = ColorMap::Plasma.lut_rgba8();
        assert_eq!(lut.len(), LUT_SIZE);
        assert_eq!(lut[0], [13, 8, 135, 255]);
        assert!(lut.iter().all(|c| c[3] == 255));
    }

    #[test]
    fn maps_are_monotonic_in_lightness_where_expected() {
        // Perceptually uniform maps rise in luma from start to end.
        for m in [
            ColorMap::Viridis,
            ColorMap::Magma,
            ColorMap::Inferno,
            ColorMap::Plasma,
            ColorMap::Cividis,
        ] {
            let luma = |i: usize| {
                let [r, g, b] = m.entry_f32(i);
                0.2126 * r + 0.7152 * g + 0.0722 * b
            };
            assert!(luma(255) > luma(128) && luma(128) > luma(0), "{m:?}");
        }
    }
}
