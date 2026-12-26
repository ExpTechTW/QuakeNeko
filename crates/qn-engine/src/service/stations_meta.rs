//! Station metadata: station lists, coordinates and instrument responses.
//! What an engine learns goes into the shared [`crate::stations::StationRegistry`]
//! (docs/STATE.md, "Station metadata"), and what the others learned comes back from it.

use std::collections::{HashMap, HashSet};

use qn_core::{ChannelInfo, Epoch, Nslc, Station, StationId};
use qn_net::{StationQuery, StreamFilter};

use crate::sources::SourceProtocol;
use crate::stations::{
    build_offline_stations, enrich_stations_from_response_db, fill_from_global_catalog, is_located,
    merge_subscribed_stations, stations_at,
};
use crate::store::VisibleWindow;

use super::Actor;
use super::api::EngineEvent;
use super::jobs::Job;
use super::streams::{sort_unique, station_queries_for, taiwan_fallback_streams};

impl Actor {
    /// One answer of a station request. What waits for the stations, and the
    /// question to the other sources for those still without coordinates, come
    /// after the `last` one: until then a station may just not have been asked.
    pub(super) fn on_stations(
        &mut self,
        request: u64,
        source_idx: usize,
        result: Result<Vec<Station>, String>,
        last: bool,
    ) {
        let Some(pending) = self.station_requests.get_mut(&source_idx) else {
            return;
        };
        if !pending.contains(&request) {
            return;
        }
        if last {
            pending.remove(&request);
            if pending.is_empty() {
                self.station_requests.remove(&source_idx);
                self.sources[source_idx].stations_pending =
                    self.sources[source_idx].discover_pending;
            }
            self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
        }
        match result {
            Ok(stations) => {
                self.station_registry.record(&stations);
                // Merge new FDSN results with any previously fetched metadata on
                // this source so an enrichment query and the source's own query
                // accumulate rather than overwriting one another.
                let prev = std::mem::take(&mut self.sources[source_idx].stations);
                self.merge_source_stations(source_idx, keep_previous(stations, prev));
                self.rebuild_stations();
            }
            Err(err) => {
                let name = self.sources[source_idx].config.name.clone();
                self.problem(format!("{name} station metadata: {err}"));
                let cur = std::mem::take(&mut self.sources[source_idx].stations);
                self.merge_source_stations(source_idx, cur);
                if !self.sources[source_idx].stations.is_empty() {
                    self.rebuild_stations();
                }
            }
        }
        if !last {
            return;
        }
        self.enrich_missing_station_coords();
        self.refill_catalog_scope();
        self.emit_monitor_circles(false);
        if self.session.workspace().current().origin.is_some() {
            self.emit_event();
        }
        self.pump_waiting();
        self.pump_monitor();
    }

    /// Gives source `idx` its `stations`, each stream of it among them, with
    /// what the shared registry knows of those.
    pub(super) fn merge_source_stations(&mut self, idx: usize, stations: Vec<Station>) {
        let now = self.clock.now();
        let source = &mut self.sources[idx];
        let known = self.station_registry.stations_for(&source.subscribed);
        source.stations = merge_subscribed_stations(stations, &source.subscribed, &known, now);
    }

    /// The time whose responses the stations are given: the middle of the
    /// loaded data, else the event's origin, else now.
    fn response_time(&self) -> Epoch {
        if self.offline_mode
            && let Some((t0, t1)) = self.offline_span
            && t0.is_finite()
            && t1.is_finite()
        {
            0.5 * (t0 + t1)
        } else if let Some(origin) = &self.session.workspace().current().origin
            && origin.hypo.time.is_finite()
        {
            origin.hypo.time
        } else {
            self.effective_now()
        }
    }

    /// Sends the page the stations, each channel as it was then.
    pub(super) fn emit_stations(&mut self) {
        let stations = stations_at(&self.stations, self.response_time());
        self.emit(EngineEvent::StationsUpdated { stations });
    }

