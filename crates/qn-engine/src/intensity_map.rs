//! The intensity map: each station's seismic intensity over one time window,
//! for the map's 震度 mode.
//!
//! The engine thread plans a request from what the store holds: every
//! buffered N/E/Z channel with data in the window, grouped by station and
//! instrument, strong motion first ([`plan_intensity`]). The plan's key is the
//! window and a fingerprint of every input (buffers and their versions, the
//! stations' metadata, the response stores' revisions), so asking again for the
//! same window with nothing changed answers from the cache. Otherwise the engine
//! thread cuts the window from the store and an [`IntensityRunner`] worker
//! calibrates and reads each station off that thread, reporting each station
//! done as [`EngineEvent::IntensityProgress`]. A newer request supersedes an
//! older one: the older answers [`SUPERSEDED`], never its result.
//!
//! The scales are `qn_dsp::analyze_intensity`'s, through the same calibration
//! as the Channel Analysis window (`channel_analysis::calibrate_motion`).

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use qn_core::{Epoch, Nslc, Station, StationId};
use qn_dsp::{
    INTENSITY_LEVELS, IntensitySummary, MIN_DECONV_DURATION_S, analyze_intensity, cwa_old_class,
};
use rayon::prelude::*;
use serde::Serialize;

use crate::channel_analysis::{
    CalibrationMode, ContinuousCut, ExtractedComponent, axis_slot, calibrate_motion,
    has_calibration, station_place,
};
use crate::responses::{installed_responses, installed_temporary_responses};
use crate::service::EngineEvent;
use crate::store::ChannelStore;

/// The answer to a request a newer one replaced.
pub const SUPERSEDED: &str = "superseded";
/// The answer to a window longer than [`MAX_INTENSITY_WINDOW_S`].
pub const WINDOW_TOO_LONG: &str = "window_too_long";
/// The answer to a window that is not a finite, increasing pair.
pub const INVALID_WINDOW: &str = "invalid_window";
/// The longest window read, in seconds: the whole window of every station is
/// held in memory while it is read.
pub const MAX_INTENSITY_WINDOW_S: f64 = 1800.0;
/// Instruments read per station at most, best first.
const MAX_INSTRUMENTS: usize = 2;
/// Results kept for repeated requests.
const CACHE_LEN: usize = 4;
/// Progress notices are kept to this pace, except the last one.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Why a station has no reading, or `ok`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntensityStatus {
    Ok,
    /// Its data could not be cut into one overlapping span.
    NoData,
    /// No instrument has a response, a pre-calibrated header or FDSN poles
    /// and zeros at the window's time.
    NoResponse,
    /// The calibrated instrument's data in the window is shorter than the
    /// deconvolution needs.
    TooShort,
}

/// One scale's reading at a station.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ScaleReading {
    /// The continuous value: CWA / JMA instrumental intensity, the CWA
    /// pre-2020 reference value, JMA long-period `Sva` (cm/s), MMI / CSIS
    /// intensity.
    pub value: f64,
    /// The class as the scale writes it: `0`…`7` with `5-`, `5+`, `6-`, `6+`
    /// (CWA, JMA), `0`…`7` (CWA pre-2020), `0`…`4` (LPGM), `I`…`XII` (MMI,
    /// CSIS).
    pub class: String,
    /// The class's place on its scale: the index in `INTENSITY_LEVELS`
    /// (CWA, JMA), the class (CWA pre-2020, LPGM), the level 1–12 (MMI,
    /// CSIS).
    pub level: u8,
}

/// Every scale's reading at one station.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StationScales {
    pub cwa: ScaleReading,
    /// CWA pre-2020 (in force until 2019-12-31): classes `0`…`7` from the
    /// largest single-axis PGA ([`Self::pga_axis_gal`]).
    pub cwa_old: ScaleReading,
    pub jma: ScaleReading,
    pub lpgm: ScaleReading,
    /// `None` without a horizontal component.
    pub mmi: Option<ScaleReading>,
    /// `None` when the sample rate is too low for the GB/T 17742 band-pass.
    pub csis: Option<ScaleReading>,
    /// CWA 2020 PGA (10 Hz low-passed vector), gal.
    pub pga_gal: f64,
    /// The largest single-axis PGA, unfiltered, gal: what CWA pre-2020 reads.
    pub pga_axis_gal: f64,
    /// CWA 2020 PGV, cm/s.
    pub pgv_cm_s: f64,
}

/// One station of the map.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StationIntensity {
    /// `NET.STA`.
    pub station: String,
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    /// The instrument read, `NET.STA.LOC.` and the band and instrument
    /// codes (`TW.NACB..HN`).
    pub instrument: String,
    pub status: IntensityStatus,
    /// The span read (`ok`), else the instrument's data in the window.
    pub start: Epoch,
    pub end: Epoch,
    /// N, E and Z were all read.
    pub triaxial: bool,
    /// Present when `status` is `ok`.
    pub scales: Option<StationScales>,
}

/// The intensity of every station with data in `[t0, t1]` and a place on the
/// map, by station code. A station without data in the window is not listed.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct IntensityMapView {
    /// The request this answers.
    pub id: u64,
    pub t0: Epoch,
    pub t1: Epoch,
    /// Stations listed.
    pub total: usize,
    /// Of those, the stations read (`ok`).
    pub measured: usize,
    /// Answered from the cache, without reading again.
    pub cached: bool,
    pub stations: Vec<StationIntensity>,
}

