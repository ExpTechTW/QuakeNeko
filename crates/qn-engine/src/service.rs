//! The running engine: one thread owns the [`ChannelStore`].
//!
//! Commands, SeedLink packets, finished FDSN jobs, analysis progress and a
//! short tick all arrive on channels. The tick is the only place that calls
//! [`ChannelStore::next_requests`]. Archive reads, `INFO STREAMS` and the
//! earthquake catalogue run on a small worker pool. Auto-pick, locate and
//! magnitudes share one other thread, so a long job cannot stall downloads
//! or the frames. Every "now" comes from the [`EngineClock`] passed to
//! [`Engine::spawn`] — [`qn_net::NetClock`] in the app, [`ManualClock`] in tests.

mod analysis;
mod api;
mod autolocate;
mod catalog;
mod channel_info;
mod clock;
mod depth_phases;
mod desk_spans;
mod discord_glue;
mod discovery;
mod event_ops;
mod far_picks;
mod frames;
mod global_stations;
mod handle;
mod history_config;
mod history_fetch;
mod history_probe;
mod history_progress;
mod intensity_map;
mod intensity_report;
mod jobs;
mod live_sources;
mod magnitude_due;
mod monitor_config;
mod monitor_glue;
mod offline;
mod report;
mod seedlink_hosts;
mod source_config;
mod source_test;
mod stations_meta;
mod streams;
mod subscription_config;
mod subscriptions;
mod tables;
mod tsunami;
mod wphase_job;

pub use self::api::{
    CatalogItem, CatalogView, ChannelBufferInfo, ChannelDetailsReport, ChannelEventInfo,
    ChannelEventPickInfo, ChannelLatency, ChannelQcIssue, ChannelResponseDetails,
    ChannelSourceInfo, EngineCommand, EngineConfig, EngineEvent, EngineStopped,
    HistoryProgressView, HistoryView, Inspect, LinkPhase, LinkStats, MseedLoadedView,
    StationQcIssue,
};
pub use self::clock::{EngineClock, ManualClock};
pub use self::handle::{Engine, EngineHandle};
pub use self::history_config::{
    HistoryPlan, HistorySourceRequest, history_queries, plan_history_fetch,
};
pub use self::history_fetch::fetch_fdsn_responses_for_channels;
pub use self::history_probe::{HistoryFetchTarget, HistorySourceCatalog, probe_history_region};
pub use self::source_test::test_source_connection;
pub use self::streams::{
    AvailableServerStation, is_taiwan_stream, taiwan_bhz, taiwan_fallback_streams,
};

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use qn_core::{Epoch, Nslc, Station, StationId, Trace};
use qn_net::{
    FdsnClient, ResumePoint, SeedLinkConn, SeedLinkEvent, SeedLinkHandle, WaveServerClient,
};
use qn_picker::PhaseNet;
use qn_pipeline::models::{ModelRegistry, TableProgress};

use crate::event::{EventSession, MessageView, RowUpdate, TableView};
use crate::helicorder::Helicorders;
use crate::memory::EngineMemory;
use crate::monitor::{MonitorJob, MonitorOutcome, MonitorRuntime};
use crate::shared::TableRegistry;
use crate::sources::{DataSourceConfig, SourceProtocol, SourceStatusView};
use crate::stations::{ResponseFills, StationRegistry};
use crate::store::{ChannelStore, CoverageSpan, FetchError, VisibleWindow};
use crate::time_axis::TimeView;
use crate::viewport::Viewports;

use self::analysis::{ActiveJob, AnalysisJob, AnalysisResult};
use self::catalog::CatalogState;
use self::jobs::{ArchiveClient, Job, JobOut};

/// The engine's own viewport over the scope. It loads data and has no frames.
const SCOPE_VIEWPORT: &str = "analyze";

const DEFAULT_TICK: Duration = Duration::from_millis(200);
/// Progress notices are kept to this pace, except a stage change or a finished count.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

