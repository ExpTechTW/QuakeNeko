//! In-process SeedLink and FDSN stand-ins for the engine tests.
#![allow(dead_code)]

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use qn_core::{Epoch, Nslc, Trace};
use qn_engine::{DataSourceConfig, EngineCommand, SourceProtocol};

/// One SeedLink source with its paired FDSN, enabled and streaming
/// `streams` (or, with `discover_taiwan`, what Taiwan discovery finds). The
/// id is the name in lower case, other characters as `-`.
pub fn seedlink_source(
    name: &str,
    seedlink: &str,
    fdsn: &str,
    discover_taiwan: bool,
    streams: Vec<Nslc>,
) -> DataSourceConfig {
    DataSourceConfig {
        id: name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect(),
        name: name.into(),
        protocol: SourceProtocol::Seedlink,
        enabled: true,
        auto_connect: true,
        endpoint: seedlink.into(),
        fdsn: fdsn.into(),
        discover_taiwan,
        filter: String::new(),
        poll_secs: 10,
        use_seedlink: true,
        use_fdsn: true,
        streams,
    }
}

/// Connect `source` alone, in place of whatever runs.
pub fn connect(source: DataSourceConfig) -> EngineCommand {
    EngineCommand::ConnectSources(vec![source])
}

pub fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub fn sl_packets(records: &[u8], first_seq: u32) -> Vec<Vec<u8>> {
    assert!(
        records.len().is_multiple_of(512) && !records.is_empty(),
        "miniSEED length {}",
        records.len()
    );
    records
        .chunks(512)
        .enumerate()
        .map(|(i, rec)| {
            let seq = first_seq.wrapping_add(i as u32) & 0x00FF_FFFF;
            let mut packet = format!("SL{seq:06X}").into_bytes();
            packet.extend_from_slice(rec);
            packet
        })
        .collect()
}

/// Loads the Green's-function store the analysis jobs use for CMT. Auto-pick
/// and magnitude jobs decompress it on first use (36 MB of zstd: seconds in a
/// debug build, many more on a loaded machine) and the process keeps it. A
/// test that times a job, or waits for one with a deadline, calls this first
/// so the one-time load is not part of what it measures.
pub fn warm_gf_store() {
    let _ = qn_engine::assets::load_gf_store(None);
}

/// One trace whose samples cover `[t0, t1)` at `rate` Hz.
pub fn trace_covering(nslc: &Nslc, t0: Epoch, t1: Epoch, rate: f64) -> Trace {
    let n = ((t1 - t0) * rate).ceil().max(0.0) as usize;
    Trace::new(nslc.clone(), t0, rate, vec![0.0; n])
}

pub fn encode_traces(traces: &[Trace]) -> Vec<u8> {
    qn_mseed::write_traces(traces, qn_mseed::Encoding::Float32, 512).expect("miniSEED")
}

/// `NET STA LOC CHA START END` lines from a dataselect POST.
pub fn parse_dataselect(body: &str) -> Vec<(Nslc, Epoch, Epoch)> {
    let mut out = Vec::new();
    for line in body.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 6 {
            continue;
        }
        let Some(t0) = qn_core::time::parse(fields[4]) else {
            continue;
        };
        let Some(t1) = qn_core::time::parse(fields[5]) else {
            continue;
        };
        out.push((
            Nslc::new(fields[0], fields[1], fields[2], fields[3]),
            t0,
            t1,
        ));
    }
    out
}

// ---------------------------------------------------------------- HTTP

#[derive(Clone, Debug)]
pub struct HttpRequest {
    pub method: String,
    pub target: String,
    pub body: Vec<u8>,
}

impl HttpRequest {
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

pub struct HttpReply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

impl HttpReply {
    pub fn bytes(status: u16, content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status,
            content_type,
            body,
        }
    }

    pub fn empty(status: u16) -> Self {
        Self::bytes(status, "text/plain", Vec::new())
    }

    pub fn text(status: u16, body: &str) -> Self {
        Self::bytes(status, "text/plain", body.as_bytes().to_vec())
    }
}

pub type Handler = Arc<dyn Fn(&HttpRequest) -> HttpReply + Send + Sync>;

