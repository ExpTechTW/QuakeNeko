//! Thin Tauri shell. Commands forward to [`qn_engine`]; the frontend only displays.

use std::collections::{BTreeSet, HashMap};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use qn_core::{Nslc, Phase, Polarity};
use qn_engine::{
    DataSourceConfig, DisplayOptions, Engine, EngineClock, EngineCommand, EngineConfig,
    EngineEvent, EngineHandle, ExportFormat, HelicorderSpec, HistoryFallbackSource,
    HistoryFetchTarget, HistorySourceCatalog, HistorySourceQuery, LinkPhase, MonitorSettings,
    PickMethod, RowKind, RowSpec, SourceConfig, SourceProtocol, SourceTestResult, TimeWindow,
    ViewportSpec, decode_frame, list_history_stations as engine_list_history_stations,
    probe_history_region as engine_probe_history_region, taiwan_bhz, test_source_connection,
    validate_replay,
};
use qn_net::{DEFAULT_SYNC_INTERVAL, EXPTECH_NTP, FALLBACK_NTP, NetClock, NetClockHandle};
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};

mod audio;
mod awake;
#[cfg(feature = "bridge")]
mod bridge;
mod gpu;
mod logging;
mod nap;
mod updater;
mod version;
mod window;
mod window_state;

/// Smoke mode gives the page this long to draw a frame.
const SMOKE_TIMEOUT: Duration = Duration::from_secs(30);

/// The checked-in version-1 frame. Smoke mode sends these bytes and nothing synthetic.
const SMOKE_FRAME: &[u8] =
    include_bytes!("../../../../crates/qn-engine/tests/fixtures/frame_v1.bin");

/// Set once smoke mode has printed a result, so the timeout cannot exit over it.
static SMOKE_DONE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Normal,
    Smoke,
    Realcheck(u64),
    /// Save fixture frames that are not already on disk, then exit.
    Record,
    /// Run the 2026-11-08 event through the real shell, then exit.
    Eventcheck,
    /// Unified manual analysis window (historical FDSN queries + local file imports,
    /// independent of the live automatic-monitoring stream).
    Manual,
}

struct Shell {
    engine: EngineHandle,
    clock: Mutex<Option<NetClockHandle>>,
    frames: Mutex<HashMap<String, Channel<InvokeResponseBody>>>,
    notices: Mutex<HashMap<String, Channel<Value>>>,
    /// Frames and notices for one bridge client. `None` in the windowed app.
    output: Mutex<Option<OutputSink>>,
    last_frame: Mutex<Vec<u8>>,
    last_heli_frames: Mutex<HashMap<String, Vec<u8>>>,
    frames_by_id: Mutex<HashMap<String, Vec<u8>>>,
    last_notice: Mutex<Option<Value>>,
    /// Latest `type: event` notice. Other notices overwrite [`Self::last_notice`].
    event_notice: Mutex<Option<Value>>,
    /// Latest station list. Auto-pick fails while this is still empty.
    stations_notice: Mutex<Option<Value>>,
    /// Latest problem notice, including a failed station-metadata fetch.
    problem_notice: Mutex<Option<Value>>,
    /// Latest status notice. Stats replace [`Self::last_notice`].
    #[cfg_attr(not(feature = "bridge"), allow(dead_code))]
    status_notice: Mutex<Option<Value>>,
    /// Latest per-source status list across all configured sources.
    sources_notice: Mutex<Option<Value>>,
    /// Latest catalogue. The first one usually arrives before the page subscribes.
    catalog_notice: Mutex<Option<Value>>,
    /// Latest event-folder listing, sent once at startup and after each save.
    saved_notice: Mutex<Option<Value>>,
    /// Latest auto monitor state. The first one is sent before the page subscribes.
    monitor_notice: Mutex<Option<Value>>,
    /// Latest automatic event list, sent at startup and on every change.
    auto_events_notice: Mutex<Option<Value>>,
    monitor_picks_notice: Mutex<Option<Value>>,
    monitor_circles_notice: Mutex<Option<Value>>,
    mseed_notice: Mutex<Option<Value>>,
    history_notice: Mutex<Option<Value>>,
    qc_notice: Mutex<Option<Value>>,
    received: AtomicU64,
    drawn: AtomicU64,
    forwarder: Mutex<Option<JoinHandle<()>>>,
    events_dir: Option<PathBuf>,
    mode: Mode,
    stop: Arc<AtomicBool>,
}

/// How long shutdown may take before the process ends anyway.
const EXIT_GRACE: Duration = Duration::from_millis(1500);
/// The exit code the watchdog uses.
static EXIT_CODE: AtomicI32 = AtomicI32::new(0);

/// One frame or notice for a bridge client.
#[cfg_attr(not(feature = "bridge"), allow(dead_code))]
#[derive(Debug)]
pub(crate) enum OutputItem {
    Frame(Vec<u8>),
    Notice(Value),
}

/// Extra destination beside the two Tauri channels. Absent in the windowed app.
#[cfg_attr(not(feature = "bridge"), allow(dead_code))]
#[derive(Clone)]
pub(crate) struct OutputSink {
    tx: mpsc::Sender<OutputItem>,
}

#[cfg_attr(not(feature = "bridge"), allow(dead_code))]
impl OutputSink {
    pub(crate) fn new(tx: mpsc::Sender<OutputItem>) -> Self {
        Self { tx }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn mode_from_env() -> Mode {
    let smoke = std::env::var("QN_SMOKE").ok();
    let record = std::env::var("QN_RECORD").ok();
    let eventcheck = std::env::var("QN_EVENTCHECK").ok();
    let realcheck = std::env::var("QN_REALCHECK").ok();
    mode_from_values(
        smoke.as_deref(),
        record.as_deref(),
        eventcheck.as_deref(),
        realcheck.as_deref(),
    )
}

/// `QN_SMOKE`, `QN_RECORD` and `QN_EVENTCHECK` are on when the value is `1`.
/// `QN_REALCHECK` is a positive number of seconds. The first match wins.
fn mode_from_values(
    smoke: Option<&str>,
    record: Option<&str>,
    eventcheck: Option<&str>,
    realcheck: Option<&str>,
) -> Mode {
    if smoke == Some("1") {
        return Mode::Smoke;
    }
    if record == Some("1") {
        return Mode::Record;
    }
    if eventcheck == Some("1") {
        return Mode::Eventcheck;
    }
    if let Some(raw) = realcheck
        && let Ok(seconds) = raw.parse::<u64>()
        && seconds > 0
    {
        return Mode::Realcheck(seconds);
    }
    Mode::Normal
}

fn smoke_ok(version: &str) -> bool {
    let mut out = io::stdout().lock();
    writeln!(out, "smoke-test ok: {version}").is_ok() && out.flush().is_ok()
}

fn smoke_timeout() {
    let mut err = io::stderr().lock();
    if writeln!(err, "smoke-test timed out after 30s").is_ok() {
        let _flushed = err.flush();
    }
}

fn phase_name(phase: LinkPhase) -> &'static str {
    match phase {
        LinkPhase::Connecting => "connecting",
        LinkPhase::Connected => "connected",
        LinkPhase::Reconnecting => "reconnecting",
        LinkPhase::Error => "error",
        LinkPhase::Disconnected => "disconnected",
    }
}

fn ntp_json(shell: &Shell) -> Value {
    let guard = lock(&shell.clock);
    match guard.as_ref() {
        Some(handle) => {
            let status = handle.clock.status();
            json!({
                "synced": status.synced,
                "offset_s": status.offset_s,
                "server": status.server,
            })
        }
        None => json!({
            "synced": false,
            "offset_s": 0.0,
            "server": "",
        }),
    }
}

fn notice_json(shell: &Shell, event: &EngineEvent) -> Option<Value> {
    match event {
        EngineEvent::Frame(_) => None,
        EngineEvent::Status {
            source,
            phase,
            detail,
        } => Some(json!({
            "type": "status",
            "source": source,
            "phase": phase_name(*phase),
            "detail": detail,
        })),
        EngineEvent::SourcesStatus(sources) => Some(json!({
            "type": "sources",
            "sources": sources,
        })),
        EngineEvent::StationsUpdated { stations } => Some(json!({
            "type": "stations",
            "stations": stations,
        })),
        EngineEvent::DataChanged { nslcs, version } => Some(json!({
            "type": "data_changed",
            "nslcs": nslcs,
            "version": version,
        })),
        EngineEvent::CoverageChanged => Some(json!({ "type": "coverage_changed" })),
        EngineEvent::EventChanged(view) => Some(json!({
            "type": "event",
            "event": view,
        })),
        EngineEvent::Catalog(view) => Some(json!({
            "type": "catalog",
            "catalog": view,
        })),
        EngineEvent::SavedEvents(view) => Some(json!({
            "type": "saved_events",
            "dir": view.dir,
            "items": view.items,
        })),
        EngineEvent::Stats(stats) => Some(json!({
            "type": "stats",
            "packets_per_s": stats.packets_per_s,
            "median_latency_s": stats.median_latency_s,
            "now": stats.now,
            "ntp": ntp_json(shell),
            "latency": stats.latency.iter().map(|item| json!({
                "nslc": &item.nslc,
                "latency_s": item.latency_s,
            })).collect::<Vec<_>>(),
        })),
        EngineEvent::Problem { message } => {
            log::warn!(target: "qn_engine::problem", "{message}");
            Some(json!({
                "type": "problem",
                "message": message,
            }))
        }
        EngineEvent::Monitor(view) => Some(json!({
            "type": "monitor",
            "monitor": view,
        })),
        EngineEvent::AutoEvents(items) => Some(json!({
            "type": "auto_events",
            "items": items,
        })),
        EngineEvent::MonitorAlert(item) => Some(json!({
            "type": "monitor_alert",
            "event": item,
        })),
        EngineEvent::MonitorScan(scan) => Some(json!({
            "type": "monitor_scan",
            "scan": scan,
        })),
        EngineEvent::MonitorPicks(picks) => Some(json!({
            "type": "monitor_picks",
            "picks": picks,
        })),
        EngineEvent::MonitorCircles(circles) => Some(json!({
            "type": "monitor_circles",
            "circles": circles,
        })),
        EngineEvent::MseedLoaded(mseed) => Some(json!({
            "type": "mseed_loaded",
            "mseed": mseed,
        })),
        EngineEvent::HistoryState(history) => Some(json!({
            "type": "history",
            "history": history,
        })),
        EngineEvent::StationQc { stations, channels } => Some(json!({
            "type": "station_qc",
            "issues": stations,
            "channels": channels,
        })),
    }
}

/// The engine's own viewport for fetching the event's scope. Nothing draws it,
/// so its frames stay out of the page and of the frame counts.
const ANALYZE_VIEWPORT: &str = qn_engine::SCOPE_VIEWPORT;
const HELICORDER_VIEWPORT: &str = "helicorder";

fn is_helicorder_window(label: &str) -> bool {
    label == HELICORDER_VIEWPORT || label.starts_with("helicorder-")
}

fn publish_frame(shell: &Shell, bytes: Vec<u8>, count: bool) {
    let viewport = qn_engine::frame_viewport_id(&bytes);
    let is_heli = viewport.as_deref().is_some_and(is_helicorder_window);
    if count {
        if let Some(vp) = viewport.as_deref() {
            let internal = vp == ANALYZE_VIEWPORT;
            if shell.mode != Mode::Normal || cfg!(test) {
                lock(&shell.frames_by_id).insert(vp.to_string(), bytes.clone());
            }
            if internal {
                return;
            }
        }
        if is_heli {
            if let Some(vp) = viewport.as_deref() {
                lock(&shell.last_heli_frames).insert(vp.to_string(), bytes.clone());
            }
        } else {
            *lock(&shell.last_frame) = bytes.clone();
        }
        shell.received.fetch_add(1, Ordering::Relaxed);
    }
    let targets: Vec<(String, Channel<InvokeResponseBody>)> = lock(&shell.frames)
        .iter()
        .filter(|(label, _)| {
            if is_heli {
                viewport.as_deref() == Some(label.as_str())
            } else {
                !is_helicorder_window(label)
            }
        })
        .map(|(label, ch)| (label.clone(), ch.clone()))
        .collect();
    let output = lock(&shell.output).clone();
    // Move the bytes when only one destination is set, so the windowed app
    // does not copy a frame it is about to hand to the webview.
    if targets.len() == 1 && output.is_none() {
        let (label, channel) = &targets[0];
        if channel.send(InvokeResponseBody::Raw(bytes)).is_err() {
            lock(&shell.frames).remove(label);
        }
        return;
    }
    let mut dead = Vec::new();
    for (label, channel) in targets {
        if channel
            .send(InvokeResponseBody::Raw(bytes.clone()))
            .is_err()
        {
            dead.push(label);
        }
    }
    if !dead.is_empty() {
        let mut map = lock(&shell.frames);
        for label in dead {
            map.remove(&label);
        }
    }
    if let Some(output) = output {
        let _sent = output.tx.send(OutputItem::Frame(bytes));
    }
}

fn publish_notice(shell: &Shell, notice: Value) {
    match notice.get("type").and_then(Value::as_str) {
        Some("event") => *lock(&shell.event_notice) = Some(notice.clone()),
        Some("stations") => *lock(&shell.stations_notice) = Some(notice.clone()),
        Some("problem") => *lock(&shell.problem_notice) = Some(notice.clone()),
        Some("status") => *lock(&shell.status_notice) = Some(notice.clone()),
        Some("sources") => *lock(&shell.sources_notice) = Some(notice.clone()),
        Some("catalog") => *lock(&shell.catalog_notice) = Some(notice.clone()),
        Some("saved_events") => *lock(&shell.saved_notice) = Some(notice.clone()),
        Some("monitor") => *lock(&shell.monitor_notice) = Some(notice.clone()),
        Some("auto_events") => *lock(&shell.auto_events_notice) = Some(notice.clone()),
        Some("monitor_picks") => *lock(&shell.monitor_picks_notice) = Some(notice.clone()),
        Some("monitor_circles") => *lock(&shell.monitor_circles_notice) = Some(notice.clone()),
        Some("mseed_loaded") => *lock(&shell.mseed_notice) = Some(notice.clone()),
        Some("history") => *lock(&shell.history_notice) = Some(notice.clone()),
        Some("station_qc") => *lock(&shell.qc_notice) = Some(notice.clone()),
        _ => {}
    }
    // An alert is said once: a page that subscribes later must not raise it again.
    if notice.get("type").and_then(Value::as_str) != Some("monitor_alert") {
        *lock(&shell.last_notice) = Some(notice.clone());
    }
    let targets: Vec<(String, Channel<Value>)> = lock(&shell.notices)
        .iter()
        .map(|(label, ch)| (label.clone(), ch.clone()))
        .collect();
    let output = lock(&shell.output).clone();
    if targets.len() == 1 && output.is_none() {
        let (label, channel) = &targets[0];
        if channel.send(notice).is_err() {
            lock(&shell.notices).remove(label);
        }
        return;
    }
    let mut dead = Vec::new();
    for (label, channel) in targets {
        if channel.send(notice.clone()).is_err() {
            dead.push(label);
        }
    }
    if !dead.is_empty() {
        let mut map = lock(&shell.notices);
        for label in dead {
            map.remove(&label);
        }
    }
    if let Some(output) = output {
        let _sent = output.tx.send(OutputItem::Notice(notice));
    }
}

fn coverage_seconds(spans: &[qn_engine::SpanMeta], state: &str) -> f64 {
    spans
        .iter()
        .filter(|span| span.state == state)
        .map(|span| span.t1 - span.t0)
        .sum()
}

fn print_realcheck(shell: &Shell) -> i32 {
    let received = shell.received.load(Ordering::Relaxed);
    let drawn = shell.drawn.load(Ordering::Relaxed);
    let bytes = lock(&shell.last_frame).clone();
    let mut out = io::stdout().lock();
    if writeln!(out, "realcheck: frames received {received} drawn {drawn}").is_err() {
        return 1;
    }
    if bytes.is_empty() {
        let _ = writeln!(out, "rows 0");
        let _ = out.flush();
        return 1;
    }
    let Ok((meta, _)) = decode_frame(&bytes) else {
        let _ = writeln!(out, "rows 0");
        let _ = out.flush();
        return 1;
    };
    if writeln!(out, "rows {}", meta.rows.len()).is_err() {
        return 1;
    }
    let mut held_rows = 0usize;
    for row in &meta.rows {
        let held = coverage_seconds(&row.coverage, "held");
        let empty = coverage_seconds(&row.coverage, "empty");
        let failed = coverage_seconds(&row.coverage, "failed");
        let awaiting = coverage_seconds(&row.coverage, "awaiting");
        if held > 0.0 {
            held_rows += 1;
        }
        if writeln!(
            out,
            "{} held={held:.1} empty={empty:.1} failed={failed:.1} awaiting={awaiting:.1}",
            row.label
        )
        .is_err()
        {
            return 1;
        }
    }
    let _ = out.flush();
    if held_rows >= 5 { 0 } else { 1 }
}

impl Shell {
    fn start(
        mode: Mode,
        data_dir: Option<PathBuf>,
        events_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        let (clock_handle, clock) = match mode {
            Mode::Smoke | Mode::Manual => {
                let clock: Arc<dyn EngineClock> = NetClock::system();
                (None, clock)
            }
            Mode::Normal | Mode::Realcheck(_) | Mode::Record | Mode::Eventcheck => {
                let ntp = bridge_override("QN_NTP_SERVER");
                let handle = NetClock::spawn_with_fallbacks(
                    ntp.as_deref().unwrap_or(EXPTECH_NTP),
                    [FALLBACK_NTP.to_string()],
                    DEFAULT_SYNC_INTERVAL,
                );
                let clock: Arc<dyn EngineClock> = handle.clock.clone();
                (Some(handle), clock)
            }
        };
        let mut config = EngineConfig {
            data_dir,
            events_dir: events_dir.clone(),
            offline: mode == Mode::Manual,
            auto_build_tables3d: !matches!(mode, Mode::Smoke | Mode::Record | Mode::Eventcheck),
            ..EngineConfig::default()
        };
        if matches!(mode, Mode::Smoke | Mode::Record | Mode::Eventcheck) {
            // Smoke stays offline. Record and eventcheck read waveforms from
            // EarthScope and do not call the USGS catalogue. Manual keeps USGS catalogue enabled.
            config.catalog_url = Some("http://127.0.0.1:1".into());
        }
        if let Some(url) = bridge_override("QN_CATALOG_URL") {
            config.catalog_url = Some(url);
        }
        let engine = Engine::spawn(config, clock);
        // Headless CLI modes have no frontend to supply saved source configs,
        // so connect the default Taiwan feed immediately. In `Mode::Normal`
        // (desktop UI), the frontend calls `connect_sources` once on mount
        // with the user's persisted sources, avoiding a duplicate SeedLink
        // connection / `INFO STREAMS` round-trip at startup.
        if matches!(mode, Mode::Realcheck(_) | Mode::Record | Mode::Eventcheck) {
            engine
                .send(EngineCommand::Connect(SourceConfig::taiwan()))
                .map_err(|err| err.to_string())?;
        }
        let shell = Self {
            engine,
            clock: Mutex::new(clock_handle),
            frames: Mutex::new(HashMap::new()),
            notices: Mutex::new(HashMap::new()),
            output: Mutex::new(None),
            last_frame: Mutex::new(Vec::new()),
            last_heli_frames: Mutex::new(HashMap::new()),
            frames_by_id: Mutex::new(HashMap::new()),
            last_notice: Mutex::new(None),
            event_notice: Mutex::new(None),
            stations_notice: Mutex::new(None),
            problem_notice: Mutex::new(None),
            status_notice: Mutex::new(None),
            sources_notice: Mutex::new(None),
            catalog_notice: Mutex::new(None),
            saved_notice: Mutex::new(None),
            monitor_notice: Mutex::new(None),
            auto_events_notice: Mutex::new(None),
            monitor_picks_notice: Mutex::new(None),
            monitor_circles_notice: Mutex::new(None),
            mseed_notice: Mutex::new(None),
            history_notice: Mutex::new(None),
            qc_notice: Mutex::new(None),
            received: AtomicU64::new(0),
            drawn: AtomicU64::new(0),
            forwarder: Mutex::new(None),
            events_dir,
            mode,
            stop: Arc::new(AtomicBool::new(false)),
        };
        Ok(shell)
    }

