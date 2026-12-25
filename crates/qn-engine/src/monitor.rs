//! The unattended auto monitor (docs/DESIGN.md, "Auto monitor").
//!
//! The engine actor owns one [`MonitorRuntime`]. It drives
//! [`qn_pipeline::realtime::Monitor`]: every `step_s` on the engine clock it
//! hands the live store's data for the monitor channels to one cycle on the
//! monitor worker thread ([`monitor_worker`]), one cycle at a time. The
//! cycle takes the `Monitor` with it and brings it back, so a cycle that
//! overruns simply delays the next one. Every event change is written to
//! `<event folder>/auto/` and read back at startup; a manual engine, which
//! runs no monitor, opens one from there ([`find_auto_event`]).
//!
//! The live monitor's clock is the engine clock (wall time), not the data's.
//! The source runs behind it: EarthScope's relay of TW BH data ends about
//! 60 s (records arrive per component, up to about 90 s) before now. So a
//! station counts as live while its components have data within the
//! store's live grace (`FetchLimits::live_grace_secs`, 180 s), and an event
//! closes (final or withdrawn) `window_s` after its origin on the wall
//! clock, which is about `window_s` − 60…90 s of data after it: 210–240 s
//! with the default 300 s window, enough for P and S across Taiwan and its
//! offshore events. A source much further behind shortens that.
//!
//! A replay runs a second `Monitor` over archived data held in a buffer of
//! its own, on a replay clock that advances `step_s` every `step_s / speed`
//! wall seconds (an overrunning cycle holds the clock back), and writes
//! under `auto/replay/`. The live store, the current event and the viewports
//! are never touched by either.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{Local, NaiveDateTime, TimeZone};
use crossbeam_channel::{Receiver, Sender};
use qn_core::{
    DepthSource, Epoch, Event, MagType, Nslc, PickSource, Station, StationId, Trace, TraceBuffer,
};
use qn_dsp::{Band, SosFilter, butter};
use qn_magnitude::MagnitudeConfig;
use qn_net::{DataRequest, FdsnClient};
use qn_picker::{PhaseNet, PhaseNetConfig};
use qn_pipeline::autopick::{AutoPickConfig, PickControl};
use qn_pipeline::models::ResolvedModel;
use qn_pipeline::realtime::{
    AutoEvent, EventChange, EventStatus, Monitor, MonitorConfig, StepReport, TeleDetection,
    auto_event_xml, parse_auto_event_xml,
};
use qn_pipeline::stations::StationIndex;
use serde::{Deserialize, Serialize};

use crate::event::{ProgressRow, RowState, finite};
use crate::history::{dataselect_split, matches_request};

/// Fewer live monitor stations than this is `no_data`.
pub const MONITOR_MIN_STATIONS: usize = 4;
/// Minimum interval between consecutive live auto-locate cycles when woken
/// early by the streaming STA/LTA detector, s.
const MONITOR_MIN_INTERVAL_S: f64 = 5.0;
/// Automatic events read back and listed: the last 7 days.
const AUTO_EVENTS_KEEP_S: f64 = 7.0 * 86_400.0;
/// `picks_10m` counts pool picks this recent, s.
const PICKS_RECENT_S: f64 = 600.0;
/// Each cycle gets `window_s + PICK_LEAD_S + DATA_MARGIN_S` of data.
const PICK_LEAD_S: f64 = 30.0;
/// Extra data before the window, so the picker's lead stays inside it when
/// the live data lag behind the clock.
const DATA_MARGIN_S: f64 = 30.0;
/// The `monitor` notice is sent at most this often.
pub(crate) const VIEW_INTERVAL: Duration = Duration::from_secs(1);
/// Replay / startup backfill data start at up to 90 channels per request
/// (1 HTTP round-trip on standard FDSN servers); if a relay enforces a record
/// cap and rejects with HTTP 413, [`fetch_chunk_adaptive`] automatically splits
/// the chunk in half until every sub-request succeeds.
const REPLAY_CHUNK: usize = 90;
/// The longest replay window, s.
const REPLAY_MAX_S: f64 = 6.0 * 3600.0;
/// A replay stops at the latest this many steps after `t1 + window_s`.
const REPLAY_TAIL_STEPS: f64 = 4.0;

const fn default_true() -> bool {
    true
}

/// The monitor's settings, as the page sends them in `monitor_configure`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MonitorSettings {
    /// Seconds between periodic cycles (and how far completion defers the
    /// next periodic cycle). STA/LTA triggers may wake a cycle earlier, down
    /// to `MONITOR_MIN_INTERVAL_S` (5 s). Default 30.
    pub step_s: f64,
    /// Association and revision window, s; every cycle re-evaluates all data
    /// within `[now − window_s, now]` so open events can be revised until
    /// their origin leaves the window. Default 300 (5 minutes).
    pub window_s: f64,
    /// Alert threshold (ML, else the preferred magnitude). Default 3.0.
    pub notify_magnitude: f64,
    /// Play a sound with the alert (the page's). Default true.
    pub sound: bool,
    /// Bring the main window to the front when an automatic location arrives. Default true.
    #[serde(default = "default_true")]
    pub popup: bool,
    /// Start the monitor when the app starts (the page's). Default true.
    pub autostart: bool,
    /// `NET.STA` codes to leave out.
    pub exclude: Vec<String>,
}

impl Default for MonitorSettings {
    fn default() -> Self {
        Self {
            step_s: 30.0,
            window_s: 300.0,
            notify_magnitude: 3.0,
            sound: true,
            popup: true,
            autostart: true,
            exclude: Vec::new(),
        }
    }
}

impl MonitorSettings {
    /// `step_s` in 1…600 s, `window_s` in 30…3600 s, `notify_magnitude`
    /// finite in −5…10.
    pub fn validate(&self) -> Result<(), String> {
        let range = |name: &str, v: f64, lo: f64, hi: f64| {
            if v.is_finite() && (lo..=hi).contains(&v) {
                Ok(())
            } else {
                Err(format!("{name} {v} must be between {lo} and {hi}"))
            }
        };
        range("step_s", self.step_s, 1.0, 600.0)?;
        range("window_s", self.window_s, 30.0, 3600.0)?;
        range("notify_magnitude", self.notify_magnitude, -5.0, 10.0)
    }

    /// Whether `station` (`NET.STA`) is left out. Case and spaces are ignored.
    pub fn excludes(&self, station: &str) -> bool {
        self.exclude
            .iter()
            .any(|code| code.trim().eq_ignore_ascii_case(station.trim()))
    }
}

/// Checks a `monitor_replay` request: finite times, `t1 > t0`, at most 6 h,
/// and a finite speed in (0, 10 000].
pub fn validate_replay(t0: Epoch, t1: Epoch, speed: f64) -> Result<(), String> {
    if !(t0.is_finite() && t1.is_finite() && t1 > t0) {
        return Err(format!("replay window {t0} … {t1} is not a forward window"));
    }
    if t1 - t0 > REPLAY_MAX_S {
        return Err(format!(
            "replay window of {:.0} s is longer than {REPLAY_MAX_S:.0} s",
            t1 - t0
        ));
    }
    if !(speed.is_finite() && speed > 0.0 && speed <= 10_000.0) {
        return Err(format!("replay speed {speed} must be in (0, 10000]"));
    }
    Ok(())
}

/// The pipeline settings for `settings`: the design's defaults, the event
/// panel's magnitudes (ML first), no picker curves kept, and a pick pool at
/// least as long as the window.
pub(crate) fn monitor_config(settings: &MonitorSettings) -> MonitorConfig {
    let base = MonitorConfig::default();
    MonitorConfig {
        step_s: settings.step_s,
        window_s: settings.window_s,
        pool_keep_s: base.pool_keep_s.max(settings.window_s),
        pick: AutoPickConfig {
            keep_curves: false,
            ..AutoPickConfig::default()
        },
        magnitude: Some(MagnitudeConfig::default()),
        ..base
    }
}

/// `stopped`, `running`, `no_data` or `error`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MonitorState {
    Stopped,
    Running,
    NoData,
    Error,
}

/// A replay's window and its clock.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReplayView {
    pub t0: Epoch,
    pub t1: Epoch,
    pub now: Epoch,
}

/// The `monitor` notice. Every number is measured.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MonitorView {
    pub state: MonitorState,
    /// True while a cycle or startup backfill is actively running.
    pub busy: bool,
    /// Monitor stations whose components each have data within the
    /// store's live grace (180 s) before the monitor clock: a station is out
    /// only once it has really stopped, not because the source runs about a
    /// minute behind.
    pub stations_live: usize,
    /// Monitor stations: the source's instruments with a vertical (3-C or
    /// vertical-only, [`monitor_instruments`]), exclusions removed.
    pub stations_total: usize,
    /// Monitor time when the last cycle finished.
    pub last_cycle_at: Option<Epoch>,
    /// How long the last cycle took, ms.
    pub cycle_ms: Option<f64>,
    /// How far behind the monitor clock (when the last cycle finished) the
    /// data that cycle used end, s: the median, over the monitor stations
    /// with data on all their components, of each station's common end (the
    /// earliest end of its components, where its picker cursor stops).
    pub lag_s: Option<f64>,
    /// Pool picks from the last 10 minutes.
    pub picks_10m: usize,
    /// Events (not withdrawn) with an origin time since local midnight.
    pub events_today: usize,
    pub error: Option<String>,
    pub replay: Option<ReplayView>,
    /// Distant earthquakes the teleseismic sentinel detected and still
    /// active (their surface waves have not yet passed the network): their
    /// phases are not taken for local events.
    pub teleseisms: Vec<TeleseismItem>,
}

/// A teleseismic detection in [`MonitorView`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TeleseismItem {
    pub id: u64,
    pub origin_time: Epoch,
    pub lat: f64,
    pub lon: f64,
    pub depth_km: f64,
    /// Epicentral distance to the association grid's centre, km.
    pub distance_km: f64,
    /// Stations whose P fit (distant ones, then the network's).
    pub n_stations: usize,
    pub rms_s: f64,
    /// Predicted P and S at the grid's centre.
    pub p_at_network: Option<Epoch>,
    pub s_at_network: Option<Epoch>,
    pub detected_at: Epoch,
    pub active_until: Epoch,
}

impl From<&TeleDetection> for TeleseismItem {
    fn from(d: &TeleDetection) -> Self {
        Self {
            id: d.id,
            origin_time: d.origin_time,
            lat: d.lat,
            lon: d.lon,
            depth_km: d.depth_km,
            distance_km: d.distance_km,
            n_stations: d.n_stations(),
            rms_s: d.rms_s,
            p_at_network: d.p_at_network,
            s_at_network: d.s_at_network,
            detected_at: d.detected_at,
            active_until: d.active_until,
        }
    }
}

/// An automatic event's origin in [`AutoEventItem`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AutoOrigin {
    pub time: Epoch,
    pub lat: f64,
    pub lon: f64,
    pub depth_km: f64,
    /// The locator held the depth (`Origin::depth_fixed`).
    pub depth_fixed: bool,
    /// What decided the depth (`Origin::depth_source`).
    pub depth_source: DepthSource,
    pub rms: Option<f64>,
    /// HYPO71 quality `A`–`D`.
    pub quality: Option<String>,
}

/// The magnitude an [`AutoEventItem`] shows.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AutoMagnitude {
    pub value: f64,
    #[serde(rename = "type")]
    pub mag_type: String,
    /// The method saturates: the magnitude is at least `value`
    /// ([`qn_magnitude::qualify_value`] on the monitor's configuration).
    pub lower_bound: bool,
}

/// Live read-head scan progress emitted while the auto monitor picks.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MonitorScanView {
    pub t0: Epoch,
    pub t1: Epoch,
    pub rows: Vec<ProgressRow>,
}

/// One station arrival location circle (gdms-eq style: P solid, S dashed).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ArrivalCircleItem {
    pub station: String,
    pub lat: f64,
    pub lon: f64,
    pub phase: String,
    pub distance_km: f64,
    pub residual: Option<f64>,
    pub radius_km: f64,
}

/// gdms-eq arrival location circles for the newest active automatic event.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MonitorCirclesView {
    pub event_id: String,
    pub lat: f64,
    pub lon: f64,
    pub depth_km: f64,
    pub erh_km: Option<f64>,
    pub circles: Vec<ArrivalCircleItem>,
    /// Deduplicated `NET.STA` codes of stations used in the headline magnitude.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub magnitude_stations: Vec<String>,
}

/// How far back the map draws automatic events' location circles (24 h).
const AUTO_CIRCLES_WINDOW_S: f64 = 86_400.0;

/// Builds gdms-eq arrival location circles for the newest non-withdrawn
/// automatic event within the last 24 h.
pub(crate) fn monitor_circles(
    events: &[AutoEvent],
    stations: &[Station],
    model: &qn_velocity::LayeredModel,
    now: Epoch,
) -> Option<MonitorCirclesView> {
    if !now.is_finite() {
        return None;
    }
    let best = events
        .iter()
        .filter(|e| e.status != EventStatus::Withdrawn)
        .filter_map(|e| {
            let o = e.event.origin.as_ref()?;
            let t = o.hypo.time;
            (t.is_finite()
                && o.hypo.lat.is_finite()
                && o.hypo.lon.is_finite()
                && o.hypo.depth_km.is_finite()
                && t >= now - AUTO_CIRCLES_WINDOW_S)
                .then_some((t, e, o))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))?;
    let (_, event, origin) = best;
    let mut circles = Vec::new();
    for arrival in &origin.arrivals {
        if !arrival.used {
            continue;
        }
        let Some(phase) = arrival.phase else {
            continue;
        };
        if !arrival.distance_km.is_finite() || arrival.distance_km < 0.0 {
            continue;
        }
        let sta_id = arrival.nslc.station_id();
        let Some(sta) = stations.iter().find(|s| s.id == sta_id) else {
            continue;
        };
        if !sta.lat.is_finite() || !sta.lon.is_finite() {
            continue;
        }
        let elev_km = sta.elev_km();
        let r = qn_pipeline::locate::circle_radius(
            model,
            phase,
            arrival.distance_km,
            origin.hypo.depth_km,
            elev_km,
            arrival.residual,
        );
        if !r.is_finite() || r <= 0.0 {
            continue;
        }
        circles.push(ArrivalCircleItem {
            station: sta_id.to_string(),
            lat: sta.lat,
            lon: sta.lon,
            phase: phase.to_string(),
            distance_km: arrival.distance_km,
            residual: finite(arrival.residual),
            radius_km: r,
        });
    }
    if circles.is_empty() {
        return None;
    }
    // S first so P circles draw cleanly on top (gdms-eq convention).
    circles.sort_by(|a, b| {
        let rank = |p: &str| usize::from(p != "S");
        rank(&a.phase)
            .cmp(&rank(&b.phase))
            .then_with(|| a.station.cmp(&b.station))
    });
    let magnitude_stations = headline_stations(&event.event);
    Some(MonitorCirclesView {
        event_id: event.id.clone(),
        lat: origin.hypo.lat,
        lon: origin.hypo.lon,
        depth_km: origin.hypo.depth_km,
        erh_km: finite(origin.erh_km).filter(|&v| v > 0.0),
        circles,
        magnitude_stations,
    })
}

