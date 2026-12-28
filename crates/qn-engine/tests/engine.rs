//! The engine against in-process SeedLink and FDSN servers.
//! The live EarthScope test is `#[ignore]`.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError};
use qn_core::{Nslc, Trace};
use qn_engine::{
    ClockSpec, ConfigCommand, Coverage, DataSourceConfig, DisplayOptions, DrawingMemory, Engine,
    EngineClock, EngineCommand, EngineConfig, EngineEvent, EngineMemory, FetchLimits,
    HelicorderSpec, LinkPhase, ManualClock, RowKind, RowSpec, SharedState, SourceProtocol,
    SourceStatusView, TimeWindow, ViewportSpec, VisibleWindow, decode_frame, is_taiwan_stream,
    taiwan_bhz, taiwan_fallback_streams,
};

use common::{
    HttpReply, MockHttp, MockSeedlink, encode_traces, fixture, parse_dataselect, sl_packets,
    trace_covering,
};

fn test_config() -> EngineConfig {
    let limits = FetchLimits {
        backoff_initial_secs: 0.2,
        backoff_max_secs: 1.0,
        ..FetchLimits::default()
    };
    EngineConfig {
        tick: Duration::from_millis(50),
        workers: 4,
        limits,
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

fn clock(now: f64) -> Arc<dyn EngineClock> {
    Arc::new(ManualClock::new(now))
}

fn source(name: &str, seedlink: &str, fdsn: &str, streams: Vec<Nslc>) -> DataSourceConfig {
    common::seedlink_source(name, seedlink, fdsn, false, streams)
}

fn window(nslc: &Nslc, t0: f64, t1: f64) -> VisibleWindow {
    VisibleWindow {
        viewer: "wave".into(),
        nslc: nslc.clone(),
        t0,
        t1,
    }
}

fn seconds(spans: &[qn_engine::CoverageSpan], state: Coverage) -> f64 {
    spans
        .iter()
        .filter(|span| span.state == state)
        .map(|span| span.t1 - span.t0)
        .sum()
}

fn count_samples_in(traces: &[Trace], t0: f64, t1: f64) -> usize {
    traces
        .iter()
        .map(|trace| {
            (0..trace.len())
                .filter(|&i| {
                    let ts = trace.time_at(i);
                    ts >= t0 && ts < t1
                })
                .count()
        })
        .sum()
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

fn problems(rx: &Receiver<EngineEvent>) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let EngineEvent::Problem { message } = ev {
            out.push(message);
        }
    }
    out
}

fn recv_matching(
    rx: &Receiver<EngineEvent>,
    timeout: Duration,
    mut pred: impl FnMut(&EngineEvent) -> bool,
) -> Option<EngineEvent> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(30)) {
            Ok(ev) if pred(&ev) => return Some(ev),
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
    None
}

fn recorded_packet() -> (Trace, Vec<u8>) {
    let raw = fixture("taiwan.mseed");
    for rec in raw.chunks(512) {
        if rec.len() < 512 {
            break;
        }
        let Ok(traces) = qn_mseed::read_traces(rec) else {
            continue;
        };
        if let Some(trace) = traces.into_iter().find(|t| !t.data.is_empty()) {
            let mut packet = b"SL000001".to_vec();
            packet.extend_from_slice(rec);
            return (trace, packet);
        }
    }
    panic!("taiwan.mseed has no decodable record");
}

fn quiet_http() -> MockHttp {
    MockHttp::spawn(Arc::new(|req| {
        if req.target.contains("dataselect") {
            let rows = parse_dataselect(&req.body_text());
            let traces: Vec<Trace> = rows
                .iter()
                .map(|(n, t0, t1)| trace_covering(n, *t0, *t1, 1.0))
                .filter(|t| !t.data.is_empty())
                .collect();
            if traces.is_empty() {
                return HttpReply::empty(204);
            }
            HttpReply::bytes(
                200,
                "application/vnd.fdsn.mseed",
                common::encode_traces(&traces),
            )
        } else {
            HttpReply::empty(204)
        }
    }))
}

#[test]
fn connect_live_packets_stats_and_source_switch() {
    let (trace, packet) = recorded_packet();
    let end = trace.end_exclusive();
    let now = end + 12.0;
    let sl_a = MockSeedlink::spawn(None, vec![packet]);
    let http_a = quiet_http();
    let sl_b = MockSeedlink::spawn(None, {
        let other = trace_covering(
            &Nslc::new("IU", "ANMO", "00", "BHZ"),
            now - 5.0,
            now - 4.0,
            1.0,
        );
        sl_packets(&common::encode_traces(&[other]), 1)
    });
    let http_b = quiet_http();
    let eng = Engine::spawn(test_config(), clock(now));
    let events = eng.events();
    eng.send(common::connect(source(
        "a",
        &sl_a.addr,
        &http_a.url,
        vec![trace.nslc.clone()],
    )))
    .unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut latency_s = None;
    let mut packets_per_s = 0.0;
    while Instant::now() < deadline && !(latency_s.is_some() && packets_per_s > 0.0) {
        match events.recv_timeout(Duration::from_millis(30)) {
            Ok(EngineEvent::Stats(stats)) => {
                if let Some(ch) = stats.latency.iter().find(|c| c.nslc == trace.nslc) {
                    latency_s = Some(ch.latency_s);
                    if stats.packets_per_s > 0.0 {
                        packets_per_s = stats.packets_per_s;
                    }
                }
            }
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let latency_s = latency_s.expect("latency stats");
    assert!(
        (latency_s - 12.0).abs() < 1e-3,
        "latency {latency_s} against clock {now}, sample end {end}"
    );
    assert!(packets_per_s > 0.0, "packets/s {packets_per_s}");
    let before = eng.samples(&trace.nslc).unwrap();
    assert!(before > 0);

    eng.send(common::connect(source(
        "b",
        &sl_b.addr,
        &http_b.url,
        vec![Nslc::new("IU", "ANMO", "00", "BHZ")],
    )))
    .unwrap();
    assert!(
        wait_until(Duration::from_secs(5), || {
            sl_a.sessions().iter().any(|s| s.iter().any(|c| c == "BYE"))
                && eng.samples(&Nslc::new("IU", "ANMO", "00", "BHZ")).unwrap() > 0
        }),
        "sessions {:?}, anmo {}",
        sl_a.sessions(),
        eng.samples(&Nslc::new("IU", "ANMO", "00", "BHZ")).unwrap()
    );
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(eng.samples(&trace.nslc).unwrap(), before);
    let snap = eng.inspect().unwrap();
    assert_eq!(snap.source, "b");
    assert_eq!(snap.phase, LinkPhase::Connected);
    eng.shutdown();
}

#[test]
fn reconnect_resumes_from_the_sequence_number() {
    let nslc = Nslc::new("TW", "NACB", "", "BHZ");
    let trace = Trace::new(nslc.clone(), 1_000_000.0, 20.0, vec![1.0; 10]);
    let bytes = common::encode_traces(std::slice::from_ref(&trace));
    let packets = sl_packets(&bytes, 0x2A);
    let last = 0x2A + packets.len() as u32 - 1;
    let resumed = format!("DATA {:06X}", last.wrapping_add(1) & 0x00FF_FFFF);
    let sl = MockSeedlink::spawn(None, packets);
    let http = quiet_http();
    let eng = Engine::spawn(test_config(), clock(1_000_100.0));
    eng.send(common::connect(source(
        "a",
        &sl.addr,
        &http.url,
        vec![nslc.clone()],
    )))
    .unwrap();
    assert!(wait_until(Duration::from_secs(5), || {
        eng.samples(&nslc).unwrap() > 0
    }));
    eng.send(EngineCommand::Subscribe(vec![Nslc::new(
        "TW", "YULB", "", "BHZ",
    )]))
    .unwrap();
    assert!(
        wait_until(Duration::from_secs(5), || {
            sl.sessions()
                .get(1)
                .is_some_and(|cmds| cmds.iter().any(|c| c == &resumed))
        }),
        "wanted {resumed} in {:?}",
        sl.sessions()
    );
    let first = &sl.sessions()[0];
    assert!(first.iter().any(|c| c == "DATA"));
    assert!(!first.iter().any(|c| c.starts_with("DATA ")));
    eng.shutdown();
}

#[test]
fn archive_and_live_window_fills_except_the_latency_tail() {
    // 2 h 52 min, aligned so the live samples start on a 10-minute boundary.
    const NOW: f64 = 999_640.0;
    const LIVE_START: f64 = 999_600.0;
    const WINDOW: f64 = 2.0 * 3600.0 + 52.0 * 60.0;
    let t0 = NOW - WINDOW;
    let channels = taiwan_bhz();
    assert_eq!(channels.len(), 8);

    let live: Vec<Trace> = channels
        .iter()
        .map(|n| trace_covering(n, LIVE_START, NOW - 10.0, 1.0))
        .collect();
    let sl = MockSeedlink::spawn(None, sl_packets(&common::encode_traces(&live), 1));
    let http = quiet_http();
    let eng = Engine::spawn(test_config(), clock(NOW));
    eng.send(common::connect(source(
        "mock",
        &sl.addr,
        &http.url,
        channels.clone(),
    )))
    .unwrap();
    assert!(
        wait_until(Duration::from_secs(5), || {
            channels.iter().all(|n| eng.samples(n).unwrap() > 0)
        }),
        "live tail did not arrive"
    );
    eng.send(EngineCommand::SetVisible(
        channels.iter().map(|n| window(n, t0, NOW)).collect(),
    ))
    .unwrap();

    let idle = wait_until(Duration::from_secs(30), || {
        let snap = eng.inspect().unwrap();
        if snap.in_flight > 0 || snap.requests_issued == 0 {
            return false;
        }
        channels.iter().all(|n| {
            eng.coverage(n, t0, NOW)
                .unwrap()
                .iter()
                .all(|span| matches!(span.state, Coverage::Held | Coverage::AwaitingLive))
        })
    });
    let snap = eng.inspect().unwrap();
    assert!(idle, "not idle: {snap:?}");
    assert!(
        snap.max_request_end.is_none_or(|end| end <= NOW + 1e-3),
        "request end {:?} past now {NOW}",
        snap.max_request_end
    );
    for req in http.requests() {
        if !req.target.contains("dataselect") {
            continue;
        }
        for (_, _, end) in parse_dataselect(&req.body_text()) {
            assert!(end <= NOW + 1e-3, "dataselect end {end} past now {NOW}");
            assert!(
                end <= LIVE_START + 1e-3,
                "dataselect end {end} entered the live tail"
            );
        }
    }
    for n in &channels {
        let spans = eng.coverage(n, t0, NOW).unwrap();
        let held = seconds(&spans, Coverage::Held);
        let awaiting = seconds(&spans, Coverage::AwaitingLive);
        assert!(
            spans
                .iter()
                .all(|span| matches!(span.state, Coverage::Held | Coverage::AwaitingLive)),
            "{n}: {spans:?}"
        );
        assert!(
            (awaiting - 10.0).abs() < 1.5,
            "{n} awaiting {awaiting}, spans {spans:?}"
        );
        assert!(
            (held + awaiting - WINDOW).abs() < 1.5,
            "{n} held {held} awaiting {awaiting}"
        );
    }
    eng.shutdown();
}

#[test]
fn partial_and_empty_archive_replies() {
    let nacb = Nslc::new("TW", "NACB", "", "BHZ");
    let sslb = Nslc::new("TW", "SSLB", "", "BHZ");
    let sl = MockSeedlink::spawn(None, Vec::new());
    let http = MockHttp::spawn(Arc::new(|req| {
        if !req.target.contains("dataselect") {
            return HttpReply::empty(204);
        }
        let rows = parse_dataselect(&req.body_text());
        let traces: Vec<Trace> = rows
            .iter()
            .filter(|(n, _, _)| n.sta == "NACB")
            .map(|(n, t0, t1)| trace_covering(n, *t0, t0 + (t1 - t0) / 2.0, 1.0))
            .filter(|t| !t.data.is_empty())
            .collect();
        if traces.is_empty() {
            HttpReply::empty(204)
        } else {
            HttpReply::bytes(
                200,
                "application/vnd.fdsn.mseed",
                common::encode_traces(&traces),
            )
        }
    }));
    let eng = Engine::spawn(test_config(), clock(100_000.0));
    eng.send(common::connect(source(
        "mock",
        &sl.addr,
        &http.url,
        vec![nacb.clone(), sslb.clone()],
    )))
    .unwrap();
    eng.send(EngineCommand::SetVisible(vec![
        window(&nacb, 6_000.0, 6_600.0),
        window(&sslb, 6_000.0, 6_600.0),
    ]))
    .unwrap();
    assert!(wait_until(Duration::from_secs(5), || {
        let a = eng.coverage(&nacb, 6_000.0, 6_600.0).unwrap();
        let b = eng.coverage(&sslb, 6_000.0, 6_600.0).unwrap();
        seconds(&a, Coverage::Held) > 100.0 && seconds(&b, Coverage::Empty) > 500.0
    }));
    let a = eng.coverage(&nacb, 6_000.0, 6_600.0).unwrap();
    let b = eng.coverage(&sslb, 6_000.0, 6_600.0).unwrap();
    assert!((seconds(&a, Coverage::Held) - 300.0).abs() < 1.0, "{a:?}");
    assert!((seconds(&a, Coverage::Empty) - 300.0).abs() < 1.0, "{a:?}");
    assert!((seconds(&b, Coverage::Empty) - 600.0).abs() < 1.0, "{b:?}");
    assert!(seconds(&b, Coverage::Held) < 1.0, "{b:?}");
    eng.shutdown();
}

#[test]
fn failure_retries_and_problems_are_rate_limited() {
    let channels = taiwan_bhz();
    let fails = Arc::new(AtomicUsize::new(0));
    let fails_h = Arc::clone(&fails);
    let sl = MockSeedlink::spawn(None, Vec::new());
    let http = MockHttp::spawn(Arc::new(move |req| {
        if !req.target.contains("dataselect") {
            return HttpReply::empty(204);
        }
        let n = fails_h.fetch_add(1, Ordering::SeqCst);
        if n < 8 {
            return HttpReply::text(500, "unavailable");
        }
        let rows = parse_dataselect(&req.body_text());
        let traces: Vec<Trace> = rows
            .iter()
            .map(|(nslc, t0, t1)| trace_covering(nslc, *t0, *t1, 1.0))
            .filter(|t| !t.data.is_empty())
            .collect();
        HttpReply::bytes(
            200,
            "application/vnd.fdsn.mseed",
            common::encode_traces(&traces),
        )
    }));
    let manual = Arc::new(ManualClock::new(100_000.0));
    let eng = Engine::spawn(test_config(), manual.clone());
    let events = eng.events();
    eng.send(common::connect(source(
        "mock",
        &sl.addr,
        &http.url,
        channels.clone(),
    )))
    .unwrap();
    eng.send(EngineCommand::SetVisible(
        channels.iter().map(|n| window(n, 0.0, 2_400.0)).collect(),
    ))
    .unwrap();

    let mut now = 100_000.0;
    let deadline = Instant::now() + Duration::from_secs(15);
    let filled = loop {
        if Instant::now() > deadline {
            break false;
        }
        let ready = channels.iter().all(|n| {
            eng.coverage(n, 0.0, 2_400.0)
                .unwrap()
                .iter()
                .all(|span| span.state == Coverage::Held)
        });
        if ready {
            break true;
        }
        now += 0.5;
        manual.set(now);
        std::thread::sleep(Duration::from_millis(30));
    };
    let snap = eng.inspect().unwrap();
    assert!(
        filled,
        "fails {} inspect {snap:?}",
        fails.load(Ordering::SeqCst)
    );
    assert!(
        fails.load(Ordering::SeqCst) >= 8,
        "expected a burst of failures, got {}",
        fails.load(Ordering::SeqCst)
    );
    let mut msgs = Vec::new();
    let rest = Instant::now() + Duration::from_millis(200);
    while Instant::now() < rest {
        msgs.extend(problems(&events));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(msgs.len(), 1, "problems should be folded: {msgs:?}");
    assert!(msgs[0].contains("archive"), "{}", msgs[0]);
    eng.shutdown();
}

const STREAMS_XML: &str = r#"<seedlink>
  <station name="NACB" network="TW">
    <stream location="" seedname="BHZ" type="D"/>
    <stream location="" seedname="HHZ" type="D"/>
  </station>
  <station name="ANMO" network="IU">
    <stream location="00" seedname="BHZ" type="D"/>
  </station>
  <station name="TATO" network="IU">
    <stream location="00" seedname="BHZ" type="D"/>
    <stream location="10" seedname="BHZ" type="D"/>
    <stream location="" seedname="BHZ" type="D"/>
  </station>
  <station name="WLF" network="GE">
    <stream location="" seedname="BHZ" type="D"/>
  </station>
</seedlink>"#;

#[test]
fn discovery_subscribes_only_the_taiwan_set() {
    let sl = MockSeedlink::spawn(Some(Ok(STREAMS_XML.into())), Vec::new());
    let stations = fixture("station.txt");
    let http = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("station") {
            HttpReply::bytes(200, "text/plain", stations.clone())
        } else {
            HttpReply::empty(204)
        }
    }));
    let eng = Engine::spawn(test_config(), clock(1_800_000_000.0));
    let events = eng.events();
    let src = common::seedlink_source("EarthScope", &sl.addr, &http.url, true, Vec::new());
    eng.send(common::connect(src)).unwrap();
    assert!(wait_until(Duration::from_secs(5), || {
        let snap = eng.inspect().unwrap();
        snap.subscribed.len() == 2 && snap.phase == LinkPhase::Connected
    }));
    let snap = eng.inspect().unwrap();
    assert!(snap.subscribed.iter().all(is_taiwan_stream));
    assert_eq!(
        snap.subscribed,
        vec![
            Nslc::new("IU", "TATO", "00", "BHZ"),
            Nslc::new("TW", "NACB", "", "BHZ"),
        ]
    );
    let cmds = sl.sessions().into_iter().flatten().collect::<Vec<_>>();
    let joined = cmds.join("\n");
    assert!(joined.contains("STATION NACB TW"), "{joined}");
    assert!(joined.contains("STATION TATO IU"), "{joined}");
    assert!(!joined.contains("ANMO"), "{joined}");
    assert!(!joined.contains("WLF"), "{joined}");
    assert!(!joined.contains("HHZ"), "{joined}");
    assert!(!joined.contains("10BHZ"), "{joined}");
    let updated = recv_matching(
        &events,
        Duration::from_secs(5),
        |ev| matches!(ev, EngineEvent::StationsUpdated { stations } if stations.iter().any(|s| s.id.sta == "TATO")),
    );
    assert!(updated.is_some(), "station.txt did not arrive");
    eng.shutdown();
}