    fn engine_info(&self) -> &'static str {
        qn_engine::version()
    }

    fn send(&self, command: EngineCommand) -> Result<(), String> {
        self.engine.send(command).map_err(|err| err.to_string())
    }

    fn set_viewport(&self, spec: ViewportSpec) -> Result<(), String> {
        self.send(EngineCommand::SetViewport(spec))
    }

    fn set_helicorder(&self, spec: HelicorderSpec) -> Result<(), String> {
        self.send(EngineCommand::SetHelicorder(spec))
    }

    fn remove_viewport(&self, id: String) -> Result<(), String> {
        self.send(EngineCommand::RemoveViewport(id))
    }

    fn connect(&self) -> Result<(), String> {
        self.send(EngineCommand::Connect(SourceConfig::taiwan()))
    }

    pub(crate) fn connect_sources(
        &self,
        sources: Vec<DataSourceConfig>,
        refresh: bool,
    ) -> Result<(), String> {
        let cmd = if refresh {
            EngineCommand::ReconnectSources(sources)
        } else {
            EngineCommand::ConnectSources(sources)
        };
        self.send(cmd)
    }

    pub(crate) fn refresh_source_fdsn(&self, id: String) -> Result<(), String> {
        self.send(EngineCommand::RefreshSourceFdsn(id))
    }

    pub(crate) fn search_available_streams(
        &self,
        query: String,
        limit: usize,
    ) -> Result<Vec<String>, String> {
        self.engine
            .search_available_streams(query, limit)
            .map(|list| list.into_iter().map(|n| n.to_string()).collect())
    }

    pub(crate) fn list_available_stations(
        &self,
    ) -> Result<Vec<qn_engine::AvailableServerStation>, String> {
        self.engine.list_available_stations()
    }

    pub(crate) fn subscribe_channels(&self, nslcs: Vec<String>) -> Result<(), String> {
        let mut parsed = Vec::with_capacity(nslcs.len());
        for raw in nslcs {
            let nslc = qn_core::Nslc::parse(&raw)
                .ok_or_else(|| format!("invalid channel code {raw:?}"))?;
            parsed.push(nslc);
        }
        if parsed.is_empty() {
            return Ok(());
        }
        self.send(EngineCommand::Subscribe(parsed))
    }

    pub(crate) fn unsubscribe_channels(&self, nslcs: Vec<String>) -> Result<(), String> {
        let mut parsed = Vec::with_capacity(nslcs.len());
        for raw in nslcs {
            let nslc = qn_core::Nslc::parse(&raw)
                .ok_or_else(|| format!("invalid channel code {raw:?}"))?;
            parsed.push(nslc);
        }
        if parsed.is_empty() {
            return Ok(());
        }
        self.send(EngineCommand::Unsubscribe(parsed))
    }

    fn disconnect(&self) -> Result<(), String> {
        self.send(EngineCommand::Disconnect)
    }

    fn event_command(&self, cmd: EventCommand) -> Result<(), String> {
        self.send(to_engine(cmd)?)
    }

    /// `monitor_replay` is for the bridge and the browser harness only: the
    /// windowed app passes `allow_replay` false and gets an error.
    pub(crate) fn monitor_command(
        &self,
        cmd: MonitorCommand,
        allow_replay: bool,
    ) -> Result<(), String> {
        self.send(monitor_to_engine(cmd, allow_replay)?)
    }

    pub(crate) fn open_auto_events_dir(&self) -> Result<(), String> {
        let Some(events_dir) = &self.events_dir else {
            return Err("auto events directory is not configured".into());
        };
        let dir = events_dir.join("auto");
        std::fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
        open_in_file_manager(&dir)
    }

    pub(crate) fn open_saved_events_dir(&self) -> Result<(), String> {
        let Some(events_dir) = &self.events_dir else {
            return Err("saved events directory is not configured".into());
        };
        std::fs::create_dir_all(events_dir)
            .map_err(|err| format!("{}: {err}", events_dir.display()))?;
        open_in_file_manager(events_dir)
    }

    pub(crate) fn analyze_channel(
        &self,
        nslc: String,
        t0: Option<f64>,
        t1: Option<f64>,
        calibration: qn_engine::CalibrationMode,
    ) -> Result<qn_engine::ChannelAnalysisReport, String> {
        let parsed =
            qn_core::Nslc::parse(&nslc).ok_or_else(|| format!("invalid channel code {nslc:?}"))?;
        let report = self
            .engine
            .analyze_channel(parsed.clone(), t0, t1, calibration)?;
        // In Auto mode, if any present component lacks a local response, try fetching
        // FDSN `level=response` StationXML from active FDSN sources (off the actor thread)
        // and cache it in SQLite before re-running analysis once.
        if calibration == qn_engine::CalibrationMode::Auto && !report.calibrated {
            let missing: Vec<qn_core::Nslc> = report
                .components
                .iter()
                .filter(|c| matches!(c.status.as_str(), "missing" | "out_of_range"))
                .filter_map(|c| qn_core::Nslc::parse(&c.nslc))
                .collect();
            if !missing.is_empty() {
                let endpoints = self.engine.active_fdsn_endpoints();
                let fetched = qn_engine::fetch_fdsn_responses_for_channels(
                    &endpoints,
                    &missing,
                    report.start_epoch,
                    report.end_epoch,
                );
                if fetched > 0 {
                    return self.engine.analyze_channel(parsed, t0, t1, calibration);
                }
            }
        }
        Ok(report)
    }

    pub(crate) fn inspect_channel(
        &self,
        nslc: String,
        t0: Option<f64>,
        t1: Option<f64>,
    ) -> Result<qn_engine::ChannelDetailsReport, String> {
        let parsed =
            qn_core::Nslc::parse(&nslc).ok_or_else(|| format!("invalid channel code {nslc:?}"))?;
        self.engine.inspect_channel(parsed, t0, t1)
    }

    pub(crate) fn render_report_png(
        &self,
        theme: &str,
        tz_offset_secs: i32,
    ) -> Result<Vec<u8>, String> {
        let parsed_theme = match theme {
            "light" => qn_engine::ReportTheme::Light,
            _ => qn_engine::ReportTheme::Dark,
        };
        let ver = env!("CARGO_PKG_VERSION");
        let display_ver = ver
            .split_once('-')
            .map(|(_, pre)| pre.to_string())
            .unwrap_or_else(|| ver.to_string());
        self.engine
            .render_report_png(parsed_theme, tz_offset_secs, display_ver)
    }

    pub(crate) fn load_mseed(
        &self,
        paths: Vec<PathBuf>,
        append: bool,
        fallback_stations: Vec<qn_core::Station>,
    ) -> Result<usize, String> {
        let count = paths.len();
        self.send(EngineCommand::LoadMseed {
            paths,
            append,
            fallback_stations,
        })?;
        Ok(count)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn fetch_history(
        &self,
        fdsn_url: Option<String>,
        protocol: Option<SourceProtocol>,
        filter: Option<String>,
        t0: f64,
        t1: f64,
        targets: Vec<HistoryFetchTarget>,
        fallback_sources: Vec<HistoryFallbackSource>,
        fallback_stations: Vec<qn_core::Station>,
    ) -> Result<(), String> {
        self.send(EngineCommand::FetchHistory {
            fdsn_url,
            protocol,
            filter,
            t0,
            t1,
            channels: Vec::new(),
            targets,
            fallback_sources,
            fallback_stations,
        })
    }

    /// Snapshot of stations currently known to this shell (for offline MiniSEED
    /// windows to inherit live FDSN coordinates and sensitivities).
    fn stations_snapshot(&self) -> Vec<qn_core::Station> {
        lock(&self.stations_notice)
            .as_ref()
            .and_then(|v| v.get("stations"))
            .and_then(|s| serde_json::from_value(s.clone()).ok())
            .unwrap_or_default()
    }

    /// Trims `host` and rejects an empty result or one that still contains
    /// whitespace. Smoke mode has no clock handle and leaves the shell alone.
    fn set_ntp_server(&self, host: &str) -> Result<(), String> {
        let host = host.trim();
        if host.is_empty() || host.chars().any(char::is_whitespace) {
            return Err("NTP host must be non-empty and contain no whitespace".into());
        }
        if self.mode == Mode::Smoke {
            return Ok(());
        }
        if let Some(handle) = lock(&self.clock).as_ref() {
            handle.set_server(host);
        }
        Ok(())
    }

    fn frame_drawn(&self, app: Option<&tauri::AppHandle>) {
        self.drawn.fetch_add(1, Ordering::Relaxed);
        if self.mode == Mode::Smoke && !SMOKE_DONE.swap(true, Ordering::SeqCst) {
            let code = if smoke_ok(qn_engine::version()) { 0 } else { 1 };
            if let Some(app) = app {
                app.exit(code);
            }
        }
    }

    fn subscribe_frames(
        &self,
        label: &str,
        channel: Channel<InvokeResponseBody>,
    ) -> Result<(), String> {
        lock(&self.frames).insert(label.to_string(), channel.clone());
        if self.mode == Mode::Smoke {
            decode_frame(SMOKE_FRAME).expect("smoke fixture decodes");
            publish_frame(self, SMOKE_FRAME.to_vec(), true);
            return Ok(());
        }
        let pending = if is_helicorder_window(label) {
            lock(&self.last_heli_frames)
                .get(label)
                .cloned()
                .unwrap_or_default()
        } else {
            lock(&self.last_frame).clone()
        };
        if !pending.is_empty() {
            let _sent = channel.send(InvokeResponseBody::Raw(pending));
        }
        Ok(())
    }

    /// Same replay `subscribe_frames` runs after the channel is stored.
    #[cfg_attr(not(any(feature = "bridge", test)), allow(dead_code))]
    pub(crate) fn replay_frames(&self) {
        if self.mode == Mode::Smoke {
            decode_frame(SMOKE_FRAME).expect("smoke fixture decodes");
            publish_frame(self, SMOKE_FRAME.to_vec(), true);
            return;
        }
        let pending = lock(&self.last_frame).clone();
        if !pending.is_empty() {
            publish_frame(self, pending, false);
        }
        let pending_helis: Vec<Vec<u8>> = lock(&self.last_heli_frames).values().cloned().collect();
        for bytes in pending_helis {
            if !bytes.is_empty() {
                publish_frame(self, bytes, false);
            }
        }
    }

    fn subscribe_events(&self, label: &str, channel: Channel<Value>) -> Result<(), String> {
        lock(&self.notices).insert(label.to_string(), channel.clone());
        for notice in retained_notices(self) {
            let _sent = channel.send(notice);
        }
        if let Some(last) = lock(&self.last_notice).clone() {
            let _sent = channel.send(last);
        }
        Ok(())
    }

    fn unsubscribe_window(&self, label: &str) {
        lock(&self.frames).remove(label);
        lock(&self.notices).remove(label);
        lock(&self.last_heli_frames).remove(label);
    }

    #[cfg_attr(not(feature = "bridge"), allow(dead_code))]
    pub(crate) fn set_output(&self, sink: Option<OutputSink>) {
        *lock(&self.output) = sink;
    }

    fn shutdown(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.engine.shutdown();
        if let Some(clock) = lock(&self.clock).take() {
            clock.stop();
        }
        // Detach the forwarder. Joining it here can deadlock: a channel send
        // waits for the webview, and this function runs on the webview thread.
        drop(lock(&self.forwarder).take());
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn spawn_forwarder(shell: &Arc<Shell>) {
    let events = shell.engine.events();
    let shared = Arc::clone(shell);
    let thread = thread::Builder::new()
        .name("qn-frames".into())
        .spawn(move || {
            // Held here, beside the notices that start and stop the monitor.
            let mut nap = nap::AppNap::default();
            while let Ok(event) = events.recv() {
                if shared.stop.load(Ordering::Relaxed) {
                    break;
                }
                if let EngineEvent::Monitor(view) = &event {
                    nap.hold(nap::wants_activity(view));
                }
                match event {
                    EngineEvent::Frame(_) if shared.mode == Mode::Smoke => {}
                    EngineEvent::Frame(bytes) => publish_frame(&shared, bytes, true),
                    other => {
                        if let Some(notice) = notice_json(&shared, &other) {
                            publish_notice(&shared, notice);
                        }
                    }
                }
            }
        })
        .expect("spawn frame forwarder");
    *lock(&shell.forwarder) = Some(thread);
}

fn arm_smoke_timeout(app: &tauri::App) {
    // `hide` is orderOut. On macOS that webview has no layout size, so the
    // canvas stays 0×0 and WebGL never paints. Keep a real window ordered in,
    // off-screen. Success still requires the page to draw into that canvas.
    if let Some(window) = app.get_webview_window("main") {
        if let Err(error) = window.set_size(tauri::LogicalSize::new(1280.0, 800.0)) {
            eprintln!("smoke mode: failed to size window: {error}");
        }
        if let Err(error) = window.set_position(tauri::LogicalPosition::new(-16_000.0, -16_000.0)) {
            eprintln!("smoke mode: failed to move window: {error}");
        }
    }
    let handle = app.handle().clone();
    thread::spawn(move || {
        thread::sleep(SMOKE_TIMEOUT);
        if SMOKE_DONE.swap(true, Ordering::SeqCst) {
            return;
        }
        smoke_timeout();
        handle.exit(1);
    });
}

/// Reports on a real session after `seconds`. The window stays visible: a hidden
/// webview has no layout width, so the page would never set a viewport.
fn arm_realcheck(app: &tauri::App, seconds: u64) {
    let handle = app.handle().clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(seconds));
        let Some(hub) = handle.try_state::<Arc<ShellHub>>() else {
            handle.exit(1);
            return;
        };
        let shell = Arc::clone(&hub.live);
        if shell.stop.load(Ordering::SeqCst) {
            return;
        }
        let code = print_realcheck(&shell);
        EXIT_CODE.store(code, Ordering::SeqCst);
        handle.exit(code);
    });
}

/// How long the recorder waits for the views to fill.
const RECORD_TIMEOUT: Duration = Duration::from_secs(360);
/// Frames above this are not saved. The column width tracks `px_width`.
const RECORD_BYTES: usize = 500_000;
/// The current line, and the one that may still overlap the live tail, may be empty.
const HELI_OPEN_LINES: usize = 2;
/// Held coverage required of the spectrogram row before its frame is saved.
const SPECTRO_HELD: f64 = 0.8;

const RECORD_README: &str = "\
# Recorded viewport frames

`live-120s.bin` and `archive-3h.bin` are version-1 `QNFR` frames of the eight
Taiwan BHZ rows (`TW` KMNB, NACB, SSLB, TPUB, TWGB, YHNB, YULB and `IU.TATO.00`).

`heli-6h.bin` is one helicorder of `TW.NACB..BHZ`: `line_s` 900, `lines` 24,
`end` null (it follows now), `px_width` 1200, `utc_offset_secs` 28800.
`spectro-30m.bin` is a viewport of that same channel, a spectrogram row and a
wave row, on a fixed 30-minute window ending four minutes before the clock,
with `px_width` 2000.
`xy-30m.bin` is a viewport of `TW.NACB..BHZ` with a spectra row and a
particle-motion row, on that same 30-minute window, with `px_width` 2000.

They were written by the desktop shell with `QN_RECORD=1`. That mode connects
to EarthScope (SeedLink `rtserve.earthscope.org:18000` and FDSN
`service.earthscope.org`). `live-120s.bin` is a fixed 120 s window ending four
minutes before the clock: the SeedLink tail does not cover two minutes, and
this is the newest window the archive has already closed. `archive-3h.bin` is
a live 3 h viewport. Both use `px_width` 2000 and are saved once every row is
column-mode and held data covers most of the span.

The helicorder is saved once every line except the newest two has a finite
column. The current line follows now, and the line before it can still overlap
the live tail. The spectrogram is saved once its row has `has_payload` and
held data covers at least 80% of the 30 minutes. Either of those is kept at
the latest after six minutes, and that wait is logged. `xy-30m.bin` is saved
only when both rows have `count > 0`; otherwise the wait is logged and the run
fails without writing it. The files stay under 500 KB.

Each file is written only when it is absent, so a later run does not replace
fixtures that are already there.

Rebuild first, from `apps/desktop`:

```
CARGO_TARGET_DIR=../../target/cursor-tauri bun run tauri build --debug --no-bundle
QN_RECORD=1 ../../target/cursor-tauri/debug/quakeneko-desktop
```
";

fn record_dir() -> PathBuf {
    std::env::var_os("QN_RECORD_DIR").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../e2e/fixtures"),
        PathBuf::from,
    )
}

fn taiwan_rows() -> Vec<RowSpec> {
    taiwan_bhz()
        .into_iter()
        .map(|nslc| RowSpec {
            nslc,
            kind: RowKind::Wave,
            spectro_window_s: None,
        })
        .collect()
}

/// Minimum held fraction of the view before a frame is worth saving.
fn frame_held(bytes: &[u8]) -> Option<(f64, f64, usize)> {
    let (meta, _) = decode_frame(bytes).ok()?;
    if meta.rows.len() != 8 || bytes.len() > 500_000 {
        return None;
    }
    if meta.rows.iter().any(|row| row.mode != "columns") {
        return None;
    }
    let span = meta.t1 - meta.t0;
    if !(span.is_finite() && span > 0.0) {
        return None;
    }
    let held = meta
        .rows
        .iter()
        .map(|row| coverage_seconds(&row.coverage, "held"))
        .fold(f64::MAX, f64::min);
    Some((held, span, bytes.len()))
}

fn fixture_present(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.len() > 0)
}

struct HeliStatus {
    with_data: usize,
    /// Every line except the newest [`HELI_OPEN_LINES`] has a finite column.
    older_filled: bool,
    half: f64,
    now_line: Option<usize>,
    bytes: usize,
}

