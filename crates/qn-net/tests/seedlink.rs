//! SeedLink client against an in-process mock server that checks the exact
//! command sequence and streams real records (see tests/fixtures/README.md).

mod common;

use common::*;
use qn_core::{Nslc, StationId, Trace};
use qn_net::{
    SeedLinkConfig, SeedLinkError, SeedLinkEvent, SeedLinkHandle, StreamRequest, list_stations,
    list_streams, parse_info_stations, parse_info_streams, spawn,
};
use std::time::{Duration, Instant};

fn cfg(addr: &str, streams: Vec<StreamRequest>) -> SeedLinkConfig {
    SeedLinkConfig {
        keepalive: Duration::from_secs(30),
        timeout: Duration::from_secs(10),
        connect_timeout: Duration::from_secs(2),
        reconnect_min: Duration::from_millis(50),
        reconnect_max: Duration::from_millis(200),
        ..SeedLinkConfig::new(addr, streams)
    }
}

fn anmo() -> StreamRequest {
    StreamRequest::new("IU", "ANMO", &["00BHZ"])
}

fn next(h: &SeedLinkHandle) -> SeedLinkEvent {
    h.events
        .recv_timeout(Duration::from_secs(10))
        .expect("no event within 10 s")
}

/// Collects events up to and including the first one matching `pred`.
fn until(h: &SeedLinkHandle, pred: impl Fn(&SeedLinkEvent) -> bool) -> Vec<SeedLinkEvent> {
    let mut out = Vec::new();
    loop {
        let e = next(h);
        let done = pred(&e);
        out.push(e);
        if done {
            return out;
        }
    }
}

fn traces(evs: &[SeedLinkEvent]) -> Vec<Trace> {
    evs.iter()
        .filter_map(|e| match e {
            SeedLinkEvent::Data(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

fn expected_trace(packet_or_record: &[u8]) -> Trace {
    let rec = if packet_or_record.len() == 520 {
        &packet_or_record[8..]
    } else {
        packet_or_record
    };
    qn_mseed::decode(rec).unwrap().to_trace().unwrap()
}

fn stop_and_expect_stopped(h: SeedLinkHandle) {
    let t = Instant::now();
    h.stop();
    let evs = until(&h, |e| *e == SeedLinkEvent::Stopped);
    assert!(evs.iter().filter(|e| **e == SeedLinkEvent::Stopped).count() == 1);
    assert!(
        t.elapsed() < Duration::from_secs(1),
        "stop took {:?}",
        t.elapsed()
    );
    // Channel closes once the worker exits.
    assert!(h.events.recv_timeout(Duration::from_secs(2)).is_err());
    h.join();
}

#[test]
fn streams_two_stations_and_tracks_sequences() {
    let (l, addr) = sl_listener();
    let anmo_pk = anmo_packets();
    let tw = records("seedlink/tw_bhz_records.mseed");
    let (pk, tw2) = (anmo_pk.clone(), tw.clone());
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.handshake(&[
            ("ANMO", "IU", &["00BHZ"], "DATA"),
            ("NACB", "TW", &["--BHZ", "??HHZ"], "DATA"),
        ]);
        for (i, rec) in tw2.iter().enumerate() {
            if let Some(p) = pk.get(i) {
                c.send(p);
            }
            c.send(&data_packet(i as u32 + 1, rec));
        }
        assert!(c.wait_bye(), "client should say BYE on stop");
    });
    let h = spawn(cfg(
        &addr,
        vec![
            anmo(),
            StreamRequest::new("TW", "NACB", &["--BHZ", "??HHZ"]),
        ],
    ));
    assert_eq!(
        next(&h),
        SeedLinkEvent::Connected {
            server: addr.clone()
        }
    );
    let mut got = Vec::new();
    while got.len() < 11 {
        match next(&h) {
            SeedLinkEvent::Data(t) => got.push(t),
            other => panic!("unexpected {other:?}"),
        }
    }
    let mut want = Vec::new();
    for (i, rec) in tw.iter().enumerate() {
        if let Some(p) = anmo_pk.get(i) {
            want.push(expected_trace(p));
        }
        want.push(expected_trace(rec));
    }
    assert_eq!(got, want);
    assert_eq!(got[0].nslc, Nslc::new("IU", "ANMO", "00", "BHZ"));
    assert_eq!(got[1].nslc, Nslc::new("TW", "NACB", "", "BHZ"));
    let seqs = h.sequences();
    assert_eq!(seqs[&StationId::new("IU", "ANMO")], packet_seq(&anmo_pk[4]));
    assert_eq!(seqs[&StationId::new("IU", "ANMO")], 0xF6F0EB);
    assert_eq!(seqs[&StationId::new("TW", "NACB")], 6);
    stop_and_expect_stopped(h);
    server.join().unwrap();
}

#[test]
fn reconnects_after_drop_mid_packet_and_resumes_from_sequence() {
    let (l, addr) = sl_listener();
    let pk = anmo_packets();
    let p2 = pk.clone();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.handshake(&[("ANMO", "IU", &["00BHZ"], "DATA")]);
        c.send(&p2[0]);
        c.send(&p2[1]);
        c.send(&p2[2][..300]); // half a packet, then the link dies
        std::thread::sleep(Duration::from_millis(100));
        drop(c);
        let mut c = sl_accept(&l);
        let resume = format!("DATA {:06X}", packet_seq(&p2[1]) + 1);
        c.handshake(&[("ANMO", "IU", &["00BHZ"], &resume)]);
        for p in &p2[2..] {
            c.send(p);
        }
        c.wait_bye();
    });
    let h = spawn(cfg(&addr, vec![anmo()]));
    let evs = until(&h, |e| matches!(e, SeedLinkEvent::Disconnected { .. }));
    assert!(matches!(evs[0], SeedLinkEvent::Connected { .. }));
    assert_eq!(traces(&evs).len(), 2);
    let evs2 = until(&h, |e| {
        traces(std::slice::from_ref(e)).len() == 1 && {
            let SeedLinkEvent::Data(t) = e else {
                unreachable!()
            };
            *t == expected_trace(&pk[4])
        }
    });
    assert!(
        matches!(evs2[0], SeedLinkEvent::Connected { .. }),
        "{evs2:?}"
    );
    let all: Vec<Trace> = traces(&evs).into_iter().chain(traces(&evs2)).collect();
    assert_eq!(
        all,
        pk.iter().map(|p| expected_trace(p)).collect::<Vec<_>>(),
        "no gaps, no duplicates"
    );
    stop_and_expect_stopped(h);
    server.join().unwrap();
}

