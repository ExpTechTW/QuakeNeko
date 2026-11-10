//! Event commands: edits, frames, the mock archive, and the 2026-11-08 event.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError};
use qn_core::{Nslc, Phase, Polarity};
use qn_engine::{
    DisplayOptions, Engine, EngineClock, EngineCommand, EngineConfig, EngineEvent, EventView,
    FetchLimits, ManualClock, PickMethod, RowKind, RowSpec, SourceConfig, TimeWindow, ViewportSpec,
    decode_frame,
};

use common::{HttpReply, MockHttp, MockSeedlink, fixture};

fn test_config() -> EngineConfig {
    EngineConfig {
        tick: Duration::from_millis(20),
        workers: 4,
        limits: FetchLimits {
            backoff_initial_secs: 0.05,
            backoff_max_secs: 0.2,
            ..FetchLimits::default()
        },
        connect_timeout: Duration::from_secs(5),
        seedlink_timeout: Duration::from_secs(5),
        seedlink_keepalive: Duration::ZERO,
        reconnect_min: Duration::from_secs(30),
        reconnect_max: Duration::from_secs(30),
        fdsn_timeout: Duration::from_secs(5),
        discover_timeout: Duration::from_secs(5),
        problem_interval: Duration::from_secs(60),
        data_dir: None,
        // Refused immediately, so the suite never calls USGS.
        catalog_url: Some("http://127.0.0.1:1".into()),
        job_delay: Duration::ZERO,
    }
}

fn nov8(minute: u32, sec: f64) -> f64 {
    qn_core::time::from_ymdhms(2026, 11, 8, 13, minute, sec)
}

fn wait_view(
    rx: &Receiver<EngineEvent>,
    timeout: Duration,
    mut ready: impl FnMut(&EventView) -> bool,
) -> EventView {
    let deadline = Instant::now() + timeout;
    let mut last = None;
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(30)) {
            Ok(EngineEvent::EventChanged(view)) if ready(&view) => return *view,
            Ok(EngineEvent::EventChanged(view)) => last = Some(view.message.clone()),
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    panic!("timed out waiting for an event view, last {last:?}");
}

#[derive(Default)]
struct StageWatch {
    stages: Vec<String>,
    picking_complete: bool,
}

fn watch_autopick(
    rx: &Receiver<EngineEvent>,
    timeout: Duration,
    watch: &mut StageWatch,
    release: Option<&AtomicBool>,
) -> EventView {
    let deadline = Instant::now() + timeout;
    let mut last = None;
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(30)) {
            Ok(EngineEvent::EventChanged(view)) => {
                if let Some(progress) = &view.progress {
                    if watch.stages.last().map(String::as_str) != Some(progress.stage.as_str()) {
                        watch.stages.push(progress.stage.clone());
                    }
                    if progress.stage == "picking"
                        && progress.total > 0
                        && progress.done == progress.total
                    {
                        watch.picking_complete = true;
                    }
                    if progress.stage == "loading"
                        && let Some(flag) = release
                    {
                        flag.store(true, Ordering::SeqCst);
                    }
                }
                last = Some(view.message.clone());
                if view.pending.is_none() && view.associated.is_some() {
                    return *view;
                }
            }
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    panic!(
        "timed out waiting for auto-pick, last {last:?}, stages {:?}",
        watch.stages
    );
}

fn station_text() -> String {
    let rows = [
        ("IU", "TATO", 24.9735, 121.4971, 160.0),
        ("TW", "KMNB", 24.4638, 118.3882, 54.0),
        ("TW", "NACB", 24.1738, 121.5947, 130.0),
        ("TW", "SSLB", 23.7876, 120.9540, 450.0),
        ("TW", "TPUB", 23.3005, 120.6296, 370.0),
        ("TW", "TWGB", 22.8177, 121.0799, 195.0),
        ("TW", "YHNB", 24.6695, 121.3757, 785.0),
        ("TW", "YULB", 23.3925, 121.2971, 340.0),
    ];
    rows.iter()
        .map(|(net, sta, lat, lon, elev)| {
            format!("{net}|{sta}|{lat}|{lon}|{elev}|{sta}|2000-01-01T00:00:00|\n")
        })
        .collect()
}

