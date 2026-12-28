//! Min/max decimation pyramid per stream, column envelopes and line runs.
//!
//! A [`MinMaxPyramid`] mirrors the segments of one [`TraceBuffer`]. For every
//! segment it keeps levels of `(min, max, sum)` blocks — 32 samples per block
//! at level 0, ×4 per level above — about 0.5 bytes per sample, an eighth of
//! the raw `f32` data (≈ 4.3 MB for 24 h at 100 Hz). Raw samples are never copied: queries read
//! them from the buffer through a [`PyramidView`], which only exists while
//! the pyramid is in sync with that buffer.
//!
//! [`MinMaxPyramid::sync`] is incremental: appended samples, new segments and
//! front trimming (`max_duration`) only touch the affected blocks, so real-time
//! streaming costs O(packet) per update rather than a rebuild. Each sync
//! records which time ranges changed so an [`EnvelopeCache`] can recompute
//! just the stale columns.
//!
//! **Column rule.** Column `k` of a [`ColumnGrid`] covers `[origin + k·dt,
//! origin + (k+1)·dt)`; sample `i` of a segment belongs to it when its index
//! lies in [`ColumnGrid::sample_range`] (times compared with a 10⁻⁶-sample
//! tolerance). `first`, `last`, and `count` use only those samples. `lo` and
//! `hi` also include the immediately previous sample of the same segment when
//! it is finite and the column is non-empty, so neighbouring columns meet.
//! Across a real gap that sample is never taken from another segment; across
//! a clock-tear seam ([`qn_core::STITCH_TOLERANCE_SAMPLES`]) it is the previous
//! segment's last sample. Envelopes are exact — identical to a brute-force scan.

use qn_core::{Epoch, Samples, Trace, TraceBuffer, seam_is_clock_tear};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::memory::list_bytes;

/// Samples per block at level 0.
pub const BASE_BLOCK: usize = 32;
/// Blocks of level `l` per block of level `l + 1`.
pub const FANOUT: usize = 4;
/// Tolerance (in samples) when mapping a time to a sample index.
const IDX_EPS: f64 = 1e-6;
/// Maximum entries kept in the change log.
const LOG_CAP: usize = 256;
/// Upper bound on columns computed in one request (guards absurd inputs).
pub const MAX_COLUMNS: usize = 1 << 22;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------------------
// Public value types
// ---------------------------------------------------------------------------

/// The envelope of one pixel column. All fields are `NaN` (and `count` 0)
/// when the column holds no samples — a gap.
#[derive(Clone, Copy, Debug)]
pub struct Column {
    /// Smallest finite sample.
    pub lo: f32,
    /// Largest finite sample.
    pub hi: f32,
    /// First sample in the column (time order).
    pub first: f32,
    /// Last sample in the column.
    pub last: f32,
    /// Number of samples (saturating).
    pub count: u32,
}

impl Column {
    /// An empty column.
    pub const EMPTY: Column = Column {
        lo: f32::NAN,
        hi: f32::NAN,
        first: f32::NAN,
        last: f32::NAN,
        count: 0,
    };

    /// Whether the column has no finite samples.
    pub fn is_empty(&self) -> bool {
        self.count == 0 || self.lo.is_nan()
    }

    /// Exact equality treating NaN as equal to NaN.
    pub fn same(&self, o: &Column) -> bool {
        let eq = |a: f32, b: f32| a == b || (a.is_nan() && b.is_nan());
        eq(self.lo, o.lo)
            && eq(self.hi, o.hi)
            && eq(self.first, o.first)
            && eq(self.last, o.last)
            && self.count == o.count
    }

    fn absorb(&mut self, acc: &Acc, first: f32, last: f32, n: usize) {
        if n == 0 {
            return;
        }
        if self.count == 0 {
            self.first = first;
        }
        self.last = last;
        self.count = self.count.saturating_add(n.min(u32::MAX as usize) as u32);
        if acc.lo <= acc.hi {
            self.lo = if self.lo.is_nan() {
                acc.lo
            } else {
                self.lo.min(acc.lo)
            };
            self.hi = if self.hi.is_nan() {
                acc.hi
            } else {
                self.hi.max(acc.hi)
            };
        }
    }
}

impl Default for Column {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Statistics of the samples in a time range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RangeStats {
    pub min: f32,
    pub max: f32,
    /// Sum of the finite samples.
    pub sum: f64,
    /// Number of samples (including any non-finite ones).
    pub count: usize,
}

impl RangeStats {
    /// `sum / count` (0 for an empty range).
    pub fn mean(&self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            self.sum / self.count as f64
        }
    }
}

/// A grid of equal-width columns: column `k` covers `[origin + k·dt, origin + (k+1)·dt)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnGrid {
    pub origin: Epoch,
    /// Column width in seconds (> 0).
    pub dt: f64,
}

impl ColumnGrid {
    /// A grid anchored at epoch 0 (so columns stay put while the view pans).
    pub fn new(dt: f64) -> Self {
        Self { origin: 0.0, dt }
    }

    /// Whether `dt` is positive and both fields are finite.
    pub fn is_valid(&self) -> bool {
        self.dt > 0.0 && self.dt.is_finite() && self.origin.is_finite()
    }

    /// Start time of column `k`.
    pub fn start(&self, k: i64) -> Epoch {
        self.origin + k as f64 * self.dt
    }

    /// The column containing `t` (floor).
    pub fn column_of(&self, t: Epoch) -> i64 {
        ((t - self.origin) / self.dt).floor() as i64
    }

    /// Index range `[a, b)` of the samples of `seg` that fall in column `k`.
    pub fn sample_range(&self, seg: &Trace, k: i64) -> (usize, usize) {
        (
            first_index_at_or_after(seg, self.start(k)),
            first_index_at_or_after(seg, self.start(k + 1)),
        )
    }
}

/// The index of the first sample of `seg` at or after `t` (within 10⁻⁶
/// sample), clamped to `0..=len`.
pub fn first_index_at_or_after(seg: &Trace, t: Epoch) -> usize {
    let x = (t - seg.start) * seg.rate - IDX_EPS;
    if x.is_nan() {
        return 0;
    }
    x.ceil().clamp(0.0, seg.len() as f64) as usize
}

/// A run of consecutive samples for polyline drawing: borrowed from the
/// buffer, or unpacked from it.
#[derive(Clone, Debug, PartialEq)]
pub struct LineRun<'a> {
    /// Time of `data[0]`.
    pub start: Epoch,
    pub rate: f64,
    pub data: Cow<'a, [f32]>,
}

impl LineRun<'_> {
    /// Time of sample `i`.
    pub fn time_at(&self, i: usize) -> Epoch {
        self.start + i as f64 / self.rate
    }
}

/// The sample range `[a, b)` of `seg` covering `[t0, t1]`, extended by one
/// sample on either side when available.
fn run_bounds(seg: &Trace, t0: Epoch, t1: Epoch) -> (usize, usize) {
    let x0 = ((t0 - seg.start) * seg.rate + IDX_EPS).floor();
    let x1 = ((t1 - seg.start) * seg.rate - IDX_EPS).ceil();
    let a = x0.clamp(0.0, seg.len() as f64) as usize;
    let b = (x1 + 1.0).clamp(0.0, seg.len() as f64) as usize;
    (a, b)
}

/// The parts of `buf` covering `[t0, t1]`, each extended by one sample on
/// either side (when available) so lines reach the window edges.
pub fn line_runs(buf: &TraceBuffer, t0: Epoch, t1: Epoch) -> Vec<LineRun<'_>> {
    let mut out = Vec::new();
    if !(t0.is_finite() && t1.is_finite()) || t1 < t0 {
        return out;
    }
    for seg in buf.segments() {
        if seg.is_empty() {
            continue;
        }
        let (a, b) = run_bounds(seg, t0, t1);
        if a < b {
            out.push(LineRun {
                start: seg.time_at(a),
                rate: seg.rate,
                data: seg.data.read(a..b),
            });
        }
    }
    out
}

/// Consecutive [`LineRun`]s joined across clock-tear seams (see
/// [`qn_core::STITCH_TOLERANCE_SAMPLES`]). Processing treats the samples as one
/// continuous series, indexed `0..len()`; each sample keeps the time of its
/// own piece.
#[derive(Clone, Debug, PartialEq)]
pub struct StitchedRun<'a> {
    pub rate: f64,
    /// The joined pieces in time order, none empty.
    pub pieces: Vec<LineRun<'a>>,
    /// Index of each piece's first sample within the run.
    offsets: Vec<usize>,
    len: usize,
}

impl<'a> StitchedRun<'a> {
    fn new(first: LineRun<'a>) -> Self {
        Self {
            rate: first.rate,
            len: first.data.len(),
            offsets: vec![0],
            pieces: vec![first],
        }
    }

    fn push(&mut self, piece: LineRun<'a>) {
        self.offsets.push(self.len);
        self.len += piece.data.len();
        self.pieces.push(piece);
    }

    /// Whether `piece` continues this run: same rate, seam under the tolerance.
    fn continues_with(&self, piece: &LineRun<'_>) -> bool {
        same_rate(self.rate, piece.rate)
            && seam_is_clock_tear((piece.start - self.end_exclusive()) * self.rate)
    }

    /// Total samples.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Time of the first sample.
    pub fn start(&self) -> Epoch {
        self.pieces.first().map_or(f64::NAN, |p| p.start)
    }

    /// One sample interval after the last sample, on the last piece's grid.
    pub fn end_exclusive(&self) -> Epoch {
        self.pieces
            .last()
            .map_or(f64::NAN, |p| p.start + p.data.len() as f64 / p.rate)
    }

    /// `(piece, index within it)` of run sample `i < len()`.
    fn locate(&self, i: usize) -> (usize, usize) {
        let p = self.offsets.partition_point(|&o| o <= i).saturating_sub(1);
        (p, i - self.offsets[p])
    }

