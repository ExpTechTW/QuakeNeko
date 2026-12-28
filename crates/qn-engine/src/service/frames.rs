//! Viewport windows, frame emission and link stats.

use std::collections::VecDeque;

use qn_core::Epoch;

use super::Actor;
use super::api::{ChannelLatency, EngineEvent, LinkStats, median_latency};

impl Actor {
    /// Gives the store the viewers' windows at `now`, and while a magnitude
    /// job waits the teleseismic spans it loads ([`Self::magnitude_windows`]).
    pub(super) fn refresh_viewports(&mut self, now: Epoch) {
        let magnitudes = self.magnitude_windows();
        if self.viewports.is_empty() && self.helicorders.is_empty() && magnitudes.is_empty() {
            if !self.viewport_windows.is_empty() {
                self.viewport_windows.clear();
                self.store.set_visible(Vec::new());
                self.coverage_dirty = true;
            }
            return;
        }
        let mut windows = self.viewports.visible_windows(now);
        windows.extend(self.helicorders.visible_windows(now));
        windows.extend(magnitudes);
        if !windows.is_empty() && windows == self.viewport_windows {
            // The store was given these very windows (every viewer change
            // refreshes, and the page's own windows only apply with no
            // viewer), so an unchanged view costs no copy.
            return;
        }
        // Only mark global coverage dirty when the set of visible viewers or
        // channels changes (or a fixed window jumps). Smooth live-tail ticking
        // already triggers `moved` on the live viewport itself without forcing
        // every fixed viewport to redraw at 5 Hz.
        let same_shape = windows.len() == self.viewport_windows.len()
            && windows.iter().zip(&self.viewport_windows).all(|(a, b)| {
                a.viewer == b.viewer
                    && a.nslc == b.nslc
                    && ((a.t1 - b.t1).abs() <= 2.0 && ((a.t1 - a.t0) - (b.t1 - b.t0)).abs() <= 1e-6)
            });
        self.store.set_visible(windows.clone());
        self.viewport_windows = windows;
        if !same_shape {
            self.coverage_dirty = true;
        }
    }

    pub(super) fn emit_frames(&mut self) {
        if self.coverage_dirty {
            self.viewports.note_coverage();
            self.helicorders.note_coverage();
            self.coverage_dirty = false;
        }
        let now = self.effective_now();
        self.session.set_frame_stations(&self.stations);
        let overlay = self.session.frame_overlay();
        for bytes in self.viewports.poll_frames(&self.store, now, overlay) {
            self.emit(EngineEvent::Frame(bytes));
        }
        for bytes in self.helicorders.poll_frames(&self.store, now) {
            self.emit(EngineEvent::Frame(bytes));
        }
        let mut problems = self.viewports.take_problems();
        problems.extend(self.helicorders.take_problems());
        for message in problems {
            self.problem(message);
        }
    }

    pub(super) fn emit_stats(&mut self, now: Epoch) {
        let packets_per_s = packet_rate(&mut self.packets, now);
        let mut latency = Vec::new();
        for n in &self.subscribed {
            if let Some(end) = self.store.buffer(n).and_then(qn_core::TraceBuffer::end) {
                latency.push(ChannelLatency {
                    nslc: n.clone(),
                    latency_s: now - end,
                });
            }
        }
        let median_latency_s = median_latency(
            &latency
                .iter()
                .map(|item| item.latency_s)
                .collect::<Vec<_>>(),
        );
        self.emit(EngineEvent::Stats(LinkStats {
            packets_per_s,
            latency,
            median_latency_s,
            now,
        }));
    }
}

/// Seconds of arrivals behind the reported packet rate. A 20 Hz channel's
/// record holds about 45 s, so a single tick is almost always empty.
const PACKET_WINDOW_S: f64 = 30.0;

