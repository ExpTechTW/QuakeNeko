//! FDSN web services (station, dataselect, event) over blocking HTTP.
//!
//! Every call blocks; the app runs them on worker threads. "No data"
//! answers (HTTP 204 or 404) give an empty `Vec`, other HTTP errors a
//! [`FdsnError::Http`] carrying the server's message.

use crate::{stationxml, text};
use qn_core::time::format_fdsn;
use qn_core::{Epoch, Nslc, Station, Trace};
use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// EarthScope (formerly IRIS DMC) web services — the default.
pub const EARTHSCOPE_FDSN: &str = "https://service.earthscope.org";
/// USGS ComCat, for `fdsnws-event` (EarthScope no longer serves events).
pub const USGS_FDSN: &str = "https://earthquake.usgs.gov";
/// The User-Agent sent with every request.
pub const USER_AGENT: &str = "QuakeNeko/0.1";

/// Body size limit for dataselect responses.
const DATA_LIMIT: u64 = 2 << 30;
/// Body size limit for metadata responses.
const META_LIMIT: u64 = 200 << 20;
/// Longest server message kept in [`FdsnError::Http`].
const MAX_MESSAGE: usize = 2000;
/// Maximum cached ETag entries kept per [`FdsnClient`] instance.
const ETAG_CACHE_CAP: usize = 256;
/// Maximum response body size cached for `If-None-Match` / `304 Not Modified`.
const ETAG_MAX_BODY: usize = 16 << 20;

/// Bodies are shared (`Arc`), so a lookup does not copy them.
#[derive(Default, Debug)]
struct EtagCache {
    entries: HashMap<String, (String, Arc<[u8]>)>,
    order: VecDeque<String>,
}

impl EtagCache {
    fn get(&self, key: &str) -> Option<(String, Arc<[u8]>)> {
        self.entries.get(key).cloned()
    }

    fn insert(&mut self, key: String, etag: String, body: Arc<[u8]>) {
        if etag.is_empty() || body.len() > ETAG_MAX_BODY {
            return;
        }
        if !self.entries.contains_key(&key) {
            if self.order.len() >= ETAG_CACHE_CAP
                && let Some(oldest) = self.order.pop_front()
            {
                self.entries.remove(&oldest);
            }
            self.order.push_back(key.clone());
        }
        self.entries.insert(key, (etag, body));
    }
}

/// Errors from the FDSN clients and parsers.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum FdsnError {
    /// The server answered with an error status (not 204/404).
    #[error("HTTP {status}: {message}")]
    Http { status: u16, message: String },
    /// Connection, TLS or timeout failure.
    #[error("transport error: {0}")]
    Transport(String),
    /// Malformed text-format response (line is 1-based).
    #[error("parse error on line {line}: {message}")]
    Parse { line: usize, message: String },
    /// Malformed StationXML.
    #[error("StationXML error: {0}")]
    Xml(String),
    /// Undecodable miniSEED from dataselect.
    #[error("miniSEED error: {0}")]
    Mseed(#[from] qn_mseed::MseedError),
    /// A query that cannot be sent (e.g. start after end).
    #[error("invalid query: {0}")]
    InvalidQuery(String),
}

/// Detail level of a station query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Network,
    Station,
    Channel,
    Response,
}

impl Level {
    /// The `level=` value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::Station => "station",
            Self::Channel => "channel",
            Self::Response => "response",
        }
    }
}

/// Geographic selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Area {
    /// Latitude/longitude rectangle, degrees.
    Rect {
        min_lat: f64,
        max_lat: f64,
        min_lon: f64,
        max_lon: f64,
    },
    /// Annulus around a point; radii in degrees of arc.
    Circle {
        lat: f64,
        lon: f64,
        min_radius: f64,
        max_radius: f64,
    },
}