pub struct MockHttp {
    pub url: String,
    seen: Arc<Mutex<Vec<HttpRequest>>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl MockHttp {
    pub fn spawn(handler: Handler) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind http");
        let url = format!("http://{}", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop_w = Arc::clone(&stop);
        let seen_w = Arc::clone(&seen);
        let join = std::thread::spawn(move || http_loop(listener, handler, seen_w, stop_w));
        Self {
            url,
            seen,
            stop,
            join: Some(join),
        }
    }

    /// Like [`Self::spawn`], but every connection is answered on its own
    /// thread, so a handler that holds one request back does not stall the
    /// others (the engine fetches with several workers at once).
    pub fn spawn_concurrent(handler: Handler) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind http");
        let url = format!("http://{}", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop_w = Arc::clone(&stop);
        let seen_w = Arc::clone(&seen);
        let join =
            std::thread::spawn(move || http_loop_concurrent(listener, handler, seen_w, stop_w));
        Self {
            url,
            seen,
            stop,
            join: Some(join),
        }
    }

    pub fn requests(&self) -> Vec<HttpRequest> {
        self.seen.lock().expect("http log").clone()
    }
}

impl Drop for MockHttp {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn http_loop(
    listener: TcpListener,
    handler: Handler,
    seen: Arc<Mutex<Vec<HttpRequest>>>,
    stop: Arc<AtomicBool>,
) {
    listener.set_nonblocking(true).expect("nonblocking");
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream.set_nonblocking(false).ok();
                stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
                if let Some(req) = read_http(&mut stream) {
                    let reply = handler(&req);
                    seen.lock().expect("http log").push(req);
                    let _ = write_http(&mut stream, &reply);
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break,
        }
    }
}

fn http_loop_concurrent(
    listener: TcpListener,
    handler: Handler,
    seen: Arc<Mutex<Vec<HttpRequest>>>,
    stop: Arc<AtomicBool>,
) {
    listener.set_nonblocking(true).expect("nonblocking");
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let handler = Arc::clone(&handler);
                let seen = Arc::clone(&seen);
                std::thread::spawn(move || {
                    stream.set_nonblocking(false).ok();
                    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
                    if let Some(req) = read_http(&mut stream) {
                        let reply = handler(&req);
                        seen.lock().expect("http log").push(req);
                        let _ = write_http(&mut stream, &reply);
                    }
                });
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break,
        }
    }
}

fn read_http(stream: &mut TcpStream) -> Option<HttpRequest> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > 2_000_000 {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    let target = first.next()?.to_string();
    let headers: Vec<(String, String)> = lines
        .filter(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let len = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buf[head_end..].to_vec();
    while body.len() < len {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(len);
    Some(HttpRequest {
        method,
        target,
        body,
    })
}

fn write_http(stream: &mut TcpStream, reply: &HttpReply) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {} X\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.status,
        reply.content_type,
        reply.body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&reply.body)?;
    Ok(())
}

// ---------------------------------------------------------------- SeedLink

pub struct MockSeedlink {
    pub addr: String,
    log: Arc<Mutex<Vec<Vec<String>>>>,
    /// Packets [`MockSeedlink::feed`] queued for a streaming session.
    queue: Arc<Mutex<Vec<Vec<u8>>>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl MockSeedlink {
    /// `info` is the answer to the first `INFO` command: XML packets, or `Err` for `ERROR`.
    pub fn spawn(info: Option<Result<String, ()>>, packets: Vec<Vec<u8>>) -> Self {
        Self::start(info, packets, false)
    }

    /// A source that, after `END`, keeps streaming whatever [`Self::feed`]
    /// queues, in order, until the client goes away.
    pub fn spawn_streaming() -> Self {
        Self::start(None, Vec::new(), true)
    }

    /// Queues `packets` for the streaming session.
    pub fn feed(&self, packets: Vec<Vec<u8>>) {
        self.queue.lock().expect("feed").extend(packets);
    }

    /// Packets queued and not yet written.
    pub fn queued(&self) -> usize {
        self.queue.lock().expect("feed").len()
    }

    fn start(info: Option<Result<String, ()>>, packets: Vec<Vec<u8>>, streaming: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind seedlink");
        let addr = listener.local_addr().unwrap().to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let log = Arc::new(Mutex::new(Vec::new()));
        let queue = Arc::new(Mutex::new(Vec::new()));
        let script = Arc::new(Mutex::new(Script {
            info,
            packets,
            stream: streaming.then(|| Arc::clone(&queue)),
        }));
        let stop_w = Arc::clone(&stop);
        let log_w = Arc::clone(&log);
        let join = std::thread::spawn(move || sl_loop(listener, script, log_w, stop_w));
        Self {
            addr,
            log,
            queue,
            stop,
            join: Some(join),
        }
    }

    pub fn sessions(&self) -> Vec<Vec<String>> {
        self.log.lock().expect("seedlink log").clone()
    }
}

impl Drop for MockSeedlink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

struct Script {
    info: Option<Result<String, ()>>,
    packets: Vec<Vec<u8>>,
    /// Streaming: the queue to drain after `END`.
    stream: Option<Arc<Mutex<Vec<Vec<u8>>>>>,
}

fn sl_loop(
    listener: TcpListener,
    script: Arc<Mutex<Script>>,
    log: Arc<Mutex<Vec<Vec<String>>>>,
    stop: Arc<AtomicBool>,
) {
    listener.set_nonblocking(true).expect("nonblocking");
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => sl_session(stream, &script, &log, &stop),
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break,
        }
    }
}

