//! A SeedLink v3 client on a background thread (std TCP, no async).
//!
//! [`spawn`] connects in multi-station mode (`STATION`/`SELECT`/`DATA`…
//! `END`), decodes each 512-byte miniSEED packet into a [`Trace`] and sends
//! [`SeedLinkEvent`]s over a channel. It keeps the link alive with
//! `INFO ID`, reconnects with exponential backoff after errors or silence,
//! resumes every station from the sequence number after the last packet
//! received (seeded from [`SeedLinkConfig::resume`], so a replacement client
//! continues where its predecessor stopped), and stops promptly on
//! [`SeedLinkHandle::stop`].

use crate::slinfo::{StationInfo, StreamInfo, parse_info_stations, parse_info_streams};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, unbounded};
use qn_core::{Epoch, Nslc, StationId, Trace};
use std::collections::HashMap;
use std::convert::Infallible;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// EarthScope's public real-time server (RingServer; speaks SeedLink 3.1 and 4).
pub const EARTHSCOPE_SEEDLINK: &str = "rtserve.earthscope.org:18000";
/// The former IRIS host. Retired: the name no longer resolves (NXDOMAIN,
/// checked 2026-11-07); kept for configurations that still mention it.
pub const IRIS_SEEDLINK: &str = "rtserve.iris.washington.edu:18000";
/// The default server.
pub const DEFAULT_SEEDLINK: &str = EARTHSCOPE_SEEDLINK;

/// Socket read timeout: how often the worker checks for stop/keepalive.
const POLL: Duration = Duration::from_millis(250);
const HEADER_LEN: usize = 8;
const RECORD_LEN: usize = 512;
const PACKET_LEN: usize = HEADER_LEN + RECORD_LEN;

/// SeedLink failures.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum SeedLinkError {
    /// Connection or socket failure.
    #[error("I/O error: {0}")]
    Io(String),
    /// Nothing arrived within the configured timeout.
    #[error("timed out")]
    Timeout,
    /// The server sent something that is not SeedLink.
    #[error("protocol error: {0}")]
    Protocol(String),
    /// The server refused a command.
    #[error("rejected by server: {0}")]
    Rejected(String),
    /// Malformed INFO XML.
    #[error("INFO XML error: {0}")]
    Xml(String),
    /// An INFO packet whose record cannot be decoded.
    #[error("miniSEED error: {0}")]
    Mseed(#[from] qn_mseed::MseedError),
}

/// Streams to request from one station.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamRequest {
    pub net: String,
    pub sta: String,
    /// SeedLink selectors `LLCCC` (`00BHZ`, `??HHZ`, `--HHZ` for an empty
    /// location, `BH?`); empty = every stream of the station.
    pub selectors: Vec<String>,
}

impl StreamRequest {
    /// A request for `net`/`sta` with the given selectors.
    pub fn new(net: &str, sta: &str, selectors: &[&str]) -> Self {
        Self {
            net: net.trim().to_string(),
            sta: sta.trim().to_string(),
            selectors: selectors.iter().map(|s| s.trim().to_string()).collect(),
        }
    }

    /// A request for exactly one stream.
    pub fn from_nslc(n: &Nslc) -> Self {
        Self {
            net: n.net.clone(),
            sta: n.sta.clone(),
            selectors: vec![n.seedlink_selector()],
        }
    }

    fn station_id(&self) -> StationId {
        StationId::new(&self.net, &self.sta)
    }
}

/// Client settings.
#[derive(Clone, Debug, PartialEq)]
pub struct SeedLinkConfig {
    /// `host:port`.
    pub server: String,
    /// Stations and selectors to request.
    pub streams: Vec<StreamRequest>,
    /// Request data from this time (`TIME`) for stations without a known
    /// sequence number; `None` = from now.
    pub start_time: Option<Epoch>,
    /// The last packet sequence number already received per station (e.g. from
    /// [`SeedLinkHandle::sequences`] of a previous client): these stations resume
    /// with `DATA <seq + 1>` instead of `TIME`/`DATA`, so a new client continues
    /// exactly where an old one stopped. Stations not listed here use
    /// [`Self::start_time`].
    pub resume: HashMap<StationId, u32>,
    /// Send `INFO ID` after this long without incoming bytes (zero = never).
    pub keepalive: Duration,
    /// Reconnect after this long without incoming bytes.
    pub timeout: Duration,
    /// Limit for establishing the TCP connection.
    pub connect_timeout: Duration,
    /// First reconnect delay; doubles up to `reconnect_max`.
    pub reconnect_min: Duration,
    /// Longest reconnect delay.
    pub reconnect_max: Duration,
}

