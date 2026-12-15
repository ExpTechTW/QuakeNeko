//! History fetch report and source fallback.
//!
//! A history fetch asks each selected source for its stations. This module
//! keeps, per station, what every source answered (samples, no data, an
//! HTTP error, a transport failure or timeout, ...), plans which other
//! enabled FDSN source to try next for a station still without samples, and
//! builds the report the page shows next to the loaded summary.

use std::collections::{BTreeMap, BTreeSet};

use qn_core::{Epoch, StationId, Trace};
use qn_net::{DataRequest, FdsnClient, FdsnError};
use serde::{Deserialize, Serialize};

/// A single request window this short is not split again on HTTP 413, s.
const MIN_SPLIT_WINDOW_S: f64 = 60.0;
/// Longest error detail kept per attempt, in characters.
const MAX_DETAIL_CHARS: usize = 160;
/// Stations named in one log line before the rest are counted.
const LOG_STATIONS: usize = 8;

/// Another configured FDSN source the engine may try, in configured order,
/// for stations their chosen source could not serve.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryFallbackSource {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// FDSN base URL.
    pub endpoint: String,
}

/// What one source gave one station.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryOutcome {
    /// Samples inside the window.
    Ok,
    /// HTTP 204 or 404: the source has no data for the request.
    NoData,
    /// Any other HTTP error status.
    Http,
    /// Connection, TLS or I/O failure.
    Transport,
    /// The request ran out of time.
    Timeout,
    /// The source answered with data, but none inside the window.
    Empty,
    /// The station service lists no usable channels for the station.
    NoChannels,
    /// Anything else: an invalid endpoint, undecodable miniSEED, ...
    Error,
}

/// One source tried for one station.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HistoryAttempt {
    pub source_id: String,
    pub source_name: String,
    pub outcome: HistoryOutcome,
    /// HTTP status when the outcome came with one (`no_data`, `http`).
    pub status: Option<u16>,
    /// Short server message or error text; empty when there is none.
    pub detail: String,
}

/// A station that got no samples from the source it was chosen from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HistoryStationReport {
    pub station: StationId,
    /// Every source tried, in order; the last is `ok` when one delivered.
    pub attempts: Vec<HistoryAttempt>,
    /// Name of the fallback source that delivered; `None` when none did.
    pub loaded_from: Option<String>,
}

/// Outcome of a history fetch per selected station.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct HistoryReport {
    /// Selected stations.
    pub requested: usize,
    /// Stations with samples in the window, fallback included.
    pub loaded: usize,
    /// Stations loaded from a fallback source.
    pub via_fallback: usize,
    /// Stations without samples from any source.
    pub missing: usize,
    /// The stations loaded via fallback or missing, by code.
    pub stations: Vec<HistoryStationReport>,
}

impl HistoryReport {
    /// The one INFO line logged per fetch.
    pub fn summary_line(&self) -> String {
        format!(
            "history: {}/{} stations loaded, {} via fallback, {} without data",
            self.loaded, self.requested, self.via_fallback, self.missing
        )
    }
}

/// What a source answered for a station, per request that carried it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    /// The HTTP status of a dataselect answer: 200, 204 or 404.
    Status(u16),
    /// The request (or the station lookup) failed.
    Failed {
        outcome: HistoryOutcome,
        status: Option<u16>,
        detail: String,
    },
    /// The station service listed no usable channels for the station.
    NoChannels,
}

impl Answer {
    /// The answer for a failed FDSN request.
    pub(crate) fn from_fdsn(err: &FdsnError) -> Self {
        match err {
            FdsnError::Http { status, message } => Self::Failed {
                outcome: HistoryOutcome::Http,
                status: Some(*status),
                detail: short_detail(message),
            },
            FdsnError::Transport(msg) => Self::from_text(msg),
            other => Self::Failed {
                outcome: HistoryOutcome::Error,
                status: None,
                detail: short_detail(&other.to_string()),
            },
        }
    }

    /// The answer for a failure known only by its text (wave servers): a
    /// timeout when the text says so, else a transport failure.
    pub(crate) fn from_text(msg: &str) -> Self {
        let lower = msg.to_ascii_lowercase();
        let outcome = if lower.contains("timeout") || lower.contains("timed out") {
            HistoryOutcome::Timeout
        } else {
            HistoryOutcome::Transport
        };
        Self::Failed {
            outcome,
            status: None,
            detail: short_detail(msg),
        }
    }
}