/// What a result is cached by: the window and a fingerprint of every input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct IntensityKey {
    t0: u64,
    t1: u64,
    inputs: u64,
}

/// One instrument's channels, `[NS, EW, UD]`.
#[derive(Clone, Debug, PartialEq)]
struct InstrumentChannels {
    loc: String,
    /// Band and instrument codes (`HN`).
    band: String,
    slots: [Option<Nslc>; 3],
}

impl InstrumentChannels {
    fn label(&self, sid: &StationId) -> String {
        format!("{}.{}.{}.{}", sid.net, sid.sta, self.loc, self.band)
    }

    fn present(&self) -> impl Iterator<Item = &Nslc> {
        self.slots.iter().flatten()
    }
}

/// How good an instrument is for intensity, lower first: accelerometers
/// (`?N?`), then low-gain seismometers (`?L?`), then high-gain ones (`?H?`),
/// then anything else; within each, the higher sample-rate band first
/// (`H`, `B`, `E`, `S`, …), then the location code.
fn instrument_rank(loc: &str, band: &str) -> (u8, u8, String) {
    let mut chars = band.chars().map(|c| c.to_ascii_uppercase());
    let band_code = chars.next().unwrap_or(' ');
    let instrument = chars.next().unwrap_or(' ');
    let kind = match instrument {
        'N' => 0,
        'L' => 1,
        'H' => 2,
        _ => 3,
    };
    let rate = match band_code {
        'H' => 0,
        'B' => 1,
        'E' => 2,
        'S' => 3,
        'C' => 4,
        'D' => 5,
        'M' => 6,
        'L' => 7,
        _ => 8,
    };
    (kind, rate, loc.to_string())
}

/// `channels` grouped by station and instrument, each station's instruments
/// best first ([`instrument_rank`]). Codes whose last letter is not a
/// component are left out.
fn group_instruments(channels: &[Nslc]) -> BTreeMap<StationId, Vec<InstrumentChannels>> {
    let mut grouped: BTreeMap<StationId, Vec<InstrumentChannels>> = BTreeMap::new();
    for nslc in channels {
        let Some(slot) = axis_slot(&nslc.cha) else {
            continue;
        };
        if nslc.cha.len() < 2 {
            continue;
        }
        let band = nslc.cha[..nslc.cha.len() - 1].to_ascii_uppercase();
        let list = grouped.entry(nslc.station_id()).or_default();
        let at = match list
            .iter()
            .position(|inst| inst.loc == nslc.loc && inst.band == band)
        {
            Some(at) => at,
            None => {
                list.push(InstrumentChannels {
                    loc: nslc.loc.clone(),
                    band,
                    slots: [None, None, None],
                });
                list.len() - 1
            }
        };
        let slots = &mut list[at].slots;
        if slots[slot].is_none() {
            slots[slot] = Some(nslc.clone());
        }
    }
    for list in grouped.values_mut() {
        list.sort_by_key(|inst| instrument_rank(&inst.loc, &inst.band));
    }
    grouped
}

/// `stations` by code; the first of a repeated code.
fn by_id(stations: &[Station]) -> HashMap<&StationId, &Station> {
    let mut known = HashMap::with_capacity(stations.len());
    for station in stations {
        known.entry(&station.id).or_insert(station);
    }
    known
}

/// The sum of the response stores' revisions: it grows with every import,
/// delete or clear of either.
fn responses_revision() -> u64 {
    let saved = installed_responses().and_then(|store| store.revision().ok());
    let temporary = installed_temporary_responses().and_then(|store| store.revision().ok());
    saved.unwrap_or(0).wrapping_add(temporary.unwrap_or(0))
}

/// A request planned on the engine thread: what to read, and its cache key.
pub(crate) struct IntensityPlan {
    pub key: IntensityKey,
    pub t0: Epoch,
    pub t1: Epoch,
    /// Sorted by station code.
    stations: Vec<(StationId, Vec<InstrumentChannels>)>,
}

/// Plans a request for `[t0, t1]` over what `store` holds, `responses` the
/// response stores' revision ([`IntensityRunner::responses_revision`]),
/// part of the key. Cheap: no samples are copied. Fails with
/// [`INVALID_WINDOW`] or [`WINDOW_TOO_LONG`].
pub(crate) fn plan_intensity(
    store: &ChannelStore,
    stations: &[Station],
    t0: Epoch,
    t1: Epoch,
    responses: u64,
) -> Result<IntensityPlan, String> {
    if !(t0.is_finite() && t1.is_finite() && t1 > t0) {
        return Err(INVALID_WINDOW.into());
    }
    if t1 - t0 > MAX_INTENSITY_WINDOW_S {
        return Err(WINDOW_TOO_LONG.into());
    }
    let mut channels: Vec<Nslc> = store
        .buffered_channels()
        .into_iter()
        .filter(|nslc| {
            store
                .buffer_span(nslc)
                .is_some_and(|(start, end)| start < t1 && end > t0)
        })
        .collect();
    channels.sort();
    let mut hasher = DefaultHasher::new();
    t0.to_bits().hash(&mut hasher);
    t1.to_bits().hash(&mut hasher);
    responses.hash(&mut hasher);
    let grouped = group_instruments(&channels);
    let known = by_id(stations);
    let mut planned = Vec::with_capacity(grouped.len());
    for (sid, mut instruments) in grouped {
        instruments.truncate(MAX_INSTRUMENTS);
        sid.hash(&mut hasher);
        for nslc in instruments.iter().flat_map(InstrumentChannels::present) {
            nslc.hash(&mut hasher);
            if let Some(buffer) = store.buffer(nslc) {
                store.buffer_id(nslc).hash(&mut hasher);
                buffer.version().hash(&mut hasher);
                buffer.total_samples().hash(&mut hasher);
            }
            if let Some((start, end)) = store.buffer_span(nslc) {
                start.to_bits().hash(&mut hasher);
                end.to_bits().hash(&mut hasher);
            }
        }
        if let Some(station) = known.get(&sid) {
            hash_station(station, &instruments, &mut hasher);
        }
        planned.push((sid, instruments));
    }
    Ok(IntensityPlan {
        key: IntensityKey {
            t0: t0.to_bits(),
            t1: t1.to_bits(),
            inputs: hasher.finish(),
        },
        t0,
        t1,
        stations: planned,
    })
}