#[test]
fn discovery_failure_uses_fallback_stations() {
    let sl = MockSeedlink::spawn(Some(Err(())), Vec::new());
    let http = MockHttp::spawn(Arc::new(|_| HttpReply::empty(204)));
    let eng = Engine::spawn(test_config(), clock(1_000_000.0));
    let events = eng.events();
    let src = common::seedlink_source("EarthScope", &sl.addr, &http.url, true, Vec::new());
    eng.send(common::connect(src)).unwrap();
    let mut expect = taiwan_fallback_streams();
    expect.sort();
    assert!(
        wait_until(Duration::from_secs(5), || {
            eng.inspect().unwrap().subscribed == expect
        }),
        "subscribed {:?}",
        eng.inspect().unwrap().subscribed
    );
    assert!(wait_until(Duration::from_secs(5), || {
        let cmds = sl.sessions().into_iter().flatten().collect::<Vec<_>>();
        let joined = cmds.join("\n");
        joined.contains("STATION KMNB TW") && joined.contains("STATION TATO IU")
    }));
    let updated = recv_matching(
        &events,
        Duration::from_secs(5),
        |ev| matches!(ev, EngineEvent::StationsUpdated { stations } if stations.is_empty()),
    );
    assert!(
        updated.is_some(),
        "HTTP 204 should be an empty station list"
    );
    eng.shutdown();
}