/// Answers of one source, keyed by station.
#[derive(Clone, Debug, Default)]
pub(crate) struct Answers(BTreeMap<StationId, Vec<Answer>>);

impl Answers {
    pub(crate) fn note(&mut self, sid: StationId, answer: Answer) {
        self.0.entry(sid).or_default().push(answer);
    }

    pub(crate) fn merge(&mut self, other: Answers) {
        for (sid, list) in other.0 {
            self.0.entry(sid).or_default().extend(list);
        }
    }

    /// The attempt for `sid`: `ok` with samples, else the most telling
    /// answer: a failure (the last one), then no channels, then an empty
    /// 200, then no data (204/404). A station without any answer gets
    /// `error` with `fallback_error` when the whole source failed early
    /// (empty or invalid endpoint), else `empty`.
    pub(crate) fn attempt(
        &self,
        sid: &StationId,
        has_samples: bool,
        source: (&str, &str),
        fallback_error: Option<&str>,
    ) -> HistoryAttempt {
        let (source_id, source_name) = source;
        let make = |outcome, status, detail: String| HistoryAttempt {
            source_id: source_id.to_string(),
            source_name: source_name.to_string(),
            outcome,
            status,
            detail,
        };
        if has_samples {
            return make(HistoryOutcome::Ok, None, String::new());
        }
        let list = self.0.get(sid).map(Vec::as_slice).unwrap_or_default();
        if let Some(Answer::Failed {
            outcome,
            status,
            detail,
        }) = list
            .iter()
            .rev()
            .find(|a| matches!(a, Answer::Failed { .. }))
        {
            return make(*outcome, *status, detail.clone());
        }
        if list.contains(&Answer::NoChannels) {
            return make(HistoryOutcome::NoChannels, None, String::new());
        }
        if list.contains(&Answer::Status(200)) {
            return make(HistoryOutcome::Empty, Some(200), String::new());
        }
        if let Some(Answer::Status(status)) = list.iter().find(|a| matches!(a, Answer::Status(_))) {
            return make(HistoryOutcome::NoData, Some(*status), String::new());
        }
        match fallback_error {
            Some(err) => make(HistoryOutcome::Error, None, short_detail(err)),
            None => make(HistoryOutcome::Empty, None, String::new()),
        }
    }
}

/// Asks `fetch` for `chunk`, splitting it on HTTP 413: several channels in
/// two halves, a single channel's window in two halves while it is longer
/// than [`MIN_SPLIT_WINDOW_S`]. `done` gets each request that was not split
/// again with its answer, in request order (the first half first). An
/// empty chunk asks nothing.
pub(crate) fn dataselect_split<T>(
    chunk: &[DataRequest],
    fetch: &impl Fn(&[DataRequest]) -> Result<T, FdsnError>,
    done: &mut impl FnMut(&[DataRequest], Result<T, FdsnError>),
) {
    if chunk.is_empty() {
        return;
    }
    match fetch(chunk) {
        Err(FdsnError::Http { status: 413, .. }) if chunk.len() > 1 => {
            let mid = chunk.len() / 2;
            dataselect_split(&chunk[..mid], fetch, done);
            dataselect_split(&chunk[mid..], fetch, done);
        }
        Err(FdsnError::Http { status: 413, .. })
            if chunk.len() == 1 && (chunk[0].end - chunk[0].start) > MIN_SPLIT_WINDOW_S =>
        {
            let r = &chunk[0];
            let mid = r.start + (r.end - r.start) * 0.5;
            let first = DataRequest {
                end: mid,
                ..r.clone()
            };
            let second = DataRequest {
                start: mid,
                ..r.clone()
            };
            dataselect_split(&[first], fetch, done);
            dataselect_split(&[second], fetch, done);
        }
        answer => done(chunk, answer),
    }
}

