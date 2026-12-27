//! Live data sources: connect, disconnect, polling, archive clients and status.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use qn_core::{Epoch, Nslc, Trace};
use qn_net::{FdsnClient, StreamFilter, WaveServerClient};

use crate::sources::{
    DataSourceConfig, SourceProtocol, SourceStatusView, fdsn_endpoints_in_priority,
    normalize_host_key, same_fdsn_config, same_stream_config,
};

use super::api::{EngineEvent, LinkPhase};
use super::discovery::INFO_CACHE_TTL;
use super::jobs::{ArchiveClient, Job};
use super::source_test::validate_http_base_url;
use super::streams::sort_unique;
use super::subscription_config::drop_unpinned;
use super::{ActiveSource, Actor, MAX_POLL_CHANNELS};

impl Actor {
    pub(super) fn reset_discover_cancel(&mut self) {
        self.discover_cancel.store(true, Ordering::SeqCst);
        self.discover_cancel = Arc::new(AtomicBool::new(false));
    }

    pub(super) fn connect_sources(&mut self, list: Vec<DataSourceConfig>, force_refresh: bool) {
        let enabled: Vec<DataSourceConfig> = list
            .into_iter()
            .filter(|s| s.enabled)
            .enumerate()
            .map(|(idx, mut cfg)| {
                if cfg.id.trim().is_empty() {
                    cfg.id = format!("src-{idx}");
                }
                if cfg.poll_secs == 0 {
                    cfg.poll_secs = 10;
                }
                cfg
            })
            .collect();

        if enabled.is_empty() {
            let old_name = self.aggregate_source_name();
            self.reset_discover_cancel();
            self.stop_all_links();
            if let Some(name) = old_name {
                self.phase = LinkPhase::Disconnected;
                self.emit_status(&name, String::new());
            }
            self.remember_known_stations();
            self.generation = self.generation.wrapping_add(1);
            self.sources.clear();
            self.host_links.clear();
            self.rebuild_subscribed();
            self.available_streams.clear();
            self.host_available_streams.clear();
            self.stations.clear();
            self.coords_enriched.clear();
            self.station_requests.clear();
            self.stations_pending = false;
            self.monitor.reset_backfill();
            self.monitor.reset_schedule();
            self.monitor.sta.reset();
            self.store.reset_fetch_ledger();
            self.coverage_dirty = true;
            self.phase = LinkPhase::Disconnected;
            self.emit(EngineEvent::StationsUpdated {
                stations: Vec::new(),
            });
            self.emit_all_status();
            return;
        }

        // If the user explicitly triggered a refresh with zero config/order
        // changes and all current sources are healthy, run a full refresh so
        // manual "Apply & Connect" can still force rediscovery when desired.
        let identical_and_healthy = enabled.len() == self.sources.len()
            && self.sources.iter().zip(enabled.iter()).all(|(cur, next)| {
                cur.config.id == next.id
                    && same_stream_config(&cur.config, next)
                    && same_fdsn_config(&cur.config, next)
                    && !cur.discover_pending
                    && !matches!(cur.phase, LinkPhase::Error | LinkPhase::Disconnected)
            });
        let full_reset = self.sources.is_empty() || (identical_and_healthy && force_refresh);

        self.remember_known_stations();
        let prev_subscribed = self.subscribed.clone();
        self.reset_discover_cancel();
        self.generation = self.generation.wrapping_add(1);
        self.coords_enriched.clear();
        self.station_requests.clear();

        let mut old_by_id: HashMap<String, ActiveSource> = if full_reset {
            let old_name = self.aggregate_source_name();
            self.stop_all_links();
            if let Some(name) = old_name {
                self.phase = LinkPhase::Disconnected;
                self.emit_status(&name, String::new());
            }
            self.sources.clear();
            self.host_links.clear();
            self.available_streams.clear();
            self.host_available_streams.clear();
            HashMap::new()
        } else {
            self.sources
                .drain(..)
                .map(|src| (src.config.id.clone(), src))
                .collect()
        };

        // Group SeedLink discovery requests by normalized `host:port` so multiple
        // new/changed sources targeting the same server issue only one
        // `INFO STREAMS` query and share the streaming connections.
        let mut sl_discover_groups: BTreeMap<String, (String, Vec<(usize, DataSourceConfig)>)> =
            BTreeMap::new();
        let mut sl_ready_hosts: Vec<String> = Vec::new();
        let mut desired_hosts: BTreeSet<String> = BTreeSet::new();
        let mut fetch_stations_for: Vec<usize> = Vec::new();
        // Configured streams the user turned off stay off (docs/STATE.md, "Subscriptions").
        let unpinned = self.unpinned_channels();

        for (idx, cfg) in enabled.into_iter().enumerate() {
            if let Some(mut prev) = old_by_id.remove(&cfg.id)
                && same_stream_config(&prev.config, &cfg)
                && !prev.discover_pending
                && !matches!(prev.phase, LinkPhase::Error | LinkPhase::Disconnected)
            {
                let old_cfg = prev.config.clone();
                prev.config = cfg.clone();
                prev.poll_in_flight = false;

                if !same_fdsn_config(&old_cfg, &cfg) {
                    prev.fdsn_client = self.build_fdsn_client(&cfg);
                    prev.stations.clear();
                    prev.stations_pending = prev.fdsn_client.is_some();
                    fetch_stations_for.push(idx);
                } else if prev.stations_pending {
                    fetch_stations_for.push(idx);
                }

                if cfg.seedlink_enabled() {
                    let host = cfg.effective_host();
                    if !host.is_empty() {
                        let host_key = normalize_host_key(&host);
                        desired_hosts.insert(host_key.clone());
                        self.ensure_host_link(&host_key, &host);
                        if !sl_ready_hosts.contains(&host_key) {
                            sl_ready_hosts.push(host_key);
                        }
                    }
                }
                self.sources.push(prev);
                continue;
            }

            let fdsn_client = self.build_fdsn_client(&cfg);
            let ws_client = matches!(
                cfg.protocol,
                SourceProtocol::Winston | SourceProtocol::Earthworm
            )
            .then(|| {
                let host = cfg.effective_host();
                (!host.is_empty())
                    .then(|| WaveServerClient::new(host).with_timeout(self.cfg.fdsn_timeout))
            })
            .flatten();

            let fdsn_only = cfg.is_fdsn_only();
            let needs_discover = if fdsn_only {
                false
            } else {
                match cfg.protocol {
                    SourceProtocol::Seedlink => {
                        cfg.discover_taiwan
                            || !cfg.filter.trim().is_empty()
                            || cfg.streams.is_empty()
                    }
                    SourceProtocol::Fdsn | SourceProtocol::Winston | SourceProtocol::Earthworm => {
                        cfg.streams.is_empty()
                    }
                }
            };

            let mut explicit = cfg.streams.clone();
            let all_unpinned = drop_unpinned(&mut explicit, &unpinned);
            self.sources.push(ActiveSource {
                config: cfg.clone(),
                phase: if fdsn_only {
                    LinkPhase::Connected
                } else {
                    LinkPhase::Connecting
                },
                detail: if fdsn_only {
                    String::new()
                } else if needs_discover {
                    "discovering streams".into()
                } else {
                    String::new()
                },
                subscribed: Vec::new(),
                discover_pending: needs_discover,
                fdsn_client,
                ws_client,
                stations: Vec::new(),
                stations_pending: needs_discover || fdsn_only,
                last_poll: None,
                poll_in_flight: false,
            });

            if fdsn_only {
                // FDSN-only source: participates in station metadata & archive
                // backfill in priority order without opening a SeedLink socket.
                continue;
            } else if cfg.protocol == SourceProtocol::Seedlink {
                let host = cfg.effective_host();
                if host.is_empty() {
                    self.sources[idx].discover_pending = false;
                    self.sources[idx].stations_pending = false;
                    self.sources[idx].phase = LinkPhase::Error;
                    self.sources[idx].detail = "empty SeedLink host".into();
                    continue;
                }
                let host_key = normalize_host_key(&host);
                desired_hosts.insert(host_key.clone());
                self.ensure_host_link(&host_key, &host);
                if needs_discover {
                    sl_discover_groups
                        .entry(host_key)
                        .or_insert_with(|| (host, Vec::new()))
                        .1
                        .push((idx, cfg));
                } else {
                    self.sources[idx].subscribed = explicit;
                    sort_unique(&mut self.sources[idx].subscribed);
                    if all_unpinned {
                        self.sources[idx].phase = LinkPhase::Disconnected;
                        self.sources[idx].detail = "unsubscribed".into();
                    }
                    if !sl_ready_hosts.contains(&host_key) {
                        sl_ready_hosts.push(host_key);
                    }
                    fetch_stations_for.push(idx);
                }
            } else if needs_discover {
                let _ = self.jobs.send(Job::Discover {
                    generation: self.generation,
                    source_idx: idx,
                    config: cfg,
                    timeout: self.cfg.discover_timeout,
                });
            } else {
                self.sources[idx].subscribed = explicit;
                sort_unique(&mut self.sources[idx].subscribed);
                if all_unpinned {
                    self.sources[idx].phase = LinkPhase::Disconnected;
                    self.sources[idx].detail = "unsubscribed".into();
                } else {
                    self.sources[idx].phase = LinkPhase::Connected;
                    self.sources[idx].detail.clear();
                }
                fetch_stations_for.push(idx);
            }
        }

        // Stop and remove SeedLink host sockets that are no longer referenced by
        // any enabled SeedLink source, while leaving unchanged hosts connected.
        let obsolete_hosts: Vec<String> = self
            .host_links
            .keys()
            .filter(|k| !desired_hosts.contains(*k))
            .cloned()
            .collect();
        for host_key in obsolete_hosts {
            // Stop the worker but keep the host entry: `stop_host_link`
            // preserves the resume points, so re-enabling the source can
            // reconnect from them instead of starting over.
            self.stop_host_link(&host_key);
        }

        self.rebuild_subscribed();
        if self.subscribed != prev_subscribed {
            self.monitor.reset_backfill();
            self.monitor.reset_schedule();
            self.monitor.sta.reset();
        }
        self.store.reset_fetch_ledger();
        self.coverage_dirty = true;

        let cache_ttl = if force_refresh {
            Duration::ZERO
        } else {
            INFO_CACHE_TTL
        };
        for (host_key, (host, group)) in sl_discover_groups {
            let _ = self.jobs.send(Job::DiscoverSeedlinkHost {
                generation: self.generation,
                host_key,
                host,
                sources: group,
                timeout: self.cfg.discover_timeout,
                cache: self.cfg.shared.as_ref().map(|shared| shared.store.clone()),
                cache_ttl,
                cancel: Arc::clone(&self.discover_cancel),
            });
        }

        for host_key in sl_ready_hosts {
            self.sync_host_link(&host_key, false);
        }

        for idx in fetch_stations_for {
            if self.sources[idx].config.is_fdsn_only() {
                continue;
            }
            self.fetch_source_stations(idx);
        }

        if !self.sources.iter().any(|s| s.discover_pending) {
            self.fetch_fdsn_only_stations();
        }

        self.rebuild_stations();
        self.enrich_missing_station_coords();
        self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
        self.emit_all_status();
    }

