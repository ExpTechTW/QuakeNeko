//! The bridge between the app's theme/config and qn-waveview's [`WaveStyle`]: the style is
//! derived from the light/dark theme and colour preset, then the common waveform settings
//! ([`WaveStyleConfig`]) are applied, then the user's per-field overrides
//! ([`WaveStyleConfig::overrides`], edited generically in Settings → Waveform → Advanced).

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::{Color32, RichText};
use qn_core::Epoch;
use qn_waveview::{AmplitudeScale, DisplayTz, EnvelopeStyle, WaveStyle};

use crate::config::{AppearanceConfig, TraceColors, WaveStyleConfig};
use crate::i18n::tr;
use crate::timefmt::TimeZoneChoice;

/// The style for the theme variant, with the common waveform settings applied (no overrides).
pub fn base_style(a: &AppearanceConfig, w: &WaveStyleConfig, dark: bool) -> WaveStyle {
    let mut s = if dark {
        WaveStyle::dark()
    } else {
        WaveStyle::light()
    };
    let pal = crate::theme::palette(a, dark);
    let accent = crate::theme::accent(a);
    s.background = pal.panel_bg;
    s.panel = w
        .background
        .map(|c| c.to_color32())
        .unwrap_or(pal.extreme_bg);
    s.panel_border = pal.border;
    s.label_text = pal.text;
    s.label_dim = pal.weak_text;
    s.axis_text = pal.weak_text;
    s.tooltip_bg = pal.window_bg;
    s.tooltip_text = pal.text;
    s.tooltip_border = pal.border;
    s.accent = accent;
    s.box_zoom_fill = accent.gamma_multiply(0.15);
    s.box_zoom_stroke = accent.gamma_multiply(0.7);
    s.band_selected = w.selection.to_color32();
    s.crosshair = w.cursor.to_color32();
    let defaults = WaveStyleConfig::default();
    // The default trace colour means "the theme's": its neutral, or its palette when
    // cycling; a chosen one is used (and leads the cycle).
    let chosen = (w.trace != defaults.trace).then(|| w.trace.to_color32());
    match w.trace_colors {
        TraceColors::Cycle => {
            if let Some(t) = chosen {
                if let Some(first) = s.trace_palette.first_mut() {
                    *first = t;
                }
                if let Some(first) = s.heli_trace_colors.first_mut() {
                    *first = t;
                }
            }
        }
        TraceColors::Neutral | TraceColors::Component => {
            let t = chosen.unwrap_or_else(|| neutral_trace(dark));
            s.trace_palette = vec![t];
            if let Some(first) = s.heli_trace_colors.first_mut() {
                *first = t;
            }
        }
    }
    // The calm look: one-line labels (details on the selected or hovered row), plain
    // phase tags, no pick-source glyphs, a narrower gutter, softer band striping.
    s.compact_labels = true;
    s.pick_tag_weight = false;
    s.pick_source_glyph = false;
    s.label_width = 118.0;
    s.band_alt = if dark {
        Color32::from_white_alpha(4)
    } else {
        Color32::from_black_alpha(5)
    };
    s.trace_width = w.trace_width;
    s.heli_line_width = (w.trace_width * 0.8).max(0.5);
    s.p_color = w.pick_p.to_color32();
    s.s_color = w.pick_s.to_color32();
    s.theoretical_color = w.theoretical_p.to_color32();
    if w.show_grid {
        let g = w.grid.to_color32();
        s.grid_major = g;
        s.grid_minor = g.gamma_multiply(0.45);
    } else {
        s.grid_major = Color32::TRANSPARENT;
        s.grid_minor = Color32::TRANSPARENT;
    }
    s.show_clipping = w.clip;
    s.channel_min_height = w.row_height;
    s
}

/// The theme's neutral trace colour.
pub fn neutral_trace(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(0xC4, 0xCB, 0xD6)
    } else {
        Color32::from_rgb(0x2E, 0x35, 0x40)
    }
}

/// The colour of a channel for "by component" colouring: the vertical in `neutral`, the
/// north (or 1) component blue, the east (or 2) amber; `None` for other channels.
pub fn component_color(cha: &str, neutral: Color32, dark: bool) -> Option<Color32> {
    match cha.chars().last()? {
        'Z' | 'z' => Some(neutral),
        'N' | 'n' | '1' => Some(if dark {
            Color32::from_rgb(0x6F, 0xB2, 0xFF)
        } else {
            Color32::from_rgb(0x1F, 0x6F, 0xD1)
        }),
        'E' | 'e' | '2' => Some(if dark {
            Color32::from_rgb(0xF2, 0xB2, 0x5C)
        } else {
            Color32::from_rgb(0xB8, 0x6E, 0x0E)
        }),
        _ => None,
    }
}

