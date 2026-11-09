//! The event panel: processing buttons, origin summary, magnitudes and the picks table.

use egui::{RichText, Sense};
use egui_extras::{Column, TableBuilder};
use qn_core::{Epoch, Event, Phase, Pick, PickSource, StationId};

use crate::actions::Action;
use crate::app::Core;
use crate::backend::{PickMethod, VelocityModelChoice};
use crate::config::Config;
use crate::i18n::{tr, tr_args};
use crate::state::picking::PickEdit;
use crate::ui::widgets;

/// Event panel UI state.
#[derive(Clone, Debug)]
pub struct EventUi {
    /// Automatic picker to use.
    pub method: PickMethod,
}

impl EventUi {
    /// Initial state from the config.
    pub fn new(config: &Config) -> Self {
        Self {
            method: config.picking.auto_method,
        }
    }
}

/// RMS above this, in seconds, is not shown as a normal solution.
const RMS_WARN_S: f64 = 3.0;

/// A finite measurement, or an em dash when the value was not determined.
pub fn measure(v: f64, decimals: u8, unit: &str) -> String {
    if !v.is_finite() {
        return "—".to_string();
    }
    let n = format!("{v:.prec$}", prec = usize::from(decimals));
    if unit.is_empty() {
        n
    } else {
        format!("{n} {unit}")
    }
}

/// A residual at one decimal, with a real minus (`−318.8`) so the column stays one line.
pub fn signed_tenth(v: f64) -> String {
    if !v.is_finite() {
        return "—".to_string();
    }
    let sign = if v < 0.0 { "−" } else { "+" };
    format!("{sign}{:.1}", v.abs())
}

/// A quality letter, or "—" when HYPO71 left that part unset.
fn quality_part(c: char) -> String {
    if c.is_ascii_alphabetic() {
        c.to_string()
    } else {
        "—".to_string()
    }
}

/// `C` when the fit and geometry letters were not determined, otherwise `C (AB)`.
pub fn quality_label(o: &qn_core::Origin) -> String {
    let part = |c: char| {
        if c.is_ascii_alphabetic() {
            c.to_string()
        } else {
            String::new()
        }
    };
    let sub = format!("{}{}", part(o.quality_fit), part(o.quality_geometry));
    if sub.is_empty() {
        o.quality.to_string()
    } else {
        format!("{} ({sub})", o.quality)
    }
}

/// Why a solution should not be presented as a normal result.
pub fn origin_warning(o: &qn_core::Origin) -> Option<&'static str> {
    if !o.rms.is_finite() || o.rms > RMS_WARN_S {
        Some("origin.unreliable_rms")
    } else if o.quality == 'D' && (!o.erh_km.is_finite() || !o.erz_km.is_finite()) {
        Some("origin.unreliable")
    } else {
        None
    }
}

/// The residual of a pick from the origin's arrivals (matched by station and phase).
pub fn residual_of(event: &Event, pick: &Pick) -> Option<f64> {
    let o = event.origin.as_ref()?;
    let sid = pick.nslc.station_id();
    o.arrivals
        .iter()
        .find(|a| a.phase == Some(pick.phase) && a.nslc.station_id() == sid)
        .map(|a| a.residual)
}

/// Short label of a pick source.
pub fn source_label(s: &PickSource) -> String {
    match s {
        PickSource::Manual => tr("picks.manual").to_string(),
        PickSource::StaLta => "STA/LTA".into(),
        PickSource::Ml(name) => name.clone(),
    }
}

fn button(ui: &mut egui::Ui, core: &mut Core, action: Action, icon: &str, tip: &str) {
    gated_button(ui, core, action, icon, tip, true, "");
}

fn gated_button(
    ui: &mut egui::Ui,
    core: &mut Core,
    action: Action,
    icon: &str,
    tip: &str,
    enabled: bool,
    why: impl AsRef<str>,
) {
    let label = format!("{icon} {}", tr(action.i18n_key()));
    let b = egui::Button::new(label);
    let tip = match core.keys.label(action) {
        Some(c) => format!("{}  ({c})", tr(tip)),
        None => tr(tip).to_string(),
    };
    let resp = ui.add_enabled(enabled, b);
    if enabled {
        if resp.on_hover_text(tip).clicked() {
            core.push_action(action);
        }
    } else {
        resp.on_disabled_hover_text(why.as_ref());
    }
}

