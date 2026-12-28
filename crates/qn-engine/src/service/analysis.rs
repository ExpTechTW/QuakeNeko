//! Analysis jobs: auto-pick, locate, magnitudes, the distant stations' P
//! ([`super::far_picks`]) and the depth-phase stack
//! ([`super::depth_phases`]) on the analysis thread.
//!
//! Auto-pick and magnitudes first wait for the scope's data. A magnitude job
//! for a distant event also waits for the record each scope vertical needs
//! for the teleseismic scales ([`Actor::teleseismic_spans`]): the store
//! loads those spans like a viewer's windows while the job waits
//! ([`MAGNITUDE_VIEWER`]), and the job reads them with the scope window.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use qn_core::traveltime::{Receiver as TtReceiver, Source as TtSource};
use qn_core::{
    Epoch, Event, Hypocenter, Nslc, Origin, Phase, Pick, Station, StationId, Trace, geo,
};
use qn_locate::LocateConfig;
use qn_magnitude::wphase::WStage;
use qn_magnitude::{MagnitudeConfig, fetch_span};
use qn_picker::{PhaseNet, PhaseNetConfig};
use qn_pipeline::autopick::{AutoPickConfig, PickControl, auto_pick_with};
use qn_pipeline::grouping::{GroupConfig, group_traces};
use qn_pipeline::locate::{
    DeskLocation, DeskModels, Kept, locate_desk, locate_with_model, regional_positions,
    theoretical_arrivals,
};
use qn_pipeline::magnitude::{
    MagnitudeOutcome, MagnitudeTravelTimes, compute_magnitudes_full, compute_magnitudes_full_with,
    located_globally, located_regionally,
};
use qn_pipeline::models::{ModelChoice, ResolvedModel};
use qn_pipeline::stations::StationIndex;
use qn_pipeline::workflow::AutoLocateConfig;
use qn_pipeline::wphase::measure_wphase;
use qn_velocity::{BundledModel, Role, TravelTimeModel};

use crate::auto::{AutoContext, AutoWindow, integrate};
use crate::event::{
    AutoOutcome, ChannelFill, MessageView, RowUpdate, WindowData, classify_window, missing_message,
    settled_count,
};
use crate::frame::ArrivalMark;
use crate::stations::enrich_stations_from_response_db;
use crate::store::{Coverage, VisibleWindow};
use crate::workspace::Workspace;

use super::depth_phases::{
    DepthPhaseJob, DepthState, Measured, Then, depth_phase_span, depth_unresolvable,
    run_depth_phase_job,
};
use super::far_picks::{FarPickJob, FarState, run_far_pick_job};
use super::stations_meta::{located_stations, station_codes};
use super::wphase_job::{SyngineGreens, WphaseSetup};
use super::{Actor, Msg, PROGRESS_INTERVAL, error_text, table_view};

/// The viewer of the windows a waiting magnitude job has the store load
/// beyond the scope ([`Actor::magnitude_windows`]).
pub(super) const MAGNITUDE_VIEWER: &str = "magnitudes";

/// Each channel's extra span, as [`Actor::magnitude_spans`] holds them.
pub(super) type Spans = BTreeMap<Nslc, (Epoch, Epoch)>;

pub(super) struct ActiveJob {
    id: u64,
    pub(super) cancel: Arc<AtomicBool>,
    /// Channels that settled empty when auto-pick started. Noted if the pick is kept.
    missing: Vec<Nslc>,
    /// The event a locate or magnitude job works on.
    target: Option<String>,
    /// A magnitude job a location started: the location's note, shown
    /// again when the job ends without a message of its own.
    note: Option<MessageView>,
    /// A location: the magnitudes that were due when it read its inputs
    /// ([`Actor::take_magnitude_due`]), due again when it fails.
    due: Option<Instant>,
}

impl ActiveJob {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

pub(super) enum AnalysisJob {
    Pick(PickJob),
    Locate(LocateJob),
    Magnitudes(MagnitudeJob),
    /// The distant stations' P round their predicted times
    /// ([`super::far_picks`]).
    FarPick(FarPickJob),
    /// The depth-phase stack of an event whose depth the arrival times
    /// could not resolve ([`super::depth_phases`]).
    DepthPhases(DepthPhaseJob),
}

impl AnalysisJob {
    fn head(&self) -> &JobHeader {
        match self {
            Self::Pick(job) => &job.head,
            Self::Locate(job) => &job.head,
            Self::Magnitudes(job) => &job.head,
            Self::FarPick(job) => &job.head,
            Self::DepthPhases(job) => &job.head,
        }
    }
}

/// What every job carries: its id, its cancel flag and the test delay
/// before it starts.
pub(super) struct JobHeader {
    pub(super) id: u64,
    cancel: Arc<AtomicBool>,
    delay: Duration,
}

impl JobHeader {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

pub(super) struct PickJob {
    head: JobHeader,
    picker: Option<Arc<PhaseNet>>,
    traces: Vec<Trace>,
    window: (Epoch, Epoch),
    channels: Vec<Nslc>,
    stations: Vec<Station>,
    /// Association and automatic location: the auto monitor's choice.
    model: ResolvedModel,
    /// The workspace when the job started; nothing can change it meanwhile.
    workspace: Workspace,
    data_dir: Option<PathBuf>,
    step_delay: Duration,
}

pub(super) struct LocateJob {
    head: JobHeader,
    event: Event,
    stations: Vec<Station>,
    traces: Vec<Trace>,
    /// The chosen model.
    model: ResolvedModel,
    /// The models of other regions whose validity holds the event, tried
    /// beside it ([`locate_desk`]).
    others: Vec<ResolvedModel>,
    /// The global model tried beside it ([`locate_desk`]); the
    /// magnitudes' windows beyond the regional reach, or everywhere when the
    /// global solution is kept ([`MagnitudeTravelTimes`]).
    global: Option<Box<ResolvedModel>>,
    /// The magnitudes' regional model when the origin names no bundled
    /// regional model (the catalogue's default 1-D; [`magnitude_regional`]).
    mag_model: Option<Box<ResolvedModel>>,
    data_dir: Option<PathBuf>,
    start: Option<Hypocenter>,
    fallback_1d: bool,
    /// The depth held at the one the depth-phase step measured
    /// ([`super::depth_phases`]); `None`: the locator decides.
    held: Option<HeldDepth>,
}

/// A depth the depth-phase step measured, held by a location: the origin
/// then says [`qn_core::DepthSource::DepthPhases`], is not marked held, and
/// reports `erz_km` as its depth error.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct HeldDepth {
    /// The depth, km.
    pub(super) depth_km: f64,
    /// Its reported error, km
    /// ([`super::depth_phases::reported_error_km`]).
    pub(super) erz_km: f64,
}

pub(super) struct MagnitudeJob {
    head: JobHeader,
    event: Event,
    stations: Vec<Station>,
    traces: Vec<Trace>,
    /// The regional model ([`Actor::magnitude_1d`]: the 1-D model of the
    /// regional model the origin was located in, else the catalogue's
    /// default 1-D).
    model: ResolvedModel,
    /// The desk's global table (AK135): the windows beyond the regional
    /// reach, or every station's when the origin was located in a global
    /// table ([`MagnitudeTravelTimes`]).
    global: Option<Box<ResolvedModel>>,
    data_dir: Option<PathBuf>,
    /// The W-phase Mww ([`super::wphase_job`]): a review desk's job only.
    wphase: Option<WphaseSetup>,
}

#[cfg(test)]
impl ActiveJob {
    /// A running job `id` of the current event, not cancelled.
    pub(super) fn for_test(id: u64) -> Self {
        Self {
            id,
            cancel: Arc::new(AtomicBool::new(false)),
            missing: Vec::new(),
            target: None,
            note: None,
            due: None,
        }
    }

    /// The job's id, as its result names it.
    pub(super) fn id(&self) -> u64 {
        self.id
    }
}

#[cfg(test)]
impl Located {
    /// A location at `origin` in AK135, without arrivals, note or
    /// magnitudes.
    pub(super) fn for_test(origin: Origin) -> Box<Self> {
        Box::new(Self {
            origin,
            arrivals: Vec::new(),
            fallback_1d: false,
            global: None,
            models: ModelNames {
                model: "AK135".into(),
                far_model: None,
            },
            magnitudes: MagnitudeOutcome::default(),
        })
    }
}

#[cfg(test)]
impl MagnitudeJob {
    /// The records the job reads.
    pub(super) fn traces(&self) -> &[Trace] {
        &self.traces
    }
}

pub(super) enum AnalysisResult {
    Cancelled,
    Pick(Result<AutoOutcome, MessageView>),
    Locate(Result<Box<Located>, MessageView>),
    /// Boxed: the outcome, its moment tensors with it, is the largest.
    Magnitudes(Box<MagnitudeOutcome>),
    /// The distant stations' picks ([`super::far_picks`]).
    FarPick(Vec<Pick>),
    /// What the depth-phase stack found ([`super::depth_phases`]).
    DepthPhases(Measured),
}

pub(super) struct Located {
    origin: Origin,
    arrivals: Vec<(String, ArrivalMark)>,
    fallback_1d: bool,
    /// The note when another model's solution than the chosen one's was
    /// kept ([`desk_note`]); with arrivals beyond
    /// [`qn_pipeline::locate::FAR_PICK_KM`], always ([`desk_note`]).
    global: Option<MessageView>,
    /// The kept solution's model and, when a regional model's solution
    /// timed arrivals beyond [`qn_pipeline::locate::FAR_PICK_KM`] in the
    /// global table, that table ([`ModelNames`]).
    models: ModelNames,
    magnitudes: MagnitudeOutcome,
}

/// The models a desk location used: `model`, the kept solution's, and
/// `far_model`, the global table that timed the arrivals beyond
/// [`qn_pipeline::locate::FAR_PICK_KM`] for a regional solution. A note's
/// `model` and `far_model` arguments ([`ModelNames::onto`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ModelNames {
    pub(super) model: String,
    pub(super) far_model: Option<String>,
}

impl ModelNames {
    /// `note` with `model` and, when there is one, `far_model`.
    pub(super) fn onto(&self, note: MessageView) -> MessageView {
        let note = note.arg("model", &self.model);
        match &self.far_model {
            Some(far) => note.arg("far_model", far),
            None => note,
        }
    }
}

impl Actor {
    /// Starts whichever job is waiting on the store once its data has settled.
    pub(super) fn pump_waiting(&mut self) {
        if self.session.magnitudes_waiting {
            self.pump_magnitudes();
        } else {
            self.pump_autopick();
        }
    }

    /// The magnitudes measured again because their inputs changed
    /// ([`super::magnitude_due`]). They read the scope's waveforms, so they
    /// wait for the window to settle like auto-pick does, and for each scope
    /// vertical's teleseismic span ([`Self::teleseismic_spans`]) where the
    /// session fetches from an archive. Without a scope there is nothing to
    /// wait for. The message shown comes back when they succeed, as a
    /// location's note does ([`Self::magnitude_note`]), unless the next
    /// result would contradict it ([`super::magnitude_due::carries_over`]).
    pub(super) fn compute_magnitudes(&mut self) {
        self.magnitude_note = self
            .session
            .message()
            .filter(|message| super::magnitude_due::carries_over(message))
            .cloned();
        self.measure_with(self.teleseismic_spans());
    }

    /// [`Self::compute_magnitudes`] after 加入全球測站
    /// ([`Self::add_global_stations`]): `note`, what was added, shows while
    /// the job waits and runs and comes back when it succeeds, as a
    /// location's note does ([`Self::magnitude_note`]); a failure's message,
    /// or the channels without data, replace it.
    pub(super) fn compute_magnitudes_noting(&mut self, note: MessageView) {
        self.session.note(note.clone());
        self.magnitude_note = Some(note);
        self.measure_with(self.teleseismic_spans());
    }

    /// The magnitude run over `spans`: it reads a snapshot of its inputs
    /// and locks nothing while it waits and measures
    /// ([`Self::begin_measuring`]). Refused, with the reason, without an
    /// origin.
    fn measure_with(&mut self, spans: Spans) {
        if let Some(why) = self.session.magnitude_block() {
            self.magnitude_note = None;
            self.far = None;
            self.say(why);
            return;
        }
        self.begin_measuring();
        self.compute_magnitudes_with(spans);
    }

    /// Waits for the scope's data and `spans`, then measures
    /// ([`Self::start_magnitudes`]). The distant stations' records load the
    /// same way before they are picked ([`Self::start_far_picks`]), as a job
    /// that locks.
    pub(super) fn compute_magnitudes_with(&mut self, spans: Spans) {
        if let Some(why) = self.session.magnitude_block() {
            self.far = None;
            self.say(why);
            return;
        }
        if self.session.channels().is_empty() {
            self.start_magnitudes(Vec::new(), &Spans::new());
            return;
        }
        self.scope_settled.clear();
        self.magnitude_spans = spans;
        self.session.magnitudes_waiting = true;
        self.pump_magnitudes();
    }

    /// After a desk location: when some scope vertical's teleseismic span
    /// for the new origin is not loaded yet, the magnitudes are computed
    /// again as any magnitude job is ([`Self::compute_magnitudes_with`]):
    /// waiting for the spans, with its progress and messages. Not loaded:
    /// where the session fetches from an archive, the store would still
    /// fetch part of it ([`crate::store::ChannelStore::would_fetch`]); in a
    /// review desk with a history service, its records lack part of it
    /// ([`Self::desk_pieces`]). With every span loaded, or nothing to fetch
    /// from, the location's own magnitudes stand. The location's note comes
    /// back when the job succeeds ([`Self::magnitude_note`]); a failure's
    /// message replaces it.
    pub(super) fn magnitudes_after_locate(&mut self) {
        if self.session.is_busy() {
            return;
        }
        let spans = self.teleseismic_spans();
        if self.spans_unloaded(&spans) || self.wphase_owed() {
            self.magnitude_note = self.session.message().cloned();
            self.measure_with(spans);
        }
    }

