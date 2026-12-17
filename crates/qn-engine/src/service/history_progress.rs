//! Progress tracking for a history fetch across several sources.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use qn_core::Epoch;

use super::PROGRESS_INTERVAL;
use super::api::HistoryProgressView;
use super::jobs::JobOut;

struct TargetProgress {
    stage: &'static str,
    /// A source tried for stations their chosen source could not serve.
    fallback: bool,
    started: Instant,
    work_started: Option<Instant>,
    last_advance: Option<Instant>,
    advances: u32,
    done: u32,
    total: u32,
    finished: bool,
}

impl TargetProgress {
    fn new(now: Instant) -> Self {
        Self {
            stage: "discovering",
            fallback: false,
            started: now,
            work_started: None,
            last_advance: None,
            advances: 0,
            done: 0,
            total: 0,
            finished: false,
        }
    }

    fn eta_at(&self, now: Instant) -> Option<f64> {
        if self.finished {
            return Some(0.0);
        }
        if self.total == 0 {
            return None;
        }
        if self.done >= self.total {
            return Some(0.0);
        }
        if self.done == 0 {
            return None;
        }
        let origin = self.work_started.unwrap_or(self.started);
        let elapsed = now.duration_since(origin).as_secs_f64();
        if elapsed < 0.25 {
            return None;
        }
        let remaining = f64::from(self.total - self.done);
        let since_last = self
            .last_advance
            .map_or(0.0, |t| now.duration_since(t).as_secs_f64());
        let elapsed_at_last = (elapsed - since_last).max(0.05);
        let base_eta = remaining / (f64::from(self.done) / elapsed_at_last);
        let avg_step = elapsed_at_last / f64::from(self.advances.max(1));
        let eta = if since_last <= avg_step {
            (base_eta - since_last).max(1.0)
        } else {
            remaining / (f64::from(self.done) / elapsed)
        };
        Some(eta.clamp(0.0, 3600.0))
    }
}

struct HistoryProgressState {
    started: Instant,
    targets: Vec<TargetProgress>,
    last_emit: Instant,
}

impl HistoryProgressState {
    fn stage_rank(stage: &str) -> u8 {
        match stage {
            "discovering" => 0,
            "waveforms" => 1,
            "responses" => 2,
            _ => 1,
        }
    }

    fn ensure_target(&mut self, idx: usize, now: Instant) -> &mut TargetProgress {
        while self.targets.len() <= idx {
            self.targets.push(TargetProgress::new(now));
        }
        &mut self.targets[idx]
    }

    fn snapshot(&self, now: Instant) -> HistoryProgressView {
        let elapsed_s = now.duration_since(self.started).as_secs_f64();
        let mut done: u32 = 0;
        let mut total: u32 = 0;
        let mut active_stage: Option<&'static str> = None;
        let mut fallback_stage: &'static str = "discovering";
        let mut any_unfinished = false;
        let mut retrying = false;
        let mut any_unknown_eta = false;
        let mut max_eta: f64 = 0.0;

        for t in &self.targets {
            done = done.saturating_add(t.done);
            total = total.saturating_add(t.total);
            if Self::stage_rank(t.stage) > Self::stage_rank(fallback_stage) {
                fallback_stage = t.stage;
            }
            if !t.finished {
                any_unfinished = true;
                retrying |= t.fallback;
                active_stage = Some(match active_stage {
                    Some(cur) if Self::stage_rank(cur) <= Self::stage_rank(t.stage) => cur,
                    _ => t.stage,
                });
                match t.eta_at(now) {
                    Some(eta) => {
                        if eta > max_eta {
                            max_eta = eta;
                        }
                    }
                    None => {
                        any_unknown_eta = true;
                    }
                }
            }
        }

        // Fallback sources run only after every chosen source finished.
        let stage = if retrying {
            "fallback"
        } else {
            active_stage.unwrap_or(fallback_stage)
        };
        let eta_s = if !any_unfinished && total > 0 {
            Some(0.0)
        } else if any_unfinished && !any_unknown_eta {
            Some(max_eta.clamp(0.0, 3600.0))
        } else {
            None
        };
        HistoryProgressView {
            stage: stage.into(),
            done,
            total,
            elapsed_s,
            eta_s,
        }
    }
}

pub(super) struct HistoryProgressTracker {
    seq: u64,
    t0: Epoch,
    t1: Epoch,
    tx: Sender<JobOut>,
    inner: Mutex<HistoryProgressState>,
}