enum Msg {
    Cmd(EngineCommand, Sender<()>),
    Coverage {
        nslc: Nslc,
        t0: Epoch,
        t1: Epoch,
        reply: Sender<Vec<CoverageSpan>>,
    },
    Inspect(Sender<Inspect>),
    /// What the engine holds in memory.
    Memory(Sender<EngineMemory>),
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
    /// A picker worker reporting on one station (`NET.STA`). A stale `id`
    /// is ignored.
    AnalysisRow {
        id: u64,
        station: String,
        update: RowUpdate,
    },
    /// An analysis job finished. A stale `id` is ignored.
    AnalysisDone {
        id: u64,
        result: AnalysisResult,
    },
    /// The job thread loaded PhaseNet. Cached for the next auto-pick.
    PickerReady {
        picker: Arc<PhaseNet>,
    },
    RenderReport {
        theme: qn_report::Theme,
        tz_offset_secs: i32,
        version: String,
        reply: Sender<Result<Vec<u8>, String>>,
    },
    SearchStreams {
        query: String,
        limit: usize,
        reply: Sender<Vec<Nslc>>,
    },
    ListAvailableStations {
        reply: Sender<Vec<AvailableServerStation>>,
    },
    AnalyzeChannel {
        nslc: Nslc,
        t0: Option<Epoch>,
        t1: Option<Epoch>,
        calibration: crate::channel_analysis::CalibrationMode,
        reply: Sender<Result<crate::channel_analysis::ChannelAnalysisReport, String>>,
    },
    InspectChannel {
        nslc: Nslc,
        t0: Option<Epoch>,
        t1: Option<Epoch>,
        reply: Sender<ChannelDetailsReport>,
    },
    /// The intensity map's share image of `[t0, t1]` on `scale` (a frontend
    /// `IntensityScaleId`): `service/intensity_report.rs`.
    RenderIntensityReport {
        theme: qn_report::Theme,
        tz_offset_secs: i32,
        version: String,
        scale: String,
        t0: Epoch,
        t1: Epoch,
        reply: Sender<Result<Vec<u8>, String>>,
    },
    /// Every station's intensity over `[t0, t1]` (`crate::intensity_map`).
    IntensityMap {
        t0: Epoch,
        t1: Epoch,
        reply: Sender<Result<crate::intensity_map::IntensityMapView, String>>,
    },
    /// A simulation's request filled in from an event (`service/tsunami.rs`).
    TsunamiRequest {
        prefill: crate::tsunami::TsunamiPrefill,
        reply: Sender<Result<qn_tsunami::Request, String>>,
    },
    /// A Discord test message (`discord_glue`).
    DiscordTest {
        target: crate::discord::DiscordTarget,
        reply: Sender<Result<(), String>>,
    },
    /// Whether any workspace event is dirty (unsaved).
    WorkspaceDirty {
        reply: Sender<bool>,
    },
}

const MAX_AUTO_DISCOVER_CHANNELS: usize = 120;
const MAX_POLL_CHANNELS: usize = 24;

fn link_phase_str(phase: LinkPhase) -> &'static str {
    match phase {
        LinkPhase::Connecting => "connecting",
        LinkPhase::Connected => "connected",
        LinkPhase::Reconnecting => "reconnecting",
        LinkPhase::Error => "error",
        LinkPhase::Disconnected => "disconnected",
    }
}

struct ActiveSource {
    config: DataSourceConfig,
    phase: LinkPhase,
    detail: String,
    subscribed: Vec<Nslc>,
    discover_pending: bool,
    fdsn_client: Option<FdsnClient>,
    ws_client: Option<WaveServerClient>,
    stations: Vec<Station>,
    stations_pending: bool,
    last_poll: Option<Instant>,
    poll_in_flight: bool,
}

/// The SeedLink connection shared by the enabled sources on a normalized
/// `host:port`.
struct HostSeedLink {
    /// Original `host:port` string for dialing and logging.
    host: String,
    handle: Option<SeedLinkHandle>,
    /// Where each station's data stopped, preserved across reconnects.
    resume: HashMap<StationId, ResumePoint>,
    /// Sorted union of NSLCs requested on the connection.
    active_streams: Vec<Nslc>,
    /// Already-open SeedLink socket from `INFO STREAMS`, consumed on first start.
    initial_conn: Option<SeedLinkConn>,
    /// Debounced restart deadline set by `subscribe`/`unsubscribe`, or the
    /// backoff deadline set when a finished worker is reaped.
    restart_at: Option<Instant>,
    /// Consecutive reaped workers since the last `Connected`; the next
    /// restart is delayed by `reconnect_min * 2^(attempts-1)`, capped at
    /// `reconnect_max`.
    reconnect_attempts: u32,
}

impl ActiveSource {
    fn status_view(&self, available_stations: usize) -> SourceStatusView {
        let fdsn_only = self.config.is_fdsn_only();
        let protocol = if fdsn_only {
            SourceProtocol::Fdsn
        } else {
            self.config.protocol
        };
        let endpoint = if fdsn_only || self.config.protocol == SourceProtocol::Fdsn {
            self.config.effective_fdsn().unwrap_or("").to_string()
        } else {
            self.config.effective_host()
        };
        SourceStatusView {
            id: self.config.id.clone(),
            name: self.config.name.clone(),
            protocol,
            endpoint,
            phase: link_phase_str(self.phase).to_string(),
            detail: self.detail.clone(),
            channels: self.subscribed.len(),
            streams: self.subscribed.iter().map(ToString::to_string).collect(),
            available_stations,
        }
    }