    /// Whether some of `spans` is not loaded yet: where the session fetches
    /// from an archive, the store would still fetch part of it
    /// ([`crate::store::ChannelStore::would_fetch`]); in a review desk with
    /// a history service, its records lack part of it
    /// ([`Self::desk_pieces`]). Nothing to fetch from: loaded.
    pub(super) fn spans_unloaded(&self, spans: &Spans) -> bool {
        if self.fetches_archive() {
            let now = self.effective_now();
            spans
                .iter()
                .any(|(nslc, &(t0, t1))| self.store.would_fetch(nslc, t0, t1, now))
        } else {
            self.desk_span_service().is_some() && !self.desk_pieces(spans).is_empty()
        }
    }

    /// Channels that settled without samples, and channels whose
    /// teleseismic span the archive did not fill, are named in the result's
    /// message; they do not stop the computation. Once it starts the store
    /// no longer loads the spans. A review desk first fetches the spans its
    /// records lack ([`Self::desk_spans_pending`]).
    fn pump_magnitudes(&mut self) {
        if !self.session.magnitudes_waiting || self.active.is_some() {
            return;
        }
        let desk_fetching = self.desk_spans_pending();
        let now = self.settle_now();
        if desk_fetching || (self.stations.is_empty() && self.stations_pending) {
            self.announce_loading();
            return;
        }
        let missing = match self.window_data(now) {
            WindowData::Loading => {
                self.announce_loading();
                return;
            }
            WindowData::Missing(channels) => channels,
            WindowData::Ready { missing } => missing,
        };
        let missing = self.with_unfilled_spans(missing, now);
        self.finish_loading();
        self.session.magnitudes_waiting = false;
        self.reset_progress_gate();
        let spans = std::mem::take(&mut self.magnitude_spans);
        self.refresh_viewports(now);
        if let Some(DepthState::Waiting(run)) = self.depth.state.take() {
            self.depth_ready(run);
            return;
        }
        match self.far.take() {
            Some(FarState::Waiting {
                targets,
                cause,
                pass,
            }) => {
                self.start_far_pick_job(targets, cause, pass, missing);
            }
            far => {
                self.far = far;
                self.start_magnitudes(missing, &spans);
            }
        }
    }

    /// The magnitudes' regional model for an event located in `origin`: the
    /// 1-D model of the bundled regional model the origin names
    /// ([`located_regionally`]: the chosen model, or another region's the
    /// desk kept in its place), so its windows follow the model that fit
    /// the picks; else (a global table, Swarm's default, a custom model, no
    /// origin) the catalogue's default 1-D ([`Self::resolve_1d`]).
    pub(super) fn magnitude_1d(
        &self,
        origin: Option<&Origin>,
    ) -> qn_pipeline::Result<ResolvedModel> {
        match origin.and_then(located_regionally) {
            Some(model) => self.registry.resolve_1d_of(model),
            None => self.resolve_1d(),
        }
    }

    /// Each scope vertical's record for the teleseismic magnitudes
    /// ([`Self::spans_for`]). Horizontal and acceleration channels (the
    /// teleseismic scales read vertical seismometers) and stations without
    /// coordinates have none.
    fn teleseismic_spans(&self) -> Spans {
        if self.session.workspace().current().origin.is_none() {
            return Spans::new();
        }
        let located = located_stations(&self.stations);
        self.spans_for(
            self.session
                .channels()
                .iter()
                .filter(|nslc| teleseismic_vertical(nslc))
                .filter_map(|nslc| Some((nslc, *located.get(&station_codes(nslc))?))),
        )
    }

    /// Each station with a P pick on the current event, with its earliest,
    /// the first listed of several at that time. A pick whose time is not
    /// finite does not count.
    pub(super) fn earliest_p(&self) -> BTreeMap<StationId, &Pick> {
        let workspace = self.session.workspace();
        let mut first: BTreeMap<StationId, &Pick> = BTreeMap::new();
        for entry in workspace.event_picks(workspace.current_id()) {
            let pick = &entry.pick;
            if pick.phase != Phase::P || !pick.time.is_finite() {
                continue;
            }
            let earliest = first.entry(pick.nslc.station_id()).or_insert(pick);
            if pick.time < earliest.time {
                *earliest = pick;
            }
        }
        first
    }

