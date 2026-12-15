//! SNTPv4 client and a clock disciplined to it.
//!
//! The exchange follows RFC 4330 / RFC 5905: a 48-byte client packet (LI = 0,
//! VN = 4, mode 3) whose transmit timestamp is T1, and a server packet (mode 4
//! or 5) carrying T2 and T3. T4 is the local time at reply arrival.
//!
//! ```text
//! offset = ((T2 − T1) + (T3 − T4)) / 2
//! delay  = (T4 − T1) − (T3 − T2)
//! ```
//!
//! NTP timestamps are 32.32 fixed-point seconds since 1900-01-01. The 32-bit
//! seconds field wraps in 2036; [`ntp_to_unix`] places a stamp in the era
//! nearest a pivot (RFC 5905 §6), so the conversion stays correct across that
//! boundary.
//!
//! [`NetClock`] holds the offset and is what the app should read instead of the
//! local clock. [`NetClock::spawn`] keeps it aligned in the background.
//! [`NetClockHandle::set_server`] retargets that thread without dropping the
//! last good offset.
//!
//! ```no_run
//! use std::time::Duration;
//! use qn_net::sntp::{DEFAULT_SYNC_INTERVAL, EXPTECH_NTP, NetClock, query};
//!
//! let sample = query(EXPTECH_NTP, Duration::from_secs(2)).unwrap();
//! println!("{:.6} s", sample.offset_s);
//!
//! let handle = NetClock::spawn(EXPTECH_NTP, DEFAULT_SYNC_INTERVAL);
//! println!("{}", handle.clock.now());
//! handle.join();
//! ```

use qn_core::Epoch;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// ExpTech's NTP server. `sntp time.exptech.com.tw` answers; the offset is
/// about a millisecond on a healthy path.
pub const EXPTECH_NTP: &str = "time.exptech.com.tw";

/// Fallback NTP server used when the primary server is unreachable.
pub const FALLBACK_NTP: &str = "time.apple.com";

/// Default gap between background synchronisations.
pub const DEFAULT_SYNC_INTERVAL: Duration = Duration::from_secs(10 * 60);

/// Samples [`sync`] takes when asked for zero (it keeps the one with the
/// smallest delay).
pub const DEFAULT_SAMPLES: usize = 4;

/// UDP port for NTP.
pub const NTP_PORT: u16 = 123;

/// Seconds from the NTP epoch (1900-01-01T00:00:00Z) to the Unix epoch.
pub const NTP_UNIX_DELTA: i64 = 2_208_988_800;

const PACKET_LEN: usize = 48;
const TRANSMIT_AT: usize = 40;
const ORIGINATE_AT: usize = 24;
const RECEIVE_AT: usize = 32;
const SAMPLE_SPACING: Duration = Duration::from_millis(200);
const BACKOFF_MIN: Duration = Duration::from_secs(5);
const BACKOFF_MAX: Duration = Duration::from_secs(5 * 60);
/// Background queries use this per-address reply wait.
const BACKGROUND_TIMEOUT: Duration = Duration::from_secs(3);
const SLEEP_SLICE: Duration = Duration::from_millis(50);
/// Ignore an update that moves the offset by more than this, once a value
/// is already installed. The first sample is always accepted.
const MAX_OFFSET_STEP: f64 = 3600.0;
const NTP_FRAC: f64 = 4_294_967_296.0;

/// Failures of an SNTP query.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SntpError {
    /// Socket failure. The string includes the address when one was chosen.
    #[error("I/O error: {0}")]
    Io(String),
    /// No reply arrived before the deadline.
    #[error("timed out")]
    Timeout,
    /// The server name did not resolve.
    #[error("cannot resolve {host}: {message}")]
    Resolve { host: String, message: String },
    /// The datagram was shorter than the 48-byte NTP header.
    #[error("short packet: {len} bytes")]
    ShortPacket { len: usize },
    /// The reply's originate timestamp is not the T1 we sent.
    #[error("originate timestamp mismatch")]
    OriginateMismatch,
    /// Leap indicator 3: the server says its clock is unsynchronised.
    #[error("unsynchronised server (LI=3)")]
    Unsynchronised,
    /// The server's transmit timestamp is the zero instant.
    #[error("zero transmit timestamp")]
    ZeroTransmit,
    /// Not a server (4) or broadcast (5) reply.
    #[error("unexpected mode {mode}")]
    BadMode { mode: u8 },
    /// Stratum outside 1–15 (stratum 0 is [`Self::KissODeath`]).
    #[error("invalid stratum {stratum}")]
    BadStratum { stratum: u8 },
    /// Stratum 0. `code` is the four-character kiss code (`RATE`, `DENY`, …).
    #[error("kiss-o'-death: {code}")]
    KissODeath { code: String },
    /// Every sample failed.
    #[error("no acceptable sample")]
    NoSample,
    /// The background sync was asked to stop between samples.
    #[error("stopped")]
    Stopped,
}

impl SntpError {
    fn is_transport(&self) -> bool {
        matches!(self, Self::Io(_) | Self::Timeout)
    }
}

/// One answered exchange.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SntpSample {
    /// `((T2 − T1) + (T3 − T4)) / 2`, seconds. Positive means the server is ahead.
    pub offset_s: f64,
    /// `(T4 − T1) − (T3 − T2)`, seconds.
    pub delay_s: f64,
    /// Leap indicator, 0–3.
    pub li: u8,
    /// NTP version from the reply.
    pub version: u8,
    /// 4 (server) or 5 (broadcast).
    pub mode: u8,
    /// 1–15.
    pub stratum: u8,
    /// Poll exponent, log2 seconds.
    pub poll: i8,
    /// Precision exponent, log2 seconds.
    pub precision: i8,
    /// Root delay, seconds.
    pub root_delay_s: f64,
    /// Root dispersion, seconds.
    pub root_dispersion_s: f64,
    /// Raw 4-byte reference identifier.
    pub ref_id: [u8; 4],
    /// Local time the request was sent.
    pub t1: Epoch,
    /// Server receive time.
    pub t2: Epoch,
    /// Server transmit time.
    pub t3: Epoch,
    /// Local time the reply arrived.
    pub t4: Epoch,
    /// Address that answered.
    pub server_addr: SocketAddr,
}

