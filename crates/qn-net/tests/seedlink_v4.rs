//! SeedLink client in protocol 4, its ways back to protocol 3, and the v3
//! `BATCH` mode, against in-process mock servers. The mocks read everything
//! the client is to send at once before they answer any of it, so a client
//! that waits for a reply in between fails.

mod common;

use common::*;
use qn_core::{Nslc, StationId, Trace};
use qn_net::{
    Protocol, ResumePoint, SeedLinkConfig, SeedLinkError, SeedLinkEvent, StreamRequest,
    list_stations, list_streams, list_streams_keep_conn, spawn, spawn_with_conn,
};
use std::net::TcpListener;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

const FILTERS: &str = r#","filter":{"native":"as it is","3":"miniSEED 3"}"#;
const TIME: &str = r#","TIME","WS:13""#;
const RING: &[u8] =
    b"SeedLink v4.0 (RINGSERVER/4.5.6) :: SLPROTO:4.0 SLPROTO:3.1 CAP WS:13\r\nRing Server\r\n";

const HELLO_ONLY_V4: &[u8] = b"SeedLink v4.0 [HMB SeedLink v0.2] :: SLPROTO:4.0\r\nGEOFON\r\n";

fn nacb() -> StreamRequest {
    StreamRequest::new("TW", "NACB", &["--BHZ", "??HHZ"])
}

/// A miniSEED 3 record of `n` samples at 20 Hz.
fn ms3(nslc: &Nslc, start: f64, n: i32) -> (Vec<u8>, Trace) {
    let samples: Vec<i32> = (0..n).collect();
    let data = samples.iter().map(|&s| s as f32).collect();
    (
        ms3_record(nslc, start, 20.0, &samples),
        Trace::new(nslc.clone(), start, 20.0, data),
    )
}

fn is_data(e: &SeedLinkEvent) -> bool {
    matches!(e, SeedLinkEvent::Data(_))
}

fn connected(addr: &str) -> SeedLinkEvent {
    SeedLinkEvent::Connected {
        server: addr.to_string(),
    }
}

fn error(text: &str) -> SeedLinkEvent {
    SeedLinkEvent::Error(text.into())
}

#[test]
fn three_round_trips_and_both_record_formats() {
    let (l, addr) = sl_listener();
    let v2 = anmo_packets()[0][8..].to_vec();
    let z = Nslc::new("TW", "NACB", "", "BHZ");
    let (v3, trace3) = ms3(&z, 1.7e9, 700);
    assert!(v3.len() > 512, "longer than a v3 packet can be");
    let mut data = packet4("2D", 0x1_0000_0001, "IU_ANMO", &v2);
    data.extend(packet4("3D", u64::MAX - 1, "TW_NACB", &v3));
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.greet4(HELLO_V4, TIME, "");
        c.subscribe4(
            &[
                "STATION IU_ANMO",
                "SELECT 00_B_H_Z",
                "DATA",
                "STATION TW_NACB",
                "SELECT _B_H_Z",
                "SELECT *_H_H_Z",
                "DATA",
            ],
            &[],
            &[],
        );
        // One byte per write: packets arrive in the smallest pieces.
        for b in data.chunks(1) {
            c.send(b);
        }
        c.wait_bye()
    });
    let h = spawn(cfg(&addr, vec![anmo(), nacb()]));
    assert_eq!(next(&h), connected(&addr));
    let trace2 = expected_trace(&v2);
    assert_eq!(next(&h), SeedLinkEvent::Data(trace2.clone()));
    assert_eq!(next(&h), SeedLinkEvent::Data(trace3.clone()));
    let seqs = h.sequences();
    assert_eq!(
        seqs[&StationId::new("IU", "ANMO")],
        ResumePoint {
            seq: 0x1_0000_0001,
            protocol: Protocol::V4,
            start: trace2.start,
            end: trace2.end_exclusive(),
        }
    );
    assert_eq!(seqs[&StationId::new("TW", "NACB")].seq, u64::MAX - 1);
    assert_eq!(seqs[&StationId::new("TW", "NACB")].end, 1.7e9 + 35.0);
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE");
}

/// Refusals name the command they answer, also when the replies come in one
/// piece. The client connects again at once without what was refused, since
/// a server may take the DATA of a refused station for something else.
#[test]
fn refusals_are_matched_in_order_and_left_out() {
    let (l, addr) = sl_listener();
    let record = anmo_packets()[0][8..].to_vec();
    let want = expected_trace(&record);
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.greet4(HELLO_V4, "", "");
        c.subscribe4(
            &[
                "STATION XX_BAD",
                "SELECT 00_B_H_Z",
                "DATA",
                "STATION TW_NACB",
                "SELECT _B_H_Z",
                "SELECT *_H_H_Z",
                "DATA",
                "STATION IU_ANMO",
                "SELECT 00_B_H_Z",
                "SELECT 99_X_Y_Z",
                "DATA",
            ],
            &[
                "ERROR ARGUMENTS no such station",
                "ERROR UNEXPECTED no station",
                "ERROR UNEXPECTED no station",
                "OK",
                "ERROR ARGUMENTS no",
                "ERROR ARGUMENTS no",
                "OK",
                "OK",
                "OK",
                "ERROR LIMIT",
            ],
            // Data that nobody asked for: every stream of TW.NACB.
            &packet4("2D", 1, "TW_NACB", &[0; 512]),
        );
        assert_eq!(c.read_cmd(), None, "hangs up");
        let mut c = sl_accept(&l);
        c.greet4(HELLO_V4, "", "");
        c.subscribe4(
            &["STATION IU_ANMO", "SELECT 00_B_H_Z", "DATA"],
            &[],
            &packet4("2D", 7, "IU_ANMO", &record),
        );
        c.wait_bye()
    });
    let h = spawn(cfg(
        &addr,
        vec![
            StreamRequest::new("XX", "BAD", &["00BHZ"]),
            nacb(),
            StreamRequest::new("IU", "ANMO", &["00BHZ", "99XYZ"]),
        ],
    ));
    assert_eq!(
        until(&h, is_data),
        [
            error("station XX.BAD rejected by server"),
            error("selector --BHZ for TW.NACB rejected by server"),
            error("selector ??HHZ for TW.NACB rejected by server"),
            error("selector 99XYZ for IU.ANMO rejected by server"),
            connected(&addr),
            SeedLinkEvent::Data(want),
        ]
    );
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE");
}