fn sl_session(
    mut stream: TcpStream,
    script: &Mutex<Script>,
    log: &Mutex<Vec<Vec<String>>>,
    stop: &AtomicBool,
) {
    stream.set_nodelay(true).ok();
    stream.set_nonblocking(false).ok();
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .ok();
    let mut buf = Vec::new();
    {
        let mut sessions = log.lock().expect("seedlink log");
        sessions.push(Vec::new());
    }
    let note = |cmd: String| {
        log.lock()
            .expect("seedlink log")
            .last_mut()
            .expect("session")
            .push(cmd);
    };
    let Some(hello) = read_cmd(&mut stream, &mut buf, stop) else {
        return;
    };
    note(hello.clone());
    if hello != "HELLO" {
        return;
    }
    if write_flush(
        &mut stream,
        b"SeedLink v3.1 (QuakeNeko mock) :: SLPROTO:3.1\r\nMock Ring\r\n",
    )
    .is_err()
    {
        return;
    }
    let mut silent = false;
    while !stop.load(Ordering::SeqCst) {
        let Some(cmd) = read_cmd(&mut stream, &mut buf, stop) else {
            break;
        };
        note(cmd.clone());
        if cmd == "BYE" {
            break;
        }
        // After BATCH the requests get no replies.
        if silent && cmd != "END" && !cmd.starts_with("INFO") {
            continue;
        }
        silent |= cmd == "BATCH";
        if cmd == "END" {
            let (packets, queue) = {
                let script = script.lock().expect("script");
                (script.packets.clone(), script.stream.clone())
            };
            for packet in &packets {
                if write_flush(&mut stream, packet).is_err() {
                    return;
                }
            }
            if let Some(queue) = queue {
                while !stop.load(Ordering::SeqCst) {
                    let batch: Vec<Vec<u8>> = std::mem::take(&mut *queue.lock().expect("feed"));
                    if batch.is_empty() {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    if write_flush(&mut stream, &batch.concat()).is_err() {
                        return;
                    }
                }
                return;
            }
            continue;
        }
        if cmd.starts_with("INFO") {
            let info = script.lock().expect("script").info.take();
            match info {
                Some(Ok(xml)) => {
                    if send_info(&mut stream, &xml).is_err() {
                        return;
                    }
                }
                _ => {
                    if write_flush(&mut stream, b"ERROR\r\n").is_err() {
                        return;
                    }
                }
            }
            continue;
        }
        if write_flush(&mut stream, b"OK\r\n").is_err() {
            return;
        }
    }
}

fn write_flush(stream: &mut TcpStream, bytes: &[u8]) -> std::io::Result<()> {
    stream.write_all(bytes)?;
    stream.flush()
}

fn send_info(stream: &mut TcpStream, xml: &str) -> std::io::Result<()> {
    let records = qn_mseed::write_text(&Nslc::new("XX", "INFO", "", "INF"), 1.7e9, xml, 512, 1)
        .expect("info records");
    assert!(records.len().is_multiple_of(512));
    let n = records.len() / 512;
    for (i, rec) in records.chunks(512).enumerate() {
        let mut packet = if i + 1 < n {
            b"SLINFO *".to_vec()
        } else {
            b"SLINFO  ".to_vec()
        };
        packet.extend_from_slice(rec);
        stream.write_all(&packet)?;
    }
    stream.flush()
}

fn read_cmd(stream: &mut TcpStream, buf: &mut Vec<u8>, stop: &AtomicBool) -> Option<String> {
    let mut chunk = [0u8; 1024];
    let started = Instant::now();
    loop {
        if stop.load(Ordering::SeqCst) {
            return None;
        }
        if let Some(i) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=i).collect();
            return Some(
                String::from_utf8_lossy(&line)
                    .trim_end_matches(['\r', '\n'])
                    .to_string(),
            );
        }
        if started.elapsed() > Duration::from_secs(120) {
            return None;
        }
        match stream.read(&mut chunk) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => return None,
        }
    }
}