#[test]
fn shutdown_is_clean() {
    let sl = MockSeedlink::spawn(None, Vec::new());
    let http = quiet_http();
    let eng = Engine::spawn(test_config(), clock(0.0));
    eng.send(common::connect(source(
        "mock",
        &sl.addr,
        &http.url,
        vec![Nslc::new("TW", "NACB", "", "BHZ")],
    )))
    .unwrap();
    assert!(wait_until(Duration::from_secs(5), || {
        eng.inspect().unwrap().phase == LinkPhase::Connected
    }));
    eng.shutdown();
    assert!(eng.is_finished());
    assert!(wait_until(Duration::from_secs(2), || {
        sl.sessions().iter().any(|s| s.iter().any(|c| c == "BYE"))
    }));

    let started = Instant::now();
    {
        let idle = Engine::spawn(test_config(), clock(0.0));
        drop(idle);
    }
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn viewport_window_tracks_the_clock_and_clamps() {
    let clock = Arc::new(ManualClock::new(10_000.0));
    let eng = Engine::spawn(test_config(), Arc::clone(&clock) as Arc<dyn EngineClock>);
    let n = Nslc::new("TW", "NACB", "", "BHZ");
    let mut spec = ViewportSpec {
        id: "main".into(),
        rows: vec![RowSpec {
            nslc: n,
            kind: RowKind::Wave,
            spectro_window_s: None,
        }],
        window: TimeWindow::Live { span_s: 100.0 },
        px_width: 800.0,
        display: DisplayOptions::default(),
    };
    eng.send(EngineCommand::SetViewport(spec.clone())).unwrap();
    let w = eng.viewport_window("main").unwrap().unwrap();
    assert!((w.t0 - 9_900.0).abs() < 1e-9 && (w.t1 - 10_000.0).abs() < 1e-9);

    clock.set(10_040.0);
    let w = eng.viewport_window("main").unwrap().unwrap();
    assert!((w.t1 - 10_040.0).abs() < 1e-9);
    assert!((w.span() - 100.0).abs() < 1e-9);

    spec.window = TimeWindow::Fixed {
        t0: 20_000.0,
        t1: 20_500.0,
    };
    eng.send(EngineCommand::SetViewport(spec)).unwrap();
    let w = eng.viewport_window("main").unwrap().unwrap();
    assert!((w.t1 - 10_040.0).abs() < 1e-6);
    assert!((w.span() - 500.0).abs() < 1e-6);

    eng.send(EngineCommand::RemoveViewport("main".into()))
        .unwrap();
    assert!(eng.viewport_window("main").unwrap().is_none());
    eng.shutdown();
}

#[test]
fn set_viewport_pushes_one_frame() {
    let clock = Arc::new(ManualClock::new(10_000.0));
    let eng = Engine::spawn(test_config(), Arc::clone(&clock) as Arc<dyn EngineClock>);
    let events = eng.events();
    eng.send(EngineCommand::SetViewport(ViewportSpec {
        id: "main".into(),
        rows: vec![RowSpec {
            nslc: Nslc::new("TW", "NACB", "", "BHZ"),
            kind: RowKind::Wave,
            spectro_window_s: None,
        }],
        window: TimeWindow::Live { span_s: 60.0 },
        px_width: 400.0,
        display: DisplayOptions::default(),
    }))
    .unwrap();
    let frame = recv_matching(&events, Duration::from_secs(2), |ev| {
        matches!(ev, EngineEvent::Frame(_))
    })
    .expect("frame");
    let EngineEvent::Frame(bytes) = frame else {
        panic!("not a frame");
    };
    let (meta, _) = decode_frame(&bytes).unwrap();
    assert_eq!(meta.viewport, "main");
    assert!((meta.t1 - 10_000.0).abs() < 1e-6);
    assert!((meta.t0 - 9_940.0).abs() < 1e-6);
    assert!(meta.ticks.iter().all(|tick| tick.t <= meta.now + 1e-3));
    eng.shutdown();
}

fn merged(ranges: &[(f64, f64)]) -> Vec<(f64, f64)> {
    if ranges.is_empty() {
        return Vec::new();
    }
    let mut ordered = ranges.to_vec();
    ordered.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = vec![ordered[0]];
    for (start, end) in ordered.into_iter().skip(1) {
        let last = out.last_mut().unwrap();
        if start <= last.1 + 1.0 {
            last.1 = last.1.max(end);
        } else {
            out.push((start, end));
        }
    }
    out
}

#[test]
fn set_helicorder_fetches_the_span_and_fills_frames() {
    let now = 1_700_000_000.0_f64;
    let line_s = 300.0_f64;
    let lines = 4i64;
    let l_last = (now / line_s).floor() as i64;
    let t_first = (l_last - lines + 1) as f64 * line_s;
    let nslc = Nslc::new("TW", "NACB", "", "BHZ");
    let ranges = Arc::new(Mutex::new(Vec::<(f64, f64)>::new()));
    let recorded = Arc::clone(&ranges);
    let sl = MockSeedlink::spawn(None, Vec::new());
    let http = MockHttp::spawn(Arc::new(move |req| {
        if !req.target.contains("dataselect") {
            return HttpReply::empty(204);
        }
        let rows = parse_dataselect(&req.body_text());
        if let Ok(mut guard) = recorded.lock() {
            guard.extend(rows.iter().map(|(_, t0, t1)| (*t0, *t1)));
        }
        let traces: Vec<Trace> = rows
            .iter()
            .map(|(n, t0, t1)| trace_covering(n, *t0, *t1, 1.0))
            .filter(|t| !t.data.is_empty())
            .collect();
        if traces.is_empty() {
            HttpReply::empty(204)
        } else {
            HttpReply::bytes(
                200,
                "application/vnd.fdsn.mseed",
                common::encode_traces(&traces),
            )
        }
    }));
    let clock = Arc::new(ManualClock::new(now));
    let eng = Engine::spawn(test_config(), Arc::clone(&clock) as Arc<dyn EngineClock>);
    let events = eng.events();
    eng.send(common::connect(source(
        "mock",
        &sl.addr,
        &http.url,
        vec![nslc.clone()],
    )))
    .unwrap();
    eng.send(EngineCommand::SetHelicorder(HelicorderSpec {
        id: "heli".into(),
        nslc: nslc.clone(),
        line_s,
        lines: lines as u32,
        end: None,
        px_width: 64.0,
        display: DisplayOptions::default(),
        kind: RowKind::Wave,
        spectro_window_s: None,
    }))
    .unwrap();
    assert!(
        wait_until(Duration::from_secs(5), || {
            let got = ranges.lock().unwrap().clone();
            let cover = merged(&got);
            cover.len() == 1 && cover[0].0 <= t_first + 1.0 && cover[0].1 >= now - 180.0 - 1.0
        }),
        "requests {:?} expected {t_first}..{}",
        ranges.lock().unwrap(),
        now - 180.0
    );
    clock.set(now + 1.0);
    let frame = recv_matching(&events, Duration::from_secs(3), |ev| {
        let EngineEvent::Frame(bytes) = ev else {
            return false;
        };
        decode_frame(bytes)
            .ok()
            .is_some_and(|(_, samples)| samples.iter().any(|v| v.is_finite()))
    });
    let Some(EngineEvent::Frame(bytes)) = frame else {
        panic!("no filled helicorder frame");
    };
    let (meta, _) = decode_frame(&bytes).unwrap();
    let heli = meta.helicorder.expect("helicorder meta");
    assert_eq!(meta.viewport, "heli");
    assert_eq!(heli.lines.len(), 4);
    assert!((heli.lines[0] - t_first).abs() < 1e-3);
    let last = *heli.lines.last().unwrap();
    assert!(last <= meta.now && meta.now < last + line_s);
    assert_eq!(heli.now_line, Some(3));
    eng.shutdown();
}

#[test]
fn spectrogram_viewport_fills_from_mock_fdsn() {
    let now = 1_700_000_000.0_f64;
    let t0 = now - 2_000.0;
    let t1 = now - 500.0;
    let nslc = Nslc::new("TW", "NACB", "", "BHZ");
    let ranges = Arc::new(Mutex::new(Vec::<(f64, f64)>::new()));
    let recorded = Arc::clone(&ranges);
    let sl = MockSeedlink::spawn(None, Vec::new());
    let http = MockHttp::spawn(Arc::new(move |req| {
        if !req.target.contains("dataselect") {
            return HttpReply::empty(204);
        }
        let rows = parse_dataselect(&req.body_text());
        if let Ok(mut guard) = recorded.lock() {
            guard.extend(rows.iter().map(|(_, a, b)| (*a, *b)));
        }
        let traces: Vec<Trace> = rows
            .iter()
            .map(|(n, a, b)| trace_covering(n, *a, *b, 20.0))
            .filter(|trace| !trace.data.is_empty())
            .collect();
        if traces.is_empty() {
            HttpReply::empty(204)
        } else {
            HttpReply::bytes(
                200,
                "application/vnd.fdsn.mseed",
                common::encode_traces(&traces),
            )
        }
    }));
    let clock = Arc::new(ManualClock::new(now));
    let eng = Engine::spawn(test_config(), Arc::clone(&clock) as Arc<dyn EngineClock>);
    let events = eng.events();
    eng.send(common::connect(source(
        "mock",
        &sl.addr,
        &http.url,
        vec![nslc.clone()],
    )))
    .unwrap();
    eng.send(EngineCommand::SetViewport(ViewportSpec {
        id: "spec".into(),
        rows: vec![RowSpec {
            nslc: nslc.clone(),
            kind: RowKind::Spectrogram,
            spectro_window_s: None,
        }],
        window: TimeWindow::Fixed { t0, t1 },
        px_width: 400.0,
        display: DisplayOptions::default(),
    }))
    .unwrap();
    assert!(
        wait_until(Duration::from_secs(5), || {
            let got = ranges.lock().unwrap().clone();
            let cover = merged(&got);
            cover
                .iter()
                .any(|(a, b)| *a <= t0 - 8.0 + 1.0 && *b >= t1 + 8.0 - 1.0)
        }),
        "requests {:?}",
        ranges.lock().unwrap()
    );
    clock.set(now + 1.0);
    let frame = recv_matching(&events, Duration::from_secs(5), |ev| {
        let EngineEvent::Frame(bytes) = ev else {
            return false;
        };
        decode_frame(bytes).ok().is_some_and(|(meta, samples)| {
            meta.viewport == "spec"
                && meta.rows.first().is_some_and(|row| {
                    row.mode == "spectrogram"
                        && row.grid.as_ref().is_some_and(|grid| grid.has_payload)
                })
                && samples.iter().any(|sample| sample.is_finite())
        })
    });
    let Some(EngineEvent::Frame(bytes)) = frame else {
        panic!("no filled spectrogram frame");
    };
    let (meta, _) = decode_frame(&bytes).unwrap();
    let grid = meta.rows[0].grid.as_ref().unwrap();
    assert!((grid.f_max - 10.0).abs() < 1e-6);
    // The default 5 s window at 20 Hz is 100 samples, zero-padded to 128: 64 bins.
    assert_eq!(grid.bins, 64);
    eng.shutdown();
}

#[test]
fn spectra_and_particle_rows_fill_from_mock_fdsn() {
    let now = 1_700_000_000.0_f64;
    let t0 = now - 400.0;
    let t1 = now - 220.0;
    let vertical = Nslc::new("TW", "NACB", "", "BHZ");
    let north = Nslc::new("TW", "NACB", "", "BHN");
    let east = Nslc::new("TW", "NACB", "", "BHE");
    let ranges = Arc::new(Mutex::new(Vec::<String>::new()));
    let recorded = Arc::clone(&ranges);
    let sl = MockSeedlink::spawn(None, Vec::new());
    let http = MockHttp::spawn(Arc::new(move |req| {
        if !req.target.contains("dataselect") {
            return HttpReply::empty(204);
        }
        let rows = parse_dataselect(&req.body_text());
        if let Ok(mut guard) = recorded.lock() {
            guard.extend(rows.iter().map(|(n, a, b)| format!("{} {a} {b}", n.cha)));
        }
        let traces: Vec<Trace> = rows
            .iter()
            .map(|(n, a, b)| trace_covering(n, *a, *b, 20.0))
            .filter(|trace| !trace.data.is_empty())
            .collect();
        if traces.is_empty() {
            HttpReply::empty(204)
        } else {
            HttpReply::bytes(
                200,
                "application/vnd.fdsn.mseed",
                common::encode_traces(&traces),
            )
        }
    }));
    let clock = Arc::new(ManualClock::new(now));
    let eng = Engine::spawn(test_config(), Arc::clone(&clock) as Arc<dyn EngineClock>);
    let events = eng.events();
    eng.send(common::connect(source(
        "mock",
        &sl.addr,
        &http.url,
        vec![vertical.clone(), north, east],
    )))
    .unwrap();
    eng.send(EngineCommand::SetViewport(ViewportSpec {
        id: "plots".into(),
        rows: vec![
            RowSpec {
                nslc: vertical.clone(),
                kind: RowKind::Spectra,
                spectro_window_s: None,
            },
            RowSpec {
                nslc: vertical,
                kind: RowKind::ParticleMotion,
                spectro_window_s: None,
            },
        ],
        window: TimeWindow::Fixed { t0, t1 },
        px_width: 400.0,
        display: DisplayOptions::default(),
    }))
    .unwrap();
    assert!(
        wait_until(Duration::from_secs(5), || {
            let got = ranges.lock().unwrap();
            ["BHZ", "BHN", "BHE"]
                .iter()
                .all(|cha| got.iter().any(|line| line.starts_with(cha)))
        }),
        "requests {:?}",
        ranges.lock().unwrap()
    );
    clock.set(now + 1.0);
    let frame = recv_matching(&events, Duration::from_secs(5), |ev| {
        let EngineEvent::Frame(bytes) = ev else {
            return false;
        };
        decode_frame(bytes).ok().is_some_and(|(meta, samples)| {
            meta.viewport == "plots"
                && meta.rows.len() == 2
                && meta.rows[0].mode == "xy"
                && meta.rows[0]
                    .xy
                    .as_ref()
                    .is_some_and(|xy| xy.kind == "spectra")
                && meta.rows[0].count > 0
                && meta.rows[1].mode == "xy"
                && meta.rows[1]
                    .xy
                    .as_ref()
                    .is_some_and(|xy| xy.kind == "particle" && xy.missing.is_empty())
                && meta.rows[1].count > 0
                && samples.iter().any(|sample| sample.is_finite())
        })
    });
    let Some(EngineEvent::Frame(_)) = frame else {
        panic!("no filled spectra and particle frame");
    };
    eng.shutdown();
}

#[test]
fn connect_sources_streams_multiple_seedlinks_concurrently() {
    let now = 1_700_000_200.0;
    let a = Nslc::new("TW", "NACB", "", "BHZ");
    let b = Nslc::new("GE", "APE", "", "BHZ");
    let trace_a = trace_covering(&a, now - 10.0, now - 8.0, 20.0);
    let trace_b = trace_covering(&b, now - 10.0, now - 8.0, 20.0);
    let sl_a = MockSeedlink::spawn(None, sl_packets(&common::encode_traces(&[trace_a]), 1));
    let sl_b = MockSeedlink::spawn(None, sl_packets(&common::encode_traces(&[trace_b]), 1));

    let eng = Engine::spawn(test_config(), clock(now));
    let events = eng.events();

    eng.send(EngineCommand::ConnectSources(vec![
        DataSourceConfig {
            id: "sl-a".into(),
            name: "SourceA".into(),
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            auto_connect: true,
            endpoint: sl_a.addr.clone(),
            fdsn: String::new(),
            discover_taiwan: false,
            filter: String::new(),
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: true,
            streams: vec![a.clone()],
        },
        DataSourceConfig {
            id: "sl-b".into(),
            name: "SourceB".into(),
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            auto_connect: true,
            endpoint: sl_b.addr.clone(),
            fdsn: String::new(),
            discover_taiwan: false,
            filter: String::new(),
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: true,
            streams: vec![b.clone()],
        },
    ]))
    .unwrap();

    assert!(
        wait_until(Duration::from_secs(5), || {
            eng.samples(&a).unwrap_or(0) > 0 && eng.samples(&b).unwrap_or(0) > 0
        }),
        "expected samples from both SeedLink sources (a={}, b={})",
        eng.samples(&a).unwrap_or(0),
        eng.samples(&b).unwrap_or(0)
    );

    let both_connected = recv_matching(&events, Duration::from_secs(5), |ev| {
        matches!(ev, EngineEvent::SourcesStatus(list)
            if list.len() == 2 && list.iter().all(|s| s.phase == "connected"))
    });
    assert!(both_connected.is_some(), "expected both sources connected");
    let snap = eng.inspect().unwrap();
    assert_eq!(snap.source, "SourceA +1");
    assert_eq!(snap.phase, LinkPhase::Connected);
    eng.shutdown();
}

#[test]
fn same_host_seedlink_sources_multiplex_over_one_connection() {
    let now = 1_700_000_200.0;
    let a = Nslc::new("TW", "NACB", "", "BHZ");
    let b = Nslc::new("TW", "YULB", "", "BHZ");
    let trace_a = trace_covering(&a, now - 10.0, now - 8.0, 20.0);
    let trace_b = trace_covering(&b, now - 10.0, now - 8.0, 20.0);
    let info_xml = r#"<?xml version="1.0"?>
<seedlink>
  <station name="NACB" network="TW"><stream location="" seedname="BHZ" type="D"/></station>
  <station name="YULB" network="TW"><stream location="" seedname="BHZ" type="D"/></station>
</seedlink>"#
        .to_string();
    let sl = MockSeedlink::spawn(
        Some(Ok(info_xml)),
        sl_packets(&common::encode_traces(&[trace_a, trace_b]), 1),
    );

    let eng = Engine::spawn(test_config(), clock(now));
    let events = eng.events();

    eng.send(EngineCommand::ConnectSources(vec![
        DataSourceConfig {
            id: "sl-1".into(),
            name: "SameHostA".into(),
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            auto_connect: true,
            endpoint: sl.addr.clone(),
            fdsn: String::new(),
            discover_taiwan: false,
            filter: "TW.NACB..BHZ".into(),
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: true,
            streams: Vec::new(),
        },
        DataSourceConfig {
            id: "sl-2".into(),
            name: "SameHostB".into(),
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            auto_connect: true,
            endpoint: sl.addr.clone(),
            fdsn: String::new(),
            discover_taiwan: false,
            filter: "TW.YULB..BHZ".into(),
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: true,
            streams: Vec::new(),
        },
    ]))
    .unwrap();

    assert!(
        wait_until(Duration::from_secs(5), || {
            eng.samples(&a).unwrap_or(0) > 0 && eng.samples(&b).unwrap_or(0) > 0
        }),
        "expected packets for both sources over one multiplexed connection"
    );
    let both_connected = recv_matching(&events, Duration::from_secs(5), |ev| {
        matches!(ev, EngineEvent::SourcesStatus(list)
            if list.len() == 2 && list.iter().all(|s| s.phase == "connected"))
    });
    assert!(both_connected.is_some(), "expected both sources connected");

    let sessions = sl.sessions();
    // Single TCP connection total: INFO STREAMS + STATION NACB + STATION YULB + END!
    assert_eq!(
        sessions.len(),
        1,
        "two sources on the same host must share ONE TCP session (got {sessions:?})"
    );
    let cmds = &sessions[0];
    assert_eq!(
        cmds.iter().filter(|c| c.as_str() == "INFO STREAMS").count(),
        1,
        "must issue INFO STREAMS at most once for shared host: {cmds:?}"
    );
    assert!(cmds.iter().any(|c| c == "STATION NACB TW"), "{cmds:?}");
    assert!(cmds.iter().any(|c| c == "STATION YULB TW"), "{cmds:?}");
    eng.shutdown();
}

#[test]
fn rapid_subscribe_changes_coalesce_into_single_reconnect() {
    let now = 1_700_000_200.0;
    let n1 = Nslc::new("TW", "NACB", "", "BHZ");
    let n2 = Nslc::new("TW", "YULB", "", "BHZ");
    let n3 = Nslc::new("TW", "SSLB", "", "BHZ");
    let n4 = Nslc::new("TW", "TPUB", "", "BHZ");
    let trace = trace_covering(&n1, now - 10.0, now - 8.0, 20.0);
    let sl = MockSeedlink::spawn(None, sl_packets(&common::encode_traces(&[trace]), 1));
    let http = quiet_http();

    let mut cfg = test_config();
    cfg.subscribe_debounce = Duration::from_millis(200);
    let eng = Engine::spawn(cfg, clock(now));
    eng.send(common::connect(source(
        "sl",
        &sl.addr,
        &http.url,
        vec![n1.clone()],
    )))
    .unwrap();
    assert!(wait_until(Duration::from_secs(5), || {
        eng.samples(&n1).unwrap_or(0) > 0
    }));
    assert_eq!(sl.sessions().len(), 1);

    // Three rapid Subscribe commands within the debounce window must coalesce into ONE reconnect.
    eng.send(EngineCommand::Subscribe(vec![n2.clone()]))
        .unwrap();
    eng.send(EngineCommand::Subscribe(vec![n3.clone()]))
        .unwrap();
    eng.send(EngineCommand::Subscribe(vec![n4.clone()]))
        .unwrap();

    assert!(
        wait_until(Duration::from_secs(5), || sl.sessions().len() >= 2),
        "expected debounced reconnect"
    );
    std::thread::sleep(Duration::from_millis(250));
    let sessions = sl.sessions();
    assert_eq!(
        sessions.len(),
        2,
        "rapid subscribes should coalesce into 1 reconnect (got {} sessions: {sessions:?})",
        sessions.len()
    );
    let second = &sessions[1];
    assert!(second.iter().any(|c| c == "STATION YULB TW"), "{second:?}");
    assert!(second.iter().any(|c| c == "STATION SSLB TW"), "{second:?}");
    assert!(second.iter().any(|c| c == "STATION TPUB TW"), "{second:?}");
    eng.shutdown();
}

#[test]
fn search_available_streams_finds_unsubscribed_server_station_and_subscribes() {
    let now = 1_700_000_200.0;
    let nacb = Nslc::new("TW", "NACB", "", "BHZ");
    let majo_z = Nslc::new("IU", "MAJO", "00", "BHZ");
    let trace = trace_covering(&nacb, now - 10.0, now - 8.0, 20.0);
    let info_xml = r#"<?xml version="1.0"?>
<seedlink>
  <station name="NACB" network="TW"><stream location="" seedname="BHZ" type="D"/></station>
  <station name="MAJO" network="IU">
    <stream location="00" seedname="BH1" type="D"/>
    <stream location="00" seedname="BHZ" type="D"/>
  </station>
</seedlink>"#
        .to_string();
    let sl = MockSeedlink::spawn(
        Some(Ok(info_xml)),
        sl_packets(&common::encode_traces(&[trace]), 1),
    );
    let mut cfg = test_config();
    cfg.subscribe_debounce = Duration::from_millis(50);
    let eng = Engine::spawn(cfg, clock(now));
    eng.send(EngineCommand::ConnectSources(vec![DataSourceConfig {
        id: "sl".into(),
        name: "EarthScope".into(),
        protocol: SourceProtocol::Seedlink,
        enabled: true,
        auto_connect: true,
        endpoint: sl.addr.clone(),
        fdsn: String::new(),
        discover_taiwan: true,
        filter: String::new(),
        poll_secs: 10,
        use_seedlink: true,
        use_fdsn: true,
        streams: Vec::new(),
    }]))
    .unwrap();

    assert!(wait_until(Duration::from_secs(5), || {
        eng.samples(&nacb).unwrap_or(0) > 0
    }));

    let found = eng.search_available_streams("majo".into(), 20).unwrap();
    assert_eq!(
        found,
        vec![Nslc::new("IU", "MAJO", "00", "BH1"), majo_z.clone()]
    );
    // Already-subscribed TW.NACB..BHZ is excluded from unsubscribed server matches.
    assert!(
        eng.search_available_streams("NACB".into(), 20)
            .unwrap()
            .is_empty()
    );

    eng.send(EngineCommand::Subscribe(vec![majo_z.clone()]))
        .unwrap();
    assert!(
        wait_until(Duration::from_secs(5), || {
            sl.sessions()
                .get(1)
                .is_some_and(|cmds| cmds.iter().any(|c| c == "STATION MAJO IU"))
        }),
        "expected debounced reconnect subscribing IU.MAJO: {:?}",
        sl.sessions()
    );
    eng.shutdown();
}

/// Real EarthScope ring server and FDSN. Needs the network.
#[test]
#[ignore = "talks to rtserve.earthscope.org and service.earthscope.org"]
fn live_earthscope_last_three_hours() {
    let clock: Arc<dyn EngineClock> = qn_net::NetClock::system();
    let eng = Engine::spawn(EngineConfig::default(), Arc::clone(&clock));
    let events = eng.events();
    eng.send(EngineCommand::ConnectSources(vec![
        qn_engine::sources::earthscope_source(),
    ]))
    .unwrap();
    let channels = taiwan_bhz();
    let started = Instant::now();
    let deadline = started + Duration::from_secs(180);
    let mut armed = false;
    let mut window_t0 = 0.0;
    let mut stable = 0u32;
    let mut last_requests = u64::MAX;
    while Instant::now() < deadline {
        let snap = eng.inspect().expect("inspect");
        if !armed && !snap.subscribed.is_empty() {
            window_t0 = snap.now - 3.0 * 3600.0;
            let t1 = snap.now + 600.0;
            eng.send(EngineCommand::SetVisible(
                channels.iter().map(|n| window(n, window_t0, t1)).collect(),
            ))
            .expect("visible");
            armed = true;
        }
        let snap = eng.inspect().expect("inspect");
        let blocked = armed
            && channels.iter().any(|n| {
                eng.coverage(n, window_t0, snap.now)
                    .unwrap_or_default()
                    .iter()
                    .any(|span| matches!(span.state, Coverage::Loading | Coverage::Failed))
            });
        let idle = armed
            && snap.phase == LinkPhase::Connected
            && snap.in_flight == 0
            && snap.requests_issued > 0
            && snap.requests_issued == last_requests
            && !blocked;
        stable = if idle { stable + 1 } else { 0 };
        last_requests = snap.requests_issued;
        if stable >= 4 {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }

    let snap = eng.inspect().expect("inspect");
    let now = snap.now;
    let grace = FetchLimits::default().live_grace_secs;
    println!(
        "live earthscope: elapsed {:.1}s, requests {}, phase {:?}, subscribed {}",
        started.elapsed().as_secs_f64(),
        snap.requests_issued,
        snap.phase,
        snap.subscribed.len()
    );
    let mut msgs = Vec::new();
    while let Ok(ev) = events.try_recv() {
        if let EngineEvent::Problem { message } = ev {
            msgs.push(message);
        }
    }
    if !msgs.is_empty() {
        println!("problems ({}):", msgs.len());
        for msg in msgs.iter().take(8) {
            println!("  {msg}");
        }
    }
    let mut with_archive = 0usize;
    let client =
        qn_net::FdsnClient::new_with_timeout(qn_net::EARTHSCOPE_FDSN, Duration::from_secs(90));
    for n in &channels {
        let spans = eng.coverage(n, window_t0, now).unwrap_or_default();
        let held = seconds(&spans, Coverage::Held);
        let empty = seconds(&spans, Coverage::Empty);
        let failed = seconds(&spans, Coverage::Failed);
        let awaiting = seconds(&spans, Coverage::AwaitingLive);
        println!(
            "{n}  held={held:.1}s empty={empty:.1}s failed={failed:.1}s awaiting={awaiting:.1}s requests={}",
            snap.requests_issued
        );
        for span in spans
            .iter()
            .filter(|span| span.state != Coverage::Held && span.t1 - span.t0 >= 1.0)
        {
            println!(
                "  {n} {:?} {:.1}s ending {:.1}s before now",
                span.state,
                span.t1 - span.t0,
                now - span.t1
            );
        }
        assert!(failed == 0.0, "{n} failed {failed:.1}s");
        let older_end = now - grace;
        // A server gap is Empty. Confirm each such span with dataselect, and
        // require Held to cover every sample the server actually returned.
        for span in spans.iter().filter(|span| {
            span.state == Coverage::Empty && span.t1 - span.t0 >= 1.0 && span.t0 < older_end
        }) {
            let a = span.t0.max(window_t0);
            let b = span.t1.min(older_end);
            if b - a < 1.0 {
                continue;
            }
            let got = client
                .dataselect(&[qn_net::DataRequest::from_nslc(n, a, b)])
                .unwrap_or_else(|e| panic!("{n} dataselect {a}..{b}: {e}"));
            let samples = count_samples_in(&got, a, b);
            assert!(
                samples == 0,
                "{n} Empty {:.1}s but dataselect returned {samples} samples",
                b - a
            );
        }
        let archive = client
            .dataselect(&[qn_net::DataRequest::from_nslc(n, window_t0, older_end)])
            .unwrap_or_else(|e| panic!("{n} dataselect archive: {e}"));
        let mut server_samples = 0usize;
        for trace in &archive {
            for i in 0..trace.len() {
                let ts = trace.time_at(i);
                if ts < window_t0 || ts >= older_end {
                    continue;
                }
                server_samples += 1;
                let half = 0.5 / trace.rate.max(1.0);
                let covered = spans.iter().any(|span| {
                    span.state == Coverage::Held && ts + half >= span.t0 && ts - half < span.t1
                });
                assert!(
                    covered,
                    "{n} server sample at {ts} is not Held (held={held:.1}s empty={empty:.1}s)"
                );
            }
        }
        if server_samples > 0 {
            with_archive += 1;
        }
    }
    assert!(with_archive > 0, "no channel had archived data");
    eng.shutdown();
}

#[test]
fn custom_seedlink_channels_remain_visible_when_fdsn_fails_or_omits_them() {
    let now = 1_700_000_300.0;
    let custom_z = Nslc::new("AS", "TAO1", "00", "EHZ");
    let custom_n = Nslc::new("AS", "TAO1", "00", "EHN");
    let sl = MockSeedlink::spawn(None, Vec::new());

    // Paired FDSN endpoint returns HTTP 500 (or is malformed/unreachable):
    // subscribed SeedLink streams must still appear in `StationsUpdated`.
    let bad_http = MockHttp::spawn(Arc::new(|_| {
        HttpReply::text(500, "station metadata unavailable")
    }));

    let eng = Engine::spawn(test_config(), clock(now));
    let events = eng.events();

    eng.send(EngineCommand::ConnectSources(vec![DataSourceConfig {
        id: "exptech".into(),
        name: "ExpTech Studio".into(),
        protocol: SourceProtocol::Seedlink,
        enabled: true,
        auto_connect: true,
        endpoint: sl.addr.clone(),
        fdsn: bad_http.url.clone(),
        discover_taiwan: false,
        filter: String::new(),
        poll_secs: 10,
        use_seedlink: true,
        use_fdsn: true,
        streams: vec![custom_z.clone(), custom_n.clone()],
    }]))
    .unwrap();

    let got = recv_matching(&events, Duration::from_secs(5), |ev| {
        matches!(
            ev,
            EngineEvent::StationsUpdated { stations }
                if stations.iter().any(|st| {
                    st.id.net == "AS"
                        && st.id.sta == "TAO1"
                        && st.channels.iter().any(|c| c.loc == "00" && c.cha == "EHZ")
                        && st.channels.iter().any(|c| c.loc == "00" && c.cha == "EHN")
                })
        )
    });
    assert!(
        got.is_some(),
        "custom SeedLink channels vanished when paired FDSN metadata failed"
    );

    // Wait for the failing FDSN response to settle and verify the channels are NOT wiped out.
    let _ = recv_matching(
        &events,
        Duration::from_secs(3),
        |ev| matches!(ev, EngineEvent::Problem { message } if message.contains("station metadata")),
    );
    let after = recv_matching(&events, Duration::from_millis(500), |ev| {
        matches!(ev, EngineEvent::StationsUpdated { .. })
    });
    if let Some(EngineEvent::StationsUpdated { stations }) = after {
        assert!(
            stations
                .iter()
                .any(|st| st.id.net == "AS" && st.id.sta == "TAO1" && st.channels.len() == 2),
            "channels disappeared after FDSN failure: {stations:?}"
        );
    }

    eng.shutdown();
}

#[test]
fn test_source_connection_rejects_invalid_or_failing_paired_fdsn() {
    let info_xml = Some(Ok("<seedlink><station name=\"TAO1\" network=\"XX\">\
         <stream location=\"00\" seedname=\"EHZ\" type=\"D\"/>\
         </station></seedlink>"
        .to_string()));
    let sl = MockSeedlink::spawn(info_xml, Vec::new());
    let bad_url = qn_engine::test_source_connection(
        &DataSourceConfig {
            id: "bad-url".into(),
            name: "Bad URL".into(),
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            auto_connect: true,
            endpoint: sl.addr.clone(),
            fdsn: "https:fdsn.exptech.dev".into(),
            discover_taiwan: false,
            filter: String::new(),
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: true,
            streams: Vec::new(),
        },
        Duration::from_secs(3),
    );
    assert!(!bad_url.ok, "malformed paired FDSN URL must fail probe");
    assert!(
        bad_url.detail.contains("http:// or https://"),
        "{bad_url:?}"
    );

    let bad_http = MockHttp::spawn(Arc::new(|_| HttpReply::text(500, "down")));
    let bad_server = qn_engine::test_source_connection(
        &DataSourceConfig {
            id: "bad-fdsn".into(),
            name: "Bad FDSN".into(),
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            auto_connect: true,
            endpoint: sl.addr.clone(),
            fdsn: bad_http.url.clone(),
            discover_taiwan: false,
            filter: String::new(),
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: true,
            streams: Vec::new(),
        },
        Duration::from_secs(3),
    );
    assert!(
        !bad_server.ok,
        "unreachable/500 paired FDSN must fail probe"
    );
    assert!(bad_server.detail.contains("FDSN"), "{bad_server:?}");
}

#[test]
fn dual_sources_same_station_first_arrival_wins_and_fails_over() {
    let now = 1_700_000_400.0_f64;
    let tato = Nslc::new("IU", "TATO", "00", "BHZ");
    let rate = 20.0_f64;
    let t0 = now - 10.0;
    let t1 = now - 6.0;
    let t2 = now - 2.0;

    // Fast source delivers [t0..t1) with amplitude 10.0, then stops (simulating drop/lag).
    let n_half = ((t1 - t0) * rate).round() as usize;
    let fast_trace = Trace::new(tato.clone(), t0, rate, vec![10.0; n_half]);

    // Backup source delivers overlapping [t0..t1) with amplitude 99.0 (duplicate -> dropped)
    // AND failover segment [t1..t2) with amplitude 20.0 (uncovered -> accepted).
    let backup_dup = Trace::new(tato.clone(), t0, rate, vec![99.0; n_half]);
    let backup_new = Trace::new(tato.clone(), t1, rate, vec![20.0; n_half]);

    let sl_fast = MockSeedlink::spawn(None, sl_packets(&common::encode_traces(&[fast_trace]), 1));
    let sl_backup = MockSeedlink::spawn(
        None,
        sl_packets(&common::encode_traces(&[backup_dup, backup_new]), 1),
    );

    let eng = Engine::spawn(test_config(), clock(now));

    // Start fast source first so its [t0..t1) arrives first, then verify both sources can run together.
    eng.send(EngineCommand::ConnectSources(vec![DataSourceConfig {
        id: "fast".into(),
        name: "FastSource".into(),
        protocol: SourceProtocol::Seedlink,
        enabled: true,
        auto_connect: true,
        endpoint: sl_fast.addr.clone(),
        fdsn: String::new(),
        discover_taiwan: false,
        filter: String::new(),
        poll_secs: 10,
        use_seedlink: true,
        use_fdsn: true,
        streams: vec![tato.clone()],
    }]))
    .unwrap();

    assert!(
        wait_until(Duration::from_secs(5), || {
            eng.coverage(&tato, t0, t1)
                .is_ok_and(|spans| spans.iter().any(|s| s.state == Coverage::Held))
        }),
        "fast source did not deliver [t0..t1)"
    );

    // Connect both sources simultaneously on the same station.
    eng.send(EngineCommand::ConnectSources(vec![
        DataSourceConfig {
            id: "fast".into(),
            name: "FastSource".into(),
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            auto_connect: true,
            endpoint: sl_fast.addr.clone(),
            fdsn: String::new(),
            discover_taiwan: false,
            filter: String::new(),
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: true,
            streams: vec![tato.clone()],
        },
        DataSourceConfig {
            id: "backup".into(),
            name: "BackupSource".into(),
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            auto_connect: true,
            endpoint: sl_backup.addr.clone(),
            fdsn: String::new(),
            discover_taiwan: false,
            filter: String::new(),
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: true,
            streams: vec![tato.clone()],
        },
    ]))
    .unwrap();

    assert!(
        wait_until(Duration::from_secs(5), || {
            eng.coverage(&tato, t0, t2).is_ok_and(|spans| {
                spans
                    .iter()
                    .filter(|s| s.state == Coverage::Held)
                    .map(|s| s.t1 - s.t0)
                    .sum::<f64>()
                    >= (t2 - t0) - 0.5
            })
        }),
        "backup source did not seamlessly fill failover range [t1..t2)"
    );

    eng.shutdown();
}

#[test]
fn fdsn_only_source_supplies_coords_without_seedlink_and_respects_priority_order() {
    let nacb = Nslc::new("TW", "NACB", "", "BHZ");
    let now = 1_700_000_000.0_f64;

    let trace = Trace::new(nacb.clone(), now - 5.0, 20.0, vec![1.0; 20]);
    let sl_stream = MockSeedlink::spawn(None, sl_packets(&common::encode_traces(&[trace]), 1));
    let sl_unused = MockSeedlink::spawn(None, Vec::new());

    let fdsn_primary = MockHttp::spawn(Arc::new(|req| {
        if req.target.contains("/fdsnws/station/") {
            HttpReply::text(
                200,
                "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\nTW|NACB||BHZ|24.1730|121.5950|130|0|0|-90|Primary||||20|2000-01-01T00:00:00|\n",
            )
        } else {
            HttpReply::empty(204)
        }
    }));
    let fdsn_secondary = MockHttp::spawn(Arc::new(|req| {
        if req.target.contains("/fdsnws/station/") {
            HttpReply::text(
                200,
                "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\nTW|NACB||BHZ|24.9999|121.9999|10|0|0|-90|Secondary||||20|2000-01-01T00:00:00|\n",
            )
        } else {
            HttpReply::empty(204)
        }
    }));

    let eng = Engine::spawn(test_config(), clock(now));
    // Source 0: FDSN-only (use_seedlink=false, use_fdsn=true) ranked #1.
    // Source 1: SeedLink+FDSN ranked #2.
    eng.send(EngineCommand::ReconnectSources(vec![
        DataSourceConfig {
            id: "fdsn-only-1".into(),
            name: "PrimaryFdsn".into(),
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            auto_connect: true,
            endpoint: sl_unused.addr.clone(),
            fdsn: fdsn_primary.url.clone(),
            discover_taiwan: false,
            filter: String::new(),
            poll_secs: 10,
            use_seedlink: false,
            use_fdsn: true,
            streams: Vec::new(),
        },
        DataSourceConfig {
            id: "stream-2".into(),
            name: "StreamAndFdsn".into(),
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            auto_connect: true,
            endpoint: sl_stream.addr.clone(),
            fdsn: fdsn_secondary.url.clone(),
            discover_taiwan: false,
            filter: String::new(),
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: true,
            streams: vec![nacb.clone()],
        },
    ]))
    .unwrap();

    let mut matched_primary = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(EngineEvent::StationsUpdated { stations }) =
            eng.events().recv_timeout(Duration::from_millis(50))
            && let Some(st) = stations.iter().find(|s| s.id == nacb.station_id())
            && (st.lat - 24.1730).abs() < 1e-4
        {
            matched_primary = true;
            break;
        }
    }
    assert!(
        matched_primary,
        "FDSN-only #1 source should win station coordinates over #2 source"
    );
    assert!(
        sl_unused.sessions().is_empty(),
        "FDSN-only source must never open a SeedLink connection"
    );

    eng.shutdown();
}

#[test]
fn cross_source_fdsn_enriches_missing_coords_without_retired_epoch_clobber() {
    let tao1 = Nslc::new("ET", "TAO1", "00", "EHZ");
    let tato = Nslc::new("IU", "TATO", "00", "BHZ");
    let gumo = Nslc::new("IU", "GUMO", "00", "BHZ");
    let now = 1_797_219_000.0_f64; // 2026-12-14

    let sl_exptech = MockSeedlink::spawn(
        None,
        sl_packets(
            &common::encode_traces(&[
                Trace::new(tao1.clone(), now - 5.0, 20.0, vec![1.0; 20]),
                Trace::new(tato.clone(), now - 5.0, 20.0, vec![1.0; 20]),
                Trace::new(gumo.clone(), now - 5.0, 20.0, vec![1.0; 20]),
            ]),
            1,
        ),
    );
    let sl_earthscope = MockSeedlink::spawn(None, Vec::new());

    // Source #1 (ExpTech): ET.TAO1 has coords; relayed IU.TATO & IU.GUMO omit lat/lon & sensitivity.
    let fdsn_exptech = MockHttp::spawn(Arc::new(|req| {
        if req.target.contains("/fdsnws/station/") {
            HttpReply::text(
                200,
                "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n\
ET|TAO1|00|EHZ|24.9293|121.3168|81|0|0|-90|||||250|2026-12-14T01:55:16|\n\
IU|GUMO|00|BHZ|||||||||||40|2026-12-14T02:40:21|\n\
IU|TATO|00|BHZ|||||||||||40|2026-12-14T02:40:21|\n",
            )
        } else {
            HttpReply::empty(204)
        }
    }));

    // Source #2 (EarthScope): returns BOTH a retired 1998-2002 epoch FIRST and an active epoch
    // for IU.TATO, plus IU.GUMO (not in EarthScope's own SeedLink stream list).
    let fdsn_earthscope = MockHttp::spawn(Arc::new(|req| {
        if req.target.contains("/fdsnws/station/") {
            HttpReply::text(
                200,
                "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n\
IU|TATO|00|BHZ|24.9735|121.4971|70.0|90.0|0.0|-90.0|Old|1.00821E9|0.02|m/s|20.0|1998-11-09T03:00:00|2002-03-28T02:00:00\n\
IU|TATO|00|BHZ|24.9735|121.4971|75.0|85.0|0.0|-90.0|Current|1.98475E9|0.02|m/s|40.0|2025-08-05T10:00:00|\n\
IU|GUMO|00|BHZ|13.5893|144.8684|14.0|0.0|0.0|-90.0|Guam|1.5E9|0.02|m/s|40.0|2020-01-01T00:00:00|\n",
            )
        } else {
            HttpReply::empty(204)
        }
    }));

    let eng = Engine::spawn(test_config(), clock(now));
    eng.send(EngineCommand::ReconnectSources(vec![
        DataSourceConfig {
            id: "exptech-studio".into(),
            name: "ExpTech Studio".into(),
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            auto_connect: true,
            endpoint: sl_exptech.addr.clone(),
            fdsn: fdsn_exptech.url.clone(),
            discover_taiwan: false,
            filter: String::new(),
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: true,
            streams: vec![tao1.clone(), tato.clone(), gumo.clone()],
        },
        DataSourceConfig {
            id: "earthscope-tw".into(),
            name: "EarthScope".into(),
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            auto_connect: true,
            endpoint: sl_earthscope.addr.clone(),
            fdsn: fdsn_earthscope.url.clone(),
            discover_taiwan: false,
            filter: "TW.*.*.BH?, IU.TATO.00.BH?".into(),
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: true,
            streams: vec![tato.clone()],
        },
    ]))
    .unwrap();

    let mut all_three_ok = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(EngineEvent::StationsUpdated { stations }) =
            eng.events().recv_timeout(Duration::from_millis(50))
        {
            let has_tao1 = stations
                .iter()
                .any(|s| s.id == tao1.station_id() && (s.lat - 24.9293).abs() < 1e-3);
            let has_tato = stations
                .iter()
                .any(|s| s.id == tato.station_id() && (s.lat - 24.9735).abs() < 1e-3);
            let has_gumo = stations
                .iter()
                .any(|s| s.id == gumo.station_id() && (s.lat - 13.5893).abs() < 1e-3);
            if has_tao1 && has_tato && has_gumo {
                all_three_ok = true;
                break;
            }
        }
    }
    assert!(
        all_three_ok,
        "StationsUpdated must contain ET.TAO1, IU.TATO (not clobbered by retired 1998-2002 epoch), and IU.GUMO (enriched from EarthScope FDSN)"
    );

    eng.shutdown();
}

