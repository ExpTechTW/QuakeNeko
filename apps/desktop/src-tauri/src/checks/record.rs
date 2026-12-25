//! `QN_RECORD=1`: save the fixture frames that are missing, then exit.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use qn_core::Nslc;
use qn_engine::{
    DisplayOptions, EngineCommand, FrameMeta, HelicorderSpec, RowKind, RowMeta, RowSpec,
    TimeWindow, ViewportSpec, decode_frame, taiwan_bhz,
};
use tauri::Manager;

use super::{coverage_seconds, park_offscreen};
use crate::EXIT_CODE;
use crate::hub::ShellHub;
use crate::shell::Shell;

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

/// One recorded frame: its file, the view that draws it, and what makes a
/// held frame of that view fit to save.
struct Fixture {
    file: &'static str,
    /// The id of the view `show` sets.
    viewport: &'static str,
    show: EngineCommand,
    judge: fn(&[u8]) -> Option<Status>,
}

/// How a held frame looks as a fixture.
struct Status {
    /// Fit to save.
    met: bool,
    /// Until one is, the frame of the highest rank above zero is kept, to be
    /// saved when the wait is over.
    rank: f64,
    /// For the log.
    text: String,
}

/// The five fixtures, for the clock at `now`.
fn fixtures(now: f64) -> [Fixture; 5] {
    let nacb = || Nslc::new("TW", "NACB", "", "BHZ");
    let row = |nslc: Nslc, kind: RowKind| RowSpec {
        nslc,
        kind,
        spectro_window_s: None,
    };
    let taipei = DisplayOptions {
        utc_offset_secs: 28_800,
        filter: qn_engine::WaveFilter::None,
        axis_px_width: 0.0,
    };
    let view = |id: &str, rows: Vec<RowSpec>, window: TimeWindow, display: DisplayOptions| {
        EngineCommand::SetViewport(ViewportSpec {
            id: id.into(),
            rows,
            window,
            px_width: 2_000.0,
            display,
        })
    };
    let taiwan = || -> Vec<RowSpec> {
        let waves = taiwan_bhz().into_iter();
        waves.map(|nslc| row(nslc, RowKind::Wave)).collect()
    };
    // The SeedLink tail does not cover a full 120 s: the last three minutes
    // stay on the live link. This is the newest window the archive has closed.
    let t1 = now - 240.0;
    let half_hour = TimeWindow::Fixed {
        t0: t1 - 30.0 * 60.0,
        t1,
    };
    [
        Fixture {
            file: "heli-6h.bin",
            viewport: "heli",
            show: EngineCommand::SetHelicorder(HelicorderSpec {
                id: "heli".into(),
                nslc: nacb(),
                line_s: 900.0,
                lines: 24,
                end: None,
                px_width: 1_200.0,
                display: taipei,
                kind: RowKind::Wave,
                spectro_window_s: None,
            }),
            judge: heli_status,
        },
        Fixture {
            file: "spectro-30m.bin",
            viewport: "spectro",
            show: view(
                "spectro",
                vec![
                    row(nacb(), RowKind::Spectrogram),
                    row(nacb(), RowKind::Wave),
                ],
                half_hour,
                DisplayOptions::default(),
            ),
            judge: spectro_status,
        },
        Fixture {
            file: "xy-30m.bin",
            viewport: "xy",
            show: view(
                "xy",
                vec![
                    row(nacb(), RowKind::Spectra),
                    row(nacb(), RowKind::ParticleMotion),
                ],
                half_hour,
                DisplayOptions::default(),
            ),
            judge: xy_status,
        },
        Fixture {
            file: "live-120s.bin",
            viewport: "live",
            show: view(
                "live",
                taiwan(),
                TimeWindow::Fixed { t0: t1 - 120.0, t1 },
                taipei,
            ),
            judge: |bytes| wave_status(bytes, 0.6),
        },
        Fixture {
            file: "archive-3h.bin",
            viewport: "span3h",
            show: view(
                "span3h",
                taiwan(),
                TimeWindow::Live {
                    span_s: 3.0 * 3_600.0,
                },
                taipei,
            ),
            judge: |bytes| wave_status(bytes, 0.95),
        },
    ]
}

/// The view's span, if it has one, and the seconds of it a row holds.
fn held_of(meta: &FrameMeta, row: &RowMeta) -> Option<(f64, f64)> {
    let span = meta.t1 - meta.t0;
    (span.is_finite() && span > 0.0).then(|| (coverage_seconds(&row.coverage, "held"), span))
}

/// The eight wave rows, each holding `share` of the view.
fn wave_status(bytes: &[u8], share: f64) -> Option<Status> {
    let (meta, _) = decode_frame(bytes).ok()?;
    if meta.rows.len() != 8 || meta.rows.iter().any(|row| row.mode != "columns") {
        return None;
    }
    let (mut held, mut span) = (f64::MAX, 0.0);
    for row in &meta.rows {
        let (row_held, row_span) = held_of(&meta, row)?;
        (held, span) = (held.min(row_held), row_span);
    }
    Some(Status {
        met: bytes.len() <= RECORD_BYTES && held >= span * share,
        rank: 0.0,
        text: format!("held={held:.1}/{span:.1}s"),
    })
}

/// Every helicorder line except the newest [`HELI_OPEN_LINES`] has a finite
/// column; else the more lines have one the better.
fn heli_status(bytes: &[u8]) -> Option<Status> {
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
    let with_data = filled.iter().filter(|line| **line).count();
    let fits = bytes.len() <= RECORD_BYTES;
    Some(Status {
        met: fits && filled[..lines - HELI_OPEN_LINES].iter().all(|line| *line),
        rank: if fits { with_data as f64 } else { 0.0 },
        text: format!(
            "lines={with_data}/24 half={} now_line={:?}",
            heli.half, heli.now_line
        ),
    })
}

