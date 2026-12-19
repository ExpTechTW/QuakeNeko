//! Analysis jobs: auto-pick, locate and magnitudes on the analysis thread.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use qn_core::{Epoch, Event, Hypocenter, Nslc, Origin, Station, StationId, Trace};
use qn_locate::LocateConfig;
use qn_magnitude::MagnitudeConfig;
use qn_picker::{PhaseNet, PhaseNetConfig};
use qn_pipeline::autopick::{AutoPickConfig, PickControl, auto_pick_with};
use qn_pipeline::grouping::{GroupConfig, group_traces};
use qn_pipeline::locate::{
    DeskLocation, locate_chosen_or_global, locate_with_model, theoretical_arrivals,
};
use qn_pipeline::magnitude::{
    MagnitudeOutcome, MagnitudeTravelTimes, compute_magnitudes_full, located_globally,
};
use qn_pipeline::models::{ModelChoice, ResolvedModel};
use qn_pipeline::stations::StationIndex;
use qn_pipeline::workflow::AutoLocateConfig;
use qn_velocity::{BundledModel, Role};

use crate::auto::{AutoContext, AutoWindow, integrate};
use crate::event::{
    AutoOutcome, ChannelFill, MessageView, RowUpdate, WindowData, classify_window, missing_message,
    settled_count,
};
use crate::frame::ArrivalMark;
use crate::stations::enrich_stations_from_response_db;
use crate::store::Coverage;
use crate::workspace::Workspace;

use super::{Actor, Msg, PROGRESS_INTERVAL, error_text, table_view};

pub(super) struct ActiveJob {
    id: u64,
    pub(super) cancel: Arc<AtomicBool>,
    /// Channels that settled empty when auto-pick started. Noted if the pick is kept.
    missing: Vec<Nslc>,
    /// The event a locate or magnitude job works on.
    target: Option<String>,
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
}

impl AnalysisJob {
    fn head(&self) -> &JobHeader {
        match self {
            Self::Pick(job) => &job.head,
            Self::Locate(job) => &job.head,
            Self::Magnitudes(job) => &job.head,
        }
    }
}

/// What every job carries: its id, its cancel flag and the test delay
/// before it starts.
pub(super) struct JobHeader {
    id: u64,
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
    /// The global model tried beside it ([`locate_chosen_or_global`]); the
    /// magnitudes' windows beyond the regional reach, or everywhere when the
    /// global solution is kept ([`MagnitudeTravelTimes`]).
    global: Option<Box<ResolvedModel>>,
    /// The magnitudes' regional model (the catalogue's default 1-D).
    mag_model: Option<Box<ResolvedModel>>,
    data_dir: Option<PathBuf>,
    start: Option<Hypocenter>,
    fallback_1d: bool,
}

pub(super) struct MagnitudeJob {
    head: JobHeader,
    event: Event,
    stations: Vec<Station>,
    traces: Vec<Trace>,
    /// The regional model (the catalogue's default 1-D).
    model: ResolvedModel,
    /// The desk's global table (AK135): the windows beyond the regional
    /// reach, or every station's when the origin was located in a global
    /// table ([`MagnitudeTravelTimes`]).
    global: Option<Box<ResolvedModel>>,
    data_dir: Option<PathBuf>,
}

pub(super) enum AnalysisResult {
    Cancelled,
    Pick(Result<AutoOutcome, MessageView>),
    Locate(Result<Box<Located>, MessageView>),
    Magnitudes(MagnitudeOutcome),
}