/// Station-service query. Codes accept FDSN wildcards (`*`, `?`) and comma
/// lists; an empty location (`""` or `"--"`) is sent as `--`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StationQuery {
    pub network: Option<String>,
    pub station: Option<String>,
    pub location: Option<String>,
    pub channel: Option<String>,
    pub start: Option<Epoch>,
    pub end: Option<Epoch>,
    pub area: Option<Area>,
    pub include_restricted: Option<bool>,
}

/// Event ordering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderBy {
    Time,
    TimeAsc,
    Magnitude,
    MagnitudeAsc,
}

impl OrderBy {
    /// The `orderby=` value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Time => "time",
            Self::TimeAsc => "time-asc",
            Self::Magnitude => "magnitude",
            Self::MagnitudeAsc => "magnitude-asc",
        }
    }
}

/// Event-service query.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EventQuery {
    pub start: Option<Epoch>,
    pub end: Option<Epoch>,
    pub area: Option<Area>,
    /// km.
    pub min_depth: Option<f64>,
    /// km.
    pub max_depth: Option<f64>,
    pub min_magnitude: Option<f64>,
    pub max_magnitude: Option<f64>,
    pub magnitude_type: Option<String>,
    /// Note: USGS answers `eventid` queries in `format=text` with an empty
    /// body (checked 2026-11); prefer a time window there.
    pub event_id: Option<String>,
    pub catalog: Option<String>,
    pub contributor: Option<String>,
    pub limit: Option<u32>,
    pub order_by: Option<OrderBy>,
}

/// One line of a dataselect bulk request. Codes may contain wildcards.
#[derive(Clone, Debug, PartialEq)]
pub struct DataRequest {
    pub net: String,
    pub sta: String,
    pub loc: String,
    pub cha: String,
    pub start: Epoch,
    pub end: Epoch,
}

impl DataRequest {
    /// A request for the given codes and time window.
    pub fn new(net: &str, sta: &str, loc: &str, cha: &str, start: Epoch, end: Epoch) -> Self {
        Self {
            net: net.trim().to_string(),
            sta: sta.trim().to_string(),
            loc: loc.trim().to_string(),
            cha: cha.trim().to_string(),
            start,
            end,
        }
    }

    /// A request for one stream.
    pub fn from_nslc(n: &Nslc, start: Epoch, end: Epoch) -> Self {
        Self::new(&n.net, &n.sta, &n.loc, &n.cha, start, end)
    }
}

/// A dataselect answer together with the HTTP status it came with, so a
/// caller can tell "no data" (204 or 404) from an empty 200.
#[derive(Clone, Debug, PartialEq)]
pub struct DataselectReply {
    /// HTTP status: 200 (also for a body served from the ETag cache after
    /// a 304), 204 or 404 for "no data". An empty request list sends nothing
    /// and reports 204.
    pub status: u16,
    /// Decoded traces, merged per stream; empty unless `status` is 200.
    pub traces: Vec<Trace>,
}

/// One event from `format=text`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EventSummary {
    pub id: String,
    pub time: Epoch,
    pub lat: f64,
    pub lon: f64,
    /// km; `NaN` when the catalogue gives none.
    pub depth_km: f64,
    pub author: String,
    pub catalog: String,
    pub contributor: String,
    pub contributor_id: String,
    pub mag_type: String,
    pub magnitude: Option<f64>,
    pub mag_author: String,
    pub location_name: String,
}

/// Percent-encodes a query value, keeping `A-Z a-z 0-9 - . _ ~ * , :`.
fn encode_query_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~*,:".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn location_code(loc: &str) -> String {
    let l = loc.trim();
    if l.is_empty() {
        "--".to_string()
    } else {
        l.to_string()
    }
}

