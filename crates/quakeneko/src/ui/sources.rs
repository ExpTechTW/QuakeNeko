//! Data sources and the station browser: source selection and connection, a station
//! query (network / station / channel codes and region) answered by SeedLink
//! `INFO STREAMS` or an FDSN station service, a filtered network → station → channel tree
//! with favourites, user groups (Swarm-compatible), multi-selection, drag-and-drop and
//! "Stream selected". Opening a channel streams it (connecting if needed) and backfills
//! the view from the FDSN waveform provider.

use std::collections::BTreeSet;

use egui::RichText;
use qn_core::{Epoch, Nslc, Station};

use crate::actions::Action;
use crate::app::Core;
use crate::backend::{DataSource, GeoRegion, StationQuery, wildcard_match};
use crate::config::{StationGroup, format_swarm_groups, parse_swarm_groups};
use crate::i18n::{tr, tr_args};
use crate::ui::catalog::RegionPreset;
use crate::ui::widgets;

/// Most stations the tree lists at once (large servers offer thousands).
pub const MAX_SHOWN: usize = 400;

/// UI state of the station browser.
#[derive(Clone, Debug)]
pub struct SourcesUi {
    /// Search text.
    pub search: String,
    /// Selected channels.
    pub selected: BTreeSet<Nslc>,
    /// Name for a new group.
    pub new_group: String,
    /// Network code(s) to query and show (wildcards, comma lists; empty = any).
    pub network: String,
    /// Station code(s).
    pub station: String,
    /// Channel code(s), e.g. `BH?,HH?`.
    pub channel: String,
    /// Region of the query and the list.
    pub region: RegionPreset,
}

impl Default for SourcesUi {
    fn default() -> Self {
        Self {
            search: String::new(),
            selected: BTreeSet::new(),
            new_group: String::new(),
            network: String::new(),
            station: String::new(),
            channel: String::new(),
            region: RegionPreset::World,
        }
    }
}

impl SourcesUi {
    /// The station query of the form (`centre` for the "nearby" region).
    pub fn query(&self, centre: [f64; 2]) -> StationQuery {
        StationQuery {
            network: self.network.trim().to_string(),
            station: self.station.trim().to_string(),
            location: String::new(),
            channel: self.channel.trim().to_string(),
            region: self.region.region(centre),
            window: None,
        }
    }

    /// The filter the tree applies.
    pub fn filter(&self, centre: [f64; 2]) -> StationFilter {
        StationFilter {
            network: self.network.trim().to_string(),
            station: self.station.trim().to_string(),
            channel: self.channel.trim().to_string(),
            text: self.search.clone(),
            region: self.region.region(centre),
        }
    }
}

/// Which stations and channels the browser shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StationFilter {
    /// Network code(s) (wildcards).
    pub network: String,
    /// Station code(s).
    pub station: String,
    /// Channel code(s).
    pub channel: String,
    /// Free text (see [`station_matches`]).
    pub text: String,
    /// Region; stations without coordinates are left out while one is set.
    pub region: Option<GeoRegion>,
}

impl StationFilter {
    /// The station's channels the filter keeps.
    pub fn channels(&self, st: &Station) -> Vec<Nslc> {
        st.nslcs()
            .into_iter()
            .filter(|n| wildcard_match(&self.channel, &n.cha))
            .collect()
    }

    /// Whether the station is shown.
    pub fn keeps(&self, st: &Station) -> bool {
        wildcard_match(&self.network, &st.id.net)
            && wildcard_match(&self.station, &st.id.sta)
            && (self.channel.trim().is_empty() || !self.channels(st).is_empty())
            && station_matches(st, &self.text)
            && self.region.is_none_or(|r| {
                st.lat.is_finite() && st.lon.is_finite() && r.contains(st.lat, st.lon)
            })
    }
}

