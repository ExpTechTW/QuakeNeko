//! The station registry (docs/STATE.md, "Station metadata"): what the engines of one
//! process have learned about stations, and the rules that build station
//! metadata from it, the global station catalogue, the bundled GDMS list and
//! the response database.
//!
//! The desktop shell builds one [`StationRegistry`] inside
//! [`crate::SharedState`]. The live engine and every manual engine read and
//! write that one, so coordinates or responses one engine learns reach the
//! others. An engine without shared state keeps a private registry.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};

use qn_core::{ChannelInfo, Epoch, Nslc, ResponseUnits, Station, StationId};

/// Station metadata every engine shares: each station an engine learned with
/// finite coordinates, from an FDSN station query, discovery, a history
/// fetch or its merged station list. A clone shares the same entries.
#[derive(Clone, Default)]
pub struct StationRegistry {
    inner: Arc<Inner>,
}

#[derive(Default)]
struct Inner {
    known: RwLock<HashMap<StationId, Station>>,
    /// Moves on after each change, so an engine can tell, on its tick,
    /// that another engine learned something.
    revision: AtomicU64,
}

impl StationRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Remembers the stations of `stations` that have finite coordinates.
    /// A station already known takes the new coordinates, and the new name
    /// unless that is empty or only the station code. Channels merge: an
    /// epoch seen again (same location, channel, start and end) is replaced,
    /// keeping the response it had when the new one has none; a new epoch is
    /// added. Returns true, and moves [`Self::revision`] on, when anything
    /// changed.
    pub fn record<'a, I>(&self, stations: I) -> bool
    where
        I: IntoIterator<Item = &'a Station>,
    {
        let mut changed = false;
        {
            let mut known = self.write();
            for st in stations {
                if !is_located(st) {
                    continue;
                }
                match known.get_mut(&st.id) {
                    Some(existing) => changed |= merge_station(existing, st),
                    None => {
                        known.insert(st.id.clone(), st.clone());
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.bump();
        }
        changed
    }

    /// Forgets these stations, for example before a source's metadata is
    /// fetched again. Returns true when one was known.
    pub fn forget<'a, I>(&self, ids: I) -> bool
    where
        I: IntoIterator<Item = &'a StationId>,
    {
        let mut changed = false;
        {
            let mut known = self.write();
            for id in ids {
                changed |= known.remove(id).is_some();
            }
        }
        if changed {
            self.bump();
        }
        changed
    }

    /// The entry for `id`, if one was learned.
    pub fn get(&self, id: &StationId) -> Option<Station> {
        self.read().get(id).cloned()
    }

    /// True when `id` was learned. Every entry has finite coordinates.
    pub fn knows(&self, id: &StationId) -> bool {
        self.read().contains_key(id)
    }

    /// The entries for the stations of `nslcs`, ordered by id, each once.
    pub fn stations_for(&self, nslcs: &[Nslc]) -> Vec<Station> {
        let known = self.read();
        let mut out: BTreeMap<StationId, Station> = BTreeMap::new();
        for nslc in nslcs {
            let id = nslc.station_id();
            if out.contains_key(&id) {
                continue;
            }
            if let Some(st) = known.get(&id) {
                out.insert(id, st.clone());
            }
        }
        out.into_values().collect()
    }

    /// Every entry, ordered by id.
    pub fn snapshot(&self) -> Vec<Station> {
        let mut all: Vec<Station> = self.read().values().cloned().collect();
        all.sort_by(|a, b| a.id.cmp(&b.id));
        all
    }

    /// How many stations were learned.
    pub fn len(&self) -> usize {
        self.read().len()
    }

    /// True before any station was learned.
    pub fn is_empty(&self) -> bool {
        self.read().is_empty()
    }

    /// A counter that moves on after each change.
    pub fn revision(&self) -> u64 {
        self.inner.revision.load(Ordering::SeqCst)
    }

    /// Fills what `stations` lack from the learned entries: coordinates and
    /// elevation when they are not finite, a name when it is empty or only
    /// the station code, and, for each channel in force at `at` with neither
    /// a usable sensitivity nor poles and zeros, the response of the learned
    /// epoch of that channel in force at `at` (none when `at` is not
    /// finite). Never replaces what a station already has. Returns true when
    /// anything was filled.
    pub fn fill_missing(&self, stations: &mut [Station], at: Epoch) -> bool {
        let known = self.read();
        let mut changed = false;
        for st in stations.iter_mut() {
            let Some(learned) = known.get(&st.id) else {
                continue;
            };
            if !is_located(st) {
                st.lat = learned.lat;
                st.lon = learned.lon;
                st.elev_m = learned.elev_m;
                changed = true;
            }
            if needs_name(st) && has_real_name(learned) && st.name != learned.name {
                st.name.clone_from(&learned.name);
                changed = true;
            }
            if !at.is_finite() {
                continue;
            }
            for nslc in st.nslcs() {
                let own = st.channel(&nslc, Some(at));
                if own.is_some_and(ChannelInfo::has_response) {
                    continue;
                }
                let Some(src) = learned
                    .channel(&nslc, Some(at))
                    .filter(|c| c.has_response())
                else {
                    continue;
                };
                match st.channels.iter_mut().find(|c| same_epoch(c, src)) {
                    Some(ch) => copy_response(ch, src),
                    None => st.channels.push(src.clone()),
                }
                changed = true;
            }
        }
        changed
    }

    fn bump(&self) {
        self.inner.revision.fetch_add(1, Ordering::SeqCst);
    }

    fn read(&self) -> RwLockReadGuard<'_, HashMap<StationId, Station>> {
        self.inner
            .known
            .read()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, HashMap<StationId, Station>> {
        self.inner
            .known
            .write()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

impl fmt::Debug for StationRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StationRegistry")
            .field("stations", &self.len())
            .field("revision", &self.revision())
            .finish()
    }
}

/// What a response from the station metadata names as its source.
pub(crate) const METADATA_SOURCE: &str = "FDSN StationXML";

/// Finite latitude and longitude.
pub(crate) fn is_located(st: &Station) -> bool {
    st.lat.is_finite() && st.lon.is_finite()
}

/// The name is missing or only the station code.
fn needs_name(st: &Station) -> bool {
    st.name.is_empty() || st.name == st.id.sta
}

fn has_real_name(st: &Station) -> bool {
    !needs_name(st)
}

/// `ch` as an epoch from `start` to `end` with an unknown response: the
/// place and the direction of the sensor, not its instrument.
fn without_response(ch: &ChannelInfo, start: Option<Epoch>, end: Option<Epoch>) -> ChannelInfo {
    ChannelInfo {
        start,
        end,
        sensitivity: None,
        sensitivity_freq: None,
        units: ResponseUnits::default(),
        paz: None,
        ..ch.clone()
    }
}

fn copy_response(to: &mut ChannelInfo, from: &ChannelInfo) {
    to.sensitivity = from.sensitivity;
    to.sensitivity_freq = from.sensitivity_freq;
    to.units = from.units.clone();
    to.paz.clone_from(&from.paz);
}

/// Adds to `spans` the dated epochs of the channel `nslc` in the metadata of
/// `stations` whose response is `usable`, for telling why none is used at
/// another time. One listed already, as from the response store, is not
/// repeated.
pub(crate) fn add_metadata_spans(
    spans: &mut Vec<crate::responses::ResponseEpochSpan>,
    stations: &[Station],
    nslc: &Nslc,
    usable: impl Fn(&ChannelInfo) -> bool,
) {
    let epochs = stations
        .iter()
        .filter(|st| nslc.is_station(&st.id))
        .flat_map(|st| st.epochs(nslc))
        .filter(|ch| usable(ch));
    for ch in epochs {
        let Some(start) = ch.start.filter(|t| t.is_finite()) else {
            continue;
        };
        let end = ch.end.filter(|t| t.is_finite());
        if !spans.iter().any(|s| s.start == start && s.end == end) {
            spans.push(crate::responses::ResponseEpochSpan {
                start,
                end,
                source_file: METADATA_SOURCE.into(),
                format: "StationXML".into(),
            });
        }
    }
}

/// Merges `incoming` (located) into `existing`; true when it changed.
fn merge_station(existing: &mut Station, incoming: &Station) -> bool {
    let mut changed = false;
    if !same_f64(existing.lat, incoming.lat)
        || !same_f64(existing.lon, incoming.lon)
        || !same_f64(existing.elev_m, incoming.elev_m)
    {
        existing.lat = incoming.lat;
        existing.lon = incoming.lon;
        existing.elev_m = incoming.elev_m;
        changed = true;
    }
    if (has_real_name(incoming) || existing.name.is_empty()) && existing.name != incoming.name {
        existing.name.clone_from(&incoming.name);
        changed = true;
    }
    for ch in &incoming.channels {
        match existing.channels.iter_mut().find(|c| same_epoch(c, ch)) {
            Some(prev) => {
                let mut next = ch.clone();
                if !next.has_response() && prev.has_response() {
                    copy_response(&mut next, prev);
                }
                if !same_channel(prev, &next) {
                    *prev = next;
                    changed = true;
                }
            }
            None => {
                existing.channels.push(ch.clone());
                changed = true;
            }
        }
    }
    changed
}

/// Equal, or both NaN.
fn same_f64(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}

fn same_opt(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => same_f64(a, b),
        (None, None) => true,
        _ => false,
    }
}

pub(crate) fn same_epoch(a: &ChannelInfo, b: &ChannelInfo) -> bool {
    a.loc == b.loc && a.cha == b.cha && same_opt(a.start, b.start) && same_opt(a.end, b.end)
}

/// Field by field, with NaN equal to NaN, so a value recorded again is no
/// change.
fn same_channel(a: &ChannelInfo, b: &ChannelInfo) -> bool {
    same_epoch(a, b)
        && same_f64(a.rate, b.rate)
        && same_f64(a.azimuth, b.azimuth)
        && same_f64(a.dip, b.dip)
        && same_f64(a.depth_m, b.depth_m)
        && same_opt(a.sensitivity, b.sensitivity)
        && same_opt(a.sensitivity_freq, b.sensitivity_freq)
        && a.units == b.units
        && a.paz == b.paz
}

/// Fills missing coordinates and names from the global station catalogue,
/// the lowest-priority baseline: configured FDSN data is never overridden.
/// Returns true when anything was filled.
pub(crate) fn fill_from_global_catalog(stations: &mut [Station]) -> bool {
    let mut changed = false;
    for st in stations.iter_mut() {
        let needs_coords = !is_located(st);
        let wants_name = needs_name(st);
        if !(needs_coords || wants_name) {
            continue;
        }
        let Some(entry) = qn_net::lookup_global_station(&st.id) else {
            continue;
        };
        if needs_coords && entry.lat.is_finite() && entry.lon.is_finite() {
            st.lat = entry.lat;
            st.lon = entry.lon;
            st.elev_m = entry.elev_m;
            changed = true;
        }
        if wants_name && !entry.name.is_empty() && st.name != entry.name {
            st.name = entry.name;
            changed = true;
        }
    }
    changed
}

/// What [`enrich_stations_from_response_db`] wrote into a station list. An
/// engine keeps it beside its stations so that, when the response store
/// changes, it can take exactly those values out again and fill from the
/// store as it is now, and so that it never hands them to the shared
/// registry, where they would outlive a deleted response (docs/STATE.md,
/// "Responses").
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ResponseFills(Vec<ResponseFill>);

#[derive(Clone, Debug, PartialEq)]
struct ResponseFill {
    id: StationId,
    /// The epoch as filled.
    channel: ChannelInfo,
    /// The epoch is one more of its channel; else only its poles and zeros
    /// were written.
    added: bool,
}

impl ResponseFills {
    /// Takes out of `stations` what was filled, where it still is as it was
    /// written. Returns true when anything was taken out.
    pub(crate) fn strip(&self, stations: &mut [Station]) -> bool {
        let mut changed = false;
        let mut by_station: HashMap<&StationId, Vec<&ResponseFill>> = HashMap::new();
        for fill in &self.0 {
            by_station.entry(&fill.id).or_default().push(fill);
        }
        for st in stations {
            // Taken out: only the first station of a repeated code is put back.
            for fill in by_station.remove(&st.id).into_iter().flatten() {
                let wrote = &fill.channel;
                if fill.added {
                    if let Some(i) = st.channels.iter().rposition(|c| same_channel(c, wrote)) {
                        st.channels.remove(i);
                        changed = true;
                    }
                    continue;
                }
                let filled = |c: &&mut ChannelInfo| same_epoch(c, wrote) && c.paz == wrote.paz;
                for ch in st.channels.iter_mut().filter(filled) {
                    ch.paz = None;
                    changed = true;
                }
            }
        }
        changed
    }

    /// A copy of `stations` without what was filled.
    pub(crate) fn stripped(&self, stations: &[Station]) -> Vec<Station> {
        let mut out = stations.to_vec();
        self.strip(&mut out);
        out
    }
}

/// Fills each channel of `stations` from its response-store epoch at
/// `epoch_s`, so that a channel whose response the store holds reads alike
/// whether its StationXML was fetched just now or before (a channel the
/// store holds is not fetched again):
///
/// - one whose epoch then has a gain but no poles and zeros gets those of
///   the store ([`paz_of_epoch`]), as the StationXML would have given them;
/// - one without a response then gets the store's epoch as one more, with
///   its dates, the overall sensitivity, its frequency (1 Hz when the
///   response gives none) and the ground-motion units its input units name.
///   Metadata that ended too early must not keep out the response the user
///   added; but where they tell of another instrument at another time, only
///   a stored response of this very channel counts, not that of another
///   location code.
///
/// Does nothing for a non-finite `epoch_s`. Returns what it filled.
pub(crate) fn enrich_stations_from_response_db(
    stations: &mut [Station],
    epoch_s: Epoch,
) -> ResponseFills {
    use crate::responses::{ResponseLookup, ResponseMatch, lookup_response_hit};
    let mut fills = ResponseFills::default();
    if !epoch_s.is_finite() {
        return fills;
    }
    for st in stations.iter_mut() {
        for nslc in &st.nslcs() {
            let own = st.channel(nslc, Some(epoch_s));
            if own.is_some_and(|c| c.paz.is_some()) {
                continue;
            }
            let hit = lookup_response_hit(nslc, epoch_s);
            let ResponseLookup::Matched(epoch) = hit.lookup else {
                continue;
            };
            let paz = paz_of_epoch(&epoch);
            if let Some(own) = own.filter(|c| c.has_response()).cloned() {
                let gain_only = st.channels.iter_mut().find(|c| same_channel(c, &own));
                if let (Some(ch), Some(paz)) = (gain_only, paz) {
                    ch.paz = Some(paz);
                    fills.0.push(ResponseFill {
                        id: st.id.clone(),
                        channel: ch.clone(),
                        added: false,
                    });
                }
                continue;
            }
            let dated = |c: &ChannelInfo| c.start.is_some() || c.end.is_some();
            let of_another_time = !own.is_some_and(dated) && st.epochs(nslc).any(dated);
            if of_another_time && hit.level != Some(ResponseMatch::Exact) {
                continue;
            }
            let Some(like) = own.or_else(|| st.channel(nslc, None)) else {
                continue;
            };
            let start = epoch.start.is_finite().then_some(epoch.start);
            let mut channel = without_response(like, start, epoch.end);
            let named = ground_motion_units(epoch.input_units());
            let per_si = named.as_ref().map_or(1.0, |(_, per_si)| *per_si);
            let sens = epoch.overall_sensitivity() * per_si;
            if sens.is_finite() && sens != 0.0 {
                channel.sensitivity = Some(sens);
                channel.sensitivity_freq = epoch.sensitivity.map(|(_, f)| f).or(Some(1.0));
                if let Some((units, _)) = named {
                    channel.units = units;
                }
            }
            channel.paz = paz;
            if channel.has_response() {
                st.channels.push(channel.clone());
                fills.0.push(ResponseFill {
                    id: st.id.clone(),
                    channel,
                    added: true,
                });
            }
        }
    }
    fills
}

/// `stations` with each channel once, as it was at `at`
/// ([`Station::channel`]), else in its last epoch: what a page lists.
pub(crate) fn stations_at(stations: &[Station], at: Epoch) -> Vec<Station> {
    let listed = |st: &Station, ch: &ChannelInfo| {
        let nslc = Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha);
        let then = st
            .channel(&nslc, Some(at))
            .or_else(|| st.channel(&nslc, None));
        then.is_some_and(|c| std::ptr::eq(c, ch))
    };
    stations
        .iter()
        .map(|st| Station {
            channels: st
                .channels
                .iter()
                .filter(|c| listed(st, c))
                .cloned()
                .collect(),
            id: st.id.clone(),
            name: st.name.clone(),
            ..*st
        })
        .collect()
}