/// The full style: [`base_style`] plus the overrides. Overrides naming no field, or holding
/// a value of the wrong type, are skipped and returned.
pub fn wave_style(
    a: &AppearanceConfig,
    w: &WaveStyleConfig,
    dark: bool,
) -> (WaveStyle, Vec<String>) {
    apply_overrides(base_style(a, w, dark), &w.overrides)
}

/// The style's fields as a TOML table (field name → value).
pub fn style_table(style: &WaveStyle) -> toml::Table {
    toml::Table::try_from(style).unwrap_or_default()
}

/// Applies per-field overrides; returns the style and the keys that could not be applied.
pub fn apply_overrides(
    style: WaveStyle,
    overrides: &BTreeMap<String, toml::Value>,
) -> (WaveStyle, Vec<String>) {
    if overrides.is_empty() {
        return (style, Vec::new());
    }
    let mut table = style_table(&style);
    let mut current = style;
    let mut rejected = Vec::new();
    // One at a time, so a bad value only loses itself.
    for (k, v) in overrides {
        if !table.contains_key(k) {
            rejected.push(k.clone());
            continue;
        }
        let previous = table.insert(k.clone(), v.clone());
        match toml::Value::Table(table.clone()).try_into::<WaveStyle>() {
            Ok(s) => current = s,
            Err(_) => {
                rejected.push(k.clone());
                if let Some(p) = previous {
                    table.insert(k.clone(), p);
                }
            }
        }
    }
    (current, rejected)
}

/// The amplitude scaling for the "normalise per trace" setting.
pub fn amplitude_scale(w: &WaveStyleConfig) -> AmplitudeScale {
    if w.normalize_per_trace {
        AmplitudeScale::Normalized
    } else {
        AmplitudeScale::AutoAll
    }
}

/// The widgets' display time zone for the app's choice (the local zone is taken at `now`).
pub fn display_tz(tz: TimeZoneChoice, now: Epoch) -> DisplayTz {
    match tz {
        TimeZoneChoice::Utc => DisplayTz::UTC,
        TimeZoneChoice::FixedOffset { minutes } => DisplayTz::fixed(minutes * 60),
        TimeZoneChoice::Local => DisplayTz::fixed(tz.offset_minutes(now) * 60),
    }
}

/// Caches the effective style so it is rebuilt only when the inputs change.
#[derive(Default)]
pub struct StyleCache {
    key: Option<(AppearanceConfig, WaveStyleConfig, bool)>,
    style: Arc<WaveStyle>,
    rejected: Vec<String>,
}

impl StyleCache {
    /// The effective style for these settings.
    pub fn get(&mut self, a: &AppearanceConfig, w: &WaveStyleConfig, dark: bool) -> Arc<WaveStyle> {
        let fresh = self
            .key
            .as_ref()
            .is_none_or(|(ka, kw, kd)| ka != a || kw != w || *kd != dark);
        if fresh {
            let (style, rejected) = wave_style(a, w, dark);
            self.style = Arc::new(style);
            self.rejected = rejected;
            self.key = Some((a.clone(), w.clone(), dark));
        }
        self.style.clone()
    }

    /// Overrides the last build could not apply.
    pub fn rejected(&self) -> &[String] {
        &self.rejected
    }
}

/// `pick_hit_radius` → `Pick hit radius`.
pub fn humanize(field: &str) -> String {
    let mut s = field.replace('_', " ");
    if let Some(first) = s.get(..1) {
        let up = first.to_uppercase();
        s.replace_range(..1, &up);
    }
    s
}

fn color_of(v: &toml::Value) -> Option<Color32> {
    let a = v.as_array()?;
    if a.len() != 4 {
        return None;
    }
    let mut c = [0u8; 4];
    for (i, x) in a.iter().enumerate() {
        c[i] = u8::try_from(x.as_integer()?).ok()?;
    }
    Some(Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3]))
}

fn color_value(c: Color32) -> toml::Value {
    toml::Value::Array(
        c.to_array()
            .iter()
            .map(|&b| toml::Value::Integer(b as i64))
            .collect(),
    )
}