impl HistoryProgressTracker {
    pub(super) fn new(seq: u64, t0: Epoch, t1: Epoch, tx: Sender<JobOut>) -> Self {
        let now = Instant::now();
        let tracker = Self {
            seq,
            t0,
            t1,
            tx,
            inner: Mutex::new(HistoryProgressState {
                started: now,
                targets: Vec::new(),
                last_emit: now - Duration::from_secs(1),
            }),
        };
        tracker.update(|_, _| true);
        tracker
    }

    /// Applies `change` to the state and sends a snapshot, under one lock:
    /// always when `change` returns true, else only once
    /// [`PROGRESS_INTERVAL`] has passed since the last one. A poisoned lock
    /// changes and sends nothing.
    fn update(&self, change: impl FnOnce(&mut HistoryProgressState, Instant) -> bool) {
        let Ok(mut st) = self.inner.lock() else {
            return;
        };
        let force = change(&mut st, Instant::now());
        let now = Instant::now();
        if force || now.duration_since(st.last_emit) >= PROGRESS_INTERVAL {
            st.last_emit = now;
            let progress = st.snapshot(now);
            let _ = self.tx.send(JobOut::HistoryProgress {
                seq: self.seq,
                t0: self.t0,
                t1: self.t1,
                progress,
            });
        }
    }

    pub(super) fn init_targets(&self, count: usize) {
        self.update(|st, now| {
            st.targets = (0..count).map(|_| TargetProgress::new(now)).collect();
            true
        });
    }

    /// Adds `count` fallback targets after the existing ones and returns
    /// the index of the first.
    pub(super) fn add_fallback_targets(&self, count: usize) -> usize {
        let mut base = 0;
        self.update(|st, now| {
            base = st.targets.len();
            st.targets.extend((0..count).map(|_| TargetProgress {
                fallback: true,
                ..TargetProgress::new(now)
            }));
            true
        });
        base
    }

    pub(super) fn add_work(&self, target_idx: usize, stage: &'static str, units: u32) {
        self.update(|st, now| {
            let t = st.ensure_target(target_idx, now);
            let changed =
                HistoryProgressState::stage_rank(stage) > HistoryProgressState::stage_rank(t.stage);
            if changed {
                t.stage = stage;
            }
            if t.work_started.is_none() && units > 0 {
                t.work_started = Some(now);
            }
            t.total = t.total.saturating_add(units);
            changed || units > 0
        });
    }

    pub(super) fn advance(&self, target_idx: usize, stage: &'static str, delta: u32) {
        self.update(|st, now| {
            let t = st.ensure_target(target_idx, now);
            let changed =
                HistoryProgressState::stage_rank(stage) > HistoryProgressState::stage_rank(t.stage);
            if changed {
                t.stage = stage;
            }
            if t.work_started.is_none() {
                t.work_started = Some(now);
            }
            t.done = t
                .done
                .saturating_add(delta)
                .min(t.total.max(t.done + delta));
            if delta > 0 {
                t.last_advance = Some(now);
                t.advances = t.advances.saturating_add(1);
            }
            let finished = t.total > 0 && t.done >= t.total;
            changed || finished
        });
    }

    pub(super) fn finish_target(&self, target_idx: usize) {
        self.update(|st, now| {
            let t = st.ensure_target(target_idx, now);
            t.finished = true;
            if t.done < t.total {
                t.done = t.total;
            }
            true
        });
    }

