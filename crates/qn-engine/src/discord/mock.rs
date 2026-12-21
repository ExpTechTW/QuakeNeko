//! A stand-in for Discord on 127.0.0.1, for the tests: it records every
//! request, parses its multipart body back, and answers from a script
//! (`200` with a new message id once the script is empty).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;

/// One part of a `multipart/form-data` body.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Part {
    pub name: String,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub data: Vec<u8>,
}

/// Parses a `multipart/form-data` body strictly: every part opened by
/// `--boundary\r\n`, headers, an empty line, the data and `\r\n`; the body
/// closed by `--boundary--\r\n` and nothing after.
pub(crate) fn parse_multipart(content_type: &str, body: &[u8]) -> Result<Vec<Part>, String> {
    let boundary = content_type
        .strip_prefix("multipart/form-data; boundary=")
        .ok_or_else(|| format!("not multipart/form-data: {content_type}"))?;
    let open = format!("--{boundary}\r\n");
    let close = format!("--{boundary}--\r\n");
    let between = format!("\r\n--{boundary}");
    let mut rest = body
        .strip_prefix(open.as_bytes())
        .ok_or("the body does not open with the boundary")?;
    let mut parts = Vec::new();
    loop {
        let head_end = find(rest, b"\r\n\r\n").ok_or("a part has no end of headers")?;
        let head = std::str::from_utf8(&rest[..head_end]).map_err(|e| e.to_string())?;
        let after_head = &rest[head_end + 4..];
        let data_end = find(after_head, between.as_bytes()).ok_or("a part is not closed")?;
        let data = after_head[..data_end].to_vec();
        let mut part = Part {
            name: String::new(),
            filename: None,
            content_type: None,
            data,
        };
        for line in head.split("\r\n") {
            let (key, value) = line.split_once(':').ok_or("a bad part header")?;
            match key.trim().to_ascii_lowercase().as_str() {
                "content-disposition" => {
                    let value = value.trim();
                    if !value.starts_with("form-data") {
                        return Err(format!("not form-data: {value}"));
                    }
                    for item in value.split(';').skip(1) {
                        let (k, v) = item.trim().split_once('=').ok_or("a bad disposition")?;
                        let v = v.trim_matches('"').to_owned();
                        match k {
                            "name" => part.name = v,
                            "filename" => part.filename = Some(v),
                            _ => {}
                        }
                    }
                }
                "content-type" => part.content_type = Some(value.trim().to_owned()),
                _ => {}
            }
        }
        if part.name.is_empty() {
            return Err("a part has no name".into());
        }
        parts.push(part);
        // After the data: `\r\n--boundary`, then `\r\n` (next part) or
        // `--\r\n` (the end).
        let tail = &after_head[data_end + 2..];
        if tail == close.as_bytes() {
            return Ok(parts);
        }
        rest = tail
            .strip_prefix(open.as_bytes())
            .ok_or("a part is followed by neither a part nor the end")?;
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// One request the mock received.
#[derive(Clone, Debug)]
pub(crate) struct Recorded {
    pub method: String,
    /// The path, without the query.
    pub path: String,
    pub query: String,
    pub content_type: String,
    pub body: Vec<u8>,
}

impl Recorded {
    pub(crate) fn parts(&self) -> Vec<Part> {
        parse_multipart(&self.content_type, &self.body)
            .unwrap_or_else(|e| panic!("malformed multipart body: {e}"))
    }

    /// The `payload_json` part.
    pub(crate) fn payload(&self) -> Value {
        let parts = self.parts();
        let part = parts
            .iter()
            .find(|p| p.name == "payload_json")
            .expect("a payload_json part");
        serde_json::from_slice(&part.data).expect("payload_json is JSON")
    }

    /// The embed's title.
    pub(crate) fn title(&self) -> String {
        self.payload()["embeds"][0]["title"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    /// The `files[0]` part.
    pub(crate) fn file(&self) -> Option<Part> {
        self.parts().into_iter().find(|p| p.name == "files[0]")
    }

    /// The message id a PATCH edits.
    pub(crate) fn edited(&self) -> Option<String> {
        self.path.split("/messages/").nth(1).map(str::to_owned)
    }
}

/// A scripted answer.
#[derive(Clone, Debug)]
pub(crate) struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Answer {
    pub(crate) fn new(status: u16, body: &str) -> Answer {
        Answer {
            status,
            headers: Vec::new(),
            body: body.to_owned(),
        }
    }

    pub(crate) fn header(mut self, name: &str, value: &str) -> Answer {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

/// The mock server. Dropping it stops it.
pub(crate) struct MockDiscord {
    /// `http://127.0.0.1:{port}`: the base URL the client is given.
    pub base: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
    script: Arc<Mutex<VecDeque<Answer>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl MockDiscord {
    pub(crate) fn start() -> MockDiscord {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind 127.0.0.1");
        listener.set_nonblocking(true).expect("nonblocking");
        let base = format!("http://{}", listener.local_addr().expect("address"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let script = Arc::new(Mutex::new(VecDeque::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (r, s, flag) = (requests.clone(), script.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            let mut next_id = 1000u64;
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let answer = s.lock().unwrap().pop_front();
                        serve(stream, &r, answer, &mut next_id);
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        MockDiscord {
            base,
            requests,
            script,
            stop,
            thread: Some(thread),
        }
    }

    /// Answers the next requests with these, in order.
    pub(crate) fn script(&self, answers: impl IntoIterator<Item = Answer>) {
        self.script.lock().unwrap().extend(answers);
    }

    pub(crate) fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }

    /// The requests, once there are `n` (at most 10 s).
    pub(crate) fn wait_for(&self, n: usize) -> Vec<Recorded> {
        let start = Instant::now();
        loop {
            let got = self.requests();
            // Long enough for a debug build to rasterise a report image.
            if got.len() >= n || start.elapsed() > Duration::from_secs(60) {
                return got;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for MockDiscord {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn serve(
    stream: TcpStream,
    requests: &Mutex<Vec<Recorded>>,
    answer: Option<Answer>,
    next_id: &mut u64,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let mut words = line.split_whitespace();
    let method = words.next().unwrap_or_default().to_owned();
    let target = words.next().unwrap_or_default().to_owned();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_owned(), q.to_owned()),
        None => (target.clone(), String::new()),
    };
    let mut length = 0usize;
    let mut chunked = false;
    let mut content_type = String::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).is_err() || header == "\r\n" || header.is_empty() {
            break;
        }
        if let Some((k, v)) = header.split_once(':') {
            let v = v.trim();
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => length = v.parse().unwrap_or(0),
                "content-type" => content_type = v.to_owned(),
                "transfer-encoding" => chunked = v.eq_ignore_ascii_case("chunked"),
                _ => {}
            }
        }
    }
    let body = if chunked {
        read_chunked(&mut reader)
    } else {
        let mut body = vec![0u8; length];
        if reader.read_exact(&mut body).is_err() {
            return;
        }
        body
    };
    requests.lock().unwrap().push(Recorded {
        method: method.clone(),
        path: path.clone(),
        query,
        content_type,
        body,
    });
    let answer = answer.unwrap_or_else(|| {
        let id = path
            .split("/messages/")
            .nth(1)
            .map(str::to_owned)
            .unwrap_or_else(|| {
                *next_id += 1;
                next_id.to_string()
            });
        Answer::new(200, &format!(r#"{{"id": "{id}"}}"#))
    });
    let mut out = format!("HTTP/1.1 {} X\r\n", answer.status);
    out.push_str("Content-Type: application/json\r\n");
    for (k, v) in &answer.headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n{}",
        answer.body.len(),
        answer.body
    ));
    let mut stream = stream;
    let _ = stream.write_all(out.as_bytes());
    let _ = stream.flush();
}

fn read_chunked(reader: &mut BufReader<TcpStream>) -> Vec<u8> {
    let mut body = Vec::new();
    loop {
        let mut size = String::new();
        if reader.read_line(&mut size).is_err() {
            break;
        }
        let n = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
        if n == 0 {
            let mut end = String::new();
            let _ = reader.read_line(&mut end);
            break;
        }
        let mut chunk = vec![0u8; n + 2];
        if reader.read_exact(&mut chunk).is_err() {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body
}
