//! Tsunami simulations beside the live engine ([`qn_tsunami`]).
//!
//! One simulation runs at a time and the others wait in a queue. It has a
//! thread and a rayon pool of its own, so the monitor's picking, the frames
//! and the interface keep theirs. Commands do not go through the engine
//! thread: neither side waits for the other. The results stay in memory until
//! their run is closed.

mod eta;
mod field;
mod prefill;
mod report;
mod views;
mod world;

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use qn_tsunami::model::recommend;
use qn_tsunami::outcome::Frame;
use qn_tsunami::resolve::estimate_steps;
use qn_tsunami::run::Watch;
use qn_tsunami::{Error, ModelId, Outcome, Progress, Request, Setup, Stage, World};

use crate::EngineEvent;
use crate::memory::list_bytes;

use self::eta::Rate;
use self::field::{Keep, picture};
use self::views::Finished;
use self::world::{Places, download_bytes};

pub use self::field::TsunamiField;
pub(crate) use self::prefill::{UNKNOWN_EVENT, request_of};
pub use self::views::{
    TsunamiCatalog, TsunamiDataState, TsunamiDataView, TsunamiErrorView, TsunamiEtaOf,
    TsunamiLimits, TsunamiOutcomeView, TsunamiPrefill, TsunamiResolution, TsunamiRunView,
    TsunamiState, TsunamiView,
};

/// A command names a run that is not there.
pub const UNKNOWN_RUN: &str = "unknown_run";
/// The run has no such result, or not yet.
pub const NOT_READY: &str = "not_ready";
/// The engine is shutting down.
const STOPPED: &str = "engine has stopped";

/// Progress is told at this pace, except a new stage or the end of one.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Runs one simulation. [`qn_tsunami::run()`] in the app.
type RunFn =
    dyn Fn(&Setup, &World, &mut dyn Watch, &AtomicBool) -> Result<Outcome, Error> + Send + Sync;
/// Opens the data. [`Places::load`] in the app.
type LoadFn = dyn Fn(&mut dyn FnMut(u64, u64), &AtomicBool) -> Result<World, String> + Send + Sync;

/// The simulations of one engine. Clones are the same simulations.
#[derive(Clone)]
pub struct Tsunami(Arc<Shared>);

struct Shared {
    data_dir: Option<PathBuf>,
    run: Box<RunFn>,
    load: Box<LoadFn>,
    state: Mutex<State>,
    /// The data came or failed, or a run was cancelled.
    changed: Condvar,
}

struct State {
    /// `None` once the engine has stopped. Notices are sent under the lock, so
    /// they arrive in the order of the changes.
    events: Option<Sender<EngineEvent>>,
    last_id: u64,
    runs: Vec<Run>,
    worker: Option<JoinHandle<()>>,
    /// The worker has a run in hand or is looking for the next one.
    working: bool,
    stop_loading: Arc<AtomicBool>,
    data: Data,
    /// Bytes of the data that were fetched, and of all of it.
    fetched: (u64, u64),
    /// Seconds each model took for one unit of [`Cost::work`] the last time.
    paces: HashMap<ModelId, f64>,
}

enum Data {
    Idle,
    Loading,
    Ready(Arc<World>),
    Failed(String),
}

struct Run {
    id: u64,
    request: Request,
    name: Option<String>,
    model: ModelId,
    state: TsunamiState,
    error: Option<TsunamiErrorView>,
    cancel: Arc<AtomicBool>,
    started: Option<Instant>,
    ended: Option<Instant>,
    stage: Option<Stage>,
    done: u64,
    total: u64,
    simulated_s: f64,
    eta_s: Option<f64>,
    frame: usize,
    /// The last moment of the wave field, while it runs.
    newest: Option<Arc<Frame>>,
    finished: Option<Arc<Finished>>,
}

impl Run {
    fn is_open(&self) -> bool {
        matches!(self.state, TsunamiState::Queued | TsunamiState::Running)
    }

    fn end(&mut self, state: TsunamiState) {
        self.state = state;
        self.ended = Some(Instant::now());
        self.stage = None;
        self.eta_s = None;
        self.newest = None;
    }