/// Ordered `key=value` pairs.
#[derive(Default)]
struct Params(Vec<(&'static str, String)>);

impl Params {
    fn add(&mut self, k: &'static str, v: impl ToString) {
        self.0.push((k, v.to_string()));
    }

    fn opt<T: ToString>(&mut self, k: &'static str, v: Option<T>) {
        if let Some(v) = v {
            self.add(k, v);
        }
    }

    fn time(&mut self, k: &'static str, v: Option<Epoch>) {
        self.opt(k, v.map(format_fdsn));
    }

    fn area(&mut self, a: Option<&Area>) {
        match a {
            Some(Area::Rect {
                min_lat,
                max_lat,
                min_lon,
                max_lon,
            }) => {
                self.add("minlatitude", min_lat);
                self.add("maxlatitude", max_lat);
                self.add("minlongitude", min_lon);
                self.add("maxlongitude", max_lon);
            }
            Some(Area::Circle {
                lat,
                lon,
                min_radius,
                max_radius,
            }) => {
                self.add("latitude", lat);
                self.add("longitude", lon);
                self.add("minradius", min_radius);
                self.add("maxradius", max_radius);
            }
            None => {}
        }
    }

    fn query(&self) -> String {
        self.0
            .iter()
            .map(|(k, v)| format!("{k}={}", encode_query_value(v)))
            .collect::<Vec<_>>()
            .join("&")
    }
}

/// Bulk POST body for dataselect: `NET STA LOC CHA START END` per line.
fn dataselect_body(reqs: &[DataRequest]) -> String {
    reqs.iter()
        .map(|r| {
            format!(
                "{} {} {} {} {} {}\n",
                r.net,
                r.sta,
                location_code(&r.loc),
                r.cha,
                format_fdsn(r.start),
                format_fdsn(r.end)
            )
        })
        .collect()
}

fn check_window(start: Option<Epoch>, end: Option<Epoch>) -> Result<(), FdsnError> {
    for t in [start, end].into_iter().flatten() {
        if !t.is_finite() {
            return Err(FdsnError::InvalidQuery(format!("time {t} is not finite")));
        }
    }
    if let (Some(s), Some(e)) = (start, end)
        && s > e
    {
        return Err(FdsnError::InvalidQuery(
            "start time is after end time".into(),
        ));
    }
    Ok(())
}

fn check_area(a: Option<&Area>) -> Result<(), FdsnError> {
    let vals: Vec<f64> = match a {
        Some(Area::Rect {
            min_lat,
            max_lat,
            min_lon,
            max_lon,
        }) => {
            if min_lat > max_lat {
                return Err(FdsnError::InvalidQuery(
                    "min latitude above max latitude".into(),
                ));
            }
            vec![*min_lat, *max_lat, *min_lon, *max_lon]
        }
        Some(Area::Circle {
            lat,
            lon,
            min_radius,
            max_radius,
        }) => {
            if min_radius > max_radius {
                return Err(FdsnError::InvalidQuery(
                    "min radius above max radius".into(),
                ));
            }
            vec![*lat, *lon, *min_radius, *max_radius]
        }
        None => vec![],
    };
    if vals.iter().any(|v| !v.is_finite()) {
        return Err(FdsnError::InvalidQuery("area values must be finite".into()));
    }
    Ok(())
}

/// Lossless text decoding: UTF-8 when valid, otherwise ISO-8859-1 (the
/// encoding StationXML from EarthScope declares).
fn decode_text(bytes: Vec<u8>) -> String {
    match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => e.into_bytes().iter().map(|&b| b as char).collect(),
    }
}

/// A blocking FDSN web-service client for one data centre.
#[derive(Clone, Debug)]
pub struct FdsnClient {
    base: String,
    agent: ureq::Agent,
    etags: Arc<Mutex<EtagCache>>,
}

fn make_agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .user_agent(USER_AGENT)
        .http_status_as_error(false)
        .build()
        .into()
}

impl FdsnClient {
    /// A client for `base_url` (e.g. [`EARTHSCOPE_FDSN`]); 60 s timeout.
    pub fn new(base_url: &str) -> Self {
        Self::new_with_timeout(base_url, Duration::from_secs(60))
    }

