//! The unattended automatic monitor (SeisComP-style: scautopick →
//! scautoloc → scmag → scevent), as a state machine the caller drives.
//!
//! Every cycle ([`Monitor::step`], every [`MonitorConfig::step_s`]):
//!
//! 1. *Pick.* The live traces are grouped into one instrument per station
//!    ([`crate::grouping`]). PhaseNet keeps a [`qn_picker::StreamState`] per
//!    instrument and runs [`PhaseNet::pick_stream`]: windows on an absolute
//!    grid, each preprocessed from 20 s before it and run once, picks
//!    committed one window plus 3 s behind the data, so the picks do not
//!    depend on the cycle's cadence and none sits at the start of a cut. A
//!    gap or time going backwards restarts the stream at the new data. New
//!    picks merge into the [`PickPool`]: the same station and phase within
//!    [`MonitorConfig::dedupe_s`] is one pick, the higher probability kept;
//!    picks older than [`MonitorConfig::pool_keep_s`] are dropped.
//! 2. *Close.* Open events whose origin time is before `now − window_s`
//!    are closed for good: final when they were matched in each of their
//!    last [`MonitorConfig::withdraw_after`] cycles, else withdrawn (a ghost
//!    flickering at the window's edge never becomes final).
//! 3. *Associate and locate* the pool's picks within `[now − window_s, now]`
//!    ([`crate::workflow::associate_and_judge`]), each candidate judged by
//!    the likelihood ratio (`docs/ASSOCIATION.md`) over this cycle's
//!    evidence: every station's latest data and Pd noise from the traces,
//!    the Pd of the P picks, the pool's pick rates, and `window_s` as the
//!    Occam factor's time range ([`StepReport::judged`]) — unless fewer than
//!    [`MonitorConfig::min_stations`] instruments have data
//!    ([`StepReport::no_data`]).
//! 4. *Track* the solutions ([`Tracker::track`]): matched and changed →
//!    updated, unmatched → created, open and missing for
//!    [`MonitorConfig::withdraw_after`] cycles → withdrawn, a match to a
//!    final event (or a withdrawn one out of the window) → ignored. A
//!    withdrawn event inside the window that is matched again reopens, and
//!    needs `withdraw_after` matched cycles in a row again to become final.
//!    Created and updated events get their magnitudes
//!    (with [`MonitorConfig::magnitude`], measured by
//!    [`crate::magnitude::compute_magnitudes`]).
//!
//! Alongside, a teleseismic sentinel ([`teleseism`]) locates distant
//! earthquakes from the P picks of stations beyond the associator's reach
//! ([`StepReport::teleseisms`]); while one is active, an accepted local
//! candidate made of its predicted P and S is not an event
//! ([`StepReport::teleseismic_rejected`]). Every event carries a plane-wave
//! fit of its P ([`qn_core::Detection::plane_wave`]), flagged when the
//! front looks teleseismic.
//!
//! The monitor keeps no clock: `now` is the caller's (the engine clock, or a
//! replay's). Persist each [`EventChange`] with [`auto_event_xml`] and read
//! the files back with [`parse_auto_event_xml`] and [`Monitor::restore`].

mod pool;
pub mod teleseism;
mod tracker;
mod xml;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use std::sync::atomic::{AtomicUsize, Ordering};

use qn_core::traveltime::{Source, TravelTimeModel};
use qn_core::{Epoch, Event, MagType, Magnitude, Origin, Phase, Pick, StationId, Trace};
use qn_magnitude::{GfStore, MagnitudeConfig, MagnitudeInput, measure_cmt};
use qn_picker::{PhaseNet, StreamState};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

pub use pool::PickPool;
pub use teleseism::{TeleConfig, TeleDetection, TeleRejection, matching_picks, plane_wave_of};
pub use tracker::Tracker;
pub use xml::{auto_event_xml, parse_auto_event_xml};

use crate::assoc::{AssocGrid, AssocStation};
use crate::autopick::{AutoPickConfig, PickControl, QC_EXCLUDED, excluded, flood};
use crate::error::{PipelineError, Result};
use crate::grouping::{GroupConfig, Instrument, group_traces};
use crate::likelihood::EvidenceSource;
use crate::magnitude::{magnitudes_of_clean, other_hypocenters, qc_clean_traces};
use crate::models::ResolvedModel;
use crate::stations::{StationIndex, receiver_id};
use crate::workflow::{AutoLocateConfig, Judgement, associate_and_judge};

