//! Monitor commands, settings, views and automatic events.

use std::path::PathBuf;
use std::time::Instant;

use qn_core::Epoch;
use qn_pipeline::realtime::AutoEvent;

use crate::event::{MessageView, file_safe_id};
use crate::monitor::{
    MonitorJob, MonitorSettings, ReplayPhase, VIEW_INTERVAL, collect_monitor_picks,
    find_auto_event, live_count, monitor_circles, monitor_instruments, new_replay, replay_requests,
    validate_replay,
};

use super::Actor;
use super::api::EngineEvent;

impl Actor {
    // ------------------------------------------------------------ monitor

    /// `<event folder>/auto`, or `auto/replay` for a replay's events.
    fn auto_dir(&self, replay: bool) -> Option<PathBuf> {
        self.cfg.events_dir.as_ref().map(|dir| {
            let auto = dir.join("auto");
            if replay { auto.join("replay") } else { auto }
        })
    }

    /// Reads back the last 7 days of automatic events, then announces the
    /// list and the monitor's state.
    pub(super) fn monitor_startup(&mut self) {
        let now = self.clock.now();
        let dir = self.auto_dir(false);
        for message in self.monitor.restore(dir.as_deref(), now) {
            self.problem(message);
        }
        self.emit_monitor_lists(true);
        self.emit_monitor_view(true);
    }

    /// The automatic events, then the monitor's picks and circles: those
    /// two only when they changed, unless `force`.
    fn emit_monitor_lists(&mut self, force: bool) {
        self.emit_auto_events();
        self.emit_monitor_picks(force);
        self.emit_monitor_circles(force);
    }

    fn emit_auto_events(&mut self) {
        let now = self.monitor.clock(self.clock.now());
        let items = self.monitor.shown().items(now);
        self.emit(EngineEvent::AutoEvents(items));
    }

    pub(super) fn emit_monitor_circles(&mut self, force: bool) {
        let now = self.monitor.clock(self.clock.now());
        let circles = self.circle_model().and_then(|layered| {
            monitor_circles(&self.monitor.shown().events, &self.stations, &layered, now)
        });
        if !force && self.monitor.sent_circles == circles {
            return;
        }
        self.monitor.sent_circles = circles.clone();
        self.emit(EngineEvent::MonitorCircles(circles));
    }

    pub(super) fn emit_monitor_picks(&mut self, force: bool) {
        let now = self.monitor.clock(self.clock.now());
        let (track, window_s) = match &self.monitor.replay {
            Some(replay) => (&replay.track, replay.window_s),
            None => (&self.monitor.live, self.monitor.settings.window_s),
        };
        let picks = collect_monitor_picks(&track.events, track.monitor.as_ref(), now, window_s);
        if !force && self.monitor.sent_picks == picks {
            return;
        }
        self.monitor.sent_picks = picks.clone();
        self.emit(EngineEvent::MonitorPicks(picks));
    }

    /// Monitor stations, live of total, at the monitor clock. Live: data on
    /// all its components within the store's live grace.
    fn monitor_counts(&self, engine_now: Epoch) -> (usize, usize) {
        let live_s = self.store.policy().live_grace_secs;
        match &self.monitor.replay {
            Some(replay) => (
                live_count(&replay.instruments, replay.now, live_s, |n| {
                    replay.buffers.get(n)
                }),
                replay.instruments.len(),
            ),
            None => {
                let instruments = monitor_instruments(&self.subscribed, &self.monitor.settings);
                (
                    live_count(&instruments, engine_now, live_s, |n| self.store.buffer(n)),
                    instruments.len(),
                )
            }
        }
    }