    fn view(&self) -> TsunamiRunView {
        let elapsed = self.started.map_or(Duration::ZERO, |start| {
            self.ended.unwrap_or_else(Instant::now) - start
        });
        TsunamiRunView {
            id: self.id,
            state: self.state,
            error: self.error.clone(),
            name: self.name.clone(),
            model: self.model,
            stage: self.stage,
            done: self.done,
            total: self.total,
            simulated_s: self.simulated_s,
            elapsed_s: elapsed.as_secs_f64(),
            eta_s: self.eta_s,
            eta_of: match self.stage {
                Some(Stage::Bathymetry | Stage::Source) => TsunamiEtaOf::Stage,
                Some(Stage::Solve | Stage::Results) | None => TsunamiEtaOf::Run,
            },
            frame: self.frame,
        }
    }
}

impl State {
    fn run(&self, id: u64) -> Option<&Run> {
        self.runs.iter().find(|run| run.id == id)
    }

    /// The run `id` while it runs; not when it was cancelled or closed.
    fn running(&mut self, id: u64) -> Option<&mut Run> {
        self.runs
            .iter_mut()
            .find(|run| run.id == id && run.state == TsunamiState::Running)
    }

    fn view(&self) -> TsunamiView {
        let (state, error) = match &self.data {
            Data::Idle => (TsunamiDataState::Idle, None),
            Data::Loading => (TsunamiDataState::Loading, None),
            Data::Ready(world) => (TsunamiDataState::Ready, lacks(world)),
            Data::Failed(text) => (TsunamiDataState::Failed, Some(text.clone())),
        };
        TsunamiView {
            runs: self.runs.iter().map(Run::view).collect(),
            data: TsunamiDataView {
                state,
                done: self.fetched.0,
                total: self.fetched.1,
                error,
            },
        }
    }

    fn tell(&self) {
        if let Some(events) = &self.events {
            let _ = events.send(EngineEvent::Tsunami(self.view()));
        }
    }
}

impl Tsunami {
    /// The simulations' data is under `data_dir`; nothing is downloaded unless
    /// `online`.
    pub(crate) fn new(data_dir: Option<&Path>, online: bool, events: Sender<EngineEvent>) -> Self {
        let places = Places::new(data_dir, online);
        Self::with(
            data_dir.map(Path::to_path_buf),
            Box::new(qn_tsunami::run),
            Box::new(move |progress, cancel| places.load(progress, cancel)),
            events,
        )
    }

    fn with(
        data_dir: Option<PathBuf>,
        run: Box<RunFn>,
        load: Box<LoadFn>,
        events: Sender<EngineEvent>,
    ) -> Self {
        Self(Arc::new(Shared {
            data_dir,
            run,
            load,
            state: Mutex::new(State {
                events: Some(events),
                last_id: 0,
                runs: Vec::new(),
                worker: None,
                working: false,
                stop_loading: Arc::new(AtomicBool::new(false)),
                data: Data::Idle,
                fetched: (0, 0),
                paces: HashMap::new(),
            }),
            changed: Condvar::new(),
        }))
    }

    pub fn catalog(&self) -> TsunamiCatalog {
        TsunamiCatalog::new()
    }

    pub fn view(&self) -> TsunamiView {
        self.0.lock().view()
    }

    /// Whether a run goes on or waits.
    pub fn is_busy(&self) -> bool {
        self.0.lock().runs.iter().any(Run::is_open)
    }

    /// Loads the data every run needs, unless all of it is there or on its way.
    pub fn prepare(&self) {
        let mut state = self.0.lock();
        if matches!(&state.data, Data::Ready(world) if !world.missing.is_empty()) {
            state.data = Data::Idle;
        }
        self.load(&mut state, true);
    }

    /// What `request` comes to. Without the data yet it is settled without
    /// the plates, and is worth asking again when the data is there.
    pub fn resolve(&self, request: &Request) -> TsunamiResolution {
        let (world, paces) = {
            let mut state = self.0.lock();
            self.load(&mut state, false);
            (state.world(), state.paces.clone())
        };
        let setup = qn_tsunami::resolve(request, world.as_deref());
        let place = match &setup {
            Ok(setup) => Some((setup.lat, setup.lon)),
            Err(_) => {
                let source = &request.source;
                source
                    .lat
                    .zip(source.lon)
                    .map(|(lat, lon)| (lat.value, lon.value))
            }
        };
        let suits = place.map(|(lat, lon)| recommend(lat, lon));
        let mut resolution = TsunamiResolution {
            setup: None,
            error: None,
            recommended: suits.map(|(model, _)| model),
            recommended_reason: suits.map_or("", |(_, reason)| reason),
            cells: 0,
            steps: None,
            estimate_s: None,
            download_bytes: None,
        };
        match setup {
            Ok(setup) => {
                let cost = Cost::of(&setup, world.as_deref());
                resolution.cells = cost.cells;
                resolution.steps = Some(cost.steps);
                resolution.download_bytes = world.map(|world| download_bytes(&world, &setup));
                resolution.estimate_s = paces.get(&setup.model).map(|pace| pace * cost.work());
                resolution.setup = Some(setup);
            }
            Err(err) => resolution.error = Some(err.into()),
        }
        resolution
    }

