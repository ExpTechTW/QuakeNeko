//! Viewport windows, frame emission and link stats.

use std::collections::VecDeque;

use qn_core::Epoch;

use super::Actor;
use super::api::{ChannelLatency, EngineEvent, LinkStats, median_latency};

impl Actor {
    pub(super) fn refresh_viewports(&mut self, now: Epoch) {
        if self.viewports.is_empty() && self.helicorders.is_empty() {
            if !self.viewport_windows.is_empty() {
                self.viewport_windows.clear();
                self.store.set_visible(Vec::new());
                self.coverage_dirty = true;
            }
            return;
        }
        let mut windows = self.viewports.visible_windows(now);
        windows.extend(self.helicorders.visible_windows(now));
        // Only mark global coverage dirty when the set of visible viewers or
        // channels changes (or a fixed window jumps). Smooth live-tail ticking
        // already triggers `moved` on the live viewport itself without forcing
        // every fixed viewport (and hidden analyze scope) to redraw at 5 Hz.
        let same_shape = windows.len() == self.viewport_windows.len()
            && windows.iter().zip(&self.viewport_windows).all(|(a, b)| {
                a.viewer == b.viewer
                    && a.nslc == b.nslc
                    && ((a.t1 - b.t1).abs() <= 2.0 && ((a.t1 - a.t0) - (b.t1 - b.t0)).abs() <= 1e-6)
            });
        self.viewport_windows = windows.clone();
        self.store.set_visible(windows);
        if !same_shape {
            self.coverage_dirty = true;
        }
    }

    pub(super) fn emit_frames(&mut self) {
        if self.coverage_dirty {
            self.viewports.note_coverage();
            self.helicorders.note_coverage();
            self.coverage_dirty = false;
            self.emit(EngineEvent::CoverageChanged);
        }
        let now = self.effective_now();
        let overlay = self.session.overlay();
        for bytes in self.viewports.poll_frames(&self.store, now, &overlay) {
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
