//! Every colour, width, font size and spacing the widgets use, in one
//! serialisable struct so an app's theme editor can drive it.
//!
//! Widths marked "physical px" are device pixels (crisp on HiDPI); all other
//! lengths are egui points.

use egui::{Color32, FontId};
use qn_core::Phase;
use serde::{Deserialize, Serialize};

/// How decimated envelopes (more than one sample per pixel column) are drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum EnvelopeStyle {
    /// Solid min…max bar per column (classic seismogram look).
    #[default]
    Solid,
    /// Upper and lower outline, optionally with a translucent fill between.
    Outline { fill: bool },
}

/// Visual settings shared by all widgets. `Default` is a modern dark theme;
/// see [`WaveStyle::light`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaveStyle {
    // --- surfaces ---
    /// Widget background.
    pub background: Color32,
    /// Plot panel fill.
    pub panel: Color32,
    /// Plot panel outline.
    pub panel_border: Color32,
    /// Corner radius of panels and badges, points.
    pub corner_radius: f32,
    /// Fill of every other channel band.
    pub band_alt: Color32,
    /// Line between channel bands.
    pub band_separator: Color32,
    /// Fill of selected channel bands.
    pub band_selected: Color32,
    /// Fill of the hovered channel band.
    pub band_hovered: Color32,

    // --- grid & axis ---
    pub grid_major: Color32,
    pub grid_minor: Color32,
    pub axis_text: Color32,
    pub axis_tick: Color32,
    /// Height of the time axis strip, points.
    pub axis_height: f32,
    /// Monospace size of time labels, points.
    pub axis_font_size: f32,
    /// Horizontal line at the band centre (transparent disables it).
    pub zero_line: Color32,

    // --- channel labels ---
    /// Width of the label gutter left of the plot, points.
    pub label_width: f32,
    /// One-line labels: the badges (rate, latency, filter) and the scale readout are
    /// shown only on the selected and the hovered channel.
    pub compact_labels: bool,
    pub label_text: Color32,
    pub label_dim: Color32,
    pub label_font_size: f32,
    pub badge_font_size: f32,
    pub badge_bg: Color32,
    pub badge_text: Color32,
    /// Background of the filter badge.
    pub filter_badge_bg: Color32,
    pub latency_good: Color32,
    pub latency_warn: Color32,
    pub latency_bad: Color32,
    /// Latency (s) above which the badge turns `latency_warn`.
    pub latency_warn_s: f32,
    /// Latency (s) above which the badge turns `latency_bad`.
    pub latency_bad_s: f32,

    // --- traces ---
    /// Trace colours, cycled by channel index.
    pub trace_palette: Vec<Color32>,
    /// Trace line width, physical px.
    pub trace_width: f32,
    pub envelope: EnvelopeStyle,
    /// Alpha (0–1) of the fill in [`EnvelopeStyle::Outline`].
    pub fill_alpha: f32,
    /// Marks drawn where the trace exceeds its band.
    pub clip_color: Color32,
    pub show_clipping: bool,
    /// Shading of data gaps.
    pub gap_fill: Color32,
    /// Draw sample dots when samples are at least this many physical px apart (0 = never).
    pub sample_dots_min_px: f32,
    /// Below this many samples per physical px column, draw a polyline
    /// through the samples instead of min/max envelopes.
    pub line_mode_threshold: f32,

    // --- interaction ---
    pub accent: Color32,
    pub crosshair: Color32,
    /// Crosshair width, points.
    pub crosshair_width: f32,
    pub box_zoom_fill: Color32,
    pub box_zoom_stroke: Color32,
    pub tooltip_bg: Color32,
    pub tooltip_text: Color32,
    pub tooltip_border: Color32,

    // --- picks ---
    pub p_color: Color32,
    pub s_color: Color32,
    /// Pick marker width, points.
    pub pick_width: f32,
    /// Alpha (0–1) of the uncertainty band.
    pub uncertainty_alpha: f32,
    pub pick_font_size: f32,
    /// Theoretical arrival colour when the arrival has none.
    pub theoretical_color: Color32,
    /// Dash and gap length of theoretical arrival lines, points.
    pub theoretical_dash: f32,
    pub theoretical_gap: f32,
    /// Halo around the selected pick.
    pub pick_selected: Color32,
    /// Marker hit radius for clicks and drags, points.
    pub pick_hit_radius: f32,
    /// Show the HYPO71 weight in the pick tag (`P1`); otherwise just the phase (`P`).
    pub pick_tag_weight: bool,
    /// Draw a small glyph for the pick's source (manual / STA/LTA / ML) next to the tag.
    pub pick_source_glyph: bool,

    // --- layout ---
    /// Preferred minimum channel band height, points. When the channels do not fit at
    /// this height the bands shrink towards [`Self::channel_compact_height`], then the
    /// stack scrolls (the time axis always stays visible).
    pub channel_min_height: f32,
    /// Smallest band height before the stack scrolls, points.
    pub channel_compact_height: f32,
    /// Vertical gap between bands, points.
    pub channel_gap: f32,
    /// Inner vertical padding of a band, points.
    pub band_padding: f32,

    // --- helicorder ---
    /// Row trace colours, cycled by row.
    pub heli_trace_colors: Vec<Color32>,
    /// Fill of every other helicorder row.
    pub heli_row_alt: Color32,
    /// Helicorder line width, physical px.
    pub heli_line_width: f32,
    /// Alpha (0–1) of highlight spans.
    pub heli_mark_alpha: f32,

    // --- spectrogram ---
    /// Width of the colour bar, points.
    pub colorbar_width: f32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