    /// The record each of `receivers` (a channel and its station) is
    /// fetched over for the teleseismic magnitudes, and in a review desk
    /// the W phase ([`Self::wphase_delta`]): [`qn_magnitude::fetch_span`]
    /// with the job's settings, a margin before what each scale needs, at
    /// a station 2° or more from the current event's
    /// epicentre: P its earliest P pick, else the magnitudes' travel times
    /// ([`MagnitudeTravelTimes`]: the regional 1-D model
    /// ([`Self::magnitude_1d`]) out to 1000 km and the desk's global table
    /// beyond, or that table for every station when the origin was located
    /// in it). When the origin's depth is one the arrival times could not
    /// resolve ([`depth_unresolvable`]), a station at the depth-phase
    /// step's distances also holds the record that step reads round its P
    /// ([`depth_phase_span`]): the span is the union of both. Nearer
    /// stations, stations without coordinates and an event without an
    /// origin have none.
    pub(super) fn spans_for<'a>(
        &self,
        receivers: impl IntoIterator<Item = (&'a Nslc, &'a Station)>,
    ) -> Spans {
        let mut spans = Spans::new();
        let Some(origin) = &self.session.workspace().current().origin else {
            return spans;
        };
        let hypo = origin.hypo;
        if !(hypo.time.is_finite() && hypo.lat.is_finite() && hypo.lon.is_finite()) {
            return spans;
        }
        let receivers: Vec<(&Nslc, &Station)> = receivers
            .into_iter()
            .filter(|(_, s)| s.lat.is_finite() && s.lon.is_finite())
            .collect();
        if receivers.is_empty() {
            return spans;
        }
        let regional = self.magnitude_1d(Some(origin)).ok();
        let choice = regional.as_ref().map_or_else(
            || ModelChoice::new(BundledModel::with_role(Role::Default)),
            |model| model.choice.clone(),
        );
        let global = self
            .registry
            .resolve_global(&choice, BundledModel::with_role(Role::DeskGlobal))
            .ok();
        let tt = MagnitudeTravelTimes::new(
            regional.as_ref().map(|m| m as &dyn TravelTimeModel),
            global.as_ref().map(|m| m as &dyn TravelTimeModel),
            located_globally(origin),
        );
        let picked = self.earliest_p();
        let src = TtSource {
            lat: hypo.lat,
            lon: hypo.lon,
            depth_km: hypo.depth_km,
        };
        let cfg = MagnitudeConfig::default();
        let depth_phases = depth_unresolvable(origin.depth_source);
        for (nslc, station) in receivers {
            let id = nslc.station_id();
            let deg = geo::distance_deg(hypo.lat, hypo.lon, station.lat, station.lon);
            let km = geo::distance_km(hypo.lat, hypo.lon, station.lat, station.lon);
            let tp = picked.get(&id).map(|pick| pick.time).or_else(|| {
                let rcv = TtReceiver {
                    id: id.to_string(),
                    lat: station.lat,
                    lon: station.lon,
                    elev_km: station.elev_km(),
                };
                tt.travel_time(Phase::P, &src, &rcv)
                    .map(|t| hypo.time + t.time)
                    .filter(|t| t.is_finite())
            });
            let w_delta = self.wphase_delta(&hypo, station.lat, station.lon, tp);
            let span = fetch_span(&hypo, deg, km, tp, &cfg, w_delta);
            let depth = tp
                .filter(|_| depth_phases)
                .and_then(|tp| depth_phase_span(deg, tp));
            let span = match (span, depth) {
                (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
                (a, b) => a.or(b),
            };
            if let Some(span) = span {
                spans.insert(nslc.clone(), span);
            }
        }
        spans
    }

    /// Whether the session reads missing data from an archive: not offline
    /// (imported files or a fetched history), and some source has an FDSN
    /// or wave-server client. Only then does a magnitude job load its
    /// teleseismic spans; otherwise it reads what is held.
    fn fetches_archive(&self) -> bool {
        !self.offline_mode && self.has_archive_client()
    }

    /// The windows the store loads for a waiting magnitude job: each
    /// channel's teleseismic span, as it is (a span ending after now is
    /// fetched up to now, a live channel's tail inside the grace period is
    /// left to the stream, and nothing waits for what has not happened).
    /// None when no magnitude job waits or the session has no archive.
    pub(super) fn magnitude_windows(&self) -> Vec<VisibleWindow> {
        if !self.session.magnitudes_waiting || !self.fetches_archive() {
            return Vec::new();
        }
        self.magnitude_spans
            .iter()
            .map(|(nslc, &(t0, t1))| VisibleWindow {
                viewer: MAGNITUDE_VIEWER.into(),
                nslc: nslc.clone(),
                t0,
                t1,
            })
            .collect()
    }

    /// Stops loading the teleseismic spans of a magnitude job that no longer
    /// waits (cancelled or dropped).
    pub(super) fn end_magnitude_wait(&mut self) {
        self.magnitude_note = None;
        self.far = None;
        self.depth.drop_wait();
        self.desk_spans.drop_run();
        if self.magnitude_spans.is_empty() {
            return;
        }
        self.magnitude_spans.clear();
        self.refresh_viewports(self.effective_now());
    }

    /// `missing`, plus the scope channels whose teleseismic span holds no
    /// samples outside the scope window once the archive (or a desk's
    /// history service) has answered (its read failed or found nothing), in
    /// scope order. A span that lies in the window, or has not begun, names
    /// nothing; nor does any span in a desk of imported files alone.
    fn with_unfilled_spans(&self, missing: Vec<Nslc>, now: Epoch) -> Vec<Nslc> {
        let Some(window) = self.session.window() else {
            return missing;
        };
        if self.magnitude_spans.is_empty()
            || !(self.fetches_archive() || self.desk_span_service().is_some())
        {
            return missing;
        }
        let unfilled = |nslc: &Nslc| {
            self.magnitude_spans.get(nslc).is_some_and(|&span| {
                let extra: Vec<(Epoch, Epoch)> = outside(span, window)
                    .into_iter()
                    .map(|(t0, t1)| (t0, t1.min(now)))
                    .filter(|(t0, t1)| t1 > t0)
                    .collect();
                !extra.is_empty() && !extra.iter().any(|&(t0, t1)| self.holds(nslc, t0, t1, now))
            })
        };
        self.session
            .channels()
            .iter()
            .filter(|nslc| missing.contains(nslc) || unfilled(nslc))
            .cloned()
            .collect()
    }

    fn pump_autopick(&mut self) {
        if !self.session.autopick || self.active.is_some() {
            return;
        }
        let now = self.settle_now();
        if self.stations.is_empty() && self.stations_pending {
            self.announce_loading();
            return;
        }
        match self.window_data(now) {
            WindowData::Loading => self.announce_loading(),
            WindowData::Missing(channels) => {
                let message = if channels.is_empty() {
                    MessageView::new("event.no_channels")
                } else {
                    missing_message(&channels)
                };
                self.finish_loading();
                self.reset_progress_gate();
                self.fail(message);
            }
            WindowData::Ready { missing } => {
                if self.stations.is_empty() {
                    self.reset_progress_gate();
                    self.fail(MessageView::new("event.no_station_coordinates"));
                    return;
                }
                self.session.autopick = false;
                self.finish_loading();
                self.start_pick(missing);
            }
        }
    }

    fn announce_loading(&mut self) {
        self.session.mark_loading();
        let (done, total) = self.loading_counts();
        self.update_progress("loading", done, total);
    }

    /// Scope channels settled out of all of them. The unit is channels, the
    /// same ones [`Self::window_data`] waits on, so the count reaches its total
    /// exactly when the job can start.
    fn loading_counts(&self) -> (u32, u32) {
        let channels = self.session.channels();
        let done = if self.session.window().is_none() {
            0
        } else {
            settled_count(channels, |nslc| ChannelFill {
                held: false,
                pending: !self.scope_settled.contains(nslc),
            })
        };
        (as_u32(done), as_u32(channels.len()))
    }

    /// Sends the loading count at its total once the scope has settled, so
    /// the bar never jumps from a partial count to the next stage.
    fn finish_loading(&mut self) {
        if self
            .session
            .progress()
            .is_some_and(|progress| progress.stage == "loading")
        {
            let total = as_u32(self.session.channels().len());
            self.update_progress("loading", total, total);
        }
    }

    /// One clock reading for a whole check of the scope. The visible windows
    /// are refreshed at that same instant first: they end at `now` when they
    /// follow it, and the scheduler only treats a tail as live latency (not
    /// something to fetch) when its window reaches `now`. Read at two instants,
    /// a latency tail looked like a hole the archive still owed, and auto-pick
    /// on a live window waited for the live data to fill it.
    fn settle_now(&mut self) -> Epoch {
        let now = self.effective_now();
        self.refresh_viewports(now);
        self.latch_settled(now);
        now
    }

    /// Adds the scope channels the archive no longer owes anything to
    /// [`Self::scope_settled`].
    fn latch_settled(&mut self, now: Epoch) {
        if self.session.window().is_none() {
            return;
        }
        let newly: Vec<Nslc> = self
            .session
            .channels()
            .iter()
            .filter(|nslc| !self.scope_settled.contains(*nslc) && !self.owed(nslc, now))
            .cloned()
            .collect();
        self.scope_settled.extend(newly);
    }

    /// The spans a waiting job needs of `nslc`: the scope window, and while
    /// magnitudes wait the channel's teleseismic span. Empty without a scope.
    fn wait_spans(&self, nslc: &Nslc) -> Vec<(Epoch, Epoch)> {
        let Some(window) = self.session.window() else {
            return Vec::new();
        };
        let mut spans = vec![window];
        if self.session.magnitudes_waiting
            && let Some(&span) = self.magnitude_spans.get(nslc)
        {
            spans.push(span);
        }
        spans
    }

    /// Whether the archive still owes `nslc` part of its [`Self::wait_spans`],
    /// or a desk's fetch of its teleseismic span has not answered.
    fn owed(&self, nslc: &Nslc, now: Epoch) -> bool {
        self.desk_spans.owes(nslc)
            || self
                .wait_spans(nslc)
                .into_iter()
                .any(|(t0, t1)| self.store.archive_pending(nslc, t0, t1, now))
    }

    /// Whether some samples of `nslc` in `[t0, t1]` are held.
    pub(super) fn holds(&self, nslc: &Nslc, t0: Epoch, t1: Epoch, now: Epoch) -> bool {
        self.store
            .coverage(nslc, t0, t1, now)
            .iter()
            .any(|span| span.state == Coverage::Held)
    }

    /// At most ten progress notices a second. A new stage, and a count that
    /// has reached its total, are sent at once. Entering `picking` lists
    /// every scope station as waiting; from then on its count comes from the
    /// rows (see [`Self::on_analysis_row`]).
    pub(super) fn update_progress(&mut self, stage: &str, done: u32, total: u32) {
        let current = self.session.progress();
        let same = current.is_some_and(|progress| {
            progress.stage == stage && progress.done == done && progress.total == total
        });
        if same && self.emitted_stage.as_deref() == Some(stage) && !self.progress_dirty {
            return;
        }
        let entering = current.is_none_or(|progress| progress.stage != stage);
        self.session.set_progress(stage, done, total);
        if entering && stage == "picking" {
            self.session.start_rows();
        }
        let stage_changed = self.emitted_stage.as_deref() != Some(stage);
        let complete = total > 0 && done == total;
        let due = self
            .last_progress_emit
            .is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL);
        if stage_changed || complete || due {
            self.push_progress();
        } else {
            self.progress_dirty = true;
        }
    }

    fn push_progress(&mut self) {
        self.emitted_stage = self
            .session
            .progress()
            .map(|progress| progress.stage.clone());
        self.last_progress_emit = Some(Instant::now());
        self.progress_dirty = false;
        self.emit_event();
    }

    /// Runs after every batch of messages: a pending change goes out once
    /// the pace allows.
    pub(super) fn flush_progress(&mut self) {
        if !self.progress_dirty {
            return;
        }
        let due = self
            .last_progress_emit
            .is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL);
        if due {
            self.push_progress();
        }
    }

    pub(super) fn reset_progress_gate(&mut self) {
        self.progress_dirty = false;
        self.emitted_stage = None;
        self.last_progress_emit = None;
    }

    pub(super) fn refuse_if_busy(&mut self) -> bool {
        if !self.session.is_busy() {
            return false;
        }
        self.say(MessageView::new("event.busy"));
        true
    }

    pub(super) fn abandon_job(&mut self) {
        if let Some(job) = self.active.take() {
            job.cancel.store(true, Ordering::SeqCst);
        }
        self.session.stop_running();
        self.global_stations.drop_run();
        self.end_magnitude_wait();
        self.depth.drop_run();
        self.reset_progress_gate();
    }

    pub(super) fn cancel_requested(&mut self) {
        self.forget_magnitude_due();
        if let Some(job) = self.active.as_ref() {
            job.cancel.store(true, Ordering::SeqCst);
            // Positions held back by the pace describe a job that is stopping.
            self.progress_dirty = false;
            return;
        }
        if self.session.autopick || self.session.magnitudes_waiting || self.session.is_busy() {
            self.global_stations.drop_run();
            self.reset_progress_gate();
            self.session.finish_cancelled();
            self.end_magnitude_wait();
            self.emit_event();
        }
    }

    /// The running job when its id is `id`.
    fn active_job(&self, id: u64) -> Option<&ActiveJob> {
        self.active.as_ref().filter(|job| job.id == id)
    }

    pub(super) fn on_analysis_progress(&mut self, id: u64, stage: String, done: u32, total: u32) {
        if self.active_job(id).is_none_or(ActiveJob::cancelled) {
            return;
        }
        self.update_progress(&stage, done, total);
    }

    /// A station's row. Positions and starts keep to the progress pace; a
    /// finished or failed station goes out at once, so the last one (the
    /// full count) is sent before the next stage can replace it. Finishing
    /// also counts the station in `done`, in the same update
    /// ([`EventSession::update_row`]): one message carries both, so no
    /// notice shows a finished row without its count, or the reverse.
    ///
    /// [`EventSession::update_row`]: crate::event::EventSession::update_row
    pub(super) fn on_analysis_row(&mut self, id: u64, station: &str, update: RowUpdate) {
        if self.active_job(id).is_none_or(ActiveJob::cancelled) {
            return;
        }
        let finished = matches!(update, RowUpdate::Done | RowUpdate::Failed(_));
        if !self.session.update_row(station, update) {
            return;
        }
        if finished {
            self.push_progress();
        } else {
            self.progress_dirty = true;
        }
    }

    pub(super) fn on_analysis_done(&mut self, id: u64, result: AnalysisResult) {
        let Some(job) = self.active.take_if(|job| job.id == id) else {
            return;
        };
        let result = if job.cancelled() {
            AnalysisResult::Cancelled
        } else {
            result
        };
        let ActiveJob {
            missing,
            target,
            note,
            due,
            ..
        } = job;
        let target = target.unwrap_or_else(|| self.session.current_id().to_string());
        self.reset_progress_gate();
        match result {
            AnalysisResult::Cancelled => {
                self.far = None;
                self.depth.drop_run();
                self.session.finish_cancelled();
                self.emit_event();
            }
            AnalysisResult::Pick(Ok(outcome)) => {
                let measured = outcome.summary.measured.clone();
                self.session.apply_auto(outcome, &missing);
                if measured.iter().any(|id| id == self.session.current_id()) {
                    self.magnitudes_measured();
                    if self.wphase_owed() {
                        // Its magnitudes have no Mww: the job measures it.
                        self.restore_magnitude_due(Some(Instant::now()));
                    }
                }
                self.viewports.note_event();
                self.emit_event();
                self.emit_frames();
                self.far_after_autopick();
            }
            AnalysisResult::Pick(Err(message)) => {
                self.fail(message);
            }
            AnalysisResult::Locate(Ok(located)) => {
                self.session.set_origin_and_magnitudes_for(
                    &target,
                    located.origin,
                    located.arrivals,
                    located.fallback_1d,
                    located.magnitudes,
                );
                if let Some(note) = located.global {
                    self.session.note(note);
                }
                // The location measured the magnitudes from these inputs.
                self.magnitudes_measured();
                self.viewports.note_event();
                self.emit_event();
                self.emit_frames();
                if target != self.session.current_id() {
                    self.far = None;
                    self.depth.drop_run();
                } else if self.depth_located() {
                    // The depth the step measured, held: what follows the
                    // step followed.
                } else if !self.far_located(&located.models)
                    && !self.start_depth_phases(Then::AfterLocate)
                {
                    self.magnitudes_after_locate();
                }
            }
            AnalysisResult::Locate(Err(message)) => {
                self.restore_magnitude_due(due);
                self.fail(message);
            }
            AnalysisResult::Magnitudes(outcome) => {
                if !self.measured_result_holds() {
                    // The event's inputs changed while it measured: the
                    // result is dropped, and measured again from them.
                    self.session.stop_running();
                    self.restore_magnitude_due(Some(Instant::now()));
                    self.emit_event();
                    return;
                }
                self.note_wphase_rerun(&target, outcome.wphase_rerun_at);
                self.session.set_magnitudes_and_cmt_for(&target, *outcome);
                if !missing.is_empty() {
                    self.session.note(missing_message(&missing));
                } else if let Some(note) = note
                    && self.session.message().is_none()
                {
                    self.session.note(note);
                }
                self.emit_event();
            }
            AnalysisResult::FarPick(picks) => {
                self.on_far_picks(&target, picks);
            }
            AnalysisResult::DepthPhases(measured) => {
                self.on_depth_phases(&target, measured);
            }
        }
    }

    pub(super) fn store_picker(&mut self, picker: Arc<PhaseNet>) {
        if self.phasenet.is_none() {
            self.phasenet = Some(picker);
        }
    }

    pub(super) fn next_job(&mut self) -> JobHeader {
        self.job_seq = self.job_seq.wrapping_add(1);
        JobHeader {
            id: self.job_seq,
            cancel: Arc::new(AtomicBool::new(false)),
            delay: self.cfg.job_delay,
        }
    }

    pub(super) fn launch(&mut self, missing: Vec<Nslc>, job: AnalysisJob) {
        let target = match &job {
            AnalysisJob::Pick(_) => None,
            AnalysisJob::Locate(_)
            | AnalysisJob::Magnitudes(_)
            | AnalysisJob::FarPick(_)
            | AnalysisJob::DepthPhases(_) => Some(self.session.current_id().to_string()),
        };
        let note = self
            .magnitude_note
            .take()
            .filter(|_| matches!(job, AnalysisJob::Magnitudes(_)));
        let head = job.head();
        self.active = Some(ActiveJob {
            id: head.id,
            cancel: Arc::clone(&head.cancel),
            missing,
            target,
            note,
            due: None,
        });
        if self.analysis_tx.send(job).is_err() {
            self.active = None;
            self.reset_progress_gate();
            self.fail(MessageView::new("event.error").arg("text", "analysis worker has stopped"));
        }
    }

    /// What the scope has of the spans a waiting job needs
    /// ([`Self::wait_spans`]), once [`Self::settle_now`] has settled it.
    fn window_data(&self, now: Epoch) -> WindowData {
        if self.session.window().is_none() {
            return WindowData::Missing(Vec::new());
        }
        classify_window(self.session.channels(), |nslc| {
            let pending = !self.scope_settled.contains(nslc);
            let spans = self.wait_spans(nslc);
            ChannelFill {
                held: !pending && spans.iter().any(|&(t0, t1)| self.holds(nslc, t0, t1, now)),
                pending,
            }
        })
    }

    /// The scope channels' samples over the scope window, each joined with
    /// its span in `extra`.
    fn window_traces(&self, extra: &Spans) -> Vec<Trace> {
        let Some(window) = self.session.window() else {
            return Vec::new();
        };
        self.session
            .channels()
            .iter()
            .flat_map(|nslc| self.read_spans(nslc, window, extra))
            .collect()
    }

    /// The samples of `nslc` held over `window` and its span in `extra`,
    /// overlapping or touching spans read once.
    pub(super) fn read_spans(
        &self,
        nslc: &Nslc,
        window: (Epoch, Epoch),
        extra: &Spans,
    ) -> Vec<Trace> {
        let Some(buffer) = self.store.buffer(nslc) else {
            return Vec::new();
        };
        let spans = std::iter::once(window).chain(extra.get(nslc).copied());
        merge_spans(spans)
            .into_iter()
            .flat_map(|(t0, t1)| buffer.extract(t0, t1))
            .collect()
    }

    fn start_pick(&mut self, missing: Vec<Nslc>) {
        let Some(window) = self.session.window() else {
            self.fail(MessageView::new("event.no_channels"));
            return;
        };
        let model = match self.monitor_model() {
            Ok(model) => model,
            Err(text) => {
                self.fail(MessageView::new("event.error").arg("text", text));
                return;
            }
        };
        let picker = self.phasenet.clone();
        let traces = self.window_traces(&Spans::new());
        let channels = self.session.channels().to_vec();
        let stations = self.stations.clone();
        let workspace = self.session.workspace().clone();
        let data_dir = self.cfg.data_dir.clone();
        let step_delay = self.cfg.step_delay;
        self.session.mark_pending("picking");
        if picker.is_none() {
            self.update_progress("model", 0, 0);
        } else {
            self.update_progress("picking", 0, 0);
        }
        let job = AnalysisJob::Pick(PickJob {
            head: self.next_job(),
            picker,
            traces,
            window,
            channels,
            stations,
            model,
            workspace,
            data_dir,
            step_delay,
        });
        self.launch(missing, job);
    }

    pub(super) fn start_locate(&mut self, model: String, station_terms: bool) {
        let start = self.session.start();
        self.locate_from(model, station_terms, start, None);
    }

    /// [`Self::start_locate`] from `start`, the depth held at `held` (the
    /// one the depth-phase step measured) when given.
    pub(super) fn locate_from(
        &mut self,
        model: String,
        station_terms: bool,
        start: Option<Hypocenter>,
        held: Option<HeldDepth>,
    ) {
        if let Some(why) = self.session.locate_block() {
            self.say(why);
            return;
        }
        // The magnitude run gives way: the location measures them itself.
        self.supersede_magnitudes();
        let choice = match model_choice(&model, station_terms) {
            Ok(choice) => choice,
            Err(err) => {
                self.say(err);
                return;
            }
        };
        // Stations beyond the 3-D tables' reach are not queued (the
        // registry counts them `outside`).
        if choice.is_3d()
            && let Some(registry) = &self.tables
        {
            registry.request_tables(&self.pick_stations());
            let progress = table_view(registry.table_progress());
            self.session.set_tables(progress);
        }
        let registry = if choice.is_3d() {
            self.tables.as_ref().unwrap_or(&self.registry)
        } else {
            &self.registry
        };
        let resolved = match registry.resolve(&choice) {
            Ok(model) => model,
            Err(err) => {
                self.fail(error_text(err));
                return;
            }
        };
        // The global attempt (the catalogue's desk global table, AK135):
        // without its table the desk locates in the chosen model alone.
        let global = self
            .registry
            .resolve_global(&choice, BundledModel::with_role(Role::DeskGlobal))
            .inspect_err(|err| log::warn!("global location off: {err}"))
            .ok()
            .map(Box::new);
        let fallback_1d = choice.is_3d() && resolved.tables_ready() == 0;
        let event = self.session.event();
        let stations = self.stations.clone();
        // Other regions' models whose validity holds the picked stations
        // (and the start), tried beside the chosen one. Stations beyond
        // FAR_PICK_KM (teleseismic P) say nothing about the region.
        let others = if global.is_some() {
            let picked = StationIndex::new(self.pick_stations());
            let picked = regional_positions(&event, &picked, start.as_ref());
            self.registry
                .resolve_other_regions(&choice, &picked, start.map(|h| (h.lat, h.lon)))
        } else {
            Vec::new()
        };
        let traces = self.locate_traces(&event, &Spans::new());
        let mag_model = self.resolve_1d().ok().map(Box::new);
        let data_dir = self.cfg.data_dir.clone();
        // The location measures the magnitudes from these inputs too.
        let due = self.take_magnitude_due();
        self.session.mark_pending("locating");
        self.update_progress("locating", 0, 0);
        let job = AnalysisJob::Locate(LocateJob {
            head: self.next_job(),
            event,
            stations,
            traces,
            model: resolved,
            others,
            global,
            mag_model,
            data_dir,
            start,
            fallback_1d,
            held,
        });
        self.launch(Vec::new(), job);
        match self.active.as_mut() {
            Some(active) => active.due = due,
            None => self.restore_magnitude_due(due),
        }
    }

    /// Waveforms for computing magnitudes & CMT: in offline file/history mode,
    /// extracts `[t0 - 120, t1 + 180]` across all loaded stations so regional
    /// broadband stations (≥ 50 km) are available for CMT; otherwise uses the
    /// active event scope or falls back to picked stations. Each channel's
    /// span in `extra` (the teleseismic spans) is read with it.
    fn locate_traces(&self, event: &Event, extra: &Spans) -> Vec<Trace> {
        let (first, last) = event
            .picks
            .iter()
            .map(|pick| pick.time)
            .chain(event.origin.as_ref().map(|origin| origin.hypo.time))
            .filter(|t| t.is_finite())
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(first, last), t| {
                (first.min(t), last.max(t))
            });
        let window = first.is_finite().then_some((first - 120.0, last + 180.0));
        if self.offline_mode
            && let Some(window) = window
        {
            let out: Vec<Trace> = self
                .subscribed
                .iter()
                .flat_map(|nslc| self.read_spans(nslc, window, extra))
                .collect();
            if !out.is_empty() {
                return out;
            }
        }
        let traces = self.window_traces(extra);
        if !traces.is_empty() {
            return traces;
        }
        let Some(window) = window else {
            return Vec::new();
        };
        let picked: HashSet<(&str, &str)> = event
            .picks
            .iter()
            .map(|pick| station_codes(&pick.nslc))
            .collect();
        self.subscribed
            .iter()
            .filter(|nslc| picked.contains(&station_codes(nslc)))
            .flat_map(|nslc| self.read_spans(nslc, window, extra))
            .collect()
    }

    /// [`Self::compute_magnitudes`] has checked the prerequisites; nothing can
    /// change them while the data loads because edits are refused then.
    /// The windows come from the regional 1-D model ([`Self::magnitude_1d`])
    /// out to [`qn_pipeline::magnitude::REGIONAL_TT_MAX_KM`] and AK135
    /// beyond, or AK135 everywhere for an origin located in a global table.
    /// The job reads each channel's teleseismic span in `spans` with the
    /// scope. When the event's inputs changed while the run waited, it is
    /// dropped and due again ([`Self::measured_inputs_hold`]).
    ///
    /// With no samples to read there is nothing to measure: no job runs and
    /// the event keeps the magnitudes it has, as a location without
    /// waveforms keeps them. The channels without data are named; else the
    /// message shown before comes back.
    fn start_magnitudes(&mut self, missing: Vec<Nslc>, spans: &Spans) {
        if !self.measured_inputs_hold() {
            self.drop_measuring();
            self.restore_magnitude_due(Some(Instant::now()));
            self.emit_event();
            return;
        }
        let event = self.session.event();
        let traces = self.locate_traces(&event, spans);
        if traces.is_empty() {
            let note = self.magnitude_note.take();
            self.far = None;
            self.session.stop_waiting();
            self.reset_progress_gate();
            if !missing.is_empty() {
                self.session.note(missing_message(&missing));
            } else if let Some(note) = note {
                self.session.note(note);
            }
            self.emit_event();
            return;
        }
        let resolved = match self.magnitude_1d(event.origin.as_ref()) {
            Ok(model) => model,
            Err(err) => {
                self.fail(error_text(err));
                return;
            }
        };
        // The teleseismic stations' windows (the catalogue's desk global
        // table, AK135): without it they measure from their P picks alone.
        let global = self
            .registry
            .resolve_global(&resolved.choice, BundledModel::with_role(Role::DeskGlobal))
            .inspect_err(|err| log::warn!("teleseismic magnitude windows off: {err}"))
            .ok()
            .map(Box::new);
        let stations = self.stations.clone();
        self.session.mark_measuring();
        self.update_progress("magnitudes", 0, 0);
        let job = AnalysisJob::Magnitudes(MagnitudeJob {
            head: self.next_job(),
            event,
            stations,
            traces,
            model: resolved,
            global,
            data_dir: self.cfg.data_dir.clone(),
            wphase: self.wphase_setup(),
        });
        self.launch(missing, job);
    }
}

