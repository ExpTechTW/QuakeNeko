//! Event commands: edits, scope, the event folder, frames, the mock archive,
//! and the 2026-11-08 event.

mod common;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError};
use qn_core::{Nslc, Phase, Polarity};
use qn_engine::{
    DisplayOptions, Engine, EngineClock, EngineCommand, EngineConfig, EngineEvent, EngineHandle,
    EventView, ExportFormat, FetchLimits, ManualClock, RowKind, RowSpec, RowState, SavedEventsView,
    TimeWindow, ViewportSpec, decode_frame,
};

use common::{HttpReply, MockHttp, MockSeedlink, fixture, sl_packets, warm_gf_store};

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
        seedlink_timeout: Duration::from_secs(60),
        seedlink_keepalive: Duration::ZERO,
        reconnect_min: Duration::from_secs(30),
        reconnect_max: Duration::from_secs(30),
        fdsn_timeout: Duration::from_secs(5),
        discover_timeout: Duration::from_secs(5),
        problem_interval: Duration::from_secs(60),
        data_dir: None,
        // Refused immediately, so the suite never calls USGS.
        catalog_url: Some("http://127.0.0.1:1".into()),
        events_dir: None,
        offline: false,
        auto_build_tables3d: false,
        job_delay: Duration::ZERO,
        step_delay: Duration::ZERO,
        ..EngineConfig::default()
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
    let mut started = false;
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(30)) {
            Ok(EngineEvent::EventChanged(view)) => {
                started |= view.pending.is_some();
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
                if started && view.pending.is_none() && view.associated.is_some() {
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

fn temp_events_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "qn-engine-events-{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn wait_saved(rx: &Receiver<EngineEvent>, timeout: Duration) -> SavedEventsView {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(EngineEvent::SavedEvents(view)) = rx.recv_timeout(Duration::from_millis(30)) {
            return view;
        }
    }
    panic!("timed out waiting for the saved events notice");
}

fn has_message(view: &EventView, key: &str) -> bool {
    view.message
        .as_ref()
        .is_some_and(|message| message.key == key)
}

