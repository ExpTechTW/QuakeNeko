//! HYPO71-style Geiger hypocentre location.
//!
//! A port of the method gdms-eq locates with: HypoGo's multi-start robust
//! Geiger locator (`../HypoGo/method/geiger`, driven through
//! `../HypoGo/locate`) with gdms-eq's settings
//! (`../gdms-eq/internal/locate`). [`LocateConfig::default`] is that
//! configuration.
//!
//! The method (Lee & Lahr's HYPO71, plus HypoGo's departures for robustness):
//!
//! - **Geiger's method**: iterative linearised weighted least squares for
//!   (east, north, depth, origin time), a little Levenberg damping on the
//!   spatial terms, steps capped at [`step_km`](LocateConfig::step_km)
//!   horizontally and [`step_z`](LocateConfig::step_z) in depth and halved
//!   (up to five times) while the misfit grows; an "airquake" step is folded
//!   back to half the depth, and the depth is capped at
//!   [`max_depth`](LocateConfig::max_depth). Converged when a step is not
//!   accepted, moves less than 5 m, or the misfit changes by less than 1e-9 s².
//! - **Weights**: a-priori weight (the HYPO71 weight factor, × `s_weight` for
//!   S) × HYPO71 distance weight (full to XNEAR, zero at XFAR, both pushed out
//!   so the `near_stations` nearest arrivals keep full weight) × a residual
//!   weight from the third iteration on (Cauchy `1/(1+u²)` or Huber
//!   `min(1, 1/u)`, `u = |r| / k`, `k = max(huber, 1.5 × weighted RMS)`).
//! - **Outliers**: a median/MAD residual gate (`gate_k` robust sigmas, never
//!   less than `gate_min_p` / `gate_min_s` s, never below four arrivals),
//!   then relocation, for up to `gate_rounds` rounds.
//! - **Trial starts**: the caller's start and a point beside the earliest
//!   P's station, each at the start depth and at the trial depths; the start
//!   with the lowest truncated misfit over all arrivals wins.
//! - **Summary**: weighted RMS, ERH/ERZ from the covariance (weights
//!   normalised to mean one, variance floored at `min_reading_err²`), GAP,
//!   DMIN and HYPO71's quality classes ([`quality_fit`],
//!   [`quality_geometry`], [`quality_overall`]).
//!
//! Travel times come from any [`TravelTimeModel`](qn_core::traveltime::TravelTimeModel):
//! HypoGo's 1-D model (whose partials it forms as `−dT/dΔ·(sin az, cos az)`)
//! and its 3-D "field" (partials by ±0.5 km central differences, falling back
//! to the 1-D model near the field's edge) both arrive here through the one
//! trait, which supplies the derivatives itself; nothing assumes a 1-D model.
//! Geometry is on HypoGo's sphere (`geo.Sphere`, as gdms-eq runs it), which is
//! `qn_core::geo`'s sphere.

#![warn(missing_docs)]

mod config;
mod geiger;
mod observation;
mod quality;

pub use config::{LocateConfig, Loss};
pub use geiger::{Location, Mat4, distance_weight, locate, locate_detailed};
pub use observation::{
    Observation, TheoreticalArrival, observations_from_picks, theoretical_arrivals,
};
pub use quality::{quality_fit, quality_geometry, quality_overall};

/// [`Origin::method`](qn_core::Origin::method) of every location made here.
pub const METHOD: &str = "HYPO71/Geiger";

/// Why a location failed.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum LocateError {
    /// Fewer usable observations (positive weight, finite time) than the
    /// method needs.
    #[error("insufficient data: {usable} usable phases, need {needed}")]
    InsufficientData {
        /// Usable observations found.
        usable: usize,
        /// Observations needed.
        needed: usize,
    },
    /// Malformed input: station coordinates, a weight, the start hypocentre
    /// or the fixed depth.
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// No trial start reached a solution with at least four used phases at
    /// three stations (e.g. all arrivals at one or two stations, or the
    /// model has no travel times).
    #[error("no trial start gave a solution")]
    NoSolution,
}
