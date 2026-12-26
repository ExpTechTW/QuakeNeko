//! The auto monitor through the engine actor, offline:
//!
//! - a replay of the 2026-09-28 M5.0 off Hualien
//!   (`qn-pipeline/tests/fixtures/gdms_m5.mseed`, 23 CWA stations) from a
//!   mock FDSN, with station sensitivities from the fixture's RESP files: one
//!   final automatic event, its file under `auto/replay/`, one alert at a
//!   threshold below its ML and none above, and notice shapes as
//!   `src/engine/client.ts` declares them;
//! - live cycles over mock SeedLink data: `no_data`, exclusions, start/stop;
//! - restore at startup, a new window applied live, and `open_auto_event`
//!   in the live engine and, from the stored file, in a manual one;
//! - the startup from the settings store: configure, then start with
//!   `autostart`, once per engine (docs/STATE.md, "Startup").

mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError};
use qn_core::{
    Event, Hypocenter, MagType, Magnitude, Nslc, Origin, Phase, Pick, ResponseUnits, Station, Trace,
};
use qn_engine::{
    AutoEventItem, ClockSpec, ConfigCommand, Engine, EngineClock, EngineCommand, EngineConfig,
    EngineEvent, EventSource, EventView, FetchLimits, ManualClock, MonitorScanView,
    MonitorSettings, MonitorState, MonitorView, RowState, SharedState, auto_file_name,
    write_auto_event,
};
use qn_pipeline::realtime::{AutoEvent, EventStatus, ReportKind, parse_auto_event_xml};
use qn_pipeline::resp::{RespSet, attach_responses};

use common::{HttpReply, MockHttp, MockSeedlink, sl_packets};

fn manifest() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn pipeline_fixtures() -> PathBuf {
    manifest().join("../qn-pipeline/tests/fixtures")
}

fn test_config(events_dir: Option<PathBuf>) -> EngineConfig {
    EngineConfig {
        tick: Duration::from_millis(20),
        workers: 4,
        limits: FetchLimits {
            backoff_initial_secs: 0.05,
            backoff_max_secs: 0.2,
            ..FetchLimits::default()
        },
        connect_timeout: Duration::from_secs(5),
        seedlink_timeout: Duration::from_secs(60),
        seedlink_keepalive: Duration::ZERO,
        reconnect_min: Duration::from_secs(30),
        reconnect_max: Duration::from_secs(30),
        fdsn_timeout: Duration::from_secs(10),
        discover_timeout: Duration::from_secs(5),
        problem_interval: Duration::from_secs(60),
        data_dir: None,
        // Refused at once, so the suite never calls USGS.
        catalog_url: Some("http://127.0.0.1:1".into()),
        events_dir,
        offline: false,
        auto_build_tables3d: false,
        job_delay: Duration::ZERO,
        step_delay: Duration::ZERO,
        ..EngineConfig::default()
    }
}

fn temp_events_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "qn-engine-monitor-{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// Every notice until `done` accepts one (included), or the timeout.
fn collect_until(
    rx: &Receiver<EngineEvent>,
    timeout: Duration,
    mut done: impl FnMut(&EngineEvent) -> bool,
) -> Vec<EngineEvent> {
    let deadline = Instant::now() + timeout;
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(30)) {
            Ok(EngineEvent::Frame(_)) => {}
            Ok(event) => {
                let stop = done(&event);
                seen.push(event);
                if stop {
                    return seen;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let last_monitor = seen.iter().rev().find_map(|e| match e {
        EngineEvent::Monitor(v) => Some(v.clone()),
        _ => None,
    });
    let problems: Vec<&String> = seen
        .iter()
        .filter_map(|e| match e {
            EngineEvent::Problem { message } => Some(message),
            _ => None,
        })
        .collect();
    panic!("timed out; last monitor view {last_monitor:?}, problems {problems:?}");
}

fn monitor_views(events: &[EngineEvent]) -> Vec<&MonitorView> {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::Monitor(v) => Some(v),
            _ => None,
        })
        .collect()
}

fn auto_lists(events: &[EngineEvent]) -> Vec<&Vec<AutoEventItem>> {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::AutoEvents(items) => Some(items),
            _ => None,
        })
        .collect()
}

fn alerts(events: &[EngineEvent]) -> Vec<&AutoEventItem> {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::MonitorAlert(item) => Some(item),
            _ => None,
        })
        .collect()
}

fn event_views(events: &[EngineEvent]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, EngineEvent::EventChanged(_)))
        .count()
}