    /// Time of run sample `i`, from its own piece (the last piece's grid past
    /// the end).
    pub fn time_at(&self, i: usize) -> Epoch {
        let (Some(last), Some(&off)) = (self.pieces.last(), self.offsets.last()) else {
            return f64::NAN;
        };
        if i >= self.len {
            return last.start + (i - off) as f64 / last.rate;
        }
        let (p, j) = self.locate(i);
        let piece = &self.pieces[p];
        piece.start + j as f64 / piece.rate
    }

    /// All samples in order.
    pub fn values(&self) -> impl Iterator<Item = f32> + '_ {
        self.pieces.iter().flat_map(|p| p.data.iter().copied())
    }

    /// The run index nearest to `t`, rounded on the grid of the piece holding
    /// `t` (a piece holds times from half a sample before its first sample).
    /// `None` before the run or for a non-finite `t`; may be `len()` or more
    /// past the end.
    pub fn index_near(&self, t: Epoch) -> Option<usize> {
        if !t.is_finite() || self.pieces.is_empty() {
            return None;
        }
        let half = 0.5 / self.rate;
        let p = self.pieces.partition_point(|piece| piece.start - half <= t);
        let p = p.checked_sub(1)?;
        let local = ((t - self.pieces[p].start) * self.rate).round();
        if !(local >= 0.0 && local.is_finite()) {
            return None;
        }
        Some(self.offsets[p].saturating_add(local as usize))
    }

    /// Copies `out.len()` samples from run index `i0` as `f64`. `false` when
    /// that reaches past the end or a sample is not finite.
    pub fn copy_f64(&self, i0: usize, out: &mut [f64]) -> bool {
        let Some(i1) = i0.checked_add(out.len()) else {
            return false;
        };
        if i1 > self.len {
            return false;
        }
        if out.is_empty() {
            return true;
        }
        let (mut p, mut j) = self.locate(i0);
        let mut k = 0;
        while k < out.len() {
            let data = &self.pieces[p].data;
            let take = (data.len() - j).min(out.len() - k);
            for (dst, &v) in out[k..k + take].iter_mut().zip(&data[j..j + take]) {
                if !v.is_finite() {
                    return false;
                }
                *dst = f64::from(v);
            }
            k += take;
            p += 1;
            j = 0;
        }
        true
    }
}

/// [`line_runs`] joined into [`StitchedRun`]s across clock-tear seams. A run
/// continues only from a piece that reaches the end of its segment into a
/// piece that starts at the beginning of the next one.
pub fn stitched_runs(buf: &TraceBuffer, t0: Epoch, t1: Epoch) -> Vec<StitchedRun<'_>> {
    let mut out: Vec<StitchedRun<'_>> = Vec::new();
    if !(t0.is_finite() && t1.is_finite()) || t1 < t0 {
        return out;
    }
    let mut open = false;
    for seg in buf.segments() {
        if seg.is_empty() {
            continue;
        }
        let (a, b) = run_bounds(seg, t0, t1);
        if a >= b {
            open = false;
            continue;
        }
        let piece = LineRun {
            start: seg.time_at(a),
            rate: seg.rate,
            data: seg.data.read(a..b),
        };
        match out.last_mut() {
            Some(run) if open && a == 0 && run.continues_with(&piece) => run.push(piece),
            _ => out.push(StitchedRun::new(piece)),
        }
        open = b == seg.len();
    }
    out
}

/// The first sample of [`stitched_runs`].
pub(crate) fn first_sample(buf: &TraceBuffer, t0: Epoch, t1: Epoch) -> Option<f32> {
    buf.segments().iter().find_map(|seg| {
        let (a, b) = run_bounds(seg, t0, t1);
        (a < b).then(|| seg.data.at(a))
    })
}

fn same_rate(a: f64, b: f64) -> bool {
    a.is_finite() && b.is_finite() && (a - b).abs() <= 1e-6 * a.abs().max(1.0)
}

// ---------------------------------------------------------------------------
// Blocks and accumulation
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
struct Block {
    lo: f32,
    hi: f32,
    sum: f32,
}

impl Block {
    const EMPTY: Block = Block {
        lo: f32::INFINITY,
        hi: f32::NEG_INFINITY,
        sum: 0.0,
    };

    fn push(&mut self, v: f32) {
        if v.is_finite() {
            self.lo = self.lo.min(v);
            self.hi = self.hi.max(v);
            self.sum += v;
        }
    }

    fn merge(&mut self, o: &Block) {
        self.lo = self.lo.min(o.lo);
        self.hi = self.hi.max(o.hi);
        self.sum += o.sum;
    }
}

/// Query accumulator.
#[derive(Clone, Copy, Debug)]
struct Acc {
    lo: f32,
    hi: f32,
    sum: f64,
}

impl Acc {
    const EMPTY: Acc = Acc {
        lo: f32::INFINITY,
        hi: f32::NEG_INFINITY,
        sum: 0.0,
    };

    fn block(&mut self, b: &Block) {
        self.lo = self.lo.min(b.lo);
        self.hi = self.hi.max(b.hi);
        self.sum += b.sum as f64;
    }

    fn scan(&mut self, raw: &[f32]) {
        for &v in raw {
            if v.is_finite() {
                self.lo = self.lo.min(v);
                self.hi = self.hi.max(v);
                self.sum += v as f64;
            }
        }
    }
}

/// A segment's samples as the queries read them, by their index in it.
struct Raw<'a> {
    samples: &'a Samples,
    /// The samples from `from` on, read once for many small reads.
    open: Cow<'a, [f32]>,
    from: usize,
}

impl<'a> Raw<'a> {
    /// For `columns` queries that together cover `range`. Packed samples are
    /// unpacked for all of them at once unless the columns are so wide that
    /// their blocks tell nearly everything.
    fn new(samples: &'a Samples, range: Range<usize>, columns: i64) -> Self {
        const WIDE: usize = 256;
        let columns = usize::try_from(columns).unwrap_or(0);
        let range = if !samples.is_packed() {
            0..samples.len()
        } else if range.start < range.end && range.len() <= columns.saturating_mul(WIDE) {
            range
        } else {
            0..0
        };
        Raw {
            samples,
            from: range.start,
            open: samples.read(range),
        }
    }

    fn len(&self) -> usize {
        self.samples.len()
    }

    fn opened(&self, range: Range<usize>) -> Option<&[f32]> {
        let from = range.start.checked_sub(self.from)?;
        self.open.get(from..range.end.checked_sub(self.from)?)
    }

    fn pieces(&self, range: Range<usize>, mut each: impl FnMut(&[f32])) {
        match self.opened(range.clone()) {
            Some(samples) => each(samples),
            None => self.samples.pieces(range, each),
        }
    }

    fn at(&self, index: usize) -> f32 {
        match self.opened(index..index + 1) {
            Some(samples) => samples[0],
            None => self.samples.at(index),
        }
    }
}

#[derive(Clone, Debug)]
struct Level {
    /// Samples per block.
    bs: usize,
    /// Absolute block index of `blocks[0]`.
    first: usize,
    blocks: VecDeque<Block>,
}

impl Level {
    fn get(&self, b: usize) -> Option<&Block> {
        b.checked_sub(self.first).and_then(|i| self.blocks.get(i))
    }
}

/// The pyramid of one segment. Sample `i` of the buffer segment has the
/// absolute index `origin + i`; blocks are aligned to absolute indices so
/// front trimming never shifts them.
#[derive(Clone, Debug, Default)]
struct SegPyr {
    origin: usize,
    len: usize,
    levels: Vec<Level>,
}

fn level_bs(l: usize) -> usize {
    BASE_BLOCK.saturating_mul(FANOUT.saturating_pow(l as u32))
}

impl SegPyr {
    fn build(raw: &[f32]) -> Self {
        let mut p = SegPyr::default();
        p.extend(raw);
        p
    }

    fn end_abs(&self) -> usize {
        self.origin + self.len
    }

    /// Recomputes block `b` of level `l` from the level below (or `raw`).
    fn compute_block(&self, raw: &[f32], l: usize, b: usize) -> Block {
        let mut blk = Block::EMPTY;
        if l == 0 {
            let bs = level_bs(0);
            let a = (b * bs).max(self.origin) - self.origin;
            let e = ((b + 1) * bs)
                .min(self.end_abs())
                .saturating_sub(self.origin)
                .min(raw.len());
            for &v in raw.get(a..e).unwrap_or(&[]) {
                blk.push(v);
            }
        } else {
            let below = &self.levels[l - 1];
            for c in b * FANOUT..(b + 1) * FANOUT {
                if let Some(cb) = below.get(c) {
                    blk.merge(cb);
                }
            }
        }
        blk
    }

    /// Extends to `raw.len()` samples (the prefix must be unchanged).
    fn extend(&mut self, raw: &[f32]) {
        let old_len = self.len.min(raw.len());
        self.len = raw.len();
        if self.len == 0 {
            self.levels.clear();
            return;
        }
        let end = self.end_abs();
        let mut l = 0;
        loop {
            let bs = level_bs(l);
            if l > 0 && bs > self.len {
                break;
            }
            if self.levels.len() <= l {
                self.levels.push(Level {
                    bs,
                    first: self.origin / bs,
                    blocks: VecDeque::new(),
                });
            }
            let lv = &self.levels[l];
            let b_start = if lv.blocks.is_empty() {
                lv.first
            } else {
                (self.origin + old_len) / bs
            };
            let b_last = (end - 1) / bs;
            let keep = b_start.saturating_sub(lv.first).min(lv.blocks.len());
            self.levels[l].blocks.truncate(keep);
            let first = self.levels[l].first;
            for b in first + keep..=b_last {
                let blk = self.compute_block(raw, l, b);
                self.levels[l].blocks.push_back(blk);
            }
            l += 1;
        }
        self.levels.truncate(l.max(1));
    }

