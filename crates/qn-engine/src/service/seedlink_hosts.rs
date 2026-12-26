//! Multiplexed SeedLink connections and their packets.

use std::collections::HashMap;
use std::time::Instant;

use qn_core::{Epoch, Nslc, StationId, Trace};
use qn_net::{SeedLinkConfig, SeedLinkEvent, StreamRequest};

use crate::sources::{EXPTECH_SEEDLINK, SourceProtocol, normalize_host_key};

use super::api::LinkPhase;
use super::streams::{group_streams, sort_unique};
use super::{Actor, HostSeedLink, HostSeedLinkConnection};

// ExpTech closes the connection after 200 commands. Leave room for HELLO, the
// choice of the protocol (SLPROTO, USERAGENT and two INFO, or BATCH), INFO
// STREAMS on a reused socket, END and keepalives.
const EXPTECH_SUBSCRIPTION_BUDGET: usize = 180;

fn connection_requests(
    streams: Vec<StreamRequest>,
    budget: usize,
) -> Result<Vec<Vec<StreamRequest>>, String> {
    let mut groups = Vec::new();
    let mut group = Vec::new();
    let mut remaining = budget;
    for stream in streams {
        let cost = stream.selectors.len() + 2; // STATION and DATA (or TIME)
        if cost > budget {
            return Err(format!(
                "SeedLink subscription for {}.{} needs {cost} commands (limit {budget})",
                stream.net, stream.sta
            ));
        }
        // Each station stays on one socket, so its resume point has one owner.
        if cost > remaining {
            groups.push(std::mem::take(&mut group));
            remaining = budget;
        }
        group.push(stream);
        remaining -= cost;
    }
    if !group.is_empty() {
        groups.push(group);
    }
    Ok(groups)
}

impl HostSeedLink {
    pub(super) fn has_active_connections(&self) -> bool {
        self.connections.iter().any(|c| c.handle.is_some())
    }
}

impl Actor {
    /// Returns `true` when live STA/LTA triggered.
    pub(super) fn on_seedlink_host(
        &mut self,
        host_key: &str,
        index: usize,
        ev: SeedLinkEvent,
    ) -> bool {
        match ev {
            SeedLinkEvent::Connected { .. } => {
                self.set_connection_phase(host_key, index, LinkPhase::Connected, String::new());
                false
            }
            SeedLinkEvent::Data(trace) => {
                let now = self.clock.now();
                self.ingest_live(trace, now)
            }
            SeedLinkEvent::Disconnected { reason } => {
                self.set_connection_phase(host_key, index, LinkPhase::Reconnecting, reason);
                false
            }
            SeedLinkEvent::Error(message) => {
                if self.host_links.get(host_key).is_some_and(|host| {
                    message.starts_with(&host.host)
                        && host.connections[index].phase != LinkPhase::Connected
                }) {
                    self.set_connection_phase(host_key, index, LinkPhase::Error, message.clone());
                }
                self.problem(message);
                false
            }
            SeedLinkEvent::Stopped => false,
        }
    }

