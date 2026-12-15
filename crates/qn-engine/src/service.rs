//! The running engine: one thread owns the [`ChannelStore`].
//!
//! Commands, SeedLink packets, finished FDSN jobs, analysis progress and a
//! short tick all arrive on channels. The tick is the only place that calls
//! [`ChannelStore::next_requests`]. Archive reads, `INFO STREAMS` and the
//! earthquake catalogue run on a small worker pool. Auto-pick, locate and
//! magnitudes share one other thread, so a long job cannot stall downloads
//! or the frames. Every "now" comes from the [`EngineClock`] passed to
//! [`Engine::spawn`] — [`qn_net::NetClock`] in the app, [`ManualClock`] in tests.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, unbounded};

use qn_core::{
    ChannelInfo, CmtSolution, Epoch, Event, Hypocenter, Magnitude, Nslc, Origin, Phase, Pick,
    Polarity, Station, StationId, Trace,
};
use qn_locate::LocateConfig;
use qn_magnitude::MagnitudeConfig;
use qn_net::{
    Area, DataRequest, EventQuery, EventSummary, FdsnClient, OrderBy, SeedLinkConfig, SeedLinkConn,
    SeedLinkEvent, SeedLinkHandle, StationQuery, StreamFilter, StreamInfo, StreamRequest,
    USGS_FDSN, WaveServerClient,
};
use qn_picker::{PhaseNet, PhaseNetConfig, Picker, StaLtaConfig, StaLtaPicker};
use qn_pipeline::autopick::{AutoPickConfig, PickControl, auto_pick_with};
use qn_pipeline::grouping::{GroupConfig, group_traces};
use qn_pipeline::locate::{locate_with_model, theoretical_arrivals};
use qn_pipeline::magnitude::{MagnitudeDiagnostic, compute_magnitudes_full};
use qn_pipeline::models::{ModelChoice, ModelRegistry, ResolvedModel, TableProgress};
use qn_pipeline::stations::StationIndex;
use qn_pipeline::workflow::AutoLocateConfig;
use qn_velocity::{BuildParams, BundledModel};

use crate::auto::{AutoContext, AutoWindow, integrate};
use crate::event::{
    AutoOutcome, ChannelFill, EditResult, EventSession, EventView, MessageView, PickMethod,
    Reference, RowUpdate, SCOPE_PICK_POST_S, SCOPE_PICK_PRE_S, Scope, TableView, WindowData,
    classify_window, file_safe_id, missing_message, nearest_station_channels, settled_count,
    with_all_components,
};
use crate::frame::ArrivalMark;
use crate::helicorder::{HelicorderSpec, Helicorders};
use crate::history::{
    Answer, Answers, HistoryAttempt, HistoryFallbackSource, HistoryReport, Ledger, SourceKey,
};
use crate::monitor::{
    AutoEventItem, CycleData, CycleJob, CycleKind, InFlight, MonitorCirclesView, MonitorJob,
    MonitorOutcome, MonitorPickItem, MonitorRuntime, MonitorScanView, MonitorSettings, MonitorView,
    ReplayPhase, VIEW_INTERVAL, collect_monitor_picks, cycle_traces, live_count, monitor_circles,
    monitor_instruments, new_replay, recent_picks, replay_requests, validate_replay,
};
use crate::saved::{ExportFormat, SavedEventsView};
use crate::store::{ChannelStore, Coverage, CoverageSpan, FetchError, FetchLimits, VisibleWindow};
use crate::time_axis::TimeView;
use crate::viewport::{
    DisplayOptions, RowKind, RowSpec, TimeWindow, ViewportSpec, Viewports, clamp_to_now,
};
use crate::workspace::Workspace;
use serde::{Deserialize, Serialize};

/// How long the catalogue looks back from now.
const CATALOG_SPAN_S: f64 = 7.0 * 86_400.0;
/// A successful catalogue is fetched again once it is this old.
const CATALOG_REFRESH_S: f64 = 300.0;
/// First retry after a failed catalogue fetch. Doubles up to [`CATALOG_BACKOFF_MAX_S`].
const CATALOG_BACKOFF_MIN_S: f64 = 30.0;
const CATALOG_BACKOFF_MAX_S: f64 = 300.0;
/// Scope before a catalogue origin.
const CATALOG_PRE_S: f64 = 30.0;
/// Scope after a catalogue origin.
const CATALOG_POST_S: f64 = 150.0;
/// A catalogue event's scope holds this many stations nearest the epicentre.
const CATALOG_STATIONS: usize = 10;
/// The engine's own viewport over the scope. It loads data; nothing draws it.
pub const SCOPE_VIEWPORT: &str = "analyze";

const DEFAULT_TICK: Duration = Duration::from_millis(200);
/// Progress notices are kept to this pace, except a stage change or a finished count.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Something the engine can ask for the current time. No sockets.
pub trait EngineClock: Send + Sync {
    fn now(&self) -> Epoch;
}

impl EngineClock for qn_net::NetClock {
    fn now(&self) -> Epoch {
        qn_net::NetClock::now(self)
    }
}

/// A clock tests set by hand. It never reads the wall clock.
#[derive(Debug)]
pub struct ManualClock {
    now: Mutex<Epoch>,
}

impl ManualClock {
    pub fn new(now: Epoch) -> Self {
        Self {
            now: Mutex::new(now),
        }
    }

    pub fn set(&self, now: Epoch) {
        *lock(&self.now) = now;
    }

    pub fn get(&self) -> Epoch {
        *lock(&self.now)
    }
}

impl EngineClock for ManualClock {
    fn now(&self) -> Epoch {
        self.get()
    }
}

/// Supported waveform acquisition protocols.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceProtocol {
    #[default]
    Seedlink,
    Fdsn,
    Winston,
    Earthworm,
}

fn default_true() -> bool {
    true
}

fn default_poll_secs() -> u64 {
    10
}

/// Configurable data source supporting SeedLink, FDSN Web Services, Winston
/// Wave Server (WWS), and Earthworm WaveServerV. Multiple sources may be
/// enabled simultaneously via [`EngineCommand::ConnectSources`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataSourceConfig {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub protocol: SourceProtocol,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Endpoint: `host:port` for SeedLink / Winston / Earthworm, or base URL for FDSN.
    #[serde(default)]
    pub endpoint: String,
    /// Optional paired FDSN base URL for StationXML metadata and archive backfill.
    #[serde(default)]
    pub fdsn: String,
    /// Legacy Taiwan discovery flag (`TW.*.*.BH?` + `IU.TATO.00.BH?`, with fallback).
    #[serde(default)]
    pub discover_taiwan: bool,
    /// Comma/space-separated NSLC wildcard filter (e.g. `TW.*.*.BH?, IU.TATO.00.BH?`).
    #[serde(default)]
    pub filter: String,
    /// Live poll interval in seconds for FDSN / Winston / Earthworm sources.
    #[serde(default = "default_poll_secs")]
    pub poll_secs: u64,
    /// Whether to use the SeedLink real-time stream on a SeedLink source.
    #[serde(default = "default_true")]
    pub use_seedlink: bool,
    /// Whether to use the paired FDSN endpoint for station metadata and archive backfill.
    #[serde(default = "default_true")]
    pub use_fdsn: bool,
    /// Explicit initial stream subscription (used when neither discovery nor filter is set).
    #[serde(default)]
    pub streams: Vec<Nslc>,
}

impl DataSourceConfig {
    /// EarthScope ring server and FDSN, with Taiwan discovery.
    pub fn taiwan() -> Self {
        Self {
            id: "earthscope-tw".into(),
            name: "EarthScope".into(),
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            endpoint: qn_net::DEFAULT_SEEDLINK.into(),
            fdsn: qn_net::EARTHSCOPE_FDSN.into(),
            discover_taiwan: true,
            filter: "TW.*.*.BH?, IU.TATO.00.BH?".into(),
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: true,
            streams: Vec::new(),
        }
    }

    /// Configured FDSN base URL ignoring the `use_fdsn` toggle (for probing/editing).
    pub fn configured_fdsn(&self) -> Option<&str> {
        let raw = match self.protocol {
            SourceProtocol::Fdsn => {
                if !self.endpoint.trim().is_empty() {
                    self.endpoint.trim()
                } else {
                    self.fdsn.trim()
                }
            }
            _ => self.fdsn.trim(),
        };
        (!raw.is_empty()).then_some(raw)
    }

    /// True when this SeedLink source should open a live SeedLink connection.
    /// Guarantees an enabled SeedLink source with no paired FDSN (or both flags
    /// off) still runs SeedLink instead of becoming a no-op.
    pub fn seedlink_enabled(&self) -> bool {
        if self.protocol != SourceProtocol::Seedlink {
            return false;
        }
        self.use_seedlink || self.fdsn.trim().is_empty() || !self.use_fdsn
    }

    /// True when this source should use FDSN for metadata and archive backfill.
    pub fn fdsn_enabled(&self) -> bool {
        match self.protocol {
            SourceProtocol::Fdsn => self.configured_fdsn().is_some(),
            SourceProtocol::Seedlink => self.use_fdsn && !self.fdsn.trim().is_empty(),
            SourceProtocol::Winston | SourceProtocol::Earthworm => {
                self.use_fdsn && !self.fdsn.trim().is_empty()
            }
        }
    }

    /// Effective FDSN base URL when FDSN is active on this source.
    pub fn effective_fdsn(&self) -> Option<&str> {
        self.fdsn_enabled()
            .then(|| self.configured_fdsn())
            .flatten()
    }

    /// Effective TCP `host:port` endpoint for SeedLink / Winston / Earthworm.
    pub fn effective_host(&self) -> String {
        let raw = self
            .endpoint
            .trim()
            .trim_start_matches("seedlink://")
            .trim_start_matches("slink://")
            .trim_start_matches("wws://")
            .trim_start_matches("winston://")
            .trim_start_matches("earthworm://")
            .trim_start_matches("ew://");
        if raw.is_empty() || raw.contains(':') {
            raw.to_string()
        } else {
            let port = match self.protocol {
                SourceProtocol::Seedlink => 18000,
                SourceProtocol::Winston | SourceProtocol::Earthworm => {
                    qn_net::DEFAULT_WAVESERVER_PORT
                }
                SourceProtocol::Fdsn => return raw.to_string(),
            };
            format!("{raw}:{port}")
        }
    }
}

impl From<SourceConfig> for DataSourceConfig {
    fn from(src: SourceConfig) -> Self {
        let id = src
            .name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        Self {
            id,
            name: src.name,
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            endpoint: src.seedlink,
            fdsn: src.fdsn,
            discover_taiwan: src.discover_taiwan,
            filter: String::new(),
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: true,
            streams: src.streams,
        }
    }
}

fn is_zero(v: &usize) -> bool {
    *v == 0
}

/// Per-source connection status reported to the UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SourceStatusView {
    pub id: String,
    pub name: String,
    pub protocol: SourceProtocol,
    pub endpoint: String,
    pub phase: String,
    pub detail: String,
    pub channels: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub streams: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub available_stations: usize,
}

/// One station advertised by connected SeedLink servers (`INFO STREAMS`),
/// enriched with coordinates and site name from FDSN or the global catalog.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AvailableServerStation {
    pub net: String,
    pub sta: String,
    pub name: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub channels: Vec<String>,
    pub subscribed: bool,
}

/// Result of a one-shot connection test for any supported protocol.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SourceTestResult {
    pub ok: bool,
    pub protocol: SourceProtocol,
    pub endpoint: String,
    pub channels: usize,
    pub stations: usize,
    pub detail: String,
}

/// Source descriptor used to discover queryable stations in History mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorySourceQuery {
    pub id: String,
    #[serde(default)]
    pub protocol: SourceProtocol,
    pub endpoint: String,
    #[serde(default)]
    pub filter: String,
}

/// Discovered stations for one configured history source.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HistorySourceCatalog {
    pub id: String,
    pub stations: Vec<Station>,
    pub error: Option<String>,
}

/// One source and its selected channels for a multi-source historical fetch.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryFetchTarget {
    /// The page's source id (e.g. `earthscope-tw-fdsn`), for the report and logs.
    #[serde(default)]
    pub id: String,
    /// The source's display name, for the report.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub protocol: SourceProtocol,
    pub endpoint: String,
    #[serde(default)]
    pub filter: String,
    #[serde(default)]
    pub channels: Vec<Nslc>,
}

fn keep_latest_station_epochs(mut stations: Vec<Station>, now: Epoch) -> Vec<Station> {
    for st in &mut stations {
        let mut by_key: BTreeMap<(String, String), ChannelInfo> = BTreeMap::new();
        for ch in st.channels.drain(..) {
            let key = (ch.loc.clone(), ch.cha.clone());
            let ch_active = ch.active_at(now);
            match by_key.get(&key) {
                Some(prev) => {
                    let prev_active = prev.active_at(now);
                    let better = (ch_active && !prev_active)
                        || (ch_active == prev_active && ch.start >= prev.start);
                    if better {
                        by_key.insert(key, ch);
                    }
                }
                None => {
                    by_key.insert(key, ch);
                }
            }
        }
        st.channels = by_key.into_values().collect();
    }
    stations.retain(|st| !st.channels.is_empty());
    stations.sort_by(|a, b| a.id.cmp(&b.id));
    stations
}

fn is_global_fdsn_archive(endpoint: &str) -> bool {
    let lower = endpoint.to_ascii_lowercase();
    const GLOBAL_HOSTS: &[&str] = &[
        "earthscope.org",
        "iris.edu",
        "gfz-potsdam.de",
        "gfz.de",
        "ethz.ch",
        "resif.fr",
        "ingv.it",
    ];
    GLOBAL_HOSTS.iter().any(|h| lower.contains(h))
}

fn taiwan_broadband_station_query(now: Epoch) -> StationQuery {
    StationQuery {
        channel: Some("BH?,HH?,SH?".into()),
        start: Some(now - 365.0 * 86_400.0),
        area: Some(Area::Rect {
            min_lat: 19.0,
            max_lat: 27.5,
            min_lon: 118.0,
            max_lon: 126.0,
        }),
        ..StationQuery::default()
    }
}

fn history_fdsn_queries(endpoint: &str, sf: &StreamFilter, now: Epoch) -> Vec<StationQuery> {
    if !sf.is_empty() {
        sf.to_station_queries()
    } else if is_global_fdsn_archive(endpoint) {
        vec![taiwan_broadband_station_query(now)]
    } else {
        vec![StationQuery::default()]
    }
}

fn discover_one_history_source(
    src: &HistorySourceQuery,
    timeout: Duration,
    now: Epoch,
) -> HistorySourceCatalog {
    let endpoint = src.endpoint.trim();
    if endpoint.is_empty() {
        return HistorySourceCatalog {
            id: src.id.clone(),
            stations: Vec::new(),
            error: Some("empty endpoint".into()),
        };
    }
    let sf = StreamFilter::parse(&src.filter);
    match src.protocol {
        SourceProtocol::Winston | SourceProtocol::Earthworm => {
            let client = WaveServerClient::new(endpoint).with_timeout(timeout);
            match client.menu() {
                Ok(entries) => {
                    let mut nslcs: Vec<Nslc> = entries
                        .into_iter()
                        .map(|e| e.nslc)
                        .filter(|n| {
                            if !sf.is_empty() {
                                sf.matches(n)
                            } else {
                                is_broadband_or_short(&n.cha)
                            }
                        })
                        .collect();
                    sort_unique(&mut nslcs);
                    let hints = if src.protocol == SourceProtocol::Winston {
                        client.winston_channels().unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    let stations = build_offline_stations(&nslcs, &HashMap::new(), &hints);
                    HistorySourceCatalog {
                        id: src.id.clone(),
                        stations: keep_latest_station_epochs(stations, now),
                        error: None,
                    }
                }
                Err(err) => HistorySourceCatalog {
                    id: src.id.clone(),
                    stations: Vec::new(),
                    error: Some(err.to_string()),
                },
            }
        }
        SourceProtocol::Fdsn | SourceProtocol::Seedlink => {
            if let Err(err) = validate_http_base_url(endpoint) {
                return HistorySourceCatalog {
                    id: src.id.clone(),
                    stations: Vec::new(),
                    error: Some(err),
                };
            }
            let client = FdsnClient::new(endpoint).with_timeout(timeout);
            let mut by_id: BTreeMap<StationId, Station> = BTreeMap::new();
            let mut last_err: Option<String> = None;
            let queries = history_fdsn_queries(endpoint, &sf, now);
            let mut batch: Vec<Result<Vec<Station>, qn_net::FdsnError>> = if queries.len() > 1 {
                std::thread::scope(|scope| {
                    let handles: Vec<_> = queries
                        .iter()
                        .map(|q| scope.spawn(|| client.stations(q)))
                        .collect();
                    handles
                        .into_iter()
                        .map(|h| {
                            h.join().unwrap_or_else(|_| {
                                Err(qn_net::FdsnError::InvalidQuery("query panicked".into()))
                            })
                        })
                        .collect()
                })
            } else {
                queries.iter().map(|q| client.stations(q)).collect()
            };
            // If an unfiltered query against an unknown large FDSN hub timed out
            // or exceeded the metadata cap, fall back to Taiwan-area broadband.
            if sf.is_empty()
                && !is_global_fdsn_archive(endpoint)
                && batch.iter().all(Result::is_err)
                && let Ok(fallback) = client.stations(&taiwan_broadband_station_query(now))
            {
                batch = vec![Ok(fallback)];
            }
            for res in batch {
                match res {
                    Ok(found) => {
                        for mut st in found {
                            if !sf.is_empty() {
                                let id = st.id.clone();
                                st.channels.retain(|ch| {
                                    sf.matches(&Nslc::new(&id.net, &id.sta, &ch.loc, &ch.cha))
                                });
                            }
                            if st.channels.is_empty() {
                                continue;
                            }
                            by_id
                                .entry(st.id.clone())
                                .and_modify(|existing| {
                                    if (!existing.lat.is_finite() || !existing.lon.is_finite())
                                        && st.lat.is_finite()
                                        && st.lon.is_finite()
                                    {
                                        existing.lat = st.lat;
                                        existing.lon = st.lon;
                                        existing.elev_m = st.elev_m;
                                    }
                                    if existing.name.is_empty() {
                                        existing.name = st.name.clone();
                                    }
                                    existing.channels.extend(st.channels.clone());
                                })
                                .or_insert(st);
                        }
                    }
                    Err(err) => last_err = Some(err.to_string()),
                }
            }
            let stations = keep_latest_station_epochs(by_id.into_values().collect(), now);
            let error = if stations.is_empty() { last_err } else { None };
            HistorySourceCatalog {
                id: src.id.clone(),
                stations,
                error,
            }
        }
    }
}

/// Discovers available stations concurrently across all configured history
/// sources so the History mode picker can select stations from multiple sources.
pub fn list_history_stations(
    sources: &[HistorySourceQuery],
    timeout: Duration,
) -> Vec<HistorySourceCatalog> {
    let now = now_unix_secs() as f64;
    std::thread::scope(|scope| {
        let handles: Vec<_> = sources
            .iter()
            .map(|src| scope.spawn(move || discover_one_history_source(src, timeout, now)))
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join().unwrap_or_else(|_| HistorySourceCatalog {
                    id: String::new(),
                    stations: Vec::new(),
                    error: Some("station discovery panicked".into()),
                })
            })
            .collect()
    })
}

fn pick_probe_channel(st: &Station) -> Option<&ChannelInfo> {
    const PREF: [&str; 4] = ["BHZ", "HHZ", "SHZ", "EHZ"];
    for want in PREF {
        if let Some(ch) = st.channels.iter().find(|c| c.cha == want) {
            return Some(ch);
        }
    }
    st.channels
        .iter()
        .find(|c| c.cha.ends_with('Z'))
        .or_else(|| st.channels.first())
}

fn lon_in_range(lon: f64, min_lon: f64, max_lon: f64, full_world: bool) -> bool {
    if full_world {
        return true;
    }
    if min_lon <= max_lon {
        lon >= min_lon && lon <= max_lon
    } else {
        lon >= min_lon || lon <= max_lon
    }
}

#[allow(clippy::too_many_arguments)]
fn probe_one_history_source(
    src: &HistorySourceQuery,
    min_lat: f64,
    max_lat: f64,
    min_lon: f64,
    max_lon: f64,
    t0: Epoch,
    t1: Epoch,
    timeout: Duration,
) -> HistorySourceCatalog {
    const MAX_PROBE_CANDIDATES: usize = 60;
    const PROBE_CHUNK: usize = 20;

    let endpoint = src.endpoint.trim();
    if endpoint.is_empty() {
        return HistorySourceCatalog {
            id: src.id.clone(),
            stations: Vec::new(),
            error: Some("empty endpoint".into()),
        };
    }

    let lo_lat = min_lat.min(max_lat).clamp(-90.0, 90.0);
    let hi_lat = min_lat.max(max_lat).clamp(-90.0, 90.0);
    let full_world = (max_lon - min_lon).abs() >= 359.5;
    let mid_lat = 0.5 * (lo_lat + hi_lat);
    let mid_lon = if full_world {
        0.0
    } else if min_lon <= max_lon {
        0.5 * (min_lon + max_lon)
    } else {
        let span = (180.0 - min_lon) + (max_lon + 180.0);
        let m = min_lon + 0.5 * span;
        if m > 180.0 { m - 360.0 } else { m }
    };
    let mid_t = 0.5 * (t0 + t1);

    match src.protocol {
        SourceProtocol::Winston | SourceProtocol::Earthworm => {
            let client = WaveServerClient::new(endpoint).with_timeout(timeout);
            let Ok(entries) = client.menu() else {
                return HistorySourceCatalog {
                    id: src.id.clone(),
                    stations: Vec::new(),
                    error: Some("menu query failed".into()),
                };
            };
            let mut by_id: HashMap<StationId, Station> = HashMap::new();
            if src.protocol == SourceProtocol::Winston
                && let Ok(meta) = client.winston_channels()
            {
                for st in meta {
                    by_id.insert(st.id.clone(), st);
                }
            }
            let mut active: HashMap<StationId, Station> = HashMap::new();
            for entry in entries {
                if entry.end < t0 || entry.start > t1 {
                    continue;
                }
                if !is_broadband_or_short(&entry.nslc.cha) {
                    continue;
                }
                let sid = entry.nslc.station_id();
                let st = active.entry(sid.clone()).or_insert_with(|| {
                    if let Some(meta) = by_id.get(&sid) {
                        Station {
                            id: sid.clone(),
                            lat: meta.lat,
                            lon: meta.lon,
                            elev_m: meta.elev_m,
                            name: meta.name.clone(),
                            channels: Vec::new(),
                        }
                    } else if let Some(g) = qn_net::lookup_global_station(&sid) {
                        g.to_station()
                    } else {
                        Station {
                            id: sid.clone(),
                            lat: f64::NAN,
                            lon: f64::NAN,
                            elev_m: 0.0,
                            name: String::new(),
                            channels: Vec::new(),
                        }
                    }
                });
                if !st
                    .channels
                    .iter()
                    .any(|c| c.loc == entry.nslc.loc && c.cha == entry.nslc.cha)
                {
                    st.channels.push(ChannelInfo {
                        loc: entry.nslc.loc,
                        cha: entry.nslc.cha,
                        rate: 0.0,
                        ..ChannelInfo::default()
                    });
                }
            }
            let mut stations: Vec<Station> = active
                .into_values()
                .filter(|st| {
                    st.lat.is_finite()
                        && st.lon.is_finite()
                        && st.lat >= lo_lat
                        && st.lat <= hi_lat
                        && lon_in_range(st.lon, min_lon, max_lon, full_world)
                })
                .collect();
            stations.sort_by(|a, b| a.id.net.cmp(&b.id.net).then(a.id.sta.cmp(&b.id.sta)));
            HistorySourceCatalog {
                id: src.id.clone(),
                stations,
                error: None,
            }
        }
        SourceProtocol::Fdsn | SourceProtocol::Seedlink => {
            if let Err(err) = validate_http_base_url(endpoint) {
                return HistorySourceCatalog {
                    id: src.id.clone(),
                    stations: Vec::new(),
                    error: Some(err),
                };
            }
            let client = FdsnClient::new(endpoint).with_timeout(timeout);
            let rects: Vec<(f64, f64)> = if full_world {
                vec![(-180.0, 180.0)]
            } else if min_lon <= max_lon {
                vec![(min_lon, max_lon)]
            } else {
                vec![(min_lon, 180.0), (-180.0, max_lon)]
            };

            let mut raw = Vec::new();
            let mut last_err: Option<String> = None;
            for (r_min_lon, r_max_lon) in rects {
                let mut q = StationQuery {
                    channel: Some("BH?,HH?,SH?,EH?".into()),
                    start: Some(t0),
                    end: Some(t1),
                    area: Some(Area::Rect {
                        min_lat: lo_lat,
                        max_lat: hi_lat,
                        min_lon: r_min_lon,
                        max_lon: r_max_lon,
                    }),
                    include_restricted: Some(false),
                    ..StationQuery::default()
                };
                let res = match client.stations(&q) {
                    Err(qn_net::FdsnError::Http {
                        status: 400 | 410, ..
                    }) => {
                        q.include_restricted = None;
                        client.stations(&q)
                    }
                    other => other,
                };
                match res {
                    Ok(found) => raw.extend(found),
                    Err(err) => last_err = Some(err.to_string()),
                }
            }

            let mut candidates: Vec<Station> = keep_latest_station_epochs(raw, mid_t)
                .into_iter()
                .filter(|st| {
                    st.lat.is_finite()
                        && st.lon.is_finite()
                        && !st.channels.is_empty()
                        && st.lat >= lo_lat
                        && st.lat <= hi_lat
                        && lon_in_range(st.lon, min_lon, max_lon, full_world)
                })
                .collect();

            if candidates.is_empty() {
                return HistorySourceCatalog {
                    id: src.id.clone(),
                    stations: Vec::new(),
                    error: last_err,
                };
            }

            // Keep candidates closest to the map centre so wide views stay fast.
            let cos_lat = mid_lat.to_radians().cos().abs().max(0.1);
            candidates.sort_by(|a, b| {
                let da = (a.lat - mid_lat).hypot((a.lon - mid_lon) * cos_lat);
                let db = (b.lat - mid_lat).hypot((b.lon - mid_lon) * cos_lat);
                da.total_cmp(&db)
            });
            candidates.truncate(MAX_PROBE_CANDIDATES);

            // Ground-truth 2-second dataselect POST probe: only stations that
            // actually return waveform samples inside `[t0, t1]` are kept.
            let probe_t0 = t0 + ((t1 - t0) * 0.25).min(60.0);
            let probe_t1 = (probe_t0 + 2.0).min(t1).max(probe_t0 + 1.0);
            let reqs: Vec<DataRequest> = candidates
                .iter()
                .filter_map(|st| {
                    let ch = pick_probe_channel(st)?;
                    let nslc = Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha);
                    Some(DataRequest::from_nslc(&nslc, probe_t0, probe_t1))
                })
                .collect();

            let verified_ids: HashSet<StationId> = std::thread::scope(|scope| {
                let handles: Vec<_> = reqs
                    .chunks(PROBE_CHUNK)
                    .map(|chunk| {
                        let c = client.clone();
                        scope.spawn(move || {
                            let mut ok = HashSet::new();
                            if let Ok(traces) = c.dataselect(chunk) {
                                for tr in traces {
                                    if !tr.data.is_empty() {
                                        ok.insert(tr.nslc.station_id());
                                    }
                                }
                            }
                            ok
                        })
                    })
                    .collect();
                let mut merged = HashSet::new();
                for h in handles {
                    if let Ok(part) = h.join() {
                        merged.extend(part);
                    }
                }
                merged
            });

            let mut verified: Vec<Station> = candidates
                .into_iter()
                .filter(|st| verified_ids.contains(&st.id))
                .collect();
            verified.sort_by(|a, b| a.id.net.cmp(&b.id.net).then(a.id.sta.cmp(&b.id.sta)));
            HistorySourceCatalog {
                id: src.id.clone(),
                stations: verified,
                error: None,
            }
        }
    }
}

/// Probes all configured history sources concurrently for stations inside
/// `[min_lat, max_lat]` × `[min_lon, max_lon]` that actually have waveform data
/// during `[t0, t1]` (verified via a lightweight 2 s bulk `dataselect` POST).
#[allow(clippy::too_many_arguments)]
pub fn probe_history_region(
    sources: &[HistorySourceQuery],
    min_lat: f64,
    max_lat: f64,
    min_lon: f64,
    max_lon: f64,
    t0: Epoch,
    t1: Epoch,
    timeout: Duration,
) -> Vec<HistorySourceCatalog> {
    if !(t0.is_finite() && t1.is_finite() && t1 > t0) {
        return sources
            .iter()
            .map(|s| HistorySourceCatalog {
                id: s.id.clone(),
                stations: Vec::new(),
                error: Some("invalid time range".into()),
            })
            .collect();
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = sources
            .iter()
            .map(|src| {
                scope.spawn(move || {
                    probe_one_history_source(
                        src, min_lat, max_lat, min_lon, max_lon, t0, t1, timeout,
                    )
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join().unwrap_or_else(|_| HistorySourceCatalog {
                    id: String::new(),
                    stations: Vec::new(),
                    error: Some("region probe panicked".into()),
                })
            })
            .collect()
    })
}

struct TargetProgress {
    stage: &'static str,
    /// A source tried for stations their chosen source could not serve.
    fallback: bool,
    started: Instant,
    work_started: Option<Instant>,
    last_advance: Option<Instant>,
    advances: u32,
    done: u32,
    total: u32,
    finished: bool,
}

impl TargetProgress {
    fn new(now: Instant) -> Self {
        Self {
            stage: "discovering",
            fallback: false,
            started: now,
            work_started: None,
            last_advance: None,
            advances: 0,
            done: 0,
            total: 0,
            finished: false,
        }
    }

    fn eta_at(&self, now: Instant) -> Option<f64> {
        if self.finished {
            return Some(0.0);
        }
        if self.total == 0 {
            return None;
        }
        if self.done >= self.total {
            return Some(0.0);
        }
        if self.done == 0 {
            return None;
        }
        let origin = self.work_started.unwrap_or(self.started);
        let elapsed = now.duration_since(origin).as_secs_f64();
        if elapsed < 0.25 {
            return None;
        }
        let remaining = f64::from(self.total - self.done);
        let since_last = self
            .last_advance
            .map_or(0.0, |t| now.duration_since(t).as_secs_f64());
        let elapsed_at_last = (elapsed - since_last).max(0.05);
        let base_eta = remaining / (f64::from(self.done) / elapsed_at_last);
        let avg_step = elapsed_at_last / f64::from(self.advances.max(1));
        let eta = if since_last <= avg_step {
            (base_eta - since_last).max(1.0)
        } else {
            remaining / (f64::from(self.done) / elapsed)
        };
        Some(eta.clamp(0.0, 3600.0))
    }
}

struct HistoryProgressState {
    started: Instant,
    targets: Vec<TargetProgress>,
    last_emit: Instant,
}

impl HistoryProgressState {
    fn stage_rank(stage: &str) -> u8 {
        match stage {
            "discovering" => 0,
            "waveforms" => 1,
            "responses" => 2,
            _ => 1,
        }
    }

    fn ensure_target(&mut self, idx: usize, now: Instant) -> &mut TargetProgress {
        while self.targets.len() <= idx {
            self.targets.push(TargetProgress::new(now));
        }
        &mut self.targets[idx]
    }

    fn snapshot(&self, now: Instant) -> HistoryProgressView {
        let elapsed_s = now.duration_since(self.started).as_secs_f64();
        let mut done: u32 = 0;
        let mut total: u32 = 0;
        let mut active_stage: Option<&'static str> = None;
        let mut fallback_stage: &'static str = "discovering";
        let mut any_unfinished = false;
        let mut retrying = false;
        let mut any_unknown_eta = false;
        let mut max_eta: f64 = 0.0;

        for t in &self.targets {
            done = done.saturating_add(t.done);
            total = total.saturating_add(t.total);
            if Self::stage_rank(t.stage) > Self::stage_rank(fallback_stage) {
                fallback_stage = t.stage;
            }
            if !t.finished {
                any_unfinished = true;
                retrying |= t.fallback;
                active_stage = Some(match active_stage {
                    Some(cur) if Self::stage_rank(cur) <= Self::stage_rank(t.stage) => cur,
                    _ => t.stage,
                });
                match t.eta_at(now) {
                    Some(eta) => {
                        if eta > max_eta {
                            max_eta = eta;
                        }
                    }
                    None => {
                        any_unknown_eta = true;
                    }
                }
            }
        }

        // Fallback sources run only after every chosen source finished.
        let stage = if retrying {
            "fallback"
        } else {
            active_stage.unwrap_or(fallback_stage)
        };
        let eta_s = if !any_unfinished && total > 0 {
            Some(0.0)
        } else if any_unfinished && !any_unknown_eta {
            Some(max_eta.clamp(0.0, 3600.0))
        } else {
            None
        };
        HistoryProgressView {
            stage: stage.into(),
            done,
            total,
            elapsed_s,
            eta_s,
        }
    }
}

#[derive(Clone)]
struct HistoryProgressTracker {
    seq: u64,
    t0: Epoch,
    t1: Epoch,
    tx: Sender<JobOut>,
    inner: Arc<std::sync::Mutex<HistoryProgressState>>,
}

impl HistoryProgressTracker {
    fn new(seq: u64, t0: Epoch, t1: Epoch, tx: Sender<JobOut>) -> Self {
        let now = Instant::now();
        let tracker = Self {
            seq,
            t0,
            t1,
            tx,
            inner: Arc::new(std::sync::Mutex::new(HistoryProgressState {
                started: now,
                targets: Vec::new(),
                last_emit: now - Duration::from_secs(1),
            })),
        };
        tracker.emit_locked(true);
        tracker
    }

    fn init_targets(&self, count: usize) {
        if let Ok(mut st) = self.inner.lock() {
            let now = Instant::now();
            st.targets = (0..count).map(|_| TargetProgress::new(now)).collect();
            drop(st);
            self.emit_locked(true);
        }
    }

    /// Adds `count` fallback targets after the existing ones and returns
    /// the index of the first.
    fn add_fallback_targets(&self, count: usize) -> usize {
        let Ok(mut st) = self.inner.lock() else {
            return 0;
        };
        let now = Instant::now();
        let base = st.targets.len();
        st.targets.extend((0..count).map(|_| TargetProgress {
            fallback: true,
            ..TargetProgress::new(now)
        }));
        drop(st);
        self.emit_locked(true);
        base
    }

    fn add_work(&self, target_idx: usize, stage: &'static str, units: u32) {
        if let Ok(mut st) = self.inner.lock() {
            let now = Instant::now();
            let t = st.ensure_target(target_idx, now);
            let changed =
                HistoryProgressState::stage_rank(stage) > HistoryProgressState::stage_rank(t.stage);
            if changed {
                t.stage = stage;
            }
            if t.work_started.is_none() && units > 0 {
                t.work_started = Some(now);
            }
            t.total = t.total.saturating_add(units);
            drop(st);
            self.emit_locked(changed || units > 0);
        }
    }

    fn advance(&self, target_idx: usize, stage: &'static str, delta: u32) {
        if let Ok(mut st) = self.inner.lock() {
            let now = Instant::now();
            let t = st.ensure_target(target_idx, now);
            let changed =
                HistoryProgressState::stage_rank(stage) > HistoryProgressState::stage_rank(t.stage);
            if changed {
                t.stage = stage;
            }
            if t.work_started.is_none() {
                t.work_started = Some(now);
            }
            t.done = t
                .done
                .saturating_add(delta)
                .min(t.total.max(t.done + delta));
            if delta > 0 {
                t.last_advance = Some(now);
                t.advances = t.advances.saturating_add(1);
            }
            let finished = t.total > 0 && t.done >= t.total;
            drop(st);
            self.emit_locked(changed || finished);
        }
    }

    fn finish_target(&self, target_idx: usize) {
        if let Ok(mut st) = self.inner.lock() {
            let now = Instant::now();
            let t = st.ensure_target(target_idx, now);
            t.finished = true;
            if t.done < t.total {
                t.done = t.total;
            }
            drop(st);
            self.emit_locked(true);
        }
    }

    /// Periodic 1 s heartbeat so elapsed time and ETA recalculate continuously
    /// even while a slow FDSN HTTP chunk is in flight.
    fn tick(&self) {
        self.emit_locked(true);
    }

    fn emit_locked(&self, force: bool) {
        let Ok(mut st) = self.inner.lock() else {
            return;
        };
        let now = Instant::now();
        if !force && now.duration_since(st.last_emit) < Duration::from_millis(100) {
            return;
        }
        st.last_emit = now;
        let progress = st.snapshot(now);
        let _ = self.tx.send(JobOut::HistoryProgress {
            seq: self.seq,
            t0: self.t0,
            t1: self.t1,
            progress,
        });
    }
}

/// What one history source returned: traces, station metadata, and one
/// attempt per station it was asked for, in code order.
struct TargetFetch {
    traces: Result<Vec<Trace>, String>,
    stations: Vec<Station>,
    attempts: Vec<(StationId, HistoryAttempt)>,
}

/// The id a history source goes by in log lines: its page id, else its
/// endpoint without credentials.
fn history_source_label(target: &HistoryFetchTarget) -> String {
    if target.id.trim().is_empty() {
        crate::history::redact_url(&target.endpoint)
    } else {
        target.id.trim().to_string()
    }
}

fn fetch_one_history_target(
    target_idx: usize,
    target: &HistoryFetchTarget,
    timeout: Duration,
    t0: Epoch,
    t1: Epoch,
    tracker: Option<&HistoryProgressTracker>,
) -> TargetFetch {
    let mut answers = Answers::default();
    let (traces, stations) =
        fetch_history_waveforms(target_idx, target, timeout, t0, t1, tracker, &mut answers);
    let with_samples = match &traces {
        Ok(list) => crate::history::stations_with_samples(list, t0, t1),
        Err(_) => BTreeSet::new(),
    };
    let early_error = traces.as_ref().err().map(String::as_str);
    let requested: BTreeSet<StationId> = target.channels.iter().map(Nslc::station_id).collect();
    let label = history_source_label(target);
    let name = if target.name.trim().is_empty() {
        label.as_str()
    } else {
        target.name.trim()
    };
    let attempts = requested
        .into_iter()
        .map(|sid| {
            let attempt = answers.attempt(
                &sid,
                with_samples.contains(&sid),
                (&label, name),
                early_error,
            );
            (sid, attempt)
        })
        .collect();
    TargetFetch {
        traces,
        stations,
        attempts,
    }
}

/// Fetches one source's waveforms for a history window and notes in
/// `answers` what each requested station got.
fn fetch_history_waveforms(
    target_idx: usize,
    target: &HistoryFetchTarget,
    timeout: Duration,
    t0: Epoch,
    t1: Epoch,
    tracker: Option<&HistoryProgressTracker>,
    answers: &mut Answers,
) -> (Result<Vec<Trace>, String>, Vec<Station>) {
    const HISTORY_MARGIN_S: f64 = 30.0;
    const FDSN_DATASELECT_CHUNK: usize = 6;
    const FDSN_DATASELECT_CONCURRENCY: usize = 4;

    let endpoint = target.endpoint.trim();
    if endpoint.is_empty() {
        return (Err("empty history source endpoint".into()), Vec::new());
    }
    let source = history_source_label(target);
    let sf = StreamFilter::parse(&target.filter);
    match target.protocol {
        SourceProtocol::Winston | SourceProtocol::Earthworm => {
            let client = WaveServerClient::new(endpoint).with_timeout(timeout);
            let list = if !target.channels.is_empty() {
                target.channels.clone()
            } else {
                match client.menu() {
                    Ok(entries) => {
                        let mut found: Vec<Nslc> = entries
                            .into_iter()
                            .map(|e| e.nslc)
                            .filter(|n| {
                                if !sf.is_empty() {
                                    sf.matches(n)
                                } else {
                                    is_broadband_or_short(&n.cha)
                                }
                            })
                            .collect();
                        sort_unique(&mut found);
                        found.truncate(60);
                        found
                    }
                    Err(_) => sf.exact_nslcs(),
                }
            };
            if let Some(tr) = tracker {
                tr.add_work(target_idx, "waveforms", list.len() as u32);
            }
            let mut all = Vec::new();
            let mut last_err = None;
            for n in &list {
                match client.get_raw(n, t0 - HISTORY_MARGIN_S, t1 + HISTORY_MARGIN_S) {
                    Ok(mut traces) => {
                        all.append(&mut traces);
                        answers.note(n.station_id(), Answer::Status(200));
                    }
                    Err(err) => {
                        log::warn!(
                            "history: source {source}: wave server request for {n} failed: {err}"
                        );
                        answers.note(n.station_id(), Answer::from_text(&err.to_string()));
                        last_err = Some(err.to_string());
                    }
                }
                if let Some(tr) = tracker {
                    tr.advance(target_idx, "waveforms", 1);
                }
            }
            let traces = if all.is_empty() {
                match last_err {
                    Some(err) => Err(err),
                    None => Ok(all),
                }
            } else {
                Ok(all)
            };
            let stations = if target.protocol == SourceProtocol::Winston {
                client.winston_channels().unwrap_or_default()
            } else {
                Vec::new()
            };
            (traces, stations)
        }
        SourceProtocol::Fdsn | SourceProtocol::Seedlink => {
            if let Err(err) = validate_http_base_url(endpoint) {
                return (Err(err), Vec::new());
            }
            let client = FdsnClient::new(endpoint).with_timeout(timeout);
            let mut stations = Vec::new();
            let list = if !target.channels.is_empty() {
                let mut concrete = Vec::new();
                let mut wildcards: Vec<StationId> = Vec::new();
                for n in &target.channels {
                    if n.cha == "*" || n.cha.contains('*') || n.cha.contains('?') {
                        let sid = n.station_id();
                        if !wildcards.contains(&sid) {
                            wildcards.push(sid);
                        }
                    } else {
                        concrete.push(n.clone());
                    }
                }
                if !wildcards.is_empty() {
                    let mut nets: Vec<String> = wildcards.iter().map(|s| s.net.clone()).collect();
                    nets.sort();
                    nets.dedup();
                    let mut stas: Vec<String> = wildcards.iter().map(|s| s.sta.clone()).collect();
                    stas.sort();
                    stas.dedup();
                    let q_window = StationQuery {
                        network: Some(nets.join(",")),
                        station: Some(stas.join(",")),
                        channel: Some("BH?,HH?,SH?,EH?".into()),
                        start: Some(t0 - HISTORY_MARGIN_S),
                        end: Some(t1 + HISTORY_MARGIN_S),
                        ..StationQuery::default()
                    };
                    // The last lookup error stands only when no later
                    // lookup answered.
                    let mut lookup_err: Option<qn_net::FdsnError> = None;
                    let mut lookup = |q: &StationQuery| match client.stations(q) {
                        Ok(found) => {
                            lookup_err = None;
                            found
                        }
                        Err(err) => {
                            log::warn!(
                                "history: source {source}: GET {} failed for {}: {err}",
                                crate::history::redact_url(&client.station_url(
                                    q,
                                    qn_net::Level::Channel,
                                    "text"
                                )),
                                crate::history::station_list(&wildcards),
                            );
                            lookup_err = Some(err);
                            Vec::new()
                        }
                    };
                    let mut found = lookup(&q_window);
                    if found.is_empty() {
                        let q_any = StationQuery {
                            network: Some(nets.join(",")),
                            station: Some(stas.join(",")),
                            channel: Some("BH?,HH?,SH?,EH?".into()),
                            ..StationQuery::default()
                        };
                        found = lookup(&q_any);
                    }
                    let mid = 0.5 * (t0 + t1);
                    let active = keep_latest_station_epochs(found, mid);
                    for sid in &wildcards {
                        let mut resolved = false;
                        for st in active.iter().filter(|st| st.id == *sid) {
                            for ch in &st.channels {
                                concrete.push(Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha));
                                resolved = true;
                            }
                        }
                        if !resolved {
                            let answer = match &lookup_err {
                                Some(err) => Answer::from_fdsn(err),
                                None => Answer::NoChannels,
                            };
                            answers.note(sid.clone(), answer);
                        }
                    }
                    stations.extend(active);
                }
                sort_unique(&mut concrete);
                concrete
            } else {
                let mut discovered = Vec::new();
                let now = now_unix_secs() as f64;
                let queries = history_fdsn_queries(endpoint, &sf, now);
                for q in queries {
                    if let Ok(found) = client.stations(&q) {
                        let active = keep_latest_station_epochs(found, now);
                        for st in &active {
                            for ch in &st.channels {
                                let n = Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha);
                                if sf.is_empty() || sf.matches(&n) {
                                    discovered.push(n);
                                }
                            }
                        }
                        stations.extend(active);
                    }
                }
                if discovered.is_empty() {
                    discovered = if !sf.is_empty() {
                        sf.exact_nslcs()
                    } else {
                        taiwan_fallback_streams()
                    };
                }
                sort_unique(&mut discovered);
                discovered.truncate(120);
                discovered
            };
            let reqs: Vec<DataRequest> = list
                .iter()
                .map(|n| DataRequest::from_nslc(n, t0 - HISTORY_MARGIN_S, t1 + HISTORY_MARGIN_S))
                .collect();
            if let Some(tr) = tracker {
                tr.add_work(target_idx, "waveforms", reqs.len() as u32);
            }
            let chunks: Vec<&[DataRequest]> = reqs.chunks(FDSN_DATASELECT_CHUNK).collect();
            let workers = chunks.len().clamp(1, FDSN_DATASELECT_CONCURRENCY);
            let mut all_traces = Vec::new();
            let mut last_err = None;
            if workers <= 1 {
                for chunk in chunks {
                    let mut got = Vec::new();
                    let err =
                        crate::history::fetch_chunk(&client, &source, chunk, &mut got, answers);
                    all_traces.append(&mut got);
                    if err.is_some() {
                        last_err = err;
                    }
                    if let Some(tr) = tracker {
                        tr.advance(target_idx, "waveforms", chunk.len() as u32);
                    }
                }
            } else {
                let next_idx = AtomicUsize::new(0);
                type Part = (Vec<Trace>, Option<String>, Answers);
                let part_results: Vec<Part> = std::thread::scope(|scope| {
                    let next_idx = &next_idx;
                    let chunks = &chunks;
                    let client = &client;
                    let source = &source;
                    let handles: Vec<_> = (0..workers)
                        .map(|_| {
                            scope.spawn(move || {
                                let mut local_traces = Vec::new();
                                let mut local_err = None;
                                let mut local_answers = Answers::default();
                                loop {
                                    let i = next_idx.fetch_add(1, Ordering::Relaxed);
                                    let Some(chunk) = chunks.get(i) else {
                                        break;
                                    };
                                    let mut got = Vec::new();
                                    let err = crate::history::fetch_chunk(
                                        client,
                                        source,
                                        chunk,
                                        &mut got,
                                        &mut local_answers,
                                    );
                                    local_traces.append(&mut got);
                                    if err.is_some() {
                                        local_err = err;
                                    }
                                    if let Some(tr) = tracker {
                                        tr.advance(target_idx, "waveforms", chunk.len() as u32);
                                    }
                                }
                                (local_traces, local_err, local_answers)
                            })
                        })
                        .collect();
                    handles
                        .into_iter()
                        .map(|h| {
                            h.join().unwrap_or_else(|_| {
                                (
                                    Vec::new(),
                                    Some("history fetch worker panicked".into()),
                                    Answers::default(),
                                )
                            })
                        })
                        .collect()
                });
                for (mut traces, err, part_answers) in part_results {
                    all_traces.append(&mut traces);
                    answers.merge(part_answers);
                    if err.is_some() {
                        last_err = err;
                    }
                }
            }
            let traces = if all_traces.is_empty() {
                match last_err {
                    Some(err) => Err(err),
                    None => Ok(all_traces),
                }
            } else {
                Ok(all_traces)
            };
            if stations.is_empty()
                && let Some(q) = station_query_for(&list)
            {
                let now = now_unix_secs() as f64;
                stations = keep_latest_station_epochs(client.stations(&q).unwrap_or_default(), now);
            }
            if let Ok(ref fetched_traces) = traces
                && !fetched_traces.is_empty()
            {
                let mut trace_nslcs: Vec<Nslc> =
                    fetched_traces.iter().map(|tr| tr.nslc.clone()).collect();
                sort_unique(&mut trace_nslcs);
                let resp_stations = fetch_and_cache_fdsn_responses(
                    target_idx,
                    &client,
                    endpoint,
                    &trace_nslcs,
                    t0 - HISTORY_MARGIN_S,
                    t1 + HISTORY_MARGIN_S,
                    tracker,
                );
                merge_station_responses(&mut stations, resp_stations);
            }
            (traces, stations)
        }
    }
}

/// Queries FDSN `level=response` StationXML for any channels in `channels`
/// that do not yet have an active epoch in the local SQLite response store at
/// `0.5 * (t0 + t1)`, caches all multi-stage epochs into SQLite (without
/// overwriting user-imported epochs), and returns parsed `Station` PAZ metadata.
fn fetch_and_cache_fdsn_responses(
    target_idx: usize,
    client: &FdsnClient,
    endpoint: &str,
    channels: &[Nslc],
    t0: Epoch,
    t1: Epoch,
    tracker: Option<&HistoryProgressTracker>,
) -> Vec<Station> {
    const RESP_STATION_CHUNK: usize = 12;
    const RESP_BATCH_WEIGHT: u32 = 2;
    if channels.is_empty() {
        return Vec::new();
    }
    let t_mid = 0.5 * (t0 + t1);
    let missing: Vec<&Nslc> = channels
        .iter()
        .filter(|n| !crate::responses::has_response_at(n, t_mid))
        .collect();
    if missing.is_empty() {
        return Vec::new();
    }

    // Group missing channels by (net, sta) so StationXML queries stay tight and fast.
    let mut by_sta: BTreeMap<StationId, Vec<&Nslc>> = BTreeMap::new();
    for n in missing {
        by_sta.entry(n.station_id()).or_default().push(n);
    }
    let sta_entries: Vec<(StationId, Vec<&Nslc>)> = by_sta.into_iter().collect();
    let batch_count = sta_entries.len().div_ceil(RESP_STATION_CHUNK) as u32;
    if let Some(tr) = tracker {
        tr.add_work(
            target_idx,
            "responses",
            batch_count.saturating_mul(RESP_BATCH_WEIGHT),
        );
    }
    let source_label = format!("FDSN ({endpoint})");
    let mut out_stations = Vec::new();

    for (batch_idx, chunk) in sta_entries.chunks(RESP_STATION_CHUNK).enumerate() {
        let mut nets: Vec<String> = chunk.iter().map(|(sid, _)| sid.net.clone()).collect();
        nets.sort();
        nets.dedup();
        let mut stas: Vec<String> = chunk.iter().map(|(sid, _)| sid.sta.clone()).collect();
        stas.sort();
        stas.dedup();
        let mut chas: Vec<String> = chunk
            .iter()
            .flat_map(|(_, list)| list.iter().map(|n| n.cha.clone()))
            .collect();
        chas.sort();
        chas.dedup();

        let q = StationQuery {
            network: Some(nets.join(",")),
            station: Some(stas.join(",")),
            channel: Some(chas.join(",")),
            start: Some(t0),
            end: Some(t1),
            ..StationQuery::default()
        };
        match client.responses_xml(&q) {
            Ok(Some(xml)) if !xml.trim().is_empty() => {
                match crate::responses::import_stationxml_str(&xml, &source_label) {
                    Ok(added) if added > 0 => {
                        log::info!(
                            "responses: cached {added} FDSN StationXML epoch(s) from {endpoint}"
                        );
                    }
                    Ok(_) => {}
                    Err(err) => {
                        log::warn!(
                            "responses: failed to parse FDSN StationXML from {endpoint}: {err}"
                        );
                    }
                }
                if let Ok(parsed_stas) = qn_net::parse_station_xml(&xml) {
                    out_stations.extend(keep_latest_station_epochs(parsed_stas, t_mid));
                }
            }
            Ok(_) => {}
            Err(qn_net::FdsnError::Http {
                status: status @ (400 | 405 | 501),
                message,
            }) => {
                log::info!(
                    "responses: {endpoint} does not support StationXML level=response (HTTP {status}: {message}); skipping remaining batches"
                );
                if let Some(tr) = tracker {
                    let remaining_batches = batch_count.saturating_sub(batch_idx as u32);
                    tr.advance(
                        target_idx,
                        "responses",
                        remaining_batches.saturating_mul(RESP_BATCH_WEIGHT),
                    );
                }
                break;
            }
            Err(err) => {
                log::warn!("responses: FDSN level=response query failed on {endpoint}: {err}");
            }
        }
        if let Some(tr) = tracker {
            tr.advance(target_idx, "responses", RESP_BATCH_WEIGHT);
        }
    }
    out_stations
}

/// Fetches missing FDSN `level=response` StationXML for `channels` across
/// `endpoints` (in priority order) and caches them into SQLite `responses.db`.
/// Returns how many new response epochs were stored.
pub fn fetch_fdsn_responses_for_channels(
    endpoints: &[String],
    channels: &[Nslc],
    t0: Epoch,
    t1: Epoch,
) -> usize {
    if endpoints.is_empty() || channels.is_empty() {
        return 0;
    }
    let t_mid = 0.5 * (t0 + t1);
    let before = crate::responses::responses_summary().epoch_count;
    for endpoint in endpoints {
        let ep = endpoint.trim();
        if ep.is_empty() || validate_http_base_url(ep).is_err() {
            continue;
        }
        let remaining: Vec<Nslc> = channels
            .iter()
            .filter(|n| !crate::responses::has_response_at(n, t_mid))
            .cloned()
            .collect();
        if remaining.is_empty() {
            break;
        }
        let client = FdsnClient::new(ep).with_timeout(Duration::from_secs(15));
        let _ = fetch_and_cache_fdsn_responses(0, &client, ep, &remaining, t0, t1, None);
    }
    crate::responses::responses_summary()
        .epoch_count
        .saturating_sub(before)
}

fn merge_station_responses(target: &mut Vec<Station>, incoming: Vec<Station>) {
    for st in incoming {
        if let Some(existing) = target.iter_mut().find(|s| s.id == st.id) {
            if (!existing.lat.is_finite() || !existing.lon.is_finite())
                && st.lat.is_finite()
                && st.lon.is_finite()
            {
                existing.lat = st.lat;
                existing.lon = st.lon;
                existing.elev_m = st.elev_m;
            }
            if existing.name.is_empty() {
                existing.name = st.name;
            }
            for ch in st.channels {
                if let Some(ex_ch) = existing
                    .channels
                    .iter_mut()
                    .find(|c| c.loc == ch.loc && c.cha == ch.cha)
                {
                    if ex_ch.paz.is_none() && ch.paz.is_some() {
                        ex_ch.paz = ch.paz;
                        ex_ch.sensitivity = ch.sensitivity;
                        ex_ch.sensitivity_freq = ch.sensitivity_freq;
                        ex_ch.units = ch.units;
                    }
                } else {
                    existing.channels.push(ch);
                }
            }
        } else {
            target.push(st);
        }
    }
}

/// Fetches every history target in parallel (one thread per source, each
/// with its own bounded dataselect workers), then retries the stations that
/// got no samples on the fallback sources, one round per source in page
/// order. Returns the traces, station metadata, and the per-station report
/// (`None` when the targets named no channels).
fn fetch_history_targets(
    targets: &[HistoryFetchTarget],
    fallbacks: &[HistoryFallbackSource],
    timeout: Duration,
    t0: Epoch,
    t1: Epoch,
    tracker: Option<&HistoryProgressTracker>,
) -> (
    Result<Vec<Trace>, String>,
    Vec<Station>,
    Option<HistoryReport>,
) {
    if let Some(tr) = tracker {
        tr.init_targets(targets.len());
    }
    let stop_flag = Mutex::new(false);
    let stop_cv = std::sync::Condvar::new();
    let (results, ledger) = std::thread::scope(|scope| {
        let heartbeat = tracker.map(|tr| {
            let stop_flag = &stop_flag;
            let stop_cv = &stop_cv;
            scope.spawn(move || {
                let mut stopped = stop_flag.lock().unwrap_or_else(|e| e.into_inner());
                while !*stopped {
                    let (guard, _) = stop_cv
                        .wait_timeout(stopped, Duration::from_secs(1))
                        .unwrap_or_else(|e| e.into_inner());
                    stopped = guard;
                    if *stopped {
                        break;
                    }
                    tr.tick();
                }
            })
        });
        let mut ledger = Ledger::default();
        let mut results = run_history_targets(targets, 0, timeout, t0, t1, tracker);
        for (target, fetch) in targets.iter().zip(&results) {
            let key = SourceKey::new(&target.id, &target.endpoint);
            for (sid, attempt) in &fetch.attempts {
                ledger.record(sid.clone(), key.clone(), attempt.clone(), false);
            }
        }
        loop {
            let plan = ledger.plan_round(fallbacks);
            if plan.is_empty() {
                break;
            }
            let round: Vec<HistoryFetchTarget> = plan
                .iter()
                .map(|(idx, sids)| {
                    let source = &fallbacks[*idx];
                    HistoryFetchTarget {
                        id: source.id.clone(),
                        name: source.name.clone(),
                        protocol: SourceProtocol::Fdsn,
                        endpoint: source.endpoint.clone(),
                        filter: String::new(),
                        channels: sids
                            .iter()
                            .map(|sid| Nslc::new(&sid.net, &sid.sta, "*", "*"))
                            .collect(),
                    }
                })
                .collect();
            let base = tracker.map_or(0, |tr| tr.add_fallback_targets(round.len()));
            let fetched = run_history_targets(&round, base, timeout, t0, t1, tracker);
            for (target, fetch) in round.iter().zip(&fetched) {
                let key = SourceKey::new(&target.id, &target.endpoint);
                for (sid, attempt) in &fetch.attempts {
                    ledger.record(sid.clone(), key.clone(), attempt.clone(), true);
                }
            }
            results.extend(fetched);
        }
        {
            let mut stopped = stop_flag.lock().unwrap_or_else(|e| e.into_inner());
            *stopped = true;
            stop_cv.notify_all();
        }
        if let Some(hb) = heartbeat {
            let _ = hb.join();
        }
        (results, ledger)
    });
    let report = (!ledger.is_empty()).then(|| ledger.report());
    if let Some(report) = &report {
        log::info!("{}", report.summary_line());
    }
    let mut all_traces = Vec::new();
    let mut stations_by_id: BTreeMap<StationId, Station> = BTreeMap::new();
    let mut errors = Vec::new();
    for fetch in results {
        match fetch.traces {
            Ok(mut list) => all_traces.append(&mut list),
            Err(err) => errors.push(err),
        }
        for st in fetch.stations {
            stations_by_id
                .entry(st.id.clone())
                .and_modify(|existing| {
                    if (!existing.lat.is_finite() || !existing.lon.is_finite())
                        && st.lat.is_finite()
                        && st.lon.is_finite()
                    {
                        existing.lat = st.lat;
                        existing.lon = st.lon;
                        existing.elev_m = st.elev_m;
                    }
                    if existing.name.is_empty() {
                        existing.name = st.name.clone();
                    }
                    for ch in &st.channels {
                        if let Some(ex_ch) = existing
                            .channels
                            .iter_mut()
                            .find(|c| c.loc == ch.loc && c.cha == ch.cha)
                        {
                            if ex_ch.paz.is_none() && ch.paz.is_some() {
                                ex_ch.paz = ch.paz.clone();
                                ex_ch.sensitivity = ch.sensitivity;
                                ex_ch.sensitivity_freq = ch.sensitivity_freq;
                                ex_ch.units = ch.units.clone();
                            }
                        } else {
                            existing.channels.push(ch.clone());
                        }
                    }
                })
                .or_insert(st);
        }
    }
    let traces = if all_traces.is_empty() && !errors.is_empty() {
        Err(errors.join("; "))
    } else {
        Ok(all_traces)
    };
    (traces, stations_by_id.into_values().collect(), report)
}

/// Runs `targets` in parallel, one thread each; progress indices start at
/// `base`.
fn run_history_targets(
    targets: &[HistoryFetchTarget],
    base: usize,
    timeout: Duration,
    t0: Epoch,
    t1: Epoch,
    tracker: Option<&HistoryProgressTracker>,
) -> Vec<TargetFetch> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = targets
            .iter()
            .enumerate()
            .map(|(i, target)| {
                let target_idx = base + i;
                scope.spawn(move || {
                    let out =
                        fetch_one_history_target(target_idx, target, timeout, t0, t1, tracker);
                    if let Some(tr) = tracker {
                        tr.finish_target(target_idx);
                    }
                    out
                })
            })
            .collect();
        handles
            .into_iter()
            .zip(targets)
            .map(|(h, target)| {
                h.join().unwrap_or_else(|_| {
                    let err = "history fetch panicked".to_string();
                    let label = history_source_label(target);
                    let mut sids: Vec<StationId> =
                        target.channels.iter().map(Nslc::station_id).collect();
                    sids.sort();
                    sids.dedup();
                    let attempts = sids
                        .into_iter()
                        .map(|sid| {
                            let attempt = Answers::default().attempt(
                                &sid,
                                false,
                                (&label, &target.name),
                                Some(&err),
                            );
                            (sid, attempt)
                        })
                        .collect();
                    TargetFetch {
                        traces: Err(err),
                        stations: Vec::new(),
                        attempts,
                    }
                })
            })
            .collect()
    })
}

fn validate_http_base_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .ok_or_else(|| {
            format!("invalid FDSN URL '{trimmed}' (must start with http:// or https://)")
        })?;
    if rest.is_empty() || rest.starts_with('/') || rest.chars().any(char::is_whitespace) {
        return Err(format!("invalid FDSN URL '{trimmed}'"));
    }
    Ok(())
}

fn probe_paired_fdsn(
    url: &str,
    sample_streams: &[Nslc],
    timeout: Duration,
) -> Result<usize, String> {
    validate_http_base_url(url)?;
    let client = FdsnClient::new(url).with_timeout(timeout);
    let query =
        station_query_for(&sample_streams[..sample_streams.len().min(12)]).unwrap_or_else(|| {
            StationQuery {
                network: Some("TW".into()),
                channel: Some("BH?".into()),
                ..Default::default()
            }
        });
    client
        .stations(&query)
        .map(|stations| stations.len())
        .map_err(|err| format!("FDSN ({url}): {err}"))
}

/// Tests reachability of a [`DataSourceConfig`] (both primary stream endpoint
/// and optional paired FDSN URL) and counts matching streams/stations.
pub fn test_source_connection(src: &DataSourceConfig, timeout: Duration) -> SourceTestResult {
    let filter = StreamFilter::parse(&src.filter);
    match src.protocol {
        SourceProtocol::Seedlink => {
            let host = src.effective_host();
            if let Some(url) = src.configured_fdsn()
                && let Err(err) = validate_http_base_url(url)
            {
                return SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: host,
                    channels: 0,
                    stations: 0,
                    detail: err,
                };
            }
            if !src.seedlink_enabled() {
                let Some(url) = src.effective_fdsn() else {
                    return SourceTestResult {
                        ok: false,
                        protocol: src.protocol,
                        endpoint: host,
                        channels: 0,
                        stations: 0,
                        detail: "FDSN URL is empty".into(),
                    };
                };
                return match probe_paired_fdsn(url, &[], timeout) {
                    Ok(n) => SourceTestResult {
                        ok: true,
                        protocol: src.protocol,
                        endpoint: url.to_string(),
                        channels: 0,
                        stations: n,
                        detail: format!("FDSN OK ({n} stations)"),
                    },
                    Err(err) => SourceTestResult {
                        ok: false,
                        protocol: src.protocol,
                        endpoint: url.to_string(),
                        channels: 0,
                        stations: 0,
                        detail: err,
                    },
                };
            }
            if host.is_empty() {
                return SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: host,
                    channels: 0,
                    stations: 0,
                    detail: "empty SeedLink host".into(),
                };
            }
            match qn_net::list_streams(&host, timeout) {
                Ok(list) => {
                    let matched: Vec<Nslc> = list
                        .iter()
                        .filter(|s| s.kind == 'D' || s.kind == '\0')
                        .map(|s| s.nslc())
                        .filter(|n| {
                            if !filter.is_empty() {
                                filter.matches(n)
                            } else if src.discover_taiwan {
                                is_taiwan_stream(n)
                            } else {
                                true
                            }
                        })
                        .collect();
                    let stations: BTreeSet<StationId> =
                        matched.iter().map(Nslc::station_id).collect();
                    let fdsn_note = if let Some(url) = src.configured_fdsn() {
                        match probe_paired_fdsn(url, &matched, timeout) {
                            Ok(n) => format!(" · FDSN OK ({n} stations)"),
                            Err(err) => {
                                return SourceTestResult {
                                    ok: false,
                                    protocol: src.protocol,
                                    endpoint: host,
                                    channels: matched.len(),
                                    stations: stations.len(),
                                    detail: err,
                                };
                            }
                        }
                    } else {
                        String::new()
                    };
                    SourceTestResult {
                        ok: true,
                        protocol: src.protocol,
                        endpoint: host,
                        channels: matched.len(),
                        stations: stations.len(),
                        detail: format!(
                            "SeedLink OK ({} matched / {} total streams){fdsn_note}",
                            matched.len(),
                            list.len()
                        ),
                    }
                }
                Err(err) => SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: host,
                    channels: 0,
                    stations: 0,
                    detail: err.to_string(),
                },
            }
        }
        SourceProtocol::Fdsn => {
            let Some(url) = src.effective_fdsn() else {
                return SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: String::new(),
                    channels: 0,
                    stations: 0,
                    detail: "empty FDSN base URL".into(),
                };
            };
            if let Err(err) = validate_http_base_url(url) {
                return SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: url.to_string(),
                    channels: 0,
                    stations: 0,
                    detail: err,
                };
            }
            let client = FdsnClient::new(url).with_timeout(timeout);
            let queries = if filter.is_empty() {
                vec![StationQuery {
                    network: Some("TW".into()),
                    channel: Some("BH?".into()),
                    ..Default::default()
                }]
            } else {
                filter.to_station_queries()
            };
            let mut stations = Vec::new();
            for q in &queries {
                match client.stations(q) {
                    Ok(mut found) => stations.append(&mut found),
                    Err(err) => {
                        return SourceTestResult {
                            ok: false,
                            protocol: src.protocol,
                            endpoint: url.to_string(),
                            channels: 0,
                            stations: 0,
                            detail: err.to_string(),
                        };
                    }
                }
            }
            let channels: usize = stations.iter().map(|s| s.channels.len()).sum();
            SourceTestResult {
                ok: true,
                protocol: src.protocol,
                endpoint: url.to_string(),
                channels,
                stations: stations.len(),
                detail: format!(
                    "FDSN OK ({} stations, {} channels)",
                    stations.len(),
                    channels
                ),
            }
        }
        SourceProtocol::Winston | SourceProtocol::Earthworm => {
            let host = src.effective_host();
            if host.is_empty() {
                return SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: host,
                    channels: 0,
                    stations: 0,
                    detail: "empty WaveServer host".into(),
                };
            }
            if let Some(url) = src.effective_fdsn()
                && let Err(err) = validate_http_base_url(url)
            {
                return SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: host,
                    channels: 0,
                    stations: 0,
                    detail: err,
                };
            }
            let client = WaveServerClient::new(&host).with_timeout(timeout);
            match client.menu() {
                Ok(entries) => {
                    let matched: Vec<Nslc> = entries
                        .iter()
                        .map(|e| e.nslc.clone())
                        .filter(|n| filter.is_empty() || filter.matches(n))
                        .collect();
                    let stations: BTreeSet<StationId> =
                        matched.iter().map(Nslc::station_id).collect();
                    let fdsn_note = if let Some(url) = src.effective_fdsn() {
                        match probe_paired_fdsn(url, &matched, timeout) {
                            Ok(n) => format!(" · FDSN OK ({n} stations)"),
                            Err(err) => {
                                return SourceTestResult {
                                    ok: false,
                                    protocol: src.protocol,
                                    endpoint: host,
                                    channels: matched.len(),
                                    stations: stations.len(),
                                    detail: err,
                                };
                            }
                        }
                    } else {
                        String::new()
                    };
                    SourceTestResult {
                        ok: true,
                        protocol: src.protocol,
                        endpoint: host,
                        channels: matched.len(),
                        stations: stations.len(),
                        detail: format!(
                            "{} OK ({} matched / {} total channels){fdsn_note}",
                            if src.protocol == SourceProtocol::Winston {
                                "Winston"
                            } else {
                                "WaveServerV"
                            },
                            matched.len(),
                            entries.len()
                        ),
                    }
                }
                Err(err) => SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: host,
                    channels: 0,
                    stations: 0,
                    detail: err.to_string(),
                },
            }
        }
    }
}

/// Where the engine connects. One source is active at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceConfig {
    pub name: String,
    /// SeedLink `host:port`.
    pub seedlink: String,
    /// FDSN base URL, without a trailing service path.
    pub fdsn: String,
    /// `INFO STREAMS`, then keep `TW.*.*.BH?` and `IU.TATO.00.BH?`.
    /// On failure, subscribe [`taiwan_fallback_streams`].
    pub discover_taiwan: bool,
    /// Initial subscription when `discover_taiwan` is false.
    pub streams: Vec<Nslc>,
}

impl SourceConfig {
    /// EarthScope ring server and FDSN, with Taiwan discovery.
    pub fn taiwan() -> Self {
        Self {
            name: "EarthScope".into(),
            seedlink: qn_net::DEFAULT_SEEDLINK.into(),
            fdsn: qn_net::EARTHSCOPE_FDSN.into(),
            discover_taiwan: true,
            streams: Vec::new(),
        }
    }
}

/// Knobs for the actor. [`EngineConfig::default`] is the product timing.
#[derive(Clone, Debug, PartialEq)]
pub struct EngineConfig {
    pub tick: Duration,
    pub workers: usize,
    pub limits: FetchLimits,
    pub connect_timeout: Duration,
    pub seedlink_timeout: Duration,
    pub seedlink_keepalive: Duration,
    pub reconnect_min: Duration,
    pub reconnect_max: Duration,
    pub fdsn_timeout: Duration,
    pub discover_timeout: Duration,
    /// Debounce window for coalescing rapid `Subscribe`/`Unsubscribe` changes
    /// before reconnecting a SeedLink host socket.
    pub subscribe_debounce: Duration,
    /// On-disk TTL for cached SeedLink `INFO STREAMS` listings (zero disables
    /// caching; loopback hosts are never cached).
    pub info_cache_ttl: Duration,
    /// Minimum data-clock gap between [`EngineEvent::Problem`] emissions.
    pub problem_interval: Duration,
    /// Directory embedded velocity files are extracted under. `None` uses the temp directory.
    pub data_dir: Option<PathBuf>,
    /// Earthquake-catalogue base URL. `None` is the USGS FDSN service.
    pub catalog_url: Option<String>,
    /// The event folder saved events go to. Created on the first save.
    /// `None` refuses saving and lists no saved events.
    pub events_dir: Option<PathBuf>,
    /// Offline file mode (MiniSEED analysis window): skips catalogue polling,
    /// auto-monitor startup, and sample eviction.
    pub offline: bool,
    /// Automatically build and cache 3-D travel-time tables in the background
    /// once station coordinates arrive. Off by default in unit tests.
    pub auto_build_tables3d: bool,
    /// How long an analysis job waits before its work. Zero in the product.
    /// Tests set it so they can see progress, refuse edits, and cancel.
    #[doc(hidden)]
    pub job_delay: Duration,
    /// How long auto-pick pauses after each read position it reports. Zero in
    /// the product. Tests set it so the read heads move slowly enough to
    /// watch and a cancel lands while stations are still being read.
    #[doc(hidden)]
    pub step_delay: Duration,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            tick: DEFAULT_TICK,
            workers: 4,
            limits: FetchLimits::default(),
            connect_timeout: Duration::from_secs(10),
            seedlink_timeout: Duration::from_secs(120),
            seedlink_keepalive: Duration::from_secs(30),
            reconnect_min: Duration::from_secs(1),
            reconnect_max: Duration::from_secs(60),
            fdsn_timeout: Duration::from_secs(60),
            discover_timeout: Duration::from_secs(25),
            subscribe_debounce: Duration::from_millis(500),
            info_cache_ttl: Duration::from_secs(6 * 3600),
            problem_interval: Duration::from_secs(1),
            data_dir: None,
            catalog_url: None,
            events_dir: None,
            offline: false,
            auto_build_tables3d: false,
            job_delay: Duration::ZERO,
            step_delay: Duration::ZERO,
        }
    }
}

/// What the app asks the engine to do.
#[derive(Clone, Debug, PartialEq)]
pub enum EngineCommand {
    /// Connect this source. Existing sources are disconnected first.
    Connect(SourceConfig),
    /// Connect one or more data sources concurrently (SeedLink, FDSN, Winston, Earthworm).
    ConnectSources(Vec<DataSourceConfig>),
    /// Reconnect one or more data sources concurrently, bypassing any cached
    /// SeedLink `INFO STREAMS` catalog so newly added or renamed streams are
    /// discovered immediately.
    ReconnectSources(Vec<DataSourceConfig>),
    /// Force-refresh FDSN station metadata and archive fetch ledgers for a
    /// single active source (by source `id`), clearing its ETag cache without
    /// disconnecting any SeedLink streams.
    RefreshSourceFdsn(String),
    /// Re-apply baseline coordinates/names once the local global station catalog finishes loading.
    ApplyGlobalCatalog,
    Disconnect,
    /// Add channels to the subscription and restart SeedLink, resuming sequences.
    Subscribe(Vec<Nslc>),
    /// Drop channels from the subscription and restart SeedLink.
    Unsubscribe(Vec<Nslc>),
    /// Replace the fetch windows directly. Ignored while a viewport or a
    /// helicorder is set; those own the windows then.
    SetVisible(Vec<VisibleWindow>),
    /// Insert or replace a viewport. The engine derives fetch windows from it.
    SetViewport(ViewportSpec),
    /// Insert or replace a helicorder. It shares the viewport fetch scheduler.
    SetHelicorder(HelicorderSpec),
    /// Drop a viewport or a helicorder with this id.
    RemoveViewport(crate::viewport::ViewportId),
    /// Add an empty event to the workspace and make it current. Nothing is
    /// discarded; the scope stays.
    NewEvent,
    /// Add a catalogue earthquake to the workspace as the current event, or
    /// select it when it is already there. Its reference is the catalogue
    /// item, the next location starts at that hypocentre, and the scope is
    /// every streamed component of the ten stations nearest the epicentre
    /// over `time − 30 s .. time + 150 s`, clamped so it ends at now.
    LoadCatalogEvent {
        id: String,
    },
    /// Place a pick for the current event: move its pick of that phase at
    /// that station, else create one. Works at any time. The station's
    /// components join the scope, which widens to `first pick − 60 s ..
    /// last pick + 120 s` of the current event.
    PlacePick {
        nslc: Nslc,
        phase: Phase,
        time: Epoch,
    },
    /// Pick edits take the pick id. Editing an automatic pick turns it
    /// manual and marks its event edited.
    MovePick {
        id: String,
        time: Epoch,
    },
    SetPhase {
        id: String,
        phase: Phase,
    },
    SetUncertainty {
        id: String,
        uncertainty: f64,
    },
    SetPolarity {
        id: String,
        polarity: Polarity,
    },
    SetWeight {
        id: String,
        weight: u8,
    },
    DeletePick {
        id: String,
    },
    /// Move a pick into the current event; the current event's other pick
    /// of that phase at that station becomes unassociated.
    AssociatePick {
        id: String,
    },
    /// Make a pick unassociated.
    UnassociatePick {
        id: String,
    },
    /// Make a workspace event current. The scope becomes its stations
    /// around its origin (or picks).
    SelectEvent {
        id: String,
    },
    /// Remove an event; `keep_picks` leaves its picks unassociated,
    /// otherwise they are deleted.
    RemoveEvent {
        id: String,
        keep_picks: bool,
    },
    /// Remove every pick and event; a new empty event is current.
    ClearWorkspace,
    Undo,
    Redo,
    /// Make `channels` (with the other components of each instrument) over
    /// `[t0, t1]`, clamped so it ends at now, the scope, load it, pick it,
    /// and associate (DESIGN.md "Workspace", Auto-pick): unedited automatic
    /// results are replaced, edited events and manual picks stay.
    AutoPick {
        method: PickMethod,
        channels: Vec<Nslc>,
        t0: Epoch,
        t1: Epoch,
    },
    Locate {
        model: String,
        station_terms: bool,
    },
    ComputeMagnitudes,
    /// Stop the running auto-pick, locate, or magnitude job, or a pick that is
    /// still waiting for waveforms. Picks and the origin are left as they are.
    CancelJob,
    /// Queue 3-D travel-time tables for the event's stations. Locate uses the 1-D fallback until they exist.
    BuildTables3d,
    /// Fetch the earthquake catalogue now. Ignored while a fetch is already running.
    RefreshCatalog,
    /// Write the current event into the event folder as JSON, named
    /// `YYYYMMDDTHHMMSSZ_<id>.json` from the origin time, else the first pick,
    /// else now. A saved event overwrites its own file. Clears `dirty`.
    SaveEvent,
    /// Add the saved event `path` (a file name inside the event folder) to
    /// the workspace as the current event, or select it when it is already
    /// there.
    OpenEvent {
        path: String,
    },
    /// Write the event in `format` next to its saved file, saving it first
    /// when it was never saved. The message names the written path.
    ExportEvent {
        format: ExportFormat,
    },
    /// Send [`EngineEvent::SavedEvents`] again.
    ListSavedEvents,
    /// Add the automatic event `id` (from [`EngineEvent::AutoEvents`]) to the
    /// workspace as the current event (or select it when it is already
    /// there): its picks, origin and magnitudes, no path, not dirty. The
    /// scope is every streamed component of its stations over
    /// `origin − 30 s .. origin + 150 s`. An unknown id says so in the message.
    OpenAutoEvent {
        id: String,
    },
    /// Delete one automatic event (`id`) from memory, suppress resurrection
    /// inside the rolling window, and remove its XML/JSON file on disk.
    MonitorDeleteAutoEvent {
        id: String,
    },
    /// Run the live auto monitor (ends a replay first).
    MonitorStart,
    /// Stop the live monitor, or end a replay. Both return to the live list.
    MonitorStop,
    /// New monitor settings, applied without stopping it. Invalid settings
    /// are refused with a problem notice.
    MonitorConfigure(MonitorSettings),
    /// Fetch archived data for the monitor stations over
    /// `[t0 − window − 30 s, t1]` into a buffer of its own and run a separate
    /// monitor over it at `speed`× on a replay clock, until every event is
    /// final. For tests and demos (the bridge); the live store is untouched.
    MonitorReplay {
        t0: Epoch,
        t1: Epoch,
        speed: f64,
    },
    /// Load one or more local seismic waveform files (MiniSEED, SAC, SEG-Y,
    /// SU, ObsPy ASCII, CWA/GDMS TXT, CSV) into offline file mode.
    /// When `append` is false, replaces any previously loaded files and clears
    /// the workspace; when true, merges the new traces into the current set.
    LoadMseed {
        paths: Vec<PathBuf>,
        append: bool,
        fallback_stations: Vec<Station>,
    },
    /// Fetch historical 3-C waveforms from one or more FDSN / Winston /
    /// Earthworm sources for `[t0, t1]` (up to 6 hours) in History mode.
    FetchHistory {
        fdsn_url: Option<String>,
        protocol: Option<SourceProtocol>,
        filter: Option<String>,
        t0: Epoch,
        t1: Epoch,
        channels: Vec<Nslc>,
        targets: Vec<HistoryFetchTarget>,
        /// Other enabled FDSN sources, in page order, tried for stations
        /// their chosen source gave no samples.
        fallback_sources: Vec<HistoryFallbackSource>,
        fallback_stations: Vec<Station>,
    },
    /// Re-enrich loaded stations from the local instrument response database
    /// after responses were imported, deleted, or cleared, and recalculate
    /// magnitudes if the current event already has an origin.
    RefreshResponses {
        clear_missing: bool,
    },
    Shutdown,
}

/// SeedLink session phase for the active source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkPhase {
    Connecting,
    Connected,
    Reconnecting,
    Error,
    Disconnected,
}

/// One channel's delay behind the clock: `now − newest sample end`.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelLatency {
    pub nslc: Nslc,
    pub latency_s: f64,
}

/// Link counters for the last tick.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkStats {
    pub packets_per_s: f64,
    pub latency: Vec<ChannelLatency>,
    /// Middle of the finite delays. Even counts average the two middle values.
    pub median_latency_s: Option<f64>,
    /// Data-clock now, so the page can tick without its own wall clock.
    pub now: Epoch,
}

/// Middle of the finite values. An even count averages the two middle ones.
pub(crate) fn median_latency(values: &[f64]) -> Option<f64> {
    let mut finite: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.is_empty() {
        return None;
    }
    finite.sort_by(f64::total_cmp);
    let mid = finite.len() / 2;
    if finite.len().is_multiple_of(2) {
        Some((finite[mid - 1] + finite[mid]) / 2.0)
    } else {
        Some(finite[mid])
    }
}

/// One earthquake from the catalogue. Missing depth, magnitude and magnitude
/// type are `None`, which serializes as JSON `null`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CatalogItem {
    pub id: String,
    pub time: Epoch,
    pub lat: f64,
    pub lon: f64,
    pub depth_km: Option<f64>,
    pub magnitude: Option<f64>,
    pub mag_type: Option<String>,
    pub place: String,
}

/// The catalogue notice. `state` is `idle`, `loading`, `ready` or `failed`.
/// A failed refresh keeps the previous `items`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CatalogView {
    pub state: String,
    pub items: Vec<CatalogItem>,
    /// Engine time of the last successful fetch.
    pub fetched_at: Option<Epoch>,
    pub message: Option<MessageView>,
}

/// Summary of waveform files currently loaded in an offline file-mode engine.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MseedLoadedView {
    pub files: Vec<String>,
    pub channels: Vec<Nslc>,
    pub t0: Epoch,
    pub t1: Epoch,
    pub traces: usize,
}

/// Live progress snapshot emitted during a historical waveform fetch.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HistoryProgressView {
    /// Current stage: `discovering`, `waveforms`, or `responses`.
    pub stage: String,
    pub done: u32,
    pub total: u32,
    pub elapsed_s: f64,
    pub eta_s: Option<f64>,
}

/// Historical FDSN fetch state in History mode.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HistoryView {
    /// `idle`, `loading`, `ready`, or `error`.
    pub state: String,
    pub t0: Option<Epoch>,
    pub t1: Option<Epoch>,
    pub channels: Vec<Nslc>,
    pub traces: usize,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<HistoryProgressView>,
    /// Per-station outcome of the finished fetch (`ready` or `error`):
    /// stations without samples, and those loaded from a fallback source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<HistoryReport>,
}

/// Detailed data-source metadata for one channel.
#[derive(Clone, Debug, Serialize)]
pub struct ChannelSourceInfo {
    /// `"live"`, `"file"`, or `"history"`.
    pub mode: String,
    pub name: String,
    pub protocol: String,
    pub endpoint: String,
    pub files: Vec<String>,
    pub latency_s: Option<f64>,
}

/// Detailed ring-buffer and coverage statistics for one channel.
#[derive(Clone, Debug, Serialize)]
pub struct ChannelBufferInfo {
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub duration_s: f64,
    pub segments: usize,
    pub gaps: usize,
    pub samples: usize,
    pub inspect_t0: Option<f64>,
    pub inspect_t1: Option<f64>,
}

/// Detailed instrument response metadata for one channel at the inspected timestamp.
#[derive(Clone, Debug, Serialize)]
pub struct ChannelResponseDetails {
    /// `"matched_db"`, `"matched_metadata"`, `"out_of_range"`, or `"missing"`.
    pub status: String,
    pub format: String,
    pub source_file: String,
    pub sensitivity: Option<f64>,
    pub sensitivity_freq: Option<f64>,
    pub input_units: String,
    pub epoch_start: Option<f64>,
    pub epoch_end: Option<f64>,
    pub stage_count: usize,
    pub has_paz: bool,
    pub zeros_count: usize,
    pub poles_count: usize,
    pub normalization_a0: Option<f64>,
    pub available_epochs: Vec<crate::responses::ResponseEpochSpan>,
}

/// One pick on this station in the current workspace event.
#[derive(Clone, Debug, Serialize)]
pub struct ChannelEventPickInfo {
    pub phase: String,
    pub time: f64,
    pub nslc: String,
    pub method: String,
    pub weight: u8,
    pub residual: Option<f64>,
    pub used: bool,
}

/// Current workspace event participation for this channel's station.
#[derive(Clone, Debug, Serialize)]
pub struct ChannelEventInfo {
    pub has_origin: bool,
    pub dist_km: Option<f64>,
    pub azimuth_deg: Option<f64>,
    pub used_in_locate: bool,
    pub used_in_magnitudes: Vec<String>,
    pub picks: Vec<ChannelEventPickInfo>,
}

/// Comprehensive diagnostic report for one channel (shown via right-click -> Channel Details).
#[derive(Clone, Debug, Serialize)]
pub struct ChannelDetailsReport {
    pub nslc: String,
    pub net: String,
    pub sta: String,
    pub loc: String,
    pub cha: String,
    pub station_name: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub elev_m: Option<f64>,
    pub sample_rate: Option<f64>,
    pub azimuth: Option<f64>,
    pub dip: Option<f64>,
    pub sibling_channels: Vec<String>,
    pub source: ChannelSourceInfo,
    pub buffer: ChannelBufferInfo,
    /// `"pass"`, `"dead_channel"`, `"clipped"`, `"baseline_drift"`, or `"no_data"`.
    pub qc_status: String,
    /// Station-level QC issue (if flagged via the station's vertical channel).
    pub station_qc_issue: Option<String>,
    pub qc: Option<qn_pipeline::qc::QcMetrics>,
    pub response: ChannelResponseDetails,
    pub event: ChannelEventInfo,
}

/// One station flagged by basic waveform quality control (excluded from picking,
/// location, and magnitude estimation when all vertical channels fail QC).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StationQcIssue {
    /// `NET.STA` station code.
    pub station: String,
    /// Machine-readable issue code (`"dead_channel"`, `"clipped"`, `"baseline_drift"`).
    pub reason: String,
}

/// One individual channel (`NET.STA.LOC.CHA`) flagged by basic waveform QC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelQcIssue {
    /// Full `NET.STA.LOC.CHA` channel identifier.
    pub nslc: String,
    /// Machine-readable issue code (`"dead_channel"`, `"clipped"`, `"baseline_drift"`).
    pub reason: String,
}

/// What the engine tells the app. `DataChanged` and `CoverageChanged` are
/// coalesced to at most one of each per tick.
#[derive(Clone, Debug)]
pub enum EngineEvent {
    Status {
        source: String,
        phase: LinkPhase,
        detail: String,
    },
    /// Per-source connection status across all configured data sources.
    SourcesStatus(Vec<SourceStatusView>),
    StationsUpdated {
        stations: Vec<Station>,
    },
    DataChanged {
        nslcs: Vec<Nslc>,
        version: u64,
    },
    CoverageChanged,
    /// One viewport frame, in the versioned layout documented in `frame`.
    Frame(Vec<u8>),
    /// The whole event: scope, reference, picks, origin, magnitudes, prerequisites.
    EventChanged(Box<EventView>),
    /// The event folder's files, newest first. Sent at startup, after a save,
    /// and on [`EngineCommand::ListSavedEvents`].
    SavedEvents(SavedEventsView),
    /// Earthquake catalogue. A failed refresh keeps the previous items.
    Catalog(CatalogView),
    /// The auto monitor's state. Sent at startup and when it changes, at
    /// most once a second.
    Monitor(MonitorView),
    /// The automatic events of the last 7 days, newest first (the replay's
    /// while one is set). Sent at startup and on every change.
    AutoEvents(Vec<AutoEventItem>),
    /// An automatic event whose magnitude has just reached the threshold.
    /// Once per event; never for a withdrawn event or one without a magnitude.
    MonitorAlert(AutoEventItem),
    /// Live auto-monitor scan read-head positions across stations (`None` when idle).
    MonitorScan(Option<MonitorScanView>),
    /// Current P/S picks held by the monitor within its rolling window.
    MonitorPicks(Vec<MonitorPickItem>),
    /// gdms-eq arrival location circles for the newest active automatic event.
    MonitorCircles(Option<MonitorCirclesView>),
    /// Local waveform files were loaded in offline file mode.
    MseedLoaded(MseedLoadedView),
    /// Historical FDSN fetch state changed in History mode.
    HistoryState(HistoryView),
    /// Stations and channels failing basic waveform QC.
    StationQc {
        stations: Vec<StationQcIssue>,
        channels: Vec<ChannelQcIssue>,
    },
    Stats(LinkStats),
    /// A failure worth logging. Repeated failures inside [`EngineConfig::problem_interval`]
    /// are counted and folded into the next line.
    Problem {
        message: String,
    },
}

/// A point-in-time view. Queries are request/reply so they do not borrow the store.
#[derive(Clone, Debug)]
pub struct Inspect {
    pub now: Epoch,
    pub source: String,
    pub phase: LinkPhase,
    pub subscribed: Vec<Nslc>,
    pub requests_issued: u64,
    pub in_flight: usize,
    /// Latest archive-request end the scheduler handed to a worker.
    pub max_request_end: Option<Epoch>,
}

/// The engine thread has exited, or did not answer in time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineStopped;

impl std::fmt::Display for EngineStopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("engine stopped")
    }
}

impl std::error::Error for EngineStopped {}

/// Handle to a running engine. Dropping it shuts the engine down and joins
/// its threads.
#[must_use = "dropping the handle stops the engine"]
pub struct EngineHandle {
    tx: Sender<Msg>,
    events: Receiver<EngineEvent>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

/// Spawns the engine thread and its fetch workers.
pub struct Engine;

impl Engine {
    pub fn spawn(config: EngineConfig, clock: Arc<dyn EngineClock>) -> EngineHandle {
        let (cmd_tx, cmd_rx) = unbounded();
        let (event_tx, event_rx) = unbounded();
        let (job_tx, job_rx) = unbounded();
        let (done_tx, done_rx) = unbounded();
        let (analysis_tx, analysis_rx) = unbounded();
        let workers_n = config.workers.max(1);
        let mut workers = Vec::with_capacity(workers_n);
        for i in 0..workers_n {
            let rx = job_rx.clone();
            let tx = done_tx.clone();
            let handle = std::thread::Builder::new()
                .name(format!("qn-fetch-{i}"))
                .spawn(move || fetch_worker(rx, tx))
                .expect("spawn fetch worker");
            workers.push(handle);
        }
        drop(job_rx);
        drop(done_tx);
        let to_actor = cmd_tx.clone();
        let analysis = std::thread::Builder::new()
            .name("qn-analysis".into())
            .spawn(move || analysis_worker(analysis_rx, to_actor))
            .expect("spawn analysis worker");
        let (monitor_tx, monitor_jobs) = unbounded();
        let (monitor_out, monitor_rx) = unbounded();
        let monitor = std::thread::Builder::new()
            .name("qn-monitor".into())
            .spawn(move || crate::monitor::monitor_worker(monitor_jobs, monitor_out))
            .expect("spawn monitor worker");
        let mut actor = Actor::new(
            config,
            clock,
            event_tx,
            job_tx,
            workers,
            analysis_tx,
            analysis,
        );
        actor.monitor_tx = monitor_tx;
        actor.monitor_rx = monitor_rx;
        actor.monitor_thread = Some(monitor);
        let thread = std::thread::Builder::new()
            .name("qn-engine".into())
            .spawn(move || actor.run(cmd_rx, done_rx))
            .expect("spawn engine thread");
        EngineHandle {
            tx: cmd_tx,
            events: event_rx,
            thread: Mutex::new(Some(thread)),
        }
    }
}

impl EngineHandle {
    /// Runs `cmd` on the engine thread and waits until it has been applied.
    /// `Shutdown` also joins the thread.
    pub fn send(&self, cmd: EngineCommand) -> Result<(), EngineStopped> {
        if matches!(cmd, EngineCommand::Shutdown) {
            self.shutdown();
            return Ok(());
        }
        self.roundtrip(cmd)
    }

    pub fn events(&self) -> Receiver<EngineEvent> {
        self.events.clone()
    }

    pub fn coverage(
        &self,
        nslc: &Nslc,
        t0: Epoch,
        t1: Epoch,
    ) -> Result<Vec<CoverageSpan>, EngineStopped> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::Coverage {
                nslc: nslc.clone(),
                t0,
                t1,
                reply,
            })
            .map_err(|_| EngineStopped)?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| EngineStopped)
    }

    pub fn inspect(&self) -> Result<Inspect, EngineStopped> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::Inspect(reply))
            .map_err(|_| EngineStopped)?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| EngineStopped)
    }

    pub fn samples(&self, nslc: &Nslc) -> Result<usize, EngineStopped> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::Samples {
                nslc: nslc.clone(),
                reply,
            })
            .map_err(|_| EngineStopped)?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| EngineStopped)
    }

    /// The viewport's window at the engine clock, after clamping.
    pub fn viewport_window(&self, id: &str) -> Result<Option<TimeView>, EngineStopped> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::Viewport {
                id: id.to_string(),
                reply,
            })
            .map_err(|_| EngineStopped)?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| EngineStopped)
    }

    /// Renders a 1920×1080 headless PNG location report for the active event.
    pub fn render_report_png(
        &self,
        theme: qn_report::Theme,
        tz_offset_secs: i32,
        version: String,
    ) -> Result<Vec<u8>, String> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::RenderReport {
                theme,
                tz_offset_secs,
                version,
                reply,
            })
            .map_err(|_| "engine has stopped".to_string())?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| "report rendering timed out".to_string())?
    }

    /// Searches all discovered (not yet subscribed) streams from connected
    /// SeedLink servers by station, network, channel, site name, or full NSLC substring.
    pub fn search_available_streams(
        &self,
        query: String,
        limit: usize,
    ) -> Result<Vec<Nslc>, String> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::SearchStreams {
                query,
                limit,
                reply,
            })
            .map_err(|_| "engine has stopped".to_string())?;
        rx.recv_timeout(Duration::from_secs(5))
            .map_err(|_| "stream search timed out".to_string())
    }

    /// Lists every station advertised by connected SeedLink servers, enriched
    /// with coordinates and site names from FDSN or the offline global catalog.
    pub fn list_available_stations(&self) -> Result<Vec<AvailableServerStation>, String> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::ListAvailableStations { reply })
            .map_err(|_| "engine has stopped".to_string())?;
        rx.recv_timeout(Duration::from_secs(10))
            .map_err(|_| "available stations query timed out".to_string())
    }

    /// Runs comprehensive ground-motion & multi-country intensity analysis on
    /// `nslc` (plus its sibling 3-component channels when buffered in memory).
    pub fn analyze_channel(
        &self,
        nslc: Nslc,
        t0: Option<Epoch>,
        t1: Option<Epoch>,
        calibration: crate::channel_analysis::CalibrationMode,
    ) -> Result<crate::channel_analysis::ChannelAnalysisReport, String> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::AnalyzeChannel {
                nslc,
                t0,
                t1,
                calibration,
                reply,
            })
            .map_err(|_| "engine has stopped".to_string())?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| "channel analysis timed out".to_string())?
    }

    /// Returns a comprehensive diagnostic report for one channel: station metadata,
    /// source/buffer coverage, quantitative QC metrics, instrument response details,
    /// and current event participation.
    pub fn inspect_channel(
        &self,
        nslc: Nslc,
        t0: Option<Epoch>,
        t1: Option<Epoch>,
    ) -> Result<ChannelDetailsReport, String> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::InspectChannel {
                nslc,
                t0,
                t1,
                reply,
            })
            .map_err(|_| "engine has stopped".to_string())?;
        rx.recv_timeout(Duration::from_secs(10))
            .map_err(|_| "channel inspection timed out".to_string())
    }

    /// Returns the FDSN HTTP base URLs of active sources in priority order.
    pub fn active_fdsn_endpoints(&self) -> Vec<String> {
        let (reply, rx) = bounded(1);
        if self.tx.send(Msg::ActiveFdsnEndpoints { reply }).is_err() {
            return Vec::new();
        }
        rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()
    }

    pub fn shutdown(&self) {
        let (ack, _rx) = bounded(1);
        let _ = self.tx.send(Msg::Cmd(EngineCommand::Shutdown, ack));
        if let Some(thread) = lock(&self.thread).take() {
            let _ = thread.join();
        }
    }

    pub fn is_finished(&self) -> bool {
        lock(&self.thread)
            .as_ref()
            .is_none_or(|thread| thread.is_finished())
    }

    fn roundtrip(&self, cmd: EngineCommand) -> Result<(), EngineStopped> {
        let (ack, rx) = bounded(1);
        self.tx
            .send(Msg::Cmd(cmd, ack))
            .map_err(|_| EngineStopped)?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| EngineStopped)
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn station_query_for(channels: &[Nslc]) -> Option<StationQuery> {
    if channels.is_empty() {
        return None;
    }
    let mut nets: Vec<String> = channels.iter().map(|n| n.net.clone()).collect();
    let mut stas: Vec<String> = channels.iter().map(|n| n.sta.clone()).collect();
    let mut chas: Vec<String> = channels.iter().map(|n| n.cha.clone()).collect();
    nets.sort();
    nets.dedup();
    stas.sort();
    stas.dedup();
    chas.sort();
    chas.dedup();
    Some(StationQuery {
        network: Some(nets.join(",")),
        station: Some(stas.join(",")),
        channel: (chas.len() <= 32).then(|| chas.join(",")),
        ..StationQuery::default()
    })
}

/// `TW.*.*.BH?` or `IU.TATO.00.BH?`. Other networks, location `10`, and
/// non-broadband channels are left out.
pub fn is_taiwan_stream(n: &Nslc) -> bool {
    let bytes = n.cha.as_bytes();
    let broadband = bytes.len() == 3
        && bytes[0].eq_ignore_ascii_case(&b'B')
        && bytes[1].eq_ignore_ascii_case(&b'H');
    if !broadband {
        return false;
    }
    if n.net.eq_ignore_ascii_case("TW") {
        return true;
    }
    n.net.eq_ignore_ascii_case("IU") && n.sta.eq_ignore_ascii_case("TATO") && n.loc == "00"
}

/// Regional default subset used when a SeedLink source leaves its filter empty
/// on a large global relay (> [`MAX_AUTO_DISCOVER_CHANNELS`]), so Taiwan and
/// nearby ExpTech / IU stations are preferred over arbitrary alphabetical
/// networks (`1E`, `3A`, `4O`, ...).
fn is_regional_default_stream(n: &Nslc) -> bool {
    if is_taiwan_stream(n) {
        return true;
    }
    if n.net.eq_ignore_ascii_case("ET") && is_broadband_or_short(&n.cha) {
        return true;
    }
    let bytes = n.cha.as_bytes();
    let broadband = bytes.len() == 3
        && bytes[0].eq_ignore_ascii_case(&b'B')
        && bytes[1].eq_ignore_ascii_case(&b'H');
    broadband
        && n.net.eq_ignore_ascii_case("IU")
        && n.loc == "00"
        && matches!(
            n.sta.to_ascii_uppercase().as_str(),
            "MAJO" | "GUMO" | "INCN"
        )
}

/// Stations used when `INFO STREAMS` fails: the BATS broadband sites and
/// `IU.TATO.00.BH?`.
pub fn taiwan_fallback_streams() -> Vec<Nslc> {
    const STATIONS: &[&str] = &["KMNB", "NACB", "SSLB", "TPUB", "TWGB", "YHNB", "YULB"];
    let mut out = Vec::with_capacity(STATIONS.len() * 3 + 3);
    for sta in STATIONS {
        for cha in ["BHE", "BHN", "BHZ"] {
            out.push(Nslc::new("TW", sta, "", cha));
        }
    }
    for cha in ["BH1", "BH2", "BHZ"] {
        out.push(Nslc::new("IU", "TATO", "00", cha));
    }
    out
}

/// The eight vertical channels of [`taiwan_fallback_streams`].
pub fn taiwan_bhz() -> Vec<Nslc> {
    taiwan_fallback_streams()
        .into_iter()
        .filter(|n| n.cha == "BHZ")
        .collect()
}

enum Msg {
    Cmd(EngineCommand, Sender<()>),
    Coverage {
        nslc: Nslc,
        t0: Epoch,
        t1: Epoch,
        reply: Sender<Vec<CoverageSpan>>,
    },
    Inspect(Sender<Inspect>),
    Samples {
        nslc: Nslc,
        reply: Sender<usize>,
    },
    Viewport {
        id: String,
        reply: Sender<Option<TimeView>>,
    },
    /// One analysis job reporting how far it has got. A stale `id` is ignored.
    AnalysisProgress {
        id: u64,
        stage: String,
        done: u32,
        total: u32,
    },
    /// A picker worker reporting on one station (`NET.STA`). A stale `id`
    /// is ignored.
    AnalysisRow {
        id: u64,
        station: String,
        update: RowUpdate,
    },
    /// An analysis job finished. A stale `id` is ignored.
    AnalysisDone {
        id: u64,
        result: AnalysisResult,
    },
    /// The job thread loaded a picker. Cached for the next auto-pick.
    PickerReady {
        method: PickMethod,
        picker: Arc<Picker>,
    },
    RenderReport {
        theme: qn_report::Theme,
        tz_offset_secs: i32,
        version: String,
        reply: Sender<Result<Vec<u8>, String>>,
    },
    SearchStreams {
        query: String,
        limit: usize,
        reply: Sender<Vec<Nslc>>,
    },
    ListAvailableStations {
        reply: Sender<Vec<AvailableServerStation>>,
    },
    AnalyzeChannel {
        nslc: Nslc,
        t0: Option<Epoch>,
        t1: Option<Epoch>,
        calibration: crate::channel_analysis::CalibrationMode,
        reply: Sender<Result<crate::channel_analysis::ChannelAnalysisReport, String>>,
    },
    InspectChannel {
        nslc: Nslc,
        t0: Option<Epoch>,
        t1: Option<Epoch>,
        reply: Sender<ChannelDetailsReport>,
    },
    ActiveFdsnEndpoints {
        reply: Sender<Vec<String>>,
    },
}

const MAX_AUTO_DISCOVER_CHANNELS: usize = 120;
const MAX_POLL_CHANNELS: usize = 24;

fn link_phase_str(phase: LinkPhase) -> &'static str {
    match phase {
        LinkPhase::Connecting => "connecting",
        LinkPhase::Connected => "connected",
        LinkPhase::Reconnecting => "reconnecting",
        LinkPhase::Error => "error",
        LinkPhase::Disconnected => "disconnected",
    }
}

#[derive(Clone)]
enum ArchiveClient {
    Fdsn(FdsnClient),
    WaveServer(WaveServerClient),
}

enum Job {
    Fetch {
        id: u64,
        clients: Vec<ArchiveClient>,
        nslcs: Vec<Nslc>,
        t0: Epoch,
        t1: Epoch,
    },
    Stations {
        generation: u64,
        source_idx: usize,
        client: Box<FdsnClient>,
        query: StationQuery,
    },
    Discover {
        generation: u64,
        source_idx: usize,
        config: DataSourceConfig,
        timeout: Duration,
    },
    /// Shared `INFO STREAMS` discovery for one or more SeedLink sources pointing
    /// at the same `host:port`, with optional 6-hour disk cache and reusable TCP
    /// connection hand-off.
    DiscoverSeedlinkHost {
        generation: u64,
        host_key: String,
        host: String,
        sources: Vec<(usize, DataSourceConfig)>,
        timeout: Duration,
        cache_dir: Option<PathBuf>,
        cache_ttl: Duration,
        cancel: Arc<AtomicBool>,
    },
    PollSource {
        generation: u64,
        source_idx: usize,
        client: ArchiveClient,
        nslcs: Vec<Nslc>,
        t0: Epoch,
        t1: Epoch,
    },
    Catalog {
        id: u64,
        client: Box<FdsnClient>,
        query: EventQuery,
    },
    HistoryFetch {
        seq: u64,
        targets: Vec<HistoryFetchTarget>,
        fallback_sources: Vec<HistoryFallbackSource>,
        timeout: Duration,
        t0: Epoch,
        t1: Epoch,
        fallback_stations: Vec<Station>,
    },
}

struct ActiveJob {
    id: u64,
    cancel: Arc<AtomicBool>,
    /// Channels that settled empty when auto-pick started. Noted if the pick is kept.
    missing: Vec<Nslc>,
    /// The event a locate or magnitude job works on.
    target: Option<String>,
}

enum AnalysisJob {
    Pick(PickJob),
    Locate(LocateJob),
    Magnitudes(MagnitudeJob),
}

struct PickJob {
    id: u64,
    method: PickMethod,
    picker: Option<Arc<Picker>>,
    traces: Vec<Trace>,
    window: (Epoch, Epoch),
    channels: Vec<Nslc>,
    stations: Vec<Station>,
    /// Association and automatic location: the auto monitor's choice.
    model: ResolvedModel,
    /// The workspace when the job started; nothing can change it meanwhile.
    workspace: Workspace,
    data_dir: Option<PathBuf>,
    cancel: Arc<AtomicBool>,
    delay: Duration,
    step_delay: Duration,
}

struct LocateJob {
    id: u64,
    event: Event,
    stations: Vec<Station>,
    traces: Vec<Trace>,
    model: ResolvedModel,
    mag_model: Option<ResolvedModel>,
    data_dir: Option<PathBuf>,
    start: Option<Hypocenter>,
    fallback_1d: bool,
    cancel: Arc<AtomicBool>,
    delay: Duration,
}

struct MagnitudeJob {
    id: u64,
    event: Event,
    stations: Vec<Station>,
    traces: Vec<Trace>,
    model: ResolvedModel,
    data_dir: Option<PathBuf>,
    cancel: Arc<AtomicBool>,
    delay: Duration,
}

enum AnalysisResult {
    Cancelled,
    Pick(Result<AutoOutcome, MessageView>),
    Locate(Result<Box<Located>, MessageView>),
    Magnitudes {
        magnitudes: Vec<Magnitude>,
        diagnostics: Vec<MagnitudeDiagnostic>,
        cmt: Option<CmtSolution>,
    },
}

struct Located {
    origin: Origin,
    arrivals: Vec<(String, ArrivalMark)>,
    fallback_1d: bool,
    magnitudes: Vec<Magnitude>,
    diagnostics: Vec<MagnitudeDiagnostic>,
    cmt: Option<CmtSolution>,
}

enum JobOut {
    Fetch {
        id: u64,
        result: Result<Vec<Trace>, String>,
    },
    Stations {
        generation: u64,
        source_idx: usize,
        result: Result<Vec<Station>, String>,
    },
    Discover {
        generation: u64,
        source_idx: usize,
        streams: Vec<Nslc>,
        stations: Vec<Station>,
        warning: Option<String>,
        error: Option<String>,
    },
    DiscoverSeedlinkHost {
        generation: u64,
        host_key: String,
        results: Vec<DiscoverHostItem>,
        all_streams: Vec<Nslc>,
        reused_conn: Option<SeedLinkConn>,
    },
    PollSource {
        generation: u64,
        source_idx: usize,
        result: Result<Vec<Trace>, String>,
    },
    Catalog {
        id: u64,
        result: Result<Vec<EventSummary>, String>,
    },
    HistoryProgress {
        seq: u64,
        t0: Epoch,
        t1: Epoch,
        progress: HistoryProgressView,
    },
    HistoryFetch {
        seq: u64,
        t0: Epoch,
        t1: Epoch,
        traces: Result<Vec<Trace>, String>,
        stations: Vec<Station>,
        fallback_stations: Vec<Station>,
        report: Option<HistoryReport>,
    },
}

struct DiscoverHostItem {
    source_idx: usize,
    streams: Vec<Nslc>,
    warning: Option<String>,
    error: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SeedlinkInfoCacheFile {
    fetched_at_unix: u64,
    streams: Vec<StreamInfo>,
}

fn normalize_host_key(host: &str) -> String {
    host.trim().to_ascii_lowercase()
}

fn same_stream_config(a: &DataSourceConfig, b: &DataSourceConfig) -> bool {
    if a.protocol != b.protocol
        || a.seedlink_enabled() != b.seedlink_enabled()
        || a.discover_taiwan != b.discover_taiwan
        || a.filter.trim() != b.filter.trim()
        || a.streams != b.streams
        || a.poll_secs != b.poll_secs
    {
        return false;
    }
    match a.protocol {
        SourceProtocol::Fdsn => a.effective_fdsn() == b.effective_fdsn(),
        SourceProtocol::Seedlink if !a.seedlink_enabled() => true,
        SourceProtocol::Seedlink | SourceProtocol::Winston | SourceProtocol::Earthworm => {
            normalize_host_key(&a.effective_host()) == normalize_host_key(&b.effective_host())
        }
    }
}

fn same_fdsn_config(a: &DataSourceConfig, b: &DataSourceConfig) -> bool {
    a.fdsn_enabled() == b.fdsn_enabled() && a.effective_fdsn() == b.effective_fdsn()
}

fn is_loopback_host(host: &str) -> bool {
    let bare = host.trim();
    let name = if let Some(rest) = bare.strip_prefix('[') {
        rest.split(']').next().unwrap_or(rest)
    } else {
        bare.rsplit_once(':').map_or(bare, |(h, _)| h)
    };
    let lower = name.to_ascii_lowercase();
    lower == "localhost" || lower == "::1" || lower.starts_with("127.")
}

fn seedlink_cache_path(cache_dir: &Path, host: &str) -> PathBuf {
    let safe: String = normalize_host_key(host)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    cache_dir
        .join("seedlink_streams")
        .join(format!("{safe}.json"))
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Small SeedLink servers (<= 500 streams) respond to `INFO STREAMS` in
/// milliseconds on the same reused TCP socket, so cap their startup cache
/// lifetime to 5 minutes to pick up renamed/new stations promptly while keeping
/// the full TTL for huge global rings like EarthScope.
const SMALL_SEEDLINK_CACHE_MAX_STREAMS: usize = 500;
const SMALL_SEEDLINK_CACHE_MAX_SECS: u64 = 5 * 60;

fn read_seedlink_cache(cache_dir: &Path, host: &str, ttl: Duration) -> Option<Vec<StreamInfo>> {
    if ttl.is_zero() || is_loopback_host(host) {
        return None;
    }
    let path = seedlink_cache_path(cache_dir, host);
    let raw = std::fs::read(&path).ok()?;
    let cached: SeedlinkInfoCacheFile = serde_json::from_slice(&raw).ok()?;
    if cached.streams.is_empty() {
        return None;
    }
    let effective_ttl = if cached.streams.len() <= SMALL_SEEDLINK_CACHE_MAX_STREAMS {
        ttl.as_secs().min(SMALL_SEEDLINK_CACHE_MAX_SECS)
    } else {
        ttl.as_secs()
    };
    let age = now_unix_secs().saturating_sub(cached.fetched_at_unix);
    if age > effective_ttl {
        return None;
    }
    Some(cached.streams)
}

fn write_seedlink_cache(cache_dir: &Path, host: &str, streams: &[StreamInfo]) {
    if streams.is_empty() || is_loopback_host(host) {
        return;
    }
    let path = seedlink_cache_path(cache_dir, host);
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let payload = SeedlinkInfoCacheFile {
        fetched_at_unix: now_unix_secs(),
        streams: streams.to_vec(),
    };
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

fn filter_seedlink_streams(
    list: &[StreamInfo],
    config: &DataSourceConfig,
) -> (Vec<Nslc>, Option<String>) {
    let filter = StreamFilter::parse(&config.filter);
    let mut streams: Vec<Nslc> = list
        .iter()
        .filter(|s| s.kind == 'D' || s.kind == '\0')
        .map(|s| s.nslc())
        .filter(|n| {
            if !filter.is_empty() {
                filter.matches(n)
            } else if config.discover_taiwan {
                is_taiwan_stream(n)
            } else {
                is_broadband_or_short(&n.cha)
            }
        })
        .collect();
    if streams.is_empty() && !filter.is_empty() {
        streams = filter.exact_nslcs();
    }
    sort_unique(&mut streams);
    if filter.is_empty() && !config.discover_taiwan && streams.len() > MAX_AUTO_DISCOVER_CHANNELS {
        let regional: Vec<Nslc> = streams
            .iter()
            .filter(|n| is_regional_default_stream(n))
            .cloned()
            .collect();
        if !regional.is_empty() {
            streams = regional;
        }
        if streams.len() > MAX_AUTO_DISCOVER_CHANNELS {
            streams.truncate(MAX_AUTO_DISCOVER_CHANNELS);
        }
    }
    if streams.is_empty() {
        let msg = if config.discover_taiwan && filter.is_empty() {
            "discovery returned no Taiwan streams".to_string()
        } else {
            format!("{}: no matching streams found", config.name)
        };
        (Vec::new(), Some(msg))
    } else {
        (streams, None)
    }
}

fn data_nslcs_from_info(list: &[StreamInfo]) -> Vec<Nslc> {
    let mut out: Vec<Nslc> = list
        .iter()
        .filter(|s| s.kind == 'D' || s.kind == '\0')
        .map(StreamInfo::nslc)
        .collect();
    sort_unique(&mut out);
    out
}

fn discover_seedlink_host(
    host: &str,
    sources: &[(usize, DataSourceConfig)],
    timeout: Duration,
    cache_dir: Option<&Path>,
    cache_ttl: Duration,
    cancel: &AtomicBool,
) -> (Vec<DiscoverHostItem>, Vec<Nslc>, Option<SeedLinkConn>) {
    if host.is_empty() {
        let items = sources
            .iter()
            .map(|(idx, _)| DiscoverHostItem {
                source_idx: *idx,
                streams: Vec::new(),
                warning: None,
                error: Some("empty SeedLink host".into()),
            })
            .collect();
        return (items, Vec::new(), None);
    }

    if let Some(dir) = cache_dir
        && let Some(cached) = read_seedlink_cache(dir, host, cache_ttl)
    {
        log::info!(
            "seedlink: using cached INFO STREAMS for {host} ({} streams)",
            cached.len()
        );
        let all_streams = data_nslcs_from_info(&cached);
        let items = sources
            .iter()
            .map(|(idx, cfg)| {
                let (streams, error) = filter_seedlink_streams(&cached, cfg);
                DiscoverHostItem {
                    source_idx: *idx,
                    streams,
                    warning: None,
                    error,
                }
            })
            .collect();
        return (items, all_streams, None);
    }

    match qn_net::list_streams_keep_conn(host, timeout, cancel) {
        Ok((list, conn)) => {
            if let Some(dir) = cache_dir {
                write_seedlink_cache(dir, host, &list);
            }
            let all_streams = data_nslcs_from_info(&list);
            let items = sources
                .iter()
                .map(|(idx, cfg)| {
                    let (streams, error) = filter_seedlink_streams(&list, cfg);
                    DiscoverHostItem {
                        source_idx: *idx,
                        streams,
                        warning: None,
                        error,
                    }
                })
                .collect();
            (items, all_streams, Some(conn))
        }
        Err(err) => {
            if let Some(dir) = cache_dir
                && let Some(stale) =
                    read_seedlink_cache(dir, host, Duration::from_secs(u64::MAX / 2))
            {
                let all_streams = data_nslcs_from_info(&stale);
                let items = sources
                    .iter()
                    .map(|(idx, cfg)| {
                        let (streams, error) = filter_seedlink_streams(&stale, cfg);
                        DiscoverHostItem {
                            source_idx: *idx,
                            streams,
                            warning: Some(format!(
                                "{}: INFO STREAMS failed ({err}); using cached stream list",
                                cfg.name
                            )),
                            error,
                        }
                    })
                    .collect();
                return (items, all_streams, None);
            }
            let items = sources
                .iter()
                .map(|(idx, cfg)| {
                    let filter = StreamFilter::parse(&cfg.filter);
                    let exact = filter.exact_nslcs();
                    if !exact.is_empty() {
                        let warn = format!(
                            "{}: INFO STREAMS failed ({err}); subscribing explicit filter channels",
                            cfg.name
                        );
                        DiscoverHostItem {
                            source_idx: *idx,
                            streams: exact,
                            warning: Some(warn),
                            error: None,
                        }
                    } else if cfg.discover_taiwan {
                        let warn =
                            format!("INFO STREAMS failed ({err}); using the fallback station list");
                        DiscoverHostItem {
                            source_idx: *idx,
                            streams: taiwan_fallback_streams(),
                            warning: Some(warn),
                            error: None,
                        }
                    } else {
                        DiscoverHostItem {
                            source_idx: *idx,
                            streams: Vec::new(),
                            warning: None,
                            error: Some(format!("{host}: {err}")),
                        }
                    }
                })
                .collect();
            (items, Vec::new(), None)
        }
    }
}

fn is_broadband_or_short(cha: &str) -> bool {
    let bytes = cha.as_bytes();
    bytes.len() == 3
        && matches!(bytes[0], b'B' | b'H' | b'E' | b'S')
        && matches!(bytes[1], b'H' | b'L' | b'N')
}

fn discover_source_streams(
    config: &DataSourceConfig,
    timeout: Duration,
) -> (Vec<Nslc>, Vec<Station>, Option<String>, Option<String>) {
    let filter = StreamFilter::parse(&config.filter);
    match config.protocol {
        SourceProtocol::Seedlink => {
            let host = config.effective_host();
            if host.is_empty() {
                return (
                    Vec::new(),
                    Vec::new(),
                    None,
                    Some("empty SeedLink host".into()),
                );
            }
            match qn_net::list_streams(&host, timeout) {
                Ok(list) => {
                    let mut streams: Vec<Nslc> = list
                        .iter()
                        .filter(|s| s.kind == 'D' || s.kind == '\0')
                        .map(|s| s.nslc())
                        .filter(|n| {
                            if !filter.is_empty() {
                                filter.matches(n)
                            } else if config.discover_taiwan {
                                is_taiwan_stream(n)
                            } else {
                                is_broadband_or_short(&n.cha)
                            }
                        })
                        .collect();
                    if streams.is_empty() && !filter.is_empty() {
                        streams = filter.exact_nslcs();
                    }
                    sort_unique(&mut streams);
                    if filter.is_empty()
                        && !config.discover_taiwan
                        && streams.len() > MAX_AUTO_DISCOVER_CHANNELS
                    {
                        let regional: Vec<Nslc> = streams
                            .iter()
                            .filter(|n| is_regional_default_stream(n))
                            .cloned()
                            .collect();
                        if !regional.is_empty() {
                            streams = regional;
                        }
                        if streams.len() > MAX_AUTO_DISCOVER_CHANNELS {
                            streams.truncate(MAX_AUTO_DISCOVER_CHANNELS);
                        }
                    }
                    if streams.is_empty() {
                        let msg = if config.discover_taiwan && filter.is_empty() {
                            "discovery returned no Taiwan streams".to_string()
                        } else {
                            format!("{}: no matching streams found", config.name)
                        };
                        (Vec::new(), Vec::new(), None, Some(msg))
                    } else {
                        (streams, Vec::new(), None, None)
                    }
                }
                Err(err) => {
                    let exact = filter.exact_nslcs();
                    if !exact.is_empty() {
                        let warn = format!(
                            "{}: INFO STREAMS failed ({err}); subscribing explicit filter channels",
                            config.name
                        );
                        (exact, Vec::new(), Some(warn), None)
                    } else if config.discover_taiwan {
                        let warn =
                            format!("INFO STREAMS failed ({err}); using the fallback station list");
                        (taiwan_fallback_streams(), Vec::new(), Some(warn), None)
                    } else {
                        (Vec::new(), Vec::new(), None, Some(format!("{host}: {err}")))
                    }
                }
            }
        }
        SourceProtocol::Fdsn => {
            let Some(url) = config.effective_fdsn() else {
                return (Vec::new(), Vec::new(), None, Some("empty FDSN URL".into()));
            };
            let client = FdsnClient::new(url).with_timeout(timeout);
            let queries = if filter.is_empty() {
                vec![StationQuery {
                    network: Some("TW".into()),
                    channel: Some("BH?".into()),
                    ..Default::default()
                }]
            } else {
                filter.to_station_queries()
            };
            let mut stations = Vec::new();
            for q in &queries {
                match client.stations(q) {
                    Ok(mut found) => stations.append(&mut found),
                    Err(err) => {
                        return (Vec::new(), Vec::new(), None, Some(format!("{url}: {err}")));
                    }
                }
            }
            let mut streams = Vec::new();
            for st in &stations {
                for ch in &st.channels {
                    let nslc = Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha);
                    if filter.is_empty() || filter.matches(&nslc) {
                        streams.push(nslc);
                    }
                }
            }
            sort_unique(&mut streams);
            if streams.len() > MAX_AUTO_DISCOVER_CHANNELS {
                streams.truncate(MAX_AUTO_DISCOVER_CHANNELS);
            }
            if streams.is_empty() {
                let exact = filter.exact_nslcs();
                if !exact.is_empty() {
                    return (exact, stations, None, None);
                }
                return (
                    Vec::new(),
                    stations,
                    None,
                    Some(format!(
                        "{}: FDSN returned no matching channels",
                        config.name
                    )),
                );
            }
            (streams, stations, None, None)
        }
        SourceProtocol::Winston | SourceProtocol::Earthworm => {
            let host = config.effective_host();
            if host.is_empty() {
                return (
                    Vec::new(),
                    Vec::new(),
                    None,
                    Some("empty WaveServer host".into()),
                );
            }
            let client = WaveServerClient::new(&host).with_timeout(timeout);
            let entries = match client.menu() {
                Ok(entries) => entries,
                Err(err) => {
                    return (Vec::new(), Vec::new(), None, Some(format!("{host}: {err}")));
                }
            };
            let mut streams: Vec<Nslc> = entries
                .into_iter()
                .map(|e| e.nslc)
                .filter(|n| {
                    if !filter.is_empty() {
                        filter.matches(n)
                    } else {
                        is_broadband_or_short(&n.cha)
                    }
                })
                .collect();
            sort_unique(&mut streams);
            if streams.len() > MAX_AUTO_DISCOVER_CHANNELS {
                streams.truncate(MAX_AUTO_DISCOVER_CHANNELS);
            }
            let stations = if config.protocol == SourceProtocol::Winston {
                client.winston_channels().unwrap_or_default()
            } else {
                Vec::new()
            };
            if streams.is_empty() {
                return (
                    Vec::new(),
                    stations,
                    None,
                    Some(format!(
                        "{}: WaveServer returned no matching channels",
                        config.name
                    )),
                );
            }
            (streams, stations, None, None)
        }
    }
}

fn fetch_worker(rx: Receiver<Job>, tx: Sender<JobOut>) {
    while let Ok(job) = rx.recv() {
        let out = match job {
            Job::Fetch {
                id,
                clients,
                nslcs,
                t0,
                t1,
            } => {
                let mut all = Vec::new();
                let mut remaining = nslcs;
                let mut last_err = None;
                let mut any_ok = false;
                for client in clients {
                    if remaining.is_empty() {
                        break;
                    }
                    let res = match client {
                        ArchiveClient::Fdsn(c) => {
                            let reqs: Vec<DataRequest> = remaining
                                .iter()
                                .map(|n| DataRequest::from_nslc(n, t0, t1))
                                .collect();
                            let mut got = Vec::new();
                            let mut errs = Vec::new();
                            crate::monitor::fetch_chunk_adaptive(&c, &reqs, &mut got, &mut errs);
                            if !got.is_empty() || errs.is_empty() {
                                Ok(got)
                            } else {
                                Err(errs.join("; "))
                            }
                        }
                        ArchiveClient::WaveServer(c) => {
                            let mut got = Vec::new();
                            let mut ws_err = None;
                            for nslc in &remaining {
                                match c.get_raw(nslc, t0, t1) {
                                    Ok(mut traces) => got.append(&mut traces),
                                    Err(err) => ws_err = Some(err.to_string()),
                                }
                            }
                            if got.is_empty() {
                                match ws_err {
                                    Some(err) => Err(err),
                                    None => Ok(got),
                                }
                            } else {
                                Ok(got)
                            }
                        }
                    };
                    match res {
                        Ok(mut traces) => {
                            any_ok = true;
                            if !traces.is_empty() {
                                let received: BTreeSet<Nslc> =
                                    traces.iter().map(|t| t.nslc.clone()).collect();
                                remaining.retain(|n| !received.contains(n));
                                all.append(&mut traces);
                            }
                        }
                        Err(err) => {
                            last_err = Some(err);
                        }
                    }
                }
                let result = if !all.is_empty() || any_ok {
                    Ok(all)
                } else if let Some(err) = last_err {
                    Err(err)
                } else {
                    Ok(all)
                };
                JobOut::Fetch { id, result }
            }
            Job::Stations {
                generation,
                source_idx,
                client,
                query,
            } => JobOut::Stations {
                generation,
                source_idx,
                result: client.stations(&query).map_err(|e| e.to_string()),
            },
            Job::Discover {
                generation,
                source_idx,
                config,
                timeout,
            } => {
                let (streams, stations, warning, error) = discover_source_streams(&config, timeout);
                JobOut::Discover {
                    generation,
                    source_idx,
                    streams,
                    stations,
                    warning,
                    error,
                }
            }
            Job::DiscoverSeedlinkHost {
                generation,
                host_key,
                host,
                sources,
                timeout,
                cache_dir,
                cache_ttl,
                cancel,
            } => {
                let (results, all_streams, reused_conn) = discover_seedlink_host(
                    &host,
                    &sources,
                    timeout,
                    cache_dir.as_deref(),
                    cache_ttl,
                    &cancel,
                );
                JobOut::DiscoverSeedlinkHost {
                    generation,
                    host_key,
                    results,
                    all_streams,
                    reused_conn,
                }
            }
            Job::PollSource {
                generation,
                source_idx,
                client,
                nslcs,
                t0,
                t1,
            } => {
                let result = match client {
                    ArchiveClient::Fdsn(c) => {
                        let reqs: Vec<DataRequest> = nslcs
                            .iter()
                            .map(|n| DataRequest::from_nslc(n, t0, t1))
                            .collect();
                        c.dataselect(&reqs).map_err(|e| e.to_string())
                    }
                    ArchiveClient::WaveServer(c) => {
                        let mut all = Vec::new();
                        let mut last_err = None;
                        for nslc in &nslcs {
                            match c.get_raw(nslc, t0, t1) {
                                Ok(mut traces) => all.append(&mut traces),
                                Err(err) => last_err = Some(err.to_string()),
                            }
                        }
                        if all.is_empty() {
                            match last_err {
                                Some(err) => Err(err),
                                None => Ok(all),
                            }
                        } else {
                            Ok(all)
                        }
                    }
                };
                JobOut::PollSource {
                    generation,
                    source_idx,
                    result,
                }
            }
            Job::Catalog { id, client, query } => JobOut::Catalog {
                id,
                result: client.events(&query).map_err(|err| err.to_string()),
            },
            Job::HistoryFetch {
                seq,
                targets,
                fallback_sources,
                timeout,
                t0,
                t1,
                fallback_stations,
            } => {
                let tracker = HistoryProgressTracker::new(seq, t0, t1, tx.clone());
                let (traces, stations, report) = fetch_history_targets(
                    &targets,
                    &fallback_sources,
                    timeout,
                    t0,
                    t1,
                    Some(&tracker),
                );
                JobOut::HistoryFetch {
                    seq,
                    t0,
                    t1,
                    traces,
                    stations,
                    fallback_stations,
                    report,
                }
            }
        };
        if tx.send(out).is_err() {
            break;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CatalogPhase {
    Idle,
    Loading,
    Ready,
    Failed,
}

impl CatalogPhase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Loading => "loading",
            Self::Ready => "ready",
            Self::Failed => "failed",
        }
    }
}

struct CatalogState {
    items: Vec<CatalogItem>,
    fetched_at: Option<Epoch>,
    phase: CatalogPhase,
    message: Option<MessageView>,
    in_flight: bool,
    request: u64,
    next_at: Option<Epoch>,
    backoff_s: f64,
}

impl CatalogState {
    fn new() -> Self {
        Self {
            items: Vec::new(),
            fetched_at: None,
            phase: CatalogPhase::Idle,
            message: None,
            in_flight: false,
            request: 0,
            next_at: None,
            backoff_s: CATALOG_BACKOFF_MIN_S,
        }
    }

    fn view(&self) -> CatalogView {
        CatalogView {
            state: self.phase.as_str().to_string(),
            items: self.items.clone(),
            fetched_at: self.fetched_at,
            message: self.message.clone(),
        }
    }
}

struct ActiveSource {
    config: DataSourceConfig,
    phase: LinkPhase,
    detail: String,
    subscribed: Vec<Nslc>,
    discover_pending: bool,
    fdsn_client: Option<FdsnClient>,
    ws_client: Option<WaveServerClient>,
    stations: Vec<Station>,
    stations_pending: bool,
    last_poll: Option<Instant>,
    poll_in_flight: bool,
}

/// One multiplexed SeedLink TCP connection shared by every enabled SeedLink
/// [`ActiveSource`] pointing at the same normalized `host:port`.
struct HostSeedLink {
    /// Original `host:port` string for dialing and logging.
    host: String,
    /// Active SeedLink handle shared by all sources on this host.
    handle: Option<SeedLinkHandle>,
    /// Worker reported `Stopped` or exited; reap on next loop pass.
    finished: bool,
    /// Last packet sequence number per station, preserved across reconnects.
    resume: HashMap<StationId, u32>,
    /// Sorted union of NSLCs currently subscribed on the active TCP socket.
    active_streams: Vec<Nslc>,
    /// Already-open SeedLink socket from `INFO STREAMS`, consumed on first start.
    initial_conn: Option<SeedLinkConn>,
    /// Debounced restart deadline set by `subscribe`/`unsubscribe`.
    restart_at: Option<Instant>,
}

impl ActiveSource {
    fn status_view(&self, available_stations: usize) -> SourceStatusView {
        let fdsn_only =
            self.config.protocol == SourceProtocol::Seedlink && !self.config.seedlink_enabled();
        let protocol = if fdsn_only {
            SourceProtocol::Fdsn
        } else {
            self.config.protocol
        };
        let endpoint = if fdsn_only || self.config.protocol == SourceProtocol::Fdsn {
            self.config.effective_fdsn().unwrap_or("").to_string()
        } else {
            self.config.effective_host()
        };
        SourceStatusView {
            id: self.config.id.clone(),
            name: self.config.name.clone(),
            protocol,
            endpoint,
            phase: link_phase_str(self.phase).to_string(),
            detail: self.detail.clone(),
            channels: self.subscribed.len(),
            streams: self.subscribed.iter().map(ToString::to_string).collect(),
            available_stations,
        }
    }

    fn archive_client(&self) -> Option<ArchiveClient> {
        if let Some(c) = &self.fdsn_client {
            Some(ArchiveClient::Fdsn(c.clone()))
        } else {
            self.ws_client
                .as_ref()
                .map(|c| ArchiveClient::WaveServer(c.clone()))
        }
    }
}

struct Actor {
    cfg: EngineConfig,
    clock: Arc<dyn EngineClock>,
    events: Sender<EngineEvent>,
    store: ChannelStore,
    jobs: Sender<Job>,
    workers: Vec<JoinHandle<()>>,
    analysis_tx: Sender<AnalysisJob>,
    analysis: Option<JoinHandle<()>>,
    active: Option<ActiveJob>,
    job_seq: u64,
    /// Stage last sent to the UI. Used so a stage change is never throttled.
    emitted_stage: Option<String>,
    /// Scope channels that have settled during the current wait for data.
    /// A settled channel stays settled until the next wait starts, so a
    /// near-now archive recheck does not take back a counted channel or hold
    /// the job.
    scope_settled: BTreeSet<Nslc>,
    last_progress_emit: Option<Instant>,
    progress_dirty: bool,
    last_stats_now: Option<Epoch>,
    last_evict_now: Option<Epoch>,
    sources: Vec<ActiveSource>,
    /// Multiplexed SeedLink connections keyed by normalized `host:port`.
    host_links: BTreeMap<String, HostSeedLink>,
    /// Cancellation flag shared by in-flight SeedLink `INFO STREAMS` jobs of
    /// the current `generation`.
    discover_cancel: Arc<AtomicBool>,
    generation: u64,
    subscribed: Vec<Nslc>,
    /// User-added live stream subscriptions (from `EngineCommand::Subscribe`)
    /// preserved across SeedLink discovery and source reconnects until
    /// explicitly removed via `EngineCommand::Unsubscribe`.
    extra_subscribed: Vec<Nslc>,
    /// Full catalog of data streams discovered via `INFO STREAMS` across
    /// connected SeedLink servers, searchable on demand without subscribing all.
    available_streams: Vec<Nslc>,
    /// Per-host (`normalize_host_key`) streams discovered via `INFO STREAMS`,
    /// used to route manual subscriptions to the right SeedLink host and report
    /// per-source available station counts.
    host_available_streams: HashMap<String, Vec<Nslc>>,
    phase: LinkPhase,
    dirty: BTreeSet<Nslc>,
    coverage_dirty: bool,
    /// Arrival times of recent live packets.
    packets: VecDeque<Epoch>,
    requests_issued: u64,
    max_request_end: Option<Epoch>,
    last_problem_at: Option<Epoch>,
    suppressed: u32,
    quit: bool,
    viewports: Viewports,
    helicorders: Helicorders,
    /// Windows last given to the scheduler by viewports and helicorders.
    viewport_windows: Vec<VisibleWindow>,
    session: EventSession,
    stations: Vec<Station>,
    /// Session-wide memory of stations that returned finite coordinates, used as
    /// fallback when switching to a relay source whose FDSN omits lat/lon.
    known_stations: HashMap<StationId, Station>,
    /// `(source_idx, station_id)` pairs already queried for FDSN metadata in the
    /// current generation, preventing duplicate cross-source enrichment requests.
    coords_enriched: BTreeSet<(usize, StationId)>,
    stations_pending: bool,
    registry: ModelRegistry,
    /// Present once [`EngineCommand::BuildTables3d`] has opened a table cache.
    tables: Option<ModelRegistry>,
    phasenet: Option<Arc<Picker>>,
    stalta: Option<Arc<Picker>>,
    catalog: CatalogState,
    monitor: MonitorRuntime,
    monitor_tx: Sender<MonitorJob>,
    monitor_rx: Receiver<MonitorOutcome>,
    monitor_thread: Option<JoinHandle<()>>,
    offline_mode: bool,
    offline_files: Vec<String>,
    offline_span: Option<(Epoch, Epoch)>,
    offline_traces: usize,
    history_seq: u64,
    last_station_qc: Vec<StationQcIssue>,
    last_channel_qc: Vec<ChannelQcIssue>,
    last_qc_scan_now: Option<Epoch>,
}

impl Actor {
    fn new(
        config: EngineConfig,
        clock: Arc<dyn EngineClock>,
        events: Sender<EngineEvent>,
        jobs: Sender<Job>,
        workers: Vec<JoinHandle<()>>,
        analysis_tx: Sender<AnalysisJob>,
        analysis: JoinHandle<()>,
    ) -> Self {
        let mut store = ChannelStore::new();
        store.set_policy(config.limits.clone());
        if config.offline {
            store.set_offline(true);
        }
        let offline_mode = config.offline;
        let velocity = velocity_dir(config.data_dir.as_deref());
        Self {
            cfg: config,
            clock,
            events,
            store,
            jobs,
            workers,
            analysis_tx,
            analysis: Some(analysis),
            active: None,
            job_seq: 0,
            emitted_stage: None,
            scope_settled: BTreeSet::new(),
            last_progress_emit: None,
            progress_dirty: false,
            last_stats_now: None,
            last_evict_now: None,
            sources: Vec::new(),
            host_links: BTreeMap::new(),
            discover_cancel: Arc::new(AtomicBool::new(false)),
            generation: 0,
            subscribed: Vec::new(),
            extra_subscribed: Vec::new(),
            available_streams: Vec::new(),
            host_available_streams: HashMap::new(),
            phase: LinkPhase::Disconnected,
            dirty: BTreeSet::new(),
            coverage_dirty: false,
            packets: VecDeque::new(),
            requests_issued: 0,
            max_request_end: None,
            last_problem_at: None,
            suppressed: 0,
            quit: false,
            viewports: Viewports::default(),
            helicorders: Helicorders::default(),
            viewport_windows: Vec::new(),
            session: EventSession::default(),
            stations: Vec::new(),
            known_stations: HashMap::new(),
            coords_enriched: BTreeSet::new(),
            stations_pending: false,
            registry: ModelRegistry::new(velocity),
            tables: None,
            phasenet: None,
            stalta: None,
            catalog: CatalogState::new(),
            monitor: MonitorRuntime::new(),
            monitor_tx: unbounded().0,
            monitor_rx: unbounded().1,
            monitor_thread: None,
            offline_mode,
            offline_files: Vec::new(),
            offline_span: None,
            offline_traces: 0,
            history_seq: 0,
            last_station_qc: Vec::new(),
            last_channel_qc: Vec::new(),
            last_qc_scan_now: None,
        }
    }

    fn effective_now(&self) -> Epoch {
        let now = self.clock.now();
        if let Some((_, max_t)) = self.offline_span
            && self.offline_mode
            && max_t.is_finite()
        {
            now.max(max_t)
        } else {
            now
        }
    }

    fn run(mut self, cmd_rx: Receiver<Msg>, done_rx: Receiver<JobOut>) {
        if !self.cfg.offline {
            self.poll_catalog(false);
        }
        self.emit_saved_events();
        if !self.cfg.offline {
            self.monitor_startup();
        }
        let mut next_tick = Instant::now();
        while !self.quit {
            while let Ok(msg) = cmd_rx.try_recv() {
                self.on_msg(msg);
                if self.quit {
                    break;
                }
            }
            self.flush_progress();
            if self.quit {
                break;
            }
            while let Ok(job) = done_rx.try_recv() {
                self.on_job(job);
            }
            while let Ok(out) = self.monitor_rx.try_recv() {
                self.on_monitor(out);
            }
            let mut sta_triggered = false;
            let link_rxs: Vec<(String, Receiver<SeedLinkEvent>)> = self
                .host_links
                .iter()
                .filter_map(|(k, h)| h.handle.as_ref().map(|sl| (k.clone(), sl.events.clone())))
                .collect();
            for (host_key, rx) in &link_rxs {
                while let Ok(ev) = rx.try_recv() {
                    if self.on_seedlink_host(host_key, ev) {
                        sta_triggered = true;
                    }
                }
            }
            if sta_triggered {
                self.pump_monitor();
            }
            let finished_keys: Vec<String> = self
                .host_links
                .iter_mut()
                .filter_map(|(k, h)| {
                    if h.handle.as_ref().is_some_and(|sl| sl.is_finished()) {
                        h.finished = true;
                    }
                    h.finished.then(|| k.clone())
                })
                .collect();
            for host_key in finished_keys {
                self.reap_host_link(&host_key);
            }
            self.flush_due_host_restarts();
            if Instant::now() >= next_tick {
                self.on_tick();
                next_tick = Instant::now() + self.tick_period();
            }
            let now_inst = Instant::now();
            let mut wake_at = next_tick;
            for link in self.host_links.values() {
                if let Some(deadline) = link.restart_at
                    && deadline < wake_at
                {
                    wake_at = deadline;
                }
            }
            let wait = wake_at.saturating_duration_since(now_inst);
            let active_rxs: Vec<Receiver<SeedLinkEvent>> = self
                .host_links
                .values()
                .filter_map(|h| h.handle.as_ref().map(|sl| sl.events.clone()))
                .collect();
            let monitor_rx = self.monitor_rx.clone();
            let mut sel = crossbeam_channel::Select::new();
            let _cmd = sel.recv(&cmd_rx);
            let _job = sel.recv(&done_rx);
            let _monitor = sel.recv(&monitor_rx);
            for rx in &active_rxs {
                sel.recv(rx);
            }
            let _ = sel.ready_timeout(wait);
        }
        self.shutdown_threads(done_rx);
    }

    fn tick_period(&self) -> Duration {
        if self.cfg.tick.is_zero() {
            DEFAULT_TICK
        } else {
            self.cfg.tick
        }
    }

    fn on_msg(&mut self, msg: Msg) {
        match msg {
            Msg::Cmd(cmd, ack) => {
                self.on_command(cmd);
                let _ = ack.send(());
            }
            Msg::AnalysisProgress {
                id,
                stage,
                done,
                total,
            } => self.on_analysis_progress(id, stage, done, total),
            Msg::AnalysisRow {
                id,
                station,
                update,
            } => self.on_analysis_row(id, &station, update),
            Msg::AnalysisDone { id, result } => self.on_analysis_done(id, result),
            Msg::PickerReady { method, picker } => self.store_picker(method, picker),
            Msg::Coverage {
                nslc,
                t0,
                t1,
                reply,
            } => {
                let now = self.effective_now();
                let _ = reply.send(self.store.coverage(&nslc, t0, t1, now));
            }
            Msg::Inspect(reply) => {
                let _ = reply.send(self.inspect());
            }
            Msg::Samples { nslc, reply } => {
                let n = self
                    .store
                    .buffer(&nslc)
                    .map(qn_core::TraceBuffer::total_samples)
                    .unwrap_or(0);
                let _ = reply.send(n);
            }
            Msg::Viewport { id, reply } => {
                let now = self.effective_now();
                self.refresh_viewports(now);
                let _ = reply.send(self.viewports.resolved(&id, now));
            }
            Msg::RenderReport {
                theme,
                tz_offset_secs,
                version,
                reply,
            } => {
                let _ = reply.send(self.render_report_png(theme, tz_offset_secs, version));
            }
            Msg::SearchStreams {
                query,
                limit,
                reply,
            } => {
                let _ = reply.send(self.search_available_streams(&query, limit));
            }
            Msg::ListAvailableStations { reply } => {
                let _ = reply.send(self.list_available_stations());
            }
            Msg::AnalyzeChannel {
                nslc,
                t0,
                t1,
                calibration,
                reply,
            } => {
                let res = crate::channel_analysis::analyze_channel_from_store(
                    &self.store,
                    &self.stations,
                    &nslc,
                    t0,
                    t1,
                    calibration,
                );
                let _ = reply.send(res);
            }
            Msg::InspectChannel {
                nslc,
                t0,
                t1,
                reply,
            } => {
                let _ = reply.send(self.inspect_channel_details(&nslc, t0, t1));
            }
            Msg::ActiveFdsnEndpoints { reply } => {
                let mut urls = Vec::new();
                for src in &self.sources {
                    if !src.config.fdsn_enabled() {
                        continue;
                    }
                    if let Some(raw) = src.config.effective_fdsn() {
                        let u = raw.trim().to_string();
                        if !u.is_empty() && !urls.contains(&u) {
                            urls.push(u);
                        }
                    }
                }
                let _ = reply.send(urls);
            }
        }
    }

    fn station_meta_lookup(&self) -> HashMap<StationId, &Station> {
        let mut by_id: HashMap<StationId, &Station> = HashMap::new();
        for (id, st) in &self.known_stations {
            by_id.insert(id.clone(), st);
        }
        for st in &self.stations {
            by_id.insert(st.id.clone(), st);
        }
        by_id
    }

    fn search_available_streams(&self, query: &str, limit: usize) -> Vec<Nslc> {
        let needle = query.trim().to_ascii_uppercase();
        if needle.is_empty() || limit == 0 {
            return Vec::new();
        }
        let max_items = limit.min(200);
        let local_meta = self.station_meta_lookup();
        let global = qn_net::global_catalog();
        let mut ranked: Vec<(u8, &Nslc)> = Vec::new();
        for nslc in &self.available_streams {
            if self.subscribed.binary_search(nslc).is_ok() {
                continue;
            }
            let sta = nslc.sta.to_ascii_uppercase();
            let net = nslc.net.to_ascii_uppercase();
            let cha = nslc.cha.to_ascii_uppercase();
            let loc = nslc.loc.to_ascii_uppercase();
            let rank = if sta == needle {
                0
            } else if sta.starts_with(&needle) {
                1
            } else if format!("{net}.{sta}").starts_with(&needle)
                || format!("{net}.{sta}.{loc}.{cha}").starts_with(&needle)
            {
                2
            } else if sta.contains(&needle)
                || net == needle
                || format!("{net}.{sta}.{loc}.{cha}").contains(&needle)
            {
                3
            } else {
                let sid = StationId::new(&nslc.net, &nslc.sta);
                let name = local_meta
                    .get(&sid)
                    .map(|s| s.name.as_str())
                    .or_else(|| {
                        global
                            .as_ref()
                            .and_then(|g| g.get(&sid))
                            .map(|e| e.name.as_str())
                    })
                    .unwrap_or("");
                if !name.is_empty() && name.to_ascii_uppercase().contains(&needle) {
                    4
                } else {
                    continue;
                }
            };
            ranked.push((rank, nslc));
        }
        ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        ranked
            .into_iter()
            .take(max_items)
            .map(|(_, n)| n.clone())
            .collect()
    }

    fn list_available_stations(&self) -> Vec<AvailableServerStation> {
        let mut grouped: BTreeMap<(String, String), Vec<&Nslc>> = BTreeMap::new();
        for nslc in &self.available_streams {
            grouped
                .entry((nslc.net.clone(), nslc.sta.clone()))
                .or_default()
                .push(nslc);
        }
        let local_meta = self.station_meta_lookup();
        let global = qn_net::global_catalog();
        let mut out = Vec::with_capacity(grouped.len());
        for ((net, sta), nslcs) in grouped {
            let sid = StationId::new(&net, &sta);
            let local = local_meta.get(&sid).copied();
            let glob = global.as_ref().and_then(|g| g.get(&sid));
            let (lat, lon) = match local {
                Some(st) if st.lat.is_finite() && st.lon.is_finite() => {
                    (Some(st.lat), Some(st.lon))
                }
                _ => match glob {
                    Some(g) if g.lat.is_finite() && g.lon.is_finite() => (Some(g.lat), Some(g.lon)),
                    _ => (None, None),
                },
            };
            let name = local
                .map(|st| st.name.as_str())
                .filter(|s| !s.is_empty() && *s != sta)
                .or_else(|| glob.map(|g| g.name.as_str()).filter(|s| !s.is_empty()))
                .unwrap_or("")
                .to_string();
            let subscribed = nslcs
                .iter()
                .any(|n| self.subscribed.binary_search(n).is_ok());
            let channels = nslcs.into_iter().map(ToString::to_string).collect();
            out.push(AvailableServerStation {
                net,
                sta,
                name,
                lat,
                lon,
                channels,
                subscribed,
            });
        }
        out
    }

    fn on_command(&mut self, cmd: EngineCommand) {
        match cmd {
            EngineCommand::Connect(src) => self.connect_sources(vec![src.into()], false),
            EngineCommand::ConnectSources(list) => self.connect_sources(list, false),
            EngineCommand::ReconnectSources(list) => self.connect_sources(list, true),
            EngineCommand::RefreshSourceFdsn(id) => self.refresh_source_fdsn(&id),
            EngineCommand::ApplyGlobalCatalog => self.rebuild_stations(),
            EngineCommand::Disconnect => self.disconnect(),
            EngineCommand::Subscribe(nslcs) => self.subscribe(nslcs),
            EngineCommand::Unsubscribe(nslcs) => self.unsubscribe(&nslcs),
            EngineCommand::SetVisible(windows) => {
                if self.viewports.is_empty() && self.helicorders.is_empty() {
                    self.store.set_visible(windows);
                    self.coverage_dirty = true;
                }
            }
            EngineCommand::SetViewport(spec) => {
                if self.viewports.set(spec) {
                    self.refresh_viewports(self.effective_now());
                    self.ensure_viewport_stations();
                    self.emit_frames();
                }
            }
            EngineCommand::SetHelicorder(spec) => {
                if self.helicorders.set(spec) {
                    self.refresh_viewports(self.effective_now());
                    self.ensure_viewport_stations();
                    self.emit_frames();
                }
            }
            EngineCommand::RemoveViewport(id) => {
                let dropped = self.viewports.remove(&id) || self.helicorders.remove(&id);
                if dropped {
                    self.refresh_viewports(self.clock.now());
                }
            }
            EngineCommand::NewEvent => self.new_event(),
            EngineCommand::LoadCatalogEvent { id } => self.load_catalog_event(id),
            EngineCommand::PlacePick { nslc, phase, time } => {
                if self.refuse_if_busy() {
                    return;
                }
                let result = self.session.place(nslc.clone(), phase, time);
                self.grow_scope_after(result, &nslc);
                self.finish_edit(result);
            }
            EngineCommand::MovePick { id, time } => {
                self.pick_edit_growing(&id, |session| session.move_pick(&id, time));
            }
            EngineCommand::SetPhase { id, phase } => {
                self.pick_edit(|session| session.set_phase(&id, phase));
            }
            EngineCommand::SetUncertainty { id, uncertainty } => {
                self.pick_edit(|session| session.set_uncertainty(&id, uncertainty));
            }
            EngineCommand::SetPolarity { id, polarity } => {
                self.pick_edit(|session| session.set_polarity(&id, polarity));
            }
            EngineCommand::SetWeight { id, weight } => {
                self.pick_edit(|session| session.set_weight(&id, weight));
            }
            EngineCommand::DeletePick { id } => {
                self.pick_edit(|session| session.delete_pick(&id));
            }
            EngineCommand::AssociatePick { id } => {
                self.pick_edit_growing(&id, |session| session.associate_pick(&id));
            }
            EngineCommand::UnassociatePick { id } => {
                self.pick_edit(|session| session.unassociate_pick(&id));
            }
            EngineCommand::SelectEvent { id } => self.select_event(&id),
            EngineCommand::RemoveEvent { id, keep_picks } => self.remove_event(&id, keep_picks),
            EngineCommand::ClearWorkspace => self.clear_workspace(),
            EngineCommand::Undo => {
                if self.refuse_if_busy() {
                    return;
                }
                let applied = self.session.undo();
                self.finish_history(applied, MessageView::new("event.nothing_to_undo"));
            }
            EngineCommand::Redo => {
                if self.refuse_if_busy() {
                    return;
                }
                let applied = self.session.redo();
                self.finish_history(applied, MessageView::new("event.nothing_to_redo"));
            }
            EngineCommand::AutoPick {
                method,
                channels,
                t0,
                t1,
            } => {
                if self.refuse_if_busy() {
                    return;
                }
                self.auto_pick(method, channels, t0, t1);
            }
            EngineCommand::Locate {
                model,
                station_terms,
            } => {
                if self.refuse_if_busy() {
                    return;
                }
                self.start_locate(model, station_terms);
            }
            EngineCommand::ComputeMagnitudes => {
                if self.refuse_if_busy() {
                    return;
                }
                self.compute_magnitudes();
            }
            EngineCommand::CancelJob => self.cancel_requested(),
            EngineCommand::BuildTables3d => self.build_tables(),
            EngineCommand::RefreshCatalog => self.poll_catalog(true),
            EngineCommand::SaveEvent => {
                let _ = self.save_event();
            }
            EngineCommand::OpenEvent { path } => self.open_event(&path),
            EngineCommand::ExportEvent { format } => self.export_event(format),
            EngineCommand::ListSavedEvents => self.emit_saved_events(),
            EngineCommand::OpenAutoEvent { id } => self.open_auto_event(&id),
            EngineCommand::MonitorDeleteAutoEvent { id } => self.monitor_delete_auto_event(&id),
            EngineCommand::MonitorStart => self.monitor_start(),
            EngineCommand::MonitorStop => self.monitor_stop(),
            EngineCommand::MonitorConfigure(settings) => self.monitor_configure(settings),
            EngineCommand::MonitorReplay { t0, t1, speed } => self.monitor_replay(t0, t1, speed),
            EngineCommand::LoadMseed {
                paths,
                append,
                fallback_stations,
            } => self.load_mseed(paths, append, fallback_stations),
            EngineCommand::FetchHistory {
                fdsn_url,
                protocol,
                filter,
                t0,
                t1,
                channels,
                targets,
                fallback_sources,
                fallback_stations,
            } => self.fetch_history(
                fdsn_url,
                protocol,
                filter,
                t0,
                t1,
                channels,
                targets,
                fallback_sources,
                fallback_stations,
            ),
            EngineCommand::RefreshResponses { clear_missing } => {
                self.refresh_responses(clear_missing);
            }
            EngineCommand::Shutdown => self.quit = true,
        }
    }

    fn reset_discover_cancel(&mut self) {
        self.discover_cancel.store(true, Ordering::SeqCst);
        self.discover_cancel = Arc::new(AtomicBool::new(false));
    }

    fn connect_sources(&mut self, list: Vec<DataSourceConfig>, force_refresh: bool) {
        let enabled: Vec<DataSourceConfig> = list
            .into_iter()
            .filter(|s| s.enabled)
            .enumerate()
            .map(|(idx, mut cfg)| {
                if cfg.id.trim().is_empty() {
                    cfg.id = format!("src-{idx}");
                }
                if cfg.poll_secs == 0 {
                    cfg.poll_secs = 10;
                }
                cfg
            })
            .collect();

        if enabled.is_empty() {
            let old_name = self.aggregate_source_name();
            self.reset_discover_cancel();
            self.stop_all_links();
            if let Some(name) = old_name {
                self.phase = LinkPhase::Disconnected;
                self.emit_status(&name, String::new());
            }
            self.remember_known_stations();
            self.generation = self.generation.wrapping_add(1);
            self.sources.clear();
            self.host_links.clear();
            self.subscribed.clear();
            self.available_streams.clear();
            self.host_available_streams.clear();
            self.stations.clear();
            self.coords_enriched.clear();
            self.stations_pending = false;
            self.monitor.reset_backfill();
            self.monitor.reset_schedule();
            self.monitor.sta.reset();
            self.store.reset_fetch_ledger();
            self.store.set_live(Vec::<Nslc>::new());
            self.coverage_dirty = true;
            self.phase = LinkPhase::Disconnected;
            self.emit(EngineEvent::StationsUpdated {
                stations: Vec::new(),
            });
            self.emit_all_status();
            return;
        }

        // If the user explicitly triggered a refresh with zero config/order
        // changes and all current sources are healthy, run a full refresh so
        // manual "Apply & Connect" can still force rediscovery when desired.
        let identical_and_healthy = enabled.len() == self.sources.len()
            && self.sources.iter().zip(enabled.iter()).all(|(cur, next)| {
                cur.config.id == next.id
                    && same_stream_config(&cur.config, next)
                    && same_fdsn_config(&cur.config, next)
                    && !cur.discover_pending
                    && !matches!(cur.phase, LinkPhase::Error | LinkPhase::Disconnected)
            });
        let full_reset = self.sources.is_empty() || (identical_and_healthy && force_refresh);

        self.remember_known_stations();
        let prev_subscribed = self.subscribed.clone();
        self.reset_discover_cancel();
        self.generation = self.generation.wrapping_add(1);
        self.coords_enriched.clear();

        let mut old_by_id: HashMap<String, ActiveSource> = if full_reset {
            let old_name = self.aggregate_source_name();
            self.stop_all_links();
            if let Some(name) = old_name {
                self.phase = LinkPhase::Disconnected;
                self.emit_status(&name, String::new());
            }
            self.sources.clear();
            self.host_links.clear();
            self.available_streams.clear();
            self.host_available_streams.clear();
            HashMap::new()
        } else {
            self.sources
                .drain(..)
                .map(|src| (src.config.id.clone(), src))
                .collect()
        };

        // Group SeedLink discovery requests by normalized `host:port` so multiple
        // new/changed sources targeting the same server issue only one
        // `INFO STREAMS` query and share a single TCP socket.
        let mut sl_discover_groups: BTreeMap<String, (String, Vec<(usize, DataSourceConfig)>)> =
            BTreeMap::new();
        let mut sl_ready_hosts: Vec<String> = Vec::new();
        let mut desired_hosts: BTreeSet<String> = BTreeSet::new();
        let mut fetch_stations_for: Vec<usize> = Vec::new();

        for (idx, cfg) in enabled.into_iter().enumerate() {
            if let Some(mut prev) = old_by_id.remove(&cfg.id)
                && same_stream_config(&prev.config, &cfg)
                && !prev.discover_pending
                && !matches!(prev.phase, LinkPhase::Error | LinkPhase::Disconnected)
            {
                let old_cfg = prev.config.clone();
                prev.config = cfg.clone();
                prev.poll_in_flight = false;

                if !same_fdsn_config(&old_cfg, &cfg) {
                    prev.fdsn_client = self.build_fdsn_client(&cfg);
                    prev.stations.clear();
                    prev.stations_pending = prev.fdsn_client.is_some();
                    fetch_stations_for.push(idx);
                } else if prev.stations_pending {
                    fetch_stations_for.push(idx);
                }

                if cfg.seedlink_enabled() {
                    let host = cfg.effective_host();
                    if !host.is_empty() {
                        let host_key = normalize_host_key(&host);
                        desired_hosts.insert(host_key.clone());
                        self.ensure_host_link(&host_key, &host);
                        if !sl_ready_hosts.contains(&host_key) {
                            sl_ready_hosts.push(host_key);
                        }
                    }
                }
                self.sources.push(prev);
                continue;
            }

            let fdsn_client = self.build_fdsn_client(&cfg);
            let ws_client = matches!(
                cfg.protocol,
                SourceProtocol::Winston | SourceProtocol::Earthworm
            )
            .then(|| {
                let host = cfg.effective_host();
                (!host.is_empty())
                    .then(|| WaveServerClient::new(host).with_timeout(self.cfg.fdsn_timeout))
            })
            .flatten();

            let fdsn_only = cfg.protocol == SourceProtocol::Seedlink && !cfg.seedlink_enabled();
            let needs_discover = if fdsn_only {
                false
            } else {
                match cfg.protocol {
                    SourceProtocol::Seedlink => {
                        cfg.discover_taiwan
                            || !cfg.filter.trim().is_empty()
                            || cfg.streams.is_empty()
                    }
                    SourceProtocol::Fdsn | SourceProtocol::Winston | SourceProtocol::Earthworm => {
                        cfg.streams.is_empty()
                    }
                }
            };

            let explicit = cfg.streams.clone();
            self.sources.push(ActiveSource {
                config: cfg.clone(),
                phase: if fdsn_only {
                    LinkPhase::Connected
                } else {
                    LinkPhase::Connecting
                },
                detail: if fdsn_only {
                    String::new()
                } else if needs_discover {
                    "discovering streams".into()
                } else {
                    String::new()
                },
                subscribed: Vec::new(),
                discover_pending: needs_discover,
                fdsn_client,
                ws_client,
                stations: Vec::new(),
                stations_pending: needs_discover || fdsn_only,
                last_poll: None,
                poll_in_flight: false,
            });

            if fdsn_only {
                // FDSN-only source: participates in station metadata & archive
                // backfill in priority order without opening a SeedLink socket.
                continue;
            } else if cfg.protocol == SourceProtocol::Seedlink {
                let host = cfg.effective_host();
                if host.is_empty() {
                    self.sources[idx].discover_pending = false;
                    self.sources[idx].stations_pending = false;
                    self.sources[idx].phase = LinkPhase::Error;
                    self.sources[idx].detail = "empty SeedLink host".into();
                    continue;
                }
                let host_key = normalize_host_key(&host);
                desired_hosts.insert(host_key.clone());
                self.ensure_host_link(&host_key, &host);
                if needs_discover {
                    sl_discover_groups
                        .entry(host_key)
                        .or_insert_with(|| (host, Vec::new()))
                        .1
                        .push((idx, cfg));
                } else {
                    self.sources[idx].subscribed = explicit;
                    sort_unique(&mut self.sources[idx].subscribed);
                    if !sl_ready_hosts.contains(&host_key) {
                        sl_ready_hosts.push(host_key);
                    }
                    fetch_stations_for.push(idx);
                }
            } else if needs_discover {
                let _ = self.jobs.send(Job::Discover {
                    generation: self.generation,
                    source_idx: idx,
                    config: cfg,
                    timeout: self.cfg.discover_timeout,
                });
            } else {
                self.sources[idx].subscribed = explicit;
                sort_unique(&mut self.sources[idx].subscribed);
                self.sources[idx].phase = LinkPhase::Connected;
                self.sources[idx].detail.clear();
                fetch_stations_for.push(idx);
            }
        }

        // Stop and remove SeedLink host sockets that are no longer referenced by
        // any enabled SeedLink source, while leaving unchanged hosts connected.
        let obsolete_hosts: Vec<String> = self
            .host_links
            .keys()
            .filter(|k| !desired_hosts.contains(*k))
            .cloned()
            .collect();
        for host_key in obsolete_hosts {
            self.stop_host_link(&host_key);
            self.host_links.remove(&host_key);
        }

        self.rebuild_subscribed();
        if self.subscribed != prev_subscribed {
            self.monitor.reset_backfill();
            self.monitor.reset_schedule();
            self.monitor.sta.reset();
        }
        self.store.reset_fetch_ledger();
        self.coverage_dirty = true;

        let cache_ttl = if force_refresh {
            Duration::ZERO
        } else {
            self.cfg.info_cache_ttl
        };
        for (host_key, (host, group)) in sl_discover_groups {
            let _ = self.jobs.send(Job::DiscoverSeedlinkHost {
                generation: self.generation,
                host_key,
                host,
                sources: group,
                timeout: self.cfg.discover_timeout,
                cache_dir: self.cfg.data_dir.clone(),
                cache_ttl,
                cancel: Arc::clone(&self.discover_cancel),
            });
        }

        for host_key in sl_ready_hosts {
            self.sync_host_link(&host_key, false);
        }

        for idx in fetch_stations_for {
            if self.sources[idx].config.protocol == SourceProtocol::Seedlink
                && !self.sources[idx].config.seedlink_enabled()
            {
                continue;
            }
            self.fetch_source_stations(idx);
        }

        if !self.sources.iter().any(|s| s.discover_pending) {
            self.fetch_fdsn_only_stations();
        }

        self.rebuild_stations();
        self.enrich_missing_station_coords();
        self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
        self.emit_all_status();
    }

    fn build_fdsn_client(&mut self, cfg: &DataSourceConfig) -> Option<FdsnClient> {
        match cfg.effective_fdsn() {
            Some(url) => match validate_http_base_url(url) {
                Ok(()) => Some(FdsnClient::new(url).with_timeout(self.cfg.fdsn_timeout)),
                Err(err) => {
                    self.problem(format!("{}: {err}", cfg.name));
                    None
                }
            },
            None => None,
        }
    }

    /// Force-refreshes FDSN metadata and resets the archive fetch ledger for a
    /// single active source without interrupting any SeedLink TCP connection.
    fn refresh_source_fdsn(&mut self, id: &str) {
        let Some(idx) = self.sources.iter().position(|s| s.config.id == id) else {
            return;
        };
        let Some(client) = self.sources[idx].fdsn_client.clone() else {
            return;
        };
        client.clear_etag_cache();
        for st in &self.sources[idx].stations {
            self.known_stations.remove(&st.id);
        }
        self.sources[idx].stations.clear();
        self.coords_enriched.retain(|(src_idx, _)| *src_idx != idx);
        self.store.reset_fetch_ledger();
        self.coverage_dirty = true;

        let fdsn_only = self.sources[idx].config.protocol == SourceProtocol::Seedlink
            && !self.sources[idx].config.seedlink_enabled();
        if fdsn_only {
            self.sources[idx].stations_pending = true;
            self.fetch_fdsn_only_stations();
        } else {
            self.fetch_source_stations(idx);
        }
        self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
    }

    fn load_mseed(&mut self, paths: Vec<PathBuf>, append: bool, fallback_stations: Vec<Station>) {
        if paths.is_empty() {
            return;
        }
        self.stop_all_links();
        self.sources.clear();
        self.offline_mode = true;
        self.store.set_offline(true);
        self.store.set_live(Vec::<Nslc>::new());

        let mut expanded_paths: Vec<PathBuf> = Vec::with_capacity(paths.len());
        for path in paths {
            if path.is_dir() {
                if let Ok(rd) = std::fs::read_dir(&path) {
                    let mut children: Vec<PathBuf> = rd
                        .filter_map(Result::ok)
                        .map(|e| e.path())
                        .filter(|p| {
                            p.is_file()
                                && !p
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .is_some_and(|n| n.starts_with('.'))
                        })
                        .collect();
                    children.sort();
                    expanded_paths.extend(children);
                }
            } else {
                expanded_paths.push(path);
            }
        }

        let mut decoded: Vec<Trace> = Vec::new();
        let mut decoded_stations: Vec<Station> = Vec::new();
        let mut loaded_names: Vec<String> = Vec::new();
        let mut loaded_formats: Vec<&'static str> = Vec::new();
        for path in &expanded_paths {
            let label = path
                .file_name()
                .and_then(|s| s.to_str())
                .map_or_else(|| path.display().to_string(), str::to_string);
            match std::fs::read(path) {
                Ok(bytes) => match crate::waveform_io::read_waveform_file(path, &bytes) {
                    Ok(loaded) if !loaded.traces.is_empty() => {
                        decoded.extend(loaded.traces);
                        decoded_stations.extend(loaded.stations);
                        loaded_names.push(label);
                        if !loaded_formats.contains(&loaded.format) {
                            loaded_formats.push(loaded.format);
                        }
                    }
                    Ok(_) => self.problem(format!("{label}: no waveform records")),
                    Err(err) => self.problem(format!("{label}: {err}")),
                },
                Err(err) => self.problem(format!("{label}: {err}")),
            }
        }
        if decoded.is_empty() {
            return;
        }
        log::info!(
            target: "qn_engine::service",
            "waveform import: loaded {} file(s) [{}] -> {} trace(s)",
            loaded_names.len(),
            loaded_formats.join(", "),
            decoded.len(),
        );

        if !append {
            self.abandon_job();
            self.store.clear();
            self.subscribed.clear();
            self.stations.clear();
            self.offline_files.clear();
            self.offline_span = None;
            self.offline_traces = 0;
            self.session.clear_workspace();
        }

        let mut min_t = self.offline_span.map_or(f64::INFINITY, |(t0, _)| t0);
        let mut max_t = self.offline_span.map_or(f64::NEG_INFINITY, |(_, t1)| t1);
        let mut rates: HashMap<Nslc, f64> = HashMap::new();
        let now = self.clock.now();
        for trace in decoded {
            if trace.data.is_empty() || !trace.start.is_finite() || !trace.rate.is_finite() {
                continue;
            }
            let nslc = trace.nslc.clone();
            let t0 = trace.start;
            let t1 = trace.end_exclusive();
            if t0 < min_t {
                min_t = t0;
            }
            if t1 > max_t {
                max_t = t1;
            }
            rates.entry(nslc.clone()).or_insert(trace.rate);
            self.viewports.note_samples(&nslc, t0, t1);
            self.helicorders.note_samples(&nslc, t0, t1);
            self.store.insert_live(trace, now);
            self.dirty.insert(nslc.clone());
            if !self.subscribed.contains(&nslc) {
                self.subscribed.push(nslc);
            }
            self.offline_traces += 1;
        }
        sort_unique(&mut self.subscribed);
        for name in loaded_names {
            if !self.offline_files.contains(&name) {
                self.offline_files.push(name);
            }
        }
        if !(min_t.is_finite() && max_t.is_finite() && max_t > min_t) {
            return;
        }
        self.offline_span = Some((min_t, max_t));

        // Merge station metadata: file header coords + existing stations + live fallback + bundled GDMS stations.
        let mut hints = decoded_stations;
        hints.extend(self.stations.clone());
        hints.extend(fallback_stations);
        self.stations = build_offline_stations(&self.subscribed, &rates, &hints);
        enrich_stations_from_response_db(&mut self.stations, 0.5 * (min_t + max_t));
        self.stations_pending = false;
        self.coverage_dirty = true;
        self.auto_queue_tables();

        self.emit(EngineEvent::StationsUpdated {
            stations: self.stations.clone(),
        });
        let nslcs: Vec<Nslc> = self.dirty.iter().cloned().collect();
        let version = nslcs
            .iter()
            .filter_map(|n| self.store.buffer(n).map(qn_core::TraceBuffer::version))
            .max()
            .unwrap_or(0);
        self.dirty.clear();
        if !nslcs.is_empty() {
            self.emit(EngineEvent::DataChanged { nslcs, version });
        }
        self.emit(EngineEvent::MseedLoaded(MseedLoadedView {
            files: self.offline_files.clone(),
            channels: self.subscribed.clone(),
            t0: min_t,
            t1: max_t,
            traces: self.offline_traces,
        }));
        self.refresh_station_qc(true);
        if !append {
            self.event_replaced();
        } else {
            self.emit_event();
            self.emit_frames();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_history(
        &mut self,
        fdsn_url: Option<String>,
        protocol: Option<SourceProtocol>,
        filter: Option<String>,
        t0: Epoch,
        t1: Epoch,
        channels: Vec<Nslc>,
        targets: Vec<HistoryFetchTarget>,
        fallback_sources: Vec<HistoryFallbackSource>,
        fallback_stations: Vec<Station>,
    ) {
        const HISTORY_MAX_S: f64 = 6.0 * 3600.0;

        if !(t0.is_finite() && t1.is_finite() && t1 > t0) {
            self.emit(EngineEvent::HistoryState(HistoryView {
                state: "error".into(),
                t0: None,
                t1: None,
                channels: Vec::new(),
                traces: 0,
                error: Some("invalid time range".into()),
                progress: None,
                report: None,
            }));
            return;
        }
        if t1 - t0 > HISTORY_MAX_S {
            self.emit(EngineEvent::HistoryState(HistoryView {
                state: "error".into(),
                t0: Some(t0),
                t1: Some(t1),
                channels: Vec::new(),
                traces: 0,
                error: Some("time span exceeds 6 hours".into()),
                progress: None,
                report: None,
            }));
            return;
        }
        if !targets.is_empty() && targets.iter().all(|target| target.channels.is_empty()) {
            self.emit(EngineEvent::HistoryState(HistoryView {
                state: "error".into(),
                t0: Some(t0),
                t1: Some(t1),
                channels: Vec::new(),
                traces: 0,
                error: Some("no stations selected".into()),
                progress: None,
                report: None,
            }));
            return;
        }

        self.stop_all_links();
        self.offline_mode = true;
        self.store.set_offline(true);
        self.store.set_live(Vec::<Nslc>::new());
        self.abandon_job();

        let resolved_targets = if !targets.is_empty() {
            targets
        } else {
            let protocol = protocol.unwrap_or(SourceProtocol::Fdsn);
            let endpoint = fdsn_url
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| SourceConfig::taiwan().fdsn);
            let filter = filter.unwrap_or_default();
            vec![HistoryFetchTarget {
                protocol,
                endpoint,
                filter,
                channels,
                ..HistoryFetchTarget::default()
            }]
        };
        let timeout = self.cfg.fdsn_timeout.max(Duration::from_secs(60));

        self.history_seq = self.history_seq.wrapping_add(1);
        let seq = self.history_seq;
        self.emit(EngineEvent::HistoryState(HistoryView {
            state: "loading".into(),
            t0: Some(t0),
            t1: Some(t1),
            channels: Vec::new(),
            traces: 0,
            error: None,
            progress: Some(HistoryProgressView {
                stage: "discovering".into(),
                done: 0,
                total: 0,
                elapsed_s: 0.0,
                eta_s: None,
            }),
            report: None,
        }));
        if self
            .jobs
            .send(Job::HistoryFetch {
                seq,
                targets: resolved_targets,
                fallback_sources,
                timeout,
                t0,
                t1,
                fallback_stations,
            })
            .is_err()
        {
            self.emit(EngineEvent::HistoryState(HistoryView {
                state: "error".into(),
                t0: Some(t0),
                t1: Some(t1),
                channels: Vec::new(),
                traces: 0,
                error: Some("archive workers have stopped".into()),
                progress: None,
                report: None,
            }));
        }
    }

    fn on_history_progress(
        &mut self,
        seq: u64,
        t0: Epoch,
        t1: Epoch,
        progress: HistoryProgressView,
    ) {
        if seq != self.history_seq {
            return;
        }
        self.emit(EngineEvent::HistoryState(HistoryView {
            state: "loading".into(),
            t0: Some(t0),
            t1: Some(t1),
            channels: Vec::new(),
            traces: 0,
            error: None,
            progress: Some(progress),
            report: None,
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn on_history_fetch(
        &mut self,
        seq: u64,
        t0: Epoch,
        t1: Epoch,
        traces: Result<Vec<Trace>, String>,
        fetched_stations: Vec<Station>,
        fallback_stations: Vec<Station>,
        report: Option<HistoryReport>,
    ) {
        if seq != self.history_seq {
            return;
        }
        let decoded = match traces {
            Ok(list) if !list.is_empty() => list,
            Ok(_) => {
                self.emit(EngineEvent::HistoryState(HistoryView {
                    state: "error".into(),
                    t0: Some(t0),
                    t1: Some(t1),
                    channels: Vec::new(),
                    traces: 0,
                    error: Some("no waveform data available in this time range".into()),
                    progress: None,
                    report,
                }));
                return;
            }
            Err(err) => {
                self.problem(format!("history fetch failed: {err}"));
                self.emit(EngineEvent::HistoryState(HistoryView {
                    state: "error".into(),
                    t0: Some(t0),
                    t1: Some(t1),
                    channels: Vec::new(),
                    traces: 0,
                    error: Some(err),
                    progress: None,
                    report,
                }));
                return;
            }
        };

        self.abandon_job();
        self.store.clear();
        self.subscribed.clear();
        self.stations.clear();
        self.offline_files.clear();
        self.offline_span = Some((t0, t1));
        self.offline_traces = 0;
        self.session.clear_workspace();

        let now = self.clock.now();
        let mut rates: HashMap<Nslc, f64> = HashMap::new();
        for trace in decoded {
            if trace.data.is_empty() || !trace.start.is_finite() || !trace.rate.is_finite() {
                continue;
            }
            let nslc = trace.nslc.clone();
            let s0 = trace.start;
            let s1 = trace.end_exclusive();
            rates.entry(nslc.clone()).or_insert(trace.rate);
            self.viewports.note_samples(&nslc, s0, s1);
            self.helicorders.note_samples(&nslc, s0, s1);
            self.store.insert_live(trace, now);
            self.dirty.insert(nslc.clone());
            if !self.subscribed.contains(&nslc) {
                self.subscribed.push(nslc);
            }
            self.offline_traces += 1;
        }
        sort_unique(&mut self.subscribed);

        let mut hints = fetched_stations;
        hints.extend(fallback_stations);
        self.stations = build_offline_stations(&self.subscribed, &rates, &hints);
        enrich_stations_from_response_db(&mut self.stations, 0.5 * (t0 + t1));
        self.stations_pending = false;
        self.coverage_dirty = true;
        self.auto_queue_tables();

        self.emit(EngineEvent::StationsUpdated {
            stations: self.stations.clone(),
        });
        let nslcs: Vec<Nslc> = self.dirty.iter().cloned().collect();
        let version = nslcs
            .iter()
            .filter_map(|n| self.store.buffer(n).map(qn_core::TraceBuffer::version))
            .max()
            .unwrap_or(0);
        self.dirty.clear();
        if !nslcs.is_empty() {
            self.emit(EngineEvent::DataChanged { nslcs, version });
        }
        self.emit(EngineEvent::HistoryState(HistoryView {
            state: "ready".into(),
            t0: Some(t0),
            t1: Some(t1),
            channels: self.subscribed.clone(),
            traces: self.offline_traces,
            error: None,
            progress: None,
            report,
        }));
        self.refresh_station_qc(true);
        self.event_replaced();
    }

    fn disconnect(&mut self) {
        let name = self.aggregate_source_name();
        self.reset_discover_cancel();
        self.stop_all_links();
        self.remember_known_stations();
        self.generation = self.generation.wrapping_add(1);
        self.sources.clear();
        self.subscribed.clear();
        self.available_streams.clear();
        self.host_available_streams.clear();
        self.stations.clear();
        self.coords_enriched.clear();
        if !self.last_station_qc.is_empty() || !self.last_channel_qc.is_empty() {
            self.last_station_qc.clear();
            self.last_channel_qc.clear();
            self.emit(EngineEvent::StationQc {
                stations: Vec::new(),
                channels: Vec::new(),
            });
        }
        self.last_qc_scan_now = None;
        self.store.reset_fetch_ledger();
        self.store.set_live(Vec::<Nslc>::new());
        self.coverage_dirty = true;
        self.stations_pending = false;
        self.monitor.reset_backfill();
        self.monitor.reset_schedule();
        self.monitor.sta.reset();
        self.emit(EngineEvent::MonitorScan(None));
        self.emit(EngineEvent::StationsUpdated {
            stations: Vec::new(),
        });
        if let Some(name) = name {
            self.phase = LinkPhase::Disconnected;
            self.emit_status(&name, String::new());
        }
        self.emit(EngineEvent::SourcesStatus(Vec::new()));
        self.pump_waiting();
        self.emit_monitor_view(true);
    }

    fn subscribe(&mut self, nslcs: Vec<Nslc>) {
        if nslcs.is_empty() {
            return;
        }
        self.extra_subscribed.extend(nslcs.iter().cloned());
        sort_unique(&mut self.extra_subscribed);
        let Some(fallback_idx) = self
            .sources
            .iter()
            .position(|s| s.config.seedlink_enabled())
            .or_else(|| (!self.sources.is_empty()).then_some(0))
        else {
            return;
        };
        let any_seedlink_discovering = self
            .sources
            .iter()
            .any(|s| s.config.seedlink_enabled() && s.discover_pending);
        let mut added_by_source: BTreeMap<usize, Vec<Nslc>> = BTreeMap::new();
        for n in nslcs {
            let matched_idx = self
                .sources
                .iter()
                .enumerate()
                .find(|(_, src)| {
                    if !src.config.seedlink_enabled() {
                        return false;
                    }
                    let key = normalize_host_key(&src.config.effective_host());
                    self.host_available_streams
                        .get(&key)
                        .is_some_and(|list| list.binary_search(&n).is_ok())
                })
                .map(|(idx, _)| idx);
            let target_idx = match matched_idx {
                Some(idx) => idx,
                // While initial SeedLink discovery is still in flight, keep the
                // subscription queued in `extra_subscribed` so
                // `on_discover_seedlink_host` routes it to the right host once
                // `INFO STREAMS` completes.
                None if any_seedlink_discovering => continue,
                None => fallback_idx,
            };
            if !self.sources[target_idx].subscribed.contains(&n) {
                self.sources[target_idx].subscribed.push(n.clone());
                added_by_source.entry(target_idx).or_default().push(n);
            }
        }
        if added_by_source.is_empty() {
            self.ensure_viewport_stations();
            return;
        }
        let known: Vec<Station> = self.known_stations.values().cloned().collect();
        let mut hosts_to_restart: BTreeSet<String> = BTreeSet::new();
        let mut fetch_targets: Vec<usize> = Vec::new();
        for (target_idx, _added) in added_by_source {
            sort_unique(&mut self.sources[target_idx].subscribed);
            if self.sources[target_idx].config.seedlink_enabled() {
                let key = normalize_host_key(&self.sources[target_idx].config.effective_host());
                if !key.is_empty() {
                    hosts_to_restart.insert(key);
                }
            }
            // Ensure newly subscribed stations/channels appear immediately in
            // the channel tree and map while FDSN metadata loads asynchronously.
            let cur = std::mem::take(&mut self.sources[target_idx].stations);
            let sub = self.sources[target_idx].subscribed.clone();
            self.sources[target_idx].stations = merge_subscribed_stations(cur, &sub, &known);
            fetch_targets.push(target_idx);
        }
        self.rebuild_subscribed();
        self.rebuild_stations();
        for key in hosts_to_restart {
            if self
                .host_links
                .get(&key)
                .is_some_and(|h| h.handle.is_some() || h.restart_at.is_some())
            {
                self.schedule_host_restart(&key);
            } else {
                self.sync_host_link(&key, false);
            }
        }
        for target_idx in fetch_targets {
            self.fetch_source_stations(target_idx);
        }
        self.emit_all_status();
    }

    fn unsubscribe(&mut self, nslcs: &[Nslc]) {
        if nslcs.is_empty() {
            return;
        }
        self.extra_subscribed.retain(|n| !nslcs.contains(n));
        if self.sources.is_empty() {
            if !self.offline_mode {
                return;
            }
            let before = self.subscribed.len();
            self.subscribed.retain(|n| !nslcs.contains(n));
            if self.subscribed.len() == before {
                return;
            }
            for n in nslcs {
                self.store.remove(n);
            }
            for st in &mut self.stations {
                st.channels.retain(|ch| {
                    let n = Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha);
                    !nslcs.contains(&n)
                });
            }
            self.stations.retain(|st| !st.channels.is_empty());
            if self.subscribed.is_empty() {
                self.offline_files.clear();
                self.offline_span = None;
                self.offline_traces = 0;
            }
            self.coverage_dirty = true;
            self.emit(EngineEvent::StationsUpdated {
                stations: self.stations.clone(),
            });
            self.emit_frames();
            return;
        }
        let mut changed_indices = Vec::new();
        for (idx, src) in self.sources.iter_mut().enumerate() {
            let before = src.subscribed.len();
            src.subscribed.retain(|n| !nslcs.contains(n));
            if src.subscribed.len() != before {
                for st in &mut src.stations {
                    st.channels.retain(|ch| {
                        let n = Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha);
                        !nslcs.contains(&n)
                    });
                }
                src.stations.retain(|st| !st.channels.is_empty());
                changed_indices.push(idx);
            }
        }
        if changed_indices.is_empty() {
            return;
        }
        self.rebuild_subscribed();
        self.rebuild_stations();
        let mut hosts_to_update: BTreeSet<String> = BTreeSet::new();
        for idx in changed_indices {
            if self.sources[idx].subscribed.is_empty() {
                self.sources[idx].phase = LinkPhase::Disconnected;
                self.sources[idx].detail = "unsubscribed".into();
            }
            if self.sources[idx].config.seedlink_enabled() {
                let key = normalize_host_key(&self.sources[idx].config.effective_host());
                if !key.is_empty() {
                    hosts_to_update.insert(key);
                }
            }
        }
        for key in hosts_to_update {
            if self.host_union_streams(&key).is_empty() {
                self.stop_host_link(&key);
            } else if self
                .host_links
                .get(&key)
                .is_some_and(|h| h.handle.is_some() || h.restart_at.is_some())
            {
                self.schedule_host_restart(&key);
            }
        }
        self.emit_all_status();
    }

    fn on_job(&mut self, job: JobOut) {
        match job {
            JobOut::Fetch { id, result } => self.on_fetch(id, result),
            JobOut::Stations {
                generation,
                source_idx,
                result,
            } => self.on_stations(generation, source_idx, result),
            JobOut::Discover {
                generation,
                source_idx,
                streams,
                stations,
                warning,
                error,
            } => self.on_discover(generation, source_idx, streams, stations, warning, error),
            JobOut::DiscoverSeedlinkHost {
                generation,
                host_key,
                results,
                all_streams,
                reused_conn,
            } => self.on_discover_seedlink_host(
                generation,
                host_key,
                results,
                all_streams,
                reused_conn,
            ),
            JobOut::PollSource {
                generation,
                source_idx,
                result,
            } => self.on_poll_source(generation, source_idx, result),
            JobOut::Catalog { id, result } => self.on_catalog(id, result),
            JobOut::HistoryProgress {
                seq,
                t0,
                t1,
                progress,
            } => self.on_history_progress(seq, t0, t1, progress),
            JobOut::HistoryFetch {
                seq,
                t0,
                t1,
                traces,
                stations,
                fallback_stations,
                report,
            } => self.on_history_fetch(seq, t0, t1, traces, stations, fallback_stations, report),
        }
    }

    fn on_fetch(&mut self, id: u64, result: Result<Vec<Trace>, String>) {
        let now = self.clock.now();
        match result {
            Ok(traces) => {
                if traces.is_empty() {
                    self.helicorders.note_coverage();
                }
                for t in &traces {
                    self.dirty.insert(t.nslc.clone());
                    self.viewports
                        .note_samples(&t.nslc, t.start, t.end_exclusive());
                    self.helicorders
                        .note_samples(&t.nslc, t.start, t.end_exclusive());
                }
                self.store.apply_fetch_reply(id, traces, now);
            }
            Err(err) => {
                self.helicorders.note_coverage();
                self.problem(format!("archive request {id} failed: {err}"));
                self.store.fetch_finished(id, Err(FetchError), now);
            }
        }
        self.coverage_dirty = true;
        self.pump_waiting();
    }

    fn on_stations(
        &mut self,
        generation: u64,
        source_idx: usize,
        result: Result<Vec<Station>, String>,
    ) {
        if generation != self.generation || source_idx >= self.sources.len() {
            return;
        }
        self.sources[source_idx].stations_pending = false;
        self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
        match result {
            Ok(stations) => {
                for st in &stations {
                    if st.lat.is_finite() && st.lon.is_finite() {
                        self.known_stations.insert(st.id.clone(), st.clone());
                    }
                }
                let sub = self.sources[source_idx].subscribed.clone();
                let known: Vec<Station> = self.known_stations.values().cloned().collect();
                // Merge new FDSN results with any previously fetched metadata on
                // this source so an enrichment query and the source's own query
                // accumulate rather than overwriting one another.
                let mut combined = stations;
                let prev = std::mem::take(&mut self.sources[source_idx].stations);
                for old in prev {
                    if !combined.iter().any(|s| s.id == old.id) {
                        combined.push(old);
                    }
                }
                self.sources[source_idx].stations =
                    merge_subscribed_stations(combined, &sub, &known);
                self.rebuild_stations();
                self.enrich_missing_station_coords();
                self.refill_catalog_scope();
                self.emit_monitor_circles(false);
                if self.session.event().origin.is_some() {
                    self.emit_event();
                }
            }
            Err(err) => {
                let name = self.sources[source_idx].config.name.clone();
                self.problem(format!("{name} station metadata: {err}"));
                let sub = self.sources[source_idx].subscribed.clone();
                let cur = std::mem::take(&mut self.sources[source_idx].stations);
                let known: Vec<Station> = self.known_stations.values().cloned().collect();
                let merged = merge_subscribed_stations(cur, &sub, &known);
                if !merged.is_empty() {
                    self.sources[source_idx].stations = merged;
                    self.rebuild_stations();
                }
                self.enrich_missing_station_coords();
            }
        }
        self.pump_waiting();
        self.pump_monitor();
    }

    fn on_discover(
        &mut self,
        generation: u64,
        source_idx: usize,
        mut streams: Vec<Nslc>,
        stations: Vec<Station>,
        warning: Option<String>,
        error: Option<String>,
    ) {
        if generation != self.generation || source_idx >= self.sources.len() {
            return;
        }
        if let Some(msg) = warning {
            self.problem(msg);
        }
        self.sources[source_idx].discover_pending = false;
        if let Some(err) = error {
            self.sources[source_idx].phase = LinkPhase::Error;
            self.sources[source_idx].detail = err.clone();
            self.sources[source_idx].stations_pending = false;
            self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
            self.problem(err);
            self.emit_all_status();
            self.pump_waiting();
            return;
        }
        sort_unique(&mut streams);
        self.sources[source_idx].subscribed = streams;
        if !stations.is_empty() {
            self.sources[source_idx].stations = stations;
        }
        self.rebuild_subscribed();
        if self.sources[source_idx].subscribed.is_empty() {
            self.sources[source_idx].phase = LinkPhase::Error;
            self.sources[source_idx].detail = "discovery returned no streams".into();
            self.sources[source_idx].stations_pending = false;
            self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
            self.emit_all_status();
            self.pump_waiting();
            return;
        }
        match self.sources[source_idx].config.protocol {
            SourceProtocol::Seedlink => {
                let key = normalize_host_key(&self.sources[source_idx].config.effective_host());
                if !key.is_empty() {
                    self.sync_host_link(&key, false);
                }
            }
            SourceProtocol::Fdsn | SourceProtocol::Winston | SourceProtocol::Earthworm => {
                self.sources[source_idx].phase = LinkPhase::Connected;
                self.sources[source_idx].detail.clear();
                self.sources[source_idx].last_poll = None;
            }
        }
        if self.sources[source_idx].stations.is_empty() {
            self.fetch_source_stations(source_idx);
        } else {
            self.sources[source_idx].stations_pending = false;
            self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
            self.rebuild_stations();
        }
        if !self.sources.iter().any(|s| s.discover_pending) {
            self.fetch_fdsn_only_stations();
        }
        self.emit_all_status();
        self.pump_waiting();
        self.pump_monitor();
    }

    fn on_discover_seedlink_host(
        &mut self,
        generation: u64,
        host_key: String,
        results: Vec<DiscoverHostItem>,
        all_streams: Vec<Nslc>,
        reused_conn: Option<SeedLinkConn>,
    ) {
        if generation != self.generation {
            drop(reused_conn);
            return;
        }
        if !all_streams.is_empty() {
            self.host_available_streams
                .insert(host_key.clone(), all_streams.clone());
            self.available_streams.extend(all_streams.iter().cloned());
            sort_unique(&mut self.available_streams);
        }
        let mut fetch_stations = Vec::new();
        let mut first_ok_idx: Option<usize> = None;
        for item in results {
            let idx = item.source_idx;
            if idx >= self.sources.len() {
                continue;
            }
            self.sources[idx].discover_pending = false;
            if let Some(msg) = item.warning {
                self.problem(msg);
            }
            if let Some(err) = item.error {
                self.sources[idx].phase = LinkPhase::Error;
                self.sources[idx].detail = err.clone();
                self.sources[idx].stations_pending = false;
                self.problem(err);
                continue;
            }
            if first_ok_idx.is_none() {
                first_ok_idx = Some(idx);
            }
            let mut streams = item.streams;
            sort_unique(&mut streams);
            self.sources[idx].subscribed = streams;
            if self.sources[idx].subscribed.is_empty() {
                self.sources[idx].phase = LinkPhase::Error;
                self.sources[idx].detail = "discovery returned no streams".into();
                self.sources[idx].stations_pending = false;
                continue;
            }
            fetch_stations.push(idx);
        }

        // Re-apply user-pinned subscriptions that this SeedLink host advertises
        // so startup/persisted subscriptions survive async `INFO STREAMS`.
        if !self.extra_subscribed.is_empty()
            && !all_streams.is_empty()
            && let Some(target_idx) = fetch_stations.first().copied().or(first_ok_idx)
        {
            let mut extra_added = false;
            for n in &self.extra_subscribed {
                if all_streams.binary_search(n).is_err() {
                    continue;
                }
                let already = self.sources.iter().any(|src| {
                    src.config.seedlink_enabled()
                        && normalize_host_key(&src.config.effective_host()) == host_key
                        && src.subscribed.binary_search(n).is_ok()
                });
                if !already {
                    self.sources[target_idx].subscribed.push(n.clone());
                    extra_added = true;
                }
            }
            if extra_added {
                sort_unique(&mut self.sources[target_idx].subscribed);
                if !fetch_stations.contains(&target_idx) {
                    self.sources[target_idx].phase = LinkPhase::Connecting;
                    self.sources[target_idx].detail.clear();
                    fetch_stations.push(target_idx);
                }
            }
        }

        self.rebuild_subscribed();
        if let Some(link) = self.host_links.get_mut(&host_key)
            && reused_conn.is_some()
        {
            link.initial_conn = reused_conn;
        }
        self.sync_host_link(&host_key, false);

        for idx in fetch_stations {
            let missing_meta = self.sources[idx].stations.is_empty()
                || self.sources[idx].subscribed.iter().any(|n| {
                    let sid = n.station_id();
                    !self.sources[idx]
                        .stations
                        .iter()
                        .any(|st| st.id == sid && st.lat.is_finite() && st.lon.is_finite())
                });
            if missing_meta {
                self.fetch_source_stations(idx);
            } else {
                self.sources[idx].stations_pending = false;
            }
        }
        if !self.sources.iter().any(|s| s.discover_pending) {
            self.fetch_fdsn_only_stations();
        }
        self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
        self.emit_all_status();
        self.pump_waiting();
        self.pump_monitor();
    }

    fn on_poll_source(
        &mut self,
        generation: u64,
        source_idx: usize,
        result: Result<Vec<Trace>, String>,
    ) {
        if generation != self.generation || source_idx >= self.sources.len() {
            return;
        }
        self.sources[source_idx].poll_in_flight = false;
        match result {
            Ok(traces) => {
                if self.sources[source_idx].phase != LinkPhase::Connected {
                    self.sources[source_idx].phase = LinkPhase::Connected;
                    self.sources[source_idx].detail.clear();
                    self.emit_all_status();
                }
                let now = self.clock.now();
                let mut sta_triggered = false;
                for trace in traces {
                    let nslc = trace.nslc.clone();
                    let accepted = self.store.insert_live(trace, now);
                    if accepted.is_empty() {
                        continue;
                    }
                    for piece in &accepted {
                        let t0 = piece.start;
                        let t1 = piece.end_exclusive();
                        self.viewports.note_samples(&nslc, t0, t1);
                        self.helicorders.note_samples(&nslc, t0, t1);
                        if self.monitor.observe_live(piece, now) {
                            sta_triggered = true;
                        }
                    }
                    self.dirty.insert(nslc);
                    self.coverage_dirty = true;
                    self.packets.push_back(now);
                }
                if sta_triggered {
                    self.pump_monitor();
                }
            }
            Err(err) => {
                let name = self.sources[source_idx].config.name.clone();
                self.sources[source_idx].phase = LinkPhase::Reconnecting;
                self.sources[source_idx].detail = err.clone();
                self.problem(format!("{name} poll failed: {err}"));
                self.emit_all_status();
            }
        }
    }

    /// Handles one SeedLink event for the multiplexed connection on `host_key`;
    /// returns `true` when live STA/LTA triggered.
    fn on_seedlink_host(&mut self, host_key: &str, ev: SeedLinkEvent) -> bool {
        let indices = self.host_source_indices(host_key);
        if indices.is_empty() {
            return false;
        }
        match ev {
            SeedLinkEvent::Connected { .. } => {
                for idx in indices {
                    if !self.sources[idx].subscribed.is_empty() {
                        self.sources[idx].phase = LinkPhase::Connected;
                        self.sources[idx].detail.clear();
                    }
                }
                self.emit_all_status();
                false
            }
            SeedLinkEvent::Data(trace) => {
                let nslc = trace.nslc.clone();
                let now = self.clock.now();
                let accepted = self.store.insert_live(trace, now);
                if accepted.is_empty() {
                    return false;
                }
                let mut triggered = false;
                for piece in &accepted {
                    let t0 = piece.start;
                    let t1 = piece.end_exclusive();
                    self.viewports.note_samples(&nslc, t0, t1);
                    self.helicorders.note_samples(&nslc, t0, t1);
                    if self.monitor.observe_live(piece, now) {
                        triggered = true;
                    }
                }
                self.dirty.insert(nslc);
                self.coverage_dirty = true;
                self.packets.push_back(now);
                triggered
            }
            SeedLinkEvent::Disconnected { reason } => {
                for idx in indices {
                    if !self.sources[idx].subscribed.is_empty() {
                        self.sources[idx].phase = LinkPhase::Reconnecting;
                        self.sources[idx].detail = reason.clone();
                    }
                }
                self.emit_all_status();
                false
            }
            SeedLinkEvent::Error(message) => {
                let host = self
                    .host_links
                    .get(host_key)
                    .map(|h| h.host.clone())
                    .unwrap_or_default();
                let mut changed = false;
                for idx in indices {
                    if self.sources[idx].subscribed.is_empty() {
                        continue;
                    }
                    let connection_failure = !host.is_empty()
                        && message.starts_with(host.as_str())
                        && self.sources[idx].phase != LinkPhase::Connected;
                    if connection_failure {
                        self.sources[idx].phase = LinkPhase::Error;
                        self.sources[idx].detail = message.clone();
                        changed = true;
                    }
                }
                if changed {
                    self.emit_all_status();
                }
                self.problem(message);
                false
            }
            SeedLinkEvent::Stopped => {
                if let Some(link) = self.host_links.get_mut(host_key) {
                    link.finished = true;
                }
                false
            }
        }
    }

    fn refresh_viewports(&mut self, now: Epoch) {
        if self.viewports.is_empty() && self.helicorders.is_empty() {
            if !self.viewport_windows.is_empty() {
                self.viewport_windows.clear();
                self.store.set_visible(Vec::new());
                self.coverage_dirty = true;
            }
            return;
        }
        let mut windows = self.viewports.visible_windows(now);
        windows.extend(self.helicorders.visible_windows(now));
        // Only mark global coverage dirty when the set of visible viewers or
        // channels changes (or a fixed window jumps). Smooth live-tail ticking
        // already triggers `moved` on the live viewport itself without forcing
        // every fixed viewport (and hidden analyze scope) to redraw at 5 Hz.
        let same_shape = windows.len() == self.viewport_windows.len()
            && windows.iter().zip(&self.viewport_windows).all(|(a, b)| {
                a.viewer == b.viewer
                    && a.nslc == b.nslc
                    && ((a.t1 - b.t1).abs() <= 2.0 && ((a.t1 - a.t0) - (b.t1 - b.t0)).abs() <= 1e-6)
            });
        self.viewport_windows = windows.clone();
        self.store.set_visible(windows);
        if !same_shape {
            self.coverage_dirty = true;
        }
    }

    fn on_tick(&mut self) {
        let now = self.effective_now();
        self.refresh_viewports(now);
        if self.has_archive_client() {
            let reqs = self.store.next_requests(now, &self.cfg.limits);
            if !reqs.is_empty() {
                self.coverage_dirty = true;
            }
            for req in reqs {
                let clients = self.clients_for_nslcs(&req.nslcs);
                if clients.is_empty() {
                    self.store.fetch_finished(req.id, Err(FetchError), now);
                    continue;
                }
                self.requests_issued += 1;
                self.max_request_end = Some(match self.max_request_end {
                    Some(end) => end.max(req.t1),
                    None => req.t1,
                });
                let job = Job::Fetch {
                    id: req.id,
                    clients,
                    nslcs: req.nslcs,
                    t0: req.t0,
                    t1: req.t1,
                };
                if self.jobs.send(job).is_err() {
                    self.store.fetch_finished(req.id, Err(FetchError), now);
                    self.problem("archive workers have stopped".into());
                }
            }
        }
        if !self.offline_mode {
            self.poll_non_seedlink_sources(now);
        }
        let had_data = !self.dirty.is_empty();
        if had_data {
            let nslcs: Vec<Nslc> = self.dirty.iter().cloned().collect();
            let version = nslcs
                .iter()
                .filter_map(|n| self.store.buffer(n).map(qn_core::TraceBuffer::version))
                .max()
                .unwrap_or(0);
            self.dirty.clear();
            self.emit(EngineEvent::DataChanged { nslcs, version });
        }
        self.emit_frames();
        if had_data
            || self
                .last_stats_now
                .is_none_or(|prev| (now - prev).abs() >= 1.0)
        {
            self.last_stats_now = Some(now);
            self.emit_stats(now);
        }
        if !self.offline_mode
            && had_data
            && self
                .last_qc_scan_now
                .is_none_or(|prev| (now - prev).abs() >= 10.0)
        {
            self.last_qc_scan_now = Some(now);
            self.refresh_station_qc(false);
        }
        // Bound long-running live RAM usage: evict oldest out-of-view samples
        // every 30 s when the store exceeds 512 MiB.
        if self
            .last_evict_now
            .is_none_or(|prev| (now - prev).abs() >= 30.0)
        {
            self.last_evict_now = Some(now);
            self.store.evict(512 * 1024 * 1024, now);
        }
        self.flush_progress();
        self.pump_waiting();
        self.refresh_tables();
        if !self.cfg.offline {
            self.poll_catalog(false);
            self.pump_monitor();
            self.emit_monitor_view(false);
        }
    }

    fn refresh_station_qc(&mut self, force_emit: bool) {
        let now = self.effective_now();
        let (t0, t1) = if self.offline_mode {
            let Some((s0, s1)) = self.offline_span else {
                return;
            };
            if s1 - s0 > 600.0 {
                let mid = 0.5 * (s0 + s1);
                ((mid - 300.0).max(s0), (mid + 300.0).min(s1))
            } else {
                (s0, s1)
            }
        } else {
            (now - 180.0, now)
        };
        if !(t0.is_finite() && t1.is_finite() && t1 > t0) {
            return;
        }
        let mut traces = Vec::new();
        for nslc in &self.subscribed {
            if let Some(buffer) = self.store.buffer(nslc) {
                traces.extend(buffer.extract(t0, t1));
            }
        }
        let flagged_stations = qn_pipeline::qc::scan_station_qc(&traces);
        let flagged_channels = qn_pipeline::qc::scan_channel_qc(&traces);
        let issues: Vec<StationQcIssue> = flagged_stations
            .into_iter()
            .map(|(sid, issue)| StationQcIssue {
                station: sid.to_string(),
                reason: issue.code().to_string(),
            })
            .collect();
        let channels: Vec<ChannelQcIssue> = flagged_channels
            .into_iter()
            .map(|(nslc, issue)| ChannelQcIssue {
                nslc: nslc.to_string(),
                reason: issue.code().to_string(),
            })
            .collect();
        if force_emit || issues != self.last_station_qc || channels != self.last_channel_qc {
            self.last_station_qc = issues.clone();
            self.last_channel_qc = channels.clone();
            self.emit(EngineEvent::StationQc {
                stations: issues,
                channels,
            });
        }
    }

    fn refresh_responses(&mut self, clear_missing: bool) {
        let epoch_s = if self.offline_mode
            && let Some((t0, t1)) = self.offline_span
            && t0.is_finite()
            && t1.is_finite()
        {
            0.5 * (t0 + t1)
        } else if let Some(origin) = self.session.event().origin.as_ref()
            && origin.hypo.time.is_finite()
        {
            origin.hypo.time
        } else {
            self.effective_now()
        };
        if clear_missing && self.offline_mode {
            for st in &mut self.stations {
                for ch in &mut st.channels {
                    if ch.paz.is_none() {
                        ch.sensitivity = None;
                        ch.sensitivity_freq = None;
                    }
                }
            }
        }
        enrich_stations_from_response_db(&mut self.stations, epoch_s);
        if !self.offline_mode {
            for src in &mut self.sources {
                enrich_stations_from_response_db(&mut src.stations, epoch_s);
            }
            for st in self.known_stations.values_mut() {
                enrich_stations_from_response_db(std::slice::from_mut(st), epoch_s);
            }
        }
        self.emit(EngineEvent::StationsUpdated {
            stations: self.stations.clone(),
        });
        if self.session.event().origin.is_some() && !self.session.is_busy() {
            self.compute_magnitudes();
        }
    }

    fn inspect_channel_details(
        &self,
        nslc: &Nslc,
        req_t0: Option<Epoch>,
        req_t1: Option<Epoch>,
    ) -> ChannelDetailsReport {
        let now = self.effective_now();
        let sid = nslc.station_id();
        let station = self.stations.iter().find(|s| s.id == sid);
        let ch_info = station.and_then(|s| s.channel(nslc, Some(now)));

        let mut sibling_channels: Vec<String> = self
            .subscribed
            .iter()
            .filter(|n| n.station_id() == sid)
            .map(ToString::to_string)
            .collect();
        if let Some(st) = station {
            for ch in &st.channels {
                let key = Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha).to_string();
                if !sibling_channels.contains(&key) {
                    sibling_channels.push(key);
                }
            }
        }
        sibling_channels.sort();
        sibling_channels.dedup();

        // Buffer & coverage stats
        let (buf_start, buf_end, segments, gaps, samples, buf_rate) =
            if let Some(buf) = self.store.buffer(nslc) {
                let segs = buf.segments();
                let n_seg = segs.len();
                let n_samples: usize = segs.iter().map(|s| s.data.len()).sum();
                let rate = segs
                    .last()
                    .map(|s| s.rate)
                    .filter(|r| r.is_finite() && *r > 0.0);
                let start = buf.start().filter(|t| t.is_finite());
                let end = buf.end().filter(|t| t.is_finite());
                (start, end, n_seg, n_seg.saturating_sub(1), n_samples, rate)
            } else {
                (None, None, 0, 0, 0, None)
            };
        let buf_duration_s = match (buf_start, buf_end) {
            (Some(a), Some(b)) if b > a => b - a,
            _ => 0.0,
        };

        // Choose inspection window for QC & response lookup
        let (inspect_t0, inspect_t1) = match (req_t0, req_t1) {
            (Some(a), Some(b)) if a.is_finite() && b.is_finite() && b > a => {
                if b - a > 600.0 {
                    let mid = 0.5 * (a + b);
                    (Some((mid - 300.0).max(a)), Some((mid + 300.0).min(b)))
                } else {
                    (Some(a), Some(b))
                }
            }
            _ => match (buf_start, buf_end) {
                (Some(a), Some(b)) if b > a => {
                    if b - a > 600.0 {
                        let mid = 0.5 * (a + b);
                        (Some((mid - 300.0).max(a)), Some((mid + 300.0).min(b)))
                    } else {
                        (Some(a), Some(b))
                    }
                }
                _ => (None, None),
            },
        };

        // Run quantitative QC on the longest contiguous trace in the inspected window
        let qc = match (self.store.buffer(nslc), inspect_t0, inspect_t1) {
            (Some(buf), Some(a), Some(b)) => {
                let extracted = buf.extract(a, b);
                extracted
                    .iter()
                    .max_by_key(|tr| tr.data.len())
                    .map(qn_pipeline::qc::inspect_trace_qc)
            }
            _ => None,
        };
        let qc_status = match &qc {
            None => "no_data".to_string(),
            Some(m) if m.finite_count == 0 => "no_data".to_string(),
            Some(m) => m
                .issue
                .map_or_else(|| "pass".to_string(), |i| i.code().to_string()),
        };
        let sid_str = sid.to_string();
        let station_qc_issue = self
            .last_station_qc
            .iter()
            .find(|item| item.station == sid_str)
            .map(|item| item.reason.clone());

        // Source info
        let source = if self.offline_mode {
            if !self.offline_files.is_empty() {
                ChannelSourceInfo {
                    mode: "file".into(),
                    name: self.offline_files.join(", "),
                    protocol: "file".into(),
                    endpoint: String::new(),
                    files: self.offline_files.clone(),
                    latency_s: None,
                }
            } else {
                ChannelSourceInfo {
                    mode: "history".into(),
                    name: "FDSN / WaveServer".into(),
                    protocol: "fdsn".into(),
                    endpoint: String::new(),
                    files: Vec::new(),
                    latency_s: None,
                }
            }
        } else {
            let matched_src = self
                .sources
                .iter()
                .find(|src| src.subscribed.contains(nslc))
                .or_else(|| {
                    self.sources
                        .iter()
                        .find(|src| src.stations.iter().any(|st| st.id == sid))
                });
            let latency_s = buf_end.and_then(|end| {
                let lat = now - end;
                lat.is_finite().then_some(lat.max(0.0))
            });
            match matched_src {
                Some(src) => {
                    let protocol = match src.config.protocol {
                        SourceProtocol::Seedlink => "seedlink",
                        SourceProtocol::Fdsn => "fdsn",
                        SourceProtocol::Winston => "winston",
                        SourceProtocol::Earthworm => "earthworm",
                    };
                    let endpoint = match src.config.protocol {
                        SourceProtocol::Fdsn => src
                            .config
                            .effective_fdsn()
                            .unwrap_or_else(|| src.config.endpoint.trim())
                            .to_string(),
                        _ => {
                            let host = src.config.effective_host();
                            if host.is_empty() {
                                src.config.effective_fdsn().unwrap_or_default().to_string()
                            } else {
                                host
                            }
                        }
                    };
                    ChannelSourceInfo {
                        mode: "live".into(),
                        name: src.config.name.clone(),
                        protocol: protocol.into(),
                        endpoint,
                        files: Vec::new(),
                        latency_s,
                    }
                }
                None => ChannelSourceInfo {
                    mode: "live".into(),
                    name: self.aggregate_source_name().unwrap_or_default(),
                    protocol: "seedlink".into(),
                    endpoint: String::new(),
                    files: Vec::new(),
                    latency_s,
                },
            }
        };

        // Response details at reference epoch (origin time if finite, else midpoint of window, else now)
        let mid_window = match (inspect_t0, inspect_t1) {
            (Some(a), Some(b)) => Some(0.5 * (a + b)),
            _ => None,
        };
        let ref_epoch = self
            .session
            .event()
            .origin
            .as_ref()
            .map(|o| o.hypo.time)
            .filter(|t| t.is_finite())
            .or(mid_window)
            .unwrap_or(now);

        let response = match crate::responses::lookup_response(nslc, ref_epoch) {
            crate::responses::ResponseLookup::Matched(ep) => {
                let sens = ep.overall_sensitivity();
                let mut zeros_count = 0usize;
                let mut poles_count = 0usize;
                let mut norm_a0 = None;
                let mut has_paz = false;
                for stg in &ep.stages {
                    if let Some(qn_dsp::RespFilter::Paz(p)) = &stg.filter {
                        has_paz = true;
                        zeros_count += p.zeros.len();
                        poles_count += p.poles.len();
                        if norm_a0.is_none() && p.a0.is_finite() {
                            norm_a0 = Some(p.a0);
                        }
                    }
                }
                ChannelResponseDetails {
                    status: "matched_db".into(),
                    format: ep.format.clone(),
                    source_file: ep.source_file.clone(),
                    sensitivity: (sens.is_finite() && sens != 0.0).then_some(sens),
                    sensitivity_freq: ep.sensitivity.map(|(_, f)| f).filter(|f| f.is_finite()),
                    input_units: ep.input_units().to_string(),
                    epoch_start: ep.start.is_finite().then_some(ep.start),
                    epoch_end: ep.end.filter(|e| e.is_finite()),
                    stage_count: ep.stages.len(),
                    has_paz,
                    zeros_count,
                    poles_count,
                    normalization_a0: norm_a0,
                    available_epochs: Vec::new(),
                }
            }
            crate::responses::ResponseLookup::OutOfRange(spans) => {
                if let Some(ch) = ch_info
                    && (ch.sensitivity.is_some_and(|v| v.is_finite() && v != 0.0)
                        || ch.paz.is_some())
                {
                    response_from_channel_info(ch)
                } else {
                    ChannelResponseDetails {
                        status: "out_of_range".into(),
                        format: String::new(),
                        source_file: String::new(),
                        sensitivity: None,
                        sensitivity_freq: None,
                        input_units: String::new(),
                        epoch_start: None,
                        epoch_end: None,
                        stage_count: 0,
                        has_paz: false,
                        zeros_count: 0,
                        poles_count: 0,
                        normalization_a0: None,
                        available_epochs: spans,
                    }
                }
            }
            crate::responses::ResponseLookup::NotFound => {
                if let Some(ch) = ch_info
                    && (ch.sensitivity.is_some_and(|v| v.is_finite() && v != 0.0)
                        || ch.paz.is_some())
                {
                    response_from_channel_info(ch)
                } else {
                    ChannelResponseDetails {
                        status: "missing".into(),
                        format: String::new(),
                        source_file: String::new(),
                        sensitivity: None,
                        sensitivity_freq: None,
                        input_units: String::new(),
                        epoch_start: None,
                        epoch_end: None,
                        stage_count: 0,
                        has_paz: false,
                        zeros_count: 0,
                        poles_count: 0,
                        normalization_a0: None,
                        available_epochs: Vec::new(),
                    }
                }
            }
        };

        // Current event participation
        let view = self.session.view();
        let (has_origin, dist_km, azimuth_deg, used_in_locate, used_in_magnitudes, picks) =
            if let Some(origin) = view.origin.as_ref() {
                let (d_km, az_deg) = match (
                    origin.lat,
                    origin.lon,
                    station.map(|s| s.lat).filter(|v| v.is_finite()),
                    station.map(|s| s.lon).filter(|v| v.is_finite()),
                ) {
                    (Some(olat), Some(olon), Some(slat), Some(slon)) => {
                        let (d, az, _) = qn_core::geo::distance_azimuth(olat, olon, slat, slon);
                        (d.is_finite().then_some(d), az.is_finite().then_some(az))
                    }
                    _ => (None, None),
                };
                let used_loc = origin
                    .arrivals
                    .iter()
                    .any(|a| a.used && Nslc::parse(&a.nslc).is_some_and(|n| n.station_id() == sid));
                let used_mags: Vec<String> = view
                    .magnitudes
                    .iter()
                    .filter(|m| m.value.is_some() && m.stations.contains(&sid_str))
                    .map(|m| m.mag_type.clone())
                    .collect();
                let mut sta_picks = Vec::new();
                for p in &view.picks {
                    if Nslc::parse(&p.nslc).is_some_and(|n| n.station_id() == sid) {
                        let arr = origin.arrivals.iter().find(|a| {
                            a.phase.as_deref() == Some(p.phase.as_str())
                                && Nslc::parse(&a.nslc).is_some_and(|n| n.station_id() == sid)
                        });
                        sta_picks.push(ChannelEventPickInfo {
                            phase: p.phase.clone(),
                            time: p.time,
                            nslc: p.nslc.clone(),
                            method: p.method.clone(),
                            weight: p.weight,
                            residual: arr.and_then(|a| a.residual),
                            used: arr.is_some_and(|a| a.used),
                        });
                    }
                }
                (true, d_km, az_deg, used_loc, used_mags, sta_picks)
            } else {
                let sta_picks: Vec<ChannelEventPickInfo> = view
                    .picks
                    .iter()
                    .filter(|p| Nslc::parse(&p.nslc).is_some_and(|n| n.station_id() == sid))
                    .map(|p| ChannelEventPickInfo {
                        phase: p.phase.clone(),
                        time: p.time,
                        nslc: p.nslc.clone(),
                        method: p.method.clone(),
                        weight: p.weight,
                        residual: None,
                        used: false,
                    })
                    .collect();
                (false, None, None, false, Vec::new(), sta_picks)
            };

        let sample_rate = buf_rate.or_else(|| {
            ch_info
                .map(|c| c.rate)
                .filter(|r| r.is_finite() && *r > 0.0)
        });

        ChannelDetailsReport {
            nslc: nslc.to_string(),
            net: nslc.net.clone(),
            sta: nslc.sta.clone(),
            loc: nslc.loc.clone(),
            cha: nslc.cha.clone(),
            station_name: station.map(|s| s.name.clone()).unwrap_or_default(),
            lat: station.map(|s| s.lat).filter(|v| v.is_finite()),
            lon: station.map(|s| s.lon).filter(|v| v.is_finite()),
            elev_m: station.map(|s| s.elev_m).filter(|v| v.is_finite()),
            sample_rate,
            azimuth: ch_info.map(|c| c.azimuth).filter(|v| v.is_finite()),
            dip: ch_info.map(|c| c.dip).filter(|v| v.is_finite()),
            sibling_channels,
            source,
            buffer: ChannelBufferInfo {
                start: buf_start,
                end: buf_end,
                duration_s: buf_duration_s,
                segments,
                gaps,
                samples,
                inspect_t0,
                inspect_t1,
            },
            qc_status,
            station_qc_issue,
            qc,
            response,
            event: ChannelEventInfo {
                has_origin,
                dist_km,
                azimuth_deg,
                used_in_locate,
                used_in_magnitudes,
                picks,
            },
        }
    }

    fn emit_frames(&mut self) {
        if self.coverage_dirty {
            self.viewports.note_coverage();
            self.helicorders.note_coverage();
            self.coverage_dirty = false;
            self.emit(EngineEvent::CoverageChanged);
        }
        let now = self.effective_now();
        let overlay = self.session.overlay();
        for bytes in self.viewports.poll_frames(&self.store, now, &overlay) {
            self.emit(EngineEvent::Frame(bytes));
        }
        for bytes in self.helicorders.poll_frames(&self.store, now) {
            self.emit(EngineEvent::Frame(bytes));
        }
        let mut problems = self.viewports.take_problems();
        problems.extend(self.helicorders.take_problems());
        for message in problems {
            self.problem(message);
        }
    }

    fn emit_stats(&mut self, now: Epoch) {
        let packets_per_s = packet_rate(&mut self.packets, now);
        let mut latency = Vec::new();
        for n in &self.subscribed {
            if let Some(end) = self.store.buffer(n).and_then(qn_core::TraceBuffer::end) {
                latency.push(ChannelLatency {
                    nslc: n.clone(),
                    latency_s: now - end,
                });
            }
        }
        let median_latency_s = median_latency(
            &latency
                .iter()
                .map(|item| item.latency_s)
                .collect::<Vec<_>>(),
        );
        self.emit(EngineEvent::Stats(LinkStats {
            packets_per_s,
            latency,
            median_latency_s,
            now,
        }));
    }

    fn poll_non_seedlink_sources(&mut self, now: Epoch) {
        let visible_nslcs: BTreeSet<Nslc> = self
            .viewport_windows
            .iter()
            .map(|w| w.nslc.clone())
            .collect();
        for idx in 0..self.sources.len() {
            let src = &self.sources[idx];
            if src.config.protocol == SourceProtocol::Seedlink
                || src.poll_in_flight
                || src.subscribed.is_empty()
                || src.phase == LinkPhase::Error
            {
                continue;
            }
            let interval = Duration::from_secs(src.config.poll_secs.clamp(3, 300));
            if src.last_poll.is_some_and(|prev| prev.elapsed() < interval) {
                continue;
            }
            let Some(client) = src.archive_client() else {
                continue;
            };
            // Prioritize currently visible channels, then fill up to MAX_POLL_CHANNELS.
            let mut nslcs: Vec<Nslc> = src
                .subscribed
                .iter()
                .filter(|n| visible_nslcs.contains(*n))
                .cloned()
                .collect();
            for n in &src.subscribed {
                if nslcs.len() >= MAX_POLL_CHANNELS {
                    break;
                }
                if !nslcs.contains(n) {
                    nslcs.push(n.clone());
                }
            }
            if nslcs.is_empty() {
                continue;
            }
            let lookback = (src.config.poll_secs.clamp(3, 300) as f64 * 2.5).max(30.0);
            let t0 = now - lookback;
            let t1 = now;
            if self
                .jobs
                .send(Job::PollSource {
                    generation: self.generation,
                    source_idx: idx,
                    client,
                    nslcs,
                    t0,
                    t1,
                })
                .is_ok()
            {
                self.sources[idx].poll_in_flight = true;
                self.sources[idx].last_poll = Some(Instant::now());
            }
        }
    }

    fn has_archive_client(&self) -> bool {
        self.sources
            .iter()
            .any(|s| s.fdsn_client.is_some() || s.ws_client.is_some())
    }

    /// All enabled FDSN archive clients in configured source priority order,
    /// deduplicated by endpoint URL.
    fn monitor_fdsn_clients(&self) -> Vec<FdsnClient> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for s in &self.sources {
            let Some(client) = s.fdsn_client.clone() else {
                continue;
            };
            let key = s.config.effective_fdsn().unwrap_or("").trim().to_string();
            if seen.insert(key) {
                out.push(client);
            }
        }
        out
    }

    /// Ordered archive clients to query for `nslcs`: matching sources in priority
    /// order first, followed by remaining configured archive sources as fallback
    /// (deduped by endpoint) so stations like `TW.KMNB` transparently backfill
    /// from secondary FDSN archives (e.g. EarthScope) when the primary relay only
    /// retains a short rolling window.
    fn clients_for_nslcs(&self, nslcs: &[Nslc]) -> Vec<ArchiveClient> {
        let mut matched: Vec<(String, ArchiveClient)> = Vec::new();
        let mut fallback: Vec<(String, ArchiveClient)> = Vec::new();
        let mut seen = BTreeSet::new();
        for s in &self.sources {
            let Some(client) = s.archive_client() else {
                continue;
            };
            let endpoint_key = match &client {
                ArchiveClient::Fdsn(_) => format!("fdsn:{}", s.config.fdsn.trim()),
                ArchiveClient::WaveServer(_) => format!(
                    "ws:{}",
                    if s.config.endpoint.trim().is_empty() {
                        s.config.fdsn.trim()
                    } else {
                        s.config.endpoint.trim()
                    }
                ),
            };
            let fdsn_only =
                s.config.protocol == SourceProtocol::Seedlink && !s.config.seedlink_enabled();
            let is_match = nslcs.iter().any(|nslc| {
                let sid = nslc.station_id();
                if fdsn_only {
                    if !s.stations_pending && !s.stations.is_empty() {
                        s.stations.iter().any(|st| st.id == sid)
                    } else {
                        let filter = StreamFilter::parse(&s.config.filter);
                        filter.is_empty() || filter.matches(nslc)
                    }
                } else {
                    s.subscribed.contains(nslc) || s.stations.iter().any(|st| st.id == sid)
                }
            });
            if is_match {
                matched.push((endpoint_key, client));
            } else {
                fallback.push((endpoint_key, client));
            }
        }
        let mut out = Vec::with_capacity(matched.len() + fallback.len());
        for (key, client) in matched.into_iter().chain(fallback) {
            if seen.insert(key) {
                out.push(client);
            }
        }
        out
    }

    fn rebuild_subscribed(&mut self) {
        let mut all = Vec::new();
        for src in &self.sources {
            all.extend(src.subscribed.iter().cloned());
        }
        sort_unique(&mut all);
        self.subscribed = all;
        self.store.set_live(self.subscribed.clone());
    }

    fn remember_known_stations(&mut self) {
        for st in &self.stations {
            if st.lat.is_finite() && st.lon.is_finite() {
                self.known_stations.insert(st.id.clone(), st.clone());
            }
        }
    }

    fn ensure_viewport_stations(&mut self) {
        if self.offline_mode || self.sources.is_empty() || self.viewport_windows.is_empty() {
            return;
        }
        let resolvable_missing = self.viewport_windows.iter().any(|w| {
            let sid = w.nslc.station_id();
            let already_located = self
                .stations
                .iter()
                .any(|st| st.id == sid && st.lat.is_finite() && st.lon.is_finite());
            if already_located {
                return false;
            }
            self.known_stations
                .get(&sid)
                .is_some_and(|st| st.lat.is_finite() && st.lon.is_finite())
                || qn_net::lookup_global_station(&sid).is_some()
        });
        if resolvable_missing {
            self.rebuild_stations();
        }
    }

    fn rebuild_stations(&mut self) {
        let now = self.clock.now();
        let mut by_id: std::collections::BTreeMap<StationId, Station> =
            std::collections::BTreeMap::new();
        for src in &self.sources {
            for st in &src.stations {
                by_id
                    .entry(st.id.clone())
                    .and_modify(|existing| {
                        if (!existing.lat.is_finite() || !existing.lon.is_finite())
                            && st.lat.is_finite()
                            && st.lon.is_finite()
                        {
                            existing.lat = st.lat;
                            existing.lon = st.lon;
                            existing.elev_m = st.elev_m;
                        }
                        if existing.name.is_empty() || existing.name == existing.id.sta {
                            existing.name = st.name.clone();
                        }
                        for ch in &st.channels {
                            if !ch.active_at(now) {
                                // Never let a retired historical FDSN epoch overwrite
                                // an active channel epoch (which would cause
                                // `watchable_stations` to drop the station).
                                if !existing.channels.iter().any(|c| {
                                    c.loc == ch.loc
                                        && c.cha == ch.cha
                                        && c.start == ch.start
                                        && c.end == ch.end
                                }) {
                                    existing.channels.push(ch.clone());
                                }
                                continue;
                            }
                            if let Some(prev) = existing
                                .channels
                                .iter_mut()
                                .find(|c| c.loc == ch.loc && c.cha == ch.cha && c.active_at(now))
                            {
                                if prev.sensitivity.is_none() && ch.sensitivity.is_some() {
                                    *prev = ch.clone();
                                }
                            } else {
                                existing.channels.push(ch.clone());
                            }
                        }
                    })
                    .or_insert_with(|| st.clone());
            }
        }
        let mut watchable_streams = self.subscribed.clone();
        if !self.sources.is_empty() && !self.viewport_windows.is_empty() {
            let mut missing_vp: Vec<Nslc> = Vec::new();
            for win in &self.viewport_windows {
                watchable_streams.push(win.nslc.clone());
                if !by_id.contains_key(&win.nslc.station_id()) {
                    missing_vp.push(win.nslc.clone());
                }
            }
            sort_unique(&mut watchable_streams);
            sort_unique(&mut missing_vp);
            if !missing_vp.is_empty() {
                let known: Vec<Station> = self.known_stations.values().cloned().collect();
                for st in build_offline_stations(&missing_vp, &HashMap::new(), &known) {
                    if st.lat.is_finite() && st.lon.is_finite() {
                        by_id.entry(st.id.clone()).or_insert(st);
                    }
                }
            }
        }
        let mut merged: Vec<Station> = by_id.into_values().collect();
        // Lowest-priority baseline: fill missing coords/names from the local
        // global station catalog without ever overriding configured FDSN data.
        for st in &mut merged {
            let needs_coords = !st.lat.is_finite() || !st.lon.is_finite();
            let needs_name = st.name.is_empty() || st.name == st.id.sta;
            if (needs_coords || needs_name)
                && let Some(entry) = qn_net::lookup_global_station(&st.id)
            {
                if needs_coords {
                    st.lat = entry.lat;
                    st.lon = entry.lon;
                    st.elev_m = entry.elev_m;
                }
                if needs_name && !entry.name.is_empty() {
                    st.name = entry.name;
                }
            }
        }
        enrich_stations_from_response_db(&mut merged, now);
        self.stations = merged.clone();
        self.auto_queue_tables();
        let watchable = watchable_stations(merged, &watchable_streams, now);
        self.emit(EngineEvent::StationsUpdated {
            stations: watchable,
        });
    }

    /// Queries enabled FDSN sources (in priority order) for any subscribed
    /// stations that still lack finite coordinates — even if those stations
    /// came from a different source (e.g. `IU.GUMO`/`TW.*` relayed by ExpTech
    /// without coordinates, enriched immediately from EarthScope FDSN without
    /// waiting for EarthScope's SeedLink discovery).
    fn enrich_missing_station_coords(&mut self) {
        let missing: Vec<Nslc> = self
            .subscribed
            .iter()
            .filter(|n| {
                let sid = n.station_id();
                !self
                    .stations
                    .iter()
                    .any(|st| st.id == sid && st.lat.is_finite() && st.lon.is_finite())
            })
            .cloned()
            .collect();
        if missing.is_empty() {
            return;
        }
        for idx in 0..self.sources.len() {
            let Some(client) = self.sources[idx].fdsn_client.clone() else {
                continue;
            };
            let to_query: Vec<Nslc> = missing
                .iter()
                .filter(|n| !self.coords_enriched.contains(&(idx, n.station_id())))
                .cloned()
                .collect();
            if to_query.is_empty() {
                continue;
            }
            let Some(query) = station_query_for(&to_query) else {
                continue;
            };
            for n in &to_query {
                self.coords_enriched.insert((idx, n.station_id()));
            }
            self.sources[idx].stations_pending = true;
            self.stations_pending = true;
            if self
                .jobs
                .send(Job::Stations {
                    generation: self.generation,
                    source_idx: idx,
                    client: Box::new(client),
                    query,
                })
                .is_err()
            {
                self.sources[idx].stations_pending = false;
                self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
                self.problem("archive workers have stopped".into());
                break;
            }
        }
    }

    fn ensure_host_link(&mut self, host_key: &str, host: &str) {
        self.host_links
            .entry(host_key.to_string())
            .or_insert_with(|| HostSeedLink {
                host: host.to_string(),
                handle: None,
                finished: false,
                resume: HashMap::new(),
                active_streams: Vec::new(),
                initial_conn: None,
                restart_at: None,
            });
    }

    fn host_source_indices(&self, host_key: &str) -> Vec<usize> {
        self.sources
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                (s.config.protocol == SourceProtocol::Seedlink
                    && s.config.seedlink_enabled()
                    && normalize_host_key(&s.config.effective_host()) == host_key)
                    .then_some(i)
            })
            .collect()
    }

    fn host_union_streams(&self, host_key: &str) -> Vec<Nslc> {
        let mut union = Vec::new();
        for idx in self.host_source_indices(host_key) {
            union.extend(self.sources[idx].subscribed.iter().cloned());
        }
        sort_unique(&mut union);
        union
    }

    fn host_has_pending_discover(&self, host_key: &str) -> bool {
        self.host_source_indices(host_key)
            .into_iter()
            .any(|idx| self.sources[idx].discover_pending)
    }

    fn schedule_host_restart(&mut self, host_key: &str) {
        if self.cfg.subscribe_debounce.is_zero() {
            self.sync_host_link(host_key, false);
            return;
        }
        if let Some(link) = self.host_links.get_mut(host_key) {
            link.restart_at = Some(Instant::now() + self.cfg.subscribe_debounce);
        }
    }

    fn flush_due_host_restarts(&mut self) {
        let now = Instant::now();
        let due: Vec<String> = self
            .host_links
            .iter()
            .filter_map(|(k, h)| h.restart_at.filter(|&t| t <= now).map(|_| k.clone()))
            .collect();
        for key in due {
            if let Some(link) = self.host_links.get_mut(&key) {
                link.restart_at = None;
            }
            self.sync_host_link(&key, false);
        }
    }

    /// Reconciles the single multiplexed SeedLink TCP connection for `host_key`
    /// with the union of all subscribed streams across sources sharing that host.
    fn sync_host_link(&mut self, host_key: &str, force: bool) {
        if self.host_has_pending_discover(host_key) {
            return;
        }
        let union = self.host_union_streams(host_key);
        if union.is_empty() {
            self.stop_host_link(host_key);
            if let Some(link) = self.host_links.get_mut(host_key) {
                link.active_streams.clear();
                link.initial_conn = None;
                link.restart_at = None;
            }
            for idx in self.host_source_indices(host_key) {
                if self.sources[idx].phase == LinkPhase::Connecting {
                    self.sources[idx].phase = LinkPhase::Error;
                    if self.sources[idx].detail.is_empty() {
                        self.sources[idx].detail = "no streams".into();
                    }
                }
            }
            self.emit_all_status();
            return;
        }
        if !force
            && self
                .host_links
                .get(host_key)
                .is_some_and(|h| h.handle.is_some() && h.active_streams == union)
        {
            if let Some(link) = self.host_links.get_mut(host_key) {
                link.restart_at = None;
            }
            return;
        }
        self.stop_host_link(host_key);
        let Some(link) = self.host_links.get_mut(host_key) else {
            return;
        };
        let host = link.host.clone();
        if host.is_empty() {
            for idx in self.host_source_indices(host_key) {
                self.sources[idx].phase = LinkPhase::Error;
                self.sources[idx].detail = "empty SeedLink host".into();
            }
            self.emit_all_status();
            return;
        }
        let mut cfg = SeedLinkConfig::new(&host, group_streams(&union));
        cfg.resume = link.resume.clone();
        cfg.keepalive = self.cfg.seedlink_keepalive;
        cfg.timeout = self.cfg.seedlink_timeout;
        cfg.connect_timeout = self.cfg.connect_timeout;
        cfg.reconnect_min = self.cfg.reconnect_min;
        cfg.reconnect_max = self.cfg.reconnect_max;
        let initial_conn = link.initial_conn.take();
        link.active_streams = union;
        link.restart_at = None;
        link.finished = false;
        link.handle = Some(qn_net::spawn_with_conn(cfg, initial_conn));
        for idx in self.host_source_indices(host_key) {
            if !self.sources[idx].subscribed.is_empty() {
                self.sources[idx].phase = LinkPhase::Connecting;
                self.sources[idx].detail.clear();
            }
        }
        self.emit_all_status();
    }

    fn stop_host_link(&mut self, host_key: &str) {
        let Some(handle) = self.host_links.get_mut(host_key).and_then(|h| {
            h.finished = false;
            h.restart_at = None;
            h.handle.take()
        }) else {
            return;
        };
        handle.stop();
        let events = handle.events.clone();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(20)) {
                Ok(ev) => {
                    let stopped = matches!(ev, SeedLinkEvent::Stopped);
                    self.on_seedlink_host(host_key, ev);
                    if stopped || handle.is_finished() {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) if handle.is_finished() => break,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        while let Ok(ev) = events.try_recv() {
            self.on_seedlink_host(host_key, ev);
        }
        let seqs = handle.sequences();
        handle.join();
        if let Some(link) = self.host_links.get_mut(host_key) {
            if !seqs.is_empty() {
                link.resume.extend(seqs);
            }
            link.finished = false;
            link.active_streams.clear();
        }
    }

    fn stop_all_links(&mut self) {
        self.reset_discover_cancel();
        let keys: Vec<String> = self.host_links.keys().cloned().collect();
        for key in keys {
            self.stop_host_link(&key);
        }
        self.host_links.clear();
    }

    fn reap_host_link(&mut self, host_key: &str) {
        let Some(handle) = self.host_links.get_mut(host_key).and_then(|h| {
            h.finished = false;
            h.handle.take()
        }) else {
            return;
        };
        let events = handle.events.clone();
        while let Ok(ev) = events.try_recv() {
            self.on_seedlink_host(host_key, ev);
        }
        let seqs = handle.sequences();
        handle.join();
        if let Some(link) = self.host_links.get_mut(host_key) {
            if !seqs.is_empty() {
                link.resume.extend(seqs);
            }
            link.finished = false;
            link.active_streams.clear();
        }
    }

    fn fetch_fdsn_only_stations(&mut self) {
        let targets: Vec<usize> = self
            .sources
            .iter()
            .enumerate()
            .filter_map(|(idx, s)| {
                (s.config.protocol == SourceProtocol::Seedlink
                    && !s.config.seedlink_enabled()
                    && s.fdsn_client.is_some()
                    && (s.stations_pending || s.stations.is_empty()))
                .then_some(idx)
            })
            .collect();
        for idx in targets {
            let Some(client) = self.sources[idx].fdsn_client.clone() else {
                self.sources[idx].stations_pending = false;
                continue;
            };
            let query = if !self.subscribed.is_empty() {
                station_query_for(&self.subscribed)
            } else {
                let filter = StreamFilter::parse(&self.sources[idx].config.filter);
                if !filter.is_empty() {
                    let exact = filter.exact_nslcs();
                    if !exact.is_empty() {
                        station_query_for(&exact)
                    } else if self.sources[idx].config.discover_taiwan {
                        station_query_for(&taiwan_fallback_streams())
                    } else {
                        Some(StationQuery::default())
                    }
                } else if self.sources[idx].config.discover_taiwan {
                    station_query_for(&taiwan_fallback_streams())
                } else {
                    None
                }
            };
            let Some(query) = query else {
                self.sources[idx].stations_pending = false;
                continue;
            };
            self.sources[idx].stations_pending = true;
            self.stations_pending = true;
            if self
                .jobs
                .send(Job::Stations {
                    generation: self.generation,
                    source_idx: idx,
                    client: Box::new(client),
                    query,
                })
                .is_err()
            {
                self.sources[idx].stations_pending = false;
                self.problem("archive workers have stopped".into());
            }
        }
        self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
    }

    fn fetch_source_stations(&mut self, idx: usize) {
        if idx >= self.sources.len() {
            return;
        }
        self.sources[idx].stations_pending = false;
        let sub = self.sources[idx].subscribed.clone();
        let Some(client) = self.sources[idx].fdsn_client.clone() else {
            if !sub.is_empty() {
                let cur = std::mem::take(&mut self.sources[idx].stations);
                let known: Vec<Station> = self.known_stations.values().cloned().collect();
                self.sources[idx].stations = merge_subscribed_stations(cur, &sub, &known);
                self.rebuild_stations();
            }
            self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
            self.enrich_missing_station_coords();
            return;
        };
        let Some(query) = station_query_for(&sub) else {
            if !sub.is_empty() {
                let cur = std::mem::take(&mut self.sources[idx].stations);
                let known: Vec<Station> = self.known_stations.values().cloned().collect();
                self.sources[idx].stations = merge_subscribed_stations(cur, &sub, &known);
                self.rebuild_stations();
            }
            self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
            self.enrich_missing_station_coords();
            return;
        };
        for n in &sub {
            self.coords_enriched.insert((idx, n.station_id()));
        }
        self.sources[idx].stations_pending = true;
        self.stations_pending = true;
        if self
            .jobs
            .send(Job::Stations {
                generation: self.generation,
                source_idx: idx,
                client: Box::new(client),
                query,
            })
            .is_err()
        {
            self.sources[idx].stations_pending = false;
            if !sub.is_empty() {
                let cur = std::mem::take(&mut self.sources[idx].stations);
                let known: Vec<Station> = self.known_stations.values().cloned().collect();
                self.sources[idx].stations = merge_subscribed_stations(cur, &sub, &known);
                self.rebuild_stations();
            }
            self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
            self.problem("archive workers have stopped".into());
        }
    }

    fn aggregate_source_name(&self) -> Option<String> {
        match self.sources.as_slice() {
            [] => None,
            [one] => Some(one.config.name.clone()),
            [first, rest @ ..] => Some(format!("{} +{}", first.config.name, rest.len())),
        }
    }

    fn aggregate_phase(&self) -> (LinkPhase, String) {
        if self.sources.is_empty() {
            return (LinkPhase::Disconnected, String::new());
        }
        if self.sources.len() == 1 {
            let s = &self.sources[0];
            return (s.phase, s.detail.clone());
        }
        let connected = self
            .sources
            .iter()
            .filter(|s| s.phase == LinkPhase::Connected)
            .count();
        let total = self.sources.len();
        let phase = if connected > 0 {
            LinkPhase::Connected
        } else if self
            .sources
            .iter()
            .any(|s| s.phase == LinkPhase::Connecting)
        {
            LinkPhase::Connecting
        } else if self
            .sources
            .iter()
            .any(|s| s.phase == LinkPhase::Reconnecting)
        {
            LinkPhase::Reconnecting
        } else if self.sources.iter().any(|s| s.phase == LinkPhase::Error) {
            LinkPhase::Error
        } else {
            LinkPhase::Disconnected
        };
        let detail = format!("{connected}/{total} sources connected");
        (phase, detail)
    }

    fn available_station_count_for_source(&self, src: &ActiveSource) -> usize {
        if !src.config.seedlink_enabled() {
            return 0;
        }
        let key = normalize_host_key(&src.config.effective_host());
        let Some(streams) = self.host_available_streams.get(&key) else {
            return 0;
        };
        let mut count = 0usize;
        let mut prev: Option<(&str, &str)> = None;
        for n in streams {
            let cur = (n.net.as_str(), n.sta.as_str());
            if prev != Some(cur) {
                count += 1;
                prev = Some(cur);
            }
        }
        count
    }

    fn emit_all_status(&mut self) {
        let views: Vec<SourceStatusView> = self
            .sources
            .iter()
            .map(|src| src.status_view(self.available_station_count_for_source(src)))
            .collect();
        self.emit(EngineEvent::SourcesStatus(views));
        let (phase, detail) = self.aggregate_phase();
        self.phase = phase;
        if let Some(name) = self.aggregate_source_name() {
            self.emit_status(&name, detail);
        }
    }

    fn inspect(&self) -> Inspect {
        Inspect {
            now: self.clock.now(),
            source: self.aggregate_source_name().unwrap_or_default(),
            phase: self.phase,
            subscribed: self.subscribed.clone(),
            requests_issued: self.requests_issued,
            in_flight: self.store.in_flight(),
            max_request_end: self.max_request_end,
        }
    }

    fn problem(&mut self, message: String) {
        let now = self.clock.now();
        let gap = self.cfg.problem_interval.as_secs_f64();
        if let Some(prev) = self.last_problem_at
            && now - prev < gap
        {
            self.suppressed += 1;
            return;
        }
        let text = if self.suppressed > 0 {
            let n = self.suppressed;
            self.suppressed = 0;
            format!("{message} (+{n} similar)")
        } else {
            message
        };
        self.last_problem_at = Some(now);
        self.emit(EngineEvent::Problem { message: text });
    }

    fn emit_status(&mut self, source: &str, detail: String) {
        self.emit(EngineEvent::Status {
            source: source.to_string(),
            phase: self.phase,
            detail,
        });
    }

    fn circle_model(&self) -> Option<Arc<qn_velocity::LayeredModel>> {
        self.registry
            .resolve(&ModelChoice::new(BundledModel::TaiwanH14_1D))
            .ok()
            .map(|resolved| resolved.layered)
    }

    fn emit_event(&mut self) {
        let mut view = self.session.view();
        if let Some(origin) = view.origin.as_mut()
            && let Some(depth_km) = origin.depth_km
            && let Some(layered) = self.circle_model()
        {
            for arrival in &mut origin.arrivals {
                let Some(dist_km) = arrival.distance_km else {
                    continue;
                };
                let Some(phase) = arrival.phase.as_deref().and_then(|p| match p {
                    "P" => Some(Phase::P),
                    "S" => Some(Phase::S),
                    _ => None,
                }) else {
                    continue;
                };
                let elev_km = Nslc::parse(&arrival.nslc)
                    .map(|n| n.station_id())
                    .and_then(|id| self.stations.iter().find(|s| s.id == id))
                    .map_or(0.0, qn_core::Station::elev_km);
                let r = qn_pipeline::locate::circle_radius(
                    &layered,
                    phase,
                    dist_km,
                    depth_km,
                    elev_km,
                    arrival.residual.unwrap_or(0.0),
                );
                arrival.radius_km = (r.is_finite() && r > 0.0).then_some(r);
            }
        }
        self.emit(EngineEvent::EventChanged(Box::new(view)));
    }

    fn finish_edit(&mut self, result: EditResult) {
        match result {
            EditResult::Applied => self.viewports.note_event(),
            EditResult::Missing => self
                .session
                .set_message(MessageView::new("event.no_such_pick")),
        }
        self.emit_event();
        if result == EditResult::Applied {
            self.emit_frames();
        }
    }

    fn finish_history(&mut self, applied: bool, empty: MessageView) {
        if applied {
            self.viewports.note_event();
        } else {
            self.session.set_message(empty);
        }
        self.emit_event();
        if applied {
            self.emit_frames();
        }
    }

    /// Points the engine's own viewport at the scope, so its data is loaded.
    /// No scope, or no channels, removes it.
    fn sync_scope(&mut self) {
        let spec = self
            .session
            .scope()
            .filter(|scope| !scope.channels.is_empty())
            .map(|scope| ViewportSpec {
                id: SCOPE_VIEWPORT.into(),
                rows: scope
                    .channels
                    .iter()
                    .map(|nslc| RowSpec {
                        nslc: nslc.clone(),
                        kind: RowKind::Wave,
                        spectro_window_s: None,
                    })
                    .collect(),
                window: TimeWindow::Fixed {
                    t0: scope.t0,
                    t1: scope.t1,
                },
                px_width: 800.0,
                display: DisplayOptions::default(),
            });
        match spec {
            Some(spec) => {
                let _ = self.viewports.set(spec);
            }
            None => {
                self.viewports.remove(SCOPE_VIEWPORT);
            }
        }
        self.refresh_viewports(self.clock.now());
    }

    fn grow_scope_after(&mut self, result: EditResult, nslc: &Nslc) {
        if result != EditResult::Applied {
            return;
        }
        let now = self.clock.now();
        if self.session.grow_scope(nslc, &self.subscribed, now) {
            self.sync_scope();
        }
    }

    /// Emits the event and redraws its picks after the event was replaced.
    fn event_replaced(&mut self) {
        self.sync_scope();
        self.viewports.note_event();
        self.emit_event();
        self.emit_frames();
    }

    /// A pick edit by id: refused while a job runs, then sent like any edit.
    fn pick_edit(&mut self, edit: impl FnOnce(&mut EventSession) -> EditResult) {
        if self.refuse_if_busy() {
            return;
        }
        let result = edit(&mut self.session);
        self.finish_edit(result);
    }

    /// [`pick_edit`](Self::pick_edit) that then grows the scope over pick
    /// `id` (moved, or taken into the current event).
    fn pick_edit_growing(&mut self, id: &str, edit: impl FnOnce(&mut EventSession) -> EditResult) {
        if self.refuse_if_busy() {
            return;
        }
        let result = edit(&mut self.session);
        if let Some(nslc) = self
            .session
            .workspace()
            .pick(id)
            .map(|entry| entry.pick.nslc.clone())
        {
            self.grow_scope_after(result, &nslc);
        }
        self.finish_edit(result);
    }

    /// Adds an empty event and makes it current. The scope stays.
    fn new_event(&mut self) {
        self.abandon_job();
        self.session.new_event();
        self.event_replaced();
    }

    fn no_such_event(&mut self, id: &str) {
        self.session
            .set_message(MessageView::new("event.no_such_event").arg("id", id));
        self.emit_event();
    }

    fn select_event(&mut self, id: &str) {
        if self.refuse_if_busy() {
            return;
        }
        if !self.session.select_event(id) {
            self.no_such_event(id);
            return;
        }
        self.scope_to_current(None);
        self.event_replaced();
    }

    fn remove_event(&mut self, id: &str, keep_picks: bool) {
        if self.refuse_if_busy() {
            return;
        }
        let was_current = self.session.current_id() == id;
        if !self.session.remove_event(id, keep_picks) {
            self.no_such_event(id);
            return;
        }
        if was_current {
            self.scope_to_current(None);
        }
        self.event_replaced();
    }

    /// Starts over: a running job is dropped like for a new event.
    fn clear_workspace(&mut self) {
        self.abandon_job();
        self.session.clear_workspace();
        self.event_replaced();
    }

    /// The current event's scope (DESIGN.md "Workspace"): every streamed
    /// component of its picked stations (and, for a catalogue event, of the
    /// ten stations nearest the epicentre) over `origin − 30 s .. origin +
    /// 150 s`, else `first pick − 60 s .. last pick + 120 s`, else the
    /// catalogue time `− 30 s .. + 150 s`, clamped so it ends at now. `None`
    /// when the event has nothing that places it in time.
    fn current_scope(&self) -> Option<Scope> {
        let ws = self.session.workspace();
        let event = ws.current();
        let picks: Vec<&Pick> = ws.event_picks(&event.id).map(|entry| &entry.pick).collect();
        let times: Vec<Epoch> = picks
            .iter()
            .map(|pick| pick.time)
            .filter(|t| t.is_finite())
            .collect();
        let origin_time = event
            .origin
            .as_ref()
            .map(|origin| origin.hypo.time)
            .filter(|t| t.is_finite());
        let first = times.iter().copied().reduce(f64::min);
        let last = times.iter().copied().reduce(f64::max);
        let (t0, t1) = match (origin_time, first, last, event.reference.as_ref()) {
            (Some(t), ..) => (t - CATALOG_PRE_S, t + CATALOG_POST_S),
            (None, Some(first), Some(last), _) => {
                (first - SCOPE_PICK_PRE_S, last + SCOPE_PICK_POST_S)
            }
            (None, _, _, Some(reference)) => (
                reference.time - CATALOG_PRE_S,
                reference.time + CATALOG_POST_S,
            ),
            _ => return None,
        };
        let view = clamp_to_now(TimeView { t0, t1 }, self.clock.now());
        let picked: Vec<Nslc> = picks.iter().map(|pick| pick.nslc.clone()).collect();
        let mut channels = with_all_components(picked, &self.subscribed);
        sort_unique(&mut channels);
        if let Some(reference) = &event.reference {
            let nearest = nearest_station_channels(
                &self.stations,
                &self.subscribed,
                reference.lat,
                reference.lon,
                CATALOG_STATIONS,
            );
            for channel in nearest {
                if !channels.contains(&channel) {
                    channels.push(channel);
                }
            }
        }
        Some(Scope {
            t0: view.t0,
            t1: view.t1,
            channels,
        })
    }

    /// Points the scope at the current event; `fallback` when the event has
    /// nothing that places it in time; otherwise the scope stays.
    fn scope_to_current(&mut self, fallback: Option<Scope>) {
        if let Some(scope) = self.current_scope().or(fallback) {
            self.session.set_scope(Some(scope));
        }
    }

    fn auto_pick(&mut self, method: PickMethod, channels: Vec<Nslc>, t0: Epoch, t1: Epoch) {
        if channels.is_empty() {
            self.session.fail(MessageView::new("event.no_channels"));
            self.emit_event();
            return;
        }
        if !(t0.is_finite() && t1.is_finite()) {
            self.session.fail(
                MessageView::new("event.error").arg("text", "auto-pick window is not finite"),
            );
            self.emit_event();
            return;
        }
        let channels = with_all_components(channels, &self.subscribed);
        let view = clamp_to_now(TimeView { t0, t1 }, self.effective_now());
        self.session.set_scope(Some(Scope {
            t0: view.t0,
            t1: view.t1,
            channels,
        }));
        self.sync_scope();
        self.scope_settled.clear();
        self.session.autopick = Some(method);
        // Every branch of the pump emits the event, scope included.
        self.pump_waiting();
    }

    fn load_catalog_event(&mut self, id: String) {
        let Some(item) = self
            .catalog
            .items
            .iter()
            .find(|item| item.id == id)
            .cloned()
        else {
            self.session
                .set_message(MessageView::new("event.unknown_catalog_id").arg("id", id));
            self.emit_event();
            return;
        };
        self.abandon_job();
        let reference = Reference {
            catalog_id: item.id,
            time: item.time,
            lat: item.lat,
            lon: item.lon,
            depth_km: item.depth_km,
            magnitude: item.magnitude,
            mag_type: item.mag_type,
            place: item.place,
        };
        self.session.add_reference(reference);
        self.scope_to_current(None);
        self.event_replaced();
    }

    /// A catalogue event loaded before station metadata arrived has no
    /// channels yet. Fill them in now.
    fn refill_catalog_scope(&mut self) {
        let Some(reference) = self.session.reference().cloned() else {
            return;
        };
        if self
            .session
            .workspace()
            .event_picks(self.session.current_id())
            .next()
            .is_some()
        {
            return;
        }
        let Some(scope) = self.session.scope().cloned() else {
            return;
        };
        if !scope.channels.is_empty() || self.session.is_busy() {
            return;
        }
        let channels = nearest_station_channels(
            &self.stations,
            &self.subscribed,
            reference.lat,
            reference.lon,
            CATALOG_STATIONS,
        );
        if channels.is_empty() {
            return;
        }
        self.session.set_scope(Some(Scope { channels, ..scope }));
        self.sync_scope();
        self.emit_event();
    }

    fn events_dir(&mut self) -> Option<PathBuf> {
        let dir = self.cfg.events_dir.clone();
        if dir.is_none() {
            self.session
                .set_message(MessageView::new("event.no_events_dir"));
        }
        dir
    }

    /// Writes the event file. Returns its full path.
    fn save_event(&mut self) -> Option<PathBuf> {
        let Some(dir) = self.events_dir() else {
            self.emit_event();
            return None;
        };
        let written = self.write_event_file(&dir);
        match written {
            Ok((name, path)) => {
                self.session.mark_saved(
                    name.clone(),
                    MessageView::new("event.saved")
                        .arg("name", &name)
                        .arg("path", path.display()),
                );
                self.emit_event();
                self.emit_saved_events();
                Some(path)
            }
            Err(text) => {
                self.session
                    .set_message(MessageView::new("event.save_failed").arg("text", text));
                self.emit_event();
                None
            }
        }
    }

    fn write_event_file(&mut self, dir: &Path) -> Result<(String, PathBuf), String> {
        std::fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
        let now = self.clock.now();
        let id = self
            .session
            .ensure_id(|| qn_core::time::format(now.floor(), "%Y%m%d%H%M%S"));
        let name = match self.session.path() {
            Some(name) => name.to_string(),
            None => {
                let time = crate::saved::event_time(&self.session.event()).unwrap_or(now);
                crate::saved::unused_name(dir, &crate::saved::file_name(time, &id))
            }
        };
        let path = crate::saved::resolve(dir, &name)?;
        let text = crate::saved::encode(&self.session.event(), &self.session.saved_state())?;
        crate::saved::write_atomic(&path, &text)?;
        Ok((name, path))
    }

    fn open_event(&mut self, name: &str) {
        let Some(dir) = self.events_dir() else {
            self.emit_event();
            return;
        };
        let read = crate::saved::resolve(&dir, name).and_then(|path| {
            let text = std::fs::read_to_string(&path)
                .map_err(|err| format!("{}: {err}", path.display()))?;
            crate::saved::decode(&text)
        });
        let (event, state) = match read {
            Ok(decoded) => decoded,
            Err(text) => {
                self.session.set_message(
                    MessageView::new("event.open_failed")
                        .arg("name", name)
                        .arg("text", text),
                );
                self.emit_event();
                return;
            }
        };
        self.abandon_job();
        let saved_scope = state.scope.clone();
        self.session.add_opened(event, state, name.to_string());
        self.scope_to_current(saved_scope);
        self.session
            .set_message(MessageView::new("event.opened").arg("name", name));
        self.event_replaced();
    }

    fn export_event(&mut self, format: ExportFormat) {
        let saved = self.session.path().is_some() && !self.session.is_dirty();
        if !saved && (format == ExportFormat::Json || self.session.path().is_none()) {
            let Some(_) = self.save_event() else {
                return;
            };
        }
        let Some(dir) = self.events_dir() else {
            self.emit_event();
            return;
        };
        let Some(name) = self.session.path().map(str::to_string) else {
            return;
        };
        let written = match format {
            ExportFormat::Json => crate::saved::resolve(&dir, &name),
            ExportFormat::Hypo71 | ExportFormat::Quakeml => {
                let stem = name.strip_suffix(".json").unwrap_or(&name);
                let path = dir.join(format!("{stem}.{}", format.extension()));
                let event = self.session.event();
                let text = if format == ExportFormat::Hypo71 {
                    qn_pipeline::hypo71::hypo71_phase_file(
                        std::slice::from_ref(&event),
                        &qn_pipeline::hypo71::Hypo71Options::default(),
                    )
                    .map_err(|err| err.to_string())
                } else {
                    Ok(qn_pipeline::quakeml::quakeml(std::slice::from_ref(&event)))
                };
                text.and_then(|text| crate::saved::write_atomic(&path, &text))
                    .map(|()| path)
            }
        };
        match written {
            Ok(path) => self.session.set_message(
                MessageView::new("event.exported")
                    .arg("format", format.name())
                    .arg("path", path.display()),
            ),
            Err(text) => self.session.set_message(
                MessageView::new("event.export_failed")
                    .arg("format", format.name())
                    .arg("text", text),
            ),
        }
        self.emit_event();
    }

    fn emit_saved_events(&mut self) {
        let dir = self.cfg.events_dir.clone();
        let (items, problems) = dir.as_deref().map(crate::saved::list).unwrap_or_default();
        for message in problems {
            self.problem(message);
        }
        self.emit(EngineEvent::SavedEvents(SavedEventsView {
            dir: dir.map(|dir| dir.display().to_string()).unwrap_or_default(),
            items,
        }));
    }

    fn poll_catalog(&mut self, force: bool) {
        if self.catalog.in_flight {
            return;
        }
        let now = self.clock.now();
        if !now.is_finite() {
            return;
        }
        if !force && self.catalog.next_at.is_some_and(|next| now + 1e-6 < next) {
            return;
        }
        self.catalog.request = self.catalog.request.wrapping_add(1);
        let id = self.catalog.request;
        self.catalog.in_flight = true;
        self.catalog.phase = CatalogPhase::Loading;
        self.catalog.message = None;
        self.emit_catalog();
        let client = FdsnClient::new(self.cfg.catalog_url.as_deref().unwrap_or(USGS_FDSN))
            .with_timeout(self.cfg.fdsn_timeout);
        if self
            .jobs
            .send(Job::Catalog {
                id,
                client: Box::new(client),
                query: catalog_query(now),
            })
            .is_err()
        {
            self.finish_catalog(id, Err("archive workers have stopped".into()));
        }
    }

    fn on_catalog(&mut self, id: u64, result: Result<Vec<EventSummary>, String>) {
        self.finish_catalog(id, result);
    }

    fn finish_catalog(&mut self, id: u64, result: Result<Vec<EventSummary>, String>) {
        if !self.catalog.in_flight || id != self.catalog.request {
            return;
        }
        self.catalog.in_flight = false;
        let now = self.clock.now();
        match result {
            Ok(events) => {
                self.catalog.items = catalog_items(events);
                self.catalog.fetched_at = Some(now);
                self.catalog.phase = CatalogPhase::Ready;
                self.catalog.message = None;
                self.catalog.backoff_s = CATALOG_BACKOFF_MIN_S;
                self.catalog.next_at = Some(now + CATALOG_REFRESH_S);
            }
            Err(err) => {
                let wait = self.catalog.backoff_s;
                self.catalog.phase = CatalogPhase::Failed;
                self.catalog.message =
                    Some(MessageView::new("catalog.fetch_failed").arg("text", err));
                self.catalog.next_at = Some(now + wait);
                self.catalog.backoff_s = (wait * 2.0).min(CATALOG_BACKOFF_MAX_S);
            }
        }
        self.emit_catalog();
    }

    fn emit_catalog(&mut self) {
        self.emit(EngineEvent::Catalog(self.catalog.view()));
    }

    fn render_report_png(
        &self,
        theme: qn_report::Theme,
        tz_offset_secs: i32,
        version: String,
    ) -> Result<Vec<u8>, String> {
        let view = self.session.view();
        let origin = view
            .origin
            .as_ref()
            .ok_or_else(|| "目前事件尚未定位，無法產生定位報告圖片".to_string())?;
        let (Some(origin_t), Some(lat), Some(lon), Some(depth_km)) =
            (origin.time, origin.lat, origin.lon, origin.depth_km)
        else {
            return Err("定位參數不完整，無法產生報告圖片".into());
        };

        let cur_ws = view.events.iter().find(|e| e.id == view.current_id);
        let (source_label, source_note) = classify_report_source(cur_ws, &view.picks);
        let revision_label = if origin.unreliable {
            Some("參考解".to_string())
        } else if cur_ws.is_some_and(|e| e.origin_stale) {
            Some("待更新".to_string())
        } else {
            source_note
        };

        // Preferred magnitude: ML > Mw* > Mw > first finite.
        let finite_mags: Vec<_> = view
            .magnitudes
            .iter()
            .filter(|m| m.value.is_some_and(f64::is_finite))
            .collect();
        let preferred_idx = ["ML", "Mw*", "Mw", "ML*", "Mpd", "Md"]
            .iter()
            .find_map(|want| finite_mags.iter().position(|m| m.mag_type == *want))
            .or_else(|| (!finite_mags.is_empty()).then_some(0));
        let pref = preferred_idx.map(|i| finite_mags[i]);

        let magnitudes: Vec<qn_report::MagnitudeInput> = finite_mags
            .iter()
            .enumerate()
            .map(|(idx, m)| qn_report::MagnitudeInput {
                label: m.mag_type.clone(),
                value: m.value.unwrap_or(0.0),
                uncertainty: m.uncertainty.filter(|v| v.is_finite()),
                stations: (m.n_used > 0).then_some(m.n_used),
                preferred: preferred_idx == Some(idx),
            })
            .collect();

        let cmt = view.cmt.as_ref().and_then(|c| {
            let mw = c.mw?;
            Some(qn_report::CmtInput {
                mw,
                variance_reduction: c.vr.unwrap_or(0.0) * 100.0,
                double_couple: c.dc * 100.0,
                depth_km: c.depth_km,
                stations: c.n_sta,
                moment_tensor: c.mt,
                np1: qn_report::FocalPlaneInput {
                    strike_deg: c.plane1.strike,
                    dip_deg: c.plane1.dip,
                    rake_deg: c.plane1.rake,
                },
                np2: qn_report::FocalPlaneInput {
                    strike_deg: c.plane2.strike,
                    dip_deg: c.plane2.dip,
                    rake_deg: c.plane2.rake,
                },
            })
        });

        // Map station code -> mean signed residual across used arrivals.
        let mut sta_res: std::collections::HashMap<String, (f64, usize)> =
            std::collections::HashMap::new();
        for arr in &origin.arrivals {
            if !arr.used {
                continue;
            }
            let sta_code = arr.nslc.split('.').nth(1).unwrap_or(&arr.nslc).to_string();
            let entry = sta_res.entry(sta_code).or_insert((0.0, 0));
            if let Some(r) = arr.residual.filter(|v| v.is_finite()) {
                entry.0 += r;
                entry.1 += 1;
            }
        }

        let mut seen_sta = std::collections::HashSet::new();
        let mut stations: Vec<qn_report::StationPinInput> = Vec::new();
        for st in &self.stations {
            if !(st.lat.is_finite() && st.lon.is_finite() && seen_sta.insert(st.id.sta.clone())) {
                continue;
            }
            let (used, residual_s) = match sta_res.get(&st.id.sta) {
                Some(&(sum, cnt)) => (true, (cnt > 0).then_some(sum / cnt as f64)),
                None => (false, None),
            };
            stations.push(qn_report::StationPinInput {
                code: st.id.sta.clone(),
                lat: st.lat,
                lon: st.lon,
                used,
                residual_s,
            });
        }

        // Build arrivals table sorted by epicentral distance.
        let mut arrivals: Vec<qn_report::ArrivalRowInput> = origin
            .arrivals
            .iter()
            .filter(|a| a.used)
            .map(|a| {
                let sta_code = a.nslc.split('.').nth(1).unwrap_or(&a.nslc).to_string();
                let phase = a.phase.clone().unwrap_or_else(|| "P".into());
                let pick_time = view
                    .picks
                    .iter()
                    .find(|p| p.nslc == a.nslc && p.phase == phase)
                    .or_else(|| {
                        view.picks.iter().find(|p| {
                            p.nslc.split('.').nth(1) == Some(sta_code.as_str()) && p.phase == phase
                        })
                    })
                    .map(|p| p.time);
                let time_str = pick_time
                    .map(|t| format_hms_tz(t, tz_offset_secs))
                    .unwrap_or_else(|| "—".into());
                qn_report::ArrivalRowInput {
                    station: sta_code,
                    phase,
                    time_str,
                    distance_km: a.distance_km.unwrap_or(0.0),
                    azimuth_deg: a.azimuth.unwrap_or(0.0),
                    residual_s: a.residual.unwrap_or(0.0),
                    weight: a.weight.unwrap_or(0.0),
                }
            })
            .collect();
        arrivals.sort_by(|a, b| {
            a.distance_km
                .total_cmp(&b.distance_km)
                .then_with(|| a.phase.cmp(&b.phase))
        });

        let waveforms = self.build_report_waveforms(origin_t, &arrivals, &view.picks);

        let input = qn_report::LocationReportInput {
            source_label,
            revision_label,
            place_override: self
                .session
                .reference()
                .map(|r| r.place.clone())
                .filter(|s| !s.trim().is_empty()),
            origin_time_str: format_epoch_tz(origin_t, tz_offset_secs),
            lat,
            lon,
            depth_km,
            rms_s: origin.rms.unwrap_or(0.0),
            erh_km: origin.erh_km.filter(|v| v.is_finite()),
            erz_km: origin.erz_km.filter(|v| v.is_finite()),
            gap_deg: origin.gap_deg.unwrap_or(0.0),
            dmin_km: origin.dmin_km.unwrap_or(0.0),
            p_phases: origin.n_p,
            s_phases: origin.n_s,
            used_stations: origin.n_stations,
            quality: origin.quality.clone(),
            model_name: origin.velocity_model.clone(),
            preferred_mag_label: pref.map(|m| m.mag_type.clone()),
            preferred_mag_value: pref.and_then(|m| m.value),
            preferred_mag_err: pref.and_then(|m| m.uncertainty.filter(|v| v.is_finite())),
            preferred_mag_stations: pref.map(|m| m.n_used),
            magnitudes,
            cmt,
            stations,
            arrivals,
            waveforms,
            app_version: version,
        };

        let fonts = crate::assets::load_report_fonts(self.cfg.data_dir.as_deref())?;
        qn_report::render_location_report(&input, theme, &fonts)
    }

    fn build_report_waveforms(
        &self,
        origin_t: f64,
        arrivals: &[qn_report::ArrivalRowInput],
        picks: &[crate::PickItem],
    ) -> Vec<qn_report::WaveformStripInput> {
        let mut chosen_stations: Vec<(String, f64)> = Vec::new();
        for a in arrivals {
            if chosen_stations.iter().any(|(s, _)| s == &a.station) {
                continue;
            }
            chosen_stations.push((a.station.clone(), a.distance_km));
            if chosen_stations.len() >= 4 {
                break;
            }
        }
        if chosen_stations.is_empty() {
            return Vec::new();
        }

        // Determine shared relative time window covering P & S picks of the selected stations.
        let mut latest_rel = 22.0_f64;
        for (sta, _) in &chosen_stations {
            for p in picks {
                if p.nslc.split('.').nth(1) == Some(sta.as_str()) {
                    let rel = p.time - origin_t;
                    if rel.is_finite() && (0.0..=180.0).contains(&rel) {
                        latest_rel = latest_rel.max(rel + 18.0);
                    }
                }
            }
        }
        let start_rel_s = -6.0_f64;
        let duration_s = (latest_rel - start_rel_s).clamp(36.0, 96.0);
        let t0 = origin_t + start_rel_s;
        let t1 = origin_t + start_rel_s + duration_s;

        // Candidate vertical NSLCs present in store.
        let mut out = Vec::new();
        for (sta, dist_km) in chosen_stations {
            let mut candidates: Vec<Nslc> = self
                .subscribed
                .iter()
                .filter(|n| n.sta == sta)
                .cloned()
                .collect();
            for p in picks {
                if let Some(nslc) = Nslc::parse(&p.nslc)
                    && nslc.sta == sta
                    && !candidates.contains(&nslc)
                {
                    candidates.push(nslc);
                }
            }
            // Prefer vertical components (BHZ > HHZ > HLZ > EHZ > any *Z > any).
            candidates.sort_by_key(|n| match n.cha.as_str() {
                "BHZ" => 0u8,
                "HHZ" => 1,
                "HLZ" => 2,
                "EHZ" => 3,
                "SHZ" => 4,
                c if c.ends_with('Z') => 5,
                _ => 6,
            });

            let Some((nslc, samples)) = candidates.into_iter().find_map(|n| {
                let buf = self.store.buffer(&n)?;
                let traces = buf.extract(t0, t1);
                let s = rasterize_report_trace(&traces, origin_t + start_rel_s, duration_s, 360)?;
                Some((n, s))
            }) else {
                continue;
            };

            let p_rel_s = picks
                .iter()
                .find(|p| p.nslc.split('.').nth(1) == Some(sta.as_str()) && p.phase == "P")
                .map(|p| p.time - origin_t);
            let s_rel_s = picks
                .iter()
                .find(|p| p.nslc.split('.').nth(1) == Some(sta.as_str()) && p.phase == "S")
                .map(|p| p.time - origin_t);

            out.push(qn_report::WaveformStripInput {
                station: sta,
                channel: nslc.cha,
                distance_km: dist_km,
                start_rel_s,
                duration_s,
                samples,
                p_rel_s,
                s_rel_s,
            });
        }
        out
    }

    /// Starts whichever job is waiting on the store once its data has settled.
    fn pump_waiting(&mut self) {
        if self.session.magnitudes_waiting {
            self.pump_magnitudes();
        } else {
            self.pump_autopick();
        }
    }

    /// Magnitudes read the scope's waveforms, so they wait for the window to
    /// settle like auto-pick does. Without a scope there is nothing to wait for.
    fn compute_magnitudes(&mut self) {
        if let Some(why) = self.session.magnitude_block() {
            self.session.set_message(why);
            self.emit_event();
            return;
        }
        if self.session.channels().is_empty() {
            self.start_magnitudes(Vec::new());
            return;
        }
        self.scope_settled.clear();
        self.session.magnitudes_waiting = true;
        self.pump_magnitudes();
    }

    /// Channels that settled without samples are left out and named in the
    /// result's message; they do not stop the computation.
    fn pump_magnitudes(&mut self) {
        if !self.session.magnitudes_waiting || self.active.is_some() {
            return;
        }
        let now = self.settle_now();
        if self.stations.is_empty() && self.stations_pending {
            self.announce_loading(now);
            return;
        }
        let missing = match self.window_data(now) {
            WindowData::Loading => {
                self.announce_loading(now);
                return;
            }
            WindowData::Missing(channels) => channels,
            WindowData::Ready { missing } => missing,
        };
        self.finish_loading(now);
        self.session.magnitudes_waiting = false;
        self.reset_progress_gate();
        self.start_magnitudes(missing);
    }

    fn pump_autopick(&mut self) {
        if self.session.autopick.is_none() || self.active.is_some() {
            return;
        }
        let now = self.settle_now();
        if self.stations.is_empty() && self.stations_pending {
            self.announce_loading(now);
            return;
        }
        match self.window_data(now) {
            WindowData::Loading => self.announce_loading(now),
            WindowData::Missing(channels) => {
                let message = if channels.is_empty() {
                    MessageView::new("event.no_channels")
                } else {
                    missing_message(&channels)
                };
                self.finish_loading(now);
                self.reset_progress_gate();
                self.session.fail(message);
                self.emit_event();
            }
            WindowData::Ready { missing } => {
                if self.stations.is_empty() {
                    self.reset_progress_gate();
                    self.session
                        .fail(MessageView::new("event.no_station_coordinates"));
                    self.emit_event();
                    return;
                }
                let method = self.session.autopick.take().unwrap_or_default();
                self.finish_loading(now);
                self.start_pick(method, missing);
            }
        }
    }

    fn announce_loading(&mut self, now: Epoch) {
        self.session.mark_loading();
        let (done, total) = self.loading_counts(now);
        self.update_progress("loading", done, total);
    }

    /// Scope channels settled out of all of them. The unit is channels, the
    /// same ones [`Self::window_data`] waits on, so the count reaches its total
    /// exactly when the job can start.
    fn loading_counts(&self, now: Epoch) -> (u32, u32) {
        let channels = self.session.channels();
        let total = as_u32(channels.len());
        let Some((t0, t1)) = self.session.window() else {
            return (0, total);
        };
        let done = settled_count(channels, |nslc| self.channel_fill(nslc, t0, t1, now));
        (as_u32(done), total)
    }

    /// Sends the loading count at its total once the scope has settled, so
    /// the bar never jumps from a partial count to the next stage.
    fn finish_loading(&mut self, now: Epoch) {
        if self
            .session
            .progress()
            .is_some_and(|progress| progress.stage == "loading")
        {
            let (_, total) = self.loading_counts(now);
            self.update_progress("loading", total, total);
        }
    }

    /// One clock reading for a whole check of the scope. The visible windows
    /// are refreshed at that same instant first: they end at `now` when they
    /// follow it, and the scheduler only treats a tail as live latency (not
    /// something to fetch) when its window reaches `now`. Read at two instants,
    /// a latency tail looked like a hole the archive still owed, and auto-pick
    /// on a live window waited for the live data to fill it.
    fn settle_now(&mut self) -> Epoch {
        let now = self.effective_now();
        self.refresh_viewports(now);
        self.latch_settled(now);
        now
    }

    /// Adds the scope channels the archive no longer owes anything to
    /// [`Self::scope_settled`].
    fn latch_settled(&mut self, now: Epoch) {
        let Some((t0, t1)) = self.session.window() else {
            return;
        };
        let newly: Vec<Nslc> = self
            .session
            .channels()
            .iter()
            .filter(|nslc| {
                !self.scope_settled.contains(*nslc)
                    && !self.store.archive_pending(nslc, t0, t1, now)
            })
            .cloned()
            .collect();
        self.scope_settled.extend(newly);
    }

    fn channel_fill(&self, nslc: &Nslc, t0: Epoch, t1: Epoch, now: Epoch) -> ChannelFill {
        ChannelFill {
            held: self
                .store
                .coverage(nslc, t0, t1, now)
                .iter()
                .any(|span| span.state == Coverage::Held),
            pending: !self.scope_settled.contains(nslc)
                && self.store.archive_pending(nslc, t0, t1, now),
        }
    }

    /// At most ten progress notices a second. A new stage, and a count that
    /// has reached its total, are sent at once. Entering `picking` lists
    /// every scope station as waiting; from then on its count comes from the
    /// rows (see [`Self::on_analysis_row`]).
    fn update_progress(&mut self, stage: &str, done: u32, total: u32) {
        let current = self.session.progress();
        let same = current.is_some_and(|progress| {
            progress.stage == stage && progress.done == done && progress.total == total
        });
        if same && self.emitted_stage.as_deref() == Some(stage) && !self.progress_dirty {
            return;
        }
        let entering = current.is_none_or(|progress| progress.stage != stage);
        self.session.set_progress(stage, done, total);
        if entering && stage == "picking" {
            self.session.start_rows();
        }
        let stage_changed = self.emitted_stage.as_deref() != Some(stage);
        let complete = total > 0 && done == total;
        let due = self
            .last_progress_emit
            .is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL);
        if stage_changed || complete || due {
            self.push_progress();
        } else {
            self.progress_dirty = true;
        }
    }

    fn push_progress(&mut self) {
        self.emitted_stage = self
            .session
            .progress()
            .map(|progress| progress.stage.clone());
        self.last_progress_emit = Some(Instant::now());
        self.progress_dirty = false;
        self.emit_event();
    }

    /// Runs after every batch of messages: a pending change goes out once
    /// the pace allows.
    fn flush_progress(&mut self) {
        if !self.progress_dirty {
            return;
        }
        let due = self
            .last_progress_emit
            .is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL);
        if due {
            self.push_progress();
        }
    }

    fn reset_progress_gate(&mut self) {
        self.progress_dirty = false;
        self.emitted_stage = None;
        self.last_progress_emit = None;
    }

    fn refuse_if_busy(&mut self) -> bool {
        if !self.session.is_busy() {
            return false;
        }
        self.session.set_message(MessageView::new("event.busy"));
        self.emit_event();
        true
    }

    fn abandon_job(&mut self) {
        if let Some(job) = self.active.take() {
            job.cancel.store(true, Ordering::SeqCst);
        }
        self.session.stop_running();
        self.reset_progress_gate();
    }

    fn cancel_requested(&mut self) {
        if let Some(job) = self.active.as_ref() {
            job.cancel.store(true, Ordering::SeqCst);
            // Positions held back by the pace describe a job that is stopping.
            self.progress_dirty = false;
            return;
        }
        if self.session.autopick.is_some()
            || self.session.magnitudes_waiting
            || self.session.is_busy()
        {
            self.reset_progress_gate();
            self.session.finish_cancelled();
            self.emit_event();
        }
    }

    fn on_analysis_progress(&mut self, id: u64, stage: String, done: u32, total: u32) {
        if self.active.as_ref().map(|job| job.id) != Some(id) {
            return;
        }
        if self
            .active
            .as_ref()
            .is_some_and(|job| job.cancel.load(Ordering::SeqCst))
        {
            return;
        }
        self.update_progress(&stage, done, total);
    }

    /// A station's row. Positions and starts keep to the progress pace; a
    /// finished or failed station goes out at once, so the last one (the
    /// full count) is sent before the next stage can replace it. Finishing
    /// also counts the station in `done`, in the same update
    /// ([`EventSession::update_row`]): one message carries both, so no
    /// notice shows a finished row without its count, or the reverse.
    fn on_analysis_row(&mut self, id: u64, station: &str, update: RowUpdate) {
        let Some(job) = self.active.as_ref().filter(|job| job.id == id) else {
            return;
        };
        if job.cancel.load(Ordering::SeqCst) {
            return;
        }
        let finished = matches!(update, RowUpdate::Done | RowUpdate::Failed(_));
        if !self.session.update_row(station, update) {
            return;
        }
        if finished {
            self.push_progress();
        } else {
            self.progress_dirty = true;
        }
    }

    fn on_analysis_done(&mut self, id: u64, result: AnalysisResult) {
        if self.active.as_ref().map(|job| job.id) != Some(id) {
            return;
        }
        let cancelled = self
            .active
            .as_ref()
            .is_some_and(|job| job.cancel.load(Ordering::SeqCst));
        let (missing, target) = self
            .active
            .take()
            .map(|job| (job.missing, job.target))
            .unwrap_or_default();
        let target = target.unwrap_or_else(|| self.session.current_id().to_string());
        self.reset_progress_gate();
        if cancelled {
            self.session.finish_cancelled();
            self.emit_event();
            return;
        }
        match result {
            AnalysisResult::Cancelled => {
                self.session.finish_cancelled();
                self.emit_event();
            }
            AnalysisResult::Pick(Ok(outcome)) => {
                self.session.apply_auto(outcome, &missing);
                self.viewports.note_event();
                self.emit_event();
                self.emit_frames();
            }
            AnalysisResult::Pick(Err(message)) => {
                self.session.fail(message);
                self.emit_event();
            }
            AnalysisResult::Locate(Ok(located)) => {
                self.session.set_origin_and_magnitudes_for(
                    &target,
                    located.origin,
                    located.arrivals,
                    located.fallback_1d,
                    located.magnitudes,
                    located.diagnostics,
                    located.cmt,
                );
                self.viewports.note_event();
                self.emit_event();
                self.emit_frames();
            }
            AnalysisResult::Locate(Err(message)) => {
                self.session.fail(message);
                self.emit_event();
            }
            AnalysisResult::Magnitudes {
                magnitudes,
                diagnostics,
                cmt,
            } => {
                self.session
                    .set_magnitudes_and_cmt_for(&target, magnitudes, diagnostics, cmt);
                if !missing.is_empty() {
                    self.session.note(missing_message(&missing));
                }
                self.emit_event();
            }
        }
    }

    fn store_picker(&mut self, method: PickMethod, picker: Arc<Picker>) {
        match method {
            PickMethod::PhaseNet if self.phasenet.is_none() => self.phasenet = Some(picker),
            PickMethod::StaLta if self.stalta.is_none() => self.stalta = Some(picker),
            _ => {}
        }
    }

    fn next_job(&mut self) -> (u64, Arc<AtomicBool>) {
        self.job_seq = self.job_seq.wrapping_add(1);
        (self.job_seq, Arc::new(AtomicBool::new(false)))
    }

    fn launch(&mut self, id: u64, cancel: Arc<AtomicBool>, missing: Vec<Nslc>, job: AnalysisJob) {
        let target = match &job {
            AnalysisJob::Pick(_) => None,
            AnalysisJob::Locate(_) | AnalysisJob::Magnitudes(_) => {
                Some(self.session.current_id().to_string())
            }
        };
        self.active = Some(ActiveJob {
            id,
            cancel,
            missing,
            target,
        });
        if self.analysis_tx.send(job).is_err() {
            self.active = None;
            self.reset_progress_gate();
            self.session
                .fail(MessageView::new("event.error").arg("text", "analysis worker has stopped"));
            self.emit_event();
        }
    }

    fn window_data(&self, now: Epoch) -> WindowData {
        let Some((t0, t1)) = self.session.window() else {
            return WindowData::Missing(Vec::new());
        };
        classify_window(self.session.channels(), |nslc| {
            self.channel_fill(nslc, t0, t1, now)
        })
    }

    fn window_traces(&self) -> Vec<Trace> {
        let Some((t0, t1)) = self.session.window() else {
            return Vec::new();
        };
        let mut traces = Vec::new();
        for nslc in self.session.channels() {
            if let Some(buffer) = self.store.buffer(nslc) {
                traces.extend(buffer.extract(t0, t1));
            }
        }
        traces
    }

    fn start_pick(&mut self, method: PickMethod, missing: Vec<Nslc>) {
        let Some(window) = self.session.window() else {
            self.session.fail(MessageView::new("event.no_channels"));
            self.emit_event();
            return;
        };
        let model = match self.monitor_model() {
            Ok(model) => model,
            Err(text) => {
                self.session
                    .fail(MessageView::new("event.error").arg("text", text));
                self.emit_event();
                return;
            }
        };
        let picker = match method {
            PickMethod::PhaseNet => self.phasenet.clone(),
            PickMethod::StaLta => self.stalta.clone(),
        };
        let traces = self.window_traces();
        let channels = self.session.channels().to_vec();
        let stations = self.stations.clone();
        let workspace = self.session.workspace().clone();
        let data_dir = self.cfg.data_dir.clone();
        let delay = self.cfg.job_delay;
        let step_delay = self.cfg.step_delay;
        self.session.mark_pending("picking");
        if method == PickMethod::PhaseNet && picker.is_none() {
            self.update_progress("model", 0, 0);
        } else {
            self.update_progress("picking", 0, 0);
        }
        let (id, cancel) = self.next_job();
        let job = AnalysisJob::Pick(PickJob {
            id,
            method,
            picker,
            traces,
            window,
            channels,
            stations,
            model,
            workspace,
            data_dir,
            cancel: Arc::clone(&cancel),
            delay,
            step_delay,
        });
        self.launch(id, cancel, missing, job);
    }

    fn start_locate(&mut self, model: String, station_terms: bool) {
        if let Some(why) = self.session.locate_block() {
            self.session.set_message(why);
            self.emit_event();
            return;
        }
        let choice = match model_choice(&model, station_terms) {
            Ok(choice) => choice,
            Err(err) => {
                self.session.set_message(err);
                self.emit_event();
                return;
            }
        };
        if choice.is_3d()
            && let Some(registry) = &self.tables
        {
            registry.request_tables(&self.pick_stations());
            let progress = table_view(registry.table_progress());
            self.session.set_tables(progress);
        }
        let resolved = {
            let registry = if choice.is_3d() {
                self.tables.as_ref().unwrap_or(&self.registry)
            } else {
                &self.registry
            };
            match registry.resolve(&choice) {
                Ok(model) => model,
                Err(err) => {
                    self.session.fail(error_text(err));
                    self.emit_event();
                    return;
                }
            }
        };
        let fallback_1d = choice.is_3d() && resolved.tables_ready() == 0;
        let event = self.session.event().clone();
        let stations = self.stations.clone();
        let traces = self.locate_traces(&event);
        let mag_model = self
            .registry
            .resolve(&ModelChoice::new(BundledModel::TaiwanH14_1D))
            .ok();
        let data_dir = self.cfg.data_dir.clone();
        let start = self.session.start();
        let delay = self.cfg.job_delay;
        self.session.mark_pending("locating");
        self.update_progress("locating", 0, 0);
        let (id, cancel) = self.next_job();
        let job = AnalysisJob::Locate(LocateJob {
            id,
            event,
            stations,
            traces,
            model: resolved,
            mag_model,
            data_dir,
            start,
            fallback_1d,
            cancel: Arc::clone(&cancel),
            delay,
        });
        self.launch(id, cancel, Vec::new(), job);
    }

    /// Waveforms for computing magnitudes & CMT: in offline file/history mode,
    /// extracts `[t0 - 120, t1 + 180]` across all loaded stations so regional
    /// broadband stations (≥ 50 km) are available for CMT; otherwise uses the
    /// active event scope or falls back to picked stations.
    fn locate_traces(&self, event: &Event) -> Vec<Trace> {
        let mut first = event
            .origin
            .as_ref()
            .map(|o| o.hypo.time)
            .filter(|t| t.is_finite())
            .unwrap_or(f64::INFINITY);
        let mut last = event
            .origin
            .as_ref()
            .map(|o| o.hypo.time)
            .filter(|t| t.is_finite())
            .unwrap_or(f64::NEG_INFINITY);
        let mut sta_ids: Vec<StationId> = Vec::new();
        for pick in &event.picks {
            if pick.time.is_finite() {
                first = first.min(pick.time);
                last = last.max(pick.time);
            }
            let sid = pick.nslc.station_id();
            if !sta_ids.contains(&sid) {
                sta_ids.push(sid);
            }
        }
        if self.offline_mode && first.is_finite() && last.is_finite() {
            let (t0, t1) = (first - 120.0, last + 180.0);
            let mut out = Vec::new();
            for nslc in &self.subscribed {
                if let Some(buffer) = self.store.buffer(nslc) {
                    out.extend(buffer.extract(t0, t1));
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
        let traces = self.window_traces();
        if !traces.is_empty() {
            return traces;
        }
        if !first.is_finite() || !last.is_finite() || sta_ids.is_empty() {
            return Vec::new();
        }
        let (t0, t1) = (first - 120.0, last + 180.0);
        let mut out = Vec::new();
        for nslc in &self.subscribed {
            if sta_ids.contains(&nslc.station_id())
                && let Some(buffer) = self.store.buffer(nslc)
            {
                out.extend(buffer.extract(t0, t1));
            }
        }
        out
    }

    /// [`Self::compute_magnitudes`] has checked the prerequisites; nothing can
    /// change them while the data loads because edits are refused then.
    fn start_magnitudes(&mut self, missing: Vec<Nslc>) {
        let resolved = match self
            .registry
            .resolve(&ModelChoice::new(BundledModel::TaiwanH14_1D))
        {
            Ok(model) => model,
            Err(err) => {
                self.session.fail(error_text(err));
                self.emit_event();
                return;
            }
        };
        let event = self.session.event().clone();
        let stations = self.stations.clone();
        let traces = self.locate_traces(&event);
        let delay = self.cfg.job_delay;
        self.session.mark_pending("magnitudes");
        self.update_progress("magnitudes", 0, 0);
        let (id, cancel) = self.next_job();
        let job = AnalysisJob::Magnitudes(MagnitudeJob {
            id,
            event,
            stations,
            traces,
            model: resolved,
            data_dir: self.cfg.data_dir.clone(),
            cancel: Arc::clone(&cancel),
            delay,
        });
        self.launch(id, cancel, missing, job);
    }

    fn ensure_tables_registry(&mut self) -> Result<(), qn_pipeline::PipelineError> {
        if self.tables.is_none() {
            let dir = table_cache_dir(self.cfg.data_dir.as_deref());
            let registry = ModelRegistry::with_table_cache(
                velocity_dir(self.cfg.data_dir.as_deref()),
                dir,
                BuildParams::default(),
                1,
            )?;
            self.tables = Some(registry);
        }
        Ok(())
    }

    /// Silently queues background 3-D travel-time table builds for all known
    /// in-domain stations when `auto_build_tables3d` is enabled. Cached `.tt3d`
    /// files on disk load immediately without rebuilding.
    fn auto_queue_tables(&mut self) {
        if !self.cfg.auto_build_tables3d || self.stations.is_empty() {
            return;
        }
        if let Err(err) = self.ensure_tables_registry() {
            log::warn!("tt3d: failed to initialize table cache: {err}");
            return;
        }
        let Some(registry) = self.tables.as_ref() else {
            return;
        };
        let queued = registry.request_tables(&self.stations);
        let progress = table_view(registry.table_progress());
        if queued > 0 {
            log::info!(
                "tt3d: auto-queued {queued} station(s) for background 3-D table build (ready={}/{})",
                progress.ready,
                progress.requested
            );
        }
        if self.session.tables_changed(progress) {
            self.emit_event();
        }
    }

    fn build_tables(&mut self) {
        if let Err(err) = self.ensure_tables_registry() {
            self.session.set_message(error_text(err));
            self.emit_event();
            return;
        }
        let picked = self.pick_stations();
        let stations = if picked.is_empty() {
            self.stations.clone()
        } else {
            picked
        };
        if stations.is_empty() {
            self.session
                .set_message(MessageView::new("event.no_stations_for_tables"));
            self.emit_event();
            return;
        }
        let Some(registry) = self.tables.as_ref() else {
            return;
        };
        let queued = registry.request_tables(&stations);
        let progress = table_view(registry.table_progress());
        self.session.set_tables(progress);
        self.session
            .set_message(MessageView::new("event.building_tables").arg("queued", queued));
        self.emit_event();
    }

    fn refresh_tables(&mut self) {
        let Some(progress) = self
            .tables
            .as_ref()
            .map(|registry| registry.table_progress())
        else {
            return;
        };
        if self.session.tables_changed(table_view(progress)) {
            self.emit_event();
        }
    }

    fn pick_stations(&self) -> Vec<Station> {
        let mut ids: Vec<StationId> = self
            .session
            .event()
            .picks
            .iter()
            .map(|pick| pick.nslc.station_id())
            .collect();
        ids.sort();
        ids.dedup();
        self.stations
            .iter()
            .filter(|station| ids.contains(&station.id))
            .cloned()
            .collect()
    }

    // ------------------------------------------------------------ monitor

    /// `<event folder>/auto`, or `auto/replay` for a replay's events.
    fn auto_dir(&self, replay: bool) -> Option<PathBuf> {
        self.cfg.events_dir.as_ref().map(|dir| {
            let auto = dir.join("auto");
            if replay { auto.join("replay") } else { auto }
        })
    }

    /// Reads back the last 7 days of automatic events, then announces the
    /// list and the monitor's state.
    fn monitor_startup(&mut self) {
        let now = self.clock.now();
        let dir = self.auto_dir(false);
        for message in self.monitor.restore(dir.as_deref(), now) {
            self.problem(message);
        }
        self.emit_auto_events();
        self.emit_monitor_picks(true);
        self.emit_monitor_circles(true);
        self.emit_monitor_view(true);
    }

    fn emit_auto_events(&mut self) {
        let now = self.monitor.clock(self.clock.now());
        let items = self.monitor.shown().items(now);
        self.emit(EngineEvent::AutoEvents(items));
    }

    fn emit_monitor_circles(&mut self, force: bool) {
        let now = self.monitor.clock(self.clock.now());
        let circles = self.circle_model().and_then(|layered| {
            monitor_circles(&self.monitor.shown().events, &self.stations, &layered, now)
        });
        if !force && self.monitor.sent_circles == circles {
            return;
        }
        self.monitor.sent_circles = circles.clone();
        self.emit(EngineEvent::MonitorCircles(circles));
    }

    fn emit_monitor_picks(&mut self, force: bool) {
        let now = self.monitor.clock(self.clock.now());
        let (track, window_s) = match &self.monitor.replay {
            Some(replay) => (&replay.track, replay.window_s),
            None => (&self.monitor.live, self.monitor.settings.window_s),
        };
        let picks = collect_monitor_picks(&track.events, track.monitor.as_ref(), now, window_s);
        if !force && self.monitor.sent_picks == picks {
            return;
        }
        self.monitor.sent_picks = picks.clone();
        self.emit(EngineEvent::MonitorPicks(picks));
    }

    /// Monitor stations, live of total, at the monitor clock. Live: data on
    /// all three components within the store's live grace.
    fn monitor_counts(&self, engine_now: Epoch) -> (usize, usize) {
        let live_s = self.store.policy().live_grace_secs;
        match &self.monitor.replay {
            Some(replay) => (
                live_count(&replay.instruments, replay.now, live_s, |n| {
                    replay.buffers.get(n)
                }),
                replay.instruments.len(),
            ),
            None => {
                let instruments = monitor_instruments(&self.subscribed, &self.monitor.settings);
                (
                    live_count(&instruments, engine_now, live_s, |n| self.store.buffer(n)),
                    instruments.len(),
                )
            }
        }
    }

    /// Sends the monitor's state when it changed, at most once a second
    /// (`force`: now, whatever it was).
    fn emit_monitor_view(&mut self, force: bool) {
        if !force
            && self
                .monitor
                .sent_at
                .is_some_and(|at| at.elapsed() < VIEW_INTERVAL)
        {
            return;
        }
        let now = self.clock.now();
        let (live, total) = self.monitor_counts(now);
        let view = self.monitor.view(now, live, total);
        if !force && self.monitor.sent.as_ref() == Some(&view) {
            return;
        }
        self.monitor.sent = Some(view.clone());
        self.monitor.sent_at = Some(Instant::now());
        self.emit(EngineEvent::Monitor(view));
    }

    fn sync_monitor_store_keep(&mut self) {
        let keep = if self.monitor.running {
            self.monitor.settings.window_s + 60.0
        } else {
            0.0
        };
        self.store.set_monitor_keep(keep);
    }

    fn monitor_delete_auto_event(&mut self, id: &str) {
        let track = match self.monitor.replay.as_mut() {
            Some(r) => &mut r.track,
            None => &mut self.monitor.live,
        };
        match track.delete_event(id) {
            Ok(true) => {
                self.emit_auto_events();
                self.emit_monitor_picks(false);
                self.emit_monitor_circles(false);
                self.emit_monitor_view(true);
            }
            Ok(false) => {}
            Err(err) => {
                self.problem(err);
                self.emit_auto_events();
                self.emit_monitor_picks(false);
                self.emit_monitor_circles(false);
                self.emit_monitor_view(true);
            }
        }
    }

    fn monitor_start(&mut self) {
        let had_replay = self.monitor.replay.take().is_some();
        self.monitor.running = true;
        self.monitor.reset_schedule();
        self.sync_monitor_store_keep();
        let instruments = monitor_instruments(&self.subscribed, &self.monitor.settings);
        let now = self.clock.now();
        self.monitor
            .sta
            .warm_up(&instruments, now, |n| self.store.buffer(n));
        if had_replay {
            self.emit_auto_events();
            self.emit_monitor_picks(false);
            self.emit_monitor_circles(false);
        }
        self.pump_monitor();
        self.emit_monitor_view(false);
    }

    fn monitor_stop(&mut self) {
        let had_replay = self.monitor.replay.take().is_some();
        self.monitor.running = false;
        self.monitor.reset_schedule();
        self.sync_monitor_store_keep();
        if self.monitor.backfilling {
            self.monitor.backfilling = false;
            self.monitor.backfill_seq = self.monitor.backfill_seq.wrapping_add(1);
        }
        self.monitor.sta.reset();
        self.emit(EngineEvent::MonitorScan(None));
        if had_replay {
            self.emit_auto_events();
            self.emit_monitor_picks(false);
            self.emit_monitor_circles(false);
        }
        self.emit_monitor_view(true);
    }

    /// New settings take effect at once: the cadence and the exclusions on
    /// the next cycle, the threshold on the next change. A new window
    /// rebuilds the live monitor around its events (see
    /// [`MonitorRuntime::rebuild_live`]); it keeps running.
    fn monitor_configure(&mut self, settings: MonitorSettings) {
        if let Err(err) = settings.validate() {
            self.problem(format!("monitor settings refused: {err}"));
            return;
        }
        let prev_window = self.monitor.settings.window_s;
        let exclude_shrunk = self
            .monitor
            .settings
            .exclude
            .iter()
            .any(|code| !settings.excludes(code));
        let window_changed = settings.window_s.to_bits() != prev_window.to_bits();
        let window_grew = settings.window_s > prev_window;
        self.monitor.settings = settings;
        self.monitor.reschedule_from_settings();
        self.sync_monitor_store_keep();
        if window_changed {
            let changes = self.monitor.rebuild_live(self.clock.now());
            self.monitor_changes(false, &changes);
            self.emit_monitor_picks(false);
        }
        if window_grew || exclude_shrunk {
            self.monitor.reset_backfill();
            self.monitor.next_periodic_at = None;
            self.pump_monitor();
        }
        self.emit_monitor_view(false);
    }

    fn monitor_replay(&mut self, t0: Epoch, t1: Epoch, speed: f64) {
        if let Err(err) = validate_replay(t0, t1, speed) {
            self.problem(format!("monitor replay refused: {err}"));
            return;
        }
        let instruments = monitor_instruments(&self.subscribed, &self.monitor.settings);
        self.monitor.running = false;
        self.monitor.reset_schedule();
        self.monitor.sta.reset();
        self.monitor.replay_seq = self.monitor.replay_seq.wrapping_add(1);
        let generation = self.monitor.replay_seq;
        let mut replay = new_replay(
            generation,
            &self.monitor.settings,
            instruments,
            (t0, t1, speed),
        );
        let fdsn_clients = self.monitor_fdsn_clients();
        let failed = if fdsn_clients.is_empty() {
            Some("no source is connected".to_string())
        } else if replay.instruments.is_empty() {
            Some("the source has no 3-component monitor stations".to_string())
        } else {
            let chunks = replay_requests(&replay.instruments, t0, t1, replay.window_s);
            let job = MonitorJob::Fetch {
                generation,
                clients: fdsn_clients,
                chunks,
            };
            self.monitor_tx
                .send(job)
                .err()
                .map(|_| "the monitor worker has stopped".to_string())
        };
        if let Some(text) = failed {
            replay.phase = ReplayPhase::Done;
            replay.track.stats.error = Some(text);
        }
        self.monitor.replay = Some(replay);
        self.emit(EngineEvent::MonitorScan(None));
        self.emit_auto_events();
        self.emit_monitor_picks(false);
        self.emit_monitor_circles(false);
        self.emit_monitor_view(false);
    }

    /// Writes the live (or replay) monitor's `changes`, sends their alerts,
    /// and sends `auto_events` when the list shown changed.
    fn monitor_changes(&mut self, replay: bool, changes: &[qn_pipeline::realtime::EventChange]) {
        let dir = self.auto_dir(replay);
        let threshold = self.monitor.settings.notify_magnitude;
        let track = if replay {
            match self.monitor.replay.as_mut() {
                Some(r) => &mut r.track,
                None => return,
            }
        } else {
            &mut self.monitor.live
        };
        let (alerts, problems) = track.apply(changes, dir.as_deref(), threshold);
        for message in problems {
            self.problem(message);
        }
        for alert in alerts {
            self.emit(EngineEvent::MonitorAlert(alert));
        }
        if replay == self.monitor.replay.is_some() && !changes.is_empty() {
            self.emit_auto_events();
            self.emit_monitor_circles(false);
        }
    }

    /// Starts the next cycle when it is due and none is running.
    fn pump_monitor(&mut self) {
        if self.monitor.in_flight.is_some() {
            return;
        }
        if self.monitor.replay.is_some() {
            self.pump_replay();
        } else if self.monitor.running {
            self.pump_live();
        }
    }

    fn pump_live(&mut self) {
        let now = self.clock.now();
        if !self.monitor.live_due(now) {
            return;
        }
        // Wait until stream discovery and station metadata finish before the
        // very first cycle so startup does not waste its initial run on zero
        // stations and push the real first scan out by 30 s.
        if self.monitor.last_finish.is_none()
            && (self.stations_pending || (!self.sources.is_empty() && self.subscribed.is_empty()))
        {
            return;
        }
        let instruments = monitor_instruments(&self.subscribed, &self.monitor.settings);
        // Once per connection, pull the recent `window_s` (1 h) of 3-C data
        // from FDSN so the very first auto-locate immediately covers the last
        // hour instead of waiting for live SeedLink packets to accumulate.
        let fdsn_clients = self.monitor_fdsn_clients();
        if !self.monitor.backfilled
            && !self.monitor.backfilling
            && !instruments.is_empty()
            && !fdsn_clients.is_empty()
        {
            self.monitor.backfill_seq = self.monitor.backfill_seq.wrapping_add(1);
            let generation = self.monitor.backfill_seq;
            let chunks = replay_requests(&instruments, now, now, self.monitor.settings.window_s);
            let job = MonitorJob::Backfill {
                generation,
                clients: fdsn_clients,
                chunks,
            };
            if self.monitor_tx.send(job).is_ok() {
                self.monitor.backfilling = true;
                self.emit_monitor_view(true);
                return;
            }
            self.monitor.backfilled = true;
        }
        if self.monitor.rebuild {
            let changes = self.monitor.rebuild_live(now);
            self.monitor_changes(false, &changes);
        }
        let Some(monitor) = self.monitor.live.monitor.take() else {
            return;
        };
        let traces = cycle_traces(&instruments, now, self.monitor.settings.window_s, |n| {
            self.store.buffer(n)
        });
        let data = CycleData::measure(&instruments, &traces, now);
        // A trigger whose picks are not committed yet stays pending for its
        // own cycle.
        if self.monitor.sta_due_at.is_none_or(|t| now >= t) {
            self.monitor.sta_pending = false;
            self.monitor.sta_due_at = None;
        }
        self.launch_cycle(CycleKind::Live, monitor, now, traces, data);
    }

    fn pump_replay(&mut self) {
        let Some(replay) = self.monitor.replay.as_mut() else {
            return;
        };
        if replay.phase != ReplayPhase::Running {
            return;
        }
        if replay.finished() {
            replay.phase = ReplayPhase::Done;
            return;
        }
        if !replay.due() {
            return;
        }
        let Some(monitor) = replay.track.monitor.take() else {
            return;
        };
        let now = replay.next_time();
        replay.now = now;
        replay.cycles += 1;
        replay.advanced_at = Some(Instant::now());
        let traces = cycle_traces(&replay.instruments, now, replay.window_s, |n| {
            replay.buffers.get(n)
        });
        let data = CycleData::measure(&replay.instruments, &traces, now);
        let kind = CycleKind::Replay(replay.generation);
        self.launch_cycle(kind, monitor, now, traces, data);
    }

    fn launch_cycle(
        &mut self,
        kind: CycleKind,
        monitor: qn_pipeline::realtime::Monitor,
        now: Epoch,
        traces: Vec<Trace>,
        data: CycleData,
    ) {
        let job = CycleJob {
            kind,
            monitor,
            now,
            traces,
            stations: self.stations.clone(),
            picker: self.phasenet.clone(),
            model: self.monitor_model(),
        };
        self.monitor.in_flight = Some(InFlight { kind, data, now });
        if let Err(err) = self.monitor_tx.send(MonitorJob::Cycle(Box::new(job))) {
            self.monitor.in_flight = None;
            if let MonitorJob::Cycle(job) = err.into_inner() {
                let error = Err("the monitor worker has stopped".to_string());
                self.on_cycle(kind, job.monitor, error, Duration::ZERO, None);
            }
        } else {
            self.emit_monitor_view(true);
        }
    }

    /// The event panel's association model: TW-H14 1-D, or the 3-D tables
    /// once some have been built (stations without one use the 1-D model).
    fn monitor_model(&self) -> Result<ResolvedModel, String> {
        let three_d = self
            .tables
            .as_ref()
            .filter(|registry| registry.table_progress().ready > 0);
        match three_d {
            Some(registry) => registry.resolve(&ModelChoice::new(BundledModel::TwPsH14_3D)),
            None => self
                .registry
                .resolve(&ModelChoice::new(BundledModel::TaiwanH14_1D)),
        }
        .map_err(|err| err.to_string())
    }

    fn on_monitor(&mut self, out: MonitorOutcome) {
        match out {
            MonitorOutcome::Scan { kind, scan } => {
                if kind == CycleKind::Live
                    && self
                        .monitor
                        .in_flight
                        .as_ref()
                        .is_some_and(|f| f.kind == kind)
                {
                    self.emit(EngineEvent::MonitorScan(Some(scan)));
                }
                return;
            }
            MonitorOutcome::Fetched {
                generation,
                traces,
                failures,
            } => self.on_replay_data(generation, traces, failures),
            MonitorOutcome::Backfilled {
                generation,
                traces,
                failures,
            } => self.on_backfill_data(generation, traces, failures),
            MonitorOutcome::Cycle {
                kind,
                monitor,
                result,
                took,
                loaded,
            } => {
                if let Some(picker) = loaded {
                    self.store_picker(PickMethod::PhaseNet, picker);
                }
                let flight = self.monitor.in_flight.take().filter(|f| f.kind == kind);
                if kind == CycleKind::Live {
                    self.emit(EngineEvent::MonitorScan(None));
                }
                self.on_cycle(kind, *monitor, result, took, flight);
            }
        }
        self.pump_monitor();
        self.emit_monitor_view(true);
    }

    fn on_backfill_data(&mut self, generation: u64, traces: Vec<Trace>, failures: Vec<String>) {
        if generation != self.monitor.backfill_seq {
            return;
        }
        self.monitor.backfilling = false;
        let now = self.clock.now();
        if traces.is_empty() && !failures.is_empty() {
            self.monitor.backfill_attempts = self.monitor.backfill_attempts.saturating_add(1);
            for failure in &failures {
                log::warn!(
                    "monitor startup backfill attempt {} failed: {failure}",
                    self.monitor.backfill_attempts
                );
            }
            if self.monitor.backfill_attempts < 3 {
                // Transient FDSN error: keep backfilled = false and retry in 10 s
                // rather than permanently giving up on the 1-hour history.
                if self.monitor.running && self.monitor.replay.is_none() {
                    self.monitor.next_periodic_at = Some(now + 10.0);
                }
                return;
            }
        }
        self.monitor.backfilled = true;
        self.monitor.backfill_attempts = 0;
        if !traces.is_empty() {
            let trace_count = traces.len();
            let mut ch_set = BTreeSet::new();
            for trace in traces {
                let nslc = trace.nslc.clone();
                ch_set.insert(nslc.clone());
                let t0 = trace.start;
                let t1 = trace.end_exclusive();
                self.viewports.note_samples(&nslc, t0, t1);
                self.helicorders.note_samples(&nslc, t0, t1);
                self.store.insert_live(trace, now);
                self.dirty.insert(nslc);
            }
            log::info!(
                "monitor startup backfill loaded {trace_count} trace(s) across {} channel(s)",
                ch_set.len()
            );
            self.coverage_dirty = true;
            let instruments = monitor_instruments(&self.subscribed, &self.monitor.settings);
            self.monitor
                .sta
                .warm_up(&instruments, now, |n| self.store.buffer(n));
        }
        for failure in failures {
            log::warn!("monitor startup backfill partial failure: {failure}");
        }
        // Trigger the initial 1-hour auto-locate immediately after backfill.
        if self.monitor.running && self.monitor.replay.is_none() {
            self.monitor.next_periodic_at = None;
        }
    }

    fn on_replay_data(&mut self, generation: u64, traces: Vec<Trace>, failures: Vec<String>) {
        let Some(replay) = self
            .monitor
            .replay
            .as_mut()
            .filter(|r| r.generation == generation && r.phase == ReplayPhase::Fetching)
        else {
            return;
        };
        if traces.is_empty() && !failures.is_empty() {
            replay.phase = ReplayPhase::Done;
            replay.track.stats.error = Some(failures.join("; "));
            return;
        }
        replay.fill(traces);
        replay.phase = ReplayPhase::Running;
        for failure in failures {
            self.problem(format!("replay data: {failure}"));
        }
    }

    /// A cycle came back: the monitor returns to its owner, the numbers and
    /// the changes are recorded. A replay's cycle after that replay has ended
    /// is dropped.
    fn on_cycle(
        &mut self,
        kind: CycleKind,
        monitor: qn_pipeline::realtime::Monitor,
        result: Result<qn_pipeline::realtime::StepReport, String>,
        took: Duration,
        flight: Option<InFlight>,
    ) {
        let engine_now = self.clock.now();
        let (replay, finished_at) = match kind {
            CycleKind::Live => {
                self.monitor.live.monitor = Some(monitor);
                self.monitor.note_live_finished(engine_now);
                (false, engine_now)
            }
            CycleKind::Replay(generation) => {
                let Some(r) = self
                    .monitor
                    .replay
                    .as_mut()
                    .filter(|r| r.generation == generation)
                else {
                    return;
                };
                r.track.monitor = Some(monitor);
                (true, r.now)
            }
        };
        let cycle_now = flight.as_ref().map_or(finished_at, |f| f.now);
        let data = flight.map(|f| f.data).unwrap_or_default();
        let track = match self.monitor.replay.as_mut() {
            Some(r) if replay => &mut r.track,
            _ => &mut self.monitor.live,
        };
        track.stats.last_cycle_at = Some(finished_at);
        track.stats.cycle_ms = Some(took.as_secs_f64() * 1e3);
        track.stats.lag_s = data.median_end().map(|end| finished_at - end);
        let mut problem_msg = None;
        let mut changes = match result {
            Ok(report) => {
                track.stats.picks_10m = track
                    .monitor
                    .as_ref()
                    .map_or(0, |m| recent_picks(m, cycle_now));
                track.stats.error = None;
                let label = if replay { "replay" } else { "live" };
                track.log_cycle(label, cycle_now, &report, &data);
                report.changes
            }
            Err(err) => {
                track.stats.error = Some(err.clone());
                problem_msg = Some(format!("monitor cycle failed: {err}"));
                Vec::new()
            }
        };
        if !track.pending_deletes.is_empty() {
            let deleted: std::collections::HashSet<String> =
                track.pending_deletes.drain(..).collect();
            if let Some(m) = track.monitor.as_mut() {
                for id in &deleted {
                    m.delete_event(id);
                }
            }
            changes.retain(|c| !deleted.contains(&c.event.id));
            track.events.retain(|e| !deleted.contains(&e.id));
        }
        if let Some(msg) = problem_msg {
            self.problem(msg);
        }
        self.monitor_changes(replay, &changes);
        if !replay && self.monitor.rebuild {
            let changes = self.monitor.rebuild_live(engine_now);
            self.monitor_changes(false, &changes);
        }
        if replay == self.monitor.replay.is_some() {
            self.emit_monitor_picks(false);
        }
        if let Some(r) = self.monitor.replay.as_mut().filter(|_| replay)
            && r.finished()
        {
            r.phase = ReplayPhase::Done;
        }
    }

    /// Adds an automatic event to the workspace as the current event,
    /// unsaved and clean, or selects it when it is already there.
    fn open_auto_event(&mut self, id: &str) {
        let Some(auto) = self.monitor.find(id).cloned() else {
            self.session.set_message(
                MessageView::new("event.open_failed")
                    .arg("name", id)
                    .arg("text", format!("no automatic event {id}")),
            );
            self.emit_event();
            return;
        };
        self.abandon_job();
        let mut event = auto.event;
        event.id = file_safe_id(&auto.id);
        self.session.add_auto(&auto.id, event);
        self.scope_to_current(None);
        self.session
            .set_message(MessageView::new("event.opened").arg("name", &auto.id));
        self.event_replaced();
    }

    fn emit(&mut self, event: EngineEvent) {
        if self.events.send(event).is_err() {
            self.quit = true;
        }
    }

    fn shutdown_threads(mut self, done_rx: Receiver<JobOut>) {
        self.stop_all_links();
        if let Some(job) = self.active.take() {
            job.cancel.store(true, Ordering::SeqCst);
        }
        let (dummy_analysis, _) = unbounded();
        drop(std::mem::replace(&mut self.analysis_tx, dummy_analysis));
        if let Some(thread) = self.analysis.take() {
            let _ = thread.join();
        }
        let (dummy_monitor, _) = unbounded();
        drop(std::mem::replace(&mut self.monitor_tx, dummy_monitor));
        if let Some(thread) = self.monitor_thread.take() {
            let _ = thread.join();
        }
        let (dummy, _) = unbounded();
        drop(std::mem::replace(&mut self.jobs, dummy));
        drop(done_rx);
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn analysis_worker(rx: Receiver<AnalysisJob>, tx: Sender<Msg>) {
    while let Ok(job) = rx.recv() {
        match job {
            AnalysisJob::Pick(job) => run_pick_job(job, &tx),
            AnalysisJob::Locate(job) => run_locate_job(job, &tx),
            AnalysisJob::Magnitudes(job) => run_magnitude_job(job, &tx),
        }
    }
}

fn report(tx: &Sender<Msg>, id: u64, stage: &str, done: u32, total: u32) {
    let _ = tx.send(Msg::AnalysisProgress {
        id,
        stage: stage.to_string(),
        done,
        total,
    });
}

fn finish(tx: &Sender<Msg>, id: u64, result: AnalysisResult) {
    let _ = tx.send(Msg::AnalysisDone { id, result });
}

/// `true` when the job should stop. The wait is the test delay, checked often
/// so cancel and shutdown do not sit out the whole pause.
fn cancelled_during(delay: Duration, cancel: &AtomicBool) -> bool {
    let deadline = Instant::now() + delay;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return cancel.load(Ordering::SeqCst);
        }
        std::thread::sleep(Duration::from_millis(20).min(deadline.saturating_duration_since(now)));
    }
}

fn load_picker(method: PickMethod) -> Result<Arc<Picker>, MessageView> {
    match method {
        PickMethod::StaLta => {
            let picker = StaLtaPicker::new(StaLtaConfig::default()).map_err(error_text)?;
            Ok(Arc::new(Picker::from(picker)))
        }
        PickMethod::PhaseNet => {
            let net =
                PhaseNet::from_onnx_bytes(crate::assets::PHASENET_ONNX, PhaseNetConfig::default())
                    .map_err(error_text)?;
            Ok(Arc::new(Picker::from(net)))
        }
    }
}

fn run_pick_job(job: PickJob, tx: &Sender<Msg>) {
    if cancelled_during(job.delay, &job.cancel) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    let picker = if let Some(picker) = job.picker {
        picker
    } else {
        if job.method == PickMethod::PhaseNet {
            report(tx, job.id, "model", 0, 0);
        }
        if job.cancel.load(Ordering::SeqCst) {
            finish(tx, job.id, AnalysisResult::Cancelled);
            return;
        }
        match load_picker(job.method) {
            Ok(picker) => {
                let _ = tx.send(Msg::PickerReady {
                    method: job.method,
                    picker: Arc::clone(&picker),
                });
                if job.cancel.load(Ordering::SeqCst) {
                    finish(tx, job.id, AnalysisResult::Cancelled);
                    return;
                }
                picker
            }
            Err(message) => {
                finish(tx, job.id, AnalysisResult::Pick(Err(message)));
                return;
            }
        }
    };
    let instruments = match group_traces(&job.traces, Some(job.window), &GroupConfig::default()) {
        Ok(instruments) => instruments,
        Err(err) => {
            finish(tx, job.id, AnalysisResult::Pick(Err(error_text(err))));
            return;
        }
    };
    if instruments.is_empty() {
        finish(
            tx,
            job.id,
            AnalysisResult::Pick(Err(missing_message(&job.channels))),
        );
        return;
    }
    if job.cancel.load(Ordering::SeqCst) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    let total = as_u32(instruments.len());
    // The only count message: after it, each finished instrument's row
    // message is its count (`on_station`'s counts, sent from several threads,
    // could overtake one another and the rows).
    report(tx, job.id, "picking", 0, total);
    let index = StationIndex::new(job.stations);
    let id = job.id;
    let row_tx = tx.clone();
    let row = move |station: &StationId, update: RowUpdate| {
        let _ = row_tx.send(Msg::AnalysisRow {
            id,
            station: station.to_string(),
            update,
        });
    };
    let on_start = |station: &StationId| row(station, RowUpdate::Started);
    let on_position = |station: &StationId, t: Epoch| {
        row(station, RowUpdate::ReadTo(t));
        if !job.step_delay.is_zero() {
            std::thread::sleep(job.step_delay);
        }
    };
    let on_finish = |station: &StationId| row(station, RowUpdate::Done);
    let on_failure =
        |station: &StationId, error: &str| row(station, RowUpdate::Failed(error.to_string()));
    let picked = auto_pick_with(
        &picker,
        &instruments,
        Some(&index),
        None,
        &AutoPickConfig {
            keep_curves: false,
            ..AutoPickConfig::default()
        },
        &PickControl {
            on_station: None,
            cancel: Some(&job.cancel),
            on_start: Some(&on_start),
            on_position: Some(&on_position),
            on_finish: Some(&on_finish),
            on_failure: Some(&on_failure),
        },
    );
    if picked.cancelled || job.cancel.load(Ordering::SeqCst) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    report(tx, job.id, "associating", 0, 0);
    if job.cancel.load(Ordering::SeqCst) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    let mut workspace = job.workspace;
    let window = AutoWindow {
        t0: job.window.0,
        t1: job.window.1,
        channels: job.channels,
    };
    let locate = AutoLocateConfig::default();
    let magnitude = MagnitudeConfig::default();
    let gf_store = crate::assets::load_gf_store(job.data_dir.as_deref());
    let ctx = AutoContext {
        stations: &index,
        model: &job.model,
        traces: &job.traces,
        locate: &locate,
        magnitude: Some(&magnitude),
        gf_store: gf_store.as_deref(),
        curves: None,
        cancel: Some(&job.cancel),
    };
    let mut progress = |stage: &str, done: u32, total: u32| report(tx, id, stage, done, total);
    let result = integrate(&mut workspace, picked.picks, &window, &ctx, &mut progress);
    if job.cancel.load(Ordering::SeqCst) {
        finish(tx, id, AnalysisResult::Cancelled);
        return;
    }
    match result {
        Ok(Some(summary)) => finish(
            tx,
            id,
            AnalysisResult::Pick(Ok(AutoOutcome { workspace, summary })),
        ),
        Ok(None) => finish(tx, id, AnalysisResult::Cancelled),
        Err(text) => finish(
            tx,
            id,
            AnalysisResult::Pick(Err(MessageView::new("event.error").arg("text", text))),
        ),
    }
}

fn run_locate_job(job: LocateJob, tx: &Sender<Msg>) {
    if cancelled_during(job.delay, &job.cancel) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    let stations = StationIndex::new(job.stations.clone());
    let located = locate_with_model(
        &job.event,
        &stations,
        &job.model,
        &LocateConfig::default(),
        job.start,
    );
    if job.cancel.load(Ordering::SeqCst) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    match located {
        Ok(origin) => {
            let arrivals = theoretical_arrivals(&job.model, &origin.hypo, &stations)
                .into_iter()
                .map(|arrival| {
                    (
                        arrival.receiver_id,
                        ArrivalMark {
                            phase: arrival.phase.to_string(),
                            time: arrival.time,
                        },
                    )
                })
                .collect();
            let (magnitudes, diagnostics, cmt) =
                if !job.traces.is_empty() && !job.cancel.load(Ordering::SeqCst) {
                    let mut located_event = job.event;
                    located_event.origin = Some(origin.clone());
                    let mut mag_stations = job.stations;
                    enrich_stations_from_response_db(&mut mag_stations, origin.hypo.time);
                    let gf_store = crate::assets::load_gf_store(job.data_dir.as_deref());
                    compute_magnitudes_full(
                        &located_event,
                        &mag_stations,
                        &job.traces,
                        job.mag_model
                            .as_ref()
                            .map(|m| m as &dyn qn_velocity::TravelTimeModel),
                        &[],
                        &MagnitudeConfig::default(),
                        gf_store.as_deref(),
                    )
                } else {
                    (Vec::new(), Vec::new(), None)
                };
            if job.cancel.load(Ordering::SeqCst) {
                finish(tx, job.id, AnalysisResult::Cancelled);
                return;
            }
            finish(
                tx,
                job.id,
                AnalysisResult::Locate(Ok(Box::new(Located {
                    origin,
                    arrivals,
                    fallback_1d: job.fallback_1d,
                    magnitudes,
                    diagnostics,
                    cmt,
                }))),
            );
        }
        Err(err) => finish(tx, job.id, AnalysisResult::Locate(Err(error_text(err)))),
    }
}

fn run_magnitude_job(job: MagnitudeJob, tx: &Sender<Msg>) {
    if cancelled_during(job.delay, &job.cancel) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    let mut stations = job.stations;
    if let Some(origin) = job.event.origin.as_ref() {
        enrich_stations_from_response_db(&mut stations, origin.hypo.time);
    }
    let gf_store = crate::assets::load_gf_store(job.data_dir.as_deref());
    let (magnitudes, diagnostics, cmt) = compute_magnitudes_full(
        &job.event,
        &stations,
        &job.traces,
        Some(&job.model),
        &[],
        &MagnitudeConfig::default(),
        gf_store.as_deref(),
    );
    if job.cancel.load(Ordering::SeqCst) {
        finish(tx, job.id, AnalysisResult::Cancelled);
        return;
    }
    finish(
        tx,
        job.id,
        AnalysisResult::Magnitudes {
            magnitudes,
            diagnostics,
            cmt,
        },
    );
}

fn as_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn velocity_dir(base: Option<&Path>) -> PathBuf {
    crate::assets::assets_dir(base).join("velocity")
}

/// Travel-time tables live under the app data directory. The temp directory
/// is only the fallback when no data directory was configured.
fn table_cache_dir(data_dir: Option<&Path>) -> PathBuf {
    match data_dir {
        Some(dir) => dir.join("tt-cache"),
        None => std::env::temp_dir().join("quakeneko-tt-cache"),
    }
}

fn catalog_query(now: Epoch) -> EventQuery {
    EventQuery {
        start: Some(now - CATALOG_SPAN_S),
        end: Some(now),
        area: Some(Area::Rect {
            min_lat: 21.0,
            max_lat: 26.5,
            min_lon: 119.0,
            max_lon: 123.0,
        }),
        min_magnitude: Some(3.0),
        order_by: Some(OrderBy::Time),
        ..Default::default()
    }
}

fn catalog_items(events: Vec<EventSummary>) -> Vec<CatalogItem> {
    let mut items: Vec<CatalogItem> = events.into_iter().map(catalog_item).collect();
    items.sort_by(|a, b| b.time.total_cmp(&a.time));
    items
}

fn catalog_item(event: EventSummary) -> CatalogItem {
    let mag_type = event.mag_type.trim();
    CatalogItem {
        id: event.id,
        time: event.time,
        lat: event.lat,
        lon: event.lon,
        depth_km: event.depth_km.is_finite().then_some(event.depth_km),
        magnitude: event.magnitude.filter(|value| value.is_finite()),
        mag_type: if mag_type.is_empty() {
            None
        } else {
            Some(mag_type.to_string())
        },
        place: event.location_name,
    }
}

fn model_choice(name: &str, station_terms: bool) -> Result<ModelChoice, MessageView> {
    let name = if name.trim().is_empty() {
        "taiwan_h14_1d"
    } else {
        name.trim()
    };
    let model = BundledModel::from_name(name)
        .ok_or_else(|| MessageView::new("event.unknown_model").arg("name", name))?;
    Ok(ModelChoice::new(model).with_terms(station_terms))
}

fn error_text(err: impl ToString) -> MessageView {
    MessageView::new("event.error").arg("text", err.to_string())
}

fn table_view(progress: TableProgress) -> TableView {
    TableView {
        requested: progress.requested,
        ready: progress.ready,
        pending: progress.pending,
        building: progress.building,
        failed: progress.failed,
    }
}

fn group_streams(nslcs: &[Nslc]) -> Vec<StreamRequest> {
    let mut ordered = nslcs.to_vec();
    ordered.sort();
    let mut out: Vec<StreamRequest> = Vec::new();
    for n in ordered {
        let sel = n.seedlink_selector();
        if let Some(req) = out.iter_mut().find(|r| r.net == n.net && r.sta == n.sta) {
            if !req.selectors.contains(&sel) {
                req.selectors.push(sel);
            }
        } else {
            out.push(StreamRequest::from_nslc(&n));
        }
    }
    out
}

fn sort_unique(nslcs: &mut Vec<Nslc>) {
    nslcs.sort();
    nslcs.dedup();
}

fn response_from_channel_info(ch: &ChannelInfo) -> ChannelResponseDetails {
    let units = match &ch.units {
        qn_core::ResponseUnits::Velocity => "M/S".to_string(),
        qn_core::ResponseUnits::Acceleration => "M/S**2".to_string(),
        qn_core::ResponseUnits::Displacement => "M".to_string(),
        qn_core::ResponseUnits::Other(s) => s.clone(),
    };
    let (has_paz, zeros_count, poles_count, normalization_a0, sens, sens_freq) = match &ch.paz {
        Some(p) => (
            true,
            p.zeros.len(),
            p.poles.len(),
            p.normalization.is_finite().then_some(p.normalization),
            ch.sensitivity
                .or(Some(p.sensitivity))
                .filter(|v| v.is_finite() && *v != 0.0),
            ch.sensitivity_freq
                .or(Some(p.sensitivity_freq))
                .filter(|v| v.is_finite()),
        ),
        None => (
            false,
            0,
            0,
            None,
            ch.sensitivity.filter(|v| v.is_finite() && *v != 0.0),
            ch.sensitivity_freq.filter(|v| v.is_finite()),
        ),
    };
    ChannelResponseDetails {
        status: "matched_metadata".into(),
        format: "StationXML".into(),
        source_file: String::new(),
        sensitivity: sens,
        sensitivity_freq: sens_freq,
        input_units: units,
        epoch_start: ch.start.filter(|v| v.is_finite()),
        epoch_end: ch.end.filter(|v| v.is_finite()),
        stage_count: if has_paz { 1 } else { 0 },
        has_paz,
        zeros_count,
        poles_count,
        normalization_a0,
        available_epochs: Vec::new(),
    }
}

/// Builds station metadata for offline MiniSEED channels from live fallback
/// stations, bundled `GDMSstations.csv`, and placeholder stations for unknown
/// codes so every imported channel renders and is selectable.
fn enrich_stations_from_response_db(stations: &mut [Station], epoch_s: Epoch) {
    if !epoch_s.is_finite() {
        return;
    }
    for st in stations.iter_mut() {
        for ch in st.channels.iter_mut() {
            let has_sens = ch.sensitivity.is_some_and(|v| v.is_finite() && v != 0.0);
            if has_sens || ch.paz.is_some() {
                continue;
            }
            let nslc = Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha);
            if let crate::responses::ResponseLookup::Matched(epoch) =
                crate::responses::lookup_response(&nslc, epoch_s)
            {
                let sens = epoch.overall_sensitivity();
                if sens.is_finite() && sens != 0.0 {
                    ch.sensitivity = Some(sens);
                    ch.sensitivity_freq = epoch.sensitivity.map(|(_, f)| f).or(Some(1.0));
                    let u = epoch.input_units().trim().to_ascii_uppercase();
                    let u_head = u.split(['-', '(']).next().unwrap_or(&u).trim();
                    if u.contains("M/S**2")
                        || u.contains("M/S^2")
                        || u.contains("M/S2")
                        || u.contains("M/S/S")
                        || u.contains("M/SEC**2")
                        || u.contains("CM/S**2")
                        || u.contains("CM/S2")
                        || u.contains("ACCELERATION")
                        || u_head == "GAL"
                    {
                        ch.units = qn_core::ResponseUnits::Acceleration;
                    } else if u_head == "M/S"
                        || u_head == "M/SEC"
                        || u_head == "NM/S"
                        || u_head == "CM/S"
                        || u.contains("VELOCITY")
                    {
                        ch.units = qn_core::ResponseUnits::Velocity;
                    } else if u_head == "M"
                        || u_head == "NM"
                        || u_head == "CM"
                        || u.contains("DISPLACEMENT")
                    {
                        ch.units = qn_core::ResponseUnits::Displacement;
                    }
                }
            }
        }
    }
}

fn build_offline_stations(
    channels: &[Nslc],
    rates: &HashMap<Nslc, f64>,
    hints: &[Station],
) -> Vec<Station> {
    let gdms_raw = qn_pipeline::stations::parse_station_csv(crate::assets::GDMS_STATIONS_CSV, None)
        .unwrap_or_default();
    let gdms_tw =
        qn_pipeline::stations::parse_station_csv(crate::assets::GDMS_STATIONS_CSV, Some("TW"))
            .unwrap_or_default();

    let mut by_sta: std::collections::BTreeMap<StationId, Station> =
        std::collections::BTreeMap::new();
    for nslc in channels {
        let sid = nslc.station_id();
        let entry = by_sta.entry(sid.clone()).or_insert_with(|| {
            let global_hit = qn_net::lookup_global_station(&sid).map(|e| e.to_station());
            let matched = hints
                .iter()
                .find(|s| s.id == sid && s.lat.is_finite() && s.lon.is_finite())
                .or(global_hit.as_ref())
                .or_else(|| gdms_raw.iter().find(|s| s.id == sid))
                .or_else(|| gdms_tw.iter().find(|s| s.id == sid))
                .or_else(|| gdms_raw.iter().find(|s| s.id.sta == sid.sta))
                .or_else(|| hints.iter().find(|s| s.id == sid));
            match matched {
                Some(s) => Station {
                    id: sid.clone(),
                    lat: s.lat,
                    lon: s.lon,
                    elev_m: s.elev_m,
                    name: s.name.clone(),
                    channels: s.channels.clone(),
                },
                None => Station {
                    id: sid.clone(),
                    lat: f64::NAN,
                    lon: f64::NAN,
                    elev_m: 0.0,
                    name: String::new(),
                    channels: Vec::new(),
                },
            }
        });
        let rate = rates.get(nslc).copied().unwrap_or(100.0);
        if !entry
            .channels
            .iter()
            .any(|c| c.loc == nslc.loc && c.cha == nslc.cha)
        {
            let hinted_ch = hints
                .iter()
                .filter(|s| s.id == sid)
                .flat_map(|s| s.channels.iter())
                .find(|c| c.loc == nslc.loc && c.cha == nslc.cha)
                .cloned();
            entry.channels.push(hinted_ch.unwrap_or_else(|| {
                let azimuth = if nslc.cha.ends_with('E') { 90.0 } else { 0.0 };
                let dip = if nslc.cha.ends_with('Z') { -90.0 } else { 0.0 };
                ChannelInfo {
                    loc: nslc.loc.clone(),
                    cha: nslc.cha.clone(),
                    rate,
                    azimuth,
                    dip,
                    ..ChannelInfo::default()
                }
            }));
        }
    }
    by_sta.into_values().collect()
}

/// Merges FDSN/known station metadata with every subscribed stream so channels
/// from custom/private SeedLink sources remain visible in the channel tree even
/// when FDSN fails or omits those stations, while rich FDSN metadata always wins.
fn merge_subscribed_stations(
    fetched: Vec<Station>,
    subscribed: &[Nslc],
    fallback_hints: &[Station],
) -> Vec<Station> {
    let mut by_id: std::collections::BTreeMap<StationId, Station> =
        std::collections::BTreeMap::new();
    for st in &fetched {
        by_id.insert(st.id.clone(), st.clone());
    }
    let mut hints = fetched;
    hints.extend(fallback_hints.iter().cloned());
    let synth = build_offline_stations(subscribed, &HashMap::new(), &hints);
    for st in synth {
        by_id
            .entry(st.id.clone())
            .and_modify(|existing| {
                if (!existing.lat.is_finite() || !existing.lon.is_finite())
                    && st.lat.is_finite()
                    && st.lon.is_finite()
                {
                    existing.lat = st.lat;
                    existing.lon = st.lon;
                    existing.elev_m = st.elev_m;
                }
                if existing.name.is_empty() {
                    existing.name = st.name.clone();
                }
                for ch in &st.channels {
                    if !existing
                        .channels
                        .iter()
                        .any(|c| c.loc == ch.loc && c.cha == ch.cha)
                    {
                        existing.channels.push(ch.clone());
                    }
                }
            })
            .or_insert(st);
    }
    by_id.into_values().collect()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Seconds of arrivals behind the reported packet rate. A 20 Hz channel's
/// record holds about 45 s, so a single tick is almost always empty.
const PACKET_WINDOW_S: f64 = 30.0;

fn packet_rate(arrivals: &mut VecDeque<Epoch>, now: Epoch) -> f64 {
    while arrivals
        .front()
        .is_some_and(|time| now - time > PACKET_WINDOW_S)
    {
        arrivals.pop_front();
    }
    arrivals.len() as f64 / PACKET_WINDOW_S
}

/// Keeps the channels a person can watch: being streamed, in their current epoch.
/// A station query returns every epoch since installation, including retired
/// location codes that have no data.
fn watchable_stations(mut stations: Vec<Station>, streams: &[Nslc], now: Epoch) -> Vec<Station> {
    stations.retain_mut(|station| {
        let listed = !station.channels.is_empty();
        let id = station.id.clone();
        station.channels.retain(|ch| {
            ch.active_at(now)
                && streams.iter().any(|n| {
                    n.net == id.net && n.sta == id.sta && n.loc == ch.loc && n.cha == ch.cha
                })
        });
        // A station query made with coordinates only lists no channels at all.
        !listed || !station.channels.is_empty()
    });
    stations
}

fn classify_report_source(
    cur_ws: Option<&crate::WorkspaceEvent>,
    picks: &[crate::PickItem],
) -> (String, Option<String>) {
    let has_auto = picks.iter().any(|p| p.source == "Automatic");
    let has_manual = picks.iter().any(|p| p.source == "Manual");
    let is_auto_event = cur_ws.is_some_and(|e| e.auto_id.is_some());
    // Note: `EventSession::add_auto` sets `edited = true` so auto-pick won't
    // overwrite an opened automatic event, while `dirty` stays `false` until
    // the user actually edits it.
    let modified = cur_ws.is_some_and(|e| e.dirty);

    // 1. 自動定位：全自動（背景即時監測自動偵測與定位，未經手動修改）
    if is_auto_event && !modified && !has_manual {
        return ("自動定位".into(), None);
    }
    // 2. 自動撿拾：手動選取時段 + 模型（PhaseNet / STA-LTA）自動撿拾
    if has_auto && !has_manual {
        let mut methods = picks
            .iter()
            .filter(|p| p.source == "Automatic")
            .map(|p| p.method.as_str());
        let first = methods.next();
        let uniform = first.filter(|f| !f.is_empty() && methods.all(|m| m == *f));
        return ("自動撿拾".into(), uniform.map(str::to_string));
    }
    // 3. 手動撿拾：手動選取時段 + 手動撿拾（若由自動結果再微調則標註人工修正）
    let extra = if is_auto_event || has_auto {
        Some("人工修正".to_string())
    } else {
        None
    };
    ("手動撿拾".into(), extra)
}

fn format_tz_label(tz_offset_secs: i32) -> String {
    if tz_offset_secs == 0 {
        return "UTC".into();
    }
    let sign = if tz_offset_secs >= 0 { '+' } else { '-' };
    let abs = tz_offset_secs.unsigned_abs();
    let hours = abs / 3600;
    let mins = (abs % 3600) / 60;
    if mins == 0 {
        format!("UTC{sign}{hours}")
    } else {
        format!("UTC{sign}{hours}:{mins:02}")
    }
}

fn epoch_to_offset_dt_cs(
    epoch_s: f64,
    tz_offset_secs: i32,
) -> Option<(chrono::DateTime<chrono::FixedOffset>, u32)> {
    if !epoch_s.is_finite() {
        return None;
    }
    let total_cs = (epoch_s * 100.0).round() as i64;
    let whole = total_cs.div_euclid(100);
    let cs = total_cs.rem_euclid(100) as u32;
    let utc = chrono::DateTime::from_timestamp(whole, cs * 10_000_000)?;
    let offset = chrono::FixedOffset::east_opt(tz_offset_secs)
        .unwrap_or_else(|| chrono::FixedOffset::east_opt(0).unwrap());
    Some((utc.with_timezone(&offset), cs))
}

fn format_epoch_tz(epoch_s: f64, tz_offset_secs: i32) -> String {
    use chrono::{Datelike, Timelike};
    match epoch_to_offset_dt_cs(epoch_s, tz_offset_secs) {
        Some((dt, cs)) => format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:02} ({})",
            dt.year(),
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second(),
            cs,
            format_tz_label(tz_offset_secs)
        ),
        None => "—".into(),
    }
}

fn format_hms_tz(epoch_s: f64, tz_offset_secs: i32) -> String {
    use chrono::Timelike;
    match epoch_to_offset_dt_cs(epoch_s, tz_offset_secs) {
        Some((dt, cs)) => format!(
            "{:02}:{:02}:{:02}.{:02}",
            dt.hour(),
            dt.minute(),
            dt.second(),
            cs
        ),
        None => "—".into(),
    }
}

fn rasterize_report_trace(
    traces: &[qn_core::Trace],
    t0: f64,
    duration_s: f64,
    bins: usize,
) -> Option<Vec<f32>> {
    if traces.is_empty() || !duration_s.is_finite() || duration_s <= 0.0 || bins < 4 {
        return None;
    }
    let mut best_mag = vec![0.0_f64; bins];
    let mut best_val = vec![0.0_f64; bins];
    let mut any_sample = false;

    for tr in traces {
        if tr.data.is_empty() || !tr.rate.is_finite() || tr.rate <= 0.0 {
            continue;
        }
        let mut vals: Vec<f64> = tr.data.iter().map(|&v| f64::from(v)).collect();
        qn_dsp::demean(&mut vals);
        let nyq = tr.rate * 0.5;
        if vals.len() >= 32
            && nyq > 4.0
            && let Ok(sos) = qn_dsp::butter(
                2,
                qn_dsp::Band::Bandpass(1.0, (10.0_f64).min(nyq * 0.82)),
                tr.rate,
            )
        {
            let _ = qn_dsp::sosfiltfilt(&sos, &mut vals);
        }
        let dt = 1.0 / tr.rate;
        let start = tr.start;
        for (i, &v) in vals.iter().enumerate() {
            if !v.is_finite() {
                continue;
            }
            let frac = ((start + i as f64 * dt) - t0) / duration_s;
            if !(0.0..=1.0).contains(&frac) {
                continue;
            }
            let idx = ((frac * (bins - 1) as f64).round() as usize).min(bins - 1);
            let mag = v.abs();
            if mag >= best_mag[idx] {
                best_mag[idx] = mag;
                best_val[idx] = v;
                any_sample = true;
            }
        }
    }

    if !any_sample {
        return None;
    }
    let peak = best_mag.iter().copied().fold(0.0_f64, f64::max);
    if !peak.is_finite() || peak <= 0.0 {
        return Some(vec![0.0_f32; bins]);
    }
    Some(
        best_val
            .into_iter()
            .map(|v| (v / peak).clamp(-1.0, 1.0) as f32)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_time_formatters_never_panic_and_round_centiseconds() {
        let t = qn_core::time::from_ymdhms(2026, 12, 13, 9, 39, 6.867);
        assert_eq!(
            format_epoch_tz(t, 8 * 3600),
            "2026-12-13 17:39:06.87 (UTC+8)"
        );
        assert_eq!(format_hms_tz(t, 8 * 3600), "17:39:06.87");
        assert_eq!(format_epoch_tz(t, 0), "2026-12-13 09:39:06.87 (UTC)");
        // Rollover at .996 -> next whole second .00
        let rollover = qn_core::time::from_ymdhms(2026, 12, 13, 9, 39, 59.996);
        assert_eq!(format_hms_tz(rollover, 0), "09:40:00.00");
        assert_eq!(format_epoch_tz(f64::NAN, 0), "—");
    }

    #[test]
    fn report_source_distinguishes_auto_locate_auto_pick_and_manual_pick() {
        let pick = |source: &str, method: &str| crate::PickItem {
            id: "p1".into(),
            event_id: Some("e1".into()),
            nslc: "TW.NACB..BHZ".into(),
            phase: "P".into(),
            time: 0.0,
            uncertainty: None,
            weight: 0,
            polarity: "unknown".into(),
            source: source.into(),
            method: method.into(),
            probability: None,
        };
        let ws = |auto_id: Option<&str>, edited: bool| crate::WorkspaceEvent {
            id: "e1".into(),
            number: 1,
            time: Some(0.0),
            lat: Some(24.0),
            lon: Some(121.5),
            depth_km: Some(10.0),
            magnitude: None,
            quality: Some("A".into()),
            n_picks: 4,
            n_stations: 4,
            located: true,
            unreliable: false,
            origin_stale: false,
            dirty: false,
            edited,
            reference: None,
            auto_id: auto_id.map(str::to_string),
            path: None,
        };

        // 1. Opened automatic monitor event (add_auto sets edited=true, dirty=false) -> 自動定位
        let mut auto_ev = ws(Some("auto-1"), true);
        auto_ev.dirty = false;
        assert_eq!(
            classify_report_source(Some(&auto_ev), &[pick("Automatic", "PhaseNet")]),
            ("自動定位".into(), None)
        );

        // 2. Manual time window + model picks (PhaseNet / STA-LTA) -> 自動撿拾
        let manual_ev = ws(None, false);
        assert_eq!(
            classify_report_source(
                Some(&manual_ev),
                &[pick("Automatic", "PhaseNet"), pick("Automatic", "PhaseNet")]
            ),
            ("自動撿拾".into(), Some("PhaseNet".into()))
        );

        // 3. Manual time window + manual picks -> 手動撿拾
        assert_eq!(
            classify_report_source(Some(&manual_ev), &[pick("Manual", "manual")]),
            ("手動撿拾".into(), None)
        );

        // 4. Auto event with manual pick edits -> 手動撿拾 (人工修正)
        let mut edited_auto = ws(Some("auto-1"), true);
        edited_auto.dirty = true;
        assert_eq!(
            classify_report_source(
                Some(&edited_auto),
                &[pick("Automatic", "PhaseNet"), pick("Manual", "manual")]
            ),
            ("手動撿拾".into(), Some("人工修正".into()))
        );
    }

    fn channel(loc: &str, cha: &str, start: f64, end: Option<f64>) -> qn_core::ChannelInfo {
        qn_core::ChannelInfo {
            loc: loc.into(),
            cha: cha.into(),
            start: Some(start),
            end,
            ..Default::default()
        }
    }

    #[test]
    fn packet_rate_averages_recent_arrivals() {
        let mut arrivals: VecDeque<Epoch> = (0..15).map(|i| 100.0 + f64::from(i)).collect();
        assert!((packet_rate(&mut arrivals, 114.0) - 0.5).abs() < 1e-9);
        assert_eq!(arrivals.len(), 15);
        assert!((packet_rate(&mut arrivals, 135.0) - 10.0 / 30.0).abs() < 1e-9);
        assert_eq!(arrivals.len(), 10);
        assert_eq!(packet_rate(&mut arrivals, 1_000.0), 0.0);
        assert!(arrivals.is_empty());
    }

    #[test]
    fn only_current_streamed_channels_can_be_watched() {
        let mut tato = Station::new("IU", "TATO", 24.97, 121.5, 160.0);
        tato.channels = vec![
            channel("", "BHZ", 100.0, Some(200.0)),
            channel("00", "BHZ", 200.0, Some(900.0)),
            channel("00", "BHZ", 900.0, None),
            channel("10", "BHZ", 900.0, None),
        ];
        let streams = vec![Nslc::new("IU", "TATO", "00", "BHZ")];
        let kept = watchable_stations(vec![tato], &streams, 1_000.0);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].channels.len(), 1);
        assert_eq!(kept[0].channels[0].loc, "00");
        assert_eq!(kept[0].channels[0].end, None);

        let mut retired = Station::new("TW", "TATO", 24.97, 121.5, 160.0);
        retired.channels = vec![channel("", "BHZ", 100.0, Some(200.0))];
        let bare = Station::new("TW", "NACB", 24.17, 121.59, 130.0);
        let kept = watchable_stations(vec![retired, bare], &streams, 1_000.0);
        assert_eq!(
            kept.len(),
            1,
            "a station with only retired channels is dropped"
        );
        assert_eq!(kept[0].id.sta, "NACB", "coordinates-only stations stay");
    }

    #[test]
    fn median_latency_uses_the_middle_of_the_sorted_delays() {
        assert_eq!(median_latency(&[]), None);
        assert_eq!(median_latency(&[f64::NAN, f64::INFINITY]), None);
        let odd = median_latency(&[3.0, 1.0, 2.0]).unwrap();
        assert!((odd - 2.0).abs() < 1e-9);
        let even = median_latency(&[4.0, 1.0, 3.0, 2.0]).unwrap();
        assert!((even - 2.5).abs() < 1e-9);
    }

    #[test]
    fn taiwan_filter_keeps_only_the_broadband_set() {
        assert!(is_taiwan_stream(&Nslc::new("TW", "NACB", "", "BHZ")));
        assert!(is_taiwan_stream(&Nslc::new("TW", "TATO", "", "BHE")));
        assert!(is_taiwan_stream(&Nslc::new("IU", "TATO", "00", "BH1")));
        assert!(!is_taiwan_stream(&Nslc::new("IU", "TATO", "10", "BHZ")));
        assert!(!is_taiwan_stream(&Nslc::new("IU", "TATO", "", "BHZ")));
        assert!(!is_taiwan_stream(&Nslc::new("IU", "ANMO", "00", "BHZ")));
        assert!(!is_taiwan_stream(&Nslc::new("TW", "NACB", "", "HHZ")));
        assert!(!is_taiwan_stream(&Nslc::new("GE", "WLF", "", "BHZ")));
    }

    #[test]
    fn fallback_lists_the_known_stations_and_tato() {
        let streams = taiwan_fallback_streams();
        for sta in ["KMNB", "NACB", "SSLB", "TPUB", "TWGB", "YHNB", "YULB"] {
            assert!(streams.contains(&Nslc::new("TW", sta, "", "BHZ")), "{sta}");
        }
        assert!(streams.contains(&Nslc::new("IU", "TATO", "00", "BHZ")));
        assert!(streams.iter().all(is_taiwan_stream));
        assert!(streams.iter().all(|n| n.loc != "10"));
        let bhz = taiwan_bhz();
        assert_eq!(bhz.len(), 8);
        assert!(bhz.iter().all(|n| n.cha == "BHZ"));
    }

    #[test]
    fn selectors_for_one_station_are_grouped() {
        let reqs = group_streams(&[
            Nslc::new("TW", "NACB", "", "BHZ"),
            Nslc::new("TW", "NACB", "", "BHE"),
            Nslc::new("IU", "TATO", "00", "BHZ"),
        ]);
        assert_eq!(reqs.len(), 2);
        let nacb = reqs.iter().find(|r| r.sta == "NACB").unwrap();
        assert_eq!(nacb.net, "TW");
        assert!(nacb.selectors.contains(&"--BHZ".to_string()));
        assert!(nacb.selectors.contains(&"--BHE".to_string()));
        let tato = reqs.iter().find(|r| r.sta == "TATO").unwrap();
        assert_eq!(tato.selectors, vec!["00BHZ".to_string()]);
    }

    #[test]
    fn table_cache_uses_data_dir_and_temp_only_as_fallback() {
        let base = Path::new("/var/quakeneko");
        assert_eq!(table_cache_dir(Some(base)), base.join("tt-cache"));
        assert_eq!(
            table_cache_dir(None),
            std::env::temp_dir().join("quakeneko-tt-cache")
        );
    }

    #[test]
    fn manual_clock_stays_where_it_is_set() {
        let clock = ManualClock::new(10.0);
        assert_eq!(clock.now(), 10.0);
        clock.set(12.5);
        assert_eq!(EngineClock::now(&clock), 12.5);
    }

    #[test]
    fn service_source_has_no_cargo_manifest_dir_outside_tests() {
        let src = include_str!("service.rs");
        let production = strip_cfg_test(src);
        assert!(
            production.contains("fn velocity_dir"),
            "the production half of service.rs was not kept"
        );
        assert!(
            !production.contains("fn manual_clock_stays_where_it_is_set"),
            "#[cfg(test)] code was left in the production half"
        );
        assert!(
            !production.contains("CARGO_MANIFEST_DIR"),
            "service.rs uses CARGO_MANIFEST_DIR outside #[cfg(test)]"
        );
    }

    /// Source with every `#[cfg(test)]` item removed, so a search sees production code only.
    fn strip_cfg_test(src: &str) -> String {
        let mut out = String::new();
        let mut lines = src.lines();
        while let Some(line) = lines.next() {
            if line.trim_start().starts_with("#[cfg(test)]") {
                let Some(item) = next_item_line(&mut lines) else {
                    break;
                };
                skip_item(&mut lines, &item);
                continue;
            }
            out.push_str(line);
            out.push('\n');
        }
        out
    }

    fn next_item_line<'a>(lines: &mut impl Iterator<Item = &'a str>) -> Option<String> {
        for line in lines {
            let trimmed = line.trim_start();
            if trimmed.starts_with("#[") || trimmed.starts_with("//") || trimmed.is_empty() {
                continue;
            }
            return Some(line.to_string());
        }
        None
    }

    fn skip_item<'a>(lines: &mut impl Iterator<Item = &'a str>, first: &str) {
        let mut depth = first.matches('{').count() as i32 - first.matches('}').count() as i32;
        if depth <= 0 && !first.contains('{') {
            return;
        }
        for line in lines {
            depth += line.matches('{').count() as i32;
            depth -= line.matches('}').count() as i32;
            if depth <= 0 {
                return;
            }
        }
    }

    #[test]
    fn seedlink_info_disk_cache_round_trips_and_skips_loopback() {
        let dir = std::env::temp_dir().join(format!(
            "qn-sl-cache-test-{}-{}",
            std::process::id(),
            now_unix_secs()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let sample = vec![StreamInfo {
            net: "TW".into(),
            sta: "NACB".into(),
            loc: String::new(),
            cha: "BHZ".into(),
            kind: 'D',
            begin: None,
            end: None,
        }];
        let host = "rtserve.earthscope.org:18000";
        write_seedlink_cache(&dir, host, &sample);
        let hit = read_seedlink_cache(&dir, host, Duration::from_secs(6 * 3600));
        assert_eq!(hit, Some(sample.clone()));
        // Zero TTL disables reading cache.
        assert_eq!(read_seedlink_cache(&dir, host, Duration::ZERO), None);
        // Loopback hosts are never cached.
        write_seedlink_cache(&dir, "127.0.0.1:18000", &sample);
        assert_eq!(
            read_seedlink_cache(&dir, "127.0.0.1:18000", Duration::from_secs(3600)),
            None
        );
        // Small server caches expire after SMALL_SEEDLINK_CACHE_MAX_SECS even
        // when the configured TTL is 6 hours.
        let stale_path = seedlink_cache_path(&dir, "seedlink.exptech.dev:18000");
        let stale_payload = SeedlinkInfoCacheFile {
            fetched_at_unix: now_unix_secs().saturating_sub(SMALL_SEEDLINK_CACHE_MAX_SECS + 60),
            streams: sample,
        };
        std::fs::write(&stale_path, serde_json::to_vec(&stale_payload).unwrap()).unwrap();
        assert_eq!(
            read_seedlink_cache(
                &dir,
                "seedlink.exptech.dev:18000",
                Duration::from_secs(6 * 3600)
            ),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_subscribed_stations_uses_known_coords_when_fdsn_omits_lat_lon() {
        let fetched = vec![Station {
            id: StationId::new("TW", "NACB"),
            lat: f64::NAN,
            lon: f64::NAN,
            elev_m: 0.0,
            name: String::new(),
            channels: vec![ChannelInfo {
                loc: String::new(),
                cha: "BHZ".into(),
                rate: 20.0,
                ..ChannelInfo::default()
            }],
        }];
        let fallback = vec![Station {
            id: StationId::new("TW", "NACB"),
            lat: 24.173,
            lon: 121.595,
            elev_m: 130.0,
            name: "Nanao".into(),
            channels: Vec::new(),
        }];
        let sub = vec![Nslc::new("TW", "NACB", "", "BHZ")];
        let merged = merge_subscribed_stations(fetched, &sub, &fallback);
        assert_eq!(merged.len(), 1);
        assert!((merged[0].lat - 24.173).abs() < 1e-6);
        assert!((merged[0].lon - 121.595).abs() < 1e-6);
        assert_eq!(merged[0].name, "Nanao");
    }

    #[test]
    fn fdsn_only_seedlink_source_reports_fdsn_protocol_without_duplicate_detail() {
        let cfg = DataSourceConfig {
            id: "earthscope".into(),
            name: "EarthScope".into(),
            enabled: true,
            protocol: SourceProtocol::Seedlink,
            endpoint: "rtserve.earthscope.org:18000".into(),
            fdsn: "https://service.earthscope.org".into(),
            filter: String::new(),
            use_seedlink: false,
            use_fdsn: true,
            discover_taiwan: false,
            poll_secs: 60,
            streams: Vec::new(),
        };
        let active = ActiveSource {
            config: cfg,
            phase: LinkPhase::Connected,
            detail: String::new(),
            subscribed: Vec::new(),
            discover_pending: false,
            fdsn_client: None,
            ws_client: None,
            stations: Vec::new(),
            stations_pending: false,
            last_poll: None,
            poll_in_flight: false,
        };
        let view = active.status_view(0);
        assert_eq!(view.protocol, SourceProtocol::Fdsn);
        assert_eq!(view.endpoint, "https://service.earthscope.org");
        assert!(view.detail.is_empty());
    }

    #[test]
    fn global_catalog_fills_missing_coords_and_fdsn_overrides_it() {
        let cat = qn_net::GlobalStationCatalog::parse_tsv(
            "JP\tJMJ\t24.7900\t125.2800\t40.0\tMiyakojima\t0\t2013\n\
             TW\tNACB\t24.0000\t121.0000\t10.0\tGlobalOld\t1\t\n",
        );
        qn_net::set_global_catalog(std::sync::Arc::new(cat));

        let fdsn_hint = vec![Station {
            id: StationId::new("TW", "NACB"),
            lat: 24.173,
            lon: 121.595,
            elev_m: 130.0,
            name: "FdsnFresh".into(),
            channels: Vec::new(),
        }];
        let nslcs = vec![
            Nslc::new("JP", "JMJ", "", "BHZ"),
            Nslc::new("TW", "NACB", "", "BHZ"),
        ];
        let rates = HashMap::from([(nslcs[0].clone(), 20.0), (nslcs[1].clone(), 20.0)]);
        let stations = build_offline_stations(&nslcs, &rates, &fdsn_hint);
        let jmj = stations
            .iter()
            .find(|s| s.id == StationId::new("JP", "JMJ"))
            .expect("JP.JMJ present");
        assert!((jmj.lat - 24.79).abs() < 1e-6);
        assert!((jmj.lon - 125.28).abs() < 1e-6);
        assert_eq!(jmj.name, "Miyakojima");

        let nacb = stations
            .iter()
            .find(|s| s.id == StationId::new("TW", "NACB"))
            .expect("TW.NACB present");
        assert!((nacb.lat - 24.173).abs() < 1e-6);
        assert!((nacb.lon - 121.595).abs() < 1e-6);
        assert_eq!(nacb.name, "FdsnFresh");
    }

    #[test]
    fn empty_filter_on_large_global_seedlink_prefers_regional_default_streams() {
        let mut raw = Vec::new();
        // 150 alphabetical US-like streams that would previously fill all 120 slots.
        for i in 0..50 {
            let sta = format!("S{i:03}");
            for cha in ["HHZ", "HHN", "HHE"] {
                raw.push(StreamInfo {
                    net: "1E".into(),
                    sta: sta.clone(),
                    loc: "00".into(),
                    cha: cha.into(),
                    kind: 'D',
                    begin: None,
                    end: None,
                });
            }
        }
        // ExpTech + Taiwan + regional IU stations later in the alphabet.
        for (net, sta, loc, cha) in [
            ("ET", "KHH1", "", "EHZ"),
            ("ET", "NAN1", "", "HHZ"),
            ("TW", "NACB", "", "BHZ"),
            ("IU", "TATO", "00", "BHZ"),
            ("IU", "MAJO", "00", "BHZ"),
            ("IU", "ANMO", "00", "BHZ"),
        ] {
            raw.push(StreamInfo {
                net: net.into(),
                sta: sta.into(),
                loc: loc.into(),
                cha: cha.into(),
                kind: 'D',
                begin: None,
                end: None,
            });
        }
        let cfg = DataSourceConfig {
            id: "exptech-studio".into(),
            name: "ExpTech Studio".into(),
            enabled: true,
            protocol: SourceProtocol::Seedlink,
            endpoint: "seedlink.exptech.dev:18000".into(),
            fdsn: "https://fdsn.exptech.dev".into(),
            filter: String::new(),
            use_seedlink: true,
            use_fdsn: true,
            discover_taiwan: false,
            poll_secs: 10,
            streams: Vec::new(),
        };
        let (picked, err) = filter_seedlink_streams(&raw, &cfg);
        assert!(err.is_none());
        assert!(picked.iter().any(|n| n.net == "ET" && n.sta == "KHH1"));
        assert!(picked.iter().any(|n| n.net == "TW" && n.sta == "NACB"));
        assert!(picked.iter().any(|n| n.net == "IU" && n.sta == "TATO"));
        assert!(picked.iter().any(|n| n.net == "IU" && n.sta == "MAJO"));
        assert!(!picked.iter().any(|n| n.net == "1E"));
        assert!(!picked.iter().any(|n| n.sta == "ANMO"));
    }

    #[test]
    fn history_progress_tracks_per_target_stage_and_recalculates_eta_when_stalled() {
        let t0 = Instant::now();
        let mut st = HistoryProgressState {
            started: t0,
            targets: vec![TargetProgress::new(t0), TargetProgress::new(t0)],
            last_emit: t0,
        };
        // Fast source (0): 53 waveform channels + 4 response units, finishes in 2s.
        st.targets[0].stage = "responses";
        st.targets[0].work_started = Some(t0);
        st.targets[0].total = 57;
        st.targets[0].done = 57;
        st.targets[0].advances = 10;
        st.targets[0].last_advance = Some(t0 + Duration::from_secs(2));
        st.targets[0].finished = true;

        // Slow source (1): 94 waveform channels, still waiting on its first chunk.
        st.targets[1].stage = "waveforms";
        st.targets[1].work_started = Some(t0);
        st.targets[1].total = 94;
        st.targets[1].done = 0;

        let snap0 = st.snapshot(t0 + Duration::from_secs(2));
        assert_eq!(
            snap0.stage, "waveforms",
            "unfinished waveforms must not display as responses"
        );
        assert_eq!(snap0.done, 57);
        assert_eq!(snap0.total, 151);
        assert_eq!(
            snap0.eta_s, None,
            "must not extrapolate fast source speed onto slow source with zero progress"
        );

        // Slow source completes first chunk (6/94) at t = 3s (avg_step = 3s, base_eta = 88/2 = 44s).
        st.targets[1].done = 6;
        st.targets[1].advances = 1;
        st.targets[1].last_advance = Some(t0 + Duration::from_secs(3));
        let snap1 = st.snapshot(t0 + Duration::from_secs(3));
        assert!((snap1.eta_s.unwrap() - 44.0).abs() < 0.2);

        // 1s later (within avg_step = 3s): counts down smoothly to ~43s.
        let snap2 = st.snapshot(t0 + Duration::from_secs(4));
        assert!((snap2.eta_s.unwrap() - 43.0).abs() < 0.2);

        // 12s later (stalled well past avg_step): ETA dynamically revises upward (~220s), never frozen!
        let snap3 = st.snapshot(t0 + Duration::from_secs(15));
        assert!(snap3.eta_s.unwrap() > 150.0);
        let snap4 = st.snapshot(t0 + Duration::from_secs(16));
        assert!(snap4.eta_s.unwrap() > snap3.eta_s.unwrap());
    }

    #[test]
    fn history_progress_shows_the_fallback_stage_while_a_fallback_source_runs() {
        let t0 = Instant::now();
        let mut st = HistoryProgressState {
            started: t0,
            targets: vec![TargetProgress::new(t0)],
            last_emit: t0,
        };
        st.targets[0].stage = "responses";
        st.targets[0].total = 10;
        st.targets[0].done = 10;
        st.targets[0].finished = true;
        assert_eq!(st.snapshot(t0).stage, "responses");

        st.targets.push(TargetProgress {
            fallback: true,
            ..TargetProgress::new(t0)
        });
        st.targets[1].stage = "waveforms";
        st.targets[1].total = 3;
        let snap = st.snapshot(t0);
        assert_eq!(snap.stage, "fallback");
        assert_eq!(
            (snap.done, snap.total),
            (10, 13),
            "real counts, both sources"
        );

        st.targets[1].done = 3;
        st.targets[1].finished = true;
        assert_ne!(st.snapshot(t0).stage, "fallback");
    }
}
