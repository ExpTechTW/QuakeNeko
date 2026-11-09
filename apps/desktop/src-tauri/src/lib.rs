//! Thin Tauri shell. Commands forward to [`qn_engine`]; the frontend only displays.

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use qn_core::{Nslc, Phase, Polarity};
use qn_engine::{
    DisplayOptions, Engine, EngineClock, EngineCommand, EngineConfig, EngineEvent, EngineHandle,
    HelicorderSpec, LinkPhase, PickMethod, RowKind, RowSpec, SourceConfig, TimeWindow,
    ViewportSpec, decode_frame, taiwan_bhz,
};
use qn_net::{DEFAULT_SYNC_INTERVAL, EXPTECH_NTP, NetClock, NetClockHandle};
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{Manager, RunEvent};

/// Smoke mode gives the page this long to draw a frame.
const SMOKE_TIMEOUT: Duration = Duration::from_secs(30);

/// The checked-in version-1 frame. Smoke mode sends these bytes and nothing synthetic.
const SMOKE_FRAME: &[u8] =
    include_bytes!("../../../../crates/qn-engine/tests/fixtures/frame_v1.bin");

/// Set once smoke mode has printed a result, so the timeout cannot exit over it.
static SMOKE_DONE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Normal,
    Smoke,
    Realcheck(u64),
    /// Save one 120 s frame and one 3 h frame, then exit.
    Record,
}

struct Shell {
    engine: EngineHandle,
    clock: Mutex<Option<NetClockHandle>>,
    frames: Mutex<Option<Channel<InvokeResponseBody>>>,
    notices: Mutex<Option<Channel<Value>>>,
    last_frame: Mutex<Vec<u8>>,
    frames_by_id: Mutex<HashMap<String, Vec<u8>>>,
    last_notice: Mutex<Option<Value>>,
    received: AtomicU64,
    drawn: AtomicU64,
    forwarder: Mutex<Option<JoinHandle<()>>>,
    mode: Mode,
    stop: Arc<AtomicBool>,
}

/// How long shutdown may take before the process ends anyway.
const EXIT_GRACE: Duration = Duration::from_millis(1500);
/// The exit code the watchdog uses.
static EXIT_CODE: AtomicI32 = AtomicI32::new(0);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn mode_from_env() -> Mode {
    if matches!(std::env::var("QN_SMOKE").as_deref(), Ok("1")) {
        return Mode::Smoke;
    }
    if matches!(std::env::var("QN_RECORD").as_deref(), Ok("1")) {
        return Mode::Record;
    }
    if let Ok(raw) = std::env::var("QN_REALCHECK")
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
        EngineEvent::Problem { message } => Some(json!({
            "type": "problem",
            "message": message,
        })),
    }
}

fn publish_frame(shell: &Shell, bytes: Vec<u8>, count: bool) {
    if count {
        if let Ok((meta, _)) = decode_frame(&bytes) {
            lock(&shell.frames_by_id).insert(meta.viewport, bytes.clone());
        }
        *lock(&shell.last_frame) = bytes.clone();
        shell.received.fetch_add(1, Ordering::Relaxed);
    }
    let channel = lock(&shell.frames).clone();
    if let Some(channel) = channel {
        let _sent = channel.send(InvokeResponseBody::Raw(bytes));
    }
}

