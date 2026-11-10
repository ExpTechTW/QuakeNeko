//! The running engine: one thread owns the [`ChannelStore`].
//!
//! Commands, SeedLink packets, finished FDSN jobs, analysis progress and a
//! short tick all arrive on channels. The tick is the only place that calls
//! [`ChannelStore::next_requests`]. Archive reads, `INFO STREAMS` and the
//! earthquake catalogue run on a small worker pool. Auto-pick, locate and
//! magnitudes share one other thread, so a long job cannot stall downloads
//! or the frames. Every "now" comes from the [`EngineClock`] passed to
//! [`Engine::spawn`] — [`qn_net::NetClock`] in the app, [`ManualClock`] in tests.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, unbounded};

use qn_core::{
    Epoch, Event, Hypocenter, Magnitude, Nslc, Origin, Phase, Pick, Polarity, Station, StationId,
    Trace,
};
use qn_locate::LocateConfig;
use qn_magnitude::MagnitudeConfig;
use qn_net::{
    Area, DataRequest, EventQuery, EventSummary, FdsnClient, OrderBy, SeedLinkConfig,
    SeedLinkEvent, SeedLinkHandle, StationQuery, StreamInfo, StreamRequest, USGS_FDSN,
};
use qn_picker::{PhaseNet, PhaseNetConfig, Picker, StaLtaConfig, StaLtaPicker};
use qn_pipeline::assoc::{AssocConfig, assoc_stations, associate};
use qn_pipeline::autopick::{AutoPickConfig, PickControl, auto_pick_with};
use qn_pipeline::grouping::{GroupConfig, group_traces};
use qn_pipeline::locate::{locate_with_model, theoretical_arrivals};
use qn_pipeline::magnitude::compute_magnitudes;
use qn_pipeline::models::{ModelChoice, ModelRegistry, ResolvedModel, TableProgress};
use qn_pipeline::stations::StationIndex;
use qn_velocity::{BuildParams, BundledModel};

use crate::event::{
    AutoOutcome, EditResult, EventSession, EventView, MessageView, PickMethod, TableView,
    WindowData, channel_settled, classify_window, missing_message,
};
use crate::frame::ArrivalMark;
use crate::helicorder::{HelicorderSpec, Helicorders};
use crate::store::{ChannelStore, CoverageSpan, FetchError, FetchLimits, VisibleWindow};
use crate::time_axis::TimeView;
use crate::viewport::{
    DisplayOptions, RowKind, RowSpec, TimeWindow, ViewportSpec, Viewports, clamp_to_now,
};
use serde::Serialize;

/// How long the catalogue looks back from now.
const CATALOG_SPAN_S: f64 = 7.0 * 86_400.0;
/// A successful catalogue is fetched again once it is this old.
const CATALOG_REFRESH_S: f64 = 300.0;
/// First retry after a failed catalogue fetch. Doubles up to [`CATALOG_BACKOFF_MAX_S`].
const CATALOG_BACKOFF_MIN_S: f64 = 30.0;
const CATALOG_BACKOFF_MAX_S: f64 = 300.0;
/// Analyze window before a catalogue origin.
const CATALOG_PRE_S: f64 = 30.0;
/// Analyze window after a catalogue origin.
const CATALOG_POST_S: f64 = 150.0;

const DEFAULT_TICK: Duration = Duration::from_millis(200);
/// Progress notices are kept to this pace, except a stage change or a finished count.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Something the engine can ask for the current time. No sockets.
pub trait EngineClock: Send + Sync {
    fn now(&self) -> Epoch;
}

impl EngineClock for qn_net::NetClock {
    fn now(&self) -> Epoch {
        qn_net::NetClock::now(self)
    }
}

/// A clock tests set by hand. It never reads the wall clock.
#[derive(Debug)]
pub struct ManualClock {
    now: Mutex<Epoch>,
}

impl ManualClock {
    pub fn new(now: Epoch) -> Self {
        Self {
            now: Mutex::new(now),
        }
    }

    pub fn set(&self, now: Epoch) {
        *lock(&self.now) = now;
    }

    pub fn get(&self) -> Epoch {
        *lock(&self.now)
    }
}

impl EngineClock for ManualClock {
    fn now(&self) -> Epoch {
        self.get()
    }
}

/// Where the engine connects. One source is active at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceConfig {
    pub name: String,
    /// SeedLink `host:port`.
    pub seedlink: String,
    /// FDSN base URL, without a trailing service path.
    pub fdsn: String,
    /// `INFO STREAMS`, then keep `TW.*.*.BH?` and `IU.TATO.00.BH?`.
    /// On failure, subscribe [`taiwan_fallback_streams`].
    pub discover_taiwan: bool,
    /// Initial subscription when `discover_taiwan` is false.
    pub streams: Vec<Nslc>,
}

impl SourceConfig {
    /// EarthScope ring server and FDSN, with Taiwan discovery.
    pub fn taiwan() -> Self {
        Self {
            name: "EarthScope".into(),
            seedlink: qn_net::DEFAULT_SEEDLINK.into(),
            fdsn: qn_net::EARTHSCOPE_FDSN.into(),
            discover_taiwan: true,
            streams: Vec::new(),
        }
    }
}

/// Knobs for the actor. [`EngineConfig::default`] is the product timing.
#[derive(Clone, Debug, PartialEq)]
pub struct EngineConfig {
    pub tick: Duration,
    pub workers: usize,
    pub limits: FetchLimits,
    pub connect_timeout: Duration,
    pub seedlink_timeout: Duration,
    pub seedlink_keepalive: Duration,
    pub reconnect_min: Duration,
    pub reconnect_max: Duration,
    pub fdsn_timeout: Duration,
    pub discover_timeout: Duration,
    /// Minimum data-clock gap between [`EngineEvent::Problem`] emissions.
    pub problem_interval: Duration,
    /// Directory embedded velocity files are extracted under. `None` uses the temp directory.
    pub data_dir: Option<PathBuf>,
    /// Earthquake-catalogue base URL. `None` is the USGS FDSN service.
    pub catalog_url: Option<String>,
    /// How long an analysis job waits before its work. Zero in the product.
    /// Tests set it so they can see progress, refuse edits, and cancel.
    #[doc(hidden)]
    pub job_delay: Duration,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            tick: DEFAULT_TICK,
            workers: 4,
            limits: FetchLimits::default(),
            connect_timeout: Duration::from_secs(10),
            seedlink_timeout: Duration::from_secs(120),
            seedlink_keepalive: Duration::from_secs(30),
            reconnect_min: Duration::from_secs(1),
            reconnect_max: Duration::from_secs(60),
            fdsn_timeout: Duration::from_secs(60),
            discover_timeout: Duration::from_secs(90),
            problem_interval: Duration::from_secs(1),
            data_dir: None,
            catalog_url: None,
            job_delay: Duration::ZERO,
        }
    }
}

/// What the app asks the engine to do.
#[derive(Clone, Debug, PartialEq)]
pub enum EngineCommand {
    /// Connect this source. An existing source is disconnected first.
    Connect(SourceConfig),
    Disconnect,
    /// Add channels to the subscription and restart SeedLink, resuming sequences.
    Subscribe(Vec<Nslc>),
    /// Drop channels from the subscription and restart SeedLink.
    Unsubscribe(Vec<Nslc>),
    /// Replace the fetch windows directly. Ignored while a viewport or a
    /// helicorder is set; those own the windows then.
    SetVisible(Vec<VisibleWindow>),
    /// Insert or replace a viewport. The engine derives fetch windows from it.
    SetViewport(ViewportSpec),
    /// Insert or replace a helicorder. It shares the viewport fetch scheduler.
    SetHelicorder(HelicorderSpec),
    /// Drop a viewport or a helicorder with this id.
    RemoveViewport(crate::viewport::ViewportId),
    /// Freeze `[t0, t1]` into a new empty event. The window is clamped so it ends at now.
    AnalyzeWindow {
        channels: Vec<Nslc>,
        t0: Epoch,
        t1: Epoch,
    },
    /// Leave Analyze and drop the event. Monitor follows live viewports again.
    CloseEvent,
    PlacePick {
        nslc: Nslc,
        phase: Phase,
        time: Epoch,
    },
    MovePick {
        nslc: Nslc,
        phase: Phase,
        time: Epoch,
    },
    SetUncertainty {
        nslc: Nslc,
        phase: Phase,
        uncertainty: f64,
    },
    SetPolarity {
        nslc: Nslc,
        phase: Phase,
        polarity: Polarity,
    },
    SetWeight {
        nslc: Nslc,
        phase: Phase,
        weight: u8,
    },
    DeletePick {
        nslc: Nslc,
        phase: Phase,
    },
    Undo,
    Redo,
    /// Pick the analyze window. PhaseNet is the default method.
    AutoPick {
        method: PickMethod,
    },
    Locate {
        model: String,
        station_terms: bool,
    },
    ComputeMagnitudes,
    /// Stop the running auto-pick, locate, or magnitude job, or a pick that is
    /// still waiting for waveforms. Picks and the origin are left as they are.
    CancelJob,
    /// Queue 3-D travel-time tables for the event's stations. Locate uses the 1-D fallback until they exist.
    BuildTables3d,
    /// Fetch the earthquake catalogue now. Ignored while a fetch is already running.
    RefreshCatalog,
    /// Open Analyze on a catalogue event. The window is `time − 30 s .. time + 150 s`,
    /// clamped so it ends at now, and the next Locate starts at that hypocentre.
    AnalyzeCatalogEvent {
        id: String,
        channels: Vec<Nslc>,
    },
    Shutdown,
}

/// SeedLink session phase for the active source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkPhase {
    Connecting,
    Connected,
    Reconnecting,
    Error,
    Disconnected,
}

