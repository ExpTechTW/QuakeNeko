//! The settings window: every user preference, applied live and saved shortly after.

use egui::{Color32, RichText};

use crate::actions::{Action, Category};
use crate::app::Core;
use crate::backend::{FdsnProvider, PickMethod, SeedLinkServer, VelocityModelChoice};
use crate::config::{Rgba, ThemeMode, WaveRendererKind};
use crate::i18n::{Lang, tr, tr_args};
use crate::keybindings::{IS_MAC, KeyChord};
use crate::theme::PRESETS;
use crate::timefmt::TimeZoneChoice;
use crate::ui::widgets;

/// Settings pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// Language, time zone, start-up.
    General,
    /// Theme and layout metrics.
    Appearance,
    /// Waveform colours and drawing.
    Waveform,
    /// Shortcuts.
    Keybindings,
    /// Picking defaults.
    Picking,
    /// Locator defaults.
    Locator,
    /// Retention and windows.
    Data,
    /// SeedLink and FDSN servers.
    Sources,
    /// Map tiles.
    Map,
    /// Rendering.
    Performance,
}

impl Page {
    /// All pages in order.
    pub const ALL: [Page; 10] = [
        Page::General,
        Page::Appearance,
        Page::Waveform,
        Page::Keybindings,
        Page::Picking,
        Page::Locator,
        Page::Data,
        Page::Sources,
        Page::Map,
        Page::Performance,
    ];

    /// i18n key of the title.
    pub fn i18n_key(self) -> &'static str {
        match self {
            Page::General => "settings.general",
            Page::Appearance => "settings.appearance",
            Page::Waveform => "settings.waveform",
            Page::Keybindings => "settings.keybindings",
            Page::Picking => "settings.picking",
            Page::Locator => "settings.locator",
            Page::Data => "settings.data",
            Page::Sources => "settings.sources",
            Page::Map => "settings.map",
            Page::Performance => "settings.performance",
        }
    }
}

/// Draws the settings window when open.
pub fn show(ctx: &egui::Context, core: &mut Core) {
    if !core.ui.settings_open {
        return;
    }
    let before = core.config.clone();
    let mut close = false;
    let response = egui::Modal::new(egui::Id::unique("qn-settings")).show(ctx, |ui| {
        ui.set_width(760.0);
        ui.set_height(520.0);
        ui.horizontal(|ui| {
            ui.heading(format!("⚙ {}", tr("settings.title")));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button("×")
                    .on_hover_text(tr("tip.close_settings"))
                    .clicked()
                {
                    close = true;
                }
            });
        });
        ui.separator();
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(150.0);
                for p in Page::ALL {
                    if ui
                        .selectable_label(core.ui.settings_page == p, tr(p.i18n_key()))
                        .clicked()
                    {
                        core.ui.settings_page = p;
                        core.ui.capture_chord = None;
                    }
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.heading(tr(core.ui.settings_page.i18n_key()));
                        ui.add_space(6.0);
                        match core.ui.settings_page {
                            Page::General => general(ui, core),
                            Page::Appearance => appearance(ui, core),
                            Page::Waveform => waveform(ui, core),
                            Page::Keybindings => keybindings(ui, core),
                            Page::Picking => picking(ui, core),
                            Page::Locator => locator(ui, core),
                            Page::Data => data(ui, core),
                            Page::Sources => sources(ui, core),
                            Page::Map => map(ui, core),
                            Page::Performance => performance(ui, core),
                        }
                    });
            });
        });
    });
    if core.config != before {
        core.config.sanitize();
        core.config_changed();
    }
    if close || response.should_close() {
        core.ui.settings_open = false;
        core.ui.capture_chord = None;
    }
}

fn grid(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([16.0, 8.0])
        .show(ui, add);
}