    fn build_fdsn_client(&mut self, cfg: &DataSourceConfig) -> Option<FdsnClient> {
        match cfg.effective_fdsn() {
            Some(url) => match validate_http_base_url(url) {
                Ok(()) => Some(FdsnClient::new_with_timeout(url, self.cfg.fdsn_timeout)),
                Err(err) => {
                    self.problem(format!("{}: {err}", cfg.name));
                    None
                }
            },
            None => None,
        }
    }

    /// Force-refreshes FDSN metadata and resets the archive fetch ledger for a
    /// single active source without interrupting any SeedLink TCP connection.
    pub(super) fn refresh_source_fdsn(&mut self, id: &str) {
        let Some(idx) = self.sources.iter().position(|s| s.config.id == id) else {
            return;
        };
        let Some(client) = self.sources[idx].fdsn_client.clone() else {
            return;
        };
        client.clear_etag_cache();
        // Keep the current metadata until the replacement answers: a failed
        // refresh must not erase coordinates another source supplied.
        self.station_requests.remove(&idx);
        self.coords_enriched.retain(|(source, _)| *source != idx);
        self.store.reset_fetch_ledger();
        self.coverage_dirty = true;

        let fdsn_only = self.sources[idx].config.is_fdsn_only();
        if fdsn_only {
            self.sources[idx].stations_pending = true;
            self.fetch_fdsn_only_stations();
        } else {
            self.fetch_source_stations(idx);
        }
        self.stations_pending = self.sources.iter().any(|s| s.stations_pending);
    }