    /// Puts `request` in the queue and returns the id of its run.
    pub fn start(&self, request: Request) -> Result<u64, String> {
        let mut state = self.0.lock();
        if state.events.is_none() {
            return Err(STOPPED.into());
        }
        let setup = qn_tsunami::resolve(&request, state.world().as_deref())
            .map_err(|err| err.to_string())?;
        self.load(&mut state, true);
        state.last_id += 1;
        let id = state.last_id;
        state.runs.push(Run {
            id,
            request,
            name: setup.name,
            model: setup.model,
            state: TsunamiState::Queued,
            error: None,
            cancel: Arc::new(AtomicBool::new(false)),
            started: None,
            ended: None,
            stage: None,
            done: 0,
            total: 0,
            simulated_s: 0.0,
            eta_s: None,
            frame: 0,
            newest: None,
            finished: None,
        });
        if !state.working {
            let shared = Arc::clone(&self.0);
            let worker = std::thread::Builder::new()
                .name("qn-tsunami".into())
                .spawn(move || shared.work());
            match worker {
                Ok(worker) => {
                    state.worker = Some(worker);
                    state.working = true;
                }
                Err(err) => {
                    state.runs.pop();
                    return Err(format!("cannot start a thread: {err}"));
                }
            }
        }
        state.tell();
        Ok(id)
    }

    /// Stops a run that goes on or waits; others are left as they are.
    pub fn cancel(&self, id: u64) {
        let mut state = self.0.lock();
        let Some(run) = state.runs.iter_mut().find(|r| r.id == id && r.is_open()) else {
            return;
        };
        run.cancel.store(true, Ordering::Relaxed);
        run.end(TsunamiState::Cancelled);
        state.tell();
        self.0.changed.notify_all();
    }

    /// Stops a run and forgets it with its results.
    pub fn close(&self, id: u64) {
        self.close_where(|run| run.id == id);
    }

    /// [`Self::close`] for every run. Does not wait for the one that goes on.
    pub fn close_all(&self) {
        self.close_where(|_| true);
    }

    fn close_where(&self, closed: impl Fn(&Run) -> bool) {
        let mut state = self.0.lock();
        let (gone, kept): (Vec<Run>, Vec<Run>) = state.runs.drain(..).partition(closed);
        state.runs = kept;
        if gone.is_empty() {
            return;
        }
        for run in &gone {
            run.cancel.store(true, Ordering::Relaxed);
        }
        state.tell();
        self.0.changed.notify_all();
        drop(state);
        // The fields are given back outside the lock.
        drop(gone);
    }

    /// What run `id` was started with; `None` when it was closed.
    pub fn request(&self, id: u64) -> Option<Request> {
        self.0.lock().run(id).map(|run| run.request.clone())
    }

    /// The result of a finished run without its fields.
    pub fn outcome(&self, id: u64) -> Result<TsunamiOutcomeView, String> {
        self.finished(id).map(TsunamiOutcomeView)
    }

    fn finished(&self, id: u64) -> Result<Arc<Finished>, String> {
        let state = self.0.lock();
        let run = state.run(id).ok_or(UNKNOWN_RUN)?;
        Ok(run.finished.clone().ok_or(NOT_READY)?)
    }

