//! The automatic locate cycle: live and replay pumps, backfill and results.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use qn_core::{Epoch, Trace};
use qn_pipeline::models::{ModelChoice, ResolvedModel};
use qn_velocity::{BundledModel, Role};

use crate::monitor::{
    CycleData, CycleJob, CycleKind, InFlight, MonitorJob, MonitorOutcome, ReplayPhase,
    cycle_traces, monitor_instruments, recent_picks, replay_requests,
};

use super::Actor;
use super::api::EngineEvent;

impl Actor {
    /// Starts the next cycle when it is due and none is running.
    pub(super) fn pump_monitor(&mut self) {
        if self.monitor.in_flight.is_some() {
            return;
        }
        if self.monitor.replay.is_some() {
            self.pump_replay();
        } else if self.monitor.running {
            self.pump_live();
        }
    }

    fn pump_live(&mut self) {
        let now = self.clock.now();
        if !self.monitor.live_due(now) {
            return;
        }
        // Wait until stream discovery and station metadata finish before the
        // very first cycle so startup does not waste its initial run on zero
        // stations and push the real first scan out by 30 s.
        if self.monitor.last_finish.is_none()
            && (self.stations_pending || (!self.sources.is_empty() && self.subscribed.is_empty()))
        {
            return;
        }
        let instruments = monitor_instruments(&self.subscribed, &self.monitor.settings);
        // Once per connection, pull the recent `window_s` (1 h) of 3-C data
        // from FDSN so the very first auto-locate immediately covers the last
        // hour instead of waiting for live SeedLink packets to accumulate.
        if !self.monitor.backfilled && !self.monitor.backfilling && !instruments.is_empty() {
            let fdsn_clients = self.monitor_fdsn_clients();
            if !fdsn_clients.is_empty() {
                self.monitor.backfill_seq = self.monitor.backfill_seq.wrapping_add(1);
                let generation = self.monitor.backfill_seq;
                let chunks =
                    replay_requests(&instruments, now, now, self.monitor.settings.window_s);
                let job = MonitorJob::Backfill {
                    generation,
                    clients: fdsn_clients,
                    chunks,
                };
                if self.monitor_tx.send(job).is_ok() {
                    self.monitor.backfilling = true;
                    self.emit_monitor_view(true);
                    return;
                }
                self.monitor.backfilled = true;
            }
        }
        if self.monitor.rebuild {
            let changes = self.monitor.rebuild_live(now);
            self.monitor_changes(false, &changes);
        }
        let Some(monitor) = self.monitor.live.monitor.take() else {
            return;
        };
        let traces = cycle_traces(&instruments, now, self.monitor.settings.window_s, |n| {
            self.store.buffer(n)
        });
        let data = CycleData::measure(&instruments, &traces, now);
        // A trigger whose picks are not committed yet stays pending for its
        // own cycle.
        if self.monitor.sta_due_at.is_none_or(|t| now >= t) {
            self.monitor.sta_pending = false;
            self.monitor.sta_due_at = None;
        }
        self.launch_cycle(CycleKind::Live, monitor, now, traces, data);
    }

    fn pump_replay(&mut self) {
        let Some(replay) = self.monitor.replay.as_mut() else {
            return;
        };
        if replay.phase != ReplayPhase::Running {
            return;
        }
        if replay.finished() {
            replay.phase = ReplayPhase::Done;
            return;
        }
        if !replay.due() {
            return;
        }
        let Some(monitor) = replay.track.monitor.take() else {
            return;
        };
        let now = replay.next_time();
        replay.now = now;
        replay.cycles += 1;
        replay.advanced_at = Some(Instant::now());
        let traces = cycle_traces(&replay.instruments, now, replay.window_s, |n| {
            replay.buffers.get(n)
        });
        let data = CycleData::measure(&replay.instruments, &traces, now);
        let kind = CycleKind::Replay(replay.generation);
        self.launch_cycle(kind, monitor, now, traces, data);
    }

    fn launch_cycle(
        &mut self,
        kind: CycleKind,
        monitor: qn_pipeline::realtime::Monitor,
        now: Epoch,
        traces: Vec<Trace>,
        data: CycleData,
    ) {
        let job = CycleJob {
            kind,
            monitor,
            now,
            traces,
            stations: self.stations.clone(),
            picker: self.phasenet.clone(),
            model: self.monitor_model(),
        };
        self.monitor.in_flight = Some(InFlight { kind, data, now });
        if let Err(err) = self.monitor_tx.send(MonitorJob::Cycle(Box::new(job))) {
            self.monitor.in_flight = None;
            if let MonitorJob::Cycle(job) = err.into_inner() {
                let error = Err("the monitor worker has stopped".to_string());
                self.on_cycle(kind, job.monitor, error, Duration::ZERO, None);
            }
        } else {
            self.emit_monitor_view(true);
        }
    }