#[test]
fn fdsn_discovery_keeps_stations_from_successful_queries_when_another_fails() {
    let tato = Nslc::new("IU", "TATO", "00", "BHZ");
    let now = 1_797_219_000.0_f64;
    let fdsn = MockHttp::spawn(Arc::new(|req| {
        if req.target.contains("/fdsnws/station/") {
            if req.target.contains("TAO1") {
                HttpReply::text(400, "station limit exceeded")
            } else {
                HttpReply::text(
                    200,
                    "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n\
IU|TATO|00|BHZ|24.9735|121.4971|75|0|0|-90|||||40|2025-08-05T10:00:00|\n",
                )
            }
        } else {
            HttpReply::empty(204)
        }
    }));

    let eng = Engine::spawn(test_config(), clock(now));
    eng.send(EngineCommand::ReconnectSources(vec![DataSourceConfig {
        id: "fdsn-partial".into(),
        name: "PartialFdsn".into(),
        protocol: SourceProtocol::Fdsn,
        enabled: true,
        auto_connect: true,
        endpoint: fdsn.url.clone(),
        fdsn: fdsn.url.clone(),
        discover_taiwan: false,
        filter: "ET.TAO1.00.EHZ, IU.TATO.00.BHZ".into(),
        poll_secs: 10,
        use_seedlink: false,
        use_fdsn: true,
        streams: Vec::new(),
    }]))
    .unwrap();

    let mut found = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(EngineEvent::StationsUpdated { stations }) =
            eng.events().recv_timeout(Duration::from_millis(50))
            && stations
                .iter()
                .any(|s| s.id == tato.station_id() && (s.lat - 24.9735).abs() < 1e-3)
        {
            found = true;
            break;
        }
    }
    assert!(
        found,
        "IU.TATO coordinates must survive the failed ET.TAO1 station query"
    );
    eng.shutdown();
}

#[test]
fn reconnect_sources_preserves_unchanged_seedlink_connections() {
    let a = Nslc::new("TW", "NACB", "", "BHZ");
    let b = Nslc::new("TW", "YULB", "", "BHZ");
    let now = 1_700_000_600.0_f64;

    let sl_a = MockSeedlink::spawn_streaming();
    let sl_b = MockSeedlink::spawn_streaming();
    sl_a.feed(sl_packets(
        &common::encode_traces(&[Trace::new(a.clone(), now - 5.0, 20.0, vec![1.0; 20])]),
        1,
    ));
    sl_b.feed(sl_packets(
        &common::encode_traces(&[Trace::new(b.clone(), now - 5.0, 20.0, vec![2.0; 20])]),
        1,
    ));

    let eng = Engine::spawn(test_config(), clock(now));
    let src_a = DataSourceConfig {
        id: "src-a".into(),
        name: "SourceA".into(),
        protocol: SourceProtocol::Seedlink,
        enabled: true,
        auto_connect: true,
        endpoint: sl_a.addr.clone(),
        fdsn: String::new(),
        discover_taiwan: false,
        filter: String::new(),
        poll_secs: 10,
        use_seedlink: true,
        use_fdsn: false,
        streams: vec![a.clone()],
    };
    let src_b = DataSourceConfig {
        id: "src-b".into(),
        name: "SourceB".into(),
        protocol: SourceProtocol::Seedlink,
        enabled: true,
        auto_connect: true,
        endpoint: sl_b.addr.clone(),
        fdsn: String::new(),
        discover_taiwan: false,
        filter: String::new(),
        poll_secs: 10,
        use_seedlink: true,
        use_fdsn: false,
        streams: vec![b.clone()],
    };

    // 1. Connect SourceA only and wait for live packet.
    eng.send(EngineCommand::ReconnectSources(vec![src_a.clone()]))
        .unwrap();
    assert!(wait_until(Duration::from_secs(5), || {
        eng.coverage(&a, now - 6.0, now - 3.0)
            .is_ok_and(|spans| spans.iter().any(|s| s.state == Coverage::Held))
    }));
    assert_eq!(sl_a.sessions().len(), 1);

    // 2. Add SourceB via ReconnectSources: SourceA MUST NOT disconnect or reconnect.
    eng.send(EngineCommand::ReconnectSources(vec![
        src_a.clone(),
        src_b.clone(),
    ]))
    .unwrap();
    assert!(wait_until(Duration::from_secs(5), || {
        eng.coverage(&b, now - 6.0, now - 3.0)
            .is_ok_and(|spans| spans.iter().any(|s| s.state == Coverage::Held))
    }));
    assert_eq!(
        sl_a.sessions().len(),
        1,
        "unchanged SourceA must keep its existing SeedLink TCP session when SourceB is added"
    );
    assert_eq!(sl_b.sessions().len(), 1);

    // 3. Reorder [SourceB, SourceA]: NEITHER source disconnects or reconnects.
    eng.send(EngineCommand::ReconnectSources(vec![
        src_b.clone(),
        src_a.clone(),
    ]))
    .unwrap();
    // Wait briefly for actor to process command.
    let _ = eng.inspect();
    assert_eq!(
        sl_a.sessions().len(),
        1,
        "reordering must not reconnect SourceA"
    );
    assert_eq!(
        sl_b.sessions().len(),
        1,
        "reordering must not reconnect SourceB"
    );

    // 4. Disable SourceB: SourceA still stays on its original TCP session.
    eng.send(EngineCommand::ReconnectSources(vec![src_a.clone()]))
        .unwrap();
    let _ = eng.inspect();
    assert_eq!(
        sl_a.sessions().len(),
        1,
        "disabling SourceB must not reconnect SourceA"
    );

    eng.shutdown();
}