/// Edits one value in place with a widget suited to its type; returns whether it changed.
fn value_editor(ui: &mut egui::Ui, key: &str, v: &mut toml::Value) -> bool {
    if key == "envelope" {
        let current: EnvelopeStyle = v.clone().try_into().unwrap_or_default();
        let mut next = current;
        egui::ComboBox::from_id_salt(("wave-style-envelope", key))
            .selected_text(match current {
                EnvelopeStyle::Solid => tr("settings.envelope_solid"),
                EnvelopeStyle::Outline { fill: false } => tr("settings.envelope_outline"),
                EnvelopeStyle::Outline { fill: true } => tr("settings.envelope_filled"),
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut next,
                    EnvelopeStyle::Solid,
                    tr("settings.envelope_solid"),
                );
                ui.selectable_value(
                    &mut next,
                    EnvelopeStyle::Outline { fill: false },
                    tr("settings.envelope_outline"),
                );
                ui.selectable_value(
                    &mut next,
                    EnvelopeStyle::Outline { fill: true },
                    tr("settings.envelope_filled"),
                );
            });
        if next != current
            && let Ok(nv) = toml::Value::try_from(next)
        {
            *v = nv;
            return true;
        }
        return false;
    }
    if let Some(mut c) = color_of(v) {
        if ui.color_edit_button_srgba(&mut c).changed() {
            *v = color_value(c);
            return true;
        }
        return false;
    }
    match v {
        toml::Value::Float(f) => {
            let mut x = *f;
            let r = ui.add(egui::DragValue::new(&mut x).speed(0.05).max_decimals(3));
            if r.changed() && x.is_finite() {
                *f = x;
                return true;
            }
            false
        }
        toml::Value::Integer(i) => ui.add(egui::DragValue::new(i)).changed(),
        toml::Value::Boolean(b) => ui.checkbox(b, "").changed(),
        toml::Value::Array(items) if items.iter().all(|x| color_of(x).is_some()) => {
            let mut changed = false;
            ui.horizontal_wrapped(|ui| {
                for x in items.iter_mut() {
                    if let Some(mut c) = color_of(x)
                        && ui.color_edit_button_srgba(&mut c).changed()
                    {
                        *x = color_value(c);
                        changed = true;
                    }
                }
            });
            changed
        }
        other => {
            ui.label(RichText::new(other.to_string()).monospace().small());
            false
        }
    }
}