fn sorted_keys(value: &serde_json::Value) -> Vec<String> {
    let mut keys: Vec<String> = value
        .as_object()
        .expect("an object")
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

// ---------------------------------------------------------------- replay

/// 2026-09-28 18:20:00 UTC, the fixture's first sample.
fn m5_start() -> f64 {
    qn_core::time::from_ymdhms(2026, 9, 28, 18, 20, 0.0)
}

fn units(u: &ResponseUnits) -> String {
    match u {
        ResponseUnits::Displacement => "M".into(),
        ResponseUnits::Velocity => "M/S".into(),
        ResponseUnits::Acceleration => "M/S**2".into(),
        ResponseUnits::Other(s) => s.clone(),
    }
}

/// FDSN station text at channel level for the fixture's 87 channels: GDMS
/// coordinates and the RESP sensitivities in force at the event.
fn gdms_station_text() -> String {
    let csv = std::fs::read_to_string(manifest().join("../../assets/stations/GDMSstations.csv"))
        .expect("GDMS stations");
    let mut stations: Vec<Station> =
        qn_pipeline::stations::parse_station_csv(&csv, Some("TW")).expect("station csv");
    let resp = RespSet::load_dir(pipeline_fixtures().join("resp")).expect("RESP fixtures");
    assert_eq!(attach_responses(&mut stations, &resp), 87);
    let time = |t: Option<f64>| t.map(qn_core::time::format_fdsn).unwrap_or_default();
    let mut text = String::from(
        "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n",
    );
    for s in stations.iter().filter(|s| !s.channels.is_empty()) {
        for c in &s.channels {
            text.push_str(&format!(
                "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|sensor|{}|{}|{}|100|{}|{}\n",
                s.id.net,
                s.id.sta,
                c.loc,
                c.cha,
                s.lat,
                s.lon,
                s.elev_m,
                c.depth_m,
                c.azimuth,
                c.dip,
                c.sensitivity.map(|v| v.to_string()).unwrap_or_default(),
                c.sensitivity_freq
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
                units(&c.units),
                time(c.start),
                time(c.end),
            ));
        }
    }
    text
}

struct ReplayRun {
    events: Vec<EngineEvent>,
    dir: PathBuf,
    channels: Vec<Nslc>,
    samples_in_store: usize,
}

/// Connects a mock source streaming the fixture's channels, replays
/// 18:20:00–18:22:00 at 1000× with `notify_magnitude` = `threshold`, and
/// collects every notice until the replay has finished.
fn run_m5_replay(threshold: f64, tag: &str) -> ReplayRun {
    let bytes = std::fs::read(pipeline_fixtures().join("gdms_m5.mseed")).expect("fixture");
    let traces = qn_mseed::read_traces(&bytes).expect("fixture decodes");
    let mut channels: Vec<Nslc> = traces.iter().map(|t| t.nslc.clone()).collect();
    channels.sort();
    channels.dedup();
    assert_eq!(channels.len(), 87);
    let payload = Arc::new(bytes);
    let stations = gdms_station_text();
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("dataselect") {
            HttpReply::bytes(200, "application/vnd.fdsn.mseed", payload.as_ref().clone())
        } else if req.target.contains("station") {
            HttpReply::text(200, &stations)
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    let dir = temp_events_dir(tag);
    let t0 = m5_start();
    let clock = Arc::new(ManualClock::new(t0 + 3600.0));
    let eng = Engine::spawn(
        test_config(Some(dir.clone())),
        clock as Arc<dyn EngineClock>,
    );
    let rx = eng.events();
    eng.send(common::connect(common::seedlink_source(
        "gdms",
        &seedlink.addr,
        &http.url,
        false,
        channels.clone(),
    )))
    .unwrap();
    let mut events = collect_until(&rx, Duration::from_secs(20), |e| {
        matches!(e, EngineEvent::StationsUpdated { .. })
    });
    eng.send(EngineCommand::MonitorConfigure(MonitorSettings {
        step_s: 15.0,
        window_s: 240.0,
        notify_magnitude: threshold,
        ..MonitorSettings::default()
    }))
    .unwrap();
    eng.send(EngineCommand::MonitorReplay {
        t0,
        t1: t0 + 120.0,
        speed: 1000.0,
    })
    .unwrap();
    events.extend(collect_until(&rx, Duration::from_secs(240), |e| {
        matches!(e, EngineEvent::Monitor(v)
            if v.replay.is_some() && matches!(v.state, MonitorState::Stopped | MonitorState::Error))
    }));
    let samples_in_store = channels.iter().map(|n| eng.samples(n).unwrap()).sum();
    eng.shutdown();
    ReplayRun {
        events,
        dir,
        channels,
        samples_in_store,
    }
}

#[test]
fn replaying_the_m5_makes_one_final_event_its_file_and_one_alert() {
    let t0 = m5_start();
    let run = run_m5_replay(1.0, "alert");
    let views = monitor_views(&run.events);
    let last = *views.last().unwrap();
    assert_eq!(last.state, MonitorState::Stopped, "{last:?}");
    assert!(last.error.is_none(), "{:?}", last.error);
    let replay = last.replay.as_ref().unwrap();
    assert_eq!((replay.t0, replay.t1), (t0, t0 + 120.0));
    assert!(replay.now >= t0 + 120.0, "ran past t1: {}", replay.now);
    // Every station of the fixture is a 3-C monitor station.
    assert_eq!(last.stations_total, 23);
    let running: Vec<&&MonitorView> = views
        .iter()
        .filter(|v| v.replay.is_some() && v.last_cycle_at.is_some())
        .collect();
    assert!(!running.is_empty());
    assert!(
        running
            .iter()
            .any(|v| v.stations_live == 23 && v.state == MonitorState::Running)
    );
    assert!(last.cycle_ms.is_some_and(|ms| ms >= 0.0));
    assert!(last.lag_s.is_some_and(f64::is_finite));
    assert!(last.picks_10m > 20, "{}", last.picks_10m);
    eprintln!(
        "replay: last cycle at {:?}, {:.0} ms, lag {:?} s, {} picks in 10 min",
        last.last_cycle_at.map(qn_core::time::format_iso),
        last.cycle_ms.unwrap_or(f64::NAN),
        last.lag_s,
        last.picks_10m
    );

    // Exactly one event, final, listed (only the replay's) and on disk.
    let lists = auto_lists(&run.events);
    let items = *lists.last().unwrap();
    assert_eq!(items.len(), 1, "{items:#?}");
    let item = &items[0];
    assert_eq!(item.status, EventStatus::Final);
    assert!(item.revision >= 2);
    assert!(item.picks >= 20 && item.stations >= 12, "{item:?}");
    let origin = &item.origin;
    assert!(
        (origin.lat - 23.74).abs() < 0.1 && (origin.lon - 121.81).abs() < 0.1,
        "{origin:?}"
    );
    assert!(
        (origin.time - (t0 + 45.1)).abs() < 1.5,
        "{}",
        origin.time - t0
    );
    let magnitude = item.magnitude.as_ref().expect("an ML");
    assert_eq!(magnitude.mag_type, "ML");
    assert!(
        magnitude.value > 3.5 && magnitude.value < 6.5,
        "{magnitude:?}"
    );
    let path = PathBuf::from(item.path.as_deref().expect("written"));
    let replay_dir = run.dir.join("auto").join("replay");
    assert_eq!(path.parent(), Some(replay_dir.as_path()));
    assert_eq!(path.extension().and_then(|s| s.to_str()), Some("xml"));
    let file = std::fs::read_to_string(&path).expect("the event file");
    assert!(file.contains("xmlns=\"http://quakeml.org/xmlns/bed/1.2\""));
    assert!(file.contains("label=\"初報\""));
    assert!(file.contains("label=\"更正報\""));
    assert!(file.contains("label=\"最終報\""));
    assert!(file.contains("<qn:delta "));
    let back = parse_auto_event_xml(&file).expect("an automatic event XML file");
    assert_eq!(back.id, item.id);
    assert_eq!(back.status, EventStatus::Final);
    assert!(
        back.revisions.len() >= 3
            && back.revisions.first().map(|r| r.kind) == Some(ReportKind::Initial)
            && back.revisions.iter().any(|r| r.kind == ReportKind::Update)
            && back.revisions.last().map(|r| r.kind) == Some(ReportKind::Final),
        "revisions: {:?}",
        back.revisions
    );
    assert_eq!(
        path.file_name().unwrap().to_str(),
        Some(auto_file_name(&back).as_str())
    );
    let written: Vec<_> = std::fs::read_dir(&replay_dir).unwrap().flatten().collect();
    assert_eq!(written.len(), 1, "one file for the one event");
    let live_files = std::fs::read_dir(run.dir.join("auto"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|k| k.is_file()))
        .count();
    assert_eq!(live_files, 0, "a replay never writes the live folder");
    eprintln!(
        "replay event {} {:?}: {} {:.4} {:.4} {:.1} km, {} {:.2}, {} picks / {} stations, r{}",
        item.id,
        item.status,
        qn_core::time::format_iso(origin.time),
        origin.lat,
        origin.lon,
        origin.depth_km,
        magnitude.mag_type,
        magnitude.value,
        item.picks,
        item.stations,
        item.revision
    );

    // One alert, for that event, at 1.0 ≤ its ML.
    let alerted = alerts(&run.events);
    assert_eq!(alerted.len(), 1, "{alerted:#?}");
    assert_eq!(alerted[0].id, item.id);
    assert!(alerted[0].magnitude.as_ref().unwrap().value >= 1.0);

    // Shapes, field for field with client.ts.
    let view = serde_json::to_value(last).unwrap();
    assert_eq!(
        sorted_keys(&view),
        [
            "busy",
            "cycle_ms",
            "error",
            "events_today",
            "lag_s",
            "last_cycle_at",
            "picks_10m",
            "replay",
            "state",
            "stations_live",
            "stations_total",
            "teleseisms"
        ]
    );
    assert_eq!(view["state"], "stopped");
    assert_eq!(sorted_keys(&view["replay"]), ["now", "t0", "t1"]);
    let entry = serde_json::to_value(item).unwrap();
    assert_eq!(
        sorted_keys(&entry),
        [
            "created_at",
            "id",
            "magnitude",
            "origin",
            "path",
            "picks",
            "place",
            "revision",
            "stations",
            "status",
            "updated_at"
        ]
    );
    assert_eq!(entry["status"], "final");
    assert_eq!(
        sorted_keys(&entry["magnitude"]),
        ["lower_bound", "type", "value"]
    );
    assert_eq!(
        sorted_keys(&entry["origin"]),
        [
            "depth_fixed",
            "depth_km",
            "depth_source",
            "lat",
            "lon",
            "quality",
            "rms",
            "time"
        ]
    );
    assert!(entry["place"].is_null());
    assert!(!entry.to_string().contains("NaN"));

    // The monitor never touched the current event or the live store.
    assert_eq!(
        event_views(&run.events),
        0,
        "no event notice while replaying"
    );
    assert_eq!(run.samples_in_store, 0, "{} channels", run.channels.len());
    let _ = std::fs::remove_dir_all(&run.dir);
}

#[test]
fn a_threshold_above_the_magnitude_never_alerts() {
    let run = run_m5_replay(9.0, "quiet");
    let items = *auto_lists(&run.events).last().unwrap();
    let finals: Vec<&AutoEventItem> = items
        .iter()
        .filter(|i| i.status == EventStatus::Final)
        .collect();
    assert_eq!(finals.len(), 1, "{items:#?}");
    assert!(finals[0].magnitude.as_ref().is_some_and(|m| m.value < 9.0));
    assert!(alerts(&run.events).is_empty());
    let _ = std::fs::remove_dir_all(&run.dir);
}

// ---------------------------------------------------------------- live

/// A noisy trace over `[t0, t1)` at 20 Hz.
fn noise(nslc: &Nslc, t0: f64, t1: f64, seed: u64) -> Trace {
    let n = ((t1 - t0) * 20.0).round() as usize;
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let data = (0..n)
        .map(|_| {
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((x >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 200.0
        })
        .collect();
    Trace::new(nslc.clone(), t0, 20.0, data)
}

fn bh(sta: &str) -> [Nslc; 3] {
    ["BHZ", "BHN", "BHE"].map(|cha| Nslc::new("TW", sta, "", cha))
}

/// FDSN station text (station level) for `codes` around Hualien.
fn station_rows(codes: &[&str]) -> String {
    codes
        .iter()
        .enumerate()
        .map(|(k, sta)| {
            format!(
                "TW|{sta}|{}|{}|100|{sta}|2000-01-01T00:00:00|\n",
                23.5 + 0.1 * k as f64,
                121.3 + 0.05 * k as f64
            )
        })
        .collect()
}

const NOW: f64 = 1_800_000_000.0;

#[test]
fn live_cycles_report_no_data_follow_exclusions_and_stop() {
    let codes = ["AAA", "BBB", "CCC", "DDD", "EEE"];
    let channels: Vec<Nslc> = codes.iter().flat_map(|c| bh(c)).collect();
    // Only the first three stations stream.
    let live: Vec<Trace> = codes[..3]
        .iter()
        .flat_map(|c| bh(c))
        .enumerate()
        .map(|(k, n)| noise(&n, NOW - 120.0, NOW - 5.0, k as u64))
        .collect();
    let seedlink = MockSeedlink::spawn(None, sl_packets(&common::encode_traces(&live), 1));
    let rows = station_rows(&codes);
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("station") {
            HttpReply::text(200, &rows)
        } else {
            HttpReply::empty(204)
        }
    }));
    let clock = Arc::new(ManualClock::new(NOW));
    let eng = Engine::spawn(test_config(None), clock as Arc<dyn EngineClock>);
    let rx = eng.events();
    eng.send(common::connect(common::seedlink_source(
        "mock",
        &seedlink.addr,
        &http.url,
        false,
        channels.clone(),
    )))
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline
        && !live
            .iter()
            .all(|t| eng.samples(&t.nslc).unwrap() == t.len())
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        live.iter()
            .all(|t| eng.samples(&t.nslc).unwrap() == t.len())
    );

    let mut events = collect_until(
        &rx,
        Duration::from_secs(5),
        |e| matches!(e, EngineEvent::Monitor(v) if v.stations_live == 3),
    );
    let stopped = *monitor_views(&events).last().unwrap();
    assert_eq!(stopped.state, MonitorState::Stopped);
    assert_eq!((stopped.stations_live, stopped.stations_total), (3, 5));

    eng.send(EngineCommand::MonitorConfigure(MonitorSettings {
        step_s: 15.0,
        window_s: 240.0,
        ..MonitorSettings::default()
    }))
    .unwrap();
    eng.send(EngineCommand::MonitorStart).unwrap();
    events.extend(collect_until(
        &rx,
        Duration::from_secs(60),
        |e| matches!(e, EngineEvent::Monitor(v) if v.last_cycle_at.is_some()),
    ));
    let cycled = *monitor_views(&events).last().unwrap();
    assert_eq!(cycled.state, MonitorState::NoData, "{cycled:?}");
    assert_eq!((cycled.stations_live, cycled.stations_total), (3, 5));
    assert_eq!(cycled.last_cycle_at, Some(NOW));
    assert!(cycled.cycle_ms.is_some_and(|ms| ms > 0.0));
    let lag = cycled.lag_s.expect("a lag");
    assert!((lag - 5.0).abs() < 1e-6, "now − data end, {lag}");
    assert!(cycled.error.is_none() && cycled.replay.is_none());
    assert_eq!(cycled.events_today, 0);

    // Exclusions apply at once.
    eng.send(EngineCommand::MonitorConfigure(MonitorSettings {
        exclude: vec!["TW.AAA".into(), "tw.ddd".into()],
        ..MonitorSettings::default()
    }))
    .unwrap();
    events.extend(collect_until(
        &rx,
        Duration::from_secs(5),
        |e| matches!(e, EngineEvent::Monitor(v) if v.stations_total == 3),
    ));
    let excluded = *monitor_views(&events).last().unwrap();
    assert_eq!(excluded.stations_live, 2);
    assert_eq!(excluded.state, MonitorState::NoData);

    eng.send(EngineCommand::MonitorStop).unwrap();
    events.extend(collect_until(
        &rx,
        Duration::from_secs(5),
        |e| matches!(e, EngineEvent::Monitor(v) if v.state == MonitorState::Stopped),
    ));
    assert_eq!(
        event_views(&events),
        0,
        "the monitor never touches the event"
    );
    eng.shutdown();
}

