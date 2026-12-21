//! The teleseismic depth-phase step: an event whose depth the arrival times
//! could not resolve gets a measured depth when its distant records allow
//! it ([`qn_pipeline::depth_phase`]).
//!
//! **When.** The step runs on the current event once it is located and its
//! origin's depth is held because the stations cannot resolve it
//! ([`DepthSource::SeismicityPrior`] or [`DepthSource::Conventional`]), and
//! only when some station 25°–95° from the epicentre has a P pick (manual
//! or automatic) and a vertical seismometer channel: the far picks' chain
//! after its last location ([`super::far_picks`], [`Then::Magnitudes`]),
//! the desk's 定位 ([`Then::AfterLocate`]), and in a review desk whenever
//! its inputs change ([`Actor::follow_depth_phases`], [`Then::Nothing`]).
//! There is no command for it.
//!
//! **Inputs.** Each such station's earliest P pick (the pick's time, never
//! a prediction) and its vertical record over the span the method reads
//! round it ([`depth_phase::record_span`] with [`MAX_DELAY_S`]). Records
//! the session can still fetch (an archive, or a review desk's history
//! service, [`super::desk_spans`]) load first, as a magnitude job's spans
//! do ([`Actor::compute_magnitudes_with`]); then the analysis worker stacks
//! ([`run_depth_phase_job`]), never the actor. Fewer stations than the
//! method's minimum ([`DepthPhaseConfig::min_stations`]) end the step at
//! once, unresolved, without loading or stacking: the origin view keeps
//! the reason, but nothing stacked, so the message is left as it was.
//!
//! **The fingerprint.** An outcome is remembered by its inputs
//! ([`DepthKey`]: the epicentre to 0.01°, the P picks used, and the spans
//! of their records held), so an unchanged event never stacks twice: a
//! second 定位 of the same picks takes the remembered outcome. Records
//! that change while the worker stacks supersede the run: it stacks once
//! more with them.
//!
//! **Resolved.** The event is located again, its depth held at the
//! measured one ([`HeldDepth`]): the origin says
//! [`DepthSource::DepthPhases`], is not marked held (`depth_fixed` off) and
//! reports as its depth error the stack's uncertainty and
//! [`SYSTEMATIC_DEPTH_KM`] combined ([`reported_error_km`]). The message is
//! 「深度相位：N 站測得 X km」 (`event.depth_phases_resolved`).
//!
//! **Unresolved.** The held origin stays and the reason is remembered; the
//! message, once the worker stacked, is 「深度相位：無法判定（原因）」, one
//! key per reason ([`Reason::message`]).
//!
//! Either way the origin view carries the outcome
//! ([`crate::event::DepthPhasesView`]), and what followed the location
//! follows: the far picks' magnitudes, their note the step's message (the
//! chain's own when nothing stacked), or a desk location's magnitudes
//! ([`Actor::magnitudes_after_locate`]).

use std::collections::BTreeMap;
use std::path::PathBuf;

use crossbeam_channel::Sender;
use qn_core::{DepthSource, Epoch, Nslc, Origin, Phase, StationId, geo};
use qn_pipeline::depth_phase::{
    self, DepthPhaseConfig, DepthPhaseInput, DepthPhaseOutcome, MAX_DELAY_S, Unresolved,
};
use qn_velocity::DepthPhaseTable;

use crate::event::{DepthPhasesView, MessageView};
use crate::store::Coverage;

use super::analysis::{
    AnalysisJob, AnalysisResult, HeldDepth, JobHeader, Spans, finish, report, stopped,
    stopped_in_delay, teleseismic_vertical,
};
use super::{Actor, Msg};

/// The progress stage while the analysis worker stacks; it has no count.
pub(super) const STAGE: &str = "depth_phases";

/// The systematic part of a depth measured from depth phases, km, combined
/// with the stack's own uncertainty in the depth error reported
/// ([`reported_error_km`]).
///
/// The delays are AK135's, with its 35 km crust at sea level where pP and
/// sP reflect. On every real event the method resolved
/// (`qn_pipeline::depth_phase`'s validation) both phases arrived later than
/// that at the catalogue depth, and the depths came out 4–19 km deeper
/// than USGS's or GCMT's, most under mountains over a thick crust: the
/// bounce points' topography and crust, which QuakeNeko does not bundle.
/// The stack's bootstrap spread (2–12 km on those events) does not see a
/// bias every station shares; 10 km, about the middle of the bias seen,
/// keeps the reported error from claiming more than the structure allows.
pub const SYSTEMATIC_DEPTH_KM: f64 = 10.0;

/// How many outcomes are remembered (the most recent).
const REMEMBERED: usize = 64;

/// A measured depth's reported error, km: the stack's uncertainty
/// `uncertainty_km` and [`SYSTEMATIC_DEPTH_KM`] combined in quadrature.
pub fn reported_error_km(uncertainty_km: f64) -> f64 {
    uncertainty_km.hypot(SYSTEMATIC_DEPTH_KM)
}

/// The record a station `delta_deg` from the epicentre, P at `tp`, needs
/// for the step: [`depth_phase::record_span`] with [`MAX_DELAY_S`] at the
/// method's distances; `None` elsewhere.
pub(super) fn depth_phase_span(delta_deg: f64, tp: Epoch) -> Option<(Epoch, Epoch)> {
    let cfg = DepthPhaseConfig::default();
    let (d0, d1) = cfg.delta_deg;
    (delta_deg >= d0 && delta_deg <= d1 && tp.is_finite())
        .then(|| depth_phase::record_span(tp, MAX_DELAY_S, &cfg))
}

/// Whether an origin's depth is one the arrival times could not resolve:
/// held at past seismicity's depth or the conventional 33 km, or measured
/// from depth phases in its place. Such an event's distant records are
/// fetched long enough for the step ([`depth_phase_span`]).
pub(super) fn depth_unresolvable(source: DepthSource) -> bool {
    matches!(
        source,
        DepthSource::SeismicityPrior | DepthSource::Conventional | DepthSource::DepthPhases
    )
}

/// What follows the step, once it is over.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Then {
    /// The far picks' chain: the magnitudes are computed, their note
    /// ([`Actor::compute_magnitudes_noting`]) the step's message, or this
    /// one, the chain's own, when the step stacked nothing.
    Magnitudes(MessageView),
    /// The desk's 定位: what follows any location
    /// ([`Actor::magnitudes_after_locate`]).
    AfterLocate,
    /// Nothing (the step followed a change of its inputs); after a
    /// relocation, what follows any location.
    Nothing,
}

