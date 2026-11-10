//! Earthquake catalogue against an in-process FDSN event service.
//! The engine clock is manual, so refresh and backoff never wait on the wall clock.

mod common;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError};
use qn_core::Nslc;
use qn_engine::{
    CatalogView, Engine, EngineClock, EngineCommand, EngineConfig, EngineEvent, EngineHandle,
    EventView, FetchLimits, ManualClock,
};

use common::{Handler, HttpReply, MockHttp};

const NOW: f64 = 1_700_000_000.0;

/// Older row first. `new` has an empty depth and no magnitude columns.
const CATALOG_BODY: &str = "\
old|2024-04-01T00:00:00|23.1|121.2|12.5|us|us|us|old|ml|4.1|us|Hualien, Taiwan
new|2024-04-02T03:04:05.5|24.2|120.8|
";

struct CatalogRun {
    eng: EngineHandle,
    clock: Arc<ManualClock>,
    http: MockHttp,
    events: Receiver<EngineEvent>,
}

impl CatalogRun {
    fn spawn(now: f64, handler: Handler) -> Self {
        let http = MockHttp::spawn(handler);
        let clock = Arc::new(ManualClock::new(now));
        let eng = Engine::spawn(
            catalog_config(&http.url),
            Arc::clone(&clock) as Arc<dyn EngineClock>,
        );
        let events = eng.events();
        Self {
            eng,
            clock,
            http,
            events,
        }
    }
}

fn catalog_config(url: &str) -> EngineConfig {
    EngineConfig {
        tick: Duration::from_millis(50),
        workers: 2,
        limits: FetchLimits::default(),
        connect_timeout: Duration::from_secs(2),
        seedlink_timeout: Duration::from_secs(2),
        seedlink_keepalive: Duration::ZERO,
        reconnect_min: Duration::from_secs(30),
        reconnect_max: Duration::from_secs(30),
        fdsn_timeout: Duration::from_secs(2),
        discover_timeout: Duration::from_secs(2),
        problem_interval: Duration::from_secs(60),
        data_dir: None,
        catalog_url: Some(url.to_string()),
        job_delay: Duration::ZERO,
    }
}

fn text_handler(body: impl Into<String>) -> Handler {
    let body = body.into();
    Arc::new(move |_| HttpReply::text(200, &body))
}

fn event_requests(http: &MockHttp) -> Vec<common::HttpRequest> {
    http.requests()
        .into_iter()
        .filter(|req| req.target.contains("/fdsnws/event/1/query"))
        .collect()
}

fn query_params(target: &str) -> BTreeMap<String, String> {
    let query = target.split_once('?').map(|(_, query)| query).unwrap_or("");
    query
        .split('&')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            (key.to_string(), value.to_string())
        })
        .collect()
}

fn wait_until(timeout: Duration, mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if ready() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    ready()
}

fn wait_catalog(
    rx: &Receiver<EngineEvent>,
    timeout: Duration,
    mut pred: impl FnMut(&CatalogView) -> bool,
) -> CatalogView {
    let deadline = Instant::now() + timeout;
    let mut last = None;
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(30)) {
            Ok(EngineEvent::Catalog(view)) if pred(&view) => return view,
            Ok(EngineEvent::Catalog(view)) => last = Some(view.state),
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    panic!("timed out waiting for a catalogue notice, last state {last:?}");
}

fn wait_event(
    rx: &Receiver<EngineEvent>,
    timeout: Duration,
    mut pred: impl FnMut(&EventView) -> bool,
) -> EventView {
    let deadline = Instant::now() + timeout;
    let mut last = None;
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(30)) {
            Ok(EngineEvent::EventChanged(view)) if pred(&view) => return *view,
            Ok(EngineEvent::EventChanged(view)) => last = Some(view.mode.clone()),
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    panic!("timed out waiting for an event notice, last mode {last:?}");
}

fn ready_catalog(run: &CatalogRun) -> CatalogView {
    wait_catalog(&run.events, Duration::from_secs(5), |view| {
        view.state == "ready"
    })
}