/// One channel's delay behind the clock: `now − newest sample end`.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelLatency {
    pub nslc: Nslc,
    pub latency_s: f64,
}

/// Link counters for the last tick.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkStats {
    pub packets_per_s: f64,
    pub latency: Vec<ChannelLatency>,
    /// Middle of the finite delays. Even counts average the two middle values.
    pub median_latency_s: Option<f64>,
    /// Data-clock now, so the page can tick without its own wall clock.
    pub now: Epoch,
}

/// Middle of the finite values. An even count averages the two middle ones.
pub(crate) fn median_latency(values: &[f64]) -> Option<f64> {
    let mut finite: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.is_empty() {
        return None;
    }
    finite.sort_by(f64::total_cmp);
    let mid = finite.len() / 2;
    if finite.len().is_multiple_of(2) {
        Some((finite[mid - 1] + finite[mid]) / 2.0)
    } else {
        Some(finite[mid])
    }
}

/// One earthquake from the catalogue. Missing depth, magnitude and magnitude
/// type are `None`, which serializes as JSON `null`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CatalogItem {
    pub id: String,
    pub time: Epoch,
    pub lat: f64,
    pub lon: f64,
    pub depth_km: Option<f64>,
    pub magnitude: Option<f64>,
    pub mag_type: Option<String>,
    pub place: String,
}

/// The catalogue notice. `state` is `idle`, `loading`, `ready` or `failed`.
/// A failed refresh keeps the previous `items`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CatalogView {
    pub state: String,
    pub items: Vec<CatalogItem>,
    /// Engine time of the last successful fetch.
    pub fetched_at: Option<Epoch>,
    pub message: Option<MessageView>,
}

/// What the engine tells the app. `DataChanged` and `CoverageChanged` are
/// coalesced to at most one of each per tick.
#[derive(Clone, Debug)]
pub enum EngineEvent {
    Status {
        source: String,
        phase: LinkPhase,
        detail: String,
    },
    StationsUpdated {
        stations: Vec<Station>,
    },
    DataChanged {
        nslcs: Vec<Nslc>,
        version: u64,
    },
    CoverageChanged,
    /// One viewport frame, in the versioned layout documented in `frame`.
    Frame(Vec<u8>),
    /// The whole event: mode, window, picks, origin, magnitudes, prerequisites.
    EventChanged(Box<EventView>),
    /// Earthquake catalogue. A failed refresh keeps the previous items.
    Catalog(CatalogView),
    Stats(LinkStats),
    /// A failure worth logging. Repeated failures inside [`EngineConfig::problem_interval`]
    /// are counted and folded into the next line.
    Problem {
        message: String,
    },
}

/// A point-in-time view. Queries are request/reply so they do not borrow the store.
#[derive(Clone, Debug)]
pub struct Inspect {
    pub now: Epoch,
    pub source: String,
    pub phase: LinkPhase,
    pub subscribed: Vec<Nslc>,
    pub requests_issued: u64,
    pub in_flight: usize,
    /// Latest archive-request end the scheduler handed to a worker.
    pub max_request_end: Option<Epoch>,
}

/// The engine thread has exited, or did not answer in time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineStopped;

impl std::fmt::Display for EngineStopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("engine stopped")
    }
}

impl std::error::Error for EngineStopped {}

/// Handle to a running engine. Dropping it shuts the engine down and joins
/// its threads.
#[must_use = "dropping the handle stops the engine"]
pub struct EngineHandle {
    tx: Sender<Msg>,
    events: Receiver<EngineEvent>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

/// Spawns the engine thread and its fetch workers.
pub struct Engine;

impl Engine {
    pub fn spawn(config: EngineConfig, clock: Arc<dyn EngineClock>) -> EngineHandle {
        let (cmd_tx, cmd_rx) = unbounded();
        let (event_tx, event_rx) = unbounded();
        let (job_tx, job_rx) = unbounded();
        let (done_tx, done_rx) = unbounded();
        let (analysis_tx, analysis_rx) = unbounded();
        let workers_n = config.workers.max(1);
        let mut workers = Vec::with_capacity(workers_n);
        for i in 0..workers_n {
            let rx = job_rx.clone();
            let tx = done_tx.clone();
            let handle = std::thread::Builder::new()
                .name(format!("qn-fetch-{i}"))
                .spawn(move || fetch_worker(rx, tx))
                .expect("spawn fetch worker");
            workers.push(handle);
        }
        drop(job_rx);
        drop(done_tx);
        let to_actor = cmd_tx.clone();
        let analysis = std::thread::Builder::new()
            .name("qn-analysis".into())
            .spawn(move || analysis_worker(analysis_rx, to_actor))
            .expect("spawn analysis worker");
        let actor = Actor::new(
            config,
            clock,
            event_tx,
            job_tx,
            workers,
            analysis_tx,
            analysis,
        );
        let thread = std::thread::Builder::new()
            .name("qn-engine".into())
            .spawn(move || actor.run(cmd_rx, done_rx))
            .expect("spawn engine thread");
        EngineHandle {
            tx: cmd_tx,
            events: event_rx,
            thread: Mutex::new(Some(thread)),
        }
    }
}

impl EngineHandle {
    /// Runs `cmd` on the engine thread and waits until it has been applied.
    /// `Shutdown` also joins the thread.
    pub fn send(&self, cmd: EngineCommand) -> Result<(), EngineStopped> {
        if matches!(cmd, EngineCommand::Shutdown) {
            self.shutdown();
            return Ok(());
        }
        self.roundtrip(cmd)
    }

    pub fn events(&self) -> Receiver<EngineEvent> {
        self.events.clone()
    }

    pub fn coverage(
        &self,
        nslc: &Nslc,
        t0: Epoch,
        t1: Epoch,
    ) -> Result<Vec<CoverageSpan>, EngineStopped> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::Coverage {
                nslc: nslc.clone(),
                t0,
                t1,
                reply,
            })
            .map_err(|_| EngineStopped)?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| EngineStopped)
    }

    pub fn inspect(&self) -> Result<Inspect, EngineStopped> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::Inspect(reply))
            .map_err(|_| EngineStopped)?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| EngineStopped)
    }

    pub fn samples(&self, nslc: &Nslc) -> Result<usize, EngineStopped> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::Samples {
                nslc: nslc.clone(),
                reply,
            })
            .map_err(|_| EngineStopped)?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| EngineStopped)
    }

    /// The viewport's window at the engine clock, after clamping.
    pub fn viewport_window(&self, id: &str) -> Result<Option<TimeView>, EngineStopped> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::Viewport {
                id: id.to_string(),
                reply,
            })
            .map_err(|_| EngineStopped)?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| EngineStopped)
    }

    pub fn shutdown(&self) {
        let (ack, _rx) = bounded(1);
        let _ = self.tx.send(Msg::Cmd(EngineCommand::Shutdown, ack));
        if let Some(thread) = lock(&self.thread).take() {
            let _ = thread.join();
        }
    }

    pub fn is_finished(&self) -> bool {
        lock(&self.thread)
            .as_ref()
            .is_none_or(|thread| thread.is_finished())
    }

    fn roundtrip(&self, cmd: EngineCommand) -> Result<(), EngineStopped> {
        let (ack, rx) = bounded(1);
        self.tx
            .send(Msg::Cmd(cmd, ack))
            .map_err(|_| EngineStopped)?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| EngineStopped)
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// `TW.*.*.BH?` or `IU.TATO.00.BH?`. Other networks, location `10`, and
/// non-broadband channels are left out.
pub fn is_taiwan_stream(n: &Nslc) -> bool {
    let bytes = n.cha.as_bytes();
    let broadband = bytes.len() == 3
        && bytes[0].eq_ignore_ascii_case(&b'B')
        && bytes[1].eq_ignore_ascii_case(&b'H');
    if !broadband {
        return false;
    }
    if n.net.eq_ignore_ascii_case("TW") {
        return true;
    }
    n.net.eq_ignore_ascii_case("IU") && n.sta.eq_ignore_ascii_case("TATO") && n.loc == "00"
}

/// Stations used when `INFO STREAMS` fails: the BATS broadband sites and
/// `IU.TATO.00.BH?`.
pub fn taiwan_fallback_streams() -> Vec<Nslc> {
    const STATIONS: &[&str] = &["KMNB", "NACB", "SSLB", "TPUB", "TWGB", "YHNB", "YULB"];
    let mut out = Vec::with_capacity(STATIONS.len() * 3 + 3);
    for sta in STATIONS {
        for cha in ["BHE", "BHN", "BHZ"] {
            out.push(Nslc::new("TW", sta, "", cha));
        }
    }
    for cha in ["BH1", "BH2", "BHZ"] {
        out.push(Nslc::new("IU", "TATO", "00", cha));
    }
    out
}

/// The eight vertical channels of [`taiwan_fallback_streams`].
pub fn taiwan_bhz() -> Vec<Nslc> {
    taiwan_fallback_streams()
        .into_iter()
        .filter(|n| n.cha == "BHZ")
        .collect()
}

enum Msg {
    Cmd(EngineCommand, Sender<()>),
    Coverage {
        nslc: Nslc,
        t0: Epoch,
        t1: Epoch,
        reply: Sender<Vec<CoverageSpan>>,
    },
    Inspect(Sender<Inspect>),
    Samples {
        nslc: Nslc,
        reply: Sender<usize>,
    },
    Viewport {
        id: String,
        reply: Sender<Option<TimeView>>,
    },
    /// One analysis job reporting how far it has got. A stale `id` is ignored.
    AnalysisProgress {
        id: u64,
        stage: String,
        done: u32,
        total: u32,
    },
    /// An analysis job finished. A stale `id` is ignored.
    AnalysisDone {
        id: u64,
        result: AnalysisResult,
    },
    /// The job thread loaded a picker. Cached for the next auto-pick.
    PickerReady {
        method: PickMethod,
        picker: Arc<Picker>,
    },
}