pub(super) fn analysis_worker(rx: Receiver<AnalysisJob>, tx: Sender<Msg>) {
    while let Ok(job) = rx.recv() {
        match job {
            AnalysisJob::Pick(job) => run_pick_job(job, &tx),
            AnalysisJob::Locate(job) => run_locate_job(job, &tx),
            AnalysisJob::Magnitudes(job) => run_magnitude_job(job, &tx),
            AnalysisJob::FarPick(job) => run_far_pick_job(job, &tx),
            AnalysisJob::DepthPhases(job) => run_depth_phase_job(job, &tx),
        }
    }
}

pub(super) fn report(tx: &Sender<Msg>, id: u64, stage: &str, done: u32, total: u32) {
    let _ = tx.send(Msg::AnalysisProgress {
        id,
        stage: stage.to_string(),
        done,
        total,
    });
}

pub(super) fn finish(tx: &Sender<Msg>, id: u64, result: AnalysisResult) {
    let _ = tx.send(Msg::AnalysisDone { id, result });
}

/// `true` when the job was cancelled; it has then reported so.
pub(super) fn stopped(tx: &Sender<Msg>, job: &JobHeader) -> bool {
    let stop = job.cancelled();
    if stop {
        finish(tx, job.id, AnalysisResult::Cancelled);
    }
    stop
}

/// Sits out the job's test delay first: `true` when it was cancelled
/// meanwhile; it has then reported so.
pub(super) fn stopped_in_delay(tx: &Sender<Msg>, job: &JobHeader) -> bool {
    let stop = cancelled_during(job.delay, &job.cancel);
    if stop {
        finish(tx, job.id, AnalysisResult::Cancelled);
    }
    stop
}

/// `true` when the job should stop. The wait is the test delay, checked often
/// so cancel and shutdown do not sit out the whole pause.
fn cancelled_during(delay: Duration, cancel: &AtomicBool) -> bool {
    let deadline = Instant::now() + delay;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return cancel.load(Ordering::SeqCst);
        }
        std::thread::sleep(Duration::from_millis(20).min(deadline.saturating_duration_since(now)));
    }
}

pub(super) fn load_picker() -> Result<Arc<PhaseNet>, MessageView> {
    let net = PhaseNet::from_onnx_bytes(crate::assets::PHASENET_ONNX, PhaseNetConfig::default())
        .map_err(error_text)?;
    Ok(Arc::new(net))
}

fn run_pick_job(job: PickJob, tx: &Sender<Msg>) {
    let head = &job.head;
    let id = head.id;
    if stopped_in_delay(tx, head) {
        return;
    }
    let picker = if let Some(picker) = job.picker {
        picker
    } else {
        report(tx, id, "model", 0, 0);
        if stopped(tx, head) {
            return;
        }
        match load_picker() {
            Ok(picker) => {
                let _ = tx.send(Msg::PickerReady {
                    picker: Arc::clone(&picker),
                });
                if stopped(tx, head) {
                    return;
                }
                picker
            }
            Err(message) => {
                finish(tx, id, AnalysisResult::Pick(Err(message)));
                return;
            }
        }
    };
    let instruments = match group_traces(&job.traces, Some(job.window), &GroupConfig::default()) {
        Ok(instruments) => instruments,
        Err(err) => {
            finish(tx, id, AnalysisResult::Pick(Err(error_text(err))));
            return;
        }
    };
    if instruments.is_empty() {
        finish(
            tx,
            id,
            AnalysisResult::Pick(Err(missing_message(&job.channels))),
        );
        return;
    }
    if stopped(tx, head) {
        return;
    }
    let total = as_u32(instruments.len());
    // The only count message: after it, each finished instrument's row
    // message is its count (`on_station`'s counts, sent from several threads,
    // could overtake one another and the rows).
    report(tx, id, "picking", 0, total);
    let index = StationIndex::new(job.stations);
    let row_tx = tx.clone();
    let row = move |station: &StationId, update: RowUpdate| {
        let _ = row_tx.send(Msg::AnalysisRow {
            id,
            station: station.to_string(),
            update,
        });
    };
    let on_start = |station: &StationId| row(station, RowUpdate::Started);
    let on_position = |station: &StationId, t: Epoch| {
        row(station, RowUpdate::ReadTo(t));
        if !job.step_delay.is_zero() {
            std::thread::sleep(job.step_delay);
        }
    };
    let on_finish = |station: &StationId| row(station, RowUpdate::Done);
    let on_failure =
        |station: &StationId, error: &str| row(station, RowUpdate::Failed(error.to_string()));
    let picked = auto_pick_with(
        &picker,
        &instruments,
        &AutoPickConfig {
            keep_curves: false,
            ..AutoPickConfig::default()
        },
        &PickControl {
            on_station: None,
            cancel: Some(&head.cancel),
            on_start: Some(&on_start),
            on_position: Some(&on_position),
            on_finish: Some(&on_finish),
            on_failure: Some(&on_failure),
        },
    );
    // Copies of the traces, padded to the window: not needed any more.
    drop(instruments);
    if picked.cancelled || head.cancelled() {
        finish(tx, id, AnalysisResult::Cancelled);
        return;
    }
    report(tx, id, "associating", 0, 0);
    if stopped(tx, head) {
        return;
    }
    let mut workspace = job.workspace;
    let window = AutoWindow {
        t0: job.window.0,
        t1: job.window.1,
        channels: job.channels,
    };
    let locate = AutoLocateConfig::default();
    let magnitude = MagnitudeConfig::default();
    let gf_store = crate::assets::load_gf_store(job.data_dir.as_deref());
    let ctx = AutoContext {
        stations: &index,
        model: &job.model,
        traces: &job.traces,
        locate: &locate,
        magnitude: Some(&magnitude),
        gf_store: gf_store.as_deref(),
        cancel: Some(&head.cancel),
    };
    let mut progress = |stage: &str, done: u32, total: u32| report(tx, id, stage, done, total);
    let result = integrate(&mut workspace, picked.picks, &window, &ctx, &mut progress);
    if stopped(tx, head) {
        return;
    }
    match result {
        Ok(Some(summary)) => finish(
            tx,
            id,
            AnalysisResult::Pick(Ok(AutoOutcome { workspace, summary })),
        ),
        Ok(None) => finish(tx, id, AnalysisResult::Cancelled),
        Err(text) => finish(
            tx,
            id,
            AnalysisResult::Pick(Err(MessageView::new("event.error").arg("text", text))),
        ),
    }
}

fn run_locate_job(job: LocateJob, tx: &Sender<Msg>) {
    let head = &job.head;
    if stopped_in_delay(tx, head) {
        return;
    }
    let stations = StationIndex::new(job.stations.clone());
    let cfg = LocateConfig {
        fixed_depth: job.held.map(|h| h.depth_km),
        ..LocateConfig::default()
    };
    // The chosen model (where its validity holds the event), other regions'
    // models and the global one, the solution the picks fit clearly better
    // kept; the chosen model alone when the global table is missing.
    let others: Vec<&dyn TravelTimeModel> = job
        .others
        .iter()
        .map(|m| m as &dyn TravelTimeModel)
        .collect();
    let located = match job.global.as_deref() {
        Some(global) => locate_desk(
            &job.event,
            &stations,
            &DeskModels {
                chosen: &job.model,
                validity: job.model.validity.as_ref(),
                others: &others,
                global,
            },
            &cfg,
            job.start,
        ),
        None => locate_with_model(&job.event, &stations, &job.model, &cfg, job.start)
            .map(DeskLocation::chosen_only),
    };
    if stopped(tx, head) {
        return;
    }
    match located {
        Ok(desk) => {
            let global_kept = desk.global();
            // A regional solution with teleseismic arrivals timed them in
            // the global table (`locate_desk`).
            let models = ModelNames {
                model: desk.origin.velocity_model.clone(),
                far_model: job
                    .global
                    .as_deref()
                    .filter(|_| desk.far_picks > 0 && !global_kept)
                    .map(|g| g.name().to_string()),
            };
            let other_names: Vec<&str> = job.others.iter().map(ResolvedModel::name).collect();
            let note = desk_note(&desk, job.model.name(), &other_names, &models);
            let kept = match desk.kept {
                Kept::Global => job.global.as_deref().unwrap_or(&job.model),
                Kept::Other(i) => job.others.get(i).unwrap_or(&job.model),
                Kept::Chosen => &job.model,
            };
            let far_tt = models.far_model.as_ref().map(|_| {
                MagnitudeTravelTimes::new(
                    Some(kept as &dyn TravelTimeModel),
                    job.global.as_deref().map(|m| m as &dyn TravelTimeModel),
                    false,
                )
            });
            let marks: &dyn TravelTimeModel = match &far_tt {
                Some(tt) => tt,
                None => kept,
            };
            let origin = match job.held {
                // The locator reports a depth it was given as the user's,
                // held: this one was measured, with its own error.
                Some(held) => Origin {
                    depth_source: qn_core::DepthSource::DepthPhases,
                    depth_fixed: false,
                    erz_km: held.erz_km,
                    ..desk.origin
                },
                None => desk.origin,
            };
            let arrivals = theoretical_arrivals(marks, &origin.hypo, &stations)
                .into_iter()
                .map(|arrival| {
                    (
                        arrival.receiver_id,
                        ArrivalMark {
                            phase: arrival.phase.to_string(),
                            time: arrival.time,
                        },
                    )
                })
                .collect();
            let magnitudes = if !job.traces.is_empty() && !head.cancelled() {
                let mut located_event = job.event;
                located_event.origin = Some(origin.clone());
                let mut mag_stations = job.stations;
                enrich_stations_from_response_db(&mut mag_stations, origin.hypo.time);
                let gf_store = crate::assets::load_gf_store(job.data_dir.as_deref());
                let tt = MagnitudeTravelTimes::new(
                    magnitude_regional(&origin, kept, job.mag_model.as_deref()),
                    job.global
                        .as_deref()
                        .map(|m| m as &dyn qn_velocity::TravelTimeModel),
                    global_kept,
                );
                compute_magnitudes_full(
                    &located_event,
                    &mag_stations,
                    &job.traces,
                    (!tt.is_empty()).then_some(&tt as &dyn qn_velocity::TravelTimeModel),
                    &[],
                    &MagnitudeConfig::default(),
                    gf_store.as_deref(),
                )
            } else {
                MagnitudeOutcome::default()
            };
            if stopped(tx, head) {
                return;
            }
            finish(
                tx,
                head.id,
                AnalysisResult::Locate(Ok(Box::new(Located {
                    origin,
                    arrivals,
                    fallback_1d: job.fallback_1d && desk.kept == Kept::Chosen,
                    global: note,
                    models,
                    magnitudes,
                }))),
            );
        }
        Err(err) => finish(tx, head.id, AnalysisResult::Locate(Err(error_text(err)))),
    }
}