/// The monitor's settings. The defaults here are a 15 s cycle, a 240 s
/// association window and a 10 min pick pool; the app's are 30 s, 300 s and 10
/// min (`MonitorSettings::default` and `monitor_config` in qn-engine). Both
/// take the default grouping, picking and location settings, as the desk's
/// auto-pick has them — a vertical-only station is picked too
/// (`group.vertical_only`, its P only: PhaseNet sees Z on all three channels
/// and gives no S) — except that no coverage of a fixed window is asked
/// (`group.min_coverage` 0: the live store's extent is the window).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitorConfig {
    /// Seconds between cycles: the caller's cadence. Default 15.
    pub step_s: f64,
    /// Association window ending at `now`, s; events whose origin time is
    /// older are final. Default 240.
    pub window_s: f64,
    /// How long picks stay in the pool, s. Default 600.
    pub pool_keep_s: f64,
    /// Picks of one station and phase this close (s) are one pick. Default
    /// 0.5.
    pub dedupe_s: f64,
    /// A solution matches an event sharing at least this fraction of the
    /// smaller pick set. Default 0.5.
    pub match_share: f64,
    /// … or with origin times this close, s … Default 5.
    pub match_dt_s: f64,
    /// … and epicentres this close, km. Default 50.
    pub match_km: f64,
    /// Consecutive cycles an open event may be missing before it is
    /// withdrawn, and the cycles in a row it must have been matched in to
    /// become final when its origin leaves the window. Default 2.
    pub withdraw_after: u32,
    /// The fewest instruments with data to associate at all. Default 4.
    pub min_stations: usize,
    /// Channel grouping.
    pub group: GroupConfig,
    /// Picking.
    pub pick: AutoPickConfig,
    /// Association, location and acceptance.
    pub locate: AutoLocateConfig,
    /// Magnitudes (`None`: not measured).
    pub magnitude: Option<MagnitudeConfig>,
    /// The teleseismic sentinel and the plane-wave flag.
    pub teleseism: TeleConfig,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            step_s: 15.0,
            window_s: 240.0,
            pool_keep_s: 600.0,
            dedupe_s: 0.5,
            match_share: 0.5,
            match_dt_s: 5.0,
            match_km: 50.0,
            withdraw_after: 2,
            min_stations: 4,
            group: GroupConfig {
                min_coverage: 0.0,
                ..GroupConfig::default()
            },
            pick: AutoPickConfig::default(),
            locate: AutoLocateConfig::default(),
            magnitude: None,
            teleseism: TeleConfig::default(),
        }
    }
}

impl MonitorConfig {
    /// Checks the monitor's own values: durations finite and positive (the
    /// dedupe interval and the match distances may be 0), the pool at least
    /// as long as the window, `match_share` in (0, 1], `withdraw_after` ≥ 1.
    pub fn validate(&self) -> Result<()> {
        let bad = |what: String| Err(PipelineError::InvalidInput(what));
        for (name, v) in [
            ("step_s", self.step_s),
            ("window_s", self.window_s),
            ("pool_keep_s", self.pool_keep_s),
        ] {
            if !(v.is_finite() && v > 0.0) {
                return bad(format!("{name} {v} must be finite and > 0"));
            }
        }
        for (name, v) in [
            ("dedupe_s", self.dedupe_s),
            ("match_dt_s", self.match_dt_s),
            ("match_km", self.match_km),
        ] {
            if !(v.is_finite() && v >= 0.0) {
                return bad(format!("{name} {v} must be finite and ≥ 0"));
            }
        }
        if self.pool_keep_s < self.window_s {
            return bad(format!(
                "pool_keep_s {} is shorter than window_s {}",
                self.pool_keep_s, self.window_s
            ));
        }
        if !(self.match_share > 0.0 && self.match_share <= 1.0) {
            return bad(format!(
                "match_share {} must be in (0, 1]",
                self.match_share
            ));
        }
        if self.withdraw_after == 0 {
            return bad("withdraw_after must be ≥ 1".into());
        }
        self.teleseism.validate()
    }
}

/// Where an automatic event stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventStatus {
    /// Still inside the window: may be updated or withdrawn.
    Open,
    /// Its origin time left the window: never changed again.
    Final,
    /// Missing from consecutive cycles, or not matched in each of its last
    /// cycles when its origin left the window: kept, but not an event.
    /// Reopened when matched again while inside the window; never after.
    Withdrawn,
}

/// Kind of issued report in an automatic event's revision history.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportKind {
    /// Initial detection report (初報).
    Initial,
    /// Revised report with updated picks / origin / magnitude (更正報).
    Update,
    /// Finalized report once P/S waves passed all online stations (最終報).
    Final,
    /// Withdrawn report when an open event vanished (撤銷報).
    Withdrawn,
}

/// One issued report snapshot preserved in [`AutoEvent::revisions`] so the
/// exported QuakeML XML carries the full initial + revision bulletin history.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RevisionRecord {
    /// Event revision number (`1` for initial, incremented on each change).
    pub revision: u32,
    /// Lifecycle status when this report was issued.
    pub status: EventStatus,
    /// Bulletin kind (`Initial`, `Update`, `Final`, `Withdrawn`).
    pub kind: ReportKind,
    /// Monitor clock time when this report was issued.
    pub reported_at: Epoch,
    /// Origin solution at this revision (arrivals omitted for compact history).
    pub origin: Option<Origin>,
    /// Network magnitudes at this revision.
    pub magnitudes: Vec<Magnitude>,
    /// Total pick count at this revision.
    pub n_picks: usize,
}

impl RevisionRecord {
    pub(crate) fn from_event(
        revision: u32,
        status: EventStatus,
        kind: ReportKind,
        reported_at: Epoch,
        event: &Event,
    ) -> Self {
        Self {
            revision,
            status,
            kind,
            reported_at,
            origin: event.origin.as_ref().map(|o| {
                let mut compact = o.clone();
                compact.arrivals.clear();
                compact
            }),
            magnitudes: event.magnitudes.clone(),
            n_picks: event.picks.len(),
        }
    }
}

/// An event the monitor made.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AutoEvent {
    /// Stable id: [`crate::workflow::event_id`] of the first origin time,
    /// `-2`, `-3`, … appended when taken. `event.id` is the same.
    pub id: String,
    /// Open, final or withdrawn.
    pub status: EventStatus,
    /// 1 when created, + 1 on every update.
    pub revision: u32,
    /// Monitor time (`now`) of creation, epoch s.
    pub created_at: Epoch,
    /// Monitor time of the last update (creation, else the last revision).
    pub updated_at: Epoch,
    /// The picks, origin and magnitudes.
    pub event: Event,
    /// Chronological report history (initial, revisions, final/withdrawn).
    #[serde(default)]
    pub revisions: Vec<RevisionRecord>,
}