    pub(super) fn disconnect(&mut self) {
        let name = self.aggregate_source_name();
        self.reset_discover_cancel();
        self.stop_all_links();
        self.remember_known_stations();
        self.generation = self.generation.wrapping_add(1);
        self.sources.clear();
        self.rebuild_subscribed();
        self.available_streams.clear();
        self.host_available_streams.clear();
        self.stations.clear();
        self.coords_enriched.clear();
        self.station_requests.clear();
        if !self.last_station_qc.is_empty() || !self.last_channel_qc.is_empty() {
            self.last_station_qc.clear();
            self.last_channel_qc.clear();
            self.emit(EngineEvent::StationQc {
                stations: Vec::new(),
                channels: Vec::new(),
            });
        }
        self.last_qc_scan_now = None;
        self.store.reset_fetch_ledger();
        self.coverage_dirty = true;
        self.stations_pending = false;
        self.monitor.reset_backfill();
        self.monitor.reset_schedule();
        self.monitor.sta.reset();
        self.emit(EngineEvent::MonitorScan(None));
        self.emit(EngineEvent::StationsUpdated {
            stations: Vec::new(),
        });
        if let Some(name) = name {
            self.phase = LinkPhase::Disconnected;
            self.emit_status(&name, String::new());
        }
        self.emit(EngineEvent::SourcesStatus(Vec::new()));
        self.pump_waiting();
        self.emit_monitor_view(true);
    }

