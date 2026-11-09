//! The map: qn-map's GPU vector map (the ExpTech basemap TREM-Lite and DPIP use, with
//! optional terrain relief and OSM street map), stations as triangles coloured by
//! status or residual, the epicentre star with its ERH, great-circle paths to the
//! picked stations, P/S wavefronts and catalog events. Clicking a station opens its
//! channels.
//!
//! The persisted settings live in `config.map`; the camera and layer toggles are
//! copied into qn-map's `MapState` every frame (cheap), the config being the truth.

use std::sync::Arc;

use egui::Color32;
use qn_core::{Epoch, Phase, StationId};
use qn_map::{
    CatalogEvent, Epicenter, ErrorEllipse, GreatCircle, MapConfig as ViewConfig, MapEvent,
    MapOverlays, MapState, MapView, StationMarker, StreetGroup, StreetSection, Wavefront,
};

use crate::app::Core;
use crate::config::{Config, MapConfig};
use crate::i18n::tr;
use crate::theme::status;

/// A tile source with nothing in it (tests and `--no-network` runs).
struct NoTiles;

impl qn_map::TileLoader for NoTiles {
    fn load(
        &self,
        _: qn_map::Source,
        _: qn_map::TileId,
    ) -> Result<Option<Vec<u8>>, qn_map::FetchError> {
        Ok(None)
    }
}

/// Map UI state: the widget (tile caches, interaction) and its camera.
pub struct MapUi {
    /// The qn-map widget.
    pub view: MapView,
    /// Camera and layers (toggles mirrored from `config.map`).
    pub state: MapState,
    /// Overlays, rebuilt from the app state every frame (allocations reused).
    overlays: MapOverlays,
    /// Origin the camera last flew to, so a later pan is left alone.
    centered_origin: Option<(u64, u64)>,
}

impl MapUi {
    /// Initial state from the config. With `tiles_enabled` off nothing is downloaded.
    pub fn new(config: &Config, tiles_enabled: bool) -> Self {
        let view_config = if tiles_enabled {
            ViewConfig {
                cache_dir: directories::ProjectDirs::from("tw", "ExpTech", "QuakeNeko")
                    .map(|d| d.cache_dir().join("map-tiles")),
                ..ViewConfig::default()
            }
        } else {
            ViewConfig {
                loader: Some(Arc::new(NoTiles)),
                workers: 1,
                ..ViewConfig::default()
            }
        };
        let mut state = MapState::default();
        let m = &config.map;
        state.jump_to(m.center[0], m.center[1], m.zoom);
        sync_layers(&mut state, m);
        Self {
            view: MapView::new("quakeneko-map", view_config),
            state,
            overlays: MapOverlays::default(),
            centered_origin: None,
        }
    }
}

/// Copies the persisted layer choice into the widget state.
fn sync_layers(state: &mut MapState, m: &MapConfig) {
    m.base.apply(state);
    state.street_groups = m.street_groups;
    state.town_labels = m.town_labels;
}

/// Diverging colour for a residual: blue (early, −1 s) → neutral (0) → red
/// (late, +1 s). The neutral end is light grey on a dark theme and dark grey on
/// a light one, so small residuals stay readable on either background.
pub fn residual_color(residual: f64, dark_mode: bool) -> Color32 {
    let t = (residual / 1.0).clamp(-1.0, 1.0) as f32;
    let mid = if dark_mode {
        Color32::from_rgb(0xD8, 0xD8, 0xD8)
    } else {
        Color32::from_rgb(0x4A, 0x4A, 0x4A)
    };
    if t < 0.0 {
        crate::theme::mix(mid, Color32::from_rgb(0x3B, 0x7D, 0xDD), -t)
    } else {
        crate::theme::mix(mid, Color32::from_rgb(0xE0, 0x3C, 0x31), t)
    }
}

