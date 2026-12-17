//! The monitor's pick pool and per-instrument picking cursors.

use qn_core::{Epoch, Pick};

/// Every automatic pick of the last minutes, one per station, phase and
/// arrival: the same station and phase within `dedupe_s` count as one pick,
/// and the one with the higher probability is kept (a pick without a
/// probability ranks below any with one; on a tie the pick already in the
/// pool stays). Picks are kept in time order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickPool {
    dedupe_s: f64,
    picks: Vec<Pick>,
}

fn same_station(a: &Pick, b: &Pick) -> bool {
    a.nslc.net == b.nslc.net && a.nslc.sta == b.nslc.sta
}

fn probability(p: &Pick) -> f32 {
    p.probability.unwrap_or(f32::NEG_INFINITY)
}

impl PickPool {
    /// An empty pool merging picks within `dedupe_s` seconds.
    pub fn new(dedupe_s: f64) -> Self {
        Self {
            dedupe_s,
            picks: Vec::new(),
        }
    }

    /// The picks, by time.
    pub fn picks(&self) -> &[Pick] {
        &self.picks
    }

    /// Number of picks.
    pub fn len(&self) -> usize {
        self.picks.len()
    }

    /// Whether the pool is empty.
    pub fn is_empty(&self) -> bool {
        self.picks.is_empty()
    }

    fn insert_sorted(&mut self, p: Pick) {
        let at = self.picks.partition_point(|q| q.time <= p.time);
        self.picks.insert(at, p);
    }

    /// Merges `picks` into the pool and returns how many were new (not
    /// merged into a pick already there). A pick within `dedupe_s` of one or
    /// more picks of its station and phase is merged into the nearest: it
    /// replaces that pick when its probability is higher, else it is
    /// dropped. Picks at a non-finite time are ignored.
    pub fn merge(&mut self, picks: impl IntoIterator<Item = Pick>) -> usize {
        let mut added = 0;
        for p in picks {
            if !p.time.is_finite() {
                continue;
            }
            let lo = self
                .picks
                .partition_point(|q| q.time < p.time - self.dedupe_s);
            let mut nearest: Option<(usize, f64)> = None;
            for (i, q) in self.picks.iter().enumerate().skip(lo) {
                if q.time > p.time + self.dedupe_s {
                    break;
                }
                if q.phase == p.phase && same_station(q, &p) {
                    let d = (q.time - p.time).abs();
                    if nearest.is_none_or(|(_, b)| d < b) {
                        nearest = Some((i, d));
                    }
                }
            }
            match nearest {
                Some((i, _)) => {
                    if probability(&p) > probability(&self.picks[i]) {
                        self.picks.remove(i);
                        self.insert_sorted(p);
                    }
                }
                None => {
                    self.insert_sorted(p);
                    added += 1;
                }
            }
        }
        added
    }

    /// Drops the picks before `t` and returns how many were dropped.
    pub fn evict_before(&mut self, t: Epoch) -> usize {
        let n = self.picks.partition_point(|q| q.time < t);
        self.picks.drain(..n);
        n
    }

    /// The picks in `[t0, t1]`, by time.
    pub fn within(&self, t0: Epoch, t1: Epoch) -> &[Pick] {
        let lo = self.picks.partition_point(|q| q.time < t0);
        let n = self.picks[lo..].iter().take_while(|q| q.time <= t1).count();
        &self.picks[lo..lo + n]
    }
}

/// What one instrument's cursor says to pick this cycle.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Span {
    /// The cursor after this cycle: the end of the data picked so far, or
    /// the start of the segment while nothing of it has been picked.
    pub cursor: Epoch,
    /// The span to pick, `[from, to]`, or `None`.
    pub span: Option<(Epoch, Epoch)>,
}

