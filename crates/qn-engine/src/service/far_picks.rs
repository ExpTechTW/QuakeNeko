//! Distant stations' P onsets, guided by an event's origin, attached to the
//! event and located.
//!
//! An event with an origin knows when its P reaches a distant station: its
//! AK135 time. The stations of the scope at least
//! [`qn_picker::guided::MIN_DISTANCE_KM`] from the epicentre are picked by
//! the guided onset picker ([`qn_picker::pick_guided`]) round that time;
//! PhaseNet (trained on local events) reads few teleseismic onsets. After
//! 加入全球測站 its nearer stations (2° up to 1000 km) get PhaseNet's
//! strongest P within [`PHASENET_ACCEPT_S`] of their AK135 P. The origin's
//! errors shift every predicted time alike: each is moved by the guided
//! stations' common shift ([`qn_picker::common_shift`]) first.
//!
//! The steps follow one another, each on the engine's usual path: the
//! records round each predicted P load as a magnitude job's teleseismic
//! spans do (the archive, or a review desk's history service,
//! [`super::desk_spans`]), with the loading counts; the analysis worker
//! picks (`far_picking`, a count of stations); the picks join the event as
//! automatic picks pending review ([`crate::event::EventSession::add_auto_picks`]),
//! not through the associator (its tables reach 900 km); the event is
//! located as the desk's 定位 locates it, with the model last chosen there
//! ([`Actor::chain_model`]); then the magnitudes are computed, the message
//! saying how many stations read a P and in which model(s) the event was
//! located. Without any onset nothing is relocated: 加入全球測站 computes the
//! magnitudes as before, 自動挑選 keeps its own message.
//!
//! Once located, the distant stations still without a P are picked once
//! more ([`Pass::Second`], `far_repicking`): round their AK135 P from the
//! new origin, moved by the median offset of the distant P picks already
//! in hand from it ([`qn_picker::median_shift`]; without three such picks,
//! by the common shift the stations read themselves), with the same picker
//! and gates. A poor first origin moves the predicted P most at the ends of
//! the azimuths, beyond the first pass's accept window round its common
//! shift. A pick is added only at a station without a P, so none is
//! replaced or moved. When one is read the event is located once more,
//! then the magnitudes are computed, the message saying how many of the P
//! the second pass read; else they are computed after the first location.
//! There is never a third pass.
//!
//! After the last location, when the event's depth is one the arrival
//! times could not resolve and some distant station has a P, the
//! depth-phase step runs before the magnitudes
//! ([`super::depth_phases`]): the note shows while it runs, and when it
//! stacks, its own message (a measured depth, the event located once more
//! holding it, or why none was measured) is the magnitudes' note instead.
//! Too few distant stations to stack leave the note as it is.
//!
//! Two paths start it: 加入全球測站, after its stations join the scope
//! ([`Actor::on_global_fetch`]), and 自動挑選 on an event with an origin,
//! after its own result ([`Actor::far_after_autopick`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crossbeam_channel::Sender;
use qn_core::pick::DEFAULT_WEIGHT_BOUNDS;
use qn_core::traveltime::{Receiver as TtReceiver, Source as TtSource};
use qn_core::{Epoch, Hypocenter, Nslc, Phase, Pick, PickSource, Station, StationId, Trace, geo};
use qn_picker::guided::MIN_DISTANCE_KM;
use qn_picker::{
    GuidedConfig, GuidedPick, PhaseNet, ThreeComponent, common_shift, median_shift, pick_guided,
};
use qn_pipeline::magnitude::located_regionally;
use qn_pipeline::models::{ModelChoice, ResolvedModel};
use qn_velocity::{BundledModel, Role, TravelTimeModel};

use crate::event::MessageView;
use crate::global_stations::Candidate;

use super::analysis::{
    AnalysisJob, AnalysisResult, JobHeader, ModelNames, Spans, finish, load_picker, report,
    stopped, stopped_in_delay, teleseismic_vertical,
};
use super::depth_phases::Then;
use super::global_stations::{added_note, relocated_note};
use super::{Actor, Msg};

/// The progress stage while the distant stations are picked; its count is
/// stations.
pub(super) const STAGE: &str = "far_picking";
/// The progress stage of the second pass ([`Pass::Second`]); its count is
/// stations.
pub(super) const STAGE_AGAIN: &str = "far_repicking";
/// PhaseNet reads this long either side of a nearer station's predicted P,
/// s.
const PHASENET_HALF_S: f64 = 60.0;
/// PhaseNet's strongest P within this of a nearer station's predicted P is
/// kept, s.
pub(super) const PHASENET_ACCEPT_S: f64 = 20.0;

/// One station to pick: its vertical, its AK135 P, and the picker.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FarTarget {
    pub(super) nslc: Nslc,
    /// The predicted P, epoch s.
    pub(super) tp: Epoch,
    /// The guided onset picker (at least [`MIN_DISTANCE_KM`] away); else
    /// PhaseNet.
    pub(super) guided: bool,
}

impl FarTarget {
    /// The record the picker reads, round any time the common shift may
    /// move the predicted P to ([`GuidedConfig::set_span`]).
    pub(super) fn span(&self) -> (Epoch, Epoch) {
        let cfg = GuidedConfig::default();
        if self.guided {
            cfg.set_span(self.tp)
        } else {
            let half = PHASENET_HALF_S + cfg.shift_search_s;
            (self.tp - half, self.tp + half)
        }
    }
}

/// What started the picking, and what its end says.
#[derive(Clone, Debug)]
pub(super) enum FarCause {
    /// 加入全球測站 added `stations`; `missing` chosen ones gave nothing.
    Global {
        stations: Vec<Candidate>,
        missing: usize,
    },
    /// 自動挑選's result, and its message, shown again when no distant
    /// onset was read.
    AutoPick { message: Option<MessageView> },
}

impl FarCause {
    /// The channels it picks: the stations 加入全球測站 added, or the
    /// scope's.
    fn channels(&self, scope: &[Nslc]) -> Vec<Nslc> {
        match self {
            Self::Global { stations, .. } => stations.iter().map(|c| c.nslc.clone()).collect(),
            Self::AutoPick { .. } => scope.to_vec(),
        }
    }

