//! [`MapView`]: the egui widget. It keeps the tile caches and interaction state;
//! everything the app should persist is in [`MapState`]; everything the user
//! does comes back as [`MapEvent`]s.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use egui::{Color32, CursorIcon, FontId, Pos2, Rect, Sense, vec2};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::camera::{Bounds, Camera, MAX_ZOOM, MIN_ZOOM, Padding, Target, lat_of, lon_of};
use crate::fetch::{HttpLoader, TileLoader};
use crate::gpu::{BaseCallback, FrameShared, OverlayCallback, RenderStats};
use crate::labels::{self, Grid, LabelFrame, StreetScratch};
use crate::overlay::{self, MapOverlays, OverlayMesh, WaveKey};
use crate::palette::{MapPalette, MapTheme};
use crate::store::{StoreStats, TileStore, Wanted};
use crate::streets::StreetGroups;

/// Where the map starts (DPIP's Taiwan framing).
pub const DEFAULT_CENTER: [f64; 2] = [23.6, 121.0];
/// The starting zoom.
pub const DEFAULT_ZOOM: f64 = 7.0;
/// A double-click zoom's length, seconds.
const DOUBLE_CLICK_ZOOM_S: f64 = 0.3;

/// A camera move asked for by the app, carried out on the next frame (when the
/// widget knows its size).
#[derive(Clone, Copy, Debug, PartialEq)]
enum CameraCommand {
    Fly(Target, f64),
    Fit(Bounds, Padding, f64, f64),
}

/// What the app persists: camera, theme, layers. Serialises with serde; missing
/// fields take their defaults, so old files keep loading.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MapState {
    /// Camera centre `[lat, lon]`, degrees.
    pub center: [f64; 2],
    /// Camera zoom (world = 512·2^zoom logical px).
    pub zoom: f64,
    /// Palette: follow egui, or force dark/light.
    pub theme: MapTheme,
    /// Terrain relief (hillshade).
    pub terrain: bool,
    /// The OSM street map (Taiwan).
    pub streets: bool,
    /// Which street-map groups show.
    pub street_groups: StreetGroups,
    /// Township names.
    pub town_labels: bool,
    /// Keep the relief under the street map. Off by default: as DPIP does, the
    /// relief is hidden while the street map is on (the streets own the ground).
    pub terrain_with_streets: bool,
    /// Camera animation in progress (not persisted).
    #[serde(skip)]
    pub motion: Motion,
}

/// The one base map. Streets and terrain are alternatives: streets own the ground,
/// so the relief is not drawn under them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MapBase {
    /// ExpTech basemap, no relief and no street overlay.
    #[default]
    Standard,
    /// Shaded terrain relief on the basemap.
    Terrain,
    /// OSM streets. The relief stays off.
    Streets,
}

impl MapBase {
    /// Copies this choice onto the widget's layer flags. Street groups and township
    /// labels are left as they are.
    pub fn apply(self, state: &mut MapState) {
        match self {
            MapBase::Standard => {
                state.terrain = false;
                state.streets = false;
            }
            MapBase::Terrain => {
                state.terrain = true;
                state.streets = false;
            }
            MapBase::Streets => {
                state.terrain = false;
                state.streets = true;
                state.terrain_with_streets = false;
            }
        }
    }
}

/// A camera move in progress or asked for; opaque, not persisted.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    flight: Option<crate::camera::Flight>,
    pending: Option<CameraCommand>,
}

impl Default for MapState {
    fn default() -> Self {
        Self {
            center: DEFAULT_CENTER,
            zoom: DEFAULT_ZOOM,
            theme: MapTheme::Auto,
            terrain: false,
            streets: false,
            street_groups: StreetGroups::default(),
            town_labels: true,
            terrain_with_streets: false,
            motion: Motion::default(),
        }
    }
}

impl MapState {
    /// Whether the relief is drawn (terrain on, and streets off unless
    /// [`Self::terrain_with_streets`]).
    pub fn terrain_visible(&self) -> bool {
        self.terrain && (!self.streets || self.terrain_with_streets)
    }

    /// Flies to `(lat, lon)` at `zoom` over `duration` seconds (0 jumps).
    pub fn fly_to(&mut self, lat: f64, lon: f64, zoom: f64, duration: f64) {
        self.motion.pending = Some(CameraCommand::Fly(Target { lon, lat, zoom }, duration));
    }

    /// Jumps to `(lat, lon)` at `zoom` now.
    pub fn jump_to(&mut self, lat: f64, lon: f64, zoom: f64) {
        self.motion = Motion::default();
        self.center = [lat, lon];
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    }

