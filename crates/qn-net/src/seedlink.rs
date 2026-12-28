//! A SeedLink client on a background thread (std TCP, no async). It speaks
//! protocol 4.0 and falls back to 3.x where the server has no version 4.
//!
//! [`spawn`] requests its stations (`STATION`/`SELECT`/`DATA`… `END`),
//! decodes each miniSEED packet into a [`Trace`] and sends
//! [`SeedLinkEvent`]s over a channel. It keeps the link alive with
//! `INFO ID`, reconnects with exponential backoff after errors or silence,
//! resumes every station after the last packet received (see
//! [`ResumePoint`]; seeded from [`SeedLinkConfig::resume`], so a replacement
//! client continues where its predecessor stopped), and stops promptly on
//! [`SeedLinkHandle::stop`].
//!
//! The handshake takes three round trips however many stations there are:
//! `HELLO`; the protocol and what the server can do; every request at once,
//! with the replies matched to the commands in order. A v3 server gets the
//! requests at once when it knows `BATCH`, and one by one when it does not.
//! A server that hangs up on a command it does not know is asked in the next
//! older of these ways.

use crate::slinfo::{
    StationInfo, StreamInfo, info_error, info_lists, parse_info_stations, parse_info_streams,
};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, unbounded};
use qn_core::{Epoch, Nslc, StationId, Trace};
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// EarthScope's public real-time server (RingServer; speaks SeedLink 3.1 and 4).
pub const EARTHSCOPE_SEEDLINK: &str = "rtserve.earthscope.org:18000";
/// The default server.
pub const DEFAULT_SEEDLINK: &str = EARTHSCOPE_SEEDLINK;

/// Socket read timeout: how often the worker checks for stop/keepalive.
const POLL: Duration = Duration::from_millis(250);
/// Wait between two writes while the socket takes no more of the handshake.
const SEND_TICK: Duration = Duration::from_millis(5);
/// Bytes asked from the socket at once.
const READ_CHUNK: usize = 64 * 1024;
/// Longest text line a server may send.
const MAX_LINE: usize = 4096;

/// A v3 packet: `SL`, six characters, one 512-byte record.
const V3_HEADER_LEN: usize = 8;
const V3_PACKET_LEN: usize = V3_HEADER_LEN + 512;
/// The fixed part of a v4 header; the station ID and the payload follow.
const V4_HEADER_LEN: usize = 17;
/// Longest v4 payload accepted: one data record, one JSON document.
const MAX_RECORD: usize = 1 << 20;
const MAX_JSON: usize = 64 << 20;

/// A resume by time starts this long before the end of the last packet, for
/// streams that are behind it and packets that reach the server late.
const RESUME_MARGIN: f64 = 300.0;
/// Once a server has refused a command, wait at most this long for the reply
/// to the next one: some servers skip the commands of a refused station.
const REFUSED_WAIT: Duration = Duration::from_secs(10);
/// Connections in a row that may end with a refusal before the next one
/// waits.
const QUICK_RETRIES: usize = 2;
/// How long a server is asked in an older way before the best one gets
/// another chance: the handshakes may have failed for another reason.
const OLDER_WAY_TIME: Duration = Duration::from_secs(3600);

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
    /// Malformed INFO XML (v3).
    #[error("INFO XML error: {0}")]
    Xml(String),
    /// Malformed INFO JSON (v4).
    #[error("INFO JSON error: {0}")]
    Json(String),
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

/// The SeedLink protocol a connection speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    /// 3.x: 24-bit sequence numbers, 512-byte records.
    V3,
    /// 4.0: 64-bit sequence numbers, records of any length.
    V4,
}

/// The last packet received from a station, for a later session to resume
/// from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResumePoint {
    /// Its sequence number.
    pub seq: u64,
    /// The protocol that numbered it. The numbers of one protocol mean
    /// nothing in the other; there the station resumes by time.
    pub protocol: Protocol,
    /// Its start time.
    pub start: Epoch,
    /// The end of its data.
    pub end: Epoch,
}

/// Client settings.
#[derive(Clone, Debug, PartialEq)]
pub struct SeedLinkConfig {
    /// `host:port`.
    pub server: String,
    /// Stations and selectors to request.
    pub streams: Vec<StreamRequest>,
    /// Request data from this time for stations without a resume point;
    /// `None` = from now (also on a v4 server without time windows).
    pub start_time: Option<Epoch>,
    /// Where each station stopped (e.g. from [`SeedLinkHandle::sequences`] of
    /// a previous client): these stations continue there, so a new client
    /// goes on where an old one stopped. Stations not listed here use
    /// [`Self::start_time`].
    pub resume: HashMap<StationId, ResumePoint>,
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
    seqs: Arc<Mutex<HashMap<StationId, ResumePoint>>>,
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

    /// The last packet received from each station.
    pub fn sequences(&self) -> HashMap<StationId, ResumePoint> {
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
    link: Link,
}

impl std::fmt::Debug for SeedLinkConn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SeedLinkConn")
            .field("link", &self.link)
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
    // Seeded with the caller's resume points: the first session starts from them.
    let seqs = Arc::new(Mutex::new(config.resume.clone()));
    let worker = Worker {
        cfg: config,
        events: ev_tx,
        stop: stop_flag.clone(),
        stop_rx,
        seqs: seqs.clone(),
        refused: Refused::default(),
        way: Way::V4,
        older_until: Instant::now(),
        failed_way: None,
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
    /// Connect again at once, without what the server refused.
    Again,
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

/// What a packet carries.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// A miniSEED record and its sequence number.
    Data { seq: u64, protocol: Protocol },
    /// v3: one miniSEED text record of an INFO answer; `more` follow.
    Xml { more: bool },
    /// v4: a whole INFO answer, or why there is none.
    Json { error: bool },
    /// A format this client does not read.
    Other,
}

/// One packet, still in the connection's buffer.
#[derive(Debug, PartialEq)]
struct Packet<'a> {
    kind: Kind,
    payload: &'a [u8],
}

/// The ways to request the stations, best first. A server that hangs up on a
/// command it does not know is asked in the next one after two tries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Way {
    V4,
    /// v3, everything at once after `BATCH`.
    Batch,
    /// v3, one command at a time.
    Lines,
}

/// What the server speaks and can do, from its answers to the greeting.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Link {
    /// The best way that the server offers and that did not fail.
    way: Way,
    /// The best way of v3 that the server offers.
    v3: Option<Way>,
    /// v4: `DATA` takes a start time.
    time: bool,
    /// v4: the filter `:3` turns records into miniSEED 3.
    filter3: bool,
    /// The server is RingServer, which reads the time of `DATA` its own way
    /// and converts some records wrongly.
    ringserver: bool,
}

