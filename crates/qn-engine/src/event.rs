//! The one event: Monitor or Analyze, its picks, and what each action still needs.
//!
//! Analyze freezes a window into an empty event. Pick edits are undoable
//! snapshots of the pick list (200 steps). Automatic picks are kept only when
//! association finds an event; the grid hypocentre is the next location's start.

use std::collections::BTreeMap;

use qn_core::{
    Epoch, Event, Hypocenter, Magnitude, Nslc, Origin, Phase, Pick, PickSource, Polarity, StationId,
};
use serde::Serialize;

use crate::store::{Coverage, CoverageSpan};

const UNDO_DEPTH: usize = 200;
const RMS_UNRELIABLE_S: f64 = 3.0;

/// Which picker [`crate::EngineCommand::AutoPick`] runs. PhaseNet is the default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PickMethod {
    StaLta,
    #[default]
    PhaseNet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Monitor,
    Analyze,
}

#[derive(Clone, Debug, Default)]
struct Undo {
    undo: Vec<Vec<Pick>>,
    redo: Vec<Vec<Pick>>,
}

impl Undo {
    fn record(&mut self, before: Vec<Pick>) {
        self.undo.push(before);
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn undo(&mut self, current: Vec<Pick>) -> Option<Vec<Pick>> {
        let prev = self.undo.pop()?;
        self.redo.push(current);
        Some(prev)
    }

    fn redo(&mut self, current: Vec<Pick>) -> Option<Vec<Pick>> {
        let next = self.redo.pop()?;
        self.undo.push(current);
        Some(next)
    }

    fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

/// What an edit did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditResult {
    Applied,
    /// Monitor has no event to edit.
    NotAnalyzing,
    /// The station and phase are not in the event.
    Missing,
}

/// Whether the analyze window can be picked yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowData {
    /// Archive requests are still outstanding, or the channels are not classified.
    Loading,
    /// Every channel has settled and none of them hold samples.
    Missing(Vec<Nslc>),
    /// At least one channel holds samples. `missing` settled with none.
    Ready { missing: Vec<Nslc> },
}

