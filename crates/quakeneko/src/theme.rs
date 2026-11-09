//! Colour presets and the mapping from [`AppearanceConfig`] to egui styles.
//!
//! Each preset defines an accent and a dark and a light palette; the user can
//! override the accent and individual colours, the corner radius, spacing, font
//! size and UI scale. Both egui styles (dark and light) are always set, so the
//! "system" theme can switch live with the OS.

use egui::{
    Color32, CornerRadius, FontFamily, FontId, Stroke, Style, TextStyle, Theme, ThemePreference,
};

use crate::config::{AppearanceConfig, Rgba, ThemeMode};

/// The base colours of one light/dark variant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Window (floating) background.
    pub window_bg: Color32,
    /// Panel background.
    pub panel_bg: Color32,
    /// Darkest/lightest background (text fields, plots).
    pub extreme_bg: Color32,
    /// Subtle striping background.
    pub faint_bg: Color32,
    /// Widget background.
    pub widget_bg: Color32,
    /// Hovered widget background.
    pub widget_hover: Color32,
    /// Main text.
    pub text: Color32,
    /// Secondary text.
    pub weak_text: Color32,
    /// Borders and separators.
    pub border: Color32,
}

/// A named colour preset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preset {
    /// Stable id stored in the config.
    pub id: &'static str,
    /// i18n key of the name.
    pub name_key: &'static str,
    /// Accent colour.
    pub accent: Color32,
    /// Dark variant.
    pub dark: Palette,
    /// Light variant.
    pub light: Palette,
}

const fn c(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

#[allow(clippy::too_many_arguments)] // a compact table row
const fn pal(w: u32, p: u32, e: u32, f: u32, wb: u32, wh: u32, t: u32, wt: u32, b: u32) -> Palette {
    Palette {
        window_bg: c(w),
        panel_bg: c(p),
        extreme_bg: c(e),
        faint_bg: c(f),
        widget_bg: c(wb),
        widget_hover: c(wh),
        text: c(t),
        weak_text: c(wt),
        border: c(b),
    }
}

/// Built-in presets.
pub const PRESETS: &[Preset] = &[
    Preset {
        id: "neko",
        name_key: "preset.neko",
        accent: c(0xFF8A3D),
        dark: pal(
            0x1A1D23, 0x15171C, 0x0E1014, 0x1D2027, 0x262A33, 0x30353F, 0xE6E8EC, 0x9AA1AD,
            0x2C313B,
        ),
        light: pal(
            0xFFFFFF, 0xF5F6F8, 0xFFFFFF, 0xEEF0F3, 0xE6E9EE, 0xD9DEE5, 0x1B1E24, 0x5E6673,
            0xD3D8DF,
        ),
    },
    Preset {
        id: "ocean",
        name_key: "preset.ocean",
        accent: c(0x2BB3C0),
        dark: pal(
            0x132030, 0x0F1A26, 0x09111A, 0x15222F, 0x1C2C3C, 0x25394D, 0xE3EEF5, 0x8FA6B8,
            0x22354A,
        ),
        light: pal(
            0xFFFFFF, 0xF1F6FA, 0xFFFFFF, 0xE8F0F6, 0xDDE8F0, 0xCCDCE8, 0x102030, 0x4D6275,
            0xC7D6E2,
        ),
    },
    Preset {
        id: "forest",
        name_key: "preset.forest",
        accent: c(0x4CAF7A),
        dark: pal(
            0x18201B, 0x141A16, 0x0D110E, 0x1A221D, 0x233027, 0x2C3B31, 0xE4EDE6, 0x93A598,
            0x27342B,
        ),
        light: pal(
            0xFFFFFF, 0xF3F7F4, 0xFFFFFF, 0xEAF1EC, 0xDFE9E2, 0xCFDDD3, 0x17211A, 0x52665A,
            0xCAD8CE,
        ),
    },
    Preset {
        id: "violet",
        name_key: "preset.violet",
        accent: c(0x8B7CF6),
        dark: pal(
            0x1C1A26, 0x17151F, 0x0F0E15, 0x1F1C29, 0x2A2638, 0x353046, 0xEAE8F2, 0x9F9AB3,
            0x2E2A3D,
        ),
        light: pal(
            0xFFFFFF, 0xF6F5FA, 0xFFFFFF, 0xEEECF6, 0xE6E3F2, 0xD9D4EC, 0x1D1A28, 0x625C78,
            0xD6D2E6,
        ),
    },
    Preset {
        id: "classic",
        name_key: "preset.classic",
        accent: c(0x3B82F6),
        dark: pal(
            0x23262B, 0x1E2125, 0x16181B, 0x25282D, 0x30343A, 0x3A3F46, 0xE2E4E8, 0x9EA3AB,
            0x373B42,
        ),
        light: pal(
            0xF4F4F4, 0xECECEC, 0xFFFFFF, 0xE4E4E4, 0xDCDCDC, 0xCDCDCD, 0x111111, 0x555555,
            0xBDBDBD,
        ),
    },
];

/// Status colours used across the UI.
pub mod status {
    use egui::Color32;
    /// Healthy / connected / live.
    pub const OK: Color32 = Color32::from_rgb(0x4C, 0xD9, 0x7B);
    /// Warning / connecting.
    pub const WARN: Color32 = Color32::from_rgb(0xFF, 0xC8, 0x57);
    /// Error / disconnected with error.
    pub const ERROR: Color32 = Color32::from_rgb(0xFF, 0x5C, 0x5C);
    /// Inactive.
    pub const IDLE: Color32 = Color32::from_rgb(0x80, 0x86, 0x90);
}

/// The preset with this id (the first preset if unknown).
pub fn preset(id: &str) -> &'static Preset {
    PRESETS.iter().find(|p| p.id == id).unwrap_or(&PRESETS[0])
}