/// The regional part of a just-located event's magnitude windows: the kept
/// model's 1-D model when the origin names a bundled regional model (the
/// chosen one or another region's; [`Actor::magnitude_1d`] for a later
/// magnitude job), else `default`, the catalogue's default 1-D.
fn magnitude_regional<'a>(
    origin: &Origin,
    kept: &'a ResolvedModel,
    default: Option<&'a ResolvedModel>,
) -> Option<&'a dyn TravelTimeModel> {
    if located_regionally(origin).is_some() {
        Some(kept.layered.as_ref())
    } else {
        default.map(|m| m as &dyn TravelTimeModel)
    }
}

/// What the desk says when it kept another solution than the chosen
/// model's (`chosen`, its name; `others`, the other regions' models' names
/// in [`DeskModels::others`] order), and why. Every note names the model
/// used (`model`), its misfit (`misfit`, s) and the chosen model
/// (`chosen_model`).
///
/// Another region's model: it fit the picks better than the chosen one
/// (`event.other_model`, with `chosen_misfit`); the stations lie outside the
/// chosen model's area (`event.other_model_outside`); or the chosen model
/// found no solution (`event.other_model_only`).
///
/// The global table: it fit better than the best regional solution
/// (`event.global_model`, with that model as `regional` and its
/// `regional_misfit`); the stations lie outside the chosen model's area and
/// no other region's model holds them (`event.global_model_outside`); or
/// no regional model found a solution (`event.global_model_only`).
///
/// With arrivals beyond [`qn_pipeline::locate::FAR_PICK_KM`]
/// ([`DeskLocation::far_picks`]) the chosen model's solution says so too
/// (`event.located_far`, with their count `far`), and a regional
/// solution's note names the global table that timed them (`far_model`;
/// [`ModelNames`]).
///
/// `None` when the chosen model's solution was kept without such arrivals
/// (a kept solution always has a misfit).
fn desk_note(
    desk: &DeskLocation,
    chosen: &str,
    others: &[&str],
    models: &ModelNames,
) -> Option<MessageView> {
    let seconds = |m: f64| format!("{m:.2}");
    let name = |kept: Kept| match kept {
        Kept::Chosen => Some(chosen),
        Kept::Other(i) => others.get(i).copied(),
        Kept::Global => None,
    };
    let note = match desk.kept {
        Kept::Chosen if desk.far_picks > 0 => {
            MessageView::new("event.located_far").arg("far", desk.far_picks)
        }
        Kept::Chosen => return None,
        Kept::Other(_) if desk.outside => MessageView::new("event.other_model_outside"),
        Kept::Other(_) => match desk.chosen_misfit {
            Some(c) => MessageView::new("event.other_model").arg("chosen_misfit", seconds(c)),
            None => MessageView::new("event.other_model_only"),
        },
        Kept::Global => match desk.regional() {
            Some((kept, misfit)) => MessageView::new("event.global_model")
                .arg("regional", name(kept)?)
                .arg("regional_misfit", seconds(misfit)),
            None if desk.outside && desk.other_misfits.is_empty() => {
                MessageView::new("event.global_model_outside")
            }
            None => MessageView::new("event.global_model_only"),
        },
    };
    Some(
        models
            .onto(note)
            .arg("misfit", seconds(desk.kept_misfit()?))
            .arg("chosen_model", chosen),
    )
}

fn run_magnitude_job(job: MagnitudeJob, tx: &Sender<Msg>) {
    let head = &job.head;
    if stopped_in_delay(tx, head) {
        return;
    }
    let mut stations = job.stations;
    if let Some(origin) = job.event.origin.as_ref() {
        enrich_stations_from_response_db(&mut stations, origin.hypo.time);
    }
    let gf_store = crate::assets::load_gf_store(job.data_dir.as_deref());
    let tt = MagnitudeTravelTimes::new(
        Some(&job.model),
        job.global
            .as_deref()
            .map(|m| m as &dyn qn_velocity::TravelTimeModel),
        job.event.origin.as_ref().is_some_and(located_globally),
    );
    let outcome = compute_magnitudes_full_with(
        &job.event,
        &stations,
        &job.traces,
        Some(&tt),
        &[],
        &MagnitudeConfig::default(),
        gf_store.as_deref(),
        |measured| {
            let setup = job.wphase.as_ref().filter(|_| !head.cancelled())?;
            let greens = SyngineGreens::new(setup, Arc::clone(&head.cancel));
            // The Green's functions at the hypocentre's depth, then the
            // centroid-depth search's.
            let progress = |stage: WStage, done: usize, total: usize| {
                let stage = match stage {
                    WStage::Greens => "greens",
                    WStage::Centroid => "centroid",
                };
                report(tx, head.id, stage, as_u32(done), as_u32(total));
            };
            Some(measure_wphase(
                &job.event,
                &stations,
                &job.traces,
                Some(&tt),
                measured,
                &greens,
                &setup.cfg,
                setup.now,
                &progress,
            ))
        },
    );
    if stopped(tx, head) {
        return;
    }
    finish(tx, head.id, AnalysisResult::Magnitudes(Box::new(outcome)));
}

/// `n` as a progress count.
pub(super) fn as_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// A channel the teleseismic scales may read: a vertical seismometer (the
/// instrument code `H` or `L`; `N` is an accelerometer).
pub(super) fn teleseismic_vertical(nslc: &Nslc) -> bool {
    matches!(nslc.cha.as_bytes(), [_, b'H' | b'L', b'Z'])
}

/// The parts of `span` before and after `window`.
fn outside(span: (Epoch, Epoch), window: (Epoch, Epoch)) -> Vec<(Epoch, Epoch)> {
    [
        (span.0, span.1.min(window.0)),
        (span.0.max(window.1), span.1),
    ]
    .into_iter()
    .filter(|(t0, t1)| t1 > t0)
    .collect()
}

/// `spans` sorted, overlapping and touching ones joined. Reversed and
/// non-finite spans are left out.
fn merge_spans(spans: impl IntoIterator<Item = (Epoch, Epoch)>) -> Vec<(Epoch, Epoch)> {
    let mut sorted: Vec<(Epoch, Epoch)> = spans
        .into_iter()
        .filter(|(t0, t1)| t0.is_finite() && t1.is_finite() && t1 >= t0)
        .collect();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(Epoch, Epoch)> = Vec::with_capacity(sorted.len());
    for (t0, t1) in sorted {
        match out.last_mut() {
            Some(last) if t0 <= last.1 => last.1 = last.1.max(t1),
            _ => out.push((t0, t1)),
        }
    }
    out
}

fn model_choice(name: &str, station_terms: bool) -> Result<ModelChoice, MessageView> {
    let name = if name.trim().is_empty() {
        BundledModel::with_role(Role::Default).id()
    } else {
        name.trim()
    };
    let model = BundledModel::from_name(name)
        .ok_or_else(|| MessageView::new("event.unknown_model").arg("name", name))?;
    Ok(ModelChoice::new(model).with_terms(station_terms))
}

#[cfg(test)]
mod tests {
    use crossbeam_channel::unbounded;
    use qn_velocity::LayeredModel;

    use super::*;
    use crate::service::streams::tests::{random, random_streams};
    use crate::service::{EngineConfig, EngineEvent, ManualClock};