impl Link {
    /// What the first line of the `HELLO` answer says.
    fn from_hello(line: &str) -> Self {
        let has = |word: &str| line.split_whitespace().any(|w| w == word);
        let v4 = line.contains("SLPROTO:4.");
        let v3 = if line.starts_with("SeedLink v3.1") || has("SLPROTO:3.1") || has("BATCH") {
            Some(Way::Batch)
        } else if !v4 || line.contains("SLPROTO:3.") {
            Some(Way::Lines)
        } else {
            None
        };
        Self {
            way: v3.filter(|_| !v4).unwrap_or(Way::V4),
            v3,
            time: false,
            filter3: false,
            ringserver: line.to_ascii_lowercase().contains("ringserver"),
        }
    }

    /// Goes on in a way not better than `way`, unless the server speaks only
    /// v4.
    fn limit(&mut self, way: Way) {
        if let Some(v3) = self.v3
            && self.way < way
        {
            self.way = way.max(v3);
        }
    }

    fn protocol(&self) -> Protocol {
        match self.way {
            Way::V4 => Protocol::V4,
            Way::Batch | Way::Lines => Protocol::V3,
        }
    }
}

/// A TCP connection with an input buffer.
struct Conn {
    stream: TcpStream,
    /// Where the socket writes to.
    chunk: Vec<u8>,
    buf: Vec<u8>,
    /// Bytes at the start of `buf` that are used up.
    pos: usize,
}