/// What happened to an event in a cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    /// A new event.
    Created,
    /// A new revision (or a withdrawn event found again).
    Updated,
    /// Became final.
    Finalized,
    /// Withdrawn: missing from consecutive cycles, or closed at the window's
    /// edge without being steadily matched.
    Withdrawn,
}

/// One event's change, with the event as it now is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventChange {
    /// What happened.
    pub kind: ChangeKind,
    /// The event after the change.
    pub event: AutoEvent,
}

/// What one cycle did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StepReport {
    /// The events created, updated, finalized or withdrawn.
    pub changes: Vec<EventChange>,
    /// Instruments with data (one per station).
    pub instruments: usize,
    /// Instruments PhaseNet ran at least one new window on.
    pub instruments_picked: usize,
    /// Picks new to the pool (not merged into one already there).
    pub picks_added: usize,
    /// Picks in the pool after the cycle.
    pub pool: usize,
    /// Wall-clock time of the cycle.
    pub took: Duration,
    /// Fewer than [`MonitorConfig::min_stations`] instruments had data: no
    /// association was done.
    pub no_data: bool,
    /// Every located candidate of the association and the likelihood's
    /// verdict on it (accepted ones became this cycle's solutions, unless
    /// in [`Self::teleseismic_rejected`]).
    pub judged: Vec<Judgement>,
    /// The sentinel's active teleseismic detections after the cycle.
    pub teleseisms: Vec<TeleDetection>,
    /// The ids of those found this cycle.
    pub new_teleseisms: Vec<u64>,
    /// Accepted candidates that were a detection's phases, not events.
    pub teleseismic_rejected: Vec<TeleRejection>,
}

/// The association grid and what it was built from, besides the monitor's
/// settings, which never change.
#[derive(Clone, Debug)]
struct CachedGrid {
    stations: Vec<AssocStation>,
    model_name: String,
    tables_ready: usize,
    /// The model had far models, so there may be an out-of-network grid.
    far: bool,
    grid: AssocGrid,
}

/// Grace window defining whether a station in the trace buffer is currently
/// online (matches `FetchLimits::live_grace_secs`).
const ONLINE_GRACE_S: f64 = 180.0;
/// Post-S margin so PhaseNet finishes picking S and ML captures the S peak at
/// the farthest reachable online station before the event finalizes.
const WAVE_FINALIZE_MARGIN_S: f64 = 15.0;

/// The automatic monitor's state: picker streams, pick pool and events.
#[derive(Clone, Debug)]
pub struct Monitor {
    cfg: MonitorConfig,
    pool: PickPool,
    tracker: Tracker,
    /// PhaseNet, per instrument (`NET.STA.LOC.BAND`): its place in the stream
    /// (anchor, commit point, the windows it still needs).
    streams: HashMap<String, StreamState>,
    /// Cached association grid so cycles do not rebuild 920k 1-D ray traces
    /// + 41k × N_sta travel times on every tick.
    cached_grid: Option<CachedGrid>,
    /// Optional Green's-function store path for automatic CMT (`Mw*`) on M ≥ 3 events.
    gf_store_path: Option<PathBuf>,
    /// Lazily loaded GF store once an event reaches the CMT magnitude threshold.
    gf_store: Option<Arc<GfStore>>,
    /// The earliest data seen since the clock last went backwards or jumped
    /// past the pool: how long the pool has been filling, the span of its
    /// pick rates.
    data_since: Option<Epoch>,
    /// The previous cycle's `now`.
    last_now: Option<Epoch>,
    /// The teleseismic sentinel.
    sentinel: teleseism::Sentinel,
}

/// Every maximal contiguous finite run of `t`, as `[start, end]` sample times.
/// (Runs of a single sample have no extent and are left out.)
fn finite_runs(t: &Trace) -> Vec<(Epoch, Epoch)> {
    qn_core::trace::finite_runs(&t.data)
        .filter(|r| r.len() > 1)
        .map(|r| (t.time_at(r.start), t.time_at(r.end - 1)))
        .collect()
}

/// All maximal contiguous runs where every present component of `inst` has
/// finite data, sorted by time.
fn segments(inst: &Instrument) -> Vec<(Epoch, Epoch)> {
    let mut traces = inst.traces().into_iter();
    let Some(first) = traces.next() else {
        return Vec::new();
    };
    let mut common = finite_runs(first);
    for t in traces {
        let runs = finite_runs(t);
        let mut next = Vec::new();
        let (mut i, mut j) = (0, 0);
        while i < common.len() && j < runs.len() {
            let a = common[i];
            let b = runs[j];
            let s = a.0.max(b.0);
            let e = a.1.min(b.1);
            if e > s {
                next.push((s, e));
            }
            if a.1 < b.1 {
                i += 1;
            } else {
                j += 1;
            }
        }
        common = next;
        if common.is_empty() {
            break;
        }
    }
    common
}