/// The spectrogram row has its grid and holds [`SPECTRO_HELD`] of the view;
/// else the more it holds the better.
fn spectro_status(bytes: &[u8]) -> Option<Status> {
    let (meta, _) = decode_frame(bytes).ok()?;
    let row = meta.rows.iter().find(|row| row.mode == "spectrogram")?;
    let payload = row.grid.as_ref()?.has_payload;
    let (held, span) = held_of(&meta, row)?;
    let fits = bytes.len() <= RECORD_BYTES;
    Some(Status {
        met: fits && payload && held >= span * SPECTRO_HELD,
        rank: if fits { held } else { 0.0 },
        text: format!("held={held:.1}/{span:.1}s payload={payload}"),
    })
}

/// Both the spectra and the particle-motion row have points.
fn xy_status(bytes: &[u8]) -> Option<Status> {
    let (meta, _) = decode_frame(bytes).ok()?;
    let [first, second] = meta.rows.as_slice() else {
        return None;
    };
    let of_kind = |kind: &str| {
        [first, second]
            .into_iter()
            .find(|row| row.xy.as_ref().is_some_and(|xy| xy.kind == kind))
            .filter(|row| row.mode == "xy")
    };
    let (spectra, particle) = (of_kind("spectra")?, of_kind("particle")?);
    let axes = spectra.xy.as_ref()?;
    Some(Status {
        met: bytes.len() <= RECORD_BYTES && spectra.count > 0 && particle.count > 0,
        rank: 0.0,
        text: format!(
            "spectra={} particle={} x={:.4}..{:.4}",
            spectra.count, particle.count, axes.x_min, axes.x_max
        ),
    })
}

fn fixture_present(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.len() > 0)
}

/// A fixture still to be saved.
struct Wanted {
    file: &'static str,
    viewport: &'static str,
    judge: fn(&[u8]) -> Option<Status>,
    met: bool,
    rank: f64,
    frame: Option<Vec<u8>>,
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
        let code = match handle.try_state::<Arc<ShellHub>>() {
            Some(hub) => record(&hub.live, &record_dir()),
            None => 1,
        };
        EXIT_CODE.store(code, Ordering::SeqCst);
        handle.exit(code);
    });
}

/// Saves the fixtures missing from `dir`; the exit code.
fn record(shell: &Shell, dir: &Path) -> i32 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |dur| dur.as_secs_f64());
    let mut wanted = Vec::new();
    for fixture in fixtures(now) {
        if fixture_present(&dir.join(fixture.file)) {
            eprintln!("record: keeping {}", fixture.file);
            continue;
        }
        if shell.engine.send(fixture.show).is_err() {
            eprintln!("record: failed to set viewports");
            return 1;
        }
        wanted.push(Wanted {
            file: fixture.file,
            viewport: fixture.viewport,
            judge: fixture.judge,
            met: false,
            rank: 0.0,
            frame: None,
        });
    }
    let deadline = Instant::now() + RECORD_TIMEOUT;
    let mut last_log = Instant::now();
    while Instant::now() < deadline && wanted.iter().any(|w| !w.met) {
        thread::sleep(Duration::from_millis(500));
        let log = last_log.elapsed() >= Duration::from_secs(15);
        if log {
            last_log = Instant::now();
        }
        for w in wanted.iter_mut().filter(|w| !w.met) {
            let frame = shell.held_frame(w.viewport);
            let status = frame.as_deref().and_then(w.judge);
            if log || status.as_ref().is_some_and(|status| status.met) {
                eprintln!(
                    "record: {} {} ({} bytes)",
                    w.file,
                    status.as_ref().map_or("not ready", |status| &status.text),
                    frame.as_ref().map_or(0, Vec::len)
                );
            }
            if let Some(status) = status
                && (status.met || status.rank > w.rank)
            {
                (w.met, w.rank, w.frame) = (status.met, status.rank, frame);
            }
        }
    }
    if let Err(err) = std::fs::create_dir_all(dir) {
        eprintln!("record: cannot create {}: {err}", dir.display());
        return 1;
    }
    let mut code = 0;
    for w in wanted {
        if !w.met {
            eprintln!("record: {} timed out", w.file);
            code = 1;
        }
        if let Some(frame) = w.frame
            && !write_record(&dir.join(w.file), &frame)
        {
            code = 1;
        }
    }
    if code == 0 && std::fs::write(dir.join("README.md"), RECORD_README).is_err() {
        code = 1;
    }
    code
}

fn write_record(path: &Path, bytes: &[u8]) -> bool {
    match std::fs::write(path, bytes) {
        Ok(()) => {
            eprintln!("record: wrote {} ({} bytes)", path.display(), bytes.len());
            true
        }
        Err(err) => {
            eprintln!("record: cannot write {}: {err}", path.display());
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each checked-in fixture is one its own view would save, and no other
    /// view takes it for its own.
    #[test]
    fn the_checked_in_frames_are_fit_to_save() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../e2e/fixtures");
        let all = fixtures(1.7e9);
        for (n, fixture) in all.iter().enumerate() {
            let bytes = std::fs::read(dir.join(fixture.file)).expect(fixture.file);
            let status = (fixture.judge)(&bytes).expect(fixture.file);
            assert!(status.met, "{}: {}", fixture.file, status.text);
            for (m, other) in all.iter().enumerate() {
                // Both wave views draw the same eight rows.
                let same = n == m || (n >= 3 && m >= 3);
                assert_eq!((other.judge)(&bytes).is_some(), same, "{}", other.file);
            }
            assert!((fixture.judge)(&bytes[..bytes.len() - 1]).is_none());
        }
    }
}
