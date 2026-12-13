//! The backend seam: everything the UI asks for ([`Command`]) and everything it is
//! told ([`Message`]) goes through the [`Backend`] trait.
//!
//! The UI thread never blocks: it calls [`Backend::send`] and, once per frame,
//! drains [`Backend::poll`] into the pure reducer [`crate::state::apply`].
//! Backends run their work on their own threads and call the [`Waker`] given to
//! [`Backend::set_waker`] whenever new messages are queued.
//!
//! The implementation is [`real::RealBackend`] (SeedLink and FDSN via `qn-net`, display
//! DSP via `qn-dsp`, picking and location via the pipeline). A scripted backend for UI
//! tests lives under `tests/`, not in this crate's shipped code.

pub mod assets;
pub mod dsp;
pub mod io;
pub mod pipeline;
pub mod real;

use std::path::PathBuf;
use std::sync::Arc;

#[cfg(test)]
use parking_lot::Mutex;
use qn_core::{
    Epoch, Event, Hypocenter, MagType, Magnitude, Nslc, Origin, Phase, Pick, Station, StationId,
    Trace,
};
use serde::{Deserialize, Serialize};

/// Identifies one request so its replies (progress, results, errors) can be matched.
pub type RequestId = u64;

/// A closed time interval `[start, end]` in epoch seconds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimeWindow {
    /// Start, epoch seconds.
    pub start: Epoch,
    /// End, epoch seconds.
    pub end: Epoch,
}

impl TimeWindow {
    /// A window from `start` to `end` (swapped if given in reverse order).
    pub fn new(start: Epoch, end: Epoch) -> Self {
        if end < start {
            Self {
                start: end,
                end: start,
            }
        } else {
            Self { start, end }
        }
    }

    /// A window of `duration` seconds ending at `end`.
    pub fn ending_at(end: Epoch, duration: f64) -> Self {
        Self::new(end - duration, end)
    }

    /// Length in seconds.
    pub fn duration(&self) -> f64 {
        self.end - self.start
    }

    /// Whether `t` lies inside the window (inclusive).
    pub fn contains(&self, t: Epoch) -> bool {
        t >= self.start && t <= self.end
    }

    /// Whether two windows overlap.
    pub fn overlaps(&self, other: &TimeWindow) -> bool {
        self.start <= other.end && other.start <= self.end
    }

    /// Centre time.
    pub fn centre(&self) -> Epoch {
        0.5 * (self.start + self.end)
    }

    /// The same span, shifted so it ends at or before `now`. A window that
    /// already ends by `now` is unchanged. Non-finite `now` is left alone.
    pub fn not_after(self, now: Epoch) -> Self {
        if !now.is_finite() || !self.end.is_finite() || self.end <= now {
            return self;
        }
        Self::ending_at(now, self.duration().max(0.0))
    }
}

/// A SeedLink server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeedLinkServer {
    /// Display name, unique among sources.
    pub name: String,
    /// Host name.
    pub host: String,
    /// TCP port (usually 18000).
    pub port: u16,
}

/// An FDSN web-service provider (station, dataselect and/or event services under `base_url`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FdsnProvider {
    /// Display name, unique among sources.
    pub name: String,
    /// Base URL, e.g. `https://service.iris.edu`.
    pub base_url: String,
    /// Provides `fdsnws-station`.
    pub station: bool,
    /// Provides `fdsnws-dataselect`.
    pub dataselect: bool,
    /// Provides `fdsnws-event`.
    pub event: bool,
}

/// Where data comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DataSource {
    /// A real-time SeedLink server.
    SeedLink(SeedLinkServer),
    /// An FDSN web-service provider.
    Fdsn(FdsnProvider),
}

/// Display name of the built-in Taiwan real-time source.
pub const TAIWAN_SOURCE_NAME: &str = "IRIS 台灣即時 / IRIS Taiwan live";
/// SeedLink host for [`taiwan_seedlink`].
pub const TAIWAN_SEEDLINK_HOST: &str = "rtserve.earthscope.org";
/// SeedLink port for [`taiwan_seedlink`].
pub const TAIWAN_SEEDLINK_PORT: u16 = 18000;

/// The default SeedLink server: EarthScope's ring server, Taiwan streams.
pub fn taiwan_seedlink() -> SeedLinkServer {
    SeedLinkServer {
        name: TAIWAN_SOURCE_NAME.into(),
        host: TAIWAN_SEEDLINK_HOST.into(),
        port: TAIWAN_SEEDLINK_PORT,
    }
}

/// Whether this SeedLink server is the EarthScope ring server the Taiwan source uses.
pub fn is_taiwan_seedlink(source: &DataSource) -> bool {
    matches!(source, DataSource::SeedLink(s)
        if s.host.eq_ignore_ascii_case(TAIWAN_SEEDLINK_HOST) && s.port == TAIWAN_SEEDLINK_PORT)
}

/// Streams to subscribe when `INFO STREAMS` is not available yet: the BATS broadband
/// stations and `IU.TATO.00.BH?`. Location `10` is a second sensor that the live
/// discovery filter does not keep, and `IU.TATO` with an empty location is not a stream.
pub fn taiwan_fallback_streams() -> Vec<Nslc> {
    const STATIONS: &[&str] = &["KMNB", "NACB", "SSLB", "TPUB", "TWGB", "YHNB", "YULB"];
    let mut v = Vec::with_capacity(STATIONS.len() * 3 + 3);
    for sta in STATIONS {
        for cha in ["BHE", "BHN", "BHZ"] {
            v.push(Nslc::new("TW", sta, "", cha));
        }
    }
    for cha in ["BH1", "BH2", "BHZ"] {
        v.push(Nslc::new("IU", "TATO", "00", cha));
    }
    v
}

/// A channel the live Taiwan source should stream: any `TW.*.*.BH?`, or `IU.TATO.00.BH?`.
pub fn is_taiwan_live_stream(n: &Nslc) -> bool {
    let bh = {
        let b = n.cha.as_bytes();
        b.len() == 3 && b[0].eq_ignore_ascii_case(&b'B') && b[1].eq_ignore_ascii_case(&b'H')
    };
    bh && (n.net.eq_ignore_ascii_case("TW")
        || (n.net.eq_ignore_ascii_case("IU")
            && n.sta.eq_ignore_ascii_case("TATO")
            && n.loc == "00"))
}