/// Fetches one dataselect chunk for a history source, splitting on HTTP 413
/// as the monitor does ([`dataselect_split`]), and notes what each
/// requested station got. Logs a WARN for each request that failed or had
/// no data. Returns the last error text, if any.
pub(crate) fn fetch_chunk(
    client: &FdsnClient,
    source: &str,
    chunk: &[DataRequest],
    traces: &mut Vec<Trace>,
    answers: &mut Answers,
) -> Option<String> {
    let mut last = None;
    let fetch = |reqs: &[DataRequest]| client.dataselect_reply(reqs);
    dataselect_split(chunk, &fetch, &mut |reqs, answer| {
        let stations = || chunk_stations(reqs);
        match answer {
            Ok(reply) => {
                traces.extend(
                    reply
                        .traces
                        .into_iter()
                        .filter(|t| reqs.iter().any(|r| matches_request(r, t))),
                );
                if reply.status != 200 {
                    log::warn!(
                        "history: source {source}: POST {} answered no data (HTTP {}) for {}",
                        redact_url(&client.dataselect_url()),
                        reply.status,
                        station_list(&stations()),
                    );
                }
                for sid in stations() {
                    answers.note(sid, Answer::Status(reply.status));
                }
            }
            Err(err) => {
                log::warn!(
                    "history: source {source}: POST {} failed for {}: {err}",
                    redact_url(&client.dataselect_url()),
                    station_list(&stations()),
                );
                let answer = Answer::from_fdsn(&err);
                for sid in stations() {
                    answers.note(sid, answer.clone());
                }
                last = Some(err.to_string());
            }
        }
    });
    last
}

/// Whether trace `t` is the channel request `r` asked for.
pub(crate) fn matches_request(r: &DataRequest, t: &Trace) -> bool {
    r.net == t.nslc.net && r.sta == t.nslc.sta && r.loc == t.nslc.loc && r.cha == t.nslc.cha
}

fn chunk_stations(chunk: &[DataRequest]) -> Vec<StationId> {
    let set: BTreeSet<StationId> = chunk
        .iter()
        .map(|r| StationId {
            net: r.net.clone(),
            sta: r.sta.clone(),
        })
        .collect();
    set.into_iter().collect()
}

/// `NET.STA` codes for a log line, the first few named and the rest counted.
pub(crate) fn station_list(sids: &[StationId]) -> String {
    let mut out: Vec<String> = sids
        .iter()
        .take(LOG_STATIONS)
        .map(|s| format!("{}.{}", s.net, s.sta))
        .collect();
    if sids.len() > LOG_STATIONS {
        out.push(format!("+{} more", sids.len() - LOG_STATIONS));
    }
    out.join(", ")
}

/// Stations with at least one sample inside `[t0, t1]`.
pub(crate) fn stations_with_samples(traces: &[Trace], t0: Epoch, t1: Epoch) -> BTreeSet<StationId> {
    traces
        .iter()
        .filter(|t| !t.data.is_empty() && t.start < t1 && t.end_exclusive() > t0)
        .map(|t| t.nslc.station_id())
        .collect()
}

/// `scheme://host[:port]/path` of `url`, without user name, password,
/// query or fragment, for log lines.
pub(crate) fn redact_url(url: &str) -> String {
    let url = url.trim();
    let cut = url.find(['?', '#']).unwrap_or(url.len());
    let url = &url[..cut];
    let (scheme, rest) = match url.find("://") {
        Some(i) => (&url[..i + 3], &url[i + 3..]),
        None => ("", url),
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let host = authority.rsplit('@').next().unwrap_or(authority);
    format!("{scheme}{host}{path}")
}

fn short_detail(msg: &str) -> String {
    let line = msg
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.chars().count() <= MAX_DETAIL_CHARS {
        line.to_string()
    } else {
        let mut out: String = line.chars().take(MAX_DETAIL_CHARS).collect();
        out.push('…');
        out
    }
}

/// Identity of a source for "already tried" checks: the id when set, or
/// the base URL compared without credentials, case or trailing slashes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SourceKey {
    id: String,
    endpoint: String,
}

impl SourceKey {
    pub(crate) fn new(id: &str, endpoint: &str) -> Self {
        Self {
            id: id.trim().to_string(),
            endpoint: redact_url(endpoint)
                .trim_end_matches('/')
                .to_ascii_lowercase(),
        }
    }

    fn same(&self, other: &Self) -> bool {
        (!self.id.is_empty() && self.id == other.id)
            || (!self.endpoint.is_empty() && self.endpoint == other.endpoint)
    }
}