impl SntpSample {
    /// Reference identifier as text (`GPS`) or a dotted IPv4 address.
    pub fn ref_id_text(&self) -> String {
        ref_id_text(&self.ref_id)
    }
}

/// The sample [`sync`] kept: the one with the smallest delay.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SntpResult {
    /// Offset of the chosen sample, seconds.
    pub offset_s: f64,
    /// Delay of the chosen sample, seconds.
    pub delay_s: f64,
    /// Stratum of the chosen sample.
    pub stratum: u8,
    /// Address that answered.
    pub server_addr: SocketAddr,
    /// Raw 4-byte reference identifier.
    pub ref_id: [u8; 4],
    /// Local clock at reply arrival (T4) of the chosen sample.
    pub measured_at_local: Epoch,
}

impl SntpResult {
    /// Reference identifier as text (`GPS`) or a dotted IPv4 address.
    pub fn ref_id_text(&self) -> String {
        ref_id_text(&self.ref_id)
    }
}

impl From<SntpSample> for SntpResult {
    fn from(s: SntpSample) -> Self {
        Self {
            offset_s: s.offset_s,
            delay_s: s.delay_s,
            stratum: s.stratum,
            server_addr: s.server_addr,
            ref_id: s.ref_id,
            measured_at_local: s.t4,
        }
    }
}

/// What [`NetClock::status`] reports.
#[derive(Clone, Debug, PartialEq)]
pub struct ClockStatus {
    /// A sample has been applied. Stays set after a later failure; the previous
    /// offset is kept and [`Self::error`] explains the failure.
    pub synced: bool,
    /// Offset currently added by [`NetClock::now`], seconds (microsecond steps).
    pub offset_s: f64,
    /// Delay of the last applied sample, or 0.
    pub delay_s: f64,
    /// Local time (T4) of the last applied sample.
    pub last_sync: Option<Epoch>,
    /// Configured server, or the answering address if none was configured.
    /// [`NetClockHandle::set_server`] replaces this immediately, before the
    /// next sync finishes.
    pub server: String,
    /// Last failure, or the reason an update was ignored. Cleared on a good apply.
    pub error: Option<String>,
}

/// Reference identifier as text, or dotted IPv4 when the bytes are not ASCII.
pub fn ref_id_text(id: &[u8; 4]) -> String {
    let ascii = id
        .iter()
        .all(|b| b.is_ascii_graphic() || *b == b' ' || *b == 0);
    if ascii {
        let end = id.iter().position(|b| *b == 0).unwrap_or(id.len());
        let s = String::from_utf8_lossy(&id[..end]).trim().to_string();
        if !s.is_empty() {
            return s;
        }
    }
    format!("{}.{}.{}.{}", id[0], id[1], id[2], id[3])
}

/// Encodes a Unix instant as the on-wire NTP seconds and fraction.
///
/// The seconds field is the low 32 bits, so instants in era 1 (2036 and after)
/// wrap the way RFC 5905 requires. Values that are not finite, or before the
/// NTP epoch, encode as zero.
pub fn unix_to_ntp(unix: Epoch) -> (u32, u32) {
    if !unix.is_finite() {
        return (0, 0);
    }
    // Split the fraction off the Unix instant first. Adding the 1900 offset to the
    // whole f64 first would swallow a 2^-32 fraction: at that magnitude an f64's
    // ulp is coarser than one NTP tick.
    let mut sec = unix.floor();
    let mut frac = (unix - sec) * NTP_FRAC;
    if !frac.is_finite() {
        return (0, 0);
    }
    frac = frac.round();
    if frac >= NTP_FRAC {
        sec += 1.0;
        frac -= NTP_FRAC;
    } else if frac < 0.0 {
        sec -= 1.0;
        frac += NTP_FRAC;
    }
    let ntp_sec = sec + NTP_UNIX_DELTA as f64;
    if ntp_sec < 0.0 || !ntp_sec.is_finite() {
        return (0, 0);
    }
    // `f64 as u32` saturates at u32::MAX, so a stamp in the next era would not wrap.
    // Truncate the integer seconds through u64 instead (low 32 bits).
    (ntp_sec as u64 as u32, frac as u32)
}

/// Decodes an on-wire NTP timestamp into Unix seconds.
///
/// `pivot` selects the era. The 32-bit seconds field is the one within ±2^31
/// seconds of `pivot` (the adjacent-era rule in RFC 5905 §6). Pass a local
/// time close to the stamp — the client passes T1.
pub fn ntp_to_unix(seconds: u32, fraction: u32, pivot: Epoch) -> Epoch {
    // Era from the pivot's whole seconds only. Adding the 1900 offset to the
    // full f64 would smear the pivot's fraction into the seconds.
    let pivot_unix = if pivot.is_finite() {
        pivot.floor() as i64
    } else {
        0
    };
    let pivot_sec = pivot_unix.wrapping_add(NTP_UNIX_DELTA);
    // Bit cast, not a numeric narrowing: the difference is modulo 2^32 and then
    // read as a signed 32-bit step, which is how the era nearest the pivot is chosen.
    let delta = seconds.wrapping_sub(pivot_sec as u32) as i32;
    let full_sec = pivot_sec.wrapping_add(i64::from(delta));
    let unix_sec = full_sec.wrapping_sub(NTP_UNIX_DELTA);
    unix_sec as f64 + f64::from(fraction) / NTP_FRAC
}

fn unix_to_ntp_bytes(unix: Epoch) -> [u8; 8] {
    let (sec, frac) = unix_to_ntp(unix);
    let mut out = [0u8; 8];
    out[..4].copy_from_slice(&sec.to_be_bytes());
    out[4..].copy_from_slice(&frac.to_be_bytes());
    out
}

fn ntp_bytes_to_unix(bytes: &[u8], pivot: Epoch) -> Epoch {
    let sec = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let frac = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    ntp_to_unix(sec, frac, pivot)
}

