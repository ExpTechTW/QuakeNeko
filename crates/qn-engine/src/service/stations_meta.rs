//! Station metadata: station lists, coordinates and instrument responses.
//! What an engine learns goes into the shared [`crate::stations::StationRegistry`]
//! (docs/STATE.md R3), and what the others learned comes back from it.

use std::collections::HashMap;

use qn_core::{Epoch, Nslc, Station, StationId};
use qn_net::{FdsnClient, StationQuery, StreamFilter};

use crate::sources::SourceProtocol;
use crate::stations::{
    build_offline_stations, enrich_stations_from_response_db, fill_from_global_catalog, is_located,
    merge_subscribed_stations,
};

use super::Actor;
use super::api::EngineEvent;
use super::jobs::Job;
use super::streams::{sort_unique, station_queries_for, taiwan_fallback_streams};

impl Actor {
    pub(super) fn on_stations(
        &mut self,
        request: u64,
        source_idx: usize,
        result: Result<Vec<Station>, String>,
    ) {
        let Some(pending) = self.station_requests.get_mut(&source_idx) else {
            return;
        };
        if !pending.remove(&request) {
            return;
        }
        if pending.is_empty() {
            self.station_requests.remove(&source_idx);
            self.sources[source_idx].stations_pending = self.sources[source_idx].discover_pending;
        }
        self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
        match result {
            Ok(stations) => {
                self.station_registry.record(&stations);
                let sub = self.sources[source_idx].subscribed.clone();
                let known = self.station_registry.stations_for(&sub);
                // Merge new FDSN results with any previously fetched metadata on
                // this source so an enrichment query and the source's own query
                // accumulate rather than overwriting one another.
                let mut combined = stations;
                let prev = std::mem::take(&mut self.sources[source_idx].stations);
                for old in prev {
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
                let known = self.station_registry.stations_for(&sub);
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
        // `clear_missing` used to drop every sensitivity of an offline
        // engine without poles and zeros, those of the file headers and of
        // FDSN too. Now exactly what the store filled is taken out, every
        // time, so a deleted or replaced epoch leaves (D18).
        let _ = clear_missing;
        if self.offline_mode {
            let fills = std::mem::take(&mut self.response_fills);
            fills.strip(&mut self.stations);
            self.station_registry
                .fill_missing(&mut self.stations, epoch_s);
            self.response_fills = enrich_stations_from_response_db(&mut self.stations, epoch_s);
            self.emit(EngineEvent::StationsUpdated {
                stations: self.stations.clone(),
            });
        } else {
            // A streaming engine's sources hold only what their services
            // said; the rebuild fills from the store as it is now.
            self.rebuild_stations();
        }
        self.magnitudes_changed();
    }

    /// Keep this engine's located stations in the shared registry, so they
    /// outlive a source switch and reach the other engines.
    /// What the response store filled stays out of the registry (D18).
    pub(super) fn remember_known_stations(&mut self) {
        let stations = self.response_fills.stripped(&self.stations);
        self.station_registry.record(&stations);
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
                .any(|st| st.id == sid && is_located(st));
            if already_located {
                return false;
            }
            self.station_registry.knows(&sid) || qn_net::lookup_global_station(&sid).is_some()
        });
        if resolvable_missing {
            self.rebuild_stations();
        }
    }

    /// On the tick: when the shared registry changed since the last look
    /// (this engine or another learned a station), fill what this engine's
    /// stations lack (docs/STATE.md D20).
    pub(super) fn follow_station_registry(&mut self) {
        let revision = self.station_registry.revision();
        if revision == self.station_revision {
            return;
        }
        self.station_revision = revision;
        self.fill_known_stations();
    }

    /// The global station catalogue has loaded (docs/STATE.md D19). A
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
        self.emit(EngineEvent::StationsUpdated {
            stations: self.stations.clone(),
        });
        if self.session.event().origin.is_some() {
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
                let known = self.station_registry.stations_for(&missing_vp);
                for st in build_offline_stations(&missing_vp, &HashMap::new(), &known) {
                    if is_located(&st) {
                        by_id.entry(st.id.clone()).or_insert(st);
                    }
                }
            }
        }
        let mut merged: Vec<Station> = by_id.into_values().collect();
        // What this engine's sources say goes to the shared registry; what
        // other engines learned fills the gaps; the global catalogue is the
        // lowest-priority baseline. Neither overrides configured FDSN data.
        self.station_registry.record(&merged);
        self.station_registry.fill_missing(&mut merged, now);
        fill_from_global_catalog(&mut merged);
        self.response_fills = enrich_stations_from_response_db(&mut merged, now);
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
                    && !self.station_requests.contains_key(&idx)
                    && (s.stations_pending || s.stations.is_empty()))
                .then_some(idx)
            })
            .collect();
        for idx in targets {
            self.fetch_fdsn_only_station_metadata(idx);
        }
    }

    pub(super) fn fetch_fdsn_only_station_metadata(&mut self, idx: usize) {
        let source = &self.sources[idx];
        let filter = StreamFilter::parse(&source.config.filter);
        let channels = if !self.subscribed.is_empty() {
            self.subscribed.clone()
        } else if source.config.discover_taiwan && filter.exact_nslcs().is_empty() {
            taiwan_fallback_streams()
        } else {
            filter.exact_nslcs()
        };
        let queries = if channels.is_empty() {
            filter.to_station_queries()
        } else {
            station_queries_for(&channels)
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
            let known = self.station_registry.stations_for(&sub);
            self.sources[idx].stations = merge_subscribed_stations(cur, &sub, &known);
            self.rebuild_stations();
        }
        self.enrich_missing_station_coords();
    }

    fn queue_station_queries(&mut self, idx: usize, queries: Vec<StationQuery>) -> bool {
        if let Some(client) = self.sources[idx].fdsn_client.clone() {
            self.queue_station_batches(idx, client, queries);
        }
        let pending = self.station_requests.contains_key(&idx);
        self.sources[idx].stations_pending = pending || self.sources[idx].discover_pending;
        self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
        pending
    }

    fn queue_station_batches(
        &mut self,
        idx: usize,
        client: FdsnClient,
        queries: Vec<StationQuery>,
    ) {
        for query in queries {
            self.station_request_seq = self.station_request_seq.wrapping_add(1);
            let request = self.station_request_seq;
            if self
                .jobs
                .send(Job::Stations {
                    request,
                    source_idx: idx,
                    client: Box::new(client.clone()),
                    query,
                })
                .is_err()
            {
                self.problem("archive workers have stopped".into());
                break;
            }
            self.station_requests
                .entry(idx)
                .or_default()
                .insert(request);
        }
    }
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

    use crossbeam_channel::unbounded;
    use std::sync::Arc;

    use crate::service::{ActiveSource, EngineConfig, LinkPhase, ManualClock};
    use crate::sources::DataSourceConfig;

    fn actor() -> Actor {
        let (events, _) = unbounded();
        let (jobs, _) = unbounded();
        let (analysis_tx, _) = unbounded();
        let analysis = std::thread::spawn(|| {});
        Actor::new(
            EngineConfig::default(),
            Arc::new(ManualClock::new(1.7e9)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        )
    }

    #[test]
    fn station_batches_keep_pending_until_all_answer() {
        let mut actor = actor();
        actor.sources.push(ActiveSource {
            config: DataSourceConfig {
                id: "test".into(),
                name: "test".into(),
                protocol: SourceProtocol::Seedlink,
                enabled: true,
                auto_connect: false,
                endpoint: String::new(),
                fdsn: String::new(),
                discover_taiwan: false,
                filter: String::new(),
                poll_secs: 10,
                use_seedlink: false,
                use_fdsn: false,
                streams: Vec::new(),
            },
            phase: LinkPhase::Disconnected,
            detail: String::new(),
            subscribed: Vec::new(),
            discover_pending: false,
            fdsn_client: None,
            ws_client: None,
            stations: Vec::new(),
            stations_pending: true,
            last_poll: None,
            poll_in_flight: false,
        });
        actor
            .station_requests
            .insert(0, [1_u64, 2_u64].into_iter().collect());
        actor.stations_pending = true;

        actor.on_stations(1, 0, Ok(Vec::new()));
        assert!(actor.sources[0].stations_pending);
        assert!(actor.stations_pending);

        actor.on_stations(2, 0, Ok(Vec::new()));
        assert!(!actor.sources[0].stations_pending);
        assert!(!actor.stations_pending);
    }
}