    fn set_connection_phase(
        &mut self,
        host_key: &str,
        index: usize,
        phase: LinkPhase,
        detail: String,
    ) {
        let host = self
            .host_links
            .get_mut(host_key)
            .expect("active SeedLink host");
        host.connections[index].phase = phase;
        host.connections[index].detail = detail;
        // A successful handshake on one socket must not hide a failure on another.
        let status = host
            .connections
            .iter()
            .min_by_key(|c| match c.phase {
                LinkPhase::Error => 0,
                LinkPhase::Reconnecting => 1,
                LinkPhase::Connecting => 2,
                LinkPhase::Disconnected => 3,
                LinkPhase::Connected => 4,
            })
            .expect("active SeedLink connection");
        let (phase, detail) = (status.phase, status.detail.clone());
        self.set_host_phase(host_key, phase, detail);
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
        self.host_links
            .entry(host_key.to_string())
            .or_insert_with(|| HostSeedLink {
                host: host.to_string(),
                connections: Vec::new(),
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

    /// Reconciles the shared SeedLink connections for `host_key`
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
            && self.host_links.get(host_key).is_some_and(|h| {
                h.active_streams == union && h.connections.iter().all(|c| c.handle.is_some())
            })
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
        let budget = if host_key == EXPTECH_SEEDLINK {
            EXPTECH_SUBSCRIPTION_BUDGET
        } else {
            usize::MAX
        };
        let groups = match connection_requests(group_streams(&union), budget) {
            Ok(groups) => groups,
            Err(detail) => {
                self.set_host_phase(host_key, LinkPhase::Error, detail.clone());
                self.problem(detail);
                return;
            }
        };
        self.stop_host_link(host_key);
        let link = self.host_links.get_mut(host_key).expect("SeedLink host");
        let mut initial_conn = link.initial_conn.take();
        for streams in groups {
            let mut cfg = SeedLinkConfig::new(&host, streams);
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
            link.connections.push(HostSeedLinkConnection {
                handle: Some(qn_net::spawn_with_conn(cfg, initial_conn.take())),
                phase: LinkPhase::Connecting,
                detail: String::new(),
            });
        }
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
        let connections = std::mem::take(&mut link.connections);
        for handle in connections.iter().filter_map(|c| c.handle.as_ref()) {
            handle.stop();
        }
        let keep_data = !self.host_source_indices(host_key).is_empty();
        let mut resume = HashMap::new();
        for handle in connections.into_iter().filter_map(|c| c.handle) {
            // The worker closes the event queue after its final packet. Preserve
            // those samples and their resume points before replacing the worker.
            for event in &handle.events {
                if keep_data && let SeedLinkEvent::Data(trace) = event {
                    self.ingest_live(trace, self.clock.now());
                }
            }
            resume.extend(handle.sequences());
            handle.join();
        }
        self.host_links
            .get_mut(host_key)
            .expect("SeedLink host")
            .resume
            .extend(resume);
    }

    pub(super) fn stop_all_links(&mut self) {
        self.reset_discover_cancel();
        let keys: Vec<String> = self.host_links.keys().cloned().collect();
        for key in keys {
            self.stop_host_link(&key);
        }
        self.host_links.clear();
    }

    pub(super) fn reap_host_connections(&mut self) {
        let mut finished = Vec::new();
        for (host_key, host) in &mut self.host_links {
            for (index, connection) in host.connections.iter_mut().enumerate() {
                if connection.handle.as_ref().is_some_and(|h| h.is_finished())
                    && let Some(handle) = connection.handle.take()
                {
                    host.resume.extend(handle.sequences());
                    finished.push((host_key.clone(), index, handle));
                }
            }
        }
        for (host_key, index, handle) in finished {
            while let Ok(event) = handle.events.try_recv() {
                self.on_seedlink_host(&host_key, index, event);
            }
            handle.join();
            self.set_connection_phase(
                &host_key,
                index,
                LinkPhase::Error,
                "SeedLink worker stopped".into(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{ActiveSource, EngineConfig, ManualClock};
    use crate::sources::exptech_source;
    use crossbeam_channel::{Receiver, unbounded};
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
        for _ in 0..200 {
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
        panic!("command limit reached before END");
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

    fn next_event(actor: &mut Actor, index: usize, rx: &Receiver<SeedLinkEvent>) -> SeedLinkEvent {
        let event = rx.recv_timeout(TEST_TIMEOUT).unwrap();
        actor.on_seedlink_host(EXPTECH_SEEDLINK, index, event.clone());
        event
    }

    #[test]
    fn exptech_splits_subscriptions_and_resumes_only_the_dropped_connection() {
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
                let mut second = accept(&listener);
                let first_cmds = handshake(&mut first);
                let second_cmds = handshake(&mut second);
                let [(cmds_a, socket_a), (cmds_b, socket_b)] = if first_cmds[1] == "STATION S00 ET"
                {
                    [(first_cmds, first), (second_cmds, second)]
                } else {
                    [(second_cmds, second), (first_cmds, first)]
                };
                let (mut socket_a, mut socket_b) = (socket_a, socket_b);
                assert_eq!(cmds_a.len(), 182);
                assert_eq!(cmds_b.len(), 75);
                assert_eq!(cmds_b[1], "STATION S30 ET");
                assert_eq!(
                    cmds_a
                        .iter()
                        .chain(&cmds_b)
                        .filter(|c| c.starts_with("SELECT "))
                        .count(),
                    165
                );
                send_packet(&mut socket_a, &a, 42, NOW - 2.0);
                send_packet(&mut socket_b, &b, 100, NOW - 2.0);
                wait_to_drop.recv_timeout(TEST_TIMEOUT).unwrap();
                drop(socket_a);
                send_packet(&mut socket_b, &b, 101, NOW - 1.0);

                let mut resumed = accept(&listener);
                let mut expected = cmds_a;
                expected[6] = "DATA 00002B".into();
                assert_eq!(handshake(&mut resumed), expected);
                send_packet(&mut resumed, &a, 43, NOW - 1.0);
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
        let connections = &actor.host_links[EXPTECH_SEEDLINK].connections;
        assert_eq!(connections.len(), 2);
        let a_rx = connections[0].handle.as_ref().unwrap().events.clone();
        let b_rx = connections[1].handle.as_ref().unwrap().events.clone();
        for (index, rx) in [(0, &a_rx), (1, &b_rx)] {
            assert!(matches!(
                next_event(&mut actor, index, rx),
                SeedLinkEvent::Connected { .. }
            ));
            assert!(matches!(
                next_event(&mut actor, index, rx),
                SeedLinkEvent::Data(_)
            ));
        }
        assert_eq!(actor.sources[0].phase, LinkPhase::Connected);
        drop_first.send(()).unwrap();
        assert!(matches!(
            next_event(&mut actor, 0, &a_rx),
            SeedLinkEvent::Disconnected { .. }
        ));
        assert_eq!(actor.sources[0].phase, LinkPhase::Reconnecting);
        assert!(matches!(
            next_event(&mut actor, 1, &b_rx),
            SeedLinkEvent::Data(_)
        ));
        assert!(matches!(
            next_event(&mut actor, 0, &a_rx),
            SeedLinkEvent::Connected { .. }
        ));
        assert!(matches!(
            next_event(&mut actor, 0, &a_rx),
            SeedLinkEvent::Data(_)
        ));
        assert_eq!(actor.sources[0].phase, LinkPhase::Connected);
        assert_eq!(actor.store.buffer(&a).unwrap().end(), Some(NOW));
        assert_eq!(actor.store.buffer(&b).unwrap().end(), Some(NOW));

        actor.stop_host_link(EXPTECH_SEEDLINK);
        let host = &actor.host_links[EXPTECH_SEEDLINK];
        assert_eq!(host.resume[&a.station_id()].seq, 43);
        assert_eq!(host.resume[&b.station_id()].seq, 101);
        assert_eq!(host.resume[&b.station_id()].end, NOW);
        finish.send(()).unwrap();
        server.join().unwrap();
    }
}
