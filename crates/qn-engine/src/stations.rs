//! The station registry (docs/STATE.md R3, P14): what the engines of one
//! process have learned about stations, and the rules that build station
//! metadata from it, the global station catalogue, the bundled GDMS list and
//! the response database.
//!
//! The desktop shell builds one [`StationRegistry`] inside
//! [`crate::SharedState`]. The live engine and every manual engine read and
//! write that one, so coordinates or responses one engine learns reach the
//! others (D20). An engine without shared state keeps a private registry.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};

use qn_core::{ChannelInfo, Epoch, Nslc, Station, StationId};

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
            for ch in st.channels.iter_mut() {
                if has_response(ch) || !ch.active_at(at) {
                    continue;
                }
                if let Some(src) = learned.channels.iter().find(|c| {
                    c.loc == ch.loc && c.cha == ch.cha && has_response(c) && c.active_at(at)
                }) {
                    copy_response(ch, src);
                    changed = true;
                }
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

/// A usable sensitivity, or poles and zeros.
fn has_response(ch: &ChannelInfo) -> bool {
    ch.paz.is_some() || ch.sensitivity.is_some_and(|v| v.is_finite() && v != 0.0)
}

fn copy_response(to: &mut ChannelInfo, from: &ChannelInfo) {
    to.sensitivity = from.sensitivity;
    to.sensitivity_freq = from.sensitivity_freq;
    to.units = from.units.clone();
    to.paz.clone_from(&from.paz);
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
                if !has_response(&next) && has_response(prev) {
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

fn same_epoch(a: &ChannelInfo, b: &ChannelInfo) -> bool {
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

/// What [`enrich_stations_from_response_db`] wrote into a station list:
/// for each channel it filled, the value it wrote and what was there
/// before. An engine keeps it beside its stations so that, when the response
/// store changes, it can take exactly those values out again and fill from
/// the store as it is now, and so that it never hands them to the shared
/// registry, where they would outlive a deleted response (docs/STATE.md
/// D18).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ResponseFills(Vec<ResponseFill>);

#[derive(Clone, Debug, PartialEq)]
struct ResponseFill {
    id: StationId,
    loc: String,
    cha: String,
    start: Option<Epoch>,
    end: Option<Epoch>,
    /// The sensitivity written.
    filled: f64,
    sensitivity: Option<f64>,
    sensitivity_freq: Option<f64>,
    units: qn_core::ResponseUnits,
}

impl ResponseFills {
    /// Puts back what each filled channel of `stations` held before, where
    /// the channel still holds the value written. Returns true when anything
    /// was put back.
    pub(crate) fn strip(&self, stations: &mut [Station]) -> bool {
        let mut changed = false;
        for fill in &self.0 {
            let Some(st) = stations.iter_mut().find(|s| s.id == fill.id) else {
                continue;
            };
            for ch in st.channels.iter_mut().filter(|c| {
                c.loc == fill.loc
                    && c.cha == fill.cha
                    && c.start == fill.start
                    && c.end == fill.end
                    && c.sensitivity == Some(fill.filled)
            }) {
                ch.sensitivity = fill.sensitivity;
                ch.sensitivity_freq = fill.sensitivity_freq;
                ch.units = fill.units.clone();
                changed = true;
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

/// Fills each channel that has neither a usable sensitivity nor poles and
/// zeros from the response store at `epoch_s`: overall sensitivity, its
/// frequency (1 Hz when the response gives none) and the ground-motion units
/// its input units name. Does nothing for a non-finite `epoch_s`. Returns
/// what it filled.
pub(crate) fn enrich_stations_from_response_db(
    stations: &mut [Station],
    epoch_s: Epoch,
) -> ResponseFills {
    let mut fills = ResponseFills::default();
    if !epoch_s.is_finite() {
        return fills;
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
                    fills.0.push(ResponseFill {
                        id: st.id.clone(),
                        loc: ch.loc.clone(),
                        cha: ch.cha.clone(),
                        start: ch.start,
                        end: ch.end,
                        filled: sens,
                        sensitivity: ch.sensitivity,
                        sensitivity_freq: ch.sensitivity_freq,
                        units: ch.units.clone(),
                    });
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
    fills
}

/// The bundled `GDMSstations.csv`, parsed once: with the networks it names,
/// and with every station put in `TW`.
fn gdms_stations() -> &'static (Vec<Station>, Vec<Station>) {
    static GDMS: OnceLock<(Vec<Station>, Vec<Station>)> = OnceLock::new();
    GDMS.get_or_init(|| {
        let csv = crate::assets::GDMS_STATIONS_CSV;
        (
            qn_pipeline::stations::parse_station_csv(csv, None).unwrap_or_default(),
            qn_pipeline::stations::parse_station_csv(csv, Some("TW")).unwrap_or_default(),
        )
    })
}

/// Builds station metadata for `channels` (loaded files, a history window,
/// viewport rows) from `hints` (file headers, fetched metadata, registry
/// entries), the global catalogue, the bundled `GDMSstations.csv`, and
/// placeholder stations for unknown codes, so every channel renders and is
/// selectable.
pub(crate) fn build_offline_stations(
    channels: &[Nslc],
    rates: &HashMap<Nslc, f64>,
    hints: &[Station],
) -> Vec<Station> {
    let (gdms_raw, gdms_tw) = gdms_stations();

    let mut by_sta: BTreeMap<StationId, Station> = BTreeMap::new();
    for nslc in channels {
        let sid = nslc.station_id();
        let entry = by_sta.entry(sid.clone()).or_insert_with(|| {
            let global_hit = qn_net::lookup_global_station(&sid).map(|e| e.to_station());
            let matched = hints
                .iter()
                .find(|s| s.id == sid && is_located(s))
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

/// Merges FDSN or learned station metadata with every subscribed stream, so
/// channels from custom or private SeedLink sources stay visible in the
/// channel tree even when FDSN fails or omits those stations, while rich FDSN
/// metadata always wins.
pub(crate) fn merge_subscribed_stations(
    fetched: Vec<Station>,
    subscribed: &[Nslc],
    fallback_hints: &[Station],
) -> Vec<Station> {
    let mut by_id: BTreeMap<StationId, Station> = BTreeMap::new();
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
                if !is_located(existing) && is_located(&st) {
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
        assert!(!reg.fill_missing(&mut placeholder, 100.0), "nothing left");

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
        let merged = merge_subscribed_stations(fetched, &sub, &fallback);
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
            let stations = build_offline_stations(&nslcs, &rates, std::slice::from_ref(&hint));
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

    /// The only test of this binary that installs a global catalogue: the
    /// catalogue is a process static.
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

    /// D18: what the response store filled can be taken out exactly, and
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
        let xml = |gain: f64| {
            format!(
                r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="XX"><Station code="FILL">
    <Channel code="HHZ" locationCode="00" startDate="2018-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>{gain}</Value><Frequency>2.0</Frequency>
        <InputUnits><Name>M/S**2</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#
            )
        };
        let epochs =
            |gain| crate::responses::parse_stationxml_responses(&xml(gain), "x.xml").unwrap();
        store
            .insert_epochs(epochs(500.0), ResponseOrigin::User)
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
        let hhz = &stations[0].channels[0];
        assert_eq!(hhz.sensitivity, Some(500.0));
        assert_eq!(hhz.sensitivity_freq, Some(2.0));
        assert_eq!(hhz.units, qn_core::ResponseUnits::Acceleration);
        assert_eq!(stations[0].channels[1].sensitivity, Some(7.0));
        assert_eq!(responses(&fills.stripped(&stations)), responses(&original));
        assert_eq!(
            enrich_stations_from_response_db(&mut stations.clone(), f64::NAN),
            ResponseFills::default()
        );

        // Replaced in the store: strip, fill again, the new value.
        store.clear().unwrap();
        store
            .insert_epochs(epochs(800.0), ResponseOrigin::User)
            .unwrap();
        assert!(fills.strip(&mut stations));
        assert_eq!(responses(&stations), responses(&original));
        let fills = enrich_stations_from_response_db(&mut stations, at);
        assert_eq!(stations[0].channels[0].sensitivity, Some(800.0));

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