#[test]
fn keepalive_info_id_is_sent_and_reply_discarded() {
    let (l, addr) = sl_listener();
    let pk = anmo_packets();
    let p2 = pk.clone();
    let info = fixture("seedlink/info_packets.bin");
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.handshake(&[("ANMO", "IU", &["00BHZ"], "DATA")]);
        let t = Instant::now();
        assert_eq!(
            c.read_cmd_within(Duration::from_secs(2)).as_deref(),
            Some("INFO ID")
        );
        let waited = t.elapsed();
        assert!(
            waited >= Duration::from_millis(150),
            "keepalive too early: {waited:?}"
        );
        c.send(&info[..520]); // a real SLINFO packet
        c.send(&p2[0]);
        assert_eq!(
            c.read_cmd_within(Duration::from_secs(2)).as_deref(),
            Some("INFO ID")
        );
        c.send(&p2[1]);
        c.wait_bye();
    });
    let mut config = cfg(&addr, vec![anmo()]);
    config.keepalive = Duration::from_millis(200);
    let h = spawn(config);
    let evs = until(&h, |e| {
        traces(std::slice::from_ref(e)).len() == 1 && {
            let SeedLinkEvent::Data(t) = e else {
                unreachable!()
            };
            *t == expected_trace(&pk[1])
        }
    });
    assert_eq!(traces(&evs).len(), 2);
    assert!(
        evs.iter()
            .all(|e| matches!(e, SeedLinkEvent::Connected { .. } | SeedLinkEvent::Data(_))),
        "{evs:?}"
    );
    stop_and_expect_stopped(h);
    server.join().unwrap();
}

