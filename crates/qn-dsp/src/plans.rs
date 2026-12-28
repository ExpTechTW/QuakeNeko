//! Transform plans every thread shares. A plan holds its twiddle factors,
//! about as many bytes as the record it transforms, so one planner a thread
//! would keep them once a core.

use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};

/// The lengths that keep their plans add up to at most this many samples
/// (a few tens of MB). Records of any length are transformed, so without a
/// limit every new length would stay for good.
const KEPT_SAMPLES: usize = 1 << 22;

/// A planner of the process, started again once it holds more than
/// [`KEPT_SAMPLES`].
pub(crate) struct SharedPlanner<P> {
    new: fn() -> P,
    kept: Mutex<Kept<P>>,
}

struct Kept<P> {
    planner: Option<P>,
    lengths: BTreeSet<usize>,
    samples: usize,
}

impl<P> SharedPlanner<P> {
    pub const fn new(new: fn() -> P) -> Self {
        Self {
            new,
            kept: Mutex::new(Kept {
                planner: None,
                lengths: BTreeSet::new(),
                samples: 0,
            }),
        }
    }

    /// The plan `plan` asks the planner for, of a transform of `n` samples.
    pub fn plan<R>(&self, n: usize, plan: impl FnOnce(&mut P) -> R) -> R {
        let mut guard = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = &mut *guard;
        if !kept.lengths.contains(&n) {
            if kept.samples + n > KEPT_SAMPLES {
                (kept.planner, kept.samples) = (None, 0);
                kept.lengths.clear();
            }
            kept.lengths.insert(n);
            kept.samples += n;
        }
        plan(kept.planner.get_or_insert_with(self.new))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The planner counts its plans here: a fresh one starts at zero.
    #[test]
    fn plans_are_kept_up_to_the_limit() {
        static PLANNER: SharedPlanner<usize> = SharedPlanner::new(|| 0);
        let plan = |n| {
            PLANNER.plan(n, |made| {
                *made += 1;
                *made
            })
        };
        assert_eq!(plan(KEPT_SAMPLES / 2), 1);
        assert_eq!(plan(KEPT_SAMPLES / 4), 2);
        // A known length adds nothing, however often it is asked for.
        for made in 3..20 {
            assert_eq!(plan(KEPT_SAMPLES / 2), made);
        }
        assert_eq!(plan(KEPT_SAMPLES / 4 + 1), 1, "over the limit: anew");
        // One longer than the limit is planned too, alone.
        assert_eq!(plan(2 * KEPT_SAMPLES), 1);
        assert_eq!(plan(2 * KEPT_SAMPLES), 2);
        assert_eq!(plan(8), 1);
        // Every thread uses the same planner.
        let other = std::thread::spawn(move || plan(8)).join().unwrap();
        assert_eq!(other, 2);
    }
}