/// One instrument's PhaseNet stream over its live data: the committed picks
/// (empty after a flood, see [`AutoPickConfig::max_p_per_station`]), the
/// windows run, and the error if it failed. Reports progress to `control`
/// as [`crate::autopick::auto_pick_with`] does: started when its first new
/// window runs, the read head at each window's end, finished or failed after.
///
/// An instrument whose vertical the waveform QC finds dead or clipped
/// ([`crate::qc::QcIssue::excludes_picks`]) is not picked this cycle, as
/// the desk's auto-pick leaves it out; its stream stays where it was and
/// goes on once the QC passes.
fn stream_one(
    pn: &PhaseNet,
    inst: &Instrument,
    state: &mut StreamState,
    cfg: &AutoPickConfig,
    control: &PickControl<'_>,
) -> (Vec<Pick>, usize, Option<String>) {
    let station = &inst.station;
    if let Some(error) = excluded(inst) {
        if let Some(callback) = control.on_failure {
            callback(station, &error);
        }
        return (Vec::new(), 0, Some(error));
    }
    let started = std::cell::Cell::new(false);
    let on_start = || {
        started.set(true);
        if let Some(callback) = control.on_start {
            callback(station);
        }
    };
    let on_progress = |t: Epoch| {
        if let Some(callback) = control.on_position {
            callback(station, t);
        }
    };
    let (picks, windows, error) =
        match pn.pick_stream(state, &inst.components, &on_start, &on_progress) {
            Ok(out) => match flood(&out.picks, cfg) {
                Some(error) => (Vec::new(), out.windows, Some(error)),
                None => (out.picks, out.windows, None),
            },
            Err(e) => (Vec::new(), 0, Some(e.to_string())),
        };
    match (&error, control.on_finish, control.on_failure) {
        (Some(e), _, Some(callback)) => callback(station, e),
        (None, Some(callback), _) if started.get() => callback(station),
        _ => {}
    }
    (picks, windows, error)
}

impl Monitor {
    /// A monitor with no events, no picks and no cursors. Errors when
    /// `cfg` does not [validate](MonitorConfig::validate).
    pub fn new(cfg: MonitorConfig) -> Result<Self> {
        cfg.validate()?;
        Ok(Self {
            pool: PickPool::new(cfg.dedupe_s),
            cfg,
            tracker: Tracker::new(),
            streams: HashMap::new(),
            cached_grid: None,
            gf_store_path: None,
            gf_store: None,
            data_since: None,
            last_now: None,
            sentinel: teleseism::Sentinel::default(),
        })
    }

    /// Gives the teleseismic sentinel its global travel times (`None`: the
    /// sentinel is off).
    pub fn set_global_travel_times(&mut self, table: Option<Arc<qn_velocity::GlobalTravelTimes>>) {
        self.sentinel.set_table(table);
    }

    /// The active teleseismic detections.
    pub fn teleseisms(&self) -> &[TeleDetection] {
        self.sentinel.detections()
    }

    /// Configures the Taiwan regional Green's-function store path used to compute
    /// CMT (`Mw*`) automatically when an event reaches M ≥ 3.0.
    pub fn set_gf_store_path(&mut self, path: Option<PathBuf>) {
        self.gf_store_path = path;
        self.gf_store = None;
    }

    /// The settings.
    pub fn config(&self) -> &MonitorConfig {
        &self.cfg
    }

    /// Every event, in the order they were created (restored ones first),
    /// withdrawn and final ones included.
    pub fn events(&self) -> &[AutoEvent] {
        self.tracker.events()
    }

    /// The pick pool (the last [`MonitorConfig::pool_keep_s`] of picks).
    pub fn pool(&self) -> &PickPool {
        &self.pool
    }

    /// Reloads persisted events (see [`Tracker::restore`]): open ones whose
    /// origin time is before `now − window_s` become final, and those
    /// changes are returned so the caller can rewrite their files. Open
    /// events inside the window are tracked on.
    pub fn restore(&mut self, events: Vec<AutoEvent>, now: Epoch) -> Vec<EventChange> {
        self.tracker.restore(events, now, &self.cfg)
    }

    /// Deletes an automatic event by id and suppresses immediate resurrection
    /// while it remains inside the rolling window.
    pub fn delete_event(&mut self, id: &str) -> Option<AutoEvent> {
        self.tracker.delete_event(id)
    }

    /// One cycle at `now` (epoch s) over the caller's live `traces` (any
    /// channels, several segments each, gaps allowed; typically the last
    /// `window_s` and a lead of half a minute or so). `stations` locate the
    /// picks (and carry the responses magnitudes need); `model` is the
    /// association and location model. See the module docs for what a cycle
    /// does. Errors on a non-finite `now` and when association fails (a bad
    /// model or grid); a station whose picker fails is skipped and logged.
    pub fn step(
        &mut self,
        now: Epoch,
        traces: &[Trace],
        stations: &StationIndex,
        picker: &PhaseNet,
        model: &ResolvedModel,
    ) -> Result<StepReport> {
        self.step_with_control(now, traces, stations, picker, model, None)
    }

    /// Like [`Self::step`], forwarding optional per-station picking progress
    /// (`control`) so callers can render live read-head scan lines.
    pub fn step_with_control(
        &mut self,
        now: Epoch,
        traces: &[Trace],
        stations: &StationIndex,
        picker: &PhaseNet,
        model: &ResolvedModel,
        control: Option<&PickControl<'_>>,
    ) -> Result<StepReport> {
        let started = Instant::now();
        if !now.is_finite() {
            return Err(PipelineError::InvalidInput(format!(
                "monitor time {now} is not finite"
            )));
        }

        // 1. Pick.
        let silent = PickControl::default();
        let picked = self.pick(now, traces, picker, control.unwrap_or(&silent))?;
        self.note_data(now, picked.first_data);
        let new_teleseisms = self.sentinel.update(
            now,
            self.pool.picks(),
            stations,
            &teleseism::Area::of(&self.cfg.locate),
            self.cfg.window_s,
            self.cfg.pool_keep_s,
            &self.cfg.teleseism,
        );

        // 2. Events whose origin left the window are final.
        let mut changes = self.tracker.finalize(now, &self.cfg);

        // 3–4. Associate, locate, track, measure over the full window.
        let no_data = picked.live < self.cfg.min_stations;
        let mut judged = Vec::new();
        let mut teleseismic_rejected = Vec::new();
        if !no_data {
            (judged, teleseismic_rejected) = self.associate_and_track(
                now,
                traces,
                stations,
                model,
                picked.station_ends,
                &mut changes,
            )?;
        }
        Ok(StepReport {
            changes,
            instruments: picked.live,
            instruments_picked: picked.instruments_picked,
            picks_added: picked.picks_added,
            pool: self.pool.len(),
            took: started.elapsed(),
            no_data,
            judged,
            teleseisms: self.sentinel.detections().to_vec(),
            new_teleseisms,
            teleseismic_rejected,
        })
    }