fn heli_status(bytes: &[u8]) -> Option<HeliStatus> {
    let (meta, samples) = decode_frame(bytes).ok()?;
    let heli = meta.helicorder.as_ref()?;
    let lines = heli.lines.len();
    if lines != 24 || meta.rows.len() != lines {
        return None;
    }
    let cols = meta.rows[0].count;
    if cols == 0 || samples.len() != lines * cols * 2 {
        return None;
    }
    let filled: Vec<bool> = samples
        .chunks(cols * 2)
        .map(|line| line.iter().any(|sample| sample.is_finite()))
        .collect();
    let open = HELI_OPEN_LINES.min(lines);
    Some(HeliStatus {
        with_data: filled.iter().filter(|line| **line).count(),
        older_filled: filled[..lines - open].iter().all(|line| *line),
        half: heli.half,
        now_line: heli.now_line,
        bytes: bytes.len(),
    })
}

fn heli_met(status: &HeliStatus) -> bool {
    status.bytes <= RECORD_BYTES && status.older_filled
}

struct SpectroStatus {
    held: f64,
    span: f64,
    has_payload: bool,
    bytes: usize,
}

fn spectro_status(bytes: &[u8]) -> Option<SpectroStatus> {
    let (meta, _) = decode_frame(bytes).ok()?;
    let row = meta.rows.iter().find(|row| row.mode == "spectrogram")?;
    let grid = row.grid.as_ref()?;
    let span = meta.t1 - meta.t0;
    if !(span.is_finite() && span > 0.0) {
        return None;
    }
    Some(SpectroStatus {
        held: coverage_seconds(&row.coverage, "held"),
        span,
        has_payload: grid.has_payload,
        bytes: bytes.len(),
    })
}

fn spectro_met(status: &SpectroStatus) -> bool {
    status.bytes <= RECORD_BYTES && status.has_payload && status.held >= status.span * SPECTRO_HELD
}

struct XyStatus {
    spectra: usize,
    particle: usize,
    x_min: f64,
    x_max: f64,
    bytes: usize,
}

fn xy_status(bytes: &[u8]) -> Option<XyStatus> {
    let (meta, _) = decode_frame(bytes).ok()?;
    if meta.rows.len() != 2 {
        return None;
    }
    let spectra = meta
        .rows
        .iter()
        .find(|row| row.xy.as_ref().is_some_and(|xy| xy.kind == "spectra"))?;
    let particle = meta
        .rows
        .iter()
        .find(|row| row.xy.as_ref().is_some_and(|xy| xy.kind == "particle"))?;
    if spectra.mode != "xy" || particle.mode != "xy" {
        return None;
    }
    let axes = spectra.xy.as_ref()?;
    Some(XyStatus {
        spectra: spectra.count,
        particle: particle.count,
        x_min: axes.x_min,
        x_max: axes.x_max,
        bytes: bytes.len(),
    })
}

fn xy_met(status: &XyStatus) -> bool {
    status.bytes <= RECORD_BYTES && status.spectra > 0 && status.particle > 0
}

fn write_record(path: &Path, bytes: &[u8]) -> bool {
    if std::fs::write(path, bytes).is_err() {
        eprintln!("record: cannot write {}", path.display());
        false
    } else {
        eprintln!("record: wrote {} ({} bytes)", path.display(), bytes.len());
        true
    }
}

/// Records viewport frames into the fixture directory.
/// The window stays ordered in, off-screen.
///
/// A fixture is written only when that file is absent, so a later run can add
/// `xy-30m.bin` without replacing the frames already saved.
fn arm_record(app: &tauri::App) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_size(tauri::LogicalSize::new(1280.0, 800.0));
        let _ = window.set_position(tauri::LogicalPosition::new(-16_000.0, -16_000.0));
    }
    let handle = app.handle().clone();
    thread::spawn(move || {
        let Some(hub) = handle.try_state::<Arc<ShellHub>>() else {
            handle.exit(1);
            return;
        };
        let shell = Arc::clone(&hub.live);
        let dir = record_dir();
        let live_path = dir.join("live-120s.bin");
        let span_path = dir.join("archive-3h.bin");
        let heli_path = dir.join("heli-6h.bin");
        let spectro_path = dir.join("spectro-30m.bin");
        let xy_path = dir.join("xy-30m.bin");
        let want_live = !fixture_present(&live_path);
        let want_span = !fixture_present(&span_path);
        let want_heli = !fixture_present(&heli_path);
        let want_spectro = !fixture_present(&spectro_path);
        let want_xy = !fixture_present(&xy_path);
        for (wanted, name) in [
            (want_live, "live-120s.bin"),
            (want_span, "archive-3h.bin"),
            (want_heli, "heli-6h.bin"),
            (want_spectro, "spectro-30m.bin"),
            (want_xy, "xy-30m.bin"),
        ] {
            if !wanted {
                eprintln!("record: keeping {name}");
            }
        }
        if !(want_live || want_span || want_heli || want_spectro || want_xy) {
            let code = i32::from(std::fs::write(dir.join("README.md"), RECORD_README).is_err());
            EXIT_CODE.store(code, Ordering::SeqCst);
            handle.exit(code);
            return;
        }
        let display = DisplayOptions {
            utc_offset_secs: 28_800,
            filter: qn_engine::WaveFilter::None,
            axis_px_width: 0.0,
        };
        // The SeedLink tail does not cover a full 120 s: the last three minutes
        // stay on the live link. This is the newest window the archive has closed.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |dur| dur.as_secs_f64());
        let t1 = now - 240.0;
        let nslc = Nslc::new("TW", "NACB", "", "BHZ");
        let mut failed = false;
        if want_heli {
            let heli = HelicorderSpec {
                id: "heli".into(),
                nslc: nslc.clone(),
                line_s: 900.0,
                lines: 24,
                end: None,
                px_width: 1_200.0,
                display,
                kind: RowKind::Wave,
                spectro_window_s: None,
            };
            failed = shell
                .engine
                .send(EngineCommand::SetHelicorder(heli))
                .is_err();
        }
        if want_spectro {
            let spectro = ViewportSpec {
                id: "spectro".into(),
                rows: vec![
                    RowSpec {
                        nslc: nslc.clone(),
                        kind: RowKind::Spectrogram,
                        spectro_window_s: None,
                    },
                    RowSpec {
                        nslc: nslc.clone(),
                        kind: RowKind::Wave,
                        spectro_window_s: None,
                    },
                ],
                window: TimeWindow::Fixed {
                    t0: t1 - 30.0 * 60.0,
                    t1,
                },
                px_width: 2_000.0,
                display: DisplayOptions::default(),
            };
            failed = failed
                || shell
                    .engine
                    .send(EngineCommand::SetViewport(spectro))
                    .is_err();
        }
        if want_xy {
            let xy = ViewportSpec {
                id: "xy".into(),
                rows: vec![
                    RowSpec {
                        nslc: nslc.clone(),
                        kind: RowKind::Spectra,
                        spectro_window_s: None,
                    },
                    RowSpec {
                        nslc: nslc.clone(),
                        kind: RowKind::ParticleMotion,
                        spectro_window_s: None,
                    },
                ],
                window: TimeWindow::Fixed {
                    t0: t1 - 30.0 * 60.0,
                    t1,
                },
                px_width: 2_000.0,
                display: DisplayOptions::default(),
            };
            failed = failed || shell.engine.send(EngineCommand::SetViewport(xy)).is_err();
        }
        if want_live || want_span {
            let rows = taiwan_rows();
            if want_live {
                let live = ViewportSpec {
                    id: "live".into(),
                    rows: rows.clone(),
                    window: TimeWindow::Fixed { t0: t1 - 120.0, t1 },
                    px_width: 2_000.0,
                    display,
                };
                failed = failed || shell.engine.send(EngineCommand::SetViewport(live)).is_err();
            }
            if want_span {
                let span3h = ViewportSpec {
                    id: "span3h".into(),
                    rows,
                    window: TimeWindow::Live {
                        span_s: 3.0 * 3_600.0,
                    },
                    px_width: 2_000.0,
                    display,
                };
                failed = failed
                    || shell
                        .engine
                        .send(EngineCommand::SetViewport(span3h))
                        .is_err();
            }
        }
        if failed {
            eprintln!("record: failed to set viewports");
            handle.exit(1);
            return;
        }
        let deadline = Instant::now() + RECORD_TIMEOUT;
        let mut live_bytes = None;
        let mut span_bytes = None;
        let mut heli_bytes: Option<Vec<u8>> = None;
        let mut heli_met_flag = false;
        let mut heli_rank = 0usize;
        let mut spectro_bytes: Option<Vec<u8>> = None;
        let mut spectro_met_flag = false;
        let mut spectro_rank = 0.0;
        let mut xy_bytes: Option<Vec<u8>> = None;
        let mut xy_met_flag = false;
        let mut xy_spectra = 0usize;
        let mut xy_particle = 0usize;
        let mut last_log = Instant::now();
        loop {
            let waiting = (want_live && live_bytes.is_none())
                || (want_span && span_bytes.is_none())
                || (want_heli && !heli_met_flag)
                || (want_spectro && !spectro_met_flag)
                || (want_xy && !xy_met_flag);
            if Instant::now() >= deadline || !waiting {
                break;
            }
            thread::sleep(Duration::from_millis(500));
            if last_log.elapsed() >= Duration::from_secs(15) {
                let frames = lock(&shell.frames_by_id);
                let wave = |id: &str| -> String {
                    frames.get(id).map_or_else(
                        || "missing".into(),
                        |bytes| {
                            frame_held(bytes).map_or_else(
                                || format!("{} bytes, not ready", bytes.len()),
                                |(held, span, size)| {
                                    format!("held={held:.0}/{span:.0}s bytes={size}")
                                },
                            )
                        },
                    )
                };
                let heli_log = frames.get("heli").map_or_else(
                    || "missing".into(),
                    |bytes| {
                        heli_status(bytes).map_or_else(
                            || format!("{} bytes, not a helicorder", bytes.len()),
                            |status| {
                                format!(
                                    "lines={}/24 half={} now_line={:?} bytes={}",
                                    status.with_data, status.half, status.now_line, status.bytes
                                )
                            },
                        )
                    },
                );
                let spectro_log = frames.get("spectro").map_or_else(
                    || "missing".into(),
                    |bytes| {
                        spectro_status(bytes).map_or_else(
                            || format!("{} bytes, not a spectrogram", bytes.len()),
                            |status| {
                                format!(
                                    "held={:.0}/{:.0}s payload={} bytes={}",
                                    status.held, status.span, status.has_payload, status.bytes
                                )
                            },
                        )
                    },
                );
                let xy_log = frames.get("xy").map_or_else(
                    || "missing".into(),
                    |bytes| {
                        xy_status(bytes).map_or_else(
                            || format!("{} bytes, not spectra and particle", bytes.len()),
                            |status| {
                                format!(
                                    "spectra={} particle={} x={:.4}..{:.4} bytes={}",
                                    status.spectra,
                                    status.particle,
                                    status.x_min,
                                    status.x_max,
                                    status.bytes
                                )
                            },
                        )
                    },
                );
                eprintln!(
                    "record: waiting live={} 3h={} heli={heli_log} spectro={spectro_log} xy={xy_log}",
                    wave("live"),
                    wave("span3h")
                );
                last_log = Instant::now();
            }
            let frames = lock(&shell.frames_by_id).clone();
            if want_live
                && live_bytes.is_none()
                && let Some(bytes) = frames.get("live")
                && let Some((held, span, size)) = frame_held(bytes)
                && held >= span * 0.6
            {
                eprintln!("record: live held={held:.1}s span={span:.1}s bytes={size}");
                live_bytes = Some(bytes.clone());
            }
            if want_span
                && span_bytes.is_none()
                && let Some(bytes) = frames.get("span3h")
                && let Some((held, span, size)) = frame_held(bytes)
                && held >= span * 0.95
            {
                eprintln!("record: 3h held={held:.1}s span={span:.1}s bytes={size}");
                span_bytes = Some(bytes.clone());
            }
            if want_heli
                && !heli_met_flag
                && let Some(bytes) = frames.get("heli")
                && let Some(status) = heli_status(bytes)
                && status.bytes <= RECORD_BYTES
                && (heli_met(&status) || status.with_data > heli_rank)
            {
                heli_rank = status.with_data;
                heli_met_flag = heli_met(&status);
                if heli_met_flag {
                    eprintln!(
                        "record: heli lines={}/24 half={} now_line={:?} bytes={}",
                        status.with_data, status.half, status.now_line, status.bytes
                    );
                }
                heli_bytes = Some(bytes.clone());
            }
            if want_spectro
                && !spectro_met_flag
                && let Some(bytes) = frames.get("spectro")
                && let Some(status) = spectro_status(bytes)
                && status.bytes <= RECORD_BYTES
                && (spectro_met(&status) || status.held > spectro_rank)
            {
                spectro_rank = status.held;
                spectro_met_flag = spectro_met(&status);
                if spectro_met_flag {
                    eprintln!(
                        "record: spectro held={:.1}/{:.1}s payload={} bytes={}",
                        status.held, status.span, status.has_payload, status.bytes
                    );
                }
                spectro_bytes = Some(bytes.clone());
            }
            if want_xy
                && !xy_met_flag
                && let Some(bytes) = frames.get("xy")
                && let Some(status) = xy_status(bytes)
            {
                xy_spectra = status.spectra;
                xy_particle = status.particle;
                if xy_met(&status) {
                    xy_met_flag = true;
                    xy_bytes = Some(bytes.clone());
                    eprintln!(
                        "record: xy spectra={} particle={} x={:.4}..{:.4} bytes={}",
                        status.spectra, status.particle, status.x_min, status.x_max, status.bytes
                    );
                }
            }
        }
        if want_heli && !heli_met_flag {
            eprintln!("record: heli timed out with {heli_rank}/24 lines of data");
        }
        if want_spectro && !spectro_met_flag {
            eprintln!("record: spectro timed out, best held {spectro_rank:.1}s");
        }
        if want_xy && !xy_met_flag {
            eprintln!("record: xy timed out, spectra={xy_spectra} particle={xy_particle}");
        }
        if std::fs::create_dir_all(&dir).is_err() {
            eprintln!("record: cannot create {}", dir.display());
            handle.exit(1);
            return;
        }
        let mut code = 0;
        if want_live {
            match live_bytes {
                Some(bytes) => {
                    if !write_record(&live_path, &bytes) {
                        code = 1;
                    }
                }
                None => {
                    eprintln!("record: live 120s frame was not ready");
                    code = 1;
                }
            }
        }
        if want_span {
            match span_bytes {
                Some(bytes) => {
                    if !write_record(&span_path, &bytes) {
                        code = 1;
                    }
                }
                None => {
                    eprintln!("record: 3h frame was not ready");
                    code = 1;
                }
            }
        }
        if want_heli {
            match heli_bytes {
                Some(bytes) => {
                    if !write_record(&heli_path, &bytes) {
                        code = 1;
                    }
                }
                None => {
                    eprintln!("record: helicorder frame was not ready");
                    code = 1;
                }
            }
        }
        if want_spectro {
            match spectro_bytes {
                Some(bytes) => {
                    if !write_record(&spectro_path, &bytes) {
                        code = 1;
                    }
                }
                None => {
                    eprintln!("record: spectrogram frame was not ready");
                    code = 1;
                }
            }
        }
        if want_xy {
            match xy_bytes {
                Some(bytes) => {
                    if !write_record(&xy_path, &bytes) {
                        code = 1;
                    }
                }
                None => {
                    eprintln!("record: spectra and particle frame was not ready");
                    code = 1;
                }
            }
        }
        if (want_heli && !heli_met_flag)
            || (want_spectro && !spectro_met_flag)
            || (want_xy && !xy_met_flag)
        {
            code = 1;
        }
        if code == 0 && std::fs::write(dir.join("README.md"), RECORD_README).is_err() {
            code = 1;
        }
        EXIT_CODE.store(code, Ordering::SeqCst);
        handle.exit(code);
    });
}

/// Overall limit for the real event check.
const EVENTCHECK_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// `BHZ`, `BHN` and `BHE` for the seven `TW` stations and `IU.TATO.00`.
fn event_channels() -> Vec<Nslc> {
    let mut channels = Vec::with_capacity(24);
    for vertical in taiwan_bhz() {
        channels.push(vertical.with_component('Z'));
        channels.push(vertical.with_component('N'));
        channels.push(vertical.with_component('E'));
    }
    channels
}

fn event_window() -> Option<(f64, f64)> {
    let t0 = qn_core::time::parse("2026-11-08T13:49:30Z")?;
    let t1 = qn_core::time::parse("2026-11-08T13:52:00Z")?;
    Some((t0, t1))
}

fn eventcheck_out(line: &str) -> bool {
    let mut out = io::stdout().lock();
    writeln!(out, "{line}").is_ok() && out.flush().is_ok()
}

fn eventcheck_fail(step: &str, detail: &str) -> i32 {
    let _ = eventcheck_out(&format!("eventcheck: {step} failed: {detail}"));
    1
}

fn pending_clear(event: &Value) -> bool {
    event.get("pending").is_none_or(Value::is_null)
}

fn message_key(event: &Value) -> Option<&str> {
    event.get("message")?.get("key")?.as_str()
}

fn is_step_error(key: &str) -> bool {
    matches!(
        key,
        "event.error"
            | "event.cancelled"
            | "event.busy"
            | "event.no_earthquake"
            | "event.no_station_coordinates"
            | "event.no_channels"
            | "event.picker_not_built"
            | "event.unknown_model"
            | "event.no_magnitude"
            | "event.need_picks"
            | "event.locate_first"
    )
}

fn engine_message(event: &Value) -> String {
    let Some(message) = event.get("message") else {
        return "no message".into();
    };
    let key = message
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let Some(args) = message.get("args").and_then(Value::as_object) else {
        return key.to_string();
    };
    if args.is_empty() {
        return key.to_string();
    }
    let parts: Vec<String> = args
        .iter()
        .map(|(name, value)| {
            let text = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_string);
            format!("{name}={text}")
        })
        .collect();
    format!("{key} {}", parts.join(" "))
}

fn current_event(shell: &Shell) -> Option<Value> {
    lock(&shell.event_notice)
        .as_ref()
        .and_then(|notice| notice.get("event").cloned())
}

/// The event notice does not carry coverage. The analyze frame's spans are
/// what shows the archive window has settled.
fn analyze_data_loaded(shell: &Shell) -> bool {
    let frames = lock(&shell.frames_by_id);
    let Some(bytes) = frames.get(ANALYZE_VIEWPORT) else {
        return false;
    };
    let Ok((meta, _)) = decode_frame(bytes) else {
        return false;
    };
    if meta.rows.is_empty() {
        return false;
    }
    let mut held = false;
    let mut waiting = false;
    for row in &meta.rows {
        let have = coverage_seconds(&row.coverage, "held");
        let pending = coverage_seconds(&row.coverage, "loading")
            + coverage_seconds(&row.coverage, "unknown")
            + coverage_seconds(&row.coverage, "awaiting");
        if have > 0.0 {
            held = true;
        } else if pending > 0.0 {
            waiting = true;
        }
    }
    held && !waiting
}