    /// Drops `d` samples from the front; `raw` is the segment data after the drop.
    fn trim_front(&mut self, d: usize, raw: &[f32]) {
        let d = d.min(self.len);
        self.origin += d;
        self.len -= d;
        for l in 0..self.levels.len() {
            let bs = self.levels[l].bs;
            let new_first = self.origin / bs;
            let lv = &mut self.levels[l];
            let drop = new_first.saturating_sub(lv.first).min(lv.blocks.len());
            lv.blocks.drain(..drop);
            lv.first = new_first;
            if !self.levels[l].blocks.is_empty() {
                // The first block may still hold trimmed samples: recompute it.
                let blk = self.compute_block(raw, l, new_first);
                self.levels[l].blocks[0] = blk;
            }
        }
        while self.levels.len() > 1 && self.levels.last().is_some_and(|lv| lv.bs > self.len) {
            self.levels.pop();
        }
    }

    /// Accumulates samples `[a, b)` (absolute indices within the segment):
    /// raw samples at the ragged ends, then bottom-up at most `FANOUT − 1`
    /// blocks per side and level — O(BASE + FANOUT·levels), no recursion.
    fn query_abs(&self, raw: &Raw<'_>, a: usize, b: usize, acc: &mut Acc) {
        let scan = |acc: &mut Acc, x: usize, y: usize| {
            let lo = x.saturating_sub(self.origin).min(raw.len());
            let hi = y.saturating_sub(self.origin).min(raw.len());
            if lo < hi {
                raw.pieces(lo..hi, |samples| acc.scan(samples));
            }
        };
        if a >= b {
            return;
        }
        let Some(l0) = self.levels.first() else {
            scan(acc, a, b);
            return;
        };
        let mut lo = a.div_ceil(l0.bs);
        let mut hi = b / l0.bs;
        if lo >= hi {
            scan(acc, a, b);
            return;
        }
        scan(acc, a, lo * l0.bs);
        scan(acc, hi * l0.bs, b);
        let block = |acc: &mut Acc, lv: &Level, k: usize| match lv.get(k) {
            Some(x) => acc.block(x),
            // Unreachable for in-range queries; stay exact anyway.
            None => scan(acc, k * lv.bs, (k + 1) * lv.bs),
        };
        let top = self.levels.len() - 1;
        for (l, lv) in self.levels.iter().enumerate() {
            if l == top {
                for k in lo..hi {
                    block(acc, lv, k);
                }
                break;
            }
            while lo < hi && !lo.is_multiple_of(FANOUT) {
                block(acc, lv, lo);
                lo += 1;
            }
            while lo < hi && !hi.is_multiple_of(FANOUT) {
                hi -= 1;
                block(acc, lv, hi);
            }
            if lo >= hi {
                break;
            }
            lo /= FANOUT;
            hi /= FANOUT;
        }
    }

    /// Accumulates buffer samples `[a, b)`.
    fn query(&self, raw: &Raw<'_>, a: usize, b: usize, acc: &mut Acc) {
        let b = b.min(self.len).min(raw.len());
        if a < b {
            self.query_abs(raw, self.origin + a, self.origin + b, acc);
        }
    }
}

// ---------------------------------------------------------------------------
// The pyramid
// ---------------------------------------------------------------------------

/// What a [`MinMaxPyramid::sync`] did.
#[derive(Clone, Debug, PartialEq)]
pub enum SyncOutcome {
    /// The buffer had not changed.
    Unchanged,
    /// Parts were updated incrementally; these time ranges changed.
    Updated { dirty: Vec<(Epoch, Epoch)> },
    /// Everything was rebuilt.
    Rebuilt,
}

/// Which time ranges changed since a given generation.
#[derive(Clone, Debug, PartialEq)]
pub enum Dirty {
    Clean,
    Ranges(Vec<(Epoch, Epoch)>),
    All,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SegMeta {
    start: Epoch,
    rate: f64,
    len: usize,
}

impl SegMeta {
    fn of(t: &Trace) -> Self {
        Self {
            start: t.start,
            rate: t.rate,
            len: t.len(),
        }
    }

    fn end_exclusive(&self) -> Epoch {
        self.start + self.len as f64 / self.rate
    }
}

/// The decimation pyramid of one [`TraceBuffer`]. See the module docs.
#[derive(Debug)]
pub struct MinMaxPyramid {
    id: u64,
    segs: Vec<SegPyr>,
    meta: Vec<SegMeta>,
    version: Option<u64>,
    generation: u64,
    log: VecDeque<LogEntry>,
}

/// One sync in the change log: everything that changed, and the subset
/// where samples were removed.
#[derive(Clone, Debug)]
struct LogEntry {
    generation: u64,
    dirty: Vec<(Epoch, Epoch)>,
    removed: Vec<(Epoch, Epoch)>,
}

impl Default for MinMaxPyramid {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for MinMaxPyramid {
    /// A clone gets a fresh identity so caches never confuse the two.
    fn clone(&self) -> Self {
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            segs: self.segs.clone(),
            meta: self.meta.clone(),
            version: self.version,
            generation: self.generation,
            log: self.log.clone(),
        }
    }
}

impl MinMaxPyramid {
    /// The bytes its blocks take.
    pub(crate) fn bytes(&self) -> usize {
        self.segs
            .iter()
            .flat_map(|seg| &seg.levels)
            .map(|level| level.blocks.capacity() * size_of::<Block>())
            .sum()
    }

    /// An empty pyramid (call [`MinMaxPyramid::sync`] before querying).
    pub fn new() -> Self {
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            segs: Vec::new(),
            meta: Vec::new(),
            version: None,
            generation: 0,
            log: VecDeque::new(),
        }
    }

    /// A pyramid built from `buf`.
    pub fn build(buf: &TraceBuffer) -> Self {
        let mut p = Self::new();
        p.sync(buf);
        p
    }

    /// Process-unique identity of this pyramid.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Incremented by every sync that changed something.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn in_sync(&self, buf: &TraceBuffer) -> bool {
        self.version == Some(buf.version())
            && self.meta.len() == buf.segments().len()
            && self
                .meta
                .iter()
                .zip(buf.segments())
                .all(|(m, s)| *m == SegMeta::of(s))
    }

    /// Brings the pyramid up to date with `buf`, reusing every block that is
    /// still valid. A pyramid must only ever be synced with one buffer
    /// (samples already held are assumed never to change, as `TraceBuffer`
    /// guarantees).
    pub fn sync(&mut self, buf: &TraceBuffer) -> SyncOutcome {
        if self.in_sync(buf) {
            return SyncOutcome::Unchanged;
        }
        let segs = buf.segments();
        let mut old: Vec<Option<SegPyr>> = std::mem::take(&mut self.segs)
            .into_iter()
            .map(Some)
            .collect();
        let old_meta = std::mem::take(&mut self.meta);
        let mut dirty: Vec<(Epoch, Epoch)> = Vec::new();
        let mut reused = 0usize;
        for s in segs {
            let m = find_match(&old_meta, s);
            let taken = m.and_then(|(j, d)| old[j].take().map(|p| (j, d, p)));
            let pyr = match taken {
                Some((j, d, mut p)) => {
                    reused += 1;
                    let o = old_meta[j];
                    let margin = 1.0 / o.rate;
                    if d > 0 {
                        p.trim_front(d, &s.data.read(0..s.len()));
                        dirty.push((o.start - margin, s.start + margin));
                    }
                    if s.len() > p.len {
                        dirty.push((o.end_exclusive() - 2.0 * margin, s.end_exclusive() + margin));
                        p.extend(&s.data.read(0..s.len()));
                    }
                    p
                }
                None => {
                    let margin = 1.0 / s.rate;
                    dirty.push((s.start - margin, s.end_exclusive() + margin));
                    SegPyr::build(&s.data.read(0..s.len()))
                }
            };
            self.segs.push(pyr);
            self.meta.push(SegMeta::of(s));
        }
        for (j, o) in old.iter().enumerate() {
            if o.is_some() {
                let m = old_meta[j];
                let margin = 1.0 / m.rate;
                dirty.push((m.start - margin, m.end_exclusive() + margin));
            }
        }
        let removed = removed_coverage(&old_meta, &self.meta);
        self.version = Some(buf.version());
        self.generation += 1;
        let rebuilt = reused == 0 && !old_meta.is_empty() || self.generation == 1;
        let outcome = if rebuilt {
            // A rebuild (e.g. a fill that moves the first segment's start)
            // does not mean the old samples are gone: `removed` stays exact.
            self.log.push_back(LogEntry {
                generation: self.generation,
                dirty: vec![(f64::NEG_INFINITY, f64::INFINITY)],
                removed,
            });
            SyncOutcome::Rebuilt
        } else {
            self.log.push_back(LogEntry {
                generation: self.generation,
                dirty: dirty.clone(),
                removed,
            });
            SyncOutcome::Updated { dirty }
        };
        while self.log.len() > LOG_CAP {
            self.log.pop_front();
        }
        outcome
    }

    /// The time ranges that changed after generation `since`.
    pub fn dirty_since(&self, since: u64) -> Dirty {
        self.log_since(since, |e| &e.dirty)
    }

    /// The time ranges where samples were removed after generation `since`
    /// (a clear, a replaced buffer, the retention trim, a dropped segment).
    /// A subset of [`MinMaxPyramid::dirty_since`].
    pub fn removed_since(&self, since: u64) -> Dirty {
        self.log_since(since, |e| &e.removed)
    }

    fn log_since(&self, since: u64, pick: impl Fn(&LogEntry) -> &[(Epoch, Epoch)]) -> Dirty {
        if since == self.generation {
            return Dirty::Clean;
        }
        if since > self.generation {
            return Dirty::All;
        }
        match self.log.front() {
            Some(e) if e.generation <= since + 1 => {}
            _ => return Dirty::All,
        }
        let mut ranges = Vec::new();
        for e in &self.log {
            if e.generation > since {
                for &(a, b) in pick(e) {
                    if a == f64::NEG_INFINITY && b == f64::INFINITY {
                        return Dirty::All;
                    }
                    ranges.push((a, b));
                }
            }
        }
        if ranges.is_empty() {
            return Dirty::Clean;
        }
        Dirty::Ranges(ranges)
    }

    /// A query view, if the pyramid is in sync with `buf`.
    pub fn view<'a>(&'a self, buf: &'a TraceBuffer) -> Option<PyramidView<'a>> {
        self.in_sync(buf).then_some(PyramidView { pyr: self, buf })
    }
}