    /// Step 1 of a cycle: groups `traces` into instruments, streams each one
    /// through PhaseNet on its grid and merges the picks into the pool.
    fn pick(
        &mut self,
        now: Epoch,
        traces: &[Trace],
        picker: &PhaseNet,
        control: &PickControl<'_>,
    ) -> Result<PickPhase> {
        let cfg = &self.cfg;
        let instruments = group_traces(traces, None, &cfg.group)?;
        let mut live = 0;
        let mut first_data = f64::INFINITY;
        let mut seen = HashSet::new();
        let mut to_stream = Vec::new();
        let mut instruments_picked = 0;
        let mut station_ends: Vec<(StationId, Epoch)> = Vec::new();
        let pool_horizon = now - cfg.pool_keep_s;
        for inst in &instruments {
            let segs = segments(inst);
            let Some(&(seg_start, _)) = segs.first() else {
                continue;
            };
            live += 1;
            first_data = first_data.min(seg_start);
            if let Some(&(_, seg_end)) = segs.last()
                && seg_end.is_finite()
            {
                station_ends.push((inst.station.clone(), seg_end));
            }
            // The components it has are part of the key: an instrument that
            // loses or regains its horizontals is another stream, started
            // afresh, so that no stacked curve mixes the two inputs.
            let kind = match (&inst.components.n, &inst.components.e) {
                (Some(_), Some(_)) => "ZNE",
                (Some(_), None) => "ZN",
                (None, Some(_)) => "ZE",
                (None, None) => "Z",
            };
            let id = format!("{}.{}.{}", inst.station, inst.location, inst.band);
            let key = format!("{id}.{kind}");
            if !seen.insert(id) {
                continue;
            }
            let state = self.streams.remove(&key).unwrap_or_default();
            to_stream.push((key, inst, state));
        }
        // A station whose data stopped leaves; it restarts at its new data.
        self.streams.clear();
        let mut new_picks = Vec::new();
        let total = to_stream.len();
        let finished = AtomicUsize::new(0);
        let streamed: Vec<_> = to_stream
            .into_par_iter()
            .map(|(key, inst, mut state)| {
                let cancelled = control
                    .cancel
                    .is_some_and(|flag| flag.load(Ordering::Acquire));
                let one = if cancelled {
                    (Vec::new(), 0, None)
                } else {
                    stream_one(picker, inst, &mut state, &cfg.pick, control)
                };
                let done = finished.fetch_add(1, Ordering::Relaxed) + 1;
                if let Some(callback) = control.on_station {
                    callback(done, total);
                }
                (key, inst, state, one)
            })
            .collect();
        for (key, inst, state, (picks, windows, error)) in streamed {
            match error {
                Some(e) if e.starts_with(QC_EXCLUDED) => {
                    log::debug!("monitor: {} not picked: {e}", inst.id());
                }
                Some(e) => log::warn!("monitor: {} not picked: {e}", inst.id()),
                None => {}
            }
            if windows > 0 {
                instruments_picked += 1;
            }
            new_picks.extend(picks);
            self.streams.insert(key, state);
        }
        let picks_added = self.pool.merge(new_picks);
        self.pool.evict_before(pool_horizon);
        Ok(PickPhase {
            live,
            instruments_picked,
            picks_added,
            station_ends,
            first_data,
        })
    }

    /// Tracks how long the pool has been filling: from the earliest data
    /// (`first_data`, infinite for none) since the clock last went backwards
    /// or jumped past the pool's span.
    fn note_data(&mut self, now: Epoch, first_data: Epoch) {
        let restarted = self
            .last_now
            .is_none_or(|t| now < t || now - t > self.cfg.pool_keep_s);
        if first_data.is_finite() {
            self.data_since = Some(match self.data_since {
                Some(t) if !restarted => t.min(first_data),
                _ => first_data,
            });
        } else if restarted {
            self.data_since = None;
        }
        self.last_now = Some(now);
    }

