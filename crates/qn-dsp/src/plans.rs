//! Transform plans every thread shares. A plan holds its twiddle factors,
//! more bytes than the record it transforms, so plans kept by each thread
//! would be there once a core.

use std::sync::{Arc, Mutex, PoisonError};

/// The plans kept of one kind are for at most this many samples together
/// (up to about 30 MB). Records of any length are transformed, so without a
/// limit every new length would stay for good.
const KEPT_SAMPLES: usize = 1 << 20;

/// The plans of one kind of transform, by its length.
pub(crate) struct Plans<T: ?Sized> {
    /// The ones used last are at the end.
    kept: Mutex<Vec<(usize, Arc<T>)>>,
}

impl<T: ?Sized> Plans<T> {
    pub const fn new() -> Self {
        Self {
            kept: Mutex::new(Vec::new()),
        }
    }

    /// The plan for `n` samples: a kept one, else what `make` makes. Threads
    /// do not wait for each other's plans; two may make the same one.
    pub fn get(&self, n: usize, make: impl FnOnce() -> Arc<T>) -> Arc<T> {
        let lock = || self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let find = |kept: &[(usize, Arc<T>)]| kept.iter().rposition(|(len, _)| *len == n);
        {
            let mut kept = lock();
            if let Some(at) = find(&kept) {
                kept[at..].rotate_left(1);
                return Arc::clone(&kept[kept.len() - 1].1);
            }
        }
        let plan = make();
        if n <= KEPT_SAMPLES {
            let mut kept = lock();
            if find(&kept).is_none() {
                kept.push((n, Arc::clone(&plan)));
                let mut samples: usize = kept.iter().map(|(len, _)| len).sum();
                let old = kept.iter().take_while(|(len, _)| {
                    let over = samples > KEPT_SAMPLES;
                    samples -= len;
                    over
                });
                let old = old.count();
                kept.drain(..old);
            }
        }
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn the_plans_used_last_are_kept_up_to_the_limit() {
        static PLANS: Plans<usize> = Plans::new();
        static MADE: AtomicUsize = AtomicUsize::new(0);
        /// Whether the plan for `n` had to be made.
        fn made(n: usize) -> bool {
            let before = MADE.load(Ordering::Relaxed);
            let plan = PLANS.get(n, || {
                MADE.fetch_add(1, Ordering::Relaxed);
                Arc::new(n)
            });
            assert_eq!(*plan, n);
            MADE.load(Ordering::Relaxed) > before
        }
        let (half, quarter) = (KEPT_SAMPLES / 2, KEPT_SAMPLES / 4);
        assert!(made(half) && made(quarter) && made(quarter - 1));
        assert!(!made(half) && !made(quarter) && !made(quarter - 1));
        // Over the limit: the one not used for longest makes room.
        assert!(!made(half));
        assert!(made(2));
        assert!(!made(half) && !made(quarter - 1) && !made(2));
        assert!(made(quarter), "it was the oldest");
        // One longer than the limit is made each time and moves none.
        assert!(made(KEPT_SAMPLES + 1) && made(KEPT_SAMPLES + 1));
        assert!(!made(quarter));
        // Every thread has the same ones.
        assert!(!std::thread::spawn(move || made(quarter)).join().unwrap());
    }

    /// A plan is made without the lock, so a slow one holds nobody up.
    #[test]
    fn a_plan_can_be_made_while_another_is() {
        static PLANS: Plans<usize> = Plans::new();
        let outer = PLANS.get(8, || {
            assert_eq!(*PLANS.get(4, || Arc::new(4)), 4);
            // The same length, made by another thread meanwhile.
            assert_eq!(*PLANS.get(8, || Arc::new(80)), 80);
            Arc::new(8)
        });
        assert_eq!(*outer, 8);
        assert_eq!(*PLANS.get(8, || unreachable!()), 80);
        assert_eq!(PLANS.kept.lock().unwrap().len(), 2);
    }
}
