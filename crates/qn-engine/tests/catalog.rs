//! Earthquake catalogue against an in-process FDSN event service.
//! The engine clock is manual, so refresh and backoff never wait on the wall clock.

mod common;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError};
use qn_core::{Nslc, Phase};
use qn_engine::{
    CatalogView, Engine, EngineClock, EngineCommand, EngineConfig, EngineEvent, EngineHandle,
    EventView, FetchLimits, ManualClock, SourceConfig,
};

use common::{Handler, HttpReply, MockHttp, MockSeedlink, warm_gf_store};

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
        events_dir: None,
        offline: false,
        auto_build_tables3d: false,
        job_delay: Duration::ZERO,
        step_delay: Duration::ZERO,
        ..EngineConfig::default()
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
            Ok(EngineEvent::EventChanged(view)) => last = Some(view.message.clone()),
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    panic!("timed out waiting for an event notice, last message {last:?}");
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
fn load_catalog_event_sets_reference_scope_clamp_and_start() {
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

    run.eng
        .send(EngineCommand::LoadCatalogEvent {
            id: deep.id.clone(),
        })
        .unwrap();
    let opened = wait_event(&run.events, Duration::from_secs(5), |view| {
        view.reference
            .as_ref()
            .is_some_and(|reference| reference.catalog_id == "deep")
    });
    let reference = opened.reference.clone().unwrap();
    assert_eq!(reference.time, deep.time);
    assert_eq!(reference.lat, deep.lat);
    assert_eq!(reference.lon, deep.lon);
    assert_eq!(reference.depth_km, Some(8.0));
    assert_eq!(reference.magnitude, Some(5.2));
    assert_eq!(reference.mag_type.as_deref(), Some("mw"));
    assert_eq!(reference.place, "Taitung");
    let scope = opened.scope.clone().expect("catalogue scope");
    assert!((scope.t0 - (deep.time - 30.0)).abs() < 1e-6);
    assert!((scope.t1 - (deep.time + 150.0)).abs() < 1e-6);
    assert!(scope.channels.is_empty(), "no station metadata yet");
    assert!(!opened.dirty && opened.path.is_none());
    assert!(opened.picks.is_empty() && opened.origin.is_none());

    run.eng
        .send(EngineCommand::LoadCatalogEvent {
            id: near.id.clone(),
        })
        .unwrap();
    let clamped = wait_event(&run.events, Duration::from_secs(5), |view| {
        view.reference
            .as_ref()
            .is_some_and(|reference| reference.catalog_id == "near")
    });
    let scope = clamped.scope.clone().expect("clamped scope");
    assert!((scope.t1 - NOW).abs() < 1e-6);
    assert!((scope.t0 - (NOW - 180.0)).abs() < 1e-6);
    let reference = clamped.reference.unwrap();
    assert_eq!(reference.time, near.time);
    assert!(reference.depth_km.is_none());
    assert!(reference.magnitude.is_none());
    run.eng.shutdown();
}

#[test]
fn load_catalog_event_unknown_id_leaves_the_event() {
    let run = CatalogRun::spawn(NOW, text_handler(CATALOG_BODY));
    ready_catalog(&run);
    run.eng
        .send(EngineCommand::LoadCatalogEvent { id: "new".into() })
        .unwrap();
    let opened = wait_event(&run.events, Duration::from_secs(5), |view| {
        view.reference.is_some()
    });

    run.eng
        .send(EngineCommand::LoadCatalogEvent {
            id: "missing".into(),
        })
        .unwrap();
    let after = wait_event(&run.events, Duration::from_secs(5), |view| {
        view.message
            .as_ref()
            .is_some_and(|message| message.key == "event.unknown_catalog_id")
    });
    assert_eq!(after.reference, opened.reference);
    assert_eq!(after.scope, opened.scope);
    assert_eq!(after.picks, opened.picks);
    let message = after.message.expect("unknown id");
    assert_eq!(message.args.get("id").map(String::as_str), Some("missing"));
    run.eng.shutdown();
}