    /// Sends the monitor's state when it changed, at most once a second
    /// (`force`: now, whatever it was).
    pub(super) fn emit_monitor_view(&mut self, force: bool) {
        if !force
            && self
                .monitor
                .sent_at
                .is_some_and(|at| at.elapsed() < VIEW_INTERVAL)
        {
            return;
        }
        let now = self.clock.now();
        let (live, total) = self.monitor_counts(now);
        let view = self.monitor.view(now, live, total);
        if !force && self.monitor.sent.as_ref() == Some(&view) {
            return;
        }
        self.monitor.sent = Some(view.clone());
        self.monitor.sent_at = Some(Instant::now());
        self.emit(EngineEvent::Monitor(view));
    }

    fn sync_monitor_store_keep(&mut self) {
        let keep = if self.monitor.running {
            self.monitor.settings.window_s + 60.0
        } else {
            0.0
        };
        self.store.set_monitor_keep(keep);
    }

    pub(super) fn monitor_delete_auto_event(&mut self, id: &str) {
        let track = match self.monitor.replay.as_mut() {
            Some(r) => &mut r.track,
            None => &mut self.monitor.live,
        };
        match track.delete_event(id) {
            Ok(true) => {}
            Ok(false) => return,
            Err(err) => self.problem(err),
        }
        self.emit_monitor_lists(false);
        self.emit_monitor_view(true);
    }

    pub(super) fn monitor_start(&mut self) {
        let had_replay = self.monitor.replay.take().is_some();
        self.monitor.running = true;
        self.monitor.reset_schedule();
        self.sync_monitor_store_keep();
        let instruments = monitor_instruments(&self.subscribed, &self.monitor.settings);
        let now = self.clock.now();
        self.monitor
            .sta
            .warm_up(&instruments, now, |n| self.store.buffer(n));
        if had_replay {
            self.emit_monitor_lists(false);
        }
        self.pump_monitor();
        self.emit_monitor_view(false);
    }

    pub(super) fn monitor_stop(&mut self) {
        let had_replay = self.monitor.replay.take().is_some();
        self.monitor.running = false;
        self.monitor.reset_schedule();
        self.sync_monitor_store_keep();
        if self.monitor.backfilling {
            self.monitor.backfilling = false;
            self.monitor.backfill_seq = self.monitor.backfill_seq.wrapping_add(1);
        }
        self.monitor.sta.reset();
        self.emit(EngineEvent::MonitorScan(None));
        if had_replay {
            self.emit_monitor_lists(false);
        }
        self.emit_monitor_view(true);
    }

    /// New settings take effect at once: the cadence and the exclusions on
    /// the next cycle, the threshold on the next change. A new window
    /// rebuilds the live monitor around its events (see
    /// [`MonitorRuntime::rebuild_live`]); it keeps running.
    ///
    /// [`MonitorRuntime::rebuild_live`]: crate::monitor::MonitorRuntime::rebuild_live
    pub(super) fn monitor_configure(&mut self, settings: MonitorSettings) {
        if let Err(err) = settings.validate() {
            self.problem(format!("monitor settings refused: {err}"));
            return;
        }
        let prev_window = self.monitor.settings.window_s;
        let exclude_shrunk = self
            .monitor
            .settings
            .exclude
            .iter()
            .any(|code| !settings.excludes(code));
        let window_changed = settings.window_s.to_bits() != prev_window.to_bits();
        let window_grew = settings.window_s > prev_window;
        self.monitor.settings = settings;
        self.monitor.reschedule_from_settings();
        self.sync_monitor_store_keep();
        if window_changed {
            let changes = self.monitor.rebuild_live(self.clock.now());
            self.monitor_changes(false, &changes);
            self.emit_monitor_picks(false);
        }
        if window_grew || exclude_shrunk {
            self.monitor.reset_backfill();
            self.monitor.next_periodic_at = None;
            self.pump_monitor();
        }
        self.emit_monitor_view(false);
    }