/// The i18n key of a street-map group's name.
pub fn group_key(g: StreetGroup) -> &'static str {
    match g {
        StreetGroup::Surface => "map.group_surface",
        StreetGroup::Parks => "map.group_parks",
        StreetGroup::LandUse => "map.group_land_use",
        StreetGroup::AirportAreas => "map.group_airport_areas",
        StreetGroup::Water => "map.group_water",
        StreetGroup::Rivers => "map.group_rivers",
        StreetGroup::Boundaries => "map.group_boundaries",
        StreetGroup::Buildings => "map.group_buildings",
        StreetGroup::Roads => "map.group_roads",
        StreetGroup::RoadNames => "map.group_road_names",
        StreetGroup::WaterNames => "map.group_water_names",
        StreetGroup::Peaks => "map.group_peaks",
        StreetGroup::AirportNames => "map.group_airport_names",
        StreetGroup::PlaceNames => "map.group_place_names",
        StreetGroup::Poi => "map.group_poi",
        StreetGroup::HouseNumbers => "map.group_house_numbers",
    }
}

/// The i18n key of a street-map section's title.
pub fn section_key(s: StreetSection) -> &'static str {
    match s {
        StreetSection::NaturalFeatures => "map.section_natural",
        StreetSection::RoadsAndBuildings => "map.section_roads",
        StreetSection::LabelsAndPlaces => "map.section_labels",
    }
}

/// The residual of the first used arrival of `station` (P preferred).
fn station_residual(core: &Core, sid: &StationId) -> Option<f64> {
    let o = core.state.event.origin.as_ref()?;
    let mut res: Vec<_> = o
        .arrivals
        .iter()
        .filter(|a| &a.nslc.station_id() == sid)
        .collect();
    res.sort_by_key(|a| a.phase != Some(Phase::P));
    res.first().map(|a| a.residual)
}

/// The street-map groups, by section, as checkboxes. True when anything changed.
pub fn street_groups_ui(ui: &mut egui::Ui, m: &mut MapConfig) -> bool {
    let mut changed = false;
    for section in StreetSection::ALL {
        crate::ui::widgets::section(ui, tr(section_key(section)));
        for &g in section.groups() {
            let mut on = m.street_groups.contains(g);
            if ui.checkbox(&mut on, tr(group_key(g))).changed() {
                m.street_groups.set(g, on);
                changed = true;
            }
        }
    }
    ui.add_space(4.0);
    if ui
        .add_enabled(
            m.street_groups != qn_map::StreetGroups::all(),
            egui::Button::new(tr("map.restore_all")),
        )
        .clicked()
    {
        m.street_groups = qn_map::StreetGroups::all();
        changed = true;
    }
    changed
}

/// The map's toolbar: one base-style control, street groups when that base is
/// streets, then the overlay toggles and recentre.
fn toolbar(ui: &mut egui::Ui, core: &mut Core) {
    let m = &mut core.config.map;
    let mut changed = false;
    let tip = |name: &str, tip: &str| format!("{} — {}", tr(name), tr(tip));
    changed |= crate::ui::widgets::segmented(
        ui,
        "qn-map-base",
        &mut m.base,
        &[
            (
                qn_map::MapBase::Standard,
                tr("map.base_standard"),
                tr("tip.map_base_standard"),
            ),
            (
                qn_map::MapBase::Terrain,
                tr("map.base_terrain"),
                tr("tip.map_terrain"),
            ),
            (
                qn_map::MapBase::Streets,
                tr("map.base_streets"),
                tr("tip.map_streets"),
            ),
        ],
    );
    let streets = m.base == qn_map::MapBase::Streets;
    ui.add_enabled_ui(streets, |ui| {
        ui.menu_button("▣", |ui| {
            ui.set_min_width(200.0);
            changed |= street_groups_ui(ui, m);
        })
        .response
        .on_hover_text(tip("map.layers", "tip.map_layers"))
        .on_disabled_hover_text(tr("tip.map_layers_need_streets"));
    });
    ui.separator();
    changed |= ui
        .toggle_value(&mut m.town_labels, "🏷")
        .on_hover_text(tip("map.town_labels", "tip.map_town_labels"))
        .changed();
    changed |= ui
        .toggle_value(&mut m.catalog, "📋")
        .on_hover_text(tip("map.catalog", "tip.map_catalog"))
        .changed();
    changed |= ui
        .toggle_value(&mut m.color_by_residual, "◑")
        .on_hover_text(tip("map.color_by_residual", "tip.residual_colours"))
        .changed();
    changed |= ui
        .toggle_value(&mut m.wavefronts, "◎")
        .on_hover_text(tip("map.wavefronts", "tip.map_wavefronts"))
        .changed();
    if changed {
        core.config_changed();
    }
    if ui
        .add(egui::Button::new("⌖").frame_when_inactive(false))
        .on_hover_text(tip("map.recenter", "tip.recenter"))
        .clicked()
    {
        let (lat, lon) = core
            .state
            .event
            .origin
            .as_ref()
            .map(|o| (o.hypo.lat, o.hypo.lon))
            .unwrap_or((core.config.map.center[0], core.config.map.center[1]));
        let zoom = core.ui.map.state.zoom;
        core.ui.map.state.fly_to(lat, lon, zoom, 0.6);
    }
}