impl DataSource {
    /// The unique name used to address this source in commands and messages.
    pub fn name(&self) -> &str {
        match self {
            DataSource::SeedLink(s) => &s.name,
            DataSource::Fdsn(f) => &f.name,
        }
    }

    /// A key unique among all sources: `seedlink:<name>` or `fdsn:<name>`.
    pub fn key(&self) -> String {
        match self {
            DataSource::SeedLink(s) => format!("seedlink:{}", s.name),
            DataSource::Fdsn(f) => format!("fdsn:{}", f.name),
        }
    }

    /// The short name with a kind icon, for narrow places (the source picker): `📡 EarthScope`.
    pub fn short_label(&self) -> String {
        let icon = match self {
            DataSource::SeedLink(_) => "📡",
            DataSource::Fdsn(_) => "🌐",
        };
        format!("{icon} {}", self.name())
    }

    /// Where the source lives: `host:port` or the FDSN base URL.
    pub fn address(&self) -> String {
        match self {
            DataSource::SeedLink(s) => format!("{}:{}", s.host, s.port),
            DataSource::Fdsn(f) => f.base_url.clone(),
        }
    }

    /// A human-readable label including the kind and address.
    pub fn label(&self) -> String {
        match self {
            DataSource::SeedLink(s) => format!("SeedLink · {} ({}:{})", s.name, s.host, s.port),
            DataSource::Fdsn(f) => format!("FDSN · {} ({})", f.name, f.base_url),
        }
    }

    /// Whether the source can stream in real time.
    pub fn is_realtime(&self) -> bool {
        matches!(self, DataSource::SeedLink(_))
    }

    /// Whether the source can serve station metadata.
    pub fn has_stations(&self) -> bool {
        match self {
            DataSource::SeedLink(_) => false,
            DataSource::Fdsn(f) => f.station,
        }
    }

    /// Whether the source can serve archived waveforms.
    pub fn has_waveforms(&self) -> bool {
        match self {
            DataSource::SeedLink(_) => false,
            DataSource::Fdsn(f) => f.dataselect,
        }
    }

    /// Whether the source can serve an event catalog.
    pub fn has_events(&self) -> bool {
        match self {
            DataSource::SeedLink(_) => false,
            DataSource::Fdsn(f) => f.event,
        }
    }
}

/// Default SeedLink servers: the Taiwan live source on EarthScope's ring server
/// (IRIS's `rtserve.iris.washington.edu` no longer resolves).
pub fn default_seedlink_servers() -> Vec<SeedLinkServer> {
    vec![taiwan_seedlink()]
}

/// Default FDSN providers: EarthScope for stations and waveforms, USGS for events
/// (EarthScope no longer runs `fdsnws-event`).
pub fn default_fdsn_providers() -> Vec<FdsnProvider> {
    vec![
        FdsnProvider {
            name: "EarthScope".into(),
            base_url: qn_net::EARTHSCOPE_FDSN.into(),
            station: true,
            dataselect: true,
            event: false,
        },
        FdsnProvider {
            name: "USGS".into(),
            base_url: qn_net::USGS_FDSN.into(),
            station: false,
            dataselect: false,
            event: true,
        },
    ]
}

/// A geographic restriction for station and event queries.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum GeoRegion {
    /// A latitude/longitude box, degrees.
    Box {
        /// Southern edge.
        min_lat: f64,
        /// Northern edge.
        max_lat: f64,
        /// Western edge.
        min_lon: f64,
        /// Eastern edge.
        max_lon: f64,
    },
    /// A circle around a point.
    Circle {
        /// Centre latitude.
        lat: f64,
        /// Centre longitude.
        lon: f64,
        /// Radius, degrees of arc.
        max_radius_deg: f64,
    },
}

impl GeoRegion {
    /// Whether a point lies inside the region.
    pub fn contains(&self, lat: f64, lon: f64) -> bool {
        match *self {
            GeoRegion::Box {
                min_lat,
                max_lat,
                min_lon,
                max_lon,
            } => lat >= min_lat && lat <= max_lat && lon >= min_lon && lon <= max_lon,
            GeoRegion::Circle {
                lat: clat,
                lon: clon,
                max_radius_deg,
            } => qn_core::geo::distance_deg(clat, clon, lat, lon) <= max_radius_deg,
        }
    }
}

/// An FDSN-style station query. Code fields accept wildcards (`*`, `?`) and comma lists;
/// empty means "any".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StationQuery {
    /// Network code(s).
    pub network: String,
    /// Station code(s).
    pub station: String,
    /// Location code(s).
    pub location: String,
    /// Channel code(s).
    pub channel: String,
    /// Optional geographic restriction.
    pub region: Option<GeoRegion>,
    /// Only stations operating in this window.
    pub window: Option<TimeWindow>,
}

/// An FDSN-style event (catalog) query.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventQuery {
    /// Origin-time window.
    pub window: TimeWindow,
    /// Minimum magnitude.
    pub min_mag: Option<f64>,
    /// Maximum magnitude.
    pub max_mag: Option<f64>,
    /// Minimum depth, km.
    pub min_depth_km: Option<f64>,
    /// Maximum depth, km.
    pub max_depth_km: Option<f64>,
    /// Optional geographic restriction.
    pub region: Option<GeoRegion>,
    /// Maximum number of events.
    pub limit: Option<u32>,
}

impl EventQuery {
    /// Whether a catalog entry satisfies the query.
    pub fn matches(&self, e: &CatalogEntry) -> bool {
        if !self.window.contains(e.time) {
            return false;
        }
        let m = e.magnitude.unwrap_or(f64::NAN);
        // An unknown magnitude never satisfies a magnitude bound.
        if self.min_mag.is_some_and(|v| m.is_nan() || m < v)
            || self.max_mag.is_some_and(|v| m.is_nan() || m > v)
        {
            return false;
        }
        if self.min_depth_km.is_some_and(|v| e.depth_km < v)
            || self.max_depth_km.is_some_and(|v| e.depth_km > v)
        {
            return false;
        }
        self.region.is_none_or(|r| r.contains(e.lat, e.lon))
    }
}

