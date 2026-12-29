//! What the interface is told about simulations.

use std::sync::Arc;

use qn_tsunami::bathymetry::DepthSource;
use qn_tsunami::model::{MODELS, Model};
use qn_tsunami::outcome::{CoastPoint, CoastZone, Diagnostics, Gauge};
use qn_tsunami::scaling::{SCALINGS, ScalingInfo};
use qn_tsunami::{Error, Field, ModelId, Outcome, Setup, Stage};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};

use crate::memory::list_bytes;

/// Which event fills in the form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum TsunamiPrefill {
    /// The open event of the engine that is asked.
    Open,
    /// An automatic event of the live monitor.
    Auto { id: String },
}

/// Why a request cannot be run, or a run ended early.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TsunamiErrorView {
    /// Stable name: the locales translate it.
    pub key: &'static str,
    /// The value it is about, by its name in the request.
    pub what: Option<&'static str>,
    /// In English, for the log and a line of detail.
    pub message: String,
}

impl TsunamiErrorView {
    pub(super) fn new(key: &'static str, message: impl Into<String>) -> Self {
        Self {
            key,
            what: None,
            message: message.into(),
        }
    }
}

impl From<Error> for TsunamiErrorView {
    fn from(err: Error) -> Self {
        let (key, what) = match &err {
            Error::Input(what, text) if text == "missing" => ("missing", Some(*what)),
            Error::Input(what, _) => ("input", Some(*what)),
            Error::Coverage => ("coverage", None),
            Error::Bathymetry(_) => ("bathymetry", None),
            Error::Unstable { .. } => ("unstable", None),
            Error::Cancelled => ("cancelled", None),
            Error::Io(_) => ("io", None),
        };
        Self {
            key,
            what,
            message: err.to_string(),
        }
    }
}

/// The models and the relations for the size of a fault.
#[derive(Clone, Debug, Serialize)]
pub struct TsunamiCatalog {
    pub models: &'static [Model],
    pub scalings: &'static [ScalingInfo],
}

impl TsunamiCatalog {
    pub(super) fn new() -> Self {
        Self {
            models: &MODELS,
            scalings: &SCALINGS,
        }
    }
}

/// What the blanks of a request will be, and what the run will cost.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TsunamiResolution {
    pub setup: Option<Setup>,
    pub error: Option<TsunamiErrorView>,
    /// The model that suits the place, and the key of the reason.
    pub recommended: Option<ModelId>,
    pub recommended_reason: &'static str,
    /// Cells of all grids.
    pub cells: u64,
    /// Steps of the outer grid, about; `None` without a set-up.
    pub steps: Option<u64>,
    /// Seconds of work; `None` until the model has run once since the engine
    /// started.
    pub estimate_s: Option<f64>,
    /// Depths that the run will have to download first, about; `None` until
    /// the data is there.
    pub download_bytes: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TsunamiState {
    Queued,
    Running,
    Done,
    Cancelled,
    Failed,
}

/// What [`TsunamiRunView::eta_s`] is the end of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TsunamiEtaOf {
    /// The stage: the solver's speed is not known before it starts.
    Stage,
    Run,
}

/// How far a simulation is.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TsunamiRunView {
    pub id: u64,
    pub state: TsunamiState,
    pub error: Option<TsunamiErrorView>,
    pub name: Option<String>,
    pub model: ModelId,
    /// `None` unless it is running.
    pub stage: Option<Stage>,
    /// Bytes, faults or steps, by `stage`; `total` is 0 when it is not known.
    pub done: u64,
    pub total: u64,
    /// Seconds after the origin that are solved.
    pub simulated_s: f64,
    pub elapsed_s: f64,
    pub eta_s: Option<f64>,
    pub eta_of: TsunamiEtaOf,
    /// Moments of the wave field so far.
    pub frame: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TsunamiDataState {
    Idle,
    Loading,
    Ready,
    Failed,
}

/// The data every run needs: plates, stations, coasts, coarse depths.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TsunamiDataView {
    pub state: TsunamiDataState,
    /// Bytes.
    pub done: u64,
    pub total: u64,
    /// Why the data is not there, or which part of it is not.
    pub error: Option<String>,
}

/// Every simulation, in the order they were started.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TsunamiView {
    pub runs: Vec<TsunamiRunView>,
    pub data: TsunamiDataView,
}