    pub(super) fn on_poll_source(
        &mut self,
        generation: u64,
        source_idx: usize,
        result: Result<Vec<Trace>, String>,
    ) {
        if generation != self.generation || source_idx >= self.sources.len() {
            return;
        }
        self.sources[source_idx].poll_in_flight = false;
        match result {
            Ok(traces) => {
                if self.sources[source_idx].phase != LinkPhase::Connected {
                    self.sources[source_idx].phase = LinkPhase::Connected;
                    self.sources[source_idx].detail.clear();
                    self.emit_all_status();
                }
                let now = self.clock.now();
                let mut sta_triggered = false;
                for trace in traces {
                    if self.ingest_live(trace, now) {
                        sta_triggered = true;
                    }
                }
                if sta_triggered {
                    self.pump_monitor();
                }
            }
            Err(err) => {
                let name = self.sources[source_idx].config.name.clone();
                self.sources[source_idx].phase = LinkPhase::Reconnecting;
                self.sources[source_idx].detail = err.clone();
                self.problem(format!("{name} poll failed: {err}"));
                self.emit_all_status();
            }
        }
    }

    pub(super) fn poll_non_seedlink_sources(&mut self, now: Epoch) {
        if !self.sources.iter().any(may_poll) {
            return;
        }
        let visible_nslcs: BTreeSet<&Nslc> =
            self.viewport_windows.iter().map(|w| &w.nslc).collect();
        for idx in 0..self.sources.len() {
            let src = &self.sources[idx];
            if !may_poll(src) {
                continue;
            }
            let interval = Duration::from_secs(src.config.poll_secs.clamp(3, 300));
            if src.last_poll.is_some_and(|prev| prev.elapsed() < interval) {
                continue;
            }
            let Some(client) = src.archive_client() else {
                continue;
            };
            // Prioritize currently visible channels, then fill up to MAX_POLL_CHANNELS.
            let mut nslcs: Vec<Nslc> = src
                .subscribed
                .iter()
                .filter(|n| visible_nslcs.contains(n))
                .cloned()
                .collect();
            for n in &src.subscribed {
                if nslcs.len() >= MAX_POLL_CHANNELS {
                    break;
                }
                if !nslcs.contains(n) {
                    nslcs.push(n.clone());
                }
            }
            if nslcs.is_empty() {
                continue;
            }
            let lookback = (src.config.poll_secs.clamp(3, 300) as f64 * 2.5).max(30.0);
            let t0 = now - lookback;
            let t1 = now;
            if self
                .jobs
                .send(Job::PollSource {
                    generation: self.generation,
                    source_idx: idx,
                    client,
                    nslcs,
                    t0,
                    t1,
                })
                .is_ok()
            {
                self.sources[idx].poll_in_flight = true;
                self.sources[idx].last_poll = Some(Instant::now());
            }
        }
    }

