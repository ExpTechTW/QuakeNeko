//! Evenly sampled waveform segments and a gap-aware per-stream buffer.

use crate::{Epoch, Nslc, Samples};
use serde::{Deserialize, Serialize};

/// One contiguous, evenly sampled segment. `data[i]` is at `start + i / rate`.
/// Samples may be `NaN` where a caller filled a gap (see [`TraceBuffer::contiguous`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trace {
    pub nslc: Nslc,
    pub start: Epoch,
    /// Samples per second.
    pub rate: f64,
    /// Shared with the trace's clones and long slices ([`Samples`]).
    pub data: Samples,
}

/// Whether two sample rates are the same but for rounding (one part in 10⁶).
pub fn same_rate(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6 * a.abs().max(b.abs())
}

/// Adjacent segments whose seam is under this many sample intervals form one
/// continuous series ([`seam_is_clock_tear`], [`Trace::joins_across_tear`]):
/// for processing (filters, FFT windows, column envelopes, the picker's input)
/// and for what counts as missing data ([`TraceBuffer::gaps`], the coverage
/// the app shows).
///
/// [`TraceBuffer`] starts a new segment when a packet's own start time is more
/// than half a sample off the segment's count-based end. A digitiser whose
/// clock is a few tens of ppm off steps its timestamps by about 1 ms every few
/// tens of seconds, so a long stream splits every few minutes with seams of
/// about half a sample: a clock tear, not missing data. Real-time processors
/// treat such tears as continuous. SeisComP's `WaveformProcessor` keeps its
/// filter running across gaps under its gap threshold (at least two sample
/// intervals), and libmseed joins records within half a sample of the previous
/// record's own end. One sample interval still tells a tear from a missing
/// sample. The buffer keeps every piece with its own start time, so no timing
/// error builds up there.
pub const STITCH_TOLERANCE_SAMPLES: f64 = 1.0;

/// A seam within this many samples of [`STITCH_TOLERANCE_SAMPLES`] counts as
/// reaching it. At present-day epochs a timestamp is only good to about
/// 0.2 µs, and miniSEED 2 stamps records to 100 µs, so a record that follows
/// exactly one missing sample can come out a few hundred-thousandths to a few
/// thousandths of a sample short of one interval; it is still a gap.
const SEAM_ROUNDING_SAMPLES: f64 = 0.01;

/// Whether a seam of `seam_samples` sample intervals (the next piece's start
/// minus the previous piece's exclusive end, times the rate; negative when
/// early) is a clock tear, not missing data: under
/// [`STITCH_TOLERANCE_SAMPLES`] either way. One sample interval or more is a
/// gap, also when timestamp rounding leaves it a hair short.
pub fn seam_is_clock_tear(seam_samples: f64) -> bool {
    seam_samples.abs() < STITCH_TOLERANCE_SAMPLES - SEAM_ROUNDING_SAMPLES
}

impl Trace {
    pub fn new(nslc: Nslc, start: Epoch, rate: f64, data: Vec<f32>) -> Self {
        Self {
            nslc,
            start,
            rate,
            data: data.into(),
        }
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Sample interval in seconds.
    pub fn delta(&self) -> f64 {
        1.0 / self.rate
    }

    /// Time of the last sample (equals `start` for a one-sample trace).
    pub fn end(&self) -> Epoch {
        self.start + (self.data.len().max(1) - 1) as f64 / self.rate
    }

    /// Time one sample past the last: where a contiguous next segment starts.
    pub fn end_exclusive(&self) -> Epoch {
        self.start + self.data.len() as f64 / self.rate
    }

    pub fn duration(&self) -> f64 {
        self.data.len() as f64 / self.rate
    }

    pub fn time_at(&self, i: usize) -> Epoch {
        self.start + i as f64 / self.rate
    }

    /// Fractional sample index of time `t` (may be negative or ≥ len).
    pub fn index_at(&self, t: Epoch) -> f64 {
        (t - self.start) * self.rate
    }

    /// The value at time `t` by linear interpolation; `None` outside the trace.
    pub fn value_at(&self, t: Epoch) -> Option<f32> {
        let x = self.index_at(t);
        if x < 0.0 || self.data.is_empty() || x > (self.data.len() - 1) as f64 {
            return None;
        }
        let i = x.floor() as usize;
        let f = (x - i as f64) as f32;
        let a = self.data.at(i);
        let b = if i + 1 < self.len() {
            self.data.at(i + 1)
        } else {
            a
        };
        Some(a + (b - a) * f)
    }

    /// The samples whose times fall in `[t0, t1]`, or `None` if there are none.
    pub fn slice(&self, t0: Epoch, t1: Epoch) -> Option<Trace> {
        if self.data.is_empty() || t1 < t0 {
            return None;
        }
        let eps = 1e-6;
        let i0 = self.index_at(t0) - eps;
        let i1 = self.index_at(t1) + eps;
        let a = i0.ceil().max(0.0) as usize;
        let b = (i1.floor() as i64).min(self.data.len() as i64 - 1);
        if b < a as i64 {
            return None;
        }
        let b = b as usize;
        Some(Trace {
            nslc: self.nslc.clone(),
            start: self.time_at(a),
            rate: self.rate,
            data: self.data.slice(a..b + 1),
        })
    }

    /// Whether `next` continues this trace with no gap or overlap, within half a sample.
    pub fn is_followed_by(&self, next: &Trace) -> bool {
        same_rate(self.rate, next.rate)
            && (next.start - self.end_exclusive()).abs() <= 0.5 / self.rate
    }

    /// Whether `next` continues this non-empty trace with no sample missing:
    /// same rate, and `next` starts less than [`STITCH_TOLERANCE_SAMPLES`]
    /// sample intervals from this trace's end, late or early
    /// ([`seam_is_clock_tear`]). A seam of one sample interval or more is
    /// missing data.
    pub fn joins_across_tear(&self, next: &Trace) -> bool {
        !self.is_empty()
            && same_rate(self.rate, next.rate)
            && seam_is_clock_tear((next.start - self.end_exclusive()) * self.rate)
    }

    /// Minimum and maximum of the finite samples, or `None` if there are none.
    pub fn min_max(&self) -> Option<(f32, f32)> {
        let mut out: Option<(f32, f32)> = None;
        self.data.pieces(0..self.len(), |x| {
            out = x.iter().filter(|v| v.is_finite()).fold(out, |out, &v| {
                let (lo, hi) = out.unwrap_or((v, v));
                Some((lo.min(v), hi.max(v)))
            });
        });
        out
    }

    /// The samples as `f64`.
    pub fn to_f64(&self) -> Vec<f64> {
        let mut out = Vec::with_capacity(self.len());
        self.data.pieces(0..self.len(), |x| {
            out.extend(x.iter().map(|&v| f64::from(v)));
        });
        out
    }
}

/// The maximal runs of finite samples of `x` (gaps are `NaN` or infinite),
/// as index ranges in order.
pub fn finite_runs(x: &[f32]) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < x.len() && !x[i].is_finite() {
            i += 1;
        }
        if i == x.len() {
            return None;
        }
        let start = i;
        while i < x.len() && x[i].is_finite() {
            i += 1;
        }
        Some(start..i)
    })
}