fn packet_rate(arrivals: &mut VecDeque<Epoch>, now: Epoch) -> f64 {
    while arrivals
        .front()
        .is_some_and(|time| now - time > PACKET_WINDOW_S)
    {
        arrivals.pop_front();
    }
    arrivals.len() as f64 / PACKET_WINDOW_S
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use crossbeam_channel::{Receiver, unbounded};
    use qn_core::{Nslc, Trace};

    use crate::service::{EngineConfig, ManualClock};
    use crate::viewport::{DisplayOptions, RowKind, RowSpec, TimeWindow, ViewportSpec};

    /// An actor with no worker threads or sources, on a hand-set clock at `now`.
    fn actor(now: Epoch) -> (Actor, Arc<ManualClock>, Receiver<EngineEvent>) {
        let (events, rx) = unbounded();
        let (jobs, _) = unbounded();
        let (analysis_tx, _) = unbounded();
        let analysis = std::thread::spawn(|| {});
        let clock = Arc::new(ManualClock::new(now));
        let actor = Actor::new(
            EngineConfig::default(),
            clock.clone(),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        );
        (actor, clock, rx)
    }

    fn frames(rx: &Receiver<EngineEvent>) -> usize {
        rx.try_iter()
            .filter(|event| matches!(event, EngineEvent::Frame(_)))
            .count()
    }

    /// Moves the clock on by one 200 ms tick and runs the frame half of `on_tick`.
    fn tick(actor: &mut Actor, clock: &ManualClock) {
        let now = clock.get() + 0.2;
        clock.set(now);
        actor.refresh_viewports(now);
        actor.emit_frames();
    }

    #[test]
    fn live_packets_outside_a_fixed_viewport_send_no_frame() {
        let start = 100_000.0;
        let (mut actor, clock, rx) = actor(start);
        let row = Nslc::new("TW", "NACB", "", "BHZ");
        let other = Nslc::new("TW", "NACB", "", "BHN");
        // An hour ago: [start-3600, start-3000) at 20 Hz, with a hole over
        // [start-3400, start-3390).
        actor.store.insert_live(
            Trace::new(row.clone(), start - 3_600.0, 20.0, vec![1.0; 20 * 200]),
            start,
        );
        actor.store.insert_live(
            Trace::new(row.clone(), start - 3_390.0, 20.0, vec![1.0; 20 * 390]),
            start,
        );
        assert!(actor.viewports.set(ViewportSpec {
            id: "main".into(),
            rows: vec![RowSpec::new(row.clone(), RowKind::Wave)],
            window: TimeWindow::Fixed {
                t0: start - 3_500.0,
                t1: start - 3_200.0,
            },
            px_width: 300.0,
            display: DisplayOptions::default(),
        }));
        tick(&mut actor, &clock);
        assert_eq!(frames(&rx), 1, "the first frame");
        tick(&mut actor, &clock);
        assert_eq!(frames(&rx), 0, "idle");

        // Five ticks of live packets for the row's channel and for a channel
        // no row shows, all near now.
        let live = start - 10.0;
        for i in 0..5 {
            for nslc in [&row, &other] {
                let t0 = live + 2.0 * f64::from(i);
                actor.ingest_live(Trace::new(nslc.clone(), t0, 20.0, vec![2.0; 40]), start);
            }
            tick(&mut actor, &clock);
        }
        assert_eq!(frames(&rx), 0, "packets outside the window send nothing");

        // The same packet again adds nothing.
        actor.ingest_live(Trace::new(row.clone(), live, 20.0, vec![2.0; 40]), start);
        tick(&mut actor, &clock);
        assert_eq!(frames(&rx), 0, "a repeated packet sends nothing");

        // A late packet that fills the hole is on screen at once.
        actor.ingest_live(
            Trace::new(row.clone(), start - 3_400.0, 20.0, vec![5.0; 200]),
            start,
        );
        tick(&mut actor, &clock);
        assert_eq!(frames(&rx), 1, "samples inside the window send a frame");
    }

    fn fixed(id: &str, rows: &[&Nslc], t0: Epoch, t1: Epoch) -> ViewportSpec {
        ViewportSpec {
            id: id.into(),
            rows: rows
                .iter()
                .map(|nslc| RowSpec::new((*nslc).clone(), RowKind::Wave))
                .collect(),
            window: TimeWindow::Fixed { t0, t1 },
            px_width: 300.0,
            display: DisplayOptions::default(),
        }
    }

    /// The viewers' windows reach the store (seen through what it would
    /// still fetch), and coverage is redrawn only when their shape changes.
    #[test]
    fn viewer_windows_reach_the_store_and_a_new_shape_redraws_coverage() {
        let now = 100_000.0;
        let (mut actor, _clock, _rx) = actor(now);
        let z = Nslc::new("TW", "NACB", "", "BHZ");
        let n = Nslc::new("TW", "NACB", "", "BHN");
        let wanted = |actor: &Actor, nslc: &Nslc, t0: Epoch, t1: Epoch| {
            actor.store.archive_pending(nslc, t0, t1, now)
        };

        // Windows the page set while no viewer is open stay until one opens.
        actor.store.set_visible(vec![crate::store::VisibleWindow {
            viewer: "page".into(),
            nslc: n.clone(),
            t0: now - 1_000.0,
            t1: now - 900.0,
        }]);
        actor.refresh_viewports(now);
        assert!(!actor.coverage_dirty);
        assert!(actor.viewport_windows.is_empty());
        assert!(wanted(&actor, &n, now - 1_000.0, now - 900.0));

        // A viewer's windows replace them.
        assert!(
            actor
                .viewports
                .set(fixed("main", &[&z], now - 3_500.0, now - 3_200.0))
        );
        actor.refresh_viewports(now);
        assert!(actor.coverage_dirty, "a new viewer");
        assert_eq!(actor.viewport_windows.len(), 1);
        assert!(wanted(&actor, &z, now - 3_500.0, now - 3_200.0));
        assert!(
            wanted(&actor, &z, now - 3_790.0, now - 3_750.0),
            "with its margin"
        );
        assert!(!wanted(&actor, &n, now - 1_000.0, now - 900.0));

        // The same windows again: nothing to redraw, the store keeps them.
        actor.coverage_dirty = false;
        let before = actor.viewport_windows.clone();
        actor.refresh_viewports(now);
        assert!(!actor.coverage_dirty);
        assert_eq!(actor.viewport_windows, before);
        assert!(wanted(&actor, &z, now - 3_500.0, now - 3_200.0));

        // A small slide of the same span keeps the shape, but the windows follow.
        assert!(
            actor
                .viewports
                .set(fixed("main", &[&z], now - 3_499.0, now - 3_199.0))
        );
        actor.refresh_viewports(now);
        assert!(!actor.coverage_dirty, "a slide of under 2 s");
        assert_eq!(actor.viewport_windows[0].t0, before[0].t0 + 1.0);
        assert_eq!(actor.viewport_windows[0].t1, before[0].t1 + 1.0);
        assert!(wanted(&actor, &z, now - 3_200.0, now - 3_199.0));

        // A jump, another span, or another row is a new shape.
        for (rows, t0, t1) in [
            (vec![&z], now - 3_000.0, now - 2_700.0),
            (vec![&z], now - 3_000.0, now - 2_600.0),
            (vec![&z, &n], now - 3_000.0, now - 2_600.0),
        ] {
            actor.coverage_dirty = false;
            assert!(actor.viewports.set(fixed("main", &rows, t0, t1)));
            actor.refresh_viewports(now);
            assert!(actor.coverage_dirty, "{} rows {t0}..{t1}", rows.len());
            assert_eq!(actor.viewport_windows.len(), rows.len());
            for nslc in rows {
                assert!(wanted(&actor, nslc, t0, t1));
            }
        }
        // The first window's margin is no longer on screen.
        assert!(!wanted(&actor, &z, now - 3_790.0, now - 3_750.0));

        // The last viewer closed: no windows.
        actor.coverage_dirty = false;
        assert!(actor.viewports.remove("main"));
        actor.refresh_viewports(now);
        assert!(actor.coverage_dirty);
        assert!(actor.viewport_windows.is_empty());
        assert!(!wanted(&actor, &z, now - 3_000.0, now - 2_600.0));
        actor.coverage_dirty = false;
        actor.refresh_viewports(now);
        assert!(!actor.coverage_dirty, "already empty");
    }

    /// The event's channels are loaded like a viewport's. Nobody sees them, so
    /// they send no frame and keep nothing for drawing.
    #[test]
    fn the_scope_is_loaded_and_not_drawn() {
        let start = 100_000.0;
        let (mut actor, clock, rx) = actor(start);
        let row = Nslc::new("TW", "NACB", "", "BHZ");
        let (t0, t1) = (start - 3_600.0, start - 3_400.0);
        actor.store.insert_live(
            Trace::new(row.clone(), t0, 20.0, vec![1.0; 20 * 200]),
            start,
        );
        let scope = |channels| Some(crate::event::Scope { t0, t1, channels });
        assert!(actor.session.set_scope(scope(vec![row.clone()])));
        actor.sync_scope();
        let loaded = &actor.viewport_windows;
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].nslc, row);
        assert!(loaded[0].t0 <= t0 && loaded[0].t1 >= t1);
        actor.viewports.note_event();
        actor.viewports.note_samples(&row, t0, t1);
        actor.emit_frames();
        tick(&mut actor, &clock);
        assert_eq!(frames(&rx), 0);
        assert_eq!(actor.viewports.memory(), Default::default());

        // A viewport beside it draws as before.
        let window = TimeWindow::Fixed { t0, t1 };
        let main = ViewportSpec {
            id: "main".into(),
            rows: vec![RowSpec::new(row, RowKind::Wave)],
            window,
            px_width: 400.0,
            display: DisplayOptions::default(),
        };
        assert!(actor.viewports.set(main.clone()));
        tick(&mut actor, &clock);
        assert_eq!(frames(&rx), 1);
        assert_eq!(actor.viewports.memory().rows, 1);
        assert_eq!(actor.viewport_windows.len(), 2);

        // No channels: nothing to load.
        actor.session.set_scope(scope(Vec::new()));
        actor.sync_scope();
        assert_eq!(actor.viewport_windows.len(), 1);

        // Hidden once is not hidden for good.
        assert!(actor.viewports.set_hidden(main.clone()));
        actor.viewports.note_event();
        tick(&mut actor, &clock);
        assert_eq!(frames(&rx), 0);
        assert!(actor.viewports.set(main));
        tick(&mut actor, &clock);
        assert_eq!(frames(&rx), 1);
    }

    #[test]
    fn packet_rate_averages_recent_arrivals() {
        let mut arrivals: VecDeque<Epoch> = (0..15).map(|i| 100.0 + f64::from(i)).collect();
        assert!((packet_rate(&mut arrivals, 114.0) - 0.5).abs() < 1e-9);
        assert_eq!(arrivals.len(), 15);
        assert!((packet_rate(&mut arrivals, 135.0) - 10.0 / 30.0).abs() < 1e-9);
        assert_eq!(arrivals.len(), 10);
        assert_eq!(packet_rate(&mut arrivals, 1_000.0), 0.0);
        assert!(arrivals.is_empty());
    }
}