/// Classify coverage of an analyze window.
///
/// `Loading` or `Unknown` keeps the window loading, and so does a channel that
/// is only `AwaitingLive`. A live tail on a channel that already holds samples
/// does not. Empty and failed channels are listed once nothing is still loading.
pub fn classify_window(
    channels: &[Nslc],
    spans_of: impl Fn(&Nslc) -> Vec<CoverageSpan>,
) -> WindowData {
    let mut loading = false;
    let mut missing = Vec::new();
    let mut ready = false;
    for nslc in channels {
        let mut held = false;
        let mut waiting = false;
        for span in spans_of(nslc) {
            match span.state {
                Coverage::Held => held = true,
                Coverage::Loading | Coverage::Unknown | Coverage::AwaitingLive => waiting = true,
                Coverage::Empty | Coverage::Failed => {}
            }
        }
        if waiting && !held {
            loading = true;
        } else if held {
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

/// Whether this channel's window counts as loaded.
///
/// Fully held, or known empty from the archive. A mix, a failure, or a gap
/// still in flight does not count.
pub fn channel_settled(spans: &[CoverageSpan]) -> bool {
    !spans.is_empty()
        && (spans.iter().all(|span| span.state == Coverage::Held)
            || spans.iter().all(|span| span.state == Coverage::Empty))
}

/// RMS above 3 s, or quality D whose horizontal or vertical error was not determined.
pub fn origin_unreliable(origin: &Origin) -> bool {
    !origin.rms.is_finite()
        || origin.rms > RMS_UNRELIABLE_S
        || (origin.quality == 'D' && (!origin.erh_km.is_finite() || !origin.erz_km.is_finite()))
}

fn finite(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}

fn polarity_name(polarity: Polarity) -> &'static str {
    match polarity {
        Polarity::Up => "up",
        Polarity::Down => "down",
        Polarity::Unknown => "unknown",
    }
}

fn source_name(source: &PickSource) -> String {
    match source {
        PickSource::Manual => "manual".into(),
        PickSource::StaLta => "sta_lta".into(),
        PickSource::Ml(name) => name.clone(),
    }
}

/// How far a running auto-pick, location, or magnitude has got.
///
/// `total == 0` means the stage has no count yet (the bar is indeterminate).
/// Auto-pick reports `loading`, then `model` while PhaseNet is loaded the
/// first time, then `picking`, then `associating`. Locate reports `locating`.
/// Magnitudes report `magnitudes`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProgressView {
    pub stage: String,
    pub done: u32,
    pub total: u32,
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

/// The notice the shell forwards as `type: event`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EventView {
    pub mode: String,
    pub window: Option<WindowView>,
    pub channels: Vec<String>,
    pub picks: Vec<PickView>,
    pub origin: Option<OriginView>,
    pub magnitudes: Vec<MagnitudeView>,
    /// Grid hypocentre from the last association, when one event was found.
    pub start: Option<HypoView>,
    pub prerequisites: PrerequisiteView,
    /// `loading` while waveforms or stations are still arriving, otherwise the
    /// running job: `picking`, `locating`, or `magnitudes`.
    pub pending: Option<String>,
    /// Set only while [`Self::pending`] is set. `None` when nothing is running.
    pub progress: Option<ProgressView>,
    pub message: Option<MessageView>,
    pub rejected: Option<usize>,
    /// How many events association found on the last auto-pick.
    pub associated: Option<usize>,
    pub tables: TableView,
    /// The 3-D model was solved on its 1-D fallback because no table was ready.
    pub fallback_1d: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct WindowView {
    pub t0: f64,
    pub t1: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PickView {
    pub nslc: String,
    pub phase: String,
    pub time: f64,
    pub uncertainty: Option<f64>,
    pub weight: u8,
    pub polarity: String,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HypoView {
    pub time: Option<f64>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub depth_km: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OriginView {
    pub time: Option<f64>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub depth_km: Option<f64>,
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
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MagnitudeView {
    pub mag_type: String,
    pub value: Option<f64>,
    pub uncertainty: Option<f64>,
    pub n_used: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PrerequisiteView {
    pub locate: Option<MessageView>,
    pub autopick: Option<MessageView>,
    pub magnitudes: Option<MessageView>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct TableView {
    pub requested: usize,
    pub ready: usize,
    pub pending: usize,
    pub building: usize,
    pub failed: usize,
}

/// Picks and predicted arrivals attached to frame rows, keyed by `NET.STA`.
#[derive(Clone, Debug, Default)]
pub struct FrameOverlay {
    pub picks: Vec<(String, crate::frame::PickMark)>,
    pub arrivals: Vec<(String, crate::frame::ArrivalMark)>,
}

/// Result of associating one auto-pick pass.
#[derive(Clone, Debug)]
pub struct AutoOutcome {
    pub picks: Vec<Pick>,
    pub rejected: usize,
    pub events: usize,
    pub start: Option<Hypocenter>,
}

#[derive(Clone, Debug)]
pub struct EventSession {
    mode: Mode,
    id: u64,
    window: Option<(Epoch, Epoch)>,
    channels: Vec<Nslc>,
    event: Event,
    undo: Undo,
    /// Association start for the next location.
    start: Option<Hypocenter>,
    pending: Option<String>,
    progress: Option<ProgressView>,
    message: Option<MessageView>,
    rejected: Option<usize>,
    associated: Option<usize>,
    tables: TableView,
    fallback_1d: bool,
    arrivals: Vec<(String, crate::frame::ArrivalMark)>,
    /// Set while [`crate::EngineCommand::AutoPick`] is waiting on the store.
    pub autopick: Option<PickMethod>,
}

impl Default for EventSession {
    fn default() -> Self {
        Self {
            mode: Mode::Monitor,
            id: 0,
            window: None,
            channels: Vec::new(),
            event: Event::default(),
            undo: Undo::default(),
            start: None,
            pending: None,
            progress: None,
            message: None,
            rejected: None,
            associated: None,
            tables: TableView::default(),
            fallback_1d: false,
            arrivals: Vec::new(),
            autopick: None,
        }
    }
}

impl EventSession {
    pub fn window(&self) -> Option<(Epoch, Epoch)> {
        self.window
    }

    pub fn channels(&self) -> &[Nslc] {
        &self.channels
    }

    pub fn event(&self) -> &Event {
        &self.event
    }

    pub fn start(&self) -> Option<Hypocenter> {
        self.start
    }

    /// Seeds the next location. A catalogue hypocentre is stored here before Locate.
    pub fn set_start(&mut self, hypo: Hypocenter) {
        self.start = Some(hypo);
    }

    /// Opens a new empty event on `[t0, t1]`. The caller has already clamped to now.
    pub fn open(&mut self, channels: Vec<Nslc>, t0: Epoch, t1: Epoch) {
        self.id += 1;
        self.mode = Mode::Analyze;
        self.window = Some((t0, t1));
        self.channels = channels;
        self.event = Event {
            id: self.id.to_string(),
            ..Event::default()
        };
        self.undo.clear();
        self.start = None;
        self.pending = None;
        self.progress = None;
        self.message = None;
        self.rejected = None;
        self.associated = None;
        self.fallback_1d = false;
        self.arrivals.clear();
        self.autopick = None;
    }

    pub fn close(&mut self) {
        *self = Self {
            id: self.id,
            tables: self.tables,
            ..Self::default()
        };
    }

    pub fn place(&mut self, nslc: Nslc, phase: Phase, time: Epoch) -> EditResult {
        if self.mode != Mode::Analyze {
            return EditResult::NotAnalyzing;
        }
        if !time.is_finite() {
            return EditResult::Missing;
        }
        let mut pick = Pick::manual(nslc.clone(), phase, time);
        pick.uncertainty = 0.05;
        pick.set_weight_from_uncertainty(&qn_core::pick::DEFAULT_WEIGHT_BOUNDS);
        if let Some(old) = find(&self.event, &nslc.station_id(), phase) {
            pick.polarity = old.polarity;
        }
        self.change(|event| {
            event.upsert_pick(pick);
        });
        EditResult::Applied
    }

    pub fn move_pick(&mut self, nslc: &Nslc, phase: Phase, time: Epoch) -> EditResult {
        self.edit_existing(nslc, phase, |pick| {
            if time.is_finite() {
                pick.time = time;
                pick.source = PickSource::Manual;
            }
        })
    }

    pub fn set_uncertainty(&mut self, nslc: &Nslc, phase: Phase, uncertainty: f64) -> EditResult {
        self.edit_existing(nslc, phase, |pick| {
            if uncertainty.is_finite() {
                pick.uncertainty = uncertainty.max(0.0);
                pick.set_weight_from_uncertainty(&qn_core::pick::DEFAULT_WEIGHT_BOUNDS);
            }
        })
    }

    pub fn set_polarity(&mut self, nslc: &Nslc, phase: Phase, polarity: Polarity) -> EditResult {
        self.edit_existing(nslc, phase, |pick| pick.polarity = polarity)
    }

    pub fn set_weight(&mut self, nslc: &Nslc, phase: Phase, weight: u8) -> EditResult {
        self.edit_existing(nslc, phase, |pick| pick.weight = weight.min(4))
    }

    pub fn delete_pick(&mut self, nslc: &Nslc, phase: Phase) -> EditResult {
        if self.mode != Mode::Analyze {
            return EditResult::NotAnalyzing;
        }
        let sta = nslc.station_id();
        if find(&self.event, &sta, phase).is_none() {
            return EditResult::Missing;
        }
        self.change(|event| {
            event.remove_pick(&sta, phase);
        });
        EditResult::Applied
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
        self.message = Some(MessageView::new("event.loading"));
        changed
    }

    pub fn mark_pending(&mut self, job: &str) {
        self.pending = Some(job.into());
    }

    pub fn set_progress(&mut self, stage: impl Into<String>, done: u32, total: u32) {
        self.progress = Some(ProgressView {
            stage: stage.into(),
            done,
            total,
        });
    }

    pub fn progress(&self) -> Option<&ProgressView> {
        self.progress.as_ref()
    }

    /// A job is waiting on data or running. Edits and further jobs are refused.
    pub fn is_busy(&self) -> bool {
        self.pending.is_some()
    }

    /// Drops the running-job flags without touching picks or the origin.
    pub fn stop_running(&mut self) {
        self.autopick = None;
        self.pending = None;
        self.progress = None;
    }

    /// The job was cancelled. Picks and the origin stay as they were.
    pub fn finish_cancelled(&mut self) {
        self.stop_running();
        self.message = Some(MessageView::new("event.cancelled"));
    }

    pub fn apply_auto(&mut self, outcome: AutoOutcome) {
        self.autopick = None;
        self.pending = None;
        self.progress = None;
        self.rejected = Some(outcome.rejected);
        self.associated = Some(outcome.events);
        self.start = outcome.start;
        if outcome.events == 0 {
            self.message =
                Some(MessageView::new("event.no_earthquake").arg("rejected", outcome.rejected));
            self.change(|event| {
                event.picks.retain(|pick| pick.source == PickSource::Manual);
            });
        } else {
            let note = (outcome.rejected > 0).then(|| {
                MessageView::new("event.picks_kept")
                    .arg("picks", outcome.picks.len())
                    .arg("rejected", outcome.rejected)
            });
            self.message = note;
            let incoming = outcome.picks;
            self.change(|event| {
                event.picks.retain(|pick| pick.source == PickSource::Manual);
                for pick in incoming {
                    let sta = pick.nslc.station_id();
                    let manual = event
                        .picks
                        .iter()
                        .any(|kept| kept.phase == pick.phase && kept.nslc.station_id() == sta);
                    if !manual {
                        event.picks.push(pick);
                    }
                }
            });
        }
    }

    pub fn set_message(&mut self, message: MessageView) {
        self.message = Some(message);
    }

    /// Replaces any current message. The previous one is not kept.
    pub fn note(&mut self, text: MessageView) {
        self.message = Some(text);
    }

    pub fn fail(&mut self, message: MessageView) {
        self.autopick = None;
        self.pending = None;
        self.progress = None;
        self.message = Some(message);
    }

    pub fn set_origin(
        &mut self,
        origin: Origin,
        arrivals: Vec<(String, crate::frame::ArrivalMark)>,
        fallback_1d: bool,
    ) {
        self.pending = None;
        self.progress = None;
        self.fallback_1d = fallback_1d;
        self.arrivals = arrivals;
        self.event.origin = Some(origin);
        self.message = fallback_1d.then(|| MessageView::new("event.fallback_1d"));
    }

    pub fn set_magnitudes(&mut self, magnitudes: Vec<Magnitude>) {
        self.pending = None;
        self.progress = None;
        if magnitudes.is_empty() {
            self.message = Some(MessageView::new("event.no_magnitude"));
        } else {
            self.message = None;
        }
        self.event.magnitudes = magnitudes;
    }

    pub fn set_tables(&mut self, tables: TableView) {
        self.tables = tables;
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

    pub fn view(&self) -> EventView {
        EventView {
            mode: match self.mode {
                Mode::Monitor => "monitor",
                Mode::Analyze => "analyze",
            }
            .into(),
            window: self.window.map(|(t0, t1)| WindowView { t0, t1 }),
            channels: self.channels.iter().map(ToString::to_string).collect(),
            picks: self
                .event
                .picks
                .iter()
                .map(|pick| PickView {
                    nslc: pick.nslc.to_string(),
                    phase: pick.phase.to_string(),
                    time: pick.time,
                    uncertainty: finite(pick.uncertainty),
                    weight: pick.weight,
                    polarity: polarity_name(pick.polarity).into(),
                    source: source_name(&pick.source),
                })
                .collect(),
            origin: self.event.origin.as_ref().map(origin_view),
            magnitudes: self
                .event
                .magnitudes
                .iter()
                .map(|mag| MagnitudeView {
                    mag_type: mag.mag_type.to_string(),
                    value: finite(mag.value),
                    uncertainty: finite(mag.uncertainty),
                    n_used: mag.n_used(),
                })
                .collect(),
            start: self.start.map(|hypo| HypoView {
                time: finite(hypo.time),
                lat: finite(hypo.lat),
                lon: finite(hypo.lon),
                depth_km: finite(hypo.depth_km),
            }),
            prerequisites: self.prerequisites(),
            pending: self.pending.clone(),
            progress: self.progress.clone(),
            message: self.message.clone(),
            rejected: self.rejected,
            associated: self.associated,
            tables: self.tables,
            fallback_1d: self.fallback_1d,
        }
    }

    pub fn overlay(&self) -> FrameOverlay {
        FrameOverlay {
            picks: self
                .event
                .picks
                .iter()
                .map(|pick| {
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
            arrivals: self.arrivals.clone(),
        }
    }

    fn prerequisites(&self) -> PrerequisiteView {
        if self.pending.is_some() {
            let busy = Some(MessageView::new("event.busy"));
            return PrerequisiteView {
                locate: busy.clone(),
                autopick: busy.clone(),
                magnitudes: busy,
            };
        }
        if self.mode != Mode::Analyze {
            let closed = Some(MessageView::new("event.open_analyze_window"));
            return PrerequisiteView {
                locate: closed.clone(),
                autopick: closed.clone(),
                magnitudes: closed,
            };
        }
        let picks = self.event.picks.len();
        let mut stations: Vec<StationId> = self
            .event
            .picks
            .iter()
            .map(|pick| pick.nslc.station_id())
            .collect();
        stations.sort();
        stations.dedup();
        let locate = if picks >= 4 && stations.len() >= 3 {
            None
        } else {
            Some(
                MessageView::new("event.need_picks")
                    .arg("picks", picks)
                    .arg("stations", stations.len()),
            )
        };
        let autopick = self
            .channels
            .is_empty()
            .then(|| MessageView::new("event.no_channels"));
        let magnitudes = self
            .event
            .origin
            .is_none()
            .then(|| MessageView::new("event.locate_first"));
        PrerequisiteView {
            locate,
            autopick,
            magnitudes,
        }
    }

    fn edit_existing(
        &mut self,
        nslc: &Nslc,
        phase: Phase,
        f: impl FnOnce(&mut Pick),
    ) -> EditResult {
        if self.mode != Mode::Analyze {
            return EditResult::NotAnalyzing;
        }
        if find(&self.event, &nslc.station_id(), phase).is_none() {
            return EditResult::Missing;
        }
        let sta = nslc.station_id();
        self.change(|event| {
            if let Some(pick) = find_mut(event, &sta, phase) {
                f(pick);
            }
        });
        EditResult::Applied
    }

    fn change(&mut self, f: impl FnOnce(&mut Event)) -> bool {
        let before = self.event.picks.clone();
        f(&mut self.event);
        if self.event.picks == before {
            return false;
        }
        self.undo.record(before);
        self.event.origin = None;
        self.event.magnitudes.clear();
        self.arrivals.clear();
        self.fallback_1d = false;
        true
    }

    fn swap_history(&mut self, undo: bool) -> bool {
        if self.mode != Mode::Analyze {
            return false;
        }
        let current = self.event.picks.clone();
        let Some(picks) = (if undo {
            self.undo.undo(current)
        } else {
            self.undo.redo(current)
        }) else {
            return false;
        };
        self.event.picks = picks;
        self.event.origin = None;
        self.event.magnitudes.clear();
        self.arrivals.clear();
        true
    }
}

fn origin_view(origin: &Origin) -> OriginView {
    OriginView {
        time: finite(origin.hypo.time),
        lat: finite(origin.hypo.lat),
        lon: finite(origin.hypo.lon),
        depth_km: finite(origin.hypo.depth_km),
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
            })
            .collect(),
    }
}

fn letter(quality: char) -> String {
    if matches!(quality, 'A'..='D') {
        quality.to_string()
    } else {
        String::new()
    }
}

fn find<'a>(event: &'a Event, sta: &StationId, phase: Phase) -> Option<&'a Pick> {
    event
        .picks
        .iter()
        .find(|pick| pick.phase == phase && pick.nslc.station_id() == *sta)
}

fn find_mut<'a>(event: &'a mut Event, sta: &StationId, phase: Phase) -> Option<&'a mut Pick> {
    event
        .picks
        .iter_mut()
        .find(|pick| pick.phase == phase && pick.nslc.station_id() == *sta)
}

/// Channels named in a "no data" message, in order.
pub fn missing_message(channels: &[Nslc]) -> MessageView {
    let names: Vec<String> = channels.iter().map(ToString::to_string).collect();
    MessageView::new("event.no_data").arg("channels", names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nslc(sta: &str) -> Nslc {
        Nslc::new("TW", sta, "", "BHZ")
    }

    fn span(state: Coverage) -> CoverageSpan {
        CoverageSpan {
            t0: 0.0,
            t1: 1.0,
            state,
        }
    }

    #[test]
    fn loading_is_not_reported_as_missing_data() {
        let channels = vec![nslc("NACB"), nslc("SSLB")];
        let report = classify_window(&channels, |n| {
            if n.sta == "NACB" {
                vec![span(Coverage::Unknown)]
            } else {
                vec![span(Coverage::Empty)]
            }
        });
        assert_eq!(report, WindowData::Loading);
        let settled = classify_window(&channels, |_| vec![span(Coverage::Empty)]);
        assert_eq!(settled, WindowData::Missing(channels));
    }

    #[test]
    fn a_held_channel_is_ready_and_names_the_gaps() {
        let channels = vec![nslc("NACB"), nslc("SSLB")];
        let report = classify_window(&channels, |n| {
            vec![span(if n.sta == "NACB" {
                Coverage::Held
            } else {
                Coverage::Failed
            })]
        });
        assert_eq!(
            report,
            WindowData::Ready {
                missing: vec![nslc("SSLB")]
            }
        );
    }

    #[test]
    fn unreliable_covers_rms_and_undetermined_errors() {
        let mut origin = Origin {
            rms: 0.2,
            erh_km: 1.0,
            erz_km: 2.0,
            quality: 'A',
            ..Origin::default()
        };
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
    fn prerequisites_name_what_is_missing() {
        let mut session = EventSession::default();
        let closed = session.view();
        assert_eq!(
            closed.prerequisites.locate,
            Some(MessageView::new("event.open_analyze_window"))
        );
        session.open(vec![nslc("NACB")], 0.0, 10.0);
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
    }

    #[test]
    fn every_edit_undoes_and_redoes_and_replacing_keeps_polarity() {
        let mut session = EventSession::default();
        let channel = nslc("NACB");
        assert_eq!(
            session.place(channel.clone(), Phase::P, 1.0),
            EditResult::NotAnalyzing
        );
        session.open(vec![channel.clone()], 0.0, 10.0);
        assert!(session.view().picks.is_empty());
        session.place(channel.clone(), Phase::P, 1.0);
        session.set_polarity(&channel, Phase::P, Polarity::Down);
        session.place(channel.clone(), Phase::P, 2.0);
        assert_eq!(session.event.picks[0].polarity, Polarity::Down);
        assert!((session.event.picks[0].time - 2.0).abs() < 1e-9);
        session.move_pick(&channel, Phase::P, 3.0);
        session.set_uncertainty(&channel, Phase::P, 0.3);
        assert_eq!(session.event.picks[0].weight, 3);
        session.set_weight(&channel, Phase::P, 1);
        assert_eq!(session.event.picks[0].weight, 1);
        session.place(nslc("SSLB"), Phase::S, 4.0);
        session.delete_pick(&channel, Phase::P);
        assert_eq!(session.event.picks.len(), 1);
        assert!(session.undo());
        assert_eq!(session.event.picks.len(), 2);
        assert!(session.redo());
        assert_eq!(session.event.picks.len(), 1);
        assert!(session.undo());
        assert_eq!(session.event.picks.len(), 2);
        assert_eq!(session.event.picks[0].weight, 1);
        assert!(session.undo());
        assert_eq!(session.event.picks.len(), 1);
        assert_eq!(session.event.picks[0].weight, 1);
        assert!(session.undo());
        assert_eq!(session.event.picks[0].weight, 3);
        assert!(session.undo());
        assert!((session.event.picks[0].time - 3.0).abs() < 1e-9);
        assert_eq!(session.event.picks[0].weight, 0);
        assert!(session.undo());
        assert!((session.event.picks[0].time - 2.0).abs() < 1e-9);
        assert!(session.undo());
        assert!((session.event.picks[0].time - 1.0).abs() < 1e-9);
        assert_eq!(session.event.picks[0].polarity, Polarity::Down);
        assert!(session.undo());
        assert_eq!(session.event.picks[0].polarity, Polarity::Unknown);
        assert!(session.redo());
        assert_eq!(session.event.picks[0].polarity, Polarity::Down);
    }

    #[test]
    fn nothing_associated_keeps_no_automatic_picks() {
        let mut session = EventSession::default();
        session.open(vec![nslc("NACB")], 0.0, 10.0);
        session.place(nslc("NACB"), Phase::P, 1.0);
        session.apply_auto(AutoOutcome {
            picks: vec![],
            rejected: 4,
            events: 0,
            start: None,
        });
        assert_eq!(session.event.picks.len(), 1, "a manual pick stays");
        assert_eq!(session.view().rejected, Some(4));
        assert_eq!(
            session.view().message,
            Some(MessageView::new("event.no_earthquake").arg("rejected", 4))
        );
        session.delete_pick(&nslc("NACB"), Phase::P);
        session.apply_auto(AutoOutcome {
            picks: vec![],
            rejected: 2,
            events: 0,
            start: None,
        });
        assert!(session.event.picks.is_empty());
        let json = serde_json::to_string(&session.view()).unwrap();
        assert!(!json.contains("NaN"));
    }

    #[test]
    fn an_undetermined_origin_serializes_null() {
        let mut session = EventSession::default();
        session.open(vec![nslc("NACB")], 0.0, 1.0);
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
    }

    #[test]
    fn a_settled_channel_is_fully_held_or_known_empty() {
        assert!(!channel_settled(&[]));
        assert!(channel_settled(&[span(Coverage::Held)]));
        assert!(channel_settled(&[span(Coverage::Empty)]));
        assert!(!channel_settled(&[span(Coverage::Failed)]));
        assert!(!channel_settled(&[
            span(Coverage::Held),
            span(Coverage::Empty)
        ]));
        assert!(!channel_settled(&[
            span(Coverage::Held),
            span(Coverage::Loading)
        ]));
        assert!(!channel_settled(&[span(Coverage::Unknown)]));
    }

    #[test]
    fn a_running_job_is_busy_until_it_is_cancelled() {
        let mut session = EventSession::default();
        session.open(vec![nslc("NACB")], 0.0, 10.0);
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
}
