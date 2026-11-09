//! The real backend: SeedLink and FDSN through `qn-net`, display DSP through `qn-dsp`,
//! and picking, location, magnitudes and export through `qn-pipeline`.
//!
//! # Threads and queues
//!
//! - A **coordinator** thread owns the SeedLink sessions and handles every [`Command`]
//!   in order; it never blocks on the network or on computation.
//! - Per SeedLink server, one `qn_net::seedlink` client thread plus a **forwarder** thread
//!   that turns its events into messages. Changing a server's subscriptions restarts its
//!   client: stations it already streamed resume from their last packet sequence number
//!   (`DATA <seq+1>`, seeded through `SeedLinkConfig::resume`, so nothing is lost or
//!   re-sent), new ones by `TIME` (see [`resume_time`]).
//! - Worker pools: **net** (FDSN requests, `INFO STREAMS`), **dsp** (display filters,
//!   spectrograms) and **pipeline** (auto-picking, location, magnitudes, export; PhaseNet
//!   itself fans out on rayon).
//! - Everything reaches the UI through one [`Outbox`]: control messages in order, and live
//!   packets in a [`LiveQueue`] that merges contiguous packets per channel and is capped
//!   in samples, dropping the oldest data when the UI falls behind, so a flood of packets
//!   can never stall the UI thread. The waker fires when the outbox goes from empty to
//!   non-empty.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, select, tick, unbounded};
use parking_lot::{Mutex, RwLock};
use qn_core::{Epoch, Nslc, Station, StationId, Trace};
use qn_net::{
    Area, DataRequest, FdsnClient, SeedLinkConfig, SeedLinkEvent, SeedLinkHandle, StreamInfo,
    StreamRequest,
};

use super::dsp::{LiveDsp, filter_window, spectrogram_grid};
use super::pipeline::{Pipeline, export_bytes};
use super::{
    Backend, BackendSettings, CatalogEntry, Command, ConnectionStatus, DataSource, EventQuery,
    FdsnProvider, GeoRegion, LinkStats, LogLevel, Message, RequestId, SeedLinkServer, StationQuery,
    TableStatus, Waker, io, wildcard_match,
};

type Clock = Arc<dyn Fn() -> Epoch + Send + Sync>;

/// Tuning of the real backend.
#[derive(Clone, Debug)]
pub struct RealConfig {
    /// The pipeline's assets (velocity models); `None` = [`super::assets::assets_dir`].
    pub assets: Option<std::path::PathBuf>,
    /// Where 3-D travel-time tables are cached; `None` = no 3-D tables (1-D fallback).
    pub table_cache: Option<std::path::PathBuf>,
    /// Grid and domain of the 3-D table builds.
    pub table_params: qn_velocity::BuildParams,
    /// Most live samples queued for the UI before the oldest are dropped.
    pub live_cap_samples: usize,
    /// Concurrent network requests.
    pub net_threads: usize,
    /// Timeout of SeedLink `INFO` requests.
    pub info_timeout: Duration,
    /// Timeout of one FDSN request.
    pub fdsn_timeout: Duration,
    /// How often link statistics are reported.
    pub stats_interval: Duration,
    /// Streams per dataselect request.
    pub dataselect_chunk: usize,
    /// Initial settings.
    pub settings: BackendSettings,
}