    /// Steps 3–4 of a cycle: associates and locates the pool's picks within
    /// the window, tracks the solutions (measuring the events created and
    /// updated), then finalizes the open events whose waves have passed
    /// every online station (`station_ends`: each station's data end). The
    /// changes go to `changes`; returns every judged candidate and the
    /// accepted ones the sentinel took for a teleseism's phases (their
    /// picks marked, the rest associated once more). Each solution gets its
    /// plane wave.
    fn associate_and_track(
        &mut self,
        now: Epoch,
        traces: &[Trace],
        stations: &StationIndex,
        model: &ResolvedModel,
        station_ends: Vec<(StationId, Epoch)>,
        changes: &mut Vec<EventChange>,
    ) -> Result<(Vec<Judgement>, Vec<TeleRejection>)> {
        let cfg = &self.cfg;
        let locate_cfg = &cfg.locate;
        let window = self.pool.within(now - cfg.window_s, now);
        let unmarked: Vec<Pick>;
        let mut picks = window;
        if self.sentinel.has_marks() {
            unmarked = window
                .iter()
                .filter(|p| !self.sentinel.is_marked(p, cfg.dedupe_s))
                .cloned()
                .collect();
            picks = &unmarked;
        }
        let mut judged = Vec::new();
        let mut rejected = Vec::new();
        let mut solutions = if picks.len() < locate_cfg.assoc.min_picks {
            Vec::new()
        } else {
            // The likelihood's evidence: each station's runs of data and
            // noise from this cycle's traces, the pool's pick rates over the
            // time it has been filled (at most `pool_keep_s`; not longer,
            // which would understate the rates of a pool that only started
            // filling), and the window as the Occam factor's time range.
            let rate_span = (now - self.data_since.unwrap_or(now))
                .clamp(cfg.step_s.min(cfg.pool_keep_s), cfg.pool_keep_s);
            let evidence = EvidenceSource::from_traces(
                traces,
                stations,
                now,
                self.pool.picks(),
                rate_span,
                cfg.window_s,
                &locate_cfg.likelihood_config(),
            );
            let cached = cached_grid_for(&mut self.cached_grid, stations, model, locate_cfg)?;
            let mut out = associate_and_judge(
                picks,
                stations,
                model,
                locate_cfg,
                Some(cached),
                Some(&evidence),
            )?;
            let (mut events, mut why) = self.sentinel.screen(out.events, stations, &cfg.teleseism);
            if !why.is_empty() {
                let rest: Vec<Pick> = picks
                    .iter()
                    .filter(|p| !self.sentinel.is_marked(p, cfg.dedupe_s))
                    .cloned()
                    .collect();
                out = if rest.len() < locate_cfg.assoc.min_picks {
                    Default::default()
                } else {
                    associate_and_judge(
                        &rest,
                        stations,
                        model,
                        locate_cfg,
                        Some(cached),
                        Some(&evidence),
                    )?
                };
                let (again, more) = self.sentinel.screen(out.events, stations, &cfg.teleseism);
                events = again;
                why.extend(more);
            }
            judged = out.judged;
            rejected = why;
            events
        };
        for e in &mut solutions {
            let plane = plane_wave_of(e, stations, &cfg.teleseism);
            e.detection
                .get_or_insert_with(|| qn_core::Detection {
                    llr: f64::NAN,
                    ..Default::default()
                })
                .plane_wave = plane;
        }
        let snapshot = solutions.clone();
        let mut measure = cfg.magnitude.as_ref().map(|mc| Measure {
            cfg: mc,
            stations,
            traces,
            clean: None,
            model,
            solutions: &snapshot,
            gf_path: self.gf_store_path.as_deref(),
            gf_cache: &mut self.gf_store,
        });
        changes.extend(
            self.tracker
                .track(now, solutions, cfg, &mut |e: &mut Event| {
                    if let Some(m) = &mut measure {
                        m.event(e);
                    }
                }),
        );
        let max_end = station_ends
            .iter()
            .map(|(_, t)| *t)
            .fold(f64::NEG_INFINITY, f64::max);
        if max_end.is_finite() {
            let cutoff = max_end - ONLINE_GRACE_S;
            let online_ends: Vec<(StationId, Epoch)> = station_ends
                .into_iter()
                .filter(|(_, t)| *t >= cutoff)
                .collect();
            let max_tt = locate_cfg.assoc.max_tt;
            changes.extend(self.tracker.finalize_where(now, cfg, |ev| {
                waves_passed(&ev.event, &online_ends, stations, model, max_tt)
            }));
        }
        Ok((judged, rejected))
    }
}

/// What the pick step of a cycle saw and did.
struct PickPhase {
    /// Instruments with data.
    live: usize,
    /// Instruments the picker ran on.
    instruments_picked: usize,
    /// Picks new to the pool.
    picks_added: usize,
    /// Each instrument's latest data end.
    station_ends: Vec<(StationId, Epoch)>,
    /// The earliest data of any instrument (infinite for none).
    first_data: Epoch,
}

/// Measures the events a cycle creates or updates: their magnitudes, and
/// from M 3 their CMT.
struct Measure<'a> {
    cfg: &'a MagnitudeConfig,
    stations: &'a StationIndex,
    /// The cycle's traces, raw (the CMT reads these).
    traces: &'a [Trace],
    /// `traces` through the waveform QC, cleaned for the first event.
    clean: Option<Cow<'a, [Trace]>>,
    model: &'a ResolvedModel,
    /// The cycle's solutions: an event's windows end before the others.
    solutions: &'a [Event],
    gf_path: Option<&'a Path>,
    gf_cache: &'a mut Option<Arc<GfStore>>,
}

impl Measure<'_> {
    fn event(&mut self, e: &mut Event) {
        let (stations, traces, model) = (self.stations, self.traces, self.model);
        let others = other_hypocenters(e, self.solutions);
        let clean = self.clean.get_or_insert_with(|| qc_clean_traces(traces));
        e.magnitudes = magnitudes_of_clean(
            e,
            stations.stations(),
            clean,
            Some(model),
            &others,
            self.cfg,
        );
        let max_mag = e
            .magnitudes
            .iter()
            .map(|m| m.value)
            .filter(|v| v.is_finite())
            .fold(f64::NEG_INFINITY, f64::max);
        if max_mag >= 3.0 {
            if self.gf_cache.is_none()
                && let Some(path) = self.gf_path
            {
                match GfStore::load(path) {
                    Ok(store) => *self.gf_cache = Some(Arc::new(store)),
                    Err(err) => {
                        log::warn!("cmt: failed to load {}: {err}", path.display());
                    }
                }
            }
            if let Some(store) = self.gf_cache.as_deref() {
                let value = |kind: MagType| {
                    let found = e.magnitudes.iter().find(|m| m.mag_type == kind);
                    found.map_or(f64::NAN, |m| m.value)
                };
                let known = [
                    ("Mw", value(MagType::Mw)),
                    ("ML", value(MagType::ML)),
                    ("Mpd", value(MagType::Mpd)),
                ];
                let input = MagnitudeInput {
                    event: e,
                    stations: stations.stations(),
                    traces,
                    travel_times: Some(model),
                    later_events: &others,
                };
                if let Some(cmt) = measure_cmt(store, &input, &self.cfg.borehole_locations, &known)
                {
                    if let Some(mag) = cmt.to_magnitude() {
                        e.magnitudes.push(mag);
                    }
                    e.cmt = Some(cmt.to_solution());
                }
            }
        }
    }
}