    pub(super) fn has_archive_client(&self) -> bool {
        self.sources
            .iter()
            .any(|s| s.fdsn_client.is_some() || s.ws_client.is_some())
    }

    /// All enabled FDSN archive clients in configured source priority order,
    /// deduplicated by endpoint URL.
    pub(super) fn monitor_fdsn_clients(&self) -> Vec<FdsnClient> {
        // Sources sharing a URL share its validity, so the first source with
        // the URL has a client exactly when any of them has one.
        fdsn_endpoints_in_priority(self.sources.iter().map(|s| &s.config))
            .into_iter()
            .filter_map(|url| {
                self.sources
                    .iter()
                    .find(|s| s.config.effective_fdsn() == Some(url.as_str()))?
                    .fdsn_client
                    .clone()
            })
            .collect()
    }

    /// Ordered archive clients to query for `nslcs`: matching sources in priority
    /// order first, followed by remaining configured archive sources as fallback
    /// (deduped by endpoint) so stations like `TW.KMNB` transparently backfill
    /// from secondary FDSN archives (e.g. EarthScope) when the primary relay only
    /// retains a short rolling window.
    pub(super) fn clients_for_nslcs(&self, nslcs: &[Nslc]) -> Vec<ArchiveClient> {
        archive_clients(&self.sources, nslcs)
    }

    pub(super) fn aggregate_source_name(&self) -> Option<String> {
        match self.sources.as_slice() {
            [] => None,
            [one] => Some(one.config.name.clone()),
            [first, rest @ ..] => Some(format!("{} +{}", first.config.name, rest.len())),
        }
    }

    fn aggregate_phase(&self) -> (LinkPhase, String) {
        if self.sources.is_empty() {
            return (LinkPhase::Disconnected, String::new());
        }
        if self.sources.len() == 1 {
            let s = &self.sources[0];
            return (s.phase, s.detail.clone());
        }
        let connected = self
            .sources
            .iter()
            .filter(|s| s.phase == LinkPhase::Connected)
            .count();
        let total = self.sources.len();
        let phase = if connected > 0 {
            LinkPhase::Connected
        } else if self
            .sources
            .iter()
            .any(|s| s.phase == LinkPhase::Connecting)
        {
            LinkPhase::Connecting
        } else if self
            .sources
            .iter()
            .any(|s| s.phase == LinkPhase::Reconnecting)
        {
            LinkPhase::Reconnecting
        } else if self.sources.iter().any(|s| s.phase == LinkPhase::Error) {
            LinkPhase::Error
        } else {
            LinkPhase::Disconnected
        };
        let detail = format!("{connected}/{total} sources connected");
        (phase, detail)
    }

    fn available_station_count_for_source(&self, src: &ActiveSource) -> usize {
        if !src.config.seedlink_enabled() {
            return 0;
        }
        let key = normalize_host_key(&src.config.effective_host());
        let Some(streams) = self.host_available_streams.get(&key) else {
            return 0;
        };
        let mut count = 0usize;
        let mut prev: Option<(&str, &str)> = None;
        for n in streams {
            let cur = (n.net.as_str(), n.sta.as_str());
            if prev != Some(cur) {
                count += 1;
                prev = Some(cur);
            }
        }
        count
    }

    pub(super) fn emit_all_status(&mut self) {
        let mut views: Vec<SourceStatusView> = self
            .sources
            .iter()
            .map(|src| src.status_view(self.available_station_count_for_source(src)))
            .collect();
        views.extend(
            self.parked
                .iter()
                .filter(|p| !self.sources.iter().any(|s| s.config.id == p.id))
                .cloned(),
        );
        self.emit(EngineEvent::SourcesStatus(views));
        let (phase, detail) = self.aggregate_phase();
        self.phase = phase;
        if let Some(name) = self.aggregate_source_name() {
            self.emit_status(&name, detail);
        }
    }
}

