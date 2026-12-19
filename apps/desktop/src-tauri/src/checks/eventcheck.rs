//! `QN_EVENTCHECK=1`: pick, locate and measure the 2026-11-08 event, then exit.

use std::collections::BTreeSet;
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use qn_core::Nslc;
use qn_engine::{EngineCommand, decode_frame, taiwan_bhz};
use serde_json::Value;
use tauri::Manager;

use super::{coverage_seconds, park_offscreen};
use crate::hub::ShellHub;
use crate::notice::ANALYZE_VIEWPORT;
use crate::shell::Shell;
use crate::{EXIT_CODE, lock};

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

/// No magnitude run waits or measures (it is not `pending`: it locks
/// nothing).
fn measuring_clear(event: &Value) -> bool {
    event.get("measuring").is_none_or(Value::is_null)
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
    shell
        .retained_notice("event")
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
    let notice = shell.retained_notice("stations");
    let Some(list) = notice
        .as_deref()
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
    let notice = shell.retained_notice("problem")?;
    let message = notice.get("message")?.as_str()?;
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

/// Drives auto-pick, locate and magnitudes on the 2026-11-08 window.
/// The window stays ordered in, off-screen. The shell was started like the
/// real app, including the cache directory that holds the extracted models.
pub(crate) fn arm_eventcheck(app: &tauri::App) {
    let _ignored = park_offscreen(app);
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
    // The location measures the magnitudes (and a desk measures them again
    // once their inputs change): no command, only the wait.
    let event = match wait_event(shell, deadline, "magnitudes", |_shell, event| {
        pending_clear(event) && measuring_clear(event) && magnitude_line(event).is_some()
    }) {
        Ok(event) => event,
        Err(_) => return 1,
    };
    finish_eventcheck(&event, started)
}