/// What of `station` a reading depends on: its place and name, and the
/// calibration of the channels of `instruments`.
fn hash_station(station: &Station, instruments: &[InstrumentChannels], hasher: &mut impl Hasher) {
    station.lat.to_bits().hash(hasher);
    station.lon.to_bits().hash(hasher);
    station.name.hash(hasher);
    for nslc in instruments.iter().flat_map(InstrumentChannels::present) {
        nslc.hash(hasher);
        for channel in station.epochs(nslc) {
            let Some(paz) = channel.paz.as_ref() else {
                0u8.hash(hasher);
                continue;
            };
            1u8.hash(hasher);
            channel.start.map(f64::to_bits).hash(hasher);
            channel.end.map(f64::to_bits).hash(hasher);
            paz.sensitivity.to_bits().hash(hasher);
            paz.normalization.to_bits().hash(hasher);
            paz.zeros.len().hash(hasher);
            paz.poles.len().hash(hasher);
            for z in paz.zeros.iter().chain(&paz.poles) {
                z.re.to_bits().hash(hasher);
                z.im.to_bits().hash(hasher);
            }
            paz.hertz.hash(hasher);
            format!("{:?}", paz.input_units).hash(hasher);
        }
    }
}

/// One instrument's components cut from the store, `[NS, EW, UD]`.
pub(crate) struct InstrumentInput {
    label: String,
    components: [Option<(Nslc, ContinuousCut)>; 3],
}

/// One station's instruments cut from the store, best first.
pub(crate) struct StationInput {
    sid: StationId,
    name: String,
    lat: f64,
    lon: f64,
    instruments: Vec<InstrumentInput>,
}

impl IntensityPlan {
    /// Cuts the window of every planned instrument from `store`, as traces
    /// that share its samples: [`read_station`] makes the series, so only the
    /// stations being read hold one. A station with no samples in the window,
    /// or without a place, is left out.
    pub fn inputs(&self, store: &ChannelStore, stations: &[Station]) -> Vec<StationInput> {
        let known = by_id(stations);
        let mut out = Vec::with_capacity(self.stations.len());
        for (sid, instruments) in &self.stations {
            let place = station_place(known.get(sid).copied(), sid);
            let (Some(lat), Some(lon)) = (place.lat, place.lon) else {
                continue;
            };
            let cut: Vec<InstrumentInput> = instruments
                .iter()
                .filter_map(|inst| {
                    let components = inst.slots.clone().map(|slot| {
                        let nslc = slot?;
                        let cut = ContinuousCut::new(store, &nslc, Some(self.t0), Some(self.t1))?;
                        Some((nslc, cut))
                    });
                    components
                        .iter()
                        .any(Option::is_some)
                        .then(|| InstrumentInput {
                            label: inst.label(sid),
                            components,
                        })
                })
                .collect();
            if cut.is_empty() {
                continue;
            }
            out.push(StationInput {
                sid: sid.clone(),
                name: place.name,
                lat,
                lon,
                instruments: cut,
            });
        }
        out
    }

    /// The metadata of the planned stations, for the worker.
    pub fn stations_of(&self, stations: &[Station]) -> Vec<Station> {
        stations
            .iter()
            .filter(|s| {
                self.stations
                    .binary_search_by(|(sid, _)| sid.cmp(&s.id))
                    .is_ok()
            })
            .cloned()
            .collect()
    }
}

/// The span of an instrument's present components: earliest start, latest end.
fn data_span(components: &[Option<(Nslc, ContinuousCut)>; 3]) -> (Epoch, Epoch) {
    components
        .iter()
        .flatten()
        .map(|(_, cut)| cut.span())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (s, e)| {
            (lo.min(s), hi.max(e))
        })
}

/// The index of a CWA / JMA class label in `INTENSITY_LEVELS`.
fn step_level(label: &str) -> u8 {
    INTENSITY_LEVELS
        .iter()
        .position(|step| *step == label)
        .unwrap_or(0) as u8
}