// ---------------------------------------------------------------- delayed live

/// How each component is delivered: how far behind the clock a "record" is
/// released after its last sample, and how long a record is, s (Z, N/1, E/2).
/// Like EarthScope's relay of TW data: about a minute behind, the
/// components at different times, whole records at once.
const DELIVERY: [(f64, f64); 3] = [(50.0, 8.0), (58.0, 15.0), (66.0, 25.0)];

/// One released record: its channel, samples, release time and packets.
struct Release {
    at: f64,
    nslc: Nslc,
    samples: usize,
    packets: Vec<Vec<u8>>,
}

/// The fixture cut into per-component records, each released `DELIVERY`
/// (plus 0–8 s per station) after its last sample, in release order.
fn delayed_records(traces: &[Trace]) -> Vec<Release> {
    let mut stations: Vec<&str> = traces.iter().map(|t| t.nslc.sta.as_str()).collect();
    stations.sort_unstable();
    stations.dedup();
    let mut seq = 1u32;
    let mut out = Vec::new();
    for t in traces {
        let comp = match t.nslc.cha.as_bytes().last() {
            Some(b'Z') => 0,
            Some(b'N' | b'1') => 1,
            _ => 2,
        };
        let (delay, record_s) = DELIVERY[comp];
        let jitter = 2.0 * (stations.binary_search(&t.nslc.sta.as_str()).unwrap() % 5) as f64;
        let per = (record_s * t.rate).round() as usize;
        for (k, chunk) in t.data.chunks(per).enumerate() {
            let piece = Trace::new(
                t.nslc.clone(),
                t.start + (k * per) as f64 / t.rate,
                t.rate,
                chunk.to_vec(),
            );
            let records = common::encode_traces(std::slice::from_ref(&piece));
            seq += (records.len() / 512) as u32;
            out.push(Release {
                at: piece.end_exclusive() + delay + jitter,
                nslc: t.nslc.clone(),
                samples: piece.len(),
                packets: sl_packets(&records, seq),
            });
        }
    }
    out.sort_by(|a, b| a.at.total_cmp(&b.at));
    out
}