impl SeedLinkConfig {
    /// Defaults: keepalive 30 s, timeout 120 s, connect timeout 10 s,
    /// reconnect backoff 1 s → 60 s.
    pub fn new(server: &str, streams: Vec<StreamRequest>) -> Self {
        Self {
            server: server.trim().to_string(),
            streams,
            start_time: None,
            resume: HashMap::new(),
            keepalive: Duration::from_secs(30),
            timeout: Duration::from_secs(120),
            connect_timeout: Duration::from_secs(10),
            reconnect_min: Duration::from_secs(1),
            reconnect_max: Duration::from_secs(60),
        }
    }
}

impl Default for SeedLinkConfig {
    fn default() -> Self {
        Self::new(DEFAULT_SEEDLINK, Vec::new())
    }
}

/// What the client reports.
#[derive(Clone, Debug, PartialEq)]
pub enum SeedLinkEvent {
    /// Handshake done; data follows.
    Connected { server: String },
    /// One decoded data packet.
    Data(Trace),
    /// An established connection was lost; the client will reconnect.
    Disconnected { reason: String },
    /// A non-fatal problem: a rejected station/selector, a failed
    /// connection attempt, an undecodable packet.
    Error(String),
    /// The client stopped; no further events follow.
    Stopped,
}

/// Controls a running client. Dropping it stops the client (without waiting).
pub struct SeedLinkHandle {
    /// Events from the worker thread; disconnects after [`SeedLinkEvent::Stopped`].
    pub events: Receiver<SeedLinkEvent>,
    stop_flag: Arc<AtomicBool>,
    stop_tx: Sender<()>,
    seqs: Arc<Mutex<HashMap<StationId, u32>>>,
    thread: Option<JoinHandle<()>>,
}

impl SeedLinkHandle {
    /// Asks the worker to stop (idempotent, non-blocking). Within ~0.25 s it
    /// says `BYE`, closes the connection and emits [`SeedLinkEvent::Stopped`].
    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        let _ = self.stop_tx.try_send(());
    }

    /// Stops the client and waits for the worker thread to exit.
    pub fn join(mut self) {
        self.stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }

    /// Whether the worker thread has exited.
    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }

    /// The last packet sequence number received per station.
    pub fn sequences(&self) -> HashMap<StationId, u32> {
        self.seqs.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Drop for SeedLinkHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// An already-open SeedLink TCP connection in command mode (for example right
/// after `INFO STREAMS` finishes), ready to be reused directly for
/// `STATION`/`SELECT`/`DATA`/`END` without opening a second TCP connection.
pub struct SeedLinkConn {
    conn: Conn,
    hello_done: bool,
}

impl std::fmt::Debug for SeedLinkConn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SeedLinkConn")
            .field("hello_done", &self.hello_done)
            .finish()
    }
}

/// Starts a client on a new thread.
pub fn spawn(config: SeedLinkConfig) -> SeedLinkHandle {
    spawn_with_conn(config, None)
}

/// Starts a client on a new thread, optionally reusing an already-open
/// [`SeedLinkConn`] (e.g. from [`list_streams_keep_conn`]) for the first
/// session so discovery and streaming share one TCP connection.
pub fn spawn_with_conn(
    config: SeedLinkConfig,
    initial_conn: Option<SeedLinkConn>,
) -> SeedLinkHandle {
    let (ev_tx, ev_rx) = unbounded();
    let (stop_tx, stop_rx) = bounded(1);
    let stop_flag = Arc::new(AtomicBool::new(false));
    // Seeded with the caller's sequence numbers: the first session resumes from them.
    let seqs = Arc::new(Mutex::new(config.resume.clone()));
    let worker = Worker {
        cfg: config,
        events: ev_tx,
        stop: stop_flag.clone(),
        stop_rx,
        seqs: seqs.clone(),
    };
    let thread = std::thread::Builder::new()
        .name("seedlink".into())
        .spawn(move || worker.run(initial_conn))
        .ok();
    let handle = SeedLinkHandle {
        events: ev_rx,
        stop_flag,
        stop_tx,
        seqs,
        thread,
    };
    if handle.thread.is_none() {
        log::error!("cannot spawn the SeedLink thread");
    }
    handle
}