fn ntp_short(bytes: &[u8]) -> f64 {
    let raw = i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    raw as f64 / 65536.0
}

const fn li_vn_mode(li: u8, vn: u8, mode: u8) -> u8 {
    ((li & 0b11) << 6) | ((vn & 0b111) << 3) | (mode & 0b111)
}

fn kiss_code(id: &[u8; 4]) -> String {
    let s: String = id
        .iter()
        .copied()
        .filter(|b| b.is_ascii_graphic() || *b == b' ')
        .map(|b| b as char)
        .collect();
    let s = s.trim().to_string();
    if s.is_empty() { "????".to_string() } else { s }
}

fn copy8(bytes: &[u8], at: usize) -> [u8; 8] {
    let mut out = [0u8; 8];
    out.copy_from_slice(&bytes[at..at + 8]);
    out
}

/// One sample from `server` (`host`, `host:port`, or an IP). The default port
/// is 123. Every resolved address is tried, in order, until one answers; a
/// protocol rejection is returned immediately.
///
/// `timeout` is the reply deadline for each address. `Duration::ZERO` fails
/// at once with [`SntpError::Timeout`].
pub fn query(server: &str, timeout: Duration) -> Result<SntpSample, SntpError> {
    query_with_time(server, timeout, qn_core::time::now)
}

/// [`query`] with an injected local clock. `now` is called for T1 immediately
/// before the request is sent and for T4 when a reply arrives. A timed-out
/// attempt consumes only T1. Tests use this so T1–T4 are exact.
pub fn query_with_time(
    server: &str,
    timeout: Duration,
    mut now: impl FnMut() -> Epoch,
) -> Result<SntpSample, SntpError> {
    let addrs = server_addrs(server)?;
    query_addrs(&addrs, timeout, &mut now)
}

fn query_addrs(
    addrs: &[SocketAddr],
    timeout: Duration,
    now: &mut impl FnMut() -> Epoch,
) -> Result<SntpSample, SntpError> {
    let mut last = SntpError::Resolve {
        host: String::new(),
        message: "no addresses".into(),
    };
    if addrs.is_empty() {
        return Err(last);
    }
    for addr in addrs {
        match exchange(*addr, timeout, now) {
            Ok(sample) => return Ok(sample),
            Err(e) if e.is_transport() => {
                log::debug!("sntp: {addr}: {e}");
                last = e;
            }
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

/// `samples` exchanges, about 200 ms apart, keeping the one with the smallest
/// delay. `samples == 0` means [`DEFAULT_SAMPLES`]. A sample that fails is
/// skipped; if every sample fails, the last error is returned.
pub fn sync(server: &str, samples: usize, timeout: Duration) -> Result<SntpResult, SntpError> {
    sync_with_time(server, samples, timeout, qn_core::time::now)
}

/// [`sync`] with an injected local clock. See [`query_with_time`].
pub fn sync_with_time(
    server: &str,
    samples: usize,
    timeout: Duration,
    mut now: impl FnMut() -> Epoch,
) -> Result<SntpResult, SntpError> {
    collect(server, samples, timeout, &mut now, None)
}

fn collect(
    server: &str,
    samples: usize,
    timeout: Duration,
    now: &mut impl FnMut() -> Epoch,
    stop: Option<&AtomicBool>,
) -> Result<SntpResult, SntpError> {
    let n = if samples == 0 {
        DEFAULT_SAMPLES
    } else {
        samples
    };
    let mut best: Option<SntpSample> = None;
    let mut last_err = None;
    for i in 0..n {
        if stop_set(stop) {
            return Err(SntpError::Stopped);
        }
        match query_with_time(server, timeout, &mut *now) {
            Ok(sample) => {
                if best
                    .as_ref()
                    .is_none_or(|prev| sample.delay_s < prev.delay_s)
                {
                    best = Some(sample);
                }
            }
            Err(e) => last_err = Some(e),
        }
        if i + 1 < n && !sleep_stop(SAMPLE_SPACING, stop) {
            return Err(SntpError::Stopped);
        }
    }
    best.map(SntpResult::from)
        .ok_or_else(|| last_err.unwrap_or(SntpError::NoSample))
}

fn exchange(
    addr: SocketAddr,
    timeout: Duration,
    now: &mut impl FnMut() -> Epoch,
) -> Result<SntpSample, SntpError> {
    if timeout.is_zero() {
        return Err(SntpError::Timeout);
    }
    let socket = bind_for(addr)?;
    socket.connect(addr).map_err(|e| io_err(addr, e))?;
    socket
        .set_write_timeout(Some(timeout))
        .map_err(|e| io_err(addr, e))?;

    let t1 = now();
    let t1_bytes = unix_to_ntp_bytes(t1);
    let mut req = [0u8; PACKET_LEN];
    req[0] = li_vn_mode(0, 4, 3);
    req[TRANSMIT_AT..TRANSMIT_AT + 8].copy_from_slice(&t1_bytes);

    let deadline = Instant::now() + timeout;
    socket.send(&req).map_err(|e| io_err(addr, e))?;

    let mut buf = [0u8; 1024];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(SntpError::Timeout);
        }
        socket
            .set_read_timeout(Some(left))
            .map_err(|e| io_err(addr, e))?;
        match socket.recv(&mut buf) {
            Ok(0) => return Err(SntpError::ShortPacket { len: 0 }),
            Ok(n) => {
                let t4 = now();
                return parse_reply(&buf[..n], &t1_bytes, t1, t4, addr);
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if is_timeout(&e) => return Err(SntpError::Timeout),
            Err(e) => return Err(io_err(addr, e)),
        }
    }
}

fn parse_reply(
    buf: &[u8],
    t1_bytes: &[u8; 8],
    t1: Epoch,
    t4: Epoch,
    addr: SocketAddr,
) -> Result<SntpSample, SntpError> {
    if buf.len() < PACKET_LEN {
        return Err(SntpError::ShortPacket { len: buf.len() });
    }
    let li = buf[0] >> 6;
    let version = (buf[0] >> 3) & 0x7;
    let mode = buf[0] & 0x7;
    if mode != 4 && mode != 5 {
        return Err(SntpError::BadMode { mode });
    }
    if copy8(buf, ORIGINATE_AT) != *t1_bytes {
        return Err(SntpError::OriginateMismatch);
    }
    let stratum = buf[1];
    let ref_id = [buf[12], buf[13], buf[14], buf[15]];
    if stratum == 0 {
        return Err(SntpError::KissODeath {
            code: kiss_code(&ref_id),
        });
    }
    if !(1..=15).contains(&stratum) {
        return Err(SntpError::BadStratum { stratum });
    }
    if li == 3 {
        return Err(SntpError::Unsynchronised);
    }
    if copy8(buf, TRANSMIT_AT) == [0; 8] {
        return Err(SntpError::ZeroTransmit);
    }

    let t2 = ntp_bytes_to_unix(&buf[RECEIVE_AT..RECEIVE_AT + 8], t1);
    let t3 = ntp_bytes_to_unix(&buf[TRANSMIT_AT..TRANSMIT_AT + 8], t1);
    let offset_s = ((t2 - t1) + (t3 - t4)) / 2.0;
    let delay_s = (t4 - t1) - (t3 - t2);
    Ok(SntpSample {
        offset_s,
        delay_s,
        li,
        version,
        mode,
        stratum,
        poll: i8::from_be_bytes([buf[2]]),
        precision: i8::from_be_bytes([buf[3]]),
        root_delay_s: ntp_short(&buf[4..8]),
        root_dispersion_s: ntp_short(&buf[8..12]),
        ref_id,
        t1,
        t2,
        t3,
        t4,
        server_addr: addr,
    })
}

fn bind_for(addr: SocketAddr) -> Result<UdpSocket, SntpError> {
    let local = if addr.is_ipv4() {
        SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))
    } else {
        SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))
    };
    UdpSocket::bind(local).map_err(|e| io_err(addr, e))
}