#[derive(Clone, Debug, Default)]
struct StationLedger {
    attempts: Vec<HistoryAttempt>,
    tried: Vec<SourceKey>,
    loaded: bool,
    via_fallback: bool,
}

/// Every selected station's attempts across one history fetch.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ledger {
    stations: BTreeMap<StationId, StationLedger>,
}

impl Ledger {
    pub(crate) fn is_empty(&self) -> bool {
        self.stations.is_empty()
    }

    /// Records what `source` gave `sid`. `fallback` marks a source tried
    /// because the chosen one gave nothing.
    pub(crate) fn record(
        &mut self,
        sid: StationId,
        source: SourceKey,
        attempt: HistoryAttempt,
        fallback: bool,
    ) {
        let entry = self.stations.entry(sid).or_default();
        if attempt.outcome == HistoryOutcome::Ok && !entry.loaded {
            entry.loaded = true;
            entry.via_fallback = fallback;
        }
        if !entry.tried.iter().any(|k| k.same(&source)) {
            entry.tried.push(source);
        }
        entry.attempts.push(attempt);
    }

    /// The next fallback round: every station still without samples goes
    /// to the first source in `fallbacks` (configured order) it has not tried.
    /// Pairs of (index into `fallbacks`, stations), by index.
    pub(crate) fn plan_round(
        &self,
        fallbacks: &[HistoryFallbackSource],
    ) -> Vec<(usize, Vec<StationId>)> {
        let keys: Vec<SourceKey> = fallbacks
            .iter()
            .map(|f| SourceKey::new(&f.id, &f.endpoint))
            .collect();
        let mut plan: BTreeMap<usize, Vec<StationId>> = BTreeMap::new();
        for (sid, entry) in &self.stations {
            if entry.loaded {
                continue;
            }
            let next = fallbacks.iter().zip(&keys).position(|(f, key)| {
                !f.endpoint.trim().is_empty() && !entry.tried.iter().any(|k| k.same(key))
            });
            if let Some(idx) = next {
                plan.entry(idx).or_default().push(sid.clone());
            }
        }
        plan.into_iter().collect()
    }

    /// The report: counts, and the stations loaded via fallback or missing.
    pub(crate) fn report(&self) -> HistoryReport {
        let mut report = HistoryReport {
            requested: self.stations.len(),
            ..HistoryReport::default()
        };
        for (sid, entry) in &self.stations {
            if entry.loaded {
                report.loaded += 1;
            } else {
                report.missing += 1;
            }
            if entry.loaded && !entry.via_fallback {
                continue;
            }
            if entry.via_fallback {
                report.via_fallback += 1;
            }
            let loaded_from = entry
                .attempts
                .iter()
                .find(|a| a.outcome == HistoryOutcome::Ok)
                .map(|a| a.source_name.clone());
            report.stations.push(HistoryStationReport {
                station: sid.clone(),
                attempts: entry.attempts.clone(),
                loaded_from: loaded_from.filter(|_| entry.via_fallback),
            });
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::Nslc;

    fn sid(net: &str, sta: &str) -> StationId {
        StationId {
            net: net.into(),
            sta: sta.into(),
        }
    }

    fn attempt(source: &str, outcome: HistoryOutcome) -> HistoryAttempt {
        HistoryAttempt {
            source_id: source.into(),
            source_name: format!("{source} name"),
            outcome,
            status: None,
            detail: String::new(),
        }
    }

    fn fallback(id: &str, endpoint: &str) -> HistoryFallbackSource {
        HistoryFallbackSource {
            id: id.into(),
            name: format!("{id} name"),
            endpoint: endpoint.into(),
        }
    }

    /// A local dataselect service: answers the `n`-th POST (from 0) with
    /// `reply(n, body)`, as long as the test runs.
    fn mock_dataselect(
        reply: impl Fn(usize, &str) -> (u16, Vec<u8>) + Send + 'static,
    ) -> FdsnClient {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().flatten().enumerate() {
                let mut stream = stream;
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let mut raw = Vec::new();
                let mut chunk = [0u8; 4096];
                let body = loop {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break String::new(),
                        Ok(k) => raw.extend_from_slice(&chunk[..k]),
                    }
                    let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    if raw.len() >= end + 4 + len {
                        break String::from_utf8_lossy(&raw[end + 4..end + 4 + len]).into_owned();
                    }
                };
                let (status, payload) = reply(n, &body);
                let head = format!(
                    "HTTP/1.1 {status} Reply\r\nContent-Type: application/vnd.fdsn.mseed\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&payload);
            }
        });
        FdsnClient::new(&format!("http://{addr}"))
    }