const fn rgba(hex: u32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied_const((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, a)
}

impl Default for WaveStyle {
    fn default() -> Self {
        Self::dark()
    }
}

impl WaveStyle {
    /// The default modern dark theme.
    pub fn dark() -> Self {
        Self {
            background: rgb(0x0e1116),
            panel: rgb(0x141821),
            panel_border: rgb(0x262c38),
            corner_radius: 8.0,
            band_alt: rgba(0xffffff, 6),
            band_separator: rgba(0xffffff, 14),
            band_selected: rgba(0x4cc2ff, 26),
            band_hovered: rgba(0xffffff, 8),

            grid_major: rgba(0xffffff, 22),
            grid_minor: rgba(0xffffff, 9),
            axis_text: rgb(0x9aa4b2),
            axis_tick: rgba(0xffffff, 60),
            axis_height: 26.0,
            axis_font_size: 11.5,
            zero_line: rgba(0xffffff, 10),

            label_width: 150.0,
            compact_labels: false,
            label_text: rgb(0xe6e9ef),
            label_dim: rgb(0x8b93a1),
            label_font_size: 13.0,
            badge_font_size: 10.5,
            badge_bg: rgba(0xffffff, 16),
            badge_text: rgb(0xc3cad6),
            filter_badge_bg: rgba(0xa78bfa, 60),
            latency_good: rgb(0x4ade80),
            latency_warn: rgb(0xfbbf24),
            latency_bad: rgb(0xf87171),
            latency_warn_s: 10.0,
            latency_bad_s: 60.0,

            trace_palette: vec![
                rgb(0x8ecbff),
                rgb(0x7ee0b5),
                rgb(0xf6c76b),
                rgb(0xf49ac1),
                rgb(0xb9a6ff),
                rgb(0xffa36c),
                rgb(0x5fd4d0),
                rgb(0xe3e8ef),
            ],
            trace_width: 1.25,
            envelope: EnvelopeStyle::Solid,
            fill_alpha: 0.25,
            clip_color: rgb(0xff5c7a),
            show_clipping: true,
            gap_fill: rgba(0xff5c7a, 18),
            sample_dots_min_px: 7.0,
            line_mode_threshold: 1.5,

            accent: rgb(0x4cc2ff),
            crosshair: rgba(0xffffff, 110),
            crosshair_width: 1.0,
            box_zoom_fill: rgba(0x4cc2ff, 30),
            box_zoom_stroke: rgba(0x4cc2ff, 180),
            tooltip_bg: rgba(0x1c212b, 240),
            tooltip_text: rgb(0xe6e9ef),
            tooltip_border: rgb(0x343b49),

            p_color: rgb(0xff5d5d),
            s_color: rgb(0x4da3ff),
            pick_width: 1.75,
            uncertainty_alpha: 0.18,
            pick_font_size: 11.0,
            theoretical_color: rgb(0xc0c7d2),
            theoretical_dash: 5.0,
            theoretical_gap: 4.0,
            pick_selected: rgba(0xffffff, 70),
            pick_hit_radius: 6.0,
            pick_tag_weight: true,
            pick_source_glyph: true,

            channel_min_height: 42.0,
            channel_compact_height: 16.0,
            channel_gap: 2.0,
            band_padding: 3.0,

            heli_trace_colors: vec![rgb(0x8ecbff), rgb(0xe3e8ef), rgb(0x7ee0b5), rgb(0xf6c76b)],
            heli_row_alt: rgba(0xffffff, 5),
            heli_line_width: 1.0,
            heli_mark_alpha: 0.22,

            colorbar_width: 14.0,
        }
    }

    /// A light theme with the same layout metrics.
    pub fn light() -> Self {
        Self {
            background: rgb(0xf5f6f8),
            panel: rgb(0xffffff),
            panel_border: rgb(0xd7dce4),
            band_alt: rgba(0x0f172a, 7),
            band_separator: rgba(0x0f172a, 16),
            band_selected: rgba(0x0b84d8, 26),
            band_hovered: rgba(0x0f172a, 8),
            grid_major: rgba(0x0f172a, 26),
            grid_minor: rgba(0x0f172a, 10),
            axis_text: rgb(0x4b5563),
            axis_tick: rgba(0x0f172a, 80),
            zero_line: rgba(0x0f172a, 14),
            label_text: rgb(0x111827),
            label_dim: rgb(0x6b7280),
            badge_bg: rgba(0x0f172a, 14),
            badge_text: rgb(0x374151),
            filter_badge_bg: rgba(0x7c3aed, 40),
            latency_good: rgb(0x16a34a),
            latency_warn: rgb(0xd97706),
            latency_bad: rgb(0xdc2626),
            trace_palette: vec![
                rgb(0x1d4e89),
                rgb(0x0f766e),
                rgb(0xb45309),
                rgb(0xbe185d),
                rgb(0x6d28d9),
                rgb(0xc2410c),
                rgb(0x0e7490),
                rgb(0x1f2937),
            ],
            clip_color: rgb(0xe11d48),
            gap_fill: rgba(0xe11d48, 22),
            accent: rgb(0x0b84d8),
            crosshair: rgba(0x0f172a, 120),
            box_zoom_fill: rgba(0x0b84d8, 30),
            box_zoom_stroke: rgba(0x0b84d8, 190),
            tooltip_bg: rgba(0xffffff, 245),
            tooltip_text: rgb(0x111827),
            tooltip_border: rgb(0xd1d5db),
            p_color: rgb(0xdc2626),
            s_color: rgb(0x2563eb),
            theoretical_color: rgb(0x6b7280),
            pick_selected: rgba(0x0f172a, 60),
            heli_trace_colors: vec![rgb(0x1d4e89), rgb(0x111827), rgb(0x0f766e), rgb(0xb45309)],
            heli_row_alt: rgba(0x0f172a, 6),
            ..Self::dark()
        }
    }

    /// The palette colour for channel `i` (cycles; a neutral grey if empty).
    pub fn trace_color(&self, i: usize) -> Color32 {
        cycle(&self.trace_palette, i).unwrap_or(Color32::GRAY)
    }

    /// The helicorder colour for row `i`.
    pub fn heli_color(&self, i: usize) -> Color32 {
        cycle(&self.heli_trace_colors, i).unwrap_or_else(|| self.trace_color(0))
    }

    /// The marker colour of a phase.
    pub fn phase_color(&self, phase: Phase) -> Color32 {
        match phase {
            Phase::P => self.p_color,
            Phase::S => self.s_color,
        }
    }

    /// Colour coding for a data latency in seconds.
    pub fn latency_color(&self, latency_s: f64) -> Color32 {
        if !latency_s.is_finite() || latency_s > self.latency_bad_s as f64 {
            self.latency_bad
        } else if latency_s > self.latency_warn_s as f64 {
            self.latency_warn
        } else {
            self.latency_good
        }
    }

    /// Monospace font for time labels.
    pub fn axis_font(&self) -> FontId {
        FontId::monospace(self.axis_font_size)
    }

    /// Proportional font for channel names.
    pub fn label_font(&self) -> FontId {
        FontId::proportional(self.label_font_size)
    }

    /// Monospace font for badges and readouts.
    pub fn badge_font(&self) -> FontId {
        FontId::monospace(self.badge_font_size)
    }

    /// Font for pick labels.
    pub fn pick_font(&self) -> FontId {
        FontId::monospace(self.pick_font_size)
    }
}

fn cycle(v: &[Color32], i: usize) -> Option<Color32> {
    if v.is_empty() {
        None
    } else {
        Some(v[i % v.len()])
    }
}

/// `c` with its alpha multiplied by `a` (0–1), premultiplied correctly.
pub fn with_alpha(c: Color32, a: f32) -> Color32 {
    c.gamma_multiply(a.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_dark_and_light_differs() {
        let d = WaveStyle::default();
        assert_eq!(d, WaveStyle::dark());
        let l = WaveStyle::light();
        assert_ne!(d.background, l.background);
        // Layout metrics are shared.
        assert_eq!(d.label_width, l.label_width);
        assert_eq!(d.axis_height, l.axis_height);
        // Dark background is dark, light background is light.
        let luma = |c: Color32| c.r() as u32 + c.g() as u32 + c.b() as u32;
        assert!(luma(d.background) < 100 && luma(l.background) > 600);
    }

    #[test]
    fn serde_round_trip_and_partial_input() {
        let s = WaveStyle::light();
        let json = serde_json::to_string(&s).unwrap();
        let back: WaveStyle = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
        // Missing fields fall back to the default theme.
        let partial: WaveStyle = serde_json::from_str(r#"{"trace_width": 3.0}"#).unwrap();
        assert_eq!(partial.trace_width, 3.0);
        assert_eq!(partial.panel, WaveStyle::dark().panel);
        let env: WaveStyle =
            serde_json::from_str(r#"{"envelope": {"Outline": {"fill": true}}}"#).unwrap();
        assert_eq!(env.envelope, EnvelopeStyle::Outline { fill: true });
    }

    #[test]
    fn palette_cycles_and_handles_empty() {
        let mut s = WaveStyle::dark();
        let n = s.trace_palette.len();
        assert_eq!(s.trace_color(0), s.trace_color(n));
        assert_eq!(s.heli_color(1), s.heli_trace_colors[1]);
        s.trace_palette.clear();
        s.heli_trace_colors.clear();
        assert_eq!(s.trace_color(3), Color32::GRAY);
        assert_eq!(s.heli_color(3), Color32::GRAY);
    }

    #[test]
    fn phase_and_latency_colours() {
        let s = WaveStyle::dark();
        assert_eq!(s.phase_color(Phase::P), s.p_color);
        assert_eq!(s.phase_color(Phase::S), s.s_color);
        assert_eq!(s.latency_color(1.0), s.latency_good);
        assert_eq!(s.latency_color(30.0), s.latency_warn);
        assert_eq!(s.latency_color(600.0), s.latency_bad);
        assert_eq!(s.latency_color(f64::NAN), s.latency_bad);
    }

    #[test]
    fn fonts_and_alpha() {
        let s = WaveStyle::dark();
        assert_eq!(s.axis_font(), FontId::monospace(s.axis_font_size));
        assert_eq!(s.label_font().size, s.label_font_size);
        assert_eq!(s.badge_font().size, s.badge_font_size);
        assert_eq!(s.pick_font().size, s.pick_font_size);
        assert_eq!(with_alpha(Color32::WHITE, 0.0), Color32::TRANSPARENT);
        assert_eq!(with_alpha(Color32::WHITE, 1.0), Color32::WHITE);
        assert_eq!(with_alpha(Color32::WHITE, 5.0), Color32::WHITE);
    }
}
