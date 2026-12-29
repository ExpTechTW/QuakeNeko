//! Shares pieces of a grid among the threads in runs.
//!
//! A thread goes on with the piece next to its last one as long as it can, and so
//! keeps what it worked out for the rows between them. A thread that has nothing left
//! takes the second half of what the slowest one still has before it: processors with
//! fast and slow cores would else wait for the slow ones in every step.

use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;
use rayon::prelude::*;

/// Calls `work` once for every piece, on as many threads as there are `scratch`es.
/// The last argument tells whether the thread did the piece before this one just now.
pub fn in_runs<P: Send, S: Send>(
    pieces: impl IntoIterator<Item = P>,
    scratch: &mut [S],
    work: impl Fn(P, &mut S, bool) + Sync,
) {
    let pieces: Vec<Mutex<Option<P>>> = pieces.into_iter().map(|p| Mutex::new(Some(p))).collect();
    let (count, threads) = (pieces.len(), scratch.len());
    let runs: Vec<Run> = (0..threads)
        .map(|k| Run::new(count * k / threads, count * (k + 1) / threads))
        .collect();
    let each = |(me, scratch): (usize, &mut S)| {
        let mut last = None;
        while let Some(k) = runs[me].next().or_else(|| steal(&runs, me)) {
            let piece = pieces[k].lock().take();
            if let Some(piece) = piece {
                work(piece, scratch, last.is_some_and(|l: usize| l + 1 == k));
            }
            last = Some(k);
        }
    };
    if threads == 1 {
        scratch.iter_mut().enumerate().for_each(each);
    } else {
        let all = scratch.par_iter_mut().enumerate().with_max_len(1);
        all.for_each(each);
    }
}

/// Pieces that nobody has begun: the first one and the end, in one number.
struct Run(AtomicU64);

impl Run {
    fn new(from: usize, to: usize) -> Self {
        Self(AtomicU64::new(Self::pack(from, to)))
    }

    fn pack(from: usize, to: usize) -> u64 {
        (from as u64) << 32 | to as u64
    }

    fn get(&self) -> (usize, usize) {
        let v = self.0.load(Ordering::Relaxed);
        ((v >> 32) as usize, (v & 0xffff_ffff) as usize)
    }

    /// Leaves `keep` of the run it had and returns what it had.
    fn change(&self, keep: impl Fn(usize, usize) -> (usize, usize)) -> Option<(usize, usize)> {
        let mut old = self.get();
        while old.0 < old.1 {
            let new = keep(old.0, old.1);
            // Pieces are handed over by their locks, not by this number.
            match self.0.compare_exchange_weak(
                Self::pack(old.0, old.1),
                Self::pack(new.0, new.1),
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(old),
                Err(_) => old = self.get(),
            }
        }
        None
    }

    fn next(&self) -> Option<usize> {
        self.change(|from, to| (from + 1, to)).map(|(from, _)| from)
    }
}

/// Moves the second half of the longest run to that of thread `me`, which is empty,
/// and returns its first piece.
fn steal(runs: &[Run], me: usize) -> Option<usize> {
    let left = |r: &Run| {
        let (from, to) = r.get();
        to.saturating_sub(from)
    };
    loop {
        let longest = runs.iter().max_by_key(|r| left(r))?;
        if left(longest) == 0 {
            return None;
        }
        let middle = |from: usize, to: usize| from + (to - from) / 2;
        if let Some((from, to)) = longest.change(|from, to| (from, middle(from, to))) {
            let first = middle(from, to);
            runs[me]
                .0
                .store(Run::pack(first + 1, to), Ordering::Relaxed);
            return Some(first);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_piece_is_done_once_and_runs_go_on() {
        for (count, threads) in [(0, 3), (1, 4), (5, 8), (200, 1), (200, 7)] {
            let mut done = vec![0; count];
            let mut scratch = vec![(None, 0usize); threads];
            in_runs(
                done.iter_mut().enumerate(),
                &mut scratch,
                |(k, piece), (last, fresh), goes_on| {
                    *piece += 1;
                    // The first ones are slow: others take over what is behind them.
                    if k < 3 {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                    assert_eq!(goes_on, k > 0 && *last == Some(k - 1));
                    *fresh += usize::from(!goes_on);
                    *last = Some(k);
                },
            );
            assert!(done.iter().all(|&n| n == 1), "{done:?}");
            let fresh: usize = scratch.iter().map(|s| s.1).sum();
            assert!(fresh <= count.min(count / 4 + 2 * threads), "{fresh}");
        }
    }
}
