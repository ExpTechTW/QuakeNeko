//! How long a stage of a run still takes, from what its work has cost so far.
//!
//! The rate is that of the last seconds, not of the whole stage: other work
//! on the machine comes and goes. A solver that leaves out still water works
//! on more cells with every step, so the rate alone tells a tenth of the time
//! that is left early in a run. It says how many cells the last step worked on
//! ([`qn_tsunami::Progress::active`]). The side of that part grows evenly, as
//! the wave front moves, until the whole grid is active.

use std::time::{Duration, Instant};

/// The longest time that is told, seconds.
const LONGEST_S: f64 = 48.0 * 3600.0;
/// Nothing is told when nothing more was done for this long.
const SILENT: Duration = Duration::from_secs(3);
/// Nothing is told before this much work was measured.
const FIRST: Duration = Duration::from_millis(250);
/// The rate is that of this long before now, or of a tenth of the stage when
/// that is longer.
const RECENT: Duration = Duration::from_secs(2);

/// How far a stage had come at one moment.
#[derive(Clone, Copy, Debug)]
struct Sample {
    at: Instant,
    done: u64,
    /// Units done, each counted by the share of it that was worked on.
    work: f64,
    active: f64,
}

/// The progress of one stage over time.
#[derive(Clone, Debug)]
pub(super) struct Rate {
    samples: Vec<Sample>,
}

impl Rate {
    pub fn new(at: Instant) -> Self {
        Self {
            samples: vec![Sample {
                at,
                done: 0,
                work: 0.0,
                active: 1.0,
            }],
        }
    }

    /// `done` units are done at `at`; the last one worked on the share
    /// `active` of the grid. Fewer than before are a download that began
    /// again: the measuring does too.
    pub fn note(&mut self, at: Instant, done: u64, active: f64) {
        let last = self.samples[self.samples.len() - 1];
        if done < last.done {
            *self = Self::new(at);
            self.samples[0].done = done;
        }
        if done <= last.done {
            return;
        }
        let active = active.clamp(1e-6, 1.0);
        let sample = Sample {
            at,
            done,
            work: last.work + (done - last.done) as f64 * active,
            active,
        };
        // A step may take microseconds and a run hours: the samples stand
        // farther apart the longer the stage goes on.
        let apart = (at - self.samples[0].at) / 1000;
        let n = self.samples.len();
        if n > 2 && at - self.samples[n - 2].at < apart.max(Duration::from_millis(20)) {
            self.samples[n - 1] = sample;
        } else {
            self.samples.push(sample);
        }
    }

    /// Seconds until `total` units are done; `None` while too little is
    /// measured, and when the work has stopped. Until that is certain the time
    /// grows, as the rate falls.
    pub fn left_s(&self, now: Instant, total: u64) -> Option<f64> {
        let (first, last) = (self.samples[0], self.samples[self.samples.len() - 1]);
        if total == 0 || last.done == 0 {
            return None;
        }
        if last.done >= total {
            return Some(0.0);
        }
        let measured = last.at - first.at;
        if measured < FIRST || now.saturating_duration_since(last.at) > SILENT {
            return None;
        }
        let since = last.at - RECENT.max(measured / 10).min(measured);
        let from = self.samples[self.samples.partition_point(|s| s.at <= since) - 1];
        let spent = now.saturating_duration_since(from.at);
        let cost = spent.as_secs_f64() / (last.work - from.work);
        let half = self.samples[self
            .samples
            .partition_point(|s| s.done <= last.done / 2)
            .clamp(1, self.samples.len() - 1)];
        let side = last.active.sqrt();
        let growth = if half.done < last.done {
            (side - half.active.sqrt()).max(0.0) / (last.done - half.done) as f64
        } else {
            0.0
        };
        let left = cost * work_left(side, growth, (total - last.done) as f64);
        Some(left.min(LONGEST_S))
    }
}