enum Job {
    Fetch {
        id: u64,
        client: Box<FdsnClient>,
        reqs: Vec<DataRequest>,
    },
    Stations {
        generation: u64,
        client: Box<FdsnClient>,
        query: StationQuery,
    },
    Discover {
        generation: u64,
        server: String,
        timeout: Duration,
    },
    Catalog {
        id: u64,
        client: Box<FdsnClient>,
        query: EventQuery,
    },
}

struct ActiveJob {
    id: u64,
    cancel: Arc<AtomicBool>,
    /// Channels that settled empty when auto-pick started. Noted if the pick is kept.
    missing: Vec<Nslc>,
}

enum AnalysisJob {
    Pick(PickJob),
    Locate(LocateJob),
    Magnitudes(MagnitudeJob),
}

struct PickJob {
    id: u64,
    method: PickMethod,
    picker: Option<Arc<Picker>>,
    traces: Vec<Trace>,
    window: (Epoch, Epoch),
    channels: Vec<Nslc>,
    stations: Vec<Station>,
    velocity_dir: PathBuf,
    cancel: Arc<AtomicBool>,
    delay: Duration,
}

struct LocateJob {
    id: u64,
    event: Event,
    stations: Vec<Station>,
    model: ResolvedModel,
    start: Option<Hypocenter>,
    fallback_1d: bool,
    cancel: Arc<AtomicBool>,
    delay: Duration,
}

struct MagnitudeJob {
    id: u64,
    event: Event,
    stations: Vec<Station>,
    traces: Vec<Trace>,
    model: ResolvedModel,
    cancel: Arc<AtomicBool>,
    delay: Duration,
}

enum AnalysisResult {
    Cancelled,
    Pick(Result<AutoOutcome, MessageView>),
    Locate(Result<Located, MessageView>),
    Magnitudes(Vec<Magnitude>),
}

struct Located {
    origin: Origin,
    arrivals: Vec<(String, ArrivalMark)>,
    fallback_1d: bool,
}

enum JobOut {
    Fetch {
        id: u64,
        result: Result<Vec<Trace>, String>,
    },
    Stations {
        generation: u64,
        result: Result<Vec<Station>, String>,
    },
    Discover {
        generation: u64,
        result: Result<Vec<StreamInfo>, String>,
    },
    Catalog {
        id: u64,
        result: Result<Vec<EventSummary>, String>,
    },
}

fn fetch_worker(rx: Receiver<Job>, tx: Sender<JobOut>) {
    while let Ok(job) = rx.recv() {
        let out = match job {
            Job::Fetch { id, client, reqs } => JobOut::Fetch {
                id,
                result: client.dataselect(&reqs).map_err(|e| e.to_string()),
            },
            Job::Stations {
                generation,
                client,
                query,
            } => JobOut::Stations {
                generation,
                result: client.stations(&query).map_err(|e| e.to_string()),
            },
            Job::Discover {
                generation,
                server,
                timeout,
            } => JobOut::Discover {
                generation,
                result: qn_net::list_streams(&server, timeout).map_err(|e| e.to_string()),
            },
            Job::Catalog { id, client, query } => JobOut::Catalog {
                id,
                result: client.events(&query).map_err(|err| err.to_string()),
            },
        };
        if tx.send(out).is_err() {
            break;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CatalogPhase {
    Idle,
    Loading,
    Ready,
    Failed,
}

impl CatalogPhase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Loading => "loading",
            Self::Ready => "ready",
            Self::Failed => "failed",
        }
    }
}

struct CatalogState {
    items: Vec<CatalogItem>,
    fetched_at: Option<Epoch>,
    phase: CatalogPhase,
    message: Option<MessageView>,
    in_flight: bool,
    request: u64,
    next_at: Option<Epoch>,
    backoff_s: f64,
}

impl CatalogState {
    fn new() -> Self {
        Self {
            items: Vec::new(),
            fetched_at: None,
            phase: CatalogPhase::Idle,
            message: None,
            in_flight: false,
            request: 0,
            next_at: None,
            backoff_s: CATALOG_BACKOFF_MIN_S,
        }
    }

    fn view(&self) -> CatalogView {
        CatalogView {
            state: self.phase.as_str().to_string(),
            items: self.items.clone(),
            fetched_at: self.fetched_at,
            message: self.message.clone(),
        }
    }
}

struct Actor {
    cfg: EngineConfig,
    clock: Arc<dyn EngineClock>,
    events: Sender<EngineEvent>,
    store: ChannelStore,
    jobs: Sender<Job>,
    workers: Vec<JoinHandle<()>>,
    analysis_tx: Sender<AnalysisJob>,
    analysis: Option<JoinHandle<()>>,
    active: Option<ActiveJob>,
    job_seq: u64,
    /// Stage last sent to the UI. Used so a stage change is never throttled.
    emitted_stage: Option<String>,
    last_progress_emit: Option<Instant>,
    progress_dirty: bool,
    source: Option<SourceConfig>,
    generation: u64,
    subscribed: Vec<Nslc>,
    resume: HashMap<StationId, u32>,
    link: Option<SeedLinkHandle>,
    link_finished: bool,
    phase: LinkPhase,
    client: Option<FdsnClient>,
    dirty: BTreeSet<Nslc>,
    coverage_dirty: bool,
    /// Arrival times of recent SeedLink packets.
    packets: VecDeque<Epoch>,
    requests_issued: u64,
    max_request_end: Option<Epoch>,
    last_problem_at: Option<Epoch>,
    suppressed: u32,
    quit: bool,
    viewports: Viewports,
    helicorders: Helicorders,
    /// Windows last given to the scheduler by viewports and helicorders.
    viewport_windows: Vec<VisibleWindow>,
    session: EventSession,
    stations: Vec<Station>,
    stations_pending: bool,
    registry: ModelRegistry,
    /// Present once [`EngineCommand::BuildTables3d`] has opened a table cache.
    tables: Option<ModelRegistry>,
    phasenet: Option<Arc<Picker>>,
    stalta: Option<Arc<Picker>>,
    catalog: CatalogState,
}

impl Actor {
    fn new(
        config: EngineConfig,
        clock: Arc<dyn EngineClock>,
        events: Sender<EngineEvent>,
        jobs: Sender<Job>,
        workers: Vec<JoinHandle<()>>,
        analysis_tx: Sender<AnalysisJob>,
        analysis: JoinHandle<()>,
    ) -> Self {
        let mut store = ChannelStore::new();
        store.set_policy(config.limits.clone());
        let velocity = velocity_dir(config.data_dir.as_deref());
        Self {
            cfg: config,
            clock,
            events,
            store,
            jobs,
            workers,
            analysis_tx,
            analysis: Some(analysis),
            active: None,
            job_seq: 0,
            emitted_stage: None,
            last_progress_emit: None,
            progress_dirty: false,
            source: None,
            generation: 0,
            subscribed: Vec::new(),
            resume: HashMap::new(),
            link: None,
            link_finished: false,
            phase: LinkPhase::Disconnected,
            client: None,
            dirty: BTreeSet::new(),
            coverage_dirty: false,
            packets: VecDeque::new(),
            requests_issued: 0,
            max_request_end: None,
            last_problem_at: None,
            suppressed: 0,
            quit: false,
            viewports: Viewports::default(),
            helicorders: Helicorders::default(),
            viewport_windows: Vec::new(),
            session: EventSession::default(),
            stations: Vec::new(),
            stations_pending: false,
            registry: ModelRegistry::new(velocity),
            tables: None,
            phasenet: None,
            stalta: None,
            catalog: CatalogState::new(),
        }
    }

    fn run(mut self, cmd_rx: Receiver<Msg>, done_rx: Receiver<JobOut>) {
        self.poll_catalog(false);
        let mut next_tick = Instant::now();
        while !self.quit {
            while let Ok(msg) = cmd_rx.try_recv() {
                self.on_msg(msg);
                if self.quit {
                    break;
                }
            }
            self.flush_progress();
            if self.quit {
                break;
            }
            while let Ok(job) = done_rx.try_recv() {
                self.on_job(job);
            }
            if let Some(rx) = self.link.as_ref().map(|h| h.events.clone()) {
                while let Ok(ev) = rx.try_recv() {
                    self.on_seedlink(ev);
                }
            }
            if self.link.as_ref().is_some_and(|h| h.is_finished()) {
                self.link_finished = true;
            }
            if self.link_finished {
                self.reap_link();
            }
            if Instant::now() >= next_tick {
                self.on_tick();
                next_tick = Instant::now() + self.tick_period();
            }
            let wait = next_tick.saturating_duration_since(Instant::now());
            let link_rx = self.link.as_ref().map(|h| h.events.clone());
            let mut sel = crossbeam_channel::Select::new();
            let _cmd = sel.recv(&cmd_rx);
            let _job = sel.recv(&done_rx);
            let _link = link_rx.as_ref().map(|rx| sel.recv(rx));
            let _ = sel.ready_timeout(wait);
        }
        self.shutdown_threads(done_rx);
    }

    fn tick_period(&self) -> Duration {
        if self.cfg.tick.is_zero() {
            DEFAULT_TICK
        } else {
            self.cfg.tick
        }
    }