/// How many picks and stations a location would use.
pub fn locate_counts(event: &Event) -> (usize, usize) {
    let mut stations = std::collections::BTreeSet::new();
    for p in &event.picks {
        stations.insert(p.nslc.station_id());
    }
    (event.picks.len(), stations.len())
}

/// A location wants at least 4 picks on at least 3 stations.
pub fn locate_ready(event: &Event) -> bool {
    let (picks, stations) = locate_counts(event);
    picks >= 4 && stations >= 3
}

fn locate_why(event: &Event) -> String {
    let (picks, stations) = locate_counts(event);
    tr_args(
        "event.locate_need",
        &[("picks", &picks), ("stations", &stations)],
    )
}

fn view_has_channels(core: &Core) -> bool {
    core.state
        .workspace
        .active()
        .is_some_and(|v| !v.channels.is_empty())
}

/// Draws the panel.
pub fn show(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    if core.state.event_dirty {
        ui.label(
            egui::RichText::new(tr("event.unsaved"))
                .small()
                .color(crate::theme::status::WARN),
        )
        .on_hover_text(tr("tip.unsaved"));
    }
    ui.horizontal_wrapped(|ui| {
        gated_button(
            ui,
            core,
            Action::AutoPick,
            "⚡",
            "tip.autopick",
            view_has_channels(core),
            tr("event.auto_need"),
        );
        button(ui, core, Action::AutoLocate, "🔍", "tip.auto_locate");
        egui::ComboBox::from_id_salt("pick-method")
            .selected_text(core.ui.event.method.label())
            .width(120.0)
            .show_ui(ui, |ui| {
                for m in PickMethod::ALL {
                    if ui
                        .selectable_value(&mut core.ui.event.method, m, m.label())
                        .clicked()
                    {
                        core.config.picking.auto_method = m;
                        core.config_changed();
                    }
                }
            })
            .response
            .on_hover_text(tr("tip.pick_method"));
    });
    ui.horizontal_wrapped(|ui| {
        gated_button(
            ui,
            core,
            Action::Locate,
            "🎯",
            "tip.locate",
            locate_ready(&core.state.event),
            locate_why(&core.state.event),
        );
        let current = core.config.locator.model.clone();
        egui::ComboBox::from_id_salt("velocity-model")
            .selected_text(current.label())
            .width(130.0)
            .show_ui(ui, |ui| {
                for m in VelocityModelChoice::all() {
                    let label = m.label();
                    if ui.selectable_label(current == m, label).clicked() {
                        core.config.locator.model = m;
                        core.config_changed();
                    }
                }
            })
            .response
            .on_hover_text(tr("tip.velocity_model"));
        if ui
            .checkbox(
                &mut core.config.locator.station_terms,
                tr("event.station_terms"),
            )
            .on_hover_text(tr("tip.station_terms"))
            .changed()
        {
            core.config_changed();
        }
        if ui
            .checkbox(&mut core.config.locator.rescan, tr("event.rescan"))
            .on_hover_text(tr("tip.rescan"))
            .changed()
        {
            core.config_changed();
        }
        if core.config.locator.model == VelocityModelChoice::ThreeDH14 {
            button(ui, core, Action::BuildTables, "⊞", "tip.build_tables");
        }
    });
    let t = core.state.tables;
    if t.requested > 0 && t.busy() {
        ui.add(
            egui::ProgressBar::new(crate::backend::real::table_fraction(&t))
                .desired_height(6.0)
                .text(
                    RichText::new(tr_args(
                        "status.tables",
                        &[("ready", &t.ready), ("total", &t.requested)],
                    ))
                    .small(),
                ),
        )
        .on_hover_text(tr("tip.tables"));
    }
    ui.horizontal_wrapped(|ui| {
        gated_button(
            ui,
            core,
            Action::Magnitude,
            "📈",
            "tip.magnitude",
            core.state.event.origin.is_some(),
            tr("event.magnitude_need"),
        );
        button(
            ui,
            core,
            Action::TheoreticalArrivals,
            "⏱",
            "tip.theoretical",
        );
        button(ui, core, Action::ClearEvent, "🗑", "tip.clear_event");
    });
    ui.horizontal_wrapped(|ui| {
        button(ui, core, Action::LoadEvent, "📂", "tip.load_event");
        button(ui, core, Action::SaveEvent, "💾", "tip.save_event");
        button(ui, core, Action::ExportHypo71, "📤", "tip.export_hypo71");
    });
    ui.separator();
    autopick_note(ui, core);
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            origin_section(ui, core);
            magnitude_section(ui, core);
            picks_section(ui, core, now, false);
        });
}