    fn archive_client(&self) -> Option<ArchiveClient> {
        if let Some(c) = &self.fdsn_client {
            Some(ArchiveClient::Fdsn(c.clone()))
        } else {
            self.ws_client
                .as_ref()
                .map(|c| ArchiveClient::WaveServer(c.clone()))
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
    /// Scope channels that have settled during the current wait for data.
    /// A settled channel stays settled until the next wait starts, so a
    /// near-now archive recheck does not take back a counted channel or hold
    /// the job.
    scope_settled: BTreeSet<Nslc>,
    /// The record each scope vertical needs for the teleseismic magnitudes
    /// beyond the scope window ([`qn_magnitude::fetch_span`]), set when a
    /// magnitude job starts waiting. While it waits the store loads them
    /// like a viewer's windows ([`analysis::MAGNITUDE_VIEWER`]); the job
    /// reads them with the scope window.
    magnitude_spans: BTreeMap<Nslc, (Epoch, Epoch)>,
    /// The location's message (its global-model or 1-D fallback note) when
    /// a desk location started the magnitude job itself: the job's
    /// successful end shows it again instead of clearing the message.
    magnitude_note: Option<MessageView>,
    /// 加入全球測站: the request under way and the stations the station
    /// service last listed ([`global_stations::GlobalStations`]).
    global_stations: global_stations::GlobalStations,
    /// The distant stations' P picked for the current event, its
    /// relocation and magnitudes, step by step ([`far_picks::FarState`]).
    far: Option<far_picks::FarState>,
    /// The teleseismic depth-phase step: the run under way and the
    /// outcomes remembered ([`depth_phases::DepthPhases`]).
    depth: depth_phases::DepthPhases,
    /// The model the desk's 定位 last located in (its name and station
    /// terms): the far picks relocate in it ([`Actor::chain_model`]).
    last_locate: Option<(String, bool)>,
    /// The review desk's teleseismic spans its records lack, being fetched
    /// for a magnitude job, and those already asked for
    /// ([`desk_spans::DeskSpans`]).
    desk_spans: desk_spans::DeskSpans,
    /// A review desk's magnitudes follow their inputs: what was read of
    /// them and whether a run is due ([`magnitude_due::MagnitudeDue`]).
    magnitude_due: magnitude_due::MagnitudeDue,
    last_progress_emit: Option<Instant>,
    progress_dirty: bool,
    last_stats_now: Option<Epoch>,
    last_evict_now: Option<Epoch>,
    sources: Vec<ActiveSource>,
    /// The configured list as the last startup or Apply connected it. A
    /// source connected by hand later uses its form here, so edits that wait
    /// for Apply do not reach the connection (docs/STATE.md, "Connecting sources").
    applied_sources: Vec<DataSourceConfig>,
    /// Statuses of sources disconnected one by one, phase `disconnected`,
    /// listed after the running ones until the source runs again.
    parked: Vec<SourceStatusView>,
    /// Multiplexed SeedLink connections keyed by normalized `host:port`.
    host_links: BTreeMap<String, HostSeedLink>,
    /// Cancellation flag shared by in-flight SeedLink `INFO STREAMS` jobs of
    /// the current `generation`.
    discover_cancel: Arc<AtomicBool>,
    generation: u64,
    subscribed: Vec<Nslc>,
    /// User-added live stream subscriptions (from `EngineCommand::Subscribe`)
    /// preserved across SeedLink discovery and source reconnects until
    /// explicitly removed via `EngineCommand::Unsubscribe`. The live engine
    /// starts them from the stored `subscriptions.pinned` and keeps that
    /// section in step (docs/STATE.md, "Subscriptions").
    extra_subscribed: Vec<Nslc>,
    /// Full catalog of data streams discovered via `INFO STREAMS` across
    /// connected SeedLink servers, searchable on demand without subscribing all.
    available_streams: Vec<Nslc>,
    /// Per-host (`normalize_host_key`) streams discovered via `INFO STREAMS`,
    /// used to route manual subscriptions to the right SeedLink host and report
    /// per-source available station counts.
    host_available_streams: HashMap<String, Vec<Nslc>>,
    phase: LinkPhase,
    /// Samples arrived since the last tick.
    new_samples: bool,
    coverage_dirty: bool,
    /// Arrival times of recent live packets.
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
    /// What the response store filled into [`Self::stations`]: taken out
    /// again before the stations reach the shared registry, and when the
    /// store changes (docs/STATE.md, "Responses").
    response_fills: ResponseFills,
    /// The stations every engine of the process learned with finite
    /// coordinates (docs/STATE.md, "Station metadata"): [`crate::SharedState::stations`], or a
    /// private registry without shared state. It keeps coordinates across a
    /// source switch to a relay whose FDSN omits them, and carries them
    /// between the live engine and the manual ones.
    station_registry: StationRegistry,
    /// [`StationRegistry::revision`] when this engine last looked.
    station_revision: u64,
    /// `(source_idx, station_id)` pairs already queried for FDSN metadata in the
    /// current generation, preventing duplicate cross-source enrichment requests.
    coords_enriched: BTreeSet<(usize, StationId)>,
    /// Outstanding station requests by source. An endpoint refresh invalidates
    /// only its own previous requests, even if other endpoints are still busy.
    station_requests: HashMap<usize, BTreeSet<u64>>,
    station_request_seq: u64,
    stations_pending: bool,
    registry: ModelRegistry,
    /// Present once a 3-D table build was asked for: this engine's
    /// registry over its table service, counting its own stations' progress.
    tables: Option<ModelRegistry>,
    /// Where [`Self::tables`] opens its service: the process's one
    /// [`crate::SharedState::tables`], so every engine shares each station's
    /// build (docs/STATE.md, "Travel-time tables"), or a private one without shared state.
    table_registry: TableRegistry,
    phasenet: Option<Arc<PhaseNet>>,
    catalog: CatalogState,
    monitor: MonitorRuntime,
    monitor_tx: Sender<MonitorJob>,
    monitor_rx: Receiver<MonitorOutcome>,
    monitor_thread: Option<JoinHandle<()>>,
    offline_mode: bool,
    offline_files: Vec<String>,
    offline_span: Option<(Epoch, Epoch)>,
    offline_traces: usize,
    history_seq: u64,
    /// The FDSN service the last history fetch read (its first FDSN
    /// target, else its first fallback): the review desk's station service
    /// for 加入全球測站. Cleared when imported files replace the data.
    history_fdsn: Option<String>,
    last_station_qc: Vec<StationQcIssue>,
    last_channel_qc: Vec<ChannelQcIssue>,
    last_qc_scan_now: Option<Epoch>,
    /// The intensity map's worker and cache.
    intensity: crate::intensity_map::IntensityRunner,
    /// The tsunami simulations. The handle has them too.
    tsunami: crate::tsunami::Tsunami,
    /// The live monitor's Discord notifications.
    discord: discord_glue::DiscordRuntime,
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
        if config.offline {
            store.set_offline(true);
        }
        let offline_mode = config.offline;
        let velocity = velocity_dir(config.data_dir.as_deref());
        let tsunami = crate::tsunami::Tsunami::new(
            config.data_dir.as_deref(),
            config.tsunami_downloads,
            events.clone(),
        );
        let station_registry = config
            .shared
            .as_ref()
            .map_or_else(StationRegistry::new, |shared| shared.stations.clone());
        let station_revision = station_registry.revision();
        let table_registry = config
            .shared
            .as_ref()
            .map_or_else(TableRegistry::new, |shared| shared.tables.clone());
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
            scope_settled: BTreeSet::new(),
            magnitude_spans: BTreeMap::new(),
            magnitude_note: None,
            global_stations: global_stations::GlobalStations::default(),
            far: None,
            depth: depth_phases::DepthPhases::default(),
            last_locate: None,
            desk_spans: desk_spans::DeskSpans::default(),
            magnitude_due: magnitude_due::MagnitudeDue::default(),
            last_progress_emit: None,
            progress_dirty: false,
            last_stats_now: None,
            last_evict_now: None,
            sources: Vec::new(),
            applied_sources: Vec::new(),
            parked: Vec::new(),
            host_links: BTreeMap::new(),
            discover_cancel: Arc::new(AtomicBool::new(false)),
            generation: 0,
            subscribed: Vec::new(),
            extra_subscribed: Vec::new(),
            available_streams: Vec::new(),
            host_available_streams: HashMap::new(),
            phase: LinkPhase::Disconnected,
            new_samples: false,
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
            response_fills: ResponseFills::default(),
            station_registry,
            station_revision,
            coords_enriched: BTreeSet::new(),
            station_requests: HashMap::new(),
            station_request_seq: 0,
            stations_pending: false,
            registry: ModelRegistry::new(velocity),
            tables: None,
            table_registry,
            phasenet: None,
            catalog: CatalogState::new(),
            monitor: MonitorRuntime::new(),
            monitor_tx: unbounded().0,
            monitor_rx: unbounded().1,
            monitor_thread: None,
            offline_mode,
            offline_files: Vec::new(),
            offline_span: None,
            offline_traces: 0,
            history_seq: 0,
            history_fdsn: None,
            last_station_qc: Vec::new(),
            last_channel_qc: Vec::new(),
            last_qc_scan_now: None,
            intensity: crate::intensity_map::IntensityRunner::default(),
            tsunami,
            discord: discord_glue::DiscordRuntime::default(),
        }
    }

