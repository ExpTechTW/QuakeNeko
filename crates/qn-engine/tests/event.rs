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
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("dataselect") {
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
    let picked = wait_view(&events, Duration::from_secs(180), |view| {
        view.pending.as_deref() != Some("loading")
            && view.pending.as_deref() != Some("picking")
            && view.associated.is_some()
    });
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
    let noise = wait_view(&events, Duration::from_secs(180), |view| {
        view.associated.is_some() && view.pending.is_none()
    });
    assert_eq!(noise.associated, Some(0), "{:?}", noise.message);
    assert!(noise.picks.is_empty(), "{:?}", noise.picks);
    let message = noise.message.expect("an explicit result");
    assert_eq!(message.key, "event.no_earthquake", "{message:?}");
    assert!(noise.rejected.is_some(), "{message:?}");
    eng.shutdown();
}