/// Why a session ended.
enum Halt {
    Stop,
    Fail(SeedLinkError),
}

impl From<SeedLinkError> for Halt {
    fn from(e: SeedLinkError) -> Self {
        Self::Fail(e)
    }
}

fn io_err(e: std::io::Error) -> SeedLinkError {
    SeedLinkError::Io(e.to_string())
}

/// What arrived in an 8-byte packet header.
#[derive(Debug, PartialEq)]
enum Kind {
    Data(u32),
    Info { more: bool },
}

/// A TCP connection with an input buffer.
struct Conn {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl Conn {
    fn connect(server: &str, timeout: Duration) -> Result<Self, SeedLinkError> {
        let addrs = server
            .to_socket_addrs()
            .map_err(|e| SeedLinkError::Io(format!("{server}: {e}")))?;
        let mut last = SeedLinkError::Io(format!("{server}: no address"));
        for a in addrs {
            match TcpStream::connect_timeout(&a, timeout.max(Duration::from_millis(1))) {
                Ok(stream) => {
                    stream.set_nodelay(true).map_err(io_err)?;
                    stream.set_read_timeout(Some(POLL)).map_err(io_err)?;
                    stream
                        .set_write_timeout(Some(timeout.max(POLL)))
                        .map_err(io_err)?;
                    return Ok(Self {
                        stream,
                        buf: Vec::new(),
                    });
                }
                Err(e) => last = SeedLinkError::Io(format!("{server}: {e}")),
            }
        }
        Err(last)
    }

    fn send(&mut self, cmd: &str) -> Result<(), SeedLinkError> {
        log::debug!("SeedLink > {cmd}");
        self.stream
            .write_all(format!("{cmd}\r\n").as_bytes())
            .map_err(io_err)
    }

    /// Reads what is available within one poll tick; 0 on a quiet tick.
    fn fill(&mut self) -> Result<usize, SeedLinkError> {
        let mut chunk = [0u8; 8192];
        match self.stream.read(&mut chunk) {
            Ok(0) => Err(SeedLinkError::Io("connection closed by server".into())),
            Ok(n) => {
                self.buf.extend_from_slice(&chunk[..n]);
                Ok(n)
            }
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                Ok(0)
            }
            Err(e) => Err(io_err(e)),
        }
    }

    fn take_line(&mut self) -> Option<String> {
        let i = self.buf.iter().position(|&b| b == b'\n')?;
        let line: Vec<u8> = self.buf.drain(..=i).collect();
        Some(
            String::from_utf8_lossy(&line)
                .trim_end_matches(['\r', '\n'])
                .to_string(),
        )
    }

    fn read_line(&mut self, deadline: Instant, stop: &AtomicBool) -> Result<String, Halt> {
        loop {
            if let Some(l) = self.take_line() {
                log::debug!("SeedLink < {l}");
                return Ok(l);
            }
            if stop.load(Ordering::SeqCst) {
                return Err(Halt::Stop);
            }
            if Instant::now() >= deadline {
                return Err(Halt::Fail(SeedLinkError::Timeout));
            }
            if self.buf.len() > 4096 {
                return Err(Halt::Fail(SeedLinkError::Protocol(
                    "over-long response line".into(),
                )));
            }
            self.fill()?;
        }
    }