/// The ground motion a response's input units name (SEED or StationXML
/// spellings, or a description such as `Velocity`), and how many of the
/// named unit make one SI unit ([`ResponseUnits::from_seed`]). `None` for
/// any other.
fn ground_motion_units(name: &str) -> Option<(ResponseUnits, f64)> {
    // The name may come with a description: `M/S - Velocity in ...`,
    // `M (displacement)`, `M/S**2(ACC)`.
    let heads = ["-", " ("].map(|end| name.split(end).next().unwrap_or(name));
    let words = name.split([' ', '(']).filter(|word| word.contains('/'));
    let named = heads
        .into_iter()
        .chain(words)
        .map(ResponseUnits::from_seed)
        .find(|(units, _)| !matches!(units, ResponseUnits::Other(_)));
    if named.is_some() {
        return named;
    }
    let name = name.to_ascii_uppercase();
    [
        ("ACCELERATION", ResponseUnits::Acceleration),
        ("VELOCITY", ResponseUnits::Velocity),
        ("DISPLACEMENT", ResponseUnits::Displacement),
    ]
    .into_iter()
    .find(|(word, _)| name.contains(word))
    .map(|(_, units)| (units, 1.0))
}

/// The poles and zeros of a stored response epoch as station metadata
/// gives them (`qn_net::parse_station_xml`): its first poles-and-zeros
/// stage whose input is ground motion (the analogue sensor; a digital
/// stage's input is counts), with the epoch's overall sensitivity. `None`
/// without such a stage or a finite, non-zero sensitivity and
/// normalisation.
pub(crate) fn paz_of_epoch(epoch: &qn_dsp::RespEpoch) -> Option<qn_core::Paz> {
    let (input_units, per_si, pz) = epoch.stages.iter().find_map(|s| {
        let Some(qn_dsp::RespFilter::Paz(pz)) = &s.filter else {
            return None;
        };
        match ResponseUnits::from_seed(&s.input_units) {
            (ResponseUnits::Other(_), _) => None,
            (units, per_si) => Some((units, per_si, pz)),
        }
    })?;
    let sensitivity = epoch.overall_sensitivity() * per_si;
    if !(sensitivity.is_finite() && sensitivity != 0.0 && pz.a0.is_finite() && pz.a0 != 0.0) {
        return None;
    }
    Some(qn_core::Paz {
        zeros: pz.zeros.clone(),
        poles: pz.poles.clone(),
        normalization: pz.a0,
        normalization_freq: pz.a0_freq,
        sensitivity,
        sensitivity_freq: epoch
            .sensitivity
            .map(|(_, f)| f)
            .filter(|f| f.is_finite() && *f > 0.0)
            .unwrap_or(pz.a0_freq),
        input_units,
        hertz: pz.laplace_hz,
    })
}