/// Whether [`Actor::poll_non_seedlink_sources`] may poll `src` (its interval
/// aside): not SeedLink, no poll in flight, something subscribed, no error.
fn may_poll(src: &ActiveSource) -> bool {
    src.config.protocol != SourceProtocol::Seedlink
        && !src.poll_in_flight
        && !src.subscribed.is_empty()
        && src.phase != LinkPhase::Error
}

/// The endpoint an archive client of `config` talks to, for de-duplication:
/// the FDSN base URL the client was built from, or the wave server's
/// `host:port`. An FDSN source keeps its URL in `endpoint`, not in `fdsn`.
fn archive_key(config: &DataSourceConfig, client: &ArchiveClient) -> String {
    match client {
        ArchiveClient::Fdsn(_) => format!("fdsn:{}", config.effective_fdsn().unwrap_or("")),
        ArchiveClient::WaveServer(_) => {
            format!("ws:{}", normalize_host_key(&config.effective_host()))
        }
    }
}

/// [`Actor::clients_for_nslcs`] over `sources`: the archive clients of the
/// sources that serve `nslcs` first, then the others, one per endpoint.
fn archive_clients(sources: &[ActiveSource], nslcs: &[Nslc]) -> Vec<ArchiveClient> {
    let mut matched: Vec<(String, ArchiveClient)> = Vec::new();
    let mut fallback: Vec<(String, ArchiveClient)> = Vec::new();
    for s in sources {
        let Some(client) = s.archive_client() else {
            continue;
        };
        let endpoint_key = archive_key(&s.config, &client);
        let fdsn_only = s.config.is_fdsn_only();
        let by_station_list = !s.stations_pending && !s.stations.is_empty();
        // Parsed once per source, and only when the filter decides.
        let filter = (fdsn_only && !by_station_list).then(|| StreamFilter::parse(&s.config.filter));
        let is_match = nslcs.iter().any(|nslc| {
            let sid = nslc.station_id();
            if fdsn_only {
                match &filter {
                    None => s.stations.iter().any(|st| st.id == sid),
                    Some(filter) => filter.is_empty() || filter.matches(nslc),
                }
            } else {
                s.subscribed.contains(nslc) || s.stations.iter().any(|st| st.id == sid)
            }
        });
        if is_match {
            matched.push((endpoint_key, client));
        } else {
            fallback.push((endpoint_key, client));
        }
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(matched.len() + fallback.len());
    for (key, client) in matched.into_iter().chain(fallback) {
        if seen.insert(key) {
            out.push(client);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::Station;

    fn fdsn_source(id: &str, endpoint: &str, streams: Vec<Nslc>) -> ActiveSource {
        let config = DataSourceConfig {
            id: id.into(),
            name: id.into(),
            protocol: SourceProtocol::Fdsn,
            enabled: true,
            auto_connect: true,
            endpoint: endpoint.into(),
            fdsn: String::new(),
            discover_taiwan: false,
            filter: String::new(),
            poll_secs: 10,
            use_seedlink: false,
            use_fdsn: true,
            streams: streams.clone(),
        };
        ActiveSource {
            fdsn_client: config.effective_fdsn().map(FdsnClient::new),
            config,
            phase: LinkPhase::Connected,
            detail: String::new(),
            subscribed: streams,
            discover_pending: false,
            ws_client: None,
            stations: Vec::new(),
            stations_pending: false,
            last_poll: None,
            poll_in_flight: false,
        }
    }

    fn urls(clients: &[ArchiveClient]) -> Vec<String> {
        clients
            .iter()
            .map(|c| match c {
                ArchiveClient::Fdsn(c) => c.base_url().to_string(),
                ArchiveClient::WaveServer(_) => "wave server".to_string(),
            })
            .collect()
    }

    #[test]
    fn two_fdsn_only_sources_stay_two_archive_clients() {
        // FDSN sources keep their URL in `endpoint` and leave `fdsn` empty.
        // Keyed by `fdsn`, the second one used to vanish.
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        let first = fdsn_source("relay", "http://127.0.0.1:1/relay", vec![nacb.clone()]);
        let second = fdsn_source("archive", "http://127.0.0.1:2/archive", Vec::new());
        assert!(first.config.fdsn.is_empty() && second.config.fdsn.is_empty());
        let clients = archive_clients(&[first, second], std::slice::from_ref(&nacb));
        assert_eq!(
            urls(&clients),
            ["http://127.0.0.1:1/relay", "http://127.0.0.1:2/archive"]
        );
    }

    #[test]
    fn archive_clients_put_matching_sources_first_and_share_one_per_url() {
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        let other = fdsn_source("other", "http://127.0.0.1:3/x", Vec::new());
        let serving = fdsn_source("serving", "http://127.0.0.1:4/y", vec![nacb.clone()]);
        let same_url = fdsn_source("again", "http://127.0.0.1:4/y", vec![nacb.clone()]);
        let clients = archive_clients(&[other, serving, same_url], std::slice::from_ref(&nacb));
        assert_eq!(
            urls(&clients),
            ["http://127.0.0.1:4/y", "http://127.0.0.1:3/x"]
        );
    }

    /// A SeedLink source running on its FDSN only: `filter` names a station
    /// list when it has one, else its stream filter decides (empty = all).
    fn fdsn_only_source(port: u16, filter: &str, stations: Vec<Station>) -> ActiveSource {
        let mut src = fdsn_source("fdsn-only", "relay.invalid:18000", Vec::new());
        src.config.protocol = SourceProtocol::Seedlink;
        src.config.fdsn = format!("http://127.0.0.1:{port}/f");
        src.config.filter = filter.into();
        src.fdsn_client = src.config.effective_fdsn().map(FdsnClient::new);
        src.stations = stations;
        src
    }

    #[test]
    fn fdsn_only_sources_match_by_station_list_else_by_filter() {
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        let yoj = Nslc::new("JP", "YOJ", "", "BHZ");
        let tw = fdsn_only_source(5, "TW.*.*.BH?", Vec::new());
        assert!(tw.config.is_fdsn_only());
        let any = fdsn_only_source(6, "", Vec::new());
        let listed = fdsn_only_source(7, "TW.*", vec![Station::new("JP", "YOJ", 24.5, 123.0, 0.0)]);
        let mut pending =
            fdsn_only_source(8, "TW.*", vec![Station::new("JP", "YOJ", 24.5, 123.0, 0.0)]);
        pending.stations_pending = true;
        let sources = [tw, any, listed, pending];
        assert_eq!(
            urls(&archive_clients(&sources, std::slice::from_ref(&nacb))),
            [
                "http://127.0.0.1:5/f",
                "http://127.0.0.1:6/f",
                "http://127.0.0.1:8/f",
                "http://127.0.0.1:7/f",
            ],
            "the filter decides while the list is pending"
        );
        assert_eq!(
            urls(&archive_clients(&sources, std::slice::from_ref(&yoj))),
            [
                "http://127.0.0.1:6/f",
                "http://127.0.0.1:7/f",
                "http://127.0.0.1:5/f",
                "http://127.0.0.1:8/f",
            ]
        );
        assert_eq!(
            urls(&archive_clients(&sources, &[])),
            [
                "http://127.0.0.1:5/f",
                "http://127.0.0.1:6/f",
                "http://127.0.0.1:7/f",
                "http://127.0.0.1:8/f",
            ],
            "nothing asked: none matches"
        );
    }

    #[test]
    fn only_idle_subscribed_non_seedlink_sources_are_polled() {
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        let ready = fdsn_source("ready", "http://127.0.0.1:9/z", vec![nacb.clone()]);
        assert!(may_poll(&ready));
        let mut seedlink = fdsn_source("sl", "127.0.0.1:18000", vec![nacb.clone()]);
        seedlink.config.protocol = SourceProtocol::Seedlink;
        let mut busy = fdsn_source("busy", "http://127.0.0.1:9/z", vec![nacb.clone()]);
        busy.poll_in_flight = true;
        let idle = fdsn_source("idle", "http://127.0.0.1:9/z", Vec::new());
        let mut failed = fdsn_source("failed", "http://127.0.0.1:9/z", vec![nacb]);
        failed.phase = LinkPhase::Error;
        for src in [seedlink, busy, idle, failed] {
            assert!(!may_poll(&src), "{}", src.config.id);
        }
    }
}
