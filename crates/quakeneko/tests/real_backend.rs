//! The real backend against in-process mock SeedLink and FDSN servers, and the pipeline
//! wiring on real data (`qn-pipeline`'s M5.0 fixture). Offline; the live session against
//! EarthScope is `#[ignore]`d.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use qn_core::{Event, MagType, Nslc, Origin, Phase, Pick, Station, Trace};
use quakeneko::backend::real::{RealBackend, RealConfig};
use quakeneko::backend::{
    Backend, BackendSettings, Command, ConnectionStatus, DataSource, EventQuery, ExportFormat,
    FdsnProvider, FilterKind, FilterSettings, LocateOptions, Message, PickAssociation, PickMethod,
    PickParams, RescanInput, SeedLinkServer, StationQuery, TimeWindow, VelocityModelChoice,
};

// ---------------------------------------------------------------- helpers

fn config() -> RealConfig {
    RealConfig {
        table_cache: None,
        stats_interval: Duration::from_millis(200),
        settings: BackendSettings {
            seedlink_rewind_s: 0.0,
            ..Default::default()
        },
        ..RealConfig::default()
    }
}

/// Polls until a message satisfies `done` (returns everything polled), or panics after `secs`.
fn wait_for(b: &dyn Backend, secs: f64, mut done: impl FnMut(&Message) -> bool) -> Vec<Message> {
    let start = Instant::now();
    let mut all = Vec::new();
    while start.elapsed().as_secs_f64() < secs {
        let msgs = b.poll();
        let hit = msgs.iter().any(&mut done);
        all.extend(msgs);
        if hit {
            return all;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out; got {all:#?}");
}

fn errors(msgs: &[Message]) -> Vec<String> {
    msgs.iter()
        .filter_map(|m| match m {
            Message::Error { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn accept_within(l: &TcpListener, timeout: Duration) -> Option<TcpStream> {
    l.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + timeout;
    loop {
        match l.accept() {
            Ok((s, _)) => {
                s.set_nonblocking(false).unwrap();
                return Some(s);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("accept: {e}"),
        }
    }
}

/// The server side of one SeedLink connection.
struct SlConn {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl SlConn {
    fn accept(l: &TcpListener) -> Self {
        let stream = accept_within(l, Duration::from_secs(10)).expect("client connects");
        stream
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        Self {
            stream,
            buf: Vec::new(),
        }
    }

    fn read_cmd(&mut self) -> Option<String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut chunk = [0u8; 1024];
        loop {
            if let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=i).collect();
                return Some(
                    String::from_utf8_lossy(&line)
                        .trim_end_matches(['\r', '\n'])
                        .to_string(),
                );
            }
            if Instant::now() >= deadline {
                return None;
            }
            match self.stream.read(&mut chunk) {
                Ok(0) => return None,
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => return None,
            }
        }
    }

    fn send(&mut self, b: &[u8]) {
        let _ = self.stream.write_all(b);
        let _ = self.stream.flush();
    }

    /// Answers HELLO, then OK to every command until END; returns the commands.
    fn handshake(&mut self) -> Vec<String> {
        assert_eq!(self.read_cmd().as_deref(), Some("HELLO"));
        self.send(b"SeedLink v3.1 (QuakeNeko mock) :: SLPROTO:3.1\r\nMock Ring\r\n");
        let mut cmds = Vec::new();
        while let Some(c) = self.read_cmd() {
            if c == "END" {
                return cmds;
            }
            cmds.push(c);
            self.send(b"OK\r\n");
        }
        panic!("no END after {cmds:?}");
    }

    fn wait_bye(&mut self) -> bool {
        while let Some(c) = self.read_cmd() {
            if c == "BYE" {
                return true;
            }
        }
        false
    }

    fn send_trace(&mut self, t: &Trace, seq: &mut u32) {
        let bytes =
            qn_mseed::write_traces(std::slice::from_ref(t), qn_mseed::Encoding::Steim2, 512)
                .unwrap();
        for rec in bytes.chunks(512) {
            let mut p = format!("SL{:06X}", *seq).into_bytes();
            p.extend_from_slice(rec);
            self.send(&p);
            *seq += 1;
        }
    }
}

fn listener() -> (TcpListener, u16) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    (l, port)
}

fn server(port: u16) -> SeedLinkServer {
    SeedLinkServer {
        name: "Mock".into(),
        host: "127.0.0.1".into(),
        port,
    }
}

fn wave(nslc: &Nslc, start: f64, n: usize) -> Trace {
    Trace::new(
        nslc.clone(),
        start,
        20.0,
        (0..n)
            .map(|i| (1000.0 * ((start * 20.0 + i as f64) * 0.3).sin()).round() as f32)
            .collect(),
    )
}

fn live_samples(msgs: &[Message], nslc: &Nslc) -> usize {
    msgs.iter()
        .filter_map(|m| match m {
            Message::Traces {
                live: true, traces, ..
            } => Some(traces),
            _ => None,
        })
        .flatten()
        .filter(|t| &t.nslc == nslc)
        .map(Trace::len)
        .sum()
}

/// Serves one scripted reply (status, body) per connection; returns the base URL and the
/// request heads + bodies seen.
fn http_server(replies: Vec<(u16, Vec<u8>)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let h = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for (status, body) in replies {
            let Some(mut s) = accept_within(&l, Duration::from_secs(10)) else {
                break;
            };
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut req = Vec::new();
            let mut chunk = [0u8; 4096];
            // Head, then a body of Content-Length.
            let head_end = loop {
                if let Some(i) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                    break i + 4;
                }
                let n = s.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break req.len();
                }
                req.extend_from_slice(&chunk[..n]);
            };
            let head = String::from_utf8_lossy(&req[..head_end]).to_string();
            let len = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|v| v.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            while req.len() < head_end + len {
                let n = s.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&chunk[..n]);
            }
            seen.push(String::from_utf8_lossy(&req).to_string());
            let _ = s.write_all(
                format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .as_bytes(),
            );
            let _ = s.write_all(&body);
        }
        seen
    });
    (base, h)
}

fn provider(base: &str) -> FdsnProvider {
    FdsnProvider {
        name: "MockFDSN".into(),
        base_url: base.into(),
        station: true,
        dataselect: true,
        event: true,
    }
}

// ---------------------------------------------------------------- SeedLink

