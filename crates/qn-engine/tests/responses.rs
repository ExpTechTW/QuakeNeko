//! Instrument responses in the settings store (P15): what an FDSN download
//! writes, and what a change does to every engine (docs/STATE.md D18).
//!
//! The engines look responses up through the one installed store (a
//! process-wide slot, as in the desktop app), so the tests here hold one
//! lock and each installs its own in-memory store.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError};
use qn_core::{Nslc, Station, StationId};
use qn_engine::{
    ClockSpec, DataSourceConfig, Engine, EngineClock, EngineCommand, EngineConfig, EngineEvent,
    FetchLimits, ManualClock, RESPONSES_TABLE, ResponseOrigin, SharedState, SourceProtocol,
    install_responses,
};

use common::{HttpReply, MockHttp, MockSeedlink, encode_traces, trace_covering};

static INSTALLED: Mutex<()> = Mutex::new(());

/// The store of `shared`, installed for every engine of this process.
fn install(shared: &SharedState) -> MutexGuard<'static, ()> {
    let guard = INSTALLED.lock().unwrap_or_else(PoisonError::into_inner);
    install_responses(shared.responses.clone());
    guard
}

fn test_config(shared: &Arc<SharedState>) -> EngineConfig {
    EngineConfig {
        tick: Duration::from_millis(50),
        workers: 4,
        limits: FetchLimits {
            backoff_initial_secs: 0.2,
            backoff_max_secs: 1.0,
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
        shared: Some(Arc::clone(shared)),
        ..EngineConfig::default()
    }
}

fn clock(now: f64) -> Arc<dyn EngineClock> {
    Arc::new(ManualClock::new(now))
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "qn-engine-responses-{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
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

/// The station `id` of the next station notice that `accept`s it.
fn station_where(
    events: &Receiver<EngineEvent>,
    id: &StationId,
    what: &str,
    mut accept: impl FnMut(&Station) -> bool,
) -> Station {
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

/// The sensitivity of the station's `cha` channel.
fn sensitivity(st: &Station, cha: &str) -> Option<f64> {
    st.channels
        .iter()
        .find(|c| c.cha == cha)
        .and_then(|c| c.sensitivity)
}

const STATION_HEADER: &str = "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n";

/// A StationXML `level=response` document for `nslc` from 2020 with `gain`.
fn response_xml(nslc: &Nslc, gain: f64) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1" schemaVersion="1.2">
  <Network code="{net}"><Station code="{sta}">
    <Latitude>23.5</Latitude><Longitude>120.5</Longitude><Elevation>50</Elevation>
    <Channel code="{cha}" locationCode="{loc}" startDate="2020-01-01T00:00:00Z">
      <Latitude>23.5</Latitude><Longitude>120.5</Longitude><Elevation>50</Elevation>
      <Depth>0</Depth><SampleRate>20</SampleRate>
      <Response><InstrumentSensitivity><Value>{gain}</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits><OutputUnits><Name>COUNTS</Name></OutputUnits>
      </InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#,
        net = nslc.net,
        sta = nslc.sta,
        loc = nslc.loc,
        cha = nslc.cha,
    )
}

/// An FDSN history fetch caches the epochs it downloads as `fdsn` rows of
/// the one store, and that write names the table, which is what the
/// desktop shell fans out to every window and engine (D18: downloads used
/// to reach no other engine).
#[test]
fn an_fdsn_history_fetch_caches_downloaded_epochs_and_marks_the_table() {
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    let _installed = install(&shared);
    let nslc = Nslc::new("XQ", "QNFD", "00", "HHZ");
    let now = 1_797_219_000.0_f64;
    let (t0, t1) = (now - 600.0, now - 300.0);
    let mseed = encode_traces(&[trace_covering(&nslc, t0, t1, 20.0)]);
    let xml = response_xml(&nslc, 6.0e8);
    let archive = MockHttp::spawn(Arc::new(move |req| {
        if req.target.contains("level=response") {
            HttpReply::text(200, &xml)
        } else if req.target.contains("/fdsnws/station/") {
            HttpReply::text(
                200,
                &format!(
                    "{STATION_HEADER}XQ|QNFD|00|HHZ|23.5|120.5|50|0|0|-90|Sensor||||20.0|2020-01-01T00:00:00|\n"
                ),
            )
        } else {
            HttpReply::bytes(200, "application/vnd.fdsn.mseed", mseed.clone())
        }
    }));
    let changes = shared.store.subscribe();

    let eng = Engine::spawn(
        EngineConfig {
            offline: true,
            ..test_config(&shared)
        },
        clock(now),
    );
    let events = eng.events();
    eng.send(EngineCommand::FetchHistory {
        fdsn_url: None,
        protocol: None,
        filter: None,
        t0,
        t1,
        channels: Vec::new(),
        targets: vec![qn_engine::HistoryFetchTarget {
            id: "archive".into(),
            name: "Archive (FDSN)".into(),
            protocol: SourceProtocol::Fdsn,
            endpoint: archive.url.clone(),
            filter: String::new(),
            channels: vec![nslc.clone()],
        }],
        fallback_sources: Vec::new(),
    })
    .unwrap();
    let st = station_where(&events, &nslc.station_id(), "the fetched station", |st| {
        sensitivity(st, "HHZ").is_some()
    });
    assert_eq!(sensitivity(&st, "HHZ"), Some(6.0e8));

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut marked = false;
    while Instant::now() < deadline && !marked {
        if let Ok(change) = changes.recv_timeout(Duration::from_millis(50)) {
            marked = change.tables.iter().any(|t| t == RESPONSES_TABLE);
        }
    }
    assert!(marked, "the download names the response table");
    let rows = shared.responses.query("QNFD", 10).expect("query");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].source_file, format!("FDSN ({})", archive.url));
    assert_eq!(rows[0].sensitivity, Some(6.0e8));
    let origin: String = shared
        .store
        .read(|c| {
            c.query_row(
                "SELECT origin FROM response_epochs WHERE sta = 'QNFD'",
                [],
                |r| r.get(0),
            )
            .map_err(qn_engine::StoreError::from)
        })
        .expect("origin");
    assert_eq!(origin, ResponseOrigin::Fdsn.as_str());
    eng.shutdown();
}