#[test]
fn refresh_source_fdsn_updates_station_metadata_without_reconnecting_seedlink() {
    let tao1 = Nslc::new("ET", "TAO1", "00", "EHZ");
    let now = 1_797_219_000.0_f64;

    let sl = MockSeedlink::spawn_streaming();
    sl.feed(sl_packets(
        &common::encode_traces(&[Trace::new(tao1.clone(), now - 5.0, 20.0, vec![1.0; 20])]),
        1,
    ));

    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls_cb = Arc::clone(&calls);
    let fdsn = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("/fdsnws/station/") {
            let n = calls_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                // First fetch: missing coordinates.
                HttpReply::text(
                    200,
                    "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n\
ET|TAO1|00|EHZ|||||||||||250|2026-12-14T01:55:16|\n",
                )
            } else {
                // Second fetch (after RefreshSourceFdsn): coordinates now present.
                HttpReply::text(
                    200,
                    "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n\
ET|TAO1|00|EHZ|24.9293|121.3168|81|0|0|-90|||||250|2026-12-14T01:55:16|\n",
                )
            }
        } else {
            HttpReply::empty(204)
        }
    }));

    let eng = Engine::spawn(test_config(), clock(now));
    eng.send(EngineCommand::ConnectSources(vec![DataSourceConfig {
        id: "exptech-studio".into(),
        name: "ExpTech Studio".into(),
        protocol: SourceProtocol::Seedlink,
        enabled: true,
        auto_connect: true,
        endpoint: sl.addr.clone(),
        fdsn: fdsn.url.clone(),
        discover_taiwan: false,
        filter: String::new(),
        poll_secs: 10,
        use_seedlink: true,
        use_fdsn: true,
        streams: vec![tao1.clone()],
    }]))
    .unwrap();

    // Wait for initial SeedLink packet and initial FDSN query.
    assert!(wait_until(Duration::from_secs(5), || {
        calls.load(std::sync::atomic::Ordering::SeqCst) >= 1 && sl.sessions().len() == 1
    }));

    // Force-refresh FDSN for just this source.
    eng.send(EngineCommand::RefreshSourceFdsn("exptech-studio".into()))
        .unwrap();

    let mut refreshed_coords = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(EngineEvent::StationsUpdated { stations }) =
            eng.events().recv_timeout(Duration::from_millis(50))
            && stations
                .iter()
                .any(|s| s.id == tao1.station_id() && (s.lat - 24.9293).abs() < 1e-3)
        {
            refreshed_coords = true;
            break;
        }
    }
    assert!(
        refreshed_coords,
        "RefreshSourceFdsn must fetch updated coordinates for the target source"
    );
    assert_eq!(
        sl.sessions().len(),
        1,
        "RefreshSourceFdsn must not disconnect or reconnect SeedLink"
    );

    eng.shutdown();
}

#[test]
fn history_fetches_across_multiple_sources() {
    let tao1 = Nslc::new("ET", "TAO1", "00", "SHZ");
    let nacb = Nslc::new("TW", "NACB", "", "BHZ");
    let now = 1_797_219_000.0_f64;
    let t0 = now - 600.0;
    let t1 = now - 300.0;

    let tao_mseed = common::encode_traces(&[Trace::new(tao1.clone(), t0, 20.0, vec![5.0; 100])]);
    let nacb_mseed = common::encode_traces(&[Trace::new(nacb.clone(), t0, 20.0, vec![7.0; 100])]);

    let fdsn_a = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("/fdsnws/station/") {
            HttpReply::text(
                200,
                "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n\
ET|TAO1|00|SHZ|24.9293|121.3168|81|0|0|-90|AnyShake||||250|2026-12-14T01:55:16|\n",
            )
        } else {
            HttpReply::bytes(200, "application/vnd.fdsn.mseed", tao_mseed.clone())
        }
    }));
    let fdsn_b = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("/fdsnws/station/") {
            HttpReply::text(
                200,
                "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n\
TW|NACB||BHZ|24.1738|121.5947|130|0|0|-90|Old|1.0E9|0.02|m/s|20.0|1998-01-01T00:00:00|2002-01-01T00:00:00\n\
TW|NACB||BHZ|24.1738|121.5947|130|0|0|-90|Current|2.0E9|0.02|m/s|20.0|2020-01-01T00:00:00|\n",
            )
        } else {
            HttpReply::bytes(200, "application/vnd.fdsn.mseed", nacb_mseed.clone())
        }
    }));

    // Fetch selected channels from BOTH sources in one FetchHistory command.
    let eng = Engine::spawn(test_config(), clock(now));
    eng.send(EngineCommand::FetchHistory {
        t0,
        t1,
        targets: vec![
            qn_engine::HistoryFetchTarget {
                protocol: SourceProtocol::Fdsn,
                endpoint: fdsn_a.url.clone(),
                filter: String::new(),
                channels: vec![tao1.clone()],
                ..Default::default()
            },
            qn_engine::HistoryFetchTarget {
                protocol: SourceProtocol::Fdsn,
                endpoint: fdsn_b.url.clone(),
                filter: String::new(),
                channels: vec![nacb.clone()],
                ..Default::default()
            },
        ],
        fallback_sources: Vec::new(),
    })
    .unwrap();

    let mut ready_channels = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(EngineEvent::HistoryState(view)) =
            eng.events().recv_timeout(Duration::from_millis(50))
            && view.state == "ready"
        {
            ready_channels = view.channels;
            break;
        }
    }
    assert!(
        ready_channels.contains(&tao1) && ready_channels.contains(&nacb),
        "expected both multi-source channels in history ready state, got {ready_channels:?}"
    );
    eng.shutdown();
}

const STATION_HEADER: &str = "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n";

fn history_target(id: &str, url: &str, channels: Vec<Nslc>) -> qn_engine::HistoryFetchTarget {
    qn_engine::HistoryFetchTarget {
        id: id.into(),
        name: format!("{id} (FDSN)"),
        protocol: SourceProtocol::Fdsn,
        endpoint: url.into(),
        filter: String::new(),
        channels,
    }
}

fn history_fallback(id: &str, url: &str) -> qn_engine::HistoryFallbackSource {
    qn_engine::HistoryFallbackSource {
        id: id.into(),
        name: format!("{id} (FDSN)"),
        endpoint: url.into(),
    }
}

/// The last finished (`ready` or `error`) history view.
fn finished_history(eng: &qn_engine::EngineHandle) -> qn_engine::HistoryView {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Ok(EngineEvent::HistoryState(view)) =
            eng.events().recv_timeout(Duration::from_millis(50))
            && (view.state == "ready" || view.state == "error")
        {
            return view;
        }
    }
    panic!("history fetch did not finish");
}

#[test]
fn history_reports_missing_stations_and_falls_back_in_source_order() {
    use qn_engine::HistoryOutcome;

    let tao1 = Nslc::new("ET", "TAO1", "00", "SHZ");
    let nacb = Nslc::new("TW", "NACB", "", "BHZ");
    let yulb = Nslc::new("TW", "YULB", "", "BHZ");
    let now = 1_797_219_000.0_f64;
    let t0 = now - 600.0;
    let t1 = now - 300.0;
    let mseed = common::encode_traces(&[
        Trace::new(tao1.clone(), t0, 20.0, vec![5.0; 200]),
        Trace::new(nacb.clone(), t0, 20.0, vec![7.0; 200]),
    ]);

    // Chosen for TW.NACB: every request fails with HTTP 500.
    let broken = MockHttp::spawn(Arc::new(|_| HttpReply::text(500, "Internal error")));
    // Chosen for TW.YULB: no data for anything.
    let empty = MockHttp::spawn(Arc::new(|_| HttpReply::empty(204)));
    // Chosen for ET.TAO1; lists TW.NACB too, but not TW.YULB.
    let good = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("level=response") {
            HttpReply::empty(204)
        } else if req.target.contains("/fdsnws/station/") {
            HttpReply::text(
                200,
                &format!(
                    "{STATION_HEADER}\
ET|TAO1|00|SHZ|24.9293|121.3168|81|0|0|-90|AnyShake||||20|2020-01-01T00:00:00|\n\
TW|NACB||BHZ|24.1738|121.5947|130|0|0|-90|STS-2|1.0E9|0.02|m/s|20.0|2020-01-01T00:00:00|\n"
                ),
            )
        } else {
            HttpReply::bytes(200, "application/vnd.fdsn.mseed", mseed.clone())
        }
    }));
    // Refused at once: a transport failure.
    let dead = "http://127.0.0.1:1";

    let eng = Engine::spawn(test_config(), clock(now));
    eng.send(EngineCommand::FetchHistory {
        t0,
        t1,
        targets: vec![
            history_target("broken", &broken.url, vec![nacb.clone()]),
            history_target("empty", &empty.url, vec![yulb.clone()]),
            history_target("good", &good.url, vec![tao1.clone()]),
        ],
        // Page order. `broken` is also the chosen source of TW.NACB, so
        // TW.NACB skips it; TW.YULB tries it first.
        fallback_sources: vec![
            history_fallback("broken", &broken.url),
            history_fallback("dead", dead),
            history_fallback("good", &good.url),
        ],
    })
    .unwrap();

    let view = finished_history(&eng);
    assert_eq!(view.state, "ready", "{:?}", view.error);
    assert!(view.channels.contains(&tao1) && view.channels.contains(&nacb));
    assert!(!view.channels.contains(&yulb));
    let report = view.report.expect("a finished fetch carries its report");
    assert_eq!(
        (
            report.requested,
            report.loaded,
            report.via_fallback,
            report.missing
        ),
        (3, 2, 1, 1)
    );
    assert_eq!(report.stations.len(), 2, "ET.TAO1 came from its own source");

    let nacb_report = &report.stations[0];
    assert_eq!(nacb_report.station, nacb.station_id());
    assert_eq!(nacb_report.loaded_from.as_deref(), Some("good (FDSN)"));
    let steps: Vec<(&str, HistoryOutcome, Option<u16>)> = nacb_report
        .attempts
        .iter()
        .map(|a| (a.source_id.as_str(), a.outcome, a.status))
        .collect();
    assert_eq!(
        steps,
        [
            ("broken", HistoryOutcome::Http, Some(500)),
            ("dead", HistoryOutcome::Transport, None),
            ("good", HistoryOutcome::Ok, None),
        ]
    );
    assert_eq!(nacb_report.attempts[0].detail, "Internal error");
    assert_eq!(nacb_report.attempts[0].source_name, "broken (FDSN)");

    let yulb_report = &report.stations[1];
    assert_eq!(yulb_report.station, yulb.station_id());
    assert_eq!(yulb_report.loaded_from, None);
    let steps: Vec<(&str, HistoryOutcome, Option<u16>)> = yulb_report
        .attempts
        .iter()
        .map(|a| (a.source_id.as_str(), a.outcome, a.status))
        .collect();
    assert_eq!(
        steps,
        [
            ("empty", HistoryOutcome::NoData, Some(204)),
            ("broken", HistoryOutcome::Http, Some(500)),
            ("dead", HistoryOutcome::Transport, None),
            ("good", HistoryOutcome::NoChannels, None),
        ]
    );

    // Stations that already had data are not fetched again.
    let all: Vec<common::HttpRequest> = [&good, &broken, &empty]
        .iter()
        .flat_map(|server| server.requests())
        .collect();
    let tao1_data = all
        .iter()
        .filter(|r| r.method == "POST" && r.body_text().contains("TAO1"))
        .count();
    assert_eq!(tao1_data, 1, "ET.TAO1 waveforms are asked for once");
    assert!(
        broken
            .requests()
            .iter()
            .chain(empty.requests().iter())
            .all(|r| !r.target.contains("TAO1") && !r.body_text().contains("TAO1")),
        "no fallback source is asked for ET.TAO1"
    );
    eng.shutdown();
}

/// A history fetch names its archives (docs/STATE.md, "History sources"): one without a
/// target, or whose targets ask for no channel, is refused at once, and
/// nothing is fetched from a default archive.
#[test]
fn history_without_channels_is_refused() {
    let eng = Engine::spawn(test_config(), clock(1_800_000_000.0));
    let events = eng.events();
    let empty = history_target("empty", "http://127.0.0.1:1", Vec::new());
    for targets in [Vec::new(), vec![empty]] {
        eng.send(EngineCommand::FetchHistory {
            t0: 1_799_990_000.0,
            t1: 1_799_990_600.0,
            targets,
            fallback_sources: Vec::new(),
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let view = loop {
            assert!(Instant::now() < deadline, "no history state");
            if let Ok(EngineEvent::HistoryState(view)) =
                events.recv_timeout(Duration::from_millis(200))
            {
                break view;
            }
        };
        assert_eq!(view.state, "error");
        assert_eq!(view.error.as_deref(), Some("no stations selected"));
    }
    eng.shutdown();
}

/// A station chosen from an unreachable source is fetched from EarthScope.
/// Needs the network (EarthScope only), so it is ignored by default; run
/// with `cargo test -p qn-engine --test engine earthscope -- --ignored`.
#[test]
#[ignore = "needs the network: EarthScope FDSN"]
fn history_falls_back_to_earthscope_for_an_unreachable_source() {
    use qn_core::time::from_ymdhms;
    use qn_engine::HistoryOutcome;

    let t0 = from_ymdhms(2026, 12, 14, 1, 0, 0.0);
    let t1 = from_ymdhms(2026, 12, 14, 2, 0, 0.0);
    let nacb = Nslc::new("TW", "NACB", "*", "*");
    let mut cfg = test_config();
    cfg.fdsn_timeout = Duration::from_secs(60);
    let eng = Engine::spawn(cfg, clock(t1 + 86_400.0));
    eng.send(EngineCommand::FetchHistory {
        t0,
        t1,
        targets: vec![history_target("fake", "http://127.0.0.1:1", vec![nacb])],
        fallback_sources: vec![
            history_fallback("fake", "http://127.0.0.1:1"),
            history_fallback("earthscope-tw-fdsn", qn_net::EARTHSCOPE_FDSN),
        ],
    })
    .unwrap();

    let deadline = Instant::now() + Duration::from_secs(180);
    let view = loop {
        assert!(Instant::now() < deadline, "history fetch did not finish");
        if let Ok(EngineEvent::HistoryState(view)) =
            eng.events().recv_timeout(Duration::from_millis(200))
            && (view.state == "ready" || view.state == "error")
        {
            break view;
        }
    };
    let report = view.report.clone().expect("report");
    println!("state={} channels={:?}", view.state, view.channels);
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    assert_eq!(view.state, "ready", "{:?}", view.error);
    assert!(
        view.channels
            .iter()
            .all(|n| n.net == "TW" && n.sta == "NACB")
    );
    assert_eq!(
        (report.loaded, report.via_fallback, report.missing),
        (1, 1, 0)
    );
    let steps: Vec<(&str, HistoryOutcome)> = report.stations[0]
        .attempts
        .iter()
        .map(|a| (a.source_id.as_str(), a.outcome))
        .collect();
    assert_eq!(
        steps,
        [
            ("fake", HistoryOutcome::Transport),
            ("earthscope-tw-fdsn", HistoryOutcome::Ok),
        ]
    );
    eng.shutdown();
}

#[test]
fn history_error_carries_the_report_when_no_station_loads() {
    let yulb = Nslc::new("TW", "YULB", "", "BHZ");
    let now = 1_797_219_000.0_f64;
    let empty = MockHttp::spawn(Arc::new(|_| HttpReply::empty(204)));

    let eng = Engine::spawn(test_config(), clock(now));
    eng.send(EngineCommand::FetchHistory {
        t0: now - 600.0,
        t1: now - 300.0,
        targets: vec![history_target("empty", &empty.url, vec![yulb.clone()])],
        fallback_sources: Vec::new(),
    })
    .unwrap();

    let view = finished_history(&eng);
    assert_eq!(view.state, "error");
    let report = view.report.expect("the error view carries the report");
    assert_eq!((report.requested, report.loaded, report.missing), (1, 0, 1));
    assert_eq!(report.stations[0].station, yulb.station_id());
    assert_eq!(
        report.stations[0].attempts[0].outcome,
        qn_engine::HistoryOutcome::NoData
    );
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["stations"][0]["attempts"][0]["outcome"], "no_data");
    assert_eq!(json["stations"][0]["attempts"][0]["status"], 204);
    eng.shutdown();
}

/// An FDSN service that lists `TW|NACB||BHZ` and answers dataselect with
/// `mseed`.
fn nacb_archive(mseed: Vec<u8>) -> MockHttp {
    MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("level=response") {
            HttpReply::empty(204)
        } else if req.target.contains("/fdsnws/station/") {
            HttpReply::text(
                200,
                &format!(
                    "{STATION_HEADER}\
TW|NACB||BHZ|24.1738|121.5947|130|0|0|-90|STS-2|1.0E9|0.02|m/s|20.0|2020-01-01T00:00:00|\n"
                ),
            )
        } else {
            HttpReply::bytes(200, "application/vnd.fdsn.mseed", mseed.clone())
        }
    }))
}