/// One P/S pick from the live auto monitor (associated to an automatic event
/// or unassociated in the 1-hour pick pool) for direct waveform overlay.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MonitorPickItem {
    pub id: String,
    pub nslc: String,
    pub phase: String,
    pub time: Epoch,
    pub probability: Option<f32>,
    pub method: String,
    pub auto_id: Option<String>,
}

/// `auto` for any automatic picker's pick, else `Manual`.
fn pick_method_name(source: &PickSource) -> String {
    match source {
        PickSource::Ml(_) => "auto".to_string(),
        PickSource::Manual => "Manual".to_string(),
    }
}

/// Every P/S pick from all retained non-withdrawn automatic events (including
/// restored/finalized events from the last 7 days) plus any remaining
/// unassociated picks in `monitor`'s rolling pick pool.
pub(crate) fn collect_monitor_picks(
    events: &[AutoEvent],
    monitor: Option<&Monitor>,
    now: Epoch,
    window_s: f64,
) -> Vec<MonitorPickItem> {
    if !now.is_finite() || !window_s.is_finite() || window_s <= 0.0 {
        return Vec::new();
    }
    let pool_t0 = now - window_s;
    let event_t0 = now - AUTO_EVENTS_KEEP_S;
    let mut out: Vec<MonitorPickItem> = Vec::new();
    // The times taken so far per `NET.STA` and phase: a pick within 0.5 s
    // of one of them is the same pick (the first one wins).
    let mut seen: HashMap<(String, String), Vec<Epoch>> = HashMap::new();
    let mut push = |p: &qn_core::Pick, auto_id: Option<String>, min_t: Epoch| {
        if !p.time.is_finite() || p.time < min_t || p.time > now {
            return;
        }
        let sta = format!("{}.{}", p.nslc.net, p.nslc.sta);
        let phase = p.phase.to_string();
        let times = seen.entry((sta, phase.clone())).or_default();
        if times.iter().any(|t| (*t - p.time).abs() <= 0.5) {
            return;
        }
        times.push(p.time);
        let nslc = p.nslc.to_string();
        let id = format!("auto|{}|{}|{:.3}", nslc, phase, p.time);
        out.push(MonitorPickItem {
            id,
            nslc,
            phase,
            time: p.time,
            probability: p.probability.filter(|v| v.is_finite()),
            method: pick_method_name(&p.source),
            auto_id,
        });
    };
    for e in events {
        if e.status == EventStatus::Withdrawn {
            continue;
        }
        for p in &e.event.picks {
            push(p, Some(e.id.clone()), event_t0);
        }
    }
    if let Some(m) = monitor {
        for e in m.events() {
            if e.status == EventStatus::Withdrawn {
                continue;
            }
            for p in &e.event.picks {
                push(p, Some(e.id.clone()), event_t0);
            }
        }
        for p in m.pool().within(pool_t0, now) {
            push(p, None, pool_t0);
        }
    }
    out.sort_by(|a, b| a.time.total_cmp(&b.time).then_with(|| a.id.cmp(&b.id)));
    out
}

/// One automatic event in the `auto_events` and `monitor_alert` notices.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AutoEventItem {
    pub id: String,
    pub status: EventStatus,
    pub revision: u32,
    pub created_at: Epoch,
    pub updated_at: Epoch,
    pub origin: AutoOrigin,
    /// ML when measured, else the preferred magnitude.
    pub magnitude: Option<AutoMagnitude>,
    pub picks: usize,
    pub stations: usize,
    /// No place lookup exists yet: always `None`.
    pub place: Option<String>,
    /// The event's file.
    pub path: Option<String>,
}

/// `NET.STA` of the stations used in `event`'s headline magnitude
/// ([`alert_magnitude`]'s), sorted, each once.
fn headline_stations(event: &Event) -> Vec<String> {
    let mut stations: Vec<String> = qn_pipeline::magnitude::event_headline(event, &[])
        .map(|m| {
            m.station_magnitudes
                .iter()
                .filter(|sm| sm.used)
                .map(|sm| sm.station.to_string())
                .collect()
        })
        .unwrap_or_default();
    stations.sort();
    stations.dedup();
    stations
}

/// The event's headline magnitude
/// ([`qn_pipeline::magnitude::headline_magnitude`], flagged by value): what
/// the list shows and the alert threshold is compared with.
fn alert_magnitude(event: &Event) -> Option<(f64, MagType)> {
    qn_pipeline::magnitude::event_headline(event, &[]).map(|m| (m.value, m.mag_type))
}

/// The list entry for `e`, or `None` without an origin (a monitor event
/// always has one).
fn auto_event_item(e: &AutoEvent, path: Option<&Path>) -> Option<AutoEventItem> {
    let o = e.event.origin.as_ref()?;
    let mut stations: Vec<(&str, &str)> = e
        .event
        .picks
        .iter()
        .map(|p| (p.nslc.net.as_str(), p.nslc.sta.as_str()))
        .collect();
    stations.sort_unstable();
    stations.dedup();
    Some(AutoEventItem {
        id: e.id.clone(),
        status: e.status,
        revision: e.revision,
        created_at: e.created_at,
        updated_at: e.updated_at,
        origin: AutoOrigin {
            time: o.hypo.time,
            lat: o.hypo.lat,
            lon: o.hypo.lon,
            depth_km: o.hypo.depth_km,
            depth_fixed: o.depth_fixed,
            depth_source: o.depth_source,
            rms: finite(o.rms),
            quality: ('A'..='D')
                .contains(&o.quality)
                .then(|| o.quality.to_string()),
        },
        magnitude: alert_magnitude(&e.event).map(|(value, kind)| AutoMagnitude {
            value,
            mag_type: kind.to_string(),
            lower_bound: qn_magnitude::qualify_value(
                kind,
                value,
                &MagnitudeConfig::default(),
                &qn_pipeline::magnitude::source_place(Some(&o.hypo)),
            )
            .lower_bound,
        }),
        picks: e.event.picks.len(),
        stations: stations.len(),
        place: None,
        path: path.map(|p| p.display().to_string()),
    })
}

/// The start of the local (system time zone) day holding `t`. A
/// non-finite `t` is returned as it is.
pub fn local_midnight(t: Epoch) -> Epoch {
    if !t.is_finite() {
        return t;
    }
    let secs = t.floor() as i64;
    let Some(local) = Local.timestamp_opt(secs, 0).earliest() else {
        return t;
    };
    let midnight = local.date_naive().and_time(chrono::NaiveTime::MIN);
    match Local.from_local_datetime(&midnight).earliest() {
        Some(start) => start.timestamp() as f64,
        // Midnight skipped by a clock change: the day starts at the first
        // local time after it, `secs` minus the local time of day.
        None => {
            use chrono::Timelike;
            (secs - i64::from(local.num_seconds_from_midnight())) as f64
        }
    }
}

/// When an automatic event's id says it happened: its first 14 digits as
/// `YYYYMMDDhhmmss` UTC.
fn id_time(id: &str) -> Option<Epoch> {
    let stamp = id.get(..14)?;
    if !stamp.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    NaiveDateTime::parse_from_str(stamp, "%Y%m%d%H%M%S")
        .ok()
        .map(|dt| dt.and_utc().timestamp() as f64)
}

/// `YYYYMMDDTHHMMSSZ_<id>.xml`, from the time in the id (stable through
/// every revision), else the origin time, else the creation time. Characters
/// other than letters, digits, `.`, `-` and `_` in the id become `_`.
pub fn auto_file_name(e: &AutoEvent) -> String {
    let time = id_time(&e.id)
        .or_else(|| {
            e.event
                .origin
                .as_ref()
                .map(|o| o.hypo.time)
                .filter(|t| t.is_finite())
        })
        .unwrap_or(e.created_at);
    let base = crate::saved::file_name(if time.is_finite() { time } else { 0.0 }, &file_id(&e.id));
    format!("{}.xml", base.strip_suffix(".json").unwrap_or(&base))
}

/// The id as [`auto_file_name`] ends the file name with: characters other
/// than letters, digits, `.`, `-` and `_` become `_`.
fn file_id(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Why [`find_auto_event`] has no automatic event to give.
#[derive(Debug, thiserror::Error)]
pub enum AutoEventFileError {
    /// No file in the folders holds the event.
    #[error("no automatic event {id} in the events folder")]
    NotFound { id: String },
    /// A file named for the event could not be read.
    #[error("{}: {source}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A file named for the event is not an automatic event file.
    #[error("{}: {source}", path.display())]
    Parse {
        path: PathBuf,
        #[source]
        source: qn_pipeline::PipelineError,
    },
}

/// The automatic event `id` as the live engine stored it, with its file,
/// from the first of `dirs` that has a file named for it (`*_<id>.xml`, see
/// [`auto_file_name`]). Among that folder's files holding `id`, the highest
/// revision wins, as at startup (`read_auto_events`). When none of them
/// holds it because one could not be read or parsed, that is the error; a
/// missing folder has no files.
pub fn find_auto_event(
    dirs: &[&Path],
    id: &str,
) -> Result<(AutoEvent, PathBuf), AutoEventFileError> {
    let suffix = format!("_{}.xml", file_id(id));
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut best: Option<(AutoEvent, PathBuf)> = None;
        let mut failed = None;
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with('.')
                || !name.ends_with(&suffix)
                || !entry.file_type().is_ok_and(|kind| kind.is_file())
            {
                continue;
            }
            let path = entry.path();
            let parsed = match std::fs::read_to_string(&path) {
                Ok(text) => {
                    parse_auto_event_xml(&text).map_err(|source| AutoEventFileError::Parse {
                        path: path.clone(),
                        source,
                    })
                }
                Err(source) => Err(AutoEventFileError::Read {
                    path: path.clone(),
                    source,
                }),
            };
            match parsed {
                Ok(e) if e.id == id => {
                    if best
                        .as_ref()
                        .is_none_or(|(prev, _)| e.revision > prev.revision)
                    {
                        best = Some((e, path));
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    failed.get_or_insert(err);
                }
            }
        }
        if let Some(found) = best {
            return Ok(found);
        }
        if let Some(err) = failed {
            return Err(err);
        }
    }
    Err(AutoEventFileError::NotFound { id: id.to_string() })
}

/// The time an automatic event is kept and listed by: its origin time,
/// else its creation time.
fn event_time(e: &AutoEvent) -> Epoch {
    e.event
        .origin
        .as_ref()
        .map(|o| o.hypo.time)
        .filter(|t| t.is_finite())
        .unwrap_or(e.created_at)
}

/// Writes `e` as QuakeML 1.2 XML at `dir/<name>` (the folder is created),
/// atomically.
pub fn write_auto_event(dir: &Path, name: &str, e: &AutoEvent) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let text = auto_event_xml(e);
    let path = dir.join(name);
    crate::saved::write_atomic(&path, &text)?;
    Ok(path)
}

/// Every automatic event file (QuakeML `.xml`) directly in `dir` whose event
/// time is at or after `since`, oldest creation first, with the file it came
/// from. When several files hold the same event id, the highest revision
/// wins. A missing folder is empty; files that do not parse are named in the
/// second list.
fn read_auto_events(dir: &Path, since: Epoch) -> (Vec<(AutoEvent, PathBuf)>, Vec<String>) {
    let mut by_id: HashMap<String, (AutoEvent, PathBuf)> = HashMap::new();
    let mut problems = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (Vec::new(), problems);
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        if !name.ends_with(".xml") {
            continue;
        }
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let parsed = std::fs::read_to_string(entry.path())
            .map_err(|err| err.to_string())
            .and_then(|text| parse_auto_event_xml(&text).map_err(|err| err.to_string()));
        match parsed {
            Ok(e) if event_time(&e) >= since => {
                let replace = by_id
                    .get(&e.id)
                    .is_none_or(|(prev, _)| e.revision > prev.revision);
                if replace {
                    by_id.insert(e.id.clone(), (e, entry.path()));
                }
            }
            Ok(_) => {}
            Err(err) => problems.push(format!("automatic event {name}: {err}")),
        }
    }
    let mut out: Vec<(AutoEvent, PathBuf)> = by_id.into_values().collect();
    out.sort_by(|a, b| {
        a.0.created_at
            .total_cmp(&b.0.created_at)
            .then_with(|| a.0.id.cmp(&b.0.id))
    });
    (out, problems)
}

/// One instrument the monitor runs on: a vertical and the horizontals it
/// has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorInstrument {
    /// `NET.STA`.
    pub station: String,
    /// The vertical, then its horizontals (`N`/`E`, else `1`/`2`, else the
    /// one there is); a vertical-only instrument has the vertical alone.
    pub channels: Vec<Nslc>,
}

/// The instruments among `streams`: channels grouped by network, station,
/// location and band (the first two letters of the channel), kept when
/// there is a vertical (`Z`). One per station: the one with the most
/// horizontals (two, one, none), the first in code order among those;
/// stations `settings` excludes are left out. A vertical-only station is
/// picked for its P (as the desk's auto-pick does, `GroupConfig::
/// vertical_only`).
pub fn monitor_instruments(streams: &[Nslc], settings: &MonitorSettings) -> Vec<MonitorInstrument> {
    let mut groups: BTreeMap<(&str, &str, &str, &str), Vec<&Nslc>> = BTreeMap::new();
    for n in streams {
        if n.cha.len() != 3 || !n.cha.is_ascii() {
            continue;
        }
        groups
            .entry((&n.net, &n.sta, &n.loc, &n.cha[..2]))
            .or_default()
            .push(n);
    }
    let mut best: BTreeMap<String, Vec<Nslc>> = BTreeMap::new();
    for ((net, sta, _, _), chans) in groups {
        let station = format!("{net}.{sta}");
        if settings.excludes(&station) {
            continue;
        }
        let comp = |c: u8| {
            chans
                .iter()
                .find(|n| n.cha.as_bytes()[2].eq_ignore_ascii_case(&c))
                .map(|n| (*n).clone())
        };
        let Some(z) = comp(b'Z') else { continue };
        let horizontals: Vec<Nslc> = match (comp(b'N'), comp(b'E'), comp(b'1'), comp(b'2')) {
            (Some(n), Some(e), _, _) => vec![n, e],
            (_, _, Some(h1), Some(h2)) => vec![h1, h2],
            (n, e, h1, h2) => n.or(e).or(h1).or(h2).into_iter().collect(),
        };
        let better = best
            .get(&station)
            .is_none_or(|have| have.len() < 1 + horizontals.len());
        if better {
            best.insert(station, std::iter::once(z).chain(horizontals).collect());
        }
    }
    best.into_iter()
        .map(|(station, channels)| MonitorInstrument { station, channels })
        .collect()
}

/// Whether `buffer` holds samples inside `[t0, t1]`.
pub(crate) fn has_data(buffer: &TraceBuffer, t0: Epoch, t1: Epoch) -> bool {
    buffer
        .segments()
        .iter()
        .any(|s| !s.is_empty() && s.start <= t1 && s.end() >= t0)
}

/// Instruments whose components all have data in `[now − live_s, now]`.
pub(crate) fn live_count<'a>(
    instruments: &[MonitorInstrument],
    now: Epoch,
    live_s: f64,
    buffer: impl Fn(&Nslc) -> Option<&'a TraceBuffer>,
) -> usize {
    instruments
        .iter()
        .filter(|inst| {
            inst.channels
                .iter()
                .all(|n| buffer(n).is_some_and(|b| has_data(b, now - live_s, now)))
        })
        .count()
}