/// The network GDMS lists Taiwan's strong-motion stations under; their
/// miniSEED and RESP files say `TW`.
const TSMIP: &str = "TSMIP";

/// The network codes a TSMIP station may come under: those of Taiwan's
/// data, and none known (`XX`, a file that names no network).
const TSMIP_NETWORKS: [&str; 7] = ["TW", TSMIP, "CWASN", "CWA", "CWB", "XX", ""];

/// The bundled `GDMSstations.csv` with the networks it names, parsed once
/// and indexed by id and by station code; the first line wins either way.
struct GdmsList {
    stations: Vec<Station>,
    by_id: HashMap<StationId, usize>,
    /// By station code, TSMIP's apart.
    by_sta: HashMap<String, usize>,
    /// The TSMIP stations by either code, `A002` and `TAP002`. Apart, since
    /// such codes are common elsewhere (`PB.B001` is in Washington state).
    tsmip: HashMap<String, usize>,
}

impl GdmsList {
    /// The first line with `id`, else the first with its station code, else
    /// the TSMIP station of that code when the network may be Taiwan's.
    ///
    /// The list with every station put in `TW` needs no index of its own:
    /// `TW.<sta>` would find there the line the station code alone finds
    /// here.
    fn find(&self, id: &StationId) -> Option<&Station> {
        self.by_id
            .get(id)
            .or_else(|| self.by_sta.get(&id.sta))
            .or_else(|| {
                TSMIP_NETWORKS
                    .contains(&id.net.as_str())
                    .then(|| self.tsmip.get(&id.sta))
                    .flatten()
            })
            .map(|&i| &self.stations[i])
    }
}

/// The code a TSMIP station's miniSEED and RESP files carry (`A002`), from
/// its older one (`TAP002`), whose six characters fit no miniSEED 2 header.
/// `None` for any other code.
pub(crate) fn tsmip_code(older: &str) -> Option<&'static str> {
    let gdms = gdms_list();
    let station = &gdms.stations[*gdms.tsmip.get(older)?];
    (station.name == older).then_some(station.id.sta.as_str())
}

fn gdms_list() -> &'static GdmsList {
    static GDMS: OnceLock<GdmsList> = OnceLock::new();
    GDMS.get_or_init(|| {
        let stations =
            qn_pipeline::stations::parse_station_csv(crate::assets::GDMS_STATIONS_CSV, None)
                .unwrap_or_default();
        let mut by_id = HashMap::new();
        let mut by_sta = HashMap::new();
        let mut tsmip = HashMap::new();
        for (i, st) in stations.iter().enumerate() {
            by_id.entry(st.id.clone()).or_insert(i);
            if st.id.net == TSMIP {
                tsmip.entry(st.id.sta.clone()).or_insert(i);
                if !st.name.is_empty() {
                    tsmip.entry(st.name.clone()).or_insert(i);
                }
            } else {
                by_sta.entry(st.id.sta.clone()).or_insert(i);
            }
        }
        GdmsList {
            stations,
            by_id,
            by_sta,
            tsmip,
        }
    })
}

/// Builds station metadata for `channels` (loaded files, a history window,
/// viewport rows) from `hints` (file headers, fetched metadata, registry
/// entries), the global catalogue, the bundled `GDMSstations.csv`, and
/// placeholder stations for unknown codes, so every channel renders and is
/// selectable.
///
/// Every channel has an epoch that covers `at` (the middle of the data): of
/// the hints' epochs that do, the first dated one with a response, else the
/// first with a response, else the first. When none does, the channel's other
/// metadata stand in, without dates and with an unknown response: another
/// epoch's may be another instrument's.
pub(crate) fn build_offline_stations(
    channels: &[Nslc],
    rates: &HashMap<Nslc, f64>,
    hints: &[Station],
    at: Epoch,
) -> Vec<Station> {
    let gdms = gdms_list();
    // Each id's hints in their order, so the first hit wins as in a scan.
    let mut hints_by_id: HashMap<&StationId, Vec<&Station>> = HashMap::new();
    for hint in hints {
        hints_by_id.entry(&hint.id).or_default().push(hint);
    }

    let mut by_sta: BTreeMap<StationId, Station> = BTreeMap::new();
    for nslc in channels {
        let sid = nslc.station_id();
        let same_id = hints_by_id.get(&sid).map_or(&[][..], Vec::as_slice);
        let entry = by_sta
            .entry(sid)
            .or_insert_with_key(|sid| offline_station(sid, same_id, gdms));
        let known = entry.channel(nslc, Some(at));
        if known.is_some_and(ChannelInfo::has_response) {
            continue;
        }
        let epochs = || same_id.iter().flat_map(|s| s.epochs(nslc));
        let covering = || epochs().filter(|c| c.active_at(at));
        let channel = match covering()
            .find(|c| (c.start.is_some() || c.end.is_some()) && c.has_response())
            .or_else(|| covering().find(|c| c.has_response()))
        {
            Some(hinted) => hinted.clone(),
            None if known.is_some() => continue,
            None => covering().next().cloned().unwrap_or_else(|| {
                match epochs()
                    .rfind(|c| c.start.is_some() || c.end.is_some())
                    .or_else(|| epochs().last())
                {
                    Some(other) => without_response(other, None, None),
                    None => ChannelInfo {
                        loc: nslc.loc.clone(),
                        cha: nslc.cha.clone(),
                        rate: rates.get(nslc).copied().unwrap_or(100.0),
                        azimuth: if nslc.cha.ends_with('E') { 90.0 } else { 0.0 },
                        dip: if nslc.cha.ends_with('Z') { -90.0 } else { 0.0 },
                        ..ChannelInfo::default()
                    },
                }
            }),
        };
        entry.channels.push(channel);
    }
    by_sta.into_values().collect()
}