fn general(ui: &mut egui::Ui, core: &mut Core) {
    grid(ui, "settings-general", |ui| {
        ui.label(tr("settings.language"));
        egui::ComboBox::from_id_salt("lang")
            .selected_text(core.config.general.language.native_name())
            .show_ui(ui, |ui| {
                for l in Lang::ALL {
                    ui.selectable_value(&mut core.config.general.language, l, l.native_name());
                }
            });
        ui.end_row();
        ui.label(tr("settings.time_zone"));
        ui.horizontal(|ui| {
            let tz = &mut core.config.general.time_zone;
            ui.selectable_value(tz, TimeZoneChoice::Utc, "UTC");
            ui.selectable_value(tz, TimeZoneChoice::Local, tr("settings.tz_local"));
            let is_fixed = matches!(tz, TimeZoneChoice::FixedOffset { .. });
            if ui
                .selectable_label(is_fixed, tr("settings.tz_fixed"))
                .clicked()
                && !is_fixed
            {
                *tz = TimeZoneChoice::UTC8;
            }
            if let TimeZoneChoice::FixedOffset { minutes } = tz {
                let mut hours = *minutes as f64 / 60.0;
                if ui
                    .add(
                        egui::DragValue::new(&mut hours)
                            .range(-12.0..=14.0)
                            .speed(0.25)
                            .custom_formatter(|v, _| {
                                crate::timefmt::offset_label((v * 60.0).round() as i32)
                            }),
                    )
                    .changed()
                {
                    *minutes = (hours * 60.0).round() as i32;
                }
            }
        });
        ui.end_row();
        ui.label(tr("settings.auto_connect"));
        ui.checkbox(&mut core.config.general.auto_connect, "")
            .on_hover_text(tr("tip.auto_connect"));
        ui.end_row();
        ui.label(tr("settings.confirm_exit"));
        ui.checkbox(&mut core.config.general.confirm_on_exit, "");
        ui.end_row();
    });
    ui.add_space(8.0);
    ui.label(RichText::new(tr("settings.time")).strong());
    let before = core.config.time.clone();
    grid(ui, "settings-time", |ui| {
        ui.label(tr("settings.network_time"));
        ui.checkbox(&mut core.config.time.network_time, "")
            .on_hover_text(tr("tip.network_time"));
        ui.end_row();
        ui.label(tr("settings.time_server"));
        ui.add(egui::TextEdit::singleline(&mut core.config.time.server).desired_width(220.0));
        ui.end_row();
        ui.label(tr("settings.time_interval"));
        ui.add(
            egui::DragValue::new(&mut core.config.time.sync_interval_min)
                .range(1..=24 * 60)
                .suffix(format!(" {}", tr("settings.minutes"))),
        );
        ui.end_row();
        ui.label("");
        if ui
            .add_enabled(
                core.config.time.network_time,
                egui::Button::new(tr("settings.sync_now")),
            )
            .on_hover_text(tr("tip.sync_now"))
            .clicked()
        {
            core.sync_clock_now();
        }
        ui.end_row();
    });
    if core.config.time != before {
        core.restart_clock();
    }
}

fn color_row(ui: &mut egui::Ui, label: &str, c: &mut Rgba) {
    ui.label(label);
    let mut col: Color32 = c.to_color32();
    if ui.color_edit_button_srgba(&mut col).changed() {
        *c = Rgba::from_color32(col);
    }
    ui.end_row();
}

fn optional_color_row(ui: &mut egui::Ui, label: &str, c: &mut Option<Rgba>, default: Color32) {
    ui.label(label);
    ui.horizontal(|ui| {
        let mut on = c.is_some();
        if ui
            .checkbox(&mut on, "")
            .on_hover_text(tr("tip.custom_colour"))
            .changed()
        {
            *c = on.then(|| Rgba::from_color32(default));
        }
        if let Some(v) = c {
            let mut col = v.to_color32();
            if ui.color_edit_button_srgba(&mut col).changed() {
                *v = Rgba::from_color32(col);
            }
        }
    });
    ui.end_row();
}

