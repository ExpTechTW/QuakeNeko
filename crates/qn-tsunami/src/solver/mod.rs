//! Solvers of the shallow-water equations.

mod leapfrog;
mod split;

use crate::grid::{Field, Grid};
use crate::setup::OpenEdge;
use crate::{Error, ModelId};

/// The numbers a solver needs besides the grids. Every solver ignores what its
/// equations do not have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// Seconds of a step of the outer grid; `None` takes one that keeps `courant` on
    /// every grid, about the largest.
    pub step_s: Option<f64>,
    /// Highest Courant number c·Δt/Δx, with the definition of the scheme.
    pub courant: f64,
    /// Manning's roughness, s/m^⅓; 0 is no friction.
    pub manning: f64,
    pub coriolis: bool,
    /// Linear schemes: shallower water counts as this deep, m, or as land: [`sea`].
    pub min_depth_m: f64,
    pub edge: Edge,
    /// Height of the surface that counts as the arrival, m.
    pub arrival_m: f64,
}

/// What the outer edge of the outer grid does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Radiation,
    Sponge,
    /// A wall, for closed basins.
    Wall,
}

impl From<OpenEdge> for Edge {
    fn from(edge: OpenEdge) -> Self {
        match edge {
            OpenEdge::Radiation => Self::Radiation,
            OpenEdge::Sponge => Self::Sponge,
        }
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            step_s: None,
            courant: 0.7,
            manning: 0.025,
            coriolis: true,
            min_depth_m: 10.0,
            edge: Edge::Radiation,
            arrival_m: 0.01,
        }
    }
}

/// One grid of a run as the solvers get it.
#[derive(Clone, Debug)]
pub struct Level {
    /// Depth below the still water level after the earthquake; negative on land.
    pub depth: Field,
    /// Surface at the start; ignored on land.
    pub initial: Field,
    /// Index of the grid around it, which comes earlier in the list; `None` for
    /// the first one only.
    pub parent: Option<usize>,
    /// Seconds after the origin before which no wave of the earthquake can be in a
    /// cell. A change of the surface before that is no arrival. Empty: 0 everywhere.
    pub earliest_s: Vec<f32>,
}

impl Level {
    /// [`earliest_s`](Self::earliest_s) with a number for every cell.
    fn earliest(&self) -> Vec<f32> {
        if self.earliest_s.is_empty() {
            vec![0.0; self.depth.data.len()]
        } else {
            self.earliest_s.clone()
        }
    }
}

/// A part of the fault that moves later or slowly: `uplift` is added to the
/// surface between `start_s` and `start_s + rise_s`, at a steady rate.
#[derive(Clone, Debug)]
pub struct Motion {
    pub start_s: f64,
    pub rise_s: f64,
    /// One field for each grid, m.
    pub uplift: Vec<Field>,
}

/// Thinner water than this has no speed that says something about the wave, m.
const MEASURED_M: f64 = 0.1;

/// What a run keeps of one grid, over all steps so far. Same layout as
/// [`crate::Field`].
#[derive(Clone, Debug, Default)]
pub struct Extremes {
    /// Highest surface above the still water level, m. On land that got wet: the
    /// height of the water surface. `NEG_INFINITY` on land that stayed dry. Sea floor
    /// that the earthquake raised out of the water is land, see [`Level::depth`].
    pub max_eta: Vec<f32>,
    /// Lowest surface, m. Where the sea bed fell dry: its elevation.
    /// `INFINITY` on land that stayed dry.
    pub min_eta: Vec<f32>,
    /// When the surface differed by the threshold from what the earthquake itself
    /// left there, for the first time since a wave can be there
    /// ([`Level::earliest_s`]), seconds after the origin; `NAN` where it has not.
    pub arrival_s: Vec<f32>,
    /// Highest speed of the current, m/s. Water of less than 10 cm does not count.
    pub max_speed: Vec<f32>,
}

/// A running simulation.
pub trait Solver: Send {
    /// Seconds of one step of the outer grid.
    fn step_s(&self) -> f64;
    /// Seconds since the origin.
    fn time_s(&self) -> f64;
    /// Goes on by `steps` steps of the outer grid.
    fn advance(&mut self, steps: usize);
    /// The grids in the order they were given.
    fn grid(&self, level: usize) -> &Grid;
    fn levels(&self) -> usize;
    /// Elevation of the surface on a grid; `NAN` on dry land.
    fn surface(&self, level: usize) -> Field;
    /// Elevation of the surface in one cell; `NAN` when it is dry.
    fn eta(&self, level: usize, i: usize, j: usize) -> f32;
    fn extremes(&self, level: usize) -> &Extremes;
    /// Highest Courant number so far.
    fn courant(&self) -> f64;
    /// Volume of water above the still water level, m³, over the outer grid.
    fn volume_m3(&self) -> f64;
    /// Share of the cells of all grids that the last step worked on, 0 to 1.
    fn active(&self) -> f64 {
        1.0
    }
}

/// Land that is higher than this many metres is never flooded, for models with such a
/// limit.
pub(crate) fn land_limit_m(model: ModelId) -> Option<f64> {
    (model == ModelId::Comcot).then_some(leapfrog::COMCOT_LAND_M)
}

/// Width of [`Edge::Sponge`], cells of the outer grid.
pub(crate) fn sponge_cells(model: ModelId) -> usize {
    match model {
        ModelId::Most | ModelId::GeoClaw | ModelId::HySea => split::SPONGE_CELLS,
        _ => leapfrog::SPONGE_CELLS,
    }
}

/// The sea as `model` sees it: `depth`, but 0 where the model takes water for land
/// ([`ModelId::EasyWave`] does so where it is shallower than `min_depth_m`). Nothing
/// moves there and nothing is recorded, unless a finer grid covers it. `depth` is
/// that after the earthquake, as in [`Level::depth`], for any of the grids.
pub fn sea(model: ModelId, depth: &Field, options: &Options) -> Field {
    leapfrog::sea(model, depth, options).unwrap_or_else(|| depth.clone())
}

/// Starts `model` on `levels`. `motions` is empty when the whole surface is in
/// `Level::initial`.
pub fn start(
    model: ModelId,
    levels: Vec<Level>,
    motions: Vec<Motion>,
    options: &Options,
) -> Result<Box<dyn Solver>, Error> {
    leapfrog::start(model, &levels, &motions, options)
        .unwrap_or_else(|| split::start(model, levels, motions, options))
}