/// RingServer starts the data at the DATA of a refused station and answers
/// nothing after it. The stations it did not get to are not lost, also when
/// the refused one is the first.
#[test]
fn data_instead_of_replies_after_a_refused_station() {
    let bad = || StreamRequest::new("X-X", "BAD", &["00BHZ"]);
    for (stations, replies) in [
        (
            vec![anmo(), bad()],
            "OK\r\nOK\r\nOK\r\nERROR ARGUMENTS\r\nOK\r\n",
        ),
        (vec![bad(), anmo()], "ERROR ARGUMENTS\r\nOK\r\n"),
    ] {
        let (l, addr) = sl_listener();
        let server = std::thread::spawn(move || {
            let mut c = sl_accept(&l);
            c.greet4(HELLO_V4, "", "");
            for _ in 0..7 {
                c.read_cmd().unwrap();
            }
            c.send(replies.as_bytes());
            c.send(&packet4("2D", 1, "IU_ANMO", &[0; 512]));
            assert_eq!(c.read_cmd(), None, "hangs up");
            let mut c = sl_accept(&l);
            c.greet4(HELLO_V4, "", "");
            c.subscribe4(&["STATION IU_ANMO", "SELECT 00_B_H_Z", "DATA"], &[], &[]);
            c.wait_bye()
        });
        let h = spawn(cfg(&addr, stations));
        assert_eq!(next(&h), error("station X-X.BAD rejected by server"));
        assert_eq!(next(&h), connected(&addr));
        stop_and_expect_stopped(h);
        assert!(server.join().unwrap(), "BYE");
    }
}

/// `n` stations XX.S0, XX.S1, … with one stream each.
fn stations(n: usize) -> Vec<StreamRequest> {
    (0..n)
        .map(|i| StreamRequest::new("XX", &format!("S{i}"), &["00BHZ"]))
        .collect()
}

/// Answers the greeting of a v4 client and reads its requests up to `END`.
fn requests(l: &TcpListener) -> (SlConn, Vec<String>) {
    let mut c = sl_accept(l);
    c.greet4(HELLO_V4, "", "");
    let mut commands = Vec::new();
    loop {
        match c.read_cmd().expect("END").as_str() {
            "END" => return (c, commands),
            command => commands.push(command.to_string()),
        }
    }
}

/// A server that skips the commands of a refused station without a reply.
/// The replies after the first refusal are then those of other commands.
#[test]
fn missing_replies_after_a_refusal() {
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        for asked in [
            &["S0", "S1", "S2", "S3"][..],
            &["S1", "S2", "S3"],
            &["S1", "S3"],
        ] {
            let (mut c, commands) = requests(&l);
            let want: Vec<String> = asked
                .iter()
                .flat_map(|s| {
                    [
                        format!("STATION XX_{s}"),
                        "SELECT 00_B_H_Z".into(),
                        "DATA".into(),
                    ]
                })
                .collect();
            assert_eq!(commands, want);
            for s in asked {
                c.send(match *s {
                    "S0" | "S2" => b"ERROR ARGUMENTS unknown\r\n",
                    _ => b"OK\r\nOK\r\nOK\r\n",
                });
            }
            if asked.len() == 2 {
                return c.wait_bye();
            }
            assert_eq!(c.read_cmd(), None, "hangs up");
        }
        unreachable!()
    });
    let mut config = cfg(&addr, stations(4));
    config.timeout = Duration::from_millis(500);
    let h = spawn(config);
    assert_eq!(next(&h), error("station XX.S0 rejected by server"));
    assert_eq!(next(&h), error("station XX.S2 rejected by server"));
    assert_eq!(next(&h), connected(&addr));
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE");
}

/// A server that hangs up after each refusal is not asked again and again
/// without a pause: only the first two times.
#[test]
fn many_refusals_in_a_row_wait() {
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut last = Instant::now();
        (0..5)
            .map(|k| {
                let (mut c, commands) = requests(&l);
                assert_eq!(commands[0], format!("STATION XX_S{k}"), "what is left");
                c.send(b"ERROR LIMIT\r\n");
                let wait = last.elapsed();
                last = Instant::now();
                wait
            })
            .collect::<Vec<_>>()
    });
    let mut config = cfg(&addr, stations(9));
    config.reconnect_min = Duration::from_millis(400);
    config.reconnect_max = Duration::from_secs(5);
    let h = spawn(config);
    let waits = server.join().unwrap();
    let ms = Duration::from_millis;
    assert!(waits[1..3].iter().all(|w| *w < ms(300)), "{waits:?}");
    assert!(waits[3] >= ms(400) && waits[4] >= ms(800), "{waits:?}");
    h.join();
}

