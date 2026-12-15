//! Multiplexed SeedLink connections, one per host, and their packets.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crossbeam_channel::RecvTimeoutError;
use qn_core::{Epoch, Nslc, Trace};
use qn_net::{SeedLinkConfig, SeedLinkEvent};

use crate::sources::{SourceProtocol, normalize_host_key};

use super::api::LinkPhase;
use super::streams::{group_streams, sort_unique};
use super::{Actor, HostSeedLink};

impl Actor {
    /// Handles one SeedLink event for the multiplexed connection on `host_key`;
    /// returns `true` when live STA/LTA triggered.
    pub(super) fn on_seedlink_host(&mut self, host_key: &str, ev: SeedLinkEvent) -> bool {
        let indices = self.host_source_indices(host_key);
        if indices.is_empty() {
            return false;
        }
        match ev {
            SeedLinkEvent::Connected { .. } => {
                for idx in indices {
                    if !self.sources[idx].subscribed.is_empty() {
                        self.sources[idx].phase = LinkPhase::Connected;
                        self.sources[idx].detail.clear();
                    }
                }
                self.emit_all_status();
                false
            }
            SeedLinkEvent::Data(trace) => {
                let now = self.clock.now();
                self.ingest_live(trace, now)
            }
            SeedLinkEvent::Disconnected { reason } => {
                for idx in indices {
                    if !self.sources[idx].subscribed.is_empty() {
                        self.sources[idx].phase = LinkPhase::Reconnecting;
                        self.sources[idx].detail = reason.clone();
                    }
                }
                self.emit_all_status();
                false
            }
            SeedLinkEvent::Error(message) => {
                let host = self
                    .host_links
                    .get(host_key)
                    .map(|h| h.host.clone())
                    .unwrap_or_default();
                let mut changed = false;
                for idx in indices {
                    if self.sources[idx].subscribed.is_empty() {
                        continue;
                    }
                    let connection_failure = !host.is_empty()
                        && message.starts_with(host.as_str())
                        && self.sources[idx].phase != LinkPhase::Connected;
                    if connection_failure {
                        self.sources[idx].phase = LinkPhase::Error;
                        self.sources[idx].detail = message.clone();
                        changed = true;
                    }
                }
                if changed {
                    self.emit_all_status();
                }
                self.problem(message);
                false
            }
            SeedLinkEvent::Stopped => {
                if let Some(link) = self.host_links.get_mut(host_key) {
                    link.finished = true;
                }
                false
            }
        }
    }

    /// Stores one live trace and notes the samples it added for the
    /// viewports, the helicorders and the monitor. Returns `true` when live
    /// STA/LTA triggered.
    ///
    /// The packet does not mark every viewport's coverage: each viewport
    /// compares the samples and coverage it last drew, so a packet for another
    /// channel or another time sends no frame. Helicorders still redraw on
    /// any packet, as they did.
    pub(super) fn ingest_live(&mut self, trace: Trace, now: Epoch) -> bool {
        let nslc = trace.nslc.clone();
        let accepted = self.store.insert_live(trace, now);
        if accepted.is_empty() {
            return false;
        }
        let mut triggered = false;
        for piece in &accepted {
            let t0 = piece.start;
            let t1 = piece.end_exclusive();
            self.viewports.note_samples(&nslc, t0, t1);
            self.helicorders.note_samples(&nslc, t0, t1);
            if self.monitor.observe_live(piece, now) {
                triggered = true;
            }
        }
        self.dirty.insert(nslc);
        self.helicorders.note_coverage();
        self.packets.push_back(now);
        triggered
    }

    pub(super) fn ensure_host_link(&mut self, host_key: &str, host: &str) {
        self.host_links
            .entry(host_key.to_string())
            .or_insert_with(|| HostSeedLink {
                host: host.to_string(),
                handle: None,
                finished: false,
                resume: HashMap::new(),
                active_streams: Vec::new(),
                initial_conn: None,
                restart_at: None,
            });
    }