fn appearance(ui: &mut egui::Ui, core: &mut Core) {
    let mut reset_layout = false;
    let mode = &mut core.config.layout.mode;
    grid(ui, "settings-layout", |ui| {
        ui.label(tr("settings.layout"));
        ui.horizontal(|ui| {
            for m in crate::config::LayoutMode::ALL {
                ui.selectable_value(mode, m, tr(m.i18n_key()))
                    .on_hover_text(tr("tip.layout"));
            }
            reset_layout = ui.button(tr("action.reset_layout")).clicked();
        });
        ui.end_row();
    });
    if reset_layout {
        core.push_action(crate::actions::Action::ResetLayout);
    }
    let a = &mut core.config.appearance;
    grid(ui, "settings-appearance", |ui| {
        ui.label(tr("settings.theme"));
        ui.horizontal(|ui| {
            for m in ThemeMode::ALL {
                ui.selectable_value(&mut a.theme, m, tr(m.i18n_key()));
            }
        });
        ui.end_row();
        ui.label(tr("settings.preset"));
        ui.horizontal_wrapped(|ui| {
            for p in PRESETS {
                let selected = a.preset == p.id;
                let text = RichText::new(format!("● {}", tr(p.name_key))).color(p.accent);
                if ui.selectable_label(selected, text).clicked() {
                    a.preset = p.id.to_string();
                    a.accent = None;
                }
            }
        });
        ui.end_row();
        let preset_accent = crate::theme::preset(&a.preset).accent;
        optional_color_row(ui, tr("settings.accent"), &mut a.accent, preset_accent);
        let dark = ui.visuals().dark_mode;
        let pal = crate::theme::palette(
            &crate::config::AppearanceConfig {
                custom: Default::default(),
                ..a.clone()
            },
            dark,
        );
        optional_color_row(
            ui,
            tr("settings.window_bg"),
            &mut a.custom.window_bg,
            pal.window_bg,
        );
        optional_color_row(
            ui,
            tr("settings.panel_bg"),
            &mut a.custom.panel_bg,
            pal.panel_bg,
        );
        optional_color_row(
            ui,
            tr("settings.widget_bg"),
            &mut a.custom.widget_bg,
            pal.widget_bg,
        );
        optional_color_row(ui, tr("settings.text"), &mut a.custom.text, pal.text);
        optional_color_row(
            ui,
            tr("settings.weak_text"),
            &mut a.custom.weak_text,
            pal.weak_text,
        );
        ui.label(tr("settings.corner_radius"));
        ui.add(egui::Slider::new(&mut a.corner_radius, 0.0..=16.0).step_by(1.0));
        ui.end_row();
        ui.label(tr("settings.spacing"));
        ui.add(egui::Slider::new(&mut a.spacing, 0.6..=1.6));
        ui.end_row();
        ui.label(tr("settings.font_size"));
        ui.add(egui::Slider::new(&mut a.font_size, 10.0..=22.0).step_by(0.5));
        ui.end_row();
        ui.label(tr("settings.ui_scale"));
        ui.add(egui::Slider::new(&mut a.ui_scale, 0.6..=2.0).step_by(0.05));
        ui.end_row();
        ui.label(tr("settings.animations"));
        ui.checkbox(&mut a.animations, "");
        ui.end_row();
    });
    if ui.button(tr("settings.reset_appearance")).clicked() {
        core.config.appearance = Default::default();
    }
}

fn waveform(ui: &mut egui::Ui, core: &mut Core) {
    let w = &mut core.config.waveform;
    let default_bg = ui.visuals().extreme_bg_color;
    grid(ui, "settings-waveform", |ui| {
        optional_color_row(
            ui,
            tr("settings.wave_background"),
            &mut w.background,
            default_bg,
        );
        color_row(ui, tr("settings.wave_trace"), &mut w.trace);
        ui.label(tr("settings.trace_colors"));
        ui.horizontal_wrapped(|ui| {
            for c in crate::config::TraceColors::ALL {
                ui.selectable_value(&mut w.trace_colors, c, tr(c.i18n_key()));
            }
        })
        .response
        .on_hover_text(tr("tip.trace_colors"));
        ui.end_row();
        ui.label(tr("settings.wave_width"));
        ui.add(egui::Slider::new(&mut w.trace_width, 0.5..=4.0).suffix(" px"));
        ui.end_row();
        color_row(ui, tr("settings.wave_pick_p"), &mut w.pick_p);
        color_row(ui, tr("settings.wave_pick_s"), &mut w.pick_s);
        color_row(ui, tr("settings.wave_theo_p"), &mut w.theoretical_p);
        color_row(ui, tr("settings.wave_theo_s"), &mut w.theoretical_s);
        color_row(ui, tr("settings.wave_grid"), &mut w.grid);
        color_row(ui, tr("settings.wave_cursor"), &mut w.cursor);
        color_row(ui, tr("settings.wave_selection"), &mut w.selection);
        ui.label(tr("settings.wave_row_height"));
        ui.add(egui::Slider::new(&mut w.row_height, 24.0..=200.0));
        ui.end_row();
        ui.label(tr("settings.wave_clip"));
        ui.checkbox(&mut w.clip, "");
        ui.end_row();
        ui.label(tr("settings.wave_grid_show"));
        ui.checkbox(&mut w.show_grid, "");
        ui.end_row();
        ui.label(tr("settings.wave_normalize"));
        ui.checkbox(&mut w.normalize_per_trace, "")
            .on_hover_text(tr("tip.normalize"));
        ui.end_row();
    });
    if ui.button(tr("settings.reset_waveform")).clicked() {
        core.config.waveform = Default::default();
    }
    ui.add_space(6.0);
    let dark = ui.visuals().dark_mode;
    egui::CollapsingHeader::new(tr("settings.wave_advanced"))
        .id_salt("wave-style-advanced-header")
        .show(ui, |ui| {
            ui.label(
                RichText::new(tr("settings.wave_advanced_help"))
                    .small()
                    .weak(),
            );
            let base = crate::ui::wavestyle::base_style(
                &core.config.appearance,
                &core.config.waveform,
                dark,
            );
            crate::ui::wavestyle::advanced_editor(
                ui,
                &mut core.config.waveform,
                &base,
                &mut core.ui.style_filter,
            );
            let rejected = core.ui.wave_styles.rejected();
            if !rejected.is_empty() {
                ui.colored_label(
                    crate::theme::status::WARN,
                    format!("{}: {}", tr("settings.style_rejected"), rejected.join(", ")),
                );
            }
        });
}