pub(super) struct Located {
    origin: Origin,
    arrivals: Vec<(String, ArrivalMark)>,
    fallback_1d: bool,
    /// The note when the global model's solution was kept.
    global: Option<MessageView>,
    magnitudes: MagnitudeOutcome,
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
            self.say(why);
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
        if !self.session.autopick || self.active.is_some() {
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
                self.fail(message);
            }
            WindowData::Ready { missing } => {
                if self.stations.is_empty() {
                    self.reset_progress_gate();
                    self.fail(MessageView::new("event.no_station_coordinates"));
                    return;
                }
                self.session.autopick = false;
                self.finish_loading(now);
                self.start_pick(missing);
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
        self.say(MessageView::new("event.busy"));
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
        if self.session.autopick || self.session.magnitudes_waiting || self.session.is_busy() {
            self.reset_progress_gate();
            self.session.finish_cancelled();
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
        let cancelled = job.cancelled();
        let ActiveJob {
            missing, target, ..
        } = job;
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
                self.viewports.note_event();
                self.emit_event();
                self.emit_frames();
            }
            AnalysisResult::Locate(Err(message)) => {
                self.fail(message);
            }
            AnalysisResult::Magnitudes(outcome) => {
                self.session.set_magnitudes_and_cmt_for(&target, outcome);
                if !missing.is_empty() {
                    self.session.note(missing_message(&missing));
                }
                self.emit_event();
            }
        }
    }

    pub(super) fn store_picker(&mut self, picker: Arc<PhaseNet>) {
        if self.phasenet.is_none() {
            self.phasenet = Some(picker);
        }
    }

    fn next_job(&mut self) -> JobHeader {
        self.job_seq = self.job_seq.wrapping_add(1);
        JobHeader {
            id: self.job_seq,
            cancel: Arc::new(AtomicBool::new(false)),
            delay: self.cfg.job_delay,
        }
    }

    fn launch(&mut self, missing: Vec<Nslc>, job: AnalysisJob) {
        let target = match &job {
            AnalysisJob::Pick(_) => None,
            AnalysisJob::Locate(_) | AnalysisJob::Magnitudes(_) => {
                Some(self.session.current_id().to_string())
            }
        };
        let head = job.head();
        self.active = Some(ActiveJob {
            id: head.id,
            cancel: Arc::clone(&head.cancel),
            missing,
            target,
        });
        if self.analysis_tx.send(job).is_err() {
            self.active = None;
            self.reset_progress_gate();
            self.fail(MessageView::new("event.error").arg("text", "analysis worker has stopped"));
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
        let traces = self.window_traces();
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
        if let Some(why) = self.session.locate_block() {
            self.say(why);
            return;
        }
        let choice = match model_choice(&model, station_terms) {
            Ok(choice) => choice,
            Err(err) => {
                self.say(err);
                return;
            }
        };
        let start = self.session.start();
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
        let traces = self.locate_traces(&event);
        let mag_model = self.resolve_1d().ok().map(Box::new);
        let data_dir = self.cfg.data_dir.clone();
        self.session.mark_pending("locating");
        self.update_progress("locating", 0, 0);
        let job = AnalysisJob::Locate(LocateJob {
            head: self.next_job(),
            event,
            stations,
            traces,
            model: resolved,
            global,
            mag_model,
            data_dir,
            start,
            fallback_1d,
        });
        self.launch(Vec::new(), job);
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
    /// The windows come from the catalogue's default 1-D model out to
    /// [`qn_pipeline::magnitude::REGIONAL_TT_MAX_KM`] and AK135 beyond, or
    /// AK135 everywhere for an origin located in a global table.
    fn start_magnitudes(&mut self, missing: Vec<Nslc>) {
        let resolved = match self.resolve_1d() {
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
        let event = self.session.event();
        let stations = self.stations.clone();
        let traces = self.locate_traces(&event);
        self.session.mark_pending("magnitudes");
        self.update_progress("magnitudes", 0, 0);
        let job = AnalysisJob::Magnitudes(MagnitudeJob {
            head: self.next_job(),
            event,
            stations,
            traces,
            model: resolved,
            global,
            data_dir: self.cfg.data_dir.clone(),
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

/// `true` when the job was cancelled; it has then reported so.
fn stopped(tx: &Sender<Msg>, job: &JobHeader) -> bool {
    let stop = job.cancelled();
    if stop {
        finish(tx, job.id, AnalysisResult::Cancelled);
    }
    stop
}

/// Sits out the job's test delay first: `true` when it was cancelled
/// meanwhile; it has then reported so.
fn stopped_in_delay(tx: &Sender<Msg>, job: &JobHeader) -> bool {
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

fn load_picker() -> Result<Arc<PhaseNet>, MessageView> {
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
    let cfg = LocateConfig::default();
    // The chosen model and the global one, the solution the picks fit
    // better kept — the global one alone outside the chosen model's
    // validity; the chosen model alone when the global table is missing.
    let located =
        match job.global.as_deref() {
            Some(global) => locate_chosen_or_global(
                &job.event,
                &stations,
                &job.model,
                job.model.validity.as_ref(),
                global,
                &cfg,
                job.start,
            ),
            None => locate_with_model(&job.event, &stations, &job.model, &cfg, job.start).map(
                |origin| DeskLocation {
                    origin,
                    global: false,
                    outside: false,
                    chosen_misfit: None,
                    global_misfit: None,
                },
            ),
        };
    if stopped(tx, head) {
        return;
    }
    match located {
        Ok(desk) => {
            let note = global_note(&desk);
            let kept = match (job.global.as_deref(), desk.global) {
                (Some(global), true) => global,
                _ => &job.model,
            };
            let origin = desk.origin;
            let arrivals = theoretical_arrivals(kept, &origin.hypo, &stations)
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
                    job.mag_model
                        .as_deref()
                        .map(|m| m as &dyn qn_velocity::TravelTimeModel),
                    job.global
                        .as_deref()
                        .map(|m| m as &dyn qn_velocity::TravelTimeModel),
                    desk.global,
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
                    fallback_1d: job.fallback_1d && !desk.global,
                    global: note,
                    magnitudes,
                }))),
            );
        }
        Err(err) => finish(tx, head.id, AnalysisResult::Locate(Err(error_text(err)))),
    }
}

/// What the desk says when it kept the global model's solution: that the
/// event lies outside the chosen model's area, so the global model alone
/// was tried (`event.global_model_outside`, with its misfit); the model and
/// both misfits, s (`event.global_model`); or the model and its misfit when
/// the chosen model found no solution (`event.global_model_only`). `None`
/// when the chosen model's solution was kept (a kept global solution always
/// has a misfit).
fn global_note(desk: &DeskLocation) -> Option<MessageView> {
    if !desk.global {
        return None;
    }
    let seconds = |m: f64| format!("{m:.2}");
    let note = if desk.outside {
        MessageView::new("event.global_model_outside")
    } else if let Some(chosen) = desk.chosen_misfit {
        MessageView::new("event.global_model").arg("chosen", seconds(chosen))
    } else {
        MessageView::new("event.global_model_only")
    };
    Some(
        note.arg("model", &desk.origin.velocity_model)
            .arg("misfit", seconds(desk.global_misfit?)),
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
    let outcome = compute_magnitudes_full(
        &job.event,
        &stations,
        &job.traces,
        Some(&tt),
        &[],
        &MagnitudeConfig::default(),
        gf_store.as_deref(),
    );
    if stopped(tx, head) {
        return;
    }
    finish(tx, head.id, AnalysisResult::Magnitudes(outcome));
}

fn as_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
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
        actor.on_analysis_done(7, AnalysisResult::Magnitudes(MagnitudeOutcome::default()));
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
                global: None,
                mag_model: None,
                data_dir: None,
                start: None,
                fallback_1d: false,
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
                global: None,
                mag_model: None,
                data_dir: None,
                start: None,
                fallback_1d: false,
            },
            &tx,
        );
        assert_eq!(sent(&rx), [("locate failed event.error".to_string(), 5)]);
    }

    /// The note names the kept global model and both misfits, or says the
    /// chosen model found no solution, or that the event lies outside it;
    /// nothing when the chosen one is kept.
    #[test]
    fn the_global_note_gives_both_misfits() {
        let desk = |global: bool, chosen: Option<f64>| DeskLocation {
            origin: Origin {
                velocity_model: "AK135".into(),
                ..Origin::default()
            },
            global,
            outside: false,
            chosen_misfit: chosen,
            global_misfit: Some(0.8412),
        };
        let note = global_note(&desk(true, Some(3.2051))).unwrap();
        assert_eq!(note.key, "event.global_model");
        assert_eq!(note.args["model"], "AK135");
        assert_eq!(note.args["misfit"], "0.84");
        assert_eq!(note.args["chosen"], "3.21");
        let only = global_note(&desk(true, None)).unwrap();
        assert_eq!(only.key, "event.global_model_only");
        assert_eq!(only.args["misfit"], "0.84");
        assert!(!only.args.contains_key("chosen"));
        assert_eq!(global_note(&desk(false, Some(0.2))), None);
        let outside = global_note(&DeskLocation {
            outside: true,
            ..desk(true, None)
        })
        .unwrap();
        assert_eq!(outside.key, "event.global_model_outside");
        assert_eq!(outside.args["model"], "AK135");
        assert_eq!(outside.args["misfit"], "0.84");
        assert!(!outside.args.contains_key("chosen"));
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
            },
            &tx,
        );
        assert_eq!(sent(&rx), [("magnitudes".to_string(), 6)]);
    }

    #[test]
    fn a_job_the_worker_cannot_take_fails() {
        let (mut actor, rx) = actor();
        actor.start_magnitudes(Vec::new());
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
}