#[test]
fn analyze_clamps_edits_undo_and_picks_land_in_frames() {
    let clock = Arc::new(ManualClock::new(10_000.0));
    let eng = Engine::spawn(test_config(), Arc::clone(&clock) as Arc<dyn EngineClock>);
    let events = eng.events();
    let channel = Nslc::new("TW", "NACB", "", "BHZ");
    eng.send(EngineCommand::AnalyzeWindow {
        channels: vec![channel.clone()],
        t0: 20_000.0,
        t1: 20_500.0,
    })
    .unwrap();
    let opened = wait_view(&events, Duration::from_secs(2), |view| {
        view.mode == "analyze"
    });
    assert!((opened.window.as_ref().unwrap().t0 - 9_500.0).abs() < 1e-6);
    assert!((opened.window.as_ref().unwrap().t1 - 10_000.0).abs() < 1e-6);
    assert!(opened.picks.is_empty());
    let locate = opened.prerequisites.locate.unwrap();
    assert_eq!(locate.key, "event.need_picks");
    assert_eq!(locate.args.get("picks").map(String::as_str), Some("0"));
    assert_eq!(locate.args.get("stations").map(String::as_str), Some("0"));
    assert_eq!(
        opened
            .prerequisites
            .magnitudes
            .as_ref()
            .map(|message| message.key.as_str()),
        Some("event.locate_first")
    );

    eng.send(EngineCommand::PlacePick {
        nslc: channel.clone(),
        phase: Phase::P,
        time: 9_800.0,
    })
    .unwrap();
    eng.send(EngineCommand::SetPolarity {
        nslc: channel.clone(),
        phase: Phase::P,
        polarity: Polarity::Up,
    })
    .unwrap();
    eng.send(EngineCommand::MovePick {
        nslc: channel.clone(),
        phase: Phase::P,
        time: 9_810.0,
    })
    .unwrap();
    eng.send(EngineCommand::SetUncertainty {
        nslc: channel.clone(),
        phase: Phase::P,
        uncertainty: 0.3,
    })
    .unwrap();
    eng.send(EngineCommand::SetWeight {
        nslc: channel.clone(),
        phase: Phase::P,
        weight: 1,
    })
    .unwrap();
    eng.send(EngineCommand::Undo).unwrap();
    let undone = wait_view(&events, Duration::from_secs(2), |view| {
        view.picks.first().is_some_and(|pick| pick.weight == 3)
    });
    assert!((undone.picks[0].time - 9_810.0).abs() < 1e-6);
    assert_eq!(undone.picks[0].polarity, "up");
    eng.send(EngineCommand::Redo).unwrap();
    let redone = wait_view(&events, Duration::from_secs(2), |view| {
        view.picks.first().is_some_and(|pick| pick.weight == 1)
    });
    assert_eq!(redone.picks[0].source, "manual");
    // The frame rate limit is on the data clock. Move it so the pick is emitted.
    clock.set(10_001.0);
    std::thread::sleep(Duration::from_millis(80));

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_pick = false;
    while Instant::now() < deadline && !saw_pick {
        match events.recv_timeout(Duration::from_millis(20)) {
            Ok(EngineEvent::Frame(bytes)) => {
                let (meta, _) = decode_frame(&bytes).unwrap();
                if meta.rows.iter().any(|row| {
                    row.label == "TW.NACB..BHZ"
                        && row
                            .picks
                            .iter()
                            .any(|pick| pick.phase == "P" && (pick.time - 9_810.0).abs() < 1e-3)
                }) {
                    saw_pick = true;
                }
            }
            Ok(_) => {}
            Err(_) => {}
        }
    }
    assert!(saw_pick, "the placed pick is in the frame");

    eng.send(EngineCommand::DeletePick {
        nslc: channel,
        phase: Phase::P,
    })
    .unwrap();
    let cleared = wait_view(&events, Duration::from_secs(2), |view| {
        view.picks.is_empty()
    });
    assert!(cleared.picks.is_empty());
    eng.send(EngineCommand::CloseEvent).unwrap();
    let closed = wait_view(&events, Duration::from_secs(2), |view| {
        view.mode == "monitor"
    });
    assert_eq!(
        closed
            .prerequisites
            .autopick
            .as_ref()
            .map(|message| message.key.as_str()),
        Some("event.open_analyze_window")
    );
    eng.send(EngineCommand::BuildTables3d).unwrap();
    let tables = wait_view(&events, Duration::from_secs(5), |view| {
        view.message
            .as_ref()
            .is_some_and(|message| message.key == "event.no_stations_for_tables")
    });
    assert_eq!(
        tables.message.as_ref().map(|message| message.key.as_str()),
        Some("event.no_stations_for_tables"),
        "building must not start without stations"
    );
    eng.shutdown();
}