/// Rebuilds the overlays from the app state (reusing the vectors).
fn build_overlays(core: &mut Core, now: Epoch, dark_mode: bool) {
    let accent = crate::theme::accent(&core.config.appearance);
    let by_residual = core.config.map.color_by_residual;
    let p_color = core.config.waveform.pick_p.to_color32();
    let picked: Vec<StationId> = core
        .state
        .event
        .picks
        .iter()
        .map(|p| p.nslc.station_id())
        .collect();
    let selected = core
        .state
        .workspace
        .selected
        .as_ref()
        .map(|n| n.station_id());
    let origin = core.state.event.origin.clone();
    let mut o = std::mem::take(&mut core.ui.map.overlays);
    o.stations.clear();
    o.paths.clear();
    o.catalog.clear();
    for st in core.state.stations.values() {
        let residual = station_residual(core, &st.id);
        let is_picked = picked.contains(&st.id);
        let live = st
            .nslcs()
            .iter()
            .any(|n| core.state.streams.is_live(n, now));
        let fill = if is_picked {
            match residual {
                Some(r) if by_residual => residual_color(r, dark_mode),
                _ => accent,
            }
        } else if live {
            status::OK
        } else {
            status::IDLE
        };
        let mut tooltip = format!("{} — {}", st.id, st.name);
        if let Some(r) = residual {
            tooltip.push_str(&format!("\n{} {r:+.2} s", tr("picks.residual")));
        }
        tooltip.push_str(&format!("\n{}", tr("tip.map_station")));
        let mut marker = StationMarker::new(st.id.to_string(), st.lat, st.lon, fill);
        marker.selected = selected.as_ref() == Some(&st.id);
        marker.tooltip = Some(tooltip);
        o.stations.push(marker);
        if let Some(org) = &origin
            && is_picked
        {
            o.paths.push(GreatCircle {
                from: (org.hypo.lat, org.hypo.lon),
                to: (st.lat, st.lon),
                color: p_color.gamma_multiply(0.85),
                width: 1.5,
            });
        }
    }
    o.epicenter = origin.as_ref().map(|org| {
        let mut e = Epicenter::new(org.hypo.lat, org.hypo.lon);
        if org.erh_km.is_finite() && org.erh_km > 0.0 {
            e.error = Some(ErrorEllipse::circle(org.erh_km));
        }
        e.label = core
            .state
            .event
            .preferred_magnitude()
            .map(|m| format!("{} {:.1}", m.mag_type, m.value));
        e
    });
    o.wavefront = origin
        .as_ref()
        .filter(|_| core.config.map.wavefronts)
        .map(|org| Wavefront::new(org.hypo.lat, org.hypo.lon, org.hypo.depth_km, org.hypo.time));
    for e in core
        .state
        .catalog
        .iter()
        .filter(|_| core.config.map.catalog)
    {
        o.catalog.push(CatalogEvent {
            lat: e.lat,
            lon: e.lon,
            magnitude: e.magnitude,
            stroke: accent.gamma_multiply(0.7),
            fill: Color32::TRANSPARENT,
        });
    }
    o.now = Some(now);
    core.ui.map.overlays = o;
}