#[test]
fn picks_work_without_an_event_grow_the_scope_and_land_in_frames() {
    let clock = Arc::new(ManualClock::new(10_000.0));
    let eng = Engine::spawn(test_config(), Arc::clone(&clock) as Arc<dyn EngineClock>);
    let events = eng.events();
    let channel = Nslc::new("TW", "NACB", "", "BHZ");
    eng.send(EngineCommand::SetViewport(ViewportSpec {
        id: "main".into(),
        rows: vec![RowSpec::new(channel.clone(), RowKind::Wave)],
        window: TimeWindow::Fixed {
            t0: 9_700.0,
            t1: 9_900.0,
        },
        px_width: 400.0,
        display: DisplayOptions::default(),
    }))
    .unwrap();
    eng.send(EngineCommand::PlacePick {
        nslc: channel.clone(),
        phase: Phase::P,
        time: 9_800.0,
    })
    .unwrap();
    let placed = wait_view(&events, Duration::from_secs(2), |view| {
        view.picks.len() == 1
    });
    assert!(placed.dirty);
    assert!(placed.path.is_none());
    let scope = placed.scope.clone().expect("a pick makes a scope");
    assert!((scope.t0 - 9_740.0).abs() < 1e-6);
    assert!((scope.t1 - 9_920.0).abs() < 1e-6);
    assert_eq!(scope.channels, vec!["TW.NACB..BHZ"]);
    let locate = placed.prerequisites.locate.clone().unwrap();
    assert_eq!(locate.key, "event.need_picks");
    assert_eq!(locate.args.get("picks").map(String::as_str), Some("1"));
    assert_eq!(locate.args.get("stations").map(String::as_str), Some("1"));
    assert_eq!(
        placed
            .prerequisites
            .magnitudes
            .as_ref()
            .map(|message| message.key.as_str()),
        Some("event.locate_first")
    );
    assert!(placed.prerequisites.autopick.is_none());
    assert_eq!(placed.current_id, "e1");
    assert_eq!(placed.picks[0].id, "p1");
    assert_eq!(placed.picks[0].event_id.as_deref(), Some("e1"));
    let mut revision = placed.revision;
    let id = placed.picks[0].id.clone();

    eng.send(EngineCommand::SetPolarity {
        id: id.clone(),
        polarity: Polarity::Up,
    })
    .unwrap();
    eng.send(EngineCommand::MovePick {
        id: id.clone(),
        time: 9_810.0,
    })
    .unwrap();
    eng.send(EngineCommand::SetUncertainty {
        id: id.clone(),
        uncertainty: 0.3,
    })
    .unwrap();
    eng.send(EngineCommand::SetWeight {
        id: id.clone(),
        weight: 1,
    })
    .unwrap();
    eng.send(EngineCommand::Undo).unwrap();
    let undone = wait_view(&events, Duration::from_secs(2), |view| {
        view.picks.first().is_some_and(|pick| pick.weight == 3)
    });
    assert!((undone.picks[0].time - 9_810.0).abs() < 1e-6);
    assert_eq!(undone.picks[0].polarity, "up");
    assert!(undone.revision > revision);
    revision = undone.revision;
    eng.send(EngineCommand::Redo).unwrap();
    let redone = wait_view(&events, Duration::from_secs(2), |view| {
        view.picks.first().is_some_and(|pick| pick.weight == 1)
    });
    assert_eq!(redone.picks[0].source, "Manual");
    assert_eq!(redone.picks[0].method, "manual");
    assert!(redone.revision > revision);
    assert!((redone.scope.as_ref().unwrap().t1 - 9_930.0).abs() < 1e-6);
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

    eng.send(EngineCommand::DeletePick { id: id.clone() })
        .unwrap();
    let cleared = wait_view(&events, Duration::from_secs(2), |view| {
        view.picks.is_empty()
    });
    assert!(cleared.picks.is_empty());
    assert!(
        cleared.scope.is_some(),
        "deleting a pick does not shrink the scope"
    );
    eng.send(EngineCommand::MovePick { id, time: 1.0 }).unwrap();
    wait_view(&events, Duration::from_secs(2), |view| {
        has_message(view, "event.no_such_pick")
    });
    eng.send(EngineCommand::NewEvent).unwrap();
    let fresh = wait_view(&events, Duration::from_secs(2), |view| {
        view.current_id == "e2"
    });
    assert!(fresh.picks.is_empty() && fresh.other_picks.is_empty());
    assert!(fresh.reference.is_none());
    assert!(!fresh.dirty);
    assert_eq!(fresh.events.len(), 2, "a new event discards nothing");
    assert!(fresh.scope.is_some(), "the view stays where it was");
    eng.send(EngineCommand::Undo).unwrap();
    let back = wait_view(&events, Duration::from_secs(2), |view| {
        view.current_id == "e1"
    });
    assert_eq!(back.events.len(), 1, "undo takes the new event away");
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
    eng.send(common::connect(common::seedlink_source(
        "mock",
        &seedlink.addr,
        &http.url,
        false,
        vec![channel.clone()],
    )))
    .unwrap();
    // Ends well before `now`. An empty reply inside `empty_near_secs` of the
    // clock is reported as still loading, so this window has to be older.
    eng.send(EngineCommand::AutoPick {
        channels: vec![channel.clone()],
        t0: 1_000.0,
        t1: 2_000.0,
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

/// The fixture's channels, the bytes, and the decoded traces.
fn nov8_fixture() -> (Vec<Nslc>, Vec<u8>, Vec<qn_core::Trace>) {
    let bytes = fixture("event_20261108_1350/waveforms.mseed");
    let traces = qn_mseed::read_traces(&bytes).unwrap();
    let mut channels: Vec<Nslc> = traces.iter().map(|trace| trace.nslc.clone()).collect();
    channels.sort();
    channels.dedup();
    (channels, bytes, traces)
}

/// Stations the 2026-11-08 event picks on, from pick NSLC strings.
fn picked_stations(view: &EventView) -> Vec<String> {
    let mut ids: Vec<String> = view
        .picks
        .iter()
        .map(|pick| pick.nslc.split('.').take(2).collect::<Vec<_>>().join("."))
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// Every event view until auto-pick has finished (a result or a failure).
fn autopick_views(rx: &Receiver<EngineEvent>, timeout: Duration) -> Vec<EventView> {
    let deadline = Instant::now() + timeout;
    let mut views = Vec::new();
    let mut started = false;
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(30)) {
            Ok(EngineEvent::EventChanged(view)) => {
                started |= view.pending.is_some();
                let done = started && view.pending.is_none();
                views.push(*view);
                if done {
                    return views;
                }
            }
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let last = views
        .last()
        .map(|view| (&view.pending, &view.progress, &view.message));
    panic!("auto-pick did not finish, last {last:?}");
}

/// Waits until the engine holds every sample of `traces`, which the mock
/// SeedLink is streaming. It sends the fixture one channel after another, so
/// the last channel's first packet lands long before its last one: starting
/// once every channel had *some* samples raced auto-pick against the rest of
/// that channel, and on a loaded machine it saw only the first packets.
fn wait_for_live_fixture(eng: &EngineHandle, traces: &[qn_core::Trace]) {
    let mut expected: HashMap<&Nslc, usize> = HashMap::new();
    for trace in traces {
        *expected.entry(&trace.nslc).or_default() += trace.data.len();
    }
    // Only a safety net: the loop ends as soon as the last packet is in.
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let mut short: Vec<String> = expected
            .iter()
            .filter(|(nslc, want)| eng.samples(nslc).unwrap_or(0) < **want)
            .map(|(nslc, _)| nslc.to_string())
            .collect();
        if short.is_empty() {
            return;
        }
        short.sort();
        assert!(
            Instant::now() < deadline,
            "live packets did not all arrive: {short:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Regression for "auto-pick picks nothing and the progress is wrong": the
/// scope straddles a 10-minute archive chunk, the newer chunk answers at once
/// and the older one is held back. A channel holding only the newer chunk used
/// to count as ready, so PhaseNet ran on half of the window and the loading
/// count jumped from a partial value straight to picking. Now the job waits
/// for every chunk, counts channels, and reaches its total before picking.
#[test]
fn autopick_waits_for_every_archive_chunk_of_the_scope() {
    let (channels, _bytes, traces) = nov8_fixture();
    assert_eq!(channels.len(), 24);
    let boundary = nov8(50, 0.0);
    let release = Arc::new(AtomicBool::new(false));
    let older_seen = Arc::new(AtomicU32::new(0));
    let newer_answered = Arc::new(AtomicU32::new(0));
    let (gate, older, newer) = (
        Arc::clone(&release),
        Arc::clone(&older_seen),
        Arc::clone(&newer_answered),
    );
    let stations = station_text();
    let traces = Arc::new(traces);
    let http = MockHttp::spawn_concurrent(Arc::new(move |req| {
        if req.target.contains("dataselect") {
            let rows = common::parse_dataselect(&req.body_text());
            let is_older = rows.iter().any(|(_, t0, _)| *t0 < boundary - 1e-6);
            if is_older {
                older.fetch_add(1, Ordering::SeqCst);
                let start = Instant::now();
                while !gate.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(30) {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            let cut: Vec<qn_core::Trace> = rows
                .iter()
                .flat_map(|(nslc, t0, t1)| {
                    traces
                        .iter()
                        .filter(|trace| &trace.nslc == nslc)
                        .filter_map(|trace| trace.slice(*t0, *t1))
                        .collect::<Vec<_>>()
                })
                .collect();
            if !is_older {
                newer.fetch_add(1, Ordering::SeqCst);
            }
            if cut.is_empty() {
                HttpReply::empty(204)
            } else {
                HttpReply::bytes(
                    200,
                    "application/vnd.fdsn.mseed",
                    common::encode_traces(&cut),
                )
            }
        } else if req.target.contains("station") {
            HttpReply::text(200, stations.as_str())
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    // Long after the window, so no near-now archive rule applies.
    let now = qn_core::time::from_ymdhms(2026, 11, 8, 14, 30, 0.0);
    let clock = Arc::new(ManualClock::new(now));
    let eng = Engine::spawn(test_config(), clock as Arc<dyn EngineClock>);
    let events = eng.events();
    eng.send(common::connect(common::seedlink_source(
        "fixture",
        &seedlink.addr,
        &http.url,
        false,
        channels.clone(),
    )))
    .unwrap();
    // The wave rows are the verticals; the engine adds the horizontals.
    let verticals: Vec<Nslc> = channels
        .iter()
        .filter(|nslc| nslc.cha.ends_with('Z'))
        .cloned()
        .collect();
    assert_eq!(verticals.len(), 8);
    let (t0, t1) = (nov8(49, 30.0), nov8(52, 0.0));
    eng.send(EngineCommand::AutoPick {
        channels: verticals,
        t0,
        t1,
    })
    .unwrap();

    // Every newer chunk answers while the older ones are held back.
    let mut before: Vec<EventView> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut quiet_since: Option<Instant> = None;
    while Instant::now() < deadline {
        if let Ok(EngineEvent::EventChanged(view)) = events.recv_timeout(Duration::from_millis(20))
        {
            before.push(*view);
        }
        let all_newer = newer_answered.load(Ordering::SeqCst) >= 3;
        if all_newer && older_seen.load(Ordering::SeqCst) >= 1 {
            let since = *quiet_since.get_or_insert_with(Instant::now);
            // Many ticks (20 ms each) with the newer data in the store.
            if since.elapsed() > Duration::from_millis(800) {
                break;
            }
        }
    }
    assert!(
        newer_answered.load(Ordering::SeqCst) >= 3,
        "the newer chunks were not requested"
    );
    for view in &before {
        assert_eq!(
            view.pending.as_deref(),
            Some("loading"),
            "the job started while an archive chunk was outstanding: {:?}",
            view.progress
        );
    }
    let waiting = before.last().expect("a loading notice");
    let progress = waiting.progress.clone().expect("loading progress");
    assert_eq!(progress.stage, "loading");
    assert_eq!(progress.total, 24, "the count is scope channels");
    assert!(progress.done < 24, "{progress:?}");
    assert_eq!(waiting.scope.as_ref().unwrap().channels.len(), 24);

    release.store(true, Ordering::SeqCst);
    let after = autopick_views(&events, Duration::from_secs(180));
    let mut stages: Vec<(String, u32, u32)> = Vec::new();
    for view in before.iter().chain(&after) {
        if let Some(p) = &view.progress {
            stages.push((p.stage.clone(), p.done, p.total));
        }
    }
    let first_picking = stages
        .iter()
        .position(|(stage, _, _)| stage != "loading")
        .expect("a stage after loading");
    assert_eq!(
        stages[first_picking - 1],
        ("loading".to_string(), 24, 24),
        "loading reaches its total before the next stage: {stages:?}"
    );
    let loading_done: Vec<u32> = stages[..first_picking]
        .iter()
        .map(|(_, done, _)| *done)
        .collect();
    assert!(
        loading_done.windows(2).all(|pair| pair[0] <= pair[1]),
        "{loading_done:?}"
    );
    let order: Vec<&str> =
        stages
            .iter()
            .map(|(stage, _, _)| stage.as_str())
            .fold(Vec::new(), |mut acc, stage| {
                if acc.last() != Some(&stage) {
                    acc.push(stage);
                }
                acc
            });
    assert_eq!(
        order,
        [
            "loading",
            "model",
            "picking",
            "associating",
            "locating",
            "magnitudes"
        ]
    );
    let picking_total = stages
        .iter()
        .filter(|(stage, _, _)| stage == "picking")
        .map(|(_, _, total)| *total)
        .max();
    assert_eq!(picking_total, Some(8), "the picking count is stations");

    let done = after.last().unwrap();
    assert_eq!(done.associated, Some(1), "{:?}", done.message);
    let message = done.message.clone().expect("a result message");
    assert_eq!(message.key, "event.auto_result", "{message:?}");
    assert_eq!(message.args["events"], "1");
    assert_eq!(message.args["associated"], done.picks.len().to_string());
    assert_eq!(message.args["unassociated"], done.unassociated.to_string());
    assert_eq!(done.rejected, Some(done.unassociated));
    assert_eq!(done.events.len(), 1, "the empty event gave way");
    assert!(done.origin.is_some(), "the new event is located");
    let stations = picked_stations(done);
    assert!(stations.len() >= 5, "{stations:?}");
    for pick in &done.picks {
        assert!(
            (nov8(50, 20.0)..=nov8(51, 40.0)).contains(&pick.time),
            "{} at {}",
            pick.nslc,
            pick.time
        );
    }
    eng.shutdown();
}

/// Regression for a loading count that went backwards on real data (8 / 24,
/// then 0 / 24): near-now archive gaps are asked again once their empty answer
/// expires, which took counted channels back while the recheck was in flight.
/// A channel that has settled stays counted until the job starts.
#[test]
fn the_loading_count_never_goes_back_when_near_now_gaps_are_rechecked() {
    let (channels, _bytes, traces) = nov8_fixture();
    let release = Arc::new(AtomicBool::new(false));
    let gate = Arc::clone(&release);
    let fixture_end = nov8(54, 0.0);
    let stations = station_text();
    let traces = Arc::new(traces);
    let http = MockHttp::spawn_concurrent(Arc::new(move |req| {
        if req.target.contains("dataselect") {
            let rows = common::parse_dataselect(&req.body_text());
            if rows.iter().any(|(nslc, _, _)| nslc.sta == "YULB") {
                let start = Instant::now();
                while !gate.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(30) {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            if rows.iter().all(|(_, t0, _)| *t0 >= fixture_end - 1e-6) {
                // A slow recheck of the near-now gap after the fixture's end.
                std::thread::sleep(Duration::from_millis(600));
            }
            let cut: Vec<qn_core::Trace> = rows
                .iter()
                .flat_map(|(nslc, t0, t1)| {
                    traces
                        .iter()
                        .filter(|trace| &trace.nslc == nslc)
                        .filter_map(|trace| trace.slice(*t0, *t1))
                        .collect::<Vec<_>>()
                })
                .collect();
            if cut.is_empty() {
                HttpReply::empty(204)
            } else {
                HttpReply::bytes(
                    200,
                    "application/vnd.fdsn.mseed",
                    common::encode_traces(&cut),
                )
            }
        } else if req.target.contains("station") {
            HttpReply::text(200, stations.as_str())
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    // The window runs two minutes past the fixture's end and ends two minutes
    // before now, so its last two minutes are a near-now archive gap.
    let now = nov8(58, 0.0);
    let clock = Arc::new(ManualClock::new(now));
    // The held YULB requests must not time out into a failure.
    let config = EngineConfig {
        fdsn_timeout: Duration::from_secs(30),
        ..test_config()
    };
    let eng = Engine::spawn(config, Arc::clone(&clock) as Arc<dyn EngineClock>);
    let events = eng.events();
    eng.send(common::connect(common::seedlink_source(
        "fixture",
        &seedlink.addr,
        &http.url,
        false,
        channels.clone(),
    )))
    .unwrap();
    eng.send(EngineCommand::AutoPick {
        channels: channels.clone(),
        t0: nov8(52, 0.0),
        t1: nov8(56, 0.0),
    })
    .unwrap();
    let mut counts: Vec<u32> = Vec::new();
    let record = |view: &EventView, counts: &mut Vec<u32>| {
        if let Some(progress) = view.progress.as_ref().filter(|p| p.stage == "loading") {
            assert_eq!(progress.total, 24);
            counts.push(progress.done);
        }
    };
    // Everything outside YULB's request batch (8 channels) settles; that
    // batch is held back.
    let settled = wait_view(&events, Duration::from_secs(20), |view| {
        view.progress
            .as_ref()
            .is_some_and(|p| p.stage == "loading" && p.done >= 16)
    });
    record(&settled, &mut counts);
    // The near-now empties expire and are asked again, slowly.
    clock.set(now + 61.0);
    let deadline = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < deadline {
        if let Ok(EngineEvent::EventChanged(view)) = events.recv_timeout(Duration::from_millis(20))
        {
            assert_eq!(view.pending.as_deref(), Some("loading"));
            record(&view, &mut counts);
        }
    }
    release.store(true, Ordering::SeqCst);
    for view in autopick_views(&events, Duration::from_secs(60)) {
        record(&view, &mut counts);
    }
    assert!(
        counts.windows(2).all(|pair| pair[0] <= pair[1]),
        "the loading count went back: {counts:?}"
    );
    assert_eq!(counts.last(), Some(&24), "{counts:?}");
    eng.shutdown();
}

/// Regression for a live window: a scope that ends at now and includes a
/// channel that never sends data used to stay "loading" for as long as the
/// live tail and the near-now archive gap lasted (minutes), so auto-pick
/// never ran. The tail is latency, not something to wait for: the job picks
/// what is held and names the silent channel.
#[test]
fn a_live_scope_does_not_wait_for_a_channel_without_data() {
    warm_gf_store();
    let (channels, bytes, traces) = nov8_fixture();
    let stations = station_text();
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("station") {
            HttpReply::text(200, stations.as_str())
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, sl_packets(&bytes, 1));
    let dead = Nslc::new("TW", "KMNB", "10", "BHZ");
    let mut streams = channels.clone();
    streams.push(dead.clone());
    let now = nov8(52, 0.0);
    let clock = Arc::new(ManualClock::new(now));
    let eng = Engine::spawn(test_config(), clock as Arc<dyn EngineClock>);
    let events = eng.events();
    eng.send(common::connect(common::seedlink_source(
        "fixture",
        &seedlink.addr,
        &http.url,
        false,
        streams,
    )))
    .unwrap();
    wait_for_live_fixture(&eng, &traces);
    let mut picked = channels.clone();
    picked.push(dead.clone());
    // What the page sends for a live 150 s window: it ends at the engine's now.
    eng.send(EngineCommand::AutoPick {
        channels: picked,
        t0: now - 150.0,
        t1: now,
    })
    .unwrap();
    let views = autopick_views(&events, Duration::from_secs(60));
    let done = views.last().unwrap();
    assert_eq!(done.associated, Some(1), "{:?}", done.message);
    let message = done.message.clone().expect("a result message");
    assert_eq!(message.key, "event.auto_result_missing", "{message:?}");
    assert_eq!(message.args["events"], "1");
    assert_eq!(message.args["channels"], dead.to_string());
    assert!(picked_stations(done).len() >= 5, "{:?}", done.picks);
    for view in &views {
        if let Some(progress) = view.progress.as_ref().filter(|p| p.stage == "loading") {
            assert_eq!(progress.total, 25, "{progress:?}");
        }
    }
    eng.shutdown();
}

/// The engine clock running from `base`, like the product's network clock,
/// once [`RunningClock::start`] has been called. Every running reading is
/// also 5 ms after the previous one: in the app, drawing the frames of a tick
/// takes that long, so two readings in one tick differ. Before `start` it
/// reads `base`, so however long the setup takes on a loaded machine, the
/// window the test asks for is the same.
struct RunningClock {
    base: f64,
    started: OnceLock<Instant>,
    reads: AtomicU32,
}

impl RunningClock {
    fn new(base: f64) -> Self {
        Self {
            base,
            started: OnceLock::new(),
            reads: AtomicU32::new(0),
        }
    }

    fn start(&self) {
        let _ = self.started.set(Instant::now());
    }
}

impl EngineClock for RunningClock {
    fn now(&self) -> f64 {
        let Some(started) = self.started.get() else {
            return self.base;
        };
        let reads = self.reads.fetch_add(1, Ordering::SeqCst);
        self.base + started.elapsed().as_secs_f64() + f64::from(reads) * 0.005
    }
}

/// Regression for the real live window (scenario A): with a clock that keeps
/// running, the visible windows were refreshed at one instant and the scope
/// checked at a later one, so the scheduler treated the latency tail as live
/// (never fetched) while the check counted it as owed. Auto-pick then waited
/// about a minute, until live data had filled the tail.
#[test]
fn a_live_scope_does_not_wait_for_the_latency_tail_with_a_running_clock() {
    warm_gf_store();
    let (channels, bytes, traces) = nov8_fixture();
    let stations = station_text();
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("station") {
            HttpReply::text(200, stations.as_str())
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, sl_packets(&bytes, 1));
    // The live data ends at 13:54:00, 30 s before now: a latency tail.
    let clock = Arc::new(RunningClock::new(nov8(54, 30.0)));
    let eng = Engine::spawn(test_config(), Arc::clone(&clock) as Arc<dyn EngineClock>);
    let events = eng.events();
    eng.send(common::connect(common::seedlink_source(
        "fixture",
        &seedlink.addr,
        &http.url,
        false,
        channels.clone(),
    )))
    .unwrap();
    wait_for_live_fixture(&eng, &traces);
    // Every packet is in; from here on the clock runs, as it does in the app.
    clock.start();
    let now = clock.now();
    let started = Instant::now();
    eng.send(EngineCommand::AutoPick {
        channels: channels.clone(),
        t0: now - 300.0,
        t1: now,
    })
    .unwrap();
    // A safety net longer than the stall the assertion below catches, so a
    // stall is reported by that assertion.
    let views = autopick_views(&events, Duration::from_secs(120));
    let done = views.last().unwrap();
    // The regression bug caused auto-pick to stall ~60 s waiting for the live
    // tail; allow 25 s of wall-clock slack for 4-core CI contention when all
    // 23 event tests run in parallel.
    assert!(
        started.elapsed() < Duration::from_secs(25),
        "auto-pick waited {:?} for the latency tail",
        started.elapsed()
    );
    assert_eq!(done.associated, Some(1), "{:?}", done.message);
    assert_eq!(
        done.message.as_ref().map(|message| message.key.as_str()),
        Some("event.auto_result")
    );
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
    eng.send(common::connect(common::seedlink_source(
        "fixture",
        &seedlink,
        &http.url,
        true,
        Vec::new(),
    )))
    .unwrap();
    eng.send(EngineCommand::AutoPick {
        channels: channels.clone(),
        t0: nov8(47, 0.0),
        t1: nov8(54, 0.0),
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

/// East of Hokkaido, the centre of a default-depth grid cell (43.5–44° N,
/// 147.5–148° E): an epicentre found near it stays in the cell.
const EAST_OF_HOKKAIDO: (f64, f64) = (43.75, 147.75);

/// The default-depth grid's depth at [`EAST_OF_HOKKAIDO`] (48.6 km), where
/// the desk holds a depth its stations cannot resolve.
fn default_depth_east_of_hokkaido() -> f64 {
    let (lat, lon) = EAST_OF_HOKKAIDO;
    qn_pipeline::default_depth::DefaultDepthGrid::load_default()
        .expect("the bundled grid")
        .lookup(lat, lon)
        .expect("a gridded cell")
        .depth_km
}

/// A network outside the Taiwan models (stations 170–800 km west of a
/// source east of Hokkaido, all on one side, their times in AK135): the
/// chosen Taiwan model is no candidate there; JMA2001, Japan's model whose
/// box holds the stations, and AK135 are, and AK135, in which the times
/// were made, fits them more than 10 % better: the desk keeps it and says
/// so, with both misfits. The nearest station is too far to resolve the
/// depth: it is held at the default-depth grid's depth there (the source's
/// depth), marked fixed, its source `seismicity_prior`.
#[test]
fn locate_outside_taiwan_uses_ak135() {
    let timing = qn_velocity::BundledModel::with_role(qn_velocity::Role::DeskGlobal);
    let ((lat0, lon0), time0) = (EAST_OF_HOKKAIDO, 1_000.0);
    let depth0 = default_depth_east_of_hokkaido();
    assert_eq!(depth0, 48.6);
    let (located, n) = locate_east_of_hokkaido(timing, depth0);
    let why = format!("{:?}", located.message);
    let origin = located.origin.clone().expect(&why);
    assert_eq!(origin.velocity_model, "AK135");
    let note = located.message.as_ref().expect("a note");
    assert_eq!(note.key, "event.global_model");
    assert_eq!(note.args.get("model").map(String::as_str), Some("AK135"));
    assert_eq!(
        note.args.get("regional").map(String::as_str),
        Some("JMA2001")
    );
    assert_eq!(
        note.args.get("chosen_model").map(String::as_str),
        Some("Taiwan H14 1-D + station terms")
    );
    let misfit: f64 = note.args["misfit"].parse().expect("misfit");
    let regional: f64 = note.args["regional_misfit"].parse().expect("misfit");
    assert!(misfit < 0.1, "{note:?}");
    assert!(
        misfit < qn_pipeline::locate::GLOBAL_MISFIT_RATIO * regional,
        "{note:?}"
    );
    assert!(!located.fallback_1d);
    let (lat, lon) = (origin.lat.unwrap(), origin.lon.unwrap());
    let off = qn_core::geo::distance_km(lat, lon, lat0, lon0);
    assert!(off < 2.0, "{off} km: {origin:?}");
    assert!(origin.depth_fixed, "{origin:?}");
    assert_eq!(
        origin.depth_source,
        qn_core::DepthSource::SeismicityPrior,
        "{origin:?}"
    );
    assert_eq!(origin.depth_km, Some(depth0));
    assert!((origin.time.unwrap() - time0).abs() < 0.5, "{origin:?}");
    // Every pick is used, the farthest 800 km away.
    assert_eq!(origin.arrivals.iter().filter(|a| a.used).count(), n);
}

/// Places P picks on eight stations 170–800 km west of a source at
/// [`EAST_OF_HOKKAIDO`] (S on every third), timed in `timing` for a source
/// at `depth0` km and t0 = 1000 s, then locates them on the Taiwan H14 1-D
/// model with station terms. Returns the settled view and the pick count.
fn locate_east_of_hokkaido(timing: qn_velocity::BundledModel, depth0: f64) -> (EventView, usize) {
    let table = qn_engine::assets::global_travel_times(timing).expect("a travel-time table");
    let ((lat0, lon0), time0) = (EAST_OF_HOKKAIDO, 1_000.0);
    let mut text = String::new();
    let mut channels = Vec::new();
    let mut picks = Vec::new();
    for i in 0..8usize {
        let az = 200.0 + 10.0 * ((i * 3) % 8) as f64;
        let d = 170.0 + 90.0 * i as f64;
        let (lat, lon) = qn_core::geo::destination(lat0, lon0, az, d);
        let sta = format!("R{i}");
        text.push_str(&format!(
            "JP|{sta}|{lat:.5}|{lon:.5}|0|{sta}|2000-01-01T00:00:00|\n"
        ));
        let nslc = Nslc::new("JP", &sta, "", "HNZ");
        let delta = d / qn_core::geo::KM_PER_DEG;
        picks.push((
            nslc.clone(),
            Phase::P,
            time0 + table.p(delta, depth0).unwrap(),
        ));
        if i.is_multiple_of(3) {
            picks.push((
                nslc.clone(),
                Phase::S,
                time0 + table.s(delta, depth0).unwrap(),
            ));
        }
        channels.push(nslc);
    }
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("station") {
            HttpReply::text(200, &text)
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    let clock = Arc::new(ManualClock::new(2_000.0));
    let eng = Engine::spawn(test_config(), clock as Arc<dyn EngineClock>);
    let events = eng.events();
    eng.send(common::connect(common::seedlink_source(
        "mock",
        &seedlink.addr,
        &http.url,
        false,
        channels.clone(),
    )))
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut stations = 0usize;
    while Instant::now() < deadline && stations < channels.len() {
        if let Ok(EngineEvent::StationsUpdated { stations: list }) =
            events.recv_timeout(Duration::from_millis(30))
        {
            stations = list.len();
        }
    }
    assert_eq!(stations, channels.len(), "mock station text");
    let n = picks.len();
    for (nslc, phase, time) in picks {
        eng.send(EngineCommand::PlacePick { nslc, phase, time })
            .unwrap();
    }
    let ready = wait_view(&events, Duration::from_secs(2), |view| {
        view.prerequisites.locate.is_none() && view.picks.len() == n
    });
    assert_eq!(ready.picks.len(), n);
    eng.send(EngineCommand::Locate {
        model: "taiwan_h14_1d".into(),
        station_terms: true,
    })
    .unwrap();
    let located = wait_view(&events, Duration::from_secs(20), |view| {
        view.origin.is_some()
            || view.message.as_ref().is_some_and(|m| {
                !m.key.starts_with("event.global_model") && !m.key.starts_with("event.other_model")
            })
    });
    eng.shutdown();
    (located, n)
}

/// The same network with times made in JMA2001 for a source at the
/// default-depth grid's depth there: the chosen Taiwan model is no
/// candidate, Japan's JMA2001 fits the picks and AK135 does not fit them
/// 10 % better, so the desk keeps JMA2001 and says it used another region's
/// model because the chosen one does not cover the stations.
#[test]
fn locate_outside_taiwan_uses_another_regions_model() {
    let timing = qn_velocity::BundledModel::get("jma2001").expect("JMA2001");
    let ((lat0, lon0), time0) = (EAST_OF_HOKKAIDO, 1_000.0);
    let depth0 = default_depth_east_of_hokkaido();
    let (located, n) = locate_east_of_hokkaido(timing, depth0);
    let why = format!("{:?}", located.message);
    let origin = located.origin.clone().expect(&why);
    assert_eq!(origin.velocity_model, "JMA2001");
    let note = located.message.as_ref().expect("a note");
    assert_eq!(note.key, "event.other_model_outside");
    assert_eq!(note.args.get("model").map(String::as_str), Some("JMA2001"));
    assert_eq!(
        note.args.get("chosen_model").map(String::as_str),
        Some("Taiwan H14 1-D + station terms")
    );
    let misfit: f64 = note.args["misfit"].parse().expect("misfit");
    assert!(misfit < 0.1, "{note:?}");
    assert!(!located.fallback_1d);
    let (lat, lon) = (origin.lat.unwrap(), origin.lon.unwrap());
    let off = qn_core::geo::distance_km(lat, lon, lat0, lon0);
    assert!(off < 2.0, "{off} km: {origin:?}");
    assert_eq!(origin.depth_km, Some(depth0));
    assert_eq!(origin.depth_source, qn_core::DepthSource::SeismicityPrior);
    assert!((origin.time.unwrap() - time0).abs() < 0.5, "{origin:?}");
    assert_eq!(origin.arrivals.iter().filter(|a| a.used).count(), n);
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
    eng.send(common::connect(common::seedlink_source(
        "mock",
        &seedlink.addr,
        &http.url,
        false,
        channels.clone(),
    )))
    .unwrap();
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
                spectro_window_s: None,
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
    eng.send(common::connect(common::seedlink_source(
        "fixture",
        &seedlink.addr,
        &http.url,
        false,
        channels.clone(),
    )))
    .unwrap();
    eng.send(EngineCommand::AutoPick {
        channels: channels.clone(),
        t0: nov8(47, 0.0),
        t1: nov8(54, 0.0),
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
        [
            "loading",
            "model",
            "picking",
            "associating",
            "locating",
            "magnitudes"
        ],
        "auto-pick stages"
    );
    assert!(
        first.picking_complete,
        "picking should reach its instrument total"
    );
    assert_eq!(picked.associated, Some(1), "{:?}", picked.message);
    assert!(picked.origin.is_some(), "auto-pick locates the event");
    let scope = picked.scope.clone().expect("auto-pick sets the scope");
    assert_eq!(scope.t0, nov8(47, 0.0));
    assert_eq!(scope.t1, nov8(54, 0.0));
    assert_eq!(scope.channels.len(), channels.len());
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
        view.origin.is_some() && view.pending.is_none() && view.revision > picked.revision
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
    // Four stations since the SNR gate (docs/ASSOCIATION.md): NACB's only P
    // (p 0.63) has a 1–8 Hz SNR of 1.5 and is no longer picked; the other
    // five stations' picks are as before, and the location keeps four.
    assert!(origin.n_stations >= 4);
    assert!(!origin.unreliable);
    let json = serde_json::to_string(&located).unwrap();
    assert!(!json.contains("NaN"));
    assert!(!located.origin_stale);

    // A manual pick keeps the origin, marks it stale and the event edited.
    let manual = Nslc::new("TW", "KMNB", "", "BHZ");
    eng.send(EngineCommand::PlacePick {
        nslc: manual.clone(),
        phase: Phase::P,
        time: nov8(48, 10.0),
    })
    .unwrap();
    let edited = wait_view(&events, Duration::from_secs(2), |view| view.origin_stale);
    assert_eq!(edited.origin, located.origin);

    // Picking a quiet window keeps the edited event and all its picks, and
    // makes that window the scope.
    eng.send(EngineCommand::AutoPick {
        channels: channels.clone(),
        t0: nov8(47, 0.0),
        t1: nov8(49, 30.0),
    })
    .unwrap();
    let mut second = StageWatch::default();
    let noise = watch_autopick(&events, Duration::from_secs(180), &mut second, None);
    assert!(
        !second.stages.iter().any(|stage| stage == "model"),
        "the picker model should stay loaded: {:?}",
        second.stages
    );
    assert_eq!(noise.associated, Some(0), "{:?}", noise.message);
    assert_eq!(noise.picks.len(), edited.picks.len(), "{:?}", noise.picks);
    assert_eq!(noise.current_id, edited.current_id);
    let kept = noise
        .picks
        .iter()
        .find(|pick| pick.nslc == manual.to_string())
        .expect("the manual pick");
    assert_eq!(kept.source, "Manual");
    assert!(
        noise
            .events
            .iter()
            .find(|e| e.id == noise.current_id)
            .unwrap()
            .edited
    );
    let scope = noise.scope.clone().unwrap();
    assert_eq!(scope.t1, nov8(49, 30.0));
    assert_eq!(scope.channels.len(), channels.len());
    assert!(noise.origin.is_some() && noise.origin_stale);
    let message = noise.message.expect("an explicit result");
    assert_eq!(message.key, "event.no_earthquake", "{message:?}");
    let rejected = noise.rejected.expect("this run's unassociated picks");
    assert_eq!(
        message.args["rejected"],
        rejected.to_string(),
        "{message:?}"
    );
    assert!(
        rejected <= noise.unassociated,
        "the workspace also keeps the first run's free picks outside the window"
    );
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
    locate_bench_in(delay, None)
}

fn locate_bench_in(delay: Duration, events_dir: Option<PathBuf>) -> LocateBench {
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
            events_dir,
            ..test_config()
        },
        Arc::clone(&clock) as Arc<dyn EngineClock>,
    );
    let events = eng.events();
    eng.send(common::connect(common::seedlink_source(
        "mock",
        &seedlink.addr,
        &http.url,
        false,
        channels.clone(),
    )))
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
            spectro_window_s: None,
        }],
        window: TimeWindow::Live { span_s: 60.0 },
        px_width: 400.0,
        display: DisplayOptions::default(),
    }
}

fn locked_commands() -> Vec<(&'static str, EngineCommand)> {
    let nslc = Nslc::new("TW", "NACB", "", "BHZ");
    let p1 = || "p1".to_string();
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
                id: p1(),
                time: 1_011.0,
            },
        ),
        (
            "phase",
            EngineCommand::SetPhase {
                id: p1(),
                phase: Phase::S,
            },
        ),
        (
            "uncertainty",
            EngineCommand::SetUncertainty {
                id: p1(),
                uncertainty: 0.4,
            },
        ),
        (
            "polarity",
            EngineCommand::SetPolarity {
                id: p1(),
                polarity: Polarity::Down,
            },
        ),
        (
            "weight",
            EngineCommand::SetWeight {
                id: p1(),
                weight: 2,
            },
        ),
        ("delete", EngineCommand::DeletePick { id: p1() }),
        ("associate", EngineCommand::AssociatePick { id: p1() }),
        ("unassociate", EngineCommand::UnassociatePick { id: p1() }),
        ("select", EngineCommand::SelectEvent { id: "e1".into() }),
        (
            "remove",
            EngineCommand::RemoveEvent {
                id: "e1".into(),
                keep_picks: true,
            },
        ),
        ("undo", EngineCommand::Undo),
        ("redo", EngineCommand::Redo),
        (
            "autopick",
            EngineCommand::AutoPick {
                channels: vec![nslc.clone()],
                t0: 1_000.0,
                t1: 1_100.0,
            },
        ),
        (
            "locate",
            EngineCommand::Locate {
                model: "taiwan_h14_1d".into(),
                station_terms: false,
            },
        ),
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
fn new_event_drops_a_locate_that_is_still_running() {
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
    bench.eng.send(EngineCommand::NewEvent).unwrap();
    let closed = wait_view(&bench.events, Duration::from_secs(2), |view| {
        view.picks.is_empty() && view.pending.is_none()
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

#[test]
fn auto_pick_scopes_every_component_and_keeps_manual_picks() {
    let http = MockHttp::spawn(Arc::new(|_| HttpReply::empty(204)));
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    let streams = vec![
        Nslc::new("TW", "NACB", "", "BHE"),
        Nslc::new("TW", "NACB", "", "BHN"),
        Nslc::new("TW", "NACB", "", "BHZ"),
        Nslc::new("TW", "SSLB", "", "BHE"),
        Nslc::new("TW", "SSLB", "", "BHZ"),
    ];
    let clock = Arc::new(ManualClock::new(10_000.0));
    let eng = Engine::spawn(test_config(), clock as Arc<dyn EngineClock>);
    let events = eng.events();
    eng.send(common::connect(common::seedlink_source(
        "mock",
        &seedlink.addr,
        &http.url,
        false,
        streams,
    )))
    .unwrap();
    let sslb = Nslc::new("TW", "SSLB", "", "BHZ");
    eng.send(EngineCommand::PlacePick {
        nslc: sslb.clone(),
        phase: Phase::P,
        time: 5_000.0,
    })
    .unwrap();
    let placed = wait_view(&events, Duration::from_secs(2), |view| {
        view.picks.len() == 1
    });
    assert_eq!(
        placed.scope.as_ref().unwrap().channels,
        vec!["TW.SSLB..BHZ", "TW.SSLB..BHE"],
        "a manual pick brings its instrument's components"
    );
    eng.send(EngineCommand::AutoPick {
        channels: vec![Nslc::new("TW", "NACB", "", "BHZ")],
        t0: 1_000.0,
        t1: 2_000.0,
    })
    .unwrap();
    let loading = wait_view(&events, Duration::from_secs(2), |view| {
        view.pending.is_some() && view.scope.as_ref().is_some_and(|scope| scope.t1 == 2_000.0)
    });
    let scope = loading.scope.unwrap();
    assert_eq!(scope.t0, 1_000.0);
    assert_eq!(
        scope.channels,
        vec!["TW.NACB..BHZ", "TW.NACB..BHE", "TW.NACB..BHN"]
    );
    let settled = wait_view(&events, Duration::from_secs(10), |view| {
        view.pending.is_none() && has_message(view, "event.no_data")
    });
    assert_eq!(settled.picks.len(), 1, "the manual pick stays");
    assert_eq!(settled.picks[0].nslc, sslb.to_string());

    // A window in the future is clamped so it ends at now.
    eng.send(EngineCommand::AutoPick {
        channels: vec![Nslc::new("TW", "NACB", "", "BHZ")],
        t0: 20_000.0,
        t1: 20_500.0,
    })
    .unwrap();
    let clamped = wait_view(&events, Duration::from_secs(2), |view| {
        view.scope
            .as_ref()
            .is_some_and(|scope| scope.t1 == 10_000.0)
    });
    assert_eq!(clamped.scope.unwrap().t0, 9_500.0);
    eng.send(EngineCommand::CancelJob).unwrap();
    eng.send(EngineCommand::AutoPick {
        channels: Vec::new(),
        t0: 1_000.0,
        t1: 2_000.0,
    })
    .unwrap();
    let refused = wait_view(&events, Duration::from_secs(2), |view| {
        has_message(view, "event.no_channels")
    });
    assert!(refused.pending.is_none());
    eng.shutdown();
}

#[test]
fn a_pick_edit_keeps_the_origin_stale_and_undo_restores_it() {
    let bench = locate_bench(Duration::ZERO);
    bench
        .eng
        .send(EngineCommand::Locate {
            model: "taiwan_h14_1d".into(),
            station_terms: false,
        })
        .unwrap();
    let located = wait_view(&bench.events, Duration::from_secs(10), |view| {
        view.origin.is_some() && view.pending.is_none()
    });
    assert!(!located.origin_stale);
    assert!(located.dirty);
    let nacb = located.picks[0].id.clone();
    assert_eq!(located.picks[0].nslc, "TW.NACB..BHZ");
    bench
        .eng
        .send(EngineCommand::MovePick {
            id: nacb,
            time: 1_011.0,
        })
        .unwrap();
    let moved = wait_view(&bench.events, Duration::from_secs(2), |view| {
        view.origin_stale
    });
    assert_eq!(moved.origin, located.origin, "the edit keeps the location");
    assert!(moved.revision > located.revision);
    bench.eng.send(EngineCommand::Undo).unwrap();
    let undone = wait_view(&bench.events, Duration::from_secs(2), |view| {
        !view.origin_stale && view.revision > moved.revision
    });
    assert_eq!(undone.picks, located.picks);
    assert_eq!(undone.origin, located.origin);
    bench.eng.send(EngineCommand::Redo).unwrap();
    let redone = wait_view(&bench.events, Duration::from_secs(2), |view| {
        view.origin_stale
    });
    assert_eq!(redone.picks, moved.picks);
    bench
        .eng
        .send(EngineCommand::Locate {
            model: "taiwan_h14_1d".into(),
            station_terms: false,
        })
        .unwrap();
    let relocated = wait_view(&bench.events, Duration::from_secs(10), |view| {
        !view.origin_stale && view.pending.is_none() && view.revision > redone.revision
    });
    assert!(relocated.origin.is_some());
    bench.eng.shutdown();
}

#[test]
fn save_open_and_export_through_the_event_folder() {
    let dir = temp_events_dir("roundtrip");
    let bench = locate_bench_in(Duration::ZERO, Some(dir.clone()));
    // The startup notice went by while the bench waited for stations.
    bench.eng.send(EngineCommand::ListSavedEvents).unwrap();
    let startup = wait_saved(&bench.events, Duration::from_secs(2));
    assert_eq!(startup.dir, dir.display().to_string());
    assert!(startup.items.is_empty(), "the folder does not exist yet");
    bench
        .eng
        .send(EngineCommand::Locate {
            model: "taiwan_h14_1d".into(),
            station_terms: false,
        })
        .unwrap();
    let located = wait_view(&bench.events, Duration::from_secs(10), |view| {
        view.origin.is_some() && view.pending.is_none()
    });
    assert!(located.dirty);

    bench.eng.send(EngineCommand::SaveEvent).unwrap();
    let saved = wait_view(&bench.events, Duration::from_secs(2), |view| {
        has_message(view, "event.saved")
    });
    assert!(!saved.dirty);
    let name = saved.path.clone().expect("a saved event has a path");
    let origin_time = located.origin.as_ref().unwrap().time.unwrap();
    let stamp = qn_core::time::format(origin_time.floor(), "%Y%m%dT%H%M%SZ");
    assert!(name.starts_with(&format!("{stamp}_")), "{name}");
    assert!(name.ends_with(".json"), "{name}");
    assert!(dir.join(&name).is_file());
    let listed = wait_saved(&bench.events, Duration::from_secs(2));
    assert_eq!(listed.items.len(), 1);
    assert_eq!(listed.items[0].path, name);
    assert_eq!(listed.items[0].n_picks, 4);
    assert!(listed.items[0].located);
    assert_eq!(listed.items[0].time, Some(origin_time));

    // Saving again overwrites the same file.
    bench
        .eng
        .send(EngineCommand::SetWeight {
            id: "p1".into(),
            weight: 2,
        })
        .unwrap();
    let edited = wait_view(&bench.events, Duration::from_secs(2), |view| view.dirty);
    assert!(edited.origin_stale);
    bench.eng.send(EngineCommand::SaveEvent).unwrap();
    let resaved = wait_view(&bench.events, Duration::from_secs(2), |view| {
        !view.dirty && view.revision > edited.revision
    });
    assert_eq!(resaved.path.as_deref(), Some(name.as_str()));
    let again = wait_saved(&bench.events, Duration::from_secs(2));
    assert_eq!(again.items.len(), 1);

    for (format, ext) in [
        (ExportFormat::Hypo71, "hypo71"),
        (ExportFormat::Quakeml, "xml"),
        (ExportFormat::Json, "json"),
    ] {
        bench
            .eng
            .send(EngineCommand::ExportEvent { format })
            .unwrap();
        let exported = wait_view(&bench.events, Duration::from_secs(2), |view| {
            has_message(view, "event.exported")
                && view
                    .message
                    .as_ref()
                    .and_then(|message| message.args.get("format"))
                    .is_some_and(|text| text == format.name())
        });
        let path = exported.message.unwrap().args["path"].clone();
        let stem = name.strip_suffix(".json").unwrap();
        assert_eq!(PathBuf::from(&path), dir.join(format!("{stem}.{ext}")));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.is_empty(), "{path}");
        if format == ExportFormat::Quakeml {
            assert!(text.contains("<q:quakeml"), "{text}");
        }
    }

    bench.eng.send(EngineCommand::NewEvent).unwrap();
    let blank = wait_view(&bench.events, Duration::from_secs(2), |view| {
        view.picks.is_empty() && view.path.is_none()
    });
    assert!(blank.origin.is_none());
    assert_eq!(blank.other_picks.len(), 4);

    // The file is already in the workspace: opening it selects that event.
    bench
        .eng
        .send(EngineCommand::OpenEvent { path: name.clone() })
        .unwrap();
    let selected = wait_view(&bench.events, Duration::from_secs(2), |view| {
        has_message(view, "event.opened")
    });
    assert_eq!(selected.current_id, resaved.current_id);
    assert_eq!(selected.events.len(), 2);
    assert_eq!(selected.picks, resaved.picks);
    let scope = selected.scope.clone().unwrap();
    assert!((scope.t0 - (origin_time - 30.0)).abs() < 1e-6, "{scope:?}");
    assert!((scope.t1 - (origin_time + 150.0)).abs() < 1e-6, "{scope:?}");

    // Into an empty workspace it comes back as a new event with new pick ids.
    bench.eng.send(EngineCommand::ClearWorkspace).unwrap();
    let cleared = wait_view(&bench.events, Duration::from_secs(2), |view| {
        view.events.len() == 1 && view.picks.is_empty() && view.other_picks.is_empty()
    });
    assert!(cleared.path.is_none());
    bench
        .eng
        .send(EngineCommand::OpenEvent { path: name.clone() })
        .unwrap();
    let opened = wait_view(&bench.events, Duration::from_secs(2), |view| {
        has_message(view, "event.opened")
    });
    assert_eq!(opened.path.as_deref(), Some(name.as_str()));
    assert!(!opened.dirty);
    assert_ne!(opened.current_id, resaved.current_id);
    let strip = |view: &EventView| -> Vec<(String, String, f64, u8)> {
        view.picks
            .iter()
            .map(|p| (p.nslc.clone(), p.phase.clone(), p.time, p.weight))
            .collect()
    };
    assert_eq!(strip(&opened), strip(&resaved));
    assert!(opened.picks.iter().all(|p| p.id != "p1" && p.id != "p2"));
    assert_eq!(opened.origin, resaved.origin);
    assert!(opened.origin_stale, "the stale flag is saved");
    assert_eq!(opened.scope, selected.scope);
    let entry = opened
        .events
        .iter()
        .find(|e| e.id == opened.current_id)
        .unwrap();
    assert!(entry.edited && !entry.dirty);
    assert_eq!(entry.path.as_deref(), Some(name.as_str()));
    bench.eng.send(EngineCommand::Undo).unwrap();
    let undone = wait_view(&bench.events, Duration::from_secs(2), |view| {
        view.current_id == cleared.current_id
    });
    assert!(undone.picks.is_empty(), "undo takes the opened event away");
    bench.eng.send(EngineCommand::Redo).unwrap();
    let _ = wait_view(&bench.events, Duration::from_secs(2), |view| {
        view.current_id == opened.current_id
    });

    for bad in ["../outside.json", "/etc/passwd", "missing.json"] {
        bench
            .eng
            .send(EngineCommand::OpenEvent { path: bad.into() })
            .unwrap();
        let refused = wait_view(&bench.events, Duration::from_secs(2), |view| {
            has_message(view, "event.open_failed")
                && view
                    .message
                    .as_ref()
                    .and_then(|message| message.args.get("name"))
                    .is_some_and(|text| text == bad)
        });
        assert_eq!(refused.path.as_deref(), Some(name.as_str()), "{bad}");
        assert_eq!(refused.picks, opened.picks, "{bad}");
    }
    bench.eng.send(EngineCommand::ListSavedEvents).unwrap();
    let listed = wait_saved(&bench.events, Duration::from_secs(2));
    assert_eq!(listed.items.len(), 1, "exports are not saved events");
    bench.eng.shutdown();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn saving_without_an_event_folder_says_so() {
    let clock = Arc::new(ManualClock::new(10_000.0));
    let eng = Engine::spawn(test_config(), clock as Arc<dyn EngineClock>);
    let events = eng.events();
    let startup = wait_saved(&events, Duration::from_secs(2));
    assert!(startup.dir.is_empty() && startup.items.is_empty());
    eng.send(EngineCommand::SaveEvent).unwrap();
    let refused = wait_view(&events, Duration::from_secs(2), |view| {
        has_message(view, "event.no_events_dir")
    });
    assert!(refused.path.is_none());
    eng.shutdown();
}

/// The 2026-11-08 archive plus TW.BADB, recorded at 10 Hz: PhaseNet refuses
/// it, so its row must end `failed` with the picker's error.
struct HeadsBench {
    eng: qn_engine::EngineHandle,
    events: Receiver<EngineEvent>,
    verticals: Vec<Nslc>,
    _http: MockHttp,
    _seedlink: MockSeedlink,
}

fn heads_bench(step_delay: Duration) -> HeadsBench {
    let (mut channels, _bytes, mut traces) = nov8_fixture();
    for cha in ["BHE", "BHN", "BHZ"] {
        let nslc = Nslc::new("TW", "BADB", "", cha);
        traces.push(common::trace_covering(
            &nslc,
            nov8(48, 0.0),
            nov8(53, 0.0),
            10.0,
        ));
        channels.push(nslc);
    }
    let stations = format!(
        "{}TW|BADB|24.0|121.0|10.0|BADB|2000-01-01T00:00:00|\n",
        station_text()
    );
    let traces = Arc::new(traces);
    let http = MockHttp::spawn_concurrent(Arc::new(move |req| {
        if req.target.contains("dataselect") {
            let rows = common::parse_dataselect(&req.body_text());
            let cut: Vec<qn_core::Trace> = rows
                .iter()
                .flat_map(|(nslc, t0, t1)| {
                    traces
                        .iter()
                        .filter(|trace| &trace.nslc == nslc)
                        .filter_map(|trace| trace.slice(*t0, *t1))
                        .collect::<Vec<_>>()
                })
                .collect();
            if cut.is_empty() {
                HttpReply::empty(204)
            } else {
                HttpReply::bytes(
                    200,
                    "application/vnd.fdsn.mseed",
                    common::encode_traces(&cut),
                )
            }
        } else if req.target.contains("station") {
            HttpReply::text(200, stations.as_str())
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    let clock = Arc::new(ManualClock::new(nov8(58, 0.0)));
    let eng = Engine::spawn(
        EngineConfig {
            step_delay,
            ..test_config()
        },
        clock as Arc<dyn EngineClock>,
    );
    let events = eng.events();
    eng.send(common::connect(common::seedlink_source(
        "fixture",
        &seedlink.addr,
        &http.url,
        false,
        channels.clone(),
    )))
    .unwrap();
    let verticals = channels
        .iter()
        .filter(|nslc| nslc.cha.ends_with('Z'))
        .cloned()
        .collect();
    HeadsBench {
        eng,
        events,
        verticals,
        _http: http,
        _seedlink: seedlink,
    }
}

const HEADS_T0: (u32, f64) = (49, 30.0);
const HEADS_T1: (u32, f64) = (52, 0.0);

fn rank(state: RowState) -> u8 {
    match state {
        RowState::Waiting => 0,
        RowState::Running => 1,
        RowState::Done | RowState::Failed => 2,
    }
}

/// DESIGN.md "Read heads": while PhaseNet picks, every scope station has a row
/// whose `t` is where the picker really is — the end of the last window it
/// finished — moving forward only, inside the scope, and ending `done` (or
/// `failed` with the picker's error). Stages that do not read stations send
/// no rows, and the last picking notice still carries the full count.
#[test]
fn read_heads_follow_the_picker_station_by_station() {
    let bench = heads_bench(Duration::from_millis(120));
    let (t0, t1) = (nov8(HEADS_T0.0, HEADS_T0.1), nov8(HEADS_T1.0, HEADS_T1.1));
    bench
        .eng
        .send(EngineCommand::AutoPick {
            channels: bench.verticals.clone(),
            t0,
            t1,
        })
        .unwrap();
    let views = autopick_views(&bench.events, Duration::from_secs(180));
    let picking: Vec<&qn_engine::ProgressView> = views
        .iter()
        .filter_map(|view| view.progress.as_ref())
        .filter(|progress| progress.stage == "picking")
        .collect();
    assert!(picking.len() > 3, "{} picking notices", picking.len());
    for view in &views {
        if let Some(progress) = view.progress.as_ref().filter(|p| p.stage != "picking") {
            assert!(progress.rows.is_empty(), "{progress:?}");
        }
    }

    let stations: Vec<String> = [
        "IU.TATO", "TW.BADB", "TW.KMNB", "TW.NACB", "TW.SSLB", "TW.TPUB", "TW.TWGB", "TW.YHNB",
        "TW.YULB",
    ]
    .map(String::from)
    .to_vec();
    let first = picking[0];
    assert_eq!(
        first
            .rows
            .iter()
            .map(|row| row.station.clone())
            .collect::<Vec<_>>(),
        stations,
        "one row per scope station"
    );
    assert!(
        first
            .rows
            .iter()
            .all(|row| row.state == RowState::Waiting && row.t.is_none()),
        "{:?}",
        first.rows
    );

    let mut positions: HashMap<String, Vec<f64>> = HashMap::new();
    let mut ranks: HashMap<String, u8> = HashMap::new();
    let mut done_seen = 0;
    for progress in &picking {
        assert_eq!(progress.rows.len(), stations.len());
        let finished = progress
            .rows
            .iter()
            .filter(|row| matches!(row.state, RowState::Done | RowState::Failed))
            .count();
        assert_eq!(
            finished, progress.done as usize,
            "a finished row and its count arrive together: {progress:?}"
        );
        assert!(progress.done >= done_seen, "the count never goes back");
        done_seen = progress.done;
        for row in &progress.rows {
            let before = ranks
                .insert(row.station.clone(), rank(row.state))
                .unwrap_or(0);
            assert!(
                rank(row.state) >= before,
                "{} went back: {row:?}",
                row.station
            );
            if let Some(t) = row.t {
                // The first window ends 30 s into the data.
                assert!(
                    (t0 + 29.0..=t1).contains(&t),
                    "{} at {} s into the scope",
                    row.station,
                    t - t0
                );
                let seen = positions.entry(row.station.clone()).or_default();
                if seen.last() != Some(&t) {
                    seen.push(t);
                }
            }
            if row.state == RowState::Failed {
                assert_eq!(row.station, "TW.BADB");
            } else {
                assert!(row.error.is_none(), "{row:?}");
            }
        }
    }
    for (station, seen) in &positions {
        assert!(
            seen.windows(2).all(|pair| pair[0] < pair[1]),
            "{station}: {seen:?}"
        );
    }
    assert!(
        positions.values().any(|seen| seen.len() >= 3),
        "the heads move in steps: {positions:?}"
    );
    assert!(
        !positions.contains_key("TW.BADB"),
        "a refused station is never read"
    );

    // The last picking notice: the full count, every station with data done.
    let last = picking.last().unwrap();
    assert_eq!(last.total, stations.len() as u32);
    assert_eq!(last.done, last.total, "{last:?}");
    for row in &last.rows {
        if row.station == "TW.BADB" {
            assert_eq!(row.state, RowState::Failed);
            let error = row.error.as_deref().unwrap_or("");
            assert!(error.contains("sample rate"), "{error}");
        } else {
            assert_eq!(row.state, RowState::Done, "{row:?}");
            let t = row.t.expect("a done picker row has its last position");
            assert!(
                t1 - t < 1.0,
                "{} read to {} s before t1",
                row.station,
                t1 - t
            );
        }
    }
    let json = serde_json::to_value(last).unwrap();
    let failed = json["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["station"] == "TW.BADB")
        .unwrap();
    assert_eq!(failed["state"], "failed");
    assert!(failed["t"].is_null());

    let end = views.last().unwrap();
    assert!(end.progress.is_none(), "rows clear when the job ends");
    assert!(end.pending.is_none());
    bench.eng.shutdown();
}

/// After `cancel_job` the read heads stop: no notice carries rows again, and
/// the job ends cancelled although stations were still being read.
#[test]
fn cancel_stops_the_read_heads() {
    let bench = heads_bench(Duration::from_millis(150));
    let (t0, t1) = (nov8(HEADS_T0.0, HEADS_T0.1), nov8(HEADS_T1.0, HEADS_T1.1));
    bench
        .eng
        .send(EngineCommand::AutoPick {
            channels: bench.verticals.clone(),
            t0,
            t1,
        })
        .unwrap();
    let reading = wait_view(&bench.events, Duration::from_secs(120), |view| {
        view.progress
            .as_ref()
            .is_some_and(|progress| progress.rows.iter().any(|row| row.t.is_some()))
    });
    let progress = reading.progress.unwrap();
    assert!(
        progress.done < progress.total,
        "stations are still being read: {progress:?}"
    );
    bench.eng.send(EngineCommand::CancelJob).unwrap();
    // Everything sent before the cancel was applied is already queued.
    while bench.events.try_recv().is_ok() {}
    let mut after = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if let Ok(EngineEvent::EventChanged(view)) =
            bench.events.recv_timeout(Duration::from_millis(30))
        {
            let ended = view.pending.is_none();
            after.push(*view);
            if ended {
                break;
            }
        }
    }
    let end = after.last().expect("the job ends");
    assert_eq!(
        end.message.as_ref().map(|message| message.key.as_str()),
        Some("event.cancelled")
    );
    for view in &after {
        assert!(
            view.progress.is_none(),
            "a notice after the cancel: {:?}",
            view.progress
        );
    }
    // The stations already inside the picker finish, unseen.
    let deadline = Instant::now() + Duration::from_millis(1_500);
    while Instant::now() < deadline {
        if let Ok(EngineEvent::EventChanged(view)) =
            bench.events.recv_timeout(Duration::from_millis(30))
        {
            assert!(view.progress.is_none(), "{:?}", view.progress);
        }
    }
    bench.eng.shutdown();
}

/// The 2026-11-08 recording twice in a row: every channel's samples repeated
/// right after themselves, so the 13:50:40 earthquake happens again about
/// 420 s later on the same stations.
fn doubled_nov8() -> (Vec<Nslc>, Vec<qn_core::Trace>, f64) {
    let (channels, _bytes, traces) = nov8_fixture();
    let shift = traces[0].data.len() as f64 / traces[0].rate;
    let doubled = traces
        .into_iter()
        .map(|mut trace| {
            let copy = trace.data.clone();
            trace.data.extend_from_slice(&copy);
            trace
        })
        .collect();
    (channels, doubled, shift)
}

/// The fixture's StationXML as a `level=channel` text reply, so the
/// channels carry their sensitivity and magnitudes can be measured.
fn channel_text() -> String {
    let xml = String::from_utf8(fixture("event_20261108_1350/stations.xml")).unwrap();
    let stations = qn_net::parse_station_xml(&xml).unwrap();
    let mut text = String::new();
    for st in &stations {
        for ch in &st.channels {
            let units = match ch.units {
                qn_core::ResponseUnits::Velocity => "M/S",
                qn_core::ResponseUnits::Acceleration => "M/S**2",
                qn_core::ResponseUnits::Displacement => "M",
                qn_core::ResponseUnits::Other(_) => "COUNTS",
            };
            text.push_str(&format!(
                "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|sensor|{}|{}|{units}|{}|2000-01-01T00:00:00|\n",
                st.id.net,
                st.id.sta,
                ch.loc,
                ch.cha,
                st.lat,
                st.lon,
                st.elev_m,
                ch.depth_m,
                ch.azimuth,
                ch.dip,
                ch.sensitivity.unwrap_or(0.0),
                ch.sensitivity_freq.unwrap_or(1.0),
                ch.rate,
            ));
        }
    }
    assert!(text.lines().count() >= 24, "{text}");
    text
}

struct TwoQuakes {
    eng: qn_engine::EngineHandle,
    events: Receiver<EngineEvent>,
    verticals: Vec<Nslc>,
    shift: f64,
    _http: MockHttp,
    _seedlink: MockSeedlink,
}

impl TwoQuakes {
    fn spawn() -> Self {
        let (channels, traces, shift) = doubled_nov8();
        let traces = Arc::new(traces);
        let stations = channel_text();
        let http = MockHttp::spawn_concurrent(Arc::new(move |req| {
            if req.target.contains("dataselect") {
                let cut: Vec<qn_core::Trace> = common::parse_dataselect(&req.body_text())
                    .iter()
                    .flat_map(|(nslc, t0, t1)| {
                        traces
                            .iter()
                            .filter(|trace| &trace.nslc == nslc)
                            .filter_map(|trace| trace.slice(*t0, *t1))
                            .collect::<Vec<_>>()
                    })
                    .collect();
                if cut.is_empty() {
                    HttpReply::empty(204)
                } else {
                    HttpReply::bytes(
                        200,
                        "application/vnd.fdsn.mseed",
                        common::encode_traces(&cut),
                    )
                }
            } else if req.target.contains("station") {
                HttpReply::text(200, stations.as_str())
            } else {
                HttpReply::empty(204)
            }
        }));
        let seedlink = MockSeedlink::spawn(None, Vec::new());
        let clock = Arc::new(ManualClock::new(qn_core::time::from_ymdhms(
            2026, 11, 8, 14, 30, 0.0,
        )));
        let eng = Engine::spawn(test_config(), clock as Arc<dyn EngineClock>);
        let events = eng.events();
        eng.send(common::connect(common::seedlink_source(
            "fixture",
            &seedlink.addr,
            &http.url,
            false,
            channels.clone(),
        )))
        .unwrap();
        let verticals = channels
            .iter()
            .filter(|nslc| nslc.cha.ends_with('Z'))
            .cloned()
            .collect();
        TwoQuakes {
            eng,
            events,
            verticals,
            shift,
            _http: http,
            _seedlink: seedlink,
        }
    }

    fn autopick(&self) -> EventView {
        self.eng
            .send(EngineCommand::AutoPick {
                channels: self.verticals.clone(),
                t0: nov8(47, 0.0),
                t1: nov8(47, 0.0) + 2.0 * self.shift,
            })
            .unwrap();
        let views = autopick_views(&self.events, Duration::from_secs(300));
        views.last().unwrap().clone()
    }
}

fn all_picks(view: &EventView) -> impl Iterator<Item = &qn_engine::PickItem> {
    view.picks.iter().chain(&view.other_picks)
}

/// The event of `view` whose origin is within 30 s of `time`.
fn event_at(view: &EventView, time: f64) -> qn_engine::WorkspaceEvent {
    view.events
        .iter()
        .find(|e| e.time.is_some_and(|t| (t - time).abs() < 30.0))
        .unwrap_or_else(|| panic!("no event near {time}: {:?}", view.events))
        .clone()
}

fn assert_auto_message(view: &EventView, events: usize) {
    let message = view.message.clone().expect("a result message");
    assert_eq!(message.key, "event.auto_result", "{message:?}");
    assert_eq!(message.args["events"], events.to_string(), "{message:?}");
    assert_eq!(
        message.args["unassociated"],
        view.rejected.unwrap().to_string(),
        "{message:?}"
    );
    assert_eq!(view.associated, Some(events), "{message:?}");
    assert!(message.args["associated"].parse::<usize>().unwrap() > 0);
}

/// Two earthquakes in one window become two located events; picks no event
/// took stay unassociated; a station carries a P of each.
#[test]
fn autopick_finds_every_earthquake_of_the_window() {
    let bench = TwoQuakes::spawn();
    let done = bench.autopick();
    eprintln!(
        "two quakes: {:?}, unassociated {}, message {:?}",
        done.events
            .iter()
            .map(|e| (
                e.id.as_str(),
                e.time,
                e.n_picks,
                e.n_stations,
                e.magnitude.clone()
            ))
            .collect::<Vec<_>>(),
        done.unassociated,
        done.message
    );
    assert_eq!(done.events.len(), 2, "{:?}", done.events);
    assert_auto_message(&done, 2);
    let quake = nov8(50, 40.0);
    let first = event_at(&done, quake);
    let second = event_at(&done, quake + bench.shift);
    assert_eq!(done.current_id, first.id, "the earliest new event");
    for event in [&first, &second] {
        assert!(event.located && !event.edited && event.dirty, "{event:?}");
        assert!(event.n_stations >= 5, "{event:?}");
        assert!(event.magnitude.is_some(), "{event:?}");
        assert!(event.quality.is_some());
    }
    assert_eq!((first.number, second.number), (1, 2));
    let mut p_per_station: HashMap<String, usize> = HashMap::new();
    for pick in all_picks(&done).filter(|p| p.phase == "P" && p.event_id.is_some()) {
        let station = pick.nslc.split('.').take(2).collect::<Vec<_>>().join(".");
        *p_per_station.entry(station).or_default() += 1;
    }
    let doubled = p_per_station.values().filter(|&&n| n >= 2).count();
    assert!(doubled >= 3, "{p_per_station:?}");
    let free = all_picks(&done).filter(|p| p.event_id.is_none()).count();
    assert_eq!(free, done.unassociated);
    assert_eq!(done.rejected, Some(done.unassociated));
    assert!(all_picks(&done).all(|p| p.source == "Automatic" && p.method == "auto"));
    bench.eng.shutdown();
}

/// A re-run replaces the events nobody edited and keeps an edited one with
/// its manual picks; the edited event absorbs a matching new pick and its
/// origin goes stale.
#[test]
fn autopick_reruns_keep_edited_events_and_absorb_into_them() {
    let bench = TwoQuakes::spawn();
    let done = bench.autopick();
    assert_eq!(done.events.len(), 2, "{:?}", done.events);
    let quake = nov8(50, 40.0);
    let first = event_at(&done, quake);
    let second = event_at(&done, quake + bench.shift);
    assert_eq!(done.current_id, first.id);

    // Edit the first event: move one pick, delete another station's P.
    let mut ps = done.picks.iter().filter(|p| p.phase == "P");
    let moved = ps.next().unwrap().clone();
    let deleted = ps.next().unwrap().clone();
    let deleted_station = deleted
        .nslc
        .split('.')
        .take(2)
        .collect::<Vec<_>>()
        .join(".");
    bench
        .eng
        .send(EngineCommand::MovePick {
            id: moved.id.clone(),
            time: moved.time + 0.2,
        })
        .unwrap();
    bench
        .eng
        .send(EngineCommand::DeletePick {
            id: deleted.id.clone(),
        })
        .unwrap();
    let edited = wait_view(&bench.events, Duration::from_secs(2), |view| {
        view.picks.iter().all(|p| p.id != deleted.id)
    });
    let entry = edited.events.iter().find(|e| e.id == first.id).unwrap();
    assert!(entry.edited && entry.origin_stale);
    let origin = edited.origin.clone();
    let n_before = edited.picks.len();

    let again = bench.autopick();
    eprintln!(
        "re-run: {:?}, unassociated {}, message {:?}",
        again
            .events
            .iter()
            .map(|e| (e.id.as_str(), e.time, e.n_picks, e.edited, e.origin_stale))
            .collect::<Vec<_>>(),
        again.unassociated,
        again.message
    );
    assert_eq!(again.current_id, first.id, "the current event stays");
    assert_eq!(again.events.len(), 2, "{:?}", again.events);
    assert!(again.events.iter().all(|e| e.id != second.id), "replaced");
    let replaced = event_at(&again, quake + bench.shift);
    assert!(replaced.located && !replaced.edited);
    let kept = again.events.iter().find(|e| e.id == first.id).unwrap();
    assert!(kept.edited && kept.origin_stale && kept.dirty);
    assert_eq!(again.origin, origin, "an edited event is not relocated");
    let manual = again.picks.iter().find(|p| p.id == moved.id).unwrap();
    assert_eq!(manual.source, "Manual");
    assert!((manual.time - (moved.time + 0.2)).abs() < 1e-6);
    let absorbed = again
        .picks
        .iter()
        .find(|p| p.phase == "P" && p.nslc.starts_with(&format!("{deleted_station}.")))
        .expect("the deleted station's P came back");
    assert_ne!(absorbed.id, deleted.id, "a new pick, never a reused id");
    assert_eq!(absorbed.source, "Automatic");
    assert!(again.picks.len() > n_before);
    let message = again.message.clone().unwrap();
    assert_eq!(message.key, "event.auto_result", "{message:?}");
    assert_eq!(message.args["events"], "2", "one created, one extended");
    bench.eng.shutdown();
}

/// A catalogue earthquake loaded first takes the auto picks of its own
/// earthquake: it stays current, gets the picks, a first location near the
/// reference and magnitudes, and no second event appears for it.
#[test]
fn a_catalogue_event_takes_the_auto_picks_of_its_earthquake() {
    let (channels, _bytes, traces) = nov8_fixture();
    let traces = Arc::new(traces);
    let stations = channel_text();
    let reference_time = nov8(50, 28.5);
    let catalog = format!(
        "us6000nov8|{}|22.95|121.35|15.0|us|us|us|us6000nov8|ml|3.1|us|Taiwan region\n",
        qn_core::time::format_fdsn(reference_time)
    );
    let http = MockHttp::spawn_concurrent(Arc::new(move |req| {
        if req.target.contains("/fdsnws/event/") {
            HttpReply::text(200, catalog.as_str())
        } else if req.target.contains("dataselect") {
            let cut: Vec<qn_core::Trace> = common::parse_dataselect(&req.body_text())
                .iter()
                .flat_map(|(nslc, t0, t1)| {
                    traces
                        .iter()
                        .filter(|trace| &trace.nslc == nslc)
                        .filter_map(|trace| trace.slice(*t0, *t1))
                        .collect::<Vec<_>>()
                })
                .collect();
            if cut.is_empty() {
                HttpReply::empty(204)
            } else {
                HttpReply::bytes(
                    200,
                    "application/vnd.fdsn.mseed",
                    common::encode_traces(&cut),
                )
            }
        } else if req.target.contains("station") {
            HttpReply::text(200, stations.as_str())
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    let clock = Arc::new(ManualClock::new(qn_core::time::from_ymdhms(
        2026, 11, 8, 14, 30, 0.0,
    )));
    let eng = Engine::spawn(
        EngineConfig {
            catalog_url: Some(http.url.clone()),
            ..test_config()
        },
        clock as Arc<dyn EngineClock>,
    );
    let events = eng.events();
    eng.send(common::connect(common::seedlink_source(
        "fixture",
        &seedlink.addr,
        &http.url,
        false,
        channels.clone(),
    )))
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let (mut catalogued, mut stations_known) = (false, false);
    while !(catalogued && stations_known) {
        assert!(Instant::now() < deadline, "catalogue or stations missing");
        match events.recv_timeout(Duration::from_millis(30)) {
            Ok(EngineEvent::Catalog(view)) => {
                catalogued |= view.items.iter().any(|item| item.id == "us6000nov8");
            }
            Ok(EngineEvent::StationsUpdated { stations }) => {
                stations_known |= stations.len() >= 8;
            }
            _ => {}
        }
    }
    eng.send(EngineCommand::LoadCatalogEvent {
        id: "us6000nov8".into(),
    })
    .unwrap();
    let loaded = wait_view(&events, Duration::from_secs(5), |view| {
        view.reference.is_some()
    });
    assert_eq!(loaded.events.len(), 1, "the blank event gave way");
    let catalogue_id = loaded.current_id.clone();

    let verticals: Vec<Nslc> = channels
        .iter()
        .filter(|nslc| nslc.cha.ends_with('Z'))
        .cloned()
        .collect();
    eng.send(EngineCommand::AutoPick {
        channels: verticals,
        t0: reference_time - 30.0,
        t1: reference_time + 150.0,
    })
    .unwrap();
    let done = autopick_views(&events, Duration::from_secs(300))
        .last()
        .unwrap()
        .clone();
    eprintln!(
        "catalogue event: {:?} origin {:?} magnitudes {:?} message {:?}",
        done.events, done.origin, done.magnitudes, done.message
    );
    assert_eq!(
        done.current_id, catalogue_id,
        "the catalogue event stays current"
    );
    assert_eq!(
        done.events.len(),
        1,
        "no second event for the same earthquake"
    );
    let entry = &done.events[0];
    assert_eq!(entry.reference.as_deref(), Some("us6000nov8"));
    assert!(entry.located && entry.edited && !entry.origin_stale);
    assert!(picked_stations(&done).len() >= 5, "{:?}", done.picks);
    let origin = done.origin.clone().expect("a first location");
    assert!(!done.origin_stale && !done.magnitudes_stale);
    assert!(
        (origin.time.unwrap() - reference_time).abs() < 5.0,
        "{origin:?}"
    );
    assert!((origin.lat.unwrap() - 22.95).abs() < 0.5, "{origin:?}");
    assert!((origin.lon.unwrap() - 121.35).abs() < 0.5, "{origin:?}");
    assert!(
        done.magnitudes.iter().any(|m| m.mag_type == "ML"),
        "{:?}",
        done.magnitudes
    );
    // A small local event: no value is a lower bound (the Mw stress-drop
    // and floor rules included).
    assert!(
        done.magnitudes.iter().all(|m| !m.lower_bound),
        "{:?}",
        done.magnitudes
    );
    assert_eq!(done.reference.as_ref().unwrap().catalog_id, "us6000nov8");
    let message = done.message.clone().unwrap();
    assert_eq!(message.key, "event.auto_result", "{message:?}");
    assert_eq!(message.args["events"], "1");
    assert_eq!(message.args["associated"], done.picks.len().to_string());
    eng.shutdown();
}