    fn effective_now(&self) -> Epoch {
        let now = self.clock.now();
        if let Some((_, max_t)) = self.offline_span
            && self.offline_mode
            && max_t.is_finite()
        {
            now.max(max_t)
        } else {
            now
        }
    }

    fn run(mut self, cmd_rx: Receiver<Msg>, done_rx: Receiver<JobOut>) {
        if !self.cfg.offline {
            self.poll_catalog(false);
        }
        self.emit_saved_events();
        if !self.cfg.offline {
            self.monitor_startup();
            self.discord_startup();
        }
        if self.runs_startup_steps() {
            // From the store's values, before any command: the pins first,
            // so the source startup routes them (docs/STATE.md, "Startup").
            self.run_pins_startup();
            self.run_source_startup();
            self.run_monitor_startup();
        }
        let mut next_tick = Instant::now();
        // Each host's event receiver, kept across wakes so draining them
        // reuses one buffer. Emptied right after the drain: a link reaped
        // or restarted below must not stay in it.
        let mut link_rxs: Vec<(String, Receiver<SeedLinkEvent>)> = Vec::new();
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
            while let Ok(out) = self.monitor_rx.try_recv() {
                self.on_monitor(out);
            }
            let mut sta_triggered = false;
            for (host_key, host) in &self.host_links {
                if let Some(handle) = &host.handle {
                    link_rxs.push((host_key.clone(), handle.events.clone()));
                }
            }
            for (host_key, rx) in &link_rxs {
                while let Ok(ev) = rx.try_recv() {
                    if self.on_seedlink_host(host_key, ev) {
                        sta_triggered = true;
                    }
                }
            }
            link_rxs.clear();
            if sta_triggered {
                self.pump_monitor();
            }
            self.reap_host_links();
            self.flush_due_host_restarts();
            self.follow_depth_phases();
            self.follow_magnitude_inputs();
            if Instant::now() >= next_tick {
                self.on_tick();
                next_tick = Instant::now() + self.tick_period();
            }
            let now_inst = Instant::now();
            let mut wake_at = next_tick;
            if let Some(due) = self.magnitude_wake() {
                wake_at = wake_at.min(due);
            }
            for link in self.host_links.values() {
                if let Some(deadline) = link.restart_at
                    && deadline < wake_at
                {
                    wake_at = deadline;
                }
            }
            let wait = wake_at.saturating_duration_since(now_inst);
            // Nothing changes `self` while it waits, so the select borrows
            // the receivers of the links as they are now.
            let mut sel = crossbeam_channel::Select::new();
            let _cmd = sel.recv(&cmd_rx);
            let _job = sel.recv(&done_rx);
            let _monitor = sel.recv(&self.monitor_rx);
            for handle in self.host_links.values().filter_map(|h| h.handle.as_ref()) {
                sel.recv(&handle.events);
            }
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
            Msg::AnalysisRow {
                id,
                station,
                update,
            } => self.on_analysis_row(id, &station, update),
            Msg::AnalysisDone { id, result } => self.on_analysis_done(id, result),
            Msg::PickerReady { picker } => self.store_picker(picker),
            Msg::Coverage {
                nslc,
                t0,
                t1,
                reply,
            } => {
                let now = self.effective_now();
                let _ = reply.send(self.store.coverage(&nslc, t0, t1, now));
            }
            Msg::Inspect(reply) => {
                let _ = reply.send(self.inspect());
            }
            Msg::Memory(reply) => {
                let mut drawing = self.viewports.memory();
                drawing += self.helicorders.memory();
                let mut memory = EngineMemory::of(&self.store, drawing, self.active.is_some());
                (memory.simulations, memory.simulating) = self.tsunami.memory();
                let _ = reply.send(memory);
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
                let now = self.effective_now();
                self.refresh_viewports(now);
                let _ = reply.send(self.viewports.resolved(&id, now));
            }
            Msg::RenderReport {
                theme,
                tz_offset_secs,
                version,
                reply,
            } => self.render_report(theme, tz_offset_secs, version, reply),
            Msg::SearchStreams {
                query,
                limit,
                reply,
            } => {
                let _ = reply.send(self.search_available_streams(&query, limit));
            }
            Msg::ListAvailableStations { reply } => {
                let _ = reply.send(self.list_available_stations());
            }
            Msg::AnalyzeChannel {
                nslc,
                t0,
                t1,
                calibration,
                reply,
            } => {
                let res = crate::channel_analysis::analyze_channel_from_store(
                    &self.store,
                    &self.stations,
                    &nslc,
                    t0,
                    t1,
                    calibration,
                );
                let _ = reply.send(res);
            }
            Msg::InspectChannel {
                nslc,
                t0,
                t1,
                reply,
            } => {
                let _ = reply.send(self.inspect_channel_details(&nslc, t0, t1));
            }
            Msg::RenderIntensityReport {
                theme,
                tz_offset_secs,
                version,
                scale,
                t0,
                t1,
                reply,
            } => self.render_intensity_report(theme, tz_offset_secs, version, scale, t0, t1, reply),
            Msg::IntensityMap { t0, t1, reply } => self.intensity_map(t0, t1, reply),
            Msg::TsunamiRequest { prefill, reply } => {
                let _ = reply.send(self.tsunami_request(&prefill));
            }
            Msg::DiscordTest { target, reply } => self.discord_test(target, reply),
            Msg::WorkspaceDirty { reply } => {
                let dirty = self
                    .session
                    .workspace()
                    .events()
                    .iter()
                    .any(|event| event.dirty);
                let _ = reply.send(dirty);
            }
        }
    }

    fn on_command(&mut self, cmd: EngineCommand) {
        match cmd {
            EngineCommand::ConnectSources(list) => {
                self.take_over_sources();
                self.connect_sources(list, false);
            }
            EngineCommand::ReconnectSources(list) => {
                self.take_over_sources();
                self.connect_sources(list, true);
            }
            EngineCommand::RefreshSourceFdsn(id) => self.refresh_source_fdsn(&id),
            EngineCommand::ApplyGlobalCatalog => self.apply_global_catalog(),
            EngineCommand::Disconnect => {
                self.take_over_sources();
                self.disconnect();
            }
            EngineCommand::ApplySources => self.apply_sources(),
            EngineCommand::ConnectSource { id } => self.connect_source(&id),
            EngineCommand::DisconnectSource { id } => self.disconnect_source(&id),
            EngineCommand::ConnectAllSources => self.connect_all_sources(),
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
                    self.refresh_viewports(self.effective_now());
                    self.ensure_viewport_stations();
                    self.emit_frames();
                }
            }
            EngineCommand::SetHelicorder(spec) => {
                if self.helicorders.set(spec) {
                    self.refresh_viewports(self.effective_now());
                    self.ensure_viewport_stations();
                    self.emit_frames();
                }
            }
            EngineCommand::RemoveViewport(id) => {
                let dropped = self.viewports.remove(&id) || self.helicorders.remove(&id);
                if dropped {
                    self.refresh_viewports(self.clock.now());
                }
            }
            EngineCommand::NewEvent => self.new_event(),
            EngineCommand::LoadCatalogEvent { id } => self.load_catalog_event(id),
            EngineCommand::PlacePick { nslc, phase, time } => {
                if self.refuse_if_busy() {
                    return;
                }
                let result = self.session.place(nslc.clone(), phase, time);
                self.grow_scope_after(result, &nslc);
                self.finish_edit(result);
            }
            EngineCommand::MovePick { id, time } => {
                self.pick_edit_growing(&id, |session| session.move_pick(&id, time));
            }
            EngineCommand::SetPhase { id, phase } => {
                self.pick_edit(|session| session.set_phase(&id, phase));
            }
            EngineCommand::SetUncertainty { id, uncertainty } => {
                self.pick_edit(|session| session.set_uncertainty(&id, uncertainty));
            }
            EngineCommand::SetPolarity { id, polarity } => {
                self.pick_edit(|session| session.set_polarity(&id, polarity));
            }
            EngineCommand::SetWeight { id, weight } => {
                self.pick_edit(|session| session.set_weight(&id, weight));
            }
            EngineCommand::DeletePick { id } => {
                self.pick_edit(|session| session.delete_pick(&id));
            }
            EngineCommand::AssociatePick { id } => {
                self.pick_edit_growing(&id, |session| session.associate_pick(&id));
            }
            EngineCommand::UnassociatePick { id } => {
                self.pick_edit(|session| session.unassociate_pick(&id));
            }
            EngineCommand::SelectEvent { id } => self.select_event(&id),
            EngineCommand::RemoveEvent { id, keep_picks } => self.remove_event(&id, keep_picks),
            EngineCommand::ClearWorkspace => self.clear_workspace(),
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
            EngineCommand::AutoPick { channels, t0, t1 } => {
                if self.refuse_if_busy() {
                    return;
                }
                self.auto_pick(channels, t0, t1);
            }
            EngineCommand::Locate {
                model,
                station_terms,
            } => {
                if self.refuse_if_busy() {
                    return;
                }
                self.last_locate = Some((model.clone(), station_terms));
                self.start_locate(model, station_terms);
            }
            EngineCommand::AddGlobalStations => self.add_global_stations(),
            EngineCommand::CancelJob => self.cancel_requested(),
            EngineCommand::BuildTables3d => self.build_tables(),
            EngineCommand::RefreshCatalog => self.poll_catalog(true),
            EngineCommand::SaveEvent => {
                let _ = self.save_event();
            }
            EngineCommand::SaveEvents { ids } => self.save_events(&ids),
            EngineCommand::OpenEvent { path } => self.open_event(&path),
            EngineCommand::ExportEvent { format } => self.export_event(format),
            EngineCommand::ListSavedEvents => self.emit_saved_events(),
            EngineCommand::OpenAutoEvent { id } => self.open_auto_event(&id),
            EngineCommand::MonitorDeleteAutoEvent { id } => self.monitor_delete_auto_event(&id),
            EngineCommand::MonitorStart => self.monitor_start(),
            EngineCommand::MonitorStop => self.monitor_stop(),
            EngineCommand::MonitorConfigure(settings) => self.monitor_configure(settings),
            EngineCommand::MonitorReplay { t0, t1, speed } => {
                self.monitor_replay(t0, t1, speed);
            }
            EngineCommand::LoadMseed { paths, append } => self.load_mseed(paths, append),
            EngineCommand::FetchHistory {
                t0,
                t1,
                targets,
                fallback_sources,
            } => self.fetch_history(t0, t1, targets, fallback_sources),
            EngineCommand::RefreshResponses { clear_missing } => {
                self.refresh_responses(clear_missing);
            }
            EngineCommand::Shutdown => self.quit = true,
        }
    }

    fn on_job(&mut self, job: JobOut) {
        match job {
            JobOut::Fetch { id, result } => self.on_fetch(id, result),
            JobOut::Stations {
                request,
                source_idx,
                result,
                last,
            } => self.on_stations(request, source_idx, result, last),
            JobOut::Discover {
                generation,
                source_idx,
                streams,
                stations,
                warning,
                error,
            } => self.on_discover(generation, source_idx, streams, stations, warning, error),
            JobOut::DiscoverSeedlinkHost {
                generation,
                host_key,
                results,
                all_streams,
                reused_conn,
            } => self.on_discover_seedlink_host(
                generation,
                host_key,
                results,
                all_streams,
                reused_conn,
            ),
            JobOut::PollSource {
                generation,
                source_idx,
                result,
            } => self.on_poll_source(generation, source_idx, result),
            JobOut::Catalog { id, result } => self.on_catalog(id, result),
            JobOut::HistoryProgress {
                seq,
                t0,
                t1,
                progress,
            } => self.on_history_progress(seq, t0, t1, progress),
            JobOut::HistoryFetch {
                seq,
                t0,
                t1,
                traces,
                stations,
                report,
            } => self.on_history_fetch(seq, t0, t1, traces, stations, report),
            JobOut::GlobalStations { seq, listing } => self.on_global_query(seq, listing),
            JobOut::GlobalProgress { seq, done, total } => {
                self.on_global_progress(seq, done, total);
            }
            JobOut::GlobalFetch {
                seq,
                traces,
                stations,
            } => self.on_global_fetch(seq, traces, stations),
            JobOut::DeskProgress { seq, channels } => self.on_desk_progress(seq, &channels),
            JobOut::DeskSpans {
                seq,
                traces,
                stations,
            } => self.on_desk_fetch(seq, traces, stations),
        }
    }

    fn on_fetch(&mut self, id: u64, result: Result<Vec<Trace>, String>) {
        let now = self.clock.now();
        match result {
            Ok(traces) => {
                if traces.is_empty() {
                    self.helicorders.note_coverage();
                }
                self.new_samples |= !traces.is_empty();
                for t in &traces {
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
        self.pump_waiting();
    }

    fn on_tick(&mut self) {
        self.follow_station_registry();
        let now = self.effective_now();
        self.refresh_viewports(now);
        if self.has_archive_client() {
            let reqs = self.store.next_requests(now, &self.cfg.limits);
            if !reqs.is_empty() {
                self.coverage_dirty = true;
            }
            for req in reqs {
                let clients = self.clients_for_nslcs(&req.nslcs);
                if clients.is_empty() {
                    self.store.fetch_finished(req.id, Err(FetchError), now);
                    continue;
                }
                self.requests_issued += 1;
                self.max_request_end = Some(match self.max_request_end {
                    Some(end) => end.max(req.t1),
                    None => req.t1,
                });
                let job = Job::Fetch {
                    id: req.id,
                    clients,
                    nslcs: req.nslcs,
                    t0: req.t0,
                    t1: req.t1,
                };
                if self.jobs.send(job).is_err() {
                    self.store.fetch_finished(req.id, Err(FetchError), now);
                    self.problem("archive workers have stopped".into());
                }
            }
        }
        if !self.offline_mode {
            self.poll_non_seedlink_sources(now);
        }
        let had_data = std::mem::take(&mut self.new_samples);
        self.emit_frames();
        if had_data
            || self
                .last_stats_now
                .is_none_or(|prev| (now - prev).abs() >= 1.0)
        {
            self.last_stats_now = Some(now);
            self.emit_stats(now);
        }
        if !self.offline_mode
            && had_data
            && self
                .last_qc_scan_now
                .is_none_or(|prev| (now - prev).abs() >= 10.0)
        {
            self.last_qc_scan_now = Some(now);
            self.refresh_station_qc(false);
        }
        // Bound long-running live RAM usage: evict oldest out-of-view samples
        // every 30 s when the store exceeds 512 MiB.
        if self
            .last_evict_now
            .is_none_or(|prev| (now - prev).abs() >= 30.0)
        {
            self.last_evict_now = Some(now);
            self.store.evict(512 * 1024 * 1024, now);
        }
        self.flush_progress();
        self.pump_waiting();
        self.refresh_tables();
        if !self.cfg.offline {
            self.poll_catalog(false);
            self.pump_monitor();
            self.emit_monitor_view(false);
        }
    }

    fn inspect(&self) -> Inspect {
        Inspect {
            now: self.clock.now(),
            source: self.aggregate_source_name().unwrap_or_default(),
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

    fn emit_status(&mut self, source: &str, detail: String) {
        self.emit(EngineEvent::Status {
            source: source.to_string(),
            phase: self.phase,
            detail,
        });
    }

    fn emit(&mut self, event: EngineEvent) {
        if self.events.send(event).is_err() {
            self.quit = true;
        }
    }

    fn shutdown_threads(mut self, done_rx: Receiver<JobOut>) {
        self.stop_all_links();
        self.intensity.shutdown();
        self.tsunami.shutdown();
        self.discord_shutdown();
        if let Some(job) = self.active.take() {
            job.cancel.store(true, Ordering::SeqCst);
        }
        let (dummy_analysis, _) = unbounded();
        drop(std::mem::replace(&mut self.analysis_tx, dummy_analysis));
        if let Some(thread) = self.analysis.take() {
            let _ = thread.join();
        }
        let (dummy_monitor, _) = unbounded();
        drop(std::mem::replace(&mut self.monitor_tx, dummy_monitor));
        if let Some(thread) = self.monitor_thread.take() {
            let _ = thread.join();
        }
        let (dummy, _) = unbounded();
        drop(std::mem::replace(&mut self.jobs, dummy));
        drop(done_rx);
        // Workers exit when the job channel closes, but an in-flight
        // request (a catalogue fetch, a waveform download) may still be
        // running against its client timeout. Detach rather than join:
        // the actor is gone, results go nowhere, and the worker ends
        // when its request does.
        self.workers.clear();
    }
}

/// The travel-time catalogue extracted under the assets directory.
fn velocity_dir(base: Option<&Path>) -> PathBuf {
    crate::assets::assets_dir(base).join(crate::assets::TRAVELTIME_DIR)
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

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `(path, text)` of a source file, read at compile time.
    macro_rules! source {
        ($path:literal) => {
            ($path, include_str!($path))
        };
    }

    /// `service.rs` and every file under `service/`.
    const SOURCES: &[(&str, &str)] = &[
        source!("service.rs"),
        source!("service/analysis.rs"),
        source!("service/api.rs"),
        source!("service/autolocate.rs"),
        source!("service/catalog.rs"),
        source!("service/channel_info.rs"),
        source!("service/clock.rs"),
        source!("service/depth_phases.rs"),
        source!("service/desk_spans.rs"),
        source!("service/discord_glue.rs"),
        source!("service/discovery.rs"),
        source!("service/event_ops.rs"),
        source!("service/far_picks.rs"),
        source!("service/frames.rs"),
        source!("service/global_stations.rs"),
        source!("service/handle.rs"),
        source!("service/history_config.rs"),
        source!("service/history_fetch.rs"),
        source!("service/history_probe.rs"),
        source!("service/history_progress.rs"),
        source!("service/intensity_map.rs"),
        source!("service/intensity_report.rs"),
        source!("service/jobs.rs"),
        source!("service/live_sources.rs"),
        source!("service/magnitude_due.rs"),
        source!("service/monitor_config.rs"),
        source!("service/monitor_glue.rs"),
        source!("service/offline.rs"),
        source!("service/report.rs"),
        source!("service/seedlink_hosts.rs"),
        source!("service/source_config.rs"),
        source!("service/source_test.rs"),
        source!("service/stations_meta.rs"),
        source!("service/streams.rs"),
        source!("service/subscription_config.rs"),
        source!("service/subscriptions.rs"),
        source!("service/tables.rs"),
        source!("service/tsunami.rs"),
        source!("service/wphase_job.rs"),
    ];

    #[test]
    fn service_source_has_no_cargo_manifest_dir_outside_tests() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/service");
        let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
            .expect("src/service is readable")
            .map(|entry| entry.expect("directory entry").file_name())
            .map(|name| format!("service/{}", name.to_string_lossy()))
            .filter(|path| path.ends_with(".rs"))
            .collect();
        on_disk.sort();
        let listed: Vec<&str> = SOURCES.iter().skip(1).map(|(path, _)| *path).collect();
        assert_eq!(
            listed, on_disk,
            "SOURCES must list every file under service/"
        );

        let production: String = SOURCES.iter().map(|(_, src)| strip_cfg_test(src)).collect();
        assert!(
            production.contains("fn velocity_dir"),
            "the production half of service.rs was not kept"
        );
        assert!(
            !production.contains("fn manual_clock_stays_where_it_is_set"),
            "#[cfg(test)] code was left in the production half"
        );
        for (path, src) in SOURCES {
            assert!(
                !strip_cfg_test(src).contains("CARGO_MANIFEST_DIR"),
                "{path} uses CARGO_MANIFEST_DIR outside #[cfg(test)]"
            );
        }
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

    #[test]
    fn fdsn_only_seedlink_source_reports_fdsn_protocol_without_duplicate_detail() {
        let cfg = DataSourceConfig {
            id: "earthscope".into(),
            name: "EarthScope".into(),
            enabled: true,
            protocol: SourceProtocol::Seedlink,
            endpoint: "rtserve.earthscope.org:18000".into(),
            fdsn: "https://service.earthscope.org".into(),
            filter: String::new(),
            use_seedlink: false,
            use_fdsn: true,
            auto_connect: true,
            discover_taiwan: false,
            poll_secs: 60,
            streams: Vec::new(),
        };
        let active = ActiveSource {
            config: cfg,
            phase: LinkPhase::Connected,
            detail: String::new(),
            subscribed: Vec::new(),
            discover_pending: false,
            fdsn_client: None,
            ws_client: None,
            stations: Vec::new(),
            stations_pending: false,
            last_poll: None,
            poll_in_flight: false,
        };
        let view = active.status_view(0);
        assert_eq!(view.protocol, SourceProtocol::Fdsn);
        assert_eq!(view.endpoint, "https://service.earthscope.org");
        assert!(view.detail.is_empty());
    }
}
