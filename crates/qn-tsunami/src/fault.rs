//! A rectangular fault with uniform slip.

use serde::{Deserialize, Serialize};

/// Which point of the rectangle the coordinates and the depth of a [`Fault`]
/// describe.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaultReference {
    /// The middle of the rectangle: COMCOT, GCMT centroid.
    #[default]
    Centre,
    /// The middle of the upper edge: GeoClaw "top center".
    TopCentre,
    /// The upper corner at the start of the strike direction: Okada's origin at
    /// the surface side, used by TUNAMI and Japanese fault tables.
    TopCorner,
}

/// One rectangular fault, or one patch of a larger one, with uniform slip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fault {
    pub lon: f64,
    pub lat: f64,
    /// Depth of the reference point in km.
    pub depth_km: f64,
    pub reference: FaultReference,
    /// Degrees clockwise from north; the fault dips to the right of it.
    pub strike: f64,
    /// Degrees from horizontal, 0–90.
    pub dip: f64,
    /// Degrees; 90 is a pure thrust (Aki & Richards).
    pub rake: f64,
    pub length_km: f64,
    pub width_km: f64,
    pub slip_m: f64,
    /// When the patch begins to slip, seconds after the origin.
    #[serde(default)]
    pub start_s: f64,
    /// How long it takes to slip, seconds; 0 is at once.
    #[serde(default)]
    pub rise_s: f64,
}