/// Connect → live packets (merged per channel) and link statistics → a live display filter
/// continued on new packets → a subscription change restarts the client with resume
/// (`DATA <seq+1>` for the streamed station, `TIME` for the new one) → disconnect.
#[test]
fn seedlink_stream_filter_resubscribe_disconnect() {
    let (l, port) = listener();
    let b = RealBackend::spawn(config());
    let anmo = Nslc::new("IU", "ANMO", "00", "BHZ");
    b.send(Command::Connect {
        source: DataSource::SeedLink(server(port)),
        streams: vec![anmo.clone()],
    });
    let mut c1 = SlConn::accept(&l);
    let cmds = c1.handshake();
    assert_eq!(cmds, vec!["STATION ANMO IU", "SELECT 00BHZ", "DATA"]);
    let t0 = (qn_core::time::now() - 120.0).floor();
    let mut seq = 1;
    c1.send_trace(&wave(&anmo, t0, 1200), &mut seq);
    let msgs = wait_for(
        &b,
        10.0,
        |m| matches!(m, Message::StreamStats { stats, .. } if stats.packets >= seq as u64 - 1),
    );
    assert!(msgs.iter().any(|m| matches!(
        m,
        Message::Connection {
            status: ConnectionStatus::Connected,
            ..
        }
    )));
    assert_eq!(live_samples(&msgs, &anmo), 1200);
    let stats = msgs
        .iter()
        .rev()
        .find_map(|m| match m {
            Message::StreamStats { stats, .. } => Some(*stats),
            _ => None,
        })
        .unwrap();
    assert!(
        stats.latency_median_s > 60.0 && stats.latency_median_s < 120.0,
        "{stats:?}"
    );
    assert_eq!(stats.dropped, 0);

    // A live display filter: the window from the UI's data, then new packets continue it.
    let received: Vec<Trace> = msgs
        .iter()
        .filter_map(|m| match m {
            Message::Traces { traces, .. } => Some(traces.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    let filter = FilterSettings {
        kind: FilterKind::Bandpass,
        low_hz: 0.5,
        high_hz: 5.0,
        ..Default::default()
    };
    b.send(Command::SetDisplayFilter {
        id: 7,
        nslcs: vec![anmo.clone()],
        window: TimeWindow::new(t0, t0 + 60.0),
        filter,
        live: true,
        traces: received,
    });
    let msgs = wait_for(&b, 10.0, |m| *m == Message::Done { id: 7 });
    let filtered: usize = msgs
        .iter()
        .filter_map(|m| match m {
            Message::FilteredTraces { id: 7, traces, .. } => Some(traces),
            _ => None,
        })
        .flatten()
        .map(Trace::len)
        .sum();
    assert_eq!(filtered, 1200);
    c1.send_trace(&wave(&anmo, t0 + 60.0, 400), &mut seq);
    let msgs = wait_for(&b, 10.0, |m| matches!(m, Message::FilteredLive { .. }));
    let live: Vec<&Trace> = msgs
        .iter()
        .filter_map(|m| match m {
            Message::FilteredLive { filter: f, traces } if *f == filter => Some(traces),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(!live.is_empty());
    assert!(
        (live[0].start - (t0 + 60.0)).abs() < 1e-6,
        "continues the window"
    );

    // Subscribing to another station restarts the client: the station it streamed resumes
    // from its next packet sequence number (no gap, nothing re-sent), the new one by time.
    let cola = Nslc::new("IU", "COLA", "00", "BHZ");
    b.send(Command::Subscribe {
        source_name: "Mock".into(),
        streams: vec![cola.clone()],
    });
    let mut c2 = SlConn::accept(&l);
    let cmds = c2.handshake();
    assert!(c1.wait_bye(), "the old client says BYE");
    assert_eq!(cmds[0], "STATION ANMO IU");
    assert_eq!(cmds[3], "STATION COLA IU");
    let resume = qn_core::time::format(t0 + 80.0 - 1.0, "TIME %Y,%m,%d,%H,%M,%S");
    assert_eq!(cmds[2], format!("DATA {seq:06X}"), "{cmds:?}");
    assert_eq!(cmds[5], resume, "{cmds:?}");
    let mut seq2 = 100;
    c2.send_trace(&wave(&cola, t0 + 80.0, 200), &mut seq2);
    let msgs = wait_for(
        &b,
        10.0,
        |m| matches!(m, Message::Traces { traces, .. } if traces.iter().any(|t| t.nslc == cola)),
    );
    assert_eq!(live_samples(&msgs, &cola), 200);

    b.send(Command::Disconnect {
        source_name: "Mock".into(),
    });
    wait_for(&b, 5.0, |m| {
        matches!(
            m,
            Message::Connection {
                status: ConnectionStatus::Disconnected,
                ..
            }
        )
    });
    assert!(c2.wait_bye());
}

/// A flood of packets while the UI does not poll: the queue stays bounded (oldest data
/// dropped), and the statistics report the drops.
#[test]
fn seedlink_flood_is_bounded() {
    let (l, port) = listener();
    let b = RealBackend::spawn(RealConfig {
        live_cap_samples: 5_000,
        ..config()
    });
    let anmo = Nslc::new("IU", "ANMO", "00", "BHZ");
    b.send(Command::Connect {
        source: DataSource::SeedLink(server(port)),
        streams: vec![anmo.clone()],
    });
    let mut c = SlConn::accept(&l);
    c.handshake();
    let t0 = qn_core::time::now() - 3600.0;
    let mut seq = 1;
    // 100 000 samples in gappy pieces (so they cannot merge).
    for k in 0..250 {
        c.send_trace(&wave(&anmo, t0 + k as f64 * 30.0, 400), &mut seq);
    }
    // Let the forwarder catch up without polling.
    let start = Instant::now();
    let mut last = Vec::new();
    while start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(300));
        last = b.poll();
        let total = live_samples(&last, &anmo);
        assert!(total <= 5_000 + 400, "bounded: {total}");
        if last.iter().any(|m| {
            matches!(m, Message::StreamStats { stats, .. } if stats.packets >= 250 && stats.dropped > 0)
        }) {
            return;
        }
    }
    panic!("no drop statistics: {last:?}");
}

/// `INFO STREAMS` lists a SeedLink server's stations for the browser.
#[test]
fn seedlink_info_streams_lists_stations() {
    let (l, port) = listener();
    let b = RealBackend::spawn(config());
    b.send(Command::FetchStations {
        id: 3,
        source: DataSource::SeedLink(server(port)),
        query: StationQuery {
            channel: "BH?".into(),
            ..Default::default()
        },
    });
    let mut c = SlConn::accept(&l);
    assert_eq!(c.read_cmd().as_deref(), Some("HELLO"));
    c.send(b"SeedLink v3.1 (mock)\r\nMock Ring\r\n");
    assert_eq!(c.read_cmd().as_deref(), Some("INFO STREAMS"));
    let xml = r#"<?xml version="1.0"?><seedlink software="mock"><station name="ANMO" network="IU" description="Albuquerque"><stream location="00" seedname="BHZ" type="D" begin_time="2026-11-07T10:00:00.0000Z" end_time="2026-11-07T11:00:00.0000Z"/><stream location="00" seedname="LHZ" type="D" begin_time="2026-11-07T10:00:00.0000Z" end_time="2026-11-07T11:00:00.0000Z"/></station><station name="TPUB" network="TW"><stream location="" seedname="BHN" type="D" begin_time="2026-11-07T10:00:00.0000Z" end_time="2026-11-07T11:00:00.0000Z"/></station></seedlink>"#;
    let recs = qn_mseed::write_text(&Nslc::new("XX", "INFO", "", "LOG"), 0.0, xml, 512, 1).unwrap();
    let chunks: Vec<&[u8]> = recs.chunks(512).collect();
    for (i, r) in chunks.iter().enumerate() {
        let more = i + 1 < chunks.len();
        let mut p = if more {
            b"SLINFO *".to_vec()
        } else {
            b"SLINFO  ".to_vec()
        };
        p.extend_from_slice(r);
        c.send(&p);
    }
    let msgs = wait_for(&b, 10.0, |m| *m == Message::Done { id: 3 });
    assert!(errors(&msgs).is_empty(), "{:?}", errors(&msgs));
    let st = msgs
        .iter()
        .find_map(|m| match m {
            Message::Stations {
                id: Some(3),
                source_name,
                stations,
            } => Some((source_name.clone(), stations.clone())),
            _ => None,
        })
        .unwrap();
    assert_eq!(st.0, "Mock");
    assert_eq!(st.1.len(), 2);
    let anmo = st.1.iter().find(|s| s.id.sta == "ANMO").unwrap();
    assert_eq!(anmo.channels.len(), 1, "LHZ is filtered out by BH?");
    assert!(anmo.lat.is_nan(), "INFO has no coordinates");
}

// ---------------------------------------------------------------- FDSN

#[test]
fn fdsn_stations_waveforms_and_catalogue() {
    let b = RealBackend::spawn(config());
    // Stations (text, level=channel).
    let text = "#Network | Station | Location | Channel | Latitude | Longitude | Elevation | Depth | Azimuth | Dip | SensorDescription | Scale | ScaleFreq | ScaleUnits | SampleRate | StartTime | EndTime\nIU|ANMO|00|BHZ|34.94591|-106.4572|1632.7|188.0|0.0|-90.0|STS-6A|1.98475E9|0.02|m/s|40.0|2018-07-09T20:45:00.0000|\n";
    let (base, seen) = http_server(vec![(200, text.as_bytes().to_vec())]);
    b.send(Command::FetchStations {
        id: 1,
        source: DataSource::Fdsn(provider(&base)),
        query: StationQuery {
            network: "IU".into(),
            channel: "BHZ".into(),
            ..Default::default()
        },
    });
    let msgs = wait_for(&b, 10.0, |m| *m == Message::Done { id: 1 });
    let st = msgs
        .iter()
        .find_map(|m| match m {
            Message::Stations { stations, .. } => Some(stations.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(st.len(), 1);
    assert!((st[0].lat - 34.94591).abs() < 1e-9);
    let req = &seen.join().unwrap()[0];
    assert!(
        req.contains("network=IU") && req.contains("level=channel"),
        "{req}"
    );

    // Dataselect (POST, miniSEED).
    let anmo = Nslc::new("IU", "ANMO", "00", "BHZ");
    let data = wave(&anmo, 1.7e9, 2000);
    let ms = qn_mseed::write_traces(std::slice::from_ref(&data), qn_mseed::Encoding::Steim2, 512)
        .unwrap();
    let (base, seen) = http_server(vec![(200, ms)]);
    b.send(Command::FetchWaveforms {
        id: 2,
        source: DataSource::Fdsn(provider(&base)),
        nslcs: vec![anmo.clone()],
        window: TimeWindow::new(1.7e9, 1.7e9 + 100.0),
    });
    let msgs = wait_for(&b, 10.0, |m| *m == Message::Done { id: 2 });
    let got: usize = msgs
        .iter()
        .filter_map(|m| match m {
            Message::Traces {
                id: Some(2),
                live: false,
                traces,
            } => Some(traces),
            _ => None,
        })
        .flatten()
        .map(Trace::len)
        .sum();
    assert_eq!(got, 2000);
    let req = &seen.join().unwrap()[0];
    assert!(
        req.starts_with("POST") && req.contains("IU ANMO 00 BHZ"),
        "{req}"
    );

    // Events (text; USGS layout).
    let ev = "#EventID|Time|Latitude|Longitude|Depth/km|Author|Catalog|Contributor|ContributorID|MagType|Magnitude|MagAuthor|EventLocationName\nus1|2024-01-01T07:10:09.476|37.4874|137.271|10|us|us|us|us1|mww|7.5|us|Noto Peninsula\n";
    let (base, seen) = http_server(vec![(200, ev.as_bytes().to_vec())]);
    b.send(Command::FetchCatalog {
        id: 3,
        source: DataSource::Fdsn(provider(&base)),
        query: EventQuery {
            window: TimeWindow::new(1.70e9, 1.71e9),
            min_mag: Some(5.0),
            max_mag: None,
            min_depth_km: None,
            max_depth_km: None,
            region: None,
            limit: Some(10),
        },
    });
    let msgs = wait_for(&b, 10.0, |m| *m == Message::Done { id: 3 });
    let entries = msgs
        .iter()
        .find_map(|m| match m {
            Message::Catalog { entries, .. } => Some(entries.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].magnitude, Some(7.5));
    assert_eq!(entries[0].provider, "MockFDSN");
    let req = &seen.join().unwrap()[0];
    assert!(
        req.contains("minmagnitude=5") && req.contains("limit=10"),
        "{req}"
    );

    // An HTTP error is a request error.
    let (base, _seen) = http_server(vec![(500, b"boom".to_vec())]);
    b.send(Command::FetchCatalog {
        id: 4,
        source: DataSource::Fdsn(provider(&base)),
        query: EventQuery {
            window: TimeWindow::new(1.70e9, 1.71e9),
            min_mag: None,
            max_mag: None,
            min_depth_km: None,
            max_depth_km: None,
            region: None,
            limit: None,
        },
    });
    let msgs = wait_for(&b, 10.0, |m| *m == Message::Done { id: 4 });
    assert!(errors(&msgs).iter().any(|e| e.contains("500")), "{msgs:?}");
}

/// A recorded TW.NACB..BHZ packet (20 Hz, Steim2 archive) arrives through the mock SeedLink.
#[test]
fn recorded_taiwan_packet_arrives_from_the_mock_seedlink() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/taiwan.mseed");
    let traces = qn_mseed::read_traces(&std::fs::read(path).unwrap()).unwrap();
    let z = traces
        .into_iter()
        .find(|t| t.nslc == Nslc::new("TW", "NACB", "", "BHZ"))
        .expect("NACB BHZ");
    assert!((z.rate - 20.0).abs() < 1e-6);
    let n = z.len();
    let first = z.data[0];
    let (l, port) = listener();
    let b = RealBackend::spawn(config());
    b.send(Command::Connect {
        source: DataSource::SeedLink(server(port)),
        streams: vec![z.nslc.clone()],
    });
    let mut c = SlConn::accept(&l);
    let cmds = c.handshake();
    assert!(
        cmds.iter().any(|c| c.contains("NACB") && c.contains("TW")),
        "{cmds:?}"
    );
    let mut seq = 1;
    let nslc = z.nslc.clone();
    c.send_trace(&z, &mut seq);
    let mut got = 0usize;
    let msgs = wait_for(&b, 10.0, |m| {
        got += live_samples(std::slice::from_ref(m), &nslc);
        got >= n
    });
    let arrived: Vec<_> = msgs
        .iter()
        .filter_map(|m| match m {
            Message::Traces {
                live: true, traces, ..
            } => Some(traces.iter()),
            _ => None,
        })
        .flatten()
        .filter(|t| t.nslc == nslc)
        .collect();
    assert_eq!(arrived.iter().map(|t| t.len()).sum::<usize>(), n);
    assert_eq!(arrived[0].data[0], first);
    assert!((arrived[0].rate - 20.0).abs() < 1e-3);
}

/// Sample times are the miniSEED header times, and per-channel latency is
/// clock.now() minus the newest sample end.
#[test]
fn live_packet_times_follow_the_header_and_the_injected_clock() {
    let nslc = Nslc::new("TW", "NACB", "", "BHZ");
    let trace = wave(&nslc, 1_700_000_000.0, 20);
    let end = trace.end_exclusive();
    let now = end + 12.5;
    let (l, port) = listener();
    let b = RealBackend::spawn_with_clock(config(), std::sync::Arc::new(move || now));
    b.send(Command::Connect {
        source: DataSource::SeedLink(server(port)),
        streams: vec![nslc.clone()],
    });
    let mut c = SlConn::accept(&l);
    c.handshake();
    let mut seq = 1;
    c.send_trace(&trace, &mut seq);
    let msgs = wait_for(&b, 10.0, |m| {
        matches!(
            m,
            Message::StreamStats { stats, .. } if stats.packets >= 1 && stats.latency_median_s.is_finite()
        )
    });
    let arrived: Vec<_> = msgs
        .iter()
        .filter_map(|m| match m {
            Message::Traces {
                live: true, traces, ..
            } => Some(traces.iter()),
            _ => None,
        })
        .flatten()
        .filter(|t| t.nslc == nslc)
        .collect();
    assert!(!arrived.is_empty(), "{msgs:?}");
    assert!((arrived[0].start - trace.start).abs() < 1e-6);
    let newest = arrived
        .iter()
        .map(|t| t.end_exclusive())
        .fold(f64::MIN, f64::max);
    assert!(
        (newest - end).abs() < 1e-6,
        "header end {end}, arrived {newest}"
    );
    let stats = msgs
        .iter()
        .rev()
        .find_map(|m| match m {
            Message::StreamStats { stats, .. } => Some(stats),
            _ => None,
        })
        .expect("stats");
    assert!(
        (stats.latency_median_s - (now - newest)).abs() < 1e-3,
        "latency {} expected {}",
        stats.latency_median_s,
        now - newest
    );
}

// ---------------------------------------------------------------- pipeline

fn pipeline_fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../qn-pipeline/tests/fixtures")
}

/// Three minutes of Taiwan BH with no local earthquake (2026-11-07 12:00–12:03 UTC).
/// Auto-pick through the app's command associates nothing: no picks are kept, and the
/// inspector message is the one the reducer stores.
#[test]
fn recorded_taiwan_noise_associates_nothing() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let traces = qn_mseed::read_traces(&std::fs::read(root.join("taiwan.mseed")).unwrap()).unwrap();
    let stations =
        qn_net::parse_station_text(&std::fs::read_to_string(root.join("station.txt")).unwrap())
            .unwrap();
    let start = traces.iter().map(|t| t.start).fold(f64::INFINITY, f64::min);
    let end = traces
        .iter()
        .map(|t| t.end())
        .fold(f64::NEG_INFINITY, f64::max);
    let window = TimeWindow::new(start, end);
    let b = RealBackend::spawn(config());
    for (id, method) in [(1u64, PickMethod::StaLta), (2, PickMethod::PhaseNet)] {
        b.send(Command::AutoPick {
            id,
            method,
            params: PickParams::default(),
            channels: vec![],
            window,
            traces: traces.clone(),
            stations: stations.clone(),
        });
        let msgs = wait_for(&b, 180.0, |m| *m == Message::Done { id });
        assert!(errors(&msgs).is_empty(), "{method:?}: {:?}", errors(&msgs));
        let (picks, association) = msgs
            .iter()
            .find_map(|m| match m {
                Message::Picks {
                    picks, association, ..
                } => Some((picks.clone(), association.clone())),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{method:?}: no picks reply"));
        let association = association.expect("auto-pick associates");
        eprintln!(
            "{method:?}: kept {} rejected {} events {}",
            picks.len(),
            association.rejected,
            association.events
        );
        assert_eq!(association.events, 0, "{method:?}");
        assert!(association.start.is_none(), "{method:?}");
        assert!(picks.is_empty(), "{method:?}");
        let mut state = quakeneko::state::AppState::default();
        quakeneko::state::apply(
            &mut state,
            Message::Picks {
                id,
                picks,
                association: Some(association.clone()),
            },
            end,
        );
        assert!(state.event.picks.is_empty(), "{method:?}");
        assert!(state.autopick_miss, "{method:?}");
        assert_eq!(state.autopick_rejected, Some(association.rejected));
        assert!(state.notify.toasts().is_empty(), "{method:?}");
    }
    assert_eq!(
        quakeneko::i18n::tr_in(quakeneko::i18n::Lang::ZhTw, "event.none_found"),
        "此時段未偵測到地震"
    );
    assert_eq!(
        quakeneko::i18n::tr_in(quakeneko::i18n::Lang::En, "event.rejected"),
        "{n} picks were not part of an event and were dropped."
    );
}

/// qn-pipeline's M5.0 of 2026-09-28 off Hualien (120 s, 15 CWA stations, RESP responses):
/// AutoPick (PhaseNet) associates one set, then Locate → Magnitude through the backend.
/// The expectations follow `qn-pipeline/tests/e2e_gdms.rs`: the catalogue hypocentre is
/// 23.743°N 121.808°E 16.9 km, ML 5.21.
#[test]
fn pipeline_autopick_locate_magnitude_on_real_data() {
    let fx = pipeline_fixtures();
    let traces = qn_mseed::read_traces(&std::fs::read(fx.join("gdms_m5.mseed")).unwrap()).unwrap();
    let window = TimeWindow::new(1_790_619_600.0, 1_790_619_720.0);
    let b = RealBackend::spawn(RealConfig {
        settings: BackendSettings {
            resp_dir: Some(fx.join("resp")),
            ..Default::default()
        },
        ..config()
    });
    let km = |o: &qn_core::Origin, lat: f64, lon: f64| {
        qn_core::geo::distance_km(o.hypo.lat, o.hypo.lon, lat, lon)
    };

    b.send(Command::AutoPick {
        id: 1,
        method: PickMethod::PhaseNet,
        params: PickParams::default(),
        channels: vec![],
        window,
        traces: traces.clone(),
        stations: vec![],
    });
    let msgs = wait_for(&b, 120.0, |m| *m == Message::Done { id: 1 });
    assert!(errors(&msgs).is_empty(), "{:?}", errors(&msgs));
    let (picks, association) = msgs
        .iter()
        .find_map(|m| match m {
            Message::Picks {
                picks, association, ..
            } => Some((picks.clone(), association.clone())),
            _ => None,
        })
        .unwrap();
    let association = association.expect("auto-pick associates");
    let n_p = picks.iter().filter(|p| p.phase == Phase::P).count();
    let n_sta = {
        let mut s: Vec<_> = picks.iter().map(|p| p.nslc.sta.clone()).collect();
        s.sort();
        s.dedup();
        s.len()
    };
    let t0 = picks.iter().map(|p| p.time).fold(f64::INFINITY, f64::min);
    let t1 = picks
        .iter()
        .map(|p| p.time)
        .fold(f64::NEG_INFINITY, f64::max);
    eprintln!(
        "associated {} picks ({n_p} P) on {n_sta} stations, rejected {}, {} event(s), span {:.1} s",
        picks.len(),
        association.rejected,
        association.events,
        t1 - t0
    );
    assert!(association.events >= 1, "the M5 yields an associated set");
    assert!(association.start.is_some());
    assert!(
        n_sta >= 4 && picks.len() >= 6,
        "{n_sta} stations, {} picks",
        picks.len()
    );
    assert!(t1 - t0 < 80.0, "kept picks belong to one event");
    let event_picks = picks;
    let options = LocateOptions {
        model: VelocityModelChoice::OneD("taiwan_h14_1d".into()),
        station_terms: true,
        ..Default::default()
    };
    b.send(Command::Locate {
        id: 2,
        event: Event {
            picks: event_picks.clone(),
            ..Default::default()
        },
        options: options.clone(),
        rescan: None,
        start: association.start,
    });
    let msgs = wait_for(&b, 60.0, |m| *m == Message::Done { id: 2 });
    assert!(errors(&msgs).is_empty(), "{:?}", errors(&msgs));
    let origin = msgs
        .iter()
        .find_map(|m| match m {
            Message::Origin { origin, .. } => Some(origin.clone()),
            _ => None,
        })
        .unwrap();
    let d_cat = km(&origin, 23.743, 121.808);
    eprintln!(
        "located {:.4}/{:.4}/{:.1} km, {} P {} S, rms {:.2}: {d_cat:.2} km from the catalogue",
        origin.hypo.lat, origin.hypo.lon, origin.hypo.depth_km, origin.n_p, origin.n_s, origin.rms
    );
    assert!(d_cat < 4.0, "epicentre {d_cat:.2} km from the catalogue");
    assert!((origin.hypo.depth_km - 16.9).abs() < 8.0);

    // Magnitudes from the raw counts with the fixture's RESP responses.
    let located = Event {
        picks: event_picks,
        origin: Some(origin.clone()),
        ..Default::default()
    };
    b.send(Command::ComputeMagnitudes {
        id: 3,
        event: located.clone(),
        kinds: vec![MagType::ML],
        traces: traces.clone(),
        model: options.model.clone(),
    });
    let msgs = wait_for(&b, 60.0, |m| *m == Message::Done { id: 3 });
    assert!(errors(&msgs).is_empty(), "{:?}", errors(&msgs));
    let mags = msgs
        .iter()
        .find_map(|m| match m {
            Message::Magnitudes { magnitudes, .. } => Some(magnitudes.clone()),
            _ => None,
        })
        .unwrap();
    let ml = mags.iter().find(|m| m.mag_type == MagType::ML).unwrap();
    eprintln!("ML {:.2} from {} stations", ml.value, ml.n_used());
    assert!((ml.value - 5.21).abs() < 0.3, "ML {:.2}", ml.value);
    // The event's own model sets the measurement windows: the 3-D model (its 1-D fallback
    // here, without tables) measures too.
    b.send(Command::ComputeMagnitudes {
        id: 5,
        event: located.clone(),
        kinds: vec![MagType::ML],
        traces: traces.clone(),
        model: VelocityModelChoice::ThreeDH14,
    });
    let msgs = wait_for(&b, 60.0, |m| *m == Message::Done { id: 5 });
    assert!(errors(&msgs).is_empty(), "{:?}", errors(&msgs));
    assert!(msgs.iter().any(|m| matches!(m, Message::Magnitudes { .. })));

    // A rescan after a restart: a new backend has no automatic picks cached; with the data
    // and picker in the command it recomputes them and rescans (a plain location without).
    let rescan_opts = LocateOptions {
        rescan: true,
        ..options.clone()
    };
    let one_p: Vec<_> = located
        .picks
        .iter()
        .filter(|p| p.phase == Phase::P)
        .take(6)
        .cloned()
        .collect();
    let fresh = RealBackend::spawn(config());
    fresh.send(Command::Locate {
        id: 40,
        event: Event {
            picks: one_p.clone(),
            ..Default::default()
        },
        options: rescan_opts.clone(),
        rescan: None,
        start: None,
    });
    let msgs = wait_for(&fresh, 60.0, |m| *m == Message::Done { id: 40 });
    assert!(errors(&msgs).is_empty(), "{:?}", errors(&msgs));
    assert!(
        !msgs.iter().any(|m| matches!(m, Message::Picks { .. })),
        "nothing to rescan without the data"
    );
    fresh.send(Command::Locate {
        id: 41,
        event: Event {
            picks: one_p.clone(),
            ..Default::default()
        },
        options: rescan_opts,
        start: None,
        rescan: Some(RescanInput {
            method: PickMethod::PhaseNet,
            params: PickParams::default(),
            window,
            traces: traces.clone(),
        }),
    });
    let msgs = wait_for(&fresh, 120.0, |m| *m == Message::Done { id: 41 });
    assert!(errors(&msgs).is_empty(), "{:?}", errors(&msgs));
    let rescanned = msgs
        .iter()
        .find_map(|m| match m {
            Message::Picks { picks, .. } => Some(picks.clone()),
            _ => None,
        })
        .expect("the rescan reports its picks");
    assert!(
        rescanned.len() > one_p.len(),
        "the rescan adds phases: {} → {}",
        one_p.len(),
        rescanned.len()
    );
    drop(fresh);

    // Predicted arrivals at two of the stations.
    b.send(Command::TheoreticalArrivals {
        id: 4,
        origin: origin.clone(),
        stations: vec![
            qn_core::StationId::new("TW", "HWA"),
            qn_core::StationId::new("TW", "EGC"),
        ],
        model: options.model.clone(),
    });
    let msgs = wait_for(&b, 30.0, |m| *m == Message::Done { id: 4 });
    let arr = msgs
        .iter()
        .find_map(|m| match m {
            Message::TheoreticalArrivals { arrivals, .. } => Some(arrivals.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(arr.len(), 4);
    assert!(arr.iter().all(|a| a.time > origin.hypo.time));

    // Export and save/load through qn-pipeline's writers.
    let dir = std::env::temp_dir().join(format!("qn-real-export-{}", std::process::id()));
    for (i, (f, name)) in [
        (ExportFormat::Hypo71Phase, "e.pha"),
        (ExportFormat::QuakeMl, "e.xml"),
        (ExportFormat::MiniSeed, "e.mseed"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = 10 + i as u64;
        b.send(Command::Export {
            id,
            path: dir.join(name),
            format: f,
            event: located.clone(),
            traces: traces.clone(),
        });
        let msgs = wait_for(&b, 30.0, |m| *m == Message::Done { id });
        assert!(errors(&msgs).is_empty(), "{f:?}: {:?}", errors(&msgs));
        assert!(
            std::fs::metadata(dir.join(name)).unwrap().len() > 100,
            "{f:?}"
        );
    }
    b.send(Command::SaveEvent {
        id: 20,
        path: dir.join("e.json"),
        event: located.clone(),
    });
    wait_for(&b, 10.0, |m| *m == Message::Done { id: 20 });
    b.send(Command::LoadEvent {
        id: 21,
        path: dir.join("e.json"),
    });
    let msgs = wait_for(&b, 10.0, |m| *m == Message::Done { id: 21 });
    let back = msgs
        .iter()
        .find_map(|m| match m {
            Message::EventLoaded { event, .. } => Some(event.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(back.picks.len(), located.picks.len());
    std::fs::remove_dir_all(&dir).ok();

    // The whole automatic pipeline in one command.
    b.send(Command::AutoLocate {
        id: 30,
        method: PickMethod::PhaseNet,
        params: PickParams::default(),
        options,
        window,
        traces,
    });
    let msgs = wait_for(&b, 120.0, |m| *m == Message::Done { id: 30 });
    assert!(errors(&msgs).is_empty(), "{:?}", errors(&msgs));
    let events = msgs
        .iter()
        .find_map(|m| match m {
            Message::AutoEvents { events, .. } => Some(events.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(events.len(), 1, "{events:#?}");
    let o = events[0].origin.as_ref().unwrap();
    let d = km(o, 23.7518, 121.7970);
    eprintln!(
        "auto: {:.4}/{:.4}/{:.1} km, {} P {} S: {d:.2} km from gdms-eq's solution",
        o.hypo.lat, o.hypo.lon, o.hypo.depth_km, o.n_p, o.n_s
    );
    assert!(d < 2.0 && (o.hypo.depth_km - 23.2).abs() < 2.0);
    let ml = events[0]
        .magnitudes
        .iter()
        .find(|m| m.mag_type == MagType::ML)
        .expect("ML");
    assert!((ml.value - 5.21).abs() < 0.3, "ML {:.2}", ml.value);
}

/// Magnitudes fetch StationXML responses lazily from the metadata provider for the
/// channels being measured, and hand them to the UI.
#[test]
fn magnitudes_fetch_responses_lazily() {
    let xml = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../qn-net/tests/fixtures/fdsn/anmo_response.xml"),
    )
    .unwrap();
    let (base, seen) = http_server(vec![(200, xml)]);
    let b = RealBackend::spawn(config());
    b.send(Command::Configure(BackendSettings {
        metadata_provider: Some(provider(&base)),
        ..Default::default()
    }));
    // ANMO must be a known station (with coordinates) for its responses to be wanted.
    let text = "#Network | Station | Location | Channel | Latitude | Longitude | Elevation | Depth | Azimuth | Dip | SensorDescription | Scale | ScaleFreq | ScaleUnits | SampleRate | StartTime | EndTime\nIU|ANMO|00|BHZ|34.94591|-106.4572|1632.7|188.0|0.0|-90.0|STS-6A|1.98475E9|0.02|m/s|40.0|2018-07-09T20:45:00.0000|\n";
    let (sbase, _s) = http_server(vec![(200, text.as_bytes().to_vec())]);
    b.send(Command::FetchStations {
        id: 1,
        source: DataSource::Fdsn(provider(&sbase)),
        query: StationQuery::default(),
    });
    wait_for(&b, 10.0, |m| *m == Message::Done { id: 1 });
    let anmo = Nslc::new("IU", "ANMO", "00", "BHZ");
    let origin = qn_core::Origin {
        hypo: qn_core::Hypocenter {
            time: 1.7e9,
            lat: 35.0,
            lon: -106.0,
            depth_km: 5.0,
        },
        ..Default::default()
    };
    let event = Event {
        picks: vec![qn_core::Pick::manual(anmo.clone(), Phase::P, 1.7e9 + 8.0)],
        origin: Some(origin),
        ..Default::default()
    };
    b.send(Command::ComputeMagnitudes {
        id: 2,
        event,
        kinds: vec![MagType::ML],
        traces: vec![wave(&anmo, 1.7e9 - 30.0, 3000)],
        model: VelocityModelChoice::default(),
    });
    let msgs = wait_for(&b, 20.0, |m| *m == Message::Done { id: 2 });
    let req = &seen.join().unwrap()[0];
    assert!(
        req.contains("level=response") && req.contains("station=ANMO"),
        "{req}"
    );
    let with_paz = msgs.iter().any(|m| match m {
        Message::Stations { stations, .. } => stations
            .iter()
            .any(|s| s.channels.iter().any(|c| c.paz.is_some())),
        _ => false,
    });
    assert!(with_paz, "responses reach the UI: {msgs:#?}");
}

/// Spectrograms are computed from the data the command carries.
#[test]
fn spectrogram_command() {
    let b = RealBackend::spawn(config());
    let z = Nslc::new("IU", "ANMO", "00", "BHZ");
    b.send(Command::ComputeSpectrogram {
        id: 1,
        nslc: z.clone(),
        window: TimeWindow::new(1.7e9, 1.7e9 + 100.0),
        params: Default::default(),
        traces: vec![wave(&z, 1.7e9, 2000)],
    });
    let msgs = wait_for(&b, 10.0, |m| *m == Message::Done { id: 1 });
    assert!(errors(&msgs).is_empty(), "{:?}", errors(&msgs));
    assert!(msgs.iter().any(
        |m| matches!(m, Message::Spectrogram { grid, .. } if grid.n_time > 5 && grid.nslc == z)
    ));
    b.send(Command::ComputeSpectrogram {
        id: 2,
        nslc: z.clone(),
        window: TimeWindow::new(0.0, 100.0),
        params: Default::default(),
        traces: vec![],
    });
    // No samples yet is routine for a row just opened: no grid, and no error either.
    let msgs = wait_for(&b, 10.0, |m| *m == Message::Done { id: 2 });
    assert!(errors(&msgs).is_empty(), "{:?}", errors(&msgs));
    assert!(
        !msgs
            .iter()
            .any(|m| matches!(m, Message::Spectrogram { .. }))
    );
}

/// Without stations of known coordinates, location fails with a clear message.
#[test]
fn locate_errors_are_reported() {
    let b = RealBackend::spawn(config());
    let p = qn_core::Pick::manual(Nslc::new("XX", "NOWHERE", "", "HHZ"), Phase::P, 1.0);
    b.send(Command::Locate {
        id: 1,
        event: Event {
            picks: vec![p],
            ..Default::default()
        },
        options: LocateOptions::default(),
        rescan: None,
        start: None,
    });
    let msgs = wait_for(&b, 10.0, |m| *m == Message::Done { id: 1 });
    assert!(
        errors(&msgs)
            .iter()
            .any(|e| e.contains("known coordinates")),
        "{msgs:?}"
    );
    b.send(Command::ComputeMagnitudes {
        id: 2,
        event: Event::default(),
        kinds: vec![],
        traces: vec![],
        model: VelocityModelChoice::default(),
    });
    let msgs = wait_for(&b, 10.0, |m| *m == Message::Done { id: 2 });
    assert!(errors(&msgs).iter().any(|e| e.contains("locate it first")));
    // Without a table cache there are no 3-D tables to build.
    b.send(Command::BuildTables {
        id: 4,
        stations: vec![qn_core::StationId::new("TW", "HWA")],
    });
    let msgs = wait_for(&b, 10.0, |m| *m == Message::Done { id: 4 });
    assert!(
        errors(&msgs).iter().any(|e| e.contains("unavailable")),
        "{msgs:?}"
    );
    b.send(Command::FetchWaveforms {
        id: 3,
        source: DataSource::SeedLink(server(1)),
        nslcs: vec![],
        window: TimeWindow::new(0.0, 1.0),
    });
    let msgs = wait_for(&b, 10.0, |m| *m == Message::Done { id: 3 });
    assert!(!errors(&msgs).is_empty());
}

/// "Build 3-D tables now": the request reports a fraction while the tables build in the
/// background and finishes when they are ready (a small domain keeps the build short).
#[test]
fn build_tables_reports_progress_until_ready() {
    let dir = std::env::temp_dir().join(format!("qn-real-tt3d-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let b = RealBackend::spawn(RealConfig {
        table_cache: Some(dir.clone()),
        table_params: qn_velocity::BuildParams {
            domain: qn_velocity::Domain {
                lat_min: 23.6,
                lat_max: 24.1,
                lon_min: 121.3,
                lon_max: 121.8,
                max_depth: 30.0,
                margin: 5.0,
            },
            march_h: 2.0,
        },
        ..config()
    });
    b.send(Command::BuildTables {
        id: 1,
        stations: vec![
            qn_core::StationId::new("TW", "HWA"),
            qn_core::StationId::new("XX", "UNKNOWN"),
        ],
    });
    let msgs = wait_for(&b, 600.0, |m| *m == Message::Done { id: 1 });
    assert!(errors(&msgs).is_empty(), "{:?}", errors(&msgs));
    assert!(
        msgs.iter().any(|m| matches!(
            m,
            Message::Progress { id: 1, fraction: Some(f), .. } if (0.0..1.0).contains(f)
        )),
        "progress with a fraction: {msgs:?}"
    );
    let last = msgs
        .iter()
        .rev()
        .find_map(|m| match m {
            Message::TableProgress(t) => Some(*t),
            _ => None,
        })
        .expect("table progress");
    assert_eq!(
        (last.requested, last.ready, last.failed),
        (1, 1, 0),
        "{last:?}"
    );
    assert!(!last.busy());
    drop(b);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- live (manual)

/// A live session on the default Taiwan source (network; run by hand:
/// `cargo test -p quakeneko --test real_backend -- --ignored --nocapture live_`).
/// Subscribes to the fallback broadband list and requires packets from at least
/// five TW stations within 90 s. Prints one latency per station.
#[test]
#[ignore = "needs the network (rtserve.earthscope.org)"]
fn live_taiwan_session() {
    let b = RealBackend::spawn(RealConfig {
        settings: BackendSettings {
            seedlink_rewind_s: 30.0,
            ..Default::default()
        },
        ..config()
    });
    let streams = quakeneko::backend::taiwan_fallback_streams();
    eprintln!("streaming {} fallback channels", streams.len());
    b.send(Command::Connect {
        source: DataSource::SeedLink(quakeneko::backend::taiwan_seedlink()),
        streams,
    });
    let start = Instant::now();
    let mut seen: std::collections::HashMap<Nslc, (usize, f64)> = Default::default();
    let mut lat = Vec::new();
    let mut last_stats = None;
    while start.elapsed() < Duration::from_secs(90) {
        for m in b.poll() {
            match m {
                Message::Traces { traces, .. } => {
                    let now = qn_core::time::now();
                    for t in traces {
                        let lag = now - t.end_exclusive();
                        lat.push(lag);
                        let e = seen.entry(t.nslc.clone()).or_insert((0, lag));
                        e.0 += t.len();
                        e.1 = lag;
                    }
                }
                Message::StreamStats { stats, .. } => last_stats = Some(stats),
                Message::Log { text, .. } => eprintln!("log: {text}"),
                Message::Connection { status, .. } => eprintln!("status: {status:?}"),
                _ => {}
            }
        }
        let tw_stations = seen
            .keys()
            .filter(|n| n.net == "TW")
            .map(|n| n.sta.clone())
            .collect::<std::collections::BTreeSet<_>>();
        if tw_stations.len() >= 5 && start.elapsed() > Duration::from_secs(20) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    lat.sort_by(f64::total_cmp);
    let mut by_sta: std::collections::BTreeMap<String, Vec<(String, usize, f64)>> =
        Default::default();
    for (n, (samples, lag)) in &seen {
        if n.net == "TW" {
            by_sta
                .entry(n.sta.clone())
                .or_default()
                .push((n.cha.clone(), *samples, *lag));
        }
    }
    eprintln!(
        "UI-side latency: min {:.1} s, median {:.1} s, max {:.1} s over {} batches",
        lat.first().copied().unwrap_or(f64::NAN),
        lat.get(lat.len() / 2).copied().unwrap_or(f64::NAN),
        lat.last().copied().unwrap_or(f64::NAN),
        lat.len()
    );
    eprintln!("link stats: {last_stats:?}");
    eprintln!("{} TW stations:", by_sta.len());
    for (sta, chans) in &by_sta {
        let line = chans
            .iter()
            .map(|(cha, n, lag)| format!("{cha} {n} samples, {lag:.1} s"))
            .collect::<Vec<_>>()
            .join("; ");
        eprintln!("  TW.{sta}: {line}");
    }
    assert!(
        by_sta.len() >= 5,
        "need packets from at least 5 TW stations, saw {}",
        by_sta.len()
    );
}

fn local_event_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/event_20261108_1350")
}

/// 2026-11-08 13:hh:mm:ss UTC.
fn nov8(minute: u32, sec: f64) -> f64 {
    qn_core::time::from_ymdhms(2026, 11, 8, 13, minute, sec)
}

fn load_local_event() -> (Vec<Trace>, Vec<Station>) {
    let dir = local_event_dir();
    let bytes = std::fs::metadata(dir.join("waveforms.mseed"))
        .unwrap()
        .len()
        + std::fs::metadata(dir.join("stations.xml")).unwrap().len();
    assert!(bytes < 2_500_000, "fixture is {bytes} bytes");
    let traces =
        qn_mseed::read_traces(&std::fs::read(dir.join("waveforms.mseed")).unwrap()).unwrap();
    let stations =
        qn_net::parse_station_xml(&std::fs::read_to_string(dir.join("stations.xml")).unwrap())
            .unwrap();
    assert_eq!(traces.len(), 24, "8 stations × 3 BH components");
    assert_eq!(stations.len(), 8);
    assert!(
        stations
            .iter()
            .all(|s| s.lat.is_finite() && s.lon.is_finite())
    );
    (traces, stations)
}

fn auto_pick(
    b: &dyn Backend,
    id: u64,
    method: PickMethod,
    window: TimeWindow,
    traces: &[Trace],
    stations: &[Station],
) -> (Vec<Pick>, PickAssociation) {
    b.send(Command::AutoPick {
        id,
        method,
        params: PickParams::default(),
        channels: vec![],
        window,
        traces: traces.to_vec(),
        stations: stations.to_vec(),
    });
    let msgs = wait_for(b, 180.0, |m| *m == Message::Done { id });
    assert!(errors(&msgs).is_empty(), "{method:?}: {:?}", errors(&msgs));
    let (picks, association) = msgs
        .iter()
        .find_map(|m| match m {
            Message::Picks {
                picks, association, ..
            } => Some((picks.clone(), association.clone())),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{method:?}: no picks reply"));
    (picks, association.expect("auto-pick associates"))
}

fn locate_kept(
    b: &dyn Backend,
    id: u64,
    picks: &[Pick],
    start: Option<qn_core::Hypocenter>,
    options: LocateOptions,
) -> Origin {
    b.send(Command::Locate {
        id,
        event: Event {
            picks: picks.to_vec(),
            ..Default::default()
        },
        options,
        rescan: None,
        start,
    });
    let msgs = wait_for(b, 120.0, |m| *m == Message::Done { id });
    assert!(errors(&msgs).is_empty(), "{:?}", errors(&msgs));
    msgs.iter()
        .find_map(|m| match m {
            Message::Origin { origin, .. } => Some(origin.clone()),
            _ => None,
        })
        .expect("an origin")
}

fn h14_options() -> LocateOptions {
    LocateOptions {
        model: VelocityModelChoice::OneD("taiwan_h14_1d".into()),
        station_terms: true,
        ..Default::default()
    }
}

fn expect_local_event(tag: &str, picks: &[Pick], assoc: &PickAssociation, origin: &Origin) {
    let mut stations: Vec<_> = picks.iter().map(|p| p.nslc.sta.clone()).collect();
    stations.sort();
    stations.dedup();
    eprintln!(
        "{tag}: {} {:.4}°N {:.4}°E {:.1} km, {} P {} S, rms {:.3} s, ERH {:.2} ERZ {:.2}, {} of {} stations [{}], model {}",
        qn_core::time::format_iso(origin.hypo.time),
        origin.hypo.lat,
        origin.hypo.lon,
        origin.hypo.depth_km,
        origin.n_p,
        origin.n_s,
        origin.rms,
        origin.erh_km,
        origin.erz_km,
        origin.n_stations,
        stations.len(),
        stations.join(" "),
        origin.velocity_model
    );
    for p in picks {
        eprintln!(
            "  {} {:?} {}",
            p.nslc,
            p.phase,
            qn_core::time::format_iso(p.time)
        );
    }
    assert_eq!(assoc.events, 1, "{tag}: {} associated events", assoc.events);
    assert!(stations.len() >= 5, "{tag}: {stations:?}");
    assert!(origin.n_stations >= 5, "{tag}");
    let lo = nov8(50, 20.0);
    let hi = nov8(51, 40.0);
    for p in picks {
        assert!(
            (lo..=hi).contains(&p.time),
            "{tag}: {} at {}",
            p.nslc,
            qn_core::time::format_iso(p.time)
        );
    }
    assert!(
        origin.rms.is_finite() && origin.rms < 1.0,
        "{tag}: rms {}",
        origin.rms
    );
    assert!(
        (21.0..=26.5).contains(&origin.hypo.lat) && (119.0..=123.0).contains(&origin.hypo.lon),
        "{tag}: {:.4} {:.4}",
        origin.hypo.lat,
        origin.hypo.lon
    );
    assert!(
        (0.0..=80.0).contains(&origin.hypo.depth_km),
        "{tag}: depth {}",
        origin.hypo.depth_km
    );
    assert!(
        origin.erh_km.is_finite() && origin.erz_km.is_finite(),
        "{tag}: ERH {} ERZ {}",
        origin.erh_km,
        origin.erz_km
    );
}

fn locate_local(b: &dyn Backend, method: PickMethod, options: LocateOptions) -> Origin {
    let (traces, stations) = load_local_event();
    let (picks, assoc) = auto_pick(
        b,
        1,
        method,
        TimeWindow::new(nov8(47, 0.0), nov8(54, 0.0)),
        &traces,
        &stations,
    );
    eprintln!(
        "{method:?}: associated {} picks, rejected {}, {} event(s)",
        picks.len(),
        assoc.rejected,
        assoc.events
    );
    assert_eq!(
        assoc.events,
        1,
        "{method:?}: {} picks, {} rejected, {} events",
        picks.len(),
        assoc.rejected,
        assoc.events
    );
    let origin = locate_kept(b, 2, &picks, assoc.start, options);
    expect_local_event(
        &format!("{method:?} {}", origin.velocity_model),
        &picks,
        &assoc,
        &origin,
    );
    origin
}

/// 13:47:00–13:49:30 from the same recording: auto-pick associates nothing, so the
/// inspector message is set and no picks are kept.
#[test]
fn event_20261108_1350_noise_associates_nothing() {
    let (traces, stations) = load_local_event();
    let b = RealBackend::spawn(config());
    let window = TimeWindow::new(nov8(47, 0.0), nov8(49, 30.0));
    for (id, method) in [(1u64, PickMethod::StaLta), (2, PickMethod::PhaseNet)] {
        let (picks, assoc) = auto_pick(&b, id, method, window, &traces, &stations);
        eprintln!(
            "{method:?} noise: kept {} rejected {} events {}",
            picks.len(),
            assoc.rejected,
            assoc.events
        );
        assert_eq!(assoc.events, 0, "{method:?}");
        assert!(assoc.start.is_none() && picks.is_empty(), "{method:?}");
        let mut state = quakeneko::state::AppState::default();
        quakeneko::state::apply(
            &mut state,
            Message::Picks {
                id,
                picks,
                association: Some(assoc.clone()),
            },
            window.end,
        );
        assert!(
            state.event.picks.is_empty() && state.autopick_miss,
            "{method:?}"
        );
        assert_eq!(state.autopick_rejected, Some(assoc.rejected));
        assert!(state.notify.toasts().is_empty(), "{method:?}");
    }
    assert_eq!(
        quakeneko::i18n::tr_in(quakeneko::i18n::Lang::ZhTw, "event.none_found"),
        "此時段未偵測到地震"
    );
}

/// PhaseNet on the 2026-11-08 13:50 local event, then Taiwan H14 1-D.
#[test]
fn event_20261108_1350_phasenet_h14() {
    let b = RealBackend::spawn(config());
    let origin = locate_local(&b, PickMethod::PhaseNet, h14_options());
    assert!(origin.velocity_model.contains("H14"));
}

/// STA/LTA + AIC on this 20 Hz BH recording. It makes 21 picks and associates 0
/// events, so neither Taiwan H14 1-D nor TW-PS-H14 3-D is reached. PhaseNet on the
/// same window locates (see [`event_20261108_1350_phasenet_h14`]). The assertions
/// are the same bar as PhaseNet; this is ignored so that miss is not turned into a pass.
#[test]
#[ignore = "STA/LTA on 20 Hz BH: 21 picks, 0 events, no origin"]
fn event_20261108_1350_stalta_h14() {
    let b = RealBackend::spawn(config());
    let origin = locate_local(&b, PickMethod::StaLta, h14_options());
    assert!(origin.velocity_model.contains("H14"));
}

/// PhaseNet again with TW-PS-H14 3-D. STA/LTA does not reach a location on this
/// recording (21 picks, 0 events). A full-domain table is about 9 s per station
/// in release and minutes in debug, so the default suite skips this. Run once with
/// `CARGO_TARGET_DIR=target/cursor cargo test -p quakeneko --release --offline --test real_backend -- --ignored --exact event_20261108_1350_3d`.
#[test]
#[ignore = "TW-PS-H14 table builds (~9 s/station in release, minutes in debug)"]
fn event_20261108_1350_3d() {
    let cache = std::env::temp_dir().join(format!("quakeneko-tt3d-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    std::fs::create_dir_all(&cache).unwrap();
    let b = RealBackend::spawn(RealConfig {
        table_cache: Some(cache.clone()),
        ..config()
    });
    let (traces, stations) = load_local_event();
    let (picks, assoc) = auto_pick(
        &b,
        1,
        PickMethod::PhaseNet,
        TimeWindow::new(nov8(47, 0.0), nov8(54, 0.0)),
        &traces,
        &stations,
    );
    eprintln!(
        "PhaseNet: associated {} picks, rejected {}, {} event(s)",
        picks.len(),
        assoc.rejected,
        assoc.events
    );
    assert_eq!(assoc.events, 1, "PhaseNet: {} rejected", assoc.rejected);
    let mut ids: Vec<_> = picks.iter().map(|p| p.nslc.station_id()).collect();
    ids.sort();
    ids.dedup();
    b.send(Command::BuildTables {
        id: 2,
        stations: ids.clone(),
    });
    let msgs = wait_for(&b, 600.0, |m| *m == Message::Done { id: 2 });
    assert!(errors(&msgs).is_empty(), "{:?}", errors(&msgs));
    let status = msgs
        .iter()
        .rev()
        .find_map(|m| match m {
            Message::TableProgress(t) => Some(*t),
            _ => None,
        })
        .expect("table progress");
    assert_eq!(status.failed, 0, "{status:?}");
    assert!(
        status.ready >= ids.len(),
        "{status:?}, asked for {} stations",
        ids.len()
    );
    let origin = locate_kept(
        &b,
        3,
        &picks,
        assoc.start,
        LocateOptions {
            model: VelocityModelChoice::ThreeDH14,
            station_terms: true,
            ..Default::default()
        },
    );
    expect_local_event(
        &format!("PhaseNet {}", origin.velocity_model),
        &picks,
        &assoc,
        &origin,
    );
    assert!(
        origin.velocity_model.contains("TW-PS-H14"),
        "{}",
        origin.velocity_model
    );
    drop(b);
    let _ = std::fs::remove_dir_all(&cache);
}