fn publish_notice(shell: &Shell, notice: Value) {
    *lock(&shell.last_notice) = Some(notice.clone());
    let channel = lock(&shell.notices).clone();
    if let Some(channel) = channel {
        let _sent = channel.send(notice);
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
    fn start(mode: Mode, data_dir: Option<PathBuf>) -> Result<Self, String> {
        let (clock_handle, clock) = match mode {
            Mode::Smoke => {
                let clock: Arc<dyn EngineClock> = NetClock::system();
                (None, clock)
            }
            Mode::Normal | Mode::Realcheck(_) | Mode::Record => {
                let handle = NetClock::spawn(EXPTECH_NTP, DEFAULT_SYNC_INTERVAL);
                let clock: Arc<dyn EngineClock> = handle.clock.clone();
                (Some(handle), clock)
            }
        };
        let mut config = EngineConfig {
            data_dir,
            ..EngineConfig::default()
        };
        if mode == Mode::Smoke {
            // The smoke test must stay offline. A refused port fails at once.
            config.catalog_url = Some("http://127.0.0.1:1".into());
        }
        let engine = Engine::spawn(config, clock);
        if mode != Mode::Smoke {
            engine
                .send(EngineCommand::Connect(SourceConfig::taiwan()))
                .map_err(|err| err.to_string())?;
        }
        let shell = Self {
            engine,
            clock: Mutex::new(clock_handle),
            frames: Mutex::new(None),
            notices: Mutex::new(None),
            last_frame: Mutex::new(Vec::new()),
            frames_by_id: Mutex::new(HashMap::new()),
            last_notice: Mutex::new(None),
            received: AtomicU64::new(0),
            drawn: AtomicU64::new(0),
            forwarder: Mutex::new(None),
            mode,
            stop: Arc::new(AtomicBool::new(false)),
        };
        Ok(shell)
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
            while let Ok(event) = events.recv() {
                if shared.stop.load(Ordering::Relaxed) {
                    break;
                }
                match &event {
                    EngineEvent::Frame(_) if shared.mode == Mode::Smoke => {}
                    EngineEvent::Frame(bytes) => publish_frame(&shared, bytes.clone(), true),
                    _ => {
                        if let Some(notice) = notice_json(&shared, &event) {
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
        let Some(shell) = handle.try_state::<Arc<Shell>>() else {
            handle.exit(1);
            return;
        };
        if shell.stop.load(Ordering::SeqCst) {
            return;
        }
        let code = print_realcheck(&shell);
        EXIT_CODE.store(code, Ordering::SeqCst);
        handle.exit(code);
    });
}

/// How long the recorder waits for both views to fill.
const RECORD_TIMEOUT: Duration = Duration::from_secs(240);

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

/// Records a live 120 s frame and a 3 h frame of the eight Taiwan rows.
/// The window stays ordered in, off-screen: the engine sets `px_width` itself.
fn arm_record(app: &tauri::App) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_size(tauri::LogicalSize::new(1280.0, 800.0));
        let _ = window.set_position(tauri::LogicalPosition::new(-16_000.0, -16_000.0));
    }
    let handle = app.handle().clone();
    thread::spawn(move || {
        let Some(shell) = handle.try_state::<Arc<Shell>>() else {
            handle.exit(1);
            return;
        };
        let rows = taiwan_rows();
        let display = DisplayOptions {
            utc_offset_secs: 28_800,
            filter: qn_engine::WaveFilter::None,
            axis_px_width: 0.0,
        };
        // The SeedLink tail does not cover a full 120 s: the last three minutes
        // stay on the live link. This is the newest 120 s the archive has closed.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |dur| dur.as_secs_f64());
        let t1 = now - 240.0;
        let live = ViewportSpec {
            id: "live".into(),
            rows: rows.clone(),
            window: TimeWindow::Fixed { t0: t1 - 120.0, t1 },
            px_width: 2_000.0,
            display,
        };
        let span3h = ViewportSpec {
            id: "span3h".into(),
            rows,
            window: TimeWindow::Live {
                span_s: 3.0 * 3_600.0,
            },
            px_width: 2_000.0,
            display,
        };
        if shell.engine.send(EngineCommand::SetViewport(live)).is_err()
            || shell
                .engine
                .send(EngineCommand::SetViewport(span3h))
                .is_err()
        {
            eprintln!("record: failed to set viewports");
            handle.exit(1);
            return;
        }
        let deadline = Instant::now() + RECORD_TIMEOUT;
        let mut live_bytes = None;
        let mut span_bytes = None;
        let mut last_log = Instant::now();
        while Instant::now() < deadline && (live_bytes.is_none() || span_bytes.is_none()) {
            thread::sleep(Duration::from_millis(500));
            if last_log.elapsed() >= Duration::from_secs(15) {
                let frames = lock(&shell.frames_by_id);
                let describe = |id: &str| -> String {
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
                eprintln!(
                    "record: waiting live={} 3h={}",
                    describe("live"),
                    describe("span3h")
                );
                last_log = Instant::now();
            }
            let frames = lock(&shell.frames_by_id).clone();
            if live_bytes.is_none()
                && let Some(bytes) = frames.get("live")
                && let Some((held, span, size)) = frame_held(bytes)
                && held >= span * 0.6
            {
                eprintln!("record: live held={held:.1}s span={span:.1}s bytes={size}");
                live_bytes = Some(bytes.clone());
            }
            if span_bytes.is_none()
                && let Some(bytes) = frames.get("span3h")
                && let Some((held, span, size)) = frame_held(bytes)
                && held >= span * 0.95
            {
                eprintln!("record: 3h held={held:.1}s span={span:.1}s bytes={size}");
                span_bytes = Some(bytes.clone());
            }
        }
        let dir = record_dir();
        if std::fs::create_dir_all(&dir).is_err() {
            eprintln!("record: cannot create {}", dir.display());
            handle.exit(1);
            return;
        }
        let live_path = dir.join("live-120s.bin");
        let span_path = dir.join("archive-3h.bin");
        let mut code = 0;
        match live_bytes {
            Some(bytes) => {
                if std::fs::write(&live_path, &bytes).is_err() {
                    code = 1;
                }
            }
            None => {
                eprintln!("record: live 120s frame was not ready");
                code = 1;
            }
        }
        match span_bytes {
            Some(bytes) => {
                if std::fs::write(&span_path, &bytes).is_err() {
                    code = 1;
                }
            }
            None => {
                eprintln!("record: 3h frame was not ready");
                code = 1;
            }
        }
        if code == 0 {
            let readme = dir.join("README.md");
            let text = "\
# Recorded viewport frames

`live-120s.bin` and `archive-3h.bin` are version-1 `QNFR` frames of the eight
Taiwan BHZ rows (`TW` KMNB, NACB, SSLB, TPUB, TWGB, YHNB, YULB and `IU.TATO.00`).

They were written by the desktop shell with `QN_RECORD=1`. That mode connects
to EarthScope (SeedLink `rtserve.earthscope.org:18000` and FDSN
`service.earthscope.org`). `live-120s.bin` is a fixed 120 s window ending four
minutes before the clock: the SeedLink tail does not cover two minutes, and
this is the newest window the archive has already closed. `archive-3h.bin` is
a live 3 h viewport. Both use `px_width` 2000 and are saved once every row is
column-mode and held data covers most of the span. The files stay under 500 KB
because the column width tracks that pixel width.

Rebuild first, from `apps/desktop`:

```
CARGO_TARGET_DIR=../../target/cursor-tauri bun run tauri build --debug --no-bundle
QN_RECORD=1 ../../target/cursor-tauri/debug/quakeneko-desktop
```
";
            if std::fs::write(&readme, text).is_err() {
                code = 1;
            }
            eprintln!(
                "record: wrote {} and {}",
                live_path.display(),
                span_path.display()
            );
        }
        EXIT_CODE.store(code, Ordering::SeqCst);
        handle.exit(code);
    });
}

/// Reports a frontend failure in the process log; the page has no console of its own.
#[tauri::command]
fn frontend_log(level: String, message: String) {
    eprintln!("[frontend {level}] {message}");
}

#[tauri::command]
fn engine_info() -> &'static str {
    qn_engine::version()
}

#[tauri::command]
fn quit(app: tauri::AppHandle) {
    app.exit(0);
}

/// Analyze commands the page can send. Pick methods are the two the engine runs.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum EventCommand {
    AnalyzeWindow {
        channels: Vec<Nslc>,
        t0: f64,
        t1: f64,
    },
    CloseEvent,
    PlacePick {
        nslc: Nslc,
        phase: Phase,
        time: f64,
    },
    MovePick {
        nslc: Nslc,
        phase: Phase,
        time: f64,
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
    AutoPick {
        method: String,
    },
    Locate {
        model: String,
        station_terms: bool,
    },
    ComputeMagnitudes,
    BuildTables3d,
    RefreshCatalog,
    AnalyzeCatalogEvent {
        id: String,
        channels: Vec<Nslc>,
    },
}

fn to_engine(cmd: EventCommand) -> Result<EngineCommand, String> {
    let command = match cmd {
        EventCommand::AnalyzeWindow { channels, t0, t1 } => {
            EngineCommand::AnalyzeWindow { channels, t0, t1 }
        }
        EventCommand::CloseEvent => EngineCommand::CloseEvent,
        EventCommand::PlacePick { nslc, phase, time } => {
            EngineCommand::PlacePick { nslc, phase, time }
        }
        EventCommand::MovePick { nslc, phase, time } => {
            EngineCommand::MovePick { nslc, phase, time }
        }
        EventCommand::SetUncertainty {
            nslc,
            phase,
            uncertainty,
        } => EngineCommand::SetUncertainty {
            nslc,
            phase,
            uncertainty,
        },
        EventCommand::SetPolarity {
            nslc,
            phase,
            polarity,
        } => EngineCommand::SetPolarity {
            nslc,
            phase,
            polarity,
        },
        EventCommand::SetWeight {
            nslc,
            phase,
            weight,
        } => EngineCommand::SetWeight {
            nslc,
            phase,
            weight,
        },
        EventCommand::DeletePick { nslc, phase } => EngineCommand::DeletePick { nslc, phase },
        EventCommand::Undo => EngineCommand::Undo,
        EventCommand::Redo => EngineCommand::Redo,
        EventCommand::AutoPick { method } => {
            let method = match method.as_str() {
                "phasenet" => PickMethod::PhaseNet,
                "sta_lta" => PickMethod::StaLta,
                _ => return Err(format!("unknown pick method {method}")),
            };
            EngineCommand::AutoPick { method }
        }
        EventCommand::Locate {
            model,
            station_terms,
        } => EngineCommand::Locate {
            model,
            station_terms,
        },
        EventCommand::ComputeMagnitudes => EngineCommand::ComputeMagnitudes,
        EventCommand::BuildTables3d => EngineCommand::BuildTables3d,
        EventCommand::RefreshCatalog => EngineCommand::RefreshCatalog,
        EventCommand::AnalyzeCatalogEvent { id, channels } => {
            EngineCommand::AnalyzeCatalogEvent { id, channels }
        }
    };
    Ok(command)
}

#[tauri::command]
fn event_command(shell: tauri::State<'_, Arc<Shell>>, cmd: EventCommand) -> Result<(), String> {
    shell
        .engine
        .send(to_engine(cmd)?)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn set_viewport(shell: tauri::State<'_, Arc<Shell>>, spec: ViewportSpec) -> Result<(), String> {
    shell
        .engine
        .send(EngineCommand::SetViewport(spec))
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn set_helicorder(shell: tauri::State<'_, Arc<Shell>>, spec: HelicorderSpec) -> Result<(), String> {
    shell
        .engine
        .send(EngineCommand::SetHelicorder(spec))
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn remove_viewport(shell: tauri::State<'_, Arc<Shell>>, id: String) -> Result<(), String> {
    shell
        .engine
        .send(EngineCommand::RemoveViewport(id))
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn connect(shell: tauri::State<'_, Arc<Shell>>) -> Result<(), String> {
    shell
        .engine
        .send(EngineCommand::Connect(SourceConfig::taiwan()))
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn disconnect(shell: tauri::State<'_, Arc<Shell>>) -> Result<(), String> {
    shell
        .engine
        .send(EngineCommand::Disconnect)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn subscribe_frames(
    shell: tauri::State<'_, Arc<Shell>>,
    channel: Channel<InvokeResponseBody>,
) -> Result<(), String> {
    *lock(&shell.frames) = Some(channel);
    if shell.mode == Mode::Smoke {
        decode_frame(SMOKE_FRAME).expect("smoke fixture decodes");
        publish_frame(&shell, SMOKE_FRAME.to_vec(), true);
        return Ok(());
    }
    let pending = lock(&shell.last_frame).clone();
    if !pending.is_empty() {
        publish_frame(&shell, pending, false);
    }
    Ok(())
}

#[tauri::command]
fn subscribe_events(
    shell: tauri::State<'_, Arc<Shell>>,
    channel: Channel<Value>,
) -> Result<(), String> {
    *lock(&shell.notices) = Some(channel);
    replay_last_notice(&shell);
    Ok(())
}

/// Sends the latest notice again for a page that just subscribed. The lock must be
/// released first: `publish_notice` takes the same one, and a guard created in an
/// `if let` scrutinee would live for the whole block.
fn replay_last_notice(shell: &Shell) {
    let last = lock(&shell.last_notice).clone();
    if let Some(notice) = last {
        publish_notice(shell, notice);
    }
}

#[tauri::command]
fn frame_drawn(app: tauri::AppHandle, shell: tauri::State<'_, Arc<Shell>>) {
    shell.drawn.fetch_add(1, Ordering::Relaxed);
    if shell.mode == Mode::Smoke && !SMOKE_DONE.swap(true, Ordering::SeqCst) {
        let code = if smoke_ok(qn_engine::version()) { 0 } else { 1 };
        app.exit(code);
    }
}

fn shutdown_shell(app: &tauri::AppHandle) {
    if let Some(shell) = app.try_state::<Arc<Shell>>() {
        shell.shutdown();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mode = mode_from_env();
    tauri::Builder::default()
        .setup(move |app| {
            let data_dir = app.path().app_cache_dir().ok();
            let shell = Arc::new(Shell::start(mode, data_dir).map_err(std::io::Error::other)?);
            spawn_forwarder(&shell);
            app.manage(shell);
            match mode {
                Mode::Smoke => arm_smoke_timeout(app),
                Mode::Realcheck(seconds) => arm_realcheck(app, seconds),
                Mode::Record => arm_record(app),
                Mode::Normal => {}
            }
            Ok(())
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
            disconnect,
            subscribe_frames,
            subscribe_events,
            frame_drawn
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            if matches!(event, RunEvent::Exit) {
                // Leaving must never wait on the network: network threads may sit in a
                // blocking read for a long time, so the process ends regardless.
                thread::spawn(|| {
                    thread::sleep(EXIT_GRACE);
                    std::process::exit(EXIT_CODE.load(Ordering::SeqCst));
                });
                shutdown_shell(app);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_engine::{CatalogItem, CatalogView};
    use std::sync::mpsc;

    #[test]
    fn replaying_the_last_notice_does_not_deadlock() {
        let shell = Arc::new(Shell::start(Mode::Smoke, None).expect("shell starts"));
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
            command(
                json!({"type": "analyze_window", "channels": [nslc()], "t0": 10.0, "t1": 20.0})
            ),
            EngineCommand::AnalyzeWindow {
                channels: vec![channel.clone()],
                t0: 10.0,
                t1: 20.0,
            }
        );
        assert_eq!(
            command(json!({"type": "close_event"})),
            EngineCommand::CloseEvent
        );
        assert_eq!(
            command(json!({"type": "place_pick", "nslc": nslc(), "phase": "P", "time": 12.5})),
            EngineCommand::PlacePick {
                nslc: channel.clone(),
                phase: Phase::P,
                time: 12.5,
            }
        );
        assert_eq!(
            command(json!({"type": "move_pick", "nslc": nslc(), "phase": "S", "time": 18.0})),
            EngineCommand::MovePick {
                nslc: channel.clone(),
                phase: Phase::S,
                time: 18.0,
            }
        );
        assert_eq!(
            command(json!({
                "type": "set_uncertainty",
                "nslc": nslc(),
                "phase": "P",
                "uncertainty": 0.2
            })),
            EngineCommand::SetUncertainty {
                nslc: channel.clone(),
                phase: Phase::P,
                uncertainty: 0.2,
            }
        );
        assert_eq!(
            command(json!({
                "type": "set_polarity",
                "nslc": nslc(),
                "phase": "P",
                "polarity": "Up"
            })),
            EngineCommand::SetPolarity {
                nslc: channel.clone(),
                phase: Phase::P,
                polarity: Polarity::Up,
            }
        );
        assert_eq!(
            command(json!({"type": "set_weight", "nslc": nslc(), "phase": "S", "weight": 3})),
            EngineCommand::SetWeight {
                nslc: channel.clone(),
                phase: Phase::S,
                weight: 3,
            }
        );
        assert_eq!(
            command(json!({"type": "delete_pick", "nslc": nslc(), "phase": "P"})),
            EngineCommand::DeletePick {
                nslc: channel.clone(),
                phase: Phase::P,
            }
        );
        assert_eq!(command(json!({"type": "undo"})), EngineCommand::Undo);
        assert_eq!(command(json!({"type": "redo"})), EngineCommand::Redo);
        assert_eq!(
            command(json!({"type": "auto_pick", "method": "phasenet"})),
            EngineCommand::AutoPick {
                method: PickMethod::PhaseNet,
            }
        );
        assert_eq!(
            command(json!({"type": "auto_pick", "method": "sta_lta"})),
            EngineCommand::AutoPick {
                method: PickMethod::StaLta,
            }
        );
        let unknown: EventCommand =
            serde_json::from_value(json!({"type": "auto_pick", "method": "aic"})).unwrap();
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
            command(json!({"type": "build_tables3d"})),
            EngineCommand::BuildTables3d
        );
        assert_eq!(
            command(json!({"type": "refresh_catalog"})),
            EngineCommand::RefreshCatalog
        );
        assert_eq!(
            command(json!({
                "type": "analyze_catalog_event",
                "id": "us1000",
                "channels": [nslc()]
            })),
            EngineCommand::AnalyzeCatalogEvent {
                id: "us1000".into(),
                channels: vec![channel.clone()],
            }
        );
    }

    #[test]
    fn catalog_notice_is_type_catalog() {
        let shell = Shell::start(Mode::Smoke, None).expect("shell starts");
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
            }
        );
        assert!(matches!(
            EngineCommand::SetHelicorder(spec),
            EngineCommand::SetHelicorder(_)
        ));
    }
}