/// Whether a station matches a search query (code, name, network or channel; case-insensitive;
/// whitespace-separated terms must all match).
pub fn station_matches(st: &Station, query: &str) -> bool {
    let hay = format!(
        "{}.{} {} {}",
        st.id.net,
        st.id.sta,
        st.name,
        st.channels
            .iter()
            .map(|c| c.cha.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    )
    .to_lowercase();
    query
        .split_whitespace()
        .all(|term| hay.contains(&term.to_lowercase()))
}

/// Toggles a channel in a selection set; returns whether it is now selected.
pub fn toggle(selected: &mut BTreeSet<Nslc>, nslc: &Nslc) -> bool {
    if !selected.remove(nslc) {
        selected.insert(nslc.clone());
        true
    } else {
        false
    }
}

/// Draws the panel.
pub fn show(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    source_selector(ui, core, now);
    ui.add_space(2.0);
    query_form(ui, core, now);
    ui.add_space(4.0);
    ui.add(
        egui::TextEdit::singleline(&mut core.ui.sources.search)
            .hint_text(format!("🔍 {}", tr("sources.search_hint")))
            .desired_width(f32::INFINITY),
    )
    .on_hover_text(tr("tip.station_search"));
    ui.add_space(2.0);
    let bottom_h = if core.ui.sources.selected.is_empty() {
        0.0
    } else {
        64.0
    };
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height((ui.available_height() - bottom_h).max(60.0))
        .show(ui, |ui| {
            groups_section(ui, core, now);
            station_tree(ui, core, now);
        });
    // The selection actions only while something is selected.
    if !core.ui.sources.selected.is_empty() {
        ui.separator();
        selection_bar(ui, core, now);
    }
}

fn source_selector(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    widgets::section(ui, tr("sources.data_source"));
    let sources = core.config.sources.all();
    let active = core.active_source();
    // The short name only (never wrapped); the address is in the tooltip and, dimmed,
    // next to each name in the list.
    let tip = match active.address() {
        a if a.is_empty() => tr("tip.data_source").to_string(),
        a => format!("{}\n{a}", active.label()),
    };
    egui::ComboBox::from_id_salt("source-select")
        .selected_text(active.short_label())
        .truncate()
        .width(ui.available_width())
        .show_ui(ui, |ui| {
            ui.set_min_width(260.0);
            for s in &sources {
                let selected = s.key() == active.key();
                let r = ui
                    .selectable_label(
                        selected,
                        (
                            RichText::new(s.short_label()),
                            RichText::new(s.address()).small().weak(),
                        ),
                    )
                    .on_hover_text(s.label());
                if r.clicked() && !selected {
                    core.config.sources.active = s.key();
                    core.config_changed();
                    // One source is connected at a time. Switching the dropdown
                    // drops the previous connection; its waveforms stay and are labelled.
                    core.disconnect_other_sources(s.name(), now);
                }
            }
        })
        .response
        .on_hover_text(tip);
    let connected = active.is_realtime() && core.state.is_connected(active.name());
    if connected {
        if ui
            .button(format!("⏹ {}", tr("action.disconnect")))
            .on_hover_text(tr("tip.disconnect"))
            .clicked()
        {
            core.push_action(Action::Disconnect);
        }
    } else if ui
        .button(format!("▶ {}", tr("action.connect")))
        .on_hover_text(tr("tip.connect"))
        .clicked()
    {
        core.push_action(Action::Connect);
    }
    if let DataSource::SeedLink(_) = &active
        && let Some(st) = core.state.link_stats.get(active.name())
        && core.state.is_connected(active.name())
    {
        ui.label(
            RichText::new(tr_args(
                "sources.link_stats",
                &[
                    ("pps", &format!("{:.1}", st.packets_per_s)),
                    ("dropped", &st.dropped),
                ],
            ))
            .small()
            .weak(),
        );
    }
    let _ = now;
}

/// The station query: codes and region, answered by SeedLink `INFO STREAMS` (the streams
/// a server offers, no coordinates) or the FDSN station service (coordinates and
/// responses).
fn query_form(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    let active = core.active_source();
    egui::CollapsingHeader::new(tr("sources.query"))
        .id_salt("station-query")
        .default_open(true)
        .show(ui, |ui| {
            let f = &mut core.ui.sources;
            egui::Grid::new("station-query-grid")
                .num_columns(2)
                .spacing([6.0, 3.0])
                .show(ui, |ui| {
                    for (label, value, hint) in [
                        ("sources.network", &mut f.network, "IU,TW"),
                        ("sources.station", &mut f.station, "ANMO"),
                        ("sources.channel", &mut f.channel, "BH?,HH?"),
                    ] {
                        ui.label(tr(label));
                        ui.add(
                            egui::TextEdit::singleline(value)
                                .hint_text(hint)
                                .desired_width(f32::INFINITY),
                        )
                        .on_hover_text(tr("tip.code_patterns"));
                        ui.end_row();
                    }
                    ui.label(tr("catalog.region"));
                    egui::ComboBox::from_id_salt("station-region")
                        .selected_text(tr(f.region.i18n_key()))
                        .show_ui(ui, |ui| {
                            for r in RegionPreset::ALL {
                                ui.selectable_value(&mut f.region, r, tr(r.i18n_key()));
                            }
                        });
                    ui.end_row();
                });
            let query = core.ui.sources.query(core.config.map.center);
            ui.horizontal_wrapped(|ui| {
                if let DataSource::SeedLink(_) = &active
                    && ui
                        .button(format!("📡 {}", tr("sources.list_streams")))
                        .on_hover_text(tr("tip.list_streams"))
                        .clicked()
                {
                    let cmd = core
                        .state
                        .cmd_fetch_stations(active.clone(), query.clone(), now);
                    core.send([cmd]);
                }
                if let Some(meta) = core.config.sources.stations_for(&active)
                    && ui
                        .button(format!(
                            "🌐 {}",
                            tr_args("sources.query_fdsn", &[("name", &meta.name())])
                        ))
                        .on_hover_text(tr("tip.query_fdsn"))
                        .clicked()
                {
                    if query.network.is_empty()
                        && query.station.is_empty()
                        && query.region.is_none()
                    {
                        core.toast(crate::backend::LogLevel::Warn, "toast.query_too_broad", &[]);
                    } else {
                        let cmd = core.state.cmd_fetch_stations(meta, query, now);
                        core.send([cmd]);
                    }
                }
            });
        });
}

fn groups_section(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    let favourites = core.config.stations.favourites.clone();
    if !favourites.is_empty() {
        egui::CollapsingHeader::new(format!("★ {}", tr("sources.favourites")))
            .default_open(true)
            .show(ui, |ui| {
                for key in favourites {
                    let channels: Vec<Nslc> = qn_core::StationId::parse(&key)
                        .and_then(|sid| core.state.stations.get(&sid))
                        .map(|s| s.nslcs())
                        .unwrap_or_default();
                    ui.horizontal(|ui| {
                        let r = ui
                            .selectable_label(false, &key)
                            .on_hover_text(tr("tip.open_station"));
                        if r.double_clicked() || r.clicked() {
                            core.open_channels(channels.clone(), now);
                        }
                    });
                }
            });
    }
    let groups = core.config.stations.groups.clone();
    egui::CollapsingHeader::new(format!("📁 {}", tr("sources.groups")))
        .default_open(!groups.is_empty())
        .show(ui, |ui| {
            if groups.is_empty() {
                ui.label(RichText::new(tr("sources.no_groups")).small().weak());
            }
            let mut delete = None;
            for (i, g) in groups.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui
                        .button(format!("▶ {}", g.name))
                        .on_hover_text(tr_args("tip.open_group", &[("n", &g.channels.len())]))
                        .clicked()
                    {
                        core.open_channels(g.nslcs(), now);
                    }
                    if ui
                        .small_button("🗙")
                        .on_hover_text(tr("tip.delete_group"))
                        .clicked()
                    {
                        delete = Some(i);
                    }
                });
            }
            if let Some(i) = delete {
                core.config.stations.groups.remove(i);
                core.config_changed();
            }
            ui.horizontal(|ui| {
                if ui
                    .small_button(tr("sources.import_groups"))
                    .on_hover_text(tr("tip.import_groups"))
                    .clicked()
                {
                    import_groups(core);
                }
                if ui
                    .small_button(tr("sources.export_groups"))
                    .on_hover_text(tr("tip.export_groups"))
                    .clicked()
                {
                    export_groups(core);
                }
            });
        });
}