impl Default for RealConfig {
    fn default() -> Self {
        Self {
            assets: None,
            table_cache: super::assets::cache_dir().map(|d| d.join("tt3d")),
            table_params: qn_velocity::BuildParams::default(),
            live_cap_samples: 4_000_000,
            net_threads: 4,
            info_timeout: Duration::from_secs(60),
            fdsn_timeout: Duration::from_secs(120),
            stats_interval: Duration::from_secs(2),
            dataselect_chunk: 40,
            settings: BackendSettings {
                seedlink_rewind_s: 60.0,
                ..Default::default()
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Queues
// ---------------------------------------------------------------------------

/// Live packets waiting for the UI: contiguous packets of a channel are merged, and the
/// total is capped in samples (oldest dropped first).
#[derive(Debug)]
pub struct LiveQueue {
    traces: VecDeque<Trace>,
    samples: usize,
    cap: usize,
    dropped: u64,
}

impl LiveQueue {
    /// An empty queue holding at most `cap` samples.
    pub fn new(cap: usize) -> Self {
        Self {
            traces: VecDeque::new(),
            samples: 0,
            cap: cap.max(1),
            dropped: 0,
        }
    }

    /// Queues a packet.
    pub fn push(&mut self, t: Trace) {
        if t.is_empty() {
            return;
        }
        self.samples += t.len();
        // Merge with the channel's newest queued packet when it continues it.
        if let Some(last) = self.traces.iter_mut().rev().find(|q| q.nslc == t.nslc)
            && last.is_followed_by(&t)
        {
            last.data.extend_from_slice(&t.data);
        } else {
            self.traces.push_back(t);
        }
        while self.samples > self.cap {
            let Some(old) = self.traces.pop_front() else {
                break;
            };
            self.samples -= old.len();
            self.dropped += 1;
        }
    }

    /// Takes everything queued.
    pub fn take(&mut self) -> Vec<Trace> {
        self.samples = 0;
        self.traces.drain(..).collect()
    }

    /// Samples queued.
    pub fn samples(&self) -> usize {
        self.samples
    }

    /// Whether nothing is queued.
    pub fn is_empty(&self) -> bool {
        self.traces.is_empty()
    }

    /// Packets (or merged runs) dropped so far.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }
}

/// Everything waiting for the UI.
#[derive(Debug)]
pub struct Outbox {
    messages: Vec<Message>,
    live: LiveQueue,
    filtered: Vec<(super::FilterSettings, LiveQueue)>,
}

impl Outbox {
    fn new(cap: usize) -> Self {
        Self {
            messages: Vec::new(),
            live: LiveQueue::new(cap),
            filtered: Vec::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.messages.is_empty() && self.live.is_empty() && self.filtered.is_empty()
    }

    fn take(&mut self) -> Vec<Message> {
        let mut out = std::mem::take(&mut self.messages);
        if !self.live.is_empty() {
            out.push(Message::Traces {
                id: None,
                live: true,
                traces: self.live.take(),
            });
        }
        for (filter, mut q) in self.filtered.drain(..) {
            out.push(Message::FilteredLive {
                filter,
                traces: q.take(),
            });
        }
        out
    }
}

struct Shared {
    out: Mutex<Outbox>,
    waker: Mutex<Option<Waker>>,
    dsp: Mutex<LiveDsp>,
    settings: RwLock<BackendSettings>,
    clock: Clock,
    cap: usize,
}

impl Shared {
    fn now(&self) -> Epoch {
        (self.clock)()
    }

    fn with_out(&self, f: impl FnOnce(&mut Outbox)) {
        let was_empty = {
            let mut o = self.out.lock();
            let was = o.is_empty();
            f(&mut o);
            was && !o.is_empty()
        };
        if was_empty {
            let w = self.waker.lock().clone();
            if let Some(w) = w {
                w();
            }
        }
    }

    fn push(&self, m: Message) {
        self.with_out(|o| o.messages.push(m));
    }

    fn push_all(&self, ms: impl IntoIterator<Item = Message>) {
        let ms: Vec<Message> = ms.into_iter().collect();
        if !ms.is_empty() {
            self.with_out(|o| o.messages.extend(ms));
        }
    }

    fn log(&self, level: LogLevel, text: impl Into<String>) {
        self.push(Message::Log {
            level,
            text: text.into(),
        });
    }

    fn done(&self, id: RequestId, mut ms: Vec<Message>) {
        ms.push(Message::Done { id });
        self.push_all(ms);
    }

    fn fail(&self, id: RequestId, text: impl Into<String>) {
        self.push_all([
            Message::Error {
                id: Some(id),
                text: text.into(),
            },
            Message::Done { id },
        ]);
    }

    fn progress(&self, id: RequestId, label: &str, fraction: Option<f32>) {
        self.push(Message::Progress {
            id,
            label: label.into(),
            fraction,
        });
    }

    fn push_live(&self, t: Trace, filtered: Option<(super::FilterSettings, Trace)>) {
        let cap = self.cap;
        self.with_out(|o| {
            o.live.push(t);
            if let Some((f, ft)) = filtered {
                match o.filtered.iter_mut().find(|(g, _)| *g == f) {
                    Some((_, q)) => q.push(ft),
                    None => {
                        let mut q = LiveQueue::new(cap);
                        q.push(ft);
                        o.filtered.push((f, q));
                    }
                }
            }
        });
    }

    fn push_filtered(&self, f: super::FilterSettings, traces: Vec<Trace>) {
        if !traces.is_empty() {
            self.push(Message::FilteredLive { filter: f, traces });
        }
    }

    fn dropped(&self) -> u64 {
        self.out.lock().live.dropped()
    }
}

// ---------------------------------------------------------------------------
// Worker pools
// ---------------------------------------------------------------------------

type Job = Box<dyn FnOnce() + Send>;

/// A fixed set of named worker threads running jobs in order of submission.
struct Pool {
    tx: Sender<Job>,
}

impl Pool {
    fn new(name: &str, threads: usize) -> Self {
        let (tx, rx) = unbounded::<Job>();
        for i in 0..threads.max(1) {
            let rx = rx.clone();
            let _ = std::thread::Builder::new()
                .name(format!("{name}-{i}"))
                .spawn(move || {
                    for job in rx.iter() {
                        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
                            log::error!("a backend job panicked");
                        }
                    }
                });
        }
        Self { tx }
    }

    fn run(&self, f: impl FnOnce() + Send + 'static) {
        let _ = self.tx.send(Box::new(f));
    }
}

// ---------------------------------------------------------------------------
// SeedLink sessions
// ---------------------------------------------------------------------------

/// Per-link statistics, updated by the forwarder.
#[derive(Debug, Default)]
struct LinkCounter {
    packets: u64,
    /// (arrival, latency) of recent packets.
    recent: VecDeque<(Epoch, f64)>,
    /// Newest sample end per station (for resuming).
    last_end: HashMap<StationId, Epoch>,
    connected: bool,
}

impl LinkCounter {
    fn record(&mut self, now: Epoch, t: &Trace) {
        self.packets += 1;
        let end = t.end_exclusive();
        self.recent.push_back((now, now - end));
        while self.recent.front().is_some_and(|(a, _)| *a < now - 10.0) {
            self.recent.pop_front();
        }
        let e = self.last_end.entry(t.nslc.station_id()).or_insert(end);
        *e = e.max(end);
    }

    fn stats(&self, now: Epoch, dropped: u64) -> LinkStats {
        let recent_pps = self.recent.iter().filter(|(a, _)| *a >= now - 5.0).count() as f64 / 5.0;
        let mut lat: Vec<f64> = self.recent.iter().map(|(_, l)| *l).collect();
        lat.sort_by(f64::total_cmp);
        LinkStats {
            packets: self.packets,
            packets_per_s: recent_pps,
            latency_median_s: lat.get(lat.len() / 2).copied().unwrap_or(f64::NAN),
            latency_max_s: lat.last().copied().unwrap_or(f64::NAN),
            dropped,
        }
    }
}

struct Session {
    server: SeedLinkServer,
    streams: Vec<Nslc>,
    handle: SeedLinkHandle,
    forwarder: Option<JoinHandle<()>>,
    link: Arc<Mutex<LinkCounter>>,
}

impl Session {
    /// Stops the client and its forwarder without blocking the caller.
    fn stop(mut self) {
        self.handle.stop();
        let fwd = self.forwarder.take();
        let handle = self.handle;
        let _ = std::thread::Builder::new()
            .name("qn-seedlink-reaper".into())
            .spawn(move || {
                handle.join();
                if let Some(f) = fwd {
                    let _ = f.join();
                }
            });
    }
}

/// `host:port` of a server.
pub fn server_address(s: &SeedLinkServer) -> String {
    format!("{}:{}", s.host.trim(), s.port)
}

/// SeedLink requests for stream selectors: grouped per station, `LLCCC` selectors
/// (`--` for an empty location, `*` → `??` / `???`). Selectors whose network or station
/// is a bare `*` are refused (that would ask a large server for everything).
pub fn stream_requests(streams: &[Nslc]) -> Result<Vec<StreamRequest>, String> {
    let mut out: Vec<StreamRequest> = Vec::new();
    for n in streams {
        if n.net.trim() == "*" || n.sta.trim() == "*" || n.net.is_empty() || n.sta.is_empty() {
            return Err(format!("{n}: give a network and station code"));
        }
        let loc = match n.loc.trim() {
            "" | "--" => "--".to_string(),
            "*" => "??".to_string(),
            l => l.to_string(),
        };
        let cha = match n.cha.trim() {
            "" | "*" => "???".to_string(),
            c => c.to_string(),
        };
        let sel = format!("{loc}{cha}");
        match out.iter_mut().find(|r| r.net == n.net && r.sta == n.sta) {
            Some(r) => {
                if !r.selectors.contains(&sel) {
                    r.selectors.push(sel)
                }
            }
            None => out.push(StreamRequest::new(&n.net, &n.sta, &[&sel])),
        }
    }
    Ok(out)
}

/// Where a restarted client resumes: the oldest "newest sample" over the stations it
/// streamed (re-sent samples are dropped by the UI's buffers), at most `max_back` s ago;
/// `None` when nothing was received.
pub fn resume_time(
    last_end: &HashMap<StationId, Epoch>,
    now: Epoch,
    max_back: f64,
) -> Option<Epoch> {
    last_end
        .values()
        .copied()
        .filter(|t| t.is_finite())
        .reduce(f64::min)
        .map(|t| (t - 1.0).clamp(now - max_back, now))
}

/// The share of requested 3-D tables that are settled (ready or failed), 0–1.
pub fn table_fraction(t: &TableStatus) -> f32 {
    if t.requested == 0 {
        1.0
    } else {
        ((t.ready + t.failed) as f32 / t.requested as f32).clamp(0.0, 1.0)
    }
}

/// The sequence numbers a restarted client resumes from: the old client's, for the
/// stations still subscribed.
pub fn resume_sequences(old: HashMap<StationId, u32>, streams: &[Nslc]) -> HashMap<StationId, u32> {
    old.into_iter()
        .filter(|(id, _)| streams.iter().any(|n| n.station_id() == *id))
        .collect()
}

/// Stations from `INFO STREAMS` (data streams only), filtered by the query's codes.
/// Coordinates are unknown (`NaN`) — an FDSN station query provides them.
pub fn stations_from_streams(streams: &[StreamInfo], q: &StationQuery) -> Vec<Station> {
    let mut by: std::collections::BTreeMap<StationId, Station> = Default::default();
    for s in streams.iter().filter(|s| s.kind == 'D' || s.kind == '\0') {
        if !(wildcard_match(&q.network, &s.net)
            && wildcard_match(&q.station, &s.sta)
            && wildcard_match(&q.location, &s.loc)
            && wildcard_match(&q.channel, &s.cha))
        {
            continue;
        }
        let id = StationId::new(&s.net, &s.sta);
        let st = by
            .entry(id.clone())
            .or_insert_with(|| Station::new(&s.net, &s.sta, f64::NAN, f64::NAN, 0.0));
        if !st.channels.iter().any(|c| c.loc == s.loc && c.cha == s.cha) {
            st.channels.push(qn_core::ChannelInfo {
                loc: s.loc.clone(),
                cha: s.cha.clone(),
                start: s.begin,
                end: s.end,
                ..Default::default()
            });
        }
    }
    by.into_values().collect()
}

/// The FDSN station query for the app's.
pub fn fdsn_station_query(q: &StationQuery) -> qn_net::StationQuery {
    let opt = |s: &str| (!s.trim().is_empty()).then(|| s.trim().to_string());
    qn_net::StationQuery {
        network: opt(&q.network),
        station: opt(&q.station),
        location: opt(&q.location),
        channel: opt(&q.channel),
        start: q.window.map(|w| w.start),
        end: q.window.map(|w| w.end),
        area: q.region.map(area),
        include_restricted: None,
    }
}

fn area(r: GeoRegion) -> Area {
    match r {
        GeoRegion::Box {
            min_lat,
            max_lat,
            min_lon,
            max_lon,
        } => Area::Rect {
            min_lat,
            max_lat,
            min_lon,
            max_lon,
        },
        GeoRegion::Circle {
            lat,
            lon,
            max_radius_deg,
        } => Area::Circle {
            lat,
            lon,
            min_radius: 0.0,
            max_radius: max_radius_deg,
        },
    }
}

/// The FDSN event query for the app's.
pub fn fdsn_event_query(q: &EventQuery) -> qn_net::EventQuery {
    qn_net::EventQuery {
        start: Some(q.window.start),
        end: Some(q.window.end),
        area: q.region.map(area),
        min_depth: q.min_depth_km,
        max_depth: q.max_depth_km,
        min_magnitude: q.min_mag,
        max_magnitude: q.max_mag,
        limit: q.limit,
        order_by: Some(qn_net::OrderBy::Time),
        ..Default::default()
    }
}

/// A catalogue entry for an FDSN event.
pub fn catalog_entry(e: qn_net::EventSummary, provider: &str) -> CatalogEntry {
    CatalogEntry {
        id: e.id,
        time: e.time,
        lat: e.lat,
        lon: e.lon,
        depth_km: if e.depth_km.is_finite() {
            e.depth_km
        } else {
            0.0
        },
        magnitude: e.magnitude,
        mag_type: (!e.mag_type.is_empty()).then_some(e.mag_type),
        region: e.location_name,
        provider: provider.to_string(),
    }
}

// ---------------------------------------------------------------------------
// The backend
// ---------------------------------------------------------------------------

/// SeedLink + FDSN + pipeline backend. Dropping it stops every thread it started.
pub struct RealBackend {
    tx: Sender<Command>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl RealBackend {
    /// Starts the coordinator with the wall clock.
    pub fn spawn(cfg: RealConfig) -> Self {
        let clock = qn_net::NetClock::system();
        Self::spawn_with_clock(cfg, Arc::new(move || clock.now()))
    }

    /// Starts the coordinator with an injected clock (tests).
    pub fn spawn_with_clock(cfg: RealConfig, clock: Clock) -> Self {
        let shared = Arc::new(Shared {
            out: Mutex::new(Outbox::new(cfg.live_cap_samples)),
            waker: Mutex::new(None),
            dsp: Mutex::new(LiveDsp::default()),
            settings: RwLock::new(cfg.settings.clone()),
            clock,
            cap: cfg.live_cap_samples,
        });
        let (tx, rx) = unbounded();
        let sh = shared.clone();
        let thread = std::thread::Builder::new()
            .name("qn-real-backend".into())
            .spawn(move || Coordinator::new(cfg, sh).run(rx))
            .map_err(|e| log::error!("cannot start the real backend: {e}"))
            .ok();
        Self { tx, shared, thread }
    }
}

impl Backend for RealBackend {
    fn send(&self, cmd: Command) {
        if self.tx.send(cmd).is_err() {
            self.shared.push(Message::Error {
                id: None,
                text: "the real backend is not running".into(),
            });
        }
    }

    fn poll(&self) -> Vec<Message> {
        self.shared.out.lock().take()
    }

    fn set_waker(&self, waker: Waker) {
        *self.shared.waker.lock() = Some(waker);
    }

    fn live_filtering(&self) -> bool {
        true
    }
}

impl Drop for RealBackend {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Coordinator {
    cfg: RealConfig,
    shared: Arc<Shared>,
    sessions: HashMap<String, Session>,
    net: Pool,
    dsp: Pool,
    pipe: Pool,
    pipeline: Arc<Pipeline>,
    tables: TableStatus,
    /// `BuildTables` requests waiting for the builds to finish.
    table_jobs: Vec<RequestId>,
}

impl Coordinator {
    fn new(cfg: RealConfig, shared: Arc<Shared>) -> Self {
        let assets = cfg.assets.clone().unwrap_or_else(super::assets::assets_dir);
        let pipeline = Arc::new(Pipeline::with_params(
            &assets,
            cfg.table_cache.as_deref(),
            cfg.table_params,
        ));
        let resp = shared.settings.read().resp_dir.clone();
        if let Some(d) = resp
            && let Err(e) = pipeline.set_resp_dir(Some(&d))
        {
            shared.log(
                LogLevel::Warn,
                format!("RESP directory {}: {e}", d.display()),
            );
        }
        Self {
            net: Pool::new("qn-net", cfg.net_threads),
            dsp: Pool::new("qn-dsp", 2),
            pipe: Pool::new("qn-pipeline", 2),
            cfg,
            shared,
            sessions: HashMap::new(),
            pipeline,
            tables: TableStatus::default(),
            table_jobs: Vec::new(),
        }
    }

    fn run(mut self, rx: Receiver<Command>) {
        let ticker = tick(self.cfg.stats_interval);
        loop {
            select! {
                recv(rx) -> cmd => match cmd {
                    Ok(Command::Shutdown) | Err(_) => break,
                    Ok(cmd) => self.handle(cmd),
                },
                recv(ticker) -> _ => self.periodic(),
            }
        }
        for (_, s) in self.sessions.drain() {
            s.stop();
        }
        self.pipeline.registry().shutdown();
    }

    fn periodic(&mut self) {
        let now = self.shared.now();
        let dropped = self.shared.dropped();
        let stats: Vec<Message> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.link.lock().connected)
            .map(|(name, s)| Message::StreamStats {
                source_name: name.clone(),
                stats: s.link.lock().stats(now, dropped),
            })
            .collect();
        self.shared.push_all(stats);
        self.report_tables(false);
    }

    /// Reports table-build progress (when it changed, or `force`d), with a fraction on each
    /// waiting `BuildTables` request; requests finish once nothing is building or queued.
    fn report_tables(&mut self, force: bool) {
        let t = self.pipeline.table_status();
        if t == self.tables && !force {
            return;
        }
        self.tables = t;
        let mut ms = vec![Message::TableProgress(t)];
        for &id in &self.table_jobs {
            if t.busy() {
                ms.push(Message::Progress {
                    id,
                    label: "cmd.build_tables".into(),
                    fraction: Some(table_fraction(&t)),
                });
            } else {
                ms.push(Message::Done { id });
            }
        }
        if !t.busy() {
            self.table_jobs.clear();
        }
        self.shared.push_all(ms);
    }

    fn rewind(&self) -> f64 {
        self.shared.settings.read().seedlink_rewind_s.max(0.0)
    }

    fn start_session(
        &mut self,
        server: SeedLinkServer,
        streams: Vec<Nslc>,
        start_time: Option<Epoch>,
        resume: HashMap<StationId, u32>,
        link: Arc<Mutex<LinkCounter>>,
    ) {
        let name = server.name.clone();
        let reqs = match stream_requests(&streams) {
            Ok(r) if !r.is_empty() => r,
            Ok(_) => {
                self.shared.push(Message::Connection {
                    source_name: name,
                    status: ConnectionStatus::Error("nothing to stream".into()),
                });
                return;
            }
            Err(e) => {
                self.shared.push(Message::Connection {
                    source_name: name,
                    status: ConnectionStatus::Error(e),
                });
                return;
            }
        };
        let mut cfg = SeedLinkConfig::new(&server_address(&server), reqs);
        cfg.start_time = start_time;
        cfg.resume = resume;
        let handle = qn_net::seedlink::spawn(cfg);
        link.lock().connected = false;
        let rx = handle.events.clone();
        let (sh, ln, nm) = (self.shared.clone(), link.clone(), name.clone());
        let forwarder = std::thread::Builder::new()
            .name(format!("qn-seedlink-{name}"))
            .spawn(move || forward(rx, nm, sh, ln))
            .ok();
        self.sessions.insert(
            name,
            Session {
                server,
                streams,
                handle,
                forwarder,
                link,
            },
        );
    }

    /// Restarts a session with new streams, resuming where its data stopped: by sequence
    /// number for the stations the old client streamed, by time for new ones.
    fn restart(&mut self, name: &str, streams: Vec<Nslc>) {
        let Some(old) = self.sessions.remove(name) else {
            return;
        };
        let now = self.shared.now();
        let start = resume_time(&old.link.lock().last_end, now, 600.0)
            .or_else(|| (self.rewind() > 0.0).then(|| now - self.rewind()));
        let resume = resume_sequences(old.handle.sequences(), &streams);
        let (server, link) = (old.server.clone(), old.link.clone());
        old.stop();
        self.start_session(server, streams, start, resume, link);
    }

    fn handle(&mut self, cmd: Command) {
        match cmd {
            Command::Connect { source, streams } => match source {
                DataSource::SeedLink(server) => {
                    let name = server.name.clone();
                    if let Some(s) = self.sessions.get(&name) {
                        let mut all = s.streams.clone();
                        for n in streams {
                            if !all.contains(&n) {
                                all.push(n);
                            }
                        }
                        if all != s.streams || s.server != server {
                            self.restart(&name, all);
                        }
                        return;
                    }
                    self.shared.push(Message::Connection {
                        source_name: name,
                        status: ConnectionStatus::Connecting,
                    });
                    let now = self.shared.now();
                    let rewind = self.rewind();
                    let start = (rewind > 0.0).then_some(now - rewind);
                    self.start_session(server, streams, start, HashMap::new(), Arc::default());
                }
                other => self.shared.push(Message::Connection {
                    source_name: other.name().to_string(),
                    status: ConnectionStatus::Error(
                        "this source cannot stream in real time".into(),
                    ),
                }),
            },
            Command::Disconnect { source_name } => {
                if let Some(s) = self.sessions.remove(&source_name) {
                    s.stop();
                }
                self.shared.push(Message::Connection {
                    source_name,
                    status: ConnectionStatus::Disconnected,
                });
            }
            Command::Subscribe {
                source_name,
                streams,
            } => {
                let Some(s) = self.sessions.get(&source_name) else {
                    self.shared.log(
                        LogLevel::Warn,
                        format!("{source_name}: not connected; connect first"),
                    );
                    return;
                };
                let mut all = s.streams.clone();
                for n in streams {
                    if !all.contains(&n) {
                        all.push(n);
                    }
                }
                if all != s.streams {
                    self.restart(&source_name, all);
                }
            }
            Command::FetchStations { id, source, query } => self.fetch_stations(id, source, query),
            Command::FetchWaveforms {
                id,
                source,
                nslcs,
                window,
            } => {
                let DataSource::Fdsn(p) = source else {
                    return self.shared.fail(
                        id,
                        format!("{} serves no archived waveforms", source.name()),
                    );
                };
                let (sh, chunk, timeout) = (
                    self.shared.clone(),
                    self.cfg.dataselect_chunk,
                    self.cfg.fdsn_timeout,
                );
                self.net.run(move || {
                    let client = FdsnClient::new(&p.base_url).with_timeout(timeout);
                    let chunks: Vec<&[Nslc]> = nslcs.chunks(chunk.max(1)).collect();
                    let n = chunks.len();
                    let mut got = 0usize;
                    for (i, c) in chunks.into_iter().enumerate() {
                        if n > 1 {
                            sh.progress(id, "cmd.fetch_waveforms", Some(i as f32 / n as f32));
                        }
                        let reqs: Vec<DataRequest> = c
                            .iter()
                            .map(|n| DataRequest::from_nslc(n, window.start, window.end))
                            .collect();
                        match client.dataselect(&reqs) {
                            Ok(traces) => {
                                got += traces.len();
                                if !traces.is_empty() {
                                    sh.push(Message::Traces {
                                        id: Some(id),
                                        live: false,
                                        traces,
                                    });
                                }
                            }
                            Err(e) => return sh.fail(id, format!("{}: {e}", p.name)),
                        }
                    }
                    if got == 0 {
                        sh.log(
                            LogLevel::Info,
                            format!("{}: no waveforms for {} channels", p.name, nslcs.len()),
                        );
                    }
                    sh.done(id, Vec::new());
                });
            }
            Command::FetchCatalog { id, source, query } => {
                let DataSource::Fdsn(p) = source else {
                    return self
                        .shared
                        .fail(id, format!("{} serves no event catalogue", source.name()));
                };
                let (sh, timeout) = (self.shared.clone(), self.cfg.fdsn_timeout);
                self.net.run(move || {
                    let client = FdsnClient::new(&p.base_url).with_timeout(timeout);
                    match client.events(&fdsn_event_query(&query)) {
                        Ok(ev) => {
                            let entries =
                                ev.into_iter().map(|e| catalog_entry(e, &p.name)).collect();
                            sh.done(id, vec![Message::Catalog { id, entries }]);
                        }
                        Err(e) => sh.fail(id, format!("{}: {e}", p.name)),
                    }
                });
            }
            Command::SetDisplayFilter {
                id,
                nslcs,
                window,
                filter,
                live,
                traces,
            } => {
                let sh = self.shared.clone();
                self.dsp
                    .run(move || display_filter(&sh, id, nslcs, window, filter, live, traces));
            }
            Command::ComputeSpectrogram {
                id,
                nslc,
                window,
                params,
                traces,
            } => {
                let sh = self.shared.clone();
                self.dsp.run(
                    move || match spectrogram_grid(&nslc, &traces, &window, &params) {
                        Ok(grid) => sh.done(id, vec![Message::Spectrogram { id, grid }]),
                        Err(e) if super::dsp::spectrogram_awaits_data(&e) => {
                            sh.done(id, Vec::new())
                        }
                        Err(e) => sh.fail(id, format!("{nslc}: {e}")),
                    },
                );
            }
            Command::AutoPick {
                id,
                method,
                params,
                window,
                traces,
                stations,
                ..
            } => {
                let (sh, pl) = (self.shared.clone(), self.pipeline.clone());
                self.pipe.run(move || {
                    sh.progress(id, "cmd.autopick", None);
                    pl.add_stations(&stations);
                    // The cache keeps every pick for a later rescan. Association only
                    // decides which of them belong to one event.
                    match pl.auto_pick(method, &params, window, &traces) {
                        Ok(picks) => match pl.associate_best(&picks) {
                            Ok((picks, association)) => sh.done(
                                id,
                                vec![Message::Picks {
                                    id,
                                    picks,
                                    association: Some(association),
                                }],
                            ),
                            Err(e) => sh.fail(id, e),
                        },
                        Err(e) => sh.fail(id, e),
                    }
                });
            }
            Command::AutoLocate {
                id,
                method,
                params,
                options,
                window,
                traces,
            } => {
                let (sh, pl, net) = (
                    self.shared.clone(),
                    self.pipeline.clone(),
                    self.metadata_client(),
                );
                self.pipe.run(move || {
                    sh.progress(id, "cmd.auto_locate", None);
                    if let Some(client) = net {
                        let nslcs: Vec<Nslc> = traces.iter().map(|t| t.nslc.clone()).collect();
                        fetch_responses(&sh, &pl, &client, &nslcs);
                    }
                    match pl.auto_locate(method, &params, &options, window, &traces) {
                        Ok(events) => sh.done(id, vec![Message::AutoEvents { id, events }]),
                        Err(e) => sh.fail(id, e),
                    }
                });
            }
            Command::Locate {
                id,
                event,
                options,
                rescan,
                start,
            } => {
                let (sh, pl) = (self.shared.clone(), self.pipeline.clone());
                self.pipe.run(
                    move || match pl.locate(&event, &options, rescan.as_ref(), start) {
                        Ok(out) => {
                            let mut ms = Vec::new();
                            if let Some(picks) = out.picks {
                                let auto: Vec<_> = picks
                                    .into_iter()
                                    .filter(|p| p.source != qn_core::PickSource::Manual)
                                    .collect();
                                // A rescan replaces automatic picks. It is not a new
                                // association of the window.
                                ms.push(Message::Picks {
                                    id,
                                    picks: auto,
                                    association: None,
                                });
                            }
                            ms.push(Message::Origin {
                                id,
                                origin: out.origin,
                            });
                            sh.done(id, ms);
                        }
                        Err(e) => sh.fail(id, e),
                    },
                );
            }
            Command::ComputeMagnitudes {
                id,
                event,
                kinds,
                traces,
                model,
            } => {
                let (sh, pl, net) = (
                    self.shared.clone(),
                    self.pipeline.clone(),
                    self.metadata_client(),
                );
                self.pipe.run(move || {
                    sh.progress(id, "cmd.magnitudes", None);
                    // Responses are fetched lazily, for the channels being measured.
                    if let Some(client) = net {
                        let nslcs: Vec<Nslc> = traces.iter().map(|t| t.nslc.clone()).collect();
                        fetch_responses(&sh, &pl, &client, &nslcs);
                    }
                    // Measurement windows from the arrivals the event's own model predicts.
                    match pl.magnitudes(&event, &kinds, &traces, &model) {
                        Ok(magnitudes) => sh.done(id, vec![Message::Magnitudes { id, magnitudes }]),
                        Err(e) => sh.fail(id, e),
                    }
                });
            }
            Command::BuildTables { id, stations } => match self.pipeline.build_tables(&stations) {
                Ok(_) => {
                    self.table_jobs.push(id);
                    self.report_tables(true);
                }
                Err(e) => self.shared.fail(id, e),
            },
            Command::TheoreticalArrivals {
                id,
                origin,
                stations,
                model,
            } => {
                let (sh, pl) = (self.shared.clone(), self.pipeline.clone());
                self.pipe
                    .run(move || match pl.theoretical(&origin, &stations, &model) {
                        Ok(arrivals) => sh.done(
                            id,
                            vec![Message::TheoreticalArrivals {
                                id: Some(id),
                                arrivals,
                            }],
                        ),
                        Err(e) => sh.fail(id, e),
                    });
            }
            Command::SaveEvent { id, path, event } => {
                let sh = self.shared.clone();
                self.pipe
                    .run(move || match io::save_event_json(&path, &event) {
                        Ok(()) => sh.done(id, vec![Message::Saved { id, path }]),
                        Err(e) => sh.fail(id, format!("{e:#}")),
                    });
            }
            Command::LoadEvent { id, path } => {
                let sh = self.shared.clone();
                self.pipe.run(move || match io::load_event_json(&path) {
                    Ok(event) => sh.done(id, vec![Message::EventLoaded { id, path, event }]),
                    Err(e) => sh.fail(id, format!("{e:#}")),
                });
            }
            Command::Export {
                id,
                path,
                format,
                event,
                traces,
            } => {
                let sh = self.shared.clone();
                self.pipe.run(move || {
                    let r = export_bytes(format, &event, &traces)
                        .and_then(|b| io::write_atomic(&path, &b).map_err(|e| format!("{e:#}")));
                    match r {
                        Ok(()) => sh.done(id, vec![Message::Saved { id, path }]),
                        Err(e) => sh.fail(id, e),
                    }
                });
            }
            Command::Configure(s) => {
                let before = self.shared.settings.read().resp_dir.clone();
                if before != s.resp_dir
                    && let Err(e) = self.pipeline.set_resp_dir(s.resp_dir.as_deref())
                {
                    self.shared
                        .log(LogLevel::Warn, format!("RESP directory: {e}"));
                }
                *self.shared.settings.write() = s;
            }
            Command::SetActiveSource { .. } | Command::Shutdown => {}
        }
    }

    fn metadata_client(&self) -> Option<FdsnClient> {
        self.shared
            .settings
            .read()
            .metadata_provider
            .as_ref()
            .filter(|p| p.station)
            .map(|p| FdsnClient::new(&p.base_url).with_timeout(self.cfg.fdsn_timeout))
    }

    fn fetch_stations(&mut self, id: RequestId, source: DataSource, query: StationQuery) {
        let sh = self.shared.clone();
        match source {
            DataSource::SeedLink(server) => {
                let timeout = self.cfg.info_timeout;
                self.net.run(move || {
                    sh.progress(id, "sources.info_streams", None);
                    match qn_net::list_streams(&server_address(&server), timeout) {
                        Ok(streams) => {
                            let stations = stations_from_streams(&streams, &query);
                            sh.done(
                                id,
                                vec![Message::Stations {
                                    id: Some(id),
                                    source_name: server.name.clone(),
                                    stations,
                                }],
                            );
                        }
                        Err(e) => sh.fail(id, format!("{} INFO STREAMS: {e}", server.name)),
                    }
                });
            }
            DataSource::Fdsn(p) => {
                let (pl, timeout) = (self.pipeline.clone(), self.cfg.fdsn_timeout);
                self.net
                    .run(move || fdsn_stations(&sh, &pl, id, &p, &query, timeout));
            }
        }
    }
}

fn fdsn_stations(
    sh: &Shared,
    pl: &Pipeline,
    id: RequestId,
    p: &FdsnProvider,
    query: &StationQuery,
    timeout: Duration,
) {
    if !p.station {
        return sh.fail(id, format!("{} has no station service", p.name));
    }
    let client = FdsnClient::new(&p.base_url).with_timeout(timeout);
    match client.stations(&fdsn_station_query(query)) {
        Ok(stations) => {
            pl.add_stations(&stations);
            sh.done(
                id,
                vec![Message::Stations {
                    id: Some(id),
                    source_name: p.name.clone(),
                    stations,
                }],
            );
        }
        Err(e) => sh.fail(id, format!("{}: {e}", p.name)),
    }
}

/// Fetches StationXML responses for the channels whose station lacks them (grouped per
/// station), adds them to the pipeline's index and tells the UI.
fn fetch_responses(sh: &Shared, pl: &Pipeline, client: &FdsnClient, nslcs: &[Nslc]) {
    let missing = pl.missing_responses(nslcs);
    if missing.is_empty() {
        return;
    }
    let mut by: std::collections::BTreeMap<StationId, Vec<&Nslc>> = Default::default();
    for n in &missing {
        by.entry(n.station_id()).or_default().push(n);
    }
    let mut got = Vec::new();
    for (sid, chans) in by {
        let mut cha: Vec<String> = chans.iter().map(|n| n.cha.clone()).collect();
        cha.sort();
        cha.dedup();
        let q = qn_net::StationQuery {
            network: Some(sid.net.clone()),
            station: Some(sid.sta.clone()),
            channel: Some(cha.join(",")),
            ..Default::default()
        };
        match client.responses(&q) {
            Ok(st) => got.extend(st),
            Err(e) => sh.log(LogLevel::Warn, format!("responses for {sid}: {e}")),
        }
    }
    if !got.is_empty() {
        pl.add_stations(&got);
        sh.push(Message::Stations {
            id: None,
            source_name: client.base_url().to_string(),
            stations: got,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn display_filter(
    sh: &Shared,
    id: RequestId,
    nslcs: Vec<Nslc>,
    window: super::TimeWindow,
    filter: super::FilterSettings,
    live: bool,
    traces: Vec<Trace>,
) {
    let mut by: HashMap<Nslc, Vec<Trace>> = HashMap::new();
    for t in traces {
        by.entry(t.nslc.clone()).or_default().push(t);
    }
    let mut out = Vec::new();
    let mut starts = Vec::new();
    let mut errors = Vec::new();
    for n in &nslcs {
        let data = by.remove(n).unwrap_or_default();
        match filter_window(&data, &window, &filter, live) {
            Ok((segs, lf)) => {
                out.extend(segs);
                if let Some(lf) = lf {
                    starts.push((n.clone(), lf));
                }
            }
            Err(e) => errors.push(format!("{n}: {e}")),
        }
    }
    // The window first, then the live continuation (so it appends to the new data).
    sh.push(Message::FilteredTraces {
        id,
        filter,
        traces: out,
    });
    let mut dsp = sh.dsp.lock();
    for n in &nslcs {
        dsp.stop(n);
    }
    let mut replay = Vec::new();
    for (n, lf) in starts {
        replay.extend(dsp.start(&n, lf));
    }
    drop(dsp);
    sh.push_filtered(filter, replay);
    if errors.is_empty() {
        sh.done(id, Vec::new());
    } else {
        sh.fail(id, errors.join("; "));
    }
}

/// Turns a SeedLink client's events into messages until it stops.
fn forward(
    rx: Receiver<SeedLinkEvent>,
    name: String,
    sh: Arc<Shared>,
    link: Arc<Mutex<LinkCounter>>,
) {
    for ev in rx.iter() {
        match ev {
            SeedLinkEvent::Connected { server } => {
                link.lock().connected = true;
                sh.push_all([
                    Message::Connection {
                        source_name: name.clone(),
                        status: ConnectionStatus::Connected,
                    },
                    Message::Log {
                        level: LogLevel::Info,
                        text: format!("{name}: streaming from {server}"),
                    },
                ]);
            }
            SeedLinkEvent::Data(t) => {
                let now = sh.now();
                link.lock().record(now, &t);
                let filtered = sh.dsp.lock().on_packet(&t);
                sh.push_live(t, filtered);
            }
            SeedLinkEvent::Disconnected { reason } => {
                link.lock().connected = false;
                sh.push_all([
                    Message::Connection {
                        source_name: name.clone(),
                        status: ConnectionStatus::Connecting,
                    },
                    Message::Log {
                        level: LogLevel::Warn,
                        text: format!("{name}: connection lost ({reason}); reconnecting"),
                    },
                ]);
            }
            SeedLinkEvent::Error(e) => {
                let connected = link.lock().connected;
                let mut ms = vec![Message::Log {
                    level: LogLevel::Warn,
                    text: format!("{name}: {e}"),
                }];
                if !connected {
                    ms.push(Message::Connection {
                        source_name: name.clone(),
                        status: ConnectionStatus::Error(e),
                    });
                }
                sh.push_all(ms);
            }
            SeedLinkEvent::Stopped => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(sta: &str, start: f64, n: usize) -> Trace {
        Trace::new(Nslc::new("IU", sta, "00", "BHZ"), start, 20.0, vec![1.0; n])
    }

    #[test]
    fn live_queue_merges_and_caps() {
        let mut q = LiveQueue::new(100);
        q.push(tr("A", 0.0, 20));
        q.push(tr("B", 0.0, 20));
        q.push(tr("A", 1.0, 20)); // continues A
        assert_eq!(q.samples(), 60);
        let v = q.take();
        assert_eq!(v.len(), 2, "A merged");
        assert_eq!(v[0].len(), 40);
        assert!(q.is_empty() && q.samples() == 0);
        // A flood: only the newest ~cap samples survive.
        for i in 0..50 {
            q.push(tr(if i % 2 == 0 { "A" } else { "B" }, i as f64 * 10.0, 20));
        }
        assert!(q.samples() <= 100);
        assert!(q.dropped() >= 40);
        let v = q.take();
        assert!(v.iter().all(|t| t.start >= 400.0), "oldest dropped");
        q.push(Trace::new(Nslc::default(), 0.0, 1.0, vec![]));
        assert!(q.is_empty());
    }

    #[test]
    fn stream_requests_group_per_station() {
        let r = stream_requests(&[
            Nslc::new("IU", "ANMO", "00", "BHZ"),
            Nslc::new("IU", "ANMO", "10", "BHZ"),
            Nslc::new("IU", "ANMO", "00", "BHZ"),
            Nslc::new("TW", "TPUB", "", "BH?"),
            Nslc::new("TW", "NACB", "*", "*"),
        ])
        .unwrap();
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].selectors, vec!["00BHZ", "10BHZ"]);
        assert_eq!(r[1].selectors, vec!["--BH?"]);
        assert_eq!(r[2].selectors, vec!["?????"]);
        assert!(stream_requests(&[Nslc::new("*", "*", "", "*")]).is_err());
        assert!(stream_requests(&[]).unwrap().is_empty());
    }

    #[test]
    fn resume_sequences_keep_subscribed_stations() {
        let mut old = HashMap::new();
        old.insert(StationId::new("IU", "ANMO"), 41);
        old.insert(StationId::new("IU", "COLA"), 7);
        let r = resume_sequences(old, &[Nslc::new("IU", "ANMO", "00", "BHZ")]);
        assert_eq!(r.len(), 1);
        assert_eq!(r.get(&StationId::new("IU", "ANMO")), Some(&41));
    }

    #[test]
    fn resume_times() {
        let mut m = HashMap::new();
        assert_eq!(resume_time(&m, 1000.0, 600.0), None);
        m.insert(StationId::new("IU", "A"), 990.0);
        m.insert(StationId::new("IU", "B"), 980.0);
        assert_eq!(resume_time(&m, 1000.0, 600.0), Some(979.0));
        m.insert(StationId::new("IU", "C"), 10.0);
        assert_eq!(resume_time(&m, 1000.0, 600.0), Some(400.0), "bounded");
    }

    #[test]
    fn info_streams_become_stations() {
        let s = |net: &str, sta: &str, loc: &str, cha: &str, kind: char| StreamInfo {
            net: net.into(),
            sta: sta.into(),
            loc: loc.into(),
            cha: cha.into(),
            kind,
            begin: Some(1.0),
            end: Some(2.0),
        };
        let streams = vec![
            s("IU", "ANMO", "00", "BHZ", 'D'),
            s("IU", "ANMO", "00", "BHN", 'D'),
            s("IU", "ANMO", "00", "LOG", 'L'),
            s("TW", "TPUB", "", "BHZ", 'D'),
        ];
        let st = stations_from_streams(&streams, &StationQuery::default());
        assert_eq!(st.len(), 2);
        assert_eq!(st[0].channels.len(), 2);
        assert!(st[0].lat.is_nan());
        let q = StationQuery {
            network: "TW".into(),
            ..Default::default()
        };
        assert_eq!(stations_from_streams(&streams, &q).len(), 1);
        let q = StationQuery {
            channel: "BHN".into(),
            ..Default::default()
        };
        let st = stations_from_streams(&streams, &q);
        assert_eq!((st.len(), st[0].channels.len()), (1, 1));
    }

    #[test]
    fn query_mapping() {
        let q = StationQuery {
            network: "IU".into(),
            channel: " BH? ".into(),
            region: Some(GeoRegion::Circle {
                lat: 1.0,
                lon: 2.0,
                max_radius_deg: 3.0,
            }),
            ..Default::default()
        };
        let f = fdsn_station_query(&q);
        assert_eq!(f.network.as_deref(), Some("IU"));
        assert_eq!(f.channel.as_deref(), Some("BH?"));
        assert_eq!(f.station, None);
        assert!(matches!(f.area, Some(Area::Circle { max_radius, .. }) if max_radius == 3.0));
        let e = fdsn_event_query(&EventQuery {
            window: super::super::TimeWindow::new(0.0, 10.0),
            min_mag: Some(4.0),
            max_mag: None,
            min_depth_km: None,
            max_depth_km: Some(100.0),
            region: None,
            limit: Some(5),
        });
        assert_eq!(
            (e.start, e.end, e.min_magnitude, e.limit),
            (Some(0.0), Some(10.0), Some(4.0), Some(5))
        );
        let c = catalog_entry(
            qn_net::EventSummary {
                id: "us1".into(),
                depth_km: f64::NAN,
                mag_type: String::new(),
                ..Default::default()
            },
            "USGS",
        );
        assert_eq!(
            (c.depth_km, c.mag_type, c.provider.as_str()),
            (0.0, None, "USGS")
        );
    }

    #[test]
    fn link_statistics() {
        let mut l = LinkCounter::default();
        for i in 0..10 {
            l.record(100.0 + i as f64 * 0.5, &tr("A", 90.0 + i as f64 * 0.5, 10));
        }
        let s = l.stats(105.0, 3);
        assert_eq!(s.packets, 10);
        assert!((s.packets_per_s - 2.0).abs() < 1e-9);
        assert!((s.latency_median_s - 9.5).abs() < 1e-9);
        assert_eq!(s.dropped, 3);
        assert_eq!(l.last_end[&StationId::new("IU", "A")], 95.0);
    }
}