#[test]
fn a_source_a_minute_behind_with_staggered_components_stays_live_and_picks() {
    let bytes = std::fs::read(pipeline_fixtures().join("gdms_m5.mseed")).expect("fixture");
    let traces = qn_mseed::read_traces(&bytes).expect("fixture decodes");
    let mut channels: Vec<Nslc> = traces.iter().map(|t| t.nslc.clone()).collect();
    channels.sort();
    channels.dedup();
    let releases = delayed_records(&traces);
    let stations = gdms_station_text();
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("station") {
            HttpReply::text(200, &stations)
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn_streaming();
    let t0 = m5_start();
    // Cycles every 15 s from 18:20:45; the M5's origin is 18:20:44.86.
    let start = t0 + 45.0;
    let clock = Arc::new(ManualClock::new(start));
    let eng = Engine::spawn(
        test_config(None),
        Arc::clone(&clock) as Arc<dyn EngineClock>,
    );
    let rx = eng.events();
    eng.send(common::connect(common::seedlink_source(
        "gdms",
        &seedlink.addr,
        &http.url,
        false,
        channels.clone(),
    )))
    .unwrap();
    let mut events = collect_until(&rx, Duration::from_secs(20), |e| {
        matches!(e, EngineEvent::StationsUpdated { .. })
    });
    eng.send(EngineCommand::MonitorConfigure(MonitorSettings {
        step_s: 15.0,
        window_s: 240.0,
        ..MonitorSettings::default()
    }))
    .unwrap();
    eng.send(EngineCommand::MonitorStart).unwrap();

    let mut expected: std::collections::HashMap<Nslc, usize> = Default::default();
    let mut next = 0;
    let mut cycles: Vec<MonitorView> = Vec::new();
    for k in 0..=16 {
        let now = start + 15.0 * k as f64;
        // What has arrived by `now` is in the store before the clock gets there.
        while next < releases.len() && releases[next].at <= now {
            let r = &releases[next];
            seedlink.feed(r.packets.clone());
            *expected.entry(r.nslc.clone()).or_default() += r.samples;
            next += 1;
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        while !expected
            .iter()
            .all(|(n, &want)| eng.samples(n).unwrap() == want)
        {
            assert!(Instant::now() < deadline, "records not ingested by {k}");
            std::thread::sleep(Duration::from_millis(10));
        }
        clock.set(now);
        let seen = collect_until(
            &rx,
            Duration::from_secs(60),
            |e| matches!(e, EngineEvent::Monitor(v) if v.last_cycle_at == Some(now)),
        );
        cycles.push((*monitor_views(&seen).last().unwrap()).clone());
        events.extend(seen);
    }

    let total = cycles[0].stations_total;
    assert_eq!(total, 23, "one 3-C instrument per station");
    for (k, view) in cycles.iter().enumerate() {
        let now = start + 15.0 * k as f64;
        eprintln!(
            "{} live {}/{} lag {:?} picks {} {:?}",
            qn_core::time::format_iso(now),
            view.stations_live,
            view.stations_total,
            view.lag_s.map(|l| (l * 10.0).round() / 10.0),
            view.picks_10m,
            view.state
        );
        // Every station is live once its slowest component has arrived
        // (18:21:39), and stays live until its data are 180 s old (18:25:00).
        if k >= 4 {
            assert_eq!(view.stations_live, total, "cycle {k}: {view:?}");
            assert_eq!(view.state, MonitorState::Running, "cycle {k}");
        }
        // While records arrive, the data the cycle used end 66–99 s behind:
        // each station at its slowest component, never the freshest channel
        // (Z, 50–66 s behind).
        if (4..=7).contains(&k) {
            let lag = view.lag_s.expect("a lag");
            assert!((66.0..=99.0).contains(&lag), "cycle {k}: lag {lag}");
        }
    }
    // Picking keeps up with the records. PhaseNet commits a grid window
    // once it and the 3 s after it are in, and the instruments' data end
    // with their E records (25 s each): the windows holding the M5's
    // arrivals commit when the records to +100 s and +120 s arrive, so the
    // picks grow in two cycles (measured 0 → 33 → 35; three or more while
    // every cycle re-ran the newest 30 s).
    let picks: Vec<usize> = cycles.iter().map(|v| v.picks_10m).collect();
    let growing = picks.windows(2).filter(|w| w[1] > w[0]).count();
    assert!(growing >= 2, "picks per cycle {picks:?}");
    assert!(*picks.last().unwrap() > 20, "picks per cycle {picks:?}");

    // The M5 is found and final by 18:24:45 (240 s after its origin, about
    // 150–180 s of data after it).
    let items = *auto_lists(&events).last().expect("auto events");
    assert_eq!(items.len(), 1, "{items:#?}");
    let item = &items[0];
    assert_eq!(item.status, EventStatus::Final);
    let origin = &item.origin;
    assert!((origin.time - (t0 + 44.86)).abs() < 2.0, "{origin:?}");
    assert!(item.stations >= 15, "{} stations", item.stations);
    let magnitude = item.magnitude.as_ref().expect("an ML");
    assert_eq!(magnitude.mag_type, "ML");
    assert!((magnitude.value - 5.0).abs() < 0.6, "{magnitude:?}");
    assert_eq!(alerts(&events).len(), 1);
    assert_eq!(
        event_views(&events),
        0,
        "the monitor never touches the event"
    );
    eprintln!(
        "delayed live: {} picks / {} stations, ML {:.2}, picks per cycle {picks:?}",
        item.picks, item.stations, magnitude.value
    );
    eng.shutdown();
}

// ---------------------------------------------------------------- restore

fn auto_event(id: &str, origin: f64, status: EventStatus, stations: &[&str]) -> AutoEvent {
    let mut picks = Vec::new();
    for (k, sta) in stations.iter().enumerate() {
        let mut p = Pick::manual(
            Nslc::new("TW", sta, "", "BHZ"),
            Phase::P,
            origin + 5.0 + k as f64,
        );
        p.source = qn_core::PickSource::Ml("auto".into());
        picks.push(p);
    }
    picks.push(Pick::manual(
        Nslc::new("TW", stations[0], "", "BHN"),
        Phase::S,
        origin + 9.0,
    ));
    AutoEvent {
        id: id.into(),
        status,
        revision: 3,
        created_at: origin + 60.0,
        updated_at: origin + 90.0,
        event: Event {
            id: id.into(),
            picks,
            origin: Some(Origin {
                hypo: Hypocenter {
                    time: origin,
                    lat: 23.8,
                    lon: 121.6,
                    depth_km: 12.0,
                },
                rms: 0.25,
                quality: 'C',
                ..Default::default()
            }),
            magnitudes: vec![Magnitude {
                mag_type: MagType::ML,
                value: 4.0,
                uncertainty: 0.2,
                station_magnitudes: Vec::new(),
            }],
            cmt: None,
            wphase: None,
            comment: String::new(),
            detection: None,
        },
        revisions: Vec::new(),
    }
}

fn wait_event(rx: &Receiver<EngineEvent>, mut ready: impl FnMut(&EventView) -> bool) -> EventView {
    let events = collect_until(
        rx,
        Duration::from_secs(60),
        |e| matches!(e, EngineEvent::EventChanged(v) if ready(v)),
    );
    match events.into_iter().last() {
        Some(EngineEvent::EventChanged(view)) => *view,
        _ => unreachable!(),
    }
}

#[test]
fn startup_restores_without_alerting_a_new_window_applies_live_and_auto_events_open() {
    let dir = temp_events_dir("restore");
    let auto = dir.join("auto");
    let codes = ["AAA", "BBB", "CCC", "DDD"];
    // Open and older than the 1-hour (3600 s) window: final at startup.
    let old = auto_event("20270115070000.00", NOW - 4000.0, EventStatus::Open, &codes);
    // Open inside the 1-hour window: stays open until the window shrinks.
    let recent = auto_event(
        "20270115080440.00",
        NOW - 200.0,
        EventStatus::Open,
        &codes[..3],
    );
    // Out of the 7 days, and a replay's file: neither is listed.
    let ancient = auto_event(
        "20270107080000.00",
        NOW - 8.0 * 86_400.0,
        EventStatus::Final,
        &codes,
    );
    let replayed = auto_event(
        "20270115070000.00",
        NOW - 3600.0,
        EventStatus::Final,
        &codes,
    );
    for e in [&old, &recent, &ancient] {
        write_auto_event(&auto, &auto_file_name(e), e).unwrap();
    }
    write_auto_event(&auto.join("replay"), &auto_file_name(&replayed), &replayed).unwrap();

    let seedlink = MockSeedlink::spawn(None, Vec::new());
    let rows = station_rows(&codes);
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("station") {
            HttpReply::text(200, &rows)
        } else {
            HttpReply::empty(204)
        }
    }));
    let clock = Arc::new(ManualClock::new(NOW));
    let eng = Engine::spawn(
        test_config(Some(dir.clone())),
        clock as Arc<dyn EngineClock>,
    );
    let rx = eng.events();
    let mut events = collect_until(&rx, Duration::from_secs(5), |e| {
        matches!(e, EngineEvent::Monitor(_))
    });
    let lists = auto_lists(&events);
    assert_eq!(lists.len(), 1, "auto_events at startup");
    let ids: Vec<(&str, EventStatus)> =
        lists[0].iter().map(|i| (i.id.as_str(), i.status)).collect();
    assert_eq!(
        ids,
        [
            (recent.id.as_str(), EventStatus::Open),
            (old.id.as_str(), EventStatus::Final)
        ],
        "newest first, last 7 days, live folder only"
    );
    assert_eq!(
        lists[0][1].path.as_deref(),
        auto.join(auto_file_name(&old)).to_str()
    );
    let back =
        parse_auto_event_xml(&std::fs::read_to_string(auto.join(auto_file_name(&old))).unwrap())
            .unwrap();
    assert_eq!(back.status, EventStatus::Final, "the file was rewritten");
    let first = *monitor_views(&events).last().unwrap();
    assert_eq!(first.state, MonitorState::Stopped);
    assert_eq!(first.stations_total, 0, "no source yet");
    assert_eq!(
        first.events_today,
        usize::from(NOW - 200.0 >= qn_engine::local_midnight(NOW))
            + usize::from(NOW - 4000.0 >= qn_engine::local_midnight(NOW))
    );

    let streams: Vec<Nslc> = codes.iter().flat_map(|c| bh(c)).collect();
    eng.send(common::connect(common::seedlink_source(
        "mock",
        &seedlink.addr,
        &http.url,
        false,
        streams.clone(),
    )))
    .unwrap();

    // A shorter window applies without a start: the recent event is now
    // older than it and becomes final. Read-back events never alert.
    eng.send(EngineCommand::MonitorConfigure(MonitorSettings {
        window_s: 120.0,
        notify_magnitude: 2.0,
        ..MonitorSettings::default()
    }))
    .unwrap();
    events.extend(collect_until(&rx, Duration::from_secs(5), |e| {
        matches!(e, EngineEvent::AutoEvents(items) if items.iter().all(|i| i.status == EventStatus::Final))
    }));
    let back =
        parse_auto_event_xml(&std::fs::read_to_string(auto.join(auto_file_name(&recent))).unwrap())
            .unwrap();
    assert_eq!(back.status, EventStatus::Final);
    assert_eq!(
        back.revision, recent.revision,
        "finalizing is not a revision"
    );
    // A bad setting is refused and changes nothing.
    eng.send(EngineCommand::MonitorConfigure(MonitorSettings {
        step_s: 0.0,
        ..MonitorSettings::default()
    }))
    .unwrap();
    events.extend(collect_until(&rx, Duration::from_secs(5), |e| {
        matches!(e, EngineEvent::Problem { message } if message.contains("monitor settings refused"))
    }));
    assert!(
        alerts(&events).is_empty(),
        "read-back events count as alerted"
    );
    assert_eq!(event_views(&events), 0);

    // Opening one makes it the current event, unsaved and clean.
    eng.send(EngineCommand::OpenAutoEvent { id: old.id.clone() })
        .unwrap();
    let opened = wait_event(&rx, |v| !v.picks.is_empty());
    assert!(opened.path.is_none());
    assert_eq!(opened.auto_id.as_deref(), Some(old.id.as_str()));
    assert!(!opened.dirty);
    assert!(opened.reference.is_none());
    assert_eq!(opened.picks.len(), old.event.picks.len());
    assert_eq!(
        opened
            .picks
            .iter()
            .filter(|p| p.source == "Automatic" && p.method == "auto")
            .count(),
        codes.len()
    );
    let origin = opened.origin.as_ref().expect("the origin");
    assert_eq!(origin.time, Some(NOW - 4000.0));
    assert_eq!(opened.magnitudes.len(), 1);
    assert_eq!(opened.magnitudes[0].mag_type, "ML");
    assert_eq!(opened.magnitudes[0].value, Some(4.0));
    let scope = opened.scope.as_ref().expect("a scope");
    assert_eq!((scope.t0, scope.t1), (NOW - 4030.0, NOW - 3850.0));
    let expected: BTreeSet<String> = streams.iter().map(ToString::to_string).collect();
    let got: BTreeSet<String> = scope.channels.iter().cloned().collect();
    assert_eq!(got, expected, "every component of its stations");
    assert_eq!(
        opened.message.as_ref().map(|m| m.key.as_str()),
        Some("event.opened")
    );
    // An unknown id says so with the open-failure message.
    eng.send(EngineCommand::OpenAutoEvent { id: "nope".into() })
        .unwrap();
    let failed = wait_event(&rx, |v| {
        v.message
            .as_ref()
            .is_some_and(|m| m.key == "event.open_failed")
    });
    let message = failed.message.unwrap();
    assert_eq!(message.args.get("name").map(String::as_str), Some("nope"));
    assert_eq!(failed.picks.len(), opened.picks.len(), "the event is kept");
    assert_eq!(failed.auto_id, opened.auto_id);
    // The live engine opens from its monitor only: a file it did not read
    // back (older than 7 days) is no event to it.
    eng.send(EngineCommand::OpenAutoEvent {
        id: ancient.id.clone(),
    })
    .unwrap();
    let failed = wait_event(&rx, |v| {
        v.message.as_ref().is_some_and(|m| {
            m.key == "event.open_failed"
                && m.args.get("name").map(String::as_str) == Some(ancient.id.as_str())
        })
    });
    assert_eq!(
        failed
            .message
            .as_ref()
            .and_then(|m| m.args.get("text"))
            .map(String::as_str),
        Some(format!("no automatic event {}", ancient.id).as_str())
    );
    assert_eq!(failed.auto_id, opened.auto_id, "the event is kept");
    // Saving keeps the automatic id; a new event clears it.
    eng.send(EngineCommand::SaveEvent).unwrap();
    let saved = wait_event(&rx, |v| {
        v.message.as_ref().is_some_and(|m| m.key == "event.saved")
    });
    assert!(saved.path.is_some());
    assert_eq!(saved.auto_id, opened.auto_id);
    eng.send(EngineCommand::NewEvent).unwrap();
    let fresh = wait_event(&rx, |v| v.picks.is_empty());
    assert_eq!(fresh.auto_id, None);
    assert_eq!(fresh.events.len(), 2, "the automatic event stays");
    // Opening it again selects it instead of adding a copy.
    eng.send(EngineCommand::OpenAutoEvent { id: old.id.clone() })
        .unwrap();
    let again = wait_event(&rx, |v| v.current_id == opened.current_id);
    assert_eq!(again.events.len(), 2);
    assert_eq!(again.picks, saved.picks);
    eng.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

