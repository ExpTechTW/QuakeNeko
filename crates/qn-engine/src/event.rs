//! The workspace session: picks and events (SeisComP-style, DESIGN.md
//! "Workspace: many picks, many events"), the current event the panel edits,
//! the scope data is loaded for, and what each action still needs.
//!
//! There is always a current event; there are no modes. Pick edits work at
//! any time. Every change of the workspace is an undoable snapshot of all
//! picks and events and the current event (200 steps); the id counters are
//! not part of it, so ids are never reused. An edit keeps an event's origin
//! and magnitudes and marks them stale. Auto-pick results arrive as a whole
//! new workspace from [`crate::auto`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use qn_core::{
    CmtSolution, DepthSource, Epoch, Event, FocalPlane, Hypocenter, Magnitude, Nslc, Origin, Phase,
    Pick, PickSource, Polarity, Station, StationId,
};
use qn_pipeline::magnitude::{
    MagnitudeDiagnostic, MagnitudeOutcome, MagnitudeQualifier, WarningReason,
};
use serde::{Deserialize, Serialize};

use crate::frame::{ArrivalMark, XyEvent};
use crate::workspace::{Workspace, WsEvent, WsPick, same_event};

const UNDO_DEPTH: usize = 200;
const RMS_UNRELIABLE_S: f64 = 3.0;
/// A manual pick widens the scope to start this long before the first pick.
pub const SCOPE_PICK_PRE_S: f64 = 60.0;
/// A manual pick widens the scope to end this long after the last pick.
pub const SCOPE_PICK_POST_S: f64 = 120.0;
/// What the engine loads data for, and what auto-pick and magnitudes use.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scope {
    pub t0: Epoch,
    pub t1: Epoch,
    pub channels: Vec<Nslc>,
}

/// The catalogue earthquake an event was loaded from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reference {
    pub catalog_id: String,
    pub time: Epoch,
    pub lat: f64,
    pub lon: f64,
    pub depth_km: Option<f64>,
    pub magnitude: Option<f64>,
    pub mag_type: Option<String>,
    pub place: String,
}

/// What kind of event an event was reviewed from ([`EventSource`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    /// An automatic event of the monitor, by its id.
    Auto,
}

/// The event an event was opened from for review, kept through edits,
/// saves and reopening its file. A saved event writes it, so the live
/// window marks that automatic event reviewed (docs/DESIGN.md, "事件 column").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventSource {
    pub kind: SourceKind,
    pub id: String,
}

impl EventSource {
    /// The automatic event `id`.
    pub fn auto(id: &str) -> Self {
        Self {
            kind: SourceKind::Auto,
            id: id.to_owned(),
        }
    }
}

impl Reference {
    /// The catalogue hypocentre, the start of the next location.
    pub fn hypocenter(&self) -> Hypocenter {
        Hypocenter {
            time: self.time,
            lat: self.lat,
            lon: self.lon,
            depth_km: self.depth_km.unwrap_or(f64::NAN),
        }
    }
}

/// Whole-workspace snapshots: what undo and redo restore.
#[derive(Clone, Debug, Default)]
struct Undo {
    undo: Vec<Workspace>,
    redo: Vec<Workspace>,
}

impl Undo {
    fn record(&mut self, before: Workspace) {
        self.undo.push(before);
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// The state an undo (`undo`) or redo goes back to, taken off its stack.
    fn take(&mut self, undo: bool) -> Option<Workspace> {
        if undo {
            self.undo.pop()
        } else {
            self.redo.pop()
        }
    }

    /// Keeps the state an undo (`undo`) or redo left, for the way back.
    fn keep(&mut self, undo: bool, left: Workspace) {
        if undo {
            self.redo.push(left);
        } else {
            self.undo.push(left);
        }
    }
}

/// What an edit did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditResult {
    Applied,
    /// The station and phase are not in the event, or the time is not finite.
    Missing,
}

/// Whether the scope can be picked yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowData {
    /// The archive still owes at least one channel part of the window.
    Loading,
    /// Every channel has settled and none of them hold samples.
    Missing(Vec<Nslc>),
    /// At least one channel holds samples. `missing` settled with none.
    Ready { missing: Vec<Nslc> },
}

/// What one scope channel has of the scope window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChannelFill {
    /// Some samples of the window are held.
    pub held: bool,
    /// The archive still owes part of the window: a read is in flight or the
    /// scheduler is about to issue one ([`crate::store::ChannelStore::archive_pending`]).
    pub pending: bool,
}

impl ChannelFill {
    /// Nothing more is coming for this channel's window from the archive.
    pub fn settled(self) -> bool {
        !self.pending
    }
}

/// Classify the scope window.
///
/// A channel the archive still owes anything keeps the whole window loading,
/// even when it already holds part of it: picking a half-loaded window
/// misses what has not arrived. A live tail inside the grace period, a
/// near-now archive gap, and failures waiting out their backoff are not owed,
/// so they never hold the window. Channels that settled without samples are
/// listed once nothing is owed.
pub fn classify_window(channels: &[Nslc], fill_of: impl Fn(&Nslc) -> ChannelFill) -> WindowData {
    let mut loading = false;
    let mut missing = Vec::new();
    let mut ready = false;
    for nslc in channels {
        let fill = fill_of(nslc);
        if fill.pending {
            loading = true;
        } else if fill.held {
            ready = true;
        } else {
            missing.push(nslc.clone());
        }
    }
    if loading {
        WindowData::Loading
    } else if ready {
        WindowData::Ready { missing }
    } else {
        WindowData::Missing(missing)
    }
}

/// How many of `channels` have settled. The loading count reaches
/// `channels.len()` exactly when [`classify_window`] stops reporting `Loading`.
pub fn settled_count(channels: &[Nslc], fill_of: impl Fn(&Nslc) -> ChannelFill) -> usize {
    channels
        .iter()
        .filter(|nslc| fill_of(nslc).settled())
        .count()
}

/// RMS above 3 s, or quality D whose horizontal or vertical error was not determined.
pub fn origin_unreliable(origin: &Origin) -> bool {
    !origin.rms.is_finite()
        || origin.rms > RMS_UNRELIABLE_S
        || (origin.quality == 'D' && (!origin.erh_km.is_finite() || !origin.erz_km.is_finite()))
}

/// Adds the other streamed components of each channel's instrument (same
/// network, station, location and band). The rows on screen are usually
/// verticals only, but picking S and computing ML need the horizontals as well.
pub fn with_all_components(channels: Vec<Nslc>, streams: &[Nslc]) -> Vec<Nslc> {
    fn instrument(n: &Nslc) -> (&str, &str, &str, Option<&str>) {
        (&n.net, &n.sta, &n.loc, n.cha.get(..2))
    }
    let mut streamed: HashMap<_, Vec<&Nslc>> = HashMap::new();
    for stream in streams {
        streamed.entry(instrument(stream)).or_default().push(stream);
    }
    let mut seen: HashSet<&Nslc> = HashSet::with_capacity(channels.len());
    let mut out: Vec<&Nslc> = channels.iter().filter(|c| seen.insert(*c)).collect();
    for channel in &channels {
        let components = streamed.remove(&instrument(channel)).unwrap_or_default();
        out.extend(components.into_iter().filter(|c| seen.insert(*c)));
    }
    out.into_iter().cloned().collect()
}

/// Every streamed channel of the `n` stations nearest `(lat, lon)` that have
/// coordinates and at least one stream, nearest first.
pub fn nearest_station_channels(
    stations: &[Station],
    streams: &[Nslc],
    lat: f64,
    lon: f64,
    n: usize,
) -> Vec<Nslc> {
    if !(lat.is_finite() && lon.is_finite()) {
        return Vec::new();
    }
    let mut streamed: HashMap<(&str, &str), Vec<&Nslc>> = HashMap::new();
    for stream in streams {
        streamed
            .entry((&stream.net, &stream.sta))
            .or_default()
            .push(stream);
    }
    let mut ranked: Vec<(f64, &StationId)> = Vec::new();
    let mut seen: HashSet<&StationId> = HashSet::new();
    for station in stations {
        let id = &station.id;
        if !crate::stations::is_located(station)
            || !streamed.contains_key(&(id.net.as_str(), id.sta.as_str()))
        {
            continue;
        }
        let distance = qn_core::geo::distance_km(lat, lon, station.lat, station.lon);
        if distance.is_finite() && seen.insert(id) {
            ranked.push((distance, id));
        }
    }
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    let mut out = Vec::new();
    for (_, id) in ranked.into_iter().take(n) {
        let mut own = streamed
            .remove(&(id.net.as_str(), id.sta.as_str()))
            .unwrap_or_default();
        own.sort();
        own.dedup();
        out.extend(own.into_iter().cloned());
    }
    out
}

/// `value` when finite (the views send `null` for NaN and infinities).
pub(crate) fn finite(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}

/// The epicentre of `hypo` from each station: the back azimuth (degrees
/// clockwise from north, from the station towards the epicentre) and the
/// epicentral distance in km.
fn station_bearings(
    hypo: &Hypocenter,
    stations: &[(StationId, f64, f64)],
) -> Vec<(StationId, XyEvent)> {
    if !(hypo.lat.is_finite() && hypo.lon.is_finite()) {
        return Vec::new();
    }
    stations
        .iter()
        .map(|(id, lat, lon)| {
            let (distance_km, _, back_azimuth_deg) =
                qn_core::geo::distance_azimuth(hypo.lat, hypo.lon, *lat, *lon);
            (
                id.clone(),
                XyEvent {
                    back_azimuth_deg,
                    distance_km,
                },
            )
        })
        .collect()
}

fn polarity_name(polarity: Polarity) -> &'static str {
    match polarity {
        Polarity::Up => "up",
        Polarity::Down => "down",
        Polarity::Unknown => "unknown",
    }
}

/// `Manual` or `Automatic`.
fn source_name(source: &PickSource) -> &'static str {
    match source {
        PickSource::Manual => "Manual",
        PickSource::Ml(_) => "Automatic",
    }
}

/// `manual`, or `auto` for any automatic picker's pick.
fn method_name(source: &PickSource) -> String {
    match source {
        PickSource::Manual => "manual".into(),
        PickSource::Ml(_) => "auto".into(),
    }
}

/// How far a running auto-pick, location, or magnitude has got.
///
/// `total == 0` means the stage has no count yet (the bar is indeterminate).
/// Auto-pick reports `loading`, then `model` while the picker model loads the
/// first time, then `picking`, `associating`, `locating` and `magnitudes`
/// (those two count events). Locate reports `locating`. Magnitudes report
/// `magnitudes`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProgressView {
    pub stage: String,
    pub done: u32,
    pub total: u32,
    /// One entry per scope station while `picking`, for the read heads on the
    /// plot (DESIGN.md "Read heads"). Empty for every other stage: none of
    /// them works station by station at a position the engine can report.
    pub rows: Vec<ProgressRow>,
}

/// One station of the running `picking` stage. Mirrors `ProgressRow` in
/// `apps/desktop/src/engine/client.ts`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProgressRow {
    /// `NET.STA`.
    pub station: String,
    pub state: RowState,
    /// How far the picker has really read this station: the end (epoch s)
    /// of the last picker window it finished, inside the scope. `None`
    /// before the first window.
    pub t: Option<f64>,
    /// The picker's error when `state` is `failed`.
    pub error: Option<String>,
}

/// Where a station is in the running stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RowState {
    /// Not started (or never will be: the station had no usable data).
    Waiting,
    Running,
    Done,
    Failed,
}

/// What a picker worker reported about one station.
#[derive(Clone, Debug, PartialEq)]
pub enum RowUpdate {
    /// The station entered the picker.
    Started,
    /// The end of the furthest picker window finished.
    ReadTo(Epoch),
    /// Picked without error.
    Done,
    /// The picker's error.
    Failed(String),
}

/// A sentence the frontend translates. `args` holds the variable parts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MessageView {
    pub key: String,
    pub args: BTreeMap<String, String>,
}

impl MessageView {
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            args: BTreeMap::new(),
        }
    }

    pub fn arg(mut self, name: impl Into<String>, value: impl ToString) -> Self {
        self.args.insert(name.into(), value.to_string());
        self
    }
}

/// The sentence for one reason a magnitude may be inaccurate: key
/// `event.mag_warning.<code>`, its numbers formatted for the page
/// (magnitudes and σ to 0.01, the source duration to 0.1 s, the rupture
/// length to 1 km).
pub fn warning_message(reason: &WarningReason) -> MessageView {
    let m = MessageView::new(format!("event.mag_warning.{}", reason.code()));
    match reason {
        WarningReason::ShortWindow {
            short,
            n,
            duration_s,
        } => m
            .arg("short", short)
            .arg("n", n)
            .arg("duration", format!("{duration_s:.1}")),
        WarningReason::MomentMismatch {
            median,
            diff,
            count,
        } => m
            .arg("median", format!("{median:.2}"))
            .arg("diff", format!("{diff:.2}"))
            .arg("count", count),
        WarningReason::BelowLowerBound { scale, bound, diff } => m
            .arg("scale", scale)
            .arg("bound", format!("{bound:.2}"))
            .arg("diff", format!("{diff:.2}")),
        WarningReason::NearRupture {
            near,
            n,
            length_km,
            magnitude,
        } => m
            .arg("near", near)
            .arg("n", n)
            .arg("length", format!("{length_km:.0}"))
            .arg("magnitude", format!("{magnitude:.2}")),
        WarningReason::Scatter { sigma, n } => m.arg("sigma", format!("{sigma:.2}")).arg("n", n),
        WarningReason::FewStations { n } => m.arg("n", n),
    }
}

/// [`warning_message`] of each of `flags`' warnings.
pub fn warning_messages(flags: &MagnitudeQualifier) -> Vec<MessageView> {
    flags.warnings.iter().map(warning_message).collect()
}

/// The notice the shell forwards as `type: event`. Mirrors `EventView` in
/// `apps/desktop/src/engine/client.ts`: the workspace (`picks`,
/// `other_picks`, `events`, `current_id`, `unassociated`) and, in every
/// other field, its current event.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EventView {
    /// Changes on every change of this view.
    pub revision: u64,
    /// The current event changed since its last save or open.
    pub dirty: bool,
    /// File name in the event folder after a save or open.
    pub path: Option<String>,
    /// The automatic event the current event was opened from.
    pub auto_id: Option<String>,
    pub scope: Option<ScopeView>,
    pub reference: Option<Reference>,
    /// Picks changed after the last location.
    pub origin_stale: bool,
    /// Picks or the origin changed after the magnitudes were computed.
    pub magnitudes_stale: bool,
    /// The current event's picks.
    pub picks: Vec<PickItem>,
    /// Every other pick: other events' picks and unassociated ones.
    pub other_picks: Vec<PickItem>,
    /// Every workspace event, the current one included, in `number` order.
    pub events: Vec<WorkspaceEvent>,
    /// The current event's id (always one of `events`).
    pub current_id: String,
    /// How many picks belong to no event.
    pub unassociated: usize,
    pub origin: Option<OriginView>,
    pub magnitudes: Vec<MagnitudeView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub magnitude_diagnostics: Vec<MagnitudeDiagnostic>,
    pub cmt: Option<CmtView>,
    /// The W-phase moment tensor (Mww) of the current event.
    pub wphase: Option<WphaseView>,
    pub prerequisites: PrerequisiteView,
    /// 加入全球測站 (`EngineCommand::AddGlobalStations`) for the current
    /// event.
    pub global_stations: GlobalStationsView,
    /// `loading` while waveforms or stations are still arriving, otherwise the
    /// running job: `picking`, `locating`, `far_picking` (`far_repicking`
    /// in its second pass), or `global_stations` while 加入全球測站 queries
    /// and fetches. Edits and further jobs wait while it is set. The
    /// magnitude run is never here: it locks nothing ([`Self::measuring`]).
    pub pending: Option<String>,
    /// Set only while [`Self::pending`] is set. `None` when nothing is running.
    pub progress: Option<ProgressView>,
    /// The magnitude run, while it waits for its data (`loading`) or
    /// measures (`magnitudes`): its stage and count. It locks nothing; its
    /// result is dropped when the event's inputs changed meanwhile
    /// (`service::magnitude_due`).
    pub measuring: Option<ProgressView>,
    pub message: Option<MessageView>,
    /// How many `EngineCommand::SaveEvents` were answered, and why the last
    /// one could not save every event: the page knows its answer by the
    /// count, whatever has taken the place of `message` since.
    pub saves: u32,
    pub save_failure: Option<MessageView>,
    /// Picks the last auto-pick left unassociated.
    pub rejected: Option<usize>,
    /// Events the last auto-pick created or extended.
    pub associated: Option<usize>,
    pub tables: TableView,
    /// The 3-D model was solved on its 1-D fallback because no table was ready.
    pub fallback_1d: bool,
}

/// [`Scope`] with full NSLC strings.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ScopeView {
    pub t0: f64,
    pub t1: f64,
    pub channels: Vec<String>,
}

/// One workspace pick. Mirrors `PickItem` in `client.ts`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PickItem {
    pub id: String,
    /// `None` = unassociated.
    pub event_id: Option<String>,
    pub nslc: String,
    pub phase: String,
    pub time: f64,
    pub uncertainty: Option<f64>,
    pub weight: u8,
    pub polarity: String,
    /// `Manual` or `Automatic`.
    pub source: String,
    /// `auto` (the automatic picker) or `manual`.
    pub method: String,
    pub probability: Option<f64>,
}

/// One workspace event, for the event list and the map. Mirrors
/// `WorkspaceEvent` in `client.ts`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct WorkspaceEvent {
    pub id: String,
    /// Display number: origin-time order, else first-pick-time order, else
    /// creation order.
    pub number: usize,
    /// Origin time, else the first pick time.
    pub time: Option<f64>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub depth_km: Option<f64>,
    /// The origin's depth was held fixed ([`OriginView::depth_fixed`]).
    pub depth_fixed: bool,
    /// What decided the origin's depth ([`OriginView::depth_source`];
    /// `free` without an origin).
    pub depth_source: DepthSource,
    /// ML when measured, else the preferred magnitude.
    pub magnitude: Option<EventMagnitude>,
    pub quality: Option<String>,
    pub n_picks: usize,
    pub n_stations: usize,
    pub located: bool,
    pub unreliable: bool,
    pub origin_stale: bool,
    pub dirty: bool,
    pub edited: bool,
    /// The catalogue id when it came from the catalogue.
    pub reference: Option<String>,
    pub auto_id: Option<String>,
    pub path: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EventMagnitude {
    pub value: f64,
    #[serde(rename = "type")]
    pub mag_type: String,
    /// The method saturates: the magnitude is at least `value`
    /// ([`WsEvent::magnitude_flags`]).
    pub lower_bound: bool,
    /// Why the value may be inaccurate ([`warning_messages`]); empty (not
    /// sent) when none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<MessageView>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OriginView {
    pub time: Option<f64>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub depth_km: Option<f64>,
    /// The locator held the depth at `depth_km` (a regional location whose
    /// stations cannot resolve it): not a measured depth, and `erz_km` is
    /// meaningless.
    pub depth_fixed: bool,
    /// What decided the depth: `free` (solved), `depth_phases`, or for a
    /// held one `seismicity_prior` (the default-depth grid),
    /// `conventional` (33 km) or `user`.
    pub depth_source: DepthSource,
    pub rms: Option<f64>,
    pub erh_km: Option<f64>,
    pub erz_km: Option<f64>,
    pub gap_deg: Option<f64>,
    pub dmin_km: Option<f64>,
    pub quality: String,
    pub quality_fit: String,
    pub quality_geometry: String,
    pub n_stations: usize,
    pub n_p: usize,
    pub n_s: usize,
    pub velocity_model: String,
    pub unreliable: bool,
    pub arrivals: Vec<ArrivalView>,
    /// What the teleseismic depth-phase step found for this origin
    /// ([`DepthPhasesView`]); absent when it did not run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth_phases: Option<DepthPhasesView>,
}