    pub(super) fn refresh_responses(&mut self, clear_missing: bool) {
        let epoch_s = self.response_time();
        // `clear_missing` used to drop every sensitivity of an offline
        // engine without poles and zeros, those of the file headers and of
        // FDSN too. Now exactly what the store filled is taken out, every
        // time, so a deleted or replaced epoch leaves.
        let _ = clear_missing;
        if self.offline_mode {
            let fills = std::mem::take(&mut self.response_fills);
            fills.strip(&mut self.stations);
            self.station_registry
                .fill_missing(&mut self.stations, epoch_s);
            self.response_fills = enrich_stations_from_response_db(&mut self.stations, epoch_s);
            self.emit_stations();
        } else {
            // A streaming engine's sources hold only what their services
            // said; the rebuild fills from the store as it is now.
            self.rebuild_stations();
        }
        self.magnitudes_changed();
    }

    /// Keep this engine's located stations in the shared registry, so they
    /// outlive a source switch and reach the other engines.
    /// What the response store filled stays out of the registry.
    pub(super) fn remember_known_stations(&mut self) {
        let stations = self.response_fills.stripped(&self.stations);
        self.station_registry.record(&stations);
    }

    pub(super) fn ensure_viewport_stations(&mut self) {
        if self.offline_mode || self.sources.is_empty() || self.viewport_windows.is_empty() {
            return;
        }
        let located = |n: &Nslc| {
            self.stations
                .iter()
                .any(|st| n.is_station(&st.id) && is_located(st))
        };
        let resolvable_missing = self
            .viewport_windows
            .iter()
            .filter(|w| !located(&w.nslc))
            .map(|w| w.nslc.station_id())
            .any(|sid| {
                self.station_registry.knows(&sid) || qn_net::lookup_global_station(&sid).is_some()
            });
        if resolvable_missing {
            self.rebuild_stations();
        }
    }

    /// On the tick: when the shared registry changed since the last look
    /// (this engine or another learned a station), fill what this engine's
    /// stations lack (docs/STATE.md, "Station metadata").
    pub(super) fn follow_station_registry(&mut self) {
        let revision = self.station_registry.revision();
        if revision == self.station_revision {
            return;
        }
        self.station_revision = revision;
        self.fill_known_stations();
    }

    /// The global station catalogue has loaded (docs/STATE.md, "Station metadata"). A
    /// streaming engine rebuilds its stations; one showing loaded files or a
    /// history window fills its dataset's stations in place, and keeps them.
    pub(super) fn apply_global_catalog(&mut self) {
        if self.offline_mode {
            self.refill_offline_stations();
        } else {
            self.rebuild_stations();
        }
    }

    /// Fills coordinates, names and responses this engine's stations lack
    /// from the shared registry and the global catalogue. A streaming engine
    /// rebuilds only when that would add something, so its own writes to the
    /// registry do not loop.
    fn fill_known_stations(&mut self) {
        if self.offline_mode {
            self.refill_offline_stations();
            return;
        }
        let mut probe = self.stations.clone();
        let now = self.clock.now();
        let fills = self.station_registry.fill_missing(&mut probe, now);
        if fills || fill_from_global_catalog(&mut probe) {
            self.rebuild_stations();
        } else {
            self.ensure_viewport_stations();
        }
    }