/// Finds the old segment that `s` continues: same rate, starting `d ≥ 0`
/// whole samples after the old start, not shorter at the end.
fn find_match(old: &[SegMeta], s: &Trace) -> Option<(usize, usize)> {
    let half = 0.5 / s.rate;
    let j = old
        .partition_point(|o| o.start <= s.start + half)
        .checked_sub(1)?;
    let o = old[j];
    let same_rate = (o.rate - s.rate).abs() <= 1e-6 * o.rate.abs().max(s.rate.abs());
    if !same_rate {
        return None;
    }
    let x = (s.start - o.start) * o.rate;
    let d = x.round();
    if (x - d).abs() > 0.01 || d < 0.0 || d > o.len as f64 {
        return None;
    }
    let d = d as usize;
    (s.len() + d >= o.len).then_some((j, d))
}

/// Read access to a [`MinMaxPyramid`] together with the buffer it mirrors.
#[derive(Clone, Copy)]
pub struct PyramidView<'a> {
    pyr: &'a MinMaxPyramid,
    buf: &'a TraceBuffer,
}

impl<'a> PyramidView<'a> {
    /// The pyramid.
    pub fn pyramid(&self) -> &'a MinMaxPyramid {
        self.pyr
    }

    /// Fills `out[i]` with column `k0 + i` of `grid`.
    pub fn columns(&self, grid: ColumnGrid, k0: i64, out: &mut [Column]) {
        out.fill(Column::EMPTY);
        if !grid.is_valid() || out.is_empty() {
            return;
        }
        let k_end = k0.saturating_add(out.len() as i64);
        let segs = self.buf.segments();
        for (si, (seg, sp)) in segs.iter().zip(&self.pyr.segs).enumerate() {
            if seg.is_empty() {
                continue;
            }
            // Across a clock-tear seam the previous segment's last sample is the
            // sample just before this one (see STITCH_TOLERANCE_SAMPLES).
            let seam_prev = si
                .checked_sub(1)
                .map(|p| &segs[p])
                .filter(|p| p.joins_across_tear(seg))
                .and_then(|p| Some(p.data.at(p.len().checked_sub(1)?)));
            let ka = grid.column_of(seg.start).saturating_sub(1).max(k0);
            let kb = grid.column_of(seg.end()).saturating_add(1).min(k_end - 1);
            if ka > kb {
                continue;
            }
            let mut ia = first_index_at_or_after(seg, grid.start(ka));
            let end = first_index_at_or_after(seg, grid.start(kb + 1));
            let raw = Raw::new(&seg.data, ia.saturating_sub(1)..end, kb - ka + 1);
            for k in ka..=kb {
                let ib = first_index_at_or_after(seg, grid.start(k + 1));
                if ib > ia {
                    let mut acc = Acc::EMPTY;
                    let before = ia.saturating_sub(1);
                    let (prev, first, last) = match raw.opened(before..ib) {
                        // Too narrow to hold a block: all its samples.
                        Some(near) if ib - ia < BASE_BLOCK => {
                            let own = &near[ia - before..];
                            acc.scan(own);
                            (near[0], own[0], own[own.len() - 1])
                        }
                        _ => {
                            sp.query(&raw, ia, ib, &mut acc);
                            (raw.at(before), raw.at(ia), raw.at(ib - 1))
                        }
                    };
                    // Fold the sample just before this column (same segment, or
                    // across a clock-tear seam) into lo/hi only, so a steep slope
                    // still touches the previous column. first/last/count stay on
                    // [ia, ib).
                    let prev = if ia > 0 { Some(prev) } else { seam_prev };
                    if let Some(prev) = prev.filter(|v| v.is_finite()) {
                        acc.lo = acc.lo.min(prev);
                        acc.hi = acc.hi.max(prev);
                    }
                    out[(k - k0) as usize].absorb(&acc, first, last, ib - ia);
                }
                ia = ib.max(ia);
            }
        }
    }

    /// Statistics of the samples with times in `[t0, t1)`.
    pub fn range_stats(&self, t0: Epoch, t1: Epoch) -> Option<RangeStats> {
        if t0.is_nan() || t1.is_nan() || t0 >= t1 {
            return None;
        }
        let mut acc = Acc::EMPTY;
        let mut count = 0usize;
        for (seg, sp) in self.buf.segments().iter().zip(&self.pyr.segs) {
            let a = first_index_at_or_after(seg, t0);
            let b = first_index_at_or_after(seg, t1);
            if b > a {
                sp.query(&Raw::new(&seg.data, 0..0, 0), a, b, &mut acc);
                count += b - a;
            }
        }
        (acc.lo <= acc.hi).then_some(RangeStats {
            min: acc.lo,
            max: acc.hi,
            sum: acc.sum,
            count,
        })
    }
}

/// The segment layout a cache last saw, to tell which samples a buffer has
/// dropped since (a clear, the retention trim, an eviction).
#[derive(Clone, Debug, Default)]
pub(crate) struct Coverage(Vec<SegMeta>);

impl Coverage {
    /// Records `buf`'s layout and returns the time ranges it no longer covers.
    pub(crate) fn update(&mut self, buf: &TraceBuffer) -> Vec<(Epoch, Epoch)> {
        let segs = buf.segments();
        if self.0.len() == segs.len() && self.0.iter().zip(segs).all(|(m, s)| *m == SegMeta::of(s))
        {
            return Vec::new();
        }
        let next: Vec<SegMeta> = segs.iter().map(SegMeta::of).collect();
        let removed = removed_coverage(&self.0, &next);
        self.0 = next;
        removed
    }
}