    /// A field of a run as a picture in Web Mercator: eight `f64` (west, east,
    /// south, north, width, height, the time in seconds or `NAN`, 0), then
    /// `width × height` `f32` from the north-west, all little-endian; `NAN`
    /// is no value. The surface is there from the first moment on, for the
    /// outer grid; `frame` picks a moment of it, the last without one. While
    /// the run goes on only the last is kept.
    pub fn field(
        &self,
        id: u64,
        field: TsunamiField,
        grid: usize,
        frame: Option<usize>,
    ) -> Result<Vec<u8>, String> {
        let (finished, newest) = {
            let state = self.0.lock();
            let run = state.run(id).ok_or(UNKNOWN_RUN)?;
            let newest = run
                .newest
                .clone()
                .filter(|_| frame.is_none_or(|k| k + 1 == run.frame));
            (run.finished.clone(), newest)
        };
        if field == TsunamiField::Surface {
            let kept = finished.as_ref().map(|f| &f.outcome.frames);
            let moment = match (kept, frame) {
                (Some(frames), Some(k)) => frames.get(k),
                (Some(frames), None) => frames.last(),
                (None, _) => newest.as_deref(),
            };
            let moment = moment.filter(|_| grid == 0).ok_or(NOT_READY)?;
            return Ok(picture(&moment.eta, Keep::Largest, |_| true, moment.time_s));
        }
        let finished = finished.ok_or(NOT_READY)?;
        let g = finished.outcome.grids.get(grid).ok_or(NOT_READY)?;
        // Speed and lowest water have a value on dry land too.
        let wet = |k: usize| g.max_eta.data[k].is_finite();
        let sea = |k: usize| g.depth.data[k] > 0.0;
        let whole = |values| picture(values, Keep::Largest, |_| true, f64::NAN);
        Ok(match field {
            TsunamiField::Surface => unreachable!("answered above"),
            TsunamiField::MaxEta => whole(&g.max_eta),
            TsunamiField::MinEta => picture(&g.min_eta, Keep::Largest, wet, f64::NAN),
            TsunamiField::ArrivalS => picture(&g.arrival_s, Keep::First, |_| true, f64::NAN),
            TsunamiField::MaxSpeed => picture(&g.max_speed, Keep::Largest, wet, f64::NAN),
            TsunamiField::Uplift => whole(&g.uplift),
            TsunamiField::Initial => picture(&g.initial, Keep::Largest, sea, f64::NAN),
            TsunamiField::Depth => whole(&g.depth),
        })
    }

    /// The report picture of a finished run as PNG, times at `tz_offset_secs`
    /// from UTC. Drawn where it is called.
    pub fn render_png(
        &self,
        id: u64,
        theme: qn_report::Theme,
        tz_offset_secs: i32,
        version: &str,
    ) -> Result<Vec<u8>, String> {
        let finished = self.finished(id)?;
        let fonts = crate::assets::load_report_fonts(self.0.data_dir.as_deref())?;
        report::render(&finished.outcome, theme, &fonts, tz_offset_secs, version)
    }

    /// Bytes of the fields that are kept, and whether a run goes on, whose own
    /// arrays are not counted.
    pub(crate) fn memory(&self) -> (usize, bool) {
        let state = self.0.lock();
        let bytes = state.runs.iter().map(|run| {
            let newest = run.newest.as_ref().map_or(0, |f| list_bytes(&f.eta.data));
            newest + run.finished.as_ref().map_or(0, |f| f.bytes)
        });
        (bytes.sum(), state.working)
    }

    /// Stops every run and waits for its thread. Nothing is told after it. The
    /// thread that loads the data is left to end alone: a download may
    /// notice after 20 s only, and a file is written as a whole or not at all.
    pub(crate) fn shutdown(&self) {
        let worker = {
            let mut state = self.0.lock();
            state.events = None;
            state.stop_loading.store(true, Ordering::Relaxed);
            for run in &state.runs {
                run.cancel.store(true, Ordering::Relaxed);
            }
            state.runs.clear();
            self.0.changed.notify_all();
            state.worker.take()
        };
        if let Some(worker) = worker {
            let _ = worker.join();
        }
    }

    /// Starts to load the data when nobody did, and with `again` also when it
    /// failed.
    fn load(&self, state: &mut State, again: bool) {
        let due = match state.data {
            Data::Idle => true,
            Data::Failed(_) => again,
            Data::Loading | Data::Ready(_) => false,
        };
        if !due || state.events.is_none() {
            return;
        }
        let shared = Arc::clone(&self.0);
        let cancel = Arc::clone(&state.stop_loading);
        let loader = std::thread::Builder::new()
            .name("qn-tsunami-data".into())
            .spawn(move || shared.load_data(&cancel));
        state.fetched = (0, 0);
        state.data = match loader {
            Ok(_) => Data::Loading,
            Err(err) => Data::Failed(format!("cannot start a thread: {err}")),
        };
        state.tell();
    }
}