#[test]
fn silence_times_out_and_reconnects_with_backoff() {
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.handshake(&[("ANMO", "IU", &["00BHZ"], "DATA")]);
        // Ignore everything (including INFO ID) until the client gives up.
        while c.read_cmd_within(Duration::from_secs(3)).is_some() {}
        let closed = Instant::now();
        let mut c = sl_accept(&l);
        let gap = closed.elapsed();
        c.handshake(&[("ANMO", "IU", &["00BHZ"], "DATA")]);
        c.wait_bye();
        gap
    });
    let mut config = cfg(&addr, vec![anmo()]);
    config.keepalive = Duration::from_millis(100);
    config.timeout = Duration::from_millis(400);
    config.reconnect_min = Duration::from_millis(300);
    let h = spawn(config);
    assert!(matches!(next(&h), SeedLinkEvent::Connected { .. }));
    let t = Instant::now();
    assert_eq!(
        next(&h),
        SeedLinkEvent::Disconnected {
            reason: "timed out".into()
        }
    );
    let waited = t.elapsed();
    assert!(
        waited >= Duration::from_millis(350) && waited < Duration::from_secs(2),
        "{waited:?}"
    );
    assert!(matches!(next(&h), SeedLinkEvent::Connected { .. }));
    stop_and_expect_stopped(h);
    let gap = server.join().unwrap();
    assert!(
        gap >= Duration::from_millis(250),
        "reconnected after {gap:?}, backoff is 300 ms"
    );
}

#[test]
fn rejected_station_and_selector_are_reported() {
    let (l, addr) = sl_listener();
    let pk = anmo_packets();
    let p2 = pk.clone();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.hello();
        c.expect_reply("STATION BAD XX", "ERROR");
        c.expect_reply("STATION ANMO IU", "OK");
        c.expect_reply("SELECT 00BHZ", "OK");
        c.expect_reply("SELECT 99XYZ", "ERROR");
        c.expect_reply("DATA", "OK");
        c.expect("END");
        c.send(&p2[0]);
        c.wait_bye();
    });
    let h = spawn(cfg(
        &addr,
        vec![
            StreamRequest::new("XX", "BAD", &["00BHZ"]),
            StreamRequest::new("IU", "ANMO", &["00BHZ", "99XYZ"]),
        ],
    ));
    let evs = until(&h, |e| matches!(e, SeedLinkEvent::Data(_)));
    assert_eq!(
        evs[..3],
        [
            SeedLinkEvent::Error("station XX.BAD rejected by server".into()),
            SeedLinkEvent::Error("selector 99XYZ for IU.ANMO rejected by server".into()),
            SeedLinkEvent::Connected {
                server: addr.clone()
            },
        ]
    );
    stop_and_expect_stopped(h);
    server.join().unwrap();
}

#[test]
fn all_stations_rejected_retries() {
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let mut c = sl_accept(&l);
            c.hello();
            c.expect_reply("STATION BAD XX", "ERROR");
            assert_eq!(c.read_cmd(), None, "client must hang up, not send END");
        }
    });
    let h = spawn(cfg(&addr, vec![StreamRequest::new("XX", "BAD", &[])]));
    let evs = until(
        &h,
        |e| matches!(e, SeedLinkEvent::Error(m) if m.contains("no station accepted")),
    );
    assert_eq!(
        evs[0],
        SeedLinkEvent::Error("station XX.BAD rejected by server".into())
    );
    let evs = until(
        &h,
        |e| matches!(e, SeedLinkEvent::Error(m) if m.contains("no station accepted")),
    );
    assert!(evs.iter().all(|e| matches!(e, SeedLinkEvent::Error(_))));
    stop_and_expect_stopped(h);
    server.join().unwrap();
}

#[test]
fn malformed_packets() {
    let (l, addr) = sl_listener();
    let pk = anmo_packets();
    let p2 = pk.clone();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.handshake(&[("ANMO", "IU", &["00BHZ"], "DATA")]);
        c.send(&p2[0]);
        c.send(b"XX123456 this is not a SeedLink packet");
        // Client must drop this connection and come back.
        assert_eq!(c.read_cmd_within(Duration::from_secs(3)), None);
        let mut c = sl_accept(&l);
        let resume = format!("DATA {:06X}", packet_seq(&p2[0]) + 1);
        c.handshake(&[("ANMO", "IU", &["00BHZ"], &resume)]);
        c.send(&data_packet(0xABCDEF, &[0u8; 512])); // valid framing, garbage record
        c.send(&p2[1]);
        c.wait_bye();
    });
    let h = spawn(cfg(&addr, vec![anmo()]));
    let evs = until(&h, |e| matches!(e, SeedLinkEvent::Disconnected { .. }));
    let SeedLinkEvent::Disconnected { reason } = evs.last().unwrap() else {
        unreachable!()
    };
    assert!(reason.contains("bad packet header"), "{reason}");
    assert_eq!(traces(&evs).len(), 1);
    let evs = until(&h, |e| matches!(e, SeedLinkEvent::Data(_)));
    assert!(matches!(evs[0], SeedLinkEvent::Connected { .. }));
    assert!(
        matches!(&evs[1], SeedLinkEvent::Error(m) if m.starts_with("undecodable record in packet ABCDEF")),
        "{evs:?}"
    );
    assert_eq!(traces(&evs), vec![expected_trace(&pk[1])]);
    // A corrupt record does not move the resume point.
    assert_eq!(
        h.sequences()[&StationId::new("IU", "ANMO")],
        packet_seq(&pk[1])
    );
    stop_and_expect_stopped(h);
    server.join().unwrap();
}