fn keybindings(ui: &mut egui::Ui, core: &mut Core) {
    // Capture a chord for the action being edited.
    if let Some(action) = core.ui.capture_chord {
        let pressed = ui.ctx().input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => Some((*modifiers, *key)),
                _ => None,
            })
        });
        if let Some((mods, key)) = pressed {
            if key == egui::Key::Escape && mods.is_none() {
                core.ui.capture_chord = None;
            } else {
                let chord = KeyChord::from_event(mods, key, IS_MAC);
                let mut chords = core.keys.chords(action).to_vec();
                if !chords.contains(&chord) {
                    chords.insert(0, chord);
                }
                core.keys.set(action, chords);
                core.config.keybindings = core.keys.to_overrides();
                core.ui.capture_chord = None;
            }
            ui.ctx().input_mut(|i| i.events.clear());
        }
    }
    let conflicts = core.keys.conflicts();
    if !conflicts.is_empty() {
        ui.colored_label(
            crate::theme::status::WARN,
            tr_args("settings.conflicts", &[("n", &conflicts.len())]),
        );
    }
    ui.label(
        RichText::new(tr("settings.keybindings_help"))
            .small()
            .weak(),
    );
    for cat in Category::ALL {
        widgets::section(ui, tr(cat.i18n_key()));
        egui::Grid::new(("keys", cat.i18n_key()))
            .num_columns(3)
            .striped(true)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                for &a in Action::ALL.iter().filter(|a| a.category() == cat) {
                    ui.label(tr(a.i18n_key()));
                    ui.horizontal(|ui| {
                        let chords = core.keys.chords(a).to_vec();
                        for c in &chords {
                            let clash = !core.keys.conflicts_with(a, c).is_empty();
                            let text = RichText::new(c.to_string()).monospace();
                            let text = if clash {
                                text.color(crate::theme::status::ERROR)
                            } else {
                                text
                            };
                            let r = ui.add(egui::Button::new(text).small());
                            let r = if clash {
                                let names: Vec<&str> = core
                                    .keys
                                    .conflicts_with(a, c)
                                    .iter()
                                    .map(|x| tr(x.i18n_key()))
                                    .collect();
                                r.on_hover_text(tr_args(
                                    "tip.conflict",
                                    &[("actions", &names.join(", "))],
                                ))
                            } else {
                                r.on_hover_text(tr("tip.remove_chord"))
                            };
                            if r.clicked() {
                                let rest: Vec<KeyChord> =
                                    chords.iter().filter(|x| *x != c).copied().collect();
                                core.keys.set(a, rest);
                                core.config.keybindings = core.keys.to_overrides();
                            }
                        }
                        if chords.is_empty() {
                            ui.label(RichText::new("—").weak());
                        }
                    });
                    ui.horizontal(|ui| {
                        let capturing = core.ui.capture_chord == Some(a);
                        let label = if capturing {
                            tr("settings.press_keys")
                        } else {
                            tr("settings.add_chord")
                        };
                        if ui
                            .selectable_label(capturing, label)
                            .on_hover_text(tr("tip.add_chord"))
                            .clicked()
                        {
                            core.ui.capture_chord = if capturing { None } else { Some(a) };
                        }
                        if ui
                            .small_button("↺")
                            .on_hover_text(tr("tip.reset_chord"))
                            .clicked()
                        {
                            core.keys.reset(a);
                            core.config.keybindings = core.keys.to_overrides();
                        }
                    });
                    ui.end_row();
                }
            });
    }
    if ui.button(tr("settings.reset_all_keys")).clicked() {
        core.keys = Default::default();
        core.config.keybindings.clear();
    }
}