fn server_addrs(server: &str) -> Result<Vec<SocketAddr>, SntpError> {
    let server = server.trim();
    if server.is_empty() {
        return Err(SntpError::Resolve {
            host: server.to_string(),
            message: "empty host".into(),
        });
    }
    let target = socket_target(server);
    match target.to_socket_addrs() {
        Ok(iter) => {
            let addrs: Vec<_> = iter.collect();
            if addrs.is_empty() {
                Err(SntpError::Resolve {
                    host: server.to_string(),
                    message: "no addresses".into(),
                })
            } else {
                Ok(addrs)
            }
        }
        Err(e) => Err(SntpError::Resolve {
            host: server.to_string(),
            message: e.to_string(),
        }),
    }
}

fn socket_target(server: &str) -> String {
    if server.parse::<SocketAddr>().is_ok() {
        return server.to_string();
    }
    if let Ok(ip) = server.parse::<IpAddr>() {
        return SocketAddr::new(ip, NTP_PORT).to_string();
    }
    if let Some((host, port)) = server.rsplit_once(':')
        && !host.is_empty()
        && !host.contains(':')
        && port.parse::<u16>().is_ok()
    {
        return server.to_string();
    }
    format!("{server}:{NTP_PORT}")
}

fn io_err(addr: SocketAddr, err: std::io::Error) -> SntpError {
    if is_timeout(&err) {
        SntpError::Timeout
    } else {
        SntpError::Io(format!("{addr}: {err}"))
    }
}

fn is_timeout(err: &std::io::Error) -> bool {
    matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock)
}

fn stop_set(stop: Option<&AtomicBool>) -> bool {
    stop.is_some_and(|flag| flag.load(Ordering::SeqCst))
}

/// Sleeps `total`, waking often enough to notice `stop`. Returns false when stopped.
fn sleep_stop(total: Duration, stop: Option<&AtomicBool>) -> bool {
    let start = Instant::now();
    while start.elapsed() < total {
        if stop_set(stop) {
            return false;
        }
        let left = total.saturating_sub(start.elapsed());
        std::thread::sleep(left.min(SLEEP_SLICE));
    }
    !stop_set(stop)
}

fn offset_to_us(offset_s: f64) -> i64 {
    if !offset_s.is_finite() {
        return 0;
    }
    let us = (offset_s * 1_000_000.0).round();
    if us >= i64::MAX as f64 {
        i64::MAX
    } else if us <= i64::MIN as f64 {
        i64::MIN
    } else {
        us as i64
    }
}