/// An STA/LTA coincidence wakes auto-locate before the next periodic cycle,
/// but not before the data reach the time the live PhaseNet commits the
/// trigger's picks (a cycle any earlier could not see them), and never
/// within 5 s of the last cycle; that cycle defers the next periodic one.
#[test]
fn sta_trigger_wakes_once_its_picks_can_commit_and_defers_next_30s_periodic_cycle() {
    let codes = ["AAA", "BBB", "CCC", "DDD"];
    let channels: Vec<Nslc> = codes.iter().flat_map(|c| bh(c)).collect();
    // 25 s of quiet baseline so STA/LTA is warmed up on start.
    let baseline: Vec<Trace> = codes
        .iter()
        .flat_map(|c| bh(c))
        .enumerate()
        .map(|(k, n)| noise(&n, NOW - 25.0, NOW, k as u64 + 1))
        .collect();
    let seedlink = MockSeedlink::spawn_streaming();
    let rows = station_rows(&codes);
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("station") {
            HttpReply::text(200, &rows)
        } else {
            HttpReply::empty(204)
        }
    }));
    let clock = Arc::new(ManualClock::new(NOW));
    let eng = Engine::spawn(
        test_config(None),
        Arc::clone(&clock) as Arc<dyn EngineClock>,
    );
    let rx = eng.events();
    eng.send(common::connect(common::seedlink_source(
        "mock",
        &seedlink.addr,
        &http.url,
        false,
        channels.clone(),
    )))
    .unwrap();
    collect_until(&rx, Duration::from_secs(10), |e| {
        matches!(e, EngineEvent::StationsUpdated { .. })
    });
    seedlink.feed(sl_packets(&common::encode_traces(&baseline), 1));
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline
        && !baseline
            .iter()
            .all(|t| eng.samples(&t.nslc).unwrap() == t.len())
    {
        std::thread::sleep(Duration::from_millis(10));
    }

    // Start with default settings (step_s = 30, window_s = 3600): cycle 1 runs at NOW.
    eng.send(EngineCommand::MonitorStart).unwrap();
    collect_until(
        &rx,
        Duration::from_secs(60),
        |e| matches!(e, EngineEvent::Monitor(v) if v.last_cycle_at == Some(NOW)),
    );

    // Feed an impulsive burst on 2 stations' Z channels at NOW + 2 s.
    let burst = |sta: &str| {
        let nslc = Nslc::new("TW", sta, "", "BHZ");
        let mut tr = noise(&nslc, NOW, NOW + 6.0, 99);
        for (i, sample) in tr.data[40..80].iter_mut().enumerate() {
            let dt = i as f64 / 20.0;
            *sample += (5000.0 * (2.0 * std::f64::consts::PI * 5.0 * dt).sin()) as f32;
        }
        tr
    };
    let trig_traces = vec![burst("AAA"), burst("BBB")];
    seedlink.feed(sl_packets(&common::encode_traces(&trig_traces), 100));
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline
        && !trig_traces
            .iter()
            .all(|t| eng.samples(&t.nslc).unwrap() >= 500 + t.len())
    {
        std::thread::sleep(Duration::from_millis(10));
    }

    // The trigger (NOW + 2 s) can be committed once the data reach the end
    // of PhaseNet's 15.01 s grid window holding it plus 3 s: NOW + 28.53 s.
    // The packets arrived (engine clock NOW) ending between NOW + 2 s and
    // NOW + 6 s, so the cycle is due between NOW + 22.5 s and NOW + 26.6 s.
    let stride = 15.01;
    let commit = ((NOW + 2.0) / stride).floor() * stride + 30.0 + 3.0;
    assert!((commit - NOW - 28.53).abs() < 0.01);
    let quiet_until = |t: f64, why: &str| {
        clock.set(t);
        std::thread::sleep(Duration::from_millis(120));
        while let Ok(ev) = rx.try_recv() {
            if let EngineEvent::Monitor(v) = ev {
                assert_eq!(v.last_cycle_at, Some(NOW), "{why}");
            }
        }
    };
    // At NOW + 4 s (< 5 s min interval), the STA trigger must NOT fire yet.
    quiet_until(NOW + 4.0, "must respect 5 s min interval");
    // At NOW + 6 s and NOW + 20 s PhaseNet could not commit the trigger yet.
    quiet_until(NOW + 6.0, "the trigger's picks are not committed yet");
    quiet_until(NOW + 20.0, "the trigger's picks are not committed yet");

    // At NOW + 27 s, before the periodic NOW + 30 s, the trigger's cycle runs.
    clock.set(NOW + 27.0);
    collect_until(
        &rx,
        Duration::from_secs(60),
        |e| matches!(e, EngineEvent::Monitor(v) if v.last_cycle_at == Some(NOW + 27.0)),
    );

    // Because that cycle finished at NOW + 27 s, the next periodic 30 s cycle
    // is pushed back to NOW + 57 s (so NOW + 31 s must NOT fire).
    clock.set(NOW + 31.0);
    std::thread::sleep(Duration::from_millis(120));
    while let Ok(ev) = rx.try_recv() {
        if let EngineEvent::Monitor(v) = ev {
            assert_eq!(
                v.last_cycle_at,
                Some(NOW + 27.0),
                "completion must defer next periodic run by 30 s"
            );
        }
    }

    // At NOW + 57 s, the periodic 30 s cycle runs!
    clock.set(NOW + 57.0);
    collect_until(
        &rx,
        Duration::from_secs(60),
        |e| matches!(e, EngineEvent::Monitor(v) if v.last_cycle_at == Some(NOW + 57.0)),
    );

    eng.shutdown();
}

#[test]
fn startup_backfills_1h_from_fdsn_and_runs_initial_locate_with_busy_state() {
    let bytes = std::fs::read(pipeline_fixtures().join("gdms_m5.mseed")).expect("fixture");
    let traces = qn_mseed::read_traces(&bytes).expect("fixture decodes");
    let mut channels: Vec<Nslc> = traces.iter().map(|t| t.nslc.clone()).collect();
    channels.sort();
    channels.dedup();
    let payload = Arc::new(bytes);
    let stations = gdms_station_text();
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("dataselect") {
            HttpReply::bytes(200, "application/vnd.fdsn.mseed", payload.as_ref().clone())
        } else if req.target.contains("station") {
            HttpReply::text(200, &stations)
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    let t0 = m5_start();
    // Engine clock sits 120 s after the fixture start (inside the 1-hour window).
    let now = t0 + 120.0;
    let clock = Arc::new(ManualClock::new(now));
    let eng = Engine::spawn(test_config(None), clock as Arc<dyn EngineClock>);
    let rx = eng.events();

    // Send Connect AND MonitorStart immediately (before stations finish loading),
    // mirroring desktop startup with autostart enabled.
    eng.send(common::connect(common::seedlink_source(
        "gdms",
        &seedlink.addr,
        &http.url,
        false,
        channels.clone(),
    )))
    .unwrap();
    eng.send(EngineCommand::MonitorStart).unwrap();

    // Wait for the initial 1-hour backfill + initial auto-locate cycle to finish.
    let events = collect_until(
        &rx,
        Duration::from_secs(120),
        |e| matches!(e, EngineEvent::Monitor(v) if v.last_cycle_at == Some(now) && !v.busy),
    );
    let views = monitor_views(&events);
    assert!(
        views.iter().any(|v| v.busy),
        "must report busy=true while backfilling or running a cycle"
    );
    assert!(
        !views.last().unwrap().busy,
        "must clear busy=false once the cycle finishes"
    );
    // The M5 inside the backfilled 1-hour window is found immediately on startup
    // and stays Open (for 1-hour revision).
    let items = *auto_lists(&events).last().expect("auto events");
    assert_eq!(items.len(), 1, "{items:#?}");
    assert_eq!(items[0].status, EventStatus::Open);
    // Live scan read-heads were streamed during the cycle and cleared on finish.
    let scans: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::MonitorScan(s) => Some(s),
            _ => None,
        })
        .collect();
    assert!(
        scans.iter().any(|s| s
            .as_ref()
            .is_some_and(|v| v.rows.iter().any(|r| r.t.is_some()))),
        "must emit read-head scan positions while picking"
    );
    assert_eq!(
        scans.last().copied(),
        Some(&None),
        "must clear scan overlay when cycle ends"
    );
    // The cycle's rows: each monitor station once, in code order, over one
    // data span. A row only moves forward (waiting, running, then done or
    // failed); a waiting or done row has no read position; the last scan
    // has every row finished.
    let shown: Vec<&MonitorScanView> = scans.iter().filter_map(|s| s.as_ref()).collect();
    let codes = |scan: &MonitorScanView| -> Vec<String> {
        scan.rows.iter().map(|r| r.station.clone()).collect()
    };
    let first = codes(shown[0]);
    let mut sorted = first.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(first, sorted);
    assert_eq!(first.len(), 23);
    let rank = |state: RowState| match state {
        RowState::Waiting => 0,
        RowState::Running => 1,
        RowState::Done | RowState::Failed => 2,
    };
    for pair in shown.windows(2) {
        assert_eq!((pair[0].t0, pair[0].t1), (pair[1].t0, pair[1].t1));
        assert_eq!(codes(pair[1]), first);
        for (a, b) in pair[0].rows.iter().zip(&pair[1].rows) {
            assert!(rank(a.state) <= rank(b.state), "{a:?} then {b:?}");
        }
    }
    for row in shown.iter().flat_map(|s| s.rows.iter()) {
        if matches!(row.state, RowState::Waiting | RowState::Done) {
            assert_eq!(row.t, None, "{row:?}");
        }
    }
    let last = shown.last().unwrap();
    assert!(
        last.rows
            .iter()
            .all(|r| matches!(r.state, RowState::Done | RowState::Failed)),
        "{:?}",
        last.rows
    );
    assert!(
        last.t0 < last.t1 && last.t1 <= now,
        "{} {}",
        last.t0,
        last.t1
    );
    // Individual P and S picks from the auto monitor are streamed for waveform display.
    let latest_picks = events
        .iter()
        .rev()
        .find_map(|e| match e {
            EngineEvent::MonitorPicks(p) => Some(p),
            _ => None,
        })
        .expect("monitor picks emitted");
    assert!(
        latest_picks
            .iter()
            .any(|p| p.phase == "P" && p.auto_id.is_some()),
        "must expose associated P picks: {latest_picks:#?}"
    );
    assert!(
        latest_picks
            .iter()
            .any(|p| p.phase == "S" && p.auto_id.is_some()),
        "must expose associated S picks: {latest_picks:#?}"
    );
    // gdms-eq arrival location circles for the newest auto event are emitted.
    let circles = events
        .iter()
        .rev()
        .find_map(|e| match e {
            EngineEvent::MonitorCircles(Some(c)) => Some(c),
            _ => None,
        })
        .expect("monitor circles emitted");
    assert!(
        circles
            .circles
            .iter()
            .any(|c| c.phase == "P" && c.radius_km > 0.0),
        "must include P location circles: {circles:#?}"
    );
    assert!(
        circles
            .circles
            .iter()
            .any(|c| c.phase == "S" && c.radius_km > 0.0),
        "must include S location circles: {circles:#?}"
    );
    assert_eq!(
        event_views(&events),
        0,
        "the monitor never touches the event"
    );
    eng.shutdown();
}

