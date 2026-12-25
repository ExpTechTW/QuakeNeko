//! 1-D layered and 3-D gridded velocity models and travel times, ported from
//! gdms-eq (`internal/velmodel`, `internal/tt3d`, `internal/pipeline/terms.go`).
//!
//! Every model implements [`qn_core::traveltime::TravelTimeModel`] (re-exported
//! here), which is all the locator sees:
//!
//! - [`LayeredModel`] — flat layers, HYPO71-style direct and head waves with
//!   analytic derivatives; reads `.vel` files and Swarm's
//!   `DefaultVelocityModel.txt`. Matches gdms-eq's `Travel` to ~5e-12 s
//!   (`tests/parity_1d.rs`).
//! - [`Model3D`] — per-station fast-marching tables through TW-PS-H14
//!   ([`tt3d`]), with derivatives by central differences and a 1-D fallback.
//! - [`WithStationTerms`] — adds static and source-specific station terms
//!   ([`StationTerms`]) to any model.
//! - [`GlobalTravelTimes`] — first-arrival P and S tables on a
//!   distance–depth grid, with partials from their interpolation: IASP91
//!   and AK135 to 100° (the monitor's teleseismic check in IASP91, the
//!   review desk's global location in AK135), and the regional tables to
//!   2000 km (JMA's, read in JMA's format, and those computed from the NEIC
//!   models).
//! - [`DepthPhaseTable`] — teleseismic depth phases: P, pP and sP times on
//!   a distance–depth grid (AK135, 15–100°, sources 0–700 km), whose delays
//!   pP − P and sP − P measure a focal depth ([`depth_phases`]).
//! - [`VelocityProfile`] — a 1-D velocity–depth profile (JMA's structures,
//!   NEIC's `.mod` files): what a regional table was computed from, and,
//!   averaged into layers, the table's 1-D model.
//! - [`catalog`] — the travel-time catalogue: one manifest
//!   (`assets/traveltime/catalog.toml`) describing every bundled model, and
//!   the loading path it drives; [`BundledModel`] is a handle to one of its
//!   models, read from a directory the caller gives. Data files are gzip
//!   ([`gz`]).
//!
//! Units: km, s, km/s; depth positive down below sea level, receiver
//! elevation in km above sea level. Per-station data are looked up by
//! [`Receiver::id`] (`NET.STA`) and, failing that, by the bare station code
//! gdms-eq uses ([`station_key_candidates`]).
//!
//! Deviations from gdms-eq, all hardening: malformed files and parameters
//! are errors instead of panics (axes and grids are validated, NaN
//! velocities are rejected), table files may carry an extra `MarchH` field
//! for a non-default spacing (Go ignores it), and the 1-D arrival adds a
//! take-off angle.

pub mod catalog;
pub mod depth_phases;
pub mod error;
pub mod global;
mod gomath;
pub mod gz;
pub mod layered;
pub mod model3d;
pub mod profile;
pub mod registry;
pub mod terms;
mod text;
pub mod tt3d;

use qn_core::geo;

pub use catalog::{Catalog, Format, Kind, ModelEntry, Role, Scope};
pub use depth_phases::{DepthPhase, DepthPhaseTable, DepthPhaseTimes};
pub use error::VelocityError;
pub use global::{GlobalTravelTimes, IASP91_SURFACE_VP, IASP91_SURFACE_VS, Interpolated};
pub use layered::{Arrival, Layer, LayeredModel, LayeredTable, SWARM_DEFAULT_VPVS};
pub use model3d::Model3D;
pub use profile::{ProfileFormat, VelocityProfile};
pub use qn_core::traveltime::{Homogeneous, Receiver, Source, TravelTime, TravelTimeModel};
pub use registry::{BundledModel, table_cache};
pub use terms::{StationTerms, WithStationTerms};
pub use tt3d::{BuildParams, Domain, Station3D, StationTables, TableCache, TableSet, VelocityGrid};

/// The epicentral distance (km) from `src` to `rcv` and the sine and cosine
/// of the azimuth; `None` when a coordinate, the depth or the elevation is
/// not finite.
fn epicentral(src: &Source, rcv: &Receiver) -> Option<(f64, f64, f64)> {
    let inputs = [
        src.lat,
        src.lon,
        src.depth_km,
        rcv.lat,
        rcv.lon,
        rcv.elev_km,
    ];
    (inputs.iter().all(|v| v.is_finite()))
        .then(|| geo::distance_and_azimuth_unit(src.lat, src.lon, rcv.lat, rcv.lon))
}

/// ∂t/∂x and ∂t/∂y (east, north; s/km) of a time that grows by `p` s/km with
/// the distance to a receiver at `(dist, sin az, cos az)`: −p·(sin az, cos az),
/// as HypoGo's Geiger uses them.
fn horizontal_partials(p: f64, (dist, saz, caz): (f64, f64, f64)) -> (f64, f64) {
    if dist > 0.0 {
        (-p * saz, -p * caz)
    } else {
        (0.0, 0.0)
    }
}

/// The keys a receiver id is looked up under in per-station data (3-D
/// tables, station terms): the full id first, then — gdms-eq keys stations
/// by bare code — the station part of a `NET.STA[.LOC.CHA]` id.
pub fn station_key_candidates(id: &str) -> impl Iterator<Item = &str> {
    let bare = if id.contains('.') {
        id.split('.').nth(1).filter(|s| !s.is_empty())
    } else {
        None
    };
    std::iter::once(id).chain(bare)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_candidates() {
        fn k(id: &str) -> Vec<&str> {
            station_key_candidates(id).collect()
        }
        assert_eq!(k("ALS"), vec!["ALS"]);
        assert_eq!(k("TW.ALS"), vec!["TW.ALS", "ALS"]);
        assert_eq!(k("TW.ALS.10.HHZ"), vec!["TW.ALS.10.HHZ", "ALS"]);
        assert_eq!(k("TW."), vec!["TW."]);
        assert_eq!(k(""), vec![""]);
    }
}