/// The time the `old` segments covered that the `new` ones no longer do.
/// Slivers shorter than half a sample are rounding, not removed samples.
fn removed_coverage(old: &[SegMeta], new: &[SegMeta]) -> Vec<(Epoch, Epoch)> {
    let mut out = Vec::new();
    for o in old {
        let (b, min_width) = (o.end_exclusive(), 0.5 / o.rate);
        let mut from = o.start;
        for n in new {
            let (s, e) = (n.start, n.end_exclusive());
            if from >= b {
                break;
            }
            if e <= from || s >= b {
                continue;
            }
            if s - from >= min_width {
                out.push((from, s));
            }
            from = from.max(e);
        }
        if b - from >= min_width {
            out.push((from, b));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Envelope cache
// ---------------------------------------------------------------------------

fn invalidate_overlapping(
    valid: &mut [bool],
    k0: i64,
    grid: ColumnGrid,
    ranges: &[(Epoch, Epoch)],
) {
    // Column k reads the last sample of column k-1, so an insert that touches
    // only k-1 still has to refresh k. Treat each range as one column wider
    // on the right.
    let widen = grid.dt;
    for (i, flag) in valid.iter_mut().enumerate() {
        if !*flag {
            continue;
        }
        let k = k0 + i as i64;
        let (c0, c1) = (grid.start(k), grid.start(k + 1));
        if ranges.iter().any(|&(a, b)| c0 <= b + widen && c1 >= a) {
            *flag = false;
        }
    }
}

/// Caches grid columns for one pyramid so that panning, real-time scrolling
/// and appends only compute the columns that are new or stale.
#[derive(Clone, Debug, Default)]
pub struct EnvelopeCache {
    pyr_id: u64,
    generation: u64,
    grid: Option<ColumnGrid>,
    k0: i64,
    cols: Vec<Column>,
    valid: Vec<bool>,
    last_computed: usize,
}

impl EnvelopeCache {
    /// The bytes its columns take.
    pub(crate) fn bytes(&self) -> usize {
        list_bytes(&self.cols) + list_bytes(&self.valid)
    }

    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets everything.
    pub fn invalidate(&mut self) {
        self.grid = None;
        self.cols.clear();
        self.valid.clear();
    }

    /// Columns computed by the most recent fill.
    pub fn last_computed(&self) -> usize {
        self.last_computed
    }

    /// Whether every column in `k0..k1` of `grid` is already cached.
    pub fn covers(&self, grid: ColumnGrid, k0: i64, k1: i64) -> bool {
        self.grid == Some(grid)
            && k1 >= k0
            && self.k0 <= k0
            && self.k0 + self.cols.len() as i64 >= k1
            && self.valid.iter().all(|flag| *flag)
    }

    /// Cached `[k0, k1)` when a grid is set.
    pub fn cached_span(&self) -> Option<(i64, i64)> {
        self.grid
            .map(|_| (self.k0, self.k0 + self.cols.len() as i64))
    }

    /// Columns `k0..k1` of `grid` (at most [`MAX_COLUMNS`]).
    pub fn columns(
        &mut self,
        view: &PyramidView<'_>,
        grid: ColumnGrid,
        k0: i64,
        k1: i64,
    ) -> &[Column] {
        self.fill(view, grid, k0, k1, None)
    }

    /// Like [`EnvelopeCache::columns`], but only `ranges` invalidate cached
    /// columns that still hold data. The pyramid log is consulted only where
    /// data was removed (a clear, a replacement, the retention trim), so a
    /// rebuilt segment does not throw away columns the insert did not touch.
    /// Each range also drops the following column, which reads the previous
    /// column's last sample.
    pub fn columns_overlapping(
        &mut self,
        view: &PyramidView<'_>,
        grid: ColumnGrid,
        k0: i64,
        k1: i64,
        ranges: &[(Epoch, Epoch)],
    ) -> &[Column] {
        self.fill(view, grid, k0, k1, Some(ranges))
    }

    fn fill(
        &mut self,
        view: &PyramidView<'_>,
        grid: ColumnGrid,
        k0: i64,
        k1: i64,
        ranges: Option<&[(Epoch, Epoch)]>,
    ) -> &[Column] {
        self.last_computed = 0;
        let n = (k1.saturating_sub(k0)).clamp(0, MAX_COLUMNS as i64) as usize;
        let pyr = view.pyramid();
        if !grid.is_valid() {
            self.invalidate();
            return &[];
        }
        if self.pyr_id != pyr.id() || self.grid != Some(grid) {
            self.invalidate();
            self.pyr_id = pyr.id();
            self.grid = Some(grid);
        } else if let Some(ranges) = ranges {
            // The caller's ranges cover the inserted samples. The log still
            // matters where data went away (a clear, a replacement, the
            // retention trim): those columns must not keep their old values.
            match pyr.removed_since(self.generation) {
                Dirty::All => {
                    self.cols.clear();
                    self.valid.clear();
                }
                Dirty::Ranges(removed) => {
                    invalidate_overlapping(&mut self.valid, self.k0, grid, ranges);
                    invalidate_overlapping(&mut self.valid, self.k0, grid, &removed);
                }
                Dirty::Clean => invalidate_overlapping(&mut self.valid, self.k0, grid, ranges),
            }
        } else {
            match pyr.dirty_since(self.generation) {
                Dirty::Clean => {}
                Dirty::All => {
                    self.cols.clear();
                    self.valid.clear();
                }
                Dirty::Ranges(r) => invalidate_overlapping(&mut self.valid, self.k0, grid, &r),
            }
        }
        self.generation = pyr.generation();
        if self.k0 != k0 || self.cols.len() != n {
            let mut cols = vec![Column::EMPTY; n];
            let mut valid = vec![false; n];
            let old_k1 = self.k0 + self.cols.len() as i64;
            let (a, b) = (k0.max(self.k0), (k0 + n as i64).min(old_k1));
            for k in a..b {
                cols[(k - k0) as usize] = self.cols[(k - self.k0) as usize];
                valid[(k - k0) as usize] = self.valid[(k - self.k0) as usize];
            }
            self.cols = cols;
            self.valid = valid;
            self.k0 = k0;
        }
        let mut i = 0;
        while i < n {
            if self.valid[i] {
                i += 1;
                continue;
            }
            let mut j = i;
            while j < n && !self.valid[j] {
                j += 1;
            }
            view.columns(grid, k0 + i as i64, &mut self.cols[i..j]);
            self.valid[i..j].fill(true);
            self.last_computed += j - i;
            i = j;
        }
        &self.cols
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::Nslc;

    /// xorshift64* — deterministic, dependency-free.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }
        fn f(&mut self) -> f64 {
            (self.next() >> 11) as f64 / (1u64 << 53) as f64
        }
        fn range(&mut self, a: usize, b: usize) -> usize {
            a + (self.next() % (b - a) as u64) as usize
        }
    }

    fn nslc() -> Nslc {
        Nslc::new("XX", "TEST", "", "HHZ")
    }

    fn noise(rng: &mut Rng, n: usize) -> Vec<f32> {
        (0..n)
            .map(|_| ((rng.f() - 0.5) * 2000.0) as f32 + 5000.0)
            .collect()
    }

    fn trace(start: f64, rate: f64, data: Vec<f32>) -> Trace {
        Trace::new(nslc(), start, rate, data)
    }

    /// Brute-force column envelopes straight from the buffer.
    fn brute_columns(buf: &TraceBuffer, grid: ColumnGrid, k0: i64, n: usize) -> Vec<Column> {
        let mut out = vec![Column::EMPTY; n];
        for (i, c) in out.iter_mut().enumerate() {
            let k = k0 + i as i64;
            for (si, seg) in buf.segments().iter().enumerate() {
                let (a, b) = grid.sample_range(seg, k);
                let seam_prev = si
                    .checked_sub(1)
                    .map(|p| &buf.segments()[p])
                    .filter(|p| p.joins_across_tear(seg))
                    .and_then(|p| p.data.last().copied());
                let prev = if a > 0 {
                    Some(seg.data[a - 1])
                } else {
                    seam_prev
                };
                if b > a
                    && let Some(prev) = prev
                    && prev.is_finite()
                {
                    c.lo = if c.lo.is_nan() { prev } else { c.lo.min(prev) };
                    c.hi = if c.hi.is_nan() { prev } else { c.hi.max(prev) };
                }
                for &v in &seg.data[a..b] {
                    if c.count == 0 {
                        c.first = v;
                    }
                    c.last = v;
                    c.count += 1;
                    if v.is_finite() {
                        c.lo = if c.lo.is_nan() { v } else { c.lo.min(v) };
                        c.hi = if c.hi.is_nan() { v } else { c.hi.max(v) };
                    }
                }
            }
        }
        out
    }

    /// `n` columns evenly spanning `[t0, t1)`.
    fn envelope(view: &PyramidView<'_>, t0: Epoch, t1: Epoch, n: usize) -> Vec<Column> {
        let mut out = vec![Column::EMPTY; n];
        let dt = (t1 - t0) / n as f64;
        view.columns(ColumnGrid { origin: t0, dt }, 0, &mut out);
        out
    }

    fn assert_columns_eq(got: &[Column], want: &[Column], ctx: &str) {
        assert_eq!(got.len(), want.len(), "{ctx}");
        for (i, (g, w)) in got.iter().zip(want).enumerate() {
            assert!(g.same(w), "{ctx}: column {i}: got {g:?}, want {w:?}");
        }
    }

    fn random_buffer(rng: &mut Rng, max_duration: Option<f64>) -> TraceBuffer {
        let mut buf = TraceBuffer::new(max_duration);
        let mut t = 1_700_000_000.0 + rng.f() * 10.0;
        let mut rate = [20.0, 50.0, 100.0, 200.0][rng.range(0, 4)];
        for _ in 0..rng.range(1, 6) {
            let n = rng.range(1, 30_000);
            buf.insert(trace(t, rate, noise(rng, n)));
            t += n as f64 / rate;
            match rng.range(0, 4) {
                0 => t += rng.f() * 30.0 + 0.5, // gap
                1 => {
                    t += rng.f() * 5.0 + 0.5;
                    rate = [40.0, 100.0, 125.0][rng.range(0, 3)]; // rate change after a gap
                }
                _ => {}
            }
        }
        buf
    }

    fn random_grid(rng: &mut Rng, buf: &TraceBuffer) -> (ColumnGrid, i64, usize) {
        let (s, e) = (buf.start().unwrap(), buf.end().unwrap());
        let span = (e - s) * (0.01 + rng.f() * 1.2);
        let n = rng.range(1, 900);
        let dt = span / n as f64;
        let origin = if rng.range(0, 2) == 0 {
            0.0
        } else {
            s - rng.f() * 3.0
        };
        let grid = ColumnGrid { origin, dt };
        let t0 = s + (e - s) * (rng.f() * 1.1 - 0.05);
        (grid, grid.column_of(t0) - rng.range(0, 5) as i64, n)
    }

    #[test]
    fn randomized_columns_match_brute_force() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        for case in 0..60 {
            let buf = random_buffer(&mut rng, None);
            let pyr = MinMaxPyramid::build(&buf);
            let view = pyr.view(&buf).expect("in sync");
            for q in 0..8 {
                let (grid, k0, n) = random_grid(&mut rng, &buf);
                let mut got = vec![Column::EMPTY; n];
                view.columns(grid, k0, &mut got);
                assert_columns_eq(
                    &got,
                    &brute_columns(&buf, grid, k0, n),
                    &format!("case {case} query {q}"),
                );
            }
        }
    }

    /// Packed samples draw the same: columns, statistics and lines.
    #[test]
    fn packed_samples_draw_the_same() {
        let mut rng = Rng(0x51_7cc1_b727_220a);
        for case in 0..40 {
            let mut plain = TraceBuffer::new(None);
            for seg in random_buffer(&mut rng, None).segments() {
                let counts = |v: &f32| if v.is_finite() { v.round() } else { 0.0 };
                plain.insert(trace(
                    seg.start,
                    seg.rate,
                    seg.data.iter().map(counts).collect(),
                ));
            }
            let mut packed = plain.clone();
            packed.pack();
            let long = |s: &&Trace| s.len() > 500;
            let segments = packed.segments().iter();
            assert!(segments.filter(long).all(|s| s.data.is_packed()));
            let pyramids = [&plain, &packed].map(MinMaxPyramid::build);
            let views = [
                pyramids[0].view(&plain).unwrap(),
                pyramids[1].view(&packed).unwrap(),
            ];
            for q in 0..12 {
                let (grid, k0, n) = random_grid(&mut rng, &plain);
                let (t0, t1) = (grid.start(k0), grid.start(k0 + n as i64));
                let columns = views.map(|view| {
                    let mut out = vec![Column::EMPTY; n];
                    view.columns(grid, k0, &mut out);
                    out
                });
                assert_columns_eq(&columns[1], &columns[0], &format!("case {case} query {q}"));
                assert_eq!(views[1].range_stats(t0, t1), views[0].range_stats(t0, t1));
                assert_eq!(line_runs(&packed, t0, t1), line_runs(&plain, t0, t1));
                let lines = [&plain, &packed].map(|buf| -> Vec<Vec<f32>> {
                    let runs = stitched_runs(buf, t0, t1);
                    runs.iter().map(|run| run.values().collect()).collect()
                });
                assert_eq!(lines[1], lines[0]);
            }
            // Nothing of it stays unpacked.
            let bytes = packed.buffer_bytes();
            packed.pack();
            assert_eq!(packed.buffer_bytes(), bytes);
        }
    }

    #[test]
    fn columns_with_ties_on_boundaries() {
        // Columns exactly 10 samples wide on a round grid: every boundary is a tie.
        let mut buf = TraceBuffer::new(None);
        buf.insert(trace(0.0, 100.0, (0..1000).map(|i| i as f32).collect()));
        let pyr = MinMaxPyramid::build(&buf);
        let view = pyr.view(&buf).unwrap();
        let mut got = vec![Column::EMPTY; 100];
        view.columns(ColumnGrid::new(0.1), 0, &mut got);
        for (k, c) in got.iter().enumerate() {
            let first = (k * 10) as f32;
            let last = first + 9.0;
            assert_eq!(c.count, 10);
            assert_eq!((c.first, c.last), (first, last));
            // lo reaches one sample into the previous column; the edges stay put.
            let lo = if k == 0 { first } else { first - 1.0 };
            assert_eq!((c.lo, c.hi), (lo, last));
        }
        // Before and after the data: empty.
        let mut out = vec![Column::EMPTY; 3];
        view.columns(ColumnGrid::new(0.1), -3, &mut out);
        assert!(out.iter().all(Column::is_empty));
        view.columns(ColumnGrid::new(0.1), 100, &mut out);
        assert!(out.iter().all(Column::is_empty));
    }

    #[test]
    fn steep_sine_adjacent_columns_touch() {
        let rate = 100.0;
        let n = 800;
        let data: Vec<f32> = (0..n)
            .map(|i| (i as f64 * 0.01).sin() as f32 * 5_000.0)
            .collect();
        let mut buf = TraceBuffer::new(None);
        buf.insert(trace(0.0, rate, data));
        let pyr = MinMaxPyramid::build(&buf);
        let mut cols = vec![Column::EMPTY; n / 10];
        pyr.view(&buf)
            .unwrap()
            .columns(ColumnGrid::new(0.1), 0, &mut cols);
        // Own samples on the opening slope do not meet; lo/hi must still touch.
        assert!(cols[0].hi < cols[1].first);
        let mut pairs = 0usize;
        for w in cols.windows(2) {
            if w[0].is_empty() || w[1].is_empty() {
                continue;
            }
            pairs += 1;
            assert!(
                w[0].lo <= w[1].hi && w[1].lo <= w[0].hi,
                "adjacent columns do not meet: {:?} {:?}",
                (w[0].lo, w[0].hi),
                (w[1].lo, w[1].hi)
            );
        }
        assert_eq!(pairs, cols.len() - 1);
    }

    #[test]
    fn gap_does_not_borrow_the_previous_segment() {
        let mut buf = TraceBuffer::new(None);
        let mut left = vec![0.0f32; 30];
        left[29] = 40.0; // last sample of the first segment, t = 2.9 s
        buf.insert(trace(0.0, 10.0, left));
        let mut right = vec![1.0f32; 30];
        right[9] = -7.0; // last sample of the second segment's first column
        buf.insert(trace(10.0, 10.0, right));
        let pyr = MinMaxPyramid::build(&buf);
        let mut cols = vec![Column::EMPTY; 13];
        pyr.view(&buf)
            .unwrap()
            .columns(ColumnGrid::new(1.0), 0, &mut cols);
        assert_eq!(cols[2].hi, 40.0);
        assert!(cols[3].is_empty(), "gap");
        assert!(cols[9].is_empty(), "gap");
        // Index 0 of the second segment: nothing is borrowed across the gap.
        assert_eq!((cols[10].lo, cols[10].hi, cols[10].count), (-7.0, 1.0, 10));
        assert_eq!(cols[10].first, 1.0);
        assert_ne!(cols[10].hi, 40.0);
        // The following column does borrow inside its own segment.
        assert_eq!(cols[11].lo, -7.0);
        assert_eq!(cols[11].count, 10);
    }

    #[test]
    fn insert_overlapping_one_column_refreshes_the_next() {
        let grid = ColumnGrid::new(1.0);
        let mut buf = TraceBuffer::new(None);
        buf.insert(trace(0.0, 10.0, vec![1.0; 20])); // columns 0 and 1
        buf.insert(trace(3.0, 10.0, vec![1.0; 20])); // columns 3 and 4; column 2 is a gap
        let mut pyr = MinMaxPyramid::new();
        pyr.sync(&buf);
        let mut cache = EnvelopeCache::new();
        {
            let view = pyr.view(&buf).unwrap();
            let primed = cache.columns(&view, grid, 0, 5).to_vec();
            assert_eq!(cache.last_computed(), 5);
            assert!(primed[2].is_empty());
            assert_eq!((primed[3].lo, primed[3].hi), (1.0, 1.0));
        }
        buf.insert(trace(2.9, 10.0, vec![50.0]));
        pyr.sync(&buf);
        let range = (2.9, 2.9);
        let overlaps = |k: i64| grid.start(k) <= range.1 && grid.start(k + 1) >= range.0;
        assert!(overlaps(2));
        assert!(!overlaps(1) && !overlaps(3) && !overlaps(4));
        let view = pyr.view(&buf).unwrap();
        let got = cache
            .columns_overlapping(&view, grid, 0, 5, &[range])
            .to_vec();
        assert_eq!(cache.last_computed(), 2);
        let fresh = brute_columns(&buf, grid, 0, 5);
        assert_columns_eq(&got[2..4], &fresh[2..4], "refreshed");
        assert_eq!(got[3].hi, 50.0, "column 3 borrows the inserted sample");
        assert_eq!(got[3].count, 10);
        assert_eq!(got[3].first, 1.0);
        assert!(got[4].same(&fresh[4]));
        assert_eq!(got[4].hi, 1.0);
    }

    #[test]
    fn overlapping_refresh_forgets_cleared_and_trimmed_data() {
        let grid = ColumnGrid::new(1.0);
        let mut buf = TraceBuffer::new(None);
        buf.insert(trace(0.0, 10.0, vec![5.0; 100])); // columns 0..10
        let mut pyr = MinMaxPyramid::new();
        pyr.sync(&buf);
        let mut cache = EnvelopeCache::new();
        cache.columns(&pyr.view(&buf).unwrap(), grid, 0, 10);
        assert_eq!(cache.last_computed(), 10);

        // Replaced: only the new samples are passed as ranges, yet every
        // column that showed the old data must be recomputed.
        buf.clear();
        buf.insert(trace(8.0, 10.0, vec![1.0; 20]));
        pyr.sync(&buf);
        let got = cache
            .columns_overlapping(&pyr.view(&buf).unwrap(), grid, 0, 10, &[(8.0, 10.0)])
            .to_vec();
        assert!(got[..8].iter().all(Column::is_empty), "{:?}", &got[..8]);
        assert_columns_eq(&got, &brute_columns(&buf, grid, 0, 10), "after clear");

        // Trimmed: retention drops the front while an append arrives.
        let mut buf = TraceBuffer::new(Some(10.0));
        buf.insert(trace(0.0, 10.0, vec![5.0; 100]));
        let mut pyr = MinMaxPyramid::new();
        pyr.sync(&buf);
        let mut cache = EnvelopeCache::new();
        cache.columns(&pyr.view(&buf).unwrap(), grid, 0, 20);
        buf.insert(trace(10.0, 10.0, vec![2.0; 20]));
        buf.insert(trace(12.0, 10.0, vec![2.0; 20]));
        assert!(buf.start().unwrap() > 0.0, "the front was trimmed");
        pyr.sync(&buf);
        let got = cache
            .columns_overlapping(
                &pyr.view(&buf).unwrap(),
                grid,
                0,
                20,
                &[(10.0, 12.0), (12.0, 14.0)],
            )
            .to_vec();
        assert_columns_eq(&got, &brute_columns(&buf, grid, 0, 20), "after trim");
    }

    #[test]
    fn gaps_produce_empty_columns() {
        let mut buf = TraceBuffer::new(None);
        buf.insert(trace(0.0, 10.0, vec![1.0; 100])); // 0..10 s
        buf.insert(trace(20.0, 10.0, vec![2.0; 100])); // 20..30 s
        let pyr = MinMaxPyramid::build(&buf);
        let env = envelope(&pyr.view(&buf).unwrap(), 0.0, 30.0, 30);
        assert!(env[..10].iter().all(|c| c.lo == 1.0 && c.hi == 1.0));
        assert!(env[10..20].iter().all(Column::is_empty));
        assert!(env[20..].iter().all(|c| c.lo == 2.0 && c.count == 10));
    }

    fn assert_pyramids_equal(a: &MinMaxPyramid, b: &MinMaxPyramid) {
        assert_eq!(a.segs.len(), b.segs.len());
        for (x, y) in a.segs.iter().zip(&b.segs) {
            assert_eq!(
                (x.origin, x.len, x.levels.len()),
                (y.origin, y.len, y.levels.len())
            );
            for (lx, ly) in x.levels.iter().zip(&y.levels) {
                assert_eq!((lx.bs, lx.first), (ly.bs, ly.first));
                assert_eq!(lx.blocks, ly.blocks);
            }
        }
    }

    #[test]
    fn incremental_appends_match_fresh_build() {
        let mut rng = Rng(42);
        let mut buf = TraceBuffer::new(None);
        let mut pyr = MinMaxPyramid::new();
        let rate = 100.0;
        let mut t = 1_700_000_000.0;
        for p in 0..400 {
            let n = rng.range(1, 700);
            buf.insert(trace(t, rate, noise(&mut rng, n)));
            t += n as f64 / rate;
            if p % 97 == 50 {
                t += 3.21; // occasional gap → new segment
            }
            let out = pyr.sync(&buf);
            if p > 0 {
                assert!(
                    matches!(out, SyncOutcome::Updated { .. }),
                    "packet {p}: {out:?}"
                );
            }
            if p % 25 == 0 {
                let fresh = MinMaxPyramid::build(&buf);
                assert_pyramids_equal(&pyr, &fresh);
                let (grid, k0, n) = random_grid(&mut rng, &buf);
                let mut got = vec![Column::EMPTY; n];
                pyr.view(&buf).unwrap().columns(grid, k0, &mut got);
                assert_columns_eq(
                    &got,
                    &brute_columns(&buf, grid, k0, n),
                    &format!("packet {p}"),
                );
            }
        }
        assert_eq!(pyr.sync(&buf), SyncOutcome::Unchanged);
        assert!(pyr.segs.iter().any(|s| s.levels.len() >= 4));
    }

    #[test]
    fn append_dirty_range_is_local() {
        let mut buf = TraceBuffer::new(None);
        buf.insert(trace(1000.0, 100.0, vec![0.0; 10_000])); // 1000..1100 s
        let mut pyr = MinMaxPyramid::build(&buf);
        let g = pyr.generation();
        buf.insert(trace(1100.0, 100.0, vec![1.0; 100]));
        match pyr.sync(&buf) {
            SyncOutcome::Updated { dirty } => {
                assert_eq!(dirty.len(), 1);
                let (a, b) = dirty[0];
                assert!(a > 1099.9 && a < 1100.0, "{a}");
                assert!((1101.0..1101.1).contains(&b), "{b}");
            }
            o => panic!("{o:?}"),
        }
        assert!(matches!(pyr.dirty_since(g), Dirty::Ranges(r) if r.len() == 1));
        assert_eq!(pyr.dirty_since(pyr.generation()), Dirty::Clean);
        assert_eq!(pyr.dirty_since(pyr.generation() + 5), Dirty::All);
        assert_eq!(pyr.dirty_since(0), Dirty::All); // the initial build
    }

    #[test]
    fn trimming_front_keeps_results_exact() {
        let mut rng = Rng(7);
        let mut buf = TraceBuffer::new(Some(120.0));
        let mut pyr = MinMaxPyramid::new();
        let mut t = 500.0;
        for p in 0..300 {
            let n = rng.range(10, 300);
            buf.insert(trace(t, 50.0, noise(&mut rng, n)));
            t += n as f64 / 50.0;
            if p % 60 == 30 {
                t += 7.3;
            }
            let out = pyr.sync(&buf);
            if p > 0 {
                assert_ne!(out, SyncOutcome::Rebuilt, "packet {p}");
            }
            if p % 10 == 0 {
                for _ in 0..3 {
                    let (grid, k0, n) = random_grid(&mut rng, &buf);
                    let mut got = vec![Column::EMPTY; n];
                    pyr.view(&buf).unwrap().columns(grid, k0, &mut got);
                    assert_columns_eq(
                        &got,
                        &brute_columns(&buf, grid, k0, n),
                        &format!("packet {p}"),
                    );
                }
                let fs = pyr
                    .view(&buf)
                    .unwrap()
                    .range_stats(f64::NEG_INFINITY, f64::INFINITY)
                    .unwrap();
                let (lo, hi) = buf
                    .segments()
                    .iter()
                    .filter_map(Trace::min_max)
                    .fold((f32::MAX, f32::MIN), |(a, b), (c, d)| (a.min(c), b.max(d)));
                assert_eq!((fs.min, fs.max), (lo, hi));
                assert_eq!(fs.count, buf.total_samples());
            }
        }
        // Memory stays bounded by the retained duration.
        let levels = pyr.segs.iter().flat_map(|s| &s.levels);
        let blocks: usize = levels.map(|l| l.blocks.len()).sum();
        assert!(blocks * std::mem::size_of::<Block>() < 120 * 50 * 2);
    }

    #[test]
    fn out_of_order_and_gap_fill() {
        let mut rng = Rng(99);
        let mut buf = TraceBuffer::new(None);
        let mut pyr = MinMaxPyramid::new();
        let chunks: Vec<(f64, Vec<f32>)> = (0..12)
            .map(|i| (i as f64 * 10.0, noise(&mut rng, 1000)))
            .collect();
        for &i in &[0usize, 2, 4, 1, 3, 11, 6, 5, 10, 7, 9, 8] {
            buf.insert(trace(chunks[i].0, 100.0, chunks[i].1.clone()));
            pyr.sync(&buf);
            let (grid, k0, n) = random_grid(&mut rng, &buf);
            let mut got = vec![Column::EMPTY; n];
            pyr.view(&buf).unwrap().columns(grid, k0, &mut got);
            assert_columns_eq(
                &got,
                &brute_columns(&buf, grid, k0, n),
                &format!("after chunk {i}"),
            );
        }
        assert_eq!(buf.segments().len(), 1);
    }

    #[test]
    fn clear_and_empty_buffers() {
        let mut buf = TraceBuffer::new(None);
        let mut pyr = MinMaxPyramid::new();
        assert!(pyr.view(&buf).is_none(), "never synced");
        pyr.sync(&buf);
        let v = pyr.view(&buf).unwrap();
        assert!(v.range_stats(f64::NEG_INFINITY, f64::INFINITY).is_none());
        assert!(v.range_stats(0.0, 10.0).is_none());
        assert!(envelope(&v, 0.0, 10.0, 5).iter().all(Column::is_empty));
        assert!(line_runs(&buf, 0.0, 10.0).is_empty());
        buf.insert(trace(0.0, 1.0, vec![1.0, 2.0, 3.0]));
        assert!(pyr.view(&buf).is_none(), "stale view refused");
        pyr.sync(&buf);
        buf.clear();
        assert!(matches!(pyr.sync(&buf), SyncOutcome::Rebuilt));
        assert!(pyr.segs.is_empty());
        let view = pyr.view(&buf).unwrap();
        assert!(view.range_stats(f64::NEG_INFINITY, f64::INFINITY).is_none());
    }

    #[test]
    fn nan_samples_are_skipped() {
        let mut buf = TraceBuffer::new(None);
        let mut data = vec![1.0f32; 100];
        data[10] = f32::NAN;
        data[50] = 9.0;
        data[60..80].fill(f32::NAN);
        buf.insert(trace(0.0, 10.0, data));
        let pyr = MinMaxPyramid::build(&buf);
        let v = pyr.view(&buf).unwrap();
        let env = envelope(&v, 0.0, 10.0, 10);
        assert_eq!((env[1].lo, env[1].hi, env[1].count), (1.0, 1.0, 10));
        assert_eq!(env[5].hi, 9.0);
        // Column 6 is all NaN, but lo/hi still borrow the previous finite sample.
        assert_eq!((env[6].lo, env[6].hi, env[6].count), (1.0, 1.0, 10));
        assert!(env[6].first.is_nan() && env[6].last.is_nan());
        assert!(
            env[7].lo.is_nan(),
            "all-NaN column whose predecessor is NaN has no range"
        );
        assert!(env[7].is_empty());
        let fs = v.range_stats(f64::NEG_INFINITY, f64::INFINITY).unwrap();
        assert_eq!((fs.min, fs.max, fs.count), (1.0, 9.0, 100));
        assert!(fs.sum.is_finite());
    }

    #[test]
    fn range_stats_match_brute_force() {
        let mut rng = Rng(1234);
        for _ in 0..30 {
            let buf = random_buffer(&mut rng, None);
            let pyr = MinMaxPyramid::build(&buf);
            let v = pyr.view(&buf).unwrap();
            let (s, e) = (buf.start().unwrap(), buf.end().unwrap());
            let t0 = s + (e - s) * rng.f();
            let t1 = t0 + (e - s) * rng.f() * 0.5 + 1e-3;
            let mut lo = f32::INFINITY;
            let mut hi = f32::NEG_INFINITY;
            let mut sum = 0.0f64;
            let mut count = 0;
            for seg in buf.segments() {
                let (a, b) = (
                    first_index_at_or_after(seg, t0),
                    first_index_at_or_after(seg, t1),
                );
                for &x in &seg.data[a..b.max(a)] {
                    lo = lo.min(x);
                    hi = hi.max(x);
                    sum += x as f64;
                    count += 1;
                }
            }
            match v.range_stats(t0, t1) {
                Some(r) => {
                    assert_eq!((r.min, r.max, r.count), (lo, hi, count));
                    assert!(
                        (r.sum - sum).abs() <= 1e-4 * sum.abs().max(1.0),
                        "{} vs {sum}",
                        r.sum
                    );
                    assert!((r.mean() - sum / count as f64).abs() < 1e-2);
                }
                None => assert_eq!(count, 0),
            }
        }
        assert_eq!(
            RangeStats {
                min: 0.0,
                max: 0.0,
                sum: 0.0,
                count: 0
            }
            .mean(),
            0.0
        );
    }

    #[test]
    fn line_runs_cover_window_with_one_sample_margin() {
        let mut buf = TraceBuffer::new(None);
        buf.insert(trace(0.0, 10.0, (0..100).map(|i| i as f32).collect())); // 0..9.9
        buf.insert(trace(20.0, 10.0, (0..100).map(|i| i as f32).collect())); // 20..29.9
        let runs = line_runs(&buf, 5.05, 5.25);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].data, [50.0, 51.0, 52.0, 53.0].as_slice());
        assert!((runs[0].time_at(0) - 5.0).abs() < 1e-9);
        let runs = line_runs(&buf, 9.0, 21.0);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].data.len(), 10);
        assert_eq!(
            runs[1].data,
            &(0..11).map(|i| i as f32).collect::<Vec<_>>()[..]
        );
        assert!(line_runs(&buf, 12.0, 15.0).is_empty());
        assert!(line_runs(&buf, f64::NAN, 15.0).is_empty());
        assert!(line_runs(&buf, 15.0, 12.0).is_empty());
        // Edges exactly on samples need no extra neighbour.
        let runs = line_runs(&buf, 5.0, 5.0);
        assert_eq!(runs[0].data, [50.0].as_slice());
        let runs = line_runs(&buf, 5.0, 5.2);
        assert_eq!(runs[0].data, [50.0, 51.0, 52.0].as_slice());
    }

    #[test]
    fn stitched_runs_join_clock_tears_and_keep_piece_times() {
        let mut buf = TraceBuffer::new(None);
        // 10 Hz. A +0.55-sample clock tear, then a one-sample gap.
        buf.insert(trace(0.0, 10.0, (0..100).map(|i| i as f32).collect()));
        buf.insert(trace(10.055, 10.0, (100..200).map(|i| i as f32).collect()));
        buf.insert(trace(20.155, 10.0, (200..300).map(|i| i as f32).collect()));
        assert_eq!(buf.segments().len(), 3, "the buffer keeps all three apart");

        for (t0, t1) in [(0.0, 40.0), (10.0, 10.0), (20.1, 21.0), (31.0, 40.0)] {
            let runs = stitched_runs(&buf, t0, t1);
            let first = runs.first().and_then(|run| run.values().next());
            assert_eq!(first_sample(&buf, t0, t1), first, "{t0} {t1}");
        }
        let runs = stitched_runs(&buf, 0.0, 40.0);
        assert_eq!(runs.len(), 2, "the tear joins, the missing sample does not");
        let run = &runs[0];
        assert_eq!((run.len(), run.pieces.len()), (200, 2));
        assert!((run.time_at(99) - 9.9).abs() < 1e-9);
        assert!((run.time_at(100) - 10.055).abs() < 1e-9, "own piece time");
        assert!((run.time_at(200) - 20.055).abs() < 1e-9, "past the end");
        assert!((run.end_exclusive() - 20.055).abs() < 1e-9);
        assert_eq!(run.values().nth(100), Some(100.0));
        assert_eq!(run.values().count(), 200);
        assert_eq!(run.index_near(5.0), Some(50));
        assert_eq!(run.index_near(10.0), Some(100), "inside the tear");
        assert_eq!(run.index_near(10.055), Some(100));
        assert_eq!(run.index_near(10.16), Some(101));
        assert_eq!(run.index_near(-0.1), None);
        assert_eq!(run.index_near(f64::NAN), None);
        let mut out = [0.0; 10];
        assert!(run.copy_f64(95, &mut out));
        assert_eq!(out.to_vec(), (95..105).map(f64::from).collect::<Vec<_>>());
        assert!(!run.copy_f64(195, &mut out), "past the end");
        assert_eq!(runs[1].len(), 100);

        // A window that cuts a segment short, or starts inside one, does not join.
        let runs = stitched_runs(&buf, 0.0, 5.0);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].pieces.len(), 1);
        let runs = stitched_runs(&buf, 15.0, 40.0);
        assert_eq!(runs[0].pieces.len(), 1);
        assert!(stitched_runs(&buf, 30.0, 25.0).is_empty());
        assert!(stitched_runs(&buf, f64::NAN, 25.0).is_empty());
    }

    #[test]
    fn columns_meet_across_a_clock_tear_but_not_across_a_gap() {
        for (start2, joined) in [(1.055, true), (1.1, false)] {
            let mut buf = TraceBuffer::new(None);
            buf.insert(trace(
                0.0,
                10.0,
                (0..10).map(|i| i as f32 * 100.0).collect(),
            ));
            buf.insert(trace(start2, 10.0, vec![5000.0, 5100.0]));
            assert_eq!(buf.segments().len(), 2);
            let pyr = MinMaxPyramid::build(&buf);
            let v = pyr.view(&buf).unwrap();
            let grid = ColumnGrid::new(0.1);
            let k = grid.column_of(start2);
            let mut out = [Column::EMPTY; 1];
            v.columns(grid, k, &mut out);
            assert_eq!(out[0].lo == 900.0, joined, "{start2}: {:?}", out[0]);
            assert_eq!((out[0].first, out[0].count), (5000.0, 1));
            assert_eq!(brute_columns(&buf, grid, k, 1)[0].lo, out[0].lo);
        }
    }

    #[test]
    fn stitched_run_seam_rules() {
        let data = [0.0_f32; 10];
        let run = StitchedRun::new(LineRun {
            start: 0.0,
            rate: 10.0,
            data: Cow::Borrowed(&data),
        });
        let piece = |start: f64, rate: f64| LineRun {
            start,
            rate,
            data: Cow::Borrowed(&data[..1]),
        };
        assert!(run.continues_with(&piece(1.055, 10.0)), "late tear");
        assert!(run.continues_with(&piece(0.945, 10.0)), "early tear");
        assert!(!run.continues_with(&piece(1.1, 10.0)), "one missing sample");
        assert!(!run.continues_with(&piece(1.0, 20.0)), "other rate");
        // A non-finite sample stops a copy.
        let mut buf = TraceBuffer::new(None);
        buf.insert(trace(0.0, 1.0, vec![1.0, f32::NAN, 3.0]));
        let runs = stitched_runs(&buf, 0.0, 3.0);
        let mut out = [0.0; 2];
        assert!(!runs[0].copy_f64(0, &mut out));
        assert!(runs[0].copy_f64(2, &mut out[..1]));
    }

    #[test]
    fn envelope_cache_matches_direct_and_is_incremental() {
        let mut rng = Rng(5);
        let mut buf = TraceBuffer::new(Some(600.0));
        let mut pyr = MinMaxPyramid::new();
        let mut cache = EnvelopeCache::new();
        let rate = 100.0;
        let mut t = 1_700_000_000.0;
        let grid = ColumnGrid::new(0.25);
        for p in 0..200 {
            let n = 100;
            buf.insert(trace(t, rate, noise(&mut rng, n)));
            t += 1.0;
            pyr.sync(&buf);
            let view = pyr.view(&buf).unwrap();
            // A 300 s window following the newest data.
            let k1 = grid.column_of(t) + 1;
            let k0 = k1 - 1200;
            let got = cache.columns(&view, grid, k0, k1).to_vec();
            if p > 2 {
                assert!(
                    cache.last_computed() <= 12,
                    "packet {p}: recomputed {}",
                    cache.last_computed()
                );
            }
            if p % 20 == 0 {
                assert_columns_eq(
                    &got,
                    &brute_columns(&buf, grid, k0, 1200),
                    &format!("packet {p}"),
                );
            }
            // Unchanged data and window: nothing to compute.
            cache.columns(&view, grid, k0, k1);
            assert_eq!(cache.last_computed(), 0);
        }
        // Grid change recomputes everything.
        let view = pyr.view(&buf).unwrap();
        let g2 = ColumnGrid::new(0.5);
        let k1 = g2.column_of(t) + 1;
        let got = cache.columns(&view, g2, k1 - 100, k1).to_vec();
        assert_eq!(cache.last_computed(), 100);
        assert_columns_eq(&got, &brute_columns(&buf, g2, k1 - 100, 100), "regrid");
        // Panning back and forth reuses overlap.
        cache.columns(&view, g2, k1 - 150, k1 - 50);
        assert_eq!(cache.last_computed(), 50);
        // Invalid input is safe.
        assert!(cache.columns(&view, ColumnGrid::new(0.0), 0, 10).is_empty());
        assert!(cache.columns(&view, g2, 10, 0).is_empty());
        cache.invalidate();
        assert_eq!(cache.columns(&view, g2, k1 - 10, k1).len(), 10);
    }

    #[test]
    fn cache_detects_swapped_pyramid() {
        let mut a = TraceBuffer::new(None);
        a.insert(trace(0.0, 10.0, vec![1.0; 100]));
        let mut b = TraceBuffer::new(None);
        b.insert(trace(0.0, 10.0, vec![2.0; 100]));
        let (pa, pb) = (MinMaxPyramid::build(&a), MinMaxPyramid::build(&b));
        let mut cache = EnvelopeCache::new();
        let g = ColumnGrid::new(1.0);
        assert_eq!(cache.columns(&pa.view(&a).unwrap(), g, 0, 10)[0].hi, 1.0);
        assert_eq!(cache.columns(&pb.view(&b).unwrap(), g, 0, 10)[0].hi, 2.0);
        assert_ne!(pa.clone().id(), pa.id());
    }

    #[test]
    fn grid_helpers() {
        let g = ColumnGrid {
            origin: 10.0,
            dt: 0.5,
        };
        assert!(g.is_valid());
        assert_eq!(g.start(4), 12.0);
        assert_eq!(g.column_of(12.2), 4);
        assert_eq!(g.column_of(9.9), -1);
        assert!(!ColumnGrid::new(f64::NAN).is_valid());
        assert!(!ColumnGrid::new(-1.0).is_valid());
        let seg = trace(10.0, 4.0, vec![0.0; 8]); // samples at 10, 10.25, … 11.75
        assert_eq!(g.sample_range(&seg, 0), (0, 2));
        assert_eq!(g.sample_range(&seg, 3), (6, 8));
        assert_eq!(g.sample_range(&seg, 9), (8, 8));
        assert_eq!(first_index_at_or_after(&seg, f64::NAN), 0);
        let mut c = Column::EMPTY;
        assert!(c.is_empty());
        c.absorb(&Acc::EMPTY, 1.0, 2.0, 0);
        assert!(c.same(&Column::EMPTY));
        assert!(Column::default().same(&Column::EMPTY));
    }

    #[test]
    fn huge_and_degenerate_requests_are_bounded() {
        let mut buf = TraceBuffer::new(None);
        buf.insert(trace(0.0, 100.0, vec![1.0; 1000]));
        let pyr = MinMaxPyramid::build(&buf);
        let v = pyr.view(&buf).unwrap();
        let grid = ColumnGrid::new(1e-6);
        let mut cache = EnvelopeCache::new();
        assert_eq!(cache.columns(&v, grid, 0, i64::MAX).len(), MAX_COLUMNS);
        let mut out = vec![Column::EMPTY; 4];
        v.columns(ColumnGrid::new(1e-12), i64::MAX - 2, &mut out);
        assert!(out.iter().all(Column::is_empty));
        v.columns(ColumnGrid::new(1e12), -1, &mut out);
        assert_eq!(out[1].count, 1000);
    }
}