fn us_to_offset(us: i64) -> f64 {
    us as f64 / 1_000_000.0
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

struct State {
    server: String,
    /// Bumped by [`NetClockHandle::set_server`]. The worker syncs again when
    /// this no longer matches the generation it last started with.
    generation: u64,
    synced: bool,
    last: Option<SntpResult>,
    error: Option<String>,
    /// Last instant [`NetClock::now`] returned. The clock never goes earlier.
    last_now: Option<Epoch>,
}

/// A clock whose `now` is the local clock plus an SNTP offset.
///
/// Share it as `Arc<NetClock>`. The offset is an [`AtomicI64`] of microseconds.
/// The last good [`SntpResult`] sits behind a mutex. A failed sync leaves the
/// offset where it was.
pub struct NetClock {
    offset_us: AtomicI64,
    state: Mutex<State>,
    /// Wakes the background thread out of its interval or backoff sleep.
    wake: Condvar,
    /// Times the background thread came back from a wait in [`pause_for`].
    #[cfg(test)]
    pause_wakes: std::sync::atomic::AtomicUsize,
}

/// Handle for a [`NetClock::spawn`] thread. Dropping it stops the thread and waits
/// for it. Clone [`Self::clock`] to keep reading time after the handle is gone.
#[must_use = "dropping the handle stops the sync thread"]
pub struct NetClockHandle {
    /// The clock the thread updates.
    pub clock: Arc<NetClock>,
    stop: Arc<AtomicBool>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl NetClock {
    fn new(server: &str) -> Self {
        Self {
            offset_us: AtomicI64::new(0),
            state: Mutex::new(State {
                server: server.to_string(),
                generation: 0,
                synced: false,
                last: None,
                error: None,
                last_now: None,
            }),
            wake: Condvar::new(),
            #[cfg(test)]
            pause_wakes: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Offset 0, no network. For tests and for running offline.
    pub fn system() -> Arc<Self> {
        Arc::new(Self::new(""))
    }

    /// Syncs immediately, then every `interval` (`Duration::ZERO` uses
    /// [`DEFAULT_SYNC_INTERVAL`]). After a failure the next try waits 5 s and
    /// the wait doubles up to 5 min. [`NetClockHandle::set_server`] changes
    /// the server and wakes the thread to sync at once; the offset already in
    /// use stays until that sync succeeds. The thread stops when the handle is
    /// dropped or [`NetClockHandle::stop`] is called.
    pub fn spawn(server: impl Into<String>, interval: Duration) -> NetClockHandle {
        Self::spawn_with_fallbacks(server, std::iter::empty::<String>(), interval)
    }

    /// Like [`Self::spawn`], trying each server in `fallbacks` in order whenever
    /// the primary server fails on a cycle. The primary server is always tried
    /// first on every cycle.
    pub fn spawn_with_fallbacks(
        server: impl Into<String>,
        fallbacks: impl IntoIterator<Item = String>,
        interval: Duration,
    ) -> NetClockHandle {
        let server = server.into();
        let fallbacks: Vec<String> = fallbacks
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let interval = if interval.is_zero() {
            DEFAULT_SYNC_INTERVAL
        } else {
            interval
        };
        let clock = Arc::new(Self::new(&server));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_clock = Arc::clone(&clock);
        let worker_stop = Arc::clone(&stop);
        let join = std::thread::Builder::new()
            .name("qn-sntp".to_string())
            .spawn(move || worker(worker_clock, fallbacks, interval, worker_stop))
            .expect("spawn sntp thread");
        NetClockHandle {
            clock,
            stop,
            join: Mutex::new(Some(join)),
        }
    }

    /// Local time plus the offset. Never earlier than a value already returned:
    /// if a new offset would step backwards, the previous reading is repeated
    /// until local time catches up.
    pub fn now(&self) -> Epoch {
        let mut st = lock(&self.state);
        let raw = qn_core::time::now() + us_to_offset(self.offset_us.load(Ordering::Acquire));
        if !raw.is_finite() {
            return st.last_now.unwrap_or(0.0);
        }
        match st.last_now {
            Some(prev) if raw < prev => prev,
            _ => {
                st.last_now = Some(raw);
                raw
            }
        }
    }

    /// Offset in seconds, in microsecond steps.
    pub fn offset_s(&self) -> f64 {
        us_to_offset(self.offset_us.load(Ordering::Acquire))
    }

    /// The last synchronisation, and the error from the latest attempt if it failed.
    pub fn status(&self) -> ClockStatus {
        let st = lock(&self.state);
        let delay_s = st.last.as_ref().map(|r| r.delay_s).unwrap_or(0.0);
        let last_sync = st.last.as_ref().map(|r| r.measured_at_local);
        ClockStatus {
            synced: st.synced,
            offset_s: self.offset_s(),
            delay_s,
            last_sync,
            server: st.server.clone(),
            error: st.error.clone(),
        }
    }

    /// One [`sync`], applied with the one-hour step limit.
    ///
    /// The returned sample is the measurement. When its offset is more than an
    /// hour away from the offset already in use, it is not applied: the clock
    /// keeps the previous offset and [`Self::status`] records the reason. The
    /// first sample is applied however large it is. A transport or protocol
    /// error also leaves the offset unchanged.
    pub fn sync_once(
        &self,
        server: &str,
        samples: usize,
        timeout: Duration,
    ) -> Result<SntpResult, SntpError> {
        self.sync_with_fallbacks_stopping(server, &[], samples, timeout, None)
    }

    fn sync_with_fallbacks_stopping(
        &self,
        server: &str,
        fallbacks: &[&str],
        samples: usize,
        timeout: Duration,
        stop: Option<&AtomicBool>,
    ) -> Result<SntpResult, SntpError> {
        let mut now = qn_core::time::now;
        let first_err = match collect(server, samples, timeout, &mut now, stop) {
            Ok(result) => {
                self.install(&result);
                return Ok(result);
            }
            Err(SntpError::Stopped) => return Err(SntpError::Stopped),
            Err(e) => e,
        };
        let mut last_err = first_err;
        for &fb in fallbacks {
            if fb.is_empty() || fb.eq_ignore_ascii_case(server) {
                continue;
            }
            if stop.is_some_and(|s| s.load(Ordering::SeqCst)) {
                return Err(SntpError::Stopped);
            }
            log::warn!("sntp: {server} failed ({last_err}); trying fallback {fb}");
            match collect(fb, samples, timeout, &mut now, stop) {
                Ok(result) => {
                    self.install(&result);
                    return Ok(result);
                }
                Err(SntpError::Stopped) => return Err(SntpError::Stopped),
                Err(e) => {
                    last_err = e;
                }
            }
        }
        self.note_error(&last_err);
        Err(last_err)
    }

    fn install(&self, result: &SntpResult) -> bool {
        let mut st = lock(&self.state);
        if st.synced {
            let prev = us_to_offset(self.offset_us.load(Ordering::Acquire));
            let step = result.offset_s - prev;
            if step.abs() > MAX_OFFSET_STEP {
                log::warn!(
                    "sntp: ignoring offset {new:.6} s from {addr} (step {step:.3} s exceeds 1 h)",
                    new = result.offset_s,
                    addr = result.server_addr,
                );
                st.error = Some(format!("ignored offset step of {step:.3} s (limit 1 h)"));
                return false;
            }
        }
        self.offset_us
            .store(offset_to_us(result.offset_s), Ordering::Release);
        if st.server.is_empty() {
            st.server = result.server_addr.to_string();
        }
        st.last = Some(*result);
        st.synced = true;
        st.error = None;
        log::info!(
            "sntp: offset {:.6} s, delay {:.6} s, stratum {}, {}",
            result.offset_s,
            result.delay_s,
            result.stratum,
            result.server_addr
        );
        true
    }

    fn note_error(&self, err: &SntpError) {
        log::warn!("sntp: {err}");
        lock(&self.state).error = Some(err.to_string());
    }
}

impl NetClockHandle {
    /// Syncs against `server` from now on, and wakes the worker so the next
    /// attempt starts now instead of at the end of the current interval.
    ///
    /// [`NetClock::status`] names `server` at once. The offset already in use
    /// stays until a sync against `server` succeeds, so a bad host does not
    /// pull [`NetClock::now`] back to the system clock. A failed attempt is
    /// recorded the same way as any other failed sync.
    pub fn set_server(&self, server: impl Into<String>) {
        {
            let mut st = lock(&self.clock.state);
            st.server = server.into();
            st.generation = st.generation.wrapping_add(1);
        }
        self.clock.wake.notify_one();
    }

    /// Asks the sync thread to stop. A thread waiting out its interval or
    /// backoff wakes at once; between the samples of a sync it notices within
    /// 50 ms, and in a socket read within the current reply timeout.
    pub fn stop(&self) {
        {
            // Set under the lock `pause_for` checks it under, so the wake
            // cannot fall between that check and the wait.
            let _state = lock(&self.clock.state);
            self.stop.store(true, Ordering::SeqCst);
        }
        self.clock.wake.notify_one();
    }

    /// Stops the thread and waits for it to exit.
    pub fn join(&self) {
        self.stop();
        if let Some(thread) = lock(&self.join).take() {
            let _ = thread.join();
        }
    }

    /// Whether [`Self::join`] has finished or the thread has already exited.
    pub fn is_finished(&self) -> bool {
        lock(&self.join)
            .as_ref()
            .is_none_or(|thread| thread.is_finished())
    }
}

impl Drop for NetClockHandle {
    fn drop(&mut self) {
        self.join();
    }
}

/// Waits out `total`, or returns early when `seen` is no longer the clock's
/// generation. Returns false when `stop` is set.
///
/// Sleeps until the deadline: [`NetClockHandle::set_server`] and
/// [`NetClockHandle::stop`] change what it checks under the same lock and then
/// notify, so it wakes only for them, at the deadline, or spuriously.
fn pause_for(clock: &NetClock, total: Duration, stop: &AtomicBool, seen: u64) -> bool {
    let deadline = Instant::now() + total;
    let mut guard = lock(&clock.state);
    loop {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        if guard.generation != seen {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        let (next, _) = clock
            .wake
            .wait_timeout(guard, deadline.saturating_duration_since(now))
            .unwrap_or_else(|poison| poison.into_inner());
        guard = next;
        #[cfg(test)]
        clock.pause_wakes.fetch_add(1, Ordering::Relaxed);
    }
}

fn worker(clock: Arc<NetClock>, fallbacks: Vec<String>, interval: Duration, stop: Arc<AtomicBool>) {
    let mut backoff = BACKOFF_MIN;
    let fb_refs: Vec<&str> = fallbacks.iter().map(String::as_str).collect();
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let (server, generation) = {
            let st = lock(&clock.state);
            (st.server.clone(), st.generation)
        };
        match clock.sync_with_fallbacks_stopping(
            &server,
            &fb_refs,
            DEFAULT_SAMPLES,
            BACKGROUND_TIMEOUT,
            Some(&stop),
        ) {
            Ok(_) => {
                backoff = BACKOFF_MIN;
                if !pause_for(&clock, interval, &stop, generation) {
                    break;
                }
            }
            Err(SntpError::Stopped) => break,
            Err(_) => {
                // A server change during this attempt should retry at once,
                // not after the failure backoff that belonged to the old host.
                let changed = lock(&clock.state).generation != generation;
                if !changed && !pause_for(&clock, backoff, &stop, generation) {
                    break;
                }
                if lock(&clock.state).generation != generation {
                    backoff = BACKOFF_MIN;
                } else {
                    backoff = backoff.saturating_mul(2).min(BACKOFF_MAX);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::thread::JoinHandle;
    use std::time::Duration;

    fn fake(offset: f64) -> SntpResult {
        SntpResult {
            offset_s: offset,
            delay_s: 0.01,
            stratum: 1,
            server_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 123)),
            ref_id: *b"GPS ",
            measured_at_local: 1_700_000_000.0,
        }
    }

    #[test]
    fn client_request_byte_is_li0_vn4_mode3() {
        assert_eq!(li_vn_mode(0, 4, 3), 0x23);
    }

    #[test]
    fn resolves_ip_literals_without_dns() {
        assert_eq!(
            server_addrs("127.0.0.1").unwrap(),
            vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 123))]
        );
        assert_eq!(
            server_addrs("  127.0.0.1:9  ").unwrap(),
            vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 9))]
        );
        assert_eq!(
            server_addrs("::1").unwrap(),
            vec![SocketAddr::from((Ipv6Addr::LOCALHOST, 123))]
        );
        assert_eq!(
            server_addrs("[::1]").unwrap(),
            vec![SocketAddr::from((Ipv6Addr::LOCALHOST, 123))]
        );
        assert_eq!(
            server_addrs("[::1]:123").unwrap(),
            vec![SocketAddr::from((Ipv6Addr::LOCALHOST, 123))]
        );
        assert!(matches!(
            server_addrs("   "),
            Err(SntpError::Resolve { .. })
        ));
    }

    #[test]
    fn offset_round_trips_through_microseconds() {
        for v in [0.0, 0.0625, 0.5, 1.5, 30.0, -30.0, 3600.0, -3600.0] {
            let clock = NetClock::system();
            assert!(clock.install(&fake(v)), "{v}");
            assert_eq!(clock.offset_s(), v, "{v}");
        }
    }

    #[test]
    fn one_hour_step_limit_is_exact() {
        let clock = NetClock::system();
        assert!(clock.install(&fake(0.0)));
        assert!(clock.install(&fake(3600.0)));
        assert_eq!(clock.offset_s(), 3600.0);
        assert!(clock.status().error.is_none());

        assert!(!clock.install(&fake(7200.0 + 0.001)));
        assert_eq!(clock.offset_s(), 3600.0);
        let err = clock.status().error.unwrap();
        assert!(err.contains("1 h"), "{err}");

        assert!(!clock.install(&fake(-0.001)));
        assert_eq!(clock.offset_s(), 3600.0);

        // Exactly one hour back is still inside the limit.
        assert!(clock.install(&fake(0.0)));
        assert_eq!(clock.offset_s(), 0.0);
        assert!(clock.status().error.is_none());
    }

    #[test]
    fn first_offset_may_exceed_one_hour_and_a_failure_keeps_it() {
        let clock = NetClock::system();
        assert!(clock.install(&fake(10_000.0)));
        assert_eq!(clock.offset_s(), 10_000.0);
        clock.note_error(&SntpError::Timeout);
        let st = clock.status();
        assert!(st.synced);
        assert_eq!(st.offset_s, 10_000.0);
        assert_eq!(st.delay_s, 0.01);
        assert_eq!(st.error.as_deref(), Some("timed out"));
        assert_eq!(st.last_sync, Some(1_700_000_000.0));
    }

    #[test]
    fn now_holds_across_a_negative_offset_step() {
        let clock = NetClock::system();
        assert!(clock.install(&fake(30.0)));
        let t1 = clock.now();
        assert!(clock.install(&fake(-30.0)));
        assert_eq!(clock.offset_s(), -30.0);
        let t2 = clock.now();
        assert!(t2 >= t1, "clock stepped back by {} s", t1 - t2);
        std::thread::sleep(Duration::from_millis(5));
        let t3 = clock.now();
        assert_eq!(t3, t2, "held value moved before local time caught up");
    }

    #[test]
    fn types_are_send() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<NetClock>();
        assert_send_sync::<SntpSample>();
        assert_send_sync::<SntpResult>();
        assert_send_sync::<SntpError>();
        assert_send_sync::<ClockStatus>();
        assert_send_sync::<NetClockHandle>();
    }

    struct Mini {
        addr: SocketAddr,
        hits: Arc<AtomicUsize>,
        stop: Arc<AtomicBool>,
        join: Option<JoinHandle<()>>,
    }

    impl Mini {
        fn spawn(reply: impl Fn(&[u8]) -> Option<Vec<u8>> + Send + 'static) -> Self {
            let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
            sock.set_nonblocking(true).unwrap();
            let addr = sock.local_addr().unwrap();
            let hits = Arc::new(AtomicUsize::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let hits2 = Arc::clone(&hits);
            let stop2 = Arc::clone(&stop);
            let join = std::thread::spawn(move || {
                let mut buf = [0u8; 128];
                while !stop2.load(Ordering::SeqCst) {
                    match sock.recv_from(&mut buf) {
                        Ok((n, src)) => {
                            hits2.fetch_add(1, Ordering::SeqCst);
                            if let Some(bytes) = reply(&buf[..n]) {
                                let _ = sock.send_to(&bytes, src);
                            }
                        }
                        Err(e)
                            if e.kind() == ErrorKind::WouldBlock
                                || e.kind() == ErrorKind::TimedOut =>
                        {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        Err(e) if e.kind() == ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
            });
            Self {
                addr,
                hits,
                stop,
                join: Some(join),
            }
        }

        fn hits(&self) -> usize {
            self.hits.load(Ordering::SeqCst)
        }
    }

    impl Drop for Mini {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(thread) = self.join.take() {
                let _ = thread.join();
            }
        }
    }

    fn valid_reply(req: &[u8]) -> Vec<u8> {
        let mut p = vec![0u8; 48];
        p[0] = 0x24;
        p[1] = 1;
        p[12..16].copy_from_slice(b"LOCL");
        if req.len() >= 48 {
            p[24..32].copy_from_slice(&req[40..48]);
            p[32..40].copy_from_slice(&req[40..48]);
            p[40..48].copy_from_slice(&req[40..48]);
        }
        p
    }

    /// Same as [`valid_reply`], with the transmit timestamp `ahead_s` later so
    /// the measured offset is about `ahead_s / 2`.
    fn reply_ahead(req: &[u8], ahead_s: u32) -> Vec<u8> {
        let mut packet = valid_reply(req);
        if req.len() >= 48 {
            let secs =
                u32::from_be_bytes([req[40], req[41], req[42], req[43]]).wrapping_add(ahead_s);
            packet[40..44].copy_from_slice(&secs.to_be_bytes());
        }
        packet
    }

    fn until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < limit {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        done()
    }

    #[test]
    fn failover_skips_a_silent_address() {
        let blackhole = UdpSocket::bind("127.0.0.1:0").unwrap();
        let silent = blackhole.local_addr().unwrap();
        let good = Mini::spawn(|req| Some(valid_reply(req)));
        let mut now = qn_core::time::now;
        let sample =
            query_addrs(&[silent, good.addr], Duration::from_millis(200), &mut now).unwrap();
        assert_eq!(sample.server_addr, good.addr);
        assert_eq!(sample.stratum, 1);
        assert!(good.hits() >= 1);
    }

    #[test]
    fn protocol_error_does_not_try_the_next_address() {
        let bad = Mini::spawn(|_| Some(vec![0u8; 48]));
        let good = Mini::spawn(|req| Some(valid_reply(req)));
        let mut now = qn_core::time::now;
        let err =
            query_addrs(&[bad.addr, good.addr], Duration::from_secs(1), &mut now).unwrap_err();
        assert_eq!(err, SntpError::BadMode { mode: 0 });
        assert_eq!(good.hits(), 0);
    }

    #[test]
    fn set_server_syncs_against_the_new_server_promptly() {
        // Far longer than the wait below. A worker that ignored the wake
        // would still be inside this interval when the test gives up.
        const INTERVAL: Duration = Duration::from_secs(60);
        let first = Mini::spawn(|req| Some(valid_reply(req)));
        let second = Mini::spawn(|req| Some(valid_reply(req)));
        let handle = NetClock::spawn(first.addr.to_string(), INTERVAL);
        assert_eq!(handle.clock.status().server, first.addr.to_string());
        assert!(
            until(Duration::from_secs(5), || {
                handle.clock.status().synced && first.hits() >= DEFAULT_SAMPLES
            }),
            "first sync did not finish: {:?}",
            handle.clock.status()
        );
        let settled = first.hits();
        std::thread::sleep(Duration::from_millis(250));
        assert_eq!(
            first.hits(),
            settled,
            "worker started another sync before the interval"
        );

        let started = Instant::now();
        handle.set_server(second.addr.to_string());
        assert_eq!(handle.clock.status().server, second.addr.to_string());
        assert!(
            until(Duration::from_secs(3), || second.hits() >= 1),
            "new server was not queried within 3 s of set_server (interval is {INTERVAL:?}); hits {}",
            second.hits()
        );
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "sync took {:?}, which is not an immediate wake from a {INTERVAL:?} interval",
            started.elapsed()
        );
        assert_eq!(handle.clock.status().server, second.addr.to_string());
    }

    #[test]
    fn an_idle_worker_sleeps_until_its_next_sync() {
        const INTERVAL: Duration = Duration::from_secs(3_600);
        let server = Mini::spawn(|req| Some(valid_reply(req)));
        let handle = NetClock::spawn(server.addr.to_string(), INTERVAL);
        assert!(
            until(Duration::from_secs(5), || {
                handle.clock.status().synced && server.hits() >= DEFAULT_SAMPLES
            }),
            "first sync did not finish: {:?}",
            handle.clock.status()
        );
        let hits = server.hits();
        let wakes = handle.clock.pause_wakes.load(Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(600));
        let woke = handle.clock.pause_wakes.load(Ordering::Relaxed) - wakes;
        // Nothing is due for an hour. A 50 ms poll would have woken 12 times;
        // one spurious wake-up is allowed.
        assert!(woke <= 1, "woke {woke} times in 600 ms with nothing due");
        assert_eq!(server.hits(), hits, "no sync before the interval");
    }

    #[test]
    fn stop_wakes_an_idle_worker_at_once() {
        let server = Mini::spawn(|req| Some(valid_reply(req)));
        let handle = NetClock::spawn(server.addr.to_string(), Duration::from_secs(3_600));
        assert!(
            until(Duration::from_secs(5), || handle.clock.status().synced),
            "first sync did not finish: {:?}",
            handle.clock.status()
        );
        // Let the worker reach its hour-long wait.
        std::thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        handle.join();
        assert!(handle.is_finished());
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "join took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn failed_server_keeps_the_last_offset_and_reports_the_error() {
        const INTERVAL: Duration = Duration::from_secs(60);
        let good = Mini::spawn(|req| Some(reply_ahead(req, 20)));
        let bad = Mini::spawn(|_| Some(vec![0u8; 48]));
        let handle = NetClock::spawn(good.addr.to_string(), INTERVAL);
        assert_eq!(handle.clock.status().server, good.addr.to_string());
        assert!(
            until(Duration::from_secs(5), || {
                let st = handle.clock.status();
                st.synced && good.hits() >= DEFAULT_SAMPLES && (st.offset_s - 10.0).abs() < 0.5
            }),
            "good sync did not settle: {:?}",
            handle.clock.status()
        );
        std::thread::sleep(Duration::from_millis(200));
        let kept = handle.clock.offset_s();
        assert!(
            (kept - 10.0).abs() < 0.5,
            "offset {kept} was not the mock's"
        );

        handle.set_server(bad.addr.to_string());
        assert_eq!(
            handle.clock.status().server,
            bad.addr.to_string(),
            "status kept the previous server name"
        );
        assert!(
            until(Duration::from_secs(5), || {
                handle.clock.status().error.is_some()
            }),
            "failure was not reported: {:?}",
            handle.clock.status()
        );
        let st = handle.clock.status();
        assert_eq!(st.server, bad.addr.to_string());
        assert!(st.synced);
        assert_eq!(st.offset_s, kept);
        assert_eq!(st.error.as_deref(), Some("unexpected mode 0"));

        let before = handle.clock.now();
        std::thread::sleep(Duration::from_millis(40));
        let after = handle.clock.now();
        assert!(
            after > before,
            "now froze at {before} instead of keeping the last offset"
        );
    }

    #[test]
    fn fallback_server_answers_when_primary_fails() {
        const INTERVAL: Duration = Duration::from_secs(60);
        let bad = Mini::spawn(|_| Some(vec![0u8; 48]));
        let backup = Mini::spawn(|req| Some(reply_ahead(req, 16)));
        let handle = NetClock::spawn_with_fallbacks(
            bad.addr.to_string(),
            [backup.addr.to_string()],
            INTERVAL,
        );
        assert!(
            until(Duration::from_secs(5), || {
                let st = handle.clock.status();
                st.synced && backup.hits() >= DEFAULT_SAMPLES && (st.offset_s - 8.0).abs() < 0.5
            }),
            "fallback sync did not settle: {:?}",
            handle.clock.status()
        );
        let st = handle.clock.status();
        assert!(st.synced);
        assert!(st.error.is_none());
        assert_eq!(st.server, bad.addr.to_string());
        assert!(bad.hits() >= 1);
    }

    #[test]
    fn fallback_server_is_not_queried_when_primary_succeeds() {
        const INTERVAL: Duration = Duration::from_secs(60);
        let primary = Mini::spawn(|req| Some(valid_reply(req)));
        let backup = Mini::spawn(|req| Some(valid_reply(req)));
        let handle = NetClock::spawn_with_fallbacks(
            primary.addr.to_string(),
            [backup.addr.to_string()],
            INTERVAL,
        );
        assert!(
            until(Duration::from_secs(5), || {
                handle.clock.status().synced && primary.hits() >= DEFAULT_SAMPLES
            }),
            "primary sync did not finish: {:?}",
            handle.clock.status()
        );
        assert_eq!(backup.hits(), 0);
    }
}