/// Coordinates for the eight Taiwan stations. Discovery fills this list after
/// the archive window can already be `Ready`, and auto-pick then reports
/// `event.no_station_coordinates` instead of waiting.
fn stations_ready(shell: &Shell) -> bool {
    let notice = lock(&shell.stations_notice);
    let Some(list) = notice
        .as_ref()
        .and_then(|notice| notice.get("stations"))
        .and_then(Value::as_array)
    else {
        return false;
    };
    let mut have = BTreeSet::new();
    for station in list {
        let Some(lat) = station.get("lat").and_then(Value::as_f64) else {
            continue;
        };
        let Some(lon) = station.get("lon").and_then(Value::as_f64) else {
            continue;
        };
        if !lat.is_finite() || !lon.is_finite() {
            continue;
        }
        let Some(net) = station.pointer("/id/net").and_then(Value::as_str) else {
            continue;
        };
        let Some(sta) = station.pointer("/id/sta").and_then(Value::as_str) else {
            continue;
        };
        have.insert(format!("{net}.{sta}"));
    }
    taiwan_bhz()
        .iter()
        .all(|nslc| have.contains(&format!("{}.{}", nslc.net, nslc.sta)))
}

fn station_metadata_error(shell: &Shell) -> Option<String> {
    let notice = lock(&shell.problem_notice);
    let message = notice.as_ref()?.get("message")?.as_str()?;
    message
        .starts_with("station metadata")
        .then(|| message.to_string())
}

fn wait_event(
    shell: &Shell,
    deadline: Instant,
    step: &str,
    mut ready: impl FnMut(&Shell, &Value) -> bool,
) -> Result<Value, i32> {
    let mut last_log = Instant::now() - Duration::from_secs(15);
    loop {
        if Instant::now() >= deadline {
            let _ = eventcheck_out(&format!("eventcheck: {step} timed out"));
            return Err(1);
        }
        if step == "autopick"
            && !stations_ready(shell)
            && let Some(message) = station_metadata_error(shell)
        {
            return Err(eventcheck_fail(step, &message));
        }
        let event = current_event(shell);
        if let Some(event) = event.as_ref() {
            let picks_empty = event
                .get("picks")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty);
            // `event.no_data` is a hard failure when the window settled empty,
            // and only a note when an auto-pick still kept picks.
            let failed = message_key(event).is_some_and(is_step_error)
                || (message_key(event) == Some("event.no_data") && picks_empty);
            if failed {
                return Err(eventcheck_fail(step, &engine_message(event)));
            }
            if ready(shell, event) {
                return Ok(event.clone());
            }
        }
        if last_log.elapsed() >= Duration::from_secs(15) {
            let pending = event
                .as_ref()
                .and_then(|view| view.get("pending"))
                .and_then(Value::as_str)
                .unwrap_or("none");
            let stage = event
                .as_ref()
                .and_then(|view| view.pointer("/progress/stage"))
                .and_then(Value::as_str)
                .unwrap_or("none");
            eprintln!(
                "eventcheck: waiting {step} pending={pending} stage={stage} loaded={} stations={}",
                analyze_data_loaded(shell),
                stations_ready(shell)
            );
            last_log = Instant::now();
        }
        thread::sleep(Duration::from_millis(200));
    }
}

fn origin_line(origin: &Value) -> Option<String> {
    let time = origin.get("time")?.as_f64()?;
    let lat = origin.get("lat")?.as_f64()?;
    let lon = origin.get("lon")?.as_f64()?;
    let depth = origin.get("depth_km")?.as_f64()?;
    let rms = origin.get("rms")?.as_f64()?;
    let quality = origin.get("quality")?.as_str()?;
    if ![time, lat, lon, depth, rms]
        .iter()
        .all(|value| value.is_finite())
    {
        return None;
    }
    Some(format!(
        "eventcheck: origin {} lat {lat:.4} lon {lon:.4} depth {depth:.2} km rms {rms:.3} s quality {quality}",
        qn_core::time::format_iso(time)
    ))
}

fn magnitude_line(event: &Value) -> Option<String> {
    let magnitudes = event.get("magnitudes")?.as_array()?;
    let mut parts = Vec::new();
    for magnitude in magnitudes {
        let Some(kind) = magnitude.get("mag_type").and_then(Value::as_str) else {
            continue;
        };
        let Some(value) = magnitude.get("value").and_then(Value::as_f64) else {
            continue;
        };
        if value.is_finite() {
            parts.push(format!("{kind}={value:.2}"));
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("eventcheck: magnitudes {}", parts.join(" ")))
    }
}

fn finish_eventcheck(event: &Value, started: Instant) -> i32 {
    let Some(picks) = event.get("picks").and_then(Value::as_array) else {
        return eventcheck_fail("autopick", "event notice has no picks");
    };
    if picks.is_empty() {
        return eventcheck_fail("autopick", &engine_message(event));
    }
    let mut stations = BTreeSet::new();
    for pick in picks {
        if let Some(nslc) = pick.get("nslc").and_then(Value::as_str) {
            let mut parts = nslc.split('.');
            let net = parts.next().unwrap_or("");
            let sta = parts.next().unwrap_or("");
            stations.insert(format!("{net}.{sta}"));
        }
    }
    let rejected = event.get("rejected").and_then(Value::as_u64).unwrap_or(0);
    let Some(origin) = event.get("origin").filter(|value| value.is_object()) else {
        return eventcheck_fail("locate", &engine_message(event));
    };
    let Some(origin_line) = origin_line(origin) else {
        return eventcheck_fail("locate", &engine_message(event));
    };
    if message_key(event).is_some_and(is_step_error) {
        return eventcheck_fail("magnitudes", &engine_message(event));
    }
    let Some(magnitudes) = magnitude_line(event) else {
        return eventcheck_fail("magnitudes", &engine_message(event));
    };
    let elapsed = started.elapsed().as_secs_f64();
    let block = format!(
        "eventcheck: picks {} stations {} rejected {rejected}\n{origin_line}\n{magnitudes}\neventcheck: elapsed {elapsed:.1}",
        picks.len(),
        stations.len()
    );
    if eventcheck_out(&block) { 0 } else { 1 }
}

fn send_event(shell: &Shell, step: &str, command: EngineCommand) -> Result<(), i32> {
    if shell.engine.send(command).is_err() {
        return Err(eventcheck_fail(step, "engine stopped"));
    }
    Ok(())
}

/// Drives PhaseNet auto-pick, locate and magnitudes on the 2026-11-08 window.
/// The window stays ordered in, off-screen. The shell was started like the
/// real app, including the cache directory that holds the extracted models.
fn arm_eventcheck(app: &tauri::App) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_size(tauri::LogicalSize::new(1280.0, 800.0));
        let _ = window.set_position(tauri::LogicalPosition::new(-16_000.0, -16_000.0));
    }
    let handle = app.handle().clone();
    thread::spawn(move || {
        let Some(hub) = handle.try_state::<Arc<ShellHub>>() else {
            let _ = eventcheck_out("eventcheck: startup failed: shell was not ready");
            handle.exit(1);
            return;
        };
        let shell = Arc::clone(&hub.live);
        let code = run_eventcheck(&shell);
        EXIT_CODE.store(code, Ordering::SeqCst);
        handle.exit(code);
    });
}

/// Station coordinates arrive after discovery. Auto-pick needs them to group
/// and associate, so the check waits for them first.
fn wait_stations(shell: &Shell, deadline: Instant) -> Result<(), i32> {
    let mut last_log = Instant::now();
    while !stations_ready(shell) {
        if let Some(message) = station_metadata_error(shell) {
            return Err(eventcheck_fail("stations", &message));
        }
        if Instant::now() >= deadline {
            let _ = eventcheck_out("eventcheck: stations timed out");
            return Err(1);
        }
        if last_log.elapsed() >= Duration::from_secs(15) {
            eprintln!("eventcheck: waiting stations");
            last_log = Instant::now();
        }
        thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

fn run_eventcheck(shell: &Shell) -> i32 {
    let started = Instant::now();
    let deadline = started + EVENTCHECK_TIMEOUT;
    let Some((t0, t1)) = event_window() else {
        return eventcheck_fail("window", "could not parse the window");
    };
    if wait_stations(shell, deadline).is_err() {
        return 1;
    }
    // Auto-pick makes the window the scope, waits for the archive, then picks.
    if send_event(
        shell,
        "autopick",
        EngineCommand::AutoPick {
            method: PickMethod::PhaseNet,
            channels: event_channels(),
            t0,
            t1,
        },
    )
    .is_err()
    {
        return 1;
    }
    if wait_event(shell, deadline, "autopick", |_shell, event| {
        pending_clear(event)
            && event
                .get("picks")
                .and_then(Value::as_array)
                .is_some_and(|picks| !picks.is_empty())
    })
    .is_err()
    {
        return 1;
    }
    if send_event(
        shell,
        "locate",
        EngineCommand::Locate {
            model: "taiwan_h14_1d".into(),
            station_terms: true,
        },
    )
    .is_err()
    {
        return 1;
    }
    if wait_event(shell, deadline, "locate", |_shell, event| {
        pending_clear(event) && event.get("origin").is_some_and(Value::is_object)
    })
    .is_err()
    {
        return 1;
    }
    if send_event(shell, "magnitudes", EngineCommand::ComputeMagnitudes).is_err() {
        return 1;
    }
    let event = match wait_event(shell, deadline, "magnitudes", |_shell, event| {
        pending_clear(event) && magnitude_line(event).is_some()
    }) {
        Ok(event) => event,
        Err(_) => return 1,
    };
    finish_eventcheck(&event, started)
}

/// Reports a frontend failure in the process log; the page has no console of its own.
#[tauri::command]
fn frontend_log(level: String, message: String) {
    if logging::active_dir().is_some() {
        logging::record_frontend(&level, &message);
    } else {
        eprintln!("[frontend {level}] {message}");
    }
}

/// Manages the live streaming shell (`main` window) alongside any number of
/// independent offline MiniSEED file-mode windows (`file-*`), so real-time
/// monitoring stays running in the background while analyzing files.
struct ShellHub {
    live: Arc<Shell>,
    files: Mutex<HashMap<String, Arc<Shell>>>,
    /// Maps each standalone helicorder window label (`helicorder-<n>`) to its
    /// backing owner window label (`main` or `manual-<m>`).
    heli_parents: Mutex<HashMap<String, String>>,
    /// Cache directory (FDSN / global catalog caches).
    data_dir: Option<PathBuf>,
    /// Persistent app data directory storing `responses.db`.
    app_data_dir: Option<PathBuf>,
    events_dir: Option<PathBuf>,
    next_file: AtomicU64,
    next_heli: AtomicU64,
    next_analysis: AtomicU64,
}

impl ShellHub {
    fn new(
        live: Arc<Shell>,
        data_dir: Option<PathBuf>,
        app_data_dir: Option<PathBuf>,
        events_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            live,
            files: Mutex::new(HashMap::new()),
            heli_parents: Mutex::new(HashMap::new()),
            data_dir,
            app_data_dir,
            events_dir,
            next_file: AtomicU64::new(1),
            next_heli: AtomicU64::new(1),
            next_analysis: AtomicU64::new(1),
        }
    }

    fn responses_storage_dir(&self) -> Result<PathBuf, String> {
        self.app_data_dir
            .clone()
            .or_else(|| self.data_dir.clone())
            .or_else(|| self.events_dir.clone())
            .ok_or_else(|| "responses storage directory is not configured".to_string())
    }

    fn responses_db_path(&self) -> Result<PathBuf, String> {
        self.responses_storage_dir()
            .map(|d| d.join(qn_engine::RESPONSES_DB_FILENAME))
    }

    fn refresh_responses_all(&self, clear_missing: bool) {
        let _ = self
            .live
            .send(EngineCommand::RefreshResponses { clear_missing });
        let shells: Vec<Arc<Shell>> = lock(&self.files).values().cloned().collect();
        for shell in shells {
            let _ = shell.send(EngineCommand::RefreshResponses { clear_missing });
        }
    }

    fn register_analysis(&self, caller_label: &str) -> Result<(String, String), String> {
        let owner = self.owner_for(caller_label);
        let _ = self.shell_for(&owner)?;
        let seq = self.next_analysis.fetch_add(1, Ordering::SeqCst);
        let label = format!("analysis-{seq}");
        lock(&self.heli_parents).insert(label.clone(), owner.clone());
        Ok((label, owner))
    }

    fn owner_for(&self, label: &str) -> String {
        if label == "main" {
            return "main".to_string();
        }
        if let Some(parent) = lock(&self.heli_parents).get(label).cloned() {
            return parent;
        }
        label.to_string()
    }

    fn register_helicorder(&self, caller_label: &str) -> Result<(String, String), String> {
        let owner = self.owner_for(caller_label);
        let _ = self.shell_for(&owner)?;
        let seq = self.next_heli.fetch_add(1, Ordering::SeqCst);
        let heli_label = format!("{HELICORDER_VIEWPORT}-{seq}");
        lock(&self.heli_parents).insert(heli_label.clone(), owner.clone());
        Ok((heli_label, owner))
    }

    fn unregister_helicorder(&self, label: &str) {
        lock(&self.heli_parents).remove(label);
    }

    fn take_child_helicorders(&self, owner: &str) -> Vec<String> {
        let mut map = lock(&self.heli_parents);
        let children: Vec<String> = map
            .iter()
            .filter(|(_, v)| v.as_str() == owner)
            .map(|(k, _)| k.clone())
            .collect();
        for child in &children {
            map.remove(child);
        }
        children
    }

    fn shell_for(&self, label: &str) -> Result<Arc<Shell>, String> {
        if label == "main" || label == HELICORDER_VIEWPORT {
            return Ok(Arc::clone(&self.live));
        }
        if let Some(parent) = lock(&self.heli_parents).get(label).cloned() {
            if parent == "main" {
                return Ok(Arc::clone(&self.live));
            }
            return lock(&self.files)
                .get(&parent)
                .cloned()
                .ok_or_else(|| format!("unknown window {label}"));
        }
        lock(&self.files)
            .get(label)
            .cloned()
            .ok_or_else(|| format!("unknown window {label}"))
    }

    fn create_manual_shell(&self) -> Result<(String, Arc<Shell>), String> {
        let seq = self.next_file.fetch_add(1, Ordering::SeqCst);
        let label = format!("manual-{seq}");
        let shell = Arc::new(Shell::start(
            Mode::Manual,
            self.data_dir.clone(),
            self.events_dir.clone(),
        )?);
        spawn_forwarder(&shell);
        lock(&self.files).insert(label.clone(), Arc::clone(&shell));
        Ok((label, shell))
    }

    fn remove_file_shell(&self, label: &str) {
        if let Some(shell) = lock(&self.files).remove(label) {
            shell.shutdown();
        }
    }

    fn import_mseed_paths(
        &self,
        label: &str,
        paths: Vec<PathBuf>,
        append: bool,
    ) -> Result<usize, String> {
        let shell = self.shell_for(label)?;
        let fallback = self.live.stations_snapshot();
        shell.load_mseed(paths, append, fallback)
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_history(
        &self,
        label: &str,
        fdsn_url: Option<String>,
        protocol: Option<SourceProtocol>,
        filter: Option<String>,
        t0: f64,
        t1: f64,
        targets: Vec<HistoryFetchTarget>,
        fallback_sources: Vec<HistoryFallbackSource>,
    ) -> Result<(), String> {
        let shell = self.shell_for(label)?;
        let fallback = self.live.stations_snapshot();
        shell.fetch_history(
            fdsn_url,
            protocol,
            filter,
            t0,
            t1,
            targets,
            fallback_sources,
            fallback,
        )
    }

    fn shutdown_all(&self) {
        let files: Vec<Arc<Shell>> = lock(&self.files).drain().map(|(_, s)| s).collect();
        for shell in files {
            shell.shutdown();
        }
        self.live.shutdown();
    }
}

#[tauri::command]
fn engine_info(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<&'static str, String> {
    Ok(hub.shell_for(window.label())?.engine_info())
}

#[tauri::command]
fn quit(app: tauri::AppHandle) {
    app.exit(0);
}

/// Event commands the page can send. Pick methods are the two the engine runs.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum EventCommand {
    NewEvent,
    LoadCatalogEvent {
        id: String,
    },
    PlacePick {
        nslc: Nslc,
        phase: Phase,
        time: f64,
    },
    MovePick {
        id: String,
        time: f64,
    },
    SetPhase {
        id: String,
        phase: Phase,
    },
    SetUncertainty {
        id: String,
        uncertainty: f64,
    },
    SetPolarity {
        id: String,
        polarity: Polarity,
    },
    SetWeight {
        id: String,
        weight: u8,
    },
    DeletePick {
        id: String,
    },
    AssociatePick {
        id: String,
    },
    UnassociatePick {
        id: String,
    },
    SelectEvent {
        id: String,
    },
    RemoveEvent {
        id: String,
        keep_picks: bool,
    },
    ClearWorkspace,
    Undo,
    Redo,
    AutoPick {
        method: String,
        channels: Vec<Nslc>,
        t0: f64,
        t1: f64,
    },
    Locate {
        model: String,
        station_terms: bool,
    },
    ComputeMagnitudes,
    CancelJob,
    BuildTables3d,
    RefreshCatalog,
    SaveEvent,
    OpenEvent {
        path: String,
    },
    ExportEvent {
        format: ExportFormat,
    },
    ListSavedEvents,
    OpenAutoEvent {
        id: String,
    },
}

fn to_engine(cmd: EventCommand) -> Result<EngineCommand, String> {
    let command = match cmd {
        EventCommand::NewEvent => EngineCommand::NewEvent,
        EventCommand::LoadCatalogEvent { id } => EngineCommand::LoadCatalogEvent { id },
        EventCommand::PlacePick { nslc, phase, time } => {
            EngineCommand::PlacePick { nslc, phase, time }
        }
        EventCommand::MovePick { id, time } => EngineCommand::MovePick { id, time },
        EventCommand::SetPhase { id, phase } => EngineCommand::SetPhase { id, phase },
        EventCommand::SetUncertainty { id, uncertainty } => {
            EngineCommand::SetUncertainty { id, uncertainty }
        }
        EventCommand::SetPolarity { id, polarity } => EngineCommand::SetPolarity { id, polarity },
        EventCommand::SetWeight { id, weight } => EngineCommand::SetWeight { id, weight },
        EventCommand::DeletePick { id } => EngineCommand::DeletePick { id },
        EventCommand::AssociatePick { id } => EngineCommand::AssociatePick { id },
        EventCommand::UnassociatePick { id } => EngineCommand::UnassociatePick { id },
        EventCommand::SelectEvent { id } => EngineCommand::SelectEvent { id },
        EventCommand::RemoveEvent { id, keep_picks } => {
            EngineCommand::RemoveEvent { id, keep_picks }
        }
        EventCommand::ClearWorkspace => EngineCommand::ClearWorkspace,
        EventCommand::Undo => EngineCommand::Undo,
        EventCommand::Redo => EngineCommand::Redo,
        EventCommand::AutoPick {
            method,
            channels,
            t0,
            t1,
        } => {
            let method = match method.as_str() {
                "phasenet" => PickMethod::PhaseNet,
                "sta_lta" => PickMethod::StaLta,
                _ => return Err(format!("unknown pick method {method}")),
            };
            EngineCommand::AutoPick {
                method,
                channels,
                t0,
                t1,
            }
        }
        EventCommand::Locate {
            model,
            station_terms,
        } => EngineCommand::Locate {
            model,
            station_terms,
        },
        EventCommand::ComputeMagnitudes => EngineCommand::ComputeMagnitudes,
        EventCommand::CancelJob => EngineCommand::CancelJob,
        EventCommand::BuildTables3d => EngineCommand::BuildTables3d,
        EventCommand::RefreshCatalog => EngineCommand::RefreshCatalog,
        EventCommand::SaveEvent => EngineCommand::SaveEvent,
        EventCommand::OpenEvent { path } => EngineCommand::OpenEvent { path },
        EventCommand::ExportEvent { format } => EngineCommand::ExportEvent { format },
        EventCommand::ListSavedEvents => EngineCommand::ListSavedEvents,
        EventCommand::OpenAutoEvent { id } => EngineCommand::OpenAutoEvent { id },
    };
    Ok(command)
}

/// Auto monitor commands (`MonitorCommand` in `src/engine/client.ts`).
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
pub(crate) enum MonitorCommand {
    #[serde(rename = "monitor_start")]
    Start,
    #[serde(rename = "monitor_stop")]
    Stop,
    #[serde(rename = "monitor_configure")]
    Configure(MonitorSettings),
    #[serde(rename = "monitor_replay")]
    Replay { t0: f64, t1: f64, speed: f64 },
    #[serde(rename = "monitor_delete")]
    Delete { id: String },
}

/// Checks the arguments the engine would refuse, so the page gets the error.
fn monitor_to_engine(cmd: MonitorCommand, allow_replay: bool) -> Result<EngineCommand, String> {
    Ok(match cmd {
        MonitorCommand::Start => EngineCommand::MonitorStart,
        MonitorCommand::Stop => EngineCommand::MonitorStop,
        MonitorCommand::Configure(settings) => {
            settings.validate()?;
            EngineCommand::MonitorConfigure(settings)
        }
        MonitorCommand::Replay { .. } if !allow_replay => {
            return Err("monitor_replay is only available from the bridge and the harness".into());
        }
        MonitorCommand::Replay { t0, t1, speed } => {
            validate_replay(t0, t1, speed)?;
            EngineCommand::MonitorReplay { t0, t1, speed }
        }
        MonitorCommand::Delete { id } => {
            let id = id.trim().to_string();
            if id.is_empty() {
                return Err("monitor_delete requires a non-empty event id".into());
            }
            EngineCommand::MonitorDeleteAutoEvent { id }
        }
    })
}

fn open_in_file_manager(dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(dir);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("explorer");
        c.arg(dir);
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(dir);
        c
    };
    cmd.spawn()
        .map(|_| ())
        .map_err(|err| format!("open {}: {err}", dir.display()))
}