    /// A client for `base_url` with an overall per-request timeout. Builds
    /// one HTTP agent, where `new(..).with_timeout(..)` builds two.
    pub fn new_with_timeout(base_url: &str, timeout: Duration) -> Self {
        Self {
            base: base_url.trim().trim_end_matches('/').to_string(),
            agent: make_agent(timeout),
            etags: Arc::new(Mutex::new(EtagCache::default())),
        }
    }

    /// The same client with another overall per-request timeout.
    pub fn with_timeout(self, timeout: Duration) -> Self {
        Self {
            agent: make_agent(timeout),
            ..self
        }
    }

    /// Clears all cached `ETag` entries so subsequent requests fetch fresh
    /// payloads instead of reusing `304 Not Modified` responses.
    pub fn clear_etag_cache(&self) {
        let mut cache = self.etags.lock().unwrap_or_else(|e| e.into_inner());
        cache.entries.clear();
        cache.order.clear();
    }

    /// The base URL, without a trailing slash.
    pub fn base_url(&self) -> &str {
        &self.base
    }

    /// The `fdsnws-station` query URL.
    pub fn station_url(&self, q: &StationQuery, level: Level, format: &str) -> String {
        let mut p = Params::default();
        p.opt("network", q.network.as_ref());
        p.opt("station", q.station.as_ref());
        p.opt("location", q.location.as_deref().map(location_code));
        p.opt("channel", q.channel.as_ref());
        p.time("starttime", q.start);
        p.time("endtime", q.end);
        p.area(q.area.as_ref());
        p.opt("includerestricted", q.include_restricted);
        p.add("level", level.as_str());
        p.add("format", format);
        format!("{}/fdsnws/station/1/query?{}", self.base, p.query())
    }

    /// The `fdsnws-event` query URL (`format=text`).
    pub fn event_url(&self, q: &EventQuery) -> String {
        let mut p = Params::default();
        p.time("starttime", q.start);
        p.time("endtime", q.end);
        p.area(q.area.as_ref());
        p.opt("mindepth", q.min_depth);
        p.opt("maxdepth", q.max_depth);
        p.opt("minmagnitude", q.min_magnitude);
        p.opt("maxmagnitude", q.max_magnitude);
        p.opt("magnitudetype", q.magnitude_type.as_ref());
        p.opt("eventid", q.event_id.as_ref());
        p.opt("catalog", q.catalog.as_ref());
        p.opt("contributor", q.contributor.as_ref());
        p.opt("limit", q.limit);
        p.opt("orderby", q.order_by.map(OrderBy::as_str));
        p.add("format", "text");
        format!("{}/fdsnws/event/1/query?{}", self.base, p.query())
    }

    /// The `fdsnws-dataselect` bulk query URL.
    pub fn dataselect_url(&self) -> String {
        format!("{}/fdsnws/dataselect/1/query", self.base)
    }

    /// Stations with their channels (`level=channel`, text format), with
    /// sensitivity and units filled in.
    pub fn stations(&self, q: &StationQuery) -> Result<Vec<Station>, FdsnError> {
        self.station_text(q, Level::Channel)
    }

    /// Stations only (`level=station`, text format): coordinates and site name.
    pub fn station_list(&self, q: &StationQuery) -> Result<Vec<Station>, FdsnError> {
        self.station_text(q, Level::Station)
    }

    fn station_text(&self, q: &StationQuery, level: Level) -> Result<Vec<Station>, FdsnError> {
        check_window(q.start, q.end)?;
        check_area(q.area.as_ref())?;
        match self.get(&self.station_url(q, level, "text"), META_LIMIT)? {
            Some(body) => text::parse_station_text(&decode_text(body)),
            None => Ok(Vec::new()),
        }
    }