#[test]
fn restored_final_events_emit_monitor_picks_on_startup() {
    let dir = temp_events_dir("restored-picks");
    let auto = dir.join("auto");
    let codes = ["AAA", "BBB", "CCC", "DDD"];
    // Finalized event from 50 minutes ago (inside 1h view, outside legacy 240s).
    let final_ev = auto_event("20261213055907", NOW - 3000.0, EventStatus::Final, &codes);
    write_auto_event(&auto, &auto_file_name(&final_ev), &final_ev).unwrap();

    let clock = Arc::new(ManualClock::new(NOW));
    let eng = Engine::spawn(
        test_config(Some(dir.clone())),
        clock as Arc<dyn EngineClock>,
    );
    let rx = eng.events();
    let events = collect_until(&rx, Duration::from_secs(5), |e| {
        matches!(e, EngineEvent::Monitor(_))
    });
    let picks = events
        .iter()
        .rev()
        .find_map(|e| match e {
            EngineEvent::MonitorPicks(p) => Some(p),
            _ => None,
        })
        .expect("startup emits monitor picks for restored events");
    assert_eq!(
        picks.len(),
        final_ev.event.picks.len(),
        "every restored event pick must appear on the waveform: {picks:#?}"
    );
    assert!(picks.iter().any(|p| p.phase == "P"));
    assert!(picks.iter().any(|p| p.phase == "S"));
    assert!(
        picks
            .iter()
            .all(|p| p.auto_id.as_deref() == Some("20261213055907")),
        "picks keep their auto event id"
    );
    eng.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn transient_backfill_failure_retries_and_recovers_1h_event() {
    let bytes = std::fs::read(pipeline_fixtures().join("gdms_m5.mseed")).expect("fixture");
    let traces = qn_mseed::read_traces(&bytes).expect("fixture decodes");
    let mut channels: Vec<Nslc> = traces.iter().map(|t| t.nslc.clone()).collect();
    channels.sort();
    channels.dedup();
    let payload = Arc::new(bytes);
    let stations = gdms_station_text();
    let dataselect_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls = Arc::clone(&dataselect_calls);
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("dataselect") {
            let n = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                HttpReply::text(500, "temporary outage")
            } else {
                HttpReply::bytes(200, "application/vnd.fdsn.mseed", payload.as_ref().clone())
            }
        } else if req.target.contains("station") {
            HttpReply::text(200, &stations)
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    let now = m5_start() + 120.0;
    let clock = Arc::new(ManualClock::new(now));
    let eng = Engine::spawn(test_config(None), clock.clone() as Arc<dyn EngineClock>);
    let rx = eng.events();

    eng.send(common::connect(common::seedlink_source(
        "gdms",
        &seedlink.addr,
        &http.url,
        false,
        channels,
    )))
    .unwrap();
    eng.send(EngineCommand::MonitorStart).unwrap();

    // First backfill fails transiently (500); busy returns to false without
    // finishing a cycle.
    collect_until(
        &rx,
        Duration::from_secs(15),
        |e| matches!(e, EngineEvent::Monitor(v) if !v.busy && dataselect_calls.load(std::sync::atomic::Ordering::SeqCst) >= 1),
    );
    // Advance clock by 11 s so the 10 s retry fires and succeeds!
    clock.set(now + 11.0);
    let events = collect_until(
        &rx,
        Duration::from_secs(120),
        |e| matches!(e, EngineEvent::Monitor(v) if v.last_cycle_at == Some(now + 11.0) && !v.busy),
    );
    assert!(
        dataselect_calls.load(std::sync::atomic::Ordering::SeqCst) >= 2,
        "must retry transient backfill failure"
    );
    let items = *auto_lists(&events).last().expect("auto events");
    assert_eq!(
        items.len(),
        1,
        "retry must recover the 1h event: {items:#?}"
    );
    eng.shutdown();
}

#[test]
fn widening_window_triggers_rebackfill_and_disconnect_clears_scan() {
    let bytes = std::fs::read(pipeline_fixtures().join("gdms_m5.mseed")).expect("fixture");
    let traces = qn_mseed::read_traces(&bytes).expect("fixture decodes");
    let mut channels: Vec<Nslc> = traces.iter().map(|t| t.nslc.clone()).collect();
    channels.sort();
    channels.dedup();
    let payload = Arc::new(bytes);
    let stations = gdms_station_text();
    let dataselect_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls = Arc::clone(&dataselect_calls);
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("dataselect") {
            let n = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                // First backfill (narrow window) returns empty; second (widened) returns data.
                HttpReply::empty(204)
            } else {
                HttpReply::bytes(200, "application/vnd.fdsn.mseed", payload.as_ref().clone())
            }
        } else if req.target.contains("station") {
            HttpReply::text(200, &stations)
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    let now = m5_start() + 120.0;
    let clock = Arc::new(ManualClock::new(now));
    let eng = Engine::spawn(test_config(None), clock.clone() as Arc<dyn EngineClock>);
    let rx = eng.events();

    eng.send(EngineCommand::MonitorConfigure(MonitorSettings {
        window_s: 240.0,
        ..MonitorSettings::default()
    }))
    .unwrap();
    eng.send(common::connect(common::seedlink_source(
        "gdms",
        &seedlink.addr,
        &http.url,
        false,
        channels,
    )))
    .unwrap();
    eng.send(EngineCommand::MonitorStart).unwrap();

    // Initial narrow-window cycle finishes with 0 events.
    collect_until(
        &rx,
        Duration::from_secs(30),
        |e| matches!(e, EngineEvent::Monitor(v) if v.last_cycle_at == Some(now) && !v.busy),
    );

    // Widening window_s from 240 -> 3600 must immediately re-backfill and find the M5.
    clock.set(now + 1.0);
    eng.send(EngineCommand::MonitorConfigure(MonitorSettings {
        window_s: 3600.0,
        ..MonitorSettings::default()
    }))
    .unwrap();
    let widened = collect_until(
        &rx,
        Duration::from_secs(120),
        |e| matches!(e, EngineEvent::Monitor(v) if v.last_cycle_at == Some(now + 1.0) && !v.busy),
    );
    assert!(
        dataselect_calls.load(std::sync::atomic::Ordering::SeqCst) >= 2,
        "widening window_s must trigger fresh FDSN backfill"
    );
    let items = *auto_lists(&widened).last().expect("auto events");
    assert_eq!(
        items.len(),
        1,
        "widened window must find the M5: {items:#?}"
    );

    // Disconnecting emits MonitorScan(None) and clears busy state.
    eng.send(EngineCommand::Disconnect).unwrap();
    let after_disc = collect_until(
        &rx,
        Duration::from_secs(5),
        |e| matches!(e, EngineEvent::Monitor(v) if v.stations_total == 0 && !v.busy),
    );
    assert!(
        after_disc
            .iter()
            .any(|e| matches!(e, EngineEvent::MonitorScan(None))),
        "disconnect must clear MonitorScan"
    );
    eng.shutdown();
}

/// Exact text of a value, NaN included: `Debug` prints every float in its
/// shortest round-trip form, so equal text is equal bits.
fn exact<T: std::fmt::Debug>(value: &T) -> String {
    format!("{value:?}")
}

/// The review desk's engine (docs/DESIGN.md, "Review hand-off"): a manual
/// engine is offline and runs no monitor, so it opens an automatic event from
/// the file the live engine wrote, picks, origin and magnitude, as a new
/// review: unsaved and clean; saving writes a normal saved event. A missing or
/// broken file says so and leaves the workspace as it was.
#[test]
fn a_manual_engine_opens_a_stored_auto_event_from_its_file() {
    let dir = temp_events_dir("manual-open");
    let auto = dir.join("auto");
    let codes = ["AAA", "BBB", "CCC"];
    let mut stored = auto_event(
        "20270115070000.00",
        NOW - 4000.0,
        EventStatus::Final,
        &codes,
    );
    if let Some(origin) = stored.event.origin.as_mut() {
        // Set, as a located origin has them: the file writes an unknown
        // quality character as a blank.
        origin.quality_fit = 'C';
        origin.quality_geometry = 'B';
    }
    write_auto_event(&auto, &auto_file_name(&stored), &stored).unwrap();
    let replayed = auto_event(
        "20270115060000.00",
        NOW - 7600.0,
        EventStatus::Final,
        &codes[..2],
    );
    write_auto_event(&auto.join("replay"), &auto_file_name(&replayed), &replayed).unwrap();
    let broken_id = "20270115050000.00";
    let broken = auto.join(format!("20270115T050000Z_{broken_id}.xml"));
    std::fs::write(&broken, "<q:quakeml><unclosed>").unwrap();

    let clock = Arc::new(ManualClock::new(NOW));
    let eng = Engine::spawn(
        EngineConfig {
            offline: true,
            ..test_config(Some(dir.clone()))
        },
        clock as Arc<dyn EngineClock>,
    );
    let rx = eng.events();
    let failed_open = |name: &'static str| {
        move |v: &EventView| {
            v.message.as_ref().is_some_and(|m| {
                m.key == "event.open_failed" && m.args.get("name").map(String::as_str) == Some(name)
            })
        }
    };
    let text = |v: &EventView| {
        v.message
            .as_ref()
            .and_then(|m| m.args.get("text"))
            .cloned()
            .unwrap_or_default()
    };

    // Missing, then broken: the message says why; the workspace stays empty.
    eng.send(EngineCommand::OpenAutoEvent {
        id: "20270115090000.00".into(),
    })
    .unwrap();
    let missing = wait_event(&rx, failed_open("20270115090000.00"));
    assert_eq!(
        text(&missing),
        "no automatic event 20270115090000.00 in the events folder"
    );
    assert!(missing.picks.is_empty() && missing.origin.is_none());
    assert_eq!(missing.auto_id, None);
    assert_eq!(missing.events.len(), 1);
    eng.send(EngineCommand::OpenAutoEvent {
        id: broken_id.into(),
    })
    .unwrap();
    let corrupt = wait_event(&rx, failed_open(broken_id));
    assert_eq!(
        text(&corrupt),
        format!(
            "{}: unsupported document: unclosed XML element <unclosed>",
            broken.display()
        )
    );
    assert!(corrupt.picks.is_empty() && corrupt.origin.is_none());
    assert_eq!(corrupt.events.len(), 1);
    assert_eq!(corrupt.current_id, missing.current_id);

    // The stored event: the current event, unsaved and clean.
    eng.send(EngineCommand::OpenAutoEvent {
        id: stored.id.clone(),
    })
    .unwrap();
    let opened = wait_event(&rx, |v| !v.picks.is_empty());
    assert_eq!(opened.auto_id.as_deref(), Some(stored.id.as_str()));
    assert!(opened.path.is_none());
    assert!(!opened.dirty);
    assert!(!opened.origin_stale && !opened.magnitudes_stale);
    assert_eq!(opened.events.len(), 1, "the blank event gives way");
    assert_eq!(opened.picks.len(), stored.event.picks.len());
    let origin = opened.origin.as_ref().expect("the origin");
    assert_eq!(origin.time, Some(NOW - 4000.0));
    assert_eq!((origin.lat, origin.lon), (Some(23.8), Some(121.6)));
    assert_eq!(origin.depth_km, Some(12.0));
    assert_eq!(opened.magnitudes.len(), 1);
    assert_eq!(opened.magnitudes[0].mag_type, "ML");
    assert_eq!(opened.magnitudes[0].value, Some(4.0));
    let scope = opened.scope.as_ref().expect("a scope");
    assert_eq!((scope.t0, scope.t1), (NOW - 4030.0, NOW - 3850.0));
    assert_eq!(
        opened.message.as_ref().map(|m| m.key.as_str()),
        Some("event.opened")
    );

    // A broken file now changes only the message.
    eng.send(EngineCommand::OpenAutoEvent {
        id: broken_id.into(),
    })
    .unwrap();
    let kept = wait_event(&rx, failed_open(broken_id));
    assert_eq!(kept.picks, opened.picks);
    assert_eq!(kept.origin, opened.origin);
    assert_eq!(kept.auto_id, opened.auto_id);
    assert_eq!(kept.current_id, opened.current_id);
    assert!(!kept.dirty);

    // Saving writes a normal saved event in the events folder, with the
    // automatic picks and origin exactly as the live engine stored them.
    eng.send(EngineCommand::SaveEvent).unwrap();
    let saved = wait_event(&rx, |v| {
        v.message.as_ref().is_some_and(|m| m.key == "event.saved")
    });
    let name = saved.path.clone().expect("a saved file");
    assert!(name.ends_with(".json"), "{name}");
    assert!(!saved.dirty);
    assert_eq!(saved.auto_id, opened.auto_id);
    let file = qn_pipeline::event_json::event_from_json(
        &std::fs::read_to_string(dir.join(&name)).expect("in the events folder"),
    )
    .expect("a saved event");
    assert_eq!(exact(&file.picks), exact(&stored.event.picks));
    assert_eq!(exact(&file.origin), exact(&stored.event.origin));
    assert_eq!(exact(&file.magnitudes), exact(&stored.event.magnitudes));
    // The listing every window gets names the automatic event it reviews,
    // which the live window marks reviewed.
    let listed = collect_until(
        &rx,
        Duration::from_secs(10),
        |e| matches!(e, EngineEvent::SavedEvents(view) if view.items.iter().any(|item| item.path == name)),
    );
    let Some(EngineEvent::SavedEvents(view)) = listed.last() else {
        unreachable!()
    };
    let item = view.items.iter().find(|item| item.path == name).unwrap();
    assert_eq!(item.source, Some(EventSource::auto(&stored.id)));
    assert_eq!((item.lat, item.lon), (Some(23.8), Some(121.6)));

    // A replay's event, where the monitor wall may have shown it.
    eng.send(EngineCommand::OpenAutoEvent {
        id: replayed.id.clone(),
    })
    .unwrap();
    let from_replay = wait_event(&rx, |v| v.auto_id.as_deref() == Some(replayed.id.as_str()));
    assert_eq!(from_replay.picks.len(), replayed.event.picks.len());
    assert!(!from_replay.dirty && from_replay.path.is_none());
    assert_eq!(from_replay.events.len(), 2, "the saved review stays");
    eng.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn delete_auto_event_removes_xml_file_and_clears_picks_and_circles() {
    let dir = temp_events_dir("delete-auto");
    let auto = dir.join("auto");
    let codes = ["AAA", "BBB", "CCC", "DDD"];
    let ev = auto_event("20261213061500", NOW - 300.0, EventStatus::Final, &codes);
    let xml_path = write_auto_event(&auto, &auto_file_name(&ev), &ev).unwrap();
    assert!(xml_path.is_file());

    let clock = Arc::new(ManualClock::new(NOW));
    let eng = Engine::spawn(
        test_config(Some(dir.clone())),
        clock as Arc<dyn EngineClock>,
    );
    let rx = eng.events();
    let initial = collect_until(&rx, Duration::from_secs(5), |e| {
        matches!(e, EngineEvent::Monitor(_))
    });
    assert_eq!(auto_lists(&initial).last().unwrap().len(), 1);

    eng.send(EngineCommand::MonitorDeleteAutoEvent { id: ev.id.clone() })
        .unwrap();
    let after = collect_until(
        &rx,
        Duration::from_secs(5),
        |e| matches!(e, EngineEvent::AutoEvents(items) if items.is_empty()),
    );
    assert!(!xml_path.exists(), "XML file must be removed from disk");
    assert!(
        after
            .iter()
            .any(|e| matches!(e, EngineEvent::AutoEvents(items) if items.is_empty()))
    );
    // Drain follow-up notices emitted right after AutoEvents.
    let follow = collect_until(
        &rx,
        Duration::from_secs(5),
        |e| matches!(e, EngineEvent::Monitor(v) if v.events_today == 0),
    );
    assert!(
        follow
            .iter()
            .chain(after.iter())
            .any(|e| matches!(e, EngineEvent::MonitorPicks(p) if p.is_empty())),
        "deleted event picks must be cleared"
    );
    eng.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn offline_mseed_import_populates_stations_and_runs_autopick() {
    let fixture = pipeline_fixtures().join("gdms_m5.mseed");
    let clock = Arc::new(ManualClock::new(1_700_000_000.0));
    let mut cfg = test_config(None);
    cfg.offline = true;
    let eng = Engine::spawn(cfg, clock as Arc<dyn EngineClock>);
    let rx = eng.events();

    eng.send(EngineCommand::LoadMseed {
        paths: vec![fixture],
        append: false,
    })
    .unwrap();

    let loaded_events = collect_until(&rx, Duration::from_secs(10), |e| {
        matches!(e, EngineEvent::MseedLoaded(_))
    });
    let mseed = loaded_events
        .iter()
        .find_map(|e| match e {
            EngineEvent::MseedLoaded(v) => Some(v.clone()),
            _ => None,
        })
        .expect("MseedLoaded emitted");
    assert_eq!(mseed.files, vec!["gdms_m5.mseed"]);
    assert_eq!(mseed.channels.len(), 87);
    assert!(mseed.t1 > mseed.t0);

    let stations = loaded_events
        .iter()
        .find_map(|e| match e {
            EngineEvent::StationsUpdated { stations } => Some(stations.clone()),
            _ => None,
        })
        .expect("StationsUpdated emitted");
    assert!(
        stations
            .iter()
            .filter(|s| s.lat.is_finite() && s.lon.is_finite())
            .count()
            >= 20,
        "bundled GDMS stations should resolve offline MiniSEED coordinates"
    );

    // Run AutoPick on the vertical channels of the imported MiniSEED (no network!).
    let verticals: Vec<Nslc> = mseed
        .channels
        .iter()
        .filter(|n| n.is_vertical())
        .cloned()
        .collect();
    eng.send(EngineCommand::AutoPick {
        channels: verticals,
        t0: mseed.t0,
        t1: mseed.t1,
    })
    .unwrap();
    let picked = wait_event(&rx, |v| v.pending.is_none() && !v.picks.is_empty());
    assert!(picked.picks.len() >= 15, "picks: {}", picked.picks.len());
    assert!(picked.origin.is_some(), "associated M5 origin should exist");
    eng.shutdown();
}

#[test]
fn history_fetch_pulls_fdsn_waveforms_and_runs_autopick() {
    let bytes = std::fs::read(pipeline_fixtures().join("gdms_m5.mseed")).expect("fixture");
    let traces = qn_mseed::read_traces(&bytes).expect("fixture decodes");
    let t0 = traces.iter().map(|t| t.start).fold(f64::INFINITY, f64::min);
    let t1 = traces
        .iter()
        .map(qn_core::Trace::end_exclusive)
        .fold(f64::NEG_INFINITY, f64::max);
    let mut channels: Vec<Nslc> = traces.iter().map(|t| t.nslc.clone()).collect();
    channels.sort();
    channels.dedup();

    let payload = Arc::new(bytes);
    let stations_txt = gdms_station_text();
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("dataselect") {
            HttpReply::bytes(200, "application/vnd.fdsn.mseed", payload.as_ref().clone())
        } else if req.target.contains("station") {
            HttpReply::text(200, &stations_txt)
        } else {
            HttpReply::empty(204)
        }
    }));

    let clock = Arc::new(ManualClock::new(t1 + 600.0));
    let mut cfg = test_config(None);
    cfg.offline = true;
    let eng = Engine::spawn(cfg, clock as Arc<dyn EngineClock>);
    let rx = eng.events();

    eng.send(EngineCommand::FetchHistory {
        t0,
        t1,
        targets: vec![qn_engine::HistoryFetchTarget {
            protocol: qn_engine::SourceProtocol::Fdsn,
            endpoint: http.url.clone(),
            channels: channels.clone(),
            ..qn_engine::HistoryFetchTarget::default()
        }],
        fallback_sources: Vec::new(),
    })
    .unwrap();

    let fetched = collect_until(
        &rx,
        Duration::from_secs(15),
        |e| matches!(e, EngineEvent::HistoryState(v) if v.state == "ready"),
    );
    let hist = fetched
        .iter()
        .rev()
        .find_map(|e| match e {
            EngineEvent::HistoryState(v) if v.state == "ready" => Some(v.clone()),
            _ => None,
        })
        .expect("HistoryState ready emitted");
    assert_eq!(hist.channels.len(), channels.len());
    assert!(hist.traces > 0);

    let verticals: Vec<Nslc> = hist
        .channels
        .iter()
        .filter(|n| n.is_vertical())
        .cloned()
        .collect();
    eng.send(EngineCommand::AutoPick {
        channels: verticals,
        t0,
        t1,
    })
    .unwrap();
    let picked = wait_event(&rx, |v| v.pending.is_none() && !v.picks.is_empty());
    assert!(picked.picks.len() >= 15, "picks: {}", picked.picks.len());
    assert!(picked.origin.is_some(), "history M5 origin should locate");
    eng.shutdown();
}