#[test]
fn catalog_query_uses_the_fixed_window() {
    let run = CatalogRun::spawn(NOW, text_handler(CATALOG_BODY));
    ready_catalog(&run);
    let reqs = event_requests(&run.http);
    assert_eq!(reqs.len(), 1, "startup fetches the catalogue once");
    let req = &reqs[0];
    assert_eq!(req.method, "GET");
    let path = req.target.split('?').next().unwrap_or("");
    assert_eq!(path, "/fdsnws/event/1/query");
    let params = query_params(&req.target);
    assert_eq!(
        params.keys().cloned().collect::<Vec<_>>(),
        [
            "endtime",
            "format",
            "maxlatitude",
            "maxlongitude",
            "minlatitude",
            "minlongitude",
            "minmagnitude",
            "orderby",
            "starttime",
        ]
    );
    assert_eq!(params["minlatitude"], "21");
    assert_eq!(params["maxlatitude"], "26.5");
    assert_eq!(params["minlongitude"], "119");
    assert_eq!(params["maxlongitude"], "123");
    assert_eq!(params["minmagnitude"], "3");
    assert_eq!(params["orderby"], "time");
    assert_eq!(params["format"], "text");
    let start = qn_core::time::parse(&params["starttime"]).expect("starttime");
    let end = qn_core::time::parse(&params["endtime"]).expect("endtime");
    assert!(end <= NOW + 1e-6, "end {end} is past now {NOW}");
    assert!((end - NOW).abs() < 1e-3, "end {end} now {NOW}");
    assert!(
        (start - (NOW - 7.0 * 86_400.0)).abs() < 1e-3,
        "start {start}"
    );
    run.eng.shutdown();
}

#[test]
fn catalog_orders_newest_first_and_missing_values_are_none() {
    let run = CatalogRun::spawn(NOW, text_handler(CATALOG_BODY));
    let ready = ready_catalog(&run);
    assert_eq!(ready.items.len(), 2);
    assert_eq!(ready.items[0].id, "new");
    assert_eq!(ready.items[1].id, "old");
    assert!(ready.items[0].time > ready.items[1].time);
    let new = &ready.items[0];
    assert!(new.depth_km.is_none());
    assert!(new.magnitude.is_none());
    assert!(new.mag_type.is_none());
    assert_eq!(new.place, "");
    assert!(new.lat.is_finite() && new.lon.is_finite() && new.time.is_finite());
    let old = &ready.items[1];
    assert_eq!(old.depth_km, Some(12.5));
    assert_eq!(old.magnitude, Some(4.1));
    assert_eq!(old.mag_type.as_deref(), Some("ml"));
    assert_eq!(old.place, "Hualien, Taiwan");
    assert!(old.magnitude.is_some_and(f64::is_finite));
    run.eng.shutdown();
}

#[test]
fn catalog_reports_loading_then_ready() {
    let run = CatalogRun::spawn(NOW, text_handler(CATALOG_BODY));
    let mut states = Vec::new();
    let mut loading = None;
    let ready = loop {
        let view = wait_catalog(&run.events, Duration::from_secs(5), |_| true);
        if view.state == "loading" && loading.is_none() {
            loading = Some(view.clone());
        }
        states.push(view.state.clone());
        if view.state == "ready" {
            break view;
        }
        assert!(states.len() < 4, "too many catalogue notices: {states:?}");
    };
    assert_eq!(states, ["loading", "ready"]);
    let loading = loading.expect("loading notice");
    assert!(loading.items.is_empty());
    assert!(loading.fetched_at.is_none());
    assert!(loading.message.is_none());
    assert_eq!(ready.items.len(), 2);
    assert!(ready.fetched_at.is_some_and(|t| (t - NOW).abs() < 1e-6));
    assert!(ready.message.is_none());
    run.eng.shutdown();
}