/// The next span to pick on an instrument whose latest contiguous data are
/// `segment` (`[start, end]`, the components' common part), given its
/// cursor. A missing cursor, a cursor before the segment (a gap after it)
/// or after its end (time went backwards) restarts at the segment's start.
/// The span starts `lead_s` before the cursor (not before the segment) and
/// ends at the segment's end; it is `None` when there is no new data or the
/// span is shorter than `min_span_s` (the picker's window), in which case
/// the cursor stays where it is so that the data are picked once there are
/// enough of them. `tol` absorbs sub-sample jitter (about a sample).
#[cfg(test)]
pub(crate) fn next_span(
    cursor: Option<Epoch>,
    segment: (Epoch, Epoch),
    lead_s: f64,
    min_span_s: f64,
    tol: f64,
) -> Span {
    let (start, end) = segment;
    let c = match cursor {
        Some(c) if c >= start - tol && c <= end + tol => c.max(start),
        _ => start,
    };
    let from = (c - lead_s).max(start);
    if end - c <= tol && c > start || end - from < min_span_s - 1e-6 || end <= from {
        return Span {
            cursor: c,
            span: None,
        };
    }
    Span {
        cursor: end,
        span: Some((from, end)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{Nslc, Phase};

    fn pick(sta: &str, phase: Phase, t: f64, prob: f32) -> Pick {
        let mut p = Pick::manual(Nslc::new("TW", sta, "", "HHZ"), phase, t);
        p.probability = Some(prob);
        p
    }

    #[test]
    fn dedupe_keeps_the_higher_probability() {
        let mut pool = PickPool::new(0.5);
        assert!(pool.is_empty());
        assert_eq!(
            pool.merge([
                pick("A", Phase::P, 100.0, 0.6),
                pick("B", Phase::P, 100.2, 0.5)
            ]),
            2
        );
        // Same station and phase within 0.5 s, higher probability: replaces.
        assert_eq!(pool.merge([pick("A", Phase::P, 100.3, 0.9)]), 0);
        assert_eq!(pool.len(), 2);
        let a: Vec<_> = pool.picks().iter().filter(|p| p.nslc.sta == "A").collect();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].time, 100.3);
        assert_eq!(a[0].probability, Some(0.9));
        // Lower probability within 0.5 s: dropped, the pool is unchanged.
        assert_eq!(pool.merge([pick("A", Phase::P, 99.9, 0.7)]), 0);
        assert_eq!(pool.picks().iter().filter(|p| p.nslc.sta == "A").count(), 1);
        assert_eq!(pool.picks()[1].time, 100.3);
        // Another phase, another channel of the station, or 0.5 s away: new.
        let mut s = pick("A", Phase::S, 100.3, 0.4);
        s.nslc.cha = "HHN".into();
        assert_eq!(pool.merge([s, pick("A", Phase::P, 100.81, 0.2)]), 2);
        assert_eq!(pool.len(), 4);
        // Time order is kept.
        assert!(pool.picks().windows(2).all(|w| w[0].time <= w[1].time));
        // No probability ranks below any; a tie keeps the pick already there.
        let mut none = pick("B", Phase::P, 100.25, 0.0);
        none.probability = None;
        assert_eq!(pool.merge([none.clone()]), 0);
        assert_eq!(
            pool.picks()
                .iter()
                .find(|p| p.nslc.sta == "B")
                .unwrap()
                .probability,
            Some(0.5)
        );
        assert_eq!(pool.merge([pick("B", Phase::P, 100.4, 0.5)]), 0);
        assert_eq!(
            pool.picks()
                .iter()
                .find(|p| p.nslc.sta == "B")
                .unwrap()
                .time,
            100.2
        );
        // Non-finite times are ignored.
        assert_eq!(pool.merge([pick("C", Phase::P, f64::NAN, 0.9)]), 0);
        assert_eq!(pool.len(), 4);
    }

    #[test]
    fn merge_goes_to_the_nearest_pick() {
        let mut pool = PickPool::new(0.5);
        pool.merge([
            pick("A", Phase::P, 10.0, 0.3),
            pick("A", Phase::P, 10.6, 0.3),
        ]);
        assert_eq!(pool.len(), 2);
        // 10.4 is within 0.5 s of both; it merges into 10.6 (nearer).
        assert_eq!(pool.merge([pick("A", Phase::P, 10.4, 0.8)]), 0);
        let times: Vec<f64> = pool.picks().iter().map(|p| p.time).collect();
        assert_eq!(times, [10.0, 10.4]);
    }

    #[test]
    fn eviction_and_window() {
        let mut pool = PickPool::new(0.5);
        pool.merge((0..10).map(|k| pick("A", Phase::P, 100.0 + 10.0 * k as f64, 0.5)));
        assert_eq!(pool.len(), 10);
        assert_eq!(pool.evict_before(130.0), 3);
        assert_eq!(pool.picks()[0].time, 130.0);
        assert_eq!(pool.evict_before(100.0), 0);
        let w = pool.within(140.0, 160.0);
        let times: Vec<f64> = w.iter().map(|p| p.time).collect();
        assert_eq!(times, [140.0, 150.0, 160.0]);
        assert!(pool.within(161.0, 169.0).is_empty());
        assert_eq!(pool.evict_before(1e9), 7);
        assert!(pool.is_empty());
    }

    const TOL: f64 = 0.015;

    #[test]
    fn cursor_follows_the_data() {
        // A new instrument: everything it has, once there is a window of it.
        let s = next_span(None, (1000.0, 1015.0), 30.0, 30.0, TOL);
        assert_eq!(s.span, None);
        assert_eq!(s.cursor, 1000.0, "kept at the start until 30 s are there");
        let s = next_span(Some(s.cursor), (1000.0, 1040.0), 30.0, 30.0, TOL);
        assert_eq!(s.span, Some((1000.0, 1040.0)));
        assert_eq!(s.cursor, 1040.0);
        // Next cycle: from 30 s before the cursor to the new end.
        let s = next_span(Some(s.cursor), (1000.0, 1055.0), 30.0, 30.0, TOL);
        assert_eq!(s.span, Some((1010.0, 1055.0)));
        assert_eq!(s.cursor, 1055.0);
        // No new data: nothing to pick, the cursor stays.
        let n = next_span(Some(1055.0), (1000.0, 1055.0), 30.0, 30.0, TOL);
        assert_eq!(n.span, None);
        assert_eq!(n.cursor, 1055.0);
        // Within a sample of the cursor still counts as no new data.
        let n = next_span(Some(1055.0), (1000.0, 1055.01), 30.0, 30.0, TOL);
        assert_eq!(n.span, None);
        // The caller's cut may move the segment's start past cursor − lead.
        let s = next_span(Some(1055.0), (1040.0, 1070.0), 30.0, 30.0, TOL);
        assert_eq!(s.span, Some((1040.0, 1070.0)));
        // Without a minimum span, a short span is picked at once.
        let s = next_span(None, (1000.0, 1005.0), 30.0, 0.0, TOL);
        assert_eq!(s.span, Some((1000.0, 1005.0)));
    }

    #[test]
    fn cursor_resets_on_a_gap() {
        // Data stopped at 1055 and resumed at 1100: the cursor restarts at
        // the new data, which are picked once they span a window.
        let s = next_span(Some(1055.0), (1100.0, 1120.0), 30.0, 30.0, TOL);
        assert_eq!(s.span, None);
        assert_eq!(s.cursor, 1100.0);
        let s = next_span(Some(s.cursor), (1100.0, 1135.0), 30.0, 30.0, TOL);
        assert_eq!(s.span, Some((1100.0, 1135.0)));
        assert_eq!(s.cursor, 1135.0);
    }

    #[test]
    fn cursor_resets_when_time_goes_backwards() {
        // A replay restarted earlier: the data end before the cursor.
        let s = next_span(Some(5000.0), (1000.0, 1060.0), 30.0, 30.0, TOL);
        assert_eq!(s.span, Some((1000.0, 1060.0)));
        assert_eq!(s.cursor, 1060.0);
        let s = next_span(Some(5000.0), (1000.0, 1020.0), 30.0, 30.0, TOL);
        assert_eq!(s.span, None);
        assert_eq!(s.cursor, 1000.0);
    }
}