fn ask(source_id: &str, channels: &[&Nslc]) -> qn_engine::HistorySourceRequest {
    qn_engine::HistorySourceRequest {
        source_id: source_id.into(),
        channels: channels.iter().map(|n| (*n).clone()).collect(),
    }
}

/// A history fetch names archives by source id. Their endpoints, protocols,
/// filters and the fallbacks come from one read of the configured sources;
/// disabled, FDSN-off and removed sources are refused.
#[test]
fn history_targets_resolve_from_config() {
    use qn_engine::plan_history_fetch;

    let nacb = Nslc::new("TW", "NACB", "", "BHZ");
    let now = 1_797_219_000.0_f64;
    let t0 = now - 600.0;
    let t1 = now - 300.0;
    let archive = nacb_archive(common::encode_traces(&[Trace::new(
        nacb.clone(),
        t0,
        20.0,
        vec![7.0; 200],
    )]));
    let moved = nacb_archive(Vec::new());
    let unused = MockHttp::spawn(Arc::new(|_| HttpReply::empty(204)));
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    let paired = |fdsn: &str| {
        serde_json::json!({
            "id": "paired", "name": "Paired", "protocol": "seedlink",
            "auto_connect": false, "endpoint": "127.0.0.1:1", "fdsn": fdsn,
            "filter": "TW.*.*.BH?",
        })
    };
    store_sources(
        &shared,
        vec![
            paired(&archive.url),
            serde_json::json!({
                "id": "wws", "name": "WWS", "protocol": "winston",
                "auto_connect": false, "endpoint": "127.0.0.1:1", "filter": "TW.*.*.HH?",
            }),
            serde_json::json!({
                "id": "off", "name": "Off", "protocol": "fdsn", "enabled": false,
                "auto_connect": false, "endpoint": unused.url,
            }),
            serde_json::json!({
                "id": "sl-only", "name": "SL only", "protocol": "seedlink",
                "auto_connect": false, "endpoint": "127.0.0.1:1", "fdsn": unused.url,
                "use_seedlink": true, "use_fdsn": false,
            }),
        ],
    );
    let sources = shared.config.view().expect("view").sources;
    let ids: Vec<String> = shared
        .config
        .view()
        .expect("view")
        .history_sources
        .into_iter()
        .map(|h| h.id)
        .collect();
    assert_eq!(
        ids,
        ["paired-fdsn", "wws"],
        "enabled sources with an archive"
    );

    // Disabled, FDSN-off, removed, and the disabled built-in: refused.
    for id in ["off", "sl-only-fdsn", "gone", "earthscope-tw-fdsn"] {
        let err = plan_history_fetch(
            &sources,
            vec![ask("paired-fdsn", &[&nacb]), ask(id, &[&nacb])],
        )
        .expect_err(id);
        assert!(err.ends_with(id), "{err}");
    }

    let plan = plan_history_fetch(
        &sources,
        vec![ask("paired-fdsn", &[&nacb]), ask("wws", &[&nacb])],
    )
    .expect("plan");
    let targets: Vec<(&str, &str, SourceProtocol, &str, &str)> = plan
        .targets
        .iter()
        .map(|t| {
            (
                t.id.as_str(),
                t.name.as_str(),
                t.protocol,
                t.endpoint.as_str(),
                t.filter.as_str(),
            )
        })
        .collect();
    assert_eq!(
        targets,
        [
            (
                "paired-fdsn",
                "Paired (FDSN)",
                SourceProtocol::Fdsn,
                archive.url.as_str(),
                "TW.*.*.BH?"
            ),
            (
                "wws",
                "WWS (Winston)",
                SourceProtocol::Winston,
                "127.0.0.1:1",
                "TW.*.*.HH?"
            ),
        ]
    );
    let fallbacks: Vec<(&str, &str)> = plan
        .fallbacks
        .iter()
        .map(|f| (f.id.as_str(), f.endpoint.as_str()))
        .collect();
    assert_eq!(fallbacks, [("paired-fdsn", archive.url.as_str())]);

    // An edit reaches targets and fallbacks together.
    upsert(&shared, paired(&moved.url));
    let sources = shared.config.view().expect("view").sources;
    let plan = plan_history_fetch(&sources, vec![ask("paired-fdsn", &[&nacb])]).expect("plan");
    assert_eq!(plan.targets[0].endpoint, moved.url);
    assert_eq!(plan.fallbacks[0].endpoint, moved.url);

    // The resolved fetch reads the configured archive.
    upsert(&shared, paired(&archive.url));
    let sources = shared.config.view().expect("view").sources;
    let plan = plan_history_fetch(&sources, vec![ask("paired-fdsn", &[&nacb])]).expect("plan");
    let eng = Engine::spawn(test_config(), clock(now));
    eng.send(plan.command(t0, t1)).unwrap();
    let view = finished_history(&eng);
    assert_eq!(view.state, "ready", "{:?}", view.error);
    assert_eq!(view.channels, std::slice::from_ref(&nacb));
    assert!(
        archive
            .requests()
            .iter()
            .any(|r| r.method == "POST" && r.body_text().contains("NACB"))
    );
    assert!(moved.requests().iter().all(|r| r.method != "POST"));
    assert!(unused.requests().is_empty());
    eng.shutdown();
}

/// The fallbacks are every enabled FDSN source in configured order,
/// the station's own source included; the fetch never asks that one again.
/// A SeedLink source's paired FDSN has the same id in both lists.
#[test]
fn fallbacks_skip_the_target_source() {
    use qn_engine::{HistoryOutcome, plan_history_fetch};

    let nacb = Nslc::new("TW", "NACB", "", "BHZ");
    let now = 1_797_219_000.0_f64;
    let t0 = now - 600.0;
    let t1 = now - 300.0;
    let empty = MockHttp::spawn(Arc::new(|_| HttpReply::empty(204)));
    let good = nacb_archive(common::encode_traces(&[Trace::new(
        nacb.clone(),
        t0,
        20.0,
        vec![7.0; 200],
    )]));
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    store_sources(
        &shared,
        vec![
            serde_json::json!({
                "id": "first", "name": "First", "protocol": "seedlink",
                "auto_connect": false, "endpoint": "127.0.0.1:1", "fdsn": empty.url,
            }),
            serde_json::json!({
                "id": "second", "name": "Second", "protocol": "fdsn",
                "auto_connect": false, "endpoint": good.url,
            }),
        ],
    );
    let sources = shared.config.view().expect("view").sources;
    let plan = plan_history_fetch(&sources, vec![ask("first-fdsn", &[&nacb])]).expect("plan");
    let fallback_ids: Vec<&str> = plan.fallbacks.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(fallback_ids, ["first-fdsn", "second"]);

    let eng = Engine::spawn(test_config(), clock(now));
    eng.send(plan.command(t0, t1)).unwrap();
    let view = finished_history(&eng);
    assert_eq!(view.state, "ready", "{:?}", view.error);
    assert_eq!(view.channels, std::slice::from_ref(&nacb));
    let report = view.report.expect("report");
    assert_eq!(
        (report.loaded, report.via_fallback, report.missing),
        (1, 1, 0)
    );
    let steps: Vec<(&str, HistoryOutcome)> = report.stations[0]
        .attempts
        .iter()
        .map(|a| (a.source_id.as_str(), a.outcome))
        .collect();
    assert_eq!(
        steps,
        [
            ("first-fdsn", HistoryOutcome::NoData),
            ("second", HistoryOutcome::Ok),
        ]
    );
    assert_eq!(
        report.stations[0].loaded_from.as_deref(),
        Some("Second (FDSN)")
    );
    let asked = empty
        .requests()
        .iter()
        .filter(|r| r.method == "POST" && r.body_text().contains("NACB"))
        .count();
    assert_eq!(asked, 1, "the chosen source is asked once");
    eng.shutdown();
}

#[test]
fn startup_subscribe_survives_async_seedlink_discovery_and_fetches_station_coords() {
    const XML: &str = r#"<?xml version="1.0"?>
<seedlink software="mock" organization="test">
  <station name="NACB" network="TW">
    <stream location="" seedname="BHZ" type="D"/>
  </station>
  <station name="YOJ" network="JP">
    <stream location="" seedname="BHE" type="D"/>
    <stream location="" seedname="BHN" type="D"/>
    <stream location="" seedname="BHZ" type="D"/>
  </station>
  <station name="ISG" network="PS">
    <stream location="" seedname="BHZ" type="D"/>
  </station>
</seedlink>"#;

    let sl = MockSeedlink::spawn(Some(Ok(XML.into())), Vec::new());
    let fdsn = MockHttp::spawn(Arc::new(|req| {
        if req.target.contains("/fdsnws/station/") {
            HttpReply::text(
                200,
                "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n\
TW|NACB||BHZ|24.1738|121.5947|130|0|0|-90|STS-2|1.0E9|0.02|m/s|20.0|2020-01-01T00:00:00|\n\
JP|YOJ||BHE|24.4672|123.0113|32|0|90|0|STS-2|1.0E9|8.0|m/s|20.0|1996-10-14T00:00:00|\n\
JP|YOJ||BHN|24.4672|123.0113|32|0|0|0|STS-2|1.0E9|8.0|m/s|20.0|1996-10-14T00:00:00|\n\
JP|YOJ||BHZ|24.4672|123.0113|32|0|0|-90|STS-2|1.0E9|8.0|m/s|20.0|1996-10-14T00:00:00|\n\
PS|ISG||BHZ|24.3793|124.2347|27|0|0|-90|STS-1|1.0E9|0.02|m/s|20.0|2005-02-24T00:00:00|\n",
            )
        } else {
            HttpReply::empty(204)
        }
    }));

    let eng = Engine::spawn(test_config(), clock(1_800_000_000.0));
    let events = eng.events();
    let src = DataSourceConfig {
        id: "exptech-studio".into(),
        name: "ExpTech Studio".into(),
        protocol: SourceProtocol::Seedlink,
        enabled: true,
        auto_connect: true,
        endpoint: sl.addr.clone(),
        fdsn: fdsn.url.clone(),
        discover_taiwan: false,
        filter: "TW.*.*.BH?".into(),
        poll_secs: 10,
        use_seedlink: true,
        use_fdsn: true,
        streams: Vec::new(),
    };
    let yoj_z = Nslc::new("JP", "YOJ", "", "BHZ");
    let isg_z = Nslc::new("PS", "ISG", "", "BHZ");
    let ghost = Nslc::new("XX", "OFFLINE", "", "BHZ");

    // Simulate app startup: ConnectSources followed immediately by persisted
    // Subscribe while INFO STREAMS discovery is still pending.
    eng.send(EngineCommand::ConnectSources(vec![src.clone()]))
        .unwrap();
    eng.send(EngineCommand::Subscribe(vec![
        yoj_z.clone(),
        isg_z.clone(),
        ghost.clone(),
    ]))
    .unwrap();

    assert!(
        wait_until(Duration::from_secs(5), || {
            let sub = eng.inspect().unwrap().subscribed;
            sub.contains(&Nslc::new("TW", "NACB", "", "BHZ"))
                && sub.contains(&yoj_z)
                && sub.contains(&isg_z)
                && !sub.contains(&ghost)
        }),
        "expected persisted advertised channels to survive discovery without attaching non-advertised streams; got {:?}",
        eng.inspect().unwrap().subscribed
    );

    let got_coords = recv_matching(&events, Duration::from_secs(5), |ev| {
        matches!(
            ev,
            EngineEvent::StationsUpdated { stations }
                if stations.iter().any(|s| s.id == yoj_z.station_id() && (s.lat - 24.4672).abs() < 1e-3)
                    && stations.iter().any(|s| s.id == isg_z.station_id() && (s.lat - 24.3793).abs() < 1e-3)
        )
    });
    assert!(
        got_coords.is_some(),
        "StationsUpdated must include finite coordinates for persisted JP.YOJ and PS.ISG"
    );

    // Unsubscribing removes it from extra_subscribed so a subsequent reconnect does not bring it back.
    eng.send(EngineCommand::Unsubscribe(vec![isg_z.clone()]))
        .unwrap();
    assert!(wait_until(Duration::from_secs(5), || {
        !eng.inspect().unwrap().subscribed.contains(&isg_z)
    }));
    let sl2 = MockSeedlink::spawn(Some(Ok(XML.into())), Vec::new());
    let mut src2 = src;
    src2.endpoint = sl2.addr.clone();
    eng.send(EngineCommand::ReconnectSources(vec![src2]))
        .unwrap();
    assert!(wait_until(Duration::from_secs(5), || {
        let sub = eng.inspect().unwrap().subscribed;
        sub.contains(&Nslc::new("TW", "NACB", "", "BHZ"))
            && sub.contains(&yoj_z)
            && !sub.contains(&isg_z)
    }));

    eng.shutdown();
}

/// The global station catalogue is a process static: the tests that install
/// one take this lock, so they do not swap it under each other.
static GLOBAL_CATALOG: Mutex<()> = Mutex::new(());

fn global_catalog_lock() -> std::sync::MutexGuard<'static, ()> {
    GLOBAL_CATALOG
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
}

#[test]
fn viewport_stations_receive_global_catalog_coordinates_even_when_unsubscribed() {
    let _catalog = global_catalog_lock();
    let cat = qn_net::GlobalStationCatalog::parse_tsv(
        "#net\tsta\tlat\tlon\telev\tname\tactive\tend\n\
JP\tYOJ\t24.4672\t123.0113\t32\tYonagunijima Island\t1\t\n\
HK\tHKPS\t22.2776\t114.1415\t196.3\tPo Shan, Hong Kong\t1\t\n",
    );
    qn_net::set_global_catalog(Arc::new(cat));

    let nacb = Nslc::new("TW", "NACB", "", "BHZ");
    let yoj = Nslc::new("JP", "YOJ", "", "BHZ");
    let hkps = Nslc::new("HK", "HKPS", "", "BHZ");

    let sl = MockSeedlink::spawn(None, Vec::new());
    let fdsn = MockHttp::spawn(Arc::new(|req| {
        if req.target.contains("/fdsnws/station/") {
            HttpReply::text(
                200,
                "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n\
TW|NACB||BHZ|24.1738|121.5947|130|0|0|-90|STS-2|1.0E9|0.02|m/s|20.0|2020-01-01T00:00:00|\n",
            )
        } else {
            HttpReply::empty(204)
        }
    }));

    let eng = Engine::spawn(test_config(), clock(1_800_000_000.0));
    let events = eng.events();
    eng.send(EngineCommand::ConnectSources(vec![DataSourceConfig {
        id: "exptech".into(),
        name: "ExpTech".into(),
        protocol: SourceProtocol::Seedlink,
        enabled: true,
        auto_connect: true,
        endpoint: sl.addr.clone(),
        fdsn: fdsn.url.clone(),
        discover_taiwan: false,
        filter: String::new(),
        poll_secs: 10,
        use_seedlink: true,
        use_fdsn: true,
        streams: vec![nacb.clone()],
    }]))
    .unwrap();

    // Viewport shows persisted rows (JP.YOJ, HK.HKPS) that are not in `subscribed`.
    eng.send(EngineCommand::SetViewport(ViewportSpec {
        id: "main".into(),
        rows: vec![
            RowSpec {
                nslc: nacb.clone(),
                kind: RowKind::Wave,
                spectro_window_s: None,
            },
            RowSpec {
                nslc: yoj.clone(),
                kind: RowKind::Wave,
                spectro_window_s: None,
            },
            RowSpec {
                nslc: hkps.clone(),
                kind: RowKind::Wave,
                spectro_window_s: None,
            },
        ],
        window: TimeWindow::Live { span_s: 600.0 },
        px_width: 800.0,
        display: DisplayOptions::default(),
    }))
    .unwrap();

    let got_vp_coords = recv_matching(&events, Duration::from_secs(5), |ev| {
        matches!(
            ev,
            EngineEvent::StationsUpdated { stations }
                if stations.iter().any(|s| s.id == yoj.station_id() && (s.lat - 24.4672).abs() < 1e-3)
                    && stations.iter().any(|s| s.id == hkps.station_id() && (s.lat - 22.2776).abs() < 1e-3)
        )
    });
    assert!(
        got_vp_coords.is_some(),
        "StationsUpdated must resolve global-catalog coordinates for visible viewport stations"
    );
    eng.shutdown();
}

// ------------------------------------------- sources owned by the settings

/// A SeedLink source at `addr` streaming `stream` (no discovery), as the
/// `sources` section holds it.
fn configured_seedlink(
    id: &str,
    addr: &str,
    stream: &Nslc,
    enabled: bool,
    auto_connect: bool,
) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "name": id,
        "protocol": "seedlink",
        "enabled": enabled,
        "auto_connect": auto_connect,
        "endpoint": addr,
        "fdsn": "",
        "streams": [stream.to_string()],
    })
}

/// The `sources` section: the built-ins, switched off and pointed at a
/// closed local port so no test can reach them, then `sources`.
fn sources_section(sources: Vec<serde_json::Value>) -> serde_json::Value {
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
    list.extend(sources);
    serde_json::json!({ "sources": list })
}

/// Stores the `sources` section of [`sources_section`]: each source
/// replaces the configured one of its id in place, or is added last.
fn store_sources(shared: &SharedState, sources: Vec<serde_json::Value>) {
    for source in sources_section(sources)["sources"]
        .as_array()
        .expect("list")
    {
        shared
            .config
            .apply(ConfigCommand::SourceUpsert {
                source: source.clone(),
            })
            .expect("source_upsert");
    }
}