#[test]
fn catalog_failure_keeps_items_and_backs_off() {
    let fail = Arc::new(AtomicBool::new(false));
    let fail_for_handler = Arc::clone(&fail);
    let run = CatalogRun::spawn(
        NOW,
        Arc::new(move |_| {
            if fail_for_handler.load(Ordering::SeqCst) {
                HttpReply::text(500, "down")
            } else {
                HttpReply::text(200, CATALOG_BODY)
            }
        }),
    );
    let ready = ready_catalog(&run);
    let kept = ready.items.clone();
    let fetched_at = ready.fetched_at;
    assert_eq!(event_requests(&run.http).len(), 1);

    run.clock.set(NOW + 299.0);
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(
        event_requests(&run.http).len(),
        1,
        "no refresh before 5 minutes"
    );

    fail.store(true, Ordering::SeqCst);
    run.clock.set(NOW + 300.0);
    assert!(wait_until(Duration::from_secs(5), || {
        event_requests(&run.http).len() == 2
    }));
    let failed = wait_catalog(&run.events, Duration::from_secs(5), |view| {
        view.state == "failed"
    });
    assert_eq!(failed.items, kept);
    assert_eq!(failed.fetched_at, fetched_at);
    let message = failed.message.expect("failure message");
    assert_eq!(message.key, "catalog.fetch_failed");
    assert!(
        message
            .args
            .get("text")
            .is_some_and(|text| !text.is_empty())
    );

    let mut t = NOW + 300.0;
    let mut wait = 30.0;
    let mut gaps = Vec::new();
    for _ in 0..6 {
        run.clock.set(t + wait - 1.0);
        std::thread::sleep(Duration::from_millis(250));
        let n = event_requests(&run.http).len();
        run.clock.set(t + wait);
        assert!(
            wait_until(Duration::from_secs(5), || event_requests(&run.http).len()
                == n + 1),
            "expected a retry after {wait}s (had {n} requests)"
        );
        let again = wait_catalog(&run.events, Duration::from_secs(5), |view| {
            view.state == "failed"
        });
        assert_eq!(again.items, kept);
        assert_eq!(again.fetched_at, fetched_at);
        gaps.push(wait);
        t += wait;
        wait = (wait * 2.0).min(300.0);
    }
    assert_eq!(gaps, [30.0, 60.0, 120.0, 240.0, 300.0, 300.0]);
    run.eng.shutdown();
}

#[test]
fn catalog_refreshes_after_five_minutes() {
    let run = CatalogRun::spawn(NOW, text_handler(CATALOG_BODY));
    let first = ready_catalog(&run);
    assert_eq!(event_requests(&run.http).len(), 1);
    assert!(first.fetched_at.is_some_and(|t| (t - NOW).abs() < 1e-6));

    run.clock.set(NOW + 299.0);
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(event_requests(&run.http).len(), 1);

    run.clock.set(NOW + 300.0);
    assert!(wait_until(Duration::from_secs(5), || {
        event_requests(&run.http).len() == 2
    }));
    let second = wait_catalog(&run.events, Duration::from_secs(5), |view| {
        view.state == "ready"
            && view
                .fetched_at
                .is_some_and(|t| (t - (NOW + 300.0)).abs() < 1e-3)
    });
    assert_eq!(second.items.len(), 2);
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(
        event_requests(&run.http).len(),
        2,
        "one refresh, then it waits again"
    );
    run.eng.shutdown();
}

#[test]
fn refresh_catalog_is_ignored_while_in_flight() {
    let hits = Arc::new(AtomicUsize::new(0));
    let (release_tx, release_rx) = mpsc::channel();
    let gate = Arc::new(Mutex::new(Some(release_rx)));
    let hits_for_handler = Arc::clone(&hits);
    let gate_for_handler = Arc::clone(&gate);
    let run = CatalogRun::spawn(
        NOW,
        Arc::new(move |_| {
            hits_for_handler.fetch_add(1, Ordering::SeqCst);
            let held = gate_for_handler.lock().expect("gate").take();
            if let Some(rx) = held {
                let _ = rx.recv_timeout(Duration::from_secs(10));
            }
            HttpReply::text(200, CATALOG_BODY)
        }),
    );
    assert!(wait_until(Duration::from_secs(5), || {
        hits.load(Ordering::SeqCst) == 1
    }));
    run.eng.send(EngineCommand::RefreshCatalog).unwrap();
    run.eng.send(EngineCommand::RefreshCatalog).unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    release_tx.send(()).unwrap();
    let ready = ready_catalog(&run);
    assert_eq!(ready.items.len(), 2);
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    run.eng.send(EngineCommand::RefreshCatalog).unwrap();
    assert!(wait_until(Duration::from_secs(5), || {
        hits.load(Ordering::SeqCst) == 2
    }));
    ready_catalog(&run);
    run.eng.shutdown();
}