/// Numbered first steps, with the same actions the inspector uses once an event exists.
fn empty_guide(ui: &mut egui::Ui, core: &mut Core) {
    ui.label(tr("event.guide_pick"));
    ui.add_space(6.0);
    ui.label(tr("event.guide_auto"));
    let channels = view_has_channels(core);
    gated_button(
        ui,
        core,
        Action::AutoPick,
        "⚡",
        "tip.autopick",
        channels,
        tr("event.auto_need"),
    );
    ui.add_space(6.0);
    ui.label(tr("event.guide_locate"));
    model_combo(ui, core);
    let ready = locate_ready(&core.state.event);
    let why = locate_why(&core.state.event);
    gated_button(ui, core, Action::Locate, "🎯", "tip.locate", ready, why);
    ui.add_space(6.0);
    ui.label(tr("event.guide_magnitude"));
    gated_button(
        ui,
        core,
        Action::Magnitude,
        "📈",
        "tip.magnitude",
        core.state.event.origin.is_some(),
        tr("event.magnitude_need"),
    );
}

fn processing_buttons(ui: &mut egui::Ui, core: &mut Core) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
        let channels = view_has_channels(core);
        gated_button(
            ui,
            core,
            Action::AutoPick,
            "⚡",
            "tip.autopick",
            channels,
            tr("event.auto_need"),
        );
        let ready = locate_ready(&core.state.event);
        let why = locate_why(&core.state.event);
        gated_button(ui, core, Action::Locate, "🎯", "tip.locate", ready, why);
        gated_button(
            ui,
            core,
            Action::Magnitude,
            "📈",
            "tip.magnitude",
            core.state.event.origin.is_some(),
            tr("event.magnitude_need"),
        );
    });
    ui.horizontal(|ui| model_combo(ui, core));
}

fn model_combo(ui: &mut egui::Ui, core: &mut Core) {
    let current = core.config.locator.model.clone();
    egui::ComboBox::from_id_salt("inspector-model")
        .selected_text(current.label())
        .width(ui.available_width().min(180.0))
        .show_ui(ui, |ui| {
            for m in VelocityModelChoice::all() {
                let label = m.label();
                if ui.selectable_label(current == m, label).clicked() {
                    core.config.locator.model = m;
                    core.config_changed();
                }
            }
        })
        .response
        .on_hover_text(tr("tip.velocity_model"));
    if core.config.locator.model == VelocityModelChoice::ThreeDH14
        && ui
            .add(egui::Button::new("⊞").frame_when_inactive(false))
            .on_hover_text(tr("tip.build_tables"))
            .clicked()
    {
        core.push_action(Action::BuildTables);
    }
}

/// File actions in the inspector's ⋯ menu: open, save, export, clear.
fn file_menu(ui: &mut egui::Ui, core: &mut Core) {
    for action in [
        Action::LoadEvent,
        Action::SaveEvent,
        Action::ExportHypo71,
        Action::ExportQuakeMl,
        Action::ExportCsv,
        Action::ExportMseed,
    ] {
        let (label, _) = core.action_label(action);
        if ui.button(label).clicked() {
            core.push_action(action);
            ui.close();
        }
    }
    ui.separator();
    let (label, _) = core.action_label(Action::ClearEvent);
    if ui.button(label).clicked() {
        core.push_action(Action::ClearEvent);
        ui.close();
    }
}