    fn mseed(sta: &str) -> Vec<u8> {
        let trace = Trace::new(Nslc::new("TW", sta, "", "BHZ"), 1000.0, 20.0, vec![1.0; 40]);
        qn_mseed::write_traces(&[trace], qn_mseed::Encoding::Float32, 512).unwrap()
    }

    /// HTTP 413 halves a chunk, then a single channel's window down to
    /// 60 s; every station gets what its own request got, and the error
    /// returned is the last one in request order.
    #[test]
    fn fetch_chunk_splits_on_http_413_and_returns_the_last_error() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let s04 = Arc::new(AtomicUsize::new(0));
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (s04_seen, log) = (Arc::clone(&s04), Arc::clone(&asked));
        let client = mock_dataselect(move |_, body| {
            let lines: Vec<&str> = body.lines().filter(|l| !l.trim().is_empty()).collect();
            log.lock().unwrap().push(lines.len());
            if lines.len() > 1 {
                return (413, b"too large".to_vec());
            }
            let line = lines.first().copied().unwrap_or("");
            if line.contains(" S01 ") {
                // Another station the request did not ask for is dropped.
                let mut both = mseed("S01");
                both.extend(mseed("S09"));
                (200, both)
            } else if line.contains(" S02 ") {
                (204, Vec::new())
            } else if line.contains(" S03 ") {
                (500, b"S03 broke".to_vec())
            } else {
                match s04_seen.fetch_add(1, Ordering::SeqCst) {
                    0 => (413, b"too large".to_vec()),
                    1 => (503, b"S04 early half".to_vec()),
                    _ => (204, Vec::new()),
                }
            }
        });
        let chunk: Vec<DataRequest> = ["S01", "S02", "S03", "S04"]
            .into_iter()
            .map(|sta| DataRequest::from_nslc(&Nslc::new("TW", sta, "", "BHZ"), 1000.0, 1100.0))
            .collect();
        let mut traces = Vec::new();
        let mut answers = Answers::default();
        let last = fetch_chunk(&client, "mock", &chunk, &mut traces, &mut answers);
        let last = last.expect("an error");
        assert!(last.contains("S04 early half"), "{last}");
        assert_eq!(*asked.lock().unwrap(), [4, 2, 1, 1, 2, 1, 1, 1, 1]);
        assert_eq!(s04.load(Ordering::SeqCst), 3, "whole, then two halves");
        let stas: Vec<&str> = traces.iter().map(|t| t.nslc.sta.as_str()).collect();
        assert_eq!(stas, ["S01"]);
        assert_eq!(answers.0[&sid("TW", "S01")], [Answer::Status(200)]);
        assert_eq!(answers.0[&sid("TW", "S02")], [Answer::Status(204)]);
        let failed = |status: u16, text: &str| Answer::Failed {
            outcome: HistoryOutcome::Http,
            status: Some(status),
            detail: text.into(),
        };
        assert_eq!(answers.0[&sid("TW", "S03")], [failed(500, "S03 broke")]);
        assert_eq!(
            answers.0[&sid("TW", "S04")],
            [failed(503, "S04 early half"), Answer::Status(204)]
        );
        assert_eq!(answers.0.len(), 4);