    fn on_msg(&mut self, msg: Msg) {
        match msg {
            Msg::Cmd(cmd, ack) => {
                self.on_command(cmd);
                let _ = ack.send(());
            }
            Msg::AnalysisProgress {
                id,
                stage,
                done,
                total,
            } => self.on_analysis_progress(id, stage, done, total),
            Msg::AnalysisDone { id, result } => self.on_analysis_done(id, result),
            Msg::PickerReady { method, picker } => self.store_picker(method, picker),
            Msg::Coverage {
                nslc,
                t0,
                t1,
                reply,
            } => {
                let now = self.clock.now();
                let _ = reply.send(self.store.coverage(&nslc, t0, t1, now));
            }
            Msg::Inspect(reply) => {
                let _ = reply.send(self.inspect());
            }
            Msg::Samples { nslc, reply } => {
                let n = self
                    .store
                    .buffer(&nslc)
                    .map(qn_core::TraceBuffer::total_samples)
                    .unwrap_or(0);
                let _ = reply.send(n);
            }
            Msg::Viewport { id, reply } => {
                let now = self.clock.now();
                self.refresh_viewports(now);
                let _ = reply.send(self.viewports.resolved(&id, now));
            }
        }
    }

    fn on_command(&mut self, cmd: EngineCommand) {
        match cmd {
            EngineCommand::Connect(src) => self.connect(src),
            EngineCommand::Disconnect => self.disconnect(),
            EngineCommand::Subscribe(nslcs) => self.subscribe(nslcs),
            EngineCommand::Unsubscribe(nslcs) => self.unsubscribe(&nslcs),
            EngineCommand::SetVisible(windows) => {
                if self.viewports.is_empty() && self.helicorders.is_empty() {
                    self.store.set_visible(windows);
                    self.coverage_dirty = true;
                }
            }
            EngineCommand::SetViewport(spec) => {
                if self.viewports.set(spec) {
                    self.refresh_viewports(self.clock.now());
                    self.emit_frames();
                }
            }
            EngineCommand::SetHelicorder(spec) => {
                if self.helicorders.set(spec) {
                    self.refresh_viewports(self.clock.now());
                    self.emit_frames();
                }
            }
            EngineCommand::RemoveViewport(id) => {
                let dropped = self.viewports.remove(&id) || self.helicorders.remove(&id);
                if dropped {
                    self.refresh_viewports(self.clock.now());
                }
            }
            EngineCommand::AnalyzeWindow { channels, t0, t1 } => {
                self.abandon_job();
                self.analyze(channels, t0, t1, None)
            }
            EngineCommand::CloseEvent => {
                self.abandon_job();
                self.close_event();
            }
            EngineCommand::PlacePick { nslc, phase, time } => {
                if self.refuse_if_busy() {
                    return;
                }
                let result = self.session.place(nslc, phase, time);
                self.finish_edit(result);
            }
            EngineCommand::MovePick { nslc, phase, time } => {
                if self.refuse_if_busy() {
                    return;
                }
                let result = self.session.move_pick(&nslc, phase, time);
                self.finish_edit(result);
            }
            EngineCommand::SetUncertainty {
                nslc,
                phase,
                uncertainty,
            } => {
                if self.refuse_if_busy() {
                    return;
                }
                let result = self.session.set_uncertainty(&nslc, phase, uncertainty);
                self.finish_edit(result);
            }
            EngineCommand::SetPolarity {
                nslc,
                phase,
                polarity,
            } => {
                if self.refuse_if_busy() {
                    return;
                }
                let result = self.session.set_polarity(&nslc, phase, polarity);
                self.finish_edit(result);
            }
            EngineCommand::SetWeight {
                nslc,
                phase,
                weight,
            } => {
                if self.refuse_if_busy() {
                    return;
                }
                let result = self.session.set_weight(&nslc, phase, weight);
                self.finish_edit(result);
            }
            EngineCommand::DeletePick { nslc, phase } => {
                if self.refuse_if_busy() {
                    return;
                }
                let result = self.session.delete_pick(&nslc, phase);
                self.finish_edit(result);
            }
            EngineCommand::Undo => {
                if self.refuse_if_busy() {
                    return;
                }
                let applied = self.session.undo();
                self.finish_history(applied, MessageView::new("event.nothing_to_undo"));
            }
            EngineCommand::Redo => {
                if self.refuse_if_busy() {
                    return;
                }
                let applied = self.session.redo();
                self.finish_history(applied, MessageView::new("event.nothing_to_redo"));
            }
            EngineCommand::AutoPick { method } => {
                if self.refuse_if_busy() {
                    return;
                }
                self.session.autopick = Some(method);
                if self.session.window().is_none() {
                    self.session
                        .fail(MessageView::new("event.open_analyze_window"));
                    self.emit_event();
                    return;
                }
                self.pump_autopick();
            }
            EngineCommand::Locate {
                model,
                station_terms,
            } => {
                if self.refuse_if_busy() {
                    return;
                }
                self.start_locate(model, station_terms);
            }
            EngineCommand::ComputeMagnitudes => {
                if self.refuse_if_busy() {
                    return;
                }
                self.start_magnitudes();
            }
            EngineCommand::CancelJob => self.cancel_requested(),
            EngineCommand::BuildTables3d => self.build_tables(),
            EngineCommand::RefreshCatalog => self.poll_catalog(true),
            EngineCommand::AnalyzeCatalogEvent { id, channels } => {
                self.abandon_job();
                self.analyze_catalog(id, channels)
            }
            EngineCommand::Shutdown => self.quit = true,
        }
    }

    fn connect(&mut self, src: SourceConfig) {
        let old = self.source.as_ref().map(|s| s.name.clone());
        self.stop_link();
        self.resume.clear();
        if let Some(name) = old {
            self.phase = LinkPhase::Disconnected;
            self.emit_status(&name, String::new());
        }
        self.generation = self.generation.wrapping_add(1);
        self.subscribed.clear();
        self.stations.clear();
        self.stations_pending = false;
        self.store.set_live(Vec::<Nslc>::new());
        self.client = Some(FdsnClient::new(&src.fdsn).with_timeout(self.cfg.fdsn_timeout));
        let discover = src.discover_taiwan;
        let seedlink = src.seedlink.clone();
        let streams = src.streams.clone();
        self.source = Some(src);
        if discover {
            // The station request follows discovery, so an auto-pick waits for it.
            self.stations_pending = true;
            self.phase = LinkPhase::Connecting;
            self.emit_status_current("discovering streams");
            let _ = self.jobs.send(Job::Discover {
                generation: self.generation,
                server: seedlink,
                timeout: self.cfg.discover_timeout,
            });
        } else {
            self.subscribed = streams;
            sort_unique(&mut self.subscribed);
            self.start_link();
            self.fetch_stations();
        }
    }

    fn disconnect(&mut self) {
        let name = self.source.as_ref().map(|s| s.name.clone());
        self.stop_link();
        self.generation = self.generation.wrapping_add(1);
        self.subscribed.clear();
        self.store.set_live(Vec::<Nslc>::new());
        self.resume.clear();
        self.client = None;
        self.source = None;
        self.stations_pending = false;
        if let Some(name) = name {
            self.phase = LinkPhase::Disconnected;
            self.emit_status(&name, String::new());
        }
        self.pump_autopick();
    }

    fn subscribe(&mut self, nslcs: Vec<Nslc>) {
        let mut changed = false;
        for n in nslcs {
            if !self.subscribed.contains(&n) {
                self.subscribed.push(n);
                changed = true;
            }
        }
        if !changed {
            return;
        }
        sort_unique(&mut self.subscribed);
        self.store.set_live(self.subscribed.clone());
        if self.source.is_some() && self.link.is_some() {
            self.start_link();
        }
    }

    fn unsubscribe(&mut self, nslcs: &[Nslc]) {
        let before = self.subscribed.len();
        self.subscribed.retain(|n| !nslcs.contains(n));
        if self.subscribed.len() == before {
            return;
        }
        self.store.set_live(self.subscribed.clone());
        if self.source.is_none() {
            return;
        }
        if self.subscribed.is_empty() {
            self.stop_link();
            self.phase = LinkPhase::Disconnected;
            self.emit_status_current("unsubscribed");
        } else if self.link.is_some() {
            self.start_link();
        }
    }

    fn on_job(&mut self, job: JobOut) {
        match job {
            JobOut::Fetch { id, result } => self.on_fetch(id, result),
            JobOut::Stations { generation, result } => self.on_stations(generation, result),
            JobOut::Discover { generation, result } => self.on_discover(generation, result),
            JobOut::Catalog { id, result } => self.on_catalog(id, result),
        }
    }

    fn on_fetch(&mut self, id: u64, result: Result<Vec<Trace>, String>) {
        let now = self.clock.now();
        match result {
            Ok(traces) => {
                if traces.is_empty() {
                    self.helicorders.note_coverage();
                }
                for t in &traces {
                    self.dirty.insert(t.nslc.clone());
                    self.viewports
                        .note_samples(&t.nslc, t.start, t.end_exclusive());
                    self.helicorders
                        .note_samples(&t.nslc, t.start, t.end_exclusive());
                }
                self.store.apply_fetch_reply(id, traces, now);
            }
            Err(err) => {
                self.helicorders.note_coverage();
                self.problem(format!("archive request {id} failed: {err}"));
                self.store.fetch_finished(id, Err(FetchError), now);
            }
        }
        self.coverage_dirty = true;
        self.pump_autopick();
    }

    fn on_stations(&mut self, generation: u64, result: Result<Vec<Station>, String>) {
        if generation != self.generation {
            return;
        }
        self.stations_pending = false;
        match result {
            Ok(stations) => {
                self.stations = stations.clone();
                let stations = watchable_stations(stations, &self.subscribed, self.clock.now());
                self.emit(EngineEvent::StationsUpdated { stations });
            }
            Err(err) => self.problem(format!("station metadata: {err}")),
        }
        self.pump_autopick();
    }