    /// The message once the event was located: `picked` stations read a P,
    /// `again` of them in the second pass, and the models the last
    /// location used.
    fn located_note(&self, picked: usize, again: usize, models: &ModelNames) -> MessageView {
        match self {
            Self::Global { stations, missing } => {
                relocated_note(stations, *missing, picked, again, models)
            }
            Self::AutoPick { .. } => {
                let note = if again > 0 {
                    MessageView::new("event.far_picks_relocated_again").arg("again", again)
                } else {
                    MessageView::new("event.far_picks_relocated")
                };
                models.onto(note.arg("picked", picked))
            }
        }
    }
}

/// Which pass picks: one round the origin that started the picking, at
/// most one more round the origin its picks located.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Pass {
    /// Round the origin that started the picking.
    First,
    /// Round the origin the first pass's picks located, at the distant
    /// stations it left without a P: `first` stations read a P in the
    /// first pass, and that location used `models`.
    Second { first: usize, models: ModelNames },
}

impl Pass {
    /// Its progress stage.
    fn stage(&self) -> &'static str {
        match self {
            Self::First => STAGE,
            Self::Second { .. } => STAGE_AGAIN,
        }
    }
}

/// Where the steps are.
pub(super) enum FarState {
    /// The records round the predicted P are loading (the magnitude wait).
    Waiting {
        targets: Vec<FarTarget>,
        cause: FarCause,
        pass: Pass,
    },
    /// The analysis worker picks.
    Picking { cause: FarCause, pass: Pass },
    /// The event is located with `picked` new picks.
    Locating {
        cause: FarCause,
        picked: usize,
        pass: Pass,
    },
}

/// The picking job.
pub(super) struct FarPickJob {
    pub(super) head: JobHeader,
    picker: Option<Arc<PhaseNet>>,
    targets: Vec<FarTarget>,
    traces: Vec<Trace>,
    /// Its progress stage ([`Pass::stage`]).
    stage: &'static str,
    /// The predicted P's shift, s, from the P picks in hand
    /// ([`Actor::known_shift`]); `None`: the targets' common shift.
    shift: Option<f64>,
}