#[test]
fn autopick_waits_for_the_archive_instead_of_failing() {
    let release = Arc::new(AtomicBool::new(false));
    let gate = Arc::clone(&release);
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("dataselect") {
            let start = Instant::now();
            while !gate.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(8) {
                std::thread::sleep(Duration::from_millis(10));
            }
            HttpReply::empty(204)
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    let channel = Nslc::new("TW", "NACB", "", "BHZ");
    let clock = Arc::new(ManualClock::new(10_000.0));
    let eng = Engine::spawn(test_config(), clock as Arc<dyn EngineClock>);
    let events = eng.events();
    eng.send(EngineCommand::Connect(SourceConfig {
        name: "mock".into(),
        seedlink: seedlink.addr.clone(),
        fdsn: http.url.clone(),
        discover_taiwan: false,
        streams: vec![channel.clone()],
    }))
    .unwrap();
    // Ends well before `now`. An empty reply inside `empty_near_secs` of the
    // clock is reported as still loading, so this window has to be older.
    eng.send(EngineCommand::AnalyzeWindow {
        channels: vec![channel.clone()],
        t0: 1_000.0,
        t1: 2_000.0,
    })
    .unwrap();
    eng.send(EngineCommand::AutoPick {
        method: PickMethod::StaLta,
    })
    .unwrap();
    let loading = wait_view(&events, Duration::from_secs(2), |view| {
        view.message
            .as_ref()
            .is_some_and(|message| message.key == "event.loading")
            && view.pending.as_deref() == Some("loading")
    });
    assert_eq!(
        loading.message.as_ref().map(|message| message.key.as_str()),
        Some("event.loading")
    );
    release.store(true, Ordering::SeqCst);
    let settled = wait_view(&events, Duration::from_secs(5), |view| {
        view.message
            .as_ref()
            .is_some_and(|message| message.key == "event.no_data")
    });
    let message = settled.message.unwrap();
    let channels = message
        .args
        .get("channels")
        .map(String::as_str)
        .unwrap_or("");
    assert!(channels.contains("TW.NACB..BHZ"), "{channels}");
    eng.shutdown();
}

#[test]
fn autopick_waits_for_stations_while_discovery_runs() {
    let bytes = fixture("event_20261108_1350/waveforms.mseed");
    let traces = qn_mseed::read_traces(&bytes).unwrap();
    let mut channels: Vec<Nslc> = traces.iter().map(|trace| trace.nslc.clone()).collect();
    channels.sort();
    channels.dedup();
    let payload = Arc::new(bytes);
    let stations = station_text();
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("dataselect") {
            HttpReply::bytes(200, "application/vnd.fdsn.mseed", payload.as_ref().clone())
        } else if req.target.contains("station") {
            HttpReply::text(200, stations.as_str())
        } else {
            HttpReply::empty(204)
        }
    }));
    // Accepts the connection and never answers, so discovery runs to its timeout
    // while the archive has already delivered the window.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let seedlink = silent.local_addr().unwrap().to_string();
    let config = EngineConfig {
        discover_timeout: Duration::from_millis(1500),
        ..test_config()
    };
    let clock = Arc::new(ManualClock::new(nov8(54, 30.0)));
    let eng = Engine::spawn(config, clock as Arc<dyn EngineClock>);
    let events = eng.events();
    eng.send(EngineCommand::Connect(SourceConfig {
        name: "fixture".into(),
        seedlink,
        fdsn: http.url.clone(),
        discover_taiwan: true,
        streams: Vec::new(),
    }))
    .unwrap();
    eng.send(EngineCommand::AnalyzeWindow {
        channels: channels.clone(),
        t0: nov8(47, 0.0),
        t1: nov8(54, 0.0),
    })
    .unwrap();
    eng.send(EngineCommand::AutoPick {
        method: PickMethod::StaLta,
    })
    .unwrap();
    let settled = wait_view(&events, Duration::from_secs(60), |view| {
        view.associated.is_some()
            || view
                .message
                .as_ref()
                .is_some_and(|message| message.key == "event.no_station_coordinates")
    });
    assert!(settled.associated.is_some(), "{:?}", settled.message);
    drop(silent);
    eng.shutdown();
}