    fn on_discover(&mut self, generation: u64, result: Result<Vec<StreamInfo>, String>) {
        if generation != self.generation || self.source.is_none() {
            return;
        }
        let streams = match result {
            Ok(list) => list
                .iter()
                .filter(|s| s.kind == 'D' || s.kind == '\0')
                .map(StreamInfo::nslc)
                .filter(is_taiwan_stream)
                .collect(),
            Err(err) => {
                self.problem(format!(
                    "INFO STREAMS failed ({err}); using the fallback station list"
                ));
                taiwan_fallback_streams()
            }
        };
        self.subscribed = streams;
        sort_unique(&mut self.subscribed);
        if self.subscribed.is_empty() {
            self.phase = LinkPhase::Error;
            self.emit_status_current("discovery returned no Taiwan streams");
            self.problem("discovery returned no Taiwan streams".into());
            self.stations_pending = false;
            self.pump_autopick();
            return;
        }
        self.start_link();
        self.fetch_stations();
        self.pump_autopick();
    }

    fn on_seedlink(&mut self, ev: SeedLinkEvent) {
        match ev {
            SeedLinkEvent::Connected { .. } => {
                self.phase = LinkPhase::Connected;
                self.emit_status_current(String::new());
            }
            SeedLinkEvent::Data(trace) => {
                let nslc = trace.nslc.clone();
                let t0 = trace.start;
                let t1 = trace.end_exclusive();
                let now = self.clock.now();
                self.viewports.note_samples(&nslc, t0, t1);
                self.helicorders.note_samples(&nslc, t0, t1);
                self.store.insert_live(trace, now);
                self.dirty.insert(nslc);
                self.coverage_dirty = true;
                self.packets.push_back(now);
            }
            SeedLinkEvent::Disconnected { reason } => {
                self.phase = LinkPhase::Reconnecting;
                self.emit_status_current(reason);
            }
            SeedLinkEvent::Error(message) => {
                let connection_failure = self
                    .source
                    .as_ref()
                    .is_some_and(|s| message.starts_with(s.seedlink.as_str()))
                    && self.phase != LinkPhase::Connected;
                if connection_failure {
                    self.phase = LinkPhase::Error;
                    self.emit_status_current(message.clone());
                }
                self.problem(message);
            }
            SeedLinkEvent::Stopped => self.link_finished = true,
        }
    }

    fn refresh_viewports(&mut self, now: Epoch) {
        if self.viewports.is_empty() && self.helicorders.is_empty() {
            if !self.viewport_windows.is_empty() {
                self.viewport_windows.clear();
                self.store.set_visible(Vec::new());
                self.coverage_dirty = true;
            }
            return;
        }
        let mut windows = self.viewports.visible_windows(now);
        windows.extend(self.helicorders.visible_windows(now));
        let changed = windows != self.viewport_windows;
        self.viewport_windows = windows.clone();
        self.store.set_visible(windows);
        if changed {
            self.coverage_dirty = true;
        }
    }

    fn on_tick(&mut self) {
        let now = self.clock.now();
        self.refresh_viewports(now);
        if let Some(client) = self.client.clone() {
            let reqs = self.store.next_requests(now, &self.cfg.limits);
            if !reqs.is_empty() {
                self.coverage_dirty = true;
            }
            for req in reqs {
                self.requests_issued += 1;
                self.max_request_end = Some(match self.max_request_end {
                    Some(end) => end.max(req.t1),
                    None => req.t1,
                });
                let data_reqs = req
                    .nslcs
                    .iter()
                    .map(|n| DataRequest::from_nslc(n, req.t0, req.t1))
                    .collect();
                if self
                    .jobs
                    .send(Job::Fetch {
                        id: req.id,
                        client: Box::new(client.clone()),
                        reqs: data_reqs,
                    })
                    .is_err()
                {
                    self.store.fetch_finished(req.id, Err(FetchError), now);
                    self.problem("archive workers have stopped".into());
                }
            }
        }
        if !self.dirty.is_empty() {
            let nslcs: Vec<Nslc> = self.dirty.iter().cloned().collect();
            let version = nslcs
                .iter()
                .filter_map(|n| self.store.buffer(n).map(qn_core::TraceBuffer::version))
                .max()
                .unwrap_or(0);
            self.dirty.clear();
            self.emit(EngineEvent::DataChanged { nslcs, version });
        }
        self.emit_frames();
        self.emit_stats(now);
        self.flush_progress();
        self.pump_autopick();
        self.refresh_tables();
        self.poll_catalog(false);
    }

    fn emit_frames(&mut self) {
        if self.coverage_dirty {
            self.viewports.note_coverage();
            self.coverage_dirty = false;
            self.emit(EngineEvent::CoverageChanged);
        }
        let now = self.clock.now();
        let overlay = self.session.overlay();
        for bytes in self.viewports.poll_frames(&self.store, now, &overlay) {
            self.emit(EngineEvent::Frame(bytes));
        }
        for bytes in self.helicorders.poll_frames(&self.store, now) {
            self.emit(EngineEvent::Frame(bytes));
        }
    }

    fn emit_stats(&mut self, now: Epoch) {
        let packets_per_s = packet_rate(&mut self.packets, now);
        let mut latency = Vec::new();
        for n in &self.subscribed {
            if let Some(end) = self.store.buffer(n).and_then(qn_core::TraceBuffer::end) {
                latency.push(ChannelLatency {
                    nslc: n.clone(),
                    latency_s: now - end,
                });
            }
        }
        let median_latency_s = median_latency(
            &latency
                .iter()
                .map(|item| item.latency_s)
                .collect::<Vec<_>>(),
        );
        self.emit(EngineEvent::Stats(LinkStats {
            packets_per_s,
            latency,
            median_latency_s,
            now,
        }));
    }

    fn start_link(&mut self) {
        self.stop_link();
        let Some(src) = self.source.clone() else {
            return;
        };
        if self.subscribed.is_empty() {
            self.phase = LinkPhase::Error;
            self.emit_status(&src.name, "no streams".into());
            return;
        }
        self.store.set_live(self.subscribed.clone());
        let mut cfg = SeedLinkConfig::new(&src.seedlink, group_streams(&self.subscribed));
        cfg.resume = self.resume.clone();
        cfg.keepalive = self.cfg.seedlink_keepalive;
        cfg.timeout = self.cfg.seedlink_timeout;
        cfg.connect_timeout = self.cfg.connect_timeout;
        cfg.reconnect_min = self.cfg.reconnect_min;
        cfg.reconnect_max = self.cfg.reconnect_max;
        self.phase = LinkPhase::Connecting;
        self.emit_status(&src.name, String::new());
        self.link = Some(qn_net::seedlink::spawn(cfg));
    }