/// The data a cycle at `now` reads: `window_s + 30 s` and a margin, ending
/// at `now`.
pub(crate) fn cycle_traces<'a>(
    instruments: &[MonitorInstrument],
    now: Epoch,
    window_s: f64,
    buffer: impl Fn(&Nslc) -> Option<&'a TraceBuffer>,
) -> Vec<Trace> {
    let t0 = now - window_s - PICK_LEAD_S - DATA_MARGIN_S;
    let mut traces = Vec::new();
    for inst in instruments {
        for n in &inst.channels {
            if let Some(b) = buffer(n) {
                traces.extend(b.extract(t0, now));
            }
        }
    }
    traces
}

/// What a cycle's data looked like when it was handed over: where each
/// station's data end and how far behind the cycle's clock each channel is.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CycleData {
    /// Each monitor station with data on all its components and its
    /// common end: the earliest of its components' ends (sample end,
    /// exclusive), where the picker's cursor stops.
    pub ends: Vec<(String, Epoch)>,
    /// `now` − the channel's data end, for every monitor channel with data.
    pub channel_lags: Vec<f64>,
}

impl CycleData {
    /// Measures `traces` (a cycle's data for `instruments`) at `now`.
    pub fn measure(instruments: &[MonitorInstrument], traces: &[Trace], now: Epoch) -> Self {
        let mut channel_end: HashMap<&Nslc, Epoch> = HashMap::new();
        for t in traces.iter().filter(|t| !t.data.is_empty()) {
            let end = t.end_exclusive();
            if end.is_finite() {
                let e = channel_end.entry(&t.nslc).or_insert(end);
                *e = e.max(end);
            }
        }
        let mut out = Self::default();
        for inst in instruments {
            let ends: Vec<Option<Epoch>> = inst
                .channels
                .iter()
                .map(|n| channel_end.get(n).copied())
                .collect();
            out.channel_lags
                .extend(ends.iter().flatten().map(|end| now - end));
            if let Some(common) = ends
                .iter()
                .copied()
                .collect::<Option<Vec<Epoch>>>()
                .and_then(|v| v.into_iter().reduce(f64::min))
            {
                out.ends.push((inst.station.clone(), common));
            }
        }
        out
    }

    /// The median common end (see [`MonitorView::lag_s`]).
    pub fn median_end(&self) -> Option<Epoch> {
        let ends: Vec<Epoch> = self.ends.iter().map(|(_, end)| *end).collect();
        quantile(&ends, 0.5)
    }
}

/// The `q` quantile of `values` (linear between ranks), `None` when empty.
pub(crate) fn quantile(values: &[f64], q: f64) -> Option<f64> {
    let mut v: Vec<f64> = values.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let pos = q.clamp(0.0, 1.0) * (v.len() - 1) as f64;
    let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
    Some(v[lo] + (v[hi] - v[lo]) * (pos - lo as f64))
}

// ------------------------------------------------------------- worker

/// Which monitor a cycle belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CycleKind {
    Live,
    /// The replay with this generation.
    Replay(u64),
}

pub(crate) struct CycleJob {
    pub kind: CycleKind,
    pub monitor: Monitor,
    pub now: Epoch,
    pub traces: Vec<Trace>,
    pub stations: Vec<Station>,
    /// `None`: the worker loads PhaseNet and hands it back.
    pub picker: Option<Arc<PhaseNet>>,
    pub model: Result<ResolvedModel, String>,
}

pub(crate) enum MonitorJob {
    Cycle(Box<CycleJob>),
    /// Archived data for a replay, one request per chunk across active FDSN clients.
    Fetch {
        generation: u64,
        clients: Vec<FdsnClient>,
        chunks: Vec<Vec<DataRequest>>,
    },
    /// Initial FDSN backfill when the live monitor starts, with multi-source fallback.
    Backfill {
        generation: u64,
        clients: Vec<FdsnClient>,
        chunks: Vec<Vec<DataRequest>>,
    },
}

pub(crate) enum MonitorOutcome {
    Scan {
        kind: CycleKind,
        scan: MonitorScanView,
    },
    Cycle {
        kind: CycleKind,
        monitor: Box<Monitor>,
        result: Result<StepReport, String>,
        took: Duration,
        /// PhaseNet, when this cycle loaded it.
        loaded: Option<Arc<PhaseNet>>,
    },
    Fetched {
        generation: u64,
        traces: Vec<Trace>,
        failures: Vec<String>,
    },
    Backfilled {
        generation: u64,
        traces: Vec<Trace>,
        failures: Vec<String>,
    },
}

/// The monitor thread: one job at a time, in order.
pub(crate) fn monitor_worker(rx: Receiver<MonitorJob>, tx: Sender<MonitorOutcome>) {
    while let Ok(job) = rx.recv() {
        let out = match job {
            MonitorJob::Cycle(job) => run_cycle(*job, &tx),
            MonitorJob::Fetch {
                generation,
                clients,
                chunks,
            } => {
                let (traces, failures) = fetch_chunks_multi(&clients, chunks);
                MonitorOutcome::Fetched {
                    generation,
                    traces,
                    failures,
                }
            }
            MonitorJob::Backfill {
                generation,
                clients,
                chunks,
            } => {
                let (traces, failures) = fetch_chunks_multi(&clients, chunks);
                MonitorOutcome::Backfilled {
                    generation,
                    traces,
                    failures,
                }
            }
        };
        if tx.send(out).is_err() {
            break;
        }
    }
}

fn run_cycle(job: CycleJob, tx: &Sender<MonitorOutcome>) -> MonitorOutcome {
    let started = Instant::now();
    let CycleJob {
        kind,
        mut monitor,
        now,
        traces,
        stations,
        picker,
        model,
    } = job;
    let mut loaded = None;
    let picker = match picker {
        Some(picker) => Ok(picker),
        None => PhaseNet::from_onnx_bytes(crate::assets::PHASENET_ONNX, PhaseNetConfig::default())
            .map(|net| {
                let picker = Arc::new(net);
                loaded = Some(Arc::clone(&picker));
                picker
            })
            .map_err(|err| format!("auto picker: {err}")),
    };
    let result = picker.and_then(|picker| {
        let model = model?;
        let index = StationIndex::new(stations);
        if kind == CycleKind::Live {
            let scan = ScanRows::new(kind, now, &traces, tx);
            let on_start = |station: &StationId| {
                scan.update(station, |row| {
                    row.state = RowState::Running;
                    row.t = None;
                });
            };
            let on_position = |station: &StationId, t: Epoch| {
                scan.update(station, |row| {
                    row.state = RowState::Running;
                    row.t = Some(t);
                });
            };
            let on_finish = |station: &StationId| {
                scan.update(station, |row| {
                    row.state = RowState::Done;
                    row.t = None;
                });
            };
            let on_failure = |station: &StationId, err: &str| {
                scan.update(station, |row| {
                    row.state = RowState::Failed;
                    row.error = Some(err.to_string());
                });
            };
            let control = PickControl {
                on_start: Some(&on_start),
                on_position: Some(&on_position),
                on_finish: Some(&on_finish),
                on_failure: Some(&on_failure),
                ..PickControl::default()
            };
            monitor
                .step_with_control(now, &traces, &index, &picker, &model, Some(&control))
                .map_err(|err| err.to_string())
        } else {
            monitor
                .step(now, &traces, &index, &picker, &model)
                .map_err(|err| err.to_string())
        }
    });
    MonitorOutcome::Cycle {
        kind,
        monitor: Box::new(monitor),
        result,
        took: started.elapsed(),
        loaded,
    }
}

/// A live cycle's read heads: one row per station of its data (`NET.STA`,
/// in code order) over the data's span, sent to the actor as
/// [`MonitorOutcome::Scan`].
struct ScanRows<'a> {
    kind: CycleKind,
    t0: Epoch,
    t1: Epoch,
    now: Mutex<ScanNow>,
    tx: &'a Sender<MonitorOutcome>,
}

/// The rows as they are, and what the last scan sent of them.
struct ScanNow {
    rows: Vec<ProgressRow>,
    sent_at: Option<Instant>,
    /// A station's state changed since the last scan.
    new_state: bool,
}

/// The least time between two scans when a station's state changed: a 60 Hz
/// screen shows no more.
const SCAN_STATE: Duration = Duration::from_millis(16);
/// The least time between two scans when only read heads moved.
const SCAN_POSITION: Duration = Duration::from_millis(60);

impl<'a> ScanRows<'a> {
    /// Every station of `traces` waiting; the span is `now` when the
    /// traces have no finite start (end).
    fn new(kind: CycleKind, now: Epoch, traces: &[Trace], tx: &'a Sender<MonitorOutcome>) -> Self {
        let mut stations: Vec<String> = traces
            .iter()
            .map(|t| format!("{}.{}", t.nslc.net, t.nslc.sta))
            .collect();
        stations.sort();
        stations.dedup();
        let t0 = traces
            .iter()
            .map(|t| t.start)
            .filter(|t| t.is_finite())
            .fold(f64::INFINITY, f64::min);
        let t1 = traces
            .iter()
            .map(|t| t.end_exclusive())
            .filter(|t| t.is_finite())
            .fold(f64::NEG_INFINITY, f64::max);
        let rows = stations
            .into_iter()
            .map(|station| ProgressRow {
                station,
                state: RowState::Waiting,
                t: None,
                error: None,
            })
            .collect();
        Self {
            kind,
            t0: if t0.is_finite() { t0 } else { now },
            t1: if t1.is_finite() { t1 } else { now },
            now: Mutex::new(ScanNow {
                rows,
                sent_at: None,
                new_state: false,
            }),
            tx,
        }
    }

    /// Applies `edit` to `station`'s row (when it has one), then sends all
    /// rows, unless that is too soon after the last scan and a station is
    /// still being picked. Nothing here waits: what is held back goes out
    /// with the first call, for any station, once the pace allows it. A new
    /// state is so held for [`SCAN_STATE`] and the time to the next call,
    /// and a state that lasts less may never be sent.
    fn update(&self, station: &StationId, edit: impl FnOnce(&mut ProgressRow)) {
        let code = station.to_string();
        let mut guard = self.now.lock().unwrap_or_else(|e| e.into_inner());
        let ScanNow {
            rows,
            sent_at,
            new_state,
        } = &mut *guard;
        let Ok(i) = rows.binary_search_by(|row| row.station.cmp(&code)) else {
            return;
        };
        let state = rows[i].state;
        edit(&mut rows[i]);
        *new_state |= rows[i].state != state;
        let pace = if *new_state {
            SCAN_STATE
        } else {
            SCAN_POSITION
        };
        if sent_at.is_some_and(|at| at.elapsed() < pace)
            && rows.iter().any(|row| row.state == RowState::Running)
        {
            return;
        }
        *sent_at = Some(Instant::now());
        *new_state = false;
        let _ = self.tx.send(MonitorOutcome::Scan {
            kind: self.kind,
            scan: MonitorScanView {
                t0: self.t0,
                t1: self.t1,
                rows: rows.clone(),
            },
        });
    }
}

/// Fetches `chunk` from `client` into `traces`, splitting it on HTTP 413
/// ([`dataselect_split`]); each failed request's error goes to `failures`.
pub(crate) fn fetch_chunk_adaptive(
    client: &FdsnClient,
    chunk: &[DataRequest],
    traces: &mut Vec<Trace>,
    failures: &mut Vec<String>,
) {
    let fetch = |reqs: &[DataRequest]| client.dataselect(reqs);
    dataselect_split(chunk, &fetch, &mut |reqs, answer| match answer {
        // Keep only what this request asked for, so overlapping replies
        // cannot double a channel.
        Ok(got) => traces.extend(
            got.into_iter()
                .filter(|t| reqs.iter().any(|r| matches_request(r, t))),
        ),
        Err(err) => failures.push(err.to_string()),
    });
}

fn fetch_chunks_multi(
    clients: &[FdsnClient],
    chunks: Vec<Vec<DataRequest>>,
) -> (Vec<Trace>, Vec<String>) {
    let mut traces = Vec::new();
    let mut failures = Vec::new();
    for chunk in chunks {
        let mut remaining = chunk;
        let mut last_errs = Vec::new();
        for client in clients {
            if remaining.is_empty() {
                break;
            }
            let mut got = Vec::new();
            let mut errs = Vec::new();
            fetch_chunk_adaptive(client, &remaining, &mut got, &mut errs);
            if !got.is_empty() {
                remaining.retain(|r| !got.iter().any(|t| matches_request(r, t)));
                traces.extend(got);
            }
            if errs.is_empty() {
                last_errs.clear();
            } else {
                last_errs = errs;
            }
        }
        if !remaining.is_empty() {
            failures.extend(last_errs);
        }
    }
    (traces, failures)
}

// ------------------------------------------------------------- STA/LTA trigger

const STA_LOW_HZ: f64 = 2.0;
const STA_HIGH_HZ: f64 = 10.0;
const STA_S: f64 = 0.5;
const LTA_S: f64 = 10.0;
const STA_TRIGGER_ON: f64 = 3.5;
const STA_TRIGGER_OFF: f64 = 1.5;
/// Two or more stations triggering within this data-time span wake auto-locate.
const STA_COINCIDENCE_S: f64 = 30.0;
const STA_MIN_STATIONS: usize = 2;
/// How much recent vertical data to prime the STA/LTA baseline with on start.
const STA_WARMUP_PULL_S: f64 = 20.0;

struct StaChannel {
    rate: f64,
    filter: SosFilter,
    c_sta: f64,
    c_lta: f64,
    warmup: usize,
    sta: f64,
    lta: f64,
    samples: usize,
    active: bool,
    last_end: Epoch,
}

impl StaChannel {
    fn new(rate: f64) -> Option<Self> {
        if !(rate.is_finite() && rate > 2.2 * STA_LOW_HZ) {
            return None;
        }
        let band = if STA_HIGH_HZ < 0.45 * rate {
            Band::Bandpass(STA_LOW_HZ, STA_HIGH_HZ)
        } else {
            Band::Highpass(STA_LOW_HZ)
        };
        let sos = butter(2, band, rate).ok()?;
        Some(Self {
            rate,
            filter: SosFilter::new(sos).with_steady_start(true),
            c_sta: (1.0 / (STA_S * rate)).clamp(1e-6, 1.0),
            c_lta: (1.0 / (LTA_S * rate)).clamp(1e-6, 1.0),
            warmup: (LTA_S * rate).round().max(1.0) as usize,
            sta: 0.0,
            lta: 0.0,
            samples: 0,
            active: false,
            last_end: f64::NEG_INFINITY,
        })
    }

    fn reset(&mut self) {
        self.filter.reset();
        self.sta = 0.0;
        self.lta = 0.0;
        self.samples = 0;
        self.active = false;
    }