    pub(super) fn monitor_replay(&mut self, t0: Epoch, t1: Epoch, speed: f64) {
        if let Err(err) = validate_replay(t0, t1, speed) {
            self.problem(format!("monitor replay refused: {err}"));
            return;
        }
        let instruments = monitor_instruments(&self.subscribed, &self.monitor.settings);
        self.monitor.running = false;
        self.monitor.reset_schedule();
        self.monitor.sta.reset();
        self.monitor.replay_seq = self.monitor.replay_seq.wrapping_add(1);
        let generation = self.monitor.replay_seq;
        let mut replay = new_replay(
            generation,
            &self.monitor.settings,
            instruments,
            (t0, t1, speed),
        );
        let fdsn_clients = self.monitor_fdsn_clients();
        let failed = if fdsn_clients.is_empty() {
            Some("no source is connected".to_string())
        } else if replay.instruments.is_empty() {
            Some("the source has no 3-component monitor stations".to_string())
        } else {
            let chunks = replay_requests(&replay.instruments, t0, t1, replay.window_s);
            let job = MonitorJob::Fetch {
                generation,
                clients: fdsn_clients,
                chunks,
            };
            self.monitor_tx
                .send(job)
                .err()
                .map(|_| "the monitor worker has stopped".to_string())
        };
        if let Some(text) = failed {
            replay.phase = ReplayPhase::Done;
            replay.track.stats.error = Some(text);
        }
        self.monitor.replay = Some(replay);
        self.emit(EngineEvent::MonitorScan(None));
        self.emit_monitor_lists(false);
        self.emit_monitor_view(false);
    }

    /// Writes the live (or replay) monitor's `changes`, sends their alerts
    /// (and the live monitor's reports to Discord), and sends `auto_events`
    /// when the list shown changed.
    pub(super) fn monitor_changes(
        &mut self,
        replay: bool,
        changes: &[qn_pipeline::realtime::EventChange],
    ) {
        let dir = self.auto_dir(replay);
        let threshold = self.monitor.settings.notify_magnitude;
        let track = if replay {
            match self.monitor.replay.as_mut() {
                Some(r) => &mut r.track,
                None => return,
            }
        } else {
            &mut self.monitor.live
        };
        let (alerts, problems) = track.apply(changes, dir.as_deref(), threshold);
        for message in problems {
            self.problem(message);
        }
        for alert in alerts {
            self.emit(EngineEvent::MonitorAlert(alert));
        }
        if !replay {
            self.discord_reports(changes);
        }
        if replay == self.monitor.replay.is_some() && !changes.is_empty() {
            self.emit_auto_events();
            self.emit_monitor_circles(false);
        }
    }

    /// Adds an automatic event to the workspace as the current event,
    /// unsaved and clean, or selects it when it is already there. The live
    /// engine takes it from its monitor. A manual engine (offline: it runs
    /// no monitor) reads the file the live engine wrote, so the review desk
    /// starts from the automatic result; when that fails, only the message
    /// changes.
    pub(super) fn open_auto_event(&mut self, id: &str) {
        let found = if self.cfg.offline {
            self.stored_auto_event(id)
        } else {
            self.monitor
                .find(id)
                .cloned()
                .ok_or_else(|| format!("no automatic event {id}"))
        };
        let auto = match found {
            Ok(auto) => auto,
            Err(text) => {
                self.say(
                    MessageView::new("event.open_failed")
                        .arg("name", id)
                        .arg("text", text),
                );
                return;
            }
        };
        self.abandon_job();
        let mut event = auto.event;
        event.id = file_safe_id(&auto.id);
        self.session.add_auto(&auto.id, event);
        self.scope_to_current(None);
        self.session
            .set_message(MessageView::new("event.opened").arg("name", &auto.id));
        self.event_replaced();
    }