    /// Periodic 1 s heartbeat so elapsed time and ETA recalculate continuously
    /// even while a slow FDSN HTTP chunk is in flight.
    pub(super) fn tick(&self) {
        self.update(|_, _| true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// New work, stage changes, finished targets, fallback targets and the
    /// heartbeat are always sent; other updates only once the interval has
    /// passed since the last snapshot.
    #[test]
    fn tracker_sends_forced_updates_and_throttles_the_rest() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let tracker = HistoryProgressTracker::new(7, 10.0, 20.0, tx);
        // The last snapshot is "just sent" until an hour from now.
        let hold = || {
            tracker.inner.lock().unwrap().last_emit = Instant::now() + Duration::from_secs(3600);
        };
        tracker.init_targets(2);
        tracker.add_work(0, "waveforms", 4);
        hold();
        tracker.advance(0, "waveforms", 1);
        hold();
        tracker.add_work(0, "waveforms", 0);
        tracker.advance(1, "responses", 0);
        assert_eq!(tracker.add_fallback_targets(1), 2);
        tracker.advance(0, "waveforms", 3);
        tracker.finish_target(2);
        tracker.tick();
        // Long after the last snapshot, a plain update is sent too.
        tracker.inner.lock().unwrap().last_emit = Instant::now() - Duration::from_secs(1);
        tracker.advance(1, "responses", 0);
        hold();
        tracker.advance(1, "responses", 0);

        let sent: Vec<(String, u32, u32)> = rx
            .try_iter()
            .map(|out| match out {
                JobOut::HistoryProgress {
                    seq,
                    t0,
                    t1,
                    progress,
                } => {
                    assert_eq!((seq, t0, t1), (7, 10.0, 20.0));
                    (progress.stage, progress.done, progress.total)
                }
                _ => panic!("not a progress update"),
            })
            .collect();
        let want = [
            ("discovering", 0, 0),
            ("discovering", 0, 0),
            ("discovering", 0, 4),
            ("waveforms", 1, 4),
            ("fallback", 1, 4),
            ("fallback", 4, 4),
            ("waveforms", 4, 4),
            ("waveforms", 4, 4),
            ("waveforms", 4, 4),
        ]
        .map(|(stage, done, total)| (stage.to_string(), done, total));
        assert_eq!(sent, want);
    }

    #[test]
    fn history_progress_tracks_per_target_stage_and_recalculates_eta_when_stalled() {
        let t0 = Instant::now();
        let mut st = HistoryProgressState {
            started: t0,
            targets: vec![TargetProgress::new(t0), TargetProgress::new(t0)],
            last_emit: t0,
        };
        // Fast source (0): 53 waveform channels + 4 response units, finishes in 2s.
        st.targets[0].stage = "responses";
        st.targets[0].work_started = Some(t0);
        st.targets[0].total = 57;
        st.targets[0].done = 57;
        st.targets[0].advances = 10;
        st.targets[0].last_advance = Some(t0 + Duration::from_secs(2));
        st.targets[0].finished = true;

        // Slow source (1): 94 waveform channels, still waiting on its first chunk.
        st.targets[1].stage = "waveforms";
        st.targets[1].work_started = Some(t0);
        st.targets[1].total = 94;
        st.targets[1].done = 0;

        let snap0 = st.snapshot(t0 + Duration::from_secs(2));
        assert_eq!(
            snap0.stage, "waveforms",
            "unfinished waveforms must not display as responses"
        );
        assert_eq!(snap0.done, 57);
        assert_eq!(snap0.total, 151);
        assert_eq!(
            snap0.eta_s, None,
            "must not extrapolate fast source speed onto slow source with zero progress"
        );

        // Slow source completes first chunk (6/94) at t = 3s (avg_step = 3s, base_eta = 88/2 = 44s).
        st.targets[1].done = 6;
        st.targets[1].advances = 1;
        st.targets[1].last_advance = Some(t0 + Duration::from_secs(3));
        let snap1 = st.snapshot(t0 + Duration::from_secs(3));
        assert!((snap1.eta_s.unwrap() - 44.0).abs() < 0.2);

        // 1s later (within avg_step = 3s): counts down smoothly to ~43s.
        let snap2 = st.snapshot(t0 + Duration::from_secs(4));
        assert!((snap2.eta_s.unwrap() - 43.0).abs() < 0.2);

        // 12s later (stalled well past avg_step): ETA dynamically revises upward (~220s), never frozen!
        let snap3 = st.snapshot(t0 + Duration::from_secs(15));
        assert!(snap3.eta_s.unwrap() > 150.0);
        let snap4 = st.snapshot(t0 + Duration::from_secs(16));
        assert!(snap4.eta_s.unwrap() > snap3.eta_s.unwrap());
    }

    #[test]
    fn history_progress_shows_the_fallback_stage_while_a_fallback_source_runs() {
        let t0 = Instant::now();
        let mut st = HistoryProgressState {
            started: t0,
            targets: vec![TargetProgress::new(t0)],
            last_emit: t0,
        };
        st.targets[0].stage = "responses";
        st.targets[0].total = 10;
        st.targets[0].done = 10;
        st.targets[0].finished = true;
        assert_eq!(st.snapshot(t0).stage, "responses");

        st.targets.push(TargetProgress {
            fallback: true,
            ..TargetProgress::new(t0)
        });
        st.targets[1].stage = "waveforms";
        st.targets[1].total = 3;
        let snap = st.snapshot(t0);
        assert_eq!(snap.stage, "fallback");
        assert_eq!(
            (snap.done, snap.total),
            (10, 13),
            "real counts, both sources"
        );

        st.targets[1].done = 3;
        st.targets[1].finished = true;
        assert_ne!(st.snapshot(t0).stage, "fallback");
    }
}
