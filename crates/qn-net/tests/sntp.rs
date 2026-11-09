//! SNTP client against an in-process mock server, plus the era conversion.
//! The live test at the bottom is `#[ignore]` and is the only one that uses the network.

use qn_net::sntp::{
    EXPTECH_NTP, NTP_UNIX_DELTA, ntp_to_unix, query, query_with_time, sync, sync_with_time,
    unix_to_ntp,
};
use qn_net::{NetClock, SntpError, SntpResult, SntpSample};
use std::collections::VecDeque;
use std::io::ErrorKind;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const LOCAL: Duration = Duration::from_secs(1);
const ERA: f64 = 4_294_967_296.0;

#[derive(Clone)]
struct Reply {
    li: u8,
    vn: u8,
    mode: u8,
    stratum: u8,
    poll: i8,
    precision: i8,
    root_delay: u32,
    root_dispersion: u32,
    ref_id: [u8; 4],
    t2_delta: f64,
    t3_delta: f64,
    echo_originate: bool,
    zero_transmit: bool,
}

impl Reply {
    fn ok(t2_delta: f64, t3_delta: f64) -> Self {
        Self {
            li: 0,
            vn: 4,
            mode: 4,
            stratum: 1,
            poll: 6,
            precision: -20,
            root_delay: 0x0001_8000,
            root_dispersion: 0x0000_4000,
            ref_id: *b"GPS ",
            t2_delta,
            t3_delta,
            echo_originate: true,
            zero_transmit: false,
        }
    }

    fn li(mut self, li: u8) -> Self {
        self.li = li;
        self
    }

    fn mode(mut self, mode: u8) -> Self {
        self.mode = mode;
        self
    }

    fn stratum(mut self, stratum: u8) -> Self {
        self.stratum = stratum;
        self
    }

    fn ref_id(mut self, id: [u8; 4]) -> Self {
        self.ref_id = id;
        self
    }

    fn no_echo(mut self) -> Self {
        self.echo_originate = false;
        self
    }

    fn zero_transmit(mut self) -> Self {
        self.zero_transmit = true;
        self
    }
}

#[derive(Clone)]
enum Plan {
    Reply(Reply),
    Raw(Vec<u8>),
    Silent,
}