#[test]
fn locate_on_the_3d_model_falls_back_until_tables_exist() {
    let text = "\
TW|NACB|24.1738|121.5947|130|NACB|2000-01-01T00:00:00|
TW|SSLB|23.7876|120.9540|450|SSLB|2000-01-01T00:00:00|
TW|TPUB|23.3005|120.6296|370|TPUB|2000-01-01T00:00:00|
";
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("station") {
            HttpReply::text(200, text)
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    let channels = ["NACB", "SSLB", "TPUB"]
        .into_iter()
        .map(|sta| Nslc::new("TW", sta, "", "BHZ"))
        .collect::<Vec<_>>();
    let clock = Arc::new(ManualClock::new(2_000.0));
    let eng = Engine::spawn(test_config(), clock as Arc<dyn EngineClock>);
    let events = eng.events();
    eng.send(EngineCommand::Connect(SourceConfig {
        name: "mock".into(),
        seedlink: seedlink.addr.clone(),
        fdsn: http.url.clone(),
        discover_taiwan: false,
        streams: channels.clone(),
    }))
    .unwrap();
    eng.send(EngineCommand::AnalyzeWindow {
        channels: channels.clone(),
        t0: 1_000.0,
        t1: 1_100.0,
    })
    .unwrap();
    let _ = wait_view(&events, Duration::from_secs(2), |view| {
        view.mode == "analyze"
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut stations = 0usize;
    while Instant::now() < deadline && stations < 3 {
        match events.recv_timeout(Duration::from_millis(30)) {
            Ok(EngineEvent::StationsUpdated { stations: list }) => stations = list.len(),
            Ok(_) => {}
            Err(_) => {}
        }
    }
    assert_eq!(stations, 3, "mock station text");
    let picks = [
        (channels[0].clone(), Phase::P, 1_010.0),
        (channels[0].clone(), Phase::S, 1_016.0),
        (channels[1].clone(), Phase::P, 1_012.0),
        (channels[2].clone(), Phase::P, 1_014.0),
    ];
    for (nslc, phase, time) in picks {
        eng.send(EngineCommand::PlacePick { nslc, phase, time })
            .unwrap();
    }
    let ready = wait_view(&events, Duration::from_secs(2), |view| {
        view.prerequisites.locate.is_none() && view.picks.len() == 4
    });
    assert_eq!(ready.picks.len(), 4);
    eng.send(EngineCommand::Locate {
        model: "tw_ps_h14".into(),
        station_terms: false,
    })
    .unwrap();
    let located = wait_view(&events, Duration::from_secs(10), |view| {
        view.origin.is_some() || view.message.is_some()
    });
    let why = format!("{:?}", located.message);
    let origin = located.origin.clone().expect(&why);
    assert!(located.fallback_1d, "{:?}", located.message);
    assert_eq!(located.tables.ready, 0);
    let unreliable = origin.rms.is_none_or(|rms| rms > 3.0)
        || (origin.quality == "D" && (origin.erh_km.is_none() || origin.erz_km.is_none()));
    assert_eq!(origin.unreliable, unreliable);
    let json = serde_json::to_string(&located).unwrap();
    assert!(!json.contains("NaN"), "{json}");
    eng.send(EngineCommand::SetViewport(ViewportSpec {
        id: "main".into(),
        rows: channels
            .into_iter()
            .map(|nslc| RowSpec {
                nslc,
                kind: RowKind::Wave,
            })
            .collect(),
        window: TimeWindow::Fixed {
            t0: 1_000.0,
            t1: 1_100.0,
        },
        px_width: 400.0,
        display: DisplayOptions::default(),
    }))
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_arrival = false;
    while Instant::now() < deadline && !saw_arrival {
        match events.recv_timeout(Duration::from_millis(20)) {
            Ok(EngineEvent::Frame(bytes)) => {
                let (meta, _) = decode_frame(&bytes).unwrap();
                saw_arrival = meta.rows.iter().any(|row| !row.arrivals.is_empty());
            }
            Ok(_) => {}
            Err(_) => {}
        }
    }
    assert!(saw_arrival, "theoretical arrivals are in the frame");
    eng.shutdown();
}

#[test]
fn event_20261108_1350_through_engine_commands() {
    let bytes = fixture("event_20261108_1350/waveforms.mseed");
    let traces = qn_mseed::read_traces(&bytes).unwrap();
    assert_eq!(traces.len(), 24);
    let mut channels: Vec<Nslc> = traces.iter().map(|trace| trace.nslc.clone()).collect();
    channels.sort();
    channels.dedup();
    let payload = Arc::new(bytes);
    let stations = station_text();
    // Hold the waveforms until auto-pick has reported `loading`, so the stage
    // order does not depend on the archive answering first.
    let release = Arc::new(AtomicBool::new(false));
    let gate = Arc::clone(&release);
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("dataselect") {
            let start = Instant::now();
            while !gate.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(10));
            }
            HttpReply::bytes(200, "application/vnd.fdsn.mseed", payload.as_ref().clone())
        } else if req.target.contains("station") {
            HttpReply::text(200, stations.as_str())
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    let clock = Arc::new(ManualClock::new(nov8(54, 30.0)));
    let eng = Engine::spawn(test_config(), clock as Arc<dyn EngineClock>);
    let events = eng.events();
    eng.send(EngineCommand::Connect(SourceConfig {
        name: "fixture".into(),
        seedlink: seedlink.addr.clone(),
        fdsn: http.url.clone(),
        discover_taiwan: false,
        streams: channels.clone(),
    }))
    .unwrap();
    eng.send(EngineCommand::AnalyzeWindow {
        channels: channels.clone(),
        t0: nov8(47, 0.0),
        t1: nov8(54, 0.0),
    })
    .unwrap();
    eng.send(EngineCommand::AutoPick {
        method: PickMethod::PhaseNet,
    })
    .unwrap();
    let mut first = StageWatch::default();
    let picked = watch_autopick(
        &events,
        Duration::from_secs(180),
        &mut first,
        Some(&release),
    );
    assert_eq!(
        first.stages,
        ["loading", "model", "picking", "associating"],
        "auto-pick stages"
    );
    assert!(
        first.picking_complete,
        "picking should reach its instrument total"
    );
    assert_eq!(picked.associated, Some(1), "{:?}", picked.message);
    assert!(picked.start.is_some(), "the association hypocentre is kept");
    let mut stations_hit: Vec<_> = picked.picks.iter().map(|pick| pick.nslc.clone()).collect();
    stations_hit.sort();
    stations_hit.dedup();
    let station_count = {
        let mut ids: Vec<_> = picked
            .picks
            .iter()
            .map(|pick| pick.nslc.split('.').take(2).collect::<Vec<_>>().join("."))
            .collect::<Vec<_>>();
        ids.sort();
        ids.dedup();
        ids.len()
    };
    assert!(station_count >= 5, "{stations_hit:?}");
    let lo = nov8(50, 20.0);
    let hi = nov8(51, 40.0);
    for pick in &picked.picks {
        assert!(
            (lo..=hi).contains(&pick.time),
            "{} at {}",
            pick.nslc,
            pick.time
        );
    }
    eng.send(EngineCommand::Locate {
        model: "taiwan_h14_1d".into(),
        station_terms: true,
    })
    .unwrap();
    let located = wait_view(&events, Duration::from_secs(30), |view| {
        view.origin.is_some()
    });
    let origin = located.origin.clone().unwrap();
    let lat = origin.lat.expect("latitude");
    let lon = origin.lon.expect("longitude");
    let depth = origin.depth_km.expect("depth");
    let rms = origin.rms.expect("rms");
    eprintln!(
        "2026-11-08 13:50: lat {lat:.4} lon {lon:.4} depth {depth:.2} km time {} rms {rms:.3} s stations {} model {} unreliable {}",
        origin.time.unwrap_or(f64::NAN),
        origin.n_stations,
        origin.velocity_model,
        origin.unreliable
    );
    assert!(
        origin.velocity_model.contains("H14"),
        "{}",
        origin.velocity_model
    );
    assert!(rms < 1.0, "rms {rms}");
    assert!((21.0..=26.5).contains(&lat), "lat {lat}");
    assert!((119.0..=123.0).contains(&lon), "lon {lon}");
    assert!(origin.erh_km.is_some() && origin.erz_km.is_some());
    assert!(origin.n_stations >= 5);
    assert!(!origin.unreliable);
    let json = serde_json::to_string(&located).unwrap();
    assert!(!json.contains("NaN"));

    eng.send(EngineCommand::CloseEvent).unwrap();
    let _ = wait_view(&events, Duration::from_secs(2), |view| {
        view.mode == "monitor"
    });
    eng.send(EngineCommand::AnalyzeWindow {
        channels,
        t0: nov8(47, 0.0),
        t1: nov8(49, 30.0),
    })
    .unwrap();
    eng.send(EngineCommand::AutoPick {
        method: PickMethod::PhaseNet,
    })
    .unwrap();
    let mut second = StageWatch::default();
    let noise = watch_autopick(&events, Duration::from_secs(180), &mut second, None);
    assert!(
        !second.stages.iter().any(|stage| stage == "model"),
        "PhaseNet should stay loaded: {:?}",
        second.stages
    );
    assert_eq!(noise.associated, Some(0), "{:?}", noise.message);
    assert!(noise.picks.is_empty(), "{:?}", noise.picks);
    let message = noise.message.expect("an explicit result");
    assert_eq!(message.key, "event.no_earthquake", "{message:?}");
    assert!(noise.rejected.is_some(), "{message:?}");
    eng.shutdown();
}

struct LocateBench {
    eng: qn_engine::EngineHandle,
    events: Receiver<EngineEvent>,
    clock: Arc<ManualClock>,
    _http: MockHttp,
    _seedlink: MockSeedlink,
}

/// Three stations, four picks, and a locate that is allowed to run.
fn locate_bench(delay: Duration) -> LocateBench {
    let stations = "\
TW|NACB|24.1738|121.5947|130|NACB|2000-01-01T00:00:00|
TW|SSLB|23.7876|120.9540|450|SSLB|2000-01-01T00:00:00|
TW|TPUB|23.3005|120.6296|370|TPUB|2000-01-01T00:00:00|
"
    .to_string();
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("station") {
            HttpReply::text(200, stations.as_str())
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    let channels = ["NACB", "SSLB", "TPUB"]
        .into_iter()
        .map(|sta| Nslc::new("TW", sta, "", "BHZ"))
        .collect::<Vec<_>>();
    let clock = Arc::new(ManualClock::new(2_000.0));
    let eng = Engine::spawn(
        EngineConfig {
            job_delay: delay,
            ..test_config()
        },
        Arc::clone(&clock) as Arc<dyn EngineClock>,
    );
    let events = eng.events();
    eng.send(EngineCommand::Connect(SourceConfig {
        name: "mock".into(),
        seedlink: seedlink.addr.clone(),
        fdsn: http.url.clone(),
        discover_taiwan: false,
        streams: channels.clone(),
    }))
    .unwrap();
    eng.send(EngineCommand::AnalyzeWindow {
        channels: channels.clone(),
        t0: 1_000.0,
        t1: 1_100.0,
    })
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut got = 0usize;
    while Instant::now() < deadline && got < 3 {
        match events.recv_timeout(Duration::from_millis(30)) {
            Ok(EngineEvent::StationsUpdated { stations }) => got = stations.len(),
            Ok(_) => {}
            Err(_) => {}
        }
    }
    assert_eq!(got, 3, "mock station list");
    let picks = [
        (channels[0].clone(), Phase::P, 1_010.0),
        (channels[0].clone(), Phase::S, 1_016.0),
        (channels[1].clone(), Phase::P, 1_012.0),
        (channels[2].clone(), Phase::P, 1_014.0),
    ];
    for (nslc, phase, time) in picks {
        eng.send(EngineCommand::PlacePick { nslc, phase, time })
            .unwrap();
    }
    let _ = wait_view(&events, Duration::from_secs(2), |view| {
        view.prerequisites.locate.is_none() && view.picks.len() == 4
    });
    LocateBench {
        eng,
        events,
        clock,
        _http: http,
        _seedlink: seedlink,
    }
}

fn live_row() -> ViewportSpec {
    ViewportSpec {
        id: "live".into(),
        rows: vec![RowSpec {
            nslc: Nslc::new("TW", "NACB", "", "BHZ"),
            kind: RowKind::Wave,
        }],
        window: TimeWindow::Live { span_s: 60.0 },
        px_width: 400.0,
        display: DisplayOptions::default(),
    }
}

fn locked_commands() -> Vec<(&'static str, EngineCommand)> {
    let nslc = Nslc::new("TW", "NACB", "", "BHZ");
    vec![
        (
            "place",
            EngineCommand::PlacePick {
                nslc: nslc.clone(),
                phase: Phase::P,
                time: 1_050.0,
            },
        ),
        (
            "move",
            EngineCommand::MovePick {
                nslc: nslc.clone(),
                phase: Phase::P,
                time: 1_011.0,
            },
        ),
        (
            "uncertainty",
            EngineCommand::SetUncertainty {
                nslc: nslc.clone(),
                phase: Phase::P,
                uncertainty: 0.4,
            },
        ),
        (
            "polarity",
            EngineCommand::SetPolarity {
                nslc: nslc.clone(),
                phase: Phase::P,
                polarity: Polarity::Down,
            },
        ),
        (
            "weight",
            EngineCommand::SetWeight {
                nslc: nslc.clone(),
                phase: Phase::P,
                weight: 2,
            },
        ),
        (
            "delete",
            EngineCommand::DeletePick {
                nslc: nslc.clone(),
                phase: Phase::P,
            },
        ),
        ("undo", EngineCommand::Undo),
        ("redo", EngineCommand::Redo),
        (
            "autopick",
            EngineCommand::AutoPick {
                method: PickMethod::StaLta,
            },
        ),
        (
            "locate",
            EngineCommand::Locate {
                model: "taiwan_h14_1d".into(),
                station_terms: false,
            },
        ),
        ("magnitudes", EngineCommand::ComputeMagnitudes),
    ]
}

#[test]
fn a_locate_job_reports_progress_and_keeps_the_engine_responsive() {
    let bench = locate_bench(Duration::from_millis(2_500));
    bench
        .eng
        .send(EngineCommand::SetViewport(live_row()))
        .unwrap();
    let drained = Instant::now() + Duration::from_millis(150);
    while Instant::now() < drained {
        let _ = bench.events.recv_timeout(Duration::from_millis(20));
    }
    bench
        .eng
        .send(EngineCommand::Locate {
            model: "taiwan_h14_1d".into(),
            station_terms: false,
        })
        .unwrap();
    let started = wait_view(&bench.events, Duration::from_secs(2), |view| {
        view.pending.as_deref() == Some("locating")
            && view
                .progress
                .as_ref()
                .is_some_and(|progress| progress.stage == "locating" && progress.total == 0)
            && view.origin.is_none()
    });
    let picks = started.picks.clone();
    assert_eq!(
        started
            .prerequisites
            .locate
            .as_ref()
            .map(|m| m.key.as_str()),
        Some("event.busy")
    );
    assert_eq!(
        started
            .prerequisites
            .autopick
            .as_ref()
            .map(|m| m.key.as_str()),
        Some("event.busy")
    );
    assert_eq!(
        started
            .prerequisites
            .magnitudes
            .as_ref()
            .map(|m| m.key.as_str()),
        Some("event.busy")
    );
    for (name, command) in locked_commands() {
        bench.eng.send(command).unwrap();
        let refused = wait_view(&bench.events, Duration::from_secs(2), |view| {
            view.message
                .as_ref()
                .is_some_and(|message| message.key == "event.busy")
                && view.picks == picks
                && view.origin.is_none()
                && view.pending.as_deref() == Some("locating")
        });
        assert_eq!(
            refused
                .prerequisites
                .locate
                .as_ref()
                .map(|m| m.key.as_str()),
            Some("event.busy"),
            "{name}"
        );
        assert_eq!(
            refused
                .prerequisites
                .autopick
                .as_ref()
                .map(|m| m.key.as_str()),
            Some("event.busy"),
            "{name}"
        );
        assert_eq!(
            refused
                .prerequisites
                .magnitudes
                .as_ref()
                .map(|m| m.key.as_str()),
            Some("event.busy"),
            "{name}"
        );
    }
    // Move the live window after the edits were refused, so a frame has to be
    // drawn while the locate job is still inside its delay.
    bench.clock.set(bench.clock.get() + 5.0);
    let deadline = Instant::now() + Duration::from_millis(600);
    let mut frames = 0usize;
    let mut stats = 0usize;
    while Instant::now() < deadline {
        match bench.events.recv_timeout(Duration::from_millis(30)) {
            Ok(EngineEvent::Frame(_)) => frames += 1,
            Ok(EngineEvent::Stats(_)) => stats += 1,
            Ok(EngineEvent::EventChanged(view)) => {
                assert!(
                    view.origin.is_none(),
                    "locate finished before the delay elapsed"
                );
                assert_eq!(view.picks, picks);
            }
            Ok(_) => {}
            Err(_) => {}
        }
    }
    assert!(frames >= 1, "frames kept arriving during the job");
    assert!(stats >= 1, "stats kept arriving during the job");
    let located = wait_view(&bench.events, Duration::from_secs(8), |view| {
        view.origin.is_some()
    });
    assert_eq!(located.picks, picks);
    assert!(located.pending.is_none());
    assert!(located.progress.is_none());
    bench.eng.shutdown();
}

#[test]
fn cancel_job_leaves_the_picks_and_reports_cancelled() {
    let bench = locate_bench(Duration::from_millis(1_500));
    bench
        .eng
        .send(EngineCommand::Locate {
            model: "taiwan_h14_1d".into(),
            station_terms: false,
        })
        .unwrap();
    let started = wait_view(&bench.events, Duration::from_secs(2), |view| {
        view.pending.as_deref() == Some("locating") && view.origin.is_none()
    });
    let picks = started.picks.clone();
    bench.eng.send(EngineCommand::CancelJob).unwrap();
    let cancelled = wait_view(&bench.events, Duration::from_secs(3), |view| {
        view.message
            .as_ref()
            .is_some_and(|message| message.key == "event.cancelled")
    });
    assert!(cancelled.pending.is_none());
    assert!(cancelled.progress.is_none());
    assert!(cancelled.origin.is_none());
    assert_eq!(cancelled.picks, picks);
    let deadline = Instant::now() + Duration::from_millis(400);
    while Instant::now() < deadline {
        if let Ok(EngineEvent::EventChanged(view)) =
            bench.events.recv_timeout(Duration::from_millis(30))
        {
            assert!(view.origin.is_none(), "a cancelled locate was applied");
            assert_eq!(view.picks, picks);
        }
    }
    bench.eng.shutdown();
}

#[test]
fn close_event_drops_a_locate_that_is_still_running() {
    let bench = locate_bench(Duration::from_millis(1_500));
    bench
        .eng
        .send(EngineCommand::Locate {
            model: "taiwan_h14_1d".into(),
            station_terms: false,
        })
        .unwrap();
    let _ = wait_view(&bench.events, Duration::from_secs(2), |view| {
        view.pending.as_deref() == Some("locating")
    });
    bench.eng.send(EngineCommand::CloseEvent).unwrap();
    let closed = wait_view(&bench.events, Duration::from_secs(2), |view| {
        view.mode == "monitor"
    });
    assert!(closed.origin.is_none());
    assert!(closed.picks.is_empty());
    assert!(closed.pending.is_none());
    assert!(closed.progress.is_none());
    let deadline = Instant::now() + Duration::from_millis(1_800);
    while Instant::now() < deadline {
        if let Ok(EngineEvent::EventChanged(view)) =
            bench.events.recv_timeout(Duration::from_millis(30))
        {
            assert_eq!(view.mode, "monitor");
            assert!(view.origin.is_none(), "a stale locate was applied");
            assert!(view.picks.is_empty());
            assert_ne!(
                view.message.as_ref().map(|message| message.key.as_str()),
                Some("event.cancelled")
            );
        }
    }
    bench.eng.shutdown();
}

#[test]
fn build_tables_still_runs_while_a_job_is_pending() {
    let clock = Arc::new(ManualClock::new(2_000.0));
    let eng = Engine::spawn(
        EngineConfig {
            job_delay: Duration::from_millis(1_500),
            ..test_config()
        },
        Arc::clone(&clock) as Arc<dyn EngineClock>,
    );
    let events = eng.events();
    let channels = ["NACB", "SSLB", "TPUB"]
        .into_iter()
        .map(|sta| Nslc::new("TW", sta, "", "BHZ"))
        .collect::<Vec<_>>();
    eng.send(EngineCommand::AnalyzeWindow {
        channels: channels.clone(),
        t0: 1_000.0,
        t1: 1_100.0,
    })
    .unwrap();
    let picks = [
        (channels[0].clone(), Phase::P, 1_010.0),
        (channels[0].clone(), Phase::S, 1_016.0),
        (channels[1].clone(), Phase::P, 1_012.0),
        (channels[2].clone(), Phase::P, 1_014.0),
    ];
    for (nslc, phase, time) in picks {
        eng.send(EngineCommand::PlacePick { nslc, phase, time })
            .unwrap();
    }
    let ready = wait_view(&events, Duration::from_secs(2), |view| {
        view.picks.len() == 4 && view.prerequisites.locate.is_none()
    });
    let picks = ready.picks.clone();
    eng.send(EngineCommand::Locate {
        model: "taiwan_h14_1d".into(),
        station_terms: false,
    })
    .unwrap();
    let _ = wait_view(&events, Duration::from_secs(2), |view| {
        view.pending.as_deref() == Some("locating")
    });
    // No station metadata, so this does not queue a 3-D build. It must still
    // run, rather than come back as event.busy.
    eng.send(EngineCommand::BuildTables3d).unwrap();
    let tables = wait_view(&events, Duration::from_secs(2), |view| {
        view.message
            .as_ref()
            .is_some_and(|message| message.key == "event.no_stations_for_tables")
    });
    assert_eq!(tables.pending.as_deref(), Some("locating"));
    assert_eq!(tables.picks, picks);
    assert!(tables.origin.is_none());
    eng.send(EngineCommand::CancelJob).unwrap();
    let cancelled = wait_view(&events, Duration::from_secs(3), |view| {
        view.message
            .as_ref()
            .is_some_and(|message| message.key == "event.cancelled")
    });
    assert_eq!(cancelled.picks, picks);
    assert!(cancelled.origin.is_none());
    eng.shutdown();
}