impl State {
    fn world(&self) -> Option<Arc<World>> {
        match &self.data {
            Data::Ready(world) => Some(Arc::clone(world)),
            Data::Idle | Data::Loading | Data::Failed(_) => None,
        }
    }
}

/// The run a worker has in hand.
struct Job {
    id: u64,
    request: Request,
    cancel: Arc<AtomicBool>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn load_data(&self, cancel: &AtomicBool) {
        let mut told = Instant::now();
        let mut progress = |done: u64, total: u64| {
            let mut state = self.lock();
            state.fetched = (done, total);
            if told.elapsed() >= PROGRESS_INTERVAL {
                told = Instant::now();
                state.tell();
            }
        };
        let loaded = catch_unwind(AssertUnwindSafe(|| (self.load)(&mut progress, cancel)))
            .unwrap_or_else(|_| Err("reading the data stopped short".into()));
        let mut state = self.lock();
        state.data = match loaded {
            Ok(world) => Data::Ready(Arc::new(world)),
            Err(text) => {
                log::warn!("tsunami data: {text}");
                Data::Failed(text)
            }
        };
        state.tell();
        self.changed.notify_all();
    }

    /// Works until the queue is empty.
    fn work(&self) {
        while let Some(job) = self.next_job() {
            let result = catch_unwind(AssertUnwindSafe(|| self.simulate(&job)))
                .unwrap_or_else(|_| Err(TsunamiErrorView::new("internal", "the solver panicked")));
            let mut state = self.lock();
            let Some(run) = state.running(job.id) else {
                continue;
            };
            match result {
                Ok(finished) => {
                    run.end(TsunamiState::Done);
                    run.done = run.total;
                    run.frame = finished.outcome.frames.len();
                    run.finished = Some(Arc::new(finished));
                }
                Err(err) => {
                    log::warn!("tsunami run {}: {}", job.id, err.message);
                    run.end(TsunamiState::Failed);
                    run.error = Some(err);
                }
            }
            state.tell();
        }
    }

    fn next_job(&self) -> Option<Job> {
        let mut state = self.lock();
        let next = state
            .runs
            .iter_mut()
            .find(|run| run.state == TsunamiState::Queued);
        let Some(run) = next else {
            state.working = false;
            return None;
        };
        run.state = TsunamiState::Running;
        run.started = Some(Instant::now());
        run.stage = Some(Stage::Bathymetry);
        let job = Job {
            id: run.id,
            request: run.request.clone(),
            cancel: Arc::clone(&run.cancel),
        };
        state.tell();
        Some(job)
    }

    fn simulate(&self, job: &Job) -> Result<Finished, TsunamiErrorView> {
        let world = self.wait_for_data(&job.cancel)?;
        // Once more: the plates may not have been there when it was started.
        let setup = qn_tsunami::resolve(&job.request, Some(&world))?;
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(solver_threads())
            .thread_name(|i| format!("qn-tsunami-{i}"))
            .build()
            .map_err(|err| TsunamiErrorView::new("internal", err.to_string()))?;
        let mut watcher = Watcher::new(self, job.id, download_bytes(&world, &setup));
        let outcome = pool.install(|| (self.run)(&setup, &world, &mut watcher, &job.cancel))?;
        if let Some(began) = watcher.depths_ready {
            let pace = began.elapsed().as_secs_f64() / Cost::of(&setup, Some(&world)).work();
            self.lock().paces.insert(setup.model, pace);
        }
        Ok(Finished::new(job.id, outcome))
    }

    fn wait_for_data(&self, cancel: &AtomicBool) -> Result<Arc<World>, TsunamiErrorView> {
        let mut state = self.lock();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled.into());
            }
            match &state.data {
                Data::Ready(world) => return Ok(Arc::clone(world)),
                Data::Failed(text) => return Err(TsunamiErrorView::new("data", text.clone())),
                Data::Idle | Data::Loading => {
                    state = self
                        .changed
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }
}

/// Follows one run for the interface.
struct Watcher<'a> {
    shared: &'a Shared,
    id: u64,
    stage: Option<Stage>,
    rate: Rate,
    /// Units of the stage that earlier rounds counted: the bathymetry counts
    /// from 0 for each grid.
    before: u64,
    /// Units done and in all of this round.
    round: (u64, u64),
    /// Bytes of depths that all grids together need: the bathymetry itself
    /// tells only of the grid it is at.
    download: u64,
    heard: Instant,
    told: Instant,
    /// When the bathymetry was there and the work of this machine began.
    depths_ready: Option<Instant>,
}