/// The work of `units` more when the active part is a square of `side` (1 is
/// the whole grid) whose side grows by `growth` with each unit.
fn work_left(side: f64, growth: f64, units: f64) -> f64 {
    if growth <= 0.0 {
        return side * side * units;
    }
    let growing = ((1.0 - side) / growth).clamp(0.0, units);
    let end = side + growth * growing;
    (end.powi(3) - side.powi(3)) / (3.0 * growth) + (units - growing)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds a run of `steps` steps whose step `k` works on `active(k)` of the
    /// grid and costs `seconds(k)`, and returns the estimates with the time
    /// that was really left, after each of the shares `at` of the steps.
    fn estimates(
        steps: u64,
        active: impl Fn(u64) -> f64,
        seconds: impl Fn(u64) -> f64,
        at: &[f64],
    ) -> Vec<(f64, f64)> {
        let start = Instant::now();
        let all: f64 = (0..steps).map(&seconds).sum();
        let mut rate = Rate::new(start);
        let (mut spent, mut out) = (0.0, Vec::new());
        for k in 0..steps {
            spent += seconds(k);
            let now = start + Duration::from_secs_f64(spent);
            rate.note(now, k + 1, active(k));
            if at.iter().any(|s| (s * steps as f64) as u64 == k + 1) {
                let left = rate.left_s(now, steps).expect("measured long enough");
                out.push((left, all - spent));
            }
        }
        assert_eq!(out.len(), at.len());
        out
    }

    #[test]
    fn even_work_is_told_exactly() {
        for (left, real) in estimates(1000, |_| 1.0, |_| 0.05, &[0.1, 0.5, 0.9]) {
            assert!((left / real - 1.0).abs() < 1e-3, "{left} of {real}");
        }
    }

    /// Twelve hours of work are told as twelve hours, not cut at one.
    #[test]
    fn a_run_of_hours_is_told_in_hours() {
        let long = estimates(10_000, |_| 1.0, |_| 4.32, &[0.001])[0];
        assert!(
            (long.0 - long.1).abs() < 60.0 && long.0 > 40_000.0,
            "{long:?}"
        );
        let longer = estimates(1_000_000, |_| 1.0, |_| 4.0, &[0.0001])[0].0;
        assert_eq!(longer, LONGEST_S);
    }

    /// The active part grows from a small square until it fills the grid at
    /// 40 % of the run. The rate alone would tell a tenth of the time early on.
    /// What a step costs besides its cells is not known apart, so early on the
    /// time is told within a half, and well once the grid is full.
    #[test]
    fn a_growing_active_part_is_seen_ahead() {
        let active = |k: u64| (0.05 + 0.95 * k as f64 / 800.0).min(1.0).powi(2);
        let seconds = |k: u64| 0.002 + 0.5 * active(k);
        let within = |at: &[f64], factor: f64| {
            for (left, real) in estimates(2000, active, seconds, at) {
                assert!(
                    left < factor * real && real < factor * left,
                    "{left:.1} s told, {real:.1} s left"
                );
            }
        };
        within(&[0.05, 0.1, 0.2], 1.5);
        within(&[0.3, 0.6, 0.9], 1.1);
    }

    /// Something else takes half of the machine: the estimate follows within
    /// a tenth of the run, and does not keep the earlier speed.
    #[test]
    fn a_change_of_speed_is_followed() {
        let seconds = |k: u64| if k < 500 { 0.02 } else { 0.04 };
        let told = estimates(1000, |_| 1.0, seconds, &[0.6])[0];
        assert!((told.0 / told.1 - 1.0).abs() < 0.05, "{told:?}");
    }

    #[test]
    fn nothing_is_told_before_it_is_measured() {
        let start = Instant::now();
        let mut rate = Rate::new(start);
        assert_eq!(rate.left_s(start, 100), None);
        rate.note(start + Duration::from_millis(100), 5, 1.0);
        assert_eq!(rate.left_s(start + Duration::from_millis(100), 100), None);
        rate.note(start + Duration::from_millis(500), 25, 1.0);
        let now = start + Duration::from_millis(500);
        assert_eq!(rate.left_s(now, 0), None, "the total is not known");
        assert!((rate.left_s(now, 100).unwrap() - 1.5).abs() < 1e-6);
        let later = now + Duration::from_secs(1);
        rate.note(later, 100, 1.0);
        assert_eq!(rate.left_s(later, 100), Some(0.0));
    }

    /// The time never runs out while something is left to do.
    #[test]
    fn a_standstill_is_told_as_longer_and_then_as_unknown() {
        let start = Instant::now();
        let at = |s: f64| start + Duration::from_secs_f64(s);
        let mut rate = Rate::new(start);
        for k in 1..=20 {
            rate.note(at(0.1 * f64::from(k)), 5 * u64::from(k as u32), 1.0);
        }
        // 50 units a second, and half a second's work is left.
        assert!((rate.left_s(at(2.0), 125).unwrap() - 0.5).abs() < 1e-6);
        let told: Vec<f64> = [2.2, 2.7, 4.0, 5.0]
            .map(|s| rate.left_s(at(s), 125).unwrap())
            .into();
        assert!(told[0] > 0.5 && told.windows(2).all(|w| w[0] < w[1]));
        for s in [5.1, 60.0, 3000.0] {
            assert_eq!(rate.left_s(at(s), 125), None);
        }
        // It goes on from where it stopped.
        rate.note(at(60.0), 110, 1.0);
        assert!(rate.left_s(at(60.0), 125).unwrap() > 0.0);
    }

    #[test]
    fn what_was_lost_is_left_to_do_again() {
        let start = Instant::now();
        let at = |s: f64| start + Duration::from_secs_f64(s);
        let mut rate = Rate::new(start);
        for k in 1..=17 {
            rate.note(at(f64::from(k)), u64::from(k as u32), 1.0);
        }
        assert!((rate.left_s(at(17.0), 30).unwrap() - 13.0).abs() < 1e-6);
        rate.note(at(18.0), 7, 1.0);
        assert_eq!(rate.left_s(at(18.0), 30), None);
        for k in 1..=4 {
            rate.note(at(18.0 + 0.5 * f64::from(k)), 7 + u64::from(k as u32), 1.0);
        }
        assert!((rate.left_s(at(20.0), 30).unwrap() - 9.5).abs() < 1e-6);
    }

    #[test]
    fn a_long_run_keeps_few_samples() {
        let start = Instant::now();
        let mut rate = Rate::new(start);
        for k in 1..=2_000_000u64 {
            rate.note(start + Duration::from_millis(k), k, 1.0);
        }
        assert!(rate.samples.len() < 10_000, "{}", rate.samples.len());
        let now = start + Duration::from_millis(2_000_000);
        assert!((rate.left_s(now, 4_000_000).unwrap() - 2000.0).abs() < 2.0);
    }
}