    fn host_source_indices(&self, host_key: &str) -> Vec<usize> {
        self.sources
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                (s.config.protocol == SourceProtocol::Seedlink
                    && s.config.seedlink_enabled()
                    && normalize_host_key(&s.config.effective_host()) == host_key)
                    .then_some(i)
            })
            .collect()
    }

    pub(super) fn host_union_streams(&self, host_key: &str) -> Vec<Nslc> {
        let mut union = Vec::new();
        for idx in self.host_source_indices(host_key) {
            union.extend(self.sources[idx].subscribed.iter().cloned());
        }
        sort_unique(&mut union);
        union
    }

    fn host_has_pending_discover(&self, host_key: &str) -> bool {
        self.host_source_indices(host_key)
            .into_iter()
            .any(|idx| self.sources[idx].discover_pending)
    }

    pub(super) fn schedule_host_restart(&mut self, host_key: &str) {
        if self.cfg.subscribe_debounce.is_zero() {
            self.sync_host_link(host_key, false);
            return;
        }
        if let Some(link) = self.host_links.get_mut(host_key) {
            link.restart_at = Some(Instant::now() + self.cfg.subscribe_debounce);
        }
    }

    pub(super) fn flush_due_host_restarts(&mut self) {
        let now = Instant::now();
        let due: Vec<String> = self
            .host_links
            .iter()
            .filter_map(|(k, h)| h.restart_at.filter(|&t| t <= now).map(|_| k.clone()))
            .collect();
        for key in due {
            if let Some(link) = self.host_links.get_mut(&key) {
                link.restart_at = None;
            }
            self.sync_host_link(&key, false);
        }
    }

    /// Reconciles the single multiplexed SeedLink TCP connection for `host_key`
    /// with the union of all subscribed streams across sources sharing that host.
    pub(super) fn sync_host_link(&mut self, host_key: &str, force: bool) {
        if self.host_has_pending_discover(host_key) {
            return;
        }
        let union = self.host_union_streams(host_key);
        if union.is_empty() {
            self.stop_host_link(host_key);
            if let Some(link) = self.host_links.get_mut(host_key) {
                link.active_streams.clear();
                link.initial_conn = None;
                link.restart_at = None;
            }
            for idx in self.host_source_indices(host_key) {
                if self.sources[idx].phase == LinkPhase::Connecting {
                    self.sources[idx].phase = LinkPhase::Error;
                    if self.sources[idx].detail.is_empty() {
                        self.sources[idx].detail = "no streams".into();
                    }
                }
            }
            self.emit_all_status();
            return;
        }
        if !force
            && self
                .host_links
                .get(host_key)
                .is_some_and(|h| h.handle.is_some() && h.active_streams == union)
        {
            if let Some(link) = self.host_links.get_mut(host_key) {
                link.restart_at = None;
            }
            return;
        }
        self.stop_host_link(host_key);
        let Some(link) = self.host_links.get_mut(host_key) else {
            return;
        };
        let host = link.host.clone();
        if host.is_empty() {
            for idx in self.host_source_indices(host_key) {
                self.sources[idx].phase = LinkPhase::Error;
                self.sources[idx].detail = "empty SeedLink host".into();
            }
            self.emit_all_status();
            return;
        }
        let mut cfg = SeedLinkConfig::new(&host, group_streams(&union));
        cfg.resume = link.resume.clone();
        cfg.keepalive = self.cfg.seedlink_keepalive;
        cfg.timeout = self.cfg.seedlink_timeout;
        cfg.connect_timeout = self.cfg.connect_timeout;
        cfg.reconnect_min = self.cfg.reconnect_min;
        cfg.reconnect_max = self.cfg.reconnect_max;
        let initial_conn = link.initial_conn.take();
        link.active_streams = union;
        link.restart_at = None;
        link.finished = false;
        link.handle = Some(qn_net::spawn_with_conn(cfg, initial_conn));
        for idx in self.host_source_indices(host_key) {
            if !self.sources[idx].subscribed.is_empty() {
                self.sources[idx].phase = LinkPhase::Connecting;
                self.sources[idx].detail.clear();
            }
        }
        self.emit_all_status();
    }

    pub(super) fn stop_host_link(&mut self, host_key: &str) {
        let Some(handle) = self.host_links.get_mut(host_key).and_then(|h| {
            h.finished = false;
            h.restart_at = None;
            h.handle.take()
        }) else {
            return;
        };
        handle.stop();
        let events = handle.events.clone();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(20)) {
                Ok(ev) => {
                    let stopped = matches!(ev, SeedLinkEvent::Stopped);
                    self.on_seedlink_host(host_key, ev);
                    if stopped || handle.is_finished() {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) if handle.is_finished() => break,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        while let Ok(ev) = events.try_recv() {
            self.on_seedlink_host(host_key, ev);
        }
        let seqs = handle.sequences();
        handle.join();
        if let Some(link) = self.host_links.get_mut(host_key) {
            if !seqs.is_empty() {
                link.resume.extend(seqs);
            }
            link.finished = false;
            link.active_streams.clear();
        }
    }

    pub(super) fn stop_all_links(&mut self) {
        self.reset_discover_cancel();
        let keys: Vec<String> = self.host_links.keys().cloned().collect();
        for key in keys {
            self.stop_host_link(&key);
        }
        self.host_links.clear();
    }

    pub(super) fn reap_host_link(&mut self, host_key: &str) {
        let Some(handle) = self.host_links.get_mut(host_key).and_then(|h| {
            h.finished = false;
            h.handle.take()
        }) else {
            return;
        };
        let events = handle.events.clone();
        while let Ok(ev) = events.try_recv() {
            self.on_seedlink_host(host_key, ev);
        }
        let seqs = handle.sequences();
        handle.join();
        if let Some(link) = self.host_links.get_mut(host_key) {
            if !seqs.is_empty() {
                link.resume.extend(seqs);
            }
            link.finished = false;
            link.active_streams.clear();
        }
    }
}
