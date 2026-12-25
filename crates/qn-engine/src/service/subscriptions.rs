//! Stream subscriptions and the results of stream discovery.

use std::collections::{BTreeMap, BTreeSet};

use qn_core::{Nslc, Station};
use qn_net::SeedLinkConn;

use crate::sources::{SourceProtocol, normalize_host_key};
use crate::stations::merge_subscribed_stations;

use super::Actor;
use super::api::{EngineEvent, LinkPhase};
use super::jobs::DiscoverHostItem;
use super::streams::sort_unique;
use super::subscription_config::drop_unpinned;

impl Actor {
    /// `Subscribe`: add channels to the running subscription. A live engine
    /// also pins them in the settings, so they come back after a restart
    /// and discovery no longer leaves them out (docs/STATE.md P10).
    pub(super) fn subscribe(&mut self, nslcs: Vec<Nslc>) {
        if nslcs.is_empty() {
            return;
        }
        self.persist_subscriptions(&nslcs, true);
        self.route_subscriptions(nslcs);
    }

    /// Keep `nslcs` as pins (`extra_subscribed`) and give each to the
    /// source whose SeedLink host advertises it. While a discovery is under
    /// way an unmatched pin waits for it (`on_discover_seedlink_host`);
    /// otherwise it goes to the first SeedLink source. A channel a running
    /// source already carries is left where it is.
    pub(super) fn route_subscriptions(&mut self, nslcs: Vec<Nslc>) {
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
            if self.sources.iter().any(|s| s.subscribed.contains(&n)) {
                continue;
            }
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
            let known = self.station_registry.stations_for(&sub);
            self.sources[target_idx].stations = merge_subscribed_stations(cur, &sub, &known);
            fetch_targets.push(target_idx);
        }
        self.rebuild_subscribed();
        self.rebuild_stations();
        for key in hosts_to_restart {
            if self
                .host_links
                .get(&key)
                .is_some_and(|h| h.has_active_connections() || h.restart_at.is_some())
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

    /// `Unsubscribe`: drop channels from the running subscription. A live
    /// engine also unpins them in the settings, so discovery leaves them out
    /// from now on (docs/STATE.md D8). An offline engine only edits its
    /// loaded dataset and leaves the settings alone (D9).
    pub(super) fn unsubscribe(&mut self, nslcs: &[Nslc]) {
        if nslcs.is_empty() {
            return;
        }
        self.extra_subscribed.retain(|n| !nslcs.contains(n));
        self.persist_subscriptions(nslcs, false);
        if self.sources.is_empty() {
            if !self.offline_mode {
                return;
            }
            let before = self.subscribed.len();
            self.subscribed.retain(|n| !nslcs.contains(n));
            if self.subscribed.len() == before {
                return;
            }
            self.monitor.counts = None;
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
                .is_some_and(|h| h.has_active_connections() || h.restart_at.is_some())
            {
                self.schedule_host_restart(&key);
            }
        }
        self.emit_all_status();
    }

    pub(super) fn on_discover(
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
            if !stations.is_empty() {
                self.station_registry.record(&stations);
                let sub = self.sources[source_idx].subscribed.clone();
                let cur = std::mem::take(&mut self.sources[source_idx].stations);
                self.sources[source_idx].stations = merge_subscribed_stations(stations, &sub, &cur);
                self.rebuild_stations();
                self.enrich_missing_station_coords();
            }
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
        let unpinned = self.unpinned_channels();
        let all_unpinned = drop_unpinned(&mut streams, &unpinned);
        self.sources[source_idx].subscribed = streams;
        if !stations.is_empty() {
            self.sources[source_idx].stations = stations;
        }
        self.rebuild_subscribed();
        if self.sources[source_idx].subscribed.is_empty() {
            mark_empty(&mut self.sources[source_idx], all_unpinned);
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

    pub(super) fn on_discover_seedlink_host(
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
        let unpinned = self.unpinned_channels();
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
            let all_unpinned = drop_unpinned(&mut streams, &unpinned);
            self.sources[idx].subscribed = streams;
            if self.sources[idx].subscribed.is_empty() {
                mark_empty(&mut self.sources[idx], all_unpinned);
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

    pub(super) fn rebuild_subscribed(&mut self) {
        let mut all = Vec::new();
        for src in &self.sources {
            all.extend(src.subscribed.iter().cloned());
        }
        sort_unique(&mut all);
        self.subscribed = all;
        self.monitor.counts = None;
        self.store.set_live(self.subscribed.clone());
    }
}

/// The phase of a source left with no streams after discovery: an error
/// when nothing was found, `disconnected` when the user turned every found
/// stream off (as `unsubscribe` leaves one).
fn mark_empty(source: &mut super::ActiveSource, all_unpinned: bool) {
    if all_unpinned {
        source.phase = LinkPhase::Disconnected;
        source.detail = "unsubscribed".into();
    } else {
        source.phase = LinkPhase::Error;
        source.detail = "discovery returned no streams".into();
    }
}