/// A station service that lists `XQ.QNRS` located, with no sensitivity.
fn bare_station_service() -> MockHttp {
    MockHttp::spawn(Arc::new(|req| {
        if req.target.contains("/fdsnws/station/") && req.target.contains("QNRS") {
            HttpReply::text(
                200,
                &format!(
                    "{STATION_HEADER}XQ|QNRS|00|HHZ|23.5|120.5|50|0|0|-90|Sensor||||20.0|2020-01-01T00:00:00|\n"
                ),
            )
        } else {
            HttpReply::empty(204)
        }
    }))
}

/// D18: a response imported, replaced or deleted reaches the live engine
/// and a manual one alike on `RefreshResponses` (which the desktop shell
/// sends to every engine on each change of the table). Before P15 a
/// streaming engine kept a deleted response, never took a replaced one,
/// and handed what the store filled to the shared registry, where it
/// outlived the epoch.
#[test]
fn a_response_change_reaches_every_engine_and_never_the_registry() {
    let shared = SharedState::in_memory(ClockSpec::System).expect("store");
    let _installed = install(&shared);
    let nslc = Nslc::new("XQ", "QNRS", "00", "HHZ");
    let id = nslc.station_id();
    let t0 = 1_700_000_000.0;
    let now = t0 + 600.0;
    let fdsn = bare_station_service();
    let sl = MockSeedlink::spawn(None, Vec::new());

    let live = Engine::spawn(test_config(&shared), clock(now));
    let live_events = live.events();
    live.send(EngineCommand::ConnectSources(vec![DataSourceConfig {
        id: "live".into(),
        name: "Live".into(),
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
        streams: vec![nslc.clone()],
    }]))
    .unwrap();
    let st = station_where(&live_events, &id, "QNRS located", |st| st.lat == 23.5);
    assert_eq!(sensitivity(&st, "HHZ"), None);

    let dir = temp_dir("d18");
    let file = dir.join("qnrs.mseed");
    std::fs::write(
        &file,
        encode_traces(&[trace_covering(&nslc, t0, t0 + 60.0, 20.0)]),
    )
    .expect("write the file");
    let manual = Engine::spawn(
        EngineConfig {
            offline: true,
            ..test_config(&shared)
        },
        clock(now),
    );
    let manual_events = manual.events();
    manual
        .send(EngineCommand::LoadMseed {
            paths: vec![file],
            append: false,
        })
        .unwrap();
    let st = station_where(&manual_events, &id, "QNRS loaded", |_| true);
    assert_eq!(sensitivity(&st, "HHZ"), None);

    let refresh_both = |want: Option<f64>, what: &str| {
        for eng in [&live, &manual] {
            eng.send(EngineCommand::RefreshResponses {
                clear_missing: true,
            })
            .unwrap();
        }
        for (events, who) in [(&live_events, "live"), (&manual_events, "manual")] {
            let st = station_where(events, &id, &format!("{who}: {what}"), |st| {
                sensitivity(st, "HHZ") == want
            });
            assert_eq!(sensitivity(&st, "HHZ"), want);
        }
        // Whatever the store filled stays out of the shared registry.
        if let Some(known) = shared.stations.get(&id) {
            assert_eq!(sensitivity(&known, "HHZ"), None, "{what}: {known:?}");
        }
    };
    let import = |gain: f64| {
        let path = dir.join(format!("qnrs-{gain}.xml"));
        std::fs::write(&path, response_xml(&nslc, gain)).expect("write the response");
        shared
            .responses
            .import_paths(&[path])
            .expect("import the response");
    };

    import(4.2e8);
    refresh_both(Some(4.2e8), "imported");
    import(7.7e8);
    refresh_both(Some(7.7e8), "replaced");
    let rows = shared.responses.query("QNRS", 10).expect("query");
    assert_eq!(rows.len(), 1);
    shared
        .responses
        .delete_epoch("XQ", "QNRS", "00", "HHZ", rows[0].start_ms)
        .expect("delete");
    refresh_both(None, "deleted");
    assert!(shared.stations.knows(&id), "the live engine shared QNRS");

    live.shutdown();
    manual.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}