impl<'a> Watcher<'a> {
    fn new(shared: &'a Shared, id: u64, download: u64) -> Self {
        let now = Instant::now();
        Self {
            shared,
            id,
            stage: None,
            rate: Rate::new(now),
            before: 0,
            round: (0, 0),
            download,
            heard: now,
            told: now,
            depths_ready: None,
        }
    }
}

impl Watch for Watcher<'_> {
    fn progress(&mut self, p: Progress) {
        let now = Instant::now();
        let new_stage = self.stage != Some(p.stage);
        if new_stage {
            self.stage = Some(p.stage);
            // A stage that tells of its first units when they are done began
            // where the one before it ended.
            self.rate = Rate::new(if p.done == 0 { now } else { self.heard });
            self.before = 0;
            if p.stage != Stage::Bathymetry {
                self.depths_ready.get_or_insert(self.heard);
            }
        } else {
            let (done, total) = self.round;
            // The next round. Else fewer bytes than before are those of a tile
            // that begins again.
            if p.total != total || (p.done < done && done == total) {
                self.before += done;
                // What a grid could not get does not come any more.
                self.download = self.download.saturating_sub(total - done);
            }
        }
        self.round = (p.done, p.total);
        self.heard = now;
        let done = self.before + p.done;
        let total = match (p.total, p.stage) {
            (0, _) => 0,
            (total, Stage::Bathymetry) => (self.before + total).max(self.download),
            (total, _) => self.before + total,
        };
        self.rate.note(now, done, p.active);
        let eta_s = self.rate.left_s(now, total);
        let tell = new_stage || done == total || now - self.told >= PROGRESS_INTERVAL;
        let mut state = self.shared.lock();
        let Some(run) = state.running(self.id) else {
            return;
        };
        run.stage = Some(p.stage);
        run.done = done;
        run.total = total;
        run.simulated_s = p.simulated_s;
        run.eta_s = eta_s;
        if tell {
            self.told = now;
            state.tell();
        }
    }

    fn frame(&mut self, frame: &Frame) {
        let frame = Arc::new(frame.clone());
        if let Some(run) = self.shared.lock().running(self.id) {
            run.newest = Some(frame);
            run.frame += 1;
        }
    }
}

/// What is not there although the data was loaded.
fn lacks(world: &World) -> Option<String> {
    let files: Vec<&str> = world.missing.iter().map(|pack| pack.file).collect();
    (!files.is_empty()).then(|| format!("not there: {}", files.join(", ")))
}

/// What a run comes to, before it has begun.
struct Cost {
    cells: u64,
    steps: u64,
}

impl Cost {
    fn of(setup: &Setup, world: Option<&World>) -> Self {
        Self {
            cells: setup.grids.iter().map(|g| (g.nx * g.ny) as u64).sum(),
            steps: estimate_steps(setup, world.map(|w| &w.bathymetry)) as u64,
        }
    }

    /// Steps of one cell. Not all cells work in every step, and finer grids
    /// have more steps than the outer one: the pace of an earlier run has both
    /// in it.
    fn work(&self) -> f64 {
        self.cells as f64 * self.steps as f64
    }
}

/// Threads of the solver: the fast cores but two, which stay free for the
/// live work and the interface.
fn solver_threads() -> usize {
    fast_cores().saturating_sub(2).max(1)
}

#[cfg(target_os = "macos")]
fn fast_cores() -> usize {
    let mut cores: libc::c_int = 0;
    let mut size = size_of_val(&cores);
    // SAFETY: the name ends with a zero, and `size` is the room at `cores`.
    let failed = unsafe {
        libc::sysctlbyname(
            c"hw.perflevel0.logicalcpu".as_ptr(),
            (&raw mut cores).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    } != 0;
    match usize::try_from(cores) {
        Ok(cores) if !failed && cores > 0 => cores,
        // One kind of core.
        _ => all_cores(),
    }
}

#[cfg(not(target_os = "macos"))]
fn fast_cores() -> usize {
    all_cores()
}

fn all_cores() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

#[cfg(test)]
mod tests;