    /// Feeds `trace` through the streaming bandpass + recursive STA/LTA.
    /// Returns the latest sample time where the channel transitioned off → on.
    fn feed(&mut self, trace: &Trace) -> Option<Epoch> {
        if trace.data.is_empty() || !trace.start.is_finite() {
            return None;
        }
        let dt = 1.0 / self.rate;
        let tol = 1.5 * dt;
        // Gap or backwards jump resets the causal filter and warmup.
        if self.last_end.is_finite()
            && (trace.start > self.last_end + tol || trace.end_exclusive() < self.last_end - tol)
        {
            self.reset();
            self.last_end = f64::NEG_INFINITY;
        }
        let mut fired = None;
        for (i, &sample) in trace.data.iter().enumerate() {
            let t = trace.start + i as f64 * dt;
            if self.last_end.is_finite() && t <= self.last_end + 0.5 * dt {
                continue;
            }
            self.last_end = t;
            if !sample.is_finite() {
                self.reset();
                continue;
            }
            let y = self.filter.process_sample(f64::from(sample));
            if !y.is_finite() {
                self.reset();
                continue;
            }
            let e = y * y;
            if self.samples == 0 {
                self.sta = e;
                self.lta = e;
            } else {
                self.sta = self.c_sta * e + (1.0 - self.c_sta) * self.sta;
                self.lta = self.c_lta * e + (1.0 - self.c_lta) * self.lta;
            }
            self.samples += 1;
            if self.samples < self.warmup {
                continue;
            }
            let ratio = if self.lta > 1e-12 {
                self.sta / self.lta
            } else {
                0.0
            };
            if !self.active && ratio >= STA_TRIGGER_ON {
                self.active = true;
                fired = Some(t);
            } else if self.active && ratio <= STA_TRIGGER_OFF {
                self.active = false;
            }
        }
        fired
    }
}

/// Lightweight streaming vertical-channel STA/LTA coincidence detector.
/// Watches incoming SeedLink packets with near-zero CPU cost and wakes full
/// PhaseNet auto-locate when ≥ 2 stations trigger within 30 s (once the
/// data reach the time PhaseNet commits the trigger, see
/// [`MonitorRuntime::observe_live`]).
#[derive(Default)]
pub(crate) struct LiveStaDetector {
    channels: HashMap<Nslc, StaChannel>,
    /// Latest trigger data-time per `NET.STA` station.
    recent: HashMap<String, Epoch>,
    max_trigger_t: Epoch,
    /// The trigger data-time of the last coincidence that fired.
    pub fired_at: Option<Epoch>,
}

impl LiveStaDetector {
    pub fn reset(&mut self) {
        self.channels.clear();
        self.recent.clear();
        self.max_trigger_t = f64::NEG_INFINITY;
        self.fired_at = None;
    }

    /// Primes each monitor station's vertical channel from the store's recent
    /// samples without firing historical triggers.
    pub fn warm_up<'a>(
        &mut self,
        instruments: &[MonitorInstrument],
        now: Epoch,
        buffer: impl Fn(&Nslc) -> Option<&'a TraceBuffer>,
    ) {
        self.reset();
        if !now.is_finite() {
            return;
        }
        for inst in instruments {
            let z = &inst.channels[0];
            if let Some(buf) = buffer(z) {
                for trace in buf.extract(now - STA_WARMUP_PULL_S - 120.0, now) {
                    let _ = self.observe_inner(&trace, false);
                }
            }
        }
    }

    /// Processes a live packet; returns `true` if a multi-station STA/LTA
    /// coincidence fired.
    pub fn observe(&mut self, trace: &Trace, excluded: bool) -> bool {
        if excluded {
            return false;
        }
        self.observe_inner(trace, true)
    }

    fn observe_inner(&mut self, trace: &Trace, emit: bool) -> bool {
        if !trace.nslc.is_vertical() || trace.data.is_empty() || !trace.rate.is_finite() {
            return false;
        }
        let needs_new = self
            .channels
            .get(&trace.nslc)
            .is_none_or(|c| (c.rate - trace.rate).abs() > 1e-3);
        if needs_new {
            let Some(ch) = StaChannel::new(trace.rate) else {
                return false;
            };
            self.channels.insert(trace.nslc.clone(), ch);
        }
        let ch = self
            .channels
            .get_mut(&trace.nslc)
            .expect("channel inserted above");
        let Some(trig_t) = ch.feed(trace) else {
            return false;
        };
        if !emit {
            return false;
        }
        let station = format!("{}.{}", trace.nslc.net, trace.nslc.sta);
        let entry = self.recent.entry(station).or_insert(trig_t);
        if trig_t > *entry {
            *entry = trig_t;
        }
        if !self.max_trigger_t.is_finite() || trig_t > self.max_trigger_t {
            self.max_trigger_t = trig_t;
        }
        let cutoff = self.max_trigger_t - 2.0 * STA_COINCIDENCE_S;
        self.recent.retain(|_, &mut t| t >= cutoff);
        let coincident = self
            .recent
            .values()
            .filter(|&&t| (t - trig_t).abs() <= STA_COINCIDENCE_S)
            .count();
        let fired = coincident >= STA_MIN_STATIONS;
        if fired {
            self.fired_at = Some(trig_t);
        }
        fired
    }
}

/// When the live monitor's PhaseNet (the bundled 3001-sample model at the
/// default overlap) can commit a pick at data time `t` on continuous data:
/// [`PhaseNet::stream_commit_time`] without a loaded model.
pub(crate) fn phasenet_commit_time(t: Epoch) -> Epoch {
    const WINDOW: usize = 3001;
    let stride = (WINDOW - PhaseNetConfig::default().overlap) as f64 / PhaseNet::RATE;
    (t / stride).floor() * stride
        + (WINDOW - 1) as f64 / PhaseNet::RATE
        + qn_picker::stream::STREAM_COMMIT_TAIL_S
}

// ------------------------------------------------------------- state

/// Measured numbers of one monitor's last cycle.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Stats {
    pub last_cycle_at: Option<Epoch>,
    pub cycle_ms: Option<f64>,
    pub lag_s: Option<f64>,
    pub picks_10m: usize,
    pub error: Option<String>,
    /// The sentinel's active teleseismic detections after the last cycle.
    pub teleseisms: Vec<TeleDetection>,
}

/// One monitor (live or replay), its events and their files.
pub(crate) struct Track {
    /// `None` while its cycle runs on the worker.
    pub monitor: Option<Monitor>,
    /// The monitor's events as of its last cycle (kept while it is away).
    pub events: Vec<AutoEvent>,
    /// Events that have alerted (or count as having alerted).
    pub alerted: HashSet<String>,
    /// Each event's file, once written or read.
    pub paths: HashMap<String, PathBuf>,
    /// Deletions requested while `monitor` was running on the worker thread.
    pub pending_deletes: Vec<String>,
    pub stats: Stats,
    /// Each station's common end at the last cycle (for the debug log).
    pub ends: HashMap<String, Epoch>,
}

impl Track {
    fn new(monitor: Monitor) -> Self {
        Self {
            monitor: Some(monitor),
            events: Vec::new(),
            alerted: HashSet::new(),
            paths: HashMap::new(),
            pending_deletes: Vec::new(),
            stats: Stats::default(),
            ends: HashMap::new(),
        }
    }