    /// The automatic event `id` from the files the live engine wrote: its
    /// live folder (`auto`), then a replay's (`auto/replay`), where the
    /// monitor wall may have shown it.
    fn stored_auto_event(&self, id: &str) -> Result<AutoEvent, String> {
        let (Some(live), Some(replay)) = (self.auto_dir(false), self.auto_dir(true)) else {
            return Err("no events folder".into());
        };
        find_auto_event(&[&live, &replay], id)
            .map(|(auto, _)| auto)
            .map_err(|err| err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crossbeam_channel::{Receiver, unbounded};

    use super::*;
    use crate::service::{EngineConfig, ManualClock};

    const NOW: Epoch = 100_000.0;

    /// An actor with no workers (the monitor worker included) or sources.
    fn actor() -> (Actor, Receiver<EngineEvent>) {
        let (events, rx) = unbounded();
        let (jobs, _) = unbounded();
        let (analysis_tx, _) = unbounded();
        let analysis = std::thread::spawn(|| {});
        let actor = Actor::new(
            EngineConfig::default(),
            Arc::new(ManualClock::new(NOW)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        );
        (actor, rx)
    }

    /// What was sent, in order. The monitor's state is left out: when it
    /// is not forced, it keeps to a wall-clock pace.
    fn kinds(rx: &Receiver<EngineEvent>) -> Vec<&'static str> {
        rx.try_iter()
            .filter_map(|event| match event {
                EngineEvent::Monitor(_) => None,
                EngineEvent::AutoEvents(_) => Some("auto_events"),
                EngineEvent::MonitorPicks(_) => Some("picks"),
                EngineEvent::MonitorCircles(_) => Some("circles"),
                EngineEvent::MonitorScan(_) => Some("scan"),
                EngineEvent::Problem { .. } => Some("problem"),
                _ => Some("other"),
            })
            .collect()
    }

    #[test]
    fn startup_sends_every_list() {
        let (mut actor, rx) = actor();
        actor.monitor_startup();
        assert_eq!(kinds(&rx), ["auto_events", "picks", "circles"]);
    }

    #[test]
    fn a_replay_and_its_end_send_the_lists_that_changed() {
        let (mut actor, rx) = actor();
        actor.monitor_startup();
        kinds(&rx);
        actor.monitor_replay(NOW - 600.0, NOW - 300.0, 10.0);
        assert_eq!(kinds(&rx), ["scan", "auto_events"]);
        let replay = actor.monitor.replay.as_ref().expect("a replay");
        assert_eq!(replay.phase, ReplayPhase::Done);
        assert_eq!(
            replay.track.stats.error.as_deref(),
            Some("no source is connected")
        );
        actor.monitor_stop();
        assert_eq!(kinds(&rx), ["scan", "auto_events"]);
        assert!(actor.monitor.replay.is_none());
        actor.monitor_stop();
        assert_eq!(kinds(&rx), ["scan"], "no replay: no lists");
    }

    #[test]
    fn starting_after_a_replay_sends_the_lists_then_runs_a_cycle() {
        let (mut actor, rx) = actor();
        actor.monitor_startup();
        actor.monitor_replay(NOW - 600.0, NOW - 300.0, 10.0);
        kinds(&rx);
        actor.monitor_start();
        assert_eq!(kinds(&rx), ["auto_events", "problem"]);
        assert!(actor.monitor.running);
        assert!(actor.monitor.replay.is_none());
        assert!(
            actor
                .monitor
                .live
                .stats
                .error
                .as_deref()
                .is_some_and(|error| error.contains("monitor worker has stopped"))
        );
    }

    #[test]
    fn deleting_an_unknown_event_sends_nothing() {
        let (mut actor, rx) = actor();
        actor.monitor_delete_auto_event("nope");
        assert!(kinds(&rx).is_empty());
    }

    #[test]
    fn opening_an_unknown_automatic_event_says_so() {
        let (mut actor, rx) = actor();
        actor.open_auto_event("20261108130000.00");
        let messages: Vec<Option<MessageView>> = rx
            .try_iter()
            .filter_map(|event| match event {
                EngineEvent::EventChanged(view) => Some(view.message),
                _ => None,
            })
            .collect();
        assert_eq!(
            messages,
            [Some(
                MessageView::new("event.open_failed")
                    .arg("name", "20261108130000.00")
                    .arg("text", "no automatic event 20261108130000.00")
            )]
        );
    }
}