#[test]
fn a_refused_data_command_and_no_station_at_all() {
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.greet4(HELLO_V4, "", "");
        c.subscribe4(
            &["STATION IU_ANMO", "SELECT 00_B_H_Z", "DATA"],
            &["OK", "OK", "ERROR ARGUMENTS"],
            &[],
        );
        assert_eq!(c.read_cmd(), None, "hangs up");
        let mut c = sl_accept(&l);
        c.greet4(HELLO_V4, "", "");
        // The next attempt asks for everything again.
        c.subscribe4(
            &["STATION IU_ANMO", "SELECT 00_B_H_Z", "DATA"],
            &["ERROR"; 3],
            &[],
        );
        assert_eq!(c.read_cmd(), None, "hangs up");
    });
    let h = spawn(cfg(&addr, vec![anmo()]));
    let none = format!("{addr}: rejected by server: no station accepted");
    assert_eq!(next(&h), error("DATA for IU.ANMO rejected by server"));
    assert_eq!(next(&h), error(&none));
    assert_eq!(next(&h), error("station IU.ANMO rejected by server"));
    assert_eq!(next(&h), error(&none));
    stop_and_expect_stopped(h);
    server.join().unwrap();
}

#[test]
fn asks_for_miniseed_3_where_the_server_converts() {
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.greet4(HELLO_V4, TIME, FILTERS);
        c.subscribe4(
            &[
                "STATION IU_ANMO",
                "SELECT 00_B_H_Z:3",
                "DATA",
                "STATION TW_SSLB",
                "SELECT *:3",
                "DATA",
            ],
            &[],
            &[],
        );
        c.wait_bye()
    });
    let h = spawn(cfg(
        &addr,
        vec![anmo(), StreamRequest::new("TW", "SSLB", &[])],
    ));
    assert_eq!(next(&h), connected(&addr));
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE");
}

/// RingServer offers the conversion but spoils big-endian INT and FLOAT
/// samples with it.
#[test]
fn ringserver_is_not_asked_to_convert() {
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.greet4(RING, TIME, FILTERS);
        c.subscribe4(&["STATION IU_ANMO", "SELECT 00_B_H_Z", "DATA"], &[], &[]);
        c.wait_bye()
    });
    let h = spawn(cfg(&addr, vec![anmo()]));
    assert_eq!(next(&h), connected(&addr));
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE");
}

/// A selector refused with the filter is asked for again without it, and
/// only then reported. The client remembers this for later connections.
#[test]
fn a_refused_filter_is_left_out() {
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let first = [
            "STATION IU_ANMO",
            "SELECT 00_B_H_Z:3",
            "DATA",
            "STATION TW_NACB",
            "SELECT _B_H_Z:3",
            "SELECT *_H_H_Z:3",
            "DATA",
        ];
        let refused = "ERROR UNSUPPORTED invalid command or syntax";
        let mut c = sl_accept(&l);
        c.greet4(HELLO_V4, "", FILTERS);
        c.subscribe4(&first, &["OK", refused, "OK", "OK", refused], &[]);
        assert_eq!(c.read_cmd(), None, "hangs up");
        for round in 0..2 {
            let mut c = sl_accept(&l);
            c.greet4(HELLO_V4, "", FILTERS);
            let mut plain = first;
            plain[1] = "SELECT 00_B_H_Z";
            plain[4] = "SELECT _B_H_Z";
            c.subscribe4(&plain, &["OK", "OK", "OK", "OK", refused], &[]);
            if round == 1 {
                return c.wait_bye();
            }
        }
        unreachable!()
    });
    let h = spawn(cfg(&addr, vec![anmo(), nacb()]));
    let refusal = error("selector --BHZ for TW.NACB rejected by server");
    assert_eq!(next(&h), refusal);
    assert_eq!(next(&h), connected(&addr));
    assert!(matches!(next(&h), SeedLinkEvent::Disconnected { .. }));
    assert_eq!(next(&h), refusal);
    assert_eq!(next(&h), connected(&addr));
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE");
}

/// What GEOFON's server says: no other protocol, no capabilities in HELLO,
/// no filters. It has miniSEED 3 only.
#[test]
fn a_server_without_filters_gets_plain_patterns() {
    let (l, addr) = sl_listener();
    let (record, want) = ms3(&Nslc::new("IU", "ANMO", "00", "BHZ"), 1.7e9, 20);
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.greet4(
            b"SeedLink v4.0 [HMB SeedLink v0.2 (2026.110)] :: SLPROTO:4.0\r\nGEOFON\r\n",
            TIME,
            "",
        );
        c.subscribe4(
            &["STATION IU_ANMO", "SELECT 00_B_H_Z", "DATA"],
            &[],
            &packet4("3D", 5, "IU_ANMO", &record),
        );
        c.wait_bye()
    });
    let h = spawn(cfg(&addr, vec![anmo()]));
    assert_eq!(
        until(&h, is_data),
        [connected(&addr), SeedLinkEvent::Data(want)]
    );
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE");
}