/// Refuses a store with an enabled source off this machine: the startup
/// step would connect it.
fn assert_local_sources(shared: &SharedState) {
    for s in shared.config.view().expect("view").sources {
        assert!(
            !s.enabled || s.endpoint.starts_with("127.0.0.1:"),
            "source {} would reach {}",
            s.id,
            s.endpoint
        );
    }
}

/// An engine on `shared` that runs the startup steps when it starts.
fn startup_engine(shared: &Arc<SharedState>) -> qn_engine::EngineHandle {
    assert_local_sources(shared);
    Engine::spawn(
        EngineConfig {
            shared: Some(Arc::clone(shared)),
            startup_steps: true,
            ..test_config()
        },
        clock(1_700_000_000.0),
    )
}

/// The ids and phases of the next `sources` notice that `pred` accepts.
fn next_statuses(
    events: &Receiver<EngineEvent>,
    what: &str,
    mut pred: impl FnMut(&[SourceStatusView]) -> bool,
) -> Vec<(String, String)> {
    match recv_matching(
        events,
        Duration::from_secs(5),
        |ev| matches!(ev, EngineEvent::SourcesStatus(list) if pred(list)),
    ) {
        Some(EngineEvent::SourcesStatus(list)) => {
            list.into_iter().map(|s| (s.id, s.phase)).collect()
        }
        _ => panic!("no sources notice with {what}"),
    }
}

fn ids(list: &[SourceStatusView]) -> Vec<&str> {
    list.iter().map(|s| s.id.as_str()).collect()
}

fn upsert(shared: &SharedState, source: serde_json::Value) -> qn_engine::ConfigView {
    shared
        .config
        .apply(ConfigCommand::SourceUpsert { source })
        .expect("source_upsert")
}

#[test]
fn startup_connects_auto_connect_sources_from_config() {
    let a = Nslc::new("TW", "NACB", "", "BHZ");
    let b = Nslc::new("TW", "YULB", "", "BHZ");
    let auto = MockSeedlink::spawn(None, Vec::new());
    let by_hand = MockSeedlink::spawn(None, Vec::new());
    let off = MockSeedlink::spawn(None, Vec::new());
    let configured = |auto: &MockSeedlink, by_hand: &MockSeedlink, off: &MockSeedlink| {
        vec![
            configured_seedlink("auto", &auto.addr, &a, true, true),
            configured_seedlink("by-hand", &by_hand.addr, &b, true, false),
            configured_seedlink("off", &off.addr, &b, false, true),
        ]
    };

    // The engine connects at once, from the store, only the enabled source
    // with auto-connect.
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    store_sources(&shared, configured(&auto, &by_hand, &off));
    let eng = startup_engine(&shared);
    let events = eng.events();
    let seen = next_statuses(&events, "the auto source", |l| ids(l) == ["auto"]);
    assert_eq!(seen[0].0, "auto");
    assert!(wait_until(Duration::from_secs(5), || !auto
        .sessions()
        .is_empty()));
    assert_eq!(eng.inspect().unwrap().source, "auto");
    assert_eq!(eng.inspect().unwrap().subscribed, vec![a.clone()]);
    std::thread::sleep(Duration::from_millis(200));
    assert!(by_hand.sessions().is_empty(), "auto_connect is off");
    assert!(off.sessions().is_empty(), "the source is disabled");

    // The configured list was recorded as applied: nothing waits for Apply
    // until the settings change.
    assert!(!shared.config.view().unwrap().needs_apply);
    let edited = upsert(
        &shared,
        configured_seedlink("off", &off.addr, &b, true, true),
    );
    assert!(edited.needs_apply, "an edit after startup waits for Apply");
    std::thread::sleep(Duration::from_millis(200));
    assert!(off.sessions().is_empty(), "an edit connected before Apply");
    eng.shutdown();

    // An engine that is not asked to run the startup steps connects
    // nothing.
    let auto = MockSeedlink::spawn(None, Vec::new());
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    store_sources(&shared, configured(&auto, &by_hand, &off));
    let eng = Engine::spawn(
        EngineConfig {
            shared: Some(Arc::clone(&shared)),
            ..test_config()
        },
        clock(1_700_000_000.0),
    );
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        auto.sessions().is_empty(),
        "connected without startup_steps"
    );
    assert_eq!(eng.inspect().unwrap().source, "");
    eng.shutdown();
}

#[test]
fn startup_runs_once_per_engine() {
    let a = Nslc::new("TW", "NACB", "", "BHZ");
    let first = MockSeedlink::spawn(None, Vec::new());
    let later = MockSeedlink::spawn(None, Vec::new());
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    let sources = vec![configured_seedlink("first", &first.addr, &a, true, true)];
    store_sources(&shared, sources.clone());
    let eng = startup_engine(&shared);
    assert!(wait_until(Duration::from_secs(5), || first
        .sessions()
        .len()
        == 1));

    // A page that loads again edits the settings: nothing connects or
    // reconnects (docs/STATE.md, "Startup").
    upsert(
        &shared,
        configured_seedlink("later", &later.addr, &a, true, true),
    );
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(first.sessions().len(), 1, "the startup ran again");
    assert!(later.sessions().is_empty(), "the startup ran again");
    assert_eq!(eng.inspect().unwrap().source, "first");

    // An offline engine on the same settings never runs it.
    let offline = Engine::spawn(
        EngineConfig {
            shared: Some(Arc::clone(&shared)),
            startup_steps: true,
            offline: true,
            ..test_config()
        },
        clock(1_700_000_000.0),
    );
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(offline.inspect().unwrap().source, "");
    assert!(later.sessions().is_empty());
    assert_eq!(first.sessions().len(), 1);
    offline.shutdown();
    eng.shutdown();
}

#[test]
fn disconnect_one_keeps_config_and_status_entry() {
    let a = Nslc::new("TW", "NACB", "", "BHZ");
    let b = Nslc::new("TW", "YULB", "", "BHZ");
    let sl_a = MockSeedlink::spawn(None, Vec::new());
    let sl_b = MockSeedlink::spawn(None, Vec::new());
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    store_sources(
        &shared,
        vec![
            configured_seedlink("a", &sl_a.addr, &a, true, true),
            configured_seedlink("b", &sl_b.addr, &b, true, true),
        ],
    );
    let before = shared.config.view().unwrap();
    let eng = startup_engine(&shared);
    let events = eng.events();
    next_statuses(&events, "both sources", |l| ids(l) == ["a", "b"]);
    assert!(wait_until(Duration::from_secs(5), || {
        sl_a.sessions().len() == 1 && sl_b.sessions().len() == 1
    }));

    eng.send(EngineCommand::DisconnectSource { id: "b".into() })
        .unwrap();
    let seen = next_statuses(&events, "b disconnected", |l| {
        l.iter().any(|s| s.id == "b" && s.phase == "disconnected")
    });
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_eq!(seen[0].0, "a");
    assert_ne!(seen[0].1, "disconnected");
    assert_eq!(seen[1], ("b".to_string(), "disconnected".to_string()));
    let now = eng.inspect().unwrap();
    assert_eq!(now.source, "a");
    assert_eq!(now.subscribed, vec![a.clone()]);

    // The settings are unchanged, and nothing waits for Apply.
    let after = shared.config.view().unwrap();
    assert_eq!(after.sources, before.sources);
    assert!(!after.needs_apply);
    // `a` kept its connection.
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(sl_a.sessions().len(), 1);

    // Connecting it again replaces the entry with its live status.
    eng.send(EngineCommand::ConnectSource { id: "b".into() })
        .unwrap();
    let seen = next_statuses(&events, "b back", |l| {
        l.len() == 2 && l.iter().all(|s| s.phase != "disconnected")
    });
    assert_eq!(
        seen.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
        ["a", "b"]
    );
    assert!(wait_until(Duration::from_secs(5), || sl_b.sessions().len() == 2));
    assert_eq!(eng.inspect().unwrap().source, "a +1");

    // Disconnecting the last one leaves both entries.
    eng.send(EngineCommand::DisconnectSource { id: "a".into() })
        .unwrap();
    eng.send(EngineCommand::DisconnectSource { id: "b".into() })
        .unwrap();
    let seen = next_statuses(&events, "both disconnected", |l| {
        l.len() == 2 && l.iter().all(|s| s.phase == "disconnected")
    });
    assert_eq!(seen.len(), 2);
    assert_eq!(eng.inspect().unwrap().phase, LinkPhase::Disconnected);
    assert_eq!(shared.config.view().unwrap().sources, before.sources);
    eng.shutdown();
}

#[test]
fn apply_connects_enabled_and_clears_needs_apply() {
    let a = Nslc::new("TW", "NACB", "", "BHZ");
    let b = Nslc::new("TW", "YULB", "", "BHZ");
    let c = Nslc::new("TW", "SSLB", "", "BHZ");
    let sl_a = MockSeedlink::spawn(None, Vec::new());
    let sl_b = MockSeedlink::spawn(None, Vec::new());
    let sl_c = MockSeedlink::spawn(None, Vec::new());
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    store_sources(
        &shared,
        vec![
            configured_seedlink("a", &sl_a.addr, &a, true, true),
            configured_seedlink("b", &sl_b.addr, &b, true, false),
        ],
    );
    let eng = startup_engine(&shared);
    assert!(wait_until(Duration::from_secs(5), || sl_a.sessions().len() == 1));
    assert_eq!(eng.inspect().unwrap().source, "a");
    assert!(!shared.config.view().unwrap().needs_apply);

    // A new source is saved, not connected.
    let view = upsert(
        &shared,
        configured_seedlink("c", &sl_c.addr, &c, true, false),
    );
    assert!(view.needs_apply);
    std::thread::sleep(Duration::from_millis(200));
    assert!(sl_c.sessions().is_empty(), "an edit connected before Apply");

    // Apply connects every enabled source, auto-connect or not, and the
    // engine records them as applied.
    eng.send(EngineCommand::ApplySources).unwrap();
    assert!(!shared.config.view().unwrap().needs_apply);
    let now = eng.inspect().unwrap();
    assert_eq!(now.source, "a +2");
    assert_eq!(now.subscribed, {
        let mut all = vec![a.clone(), b.clone(), c.clone()];
        all.sort();
        all
    });
    assert!(wait_until(Duration::from_secs(5), || {
        !sl_b.sessions().is_empty() && !sl_c.sessions().is_empty()
    }));

    // Disabling one and applying drops it from the running set.
    upsert(
        &shared,
        configured_seedlink("b", &sl_b.addr, &b, false, false),
    );
    assert!(shared.config.view().unwrap().needs_apply);
    eng.send(EngineCommand::ApplySources).unwrap();
    assert!(!shared.config.view().unwrap().needs_apply);
    assert_eq!(eng.inspect().unwrap().source, "a +1");
    eng.shutdown();
}

// ------------------------------------- subscriptions owned by the settings

/// What the mock servers below advertise in `INFO STREAMS`.
const PIN_STREAMS_XML: &str = r#"<?xml version="1.0"?>
<seedlink software="mock" organization="test">
  <station name="NACB" network="TW">
    <stream location="" seedname="BHZ" type="D"/>
  </station>
  <station name="YULB" network="TW">
    <stream location="" seedname="BHZ" type="D"/>
  </station>
  <station name="YOJ" network="JP">
    <stream location="" seedname="BHZ" type="D"/>
  </station>
  <station name="TATO" network="IU">
    <stream location="00" seedname="BHZ" type="D"/>
  </station>
</seedlink>"#;

/// The Taiwan filter of the sources below: it finds TW.NACB and TW.YULB.
const TW_FILTER: &str = "TW.*.*.BH?";

/// A SeedLink source at `addr` whose streams come from discovery with
/// `filter`, as the `sources` section holds it.
fn discovering_seedlink(id: &str, addr: &str, filter: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "name": id,
        "protocol": "seedlink",
        "enabled": true,
        "auto_connect": true,
        "endpoint": addr,
        "fdsn": "",
        "filter": filter,
    })
}

/// A mock SeedLink server that advertises [`PIN_STREAMS_XML`] once.
fn pin_server() -> MockSeedlink {
    MockSeedlink::spawn(Some(Ok(PIN_STREAMS_XML.into())), Vec::new())
}

/// Pins `pinned` in the settings, as a subscribe from an earlier session
/// left them.
fn store_pins(shared: &SharedState, pinned: &[&str]) {
    let pinned: Vec<String> = pinned.iter().map(|n| (*n).to_owned()).collect();
    shared.config.pin(&pinned).expect("pin");
}

/// The stored `(pinned, unpinned)` channels.
fn pins_of(shared: &SharedState) -> (Vec<String>, Vec<String>) {
    let section = shared.config.view().expect("view").subscriptions;
    (section.pinned, section.unpinned)
}

fn sorted(mut list: Vec<Nslc>) -> Vec<Nslc> {
    list.sort();
    list
}

/// Waits until the engine streams exactly `want`, then returns it.
fn wait_subscribed(eng: &qn_engine::EngineHandle, want: &[Nslc], what: &str) {
    let want = sorted(want.to_vec());
    assert!(
        wait_until(Duration::from_secs(5), || eng
            .inspect()
            .is_ok_and(|i| i.subscribed == want)),
        "{what}: want {want:?}, got {:?}",
        eng.inspect().map(|i| i.subscribed)
    );
}

/// The commands of the session on `sl` that streams (the one with `END`),
/// once there is one.
fn streaming_session(sl: &MockSeedlink) -> Vec<String> {
    assert!(
        wait_until(Duration::from_secs(5), || sl
            .sessions()
            .iter()
            .any(|cmds| cmds.iter().any(|c| c == "END"))),
        "no streaming session: {:?}",
        sl.sessions()
    );
    sl.sessions()
        .into_iter()
        .rev()
        .find(|cmds| cmds.iter().any(|c| c == "END"))
        .unwrap_or_default()
}

/// A temporary directory for a settings database that outlives one engine.
fn temp_store_dir(tag: &str) -> std::path::PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "qn-engine-store-{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn unsubscribed_discovered_stream_stays_off_after_reconnect() {
    let nacb = Nslc::new("TW", "NACB", "", "BHZ");
    let yulb = Nslc::new("TW", "YULB", "", "BHZ");
    let sl = pin_server();
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    store_sources(
        &shared,
        vec![discovering_seedlink("disc", &sl.addr, TW_FILTER)],
    );
    let eng = startup_engine(&shared);
    wait_subscribed(&eng, &[nacb.clone(), yulb.clone()], "the filter");

    // Turning off a stream the filter found unpins it in the settings.
    eng.send(EngineCommand::Unsubscribe(vec![yulb.clone()]))
        .unwrap();
    wait_subscribed(&eng, std::slice::from_ref(&nacb), "after unsubscribe");
    assert_eq!(
        pins_of(&shared),
        (Vec::new(), vec!["TW.YULB.--.BHZ".to_string()])
    );

    // Apply asks the server again (the mock answers INFO once, so a fresh
    // server stands in for the same one): the filter finds YULB again, and
    // the engine leaves it out (docs/STATE.md, "Subscriptions").
    let again = pin_server();
    upsert(
        &shared,
        discovering_seedlink("disc", &again.addr, TW_FILTER),
    );
    eng.send(EngineCommand::ApplySources).unwrap();
    let cmds = streaming_session(&again);
    assert!(cmds.iter().any(|c| c == "INFO STREAMS"), "{cmds:?}");
    assert!(cmds.iter().any(|c| c == "STATION NACB TW"), "{cmds:?}");
    assert!(!cmds.iter().any(|c| c == "STATION YULB TW"), "{cmds:?}");
    wait_subscribed(&eng, std::slice::from_ref(&nacb), "after Apply");
    eng.shutdown();

    // A restart on the same settings leaves it off too.
    let restarted = pin_server();
    upsert(
        &shared,
        discovering_seedlink("disc", &restarted.addr, TW_FILTER),
    );
    let eng = startup_engine(&shared);
    let cmds = streaming_session(&restarted);
    assert!(!cmds.iter().any(|c| c == "STATION YULB TW"), "{cmds:?}");
    wait_subscribed(&eng, std::slice::from_ref(&nacb), "after a restart");

    // Subscribing it again by hand pins it: it is back, and no longer off.
    eng.send(EngineCommand::Subscribe(vec![yulb.clone()]))
        .unwrap();
    wait_subscribed(&eng, &[nacb.clone(), yulb.clone()], "subscribed again");
    assert_eq!(
        pins_of(&shared),
        (vec!["TW.YULB.--.BHZ".to_string()], Vec::new())
    );
    eng.shutdown();
}