    /// Takes one complete packet off the buffer, if there is one.
    fn next_packet(&mut self) -> Result<Option<(Kind, Vec<u8>)>, SeedLinkError> {
        let n = self.buf.len().min(HEADER_LEN);
        let head = &self.buf[..n];
        let bad = || {
            SeedLinkError::Protocol(format!(
                "bad packet header {:?}",
                String::from_utf8_lossy(&self.buf[..n])
            ))
        };
        if !(b"SL".starts_with(&head[..n.min(2)])) {
            return Err(bad());
        }
        if n < HEADER_LEN {
            return Ok(None);
        }
        let kind = if head.starts_with(b"SLINFO") {
            Kind::Info {
                more: head[7] == b'*',
            }
        } else if head[2..].iter().all(u8::is_ascii_hexdigit) {
            let txt = String::from_utf8_lossy(&head[2..]).into_owned();
            Kind::Data(u32::from_str_radix(&txt, 16).map_err(|_| bad())?)
        } else {
            return Err(bad());
        };
        if self.buf.len() < PACKET_LEN {
            return Ok(None);
        }
        let record = self.buf[HEADER_LEN..PACKET_LEN].to_vec();
        self.buf.drain(..PACKET_LEN);
        Ok(Some((kind, record)))
    }

    fn close(&mut self) {
        let _ = self.send("BYE");
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// `now + d`, saturating at a year ahead for absurdly long durations.
fn after(d: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(d)
        .unwrap_or_else(|| now + Duration::from_secs(365 * 86_400))
}

/// The command that starts data flow for one station.
fn data_command(last_seq: Option<u32>, start: Option<Epoch>) -> String {
    match (last_seq, start) {
        (Some(s), _) => format!("DATA {:06X}", s.wrapping_add(1) & 0xFF_FFFF),
        (None, Some(t)) => format!("TIME {}", qn_core::time::format(t, "%Y,%m,%d,%H,%M,%S")),
        (None, None) => "DATA".to_string(),
    }
}

/// Reads `OK` (true) or `ERROR…` (false).
fn reply_ok(conn: &mut Conn, deadline: Instant, stop: &AtomicBool) -> Result<bool, Halt> {
    let line = conn.read_line(deadline, stop)?;
    let l = line.trim();
    if l == "OK" {
        Ok(true)
    } else if l.starts_with("ERROR") {
        Ok(false)
    } else {
        Err(Halt::Fail(SeedLinkError::Protocol(format!(
            "unexpected reply {l:?}"
        ))))
    }
}

/// Adds upward pseudo-random jitter (`0%..=35%`) to `backoff`, clamped to
/// `[min, max]`, so concurrent or repeated reconnects do not hammer a
/// rate-limited SeedLink server in lockstep.
fn jittered_backoff(backoff: Duration, min: Duration, max: Duration) -> Duration {
    let lo = min;
    let hi = max.max(min);
    let base = backoff.clamp(lo, hi);
    if lo >= hi || base.is_zero() {
        return base;
    }
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0u64, |d| d.as_nanos() as u64);
    let mut x = nanos ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    let frac = (x & 0xFFFF) as f64 / 65535.0;
    let extra = base.mul_f64(0.35 * frac);
    base.saturating_add(extra).min(hi)
}

#[derive(Default)]
struct SessionState {
    connected: bool,
    got_data: bool,
}

struct Worker {
    cfg: SeedLinkConfig,
    events: Sender<SeedLinkEvent>,
    stop: Arc<AtomicBool>,
    stop_rx: Receiver<()>,
    seqs: Arc<Mutex<HashMap<StationId, u32>>>,
}

impl Worker {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn emit(&self, ev: SeedLinkEvent) {
        if self.events.send(ev).is_err() {
            // Nobody is listening any more.
            self.stop.store(true, Ordering::SeqCst);
        }
    }

    /// Sleeps for `d` unless stopped first; true when stopped.
    fn wait(&self, d: Duration) -> bool {
        if self.stopped() {
            return true;
        }
        match self.stop_rx.recv_timeout(d) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => true,
            Err(RecvTimeoutError::Timeout) => self.stopped(),
        }
    }

    fn last_seq(&self, id: &StationId) -> Option<u32> {
        self.seqs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .copied()
    }

    fn run(self, mut initial_conn: Option<SeedLinkConn>) {
        let mut backoff = self.cfg.reconnect_min;
        while !self.stopped() {
            let mut st = SessionState::default();
            let Err(halt) = self.session(&mut st, &mut initial_conn);
            let e = match halt {
                Halt::Stop => break,
                Halt::Fail(e) => e,
            };
            if st.connected {
                self.emit(SeedLinkEvent::Disconnected {
                    reason: e.to_string(),
                });
            } else {
                self.emit(SeedLinkEvent::Error(format!("{}: {e}", self.cfg.server)));
            }
            if st.got_data {
                backoff = self.cfg.reconnect_min;
            }
            let delay = jittered_backoff(backoff, self.cfg.reconnect_min, self.cfg.reconnect_max);
            log::info!(
                "SeedLink {}: {e}; reconnecting in {delay:?}",
                self.cfg.server
            );
            if self.wait(delay) {
                break;
            }
            backoff = backoff
                .saturating_mul(2)
                .min(self.cfg.reconnect_max)
                .max(self.cfg.reconnect_min);
        }
        self.emit(SeedLinkEvent::Stopped);
    }