        // Nothing to ask: no request, no error.
        let before = asked.lock().unwrap().len();
        assert_eq!(
            fetch_chunk(&client, "mock", &[], &mut traces, &mut answers),
            None
        );
        assert_eq!(asked.lock().unwrap().len(), before);
    }

    #[test]
    fn redact_url_drops_credentials_query_and_fragment() {
        assert_eq!(
            redact_url("https://user:secret@fdsn.example.org:8080/fdsnws/station/1/query?net=TW#x"),
            "https://fdsn.example.org:8080/fdsnws/station/1/query"
        );
        assert_eq!(
            redact_url(" http://host/fdsnws/dataselect/1/query "),
            "http://host/fdsnws/dataselect/1/query"
        );
        assert_eq!(redact_url("https://a@b"), "https://b");
        assert_eq!(redact_url("host:18000"), "host:18000");
    }

    #[test]
    fn source_keys_match_by_id_or_normalised_endpoint() {
        let a = SourceKey::new("earthscope-tw-fdsn", "https://service.earthscope.org");
        assert!(a.same(&SourceKey::new("earthscope-tw-fdsn", "https://other")));
        assert!(a.same(&SourceKey::new("x", "HTTPS://service.earthscope.org/")));
        assert!(a.same(&SourceKey::new("", "https://u:p@service.earthscope.org")));
        assert!(!a.same(&SourceKey::new("x", "https://fdsn.example.org")));
        assert!(!SourceKey::new("", "").same(&SourceKey::new("", "")));
    }

    #[test]
    fn answers_pick_the_most_telling_reason() {
        let s = sid("TW", "NACB");
        let src = ("a", "A");
        let mut answers = Answers::default();
        assert_eq!(
            answers.attempt(&s, false, src, None).outcome,
            HistoryOutcome::Empty
        );
        let early = answers.attempt(&s, false, src, Some("invalid FDSN URL 'x'"));
        assert_eq!(early.outcome, HistoryOutcome::Error);
        assert_eq!(early.detail, "invalid FDSN URL 'x'");

        answers.note(s.clone(), Answer::Status(204));
        let none = answers.attempt(&s, false, src, None);
        assert_eq!(
            (none.outcome, none.status),
            (HistoryOutcome::NoData, Some(204))
        );

        answers.note(s.clone(), Answer::Status(200));
        assert_eq!(
            answers.attempt(&s, false, src, None).outcome,
            HistoryOutcome::Empty
        );

        answers.note(s.clone(), Answer::NoChannels);
        assert_eq!(
            answers.attempt(&s, false, src, None).outcome,
            HistoryOutcome::NoChannels
        );

        answers.note(
            s.clone(),
            Answer::from_fdsn(&FdsnError::Http {
                status: 500,
                message: "Internal error\nstack trace".into(),
            }),
        );
        let failed = answers.attempt(&s, false, src, None);
        assert_eq!(failed.outcome, HistoryOutcome::Http);
        assert_eq!(failed.status, Some(500));
        assert_eq!(failed.detail, "Internal error");
        assert_eq!(failed.source_id, "a");
        assert_eq!(failed.source_name, "A");

        let ok = answers.attempt(&s, true, src, None);
        assert_eq!((ok.outcome, ok.status), (HistoryOutcome::Ok, None));
    }

    #[test]
    fn transport_errors_tell_timeouts_apart() {
        let timeout = Answer::from_fdsn(&FdsnError::Transport("timeout: global".into()));
        assert!(matches!(
            timeout,
            Answer::Failed {
                outcome: HistoryOutcome::Timeout,
                ..
            }
        ));
        let refused = Answer::from_fdsn(&FdsnError::Transport("connection refused".into()));
        assert!(matches!(
            refused,
            Answer::Failed {
                outcome: HistoryOutcome::Transport,
                ..
            }
        ));
        let bad = Answer::from_fdsn(&FdsnError::InvalidQuery("bad codes".into()));
        assert!(matches!(
            bad,
            Answer::Failed {
                outcome: HistoryOutcome::Error,
                ..
            }
        ));
        let long = "x".repeat(500);
        let Answer::Failed { detail, .. } = Answer::from_text(&long) else {
            panic!()
        };
        assert_eq!(detail.chars().count(), MAX_DETAIL_CHARS + 1);
    }

    #[test]
    fn samples_must_fall_inside_the_window() {
        let n = Nslc::new("TW", "NACB", "", "BHZ");
        let inside = Trace::new(n.clone(), 100.0, 1.0, vec![1.0; 10]);
        let margin = Trace::new(Nslc::new("TW", "YULB", "", "BHZ"), 70.0, 1.0, vec![1.0; 30]);
        let empty = Trace::new(Nslc::new("TW", "SSLB", "", "BHZ"), 100.0, 1.0, Vec::new());
        let got = stations_with_samples(&[inside, margin, empty], 100.0, 200.0);
        assert_eq!(got.into_iter().collect::<Vec<_>>(), vec![sid("TW", "NACB")]);
    }

    #[test]
    fn fallback_rounds_follow_the_page_order_and_skip_tried_sources() {
        let fallbacks = [
            fallback("exptech-studio-fdsn", "https://fdsn.example.net"),
            fallback("earthscope-tw-fdsn", "https://service.earthscope.org"),
            fallback("empty", " "),
            fallback("geofon", "https://geofon.example.org"),
        ];
        let exptech = SourceKey::new("exptech-studio-fdsn", "https://fdsn.example.net");
        let earthscope = SourceKey::new("earthscope-tw-fdsn", "https://service.earthscope.org");
        let mut ledger = Ledger::default();
        // Chosen from ExpTech: one loaded, one failed.
        ledger.record(
            sid("TW", "SSLB"),
            exptech.clone(),
            attempt("exptech-studio-fdsn", HistoryOutcome::Ok),
            false,
        );
        ledger.record(
            sid("TW", "NACB"),
            exptech.clone(),
            attempt("exptech-studio-fdsn", HistoryOutcome::Http),
            false,
        );
        // Chosen from EarthScope: no data.
        ledger.record(
            sid("JP", "YOJ"),
            earthscope.clone(),
            attempt("earthscope-tw-fdsn", HistoryOutcome::NoData),
            false,
        );
        assert_eq!(
            ledger.plan_round(&fallbacks),
            vec![(0, vec![sid("JP", "YOJ")]), (1, vec![sid("TW", "NACB")])],
            "each missing station goes to the first source it has not tried"
        );

        ledger.record(
            sid("TW", "NACB"),
            earthscope,
            attempt("earthscope-tw-fdsn", HistoryOutcome::Ok),
            true,
        );
        ledger.record(
            sid("JP", "YOJ"),
            exptech,
            attempt("exptech-studio-fdsn", HistoryOutcome::Timeout),
            true,
        );
        assert_eq!(
            ledger.plan_round(&fallbacks),
            vec![(3, vec![sid("JP", "YOJ")])],
            "a blank endpoint is skipped"
        );
        ledger.record(
            sid("JP", "YOJ"),
            SourceKey::new("geofon", "https://geofon.example.org"),
            attempt("geofon", HistoryOutcome::NoData),
            true,
        );
        assert!(ledger.plan_round(&fallbacks).is_empty());

        let report = ledger.report();
        assert_eq!(
            (
                report.requested,
                report.loaded,
                report.via_fallback,
                report.missing
            ),
            (3, 2, 1, 1)
        );
        assert_eq!(report.stations.len(), 2, "SSLB loaded from its own source");
        let yoj = &report.stations[0];
        assert_eq!(yoj.station, sid("JP", "YOJ"));
        assert_eq!(yoj.loaded_from, None);
        let tried: Vec<&str> = yoj.attempts.iter().map(|a| a.source_id.as_str()).collect();
        assert_eq!(
            tried,
            ["earthscope-tw-fdsn", "exptech-studio-fdsn", "geofon"]
        );
        let nacb = &report.stations[1];
        assert_eq!(nacb.station, sid("TW", "NACB"));
        assert_eq!(nacb.loaded_from.as_deref(), Some("earthscope-tw-fdsn name"));
        assert_eq!(
            report.summary_line(),
            "history: 2/3 stations loaded, 1 via fallback, 1 without data"
        );
    }

    #[test]
    fn report_serialises_for_the_page() {
        let mut ledger = Ledger::default();
        let mut a = attempt("exptech-studio-fdsn", HistoryOutcome::NoData);
        a.status = Some(204);
        ledger.record(
            sid("TW", "NACB"),
            SourceKey::new("exptech-studio-fdsn", "https://fdsn.example.net"),
            a,
            false,
        );
        let json = serde_json::to_value(ledger.report()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "requested": 1,
                "loaded": 0,
                "via_fallback": 0,
                "missing": 1,
                "stations": [{
                    "station": { "net": "TW", "sta": "NACB" },
                    "attempts": [{
                        "source_id": "exptech-studio-fdsn",
                        "source_name": "exptech-studio-fdsn name",
                        "outcome": "no_data",
                        "status": 204,
                        "detail": ""
                    }],
                    "loaded_from": null
                }]
            })
        );
    }
}