/// Every scale's reading from one station's summary.
fn scales_of(summary: &IntensitySummary) -> StationScales {
    StationScales {
        cwa: ScaleReading {
            value: summary.cwa.intensity,
            class: summary.cwa.class_label.clone(),
            level: step_level(&summary.cwa.class_label),
        },
        cwa_old: ScaleReading {
            value: summary.cwa_old.intensity,
            class: summary.cwa_old.class_label.clone(),
            level: cwa_old_class(summary.cwa_old.pga_gal),
        },
        jma: ScaleReading {
            value: summary.jma.intensity,
            class: summary.jma.class_label.clone(),
            level: step_level(&summary.jma.class_label),
        },
        lpgm: ScaleReading {
            value: summary.lpgm.max_sva_cm_s,
            class: summary.lpgm.class_level.to_string(),
            level: summary.lpgm.class_level,
        },
        mmi: summary.mmi.available.then(|| ScaleReading {
            value: summary.mmi.intensity,
            class: summary.mmi.roman.clone(),
            level: summary.mmi.level,
        }),
        csis: summary.csis.available.then(|| ScaleReading {
            value: summary.csis.intensity,
            class: summary.csis.roman.clone(),
            level: summary.csis.level,
        }),
        pga_gal: summary.cwa.pga_gal,
        pga_axis_gal: summary.cwa_old.pga_gal,
        pgv_cm_s: summary.cwa.pgv_cm_s,
    }
}

/// Reads one station: the best instrument that can be calibrated at the
/// window's time and holds enough data. Without one, the station says why:
/// too short over no response over no data.
pub(crate) fn read_station(input: &StationInput, stations: &[Station]) -> StationIntensity {
    let station = input.sid.to_string();
    let reading =
        |label: &str, status, (start, end): (Epoch, Epoch), triaxial, scales| StationIntensity {
            station: station.clone(),
            name: input.name.clone(),
            lat: input.lat,
            lon: input.lon,
            instrument: label.to_string(),
            status,
            start,
            end,
            triaxial,
            scales,
        };
    let mut failure: Option<StationIntensity> = None;
    let mut fail = |candidate: StationIntensity| {
        if failure
            .as_ref()
            .is_none_or(|kept| candidate.status > kept.status)
        {
            failure = Some(candidate);
        }
    };
    for inst in &input.instruments {
        let span = data_span(&inst.components);
        let t_mid = 0.5 * (span.0 + span.1);
        let calibratable = inst
            .components
            .iter()
            .flatten()
            .all(|(nslc, _)| has_calibration(stations, nslc, t_mid));
        if !calibratable {
            fail(reading(
                &inst.label,
                IntensityStatus::NoResponse,
                span,
                false,
                None,
            ));
            continue;
        }
        if span.1 - span.0 < MIN_DECONV_DURATION_S {
            fail(reading(
                &inst.label,
                IntensityStatus::TooShort,
                span,
                false,
                None,
            ));
            continue;
        }
        let series: [Option<ExtractedComponent>; 3] = inst.components.each_ref().map(|slot| {
            let (nslc, cut) = slot.as_ref()?;
            Some((nslc.clone(), cut.samples()))
        });
        let raws = series.each_ref().map(Option::as_ref);
        let motion = match calibrate_motion(raws, stations, CalibrationMode::Auto, &inst.label) {
            Ok(motion) => motion,
            Err(_) => {
                fail(reading(
                    &inst.label,
                    IntensityStatus::NoData,
                    span,
                    false,
                    None,
                ));
                continue;
            }
        };
        let read = (
            motion.start,
            motion.start + motion.samples as f64 / motion.fs,
        );
        if !motion.calibrated {
            let too_short = motion
                .components
                .iter()
                .any(|c| c.status == "error" && c.note.starts_with("Trace shorter"));
            let status = if too_short {
                IntensityStatus::TooShort
            } else {
                IntensityStatus::NoResponse
            };
            fail(reading(&inst.label, status, read, motion.triaxial, None));
            continue;
        }
        let [ns, ew, ud] = &motion.gal;
        let summary = analyze_intensity(ns, ew, ud, motion.fs);
        return reading(
            &inst.label,
            IntensityStatus::Ok,
            read,
            motion.triaxial,
            Some(scales_of(&summary)),
        );
    }
    failure.unwrap_or_else(|| {
        reading(
            "",
            IntensityStatus::NoData,
            (f64::NAN, f64::NAN),
            false,
            None,
        )
    })
}

/// Reads one station. [`read_station`] in the app; tests count or hold it.
pub(crate) type ReadStation =
    Arc<dyn Fn(&StationInput, &[Station]) -> StationIntensity + Send + Sync>;

type Cache = Arc<Mutex<VecDeque<(IntensityKey, IntensityMapView)>>>;

/// Runs intensity requests off the engine thread, newest wins, and keeps the
/// last few results.
pub(crate) struct IntensityRunner {
    seq: u64,
    /// The newest request's id. A worker whose id is older stops.
    latest: Arc<AtomicU64>,
    cache: Cache,
    threads: Vec<JoinHandle<()>>,
    read: ReadStation,
    /// The response stores' revision: the process's installed stores
    /// ([`responses_revision`]) in the app.
    revision: fn() -> u64,
}

impl Default for IntensityRunner {
    fn default() -> Self {
        Self::with_reader(Arc::new(read_station))
    }
}

/// Where a request's answer and progress go.
pub(crate) struct IntensityReply {
    pub events: Sender<EngineEvent>,
    pub reply: Sender<Result<IntensityMapView, String>>,
}

impl IntensityRunner {
    pub fn with_reader(read: ReadStation) -> Self {
        Self {
            seq: 0,
            latest: Arc::new(AtomicU64::new(0)),
            cache: Arc::new(Mutex::new(VecDeque::new())),
            threads: Vec::new(),
            read,
            revision: responses_revision,
        }
    }

    /// Reads the response stores' revision from `revision` instead of the
    /// process's installed stores, which tests running beside each other
    /// share and write.
    #[cfg(test)]
    pub fn with_revision(self, revision: fn() -> u64) -> Self {
        Self { revision, ..self }
    }