    /// An actor whose analysis worker has stopped, with no sources.
    fn actor() -> (Actor, Receiver<EngineEvent>) {
        let (events, rx) = unbounded();
        let (jobs, _) = unbounded();
        let (analysis_tx, _) = unbounded();
        let analysis = std::thread::spawn(|| {});
        let actor = Actor::new(
            EngineConfig::default(),
            Arc::new(ManualClock::new(100_000.0)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        );
        (actor, rx)
    }

    fn model() -> ResolvedModel {
        let layered = LayeredModel::from_vel_str(
            "TW-H14",
            &qn_velocity::gz::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/traveltime/regional/taiwan/taiwan_h14_1d.vel.gz"
            ))
            .expect("the bundled H14 model"),
        )
        .expect("H14 model");
        ResolvedModel::layered_only(layered)
    }

    fn active(actor: &mut Actor, id: u64) -> Arc<AtomicBool> {
        let cancel = Arc::new(AtomicBool::new(false));
        actor.active = Some(ActiveJob {
            id,
            cancel: Arc::clone(&cancel),
            missing: Vec::new(),
            target: None,
            note: None,
            due: None,
        });
        cancel
    }

    fn stage(actor: &Actor) -> Option<(String, u32, u32)> {
        actor
            .session
            .progress()
            .map(|progress| (progress.stage.clone(), progress.done, progress.total))
    }

    fn message(actor: &Actor) -> Option<String> {
        actor.session.view().message.map(|message| message.key)
    }

    /// The analysis messages a runner sent, as `(kind, id)`.
    fn sent(rx: &Receiver<Msg>) -> Vec<(String, u64)> {
        rx.try_iter()
            .map(|msg| match msg {
                Msg::AnalysisProgress { id, stage, .. } => (format!("progress {stage}"), id),
                Msg::AnalysisRow { id, .. } => ("row".into(), id),
                Msg::AnalysisDone { id, result } => {
                    let kind = match result {
                        AnalysisResult::Cancelled => "cancelled".to_string(),
                        AnalysisResult::Pick(Ok(_)) => "picked".into(),
                        AnalysisResult::Pick(Err(message)) => {
                            format!("pick failed {}", message.key)
                        }
                        AnalysisResult::Locate(Ok(_)) => "located".into(),
                        AnalysisResult::Locate(Err(message)) => {
                            format!("locate failed {}", message.key)
                        }
                        AnalysisResult::Magnitudes(_) => "magnitudes".into(),
                        AnalysisResult::FarPick(picks) => format!("far picks {}", picks.len()),
                        AnalysisResult::DepthPhases(_) => "depth phases".into(),
                    };
                    (kind, id)
                }
                Msg::PickerReady { .. } => ("picker".into(), 0),
                _ => ("other".into(), 0),
            })
            .collect()
    }

    #[test]
    fn only_the_active_job_reports_until_it_is_cancelled() {
        let (mut actor, _rx) = actor();
        let cancel = active(&mut actor, 7);
        actor.session.mark_pending("locating");
        actor.on_analysis_progress(8, "locating".into(), 1, 2);
        assert_eq!(stage(&actor), None, "another job's progress");
        actor.on_analysis_progress(7, "locating".into(), 1, 2);
        assert_eq!(stage(&actor), Some(("locating".into(), 1, 2)));
        actor.on_analysis_done(8, AnalysisResult::Cancelled);
        assert!(actor.active.is_some(), "another job's result");
        actor.on_analysis_row(8, "TW.NACB", RowUpdate::Started);
        assert!(!actor.progress_dirty, "another job's row");
        cancel.store(true, Ordering::SeqCst);
        actor.on_analysis_progress(7, "locating".into(), 2, 2);
        assert_eq!(stage(&actor), Some(("locating".into(), 1, 2)), "cancelled");
        actor.on_analysis_row(7, "TW.NACB", RowUpdate::Started);
        assert!(!actor.progress_dirty, "a cancelled job's row");
        actor.on_analysis_done(7, AnalysisResult::Magnitudes(Box::default()));
        assert!(actor.active.is_none());
        assert_eq!(stage(&actor), None);
        assert_eq!(message(&actor).as_deref(), Some("event.cancelled"));
    }

    #[test]
    fn a_failed_result_of_the_active_job_is_shown() {
        let (mut actor, _rx) = actor();
        active(&mut actor, 3);
        actor.session.mark_pending("locating");
        actor.on_analysis_done(
            3,
            AnalysisResult::Locate(Err(MessageView::new("event.error").arg("text", "no"))),
        );
        assert!(actor.active.is_none());
        assert!(!actor.session.is_busy());
        assert_eq!(message(&actor).as_deref(), Some("event.error"));
    }

    #[test]
    fn jobs_cancelled_before_they_start_only_report_cancelled() {
        let cancel = Arc::new(AtomicBool::new(true));
        let (tx, rx) = unbounded();
        run_pick_job(
            PickJob {
                head: JobHeader {
                    id: 1,
                    cancel: Arc::clone(&cancel),
                    delay: Duration::ZERO,
                },
                picker: None,
                traces: Vec::new(),
                window: (0.0, 60.0),
                channels: Vec::new(),
                stations: Vec::new(),
                model: model(),
                workspace: Workspace::default(),
                data_dir: None,
                step_delay: Duration::ZERO,
            },
            &tx,
        );
        run_locate_job(
            LocateJob {
                head: JobHeader {
                    id: 2,
                    cancel: Arc::clone(&cancel),
                    delay: Duration::ZERO,
                },
                event: Event::default(),
                stations: Vec::new(),
                traces: Vec::new(),
                model: model(),
                others: Vec::new(),
                global: None,
                mag_model: None,
                data_dir: None,
                start: None,
                fallback_1d: false,
                held: None,
            },
            &tx,
        );
        run_magnitude_job(
            MagnitudeJob {
                head: JobHeader {
                    id: 3,
                    cancel,
                    delay: Duration::from_secs(60),
                },
                event: Event::default(),
                stations: Vec::new(),
                traces: Vec::new(),
                model: model(),
                global: None,
                data_dir: None,
                wphase: None,
            },
            &tx,
        );
        assert_eq!(
            sent(&rx),
            [
                ("cancelled".to_string(), 1),
                ("cancelled".to_string(), 2),
                ("cancelled".to_string(), 3),
            ]
        );
    }

    #[test]
    fn a_pick_job_without_data_loads_its_picker_then_fails() {
        let (tx, rx) = unbounded();
        let nslc = Nslc::new("TW", "NACB", "", "BHZ");
        run_pick_job(
            PickJob {
                head: JobHeader {
                    id: 4,
                    cancel: Arc::new(AtomicBool::new(false)),
                    delay: Duration::ZERO,
                },
                picker: None,
                traces: Vec::new(),
                window: (0.0, 60.0),
                channels: vec![nslc],
                stations: Vec::new(),
                model: model(),
                workspace: Workspace::default(),
                data_dir: None,
                step_delay: Duration::ZERO,
            },
            &tx,
        );
        assert_eq!(
            sent(&rx),
            [
                ("progress model".to_string(), 4),
                ("picker".to_string(), 0),
                ("pick failed event.no_data".to_string(), 4),
            ]
        );
    }

    #[test]
    fn a_locate_job_without_picks_fails() {
        let (tx, rx) = unbounded();
        run_locate_job(
            LocateJob {
                head: JobHeader {
                    id: 5,
                    cancel: Arc::new(AtomicBool::new(false)),
                    delay: Duration::ZERO,
                },
                event: Event::default(),
                stations: Vec::new(),
                traces: Vec::new(),
                model: model(),
                others: Vec::new(),
                global: None,
                mag_model: None,
                data_dir: None,
                start: None,
                fallback_1d: false,
                held: None,
            },
            &tx,
        );
        assert_eq!(sent(&rx), [("locate failed event.error".to_string(), 5)]);
    }

    fn origin_in(model: &str) -> Origin {
        Origin {
            velocity_model: model.into(),
            ..Default::default()
        }
    }

    /// The P time `model` gives 400 km from a 20 km deep source off
    /// Hokkaido.
    fn p_far(model: &dyn TravelTimeModel) -> f64 {
        let src = TtSource {
            lat: 44.0,
            lon: 147.6,
            depth_km: 20.0,
        };
        let (lat, lon) = geo::destination(44.0, 147.6, 240.0, 400.0);
        let rcv = TtReceiver {
            id: "JP.R".into(),
            lat,
            lon,
            elev_km: 0.0,
        };
        model.travel_time(Phase::P, &src, &rcv).expect("P").time
    }

    /// A magnitude job after a locate on another region's model takes its
    /// regional windows from that model's 1-D model, as one on the chosen
    /// regional model does from its own; a global origin, a custom model or
    /// no origin keeps the default 1-D (AK135 beyond 1000 km either way).
    #[test]
    fn magnitudes_follow_the_regional_model_the_origin_names() {
        let (actor, _rx) = actor();
        let default = ModelChoice::new(BundledModel::with_role(Role::Default));
        let jma = BundledModel::get("jma2001").expect("JMA2001");
        let one_d = actor
            .magnitude_1d(Some(&origin_in("JMA2001")))
            .expect("JMA2001's 1-D model");
        assert_eq!(one_d.choice, ModelChoice::new(jma));
        assert!(one_d.terms.is_none() && one_d.tables.is_none());
        let layers = actor
            .registry
            .layered(&ModelChoice::new(jma).model)
            .expect("JMA2001 layers");
        assert_eq!(p_far(&one_d), p_far(layers.as_ref()));
        let taiwan = actor
            .magnitude_1d(Some(&origin_in("Taiwan 1-D + station terms")))
            .expect("Taiwan 1-D");
        assert_eq!(
            taiwan.choice,
            ModelChoice::new(BundledModel::get("taiwan_1d").expect("taiwan_1d"))
        );
        assert!(taiwan.terms.is_none());
        for origin in [
            Some(origin_in("AK135")),
            Some(origin_in("my custom model")),
            None,
        ] {
            let got = actor.magnitude_1d(origin.as_ref()).expect("default 1-D");
            assert_eq!(got.choice, default, "{origin:?}");
        }
        let default_1d = actor.resolve_1d().expect("default 1-D");
        assert_ne!(p_far(&one_d), p_far(&default_1d));
        // The magnitudes' travel times: JMA2001's layers within 1000 km.
        let global = actor
            .registry
            .resolve_global(&default, BundledModel::with_role(Role::DeskGlobal))
            .expect("AK135");
        let tt = MagnitudeTravelTimes::new(Some(&one_d), Some(&global), false);
        assert_eq!(p_far(&tt), p_far(layers.as_ref()));
    }

    /// The magnitudes measured right after a locate: the kept model's 1-D
    /// model when the origin names a regional model (JMA2001's layers, not
    /// its table), else the default.
    #[test]
    fn a_located_events_magnitudes_use_the_kept_models_1d_model() {
        let (actor, _rx) = actor();
        let jma = BundledModel::get("jma2001").expect("JMA2001");
        let kept = actor
            .registry
            .resolve(&ModelChoice::new(jma))
            .expect("JMA2001's table");
        let default = actor.resolve_1d().expect("default 1-D");
        let regional = magnitude_regional(&origin_in("JMA2001"), &kept, Some(&default))
            .expect("a regional model");
        assert_eq!(p_far(regional), p_far(kept.layered.as_ref()));
        assert_ne!(p_far(regional), p_far(&default));
        for name in ["AK135", "my custom model"] {
            let regional =
                magnitude_regional(&origin_in(name), &kept, Some(&default)).expect("the default");
            assert_eq!(p_far(regional), p_far(&default), "{name}");
        }
        assert!(magnitude_regional(&origin_in("AK135"), &kept, None).is_none());
    }

    /// The note says which model was used instead of the chosen one and
    /// why: another region's model fit better, the chosen model does not
    /// cover the stations, or found no solution; the global table fit
    /// better than the best regional solution, no regional model covers the
    /// stations, or none found a solution. Nothing when the chosen one is
    /// kept.
    #[test]
    fn the_desk_note_names_the_model_used_and_why() {
        let desk =
            |model: &str, kept: Kept, chosen: Option<f64>, others: Vec<Option<f64>>| DeskLocation {
                origin: Origin {
                    velocity_model: model.into(),
                    ..Origin::default()
                },
                kept,
                outside: false,
                chosen_misfit: chosen,
                other_misfits: others,
                global_misfit: Some(0.8412),
                far_picks: 0,
            };
        let names = |d: &DeskLocation| ModelNames {
            model: d.origin.velocity_model.clone(),
            far_model: None,
        };
        let chosen = "Taiwan H14 1-D + station terms";
        let others = ["JMA2020A", "JMA2001"];
        // Another region's model fit better than the chosen one.
        let better = desk(
            "JMA2001",
            Kept::Other(1),
            Some(3.2051),
            vec![Some(0.9), Some(0.4321)],
        );
        let note = desk_note(&better, chosen, &others, &names(&better)).unwrap();
        assert_eq!(note.key, "event.other_model");
        assert_eq!(note.args["model"], "JMA2001");
        assert_eq!(note.args["misfit"], "0.43");
        assert_eq!(note.args["chosen_model"], chosen);
        assert_eq!(note.args["chosen_misfit"], "3.21");
        // The chosen model does not cover the stations.
        let outside = DeskLocation {
            outside: true,
            ..desk("JMA2001", Kept::Other(1), None, vec![None, Some(0.4321)])
        };
        let note = desk_note(&outside, chosen, &others, &names(&outside)).unwrap();
        assert_eq!(note.key, "event.other_model_outside");
        assert_eq!(note.args["misfit"], "0.43");
        assert_eq!(note.args["chosen_model"], chosen);
        assert!(!note.args.contains_key("chosen_misfit"));
        // The chosen model found no solution.
        let failed = desk("JMA2020A", Kept::Other(0), None, vec![Some(0.5), None]);
        let note = desk_note(&failed, chosen, &others, &names(&failed)).unwrap();
        assert_eq!(note.key, "event.other_model_only");
        assert_eq!(note.args["model"], "JMA2020A");
        assert_eq!(note.args["misfit"], "0.50");
        // The global table fit better than the best regional solution: the
        // chosen model's, or the other region's that replaced it.
        let global = desk("AK135", Kept::Global, Some(3.2051), vec![]);
        let note = desk_note(&global, chosen, &others, &names(&global)).unwrap();
        assert_eq!(note.key, "event.global_model");
        assert_eq!(note.args["model"], "AK135");
        assert_eq!(note.args["misfit"], "0.84");
        assert_eq!(note.args["regional"], chosen);
        assert_eq!(note.args["regional_misfit"], "3.21");
        let global = DeskLocation {
            outside: true,
            ..desk("AK135", Kept::Global, None, vec![Some(1.5), Some(1.2)])
        };
        let note = desk_note(&global, chosen, &others, &names(&global)).unwrap();
        assert_eq!(note.key, "event.global_model");
        assert_eq!(note.args["regional"], "JMA2001");
        assert_eq!(note.args["regional_misfit"], "1.20");
        // No regional model covers the stations.
        let alone = DeskLocation {
            outside: true,
            ..desk("AK135", Kept::Global, None, vec![])
        };
        let note = desk_note(&alone, chosen, &[], &names(&alone)).unwrap();
        assert_eq!(note.key, "event.global_model_outside");
        assert_eq!(note.args["model"], "AK135");
        assert_eq!(note.args["misfit"], "0.84");
        assert_eq!(note.args["chosen_model"], chosen);
        assert!(!note.args.contains_key("regional"));
        // No regional model found a solution.
        let none = desk("AK135", Kept::Global, None, vec![None]);
        let note = desk_note(&none, chosen, &others[..1], &names(&none)).unwrap();
        assert_eq!(note.key, "event.global_model_only");
        assert_eq!(note.args["misfit"], "0.84");
        let none = DeskLocation {
            outside: true,
            ..desk("AK135", Kept::Global, None, vec![None])
        };
        assert_eq!(
            desk_note(&none, chosen, &others[..1], &names(&none))
                .unwrap()
                .key,
            "event.global_model_only"
        );
        // The chosen model's solution: nothing to say.
        let kept = desk("Taiwan H14 1-D", Kept::Chosen, Some(0.2), vec![Some(0.5)]);
        assert_eq!(desk_note(&kept, chosen, &others, &names(&kept)), None);
        assert_eq!(
            desk_note(
                &DeskLocation::chosen_only(Origin::default()),
                chosen,
                &[],
                &ModelNames::default()
            ),
            None
        );
        // With teleseismic arrivals the chosen model's solution says so,
        // naming the global table that timed them; a regional note names
        // it too, the global solution's does not need to.
        let far = DeskLocation {
            far_picks: 8,
            ..desk("JMA2001", Kept::Chosen, Some(0.2), vec![])
        };
        let mixed = ModelNames {
            model: "JMA2001".into(),
            far_model: Some("AK135".into()),
        };
        let note = desk_note(&far, chosen, &[], &mixed).unwrap();
        assert_eq!(note.key, "event.located_far");
        assert_eq!(note.args["far"], "8");
        assert_eq!(note.args["model"], "JMA2001");
        assert_eq!(note.args["far_model"], "AK135");
        assert_eq!(note.args["misfit"], "0.20");
        let far_other = DeskLocation {
            far_picks: 8,
            ..better.clone()
        };
        let note = desk_note(&far_other, chosen, &others, &mixed).unwrap();
        assert_eq!(note.key, "event.other_model");
        assert_eq!(note.args["far_model"], "AK135");
        let far_global = DeskLocation {
            far_picks: 8,
            ..desk("AK135", Kept::Global, None, vec![None])
        };
        let note = desk_note(&far_global, chosen, &others[..1], &names(&far_global)).unwrap();
        assert_eq!(note.key, "event.global_model_only");
        assert!(!note.args.contains_key("far_model"));
    }

    #[test]
    fn a_magnitude_job_without_waveforms_has_no_magnitudes() {
        let (tx, rx) = unbounded();
        run_magnitude_job(
            MagnitudeJob {
                head: JobHeader {
                    id: 6,
                    cancel: Arc::new(AtomicBool::new(false)),
                    delay: Duration::ZERO,
                },
                event: Event::default(),
                stations: Vec::new(),
                traces: Vec::new(),
                model: model(),
                global: None,
                data_dir: None,
                wphase: None,
            },
            &tx,
        );
        assert_eq!(sent(&rx), [("magnitudes".to_string(), 6)]);
    }

    #[test]
    fn a_job_the_worker_cannot_take_fails() {
        let (mut actor, rx) = actor();
        actor
            .store
            .insert_live(samples(&near(), 0.0, 60.0), 100_000.0);
        actor.session.set_scope(Some(crate::event::Scope {
            t0: 0.0,
            t1: 60.0,
            channels: vec![near()],
        }));
        actor.start_magnitudes(Vec::new(), &Spans::new());
        assert!(actor.active.is_none());
        assert!(!actor.session.is_busy());
        let view = actor.session.view();
        assert_eq!(
            view.message,
            Some(MessageView::new("event.error").arg("text", "analysis worker has stopped"))
        );
        assert_eq!(actor.job_seq, 1);
        let changed = rx
            .try_iter()
            .filter(|event| matches!(event, EngineEvent::EventChanged(_)))
            .count();
        assert!(changed >= 1);
    }

    #[test]
    fn blocked_jobs_say_why_and_do_not_start() {
        let (mut actor, rx) = actor();
        let locate = actor.session.locate_block();
        let magnitudes = actor.session.magnitude_block();
        assert!(locate.is_some() && magnitudes.is_some());
        actor.start_locate("nope".into(), false);
        actor.compute_magnitudes();
        assert_eq!(actor.job_seq, 0);
        let messages: Vec<Option<MessageView>> = rx
            .try_iter()
            .filter_map(|event| match event {
                EngineEvent::EventChanged(view) => Some(view.message),
                _ => None,
            })
            .collect();
        assert_eq!(messages, [locate, magnitudes]);
    }

    #[test]
    fn spans_merge_once_and_only_vertical_seismometers_read_teleseisms() {
        assert_eq!(
            merge_spans([
                (10.0, 20.0),
                (0.0, 5.0),
                (5.0, 8.0),
                (15.0, 30.0),
                (40.0, 41.0)
            ]),
            [(0.0, 8.0), (10.0, 30.0), (40.0, 41.0)]
        );
        assert_eq!(merge_spans([(3.0, 1.0), (f64::NAN, 2.0)]), []);
        assert_eq!(outside((0.0, 10.0), (2.0, 5.0)), [(0.0, 2.0), (5.0, 10.0)]);
        assert_eq!(outside((3.0, 10.0), (2.0, 5.0)), [(5.0, 10.0)]);
        assert_eq!(outside((-4.0, 4.0), (2.0, 5.0)), [(-4.0, 2.0)]);
        assert_eq!(outside((3.0, 4.0), (2.0, 5.0)), []);
        assert_eq!(outside((6.0, 9.0), (2.0, 5.0)), [(6.0, 9.0)]);
        for (cha, ok) in [
            ("BHZ", true),
            ("LHZ", true),
            ("HHZ", true),
            ("BLZ", true),
            ("BHN", false),
            ("HNZ", false),
            ("EHE", false),
            ("Z", false),
        ] {
            assert_eq!(
                teleseismic_vertical(&Nslc::new("TW", "A", "", cha)),
                ok,
                "{cha}"
            );
        }
    }

    // The desk's magnitude job for a distant event: a M7 east of Hokkaido,
    // TW.NACB about 29° away (P picked 370 s after the origin), JP.NEAR
    // under 1°. The store is driven like the archive workers would: each
    // round takes what it asks for and answers it.

    /// The origin time.
    const O: Epoch = 1_797_598_485.0;
    /// 10 Hz samples.
    const RATE: f64 = 10.0;

    fn nacb() -> Nslc {
        Nslc::new("TW", "NACB", "", "BHZ")
    }

    fn nacb_n() -> Nslc {
        Nslc::new("TW", "NACB", "", "BHN")
    }

    fn near() -> Nslc {
        Nslc::new("JP", "NEAR", "", "BHZ")
    }

    fn hypo() -> Hypocenter {
        Hypocenter {
            time: O,
            lat: 44.03,
            lon: 147.61,
            depth_km: 10.0,
        }
    }

    fn stations() -> Vec<Station> {
        vec![
            Station::new("TW", "NACB", 24.1738, 121.5947, 130.0),
            Station::new("JP", "NEAR", 43.5, 146.8, 0.0),
        ]
    }

    /// NACB's span: what [`fetch_span`] asks of its P pick (no W phase
    /// outside a review desk).
    fn nacb_span() -> (Epoch, Epoch) {
        let h = hypo();
        let s = &stations()[0];
        let deg = geo::distance_deg(h.lat, h.lon, s.lat, s.lon);
        assert!((25.0..35.0).contains(&deg), "{deg}");
        let km = geo::distance_km(h.lat, h.lon, s.lat, s.lon);
        fetch_span(
            &h,
            deg,
            km,
            Some(O + 370.0),
            &MagnitudeConfig::default(),
            None,
        )
        .unwrap()
    }

    /// The first P of each station is the earliest of a search, the one
    /// listed first of several at the same time; the records
    /// a location reads are those of the span and stations a search of every
    /// pick gives, with the scope's first.
    #[test]
    fn random_picks_name_the_stations_and_span_as_by_a_search() {
        let searched = |actor: &Actor, event: &Event| -> Vec<Trace> {
            let origin = event.origin.as_ref().map(|o| o.hypo.time);
            let origin = origin.filter(|t| t.is_finite());
            let mut first = origin.unwrap_or(f64::INFINITY);
            let mut last = origin.unwrap_or(f64::NEG_INFINITY);
            let mut stations: Vec<StationId> = Vec::new();
            for pick in &event.picks {
                if pick.time.is_finite() {
                    first = first.min(pick.time);
                    last = last.max(pick.time);
                }
                let id = pick.nslc.station_id();
                if !stations.contains(&id) {
                    stations.push(id);
                }
            }
            if !first.is_finite() || !last.is_finite() {
                return Vec::new();
            }
            let window = (first - 120.0, last + 180.0);
            actor
                .subscribed
                .iter()
                .filter(|nslc| actor.offline_mode || stations.contains(&nslc.station_id()))
                .flat_map(|nslc| actor.read_spans(nslc, window, &Spans::new()))
                .collect()
        };
        let mut rand = random(7);
        for round in 0..200 {
            let (mut actor, _events) = actor();
            let mut streams = random_streams(&mut rand, 12);
            crate::service::streams::sort_unique(&mut streams);
            for nslc in &streams {
                let start = O - 600.0 + rand(900) as f64;
                actor
                    .store
                    .insert_live(samples(nslc, start, start + 300.0), O);
            }
            actor.subscribed = streams;
            actor.offline_mode = rand(2) == 0;
            let mut event = Event::default();
            for nslc in random_streams(&mut rand, round % 9) {
                let phase = if rand(3) == 0 { Phase::S } else { Phase::P };
                let time = O + rand(5) as f64;
                actor.session.place(nslc.clone(), phase, time);
                let time = if rand(5) == 0 { f64::NAN } else { time };
                event.picks.push(Pick::manual(nslc, phase, time));
            }
            if rand(2) == 0 {
                let time = [O - 300.0, O + 300.0, f64::NAN][rand(3)];
                event.origin = Some(Origin {
                    hypo: Hypocenter { time, ..hypo() },
                    ..Origin::default()
                });
            }
            assert_eq!(
                actor.locate_traces(&event, &Spans::new()),
                searched(&actor, &event)
            );

            let mut first: BTreeMap<StationId, (Nslc, Epoch)> = BTreeMap::new();
            for pick in &actor.session.event().picks {
                if pick.phase == Phase::P {
                    let found = (pick.nslc.clone(), pick.time);
                    let earliest = first
                        .entry(pick.nslc.station_id())
                        .or_insert_with(|| found.clone());
                    if found.1 < earliest.1 {
                        *earliest = found;
                    }
                }
            }
            let found: BTreeMap<StationId, (Nslc, Epoch)> = actor
                .earliest_p()
                .into_iter()
                .map(|(id, pick)| (id, (pick.nslc.clone(), pick.time)))
                .collect();
            assert_eq!(found, first);
        }
    }

    /// The scope window: origin − 30 s to + 150 s.
    const WINDOW: (Epoch, Epoch) = (O - 30.0, O + 150.0);

    /// A source with an FDSN archive (never contacted: the test answers
    /// the store itself).
    fn archive_source() -> crate::service::ActiveSource {
        let config = crate::sources::DataSourceConfig {
            id: "archive".into(),
            name: "archive".into(),
            protocol: crate::sources::SourceProtocol::Fdsn,
            enabled: true,
            auto_connect: true,
            endpoint: "http://127.0.0.1:9/archive".into(),
            fdsn: String::new(),
            discover_taiwan: false,
            filter: String::new(),
            poll_secs: 10,
            use_seedlink: false,
            use_fdsn: true,
            streams: Vec::new(),
        };
        crate::service::ActiveSource {
            fdsn_client: config.effective_fdsn().map(qn_net::FdsnClient::new),
            config,
            phase: crate::service::LinkPhase::Connected,
            detail: String::new(),
            subscribed: Vec::new(),
            discover_pending: false,
            ws_client: None,
            stations: Vec::new(),
            stations_pending: false,
            last_poll: None,
            poll_in_flight: false,
        }
    }

    /// A desk at `now` with the located event and a scope over `channels`
    /// (window [`WINDOW`]), fetching from an archive; the analysis jobs it
    /// starts arrive on the receiver.
    fn desk(
        now: Epoch,
        channels: &[Nslc],
    ) -> (Actor, Receiver<AnalysisJob>, Receiver<EngineEvent>) {
        let (events, events_rx) = unbounded();
        let (jobs, _) = unbounded();
        let (analysis_tx, analysis_rx) = unbounded();
        let analysis = std::thread::spawn(|| {});
        let mut actor = Actor::new(
            EngineConfig::default(),
            Arc::new(ManualClock::new(now)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        );
        actor.stations = stations();
        actor.subscribed = vec![nacb(), nacb_n(), near()];
        actor.sources.push(archive_source());
        assert!(actor.fetches_archive());
        assert_eq!(
            actor.session.place(nacb(), Phase::P, O + 370.0),
            crate::event::EditResult::Applied
        );
        actor.session.set_origin(
            Origin {
                hypo: hypo(),
                velocity_model: "AK135".into(),
                ..Origin::default()
            },
            Vec::new(),
            false,
        );
        actor.session.set_scope(Some(crate::event::Scope {
            t0: WINDOW.0,
            t1: WINDOW.1,
            channels: channels.to_vec(),
        }));
        actor.sync_scope();
        (actor, analysis_rx, events_rx)
    }

    /// One scheduler round, the fetch half of `on_tick`: what the store asks
    /// the archive for now.
    fn round(actor: &mut Actor) -> Vec<crate::store::FetchRequest> {
        let now = actor.effective_now();
        actor.refresh_viewports(now);
        let limits = actor.cfg.limits.clone();
        actor.store.next_requests(now, &limits)
    }

    /// `RATE` samples over `[t0, t1)` of `nslc`.
    fn samples(nslc: &Nslc, t0: Epoch, t1: Epoch) -> Trace {
        let n = ((t1 - t0) * RATE).round() as usize;
        Trace::new(nslc.clone(), t0, RATE, vec![1.0; n])
    }

    /// Answers every request with samples over all of it until the job
    /// starts. Returns what was asked.
    fn serve(actor: &mut Actor) -> Vec<crate::store::FetchRequest> {
        let mut asked = Vec::new();
        for _ in 0..200 {
            if actor.active.is_some() {
                return asked;
            }
            let requests = round(actor);
            assert!(!requests.is_empty(), "waiting with nothing asked");
            for req in requests {
                let traces = req
                    .nslcs
                    .iter()
                    .map(|nslc| samples(nslc, req.t0, req.t1))
                    .collect();
                actor.on_fetch(req.id, Ok(traces));
                asked.push(req);
            }
        }
        panic!("the job never started");
    }

    /// The magnitude job the desk started.
    fn magnitude_job(rx: &Receiver<AnalysisJob>) -> MagnitudeJob {
        match rx.try_recv() {
            Ok(AnalysisJob::Magnitudes(job)) => job,
            Ok(_) => panic!("another job"),
            Err(err) => panic!("no job: {err}"),
        }
    }

    /// The span `[first start, last end)` of `nslc`'s traces, and whether
    /// they overlap (a sample read twice).
    fn read_of(traces: &[Trace], nslc: &Nslc) -> Option<(Epoch, Epoch, bool)> {
        let mut parts: Vec<&Trace> = traces.iter().filter(|t| &t.nslc == nslc).collect();
        parts.sort_by(|a, b| a.start.total_cmp(&b.start));
        let overlap = parts
            .windows(2)
            .any(|w| w[1].start < w[0].end_exclusive() - 1e-6);
        Some((
            parts.first()?.start,
            parts
                .iter()
                .map(|t| t.end_exclusive())
                .fold(f64::MIN, f64::max),
            overlap,
        ))
    }

    /// A read over `[.., end]` ends after the last sample at or before
    /// `end`: within one sample interval after it.
    fn ends_at(t1: Epoch, end: Epoch) -> bool {
        t1 >= end - 1e-6 && t1 <= end + 1.0 / RATE + 1e-6
    }

    fn magnitude_windows_of(actor: &Actor) -> Vec<(Nslc, Epoch, Epoch)> {
        actor
            .viewport_windows
            .iter()
            .filter(|w| w.viewer == MAGNITUDE_VIEWER)
            .map(|w| (w.nslc.clone(), w.t0, w.t1))
            .collect()
    }

    /// The distant vertical's teleseismic span is loaded with the scope and
    /// waited for, then read; the near station and the horizontal channel
    /// load and read their scope window only. Once the job starts the span
    /// is no longer loaded.
    #[test]
    fn a_distant_station_waits_for_and_reads_its_teleseismic_span() {
        let (mut actor, jobs, _events) = desk(O + 3.0 * 3600.0, &[nacb(), nacb_n(), near()]);
        let span = nacb_span();
        // Ms needs the surface waves 20-odd minutes after the origin, and
        // a noise window as long before P: beyond the scope's viewport.
        let margin = WINDOW.1 - WINDOW.0;
        assert!(
            span.0 < WINDOW.0 - margin && span.1 > O + 1_200.0,
            "{span:?}"
        );
        actor.compute_magnitudes();
        assert!(actor.session.magnitudes_waiting && actor.active.is_none());
        assert_eq!(stage(&actor), Some(("loading".into(), 0, 3)));
        assert_eq!(magnitude_windows_of(&actor), [(nacb(), span.0, span.1)]);

        let asked = serve(&mut actor);
        let reach = |nslc: &Nslc| {
            asked
                .iter()
                .filter(|r| r.nslcs.contains(nslc))
                .fold((f64::MAX, f64::MIN), |(a, b), r| (a.min(r.t0), b.max(r.t1)))
        };
        // The scope viewport loads one window's length either side.
        let (nacb_start, nacb_end) = reach(&nacb());
        assert!(
            (nacb_start - span.0).abs() < 1e-6,
            "{nacb_start} vs {span:?}"
        );
        assert!((nacb_end - span.1).abs() < 1e-6, "{nacb_end} vs {span:?}");
        for other in [nacb_n(), near()] {
            let (t0, t1) = reach(&other);
            assert!(
                t0 >= WINDOW.0 - margin - 1e-6 && t1 <= WINDOW.1 + margin + 1e-6,
                "{other}: {t0}..{t1}"
            );
        }

        let job = magnitude_job(&jobs);
        let (t0, t1, overlap) = read_of(&job.traces, &nacb()).unwrap();
        assert!(!overlap, "every sample read once");
        assert!(
            (t0 - span.0).abs() < 1e-6 && ends_at(t1, span.1),
            "{t0}..{t1}"
        );
        let held_in = |a: Epoch, b: Epoch| {
            job.traces
                .iter()
                .filter(|t| t.nslc == nacb())
                .any(|t| t.start <= a + 1e-6 && t.end_exclusive() >= b - 1e-6)
        };
        assert!(held_in(span.0, span.1) && held_in(WINDOW.0, WINDOW.1));
        for other in [nacb_n(), near()] {
            let (t0, t1, _) = read_of(&job.traces, &other).unwrap();
            assert!(
                t0 >= WINDOW.0 - 1e-6 && t1 <= WINDOW.1 + 1.0 / RATE + 1e-6,
                "{other}: {t0}..{t1}"
            );
        }
        let active = actor.active.as_ref().unwrap();
        assert!(active.missing.is_empty());
        assert!(!actor.session.magnitudes_waiting);
        assert_eq!(stage(&actor), Some(("magnitudes".into(), 0, 0)));
        assert!(magnitude_windows_of(&actor).is_empty(), "no longer loaded");
        assert!(actor.magnitude_spans.is_empty());
    }

    /// A scope of stations under 2° asks for nothing beyond its window.
    #[test]
    fn a_near_station_asks_for_nothing_more() {
        let (mut actor, jobs, _events) = desk(O + 3.0 * 3600.0, &[near()]);
        actor.compute_magnitudes();
        assert!(actor.magnitude_spans.is_empty());
        assert!(magnitude_windows_of(&actor).is_empty());
        let asked = serve(&mut actor);
        let margin = WINDOW.1 - WINDOW.0;
        assert!(asked.iter().all(|r| {
            r.nslcs == [near()]
                && r.t0 >= WINDOW.0 - margin - 1e-6
                && r.t1 <= WINDOW.1 + margin + 1e-6
        }));
        let job = magnitude_job(&jobs);
        let (t0, t1, _) = read_of(&job.traces, &near()).unwrap();
        assert!(t0 >= WINDOW.0 - 1e-6 && t1 <= WINDOW.1 + 1.0 / RATE + 1e-6);
    }

    /// Ten minutes after the origin the surface waves have not reached
    /// NACB: its live stream holds everything up to now, so the job waits
    /// only for the near station's window, asks the archive for nothing
    /// after now and reads NACB up to now.
    #[test]
    fn a_live_span_that_ends_in_the_future_does_not_hold_the_job() {
        let now = O + 600.0;
        let (mut actor, jobs, _events) = desk(now, &[nacb(), near()]);
        let span = nacb_span();
        assert!(span.0 < now && span.1 > now, "{span:?}");
        actor.store.set_live([nacb()]);
        actor
            .store
            .insert_live(samples(&nacb(), O - 900.0, now), now);
        actor.compute_magnitudes();
        assert!(actor.active.is_none(), "the near station's window loads");
        assert_eq!(magnitude_windows_of(&actor), [(nacb(), span.0, span.1)]);
        assert!(!actor.owed(&nacb(), now), "NACB owes nothing");
        let asked = serve(&mut actor);
        assert!(
            asked
                .iter()
                .all(|r| r.t1 <= now + 1e-6 && r.nslcs == [near()])
        );
        let job = magnitude_job(&jobs);
        let (_, t1, _) = read_of(&job.traces, &nacb()).unwrap();
        assert!((t1 - now).abs() < 1e-6, "read to now: {t1}");
        assert!(actor.active.as_ref().unwrap().missing.is_empty());
        assert!(magnitude_windows_of(&actor).is_empty());
    }

    /// Nothing held: cancelling the wait stops loading the span at once.
    #[test]
    fn cancelling_the_wait_stops_loading_the_span() {
        let now = O + 3.0 * 3600.0;
        let (mut actor, _jobs, _events) = desk(now, &[nacb()]);
        let span = nacb_span();
        actor.compute_magnitudes();
        assert_eq!(magnitude_windows_of(&actor), [(nacb(), span.0, span.1)]);
        // Past the scope viewport's margin only the span asks for it.
        let beyond = WINDOW.1 + 2.0 * (WINDOW.1 - WINDOW.0);
        assert!(actor.store.archive_pending(&nacb(), beyond, span.1, now));
        actor.cancel_requested();
        assert!(magnitude_windows_of(&actor).is_empty());
        assert!(actor.magnitude_spans.is_empty());
        assert!(!actor.store.archive_pending(&nacb(), beyond, span.1, now));
        assert!(round(&mut actor).iter().all(|r| r.t1 <= beyond));
        assert_eq!(message(&actor).as_deref(), Some("event.cancelled"));
        assert!(!actor.session.is_busy());
        // A dropped wait (a new event) stops it too.
        actor.compute_magnitudes();
        assert!(!magnitude_windows_of(&actor).is_empty());
        actor.abandon_job();
        assert!(magnitude_windows_of(&actor).is_empty());
    }

    /// Every read of NACB's span fails: the job still runs on the scope
    /// window and the result names NACB.
    #[test]
    fn a_failed_span_read_still_runs_and_names_the_channel() {
        let now = O + 3.0 * 3600.0;
        let (mut actor, jobs, _events) = desk(now, &[nacb(), near()]);
        for nslc in [nacb(), near()] {
            actor
                .store
                .insert_live(samples(&nslc, WINDOW.0, WINDOW.1), now);
        }
        actor.compute_magnitudes();
        assert!(actor.active.is_none(), "the span loads");
        for _ in 0..50 {
            if actor.active.is_some() {
                break;
            }
            for req in round(&mut actor) {
                actor.on_fetch(req.id, Err("archive down".into()));
            }
        }
        let active = actor.active.as_ref().expect("the job runs");
        assert_eq!(active.missing, [nacb()]);
        let id = active.id;
        let job = magnitude_job(&jobs);
        let (_, t1, _) = read_of(&job.traces, &nacb()).unwrap();
        assert!(t1 <= WINDOW.1 + 1e-6, "the window alone: {t1}");
        actor.on_analysis_done(id, AnalysisResult::Magnitudes(Box::default()));
        let view = actor.session.view();
        let note = view.message.unwrap();
        assert_eq!(note.key, "event.no_data");
        assert_eq!(note.args["channels"], nacb().to_string());
    }

    /// Imported files: nothing is fetched or waited for; the job reads the
    /// span from what the files hold.
    #[test]
    fn offline_sessions_fetch_nothing_and_read_what_is_held() {
        let now = O + 3.0 * 3600.0;
        let (mut actor, jobs, _events) = desk(now, &[nacb()]);
        actor.sources.clear();
        actor.offline_mode = true;
        actor.store.set_offline(true);
        assert!(!actor.fetches_archive());
        actor
            .store
            .insert_live(samples(&nacb(), O - 600.0, O + 3_600.0), now);
        let span = nacb_span();
        actor.compute_magnitudes();
        assert!(actor.active.is_some(), "no wait");
        assert!(magnitude_windows_of(&actor).is_empty());
        let job = magnitude_job(&jobs);
        let (_, t1, overlap) = read_of(&job.traces, &nacb()).unwrap();
        assert!(!overlap);
        assert!(ends_at(t1, span.1), "{t1} vs {span:?}");
        assert!(actor.active.as_ref().unwrap().missing.is_empty());
    }

    /// A desk location of the event arrives (job 41), with `note`.
    fn located(actor: &mut Actor, note: Option<MessageView>) {
        active(actor, 41);
        actor.session.mark_pending("locating");
        actor.on_analysis_done(
            41,
            AnalysisResult::Locate(Ok(Box::new(Located {
                origin: Origin {
                    hypo: hypo(),
                    velocity_model: "AK135".into(),
                    ..Origin::default()
                },
                arrivals: Vec::new(),
                fallback_1d: false,
                global: note,
                models: ModelNames {
                    model: "AK135".into(),
                    far_model: None,
                },
                magnitudes: MagnitudeOutcome::default(),
            }))),
        );
    }

    /// NACB's span is not loaded when the location arrives: the magnitudes
    /// start over as if asked for, wait for the span, then run on it.
    #[test]
    fn a_location_with_a_teleseismic_span_to_load_computes_the_magnitudes() {
        let (mut actor, jobs, _events) = desk(O + 3.0 * 3600.0, &[nacb(), nacb_n(), near()]);
        let span = nacb_span();
        located(&mut actor, None);
        assert!(actor.session.magnitudes_waiting && actor.active.is_none());
        assert_eq!(stage(&actor), Some(("loading".into(), 0, 3)));
        // It waits without a word and locks nothing.
        assert_eq!(message(&actor), None);
        let view = actor.session.view();
        assert_eq!(view.pending, None);
        assert_eq!(view.measuring.map(|m| m.stage).as_deref(), Some("loading"));
        assert!(!actor.session.is_busy());
        assert_eq!(magnitude_windows_of(&actor), [(nacb(), span.0, span.1)]);
        serve(&mut actor);
        let job = magnitude_job(&jobs);
        let (_, t1, _) = read_of(&job.traces, &nacb()).unwrap();
        assert!(ends_at(t1, span.1), "{t1} vs {span:?}");
        assert!(jobs.try_recv().is_err(), "one job");
    }

    /// Every teleseismic span already held (the other channels have none):
    /// the location's magnitudes and note stand, nothing more runs.
    #[test]
    fn a_location_with_its_spans_loaded_starts_nothing_more() {
        let now = O + 3.0 * 3600.0;
        let (mut actor, jobs, _events) = desk(now, &[nacb(), nacb_n(), near()]);
        actor
            .store
            .insert_live(samples(&nacb(), O - 600.0, O + 2_000.0), now);
        let note = MessageView::new("event.global_model_outside");
        located(&mut actor, Some(note));
        assert!(!actor.session.is_busy() && actor.active.is_none());
        assert!(jobs.try_recv().is_err());
        assert_eq!(
            message(&actor).as_deref(),
            Some("event.global_model_outside")
        );
        assert!(magnitude_windows_of(&actor).is_empty() && actor.magnitude_spans.is_empty());
    }

    /// Offline nothing can be fetched: the location's magnitudes stand.
    #[test]
    fn an_offline_location_starts_nothing_more() {
        let (mut actor, jobs, _events) = desk(O + 3.0 * 3600.0, &[nacb()]);
        actor.sources.clear();
        actor.offline_mode = true;
        actor.store.set_offline(true);
        located(&mut actor, None);
        assert!(!actor.session.is_busy() && actor.active.is_none());
        assert!(jobs.try_recv().is_err());
        assert!(magnitude_windows_of(&actor).is_empty());
    }

    /// A measured Ms_BB.
    fn measured() -> MagnitudeOutcome {
        MagnitudeOutcome {
            magnitudes: vec![qn_core::Magnitude {
                mag_type: qn_core::MagType::MsBb,
                value: 7.0,
                uncertainty: f64::NAN,
                station_magnitudes: Vec::new(),
            }],
            ..MagnitudeOutcome::default()
        }
    }

    /// The magnitude job a location with `note` started, served until it
    /// runs: the desk, the job's id and the job queue.
    fn auto_started(note: Option<MessageView>) -> (Actor, u64, Receiver<AnalysisJob>) {
        let (mut actor, jobs, _events) = desk(O + 3.0 * 3600.0, &[nacb(), near()]);
        located(&mut actor, note);
        assert!(actor.session.magnitudes_waiting);
        serve(&mut actor);
        let id = actor.active.as_ref().expect("the job runs").id;
        (actor, id, jobs)
    }

    /// The location's note is back once the magnitudes it started succeed;
    /// a failed computation's message replaces it.
    #[test]
    fn a_location_note_survives_the_magnitudes_it_started() {
        let note = MessageView::new("event.global_model_outside")
            .arg("model", "AK135")
            .arg("misfit", "0.84");
        let (mut actor, id, _jobs) = auto_started(Some(note.clone()));
        actor.on_analysis_done(id, AnalysisResult::Magnitudes(Box::new(measured())));
        assert_eq!(actor.session.message(), Some(&note));
        assert!(!actor.session.is_busy());

        let (mut actor, id, _jobs) = auto_started(Some(note));
        actor.on_analysis_done(id, AnalysisResult::Magnitudes(Box::default()));
        assert_eq!(message(&actor).as_deref(), Some("event.no_magnitude"));

        // Without a note the success clears the message, as before.
        let (mut actor, id, _jobs) = auto_started(None);
        actor.on_analysis_done(id, AnalysisResult::Magnitudes(Box::new(measured())));
        assert_eq!(actor.session.message(), None);
    }

    /// The magnitudes measured again because their inputs changed keep the
    /// message shown when they started, as a location's note survives; not
    /// what the last measurement said, which the new one replaces.
    #[test]
    fn a_magnitude_job_keeps_the_message_it_started_under() {
        let (mut actor, _jobs, _events) = desk(O + 3.0 * 3600.0, &[nacb(), near()]);
        let opened = MessageView::new("event.opened").arg("name", "x.json");
        actor.session.note(opened.clone());
        actor.compute_magnitudes();
        serve(&mut actor);
        let job = actor.active.as_ref().expect("the job runs");
        assert_eq!(job.note.as_ref(), Some(&opened));
        let id = job.id;
        actor.on_analysis_done(id, AnalysisResult::Magnitudes(Box::new(measured())));
        assert_eq!(actor.session.message(), Some(&opened));

        for last in ["event.no_magnitude", "event.cancelled"] {
            let (mut actor, _jobs, _events) = desk(O + 3.0 * 3600.0, &[nacb(), near()]);
            actor.session.note(MessageView::new(last));
            actor.compute_magnitudes();
            serve(&mut actor);
            let job = actor.active.as_ref().expect("the job runs");
            assert!(job.note.is_none(), "{last}");
            let id = job.id;
            actor.on_analysis_done(id, AnalysisResult::Magnitudes(Box::new(measured())));
            assert_eq!(actor.session.message(), None, "{last}");
        }
    }

    /// Nothing held for the scope or the picks: no job runs, the event
    /// keeps its magnitudes and the channels without data are named.
    #[test]
    fn a_magnitude_job_without_samples_keeps_the_magnitudes() {
        let now = O + 3.0 * 3600.0;
        let (mut actor, jobs, _events) = desk(now, &[nacb()]);
        actor.sources.clear();
        actor.offline_mode = true;
        actor.store.set_offline(true);
        let target = actor.session.current_id().to_string();
        actor
            .session
            .set_magnitudes_and_cmt_for(&target, measured());
        let values = |actor: &Actor| -> Vec<f64> {
            actor
                .session
                .event()
                .magnitudes
                .iter()
                .map(|m| m.value)
                .collect()
        };
        assert_eq!(values(&actor), [7.0]);
        actor.compute_magnitudes();
        assert!(actor.active.is_none() && jobs.try_recv().is_err());
        assert!(!actor.session.is_busy());
        assert_eq!(values(&actor), [7.0]);
        let note = actor.session.message().expect("the channels named");
        assert_eq!(note.key, "event.no_data");
        assert_eq!(note.args["channels"], nacb().to_string());
    }
}