fn picking(ui: &mut egui::Ui, core: &mut Core) {
    let p = &mut core.config.picking;
    grid(ui, "settings-picking", |ui| {
        for (i, b) in p.weight_bounds.iter_mut().enumerate() {
            ui.label(tr_args("settings.weight_bound", &[("w", &i)]));
            ui.add(
                egui::DragValue::new(b)
                    .range(0.0..=5.0)
                    .speed(0.005)
                    .suffix(" s"),
            );
            ui.end_row();
        }
        ui.label(tr("settings.default_uncertainty"));
        ui.add(
            egui::DragValue::new(&mut p.default_uncertainty)
                .range(0.001..=5.0)
                .speed(0.005)
                .suffix(" s"),
        );
        ui.end_row();
        ui.label(tr("settings.auto_method"));
        ui.horizontal(|ui| {
            for m in PickMethod::ALL {
                ui.selectable_value(&mut p.auto_method, m, m.label());
            }
        });
        ui.end_row();
        ui.label("STA / LTA");
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut p.params.sta_s)
                    .range(0.05..=10.0)
                    .speed(0.05)
                    .suffix(" s"),
            );
            ui.add(
                egui::DragValue::new(&mut p.params.lta_s)
                    .range(1.0..=120.0)
                    .speed(0.5)
                    .suffix(" s"),
            );
        });
        ui.end_row();
        ui.label(tr("settings.trigger_ratio"));
        ui.add(
            egui::DragValue::new(&mut p.params.trigger_ratio)
                .range(1.0..=50.0)
                .speed(0.1),
        );
        ui.end_row();
        ui.label(tr("settings.phasenet_thresholds"));
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut p.params.p_threshold)
                    .range(0.01..=1.0)
                    .speed(0.01)
                    .prefix("P "),
            );
            ui.add(
                egui::DragValue::new(&mut p.params.s_threshold)
                    .range(0.01..=1.0)
                    .speed(0.01)
                    .prefix("S "),
            );
        });
        ui.end_row();
    });
    core.ui.event.method = core.config.picking.auto_method;
}

fn locator(ui: &mut egui::Ui, core: &mut Core) {
    let l = &mut core.config.locator;
    grid(ui, "settings-locator", |ui| {
        ui.label(tr("settings.velocity_model"));
        ui.vertical(|ui| {
            for m in VelocityModelChoice::all() {
                let label = m.label();
                ui.radio_value(&mut l.model, m, label);
            }
        });
        ui.end_row();
        ui.label(tr("event.station_terms"));
        ui.checkbox(&mut l.station_terms, "")
            .on_hover_text(tr("tip.station_terms"));
        ui.end_row();
        ui.label(tr("event.rescan"));
        ui.checkbox(&mut l.rescan, "")
            .on_hover_text(tr("tip.rescan"));
        ui.end_row();
        ui.label(tr("settings.fix_depth"));
        ui.horizontal(|ui| {
            let mut fixed = l.fix_depth.is_some();
            if ui.checkbox(&mut fixed, "").changed() {
                l.fix_depth = fixed.then_some(10.0);
            }
            if let Some(d) = &mut l.fix_depth {
                ui.add(
                    egui::DragValue::new(d)
                        .range(0.0..=700.0)
                        .speed(0.5)
                        .suffix(" km"),
                );
            }
        });
        ui.end_row();
    });
}