/// One session of a server that sends `packets` and hangs up, for the
/// command that the client resumes with next.
fn data_command_after(
    l: &TcpListener,
    hello: &[u8],
    capabilities: &str,
    packets: &[Vec<u8>],
    data: &str,
) {
    let mut c = sl_accept(l);
    c.greet4(hello, capabilities, "");
    c.subscribe4(
        &["STATION TW_NACB", "SELECT _B_H_Z", "SELECT *_H_H_Z", data],
        &[],
        &packets.concat(),
    );
    // Hang up once the client has it all.
    std::thread::sleep(Duration::from_millis(100));
}

/// The rules for resuming, one after the other in one client.
#[test]
fn resumes_by_number_and_time() {
    let (l, addr) = sl_listener();
    let b = Nslc::new("TW", "NACB", "", "BHZ");
    // 2023-11-14T22:13:20Z
    let t = 1.7e9;
    let packet = |seq, start| packet4("3D", seq, "TW_NACB", &ms3(&b, start, 400).0);
    let first = vec![packet(41, t), packet(42, t + 40.75)];
    let v3 = data_packet(
        0x00FF_FFFF,
        &qn_mseed::write_traces(
            &[Trace::new(b.clone(), t + 60.75, 20.0, vec![1.0; 20])],
            qn_mseed::Encoding::Int32,
            512,
        )
        .unwrap(),
    );
    let server = std::thread::spawn(move || {
        data_command_after(&l, HELLO_V4, TIME, &first, "DATA");
        // RingServer: with the start of packet 42, in whole seconds.
        data_command_after(&l, RING, TIME, &[], "DATA 43 2023-11-14T22:14:00Z");
        // Others would filter by a time.
        data_command_after(&l, HELLO_V4, TIME, &[], "DATA 43");
        // The number means nothing in the other protocol: by time alone,
        // 300 s before the end of the last packet.
        let mut c = sl_accept(&l);
        c.hello();
        c.expect_reply("STATION NACB TW", "OK");
        c.expect_reply("SELECT --BHZ", "OK");
        c.expect_reply("SELECT ??HHZ", "OK");
        c.expect_reply("TIME 2023,11,14,22,09,20", "OK");
        c.expect("END");
        c.send(&v3);
        std::thread::sleep(Duration::from_millis(100));
        drop(c);
        data_command_after(&l, HELLO_V4, TIME, &[], "DATA ALL 2023-11-14T22:09:21.750Z");
        data_command_after(&l, HELLO_V4, "", &[], "DATA");
    });
    let mut config = cfg(&addr, vec![nacb()]);
    config.reconnect_max = config.reconnect_min;
    let c = spawn(config);
    let mut sessions = 0;
    while sessions < 6 {
        match next(&c) {
            SeedLinkEvent::Disconnected { .. } => sessions += 1,
            SeedLinkEvent::Error(e) => panic!("{e}"),
            _ => {}
        }
    }
    server.join().unwrap();
    assert_eq!(
        c.sequences()[&StationId::new("TW", "NACB")],
        ResumePoint {
            seq: 0xFF_FFFF,
            protocol: Protocol::V3,
            start: t + 60.75,
            end: t + 61.75,
        }
    );
    c.join();
}

/// A server that refuses the time or the number of a resume is asked for
/// less. Only a refused plain `DATA` is a problem to report.
#[test]
fn a_refused_resume_is_asked_for_with_less() {
    let point = |protocol| ResumePoint {
        seq: 7,
        protocol,
        start: 1.7e9,
        end: 1.7e9,
    };
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        for data in ["DATA 8 2023-11-14T22:13:20Z", "DATA 8", "DATA"] {
            let mut c = sl_accept(&l);
            c.greet4(RING, TIME, "");
            let reply = if data == "DATA" { "OK" } else { "ERROR" };
            c.subscribe4(
                &["STATION IU_ANMO", "SELECT 00_B_H_Z", data],
                &["OK", "OK", reply],
                &[],
            );
            if reply == "OK" {
                return c.wait_bye();
            }
            assert_eq!(c.read_cmd(), None, "hangs up");
        }
        unreachable!()
    });
    let mut config = cfg(&addr, vec![anmo()]);
    config
        .resume
        .insert(StationId::new("IU", "ANMO"), point(Protocol::V4));
    let h = spawn(config);
    assert_eq!(next(&h), connected(&addr));
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE");
}

#[test]
fn start_time_of_a_station_without_a_resume_point() {
    for (capabilities, data) in [(TIME, "DATA ALL 2024-04-02T23:58:09.250Z"), ("", "DATA")] {
        let (l, addr) = sl_listener();
        let server = std::thread::spawn(move || {
            data_command_after(&l, HELLO_V4, capabilities, &[], data);
        });
        let mut config = cfg(&addr, vec![nacb()]);
        config.start_time = Some(qn_core::time::from_ymdhms(2024, 4, 2, 23, 58, 9.25));
        let h = spawn(config);
        assert_eq!(next(&h), connected(&addr));
        server.join().unwrap();
        h.join();
    }
}