    fn session(
        &self,
        st: &mut SessionState,
        initial_conn: &mut Option<SeedLinkConn>,
    ) -> Result<Infallible, Halt> {
        let cfg = &self.cfg;
        if let Some(mut pre) = initial_conn.take() {
            let result = self.converse(&mut pre.conn, st, !pre.hello_done);
            if matches!(result, Err(Halt::Stop)) {
                pre.conn.close();
                return result;
            }
            let _ = pre.conn.stream.shutdown(Shutdown::Both);
            if st.connected {
                return result;
            }
            // Some servers close the TCP socket after INFO STREAMS; transparently
            // fall through to a fresh connection on the first attempt.
            log::debug!(
                "SeedLink {}: reused INFO connection closed before END; opening fresh socket",
                cfg.server
            );
        }
        let mut conn = Conn::connect(&cfg.server, cfg.connect_timeout)?;
        let result = self.converse(&mut conn, st, true);
        if matches!(result, Err(Halt::Stop)) {
            conn.close();
        } else {
            let _ = conn.stream.shutdown(Shutdown::Both);
        }
        result
    }

    fn converse(
        &self,
        conn: &mut Conn,
        st: &mut SessionState,
        send_hello: bool,
    ) -> Result<Infallible, Halt> {
        let cfg = &self.cfg;
        let deadline = || after(cfg.timeout);
        if send_hello {
            conn.send("HELLO")?;
            let software = conn.read_line(deadline(), &self.stop)?;
            let organization = conn.read_line(deadline(), &self.stop)?;
            log::info!("SeedLink {}: {software} / {organization}", cfg.server);
        }

        let mut accepted = 0usize;
        for req in &cfg.streams {
            let id = req.station_id();
            conn.send(&format!("STATION {} {}", req.sta, req.net))?;
            if !reply_ok(conn, deadline(), &self.stop)? {
                self.emit(SeedLinkEvent::Error(format!(
                    "station {id} rejected by server"
                )));
                continue;
            }
            for sel in &req.selectors {
                conn.send(&format!("SELECT {sel}"))?;
                if !reply_ok(conn, deadline(), &self.stop)? {
                    self.emit(SeedLinkEvent::Error(format!(
                        "selector {sel} for {id} rejected by server"
                    )));
                }
            }
            let cmd = data_command(self.last_seq(&id), cfg.start_time);
            conn.send(&cmd)?;
            if !reply_ok(conn, deadline(), &self.stop)? {
                self.emit(SeedLinkEvent::Error(format!(
                    "{cmd} for {id} rejected by server"
                )));
                continue;
            }
            accepted += 1;
        }
        if accepted == 0 {
            return Err(Halt::Fail(SeedLinkError::Rejected(
                "no station accepted".into(),
            )));
        }
        conn.send("END")?;
        st.connected = true;
        self.emit(SeedLinkEvent::Connected {
            server: cfg.server.clone(),
        });

        let mut last_rx = Instant::now();
        let mut last_ka = Instant::now();
        loop {
            if self.stopped() {
                return Err(Halt::Stop);
            }
            let n = conn.fill()?;
            let now = Instant::now();
            if n > 0 {
                last_rx = now;
            }
            while let Some((kind, record)) = conn.next_packet()? {
                if let Kind::Data(seq) = kind {
                    self.packet(seq, &record, st);
                }
            }
            if now.duration_since(last_rx) >= cfg.timeout {
                return Err(Halt::Fail(SeedLinkError::Timeout));
            }
            if !cfg.keepalive.is_zero()
                && now.duration_since(last_rx) >= cfg.keepalive
                && now.duration_since(last_ka) >= cfg.keepalive
            {
                conn.send("INFO ID")?;
                last_ka = now;
            }
        }
    }