/// A station the step reads: its vertical channel, its P pick and the
/// record round it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct DepthStation {
    nslc: Nslc,
    /// `NET.STA`.
    code: String,
    lat: f64,
    lon: f64,
    /// The station's earliest P pick, epoch s.
    p_time: Epoch,
    /// The record the method reads ([`depth_phase_span`]).
    span: (Epoch, Epoch),
}

/// The step's inputs, by which its outcome is remembered: the epicentre in
/// hundredths of a degree, each station's P pick (its channel and time in
/// ms) and the spans of its record held (in tenths of a second).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct DepthKey {
    epicentre: (i64, i64),
    picks: Vec<(String, i64)>,
    spans: Vec<(String, Vec<(i64, i64)>)>,
}

/// Why no depth was measured, as the step says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reason {
    /// `n` stations were usable, `min` are needed.
    TooFewStations { n: usize, min: usize },
    /// The stack has no clear peak ([`Unresolved::NoCoherentPeak`]).
    NoPeak,
    /// pP and sP do not pair ([`Unresolved::UnpairedPhases`]).
    Unpaired,
    /// Several depths fit ([`Unresolved::Ambiguous`]).
    Ambiguous,
    /// The stations disagree ([`Unresolved::Unstable`]).
    Unstable,
    /// No depth-phase table, or settings it refused.
    Unavailable,
}

impl Reason {
    /// The step's message: `深度相位：無法判定（…）`.
    pub(super) fn message(self) -> MessageView {
        match self {
            Self::TooFewStations { n, min } => MessageView::new("event.depth_phases_too_few")
                .arg("count", n)
                .arg("min", min),
            Self::NoPeak => MessageView::new("event.depth_phases_no_peak"),
            Self::Unpaired => MessageView::new("event.depth_phases_unpaired"),
            Self::Ambiguous => MessageView::new("event.depth_phases_ambiguous"),
            Self::Unstable => MessageView::new("event.depth_phases_unstable"),
            Self::Unavailable => MessageView::new("event.depth_phases_unavailable"),
        }
    }
}

/// What the step found, as it is remembered.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Measured {
    /// A depth: `depth_km`, the stack's `uncertainty_km`, from `n_stations`.
    Resolved {
        depth_km: f64,
        uncertainty_km: f64,
        n_stations: usize,
    },
    /// None, and why.
    Unresolved(Reason),
}

impl Measured {
    /// [`depth_phase::measure_depth`]'s outcome with `cfg`.
    fn of(outcome: &DepthPhaseOutcome, cfg: &DepthPhaseConfig) -> Self {
        match outcome {
            DepthPhaseOutcome::Resolved(r) => Self::Resolved {
                depth_km: r.depth_km,
                uncertainty_km: r.uncertainty_km,
                n_stations: r.n_stations,
            },
            DepthPhaseOutcome::Unresolved { reason } => Self::Unresolved(match reason {
                Unresolved::InvalidConfig(_) => Reason::Unavailable,
                Unresolved::TooFewStations { n } => Reason::TooFewStations {
                    n: *n,
                    min: cfg.min_stations,
                },
                Unresolved::NoCoherentPeak(_) => Reason::NoPeak,
                Unresolved::UnpairedPhases(_) => Reason::Unpaired,
                Unresolved::Ambiguous { .. } => Reason::Ambiguous,
                Unresolved::Unstable { .. } => Reason::Unstable,
            }),
        }
    }

    /// The step's message.
    fn message(self) -> MessageView {
        match self {
            Self::Resolved {
                depth_km,
                n_stations,
                ..
            } => MessageView::new("event.depth_phases_resolved")
                .arg("count", n_stations)
                .arg("depth", format!("{depth_km:.1}")),
            Self::Unresolved(reason) => reason.message(),
        }
    }

    /// The origin view's summary.
    fn view(self) -> DepthPhasesView {
        match self {
            Self::Resolved {
                depth_km,
                uncertainty_km,
                n_stations,
            } => DepthPhasesView::Resolved {
                n_stations,
                depth_km,
                uncertainty_km: reported_error_km(uncertainty_km),
            },
            Self::Unresolved(reason) => DepthPhasesView::Unresolved {
                reason: reason.message(),
            },
        }
    }
}

/// One run of the step on an event.
pub(super) struct Run {
    /// The event (workspace id).
    event: String,
    /// The held origin's epicentre (latitude, longitude).
    epicentre: (f64, f64),
    /// Where its relocation starts: the held origin's hypocentre.
    start: qn_core::Hypocenter,
    stations: Vec<DepthStation>,
    then: Then,
    /// Its inputs, once it reads them to stack.
    key: Option<DepthKey>,
    /// It stacked once more already, its records having changed.
    superseded: bool,
}

/// Where a run is.
pub(super) enum DepthState {
    /// The records load (the magnitude wait).
    Waiting(Run),
    /// The analysis worker stacks.
    Stacking(Run),
    /// The event is located again at the measured depth.
    Locating { run: Run, measured: Measured },
}

/// The step's state on the actor: the run under way, the outcomes
/// remembered, and what each event's last run read.
#[derive(Default)]
pub(super) struct DepthPhases {
    pub(super) state: Option<DepthState>,
    /// The most recent outcomes, newest last.
    remembered: Vec<(DepthKey, Measured)>,
    /// Each event's inputs as its last run read them.
    tried: BTreeMap<String, DepthKey>,
    /// The session revision and data generation the follower last looked
    /// at ([`Actor::follow_depth_phases`]).
    seen: Option<(u64, u64)>,
}

impl DepthPhases {
    /// The run is dropped (cancelled, failed, another event).
    pub(super) fn drop_run(&mut self) {
        self.state = None;
    }

    /// The run waiting for its records is dropped with the wait.
    pub(super) fn drop_wait(&mut self) {
        if matches!(self.state, Some(DepthState::Waiting(_))) {
            self.state = None;
        }
    }

    fn recalled(&self, key: &DepthKey) -> Option<Measured> {
        self.remembered
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, m)| *m)
    }

    fn remember(&mut self, key: DepthKey, measured: Measured) {
        self.remembered.retain(|(k, _)| *k != key);
        self.remembered.push((key, measured));
        if self.remembered.len() > REMEMBERED {
            self.remembered.remove(0);
        }
    }
}

