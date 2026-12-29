//! What a run reports while it goes and what it leaves behind.

use serde::Serialize;

use crate::bathymetry::DepthSource;
use crate::grid::Field;
use crate::setup::Setup;

/// The part of a run that is going on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Bathymetry is being downloaded or read; counted in bytes.
    Bathymetry,
    /// The deformation of the sea floor; counted in faults.
    Source,
    /// The solver; counted in steps of the outer grid.
    Solve,
    /// Coast and gauges.
    Results,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Progress {
    pub stage: Stage,
    pub done: u64,
    /// 0 when it is not known yet.
    pub total: u64,
    /// Seconds after the origin that are solved.
    pub simulated_s: f64,
    /// [`crate::solver::Solver::active`] of the last step; 1 in other stages.
    pub active: f64,
}

/// The surface at one moment, thinned for the screen.
#[derive(Clone, Debug)]
pub struct Frame {
    pub time_s: f64,
    /// Highest of |η| in the cells that one value stands for, with its sign;
    /// `NAN` on dry land.
    pub eta: Field,
}

/// The time series of one place.
#[derive(Clone, Debug, Serialize)]
pub struct Gauge {
    /// Id of the station; empty for a point the user added.
    pub id: String,
    pub name: String,
    /// English name when `name` is not English; empty when it is not known.
    pub name_en: String,
    pub lat: f64,
    pub lon: f64,
    /// The cell of water that was read.
    pub cell_lat: f64,
    pub cell_lon: f64,
    pub distance_km: f64,
    pub depth_m: f64,
    /// Width of the cell, km: how closely the coast is resolved here.
    pub cell_km: f64,
    /// Water level every `step_s` from the origin, m: above the still water level and
    /// relative to the ground, as an instrument on the ground reads it. Where the
    /// ground rose with the water, the level begins at 0.
    pub step_s: f64,
    pub eta: Vec<f32>,
    pub arrival_s: Option<f64>,
    pub max_m: f64,
    pub max_time_s: f64,
    pub min_m: f64,
}

/// The highest water along one stretch of coast.
#[derive(Clone, Debug, Serialize)]
pub struct CoastZone {
    /// Id in the zone table.
    pub id: String,
    pub name: String,
    pub name_en: String,
    pub country: String,
    /// The height that stands for the zone, m: mean and two standard deviations of
    /// its coastal points without extreme ones.
    pub height_m: f64,
    /// Key of the class of `height_m`, see [`crate::coast::height_class`].
    pub class: &'static str,
    /// Mean and highest of the coastal points, m; for the height of a point see
    /// [`crate::coast::shore_factor`].
    pub mean_m: f64,
    pub max_m: f64,
    pub max_lat: f64,
    pub max_lon: f64,
    /// Earliest arrival, seconds after the origin.
    pub arrival_s: Option<f64>,
    /// Coastal cells that were used.
    pub points: usize,
}

/// One place at the coast, for the map.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct CoastPoint {
    pub lat: f64,
    pub lon: f64,
    /// Height at the shore, m, see [`crate::coast::shore_factor`].
    pub height_m: f32,
    pub arrival_s: Option<f32>,
    /// Size of the cell it was read from, km.
    pub cell_km: f32,
}

/// The results on one grid.
#[derive(Clone, Debug)]
pub struct GridOutcome {
    pub source: DepthSource,
    pub depth: Field,
    /// Vertical motion of the sea floor, m.
    pub uplift: Field,
    /// Surface right after the earthquake, m.
    pub initial: Field,
    pub max_eta: Field,
    pub min_eta: Field,
    pub arrival_s: Field,
    /// Highest speed of the current, m/s, that at least one cell beside it has too.
    pub max_speed: Field,
}

/// Figures that tell whether a run can be trusted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Diagnostics {
    pub steps: u64,
    pub step_s: f64,
    /// Highest Courant number of the run.
    pub courant: f64,
    /// Volume of water that was lifted, m³, without what sank.
    pub displaced_m3: f64,
    /// Energy of the initial surface, J.
    pub energy_j: f64,
    pub cells: u64,
    pub elapsed_s: f64,
}

#[derive(Clone, Debug)]
pub struct Outcome {
    pub setup: Setup,
    pub grids: Vec<GridOutcome>,
    pub frames: Vec<Frame>,
    pub gauges: Vec<Gauge>,
    pub zones: Vec<CoastZone>,
    pub coast: Vec<CoastPoint>,
    pub diagnostics: Diagnostics,
}
