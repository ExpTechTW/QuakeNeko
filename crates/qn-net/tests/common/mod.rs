//! In-process mock servers (HTTP/1.1 and SeedLink) and fixture helpers.
#![allow(dead_code)]

use qn_core::{Epoch, Nslc, Trace};
use qn_net::{SeedLinkConfig, SeedLinkEvent, SeedLinkHandle, StreamRequest};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub fn fixture(name: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

pub fn fixture_str(name: &str) -> String {
    String::from_utf8(fixture(name)).unwrap()
}

/// Accepts one connection within `timeout`, or `None`.
pub fn accept_within(l: &TcpListener, timeout: Duration) -> Option<TcpStream> {
    l.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + timeout;
    loop {
        match l.accept() {
            Ok((s, _)) => {
                s.set_nonblocking(false).unwrap();
                s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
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

// ---------------------------------------------------------------- HTTP

/// A request as the mock server saw it.
#[derive(Clone, Debug, Default)]
pub struct HttpRequest {
    pub method: String,
    /// Path and query, e.g. `/fdsnws/station/1/query?level=station&format=text`.
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// A scripted response.
#[derive(Clone, Debug)]
pub enum Reply {
    Send {
        status: u16,
        content_type: &'static str,
        /// An `ETag` header value to send, if any.
        etag: Option<&'static str>,
        body: Vec<u8>,
    },
    /// Read the request, then say nothing for this long.
    Hang(Duration),
}

impl Reply {
    pub fn ok(content_type: &'static str, body: impl Into<Vec<u8>>) -> Self {
        Self::Send {
            status: 200,
            content_type,
            etag: None,
            body: body.into(),
        }
    }
    pub fn status(status: u16, body: &str) -> Self {
        Self::Send {
            status,
            content_type: "text/plain",
            etag: None,
            body: body.as_bytes().to_vec(),
        }
    }
    /// A reply with an optional `ETag` header.
    pub fn etag(status: u16, etag: Option<&'static str>, body: impl Into<Vec<u8>>) -> Self {
        Self::Send {
            status,
            content_type: "application/octet-stream",
            etag,
            body: body.into(),
        }
    }
}

fn read_request(s: &mut TcpStream) -> Option<HttpRequest> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    let target = first.next()?.to_string();
    let headers: Vec<(String, String)> = lines
        .filter(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let len: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = buf[head_end..].to_vec();
    while body.len() < len {
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(HttpRequest {
        method,
        target,
        headers,
        body,
    })
}

/// Serves one scripted reply per connection, in order; returns the base URL
/// and a handle yielding the requests seen.
pub fn http_server(replies: Vec<Reply>) -> (String, JoinHandle<Vec<HttpRequest>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let h = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for reply in replies {
            let Some(mut s) = accept_within(&l, Duration::from_secs(10)) else {
                break;
            };
            let Some(req) = read_request(&mut s) else {
                continue;
            };
            seen.push(req);
            match reply {
                Reply::Send {
                    status,
                    content_type,
                    etag,
                    body,
                } => {
                    let etag = etag.map(|e| format!("ETag: {e}\r\n")).unwrap_or_default();
                    let head = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: {content_type}\r\n{etag}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(head.as_bytes());
                    let _ = s.write_all(&body);
                }
                Reply::Hang(d) => std::thread::sleep(d),
            }
        }
        seen
    });
    (base, h)
}

/// A local address nothing listens on.
pub fn refused_addr() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let a = l.local_addr().unwrap().to_string();
    drop(l);
    a
}

// ---------------------------------------------------------------- SeedLink

/// A v3 server without `BATCH`: it takes one command at a time.
pub const HELLO_REPLY: &[u8] = b"SeedLink v3.0 (QuakeNeko mock) :: SLPROTO:3.0\r\nMock Ring\r\n";
pub const HELLO_V31: &[u8] = b"SeedLink v3.1 (QuakeNeko mock) :: SLPROTO:3.1\r\nMock Ring\r\n";
pub const HELLO_V4: &[u8] =
    b"SeedLink v4.0 (QuakeNeko mock) :: SLPROTO:3.1 SLPROTO:4.0\r\nMock Ring\r\n";

/// The 512-byte records of a miniSEED file.
pub fn records(name: &str) -> Vec<Vec<u8>> {
    fixture(name).chunks(512).map(<[u8]>::to_vec).collect()
}

/// The real SeedLink packets captured from rtserve.earthscope.org.
pub fn anmo_packets() -> Vec<Vec<u8>> {
    fixture("seedlink/anmo_packets.bin")
        .chunks(520)
        .map(<[u8]>::to_vec)
        .collect()
}

/// The sequence number in a data packet header.
pub fn packet_seq(p: &[u8]) -> u32 {
    u32::from_str_radix(std::str::from_utf8(&p[2..8]).unwrap(), 16).unwrap()
}

pub fn data_packet(seq: u32, record: &[u8]) -> Vec<u8> {
    let mut p = format!("SL{seq:06X}").into_bytes();
    p.extend_from_slice(record);
    p
}

pub fn info_packet(more: bool, record: &[u8]) -> Vec<u8> {
    let mut p = if more {
        b"SLINFO *".to_vec()
    } else {
        b"SLINFO  ".to_vec()
    };
    p.extend_from_slice(record);
    p
}

/// A v4 packet, e.g. of format `2D`.
pub fn packet4(format: &str, seq: u64, station: &str, payload: &[u8]) -> Vec<u8> {
    let mut p = format!("SE{format}").into_bytes();
    p.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    p.extend_from_slice(&seq.to_le_bytes());
    p.push(station.len() as u8);
    p.extend_from_slice(station.as_bytes());
    p.extend_from_slice(payload);
    p
}

/// The JSON answer to a v4 `INFO`, with the members every server adds.
pub fn json_packet(members: &str) -> Vec<u8> {
    let json = format!(
        r#"{{"software":"QuakeNeko mock","organization":"Mock Ring","started":"2026-12-26T04:35:04Z"{members}}}"#
    );
    packet4("JI", 0, "", json.as_bytes())
}

/// A miniSEED 3 record of 32-bit integers.
pub fn ms3_record(nslc: &Nslc, start: Epoch, rate: f64, samples: &[i32]) -> Vec<u8> {
    let cha: Vec<String> = nslc.cha.chars().map(String::from).collect();
    let sid = format!(
        "FDSN:{}_{}_{}_{}",
        nslc.net,
        nslc.sta,
        nslc.loc,
        cha.join("_")
    );
    let field = |f: &str| -> u16 { qn_core::time::format(start, f).parse().unwrap() };
    let mut r = b"MS\x03\x00".to_vec();
    r.extend_from_slice(&((start.fract() * 1e9).round() as u32).to_le_bytes());
    r.extend_from_slice(&field("%Y").to_le_bytes());
    r.extend_from_slice(&field("%j").to_le_bytes());
    r.extend([field("%H") as u8, field("%M") as u8, field("%S") as u8, 3]);
    r.extend_from_slice(&rate.to_le_bytes());
    r.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    r.extend_from_slice(&[0; 4]);
    r.extend([1, sid.len() as u8, 0, 0]);
    r.extend_from_slice(&(samples.len() as u32 * 4).to_le_bytes());
    r.extend_from_slice(sid.as_bytes());
    for s in samples {
        r.extend_from_slice(&s.to_le_bytes());
    }
    let crc = qn_mseed::crc32c::crc32c(&r);
    r[28..32].copy_from_slice(&crc.to_le_bytes());
    r
}

/// The server side of one SeedLink connection.
pub struct SlConn {
    pub stream: TcpStream,
    buf: Vec<u8>,
}

impl SlConn {
    pub fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            buf: Vec::new(),
        }
    }

    /// The next command line (without CR LF), or `None` on EOF / 5 s silence.
    pub fn read_cmd(&mut self) -> Option<String> {
        self.read_cmd_within(Duration::from_secs(5))
    }

    pub fn read_cmd_within(&mut self, timeout: Duration) -> Option<String> {
        // Fails on a connection that the client has reset; so does the read.
        let _ = self
            .stream
            .set_read_timeout(Some(Duration::from_millis(20)));
        let deadline = Instant::now() + timeout;
        let mut chunk = [0u8; 1024];
        loop {
            if let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=i).collect();
                let s = String::from_utf8_lossy(&line)
                    .trim_end_matches(['\r', '\n'])
                    .to_string();
                return Some(s);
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

    pub fn expect(&mut self, cmd: &str) {
        assert_eq!(
            self.read_cmd().as_deref(),
            Some(cmd),
            "expected command {cmd:?}"
        );
    }

    /// Expects `cmd` and answers `reply` (`OK` / `ERROR`).
    pub fn expect_reply(&mut self, cmd: &str, reply: &str) {
        self.expect(cmd);
        self.send(format!("{reply}\r\n").as_bytes());
    }

    pub fn send(&mut self, bytes: &[u8]) {
        let _ = self.stream.write_all(bytes);
        let _ = self.stream.flush();
    }

    /// `HELLO` and the two-line answer.
    pub fn hello(&mut self) {
        self.expect("HELLO");
        self.send(HELLO_REPLY);
    }

    /// The v4 greeting: `HELLO`, then four commands that come together.
    /// `capabilities` and `filters` are JSON names, e.g. `"TIME"` and
    /// `"3":"…"`.
    pub fn greet4(&mut self, hello: &[u8], capabilities: &str, filters: &str) {
        self.expect("HELLO");
        self.send(hello);
        self.expect("SLPROTO 4.0");
        self.expect(concat!("USERAGENT QuakeNeko/", env!("CARGO_PKG_VERSION")));
        self.expect("INFO CAPABILITIES");
        self.expect("INFO FORMATS");
        let mut answer = b"OK\r\nOK\r\n".to_vec();
        answer.extend(json_packet(&format!(
            r#","capability":["SLPROTO:4.0"{capabilities}]"#
        )));
        answer.extend(json_packet(&format!(
            r#","format":{{"2":{{"mimetype":"application/vnd.fdsn.mseed","subformat":{{"D":"Data"}}}}}}{filters}"#
        )));
        self.send(&answer);
    }

    /// Reads `commands` and `END` before it answers any of them, then sends
    /// one reply each (`OK` where `replies` is short) and `data`.
    pub fn subscribe4(&mut self, commands: &[&str], replies: &[&str], data: &[u8]) {
        for c in commands {
            self.expect(c);
        }
        self.expect("END");
        let mut answer = Vec::new();
        for i in 0..commands.len() {
            answer.extend_from_slice(replies.get(i).unwrap_or(&"OK").as_bytes());
            answer.extend_from_slice(b"\r\n");
        }
        answer.extend_from_slice(data);
        self.send(&answer);
    }

    /// Full multi-station handshake: `(sta, net, selectors, data command)`.
    pub fn handshake(&mut self, stations: &[(&str, &str, &[&str], &str)]) {
        self.hello();
        for (sta, net, sels, data) in stations {
            self.expect_reply(&format!("STATION {sta} {net}"), "OK");
            for s in *sels {
                self.expect_reply(&format!("SELECT {s}"), "OK");
            }
            self.expect_reply(data, "OK");
        }
        self.expect("END");
    }

    /// Reads commands until `BYE` (true) or EOF/timeout (false).
    pub fn wait_bye(&mut self) -> bool {
        while let Some(c) = self.read_cmd() {
            if c == "BYE" {
                return true;
            }
        }
        false
    }
}

/// A listener for a mock SeedLink server and its `host:port`.
pub fn sl_listener() -> (TcpListener, String) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let a = l.local_addr().unwrap().to_string();
    (l, a)
}

pub fn sl_accept(l: &TcpListener) -> SlConn {
    SlConn::new(accept_within(l, Duration::from_secs(10)).expect("client did not connect"))
}

// ------------------------------------------------------- SeedLink client

pub fn cfg(addr: &str, streams: Vec<StreamRequest>) -> SeedLinkConfig {
    SeedLinkConfig {
        keepalive: Duration::from_secs(30),
        timeout: Duration::from_secs(10),
        connect_timeout: Duration::from_secs(2),
        reconnect_min: Duration::from_millis(50),
        reconnect_max: Duration::from_millis(200),
        ..SeedLinkConfig::new(addr, streams)
    }
}

pub fn anmo() -> StreamRequest {
    StreamRequest::new("IU", "ANMO", &["00BHZ"])
}

pub fn next(h: &SeedLinkHandle) -> SeedLinkEvent {
    h.events
        .recv_timeout(Duration::from_secs(10))
        .expect("no event within 10 s")
}

/// Collects events up to and including the first one matching `pred`.
pub fn until(h: &SeedLinkHandle, pred: impl Fn(&SeedLinkEvent) -> bool) -> Vec<SeedLinkEvent> {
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

pub fn traces(evs: &[SeedLinkEvent]) -> Vec<Trace> {
    evs.iter()
        .filter_map(|e| match e {
            SeedLinkEvent::Data(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

pub fn expected_trace(packet_or_record: &[u8]) -> Trace {
    let rec = if packet_or_record.len() == 520 {
        &packet_or_record[8..]
    } else {
        packet_or_record
    };
    qn_mseed::decode(rec).unwrap().to_trace().unwrap()
}

pub fn stop_and_expect_stopped(h: SeedLinkHandle) {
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