    fn packet(&self, seq: u32, record: &[u8], st: &mut SessionState) {
        match qn_mseed::decode(record) {
            Ok(rec) => {
                st.got_data = true;
                let id = rec.nslc.station_id();
                self.seqs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(id, seq);
                if let Some(t) = rec.to_trace() {
                    self.emit(SeedLinkEvent::Data(t));
                }
            }
            Err(e) => self.emit(SeedLinkEvent::Error(format!(
                "undecodable record in packet {seq:06X}: {e}"
            ))),
        }
    }
}

/// Runs `INFO <level>` and returns the concatenated XML text together with
/// the open connection (still in command mode when `keep_open` is `true`).
fn info_text_conn(
    server: &str,
    level: &str,
    timeout: Duration,
    stop: &AtomicBool,
    keep_open: bool,
) -> Result<(String, Option<SeedLinkConn>), SeedLinkError> {
    let deadline = after(timeout);
    let flat = |h: Halt| match h {
        Halt::Fail(e) => e,
        Halt::Stop => SeedLinkError::Io("stopped".into()),
    };
    let mut conn = Conn::connect(server, timeout)?;
    conn.send("HELLO")?;
    let software = conn.read_line(deadline, stop).map_err(flat)?;
    let organization = conn.read_line(deadline, stop).map_err(flat)?;
    log::info!("SeedLink {server}: {software} / {organization}");
    conn.send(&format!("INFO {level}"))?;
    let mut text = String::new();
    loop {
        if stop.load(Ordering::SeqCst) {
            conn.close();
            return Err(SeedLinkError::Io("stopped".into()));
        }
        if conn.buf.first() == Some(&b'E') {
            // A text reply such as `ERROR` instead of INFO packets.
            if let Some(line) = conn.take_line() {
                conn.close();
                return Err(SeedLinkError::Rejected(line));
            }
        } else if let Some((kind, record)) = conn.next_packet()? {
            if let Kind::Info { more } = kind {
                let rec = qn_mseed::decode(&record)?;
                if let Some(t) = rec.payload.as_text() {
                    text.push_str(t);
                }
                if !more {
                    break;
                }
            }
            continue;
        }
        if Instant::now() >= deadline {
            conn.close();
            return Err(SeedLinkError::Timeout);
        }
        conn.fill()?;
    }
    if keep_open {
        Ok((
            text,
            Some(SeedLinkConn {
                conn,
                hello_done: true,
            }),
        ))
    } else {
        conn.close();
        Ok((text, None))
    }
}

/// Lists the stations a server offers (`INFO STATIONS`). `timeout` bounds
/// the whole exchange.
pub fn list_stations(server: &str, timeout: Duration) -> Result<Vec<StationInfo>, SeedLinkError> {
    let never = AtomicBool::new(false);
    let (text, _) = info_text_conn(server, "STATIONS", timeout, &never, false)?;
    parse_info_stations(&text)
}

/// Lists every stream a server offers (`INFO STREAMS`; several MB from
/// large servers). `timeout` bounds the whole exchange.
pub fn list_streams(server: &str, timeout: Duration) -> Result<Vec<StreamInfo>, SeedLinkError> {
    let never = AtomicBool::new(false);
    let (text, _) = info_text_conn(server, "STREAMS", timeout, &never, false)?;
    parse_info_streams(&text)
}