/// Draws the map panel with its toolbar.
pub fn show(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    show_with(ui, core, now, &mut |_, _| {});
}

/// Draws the map panel; `header` starts the toolbar row (the clean layout's canvas
/// switcher).
pub fn show_with(
    ui: &mut egui::Ui,
    core: &mut Core,
    now: Epoch,
    header: &mut dyn FnMut(&mut egui::Ui, &mut Core),
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        header(ui, core);
        toolbar(ui, core);
    });
    build_overlays(core, now, ui.visuals().dark_mode);
    if let Some(o) = &core.state.event.origin {
        let key = (o.hypo.lat.to_bits(), o.hypo.lon.to_bits());
        if core.ui.map.centered_origin != Some(key) {
            core.ui.map.centered_origin = Some(key);
            let zoom = core.ui.map.state.zoom.max(7.0);
            core.ui.map.state.fly_to(o.hypo.lat, o.hypo.lon, zoom, 0.5);
        }
    }
    sync_layers(&mut core.ui.map.state, &core.config.map);
    let crate::ui::UiState { map, .. } = &mut core.ui;
    let out = map.view.show(ui, &mut map.state, &map.overlays);
    let rect = out.response.rect;
    if map.overlays.stations.is_empty() {
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            tr("map.no_stations"),
            egui::FontId::proportional(13.0),
            ui.visuals().weak_text_color(),
        );
    }
    let mut open: Option<String> = None;
    for e in out.events {
        match e {
            MapEvent::StationClicked { id, .. } => open = Some(id),
            MapEvent::ViewChanged { zoom, .. } => core.config.map.zoom = zoom,
            MapEvent::StationHovered { .. } | MapEvent::MapClicked { .. } => {}
        }
    }
    if let Some(id) = open
        && let Some(st) = core
            .state
            .stations
            .values()
            .find(|s| s.id.to_string() == id)
    {
        let channels = st.nslcs();
        core.open_channels(channels, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn residual_colours_diverge() {
        for dark in [true, false] {
            let early = residual_color(-1.0, dark);
            let late = residual_color(2.0, dark);
            assert!(early.b() > early.r());
            assert!(late.r() > late.b());
            assert_eq!(residual_color(5.0, dark), residual_color(1.0, dark));
        }
        assert_eq!(
            residual_color(0.0, true),
            Color32::from_rgb(0xD8, 0xD8, 0xD8)
        );
        assert_eq!(
            residual_color(0.0, false),
            Color32::from_rgb(0x4A, 0x4A, 0x4A)
        );
    }

    #[test]
    fn every_street_group_and_section_has_a_label() {
        for g in StreetGroup::ALL {
            assert!(group_key(g).starts_with("map.group_"));
            assert_ne!(tr(group_key(g)), group_key(g), "{g:?} untranslated");
        }
        for s in StreetSection::ALL {
            assert_ne!(tr(section_key(s)), section_key(s));
        }
    }

    #[test]
    fn layer_toggles_follow_the_config() {
        let mut c = Config::default();
        c.map.base = qn_map::MapBase::Streets;
        c.map.street_groups.set(StreetGroup::Roads, false);
        let ui = MapUi::new(&c, false);
        assert!(!ui.state.terrain && ui.state.streets);
        assert!(!ui.state.street_groups.contains(StreetGroup::Roads));
        assert!(!ui.state.terrain_visible());
        c.map.base = qn_map::MapBase::Terrain;
        let ui = MapUi::new(&c, false);
        assert!(ui.state.terrain_visible());
        assert_eq!(ui.state.center, c.map.center);
    }
}