fn import_groups(core: &mut Core) {
    if !core.options.dialogs {
        return;
    }
    let Some(path) = rfd::FileDialog::new()
        .add_filter("Swarm groups", &["config", "txt"])
        .pick_file()
    else {
        return;
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let groups = parse_swarm_groups(&text);
            let n = groups.len();
            for g in groups {
                match core
                    .config
                    .stations
                    .groups
                    .iter_mut()
                    .find(|x| x.name == g.name)
                {
                    Some(existing) => *existing = g,
                    None => core.config.stations.groups.push(g),
                }
            }
            core.config_changed();
            core.toast(
                crate::backend::LogLevel::Info,
                "toast.groups_imported",
                &[("n", &n)],
            );
        }
        Err(e) => core.toast(
            crate::backend::LogLevel::Error,
            "toast.file_error",
            &[("error", &e)],
        ),
    }
}

fn export_groups(core: &mut Core) {
    if !core.options.dialogs {
        return;
    }
    let Some(path) = rfd::FileDialog::new()
        .set_file_name("SwarmGroups.config")
        .save_file()
    else {
        return;
    };
    let text = format_swarm_groups(&core.config.stations.groups);
    if let Err(e) = crate::backend::io::write_atomic(&path, text.as_bytes()) {
        core.toast(
            crate::backend::LogLevel::Error,
            "toast.file_error",
            &[("error", &format!("{e:#}"))],
        );
    }
}