#[test]
fn offline_jma_csv_import_renders_and_analyzes() {
    let fixture = PathBuf::from("/Users/yuyu1015/Downloads/acc20240808000195028.csv");
    if !fixture.exists() {
        return;
    }
    let clock = Arc::new(ManualClock::new(1_797_300_000.0));
    let mut cfg = test_config(None);
    cfg.offline = true;
    let eng = Engine::spawn(cfg, clock as Arc<dyn EngineClock>);
    let rx = eng.events();

    eng.send(EngineCommand::LoadMseed {
        paths: vec![fixture],
        append: false,
    })
    .unwrap();

    let loaded_events = collect_until(&rx, Duration::from_secs(10), |e| {
        matches!(e, EngineEvent::MseedLoaded(_))
    });
    let mseed = loaded_events
        .iter()
        .find_map(|e| match e {
            EngineEvent::MseedLoaded(v) => Some(v.clone()),
            _ => None,
        })
        .expect("MseedLoaded emitted for JMA CSV");
    assert_eq!(mseed.channels.len(), 3);
    assert!(mseed.t1 > mseed.t0);

    eng.send(EngineCommand::SetViewport(qn_engine::ViewportSpec {
        id: "main".into(),
        rows: vec![qn_engine::RowSpec {
            nslc: Nslc::new("JP", "95028", "", "HNZ"),
            kind: qn_engine::RowKind::Wave,
            spectro_window_s: None,
        }],
        window: qn_engine::TimeWindow::Fixed {
            t0: mseed.t0,
            t1: mseed.t1,
        },
        px_width: 1000.0,
        display: qn_engine::DisplayOptions::default(),
    }))
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut frame_bytes = None;
    while Instant::now() < deadline {
        if let Ok(EngineEvent::Frame(b)) = rx.recv_timeout(Duration::from_millis(50)) {
            frame_bytes = Some(b);
            break;
        }
    }
    let frame_bytes = frame_bytes.expect("Frame emitted after SetViewport");
    let (meta, _) = qn_engine::decode_frame(&frame_bytes).expect("decode frame");
    assert_eq!(meta.rows.len(), 1);
    assert!(meta.rows[0].count > 0);

    let report = eng
        .analyze_channel(
            Nslc::new("JP", "95028", "", "HNZ"),
            Some(mseed.t0),
            Some(mseed.t1),
            qn_engine::CalibrationMode::Auto,
        )
        .expect("analyze_channel succeeds");
    assert!(report.calibrated);
    assert!(report.analysis.is_some());
    eng.shutdown();
}