    /// Raw StationXML document from `fdsnws-station` (`level=response`, `format=xml`).
    pub fn responses_xml(&self, q: &StationQuery) -> Result<Option<String>, FdsnError> {
        check_window(q.start, q.end)?;
        check_area(q.area.as_ref())?;
        Ok(self
            .get(&self.station_url(q, Level::Response, "xml"), META_LIMIT)?
            .map(decode_text))
    }

    /// Stations, channels and responses from StationXML (`level=response`):
    /// sensitivity, units and the first analogue poles-and-zeros stage.
    pub fn responses(&self, q: &StationQuery) -> Result<Vec<Station>, FdsnError> {
        match self.responses_xml(q)? {
            Some(xml) => stationxml::parse_station_xml(&xml),
            None => Ok(Vec::new()),
        }
    }

    /// Raw miniSEED for a bulk request (empty when there is no data).
    pub fn dataselect_raw(&self, reqs: &[DataRequest]) -> Result<Vec<u8>, FdsnError> {
        Ok(self.dataselect_status(reqs)?.1.unwrap_or_default())
    }

    /// Waveforms for a bulk request with the HTTP status of the answer.
    pub fn dataselect_reply(&self, reqs: &[DataRequest]) -> Result<DataselectReply, FdsnError> {
        let (status, body) = self.dataselect_status(reqs)?;
        let traces = match body {
            Some(raw) => qn_mseed::read_traces(&raw)?,
            None => Vec::new(),
        };
        Ok(DataselectReply { status, traces })
    }

    /// Sends a bulk dataselect POST; the body is `None` for "no data".
    fn dataselect_status(&self, reqs: &[DataRequest]) -> Result<(u16, Option<Vec<u8>>), FdsnError> {
        if reqs.is_empty() {
            return Ok((204, None));
        }
        for r in reqs {
            check_window(Some(r.start), Some(r.end))?;
            if [&r.net, &r.sta, &r.cha]
                .iter()
                .any(|c| c.is_empty() || c.contains(char::is_whitespace))
                || r.loc.contains(char::is_whitespace)
            {
                return Err(FdsnError::InvalidQuery(format!(
                    "bad codes {}.{}.{}.{}",
                    r.net, r.sta, r.loc, r.cha
                )));
            }
        }
        let url = self.dataselect_url();
        let body = dataselect_body(reqs);
        let cache_key = format!("POST:{url}\n{body}");
        let cached = self
            .etags
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&cache_key);
        let mut req = self
            .agent
            .post(&url)
            .header("Accept-Encoding", "gzip")
            .header("Content-Type", "text/plain");
        if let Some((ref etag, _)) = cached {
            req = req.header("If-None-Match", etag);
        }
        let resp = req.send(&body);
        finish_with_status(
            resp,
            DATA_LIMIT,
            &self.etags,
            cache_key,
            cached.map(|(_, b)| b),
        )
    }

    /// Waveforms for a bulk request, decoded and merged per stream.
    pub fn dataselect(&self, reqs: &[DataRequest]) -> Result<Vec<Trace>, FdsnError> {
        let raw = self.dataselect_raw(reqs)?;
        Ok(qn_mseed::read_traces(&raw)?)
    }

    /// Events (`format=text`).
    pub fn events(&self, q: &EventQuery) -> Result<Vec<EventSummary>, FdsnError> {
        check_window(q.start, q.end)?;
        check_area(q.area.as_ref())?;
        match self.get(&self.event_url(q), META_LIMIT)? {
            Some(body) => text::parse_event_text(&decode_text(body)),
            None => Ok(Vec::new()),
        }
    }

    fn get(&self, url: &str, limit: u64) -> Result<Option<Vec<u8>>, FdsnError> {
        log::debug!("GET {url}");
        let cache_key = format!("GET:{url}");
        let cached = self
            .etags
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&cache_key);
        let mut req = self.agent.get(url).header("Accept-Encoding", "gzip");
        if let Some((ref etag, _)) = cached {
            req = req.header("If-None-Match", etag);
        }
        finish(
            req.call(),
            limit,
            &self.etags,
            cache_key,
            cached.map(|(_, b)| b),
        )
    }
}