fn station_tree(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    if core.state.stations.is_empty() {
        widgets::empty_state(ui, "📡", tr("sources.no_stations"));
        return;
    }
    let filter = core.ui.sources.filter(core.config.map.center);
    let (by_net, total) = filtered_tree(core.state.stations.values(), &filter, MAX_SHOWN);
    if total == 0 {
        ui.label(RichText::new(tr("sources.no_match")).weak());
    } else if total > MAX_SHOWN {
        ui.label(
            RichText::new(tr_args(
                "sources.showing_first",
                &[("n", &MAX_SHOWN), ("total", &total)],
            ))
            .small()
            .color(crate::theme::status::WARN),
        );
    }
    let open = total <= 60;
    for (net, stations) in by_net {
        egui::CollapsingHeader::new(
            RichText::new(format!("{net}  ·  {}", stations.len())).strong(),
        )
        .id_salt(("net", &net))
        .default_open(open)
        .show(ui, |ui| {
            for st in stations {
                station_row(ui, core, &st, &filter, now);
            }
        });
    }
}

/// The stations `filter` keeps, by network, at most `limit` of them; and how many it keeps
/// in all.
pub fn filtered_tree<'a>(
    stations: impl IntoIterator<Item = &'a Station>,
    filter: &StationFilter,
    limit: usize,
) -> (std::collections::BTreeMap<String, Vec<Station>>, usize) {
    let mut by_net: std::collections::BTreeMap<String, Vec<Station>> = Default::default();
    let mut total = 0usize;
    for st in stations.into_iter().filter(|s| filter.keeps(s)) {
        total += 1;
        if total <= limit {
            by_net
                .entry(st.id.net.clone())
                .or_default()
                .push(st.clone());
        }
    }
    (by_net, total)
}

