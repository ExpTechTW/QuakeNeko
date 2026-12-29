//! What the picture of a tsunami simulation shows.
//!
//! The types copy the results of `qn-tsunami` in plain form, because this crate
//! depends on `qn-core` only. Strings and fields are borrowed: nothing of a
//! result is copied to draw it. Units: metres, seconds, degrees, unless a name
//! says otherwise.

/// Everything the picture shows. Keys are those of `qn-tsunami`; the picture
/// has the words for them ([`crate::tsunami_words`]).
#[derive(Debug, Clone)]
pub struct TsunamiReportInput<'a> {
    pub event: TsunamiEventInput<'a>,
    pub model: TsunamiModelInput<'a>,
    pub faults: Vec<TsunamiFaultInput>,
    /// The outer grid first, then the nested ones as the run has them.
    pub grids: Vec<TsunamiGridInput<'a>>,
    pub coast: Vec<TsunamiCoastInput>,
    pub zones: Vec<TsunamiZoneInput<'a>>,
    pub gauges: Vec<TsunamiGaugeInput<'a>>,
    /// Every parameter, filled in or not, in the order of the list.
    pub parameters: Vec<TsunamiParameterInput<'a>>,
    pub cautions: Vec<TsunamiCautionInput<'a>>,
    pub diagnostics: TsunamiDiagnosticsInput,
    /// Simulated time, seconds.
    pub duration_s: f64,
    /// |η| that counts as the arrival, m.
    pub arrival_m: f64,
    /// Data sets the run used besides the bathymetry and the basemap, each as a
    /// line ready to print; [`crate::tsunami_words::CREDITS`] has those of the
    /// built-in data.
    pub credits: Vec<&'a str>,
    /// Offset of the times shown from UTC, seconds.
    pub utc_offset_s: i32,
    /// When the picture is made, epoch seconds.
    pub created: f64,
    pub app_version: &'a str,
}

#[derive(Debug, Clone, Copy)]
pub struct TsunamiEventInput<'a> {
    /// The name that was filled in; the picture takes the place from the
    /// basemap or the coordinates without one.
    pub name: Option<&'a str>,
    /// Origin time, epoch seconds.
    pub time: Option<f64>,
    pub lat: f64,
    pub lon: f64,
    pub depth_km: Option<f64>,
    pub mw: f64,
}

/// `qn_tsunami::Model`.
#[derive(Debug, Clone, Copy)]
pub struct TsunamiModelInput<'a> {
    pub name: &'a str,
    pub institute: &'a str,
    /// ISO 3166-1 alpha-2 codes.
    pub countries: &'a [&'a str],
    pub equations: TsunamiEquations,
    pub inundation: bool,
    pub friction: bool,
    pub coriolis: bool,
    /// The published description this project's code follows.
    pub reference: &'a str,
    pub url: &'a str,
}

/// `qn_tsunami::model::Equations`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TsunamiEquations {
    LinearShallowWater,
    NonlinearShallowWater,
    /// Linear with dispersion on the outer grid, non-linear on the others: COMCOT
    /// with finer grids.
    LinearOutside,
    Boussinesq,
}

/// `qn_tsunami::FaultReference`: the point of the rectangle that `lat`, `lon`
/// and `depth_km` describe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TsunamiFaultReference {
    Centre,
    TopCentre,
    TopCorner,
}

/// `qn_tsunami::Fault`.
#[derive(Debug, Clone, Copy)]
pub struct TsunamiFaultInput {
    pub lat: f64,
    pub lon: f64,
    pub depth_km: f64,
    pub reference: TsunamiFaultReference,
    pub strike: f64,
    pub dip: f64,
    pub rake: f64,
    pub length_km: f64,
    pub width_km: f64,
    pub slip_m: f64,
    pub start_s: f64,
    pub rise_s: f64,
}