    fn stop_link(&mut self) {
        self.link_finished = false;
        let Some(handle) = self.link.take() else {
            return;
        };
        handle.stop();
        let events = handle.events.clone();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(20)) {
                Ok(ev) => {
                    let stopped = matches!(ev, SeedLinkEvent::Stopped);
                    self.on_seedlink(ev);
                    if stopped || handle.is_finished() {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) if handle.is_finished() => break,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        while let Ok(ev) = events.try_recv() {
            self.on_seedlink(ev);
        }
        let seqs = handle.sequences();
        handle.join();
        if !seqs.is_empty() {
            self.resume = seqs;
        }
        self.link_finished = false;
    }

    fn reap_link(&mut self) {
        self.link_finished = false;
        let Some(handle) = self.link.take() else {
            return;
        };
        let events = handle.events.clone();
        while let Ok(ev) = events.try_recv() {
            self.on_seedlink(ev);
        }
        let seqs = handle.sequences();
        handle.join();
        if !seqs.is_empty() {
            self.resume = seqs;
        }
        self.link_finished = false;
    }

    fn fetch_stations(&mut self) {
        self.stations_pending = false;
        let Some(client) = self.client.clone() else {
            return;
        };
        if self.subscribed.is_empty() {
            return;
        }
        let mut nets: Vec<String> = self.subscribed.iter().map(|n| n.net.clone()).collect();
        let mut stas: Vec<String> = self.subscribed.iter().map(|n| n.sta.clone()).collect();
        nets.sort();
        nets.dedup();
        stas.sort();
        stas.dedup();
        let query = StationQuery {
            network: Some(nets.join(",")),
            station: Some(stas.join(",")),
            channel: Some("BH?".into()),
            ..StationQuery::default()
        };
        self.stations_pending = true;
        if self
            .jobs
            .send(Job::Stations {
                generation: self.generation,
                client: Box::new(client),
                query,
            })
            .is_err()
        {
            self.stations_pending = false;
            self.problem("archive workers have stopped".into());
        }
    }

    fn inspect(&self) -> Inspect {
        Inspect {
            now: self.clock.now(),
            source: self
                .source
                .as_ref()
                .map(|s| s.name.clone())
                .unwrap_or_default(),
            phase: self.phase,
            subscribed: self.subscribed.clone(),
            requests_issued: self.requests_issued,
            in_flight: self.store.in_flight(),
            max_request_end: self.max_request_end,
        }
    }

    fn problem(&mut self, message: String) {
        let now = self.clock.now();
        let gap = self.cfg.problem_interval.as_secs_f64();
        if let Some(prev) = self.last_problem_at
            && now - prev < gap
        {
            self.suppressed += 1;
            return;
        }
        let text = if self.suppressed > 0 {
            let n = self.suppressed;
            self.suppressed = 0;
            format!("{message} (+{n} similar)")
        } else {
            message
        };
        self.last_problem_at = Some(now);
        self.emit(EngineEvent::Problem { message: text });
    }

    fn emit_status_current(&mut self, detail: impl Into<String>) {
        let Some(name) = self.source.as_ref().map(|s| s.name.clone()) else {
            return;
        };
        self.emit_status(&name, detail.into());
    }

    fn emit_status(&mut self, source: &str, detail: String) {
        self.emit(EngineEvent::Status {
            source: source.to_string(),
            phase: self.phase,
            detail,
        });
    }

    fn emit_event(&mut self) {
        let view = self.session.view();
        self.emit(EngineEvent::EventChanged(Box::new(view)));
    }

    fn finish_edit(&mut self, result: EditResult) {
        match result {
            EditResult::Applied => self.viewports.note_event(),
            EditResult::NotAnalyzing => {
                self.session
                    .set_message(MessageView::new("event.open_analyze_window"));
            }
            EditResult::Missing => self
                .session
                .set_message(MessageView::new("event.no_such_pick")),
        }
        self.emit_event();
        if result == EditResult::Applied {
            self.emit_frames();
        }
    }

    fn finish_history(&mut self, applied: bool, empty: MessageView) {
        if applied {
            self.viewports.note_event();
        } else {
            self.session.set_message(empty);
        }
        self.emit_event();
        if applied {
            self.emit_frames();
        }
    }

    fn analyze(&mut self, channels: Vec<Nslc>, t0: Epoch, t1: Epoch, start: Option<Hypocenter>) {
        let channels = with_all_components(channels, &self.subscribed);
        let now = self.clock.now();
        let view = clamp_to_now(TimeView { t0, t1 }, now);
        self.session.open(channels.clone(), view.t0, view.t1);
        if let Some(hypo) = start {
            self.session.set_start(hypo);
        }
        let spec = ViewportSpec {
            id: "analyze".into(),
            rows: channels
                .into_iter()
                .map(|nslc| RowSpec {
                    nslc,
                    kind: RowKind::Wave,
                })
                .collect(),
            window: TimeWindow::Fixed {
                t0: view.t0,
                t1: view.t1,
            },
            px_width: 800.0,
            display: DisplayOptions::default(),
        };
        let _ = self.viewports.set(spec);
        self.refresh_viewports(now);
        self.emit_event();
        self.emit_frames();
    }

    fn poll_catalog(&mut self, force: bool) {
        if self.catalog.in_flight {
            return;
        }
        let now = self.clock.now();
        if !now.is_finite() {
            return;
        }
        if !force && self.catalog.next_at.is_some_and(|next| now + 1e-6 < next) {
            return;
        }
        self.catalog.request = self.catalog.request.wrapping_add(1);
        let id = self.catalog.request;
        self.catalog.in_flight = true;
        self.catalog.phase = CatalogPhase::Loading;
        self.catalog.message = None;
        self.emit_catalog();
        let client = FdsnClient::new(self.cfg.catalog_url.as_deref().unwrap_or(USGS_FDSN))
            .with_timeout(self.cfg.fdsn_timeout);
        if self
            .jobs
            .send(Job::Catalog {
                id,
                client: Box::new(client),
                query: catalog_query(now),
            })
            .is_err()
        {
            self.finish_catalog(id, Err("archive workers have stopped".into()));
        }
    }

    fn on_catalog(&mut self, id: u64, result: Result<Vec<EventSummary>, String>) {
        self.finish_catalog(id, result);
    }

    fn finish_catalog(&mut self, id: u64, result: Result<Vec<EventSummary>, String>) {
        if !self.catalog.in_flight || id != self.catalog.request {
            return;
        }
        self.catalog.in_flight = false;
        let now = self.clock.now();
        match result {
            Ok(events) => {
                self.catalog.items = catalog_items(events);
                self.catalog.fetched_at = Some(now);
                self.catalog.phase = CatalogPhase::Ready;
                self.catalog.message = None;
                self.catalog.backoff_s = CATALOG_BACKOFF_MIN_S;
                self.catalog.next_at = Some(now + CATALOG_REFRESH_S);
            }
            Err(err) => {
                let wait = self.catalog.backoff_s;
                self.catalog.phase = CatalogPhase::Failed;
                self.catalog.message =
                    Some(MessageView::new("catalog.fetch_failed").arg("text", err));
                self.catalog.next_at = Some(now + wait);
                self.catalog.backoff_s = (wait * 2.0).min(CATALOG_BACKOFF_MAX_S);
            }
        }
        self.emit_catalog();
    }

    fn emit_catalog(&mut self) {
        self.emit(EngineEvent::Catalog(self.catalog.view()));
    }

    fn analyze_catalog(&mut self, id: String, channels: Vec<Nslc>) {
        let Some(item) = self
            .catalog
            .items
            .iter()
            .find(|item| item.id == id)
            .cloned()
        else {
            self.session
                .set_message(MessageView::new("event.unknown_catalog_id").arg("id", id));
            self.emit_event();
            return;
        };
        self.analyze(
            channels,
            item.time - CATALOG_PRE_S,
            item.time + CATALOG_POST_S,
            Some(Hypocenter {
                time: item.time,
                lat: item.lat,
                lon: item.lon,
                depth_km: item.depth_km.unwrap_or(f64::NAN),
            }),
        );
    }

    fn close_event(&mut self) {
        self.session.close();
        if self.viewports.remove("analyze") {
            self.refresh_viewports(self.clock.now());
        }
        self.emit_event();
    }

    fn pump_autopick(&mut self) {
        if self.session.autopick.is_none() || self.active.is_some() {
            return;
        }
        if self.stations.is_empty() && self.stations_pending {
            self.announce_loading();
            return;
        }
        match self.window_data() {
            WindowData::Loading => self.announce_loading(),
            WindowData::Missing(channels) => {
                let message = if channels.is_empty() {
                    MessageView::new("event.no_channels")
                } else {
                    missing_message(&channels)
                };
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
                self.start_pick(method, missing);
            }
        }
    }

    fn announce_loading(&mut self) {
        self.session.mark_loading();
        let (done, total) = self.loading_counts();
        self.update_progress("loading", done, total);
    }

    fn loading_counts(&self) -> (u32, u32) {
        let channels = self.session.channels();
        let total = as_u32(channels.len());
        let Some((t0, t1)) = self.session.window() else {
            return (0, total);
        };
        let now = self.clock.now();
        let done = channels
            .iter()
            .filter(|nslc| channel_settled(&self.store.coverage(nslc, t0, t1, now)))
            .count();
        (as_u32(done), total)
    }

    /// At most ten progress notices a second. A new stage, and a count that
    /// has reached its total, are sent at once.
    fn update_progress(&mut self, stage: &str, done: u32, total: u32) {
        let same = self.session.progress().is_some_and(|progress| {
            progress.stage == stage && progress.done == done && progress.total == total
        });
        if same && self.emitted_stage.as_deref() == Some(stage) && !self.progress_dirty {
            return;
        }
        self.session.set_progress(stage, done, total);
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

    fn flush_progress(&mut self) {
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

    fn refuse_if_busy(&mut self) -> bool {
        if !self.session.is_busy() {
            return false;
        }
        self.session.set_message(MessageView::new("event.busy"));
        self.emit_event();
        true
    }

    fn abandon_job(&mut self) {
        if let Some(job) = self.active.take() {
            job.cancel.store(true, Ordering::SeqCst);
        }
        self.session.stop_running();
        self.reset_progress_gate();
    }

    fn cancel_requested(&mut self) {
        if let Some(job) = self.active.as_ref() {
            job.cancel.store(true, Ordering::SeqCst);
            return;
        }
        if self.session.autopick.is_some() || self.session.is_busy() {
            self.reset_progress_gate();
            self.session.finish_cancelled();
            self.emit_event();
        }
    }

    fn on_analysis_progress(&mut self, id: u64, stage: String, done: u32, total: u32) {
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

    fn on_analysis_done(&mut self, id: u64, result: AnalysisResult) {
        if self.active.as_ref().map(|job| job.id) != Some(id) {
            return;
        }
        let cancelled = self
            .active
            .as_ref()
            .is_some_and(|job| job.cancel.load(Ordering::SeqCst));
        let missing = self
            .active
            .take()
            .map(|job| job.missing)
            .unwrap_or_default();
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
                self.session.apply_auto(outcome);
                if !missing.is_empty() {
                    self.session.note(missing_message(&missing));
                }
                self.viewports.note_event();
                self.emit_event();
                self.emit_frames();
            }
            AnalysisResult::Pick(Err(message)) => {
                self.session.fail(message);
                self.emit_event();
            }
            AnalysisResult::Locate(Ok(located)) => {
                self.session
                    .set_origin(located.origin, located.arrivals, located.fallback_1d);
                self.viewports.note_event();
                self.emit_event();
                self.emit_frames();
            }
            AnalysisResult::Locate(Err(message)) => {
                self.session.fail(message);
                self.emit_event();
            }
            AnalysisResult::Magnitudes(magnitudes) => {
                self.session.set_magnitudes(magnitudes);
                self.emit_event();
            }
        }
    }

    fn store_picker(&mut self, method: PickMethod, picker: Arc<Picker>) {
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
        self.active = Some(ActiveJob {
            id,
            cancel,
            missing,
        });
        if self.analysis_tx.send(job).is_err() {
            self.active = None;
            self.reset_progress_gate();
            self.session
                .fail(MessageView::new("event.error").arg("text", "analysis worker has stopped"));
            self.emit_event();
        }
    }

    fn window_data(&self) -> WindowData {
        let Some((t0, t1)) = self.session.window() else {
            return WindowData::Missing(Vec::new());
        };
        let now = self.clock.now();
        classify_window(self.session.channels(), |nslc| {
            self.store.coverage(nslc, t0, t1, now)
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
            self.session
                .fail(MessageView::new("event.open_analyze_window"));
            self.emit_event();
            return;
        };
        let picker = match method {
            PickMethod::PhaseNet => self.phasenet.clone(),
            PickMethod::StaLta => self.stalta.clone(),
        };
        let traces = self.window_traces();
        let channels = self.session.channels().to_vec();
        let stations = self.stations.clone();
        let velocity = velocity_dir(self.cfg.data_dir.as_deref());
        let delay = self.cfg.job_delay;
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
            velocity_dir: velocity,
            cancel: Arc::clone(&cancel),
            delay,
        });
        self.launch(id, cancel, missing, job);
    }

    fn start_locate(&mut self, model: String, station_terms: bool) {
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
        let start = self.session.start();
        let delay = self.cfg.job_delay;
        self.session.mark_pending("locating");
        self.update_progress("locating", 0, 0);
        let (id, cancel) = self.next_job();
        let job = AnalysisJob::Locate(LocateJob {
            id,
            event,
            stations,
            model: resolved,
            start,
            fallback_1d,
            cancel: Arc::clone(&cancel),
            delay,
        });
        self.launch(id, cancel, Vec::new(), job);
    }

    fn start_magnitudes(&mut self) {
        if let Some(why) = self.session.magnitude_block() {
            self.session.set_message(why);
            self.emit_event();
            return;
        }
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
        let traces = self.window_traces();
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
            cancel: Arc::clone(&cancel),
            delay,
        });
        self.launch(id, cancel, Vec::new(), job);
    }

    fn build_tables(&mut self) {
        if self.tables.is_none() {
            let dir = table_cache_dir(self.cfg.data_dir.as_deref());
            match ModelRegistry::with_table_cache(
                velocity_dir(self.cfg.data_dir.as_deref()),
                dir,
                BuildParams::default(),
                1,
            ) {
                Ok(registry) => self.tables = Some(registry),
                Err(err) => {
                    self.session.set_message(error_text(err));
                    self.emit_event();
                    return;
                }
            }
        }
        let picked = self.pick_stations();
        let stations = if picked.is_empty() {
            self.stations.clone()
        } else {
            picked
        };
        if stations.is_empty() {
            self.session
                .set_message(MessageView::new("event.no_stations_for_tables"));
            self.emit_event();
            return;
        }
        let Some(registry) = self.tables.as_ref() else {
            return;
        };
        let queued = registry.request_tables(&stations);
        let progress = table_view(registry.table_progress());
        self.session.set_tables(progress);
        self.session
            .set_message(MessageView::new("event.building_tables").arg("queued", queued));
        self.emit_event();
    }

    fn refresh_tables(&mut self) {
        let Some(progress) = self
            .tables
            .as_ref()
            .map(|registry| registry.table_progress())
        else {
            return;
        };
        if self.session.tables_changed(table_view(progress)) {
            self.emit_event();
        }
    }

    fn pick_stations(&self) -> Vec<Station> {
        let mut ids: Vec<StationId> = self
            .session
            .event()
            .picks
            .iter()
            .map(|pick| pick.nslc.station_id())
            .collect();
        ids.sort();
        ids.dedup();
        self.stations
            .iter()
            .filter(|station| ids.contains(&station.id))
            .cloned()
            .collect()
    }

    fn emit(&mut self, event: EngineEvent) {
        if self.events.send(event).is_err() {
            self.quit = true;
        }
    }

    fn shutdown_threads(mut self, done_rx: Receiver<JobOut>) {
        self.stop_link();
        if let Some(job) = self.active.take() {
            job.cancel.store(true, Ordering::SeqCst);
        }
        let (dummy_analysis, _) = unbounded();
        drop(std::mem::replace(&mut self.analysis_tx, dummy_analysis));
        if let Some(thread) = self.analysis.take() {
            let _ = thread.join();
        }
        let (dummy, _) = unbounded();
        drop(std::mem::replace(&mut self.jobs, dummy));
        drop(done_rx);
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn analysis_worker(rx: Receiver<AnalysisJob>, tx: Sender<Msg>) {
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
    report(tx, job.id, "picking", 0, total);
    let index = StationIndex::new(job.stations);
    let progress_tx = tx.clone();
    let id = job.id;
    let on_station = move |done: usize, total: usize| {
        report(&progress_tx, id, "picking", as_u32(done), as_u32(total));
    };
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
            on_station: Some(&on_station),
            cancel: Some(&job.cancel),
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
    match associate_picks(picked.picks, &index, &job.velocity_dir) {
        Ok(_) if job.cancel.load(Ordering::SeqCst) => {
            finish(tx, job.id, AnalysisResult::Cancelled);
        }
        Ok(outcome) => finish(tx, job.id, AnalysisResult::Pick(Ok(outcome))),
        Err(_) if job.cancel.load(Ordering::SeqCst) => {
            finish(tx, job.id, AnalysisResult::Cancelled);
        }
        Err(message) => finish(tx, job.id, AnalysisResult::Pick(Err(message))),
    }
}

fn associate_picks(
    picks: Vec<Pick>,
    stations: &StationIndex,
    velocity_dir: &Path,
) -> Result<AutoOutcome, MessageView> {
    let total = picks.len();
    if total == 0 {
        return Ok(AutoOutcome {
            picks,
            rejected: 0,
            events: 0,
            start: None,
        });
    }
    let model = ModelRegistry::new(velocity_dir)
        .resolve(&ModelChoice::new(BundledModel::TaiwanH14_1D))
        .map_err(error_text)?;
    let (list, _) = assoc_stations(&picks, stations);
    let cfg = AssocConfig::default().around_stations(&list, 1.0);
    let found =
        associate(&picks, stations, model.layered.as_ref(), None, &cfg).map_err(error_text)?;
    let events = found.len();
    let Some(best) = found.into_iter().max_by(|a, b| {
        a.score
            .total_cmp(&b.score)
            .then(a.picks.len().cmp(&b.picks.len()))
    }) else {
        return Ok(AutoOutcome {
            picks: Vec::new(),
            rejected: total,
            events: 0,
            start: None,
        });
    };
    let rejected = total.saturating_sub(best.picks.len());
    Ok(AutoOutcome {
        picks: best.picks,
        rejected,
        events,
        start: Some(Hypocenter {
            time: best.origin_time,
            lat: best.lat,
            lon: best.lon,
            depth_km: best.depth_km,
        }),
    })
}

fn run_locate_job(job: LocateJob, tx: &Sender<Msg>) {
    if cancelled_during(job.delay, &job.cancel) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    let stations = StationIndex::new(job.stations);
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
            finish(
                tx,
                job.id,
                AnalysisResult::Locate(Ok(Located {
                    origin,
                    arrivals,
                    fallback_1d: job.fallback_1d,
                })),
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
    let magnitudes = compute_magnitudes(
        &job.event,
        &job.stations,
        &job.traces,
        Some(&job.model),
        &[],
        &MagnitudeConfig::default(),
    );
    if job.cancel.load(Ordering::SeqCst) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    finish(tx, job.id, AnalysisResult::Magnitudes(magnitudes));
}

fn as_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn velocity_dir(base: Option<&Path>) -> PathBuf {
    crate::assets::assets_dir(base).join("velocity")
}

/// Travel-time tables live under the app data directory. The temp directory
/// is only the fallback when no data directory was configured.
fn table_cache_dir(data_dir: Option<&Path>) -> PathBuf {
    match data_dir {
        Some(dir) => dir.join("tt-cache"),
        None => std::env::temp_dir().join("quakeneko-tt-cache"),
    }
}

fn catalog_query(now: Epoch) -> EventQuery {
    EventQuery {
        start: Some(now - CATALOG_SPAN_S),
        end: Some(now),
        area: Some(Area::Rect {
            min_lat: 21.0,
            max_lat: 26.5,
            min_lon: 119.0,
            max_lon: 123.0,
        }),
        min_magnitude: Some(3.0),
        order_by: Some(OrderBy::Time),
        ..Default::default()
    }
}

fn catalog_items(events: Vec<EventSummary>) -> Vec<CatalogItem> {
    let mut items: Vec<CatalogItem> = events.into_iter().map(catalog_item).collect();
    items.sort_by(|a, b| b.time.total_cmp(&a.time));
    items
}

fn catalog_item(event: EventSummary) -> CatalogItem {
    let mag_type = event.mag_type.trim();
    CatalogItem {
        id: event.id,
        time: event.time,
        lat: event.lat,
        lon: event.lon,
        depth_km: event.depth_km.is_finite().then_some(event.depth_km),
        magnitude: event.magnitude.filter(|value| value.is_finite()),
        mag_type: if mag_type.is_empty() {
            None
        } else {
            Some(mag_type.to_string())
        },
        place: event.location_name,
    }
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

fn error_text(err: impl ToString) -> MessageView {
    MessageView::new("event.error").arg("text", err.to_string())
}

fn table_view(progress: TableProgress) -> TableView {
    TableView {
        requested: progress.requested,
        ready: progress.ready,
        pending: progress.pending,
        building: progress.building,
        failed: progress.failed,
    }
}

fn group_streams(nslcs: &[Nslc]) -> Vec<StreamRequest> {
    let mut ordered = nslcs.to_vec();
    ordered.sort();
    let mut out: Vec<StreamRequest> = Vec::new();
    for n in ordered {
        let sel = n.seedlink_selector();
        if let Some(req) = out.iter_mut().find(|r| r.net == n.net && r.sta == n.sta) {
            if !req.selectors.contains(&sel) {
                req.selectors.push(sel);
            }
        } else {
            out.push(StreamRequest::from_nslc(&n));
        }
    }
    out
}

fn sort_unique(nslcs: &mut Vec<Nslc>) {
    nslcs.sort();
    nslcs.dedup();
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Adds the other streamed components of each channel's instrument. The rows on
/// screen are usually verticals only, but picking S and computing ML need the
/// horizontals as well.
fn with_all_components(channels: Vec<Nslc>, streams: &[Nslc]) -> Vec<Nslc> {
    let mut out = channels.clone();
    for channel in &channels {
        for stream in streams {
            let same_instrument = stream.net == channel.net
                && stream.sta == channel.sta
                && stream.loc == channel.loc
                && stream.cha.get(..2) == channel.cha.get(..2);
            if same_instrument && !out.contains(stream) {
                out.push(stream.clone());
            }
        }
    }
    out
}

/// Seconds of arrivals behind the reported packet rate. A 20 Hz channel's
/// record holds about 45 s, so a single tick is almost always empty.
const PACKET_WINDOW_S: f64 = 30.0;

fn packet_rate(arrivals: &mut VecDeque<Epoch>, now: Epoch) -> f64 {
    while arrivals
        .front()
        .is_some_and(|time| now - time > PACKET_WINDOW_S)
    {
        arrivals.pop_front();
    }
    arrivals.len() as f64 / PACKET_WINDOW_S
}

/// Keeps the channels a person can watch: being streamed, in their current epoch.
/// A station query returns every epoch since installation, including retired
/// location codes that have no data.
fn watchable_stations(mut stations: Vec<Station>, streams: &[Nslc], now: Epoch) -> Vec<Station> {
    stations.retain_mut(|station| {
        let listed = !station.channels.is_empty();
        let id = station.id.clone();
        station.channels.retain(|ch| {
            ch.active_at(now)
                && streams.iter().any(|n| {
                    n.net == id.net && n.sta == id.sta && n.loc == ch.loc && n.cha == ch.cha
                })
        });
        // A station query made with coordinates only lists no channels at all.
        !listed || !station.channels.is_empty()
    });
    stations
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(loc: &str, cha: &str, start: f64, end: Option<f64>) -> qn_core::ChannelInfo {
        qn_core::ChannelInfo {
            loc: loc.into(),
            cha: cha.into(),
            start: Some(start),
            end,
            ..Default::default()
        }
    }

    #[test]
    fn analysing_a_vertical_also_brings_its_horizontals() {
        let streams = vec![
            Nslc::new("TW", "NACB", "", "BHE"),
            Nslc::new("TW", "NACB", "", "BHN"),
            Nslc::new("TW", "NACB", "", "BHZ"),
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
    fn packet_rate_averages_recent_arrivals() {
        let mut arrivals: VecDeque<Epoch> = (0..15).map(|i| 100.0 + f64::from(i)).collect();
        assert!((packet_rate(&mut arrivals, 114.0) - 0.5).abs() < 1e-9);
        assert_eq!(arrivals.len(), 15);
        assert!((packet_rate(&mut arrivals, 135.0) - 10.0 / 30.0).abs() < 1e-9);
        assert_eq!(arrivals.len(), 10);
        assert_eq!(packet_rate(&mut arrivals, 1_000.0), 0.0);
        assert!(arrivals.is_empty());
    }

    #[test]
    fn only_current_streamed_channels_can_be_watched() {
        let mut tato = Station::new("IU", "TATO", 24.97, 121.5, 160.0);
        tato.channels = vec![
            channel("", "BHZ", 100.0, Some(200.0)),
            channel("00", "BHZ", 200.0, Some(900.0)),
            channel("00", "BHZ", 900.0, None),
            channel("10", "BHZ", 900.0, None),
        ];
        let streams = vec![Nslc::new("IU", "TATO", "00", "BHZ")];
        let kept = watchable_stations(vec![tato], &streams, 1_000.0);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].channels.len(), 1);
        assert_eq!(kept[0].channels[0].loc, "00");
        assert_eq!(kept[0].channels[0].end, None);

        let mut retired = Station::new("TW", "TATO", 24.97, 121.5, 160.0);
        retired.channels = vec![channel("", "BHZ", 100.0, Some(200.0))];
        let bare = Station::new("TW", "NACB", 24.17, 121.59, 130.0);
        let kept = watchable_stations(vec![retired, bare], &streams, 1_000.0);
        assert_eq!(
            kept.len(),
            1,
            "a station with only retired channels is dropped"
        );
        assert_eq!(kept[0].id.sta, "NACB", "coordinates-only stations stay");
    }

    #[test]
    fn median_latency_uses_the_middle_of_the_sorted_delays() {
        assert_eq!(median_latency(&[]), None);
        assert_eq!(median_latency(&[f64::NAN, f64::INFINITY]), None);
        let odd = median_latency(&[3.0, 1.0, 2.0]).unwrap();
        assert!((odd - 2.0).abs() < 1e-9);
        let even = median_latency(&[4.0, 1.0, 3.0, 2.0]).unwrap();
        assert!((even - 2.5).abs() < 1e-9);
    }

    #[test]
    fn taiwan_filter_keeps_only_the_broadband_set() {
        assert!(is_taiwan_stream(&Nslc::new("TW", "NACB", "", "BHZ")));
        assert!(is_taiwan_stream(&Nslc::new("TW", "TATO", "", "BHE")));
        assert!(is_taiwan_stream(&Nslc::new("IU", "TATO", "00", "BH1")));
        assert!(!is_taiwan_stream(&Nslc::new("IU", "TATO", "10", "BHZ")));
        assert!(!is_taiwan_stream(&Nslc::new("IU", "TATO", "", "BHZ")));
        assert!(!is_taiwan_stream(&Nslc::new("IU", "ANMO", "00", "BHZ")));
        assert!(!is_taiwan_stream(&Nslc::new("TW", "NACB", "", "HHZ")));
        assert!(!is_taiwan_stream(&Nslc::new("GE", "WLF", "", "BHZ")));
    }

    #[test]
    fn fallback_lists_the_known_stations_and_tato() {
        let streams = taiwan_fallback_streams();
        for sta in ["KMNB", "NACB", "SSLB", "TPUB", "TWGB", "YHNB", "YULB"] {
            assert!(streams.contains(&Nslc::new("TW", sta, "", "BHZ")), "{sta}");
        }
        assert!(streams.contains(&Nslc::new("IU", "TATO", "00", "BHZ")));
        assert!(streams.iter().all(is_taiwan_stream));
        assert!(streams.iter().all(|n| n.loc != "10"));
        let bhz = taiwan_bhz();
        assert_eq!(bhz.len(), 8);
        assert!(bhz.iter().all(|n| n.cha == "BHZ"));
    }

    #[test]
    fn selectors_for_one_station_are_grouped() {
        let reqs = group_streams(&[
            Nslc::new("TW", "NACB", "", "BHZ"),
            Nslc::new("TW", "NACB", "", "BHE"),
            Nslc::new("IU", "TATO", "00", "BHZ"),
        ]);
        assert_eq!(reqs.len(), 2);
        let nacb = reqs.iter().find(|r| r.sta == "NACB").unwrap();
        assert_eq!(nacb.net, "TW");
        assert!(nacb.selectors.contains(&"--BHZ".to_string()));
        assert!(nacb.selectors.contains(&"--BHE".to_string()));
        let tato = reqs.iter().find(|r| r.sta == "TATO").unwrap();
        assert_eq!(tato.selectors, vec!["00BHZ".to_string()]);
    }

    #[test]
    fn table_cache_uses_data_dir_and_temp_only_as_fallback() {
        let base = Path::new("/var/quakeneko");
        assert_eq!(table_cache_dir(Some(base)), base.join("tt-cache"));
        assert_eq!(
            table_cache_dir(None),
            std::env::temp_dir().join("quakeneko-tt-cache")
        );
    }

    #[test]
    fn manual_clock_stays_where_it_is_set() {
        let clock = ManualClock::new(10.0);
        assert_eq!(clock.now(), 10.0);
        clock.set(12.5);
        assert_eq!(EngineClock::now(&clock), 12.5);
    }

    #[test]
    fn service_source_has_no_cargo_manifest_dir_outside_tests() {
        let src = include_str!("service.rs");
        let production = strip_cfg_test(src);
        assert!(
            production.contains("fn velocity_dir"),
            "the production half of service.rs was not kept"
        );
        assert!(
            !production.contains("fn manual_clock_stays_where_it_is_set"),
            "#[cfg(test)] code was left in the production half"
        );
        assert!(
            !production.contains("CARGO_MANIFEST_DIR"),
            "service.rs uses CARGO_MANIFEST_DIR outside #[cfg(test)]"
        );
    }

    /// Source with every `#[cfg(test)]` item removed, so a search sees production code only.
    fn strip_cfg_test(src: &str) -> String {
        let mut out = String::new();
        let mut lines = src.lines();
        while let Some(line) = lines.next() {
            if line.trim_start().starts_with("#[cfg(test)]") {
                let Some(item) = next_item_line(&mut lines) else {
                    break;
                };
                skip_item(&mut lines, &item);
                continue;
            }
            out.push_str(line);
            out.push('\n');
        }
        out
    }

    fn next_item_line<'a>(lines: &mut impl Iterator<Item = &'a str>) -> Option<String> {
        for line in lines {
            let trimmed = line.trim_start();
            if trimmed.starts_with("#[") || trimmed.starts_with("//") || trimmed.is_empty() {
                continue;
            }
            return Some(line.to_string());
        }
        None
    }

    fn skip_item<'a>(lines: &mut impl Iterator<Item = &'a str>, first: &str) {
        let mut depth = first.matches('{').count() as i32 - first.matches('}').count() as i32;
        if depth <= 0 && !first.contains('{') {
            return;
        }
        for line in lines {
            depth += line.matches('{').count() as i32;
            depth -= line.matches('}').count() as i32;
            if depth <= 0 {
                return;
            }
        }
    }
}
