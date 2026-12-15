//! Analysis jobs: auto-pick, locate and magnitudes on the analysis thread.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use qn_core::{
    CmtSolution, Epoch, Event, Hypocenter, Magnitude, Nslc, Origin, Station, StationId, Trace,
};
use qn_locate::LocateConfig;
use qn_magnitude::MagnitudeConfig;
use qn_picker::{PhaseNet, PhaseNetConfig, Picker, StaLtaConfig, StaLtaPicker};
use qn_pipeline::autopick::{AutoPickConfig, PickControl, auto_pick_with};
use qn_pipeline::grouping::{GroupConfig, group_traces};
use qn_pipeline::locate::{locate_with_model, theoretical_arrivals};
use qn_pipeline::magnitude::{MagnitudeDiagnostic, compute_magnitudes_full};
use qn_pipeline::models::{ModelChoice, ResolvedModel};
use qn_pipeline::stations::StationIndex;
use qn_pipeline::workflow::AutoLocateConfig;
use qn_velocity::BundledModel;

use crate::auto::{AutoContext, AutoWindow, integrate};
use crate::event::{
    AutoOutcome, ChannelFill, MessageView, PickMethod, RowUpdate, WindowData, classify_window,
    missing_message, settled_count,
};
use crate::frame::ArrivalMark;
use crate::store::Coverage;
use crate::workspace::Workspace;

use super::stations_meta::enrich_stations_from_response_db;
use super::{Actor, Msg, PROGRESS_INTERVAL, error_text, table_view};

pub(super) struct ActiveJob {
    id: u64,
    pub(super) cancel: Arc<AtomicBool>,
    /// Channels that settled empty when auto-pick started. Noted if the pick is kept.
    missing: Vec<Nslc>,
    /// The event a locate or magnitude job works on.
    target: Option<String>,
}

pub(super) enum AnalysisJob {
    Pick(PickJob),
    Locate(LocateJob),
    Magnitudes(MagnitudeJob),
}

pub(super) struct PickJob {
    id: u64,
    method: PickMethod,
    picker: Option<Arc<Picker>>,
    traces: Vec<Trace>,
    window: (Epoch, Epoch),
    channels: Vec<Nslc>,
    stations: Vec<Station>,
    /// Association and automatic location: the auto monitor's choice.
    model: ResolvedModel,
    /// The workspace when the job started; nothing can change it meanwhile.
    workspace: Workspace,
    data_dir: Option<PathBuf>,
    cancel: Arc<AtomicBool>,
    delay: Duration,
    step_delay: Duration,
}

pub(super) struct LocateJob {
    id: u64,
    event: Event,
    stations: Vec<Station>,
    traces: Vec<Trace>,
    model: ResolvedModel,
    mag_model: Option<ResolvedModel>,
    data_dir: Option<PathBuf>,
    start: Option<Hypocenter>,
    fallback_1d: bool,
    cancel: Arc<AtomicBool>,
    delay: Duration,
}

pub(super) struct MagnitudeJob {
    id: u64,
    event: Event,
    stations: Vec<Station>,
    traces: Vec<Trace>,
    model: ResolvedModel,
    data_dir: Option<PathBuf>,
    cancel: Arc<AtomicBool>,
    delay: Duration,
}

pub(super) enum AnalysisResult {
    Cancelled,
    Pick(Result<AutoOutcome, MessageView>),
    Locate(Result<Box<Located>, MessageView>),
    Magnitudes {
        magnitudes: Vec<Magnitude>,
        diagnostics: Vec<MagnitudeDiagnostic>,
        cmt: Option<CmtSolution>,
    },
}

pub(super) struct Located {
    origin: Origin,
    arrivals: Vec<(String, ArrivalMark)>,
    fallback_1d: bool,
    magnitudes: Vec<Magnitude>,
    diagnostics: Vec<MagnitudeDiagnostic>,
    cmt: Option<CmtSolution>,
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