fn data(ui: &mut egui::Ui, core: &mut Core) {
    let d = &mut core.config.data;
    grid(ui, "settings-data", |ui| {
        ui.label(tr("settings.retention"));
        let mut minutes = d.retention_s / 60.0;
        if ui
            .add(
                egui::DragValue::new(&mut minutes)
                    .range(1.0..=10080.0)
                    .suffix(" min"),
            )
            .changed()
        {
            d.retention_s = minutes * 60.0;
        }
        ui.end_row();
        ui.label(tr("settings.live_span"));
        ui.add(
            egui::DragValue::new(&mut d.live_span_s)
                .range(5.0..=3600.0)
                .suffix(" s"),
        );
        ui.end_row();
        ui.label(tr("settings.backfill"));
        ui.checkbox(&mut d.backfill, "")
            .on_hover_text(tr("tip.backfill"));
        ui.end_row();
        ui.label(tr("settings.resp_dir"));
        ui.horizontal(|ui| {
            let mut text = d
                .resp_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            if ui
                .add(
                    egui::TextEdit::singleline(&mut text)
                        .hint_text(tr("settings.resp_dir_hint"))
                        .desired_width(220.0),
                )
                .on_hover_text(tr("tip.resp_dir"))
                .changed()
            {
                d.resp_dir = (!text.trim().is_empty()).then(|| text.trim().into());
            }
        });
        ui.end_row();
        ui.label(tr("settings.seedlink_rewind"));
        ui.add(
            egui::DragValue::new(&mut d.seedlink_rewind_s)
                .range(0.0..=3600.0)
                .suffix(" s"),
        )
        .on_hover_text(tr("tip.seedlink_rewind"));
        ui.end_row();
        ui.label(tr("settings.heli_hours"));
        ui.add(
            egui::DragValue::new(&mut d.helicorder_hours)
                .range(0.25..=48.0)
                .speed(0.25)
                .suffix(" h"),
        );
        ui.end_row();
        ui.label(tr("settings.heli_row"));
        ui.add(
            egui::DragValue::new(&mut d.helicorder_row_minutes)
                .range(1.0..=60.0)
                .suffix(" min"),
        );
        ui.end_row();
        ui.label(tr("settings.fetch_window"));
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut d.fetch_pre_s)
                    .range(0.0..=3600.0)
                    .prefix("−")
                    .suffix(" s"),
            );
            ui.add(
                egui::DragValue::new(&mut d.fetch_post_s)
                    .range(1.0..=7200.0)
                    .prefix("+")
                    .suffix(" s"),
            );
        });
        ui.end_row();
        ui.label(tr("settings.nearest"));
        ui.add(egui::DragValue::new(&mut d.nearest_stations).range(1..=200));
        ui.end_row();
    });
}