/// The effective accent colour.
pub fn accent(cfg: &AppearanceConfig) -> Color32 {
    cfg.accent
        .map(Rgba::to_color32)
        .unwrap_or(preset(&cfg.preset).accent)
}

/// The effective palette of one variant, with the user's overrides.
pub fn palette(cfg: &AppearanceConfig, dark: bool) -> Palette {
    let p = preset(&cfg.preset);
    let mut pal = if dark { p.dark } else { p.light };
    let o = &cfg.custom;
    let set = |slot: &mut Color32, v: Option<Rgba>| {
        if let Some(v) = v {
            *slot = v.to_color32();
        }
    };
    set(&mut pal.window_bg, o.window_bg);
    set(&mut pal.panel_bg, o.panel_bg);
    set(&mut pal.text, o.text);
    set(&mut pal.weak_text, o.weak_text);
    set(&mut pal.widget_bg, o.widget_bg);
    pal
}

/// Linear blend of two colours (`t` = 0 → `a`).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        l(a.r(), b.r()),
        l(a.g(), b.g()),
        l(a.b(), b.b()),
        l(a.a(), b.a()),
    )
}

/// Black or white, whichever reads better on `bg`.
pub fn contrast_text(bg: Color32) -> Color32 {
    let lum = 0.2126 * bg.r() as f32 + 0.7152 * bg.g() as f32 + 0.0722 * bg.b() as f32;
    if lum > 150.0 {
        Color32::from_rgb(0x10, 0x12, 0x16)
    } else {
        Color32::WHITE
    }
}