#[tauri::command]
fn monitor_command(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    cmd: MonitorCommand,
) -> Result<(), String> {
    hub.shell_for(window.label())?.monitor_command(cmd, false)
}

#[tauri::command]
fn play_alert_sound(audio: tauri::State<'_, audio::AudioEngine>, kind: Option<String>) {
    audio.play(audio::SoundKind::parse(kind.as_deref()));
}

#[tauri::command]
fn open_auto_events_dir(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<(), String> {
    hub.shell_for(window.label())?.open_auto_events_dir()
}

#[tauri::command]
fn open_saved_events_dir(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<(), String> {
    hub.shell_for(window.label())?.open_saved_events_dir()
}

#[tauri::command]
async fn render_report_png(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    theme: String,
    tz_offset_secs: i32,
) -> Result<String, String> {
    use base64::Engine as _;
    let shell = hub.shell_for(window.label())?;
    let png = tokio::task::spawn_blocking(move || shell.render_report_png(&theme, tz_offset_secs))
        .await
        .map_err(|err| format!("report task failed: {err}"))??;
    Ok(base64::engine::general_purpose::STANDARD.encode(png))
}

#[tauri::command]
async fn save_report_png(
    app: tauri::AppHandle,
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    theme: String,
    tz_offset_secs: i32,
    default_name: Option<String>,
) -> Result<Option<String>, String> {
    let shell = hub.shell_for(window.label())?;
    let png = tokio::task::spawn_blocking(move || shell.render_report_png(&theme, tz_offset_secs))
        .await
        .map_err(|err| format!("report task failed: {err}"))??;
    let file_name = default_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "quakeneko-report.png".into());
    let (tx, rx) = mpsc::channel::<Option<PathBuf>>();
    app.run_on_main_thread(move || {
        let picked = rfd::FileDialog::new()
            .set_title("Save Location Report Image")
            .add_filter("PNG Image", &["png"])
            .set_file_name(&file_name)
            .save_file();
        let _ = tx.send(picked);
    })
    .map_err(|err| err.to_string())?;
    let Some(path) = rx.recv().map_err(|err| err.to_string())? else {
        return Ok(None);
    };
    std::fs::write(&path, &png).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(Some(path.display().to_string()))
}

#[tauri::command]
async fn save_png_bytes(
    app: tauri::AppHandle,
    png_base64: String,
    default_name: Option<String>,
) -> Result<Option<String>, String> {
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD
        .decode(png_base64.trim())
        .map_err(|err| format!("invalid png base64: {err}"))?;
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("payload is not a valid PNG image".into());
    }
    let file_name = default_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "quakeneko-analysis.png".into());
    let (tx, rx) = mpsc::channel::<Option<PathBuf>>();
    app.run_on_main_thread(move || {
        let picked = rfd::FileDialog::new()
            .set_title("Save Analysis Image")
            .add_filter("PNG Image", &["png"])
            .set_file_name(&file_name)
            .save_file();
        let _ = tx.send(picked);
    })
    .map_err(|err| err.to_string())?;
    let Some(path) = rx.recv().map_err(|err| err.to_string())? else {
        return Ok(None);
    };
    std::fs::write(&path, &png).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(Some(path.display().to_string()))
}

#[tauri::command]
fn log_dir() -> Option<String> {
    logging::active_dir().map(|dir| dir.display().to_string())
}

#[tauri::command]
fn open_log_dir() -> Result<(), String> {
    let Some(dir) = logging::active_dir() else {
        return Err("log directory is not configured".into());
    };
    std::fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    open_in_file_manager(dir)
}

#[tauri::command]
fn log_entries() -> Vec<logging::LogEntry> {
    logging::recent_entries()
}

#[tauri::command]
fn log_clear() {
    logging::clear_recent();
}

#[tauri::command]
async fn open_log_window(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(existing) = app.get_webview_window("log") {
        let _ = existing.unminimize();
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }
    let url = WebviewUrl::App("index.html".into());
    let init_script = format!(
        "window.__QN_WINDOW_PARAMS__ = {};",
        json!({ "mode": "log" })
    );
    let title = format!(
        "QuakeNeko • {} — Log",
        version::label(env!("CARGO_PKG_VERSION"))
    );
    WebviewWindowBuilder::new(&app, "log", url)
        .title(&title)
        .inner_size(940.0, 560.0)
        .min_inner_size(480.0, 320.0)
        .resizable(true)
        .background_color(tauri::window::Color(10, 12, 14, 255))
        .initialization_script(&init_script)
        .build()
        .map_err(|err| err.to_string())?;
    Ok(())
}

#[tauri::command]
async fn open_manual_window(
    app: tauri::AppHandle,
    hub: tauri::State<'_, Arc<ShellHub>>,
    tab: Option<String>,
    t0: Option<f64>,
    t1: Option<f64>,
) -> Result<String, String> {
    let (label, _) = hub.create_manual_shell()?;
    let tab_val = tab.filter(|t| t == "file" || t == "history");
    let valid_range = match (t0, t1) {
        (Some(a), Some(b)) if a.is_finite() && b.is_finite() && b > a => Some((a, b)),
        _ => None,
    };
    let init_payload = json!({
        "mode": "manual",
        "tab": tab_val,
        "t0": valid_range.map(|(a, _)| a),
        "t1": valid_range.map(|(_, b)| b),
    });
    let init_script = format!("window.__QN_WINDOW_PARAMS__ = {init_payload};");
    // Use plain `index.html` without a query string so Windows WebView2 / embedded
    // asset resolution never treats `?mode=...` as part of the filename.
    let url = WebviewUrl::App("index.html".into());
    let title = format!(
        "QuakeNeko • {} — Manual",
        version::label(env!("CARGO_PKG_VERSION"))
    );
    let win = WebviewWindowBuilder::new(&app, &label, url)
        .title(&title)
        .inner_size(1200.0, 780.0)
        .min_inner_size(320.0, 220.0)
        .resizable(true)
        .background_color(tauri::window::Color(10, 12, 14, 255))
        .initialization_script(&init_script)
        .build()
        .map_err(|err| {
            hub.remove_file_shell(&label);
            err.to_string()
        })?;
    let hub_ref = Arc::clone(hub.inner());
    let close_label = label.clone();
    let app_for_close = app.clone();
    win.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            for heli_child in hub_ref.take_child_helicorders(&close_label) {
                if let Some(child) = app_for_close.get_webview_window(&heli_child) {
                    let _ = child.close();
                }
            }
            hub_ref.remove_file_shell(&close_label);
        }
    });
    Ok(label)
}

#[tauri::command]
async fn open_helicorder_window(
    app: tauri::AppHandle,
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    nslc: Option<String>,
) -> Result<String, String> {
    let (heli_label, owner) = hub.register_helicorder(window.label())?;
    let nslc_clean = nslc.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let source_kind = if owner == "main" { "live" } else { "manual" };
    let init_payload = json!({
        "mode": "helicorder",
        "nslc": nslc_clean,
        "source": source_kind,
        "viewportId": heli_label,
    });
    let init_script = format!("window.__QN_WINDOW_PARAMS__ = {init_payload};");
    let url = WebviewUrl::App("index.html".into());
    let title = format!(
        "QuakeNeko • {} — Helicorder",
        version::label(env!("CARGO_PKG_VERSION"))
    );
    let win = WebviewWindowBuilder::new(&app, &heli_label, url)
        .title(&title)
        .inner_size(1120.0, 680.0)
        .min_inner_size(600.0, 380.0)
        .resizable(true)
        .background_color(tauri::window::Color(10, 12, 14, 255))
        .initialization_script(&init_script)
        .build()
        .map_err(|err| {
            hub.unregister_helicorder(&heli_label);
            err.to_string()
        })?;
    let hub_ref = Arc::clone(hub.inner());
    let close_label = heli_label.clone();
    win.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            if let Ok(shell) = hub_ref.shell_for(&close_label) {
                shell.unsubscribe_window(&close_label);
                let _ = shell.remove_viewport(close_label.clone());
            }
            hub_ref.unregister_helicorder(&close_label);
        }
    });
    Ok(heli_label)
}

#[tauri::command]
async fn open_analysis_window(
    app: tauri::AppHandle,
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    nslc: String,
    t0: Option<f64>,
    t1: Option<f64>,
) -> Result<String, String> {
    let nslc_clean = nslc.trim().to_string();
    if nslc_clean.is_empty() {
        return Err("channel NSLC is required".into());
    }
    let (label, owner) = hub.register_analysis(window.label())?;
    let source_kind = if owner == "main" { "live" } else { "manual" };
    let init_payload = json!({
        "mode": "analysis",
        "nslc": nslc_clean,
        "t0": t0,
        "t1": t1,
        "source": source_kind,
    });
    let init_script = format!("window.__QN_WINDOW_PARAMS__ = {init_payload};");
    let url = WebviewUrl::App("index.html".into());
    let title = format!(
        "QuakeNeko • {} — {} Analysis",
        version::label(env!("CARGO_PKG_VERSION")),
        nslc_clean
    );
    let win = WebviewWindowBuilder::new(&app, &label, url)
        .title(&title)
        .inner_size(1280.0, 860.0)
        .min_inner_size(760.0, 520.0)
        .resizable(true)
        .background_color(tauri::window::Color(10, 12, 14, 255))
        .initialization_script(&init_script)
        .build()
        .map_err(|err| {
            hub.unregister_helicorder(&label);
            err.to_string()
        })?;
    let hub_ref = Arc::clone(hub.inner());
    let close_label = label.clone();
    win.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            hub_ref.unregister_helicorder(&close_label);
        }
    });
    Ok(label)
}

#[tauri::command]
async fn analyze_channel(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    nslc: String,
    t0: Option<f64>,
    t1: Option<f64>,
    calibration: Option<String>,
) -> Result<qn_engine::ChannelAnalysisReport, String> {
    let shell = hub.shell_for(window.label())?;
    let mode = match calibration.as_deref().unwrap_or("auto") {
        "gdms" => qn_engine::CalibrationMode::Gdms,
        _ => qn_engine::CalibrationMode::Auto,
    };
    tauri::async_runtime::spawn_blocking(move || shell.analyze_channel(nslc, t0, t1, mode))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn inspect_channel(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    nslc: String,
    t0: Option<f64>,
    t1: Option<f64>,
) -> Result<qn_engine::ChannelDetailsReport, String> {
    let shell = hub.shell_for(window.label())?;
    tauri::async_runtime::spawn_blocking(move || shell.inspect_channel(nslc, t0, t1))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
fn open_responses_dir(hub: tauri::State<'_, Arc<ShellHub>>) -> Result<(), String> {
    let dir = hub.responses_storage_dir()?;
    std::fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    open_in_file_manager(&dir)
}

#[tauri::command]
fn get_responses_summary(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    let mut summary = qn_engine::responses_summary();
    if summary.db_path.is_empty()
        && let Ok(db_path) = hub.responses_db_path()
    {
        if let Ok(init_summary) = qn_engine::init_responses_db(&db_path) {
            return Ok(init_summary);
        }
        summary.db_path = db_path.display().to_string();
    }
    Ok(summary)
}

#[tauri::command]
async fn import_response_files(
    hub: tauri::State<'_, Arc<ShellHub>>,
    paths: Vec<String>,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    let db_path = hub.responses_db_path()?;
    let srcs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    let summary = tauri::async_runtime::spawn_blocking(move || {
        qn_engine::import_response_paths(&db_path, &srcs)
    })
    .await
    .map_err(|err| err.to_string())??;
    hub.refresh_responses_all(false);
    Ok(summary)
}

#[tauri::command]
async fn pick_and_import_response_files(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<Option<qn_engine::ResponseInventorySummary>, String> {
    let db_path = hub.responses_db_path()?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let picked = rfd::FileDialog::new()
            .set_title("Import Response Files (RESP / SeisComP XML / StationXML)")
            .pick_files();
        let Some(paths) = picked else {
            return Ok(None);
        };
        if paths.is_empty() {
            return Ok(None);
        }
        qn_engine::import_response_paths(&db_path, &paths).map(Some)
    })
    .await
    .map_err(|err| err.to_string())??;
    if result.is_some() {
        hub.refresh_responses_all(false);
    }
    Ok(result)
}

#[tauri::command]
async fn pick_and_import_response_folders(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<Option<qn_engine::ResponseInventorySummary>, String> {
    let db_path = hub.responses_db_path()?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let picked = rfd::FileDialog::new()
            .set_title("Import Response Folders (RESP / SeisComP XML / StationXML)")
            .pick_folders();
        let Some(paths) = picked else {
            return Ok(None);
        };
        if paths.is_empty() {
            return Ok(None);
        }
        qn_engine::import_response_paths(&db_path, &paths).map(Some)
    })
    .await
    .map_err(|err| err.to_string())??;
    if result.is_some() {
        hub.refresh_responses_all(false);
    }
    Ok(result)
}