#[test]
fn pins_survive_restart() {
    let nacb = Nslc::new("TW", "NACB", "", "BHZ");
    let yulb = Nslc::new("TW", "YULB", "", "BHZ");
    let yoj = Nslc::new("JP", "YOJ", "", "BHZ");
    let tato = Nslc::new("IU", "TATO", "00", "BHZ");
    let dir = temp_store_dir("pins");
    let open = || {
        SharedState::new(
            SharedState::open_store(&dir).expect("open the settings"),
            ClockSpec::System,
        )
        .expect("shared state")
    };

    // First run: the store holds a pin from an earlier session, and the
    // engine streams it with no command from the page. The filter does not
    // find IU.TATO; its pin brings it in.
    let sl = pin_server();
    let shared = open();
    store_sources(
        &shared,
        vec![discovering_seedlink("disc", &sl.addr, TW_FILTER)],
    );
    store_pins(&shared, &["IU.TATO.00.BHZ"]);
    let eng = startup_engine(&shared);
    wait_subscribed(
        &eng,
        &[nacb.clone(), yulb.clone(), tato.clone()],
        "the stored pin",
    );

    // A channel subscribed by hand is pinned in the settings.
    eng.send(EngineCommand::Subscribe(vec![yoj.clone()]))
        .unwrap();
    wait_subscribed(
        &eng,
        &[nacb.clone(), yulb.clone(), tato.clone(), yoj.clone()],
        "subscribed by hand",
    );
    assert_eq!(
        pins_of(&shared).0,
        ["IU.TATO.00.BHZ".to_string(), "JP.YOJ.--.BHZ".to_string()]
    );
    eng.shutdown();
    drop(shared);

    // A restart opens the same file: the stored pins come back.
    let restarted = pin_server();
    let shared = open();
    upsert(
        &shared,
        discovering_seedlink("disc", &restarted.addr, TW_FILTER),
    );
    let eng = startup_engine(&shared);
    wait_subscribed(
        &eng,
        &[nacb.clone(), yulb.clone(), tato.clone(), yoj.clone()],
        "the pins after a restart",
    );
    let cmds = streaming_session(&restarted);
    assert!(cmds.iter().any(|c| c == "STATION YOJ JP"), "{cmds:?}");
    assert!(cmds.iter().any(|c| c == "STATION TATO IU"), "{cmds:?}");
    eng.shutdown();
    drop(shared);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn manual_engine_unsubscribe_leaves_config() {
    let bhz = Nslc::new("TW", "NACB", "", "BHZ");
    let bhn = Nslc::new("TW", "NACB", "", "BHN");
    let yoj = Nslc::new("JP", "YOJ", "", "BHZ");
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    store_pins(&shared, &["TW.NACB..BHZ"]);
    let before = shared.config.view().expect("view");

    let dir = temp_store_dir("manual");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let file = dir.join("nacb.mseed");
    let t0 = 1_700_000_000.0;
    std::fs::write(
        &file,
        encode_traces(&[
            trace_covering(&bhz, t0, t0 + 60.0, 20.0),
            trace_covering(&bhn, t0, t0 + 60.0, 20.0),
        ]),
    )
    .expect("write the file");

    // A manual window's engine: offline, on the same settings. Asked to run
    // the startup steps, it still does not.
    let eng = Engine::spawn(
        EngineConfig {
            shared: Some(Arc::clone(&shared)),
            startup_steps: true,
            offline: true,
            ..test_config()
        },
        clock(t0 + 120.0),
    );
    eng.send(EngineCommand::LoadMseed {
        paths: vec![file],
        append: false,
    })
    .unwrap();
    wait_subscribed(&eng, &[bhz.clone(), bhn.clone()], "the loaded file");

    // "Remove" in the manual window edits the dataset only (docs/STATE.md,
    // "Subscriptions"): the live pin of the same channel stays, nothing is unpinned.
    eng.send(EngineCommand::Unsubscribe(vec![bhz.clone()]))
        .unwrap();
    wait_subscribed(&eng, std::slice::from_ref(&bhn), "after remove");
    eng.send(EngineCommand::Subscribe(vec![yoj])).unwrap();
    // Commands run in order: once `inspect` answers, both have run.
    eng.inspect().expect("inspect");
    let after = shared.config.view().expect("view");
    assert_eq!(after.revision, before.revision, "the settings were written");
    assert_eq!(after.subscriptions, before.subscriptions);
    assert_eq!(
        pins_of(&shared),
        (vec!["TW.NACB.--.BHZ".to_string()], Vec::new())
    );
    eng.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a loaded file and its rows on screen take is counted by purpose,
/// and is gone with the rows and the file.
#[test]
fn the_memory_of_a_file_and_its_rows_is_counted() {
    let bhz = Nslc::new("TW", "NACB", "", "BHZ");
    let dir = temp_store_dir("memory");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let file = dir.join("nacb.mseed");
    let t0 = 1_700_000_000.0;
    let trace = trace_covering(&bhz, t0, t0 + 600.0, 100.0);
    let samples = trace.data.len();
    std::fs::write(&file, encode_traces(&[trace])).expect("write the file");
    let eng = Engine::spawn(
        EngineConfig {
            offline: true,
            ..test_config()
        },
        clock(t0 + 900.0),
    );
    assert_eq!(eng.memory(), Some(EngineMemory::default()));
    eng.send(EngineCommand::LoadMseed {
        paths: vec![file],
        append: false,
    })
    .unwrap();
    wait_subscribed(&eng, std::slice::from_ref(&bhz), "the loaded file");
    let loaded = eng.memory().unwrap();
    assert_eq!((loaded.channels, loaded.samples), (1, samples));
    // Packed: not even a byte a sample, for the few values of this one.
    assert!(loaded.waveforms > 0 && loaded.waveforms < samples);
    assert_eq!(loaded.drawing, DrawingMemory::default());

    let show = |rows: Vec<RowSpec>| {
        eng.send(EngineCommand::SetViewport(ViewportSpec {
            id: "main".into(),
            rows,
            window: TimeWindow::Fixed { t0, t1: t0 + 600.0 },
            px_width: 800.0,
            display: DisplayOptions::default(),
        }))
        .unwrap();
    };
    show(vec![
        RowSpec::new(bhz.clone(), RowKind::Wave),
        RowSpec::new(bhz, RowKind::Spectrogram),
    ]);
    let deadline = Instant::now() + Duration::from_secs(10);
    let drawn = loop {
        let drawing = eng.memory().unwrap().drawing;
        if drawing.levels > 0 && drawing.columns > 0 && drawing.spectra > 0 {
            break drawing;
        }
        assert!(Instant::now() < deadline, "nothing drawn: {drawing:?}");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(drawn.rows, 2);
    // Less than the samples it is made of, or drawing again would not pay.
    assert!(drawn.levels < 4 * samples && drawn.columns < 4 * samples);

    eng.send(EngineCommand::RemoveViewport("main".into()))
        .unwrap();
    assert_eq!(eng.memory().unwrap().drawing, DrawingMemory::default());
    eng.shutdown();
    assert_eq!(eng.memory(), None);
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------- one station registry

/// An FDSN station service that knows `XQ.<sta>` for each station of
/// `known` named in the query, at `(lat, lon)`, with an HHZ sensitivity of
/// 1e9 counts per m/s. Other services answer 204.
fn station_service(known: &'static [(&'static str, f64, f64)]) -> MockHttp {
    MockHttp::spawn(Arc::new(move |req| {
        if !req.target.contains("/fdsnws/station/") {
            return HttpReply::empty(204);
        }
        let mut body = String::from(
            "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n",
        );
        let mut any = false;
        for (sta, lat, lon) in known {
            if req.target.contains(sta) {
                any = true;
                body.push_str(&format!(
                    "XQ|{sta}|00|HHZ|{lat}|{lon}|50|0|0|-90|Sensor|1.0E9|1.0|m/s|20.0|2020-01-01T00:00:00|\n"
                ));
            }
        }
        if any {
            HttpReply::text(200, &body)
        } else {
            HttpReply::empty(204)
        }
    }))
}

/// A SeedLink source with explicit `streams` (no discovery) and `fdsn` as
/// its station service; empty `fdsn` streams only.
fn explicit_source(addr: &str, fdsn: &str, streams: Vec<Nslc>) -> DataSourceConfig {
    DataSourceConfig {
        id: "live".into(),
        name: "Live".into(),
        protocol: SourceProtocol::Seedlink,
        enabled: true,
        auto_connect: true,
        endpoint: addr.into(),
        fdsn: fdsn.into(),
        discover_taiwan: false,
        filter: String::new(),
        poll_secs: 10,
        use_seedlink: true,
        use_fdsn: !fdsn.is_empty(),
        streams,
    }
}

/// A manual window's engine on `shared`: offline, showing `file`.
fn manual_engine_showing(
    shared: &Arc<SharedState>,
    file: std::path::PathBuf,
    now: f64,
) -> qn_engine::EngineHandle {
    let eng = Engine::spawn(
        EngineConfig {
            shared: Some(Arc::clone(shared)),
            offline: true,
            ..test_config()
        },
        clock(now),
    );
    eng.send(EngineCommand::LoadMseed {
        paths: vec![file],
        append: false,
    })
    .unwrap();
    eng
}

/// The station `id` of the next station notice that `accept`s it.
fn station_where(
    events: &Receiver<EngineEvent>,
    id: &qn_core::StationId,
    what: &str,
    mut accept: impl FnMut(&qn_core::Station) -> bool,
) -> qn_core::Station {
    let mut found = None;
    let got = recv_matching(events, Duration::from_secs(10), |ev| {
        if let EngineEvent::StationsUpdated { stations } = ev
            && let Some(st) = stations.iter().find(|s| &s.id == id)
            && accept(st)
        {
            found = Some(st.clone());
            return true;
        }
        false
    });
    assert!(got.is_some(), "no station notice with {what}");
    found.expect("found")
}

/// A manual window's engine used to get one copy of the live
/// engine's stations when it loaded data. Both now read and write the one
/// registry in the shared state: what the live engine learned before the
/// load fills the dataset at once, and what it learns later reaches the
/// open window on its next tick, without any station list passed along.
#[test]
fn manual_engine_sees_coordinates_learned_by_live_engine() {
    let early = Nslc::new("XQ", "QNAA", "00", "HHZ");
    let late = Nslc::new("XQ", "QNBB", "00", "HHZ");
    let t0 = 1_700_000_000.0;
    let now = t0 + 600.0;
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    let fdsn = station_service(&[("QNAA", 23.5, 120.5), ("QNBB", 22.25, 121.25)]);
    let sl = MockSeedlink::spawn(None, Vec::new());

    // The live engine learns QNAA from its station service.
    let live = Engine::spawn(
        EngineConfig {
            shared: Some(Arc::clone(&shared)),
            ..test_config()
        },
        clock(now),
    );
    let live_events = live.events();
    live.send(EngineCommand::ConnectSources(vec![explicit_source(
        &sl.addr,
        &fdsn.url,
        vec![early.clone()],
    )]))
    .unwrap();
    station_where(&live_events, &early.station_id(), "QNAA located", |st| {
        st.lat == 23.5
    });
    assert!(shared.stations.knows(&early.station_id()));

    // A manual window loads both stations: QNAA comes located, with its
    // sensitivity; nothing is known about QNBB yet.
    let dir = temp_store_dir("registry");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let file = dir.join("both.mseed");
    std::fs::write(
        &file,
        encode_traces(&[
            trace_covering(&early, t0, t0 + 60.0, 20.0),
            trace_covering(&late, t0, t0 + 60.0, 20.0),
        ]),
    )
    .expect("write the file");
    let manual = manual_engine_showing(&shared, file, now);
    let manual_events = manual.events();
    let mut loaded = None;
    let got = recv_matching(&manual_events, Duration::from_secs(10), |ev| {
        if let EngineEvent::StationsUpdated { stations } = ev
            && stations.len() == 2
        {
            loaded = Some(stations.clone());
            return true;
        }
        false
    });
    assert!(got.is_some(), "the manual engine announced its stations");
    let loaded = loaded.expect("stations");
    let qnaa = loaded.iter().find(|s| s.id == early.station_id()).unwrap();
    assert_eq!((qnaa.lat, qnaa.lon), (23.5, 120.5));
    assert_eq!(qnaa.channels[0].sensitivity, Some(1.0e9));
    let qnbb = loaded.iter().find(|s| s.id == late.station_id()).unwrap();
    assert!(qnbb.lat.is_nan(), "QNBB is not known yet: {qnbb:?}");
    assert_eq!(qnbb.channels[0].sensitivity, None);

    // The live engine learns QNBB later; the open manual window gets it.
    live.send(EngineCommand::Subscribe(vec![late.clone()]))
        .unwrap();
    let qnbb = station_where(&manual_events, &late.station_id(), "QNBB located", |st| {
        st.lat.is_finite()
    });
    assert_eq!((qnbb.lat, qnbb.lon), (22.25, 121.25));
    assert_eq!(qnbb.channels.len(), 1, "the loaded channel, no more");
    assert_eq!(qnbb.channels[0].sensitivity, Some(1.0e9));
    assert_eq!(manual.inspect().expect("inspect").subscribed.len(), 2);

    live.shutdown();
    manual.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

/// The live and manual engines each opened a table cache of their own
/// on the same `tt-cache` directory, so both could build the same station's
/// 3-D tables at once, writing one `.tmp` file. Every engine now builds
/// through the shared state's one table service: two windows showing the
/// same station, loaded at once, queue it once, build it once, and each
/// reports the progress of its own stations.
#[test]
fn two_engines_queue_a_station_table_once() {
    let nslc = Nslc::new("XQ", "QNTT", "00", "HHZ");
    let t0 = 1_700_000_000.0;
    let now = t0 + 600.0;
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    // Coordinates another engine learned, inside the small domain below.
    shared
        .stations
        .record([&qn_core::Station::new("XQ", "QNTT", 23.75, 121.0, 100.0)]);
    let dir = temp_store_dir("tables");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let file = dir.join("qntt.mseed");
    std::fs::write(
        &file,
        encode_traces(&[trace_covering(&nslc, t0, t0 + 60.0, 20.0)]),
    )
    .expect("write the file");
    let config = EngineConfig {
        shared: Some(Arc::clone(&shared)),
        offline: true,
        data_dir: Some(dir.clone()),
        auto_build_tables3d: true,
        // A small domain: a build takes a moment.
        table_params: qn_velocity::BuildParams {
            domain: qn_velocity::Domain {
                lat_min: 23.5,
                lat_max: 24.0,
                lon_min: 120.8,
                lon_max: 121.2,
                max_depth: 40.0,
                margin: 10.0,
            },
            march_h: 2.0,
        },
        ..test_config()
    };
    let engines: Vec<_> = (0..2)
        .map(|_| Engine::spawn(config.clone(), clock(now)))
        .collect();
    let events: Vec<_> = engines.iter().map(|eng| eng.events()).collect();
    for eng in &engines {
        eng.send(EngineCommand::LoadMseed {
            paths: vec![file.clone()],
            append: false,
        })
        .unwrap();
    }
    for (i, rx) in events.iter().enumerate() {
        let ready = recv_matching(rx, Duration::from_secs(120), |ev| {
            matches!(ev, EngineEvent::EventChanged(view)
                if view.tables.requested == 1
                    && view.tables.ready == 1
                    && view.tables.pending == 0
                    && view.tables.failed == 0)
        });
        assert!(ready.is_some(), "engine {i} reports its station's table");
    }
    assert_eq!(shared.tables.service_count(), 1, "one service for both");
    assert_eq!(shared.tables.builds(), 1, "the station was built once");
    assert!(dir.join("tt-cache").join("XQ.QNTT.tt3d").is_file());

    for eng in engines {
        eng.shutdown();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The global catalogue used to reach the live engine only, and an
/// offline engine asked to rebuild would have dropped its dataset's
/// stations. The desktop shell now sends `ApplyGlobalCatalog` to every
/// engine: the streaming one rebuilds, the manual one fills its dataset's
/// stations in place.
#[test]
fn global_catalog_ready_rebuilds_every_engine() {
    let _catalog = global_catalog_lock();
    let gc = Nslc::new("XQ", "QNGC", "00", "HHZ");
    let without = "#net\tsta\tlat\tlon\telev\tname\tactive\tend\n\
JP\tYOJ\t24.4672\t123.0113\t32\tYonagunijima Island\t1\t\n\
HK\tHKPS\t22.2776\t114.1415\t196.3\tPo Shan, Hong Kong\t1\t\n";
    qn_net::set_global_catalog(Arc::new(qn_net::GlobalStationCatalog::parse_tsv(without)));

    let t0 = 1_700_000_000.0;
    let now = t0 + 600.0;
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    let sl = MockSeedlink::spawn(None, Vec::new());
    let live = Engine::spawn(
        EngineConfig {
            shared: Some(Arc::clone(&shared)),
            ..test_config()
        },
        clock(now),
    );
    let live_events = live.events();
    live.send(EngineCommand::ConnectSources(vec![explicit_source(
        &sl.addr,
        "",
        vec![gc.clone()],
    )]))
    .unwrap();
    station_where(&live_events, &gc.station_id(), "QNGC listed", |st| {
        st.lat.is_nan()
    });

    let dir = temp_store_dir("global");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let file = dir.join("qngc.mseed");
    std::fs::write(
        &file,
        encode_traces(&[trace_covering(&gc, t0, t0 + 60.0, 20.0)]),
    )
    .expect("write the file");
    let manual = manual_engine_showing(&shared, file, now);
    let manual_events = manual.events();
    station_where(&manual_events, &gc.station_id(), "QNGC loaded", |st| {
        st.lat.is_nan()
    });

    // The catalogue finishes loading, now with QNGC; the shell tells every
    // engine.
    let with = format!("{without}XQ\tQNGC\t24.125\t121.625\t75\tGlobal Hill\t1\t\n");
    qn_net::set_global_catalog(Arc::new(qn_net::GlobalStationCatalog::parse_tsv(&with)));
    for eng in [&live, &manual] {
        eng.send(EngineCommand::ApplyGlobalCatalog).unwrap();
    }
    for (events, what) in [(&live_events, "live"), (&manual_events, "manual")] {
        let st = station_where(events, &gc.station_id(), what, |st| st.lat.is_finite());
        assert_eq!(
            (st.lat, st.lon, st.elev_m),
            (24.125, 121.625, 75.0),
            "{what}"
        );
        assert_eq!(st.name, "Global Hill", "{what}");
        assert_eq!(st.channels.len(), 1, "{what} keeps the channel");
    }
    assert_eq!(
        manual.inspect().expect("inspect").subscribed,
        vec![gc.clone()],
        "the manual engine keeps its dataset"
    );

    live.shutdown();
    manual.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}
