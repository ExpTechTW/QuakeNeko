//! The catalog panel: an FDSN-style event query form and the result list; clicking
//! an event loads waveforms around it for the nearest stations.

use egui::{RichText, Sense};
use egui_extras::{Column, TableBuilder};
use qn_core::Epoch;

use crate::actions::Action;
use crate::app::Core;
use crate::backend::{DataSource, EventQuery, GeoRegion, TimeWindow};
use crate::config::Config;
use crate::i18n::{tr, tr_args};

/// Region presets for the query.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RegionPreset {
    /// Taiwan and surroundings.
    #[default]
    Taiwan,
    /// Within a radius of the map centre.
    Nearby,
    /// No restriction.
    World,
}

impl RegionPreset {
    /// All presets.
    pub const ALL: [RegionPreset; 3] = [
        RegionPreset::Taiwan,
        RegionPreset::Nearby,
        RegionPreset::World,
    ];

    /// i18n key of the label.
    pub fn i18n_key(self) -> &'static str {
        match self {
            RegionPreset::Taiwan => "catalog.region_taiwan",
            RegionPreset::Nearby => "catalog.region_nearby",
            RegionPreset::World => "catalog.region_world",
        }
    }

    /// The region (centre used by `Nearby`).
    pub fn region(self, centre: [f64; 2]) -> Option<GeoRegion> {
        match self {
            RegionPreset::Taiwan => Some(GeoRegion::Box {
                min_lat: 21.0,
                max_lat: 26.5,
                min_lon: 119.0,
                max_lon: 123.0,
            }),
            RegionPreset::Nearby => Some(GeoRegion::Circle {
                lat: centre[0],
                lon: centre[1],
                max_radius_deg: 5.0,
            }),
            RegionPreset::World => None,
        }
    }
}

/// Catalog form state.
#[derive(Clone, Debug)]
pub struct CatalogUi {
    /// Source key (`fdsn:<name>`); empty = the configured event provider.
    pub source_key: String,
    /// Look back this many hours.
    pub hours: f64,
    /// Minimum magnitude.
    pub min_mag: f64,
    /// Region preset.
    pub region: RegionPreset,
    /// Map centre for `Nearby`.
    pub centre: [f64; 2],
    /// Maximum events.
    pub limit: u32,
}

impl Default for CatalogUi {
    fn default() -> Self {
        Self {
            source_key: String::new(),
            hours: 168.0,
            min_mag: 3.0,
            region: RegionPreset::Taiwan,
            centre: [23.7, 121.0],
            limit: 200,
        }
    }
}

impl CatalogUi {
    /// The source to query: the chosen one when it has an event service, else the configured
    /// event provider. `None` when no event service is configured.
    pub fn source(&self, config: &Config) -> Option<DataSource> {
        if let Some(s) = config
            .sources
            .by_key(&self.source_key)
            .filter(DataSource::has_events)
        {
            return Some(s);
        }
        config.sources.event_fdsn().cloned().map(DataSource::Fdsn)
    }

    /// The query for the form at time `now`.
    pub fn query(&self, now: Epoch) -> EventQuery {
        EventQuery {
            window: TimeWindow::new(now - self.hours * 3600.0, now),
            min_mag: Some(self.min_mag),
            max_mag: None,
            min_depth_km: None,
            max_depth_km: None,
            region: self.region.region(self.centre),
            limit: Some(self.limit),
        }
    }
}