/// The stacking job.
pub(super) struct DepthPhaseJob {
    pub(super) head: JobHeader,
    epicentre: (f64, f64),
    inputs: Vec<DepthPhaseInput>,
    /// The catalogue directory the depth-phase table is read from.
    velocity_dir: PathBuf,
}

#[cfg(test)]
impl DepthPhaseJob {
    /// The stations it stacks.
    pub(super) fn inputs(&self) -> &[DepthPhaseInput] {
        &self.inputs
    }
}

impl Actor {
    /// The current event's origin when its depth is held because the
    /// stations cannot resolve it, its hypocentre finite.
    fn held_origin(&self) -> Option<Origin> {
        self.session
            .workspace()
            .current()
            .origin
            .clone()
            .filter(|o| {
                matches!(
                    o.depth_source,
                    DepthSource::SeismicityPrior | DepthSource::Conventional
                ) && [o.hypo.time, o.hypo.lat, o.hypo.lon, o.hypo.depth_km]
                    .iter()
                    .all(|v| v.is_finite())
            })
    }

    /// The stations the step reads for `origin`: each station with a P
    /// pick on the current event (its earliest), coordinates and a
    /// vertical seismometer channel (the pick's own, else the scope's,
    /// else a subscribed one), at the method's distances from the
    /// epicentre; in station order.
    fn depth_stations(&self, origin: &Origin) -> Vec<DepthStation> {
        let hypo = origin.hypo;
        let mut first: BTreeMap<StationId, (Epoch, Nslc)> = BTreeMap::new();
        for pick in self.session.event().picks {
            if pick.phase != Phase::P || !pick.time.is_finite() {
                continue;
            }
            let entry = first
                .entry(pick.nslc.station_id())
                .or_insert((pick.time, pick.nslc.clone()));
            if pick.time < entry.0 {
                *entry = (pick.time, pick.nslc.clone());
            }
        }
        let channels: Vec<&Nslc> = self
            .session
            .channels()
            .iter()
            .chain(&self.subscribed)
            .filter(|nslc| teleseismic_vertical(nslc))
            .collect();
        first
            .into_iter()
            .filter_map(|(id, (p_time, picked))| {
                let station = self
                    .stations
                    .iter()
                    .find(|s| s.id == id && s.lat.is_finite() && s.lon.is_finite())?;
                let delta = geo::distance_deg(hypo.lat, hypo.lon, station.lat, station.lon);
                let span = depth_phase_span(delta, p_time)?;
                let nslc = if teleseismic_vertical(&picked) {
                    picked
                } else {
                    channels
                        .iter()
                        .find(|nslc| nslc.station_id() == id)
                        .map(|nslc| (*nslc).clone())?
                };
                Some(DepthStation {
                    nslc,
                    code: id.to_string(),
                    lat: station.lat,
                    lon: station.lon,
                    p_time,
                    span,
                })
            })
            .collect()
    }

    /// A run of the step on the current event, when it is due: its origin
    /// held ([`Self::held_origin`]) and some station to read
    /// ([`Self::depth_stations`]).
    fn depth_run(&self, then: Then) -> Option<Run> {
        let origin = self.held_origin()?;
        let stations = self.depth_stations(&origin);
        if stations.is_empty() {
            return None;
        }
        Some(Run {
            event: self.session.current_id().to_string(),
            epicentre: (origin.hypo.lat, origin.hypo.lon),
            start: origin.hypo,
            stations,
            then,
            key: None,
            superseded: false,
        })
    }

    /// Whether the step would run on the current event now.
    pub(super) fn depth_step_due(&self) -> bool {
        self.depth_run(Then::Nothing).is_some()
    }

    /// `run`'s inputs as they are now ([`DepthKey`]).
    fn depth_key(&self, run: &Run) -> DepthKey {
        let now = self.effective_now();
        let hundredths = |deg: f64| (deg * 100.0).round() as i64;
        let tenths = |t: Epoch| (t * 10.0).round() as i64;
        DepthKey {
            epicentre: (hundredths(run.epicentre.0), hundredths(run.epicentre.1)),
            picks: run
                .stations
                .iter()
                .map(|s| (s.nslc.to_string(), (s.p_time * 1000.0).round() as i64))
                .collect(),
            spans: run
                .stations
                .iter()
                .map(|s| {
                    let held = self
                        .store
                        .coverage(&s.nslc, s.span.0, s.span.1, now)
                        .into_iter()
                        .filter(|c| c.state == Coverage::Held)
                        .map(|c| (tenths(c.t0), tenths(c.t1)))
                        .collect();
                    (s.nslc.to_string(), held)
                })
                .collect(),
        }
    }

    /// Runs the step on the current event when it is due (module docs),
    /// `then` following it: `false` when it is not, and the caller goes on
    /// as before. Too few stations end it at once, saying nothing
    /// ([`Self::depth_unstacked`]); records the session
    /// can still fetch load first; then the outcome remembered for the
    /// inputs, else the analysis worker's.
    pub(super) fn start_depth_phases(&mut self, then: Then) -> bool {
        let Some(run) = self.depth_run(then) else {
            return false;
        };
        let cfg = DepthPhaseConfig::default();
        let n = run.stations.len();
        if n < cfg.min_stations {
            log::info!("depth phases: {n} distant stations with a P, too few to stack");
            let key = self.depth_key(&run);
            let measured = Measured::Unresolved(Reason::TooFewStations {
                n,
                min: cfg.min_stations,
            });
            self.depth_unstacked(run, key, measured);
            return true;
        }
        let spans: Spans = run
            .stations
            .iter()
            .map(|s| (s.nslc.clone(), s.span))
            .collect();
        let can_wait =
            !self.session.channels().is_empty() && self.session.magnitude_block().is_none();
        if can_wait && self.spans_unloaded(&spans) {
            self.supersede_magnitudes();
            self.depth.state = Some(DepthState::Waiting(run));
            self.compute_magnitudes_with(spans);
            return true;
        }
        self.depth_ready(run);
        true
    }