/// Automatic picking method.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PickMethod {
    /// Classic STA/LTA trigger refined by AIC.
    StaLta,
    /// PhaseNet (ETHZ weights, 100 Hz). The default automatic picker.
    #[default]
    PhaseNet,
}

impl PickMethod {
    /// Both methods.
    pub const ALL: [PickMethod; 2] = [PickMethod::StaLta, PickMethod::PhaseNet];

    /// Display label (not translated: these are method names).
    pub fn label(self) -> &'static str {
        match self {
            PickMethod::StaLta => "STA/LTA + AIC",
            PickMethod::PhaseNet => "PhaseNet ETHZ",
        }
    }
}

/// Parameters for automatic picking.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PickParams {
    /// Short-term average window, s.
    pub sta_s: f64,
    /// Long-term average window, s.
    pub lta_s: f64,
    /// STA/LTA trigger ratio.
    pub trigger_ratio: f64,
    /// PhaseNet P probability threshold.
    pub p_threshold: f32,
    /// PhaseNet S probability threshold.
    pub s_threshold: f32,
}

impl Default for PickParams {
    fn default() -> Self {
        Self {
            sta_s: 0.5,
            lta_s: 10.0,
            trigger_ratio: 3.0,
            p_threshold: 0.3,
            s_threshold: 0.3,
        }
    }
}

/// Velocity model used for location and theoretical arrivals.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VelocityModelChoice {
    /// A built-in 1-D layered model by name (`taiwan_1d`, `taiwan_h14_1d`, `swarm_default`).
    OneD(String),
    /// The TW-PS-H14 3-D model.
    ThreeDH14,
}

impl Default for VelocityModelChoice {
    fn default() -> Self {
        VelocityModelChoice::OneD("taiwan_1d".into())
    }
}

impl VelocityModelChoice {
    /// Every built-in model.
    pub fn all() -> Vec<VelocityModelChoice> {
        vec![
            VelocityModelChoice::OneD("taiwan_1d".into()),
            VelocityModelChoice::OneD("taiwan_h14_1d".into()),
            VelocityModelChoice::OneD("swarm_default".into()),
            VelocityModelChoice::ThreeDH14,
        ]
    }

    /// Display label.
    pub fn label(&self) -> String {
        match self {
            VelocityModelChoice::OneD(name) => match name.as_str() {
                "taiwan_1d" => "Taiwan 1-D".into(),
                "taiwan_h14_1d" => "Taiwan H14 1-D".into(),
                "swarm_default" => "Swarm default".into(),
                other => format!("{other} (1-D)"),
            },
            VelocityModelChoice::ThreeDH14 => "TW-PS-H14 3-D".into(),
        }
    }
}

/// What a backend needs to recompute automatic picks for a rescan: the picker and the
/// data around the event.
#[derive(Clone, Debug, PartialEq)]
pub struct RescanInput {
    /// Picking method.
    pub method: PickMethod,
    /// Picking parameters.
    pub params: PickParams,
    /// Window to pick in.
    pub window: TimeWindow,
    /// Every component the UI holds over the window.
    pub traces: Vec<Trace>,
}

/// Options for a location run.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocateOptions {
    /// Velocity model.
    pub model: VelocityModelChoice,
    /// Apply station terms (corrections).
    pub station_terms: bool,
    /// Fix the depth at this value, km.
    pub fix_depth: Option<f64>,
    /// After locating, rescan the other stations for the phases the model predicts and
    /// relocate (gdms-eq's rescan-and-relocate).
    pub rescan: bool,
}

/// Display filter type.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FilterKind {
    /// No filtering.
    #[default]
    None,
    /// Band-pass between `low_hz` and `high_hz`.
    Bandpass,
    /// Low-pass below `high_hz`.
    Lowpass,
    /// High-pass above `low_hz`.
    Highpass,
}

impl FilterKind {
    /// All kinds.
    pub const ALL: [FilterKind; 4] = [
        FilterKind::None,
        FilterKind::Bandpass,
        FilterKind::Lowpass,
        FilterKind::Highpass,
    ];

    /// i18n key of the label.
    pub fn i18n_key(self) -> &'static str {
        match self {
            FilterKind::None => "filter.none",
            FilterKind::Bandpass => "filter.bandpass",
            FilterKind::Lowpass => "filter.lowpass",
            FilterKind::Highpass => "filter.highpass",
        }
    }
}

/// Display filter settings (Butterworth).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterSettings {
    /// Filter type.
    pub kind: FilterKind,
    /// Low corner, Hz.
    pub low_hz: f64,
    /// High corner, Hz.
    pub high_hz: f64,
    /// Order (poles).
    pub order: u8,
    /// Forward-backward (zero phase).
    pub zero_phase: bool,
    /// Remove the mean first.
    pub demean: bool,
}

impl Default for FilterSettings {
    fn default() -> Self {
        Self {
            kind: FilterKind::None,
            low_hz: 1.0,
            high_hz: 10.0,
            order: 4,
            zero_phase: false,
            demean: true,
        }
    }
}

impl FilterSettings {
    /// Whether the settings change the data at all.
    pub fn is_active(&self) -> bool {
        self.kind != FilterKind::None
    }

    /// Short description, e.g. `BP 1–10 Hz`.
    pub fn short_label(&self) -> String {
        match self.kind {
            FilterKind::None => "—".into(),
            FilterKind::Bandpass => format!("BP {}–{} Hz", self.low_hz, self.high_hz),
            FilterKind::Lowpass => format!("LP {} Hz", self.high_hz),
            FilterKind::Highpass => format!("HP {} Hz", self.low_hz),
        }
    }
}

/// Spectrogram parameters.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpectrogramParams {
    /// FFT window length, s.
    pub window_s: f64,
    /// Overlap fraction 0–1.
    pub overlap: f64,
    /// Lowest frequency shown, Hz.
    pub fmin: f64,
    /// Highest frequency shown, Hz.
    pub fmax: f64,
    /// Logarithmic frequency axis.
    pub log_freq: bool,
}