    /// Magnitudes read the scope's waveforms, so they wait for the window to
    /// settle like auto-pick does. Without a scope there is nothing to wait for.
    pub(super) fn compute_magnitudes(&mut self) {
        if let Some(why) = self.session.magnitude_block() {
            self.session.set_message(why);
            self.emit_event();
            return;
        }
        if self.session.channels().is_empty() {
            self.start_magnitudes(Vec::new());
            return;
        }
        self.scope_settled.clear();
        self.session.magnitudes_waiting = true;
        self.pump_magnitudes();
    }

    /// Channels that settled without samples are left out and named in the
    /// result's message; they do not stop the computation.
    fn pump_magnitudes(&mut self) {
        if !self.session.magnitudes_waiting || self.active.is_some() {
            return;
        }
        let now = self.settle_now();
        if self.stations.is_empty() && self.stations_pending {
            self.announce_loading(now);
            return;
        }
        let missing = match self.window_data(now) {
            WindowData::Loading => {
                self.announce_loading(now);
                return;
            }
            WindowData::Missing(channels) => channels,
            WindowData::Ready { missing } => missing,
        };
        self.finish_loading(now);
        self.session.magnitudes_waiting = false;
        self.reset_progress_gate();
        self.start_magnitudes(missing);
    }

    fn pump_autopick(&mut self) {
        if self.session.autopick.is_none() || self.active.is_some() {
            return;
        }
        let now = self.settle_now();
        if self.stations.is_empty() && self.stations_pending {
            self.announce_loading(now);
            return;
        }
        match self.window_data(now) {
            WindowData::Loading => self.announce_loading(now),
            WindowData::Missing(channels) => {
                let message = if channels.is_empty() {
                    MessageView::new("event.no_channels")
                } else {
                    missing_message(&channels)
                };
                self.finish_loading(now);
                self.reset_progress_gate();
                self.session.fail(message);
                self.emit_event();
            }
            WindowData::Ready { missing } => {
                if self.stations.is_empty() {
                    self.reset_progress_gate();
                    self.session
                        .fail(MessageView::new("event.no_station_coordinates"));
                    self.emit_event();
                    return;
                }
                let method = self.session.autopick.take().unwrap_or_default();
                self.finish_loading(now);
                self.start_pick(method, missing);
            }
        }
    }

    fn announce_loading(&mut self, now: Epoch) {
        self.session.mark_loading();
        let (done, total) = self.loading_counts(now);
        self.update_progress("loading", done, total);
    }

    /// Scope channels settled out of all of them. The unit is channels, the
    /// same ones [`Self::window_data`] waits on, so the count reaches its total
    /// exactly when the job can start.
    fn loading_counts(&self, now: Epoch) -> (u32, u32) {
        let channels = self.session.channels();
        let total = as_u32(channels.len());
        let Some((t0, t1)) = self.session.window() else {
            return (0, total);
        };
        let done = settled_count(channels, |nslc| self.channel_fill(nslc, t0, t1, now));
        (as_u32(done), total)
    }