/// D21: a manual window's engine does not fetch the catalogue; the window
/// shows the live one. Loading one of its events there takes the item from
/// the live engine's catalogue, through the shared state.
#[test]
fn manual_engine_loads_an_event_from_the_live_catalogue() {
    let shared = qn_engine::SharedState::in_memory(qn_engine::ClockSpec::System).expect("store");
    let http = MockHttp::spawn(text_handler(CATALOG_BODY));
    let live = Engine::spawn(
        EngineConfig {
            shared: Some(Arc::clone(&shared)),
            ..catalog_config(&http.url)
        },
        Arc::new(ManualClock::new(NOW)),
    );
    wait_catalog(&live.events(), Duration::from_secs(5), |view| {
        view.state == "ready"
    });
    let manual = Engine::spawn(
        EngineConfig {
            shared: Some(Arc::clone(&shared)),
            offline: true,
            // Never asked: a manual engine does not fetch the catalogue.
            ..catalog_config("http://127.0.0.1:1")
        },
        Arc::new(ManualClock::new(NOW)),
    );
    let events = manual.events();
    manual
        .send(EngineCommand::LoadCatalogEvent { id: "old".into() })
        .unwrap();
    let opened = wait_event(&events, Duration::from_secs(5), |view| {
        view.reference.is_some()
    });
    let reference = opened.reference.expect("reference");
    assert_eq!(reference.catalog_id, "old");
    assert_eq!((reference.lat, reference.lon), (23.1, 121.2));
    assert_eq!(event_requests(&http).len(), 1, "only the live engine asked");
    live.shutdown();
    manual.shutdown();
}

/// `ST01` … `ST12` step north from the epicentre. `NOST` sits on it with no
/// stream and `NOCO` streams with no coordinates; neither may be chosen.
fn nearest_fixture() -> (String, Vec<Nslc>) {
    let mut text = String::from("TW|NOST|24.0|121.0|10|NOST|2000-01-01T00:00:00|\n");
    let mut streams = vec![
        Nslc::new("TW", "NOCO", "", "BHZ"),
        Nslc::new("TW", "ST01", "", "BHE"),
        Nslc::new("TW", "ST01", "", "BHN"),
    ];
    for k in 1..=12 {
        let lat = 24.0 + 0.1 * f64::from(k);
        text.push_str(&format!(
            "TW|ST{k:02}|{lat}|121.0|10|ST{k:02}|2000-01-01T00:00:00|\n"
        ));
        streams.push(Nslc::new("TW", &format!("ST{k:02}"), "", "BHZ"));
    }
    (text, streams)
}

#[test]
fn a_catalogue_event_scopes_the_ten_nearest_streamed_stations() {
    let catalog = analyze_body(NOW);
    let (stations, streams) = nearest_fixture();
    let run = CatalogRun::spawn(
        NOW,
        Arc::new(move |req| {
            if req.target.contains("/fdsnws/event/") {
                HttpReply::text(200, &catalog)
            } else if req.target.contains("/fdsnws/station/") {
                HttpReply::text(200, &stations)
            } else {
                HttpReply::empty(204)
            }
        }),
    );
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    ready_catalog(&run);
    // Loaded before any station is known: the scope fills in once they arrive.
    run.eng
        .send(EngineCommand::LoadCatalogEvent { id: "near".into() })
        .unwrap();
    let empty = wait_event(&run.events, Duration::from_secs(5), |view| {
        view.reference.is_some()
    });
    assert!(empty.scope.as_ref().unwrap().channels.is_empty());
    run.eng
        .send(EngineCommand::Connect(SourceConfig {
            name: "mock".into(),
            seedlink: seedlink.addr.clone(),
            fdsn: run.http.url.clone(),
            discover_taiwan: false,
            streams,
        }))
        .unwrap();
    let filled = wait_event(&run.events, Duration::from_secs(10), |view| {
        view.scope
            .as_ref()
            .is_some_and(|scope| !scope.channels.is_empty())
    });
    let mut expected = vec![
        "TW.ST01..BHE".to_string(),
        "TW.ST01..BHN".to_string(),
        "TW.ST01..BHZ".to_string(),
    ];
    expected.extend((2..=10).map(|k| format!("TW.ST{k:02}..BHZ")));
    assert_eq!(filled.scope.as_ref().unwrap().channels, expected);
    assert_eq!(filled.scope, {
        let mut scope = empty.scope.clone().unwrap();
        scope.channels = expected.clone();
        Some(scope)
    });

    // Loading again once stations are known picks the same ten at once.
    run.eng
        .send(EngineCommand::LoadCatalogEvent { id: "deep".into() })
        .unwrap();
    let deep = wait_event(&run.events, Duration::from_secs(5), |view| {
        view.reference
            .as_ref()
            .is_some_and(|reference| reference.catalog_id == "deep")
    });
    let channels = &deep.scope.as_ref().unwrap().channels;
    assert_eq!(channels.len(), 12);
    assert!(
        !channels
            .iter()
            .any(|id| id.contains("NOST") || id.contains("NOCO"))
    );
    run.eng.shutdown();
}