/// The "every WaveStyle field" editor: the effective value of each field, editable; an
/// edit becomes an override, and overridden fields can be reset individually. Returns
/// whether the overrides changed.
pub fn advanced_editor(
    ui: &mut egui::Ui,
    w: &mut WaveStyleConfig,
    base: &WaveStyle,
    filter: &mut String,
) -> bool {
    let (effective, _) = apply_overrides(base.clone(), &w.overrides);
    let table = style_table(&effective);
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(filter)
                .hint_text(format!("🔍 {}", tr("settings.style_filter")))
                .desired_width(180.0),
        );
        if ui
            .add_enabled(
                !w.overrides.is_empty(),
                egui::Button::new(tr("settings.style_reset_all")),
            )
            .clicked()
        {
            w.overrides.clear();
            changed = true;
        }
    });
    let needle = filter.trim().to_lowercase();
    egui::Grid::new("wave-style-advanced")
        .num_columns(3)
        .striped(true)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            for (k, v) in &table {
                let name = humanize(k);
                if !needle.is_empty()
                    && !k.contains(&needle)
                    && !name.to_lowercase().contains(&needle)
                {
                    continue;
                }
                let overridden = w.overrides.contains_key(k);
                let label = RichText::new(&name);
                ui.label(if overridden { label.strong() } else { label })
                    .on_hover_text(k);
                let mut value = v.clone();
                if value_editor(ui, k, &mut value) {
                    w.overrides.insert(k.clone(), value);
                    changed = true;
                }
                if overridden {
                    if ui
                        .small_button("↺")
                        .on_hover_text(tr("settings.style_reset_field"))
                        .clicked()
                    {
                        w.overrides.remove(k);
                        changed = true;
                    }
                } else {
                    ui.label("");
                }
                ui.end_row();
            }
        });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Rgba;

    #[test]
    fn theme_and_settings_map_onto_the_style() {
        let a = AppearanceConfig::default();
        let mut w = WaveStyleConfig::default();
        let dark = base_style(&a, &w, true);
        let light = base_style(&a, &w, false);
        assert_ne!(dark.panel, light.panel);
        assert_eq!(dark.p_color, w.pick_p.to_color32());
        assert_eq!(dark.s_color, w.pick_s.to_color32());
        assert_eq!(dark.accent, crate::theme::accent(&a));
        // Neutral by default: one theme colour, readable in both variants.
        assert_eq!(dark.trace_palette, vec![neutral_trace(true)]);
        assert_eq!(light.trace_palette, vec![neutral_trace(false)]);
        assert!(dark.compact_labels && !dark.pick_tag_weight && !dark.pick_source_glyph);
        assert_eq!(dark.channel_min_height, w.row_height);

        w.trace = Rgba::rgb(1, 2, 3);
        w.show_grid = false;
        w.background = Some(Rgba::rgb(9, 9, 9));
        let s = base_style(&a, &w, true);
        assert_eq!(s.trace_palette, vec![Color32::from_rgb(1, 2, 3)]);
        assert_eq!(s.grid_major, Color32::TRANSPARENT);
        assert_eq!(s.panel, Color32::from_rgb(9, 9, 9));
        w.trace_colors = TraceColors::Cycle;
        let s = base_style(&a, &w, true);
        assert_eq!(s.trace_palette[0], Color32::from_rgb(1, 2, 3));
        assert!(s.trace_palette.len() > 1);
        w.trace = WaveStyleConfig::default().trace;
        let s = base_style(&a, &w, true);
        assert_eq!(s.trace_palette, WaveStyle::dark().trace_palette);
    }

    #[test]
    fn component_colours() {
        let n = neutral_trace(true);
        assert_eq!(component_color("HHZ", n, true), Some(n));
        let north = component_color("HHN", n, true).unwrap();
        assert_eq!(component_color("HH1", n, true), Some(north));
        let east = component_color("BHE", n, true).unwrap();
        assert_ne!(north, east);
        assert_ne!(north, n);
        assert_eq!(component_color("LOG", n, true), None);
        assert_eq!(component_color("", n, true), None);
    }

    #[test]
    fn overrides_apply_per_field_and_bad_ones_are_skipped() {
        let base = WaveStyle::dark();
        let mut o = BTreeMap::new();
        o.insert("pick_width".to_string(), toml::Value::Float(4.5));
        o.insert(
            "p_color".to_string(),
            color_value(Color32::from_rgb(10, 20, 30)),
        );
        o.insert("no_such_field".to_string(), toml::Value::Boolean(true));
        o.insert(
            "label_width".to_string(),
            toml::Value::String("wide".into()),
        );
        o.insert(
            "envelope".to_string(),
            toml::Value::try_from(EnvelopeStyle::Outline { fill: true }).unwrap(),
        );
        let (s, rejected) = apply_overrides(base.clone(), &o);
        assert_eq!(s.pick_width, 4.5);
        assert_eq!(s.p_color, Color32::from_rgb(10, 20, 30));
        assert_eq!(s.envelope, EnvelopeStyle::Outline { fill: true });
        assert_eq!(s.label_width, base.label_width);
        assert_eq!(rejected, vec!["label_width", "no_such_field"]);
        let (same, none) = apply_overrides(base.clone(), &BTreeMap::new());
        assert_eq!(same, base);
        assert!(none.is_empty());
    }

    #[test]
    fn every_field_round_trips_through_the_table() {
        let s = WaveStyle::light();
        let t = style_table(&s);
        assert!(t.len() > 40, "{} fields", t.len());
        let back: WaveStyle = toml::Value::Table(t).try_into().unwrap();
        assert_eq!(back, s);
        assert_eq!(
            color_of(&color_value(Color32::from_rgba_premultiplied(1, 2, 3, 4))),
            Some(Color32::from_rgba_premultiplied(1, 2, 3, 4))
        );
        assert_eq!(color_of(&toml::Value::Float(1.0)), None);
    }

    #[test]
    fn cache_rebuilds_only_on_change() {
        let mut c = StyleCache::default();
        let a = AppearanceConfig::default();
        let mut w = WaveStyleConfig::default();
        let s1 = c.get(&a, &w, true);
        let s2 = c.get(&a, &w, true);
        assert!(Arc::ptr_eq(&s1, &s2));
        w.overrides
            .insert("bogus".into(), toml::Value::Boolean(true));
        let s3 = c.get(&a, &w, true);
        assert!(!Arc::ptr_eq(&s1, &s3));
        assert_eq!(c.rejected(), ["bogus"]);
        assert!(!Arc::ptr_eq(&s3, &c.get(&a, &w, false)));
    }

    #[test]
    fn time_zones_and_scales() {
        assert_eq!(display_tz(TimeZoneChoice::Utc, 0.0), DisplayTz::UTC);
        assert_eq!(
            display_tz(TimeZoneChoice::UTC8, 0.0).offset_seconds,
            8 * 3600
        );
        let mut w = WaveStyleConfig::default();
        assert_eq!(amplitude_scale(&w), AmplitudeScale::Normalized);
        w.normalize_per_trace = false;
        assert_eq!(amplitude_scale(&w), AmplitudeScale::AutoAll);
        assert_eq!(humanize("pick_hit_radius"), "Pick hit radius");
        assert_eq!(humanize(""), "");
    }

    #[test]
    fn advanced_editor_lists_fields_and_resets() {
        let mut w = WaveStyleConfig::default();
        w.overrides
            .insert("pick_width".into(), toml::Value::Float(3.0));
        let base = WaveStyle::dark();
        let mut filter = String::new();
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(700.0, 3000.0))
            .with_accessibility_check(false)
            .build_ui(|ui| {
                advanced_editor(ui, &mut w, &base, &mut filter);
            });
        harness.run();
        use egui_kittest::kittest::Queryable;
        harness.get_by_label("Pick width");
        harness.get_by_label("Trace palette");
        harness.get_by_label("↺").click();
        harness.run();
        drop(harness);
        assert!(w.overrides.is_empty());
    }
}