#[test]
fn keepalive_answers_and_unknown_formats_are_ignored() {
    let (l, addr) = sl_listener();
    let record = anmo_packets()[0][8..].to_vec();
    let want = expected_trace(&record);
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.greet4(HELLO_V4, "", "");
        c.subscribe4(&["STATION IU_ANMO", "SELECT 00_B_H_Z", "DATA"], &[], &[]);
        for _ in 0..2 {
            assert_eq!(
                c.read_cmd_within(Duration::from_secs(2)).as_deref(),
                Some("INFO ID")
            );
            c.send(&json_packet(""));
        }
        c.send(&packet4("JE", 0, "", b"{}"));
        c.send(&packet4("XA", 1, "IU_ANMO", b"<xml/>"));
        c.send(&packet4("2D", 2, "IU_ANMO", &record));
        c.wait_bye()
    });
    let mut config = cfg(&addr, vec![anmo()]);
    config.keepalive = Duration::from_millis(200);
    let h = spawn(config);
    assert_eq!(
        until(&h, is_data),
        [connected(&addr), SeedLinkEvent::Data(want)]
    );
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE");
}

/// What ends a session: a length no packet has, and the text a server sends
/// instead of data. None of it makes the client wait or take memory.
#[test]
fn bad_lengths_and_text_between_packets() {
    let huge = |format: &str, len: u32| {
        let mut p = packet4(format, 1, "IU_ANMO", &[]);
        p[4..8].copy_from_slice(&len.to_le_bytes());
        p
    };
    for (bytes, reason) in [
        (
            huge("2D", (1 << 20) + 1),
            "protocol error: packet of 1048577 bytes",
        ),
        (
            huge("3D", u32::MAX),
            "protocol error: packet of 4294967295 bytes",
        ),
        (
            huge("JI", (64 << 20) + 1),
            "protocol error: packet of 67108865 bytes",
        ),
        (
            packet4("2D", 1, "", &[]).repeat(2)[..20].to_vec(),
            "I/O error: connection closed by server",
        ),
        (
            b"SE\x002junk and more junk".to_vec(),
            "protocol error: bad packet header \"SE\\02junk\"",
        ),
        (
            b"ERROR INTERNAL cannot compile matches\r\n".to_vec(),
            "rejected by server: ERROR INTERNAL cannot compile matches",
        ),
        (b"END".to_vec(), "I/O error: the server ended the data"),
    ] {
        let (l, addr) = sl_listener();
        let server = std::thread::spawn(move || {
            let mut c = sl_accept(&l);
            c.greet4(HELLO_V4, "", "");
            c.subscribe4(&["STATION IU_ANMO", "SELECT 00_B_H_Z", "DATA"], &[], &bytes);
            std::thread::sleep(Duration::from_millis(50));
        });
        let h = spawn(cfg(&addr, vec![anmo()]));
        let evs = until(&h, |e| matches!(e, SeedLinkEvent::Disconnected { .. }));
        assert_eq!(evs[0], connected(&addr));
        assert_eq!(
            evs.last(),
            Some(&SeedLinkEvent::Disconnected {
                reason: reason.into()
            })
        );
        server.join().unwrap();
        h.join();
    }
}

// ------------------------------------------------------------ protocol 3

/// A server that offers protocol 4 and then refuses it goes on in v3 on the
/// same connection. It answers the other commands of the greeting its way.
#[test]
fn a_refused_slproto_continues_in_v3() {
    let (l, addr) = sl_listener();
    let packet = anmo_packets()[0].clone();
    let want = expected_trace(&packet);
    let info = qn_mseed::write_text(
        &Nslc::new("XX", "INFO", "", "INF"),
        1.7e9,
        &format!("<seedlink>{}</seedlink>", " ".repeat(600)),
        512,
        1,
    )
    .unwrap();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.expect("HELLO");
        c.send(b"SeedLink v4.0 (mock) :: SLPROTO:4.1\r\nMock Ring\r\n");
        for _ in 0..4 {
            c.read_cmd().unwrap();
        }
        let mut answer = b"ERROR UNSUPPORTED\r\nERROR\r\n".to_vec();
        answer.extend(info_packet(true, &info[..512]));
        answer.extend(info_packet(false, &info[512..1024]));
        answer.extend(b"ERROR\r\n");
        c.send(&answer);
        c.expect_reply("STATION ANMO IU", "OK");
        c.expect_reply("SELECT 00BHZ", "OK");
        c.expect_reply("DATA", "OK");
        c.expect("END");
        c.send(&packet);
        c.wait_bye()
    });
    let h = spawn(cfg(&addr, vec![anmo()]));
    assert_eq!(
        until(&h, is_data),
        [connected(&addr), SeedLinkEvent::Data(want)]
    );
    assert_eq!(
        h.sequences()[&StationId::new("IU", "ANMO")].protocol,
        Protocol::V3
    );
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE");
}

#[test]
fn batch_mode_sends_everything_without_waiting() {
    for hello in [
        HELLO_V31,
        b"SeedLink v2.9 (mock) :: CAP BATCH EXTREPLY\r\nMock\r\n",
        b"SeedLink v3.1\r\nMock\r\n",
    ] {
        let (l, addr) = sl_listener();
        let packet = anmo_packets()[0].clone();
        let want = expected_trace(&packet);
        let server = std::thread::spawn(move || {
            let mut c = sl_accept(&l);
            c.expect("HELLO");
            c.send(hello);
            c.expect_reply("BATCH", "OK");
            for cmd in [
                "STATION ANMO IU",
                "SELECT 00BHZ",
                "DATA",
                "STATION NACB TW",
                "SELECT --BHZ",
                "SELECT ??HHZ",
                "DATA",
                "END",
            ] {
                c.expect(cmd);
            }
            c.send(&packet);
            c.wait_bye()
        });
        let h = spawn(cfg(&addr, vec![anmo(), nacb()]));
        assert_eq!(
            until(&h, is_data),
            [connected(&addr), SeedLinkEvent::Data(want)]
        );
        stop_and_expect_stopped(h);
        assert!(server.join().unwrap(), "BYE");
    }
}