    /// Fits `bounds` with `padding` px on each side, no deeper than `max_zoom`,
    /// animated over `duration` seconds (0 jumps). MapLibre's `fitBounds`.
    pub fn fit_bounds(&mut self, bounds: Bounds, padding: f64, max_zoom: f64, duration: f64) {
        self.motion.pending = Some(CameraCommand::Fit(
            bounds,
            Padding::all(padding),
            max_zoom,
            duration,
        ));
    }

    /// Whether a flight is running (the widget repaints until it lands).
    pub fn is_animating(&self) -> bool {
        self.motion.flight.is_some() || self.motion.pending.is_some()
    }
}

/// What the user did on the map this frame.
#[derive(Clone, Debug, PartialEq)]
pub enum MapEvent {
    /// A station was clicked.
    StationClicked {
        /// Index into [`MapOverlays::stations`].
        index: usize,
        /// Its id.
        id: String,
    },
    /// The pointer is over a station (every frame it stays there).
    StationHovered {
        /// Index into [`MapOverlays::stations`].
        index: usize,
        /// Its id.
        id: String,
    },
    /// The map (not a station) was clicked here.
    MapClicked {
        /// Latitude.
        lat: f64,
        /// Longitude.
        lon: f64,
    },
    /// The camera moved (pan, zoom, flight).
    ViewChanged {
        /// Centre latitude.
        lat: f64,
        /// Centre longitude.
        lon: f64,
        /// Zoom.
        zoom: f64,
    },
}

/// The result of [`MapView::show`].
pub struct MapResponse {
    /// The egui response of the map's rect.
    pub response: egui::Response,
    /// What happened.
    pub events: Vec<MapEvent>,
    /// The station under the pointer.
    pub hovered_station: Option<usize>,
    /// `(lat, lon)` under the pointer.
    pub pointer: Option<(f64, f64)>,
}

/// How a [`MapView`] gets its tiles.
#[derive(Clone)]
pub struct MapConfig {
    /// On-disk tile cache directory (none: memory only).
    pub cache_dir: Option<PathBuf>,
    /// A custom tile source (fixtures, offline packs); overrides HTTP.
    pub loader: Option<Arc<dyn TileLoader>>,
    /// I/O worker threads (bounded concurrency).
    pub workers: usize,
    /// Decoded geometry kept on the CPU before upload, bytes.
    pub cpu_budget: u64,
    /// Raw tile bytes kept in memory, bytes.
    pub raw_budget: u64,
}

impl Default for MapConfig {
    fn default() -> Self {
        Self {
            cache_dir: None,
            loader: None,
            workers: 6,
            cpu_budget: 128 * 1024 * 1024,
            raw_budget: 32 * 1024 * 1024,
        }
    }
}

impl std::fmt::Debug for MapConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapConfig")
            .field("cache_dir", &self.cache_dir)
            .field("custom_loader", &self.loader.is_some())
            .field("workers", &self.workers)
            .finish()
    }
}

/// The map widget: tiles, labels, overlays and interaction.
pub struct MapView {
    id: u64,
    store: TileStore,
    shared: Arc<Mutex<FrameShared>>,
    seen: MapOverlays,
    overlay_version: u64,
    wave_key: Option<WaveKey>,
    grid: Grid,
    street_scratch: StreetScratch,
    last_camera: Option<Camera>,
    last_wanted: Wanted,
    /// Show the data attribution in the corner.
    pub attribution: bool,
}

impl MapView {
    /// A map view with its own tile caches. `id_salt` distinguishes views.
    pub fn new(id_salt: impl std::hash::Hash, config: MapConfig) -> Self {
        let loader: Arc<dyn TileLoader> = match config.loader {
            Some(l) => l,
            None => Arc::new(HttpLoader::new(config.cache_dir)),
        };
        let store = TileStore::new(loader, config.workers, config.cpu_budget, config.raw_budget);
        let feedback = Arc::clone(&store.feedback);
        Self {
            id: {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                ("qn_map", id_salt).hash(&mut h);
                h.finish()
            },
            store,
            shared: Arc::new(Mutex::new(FrameShared::new(feedback))),
            seen: MapOverlays::default(),
            overlay_version: 0,
            wave_key: None,
            grid: Grid::default(),
            street_scratch: StreetScratch::default(),
            last_camera: None,
            last_wanted: Wanted {
                terrain: false,
                streets: false,
            },
            attribution: true,
        }
    }

