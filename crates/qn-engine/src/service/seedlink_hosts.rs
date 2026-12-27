//! The SeedLink connection of each host and its packets.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use qn_core::{Epoch, Nslc, StationId, Trace};
use qn_net::{SeedLinkConfig, SeedLinkEvent};

use crate::sources::{SourceProtocol, normalize_host_key};

use super::api::LinkPhase;
use super::streams::{group_streams, sort_unique};
use super::{Actor, HostSeedLink};

impl Actor {
    /// Returns `true` when live STA/LTA triggered.
    pub(super) fn on_seedlink_host(&mut self, host_key: &str, ev: SeedLinkEvent) -> bool {
        match ev {
            SeedLinkEvent::Connected { .. } => {
                if let Some(link) = self.host_links.get_mut(host_key) {
                    link.reconnect_attempts = 0;
                }
                self.set_host_phase(host_key, LinkPhase::Connected, String::new());
                false
            }
            SeedLinkEvent::Data(trace) => {
                let now = self.clock.now();
                self.ingest_live(trace, now)
            }
            SeedLinkEvent::Disconnected { reason } => {
                self.set_host_phase(host_key, LinkPhase::Reconnecting, reason);
                false
            }
            SeedLinkEvent::Error(message) => {
                // A failed attempt to connect names the server; other
                // problems leave the connection as it is.
                if self
                    .host_links
                    .get(host_key)
                    .is_some_and(|host| message.starts_with(&host.host))
                {
                    self.set_host_phase(host_key, LinkPhase::Error, message.clone());
                }
                self.problem(message);
                false
            }
            SeedLinkEvent::Stopped => false,
        }
    }

    fn set_host_phase(&mut self, host_key: &str, phase: LinkPhase, detail: String) {
        for idx in self.host_source_indices(host_key) {
            if !self.sources[idx].subscribed.is_empty() {
                self.sources[idx].phase = phase;
                self.sources[idx].detail.clone_from(&detail);
            }
        }
        self.emit_all_status();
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
        self.new_samples = true;
        self.helicorders.note_coverage();
        self.packets.push_back(now);
        triggered
    }