#[test]
fn a_refused_batch_falls_back_to_one_command_at_a_time() {
    for reply in ["ERROR", "ERROR UNSUPPORTED command", "unknown command"] {
        let (l, addr) = sl_listener();
        let server = std::thread::spawn(move || {
            let mut c = sl_accept(&l);
            c.expect("HELLO");
            c.send(HELLO_V31);
            c.expect_reply("BATCH", reply);
            c.expect_reply("STATION ANMO IU", "OK");
            c.expect_reply("SELECT 00BHZ", "OK");
            c.expect_reply("DATA", "OK");
            c.expect("END");
            c.wait_bye()
        });
        let h = spawn(cfg(&addr, vec![anmo()]));
        assert_eq!(next(&h), connected(&addr));
        stop_and_expect_stopped(h);
        assert!(server.join().unwrap(), "BYE");
    }
}

/// Where BATCH hides refusals, a refused selector means the whole station.
/// So it is used only for selectors that no server refuses.
#[test]
fn unusual_selectors_go_one_at_a_time() {
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.expect("HELLO");
        c.send(HELLO_V31);
        c.expect_reply("STATION ANMO IU", "OK");
        c.expect_reply("SELECT 00BHZ", "OK");
        c.expect_reply("SELECT 00BZ", "ERROR");
        c.expect_reply("DATA", "OK");
        c.expect("END");
        c.wait_bye()
    });
    let h = spawn(cfg(
        &addr,
        vec![StreamRequest::new("IU", "ANMO", &["00BHZ", "00BZ"])],
    ));
    assert_eq!(
        next(&h),
        error("selector 00BZ for IU.ANMO rejected by server")
    );
    assert_eq!(next(&h), connected(&addr));
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE");
}

/// Protocol 4 answers every request, so it takes any selector.
#[test]
fn unusual_selectors_in_v4() {
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.greet4(HELLO_V4, "", "");
        c.subscribe4(
            &[
                "STATION IU_ANMO",
                "SELECT 00_B_Z_",
                "SELECT 00_BB_H_Z1",
                "DATA",
                "STATION TW_NACB",
                "SELECT _B_H_Z",
                "SELECT *_H_H_Z",
                "DATA",
            ],
            &[],
            &[],
        );
        c.wait_bye()
    });
    let unusual = StreamRequest::new("IU", "ANMO", &["00BZ", "00BB_H_Z1"]);
    let h = spawn(cfg(&addr, vec![unusual, nacb()]));
    assert_eq!(next(&h), connected(&addr));
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE");
}

/// A server that hangs up on each of `unknown`; it answers all else. The
/// commands after `HELLO` of `n` connections, each up to the last one.
fn hangs_up_at(l: &TcpListener, hello: &[u8], unknown: &[&str], n: usize) -> Vec<Vec<String>> {
    (0..n)
        .map(|_| {
            let mut c = sl_accept(l);
            c.expect("HELLO");
            c.send(hello);
            let mut commands = Vec::new();
            while let Some(command) = c.read_cmd() {
                let word = command.split(' ').next().unwrap().to_string();
                commands.push(command);
                if unknown.contains(&word.as_str()) || word == "END" {
                    break;
                }
                // After BATCH the requests get no replies.
                match word.as_str() {
                    "INFO" => c.send(&json_packet("")),
                    _ if commands.contains(&"BATCH".into()) && word != "BATCH" => {}
                    _ => c.send(b"OK\r\n"),
                }
            }
            commands
        })
        .collect()
}

/// A server that hangs up on a command it does not know is asked in an
/// older way after two tries, and from then on only in that way.
#[test]
fn a_server_that_hangs_up_is_asked_in_an_older_way() {
    let last = |c: &[String]| c.last().cloned().unwrap_or_default();
    for (hello, unknown, ends) in [
        (
            HELLO_V31,
            &["BATCH"][..],
            &["BATCH", "BATCH", "END", "END"][..],
        ),
        (
            HELLO_V4,
            &["USERAGENT"],
            &["USERAGENT", "USERAGENT", "END", "END"],
        ),
        (
            HELLO_V4,
            &["SLPROTO", "BATCH"],
            &["SLPROTO 4.0", "SLPROTO 4.0", "BATCH", "BATCH", "END", "END"],
        ),
        // It speaks nothing older.
        (HELLO_ONLY_V4, &["SLPROTO"], &["SLPROTO 4.0"; 4]),
    ] {
        let (l, addr) = sl_listener();
        let server = std::thread::spawn(move || hangs_up_at(&l, hello, unknown, ends.len()));
        let h = spawn(cfg(&addr, vec![anmo()]));
        let got = server.join().unwrap();
        let got: Vec<String> = got.iter().map(|c| last(c)).collect();
        assert_eq!(got.len(), ends.len());
        for (got, want) in got.iter().zip(ends) {
            assert!(got.starts_with(want), "{got} instead of {want}");
        }
        h.join();
    }
    // One question goes on at once.
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || hangs_up_at(&l, HELLO_ONLY_V4, &["SLPROTO"], 2));
    assert!(matches!(
        list_stations(&addr, Duration::from_secs(5)),
        Err(SeedLinkError::Io(_))
    ));
    server.join().unwrap();
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        hangs_up_at(&l, HELLO_V4, &["SLPROTO"], 1);
        let mut c = sl_accept(&l);
        c.expect("HELLO");
        c.send(HELLO_V4);
        c.expect("INFO STATIONS");
        c.send(b"ERROR\r\n");
        c.wait_bye()
    });
    assert_eq!(
        list_stations(&addr, Duration::from_secs(5)),
        Err(SeedLinkError::Rejected("ERROR".into()))
    );
    assert!(server.join().unwrap(), "BYE");
}

