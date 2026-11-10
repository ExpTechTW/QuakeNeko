//! Thin Tauri shell. Commands forward to [`qn_engine`]; the frontend only displays.

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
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

/// Trims `host` and rejects an empty result or one that still contains
/// whitespace. Smoke mode has no clock handle and leaves the shell alone.
fn set_ntp_server_host(shell: &Shell, host: &str) -> Result<(), String> {
    let host = host.trim();
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return Err("NTP host must be non-empty and contain no whitespace".into());
    }
    if shell.mode == Mode::Smoke {
        return Ok(());
    }
    if let Some(handle) = lock(&shell.clock).as_ref() {
        handle.set_server(host);
    }
    Ok(())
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

They were written by the desktop shell with `QN_RECORD=1`. That mode connects
to EarthScope (SeedLink `rtserve.earthscope.org:18000` and FDSN
`service.earthscope.org`). `live-120s.bin` is a fixed 120 s window ending four
minutes before the clock: the SeedLink tail does not cover two minutes, and
this is the newest window the archive has already closed. `archive-3h.bin` is
a live 3 h viewport. Both use `px_width` 2000 and are saved once every row is
column-mode and held data covers most of the span. Those two files are written
only when they are absent, so a later run does not replace them.

The helicorder is saved once every line except the newest two has a finite
column. The current line follows now, and the line before it can still overlap
the live tail. The spectrogram is saved once its row has `has_payload` and
held data covers at least 80% of the 30 minutes. Either view is kept at the
latest after six minutes, and that wait is logged. The files stay under 500 KB
because the column width tracks `px_width`.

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
/// `live-120s.bin` and `archive-3h.bin` are written only when they are absent,
/// so a later run can add the helicorder and spectrogram without replacing them.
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
        let dir = record_dir();
        let live_path = dir.join("live-120s.bin");
        let span_path = dir.join("archive-3h.bin");
        let keep_waves = fixture_present(&live_path) && fixture_present(&span_path);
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
        let heli = HelicorderSpec {
            id: "heli".into(),
            nslc: nslc.clone(),
            line_s: 900.0,
            lines: 24,
            end: None,
            px_width: 1_200.0,
            display,
        };
        let spectro = ViewportSpec {
            id: "spectro".into(),
            rows: vec![
                RowSpec {
                    nslc: nslc.clone(),
                    kind: RowKind::Spectrogram,
                },
                RowSpec {
                    nslc,
                    kind: RowKind::Wave,
                },
            ],
            window: TimeWindow::Fixed {
                t0: t1 - 30.0 * 60.0,
                t1,
            },
            px_width: 2_000.0,
            display: DisplayOptions::default(),
        };
        let mut failed = shell
            .engine
            .send(EngineCommand::SetHelicorder(heli))
            .is_err()
            || shell
                .engine
                .send(EngineCommand::SetViewport(spectro))
                .is_err();
        if !keep_waves {
            let rows = taiwan_rows();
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
            failed = failed
                || shell.engine.send(EngineCommand::SetViewport(live)).is_err()
                || shell
                    .engine
                    .send(EngineCommand::SetViewport(span3h))
                    .is_err();
        } else {
            eprintln!("record: keeping live-120s.bin and archive-3h.bin");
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
        let mut last_log = Instant::now();
        loop {
            let waves_pending = !keep_waves && (live_bytes.is_none() || span_bytes.is_none());
            if Instant::now() >= deadline || (!waves_pending && heli_met_flag && spectro_met_flag) {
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
                if keep_waves {
                    eprintln!("record: waiting heli={heli_log} spectro={spectro_log}");
                } else {
                    eprintln!(
                        "record: waiting live={} 3h={} heli={heli_log} spectro={spectro_log}",
                        wave("live"),
                        wave("span3h")
                    );
                }
                last_log = Instant::now();
            }
            let frames = lock(&shell.frames_by_id).clone();
            if !keep_waves
                && live_bytes.is_none()
                && let Some(bytes) = frames.get("live")
                && let Some((held, span, size)) = frame_held(bytes)
                && held >= span * 0.6
            {
                eprintln!("record: live held={held:.1}s span={span:.1}s bytes={size}");
                live_bytes = Some(bytes.clone());
            }
            if !keep_waves
                && span_bytes.is_none()
                && let Some(bytes) = frames.get("span3h")
                && let Some((held, span, size)) = frame_held(bytes)
                && held >= span * 0.95
            {
                eprintln!("record: 3h held={held:.1}s span={span:.1}s bytes={size}");
                span_bytes = Some(bytes.clone());
            }
            if !heli_met_flag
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
            if !spectro_met_flag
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
        }
        if !heli_met_flag {
            eprintln!("record: heli timed out with {heli_rank}/24 lines of data");
        }
        if !spectro_met_flag {
            eprintln!("record: spectro timed out, best held {spectro_rank:.1}s");
        }
        if std::fs::create_dir_all(&dir).is_err() {
            eprintln!("record: cannot create {}", dir.display());
            handle.exit(1);
            return;
        }
        let mut code = 0;
        if !keep_waves {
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
        match heli_bytes {
            Some(bytes) => {
                if !write_record(&dir.join("heli-6h.bin"), &bytes) {
                    code = 1;
                }
            }
            None => {
                eprintln!("record: helicorder frame was not ready");
                code = 1;
            }
        }
        match spectro_bytes {
            Some(bytes) => {
                if !write_record(&dir.join("spectro-30m.bin"), &bytes) {
                    code = 1;
                }
            }
            None => {
                eprintln!("record: spectrogram frame was not ready");
                code = 1;
            }
        }
        if !heli_met_flag || !spectro_met_flag {
            code = 1;
        }
        if code == 0 && std::fs::write(dir.join("README.md"), RECORD_README).is_err() {
            code = 1;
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
fn set_ntp_server(shell: tauri::State<'_, Arc<Shell>>, host: String) -> Result<(), String> {
    set_ntp_server_host(&shell, &host)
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
            set_ntp_server,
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
        }
    }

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

    #[test]
    fn set_ntp_server_trims_and_rejects_empty_or_spaced_hosts() {
        let smoke = Shell::start(Mode::Smoke, None).expect("shell starts");
        assert!(set_ntp_server_host(&smoke, "").is_err());
        assert!(set_ntp_server_host(&smoke, "   ").is_err());
        assert!(set_ntp_server_host(&smoke, "time host").is_err());
        assert!(set_ntp_server_host(&smoke, "  time host  ").is_err());
        assert!(set_ntp_server_host(&smoke, "  ntp.example  ").is_ok());
        assert_eq!(ntp_json(&smoke)["server"].as_str(), Some(""));
        smoke.shutdown();

        let first = NtpProbe::spawn();
        let second = NtpProbe::spawn();
        let handle = NetClock::spawn(first.addr.clone(), Duration::from_secs(3_600));
        let clock = Arc::clone(&handle.clock);
        let shell = shell_with(Mode::Normal, Some(handle));
        assert_eq!(clock.status().server, first.addr);
        assert!(set_ntp_server_host(&shell, "").is_err());
        assert!(set_ntp_server_host(&shell, "\t").is_err());
        assert!(set_ntp_server_host(&shell, "time host").is_err());
        assert_eq!(clock.status().server, first.addr);
        let spaced = format!("  {}  ", second.addr);
        assert!(set_ntp_server_host(&shell, &spaced).is_ok());
        assert_eq!(clock.status().server, second.addr);
        shell.shutdown();
    }

    #[test]
    fn ntp_json_includes_the_server_in_use() {
        let smoke = Shell::start(Mode::Smoke, None).expect("shell starts");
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
}
