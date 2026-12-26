//! Truncated and mutated server responses must never panic.

mod common;

use common::*;
use qn_net::{
    SeedLinkConfig, SeedLinkEvent, StreamRequest, parse_event_text, parse_info_stations,
    parse_info_streams, parse_station_text, parse_station_xml, spawn,
};
use std::time::Duration;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn all_parsers(s: &str) {
    let _ = parse_station_text(s);
    let _ = parse_station_xml(s);
    let _ = parse_event_text(s);
    let _ = parse_info_stations(s);
    let _ = parse_info_streams(s);
}

#[test]
fn parsers_survive_truncation_and_mutation() {
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    for name in [
        "fdsn/station_channel.txt",
        "fdsn/station_station.txt",
        "fdsn/anmo_response.xml",
        "fdsn/usgs_events.txt",
        "seedlink/info_stations.xml",
        "seedlink/info_streams.xml",
    ] {
        let s = fixture_str(name);
        let step = (s.len() / 400).max(1);
        for n in (0..s.len()).step_by(step) {
            if s.is_char_boundary(n) {
                all_parsers(&s[..n]);
            }
        }
        let bytes = s.into_bytes();
        for _ in 0..300 {
            let mut b = bytes.clone();
            for _ in 0..4 {
                let i = (rng.next() as usize) % b.len();
                const ALPHABET: &[u8] = b"<>/|&;\"= \n0123456789abcxyz#-";
                b[i] = ALPHABET[(rng.next() % ALPHABET.len() as u64) as usize];
            }
            all_parsers(&String::from_utf8_lossy(&b));
        }
    }
}

#[test]
fn seedlink_client_survives_garbage_records() {
    garbage_records(false);
    garbage_records(true);
}

fn garbage_records(v4: bool) {
    let (l, addr) = sl_listener();
    let mut rng = Rng(42);
    let real = anmo_packets();
    let mut junk: Vec<Vec<u8>> = Vec::new();
    for k in 0..200u32 {
        let mut rec = real[(k % 5) as usize][8..].to_vec();
        for _ in 0..1 + rng.next() % 12 {
            let i = (rng.next() % 512) as usize;
            let i = if rng.next().is_multiple_of(2) {
                i % 72
            } else {
                i
            };
            rec[i] = rng.next() as u8;
        }
        junk.push(if v4 {
            // Also cut short, and miniSEED 2 announced as 3.
            rec.truncate(513 - (rng.next() % 513 * (rng.next() % 2)) as usize);
            packet4(["2D", "3D"][(k % 2) as usize], k.into(), "IU_ANMO", &rec)
        } else {
            data_packet(k, &rec)
        });
    }
    // A good packet at the end shows that the client kept in step.
    let mut last = real[0][8..].to_vec();
    last[8..13].copy_from_slice(b"GOOD ");
    junk.push(if v4 {
        packet4("2D", 200, "IU_GOOD", &last)
    } else {
        data_packet(200, &last)
    });
    let want = expected_trace(&last);
    let server = std::thread::spawn(move || {
        let mut c = sl_accept(&l);
        if v4 {
            c.greet4(HELLO_V4, "", "");
            c.subscribe4(&["STATION IU_ANMO", "SELECT 00_B_H_Z", "DATA"], &[], &[]);
        } else {
            c.handshake(&[("ANMO", "IU", &["00BHZ"], "DATA")]);
        }
        for p in &junk {
            c.send(p);
        }
        c.send(b"SLINFO  ");
        c.send(&[0u8; 512]);
        c.wait_bye()
    });
    let cfg = SeedLinkConfig::new(&addr, vec![StreamRequest::new("IU", "ANMO", &["00BHZ"])]);
    let h = spawn(cfg);
    // Each data packet yields a Data or an Error event, or none when the
    // damage makes it a text record.
    let events = until(&h, |e| *e == SeedLinkEvent::Data(want.clone()));
    for e in &events {
        assert!(
            matches!(
                e,
                SeedLinkEvent::Data(_) | SeedLinkEvent::Error(_) | SeedLinkEvent::Connected { .. }
            ),
            "unexpected {e:?}"
        );
    }
    assert!(events.len() > 150, "{} events", events.len());
    h.stop();
    while let Ok(e) = h.events.recv_timeout(Duration::from_secs(2)) {
        if e == SeedLinkEvent::Stopped {
            break;
        }
    }
    assert!(server.join().unwrap());
}