    /// The catalogue's default model ([`Role::Default`], TW-H14 1-D):
    /// magnitudes, the location circles, and association before any 3-D
    /// table is built.
    pub(super) fn resolve_1d(&self) -> qn_pipeline::Result<ResolvedModel> {
        self.registry
            .resolve(&ModelChoice::new(BundledModel::with_role(Role::Default)))
    }

    /// The event panel's association model: TW-H14 1-D, or the 3-D model's
    /// tables ([`Role::Tables`]) once some have been built (stations without
    /// one use its 1-D fallback); with the models for earthquakes beyond the
    /// stations ([`ModelRegistry::far_models`](qn_pipeline::models::ModelRegistry::far_models)),
    /// so the monitor and the desk's auto-pick also associate those.
    pub(super) fn monitor_model(&self) -> Result<ResolvedModel, String> {
        let three_d = self
            .tables
            .as_ref()
            .filter(|registry| registry.table_progress().ready > 0);
        let far = match self.registry.far_models() {
            Ok(far) => Some(far),
            Err(err) => {
                log::warn!("no out-of-network association: {err}");
                None
            }
        };
        match three_d {
            Some(registry) => {
                registry.resolve(&ModelChoice::new(BundledModel::with_role(Role::Tables)))
            }
            None => self.resolve_1d(),
        }
        .map(|model| model.with_far(far))
        .map_err(|err| err.to_string())
    }

    pub(super) fn on_monitor(&mut self, out: MonitorOutcome) {
        match out {
            MonitorOutcome::Scan { kind, scan } => {
                if kind == CycleKind::Live
                    && self
                        .monitor
                        .in_flight
                        .as_ref()
                        .is_some_and(|f| f.kind == kind)
                {
                    self.emit(EngineEvent::MonitorScan(Some(scan)));
                }
                return;
            }
            MonitorOutcome::Fetched {
                generation,
                traces,
                failures,
            } => self.on_replay_data(generation, traces, failures),
            MonitorOutcome::Backfilled {
                generation,
                traces,
                failures,
            } => self.on_backfill_data(generation, traces, failures),
            MonitorOutcome::Cycle {
                kind,
                monitor,
                result,
                took,
                loaded,
            } => {
                if let Some(picker) = loaded {
                    self.store_picker(picker);
                }
                let flight = self.monitor.in_flight.take().filter(|f| f.kind == kind);
                if kind == CycleKind::Live {
                    self.emit(EngineEvent::MonitorScan(None));
                }
                self.on_cycle(kind, *monitor, result, took, flight);
            }
        }
        self.pump_monitor();
        self.emit_monitor_view(true);
    }

    fn on_backfill_data(&mut self, generation: u64, traces: Vec<Trace>, failures: Vec<String>) {
        if generation != self.monitor.backfill_seq {
            return;
        }
        self.monitor.backfilling = false;
        let now = self.clock.now();
        if traces.is_empty() && !failures.is_empty() {
            self.monitor.backfill_attempts = self.monitor.backfill_attempts.saturating_add(1);
            for failure in &failures {
                log::warn!(
                    "monitor startup backfill attempt {} failed: {failure}",
                    self.monitor.backfill_attempts
                );
            }
            if self.monitor.backfill_attempts < 3 {
                // Transient FDSN error: keep backfilled = false and retry in 10 s
                // rather than permanently giving up on the 1-hour history.
                if self.monitor.running && self.monitor.replay.is_none() {
                    self.monitor.next_periodic_at = Some(now + 10.0);
                }
                return;
            }
        }
        self.monitor.backfilled = true;
        self.monitor.backfill_attempts = 0;
        if !traces.is_empty() {
            let trace_count = traces.len();
            let mut ch_set = BTreeSet::new();
            for trace in traces {
                let nslc = trace.nslc.clone();
                ch_set.insert(nslc.clone());
                let t0 = trace.start;
                let t1 = trace.end_exclusive();
                self.viewports.note_samples(&nslc, t0, t1);
                self.helicorders.note_samples(&nslc, t0, t1);
                self.store.insert_live(trace, now);
                self.dirty.insert(nslc);
            }
            log::info!(
                "monitor startup backfill loaded {trace_count} trace(s) across {} channel(s)",
                ch_set.len()
            );
            self.coverage_dirty = true;
            let instruments = monitor_instruments(&self.subscribed, &self.monitor.settings);
            self.monitor
                .sta
                .warm_up(&instruments, now, |n| self.store.buffer(n));
        }
        for failure in failures {
            log::warn!("monitor startup backfill partial failure: {failure}");
        }
        // Trigger the initial 1-hour auto-locate immediately after backfill.
        if self.monitor.running && self.monitor.replay.is_none() {
            self.monitor.next_periodic_at = None;
        }
    }