impl Conn {
    fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            chunk: vec![0; READ_CHUNK],
            buf: Vec::new(),
            pos: 0,
        }
    }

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
                    return Ok(Self::new(stream));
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

    /// Reads what is available within the read timeout; 0 on a quiet tick.
    fn fill(&mut self) -> Result<usize, SeedLinkError> {
        // What is left is less than one packet, so this moves few bytes.
        self.buf.drain(..self.pos);
        self.pos = 0;
        match quiet(self.stream.read(&mut self.chunk))? {
            Some(0) => Err(SeedLinkError::Io("connection closed by server".into())),
            Some(n) => {
                self.buf.extend_from_slice(&self.chunk[..n]);
                Ok(n)
            }
            None => Ok(0),
        }
    }

    /// Writes as much of `out` as the socket takes without waiting.
    fn send_some(&mut self, out: &[u8]) -> Result<usize, SeedLinkError> {
        self.stream.set_nonblocking(true).map_err(io_err)?;
        let sent = self.stream.write(out);
        self.stream.set_nonblocking(false).map_err(io_err)?;
        Ok(quiet(sent)?.unwrap_or(0))
    }

    /// Takes one text line off the buffer, if it is complete.
    fn take_line(&mut self) -> Result<Option<String>, SeedLinkError> {
        let rest = &self.buf[self.pos..];
        let Some(i) = rest.iter().position(|&b| b == b'\n') else {
            if rest.len() > MAX_LINE {
                return Err(SeedLinkError::Protocol("over-long response line".into()));
            }
            return Ok(None);
        };
        let line = String::from_utf8_lossy(&rest[..i])
            .trim_end_matches('\r')
            .to_string();
        self.pos += i + 1;
        log::debug!("SeedLink < {line}");
        Ok(Some(line))
    }

    fn read_line(&mut self, deadline: Instant, stop: &AtomicBool) -> Result<String, Halt> {
        loop {
            if let Some(l) = self.take_line()? {
                return Ok(l);
            }
            self.wait(deadline, stop)?;
        }
    }

    /// Reads once, unless the client is stopped or `deadline` has passed.
    fn wait(&mut self, deadline: Instant, stop: &AtomicBool) -> Result<(), Halt> {
        if stop.load(Ordering::SeqCst) {
            return Err(Halt::Stop);
        }
        if Instant::now() >= deadline {
            return Err(Halt::Fail(SeedLinkError::Timeout));
        }
        self.fill()?;
        Ok(())
    }

    /// Sends `HELLO` and reads what the server offers.
    fn hello(&mut self, server: &str, deadline: Instant, stop: &AtomicBool) -> Result<Link, Halt> {
        self.send("HELLO")?;
        let software = self.read_line(deadline, stop)?;
        let organization = self.read_line(deadline, stop)?;
        log::info!("SeedLink {server}: {software} / {organization}");
        Ok(Link::from_hello(&software))
    }

    /// Switches to protocol 4 if that is the way to go, and asks in the same
    /// message what the server can do. A server that refuses the switch stays
    /// in v3 on the same connection. `deadline()` bounds each answer.
    fn switch(
        &mut self,
        server: &str,
        link: &mut Link,
        deadline: impl Fn() -> Instant,
        stop: &AtomicBool,
    ) -> Result<(), Halt> {
        if link.way != Way::V4 {
            return Ok(());
        }
        self.send(concat!(
            "SLPROTO 4.0\r\n",
            "USERAGENT QuakeNeko/",
            env!("CARGO_PKG_VERSION"),
            "\r\nINFO CAPABILITIES\r\nINFO FORMATS"
        ))?;
        let accepted = self.read_line(deadline(), stop)?.trim() == "OK";
        // The answer to USERAGENT changes nothing.
        self.read_line(deadline(), stop)?;
        // A server may refuse to tell; then it can do nothing special.
        let mut ask = || match self.info_answer(deadline(), stop) {
            Err(Halt::Fail(SeedLinkError::Rejected(_))) => Ok(String::new()),
            answer => answer,
        };
        let capabilities = ask()?;
        let formats = ask()?;
        if accepted {
            link.time = info_lists(&capabilities, "capability", "TIME");
            // RingServer converts with `msr3_repack_mseed3` of libmseed, which
            // (3.5.3) copies the samples without swapping their bytes: those
            // of big-endian INT16, INT32, FLOAT32 and FLOAT64 records come
            // out wrong, and nothing in the record shows it. Steim is right.
            link.filter3 = !link.ringserver && info_lists(&formats, "filter", "3");
        } else {
            log::info!("SeedLink {server}: SLPROTO 4.0 refused, using SeedLink 3");
            link.v3 = link.v3.or(Some(Way::Lines));
            link.limit(Way::Batch);
        }
        Ok(())
    }

    /// Sends `out` while reading the `count` replies that answer it, so that
    /// client and server never wait for each other with full buffers. Adds
    /// each reply, `OK` or not, to `replies`, which also has those that came
    /// before a failure. Gives up after `timeout` without any progress.
    fn exchange(
        &mut self,
        mut out: &[u8],
        count: usize,
        replies: &mut Vec<bool>,
        timeout: Duration,
        stop: &AtomicBool,
    ) -> Result<(), Halt> {
        let mut deadline = after(timeout);
        // On a socket that the server has reset macOS fails here; the next
        // write or read says so too, after what is still there to read.
        let _ = self.stream.set_read_timeout(Some(SEND_TICK));
        loop {
            if !out.is_empty() {
                let sent = match self.send_some(out) {
                    Ok(sent) => sent,
                    Err(e) => {
                        // The server hung up. It may have said why.
                        while self.fill().is_ok_and(|n| n > 0) {}
                        self.take_replies(count, replies)?;
                        return Err(e.into());
                    }
                };
                out = &out[sent..];
                if sent > 0 {
                    deadline = after(timeout);
                }
                if out.is_empty() {
                    let _ = self.stream.set_read_timeout(Some(POLL));
                }
            }
            if self.take_replies(count, replies)? {
                deadline = after(if replies.contains(&false) {
                    timeout.min(REFUSED_WAIT)
                } else {
                    timeout
                });
            }
            if out.is_empty() && replies.len() == count {
                return Ok(());
            }
            // While the socket is full the server may wait for its replies
            // to be read before it reads on.
            self.wait(deadline, stop)?;
        }
    }

    /// Takes the complete v4 replies off the buffer, up to `count` in all;
    /// true when there were any.
    fn take_replies(
        &mut self,
        count: usize,
        replies: &mut Vec<bool>,
    ) -> Result<bool, SeedLinkError> {
        let before = replies.len();
        while replies.len() < count {
            if self.buf[self.pos..].starts_with(b"SE") {
                return Err(SeedLinkError::Protocol(
                    "a packet instead of a reply".into(),
                ));
            }
            let Some(line) = self.take_line()? else {
                break;
            };
            replies.push(is_ok(&line)?);
        }
        Ok(replies.len() > before)
    }

    /// Reads the whole answer to one `INFO`: XML from v3, JSON from v4.
    fn info_answer(&mut self, deadline: Instant, stop: &AtomicBool) -> Result<String, Halt> {
        let mut text = String::new();
        loop {
            let Some(packet) = self.next_packet()? else {
                self.wait(deadline, stop)?;
                continue;
            };
            match packet.kind {
                Kind::Xml { more } => {
                    let rec = qn_mseed::decode(packet.payload).map_err(SeedLinkError::from)?;
                    text.push_str(rec.payload.as_text().unwrap_or_default());
                    if !more {
                        return Ok(text);
                    }
                }
                Kind::Json { error } => {
                    let json = String::from_utf8_lossy(packet.payload);
                    return if error {
                        Err(SeedLinkError::Rejected(info_error(&json)).into())
                    } else {
                        Ok(json.into_owned())
                    };
                }
                Kind::Data { .. } | Kind::Other => {}
            }
        }
    }

    /// Takes one complete packet of either protocol off the buffer, if there
    /// is one. The text a server may send between packets, `ERROR…` and
    /// `END`, is an error.
    fn next_packet(&mut self) -> Result<Option<Packet<'_>>, SeedLinkError> {
        let head = &self.buf[self.pos..];
        let bad = || {
            SeedLinkError::Protocol(format!(
                "bad packet header {:?}",
                String::from_utf8_lossy(&head[..head.len().min(V3_HEADER_LEN)])
            ))
        };
        let (kind, start, end) = match head {
            [] | [b'S'] => return Ok(None),
            [b'S', b'E', ..] => {
                let Some((fixed, _)) = head.split_first_chunk::<V4_HEADER_LEN>() else {
                    return Ok(None);
                };
                let [_, _, format, subformat, l0, l1, l2, l3, seq @ .., id_len] = *fixed;
                let kind = match (format, subformat) {
                    (b'2' | b'3', _) => Kind::Data {
                        seq: u64::from_le_bytes(seq),
                        protocol: Protocol::V4,
                    },
                    (b'J', _) => Kind::Json {
                        error: subformat == b'E',
                    },
                    (b'0'..=b'9' | b'A'..=b'Z', _) => Kind::Other,
                    _ => return Err(bad()),
                };
                let len = u32::from_le_bytes([l0, l1, l2, l3]) as usize;
                let limit = if format == b'J' { MAX_JSON } else { MAX_RECORD };
                if len > limit {
                    return Err(SeedLinkError::Protocol(format!("packet of {len} bytes")));
                }
                let start = V4_HEADER_LEN + usize::from(id_len);
                (kind, start, start + len)
            }
            [b'S', b'L', ..] => {
                let Some(number) = head.get(2..V3_HEADER_LEN) else {
                    return Ok(None);
                };
                let kind = if number.starts_with(b"INFO") {
                    Kind::Xml {
                        more: number[5] == b'*',
                    }
                } else if number.iter().all(u8::is_ascii_hexdigit) {
                    let hex = String::from_utf8_lossy(number);
                    Kind::Data {
                        seq: u64::from_str_radix(&hex, 16).map_err(|_| bad())?,
                        protocol: Protocol::V3,
                    }
                } else {
                    return Err(bad());
                };
                (kind, V3_HEADER_LEN, V3_PACKET_LEN)
            }
            [b'E', b'N', b'D', ..] => {
                return Err(SeedLinkError::Io("the server ended the data".into()));
            }
            [b'E', ..] => {
                return match self.take_line()? {
                    Some(line) => Err(SeedLinkError::Rejected(line)),
                    None => Ok(None),
                };
            }
            _ => return Err(bad()),
        };
        if head.len() < end {
            return Ok(None);
        }
        let payload = &self.buf[self.pos + start..self.pos + end];
        self.pos += end;
        Ok(Some(Packet { kind, payload }))
    }

    /// Says goodbye if the socket takes it at once, and closes.
    fn close(&mut self) {
        let _ = self.send_some(b"BYE\r\n");
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// The result of a socket call, `None` when it only had to wait.
fn quiet(r: std::io::Result<usize>) -> Result<Option<usize>, SeedLinkError> {
    match r {
        Ok(n) => Ok(Some(n)),
        Err(e)
            if matches!(
                e.kind(),
                ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(io_err(e)),
    }
}

/// `now + d`, saturating at a year ahead for absurdly long durations.
fn after(d: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(d)
        .unwrap_or_else(|| now + Duration::from_secs(365 * 86_400))
}

/// The commands that can start the data flow of one station, best first; the
/// next one is for a server that refuses the one before. After the last
/// packet where the server knows its number, from the time of the packet
/// where the number is of the other protocol, else from `start` or from now.
fn data_commands(
    link: Link,
    last: Option<ResumePoint>,
    start: Option<Epoch>,
    now: Epoch,
) -> Vec<String> {
    let v4 = link.way == Way::V4;
    let mut out = Vec::new();
    if let Some(p) = last.filter(|p| p.protocol == link.protocol()) {
        let next = p.seq.saturating_add(1);
        if !v4 {
            out.push(format!("DATA {:06X}", next & 0xFF_FFFF));
        } else {
            if link.time && link.ringserver {
                // RingServer does not filter by this time. It compares it, in
                // whole seconds, with the start of packet `seq`, to see that
                // the number still means the same packet. If it does for no
                // station (the ring is new), it starts from this time.
                let start = qn_core::time::format(p.start.floor(), "%Y-%m-%dT%H:%M:%SZ");
                out.push(format!("DATA {next} {start}"));
            }
            // Other servers never send anything older than a time given
            // here: a clock that ran ahead would silence the station, and
            // late packets would be lost. Without a time, a server that
            // restarted may send all it has again; the engine's store drops
            // what it already holds.
            out.push(format!("DATA {next}"));
        }
    } else if let Some(t) = last.map(|p| p.end.min(now) - RESUME_MARGIN).or(start) {
        if !v4 {
            let t = qn_core::time::format(t, "%Y,%m,%d,%H,%M,%S");
            out.push(format!("TIME {t}"));
        } else if link.time {
            out.push(format!("DATA ALL {}", qn_core::time::format_iso(t)));
        }
    }
    out.push("DATA".into());
    out
}

/// Whether every server knows this form of selector: `CCC` or `LLCCC`.
fn is_plain(selector: &str) -> bool {
    matches!(selector.len(), 3 | 5)
        && selector
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'?' || b == b'-')
}

/// The v4 stream pattern of a v3 selector `LLCCC` or `CCC`: `00BHZ` →
/// `00_B_H_Z`, `--BHZ` (empty location) → `_B_H_Z`, `??BHZ` and `BHZ` (any
/// location, also the empty one) → `*_B_H_Z`. Longer channel codes keep
/// their underscores (`00BB_H_Z` → `00_BB_H_Z`), and shorter ones have an
/// empty last code (`00BZ` → `00_B_Z_`).
fn stream_pattern(selector: &str) -> String {
    let at = match selector.char_indices().nth(2) {
        Some((at, _)) if selector.chars().count() > 3 => at,
        _ => 0,
    };
    let (location, channel) = selector.split_at(at);
    let location = match location {
        "" | "??" => "*",
        "--" => "",
        l => l,
    };
    if channel.contains('_') {
        return format!("{location}_{channel}");
    }
    let mut out = location.to_string();
    for c in channel.chars() {
        out.push('_');
        out.push(c);
    }
    if channel.chars().count() == 2 {
        out.push('_');
    }
    out
}

/// Reads a reply: `OK` (true) or `ERROR…` (false).
fn is_ok(line: &str) -> Result<bool, SeedLinkError> {
    let l = line.trim();
    if l == "OK" {
        Ok(true)
    } else if l.starts_with("ERROR") {
        Ok(false)
    } else {
        Err(SeedLinkError::Protocol(format!("unexpected reply {l:?}")))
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
    /// The way being tried, once the server has answered `HELLO` and if it
    /// speaks v3, which has more than one.
    way: Option<Way>,
    connected: bool,
    got_data: bool,
}

/// One line of the subscription and what its refusal means.
struct Command {
    text: String,
    /// Index into [`SeedLinkConfig::streams`].
    station: usize,
    step: Step,
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Station,
    /// The selector with this index.
    Select(usize),
    /// `more`: there is another command to try when this one is refused.
    Data {
        more: bool,
    },
}

/// What the server refused, for the next attempt to leave out.
#[derive(Default)]
struct Refused {
    /// Selectors, as (station, selector), with the filter `:3`; kept for as
    /// long as the client runs.
    filters: HashSet<(usize, usize)>,
    /// Stations, and selectors without the filter; kept until a session
    /// fails.
    stations: HashSet<usize>,
    selectors: HashSet<(usize, usize)>,
    /// How many of its [`data_commands`] were refused for a station.
    data: HashMap<usize, usize>,
}

/// The replies of one handshake so far.
#[derive(Default)]
struct Tally {
    /// Stations that will send data.
    accepted: usize,
    /// The server would send something that was not asked for, or ignore
    /// something that was: connect again.
    again: bool,
    /// Whether the server took the current station, and its selectors
    /// asked and taken.
    station: bool,
    asked: usize,
    taken: usize,
}

struct Worker {
    cfg: SeedLinkConfig,
    events: Sender<SeedLinkEvent>,
    stop: Arc<AtomicBool>,
    stop_rx: Receiver<()>,
    seqs: Arc<Mutex<HashMap<StationId, ResumePoint>>>,
    refused: Refused,
    /// The best way still tried, and until when if it is an older one.
    way: Way,
    older_until: Instant,
    /// The way in which the last handshake failed.
    failed_way: Option<Way>,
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

    fn run(mut self, mut initial_conn: Option<SeedLinkConn>) {
        let mut backoff = self.cfg.reconnect_min;
        let mut refusals = 0;
        while !self.stopped() {
            let mut st = SessionState::default();
            let Err(halt) = self.session(&mut st, &mut initial_conn);
            let reason = match halt {
                Halt::Stop => break,
                Halt::Again => {
                    self.failed_way = None;
                    refusals += 1;
                    if refusals <= QUICK_RETRIES {
                        continue;
                    }
                    "the server refused a request".to_string()
                }
                Halt::Fail(e) => {
                    refusals = 0;
                    self.failed(&st, &e);
                    e.to_string()
                }
            };
            if st.got_data {
                backoff = self.cfg.reconnect_min;
            }
            let delay = jittered_backoff(backoff, self.cfg.reconnect_min, self.cfg.reconnect_max);
            log::info!(
                "SeedLink {}: {reason}; reconnecting in {delay:?}",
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

    /// Reports a session that failed, and decides how to try again.
    fn failed(&mut self, st: &SessionState, e: &SeedLinkError) {
        // The server may take them next time.
        self.refused.stations.clear();
        self.refused.selectors.clear();
        self.refused.data.clear();
        if st.connected {
            self.failed_way = None;
            return self.emit(SeedLinkEvent::Disconnected {
                reason: e.to_string(),
            });
        }
        self.emit(SeedLinkEvent::Error(format!("{}: {e}", self.cfg.server)));
        // A refusal is an answer: the way works.
        let way = st
            .way
            .filter(|way| *way < Way::Lines && !matches!(e, SeedLinkError::Rejected(_)));
        if way.is_some() && way == self.failed_way {
            self.way = if way == Some(Way::V4) {
                Way::Batch
            } else {
                Way::Lines
            };
            self.older_until = after(OLDER_WAY_TIME);
            log::info!(
                "SeedLink {}: the handshake failed twice, trying an older way",
                self.cfg.server
            );
        }
        self.failed_way = way;
    }

    fn session(
        &mut self,
        st: &mut SessionState,
        initial_conn: &mut Option<SeedLinkConn>,
    ) -> Result<Infallible, Halt> {
        if let Some(mut pre) = initial_conn.take() {
            let result = self.converse(&mut pre.conn, st, Some(pre.link));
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
                self.cfg.server
            );
        }
        let mut conn = Conn::connect(&self.cfg.server, self.cfg.connect_timeout)?;
        let result = self.converse(&mut conn, st, None);
        if matches!(result, Err(Halt::Stop)) {
            conn.close();
        } else {
            let _ = conn.stream.shutdown(Shutdown::Both);
        }
        result
    }

    /// The commands that request every station not refused yet.
    fn commands(&self, link: Link) -> Vec<Command> {
        let v4 = link.way == Way::V4;
        let now = qn_core::time::now();
        let seqs = self.seqs.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::new();
        for (station, req) in self.cfg.streams.iter().enumerate() {
            let selectors: Vec<(usize, &String)> = req
                .selectors
                .iter()
                .enumerate()
                .filter(|(k, _)| !self.refused.selectors.contains(&(station, *k)))
                .collect();
            // Without any selector the server would send every stream.
            if self.refused.stations.contains(&station)
                || (selectors.is_empty() && !req.selectors.is_empty())
            {
                continue;
            }
            let mut push = |step, text| {
                out.push(Command {
                    text,
                    station,
                    step,
                })
            };
            push(
                Step::Station,
                if v4 {
                    format!("STATION {}_{}", req.net, req.sta)
                } else {
                    format!("STATION {} {}", req.sta, req.net)
                },
            );
            for (k, sel) in selectors {
                push(
                    Step::Select(k),
                    if self.filtered(link, station, k) {
                        format!("SELECT {}:3", stream_pattern(sel))
                    } else if v4 {
                        format!("SELECT {}", stream_pattern(sel))
                    } else {
                        format!("SELECT {sel}")
                    },
                );
            }
            if req.selectors.is_empty() && self.filtered(link, station, 0) {
                push(Step::Select(0), "SELECT *:3".into());
            }
            let last = seqs.get(&req.station_id()).copied();
            let mut data = data_commands(link, last, self.cfg.start_time, now);
            let refused = self.refused.data.get(&station).copied().unwrap_or(0);
            let k = refused.min(data.len() - 1);
            let more = k + 1 < data.len();
            push(Step::Data { more }, data.swap_remove(k));
        }
        out
    }

    /// Whether to ask for this selector's streams in miniSEED 3, which makes
    /// packets of small records much shorter.
    fn filtered(&self, link: Link, station: usize, selector: usize) -> bool {
        link.filter3 && !self.refused.filters.contains(&(station, selector))
    }

    /// Notes the reply to `command`, and reports a refusal.
    fn answered(&mut self, command: &Command, ok: bool, link: Link, tally: &mut Tally) {
        let req = &self.cfg.streams[command.station];
        let id = req.station_id();
        let refusal = match command.step {
            Step::Station => {
                tally.station = ok;
                (tally.asked, tally.taken) = (0, 0);
                if ok {
                    return;
                }
                self.refused.stations.insert(command.station);
                // In v4 its SELECT and DATA are sent already, and RingServer
                // takes them for all stations.
                tally.again |= link.way == Way::V4;
                format!("station {id}")
            }
            _ if !tally.station => return,
            Step::Select(k) => {
                tally.asked += 1;
                if ok {
                    tally.taken += 1;
                    return;
                }
                if self.filtered(link, command.station, k) {
                    // Perhaps only the filter: ask again without it.
                    self.refused.filters.insert((command.station, k));
                    tally.again = true;
                    return;
                }
                self.refused.selectors.insert((command.station, k));
                format!("selector {} for {id}", req.selectors[k])
            }
            Step::Data { more } => {
                if tally.asked > 0 && tally.taken == 0 {
                    // The server would now send every stream.
                    tally.again = true;
                    return;
                }
                if ok {
                    tally.accepted += 1;
                    return;
                }
                if more {
                    log::info!(
                        "SeedLink {}: refused {} for {id}",
                        self.cfg.server,
                        command.text
                    );
                    *self.refused.data.entry(command.station).or_default() += 1;
                    tally.again = true;
                    return;
                }
                self.refused.stations.insert(command.station);
                format!("{} for {id}", command.text)
            }
        };
        self.emit(SeedLinkEvent::Error(format!(
            "{refusal} rejected by server"
        )));
    }

    /// Requests the stations and starts the data flow.
    fn subscribe(&mut self, conn: &mut Conn, mut link: Link) -> Result<(), Halt> {
        let none = || SeedLinkError::Rejected("no station accepted".into());
        let timeout = self.cfg.timeout;
        let stop = self.stop.clone();
        // In BATCH mode nobody hears that a selector was refused, and the
        // station would send every stream.
        let mut selectors = self.cfg.streams.iter().flat_map(|r| &r.selectors);
        if link.way == Way::Batch && !selectors.all(|s| is_plain(s)) {
            link.way = Way::Lines;
        }
        let commands = self.commands(link);
        if commands.is_empty() {
            return Err(none().into());
        }
        let v4 = link.way == Way::V4;
        let batch = link.way == Way::Batch && {
            conn.send("BATCH")?;
            conn.read_line(after(timeout), &stop)?.trim() == "OK"
        };
        let mut tally = Tally::default();
        if v4 || batch {
            let mut all = String::new();
            for c in &commands {
                log::debug!("SeedLink > {}", c.text);
                all += &c.text;
                all += "\r\n";
            }
            all += "END\r\n";
            let mut replies = Vec::new();
            if batch {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| {
                    log::info!(
                        "SeedLink {}: in BATCH mode the server does not say which requests it refuses",
                        self.cfg.server
                    );
                });
                return conn.exchange(all.as_bytes(), 0, &mut replies, timeout, &stop);
            }
            let end = conn.exchange(all.as_bytes(), commands.len(), &mut replies, timeout, &stop);
            if let Err(halt) = end {
                // After a refusal some servers skip commands without a reply,
                // hang up, or (RingServer) start the data at the DATA of the
                // refused station. Then only the replies up to the first
                // refusal surely belong to their commands.
                let refusal = replies.iter().position(|ok| !ok);
                let (Halt::Fail(_), Some(refusal)) = (&halt, refusal) else {
                    return Err(halt);
                };
                replies.truncate(refusal + 1);
                tally.again = true;
            }
            for (command, ok) in commands.iter().zip(replies) {
                self.answered(command, ok, link, &mut tally);
            }
        } else {
            for c in &commands {
                if c.step != Step::Station && !tally.station {
                    continue;
                }
                conn.send(&c.text)?;
                let ok = is_ok(&conn.read_line(after(timeout), &stop)?)?;
                self.answered(c, ok, link, &mut tally);
            }
        }
        if tally.again && !self.commands(link).is_empty() {
            log::info!(
                "SeedLink {}: connecting again without what the server refused",
                self.cfg.server
            );
            return Err(Halt::Again);
        }
        if tally.accepted == 0 {
            return Err(none().into());
        }
        if !v4 {
            conn.send("END")?;
        }
        Ok(())
    }

    fn converse(
        &mut self,
        conn: &mut Conn,
        st: &mut SessionState,
        link: Option<Link>,
    ) -> Result<Infallible, Halt> {
        let timeout = self.cfg.timeout;
        let keepalive = self.cfg.keepalive;
        let link = match link {
            Some(link) => link,
            None => {
                if self.way != Way::V4 && Instant::now() >= self.older_until {
                    self.way = Way::V4;
                }
                let mut link = conn.hello(&self.cfg.server, after(timeout), &self.stop)?;
                link.limit(self.way);
                st.way = link.v3.and(Some(link.way));
                conn.switch(&self.cfg.server, &mut link, || after(timeout), &self.stop)?;
                st.way = link.v3.and(Some(link.way));
                link
            }
        };
        self.subscribe(conn, link)?;
        st.connected = true;
        self.emit(SeedLinkEvent::Connected {
            server: self.cfg.server.clone(),
        });

        let mut last_rx = Instant::now();
        let mut last_ka = Instant::now();
        loop {
            while let Some(packet) = conn.next_packet()? {
                if let Kind::Data { seq, protocol } = packet.kind {
                    self.packet(protocol, seq, packet.payload, st);
                }
            }
            if self.stopped() {
                return Err(Halt::Stop);
            }
            let n = conn.fill()?;
            let now = Instant::now();
            if n > 0 {
                last_rx = now;
                continue;
            }
            if now.duration_since(last_rx) >= timeout {
                return Err(Halt::Fail(SeedLinkError::Timeout));
            }
            if !keepalive.is_zero()
                && now.duration_since(last_rx) >= keepalive
                && now.duration_since(last_ka) >= keepalive
            {
                conn.send("INFO ID")?;
                last_ka = now;
            }
        }
    }

    fn packet(&mut self, protocol: Protocol, seq: u64, record: &[u8], st: &mut SessionState) {
        let rec = match qn_mseed::decode(record) {
            Ok(rec) => rec,
            Err(e) => {
                let number = match protocol {
                    Protocol::V3 => format!("{seq:06X}"),
                    Protocol::V4 => seq.to_string(),
                };
                return self.emit(SeedLinkEvent::Error(format!(
                    "undecodable record in packet {number}: {e}"
                )));
            }
        };
        st.got_data = true;
        let trace = rec.to_trace();
        let point = ResumePoint {
            seq,
            protocol,
            start: rec.start,
            end: trace.as_ref().map_or(rec.start, Trace::end_exclusive),
        };
        self.seqs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(rec.nslc.station_id(), point);
        if let Some(t) = trace {
            self.emit(SeedLinkEvent::Data(t));
        }
    }
}

/// Runs `INFO <level>` and returns the answer (XML or JSON) together with
/// the open connection, still in command mode.
fn info(
    server: &str,
    level: &str,
    timeout: Duration,
    stop: &AtomicBool,
) -> Result<(String, SeedLinkConn), SeedLinkError> {
    let deadline = after(timeout);
    let mut limit = Way::V4;
    loop {
        let mut conn = Conn::connect(server, timeout)?;
        let mut way = None;
        let mut ask = || -> Result<_, Halt> {
            let mut link = conn.hello(server, deadline, stop)?;
            link.limit(limit);
            way = Some(link.way);
            conn.switch(server, &mut link, || deadline, stop)?;
            conn.send(&format!("INFO {level}"))?;
            Ok((conn.info_answer(deadline, stop)?, link))
        };
        let halt = match ask() {
            Ok((text, link)) => return Ok((text, SeedLinkConn { conn, link })),
            Err(halt) => halt,
        };
        conn.close();
        match halt {
            // Perhaps it hung up on a command of protocol 4. One that speaks
            // nothing else is asked the same once more.
            Halt::Fail(SeedLinkError::Io(_)) if way == Some(Way::V4) && limit == Way::V4 => {
                limit = Way::Batch;
            }
            Halt::Fail(e) => return Err(e),
            Halt::Stop | Halt::Again => return Err(SeedLinkError::Io("stopped".into())),
        }
    }
}

/// Lists the stations a server offers (`INFO STATIONS`). `timeout` bounds
/// the whole exchange.
pub fn list_stations(server: &str, timeout: Duration) -> Result<Vec<StationInfo>, SeedLinkError> {
    let (text, mut open) = info(server, "STATIONS", timeout, &AtomicBool::new(false))?;
    open.conn.close();
    parse_info_stations(&text)
}

/// Lists every stream a server offers (`INFO STREAMS`; several MB from
/// large servers). `timeout` bounds the whole exchange.
pub fn list_streams(server: &str, timeout: Duration) -> Result<Vec<StreamInfo>, SeedLinkError> {
    let (streams, mut open) = list_streams_keep_conn(server, timeout, &AtomicBool::new(false))?;
    open.conn.close();
    Ok(streams)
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
    let (text, conn) = info(server, "STREAMS", timeout, stop)?;
    Ok((parse_info_streams(&text)?, conn))
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::time::from_ymdhms;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn link(way: Way) -> Link {
        Link {
            way,
            v3: Some(Way::Batch),
            time: true,
            filter3: false,
            ringserver: false,
        }
    }

    #[test]
    fn commands_that_start_the_data() {
        let t = from_ymdhms(2024, 4, 2, 23, 58, 9.7);
        let at = |protocol, seq| {
            Some(ResumePoint {
                seq,
                protocol,
                start: t + 59.299_999,
                end: t + 60.0,
            })
        };
        let now = t + 1000.0;
        let v3 = |last, start| data_commands(link(Way::Lines), last, start, now);
        let (p3, p4) = (Protocol::V3, Protocol::V4);
        assert_eq!(v3(None, None), ["DATA"]);
        assert_eq!(v3(at(p3, 0x00_0001), None), ["DATA 000002", "DATA"]);
        assert_eq!(v3(at(p3, 0xF2_B9B0), None), ["DATA F2B9B1", "DATA"]);
        assert_eq!(v3(at(p3, 0xFF_FFFF), None), ["DATA 000000", "DATA"]);
        assert_eq!(v3(None, Some(t)), ["TIME 2024,04,02,23,58,09", "DATA"]);
        assert_eq!(v3(at(p3, 5), Some(t)), ["DATA 000006", "DATA"]);
        assert_eq!(v3(at(p4, 5), Some(t)), ["TIME 2024,04,02,23,54,09", "DATA"]);

        let v4 = |last, start| data_commands(link(Way::V4), last, start, now);
        assert_eq!(v4(None, None), ["DATA"]);
        assert_eq!(
            v4(None, Some(t)),
            ["DATA ALL 2024-04-02T23:58:09.700Z", "DATA"]
        );
        assert_eq!(v4(at(p4, 0xFF_FFFF), Some(t)), ["DATA 16777216", "DATA"]);
        assert_eq!(
            v4(at(p4, u64::MAX), None),
            ["DATA 18446744073709551615", "DATA"]
        );
        assert_eq!(
            v4(at(p3, 5), None),
            ["DATA ALL 2024-04-02T23:54:09.700Z", "DATA"]
        );
        // The last packet came from a clock that runs ahead.
        assert_eq!(
            data_commands(link(Way::V4), at(p3, 5), None, t - 86_400.0),
            ["DATA ALL 2024-04-01T23:53:09.700Z", "DATA"]
        );

        // The second is cut, not rounded: 23:59:08.999999.
        let ring = Link {
            ringserver: true,
            ..link(Way::V4)
        };
        assert_eq!(
            data_commands(ring, at(p4, 5), Some(t), now),
            ["DATA 6 2024-04-02T23:59:08Z", "DATA 6", "DATA"]
        );
        assert_eq!(
            data_commands(ring, at(p3, 5), None, now),
            ["DATA ALL 2024-04-02T23:54:09.700Z", "DATA"]
        );

        let untimed = Link {
            time: false,
            ..ring
        };
        let commands = |last, start| data_commands(untimed, last, start, now);
        assert_eq!(commands(at(p4, 5), Some(t)), ["DATA 6", "DATA"]);
        assert_eq!(commands(at(p3, 5), None), ["DATA"]);
        assert_eq!(commands(None, Some(t)), ["DATA"]);
    }

    #[test]
    fn hello_lines() {
        let way = |line| Link::from_hello(line).way;
        let ring = "SeedLink v4.0 (RingServer/4.5.6) :: SLPROTO:4.0 SLPROTO:3.1 CAP WS:13";
        assert_eq!(way(ring), Way::V4);
        let mut l = Link::from_hello(ring);
        assert!(l.ringserver && l.v3 == Some(Way::Batch));
        // Each way down, and never back up.
        for (limit, want) in [
            (Way::Batch, Way::Batch),
            (Way::V4, Way::Batch),
            (Way::Lines, Way::Lines),
            (Way::Batch, Way::Lines),
        ] {
            l.limit(limit);
            assert_eq!(l.way, want);
        }
        let mut hmb =
            Link::from_hello("SeedLink v4.0 [HMB SeedLink v0.2 (2026.110)] :: SLPROTO:4.0 TIME");
        assert!(hmb.way == Way::V4 && !hmb.ringserver);
        assert!(!hmb.time, "only INFO CAPABILITIES says so");
        for limit in [Way::Batch, Way::Lines] {
            hmb.limit(limit);
            assert_eq!(hmb.way, Way::V4, "it speaks nothing else");
        }
        let mut both = Link::from_hello("SeedLink v4.0 (x) :: SLPROTO:4.0 SLPROTO:3.0");
        assert_eq!(both.way, Way::V4);
        both.limit(Way::Batch);
        assert_eq!(both.way, Way::Lines);
        assert_eq!(way("SeedLink v3.0 (2010.1) :: CAP BATCH TIME"), Way::Batch);
        assert_eq!(way("SeedLink v3.1 (2010.1)"), Way::Batch);
        assert_eq!(way("SeedLink v2.92 NOBATCH"), Way::Lines);
    }

    #[test]
    fn selectors_that_every_server_knows() {
        for plain in ["BHZ", "BH?", "00BHZ", "--BHZ", "??H?Z"] {
            assert!(is_plain(plain), "{plain}");
        }
        for other in [
            "", "BZ", "00BZ", "00BB_H_Z", "BHZ.D", "00*HZ", "!BHZ", "B Z",
        ] {
            assert!(!is_plain(other), "{other}");
        }
    }

    #[test]
    fn stream_patterns() {
        for (selector, pattern) in [
            ("00BHZ", "00_B_H_Z"),
            ("--BHZ", "_B_H_Z"),
            ("??BHZ", "*_B_H_Z"),
            ("BHZ", "*_B_H_Z"),
            ("BH?", "*_B_H_?"),
            ("???", "*_?_?_?"),
            ("?0HH?", "?0_H_H_?"),
            ("00BZ", "00_B_Z_"),
            ("--BZ", "_B_Z_"),
            ("BZ", "*_B_Z_"),
            ("00BB_H_Z1", "00_BB_H_Z1"),
            ("--BB_H_", "_BB_H_"),
            ("", "*"),
        ] {
            assert_eq!(stream_pattern(selector), pattern, "{selector:?}");
        }
        // What the engine builds from the codes of a stream.
        for (sid, pattern) in [
            ("FDSN:TW_NACB__B_H_Z", "_B_H_Z"),
            ("FDSN:IU_ANMO_00_B_H_Z", "00_B_H_Z"),
            ("FDSN:IU_ANMO_00_BB_H_Z1", "00_BB_H_Z1"),
            ("FDSN:IU_ANMO_00_B_Z_", "00_B_Z_"),
        ] {
            let nslc = qn_mseed::sid_to_nslc(sid).unwrap();
            assert_eq!(stream_pattern(&nslc.seedlink_selector()), pattern);
        }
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
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let mut conn = Conn::new(stream);
        conn.buf = bytes.to_vec();
        conn
    }

    /// The next packet as (kind, payload), copied out of the buffer.
    fn take(c: &mut Conn) -> Result<Option<(Kind, Vec<u8>)>, SeedLinkError> {
        Ok(c.next_packet()?.map(|p| (p.kind, p.payload.to_vec())))
    }

    fn data(protocol: Protocol, seq: u64) -> Kind {
        Kind::Data { seq, protocol }
    }

    fn packet4(format: &[u8; 2], seq: u64, station: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut p = [b"SE", &format[..]].concat();
        p.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        p.extend_from_slice(&seq.to_le_bytes());
        p.push(station.len() as u8);
        [&p, station, payload].concat()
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
            take(&mut c).unwrap(),
            Some((data(Protocol::V3, 0x1A), rec.clone()))
        );
        assert_eq!(
            take(&mut c).unwrap(),
            Some((Kind::Xml { more: true }, rec.clone()))
        );
        assert_eq!(take(&mut c).unwrap(), None, "incomplete packet waits");
        assert_eq!(c.buf.len() - c.pos, 108);
        for bad in [&b"XL000001"[..], b"SLxyz123", b"S?", b"OK\r\n"] {
            let mut c = conn_with(bad);
            assert!(
                matches!(c.next_packet(), Err(SeedLinkError::Protocol(_))),
                "{bad:?}"
            );
        }
        for part in [&b""[..], b"S", b"SL", b"SLINFO ", b"E", b"ERROR"] {
            assert_eq!(take(&mut conn_with(part)).unwrap(), None, "{part:?}");
        }
        assert_eq!(
            take(&mut conn_with(b"ERROR LIMIT\r\n")),
            Err(SeedLinkError::Rejected("ERROR LIMIT".into()))
        );
        assert!(matches!(
            take(&mut conn_with(b"END")),
            Err(SeedLinkError::Io(_))
        ));
        let mut c = conn_with(b"OK\r\nERROR\r\npartial");
        assert_eq!(c.take_line().unwrap().as_deref(), Some("OK"));
        assert_eq!(c.take_line().unwrap().as_deref(), Some("ERROR"));
        assert_eq!(c.take_line(), Ok(None));
        assert!(conn_with(&[b'x'; MAX_LINE + 1]).take_line().is_err());
    }

    /// Packets of both protocols are the same wherever the network splits
    /// them.
    #[test]
    fn packets_split_at_every_byte() {
        let v3 = [&b"SL00001A"[..], &[7; 512]].concat();
        let bytes = [
            packet4(b"2D", 1 << 40, b"IU_ANMO", &[b'S'; 40]),
            packet4(b"JI", 0, b"", b"{}"),
            v3,
            packet4(b"3D", u64::MAX, b"TW_NACB", &[b'E'; 300]),
            packet4(b"JE", 0, b"", b""),
            packet4(b"4X", 3, b"A", b"?"),
        ]
        .concat();
        let want = [
            (data(Protocol::V4, 1 << 40), vec![b'S'; 40]),
            (Kind::Json { error: false }, b"{}".to_vec()),
            (data(Protocol::V3, 0x1A), vec![7; 512]),
            (data(Protocol::V4, u64::MAX), vec![b'E'; 300]),
            (Kind::Json { error: true }, Vec::new()),
            (Kind::Other, b"?".to_vec()),
        ];
        let mut c = conn_with(b"");
        for split in 0..=bytes.len() {
            let mut got = Vec::new();
            for part in [&bytes[..split], &bytes[split..]] {
                // As `fill` does with what the socket gives.
                c.buf.drain(..c.pos);
                c.pos = 0;
                c.buf.extend_from_slice(part);
                while let Some(p) = take(&mut c).unwrap() {
                    got.push(p);
                }
            }
            assert_eq!(got, want, "split at {split}");
            assert_eq!(c.pos, c.buf.len());
        }
    }

    /// A client connection with small socket buffers, and its server side
    /// with the same.
    fn tiny_pair() -> (Conn, TcpStream) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (server, _) = l.accept().unwrap();
        for s in [&client, &server] {
            let s = socket2::SockRef::from(s);
            s.set_recv_buffer_size(2048).unwrap();
            s.set_send_buffer_size(2048).unwrap();
        }
        client.set_read_timeout(Some(POLL)).unwrap();
        client
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        (Conn::new(client), server)
    }

    /// 2,000 stations of 20 streams: 770 KB of commands.
    fn many_stations(server: &str) -> SeedLinkConfig {
        let selectors: Vec<String> = (0..20).map(|k| format!("{k:02}HHZ")).collect();
        let selectors: Vec<&str> = selectors.iter().map(String::as_str).collect();
        let streams = (0..2000)
            .map(|i| StreamRequest::new("XX", &format!("S{i:04}"), &selectors))
            .collect();
        SeedLinkConfig::new(server, streams)
    }

    /// A server that answers each command before it reads the next one: when
    /// nobody reads the answers it stops reading, and the client cannot send
    /// the rest. Both directions carry more than the 500 KB that macOS lets
    /// pile up, whatever the buffer size.
    #[test]
    fn a_large_subscription_does_not_deadlock() {
        use std::io::{BufRead, BufReader};
        let (mut conn, server) = tiny_pair();
        let answers = std::thread::spawn(move || {
            let mut out = server.try_clone().unwrap();
            let refusal = format!("ERROR {}\r\n", "x".repeat(3000));
            let lines = BufReader::with_capacity(256, server).lines();
            for (n, line) in lines.enumerate() {
                let reply = match line.unwrap().as_str() {
                    "END" => return n,
                    "SELECT 19_H_H_Z" => refusal.as_str(),
                    _ => "OK\r\n",
                };
                out.write_all(reply.as_bytes()).unwrap();
            }
            panic!("no END");
        });
        let (mut worker, events) = worker(many_stations("mock"));
        let done = worker.subscribe(&mut conn, link(Way::V4));
        assert!(done.is_ok());
        assert_eq!(answers.join().unwrap(), 2000 * 22);
        let events: Vec<_> = events.try_iter().collect();
        assert_eq!(events.len(), 2000);
        let last = "selector 19HHZ for XX.S1999 rejected by server".to_string();
        assert_eq!(events.last(), Some(&SeedLinkEvent::Error(last)));
    }

    /// The server ends its replies after refusing the first station, while
    /// the client still has commands outstanding.
    #[test]
    fn a_refusal_before_the_server_hangs_up() {
        let (mut conn, server) = tiny_pair();
        let server_thread = std::thread::spawn(move || {
            use std::io::{BufRead, BufReader};
            let mut lines = BufReader::new(server);
            let mut line = String::new();
            lines.read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), "STATION XX_S0000");
            lines.get_mut().write_all(b"ERROR LIMIT\r\n").unwrap();
            // Signal EOF after the refusal. Keep the read half alive until
            // subscribe returns so unread commands cannot cause a reset.
            lines.get_ref().shutdown(Shutdown::Write).unwrap();
            lines
        });
        let (mut worker, events) = worker(many_stations("mock"));
        let done = worker.subscribe(&mut conn, link(Way::V4));
        drop(server_thread.join().unwrap());
        assert!(matches!(done, Err(Halt::Again)));
        let refusal = "station XX.S0000 rejected by server".to_string();
        let events: Vec<_> = events.try_iter().collect();
        assert_eq!(events, [SeedLinkEvent::Error(refusal)]);
        assert_eq!(worker.commands(link(Way::V4)).len(), 1999 * 22);
    }

    /// `stop` during a handshake that the server does not read.
    #[test]
    fn stop_while_the_server_reads_nothing() {
        for batch in [false, true] {
            let (conn, _server) = tiny_pair();
            let link = link(if batch { Way::Batch } else { Way::V4 });
            let h = spawn_with_conn(many_stations("mock"), Some(SeedLinkConn { conn, link }));
            std::thread::sleep(Duration::from_millis(200));
            let t = Instant::now();
            h.stop();
            assert_eq!(h.events.recv(), Ok(SeedLinkEvent::Stopped));
            assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
        }
    }

    /// A worker without a thread, and its events.
    fn worker(cfg: SeedLinkConfig) -> (Worker, Receiver<SeedLinkEvent>) {
        let (events, rx) = unbounded();
        let worker = Worker {
            cfg,
            events,
            stop: Arc::default(),
            stop_rx: bounded(1).1,
            seqs: Arc::default(),
            refused: Refused::default(),
            way: Way::V4,
            older_until: Instant::now(),
            failed_way: None,
        };
        (worker, rx)
    }

    /// One session with a server that hangs up after its `HELLO` answer; the
    /// next command it got.
    fn asked(w: &mut Worker, l: &TcpListener, hello: &'static [u8]) -> String {
        let l = l.try_clone().unwrap();
        let server = std::thread::spawn(move || {
            let mut lines = BufReader::new(l.accept().unwrap().0);
            let mut line = String::new();
            lines.read_line(&mut line).unwrap();
            lines.get_mut().write_all(hello).unwrap();
            line.clear();
            lines.read_line(&mut line).unwrap();
            line.trim().to_string()
        });
        let mut st = SessionState::default();
        let Err(Halt::Fail(e)) = w.session(&mut st, &mut None) else {
            panic!("the session did not fail");
        };
        w.failed(&st, &e);
        server.join().unwrap()
    }

    /// Two failures may have nothing to do with the protocol: after a while
    /// the best way is tried again.
    #[test]
    fn an_older_way_is_not_kept_for_ever() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let request = StreamRequest::new("IU", "ANMO", &["BHZ"]);
        let cfg = SeedLinkConfig::new(&l.local_addr().unwrap().to_string(), vec![request]);
        let (mut w, _events) = worker(cfg);
        let both = b"SeedLink v4.0 (x) :: SLPROTO:4.0 SLPROTO:3.1\r\nx\r\n";
        for want in ["SLPROTO 4.0", "SLPROTO 4.0", "BATCH"] {
            assert_eq!(asked(&mut w, &l, both), want);
        }
        assert!(w.older_until > Instant::now() + OLDER_WAY_TIME / 2);
        w.older_until = Instant::now();
        assert_eq!(asked(&mut w, &l, both), "SLPROTO 4.0");
        // It failed twice in a row again.
        assert_eq!(asked(&mut w, &l, both), "SLPROTO 4.0");
        assert_eq!(asked(&mut w, &l, both), "BATCH");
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
