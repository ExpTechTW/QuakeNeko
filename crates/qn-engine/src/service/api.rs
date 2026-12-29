//! The engine's public API types: config, commands, events and views.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use qn_core::{Epoch, Nslc, Phase, Polarity, Station};
use qn_magnitude::wphase::WphaseConfig;
use qn_velocity::BuildParams;
use serde::{Deserialize, Serialize};

use crate::event::{EventView, MessageView};
use crate::helicorder::HelicorderSpec;
use crate::history::{HistoryFallbackSource, HistoryReport};
use crate::monitor::{
    AutoEventItem, MonitorCirclesView, MonitorPickItem, MonitorScanView, MonitorSettings,
    MonitorView,
};
use crate::saved::{ExportFormat, SavedEventsView};
use crate::shared::SharedState;
use crate::sources::{DataSourceConfig, SourceStatusView};
use crate::store::{FetchLimits, VisibleWindow};
use crate::tsunami::TsunamiView;
use crate::viewport::ViewportSpec;

use super::DEFAULT_TICK;
use super::history_probe::HistoryFetchTarget;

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
    /// Minimum data-clock gap between [`EngineEvent::Problem`] emissions.
    pub problem_interval: Duration,
    /// Directory embedded velocity files are extracted under. `None` uses the temp directory.
    pub data_dir: Option<PathBuf>,
    /// Earthquake-catalogue base URL. `None` is the USGS FDSN service.
    pub catalog_url: Option<String>,
    /// The FDSN base URL whose Syngine serves the W phase's Green's
    /// functions (`<base>/irisws/syngine/1/query`). `None` is EarthScope's
    /// (IRIS Syngine). Tests point it at a loopback service, or at a closed
    /// port for no network.
    pub syngine_url: Option<String>,
    /// How a review desk's magnitude job inverts the W phase for Mww
    /// (`service::wphase_job`): the product's defaults (`prem_a_10s`, 1 s,
    /// 2400 s, four fetch threads). Tests use the committed Green's-function
    /// fixture's interval and length.
    #[doc(hidden)]
    pub wphase: WphaseConfig,
    /// The event folder saved events go to. Created on the first save.
    /// `None` refuses saving and lists no saved events.
    pub events_dir: Option<PathBuf>,
    /// Offline file mode (MiniSEED analysis window): skips catalogue polling,
    /// auto-monitor startup, and sample eviction.
    pub offline: bool,
    /// Automatically build and cache 3-D travel-time tables in the background
    /// once station coordinates arrive. Off by default in unit tests.
    pub auto_build_tables3d: bool,
    /// Download what the tsunami simulations need and this machine lacks: the
    /// data files, and finer depths for a run. Off by default, so that no test
    /// reaches the network; a run then takes the depths that are there.
    pub tsunami_downloads: bool,
    /// How 3-D travel-time tables are built: TW-PS-H14's default domain in
    /// the product. Tests set a small domain so a build takes a moment.
    #[doc(hidden)]
    pub table_params: BuildParams,
    /// How long an analysis job waits before its work. Zero in the product.
    /// Tests set it so they can see progress, refuse edits, and cancel.
    #[doc(hidden)]
    pub job_delay: Duration,
    /// How long auto-pick pauses after each read position it reports. Zero in
    /// the product. Tests set it so the read heads move slowly enough to
    /// watch and a cancel lands while stations are still being read.
    #[doc(hidden)]
    pub step_delay: Duration,
    /// How long a review desk's current event keeps the inputs of its
    /// magnitudes (its origin and picks, the responses and data of its
    /// scope) unchanged before they are measured again by themselves
    /// (`service::magnitude_due`), so a burst of changes (undo pressed
    /// several times, a folder of response files) measures once. 1 s in the
    /// product; tests set zero.
    pub magnitude_settle: Duration,
    /// [`Self::magnitude_settle`] while the origin is stale and the picks
    /// allow a location: the desk relocates by itself 5 s after the last
    /// pick edit (`LOCATE_SETTLE_MS` in `src/event/autoLocate.ts`), and that
    /// location measures the magnitudes (it would supersede a run started
    /// before it), so they wait past it. 7 s in the product.
    pub magnitude_relocate_settle: Duration,
    /// The process's one store, settings and clock (docs/STATE.md, "Shared state"). The
    /// desktop shell gives every engine the same one. `None` in engine tests
    /// that do not need it.
    pub shared: Option<Arc<SharedState>>,
    /// Run the startup steps once, when the engine starts, from the values
    /// in `shared`'s settings store (docs/STATE.md, "Startup"):
    /// - the pins step: the stored `subscriptions.pinned` join the running
    ///   subscriptions;
    /// - the source startup: connect the configured startup sources (enabled
    ///   and `auto_connect`) and record them as applied;
    /// - the monitor startup: configure the monitor with the stored settings
    ///   and start it when `autostart` is set.
    ///
    /// `false` (the default) never runs them; neither does an offline engine
    /// or one without `shared`.
    pub startup_steps: bool,
    /// Replaces `https://discord.com` (or the other Discord host) of every
    /// webhook URL the Discord notifications post to. `None` in the
    /// product; tests point it at a loopback mock and never reach Discord.
    #[doc(hidden)]
    pub discord_api_base: Option<String>,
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
            problem_interval: Duration::from_secs(1),
            data_dir: None,
            catalog_url: None,
            syngine_url: None,
            wphase: WphaseConfig::default(),
            events_dir: None,
            offline: false,
            auto_build_tables3d: false,
            tsunami_downloads: false,
            table_params: BuildParams::default(),
            job_delay: Duration::ZERO,
            step_delay: Duration::ZERO,
            magnitude_settle: Duration::from_secs(1),
            magnitude_relocate_settle: Duration::from_secs(7),
            shared: None,
            startup_steps: false,
            discord_api_base: None,
        }
    }
}