#[test]
fn start_time_uses_time_command() {
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.handshake(&[("NACB", "TW", &["--BHZ"], "TIME 2024,04,02,23,58,09")]);
        c.wait_bye()
    });
    let mut config = cfg(
        &addr,
        vec![StreamRequest::from_nslc(&Nslc::new(
            "TW", "NACB", "", "BHZ",
        ))],
    );
    config.start_time = Some(qn_core::time::from_ymdhms(2024, 4, 2, 23, 58, 9.25));
    let h = spawn(config);
    assert!(matches!(next(&h), SeedLinkEvent::Connected { .. }));
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE");
}

/// A replacement client seeded with its predecessor's sequence numbers resumes those
/// stations with `DATA <seq+1>` (no gap, no duplicate) and starts the others by `TIME`.
#[test]
fn seeded_sequences_resume_a_new_client() {
    let (l, addr) = sl_listener();
    let pk = anmo_packets();
    let p2 = pk.clone();
    let seq1 = packet_seq(&pk[1]);
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        let resume = format!("DATA {:06X}", packet_seq(&p2[1]) + 1);
        c.handshake(&[
            ("ANMO", "IU", &["00BHZ"], &resume),
            ("NACB", "TW", &["--BHZ"], "TIME 2024,04,02,23,58,09"),
        ]);
        for p in &p2[2..] {
            c.send(p);
        }
        c.wait_bye()
    });
    let mut config = cfg(
        &addr,
        vec![
            anmo(),
            StreamRequest::from_nslc(&Nslc::new("TW", "NACB", "", "BHZ")),
        ],
    );
    config.start_time = Some(qn_core::time::from_ymdhms(2024, 4, 2, 23, 58, 9.25));
    config.resume.insert(StationId::new("IU", "ANMO"), seq1);
    let h = spawn(config);
    assert_eq!(
        h.sequences().get(&StationId::new("IU", "ANMO")),
        Some(&seq1),
        "seeded before any packet"
    );
    let last = expected_trace(pk.last().unwrap());
    let evs = until(&h, |e| matches!(e, SeedLinkEvent::Data(t) if *t == last));
    assert!(matches!(evs[0], SeedLinkEvent::Connected { .. }), "{evs:?}");
    assert_eq!(
        traces(&evs),
        pk[2..]
            .iter()
            .map(|p| expected_trace(p))
            .collect::<Vec<_>>(),
        "continues right after the seeded packet"
    );
    assert_eq!(
        h.sequences().get(&StationId::new("IU", "ANMO")),
        Some(&packet_seq(pk.last().unwrap()))
    );
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE");
}

#[test]
fn stop_during_backoff_and_before_handshake() {
    // Nothing listens: connection attempts fail, the client is backing off.
    let mut config = cfg(&refused_addr(), vec![anmo()]);
    config.reconnect_min = Duration::from_secs(30);
    config.reconnect_max = Duration::from_secs(30);
    let h = spawn(config);
    assert!(matches!(next(&h), SeedLinkEvent::Error(_)));
    stop_and_expect_stopped(h);

    // A server that accepts but never answers HELLO.
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.expect("HELLO");
        c.wait_bye()
    });
    let h = spawn(cfg(&addr, vec![anmo()]));
    std::thread::sleep(Duration::from_millis(300));
    assert!(h.events.try_recv().is_err(), "nothing happened yet");
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE sent during the handshake");

    // Dropping the handle stops the worker too; stop() is idempotent.
    let h = spawn(cfg(&refused_addr(), vec![anmo()]));
    h.stop();
    h.stop();
    let events = h.events.clone();
    drop(h);
    let evs: Vec<_> = events.iter().collect();
    assert_eq!(evs.last(), Some(&SeedLinkEvent::Stopped));
}