impl Default for SpectrogramParams {
    fn default() -> Self {
        Self {
            window_s: 2.56,
            overlap: 0.75,
            fmin: 0.5,
            fmax: 25.0,
            log_freq: false,
        }
    }
}

/// A computed spectrogram: power in dB on a regular time × frequency grid.
#[derive(Clone, Debug, PartialEq)]
pub struct SpectrogramGrid {
    /// Channel.
    pub nslc: Nslc,
    /// Centre time of the first column.
    pub t0: Epoch,
    /// Column spacing, s.
    pub dt: f64,
    /// First frequency, Hz.
    pub f0: f64,
    /// Frequency spacing, Hz.
    pub df: f64,
    /// Number of time columns.
    pub n_time: usize,
    /// Number of frequency rows.
    pub n_freq: usize,
    /// Row-major `[time][freq]` power, dB.
    pub db: Vec<f32>,
}

impl SpectrogramGrid {
    /// The value at time column `it`, frequency row `jf`.
    pub fn get(&self, it: usize, jf: usize) -> Option<f32> {
        if it < self.n_time && jf < self.n_freq {
            self.db.get(it * self.n_freq + jf).copied()
        } else {
            None
        }
    }

    /// Minimum and maximum dB (ignoring non-finite values).
    pub fn range(&self) -> Option<(f32, f32)> {
        self.db
            .iter()
            .filter(|v| v.is_finite())
            .fold(None, |acc, &v| match acc {
                None => Some((v, v)),
                Some((lo, hi)) => Some((lo.min(v), hi.max(v))),
            })
    }
}

/// Export file formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ExportFormat {
    /// HYPO71 phase cards.
    Hypo71Phase,
    /// The event as JSON.
    EventJson,
    /// Picks as CSV.
    PicksCsv,
    /// QuakeML 1.2.
    QuakeMl,
    /// The event's waveforms as miniSEED.
    MiniSeed,
}

/// Settings the real backend needs from the app's configuration (sent at start-up and
/// whenever they change).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BackendSettings {
    /// FDSN provider for station metadata and instrument responses.
    pub metadata_provider: Option<FdsnProvider>,
    /// A directory of SEED RESP files with instrument responses.
    pub resp_dir: Option<PathBuf>,
    /// Seconds of recent data to request from a SeedLink ring on connect.
    pub seedlink_rewind_s: f64,
}

/// Progress of the background 3-D travel-time table builds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableStatus {
    /// Stations asked for.
    pub requested: usize,
    /// Tables ready.
    pub ready: usize,
    /// Being built now.
    pub building: usize,
    /// Waiting.
    pub pending: usize,
    /// Failed.
    pub failed: usize,
}

impl TableStatus {
    /// Whether builds are still running or queued.
    pub fn busy(&self) -> bool {
        self.building + self.pending > 0
    }
}

/// Connection state of a source.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionStatus {
    /// Not connected.
    #[default]
    Disconnected,
    /// Connecting.
    Connecting,
    /// Connected and receiving.
    Connected,
    /// Failed with a message.
    Error(String),
}

impl ConnectionStatus {
    /// i18n key describing the status.
    pub fn i18n_key(&self) -> &'static str {
        match self {
            ConnectionStatus::Disconnected => "status.disconnected",
            ConnectionStatus::Connecting => "status.connecting",
            ConnectionStatus::Connected => "status.connected",
            ConnectionStatus::Error(_) => "status.error",
        }
    }
}

/// One event in a catalog listing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CatalogEntry {
    /// Provider's event id.
    pub id: String,
    /// Origin time.
    pub time: Epoch,
    /// Latitude, degrees.
    pub lat: f64,
    /// Longitude, degrees.
    pub lon: f64,
    /// Depth, km.
    pub depth_km: f64,
    /// Preferred magnitude.
    pub magnitude: Option<f64>,
    /// Magnitude type (e.g. `ML`, `Mw`).
    pub mag_type: Option<String>,
    /// Region / description.
    pub region: String,
    /// Which provider listed it.
    pub provider: String,
}

/// A predicted arrival time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TheoreticalArrival {
    /// Station.
    pub station: StationId,
    /// Phase.
    pub phase: Phase,
    /// Predicted time.
    pub time: Epoch,
}

/// Log severity.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum LogLevel {
    /// Diagnostics.
    Debug,
    /// Normal information.
    #[default]
    Info,
    /// Something to look at.
    Warn,
    /// Something failed.
    Error,
}

impl LogLevel {
    /// All levels, ascending.
    pub const ALL: [LogLevel; 4] = [
        LogLevel::Debug,
        LogLevel::Info,
        LogLevel::Warn,
        LogLevel::Error,
    ];

    /// i18n key of the label.
    pub fn i18n_key(self) -> &'static str {
        match self {
            LogLevel::Debug => "log.debug",
            LogLevel::Info => "log.info",
            LogLevel::Warn => "log.warn",
            LogLevel::Error => "log.error",
        }
    }
}