    /// Sends the loading count at its total once the scope has settled, so
    /// the bar never jumps from a partial count to the next stage.
    fn finish_loading(&mut self, now: Epoch) {
        if self
            .session
            .progress()
            .is_some_and(|progress| progress.stage == "loading")
        {
            let (_, total) = self.loading_counts(now);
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
        let Some((t0, t1)) = self.session.window() else {
            return;
        };
        let newly: Vec<Nslc> = self
            .session
            .channels()
            .iter()
            .filter(|nslc| {
                !self.scope_settled.contains(*nslc)
                    && !self.store.archive_pending(nslc, t0, t1, now)
            })
            .cloned()
            .collect();
        self.scope_settled.extend(newly);
    }

    fn channel_fill(&self, nslc: &Nslc, t0: Epoch, t1: Epoch, now: Epoch) -> ChannelFill {
        ChannelFill {
            held: self
                .store
                .coverage(nslc, t0, t1, now)
                .iter()
                .any(|span| span.state == Coverage::Held),
            pending: !self.scope_settled.contains(nslc)
                && self.store.archive_pending(nslc, t0, t1, now),
        }
    }

    /// At most ten progress notices a second. A new stage, and a count that
    /// has reached its total, are sent at once. Entering `picking` lists
    /// every scope station as waiting; from then on its count comes from the
    /// rows (see [`Self::on_analysis_row`]).
    fn update_progress(&mut self, stage: &str, done: u32, total: u32) {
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

    fn reset_progress_gate(&mut self) {
        self.progress_dirty = false;
        self.emitted_stage = None;
        self.last_progress_emit = None;
    }

    pub(super) fn refuse_if_busy(&mut self) -> bool {
        if !self.session.is_busy() {
            return false;
        }
        self.session.set_message(MessageView::new("event.busy"));
        self.emit_event();
        true
    }

    pub(super) fn abandon_job(&mut self) {
        if let Some(job) = self.active.take() {
            job.cancel.store(true, Ordering::SeqCst);
        }
        self.session.stop_running();
        self.reset_progress_gate();
    }

    pub(super) fn cancel_requested(&mut self) {
        if let Some(job) = self.active.as_ref() {
            job.cancel.store(true, Ordering::SeqCst);
            // Positions held back by the pace describe a job that is stopping.
            self.progress_dirty = false;
            return;
        }
        if self.session.autopick.is_some()
            || self.session.magnitudes_waiting
            || self.session.is_busy()
        {
            self.reset_progress_gate();
            self.session.finish_cancelled();
            self.emit_event();
        }
    }

    pub(super) fn on_analysis_progress(&mut self, id: u64, stage: String, done: u32, total: u32) {
        if self.active.as_ref().map(|job| job.id) != Some(id) {
            return;
        }
        if self
            .active
            .as_ref()
            .is_some_and(|job| job.cancel.load(Ordering::SeqCst))
        {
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
        let Some(job) = self.active.as_ref().filter(|job| job.id == id) else {
            return;
        };
        if job.cancel.load(Ordering::SeqCst) {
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
        if self.active.as_ref().map(|job| job.id) != Some(id) {
            return;
        }
        let cancelled = self
            .active
            .as_ref()
            .is_some_and(|job| job.cancel.load(Ordering::SeqCst));
        let (missing, target) = self
            .active
            .take()
            .map(|job| (job.missing, job.target))
            .unwrap_or_default();
        let target = target.unwrap_or_else(|| self.session.current_id().to_string());
        self.reset_progress_gate();
        if cancelled {
            self.session.finish_cancelled();
            self.emit_event();
            return;
        }
        match result {
            AnalysisResult::Cancelled => {
                self.session.finish_cancelled();
                self.emit_event();
            }
            AnalysisResult::Pick(Ok(outcome)) => {
                self.session.apply_auto(outcome, &missing);
                self.viewports.note_event();
                self.emit_event();
                self.emit_frames();
            }
            AnalysisResult::Pick(Err(message)) => {
                self.session.fail(message);
                self.emit_event();
            }
            AnalysisResult::Locate(Ok(located)) => {
                self.session.set_origin_and_magnitudes_for(
                    &target,
                    located.origin,
                    located.arrivals,
                    located.fallback_1d,
                    located.magnitudes,
                    located.diagnostics,
                    located.cmt,
                );
                self.viewports.note_event();
                self.emit_event();
                self.emit_frames();
            }
            AnalysisResult::Locate(Err(message)) => {
                self.session.fail(message);
                self.emit_event();
            }
            AnalysisResult::Magnitudes {
                magnitudes,
                diagnostics,
                cmt,
            } => {
                self.session
                    .set_magnitudes_and_cmt_for(&target, magnitudes, diagnostics, cmt);
                if !missing.is_empty() {
                    self.session.note(missing_message(&missing));
                }
                self.emit_event();
            }
        }
    }

    pub(super) fn store_picker(&mut self, method: PickMethod, picker: Arc<Picker>) {
        match method {
            PickMethod::PhaseNet if self.phasenet.is_none() => self.phasenet = Some(picker),
            PickMethod::StaLta if self.stalta.is_none() => self.stalta = Some(picker),
            _ => {}
        }
    }

    fn next_job(&mut self) -> (u64, Arc<AtomicBool>) {
        self.job_seq = self.job_seq.wrapping_add(1);
        (self.job_seq, Arc::new(AtomicBool::new(false)))
    }

    fn launch(&mut self, id: u64, cancel: Arc<AtomicBool>, missing: Vec<Nslc>, job: AnalysisJob) {
        let target = match &job {
            AnalysisJob::Pick(_) => None,
            AnalysisJob::Locate(_) | AnalysisJob::Magnitudes(_) => {
                Some(self.session.current_id().to_string())
            }
        };
        self.active = Some(ActiveJob {
            id,
            cancel,
            missing,
            target,
        });
        if self.analysis_tx.send(job).is_err() {
            self.active = None;
            self.reset_progress_gate();
            self.session
                .fail(MessageView::new("event.error").arg("text", "analysis worker has stopped"));
            self.emit_event();
        }
    }

    fn window_data(&self, now: Epoch) -> WindowData {
        let Some((t0, t1)) = self.session.window() else {
            return WindowData::Missing(Vec::new());
        };
        classify_window(self.session.channels(), |nslc| {
            self.channel_fill(nslc, t0, t1, now)
        })
    }

    fn window_traces(&self) -> Vec<Trace> {
        let Some((t0, t1)) = self.session.window() else {
            return Vec::new();
        };
        let mut traces = Vec::new();
        for nslc in self.session.channels() {
            if let Some(buffer) = self.store.buffer(nslc) {
                traces.extend(buffer.extract(t0, t1));
            }
        }
        traces
    }

    fn start_pick(&mut self, method: PickMethod, missing: Vec<Nslc>) {
        let Some(window) = self.session.window() else {
            self.session.fail(MessageView::new("event.no_channels"));
            self.emit_event();
            return;
        };
        let model = match self.monitor_model() {
            Ok(model) => model,
            Err(text) => {
                self.session
                    .fail(MessageView::new("event.error").arg("text", text));
                self.emit_event();
                return;
            }
        };
        let picker = match method {
            PickMethod::PhaseNet => self.phasenet.clone(),
            PickMethod::StaLta => self.stalta.clone(),
        };
        let traces = self.window_traces();
        let channels = self.session.channels().to_vec();
        let stations = self.stations.clone();
        let workspace = self.session.workspace().clone();
        let data_dir = self.cfg.data_dir.clone();
        let delay = self.cfg.job_delay;
        let step_delay = self.cfg.step_delay;
        self.session.mark_pending("picking");
        if method == PickMethod::PhaseNet && picker.is_none() {
            self.update_progress("model", 0, 0);
        } else {
            self.update_progress("picking", 0, 0);
        }
        let (id, cancel) = self.next_job();
        let job = AnalysisJob::Pick(PickJob {
            id,
            method,
            picker,
            traces,
            window,
            channels,
            stations,
            model,
            workspace,
            data_dir,
            cancel: Arc::clone(&cancel),
            delay,
            step_delay,
        });
        self.launch(id, cancel, missing, job);
    }

    pub(super) fn start_locate(&mut self, model: String, station_terms: bool) {
        if let Some(why) = self.session.locate_block() {
            self.session.set_message(why);
            self.emit_event();
            return;
        }
        let choice = match model_choice(&model, station_terms) {
            Ok(choice) => choice,
            Err(err) => {
                self.session.set_message(err);
                self.emit_event();
                return;
            }
        };
        if choice.is_3d()
            && let Some(registry) = &self.tables
        {
            registry.request_tables(&self.pick_stations());
            let progress = table_view(registry.table_progress());
            self.session.set_tables(progress);
        }
        let resolved = {
            let registry = if choice.is_3d() {
                self.tables.as_ref().unwrap_or(&self.registry)
            } else {
                &self.registry
            };
            match registry.resolve(&choice) {
                Ok(model) => model,
                Err(err) => {
                    self.session.fail(error_text(err));
                    self.emit_event();
                    return;
                }
            }
        };
        let fallback_1d = choice.is_3d() && resolved.tables_ready() == 0;
        let event = self.session.event().clone();
        let stations = self.stations.clone();
        let traces = self.locate_traces(&event);
        let mag_model = self
            .registry
            .resolve(&ModelChoice::new(BundledModel::TaiwanH14_1D))
            .ok();
        let data_dir = self.cfg.data_dir.clone();
        let start = self.session.start();
        let delay = self.cfg.job_delay;
        self.session.mark_pending("locating");
        self.update_progress("locating", 0, 0);
        let (id, cancel) = self.next_job();
        let job = AnalysisJob::Locate(LocateJob {
            id,
            event,
            stations,
            traces,
            model: resolved,
            mag_model,
            data_dir,
            start,
            fallback_1d,
            cancel: Arc::clone(&cancel),
            delay,
        });
        self.launch(id, cancel, Vec::new(), job);
    }

    /// Waveforms for computing magnitudes & CMT: in offline file/history mode,
    /// extracts `[t0 - 120, t1 + 180]` across all loaded stations so regional
    /// broadband stations (≥ 50 km) are available for CMT; otherwise uses the
    /// active event scope or falls back to picked stations.
    fn locate_traces(&self, event: &Event) -> Vec<Trace> {
        let mut first = event
            .origin
            .as_ref()
            .map(|o| o.hypo.time)
            .filter(|t| t.is_finite())
            .unwrap_or(f64::INFINITY);
        let mut last = event
            .origin
            .as_ref()
            .map(|o| o.hypo.time)
            .filter(|t| t.is_finite())
            .unwrap_or(f64::NEG_INFINITY);
        let mut sta_ids: Vec<StationId> = Vec::new();
        for pick in &event.picks {
            if pick.time.is_finite() {
                first = first.min(pick.time);
                last = last.max(pick.time);
            }
            let sid = pick.nslc.station_id();
            if !sta_ids.contains(&sid) {
                sta_ids.push(sid);
            }
        }
        if self.offline_mode && first.is_finite() && last.is_finite() {
            let (t0, t1) = (first - 120.0, last + 180.0);
            let mut out = Vec::new();
            for nslc in &self.subscribed {
                if let Some(buffer) = self.store.buffer(nslc) {
                    out.extend(buffer.extract(t0, t1));
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
        let traces = self.window_traces();
        if !traces.is_empty() {
            return traces;
        }
        if !first.is_finite() || !last.is_finite() || sta_ids.is_empty() {
            return Vec::new();
        }
        let (t0, t1) = (first - 120.0, last + 180.0);
        let mut out = Vec::new();
        for nslc in &self.subscribed {
            if sta_ids.contains(&nslc.station_id())
                && let Some(buffer) = self.store.buffer(nslc)
            {
                out.extend(buffer.extract(t0, t1));
            }
        }
        out
    }

    /// [`Self::compute_magnitudes`] has checked the prerequisites; nothing can
    /// change them while the data loads because edits are refused then.
    fn start_magnitudes(&mut self, missing: Vec<Nslc>) {
        let resolved = match self
            .registry
            .resolve(&ModelChoice::new(BundledModel::TaiwanH14_1D))
        {
            Ok(model) => model,
            Err(err) => {
                self.session.fail(error_text(err));
                self.emit_event();
                return;
            }
        };
        let event = self.session.event().clone();
        let stations = self.stations.clone();
        let traces = self.locate_traces(&event);
        let delay = self.cfg.job_delay;
        self.session.mark_pending("magnitudes");
        self.update_progress("magnitudes", 0, 0);
        let (id, cancel) = self.next_job();
        let job = AnalysisJob::Magnitudes(MagnitudeJob {
            id,
            event,
            stations,
            traces,
            model: resolved,
            data_dir: self.cfg.data_dir.clone(),
            cancel: Arc::clone(&cancel),
            delay,
        });
        self.launch(id, cancel, missing, job);
    }
}

pub(super) fn analysis_worker(rx: Receiver<AnalysisJob>, tx: Sender<Msg>) {
    while let Ok(job) = rx.recv() {
        match job {
            AnalysisJob::Pick(job) => run_pick_job(job, &tx),
            AnalysisJob::Locate(job) => run_locate_job(job, &tx),
            AnalysisJob::Magnitudes(job) => run_magnitude_job(job, &tx),
        }
    }
}

fn report(tx: &Sender<Msg>, id: u64, stage: &str, done: u32, total: u32) {
    let _ = tx.send(Msg::AnalysisProgress {
        id,
        stage: stage.to_string(),
        done,
        total,
    });
}

fn finish(tx: &Sender<Msg>, id: u64, result: AnalysisResult) {
    let _ = tx.send(Msg::AnalysisDone { id, result });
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

fn load_picker(method: PickMethod) -> Result<Arc<Picker>, MessageView> {
    match method {
        PickMethod::StaLta => {
            let picker = StaLtaPicker::new(StaLtaConfig::default()).map_err(error_text)?;
            Ok(Arc::new(Picker::from(picker)))
        }
        PickMethod::PhaseNet => {
            let net =
                PhaseNet::from_onnx_bytes(crate::assets::PHASENET_ONNX, PhaseNetConfig::default())
                    .map_err(error_text)?;
            Ok(Arc::new(Picker::from(net)))
        }
    }
}

fn run_pick_job(job: PickJob, tx: &Sender<Msg>) {
    if cancelled_during(job.delay, &job.cancel) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    let picker = if let Some(picker) = job.picker {
        picker
    } else {
        if job.method == PickMethod::PhaseNet {
            report(tx, job.id, "model", 0, 0);
        }
        if job.cancel.load(Ordering::SeqCst) {
            finish(tx, job.id, AnalysisResult::Cancelled);
            return;
        }
        match load_picker(job.method) {
            Ok(picker) => {
                let _ = tx.send(Msg::PickerReady {
                    method: job.method,
                    picker: Arc::clone(&picker),
                });
                if job.cancel.load(Ordering::SeqCst) {
                    finish(tx, job.id, AnalysisResult::Cancelled);
                    return;
                }
                picker
            }
            Err(message) => {
                finish(tx, job.id, AnalysisResult::Pick(Err(message)));
                return;
            }
        }
    };
    let instruments = match group_traces(&job.traces, Some(job.window), &GroupConfig::default()) {
        Ok(instruments) => instruments,
        Err(err) => {
            finish(tx, job.id, AnalysisResult::Pick(Err(error_text(err))));
            return;
        }
    };
    if instruments.is_empty() {
        finish(
            tx,
            job.id,
            AnalysisResult::Pick(Err(missing_message(&job.channels))),
        );
        return;
    }
    if job.cancel.load(Ordering::SeqCst) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    let total = as_u32(instruments.len());
    // The only count message: after it, each finished instrument's row
    // message is its count (`on_station`'s counts, sent from several threads,
    // could overtake one another and the rows).
    report(tx, job.id, "picking", 0, total);
    let index = StationIndex::new(job.stations);
    let id = job.id;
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
        Some(&index),
        None,
        &AutoPickConfig {
            keep_curves: false,
            ..AutoPickConfig::default()
        },
        &PickControl {
            on_station: None,
            cancel: Some(&job.cancel),
            on_start: Some(&on_start),
            on_position: Some(&on_position),
            on_finish: Some(&on_finish),
            on_failure: Some(&on_failure),
        },
    );
    if picked.cancelled || job.cancel.load(Ordering::SeqCst) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    report(tx, job.id, "associating", 0, 0);
    if job.cancel.load(Ordering::SeqCst) {
        finish(tx, job.id, AnalysisResult::Cancelled);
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
        curves: None,
        cancel: Some(&job.cancel),
    };
    let mut progress = |stage: &str, done: u32, total: u32| report(tx, id, stage, done, total);
    let result = integrate(&mut workspace, picked.picks, &window, &ctx, &mut progress);
    if job.cancel.load(Ordering::SeqCst) {
        finish(tx, id, AnalysisResult::Cancelled);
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
    if cancelled_during(job.delay, &job.cancel) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    let stations = StationIndex::new(job.stations.clone());
    let located = locate_with_model(
        &job.event,
        &stations,
        &job.model,
        &LocateConfig::default(),
        job.start,
    );
    if job.cancel.load(Ordering::SeqCst) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    match located {
        Ok(origin) => {
            let arrivals = theoretical_arrivals(&job.model, &origin.hypo, &stations)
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
            let (magnitudes, diagnostics, cmt) =
                if !job.traces.is_empty() && !job.cancel.load(Ordering::SeqCst) {
                    let mut located_event = job.event;
                    located_event.origin = Some(origin.clone());
                    let mut mag_stations = job.stations;
                    enrich_stations_from_response_db(&mut mag_stations, origin.hypo.time);
                    let gf_store = crate::assets::load_gf_store(job.data_dir.as_deref());
                    compute_magnitudes_full(
                        &located_event,
                        &mag_stations,
                        &job.traces,
                        job.mag_model
                            .as_ref()
                            .map(|m| m as &dyn qn_velocity::TravelTimeModel),
                        &[],
                        &MagnitudeConfig::default(),
                        gf_store.as_deref(),
                    )
                } else {
                    (Vec::new(), Vec::new(), None)
                };
            if job.cancel.load(Ordering::SeqCst) {
                finish(tx, job.id, AnalysisResult::Cancelled);
                return;
            }
            finish(
                tx,
                job.id,
                AnalysisResult::Locate(Ok(Box::new(Located {
                    origin,
                    arrivals,
                    fallback_1d: job.fallback_1d,
                    magnitudes,
                    diagnostics,
                    cmt,
                }))),
            );
        }
        Err(err) => finish(tx, job.id, AnalysisResult::Locate(Err(error_text(err)))),
    }
}

fn run_magnitude_job(job: MagnitudeJob, tx: &Sender<Msg>) {
    if cancelled_during(job.delay, &job.cancel) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    let mut stations = job.stations;
    if let Some(origin) = job.event.origin.as_ref() {
        enrich_stations_from_response_db(&mut stations, origin.hypo.time);
    }
    let gf_store = crate::assets::load_gf_store(job.data_dir.as_deref());
    let (magnitudes, diagnostics, cmt) = compute_magnitudes_full(
        &job.event,
        &stations,
        &job.traces,
        Some(&job.model),
        &[],
        &MagnitudeConfig::default(),
        gf_store.as_deref(),
    );
    if job.cancel.load(Ordering::SeqCst) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    finish(
        tx,
        job.id,
        AnalysisResult::Magnitudes {
            magnitudes,
            diagnostics,
            cmt,
        },
    );
}

fn as_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn model_choice(name: &str, station_terms: bool) -> Result<ModelChoice, MessageView> {
    let name = if name.trim().is_empty() {
        "taiwan_h14_1d"
    } else {
        name.trim()
    };
    let model = BundledModel::from_name(name)
        .ok_or_else(|| MessageView::new("event.unknown_model").arg("name", name))?;
    Ok(ModelChoice::new(model).with_terms(station_terms))
}