    /// Whether tiles for the last drawn view are still loading.
    pub fn is_loading(&mut self) -> bool {
        match &self.last_camera {
            Some(cam) => !self.store.settled(cam, self.last_wanted),
            None => true,
        }
    }

    /// GPU counters as of the last rendered frame.
    pub fn render_stats(&self) -> RenderStats {
        self.shared.lock().stats
    }

    /// Tile cache counters.
    pub fn store_stats(&self) -> StoreStats {
        self.store.stats()
    }

    /// Shows the map filling the available space.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        state: &mut MapState,
        overlays: &MapOverlays,
    ) -> MapResponse {
        let size = ui.available_size().max(vec2(64.0, 64.0));
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        self.show_in(ui, rect, response, state, overlays)
    }

    fn show_in(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        mut response: egui::Response,
        state: &mut MapState,
        overlays: &MapOverlays,
    ) -> MapResponse {
        let ctx = ui.ctx().clone();
        self.store.set_context(&ctx);
        let now = ui.input(|i| i.time);
        let mut events = Vec::new();

        let mut cam = Camera::new(
            state.center[1],
            state.center[0],
            state.zoom,
            f64::from(rect.width()),
            f64::from(rect.height()),
        );
        cam.set_flight(state.motion.flight);
        let before = (cam.x, cam.y, cam.zoom);
        match state.motion.pending.take() {
            Some(CameraCommand::Fly(t, d)) => cam.fly(t, d, now),
            Some(CameraCommand::Fit(b, p, max_zoom, d)) => {
                if let Some(t) = cam.for_bounds(b, p, max_zoom) {
                    cam.fly(t, d, now);
                }
            }
            None => {}
        }
        cam.tick(now);

        // ---- Input ----------------------------------------------------------
        let local = |p: Pos2| (f64::from(p.x - rect.min.x), f64::from(p.y - rect.min.y));
        if response.dragged_by(egui::PointerButton::Primary) {
            let d = response.drag_delta();
            if d != egui::Vec2::ZERO {
                cam.pan_by(f64::from(d.x), f64::from(d.y));
            }
        }
        let hover_pos = response.hover_pos();
        if let Some(p) = hover_pos {
            let (px, py) = local(p);
            let (wheel, zoom_factor) = ui.input(|i| {
                let mut z = 0.0;
                for e in &i.events {
                    if let egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } = e
                    {
                        if modifiers.ctrl || modifiers.command {
                            continue; // egui turns these into zoom_delta
                        }
                        z += wheel_zoom(*unit, delta.y);
                    }
                }
                (z, i.zoom_delta())
            });
            if wheel != 0.0 {
                cam.zoom_at(wheel, px, py);
            }
            if (zoom_factor - 1.0).abs() > 1e-4 && zoom_factor > 0.0 {
                cam.zoom_at(f64::from(zoom_factor).log2(), px, py);
            }
            ui.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
        }
        if response.double_clicked()
            && let Some(p) = hover_pos
        {
            let (px, py) = local(p);
            let t = cam.zoom_target(1.0, px, py);
            cam.fly(t, DOUBLE_CLICK_ZOOM_S, now);
        }

        // Hover and click hit-testing against the stations.
        let project = |lat: f64, lon: f64| cam.lonlat_to_screen(lon, lat);
        let hovered = hover_pos
            .and_then(|p| overlay::hit_station(&overlays.stations, local(p), 3.0, project));
        if let Some(i) = hovered {
            let st = &overlays.stations[i];
            events.push(MapEvent::StationHovered {
                index: i,
                id: st.id.clone(),
            });
            if !response.dragged() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            let text = st.tooltip.clone().unwrap_or_else(|| st.id.clone());
            response = response.on_hover_text_at_pointer(text);
        } else if response.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        if response.clicked() && !response.double_clicked() {
            match (hovered, response.interact_pointer_pos()) {
                (Some(i), _) => events.push(MapEvent::StationClicked {
                    index: i,
                    id: overlays.stations[i].id.clone(),
                }),
                (None, Some(p)) => {
                    let (px, py) = local(p);
                    let (lon, lat) = cam.screen_to_lonlat(px, py);
                    events.push(MapEvent::MapClicked { lat, lon });
                }
                (None, None) => {}
            }
        }
        let pointer = hover_pos.map(|p| {
            let (px, py) = local(p);
            let (lon, lat) = cam.screen_to_lonlat(px, py);
            (lat, lon)
        });

        // ---- Camera back into the state ---------------------------------------
        state.center = [lat_of(cam.y), lon_of(cam.x)];
        state.zoom = cam.zoom;
        state.motion.flight = cam.flight();
        if (cam.x, cam.y, cam.zoom) != before {
            events.push(MapEvent::ViewChanged {
                lat: state.center[0],
                lon: state.center[1],
                zoom: state.zoom,
            });
        }
        if state.motion.flight.is_some() {
            ctx.request_repaint();
        }

        // ---- Tiles --------------------------------------------------------------
        let dark = state.theme.is_dark(ui.visuals().dark_mode);
        let palette = MapPalette::of(dark);
        let wanted = Wanted {
            terrain: state.terrain_visible(),
            streets: state.streets,
        };
        self.store.poll(now);
        let frame_nr = ctx.cumulative_frame_nr();
        {
            let mut f = self.shared.lock();
            self.store.update(&cam, wanted, now, &mut f.tiles);
            f.frame = frame_nr;
            f.camera = cam.clone();
            f.dpr = ctx.pixels_per_point();
            f.dark = dark;
            f.palette = palette;
            f.terrain = wanted.terrain;
            f.streets = wanted.streets;
            f.groups = state.street_groups;
        }
        if let Some(due) = self.store.next_retry() {
            ctx.request_repaint_after(Duration::from_secs_f64((due - now).max(0.05)));
        }
        self.last_camera = Some(cam.clone());
        self.last_wanted = wanted;

        // ---- Overlays -----------------------------------------------------------
        self.update_overlays(overlays, cam.zoom, &ctx);

        // ---- Paint ------------------------------------------------------------
        let painter = ui.painter_at(rect);
        painter.add(egui_wgpu::Callback::new_paint_callback(
            rect,
            BaseCallback {
                view: self.id,
                rect,
                shared: Arc::clone(&self.shared),
            },
        ));
        self.grid.reset(rect);
        let lf = LabelFrame {
            painter: &painter,
            rect,
            camera: &cam,
            dark,
        };
        if state.town_labels {
            labels::draw_towns(&lf, &palette, &mut self.grid);
        }
        if state.streets {
            let f = self.shared.lock();
            labels::draw_streets(
                &lf,
                &f.tiles.streets,
                state.street_groups,
                &mut self.grid,
                &mut self.street_scratch,
            );
        }
        painter.add(egui_wgpu::Callback::new_paint_callback(
            rect,
            OverlayCallback {
                view: self.id,
                shared: Arc::clone(&self.shared),
            },
        ));
        if let Some(e) = &overlays.epicenter
            && let Some(label) = &e.label
        {
            let (x, y) = cam.lonlat_to_screen(e.lon, e.lat);
            let at = rect.min + vec2(x as f32 + e.size + 3.0, y as f32 - e.size);
            let galley =
                painter.layout_no_wrap(label.clone(), FontId::proportional(13.0), palette.label);
            let shadow = painter.layout_no_wrap(
                label.clone(),
                FontId::proportional(13.0),
                palette.label_halo,
            );
            for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                painter.galley(at + vec2(dx, dy), Arc::clone(&shadow), palette.label_halo);
            }
            painter.galley(at, galley, palette.label);
        }
        if self.attribution {
            let text = if state.streets {
                "© ExpTech · © OpenStreetMap contributors"
            } else {
                "© ExpTech"
            };
            painter.text(
                rect.right_bottom() + vec2(-4.0, -3.0),
                egui::Align2::RIGHT_BOTTOM,
                text,
                FontId::proportional(10.0),
                palette.label.gamma_multiply(0.55),
            );
        }
        let _ = Color32::TRANSPARENT;

        MapResponse {
            response,
            events,
            hovered_station: hovered,
            pointer,
        }
    }

    /// Rebuilds the overlay mesh when the overlays (or a wavefront, by a pixel) changed.
    fn update_overlays(&mut self, o: &MapOverlays, zoom: f64, ctx: &egui::Context) {
        let content_changed = o.stations != self.seen.stations
            || o.epicenter != self.seen.epicenter
            || o.paths != self.seen.paths
            || o.wavefront != self.seen.wavefront
            || o.catalog != self.seen.catalog;
        if content_changed {
            self.seen = MapOverlays {
                now: None,
                ..o.clone()
            };
        }
        let key = match (&o.wavefront, o.now) {
            (Some(w), Some(now)) => {
                let key =
                    overlay::wave_key(w, now, zoom, self.wave_key.filter(|_| !content_changed));
                if key.is_some() {
                    // Next pixel of the P front.
                    let step = overlay::ring_step_km(w.lat, zoom) / w.vp.max(0.1);
                    ctx.request_repaint_after(Duration::from_secs_f64(step.clamp(0.016, 1.0)));
                }
                key
            }
            _ => None,
        };
        if content_changed || key != self.wave_key {
            self.wave_key = key;
            let mesh: OverlayMesh = overlay::build(&self.seen, key);
            self.overlay_version += 1;
            let mut f = self.shared.lock();
            f.overlay = Arc::new(mesh);
            f.overlay_version = self.overlay_version;
        }
    }
}