/// A request from the UI to the backend.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Connect to a real-time source and stream the given channels (fields may hold SeedLink
    /// wildcards `?`/`*`).
    Connect {
        /// The source.
        source: DataSource,
        /// Streams to subscribe to.
        streams: Vec<Nslc>,
    },
    /// Disconnect from a source.
    Disconnect {
        /// Source name.
        source_name: String,
    },
    /// Add streams to a live connection.
    Subscribe {
        /// Source name.
        source_name: String,
        /// Streams to add.
        streams: Vec<Nslc>,
    },
    /// Fetch station metadata.
    FetchStations {
        /// Request id.
        id: RequestId,
        /// Source.
        source: DataSource,
        /// Query.
        query: StationQuery,
    },
    /// Fetch archived waveforms.
    FetchWaveforms {
        /// Request id.
        id: RequestId,
        /// Source.
        source: DataSource,
        /// Channels.
        nslcs: Vec<Nslc>,
        /// Time window.
        window: TimeWindow,
    },
    /// Fetch an event catalog.
    FetchCatalog {
        /// Request id.
        id: RequestId,
        /// Source.
        source: DataSource,
        /// Query.
        query: EventQuery,
    },
    /// Pick phases automatically.
    AutoPick {
        /// Request id.
        id: RequestId,
        /// Method.
        method: PickMethod,
        /// Parameters.
        params: PickParams,
        /// Channels to pick on.
        channels: Vec<Nslc>,
        /// Time window to pick in.
        window: TimeWindow,
        /// The data: every component the UI holds for the channels' stations.
        traces: Vec<Trace>,
        /// Stations the UI knows for these channels. The pipeline learns any it does
        /// not already have, so association can use their coordinates.
        stations: Vec<Station>,
    },
    /// The whole automatic pipeline over a window: pick, associate, locate (with rescans)
    /// and measure magnitudes.
    AutoLocate {
        /// Request id.
        id: RequestId,
        /// Picking method.
        method: PickMethod,
        /// Picking parameters.
        params: PickParams,
        /// Location options.
        options: LocateOptions,
        /// Window.
        window: TimeWindow,
        /// The data.
        traces: Vec<Trace>,
    },
    /// Locate an event from its picks.
    Locate {
        /// Request id.
        id: RequestId,
        /// The event (picks).
        event: Event,
        /// Options.
        options: LocateOptions,
        /// With [`LocateOptions::rescan`]: the data and picker to recompute the automatic
        /// picks (and PhaseNet curves) the rescan works on when the backend has none for
        /// this event (e.g. after a restart).
        rescan: Option<RescanInput>,
        /// Associator's hypocentre, tried first. The locator ignores its time.
        start: Option<Hypocenter>,
    },
    /// Compute magnitudes for a located event.
    ComputeMagnitudes {
        /// Request id.
        id: RequestId,
        /// The event (with origin).
        event: Event,
        /// Magnitude types wanted.
        kinds: Vec<MagType>,
        /// Raw data around the event, every channel the UI holds.
        traces: Vec<Trace>,
        /// The velocity model the event was located with (measurement windows come from
        /// its predicted arrivals).
        model: VelocityModelChoice,
    },
    /// Build the 3-D travel-time tables of these stations now rather than on first use.
    /// Progress is reported on the request ([`Message::Progress`] with a fraction and
    /// [`Message::TableProgress`]) until every table is ready or failed.
    BuildTables {
        /// Request id.
        id: RequestId,
        /// Stations.
        stations: Vec<StationId>,
    },
    /// Predict P and S arrival times.
    TheoreticalArrivals {
        /// Request id.
        id: RequestId,
        /// Origin.
        origin: Origin,
        /// Stations.
        stations: Vec<StationId>,
        /// Velocity model.
        model: VelocityModelChoice,
    },
    /// Compute a spectrogram.
    ComputeSpectrogram {
        /// Request id.
        id: RequestId,
        /// Channel.
        nslc: Nslc,
        /// Window.
        window: TimeWindow,
        /// Parameters.
        params: SpectrogramParams,
        /// The channel's data over the window, as the UI holds it (backends that cannot
        /// regenerate data compute from these).
        traces: Vec<Trace>,
    },
    /// Filter traces for display.
    SetDisplayFilter {
        /// Request id.
        id: RequestId,
        /// Channels.
        nslcs: Vec<Nslc>,
        /// Window.
        window: TimeWindow,
        /// Filter.
        filter: FilterSettings,
        /// Keep filtering these channels' live packets (a live view); `false` stops any
        /// live filtering of them.
        live: bool,
        /// The channels' data over the window, as the UI holds it.
        traces: Vec<Trace>,
    },
    /// The data source the user selected; commands without a source of their own
    /// (picking, location, DSP, files) go to its backend.
    SetActiveSource {
        /// The source.
        source: DataSource,
    },
    /// Save an event as JSON.
    SaveEvent {
        /// Request id.
        id: RequestId,
        /// Target file.
        path: PathBuf,
        /// Event.
        event: Event,
    },
    /// Load an event from JSON.
    LoadEvent {
        /// Request id.
        id: RequestId,
        /// Source file.
        path: PathBuf,
    },
    /// Export an event.
    Export {
        /// Request id.
        id: RequestId,
        /// Target file.
        path: PathBuf,
        /// Format.
        format: ExportFormat,
        /// Event.
        event: Event,
        /// Waveforms (for [`ExportFormat::MiniSeed`]).
        traces: Vec<Trace>,
    },
    /// Backend settings from the app's configuration.
    Configure(BackendSettings),
    /// Stop all work and threads.
    Shutdown,
}

impl Command {
    /// The request id, for commands that have one.
    pub fn id(&self) -> Option<RequestId> {
        match self {
            Command::FetchStations { id, .. }
            | Command::FetchWaveforms { id, .. }
            | Command::FetchCatalog { id, .. }
            | Command::AutoPick { id, .. }
            | Command::AutoLocate { id, .. }
            | Command::Locate { id, .. }
            | Command::ComputeMagnitudes { id, .. }
            | Command::BuildTables { id, .. }
            | Command::TheoreticalArrivals { id, .. }
            | Command::ComputeSpectrogram { id, .. }
            | Command::SetDisplayFilter { id, .. }
            | Command::SaveEvent { id, .. }
            | Command::LoadEvent { id, .. }
            | Command::Export { id, .. } => Some(*id),
            Command::Connect { .. }
            | Command::Disconnect { .. }
            | Command::Subscribe { .. }
            | Command::SetActiveSource { .. }
            | Command::Configure(_)
            | Command::Shutdown => None,
        }
    }

    /// i18n key describing the command (for progress labels).
    pub fn i18n_key(&self) -> &'static str {
        match self {
            Command::Connect { .. } => "cmd.connect",
            Command::Disconnect { .. } => "cmd.disconnect",
            Command::Subscribe { .. } => "cmd.subscribe",
            Command::FetchStations { .. } => "cmd.fetch_stations",
            Command::FetchWaveforms { .. } => "cmd.fetch_waveforms",
            Command::FetchCatalog { .. } => "cmd.fetch_catalog",
            Command::AutoPick { .. } => "cmd.autopick",
            Command::AutoLocate { .. } => "cmd.auto_locate",
            Command::Locate { .. } => "cmd.locate",
            Command::ComputeMagnitudes { .. } => "cmd.magnitudes",
            Command::BuildTables { .. } => "cmd.build_tables",
            Command::TheoreticalArrivals { .. } => "cmd.theoretical",
            Command::ComputeSpectrogram { .. } => "cmd.spectrogram",
            Command::SetDisplayFilter { .. } => "cmd.filter",
            Command::SaveEvent { .. } => "cmd.save_event",
            Command::LoadEvent { .. } => "cmd.load_event",
            Command::Export { .. } => "cmd.export",
            Command::SetActiveSource { .. } => "cmd.set_source",
            Command::Configure(_) => "cmd.configure",
            Command::Shutdown => "cmd.shutdown",
        }
    }
}