/// The clean layout's event inspector: title, unsaved state and file menu in the
/// header; auto-pick, locate (with its model) and magnitude over the origin,
/// magnitudes and picks.
pub fn inspector(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    let title = crate::ui::clean::event_title(core);
    ui.horizontal(|ui| {
        let full = ui.available_width();
        ui.set_max_width(full);
        // Close and the file menu stay on the right; the title takes what is left and elides.
        let reserved = if core.state.event_dirty { 196.0 } else { 132.0 };
        let title_w = (full - reserved).max(48.0);
        ui.allocate_ui_with_layout(
            egui::vec2(title_w, ui.spacing().interact_size.y),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.add(
                    egui::Label::new(RichText::new(&title).strong())
                        .truncate()
                        .wrap_mode(egui::TextWrapMode::Truncate),
                )
                .on_hover_text(&title);
            },
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .button(tr("event.close"))
                .on_hover_text(tr("tip.close_event_view"))
                .clicked()
            {
                crate::ui::clean::set_mode(core, crate::config::WorkspaceMode::Monitor, now);
            }
            ui.menu_button("…", |ui| file_menu(ui, core))
                .response
                .on_hover_text(tr("event.files"));
            if core.state.event_dirty {
                ui.label(
                    RichText::new(tr("event.unsaved"))
                        .small()
                        .color(crate::theme::status::WARN),
                )
                .on_hover_text(tr("tip.unsaved"));
            }
        });
    });
    ui.add_space(4.0);
    autopick_note(ui, core);
    if !crate::ui::clean::has_event(core) {
        empty_guide(ui, core);
    } else {
        processing_buttons(ui, core);
    }
    ui.add_space(4.0);
    egui::ScrollArea::vertical()
        .id_salt("inspector-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // The numbered steps already say what an empty origin, magnitude and
            // pick list would say, so those paragraphs stay hidden until there is an event.
            if crate::ui::clean::has_event(core) {
                origin_section(ui, core);
                magnitude_section(ui, core);
                picks_section(ui, core, now, true);
            }
        });
}

/// The last auto-pick's association note: no event in the window, and how many
/// picks were dropped. Shown in the inspector, not as a toast.
fn autopick_note(ui: &mut egui::Ui, core: &Core) {
    if core.state.autopick_miss {
        let text = tr("event.none_found");
        let resp = ui.label(
            RichText::new(text)
                .strong()
                .color(crate::theme::status::WARN),
        );
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, false, text));
    }
    let rejected = core
        .state
        .autopick_rejected
        .filter(|n| core.state.autopick_miss || *n > 0);
    if let Some(n) = rejected {
        let line = tr_args("event.rejected", &[("n", &n)]);
        let resp = ui.label(RichText::new(&line));
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, false, &line));
    }
}

/// One origin-card value. Non-finite numbers are an em dash with the reason on hover;
/// anything longer than the column is truncated with "…" and the full text on hover.
fn value_label(ui: &mut egui::Ui, text: &str, warn: bool) {
    let mut rich = RichText::new(text).monospace();
    if warn {
        rich = rich.color(crate::theme::status::ERROR);
    }
    let owned;
    let tip: &str = if text == "—" {
        tr("origin.undetermined")
    } else {
        owned = text.to_string();
        &owned
    };
    let resp = ui.add(
        egui::Label::new(rich)
            .truncate()
            .wrap_mode(egui::TextWrapMode::Truncate),
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, false, text));
    resp.on_hover_text(tip);
}

fn origin_row(ui: &mut egui::Ui, label: &str, value: &str, warn: bool) {
    ui.add(
        egui::Label::new(RichText::new(label).weak())
            .truncate()
            .wrap_mode(egui::TextWrapMode::Truncate),
    )
    .on_hover_text(label);
    value_label(ui, value, warn);
    ui.end_row();
}