    /// The response stores' revision, which a reading's cache key holds
    /// ([`plan_intensity`]): it grows with every write to them.
    pub fn responses_revision(&self) -> u64 {
        (self.revision)()
    }

    /// Answers a request for `key`: from the cache at once, else by reading
    /// the stations `inputs` cuts (called only then) on a worker thread.
    /// Supersedes every earlier request: one still running answers
    /// [`SUPERSEDED`].
    pub fn request(
        &mut self,
        key: IntensityKey,
        (t0, t1): (Epoch, Epoch),
        inputs: impl FnOnce() -> (Vec<StationInput>, Vec<Station>),
        to: IntensityReply,
    ) {
        self.seq += 1;
        let id = self.seq;
        self.latest.store(id, Ordering::SeqCst);
        self.threads.retain(|thread| !thread.is_finished());
        let cached = lock(&self.cache)
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, view)| view.clone());
        if let Some(view) = cached {
            let _ = to.reply.send(Ok(IntensityMapView {
                id,
                cached: true,
                ..view
            }));
            return;
        }
        let (inputs, stations) = inputs();
        let latest = Arc::clone(&self.latest);
        let cache = Arc::clone(&self.cache);
        let read = Arc::clone(&self.read);
        let spawned = std::thread::Builder::new()
            .name("qn-intensity".into())
            .spawn(move || {
                let job = Job {
                    id,
                    key,
                    window: (t0, t1),
                    latest,
                    cache,
                    read,
                };
                job.run(&inputs, &stations, &to);
            });
        match spawned {
            Ok(thread) => self.threads.push(thread),
            Err(err) => {
                log::warn!("intensity map: cannot start a worker: {err}");
            }
        }
    }

    /// The cached view of `key`, else the newest cached view of the same
    /// window whatever its inputs: what the 震度 mode last showed of that
    /// window. Supersedes nothing.
    pub fn cached(&self, key: IntensityKey) -> Option<IntensityMapView> {
        let cache = lock(&self.cache);
        cache
            .iter()
            .find(|(k, _)| *k == key)
            .or_else(|| cache.iter().find(|(k, _)| k.t0 == key.t0 && k.t1 == key.t1))
            .map(|(_, view)| IntensityMapView {
                cached: true,
                ..view.clone()
            })
    }

    /// A reading of one window that supersedes nothing (the share image's,
    /// when the 震度 mode has not read that window): it runs where it is
    /// called, without progress notices, and its view is cached as a
    /// request's is.
    pub fn detached(&self) -> DetachedRead {
        DetachedRead {
            cache: Arc::clone(&self.cache),
            read: Arc::clone(&self.read),
        }
    }

    /// Stops every request and waits for the workers.
    pub fn shutdown(&mut self) {
        self.seq += 1;
        self.latest.store(self.seq, Ordering::SeqCst);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// A reading of one window outside the request queue
/// ([`IntensityRunner::detached`]).
pub(crate) struct DetachedRead {
    cache: Cache,
    read: ReadStation,
}

impl DetachedRead {
    /// Reads every station of `inputs` for `key`'s window, caches the view
    /// and returns it (its `id` is 0: no request asked for it).
    pub fn run(
        self,
        key: IntensityKey,
        window: (Epoch, Epoch),
        inputs: &[StationInput],
        stations: &[Station],
    ) -> IntensityMapView {
        let list: Vec<StationIntensity> = inputs
            .par_iter()
            .map(|input| (self.read)(input, stations))
            .collect();
        let view = assemble(0, window, list);
        remember(&self.cache, key, &view);
        view
    }
}

/// The view of a request's readings: by station code, with the counts.
fn assemble(id: u64, window: (Epoch, Epoch), mut list: Vec<StationIntensity>) -> IntensityMapView {
    list.sort_by(|a, b| a.station.cmp(&b.station));
    IntensityMapView {
        id,
        t0: window.0,
        t1: window.1,
        total: list.len(),
        measured: list
            .iter()
            .filter(|s| s.status == IntensityStatus::Ok)
            .count(),
        cached: false,
        stations: list,
    }
}

/// Keeps `view` as the newest result of `key`.
fn remember(cache: &Cache, key: IntensityKey, view: &IntensityMapView) {
    let mut cache = lock(cache);
    cache.retain(|(k, _)| *k != key);
    cache.push_front((key, view.clone()));
    cache.truncate(CACHE_LEN);
}

/// One request on its worker thread.
struct Job {
    id: u64,
    key: IntensityKey,
    window: (Epoch, Epoch),
    latest: Arc<AtomicU64>,
    cache: Cache,
    read: ReadStation,
}

impl Job {
    fn current(&self) -> bool {
        self.latest.load(Ordering::SeqCst) == self.id
    }

    fn progress(&self, to: &IntensityReply, done: usize, total: usize) {
        let _ = to.events.send(EngineEvent::IntensityProgress {
            id: self.id,
            done,
            total,
        });
    }

    fn run(self, inputs: &[StationInput], stations: &[Station], to: &IntensityReply) {
        let total = inputs.len();
        self.progress(to, 0, total);
        let done = AtomicUsize::new(0);
        let last = Mutex::new(Instant::now());
        let readings: Vec<Option<StationIntensity>> = inputs
            .par_iter()
            .map(|input| {
                if !self.current() {
                    return None;
                }
                let reading = (self.read)(input, stations);
                let now_done = done.fetch_add(1, Ordering::SeqCst) + 1;
                if self.current() {
                    let mut last = lock(&last);
                    if now_done == total || last.elapsed() >= PROGRESS_INTERVAL {
                        *last = Instant::now();
                        self.progress(to, now_done, total);
                    }
                }
                Some(reading)
            })
            .collect();
        if !self.current() || readings.iter().any(Option::is_none) {
            let _ = to.reply.send(Err(SUPERSEDED.into()));
            return;
        }
        let list: Vec<StationIntensity> = readings.into_iter().flatten().collect();
        let view = assemble(self.id, self.window, list);
        remember(&self.cache, self.key, &view);
        let answer = if self.current() {
            Ok(view)
        } else {
            Err(SUPERSEDED.into())
        };
        let _ = to.reply.send(answer);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;
    use std::sync::atomic::AtomicBool;

    use crossbeam_channel::{Receiver, bounded, unbounded};
    use qn_core::{ChannelInfo, Paz, ResponseUnits, Trace};

    use super::*;

    /// A station whose `HN?` channels are pre-calibrated gal (as a JMA CSV
    /// import makes them: 100 counts per m/s²).
    fn gal_station(net: &str, sta: &str, lat: f64, lon: f64) -> Station {
        let mut station = Station::new(net, sta, lat, lon, 0.0);
        station.name = format!("{sta} site");
        for cha in ["HNN", "HNE", "HNZ"] {
            station.channels.push(ChannelInfo {
                loc: String::new(),
                cha: cha.into(),
                rate: 100.0,
                azimuth: 0.0,
                dip: 0.0,
                depth_m: 0.0,
                start: None,
                end: None,
                sensitivity: Some(100.0),
                sensitivity_freq: Some(1.0),
                units: ResponseUnits::Acceleration,
                paz: Some(Paz {
                    zeros: Vec::new(),
                    poles: Vec::new(),
                    normalization: 1.0,
                    normalization_freq: 1.0,
                    sensitivity: 100.0,
                    sensitivity_freq: 1.0,
                    input_units: ResponseUnits::Acceleration,
                    hertz: false,
                }),
            });
        }
        station
    }

    const T0: Epoch = 1_700_000_000.0;
    const FS: f64 = 100.0;

    /// 60 s of a 1 Hz sine of `amp` gal on N, quiet E and Z.
    fn sine_input(sid: StationId, amp: f64) -> StationInput {
        let n = (60.0 * FS) as usize;
        let ns: Vec<f32> = (0..n)
            .map(|i| (amp * (2.0 * PI * i as f64 / FS).sin()) as f32)
            .collect();
        let quiet = vec![0.0; n];
        let comp = |cha: &str, data: Vec<f32>| {
            let nslc = Nslc::new(&sid.net, &sid.sta, "", cha);
            let cut = ContinuousCut::of(vec![Trace::new(nslc.clone(), T0, FS, data)])?;
            Some((nslc, cut))
        };
        StationInput {
            name: String::new(),
            lat: 24.0,
            lon: 121.0,
            instruments: vec![InstrumentInput {
                label: format!("{}.{}..HN", sid.net, sid.sta),
                components: [
                    comp("HNN", ns),
                    comp("HNE", quiet.clone()),
                    comp("HNZ", quiet),
                ],
            }],
            sid,
        }
    }

    #[test]
    fn strong_motion_comes_first_then_the_faster_band() {
        let channels = [
            Nslc::new("TW", "NACB", "", "HHZ"),
            Nslc::new("TW", "NACB", "", "HHN"),
            Nslc::new("TW", "NACB", "", "BHZ"),
            Nslc::new("TW", "NACB", "10", "HNZ"),
            Nslc::new("TW", "NACB", "10", "HN1"),
            Nslc::new("TW", "NACB", "", "HLE"),
            Nslc::new("TW", "NACB", "", "LOG"),
            Nslc::new("TW", "TWKB", "", "EHZ"),
        ];
        let grouped = group_instruments(&channels);
        let nacb = &grouped[&StationId::new("TW", "NACB")];
        let order: Vec<(&str, &str)> = nacb
            .iter()
            .map(|inst| (inst.loc.as_str(), inst.band.as_str()))
            .collect();
        assert_eq!(order, [("10", "HN"), ("", "HL"), ("", "HH"), ("", "BH")]);
        assert_eq!(nacb[0].slots[0], Some(Nslc::new("TW", "NACB", "10", "HN1")));
        assert_eq!(nacb[0].slots[1], None);
        assert_eq!(nacb[2].slots[2], Some(Nslc::new("TW", "NACB", "", "HHZ")));
        assert_eq!(grouped.len(), 2, "LOG is no component");
    }

    /// A 1 Hz sine of known PGA reads the CWA and JMA classes its amplitude
    /// gives: 40 gal is CWA 4 (25–80 gal, both the 2020 and the pre-2020
    /// table) and JMA 4 (2·log10 40 + 0.94 ≈ 4.1); 1.5 gal is CWA 1
    /// (0.8–2.5 gal) and JMA 1 (≈ 1.3); 300 gal is pre-2020 class 6
    /// (250–400 gal).
    #[test]
    fn a_known_pga_reads_its_cwa_and_jma_classes() {
        let strong = StationId::new("JP", "STRONG");
        let weak = StationId::new("JP", "WEAK");
        let stations = vec![
            gal_station("JP", "STRONG", 35.0, 139.0),
            gal_station("JP", "WEAK", 35.5, 139.5),
        ];
        let read = read_station(&sine_input(strong, 40.0), &stations);
        assert_eq!(read.status, IntensityStatus::Ok);
        let scales = read.scales.expect("strong is read");
        assert_eq!(scales.cwa.class, "4");
        assert_eq!(scales.cwa.level, 4);
        assert_eq!(scales.cwa_old.class, "4");
        assert_eq!(scales.cwa_old.level, 4);
        assert_eq!(
            scales.cwa_old.value.to_bits(),
            qn_dsp::cwa_old_intensity(scales.pga_axis_gal).to_bits()
        );
        assert!((scales.pga_axis_gal - 40.0).abs() < 2.0);
        assert_eq!(scales.jma.class, "4");
        assert!((scales.pga_gal - 40.0).abs() < 2.0, "{}", scales.pga_gal);
        assert!(scales.jma.value > 3.5 && scales.jma.value < 4.5);
        assert_eq!(read.instrument, "JP.STRONG..HN");
        assert!(read.triaxial);

        let read = read_station(&sine_input(weak, 1.5), &stations);
        let scales = read.scales.expect("weak is read");
        assert_eq!(scales.cwa.class, "1");
        assert_eq!(scales.cwa_old.class, "1");
        assert_eq!(scales.cwa_old.level, 1);
        assert_eq!(scales.jma.class, "1");
        assert_eq!(scales.lpgm.level, 0);
        // Worden et al. (2012): 1.78 + 1.55·log10 1.5 ≈ 2.05.
        assert_eq!(scales.mmi.expect("horizontals").class, "II");

        let stations = vec![gal_station("JP", "SHAKEN", 35.0, 139.0)];
        let read = read_station(
            &sine_input(StationId::new("JP", "SHAKEN"), 300.0),
            &stations,
        );
        let scales = read.scales.expect("shaken is read");
        assert_eq!(scales.cwa_old.class, "6");
        assert_eq!(scales.cwa_old.level, 6);
        let json = serde_json::to_value(&scales.cwa_old).expect("serialises");
        assert_eq!(json["class"], "6");
        assert_eq!(json["level"], 6);
        assert!(json["value"].is_number());
    }

    /// Another file with the same channel over the same times is read anew.
    #[test]
    fn a_replaced_channel_has_another_key() {
        let mut store = ChannelStore::new();
        let load = |store: &mut ChannelStore, value: f32| {
            let nslc = Nslc::new("TW", "NACB", "", "HNZ");
            store.insert_live(Trace::new(nslc, 0.0, 10.0, vec![value; 600]), 60.0);
        };
        let key = |store: &ChannelStore| plan_intensity(store, &[], 0.0, 60.0, 0).unwrap().key;
        load(&mut store, 1.0);
        let first = key(&store);
        assert!(key(&store) == first, "nothing changed");
        store.clear();
        load(&mut store, 2.0);
        assert!(key(&store) != first);
    }

    #[test]
    fn a_station_says_why_it_has_no_reading() {
        // No metadata, no response store: nothing calibrates it.
        let read = read_station(&sine_input(StationId::new("XX", "NONE"), 10.0), &[]);
        assert_eq!(read.status, IntensityStatus::NoResponse);
        assert!(read.scales.is_none());

        let stations = vec![gal_station("JP", "SHORT", 35.0, 139.0)];
        let mut input = sine_input(StationId::new("JP", "SHORT"), 10.0);
        for (nslc, cut) in input.instruments[0].components.iter_mut().flatten() {
            let short = Trace::new(nslc.clone(), T0, FS, vec![1.0; 200]);
            *cut = ContinuousCut::of(vec![short]).unwrap();
        }
        let read = read_station(&input, &stations);
        assert_eq!(read.status, IntensityStatus::TooShort);
    }

    fn reply() -> (
        IntensityReply,
        Receiver<EngineEvent>,
        Receiver<Result<IntensityMapView, String>>,
    ) {
        let (events, events_rx) = unbounded();
        let (reply, reply_rx) = bounded(1);
        (IntensityReply { events, reply }, events_rx, reply_rx)
    }

    fn key(inputs: u64) -> IntensityKey {
        IntensityKey {
            t0: T0.to_bits(),
            t1: (T0 + 60.0).to_bits(),
            inputs,
        }
    }

    fn inputs(n: usize) -> (Vec<StationInput>, Vec<Station>) {
        let list = (0..n)
            .map(|i| sine_input(StationId::new("JP", &format!("S{i}")), 5.0))
            .collect();
        (list, Vec::new())
    }

    /// A stand-in reader: counts its calls and marks every station read.
    fn counting(calls: Arc<AtomicUsize>) -> ReadStation {
        Arc::new(move |input: &StationInput, _: &[Station]| {
            calls.fetch_add(1, Ordering::SeqCst);
            StationIntensity {
                station: input.sid.to_string(),
                name: String::new(),
                lat: input.lat,
                lon: input.lon,
                instrument: String::new(),
                status: IntensityStatus::Ok,
                start: T0,
                end: T0 + 60.0,
                triaxial: true,
                scales: None,
            }
        })
    }

    const WAIT: Duration = Duration::from_secs(10);

    /// The same key answers from the cache: neither the cut nor a reader runs again.
    #[test]
    fn a_cached_request_is_not_read_again() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut runner = IntensityRunner::with_reader(counting(Arc::clone(&calls)));
        let (to, events, answer) = reply();
        runner.request(key(1), (T0, T0 + 60.0), || inputs(3), to);
        let first = answer.recv_timeout(WAIT).unwrap().unwrap();
        assert_eq!((first.total, first.measured, first.cached), (3, 3, false));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        let progress: Vec<(usize, usize)> = events
            .try_iter()
            .map(|event| match event {
                EngineEvent::IntensityProgress { done, total, .. } => (done, total),
                _ => panic!("only progress"),
            })
            .collect();
        assert_eq!(progress.first(), Some(&(0, 3)));
        assert_eq!(progress.last(), Some(&(3, 3)));

        let (to, _, answer) = reply();
        let cut = Arc::new(AtomicBool::new(false));
        let cut_seen = Arc::clone(&cut);
        runner.request(
            key(1),
            (T0, T0 + 60.0),
            move || {
                cut_seen.store(true, Ordering::SeqCst);
                inputs(3)
            },
            to,
        );
        let again = answer.recv_timeout(WAIT).unwrap().unwrap();
        assert!(again.cached);
        assert_eq!(again.id, first.id + 1);
        assert_eq!(again.stations, first.stations);
        assert_eq!(calls.load(Ordering::SeqCst), 3, "no station read again");
        assert!(!cut.load(Ordering::SeqCst), "nothing cut from the store");

        // Another key (new data) reads again.
        let (to, _, answer) = reply();
        runner.request(key(2), (T0, T0 + 60.0), || inputs(3), to);
        assert!(!answer.recv_timeout(WAIT).unwrap().unwrap().cached);
        assert_eq!(calls.load(Ordering::SeqCst), 6);
        runner.shutdown();
    }

    /// `cached` finds a window's view whatever its inputs (what the 震度
    /// mode showed), supersedes nothing, and a detached reading is cached
    /// as a request's is.
    #[test]
    fn a_window_s_view_is_found_and_a_detached_reading_cached() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut runner = IntensityRunner::with_reader(counting(Arc::clone(&calls)));
        assert!(runner.cached(key(1)).is_none());
        let (to, _, answer) = reply();
        runner.request(key(1), (T0, T0 + 60.0), || inputs(2), to);
        let shown = answer.recv_timeout(WAIT).unwrap().unwrap();
        let exact = runner.cached(key(1)).expect("the same key");
        let newer_data = runner
            .cached(key(9))
            .expect("the same window, other inputs");
        assert_eq!(
            (exact.stations.clone(), exact.cached),
            (shown.stations.clone(), true)
        );
        assert_eq!(newer_data.stations, shown.stations);
        let other_window = IntensityKey {
            t1: (T0 + 30.0).to_bits(),
            ..key(1)
        };
        assert!(runner.cached(other_window).is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        let (list, stations) = inputs(3);
        let view = runner
            .detached()
            .run(other_window, (T0, T0 + 30.0), &list, &stations);
        assert_eq!((view.id, view.total, view.measured), (0, 3, 3));
        assert_eq!(calls.load(Ordering::SeqCst), 5);
        let (to, _, answer) = reply();
        runner.request(other_window, (T0, T0 + 30.0), || inputs(3), to);
        let again = answer.recv_timeout(WAIT).unwrap().unwrap();
        assert!(again.cached, "the detached reading was cached");
        assert_eq!(calls.load(Ordering::SeqCst), 5);
        runner.shutdown();
    }

    /// A request still reading when a newer one comes answers "superseded",
    /// never its stale result, and its result is not cached.
    #[test]
    fn a_superseded_request_delivers_no_stale_result() {
        let (gate_tx, gate_rx) = bounded::<()>(0);
        let (entered_tx, entered_rx) = bounded::<()>(1);
        let gate_rx = Arc::new(Mutex::new(gate_rx));
        let held = Arc::new(AtomicBool::new(true));
        let reader: ReadStation = {
            let held = Arc::clone(&held);
            let calls = Arc::new(AtomicUsize::new(0));
            let plain = counting(calls);
            Arc::new(move |input: &StationInput, stations: &[Station]| {
                if held.load(Ordering::SeqCst) {
                    let _ = entered_tx.try_send(());
                    let _ = lock(&gate_rx).recv();
                }
                plain(input, stations)
            })
        };
        let mut runner = IntensityRunner::with_reader(reader);
        let (old_to, old_events, old_answer) = reply();
        runner.request(key(1), (T0, T0 + 60.0), || inputs(1), old_to);
        entered_rx
            .recv_timeout(WAIT)
            .expect("the old request is reading");

        held.store(false, Ordering::SeqCst);
        let (new_to, _, new_answer) = reply();
        runner.request(key(2), (T0, T0 + 60.0), || inputs(2), new_to);
        gate_tx.send(()).unwrap();
        assert_eq!(
            old_answer.recv_timeout(WAIT).unwrap(),
            Err(SUPERSEDED.to_string())
        );
        let fresh = new_answer.recv_timeout(WAIT).unwrap().unwrap();
        assert_eq!(fresh.total, 2);
        let old_done: Vec<usize> = old_events
            .try_iter()
            .filter_map(|event| match event {
                EngineEvent::IntensityProgress { done, .. } => Some(done),
                _ => None,
            })
            .collect();
        assert_eq!(old_done, [0], "no progress once superseded");

        // The superseded key was not cached: asking for it reads again.
        let (to, _, answer) = reply();
        runner.request(key(1), (T0, T0 + 60.0), || inputs(1), to);
        assert!(!answer.recv_timeout(WAIT).unwrap().unwrap().cached);
        runner.shutdown();
    }
}