    /// `run`'s records are in: the outcome remembered for its inputs, else
    /// the analysis worker stacks them.
    pub(super) fn depth_ready(&mut self, mut run: Run) {
        let key = self.depth_key(&run);
        if let Some(measured) = self.depth.recalled(&key) {
            log::info!("depth phases: the inputs are unchanged, {measured:?} again");
            self.depth_measured(run, key, measured);
            return;
        }
        let inputs: Vec<DepthPhaseInput> = run
            .stations
            .iter()
            .filter_map(|s| {
                let trace = self
                    .read_spans(&s.nslc, s.span, &Spans::new())
                    .into_iter()
                    .filter(|t| t.start <= s.p_time && t.end_exclusive() > s.p_time)
                    .max_by_key(|t| t.data.len())?;
                Some(DepthPhaseInput {
                    code: s.code.clone(),
                    lat: s.lat,
                    lon: s.lon,
                    trace,
                    p_time: s.p_time,
                })
            })
            .collect();
        log::info!(
            "depth phases: stacking {} of {} distant stations",
            inputs.len(),
            run.stations.len()
        );
        self.depth.tried.insert(run.event.clone(), key.clone());
        let epicentre = run.epicentre;
        run.key = Some(key);
        self.depth.state = Some(DepthState::Stacking(run));
        self.session.mark_pending(STAGE);
        self.update_progress(STAGE, 0, 0);
        let job = AnalysisJob::DepthPhases(DepthPhaseJob {
            head: self.next_job(),
            epicentre,
            inputs,
            velocity_dir: self.registry.velocity_dir().to_path_buf(),
        });
        self.launch(Vec::new(), job);
        if self.active.is_none() {
            // The worker has stopped; the failure is the message.
            self.depth.drop_run();
        }
    }

    /// The worker stacked for event `target`. With the event changed the
    /// outcome is dropped; with its records changed meanwhile, it stacks
    /// once more with them; else the outcome is remembered and applied.
    pub(super) fn on_depth_phases(&mut self, target: &str, measured: Measured) {
        let Some(DepthState::Stacking(run)) = self.depth.state.take() else {
            return;
        };
        self.session.stop_running();
        if target != self.session.current_id() || run.event != target {
            self.emit_event();
            return;
        }
        let Some(key) = run.key.clone() else {
            return;
        };
        if !run.superseded && self.depth_key(&run) != key {
            log::info!("depth phases: the records changed while stacking; stacking again");
            self.depth_ready(Run {
                superseded: true,
                key: None,
                ..run
            });
            return;
        }
        self.depth.remember(key.clone(), measured);
        self.depth_measured(run, key, measured);
    }

    /// `run` found `measured` from inputs `key`. A depth: the event is
    /// located again holding it ([`Self::depth_located`] goes on). None:
    /// the held origin stays, with the reason, and what follows the step
    /// follows.
    fn depth_measured(&mut self, run: Run, key: DepthKey, measured: Measured) {
        self.depth.tried.insert(run.event.clone(), key);
        if self.session.is_busy() {
            // Still marked as waiting for the records.
            self.session.stop_waiting();
        }
        match measured {
            Measured::Resolved {
                depth_km,
                uncertainty_km,
                ..
            } => {
                let held = HeldDepth {
                    depth_km,
                    erz_km: reported_error_km(uncertainty_km),
                };
                let start = qn_core::Hypocenter {
                    depth_km,
                    ..run.start
                };
                self.depth.state = Some(DepthState::Locating { run, measured });
                let (model, terms) = self.chain_model();
                self.locate_held(model, terms, Some(start), held);
                if self.active.is_none() {
                    // The location was refused; its reason is the message.
                    self.depth.drop_run();
                    self.emit_event();
                }
            }
            Measured::Unresolved(_) => {
                let message = measured.message();
                self.session
                    .set_depth_phases_for(&run.event, Some(measured.view()));
                self.session.note(message.clone());
                self.depth_then(run.then, message);
            }
        }
    }

    /// `run` ended before stacking anything (too few stations): the origin
    /// view keeps `measured`'s reason, but the message is left as it was,
    /// and what follows the step follows with the caller's note.
    fn depth_unstacked(&mut self, run: Run, key: DepthKey, measured: Measured) {
        self.depth.tried.insert(run.event.clone(), key);
        self.session
            .set_depth_phases_for(&run.event, Some(measured.view()));
        match run.then {
            Then::Magnitudes(note) => self.compute_magnitudes_noting(note),
            Then::AfterLocate => {
                self.emit_event();
                self.magnitudes_after_locate();
            }
            Then::Nothing => self.emit_event(),
        }
    }

    /// After a location: when it held the depth the step measured, the
    /// origin view says so, the message says what was measured and what
    /// follows the step follows; `true` then.
    pub(super) fn depth_located(&mut self) -> bool {
        let Some(DepthState::Locating { run, measured }) = self.depth.state.take() else {
            return false;
        };
        let message = measured.message();
        self.session
            .set_depth_phases_for(&run.event, Some(measured.view()));
        self.session.note(message.clone());
        let then = match run.then {
            Then::Nothing => Then::AfterLocate,
            then => then,
        };
        self.depth_then(then, message);
        true
    }

    /// What follows the step.
    fn depth_then(&mut self, then: Then, message: MessageView) {
        match then {
            Then::Magnitudes(_) => self.compute_magnitudes_noting(message),
            Then::AfterLocate => {
                self.emit_event();
                self.magnitudes_after_locate();
            }
            Then::Nothing => self.emit_event(),
        }
    }

    /// A review desk follows the step's inputs (module docs): after every
    /// batch of messages, once the session or the data held changed and
    /// nothing runs, the step runs again when the current event's inputs
    /// differ from what its last run read. A stale origin waits for its
    /// location. A streaming engine does not follow.
    pub(super) fn follow_depth_phases(&mut self) {
        if !self.cfg.offline {
            return;
        }
        let seen = (self.session.revision(), self.data_generation());
        if self.depth.seen == Some(seen) {
            return;
        }
        if self.active.is_some()
            || self.session.is_busy()
            || self.session.measuring()
            || self.session.autopick
            || self.session.magnitudes_waiting
            || self.far.is_some()
            || self.depth.state.is_some()
        {
            return;
        }
        self.depth.seen = Some(seen);
        if self.session.workspace().current().origin_stale {
            return;
        }
        let Some(run) = self.depth_run(Then::Nothing) else {
            return;
        };
        if self.depth.tried.get(&run.event) == Some(&self.depth_key(&run)) {
            return;
        }
        self.start_depth_phases(Then::Nothing);
    }
}