// ------------------------------------------------ startup from the settings

/// Stores the `sources` section: the built-ins switched off and pointed at a
/// closed local port, then one local SeedLink source streaming `channels`
/// (no discovery, no FDSN), so the source startup never leaves the machine.
fn store_local_sources(shared: &SharedState, seedlink: &str, channels: &[Nslc]) {
    let mut list: Vec<serde_json::Value> = qn_engine::sources::BUILTIN_SOURCE_IDS
        .iter()
        .map(|id| {
            serde_json::json!({
                "id": id,
                "name": id,
                "protocol": "seedlink",
                "enabled": false,
                "auto_connect": false,
                "endpoint": "127.0.0.1:1",
                "fdsn": "",
            })
        })
        .collect();
    list.push(serde_json::json!({
        "id": "local",
        "name": "local",
        "protocol": "seedlink",
        "enabled": true,
        "auto_connect": true,
        "endpoint": seedlink,
        "fdsn": "",
        "streams": channels.iter().map(Nslc::to_string).collect::<Vec<_>>(),
    }));
    for source in list {
        shared
            .config
            .apply(ConfigCommand::SourceUpsert { source })
            .expect("source_upsert");
    }
}

/// Stores the monitor settings a page configured: TW.BBB left out (written
/// as the user typed it), a 15 s cycle.
fn store_monitor(shared: &SharedState, autostart: bool) {
    shared
        .config
        .set_monitor(MonitorSettings {
            step_s: 15.0,
            window_s: 240.0,
            exclude: vec!["tw.bbb".into()],
            autostart,
            ..MonitorSettings::default()
        })
        .expect("store the monitor settings");
}

/// An engine on `shared` that runs the startup steps when it starts.
/// Refuses a store with an enabled source off this machine.
fn settings_engine(shared: &Arc<SharedState>) -> qn_engine::EngineHandle {
    for s in shared.config.view().expect("view").sources {
        assert!(
            !s.enabled || s.endpoint.starts_with("127.0.0.1:"),
            "source {} would reach {}",
            s.id,
            s.endpoint
        );
    }
    Engine::spawn(
        EngineConfig {
            shared: Some(Arc::clone(shared)),
            startup_steps: true,
            ..test_config(None)
        },
        Arc::new(ManualClock::new(NOW)) as Arc<dyn EngineClock>,
    )
}

/// The monitor views that arrive within `wait`.
fn views_within(rx: &Receiver<EngineEvent>, wait: Duration) -> Vec<MonitorView> {
    let deadline = Instant::now() + wait;
    let mut out = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left.min(Duration::from_millis(30))) {
            Ok(EngineEvent::Monitor(v)) => out.push(v),
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    out
}

fn is_on(v: &MonitorView) -> bool {
    v.state != MonitorState::Stopped
}

#[test]
fn autostart_from_config() {
    let channels: Vec<Nslc> = ["AAA", "BBB"].iter().flat_map(|c| bh(c)).collect();
    let seedlink = MockSeedlink::spawn(None, Vec::new());

    // With autostart: the engine configures the monitor with the stored
    // settings (TW.BBB left out of the two stations) and starts it, without
    // any page command.
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    store_local_sources(&shared, &seedlink.addr, &channels);
    store_monitor(&shared, true);
    assert_eq!(
        shared.config.view().expect("view").monitor.exclude,
        ["TW.BBB"]
    );
    let eng = settings_engine(&shared);
    let rx = eng.events();
    collect_until(
        &rx,
        Duration::from_secs(10),
        |e| matches!(e, EngineEvent::Monitor(v) if is_on(v) && v.stations_total == 1),
    );

    // Once per engine: the user stops it, a page that loads again stores the
    // settings again, and nothing starts it (docs/STATE.md, "Startup").
    eng.send(EngineCommand::MonitorStop).unwrap();
    collect_until(
        &rx,
        Duration::from_secs(5),
        |e| matches!(e, EngineEvent::Monitor(v) if !is_on(v)),
    );
    store_monitor(&shared, true);
    assert!(
        !views_within(&rx, Duration::from_millis(400))
            .iter()
            .any(is_on)
    );
    eng.shutdown();

    // Without autostart: configured, not started.
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    store_local_sources(&shared, &seedlink.addr, &channels);
    store_monitor(&shared, false);
    let eng = settings_engine(&shared);
    let rx = eng.events();
    let seen = collect_until(
        &rx,
        Duration::from_secs(10),
        |e| matches!(e, EngineEvent::Monitor(v) if v.stations_total == 1),
    );
    assert!(!monitor_views(&seen).into_iter().any(is_on), "it started");
    assert!(
        !views_within(&rx, Duration::from_millis(400))
            .iter()
            .any(is_on)
    );
    eng.shutdown();

    // An offline engine (a file window) on settings with autostart never
    // runs it.
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    store_local_sources(&shared, &seedlink.addr, &channels);
    store_monitor(&shared, true);
    let offline = Engine::spawn(
        EngineConfig {
            shared: Some(Arc::clone(&shared)),
            startup_steps: true,
            offline: true,
            ..test_config(None)
        },
        Arc::new(ManualClock::new(NOW)) as Arc<dyn EngineClock>,
    );
    let rx = offline.events();
    assert!(
        !views_within(&rx, Duration::from_millis(400))
            .iter()
            .any(is_on)
    );
    offline.shutdown();
}
