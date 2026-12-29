//! What a run is asked to do, and what every value of it turned out to be.
//!
//! A [`Request`] holds only what was filled in. [`crate::resolve()`] completes it
//! and lists **every** value with where it came from, so that a reader of a
//! result can tell an entered value from an assumed one.

use serde::{Deserialize, Serialize};

use crate::fault::{Fault, FaultReference};
use crate::model::ModelId;
use crate::scaling::ScalingId;

/// Who gave a value of a [`Request`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Giver {
    /// Typed by the user.
    #[default]
    User,
    /// The located hypocentre of an event.
    Hypocentre,
    /// The depth at which the location of an event was held; it was not solved.
    HeldDepth,
    /// The headline magnitude of an event.
    Magnitude,
    /// The regional moment tensor of an event.
    Cmt,
    /// The W phase solution of an event.
    WPhase,
}

/// A value that was given, and by whom.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry<T> {
    pub value: T,
    #[serde(default)]
    pub from: Giver,
}

impl<T> Entry<T> {
    pub fn user(value: T) -> Self {
        Self {
            value,
            from: Giver::User,
        }
    }
}

type Given<T> = Option<Entry<T>>;

/// The earthquake. `None` is "not filled in".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceRequest {
    /// Name of the event, for the report.
    pub name: Given<String>,
    /// Origin time, epoch seconds.
    pub time: Given<f64>,
    pub lat: Given<f64>,
    pub lon: Given<f64>,
    pub depth_km: Given<f64>,
    /// Moment magnitude.
    pub mw: Given<f64>,
    /// The scale `mw` was taken from, such as `Mww` or `ML`; `None` when it was
    /// typed in.
    pub mag_type: Option<String>,
    pub strike: Given<f64>,
    pub dip: Given<f64>,
    pub rake: Given<f64>,
    /// Strike, dip and rake of the other nodal plane, when the mechanism came
    /// from a moment tensor and nobody has chosen between the two planes. A
    /// plane that was chosen stands alone, from the giver of the mechanism.
    pub other_plane: Option<[f64; 3]>,
    pub length_km: Given<f64>,
    pub width_km: Given<f64>,
    pub slip_m: Given<f64>,
    /// Which point of the fault `lat`, `lon`, `depth_km` describe.
    pub reference: Given<FaultReference>,
    pub scaling: Given<ScalingId>,
    pub rigidity_gpa: Given<f64>,
    /// Seconds the fault takes to slip; 0 is at once.
    pub rise_s: Given<f64>,
    /// Adds what the horizontal motion of a sloping sea floor lifts
    /// (Tanioka & Satake, 1996).
    pub horizontal: Given<bool>,
    /// Smooths the uplift as the water column does (Kajiura, 1963).
    pub kajiura: Given<bool>,
    /// A ready source model. When it is not empty, the values above from `mw` to
    /// `rise_s` are not used.
    pub faults: Vec<Fault>,
}

/// How fine the grids are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    /// One grid of 4′ or finer over a small area.
    Fast,
    /// 2′ or finer offshore and 30″ along the coast of interest.
    #[default]
    Standard,
    /// 1′ or finer offshore and 15″ along the coast of interest.
    Fine,
}

/// What happens at the outer edge of the area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenEdge {
    /// Waves leave at the long-wave speed.
    #[default]
    Radiation,
    /// A strip of cells that takes the energy out.
    Sponge,
}

/// West, east, south, north in degrees; `east` may pass 180.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub west: f64,
    pub east: f64,
    pub south: f64,
    pub north: f64,
}

/// The computation. `None` is "not filled in".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunRequest {
    pub model: Given<ModelId>,
    pub detail: Given<Detail>,
    pub area: Given<Area>,
    /// The coast that gets the finer grids.
    pub coast: Given<Area>,
    /// Hours to simulate.
    pub hours: Given<f64>,
    /// Seconds of a step of the outer grid; `None` takes it from the Courant
    /// number.
    pub step_s: Given<f64>,
    pub courant: Given<f64>,
    /// Manning's roughness, s/m^⅓.
    pub manning: Given<f64>,
    pub coriolis: Given<bool>,
    /// Linear models: water shallower than this counts as this deep, m.
    pub min_depth_m: Given<f64>,
    pub edge: Given<OpenEdge>,
    /// Tide or sea-level rise added to the still water level, m.
    pub sea_level_m: Given<f64>,
    /// Height of the surface that counts as the arrival, m.
    pub arrival_m: Given<f64>,
    /// Places whose time series are wanted besides the stations.
    pub gauges: Vec<GaugePoint>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GaugePoint {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Request {
    pub source: SourceRequest,
    pub run: RunRequest,
}

/// Where the value of a [`Parameter`] came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    /// The user entered it.
    Entered,
    /// It came with the event.
    Event(Giver),
    /// Not filled in; worked out from other values by `method`.
    Derived,
    /// Not filled in; the usual value of the model was taken.
    Default,
    /// Not filled in; nothing supports the value, it is a guess that affects
    /// the result.
    Assumed,
    /// Not filled in and not used by this run.
    Missing,
    /// Filled in, but this model does not use it.
    Unused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Event,
    Fault,
    SeaFloor,
    Model,
    Grid,
    Output,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "value")]
pub enum Value {
    Number(f64),
    Text(String),
    /// The key of a word the interface translates.
    Word(&'static str),
    Flag(bool),
    Time(f64),
    Area(Area),
    /// There is no value.
    None,
}

/// One line of the list of parameters.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Parameter {
    pub group: Group,
    /// Stable name: the locales and the picture translate it.
    pub key: &'static str,
    pub value: Value,
    /// Unit symbol; empty where there is none.
    pub unit: &'static str,
    /// Decimals to show of a number.
    pub decimals: u8,
    pub provenance: Provenance,
    /// Key of the method or reason, for [`Provenance::Derived`],
    /// [`Provenance::Default`], [`Provenance::Assumed`] and
    /// [`Provenance::Unused`]; empty where there is none.
    pub method: &'static str,
}

/// Something the reader has to know to judge the result.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Caution {
    /// Stable name: the locales and the picture translate it.
    pub key: &'static str,
    /// Numbers of the sentence, in order.
    pub values: Vec<f64>,
}

/// A grid of the run and the grid it sits in.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GridPlan {
    pub area: Area,
    pub cells_per_degree: u32,
    pub nx: usize,
    pub ny: usize,
    /// Index of the grid around it; `None` for the outer one.
    pub parent: Option<usize>,
}

/// A [`Request`] with every value settled.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Setup {
    pub model: ModelId,
    pub name: Option<String>,
    pub time: Option<f64>,
    /// The hypocentre as given.
    pub lat: f64,
    pub lon: f64,
    pub depth_km: Option<f64>,
    pub mw: f64,
    pub faults: Vec<Fault>,
    pub horizontal: bool,
    pub kajiura: bool,
    pub grids: Vec<GridPlan>,
    pub duration_s: f64,
    /// `None` until the bathymetry is there: the step follows from the depth.
    pub step_s: Option<f64>,
    pub courant: f64,
    pub manning: f64,
    pub coriolis: bool,
    pub min_depth_m: f64,
    pub edge: OpenEdge,
    pub sea_level_m: f64,
    pub arrival_m: f64,
    pub gauges: Vec<GaugePoint>,
    /// Every value, filled in or not, in the order of the report.
    pub parameters: Vec<Parameter>,
    pub cautions: Vec<Caution>,
}