/// Lists every stream a server offers (`INFO STREAMS`) and returns the open
/// [`SeedLinkConn`] in command mode so the caller can immediately pass it to
/// [`spawn_with_conn`] without opening a second TCP connection. Checks `stop`
/// between reads so stale discovery jobs abort promptly.
pub fn list_streams_keep_conn(
    server: &str,
    timeout: Duration,
    stop: &AtomicBool,
) -> Result<(Vec<StreamInfo>, SeedLinkConn), SeedLinkError> {
    let (text, conn) = info_text_conn(server, "STREAMS", timeout, stop, true)?;
    let streams = parse_info_streams(&text)?;
    let conn = conn.ok_or_else(|| SeedLinkError::Io("connection closed".into()))?;
    Ok((streams, conn))
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::time::from_ymdhms;

    #[test]
    fn data_commands() {
        assert_eq!(data_command(None, None), "DATA");
        assert_eq!(data_command(Some(0x00_0001), None), "DATA 000002");
        assert_eq!(data_command(Some(0xF2_B9B0), None), "DATA F2B9B1");
        assert_eq!(data_command(Some(0xFF_FFFF), None), "DATA 000000");
        let t = from_ymdhms(2024, 4, 2, 23, 58, 9.7);
        assert_eq!(data_command(None, Some(t)), "TIME 2024,04,02,23,58,09");
        assert_eq!(data_command(Some(5), Some(t)), "DATA 000006");
    }

    #[test]
    fn requests_and_config() {
        let r = StreamRequest::from_nslc(&Nslc::new("TW", "NACB", "", "BHZ"));
        assert_eq!(r.selectors, vec!["--BHZ"]);
        assert_eq!(r.station_id(), StationId::new("TW", "NACB"));
        let r = StreamRequest::new(" IU ", "ANMO", &["00BH?", " ??HHZ "]);
        assert_eq!((r.net.as_str(), r.selectors[1].as_str()), ("IU", "??HHZ"));
        let c = SeedLinkConfig::default();
        assert_eq!(c.server, "rtserve.earthscope.org:18000");
        assert_eq!(c.keepalive, Duration::from_secs(30));
        assert_eq!(c.timeout, Duration::from_secs(120));
        assert_eq!(
            (c.reconnect_min, c.reconnect_max),
            (Duration::from_secs(1), Duration::from_secs(60))
        );
    }

    fn conn_with(bytes: &[u8]) -> Conn {
        // A connected socket pair is not needed for buffer parsing; use a
        // loopback listener only to obtain a TcpStream.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        Conn {
            stream,
            buf: bytes.to_vec(),
        }
    }

    #[test]
    fn packet_framing() {
        let mut rec = vec![0u8; 512];
        rec[0] = 1;
        let mut bytes = b"SL00001A".to_vec();
        bytes.extend_from_slice(&rec);
        bytes.extend_from_slice(b"SLINFO *");
        bytes.extend_from_slice(&rec);
        bytes.extend_from_slice(b"SLINFO  ");
        bytes.extend_from_slice(&rec[..100]);
        let mut c = conn_with(&bytes);
        assert_eq!(
            c.next_packet().unwrap(),
            Some((Kind::Data(0x1A), rec.clone()))
        );
        assert_eq!(
            c.next_packet().unwrap(),
            Some((Kind::Info { more: true }, rec.clone()))
        );
        assert_eq!(c.next_packet().unwrap(), None, "incomplete packet waits");
        assert_eq!(c.buf.len(), 108);
        for bad in [&b"XL000001"[..], b"SLxyz123", b"S?", b"ERROR\r\n"] {
            let mut c = conn_with(bad);
            assert!(
                matches!(c.next_packet(), Err(SeedLinkError::Protocol(_))),
                "{bad:?}"
            );
        }
        assert_eq!(conn_with(b"S").next_packet().unwrap(), None);
        assert_eq!(conn_with(b"").next_packet().unwrap(), None);
        let mut c = conn_with(b"OK\r\nERROR\r\npartial");
        assert_eq!(c.take_line().as_deref(), Some("OK"));
        assert_eq!(c.take_line().as_deref(), Some("ERROR"));
        assert_eq!(c.take_line(), None);
    }

    #[test]
    fn reconnect_backoff_jitter_bounds() {
        let min = Duration::from_secs(1);
        let max = Duration::from_secs(60);
        let base = Duration::from_secs(4);
        let mut saw_distinct = false;
        let first = jittered_backoff(base, min, max);
        for _ in 0..32 {
            let d = jittered_backoff(base, min, max);
            assert!(d >= base && d <= base.mul_f64(1.36) && d <= max, "{d:?}");
            if d != first {
                saw_distinct = true;
            }
        }
        assert!(saw_distinct, "jitter should spread reconnect delays");
        assert_eq!(
            jittered_backoff(
                Duration::from_millis(500),
                Duration::from_millis(500),
                Duration::from_millis(500)
            ),
            Duration::from_millis(500)
        );
        assert_eq!(
            jittered_backoff(Duration::from_secs(60), min, max),
            Duration::from_secs(60)
        );
    }
}