/// Builds the egui style for one variant.
pub fn build_style(cfg: &AppearanceConfig, dark: bool) -> Style {
    let mut style = Style {
        visuals: if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        },
        ..Default::default()
    };
    let pal = palette(cfg, dark);
    let acc = accent(cfg);
    let v = &mut style.visuals;
    v.dark_mode = dark;
    v.panel_fill = pal.panel_bg;
    v.window_fill = pal.window_bg;
    v.extreme_bg_color = pal.extreme_bg;
    v.faint_bg_color = pal.faint_bg;
    v.code_bg_color = pal.widget_bg;
    v.window_stroke = Stroke::new(1.0, pal.border);
    v.hyperlink_color = acc;
    v.weak_text_color = Some(pal.weak_text);
    // Selected toggles and list rows: a quiet accent tint with accent text (the accent
    // marks what is active; it is never a loud fill).
    v.selection.bg_fill = mix(pal.panel_bg, acc, if dark { 0.22 } else { 0.16 });
    v.selection.stroke = Stroke::new(1.0, mix(acc, pal.text, if dark { 0.15 } else { 0.25 }));
    v.warn_fg_color = status::WARN;
    v.error_fg_color = status::ERROR;
    v.striped = true;
    v.slider_trailing_fill = true;
    let r = cfg.corner_radius.round().clamp(0.0, 24.0) as u8;
    v.window_corner_radius = CornerRadius::same(r.saturating_add(4));
    v.menu_corner_radius = CornerRadius::same(r.saturating_add(2));
    v.window_shadow.color = Color32::from_black_alpha(if dark { 110 } else { 40 });
    v.popup_shadow.color = Color32::from_black_alpha(if dark { 90 } else { 30 });
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = pal.panel_bg;
    w.noninteractive.weak_bg_fill = pal.panel_bg;
    w.noninteractive.bg_stroke = Stroke::new(1.0, pal.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, pal.text);
    w.inactive.bg_fill = pal.widget_bg;
    w.inactive.weak_bg_fill = pal.widget_bg;
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.fg_stroke = Stroke::new(1.0, pal.text);
    w.hovered.bg_fill = pal.widget_hover;
    w.hovered.weak_bg_fill = pal.widget_hover;
    w.hovered.bg_stroke = Stroke::new(1.0, mix(pal.border, acc, 0.6));
    w.hovered.fg_stroke = Stroke::new(1.5, pal.text);
    w.active.bg_fill = mix(pal.widget_hover, acc, 0.35);
    w.active.weak_bg_fill = mix(pal.widget_hover, acc, 0.35);
    w.active.bg_stroke = Stroke::new(1.0, acc);
    w.active.fg_stroke = Stroke::new(2.0, pal.text);
    w.open.bg_fill = pal.widget_hover;
    w.open.weak_bg_fill = pal.widget_hover;
    w.open.bg_stroke = Stroke::new(1.0, pal.border);
    w.open.fg_stroke = Stroke::new(1.0, pal.text);
    for wv in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        wv.corner_radius = CornerRadius::same(r);
    }

    let s = cfg.spacing.clamp(0.5, 2.0);
    let sp = &mut style.spacing;
    sp.item_spacing = egui::vec2(8.0, 6.0) * s;
    sp.button_padding = egui::vec2(8.0, 4.0) * s;
    sp.menu_margin = egui::Margin::same((6.0 * s) as i8);
    sp.window_margin = egui::Margin::same((10.0 * s) as i8);
    sp.indent = 16.0 * s;
    sp.interact_size.y = (20.0 * s).max(cfg.font_size + 6.0);

    let f = cfg.font_size.clamp(8.0, 32.0);
    style.text_styles = [
        (
            TextStyle::Small,
            FontId::new(f * 0.8, FontFamily::Proportional),
        ),
        (TextStyle::Body, FontId::new(f, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(f, FontFamily::Proportional)),
        (
            TextStyle::Heading,
            FontId::new(f * 1.45, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(f * 0.95, FontFamily::Monospace),
        ),
    ]
    .into();
    style.animation_time = if cfg.animations { 0.12 } else { 0.0 };
    style
}

/// egui's theme preference for a mode.
pub fn preference(mode: ThemeMode) -> ThemePreference {
    match mode {
        ThemeMode::Dark => ThemePreference::Dark,
        ThemeMode::Light => ThemePreference::Light,
        ThemeMode::System => ThemePreference::System,
    }
}

/// Applies the appearance to an egui context (both variants, preference and zoom).
pub fn apply(ctx: &egui::Context, cfg: &AppearanceConfig) {
    ctx.set_style_of(Theme::Dark, build_style(cfg, true));
    ctx.set_style_of(Theme::Light, build_style(cfg, false));
    ctx.set_theme(preference(cfg.theme));
    if (ctx.zoom_factor() - cfg.ui_scale).abs() > 1e-3 {
        ctx.set_zoom_factor(cfg.ui_scale);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_unique_and_lookup_falls_back() {
        let mut ids: Vec<_> = PRESETS.iter().map(|p| p.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), PRESETS.len());
        assert_eq!(preset("nope").id, "neko");
        assert_eq!(preset("ocean").id, "ocean");
        for p in PRESETS {
            assert!(
                crate::i18n::has_key(crate::i18n::Lang::En, p.name_key),
                "{}",
                p.name_key
            );
        }
    }

    #[test]
    fn overrides_win() {
        let mut cfg = AppearanceConfig::default();
        assert_eq!(accent(&cfg), PRESETS[0].accent);
        cfg.accent = Some(Rgba::rgb(1, 2, 3));
        assert_eq!(accent(&cfg), Color32::from_rgb(1, 2, 3));
        cfg.custom.panel_bg = Some(Rgba::rgb(9, 9, 9));
        assert_eq!(palette(&cfg, true).panel_bg, Color32::from_rgb(9, 9, 9));
        assert_eq!(palette(&cfg, false).panel_bg, Color32::from_rgb(9, 9, 9));
        assert_eq!(palette(&cfg, true).text, PRESETS[0].dark.text);
    }

    #[test]
    fn style_reflects_config() {
        let mut cfg = AppearanceConfig {
            corner_radius: 10.0,
            font_size: 20.0,
            spacing: 2.0,
            ..Default::default()
        };
        let s = build_style(&cfg, true);
        assert!(s.visuals.dark_mode);
        assert_eq!(
            s.visuals.widgets.inactive.corner_radius,
            CornerRadius::same(10)
        );
        assert_eq!(s.text_styles[&TextStyle::Body].size, 20.0);
        assert_eq!(s.spacing.item_spacing, egui::vec2(16.0, 12.0));
        assert_eq!(s.visuals.hyperlink_color, PRESETS[0].accent);
        cfg.animations = false;
        let l = build_style(&cfg, false);
        assert!(!l.visuals.dark_mode);
        assert_eq!(l.animation_time, 0.0);
        assert_eq!(l.visuals.panel_fill, PRESETS[0].light.panel_bg);
    }

    #[test]
    fn colour_helpers() {
        assert_eq!(mix(Color32::BLACK, Color32::WHITE, 0.0), Color32::BLACK);
        assert_eq!(mix(Color32::BLACK, Color32::WHITE, 1.0), Color32::WHITE);
        assert_eq!(mix(Color32::BLACK, Color32::WHITE, 0.5).r(), 128);
        assert_eq!(
            contrast_text(Color32::WHITE),
            Color32::from_rgb(0x10, 0x12, 0x16)
        );
        assert_eq!(contrast_text(Color32::BLACK), Color32::WHITE);
    }

    #[test]
    fn apply_sets_preference_and_zoom() {
        let ctx = egui::Context::default();
        let cfg = AppearanceConfig {
            theme: ThemeMode::Light,
            ui_scale: 1.25,
            ..Default::default()
        };
        apply(&ctx, &cfg);
        ctx.run_ui(Default::default(), |_| {})
            .drop_without_applying_deltas();
        assert_eq!(ctx.options(|o| o.theme_preference), ThemePreference::Light);
        assert!((ctx.zoom_factor() - 1.25).abs() < 1e-6);
        assert_eq!(
            ctx.style_of(Theme::Dark).visuals.panel_fill,
            PRESETS[0].dark.panel_bg
        );
    }
}