    fn on_replay_data(&mut self, generation: u64, traces: Vec<Trace>, failures: Vec<String>) {
        let Some(replay) = self
            .monitor
            .replay
            .as_mut()
            .filter(|r| r.generation == generation && r.phase == ReplayPhase::Fetching)
        else {
            return;
        };
        if traces.is_empty() && !failures.is_empty() {
            replay.phase = ReplayPhase::Done;
            replay.track.stats.error = Some(failures.join("; "));
            return;
        }
        replay.fill(traces);
        replay.phase = ReplayPhase::Running;
        for failure in failures {
            self.problem(format!("replay data: {failure}"));
        }
    }

    /// A cycle came back: the monitor returns to its owner, the numbers and
    /// the changes are recorded. A replay's cycle after that replay has ended
    /// is dropped.
    fn on_cycle(
        &mut self,
        kind: CycleKind,
        monitor: qn_pipeline::realtime::Monitor,
        result: Result<qn_pipeline::realtime::StepReport, String>,
        took: Duration,
        flight: Option<InFlight>,
    ) {
        let engine_now = self.clock.now();
        let (replay, finished_at) = match kind {
            CycleKind::Live => {
                self.monitor.live.monitor = Some(monitor);
                self.monitor.note_live_finished(engine_now);
                (false, engine_now)
            }
            CycleKind::Replay(generation) => {
                let Some(r) = self
                    .monitor
                    .replay
                    .as_mut()
                    .filter(|r| r.generation == generation)
                else {
                    return;
                };
                r.track.monitor = Some(monitor);
                (true, r.now)
            }
        };
        let cycle_now = flight.as_ref().map_or(finished_at, |f| f.now);
        let data = flight.map(|f| f.data).unwrap_or_default();
        let track = match self.monitor.replay.as_mut() {
            Some(r) if replay => &mut r.track,
            _ => &mut self.monitor.live,
        };
        track.stats.last_cycle_at = Some(finished_at);
        track.stats.cycle_ms = Some(took.as_secs_f64() * 1e3);
        track.stats.lag_s = data.median_end().map(|end| finished_at - end);
        let mut problem_msg = None;
        let mut changes = match result {
            Ok(report) => {
                track.stats.picks_10m = track
                    .monitor
                    .as_ref()
                    .map_or(0, |m| recent_picks(m, cycle_now));
                track.stats.error = None;
                track.stats.teleseisms = report.teleseisms.clone();
                let label = if replay { "replay" } else { "live" };
                track.log_cycle(label, cycle_now, &report, &data);
                report.changes
            }
            Err(err) => {
                track.stats.error = Some(err.clone());
                problem_msg = Some(format!("monitor cycle failed: {err}"));
                Vec::new()
            }
        };
        if !track.pending_deletes.is_empty() {
            let deleted: std::collections::HashSet<String> =
                track.pending_deletes.drain(..).collect();
            if let Some(m) = track.monitor.as_mut() {
                for id in &deleted {
                    m.delete_event(id);
                }
            }
            changes.retain(|c| !deleted.contains(&c.event.id));
            track.events.retain(|e| !deleted.contains(&e.id));
        }
        if let Some(msg) = problem_msg {
            self.problem(msg);
        }
        self.monitor_changes(replay, &changes);
        if !replay && self.monitor.rebuild {
            let changes = self.monitor.rebuild_live(engine_now);
            self.monitor_changes(false, &changes);
        }
        if replay == self.monitor.replay.is_some() {
            self.emit_monitor_picks(false);
        }
        if let Some(r) = self.monitor.replay.as_mut().filter(|_| replay)
            && r.finished()
        {
            r.phase = ReplayPhase::Done;
        }
    }
}