fn analyze_body(now: f64) -> String {
    let interior = qn_core::time::format_fdsn(now - 1_000.0);
    let recent = qn_core::time::format_fdsn(now - 40.0);
    format!(
        "near|{recent}|24.0|121.0|\n\
         deep|{interior}|23.5|121.5|8.0|us|us|us|deep|mw|5.2|us|Taitung\n"
    )
}

#[test]
fn analyze_catalog_event_sets_window_clamp_and_start() {
    let run = CatalogRun::spawn(NOW, text_handler(analyze_body(NOW)));
    let ready = ready_catalog(&run);
    let deep = ready
        .items
        .iter()
        .find(|item| item.id == "deep")
        .unwrap()
        .clone();
    let near = ready
        .items
        .iter()
        .find(|item| item.id == "near")
        .unwrap()
        .clone();
    assert!(deep.time + 150.0 <= NOW);
    assert!(near.time + 150.0 > NOW);
    let channel = Nslc::new("TW", "NACB", "", "BHZ");

    run.eng
        .send(EngineCommand::AnalyzeCatalogEvent {
            id: deep.id.clone(),
            channels: vec![channel.clone()],
        })
        .unwrap();
    let opened = wait_event(&run.events, Duration::from_secs(5), |view| {
        view.start
            .as_ref()
            .is_some_and(|start| start.lat == Some(deep.lat))
    });
    assert_eq!(opened.mode, "analyze");
    assert_eq!(opened.channels.len(), 1);
    let window = opened.window.expect("analyze window");
    assert!((window.t0 - (deep.time - 30.0)).abs() < 1e-6);
    assert!((window.t1 - (deep.time + 150.0)).abs() < 1e-6);
    let start = opened.start.expect("hypocentre");
    assert_eq!(start.time, Some(deep.time));
    assert_eq!(start.lat, Some(deep.lat));
    assert_eq!(start.lon, Some(deep.lon));
    assert_eq!(start.depth_km, Some(8.0));

    run.eng
        .send(EngineCommand::AnalyzeCatalogEvent {
            id: near.id.clone(),
            channels: vec![channel],
        })
        .unwrap();
    let clamped = wait_event(&run.events, Duration::from_secs(5), |view| {
        view.start
            .as_ref()
            .is_some_and(|start| start.lat == Some(near.lat))
    });
    let window = clamped.window.expect("clamped window");
    assert!((window.t1 - NOW).abs() < 1e-6);
    assert!((window.t0 - (NOW - 180.0)).abs() < 1e-6);
    let start = clamped.start.expect("hypocentre");
    assert_eq!(start.time, Some(near.time));
    assert_eq!(start.lat, Some(near.lat));
    assert_eq!(start.lon, Some(near.lon));
    assert!(start.depth_km.is_none());
    run.eng.shutdown();
}

#[test]
fn analyze_catalog_event_unknown_id_leaves_the_event() {
    let run = CatalogRun::spawn(NOW, text_handler(CATALOG_BODY));
    ready_catalog(&run);
    let channel = Nslc::new("TW", "NACB", "", "BHZ");
    run.eng
        .send(EngineCommand::AnalyzeCatalogEvent {
            id: "new".into(),
            channels: vec![channel.clone()],
        })
        .unwrap();
    let opened = wait_event(&run.events, Duration::from_secs(5), |view| {
        view.mode == "analyze" && view.start.is_some()
    });
    let mode = opened.mode.clone();
    let window = opened.window.clone();
    let start = opened.start.clone();
    let channels = opened.channels.clone();

    run.eng
        .send(EngineCommand::AnalyzeCatalogEvent {
            id: "missing".into(),
            channels: vec![channel],
        })
        .unwrap();
    let after = wait_event(&run.events, Duration::from_secs(5), |view| {
        view.message
            .as_ref()
            .is_some_and(|message| message.key == "event.unknown_catalog_id")
    });
    assert_eq!(after.mode, mode);
    assert_eq!(after.window, window);
    assert_eq!(after.start, start);
    assert_eq!(after.channels, channels);
    let message = after.message.expect("unknown id");
    assert_eq!(message.args.get("id").map(String::as_str), Some("missing"));
    run.eng.shutdown();
}