impl Actor {
    /// The current event's AK135 P at each of `channels` (vertical
    /// seismometers with coordinates; [`teleseismic_vertical`]): the guided
    /// picker's targets at least [`MIN_DISTANCE_KM`] from the epicentre
    /// and, with `nearer`, PhaseNet's nearer ones. None without an origin
    /// or AK135.
    pub(super) fn far_targets<'a>(
        &self,
        channels: impl IntoIterator<Item = &'a Nslc>,
        nearer: bool,
    ) -> Vec<FarTarget> {
        let Some(ak135) = self.ak135_p() else {
            return Vec::new();
        };
        let mut out: Vec<FarTarget> = Vec::new();
        for nslc in channels {
            if !teleseismic_vertical(nslc) || out.iter().any(|t| &t.nslc == nslc) {
                continue;
            }
            let Some((km, tp)) = self.located_station(&nslc.station_id(), &ak135) else {
                continue;
            };
            let guided = km >= MIN_DISTANCE_KM;
            if !guided && !nearer {
                continue;
            }
            out.push(FarTarget {
                nslc: nslc.clone(),
                tp,
                guided,
            });
        }
        out
    }

    /// The current event's finite origin and the desk's AK135, which
    /// predict each station's P. None without either.
    fn ak135_p(&self) -> Option<(Hypocenter, ResolvedModel)> {
        let event = self.session.event();
        let hypo = event.origin.as_ref().map(|o| o.hypo).filter(|h| {
            h.time.is_finite() && h.lat.is_finite() && h.lon.is_finite() && h.depth_km.is_finite()
        })?;
        let ak135 = self
            .registry
            .resolve_global(
                &ModelChoice::default(),
                BundledModel::with_role(Role::DeskGlobal),
            )
            .ok()?;
        Some((hypo, ak135))
    }

    /// Station `id`'s distance from the epicentre, km, and its AK135 P,
    /// epoch s, from [`Self::ak135_p`]. None for a station without
    /// coordinates or a P.
    fn located_station(
        &self,
        id: &StationId,
        (hypo, ak135): &(Hypocenter, ResolvedModel),
    ) -> Option<(f64, Epoch)> {
        let station: &Station = self
            .stations
            .iter()
            .find(|s| &s.id == id && s.lat.is_finite() && s.lon.is_finite())?;
        let src = TtSource {
            lat: hypo.lat,
            lon: hypo.lon,
            depth_km: hypo.depth_km,
        };
        let rcv = TtReceiver {
            id: id.to_string(),
            lat: station.lat,
            lon: station.lon,
            elev_km: station.elev_km(),
        };
        let tp = ak135
            .travel_time(Phase::P, &src, &rcv)
            .map(|t| hypo.time + t.time)
            .filter(|t| t.is_finite())?;
        Some((
            geo::distance_km(hypo.lat, hypo.lon, station.lat, station.lon),
            tp,
        ))
    }

    /// The stations with a P pick on the current event, each with its
    /// earliest P.
    fn p_picked(&self) -> BTreeMap<StationId, Epoch> {
        let mut first: BTreeMap<StationId, Epoch> = BTreeMap::new();
        for pick in self.session.event().picks {
            if pick.phase == Phase::P && pick.time.is_finite() {
                let t = first.entry(pick.nslc.station_id()).or_insert(pick.time);
                *t = t.min(pick.time);
            }
        }
        first
    }

    /// The second pass's shift: the median offset of the P picks in hand
    /// at stations at least [`MIN_DISTANCE_KM`] away from their AK135 P
    /// ([`median_shift`]), each station's earliest P. None with too few.
    fn known_shift(&self) -> Option<f64> {
        let ak135 = self.ak135_p()?;
        let offsets: Vec<f64> = self
            .p_picked()
            .into_iter()
            .filter_map(|(id, t)| {
                let (km, tp) = self.located_station(&id, &ak135)?;
                (km >= MIN_DISTANCE_KM).then_some(t - tp)
            })
            .collect();
        median_shift(&offsets, &GuidedConfig::default())
    }

    /// The second pass's targets for `cause`: its channels at least
    /// [`MIN_DISTANCE_KM`] from the new origin whose station has no P pick
    /// and whose record round the new AK135 P holds samples.
    fn second_targets(&self, cause: &FarCause) -> Vec<FarTarget> {
        let picked: BTreeSet<StationId> = self.p_picked().into_keys().collect();
        let now = self.effective_now();
        let channels = cause.channels(self.session.channels());
        self.far_targets(&channels, false)
            .into_iter()
            .filter(|t| !picked.contains(&t.nslc.station_id()))
            .filter(|t| {
                let (t0, t1) = t.span();
                self.holds(&t.nslc, t0, t1, now)
            })
            .collect()
    }

    /// Picks `targets` once their records are held: the magnitude wait
    /// loads them ([`Self::compute_magnitudes_with`]), then the analysis
    /// worker picks ([`Self::start_far_pick_job`]).
    pub(super) fn start_far_picks(&mut self, targets: Vec<FarTarget>, cause: FarCause, pass: Pass) {
        self.supersede_magnitudes();
        let spans: Spans = targets.iter().map(|t| (t.nslc.clone(), t.span())).collect();
        self.far = Some(FarState::Waiting {
            targets,
            cause,
            pass,
        });
        self.compute_magnitudes_with(spans);
    }

    /// The records have loaded: the analysis worker picks, the second pass
    /// round the shift of the P picks in hand ([`Self::known_shift`]).
    pub(super) fn start_far_pick_job(
        &mut self,
        targets: Vec<FarTarget>,
        cause: FarCause,
        pass: Pass,
        missing: Vec<Nslc>,
    ) {
        let traces: Vec<Trace> = targets
            .iter()
            .flat_map(|t| self.read_spans(&t.nslc, t.span(), &Spans::new()))
            .collect();
        let total = u32::try_from(targets.len()).unwrap_or(u32::MAX);
        let stage = pass.stage();
        let shift = match pass {
            Pass::First => None,
            Pass::Second { .. } => self.known_shift(),
        };
        self.far = Some(FarState::Picking { cause, pass });
        self.session.mark_pending(stage);
        self.update_progress(stage, 0, total);
        let job = AnalysisJob::FarPick(FarPickJob {
            head: self.next_job(),
            picker: self.phasenet.clone(),
            targets,
            traces,
            stage,
            shift,
        });
        self.launch(missing, job);
    }

    /// The picking ended on event `target` with `picks`: they join it and
    /// it is located. Without any nothing is relocated: after the first
    /// pass ([`Self::no_far_onsets`]), or with the event changed, as
    /// before the picking; after the second, the magnitudes are computed
    /// as the first location left the event; with the event changed,
    /// nothing more.
    pub(super) fn on_far_picks(&mut self, target: &str, picks: Vec<Pick>) {
        let Some(FarState::Picking { cause, pass }) = self.far.take() else {
            return;
        };
        self.session.stop_running();
        let current = target == self.session.current_id();
        let added = if current {
            self.session.add_auto_picks(target, picks)
        } else {
            0
        };
        if added == 0 {
            match pass {
                Pass::First => self.no_far_onsets(cause),
                Pass::Second { first, models } if current => {
                    let note = cause.located_note(first, 0, &models);
                    self.far_finish(note);
                }
                Pass::Second { .. } => self.emit_event(),
            }
            return;
        }
        self.viewports.note_event();
        self.emit_event();
        self.emit_frames();
        self.far = Some(FarState::Locating {
            cause,
            picked: added,
            pass,
        });
        // From the event's start, else the origin that predicted the P.
        let start = self
            .session
            .start()
            .or_else(|| self.session.event().origin.map(|o| o.hypo));
        let (model, terms) = self.chain_model();
        self.locate_from(model, terms, start);
        if self.active.is_none() {
            // The locate was refused; its reason is the message.
            self.far = None;
        }
    }

    /// No distant onset was read: 加入全球測站 computes the magnitudes as
    /// it did before picking; 自動挑選's message comes back.
    fn no_far_onsets(&mut self, cause: FarCause) {
        match cause {
            FarCause::Global { stations, missing } => {
                self.compute_magnitudes_noting(added_note(&stations, missing));
            }
            FarCause::AutoPick { message } => {
                if let Some(message) = message {
                    self.session.note(message);
                }
                self.emit_event();
            }
        }
    }

    /// The event was located with the distant picks, in `models` (the
    /// models the solution used). After the first pass, the distant
    /// stations it left without a P are picked round the new origin
    /// ([`Pass::Second`]), the message saying what the first pass read
    /// meanwhile; once there are none to pick, or after the second pass,
    /// the magnitudes are computed, the message saying what was picked and
    /// where it was located. `false` when no picking led to this location.
    pub(super) fn far_located(&mut self, models: &ModelNames) -> bool {
        let Some(FarState::Locating {
            cause,
            picked,
            pass,
        }) = self.far.take()
        else {
            return false;
        };
        self.session.stop_running();
        let (first, again) = match pass {
            Pass::First => {
                let targets = self.second_targets(&cause);
                if !targets.is_empty() {
                    log::info!(
                        "far picks: {} distant stations without a P picked again",
                        targets.len()
                    );
                    self.session.note(cause.located_note(picked, 0, models));
                    let pass = Pass::Second {
                        first: picked,
                        models: models.clone(),
                    };
                    self.start_far_picks(targets, cause, pass);
                    return true;
                }
                (picked, 0)
            }
            Pass::Second { first, .. } => (first, picked),
        };
        let note = cause.located_note(first + again, again, models);
        self.far_finish(note);
        true
    }

    /// The chain is located for the last time, `note` saying how: the
    /// depth-phase step when it is due ([`super::depth_phases`]; `note`
    /// shows while it runs, and the magnitudes follow it with its message,
    /// or with `note` when it stacked nothing), else the magnitudes noting
    /// `note`.
    fn far_finish(&mut self, note: MessageView) {
        if self.depth_step_due() {
            self.session.note(note.clone());
            self.emit_event();
            self.start_depth_phases(Then::Magnitudes(note));
        } else {
            self.compute_magnitudes_noting(note);
        }
    }

    /// After 自動挑選 on an event with an origin: its scope stations at
    /// least [`MIN_DISTANCE_KM`] away are picked round their AK135 P,
    /// their P lying beyond the picked window.
    pub(super) fn far_after_autopick(&mut self) {
        let channels = self.session.channels().to_vec();
        let targets = self.far_targets(&channels, false);
        if targets.is_empty() {
            return;
        }
        let message = self.session.message().cloned();
        self.start_far_picks(targets, FarCause::AutoPick { message }, Pass::First);
    }

    /// The model the desk's 定位 last located in (its name and station
    /// terms); before any, the bundled regional model the event's origin
    /// was located in; else the catalogue's default.
    pub(super) fn chain_model(&self) -> (String, bool) {
        if let Some(last) = &self.last_locate {
            return last.clone();
        }
        let event = self.session.event();
        match event.origin.as_ref().and_then(located_regionally) {
            Some(model) => (
                model.id().to_string(),
                event
                    .origin
                    .as_ref()
                    .is_some_and(|o| o.velocity_model.ends_with(qn_velocity::terms::NAME_SUFFIX)),
            ),
            None => (String::new(), false),
        }
    }
}

