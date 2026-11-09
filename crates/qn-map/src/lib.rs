//! GPU vector map for egui: the ExpTech basemap that TREM-Lite and DPIP use,
//! optional terrain relief and OSM street map (DPIP's sources and styles), and
//! seismic overlays for QuakeNeko.
//!
//! The renderer is a port of TREM-Lite native's map (`apps/native/src/map`,
//! `render/map_pass.rs`), driven through egui-wgpu paint callbacks:
//!
//! * **Basemap** — ExpTech MVT tiles (`global`, `city`, `town`), land and
//!   county/township borders in DPIP's dark or light palette, following the
//!   egui theme ([`palette`]).
//! * **Terrain** (optional) — terrain-RGB tiles baked into a hillshade once
//!   per tile (illumination 335°, exaggeration 0.3) ([`terrain`]).
//! * **Streets** (optional) — DPIP's Taiwan OSM layer with its 16 groups,
//!   colours and widths; the relief hides while it is on, as in DPIP
//!   ([`streets`], [`MapState::terrain_with_streets`]).
//! * **Labels** — township names at DPIP's baked points (zoom ≥ 8.5) and the
//!   street map's names, with halos, drawn with egui's painter ([`labels`]).
//! * **Overlays** — stations, epicentre and error ellipse, great-circle paths,
//!   P/S wavefronts, catalogue events ([`overlay`]).
//!
//! # Efficiency (TREM-Lite's rules)
//!
//! Event-driven: the widget asks egui for a frame only while the camera flies,
//! a wavefront grows by a pixel, or a failed tile is due for a retry; arriving
//! tiles wake egui from the worker. Tiles are cut into triangles once, on
//! rayon, and live on the GPU within LRU budgets; a frame only writes small
//! uniforms. No MSAA is needed.
//!
//! # World
//!
//! Web Mercator, zoom 2–18, north up, **no world wrap**: the centre is clamped
//! to ±180° / ±85.05° ([`camera`]).
//!
//! # Setup
//!
//! ```ignore
//! // Once, after creating the egui-wgpu renderer (same format and MSAA):
//! qn_map::gpu::install(&render_state, 1);
//! let mut view = qn_map::MapView::new("map", qn_map::MapConfig {
//!     cache_dir: Some(cache_dir.join("tiles")),
//!     ..Default::default()
//! });
//! let mut state = qn_map::MapState::default(); // persist with serde
//!
//! // Every frame:
//! let out = view.show(ui, &mut state, &overlays);
//! for e in out.events { /* StationClicked, MapClicked, ViewChanged… */ }
//! ```
//!
//! egui 0.37 ships no fonts by default; the app must install fonts with CJK
//! coverage for the Chinese names to show.

#![warn(missing_docs)]

pub mod basemap;
pub mod camera;
pub mod fetch;
pub mod gpu;
pub mod labels;
pub mod mvt;
pub mod offscreen;
pub mod overlay;
pub mod palette;
pub mod store;
pub mod streets;
pub mod terrain;
pub mod tessellate;
pub mod tiles;
mod town_labels_data;
pub mod widget;

pub use camera::{Bounds, Camera, Padding, Target};
pub use fetch::{DirLoader, FetchError, HttpLoader, TileLoader};
pub use gpu::{MapRenderer, RenderStats, install, install_into};
pub use overlay::{
    CatalogEvent, Epicenter, ErrorEllipse, GreatCircle, MapOverlays, StationMarker, Wavefront,
};
pub use palette::{MapPalette, MapTheme};
pub use streets::{StreetGroup, StreetGroups, StreetSection};
pub use tiles::{Source, TileId};
pub use widget::{MapBase, MapConfig, MapEvent, MapResponse, MapState, MapView};