/// The teleseismic depth-phase step's outcome for an origin whose depth
/// the arrival times could not resolve (`crate::service`'s depth-phase
/// step, [`qn_pipeline::depth_phase`]). Mirrors `DepthPhasesSummary` in
/// `client.ts`: `{n_stations, depth_km, uncertainty_km}` or `{reason}`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum DepthPhasesView {
    /// A depth was measured, and the origin relocated holding it.
    Resolved {
        /// The stations stacked.
        n_stations: usize,
        /// The measured depth, km.
        depth_km: f64,
        /// The depth's reported error, km: the stack's uncertainty and the
        /// systematic term combined, as the origin's `erz_km`.
        uncertainty_km: f64,
    },
    /// No depth was measured: the step's message, `深度相位：無法判定（…）`.
    Unresolved {
        /// Why, as the step said it.
        reason: MessageView,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ArrivalView {
    pub nslc: String,
    pub phase: Option<String>,
    pub distance_km: Option<f64>,
    pub azimuth: Option<f64>,
    pub residual: Option<f64>,
    pub weight: Option<f64>,
    pub used: bool,
    /// gdms-eq arrival location circle radius (`dist_km + residual / dtdd`), km.
    pub radius_km: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MagnitudeView {
    pub mag_type: String,
    pub value: Option<f64>,
    pub uncertainty: Option<f64>,
    pub n_used: usize,
    /// Deduplicated `NET.STA` codes of stations whose amplitude/duration was used.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stations: Vec<String>,
    /// The method saturates: the magnitude is at least `value`
    /// ([`WsEvent::magnitude_flags`]).
    pub lower_bound: bool,
    /// ML / ML* on a Taiwan scale for an epicentre outside Taiwan; Mj for
    /// an epicentre outside Japan.
    pub out_of_region: bool,
    /// Mj for a focus deeper than 60 km: Tsuboi's formula is for shallow
    /// events.
    pub deep_source: bool,
    /// Why `lower_bound` is set (`spectral_saturation`, `corner_below_band`,
    /// `pd_saturation`, `ml_saturation`, `mj_saturation`, `mb_saturation`,
    /// `mb_bb_saturation`, `ms_20_saturation`, `ms_bb_saturation`,
    /// `mwp_saturation`, `stress_drop_implausible`, `plateau_below_band`);
    /// `None` otherwise.
    pub bound_reason: Option<String>,
    /// Why the value may be inaccurate, apart from a lower bound: one
    /// sentence per reason ([`warning_messages`]); empty (not sent) when
    /// none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<MessageView>,
    /// The event's headline magnitude ([`WsEvent::summary_magnitude`]):
    /// exactly one row has it when any value is finite. The page shows
    /// this one and never chooses for itself.
    pub preferred: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct FocalPlaneView {
    pub strike: f64,
    pub dip: f64,
    pub rake: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CmtFitView {
    pub station: String,
    pub loc: String,
    pub dist_km: f64,
    pub az_deg: f64,
    pub shift_s: f64,
    pub window_from_s: f64,
    pub window_len_s: f64,
    /// Per-component correlation coefficient (`[N, E, Z]`).
    pub cc: [Option<f64>; 3],
    /// Downsampled observed displacement traces (`[N, E, Z]`).
    pub obs: [Option<Vec<f32>>; 3],
    /// Downsampled synthetic displacement traces (`[N, E, Z]`).
    pub syn: [Option<Vec<f32>>; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CmtView {
    pub lat: f64,
    pub lon: f64,
    pub depth_km: f64,
    pub shift_s: f64,
    pub mt: [f64; 6],
    pub m0: f64,
    pub mw: Option<f64>,
    pub dc: f64,
    pub plane1: FocalPlaneView,
    pub plane2: FocalPlaneView,
    pub vr: Option<f64>,
    pub n_sta: usize,
    pub n_comp: usize,
    pub gap_deg: Option<f64>,
    pub band_lo: f64,
    pub band_hi: f64,
    pub quality: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fits: Vec<CmtFitView>,
}

/// The W-phase moment tensor as the page shows it: the solution
/// ([`CmtView`]: `mw` is Mww, `depth_km` the centroid depth its depth
/// search chose, `shift_s` the centroid delay, `band_lo` and `band_hi` the
/// W passband, `n_sta` the stations used) and its misfit (the RMS residual
/// over the RMS data, 0–1), from the solution's `vr`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct WphaseView {
    #[serde(flatten)]
    pub solution: CmtView,
    pub misfit: Option<f64>,
}

fn wphase_view(sol: &CmtSolution) -> WphaseView {
    WphaseView {
        solution: cmt_view(sol),
        misfit: finite((1.0 - sol.vr).max(0.0).sqrt()),
    }
}

fn cmt_view(cmt: &CmtSolution) -> CmtView {
    let plane = |p: FocalPlane| FocalPlaneView {
        strike: p.strike,
        dip: p.dip,
        rake: p.rake,
    };
    let fits = cmt
        .fits
        .iter()
        .map(|ft| CmtFitView {
            station: ft.station.to_string(),
            loc: ft.loc.clone(),
            dist_km: ft.dist_km,
            az_deg: ft.az_deg,
            shift_s: ft.shift_s,
            window_from_s: ft.window_from_s,
            window_len_s: ft.window_len_s,
            cc: [
                ft.cc[0].and_then(finite),
                ft.cc[1].and_then(finite),
                ft.cc[2].and_then(finite),
            ],
            obs: ft.obs.clone(),
            syn: ft.syn.clone(),
        })
        .collect();
    CmtView {
        lat: cmt.lat,
        lon: cmt.lon,
        depth_km: cmt.depth_km,
        shift_s: cmt.shift_s,
        mt: cmt.mt,
        m0: cmt.m0,
        mw: finite(cmt.mw),
        dc: cmt.dc,
        plane1: plane(cmt.plane1),
        plane2: plane(cmt.plane2),
        vr: finite(cmt.vr),
        n_sta: cmt.n_sta,
        n_comp: cmt.n_comp,
        gap_deg: finite(cmt.gap_deg),
        band_lo: cmt.band_lo,
        band_hi: cmt.band_hi,
        quality: cmt.quality.to_string(),
        fits,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PrerequisiteView {
    pub locate: Option<MessageView>,
    pub autopick: Option<MessageView>,
    pub magnitudes: Option<MessageView>,
}

/// Whether 加入全球測站 can run for the current event, and whether the
/// locate section offers it. Mirrors `GlobalStationsView` in
/// `apps/desktop/src/engine/client.ts`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct GlobalStationsView {
    /// Why it cannot run now (a job runs, no origin, no FDSN station
    /// service, every station found already in the scope); `None` when it
    /// can.
    pub block: Option<MessageView>,
    /// The origin was located in a global travel-time table: the locate
    /// section offers 加入全球測站 beside its note.
    pub suggested: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct TableView {
    pub requested: usize,
    pub ready: usize,
    pub pending: usize,
    pub building: usize,
    pub failed: usize,
}

/// Picks and predicted arrivals attached to frame rows, keyed by `NET.STA`,
/// and the current origin seen from each station.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameOverlay {
    pub picks: Vec<(String, crate::frame::PickMark)>,
    pub arrivals: Arc<Vec<(String, ArrivalMark)>>,
    /// The current event's epicentre from every station the frames know the
    /// coordinates of ([`EventSession::set_frame_stations`]). Empty while
    /// the current event has no origin.
    pub bearings: Vec<(StationId, XyEvent)>,
}

impl FrameOverlay {
    /// The current event's epicentre seen from `station`, if both are known.
    pub fn bearing(&self, station: &StationId) -> Option<XyEvent> {
        self.bearings
            .iter()
            .find(|(id, _)| id == station)
            .map(|(_, bearing)| *bearing)
    }
}

/// What one auto-pick did, counted for its message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutoSummary {
    /// Events created or extended.
    pub events: usize,
    /// This run's picks that ended in an event.
    pub associated: usize,
    /// This run's picks left unassociated.
    pub unassociated: usize,
    /// The events created, by origin time.
    pub created: Vec<String>,
    /// The events whose magnitudes the run measured: each one it created or
    /// relocated.
    pub measured: Vec<String>,
}

/// An auto-pick's result: the workspace after its steps, and what they did.
#[derive(Clone, Debug)]
pub struct AutoOutcome {
    pub workspace: Workspace,
    pub summary: AutoSummary,
}

/// What a saved event file holds beside the event itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedState {
    pub reference: Option<Reference>,
    /// The event it was reviewed from; `None` in files without one.
    pub source: Option<EventSource>,
    pub scope: Option<Scope>,
    pub arrivals: Vec<(String, ArrivalMark)>,
    pub fallback_1d: bool,
    pub origin_stale: bool,
    pub magnitudes_stale: bool,
    /// The saturation and region flags measured with the magnitudes.
    pub magnitude_qualifiers: Vec<MagnitudeQualifier>,
}

#[derive(Clone, Debug, Default)]
pub struct EventSession {
    ws: Workspace,
    undo: Undo,
    scope: Option<Scope>,
    revision: u64,
    pending: Option<String>,
    progress: Option<ProgressView>,
    message: Option<MessageView>,
    saves: u32,
    save_failure: Option<MessageView>,
    rejected: Option<usize>,
    associated: Option<usize>,
    tables: TableView,
    /// Set while [`crate::EngineCommand::AutoPick`] is waiting on the store.
    pub autopick: bool,
    /// Set while a magnitude job (or the distant stations' picking) is
    /// waiting on the store.
    pub magnitudes_waiting: bool,
    /// The pending job is the magnitude run: shown as
    /// [`EventView::measuring`], and refusing nothing ([`Self::is_busy`]).
    measuring: bool,
    /// [`Self::overlay`] at this [`Self::revision`]: built on first use,
    /// dropped by every [`Self::touch`] and by new frame stations.
    overlay_cache: OnceLock<FrameOverlay>,
    /// Stations with coordinates, for [`FrameOverlay::bearings`].
    frame_stations: Vec<(StationId, f64, f64)>,
}

impl EventSession {
    /// Scope window, if there is a scope.
    pub fn window(&self) -> Option<(Epoch, Epoch)> {
        self.scope.as_ref().map(|scope| (scope.t0, scope.t1))
    }

    /// Scope channels. Empty without a scope.
    pub fn channels(&self) -> &[Nslc] {
        self.scope.as_ref().map_or(&[], |scope| &scope.channels)
    }

    pub fn scope(&self) -> Option<&Scope> {
        self.scope.as_ref()
    }

    pub fn workspace(&self) -> &Workspace {
        &self.ws
    }

    pub fn current_id(&self) -> &str {
        self.ws.current_id()
    }

    /// The current event's catalogue earthquake.
    pub fn reference(&self) -> Option<&Reference> {
        self.ws.current().reference.as_ref()
    }

    /// What was found against the current event's magnitudes when they were
    /// measured.
    pub(crate) fn magnitude_qualifiers(&self) -> &[MagnitudeQualifier] {
        &self.ws.current().magnitude_qualifiers
    }

    /// The current event with its picks, as locate, magnitudes, save and
    /// export use it.
    pub fn event(&self) -> Event {
        self.ws.core_event(self.ws.current_id()).unwrap_or_default()
    }

    /// Where the current event's next location starts: its association or
    /// automatic hypocentre, else its catalogue hypocentre.
    pub fn start(&self) -> Option<Hypocenter> {
        let current = self.ws.current();
        current
            .start
            .or_else(|| current.reference.as_ref().map(Reference::hypocenter))
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn is_dirty(&self) -> bool {
        self.ws.current().dirty
    }

    pub fn path(&self) -> Option<&str> {
        self.ws.current().path.as_deref()
    }

    /// The automatic event the current event was opened from.
    pub fn auto_id(&self) -> Option<&str> {
        self.ws.current().auto_id.as_deref()
    }

    /// The flags of the current event's magnitudes that have any
    /// ([`WsEvent::magnitude_flags`]), for the exports.
    pub fn magnitude_flags(&self) -> Vec<MagnitudeQualifier> {
        let current = self.ws.current();
        current
            .magnitudes
            .iter()
            .map(|mag| current.magnitude_flags(mag))
            .filter(MagnitudeQualifier::is_flagged)
            .collect()
    }

    /// What a save writes beside the current event.
    pub fn saved_state(&self) -> SavedState {
        let current = self.ws.current();
        SavedState {
            reference: current.reference.clone(),
            source: current.source.clone(),
            scope: self.scope.clone(),
            arrivals: current.arrivals.to_vec(),
            fallback_1d: current.fallback_1d,
            origin_stale: current.origin_stale,
            magnitudes_stale: current.magnitudes_stale,
            magnitude_qualifiers: current.magnitude_qualifiers.clone(),
        }
    }

    /// Adds an empty event and makes it current, dropping the left-behind
    /// event when it was already completely blank and had no picks.
    pub fn new_event(&mut self) -> String {
        self.add_current(WsEvent::default(), Vec::new())
    }

    /// Adds `template` with `picks` and makes it current, in one undo step,
    /// dropping the event left behind when it is blank and empty.
    fn add_current(&mut self, template: WsEvent, picks: Vec<Pick>) -> String {
        self.change(false, |ws| {
            let left = ws.current_id().to_string();
            let id = ws.add_with_picks(template, picks);
            ws.select(&id);
            ws.drop_if_blank(&left);
            id
        })
    }

    /// Makes event `id` current. `false` when there is no such event.
    pub fn select_event(&mut self, id: &str) -> bool {
        if !self.ws.select(id) {
            return false;
        }
        self.touch();
        true
    }

    /// Selects the first event `matches` accepts. `true` when there was one.
    fn select_existing(&mut self, matches: impl Fn(&WsEvent) -> bool) -> bool {
        match self.ws.find_event(matches) {
            Some(id) => self.select_event(&id),
            None => false,
        }
    }

    /// Adds a catalogue earthquake as the current event (named after the
    /// catalogue id, the next location starting at its hypocentre), or
    /// selects the event already loaded from it. Returns whether it was added.
    /// Adding drops the event left behind when it is blank and empty.
    pub fn add_reference(&mut self, reference: Reference) -> bool {
        let catalog_id = reference.catalog_id.clone();
        if self.select_existing(|e| {
            e.reference
                .as_ref()
                .is_some_and(|r| r.catalog_id == catalog_id)
        }) {
            return false;
        }
        let template = WsEvent {
            name: file_safe_id(&reference.catalog_id),
            start: Some(reference.hypocenter()),
            reference: Some(reference),
            edited: true,
            ..WsEvent::default()
        };
        self.add_current(template, Vec::new());
        true
    }

    /// Adds the event read from `path` as the current event, not dirty, or
    /// selects the event already opened from that file. Its picks get new
    /// ids unless an identical unassociated pick is there. Returns whether
    /// it was added. Adding drops the event left behind when it is blank and
    /// empty.
    pub fn add_opened(&mut self, event: Event, state: SavedState, path: String) -> bool {
        if self.select_existing(|e| e.path.as_deref() == Some(path.as_str())) {
            return false;
        }
        let located = event.origin.is_some();
        let measured = !event.magnitudes.is_empty();
        let template = WsEvent {
            name: event.id,
            comment: event.comment,
            start: state.reference.as_ref().map(Reference::hypocenter),
            reference: state.reference,
            source: state.source,
            arrivals: Arc::new(state.arrivals),
            fallback_1d: state.fallback_1d,
            origin_stale: state.origin_stale && located,
            magnitudes_stale: state.magnitudes_stale && measured,
            magnitude_qualifiers: if measured {
                state.magnitude_qualifiers
            } else {
                Vec::new()
            },
            origin: event.origin,
            magnitudes: event.magnitudes,
            cmt: event.cmt,
            wphase: event.wphase,
            detection: event.detection,
            path: Some(path),
            edited: true,
            ..WsEvent::default()
        };
        self.add_current(template, event.picks);
        true
    }

    /// Adds the automatic event `auto_id` (its picks, origin and
    /// magnitudes) as the current event: no path, not dirty, the next
    /// location starting at its hypocentre. Selects it instead when it is
    /// already in the workspace. Returns whether it was added. Adding drops
    /// the event left behind when it is blank and empty.
    pub fn add_auto(&mut self, auto_id: &str, event: Event) -> bool {
        if self.select_existing(|e| e.auto_id.as_deref() == Some(auto_id)) {
            return false;
        }
        let template = WsEvent {
            name: event.id,
            comment: event.comment,
            start: event.origin.as_ref().map(|origin| origin.hypo),
            origin: event.origin,
            magnitudes: event.magnitudes,
            cmt: event.cmt,
            wphase: event.wphase,
            detection: event.detection,
            auto_id: Some(auto_id.to_owned()),
            source: Some(EventSource::auto(auto_id)),
            edited: true,
            ..WsEvent::default()
        };
        self.add_current(template, event.picks);
        true
    }

    /// The current event was written to `path`. Clears its `dirty`; a
    /// saved event is edited.
    pub fn mark_saved(&mut self, path: String, message: MessageView) {
        let current = self.ws.current_mut();
        current.path = Some(path);
        current.dirty = false;
        current.edited = true;
        self.message = Some(message);
        self.touch();
    }

    /// Counts a `SaveEvents` as answered; `failure` says why an event could
    /// not be saved.
    pub fn answer_save(&mut self, failure: Option<MessageView>) {
        self.saves = self.saves.wrapping_add(1);
        if failure.is_some() {
            self.message.clone_from(&failure);
        }
        self.save_failure = failure;
        self.touch();
    }

    /// Gives an unnamed current event a name. Returns the name in use.
    pub fn ensure_id(&mut self, fallback: impl FnOnce() -> String) -> String {
        if self.ws.current().name.trim().is_empty() {
            self.ws.current_mut().name = file_safe_id(&fallback());
            self.touch();
        }
        self.ws.current().name.clone()
    }

    /// Replaces the scope. Returns whether it changed.
    pub fn set_scope(&mut self, scope: Option<Scope>) -> bool {
        if self.scope == scope {
            return false;
        }
        self.scope = scope;
        self.touch();
        true
    }

    /// A manual pick on `nslc` adds its instrument's streamed components and
    /// widens the window to the current event's `first pick − 60 s … last
    /// pick + 120 s`, never past `now`. The scope only grows. Returns
    /// whether it changed.
    pub fn grow_scope(&mut self, nslc: &Nslc, streams: &[Nslc], now: Epoch) -> bool {
        let times: Vec<f64> = self
            .ws
            .event_picks(self.ws.current_id())
            .map(|pick| pick.pick.time)
            .filter(|t| t.is_finite())
            .collect();
        let (Some(first), Some(last)) = (
            times.iter().copied().reduce(f64::min),
            times.iter().copied().reduce(f64::max),
        ) else {
            return false;
        };
        let want0 = first - SCOPE_PICK_PRE_S;
        let want1 = last + SCOPE_PICK_POST_S;
        let mut next = self.scope.clone().unwrap_or(Scope {
            t0: want0,
            t1: want1,
            channels: Vec::new(),
        });
        next.t0 = next.t0.min(want0);
        next.t1 = next.t1.max(want1);
        if now.is_finite() {
            if next.t0 < now {
                next.t1 = next.t1.min(now);
            } else {
                let view = crate::viewport::clamp_to_now(
                    crate::time_axis::TimeView {
                        t0: next.t0,
                        t1: next.t1,
                    },
                    now,
                );
                next.t0 = view.t0;
                next.t1 = view.t1;
            }
        }
        // Of the station's own streams: every pick placed or moved asks.
        let of_station = |s: &&Nslc| s.sta == nslc.sta;
        let streams: Vec<Nslc> = streams.iter().filter(of_station).cloned().collect();
        for channel in with_all_components(vec![nslc.clone()], &streams) {
            if !next.channels.contains(&channel) {
                next.channels.push(channel);
            }
        }
        self.set_scope(Some(next))
    }

    /// Automatic picks read for event `target` alone (the distant
    /// stations' P its origin predicts), in one undo step that does not
    /// mark the event edited: each replaces the event's automatic pick of
    /// its phase at its station, and is dropped where the event has a
    /// manual one. Returns how many joined; none without such an event.
    pub fn add_auto_picks(&mut self, target: &str, picks: Vec<Pick>) -> usize {
        if self.ws.event(target).is_none() {
            return 0;
        }
        self.change(false, |ws| {
            let mut added = 0;
            for pick in picks {
                if !pick.time.is_finite() {
                    continue;
                }
                let phase = pick.phase;
                let sta = pick.nslc.station_id();
                let same = |p: &WsPick| {
                    p.event_id.as_deref() == Some(target)
                        && p.pick.phase == phase
                        && p.pick.nslc.station_id() == sta
                };
                if ws
                    .picks()
                    .iter()
                    .any(|p| same(p) && p.pick.source == PickSource::Manual)
                {
                    continue;
                }
                ws.picks_mut().retain(|p| !same(p));
                ws.add_pick(pick, Some(target.to_string()));
                added += 1;
            }
            added
        })
    }

    /// A manual pick for the current event (see [`Workspace::place`]).
    pub fn place(&mut self, nslc: Nslc, phase: Phase, time: Epoch) -> EditResult {
        self.change(true, |ws| ws.place(nslc, phase, time))
    }

    pub fn move_pick(&mut self, id: &str, time: Epoch) -> EditResult {
        self.change(true, |ws| ws.move_pick(id, time))
    }

    pub fn set_phase(&mut self, id: &str, phase: Phase) -> EditResult {
        self.change(true, |ws| ws.set_phase(id, phase))
    }

    pub fn set_uncertainty(&mut self, id: &str, uncertainty: f64) -> EditResult {
        self.change(true, |ws| ws.set_uncertainty(id, uncertainty))
    }

    pub fn set_polarity(&mut self, id: &str, polarity: Polarity) -> EditResult {
        self.change(true, |ws| ws.set_polarity(id, polarity))
    }

    pub fn set_weight(&mut self, id: &str, weight: u8) -> EditResult {
        self.change(true, |ws| ws.set_weight(id, weight))
    }

    pub fn delete_pick(&mut self, id: &str) -> EditResult {
        self.change(true, |ws| ws.delete_pick(id))
    }

    /// Moves pick `id` into the current event (see [`Workspace::associate`]).
    pub fn associate_pick(&mut self, id: &str) -> EditResult {
        self.change(true, |ws| ws.associate(id))
    }

    pub fn unassociate_pick(&mut self, id: &str) -> EditResult {
        self.change(true, |ws| ws.unassociate(id))
    }

    /// Removes event `id` (see [`Workspace::remove_event`]). `false` when
    /// there is no such event.
    pub fn remove_event(&mut self, id: &str, keep_picks: bool) -> bool {
        self.change(true, |ws| ws.remove_event(id, keep_picks))
    }

    /// Removes every pick and event; a new empty event is current.
    pub fn clear_workspace(&mut self) {
        self.change(false, Workspace::clear);
    }

    pub fn undo(&mut self) -> bool {
        self.swap_history(true)
    }

    pub fn redo(&mut self) -> bool {
        self.swap_history(false)
    }

    /// `true` the first time the wait is announced.
    pub fn mark_loading(&mut self) -> bool {
        let changed = self.pending.as_deref() != Some("loading");
        self.pending = Some("loading".into());
        // The magnitude run waits without a word: the event's message stays.
        if !self.measuring {
            self.message = Some(MessageView::new("event.loading"));
        }
        self.touch();
        changed
    }

    /// A job starts. The "loading this window" note it may have shown while
    /// waiting no longer describes what the engine is doing, so it goes.
    pub fn mark_pending(&mut self, job: &str) {
        self.measuring = false;
        self.pending = Some(job.into());
        self.drop_loading_note();
        self.touch();
    }

    fn drop_loading_note(&mut self) {
        self.message.take_if(|note| note.key == "event.loading");
    }

    /// Stage and count. The per-station rows stay while the stage stays the
    /// same and are dropped when it changes.
    pub fn set_progress(&mut self, stage: impl Into<String>, done: u32, total: u32) {
        let stage = stage.into();
        let rows = match self.progress.take() {
            Some(progress) if progress.stage == stage => progress.rows,
            _ => Vec::new(),
        };
        self.progress = Some(ProgressView {
            stage,
            done,
            total,
            rows,
        });
        self.touch();
    }

    /// One `waiting` row per scope station (`NET.STA`, sorted), replacing any
    /// rows. Without a running stage there is nothing to attach them to.
    pub fn start_rows(&mut self) {
        let stations: BTreeSet<String> = self
            .channels()
            .iter()
            .map(|nslc| nslc.station_id().to_string())
            .collect();
        let Some(progress) = self.progress.as_mut() else {
            return;
        };
        progress.rows = stations
            .into_iter()
            .map(|station| ProgressRow {
                station,
                state: RowState::Waiting,
                t: None,
                error: None,
            })
            .collect();
        self.touch();
    }

    /// Applies one worker report to its station's row. Returns whether the
    /// progress changed.
    ///
    /// A row only moves forward: `waiting` → `running` → `done` or `failed`,
    /// and a finished row ignores later reports. `t` only grows and is kept
    /// inside the scope window. A station without a row (not expected: the
    /// picker only reads scope channels) gets one. Without rows (another
    /// stage, or no job) nothing changes.
    ///
    /// `Done` and `Failed` also count one finished instrument in `done` (up
    /// to `total`). The row and the count change in this one call, so no
    /// notice can show them apart; the workers' own counts, sent from other
    /// threads, can arrive in any order and are not used while rows exist.
    /// The count is per instrument, like `total`: auto-pick picks one
    /// instrument per station, and should a station ever have two, the
    /// second still counts while its row stays as the first left it.
    pub fn update_row(&mut self, station: &str, update: RowUpdate) -> bool {
        let window = self.window();
        let Some(progress) = self.progress.as_mut().filter(|p| !p.rows.is_empty()) else {
            return false;
        };
        let finishes = matches!(update, RowUpdate::Done | RowUpdate::Failed(_));
        if finishes {
            let done = progress.done.saturating_add(1);
            progress.done = if progress.total > 0 {
                done.min(progress.total)
            } else {
                done
            };
        }
        let index = match progress.rows.iter().position(|row| row.station == station) {
            Some(index) => index,
            None => {
                progress.rows.push(ProgressRow {
                    station: station.to_string(),
                    state: RowState::Waiting,
                    t: None,
                    error: None,
                });
                progress.rows.len() - 1
            }
        };
        let row = &mut progress.rows[index];
        if matches!(row.state, RowState::Done | RowState::Failed) {
            if finishes {
                self.touch();
            }
            return finishes;
        }
        let before = row.clone();
        match update {
            RowUpdate::Started => row.state = RowState::Running,
            RowUpdate::ReadTo(t) if t.is_finite() => {
                let t = match window {
                    Some((t0, t1)) => t.clamp(t0, t1.max(t0)),
                    None => t,
                };
                row.state = RowState::Running;
                row.t = Some(row.t.map_or(t, |old| old.max(t)));
            }
            RowUpdate::ReadTo(_) => {}
            RowUpdate::Done => row.state = RowState::Done,
            RowUpdate::Failed(error) => {
                row.state = RowState::Failed;
                row.error = Some(error);
            }
        }
        let changed = finishes || *row != before;
        if changed {
            self.touch();
        }
        changed
    }

    pub fn progress(&self) -> Option<&ProgressView> {
        self.progress.as_ref()
    }

    /// A job is waiting on data or running. Edits and further jobs are
    /// refused; not while the magnitude run is the job ([`Self::measuring`]).
    pub fn is_busy(&self) -> bool {
        self.pending.is_some() && !self.measuring
    }

    /// The magnitude run starts: what it waits for and measures is shown
    /// as [`EventView::measuring`], and nothing is refused meanwhile.
    pub fn start_measuring(&mut self) {
        self.measuring = true;
        self.pending = None;
        self.progress = None;
        self.touch();
    }

    /// The magnitude run reads its data and measures.
    pub fn mark_measuring(&mut self) {
        self.measuring = true;
        self.pending = Some("magnitudes".into());
        self.touch();
    }

    /// Whether the magnitude run waits or measures.
    pub fn measuring(&self) -> bool {
        self.measuring
    }

    /// Drops the running-job flags without touching picks or the origin.
    pub fn stop_running(&mut self) {
        self.autopick = false;
        self.magnitudes_waiting = false;
        self.measuring = false;
        self.pending = None;
        self.progress = None;
        self.touch();
    }

    /// A job that waited for data ends without running ([`Self::stop_running`]):
    /// the "loading this window" note it showed while waiting goes too.
    pub fn stop_waiting(&mut self) {
        self.drop_loading_note();
        self.stop_running();
    }

    /// The job was cancelled. Picks and the origin stay as they were.
    pub fn finish_cancelled(&mut self) {
        self.stop_running();
        self.message = Some(MessageView::new("event.cancelled"));
    }

    /// The message shown with the event, if any.
    pub fn message(&self) -> Option<&MessageView> {
        self.message.as_ref()
    }

    pub fn set_message(&mut self, message: MessageView) {
        self.message = Some(message);
        self.touch();
    }

    /// Replaces any current message. The previous one is not kept.
    pub fn note(&mut self, text: MessageView) {
        self.set_message(text);
    }

    pub fn fail(&mut self, message: MessageView) {
        self.stop_running();
        self.message = Some(message);
    }

    pub fn set_tables(&mut self, tables: TableView) {
        if self.tables != tables {
            self.tables = tables;
            self.touch();
        }
    }

    pub fn tables_changed(&mut self, tables: TableView) -> bool {
        if self.tables == tables {
            return false;
        }
        self.set_tables(tables);
        true
    }

    pub fn locate_block(&self) -> Option<MessageView> {
        self.prerequisites().locate
    }

    pub fn magnitude_block(&self) -> Option<MessageView> {
        self.prerequisites().magnitudes
    }

    /// An auto-pick's result replaces the workspace in one undo step. An
    /// event saved while it ran keeps its file, and is clean when the result
    /// left it as it was.
    ///
    /// The message always says what happened: how many events were created
    /// or extended and how many of this run's picks were associated and left
    /// unassociated (`event.auto_result`), or that no earthquake was found
    /// (`event.no_earthquake`, `rejected` = the unassociated picks), and
    /// which scope channels had no data (`missing`, the `_missing` keys with
    /// `channels`) when there were any.
    pub fn apply_auto(&mut self, outcome: AutoOutcome, missing: &[Nslc]) {
        self.autopick = false;
        self.measuring = false;
        self.pending = None;
        self.progress = None;
        let AutoOutcome {
            mut workspace,
            summary,
        } = outcome;
        adopt_history(&mut workspace, &self.ws, false);
        self.rejected = Some(summary.unassociated);
        self.associated = Some(summary.events);
        self.message = Some(auto_message(&summary, missing));
        if !workspace.same_content(&self.ws) {
            let before = std::mem::replace(&mut self.ws, workspace);
            self.undo.record(before);
        }
        self.touch();
    }

    /// A new location of event `target` (the event the job started on).
    /// Clears its `origin_stale`; magnitudes it has are now stale.
    pub fn set_origin_for(
        &mut self,
        target: &str,
        origin: Origin,
        arrivals: Vec<(String, ArrivalMark)>,
        fallback_1d: bool,
    ) {
        self.measuring = false;
        self.pending = None;
        self.progress = None;
        if let Some(event) = self.ws.event_mut(target) {
            event.fallback_1d = fallback_1d;
            event.arrivals = Arc::new(arrivals);
            event.origin = Some(origin);
            // The depth-phase step's outcome described the origin replaced.
            event.depth_phases = None;
            event.origin_stale = false;
            if !event.magnitudes.is_empty() {
                event.magnitudes_stale = true;
            }
            event.dirty = true;
        }
        self.message = fallback_1d.then(|| MessageView::new("event.fallback_1d"));
        self.touch();
    }

    /// Applies a new location together with any magnitudes/CMT computed in the
    /// same locate pass. If no magnitudes could be computed (e.g. no waveforms
    /// available), preserves any prior stale flag and never clobbers `fallback_1d`.
    pub fn set_origin_and_magnitudes_for(
        &mut self,
        target: &str,
        origin: Origin,
        arrivals: Vec<(String, ArrivalMark)>,
        fallback_1d: bool,
        outcome: MagnitudeOutcome,
    ) {
        self.set_origin_for(target, origin, arrivals, fallback_1d);
        if (!outcome.magnitudes.is_empty()
            || !outcome.diagnostics.is_empty()
            || outcome.cmt.is_some())
            && let Some(event) = self.ws.event_mut(target)
        {
            take_measurement(event, outcome);
        }
    }

    /// The depth-phase step's outcome for event `target`'s origin
    /// ([`DepthPhasesView`]); `None` when the step did not run for it. The
    /// origin is not changed, nor the event made dirty: the outcome follows
    /// from the origin, the picks and the records.
    pub fn set_depth_phases_for(&mut self, target: &str, outcome: Option<DepthPhasesView>) {
        let Some(event) = self.ws.event_mut(target) else {
            return;
        };
        if event.depth_phases != outcome {
            event.depth_phases = outcome;
            self.touch();
        }
    }

    /// [`Self::set_origin_for`] the current event.
    pub fn set_origin(
        &mut self,
        origin: Origin,
        arrivals: Vec<(String, ArrivalMark)>,
        fallback_1d: bool,
    ) {
        let target = self.ws.current_id().to_string();
        self.set_origin_for(&target, origin, arrivals, fallback_1d);
    }

    /// New magnitudes of event `target`. Clears its `magnitudes_stale`.
    pub fn set_magnitudes_for(&mut self, target: &str, magnitudes: Vec<Magnitude>) {
        self.set_magnitudes_and_cmt_for(
            target,
            MagnitudeOutcome {
                magnitudes,
                ..MagnitudeOutcome::default()
            },
        );
    }

    /// Everything a magnitude job measured for event `target`: magnitudes,
    /// diagnostics, flags, CMT and W-phase tensor. Clears its `magnitudes_stale`. The event
    /// becomes dirty only when that changes what it held: the magnitudes
    /// are measured again whenever their inputs change, so an event opened
    /// and measured to the same values stays as saved.
    pub fn set_magnitudes_and_cmt_for(&mut self, target: &str, outcome: MagnitudeOutcome) {
        self.magnitudes_waiting = false;
        self.measuring = false;
        self.pending = None;
        self.progress = None;
        if outcome.magnitudes.is_empty() {
            self.message = Some(MessageView::new("event.no_magnitude"));
        } else {
            self.message = None;
        }
        if let Some(event) = self.ws.event_mut(target) {
            let changed = event.magnitudes_stale || !same_measurement(event, &outcome);
            take_measurement(event, outcome);
            if changed {
                event.dirty = true;
            }
        }
        self.touch();
    }

    /// [`Self::set_magnitudes_for`] the current event.
    pub fn set_magnitudes(&mut self, magnitudes: Vec<Magnitude>) {
        let target = self.ws.current_id().to_string();
        self.set_magnitudes_for(&target, magnitudes);
    }

    pub fn view(&self) -> EventView {
        let ws = &self.ws;
        let current = ws.current();
        let current_id = current.id.as_str();
        let by_event = ws.picks_by_event();
        let picks_of = |id: &str| by_event.get(id).map_or(&[][..], Vec::as_slice);
        let current_picks = picks_of(current_id);
        let prerequisites = self.prerequisites_for(current_picks);
        let global_stations = GlobalStationsView {
            block: prerequisites.magnitudes.clone(),
            suggested: current
                .origin
                .as_ref()
                .is_some_and(qn_pipeline::magnitude::located_globally),
        };
        EventView {
            revision: self.revision,
            dirty: current.dirty,
            path: current.path.clone(),
            auto_id: current.auto_id.clone(),
            scope: self.scope.as_ref().map(|scope| ScopeView {
                t0: scope.t0,
                t1: scope.t1,
                channels: scope.channels.iter().map(ToString::to_string).collect(),
            }),
            reference: current.reference.clone(),
            origin_stale: current.origin_stale,
            magnitudes_stale: current.magnitudes_stale,
            picks: current_picks.iter().copied().map(pick_item).collect(),
            other_picks: ws
                .picks()
                .iter()
                .filter(|pick| pick.event_id.as_deref() != Some(current_id))
                .map(pick_item)
                .collect(),
            events: ws
                .ordered_by(&by_event)
                .into_iter()
                .enumerate()
                .map(|(index, event)| workspace_event(event, index + 1, picks_of(&event.id)))
                .collect(),
            current_id: current_id.to_string(),
            unassociated: ws.unassociated(),
            origin: current
                .origin
                .as_ref()
                .map(|origin| origin_view(origin, current.depth_phases.as_ref())),
            magnitudes: magnitude_views(current),
            magnitude_diagnostics: current.magnitude_diagnostics.clone(),
            cmt: current.cmt.as_ref().map(cmt_view),
            wphase: current.wphase.as_ref().map(wphase_view),
            prerequisites,
            global_stations,
            pending: self.pending.clone().filter(|_| !self.measuring),
            progress: self.progress.clone().filter(|_| !self.measuring),
            measuring: self.measuring.then(|| {
                self.progress.clone().unwrap_or_else(|| ProgressView {
                    stage: self.pending.clone().unwrap_or_else(|| "loading".into()),
                    done: 0,
                    total: 0,
                    rows: Vec::new(),
                })
            }),
            message: self.message.clone(),
            saves: self.saves,
            save_failure: self.save_failure.clone(),
            rejected: self.rejected,
            associated: self.associated,
            tables: self.tables,
            fallback_1d: current.fallback_1d,
        }
    }

    /// The current event's picks and predicted arrivals, for the frames.
    pub fn overlay(&self) -> FrameOverlay {
        let current = self.ws.current();
        FrameOverlay {
            picks: self
                .ws
                .event_picks(&current.id)
                .map(|pick| {
                    let pick = &pick.pick;
                    (
                        pick.nslc.station_id().to_string(),
                        crate::frame::PickMark {
                            phase: pick.phase.to_string(),
                            time: pick.time,
                            polarity: polarity_name(pick.polarity).into(),
                            weight: pick.weight,
                        },
                    )
                })
                .collect(),
            arrivals: current.arrivals.clone(),
            bearings: current
                .origin
                .as_ref()
                .map(|origin| station_bearings(&origin.hypo, &self.frame_stations))
                .unwrap_or_default(),
        }
    }

    /// The stations whose view of the current epicentre the frames carry
    /// ([`FrameOverlay::bearings`]); those without finite coordinates are
    /// left out. The frames call it on every tick: the same stations again
    /// change nothing.
    pub fn set_frame_stations(&mut self, stations: &[Station]) {
        let located = || stations.iter().filter(|st| crate::stations::is_located(st));
        let same = located().count() == self.frame_stations.len()
            && located()
                .zip(&self.frame_stations)
                .all(|(st, (id, lat, lon))| st.id == *id && st.lat == *lat && st.lon == *lon);
        if same {
            return;
        }
        self.frame_stations = located()
            .map(|st| (st.id.clone(), st.lat, st.lon))
            .collect();
        self.overlay_cache.take();
    }

    /// [`Self::overlay`], built once per revision. The frames ask for it on
    /// every tick; it changes only with the current event's picks or
    /// arrivals, or which event is current, and each such change touches.
    pub fn frame_overlay(&self) -> &FrameOverlay {
        self.overlay_cache.get_or_init(|| self.overlay())
    }

    fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.overlay_cache.take();
    }

    fn prerequisites(&self) -> PrerequisiteView {
        let picks: Vec<&WsPick> = self.ws.event_picks(self.ws.current_id()).collect();
        self.prerequisites_for(&picks)
    }

    /// What blocks locate, auto-pick and magnitudes, given the current
    /// event's picks.
    fn prerequisites_for(&self, picks: &[&WsPick]) -> PrerequisiteView {
        if self.is_busy() {
            let busy = Some(MessageView::new("event.busy"));
            return PrerequisiteView {
                locate: busy.clone(),
                autopick: busy.clone(),
                magnitudes: busy,
            };
        }
        let current = self.ws.current();
        let stations: BTreeSet<StationId> = picks
            .iter()
            .map(|pick| pick.pick.nslc.station_id())
            .collect();
        let locate = if picks.len() >= 4 && stations.len() >= 3 {
            None
        } else {
            Some(
                MessageView::new("event.need_picks")
                    .arg("picks", picks.len())
                    .arg("stations", stations.len()),
            )
        };
        let magnitudes = current
            .origin
            .is_none()
            .then(|| MessageView::new("event.locate_first"));
        PrerequisiteView {
            locate,
            autopick: None,
            magnitudes,
        }
    }

    /// Applies a workspace change as one undo step. Events present before
    /// whose picks changed keep their origin and magnitudes, marked stale,
    /// and become dirty; with `edit` (a user's edit) also edited.
    fn change<R>(&mut self, edit: bool, f: impl FnOnce(&mut Workspace) -> R) -> R {
        let before = self.ws.clone();
        let out = f(&mut self.ws);
        if self.ws.same_content(&before) {
            return out;
        }
        mark_touched(&mut self.ws, &before, edit);
        self.undo.record(before);
        self.touch();
        out
    }

    fn swap_history(&mut self, undo: bool) -> bool {
        let Some(mut snapshot) = self.undo.take(undo) else {
            return false;
        };
        snapshot.adopt_counters(&self.ws);
        adopt_history(&mut snapshot, &self.ws, true);
        let live = std::mem::replace(&mut self.ws, snapshot);
        self.undo.keep(undo, live);
        self.touch();
        true
    }
}

/// Marks the events of `before` whose picks differ in `ws`. One already
/// marked is not written, so the undo steps go on sharing the event list.
fn mark_touched(ws: &mut Workspace, before: &Workspace, edit: bool) {
    let marked = |event: &WsEvent| {
        event.dirty
            && (event.edited || !edit)
            && (event.origin_stale || event.origin.is_none())
            && (event.magnitudes_stale || event.magnitudes.is_empty())
    };
    let changed: Vec<String> = {
        let old = before.picks_by_event();
        let new = ws.picks_by_event();
        ws.events()
            .iter()
            .filter(|event| !marked(event) && before.event(&event.id).is_some())
            .filter(|event| old.get(event.id.as_str()) != new.get(event.id.as_str()))
            .map(|event| event.id.clone())
            .collect()
    };
    for id in changed {
        if let Some(event) = ws.event_mut(&id) {
            if event.origin.is_some() {
                event.origin_stale = true;
            }
            if !event.magnitudes.is_empty() {
                event.magnitudes_stale = true;
            }
            event.dirty = true;
            if edit {
                event.edited = true;
            }
        }
    }
}

/// Before `ws`, made from an earlier state, takes the place of `live`: an
/// event that is the same as in `live` keeps its `dirty`, and the file it
/// was saved to since stays its file, with the name it was given for it (a
/// saved event stays edited). A changed event is dirty after an undo or redo
/// (`restored`); a job's result says itself whether it is.
fn adopt_history(ws: &mut Workspace, live: &Workspace, restored: bool) {
    let unnamed: Vec<(String, String)> = ws
        .events()
        .iter()
        .filter(|event| event.name.is_empty())
        .filter_map(|event| Some((event.id.clone(), live.event(&event.id)?.name.clone())))
        .filter(|(_, name)| !name.is_empty())
        .collect();
    for (id, name) in unnamed {
        if let Some(event) = ws.event_mut(&id) {
            event.name = name;
        }
    }
    let plain = |event: &WsEvent| WsEvent {
        dirty: false,
        path: None,
        edited: false,
        ..event.clone()
    };
    let updates: Vec<(String, Option<String>, bool, bool)> = {
        let live_picks = live.picks_by_event();
        let restored_picks = ws.picks_by_event();
        ws.events()
            .iter()
            .map(|event| match live.event(&event.id) {
                Some(old) => {
                    let same = same_event(&plain(event), &plain(old))
                        && live_picks.get(event.id.as_str())
                            == restored_picks.get(event.id.as_str());
                    (
                        event.id.clone(),
                        old.path.clone().or_else(|| event.path.clone()),
                        if same {
                            old.dirty
                        } else {
                            restored || event.dirty
                        },
                        old.path.is_some(),
                    )
                }
                None => (event.id.clone(), event.path.clone(), event.dirty, false),
            })
            .collect()
    };
    for (id, path, dirty, saved) in updates {
        // Written only when it differs, to keep sharing the event list.
        let differs = ws.event(&id).is_some_and(|event| {
            event.path != path || event.dirty != dirty || (saved && !event.edited)
        });
        if differs && let Some(event) = ws.event_mut(&id) {
            event.path = path;
            event.dirty = dirty;
            event.edited |= saved;
        }
    }
}

fn auto_message(summary: &AutoSummary, missing: &[Nslc]) -> MessageView {
    let channels: Vec<String> = missing.iter().map(ToString::to_string).collect();
    let (message, missing_key) = if summary.events > 0 {
        (
            MessageView::new("event.auto_result")
                .arg("events", summary.events)
                .arg("associated", summary.associated)
                .arg("unassociated", summary.unassociated),
            "event.auto_result_missing",
        )
    } else {
        (
            MessageView::new("event.no_earthquake").arg("rejected", summary.unassociated),
            "event.no_earthquake_missing",
        )
    };
    if channels.is_empty() {
        message
    } else {
        MessageView {
            key: missing_key.into(),
            ..message
        }
        .arg("channels", channels.join(", "))
    }
}

fn pick_item(entry: &WsPick) -> PickItem {
    pick_view(entry.id.clone(), entry.event_id.clone(), &entry.pick)
}

/// `pick` as the page shows it, with its id and event.
fn pick_view(id: String, event_id: Option<String>, pick: &Pick) -> PickItem {
    PickItem {
        id,
        event_id,
        nslc: pick.nslc.to_string(),
        phase: pick.phase.to_string(),
        time: pick.time,
        uncertainty: finite(pick.uncertainty),
        weight: pick.weight,
        polarity: polarity_name(pick.polarity).into(),
        source: source_name(&pick.source).into(),
        method: method_name(&pick.source),
        probability: pick
            .probability
            .map(f64::from)
            .filter(|value| value.is_finite()),
    }
}

/// The magnitude rows of `event`, its headline marked
/// ([`WsEvent::summary_magnitude`]), each with its flags.
fn magnitude_views(event: &WsEvent) -> Vec<MagnitudeView> {
    let headline = event.summary_magnitude();
    event
        .magnitudes
        .iter()
        .map(|mag| {
            let preferred = headline.is_some_and(|h| std::ptr::eq(h, mag));
            let mut stations: Vec<String> = mag
                .station_magnitudes
                .iter()
                .filter(|sm| sm.used)
                .map(|sm| sm.station.to_string())
                .collect();
            stations.sort();
            stations.dedup();
            let flags = event.magnitude_flags(mag);
            MagnitudeView {
                mag_type: mag.mag_type.to_string(),
                value: finite(mag.value),
                uncertainty: finite(mag.uncertainty),
                n_used: mag.n_used(),
                stations,
                lower_bound: flags.lower_bound,
                out_of_region: flags.out_of_region,
                deep_source: flags.deep_source,
                bound_reason: flags.bound_reason.map(|r| r.code().to_string()),
                warnings: warning_messages(&flags),
                preferred,
            }
        })
        .collect()
}

/// The parts of an [`EventView`] that describe one event, for an event
/// outside the workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct DetachedView {
    pub origin: Option<OriginView>,
    /// Its picks, ids `p1`, `p2`, … in the event's order.
    pub picks: Vec<PickItem>,
    pub magnitudes: Vec<MagnitudeView>,
    pub cmt: Option<CmtView>,
}

/// `event` (an automatic event, …) as the desk's view would show it once
/// opened ([`EventSession::add_auto`]: no measured qualifiers, so the flags
/// and the headline follow from the values and the hypocentre), without
/// adding it to any workspace.
pub fn detached_view(event: &Event) -> DetachedView {
    let ws_event = WsEvent {
        origin: event.origin.clone(),
        magnitudes: event.magnitudes.clone(),
        ..WsEvent::default()
    };
    DetachedView {
        origin: ws_event.origin.as_ref().map(|o| origin_view(o, None)),
        picks: event
            .picks
            .iter()
            .enumerate()
            .map(|(i, pick)| pick_view(format!("p{}", i + 1), Some(event.id.clone()), pick))
            .collect(),
        magnitudes: magnitude_views(&ws_event),
        cmt: event.cmt.as_ref().map(cmt_view),
    }
}

/// Event `event` at display position `number`, with its picks `picks`
/// (workspace order).
fn workspace_event(event: &WsEvent, number: usize, picks: &[&WsPick]) -> WorkspaceEvent {
    let stations: BTreeSet<StationId> = picks
        .iter()
        .map(|pick| pick.pick.nslc.station_id())
        .collect();
    let origin = event.origin.as_ref();
    WorkspaceEvent {
        id: event.id.clone(),
        number,
        time: Workspace::time_of(event, picks.iter().copied()),
        lat: origin.and_then(|o| finite(o.hypo.lat)),
        lon: origin.and_then(|o| finite(o.hypo.lon)),
        depth_km: origin.and_then(|o| finite(o.hypo.depth_km)),
        depth_fixed: origin.is_some_and(|o| o.depth_fixed),
        depth_source: origin.map_or(DepthSource::Free, |o| o.depth_source),
        magnitude: event.summary_magnitude().map(|mag| {
            let flags = event.magnitude_flags(mag);
            EventMagnitude {
                value: mag.value,
                mag_type: mag.mag_type.to_string(),
                lower_bound: flags.lower_bound,
                warnings: warning_messages(&flags),
            }
        }),
        quality: origin
            .map(|o| letter(o.quality))
            .filter(|quality| !quality.is_empty()),
        n_picks: picks.len(),
        n_stations: stations.len(),
        located: origin.is_some(),
        unreliable: origin.is_some_and(origin_unreliable),
        origin_stale: event.origin_stale,
        dirty: event.dirty,
        edited: event.edited,
        reference: event.reference.as_ref().map(|r| r.catalog_id.clone()),
        auto_id: event.auto_id.clone(),
        path: event.path.clone(),
    }
}

/// Letters, digits, `_` and `-` only, at most 64 characters, so the id
/// can be part of a file name.
pub fn file_safe_id(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    cleaned.trim_matches('_').to_string()
}

fn origin_view(origin: &Origin, depth_phases: Option<&DepthPhasesView>) -> OriginView {
    OriginView {
        time: finite(origin.hypo.time),
        lat: finite(origin.hypo.lat),
        lon: finite(origin.hypo.lon),
        depth_km: finite(origin.hypo.depth_km),
        depth_fixed: origin.depth_fixed,
        depth_source: origin.depth_source,
        rms: finite(origin.rms),
        erh_km: finite(origin.erh_km),
        erz_km: finite(origin.erz_km),
        gap_deg: finite(origin.gap_deg),
        dmin_km: finite(origin.dmin_km),
        quality: letter(origin.quality),
        quality_fit: letter(origin.quality_fit),
        quality_geometry: letter(origin.quality_geometry),
        n_stations: origin.n_stations,
        n_p: origin.n_p,
        n_s: origin.n_s,
        velocity_model: origin.velocity_model.clone(),
        unreliable: origin_unreliable(origin),
        arrivals: origin
            .arrivals
            .iter()
            .map(|arrival| ArrivalView {
                nslc: arrival.nslc.to_string(),
                phase: arrival.phase.map(|phase| phase.to_string()),
                distance_km: finite(arrival.distance_km),
                azimuth: finite(arrival.azimuth),
                residual: finite(arrival.residual),
                weight: finite(arrival.weight),
                used: arrival.used,
                radius_km: None,
            })
            .collect(),
        depth_phases: depth_phases.cloned(),
    }
}

fn letter(quality: char) -> String {
    if matches!(quality, 'A'..='D') {
        quality.to_string()
    } else {
        String::new()
    }
}

/// Puts everything a magnitude job measured into `event`.
fn take_measurement(event: &mut WsEvent, outcome: MagnitudeOutcome) {
    event.magnitudes = outcome.magnitudes;
    event.magnitude_diagnostics = outcome.diagnostics;
    event.magnitude_qualifiers = outcome.qualifiers;
    event.cmt = outcome.cmt;
    event.wphase = outcome.wphase;
    event.magnitudes_stale = false;
}

/// Whether `outcome` is what `event` holds already: its magnitudes,
/// diagnostics, flags, CMT and W-phase tensor. Compared as `Debug` text, so
/// a NaN (an uncertainty not measured) equals itself.
fn same_measurement(event: &WsEvent, outcome: &MagnitudeOutcome) -> bool {
    let held = (
        &event.magnitudes,
        &event.magnitude_diagnostics,
        &event.magnitude_qualifiers,
        &event.cmt,
        &event.wphase,
    );
    let measured = (
        &outcome.magnitudes,
        &outcome.diagnostics,
        &outcome.qualifiers,
        &outcome.cmt,
        &outcome.wphase,
    );
    format!("{held:?}") == format!("{measured:?}")
}

/// Channels named in a "no data" message, in order.
pub fn missing_message(channels: &[Nslc]) -> MessageView {
    let names: Vec<String> = channels.iter().map(ToString::to_string).collect();
    MessageView::new("event.no_data").arg("channels", names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{MagType, Pick, StationMagnitude};

    fn nslc(sta: &str) -> Nslc {
        Nslc::new("TW", sta, "", "BHZ")
    }

    fn located(rms: f64) -> Origin {
        Origin {
            rms,
            erh_km: 1.0,
            erz_km: 2.0,
            quality: 'A',
            ..Origin::default()
        }
    }

    fn magnitude(value: f64) -> Magnitude {
        Magnitude {
            mag_type: MagType::ML,
            value,
            uncertainty: 0.1,
            station_magnitudes: Vec::<StationMagnitude>::new(),
        }
    }

    fn arrival(time: f64) -> Vec<(String, ArrivalMark)> {
        vec![(
            "TW.NACB".into(),
            ArrivalMark {
                phase: "P".into(),
                time,
            },
        )]
    }

    fn fill(held: bool, pending: bool) -> ChannelFill {
        ChannelFill { held, pending }
    }

    #[test]
    fn loading_is_not_reported_as_missing_data() {
        let channels = vec![nslc("NACB"), nslc("SSLB")];
        let report = classify_window(&channels, |n| fill(false, n.sta == "NACB"));
        assert_eq!(report, WindowData::Loading);
        let settled = classify_window(&channels, |_| fill(false, false));
        assert_eq!(settled, WindowData::Missing(channels));
    }

    #[test]
    fn a_held_channel_is_ready_and_names_the_gaps() {
        let channels = vec![nslc("NACB"), nslc("SSLB")];
        let report = classify_window(&channels, |n| fill(n.sta == "NACB", false));
        assert_eq!(
            report,
            WindowData::Ready {
                missing: vec![nslc("SSLB")]
            }
        );
    }

    /// Regression: a channel holding one archive chunk while the next is still
    /// in flight used to count as ready, so auto-pick ran on half the window.
    #[test]
    fn a_partly_held_channel_still_owed_data_keeps_the_window_loading() {
        let channels = vec![nslc("NACB"), nslc("SSLB")];
        let report = classify_window(&channels, |n| fill(true, n.sta == "SSLB"));
        assert_eq!(report, WindowData::Loading);
        assert_eq!(settled_count(&channels, |n| fill(true, n.sta == "SSLB")), 1);
        assert_eq!(settled_count(&channels, |_| fill(true, false)), 2);
        assert_eq!(settled_count(&channels, |_| fill(false, false)), 2);
        assert_eq!(settled_count(&channels, |_| fill(true, true)), 0);
    }

    #[test]
    fn unreliable_covers_rms_and_undetermined_errors() {
        let mut origin = located(0.2);
        assert!(!origin_unreliable(&origin));
        origin.rms = 3.1;
        assert!(origin_unreliable(&origin));
        origin.rms = f64::NAN;
        assert!(origin_unreliable(&origin));
        origin.rms = 0.2;
        origin.quality = 'D';
        origin.erh_km = f64::NAN;
        assert!(origin_unreliable(&origin));
        origin.erh_km = 1.0;
        origin.erz_km = f64::NAN;
        assert!(origin_unreliable(&origin));
        origin.erz_km = 1.0;
        assert!(!origin_unreliable(&origin));
    }

    #[test]
    fn analysing_a_vertical_also_brings_its_horizontals() {
        let streams = vec![
            Nslc::new("TW", "NACB", "", "BHE"),
            Nslc::new("TW", "NACB", "", "BHN"),
            Nslc::new("TW", "NACB", "", "BHZ"),
            Nslc::new("TW", "NACB", "", "HHZ"),
            Nslc::new("TW", "SSLB", "", "BHE"),
            Nslc::new("IU", "TATO", "00", "BH1"),
            Nslc::new("IU", "TATO", "00", "BH2"),
            Nslc::new("IU", "TATO", "00", "BHZ"),
            Nslc::new("IU", "TATO", "10", "BH1"),
        ];
        let got = with_all_components(
            vec![
                Nslc::new("TW", "NACB", "", "BHZ"),
                Nslc::new("IU", "TATO", "00", "BHZ"),
                Nslc::new("TW", "NACB", "", "BHZ"),
            ],
            &streams,
        );
        assert_eq!(
            got,
            vec![
                Nslc::new("TW", "NACB", "", "BHZ"),
                Nslc::new("IU", "TATO", "00", "BHZ"),
                Nslc::new("TW", "NACB", "", "BHE"),
                Nslc::new("TW", "NACB", "", "BHN"),
                Nslc::new("IU", "TATO", "00", "BH1"),
                Nslc::new("IU", "TATO", "00", "BH2"),
            ]
        );
    }

    #[test]
    fn nearest_stations_need_streams_and_coordinates() {
        let mut stations = Vec::new();
        // Twelve stations east of the epicentre, 0.1° apart, plus a closer one
        // without coordinates and a closer one that is not streamed.
        for i in 0..12 {
            stations.push(Station::new(
                "TW",
                &format!("S{i:02}"),
                23.0,
                121.0 + 0.1 * f64::from(i + 1),
                0.0,
            ));
        }
        stations.push(Station::new("TW", "NOXY", f64::NAN, f64::NAN, 0.0));
        stations.push(Station::new("TW", "MUTE", 23.0, 121.01, 0.0));
        stations.push(Station::new("TW", "S03", 23.0, 121.4, 0.0));
        let mut streams = Vec::new();
        for i in 0..12 {
            for cha in ["BHZ", "BHN", "BHE"] {
                streams.push(Nslc::new("TW", &format!("S{i:02}"), "", cha));
            }
        }
        streams.push(Nslc::new("TW", "NOXY", "", "BHZ"));
        let got = nearest_station_channels(&stations, &streams, 23.0, 121.0, 10);
        assert_eq!(got.len(), 30, "ten stations, three components each");
        let mut order: Vec<String> = got.iter().map(|n| n.sta.clone()).collect();
        order.dedup();
        let want: Vec<String> = (0..10).map(|i| format!("S{i:02}")).collect();
        assert_eq!(order, want, "nearest first, no duplicates");
        assert_eq!(
            &got[..3],
            &[
                Nslc::new("TW", "S00", "", "BHE"),
                Nslc::new("TW", "S00", "", "BHN"),
                Nslc::new("TW", "S00", "", "BHZ"),
            ]
        );
        assert!(nearest_station_channels(&stations, &streams, f64::NAN, 121.0, 10).is_empty());
        assert!(nearest_station_channels(&[], &streams, 23.0, 121.0, 10).is_empty());
    }

    /// The plain searches both look-ups stand for, over random lists with
    /// repeated ids, equal distances, stations without a position and codes
    /// shorter than a band and instrument.
    #[test]
    fn channel_look_ups_match_a_plain_search() {
        fn components(channels: &[Nslc], streams: &[Nslc]) -> Vec<Nslc> {
            let mut out: Vec<Nslc> = Vec::new();
            for channel in channels {
                if !out.contains(channel) {
                    out.push(channel.clone());
                }
            }
            for channel in channels {
                for s in streams {
                    let same = (&s.net, &s.sta, &s.loc)
                        == (&channel.net, &channel.sta, &channel.loc)
                        && s.cha.get(..2) == channel.cha.get(..2);
                    if same && !out.contains(s) {
                        out.push(s.clone());
                    }
                }
            }
            out
        }
        fn nearest(stations: &[Station], streams: &[Nslc], n: usize) -> Vec<Nslc> {
            let own = |id: &StationId| -> Vec<Nslc> {
                let all: BTreeSet<&Nslc> = streams
                    .iter()
                    .filter(|s| s.net == id.net && s.sta == id.sta)
                    .collect();
                all.into_iter().cloned().collect()
            };
            let mut ranked: Vec<(f64, &StationId)> = Vec::new();
            for station in stations {
                let distance = qn_core::geo::distance_km(23.0, 121.0, station.lat, station.lon);
                if distance.is_finite()
                    && !own(&station.id).is_empty()
                    && ranked.iter().all(|(_, id)| **id != station.id)
                {
                    ranked.push((distance, &station.id));
                }
            }
            ranked.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)));
            ranked.iter().take(n).flat_map(|(_, id)| own(id)).collect()
        }

        let mut state = 7_u64;
        let mut pick = |n: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) as usize % n
        };
        let mut found = (0, 0);
        for round in 0..400 {
            let channels = |pick: &mut dyn FnMut(usize) -> usize, most: usize| -> Vec<Nslc> {
                (0..pick(most + 1))
                    .map(|_| {
                        Nslc::new(
                            ["TW", "IU"][pick(2)],
                            ["A", "B", "C", "D", "E"][pick(5)],
                            ["", "00"][pick(2)],
                            ["BHZ", "BHN", "BHE", "HHZ", "BH", "Z", "", "地動"][pick(8)],
                        )
                    })
                    .collect()
            };
            let picked = channels(&mut pick, 6);
            let streams = channels(&mut pick, 40);
            let stations: Vec<Station> = (0..pick(12))
                .map(|_| {
                    let degrees = [23.0, 23.5, 24.0, 22.5, f64::NAN, f64::INFINITY];
                    Station::new(
                        ["TW", "IU"][pick(2)],
                        ["A", "B", "C", "D", "E", "F"][pick(6)],
                        degrees[pick(6)],
                        98.0 + degrees[pick(6)],
                        0.0,
                    )
                })
                .collect();
            let got = with_all_components(picked.clone(), &streams);
            assert_eq!(got, components(&picked, &streams), "round {round}");
            found.0 += got.len() - picked.len().min(got.len());
            let n = pick(5);
            let got = nearest_station_channels(&stations, &streams, 23.0, 121.0, n);
            assert_eq!(got, nearest(&stations, &streams, n), "round {round}");
            found.1 += got.len();
        }
        assert!(found.0 > 200 && found.1 > 400, "{found:?}");
    }

    #[test]
    fn file_safe_ids_keep_only_safe_characters() {
        assert_eq!(file_safe_id("us7000abcd"), "us7000abcd");
        assert_eq!(file_safe_id(" ../evil/../id "), "evil____id");
        assert_eq!(file_safe_id("a:b?c"), "a_b_c");
        assert_eq!(file_safe_id(&"x".repeat(100)).len(), 64);
        assert_eq!(file_safe_id(""), "");
    }

    fn reference(id: &str, time: f64) -> Reference {
        Reference {
            catalog_id: id.into(),
            time,
            lat: 23.5,
            lon: 121.5,
            depth_km: Some(12.0),
            magnitude: Some(4.6),
            mag_type: Some("mb".into()),
            place: "Hualien".into(),
        }
    }

    fn automatic(sta: &str, phase: Phase, time: f64) -> Pick {
        let mut pick = Pick::manual(nslc(sta), phase, time);
        pick.source = PickSource::Ml(qn_picker::PhaseNet::MODEL_NAME.into());
        pick.probability = Some(0.8);
        pick
    }

    /// The id of the pick of `phase` at `sta` in event `event` (`None` =
    /// unassociated).
    fn pick_id(session: &EventSession, sta: &str, phase: Phase, event: Option<&str>) -> String {
        session
            .workspace()
            .picks()
            .iter()
            .find(|p| {
                p.pick.nslc.sta == sta && p.pick.phase == phase && p.event_id.as_deref() == event
            })
            .map(|p| p.id.clone())
            .unwrap_or_else(|| panic!("no {phase} at {sta} in {event:?}"))
    }

    fn pick_of<'a>(session: &'a EventSession, id: &str) -> &'a Pick {
        &session.workspace().pick(id).expect("pick").pick
    }

    #[test]
    fn prerequisites_name_what_is_missing() {
        let mut session = EventSession::default();
        let empty = session.view();
        assert_eq!(
            empty.prerequisites.locate,
            Some(
                MessageView::new("event.need_picks")
                    .arg("picks", 0)
                    .arg("stations", 0)
            )
        );
        assert_eq!(
            empty.prerequisites.magnitudes,
            Some(MessageView::new("event.locate_first"))
        );
        assert!(empty.prerequisites.autopick.is_none());
        for (sta, phase) in [
            ("A", Phase::P),
            ("A", Phase::S),
            ("B", Phase::P),
            ("C", Phase::P),
        ] {
            assert_eq!(session.place(nslc(sta), phase, 1.0), EditResult::Applied);
        }
        assert!(session.view().prerequisites.locate.is_none());
        // Other events' picks do not count for the current one.
        session.new_event();
        assert!(session.view().prerequisites.locate.is_some());
    }

    /// 加入全球測站 in the view: refused like the magnitudes (no origin, a
    /// job running), offered in the locate section's note when the origin
    /// was located in a global table.
    #[test]
    fn global_stations_follow_the_magnitudes_and_suggest_a_global_location() {
        let mut session = EventSession::default();
        assert_eq!(
            session.view().global_stations,
            GlobalStationsView {
                block: Some(MessageView::new("event.locate_first")),
                suggested: false,
            }
        );
        for (model, suggested) in [("AK135", true), ("IASP91", true), ("TW-H14", false)] {
            session.set_origin(
                Origin {
                    velocity_model: model.into(),
                    ..located(0.1)
                },
                Vec::new(),
                false,
            );
            assert_eq!(
                session.view().global_stations,
                GlobalStationsView {
                    block: None,
                    suggested,
                },
                "{model}"
            );
        }
        session.mark_pending("global_stations");
        assert_eq!(
            session.view().global_stations.block,
            Some(MessageView::new("event.busy"))
        );
    }

    #[test]
    fn picking_works_with_no_prior_event_and_grows_the_scope() {
        let mut session = EventSession::default();
        assert!(session.scope().is_none());
        let streams = vec![
            Nslc::new("TW", "NACB", "", "BHE"),
            Nslc::new("TW", "NACB", "", "BHN"),
            Nslc::new("TW", "NACB", "", "BHZ"),
            Nslc::new("TW", "SSLB", "", "BHZ"),
        ];
        assert_eq!(
            session.place(nslc("NACB"), Phase::P, 1_000.0),
            EditResult::Applied
        );
        assert!(session.grow_scope(&nslc("NACB"), &streams, 5_000.0));
        let scope = session.scope().unwrap().clone();
        assert_eq!(scope.t0, 940.0);
        assert_eq!(scope.t1, 1_120.0);
        assert_eq!(
            scope.channels,
            vec![
                Nslc::new("TW", "NACB", "", "BHZ"),
                Nslc::new("TW", "NACB", "", "BHE"),
                Nslc::new("TW", "NACB", "", "BHN"),
            ]
        );
        assert!(!session.grow_scope(&nslc("NACB"), &streams, 5_000.0));

        session.place(nslc("SSLB"), Phase::S, 1_200.0);
        assert!(session.grow_scope(&nslc("SSLB"), &streams, 5_000.0));
        let scope = session.scope().unwrap();
        assert_eq!(scope.t0, 940.0);
        assert_eq!(scope.t1, 1_320.0);
        assert_eq!(scope.channels.len(), 4);
        assert_eq!(scope.channels[3], nslc("SSLB"));

        // Never past now, and a pick placed inside the scope does not shrink it.
        session.place(nslc("SSLB"), Phase::P, 1_190.0);
        assert!(!session.grow_scope(&nslc("SSLB"), &streams, 5_000.0));
        let mut late = EventSession::default();
        late.place(nslc("NACB"), Phase::P, 1_000.0);
        late.grow_scope(&nslc("NACB"), &[], 1_050.0);
        let scope = late.scope().unwrap();
        assert_eq!(scope.t0, 940.0);
        assert_eq!(scope.t1, 1_050.0);
        assert_eq!(scope.channels, vec![nslc("NACB")]);
    }

    /// Automatic picks read for an event join it in one undo step without
    /// marking it edited: each replaces the event's automatic pick of its
    /// phase at its station, a manual one stays and the new pick is
    /// dropped; another event's picks are left alone, and an unknown event
    /// takes none.
    #[test]
    fn auto_picks_for_an_event_replace_its_automatic_ones_only() {
        let mut session = EventSession::default();
        let target = session.current_id().to_string();
        let auto = |sta: &str, phase: Phase, time: Epoch| Pick {
            source: PickSource::Ml("auto".into()),
            ..Pick::manual(nslc(sta), phase, time)
        };
        let manual = Pick::manual(nslc("MAN"), Phase::P, 100.0);
        assert_eq!(
            session.add_auto_picks(&target, vec![manual, auto("OLD", Phase::P, 90.0)]),
            2
        );
        let before = session.workspace().picks().len();
        let added = session.add_auto_picks(
            &target,
            vec![
                auto("OLD", Phase::P, 95.0),
                auto("MAN", Phase::P, 101.0),
                auto("NEW", Phase::P, 120.0),
                auto("NEW", Phase::S, f64::NAN),
            ],
        );
        assert_eq!(added, 2);
        let picks: Vec<(String, Epoch, bool)> = session
            .event()
            .picks
            .iter()
            .map(|p| {
                (
                    p.nslc.sta.to_string(),
                    p.time,
                    p.source == PickSource::Manual,
                )
            })
            .collect();
        assert_eq!(
            picks,
            [
                ("MAN".to_string(), 100.0, true),
                ("OLD".to_string(), 95.0, false),
                ("NEW".to_string(), 120.0, false),
            ]
        );
        assert_eq!(session.workspace().picks().len(), before + 1);
        let current = session.workspace().current();
        assert!(current.dirty && !current.edited);
        assert!(session.undo());
        assert_eq!(session.workspace().picks().len(), before);
        assert_eq!(
            session.add_auto_picks("nope", vec![auto("X", Phase::P, 1.0)]),
            0
        );
    }

    #[test]
    fn pick_commands_take_ids_and_every_edit_undoes_and_redoes() {
        let mut session = EventSession::default();
        let channel = nslc("NACB");
        assert!(session.view().picks.is_empty());
        session.place(channel.clone(), Phase::P, 1.0);
        let p = pick_id(&session, "NACB", Phase::P, Some("e1"));
        assert_eq!(p, "p1");
        session.set_polarity(&p, Polarity::Down);
        session.place(channel.clone(), Phase::P, 2.0);
        assert_eq!(
            pick_of(&session, &p).polarity,
            Polarity::Down,
            "moved, same pick"
        );
        assert!((pick_of(&session, &p).time - 2.0).abs() < 1e-9);
        session.move_pick(&p, 3.0);
        session.set_uncertainty(&p, 0.3);
        assert_eq!(pick_of(&session, &p).weight, 3);
        session.set_weight(&p, 1);
        assert_eq!(pick_of(&session, &p).weight, 1);
        session.place(nslc("SSLB"), Phase::S, 4.0);
        session.delete_pick(&p);
        assert_eq!(session.view().picks.len(), 1);
        assert!(session.undo());
        assert_eq!(session.view().picks.len(), 2);
        assert!(session.redo());
        assert_eq!(session.view().picks.len(), 1);
        assert!(session.undo());
        assert_eq!(pick_of(&session, &p).weight, 1);
        assert!(session.undo());
        assert_eq!(session.view().picks.len(), 1);
        assert!(session.undo());
        assert_eq!(pick_of(&session, &p).weight, 3);
        assert!(session.undo());
        assert!((pick_of(&session, &p).time - 3.0).abs() < 1e-9);
        assert_eq!(pick_of(&session, &p).weight, 0);
        assert!(session.undo());
        assert!((pick_of(&session, &p).time - 2.0).abs() < 1e-9);
        assert!(session.undo());
        assert!((pick_of(&session, &p).time - 1.0).abs() < 1e-9);
        assert_eq!(pick_of(&session, &p).polarity, Polarity::Down);
        assert!(session.undo());
        assert_eq!(pick_of(&session, &p).polarity, Polarity::Unknown);
        assert!(session.redo());
        assert_eq!(pick_of(&session, &p).polarity, Polarity::Down);
        for missing in [
            session.move_pick("p99", 1.0),
            session.move_pick(&p, f64::NAN),
            session.set_phase("p99", Phase::S),
            session.set_uncertainty("p99", 0.1),
            session.set_polarity("p99", Polarity::Up),
            session.set_weight("p99", 1),
            session.delete_pick("p99"),
            session.associate_pick("p99"),
            session.unassociate_pick("p99"),
            session.place(nslc("A"), Phase::P, f64::INFINITY),
        ] {
            assert_eq!(missing, EditResult::Missing);
        }
    }

    #[test]
    fn an_event_has_one_p_and_one_s_per_station() {
        let mut session = EventSession::default();
        session.place(nslc("NACB"), Phase::P, 10.0);
        session.place(nslc("NACB"), Phase::P, 11.0);
        session.place(Nslc::new("TW", "NACB", "", "BHN"), Phase::P, 12.0);
        session.place(nslc("NACB"), Phase::S, 15.0);
        let view = session.view();
        assert_eq!(view.picks.len(), 2, "{:?}", view.picks);
        let p = &view.picks[0];
        assert_eq!((p.id.as_str(), p.phase.as_str()), ("p1", "P"));
        assert_eq!(p.nslc, "TW.NACB..BHN", "the pick moved to the new channel");
        assert_eq!(p.time, 12.0);
        assert_eq!(view.picks[1].phase, "S");
        // Relabelling the S as P releases the event's old P.
        let s = view.picks[1].id.clone();
        assert_eq!(session.set_phase(&s, Phase::P), EditResult::Applied);
        let view = session.view();
        assert_eq!(view.picks.len(), 1);
        assert_eq!(view.picks[0].id, s);
        assert_eq!(view.picks[0].phase, "P");
        assert_eq!(view.other_picks.len(), 1);
        assert_eq!(view.other_picks[0].id, "p1");
        assert_eq!(view.other_picks[0].event_id, None);
        assert_eq!(view.unassociated, 1);
        // The same phase again changes nothing.
        let revision = session.revision();
        assert_eq!(session.set_phase(&s, Phase::P), EditResult::Applied);
        assert_eq!(session.revision(), revision);
    }

    #[test]
    fn associating_takes_the_place_of_the_current_events_pick() {
        let mut session = EventSession::default();
        session.place(nslc("NACB"), Phase::P, 10.0);
        let mine = pick_id(&session, "NACB", Phase::P, Some("e1"));
        let other = session.new_event();
        session.place(nslc("NACB"), Phase::P, 10.4);
        let theirs = pick_id(&session, "NACB", Phase::P, Some(&other));
        assert_eq!(session.unassociate_pick(&theirs), EditResult::Applied);
        assert_eq!(session.workspace().pick(&theirs).unwrap().event_id, None);
        assert!(session.select_event("e1"));
        assert_eq!(session.associate_pick(&theirs), EditResult::Applied);
        let ws = session.workspace();
        assert_eq!(ws.pick(&theirs).unwrap().event_id.as_deref(), Some("e1"));
        assert_eq!(ws.pick(&mine).unwrap().event_id, None, "swapped out");
        let view = session.view();
        assert_eq!(view.picks.len(), 1);
        assert_eq!(view.picks[0].id, theirs);
        assert_eq!(view.unassociated, 1);
        // Associating a pick already in the current event changes nothing.
        let revision = session.revision();
        assert_eq!(session.associate_pick(&theirs), EditResult::Applied);
        assert_eq!(session.revision(), revision);
        // An S of the same station does not swap a P out.
        session.place(nslc("NACB"), Phase::S, 14.0);
        assert_eq!(session.view().picks.len(), 2);
    }

    #[test]
    fn a_channel_carries_a_p_per_event_and_any_number_unassociated() {
        let mut session = EventSession::default();
        session.place(nslc("NACB"), Phase::P, 100.0);
        let second = session.new_event();
        session.place(nslc("NACB"), Phase::P, 400.0);
        session.place(nslc("NACB"), Phase::P, 700.0);
        let free = pick_id(&session, "NACB", Phase::P, Some(&second));
        session.unassociate_pick(&free);
        session.place(nslc("NACB"), Phase::P, 400.0);
        let p = |view: &EventView| -> usize {
            view.picks
                .iter()
                .chain(&view.other_picks)
                .filter(|pick| pick.nslc == "TW.NACB..BHZ" && pick.phase == "P")
                .count()
        };
        let view = session.view();
        assert_eq!(p(&view), 3, "{:?} {:?}", view.picks, view.other_picks);
        assert_eq!(view.current_id, second);
        assert_eq!(view.picks.len(), 1);
        assert_eq!(view.picks[0].time, 400.0);
        let mut others: Vec<(Option<&str>, f64)> = view
            .other_picks
            .iter()
            .map(|pick| (pick.event_id.as_deref(), pick.time))
            .collect();
        others.sort_by(|a, b| a.1.total_cmp(&b.1));
        assert_eq!(others, [(Some("e1"), 100.0), (None, 700.0)]);
        assert_eq!(view.unassociated, 1);
        let events: Vec<(&str, usize, usize)> = view
            .events
            .iter()
            .map(|e| (e.id.as_str(), e.number, e.n_picks))
            .collect();
        assert_eq!(events, [("e1", 1, 1), (second.as_str(), 2, 1)]);
    }

    #[test]
    fn removing_an_event_keeps_or_deletes_its_picks() {
        let mut session = EventSession::default();
        session.place(nslc("A"), Phase::P, 100.0);
        session.place(nslc("B"), Phase::P, 101.0);
        let second = session.new_event();
        session.place(nslc("A"), Phase::P, 300.0);
        let third = session.new_event();
        session.place(nslc("A"), Phase::P, 500.0);
        // Removing a non-current event keeps the current one.
        assert!(session.remove_event("e1", true));
        let view = session.view();
        assert_eq!(view.current_id, third);
        assert_eq!(view.events.len(), 2);
        assert_eq!(view.unassociated, 2, "its picks stay, unassociated");
        // Removing the current event selects the one before it in order.
        assert!(session.remove_event(&third, false));
        let view = session.view();
        assert_eq!(view.current_id, second);
        assert_eq!(
            view.picks.len() + view.other_picks.len(),
            3,
            "its pick went"
        );
        // The next one in order wins over the previous one.
        let fourth = session.new_event();
        session.place(nslc("A"), Phase::P, 200.0);
        assert!(session.select_event(&fourth));
        assert!(session.remove_event(&fourth, false));
        assert_eq!(session.current_id(), second);
        // The last event leaves a new empty one.
        assert!(session.remove_event(&second, false));
        let view = session.view();
        assert_eq!(view.events.len(), 1);
        assert!(view.picks.is_empty());
        assert!(!["e1", "e2", "e3", "e4"].contains(&view.current_id.as_str()));
        assert!(!session.remove_event("e1", true), "already gone");
        // Undo brings it back with its picks and makes it current again.
        assert!(session.undo());
        assert_eq!(session.current_id(), second);
        assert_eq!(session.view().picks.len(), 1);
    }

    #[test]
    fn clearing_the_workspace_leaves_one_new_empty_event() {
        let mut session = EventSession::default();
        session.place(nslc("A"), Phase::P, 100.0);
        session.new_event();
        session.place(nslc("A"), Phase::P, 300.0);
        session.clear_workspace();
        let view = session.view();
        assert_eq!(view.events.len(), 1);
        assert_eq!(view.current_id, "e3", "a new id");
        assert!(view.picks.is_empty() && view.other_picks.is_empty());
        assert!(!view.dirty);
        assert!(session.undo());
        assert_eq!(session.view().events.len(), 2);
    }

    #[test]
    fn selecting_an_event_makes_it_current_without_an_undo_step() {
        let mut session = EventSession::default();
        session.place(nslc("A"), Phase::P, 100.0);
        let second = session.new_event();
        session.place(nslc("B"), Phase::P, 300.0);
        let revision = session.revision();
        assert!(session.select_event("e1"));
        assert!(session.revision() > revision);
        let view = session.view();
        assert_eq!(view.current_id, "e1");
        assert_eq!(view.picks[0].nslc, "TW.A..BHZ");
        assert_eq!(
            view.other_picks[0].event_id.as_deref(),
            Some(second.as_str())
        );
        assert!(!session.select_event("e99"));
        assert_eq!(session.current_id(), "e1");
        // Undo goes back to the last change, and to the event it was made on.
        assert!(session.undo());
        assert_eq!(session.current_id(), second);
        assert!(session.view().picks.is_empty());
        // Redo goes back to the state undone, selection included.
        assert!(session.redo());
        assert_eq!(session.current_id(), "e1");
        assert_eq!(session.workspace().event_picks(&second).count(), 1);
    }

    #[test]
    fn ids_are_never_reused_across_deletes_and_undo() {
        let mut session = EventSession::default();
        session.place(nslc("A"), Phase::P, 1.0);
        session.place(nslc("B"), Phase::P, 2.0);
        assert_eq!(session.delete_pick("p2"), EditResult::Applied);
        assert!(session.undo());
        assert!(session.workspace().pick("p2").is_some());
        assert!(session.undo());
        assert!(session.workspace().pick("p2").is_none());
        session.place(nslc("C"), Phase::P, 3.0);
        assert_eq!(pick_id(&session, "C", Phase::P, Some("e1")), "p3");
        let e2 = session.new_event();
        assert_eq!(e2, "e2");
        assert!(session.undo());
        assert!(session.workspace().event("e2").is_none());
        assert_eq!(session.new_event(), "e3");
        assert!(session.remove_event("e3", false));
        assert_eq!(session.new_event(), "e4");
    }

    #[test]
    fn undo_and_redo_restore_picks_events_and_the_current_event_exactly() {
        let mut session = EventSession::default();
        session.place(nslc("A"), Phase::P, 1.0);
        session.place(nslc("B"), Phase::S, 2.0);
        session.new_event();
        session.place(nslc("A"), Phase::P, 9.0);
        let before = session.workspace().clone();
        let before_view = session.view();
        session.unassociate_pick("p3");
        session.select_event("e1");
        session.associate_pick("p3");
        session.remove_event("e2", false);
        let after = session.workspace().clone();
        for _ in 0..3 {
            assert!(session.undo());
        }
        assert!(session.workspace().same_content(&before));
        let undone = session.view();
        assert_eq!(undone.picks, before_view.picks);
        assert_eq!(undone.other_picks, before_view.other_picks);
        assert_eq!(undone.events, before_view.events);
        assert_eq!(undone.current_id, before_view.current_id);
        for _ in 0..3 {
            assert!(session.redo());
        }
        assert!(session.workspace().same_content(&after));
        assert!(!session.redo());
    }

    /// An error the locator could not determine is NaN, which is not equal
    /// to itself. An edit that changes nothing is still none: no undo step,
    /// and what can be redone stays.
    #[test]
    fn an_edit_that_changes_nothing_is_none_beside_an_undetermined_error() {
        let mut event = Event {
            id: "saved".into(),
            origin: Some(Origin {
                erh_km: f64::NAN,
                ..located(0.2)
            }),
            ..Event::default()
        };
        event.picks.push(Pick::manual(nslc("A"), Phase::P, 1.0));
        let mut session = EventSession::default();
        assert!(session.add_opened(event, SavedState::default(), "a.json".into()));
        let id = pick_id(&session, "A", Phase::P, Some(session.current_id()));
        session.move_pick(&id, 2.0);
        assert!(session.undo());
        let (revision, dirty) = (session.revision(), session.view().dirty);

        session.move_pick(&id, 1.0);
        let weight = session.workspace().picks()[0].pick.weight;
        session.set_weight(&id, weight);
        assert_eq!(
            (session.revision(), session.view().dirty),
            (revision, dirty)
        );
        assert!(session.redo(), "the move can be made again");
        assert_eq!(session.workspace().picks()[0].pick.time, 2.0);
    }

    /// Undoing the edit of one event leaves another as saved as it was,
    /// undetermined error or not.
    #[test]
    fn undo_leaves_a_saved_event_with_an_undetermined_error_clean() {
        let mut session = EventSession::default();
        for (sta, file) in [("A", "a.json"), ("B", "b.json")] {
            let mut event = Event {
                id: file.into(),
                origin: Some(Origin {
                    erh_km: f64::NAN,
                    ..located(0.2)
                }),
                ..Event::default()
            };
            event.picks.push(Pick::manual(nslc(sta), Phase::P, 1.0));
            assert!(session.add_opened(event, SavedState::default(), file.into()));
        }
        let dirty = |session: &EventSession| -> Vec<bool> {
            let opened = |e: &&WsEvent| e.path.is_some();
            let events = session.workspace().events().iter().filter(opened);
            events.map(|e| e.dirty).collect()
        };
        assert_eq!(dirty(&session), [false, false]);
        let id = pick_id(&session, "B", Phase::P, Some(session.current_id()));
        session.move_pick(&id, 2.0);
        assert_eq!(dirty(&session), [false, true]);
        assert!(session.undo());
        assert_eq!(dirty(&session), [false, true], "only the one undone");
    }

    /// An automatic result with nothing new is no step either, though it
    /// comes with its own copy of the events.
    #[test]
    fn an_auto_result_without_news_keeps_what_can_be_redone() {
        let mut session = EventSession::default();
        session.place(nslc("A"), Phase::P, 1.0);
        let undetermined = Origin {
            erh_km: f64::NAN,
            ..located(0.2)
        };
        session.set_origin(undetermined, Vec::new(), false);
        session.place(nslc("B"), Phase::P, 2.0);
        assert!(session.undo());
        let mut workspace = session.workspace().clone();
        workspace.events_mut();
        session.apply_auto(
            AutoOutcome {
                workspace,
                summary: AutoSummary::default(),
            },
            &[],
        );
        assert!(session.redo());
    }

    /// The predicted arrivals hang off the events: an edit of an event
    /// already marked changed, and undoing it, must not copy them.
    #[test]
    fn pick_edits_and_their_undo_share_the_event_list() {
        let mut session = EventSession::default();
        session.place(nslc("A"), Phase::P, 1.0);
        let events = session.workspace().events().as_ptr();
        for step in 0..5 {
            session.move_pick("p1", 2.0 + f64::from(step));
        }
        assert_eq!(session.workspace().events().as_ptr(), events);
        assert!(session.undo() && session.undo() && session.redo());
        assert_eq!(session.workspace().events().as_ptr(), events);
        assert_eq!(session.workspace().picks()[0].pick.time, 5.0);
    }

    #[test]
    fn opening_loading_and_automatic_events_add_once_then_select() {
        let mut session = EventSession::default();
        session.place(nslc("A"), Phase::P, 1.0);
        let free = pick_id(&session, "A", Phase::P, Some("e1"));
        session.unassociate_pick(&free);
        // A file whose NACB-free A pick is the unassociated one, 0.5 ms apart.
        let mut event = Event {
            id: "saved".into(),
            ..Event::default()
        };
        event.picks.push(Pick::manual(nslc("A"), Phase::P, 1.0005));
        event.picks.push(Pick::manual(nslc("B"), Phase::P, 2.0));
        event.picks.push(Pick::manual(nslc("B"), Phase::P, 2.5));
        event.origin = Some(located(0.2));
        assert!(session.add_opened(event.clone(), SavedState::default(), "a.json".into()));
        let opened = session.current_id().to_string();
        let view = session.view();
        assert!(!view.dirty);
        assert_eq!(view.path.as_deref(), Some("a.json"));
        assert_eq!(view.picks.len(), 2, "one P per station");
        assert_eq!(view.picks[0].id, free, "the identical pick is reused");
        assert_eq!(view.picks[0].time, 1.0005);
        assert_eq!(view.unassociated, 1, "the second B P stays unassociated");
        assert!(view.events.iter().all(|e| e.id != opened || e.edited));
        session.select_event("e1");
        assert!(!session.add_opened(event, SavedState::default(), "a.json".into()));
        assert_eq!(session.current_id(), opened, "selected, not added again");
        assert_eq!(session.view().events.len(), 2);

        assert!(session.add_reference(reference("us1", 50.0)));
        let catalogue = session.current_id().to_string();
        session.select_event("e1");
        assert!(!session.add_reference(reference("us1", 50.0)));
        assert_eq!(session.current_id(), catalogue);

        let auto = Event {
            id: "20260928182045_10".into(),
            picks: vec![automatic("C", Phase::P, 30.0)],
            ..Event::default()
        };
        assert!(session.add_auto("20260928182045.10", auto.clone()));
        let automatic_event = session.current_id().to_string();
        session.select_event("e1");
        assert!(!session.add_auto("20260928182045.10", auto));
        assert_eq!(session.current_id(), automatic_event);
        assert_eq!(session.view().events.len(), 4);
        // Each add is one undo step.
        assert!(session.undo());
        assert!(session.workspace().event(&automatic_event).is_none());
    }

    /// An event's detached view is what the desk shows once it is opened
    /// from the monitor: the same origin, magnitude rows (headline and
    /// flags), CMT and picks; and no workspace is touched to make it.
    #[test]
    fn a_detached_view_is_the_opened_event_s() {
        let mut origin = located(0.2);
        origin.hypo.lat = 23.9;
        origin.hypo.lon = 121.6;
        origin.hypo.depth_km = 12.0;
        origin.arrivals = vec![qn_core::Arrival {
            nslc: nslc("NACB"),
            phase: Some(Phase::P),
            distance_km: 30.0,
            residual: 0.1,
            used: true,
            ..qn_core::Arrival::default()
        }];
        let mut mw = magnitude(4.4);
        mw.mag_type = MagType::Mw;
        let event = Event {
            id: "auto_1".into(),
            picks: vec![
                Pick::manual(nslc("NACB"), Phase::P, 6.0),
                Pick::manual(nslc("NACB"), Phase::S, 11.0),
            ],
            origin: Some(origin),
            magnitudes: vec![magnitude(4.2), mw],
            ..Event::default()
        };
        let detached = detached_view(&event);
        let mut session = EventSession::default();
        session.add_auto("auto.1", event);
        let view = session.view();
        assert_eq!(detached.origin, view.origin);
        assert_eq!(detached.magnitudes, view.magnitudes);
        assert_eq!(
            detached.magnitudes.iter().filter(|m| m.preferred).count(),
            1
        );
        assert_eq!(detached.cmt, view.cmt);
        let picks = |items: &[PickItem]| -> Vec<(String, String, f64)> {
            items
                .iter()
                .map(|p| (p.nslc.clone(), p.phase.clone(), p.time))
                .collect()
        };
        assert_eq!(picks(&detached.picks), picks(&view.picks));
        assert_eq!(
            detached
                .picks
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            ["p1", "p2"]
        );
    }

    #[test]
    fn an_added_event_takes_the_place_of_a_blank_empty_one() {
        let mut session = EventSession::default();
        assert!(session.add_reference(reference("us1", 50.0)));
        let view = session.view();
        assert_eq!(view.events.len(), 1, "the blank e1 went");
        assert_eq!(view.current_id, "e2");
        assert!(session.undo());
        assert_eq!(session.current_id(), "e1");
        assert_eq!(session.view().events.len(), 1);
        // An event with picks, or one left behind by a select, stays.
        session.place(nslc("A"), Phase::P, 1.0);
        session.add_auto("a1", Event::default());
        assert_eq!(session.view().events.len(), 2);
        let blank = session.new_event();
        session.select_event("e1");
        session.add_opened(Event::default(), SavedState::default(), "x.json".into());
        assert!(session.workspace().event(&blank).is_some());
    }

    #[test]
    fn events_are_numbered_by_origin_then_first_pick_then_creation() {
        let mut session = EventSession::default();
        session.place(nslc("A"), Phase::P, 500.0);
        let located_late = session.new_event();
        session.place(nslc("A"), Phase::P, 900.0);
        session.set_origin(
            Origin {
                hypo: Hypocenter {
                    time: 300.0,
                    lat: 23.0,
                    lon: 121.0,
                    depth_km: 10.0,
                },
                ..located(0.2)
            },
            Vec::new(),
            false,
        );
        let empty = session.new_event();
        let view = session.view();
        let order: Vec<(&str, usize, Option<f64>)> = view
            .events
            .iter()
            .map(|e| (e.id.as_str(), e.number, e.time))
            .collect();
        assert_eq!(
            order,
            [
                (located_late.as_str(), 1, Some(300.0)),
                ("e1", 2, Some(500.0)),
                (empty.as_str(), 3, None),
            ]
        );
        let first = &view.events[0];
        assert!(first.located);
        assert_eq!(first.lat, Some(23.0));
        assert_eq!(first.quality.as_deref(), Some("A"));
        assert_eq!(view.events[1].quality, None);
    }

    /// Each event's entry counts its own picks; the current event's picks
    /// and everyone else's keep the workspace order.
    #[test]
    fn the_view_counts_each_events_own_picks_in_workspace_order() {
        let mut session = EventSession::default();
        session.place(nslc("A"), Phase::P, 400.0);
        session.place(nslc("B"), Phase::P, 401.0);
        let second = session.new_event();
        session.place(nslc("A"), Phase::P, 200.0);
        session.place(nslc("A"), Phase::S, 205.0);
        session.place(nslc("C"), Phase::P, 202.0);
        assert!(session.select_event("e1"));
        session.place(nslc("C"), Phase::P, 399.0);
        session.place(nslc("D"), Phase::S, 410.0);
        assert_eq!(session.unassociate_pick("p2"), EditResult::Applied);
        let third = session.new_event();
        session.set_origin(
            Origin {
                hypo: Hypocenter {
                    time: 300.0,
                    lat: 23.0,
                    lon: 121.0,
                    depth_km: 10.0,
                },
                ..located(0.2)
            },
            Vec::new(),
            false,
        );
        assert!(session.select_event("e1"));
        let view = session.view();
        let ids =
            |items: &[PickItem]| -> Vec<String> { items.iter().map(|p| p.id.clone()).collect() };
        assert_eq!(ids(&view.picks), ["p1", "p6", "p7"]);
        assert_eq!(ids(&view.other_picks), ["p2", "p3", "p4", "p5"]);
        let events: Vec<(&str, usize, Option<f64>, usize, usize)> = view
            .events
            .iter()
            .map(|e| (e.id.as_str(), e.number, e.time, e.n_picks, e.n_stations))
            .collect();
        assert_eq!(
            events,
            [
                (second.as_str(), 1, Some(200.0), 3, 2),
                (third.as_str(), 2, Some(300.0), 0, 0),
                ("e1", 3, Some(399.0), 3, 3),
            ]
        );
        assert_eq!(view.unassociated, 1);
        assert_eq!(
            view.prerequisites.locate,
            Some(
                MessageView::new("event.need_picks")
                    .arg("picks", 3)
                    .arg("stations", 3)
            )
        );
    }

    #[test]
    fn undo_and_redo_walk_the_history_both_ways_and_keep_the_id_counters() {
        let mut session = EventSession::default();
        let r0 = session.revision();
        assert!(!session.undo() && !session.redo());
        assert_eq!(session.revision(), r0, "nothing to undo: no new revision");
        let picks = |s: &EventSession| -> Vec<String> {
            s.workspace().picks().iter().map(|p| p.id.clone()).collect()
        };
        for (sta, t) in [("A", 1.0), ("B", 2.0), ("C", 3.0)] {
            session.place(nslc(sta), Phase::P, t);
        }
        assert!(session.undo() && session.undo());
        assert_eq!(picks(&session), ["p1"]);
        assert!(session.redo());
        assert_eq!(picks(&session), ["p1", "p2"]);
        session.place(nslc("D"), Phase::P, 4.0);
        assert_eq!(picks(&session), ["p1", "p2", "p4"], "p3 is never reused");
        let r = session.revision();
        assert!(!session.redo(), "an edit clears the redo steps");
        assert_eq!(session.revision(), r);
        let mut undone = 0;
        while session.undo() {
            undone += 1;
        }
        assert_eq!(undone, 3);
        assert!(picks(&session).is_empty());
        while session.redo() {}
        assert_eq!(picks(&session), ["p1", "p2", "p4"]);
        assert!(session.revision() > r);
    }

    #[test]
    fn editing_an_automatic_pick_turns_it_manual_and_the_event_edited() {
        let mut session = EventSession::default();
        let event = Event {
            id: "auto".into(),
            picks: vec![
                automatic("A", Phase::P, 10.0),
                automatic("B", Phase::P, 11.0),
            ],
            ..Event::default()
        };
        let mut ws = session.workspace().clone();
        let id = ws.add_with_picks(WsEvent::default(), event.picks);
        ws.select(&id);
        session.apply_auto(
            AutoOutcome {
                workspace: ws,
                summary: AutoSummary {
                    events: 1,
                    associated: 2,
                    ..AutoSummary::default()
                },
            },
            &[],
        );
        let view = session.view();
        let events =
            |view: &EventView| -> Vec<bool> { view.events.iter().map(|e| e.edited).collect() };
        assert_eq!(events(&view), [false, false]);
        assert_eq!(view.picks[0].source, "Automatic");
        assert_eq!(view.picks[0].method, "auto");
        assert_eq!(view.picks[0].probability, Some(f64::from(0.8f32)));
        let a = view.picks[0].id.clone();
        // A change that changes nothing is not an edit.
        session.set_weight(&a, view.picks[0].weight);
        assert_eq!(session.view().picks[0].source, "Automatic");
        session.set_polarity(&a, Polarity::Up);
        let view = session.view();
        assert_eq!(view.picks[0].source, "Manual");
        assert_eq!(view.picks[0].method, "manual");
        assert!(view.events.iter().find(|e| e.id == id).unwrap().edited);
        assert!(view.dirty);
        // Saving marks an event edited; a new event is not.
        let fresh = session.new_event();
        session.mark_saved("x.json".into(), MessageView::new("event.saved"));
        let saved = session.view();
        let entry = saved.events.iter().find(|e| e.id == fresh).unwrap();
        assert!(entry.edited && !entry.dirty);
        assert_eq!(entry.path.as_deref(), Some("x.json"));
    }

    /// The pick works on the workspace of its start; events saved meanwhile
    /// keep their file, and stay saved where it changed nothing.
    #[test]
    fn events_saved_during_an_auto_pick_stay_saved() {
        let mut session = EventSession::default();
        session.place(nslc("A"), Phase::P, 1.0);
        let older = session.current_id().to_string();
        session.new_event();
        session.place(nslc("B"), Phase::P, 900.0);
        let current = session.current_id().to_string();
        let mut found = session.workspace().clone();

        for id in [&older, &current] {
            session.select_event(id);
            let name = session.ensure_id(|| format!("id-{id}"));
            session.mark_saved(format!("{name}.json"), MessageView::new("event.saved"));
        }
        // The pick adds one to the current event and an event of its own.
        found.add_pick(automatic("C", Phase::P, 901.0), Some(current.clone()));
        found.event_mut(&current).unwrap().dirty = true;
        let new = found.add_with_picks(WsEvent::default(), vec![automatic("D", Phase::P, 5.0)]);
        found.event_mut(&new).unwrap().dirty = true;
        session.apply_auto(
            AutoOutcome {
                workspace: found,
                summary: AutoSummary::default(),
            },
            &[],
        );
        let of = |id: &str| {
            let event = session.workspace().event(id).unwrap();
            (event.name.clone(), event.path.clone(), event.dirty)
        };
        let file = |id: &str| Some(format!("id-{id}.json"));
        assert_eq!(of(&older), (format!("id-{older}"), file(&older), false));
        assert_eq!(
            of(&current),
            (format!("id-{current}"), file(&current), true)
        );
        assert_eq!(of(&new), (String::new(), None, true));
    }

    #[test]
    fn a_save_is_answered_by_its_count() {
        let mut session = EventSession::default();
        let answer = |session: &EventSession| {
            let view = session.view();
            (view.saves, view.save_failure.map(|m| m.key))
        };
        assert_eq!(answer(&session), (0, None));
        session.answer_save(Some(MessageView::new("event.save_failed")));
        assert_eq!(session.view().message.unwrap().key, "event.save_failed");
        // The answer stays when another message takes the place of its own.
        session.set_message(MessageView::new("event.busy"));
        assert_eq!(answer(&session), (1, Some("event.save_failed".into())));
        session.answer_save(None);
        assert_eq!(answer(&session), (2, None));
        assert_eq!(session.view().message.unwrap().key, "event.busy");
    }

    #[test]
    fn edits_keep_results_and_mark_them_stale() {
        let mut session = EventSession::default();
        for (sta, t) in [("A", 1.0), ("B", 2.0), ("C", 3.0), ("D", 4.0)] {
            session.place(nslc(sta), Phase::P, t);
        }
        let view = session.view();
        assert!(!view.origin_stale && !view.magnitudes_stale);
        session.set_origin(located(0.3), arrival(5.0), false);
        assert!(!session.view().origin_stale);
        assert!(
            !session.view().magnitudes_stale,
            "no magnitudes to be stale"
        );
        session.set_magnitudes(vec![magnitude(3.2)]);
        let fresh = session.view();
        assert!(!fresh.origin_stale && !fresh.magnitudes_stale);

        let a = pick_id(&session, "A", Phase::P, Some("e1"));
        session.move_pick(&a, 1.5);
        let edited = session.view();
        assert!(edited.origin.is_some(), "an edit keeps the origin");
        assert_eq!(edited.magnitudes.len(), 1, "an edit keeps the magnitudes");
        assert!(edited.origin_stale && edited.magnitudes_stale);
        assert_eq!(*session.overlay().arrivals, arrival(5.0));

        session.set_origin(located(0.2), arrival(6.0), false);
        let relocated = session.view();
        assert!(!relocated.origin_stale);
        assert!(
            relocated.magnitudes_stale,
            "a new origin outdates magnitudes"
        );
        session.set_magnitudes(vec![magnitude(3.4)]);
        assert!(!session.view().magnitudes_stale);
        // Taking a pick out of the event is an edit of the event too.
        session.unassociate_pick(&a);
        assert!(session.view().origin_stale);
        // A located event's results go to that event, current or not.
        let other = session.new_event();
        session.set_origin_for("e1", located(0.1), Vec::new(), false);
        session.set_magnitudes_for("e1", vec![magnitude(3.0)]);
        assert_eq!(session.current_id(), other);
        assert!(session.view().origin.is_none());
        session.select_event("e1");
        assert_eq!(session.view().magnitudes[0].value, Some(3.0));
        assert!(!session.view().origin_stale);
    }

    #[test]
    fn undo_and_redo_restore_origin_magnitudes_and_flags_exactly() {
        let mut session = EventSession::default();
        for (sta, t) in [("A", 1.0), ("B", 2.0), ("C", 3.0), ("D", 4.0)] {
            session.place(nslc(sta), Phase::P, t);
        }
        session.set_origin(located(0.3), arrival(5.0), true);
        session.set_magnitudes(vec![magnitude(3.2)]);
        let before = session.view();
        let before_overlay = session.overlay().arrivals;

        session.delete_pick("p4");
        session.set_origin(located(0.9), arrival(7.0), false);
        let after = session.view();
        assert!(after.magnitudes_stale);
        assert!(!after.origin_stale);

        assert!(session.undo());
        let undone = session.view();
        assert_eq!(undone.picks, before.picks);
        assert_eq!(undone.origin, before.origin);
        assert_eq!(undone.magnitudes, before.magnitudes);
        assert_eq!(undone.origin_stale, before.origin_stale);
        assert_eq!(undone.magnitudes_stale, before.magnitudes_stale);
        assert_eq!(undone.fallback_1d, before.fallback_1d);
        assert_eq!(session.overlay().arrivals, before_overlay);

        assert!(session.redo());
        let redone = session.view();
        assert_eq!(redone.picks, after.picks);
        assert_eq!(redone.origin, after.origin);
        assert_eq!(redone.magnitudes, after.magnitudes);
        assert_eq!(redone.origin_stale, after.origin_stale);
        assert_eq!(redone.magnitudes_stale, after.magnitudes_stale);
        assert_eq!(redone.fallback_1d, after.fallback_1d);
        assert!(!session.redo());
    }

    #[test]
    fn revision_and_dirty_follow_every_change() {
        let mut session = EventSession::default();
        let r0 = session.view().revision;
        assert!(!session.view().dirty);
        session.place(nslc("A"), Phase::P, 1.0);
        let r1 = session.view().revision;
        assert!(r1 > r0);
        assert!(session.view().dirty);
        session.mark_saved("a.json".into(), MessageView::new("event.saved"));
        let saved = session.view();
        assert!(!saved.dirty);
        assert_eq!(saved.path.as_deref(), Some("a.json"));
        assert!(saved.revision > r1);
        session.set_message(MessageView::new("x"));
        assert!(session.view().revision > saved.revision);
        assert!(!session.view().dirty, "a message is not an edit");
        session.set_origin(located(0.1), Vec::new(), false);
        assert!(session.view().dirty, "a new location is unsaved");
        session.mark_saved("a.json".into(), MessageView::new("event.saved"));
        session.set_magnitudes(vec![magnitude(2.0)]);
        assert!(session.view().dirty, "new magnitudes are unsaved");
        session.mark_saved("a.json".into(), MessageView::new("event.saved"));
        assert!(session.undo());
        let undone = session.view();
        assert!(undone.dirty, "undoing a saved change is an edit");
        assert_eq!(undone.path.as_deref(), Some("a.json"), "the file stays");
        assert!(undone.events[0].edited);

        let r = session.view().revision;
        session.new_event();
        let fresh = session.view();
        assert!(fresh.revision > r, "a new event is a new revision");
        assert!(!fresh.dirty);
        assert!(fresh.path.is_none());
        assert!(fresh.picks.is_empty());
        assert!(fresh.origin.is_none());
        assert_eq!(fresh.other_picks.len(), 0, "the undone pick is gone");
        let r = fresh.revision;
        assert!(session.set_scope(Some(Scope {
            t0: 0.0,
            t1: 1.0,
            channels: vec![nslc("A")],
        })));
        assert!(session.view().revision > r);
        assert!(!session.view().dirty);
        // An unchanged event keeps its own dirty flag through undo.
        session.select_event("e1");
        assert!(session.undo(), "the new event goes");
        assert_eq!(session.current_id(), "e1");
        assert!(session.view().dirty);
    }

    #[test]
    fn a_catalogue_event_seeds_the_start_and_an_opened_one_keeps_its_state() {
        let mut session = EventSession::default();
        session.place(nslc("A"), Phase::P, 1.0);
        let reference = reference("us7000/abc", 100.0);
        session.add_reference(reference.clone());
        let view = session.view();
        assert!(view.picks.is_empty());
        assert!(!view.dirty);
        assert_eq!(view.reference, Some(reference.clone()));
        assert_eq!(session.event().id, "us7000_abc");
        let start = session.start().unwrap();
        assert_eq!(start.time, 100.0);
        assert_eq!(start.lat, 23.5);
        assert_eq!(start.depth_km, 12.0);
        let entry = view
            .events
            .iter()
            .find(|e| e.id == view.current_id)
            .unwrap();
        assert_eq!(entry.reference.as_deref(), Some("us7000/abc"));
        assert!(entry.edited);
        assert_eq!(view.other_picks.len(), 1, "the earlier event stays");

        let mut event = Event::default();
        event.picks.push(Pick::manual(nslc("B"), Phase::P, 5.0));
        event.origin = Some(located(0.2));
        let scope = Scope {
            t0: 70.0,
            t1: 250.0,
            channels: vec![nslc("A")],
        };
        session.add_opened(
            event,
            SavedState {
                reference: Some(reference),
                source: None,
                scope: Some(scope),
                arrivals: arrival(6.0),
                fallback_1d: true,
                origin_stale: true,
                magnitudes_stale: true,
                magnitude_qualifiers: Vec::new(),
            },
            "x.json".into(),
        );
        let opened = session.view();
        assert_eq!(opened.picks.len(), 1);
        assert!(opened.origin_stale);
        assert!(!opened.magnitudes_stale, "no magnitudes, nothing stale");
        assert!(opened.fallback_1d);
        assert!(!opened.dirty);
        assert_eq!(opened.path.as_deref(), Some("x.json"));
        assert_eq!(*session.overlay().arrivals, arrival(6.0));
        let state = session.saved_state();
        assert!(state.fallback_1d && state.origin_stale);
        assert_eq!(state.arrivals, arrival(6.0));
    }

    #[test]
    fn an_automatic_event_loads_unsaved_and_clean() {
        let mut session = EventSession::default();
        session.place(nslc("A"), Phase::P, 1.0);
        session.mark_saved("old.json".into(), MessageView::new("event.saved"));
        session.place(nslc("B"), Phase::P, 2.0);
        let before = session.revision();
        let mut event = Event {
            id: "20260928182045_10".into(),
            ..Event::default()
        };
        event.picks.push(automatic("C", Phase::P, 5.0));
        let mut origin = located(0.2);
        origin.hypo.time = 1.5;
        origin.hypo.depth_km = 9.0;
        event.origin = Some(origin);
        event.magnitudes.push(magnitude(3.4));
        assert_eq!(session.view().auto_id, None);
        session.add_auto("20260928182045.10", event);
        let view = session.view();
        assert!(view.revision > before);
        assert!(!view.dirty);
        assert!(view.path.is_none());
        assert_eq!(view.auto_id.as_deref(), Some("20260928182045.10"));
        assert!(view.reference.is_none());
        assert_eq!(view.picks.len(), 1);
        assert_eq!(view.magnitudes.len(), 1);
        assert!(view.origin.is_some());
        assert!(!view.origin_stale && !view.magnitudes_stale);
        assert_eq!(session.event().id, "20260928182045_10");
        assert_eq!(session.start().map(|h| h.depth_km), Some(9.0));
        let entry = view
            .events
            .iter()
            .find(|e| e.id == view.current_id)
            .unwrap();
        assert_eq!(entry.magnitude.as_ref().map(|m| m.value), Some(3.4));
        assert_eq!(
            entry.magnitude.as_ref().map(|m| m.mag_type.as_str()),
            Some("ML")
        );
        assert!(entry.edited);

        // Edits, undo/redo and saves keep the automatic id.
        let auto_id = Some("20260928182045.10");
        session.place(nslc("D"), Phase::S, 7.0);
        assert!(session.view().dirty);
        assert_eq!(session.auto_id(), auto_id);
        assert!(session.undo());
        assert_eq!(session.auto_id(), auto_id);
        assert!(session.redo());
        assert_eq!(session.auto_id(), auto_id);
        session.mark_saved("auto.json".into(), MessageView::new("event.saved"));
        let saved = session.view();
        assert_eq!(saved.path.as_deref(), Some("auto.json"));
        assert_eq!(saved.auto_id.as_deref(), auto_id);
        // A save writes the automatic event it reviews.
        let source = Some(EventSource::auto("20260928182045.10"));
        assert_eq!(session.saved_state().source, source);
        // A new event has none; the automatic one keeps it.
        let reviewed = session.current_id().to_string();
        session.new_event();
        assert_eq!(session.view().auto_id, None);
        assert_eq!(session.saved_state().source, None);
        assert_eq!(session.view().events.len(), 3);
        assert!(session.select_event(&reviewed));
        assert_eq!(session.saved_state().source, source);
    }

    #[test]
    fn a_reopened_review_keeps_its_source_but_is_not_the_automatic_event() {
        let mut session = EventSession::default();
        let mut event = Event {
            id: "reviewed".into(),
            ..Event::default()
        };
        event.picks.push(Pick::manual(nslc("A"), Phase::P, 5.0));
        let source = Some(EventSource::auto("20260928182045.10"));
        session.add_opened(
            event.clone(),
            SavedState {
                source: source.clone(),
                ..SavedState::default()
            },
            "reviewed.json".into(),
        );
        // Not opened from the monitor: no `auto_id`, so the live window does
        // not take it for the automatic event itself.
        assert_eq!(session.view().auto_id, None);
        assert_eq!(session.saved_state().source, source);
        // Edits, undo and the next save keep it.
        session.place(nslc("B"), Phase::P, 6.0);
        assert_eq!(session.saved_state().source, source);
        assert!(session.undo());
        assert_eq!(session.saved_state().source, source);
        session.mark_saved("reviewed.json".into(), MessageView::new("event.saved"));
        assert_eq!(session.saved_state().source, source);
        // A file without one opens without one.
        session.add_opened(event, SavedState::default(), "plain.json".into());
        assert_eq!(session.saved_state().source, None);
    }

    fn outcome(session: &EventSession, summary: AutoSummary) -> AutoOutcome {
        AutoOutcome {
            workspace: session.workspace().clone(),
            summary,
        }
    }

    /// The auto-pick result is always stated, with the channels that had no data.
    #[test]
    fn the_auto_pick_result_names_events_picks_and_gaps() {
        let mut session = EventSession::default();
        session.mark_loading();
        session.mark_pending("picking");
        assert_eq!(session.view().message, None, "picking is not loading");
        let found = AutoSummary {
            events: 2,
            associated: 41,
            unassociated: 18,
            created: Vec::new(),
            measured: Vec::new(),
        };
        session.apply_auto(outcome(&session, found.clone()), &[]);
        let view = session.view();
        assert_eq!(
            view.message,
            Some(
                MessageView::new("event.auto_result")
                    .arg("events", 2)
                    .arg("associated", 41)
                    .arg("unassociated", 18)
            )
        );
        assert_eq!((view.associated, view.rejected), (Some(2), Some(18)));
        assert!(view.pending.is_none() && view.progress.is_none());
        let gaps = [nslc("TPUB"), Nslc::new("TW", "TPUB", "", "BHN")];
        session.apply_auto(outcome(&session, found), &gaps);
        assert_eq!(
            session.view().message,
            Some(
                MessageView::new("event.auto_result_missing")
                    .arg("events", 2)
                    .arg("associated", 41)
                    .arg("unassociated", 18)
                    .arg("channels", "TW.TPUB..BHZ, TW.TPUB..BHN")
            )
        );
        let none = AutoSummary {
            unassociated: 3,
            ..AutoSummary::default()
        };
        session.apply_auto(outcome(&session, none.clone()), &[]);
        assert_eq!(
            session.view().message,
            Some(MessageView::new("event.no_earthquake").arg("rejected", 3))
        );
        session.apply_auto(outcome(&session, none), &gaps[..1]);
        assert_eq!(
            session.view().message,
            Some(
                MessageView::new("event.no_earthquake_missing")
                    .arg("rejected", 3)
                    .arg("channels", "TW.TPUB..BHZ")
            )
        );
        let view = session.view();
        assert_eq!((view.associated, view.rejected), (Some(0), Some(3)));
        assert!(!session.undo(), "an unchanged workspace is no undo step");
    }

    #[test]
    fn an_auto_pick_result_is_one_undo_step() {
        let mut session = EventSession::default();
        session.place(nslc("A"), Phase::P, 1.0);
        let before = session.workspace().clone();
        let mut ws = before.clone();
        ws.add_pick(automatic("B", Phase::P, 2.0), None);
        let id = ws.add_with_picks(
            WsEvent {
                dirty: true,
                ..WsEvent::default()
            },
            vec![automatic("C", Phase::P, 3.0)],
        );
        session.apply_auto(
            AutoOutcome {
                workspace: ws,
                summary: AutoSummary {
                    events: 1,
                    associated: 1,
                    unassociated: 1,
                    created: vec![id.clone()],
                    measured: vec![id],
                },
            },
            &[],
        );
        assert_eq!(session.view().events.len(), 2);
        assert_eq!(session.view().unassociated, 1);
        assert!(session.undo());
        assert!(session.workspace().same_content(&before));
    }

    #[test]
    fn an_undetermined_origin_serializes_null() {
        let mut session = EventSession::default();
        session.set_origin(
            Origin {
                rms: f64::NAN,
                erh_km: f64::NAN,
                erz_km: f64::NAN,
                quality: 'D',
                ..Origin::default()
            },
            Vec::new(),
            true,
        );
        let view = session.view();
        assert!(view.origin.as_ref().unwrap().unreliable);
        assert!(view.fallback_1d);
        let json = serde_json::to_string(&view).unwrap();
        assert!(json.contains("\"rms\":null"));
        assert!(!json.contains("NaN"));
    }

    #[test]
    fn a_held_depth_reaches_the_origin_and_the_event_list() {
        use serde_json::json;
        let mut session = EventSession::default();
        let view = |session: &EventSession| {
            let value = serde_json::to_value(session.view()).unwrap();
            (
                value["origin"]["depth_fixed"].clone(),
                value["events"][0]["depth_fixed"].clone(),
                value["origin"]["depth_source"].clone(),
                value["events"][0]["depth_source"].clone(),
            )
        };
        // No origin yet: the event list says free.
        let (_, fixed, _, source) = view(&session);
        assert_eq!((fixed, source), (json!(false), json!("free")));
        session.set_origin(located(0.2), Vec::new(), false);
        assert_eq!(
            view(&session),
            (json!(false), json!(false), json!("free"), json!("free"))
        );
        session.set_origin(
            Origin {
                depth_fixed: true,
                depth_source: DepthSource::SeismicityPrior,
                hypo: Hypocenter {
                    depth_km: 48.6,
                    ..Hypocenter::default()
                },
                ..located(0.2)
            },
            Vec::new(),
            false,
        );
        assert_eq!(
            view(&session),
            (
                json!(true),
                json!(true),
                json!("seismicity_prior"),
                json!("seismicity_prior")
            )
        );
        assert_eq!(session.view().origin.unwrap().depth_km, Some(48.6));
    }

    fn keys(value: &serde_json::Value) -> Vec<String> {
        let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort_unstable();
        keys
    }

    /// Mirrors `EventView`, `PickItem` and `WorkspaceEvent` in `client.ts`.
    #[test]
    fn the_view_has_exactly_the_contract_fields() {
        let mut session = EventSession::default();
        session.place(nslc("A"), Phase::P, 1.0);
        session.add_auto(
            "x",
            Event {
                magnitudes: vec![magnitude(2.5)],
                ..Event::default()
            },
        );
        let value = serde_json::to_value(session.view()).unwrap();
        assert_eq!(
            keys(&value),
            [
                "associated",
                "auto_id",
                "cmt",
                "current_id",
                "dirty",
                "events",
                "fallback_1d",
                "global_stations",
                "magnitudes",
                "magnitudes_stale",
                "measuring",
                "message",
                "origin",
                "origin_stale",
                "other_picks",
                "path",
                "pending",
                "picks",
                "prerequisites",
                "progress",
                "reference",
                "rejected",
                "revision",
                "save_failure",
                "saves",
                "scope",
                "tables",
                "unassociated",
                "wphase",
            ]
        );
        assert_eq!(
            keys(&value["other_picks"][0]),
            [
                "event_id",
                "id",
                "method",
                "nslc",
                "phase",
                "polarity",
                "probability",
                "source",
                "time",
                "uncertainty",
                "weight",
            ]
        );
        assert_eq!(value["other_picks"][0]["event_id"], "e1");
        assert_eq!(value["other_picks"][0]["source"], "Manual");
        assert!(value["other_picks"][0]["probability"].is_null());
        assert_eq!(
            keys(&value["events"][0]),
            [
                "auto_id",
                "depth_fixed",
                "depth_km",
                "depth_source",
                "dirty",
                "edited",
                "id",
                "lat",
                "located",
                "lon",
                "magnitude",
                "n_picks",
                "n_stations",
                "number",
                "origin_stale",
                "path",
                "quality",
                "reference",
                "time",
                "unreliable",
            ]
        );
        let auto = value["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["auto_id"] == "x")
            .unwrap();
        assert_eq!(
            auto["magnitude"],
            serde_json::json!({"value": 2.5, "type": "ML", "lower_bound": false})
        );
        assert_eq!(value["current_id"], auto["id"]);
        assert_eq!(value["unassociated"], 0);
    }

    #[test]
    fn methods_name_the_picker() {
        let auto = PickSource::Ml(qn_picker::PhaseNet::MODEL_NAME.into());
        assert_eq!(source_name(&PickSource::Manual), "Manual");
        assert_eq!(source_name(&auto), "Automatic");
        assert_eq!(method_name(&PickSource::Manual), "manual");
        assert_eq!(method_name(&auto), "auto");
        // Any automatic picker is presented as the automatic picker.
        assert_eq!(method_name(&PickSource::Ml("EQT".into())), "auto");
    }

    #[test]
    fn table_progress_does_not_mark_the_event_busy() {
        let mut session = EventSession::default();
        session.set_tables(TableView {
            requested: 4,
            pending: 4,
            building: 1,
            ..TableView::default()
        });
        let view = session.view();
        assert_eq!(view.pending, None);
        assert_eq!(view.tables.pending, 4);
        assert_eq!(view.tables.building, 1);

        session.mark_pending("picking");
        let next = TableView {
            requested: 4,
            ready: 1,
            pending: 2,
            building: 1,
            ..TableView::default()
        };
        assert!(session.tables_changed(next));
        assert_eq!(session.view().pending.as_deref(), Some("picking"));
        assert_eq!(session.view().tables, next);
        assert!(!session.tables_changed(next));
        assert_eq!(session.view().pending.as_deref(), Some("picking"));
        assert!(session.view().progress.is_none());
        session.new_event();
        assert_eq!(
            session.view().tables,
            next,
            "table progress outlives the event"
        );
    }

    #[test]
    fn a_running_job_is_busy_until_it_is_cancelled() {
        let mut session = EventSession::default();
        session.mark_pending("locating");
        session.set_progress("locating", 0, 0);
        let view = session.view();
        assert_eq!(view.pending.as_deref(), Some("locating"));
        let progress = view.progress.unwrap();
        assert_eq!(progress.stage, "locating");
        assert_eq!(progress.total, 0);
        assert_eq!(view.prerequisites.locate.unwrap().key, "event.busy");
        assert_eq!(view.prerequisites.autopick.unwrap().key, "event.busy");
        assert_eq!(view.prerequisites.magnitudes.unwrap().key, "event.busy");
        session.place(nslc("NACB"), Phase::P, 1.0);
        session.finish_cancelled();
        let done = session.view();
        assert!(done.pending.is_none());
        assert!(done.progress.is_none());
        assert_eq!(done.message.unwrap().key, "event.cancelled");
        assert_eq!(done.picks.len(), 1, "cancelling does not drop picks");
        assert!(done.prerequisites.locate.unwrap().key != "event.busy");
    }

    fn picking_session() -> EventSession {
        let mut session = EventSession::default();
        let channels = ["NACB", "SSLB"]
            .iter()
            .flat_map(|sta| ["BHZ", "BHN", "BHE"].map(|cha| Nslc::new("TW", sta, "", cha)))
            .chain([Nslc::new("IU", "TATO", "00", "BHZ")])
            .collect();
        session.set_scope(Some(Scope {
            t0: 100.0,
            t1: 250.0,
            channels,
        }));
        session.mark_pending("picking");
        session.set_progress("picking", 0, 3);
        session.start_rows();
        session
    }

    fn row<'a>(view: &'a EventView, station: &str) -> &'a ProgressRow {
        view.progress
            .as_ref()
            .and_then(|p| p.rows.iter().find(|row| row.station == station))
            .unwrap_or_else(|| panic!("no row for {station}"))
    }

    #[test]
    fn picking_rows_start_waiting_one_per_scope_station() {
        let session = picking_session();
        let view = session.view();
        let rows = &view.progress.as_ref().unwrap().rows;
        let names: Vec<&str> = rows.iter().map(|row| row.station.as_str()).collect();
        assert_eq!(names, ["IU.TATO", "TW.NACB", "TW.SSLB"]);
        assert!(
            rows.iter().all(|row| row.state == RowState::Waiting
                && row.t.is_none()
                && row.error.is_none())
        );
        let json = serde_json::to_value(&view.progress).unwrap();
        assert_eq!(
            json["rows"][0],
            serde_json::json!({"station": "IU.TATO", "state": "waiting", "t": null, "error": null})
        );
    }

    #[test]
    fn a_row_only_moves_forward_and_stays_in_the_scope() {
        let mut session = picking_session();
        assert!(session.update_row("TW.NACB", RowUpdate::Started));
        assert_eq!(row(&session.view(), "TW.NACB").state, RowState::Running);
        assert!(session.update_row("TW.NACB", RowUpdate::ReadTo(130.0)));
        assert!(
            !session.update_row("TW.NACB", RowUpdate::ReadTo(120.0)),
            "t never goes back"
        );
        assert!(!session.update_row("TW.NACB", RowUpdate::ReadTo(f64::NAN)));
        assert_eq!(row(&session.view(), "TW.NACB").t, Some(130.0));
        assert!(session.update_row("TW.NACB", RowUpdate::ReadTo(400.0)));
        assert_eq!(
            row(&session.view(), "TW.NACB").t,
            Some(250.0),
            "clamped to t1"
        );
        assert!(session.update_row("TW.SSLB", RowUpdate::ReadTo(50.0)));
        let sslb = row(&session.view(), "TW.SSLB").clone();
        assert_eq!((sslb.state, sslb.t), (RowState::Running, Some(100.0)));

        let done = |session: &EventSession| session.view().progress.unwrap().done;
        assert_eq!(done(&session), 0, "positions are not finished stations");
        assert!(session.update_row("TW.NACB", RowUpdate::Done));
        assert_eq!(done(&session), 1, "the row and its count change together");
        assert!(!session.update_row("TW.NACB", RowUpdate::ReadTo(260.0)));
        assert!(!session.update_row("TW.NACB", RowUpdate::Started));
        let nacb = row(&session.view(), "TW.NACB").clone();
        assert_eq!((nacb.state, nacb.error), (RowState::Done, None));

        assert!(session.update_row("TW.SSLB", RowUpdate::Failed("rate 1 Hz".into())));
        assert_eq!(done(&session), 2);
        let sslb = row(&session.view(), "TW.SSLB").clone();
        assert_eq!(sslb.state, RowState::Failed);
        assert_eq!(sslb.error.as_deref(), Some("rate 1 Hz"));
        assert_eq!(row(&session.view(), "IU.TATO").state, RowState::Waiting);

        // A second instrument of a finished station still counts; its row
        // stays as the first left it. The count never passes the total.
        assert!(session.update_row("TW.NACB", RowUpdate::Failed("late".into())));
        assert_eq!(row(&session.view(), "TW.NACB").state, RowState::Done);
        assert_eq!(done(&session), 3);
        assert!(session.update_row("TW.SSLB", RowUpdate::Done));
        assert_eq!(done(&session), 3, "capped at total");

        // A station the scope did not list still gets a row.
        assert!(session.update_row("TW.KMNB", RowUpdate::Started));
        assert_eq!(row(&session.view(), "TW.KMNB").state, RowState::Running);
    }

    #[test]
    fn rows_stay_with_their_stage_and_go_with_the_job() {
        let mut session = picking_session();
        session.update_row("TW.NACB", RowUpdate::ReadTo(140.0));
        session.set_progress("picking", 1, 3);
        assert_eq!(
            row(&session.view(), "TW.NACB").t,
            Some(140.0),
            "a count keeps rows"
        );
        session.set_progress("associating", 0, 0);
        assert!(session.view().progress.unwrap().rows.is_empty());
        assert!(
            !session.update_row("TW.NACB", RowUpdate::Done),
            "no rows outside picking"
        );
        session.set_progress("picking", 0, 3);
        session.start_rows();
        session.finish_cancelled();
        assert!(session.view().progress.is_none());
        assert!(!session.update_row("TW.NACB", RowUpdate::Started));
        let mut idle = EventSession::default();
        idle.start_rows();
        assert!(idle.view().progress.is_none(), "no stage, no rows");
    }

    #[test]
    fn new_event_drops_blank_left_behind_instead_of_piling_up_empty_events() {
        let mut session = EventSession::default();
        assert_eq!(session.view().events.len(), 1);
        for _ in 0..5 {
            session.new_event();
        }
        assert_eq!(
            session.view().events.len(),
            1,
            "repeated new_event on blank events must never pile up #2 #3 #4 #5"
        );
    }

    /// The magnitudes follow their inputs, so a measurement repeating
    /// what the event holds leaves a saved event saved; a new value, or
    /// magnitudes gone stale, make it dirty.
    #[test]
    fn measuring_the_same_magnitudes_leaves_the_event_saved() {
        let mut session = EventSession::default();
        let target = session.current_id().to_string();
        let measured = |value: f64| MagnitudeOutcome {
            magnitudes: vec![magnitude(value)],
            ..MagnitudeOutcome::default()
        };
        session.set_magnitudes_and_cmt_for(&target, measured(3.4));
        session.mark_saved("a.json".into(), MessageView::new("event.saved"));
        session.set_magnitudes_and_cmt_for(&target, measured(3.4));
        assert!(!session.is_dirty(), "the same values");
        session.set_magnitudes_and_cmt_for(&target, measured(3.5));
        assert!(session.is_dirty(), "a new value");
        session.mark_saved("a.json".into(), MessageView::new("event.saved"));
        if let Some(event) = session.ws.event_mut(&target) {
            event.magnitudes_stale = true;
        }
        session.set_magnitudes_and_cmt_for(&target, measured(3.5));
        assert!(session.is_dirty(), "stale before");
        assert!(!session.view().magnitudes_stale);
    }

    #[test]
    fn set_origin_and_magnitudes_for_applies_both_atomically() {
        let mut session = EventSession::default();
        let target = session.current_id().to_string();
        let mut origin = Origin::default();
        origin.hypo.lat = 23.8;
        origin.hypo.lon = 121.5;
        origin.hypo.depth_km = 12.0;
        let mag = Magnitude {
            mag_type: qn_core::MagType::ML,
            value: 3.4,
            uncertainty: 0.12,
            station_magnitudes: Vec::new(),
        };
        session.set_origin_and_magnitudes_for(
            &target,
            origin.clone(),
            Vec::new(),
            false,
            MagnitudeOutcome {
                magnitudes: vec![mag],
                ..MagnitudeOutcome::default()
            },
        );
        let view = session.view();
        assert!(view.origin.is_some());
        assert_eq!(view.magnitudes.len(), 1);
        assert_eq!(view.magnitudes[0].mag_type, "ML");
        assert!(!view.magnitudes_stale);

        // Relocating without traces preserves stale flag on prior magnitudes and keeps fallback_1d.
        session.set_origin_and_magnitudes_for(
            &target,
            origin,
            Vec::new(),
            true,
            MagnitudeOutcome::default(),
        );
        let after = session.view();
        assert!(after.fallback_1d);
        assert!(after.magnitudes_stale);
        assert_eq!(after.magnitudes.len(), 1);
    }

    /// The 2026-12-18 M7.1 off Hokkaido as the app measured it: Mw 6.58
    /// and Mpd 6.30 are lower bounds in the magnitude table, the event list
    /// and the JSON; an ML there is out of region; a save carries the
    /// measured flags and an open restores them.
    #[test]
    fn magnitude_views_carry_lower_bounds_and_the_region() {
        use qn_core::MagType;
        use qn_pipeline::magnitude::BoundReason;
        let mut session = EventSession::default();
        let target = session.current_id().to_string();
        let mut origin = Origin::default();
        origin.hypo.lat = 43.5647;
        origin.hypo.lon = 146.4911;
        origin.hypo.depth_km = 51.5;
        let mag = |mag_type: MagType, value: f64| Magnitude {
            mag_type,
            value,
            uncertainty: 0.3,
            station_magnitudes: Vec::new(),
        };
        let measured =
            MagnitudeQualifier::new(MagType::Mw, Some(BoundReason::SpectralSaturation), false);
        session.set_origin_and_magnitudes_for(
            &target,
            origin,
            Vec::new(),
            false,
            MagnitudeOutcome {
                magnitudes: vec![
                    mag(MagType::Mw, 6.58),
                    mag(MagType::Mpd, 6.30),
                    mag(MagType::ML, 5.2),
                ],
                qualifiers: vec![measured.clone()],
                ..MagnitudeOutcome::default()
            },
        );
        let view = session.view();
        let row = |t: &str| view.magnitudes.iter().find(|m| m.mag_type == t).unwrap();
        assert!(row("Mw").lower_bound && !row("Mw").out_of_region);
        assert_eq!(
            row("Mw").bound_reason.as_deref(),
            Some("spectral_saturation")
        );
        assert_eq!(row("Mpd").bound_reason.as_deref(), Some("pd_saturation"));
        assert!(!row("ML").lower_bound && row("ML").out_of_region);
        assert_eq!(row("ML").bound_reason, None);
        // The list shows ML (measured) and it is not a lower bound; Mw alone
        // is. The ML row alone is the preferred one.
        let listed = view.events[0].magnitude.clone().unwrap();
        assert_eq!(
            (listed.mag_type.as_str(), listed.lower_bound),
            ("ML", false)
        );
        let preferred: Vec<&str> = view
            .magnitudes
            .iter()
            .filter(|m| m.preferred)
            .map(|m| m.mag_type.as_str())
            .collect();
        assert_eq!(preferred, ["ML"]);
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(json["magnitudes"][0]["lower_bound"], true);
        assert_eq!(json["magnitudes"][0]["bound_reason"], "spectral_saturation");
        assert_eq!(json["magnitudes"][0]["preferred"], false);
        assert_eq!(json["magnitudes"][2]["out_of_region"], true);
        assert_eq!(json["magnitudes"][2]["preferred"], true);
        assert_eq!(json["events"][0]["magnitude"]["lower_bound"], false);
        let flagged: Vec<String> = session
            .magnitude_flags()
            .iter()
            .map(|q| q.mag_type.clone())
            .collect();
        assert_eq!(
            flagged,
            ["Mw", "Mpd", "ML"],
            "every flagged one, for exports"
        );
        let state = session.saved_state();
        assert_eq!(state.magnitude_qualifiers, vec![measured.clone()]);
        let event = session.event();
        let mut opened = EventSession::default();
        opened.add_opened(event, state, "hokkaido.json".into());
        assert_eq!(opened.saved_state().magnitude_qualifiers, vec![measured]);
        let mut mw_only = EventSession::default();
        mw_only.set_magnitudes(vec![mag(MagType::Mw, 6.58)]);
        let listed = mw_only.view().events[0].magnitude.clone().unwrap();
        assert_eq!((listed.mag_type.as_str(), listed.lower_bound), ("Mw", true));
    }

    /// Each reason a magnitude may be inaccurate becomes one sentence for
    /// the page, its numbers formatted.
    #[test]
    fn warning_messages_format_their_numbers() {
        let msg = |w: WarningReason| {
            let m = warning_message(&w);
            let args: Vec<String> = m.args.iter().map(|(k, v)| format!("{k}={v}")).collect();
            (m.key, args.join(" "))
        };
        assert_eq!(
            msg(WarningReason::ShortWindow {
                short: 12,
                n: 37,
                duration_s: 10.327
            }),
            (
                "event.mag_warning.short_window".into(),
                "duration=10.3 n=37 short=12".into()
            )
        );
        assert_eq!(
            msg(WarningReason::MomentMismatch {
                median: 6.68,
                diff: 0.3800000001,
                count: 2
            }),
            (
                "event.mag_warning.moment_mismatch".into(),
                "count=2 diff=0.38 median=6.68".into()
            )
        );
        assert_eq!(
            msg(WarningReason::BelowLowerBound {
                scale: "Mpd".into(),
                bound: 6.55,
                diff: 0.25
            }),
            (
                "event.mag_warning.below_lower_bound".into(),
                "bound=6.55 diff=0.25 scale=Mpd".into()
            )
        );
        assert_eq!(
            msg(WarningReason::NearRupture {
                near: 5,
                n: 40,
                length_km: 30.43,
                magnitude: 6.65
            }),
            (
                "event.mag_warning.near_rupture".into(),
                "length=30 magnitude=6.65 n=40 near=5".into()
            )
        );
        assert_eq!(
            msg(WarningReason::Scatter {
                sigma: 0.404,
                n: 40
            }),
            ("event.mag_warning.scatter".into(), "n=40 sigma=0.40".into())
        );
        assert_eq!(
            msg(WarningReason::FewStations { n: 2 }),
            ("event.mag_warning.few_stations".into(), "n=2".into())
        );
    }

    /// The 2026-07-28 Kumamoto Mww 6.8: the table rows carry their warnings
    /// (Mw a lower bound and flagged, Mj flagged, Mwp clean); the headline
    /// is the clean Mwp, so the list's carries none; without the
    /// teleseismic scales the flagged Mj heads and the list carries its
    /// warnings. Rows without warnings send none.
    #[test]
    fn magnitude_views_carry_warnings() {
        use qn_core::{MagType, StationId, StationMagnitude};
        use qn_pipeline::magnitude::BoundReason;
        let counted = |mag_type: MagType, value: f64, n: usize| Magnitude {
            mag_type,
            value,
            uncertainty: 0.2,
            station_magnitudes: (0..n)
                .map(|i| StationMagnitude {
                    station: StationId::new("JP", &format!("S{i}")),
                    channel: "HN?".into(),
                    mag_type,
                    value,
                    amplitude: f64::NAN,
                    period: None,
                    distance_km: 50.0,
                    used: true,
                })
                .collect(),
        };
        let mut mw =
            MagnitudeQualifier::new(MagType::Mw, Some(BoundReason::StressDropImplausible), false);
        mw.warnings = vec![WarningReason::MomentMismatch {
            median: 6.68,
            diff: 0.38,
            count: 2,
        }];
        let mut mj = MagnitudeQualifier::new(MagType::Mj, None, false);
        mj.warnings = vec![WarningReason::Scatter { sigma: 0.4, n: 40 }];
        let mut origin = Origin::default();
        origin.hypo.lat = 32.639;
        origin.hypo.lon = 130.665;
        origin.hypo.depth_km = 11.0;
        let session_with = |mags: Vec<Magnitude>| {
            let mut session = EventSession::default();
            let target = session.current_id().to_string();
            session.set_origin_and_magnitudes_for(
                &target,
                origin.clone(),
                Vec::new(),
                false,
                MagnitudeOutcome {
                    magnitudes: mags,
                    qualifiers: vec![mw.clone(), mj.clone()],
                    ..MagnitudeOutcome::default()
                },
            );
            session
        };
        let session = session_with(vec![
            counted(MagType::Mw, 6.30, 37),
            counted(MagType::Mj, 6.82, 40),
            counted(MagType::Mwp, 6.65, 16),
        ]);
        let view = session.view();
        let row = |t: &str| view.magnitudes.iter().find(|m| m.mag_type == t).unwrap();
        let keys = |w: &[MessageView]| -> Vec<String> { w.iter().map(|m| m.key.clone()).collect() };
        assert!(row("Mw").lower_bound);
        assert_eq!(
            keys(&row("Mw").warnings),
            ["event.mag_warning.moment_mismatch"]
        );
        assert_eq!(row("Mw").warnings[0].args["median"], "6.68");
        assert_eq!(keys(&row("Mj").warnings), ["event.mag_warning.scatter"]);
        assert!(row("Mwp").warnings.is_empty() && row("Mwp").preferred);
        let listed = view.events[0].magnitude.clone().unwrap();
        assert_eq!(listed.mag_type, "Mwp");
        assert!(listed.warnings.is_empty());
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(
            json["magnitudes"][0]["warnings"][0]["key"],
            "event.mag_warning.moment_mismatch"
        );
        assert!(json["magnitudes"][2].get("warnings").is_none());
        assert!(json["events"][0]["magnitude"].get("warnings").is_none());
        // Offline: the flagged Mj heads, and the list says why.
        let session = session_with(vec![
            counted(MagType::Mw, 6.30, 37),
            counted(MagType::Mj, 6.82, 40),
        ]);
        let view = session.view();
        let listed = view.events[0].magnitude.clone().unwrap();
        assert_eq!(listed.mag_type, "Mj");
        assert_eq!(keys(&listed.warnings), ["event.mag_warning.scatter"]);
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(
            json["events"][0]["magnitude"]["warnings"][0]["args"]["sigma"],
            "0.40"
        );
        // A save keeps the warnings.
        assert_eq!(
            session.saved_state().magnitude_qualifiers,
            vec![mw.clone(), mj.clone()]
        );
    }

    /// The view marks the headline row and the list carries the same one:
    /// without ML or a local Mw, an Mwp of 6.5 or more from four stations
    /// heads the Mj (the 2026-12-18 Hokkaido event: Mj 7.51, Mwp 7.15, Mwpd
    /// 7.11).
    #[test]
    fn the_view_marks_the_headline_row() {
        use qn_core::{MagType, StationId, StationMagnitude};
        let mag = |mag_type: MagType, value: f64, n: usize| Magnitude {
            mag_type,
            value,
            uncertainty: 0.1,
            station_magnitudes: (0..n)
                .map(|i| StationMagnitude {
                    station: StationId::new("IU", &format!("S{i}")),
                    channel: "BHZ".into(),
                    mag_type,
                    value,
                    amplitude: f64::NAN,
                    period: None,
                    distance_km: 5_000.0,
                    used: true,
                })
                .collect(),
        };
        let mut session = EventSession::default();
        assert!(session.view().magnitudes.is_empty());
        session.set_magnitudes(vec![
            mag(MagType::Mj, 7.51, 20),
            mag(MagType::Mwp, 7.15, 30),
            mag(MagType::Mwpd, 7.11, 30),
        ]);
        let view = session.view();
        let preferred: Vec<(&str, bool)> = view
            .magnitudes
            .iter()
            .map(|m| (m.mag_type.as_str(), m.preferred))
            .collect();
        assert_eq!(preferred, [("Mj", false), ("Mwp", true), ("Mwpd", false)]);
        let listed = view.events[0].magnitude.clone().unwrap();
        assert_eq!((listed.mag_type.as_str(), listed.value), ("Mwp", 7.15));
        // Three stations are too few: the Mj again.
        session.set_magnitudes(vec![mag(MagType::Mj, 7.51, 20), mag(MagType::Mwp, 7.15, 3)]);
        let view = session.view();
        assert!(view.magnitudes[0].preferred && !view.magnitudes[1].preferred);
    }

    /// The frames see the current epicentre from each located station: an
    /// epicentre one degree east of a station lies at back azimuth 90°, one
    /// degree north at 0°, about 111 km away. No origin, no bearings; new
    /// stations reach the cached overlay.
    #[test]
    fn the_overlay_carries_each_station_s_bearing_to_the_epicentre() {
        let mut session = EventSession::default();
        let west = Station::new("TW", "WEST", 23.0, 120.0, 0.0);
        let south = Station::new("TW", "SOUT", 22.0, 121.0, 0.0);
        let lost = Station::new("TW", "LOST", f64::NAN, 121.0, 0.0);
        session.set_frame_stations(&[west.clone(), south.clone(), lost]);
        assert!(session.frame_overlay().bearings.is_empty(), "no origin yet");
        let mut origin = located(0.1);
        origin.hypo.lat = 23.0;
        origin.hypo.lon = 121.0;
        session.set_origin(origin, Vec::new(), false);
        let overlay = session.frame_overlay().clone();
        assert_eq!(
            overlay.bearings.len(),
            2,
            "the station without coordinates is left out"
        );
        let from_west = overlay.bearing(&west.id).unwrap();
        assert!(
            (from_west.back_azimuth_deg - 90.0).abs() < 0.3,
            "{from_west:?}"
        );
        assert!((from_west.distance_km - 102.4).abs() < 1.0, "{from_west:?}");
        let from_south = overlay.bearing(&south.id).unwrap();
        assert!(from_south.back_azimuth_deg.abs() < 1e-6, "{from_south:?}");
        assert!(
            (from_south.distance_km - 111.2).abs() < 0.5,
            "{from_south:?}"
        );
        assert_eq!(overlay.bearing(&StationId::new("TW", "LOST")), None);

        let east = Station::new("TW", "EAST", 23.0, 122.0, 0.0);
        session.set_frame_stations(&[west, south, east.clone()]);
        let from_east = session.frame_overlay().bearing(&east.id).unwrap();
        assert!(
            (from_east.back_azimuth_deg - 270.0).abs() < 0.3,
            "{from_east:?}"
        );
    }

    /// What the frames would draw from the cache, primed before a call.
    fn cached_overlay(session: &EventSession) -> FrameOverlay {
        session.frame_overlay().clone()
    }

    /// Runs `call`: either the revision moves on, or the overlay is the one
    /// cached before the call. Then the cache is the fresh overlay.
    fn overlay_step(session: &mut EventSession, what: &str, call: impl FnOnce(&mut EventSession)) {
        let before = cached_overlay(session);
        let revision = session.revision();
        call(session);
        let fresh = session.overlay();
        if session.revision() == revision {
            assert_eq!(
                fresh, before,
                "{what} changed the overlay without a new revision"
            );
        }
        assert_eq!(cached_overlay(session), fresh, "{what}: stale overlay");
    }

    /// The frames' overlay is cached on the revision, so every call that
    /// changes the current event's picks or arrivals, or which event is
    /// current, must also move the revision on.
    #[test]
    fn the_overlay_never_changes_without_a_new_revision() {
        let mut session = EventSession::default();
        let s = &mut session;
        overlay_step(s, "place A", |s| {
            s.place(nslc("A"), Phase::P, 10.0);
        });
        for (sta, phase, t) in [
            ("B", Phase::P, 11.0),
            ("C", Phase::S, 12.0),
            ("D", Phase::P, 13.0),
        ] {
            overlay_step(s, "place", |s| {
                s.place(nslc(sta), phase, t);
            });
        }
        overlay_step(s, "place A again", |s| {
            s.place(nslc("A"), Phase::P, 10.0);
        });
        let a = pick_id(s, "A", Phase::P, Some("e1"));
        let c = pick_id(s, "C", Phase::S, Some("e1"));
        let d = pick_id(s, "D", Phase::P, Some("e1"));
        for time in [10.5, 10.5] {
            overlay_step(s, "move_pick", |s| {
                s.move_pick(&a, time);
            });
        }
        overlay_step(s, "move_pick missing", |s| {
            s.move_pick("p999", 1.0);
        });
        for phase in [Phase::P, Phase::P, Phase::S] {
            overlay_step(s, "set_phase", |s| {
                s.set_phase(&c, phase);
            });
        }
        for value in [0.05, 0.05] {
            overlay_step(s, "set_uncertainty", |s| {
                s.set_uncertainty(&a, value);
            });
        }
        for polarity in [Polarity::Up, Polarity::Up, Polarity::Down] {
            overlay_step(s, "set_polarity", |s| {
                s.set_polarity(&a, polarity);
            });
        }
        for weight in [2, 2, 0] {
            overlay_step(s, "set_weight", |s| {
                s.set_weight(&a, weight);
            });
        }
        overlay_step(s, "unassociate", |s| {
            s.unassociate_pick(&d);
        });
        overlay_step(s, "unassociate again", |s| {
            s.unassociate_pick(&d);
        });
        overlay_step(s, "associate", |s| {
            s.associate_pick(&d);
        });
        overlay_step(s, "associate again", |s| {
            s.associate_pick(&d);
        });
        let scope = Scope {
            t0: 0.0,
            t1: 100.0,
            channels: vec![nslc("A")],
        };
        for scope in [Some(scope.clone()), Some(scope), None] {
            overlay_step(s, "set_scope", |s| {
                s.set_scope(scope);
            });
        }
        overlay_step(s, "grow_scope", |s| {
            s.grow_scope(&nslc("B"), &[], 1_000.0);
        });
        overlay_step(s, "set_origin", |s| {
            s.set_origin(located(0.1), arrival(10.2), false);
        });
        let current = s.current_id().to_string();
        overlay_step(s, "set_origin_for", |s| {
            s.set_origin_for(&current, located(0.2), arrival(10.3), true);
        });
        overlay_step(s, "set_origin_and_magnitudes_for", |s| {
            s.set_origin_and_magnitudes_for(
                &current,
                located(0.3),
                arrival(10.4),
                false,
                MagnitudeOutcome {
                    magnitudes: vec![magnitude(3.0)],
                    ..MagnitudeOutcome::default()
                },
            );
        });
        overlay_step(s, "set_magnitudes", |s| {
            s.set_magnitudes(vec![magnitude(3.1)])
        });
        overlay_step(s, "set_magnitudes_for", |s| {
            s.set_magnitudes_for(&current, vec![magnitude(3.2)]);
        });
        overlay_step(s, "set_magnitudes_and_cmt_for", |s| {
            s.set_magnitudes_and_cmt_for(&current, MagnitudeOutcome::default());
        });
        overlay_step(s, "mark_loading", |s| {
            s.mark_loading();
        });
        overlay_step(s, "mark_pending", |s| s.mark_pending("picking"));
        overlay_step(s, "set_progress", |s| s.set_progress("picking", 1, 3));
        overlay_step(s, "start_rows", EventSession::start_rows);
        for update in [
            RowUpdate::Started,
            RowUpdate::ReadTo(50.0),
            RowUpdate::Done,
            RowUpdate::Done,
            RowUpdate::Failed("x".into()),
        ] {
            overlay_step(s, "update_row", |s| {
                s.update_row("TW.A", update);
            });
        }
        overlay_step(s, "stop_running", EventSession::stop_running);
        overlay_step(s, "finish_cancelled", EventSession::finish_cancelled);
        overlay_step(s, "set_message", |s| s.set_message(MessageView::new("x")));
        overlay_step(s, "note", |s| s.note(MessageView::new("y")));
        overlay_step(s, "fail", |s| s.fail(MessageView::new("z")));
        let tables = TableView {
            requested: 2,
            ..TableView::default()
        };
        for tables in [tables, tables] {
            overlay_step(s, "set_tables", |s| s.set_tables(tables));
        }
        for tables in [TableView::default(), TableView::default()] {
            overlay_step(s, "tables_changed", |s| {
                s.tables_changed(tables);
            });
        }
        overlay_step(s, "flags", |s| {
            s.autopick = true;
            s.magnitudes_waiting = true;
        });
        overlay_step(s, "mark_saved", |s| {
            s.mark_saved("a.json".into(), MessageView::new("event.saved"));
        });
        for _ in 0..2 {
            overlay_step(s, "ensure_id", |s| {
                s.ensure_id(|| "named".into());
            });
        }

        // Which event is current.
        overlay_step(s, "new_event", |s| {
            s.new_event();
        });
        let fresh = s.current_id().to_string();
        overlay_step(s, "place on the new event", |s| {
            s.place(nslc("E"), Phase::P, 20.0);
        });
        overlay_step(s, "set_origin_for another event", |s| {
            s.set_origin_for("e1", located(0.4), arrival(10.6), false);
        });
        for id in ["e1", "e1", "e999", fresh.as_str()] {
            overlay_step(s, "select_event", |s| {
                s.select_event(id);
            });
        }
        for _ in 0..2 {
            overlay_step(s, "add_reference", |s| {
                s.add_reference(reference("us1", 50.0));
            });
            overlay_step(s, "select e1", |s| {
                s.select_event("e1");
            });
        }
        let mut opened = Event {
            id: "saved".into(),
            ..Event::default()
        };
        opened.picks.push(Pick::manual(nslc("F"), Phase::P, 30.0));
        opened.picks.push(Pick::manual(nslc("A"), Phase::P, 10.5));
        let state = SavedState {
            arrivals: arrival(30.5),
            ..SavedState::default()
        };
        for _ in 0..2 {
            overlay_step(s, "add_opened", |s| {
                s.add_opened(opened.clone(), state.clone(), "b.json".into());
            });
            overlay_step(s, "select e1", |s| {
                s.select_event("e1");
            });
        }
        let auto = Event {
            id: "auto".into(),
            picks: vec![automatic("G", Phase::P, 40.0)],
            ..Event::default()
        };
        for _ in 0..2 {
            overlay_step(s, "add_auto", |s| {
                s.add_auto("auto.1", auto.clone());
            });
        }

        // Whole-workspace changes.
        let same = outcome(s, AutoSummary::default());
        overlay_step(s, "apply_auto unchanged", |s| s.apply_auto(same, &[]));
        let mut ws = s.workspace().clone();
        let current = s.current_id().to_string();
        ws.add_pick(automatic("H", Phase::P, 41.0), Some(current));
        let changed = AutoOutcome {
            workspace: ws,
            summary: AutoSummary::default(),
        };
        overlay_step(s, "apply_auto", |s| s.apply_auto(changed, &[]));
        for _ in 0..3 {
            overlay_step(s, "undo", |s| {
                s.undo();
            });
        }
        for _ in 0..4 {
            overlay_step(s, "redo", |s| {
                s.redo();
            });
        }
        while s.undo() {}
        overlay_step(s, "undo with nothing left", |s| {
            s.undo();
        });
        while s.redo() {}
        overlay_step(s, "redo with nothing left", |s| {
            s.redo();
        });
        let g = pick_id(s, "G", Phase::P, Some(s.current_id()));
        overlay_step(s, "delete_pick", |s| {
            s.delete_pick(&g);
        });
        overlay_step(s, "delete_pick missing", |s| {
            s.delete_pick(&g);
        });
        let current = s.current_id().to_string();
        overlay_step(s, "remove_event keeping picks", |s| {
            s.remove_event(&current, true);
        });
        let current = s.current_id().to_string();
        overlay_step(s, "remove_event", |s| {
            s.remove_event(&current, false);
        });
        overlay_step(s, "remove_event missing", |s| {
            s.remove_event("e999", false);
        });
        for _ in 0..2 {
            overlay_step(s, "clear_workspace", EventSession::clear_workspace);
        }
    }
}