/// Picks the job's targets: the guided onset picker, or PhaseNet's
/// strongest P near the predicted time (the picker loaded when needed),
/// every predicted time moved by the job's shift, else by the guided
/// stations' common shift.
pub(super) fn run_far_pick_job(job: FarPickJob, tx: &Sender<Msg>) {
    let head = &job.head;
    if stopped_in_delay(tx, head) {
        return;
    }
    let picker = if job.targets.iter().all(|t| t.guided) {
        None
    } else if let Some(picker) = job.picker {
        Some(picker)
    } else {
        report(tx, head.id, "model", 0, 0);
        match load_picker() {
            Ok(picker) => {
                let _ = tx.send(Msg::PickerReady {
                    picker: Arc::clone(&picker),
                });
                Some(picker)
            }
            Err(message) => {
                log::warn!(
                    "far picks: no PhaseNet ({}); nearer stations left",
                    message.key
                );
                None
            }
        }
    };
    let total = u32::try_from(job.targets.len()).unwrap_or(u32::MAX);
    let stage = job.stage;
    report(tx, head.id, stage, 0, total);
    let cfg = GuidedConfig::default();
    let guided: Vec<(&Trace, Epoch)> = job
        .targets
        .iter()
        .filter(|t| t.guided)
        .filter_map(|t| record_of(&job.traces, t).map(|z| (z, t.tp)))
        .collect();
    let shift = job
        .shift
        .or_else(|| common_shift(&guided, &cfg))
        .unwrap_or(0.0);
    log::info!(
        "far picks ({stage}): {} guided stations, predicted P shifted {shift:+.1} s",
        guided.len()
    );
    let mut picks = Vec::new();
    for (i, target) in job.targets.iter().enumerate() {
        if stopped(tx, head) {
            return;
        }
        let tp = target.tp + shift;
        let pick = record_of(&job.traces, target).and_then(|z| {
            if target.guided {
                guided_pick(z, target, tp, &cfg)
            } else {
                picker
                    .as_deref()
                    .and_then(|p| phasenet_pick(p, z, target, tp))
            }
        });
        picks.extend(pick);
        report(
            tx,
            head.id,
            stage,
            u32::try_from(i + 1).unwrap_or(u32::MAX),
            total,
        );
    }
    if stopped(tx, head) {
        return;
    }
    finish(tx, head.id, AnalysisResult::FarPick(picks));
}

/// `target`'s record round its predicted P: the longest piece holding it.
fn record_of<'a>(traces: &'a [Trace], target: &FarTarget) -> Option<&'a Trace> {
    traces
        .iter()
        .filter(|t| t.nslc == target.nslc && t.start <= target.tp && t.end_exclusive() > target.tp)
        .max_by_key(|t| t.data.len())
}

/// The guided onset of `z` round `tp` (`target`'s predicted P, shifted),
/// as an automatic pick: weight from its SNR, its uncertainty that
/// weight's bound.
fn guided_pick(z: &Trace, target: &FarTarget, tp: Epoch, cfg: &GuidedConfig) -> Option<Pick> {
    match pick_guided(z, tp, cfg) {
        Ok(found) => Some(Pick {
            nslc: target.nslc.clone(),
            phase: Phase::P,
            time: found.time,
            uncertainty: DEFAULT_WEIGHT_BOUNDS[usize::from(found.weight.min(3))],
            weight: found.weight,
            polarity: GuidedPick::POLARITY,
            onset: GuidedPick::ONSET,
            source: PickSource::Ml(PhaseNet::MODEL_NAME.into()),
            probability: None,
            snr: Some(found.snr as f32),
        }),
        Err(miss) => {
            log::debug!("far picks: {} {miss:?}", target.nslc);
            None
        }
    }
}