/// A v3 station without any accepted selector would send every stream: it is
/// left out.
#[test]
fn v3_leaves_out_a_station_whose_selectors_were_all_refused() {
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.hello();
        c.expect_reply("STATION NACB TW", "OK");
        c.expect_reply("SELECT --BHZ", "ERROR");
        c.expect_reply("SELECT ??HHZ", "ERROR");
        c.expect_reply("DATA", "OK");
        c.expect_reply("STATION ANMO IU", "OK");
        c.expect_reply("SELECT 00BHZ", "OK");
        c.expect_reply("DATA", "OK");
        assert_eq!(c.read_cmd(), None, "hangs up before END");
        let mut c = sl_accept(&l);
        c.handshake(&[("ANMO", "IU", &["00BHZ"], "DATA")]);
        c.wait_bye()
    });
    let h = spawn(cfg(&addr, vec![nacb(), anmo()]));
    assert_eq!(
        until(&h, |e| *e == connected(&addr)),
        [
            error("selector --BHZ for TW.NACB rejected by server"),
            error("selector ??HHZ for TW.NACB rejected by server"),
            connected(&addr),
        ]
    );
    stop_and_expect_stopped(h);
    assert!(server.join().unwrap(), "BYE");
}

// ------------------------------------------------------------------ INFO

const STATIONS: &str = r#","station":[
    {"id":"IU_ANMO","description":"Albuquerque","start_seq":5,"end_seq":18446744073709551615,"backfill":-1,
     "stream":[
        {"id":"00_B_H_Z","format":"2","subformat":"D","origin":"native","start_time":"2026-11-07T10:56:43.869538Z","end_time":"2026-11-07T12:38:40Z"},
        {"id":"_L_O_G","format":"2","subformat":"L","start_time":"2026-11-07T10:56:43Z","end_time":"bogus"}]},
    {"id":"TW_NACB","description":"","start_seq":9,"end_seq":9,"stream":[]}]"#;

#[test]
fn lists_from_json() {
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        for level in ["STREAMS", "STATIONS"] {
            let mut c = sl_accept(&l);
            c.greet4(HELLO_V4, "", "");
            c.expect(&format!("INFO {level}"));
            // In two pieces, with a pause.
            let answer = json_packet(STATIONS);
            c.send(&answer[..100]);
            std::thread::sleep(Duration::from_millis(30));
            c.send(&answer[100..]);
            assert!(c.wait_bye(), "BYE after INFO");
        }
    });
    let streams = list_streams(&addr, Duration::from_secs(5)).unwrap();
    assert_eq!(streams.len(), 2);
    assert_eq!(streams[0].nslc(), Nslc::new("IU", "ANMO", "00", "BHZ"));
    assert_eq!(streams[0].kind, 'D');
    assert_eq!(
        streams[0].end,
        Some(qn_core::time::from_ymdhms(2026, 11, 7, 12, 38, 40.0))
    );
    assert_eq!((streams[1].kind, streams[1].end), ('L', None));
    let stations = list_stations(&addr, Duration::from_secs(5)).unwrap();
    assert_eq!(stations.len(), 2);
    assert_eq!(stations[0].description, "Albuquerque");
    assert_eq!(stations[0].begin_seq, Some(5));
    assert_eq!(stations[0].end_seq, Some(u64::MAX - 1));
    assert_eq!(
        (stations[1].net.as_str(), stations[1].sta.as_str()),
        ("TW", "NACB")
    );
    assert_eq!(stations[1].end_seq, None, "an empty ring");
    server.join().unwrap();
}

#[test]
fn list_errors_from_json() {
    let refusal = br#"{"software":"x","organization":"y","error":{"code":"LIMIT","message":"document too large"}}"#;
    for (answer, want) in [
        (
            packet4("JE", 0, "", refusal),
            SeedLinkError::Rejected("LIMIT document too large".into()),
        ),
        (
            b"ERROR UNSUPPORTED\r\n".to_vec(),
            SeedLinkError::Rejected("ERROR UNSUPPORTED".into()),
        ),
    ] {
        let (l, addr) = sl_listener();
        let server = std::thread::spawn(move || {
            let mut c = sl_accept(&l);
            c.greet4(HELLO_V4, "", "");
            c.expect("INFO STREAMS");
            c.send(&answer);
            c.wait_bye()
        });
        assert_eq!(list_streams(&addr, Duration::from_secs(5)), Err(want));
        assert!(server.join().unwrap(), "BYE");
    }
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        c.greet4(HELLO_V4, "", "");
        c.expect("INFO STATIONS");
        c.send(&packet4("JI", 0, "", br#"{"station":[{"#));
        c.wait_bye()
    });
    assert!(matches!(
        list_stations(&addr, Duration::from_secs(5)),
        Err(SeedLinkError::Json(_))
    ));
    assert!(server.join().unwrap(), "BYE");
}