/// Missing samples between two segments of a [`TraceBuffer`]: data stops at
/// `from` (exclusive end of the earlier segment) and resumes at `to`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gap {
    pub from: Epoch,
    pub to: Epoch,
}

/// All data received for one stream: non-overlapping segments sorted by
/// start time, merged whenever contiguous. Incoming samples that fall where
/// the buffer already has data are dropped (SeedLink and FDSN may repeat
/// records), so inserting the same packet twice is harmless.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TraceBuffer {
    segments: Vec<Trace>,
    /// Keep this many seconds behind the newest sample (`None` = unlimited).
    /// Older data is dropped in batches, so the buffer may briefly hold up
    /// to [`TraceBuffer::trim_slack`] more.
    pub max_duration: Option<f64>,
    /// Incremented on every change, so views can cache derived data.
    version: u64,
}

impl TraceBuffer {
    pub fn new(max_duration: Option<f64>) -> Self {
        Self {
            segments: Vec::new(),
            max_duration,
            version: 0,
        }
    }

    pub fn segments(&self) -> &[Trace] {
        &self.segments
    }

    /// The segments, moved out of the buffer.
    pub fn into_segments(self) -> Vec<Trace> {
        self.segments
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// Time of the first sample held.
    pub fn start(&self) -> Option<Epoch> {
        self.segments.first().map(|s| s.start)
    }

    /// Exclusive end of the newest data held.
    pub fn end(&self) -> Option<Epoch> {
        self.segments
            .iter()
            .map(|s| s.end_exclusive())
            .reduce(f64::max)
    }

    /// Packs the segments' samples ([`Samples::pack`]).
    pub fn pack(&mut self) {
        for segment in &mut self.segments {
            segment.data.pack();
        }
    }

    /// Memory the segments take, bytes, and how much of it is room for
    /// samples not there yet ([`Samples::buffer_bytes`]).
    pub fn buffer_bytes(&self) -> (usize, usize) {
        self.segments
            .iter()
            .map(|s| s.data.buffer_bytes())
            .fold((0, 0), |(all, room), (a, r)| (all + a, room + r))
    }

    pub fn total_samples(&self) -> usize {
        self.segments.iter().map(|s| s.len()).sum()
    }

    /// The sample rate of the newest segment.
    pub fn rate(&self) -> Option<f64> {
        self.segments.last().map(|s| s.rate)
    }

    /// Inserts a segment, dropping any of its samples already covered, then
    /// merging contiguous segments and enforcing `max_duration`.
    pub fn insert(&mut self, tr: Trace) {
        let _ = self.insert_impl(tr, false);
    }

    /// First-arrival-wins insert: drops any samples already covered within half
    /// a sample and returns only the newly-accepted uncovered pieces (empty when
    /// the incoming trace was completely duplicate).
    pub fn insert_dedup(&mut self, tr: Trace) -> Vec<Trace> {
        self.insert_impl(tr, true)
    }

    /// [`Self::insert_dedup`]; the accepted pieces are copied out only when
    /// `accepted` (else the result is empty).
    fn insert_impl(&mut self, tr: Trace, accepted: bool) -> Vec<Trace> {
        if tr.is_empty() || !tr.rate.is_finite() || tr.rate <= 0.0 || !tr.start.is_finite() {
            return Vec::new();
        }
        // Fast path for the common streaming case: appending a contiguous
        // packet directly to the end of the newest segment without cloning or
        // rebuilding `self.segments`.
        if let Some(last) = self.segments.last_mut()
            && last.is_followed_by(&tr)
        {
            last.data.extend_from_slice(&tr.data);
            self.trim();
            self.version += 1;
            return if accepted { vec![tr] } else { Vec::new() };
        }
        // Fast path for redundant multi-source duplicates: incoming packet is
        // already fully covered by the newest contiguous segment -> O(1) drop.
        if let Some(last) = self.segments.last()
            && (tr.rate - last.rate).abs() <= 1e-6 * last.rate.max(1.0)
        {
            let half = 0.5 / last.rate;
            if tr.start >= last.start - half
                && tr.time_at(tr.len() - 1) < last.end_exclusive() - half
            {
                return Vec::new();
            }
        }
        let pieces = self.uncovered_pieces(tr);
        if pieces.is_empty() {
            return Vec::new();
        }
        let out = if accepted { pieces.clone() } else { Vec::new() };
        for p in pieces {
            let pos = self.segments.partition_point(|s| s.start < p.start);
            self.segments.insert(pos, p);
        }
        self.coalesce();
        self.trim();
        self.version += 1;
        out
    }

    /// Removes all data.
    pub fn clear(&mut self) {
        self.segments.clear();
        self.version += 1;
    }

    /// Splits `tr` into the runs of samples not within half a sample of
    /// existing data (`tr` itself when nothing overlaps it).
    fn uncovered_pieces(&self, tr: Trace) -> Vec<Trace> {
        let half = 0.5 / tr.rate;
        let t_end = tr.end_exclusive();
        // The covered span `[lo, hi)` of every overlapping segment, in order.
        let overlapping: Vec<(Epoch, Epoch)> = self
            .segments
            .iter()
            .filter(|s| s.start - half < t_end && s.end_exclusive() - half > tr.start)
            .map(|s| (s.start - 0.5 / s.rate, s.end_exclusive() - 0.5 / s.rate))
            .collect();
        if overlapping.is_empty() {
            return vec![tr];
        }
        let covered = |t: Epoch| overlapping.iter().any(|&(lo, hi)| t >= lo && t < hi);
        let mut out = Vec::new();
        let mut run: Option<usize> = None;
        for i in 0..=tr.len() {
            let keep = i < tr.len() && !covered(tr.time_at(i));
            match (keep, run) {
                (true, None) => run = Some(i),
                (false, Some(a)) => {
                    out.push(Trace {
                        nslc: tr.nslc.clone(),
                        start: tr.time_at(a),
                        rate: tr.rate,
                        data: tr.data.slice(a..i),
                    });
                    run = None;
                }
                _ => {}
            }
        }
        out
    }

    /// Merges every segment into the one before it when it continues it, in
    /// place (only the segments after the first merge move).
    fn coalesce(&mut self) {
        self.segments.dedup_by(|next, last| {
            if last.is_followed_by(next) {
                last.data.extend_from_slice(&next.data);
                true
            } else {
                false
            }
        });
    }

    /// How far past `max_duration` the buffer may grow before it is cut
    /// back: 5 % of the retention, at most 10 minutes. Cutting in batches
    /// keeps real-time appends amortised O(1) — trimming on every packet
    /// would shift the whole sample vector each time.
    pub fn trim_slack(&self) -> f64 {
        self.max_duration.map_or(0.0, |m| (0.05 * m).min(600.0))
    }

    fn trim(&mut self) {
        let (Some(max), Some(end), Some(start)) = (self.max_duration, self.end(), self.start())
        else {
            return;
        };
        if end - start <= max + self.trim_slack() {
            return;
        }
        let cutoff = end - max;
        self.segments.retain(|s| s.end_exclusive() > cutoff);
        if let Some(first) = self.segments.first_mut()
            && first.start < cutoff
        {
            let drop = ((cutoff - first.start) * first.rate).ceil() as usize;
            let drop = drop.min(first.data.len());
            first.data.drop_front(drop);
            first.start += drop as f64 / first.rate;
        }
        self.segments.retain(|s| !s.is_empty());
    }

    /// The seams between consecutive segments where samples are missing: one
    /// sample interval or more, or a change of sample rate. A clock tear
    /// ([`Trace::joins_across_tear`]) is not a gap, although the segments stay
    /// apart there so each keeps its own timestamps.
    pub fn gaps(&self) -> Vec<Gap> {
        self.segments
            .windows(2)
            .filter(|w| !w[0].joins_across_tear(&w[1]))
            .map(|w| Gap {
                from: w[0].end_exclusive(),
                to: w[1].start,
            })
            .collect()
    }

    /// The parts of every segment within `[t0, t1]`.
    pub fn extract(&self, t0: Epoch, t1: Epoch) -> Vec<Trace> {
        self.segments
            .iter()
            .filter_map(|s| s.slice(t0, t1))
            .collect()
    }

    /// One trace over `[t0, t1]` on the sample grid of the first segment
    /// that overlaps it, with `NaN` wherever samples are missing. Segments at
    /// another sample rate are left out. `None` if nothing overlaps.
    ///
    /// A part that continues the previous one across a clock tear
    /// ([`Trace::joins_across_tear`]) goes right after that part's last
    /// sample: no `NaN` at the seam, no sample lost or doubled. A part after a
    /// gap goes at its own time rounded to the grid, with at least one `NaN`
    /// before it. Each sample is therefore off its own timestamp by the tears
    /// joined since the window start or the last gap: less than one sample
    /// across one tear, adding up along a chain of tears (a clock 28 ppm slow
    /// drifts 0.1 s an hour). The trace runs to `t1` on the last part's own
    /// timeline and always holds every sample of that part.
    pub fn contiguous(&self, t0: Epoch, t1: Epoch) -> Option<Trace> {
        let parts = self.extract(t0, t1);
        let first = parts.first()?;
        let rate = first.rate;
        // Extend the grid back to t0 so leading gaps are NaN too.
        let back = ((first.start - t0) * rate).floor().max(0.0);
        let start = first.start - back / rate;
        let grid_len = ((t1 - start) * rate + 1e-6).floor() as i64 + 1;
        // Each part's first index. `shift`: how far the last part sits from
        // its own time rounded to the grid (negative after late tears).
        let mut placed: Vec<(i64, &Trace)> = Vec::with_capacity(parts.len());
        let mut shift = 0;
        for p in parts.iter().filter(|p| same_rate(p.rate, rate)) {
            let own = ((p.start - start) * rate).round() as i64;
            let off = match placed.last() {
                Some(&(o, prev)) if prev.joins_across_tear(p) => o + prev.len() as i64,
                Some(&(o, prev)) => own.max(o + prev.len() as i64 + 1),
                None => own,
            };
            shift = off - own;
            placed.push((off, p));
        }
        let end = placed.last().map_or(0, |&(o, p)| o + p.len() as i64);
        let n = (grid_len + shift).max(end).max(1) as usize;
        let data = match placed[..] {
            // One part, all of it: its own samples.
            [(0, p)] if p.len() == n => p.data.clone(),
            _ => {
                let mut data = vec![f32::NAN; n];
                // Each part starts at or after the end of the one before it,
                // the first at `back`, and `n` reaches the last one's end.
                for (off, p) in placed {
                    let off = off as usize;
                    data[off..off + p.len()].copy_from_slice(&p.data.read(0..p.len()));
                }
                data.into()
            }
        };
        Some(Trace {
            nslc: first.nslc.clone(),
            start,
            rate,
            data,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_abs_diff_eq;

    fn tr(start: f64, rate: f64, data: &[f32]) -> Trace {
        Trace::new(
            Nslc::new("XX", "TEST", "", "HHZ"),
            start,
            rate,
            data.to_vec(),
        )
    }

    fn ramp(start: f64, rate: f64, n: usize, first: f32) -> Trace {
        tr(
            start,
            rate,
            &(0..n).map(|i| first + i as f32).collect::<Vec<_>>(),
        )
    }

    #[test]
    fn trace_timing() {
        let t = ramp(100.0, 10.0, 11, 0.0);
        assert_abs_diff_eq!(t.delta(), 0.1);
        assert_abs_diff_eq!(t.end(), 101.0);
        assert_abs_diff_eq!(t.end_exclusive(), 101.1);
        assert_abs_diff_eq!(t.duration(), 1.1);
        assert_abs_diff_eq!(t.time_at(5), 100.5);
        assert_abs_diff_eq!(t.index_at(100.25), 2.5);
        assert_abs_diff_eq!(tr(5.0, 1.0, &[1.0]).end(), 5.0);
    }

    #[test]
    fn value_at_interpolates_and_bounds() {
        let t = ramp(0.0, 2.0, 5, 10.0); // 10,11,12,13,14 at 0,0.5,..,2
        assert_eq!(t.value_at(0.25), Some(10.5));
        assert_eq!(t.value_at(2.0), Some(14.0));
        assert_eq!(t.value_at(-0.01), None);
        assert_eq!(t.value_at(2.01), None);
    }

    #[test]
    fn slice_is_inclusive_on_sample_times() {
        let t = ramp(0.0, 10.0, 100, 0.0);
        let s = t.slice(1.0, 2.0).unwrap();
        assert_abs_diff_eq!(s.start, 1.0);
        assert_eq!(s.len(), 11);
        assert_eq!(s.data[0], 10.0);
        let s = t.slice(1.05, 1.15).unwrap();
        assert_eq!(s.data, vec![11.0]);
        assert!(t.slice(1.01, 1.09).is_none());
        assert!(t.slice(20.0, 30.0).is_none());
        assert!(t.slice(2.0, 1.0).is_none());
        assert_eq!(t.slice(-5.0, 50.0).unwrap().len(), 100);
    }

    #[test]
    fn min_max_skips_nan() {
        let t = tr(0.0, 1.0, &[3.0, f32::NAN, -2.0, 5.0]);
        assert_eq!(t.min_max(), Some((-2.0, 5.0)));
        assert_eq!(tr(0.0, 1.0, &[f32::NAN]).min_max(), None);
    }

    #[test]
    fn contiguous_packets_merge() {
        let mut b = TraceBuffer::new(None);
        b.insert(ramp(0.0, 100.0, 100, 0.0));
        b.insert(ramp(1.0, 100.0, 100, 100.0));
        b.insert(ramp(2.0 + 0.004, 100.0, 50, 200.0)); // 0.4-sample jitter still merges
        assert_eq!(b.segments().len(), 1);
        assert_eq!(b.total_samples(), 250);
        assert_eq!(b.segments()[0].data[150], 150.0);
        assert!(b.gaps().is_empty());
    }

    #[test]
    fn gap_keeps_segments_apart() {
        let mut b = TraceBuffer::new(None);
        b.insert(ramp(0.0, 100.0, 100, 0.0));
        b.insert(ramp(1.5, 100.0, 100, 0.0));
        assert_eq!(b.segments().len(), 2);
        let g = b.gaps();
        assert_eq!(g.len(), 1);
        assert_abs_diff_eq!(g[0].from, 1.0);
        assert_abs_diff_eq!(g[0].to, 1.5);
    }

    #[test]
    fn out_of_order_insert_fills_gap() {
        let mut b = TraceBuffer::new(None);
        b.insert(ramp(0.0, 10.0, 10, 0.0));
        b.insert(ramp(2.0, 10.0, 10, 20.0));
        b.insert(ramp(1.0, 10.0, 10, 10.0));
        assert_eq!(b.segments().len(), 1);
        let d = &b.segments()[0].data;
        assert_eq!(d.len(), 30);
        assert!(d.iter().enumerate().all(|(i, &v)| v == i as f32));
    }

    #[test]
    fn duplicates_and_overlaps_are_dropped() {
        let mut b = TraceBuffer::new(None);
        b.insert(ramp(0.0, 10.0, 20, 0.0));
        let v = b.version();
        b.insert(ramp(0.0, 10.0, 20, 0.0)); // exact repeat: no change
        assert_eq!(b.version(), v);
        b.insert(ramp(1.5, 10.0, 10, 1000.0)); // overlaps 1.5..2.0, extends to 2.5
        assert_eq!(b.segments().len(), 1);
        let d = &b.segments()[0].data;
        assert_eq!(d.len(), 25);
        assert_eq!(d[19], 19.0, "existing sample kept");
        assert_eq!(d[20], 1005.0, "new tail appended");
    }

    #[test]
    fn insert_inside_gap_with_overlap_on_both_sides() {
        let mut b = TraceBuffer::new(None);
        b.insert(ramp(0.0, 1.0, 5, 0.0)); // 0..4
        b.insert(ramp(8.0, 1.0, 5, 8.0)); // 8..12
        b.insert(ramp(3.0, 1.0, 7, 100.0)); // 3..9 → only 5,6,7 are new
        assert_eq!(b.segments().len(), 1);
        let d = &b.segments()[0].data;
        assert_eq!(
            d,
            &vec![
                0.0, 1.0, 2.0, 3.0, 4.0, 102.0, 103.0, 104.0, 8.0, 9.0, 10.0, 11.0, 12.0
            ]
        );
    }

    #[test]
    fn rate_change_starts_new_segment() {
        let mut b = TraceBuffer::new(None);
        b.insert(ramp(0.0, 10.0, 10, 0.0));
        b.insert(ramp(1.0, 20.0, 10, 0.0));
        assert_eq!(b.segments().len(), 2);
        assert_eq!(b.rate(), Some(20.0));
    }

    #[test]
    fn max_duration_trims_oldest() {
        let mut b = TraceBuffer::new(Some(10.0));
        b.insert(ramp(0.0, 1.0, 5, 0.0));
        b.insert(ramp(6.0, 1.0, 10, 6.0)); // ends (exclusive) at 16 → keep t > 6
        assert_eq!(b.segments().len(), 1);
        assert_abs_diff_eq!(b.start().unwrap(), 6.0);
        b.insert(ramp(16.0, 1.0, 4, 16.0)); // end 20 → cutoff 10
        assert_abs_diff_eq!(b.start().unwrap(), 10.0);
        assert_eq!(b.segments()[0].data[0], 10.0);
        assert_abs_diff_eq!(b.end().unwrap(), 20.0);
    }

    #[test]
    fn trimming_is_batched_and_bounded() {
        // 1 Hz, keep 1000 s → slack 50 s. Stream 1 s packets for 3000 s.
        let mut b = TraceBuffer::new(Some(1000.0));
        assert_abs_diff_eq!(b.trim_slack(), 50.0);
        let mut trims = 0;
        let mut last_start = 0.0;
        for k in 0..3000 {
            b.insert(ramp(k as f64, 1.0, 1, k as f32));
            let (start, end) = (b.start().unwrap(), b.end().unwrap());
            assert!(end - start <= 1000.0 + 50.0 + 1e-9, "held {}", end - start);
            if end > 1050.0 {
                assert!(end - start >= 1000.0 - 1e-9, "held {}", end - start);
            }
            if start != last_start {
                trims += 1;
                last_start = start;
            }
        }
        // (3000 - 1000) s of excess, cut 50 s at a time.
        assert!((35..=41).contains(&trims), "trims {trims}");
        assert_eq!(b.segments().len(), 1);
        assert_eq!(b.segments()[0].data[0], b.start().unwrap() as f32);
    }

    #[test]
    fn slack_is_capped_at_ten_minutes() {
        assert_abs_diff_eq!(TraceBuffer::new(Some(86_400.0)).trim_slack(), 600.0);
        assert_abs_diff_eq!(TraceBuffer::new(None).trim_slack(), 0.0);
    }

    #[test]
    fn invalid_input_is_ignored() {
        let mut b = TraceBuffer::new(None);
        b.insert(tr(0.0, 0.0, &[1.0]));
        b.insert(tr(f64::NAN, 1.0, &[1.0]));
        b.insert(tr(0.0, 1.0, &[]));
        assert!(b.is_empty());
        assert_eq!(b.version(), 0);
    }

    #[test]
    fn extract_and_contiguous_fill_gaps_with_nan() {
        let mut b = TraceBuffer::new(None);
        b.insert(ramp(0.0, 1.0, 3, 0.0)); // 0,1,2
        b.insert(ramp(5.0, 1.0, 3, 5.0)); // 5,6,7
        assert_eq!(b.extract(1.0, 6.0).len(), 2);
        let c = b.contiguous(-2.0, 9.0).unwrap();
        assert_abs_diff_eq!(c.start, -2.0);
        assert_eq!(c.len(), 12);
        let shown: Vec<String> = c
            .data
            .iter()
            .map(|v| {
                if v.is_nan() {
                    "-".into()
                } else {
                    format!("{v}")
                }
            })
            .collect();
        assert_eq!(shown.join(","), "-,-,0,1,2,-,-,5,6,7,-,-");
        assert!(b.contiguous(20.0, 30.0).is_none());
    }

    #[test]
    fn a_tear_joins_and_a_missing_sample_does_not() {
        let a = ramp(0.0, 50.0, 100, 0.0); // ends (exclusive) at 2.0
        let next = |start: f64| ramp(start, 50.0, 10, 100.0);
        assert!(a.joins_across_tear(&next(2.0)), "contiguous");
        assert!(a.joins_across_tear(&next(2.011)), "late tear, 0.55 sample");
        assert!(a.joins_across_tear(&next(1.989)), "early tear, 0.55 sample");
        assert!(!a.joins_across_tear(&next(2.02)), "one missing sample");
        assert!(
            !a.joins_across_tear(&next(2.0199)),
            "one, stamped 0.1 ms early"
        );
        assert!(a.joins_across_tear(&next(2.0195)), "a 0.975-sample tear");
        assert!(!a.joins_across_tear(&next(1.98)), "one sample of overlap");
        assert!(
            !a.joins_across_tear(&ramp(2.0, 100.0, 10, 0.0)),
            "other rate"
        );
        assert!(!tr(2.0, 50.0, &[]).joins_across_tear(&next(2.0)), "empty");
        assert!(!a.joins_across_tear(&next(f64::NAN)));
        assert!(seam_is_clock_tear(0.0) && seam_is_clock_tear(-0.5));
        assert!(!seam_is_clock_tear(1.0) && !seam_is_clock_tear(f64::NAN));
    }

    /// At present-day epochs one missing sample is a gap and a tear is not,
    /// whichever way the timestamps round.
    #[test]
    fn the_one_sample_boundary_survives_epoch_rounding() {
        for rate in [20.0, 50.0, 100.0, 200.0, 1000.0] {
            for k in 0..2_000 {
                let t0 = 1_765_000_000.0 + k as f64 * 0.137;
                let a = ramp(t0, rate, 123, 0.0);
                let at = |samples: f64| ramp(t0 + (123.0 + samples) / rate, rate, 5, 0.0);
                assert!(!a.joins_across_tear(&at(1.0)), "{rate} Hz, {t0}");
                assert!(a.joins_across_tear(&at(0.55)), "{rate} Hz, {t0}");
                assert!(a.joins_across_tear(&at(-0.55)), "{rate} Hz, {t0}");
            }
        }
    }

    /// 50 Hz: 100 samples (0..100) from 0 s, then 100 more (100..200) whose
    /// first sample is stamped `extra` seconds after the count-based end.
    fn torn(extra: f64) -> TraceBuffer {
        let mut b = TraceBuffer::new(None);
        b.insert(ramp(0.0, 50.0, 100, 0.0));
        b.insert(ramp(2.0 + extra, 50.0, 100, 100.0));
        b
    }

    #[test]
    fn a_late_tear_is_not_a_gap_and_leaves_no_nan() {
        let b = torn(0.011); // +0.55 sample
        assert_eq!(b.segments().len(), 2, "the buffer keeps the pieces apart");
        assert!(b.gaps().is_empty());
        let c = b.contiguous(0.0, 4.0).unwrap();
        assert_abs_diff_eq!(c.start, 0.0);
        assert_eq!(c.len(), 200, "no NaN at the seam, none at the end");
        assert!(c.data.iter().enumerate().all(|(i, &v)| v == i as f32));
        // The second piece sits 11 ms before its own timestamps.
        assert_abs_diff_eq!(c.time_at(100), 2.0);
        // Past the data, the grid runs on the second piece's own timeline.
        let c = b.contiguous(0.0, 5.0).unwrap();
        assert_eq!(c.len(), 250);
        assert!(c.data[..200].iter().all(|v| v.is_finite()));
        assert!(c.data[200..].iter().all(|v| v.is_nan()));
        // Up to the last sample's own time: that sample is kept.
        let last = b.segments()[1].end();
        assert_eq!(b.contiguous(0.0, last).unwrap().data.last(), Some(&199.0));
        // A window that starts inside the second piece is on its own grid.
        let c = b.contiguous(3.0, 4.0).unwrap();
        assert_abs_diff_eq!(c.start, 2.011 + 50.0 * 0.02, epsilon = 1e-9);
        assert_eq!(c.data[0], 150.0);
    }

    #[test]
    fn an_early_tear_loses_no_sample() {
        // −9 ms (−0.45 sample) is within half a sample: the buffer joins it.
        let b = torn(-0.009);
        assert!(b.gaps().is_empty());
        let c = b.contiguous(0.0, b.segments()[0].end()).unwrap();
        assert_eq!(c.len(), 200);
        assert!(c.data.iter().enumerate().all(|(i, &v)| v == i as f32));
    }

    #[test]
    fn a_missing_sample_is_a_gap_and_one_nan() {
        // Exactly one sample late, and one sample plus a 1 ms tear.
        for extra in [0.02, 0.021] {
            let b = torn(extra);
            let g = b.gaps();
            assert_eq!(g.len(), 1, "{extra}");
            assert_abs_diff_eq!(g[0].from, 2.0);
            assert_abs_diff_eq!(g[0].to, 2.0 + extra);
            let c = b.contiguous(0.0, b.segments()[1].end()).unwrap();
            assert_eq!(c.len(), 201, "{extra}");
            assert!(c.data[100].is_nan(), "{extra}");
            assert!(
                c.data[..100]
                    .iter()
                    .enumerate()
                    .all(|(i, &v)| v == i as f32)
            );
            assert!(c.data[101..].iter().zip(100..).all(|(&v, i)| v == i as f32));
        }
    }

    /// One hour of ET.TNN1.00.SHZ as seedlink.exptech.dev serves it: 50 Hz
    /// records of 10 to 20 samples, stamped 1 ms later every 36 s (the
    /// digitiser's clock runs 28 ppm slow and the server corrects it).
    #[test]
    fn an_hour_of_clock_tears_has_no_gap_and_no_nan() {
        let (t0, rate) = (1_765_000_000.0, 50.0);
        let mut b = TraceBuffer::new(None);
        let (mut i, mut k) = (0usize, 0usize);
        while i < 3_600 * 50 {
            let n = 10 + k % 11;
            let late = 0.001 * (i / (36 * 50)) as f64;
            b.insert(ramp(t0 + i as f64 / rate + late, rate, n, i as f32));
            (i, k) = (i + n, k + 1);
        }
        let segs = b.segments();
        assert!((8..=11).contains(&segs.len()), "{} segments", segs.len());
        let seams: Vec<f64> = segs
            .windows(2)
            .map(|w| (w[1].start - w[0].end_exclusive()) * rate)
            .collect();
        assert!(seams.iter().all(|&s| s > 0.45 && s < 0.6), "{seams:?}");
        assert!(b.gaps().is_empty());

        // Half a sample past the last one: at this epoch a window that ends on
        // a sample's own time may miss it by float rounding.
        let last = segs[segs.len() - 1].end();
        let c = b.contiguous(t0, last + 0.5 / rate).unwrap();
        assert_eq!(c.len(), i);
        assert!(c.data.iter().enumerate().all(|(j, &v)| v == j as f32));
        // The last sample sits the summed tears (about 0.1 s) before its own time.
        let drift: f64 = seams.iter().sum::<f64>() / rate;
        assert_abs_diff_eq!(last - c.end(), drift, epsilon = 1e-6);
        assert!((0.08..0.11).contains(&drift), "{drift}");
    }

    #[test]
    fn clear_bumps_version() {
        let mut b = TraceBuffer::new(None);
        b.insert(ramp(0.0, 1.0, 3, 0.0));
        let v = b.version();
        b.clear();
        assert!(b.is_empty());
        assert!(b.version() > v);
        assert_eq!(b.start(), None);
        assert_eq!(b.end(), None);
    }

    #[test]
    fn insert_dedup_keeps_first_arrival_and_returns_only_uncovered_pieces() {
        let mut b = TraceBuffer::new(None);
        // Faster source arrives first for [0..4) with values 10.0.
        let a = b.insert_dedup(tr(0.0, 1.0, &[10.0, 10.0, 10.0, 10.0]));
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].data, vec![10.0, 10.0, 10.0, 10.0]);
        let v1 = b.version();

        // Slower redundant source delivers exact duplicate [0..4) with different values -> O(1) drop.
        let dup = b.insert_dedup(tr(0.0, 1.0, &[99.0, 99.0, 99.0, 99.0]));
        assert!(dup.is_empty());
        assert_eq!(b.version(), v1, "duplicate must not bump buffer version");

        // Backup source delivers overlapping [2..6): [2..4) dropped, [4..6) accepted seamlessly.
        let failover = b.insert_dedup(tr(2.0, 1.0, &[88.0, 88.0, 20.0, 20.0]));
        assert_eq!(failover.len(), 1);
        assert_abs_diff_eq!(failover[0].start, 4.0);
        assert_eq!(failover[0].data, vec![20.0, 20.0]);
        assert_eq!(
            b.segments()[0].data,
            vec![10.0, 10.0, 10.0, 10.0, 20.0, 20.0]
        );
    }

    /// Verbatim copy of the `TraceBuffer` insert path (`insert_dedup`,
    /// `uncovered_pieces`, `coalesce`, `trim`) before the slow path stopped
    /// copying the incoming trace twice and rebuilding the segment list.
    #[derive(Clone)]
    struct OldBuffer {
        segments: Vec<Trace>,
        max_duration: Option<f64>,
        version: u64,
    }

    impl OldBuffer {
        fn end(&self) -> Option<Epoch> {
            self.segments
                .iter()
                .map(|s| s.end_exclusive())
                .reduce(f64::max)
        }

        fn start(&self) -> Option<Epoch> {
            self.segments.first().map(|s| s.start)
        }

        fn insert_dedup(&mut self, tr: Trace) -> Vec<Trace> {
            if tr.is_empty() || !tr.rate.is_finite() || tr.rate <= 0.0 || !tr.start.is_finite() {
                return Vec::new();
            }
            if let Some(last) = self.segments.last_mut()
                && last.is_followed_by(&tr)
            {
                last.data.extend_from_slice(&tr.data);
                self.trim();
                self.version += 1;
                return vec![tr];
            }
            if let Some(last) = self.segments.last()
                && (tr.rate - last.rate).abs() <= 1e-6 * last.rate.max(1.0)
            {
                let half = 0.5 / last.rate;
                if tr.start >= last.start - half
                    && tr.time_at(tr.len() - 1) < last.end_exclusive() - half
                {
                    return Vec::new();
                }
            }
            let pieces = self.uncovered_pieces(&tr);
            if pieces.is_empty() {
                return Vec::new();
            }
            let accepted = pieces.clone();
            for p in pieces {
                let pos = self.segments.partition_point(|s| s.start < p.start);
                self.segments.insert(pos, p);
            }
            self.coalesce();
            self.trim();
            self.version += 1;
            accepted
        }

        fn uncovered_pieces(&self, tr: &Trace) -> Vec<Trace> {
            let half = 0.5 / tr.rate;
            let t_end = tr.end_exclusive();
            let overlapping: Vec<&Trace> = self
                .segments
                .iter()
                .filter(|s| s.start - half < t_end && s.end_exclusive() - half > tr.start)
                .collect();
            if overlapping.is_empty() {
                return vec![tr.clone()];
            }
            let covered = |t: Epoch| {
                overlapping
                    .iter()
                    .any(|s| t >= s.start - 0.5 / s.rate && t < s.end_exclusive() - 0.5 / s.rate)
            };
            let mut out = Vec::new();
            let mut run: Option<usize> = None;
            for i in 0..=tr.len() {
                let keep = i < tr.len() && !covered(tr.time_at(i));
                match (keep, run) {
                    (true, None) => run = Some(i),
                    (false, Some(a)) => {
                        out.push(Trace {
                            nslc: tr.nslc.clone(),
                            start: tr.time_at(a),
                            rate: tr.rate,
                            data: tr.data[a..i].to_vec().into(),
                        });
                        run = None;
                    }
                    _ => {}
                }
            }
            out
        }

        fn coalesce(&mut self) {
            let mut merged: Vec<Trace> = Vec::with_capacity(self.segments.len());
            for s in self.segments.drain(..) {
                if let Some(last) = merged.last_mut()
                    && last.is_followed_by(&s)
                {
                    last.data.extend_from_slice(&s.data);
                    continue;
                }
                merged.push(s);
            }
            self.segments = merged;
        }

        fn trim_slack(&self) -> f64 {
            self.max_duration.map_or(0.0, |m| (0.05 * m).min(600.0))
        }

        fn trim(&mut self) {
            let (Some(max), Some(end), Some(start)) = (self.max_duration, self.end(), self.start())
            else {
                return;
            };
            if end - start <= max + self.trim_slack() {
                return;
            }
            let cutoff = end - max;
            self.segments.retain(|s| s.end_exclusive() > cutoff);
            if let Some(first) = self.segments.first_mut()
                && first.start < cutoff
            {
                let drop = ((cutoff - first.start) * first.rate).ceil() as usize;
                let drop = drop.min(first.data.len());
                first.data.drop_front(drop);
                first.start += drop as f64 / first.rate;
            }
            self.segments.retain(|s| !s.is_empty());
        }
    }

    type TraceBits = (Nslc, u64, u64, Vec<u32>);

    fn trace_bits(v: &[Trace]) -> Vec<TraceBits> {
        v.iter()
            .map(|t| {
                let data = t.data.iter().map(|x| x.to_bits()).collect();
                (t.nslc.clone(), t.start.to_bits(), t.rate.to_bits(), data)
            })
            .collect()
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }

        fn unit(&mut self) -> f64 {
            (self.next() >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// Packets for one stream: hundreds of pieces of a timeline with gaps
    /// between them, in random order, plus duplicates, overlaps with
    /// sub-sample jitter, rate glitches, NaN samples and invalid packets.
    fn backfill_packets(rng: &mut Rng, t0: f64) -> Vec<Trace> {
        let rate = [100.0, 20.0, 1.0][rng.below(3)];
        let mut pieces = Vec::new();
        let mut i = 0usize;
        for _ in 0..300 {
            let n = 1 + rng.below(60);
            pieces.push((i, n));
            i += n + if rng.below(2) == 0 {
                0
            } else {
                1 + rng.below(20)
            };
        }
        let mut out: Vec<Trace> = Vec::new();
        for &(i0, n) in &pieces {
            let data = (0..n).map(|_| rng.below(1000) as f32).collect();
            out.push(tr(t0 + i0 as f64 / rate, rate, &[]).with(data));
        }
        for _ in 0..200 {
            let (i0, n) = pieces[rng.below(pieces.len())];
            let jitter = match rng.below(6) {
                0 => 0.0,
                1 => (rng.unit() - 0.5) * 0.9,
                2 => (rng.unit() - 0.5) * 1.6,
                3 => -(rng.below(30) as f64),
                4 => rng.below(30) as f64,
                _ => 0.5,
            };
            let r = match rng.below(20) {
                0 => rate * 2.0,
                1 => rate * (1.0 + 5e-7),
                _ => rate,
            };
            let m = 1 + rng.below(n + 40);
            let mut data: Vec<f32> = (0..m).map(|_| 5000.0 + rng.below(1000) as f32).collect();
            if rng.below(10) == 0 {
                data[rng.below(m)] = f32::NAN;
            }
            out.push(tr(t0 + (i0 as f64 + jitter) / r, r, &[]).with(data));
        }
        out.push(tr(t0, rate, &[]));
        out.push(tr(f64::NAN, rate, &[1.0]));
        out.push(tr(t0, 0.0, &[1.0]));
        for k in (1..out.len()).rev() {
            out.swap(k, rng.below(k + 1));
        }
        out
    }

    impl Trace {
        fn with(mut self, data: Vec<f32>) -> Self {
            self.data = data.into();
            self
        }
    }

    #[test]
    fn slow_path_matches_the_old_insert_path_bit_for_bit() {
        let mut rng = Rng(0x0123_4567_89ab_cdef);
        for case in 0..40 {
            let t0 = 1_712_102_289.123_456 + case as f64 * 0.37;
            let max = [None, Some(3.0), Some(40.0), Some(1000.0)][case % 4];
            let mut new = TraceBuffer::new(max);
            let mut old = OldBuffer {
                segments: Vec::new(),
                max_duration: max,
                version: 0,
            };
            for p in backfill_packets(&mut rng, t0) {
                let a = new.insert_dedup(p.clone());
                let b = old.insert_dedup(p);
                assert_eq!(trace_bits(&a), trace_bits(&b), "accepted, case {case}");
                assert_eq!(trace_bits(new.segments()), trace_bits(&old.segments));
                assert_eq!(new.version(), old.version);
            }
            assert!(
                old.segments.len() > 1 || max.is_some(),
                "case {case} has gaps"
            );
            assert_eq!(
                trace_bits(&new.clone().into_segments()),
                trace_bits(&old.segments)
            );
        }
    }

    #[test]
    fn insert_leaves_the_buffer_insert_dedup_leaves() {
        let mut rng = Rng(0x0fed_cba9_8765_4321);
        for case in 0..40 {
            let t0 = 1_712_102_289.123_456 + case as f64 * 0.37;
            let max = [None, Some(3.0), Some(40.0), Some(1000.0)][case % 4];
            let (mut plain, mut dedup) = (TraceBuffer::new(max), TraceBuffer::new(max));
            for p in backfill_packets(&mut rng, t0) {
                plain.insert(p.clone());
                let _ = dedup.insert_dedup(p);
                assert_eq!(trace_bits(plain.segments()), trace_bits(dedup.segments()));
                assert_eq!(plain.version(), dedup.version());
            }
        }
    }

    /// The runs a sample-by-sample scan finds.
    fn naive_runs(x: &[f32]) -> Vec<std::ops::Range<usize>> {
        let mut out: Vec<std::ops::Range<usize>> = Vec::new();
        for (i, v) in x.iter().enumerate() {
            if v.is_finite() {
                match out.last_mut() {
                    Some(r) if r.end == i => r.end = i + 1,
                    _ => out.push(i..i + 1),
                }
            }
        }
        out
    }

    #[test]
    fn finite_runs_are_the_maximal_finite_runs() {
        assert_eq!(finite_runs(&[]).count(), 0);
        assert_eq!(finite_runs(&[f32::NAN]).count(), 0);
        let x = [1.0, f32::NAN, 2.0, 3.0, f32::INFINITY, f32::NAN, 4.0];
        assert_eq!(finite_runs(&x).collect::<Vec<_>>(), vec![0..1, 2..4, 6..7]);
        let mut rng = Rng(0x5eed_5eed_5eed_5eed);
        for _ in 0..2_000 {
            let n = rng.below(40);
            let x: Vec<f32> = (0..n)
                .map(|_| match rng.below(5) {
                    0 => f32::NAN,
                    1 if rng.below(3) == 0 => f32::NEG_INFINITY,
                    _ => rng.below(100) as f32,
                })
                .collect();
            assert_eq!(finite_runs(&x).collect::<Vec<_>>(), naive_runs(&x), "{x:?}");
        }
    }

    /// Backfill into a buffer with 4 500 gaps: every insert takes the slow path.
    /// `cargo test --release -p qn-core --lib time_gappy -- --ignored --nocapture`
    #[test]
    #[ignore = "timing only"]
    fn time_gappy_backfill() {
        let rate = 100.0;
        let mut base = TraceBuffer::new(None);
        let mut old = OldBuffer {
            segments: Vec::new(),
            max_duration: None,
            version: 0,
        };
        for k in 0..4_500 {
            let p = tr(k as f64 * 2.0, rate, &[1.0; 100]);
            base.insert(p.clone());
            old.insert_dedup(p);
        }
        assert_eq!(base.segments().len(), 4_500);
        let fills: Vec<Trace> = (0..200)
            .map(|k| tr((k * 22 + 7) as f64 * 2.0 + 1.0, rate, &[2.0; 50]))
            .collect();
        let time = |f: &mut dyn FnMut()| {
            (0..5)
                .map(|_| {
                    let t = std::time::Instant::now();
                    f();
                    t.elapsed().as_secs_f64() / fills.len() as f64 * 1e6
                })
                .fold(f64::INFINITY, f64::min)
        };
        let o = time(&mut || {
            let mut b = old.clone();
            for p in &fills {
                std::hint::black_box(b.insert_dedup(p.clone()));
            }
        });
        let n = time(&mut || {
            let mut b = base.clone();
            for p in &fills {
                std::hint::black_box(b.insert_dedup(p.clone()));
            }
        });
        println!("gappy backfill (4 500 segments): old {o:.1} µs/insert, new {n:.1} µs/insert");
    }

    /// Where every sample of [`TraceBuffer::contiguous`] goes, sample by
    /// sample.
    fn contiguous_by_sample(b: &TraceBuffer, t0: Epoch, t1: Epoch) -> Option<Trace> {
        let parts = b.extract(t0, t1);
        let first = parts.first()?;
        let rate = first.rate;
        let back = ((first.start - t0) * rate).floor().max(0.0);
        let start = first.start - back / rate;
        let grid_len = ((t1 - start) * rate + 1e-6).floor() as i64 + 1;
        let (mut shift, mut end) = (0, 0);
        let mut prev: Option<&Trace> = None;
        let mut at: Vec<(i64, f32)> = Vec::new();
        for p in parts.iter().filter(|p| same_rate(p.rate, rate)) {
            let own = ((p.start - start) * rate).round() as i64;
            let off = match prev {
                Some(q) if q.joins_across_tear(p) => end,
                Some(_) => own.max(end + 1),
                None => own,
            };
            shift = off - own;
            end = off + p.len() as i64;
            at.extend((off..).zip(p.data.iter().copied()));
            prev = Some(p);
        }
        let n = (grid_len + shift).max(end).max(1) as usize;
        let mut data = vec![f32::NAN; n];
        for (i, v) in at {
            if i >= 0 && (i as usize) < n {
                data[i as usize] = v;
            }
        }
        Some(Trace {
            nslc: first.nslc.clone(),
            start,
            rate,
            data: data.into(),
        })
    }

    #[test]
    fn contiguous_places_every_sample_of_random_buffers() {
        let mut rng = Rng(0x5a5a_1234_9876_0f0f);
        let (mut cut, mut empty, mut torn) = (0, 0, 0);
        for case in 0..30 {
            let t0 = 1_712_102_289.123_456 + case as f64 * 0.37;
            let mut b = TraceBuffer::new(None);
            // A clock that is late by a fraction of a sample from time to
            // time leaves tears between packets.
            let mut late = 0.0;
            for mut p in backfill_packets(&mut rng, t0) {
                if case % 2 == 0 && p.rate > 0.0 {
                    late += [0.0, 0.0, 0.6, 0.9][rng.below(4)] / p.rate;
                    p.start += late % 3.0;
                }
                b.insert(p);
            }
            let segs = b.segments();
            torn += segs
                .windows(2)
                .filter(|w| w[0].joins_across_tear(&w[1]))
                .count();
            let (from, to) = (segs[0].start, segs[segs.len() - 1].end());
            for _ in 0..60 {
                let span = (to - from) * [0.01, 0.1, 1.2][rng.below(3)];
                let a = from - 0.1 * (to - from) + rng.unit() * 1.2 * (to - from);
                let e = a + rng.unit() * span;
                let got = b.contiguous(a, e);
                let want = contiguous_by_sample(&b, a, e);
                match &got {
                    Some(_) => cut += 1,
                    None => empty += 1,
                }
                assert_eq!(
                    trace_bits(got.as_slice()),
                    trace_bits(want.as_slice()),
                    "case {case}, {a}..{e}"
                );
            }
        }
        assert!(
            cut > 1000 && empty > 50 && torn > 20,
            "{cut} {empty} {torn}"
        );
    }
}