fn serve_info(level: &'static str, xml: String) -> (String, std::thread::JoinHandle<bool>) {
    let (l, addr) = sl_listener();
    let h = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.hello();
        c.expect(&format!("INFO {level}"));
        let recs =
            qn_mseed::write_text(&Nslc::new("XX", "INFO", "", "INF"), 1.7e9, &xml, 512, 1).unwrap();
        let n = recs.len() / 512;
        assert!(n > 2);
        for (i, r) in recs.chunks(512).enumerate() {
            c.send(&info_packet(i + 1 < n, r));
        }
        c.wait_bye()
    });
    (addr, h)
}

#[test]
fn list_streams_and_stations_over_info_packets() {
    let xml = fixture_str("seedlink/info_streams.xml");
    let (addr, server) = serve_info("STREAMS", xml.clone());
    let streams = list_streams(&addr, Duration::from_secs(5)).unwrap();
    assert!(server.join().unwrap(), "BYE after INFO");
    assert_eq!(streams, parse_info_streams(&xml).unwrap());
    assert_eq!(streams.len(), 93);
    let bhz: Vec<String> = streams
        .iter()
        .filter(|s| s.cha == "BHZ")
        .map(|s| s.nslc().to_string())
        .collect();
    assert_eq!(
        bhz,
        vec![
            "IU.ANMO.00.BHZ",
            "IU.ANMO.10.BHZ",
            "IU.COLA.00.BHZ",
            "IU.COLA.10.BHZ",
            "TW.NACB..BHZ"
        ]
    );
    let nacb = streams
        .iter()
        .find(|s| s.sta == "NACB" && s.cha == "BHZ")
        .unwrap();
    assert_eq!(nacb.kind, 'D');
    assert_eq!(
        nacb.begin.map(qn_core::time::format_iso).as_deref(),
        Some("2026-11-07T10:56:43.869Z")
    );

    let xml = fixture_str("seedlink/info_stations.xml");
    // Pad so the response spans several records.
    let padded = xml
        .replace("<station ", "\n    <station ")
        .replace("</seedlink>", &format!("{}</seedlink>", " ".repeat(1500)));
    let (addr, server) = serve_info("STATIONS", padded);
    let stations = list_stations(&addr, Duration::from_secs(5)).unwrap();
    assert!(server.join().unwrap());
    assert_eq!(stations, parse_info_stations(&xml).unwrap());
    let names: Vec<String> = stations
        .iter()
        .map(|s| format!("{}.{}", s.net, s.sta))
        .collect();
    assert_eq!(
        names,
        vec!["IU.ANMO", "IU.COLA", "TW.NACB", "TW.SSLB", "TW.TPUB"]
    );
    assert_eq!(stations[0].begin_seq, Some(107_865_599_537));
}

#[test]
fn list_errors() {
    // Server refuses the INFO request.
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.hello();
        c.expect_reply("INFO STREAMS", "ERROR");
        let _ = c.read_cmd_within(Duration::from_secs(1));
    });
    assert_eq!(
        list_streams(&addr, Duration::from_secs(5)),
        Err(SeedLinkError::Rejected("ERROR".into()))
    );
    server.join().unwrap();

    // Server stays silent after HELLO.
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.hello();
        c.expect("INFO STATIONS");
        std::thread::sleep(Duration::from_secs(1));
    });
    let t = Instant::now();
    assert_eq!(
        list_stations(&addr, Duration::from_millis(300)),
        Err(SeedLinkError::Timeout)
    );
    assert!(t.elapsed() < Duration::from_secs(1));
    server.join().unwrap();

    // Garbage instead of packets; nothing listening.
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.hello();
        c.expect("INFO STATIONS");
        c.send(b"<html>nope</html>\r\n");
        let _ = c.read_cmd_within(Duration::from_secs(1));
    });
    assert!(matches!(
        list_stations(&addr, Duration::from_secs(2)),
        Err(SeedLinkError::Protocol(_))
    ));
    server.join().unwrap();
    assert!(matches!(
        list_stations(&refused_addr(), Duration::from_secs(1)),
        Err(SeedLinkError::Io(_))
    ));
}