fn origin_section(ui: &mut egui::Ui, core: &mut Core) {
    widgets::section(ui, tr("origin.title"));
    let tz = core.config.general.time_zone;
    let Some(o) = core.state.event.origin.clone() else {
        ui.label(RichText::new(tr("origin.none")).weak());
        return;
    };
    let warning = origin_warning(&o);
    let bad = warning.is_some();
    let quality_color = if bad {
        crate::theme::status::ERROR
    } else {
        match o.quality {
            'A' => crate::theme::status::OK,
            'B' => crate::theme::accent(&core.config.appearance),
            'C' => crate::theme::status::WARN,
            'D' => crate::theme::status::ERROR,
            _ => ui.visuals().weak_text_color(),
        }
    };
    if let Some(key) = warning {
        let text = tr(key);
        let resp = ui.label(
            RichText::new(text)
                .strong()
                .color(crate::theme::status::ERROR),
        );
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, false, text));
        resp.on_hover_text(text);
    }
    let place = format!(
        "{}°N  {}°E  {}{}",
        measure(o.hypo.lat, 4, ""),
        measure(o.hypo.lon, 4, ""),
        measure(o.hypo.depth_km, 1, "km"),
        if o.depth_fixed {
            format!(" ({})", tr("origin.fixed"))
        } else {
            String::new()
        }
    );
    ui.horizontal(|ui| {
        ui.set_max_width(ui.available_width());
        ui.label(
            RichText::new(format!("{}", o.quality))
                .size(28.0)
                .strong()
                .color(quality_color),
        )
        .on_hover_text(tr_args(
            "tip.quality",
            &[
                ("fit", &quality_part(o.quality_fit)),
                ("geometry", &quality_part(o.quality_geometry)),
            ],
        ));
        ui.vertical(|ui| {
            ui.label(
                RichText::new(crate::timefmt::date_time_ms(o.hypo.time, tz))
                    .monospace()
                    .strong(),
            );
            value_label(ui, &place, false);
        });
    });
    let col = ((ui.available_width() - 12.0) / 2.0).max(48.0);
    egui::Grid::new("origin-grid")
        .num_columns(2)
        .spacing([12.0, 4.0])
        .max_col_width(col)
        .striped(true)
        .show(ui, |ui| {
            origin_row(ui, tr("origin.rms"), &measure(o.rms, 2, "s"), bad);
            origin_row(ui, tr("origin.gap"), &measure(o.gap_deg, 0, "°"), false);
            origin_row(
                ui,
                tr("origin.erh"),
                &measure(o.erh_km, 1, "km"),
                bad && !o.erh_km.is_finite(),
            );
            origin_row(
                ui,
                tr("origin.erz"),
                &measure(o.erz_km, 1, "km"),
                bad && !o.erz_km.is_finite(),
            );
            origin_row(ui, tr("origin.dmin"), &measure(o.dmin_km, 1, "km"), false);
            origin_row(
                ui,
                tr("origin.phases"),
                &format!("{} P / {} S", o.n_p, o.n_s),
                false,
            );
            origin_row(ui, tr("origin.stations"), &o.n_stations.to_string(), false);
            origin_row(ui, tr("origin.quality"), &quality_label(&o), bad);
            origin_row(ui, tr("origin.model"), &o.velocity_model, false);
            origin_row(ui, tr("origin.method"), &o.method, false);
        });
}

fn magnitude_section(ui: &mut egui::Ui, core: &mut Core) {
    widgets::section(ui, tr("magnitude.title"));
    if core.state.event.magnitudes.is_empty() {
        ui.label(RichText::new(tr("magnitude.none")).weak());
        return;
    }
    for m in &core.state.event.magnitudes {
        egui::CollapsingHeader::new(
            RichText::new(format!(
                "{} {:.2} ± {:.2}   (n = {})",
                m.mag_type,
                m.value,
                m.uncertainty,
                m.n_used()
            ))
            .monospace(),
        )
        .id_salt(("mag", m.mag_type.to_string()))
        .show(ui, |ui| {
            egui::Grid::new(("sta-mags", m.mag_type.to_string()))
                .striped(true)
                .num_columns(4)
                .show(ui, |ui| {
                    ui.label(RichText::new(tr("picks.station")).strong());
                    ui.label(RichText::new(tr("magnitude.value")).strong());
                    ui.label(RichText::new(tr("magnitude.distance")).strong());
                    ui.label(RichText::new(tr("magnitude.amplitude")).strong());
                    ui.end_row();
                    for s in &m.station_magnitudes {
                        let weak = !s.used;
                        let t = |x: String| {
                            if weak {
                                RichText::new(x).monospace().weak()
                            } else {
                                RichText::new(x).monospace()
                            }
                        };
                        ui.label(t(format!("{}.{}", s.station.sta, s.channel)));
                        ui.label(t(measure(s.value, 2, "")));
                        ui.label(t(measure(s.distance_km, 1, "km")));
                        ui.label(t(if s.amplitude.is_finite() {
                            format!("{:.3e}", s.amplitude)
                        } else {
                            "—".into()
                        }));
                        ui.end_row();
                    }
                });
        });
    }
}