struct Mock {
    addr: String,
    hits: Arc<AtomicUsize>,
    reqs: Arc<Mutex<Vec<Vec<u8>>>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Mock {
    /// The last plan repeats, so a single reply covers every request and a
    /// sequence can end in a steady state.
    fn start(plans: Vec<Plan>) -> Self {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.set_nonblocking(true).unwrap();
        let addr = sock.local_addr().unwrap().to_string();
        let plans = Arc::new(Mutex::new(VecDeque::from(plans)));
        let hits = Arc::new(AtomicUsize::new(0));
        let reqs = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (hits2, reqs2, stop2) = (Arc::clone(&hits), Arc::clone(&reqs), Arc::clone(&stop));
        let join = thread::spawn(move || serve(sock, plans, hits2, reqs2, stop2));
        Self {
            addr,
            hits,
            reqs,
            stop,
            join: Some(join),
        }
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }

    fn requests(&self) -> Vec<Vec<u8>> {
        self.reqs.lock().unwrap().clone()
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.join.take() {
            let _ = thread.join();
        }
    }
}

fn serve(
    sock: UdpSocket,
    plans: Arc<Mutex<VecDeque<Plan>>>,
    hits: Arc<AtomicUsize>,
    reqs: Arc<Mutex<Vec<Vec<u8>>>>,
    stop: Arc<AtomicBool>,
) {
    let mut buf = [0u8; 512];
    while !stop.load(Ordering::SeqCst) {
        let (n, src) = match sock.recv_from(&mut buf) {
            Ok(v) => v,
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        hits.fetch_add(1, Ordering::SeqCst);
        let packet = buf[..n].to_vec();
        reqs.lock().unwrap().push(packet.clone());
        let reply = match next_plan(&plans) {
            Plan::Silent => continue,
            Plan::Raw(bytes) => bytes,
            Plan::Reply(spec) => build_reply(&packet, &spec),
        };
        let _ = sock.send_to(&reply, src);
    }
}

fn next_plan(plans: &Mutex<VecDeque<Plan>>) -> Plan {
    let mut q = plans.lock().unwrap();
    if q.len() > 1 {
        q.pop_front().unwrap()
    } else {
        q.front().cloned().unwrap_or(Plan::Silent)
    }
}

fn build_reply(req: &[u8], spec: &Reply) -> Vec<u8> {
    let mut p = vec![0u8; 48];
    p[0] = (spec.li << 6) | ((spec.vn & 7) << 3) | (spec.mode & 7);
    p[1] = spec.stratum;
    p[2] = spec.poll as u8;
    p[3] = spec.precision as u8;
    p[4..8].copy_from_slice(&spec.root_delay.to_be_bytes());
    p[8..12].copy_from_slice(&spec.root_dispersion.to_be_bytes());
    p[12..16].copy_from_slice(&spec.ref_id);
    let xmit = if req.len() >= 48 {
        req[40..48].to_vec()
    } else {
        vec![0u8; 8]
    };
    p[16..24].copy_from_slice(&xmit);
    if spec.echo_originate {
        p[24..32].copy_from_slice(&xmit);
    }
    if !spec.zero_transmit {
        let t2 = add_ntp(&xmit, spec.t2_delta);
        let t3 = add_ntp(&xmit, spec.t3_delta);
        p[32..40].copy_from_slice(&t2);
        p[40..48].copy_from_slice(&t3);
    }
    p
}

/// Adds `delta_s` to a 64-bit NTP timestamp. The seconds field wraps at 2^32.
fn add_ntp(ts: &[u8], delta_s: f64) -> [u8; 8] {
    let base = u64::from_be_bytes(ts.try_into().expect("8-byte timestamp"));
    let neg = delta_s.is_sign_negative();
    let delta_s = delta_s.abs();
    let mut whole = delta_s.floor() as u64;
    let mut frac = ((delta_s - whole as f64) * ERA).round() as u64;
    if frac >= 0x1_0000_0000 {
        whole += 1;
        frac -= 0x1_0000_0000;
    }
    let ticks = (whole << 32) | frac;
    let out = if neg {
        base.wrapping_sub(ticks)
    } else {
        base.wrapping_add(ticks)
    };
    out.to_be_bytes()
}

fn query_at(plans: Vec<Plan>, times: &[f64]) -> (Mock, Result<SntpSample, SntpError>) {
    let mock = Mock::start(plans);
    let mut iter = times.iter().copied();
    let result = query_with_time(&mock.addr, LOCAL, || {
        iter.next().expect("scripted clock exhausted")
    });
    (mock, result)
}

fn sync_at(
    plans: Vec<Plan>,
    samples: usize,
    times: &[f64],
) -> (Mock, Result<SntpResult, SntpError>) {
    let mock = Mock::start(plans);
    let mut iter = times.iter().copied();
    let result = sync_with_time(&mock.addr, samples, LOCAL, || {
        iter.next().expect("scripted clock exhausted")
    });
    (mock, result)
}

fn assert_exchange(sample: &SntpSample, t1: f64) {
    let t4 = t1 + 0.5;
    assert_eq!(sample.t1, t1);
    assert_eq!(sample.t2, t1 + 0.25);
    assert_eq!(sample.t3, t1 + 0.375);
    assert_eq!(sample.t4, t4);
    assert_eq!(sample.offset_s, 0.0625);
    assert_eq!(sample.delay_s, 0.375);
}

#[test]
fn query_computes_exact_offset_and_delay() {
    let t1 = 1_700_000_000.0;
    let (mock, result) = query_at(vec![Plan::Reply(Reply::ok(0.25, 0.375))], &[t1, t1 + 0.5]);
    let sample = result.unwrap();
    assert_exchange(&sample, t1);
    assert_eq!(sample.li, 0);
    assert_eq!(sample.version, 4);
    assert_eq!(sample.mode, 4);
    assert_eq!(sample.stratum, 1);
    assert_eq!(sample.poll, 6);
    assert_eq!(sample.precision, -20);
    assert_eq!(sample.root_delay_s, 1.5);
    assert_eq!(sample.root_dispersion_s, 0.25);
    assert_eq!(sample.ref_id, *b"GPS ");
    assert_eq!(sample.ref_id_text(), "GPS");
    assert_eq!(sample.server_addr.to_string(), mock.addr);

    let req = &mock.requests()[0];
    assert_eq!(req.len(), 48);
    assert_eq!(req[0], 0x23, "LI=0 VN=4 mode=3");
    assert!(req[1..40].iter().all(|b| *b == 0));
    let (sec, frac) = unix_to_ntp(t1);
    assert_eq!(&req[40..44], sec.to_be_bytes().as_slice());
    assert_eq!(&req[44..48], frac.to_be_bytes().as_slice());
}

#[test]
fn query_round_trips_timestamps_after_2036() {
    let boundary = ERA - NTP_UNIX_DELTA as f64;
    let t1 = boundary + 86_400.0;
    assert_eq!(unix_to_ntp(t1).0, 86_400);
    let (mock, result) = query_at(vec![Plan::Reply(Reply::ok(0.25, 0.375))], &[t1, t1 + 0.5]);
    assert_exchange(&result.unwrap(), t1);
    assert_eq!(mock.hits(), 1);
}

#[test]
fn accepts_broadcast_mode() {
    let t1 = 1_700_000_000.0;
    let (_mock, result) = query_at(
        vec![Plan::Reply(Reply::ok(0.25, 0.375).mode(5))],
        &[t1, t1 + 0.5],
    );
    let sample = result.unwrap();
    assert_eq!(sample.mode, 5);
    assert_exchange(&sample, t1);
}

#[test]
fn accepts_leap_indicator_warning() {
    let t1 = 1_700_000_000.0;
    let (_mock, result) = query_at(
        vec![Plan::Reply(Reply::ok(0.25, 0.375).li(1))],
        &[t1, t1 + 0.5],
    );
    let sample = result.unwrap();
    assert_eq!(sample.li, 1);
    assert_exchange(&sample, t1);
}

#[test]
fn rejects_originate_mismatch() {
    let mock = Mock::start(vec![Plan::Reply(Reply::ok(0.25, 0.375).no_echo())]);
    let err = query(&mock.addr, LOCAL).unwrap_err();
    assert_eq!(err, SntpError::OriginateMismatch);
}

#[test]
fn rejects_kiss_of_death() {
    for code in [b"RATE", b"DENY", b"RSTR"] {
        let mock = Mock::start(vec![Plan::Reply(
            Reply::ok(0.0, 0.0).stratum(0).ref_id(*code),
        )]);
        let err = query(&mock.addr, LOCAL).unwrap_err();
        assert_eq!(
            err,
            SntpError::KissODeath {
                code: String::from_utf8(code.to_vec()).unwrap(),
            }
        );
    }
}

#[test]
fn rejects_unsynchronised_server() {
    let mock = Mock::start(vec![Plan::Reply(Reply::ok(0.25, 0.375).li(3))]);
    let err = query(&mock.addr, LOCAL).unwrap_err();
    assert_eq!(err, SntpError::Unsynchronised);
}

#[test]
fn rejects_short_packet() {
    let mock = Mock::start(vec![Plan::Raw(b"short packet".to_vec())]);
    let err = query(&mock.addr, LOCAL).unwrap_err();
    assert_eq!(err, SntpError::ShortPacket { len: 12 });
}

#[test]
fn rejects_wrong_mode() {
    let mock = Mock::start(vec![Plan::Reply(Reply::ok(0.25, 0.375).mode(2))]);
    let err = query(&mock.addr, LOCAL).unwrap_err();
    assert_eq!(err, SntpError::BadMode { mode: 2 });
}

#[test]
fn rejects_zero_transmit() {
    let mock = Mock::start(vec![Plan::Reply(Reply::ok(0.25, 0.375).zero_transmit())]);
    let err = query(&mock.addr, LOCAL).unwrap_err();
    assert_eq!(err, SntpError::ZeroTransmit);
}

#[test]
fn rejects_bad_stratum() {
    let mock = Mock::start(vec![Plan::Reply(Reply::ok(0.25, 0.375).stratum(16))]);
    let err = query(&mock.addr, LOCAL).unwrap_err();
    assert_eq!(err, SntpError::BadStratum { stratum: 16 });
}

#[test]
fn query_times_out() {
    let mock = Mock::start(vec![Plan::Silent]);
    let started = Instant::now();
    let err = query(&mock.addr, Duration::from_millis(200)).unwrap_err();
    let elapsed = started.elapsed();
    assert_eq!(err, SntpError::Timeout);
    assert!(elapsed >= Duration::from_millis(150), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
}

#[test]
fn sync_selects_minimum_delay() {
    let base = 1_700_000_000.0;
    let delays = [0.5, 0.125, 0.25, 0.375];
    let mut times = Vec::new();
    let mut plans = Vec::new();
    for (i, delay) in delays.iter().copied().enumerate() {
        let t1 = base + i as f64 * 10.0;
        times.push(t1);
        times.push(t1 + delay);
        let delta = 0.0625 + delay / 2.0;
        plans.push(Plan::Reply(Reply::ok(delta, delta)));
    }
    let (mock, result) = sync_at(plans, delays.len(), &times);
    let result = result.unwrap();
    assert_eq!(result.offset_s, 0.0625);
    assert_eq!(result.delay_s, 0.125);
    assert_eq!(result.measured_at_local, base + 10.0 + 0.125);
    assert_eq!(result.stratum, 1);
    assert_eq!(result.ref_id, *b"GPS ");
    assert_eq!(result.server_addr.to_string(), mock.addr);
    assert_eq!(mock.hits(), 4);
}

#[test]
fn sync_keeps_a_good_sample_when_another_fails() {
    let t1 = 1_700_000_000.0;
    let plans = vec![
        Plan::Reply(Reply::ok(0.0, 0.0).mode(2)),
        Plan::Reply(Reply::ok(0.25, 0.375)),
    ];
    let times = [1.0, 2.0, t1, t1 + 0.5];
    let (_mock, result) = sync_at(plans, 2, &times);
    let result = result.unwrap();
    assert_eq!(result.offset_s, 0.0625);
    assert_eq!(result.delay_s, 0.375);
    assert_eq!(result.measured_at_local, t1 + 0.5);
}

#[test]
fn sync_treats_zero_samples_as_four() {
    let mock = Mock::start(vec![Plan::Reply(Reply::ok(0.0, 0.0))]);
    let mut n = 0u32;
    let base = 1_700_000_000.0;
    let result = sync_with_time(&mock.addr, 0, LOCAL, || {
        let i = n;
        n += 1;
        let t1 = base + (i / 2) as f64;
        if i.is_multiple_of(2) { t1 } else { t1 + 0.25 }
    })
    .unwrap();
    assert_eq!(mock.hits(), 4);
    assert_eq!(result.offset_s, -0.125);
    assert_eq!(result.delay_s, 0.25);
    assert_eq!(n, 8);
}

#[test]
fn ntp_era_round_trip_includes_2036() {
    assert_eq!(NTP_UNIX_DELTA, 2_208_988_800);
    let boundary = ERA - NTP_UNIX_DELTA as f64;
    assert_eq!(boundary, 2_085_978_496.0);

    assert_eq!(unix_to_ntp(0.0), (2_208_988_800, 0));
    assert_eq!(ntp_to_unix(2_208_988_800, 0, 0.0), 0.0);
    assert_eq!(unix_to_ntp(0.5), (2_208_988_800, 0x8000_0000));
    assert_eq!(ntp_to_unix(2_208_988_800, 0x8000_0000, 0.0), 0.5);
    assert_eq!(
        ntp_to_unix(2_208_988_800, 1, 0.0),
        1.0 / ERA,
        "one NTP fraction"
    );
    // 2024-04-02T23:58:09Z, the integer used by qn-core's epoch test.
    assert_eq!(unix_to_ntp(1_712_102_289.0), (3_921_091_089, 0));

    assert_eq!(unix_to_ntp(boundary - 1.0), (0xFFFF_FFFF, 0));
    assert_eq!(unix_to_ntp(boundary), (0, 0));
    assert_eq!(unix_to_ntp(boundary + 1.0), (1, 0));
    assert_eq!(unix_to_ntp(boundary + 0.5), (0, 0x8000_0000));
    assert_eq!(ntp_to_unix(0, 0, boundary), boundary);
    assert_eq!(ntp_to_unix(0, 0x8000_0000, boundary), boundary + 0.5);
    assert_eq!(ntp_to_unix(0xFFFF_FFFF, 0, boundary), boundary - 1.0);
    // Wire seconds 0 is 1900 when the pivot is the NTP epoch, and 2036 when it is not.
    assert_eq!(
        ntp_to_unix(0, 0, -NTP_UNIX_DELTA as f64),
        -NTP_UNIX_DELTA as f64
    );
    // 1970 is 66 years before the wrap, inside the ±68-year window of a 2036 pivot.
    assert_eq!(ntp_to_unix(2_208_988_800, 0, boundary), 0.0);

    let frac = 0xFFFF_FFFFu32;
    let almost_one = frac as f64 / ERA;
    assert_eq!(ntp_to_unix(2_208_988_800, frac, 0.0), almost_one);
    assert_eq!(unix_to_ntp(almost_one), (2_208_988_800, frac));

    // Half a fraction below the next second rounds away from zero and carries.
    let almost = 1001.0 - 0.5 / ERA;
    assert_eq!(unix_to_ntp(almost), unix_to_ntp(1001.0));
    let (sec, fraction) = unix_to_ntp(almost);
    assert_eq!(ntp_to_unix(sec, fraction, almost), 1001.0);

    for unix in [
        -0.5,
        0.0,
        0.5,
        1.0,
        1.0 / 65536.0,
        1_712_102_289.0,
        1_712_102_289.0 + 0.125,
        boundary - 1.0,
        boundary,
        boundary + 0.5,
        boundary + 86_400.0,
        boundary + 86_400.0 + 1.0 / 65536.0,
    ] {
        let (sec, fraction) = unix_to_ntp(unix);
        assert_eq!(
            ntp_to_unix(sec, fraction, unix),
            unix,
            "{unix} -> ({sec}, {fraction})"
        );
    }
}

#[test]
fn now_is_monotonic_across_a_negative_offset_step() {
    let mock = Mock::start(vec![
        Plan::Reply(Reply::ok(90.0, 90.0)),
        Plan::Reply(Reply::ok(-90.0, -90.0)),
    ]);
    let clock = NetClock::system();
    let first = clock.sync_once(&mock.addr, 1, LOCAL).unwrap();
    assert!(
        (first.offset_s - 90.0).abs() < 0.05,
        "first offset {}",
        first.offset_s
    );
    let t1 = clock.now();
    let second = clock.sync_once(&mock.addr, 1, LOCAL).unwrap();
    assert!(
        second.offset_s < -60.0,
        "second offset {} was not applied to the status path",
        second.offset_s
    );
    assert!(
        clock.offset_s() < -60.0,
        "stored offset {}",
        clock.offset_s()
    );
    let t2 = clock.now();
    assert!(t2 >= t1, "clock stepped backwards by {} s", t1 - t2);
}

#[test]
fn offset_step_over_one_hour_is_ignored() {
    let mock = Mock::start(vec![
        Plan::Reply(Reply::ok(7_200.0, 7_200.0)),
        Plan::Reply(Reply::ok(0.0, 0.0)),
    ]);
    let clock = NetClock::system();
    assert_eq!(clock.offset_s(), 0.0);
    let first = clock.sync_once(&mock.addr, 1, LOCAL).unwrap();
    assert!(
        (first.offset_s - 7_200.0).abs() < 0.05,
        "first offset {}",
        first.offset_s
    );
    let kept = clock.offset_s();
    let second = clock.sync_once(&mock.addr, 1, LOCAL).unwrap();
    assert!(
        second.offset_s.abs() < 0.05,
        "rejected sample offset {}",
        second.offset_s
    );
    assert_eq!(clock.offset_s(), kept);
    let st = clock.status();
    assert!(st.synced);
    assert!(
        st.error.as_ref().is_some_and(|e| e.contains("1 h")),
        "{st:?}"
    );
    assert_eq!(st.offset_s, kept);
}

#[test]
fn background_sync_backs_off_then_applies_offset() {
    let mut plans = vec![Plan::Reply(Reply::ok(0.0, 0.0).stratum(0).ref_id(*b"RATE")); 4];
    plans.push(Plan::Reply(Reply::ok(0.5, 0.5)));
    let mock = Mock::start(plans);
    let started = Instant::now();
    // Interval is far longer than the 5 s failure backoff, so a ~6 s sync
    // can only be the backoff path.
    let handle = NetClock::spawn(&mock.addr, Duration::from_secs(60));
    let mut saw_unsynced = false;
    let mut elapsed = None;
    while started.elapsed() < Duration::from_secs(25) {
        let st = handle.clock.status();
        if st.synced {
            elapsed = Some(started.elapsed());
            assert!((st.offset_s - 0.5).abs() < 0.05, "offset {}", st.offset_s);
            assert!(
                st.delay_s >= 0.0 && st.delay_s < 0.05,
                "delay {}",
                st.delay_s
            );
            assert!(st.error.is_none(), "{:?}", st.error);
            assert!(st.server.contains("127.0.0.1"), "{}", st.server);
            assert!(st.last_sync.is_some());
            break;
        }
        assert_eq!(st.offset_s, 0.0, "offset moved before a good sample");
        saw_unsynced = true;
        thread::sleep(Duration::from_millis(20));
    }
    let elapsed = elapsed.expect("background sync never succeeded");
    assert!(saw_unsynced, "never observed the failure window");
    assert!(
        elapsed >= Duration::from_secs(5),
        "synced in {elapsed:?}, backoff did not wait"
    );
    assert!(
        elapsed < Duration::from_secs(20),
        "synced in {elapsed:?}, waited longer than the 5 s backoff"
    );

    let t = Instant::now();
    handle.stop();
    handle.join();
    assert!(handle.is_finished());
    assert!(
        t.elapsed() < Duration::from_secs(2),
        "stop took {:?}",
        t.elapsed()
    );
}

#[test]
fn background_sync_keeps_last_offset_after_failure() {
    let mut plans = vec![Plan::Reply(Reply::ok(1.0, 1.0)); 4];
    plans.push(Plan::Reply(Reply::ok(0.0, 0.0).stratum(0).ref_id(*b"DENY")));
    let mock = Mock::start(plans);
    let handle = NetClock::spawn(&mock.addr, Duration::from_millis(300));
    let started = Instant::now();
    let mut saved = None;
    let mut held = false;
    while started.elapsed() < Duration::from_secs(8) {
        let st = handle.clock.status();
        if st.synced && st.error.is_none() && saved.is_none() {
            assert!((st.offset_s - 1.0).abs() < 0.05, "offset {}", st.offset_s);
            saved = Some(st.offset_s);
        }
        if let Some(offset) = saved
            && st.error.is_some()
        {
            assert!(st.synced);
            assert_eq!(st.offset_s, offset);
            assert!(st.error.as_ref().unwrap().contains("DENY"), "{st:?}");
            held = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(held, "status {:?}", handle.clock.status());
    let t = Instant::now();
    handle.join();
    assert!(
        t.elapsed() < Duration::from_secs(2),
        "stop took {:?}",
        t.elapsed()
    );
    // The mock is still in scope until here, so the thread was not racing a dead server.
    assert!(mock.hits() >= 5, "hits {}", mock.hits());
}

#[test]
fn system_clock_tracks_local_time() {
    let clock = NetClock::system();
    let st = clock.status();
    assert!(!st.synced);
    assert_eq!(st.offset_s, 0.0);
    assert_eq!(st.delay_s, 0.0);
    assert!(st.last_sync.is_none());
    assert!(st.server.is_empty());
    assert!(st.error.is_none());

    let before = qn_core::time::now();
    let t = clock.now();
    let after = qn_core::time::now();
    assert!(
        t + 0.05 >= before && t <= after + 0.05,
        "{before} {t} {after}"
    );
    let again = clock.now();
    assert!(again >= t);
}

/// Live smoke test. Run with `--ignored sntp`.
#[test]
#[ignore = "talks to time.exptech.com.tw"]
fn live_sntp_exptech() {
    let result = sync(EXPTECH_NTP, 4, Duration::from_secs(3)).expect("exptech ntp");
    eprintln!(
        "exptech sntp offset={:.6} s delay={:.6} s stratum={} server={} ref={}",
        result.offset_s,
        result.delay_s,
        result.stratum,
        result.server_addr,
        result.ref_id_text(),
    );
    assert!(
        result.offset_s.is_finite() && result.offset_s.abs() < 5.0,
        "offset {} s",
        result.offset_s
    );
    assert!(
        result.delay_s.is_finite() && (0.0..2.0).contains(&result.delay_s),
        "delay {} s",
        result.delay_s
    );
    assert!(
        (1..=15).contains(&result.stratum),
        "stratum {}",
        result.stratum
    );
}