#[test]
fn info_hello_shares_the_deadline_and_honours_stop() {
    // Only the first line of the HELLO answer arrives: one deadline covers
    // the whole exchange.
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.expect("HELLO");
        c.send(b"SeedLink v3.1 (QuakeNeko mock)\r\n");
        let _ = c.read_cmd_within(Duration::from_secs(1));
    });
    let t = Instant::now();
    assert_eq!(
        list_stations(&addr, Duration::from_millis(300)),
        Err(SeedLinkError::Timeout)
    );
    assert!(t.elapsed() < Duration::from_secs(1));
    server.join().unwrap();

    // A stop request while waiting for the HELLO answer.
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.expect("HELLO");
        let _ = c.read_cmd_within(Duration::from_secs(1));
    });
    let stop = std::sync::atomic::AtomicBool::new(true);
    let r = qn_net::list_streams_keep_conn(&addr, Duration::from_secs(5), &stop);
    assert!(matches!(r, Err(SeedLinkError::Io(ref m)) if m == "stopped"));
    server.join().unwrap();
}

#[test]
fn real_info_packets_decode_to_xml_text() {
    let raw = fixture("seedlink/info_packets.bin");
    assert_eq!(&raw[..8], b"SLINFO *");
    assert_eq!(&raw[520..528], b"SLINFO *");
    let text: String = raw
        .chunks(520)
        .map(|p| {
            qn_mseed::decode(&p[8..])
                .unwrap()
                .payload
                .as_text()
                .unwrap()
                .to_string()
        })
        .collect();
    let xml = fixture_str("seedlink/info_stations.xml");
    let head = &xml[..xml.find("<station ").unwrap()];
    assert!(text.starts_with(head.trim_end()), "{text}");
    assert!(text.contains("<station name=\""));
}

#[test]
fn list_streams_keep_conn_reuses_single_tcp_socket_for_streaming() {
    use std::sync::atomic::AtomicBool;
    let xml = fixture_str("seedlink/info_streams.xml");
    let pk = anmo_packets();
    let expected = expected_trace(&pk[0]);
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        // Server accepts ONLY ONE TCP connection for both INFO STREAMS and DATA!
        let mut c = sl_accept(&l);
        c.hello();
        c.expect("INFO STREAMS");
        let recs =
            qn_mseed::write_text(&Nslc::new("XX", "INFO", "", "INF"), 1.7e9, &xml, 512, 1).unwrap();
        let n = recs.len() / 512;
        for (i, r) in recs.chunks(512).enumerate() {
            c.send(&info_packet(i + 1 < n, r));
        }
        // Same socket continues directly into STATION/SELECT/DATA/END (no second HELLO).
        c.expect_reply("STATION ANMO IU", "OK");
        c.expect_reply("SELECT 00BHZ", "OK");
        c.expect_reply("DATA", "OK");
        c.expect("END");
        c.send(&pk[0]);
        c.wait_bye();
    });

    let cancel = AtomicBool::new(false);
    let (streams, conn) =
        qn_net::list_streams_keep_conn(&addr, Duration::from_secs(5), &cancel).unwrap();
    assert!(!streams.is_empty());

    let h = qn_net::spawn_with_conn(cfg(&addr, vec![anmo()]), Some(conn));
    let evs = until(&h, |e| matches!(e, SeedLinkEvent::Data(_)));
    assert!(matches!(evs[0], SeedLinkEvent::Connected { .. }));
    assert_eq!(traces(&evs), vec![expected]);
    stop_and_expect_stopped(h);
    server.join().unwrap();
}

/// Live smoke test; needs the network.
#[test]
#[ignore = "needs network access to rtserve.earthscope.org"]
fn live_earthscope_seedlink() {
    let stations = list_stations(qn_net::DEFAULT_SEEDLINK, Duration::from_secs(60)).unwrap();
    assert!(stations.iter().any(|s| s.net == "IU" && s.sta == "ANMO"));
    let mut config = SeedLinkConfig::new(qn_net::DEFAULT_SEEDLINK, vec![anmo()]);
    config.start_time = Some(qn_core::time::now() - 300.0);
    let h = spawn(config);
    let evs = until(&h, |e| matches!(e, SeedLinkEvent::Data(_)));
    assert!(matches!(evs[0], SeedLinkEvent::Connected { .. }));
    h.join();
}