/// What the app asks the engine to do.
#[derive(Clone, Debug, PartialEq)]
pub enum EngineCommand {
    /// Connect exactly these data sources, concurrently (SeedLink, FDSN,
    /// Winston, Earthworm), in place of the running set. The desktop app's
    /// live engine connects the configured sources itself; the headless
    /// check modes and the tests send this one.
    ConnectSources(Vec<DataSourceConfig>),
    /// Reconnect one or more data sources concurrently, bypassing any cached
    /// SeedLink `INFO STREAMS` catalog so newly added or renamed streams are
    /// discovered immediately.
    ReconnectSources(Vec<DataSourceConfig>),
    /// Force-refresh FDSN station metadata and archive fetch ledgers for a
    /// single active source (by source `id`), clearing its ETag cache without
    /// disconnecting any SeedLink streams.
    RefreshSourceFdsn(String),
    /// Re-apply baseline coordinates and names once the local global station
    /// catalogue finishes loading. The desktop shell sends it to every engine
    /// (docs/STATE.md, "Station metadata"): a streaming engine rebuilds its stations, one
    /// showing loaded files or a history window fills its dataset's stations.
    ApplyGlobalCatalog,
    Disconnect,
    /// Connect every enabled source of the settings store (`shared`), with a
    /// fresh `INFO STREAMS`, and record them as applied, so `needs_apply`
    /// clears (the "Apply" of Settings → Sources, docs/STATE.md, "Connecting sources").
    ApplySources,
    /// Add one configured, enabled source to the running set. A source that
    /// was applied connects as applied; one added since, as configured. The
    /// settings do not change.
    ConnectSource {
        id: String,
    },
    /// Drop one source from the running set. Its status stays listed, with
    /// phase `disconnected`. The settings do not change.
    DisconnectSource {
        id: String,
    },
    /// Add every configured, enabled source that is not running, as
    /// [`EngineCommand::ConnectSource`] does.
    ConnectAllSources,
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
        channels: Vec<Nslc>,
        t0: Epoch,
        t1: Epoch,
    },
    Locate {
        model: String,
        station_terms: bool,
    },
    /// 加入全球測站: ask the session's FDSN station service for the open
    /// global broadband stations 2°–100° from the current origin
    /// ([`crate::global_stations`]), add at most 30 of them for azimuthal
    /// coverage to the scope (fetching their records and responses in a
    /// review desk; a streaming engine's store loads them), then compute
    /// the magnitudes. Refused with a message without an origin, without an
    /// FDSN service, while a job runs, or when every station found is in
    /// the scope already. No picking and no relocation.
    AddGlobalStations,
    /// Stop the running auto-pick, locate, or magnitude job, or a pick that is
    /// still waiting for waveforms. Picks and the origin are left as they are,
    /// and magnitudes that were due wait for the next change of their inputs.
    CancelJob,
    /// Queue 3-D travel-time tables for the event's stations. Locate uses the 1-D fallback until they exist.
    BuildTables3d,
    /// Fetch the earthquake catalogue now. Ignored while a fetch is already running.
    RefreshCatalog,
    /// Write the current event into the event folder as JSON, named
    /// `YYYYMMDDTHHMMSSZ_<id>.json` from the origin time, else the first pick,
    /// else now. A saved event overwrites its own file. Clears `dirty`.
    SaveEvent,
    /// Save the events `ids` of the workspace like [`Self::SaveEvent`],
    /// also while a job runs. The current event stays the current one.
    SaveEvents {
        ids: Vec<String>,
    },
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
    /// live engine takes it from its monitor; a manual engine
    /// ([`EngineConfig::offline`]) reads the file the live engine wrote under
    /// `<events_dir>/auto` (then `auto/replay`), so the review desk starts
    /// from the automatic result. The scope is every streamed component of
    /// its stations over `origin − 30 s .. origin + 150 s`. An unknown id, or
    /// a file that cannot be read, says so in the message and changes
    /// nothing else.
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
    /// Station metadata comes from the file headers, the shared station
    /// registry, the global catalogue and the bundled GDMS list.
    LoadMseed {
        paths: Vec<PathBuf>,
        append: bool,
    },
    /// Fetch historical 3-C waveforms from one or more FDSN / Winston /
    /// Earthworm sources for `[t0, t1]` (up to 6 hours) in History mode.
    /// The desktop app builds it from source ids with
    /// [`crate::plan_history_fetch`] and [`crate::HistoryPlan::command`].
    FetchHistory {
        t0: Epoch,
        t1: Epoch,
        /// One per archive, each with the channels asked of it. Refused
        /// when none has channels.
        targets: Vec<HistoryFetchTarget>,
        /// Other enabled FDSN sources, in configured order, tried for
        /// stations their chosen source gave no samples.
        fallback_sources: Vec<HistoryFallbackSource>,
    },
    /// Fill the stations from the response store again after epochs were
    /// imported, downloaded, deleted or cleared: what the store filled
    /// before is taken out first, so a deleted or replaced epoch leaves
    /// (docs/STATE.md, "Responses"). A review desk then measures the current event's
    /// magnitudes again when it has an origin (`service::magnitude_due`).
    /// The desktop shell sends it to every engine on each change of the
    /// store's `response_epochs` table, temporary epochs included.
    RefreshResponses {
        /// Kept for the command's shape; the engine always takes out what
        /// the store filled.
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
    /// On `ready`: the fetch filled the gaps of the data held (files or
    /// earlier fetches its window overlaps or touches) instead of
    /// replacing it.
    pub merged: bool,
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
    /// Seams where samples are missing ([`qn_core::TraceBuffer::gaps`]): a
    /// clock tear splits segments but is not a gap.
    pub gaps: usize,
    pub samples: usize,
    pub inspect_t0: Option<f64>,
    pub inspect_t1: Option<f64>,
}

/// Detailed instrument response metadata for one channel at the inspected timestamp.
#[derive(Clone, Debug, Default, Serialize)]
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
    /// `matched_db` from a temporary epoch: kept until QuakeNeko quits,
    /// never written to the response library.
    pub temporary: bool,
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

/// What the engine tells the app.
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
    /// How far the newest intensity map request has got: `done` of `total`
    /// stations read. A superseded request stops sending these.
    IntensityProgress {
        id: u64,
        done: usize,
        total: usize,
    },
    /// Every tsunami simulation and the state of their data, on each change.
    Tsunami(TsunamiView),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_latency_uses_the_middle_of_the_sorted_delays() {
        assert_eq!(median_latency(&[]), None);
        assert_eq!(median_latency(&[f64::NAN, f64::INFINITY]), None);
        let odd = median_latency(&[3.0, 1.0, 2.0]).unwrap();
        assert!((odd - 2.0).abs() < 1e-9);
        let even = median_latency(&[4.0, 1.0, 3.0, 2.0]).unwrap();
        assert!((even - 2.5).abs() < 1e-9);
    }
}