/// Draws the panel.
pub fn show(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    let sources: Vec<DataSource> = core
        .config
        .sources
        .all()
        .into_iter()
        .filter(DataSource::has_events)
        .collect();
    let current = core.ui.catalog.source(&core.config);
    core.ui.catalog.centre = core.config.map.center;
    egui::Grid::new("catalog-form")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            ui.label(tr("catalog.source"));
            egui::ComboBox::from_id_salt("catalog-source")
                .selected_text(current.as_ref().map(DataSource::name).unwrap_or("—"))
                .show_ui(ui, |ui| {
                    for s in &sources {
                        if ui
                            .selectable_label(
                                current.as_ref().is_some_and(|c| c.key() == s.key()),
                                s.name(),
                            )
                            .clicked()
                        {
                            core.ui.catalog.source_key = s.key();
                        }
                    }
                })
                .response
                .on_hover_text(tr("tip.catalog_source"));
            ui.end_row();
            ui.label(tr("catalog.period"));
            ui.add(
                egui::DragValue::new(&mut core.ui.catalog.hours)
                    .range(1.0..=24.0 * 365.0)
                    .speed(1.0)
                    .suffix(" h"),
            )
            .on_hover_text(tr("tip.catalog_period"));
            ui.end_row();
            ui.label(tr("catalog.min_mag"));
            ui.add(
                egui::DragValue::new(&mut core.ui.catalog.min_mag)
                    .range(-2.0..=9.0)
                    .speed(0.1),
            )
            .on_hover_text(tr("tip.catalog_min_mag"));
            ui.end_row();
            ui.label(tr("catalog.region"));
            egui::ComboBox::from_id_salt("catalog-region")
                .selected_text(tr(core.ui.catalog.region.i18n_key()))
                .show_ui(ui, |ui| {
                    for r in RegionPreset::ALL {
                        ui.selectable_value(&mut core.ui.catalog.region, r, tr(r.i18n_key()));
                    }
                });
            ui.end_row();
        });
    let chord = core
        .keys
        .label(Action::FetchCatalog)
        .map(|c| format!("  {c}"))
        .unwrap_or_default();
    if ui
        .button(format!("⟳ {}{chord}", tr("action.fetch_catalog")))
        .on_hover_text(tr("tip.fetch_catalog"))
        .clicked()
    {
        core.push_action(Action::FetchCatalog);
    }
    ui.separator();
    let entries = core.state.catalog.clone();
    if entries.is_empty() {
        crate::ui::widgets::empty_state(ui, "📋", tr("catalog.empty"));
        return;
    }
    ui.label(
        RichText::new(tr_args("catalog.count", &[("n", &entries.len())]))
            .small()
            .weak(),
    );
    let tz = core.config.general.time_zone;
    let mut load: Option<usize> = None;
    TableBuilder::new(ui)
        .id_salt("catalog-table")
        .striped(true)
        .sense(Sense::click())
        .column(Column::auto().at_least(110.0))
        .column(Column::auto().at_least(34.0))
        .column(Column::auto().at_least(34.0))
        .column(Column::remainder().at_least(60.0).clip(true))
        .header(20.0, |mut h| {
            for key in [
                "catalog.time",
                "catalog.mag",
                "catalog.depth",
                "catalog.region_col",
            ] {
                h.col(|ui| {
                    ui.label(RichText::new(tr(key)).strong());
                });
            }
        })
        .body(|body| {
            body.rows(20.0, entries.len(), |mut row| {
                let i = row.index();
                let e = &entries[i];
                let selected = core.state.selected_catalog.as_deref() == Some(e.id.as_str());
                row.set_selected(selected);
                row.col(|ui| {
                    ui.label(RichText::new(tz.format(e.time, "%m-%d %H:%M:%S")).monospace());
                });
                row.col(|ui| {
                    let m = e
                        .magnitude
                        .map(|m| format!("{m:.1}"))
                        .unwrap_or_else(|| "—".into());
                    ui.label(RichText::new(m).monospace().strong());
                });
                row.col(|ui| {
                    ui.label(RichText::new(format!("{:.0}", e.depth_km)).monospace());
                });
                row.col(|ui| {
                    // One line per row: long region names are elided (full name on hover).
                    ui.add(egui::Label::new(&e.region).truncate());
                });
                if row
                    .response()
                    .on_hover_text(tr("tip.catalog_row"))
                    .clicked()
                {
                    load = Some(i);
                }
            });
        });
    if let Some(i) = load {
        let entry = entries[i].clone();
        let source = match &current {
            Some(s) if s.has_waveforms() => s.clone(),
            _ => core
                .waveform_source()
                .unwrap_or_else(|| core.active_source()),
        };
        let d = &core.config.data;
        let cmds = core.state.cmd_load_catalog_event(
            &entry,
            source,
            core.config.locator.model.clone(),
            d.nearest_stations,
            d.fetch_pre_s,
            d.fetch_post_s,
            now,
        );
        core.send(cmds);
        if core.config.layout.mode == crate::config::LayoutMode::Clean {
            crate::ui::clean::set_mode(core, crate::config::WorkspaceMode::Analyze, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_from_form() {
        let ui = CatalogUi {
            hours: 2.0,
            min_mag: 3.5,
            region: RegionPreset::World,
            ..Default::default()
        };
        let q = ui.query(10_000.0);
        assert_eq!(q.window, TimeWindow::new(2800.0, 10_000.0));
        assert_eq!(q.min_mag, Some(3.5));
        assert!(q.region.is_none());
        let taiwan = RegionPreset::Taiwan.region([0.0, 0.0]).unwrap();
        assert!(taiwan.contains(23.5, 121.0));
        assert!(taiwan.contains(23.5, 119.0));
        assert!(!taiwan.contains(23.5, 118.6));
        let defaults = CatalogUi::default();
        assert_eq!((defaults.hours, defaults.min_mag), (168.0, 3.0));
        assert!(
            RegionPreset::Nearby
                .region([23.5, 121.0])
                .unwrap()
                .contains(24.0, 121.5)
        );
    }

    #[test]
    fn source_falls_back_to_the_event_provider() {
        let config = Config::default();
        let mut ui = CatalogUi::default();
        assert_eq!(ui.source(&config).unwrap().name(), "USGS");
        ui.source_key = "fdsn:USGS".into();
        assert_eq!(ui.source(&config).unwrap().name(), "USGS");
        ui.source_key = "seedlink:missing".into();
        assert_eq!(ui.source(&config).unwrap().name(), "USGS");
        let mut config = config;
        config.sources.fdsn.clear();
        ui.source_key.clear();
        assert!(ui.source(&config).is_none());
    }
}