/// One station: a single row (status dot, code, dim name, channel count; favourite and
/// open on hover) that expands to its channels.
fn station_row(
    ui: &mut egui::Ui,
    core: &mut Core,
    st: &Station,
    filter: &StationFilter,
    now: Epoch,
) {
    let key = st.id.to_string();
    let channels = filter.channels(st);
    let live = channels.iter().any(|n| core.state.streams.is_live(n, now));
    let id = egui::Id::unique(("qn-station-row", &key));
    let state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
    let row = egui::Rect::from_min_size(
        ui.cursor().min,
        egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
    );
    let hovered = ui.rect_contains_pointer(row);
    let fav = core.config.stations.is_favourite(&key);
    let weak = ui.visuals().weak_text_color();
    state
        .show_header(ui, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if hovered
                    && ui
                        .add(egui::Button::new("⊕").frame_when_inactive(false))
                        .on_hover_text(tr("tip.open_station"))
                        .clicked()
                {
                    core.open_channels(channels.clone(), now);
                }
                if hovered || fav {
                    let star = RichText::new(if fav { "★" } else { "☆" }).color(if fav {
                        crate::theme::status::WARN
                    } else {
                        weak
                    });
                    if ui
                        .add(egui::Button::new(star).frame_when_inactive(false))
                        .on_hover_text(tr("tip.favourite"))
                        .clicked()
                    {
                        core.config.stations.toggle_favourite(&key);
                        core.config_changed();
                    }
                }
                if !hovered {
                    ui.label(
                        RichText::new(channels.len().to_string())
                            .small()
                            .color(weak),
                    )
                    .on_hover_text(tr_args("tip.channel_count", &[("n", &channels.len())]));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    widgets::dot(
                        ui,
                        if live {
                            crate::theme::status::OK
                        } else {
                            crate::theme::status::IDLE
                        },
                    );
                    let label = ui
                        .dnd_drag_source(
                            egui::Id::unique(("drag-sta", &key)),
                            channels.clone(),
                            |ui| {
                                ui.label(RichText::new(&st.id.sta).strong().monospace());
                            },
                        )
                        .response
                        .on_hover_text(format!(
                            "{} — {}\n{}\n{}",
                            key,
                            st.name,
                            if st.lat.is_finite() && st.lon.is_finite() {
                                format!("{:.4}°, {:.4}°, {:.0} m", st.lat, st.lon, st.elev_m)
                            } else {
                                tr("sources.no_coordinates").to_string()
                            },
                            tr("tip.drag_station")
                        ));
                    if label.double_clicked() {
                        core.open_channels(channels.clone(), now);
                    }
                    ui.add(
                        egui::Label::new(RichText::new(&st.name).small().color(weak)).truncate(),
                    );
                });
            });
        })
        .body(|ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for n in &channels {
                    let selected = core.ui.sources.selected.contains(n);
                    let r = ui
                        .dnd_drag_source(
                            egui::Id::unique(("drag-cha", n.to_string())),
                            vec![n.clone()],
                            |ui| {
                                ui.selectable_label(
                                    selected,
                                    RichText::new(&n.cha).monospace().small(),
                                )
                            },
                        )
                        .inner
                        .on_hover_text(format!("{n}\n{}", tr("tip.channel")));
                    if r.double_clicked() {
                        core.open_channels(vec![n.clone()], now);
                    } else if r.clicked() {
                        toggle(&mut core.ui.sources.selected, n);
                    }
                }
            });
        });
}