    pub(super) fn ensure_host_link(&mut self, host_key: &str, host: &str) {
        match self.host_links.entry(host_key.to_string()) {
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                // Same normalized key, possibly a different spelling of the
                // host: keep the current effective spelling for reconnects.
                entry.get_mut().host = host.to_string();
            }
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(HostSeedLink {
                    host: host.to_string(),
                    handle: None,
                    resume: HashMap::new(),
                    active_streams: Vec::new(),
                    initial_conn: None,
                    restart_at: None,
                    reconnect_attempts: 0,
                });
            }
        }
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
            // Keep the earliest pending restart; a later trigger must not
            // push a queued reconnect further out.
            if link.restart_at.is_none() {
                link.restart_at = Some(Instant::now() + self.cfg.subscribe_debounce);
            }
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

    /// Reconciles the shared SeedLink connection for `host_key`
    /// with the union of all subscribed streams across sources sharing that host.
    pub(super) fn sync_host_link(&mut self, host_key: &str, force: bool) {
        if self.host_has_pending_discover(host_key) {
            return;
        }
        let union = self.host_union_streams(host_key);
        if union.is_empty() {
            self.stop_host_link(host_key);
            if let Some(link) = self.host_links.get_mut(host_key) {
                link.initial_conn = None;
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
                .is_some_and(|h| h.active_streams == union && h.handle.is_some())
        {
            if let Some(link) = self.host_links.get_mut(host_key) {
                link.restart_at = None;
            }
            return;
        }
        let Some(link) = self.host_links.get(host_key) else {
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
        self.stop_host_link(host_key);
        let link = self.host_links.get_mut(host_key).expect("SeedLink host");
        let mut cfg = SeedLinkConfig::new(&host, group_streams(&union));
        for stream in &cfg.streams {
            let station = StationId::new(&stream.net, &stream.sta);
            if let Some(&point) = link.resume.get(&station) {
                cfg.resume.insert(station, point);
            }
        }
        cfg.keepalive = self.cfg.seedlink_keepalive;
        cfg.timeout = self.cfg.seedlink_timeout;
        cfg.connect_timeout = self.cfg.connect_timeout;
        cfg.reconnect_min = self.cfg.reconnect_min;
        cfg.reconnect_max = self.cfg.reconnect_max;
        link.handle = Some(qn_net::spawn_with_conn(cfg, link.initial_conn.take()));
        link.active_streams = union;
        link.restart_at = None;
        self.set_host_phase(host_key, LinkPhase::Connecting, String::new());
    }

    pub(super) fn stop_host_link(&mut self, host_key: &str) {
        let Some(link) = self.host_links.get_mut(host_key) else {
            return;
        };
        link.restart_at = None;
        link.active_streams.clear();
        let Some(handle) = link.handle.take() else {
            return;
        };
        handle.stop();
        // The worker closes the event queue after its final packet. Preserve
        // those samples and the resume points before replacing the worker.
        let keep_data = !self.host_source_indices(host_key).is_empty();
        for event in &handle.events {
            if keep_data && let SeedLinkEvent::Data(trace) = event {
                self.ingest_live(trace, self.clock.now());
            }
        }
        if let Some(link) = self.host_links.get_mut(host_key) {
            link.resume.extend(handle.sequences());
        }
        handle.join();
    }

    pub(super) fn stop_all_links(&mut self) {
        self.reset_discover_cancel();
        let keys: Vec<String> = self.host_links.keys().cloned().collect();
        for key in keys {
            self.stop_host_link(&key);
        }
        self.host_links.clear();
    }

    pub(super) fn reap_host_links(&mut self) {
        let mut finished = Vec::new();
        for (host_key, host) in &mut self.host_links {
            if let Some(handle) = host.handle.take_if(|h| h.is_finished()) {
                host.resume.extend(handle.sequences());
                finished.push((host_key.clone(), handle));
            }
        }
        for (host_key, handle) in finished {
            while let Ok(event) = handle.events.try_recv() {
                self.on_seedlink_host(&host_key, event);
            }
            handle.join();
            if !self.host_union_streams(&host_key).is_empty()
                && !self.host_has_pending_discover(&host_key)
            {
                // The worker died while streams were still subscribed:
                // queue a backoff restart instead of leaving the host dead.
                if let Some(link) = self.host_links.get_mut(&host_key) {
                    link.reconnect_attempts = link.reconnect_attempts.saturating_add(1);
                    let backoff = reconnect_backoff(
                        self.cfg.reconnect_min,
                        self.cfg.reconnect_max,
                        link.reconnect_attempts,
                    );
                    link.restart_at = Some(Instant::now() + backoff);
                }
                self.set_host_phase(
                    &host_key,
                    LinkPhase::Reconnecting,
                    "SeedLink worker stopped".into(),
                );
            } else {
                self.set_host_phase(
                    &host_key,
                    LinkPhase::Error,
                    "SeedLink worker stopped".into(),
                );
            }
        }
    }
}

/// Backoff for an engine-level SeedLink restart: the first retry waits
/// `min`, each subsequent attempt doubles, capped at `max`. `attempts` is
/// the count after incrementing, so it is at least 1 for callers.
fn reconnect_backoff(min: Duration, max: Duration, attempts: u32) -> Duration {
    let shift = attempts.saturating_sub(1).min(31);
    let scaled = min.checked_mul(1u32 << shift).unwrap_or(Duration::MAX);
    scaled.min(max).max(min)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{ActiveSource, EngineConfig, ManualClock};
    use crate::sources::{EXPTECH_SEEDLINK, exptech_source};
    use crossbeam_channel::unbounded;
    use std::io::{BufRead, BufReader, ErrorKind, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;
    use std::time::Duration;

    const NOW: Epoch = 1_700_000_200.0;
    const TEST_TIMEOUT: Duration = Duration::from_secs(5);

    fn accept(listener: &TcpListener) -> TcpStream {
        let deadline = Instant::now() + TEST_TIMEOUT;
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    return stream;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("accept SeedLink connection: {e}"),
            }
        }
    }

    fn handshake(stream: &mut TcpStream) -> Vec<String> {
        stream.set_read_timeout(Some(TEST_TIMEOUT)).unwrap();
        stream.set_nodelay(true).unwrap();
        let mut buf = BufReader::new(stream);
        let mut commands = Vec::new();
        loop {
            let mut line = String::new();
            assert_ne!(buf.read_line(&mut line).unwrap(), 0, "incomplete handshake");
            let command = line.trim();
            commands.push(command.to_owned());
            match command {
                "HELLO" => buf
                    .get_mut()
                    .write_all(b"SeedLink v3.0\r\nTest\r\n")
                    .unwrap(),
                "END" => return commands,
                _ => buf.get_mut().write_all(b"OK\r\n").unwrap(),
            }
        }
    }

    fn send_packet(stream: &mut TcpStream, nslc: &Nslc, sequence: u32, t0: Epoch) {
        let trace = Trace::new(nslc.clone(), t0, 20.0, vec![0.0; 20]);
        let packet = qn_mseed::write_traces(&[trace], qn_mseed::Encoding::Float32, 512).unwrap();
        assert_eq!(packet.len(), 512);
        stream
            .write_all(format!("SL{sequence:06X}").as_bytes())
            .unwrap();
        stream.write_all(&packet).unwrap();
    }

    /// ExpTech once closed a connection after 200 commands.
    #[test]
    fn one_connection_carries_every_stream_and_resumes_each_station() {
        let mut streams = Vec::new();
        for station in 0..44 {
            for chan in ["SHE", "SHN", "SHZ", "SNZ"]
                .into_iter()
                .take(if station < 33 { 4 } else { 3 })
            {
                streams.push(Nslc::new("ET", &format!("S{station:02}"), "00", chan));
            }
        }
        sort_unique(&mut streams);
        assert_eq!(streams.len(), 165);
        let a = Nslc::new("ET", "S00", "00", "SHZ");
        let b = Nslc::new("ET", "S30", "00", "SHZ");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        listener.set_nonblocking(true).unwrap();
        let (drop_first, wait_to_drop) = unbounded();
        let (finish, wait_to_finish) = unbounded();
        let server = {
            let (a, b) = (a.clone(), b.clone());
            std::thread::spawn(move || {
                let mut first = accept(&listener);
                let mut commands = handshake(&mut first);
                // HELLO, STATION and DATA of 44 stations, the streams, END.
                assert_eq!(commands.len(), 1 + 2 * 44 + 165 + 1);
                send_packet(&mut first, &a, 42, NOW - 2.0);
                send_packet(&mut first, &b, 100, NOW - 2.0);
                wait_to_drop.recv_timeout(TEST_TIMEOUT).unwrap();
                let another = listener.accept().map(|_| ());
                assert_eq!(another.unwrap_err().kind(), ErrorKind::WouldBlock);
                drop(first);

                let mut resumed = accept(&listener);
                for (station, data) in [("S00", "DATA 00002B"), ("S30", "DATA 000065")] {
                    let at = commands
                        .iter()
                        .position(|c| c == &format!("STATION {station} ET"));
                    commands[at.unwrap() + 5] = data.into();
                }
                assert_eq!(handshake(&mut resumed), commands);
                send_packet(&mut resumed, &a, 43, NOW - 1.0);
                send_packet(&mut resumed, &b, 101, NOW - 1.0);
                wait_to_finish.recv_timeout(TEST_TIMEOUT).unwrap();
            })
        };

        let mut actor = Actor::new(
            EngineConfig {
                reconnect_min: Duration::from_millis(25),
                reconnect_max: Duration::from_millis(25),
                ..EngineConfig::default()
            },
            Arc::new(ManualClock::new(NOW)),
            unbounded().0,
            unbounded().0,
            Vec::new(),
            unbounded().0,
            std::thread::spawn(|| {}),
        );
        actor.sources.push(ActiveSource {
            config: exptech_source(),
            phase: LinkPhase::Connecting,
            detail: String::new(),
            subscribed: streams,
            discover_pending: false,
            fdsn_client: None,
            ws_client: None,
            stations: Vec::new(),
            stations_pending: false,
            last_poll: None,
            poll_in_flight: false,
        });
        actor.ensure_host_link(EXPTECH_SEEDLINK, &address);
        actor.rebuild_subscribed();
        actor.sync_host_link(EXPTECH_SEEDLINK, false);
        let handle = actor.host_links[EXPTECH_SEEDLINK].handle.as_ref();
        let rx = handle.unwrap().events.clone();
        let expect = |actor: &mut Actor, want: fn(&SeedLinkEvent) -> bool, phase| {
            let event = rx.recv_timeout(TEST_TIMEOUT).unwrap();
            assert!(want(&event), "{event:?}");
            actor.on_seedlink_host(EXPTECH_SEEDLINK, event);
            assert_eq!(actor.sources[0].phase, phase);
        };
        let connected = |e: &SeedLinkEvent| matches!(e, SeedLinkEvent::Connected { .. });
        let data = |e: &SeedLinkEvent| matches!(e, SeedLinkEvent::Data(_));
        let lost = |e: &SeedLinkEvent| matches!(e, SeedLinkEvent::Disconnected { .. });
        expect(&mut actor, connected, LinkPhase::Connected);
        expect(&mut actor, data, LinkPhase::Connected);
        expect(&mut actor, data, LinkPhase::Connected);
        drop_first.send(()).unwrap();
        expect(&mut actor, lost, LinkPhase::Reconnecting);
        expect(&mut actor, connected, LinkPhase::Connected);
        expect(&mut actor, data, LinkPhase::Connected);
        // The last packet is still in the queue when the connection stops.
        let deadline = Instant::now() + TEST_TIMEOUT;
        while rx.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        actor.stop_host_link(EXPTECH_SEEDLINK);
        assert_eq!(actor.store.buffer(&a).unwrap().end(), Some(NOW));
        assert_eq!(actor.store.buffer(&b).unwrap().end(), Some(NOW));

        let host = &actor.host_links[EXPTECH_SEEDLINK];
        assert_eq!(host.resume[&a.station_id()].seq, 43);
        assert_eq!(host.resume[&b.station_id()].seq, 101);
        assert_eq!(host.resume[&b.station_id()].end, NOW);
        finish.send(()).unwrap();
        server.join().unwrap();
    }
}