/// Sets the flag when dropped. A mock that holds a reply back until the flag
/// is set lets it go however the test ends, so neither the mock nor the
/// engine's shutdown sits out the mock's safety net after a failure.
struct OpenOnDrop(Arc<AtomicBool>);

impl Drop for OpenOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Magnitudes read the scope's waveforms. Asked for while the archive is
/// still answering, they wait (cancellably) and then name the empty channels.
#[test]
fn magnitudes_wait_for_the_scope_data_after_load_catalog_event() {
    // The magnitude job loads the Green's-function store on first use:
    // seconds in a debug build, far longer on a loaded machine.
    warm_gf_store();
    // Waits end on the engine's notices; this only bounds a failing test.
    let patience = Duration::from_secs(60);
    let time = NOW - 3_000.0;
    let catalog = format!(
        "quake|{}|23.75|121.06|10.0|us|us|us|quake|ml|4.0|us|Nantou\n",
        qn_core::time::format_fdsn(time)
    );
    let stations = "\
TW|NACB|24.1738|121.5947|130|NACB|2000-01-01T00:00:00|
TW|SSLB|23.7876|120.9540|450|SSLB|2000-01-01T00:00:00|
TW|TPUB|23.3005|120.6296|370|TPUB|2000-01-01T00:00:00|
";
    let release = Arc::new(AtomicBool::new(false));
    let gate = Arc::clone(&release);
    let archive_hits = Arc::new(AtomicUsize::new(0));
    let hits = Arc::clone(&archive_hits);
    // The mock answers one request at a time, so station metadata has to be
    // in before the first archive request holds the line.
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("/fdsnws/event/") {
            HttpReply::text(200, &catalog)
        } else if req.target.contains("/fdsnws/station/") {
            HttpReply::text(200, stations)
        } else if req.target.contains("dataselect") {
            hits.fetch_add(1, Ordering::SeqCst);
            // Held until the test releases it. The bound is only a safety net
            // and far past any run: answering on a timer, before the release,
            // would end the wait this test checks.
            let start = Instant::now();
            while !gate.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(240) {
                std::thread::sleep(Duration::from_millis(10));
            }
            HttpReply::empty(204)
        } else {
            HttpReply::empty(204)
        }
    }));
    let seedlink = MockSeedlink::spawn(None, Vec::new());
    let clock = Arc::new(ManualClock::new(NOW));
    // The engine gives up on the held request only after the mock's bound.
    let eng = Engine::spawn(
        EngineConfig {
            fdsn_timeout: Duration::from_secs(300),
            ..catalog_config(&http.url)
        },
        clock as Arc<dyn EngineClock>,
    );
    let _open = OpenOnDrop(Arc::clone(&release));
    let events = eng.events();
    let channels: Vec<Nslc> = ["NACB", "SSLB", "TPUB"]
        .into_iter()
        .map(|sta| Nslc::new("TW", sta, "", "BHZ"))
        .collect();
    eng.send(EngineCommand::Connect(SourceConfig {
        name: "mock".into(),
        seedlink: seedlink.addr.clone(),
        fdsn: http.url.clone(),
        discover_taiwan: false,
        streams: channels.clone(),
    }))
    .unwrap();
    let deadline = Instant::now() + patience;
    let (mut catalog_ready, mut station_count) = (false, 0);
    while Instant::now() < deadline && !(catalog_ready && station_count == 3) {
        match events.recv_timeout(Duration::from_millis(30)) {
            Ok(EngineEvent::Catalog(view)) => catalog_ready |= view.state == "ready",
            Ok(EngineEvent::StationsUpdated { stations }) => station_count = stations.len(),
            _ => {}
        }
    }
    assert!(
        catalog_ready && station_count == 3,
        "catalogue and stations"
    );

    eng.send(EngineCommand::LoadCatalogEvent { id: "quake".into() })
        .unwrap();
    let loaded = wait_event(&events, patience, |view| view.reference.is_some());
    assert_eq!(loaded.scope.as_ref().unwrap().channels.len(), 3);
    for (nslc, phase, offset) in [
        (&channels[0], Phase::P, 10.0),
        (&channels[0], Phase::S, 16.0),
        (&channels[1], Phase::P, 12.0),
        (&channels[2], Phase::P, 14.0),
    ] {
        eng.send(EngineCommand::PlacePick {
            nslc: nslc.clone(),
            phase,
            time: time + offset,
        })
        .unwrap();
    }
    let _ = wait_event(&events, patience, |view| {
        view.picks.len() == 4 && view.prerequisites.locate.is_none()
    });
    eng.send(EngineCommand::Locate {
        model: "taiwan_h14_1d".into(),
        station_terms: false,
    })
    .unwrap();
    let located = wait_event(&events, patience, |view| {
        view.origin.is_some() && view.pending.is_none()
    });
    assert!(wait_until(patience, || {
        archive_hits.load(Ordering::SeqCst) > 0
    }));

    // Asked for while the archive still holds the request: they wait.
    eng.send(EngineCommand::ComputeMagnitudes).unwrap();
    let waiting = wait_event(&events, patience, |view| {
        view.pending.as_deref() == Some("loading")
    });
    assert_eq!(waiting.progress.as_ref().unwrap().stage, "loading");
    assert_eq!(waiting.progress.as_ref().unwrap().total, 3);
    assert_eq!(
        waiting.prerequisites.magnitudes.as_ref().unwrap().key,
        "event.busy"
    );
    // Whatever the engine says for a while keeps it waiting.
    let settle = Instant::now() + Duration::from_millis(300);
    while Instant::now() < settle {
        if let Ok(EngineEvent::EventChanged(view)) = events.recv_timeout(Duration::from_millis(30))
        {
            assert_eq!(
                view.pending.as_deref(),
                Some("loading"),
                "nothing computed yet"
            );
            assert!(view.magnitudes.is_empty());
        }
    }

    eng.send(EngineCommand::CancelJob).unwrap();
    let cancelled = wait_event(&events, patience, |view| {
        view.message
            .as_ref()
            .is_some_and(|message| message.key == "event.cancelled")
    });
    assert!(cancelled.pending.is_none() && cancelled.progress.is_none());
    assert_eq!(cancelled.origin, located.origin);
    assert!(cancelled.magnitudes.is_empty());

    eng.send(EngineCommand::ComputeMagnitudes).unwrap();
    let _ = wait_event(&events, patience, |view| {
        view.pending.as_deref() == Some("loading")
    });
    release.store(true, Ordering::SeqCst);
    let done = wait_event(&events, patience, |view| {
        view.pending.is_none()
            && view
                .message
                .as_ref()
                .is_some_and(|message| message.key == "event.no_data")
    });
    let missing = done.message.unwrap().args["channels"].clone();
    for nslc in &channels {
        assert!(missing.contains(&nslc.to_string()), "{missing}");
    }
    assert!(done.magnitudes.is_empty(), "no samples settled");
    assert!(!done.magnitudes_stale);
    assert_eq!(done.origin, located.origin);
    eng.shutdown();
}