/// The station `id` starts from, given its `hints` in order: the first
/// located hint, the global catalogue, the bundled GDMS list, the first hint
/// at all, or a placeholder without coordinates.
fn offline_station(id: &StationId, hints: &[&Station], gdms: &GdmsList) -> Station {
    let like = |s: &Station| Station {
        id: id.clone(),
        ..s.clone()
    };
    if let Some(hint) = hints.iter().find(|s| is_located(s)) {
        return like(hint);
    }
    if let Some(entry) = qn_net::lookup_global_station(id) {
        return Station {
            id: id.clone(),
            ..entry.to_station()
        };
    }
    match gdms.find(id).or_else(|| hints.first().copied()) {
        Some(s) => like(s),
        None => Station {
            id: id.clone(),
            lat: f64::NAN,
            lon: f64::NAN,
            ..Station::default()
        },
    }
}

/// Merges FDSN or learned station metadata with every subscribed stream, so
/// channels from custom or private SeedLink sources stay visible in the
/// channel tree even when FDSN fails or omits those stations, while rich FDSN
/// metadata always wins.
pub(crate) fn merge_subscribed_stations(
    fetched: Vec<Station>,
    subscribed: &[Nslc],
    fallback_hints: &[Station],
    at: Epoch,
) -> Vec<Station> {
    let mut by_id: BTreeMap<StationId, Station> = BTreeMap::new();
    for st in &fetched {
        by_id.insert(st.id.clone(), st.clone());
    }
    let mut hints = fetched;
    hints.extend(fallback_hints.iter().cloned());
    let synth = build_offline_stations(subscribed, &HashMap::new(), &hints, at);
    for st in synth {
        by_id
            .entry(st.id.clone())
            .and_modify(|existing| {
                if !is_located(existing) && is_located(&st) {
                    existing.lat = st.lat;
                    existing.lon = st.lon;
                    existing.elev_m = st.elev_m;
                }
                if existing.name.is_empty() {
                    existing.name = st.name.clone();
                }
                for ch in &st.channels {
                    if !existing.channels.iter().any(|c| same_epoch(c, ch)) {
                        existing.channels.push(ch.clone());
                    }
                }
            })
            .or_insert(st);
    }
    by_id.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(cha: &str, start: f64, sensitivity: Option<f64>) -> ChannelInfo {
        ChannelInfo {
            loc: "00".into(),
            cha: cha.into(),
            rate: 100.0,
            azimuth: f64::NAN,
            start: Some(start),
            sensitivity,
            sensitivity_freq: sensitivity.map(|_| 1.0),
            ..ChannelInfo::default()
        }
    }

    fn station(sta: &str, lat: f64, name: &str, channels: Vec<ChannelInfo>) -> Station {
        Station {
            id: StationId::new("XX", sta),
            lat,
            lon: 121.0,
            elev_m: 10.0,
            name: name.into(),
            channels,
        }
    }

    /// A stored epoch's poles and zeros as station metadata gives them:
    /// the analogue stage (a digital one after it is skipped), the
    /// overall sensitivity and its frequency, the input units, SEED type B
    /// kept. None without such a stage or a sensitivity.
    #[test]
    fn a_stored_epoch_gives_its_poles_and_zeros() {
        use num_complex::Complex64;
        use qn_core::{Paz, ResponseUnits};
        let paz = Paz {
            zeros: vec![Complex64::new(0.0, 0.0); 2],
            poles: vec![
                Complex64::new(-0.037, 0.037),
                Complex64::new(-0.037, -0.037),
            ],
            normalization: 1.002,
            normalization_freq: 0.02,
            sensitivity: 2.5e9,
            sensitivity_freq: 0.05,
            input_units: ResponseUnits::Velocity,
            hertz: false,
        };
        let nslc = Nslc::new("IU", "MAJO", "00", "BHZ");
        let mut epoch = qn_dsp::RespEpoch::from_paz(&nslc, &paz, "IU.xml");
        let mut digital = epoch.stages[0].clone();
        digital.sequence = 2;
        digital.input_units = "COUNTS".into();
        if let Some(qn_dsp::RespFilter::Paz(p)) = digital.filter.as_mut() {
            p.zeros.clear();
            p.poles = vec![Complex64::new(0.5, 0.0)];
        }
        epoch.stages.push(digital);
        assert_eq!(paz_of_epoch(&epoch), Some(paz.clone()));
        if let Some(qn_dsp::RespFilter::Paz(p)) = epoch.stages[0].filter.as_mut() {
            p.laplace_hz = true;
        }
        assert!(paz_of_epoch(&epoch).is_some_and(|p| p.hertz));
        // Counts per nm/s are a billion times as many per m/s.
        epoch.stages[0].input_units = "NM/S".into();
        let nano = paz_of_epoch(&epoch).expect("nm/s is ground motion");
        assert_eq!(nano.input_units, ResponseUnits::Velocity);
        assert_eq!(nano.sensitivity, 2.5e18);
        epoch.stages[0].input_units = "COUNTS".into();
        assert_eq!(paz_of_epoch(&epoch), None);
        let mut flat = qn_dsp::RespEpoch::from_paz(&nslc, &paz, "IU.xml");
        flat.sensitivity = None;
        flat.stages[0].gain = None;
        assert_eq!(paz_of_epoch(&flat), None);
    }

    /// A broadband channel's StationXML: an analogue poles-and-zeros
    /// stage, a digitiser and a FIR filter, as FDSN serves them.
    const BROADBAND_XML: &str = r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="IU"><Station code="MAJO">
    <Latitude>36.5457</Latitude><Longitude>138.2041</Longitude><Elevation>399</Elevation>
    <Channel code="BHZ" locationCode="00" startDate="2017-01-01T00:00:00Z">
      <Latitude>36.5457</Latitude><Longitude>138.2041</Longitude><Elevation>399</Elevation>
      <Depth>0</Depth><Azimuth>0</Azimuth><Dip>-90</Dip><SampleRate>40</SampleRate>
      <Response>
        <InstrumentSensitivity><Value>2.4e9</Value><Frequency>0.05</Frequency>
          <InputUnits><Name>M/S</Name></InputUnits><OutputUnits><Name>COUNTS</Name></OutputUnits>
        </InstrumentSensitivity>
        <Stage number="1">
          <PolesZeros>
            <InputUnits><Name>M/S</Name></InputUnits><OutputUnits><Name>V</Name></OutputUnits>
            <PzTransferFunctionType>LAPLACE (RADIANS/SECOND)</PzTransferFunctionType>
            <NormalizationFactor>3.9488e17</NormalizationFactor>
            <NormalizationFrequency>0.05</NormalizationFrequency>
            <Zero number="0"><Real>0</Real><Imaginary>0</Imaginary></Zero>
            <Zero number="1"><Real>0</Real><Imaginary>0</Imaginary></Zero>
            <Pole number="0"><Real>-0.01234</Real><Imaginary>0.01234</Imaginary></Pole>
            <Pole number="1"><Real>-0.01234</Real><Imaginary>-0.01234</Imaginary></Pole>
            <Pole number="2"><Real>-39.18</Real><Imaginary>49.12</Imaginary></Pole>
            <Pole number="3"><Real>-39.18</Real><Imaginary>-49.12</Imaginary></Pole>
            <Pole number="4"><Real>-1.0e4</Real><Imaginary>0</Imaginary></Pole>
          </PolesZeros>
          <StageGain><Value>1500</Value><Frequency>0.05</Frequency></StageGain>
        </Stage>
        <Stage number="2">
          <Coefficients>
            <InputUnits><Name>V</Name></InputUnits><OutputUnits><Name>COUNTS</Name></OutputUnits>
            <CfTransferFunctionType>DIGITAL</CfTransferFunctionType>
          </Coefficients>
          <Decimation><InputSampleRate>40</InputSampleRate><Factor>1</Factor>
            <Offset>0</Offset><Delay>0</Delay><Correction>0</Correction></Decimation>
          <StageGain><Value>1.6e6</Value><Frequency>0.05</Frequency></StageGain>
        </Stage>
        <Stage number="3">
          <FIR>
            <InputUnits><Name>COUNTS</Name></InputUnits><OutputUnits><Name>COUNTS</Name></OutputUnits>
            <Symmetry>NONE</Symmetry>
            <NumeratorCoefficient i="0">0.25</NumeratorCoefficient>
            <NumeratorCoefficient i="1">0.5</NumeratorCoefficient>
            <NumeratorCoefficient i="2">0.25</NumeratorCoefficient>
          </FIR>
          <Decimation><InputSampleRate>40</InputSampleRate><Factor>1</Factor>
            <Offset>0</Offset><Delay>0</Delay><Correction>0</Correction></Decimation>
          <StageGain><Value>1</Value><Frequency>0.05</Frequency></StageGain>
        </Stage>
      </Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#;

    /// A channel whose response the store holds reads as it read when its
    /// StationXML was fetched: the channel-level listing (a sensitivity,
    /// no poles and zeros) gets the stored epoch's poles and zeros, a bare
    /// channel the whole epoch, and both come out again exactly.
    #[test]
    fn a_stored_response_reads_as_a_fetched_one() {
        use crate::responses::{ResponseStore, install_responses};
        let _guard = crate::responses::INSTALL_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        install_responses(ResponseStore::open_in_memory().unwrap());
        let fetched = qn_net::parse_station_xml(BROADBAND_XML).unwrap();
        assert!(fetched[0].channels[0].paz.is_some());
        assert!(crate::responses::import_stationxml_str(BROADBAND_XML, "IU.xml").unwrap() > 0);

        let at = 1_797_600_000.0;
        let mut listed = fetched.clone();
        listed[0].channels[0].paz = None;
        let before = listed.clone();
        let fills = enrich_stations_from_response_db(&mut listed, at);
        assert_eq!(listed, fetched);
        assert_eq!(fills.stripped(&listed), before);

        // Nothing but the channel: the sensitivity, its frequency and the
        // units come from the store too.
        let mut bare = fetched.clone();
        let ch = &mut bare[0].channels[0];
        ch.paz = None;
        ch.sensitivity = None;
        ch.sensitivity_freq = None;
        ch.units = qn_core::ResponseUnits::default();
        let before = bare.clone();
        let fills = enrich_stations_from_response_db(&mut bare, at);
        assert_eq!(stations_at(&bare, at), fetched);
        assert!(fills.strip(&mut bare));
        assert_eq!(bare, before);

        // Poles and zeros of the channel's own are never replaced.
        let mut own = fetched.clone();
        if let Some(paz) = own[0].channels[0].paz.as_mut() {
            paz.normalization = 1.0;
        }
        let kept = own.clone();
        assert_eq!(
            enrich_stations_from_response_db(&mut own, at),
            ResponseFills::default()
        );
        assert_eq!(own, kept);
        install_responses(ResponseStore::open_in_memory().unwrap());
    }

    /// Metadata that ended before the data does not keep the user's
    /// response out: the store's epoch is added with its dates, and taken
    /// out again; the epoch of another time is not touched.
    #[test]
    fn a_stored_response_covers_what_the_metadata_does_not() {
        use crate::responses::{ResponseStore, install_responses};
        let _guard = crate::responses::INSTALL_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        install_responses(ResponseStore::open_in_memory().unwrap());
        let fetched = qn_net::parse_station_xml(BROADBAND_XML).unwrap();
        crate::responses::import_stationxml_str(BROADBAND_XML, "IU.xml").unwrap();

        let at = 1_797_600_000.0;
        let whole = &fetched[0].channels[0];
        let mut ended = fetched.clone();
        ended[0].channels[0] = without_response(whole, Some(0.0), Some(1.0));
        let before = ended.clone();
        let nslc = fetched[0].nslcs().remove(0);
        assert_eq!(ended[0].channel(&nslc, Some(at)), None);
        let fills = enrich_stations_from_response_db(&mut ended, at);
        assert_eq!(ended[0].channels.len(), 2);
        assert_eq!(ended[0].channels[0], before[0].channels[0]);
        let added = ended[0].channel(&nslc, Some(at)).expect("added");
        assert_eq!(added.paz, whole.paz);
        assert_eq!(added.start, whole.start);
        assert_eq!(fills.stripped(&ended), before);

        // Of this very channel only: metadata of location 00 say that
        // another instrument stood there; the store has 10 alone.
        install_responses(ResponseStore::open_in_memory().unwrap());
        let other = BROADBAND_XML.replace("locationCode=\"00\"", "locationCode=\"10\"");
        crate::responses::import_stationxml_str(&other, "IU.xml").unwrap();
        let mut undated = before.clone();
        let place = without_response(whole, None, None);
        undated[0].channels.push(place);
        for listed in [before, undated] {
            let mut filled = listed.clone();
            let none = enrich_stations_from_response_db(&mut filled, at);
            assert_eq!((none, filled), (ResponseFills::default(), listed));
        }
        install_responses(ResponseStore::open_in_memory().unwrap());
    }

    /// Of several epochs an offline channel is the one that covers the
    /// data, with the first response known for that time; when none covers
    /// it, a channel without dates and with an unknown response.
    #[test]
    fn an_offline_channel_is_the_epoch_that_covers_the_data() {
        let ended = |mut ch: ChannelInfo, end: f64| {
            ch.end = Some(end);
            ch
        };
        let nslcs = [Nslc::new("XX", "AAA", "00", "HHZ")];
        let hints = [
            station(
                "AAA",
                24.0,
                "Alpha",
                vec![
                    ended(channel("HHZ", 100.0, Some(1.0)), 200.0),
                    channel("HHZ", 200.0, None),
                ],
            ),
            station("AAA", 24.0, "", vec![channel("HHZ", 150.0, Some(3.0))]),
        ];
        let at = |t| {
            let built = build_offline_stations(&nslcs, &HashMap::new(), &hints, t);
            let ch = built[0].channel(&nslcs[0], Some(t)).expect("listed");
            (ch.start, ch.sensitivity)
        };
        assert_eq!(at(150.0), (Some(100.0), Some(1.0)));
        assert_eq!(at(250.0), (Some(150.0), Some(3.0)));
        assert_eq!(at(50.0), (None, None));
    }

    /// When a later hint carries both an undated response and a dated one
    /// covering the data, the dated epoch wins; when the dated epoch has no
    /// response, the undated response is used instead.
    #[test]
    fn offline_stations_prefer_dated_response_over_undated() {
        let undated_response = ChannelInfo {
            loc: "00".into(),
            cha: "HHZ".into(),
            rate: 100.0,
            azimuth: f64::NAN,
            start: None,
            end: None,
            sensitivity: Some(9e9),
            sensitivity_freq: Some(1.0),
            ..ChannelInfo::default()
        };
        let nslcs = [Nslc::new("XX", "AAA", "00", "HHZ")];
        let empty = station("AAA", 24.0, "Alpha", Vec::new());

        let dated_response = station(
            "AAA",
            24.0,
            "",
            vec![undated_response.clone(), channel("HHZ", 100.0, Some(1.0))],
        );
        let built = build_offline_stations(
            &nslcs,
            &HashMap::new(),
            &[empty.clone(), dated_response],
            150.0,
        );
        let ch = built[0].channel(&nslcs[0], Some(150.0)).expect("listed");
        assert_eq!((ch.start, ch.sensitivity), (Some(100.0), Some(1.0)));

        let dated_no_response = station(
            "AAA",
            24.0,
            "",
            vec![channel("HHZ", 100.0, None), undated_response],
        );
        let built =
            build_offline_stations(&nslcs, &HashMap::new(), &[empty, dated_no_response], 150.0);
        let ch = built[0].channel(&nslcs[0], Some(150.0)).expect("listed");
        assert_eq!((ch.start, ch.sensitivity), (None, Some(9e9)));
    }

    #[test]
    fn record_keeps_located_stations_and_counts_only_real_changes() {
        let reg = StationRegistry::new();
        assert!(reg.is_empty());
        assert_eq!(reg.revision(), 0);
        let unlocated = station("NOPE", f64::NAN, "", Vec::new());
        assert!(!reg.record([&unlocated]), "no coordinates, nothing learned");
        assert_eq!(reg.revision(), 0);

        let a = station("AAA", 24.0, "Alpha", vec![channel("HHZ", 0.0, Some(1e9))]);
        assert!(reg.record([&a]));
        assert_eq!(reg.revision(), 1);
        // The same metadata again (NaN azimuth included) is no change.
        assert!(!reg.record([&a.clone()]));
        assert_eq!(reg.revision(), 1);
        assert!(reg.knows(&a.id));
        assert!(!reg.knows(&unlocated.id));
        assert_eq!(reg.len(), 1);
        // NaN is not equal to itself: compare what is printed.
        assert_eq!(format!("{:?}", reg.get(&a.id)), format!("{:?}", Some(a)));
    }

    #[test]
    fn record_merges_coordinates_names_and_channel_epochs() {
        let reg = StationRegistry::new();
        let first = station("AAA", 24.0, "Alpha", vec![channel("HHZ", 0.0, Some(1e9))]);
        reg.record([&first]);

        // New coordinates win; a bare station-code name does not replace a
        // real one; the epoch seen again keeps its response; a new epoch is
        // added.
        let later = station(
            "AAA",
            24.5,
            "AAA",
            vec![channel("HHZ", 0.0, None), channel("HHN", 0.0, Some(2e9))],
        );
        assert!(reg.record([&later]));
        let got = reg.get(&first.id).expect("known");
        assert_eq!(got.lat, 24.5);
        assert_eq!(got.name, "Alpha");
        assert_eq!(got.channels.len(), 2);
        assert_eq!(got.channels[0].sensitivity, Some(1e9));
        assert_eq!(got.channels[1].cha, "HHN");

        // A new real name replaces the old one.
        let renamed = station("AAA", 24.5, "Alpha Hill", Vec::new());
        assert!(reg.record([&renamed]));
        assert_eq!(reg.get(&first.id).expect("known").name, "Alpha Hill");
    }

    #[test]
    fn forget_drops_entries_and_moves_the_revision() {
        let reg = StationRegistry::new();
        let a = station("AAA", 24.0, "Alpha", Vec::new());
        let b = station("BBB", 23.0, "Beta", Vec::new());
        reg.record([&a, &b]);
        let rev = reg.revision();
        assert!(!reg.forget([&StationId::new("XX", "ZZZ")]));
        assert_eq!(reg.revision(), rev);
        assert!(reg.forget([&a.id]));
        assert!(reg.revision() > rev);
        assert_eq!(reg.snapshot(), vec![b]);
    }

    #[test]
    fn clones_share_one_registry() {
        let reg = StationRegistry::new();
        let other = reg.clone();
        other.record([&station("AAA", 24.0, "Alpha", Vec::new())]);
        assert_eq!(reg.len(), 1);
        assert_eq!(reg.revision(), other.revision());
        let debug = format!("{reg:?}");
        assert!(debug.contains("stations: 1"), "{debug}");
    }

    #[test]
    fn stations_for_lists_each_known_station_once() {
        let reg = StationRegistry::new();
        reg.record([
            &station("BBB", 23.0, "Beta", Vec::new()),
            &station("AAA", 24.0, "Alpha", Vec::new()),
        ]);
        let nslcs = [
            Nslc::new("XX", "BBB", "00", "HHZ"),
            Nslc::new("XX", "BBB", "00", "HHN"),
            Nslc::new("XX", "AAA", "00", "HHZ"),
            Nslc::new("XX", "CCC", "00", "HHZ"),
        ];
        let ids: Vec<String> = reg
            .stations_for(&nslcs)
            .iter()
            .map(|s| s.id.to_string())
            .collect();
        assert_eq!(ids, ["XX.AAA", "XX.BBB"]);
    }

    #[test]
    fn fill_missing_adds_only_what_a_station_lacks() {
        let reg = StationRegistry::new();
        reg.record([&station(
            "AAA",
            24.0,
            "Alpha",
            vec![
                channel("HHZ", 0.0, Some(1e9)),
                channel("HHN", 500.0, Some(3e9)),
            ],
        )]);
        let mut retired = channel("HHE", 0.0, None);
        retired.end = Some(50.0);
        let mut placeholder = vec![station(
            "AAA",
            f64::NAN,
            "AAA",
            vec![
                channel("HHZ", 0.0, None),
                channel("HHN", 0.0, None),
                retired,
            ],
        )];
        reg.record([&station(
            "AAA",
            24.0,
            "",
            vec![channel("HHE", 0.0, Some(7.0))],
        )]);
        assert!(reg.fill_missing(&mut placeholder, 100.0));
        let st = &placeholder[0];
        assert_eq!((st.lat, st.lon, st.elev_m), (24.0, 121.0, 10.0));
        assert_eq!(st.name, "Alpha");
        assert_eq!(st.channels[0].sensitivity, Some(1e9));
        assert_eq!(
            st.channels[1].sensitivity, None,
            "the learned HHN epoch starts later"
        );
        assert_eq!(
            st.channels[2].sensitivity, None,
            "a retired epoch does not take today's response"
        );
        let hhe = Nslc::new("XX", "AAA", "00", "HHE");
        let now = st.channel(&hhe, Some(100.0)).and_then(|c| c.sensitivity);
        assert_eq!(now, Some(7.0), "the epoch learned stands beside it");
        assert!(!reg.fill_missing(&mut placeholder, 100.0), "nothing left");

        // An entry without dates does not take a dated response: at another
        // time it would be that of another instrument.
        let undated = ChannelInfo {
            start: None,
            ..channel("HHN", 0.0, None)
        };
        let mut streamed = vec![station("AAA", 24.0, "Alpha", vec![undated])];
        assert!(reg.fill_missing(&mut streamed, 600.0));
        let hhn = Nslc::new("XX", "AAA", "00", "HHN");
        let gain = |t| streamed[0].channel(&hhn, Some(t)).unwrap().sensitivity;
        assert_eq!((gain(400.0), gain(600.0)), (None, Some(3e9)));

        // What a station already has is never replaced.
        let mut own = vec![station(
            "AAA",
            23.0,
            "Own",
            vec![channel("HHZ", 0.0, Some(5.0))],
        )];
        assert!(!reg.fill_missing(&mut own, 100.0));
        assert_eq!(own[0].lat, 23.0);
        assert_eq!(own[0].channels[0].sensitivity, Some(5.0));

        // Without a time, coordinates fill but responses do not.
        let mut timeless = vec![station(
            "AAA",
            f64::NAN,
            "",
            vec![channel("HHZ", 0.0, None)],
        )];
        assert!(reg.fill_missing(&mut timeless, f64::NAN));
        assert_eq!(timeless[0].lat, 24.0);
        assert_eq!(timeless[0].channels[0].sensitivity, None);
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
        let merged = merge_subscribed_stations(fetched, &sub, &fallback, 0.0);
        assert_eq!(merged.len(), 1);
        assert!((merged[0].lat - 24.173).abs() < 1e-6);
        assert!((merged[0].lon - 121.595).abs() < 1e-6);
        assert_eq!(merged[0].name, "Nanao");
    }

    /// Codes no hint or global entry knows take the bundled GDMS list: by
    /// id as written, as TW, then by station code alone; others get a
    /// placeholder. Each channel is listed once, with the hint's details
    /// when one has them.
    #[test]
    fn offline_stations_fall_back_to_the_bundled_gdms_list() {
        let nslcs = vec![
            Nslc::new("CWASN", "ANP", "", "HHZ"),
            Nslc::new("TW", "ALS", "", "HHZ"),
            Nslc::new("TW", "ALS", "", "HHE"),
            Nslc::new("TW", "ALS", "", "HHZ"),
            Nslc::new("XX", "BAC", "10", "HHN"),
            Nslc::new("ZZ", "NOPE", "", "EHZ"),
        ];
        let hint = Station {
            id: StationId::new("ZZ", "NOPE"),
            lat: f64::NAN,
            lon: f64::NAN,
            elev_m: 3.0,
            name: "Hinted".into(),
            channels: vec![ChannelInfo {
                loc: String::new(),
                cha: "EHZ".into(),
                rate: 250.0,
                ..ChannelInfo::default()
            }],
        };
        let rates = HashMap::from([(nslcs[1].clone(), 50.0)]);
        for _ in 0..2 {
            let stations = build_offline_stations(&nslcs, &rates, std::slice::from_ref(&hint), 0.0);
            let summary: Vec<(String, f64, f64, f64, String)> = stations
                .iter()
                .map(|s| (s.id.to_string(), s.lat, s.lon, s.elev_m, s.name.clone()))
                .collect();
            let names: Vec<&str> = summary.iter().map(|s| s.0.as_str()).collect();
            assert_eq!(names, ["CWASN.ANP", "TW.ALS", "XX.BAC", "ZZ.NOPE"]);
            assert_eq!(
                (summary[0].1, summary[0].2, summary[0].3),
                (25.1828, 121.5293, 836.0)
            );
            assert_eq!(
                (summary[1].1, summary[1].2, summary[1].3),
                (23.5084, 120.8134, 2417.0)
            );
            assert_eq!((summary[2].1, summary[2].2), (24.9975, 121.4418));
            assert_eq!(summary[3].4, "Hinted", "the last fallback is any hint");
            assert!(summary[3].1.is_nan());
            let als: Vec<(&str, f64, f64, f64)> = stations[1]
                .channels
                .iter()
                .map(|c| (c.cha.as_str(), c.rate, c.azimuth, c.dip))
                .collect();
            assert_eq!(als, [("HHZ", 50.0, 0.0, -90.0), ("HHE", 100.0, 90.0, 0.0)]);
            assert_eq!(stations[2].channels[0].loc, "10");
            assert_eq!(stations[3].channels.len(), 1);
            assert_eq!(stations[3].channels[0].rate, 250.0);
        }
    }

    /// A hint channel with no location code.
    fn hinted_channel(cha: &str, rate: f64) -> ChannelInfo {
        ChannelInfo {
            loc: String::new(),
            cha: cha.into(),
            rate,
            ..ChannelInfo::default()
        }
    }

    /// `(net, sta, cha)` triples as channels with no location code.
    fn subscribed(list: &[(&str, &str, &str)]) -> Vec<Nslc> {
        list.iter()
            .map(|(net, sta, cha)| Nslc::new(net, sta, "", cha))
            .collect()
    }

    /// Each station as `id lat lon elev "name" [loc.cha@rate …]`, NaN shown.
    fn offline_summary(stations: &[Station]) -> Vec<String> {
        stations
            .iter()
            .map(|s| {
                let channels: Vec<String> = s
                    .channels
                    .iter()
                    .map(|c| format!("{}.{}@{}", c.loc, c.cha, c.rate))
                    .collect();
                format!(
                    "{} {} {} {} {:?} [{}]",
                    s.id,
                    s.lat,
                    s.lon,
                    s.elev_m,
                    s.name,
                    channels.join(" ")
                )
            })
            .collect()
    }

    /// Several hints with one id: the first located one gives the station,
    /// the first of all when none is located, and a channel the station
    /// lacks comes from the first hint of that id, in hint order, that lists
    /// it.
    #[test]
    fn offline_stations_take_the_first_hint_of_an_id() {
        let hints = vec![
            station(
                "UNL",
                f64::NAN,
                "Unlocated",
                vec![hinted_channel("HHN", 1.0)],
            ),
            station("TWO", 10.0, "First", vec![hinted_channel("HHZ", 2.0)]),
            station("UNL", 30.0, "Located", vec![hinted_channel("HHZ", 3.0)]),
            station(
                "TWO",
                20.0,
                "Second",
                vec![hinted_channel("HHZ", 4.0), hinted_channel("HHN", 5.0)],
            ),
            station(
                "DUP",
                f64::NAN,
                "DupFirst",
                vec![hinted_channel("HHZ", 6.0)],
            ),
            station(
                "DUP",
                f64::NAN,
                "DupSecond",
                vec![hinted_channel("HHZ", 7.0), hinted_channel("HHE", 8.0)],
            ),
            station(
                "UNL",
                40.0,
                "LocatedLater",
                vec![hinted_channel("HHE", 9.0)],
            ),
        ];
        let nslcs = subscribed(&[
            ("XX", "UNL", "HHE"),
            ("XX", "TWO", "HHZ"),
            ("XX", "DUP", "HHE"),
            ("XX", "UNL", "HHZ"),
            ("XX", "TWO", "HHN"),
            ("XX", "UNL", "HHN"),
            ("XX", "TWO", "HHE"),
            ("XX", "DUP", "HHZ"),
            ("XX", "TWO", "HHZ"),
        ]);
        let stations = build_offline_stations(&nslcs, &HashMap::new(), &hints, 0.0);
        assert_eq!(
            offline_summary(&stations),
            [
                r#"XX.DUP NaN 121 10 "DupFirst" [.HHZ@6 .HHE@8]"#,
                r#"XX.TWO 10 121 10 "First" [.HHZ@2 .HHN@5 .HHE@100]"#,
                r#"XX.UNL 30 121 10 "Located" [.HHZ@3 .HHE@9 .HHN@1]"#,
            ]
        );
    }

    /// The bundled list knows each station under its own network, as TW
    /// and, for any other network, by its code alone; that code match beats
    /// a hint without coordinates, whose channels still count, and a located
    /// hint beats the list.
    #[test]
    fn offline_stations_find_gdms_stations_by_id_as_tw_and_by_code() {
        let hints = vec![
            Station {
                id: StationId::new("XX", "ALS"),
                lat: f64::NAN,
                lon: f64::NAN,
                elev_m: 0.0,
                name: "HintOnly".into(),
                channels: vec![hinted_channel("HHZ", 50.0)],
            },
            Station {
                id: StationId::new("CWASN", "ANP"),
                lat: 1.0,
                lon: 2.0,
                elev_m: 3.0,
                name: "Hinted".into(),
                channels: Vec::new(),
            },
        ];
        let nslcs = subscribed(&[
            ("XX", "ALS", "HHZ"),
            ("TW", "ALS", "HHZ"),
            ("CWASN", "ALS", "HHZ"),
            ("TSMIP", "A002", "HLZ"),
            ("TW", "A002", "HLZ"),
            ("XX", "TAP002", "HLZ"),
            ("CWASN", "ANP", "HHZ"),
            ("PB", "B001", "EHZ"),
        ]);
        let stations = build_offline_stations(&nslcs, &HashMap::new(), &hints, 0.0);
        assert_eq!(
            offline_summary(&stations),
            [
                r#"CWASN.ALS 23.5084 120.8134 2417 "" [.HHZ@100]"#,
                r#"CWASN.ANP 1 2 3 "Hinted" [.HHZ@100]"#,
                r#"PB.B001 NaN NaN 0 "" [.EHZ@100]"#,
                r#"TSMIP.A002 25.1258 121.4669 10 "TAP002" [.HLZ@100]"#,
                r#"TW.A002 25.1258 121.4669 10 "TAP002" [.HLZ@100]"#,
                r#"TW.ALS 23.5084 120.8134 2417 "" [.HHZ@100]"#,
                r#"XX.ALS 23.5084 120.8134 2417 "" [.HHZ@50]"#,
                r#"XX.TAP002 25.1258 121.4669 10 "TAP002" [.HLZ@100]"#,
            ]
        );
    }

    /// Every TSMIP station of the bundled list has a place under the code
    /// its miniSEED carries (`TW.A002`), five characters or fewer, and its
    /// older code leads to it.
    #[test]
    fn every_tsmip_station_is_found_by_its_miniseed_code() {
        let gdms = gdms_list();
        let tsmip: Vec<&Station> = gdms.stations.iter().filter(|s| s.id.net == TSMIP).collect();
        assert_eq!(tsmip.len(), 533);
        for st in tsmip {
            let code = st.id.sta.as_str();
            assert!(code.len() <= 5 && !code.contains('('), "{code}");
            let found = gdms.find(&StationId::new("TW", code)).expect(code);
            assert_eq!((found.lat, found.lon), (st.lat, st.lon), "{code}");
            assert_eq!(tsmip_code(&st.name), Some(code), "{}", st.name);
            assert_eq!(tsmip_code(code), None, "{code} is no older code");
        }
        assert_eq!(tsmip_code("ALS"), None);
        assert_eq!(tsmip_code("TAP999"), None);
    }

    /// Stations come sorted by id whatever the order of the channels or the
    /// hints; a station's channels keep the order they were first asked for.
    #[test]
    fn offline_stations_come_sorted_by_id_with_channels_in_first_seen_order() {
        let hints = vec![
            station("ORD", 22.0, "Ord", Vec::new()),
            Station {
                id: StationId::new("AA", "ORD"),
                ..station("ORD", 23.0, "AaOrd", Vec::new())
            },
        ];
        let nslcs = subscribed(&[
            ("XX", "ORD", "HHN"),
            ("ZZ", "NONE", "EHZ"),
            ("AA", "ORD", "HHZ"),
            ("XX", "ORD", "HHZ"),
            ("XX", "ORD", "HHN"),
            ("XX", "ORD", "HHE"),
        ]);
        let expected = [
            r#"AA.ORD 23 121 10 "AaOrd" [.HHZ@100]"#,
            r#"XX.ORD 22 121 10 "Ord" [.HHN@100 .HHZ@100 .HHE@100]"#,
            r#"ZZ.NONE NaN NaN 0 "" [.EHZ@100]"#,
        ];
        let forward = build_offline_stations(&nslcs, &HashMap::new(), &hints, 0.0);
        assert_eq!(offline_summary(&forward), expected);
        let reversed_hints: Vec<Station> = hints.iter().rev().cloned().collect();
        let again = build_offline_stations(&nslcs, &HashMap::new(), &reversed_hints, 0.0);
        assert_eq!(offline_summary(&again), expected);
        let reversed: Vec<Nslc> = nslcs.iter().rev().cloned().collect();
        let backwards = build_offline_stations(&reversed, &HashMap::new(), &hints, 0.0);
        assert_eq!(
            offline_summary(&backwards),
            [
                expected[0],
                r#"XX.ORD 22 121 10 "Ord" [.HHE@100 .HHN@100 .HHZ@100]"#,
                expected[2],
            ]
        );
    }

    /// The only test of this binary that installs a global catalogue: the
    /// catalogue is a process static.
    #[test]
    fn global_catalog_fills_missing_coords_and_fdsn_overrides_it() {
        let cat = qn_net::GlobalStationCatalog::parse_tsv(
            "JP\tJMJ\t24.7900\t125.2800\t40.0\tMiyakojima\t0\t2013\n\
             TW\tNACB\t24.0000\t121.0000\t10.0\tGlobalOld\t1\t\n\
             CWASN\tBGSB\t24.5000\t120.5000\t5.0\tGlobalBgsb\t1\t\n\
             XX\tGLB\t23.0000\t120.0000\t1.0\tGlobalGlb\t1\t\n",
        );
        qn_net::set_global_catalog(std::sync::Arc::new(cat));

        // The catalogue beats the bundled GDMS list and a hint without
        // coordinates, whose channels still count.
        let unlocated_hint = vec![station(
            "GLB",
            f64::NAN,
            "HintGlb",
            vec![hinted_channel("HHZ", 7.0)],
        )];
        let baseline = build_offline_stations(
            &subscribed(&[("XX", "GLB", "HHZ"), ("CWASN", "BGSB", "HHZ")]),
            &HashMap::new(),
            &unlocated_hint,
            0.0,
        );
        assert_eq!(
            offline_summary(&baseline),
            [
                r#"CWASN.BGSB 24.5 120.5 5 "GlobalBgsb" [.HHZ@100]"#,
                r#"XX.GLB 23 120 1 "GlobalGlb" [.HHZ@7]"#,
            ]
        );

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
        let stations = build_offline_stations(&nslcs, &rates, &fdsn_hint, 0.0);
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

        // The baseline fill: coordinates and a name where they are missing,
        // nothing over what FDSN gave.
        let mut list = vec![
            Station {
                id: StationId::new("JP", "JMJ"),
                lat: f64::NAN,
                lon: f64::NAN,
                elev_m: 0.0,
                name: "JMJ".into(),
                channels: Vec::new(),
            },
            fdsn_hint[0].clone(),
        ];
        assert!(fill_from_global_catalog(&mut list));
        assert!((list[0].lat - 24.79).abs() < 1e-6);
        assert_eq!(list[0].name, "Miyakojima");
        assert_eq!(list[1], fdsn_hint[0]);
        assert!(!fill_from_global_catalog(&mut list), "nothing left");
    }

    #[test]
    fn unit_names_may_come_with_a_description() {
        use ResponseUnits::{Acceleration, Displacement, Velocity};
        for (name, want) in [
            ("M/S", Some((Velocity, 1.0))),
            ("M/S - Velocity in Meters per Second", Some((Velocity, 1.0))),
            ("nm/s", Some((Velocity, 1e9))),
            ("M/S**2 (acceleration)", Some((Acceleration, 1.0))),
            ("M/(S**2)", Some((Acceleration, 1.0))),
            ("M/S**2(ACC)", Some((Acceleration, 1.0))),
            ("ACC CM/S**2", Some((Acceleration, 1e2))),
            ("M (displacement)", Some((Displacement, 1.0))),
            ("Meters per second", None),
            ("GAL", Some((Acceleration, 1e2))),
            ("CM/S**2 - Acceleration", Some((Acceleration, 1e2))),
            ("Ground velocity", Some((Velocity, 1.0))),
            ("NM", Some((Displacement, 1e9))),
            ("V - Volts", None),
            ("COUNTS", None),
            ("", None),
        ] {
            assert_eq!(ground_motion_units(name), want, "{name}");
        }
    }

    /// What the response store filled can be taken out exactly, and
    /// filled again from the store as it is now; values of other origins
    /// stay.
    #[test]
    fn response_fills_strip_exactly_what_the_store_filled() {
        use crate::responses::{ResponseOrigin, ResponseStore, install_responses};
        let _guard = crate::responses::INSTALL_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let store = ResponseStore::open_in_memory().unwrap();
        install_responses(store.clone());
        let xml = |gain: f64, units: &str| {
            format!(
                r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="XX"><Station code="FILL">
    <Channel code="HHZ" locationCode="00" startDate="2018-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>{gain}</Value><Frequency>2.0</Frequency>
        <InputUnits><Name>{units}</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#
            )
        };
        let epochs = |gain, units| {
            crate::responses::parse_stationxml_responses(&xml(gain, units), "x.xml").unwrap()
        };
        store
            .insert_epochs(epochs(500.0, "M/S**2"), ResponseOrigin::User)
            .unwrap();

        let at = 1_600_000_000.0;
        let original = vec![station(
            "FILL",
            23.0,
            "Fill",
            vec![channel("HHZ", 0.0, None), channel("HHN", 0.0, Some(7.0))],
        )];
        // Channel responses only: the helper's azimuth is NaN.
        let responses = |list: &[Station]| -> Vec<_> {
            list[0]
                .channels
                .iter()
                .map(|c| (c.sensitivity, c.sensitivity_freq, c.units.clone()))
                .collect()
        };
        let mut stations = original.clone();
        let fills = enrich_stations_from_response_db(&mut stations, at);
        let nslc = Nslc::new("XX", "FILL", "00", "HHZ");
        let hhz = stations[0].channel(&nslc, Some(at)).unwrap();
        assert_eq!(hhz.sensitivity, Some(500.0));
        assert_eq!(hhz.sensitivity_freq, Some(2.0));
        assert_eq!(hhz.units, qn_core::ResponseUnits::Acceleration);
        // From 2018 on, as the store has it: not for the years before.
        assert!(
            !stations[0]
                .channel(&nslc, Some(1.0e9))
                .unwrap()
                .has_response()
        );
        assert_eq!(stations[0].channels[1].sensitivity, Some(7.0));
        assert_eq!(responses(&fills.stripped(&stations)), responses(&original));
        assert_eq!(
            enrich_stations_from_response_db(&mut stations.clone(), f64::NAN),
            ResponseFills::default()
        );

        // Replaced in the store: strip, fill again, the new value, per
        // m/s² like every other.
        store.clear().unwrap();
        store
            .insert_epochs(epochs(8.0, "CM/S**2"), ResponseOrigin::User)
            .unwrap();
        assert!(fills.strip(&mut stations));
        assert_eq!(responses(&stations), responses(&original));
        let fills = enrich_stations_from_response_db(&mut stations, at);
        let hhz = stations[0].channel(&nslc, Some(at)).unwrap();
        assert_eq!(hhz.sensitivity, Some(800.0));

        // Deleted: strip, nothing to fill.
        store.clear().unwrap();
        assert!(fills.strip(&mut stations));
        assert_eq!(
            enrich_stations_from_response_db(&mut stations, at),
            ResponseFills::default()
        );
        assert_eq!(responses(&stations), responses(&original));
        // A value someone else set since is not the store's to take.
        stations[0].channels[0].sensitivity = Some(9.0);
        assert!(!fills.strip(&mut stations));
        assert_eq!(stations[0].channels[0].sensitivity, Some(9.0));
    }
}
