//! Station metadata: station lists, coordinates and instrument responses.

use std::collections::HashMap;
use std::sync::OnceLock;

use qn_core::{ChannelInfo, Epoch, Nslc, Station, StationId};
use qn_net::{StationQuery, StreamFilter};

use crate::sources::SourceProtocol;

use super::Actor;
use super::api::EngineEvent;
use super::jobs::Job;
use super::streams::{sort_unique, station_query_for, taiwan_fallback_streams};

impl Actor {
    pub(super) fn on_stations(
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

    pub(super) fn refresh_responses(&mut self, clear_missing: bool) {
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

    pub(super) fn remember_known_stations(&mut self) {
        for st in &self.stations {
            if st.lat.is_finite() && st.lon.is_finite() {
                self.known_stations.insert(st.id.clone(), st.clone());
            }
        }
    }

    pub(super) fn ensure_viewport_stations(&mut self) {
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

    pub(super) fn rebuild_stations(&mut self) {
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
    pub(super) fn enrich_missing_station_coords(&mut self) {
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

    pub(super) fn fetch_fdsn_only_stations(&mut self) {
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

    pub(super) fn fetch_source_stations(&mut self, idx: usize) {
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
}

/// Fills each channel that has neither a usable sensitivity nor poles and
/// zeros from the bundled response database at `epoch_s`: overall
/// sensitivity, its frequency (1 Hz when the response gives none) and the
/// ground-motion units its input units name. Does nothing for a non-finite
/// `epoch_s`.
pub(super) fn enrich_stations_from_response_db(stations: &mut [Station], epoch_s: Epoch) {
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

/// Builds station metadata for offline MiniSEED channels from live fallback
/// stations, bundled `GDMSstations.csv`, and placeholder stations for unknown
/// codes so every imported channel renders and is selectable.
pub(super) fn build_offline_stations(
    channels: &[Nslc],
    rates: &HashMap<Nslc, f64>,
    hints: &[Station],
) -> Vec<Station> {
    let (gdms_raw, gdms_tw) = gdms_stations();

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
pub(super) fn merge_subscribed_stations(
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