/// Stacks the job's stations ([`depth_phase::measure_depth`], the default
/// settings) with the bundled depth-phase table.
pub(super) fn run_depth_phase_job(job: DepthPhaseJob, tx: &Sender<Msg>) {
    let head = &job.head;
    if stopped_in_delay(tx, head) {
        return;
    }
    report(tx, head.id, STAGE, 0, 0);
    let cfg = DepthPhaseConfig::default();
    let measured = match DepthPhaseTable::bundled(&job.velocity_dir) {
        Ok(table) => {
            let outcome = depth_phase::measure_depth(job.epicentre, &job.inputs, &table, &cfg);
            match &outcome {
                DepthPhaseOutcome::Resolved(r) => log::info!(
                    "depth phases: {:.1} ± {:.1} km from {} stations",
                    r.depth_km,
                    r.uncertainty_km,
                    r.n_stations
                ),
                DepthPhaseOutcome::Unresolved { reason } => {
                    log::info!("depth phases: unresolved, {reason:?}");
                }
            }
            Measured::of(&outcome, &cfg)
        }
        Err(err) => {
            log::warn!("depth phases: no table ({err})");
            Measured::Unresolved(Reason::Unavailable)
        }
    };
    if stopped(tx, head) {
        return;
    }
    finish(tx, head.id, AnalysisResult::DepthPhases(measured));
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;
    use std::sync::{Arc, OnceLock};
    use std::time::{Duration, Instant};

    use crossbeam_channel::{Receiver, unbounded};
    use qn_core::geo::KM_PER_DEG;
    use qn_core::{Hypocenter, Station, Trace};
    use qn_dsp::{Band, butter, sosfiltfilt};

    use super::*;
    use crate::event::EditResult;
    use crate::service::analysis::{ActiveJob, Located, analysis_worker};
    use crate::service::api::EngineEvent;
    use crate::service::global_stations::tests::{analyse, key, message};
    use crate::service::jobs::Job;
    use crate::service::{EngineConfig, ManualClock};

    /// The records' sampling rate, Hz.
    const RATE: f64 = 20.0;
    /// The origin time.
    const T0: Epoch = 1_700_000_000.0;
    const EPICENTRE: (f64, f64) = (12.0, 125.0);
    /// The true focal depth, km.
    const H: f64 = 150.0;
    /// P's amplitude (counts) and its signal-to-noise ratio in the band.
    const AMP: f64 = 1000.0;
    const SNR: f64 = 8.0;
    /// Each record starts this long before P and lasts this long.
    const LEAD_S: f64 = 60.0;
    const LENGTH_S: f64 = 330.0;
    /// The stations of the synthetic network: more than the method's 15.
    const N: usize = 20;

    type Desk = (
        Actor,
        Receiver<Job>,
        Receiver<AnalysisJob>,
        Receiver<EngineEvent>,
    );

    /// SplitMix64 with Box–Muller normals.
    struct Rng(u64);

    impl Rng {
        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        fn normal(&mut self) -> f64 {
            let mut uniform = || ((self.next_u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64;
            let (u, v) = (uniform(), uniform());
            (-2.0 * u.ln()).sqrt() * (2.0 * PI * v).cos()
        }
    }

    /// A Ricker wavelet of peak frequency `f` Hz, peak 1 at `t = 0`.
    fn ricker(t: f64, f: f64) -> f64 {
        let a = (PI * f * t).powi(2);
        (1.0 - 2.0 * a) * (-a).exp()
    }

    fn band_passed(x: &[f64]) -> Vec<f64> {
        let sos = butter(4, Band::Bandpass(0.7, 3.0), RATE).expect("the band");
        let mut y = x.to_vec();
        sosfiltfilt(&sos, &mut y).expect("filtered");
        y
    }

    /// The noise scale giving P a band-passed SNR of [`SNR`].
    fn noise_sigma() -> f64 {
        static SIGMA: OnceLock<f64> = OnceLock::new();
        *SIGMA.get_or_init(|| {
            let n = (LENGTH_S * RATE) as usize;
            let p: Vec<f64> = (0..n)
                .map(|i| AMP * ricker(i as f64 / RATE - LEAD_S, 1.0))
                .collect();
            let peak = band_passed(&p).iter().fold(0.0f64, |m, v| m.max(v.abs()));
            let mut rng = Rng(99);
            let w: Vec<f64> = (0..n).map(|_| rng.normal()).collect();
            let w = band_passed(&w);
            let rms = (w.iter().map(|v| v * v).sum::<f64>() / n as f64).sqrt();
            peak / (SNR * rms)
        })
    }

    /// What the synthetic records hold.
    #[derive(Clone, Copy)]
    enum Coda {
        /// A 1 Hz Ricker P, pP (−0.6) and sP (0.5) at AK135's times from
        /// [`H`], in noise.
        DepthPhases,
        /// The noise alone.
        Noise,
    }

    /// The bundled depth-phase table.
    fn table(actor: &Actor) -> Arc<DepthPhaseTable> {
        DepthPhaseTable::bundled(actor.registry.velocity_dir()).expect("the depth-phase table")
    }

    /// [`N`] stations 30°–90° from [`EPICENTRE`] at golden-angle
    /// azimuths, their 20 Hz verticals holding `coda`, and each one's P
    /// from a source [`H`] deep at [`T0`].
    fn network(table: &DepthPhaseTable, coda: Coda) -> (Vec<Trace>, Vec<Station>, Vec<Epoch>) {
        let sigma = noise_sigma();
        let mut traces = Vec::new();
        let mut stations = Vec::new();
        let mut p = Vec::new();
        for i in 0..N {
            let delta = 30.0 + 60.0 * i as f64 / (N - 1) as f64;
            let az = (i as f64 * 137.508) % 360.0;
            let (lat, lon) = geo::destination(EPICENTRE.0, EPICENTRE.1, az, delta * KM_PER_DEG);
            let delta = geo::distance_deg(EPICENTRE.0, EPICENTRE.1, lat, lon);
            let times = table.times(delta, H).expect("the times");
            let tp = T0 + times.p;
            let arrivals = match coda {
                Coda::DepthPhases => vec![(tp, 1.0), (T0 + times.pp, -0.6), (T0 + times.sp, 0.5)],
                Coda::Noise => Vec::new(),
            };
            let start = tp - LEAD_S;
            let mut rng = Rng(1000 + i as u64);
            let data = (0..(LENGTH_S * RATE) as usize)
                .map(|k| {
                    let t = start + k as f64 / RATE;
                    let s: f64 = arrivals
                        .iter()
                        .map(|&(ta, a)| a * AMP * ricker(t - ta, 1.0))
                        .sum();
                    (s + sigma * rng.normal()) as f32
                })
                .collect();
            let code = format!("S{i:02}");
            traces.push(Trace::new(
                Nslc::new("XX", &code, "00", "BHZ"),
                start,
                RATE,
                data,
            ));
            stations.push(Station::new("XX", &code, lat, lon, 100.0));
            p.push(tp);
        }
        (traces, stations, p)
    }

    /// A review desk (offline, nothing to fetch from) holding the network's
    /// records with `coda`, each station's P picked at its time.
    fn far_desk(coda: Coda) -> Desk {
        let (events, events_rx) = unbounded();
        let (jobs, jobs_rx) = unbounded();
        let (analysis_tx, analysis_rx) = unbounded();
        let analysis = std::thread::spawn(|| {});
        let mut actor = Actor::new(
            EngineConfig {
                offline: true,
                ..EngineConfig::default()
            },
            Arc::new(ManualClock::new(T0 + 86_400.0)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        );
        let (traces, stations, p) = network(&table(&actor), coda);
        let channels: Vec<Nslc> = traces.iter().map(|t| t.nslc.clone()).collect();
        actor.take_fetched(traces, stations, (T0 - 600.0, T0 + 1800.0), false);
        for (nslc, tp) in channels.iter().zip(&p) {
            assert_eq!(
                actor.session.place(nslc.clone(), Phase::P, *tp),
                EditResult::Applied
            );
        }
        actor.session.set_scope(Some(crate::event::Scope {
            t0: T0 - 30.0,
            t1: T0 + 150.0,
            channels,
        }));
        actor.sync_scope();
        (actor, jobs_rx, analysis_rx, events_rx)
    }

    /// An origin near the source whose depth is from `source`: held at
    /// 33 km unless free.
    fn origin(source: DepthSource) -> Origin {
        Origin {
            hypo: Hypocenter {
                time: T0 - 14.0,
                lat: EPICENTRE.0 + 0.05,
                lon: EPICENTRE.1 - 0.05,
                depth_km: 33.0,
            },
            depth_fixed: source.is_held(),
            depth_source: source,
            velocity_model: "AK135".into(),
            ..Origin::default()
        }
    }

    /// The desk's 定位 ends with `origin`.
    fn located(actor: &mut Actor, origin: Origin) {
        let id = actor.next_job().id;
        actor.active = Some(ActiveJob::for_test(id));
        actor.session.mark_pending("locating");
        actor.on_analysis_done(id, AnalysisResult::Locate(Ok(Located::for_test(origin))));
    }

    /// The analysis jobs sent since the last look, by kind.
    fn kinds(analysis: &Receiver<AnalysisJob>) -> Vec<&'static str> {
        analysis.try_iter().map(|job| kind(&job)).collect()
    }

    /// A job's kind.
    fn kind(job: &AnalysisJob) -> &'static str {
        match job {
            AnalysisJob::Pick(_) => "pick",
            AnalysisJob::Locate(_) => "locate",
            AnalysisJob::Magnitudes(_) => "magnitudes",
            AnalysisJob::FarPick(_) => "far_pick",
            AnalysisJob::DepthPhases(_) => "depth_phases",
        }
    }

    /// Runs the jobs the desk sends until it sends none (the magnitude run
    /// that follows a location, and whatever follows that): their kinds.
    fn settle(actor: &mut Actor, analysis: &Receiver<AnalysisJob>) -> Vec<&'static str> {
        let mut ran = Vec::new();
        for _ in 0..8 {
            let Ok(job) = analysis.try_recv() else {
                break;
            };
            ran.push(kind(&job));
            analyse(actor, job);
        }
        assert!(analysis.is_empty(), "the desk never settles: {ran:?}");
        ran
    }

    /// The current event's origin.
    fn current_origin(actor: &Actor) -> Origin {
        actor
            .session
            .workspace()
            .current()
            .origin
            .clone()
            .expect("an origin")
    }

    /// The origin view's depth-phase summary.
    fn summary(actor: &Actor) -> Option<DepthPhasesView> {
        actor.session.view().origin.and_then(|o| o.depth_phases)
    }

    /// The desk located with the depth held at 33 km, the stack, and the
    /// location holding the depth it measured: returns the desk.
    fn resolved_desk() -> Desk {
        let (mut actor, jobs, analysis, events) = far_desk(Coda::DepthPhases);
        located(&mut actor, origin(DepthSource::SeismicityPrior));
        assert_eq!(actor.session.view().pending.as_deref(), Some(STAGE));
        let job = analysis.try_recv().expect("the stack");
        let AnalysisJob::DepthPhases(stack) = &job else {
            panic!("not the stack");
        };
        assert_eq!(stack.inputs().len(), N);
        analyse(&mut actor, job);
        assert_eq!(actor.session.view().pending.as_deref(), Some("locating"));
        let job = analysis
            .try_recv()
            .expect("the location at the measured depth");
        assert!(matches!(job, AnalysisJob::Locate(_)));
        analyse(&mut actor, job);
        assert!(actor.depth.state.is_none());
        (actor, jobs, analysis, events)
    }

    /// An event held at the regional depth with 20 distant records of a
    /// source 150 km deep: after the desk's 定位 the worker stacks, the
    /// event is located again at the measured depth, the origin says it
    /// came from depth phases with an error that holds the 10 km
    /// systematic term, and the view and the message say so.
    #[test]
    fn a_held_depth_is_measured_from_the_depth_phases() {
        let (mut actor, _jobs, analysis, _events) = resolved_desk();
        let o = current_origin(&actor);
        assert_eq!(o.depth_source, DepthSource::DepthPhases);
        assert!(!o.depth_fixed, "a measured depth is not a held one");
        assert!((o.hypo.depth_km - H).abs() <= 3.0, "{:?}", o.hypo);
        let km = geo::distance_km(EPICENTRE.0, EPICENTRE.1, o.hypo.lat, o.hypo.lon);
        assert!(km < 15.0, "{km} km off");
        assert!((o.hypo.time - T0).abs() < 1.5, "{}", o.hypo.time - T0);
        let Some(DepthPhasesView::Resolved {
            n_stations,
            depth_km,
            uncertainty_km,
        }) = summary(&actor)
        else {
            panic!("no measured depth: {:?}", summary(&actor));
        };
        assert_eq!(n_stations, N);
        assert!((depth_km - o.hypo.depth_km).abs() < 1e-9);
        // The error holds the systematic term: at least 10 km, and the
        // stack's own uncertainty (2 km or more) on top.
        assert!(uncertainty_km > SYSTEMATIC_DEPTH_KM, "{uncertainty_km}");
        assert!((o.erz_km - uncertainty_km).abs() < 1e-9);
        let stack = (uncertainty_km.powi(2) - SYSTEMATIC_DEPTH_KM.powi(2)).sqrt();
        assert!((2.0..=30.0).contains(&stack), "{stack}");
        let note = message(&actor).expect("the message");
        assert_eq!(note.key, "event.depth_phases_resolved");
        assert_eq!(note.args["count"], N.to_string());
        assert_eq!(note.args["depth"], format!("{depth_km:.1}"));
        // What follows a desk location follows (the magnitude run); no
        // second stack, no second location.
        let rest = settle(&mut actor, &analysis);
        assert!(
            !rest.contains(&"depth_phases") && !rest.contains(&"locate"),
            "{rest:?}"
        );
        assert_eq!(
            current_origin(&actor).depth_source,
            DepthSource::DepthPhases
        );
    }

    /// The same records without the earthquake: few stations' P stand
    /// above the noise, the depth stays at the regional depth and the view
    /// keeps the reason.
    #[test]
    fn noise_leaves_the_held_depth() {
        let (mut actor, _jobs, analysis, _events) = far_desk(Coda::Noise);
        let held = origin(DepthSource::SeismicityPrior);
        located(&mut actor, held.clone());
        let job = analysis.try_recv().expect("the stack");
        assert!(matches!(job, AnalysisJob::DepthPhases(_)));
        analyse(&mut actor, job);
        assert!(actor.depth.state.is_none());
        assert!(!actor.session.is_busy());
        let Some(DepthPhasesView::Unresolved { reason }) = summary(&actor) else {
            panic!("no reason: {:?}", summary(&actor));
        };
        assert_eq!(reason.key, "event.depth_phases_too_few");
        assert_eq!(reason.args["min"], "15");
        let usable: usize = reason.args["count"].parse().expect("a count");
        assert!(usable < 15, "{usable}");
        assert_eq!(message(&actor), Some(reason));
        // Not located again: what follows a desk location follows.
        let rest = settle(&mut actor, &analysis);
        assert!(!rest.contains(&"locate"), "{rest:?}");
        let o = current_origin(&actor);
        assert_eq!(o.depth_source, DepthSource::SeismicityPrior);
        assert_eq!(o.hypo, held.hypo);
        assert!(summary(&actor).is_some(), "the reason stays");
    }

    /// Fewer distant stations with a P than the method's 15: nothing is
    /// loaded or stacked and the message is the location's; the origin
    /// view keeps the reason for the depth's tooltip.
    #[test]
    fn too_few_stations_stack_nothing_and_say_nothing() {
        let (mut actor, _jobs, analysis, _events) = far_desk(Coda::DepthPhases);
        let picks = actor.session.view().picks;
        for code in ["S00", "S03", "S06", "S09", "S12", "S15"] {
            let pick = picks
                .iter()
                .find(|p| p.nslc == format!("XX.{code}.00.BHZ"))
                .expect("the P");
            assert_eq!(actor.session.delete_pick(&pick.id), EditResult::Applied);
        }
        located(&mut actor, origin(DepthSource::SeismicityPrior));
        assert!(key(&actor).is_none_or(|k| !k.starts_with("event.depth_phases")));
        assert_eq!(
            summary(&actor),
            Some(DepthPhasesView::Unresolved {
                reason: MessageView::new("event.depth_phases_too_few")
                    .arg("count", N - 6)
                    .arg("min", 15),
            })
        );
        assert!(actor.depth.state.is_none());
        let rest = settle(&mut actor, &analysis);
        assert!(
            !rest.contains(&"depth_phases") && !rest.contains(&"locate"),
            "{rest:?}"
        );
        assert_eq!(
            current_origin(&actor).depth_source,
            DepthSource::SeismicityPrior
        );
    }

    /// A depth the arrival times resolved never runs the step: no stack,
    /// no summary, after the desk's 定位 or when the desk follows its
    /// inputs.
    #[test]
    fn a_free_depth_runs_nothing() {
        let (mut actor, _jobs, analysis, _events) = far_desk(Coda::DepthPhases);
        located(&mut actor, origin(DepthSource::Free));
        actor.follow_depth_phases();
        assert!(!kinds(&analysis).contains(&"depth_phases"));
        assert_eq!(summary(&actor), None);
        assert!(!actor.depth_step_due());
        assert!(key(&actor).is_none_or(|k| !k.starts_with("event.depth_phases")));
    }

    /// Unchanged inputs never stack twice: the desk's 定位 again finds the
    /// outcome remembered and locates at the measured depth at once; the
    /// desk following its inputs runs nothing.
    #[test]
    fn unchanged_inputs_stack_once() {
        let (mut actor, _jobs, analysis, _events) = resolved_desk();
        settle(&mut actor, &analysis);
        let measured = current_origin(&actor);
        actor.follow_depth_phases();
        assert!(kinds(&analysis).is_empty());
        located(&mut actor, origin(DepthSource::SeismicityPrior));
        let job = analysis.try_recv().expect("the location at once");
        assert!(matches!(job, AnalysisJob::Locate(_)), "stacked again");
        analyse(&mut actor, job);
        let again = current_origin(&actor);
        assert_eq!(again.depth_source, DepthSource::DepthPhases);
        assert_eq!(again.hypo.depth_km, measured.hypo.depth_km);
        assert_eq!(key(&actor).as_deref(), Some("event.depth_phases_resolved"));
        assert!(!kinds(&analysis).contains(&"depth_phases"));

        // Unresolved alike: the reason comes back without a stack.
        let (mut actor, _jobs, analysis, _events) = far_desk(Coda::Noise);
        located(&mut actor, origin(DepthSource::Conventional));
        let job = analysis.try_recv().expect("the stack");
        analyse(&mut actor, job);
        settle(&mut actor, &analysis);
        actor.follow_depth_phases();
        assert!(kinds(&analysis).is_empty(), "stacked again");
        located(&mut actor, origin(DepthSource::Conventional));
        assert_eq!(key(&actor).as_deref(), Some("event.depth_phases_too_few"));
        let rest = kinds(&analysis);
        assert!(!rest.contains(&"depth_phases"), "stacked again: {rest:?}");
    }

    /// A changed pick set stacks again, with the picks there are.
    #[test]
    fn a_changed_pick_set_stacks_again() {
        let (mut actor, _jobs, analysis, _events) = resolved_desk();
        settle(&mut actor, &analysis);
        let gone = actor
            .session
            .view()
            .picks
            .into_iter()
            .find(|p| p.nslc == "XX.S07.00.BHZ")
            .expect("S07's P");
        assert_eq!(actor.session.delete_pick(&gone.id), EditResult::Applied);
        located(&mut actor, origin(DepthSource::SeismicityPrior));
        let job = analysis.try_recv().expect("the stack");
        let AnalysisJob::DepthPhases(stack) = &job else {
            panic!("not stacked again: {}", kind(&job));
        };
        assert_eq!(stack.inputs().len(), N - 1);
        analyse(&mut actor, job);
        let job = analysis.try_recv().expect("the location");
        analyse(&mut actor, job);
        assert!(matches!(
            summary(&actor),
            Some(DepthPhasesView::Resolved { n_stations, .. }) if n_stations == N - 1
        ));
    }

    /// Records that change while the worker stacks supersede the run: it
    /// stacks once more, with them.
    #[test]
    fn records_changed_while_stacking_stack_again() {
        let (mut actor, _jobs, analysis, _events) = far_desk(Coda::DepthPhases);
        located(&mut actor, origin(DepthSource::SeismicityPrior));
        let job = analysis.try_recv().expect("the stack");
        // S03's record loses its last minute meanwhile.
        let s03 = Nslc::new("XX", "S03", "00", "BHZ");
        let piece = actor
            .read_spans(&s03, (T0 - 600.0, T0 + 1800.0), &Spans::new())
            .remove(0);
        let keep = piece.data.len() - (60.0 * RATE) as usize;
        let short = Trace::new(s03, piece.start, RATE, piece.data[..keep].to_vec());
        actor.store.remove(&short.nslc);
        let now = actor.effective_now();
        actor.store.insert_live(short, now);
        analyse(&mut actor, job);
        let job = analysis.try_recv().expect("stacked again");
        assert!(matches!(job, AnalysisJob::DepthPhases(_)));
    }

    /// The stack runs on the analysis worker's thread: while it runs the
    /// actor shows the stage and answers, and its outcome arrives as the
    /// worker's message.
    #[test]
    fn the_stack_runs_off_the_actor_thread() {
        let (mut actor, _jobs, analysis, _events) = far_desk(Coda::DepthPhases);
        actor.cfg.job_delay = Duration::from_millis(800);
        located(&mut actor, origin(DepthSource::SeismicityPrior));
        let job = analysis.try_recv().expect("the stack");
        assert!(matches!(job, AnalysisJob::DepthPhases(_)));
        let (job_tx, job_rx) = unbounded();
        let (out_tx, out_rx) = unbounded();
        let actor_thread = std::thread::current().id();
        let worker = std::thread::spawn(move || {
            let id = std::thread::current().id();
            analysis_worker(job_rx, out_tx);
            id
        });
        let sent = Instant::now();
        job_tx.send(job).expect("the worker");
        drop(job_tx);
        // Meanwhile the actor answers: the stage shows, nothing measured.
        for _ in 0..20 {
            actor.emit_event();
            let view = actor.session.view();
            assert_eq!(view.pending.as_deref(), Some(STAGE));
            assert!(
                view.origin
                    .as_ref()
                    .is_some_and(|o| o.depth_phases.is_none())
            );
        }
        assert!(matches!(actor.depth.state, Some(DepthState::Stacking(_))));
        if sent.elapsed() < Duration::from_millis(700) {
            assert!(
                out_rx.try_recv().is_err(),
                "the worker has not answered yet"
            );
        }
        for msg in out_rx.iter() {
            actor.on_msg(msg);
        }
        assert_ne!(worker.join().expect("the worker"), actor_thread);
        assert!(matches!(
            actor.depth.state,
            Some(DepthState::Locating { .. })
        ));
        assert_eq!(kinds(&analysis), ["locate"]);
    }

    /// An event whose depth is held asks its distant stations' records
    /// long enough for the step, as far as sP from 700 km after P; a free
    /// depth asks what the magnitudes need alone.
    #[test]
    fn a_held_depth_fetches_the_depth_phase_span() {
        let (mut actor, ..) = far_desk(Coda::DepthPhases);
        let receivers = |actor: &Actor| -> Spans {
            let pairs: Vec<(Nslc, Station)> = actor
                .session
                .channels()
                .iter()
                .filter_map(|n| {
                    let s = actor.stations.iter().find(|s| s.id == n.station_id())?;
                    Some((n.clone(), s.clone()))
                })
                .collect();
            actor.spans_for(pairs.iter().map(|(n, s)| (n, s)))
        };
        // Deep: no surface waves, the body waves' windows end early.
        let deep = |source| Origin {
            hypo: Hypocenter {
                depth_km: 600.0,
                ..origin(source).hypo
            },
            ..origin(source)
        };
        actor
            .session
            .set_origin(deep(DepthSource::Free), Vec::new(), false);
        let free = receivers(&actor);
        actor
            .session
            .set_origin(deep(DepthSource::SeismicityPrior), Vec::new(), false);
        let held = receivers(&actor);
        assert_eq!(free.len(), N);
        assert_eq!(held.len(), N);
        let picks = actor.session.event().picks;
        let mut longer = 0;
        for (nslc, &(t0, t1)) in &held {
            let tp = picks.iter().find(|p| &p.nslc == nslc).expect("a P").time;
            let (f0, f1) = free[nslc];
            assert!(t0 <= f0 && t1 >= f1, "{nslc}: shortened");
            assert!(t0 <= tp - 30.0 && t1 >= tp + MAX_DELAY_S + 10.0, "{nslc}");
            longer += usize::from(t1 > f1);
        }
        assert!(longer > 0, "the body waves already reached that far");
    }
}