fn cached_grid_for<'a>(
    slot: &'a mut Option<CachedGrid>,
    stations: &StationIndex,
    model: &ResolvedModel,
    cfg: &AutoLocateConfig,
) -> Result<(&'a [AssocStation], &'a AssocGrid)> {
    let mut assoc_list: Vec<AssocStation> = stations
        .stations()
        .iter()
        .filter(|s| s.lat.is_finite() && s.lon.is_finite())
        .map(|s| AssocStation {
            code: receiver_id(&s.id),
            lat: s.lat,
            lon: s.lon,
            elev_km: s.elev_km(),
        })
        .collect();
    assoc_list.sort_by(|a, b| a.code.cmp(&b.code));
    assoc_list.dedup_by(|a, b| a.code == b.code);
    let model_name = model.layered.name();
    let tables_ready = model.tables_ready();
    let far = model.far.is_some();
    let cache_hit = slot.as_ref().is_some_and(|c| {
        c.stations == assoc_list
            && c.model_name == model_name
            && c.tables_ready == tables_ready
            && c.far == far
    });
    if !cache_hit {
        let grid = crate::workflow::association_grid(&assoc_list, model, cfg)?;
        *slot = Some(CachedGrid {
            stations: assoc_list,
            model_name: model_name.to_owned(),
            tables_ready,
            far,
            grid,
        });
    }
    let cached = slot
        .as_ref()
        .expect("cached_grid populated immediately above");
    Ok((cached.stations.as_slice(), &cached.grid))
}