fn selection_bar(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    let n = core.ui.sources.selected.len();
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(tr_args("sources.selected", &[("n", &n)])).small());
        ui.add_enabled_ui(n > 0, |ui| {
            let chord = core
                .keys
                .label(Action::StreamSelected)
                .map(|c| format!("  {c}"))
                .unwrap_or_default();
            if ui
                .button(
                    RichText::new(format!("▶ {}{chord}", tr("action.stream_selected"))).strong(),
                )
                .on_hover_text(tr("tip.stream_selected"))
                .clicked()
            {
                core.push_action(Action::StreamSelected);
            }
            if ui
                .button(tr("sources.open_selected"))
                .on_hover_text(tr("tip.open_selected"))
                .clicked()
            {
                let sel: Vec<Nslc> = core.ui.sources.selected.iter().cloned().collect();
                core.open_channels(sel, now);
            }
            if ui
                .small_button("🗙")
                .on_hover_text(tr("tip.clear_selection"))
                .clicked()
            {
                core.ui.sources.selected.clear();
            }
        });
    });
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut core.ui.sources.new_group)
                .hint_text(tr("sources.group_name"))
                .desired_width(120.0),
        );
        let can = n > 0 && !core.ui.sources.new_group.trim().is_empty();
        if ui
            .add_enabled(can, egui::Button::new(tr("sources.save_group")))
            .on_hover_text(tr("tip.save_group"))
            .clicked()
        {
            let name = core.ui.sources.new_group.trim().to_string();
            let channels = core
                .ui
                .sources
                .selected
                .iter()
                .map(|c| format!("{}.{}.{}.{}", c.net, c.sta, c.loc, c.cha))
                .collect();
            core.config.stations.groups.retain(|g| g.name != name);
            core.config
                .stations
                .groups
                .push(StationGroup { name, channels });
            core.ui.sources.new_group.clear();
            core.config_changed();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_matches_code_name_and_channels() {
        let stations = crate::backend::fixture_bh_stations();
        let st = stations
            .iter()
            .find(|s| s.id.net == "TW" && s.id.sta == "NACB")
            .unwrap();
        assert!(station_matches(st, ""));
        assert!(station_matches(st, "nacb"));
        assert!(station_matches(st, "tw.nacb"));
        assert!(station_matches(st, "BHZ"));
        assert!(station_matches(st, "tw bhz"));
        assert!(!station_matches(st, "tato"));
    }

    #[test]
    fn filters_by_codes_channels_and_region() {
        let stations = crate::backend::fixture_bh_stations();
        let all = StationFilter::default();
        assert!(stations.iter().all(|s| all.keeps(s)));
        let f = StationFilter {
            network: "TW".into(),
            station: "N*".into(),
            channel: "BHZ".into(),
            ..Default::default()
        };
        let kept: Vec<_> = stations.iter().filter(|s| f.keeps(s)).collect();
        assert!(!kept.is_empty() && kept.iter().all(|s| s.id.sta.starts_with('N')));
        assert_eq!(f.channels(kept[0]).len(), 1);
        let none = StationFilter {
            channel: "HHZ".into(),
            ..Default::default()
        };
        assert!(stations.iter().all(|s| !none.keeps(s)));
        // The recorded stations sit inside the Taiwan box. A station with no coordinates
        // is left out while a region is set.
        let ui = SourcesUi {
            region: RegionPreset::Taiwan,
            ..Default::default()
        };
        let tw = ui.filter([0.0, 0.0]);
        assert!(stations.iter().all(|s| tw.keeps(s)));
        let mut lost = stations[0].clone();
        lost.lat = f64::NAN;
        assert!(!tw.keeps(&lost) && all.keeps(&lost));
        let near = SourcesUi {
            region: RegionPreset::Nearby,
            ..Default::default()
        }
        .filter([60.0, 0.0]);
        assert!(stations.iter().all(|s| !near.keeps(s)));
    }

    #[test]
    fn tree_is_capped_and_query_follows_the_form() {
        let stations = crate::backend::fixture_bh_stations();
        let (tree, total) = filtered_tree(stations.iter(), &StationFilter::default(), 5);
        assert_eq!(total, stations.len());
        assert_eq!(tree.values().map(Vec::len).sum::<usize>(), 5);
        let ui = SourcesUi {
            network: " IU ".into(),
            channel: "BH?".into(),
            region: RegionPreset::Taiwan,
            ..Default::default()
        };
        let q = ui.query([0.0, 0.0]);
        assert_eq!((q.network.as_str(), q.channel.as_str()), ("IU", "BH?"));
        assert!(q.region.is_some());
        assert!(SourcesUi::default().query([0.0, 0.0]).region.is_none());
    }

    #[test]
    fn toggling_selection() {
        let mut s = BTreeSet::new();
        let n = Nslc::new("TW", "HWA", "", "HHZ");
        assert!(toggle(&mut s, &n));
        assert!(s.contains(&n));
        assert!(!toggle(&mut s, &n));
        assert!(s.is_empty());
    }
}
