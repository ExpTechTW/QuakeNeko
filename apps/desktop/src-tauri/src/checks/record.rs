//! `QN_RECORD=1`: save the fixture frames that are missing, then exit.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use qn_core::Nslc;
use qn_engine::{
    DisplayOptions, EngineCommand, HelicorderSpec, RowKind, RowSpec, TimeWindow, ViewportSpec,
    decode_frame, taiwan_bhz,
};
use tauri::Manager;

use super::{coverage_seconds, park_offscreen};
use crate::hub::ShellHub;
use crate::{EXIT_CODE, lock};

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
fixtures that are already there. The JSON of the `xy-30m.bin` recorded before
the XY rows took units was edited in place, its samples untouched: the axis
keys became `axis.psd_counts`, `axis.east_counts` and `axis.north_counts`, each
row gained `\"units\": \"counts\"`, and the tick lists the engine no longer sends
were dropped. Delete the file and record again to replace it.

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
pub(crate) fn arm_record(app: &tauri::App) {
    let _ignored = park_offscreen(app);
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