/// Returns `true` when theoretical P and S waves from `event` (+ margin) have
/// passed every reachable online station (`tt_p <= max_tt`).
fn waves_passed(
    event: &Event,
    online_ends: &[(StationId, Epoch)],
    stations: &StationIndex,
    model: &ResolvedModel,
    max_tt: f64,
) -> bool {
    let Some(origin) = &event.origin else {
        return false;
    };
    let hypo = &origin.hypo;
    if !(hypo.time.is_finite()
        && hypo.lat.is_finite()
        && hypo.lon.is_finite()
        && hypo.depth_km.is_finite())
    {
        return false;
    }
    let src = Source {
        lat: hypo.lat,
        lon: hypo.lon,
        depth_km: hypo.depth_km.max(0.0),
    };
    let mut reachable = 0usize;
    for (sta_id, data_end) in online_ends {
        let Some(rec) = stations.receiver(sta_id) else {
            continue;
        };
        let Some(tt_p) = model
            .travel_time(Phase::P, &src, &rec)
            .filter(|t| t.time.is_finite())
        else {
            continue;
        };
        if tt_p.time > max_tt {
            continue;
        }
        let tt_s = model
            .travel_time(Phase::S, &src, &rec)
            .map(|t| t.time)
            .filter(|t| t.is_finite())
            .unwrap_or(tt_p.time * 1.73);
        let need_end = hypo.time + tt_p.time.max(tt_s) + WAVE_FINALIZE_MARGIN_S;
        reachable += 1;
        if *data_end < need_end {
            return false;
        }
    }
    reachable > 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::Nslc;

    #[test]
    fn defaults_and_validation() {
        let c = MonitorConfig::default();
        assert_eq!(
            (c.step_s, c.window_s, c.pool_keep_s, c.dedupe_s),
            (15.0, 240.0, 600.0, 0.5)
        );
        assert_eq!(
            (
                c.match_share,
                c.match_dt_s,
                c.match_km,
                c.withdraw_after,
                c.min_stations
            ),
            (0.5, 5.0, 50.0, 2, 4)
        );
        assert_eq!(c.locate, AutoLocateConfig::default());
        // The desk's grouping: vertical-only stations are picked too.
        assert!(c.group.vertical_only);
        assert_eq!(c.group.bands, GroupConfig::default().bands);
        assert!(c.validate().is_ok());
        let m = Monitor::new(c.clone()).unwrap();
        assert_eq!(m.config(), &c);
        assert!(m.events().is_empty() && m.pool().is_empty());
        let bad: [fn(&mut MonitorConfig); 6] = [
            |c| c.window_s = 0.0,
            |c| c.step_s = f64::NAN,
            |c| c.dedupe_s = -1.0,
            |c| c.pool_keep_s = 100.0,
            |c| c.match_share = 0.0,
            |c| c.withdraw_after = 0,
        ];
        for f in bad {
            let mut c = MonitorConfig::default();
            f(&mut c);
            assert!(matches!(c.validate(), Err(PipelineError::InvalidInput(_))));
            assert!(Monitor::new(c).is_err());
        }
        // serde: every field defaults.
        let c: MonitorConfig = serde_json::from_str(r#"{"window_s": 300}"#).unwrap();
        assert_eq!(c.window_s, 300.0);
        assert_eq!(c.step_s, 15.0);
        let back: MonitorConfig =
            serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
    }

    /// The kept association grid is the one a fresh build gives, whatever
    /// changes between two cycles: a station moves, comes or goes, another
    /// 1-D model, far models, a 3-D table that has become ready.
    #[test]
    fn the_kept_grid_follows_the_stations_and_the_model() {
        use crate::models::{FarModels, ResolvedModel};
        use qn_velocity::tt3d::build_station;
        use qn_velocity::{BuildParams, Domain, Homogeneous, LayeredModel, Station3D};
        use qn_velocity::{TableSet, VelocityGrid};
        use std::sync::Arc;

        let mut cfg = AutoLocateConfig::default();
        (cfg.assoc.lat_min, cfg.assoc.lat_max) = (23.5, 24.0);
        (cfg.assoc.lon_min, cfg.assoc.lon_max) = (120.8, 121.2);
        (cfg.assoc.step, cfg.assoc.depths) = (0.1, vec![5.0, 20.0]);
        (cfg.outer.min_step_deg, cfg.outer.reach_km) = (0.5, 200.0);
        let list = |all: &[(&str, f64)]| {
            let one = |&(sta, lat): &(&str, f64)| qn_core::Station::new("TW", sta, lat, 121.0, 0.0);
            StationIndex::new(all.iter().map(one).collect::<Vec<_>>())
        };
        let layered = |name: &str, vp: f64| {
            let text = format!("0 {vp} {}\n", vp / 1.7);
            ResolvedModel::layered_only(LayeredModel::from_vel_str(name, &text).unwrap())
        };
        let far = Arc::new(FarModels {
            global: Arc::new(Homogeneous::new(8.0, 4.6)),
            others: vec![],
        });
        // One station's table, through a crust faster than the 1-D model.
        let crust = VelocityGrid::new(
            "crust",
            vec![120.0, 122.0],
            vec![23.0, 24.5],
            vec![-5.0, 50.0],
            vec![7.0; 8],
            vec![4.0; 8],
        );
        let domain = Domain {
            lat_min: 23.5,
            lat_max: 24.0,
            lon_min: 120.8,
            lon_max: 121.2,
            max_depth: 40.0,
            margin: 10.0,
        };
        let march = BuildParams {
            domain,
            march_h: 2.0,
        };
        let site = Station3D::new("TW.A", 23.6, 121.0, 0.0);
        let mut tables = TableSet::new("crust");
        tables.insert(
            "TW.A",
            Arc::new(build_station(&crust.unwrap(), &site, &march).unwrap()),
        );
        let with_tables = |tables: TableSet| ResolvedModel {
            tables: Some(tables),
            ..layered("slow", 5.0)
        };

        let (ab, moved) = (
            list(&[("A", 23.6), ("B", 23.9)]),
            list(&[("A", 23.6), ("B", 23.8)]),
        );
        let abc = list(&[("A", 23.6), ("B", 23.9), ("C", 23.7)]);
        let steps = [
            ("first", &ab, layered("slow", 5.0)),
            ("the same", &ab, layered("slow", 5.0)),
            ("a station moved", &moved, layered("slow", 5.0)),
            ("one more station", &abc, layered("slow", 5.0)),
            ("one less", &ab, layered("slow", 5.0)),
            ("another model", &ab, layered("fast", 6.0)),
            ("far models", &ab, layered("fast", 6.0).with_far(Some(far))),
            ("no far models", &ab, layered("fast", 6.0)),
            ("no table ready", &ab, with_tables(TableSet::new("crust"))),
            ("a table ready", &ab, with_tables(tables)),
        ];
        let mut kept = None;
        let mut seen: Vec<String> = Vec::new();
        for (what, stations, model) in &steps {
            let (list, grid) = cached_grid_for(&mut kept, stations, model, &cfg).unwrap();
            let fresh = crate::workflow::association_grid(list, model, &cfg).unwrap();
            let grid = format!("{grid:?}");
            assert_eq!(list.len(), stations.stations().len(), "{what}");
            assert!(
                grid == format!("{fresh:?}"),
                "{what}: not the grid of a fresh build"
            );
            // Only what changes nothing gives the grid of the step before.
            let same = seen.last() == Some(&grid);
            assert_eq!(same, *what == "the same", "{what}");
            seen.push(grid);
        }
    }

    fn tr(cha: &str, start: f64, data: Vec<f32>) -> Trace {
        Trace::new(Nslc::new("TW", "A", "", cha), start, 100.0, data)
    }

    fn inst(z: Trace, n: Trace, e: Trace) -> Instrument {
        let mut v = group_traces(&[z, n, e], None, &MonitorConfig::default().group).unwrap();
        assert_eq!(v.len(), 1);
        v.remove(0)
    }

    #[test]
    fn the_last_segment_is_the_common_latest_run() {
        // Z has a gap at samples 300..400; N ends 1 s early; E starts late.
        let mut z: Vec<f32> = vec![1.0; 1000];
        for v in &mut z[300..400] {
            *v = f32::NAN;
        }
        let i = inst(
            tr("HHZ", 0.0, z),
            tr("HHN", 0.0, vec![1.0; 900]),
            tr("HHE", 1.0, vec![1.0; 900]),
        );
        let (s, e) = *segments(&i).last().unwrap();
        assert!((s - 4.0).abs() < 1e-9, "{s}");
        assert!((e - 8.99).abs() < 1e-9, "{e}");
        // A component without data after the others: no common part.
        let late = inst(
            tr("HHZ", 0.0, vec![1.0; 100]),
            tr("HHN", 5.0, vec![1.0; 100]),
            tr("HHE", 0.0, vec![1.0; 100]),
        );
        assert_eq!(segments(&late), []);
    }
}