/// What associating an auto-pick decided. The UI keeps `picks` from the reply and,
/// when `start` is set, uses that hypocentre as the next location's start.
#[derive(Clone, Debug, PartialEq)]
pub struct PickAssociation {
    /// Automatic picks that were not part of the kept event.
    pub rejected: usize,
    /// Events the associator returned. The reply keeps the best one's picks.
    pub events: usize,
    /// Grid hypocentre of the kept event.
    pub start: Option<Hypocenter>,
}

/// A notification from the backend to the UI.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    /// Connection state of a source changed.
    Connection {
        /// Source name.
        source_name: String,
        /// New status.
        status: ConnectionStatus,
    },
    /// Station metadata.
    Stations {
        /// Request id, if this answers a request.
        id: Option<RequestId>,
        /// Source name.
        source_name: String,
        /// Stations.
        stations: Vec<Station>,
    },
    /// Waveform data: live packets (`live`, id `None`) or fetched data.
    Traces {
        /// Request id, if fetched.
        id: Option<RequestId>,
        /// Real-time packets.
        live: bool,
        /// Data.
        traces: Vec<Trace>,
    },
    /// Display-filtered traces of a window (replace the channels' filtered data).
    FilteredTraces {
        /// Request id.
        id: RequestId,
        /// Filter applied.
        filter: FilterSettings,
        /// Filtered data.
        traces: Vec<Trace>,
    },
    /// Live packets passed through a running display filter (append to the channels'
    /// filtered data when it was made with the same filter).
    FilteredLive {
        /// Filter applied.
        filter: FilterSettings,
        /// Filtered packets.
        traces: Vec<Trace>,
    },
    /// Events found by the automatic pipeline (best first).
    AutoEvents {
        /// Request id.
        id: RequestId,
        /// The events, with picks, origins and magnitudes.
        events: Vec<Event>,
    },
    /// Progress of the background 3-D travel-time table builds.
    TableProgress(TableStatus),
    /// Link statistics of a real-time source.
    StreamStats {
        /// Source name.
        source_name: String,
        /// Statistics.
        stats: LinkStats,
    },
    /// Automatic picks (replace previous automatic picks).
    Picks {
        /// Request id.
        id: RequestId,
        /// Picks kept. Empty when an auto-pick associated no event.
        picks: Vec<Pick>,
        /// Set when this reply is an auto-pick that was associated. `None` for a rescan,
        /// which only replaces the automatic picks.
        association: Option<PickAssociation>,
    },
    /// A location result.
    Origin {
        /// Request id.
        id: RequestId,
        /// Origin.
        origin: Origin,
    },
    /// Magnitude results.
    Magnitudes {
        /// Request id.
        id: RequestId,
        /// Magnitudes.
        magnitudes: Vec<Magnitude>,
    },
    /// Predicted arrivals.
    TheoreticalArrivals {
        /// Request id, if this answers a request.
        id: Option<RequestId>,
        /// Arrivals.
        arrivals: Vec<TheoreticalArrival>,
    },
    /// A spectrogram.
    Spectrogram {
        /// Request id.
        id: RequestId,
        /// Grid.
        grid: SpectrogramGrid,
    },
    /// An event catalog.
    Catalog {
        /// Request id.
        id: RequestId,
        /// Entries.
        entries: Vec<CatalogEntry>,
    },
    /// An event was loaded from a file.
    EventLoaded {
        /// Request id.
        id: RequestId,
        /// File.
        path: PathBuf,
        /// Event.
        event: Event,
    },
    /// A save or export finished.
    Saved {
        /// Request id.
        id: RequestId,
        /// File written.
        path: PathBuf,
    },
    /// Progress of a request (`fraction` `None` = indeterminate).
    Progress {
        /// Request id.
        id: RequestId,
        /// What is happening.
        label: String,
        /// 0–1, if known.
        fraction: Option<f32>,
    },
    /// A request finished (clears its progress).
    Done {
        /// Request id.
        id: RequestId,
    },
    /// A log line.
    Log {
        /// Severity.
        level: LogLevel,
        /// Text.
        text: String,
    },
    /// An error, possibly tied to a request.
    Error {
        /// Request id, if any.
        id: Option<RequestId>,
        /// Text.
        text: String,
    },
}

/// Statistics of a real-time link, measured where packets arrive (before the UI).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LinkStats {
    /// Packets received since connecting.
    pub packets: u64,
    /// Packets per second over the last few seconds.
    pub packets_per_s: f64,
    /// Median of `arrival − last sample time` over recent packets, s.
    pub latency_median_s: f64,
    /// Largest such latency over recent packets, s.
    pub latency_max_s: f64,
    /// Packets dropped because the UI fell behind.
    pub dropped: u64,
}

/// Called by a backend thread whenever new messages are queued (the runtime maps it to an
/// event-loop user event so the UI repaints without polling).
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// The interface between the UI and whatever does the work.
pub trait Backend: Send {
    /// Queues a command; never blocks.
    fn send(&self, cmd: Command);
    /// Takes every message queued since the last call; never blocks.
    fn poll(&self) -> Vec<Message>;
    /// Installs a waker called whenever messages are queued.
    fn set_waker(&self, _waker: Waker) {}
    /// Whether live display filtering continues on its own after a `SetDisplayFilter` with
    /// `live` (otherwise the UI re-requests filtered data periodically).
    fn live_filtering(&self) -> bool {
        false
    }
}