/// `qn_tsunami::outcome::GridOutcome` with its plan. The fields have `nx * ny`
/// values, row by row from the south-west; a value that is not finite is "no
/// value" (dry land, not reached).
#[derive(Debug, Clone, Copy)]
pub struct TsunamiGridInput<'a> {
    /// Outer edges; `east` may pass 180.
    pub west: f64,
    pub east: f64,
    pub south: f64,
    pub north: f64,
    pub nx: usize,
    pub ny: usize,
    pub cells_per_degree: u32,
    /// Index of the grid around it; `None` for the outer one.
    pub parent: Option<usize>,
    /// Where the depths came from: `DepthSource`.
    pub depth_source: &'a str,
    pub depth_source_per_degree: u32,
    /// Cells per degree that the grid needs; more than
    /// `depth_source_per_degree` when coarser depths had to do.
    pub depth_wanted_per_degree: u32,
    /// Why the finer depths are not there; empty when they are.
    pub depth_problem: &'a str,
    /// Positive down, negative on land.
    pub depth: &'a [f32],
    pub uplift: &'a [f32],
    pub initial: &'a [f32],
    pub max_eta: &'a [f32],
    pub arrival_s: &'a [f32],
    pub max_speed: &'a [f32],
}

/// `qn_tsunami::outcome::CoastPoint`.
#[derive(Debug, Clone, Copy)]
pub struct TsunamiCoastInput {
    pub lat: f64,
    pub lon: f64,
    pub height_m: f32,
    pub arrival_s: Option<f32>,
}

/// `qn_tsunami::outcome::CoastZone`.
#[derive(Debug, Clone, Copy)]
pub struct TsunamiZoneInput<'a> {
    pub name: &'a str,
    /// ISO 3166-1 alpha-2 code; empty when unknown.
    pub country: &'a str,
    /// The height that stands for the zone.
    pub height_m: f64,
    /// Key of the class of `height_m`: `qn_tsunami::coast::height_class`.
    pub class: &'a str,
    pub mean_m: f64,
    pub max_m: f64,
    pub max_lat: f64,
    pub max_lon: f64,
    pub arrival_s: Option<f64>,
    pub points: usize,
}

/// `qn_tsunami::outcome::Gauge`.
#[derive(Debug, Clone, Copy)]
pub struct TsunamiGaugeInput<'a> {
    /// Id of the station; empty for a point the user added.
    pub id: &'a str,
    pub name: &'a str,
    pub lat: f64,
    pub lon: f64,
    /// From the place to the cell that was read.
    pub distance_km: f64,
    pub depth_m: f64,
    pub cell_km: f64,
    pub step_s: f64,
    pub eta: &'a [f32],
    pub arrival_s: Option<f64>,
    pub max_m: f64,
    pub max_time_s: f64,
    pub min_m: f64,
}

/// `qn_tsunami::setup::Group`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TsunamiGroup {
    Event,
    Fault,
    SeaFloor,
    Model,
    Grid,
    Output,
}

/// `qn_tsunami::setup::Giver` without the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TsunamiGiver {
    Hypocentre,
    /// The depth at which the location was held.
    HeldDepth,
    Magnitude,
    Cmt,
    WPhase,
}

/// `qn_tsunami::setup::Provenance`. `Event(Giver::User)` is `Entered`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TsunamiProvenance {
    Entered,
    Event(TsunamiGiver),
    Derived,
    Default,
    Assumed,
    Missing,
    Unused,
}

/// `qn_tsunami::setup::Value`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TsunamiValue<'a> {
    Number(f64),
    Text(&'a str),
    /// A key the picture has a word for.
    Word(&'a str),
    Flag(bool),
    /// Epoch seconds.
    Time(f64),
    Area {
        west: f64,
        east: f64,
        south: f64,
        north: f64,
    },
    None,
}

/// `qn_tsunami::setup::Parameter`.
#[derive(Debug, Clone, Copy)]
pub struct TsunamiParameterInput<'a> {
    pub group: TsunamiGroup,
    pub key: &'a str,
    pub value: TsunamiValue<'a>,
    /// Unit symbol; empty where there is none.
    pub unit: &'a str,
    pub decimals: u8,
    pub provenance: TsunamiProvenance,
    /// Key of the method or reason; empty where there is none.
    pub method: &'a str,
}

/// `qn_tsunami::setup::Caution`.
#[derive(Debug, Clone, Copy)]
pub struct TsunamiCautionInput<'a> {
    pub key: &'a str,
    pub values: &'a [f64],
}

/// `qn_tsunami::outcome::Diagnostics`.
#[derive(Debug, Clone, Copy, Default)]
pub struct TsunamiDiagnosticsInput {
    pub steps: u64,
    pub step_s: f64,
    pub courant: f64,
    pub displaced_m3: f64,
    pub energy_j: f64,
    pub cells: u64,
    pub elapsed_s: f64,
}