    /// Removes automatic event `id` from memory, installs a rolling-window
    /// tombstone (or queues it if a cycle is currently running on the worker),
    /// and deletes its XML/JSON file on disk.
    pub fn delete_event(&mut self, id: &str) -> Result<bool, String> {
        let mut removed = false;
        if let Some(monitor) = self.monitor.as_mut() {
            if monitor.delete_event(id).is_some() {
                removed = true;
            }
        } else if !self.pending_deletes.iter().any(|x| x == id) {
            self.pending_deletes.push(id.to_string());
        }
        let before = self.events.len();
        self.events.retain(|e| e.id != id);
        if self.events.len() != before {
            removed = true;
        }
        self.alerted.remove(id);
        if let Some(path) = self.paths.remove(id) {
            removed = true;
            if let Err(err) = std::fs::remove_file(&path)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                return Err(format!("delete {}: {err}", path.display()));
            }
        }
        Ok(removed)
    }

    /// Logs a finished cycle on `qn_engine::monitor`: at `info`, each new
    /// teleseismic detection and each candidate taken for a teleseism's
    /// phases; at `debug`, what the pipeline did, how far behind `now` the data were, how far each
    /// station's common end (its picker cursor once picked) moved since the
    /// last cycle, and every located candidate with its likelihood verdict
    /// (LLR, magnitude estimate, top silent stations with their `Pdet`).
    /// Remembers the ends for the next one.
    pub fn log_cycle(&mut self, label: &str, now: Epoch, report: &StepReport, data: &CycleData) {
        for d in report
            .teleseisms
            .iter()
            .filter(|d| report.new_teleseisms.contains(&d.id))
        {
            log::info!(target: "qn_engine::monitor", "{label} {}", d.summary());
        }
        for r in &report.teleseismic_rejected {
            log::info!(target: "qn_engine::monitor", "{label} {}", r.summary());
        }
        if log::log_enabled!(target: "qn_engine::monitor", log::Level::Debug) {
            let lags: Vec<f64> = data.ends.iter().map(|(_, end)| now - end).collect();
            let q = |v: &[f64], q: f64| quantile(v, q).map_or("-".into(), |x| format!("{x:.1}"));
            log::debug!(
                target: "qn_engine::monitor",
                "{label} cycle at {}: {} instruments, {} picked, {} picks added, pool {}, {} ms; \
                 common end behind now min/median/max {}/{}/{} s over {} stations; \
                 channel latency p10/p50/p90/max {}/{}/{}/{} s over {} channels",
                qn_core::time::format_iso(now),
                report.instruments,
                report.instruments_picked,
                report.picks_added,
                report.pool,
                report.took.as_millis(),
                q(&lags, 0.0),
                q(&lags, 0.5),
                q(&lags, 1.0),
                lags.len(),
                q(&data.channel_lags, 0.1),
                q(&data.channel_lags, 0.5),
                q(&data.channel_lags, 0.9),
                q(&data.channel_lags, 1.0),
                data.channel_lags.len(),
            );
            let stations: Vec<String> = data
                .ends
                .iter()
                .map(|(station, end)| match self.ends.get(station) {
                    Some(prev) => format!("{station} {:.1} (+{:.1})", now - end, end - prev),
                    None => format!("{station} {:.1} (new)", now - end),
                })
                .collect();
            log::debug!(
                target: "qn_engine::monitor",
                "{label} ends behind now (+advance since the last cycle), s: {}",
                stations.join(", ")
            );
            for judgement in &report.judged {
                log::debug!(
                    target: "qn_engine::monitor",
                    "{label} candidate {}",
                    judgement.summary()
                );
            }
        }
        self.ends = data.ends.iter().cloned().collect();
    }

    /// The list entries of the events whose time is within 7 days of `now`,
    /// newest first.
    pub fn items(&self, now: Epoch) -> Vec<AutoEventItem> {
        let mut events: Vec<&AutoEvent> = self
            .events
            .iter()
            .filter(|e| event_time(e) >= now - AUTO_EVENTS_KEEP_S)
            .collect();
        events.sort_by(|a, b| event_time(b).total_cmp(&event_time(a)));
        events
            .into_iter()
            .filter_map(|e| auto_event_item(e, self.paths.get(&e.id).map(PathBuf::as_path)))
            .collect()
    }

    /// Events (not withdrawn) with an origin time since local midnight of `now`.
    fn events_today(&self, now: Epoch) -> usize {
        let midnight = local_midnight(now);
        self.events
            .iter()
            .filter(|e| e.status != EventStatus::Withdrawn)
            .filter(|e| {
                e.event
                    .origin
                    .as_ref()
                    .is_some_and(|o| o.hypo.time >= midnight)
            })
            .count()
    }

    /// Writes every change into `dir` (when there is one), refreshes the
    /// events from the monitor, and returns the alerts due at `threshold` and
    /// the write failures.
    pub fn apply(
        &mut self,
        changes: &[EventChange],
        dir: Option<&Path>,
        threshold: f64,
    ) -> (Vec<AutoEventItem>, Vec<String>) {
        let mut problems = Vec::new();
        for change in changes {
            let e = &change.event;
            if let Some(dir) = dir {
                let prev_path = self.paths.get(&e.id).cloned();
                let name = prev_path
                    .as_deref()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .filter(|n| n.ends_with(".xml"))
                    .map_or_else(|| auto_file_name(e), str::to_string);
                match write_auto_event(dir, &name, e) {
                    Ok(path) => {
                        if let Some(old) = prev_path
                            && old != path
                        {
                            let _ = std::fs::remove_file(old);
                        }
                        self.paths.insert(e.id.clone(), path);
                    }
                    Err(err) => problems.push(format!("automatic event {}: {err}", e.id)),
                }
            }
        }
        // A full copy, not the changes replayed onto the list: not every
        // change of the monitor's events reaches here as a change. A cycle
        // closes events (`Tracker::finalize`) before it associates, and when
        // association then fails the cycle's error carries no changes
        // (qn-pipeline `Monitor::step_with_control`); `Monitor::restore`
        // returns only the closings, not the events it added. The copy
        // costs about 0.2 ms for 100 events with 3500 picks.
        if let Some(monitor) = &self.monitor {
            self.events = monitor.events().to_vec();
        }
        let mut alerts = Vec::new();
        for change in changes {
            let e = &change.event;
            if e.status == EventStatus::Withdrawn || self.alerted.contains(&e.id) {
                continue;
            }
            let due = alert_magnitude(&e.event).is_some_and(|(value, _)| value >= threshold);
            if due
                && let Some(item) = auto_event_item(e, self.paths.get(&e.id).map(PathBuf::as_path))
            {
                self.alerted.insert(e.id.clone());
                alerts.push(item);
            }
        }
        (alerts, problems)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReplayPhase {
    Fetching,
    Running,
    Done,
}

/// A replay: its own monitor, data and clock.
pub(crate) struct Replay {
    pub generation: u64,
    pub t0: Epoch,
    pub t1: Epoch,
    pub speed: f64,
    pub step_s: f64,
    pub window_s: f64,
    pub phase: ReplayPhase,
    pub instruments: Vec<MonitorInstrument>,
    pub buffers: BTreeMap<Nslc, TraceBuffer>,
    /// The replay clock: `t0 + k · step_s` after `k` advances.
    pub now: Epoch,
    pub cycles: u64,
    /// When the clock last advanced.
    pub advanced_at: Option<Instant>,
    pub track: Track,
}

impl Replay {
    /// Whether the clock may advance: never while a cycle runs (the caller
    /// checks), and `step_s / speed` wall seconds after the last advance.
    pub fn due(&self) -> bool {
        self.phase == ReplayPhase::Running
            && self
                .advanced_at
                .is_none_or(|at| at.elapsed().as_secs_f64() >= self.step_s / self.speed)
    }

    /// The next cycle's time: `t0` first, then a step later each time.
    pub fn next_time(&self) -> Epoch {
        if self.cycles == 0 {
            self.t0
        } else {
            self.now + self.step_s
        }
    }

    /// Past the end and nothing open (or the hard stop after the window).
    pub fn finished(&self) -> bool {
        let open = self
            .track
            .events
            .iter()
            .any(|e| e.status == EventStatus::Open);
        (self.cycles > 0 && self.now >= self.t1 && !open)
            || self.next_time() > self.t1 + self.window_s + REPLAY_TAIL_STEPS * self.step_s
    }

    pub fn fill(&mut self, traces: Vec<Trace>) {
        for t in traces {
            self.buffers
                .entry(t.nslc.clone())
                .or_insert_with(|| TraceBuffer::new(None))
                .insert(t);
        }
    }
}

/// The cycle on the worker.
#[derive(Clone, Debug)]
pub(crate) struct InFlight {
    pub kind: CycleKind,
    /// The cycle's data, measured when it was handed over.
    pub data: CycleData,
    /// The cycle's monitor time.
    pub now: Epoch,
}

/// Everything the actor keeps for the monitor.
pub(crate) struct MonitorRuntime {
    pub settings: MonitorSettings,
    pub live: Track,
    /// The live monitor runs (cycles are scheduled).
    pub running: bool,
    /// Engine time the last live cycle finished.
    pub last_finish: Option<Epoch>,
    /// Next scheduled periodic cycle (`last_finish + step_s`, default +30 s).
    pub next_periodic_at: Option<Epoch>,
    /// Earliest time an STA-triggered cycle may start (`last_finish + 5 s`).
    pub earliest_trigger_at: Option<Epoch>,
    /// A streaming STA/LTA coincidence fired and awaits auto-locate.
    pub sta_pending: bool,
    /// Engine time from which the triggered cycle is due: when the data
    /// will have reached the time PhaseNet commits the trigger's picks
    /// ([`phasenet_commit_time`]); a cycle any earlier would not see them.
    pub sta_due_at: Option<Epoch>,
    /// Streaming vertical-channel STA/LTA detector over live SeedLink packets.
    pub sta: LiveStaDetector,
    /// Whether the startup FDSN backfill for the current source completed.
    pub backfilled: bool,
    /// True while a startup FDSN backfill is running on the monitor worker.
    pub backfilling: bool,
    pub backfill_seq: u64,
    /// Consecutive failed backfill attempts since the last reset.
    pub backfill_attempts: u8,
    /// The window changed while the live monitor was on the worker.
    pub rebuild: bool,
    pub in_flight: Option<InFlight>,
    pub replay: Option<Replay>,
    pub replay_seq: u64,
    pub sent: Option<MonitorView>,
    pub sent_at: Option<Instant>,
    /// Stations live and in all, and when they were counted. Cleared when
    /// the subscription or the exclusions change.
    pub counts: Option<(Instant, (usize, usize))>,
    pub sent_picks: Vec<MonitorPickItem>,
    pub sent_circles: Option<MonitorCirclesView>,
}

impl MonitorRuntime {
    pub fn new() -> Self {
        let settings = MonitorSettings::default();
        let monitor = new_monitor(&settings);
        Self {
            settings,
            live: Track::new(monitor),
            running: false,
            last_finish: None,
            next_periodic_at: None,
            earliest_trigger_at: None,
            sta_pending: false,
            sta_due_at: None,
            sta: LiveStaDetector::default(),
            backfilled: false,
            backfilling: false,
            backfill_seq: 0,
            backfill_attempts: 0,
            rebuild: false,
            in_flight: None,
            replay: None,
            replay_seq: 0,
            sent: None,
            sent_at: None,
            counts: None,
            sent_picks: Vec::new(),
            sent_circles: None,
        }
    }

    /// Resets live scheduling (used on start/stop).
    pub fn reset_schedule(&mut self) {
        self.last_finish = None;
        self.next_periodic_at = None;
        self.earliest_trigger_at = None;
        self.sta_pending = false;
        self.sta_due_at = None;
    }

    /// Resets startup backfill tracking (used when connecting to a new source).
    pub fn reset_backfill(&mut self) {
        self.backfilled = false;
        self.backfilling = false;
        self.backfill_seq = self.backfill_seq.wrapping_add(1);
        self.backfill_attempts = 0;
    }

    /// Feeds a live packet (arrived at engine time `now`) to the STA/LTA
    /// trigger; sets `sta_pending` on multi-station coincidence, due once
    /// the data reach the trigger's PhaseNet commit time: `now` plus how far
    /// that lies past this packet's end (the earliest pending trigger
    /// wins).
    pub fn observe_live(&mut self, trace: &Trace, now: Epoch) -> bool {
        // The detector only takes verticals: name the station for the
        // exclusion check only then.
        if !self.running || self.replay.is_some() || !trace.nslc.is_vertical() {
            return false;
        }
        let station = format!("{}.{}", trace.nslc.net, trace.nslc.sta);
        let excluded = self.settings.excludes(&station);
        if self.sta.observe(trace, excluded) {
            let wait = self
                .sta
                .fired_at
                .map(|t| phasenet_commit_time(t) - trace.end_exclusive())
                .filter(|w| w.is_finite())
                .unwrap_or(0.0)
                .max(0.0);
            let due = now + wait;
            self.sta_due_at = Some(match self.sta_due_at {
                Some(t) if self.sta_pending && t <= due => t,
                _ => due,
            });
            self.sta_pending = true;
            return true;
        }
        false
    }

    /// Whether a live auto-locate cycle should start at `now`:
    /// - immediately on the first cycle after start (`next_periodic_at` is `None`);
    /// - every `step_s` (default 30 s) after the previous cycle finished;
    /// - earlier when STA/LTA triggered (`sta_pending`), once its data are
    ///   in (`sta_due_at`), respecting the minimum 5 s interval
    ///   (`earliest_trigger_at`).
    pub fn live_due(&self, now: Epoch) -> bool {
        if !self.running || self.in_flight.is_some() || self.backfilling || !now.is_finite() {
            return false;
        }
        match self.next_periodic_at {
            None => true,
            Some(periodic) if now >= periodic => true,
            Some(_) => {
                self.sta_pending
                    && self.earliest_trigger_at.is_none_or(|t| now >= t)
                    && self.sta_due_at.is_none_or(|t| now >= t)
            }
        }
    }

    /// Records live cycle completion: defers the next periodic cycle by
    /// `step_s` (30 s) and enforces at least 5 s before the next STA trigger.
    pub fn note_live_finished(&mut self, finished_at: Epoch) {
        if !finished_at.is_finite() {
            return;
        }
        self.last_finish = Some(finished_at);
        self.reschedule_from_settings();
    }

    /// Recomputes `next_periodic_at` and `earliest_trigger_at` after
    /// `settings.step_s` changes or a live cycle finishes.
    pub fn reschedule_from_settings(&mut self) {
        let Some(finished_at) = self.last_finish else {
            return;
        };
        let step = self.settings.step_s;
        let min_gap = step.min(MONITOR_MIN_INTERVAL_S);
        self.next_periodic_at = Some(finished_at + step);
        self.earliest_trigger_at = Some(finished_at + min_gap);
    }

    /// Reads back the last 7 days from `auto_dir` and restores them at
    /// `now`: open events older than the window become final (their files
    /// are rewritten), and every event read back counts as alerted.
    pub fn restore(&mut self, auto_dir: Option<&Path>, now: Epoch) -> Vec<String> {
        let Some(dir) = auto_dir else {
            return Vec::new();
        };
        let (read, mut problems) = read_auto_events(dir, now - AUTO_EVENTS_KEEP_S);
        if read.is_empty() {
            return problems;
        }
        let mut events = Vec::with_capacity(read.len());
        for (e, path) in read {
            self.live.alerted.insert(e.id.clone());
            self.live.paths.insert(e.id.clone(), path);
            events.push(e);
        }
        let Some(monitor) = self.live.monitor.as_mut() else {
            return problems;
        };
        let changes = monitor.restore(events, now);
        let threshold = self.settings.notify_magnitude;
        let (_, written) = self.live.apply(&changes, Some(dir), threshold);
        problems.extend(written);
        problems
    }

    /// Rebuilds the live monitor with the current settings, keeping its
    /// events (restored at `now`; open ones older than the new window become
    /// final). The pick pool and cursors start afresh: the next cycle picks
    /// the whole window again. Returns the changes to persist.
    pub fn rebuild_live(&mut self, now: Epoch) -> Vec<EventChange> {
        let Some(old) = self.live.monitor.take() else {
            self.rebuild = true;
            return Vec::new();
        };
        self.rebuild = false;
        let mut monitor = new_monitor(&self.settings);
        let changes = monitor.restore(old.events().to_vec(), now);
        self.live.monitor = Some(monitor);
        changes
    }

    /// The track the notices show: the replay's while one is set.
    pub fn shown(&self) -> &Track {
        self.replay.as_ref().map_or(&self.live, |r| &r.track)
    }

    /// The automatic event `id`: the shown list first, then the other.
    pub fn find(&self, id: &str) -> Option<&AutoEvent> {
        let other = if self.replay.is_some() {
            Some(&self.live)
        } else {
            None
        };
        std::iter::once(self.shown())
            .chain(other)
            .find_map(|t| t.events.iter().find(|e| e.id == id))
    }

    /// The monitor clock: the replay's, else the engine's.
    pub fn clock(&self, engine_now: Epoch) -> Epoch {
        self.replay.as_ref().map_or(engine_now, |r| r.now)
    }

    /// The `monitor` notice for `stations_live` of `stations_total`.
    pub fn view(
        &self,
        engine_now: Epoch,
        stations_live: usize,
        stations_total: usize,
    ) -> MonitorView {
        let now = self.clock(engine_now);
        let track = self.shown();
        let stats = &track.stats;
        let state = match &self.replay {
            Some(r) => match r.phase {
                ReplayPhase::Done if stats.error.is_some() => MonitorState::Error,
                ReplayPhase::Done => MonitorState::Stopped,
                ReplayPhase::Fetching => MonitorState::Running,
                ReplayPhase::Running => active_state(stats, stations_live),
            },
            None if !self.running => MonitorState::Stopped,
            None => active_state(stats, stations_live),
        };
        let busy = match &self.replay {
            Some(r) => {
                r.phase == ReplayPhase::Fetching
                    || self
                        .in_flight
                        .as_ref()
                        .is_some_and(|f| f.kind == CycleKind::Replay(r.generation))
            }
            None => {
                self.running
                    && (self.backfilling
                        || self
                            .in_flight
                            .as_ref()
                            .is_some_and(|f| f.kind == CycleKind::Live))
            }
        };
        MonitorView {
            state,
            busy,
            stations_live,
            stations_total,
            last_cycle_at: stats.last_cycle_at,
            cycle_ms: stats.cycle_ms,
            lag_s: stats.lag_s,
            picks_10m: stats.picks_10m,
            events_today: track.events_today(now),
            error: stats.error.clone(),
            teleseisms: stats.teleseisms.iter().map(TeleseismItem::from).collect(),
            replay: self.replay.as_ref().map(|r| ReplayView {
                t0: r.t0,
                t1: r.t1,
                now: r.now,
            }),
        }
    }
}

fn active_state(stats: &Stats, stations_live: usize) -> MonitorState {
    if stats.error.is_some() {
        MonitorState::Error
    } else if stations_live < MONITOR_MIN_STATIONS {
        MonitorState::NoData
    } else {
        MonitorState::Running
    }
}

/// A monitor for validated `settings`. Settings are validated before they
/// are stored, so the pipeline accepts them; the defaults are the fallback.
pub(crate) fn new_monitor(settings: &MonitorSettings) -> Monitor {
    let mut monitor = Monitor::new(monitor_config(settings)).unwrap_or_else(|_| {
        Monitor::new(MonitorConfig::default()).expect("the default monitor config is valid")
    });
    monitor.set_gf_store_path(crate::assets::gf_store_path(None));
    monitor.set_global_travel_times(crate::assets::global_travel_times(
        qn_velocity::BundledModel::with_role(qn_velocity::Role::Teleseism),
    ));
    monitor
}

/// A new replay of `instruments` over `[t0, t1]` at `speed`.
pub(crate) fn new_replay(
    generation: u64,
    settings: &MonitorSettings,
    instruments: Vec<MonitorInstrument>,
    (t0, t1, speed): (Epoch, Epoch, f64),
) -> Replay {
    Replay {
        generation,
        t0,
        t1,
        speed,
        step_s: settings.step_s,
        window_s: settings.window_s,
        phase: ReplayPhase::Fetching,
        instruments,
        buffers: BTreeMap::new(),
        now: t0,
        cycles: 0,
        advanced_at: None,
        track: Track::new(new_monitor(settings)),
    }
}

/// The dataselect requests of a replay: every channel of `instruments` over
/// `[t0 − window_s − 30 s, t1]`, in chunks.
pub(crate) fn replay_requests(
    instruments: &[MonitorInstrument],
    t0: Epoch,
    t1: Epoch,
    window_s: f64,
) -> Vec<Vec<DataRequest>> {
    let start = t0 - window_s - PICK_LEAD_S;
    let all: Vec<DataRequest> = instruments
        .iter()
        .flat_map(|i| i.channels.iter())
        .map(|n| DataRequest::from_nslc(n, start, t1))
        .collect();
    all.chunks(REPLAY_CHUNK)
        .map(<[DataRequest]>::to_vec)
        .collect()
}

/// `pool` picks in `[now − 10 min, now]`.
pub(crate) fn recent_picks(monitor: &Monitor, now: Epoch) -> usize {
    monitor.pool().within(now - PICKS_RECENT_S, now).len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{Hypocenter, Magnitude, Origin, Phase, Pick};

    fn temp_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "qn-engine-monitor-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn magnitude(kind: MagType, value: f64) -> Magnitude {
        Magnitude {
            mag_type: kind,
            value,
            uncertainty: f64::NAN,
            station_magnitudes: Vec::new(),
        }
    }

    const T0: f64 = 1_790_000_000.0;

    fn auto(id: &str, t: f64, status: EventStatus) -> AutoEvent {
        let picks = ["A", "B", "B", "C"]
            .iter()
            .enumerate()
            .map(|(k, sta)| {
                let phase = if k == 2 { Phase::S } else { Phase::P };
                Pick::manual(Nslc::new("TW", sta, "", "BHZ"), phase, t + 5.0 + k as f64)
            })
            .collect();
        AutoEvent {
            id: id.into(),
            status,
            revision: 2,
            created_at: t + 60.0,
            updated_at: t + 75.0,
            event: Event {
                id: id.into(),
                picks,
                origin: Some(Origin {
                    hypo: Hypocenter {
                        time: t,
                        lat: 23.8,
                        lon: 121.6,
                        depth_km: 12.0,
                    },
                    rms: 0.2,
                    quality: 'B',
                    ..Default::default()
                }),
                magnitudes: vec![magnitude(MagType::Mw, 3.9), magnitude(MagType::ML, 3.4)],
                cmt: None,
                wphase: None,
                comment: String::new(),
                detection: None,
            },
            revisions: Vec::new(),
        }
    }

    /// A burst of changes sends the first at once and the rest at the scan's
    /// pace, each as the rows then are: a new state after the short time,
    /// whichever call comes then. What is held back when the picking ends
    /// goes out with its last change.
    #[test]
    fn scans_go_out_at_one_pace_and_end_with_the_final_rows() {
        let trace = |sta: &str| Trace::new(Nslc::new("TW", sta, "", "HHZ"), T0, 1.0, vec![0.0; 60]);
        let traces: Vec<Trace> = ["YULB", "NACB", "SSLB", "TWGB"].map(trace).into();
        let (tx, rx) = crossbeam_channel::unbounded();
        let scan = ScanRows::new(CycleKind::Live, T0 + 60.0, &traces, &tx);
        let set = |sta: &str, state: RowState, t: Option<Epoch>| {
            scan.update(&StationId::new("TW", sta), |row| {
                row.state = state;
                row.t = t;
            });
        };
        let sent = || -> Vec<Vec<(String, RowState, Option<Epoch>)>> {
            rx.try_iter()
                .map(|out| match out {
                    MonitorOutcome::Scan { scan, .. } => scan
                        .rows
                        .into_iter()
                        .map(|r| (r.station, r.state, r.t))
                        .collect(),
                    _ => panic!("only scans"),
                })
                .collect()
        };
        let rows =
            |states: [(RowState, Option<Epoch>); 4]| -> Vec<(String, RowState, Option<Epoch>)> {
                ["TW.NACB", "TW.SSLB", "TW.TWGB", "TW.YULB"]
                    .into_iter()
                    .zip(states)
                    .map(|(code, (state, t))| (code.to_string(), state, t))
                    .collect()
            };
        use RowState::{Done, Running, Waiting};
        let waiting = (Waiting, None);

        let burst = Instant::now();
        set("NACB", Running, None);
        assert_eq!(
            sent(),
            [rows([(Running, None), waiting, waiting, waiting])],
            "the first change goes at once"
        );
        for k in 0..50 {
            set("SSLB", Running, Some(T0 + f64::from(k)));
        }
        set("XXXX", Running, None);
        // On a machine that stalls here the pace is due, and sends are right.
        if burst.elapsed() < SCAN_STATE {
            assert_eq!(sent(), Vec::<Vec<_>>::new(), "held back inside the pace");
        }
        std::thread::sleep(SCAN_STATE);
        set("NACB", Done, None);
        let done = (Done, None);
        let due = rows([done, (Running, Some(T0 + 49.0)), waiting, waiting]);
        assert_eq!(sent().last(), Some(&due), "with everything held back");
        std::thread::sleep(SCAN_POSITION);
        let last = Instant::now();
        set("SSLB", Running, Some(T0 + 50.0));
        let due = rows([done, (Running, Some(T0 + 50.0)), waiting, waiting]);
        assert_eq!(sent(), [due], "a position alone, after its longer pace");

        set("TWGB", Running, None);
        let held = last.elapsed() < SCAN_STATE;
        std::thread::sleep(SCAN_STATE);
        set("SSLB", Running, Some(T0 + 51.0));
        if held && last.elapsed() < SCAN_POSITION {
            let moved = (Running, Some(T0 + 51.0));
            let due = rows([done, moved, (Running, None), waiting]);
            assert_eq!(sent(), [due], "a new state goes with the next position");
        }

        // One station has no new window: it waits, and does not hold the end.
        set("SSLB", Done, None);
        set("TWGB", Done, None);
        assert_eq!(
            sent().last(),
            Some(&rows([done, done, done, waiting])),
            "the last change goes at once"
        );
    }

    #[test]
    fn settings_default_validate_and_exclude() {
        let s = MonitorSettings::default();
        assert_eq!(
            (s.step_s, s.window_s, s.notify_magnitude),
            (30.0, 300.0, 3.0)
        );
        assert!(s.sound && s.autostart && s.exclude.is_empty());
        assert!(s.validate().is_ok());
        for bad in [
            MonitorSettings {
                step_s: 0.5,
                ..s.clone()
            },
            MonitorSettings {
                window_s: f64::NAN,
                ..s.clone()
            },
            MonitorSettings {
                notify_magnitude: f64::INFINITY,
                ..s.clone()
            },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
        let s = MonitorSettings {
            exclude: vec![" tw.nacb ".into()],
            ..s
        };
        assert!(s.excludes("TW.NACB"));
        assert!(!s.excludes("TW.SSLB"));
        // The page's JSON, field for field.
        let parsed: MonitorSettings = serde_json::from_str(
            r#"{"step_s":10,"window_s":300,"notify_magnitude":2.5,"sound":true,"autostart":true,"exclude":["TW.KMNB"]}"#,
        )
        .unwrap();
        assert_eq!(parsed.window_s, 300.0);
        assert_eq!(parsed.exclude, ["TW.KMNB"]);
        assert!(serde_json::from_str::<MonitorSettings>(r#"{"step_s":10}"#).is_err());
    }

    #[test]
    fn replay_requests_are_checked() {
        assert!(validate_replay(0.0, 60.0, 20.0).is_ok());
        assert!(validate_replay(60.0, 0.0, 20.0).is_err());
        assert!(validate_replay(0.0, f64::NAN, 20.0).is_err());
        assert!(validate_replay(0.0, 7.0 * 3600.0, 20.0).is_err());
        assert!(validate_replay(0.0, 60.0, 0.0).is_err());
        assert!(validate_replay(0.0, 60.0, f64::INFINITY).is_err());
    }

    #[test]
    fn config_follows_the_settings() {
        let s = MonitorSettings {
            step_s: 10.0,
            window_s: 900.0,
            ..MonitorSettings::default()
        };
        let c = monitor_config(&s);
        assert_eq!((c.step_s, c.window_s, c.pool_keep_s), (10.0, 900.0, 900.0));
        assert!(!c.pick.keep_curves);
        assert!(c.magnitude.is_some());
        assert!(c.validate().is_ok());
        let c = monitor_config(&MonitorSettings::default());
        assert_eq!((c.step_s, c.window_s, c.pool_keep_s), (30.0, 300.0, 600.0));
        assert_eq!(new_monitor(&s).config().window_s, 900.0);
    }

    #[test]
    fn instruments_need_a_vertical_once_per_station_most_horizontals_first() {
        let n = |sta: &str, loc: &str, cha: &str| Nslc::new("TW", sta, loc, cha);
        let streams = vec![
            n("A", "", "BHZ"),
            n("A", "", "BHN"),
            n("A", "", "BHE"),
            n("A", "10", "HHZ"),
            n("A", "10", "HHN"),
            n("A", "10", "HHE"),
            n("B", "", "BHZ"),
            n("B", "", "BHN"),
            Nslc::new("IU", "TATO", "00", "BH1"),
            Nslc::new("IU", "TATO", "00", "BH2"),
            Nslc::new("IU", "TATO", "00", "BHZ"),
            n("C", "", "BHZ"),
            n("C", "", "BHN"),
            n("C", "", "BHE"),
            n("V", "", "SHZ"),
            n("X", "", "BHN"),
            n("X", "", "BHE"),
        ];
        let all = monitor_instruments(&streams, &MonitorSettings::default());
        let names: Vec<&str> = all.iter().map(|i| i.station.as_str()).collect();
        // B (one horizontal) and V (vertical-only) are picked too; X has no
        // vertical.
        assert_eq!(names, ["IU.TATO", "TW.A", "TW.B", "TW.C", "TW.V"]);
        assert_eq!(all[0].channels[0].cha, "BHZ");
        assert_eq!(all[0].channels[1].cha, "BH1");
        assert_eq!(
            all[1].channels[0].loc, "",
            "the first instrument in code order"
        );
        assert_eq!(all[2].channels, [n("B", "", "BHZ"), n("B", "", "BHN")]);
        assert_eq!(all[4].channels, [n("V", "", "SHZ")]);
        let settings = MonitorSettings {
            exclude: vec!["TW.A".into()],
            ..MonitorSettings::default()
        };
        let some = monitor_instruments(&streams, &settings);
        assert_eq!(some.len(), 4);
        assert!(some.iter().all(|i| i.station != "TW.A"));
        // A station's first group without horizontals does not take its
        // place: the first complete one does.
        let later = vec![
            n("D", "", "BHZ"),
            n("D", "10", "HHZ"),
            n("D", "10", "HH1"),
            n("D", "10", "HH2"),
            n("D", "20", "HHZ"),
            n("D", "20", "HHN"),
            n("D", "20", "HHE"),
        ];
        let d = monitor_instruments(&later, &MonitorSettings::default());
        assert_eq!(d.len(), 1);
        assert_eq!(
            d[0].channels,
            [
                n("D", "10", "HHZ"),
                n("D", "10", "HH1"),
                n("D", "10", "HH2")
            ]
        );
        // A vertical-only station is live while its vertical has data.
        let v = monitor_instruments(&[n("V", "", "SHZ")], &MonitorSettings::default());
        let mut buf = TraceBuffer::new(None);
        buf.insert_dedup(Trace::new(n("V", "", "SHZ"), 1000.0, 10.0, vec![0.0; 100]));
        let get = |c: &Nslc| (c == &n("V", "", "SHZ")).then_some(&buf);
        assert_eq!(live_count(&v, 1050.0, 60.0, get), 1);
        let traces = cycle_traces(&v, 1050.0, 300.0, get);
        assert_eq!(traces.len(), 1);
        let data = CycleData::measure(&v, &traces, 1050.0);
        assert_eq!(data.ends, vec![("TW.V".to_string(), 1010.0)]);
    }

    #[test]
    fn cycle_data_take_each_station_at_its_slowest_component() {
        let a = bh_instrument("A");
        let b = bh_instrument("B");
        let c = bh_instrument("C");
        let now = 1000.0;
        let tr = |n: &Nslc, end: f64| {
            Trace::new(
                n.clone(),
                700.0,
                10.0,
                vec![0.0; ((end - 700.0) * 10.0).round() as usize],
            )
        };
        let mut traces = vec![
            // A: Z 50 s behind, N 62 s, E 70 s, and an older segment of E.
            tr(&a.channels[0], 950.0),
            tr(&a.channels[1], 938.0),
            Trace::new(a.channels[2].clone(), 600.0, 10.0, vec![0.0; 100]),
            tr(&a.channels[2], 930.0),
            // B: all 60 s behind.
            tr(&b.channels[0], 940.0),
            tr(&b.channels[1], 940.0),
            tr(&b.channels[2], 940.0),
            // C: no E at all.
            tr(&c.channels[0], 990.0),
            tr(&c.channels[1], 990.0),
        ];
        traces.push(Trace::new(
            Nslc::new("TW", "Z", "", "BHZ"),
            700.0,
            10.0,
            vec![0.0; 10],
        ));
        let data = CycleData::measure(&[a, b, c], &traces, now);
        assert_eq!(
            data.ends,
            vec![("TW.A".to_string(), 930.0), ("TW.B".to_string(), 940.0)]
        );
        // 8 channels with data (C's two included), not the one outside.
        let mut lags = data.channel_lags.clone();
        lags.sort_by(f64::total_cmp);
        assert_eq!(lags, vec![10.0, 10.0, 50.0, 60.0, 60.0, 60.0, 62.0, 70.0]);
        // The median of 930 and 940; not the freshest channel (10 s behind).
        assert_eq!(data.median_end(), Some(935.0));
        assert_eq!(quantile(&[3.0, 1.0, 2.0], 0.5), Some(2.0));
        assert_eq!(quantile(&[1.0, 2.0, 3.0, 4.0], 0.5), Some(2.5));
        assert_eq!(quantile(&[1.0, 2.0, 3.0, 4.0], 1.0), Some(4.0));
        assert_eq!(quantile(&[1.0, 2.0, 3.0, 4.0], 0.0), Some(1.0));
        assert_eq!(quantile(&[f64::NAN], 0.5), None);
        assert_eq!(quantile(&[], 0.5), None);
    }

    fn bh_instrument(sta: &str) -> MonitorInstrument {
        let channels = ["BHZ", "BHN", "BHE"].map(|cha| Nslc::new("TW", sta, "", cha));
        let mut v = monitor_instruments(&channels, &MonitorSettings::default());
        assert_eq!(v.len(), 1);
        v.remove(0)
    }

    #[test]
    fn live_count_and_cycle_data_use_the_buffers() {
        let inst = monitor_instruments(
            &[
                Nslc::new("TW", "A", "", "BHZ"),
                Nslc::new("TW", "A", "", "BHN"),
                Nslc::new("TW", "A", "", "BHE"),
            ],
            &MonitorSettings::default(),
        );
        let mut buffers: BTreeMap<Nslc, TraceBuffer> = BTreeMap::new();
        for n in &inst[0].channels {
            let mut b = TraceBuffer::new(None);
            b.insert(Trace::new(n.clone(), 1000.0, 10.0, vec![1.0; 1000]));
            buffers.insert(n.clone(), b);
        }
        let get = |n: &Nslc| buffers.get(n);
        assert!(has_data(&buffers[&inst[0].channels[0]], 1050.0, 1060.0));
        assert!(!has_data(&buffers[&inst[0].channels[0]], 1200.0, 1300.0));
        // The data end at 1100.
        assert_eq!(live_count(&inst, 1150.0, 60.0, get), 1);
        assert_eq!(live_count(&inst, 1161.0, 60.0, get), 0, "61 s old");
        assert_eq!(live_count(&inst, 1161.0, 180.0, get), 1, "within the grace");
        assert_eq!(live_count(&inst, 1281.0, 180.0, get), 0, "stopped");
        assert_eq!(live_count(&inst, 990.0, 180.0, get), 0, "no data yet");
        let traces = cycle_traces(&inst, 1080.0, 40.0, get);
        assert_eq!(traces.len(), 3);
        assert!((traces[0].start - 1000.0).abs() < 1e-9);
        let data = CycleData::measure(&inst, &traces, 1080.0);
        assert_eq!(data.ends.len(), 1);
        assert!((data.median_end().unwrap() - 1080.1).abs() < 1e-6);
        let traces = cycle_traces(&inst, 1100.0, 0.0, get);
        assert!(
            (traces[0].start - 1040.0).abs() < 1e-9,
            "window + lead + margin"
        );
        assert_eq!(CycleData::measure(&inst, &[], 1100.0), CycleData::default());
        let chunks = replay_requests(&inst, 2000.0, 2100.0, 240.0);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].len(), 3);
        assert!((chunks[0][0].start - 1730.0).abs() < 1e-9);
        assert!((chunks[0][0].end - 2100.0).abs() < 1e-9);
    }

    /// The alert and the list take the headline magnitude: ML before Mw,
    /// Mw before an Mwp of 6.5 or more from four stations, which comes when
    /// neither was determined; nothing without a finite one.
    #[test]
    fn alert_magnitude_is_the_headline() {
        let mut e = auto("x", T0, EventStatus::Open).event;
        assert_eq!(alert_magnitude(&e), Some((3.4, MagType::ML)));
        e.magnitudes[1].value = f64::NAN;
        assert_eq!(alert_magnitude(&e), Some((3.9, MagType::Mw)));
        let mut mwp = magnitude(MagType::Mwp, 6.8);
        mwp.station_magnitudes = (0..4)
            .map(|i| qn_core::StationMagnitude {
                station: StationId::new("IU", &format!("S{i}")),
                channel: "BHZ".into(),
                mag_type: MagType::Mwp,
                value: 6.8,
                amplitude: f64::NAN,
                period: None,
                distance_km: 5_000.0,
                used: true,
            })
            .collect();
        e.magnitudes.push(mwp);
        assert_eq!(alert_magnitude(&e), Some((3.9, MagType::Mw)));
        e.magnitudes[0].value = f64::NAN;
        assert_eq!(alert_magnitude(&e), Some((6.8, MagType::Mwp)));
        assert_eq!(headline_stations(&e), ["IU.S0", "IU.S1", "IU.S2", "IU.S3"]);
        e.magnitudes.clear();
        assert_eq!(alert_magnitude(&e), None);
        assert!(headline_stations(&e).is_empty());
    }

    /// The list's magnitude says when it is only a lower bound.
    #[test]
    fn item_magnitude_flags_a_saturated_value() {
        let mut a = auto("x", T0, EventStatus::Open);
        let item = auto_event_item(&a, None).unwrap();
        let mag = item.magnitude.unwrap();
        assert_eq!((mag.mag_type.as_str(), mag.lower_bound), ("ML", false));
        a.event.magnitudes[1].value = 6.6;
        let mag = auto_event_item(&a, None).unwrap().magnitude.unwrap();
        assert_eq!((mag.value, mag.lower_bound), (6.6, true));
        let v = serde_json::to_value(&mag).unwrap();
        assert_eq!(v["lower_bound"], true);
        assert_eq!(v["type"], "ML");
    }

    #[test]
    fn item_has_the_contract_fields() {
        let a = auto("20260928182045.10", T0, EventStatus::Open);
        let item = auto_event_item(&a, Some(Path::new("/x/auto/a.xml"))).unwrap();
        assert_eq!(item.stations, 3);
        assert_eq!(item.picks, 4);
        let v = serde_json::to_value(&item).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "created_at",
                "id",
                "magnitude",
                "origin",
                "path",
                "picks",
                "place",
                "revision",
                "stations",
                "status",
                "updated_at"
            ]
        );
        assert_eq!(v["status"], "open");
        assert_eq!(v["magnitude"]["type"], "ML");
        assert_eq!(v["magnitude"]["value"], 3.4);
        assert_eq!(v["origin"]["quality"], "B");
        assert!(v["place"].is_null());
        assert_eq!(v["path"], "/x/auto/a.xml");
        let mut o: Vec<&str> = v["origin"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        o.sort_unstable();
        assert_eq!(
            o,
            [
                "depth_fixed",
                "depth_km",
                "depth_source",
                "lat",
                "lon",
                "quality",
                "rms",
                "time"
            ]
        );
        let mut bare = a.clone();
        bare.event.origin.as_mut().unwrap().rms = f64::NAN;
        bare.event.origin.as_mut().unwrap().quality = '\0';
        bare.event.magnitudes.clear();
        let v = serde_json::to_value(auto_event_item(&bare, None).unwrap()).unwrap();
        assert!(v["origin"]["rms"].is_null() && v["origin"]["quality"].is_null());
        assert!(v["magnitude"].is_null() && v["path"].is_null());
        bare.event.origin = None;
        assert!(auto_event_item(&bare, None).is_none());
    }

    #[test]
    fn local_midnight_starts_the_local_day() {
        use chrono::Timelike;
        for t in [T0, T0 + 12_345.0, T0 + 86_399.0, 1_700_000_000.5] {
            let m = local_midnight(t);
            assert!(m <= t && t - m < 90_000.0, "{t} {m}");
            let local = Local.timestamp_opt(m as i64, 0).earliest().unwrap();
            assert_eq!(
                local.date_naive(),
                Local
                    .timestamp_opt(t as i64, 0)
                    .earliest()
                    .unwrap()
                    .date_naive()
            );
            assert!(local.num_seconds_from_midnight() < 3600);
            assert_eq!(local_midnight(m), m);
        }
        assert!(local_midnight(f64::NAN).is_nan());
    }

    #[test]
    fn file_names_come_from_the_id() {
        let a = auto("20260928182045.10", T0, EventStatus::Open);
        assert_eq!(auto_file_name(&a), "20260928T182045Z_20260928182045.10.xml");
        let mut b = a.clone();
        b.id = "odd/id".into();
        let name = auto_file_name(&b);
        assert!(name.ends_with("_odd_id.xml"), "{name}");
        assert!(name.starts_with(&qn_core::time::format(T0, "%Y%m%dT%H%M%SZ")));
        assert_eq!(id_time("2026092818204"), None);
        assert_eq!(id_time("2026x928182045"), None);
    }

    #[test]
    fn files_round_trip_and_old_and_non_xml_ones_are_skipped() {
        let dir = temp_dir("files");
        let a = auto("20260928182045.10", T0, EventStatus::Final);
        let b = auto("old", T0 - 8.0 * 86_400.0, EventStatus::Final);
        let pa = write_auto_event(&dir, &auto_file_name(&a), &a).unwrap();
        write_auto_event(&dir, &auto_file_name(&b), &b).unwrap();
        // Only QuakeML is read: any other file is neither listed nor a problem.
        std::fs::write(dir.join("20260928T183500Z_20260928183500.00.json"), "{}").unwrap();
        std::fs::write(dir.join("broken.xml"), "<q:quakeml><unclosed>").unwrap();
        std::fs::create_dir_all(dir.join("replay")).unwrap();
        let (read, problems) = read_auto_events(&dir, T0 - AUTO_EVENTS_KEEP_S);
        assert_eq!(read.len(), 1);
        assert_eq!(
            auto_event_xml(&read[0].0),
            auto_event_xml(&a),
            "read back XML as written"
        );
        assert_eq!(read[0].1, pa);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("broken.xml"), "{problems:?}");
        let (none, _) = read_auto_events(&dir.join("missing"), 0.0);
        assert!(none.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Exact text of a value, NaN included: `Debug` prints every float in
    /// its shortest round-trip form, so equal text is equal bits.
    fn exact<T: std::fmt::Debug>(value: &T) -> String {
        format!("{value:?}")
    }

    #[test]
    fn a_stored_event_is_found_by_id_exactly_as_the_writer_wrote_it() {
        let dir = temp_dir("find");
        let replay = dir.join("replay");
        let mut a = auto("20260928182045.10", T0, EventStatus::Final);
        a.event.picks[1].uncertainty = f64::NAN;
        a.event.picks[1].polarity = qn_core::Polarity::Up;
        a.event.picks[2].source = PickSource::Ml(PhaseNet::MODEL_NAME.into());
        a.event.picks[2].weight = 2;
        {
            let origin = a.event.origin.as_mut().unwrap();
            origin.erh_km = 1.25;
            origin.erz_km = 2.5;
            origin.gap_deg = 96.0;
            origin.quality_fit = 'A';
            origin.quality_geometry = 'B';
        }
        let path = write_auto_event(&dir, &auto_file_name(&a), &a).unwrap();
        let (back, from) = find_auto_event(&[&dir, &replay], &a.id).unwrap();
        assert_eq!(from, path);
        assert_eq!(exact(&back.event.picks), exact(&a.event.picks));
        assert_eq!(exact(&back.event.origin), exact(&a.event.origin));
        assert_eq!(exact(&back.event.magnitudes), exact(&a.event.magnitudes));
        assert_eq!(
            (back.id.as_str(), back.status, back.revision),
            (a.id.as_str(), a.status, a.revision)
        );

        // A later revision under another name for the same id wins, as at
        // startup; a file named alike for another id is not it.
        let mut newer = a.clone();
        newer.revision = 5;
        newer.event.origin.as_mut().unwrap().hypo.depth_km = 15.0;
        let newer_path = write_auto_event(&dir, "20260928T182100Z_20260928182045.10.xml", &newer)
            .expect("written");
        let other = auto("x_20260928182045.10", T0, EventStatus::Final);
        write_auto_event(&dir, &auto_file_name(&other), &other).unwrap();
        let (back, from) = find_auto_event(&[&dir, &replay], &a.id).unwrap();
        assert_eq!((back.revision, from), (5, newer_path));
        assert_eq!(exact(&back.event.origin), exact(&newer.event.origin));

        // A replay's event is found in the next folder; the live one first.
        let replayed = auto("20260928190000.00", T0 + 2000.0, EventStatus::Final);
        let mut shadow = a.clone();
        shadow.revision = 9;
        write_auto_event(&replay, &auto_file_name(&replayed), &replayed).unwrap();
        write_auto_event(&replay, &auto_file_name(&shadow), &shadow).unwrap();
        let (back, _) = find_auto_event(&[&dir, &replay], &replayed.id).unwrap();
        assert_eq!(exact(&back.event.picks), exact(&replayed.event.picks));
        let (back, _) = find_auto_event(&[&dir, &replay], &a.id).unwrap();
        assert_eq!(back.revision, 5, "the live folder first");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_or_broken_stored_event_is_a_clear_error() {
        let dir = temp_dir("find-errors");
        let missing = find_auto_event(&[&dir, &dir.join("replay")], "20260928182045.10")
            .expect_err("no folder");
        assert!(matches!(missing, AutoEventFileError::NotFound { .. }));
        assert_eq!(
            missing.to_string(),
            "no automatic event 20260928182045.10 in the events folder"
        );

        std::fs::create_dir_all(&dir).unwrap();
        let broken = dir.join("20260928T182045Z_20260928182045.10.xml");
        std::fs::write(&broken, "<q:quakeml><unclosed>").unwrap();
        let err = find_auto_event(&[&dir], "20260928182045.10").expect_err("broken");
        assert!(matches!(err, AutoEventFileError::Parse { .. }), "{err:?}");
        assert_eq!(
            err.to_string(),
            format!(
                "{}: unsupported document: unclosed XML element <unclosed>",
                broken.display()
            )
        );
        // Not text at all.
        let binary = dir.join("20260928T182046Z_20260928182046.00.xml");
        std::fs::write(&binary, [0xff, 0xfe, 0x00]).unwrap();
        let err = find_auto_event(&[&dir], "20260928182046.00").expect_err("binary");
        assert!(matches!(err, AutoEventFileError::Read { .. }), "{err:?}");
        assert!(
            err.to_string()
                .starts_with(&format!("{}: ", binary.display())),
            "{err}"
        );
        // A good file for the id wins over a broken one; a broken file in
        // the first folder is the answer, not a replay's event.
        let a = auto("20260928182045.10", T0, EventStatus::Final);
        let replay = dir.join("replay");
        write_auto_event(&replay, &auto_file_name(&a), &a).unwrap();
        let err = find_auto_event(&[&dir, &replay], &a.id).expect_err("broken first");
        assert!(matches!(err, AutoEventFileError::Parse { .. }), "{err:?}");
        write_auto_event(&dir, "20260928T182100Z_20260928182045.10.xml", &a).unwrap();
        let (back, _) = find_auto_event(&[&dir, &replay], &a.id).unwrap();
        assert_eq!(exact(&back.event.picks), exact(&a.event.picks));
        // Hidden files and folders named alike are skipped.
        let b = auto("20260928183000.00", T0 + 900.0, EventStatus::Final);
        write_auto_event(&dir, &format!(".{}", auto_file_name(&b)), &b).unwrap();
        std::fs::create_dir_all(dir.join(auto_file_name(&b))).unwrap();
        assert!(matches!(
            find_auto_event(&[&dir], &b.id),
            Err(AutoEventFileError::NotFound { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_finalizes_marks_alerted_and_lists_newest_first() {
        let dir = temp_dir("restore");
        let open = auto("20260928182045.10", T0, EventStatus::Open);
        let later = auto("20260928183000.00", T0 + 900.0, EventStatus::Final);
        write_auto_event(&dir, &auto_file_name(&open), &open).unwrap();
        write_auto_event(&dir, &auto_file_name(&later), &later).unwrap();
        let mut rt = MonitorRuntime::new();
        // Past the 1-hour (3600 s) window: `open` becomes Final.
        let now = T0 + 3601.0;
        let problems = rt.restore(Some(&dir), now);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(rt.live.alerted.contains(&open.id) && rt.live.alerted.contains(&later.id));
        let items = rt.live.items(now);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, later.id, "newest first");
        assert_eq!(
            items[1].status,
            EventStatus::Final,
            "open and out of the window"
        );
        let back = std::fs::read_to_string(dir.join(auto_file_name(&open))).unwrap();
        assert!(back.contains("status=\"final\""));
        assert!(back.contains("label=\"最終報\""));
        assert_eq!(
            rt.find(&open.id).map(|e| e.status),
            Some(EventStatus::Final)
        );
        assert!(rt.find("nope").is_none());
        // Deleting removes both the in-memory entry and the XML file on disk.
        assert!(rt.live.delete_event(&open.id).unwrap());
        assert!(!dir.join(auto_file_name(&open)).exists());
        assert_eq!(rt.live.items(now).len(), 1);
        assert!(rt.find(&open.id).is_none());
        // A rebuilt monitor keeps the remaining event.
        let changes = rt.rebuild_live(now);
        assert!(changes.is_empty());
        assert_eq!(rt.live.monitor.as_ref().unwrap().events().len(), 1);
        assert!(rt.restore(None, now).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_writes_and_alerts_once() {
        let dir = temp_dir("apply");
        let mut track = Track::new(new_monitor(&MonitorSettings::default()));
        let a = auto("20260928182045.10", T0, EventStatus::Open);
        let change = |kind, e: &AutoEvent| EventChange {
            kind,
            event: e.clone(),
        };
        use qn_pipeline::realtime::ChangeKind;
        let (alerts, problems) = track.apply(&[change(ChangeKind::Created, &a)], Some(&dir), 3.4);
        assert!(problems.is_empty());
        assert_eq!(alerts.len(), 1, "3.4 reaches 3.4");
        assert!(dir.join(auto_file_name(&a)).is_file());
        assert_eq!(
            alerts[0].path.as_deref(),
            track.paths.get(&a.id).and_then(|p| p.to_str())
        );
        let (again, _) = track.apply(&[change(ChangeKind::Updated, &a)], Some(&dir), 3.0);
        assert!(again.is_empty(), "once per event");
        let b = auto("b", T0, EventStatus::Withdrawn);
        let (none, _) = track.apply(&[change(ChangeKind::Withdrawn, &b)], None, 0.0);
        assert!(none.is_empty(), "withdrawn never alerts");
        let mut c = auto("c", T0, EventStatus::Open);
        c.event.magnitudes.clear();
        let (none, _) = track.apply(&[change(ChangeKind::Created, &c)], None, -5.0);
        assert!(none.is_empty(), "no magnitude, no alert");
        let d = auto("d", T0, EventStatus::Open);
        let (none, _) = track.apply(&[change(ChangeKind::Created, &d)], None, 3.5);
        assert!(none.is_empty(), "below the threshold");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `apply` lists the monitor's events as they are, also those no change
    /// describes: a cycle that fails after closing events hands over none.
    #[test]
    fn apply_follows_the_monitors_events_even_without_changes() {
        let mut track = Track::new(new_monitor(&MonitorSettings::default()));
        let closed = track.monitor.as_mut().unwrap().restore(
            vec![
                auto("a", T0, EventStatus::Open),
                auto("b", T0 + 900.0, EventStatus::Final),
            ],
            T0 + 3601.0,
        );
        assert_eq!(closed.len(), 1, "`a` closes");
        assert!(track.events.is_empty());
        let (alerts, problems) = track.apply(&[], None, 3.0);
        assert!(alerts.is_empty() && problems.is_empty());
        let stamp = |events: &[AutoEvent]| -> Vec<(String, EventStatus, u32, usize)> {
            events
                .iter()
                .map(|e| (e.id.clone(), e.status, e.revision, e.revisions.len()))
                .collect()
        };
        assert_eq!(
            stamp(&track.events),
            stamp(track.monitor.as_ref().unwrap().events())
        );
        assert_eq!(track.events.len(), 2);
    }

    #[test]
    fn collect_monitor_picks_dedups_within_half_second_first_wins() {
        let now = T0 + 600.0;
        let oldest = now - AUTO_EVENTS_KEEP_S;
        let pick = |sta: &str, cha: &str, phase: Phase, t: f64| {
            let mut p = Pick::manual(Nslc::new("TW", sta, "", cha), phase, t);
            p.source = PickSource::Ml(PhaseNet::MODEL_NAME.into());
            p.probability = Some(0.8);
            p
        };
        let event = |id: &str, status: EventStatus, picks: Vec<Pick>| {
            let mut e = auto(id, T0, status);
            e.event.picks = picks;
            e
        };
        let first = event(
            "first",
            EventStatus::Open,
            vec![
                pick("A", "BHZ", Phase::P, T0 + 5.0),
                pick("A", "BHN", Phase::S, T0 + 9.0),
                pick("B", "BHZ", Phase::P, T0 + 6.0),
            ],
        );
        let second = event(
            "second",
            EventStatus::Final,
            vec![
                // 0.5 s from `first`'s P at A, on another channel: the same pick.
                pick("A", "HHZ", Phase::P, T0 + 5.5),
                // 0.51 s from `first`'s P at B: another one.
                pick("B", "BHZ", Phase::P, T0 + 6.51),
                pick("B", "BHZ", Phase::S, T0 + 6.0),
                pick("C", "BHZ", Phase::P, f64::NAN),
                pick("C", "BHZ", Phase::P, now + 1.0),
                pick("C", "BHZ", Phase::P, oldest - 1.0),
                pick("C", "BHZ", Phase::P, oldest),
            ],
        );
        let gone = event(
            "gone",
            EventStatus::Withdrawn,
            vec![pick("D", "BHZ", Phase::P, T0 + 7.0)],
        );
        let late = event(
            "late",
            EventStatus::Open,
            vec![
                pick("B", "BHZ", Phase::P, T0 + 6.2),
                pick("E", "BHZ", Phase::P, T0 + 20.0),
            ],
        );
        let track = vec![first.clone(), second.clone(), gone.clone()];
        // The monitor holds the track's events (as it does between cycles)
        // and one more.
        let mut monitor = new_monitor(&MonitorSettings::default());
        monitor.restore(vec![first, second, gone, late], now);

        let got = collect_monitor_picks(&track, Some(&monitor), now, 300.0);
        let keys: Vec<(&str, &str, f64, Option<&str>)> = got
            .iter()
            .map(|p| {
                (
                    p.nslc.as_str(),
                    p.phase.as_str(),
                    p.time,
                    p.auto_id.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            keys,
            [
                ("TW.C..BHZ", "P", oldest, Some("second")),
                ("TW.A..BHZ", "P", T0 + 5.0, Some("first")),
                ("TW.B..BHZ", "P", T0 + 6.0, Some("first")),
                ("TW.B..BHZ", "S", T0 + 6.0, Some("second")),
                ("TW.B..BHZ", "P", T0 + 6.51, Some("second")),
                ("TW.A..BHN", "S", T0 + 9.0, Some("first")),
                ("TW.E..BHZ", "P", T0 + 20.0, Some("late")),
            ]
        );
        for p in &got {
            assert_eq!(p.id, format!("auto|{}|{}|{:.3}", p.nslc, p.phase, p.time));
            assert_eq!((p.method.as_str(), p.probability), ("auto", Some(0.8)));
        }
        let alone = collect_monitor_picks(&track, None, now, 300.0);
        assert_eq!(alone.len(), 6, "the listed events only");
        assert!(alone.iter().all(|p| p.auto_id.as_deref() != Some("late")));
        assert!(collect_monitor_picks(&track, Some(&monitor), f64::NAN, 300.0).is_empty());
        assert!(collect_monitor_picks(&track, Some(&monitor), now, 0.0).is_empty());
    }

    #[test]
    fn view_states_follow_the_runtime() {
        let mut rt = MonitorRuntime::new();
        let v = rt.view(T0, 10, 12);
        assert_eq!(v.state, MonitorState::Stopped);
        assert_eq!((v.stations_live, v.stations_total), (10, 12));
        rt.running = true;
        assert_eq!(rt.view(T0, 10, 12).state, MonitorState::Running);
        assert_eq!(rt.view(T0, 3, 12).state, MonitorState::NoData);
        rt.live.stats.error = Some("boom".into());
        let v = rt.view(T0, 10, 12);
        assert_eq!(
            (v.state, v.error.as_deref()),
            (MonitorState::Error, Some("boom"))
        );
        rt.live.stats.error = None;
        let mut r = new_replay(1, &rt.settings, Vec::new(), (T0, T0 + 60.0, 50.0));
        assert!(!r.due(), "fetching");
        r.phase = ReplayPhase::Running;
        assert!(r.due());
        assert_eq!(r.next_time(), T0);
        assert!(!r.finished());
        r.cycles = 5;
        r.now = T0 + 60.0;
        assert!(r.finished(), "past t1 and nothing open");
        rt.replay = Some(r);
        let v = rt.view(T0 + 1e6, 5, 6);
        assert_eq!(
            v.replay,
            Some(ReplayView {
                t0: T0,
                t1: T0 + 60.0,
                now: T0 + 60.0
            })
        );
        assert_eq!(v.state, MonitorState::Running);
        rt.replay.as_mut().unwrap().phase = ReplayPhase::Done;
        assert_eq!(rt.view(T0, 5, 6).state, MonitorState::Stopped);
        assert_eq!(rt.clock(0.0), T0 + 60.0);
        let json = serde_json::to_value(rt.view(T0, 5, 6)).unwrap();
        let mut keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "busy",
                "cycle_ms",
                "error",
                "events_today",
                "lag_s",
                "last_cycle_at",
                "picks_10m",
                "replay",
                "state",
                "stations_live",
                "stations_total",
                "teleseisms"
            ]
        );
        assert_eq!(json["teleseisms"], serde_json::json!([]));
        assert_eq!(
            serde_json::to_value(MonitorState::NoData).unwrap(),
            "no_data"
        );
    }

    #[test]
    fn live_schedule_defers_30s_after_completion_and_respects_5s_min_interval() {
        let mut rt = MonitorRuntime::new();
        assert!(!rt.live_due(1000.0), "stopped");
        rt.running = true;
        // First cycle after start is immediately due.
        assert!(rt.live_due(1000.0));
        // Cycle 1 completes at 1002 -> next periodic 1032, earliest STA 1007.
        rt.note_live_finished(1002.0);
        assert_eq!(rt.next_periodic_at, Some(1032.0));
        assert_eq!(rt.earliest_trigger_at, Some(1007.0));
        assert!(!rt.live_due(1010.0));
        assert!(!rt.live_due(1031.9));
        assert!(rt.live_due(1032.0));
        // STA trigger arrives at 1004: blocked by 5 s min interval until 1007.
        rt.sta_pending = true;
        assert!(!rt.live_due(1004.0));
        assert!(!rt.live_due(1006.9));
        assert!(rt.live_due(1007.0));
        // Triggered cycle finishes at 1009 -> next periodic deferred to 1039.
        rt.sta_pending = false;
        rt.note_live_finished(1009.0);
        assert_eq!(rt.next_periodic_at, Some(1039.0));
        assert_eq!(rt.earliest_trigger_at, Some(1014.0));
        assert!(!rt.live_due(1032.0), "old periodic deadline was deferred");
        assert!(!rt.live_due(1038.9));
        assert!(rt.live_due(1039.0));
    }

    #[test]
    fn sta_detector_triggers_on_coincidence_and_ignores_single_station() {
        let rate = 20.0;
        let quiet = |sta: &str, t0: f64, dur: f64, seed: u64| -> Trace {
            let n = (dur * rate).round() as usize;
            let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            let data = (0..n)
                .map(|_| {
                    x = x
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1_442_695_040_888_963_407);
                    ((x >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 10.0
                })
                .collect();
            Trace::new(Nslc::new("TW", sta, "", "BHZ"), t0, rate, data)
        };
        let with_burst = |sta: &str, t0: f64, dur: f64, at: f64, seed: u64| -> Trace {
            let mut tr = quiet(sta, t0, dur, seed);
            let i0 = ((at - t0) * rate).round() as usize;
            for k in 0..(2.0 * rate) as usize {
                if let Some(slot) = tr.data.get_mut(i0 + k) {
                    let dt = k as f64 / rate;
                    *slot += (500.0 * (2.0 * std::f64::consts::PI * 5.0 * dt).sin()) as f32;
                }
            }
            tr
        };
        let mut det = LiveStaDetector::default();
        // 20 s of quiet background on 3 stations never triggers.
        for (k, sta) in ["AAA", "BBB", "CCC"].iter().enumerate() {
            assert!(!det.observe(&quiet(sta, 1000.0, 20.0, k as u64 + 1), false));
        }
        // Horizontal channels are ignored.
        let mut horiz = with_burst("AAA", 1020.0, 10.0, 1022.0, 10);
        horiz.nslc.cha = "BHN".into();
        assert!(!det.observe(&horiz, false));
        // Single-station burst does not trigger alone.
        assert!(!det.observe(&with_burst("AAA", 1020.0, 10.0, 1022.0, 11), false));
        // Excluded second station does not trigger.
        assert!(!det.observe(&with_burst("BBB", 1020.0, 10.0, 1024.0, 12), true));
        // Non-excluded second station within 30 s triggers coincidence!
        assert!(det.observe(&with_burst("CCC", 1020.0, 10.0, 1025.0, 13), false));
        let fired = det.fired_at.expect("the coincidence's trigger time");
        assert!((1024.5..1026.0).contains(&fired), "{fired}");

        // In the runtime the triggered cycle waits until the data reach the
        // trigger's PhaseNet commit time: `now` plus how far it lies past the
        // packet's end.
        let mut rt = MonitorRuntime::new();
        rt.running = true;
        rt.note_live_finished(900.0);
        rt.settings.exclude = vec!["TW.BBB".into()];
        // Horizontals and excluded stations never reach the detector.
        assert!(!rt.observe_live(&horiz, 2000.0));
        assert!(!rt.observe_live(&with_burst("BBB", 1020.0, 10.0, 1024.0, 12), 2000.0));
        assert!(!rt.sta_pending && rt.sta_due_at.is_none());
        for (k, sta) in ["AAA", "CCC"].iter().enumerate() {
            assert!(!rt.observe_live(&quiet(sta, 1000.0, 20.0, k as u64 + 1), 2000.0));
        }
        assert!(!rt.observe_live(&with_burst("AAA", 1020.0, 10.0, 1022.0, 11), 2000.0));
        let burst = with_burst("CCC", 1020.0, 10.0, 1025.0, 13);
        assert!(rt.observe_live(&burst, 2000.0));
        let trig = rt.sta.fired_at.unwrap();
        let due = 2000.0 + phasenet_commit_time(trig) - burst.end_exclusive();
        assert!(due > 2000.0);
        assert_eq!(rt.sta_due_at, Some(due));
        assert!(rt.sta_pending);
        // Periodic cycle long past: still due at its time; the trigger only
        // makes the cycle earlier than the next periodic one.
        rt.note_live_finished(1995.0);
        assert!(!rt.live_due(due - 0.1));
        assert!(rt.live_due(due));
        rt.reset_schedule();
        assert_eq!(rt.sta_due_at, None);
    }

    /// The runtime's commit time is the bundled model's own
    /// ([`PhaseNet::stream_commit_time`]).
    #[test]
    fn phasenet_commit_time_matches_the_bundled_model() {
        let net =
            PhaseNet::from_onnx_bytes(crate::assets::PHASENET_ONNX, PhaseNetConfig::default())
                .expect("the bundled picker model");
        for t in [0.0, 1.0, 15.0, 15.01, 1_797_292_584.25, 1_797_292_599.99] {
            assert!(
                (phasenet_commit_time(t) - net.stream_commit_time(t)).abs() < 1e-6,
                "{t}"
            );
            assert!(phasenet_commit_time(t) >= t + 15.0);
        }
    }

    #[test]
    fn fetch_chunks_multi_splits_on_http_413_and_falls_back_to_secondary_source() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let make_mseed = |sta: &str| {
            let tr = Trace::new(Nslc::new("TW", sta, "", "BHZ"), 1000.0, 20.0, vec![1.0; 40]);
            qn_mseed::write_traces(&[tr], qn_mseed::Encoding::Float32, 512).unwrap()
        };

        let read_http_body = |stream: &mut std::net::TcpStream| -> String {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut raw = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        raw.extend_from_slice(&chunk[..n]);
                        if header_end.is_none()
                            && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let hdr = String::from_utf8_lossy(&raw[..pos]);
                            for line in hdr.lines() {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.trim().eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && raw.len() >= end + content_len
                        {
                            break;
                        }
                    }
                }
            }
            header_end
                .map(|end| String::from_utf8_lossy(&raw[end..]).into_owned())
                .unwrap_or_default()
        };

        // Primary mock FDSN: rejects any POST body with > 2 channel lines with HTTP 413
        // (simulating fdsn.exptech.dev's 100k-record cap), and only serves S01 & S02.
        let primary_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let primary_addr = primary_listener.local_addr().unwrap();
        let primary_413s = Arc::new(AtomicUsize::new(0));
        let p413 = Arc::clone(&primary_413s);
        let p_bytes_1 = make_mseed("S01");
        let p_bytes_2 = make_mseed("S02");
        let primary_thread = std::thread::spawn(move || {
            for stream in primary_listener.incoming().flatten() {
                let mut stream = stream;
                let body = read_http_body(&mut stream);
                let lines: Vec<&str> = body.lines().filter(|l| !l.trim().is_empty()).collect();
                if lines.len() > 2 {
                    p413.fetch_add(1, Ordering::SeqCst);
                    let resp = "HTTP/1.1 413 Payload Too Large\r\nContent-Length: 9\r\nConnection: close\r\n\r\ntoo large";
                    let _ = stream.write_all(resp.as_bytes());
                } else {
                    let mut payload = Vec::new();
                    if lines.iter().any(|l| l.contains(" S01 ")) {
                        payload.extend_from_slice(&p_bytes_1);
                    }
                    if lines.iter().any(|l| l.contains(" S02 ")) {
                        payload.extend_from_slice(&p_bytes_2);
                    }
                    if payload.is_empty() {
                        let resp = "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n";
                        let _ = stream.write_all(resp.as_bytes());
                    } else {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.fdsn.mseed\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            payload.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        let _ = stream.write_all(&payload);
                    }
                }
            }
        });

        // Secondary mock FDSN (e.g. EarthScope): serves S03 & S04.
        let secondary_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let secondary_addr = secondary_listener.local_addr().unwrap();
        let s_bytes_3 = make_mseed("S03");
        let s_bytes_4 = make_mseed("S04");
        let secondary_thread = std::thread::spawn(move || {
            for stream in secondary_listener.incoming().flatten() {
                let mut stream = stream;
                let body = read_http_body(&mut stream);
                let mut payload = Vec::new();
                if body.contains(" S03 ") {
                    payload.extend_from_slice(&s_bytes_3);
                }
                if body.contains(" S04 ") {
                    payload.extend_from_slice(&s_bytes_4);
                }
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.fdsn.mseed\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(hdr.as_bytes());
                let _ = stream.write_all(&payload);
            }
        });

        let c1 = FdsnClient::new(&format!("http://{primary_addr}"));
        let c2 = FdsnClient::new(&format!("http://{secondary_addr}"));
        let chunk: Vec<DataRequest> = ["S01", "S02", "S03", "S04"]
            .into_iter()
            .map(|sta| DataRequest::from_nslc(&Nslc::new("TW", sta, "", "BHZ"), 1000.0, 1002.0))
            .collect();
        let (traces, failures) = fetch_chunks_multi(&[c1, c2], vec![chunk]);
        assert!(failures.is_empty(), "unexpected failures: {failures:?}");
        assert!(
            primary_413s.load(Ordering::SeqCst) >= 1,
            "primary should have rejected initial 4-channel batch with HTTP 413"
        );
        let mut got_stas: Vec<String> = traces.iter().map(|t| t.nslc.sta.clone()).collect();
        got_stas.sort();
        assert_eq!(got_stas, vec!["S01", "S02", "S03", "S04"]);
        drop(primary_thread);
        drop(secondary_thread);
    }
}