/// The picks table. Probability is shown only when some pick has one. Source is
/// shown only when the picks do not all share one source. `compact` (the inspector)
/// puts the hidden details in the station tooltip.
fn picks_section(ui: &mut egui::Ui, core: &mut Core, now: Epoch, compact: bool) {
    widgets::section(
        ui,
        &tr_args("picks.title", &[("n", &core.state.event.picks.len())]),
    );
    if core.state.event.picks.is_empty() {
        ui.label(RichText::new(tr("picks.none")).weak());
        return;
    }
    let tz = core.config.general.time_zone;
    let mut picks = core.state.event.picks.clone();
    picks.sort_by(|a, b| a.time.total_cmp(&b.time));
    let show_prob = picks.iter().any(|p| p.probability.is_some());
    let show_source = picks
        .first()
        .is_some_and(|first| picks.iter().any(|p| p.source != first.source));
    let mut remove: Option<(StationId, Phase)> = None;
    let mut select: Option<qn_core::Nslc> = None;
    let event = core.state.event.clone();
    egui::ScrollArea::horizontal()
        .id_salt("picks-hscroll")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let mut table = TableBuilder::new(ui)
                .id_salt(("picks-table", compact, show_source, show_prob))
                .striped(true)
                .sense(Sense::click())
                .column(Column::auto().at_least(72.0))
                .column(Column::auto().at_least(40.0))
                .column(Column::auto().at_least(108.0))
                .column(Column::auto().at_least(64.0))
                .column(Column::auto().at_least(28.0));
            if show_source {
                table = table.column(Column::auto().at_least(60.0));
            }
            if show_prob {
                table = table.column(Column::auto().at_least(36.0));
            }
            let mut keys = vec![
                "picks.station",
                "picks.phase",
                "picks.time",
                "picks.residual",
                "picks.weight",
            ];
            if show_source {
                keys.push("picks.source");
            }
            if show_prob {
                keys.push("picks.probability");
            }
            table
                .column(Column::exact(28.0))
                .header(20.0, |mut h| {
                    for key in &keys {
                        h.col(|ui| {
                            ui.label(RichText::new(tr(key)).strong());
                        });
                    }
                    h.col(|_| {});
                })
                .body(|body| {
                    body.rows(20.0, picks.len(), |mut row| {
                        let p = &picks[row.index()];
                        let res = residual_of(&event, p);
                        row.col(|ui| {
                            let prob = p
                                .probability
                                .map(|v| format!(" · {v:.2}"))
                                .unwrap_or_default();
                            let tip = if compact || !show_source || !show_prob {
                                format!("{}\n{}{prob}", p.nslc, source_label(&p.source))
                            } else {
                                p.nslc.to_string()
                            };
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("{}.{}", p.nslc.sta, p.nslc.cha))
                                        .monospace(),
                                )
                                .wrap_mode(egui::TextWrapMode::Extend),
                            )
                            .on_hover_text(tip);
                        });
                        row.col(|ui| {
                            let color = if p.phase == Phase::P {
                                core.config.waveform.pick_p
                            } else {
                                core.config.waveform.pick_s
                            };
                            ui.label(
                                RichText::new(format!("{}{}", p.phase, p.polarity.as_char()))
                                    .strong()
                                    .color(color.to_color32()),
                            )
                            .on_hover_text(tr("picks.polarity"));
                        });
                        row.col(|ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(tz.format(p.time, "%H:%M:%S%.3f")).monospace(),
                                )
                                .wrap_mode(egui::TextWrapMode::Extend),
                            );
                        });
                        row.col(|ui| {
                            let text = res.map(signed_tenth).unwrap_or_else(|| "—".into());
                            let dark = ui.visuals().dark_mode;
                            let color = res
                                .filter(|r| r.is_finite())
                                .map(|r| crate::ui::map::residual_color(r, dark))
                                .unwrap_or(ui.visuals().weak_text_color());
                            let resp = ui.add(
                                egui::Label::new(RichText::new(&text).monospace().color(color))
                                    .wrap_mode(egui::TextWrapMode::Extend),
                            );
                            if text == "—" {
                                resp.on_hover_text(tr("origin.undetermined"));
                            }
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(p.weight.to_string()).monospace())
                                .on_hover_text(tr_args(
                                    "tip.weight",
                                    &[("u", &format!("{:.3}", p.uncertainty))],
                                ));
                        });
                        if show_source {
                            row.col(|ui| {
                                ui.label(RichText::new(source_label(&p.source)).small());
                            });
                        }
                        if show_prob {
                            row.col(|ui| {
                                ui.label(
                                    RichText::new(
                                        p.probability
                                            .map(|v| format!("{v:.2}"))
                                            .unwrap_or_else(|| "—".into()),
                                    )
                                    .monospace(),
                                );
                            });
                        }
                        row.col(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("🗙").small().weak())
                                        .frame_when_inactive(false),
                                )
                                .on_hover_text(tr("tip.delete_pick"))
                                .clicked()
                            {
                                remove = Some((p.nslc.station_id(), p.phase));
                            }
                        });
                        if row.response().clicked() {
                            select = Some(p.nslc.clone());
                        }
                    });
                });
        });
    if let Some((sta, phase)) = remove {
        core.state.edit(PickEdit::Remove { sta, phase });
    }
    if let Some(n) = select {
        core.state.workspace.selected = Some(n.clone());
        if !core
            .state
            .workspace
            .active()
            .is_some_and(|v| v.channels.contains(&n))
        {
            core.open_channels(vec![n], now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{Arrival, Nslc, Origin};

    #[test]
    fn locate_needs_four_picks_on_three_stations() {
        let mut ev = Event::default();
        assert!(!locate_ready(&ev));
        for (sta, phase) in [("A", Phase::P), ("A", Phase::S), ("B", Phase::P)] {
            ev.picks
                .push(Pick::manual(Nslc::new("TW", sta, "", "BHZ"), phase, 1.0));
        }
        assert!(!locate_ready(&ev), "3 picks on 2 stations is not enough");
        ev.picks
            .push(Pick::manual(Nslc::new("TW", "C", "", "BHZ"), Phase::P, 2.0));
        assert!(locate_ready(&ev));
        let (picks, stations) = locate_counts(&ev);
        assert_eq!((picks, stations), (4, 3));
    }

    #[test]
    fn measurements_use_a_dash_and_residuals_keep_one_line() {
        assert_eq!(measure(f64::NAN, 2, "km"), "—");
        assert_eq!(measure(16.5, 1, "km"), "16.5 km");
        assert_eq!(measure(23.5, 4, ""), "23.5000");
        assert_eq!(measure(137.599, 2, "s"), "137.60 s");
        assert_eq!(signed_tenth(105.31), "+105.3");
        assert_eq!(signed_tenth(-318.78), "−318.8");
        assert_eq!(signed_tenth(f64::NAN), "—");
        let mut bad = Origin {
            rms: 137.6,
            erh_km: f64::NAN,
            erz_km: f64::NAN,
            quality: 'D',
            ..Default::default()
        };
        assert_eq!(origin_warning(&bad), Some("origin.unreliable_rms"));
        bad.rms = 0.4;
        assert_eq!(origin_warning(&bad), Some("origin.unreliable"));
        bad.erh_km = 1.2;
        bad.erz_km = 2.0;
        bad.quality = 'A';
        assert_eq!(origin_warning(&bad), None);
        let plain = Origin {
            quality: 'C',
            ..Default::default()
        };
        assert_eq!(
            quality_label(&plain),
            "C",
            "unknown sub-qualities are omitted"
        );
        assert_eq!(
            quality_label(&Origin {
                quality: 'C',
                quality_fit: ' ',
                quality_geometry: '\0',
                ..Default::default()
            }),
            "C"
        );
        assert_eq!(
            quality_label(&Origin {
                quality: 'A',
                quality_fit: 'A',
                quality_geometry: 'B',
                ..Default::default()
            }),
            "A (AB)"
        );
    }

    #[test]
    fn residual_matches_station_and_phase() {
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        let n = Nslc::new("TW", "HWA", "", "HHN");
        let p = Pick::manual(z.clone(), Phase::P, 1.0);
        let s = Pick::manual(n.clone(), Phase::S, 2.0);
        let mut ev = Event {
            picks: vec![p.clone(), s.clone()],
            ..Default::default()
        };
        assert_eq!(residual_of(&ev, &p), None);
        ev.origin = Some(Origin {
            arrivals: vec![
                Arrival {
                    nslc: z,
                    phase: Some(Phase::P),
                    residual: 0.1,
                    ..Default::default()
                },
                Arrival {
                    nslc: n,
                    phase: Some(Phase::S),
                    residual: -0.2,
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        assert_eq!(residual_of(&ev, &p), Some(0.1));
        assert_eq!(residual_of(&ev, &s), Some(-0.2));
    }

    #[test]
    fn source_labels() {
        assert_eq!(source_label(&PickSource::StaLta), "STA/LTA");
        assert_eq!(
            source_label(&PickSource::Ml("PhaseNet ETHZ".into())),
            "PhaseNet ETHZ"
        );
    }
}