/// A connection kept after `INFO STREAMS` knows its protocol, capabilities
/// and filters: no second greeting. Where the server hangs up after INFO,
/// the client connects again.
#[test]
fn a_kept_connection_goes_on_in_v4() {
    for hangs_up in [false, true] {
        let (l, addr) = sl_listener();
        let server = std::thread::spawn(move || {
            let mut c = sl_accept(&l);
            c.greet4(HELLO_V4, TIME, FILTERS);
            c.expect("INFO STREAMS");
            c.send(&json_packet(STATIONS));
            if hangs_up {
                drop(c);
                c = sl_accept(&l);
                c.greet4(HELLO_V4, TIME, FILTERS);
            }
            c.subscribe4(
                &[
                    "STATION IU_ANMO",
                    "SELECT 00_B_H_Z:3",
                    "DATA ALL 2023-11-14T22:13:20.000Z",
                ],
                &[],
                &[],
            );
            c.wait_bye()
        });
        let (streams, conn) =
            list_streams_keep_conn(&addr, Duration::from_secs(5), &AtomicBool::new(false)).unwrap();
        assert_eq!(streams.len(), 2);
        let mut config = cfg(&addr, vec![anmo()]);
        config.start_time = Some(1.7e9);
        let h = spawn_with_conn(config, Some(conn));
        assert_eq!(next(&h), connected(&addr));
        stop_and_expect_stopped(h);
        assert!(server.join().unwrap(), "BYE");
    }
}

// ----------------------------------------------------------------- speed

/// How a mock on a slow link answers after the greeting.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    LineByLine,
    Batch,
    V4,
}

/// Connects to a server that answers every command `delay` after it was
/// sent, as over a link with that round-trip time, and returns the time
/// until `Connected`, without the TCP handshake.
fn connect_time(mode: Mode, stations: usize, delay: Duration) -> Duration {
    let (l, addr) = sl_listener();
    let server = std::thread::spawn(move || {
        let c = sl_accept(&l);
        let started = Instant::now();
        let (tx, rx) = std::sync::mpsc::channel::<(Instant, String)>();
        let mut out = SlConn::new(c.stream.try_clone().unwrap());
        let answers = std::thread::spawn(move || {
            let mut batch = false;
            for (at, cmd) in rx {
                std::thread::sleep((at + delay).saturating_duration_since(Instant::now()));
                match cmd.as_str() {
                    "HELLO" => out.send(match mode {
                        Mode::LineByLine => HELLO_REPLY,
                        Mode::Batch => HELLO_V31,
                        Mode::V4 => HELLO_V4,
                    }),
                    "INFO CAPABILITIES" | "INFO FORMATS" => out.send(&json_packet("")),
                    "BATCH" => {
                        out.send(b"OK\r\n");
                        batch = true;
                    }
                    "END" => return started.elapsed(),
                    _ if batch => {}
                    _ => out.send(b"OK\r\n"),
                }
            }
            panic!("no END");
        });
        let mut c = c;
        while let Some(cmd) = c.read_cmd() {
            if tx.send((Instant::now(), cmd)).is_err() {
                break;
            }
        }
        answers.join().unwrap()
    });
    let streams = (0..stations)
        .map(|i| StreamRequest::new("XX", &format!("S{i:03}"), &["--HHZ", "--HHN", "--HHE"]))
        .collect();
    let h = spawn(cfg(&addr, streams));
    let first = h.events.recv_timeout(Duration::from_secs(120));
    assert_eq!(first, Ok(connected(&addr)));
    h.join();
    server.join().unwrap()
}

/// 500 stations take three round trips, not 2500.
#[test]
fn the_handshake_does_not_grow_with_the_stations() {
    let delay = Duration::from_millis(50);
    for mode in [Mode::Batch, Mode::V4] {
        let took = connect_time(mode, 500, delay);
        assert!(took >= 3 * delay, "{mode:?}: {took:?}");
        assert!(took < 8 * delay, "{mode:?}: {took:?}");
    }
}

#[test]
#[ignore = "a measurement of a minute: cargo test --test seedlink_v4 -- --ignored --nocapture handshake_times"]
fn handshake_times() {
    for stations in [60, 500] {
        for mode in [Mode::LineByLine, Mode::Batch, Mode::V4] {
            let took = connect_time(mode, stations, Duration::from_millis(20));
            println!("{stations} stations, {mode:?}: {:.3} s", took.as_secs_f64());
        }
    }
}

/// Live smoke test; needs the network.
#[test]
#[ignore = "needs network access to rtserve.earthscope.org"]
fn live_v4() {
    let mut config = SeedLinkConfig::new(qn_net::DEFAULT_SEEDLINK, vec![anmo()]);
    config.start_time = Some(qn_core::time::now() - 300.0);
    let h = spawn(config);
    let evs = until(&h, is_data);
    assert_eq!(evs[0], connected(qn_net::DEFAULT_SEEDLINK));
    let point = h.sequences()[&StationId::new("IU", "ANMO")];
    assert_eq!(point.protocol, Protocol::V4);
    h.join();
}