#[tauri::command]
async fn query_responses(
    hub: tauri::State<'_, Arc<ShellHub>>,
    filter: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<qn_engine::ResponseEpochEntry>, String> {
    let db_path = hub.responses_db_path()?;
    let q = filter.unwrap_or_default();
    let cap = limit.unwrap_or(100);
    tauri::async_runtime::spawn_blocking(move || {
        if qn_engine::responses_summary().db_path.is_empty() {
            let _ = qn_engine::init_responses_db(&db_path);
        }
        qn_engine::query_responses(&q, cap)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn delete_response_epoch(
    hub: tauri::State<'_, Arc<ShellHub>>,
    net: String,
    sta: String,
    loc: String,
    cha: String,
    start_ms: i64,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    let summary = tauri::async_runtime::spawn_blocking(move || {
        qn_engine::delete_response_epoch(&net, &sta, &loc, &cha, start_ms)
    })
    .await
    .map_err(|err| err.to_string())??;
    hub.refresh_responses_all(true);
    Ok(summary)
}

#[tauri::command]
async fn clear_responses(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    let summary = tauri::async_runtime::spawn_blocking(qn_engine::clear_responses)
        .await
        .map_err(|err| err.to_string())??;
    hub.refresh_responses_all(true);
    Ok(summary)
}

#[tauri::command]
async fn open_file_window(
    app: tauri::AppHandle,
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<String, String> {
    open_manual_window(app, hub, Some("file".into()), None, None).await
}

#[tauri::command]
async fn open_history_window(
    app: tauri::AppHandle,
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<String, String> {
    open_manual_window(app, hub, Some("history".into()), None, None).await
}

#[derive(Deserialize)]
struct HistoryTargetInput {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    protocol: SourceProtocol,
    endpoint: String,
    #[serde(default)]
    filter: String,
    #[serde(default)]
    channels: Vec<String>,
}

fn parse_history_targets(
    raw: Option<Vec<HistoryTargetInput>>,
) -> Result<Vec<HistoryFetchTarget>, String> {
    let Some(list) = raw else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(list.len());
    for item in list {
        let mut parsed = Vec::with_capacity(item.channels.len());
        for ch in item.channels {
            let n = Nslc::parse(&ch).ok_or_else(|| format!("invalid channel NSLC '{ch}'"))?;
            parsed.push(n);
        }
        out.push(HistoryFetchTarget {
            id: item.id,
            name: item.name,
            protocol: item.protocol,
            endpoint: item.endpoint,
            filter: item.filter,
            channels: parsed,
        });
    }
    Ok(out)
}

#[tauri::command]
async fn list_history_stations(
    sources: Vec<HistorySourceQuery>,
) -> Result<Vec<HistorySourceCatalog>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        engine_list_history_stations(&sources, Duration::from_secs(20))
    })
    .await
    .map_err(|err| err.to_string())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn probe_history_region(
    sources: Vec<HistorySourceQuery>,
    min_lat: f64,
    max_lat: f64,
    min_lon: f64,
    max_lon: f64,
    t0: f64,
    t1: f64,
) -> Result<Vec<HistorySourceCatalog>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        engine_probe_history_region(
            &sources,
            min_lat,
            max_lat,
            min_lon,
            max_lon,
            t0,
            t1,
            Duration::from_secs(20),
        )
    })
    .await
    .map_err(|err| err.to_string())
}

#[tauri::command]
async fn search_global_stations(
    query: String,
    limit: Option<usize>,
) -> Result<Vec<qn_net::GlobalStationEntry>, String> {
    let cap = limit.unwrap_or(60).clamp(1, 200);
    tauri::async_runtime::spawn_blocking(move || qn_net::search_global_stations(&query, cap))
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn query_global_stations_in_bounds(
    min_lat: f64,
    max_lat: f64,
    min_lon: f64,
    max_lon: f64,
    include_retired: Option<bool>,
    query: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<qn_net::GlobalStationEntry>, String> {
    let cap = limit.unwrap_or(600).clamp(1, 1500);
    let retired = include_retired.unwrap_or(false);
    let q = query.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        qn_net::query_global_stations_in_bounds(
            min_lat, max_lat, min_lon, max_lon, retired, &q, cap,
        )
    })
    .await
    .map_err(|err| err.to_string())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn fetch_history(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    t0: f64,
    t1: f64,
    fdsn_url: Option<String>,
    protocol: Option<SourceProtocol>,
    filter: Option<String>,
    targets: Option<Vec<HistoryTargetInput>>,
    fallbacks: Option<Vec<HistoryFallbackSource>>,
) -> Result<(), String> {
    let parsed_targets = parse_history_targets(targets)?;
    hub.fetch_history(
        window.label(),
        fdsn_url,
        protocol,
        filter,
        t0,
        t1,
        parsed_targets,
        fallbacks.unwrap_or_default(),
    )
}

#[tauri::command]
async fn pick_mseed_files(
    app: tauri::AppHandle,
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    append: Option<bool>,
) -> Result<usize, String> {
    let (tx, rx) = mpsc::channel::<Option<Vec<PathBuf>>>();
    app.run_on_main_thread(move || {
        // On macOS, `rfd` calls deprecated `NSOpenPanel.setAllowedFileTypes:` with every
        // filter extension flattened together, which can disable/gray out `.csv` or custom
        // seismological files (`.mseed`, `.sac`, etc.) when mixed with unregistered extensions.
        // Leave macOS unfiltered (same as `pick_and_import_response_files`), while keeping
        // convenient format filters on Windows and Linux.
        #[cfg(target_os = "macos")]
        let picked = rfd::FileDialog::new()
            .set_title("Open Seismic Waveform")
            .pick_files();
        #[cfg(not(target_os = "macos"))]
        let picked = rfd::FileDialog::new()
            .set_title("Open Seismic Waveform")
            .add_filter(
                "Seismic Waveforms",
                &[
                    "mseed", "miniseed", "seed", "ms", "mseed2", "mseed3", "sac", "saca", "sgy",
                    "segy", "su", "txt", "csv", "tsv", "asc", "ascii", "dat",
                ],
            )
            .add_filter("MiniSEED", &["mseed", "miniseed", "seed", "ms"])
            .add_filter("SAC", &["sac", "saca"])
            .add_filter("SEG-Y / SU", &["sgy", "segy", "su"])
            .add_filter(
                "ASCII / TXT / CSV",
                &["txt", "csv", "tsv", "asc", "ascii", "dat"],
            )
            .add_filter("All Files", &["*"])
            .pick_files();
        let _ = tx.send(picked);
    })
    .map_err(|err| err.to_string())?;
    let picked = tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten())
        .await
        .map_err(|err| err.to_string())?;
    let Some(paths) = picked else {
        return Ok(0);
    };
    if paths.is_empty() {
        return Ok(0);
    }
    hub.import_mseed_paths(window.label(), paths, append.unwrap_or(false))
}

#[tauri::command]
fn import_mseed_paths(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    paths: Vec<String>,
    append: Option<bool>,
) -> Result<usize, String> {
    let paths: Vec<PathBuf> = paths
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect();
    if paths.is_empty() {
        return Ok(0);
    }
    hub.import_mseed_paths(window.label(), paths, append.unwrap_or(false))
}

#[tauri::command]
fn event_command(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    cmd: EventCommand,
) -> Result<(), String> {
    hub.shell_for(window.label())?.event_command(cmd)
}

#[tauri::command]
fn set_viewport(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    spec: ViewportSpec,
) -> Result<(), String> {
    hub.shell_for(window.label())?.set_viewport(spec)
}

#[tauri::command]
fn set_helicorder(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    spec: HelicorderSpec,
) -> Result<(), String> {
    hub.shell_for(window.label())?.set_helicorder(spec)
}

#[tauri::command]
fn remove_viewport(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    id: String,
) -> Result<(), String> {
    hub.shell_for(window.label())?.remove_viewport(id)
}

#[tauri::command]
fn connect(window: tauri::Window, hub: tauri::State<'_, Arc<ShellHub>>) -> Result<(), String> {
    hub.shell_for(window.label())?.connect()
}

#[tauri::command]
fn connect_sources(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    sources: Vec<DataSourceConfig>,
    refresh: Option<bool>,
) -> Result<(), String> {
    hub.shell_for(window.label())?
        .connect_sources(sources, refresh.unwrap_or(false))
}

#[tauri::command]
fn refresh_source_fdsn(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    id: String,
) -> Result<(), String> {
    hub.shell_for(window.label())?.refresh_source_fdsn(id)
}

#[tauri::command]
fn search_available_streams(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<String>, String> {
    hub.shell_for(window.label())?
        .search_available_streams(query, limit.unwrap_or(60))
}

#[tauri::command]
async fn list_available_stations(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<Vec<qn_engine::AvailableServerStation>, String> {
    let shell = hub.shell_for(window.label())?;
    tauri::async_runtime::spawn_blocking(move || shell.list_available_stations())
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
fn subscribe_channels(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    nslcs: Vec<String>,
) -> Result<(), String> {
    hub.shell_for(window.label())?.subscribe_channels(nslcs)
}

#[tauri::command]
fn unsubscribe_channels(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    nslcs: Vec<String>,
) -> Result<(), String> {
    hub.shell_for(window.label())?.unsubscribe_channels(nslcs)
}

#[tauri::command]
async fn test_source(source: DataSourceConfig) -> Result<SourceTestResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        test_source_connection(&source, Duration::from_secs(12))
    })
    .await
    .map_err(|err| err.to_string())
}

#[tauri::command]
fn set_ntp_server(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    host: String,
) -> Result<(), String> {
    hub.shell_for(window.label())?.set_ntp_server(&host)
}

#[tauri::command]
fn disconnect(window: tauri::Window, hub: tauri::State<'_, Arc<ShellHub>>) -> Result<(), String> {
    hub.shell_for(window.label())?.disconnect()
}

#[tauri::command]
fn subscribe_frames(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    channel: Channel<InvokeResponseBody>,
) -> Result<(), String> {
    hub.shell_for(window.label())?
        .subscribe_frames(window.label(), channel)
}

#[tauri::command]
fn subscribe_events(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    channel: Channel<Value>,
) -> Result<(), String> {
    hub.shell_for(window.label())?
        .subscribe_events(window.label(), channel)
}

fn retained_notices(shell: &Shell) -> Vec<Value> {
    [
        lock(&shell.status_notice).clone(),
        lock(&shell.sources_notice).clone(),
        lock(&shell.stations_notice).clone(),
        lock(&shell.catalog_notice).clone(),
        lock(&shell.saved_notice).clone(),
        lock(&shell.monitor_notice).clone(),
        lock(&shell.auto_events_notice).clone(),
        lock(&shell.monitor_picks_notice).clone(),
        lock(&shell.monitor_circles_notice).clone(),
        lock(&shell.mseed_notice).clone(),
        lock(&shell.history_notice).clone(),
        lock(&shell.qc_notice).clone(),
        lock(&shell.problem_notice).clone(),
        lock(&shell.event_notice).clone(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Sends the latest notice again for a page that just subscribed. The lock must be
/// released first: `publish_notice` takes the same one, and a guard created in an
/// `if let` scrutinee would live for the whole block.
#[cfg_attr(not(any(feature = "bridge", test)), allow(dead_code))]
fn replay_last_notice(shell: &Shell) {
    let last = lock(&shell.last_notice).clone();
    if let Some(notice) = last {
        publish_notice(shell, notice);
    }
}

/// The engine starts before the page subscribes, so what it has already
/// announced is repeated to a client that has just attached.
#[cfg_attr(not(any(feature = "bridge", test)), allow(dead_code))]
fn replay_retained(shell: &Shell) {
    for notice in retained_notices(shell) {
        publish_notice(shell, notice);
    }
}

/// A bridge client attaches after stats notices have replaced the status.
/// The windowed page subscribes first, so this is not part of that replay.
#[cfg_attr(not(feature = "bridge"), allow(dead_code))]
fn replay_status(shell: &Shell) {
    let status = lock(&shell.status_notice).clone();
    let Some(status) = status else {
        return;
    };
    let last = lock(&shell.last_notice).clone();
    if last.as_ref() == Some(&status) {
        return;
    }
    publish_notice(shell, status);
}

#[tauri::command]
fn frame_drawn(app: tauri::AppHandle, window: tauri::Window, hub: tauri::State<'_, Arc<ShellHub>>) {
    if let Ok(shell) = hub.shell_for(window.label()) {
        shell.frame_drawn(Some(&app));
    }
}

fn shutdown_shell(app: &tauri::AppHandle) {
    log::info!("QuakeNeko shutting down");
    if let Some(store) = app.try_state::<window_state::WindowStateStore>() {
        store.flush_now();
    }
    if let Some(hub) = app.try_state::<Arc<ShellHub>>() {
        hub.shutdown_all();
    }
    logging::flush();
}

/// Platform log directory (`~/Library/Logs/<id>` on macOS, `%LOCALAPPDATA%\<id>\logs`
/// on Windows, `$XDG_DATA_HOME/<id>/logs` on Linux), with `QN_LOG_DIR` override.
/// Check modes write into a temporary directory so automated runs never pollute user logs.
fn resolve_log_dir(app: &tauri::App, mode: Mode) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("QN_LOG_DIR") {
        return Some(PathBuf::from(dir));
    }
    match mode {
        Mode::Normal | Mode::Manual => app.path().app_log_dir().ok().or_else(|| {
            app.path()
                .document_dir()
                .ok()
                .map(|dir| dir.join("QuakeNeko").join("logs"))
        }),
        Mode::Smoke | Mode::Realcheck(_) | Mode::Record | Mode::Eventcheck => {
            Some(std::env::temp_dir().join(format!("quakeneko-logs-{}", std::process::id())))
        }
    }
}

/// `Documents/QuakeNeko/events`. The check modes never write the user's folder:
/// they save into a temporary one, or `QN_EVENTS_DIR` when it is set.
fn events_dir(app: &tauri::App, mode: Mode) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("QN_EVENTS_DIR") {
        return Some(PathBuf::from(dir));
    }
    match mode {
        Mode::Normal | Mode::Manual => app
            .path()
            .document_dir()
            .ok()
            .map(|dir| dir.join("QuakeNeko").join("events")),
        Mode::Smoke | Mode::Realcheck(_) | Mode::Record | Mode::Eventcheck => {
            Some(std::env::temp_dir().join(format!("quakeneko-events-{}", std::process::id())))
        }
    }
}

/// A test-only setting for browser runs over the bridge (`--features bridge`
/// with `QN_BRIDGE` set): `QN_CATALOG_URL` points the catalogue at another
/// FDSN event service, `QN_NTP_SERVER` the clock at another NTP host. The
/// windowed app never reads them.
fn bridge_override(name: &str) -> Option<String> {
    if !cfg!(feature = "bridge") || std::env::var_os("QN_BRIDGE").is_none() {
        return None;
    }
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(feature = "bridge")]
    if std::env::var_os("QN_BRIDGE").is_some() {
        if let Some(dir) = std::env::var_os("QN_LOG_DIR") {
            let _ = logging::init(PathBuf::from(dir));
        } else if std::env::var_os("RUST_LOG").is_some() {
            let _ = env_logger::try_init();
        }
        if let Err(err) = bridge::run() {
            eprintln!("bridge: {err}");
            std::process::exit(1);
        }
        return;
    }

    let mode = mode_from_env();
    let (gpu_path, gpu_active) = gpu::init_startup(mode == Mode::Normal);
    if mode == Mode::Normal {
        awake::keep_awake();
    }
    let mut builder = tauri::Builder::default();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if mode == Mode::Normal {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            log::info!("single-instance: second launch detected, focusing main window");
            window::focus_main(app);
        }));
    }
    builder
        .manage(updater::UpdaterState::default())
        .manage(gpu::GpuState::new(gpu_path, gpu_active))
        .manage(window::BackgroundState::new(mode == Mode::Normal))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            if let Some(dir) = resolve_log_dir(app, mode) {
                if let Err(err) = logging::init(dir.clone()) {
                    eprintln!("logging: failed to open {}: {err}", dir.display());
                    if std::env::var_os("RUST_LOG").is_some() {
                        let _ = env_logger::try_init();
                    }
                } else {
                    logging::attach_app(app.handle().clone());
                    log::info!(
                        "QuakeNeko {} starting (mode={:?}, log_dir={}, os={}/{})",
                        version::label(env!("CARGO_PKG_VERSION")),
                        mode,
                        dir.display(),
                        std::env::consts::OS,
                        std::env::consts::ARCH
                    );
                    awake::log_state();
                    gpu::log_state();
                }
            } else if std::env::var_os("RUST_LOG").is_some() {
                let _ = env_logger::try_init();
            }
            if let Ok(res_dir) = app.path().resource_dir() {
                qn_engine::assets::register_resource_dir(res_dir);
            }
            let data_dir = app.path().app_cache_dir().ok();
            let app_data_dir = app.path().app_data_dir().ok();
            let events_dir = events_dir(app, mode);
            let live = Arc::new(
                Shell::start(mode, data_dir.clone(), events_dir.clone())
                    .map_err(std::io::Error::other)?,
            );
            spawn_forwarder(&live);
            if mode == Mode::Normal
                && let Some(cache_dir) = data_dir.clone()
            {
                let live_for_cat = Arc::clone(&live);
                let local_seed = [
                    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("../../../data")
                        .join(qn_net::GLOBAL_STATIONS_FILENAME),
                    std::path::PathBuf::from("data").join(qn_net::GLOBAL_STATIONS_FILENAME),
                    std::path::PathBuf::from("../../data").join(qn_net::GLOBAL_STATIONS_FILENAME),
                    std::path::PathBuf::from("../../../data")
                        .join(qn_net::GLOBAL_STATIONS_FILENAME),
                ]
                .into_iter()
                .find(|p| p.is_file());
                qn_net::spawn_global_catalog_loader(cache_dir, local_seed, move |_| {
                    let _ = live_for_cat.send(EngineCommand::ApplyGlobalCatalog);
                });
            }
            let resp_dir = app_data_dir.as_ref().or(data_dir.as_ref());
            if let Some(dir) = resp_dir {
                let db_path = dir.join(qn_engine::RESPONSES_DB_FILENAME);
                // One-time migration if a responses.db was created in the cache dir earlier.
                if !db_path.exists()
                    && let Some(cache_dir) = data_dir.as_ref()
                    && cache_dir != dir
                {
                    let legacy = cache_dir.join(qn_engine::RESPONSES_DB_FILENAME);
                    if legacy.is_file() {
                        let _ = std::fs::create_dir_all(dir);
                        let _ = std::fs::rename(&legacy, &db_path)
                            .or_else(|_| std::fs::copy(&legacy, &db_path).map(|_| ()));
                    }
                }
                if let Err(err) = qn_engine::init_responses_db(&db_path) {
                    log::warn!(
                        "responses: failed to open sqlite store {}: {err}",
                        db_path.display()
                    );
                }
            }
            app.manage(Arc::new(ShellHub::new(
                live,
                data_dir,
                app_data_dir,
                events_dir,
            )));
            app.manage(audio::AudioEngine::new());
            let win_state = window_state::WindowStateStore::new(app.handle(), mode == Mode::Normal);
            let app_title = format!("QuakeNeko • {}", version::label(env!("CARGO_PKG_VERSION")));
            if let Some(main_win) = app.get_webview_window("main") {
                let _ = main_win.set_title(&app_title);
                win_state.restore(&main_win);
            }
            app.manage(win_state);
            // A window can only start hidden when there is a tray to bring it back.
            let mut tray_ready = false;
            if mode == Mode::Normal {
                let header = MenuItem::with_id(app, "version", &app_title, false, None::<&str>)?;
                let sep = PredefinedMenuItem::separator(app)?;
                let show = MenuItem::with_id(app, "show", "顯示視窗", true, None::<&str>)?;
                let restart = MenuItem::with_id(app, "restart", "重新啟動", true, None::<&str>)?;
                let quit_item = MenuItem::with_id(app, "quit", "結束程式", true, None::<&str>)?;
                let tray_menu =
                    Menu::with_items(app, &[&header, &sep, &show, &restart, &quit_item])?;
                let mut builder = TrayIconBuilder::new()
                    .tooltip(&app_title)
                    .menu(&tray_menu)
                    .show_menu_on_left_click(false)
                    .on_menu_event(|app, event| match event.id().as_ref() {
                        "show" => {
                            log::info!("tray: show main window");
                            window::focus_main(app);
                        }
                        "restart" => {
                            log::info!("tray: restart");
                            updater::mark_restart_hidden(app);
                            app.restart();
                        }
                        "quit" => {
                            log::info!("tray: quit");
                            app.exit(0);
                        }
                        _ => {}
                    })
                    .on_tray_icon_event(|tray, event| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                            && let Some(w) = tray.app_handle().get_webview_window("main")
                        {
                            if w.is_visible().unwrap_or(false) {
                                log::info!("tray: hide main window");
                                window::hide_main(tray.app_handle());
                            } else {
                                log::info!("tray: focus main window");
                                window::focus_main(tray.app_handle());
                            }
                        }
                    });
                if let Some(icon) = app.default_window_icon().cloned() {
                    builder = builder.icon(icon);
                }
                match builder.build(app) {
                    Ok(_) => tray_ready = true,
                    Err(err) => log::warn!("tray: failed to build system tray icon: {err}"),
                }
            }
            // A restart taken with the window in the tray (tray menu, or an
            // update) comes back in the tray, through the install at launch too.
            let start_hidden = tray_ready && updater::restart_hidden(app.handle());
            let reveal = move |app: &tauri::AppHandle| {
                updater::clear_restart_hidden(app);
                if start_hidden {
                    log::info!("window: restarted from the tray -> staying hidden");
                    window::hide_main(app);
                } else if let Some(main_win) = app.get_webview_window("main") {
                    let _ = main_win.show();
                    let _ = main_win.set_focus();
                }
            };
            updater::start(app.handle(), mode == Mode::Normal, reveal);
            match mode {
                Mode::Smoke => arm_smoke_timeout(app),
                Mode::Realcheck(seconds) => arm_realcheck(app, seconds),
                Mode::Record => arm_record(app),
                Mode::Eventcheck => arm_eventcheck(app),
                Mode::Normal | Mode::Manual => {}
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            let app = window.app_handle();
            if let Some(store) = app.try_state::<window_state::WindowStateStore>()
                && let Some(win) = app.get_webview_window(window.label())
            {
                store.on_event(&win, event);
            }
            if window.label() == "main"
                && let WindowEvent::CloseRequested { api, .. } = event
                && app
                    .try_state::<window::BackgroundState>()
                    .is_some_and(|bg| bg.is_enabled())
            {
                log::info!("window: main closed -> hiding to tray (background monitoring)");
                api.prevent_close();
                window::hide_main(app);
            }
        })
        .invoke_handler(tauri::generate_handler![
            engine_info,
            frontend_log,
            quit,
            set_viewport,
            set_helicorder,
            event_command,
            remove_viewport,
            connect,
            connect_sources,
            refresh_source_fdsn,
            search_available_streams,
            list_available_stations,
            subscribe_channels,
            unsubscribe_channels,
            test_source,
            disconnect,
            set_ntp_server,
            subscribe_frames,
            subscribe_events,
            frame_drawn,
            monitor_command,
            play_alert_sound,
            open_auto_events_dir,
            open_saved_events_dir,
            render_report_png,
            save_report_png,
            save_png_bytes,
            log_dir,
            open_log_dir,
            log_entries,
            log_clear,
            open_log_window,
            open_helicorder_window,
            open_analysis_window,
            analyze_channel,
            inspect_channel,
            open_responses_dir,
            get_responses_summary,
            import_response_files,
            pick_and_import_response_files,
            pick_and_import_response_folders,
            query_responses,
            delete_response_epoch,
            clear_responses,
            open_manual_window,
            open_file_window,
            open_history_window,
            list_history_stations,
            probe_history_region,
            search_global_stations,
            query_global_stations_in_bounds,
            fetch_history,
            pick_mseed_files,
            import_mseed_paths,
            window::window_focus,
            window::window_hide,
            window::window_request_attention,
            window::set_background_run,
            gpu::get_hardware_acceleration,
            gpu::set_hardware_acceleration,
            gpu::restart_app,
            updater::update_pending,
            updater::update_check,
            updater::update_restart
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| match event {
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => {
                log::info!("app: Dock reopen -> focusing main window");
                window::focus_main(app);
            }
            RunEvent::Exit => {
                // Leaving must never wait on the network: network threads may sit in a
                // blocking read for a long time, so the process ends regardless.
                thread::spawn(|| {
                    thread::sleep(EXIT_GRACE);
                    std::process::exit(EXIT_CODE.load(Ordering::SeqCst));
                });
                shutdown_shell(app);
            }
            _ => {}
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_engine::{
        AutoEventItem, AutoMagnitude, AutoOrigin, CatalogItem, CatalogView, EventSession,
        EventStatus, MonitorState, MonitorView, ReplayView, RowUpdate, SavedEvent, SavedEventsView,
    };
    use std::io::ErrorKind;
    use std::net::UdpSocket;
    use std::sync::mpsc;

    /// Local SNTP responder. Replies echo the client's transmit timestamp, so
    /// the offset stays near zero and the test never leaves the machine.
    struct NtpProbe {
        addr: String,
        stop: Arc<AtomicBool>,
        join: Option<JoinHandle<()>>,
    }

    impl NtpProbe {
        fn spawn() -> Self {
            let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
            sock.set_nonblocking(true).unwrap();
            let addr = sock.local_addr().unwrap().to_string();
            let stop = Arc::new(AtomicBool::new(false));
            let stop2 = Arc::clone(&stop);
            let join = thread::spawn(move || {
                let mut buf = [0u8; 128];
                while !stop2.load(Ordering::SeqCst) {
                    match sock.recv_from(&mut buf) {
                        Ok((n, src)) => {
                            if n >= 48 {
                                let mut packet = [0u8; 48];
                                packet[0] = 0x24;
                                packet[1] = 1;
                                packet[12..16].copy_from_slice(b"LOCL");
                                packet[24..32].copy_from_slice(&buf[40..48]);
                                packet[32..40].copy_from_slice(&buf[40..48]);
                                packet[40..48].copy_from_slice(&buf[40..48]);
                                let _ = sock.send_to(&packet, src);
                            }
                        }
                        Err(e)
                            if e.kind() == ErrorKind::WouldBlock
                                || e.kind() == ErrorKind::TimedOut =>
                        {
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(e) if e.kind() == ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
            });
            Self {
                addr,
                stop,
                join: Some(join),
            }
        }
    }

    impl Drop for NtpProbe {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(thread) = self.join.take() {
                let _ = thread.join();
            }
        }
    }

    /// A shell that does not open SeedLink. The catalogue points at a closed
    /// port so the actor's first fetch stays on the machine.
    fn shell_with(mode: Mode, handle: Option<NetClockHandle>) -> Shell {
        let clock: Arc<dyn EngineClock> = match &handle {
            Some(handle) => handle.clock.clone(),
            None => NetClock::system(),
        };
        let engine = Engine::spawn(
            EngineConfig {
                catalog_url: Some("http://127.0.0.1:1".into()),
                ..EngineConfig::default()
            },
            clock,
        );
        Shell {
            engine,
            clock: Mutex::new(handle),
            frames: Mutex::new(HashMap::new()),
            notices: Mutex::new(HashMap::new()),
            output: Mutex::new(None),
            last_frame: Mutex::new(Vec::new()),
            last_heli_frames: Mutex::new(HashMap::new()),
            frames_by_id: Mutex::new(HashMap::new()),
            last_notice: Mutex::new(None),
            event_notice: Mutex::new(None),
            stations_notice: Mutex::new(None),
            problem_notice: Mutex::new(None),
            status_notice: Mutex::new(None),
            sources_notice: Mutex::new(None),
            catalog_notice: Mutex::new(None),
            saved_notice: Mutex::new(None),
            monitor_notice: Mutex::new(None),
            auto_events_notice: Mutex::new(None),
            monitor_picks_notice: Mutex::new(None),
            monitor_circles_notice: Mutex::new(None),
            mseed_notice: Mutex::new(None),
            history_notice: Mutex::new(None),
            qc_notice: Mutex::new(None),
            received: AtomicU64::new(0),
            drawn: AtomicU64::new(0),
            forwarder: Mutex::new(None),
            events_dir: None,
            mode,
            stop: Arc::new(AtomicBool::new(false)),
        }
    }

    #[test]
    fn replaying_the_last_notice_does_not_deadlock() {
        let shell = Arc::new(Shell::start(Mode::Smoke, None, None).expect("shell starts"));
        *lock(&shell.last_notice) = Some(serde_json::json!({ "type": "status" }));
        let (done, finished) = mpsc::channel();
        let worker = Arc::clone(&shell);
        thread::spawn(move || {
            replay_last_notice(&worker);
            let _sent = done.send(());
        });
        assert!(
            finished.recv_timeout(Duration::from_secs(5)).is_ok(),
            "replaying the last notice deadlocked on its own mutex"
        );
        shell.shutdown();
    }

    fn command(value: Value) -> EngineCommand {
        let parsed: EventCommand = serde_json::from_value(value).expect("command json");
        to_engine(parsed).expect("known command")
    }

    #[test]
    fn event_commands_deserialize_and_map() {
        let nslc = || json!({"net": "TW", "sta": "NACB", "loc": "", "cha": "BHZ"});
        let channel = Nslc::new("TW", "NACB", "", "BHZ");
        assert_eq!(
            command(json!({"type": "new_event"})),
            EngineCommand::NewEvent
        );
        assert_eq!(
            command(json!({"type": "load_catalog_event", "id": "us1000"})),
            EngineCommand::LoadCatalogEvent {
                id: "us1000".into()
            }
        );
        assert_eq!(
            command(json!({"type": "place_pick", "nslc": nslc(), "phase": "P", "time": 12.5})),
            EngineCommand::PlacePick {
                nslc: channel.clone(),
                phase: Phase::P,
                time: 12.5,
            }
        );
        let id = || "p7".to_string();
        assert_eq!(
            command(json!({"type": "move_pick", "id": "p7", "time": 18.0})),
            EngineCommand::MovePick {
                id: id(),
                time: 18.0,
            }
        );
        assert_eq!(
            command(json!({"type": "set_phase", "id": "p7", "phase": "S"})),
            EngineCommand::SetPhase {
                id: id(),
                phase: Phase::S,
            }
        );
        assert_eq!(
            command(json!({"type": "set_uncertainty", "id": "p7", "uncertainty": 0.2})),
            EngineCommand::SetUncertainty {
                id: id(),
                uncertainty: 0.2,
            }
        );
        assert_eq!(
            command(json!({"type": "set_polarity", "id": "p7", "polarity": "Up"})),
            EngineCommand::SetPolarity {
                id: id(),
                polarity: Polarity::Up,
            }
        );
        assert_eq!(
            command(json!({"type": "set_weight", "id": "p7", "weight": 3})),
            EngineCommand::SetWeight {
                id: id(),
                weight: 3,
            }
        );
        assert_eq!(
            command(json!({"type": "delete_pick", "id": "p7"})),
            EngineCommand::DeletePick { id: id() }
        );
        assert_eq!(
            command(json!({"type": "associate_pick", "id": "p7"})),
            EngineCommand::AssociatePick { id: id() }
        );
        assert_eq!(
            command(json!({"type": "unassociate_pick", "id": "p7"})),
            EngineCommand::UnassociatePick { id: id() }
        );
        assert_eq!(
            command(json!({"type": "select_event", "id": "e2"})),
            EngineCommand::SelectEvent { id: "e2".into() }
        );
        assert_eq!(
            command(json!({"type": "remove_event", "id": "e2", "keep_picks": true})),
            EngineCommand::RemoveEvent {
                id: "e2".into(),
                keep_picks: true,
            }
        );
        assert_eq!(
            command(json!({"type": "clear_workspace"})),
            EngineCommand::ClearWorkspace
        );
        // The old channel-keyed form is refused.
        assert!(
            serde_json::from_value::<EventCommand>(
                json!({"type": "delete_pick", "nslc": nslc(), "phase": "P"})
            )
            .is_err()
        );
        assert_eq!(command(json!({"type": "undo"})), EngineCommand::Undo);
        assert_eq!(command(json!({"type": "redo"})), EngineCommand::Redo);
        assert_eq!(
            command(json!({
                "type": "auto_pick",
                "method": "phasenet",
                "channels": [nslc()],
                "t0": 10.0,
                "t1": 20.0
            })),
            EngineCommand::AutoPick {
                method: PickMethod::PhaseNet,
                channels: vec![channel.clone()],
                t0: 10.0,
                t1: 20.0,
            }
        );
        assert_eq!(
            command(json!({
                "type": "auto_pick",
                "method": "sta_lta",
                "channels": [],
                "t0": 1.0,
                "t1": 2.0
            })),
            EngineCommand::AutoPick {
                method: PickMethod::StaLta,
                channels: Vec::new(),
                t0: 1.0,
                t1: 2.0,
            }
        );
        let unknown: EventCommand = serde_json::from_value(json!({
            "type": "auto_pick",
            "method": "aic",
            "channels": [],
            "t0": 1.0,
            "t1": 2.0
        }))
        .unwrap();
        let err = to_engine(unknown).unwrap_err();
        assert!(err.contains("aic"), "{err}");
        assert_eq!(
            command(json!({"type": "locate", "model": "tw_h14", "station_terms": true})),
            EngineCommand::Locate {
                model: "tw_h14".into(),
                station_terms: true,
            }
        );
        assert_eq!(
            command(json!({"type": "compute_magnitudes"})),
            EngineCommand::ComputeMagnitudes
        );
        assert_eq!(
            command(json!({"type": "cancel_job"})),
            EngineCommand::CancelJob
        );
        assert_eq!(
            command(json!({"type": "build_tables3d"})),
            EngineCommand::BuildTables3d
        );
        assert_eq!(
            command(json!({"type": "refresh_catalog"})),
            EngineCommand::RefreshCatalog
        );
        assert_eq!(
            command(json!({"type": "save_event"})),
            EngineCommand::SaveEvent
        );
        assert_eq!(
            command(json!({"type": "open_event", "path": "20261108T135000Z_a.json"})),
            EngineCommand::OpenEvent {
                path: "20261108T135000Z_a.json".into()
            }
        );
        for (name, format) in [
            ("hypo71", ExportFormat::Hypo71),
            ("quakeml", ExportFormat::Quakeml),
            ("json", ExportFormat::Json),
        ] {
            assert_eq!(
                command(json!({"type": "export_event", "format": name})),
                EngineCommand::ExportEvent { format }
            );
        }
        assert!(
            serde_json::from_value::<EventCommand>(
                json!({"type": "export_event", "format": "csv"})
            )
            .is_err()
        );
        assert_eq!(
            command(json!({"type": "list_saved_events"})),
            EngineCommand::ListSavedEvents
        );
        for old in ["analyze_window", "close_event", "analyze_catalog_event"] {
            assert!(
                serde_json::from_value::<EventCommand>(json!({"type": old})).is_err(),
                "{old}"
            );
        }
    }

    fn monitor(value: Value, allow_replay: bool) -> Result<EngineCommand, String> {
        let parsed: MonitorCommand =
            serde_json::from_value(value).map_err(|err| err.to_string())?;
        monitor_to_engine(parsed, allow_replay)
    }

    #[test]
    fn monitor_commands_deserialize_and_map() {
        assert_eq!(
            monitor(json!({"type": "monitor_start"}), false),
            Ok(EngineCommand::MonitorStart)
        );
        assert_eq!(
            monitor(json!({"type": "monitor_stop"}), false),
            Ok(EngineCommand::MonitorStop)
        );
        let settings = json!({
            "type": "monitor_configure",
            "step_s": 10,
            "window_s": 300,
            "notify_magnitude": 2.5,
            "sound": true,
            "autostart": false,
            "exclude": ["TW.KMNB"],
        });
        assert_eq!(
            monitor(settings.clone(), false),
            Ok(EngineCommand::MonitorConfigure(MonitorSettings {
                step_s: 10.0,
                window_s: 300.0,
                notify_magnitude: 2.5,
                sound: true,
                popup: true,
                autostart: false,
                exclude: vec!["TW.KMNB".into()],
            }))
        );
        // Every field is required, and bad values are refused before the engine.
        let mut partial = settings.clone();
        partial.as_object_mut().unwrap().remove("exclude");
        assert!(monitor(partial, false).is_err());
        let mut bad = settings;
        bad["step_s"] = json!(0);
        assert!(monitor(bad, false).unwrap_err().contains("step_s"));
        // Replays are for the bridge and the harness.
        let replay = json!({"type": "monitor_replay", "t0": 100.0, "t1": 760.0, "speed": 20});
        let refused = monitor(replay.clone(), false).unwrap_err();
        assert!(refused.contains("monitor_replay"), "{refused}");
        assert_eq!(
            monitor(replay, true),
            Ok(EngineCommand::MonitorReplay {
                t0: 100.0,
                t1: 760.0,
                speed: 20.0
            })
        );
        assert!(
            monitor(
                json!({"type": "monitor_replay", "t0": 760.0, "t1": 100.0, "speed": 20}),
                true
            )
            .is_err()
        );
        assert!(monitor(json!({"type": "monitor_pause"}), true).is_err());
        assert_eq!(
            monitor(
                json!({"type": "monitor_delete", "id": "20260928182045.10"}),
                false
            ),
            Ok(EngineCommand::MonitorDeleteAutoEvent {
                id: "20260928182045.10".into()
            })
        );
        assert!(monitor(json!({"type": "monitor_delete", "id": "  "}), false).is_err());
        // The event command that opens an automatic event.
        assert_eq!(
            command(json!({"type": "open_auto_event", "id": "20260928182045.10"})),
            EngineCommand::OpenAutoEvent {
                id: "20260928182045.10".into()
            }
        );
    }

    fn auto_item() -> AutoEventItem {
        AutoEventItem {
            id: "20260928182045.10".into(),
            status: EventStatus::Final,
            revision: 5,
            created_at: 1_790_619_660.0,
            updated_at: 1_790_619_720.0,
            origin: AutoOrigin {
                time: 1_790_619_645.1,
                lat: 23.74,
                lon: 121.81,
                depth_km: f64::NAN,
                rms: None,
                quality: Some("B".into()),
            },
            magnitude: Some(AutoMagnitude {
                value: 5.1,
                mag_type: "ML".into(),
            }),
            picks: 34,
            stations: 23,
            place: None,
            path: Some("/tmp/events/auto/a.json".into()),
        }
    }

    #[test]
    fn monitor_notices_have_the_client_shapes() {
        let shell = Shell::start(Mode::Smoke, None, None).expect("shell starts");
        let view = MonitorView {
            state: MonitorState::NoData,
            busy: false,
            stations_live: 3,
            stations_total: 70,
            last_cycle_at: Some(10.0),
            cycle_ms: Some(250.0),
            lag_s: Some(12.5),
            picks_10m: 4,
            events_today: 1,
            error: None,
            replay: Some(ReplayView {
                t0: 1.0,
                t1: 2.0,
                now: 1.5,
            }),
        };
        let notice = notice_json(&shell, &EngineEvent::Monitor(view)).expect("monitor notice");
        assert_eq!(notice["type"], "monitor");
        let m = &notice["monitor"];
        assert_eq!(m["state"], "no_data");
        assert_eq!(m["busy"], false);
        assert_eq!(m["stations_live"], 3);
        assert_eq!(m["stations_total"], 70);
        assert_eq!(m["last_cycle_at"], 10.0);
        assert_eq!(m["cycle_ms"], 250.0);
        assert_eq!(m["lag_s"], 12.5);
        assert_eq!(m["picks_10m"], 4);
        assert_eq!(m["events_today"], 1);
        assert!(m["error"].is_null());
        assert_eq!(m["replay"], json!({"t0": 1.0, "t1": 2.0, "now": 1.5}));
        assert_eq!(m.as_object().unwrap().len(), 11);
        publish_notice(&shell, notice.clone());
        assert_eq!(lock(&shell.monitor_notice).as_ref(), Some(&notice));

        let list = notice_json(&shell, &EngineEvent::AutoEvents(vec![auto_item()]))
            .expect("auto events notice");
        assert_eq!(list["type"], "auto_events");
        let item = &list["items"][0];
        assert_eq!(item["id"], "20260928182045.10");
        assert_eq!(item["status"], "final");
        assert_eq!(item["revision"], 5);
        assert_eq!(item["origin"]["quality"], "B");
        assert!(item["origin"]["depth_km"].is_null(), "NaN arrives as null");
        assert!(item["origin"]["rms"].is_null());
        assert_eq!(item["magnitude"], json!({"value": 5.1, "type": "ML"}));
        assert_eq!(item["picks"], 34);
        assert_eq!(item["stations"], 23);
        assert!(item["place"].is_null());
        assert_eq!(item["path"], "/tmp/events/auto/a.json");
        assert_eq!(item.as_object().unwrap().len(), 11);
        assert!(!list.to_string().contains("NaN"));
        publish_notice(&shell, list.clone());
        assert_eq!(lock(&shell.auto_events_notice).as_ref(), Some(&list));

        // An alert goes out once and is never replayed to a late subscriber.
        let alert =
            notice_json(&shell, &EngineEvent::MonitorAlert(auto_item())).expect("alert notice");
        assert_eq!(alert["type"], "monitor_alert");
        assert_eq!(alert["event"], list["items"][0]);
        publish_notice(&shell, alert);
        assert_eq!(lock(&shell.last_notice).as_ref(), Some(&list));

        // Live scan read-heads serialize cleanly and are transient (not retained).
        let scan = notice_json(
            &shell,
            &EngineEvent::MonitorScan(Some(qn_engine::MonitorScanView {
                t0: 100.0,
                t1: 200.0,
                rows: vec![qn_engine::ProgressRow {
                    station: "TW.YULB".into(),
                    state: qn_engine::RowState::Running,
                    t: Some(150.0),
                    error: None,
                }],
            })),
        )
        .expect("scan notice");
        assert_eq!(scan["type"], "monitor_scan");
        assert_eq!(scan["scan"]["t0"], 100.0);
        assert_eq!(scan["scan"]["rows"][0]["station"], "TW.YULB");
        assert_eq!(scan["scan"]["rows"][0]["t"], 150.0);
        let cleared = notice_json(&shell, &EngineEvent::MonitorScan(None)).expect("scan clear");
        assert_eq!(cleared["type"], "monitor_scan");
        assert!(cleared["scan"].is_null());

        // Auto-monitor P/S picks serialize cleanly and are retained for late subscribers.
        let picks = notice_json(
            &shell,
            &EngineEvent::MonitorPicks(vec![qn_engine::MonitorPickItem {
                id: "auto|TW.YULB..BHZ|P|150.000".into(),
                nslc: "TW.YULB..BHZ".into(),
                phase: "P".into(),
                time: 150.0,
                probability: Some(0.92),
                method: "PhaseNet".into(),
                auto_id: Some("20261213055907".into()),
            }]),
        )
        .expect("picks notice");
        assert_eq!(picks["type"], "monitor_picks");
        assert_eq!(picks["picks"][0]["phase"], "P");
        assert_eq!(picks["picks"][0]["auto_id"], "20261213055907");
        publish_notice(&shell, picks.clone());
        assert_eq!(lock(&shell.monitor_picks_notice).as_ref(), Some(&picks));

        // gdms-eq arrival location circles serialize cleanly and are retained.
        let circles = notice_json(
            &shell,
            &EngineEvent::MonitorCircles(Some(qn_engine::MonitorCirclesView {
                event_id: "20261213055907".into(),
                lat: 23.74,
                lon: 121.81,
                depth_km: 16.9,
                erh_km: Some(0.7),
                circles: vec![qn_engine::ArrivalCircleItem {
                    station: "TW.YULB".into(),
                    lat: 23.39,
                    lon: 121.30,
                    phase: "P".into(),
                    distance_km: 64.0,
                    residual: Some(0.12),
                    radius_km: 64.7,
                }],
                magnitude_stations: vec!["TW.YULB".into()],
            })),
        )
        .expect("circles notice");
        assert_eq!(circles["type"], "monitor_circles");
        assert_eq!(circles["circles"]["event_id"], "20261213055907");
        assert_eq!(
            circles["circles"]["magnitude_stations"],
            serde_json::json!(["TW.YULB"])
        );
        assert_eq!(circles["circles"]["circles"][0]["radius_km"], 64.7);
        publish_notice(&shell, circles.clone());
        assert_eq!(lock(&shell.monitor_circles_notice).as_ref(), Some(&circles));
        shell.shutdown();
    }

    #[test]
    fn saved_events_notice_is_retained_and_replayed() {
        let shell = Shell::start(Mode::Smoke, None, None).expect("shell starts");
        let notice = notice_json(
            &shell,
            &EngineEvent::SavedEvents(SavedEventsView {
                dir: "/tmp/events".into(),
                items: vec![SavedEvent {
                    path: "20261108T135000Z_a.json".into(),
                    name: "20261108T135000Z_a".into(),
                    time: Some(10.0),
                    magnitude: None,
                    mag_type: None,
                    n_picks: 3,
                    located: false,
                }],
            }),
        )
        .expect("saved events notice");
        assert_eq!(notice["type"], "saved_events");
        assert_eq!(notice["dir"], "/tmp/events");
        assert_eq!(notice["items"][0]["path"], "20261108T135000Z_a.json");
        assert_eq!(notice["items"][0]["n_picks"], 3);
        assert!(notice["items"][0]["magnitude"].is_null());
        assert_eq!(notice["items"][0]["located"], false);
        publish_notice(&shell, notice.clone());
        assert_eq!(lock(&shell.saved_notice).as_ref(), Some(&notice));
        shell.shutdown();
    }

    #[test]
    fn catalog_notice_is_type_catalog() {
        let shell = Shell::start(Mode::Smoke, None, None).expect("shell starts");
        let notice = notice_json(
            &shell,
            &EngineEvent::Catalog(CatalogView {
                state: "ready".into(),
                items: vec![CatalogItem {
                    id: "a".into(),
                    time: 10.0,
                    lat: 23.0,
                    lon: 121.0,
                    depth_km: None,
                    magnitude: None,
                    mag_type: None,
                    place: String::new(),
                }],
                fetched_at: None,
                message: None,
            }),
        )
        .expect("catalog notice");
        assert_eq!(notice["type"], "catalog");
        assert!(notice["catalog"]["items"][0]["depth_km"].is_null());
        assert!(notice["catalog"]["items"][0]["magnitude"].is_null());
        assert!(notice["catalog"]["items"][0]["mag_type"].is_null());
        assert!(!notice.to_string().contains("NaN"));
        shell.shutdown();
    }

    #[test]
    fn event_notice_carries_the_read_head_rows() {
        let shell = Shell::start(Mode::Smoke, None, None).expect("shell starts");
        let mut session = EventSession::default();
        session.set_scope(Some(qn_engine::Scope {
            t0: 100.0,
            t1: 250.0,
            channels: vec![
                Nslc::new("TW", "NACB", "", "BHZ"),
                Nslc::new("TW", "SSLB", "", "BHZ"),
            ],
        }));
        session.mark_pending("picking");
        session.set_progress("picking", 0, 2);
        session.start_rows();
        session.update_row("TW.NACB", RowUpdate::ReadTo(130.0));
        session.update_row("TW.SSLB", RowUpdate::Failed("no data".into()));
        let notice = notice_json(&shell, &EngineEvent::EventChanged(Box::new(session.view())))
            .expect("event notice");
        assert_eq!(notice["type"], "event");
        assert_eq!(
            notice["event"]["progress"]["rows"],
            json!([
                {"station": "TW.NACB", "state": "running", "t": 130.0, "error": null},
                {"station": "TW.SSLB", "state": "failed", "t": null, "error": "no data"},
            ])
        );
        assert_eq!(notice["event"]["auto_id"], Value::Null);
        session.add_auto("20261108135028.15", Default::default());
        let notice = notice_json(&shell, &EngineEvent::EventChanged(Box::new(session.view())))
            .expect("event notice");
        assert_eq!(notice["event"]["auto_id"], "20261108135028.15");
        shell.shutdown();
    }

    /// The workspace half of `EventView` in `client.ts`: picks with ids and
    /// their event, every event, the current id, the unassociated count.
    #[test]
    fn event_notice_carries_the_workspace() {
        let shell = Shell::start(Mode::Smoke, None, None).expect("shell starts");
        let mut session = EventSession::default();
        session.place(Nslc::new("TW", "NACB", "", "BHZ"), Phase::P, 100.0);
        session.place(Nslc::new("TW", "SSLB", "", "BHZ"), Phase::S, 104.0);
        session.unassociate_pick("p2");
        let second = session.new_event();
        let notice = notice_json(&shell, &EngineEvent::EventChanged(Box::new(session.view())))
            .expect("event notice");
        let event = &notice["event"];
        assert_eq!(event["current_id"], second.as_str());
        assert_eq!(event["unassociated"], 1);
        assert_eq!(event["picks"], json!([]));
        assert_eq!(
            event["other_picks"][0],
            json!({
                "id": "p1",
                "event_id": "e1",
                "nslc": "TW.NACB..BHZ",
                "phase": "P",
                "time": 100.0,
                "uncertainty": 0.05,
                "weight": 0,
                "polarity": "unknown",
                "source": "Manual",
                "method": "manual",
                "probability": null,
            })
        );
        assert_eq!(event["other_picks"][1]["event_id"], Value::Null);
        assert_eq!(
            event["events"],
            json!([
                {
                    "id": "e1", "number": 1, "time": 100.0, "lat": null, "lon": null,
                    "depth_km": null, "magnitude": null, "quality": null, "n_picks": 1,
                    "n_stations": 1, "located": false, "origin_stale": false, "dirty": true,
                    "edited": true, "unreliable": false, "reference": null, "auto_id": null, "path": null,
                },
                {
                    "id": second, "number": 2, "time": null, "lat": null, "lon": null,
                    "depth_km": null, "magnitude": null, "quality": null, "n_picks": 0,
                    "n_stations": 0, "located": false, "origin_stale": false, "dirty": false,
                    "edited": false, "unreliable": false, "reference": null, "auto_id": null, "path": null,
                },
            ])
        );
        assert!(event["rejected"].is_null() && event["associated"].is_null());
        shell.shutdown();
    }

    #[test]
    fn set_helicorder_parses() {
        let spec: HelicorderSpec = serde_json::from_value(json!({
            "id": "heli",
            "nslc": {"net": "TW", "sta": "NACB", "loc": "", "cha": "BHZ"},
            "line_s": 600.0,
            "lines": 24,
            "end": null,
            "px_width": 800.0,
            "display": {"utc_offset_secs": 28800}
        }))
        .unwrap();
        assert_eq!(
            spec,
            HelicorderSpec {
                id: "heli".into(),
                nslc: Nslc::new("TW", "NACB", "", "BHZ"),
                line_s: 600.0,
                lines: 24,
                end: None,
                px_width: 800.0,
                display: DisplayOptions {
                    utc_offset_secs: 28_800,
                    ..DisplayOptions::default()
                },
                kind: RowKind::Wave,
                spectro_window_s: None,
            }
        );
        assert!(matches!(
            EngineCommand::SetHelicorder(spec),
            EngineCommand::SetHelicorder(_)
        ));
    }

    #[test]
    fn set_ntp_server_trims_and_rejects_empty_or_spaced_hosts() {
        let smoke = Shell::start(Mode::Smoke, None, None).expect("shell starts");
        assert!(smoke.set_ntp_server("").is_err());
        assert!(smoke.set_ntp_server("   ").is_err());
        assert!(smoke.set_ntp_server("time host").is_err());
        assert!(smoke.set_ntp_server("  time host  ").is_err());
        assert!(smoke.set_ntp_server("  ntp.example  ").is_ok());
        assert_eq!(ntp_json(&smoke)["server"].as_str(), Some(""));
        smoke.shutdown();

        let first = NtpProbe::spawn();
        let second = NtpProbe::spawn();
        let handle = NetClock::spawn(first.addr.clone(), Duration::from_secs(3_600));
        let clock = Arc::clone(&handle.clock);
        let shell = shell_with(Mode::Normal, Some(handle));
        assert_eq!(clock.status().server, first.addr);
        assert!(shell.set_ntp_server("").is_err());
        assert!(shell.set_ntp_server("\t").is_err());
        assert!(shell.set_ntp_server("time host").is_err());
        assert_eq!(clock.status().server, first.addr);
        let spaced = format!("  {}  ", second.addr);
        assert!(shell.set_ntp_server(&spaced).is_ok());
        assert_eq!(clock.status().server, second.addr);
        shell.shutdown();
    }

    #[test]
    fn ntp_json_includes_the_server_in_use() {
        let smoke = Shell::start(Mode::Smoke, None, None).expect("shell starts");
        assert_eq!(
            ntp_json(&smoke),
            json!({"synced": false, "offset_s": 0.0, "server": ""})
        );
        smoke.shutdown();

        let probe = NtpProbe::spawn();
        let handle = NetClock::spawn(probe.addr.clone(), Duration::from_secs(3_600));
        let clock = Arc::clone(&handle.clock);
        let shell = shell_with(Mode::Normal, Some(handle));
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(3) && !clock.status().synced {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(clock.status().synced, "{:?}", clock.status());
        let ntp = ntp_json(&shell);
        assert_eq!(ntp["synced"].as_bool(), Some(true));
        assert!(ntp["offset_s"].as_f64().is_some());
        assert_eq!(ntp["server"].as_str(), Some(probe.addr.as_str()));
        let mut keys: Vec<_> = ntp
            .as_object()
            .expect("ntp object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["offset_s", "server", "synced"]);
        shell.shutdown();
    }

    #[test]
    fn eventcheck_mode_parses_beside_the_other_shell_modes() {
        assert_eq!(mode_from_values(None, None, None, None), Mode::Normal);
        assert_eq!(mode_from_values(Some("1"), None, None, None), Mode::Smoke);
        assert_eq!(mode_from_values(None, Some("1"), None, None), Mode::Record);
        assert_eq!(
            mode_from_values(None, None, Some("1"), None),
            Mode::Eventcheck
        );
        assert_eq!(
            mode_from_values(None, None, None, Some("30")),
            Mode::Realcheck(30)
        );
        assert_eq!(
            mode_from_values(None, None, Some("0"), Some("0")),
            Mode::Normal
        );
        assert_eq!(
            mode_from_values(Some("1"), Some("1"), Some("1"), Some("10")),
            Mode::Smoke
        );
        assert_eq!(
            mode_from_values(None, Some("1"), Some("1"), Some("10")),
            Mode::Record
        );
        assert_eq!(
            mode_from_values(None, None, Some("1"), Some("10")),
            Mode::Eventcheck
        );
    }

    fn next_item(rx: &mpsc::Receiver<OutputItem>) -> OutputItem {
        rx.recv_timeout(Duration::from_secs(2))
            .expect("output sink item")
    }

    #[test]
    fn output_sink_receives_frames_notices_and_the_subscribe_replay() {
        let shell = Shell::start(Mode::Smoke, None, None).expect("shell starts");
        let (tx, rx) = mpsc::channel();
        shell.set_output(Some(OutputSink::new(tx)));
        let status = json!({
            "type": "status",
            "source": "EarthScope",
            "phase": "connected",
            "detail": ""
        });
        let stats = json!({"type": "stats", "packets_per_s": 1.0});
        publish_notice(&shell, status.clone());
        publish_notice(&shell, stats.clone());
        assert!(matches!(next_item(&rx), OutputItem::Notice(value) if value == status));
        assert!(matches!(next_item(&rx), OutputItem::Notice(value) if value == stats));

        shell.replay_frames();
        replay_last_notice(&shell);
        replay_status(&shell);
        assert!(matches!(next_item(&rx), OutputItem::Frame(bytes) if bytes == SMOKE_FRAME));
        assert!(matches!(next_item(&rx), OutputItem::Notice(value) if value == stats));
        assert!(matches!(next_item(&rx), OutputItem::Notice(value) if value == status));

        replay_last_notice(&shell);
        assert!(matches!(next_item(&rx), OutputItem::Notice(value) if value == status));
        replay_status(&shell);
        assert!(rx.try_recv().is_err(), "status was already the last notice");
        shell.shutdown();
    }

    #[test]
    fn the_engines_analyze_viewport_never_reaches_the_page() {
        let shell = Shell::start(Mode::Smoke, None, None).expect("shell starts");
        let (tx, rx) = mpsc::channel();
        shell.set_output(Some(OutputSink::new(tx)));
        let meta = |viewport: &str| qn_engine::FrameMeta {
            viewport: viewport.into(),
            now: 0.0,
            t0: 0.0,
            t1: 1.0,
            dt: 1.0,
            k0: 0,
            rows: Vec::new(),
            ticks: Vec::new(),
            helicorder: None,
        };
        let hidden = qn_engine::encode_frame(&meta(ANALYZE_VIEWPORT), &[]).expect("frame");
        let shown = qn_engine::encode_frame(&meta("main"), &[]).expect("frame");
        publish_frame(&shell, hidden.clone(), true);
        publish_frame(&shell, shown.clone(), true);
        assert!(matches!(next_item(&rx), OutputItem::Frame(bytes) if bytes == shown));
        assert!(
            rx.try_recv().is_err(),
            "the analyze frame was not forwarded"
        );
        assert_eq!(*lock(&shell.last_frame), shown);
        assert_eq!(
            lock(&shell.frames_by_id).get(ANALYZE_VIEWPORT),
            Some(&hidden)
        );
        shell.shutdown();
    }

    #[test]
    fn a_late_subscriber_gets_what_was_announced_before_it_attached() {
        let shell = Shell::start(Mode::Smoke, None, None).expect("shell starts");
        let stations = json!({"type": "stations", "stations": []});
        let catalog = json!({"type": "catalog", "catalog": {"state": "ready"}});
        let stats = json!({"type": "stats", "packets_per_s": 1.0});
        publish_notice(&shell, stations.clone());
        publish_notice(&shell, catalog.clone());
        publish_notice(&shell, stats);

        let (tx, rx) = mpsc::channel();
        shell.set_output(Some(OutputSink::new(tx)));
        replay_retained(&shell);
        assert!(matches!(next_item(&rx), OutputItem::Notice(value) if value == stations));
        assert!(matches!(next_item(&rx), OutputItem::Notice(value) if value == catalog));
        shell.shutdown();
    }

    #[test]
    fn shell_hub_isolates_live_and_file_windows() {
        let live = Arc::new(Shell::start(Mode::Smoke, None, None).expect("live starts"));
        let hub = ShellHub::new(live, None, None, None);
        assert!(Arc::ptr_eq(&hub.shell_for("main").unwrap(), &hub.live));
        assert!(hub.shell_for("manual-99").is_err());

        let (label1, file1) = hub.create_manual_shell().expect("manual 1 starts");
        let (label2, file2) = hub.create_manual_shell().expect("manual 2 starts");
        assert_eq!(label1, "manual-1");
        assert_eq!(label2, "manual-2");
        assert!(Arc::ptr_eq(&hub.shell_for("manual-1").unwrap(), &file1));
        assert!(Arc::ptr_eq(&hub.shell_for("manual-2").unwrap(), &file2));
        assert!(!Arc::ptr_eq(&file1, &hub.live));
        assert!(!Arc::ptr_eq(&file1, &file2));

        // Closing one manual window leaves main and other manual windows untouched.
        hub.remove_file_shell("manual-1");
        assert!(hub.shell_for("manual-1").is_err());
        assert!(hub.shell_for("manual-2").is_ok());
        assert!(hub.shell_for("main").is_ok());

        hub.shutdown_all();
    }
}