/// A backend that records commands and hands back messages queued by the owner.
/// Compiled only for this crate's unit tests; UI integration tests keep their own copy
/// under `tests/` so the shipped binary has no scripted source.
#[cfg(test)]
#[derive(Clone, Default)]
pub struct NullBackend {
    sent: Arc<Mutex<Vec<Command>>>,
    queued: Arc<Mutex<Vec<Message>>>,
}

#[cfg(test)]
impl NullBackend {
    /// A new, empty backend.
    pub fn new() -> Self {
        Self::default()
    }

    /// Commands sent so far (cloned).
    pub fn sent(&self) -> Vec<Command> {
        self.sent.lock().clone()
    }

    /// Removes and returns the commands sent so far.
    pub fn take_sent(&self) -> Vec<Command> {
        std::mem::take(&mut *self.sent.lock())
    }

    /// Queues a message for the next [`Backend::poll`].
    pub fn push(&self, msg: Message) {
        self.queued.lock().push(msg);
    }
}

#[cfg(test)]
impl Backend for NullBackend {
    fn send(&self, cmd: Command) {
        self.sent.lock().push(cmd);
    }

    fn poll(&self) -> Vec<Message> {
        std::mem::take(&mut *self.queued.lock())
    }
}

/// Matches a code against a pattern with `*` (any run) and `?` (any one character)
/// wildcards; an empty pattern matches anything. Comma-separated alternatives are allowed.
/// Matching is ASCII case-insensitive.
pub fn wildcard_match(pattern: &str, code: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return true;
    }
    pattern.split(',').any(|alt| {
        let alt = alt.trim();
        // SeedLink uses "--" for the empty location code.
        let alt = if alt == "--" { "" } else { alt };
        glob(alt.as_bytes(), code.as_bytes())
    })
}