fn sources(ui: &mut egui::Ui, core: &mut Core) {
    let s = &mut core.config.sources;
    widgets::section(ui, "SeedLink");
    let mut remove = None;
    egui::Grid::new("seedlink-list")
        .num_columns(4)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            for (i, srv) in s.seedlink.iter_mut().enumerate() {
                ui.add(
                    egui::TextEdit::singleline(&mut srv.name)
                        .desired_width(140.0)
                        .hint_text(tr("settings.name")),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut srv.host)
                        .desired_width(200.0)
                        .hint_text(tr("settings.host")),
                );
                ui.add(egui::DragValue::new(&mut srv.port).range(1..=65535));
                if ui
                    .small_button("🗙")
                    .on_hover_text(tr("tip.remove_server"))
                    .clicked()
                {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
    if let Some(i) = remove {
        s.seedlink.remove(i);
    }
    if ui
        .button(format!("➕ {}", tr("settings.add_seedlink")))
        .clicked()
    {
        s.seedlink.push(SeedLinkServer {
            name: format!("SeedLink {}", s.seedlink.len() + 1),
            host: "localhost".into(),
            port: 18000,
        });
    }
    widgets::section(ui, "FDSN");
    let mut remove = None;
    egui::Grid::new("fdsn-list")
        .num_columns(6)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            for (i, p) in s.fdsn.iter_mut().enumerate() {
                ui.add(
                    egui::TextEdit::singleline(&mut p.name)
                        .desired_width(120.0)
                        .hint_text(tr("settings.name")),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut p.base_url)
                        .desired_width(220.0)
                        .hint_text("https://"),
                );
                ui.checkbox(&mut p.station, "station");
                ui.checkbox(&mut p.dataselect, "dataselect");
                ui.checkbox(&mut p.event, "event");
                if ui
                    .small_button("🗙")
                    .on_hover_text(tr("tip.remove_server"))
                    .clicked()
                {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
    if let Some(i) = remove {
        s.fdsn.remove(i);
    }
    ui.horizontal(|ui| {
        if ui
            .button(format!("➕ {}", tr("settings.add_fdsn")))
            .clicked()
        {
            s.fdsn.push(FdsnProvider {
                name: format!("FDSN {}", s.fdsn.len() + 1),
                base_url: "https://".into(),
                station: true,
                dataselect: true,
                event: true,
            });
        }
        if ui.button(tr("settings.restore_sources")).clicked() {
            s.seedlink = crate::backend::default_seedlink_servers();
            s.fdsn = crate::backend::default_fdsn_providers();
        }
    });
    grid(ui, "provider-roles", |ui| {
        ui.label(tr("settings.waveform_provider"));
        let names: Vec<String> = s
            .fdsn
            .iter()
            .filter(|f| f.dataselect)
            .map(|f| f.name.clone())
            .collect();
        provider_combo(ui, "waveform-provider", &mut s.waveform_provider, &names)
            .on_hover_text(tr("tip.waveform_provider"));
        ui.end_row();
        ui.label(tr("settings.event_provider"));
        let names: Vec<String> = s
            .fdsn
            .iter()
            .filter(|f| f.event)
            .map(|f| f.name.clone())
            .collect();
        provider_combo(ui, "event-provider", &mut s.event_provider, &names)
            .on_hover_text(tr("tip.event_provider"));
        ui.end_row();
    });
    ui.label(RichText::new(tr("settings.restart_needed")).small().weak());
}

fn provider_combo(
    ui: &mut egui::Ui,
    id: &str,
    current: &mut String,
    names: &[String],
) -> egui::Response {
    egui::ComboBox::from_id_salt(id)
        .selected_text(if names.contains(current) {
            current.clone()
        } else {
            format!("{} ({})", current, tr("settings.provider_missing"))
        })
        .show_ui(ui, |ui| {
            for n in names {
                ui.selectable_value(current, n.clone(), n);
            }
        })
        .response
}

fn map(ui: &mut egui::Ui, core: &mut Core) {
    // Layer toggles live on the map toolbar. This page keeps the home centre only.
    let m = &mut core.config.map;
    grid(ui, "settings-map", |ui| {
        ui.label(tr("settings.map_center"));
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut m.center[0])
                    .range(-90.0..=90.0)
                    .speed(0.05)
                    .suffix("°N"),
            );
            ui.add(
                egui::DragValue::new(&mut m.center[1])
                    .range(-180.0..=180.0)
                    .speed(0.05)
                    .suffix("°E"),
            );
        });
        ui.end_row();
    });
    ui.add_space(8.0);
    ui.label(RichText::new(tr("settings.map_note")).small().weak());
}

fn performance(ui: &mut egui::Ui, core: &mut Core) {
    let gpu = core.options.gpu;
    let p = &mut core.config.performance;
    grid(ui, "settings-performance", |ui| {
        ui.label(tr("settings.wave_renderer"));
        ui.vertical(|ui| {
            for k in WaveRendererKind::ALL {
                ui.radio_value(&mut p.wave_renderer, k, tr(k.i18n_key()));
            }
            if !gpu && p.wave_renderer == WaveRendererKind::Gpu {
                ui.label(
                    RichText::new(tr("settings.renderer_no_gpu"))
                        .small()
                        .color(crate::theme::status::WARN),
                );
            }
        })
        .response
        .on_hover_text(tr("tip.wave_renderer"));
        ui.end_row();
        ui.label(tr("settings.vsync"));
        ui.checkbox(&mut p.vsync, "");
        ui.end_row();
        ui.label(tr("settings.msaa"));
        ui.horizontal(|ui| {
            ui.selectable_value(&mut p.msaa, 1, tr("settings.off"));
            ui.selectable_value(&mut p.msaa, 4, "4×");
            ui.label(RichText::new(tr("settings.restart_needed")).small().weak());
        });
        ui.end_row();
        ui.label(tr("settings.max_fps"));
        ui.add(egui::Slider::new(&mut p.max_fps, 10..=240));
        ui.end_row();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_has_a_title() {
        for p in Page::ALL {
            assert!(
                crate::i18n::has_key(Lang::En, p.i18n_key()),
                "{}",
                p.i18n_key()
            );
        }
    }
}