/// The extremes of the fields, for the colour scales, metres and m/s. Those of the
/// water are taken at sea and on the finest grid of a place, as in the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct TsunamiLimits {
    pub max_eta: f32,
    pub min_eta: f32,
    pub max_speed: f32,
    pub uplift_min: f32,
    pub uplift_max: f32,
}

impl TsunamiLimits {
    /// Values that are not finite do not count; a field without any is 0.
    pub(super) fn of(outcome: &Outcome) -> Self {
        let mut limits = Self::default();
        let plans = &outcome.setup.grids;
        for (k, g) in outcome.grids.iter().enumerate() {
            let finer: Vec<_> = plans
                .iter()
                .zip(&outcome.grids)
                .filter(|(plan, _)| plan.parent == Some(k))
                .map(|(_, inner)| &inner.depth.grid)
                .collect();
            let grid = &g.depth.grid;
            for (n, depth) in g.depth.data.iter().enumerate() {
                let (low, high) = (&mut limits.uplift_min, &mut limits.uplift_max);
                (*low, *high) = (low.min(g.uplift.data[n]), high.max(g.uplift.data[n]));
                let (lon, lat) = (grid.x(n % grid.nx), grid.y(n / grid.nx));
                if *depth <= 0.0 || finer.iter().any(|f| f.cell(lon, lat).is_some()) {
                    continue;
                }
                let finite = |field: &Field| Some(field.data[n]).filter(|v| v.is_finite());
                limits.max_eta = limits.max_eta.max(finite(&g.max_eta).unwrap_or(0.0));
                limits.min_eta = limits.min_eta.min(finite(&g.min_eta).unwrap_or(0.0));
                limits.max_speed = limits.max_speed.max(finite(&g.max_speed).unwrap_or(0.0));
            }
        }
        limits
    }
}

/// The result of a run, with what is worked out once for all its views.
#[derive(Debug)]
pub(super) struct Finished {
    pub id: u64,
    pub outcome: Outcome,
    limits: TsunamiLimits,
    pub bytes: usize,
}

impl Finished {
    pub fn new(id: u64, outcome: Outcome) -> Self {
        let limits = TsunamiLimits::of(&outcome);
        let grids = outcome.grids.iter().flat_map(|g| {
            [
                &g.depth,
                &g.uplift,
                &g.initial,
                &g.max_eta,
                &g.min_eta,
                &g.arrival_s,
                &g.max_speed,
            ]
        });
        let bytes = grids
            .chain(outcome.frames.iter().map(|f| &f.eta))
            .map(|field| list_bytes(&field.data))
            .chain(outcome.gauges.iter().map(|g| list_bytes(&g.eta)))
            .sum::<usize>()
            + list_bytes(&outcome.coast);
        Self {
            id,
            outcome,
            limits,
            bytes,
        }
    }
}

/// The result of a run without its fields, which are read one by one as
/// pictures ([`super::Tsunami::field`]).
#[derive(Clone, Debug)]
pub struct TsunamiOutcomeView(pub(super) Arc<Finished>);

#[derive(Serialize)]
struct GridJson<'a> {
    west: f64,
    east: f64,
    south: f64,
    north: f64,
    nx: usize,
    ny: usize,
    cells_per_degree: u32,
    source: &'a DepthSource,
}

#[derive(Serialize)]
struct OutcomeJson<'a> {
    id: u64,
    setup: &'a Setup,
    diagnostics: &'a Diagnostics,
    grids: Vec<GridJson<'a>>,
    frames: Vec<f64>,
    gauges: &'a [Gauge],
    zones: &'a [CoastZone],
    coast: &'a [CoastPoint],
    limits: TsunamiLimits,
}

impl Serialize for TsunamiOutcomeView {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Finished {
            id,
            outcome,
            limits,
            ..
        } = &*self.0;
        let grids = outcome.grids.iter().zip(&outcome.setup.grids);
        OutcomeJson {
            id: *id,
            setup: &outcome.setup,
            diagnostics: &outcome.diagnostics,
            grids: grids
                .map(|(g, plan)| {
                    let (west, east, south, north) = g.depth.grid.edges();
                    GridJson {
                        west,
                        east,
                        south,
                        north,
                        nx: g.depth.grid.nx,
                        ny: g.depth.grid.ny,
                        cells_per_degree: plan.cells_per_degree,
                        source: &g.source,
                    }
                })
                .collect(),
            frames: outcome.frames.iter().map(|f| f.time_s).collect(),
            gauges: &outcome.gauges,
            zones: &outcome.zones,
            coast: &outcome.coast,
            limits: *limits,
        }
        .serialize(serializer)
    }
}