fn glob(p: &[u8], s: &[u8]) -> bool {
    // Iterative matcher with single-star backtracking.
    let (mut pi, mut si) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while si < s.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi].eq_ignore_ascii_case(&s[si])) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, si));
            pi += 1;
        } else if let Some((sp, ss)) = star {
            pi = sp + 1;
            si = ss + 1;
            star = Some((sp, ss + 1));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// BH channels from the recorded EarthScope station text (`tests/fixtures/station.txt`).
#[cfg(test)]
pub fn fixture_bh_stations() -> Vec<Station> {
    let text = include_str!("../../tests/fixtures/station.txt");
    let mut stations = qn_net::parse_station_text(text).expect("station.txt");
    for s in &mut stations {
        s.channels
            .retain(|c| c.cha.len() == 3 && c.cha.starts_with("BH"));
    }
    stations.retain(|s| !s.channels.is_empty());
    stations
}

/// Whether `nslc` matches a stream selector whose fields may hold wildcards.
pub fn nslc_matches(selector: &Nslc, nslc: &Nslc) -> bool {
    wildcard_match(&selector.net, &nslc.net)
        && wildcard_match(&selector.sta, &nslc.sta)
        && (selector.loc.is_empty() || wildcard_match(&selector.loc, &nslc.loc))
        && wildcard_match(&selector.cha, &nslc.cha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_window_basics() {
        let w = TimeWindow::new(10.0, 5.0);
        assert_eq!(w.start, 5.0);
        assert_eq!(w.duration(), 5.0);
        assert!(w.contains(5.0) && w.contains(10.0) && !w.contains(10.1));
        assert!(w.overlaps(&TimeWindow::new(9.0, 20.0)));
        assert!(!w.overlaps(&TimeWindow::new(11.0, 20.0)));
        assert_eq!(
            TimeWindow::ending_at(100.0, 30.0),
            TimeWindow::new(70.0, 100.0)
        );
        assert_eq!(w.centre(), 7.5);
        assert_eq!(w.not_after(20.0), w);
        assert_eq!(w.not_after(8.0), TimeWindow::new(3.0, 8.0));
        assert_eq!(w.not_after(f64::NAN), w);
    }

    #[test]
    fn wildcards() {
        assert!(wildcard_match("", "ANY"));
        assert!(wildcard_match("*", "ANY"));
        assert!(wildcard_match("HH?", "HHZ"));
        assert!(!wildcard_match("HH?", "HHZ1"));
        assert!(wildcard_match("H*", "HHZ"));
        assert!(wildcard_match("*Z", "HHZ"));
        assert!(!wildcard_match("*Z", "HHN"));
        assert!(wildcard_match("BH?,HH?", "HHE"));
        assert!(wildcard_match("hhz", "HHZ"));
        assert!(wildcard_match("--", ""));
        assert!(wildcard_match("a*b*c", "aXXbYYc"));
        assert!(!wildcard_match("a*b*c", "aXXbYY"));
    }

    #[test]
    fn nslc_selector_matching() {
        let sel = Nslc::new("TW", "*", "", "HH?");
        assert!(nslc_matches(&sel, &Nslc::new("TW", "NACB", "", "HHZ")));
        assert!(nslc_matches(&sel, &Nslc::new("TW", "NACB", "00", "HHZ")));
        assert!(!nslc_matches(&sel, &Nslc::new("TW", "NACB", "", "BHZ")));
        assert!(!nslc_matches(&sel, &Nslc::new("IU", "TATO", "", "HHZ")));
    }

    #[test]
    fn recorded_taiwan_fixtures_match_the_archive() {
        let stations = fixture_bh_stations();
        let nacb = stations
            .iter()
            .find(|s| s.id.net == "TW" && s.id.sta == "NACB")
            .unwrap();
        assert!((nacb.lat - 24.1738).abs() < 1e-3);
        assert!(
            nacb.channels
                .iter()
                .any(|c| { c.cha == "BHZ" && c.loc.is_empty() && (c.rate - 20.0).abs() < 1e-6 })
        );
        let tato = stations
            .iter()
            .find(|s| s.id.net == "IU" && s.id.sta == "TATO")
            .unwrap();
        assert!(
            tato.channels
                .iter()
                .any(|c| { c.cha == "BHZ" && c.loc == "00" && (c.rate - 40.0).abs() < 1e-6 })
        );
        let events =
            qn_net::parse_event_text(include_str!("../../tests/fixtures/usgs_events.txt")).unwrap();
        assert!(events.len() >= 3);
        assert!(events.iter().all(|e| {
            (21.0..=26.5).contains(&e.lat)
                && (119.0..=123.0).contains(&e.lon)
                && e.magnitude.unwrap_or(0.0) >= 3.0
        }));
        let traces =
            qn_mseed::read_traces(include_bytes!("../../tests/fixtures/taiwan.mseed")).unwrap();
        assert!(traces.iter().any(|t| {
            t.nslc == Nslc::new("TW", "NACB", "", "BHZ") && (t.rate - 20.0).abs() < 1e-3
        }));
        assert!(traces.iter().any(|t| {
            t.nslc == Nslc::new("IU", "TATO", "00", "BHZ") && (t.rate - 40.0).abs() < 1e-3
        }));
    }

    #[test]
    fn data_source_names_and_capabilities() {
        let sl = DataSource::SeedLink(default_seedlink_servers()[0].clone());
        assert_eq!(sl.name(), TAIWAN_SOURCE_NAME);
        assert!(sl.is_realtime() && !sl.has_stations());
        let usgs = DataSource::Fdsn(default_fdsn_providers()[1].clone());
        assert!(usgs.has_events() && !usgs.has_waveforms());
        assert!(sl.label().contains("18000"));
        assert_eq!(sl.key(), format!("seedlink:{TAIWAN_SOURCE_NAME}"));
        assert_eq!(default_seedlink_servers().len(), 1);
        assert_eq!(default_fdsn_providers().len(), 2);
        let fallback = taiwan_fallback_streams();
        assert!(
            fallback
                .iter()
                .any(|n| n == &Nslc::new("TW", "NACB", "", "BHZ"))
        );
        assert!(
            fallback
                .iter()
                .any(|n| n == &Nslc::new("IU", "TATO", "00", "BHZ"))
        );
        assert!(fallback.iter().all(|n| n.loc != "10"));
        assert!(
            fallback
                .iter()
                .all(|n| !(n.net == "IU" && n.sta == "TATO" && n.loc.is_empty()))
        );
        assert_eq!(fallback.len(), 7 * 3 + 3);
        assert!(is_taiwan_live_stream(&Nslc::new("TW", "TATO", "", "BHE")));
        assert!(is_taiwan_live_stream(&Nslc::new("IU", "TATO", "00", "BHZ")));
        assert!(!is_taiwan_live_stream(&Nslc::new(
            "IU", "TATO", "10", "BHZ"
        )));
        assert!(!is_taiwan_live_stream(&Nslc::new(
            "IU", "ANMO", "00", "BHZ"
        )));
        assert!(!is_taiwan_live_stream(&Nslc::new("TW", "NACB", "", "HHZ")));
        assert!(is_taiwan_seedlink(&DataSource::SeedLink(taiwan_seedlink())));
    }

    #[test]
    fn region_contains() {
        let b = GeoRegion::Box {
            min_lat: 21.0,
            max_lat: 26.0,
            min_lon: 119.0,
            max_lon: 123.0,
        };
        assert!(b.contains(23.5, 121.0));
        assert!(!b.contains(30.0, 121.0));
        let c = GeoRegion::Circle {
            lat: 23.5,
            lon: 121.0,
            max_radius_deg: 1.0,
        };
        assert!(c.contains(24.0, 121.0));
        assert!(!c.contains(25.0, 121.0));
    }

    #[test]
    fn event_query_filters() {
        let e = CatalogEntry {
            id: "x".into(),
            time: 100.0,
            lat: 23.5,
            lon: 121.0,
            depth_km: 10.0,
            magnitude: Some(4.0),
            mag_type: Some("ML".into()),
            region: String::new(),
            provider: "Demo".into(),
        };
        let mut q = EventQuery {
            window: TimeWindow::new(0.0, 200.0),
            min_mag: Some(3.0),
            max_mag: None,
            min_depth_km: None,
            max_depth_km: Some(20.0),
            region: None,
            limit: None,
        };
        assert!(q.matches(&e));
        q.min_mag = Some(4.5);
        assert!(!q.matches(&e));
        q.min_mag = None;
        q.max_depth_km = Some(5.0);
        assert!(!q.matches(&e));
        q.max_depth_km = None;
        q.window = TimeWindow::new(150.0, 200.0);
        assert!(!q.matches(&e));
    }

    #[test]
    fn spectrogram_grid_access() {
        let g = SpectrogramGrid {
            nslc: Nslc::default(),
            t0: 0.0,
            dt: 1.0,
            f0: 0.0,
            df: 1.0,
            n_time: 2,
            n_freq: 3,
            db: vec![0.0, 1.0, 2.0, 3.0, 4.0, f32::NAN],
        };
        assert_eq!(g.get(1, 1), Some(4.0));
        assert_eq!(g.get(2, 0), None);
        assert_eq!(g.range(), Some((0.0, 4.0)));
    }

    #[test]
    fn null_backend_records_and_replays() {
        let b = NullBackend::new();
        b.send(Command::Shutdown);
        b.push(Message::Done { id: 7 });
        assert_eq!(b.sent(), vec![Command::Shutdown]);
        assert_eq!(b.poll(), vec![Message::Done { id: 7 }]);
        assert!(b.poll().is_empty());
        assert_eq!(b.take_sent().len(), 1);
        assert!(b.sent().is_empty());
    }

    #[test]
    fn command_ids_and_keys() {
        let c = Command::LoadEvent {
            id: 3,
            path: PathBuf::from("x.json"),
        };
        assert_eq!(c.id(), Some(3));
        assert_eq!(c.i18n_key(), "cmd.load_event");
        assert_eq!(Command::Shutdown.id(), None);
    }

    #[test]
    fn velocity_models_listed() {
        let all = VelocityModelChoice::all();
        assert_eq!(all.len(), 4);
        assert_eq!(all[3].label(), "TW-PS-H14 3-D");
        assert_eq!(VelocityModelChoice::default().label(), "Taiwan 1-D");
    }

    #[test]
    fn filter_labels() {
        let mut f = FilterSettings::default();
        assert!(!f.is_active());
        f.kind = FilterKind::Bandpass;
        assert_eq!(f.short_label(), "BP 1–10 Hz");
    }
}