/// PhaseNet's most probable P within [`PHASENET_ACCEPT_S`] of `tp`
/// (`target`'s predicted P, shifted), on `z` alone (Z copied into the
/// horizontals) over [`PHASENET_HALF_S`] either side. The picker's
/// thresholds and gates are the auto-pick's (recall first); a record the
/// waveform QC finds dead or clipped is not picked, as the auto-pick leaves
/// such a channel out ([`qn_pipeline::qc::QcIssue::excludes_picks`]), and
/// the desk's locate weighs and gates what is picked.
fn phasenet_pick(picker: &PhaseNet, z: &Trace, target: &FarTarget, tp: Epoch) -> Option<Pick> {
    let record = z.slice(tp - PHASENET_HALF_S, tp + PHASENET_HALF_S)?;
    if qn_pipeline::qc::check_trace_qc(&record).is_some_and(|issue| issue.excludes_picks()) {
        log::debug!("far picks: {} QC excluded", target.nslc);
        return None;
    }
    let out = picker.run(&ThreeComponent::vertical_only(record)).ok()?;
    out.picks
        .into_iter()
        .filter(|p| p.phase == Phase::P && (p.time - tp).abs() <= PHASENET_ACCEPT_S)
        .max_by(|a, b| {
            a.probability
                .unwrap_or(0.0)
                .total_cmp(&b.probability.unwrap_or(0.0))
        })
        .map(|p| Pick {
            nslc: target.nslc.clone(),
            ..p
        })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crossbeam_channel::Receiver;
    use qn_core::Hypocenter;

    use super::*;
    use crate::event::{AutoOutcome, AutoSummary};
    use crate::service::analysis::AnalysisJob;
    use crate::service::global_stations::tests::{
        Desk, Listing, O, analyse, desk, hypo, key, listing, measuring, message, nacb, service,
        service_with, stages, work,
    };
    use crate::service::jobs::Job;

    /// Samples a second of the synthetic records.
    const RATE: f64 = 20.0;

    /// The desk's AK135.
    fn ak135(actor: &Actor) -> qn_pipeline::models::ResolvedModel {
        actor
            .registry
            .resolve_global(
                &ModelChoice::default(),
                BundledModel::with_role(Role::DeskGlobal),
            )
            .expect("AK135")
    }

    /// The AK135 P at (`lat`, `lon`) from [`hypo`], epoch s.
    fn p_at(model: &dyn TravelTimeModel, lat: f64, lon: f64) -> Epoch {
        let h = hypo();
        let src = TtSource {
            lat: h.lat,
            lon: h.lon,
            depth_km: h.depth_km,
        };
        let rcv = TtReceiver {
            id: "X".into(),
            lat,
            lon,
            elev_km: 0.1,
        };
        h.time + model.travel_time(Phase::P, &src, &rcv).expect("a P").time
    }

    /// Each listed station's AK135 P.
    fn listed_p(model: &dyn TravelTimeModel) -> BTreeMap<String, Epoch> {
        listing()
            .lines()
            .skip(1)
            .map(|row| {
                let f: Vec<&str> = row.split('|').collect();
                let (lat, lon) = (f[4].parse().unwrap(), f[5].parse().unwrap());
                (f[1].to_string(), p_at(model, lat, lon))
            })
            .collect()
    }

    /// Uniform noise in [-1, 1), the same for the same sample.
    fn noise(i: i64, seed: u64) -> f64 {
        let mut x = (i as u64) ^ seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        x ^= x >> 33;
        x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        x ^= x >> 33;
        x = x.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
        x ^= x >> 33;
        (x >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }

    /// A station's record at [`RATE`]: noise, and from its P in `p` a 1 Hz
    /// wave 20 times stronger rising over a quarter second.
    fn onset_record(p: BTreeMap<String, Epoch>) -> crate::service::global_stations::tests::Record {
        Arc::new(move |nslc: &Nslc, t0: Epoch, t1: Epoch| {
            let tp = p.get(nslc.sta.as_str()).copied().unwrap_or(f64::INFINITY);
            let first = (t0 * RATE).ceil() as i64;
            let n = ((t1 - t0) * RATE).ceil() as i64;
            let seed = nslc.sta.bytes().fold(7u64, |h, b| h * 31 + u64::from(b));
            let data = (first..first + n)
                .map(|i| {
                    let t = i as f64 / RATE;
                    let wave = if t >= tp {
                        let ramp = ((t - tp) / 0.25).min(1.0);
                        20.0 * ramp * (std::f64::consts::TAU * (t - tp)).sin()
                    } else {
                        0.0
                    };
                    (noise(i, seed) + wave) as f32
                })
                .collect();
            Trace::new(nslc.clone(), first as f64 / RATE, RATE, data)
        })
    }

    /// Hands every archive job sent to the actor.
    fn drain(actor: &mut Actor, jobs: &Receiver<Job>) {
        while let Ok(job) = jobs.try_recv() {
            work(actor, job);
        }
    }

    /// The desk with TW.NACB's P at its AK135 time and the loopback
    /// service answering with `record`.
    fn onset_desk(record: Option<crate::service::global_stations::tests::Record>) -> Desk {
        let (mut actor, jobs, analysis, events) = desk(None, true);
        let model = ak135(&actor);
        let url = match record {
            Some(record) => service_with(Listing::Stations, record).0,
            None => service(Listing::Stations).0,
        };
        actor.history_fdsn = Some(url);
        let tp = p_at(&model, 24.1738, 121.5947);
        assert_eq!(
            actor.session.place(nacb(), Phase::P, tp),
            crate::event::EditResult::Applied
        );
        (actor, jobs, analysis, events)
    }

    /// Where a network to the west alone locates the event: 1.5° east,
    /// 33 km deep, 19 s early; every predicted P is 7–27 s early.
    fn poor() -> Hypocenter {
        Hypocenter {
            time: hypo().time - 19.0,
            lon: hypo().lon + 1.5,
            depth_km: 33.0,
            ..hypo()
        }
    }

    /// Each listed station's onset at its AK135 P from [`hypo`], but those
    /// in `quiet`, which record noise alone.
    fn onsets(quiet: &[&str]) -> BTreeMap<String, Epoch> {
        let (actor, ..) = desk(None, true);
        let mut p = listed_p(&ak135(&actor));
        p.retain(|sta, _| !quiet.contains(&sta.as_str()));
        p
    }

    /// The automatic picks the guided picker made.
    fn guided_picks(actor: &Actor) -> Vec<Pick> {
        actor
            .session
            .event()
            .picks
            .into_iter()
            .filter(|p| p.source == PickSource::Ml(PhaseNet::MODEL_NAME.into()))
            .collect()
    }

    /// The picks as the desk lists them, each with its id.
    fn pick_rows(actor: &Actor) -> Vec<crate::event::PickItem> {
        actor.session.view().picks
    }

    /// 加入全球測站 on a desk whose stations record a teleseismic P at its
    /// AK135 time: the guided picker reads each added station's onset
    /// where it starts, the picks join the event as automatic picks, the
    /// event is located with them (every arrival weighted, the global
    /// candidate in its place) and the magnitudes are computed, the
    /// message saying what was added, how many stations read a P and in
    /// which model the event was located. Every distant station has a P:
    /// there is no second pass.
    #[test]
    fn added_stations_are_picked_and_the_event_relocated_then_measured() {
        add_and_relocate(hypo(), &[], 12, None);
    }

    /// The same guided by a poor origin ([`poor`]). The common shift moves
    /// the predicted P, and the onsets within the accept window of the
    /// shifted times (all but the two stations at the far end of the
    /// azimuths, whose offsets differ most from the median) are read where
    /// they start; the event is located with them. The second pass picks
    /// those two round the new origin's AK135 P, reads both, and the event
    /// is located once more, where it is.
    #[test]
    fn a_poor_origin_still_guides_the_picks() {
        add_and_relocate(poor(), &[], 10, Some((2, 2)));
    }

    /// A station whose record holds no onset (IU.S03): the first pass reads
    /// the other eleven; the second picks IU.S03 round the new origin and
    /// reads nothing, so the event is not located again and the magnitudes
    /// follow the first location, with its note.
    #[test]
    fn a_second_pass_without_an_onset_does_not_relocate() {
        add_and_relocate(hypo(), &["S03"], 11, Some((1, 0)));
    }

    /// The poor origin and a station without an onset: the second pass
    /// reads the two the first left and the event is located once more;
    /// IU.S03 stays without a P, and no third pass picks it again.
    #[test]
    fn there_is_one_second_pass_at_most() {
        add_and_relocate(poor(), &["S03"], 9, Some((3, 2)));
    }

    /// 加入全球測站 on [`onset_desk`] with its event located at `guide`, the
    /// stations in `quiet` without an onset: the first pass reads a P at
    /// `first` of the 12 added stations; `second`, the second pass's
    /// targets and the P it reads.
    fn add_and_relocate(
        guide: Hypocenter,
        quiet: &[&str],
        first: usize,
        second: Option<(usize, usize)>,
    ) {
        let p = onsets(quiet);
        let (mut actor, jobs, analysis, events) = onset_desk(Some(onset_record(p.clone())));
        actor.session.set_origin(
            qn_core::Origin {
                hypo: guide,
                velocity_model: "AK135".into(),
                ..qn_core::Origin::default()
            },
            Vec::new(),
            false,
        );
        actor.add_global_stations();
        drain(&mut actor, &jobs);
        assert_eq!(actor.session.view().pending.as_deref(), Some(STAGE));
        let job = analysis.try_recv().expect("the far picking");
        let AnalysisJob::FarPick(far) = &job else {
            panic!("not the far picking");
        };
        assert_eq!(far.targets.len(), 12);
        assert!(far.targets.iter().all(|t| t.guided));
        assert_eq!((far.stage, far.shift), (STAGE, None));
        analyse(&mut actor, job);

        let auto = guided_picks(&actor);
        assert_eq!(auto.len(), first, "{auto:?}");
        assert_eq!(actor.session.view().pending.as_deref(), Some("locating"));
        let locate = analysis.try_recv().expect("the location");
        assert!(matches!(locate, AnalysisJob::Locate(_)));
        analyse(&mut actor, locate);

        let again = second.map_or(0, |(targets, again)| {
            drain(&mut actor, &jobs);
            assert_eq!(actor.session.view().pending.as_deref(), Some(STAGE_AGAIN));
            let job = analysis.try_recv().expect("the second pass");
            let AnalysisJob::FarPick(far) = &job else {
                panic!("not the second pass");
            };
            assert_eq!(far.stage, STAGE_AGAIN);
            assert_eq!(far.targets.len(), targets, "{:?}", far.targets);
            let picked: BTreeSet<StationId> = actor.p_picked().into_keys().collect();
            for target in &far.targets {
                assert!(target.guided);
                assert!(
                    !picked.contains(&target.nslc.station_id()),
                    "{}",
                    target.nslc
                );
            }
            // The first location's origin predicts the P the picks hold.
            let shift = far.shift.expect("the shift of the picks in hand");
            assert!(shift.abs() < 2.0, "{shift}");
            let before = pick_rows(&actor);
            analyse(&mut actor, job);
            let after = pick_rows(&actor);
            assert_eq!(after.len(), before.len() + again);
            for row in &before {
                assert!(after.contains(row), "{row:?} replaced or moved");
            }
            if again > 0 {
                assert_eq!(actor.session.view().pending.as_deref(), Some("locating"));
                let locate = analysis.try_recv().expect("the second location");
                assert!(matches!(locate, AnalysisJob::Locate(_)));
                analyse(&mut actor, locate);
            }
            again
        });
        let picked = first + again;
        for pick in guided_picks(&actor) {
            let tp = p[pick.nslc.sta.as_str()];
            assert_eq!(pick.phase, Phase::P);
            // An AIC onset on a 0.5–2 Hz band, placed to a few tenths.
            assert!(
                (pick.time - tp).abs() <= 0.4,
                "{} {}",
                pick.nslc,
                pick.time - tp
            );
            assert!(pick.snr.is_some_and(|s| s >= 20.0), "{:?}", pick.snr);
            assert_eq!(pick.weight, 1);
        }
        assert_eq!(guided_picks(&actor).len(), picked);

        let origin = actor.session.event().origin.expect("the new origin");
        let h = hypo();
        let km = geo::distance_km(h.lat, h.lon, origin.hypo.lat, origin.hypo.lon);
        assert!(km < 30.0, "{km} km off");
        // No distance taper: every P counts, the distant ones too.
        let used: Vec<&qn_core::Arrival> = origin
            .arrivals
            .iter()
            .filter(|a| a.used && a.weight > 0.0)
            .collect();
        assert_eq!(used.len(), picked + 1, "{:?}", origin.arrivals);
        // The note the magnitudes show again when they succeed: the
        // message says so while their records load, and the job holds it
        // once it starts (at once when the records for the new origin, at
        // its held depth, are in hand already).
        let note = message(&actor).expect("the note");
        if let Some(held) = &actor.magnitude_note {
            assert_eq!(held, &note);
        }
        if again > 0 {
            assert_eq!(note.key, "event.global_stations_relocated_missing_again");
            assert_eq!(note.args["again"], again.to_string());
        } else {
            assert_eq!(note.key, "event.global_stations_relocated_missing");
            assert!(!note.args.contains_key("again"));
        }
        assert_eq!(note.args["count"], "12");
        assert_eq!(note.args["missing"], "1");
        assert_eq!(note.args["picked"], picked.to_string());
        assert_eq!(note.args["model"], origin.velocity_model);
        drain(&mut actor, &jobs);
        assert_eq!(measuring(&actor).as_deref(), Some("magnitudes"));
        // The magnitudes, not a third pass.
        assert!(matches!(
            analysis.try_recv(),
            Ok(AnalysisJob::Magnitudes(_))
        ));
        assert!(actor.far.is_none());
        let shown = stages(&events);
        let mut want = vec!["far_picking", "locating"];
        if second.is_some() {
            want.push(STAGE_AGAIN);
        }
        want.push("magnitudes");
        let mut at = 0;
        for stage in want {
            let found = shown[at..].iter().position(|s| s == stage);
            assert!(found.is_some(), "{stage} not after {at}: {shown:?}");
            at += found.unwrap_or(0) + 1;
        }
        assert_eq!(
            shown.iter().filter(|s| *s == STAGE_AGAIN).count(),
            usize::from(second.is_some()),
            "{shown:?}"
        );
    }

    /// A review desk holding, besides TW.NACB, every listed global
    /// station's record (at [`RATE`], its onset at its time in `p`), all of
    /// them in the scope, the event located at `guide`; no history service
    /// to fetch from.
    fn held_desk(p: BTreeMap<String, Epoch>, guide: Hypocenter) -> Desk {
        let (mut actor, jobs, analysis, events) = onset_desk(None);
        actor.history_fdsn = None;
        let record = onset_record(p);
        let held = (O - 60.0, O + 900.0);
        let mut traces = Vec::new();
        let mut stations = Vec::new();
        let mut channels = actor.session.channels().to_vec();
        for row in listing().lines().skip(1) {
            let f: Vec<&str> = row.split('|').collect();
            if f[0] == "XX" || f[1] == "NEAR" {
                continue;
            }
            let nslc = Nslc::new(f[0], f[1], f[2], f[3]);
            traces.push(record(&nslc, held.0, held.1));
            stations.push(Station::new(
                f[0],
                f[1],
                f[4].parse().unwrap(),
                f[5].parse().unwrap(),
                f[6].parse().unwrap(),
            ));
            if !channels.contains(&nslc) {
                channels.push(nslc);
            }
        }
        actor.take_fetched(traces, stations, (O - 600.0, O + 4000.0), true);
        let scope = actor.session.scope().cloned().expect("the scope");
        actor
            .session
            .set_scope(Some(crate::event::Scope { channels, ..scope }));
        actor.sync_scope();
        actor.session.set_origin(
            qn_core::Origin {
                hypo: guide,
                velocity_model: "AK135".into(),
                ..qn_core::Origin::default()
            },
            Vec::new(),
            false,
        );
        (actor, jobs, analysis, events)
    }

    /// 自動挑選's result on the desk: its far picking starts.
    fn autopick_done(actor: &mut Actor) {
        actor.active = None;
        actor.session.mark_pending("picking");
        let outcome = AutoOutcome {
            workspace: actor.session.workspace().clone(),
            summary: AutoSummary::default(),
        };
        let id = actor.next_job().id;
        actor.active = Some(crate::service::analysis::ActiveJob::for_test(id));
        actor.on_analysis_done(id, AnalysisResult::Pick(Ok(outcome)));
    }

    /// 自動挑選 on [`held_desk`] guided by the poor origin, through the
    /// first pass and its location: returns the desk, the number of P the
    /// first pass read, and the second pass's job, sent.
    fn autopick_to_second_pass() -> (Desk, usize, AnalysisJob) {
        let (mut actor, jobs, analysis, events) = held_desk(onsets(&[]), poor());
        autopick_done(&mut actor);
        assert_eq!(actor.session.view().pending.as_deref(), Some(STAGE));
        let job = analysis.try_recv().expect("the far picking");
        analyse(&mut actor, job);
        let first = guided_picks(&actor).len();
        let locate = analysis.try_recv().expect("the location");
        assert!(matches!(locate, AnalysisJob::Locate(_)));
        analyse(&mut actor, locate);
        assert_eq!(actor.session.view().pending.as_deref(), Some(STAGE_AGAIN));
        let job = analysis.try_recv().expect("the second pass");
        assert!(actor.active.is_some());
        ((actor, jobs, analysis, events), first, job)
    }

    /// 自動挑選's far path picks again too: the poor origin leaves some
    /// distant stations without a P; the second pass reads them round the
    /// new origin, the event is located once more and the magnitudes
    /// follow, the message saying how many P the second pass read.
    #[test]
    fn auto_pick_picks_the_distant_stations_again_round_the_new_origin() {
        let ((mut actor, jobs, analysis, events), first, job) = autopick_to_second_pass();
        let AnalysisJob::FarPick(far) = &job else {
            panic!("not the second pass");
        };
        let targets = far.targets.len();
        assert!(targets > 0 && first + targets == 14, "{first} + {targets}");
        analyse(&mut actor, job);
        let again = guided_picks(&actor).len() - first;
        assert_eq!(again, targets);
        let locate = analysis.try_recv().expect("the second location");
        assert!(matches!(locate, AnalysisJob::Locate(_)));
        analyse(&mut actor, locate);
        // The note says how many P the second pass read.
        let note = message(&actor).expect("the note");
        assert_eq!(note.key, "event.far_picks_relocated_again");
        assert_eq!(note.args["picked"], (first + again).to_string());
        assert_eq!(note.args["again"], again.to_string());
        // The depth is held: with the 14 distant P and TW.NACB's, 15
        // stations, the depth-phase step stacks their records (held
        // already) before the magnitudes, which start with its message.
        assert_eq!(
            actor.session.view().pending.as_deref(),
            Some("depth_phases")
        );
        let stack = analysis.try_recv().expect("the depth-phase stack");
        let AnalysisJob::DepthPhases(depth) = &stack else {
            panic!("not the depth-phase stack");
        };
        assert_eq!(depth.inputs().len(), 15);
        analyse(&mut actor, stack);
        // Few of the records pass the stack's checks (a record over the
        // whole span at a rate it can use, a P above the noise): too few
        // stations.
        let note = message(&actor).expect("the depth-phase note");
        assert_eq!(note.key, "event.depth_phases_too_few", "{note:?}");
        assert_eq!(note.args["min"], "15");
        let usable: usize = note.args["count"].parse().expect("a count");
        assert!(usable < 15, "{usable}");
        drain(&mut actor, &jobs);
        assert!(matches!(
            analysis.try_recv(),
            Ok(AnalysisJob::Magnitudes(_))
        ));
        let shown = stages(&events);
        assert!(shown.iter().any(|s| s == STAGE_AGAIN), "{shown:?}");
        assert!(shown.iter().any(|s| s == "depth_phases"), "{shown:?}");
    }

    /// Cancelled during the second pass: nothing is added or relocated, no
    /// magnitudes run, the message says it was cancelled.
    #[test]
    fn cancelling_the_second_pass_drops_it() {
        let ((mut actor, _jobs, analysis, _events), _, job) = autopick_to_second_pass();
        let before = pick_rows(&actor);
        let origin = actor.session.event().origin;
        actor.cancel_requested();
        analyse(&mut actor, job);
        assert!(actor.far.is_none());
        assert_eq!(key(&actor).as_deref(), Some("event.cancelled"));
        assert!(!actor.session.is_busy());
        assert!(analysis.try_recv().is_err(), "nothing more runs");
        assert_eq!(pick_rows(&actor), before);
        assert_eq!(actor.session.event().origin, origin);
    }

    /// Another event made current during the second pass drops it: its
    /// result is ignored, the first event keeps its picks and origin and
    /// nothing more runs.
    #[test]
    fn another_event_drops_the_second_pass() {
        let ((mut actor, _jobs, analysis, _events), _, job) = autopick_to_second_pass();
        let id = actor.session.current_id().to_string();
        let before = actor
            .session
            .workspace()
            .core_event(&id)
            .expect("the event");
        actor.new_event();
        assert!(actor.far.is_none());
        analyse(&mut actor, job);
        assert!(actor.far.is_none());
        assert!(analysis.try_recv().is_err(), "nothing more runs");
        let after = actor
            .session
            .workspace()
            .core_event(&id)
            .expect("the event");
        assert_eq!(after.picks, before.picks);
        assert_eq!(after.origin, before.origin);
        assert!(actor.session.event().picks.is_empty());
    }

    /// 自動挑選 on an event with an origin: its scope stations at least
    /// 1000 km away (TW.NACB, about 3200 km from the Hokkaido origin) are
    /// picked round their AK135 P after its result. A record without an
    /// onset gives nothing: nothing is relocated and 自動挑選's message
    /// comes back.
    #[test]
    fn auto_pick_on_a_located_event_picks_its_distant_stations() {
        let (mut actor, _jobs, analysis, events) = onset_desk(None);
        autopick_done(&mut actor);
        assert_eq!(actor.session.view().pending.as_deref(), Some(STAGE));
        let job = analysis.try_recv().expect("the far picking");
        let AnalysisJob::FarPick(far) = &job else {
            panic!("not the far picking");
        };
        let targets: Vec<&Nslc> = far.targets.iter().map(|t| &t.nslc).collect();
        assert_eq!(targets, [&nacb()]);
        analyse(&mut actor, job);
        assert_eq!(key(&actor).as_deref(), Some("event.no_earthquake"));
        assert!(actor.session.view().pending.is_none());
        assert!(analysis.try_recv().is_err(), "nothing relocated");
        assert!(stages(&events).iter().any(|s| s == STAGE));
    }

    /// A station under 1000 km: PhaseNet picks the clear onset at its
    /// predicted P in seeded noise, and nothing once the record is pinned
    /// at its rails (the QC's clipped, which the auto-pick leaves out too).
    #[test]
    fn a_near_station_is_picked_unless_its_record_is_clipped() {
        let picker = load_picker().expect("the model");
        let tp = 1_800_000_000.0;
        let (rate, start) = (100.0, tp - 90.0);
        let mut seed = 0x5eed_u64;
        let mut noise = || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * 60.0
        };
        let data: Vec<f32> = (0..(180.0 * rate) as usize)
            .map(|i| {
                let t = start + i as f64 / rate;
                let onset = if t >= tp {
                    let dt = t - tp;
                    1500.0 * (-dt / 1.5).exp() * (std::f64::consts::TAU * 5.0 * dt).sin()
                } else {
                    0.0
                };
                (noise() + onset) as f32
            })
            .collect();
        let nslc = Nslc::new("XX", "NEAR", "", "BHZ");
        let z = Trace::new(nslc.clone(), start, rate, data);
        let target = FarTarget {
            nslc,
            tp,
            guided: false,
        };
        let pick = phasenet_pick(&picker, &z, &target, tp).expect("a pick");
        assert!((pick.time - tp).abs() < 0.5, "{pick:?}");
        let mut clipped = z.clone();
        for v in clipped.data.iter_mut() {
            *v = (*v * 20.0).clamp(-300.0, 300.0);
        }
        let record = clipped.slice(tp - PHASENET_HALF_S, tp + PHASENET_HALF_S);
        assert_eq!(
            record.as_ref().and_then(qn_pipeline::qc::check_trace_qc),
            Some(qn_pipeline::qc::QcIssue::Clipped)
        );
        assert!(phasenet_pick(&picker, &clipped, &target, tp).is_none());
    }

    /// An event without an origin, or a scope without distant stations,
    /// has nothing to pick.
    #[test]
    fn nothing_to_pick_without_an_origin_or_distant_stations() {
        let (actor, ..) = desk(None, false);
        assert!(actor.far_targets(&[nacb()], true).is_empty());
        let (mut actor, ..) = desk(None, true);
        assert_eq!(actor.far_targets(&[nacb()], false).len(), 1);
        actor.session.set_origin(
            qn_core::Origin {
                hypo: Hypocenter {
                    lat: 24.0,
                    lon: 121.0,
                    ..hypo()
                },
                velocity_model: "AK135".into(),
                ..qn_core::Origin::default()
            },
            Vec::new(),
            false,
        );
        assert!(actor.far_targets(&[nacb()], false).is_empty());
        let near = actor.far_targets(&[nacb()], true);
        assert_eq!(near.len(), 1);
        assert!(!near[0].guided);
        let half = PHASENET_HALF_S + GuidedConfig::default().shift_search_s;
        assert_eq!(near[0].span(), (near[0].tp - half, near[0].tp + half));
    }
}