/// Zoom change for one wheel event (MapLibre's scroll zoom as TREM-Lite ports it):
/// a smooth scale from the wheel delta, trackpads at 1/100, wheels at 1/450.
pub fn wheel_zoom(unit: egui::MouseWheelUnit, dy: f32) -> f64 {
    const TRACKPAD_RATE: f64 = 1.0 / 100.0;
    const WHEEL_RATE: f64 = 1.0 / 450.0;
    // TREM-Lite's convention: positive is scrolling down (zoom out).
    let (delta, rate) = match unit {
        egui::MouseWheelUnit::Point => (-f64::from(dy), TRACKPAD_RATE),
        egui::MouseWheelUnit::Line => (-f64::from(dy) * 100.0, WHEEL_RATE),
        egui::MouseWheelUnit::Page => (-f64::from(dy) * 400.0, WHEEL_RATE),
    };
    if delta == 0.0 || !delta.is_finite() {
        return 0.0;
    }
    let mut scale = 2.0 / (1.0 + (-(delta * rate).abs()).exp());
    if delta > 0.0 {
        scale = 1.0 / scale;
    }
    scale.log2()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_round_trips_and_tolerates_old_files() {
        let mut s = MapState {
            streets: true,
            ..MapState::default()
        };
        s.street_groups.set(crate::streets::StreetGroup::Poi, false);
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"streets\":true"), "{json}");
        assert!(json.contains("\"roadNames\""), "{json}");
        let back: MapState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
        // An old file with fewer fields (and an unknown group name) still loads.
        let old: MapState = serde_json::from_str(
            r#"{"center":[25.0,121.5],"zoom":9.0,"street_groups":["roads","gone"],"walkers":1}"#,
        )
        .unwrap();
        assert_eq!(old.center, [25.0, 121.5]);
        assert!(!old.terrain && old.town_labels);
        assert_eq!(old.street_groups.count(), 1);
        let theme: MapState = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert_eq!(theme.theme, MapTheme::Light);
    }

    #[test]
    fn map_base_is_one_choice() {
        let mut s = MapState::default();
        MapBase::Terrain.apply(&mut s);
        assert!(s.terrain && !s.streets && s.terrain_visible());
        MapBase::Streets.apply(&mut s);
        assert!(!s.terrain && s.streets && !s.terrain_visible());
        assert!(!s.terrain_with_streets);
        MapBase::Standard.apply(&mut s);
        assert!(!s.terrain && !s.streets && !s.terrain_visible());
    }

    #[test]
    fn relief_hides_under_the_street_map_by_default() {
        let mut s = MapState {
            terrain: true,
            ..MapState::default()
        };
        assert!(s.terrain_visible());
        s.streets = true;
        assert!(!s.terrain_visible());
        s.terrain_with_streets = true;
        assert!(s.terrain_visible());
    }

    #[test]
    fn camera_commands_wait_for_the_next_frame() {
        let mut s = MapState::default();
        assert!(!s.is_animating());
        s.fly_to(25.0, 121.5, 10.0, 0.5);
        assert!(s.is_animating());
        s.jump_to(22.0, 120.0, 99.0);
        assert!(!s.is_animating());
        assert_eq!(s.zoom, MAX_ZOOM);
        s.fit_bounds(Bounds::TAIWAN, 20.0, 9.0, 0.0);
        assert!(s.is_animating());
    }

    #[test]
    fn wheel_zoom_is_signed_and_bounded() {
        let up = wheel_zoom(egui::MouseWheelUnit::Line, 1.0);
        let down = wheel_zoom(egui::MouseWheelUnit::Line, -1.0);
        assert!(up > 0.0 && down < 0.0);
        assert!((up + down).abs() < 1e-12);
        assert!(up < 1.0);
        assert_eq!(wheel_zoom(egui::MouseWheelUnit::Point, 0.0), 0.0);
        assert!(wheel_zoom(egui::MouseWheelUnit::Point, 500.0) <= 1.0);
    }
}