    /// The stations of the loaded dataset, filled in place from the shared
    /// registry and the global catalogue; announced when anything changed.
    pub(super) fn refill_offline_stations(&mut self) {
        if self.stations.is_empty() {
            return;
        }
        let at = self
            .offline_span
            .map_or(f64::NAN, |(t0, t1)| 0.5 * (t0 + t1));
        let scope_before = self.scope_station_text();
        let mut changed = self.station_registry.fill_missing(&mut self.stations, at);
        changed |= fill_from_global_catalog(&mut self.stations);
        if !changed {
            return;
        }
        if self.scope_station_text() != scope_before {
            self.magnitudes_changed();
        }
        self.auto_queue_tables();
        self.emit_stations();
        if self.session.workspace().current().origin.is_some() {
            self.emit_event();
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
        let windows: &[VisibleWindow] = if self.sources.is_empty() {
            &[]
        } else {
            &self.viewport_windows
        };
        let mut missing_vp: Vec<Nslc> = windows
            .iter()
            .filter(|win| !by_id.contains_key(&win.nslc.station_id()))
            .map(|win| win.nslc.clone())
            .collect();
        if !missing_vp.is_empty() {
            sort_unique(&mut missing_vp);
            let known = self.station_registry.stations_for(&missing_vp);
            for st in build_offline_stations(&missing_vp, &HashMap::new(), &known, now) {
                if is_located(&st) {
                    by_id.entry(st.id.clone()).or_insert(st);
                }
            }
        }
        let watched = self
            .subscribed
            .iter()
            .chain(windows.iter().map(|win| &win.nslc));
        let mut merged: Vec<Station> = by_id.into_values().collect();
        // What this engine's sources say goes to the shared registry; what
        // other engines learned fills the gaps; the global catalogue is the
        // lowest-priority baseline. Neither overrides configured FDSN data.
        self.station_registry.record(&merged);
        self.station_registry.fill_missing(&mut merged, now);
        fill_from_global_catalog(&mut merged);
        self.response_fills = enrich_stations_from_response_db(&mut merged, now);
        let watchable = stations_at(&watchable_stations(&merged, watched, now), now);
        self.stations = merged;
        self.auto_queue_tables();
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
        let located = located_stations(&self.stations);
        let missing: Vec<Nslc> = self
            .subscribed
            .iter()
            .filter(|n| !located.contains_key(&station_codes(n)))
            .cloned()
            .collect();
        if missing.is_empty() {
            return;
        }
        for idx in 0..self.sources.len() {
            if self.sources[idx].fdsn_client.is_none() {
                continue;
            }
            let to_query: Vec<Nslc> = missing
                .iter()
                .filter(|n| !self.coords_enriched.contains(&(idx, n.station_id())))
                .cloned()
                .collect();
            if to_query.is_empty() {
                continue;
            }
            if self.queue_station_queries(idx, station_queries_for(&to_query)) {
                self.coords_enriched
                    .extend(to_query.iter().map(|n| (idx, n.station_id())));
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
            self.fetch_fdsn_only_station_metadata(idx);
        }
    }

    /// Asks an FDSN-only source for the stations nobody asked it for yet. A
    /// request for some of them may still be out, for example for the
    /// coordinates another source lacks.
    pub(super) fn fetch_fdsn_only_station_metadata(&mut self, idx: usize) {
        let source = &self.sources[idx];
        let filter = StreamFilter::parse(&source.config.filter);
        let mut channels = if !self.subscribed.is_empty() {
            self.subscribed.clone()
        } else if source.config.discover_taiwan && filter.exact_nslcs().is_empty() {
            taiwan_fallback_streams()
        } else {
            filter.exact_nslcs()
        };
        let queries = if !channels.is_empty() {
            channels.retain(|n| !self.coords_enriched.contains(&(idx, n.station_id())));
            station_queries_for(&channels)
        } else if self.station_requests.contains_key(&idx) {
            Vec::new()
        } else {
            filter.to_station_queries()
        };
        if self.queue_station_queries(idx, queries) {
            self.coords_enriched
                .extend(channels.iter().map(|n| (idx, n.station_id())));
        }
    }

    pub(super) fn fetch_source_stations(&mut self, idx: usize) {
        if idx >= self.sources.len() {
            return;
        }
        let sub = self.sources[idx].subscribed.clone();
        if self.queue_station_queries(idx, station_queries_for(&sub)) {
            self.coords_enriched
                .extend(sub.iter().map(|n| (idx, n.station_id())));
            return;
        }
        if !sub.is_empty() {
            let cur = std::mem::take(&mut self.sources[idx].stations);
            self.merge_source_stations(idx, cur);
            self.rebuild_stations();
        }
        self.enrich_missing_station_coords();
    }

    /// Sends `queries` to source `idx` as one request. True while any request
    /// to it is out.
    fn queue_station_queries(&mut self, idx: usize, queries: Vec<StationQuery>) -> bool {
        if !queries.is_empty()
            && let Some(client) = self.sources[idx].fdsn_client.clone()
        {
            self.station_request_seq = self.station_request_seq.wrapping_add(1);
            let request = self.station_request_seq;
            let job = Job::Stations {
                request,
                source_idx: idx,
                client: Box::new(client),
                queries,
            };
            if self.jobs.send(job).is_ok() {
                self.station_requests
                    .entry(idx)
                    .or_default()
                    .insert(request);
            } else {
                self.problem("archive workers have stopped".into());
            }
        }
        let pending = self.station_requests.contains_key(&idx);
        self.sources[idx].stations_pending = pending || self.sources[idx].discover_pending;
        self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
        pending
    }
}

/// `NET` and `STA` of a channel's station.
pub(super) fn station_codes(nslc: &Nslc) -> (&str, &str) {
    (&nslc.net, &nslc.sta)
}

/// The stations with coordinates by their [`station_codes`], the first of
/// each.
pub(super) fn located_stations(stations: &[Station]) -> HashMap<(&str, &str), &Station> {
    let mut by_codes = HashMap::new();
    for station in stations.iter().filter(|s| is_located(s)) {
        by_codes
            .entry((&*station.id.net, &*station.id.sta))
            .or_insert(station);
    }
    by_codes
}

/// `stations` followed by those of `previous` it does not list. One it lists
/// without coordinates keeps the previous ones.
fn keep_previous(mut stations: Vec<Station>, previous: Vec<Station>) -> Vec<Station> {
    let mut index: HashMap<StationId, usize> = HashMap::new();
    for (i, station) in stations.iter().enumerate() {
        index.entry(station.id.clone()).or_insert(i);
    }
    for old in previous {
        if let Some(&i) = index.get(&old.id) {
            let new = &mut stations[i];
            if !is_located(new) && is_located(&old) {
                new.lat = old.lat;
                new.lon = old.lon;
                new.elev_m = old.elev_m;
            }
        } else {
            index.insert(old.id.clone(), stations.len());
            stations.push(old);
        }
    }
    stations
}

/// `stations` with the channels a person can watch: being streamed, in their
/// current epoch. A station query returns every epoch since installation,
/// including retired location codes that have no data.
fn watchable_stations<'a>(
    stations: &[Station],
    streams: impl Iterator<Item = &'a Nslc>,
    now: Epoch,
) -> Vec<Station> {
    let streams: HashSet<(&str, &str, &str, &str)> = streams
        .map(|n| (&*n.net, &*n.sta, &*n.loc, &*n.cha))
        .collect();
    let watched = |id: &StationId, ch: &ChannelInfo| {
        ch.active_at(now) && streams.contains(&(&*id.net, &*id.sta, &*ch.loc, &*ch.cha))
    };
    stations
        .iter()
        .filter_map(|station| {
            let channels: Vec<ChannelInfo> = station
                .channels
                .iter()
                .filter(|ch| watched(&station.id, ch))
                .cloned()
                .collect();
            // A station query made with coordinates only lists no channels at all.
            (station.channels.is_empty() || !channels.is_empty()).then(|| Station {
                id: station.id.clone(),
                lat: station.lat,
                lon: station.lon,
                elev_m: station.elev_m,
                name: station.name.clone(),
                channels,
            })
        })
        .collect()
}

#[cfg(test)]
pub(super) mod tests {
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
        let streams = [Nslc::new("IU", "TATO", "00", "BHZ")];
        let kept = watchable_stations(&[tato], streams.iter(), 1_000.0);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].channels.len(), 1);
        assert_eq!(kept[0].channels[0].loc, "00");
        assert_eq!(kept[0].channels[0].end, None);

        let mut retired = Station::new("TW", "TATO", 24.97, 121.5, 160.0);
        retired.channels = vec![channel("", "BHZ", 100.0, Some(200.0))];
        let bare = Station::new("TW", "NACB", 24.17, 121.59, 130.0);
        let kept = watchable_stations(&[retired, bare], streams.iter(), 1_000.0);
        assert_eq!(
            kept.len(),
            1,
            "a station with only retired channels is dropped"
        );
        assert_eq!(kept[0].id.sta, "NACB", "coordinates-only stations stay");
    }

    /// Up to `n` stations of few codes, some without coordinates (one of
    /// them, or both), some without channels, with channels of three epochs.
    fn random_stations(rand: &mut impl FnMut(usize) -> usize, n: usize) -> Vec<Station> {
        (0..n)
            .map(|i| {
                let codes = &random_streams(rand, 1)[0];
                let coordinate = |k: usize| if k == 0 { f64::NAN } else { k as f64 };
                let mut st = Station::new(
                    &codes.net,
                    &codes.sta,
                    coordinate(rand(3)),
                    coordinate(rand(3)),
                    i as f64,
                );
                let channels = random_streams(rand, i % 5);
                st.channels = channels
                    .iter()
                    .map(|n| match rand(3) {
                        0 => channel(&n.loc, &n.cha, 1.0e9, Some(1.7e9)),
                        1 => channel(&n.loc, &n.cha, 1.7e9, None),
                        _ => channel(&n.loc, &n.cha, 1.8e9, None),
                    })
                    .collect();
                st
            })
            .collect()
    }

    /// As text: a station without coordinates is not equal to itself.
    fn text(stations: &[Station]) -> String {
        format!("{stations:#?}")
    }

    /// The channels are those a search of every stream finds.
    #[test]
    fn random_stations_are_watched_as_by_a_search() {
        let searched = |mut stations: Vec<Station>, streams: &[Nslc], now: Epoch| {
            stations.retain_mut(|station| {
                let listed = !station.channels.is_empty();
                let id = station.id.clone();
                station.channels.retain(|ch| {
                    ch.active_at(now)
                        && streams.iter().any(|n| {
                            n.net == id.net && n.sta == id.sta && n.loc == ch.loc && n.cha == ch.cha
                        })
                });
                !listed || !station.channels.is_empty()
            });
            stations
        };
        let mut rand = random(2);
        for round in 0..300 {
            let stations = random_stations(&mut rand, round % 20);
            let streams = random_streams(&mut rand, round % 23);
            for now in [1.7e9 - 1.0, 1.7e9, 1.75e9, f64::NAN] {
                assert_eq!(
                    text(&watchable_stations(&stations, streams.iter(), now)),
                    text(&searched(stations.clone(), &streams, now))
                );
            }
        }
    }

    /// The merge is that of a search for every previous station.
    #[test]
    fn random_stations_keep_the_previous_ones_as_by_a_search() {
        let searched = |mut combined: Vec<Station>, previous: Vec<Station>| {
            for old in previous {
                if let Some(new) = combined.iter_mut().find(|s| s.id == old.id) {
                    if !is_located(new) && is_located(&old) {
                        new.lat = old.lat;
                        new.lon = old.lon;
                        new.elev_m = old.elev_m;
                    }
                } else {
                    combined.push(old);
                }
            }
            combined
        };
        let mut rand = random(3);
        for round in 0..300 {
            let stations = random_stations(&mut rand, round % 9);
            let previous = random_stations(&mut rand, round % 14);
            assert_eq!(
                text(&keep_previous(stations.clone(), previous.clone())),
                text(&searched(stations, previous))
            );
        }
    }

    /// The station of a stream is the first with coordinates a search finds.
    #[test]
    fn random_stations_are_found_by_codes_as_by_a_search() {
        let mut rand = random(4);
        for round in 0..300 {
            let stations = random_stations(&mut rand, round % 14);
            let located = located_stations(&stations);
            for nslc in random_streams(&mut rand, 12) {
                let id = nslc.station_id();
                let wanted = stations
                    .iter()
                    .find(|s| s.id == id && s.lat.is_finite() && s.lon.is_finite());
                let found = located.get(&station_codes(&nslc)).copied();
                assert_eq!(
                    found.map(std::ptr::from_ref),
                    wanted.map(std::ptr::from_ref)
                );
            }
        }
    }

    use crossbeam_channel::{Receiver, unbounded};
    use qn_net::FdsnClient;
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use crate::service::streams::tests::{random, random_streams};
    use crate::service::{ActiveSource, EngineConfig, LinkPhase, ManualClock};
    use crate::sources::DataSourceConfig;

    pub(in crate::service) fn actor() -> (Actor, Receiver<Job>) {
        let (events, _) = unbounded();
        let (jobs, sent) = unbounded();
        let (analysis_tx, _) = unbounded();
        let analysis = std::thread::spawn(|| {});
        let actor = Actor::new(
            EngineConfig::default(),
            Arc::new(ManualClock::new(1.7e9)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        );
        (actor, sent)
    }

    const NO_SERVER: &str = "http://127.0.0.1:1";

    /// A SeedLink source streaming `subscribed`, SeedLink off when that is
    /// empty; `fdsn` gives it a station service.
    pub(in crate::service) fn source(id: &str, subscribed: &[Nslc], fdsn: bool) -> ActiveSource {
        ActiveSource {
            config: DataSourceConfig {
                id: id.into(),
                name: id.into(),
                protocol: SourceProtocol::Seedlink,
                enabled: true,
                auto_connect: false,
                endpoint: String::new(),
                fdsn: if fdsn { NO_SERVER } else { "" }.into(),
                discover_taiwan: false,
                filter: String::new(),
                poll_secs: 10,
                use_seedlink: !subscribed.is_empty(),
                use_fdsn: fdsn,
                streams: Vec::new(),
            },
            phase: LinkPhase::Disconnected,
            detail: String::new(),
            subscribed: subscribed.to_vec(),
            discover_pending: false,
            fdsn_client: fdsn.then(|| FdsnClient::new(NO_SERVER)),
            ws_client: None,
            stations: Vec::new(),
            stations_pending: true,
            last_poll: None,
            poll_in_flight: false,
        }
    }

    /// The station requests sent since the last call: the request and the
    /// `NET.STA,STA` of each of its queries.
    fn asked(sent: &Receiver<Job>) -> Vec<(u64, Vec<String>)> {
        sent.try_iter()
            .filter_map(|job| match job {
                Job::Stations {
                    request, queries, ..
                } => Some((
                    request,
                    queries
                        .iter()
                        .map(|q| {
                            let code = |c: &Option<String>| c.clone().unwrap_or_default();
                            format!("{}.{}", code(&q.network), code(&q.station))
                        })
                        .collect(),
                )),
                _ => None,
            })
            .collect()
    }

    /// Codes no catalogue knows, so only a station service has coordinates.
    fn unknown(net: &str, sta: &str) -> Nslc {
        Nslc::new(net, sta, "", "BHZ")
    }

    /// Importing a file drops the sources; a station answer that comes after
    /// it belongs to none.
    #[test]
    fn a_station_answer_after_a_file_import_is_dropped() {
        let (mut actor, _sent) = actor();
        actor
            .sources
            .push(source("a", &[unknown("X1", "AAA")], true));
        actor.station_requests.insert(0, BTreeSet::from([1]));
        actor.load_mseed(vec!["/nonexistent.mseed".into()], false);
        actor.on_stations(1, 0, Ok(Vec::new()), true);
        assert!(actor.sources.is_empty());
    }

    /// 更新測站資訊 asks a source again for every station it was asked for,
    /// also for those another source streams.
    #[test]
    fn refreshing_a_source_asks_again_for_the_stations_of_others() {
        let (mut actor, sent) = actor();
        let (own, relayed) = (unknown("X1", "AAA"), unknown("X2", "BBB"));
        actor
            .sources
            .push(source("relay", std::slice::from_ref(&relayed), false));
        actor
            .sources
            .push(source("archive", std::slice::from_ref(&own), true));
        actor.subscribed = vec![own, relayed];
        actor.enrich_missing_station_coords();
        let first = asked(&sent);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].1, ["X1.AAA", "X2.BBB"]);
        actor.on_stations(first[0].0, 1, Err("timed out".into()), true);
        assert_eq!(asked(&sent), [], "a failed answer is not asked again");

        actor.refresh_source_fdsn("archive");
        let again = asked(&sent);
        assert_eq!(again[0].1, ["X1.AAA"]);
        actor.on_stations(again[0].0, 1, Err("timed out".into()), true);
        assert_eq!(asked(&sent)[0].1, ["X2.BBB"]);
    }

    /// The other sources are asked for what is still missing only when the
    /// first one has answered everything.
    #[test]
    fn other_sources_wait_for_the_last_answer() {
        let (mut actor, sent) = actor();
        let streams: Vec<Nslc> = (0..33)
            .map(|i| unknown("X1", &format!("A{i:02}")))
            .collect();
        actor.sources.push(source("a", &streams, true));
        actor.sources.push(source("b", &[], true));
        actor.subscribed = streams;
        actor.fetch_source_stations(0);
        let first = asked(&sent);
        assert_eq!(first.len(), 1, "one job, whatever the number of queries");
        assert_eq!(first[0].1.len(), 2);

        actor.on_stations(first[0].0, 0, Ok(Vec::new()), false);
        assert!(asked(&sent).is_empty());
        actor.on_stations(
            first[0].0,
            0,
            Ok(vec![Station::new("X1", "A32", 24.0, 121.0, 0.0)]),
            true,
        );
        let (_, queries) = asked(&sent).remove(0);
        assert_eq!(queries.len(), 1);
        assert!(!queries[0].contains("A32"));
    }

    /// A question for a few stations' coordinates that is still out does not
    /// stand in for the source's own query, which leaves those few out.
    #[test]
    fn an_fdsn_only_source_is_asked_for_the_stations_not_asked_for_yet() {
        let (mut actor, sent) = actor();
        let (missing, located) = (unknown("X1", "AAA"), unknown("X2", "BBB"));
        actor.sources.push(source("archive", &[], true));
        actor.subscribed = vec![missing, located];
        actor.stations = vec![Station::new("X2", "BBB", 24.0, 121.0, 0.0)];
        actor.enrich_missing_station_coords();
        assert_eq!(asked(&sent)[0].1, ["X1.AAA"]);

        actor.fetch_fdsn_only_stations();
        assert_eq!(asked(&sent)[0].1, ["X2.BBB"]);
        actor.fetch_fdsn_only_stations();
        assert!(asked(&sent).is_empty());
    }

    #[test]
    fn station_batches_keep_pending_until_all_answer() {
        let (mut actor, _sent) = actor();
        actor.sources.push(source("test", &[], false));
        actor
            .station_requests
            .insert(0, [1_u64, 2_u64].into_iter().collect());
        actor.stations_pending = true;

        actor.on_stations(1, 0, Ok(Vec::new()), true);
        assert!(actor.sources[0].stations_pending);
        assert!(actor.stations_pending);

        // Not the request's last answer.
        actor.on_stations(2, 0, Ok(Vec::new()), false);
        assert!(actor.sources[0].stations_pending);
        assert!(actor.stations_pending);

        actor.on_stations(2, 0, Ok(Vec::new()), true);
        assert!(!actor.sources[0].stations_pending);
        assert!(!actor.stations_pending);
    }
}