/// Status handling shared by GET and POST: `None` means "no data".
/// Always records response `ETag` headers and resolves `304 Not Modified`
/// from the client's ETag cache.
fn finish(
    resp: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    limit: u64,
    etags: &Mutex<EtagCache>,
    cache_key: String,
    cached_body: Option<Arc<[u8]>>,
) -> Result<Option<Vec<u8>>, FdsnError> {
    finish_with_status(resp, limit, etags, cache_key, cached_body).map(|(_, body)| body)
}

/// [`finish`] that also returns the HTTP status. A body served from the
/// ETag cache after a 304 reports 200.
fn finish_with_status(
    resp: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    limit: u64,
    etags: &Mutex<EtagCache>,
    cache_key: String,
    cached_body: Option<Arc<[u8]>>,
) -> Result<(u16, Option<Vec<u8>>), FdsnError> {
    let mut resp = resp.map_err(|e| FdsnError::Transport(e.to_string()))?;
    let status = resp.status().as_u16();
    let etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if status == 304 {
        if let Some(body) = cached_body {
            let bytes = body.to_vec();
            if let Some(new_etag) = etag {
                etags
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(cache_key, new_etag, body);
            }
            return Ok((200, Some(bytes)));
        }
        return Ok((status, None));
    }
    let body = resp
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|e| FdsnError::Transport(e.to_string()));
    match status {
        200 => {
            let bytes = body?;
            // Skip the copy for bodies the cache would refuse anyway.
            if let Some(tag) = etag
                && bytes.len() <= ETAG_MAX_BODY
            {
                etags.lock().unwrap_or_else(|e| e.into_inner()).insert(
                    cache_key,
                    tag,
                    Arc::from(bytes.as_slice()),
                );
            }
            Ok((status, Some(bytes)))
        }
        204 | 404 => Ok((status, None)),
        _ => {
            let text = decode_text(body.unwrap_or_default());
            let mut message = text.trim().to_string();
            if message.len() > MAX_MESSAGE {
                let mut cut = MAX_MESSAGE;
                while !message.is_char_boundary(cut) {
                    cut -= 1;
                }
                message.truncate(cut);
            }
            Err(FdsnError::Http { status, message })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::time::from_ymdhms;

    #[test]
    fn query_value_encoding() {
        assert_eq!(encode_query_value("BH?"), "BH%3F");
        assert_eq!(encode_query_value("IU,TW"), "IU,TW");
        assert_eq!(encode_query_value("A*"), "A*");
        assert_eq!(
            encode_query_value("2024-04-02T23:58:09.000000"),
            "2024-04-02T23:58:09.000000"
        );
        assert_eq!(encode_query_value("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
        assert_eq!(location_code(""), "--");
        assert_eq!(location_code(" -- "), "--");
        assert_eq!(location_code("00"), "00");
    }

    #[test]
    fn body_and_requests() {
        let t0 = from_ymdhms(2024, 4, 2, 23, 58, 9.0);
        let reqs = [
            DataRequest::from_nslc(&Nslc::new("IU", "ANMO", "00", "BHZ"), t0, t0 + 60.5),
            DataRequest::new("TW", "*", "", "BH?", t0, t0 + 1.0),
        ];
        assert_eq!(
            dataselect_body(&reqs),
            "IU ANMO 00 BHZ 2024-04-02T23:58:09.000000 2024-04-02T23:59:09.500000\n\
             TW * -- BH? 2024-04-02T23:58:09.000000 2024-04-02T23:58:10.000000\n"
        );
        assert_eq!(dataselect_body(&[]), "");
    }

    #[test]
    fn validation() {
        assert!(check_window(Some(2.0), Some(1.0)).is_err());
        assert!(check_window(Some(f64::NAN), None).is_err());
        assert!(check_window(Some(1.0), Some(1.0)).is_ok());
        assert!(check_window(None, None).is_ok());
        let bad = Area::Rect {
            min_lat: 30.0,
            max_lat: 20.0,
            min_lon: 0.0,
            max_lon: 1.0,
        };
        assert!(check_area(Some(&bad)).is_err());
        let bad = Area::Circle {
            lat: 0.0,
            lon: 0.0,
            min_radius: 5.0,
            max_radius: 1.0,
        };
        assert!(check_area(Some(&bad)).is_err());
        let bad = Area::Circle {
            lat: f64::NAN,
            lon: 0.0,
            min_radius: 0.0,
            max_radius: 1.0,
        };
        assert!(check_area(Some(&bad)).is_err());
        assert!(check_area(None).is_ok());
    }

    #[test]
    fn etag_cache_skips_unusable_entries_and_evicts_oldest_first() {
        let mut c = EtagCache::default();
        c.insert("a".into(), String::new(), vec![1].into());
        assert!(c.get("a").is_none(), "empty tag");
        c.insert("a".into(), "e".into(), vec![0; ETAG_MAX_BODY + 1].into());
        assert!(c.get("a").is_none(), "oversize body");
        c.insert("a".into(), "e".into(), vec![7; ETAG_MAX_BODY].into());
        assert_eq!(c.get("a").unwrap().1.len(), ETAG_MAX_BODY);
        c.insert("a".into(), "e1".into(), vec![1, 2].into());
        // Unusable replacements leave the entry as it was.
        c.insert("a".into(), "e2".into(), vec![0; ETAG_MAX_BODY + 1].into());
        c.insert("a".into(), String::new(), vec![3].into());
        let (etag, body) = c.get("a").unwrap();
        assert_eq!((etag.as_str(), &*body), ("e1", &[1u8, 2][..]));

        for i in 0..ETAG_CACHE_CAP - 1 {
            c.insert(format!("k{i}"), "e".into(), vec![i as u8].into());
        }
        assert_eq!(
            (c.entries.len(), c.order.len()),
            (ETAG_CACHE_CAP, ETAG_CACHE_CAP)
        );
        // Replacing keeps the key's place in the eviction order.
        c.insert("a".into(), "e3".into(), vec![3].into());
        assert_eq!(c.entries.len(), ETAG_CACHE_CAP);
        c.insert("new".into(), "e".into(), vec![9].into());
        assert!(c.get("a").is_none(), "oldest evicted");
        assert_eq!(&*c.get("k0").unwrap().1, &[0u8][..]);
        assert_eq!(&*c.get("new").unwrap().1, &[9u8][..]);
        assert_eq!(
            (c.entries.len(), c.order.len()),
            (ETAG_CACHE_CAP, ETAG_CACHE_CAP)
        );
        c.insert("newer".into(), "e".into(), vec![10].into());
        assert!(c.get("k0").is_none());
        assert!(c.get("k1").is_some());
    }

    #[test]
    fn latin1_fallback() {
        assert_eq!(decode_text(b"caf\xc3\xa9".to_vec()), "café");
        assert_eq!(decode_text(b"caf\xe9".to_vec()), "café");
    }

    #[test]
    fn names() {
        assert_eq!(Level::Network.as_str(), "network");
        assert_eq!(Level::Response.as_str(), "response");
        assert_eq!(OrderBy::TimeAsc.as_str(), "time-asc");
        assert_eq!(OrderBy::MagnitudeAsc.as_str(), "magnitude-asc");
        let c = FdsnClient::new("https://example.org/ ").with_timeout(Duration::from_secs(5));
        assert_eq!(c.base_url(), "https://example.org");
        let c = FdsnClient::new_with_timeout(" https://example.org//", Duration::from_secs(5));
        assert_eq!(c.base_url(), "https://example.org");
        assert_eq!(
            c.dataselect_url(),
            "https://example.org/fdsnws/dataselect/1/query"
        );
    }
}
