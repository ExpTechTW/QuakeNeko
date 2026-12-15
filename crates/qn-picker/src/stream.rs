//! Live PhaseNet picking whose picks do not depend on how often it runs
//! (docs/ASSOCIATION.md, "Picks feeding the associator", decision 1).
//!
//! [`PhaseNet::pick_stream`] is called on every monitor cycle with the
//! instrument's live data. Its windows lie on an absolute grid: window `k`
//! starts at `k·D` (epoch s), `D` = the stride (1501 samples at 100 Hz =
//! 15.01 s), and is the usual 3001 samples long. Each window is preprocessed
//! on its own from 20 s before it ([`STREAM_PREROLL_S`]: detrend, resample,
//! the causal high-pass settles), run once, and kept; overlapping windows are
//! averaged per sample as in a batch run. A sample is committed once the grid
//! window starting at `floor(t/D)·D` is complete and 3 s of data follow it
//! ([`STREAM_COMMIT_TAIL_S`], for the SNR). Peaks are searched on the stacked
//! curve, with the trigger off at the first uncommitted sample; a pick is
//! emitted when its run has closed before the commit point and its peak lies
//! at least `s_near_p_s` before it (so that the S-near-P rule sees both
//! picks); otherwise the commit point is pulled back to the start of that run
//! and the run waits for the next call. The picks then pass the same gates
//! as a batch run (thresholds, SNR, S-near-P).
//!
//! Every value that decides a pick is a function of the data alone: the
//! windows' placement and inputs, the stacked curve, the trigger state (off
//! at every commit point), the uncertainty (its half width looks at most
//! [`STREAM_WIDTH_REACH_S`] left of the peak) and the SNR. Calling every 5 s
//! or every 30 s gives the same picks, and no pick sits at the start of a
//! cut. A gap, data ending before the commit point (time went backwards) or
//! a rate change restarts at the new data: the first window starts at least
//! 20 s into it.

use std::collections::BTreeMap;

use qn_core::{Epoch, Pick};

use crate::error::Result;
use crate::input::{Segment3, ThreeComponent, align, same_rate};
use crate::phasenet::{Candidate, Horizontals, PhaseNet, Stacking};
use crate::trigger::{half_width_from, peak_of, runs_from};

/// Each window's preprocessing starts this long before it, s.
pub const STREAM_PREROLL_S: f64 = 20.0;
/// A window commits once this much data follow its last sample, s.
pub const STREAM_COMMIT_TAIL_S: f64 = 3.0;
/// The half width at half maximum looks at most this far left of a peak, s.
pub const STREAM_WIDTH_REACH_S: f64 = 5.0;
/// Raw data read past a window's end when it is resampled, s: more than the
/// Kaiser sinc's 16 input samples at 20 Hz.
const RESAMPLE_MARGIN_S: f64 = 1.0;
/// Slack on sample positions, in samples.
const GRID_TOL: f64 = 0.1;

/// One instrument's place in the stream: where it is anchored, what is
/// committed, and the windows it may still need. Start with
/// [`StreamState::default`]; keep one per instrument across calls.
#[derive(Clone, Debug, Default)]
pub struct StreamState {
    track: Option<Track>,
}

impl StreamState {
    /// A state that will start at the first data it is given.
    pub fn new() -> Self {
        Self::default()
    }

    /// The time before which every pick has been emitted (the commit point),
    /// once started.
    pub fn commit_time(&self) -> Option<Epoch> {
        self.track.as_ref().map(|t| t.time_of(t.commit_from))
    }

    /// The first time the curve may have a value since the last restart.
    pub fn curve_start(&self) -> Option<Epoch> {
        self.track.as_ref().map(|t| t.time_of(t.curve_from))
    }

    /// Windows kept for the next calls.
    pub fn windows_kept(&self) -> usize {
        self.track.as_ref().map_or(0, |t| t.windows.len())
    }

    /// Forgets everything: the next call starts afresh.
    pub fn reset(&mut self) {
        self.track = None;
    }
}

/// What one [`PhaseNet::pick_stream`] call did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamOutput {
    /// The picks committed by this call, by time.
    pub picks: Vec<Pick>,
    /// Windows run through the model.
    pub windows: usize,
    /// The span committed by this call, `[from, to)` epoch s.
    pub committed: Option<(Epoch, Epoch)>,
    /// How often the call started over: the first call, a gap, time going
    /// backwards, a rate change.
    pub restarts: usize,
}

#[derive(Clone, Debug)]
struct Track {
    /// Time of the raw sample model sample 0 sits on (the restart's first).
    anchor: Epoch,
    /// The input rate.
    rate: f64,
    /// The model grid's rate (100, or the input's when within 1e-6 of it).
    mrate: f64,
    resampled: bool,
    /// Raw samples per step of the lattice preprocessing starts on, so that
    /// every window's resampled grid is the same grid.
    lattice: i64,
    /// The first grid window of this track.
    k_first: i64,
    /// The first model sample the curve can have.
    curve_from: i64,
    /// The first model sample not committed.
    commit_from: i64,
    /// Raw index of the last sample seen by the previous call.
    seen_to: i64,
    /// Predictions of the windows run, by grid index.
    windows: BTreeMap<i64, Window>,
}

#[derive(Clone, Debug)]
struct Window {
    /// Model index of its first sample.
    g0: i64,
    p: Vec<f32>,
    s: Vec<f32>,
}

impl Track {
    fn time_of(&self, g: i64) -> Epoch {
        self.anchor + g as f64 / self.mrate
    }

    /// The model sample nearest `t`.
    fn g_of(&self, t: Epoch) -> i64 {
        ((t - self.anchor) * self.mrate).round() as i64
    }

    /// The raw position of `t` (fractional).
    fn j_of(&self, t: Epoch) -> f64 {
        (t - self.anchor) * self.rate
    }

    /// The raw index of `seg`'s first sample, when it lies on this track's
    /// sample grid.
    fn j0(&self, seg: &Segment3) -> Option<i64> {
        let j = self.j_of(seg.start);
        (j.is_finite() && (j - j.round()).abs() <= GRID_TOL).then(|| j.round() as i64)
    }
}

/// The smallest number of raw samples spanning a whole number of model
/// samples (1 at 100 Hz, 2 at 40 Hz), within 1000.
fn lattice(rate: f64, mrate: f64) -> i64 {
    (1..=1000)
        .find(|&l| {
            let m = l as f64 * mrate / rate;
            (m - m.round()).abs() < 1e-6
        })
        .unwrap_or(1)
}

impl PhaseNet {
    /// The grid stride, s (15.01 at the defaults).
    pub fn grid_stride_s(&self) -> f64 {
        (self.window_len() - self.config().overlap) as f64 / Self::RATE
    }

    /// When a pick at `t` can be committed by [`pick_stream`]
    /// (Self::pick_stream) on continuous data: the end of the grid window
    /// starting at `floor(t/D)·D`, plus [`STREAM_COMMIT_TAIL_S`] (one model
    /// sample of rounding aside).
    pub fn stream_commit_time(&self, t: Epoch) -> Epoch {
        let d = self.grid_stride_s();
        (t / d).floor() * d + (self.window_len() - 1) as f64 / Self::RATE + STREAM_COMMIT_TAIL_S
    }

    /// Picks the part of `tc` (one instrument's live data, gaps as NaN) that
    /// can now be committed, given `state` from the previous calls; see the
    /// [module docs](crate::stream). `on_start` is called once before the
    /// first window this call runs, `on_progress` after each window with the
    /// time of its last sample (increasing within a call).
    ///
    /// Errors only on unusable input (a rate below 20 Hz, components at
    /// different rates) or a model failure; after a model failure the next
    /// call starts afresh.
    pub fn pick_stream(
        &self,
        state: &mut StreamState,
        tc: &ThreeComponent,
        on_start: &dyn Fn(),
        on_progress: &dyn Fn(Epoch),
    ) -> Result<StreamOutput> {
        let aligned = align(tc, Self::MIN_RATE)?;
        let resampled = !same_rate(aligned.rate, Self::RATE);
        let mrate = if resampled { Self::RATE } else { aligned.rate };
        let horiz = tc.horizontals();
        let mut out = StreamOutput::default();
        let segs = &aligned.segments;
        if segs.is_empty() {
            return Ok(out);
        }
        let start = |seg: &Segment3, min_commit: Option<Epoch>| -> Track {
            self.start_track(seg, aligned.rate, mrate, resampled, min_commit)
        };
        let seg_end = |s: &Segment3| s.start + (s.len() - 1) as f64 / aligned.rate;
        // Where to go on: when the data end before the commit point (or,
        // with nothing committed yet, before what the last call saw), time
        // went backwards: everything again. Else the segment holding the
        // pre-roll before the commit point through what the last call saw;
        // else the first data past the commit point (a gap). (A component
        // that arrives late may pull the common end back a little: that is
        // not time going backwards while the commit point is still covered.)
        let newest = segs.iter().map(seg_end).fold(f64::NEG_INFINITY, f64::max);
        let old = state.track.take().filter(|t| {
            let seen = t.anchor + t.seen_to as f64 / t.rate;
            let back_to = t.time_of(t.commit_from).min(seen);
            same_rate(t.rate, aligned.rate)
                && t.resampled == resampled
                && newest >= back_to - GRID_TOL / t.rate
        });
        let (mut i, mut track) = match old {
            Some(t) => match self.continuing(&t, segs) {
                Some(i) => (i, t),
                None => {
                    out.restarts += 1;
                    let at = t.time_of(t.commit_from);
                    let i = segs
                        .iter()
                        .position(|s| seg_end(s) > at)
                        .unwrap_or(segs.len() - 1);
                    (i, start(&segs[i], Some(at)))
                }
            },
            None => {
                out.restarts += 1;
                (0, start(&segs[0], None))
            }
        };
        let started = std::cell::Cell::new(false);
        let begin = || {
            if !started.replace(true) {
                on_start();
            }
        };
        loop {
            let seg = &segs[i];
            if !self.advance(&mut track, tc, seg, horiz, &begin, on_progress, &mut out)? {
                // A window to run lacks its pre-roll (a hole before the
                // commit point): start over on this segment from there.
                track = start(seg, Some(track.time_of(track.commit_from)));
                out.restarts += 1;
                self.advance(&mut track, tc, seg, horiz, &begin, on_progress, &mut out)?;
            }
            if i + 1 >= segs.len() {
                break;
            }
            i += 1;
            track = start(&segs[i], Some(track.time_of(track.commit_from)));
            out.restarts += 1;
        }
        if let Some(j0) = track.j0(&segs[i]) {
            track.seen_to = j0 + segs[i].len() as i64 - 1;
        }
        out.picks
            .sort_by(|a, b| a.time.total_cmp(&b.time).then(a.phase.cmp(&b.phase)));
        state.track = Some(track);
        Ok(out)
    }

    /// A track anchored at `seg`'s first sample: its first window is the
    /// first grid window whose pre-roll lies in `seg`, and nothing before
    /// `min_commit` is committed again.
    fn start_track(
        &self,
        seg: &Segment3,
        rate: f64,
        mrate: f64,
        resampled: bool,
        min_commit: Option<Epoch>,
    ) -> Track {
        let mut t = Track {
            anchor: seg.start,
            rate,
            mrate,
            resampled,
            lattice: lattice(rate, mrate),
            k_first: 0,
            curve_from: 0,
            commit_from: 0,
            seen_to: seg.len() as i64 - 1,
            windows: BTreeMap::new(),
        };
        let d = self.grid_stride_s();
        let mut k = ((seg.start + STREAM_PREROLL_S) / d).ceil() as i64;
        for _ in 0..4 {
            if self.preroll_start(&t, k) >= 0 {
                break;
            }
            k += 1;
        }
        for _ in 0..4 {
            if self.preroll_start(&t, k - 1) < 0 {
                break;
            }
            k -= 1;
        }
        let g = t.g_of(k as f64 * d);
        t.k_first = k;
        t.curve_from = g + self.config().blinding as i64;
        t.commit_from = g;
        if let Some(m) = min_commit {
            let gm = ((m - t.anchor) * mrate - GRID_TOL).ceil() as i64;
            t.commit_from = t.commit_from.max(gm);
        }
        t
    }

    /// The segment holding the pre-roll before `t`'s commit point (not
    /// before its anchor) through the commit point or, when the last call saw
    /// less, through what it saw.
    fn continuing(&self, t: &Track, segs: &[Segment3]) -> Option<usize> {
        let tc = t.time_of(t.commit_from);
        // A second of slack: the commit point sits up to half a model sample
        // off the grid time its pre-roll was counted from.
        let from = (t.j_of(tc - STREAM_PREROLL_S + 1.0).floor() as i64).max(0);
        let to = ((t.j_of(tc) - GRID_TOL).ceil() as i64).min(t.seen_to);
        segs.iter().position(|s| {
            t.j0(s)
                .is_some_and(|j0| j0 <= from && j0 + s.len() as i64 > to)
        })
    }

    /// Raw index (from the anchor) where window `k`'s preprocessing starts:
    /// the last lattice point at or before `k·D − 20 s`.
    fn preroll_start(&self, t: &Track, k: i64) -> i64 {
        let x = t.j_of(k as f64 * self.grid_stride_s() - STREAM_PREROLL_S) / t.lattice as f64;
        (x + 1e-9).floor() as i64 * t.lattice
    }

    /// Raw index (from the anchor) of the last sample window `k` reads.
    fn window_end(&self, t: &Track, g0: i64) -> i64 {
        let last = g0 + self.window_len() as i64 - 1;
        if t.resampled {
            (t.j_of(t.time_of(last) + RESAMPLE_MARGIN_S) - 1e-9).ceil() as i64
        } else {
            last
        }
    }

    /// Commits what `seg` allows. `false` when a window that has to be run
    /// lacks its pre-roll in `seg`.
    #[allow(clippy::too_many_arguments)]
    fn advance(
        &self,
        t: &mut Track,
        tc: &ThreeComponent,
        seg: &Segment3,
        horiz: Horizontals,
        begin: &dyn Fn(),
        on_progress: &dyn Fn(Epoch),
        out: &mut StreamOutput,
    ) -> Result<bool> {
        let Some(j0) = t.j0(seg) else {
            return Ok(true);
        };
        let d = self.grid_stride_s();
        let w = self.window_len() as i64;
        let blind = self.config().blinding as i64;
        let seg_last = j0 + seg.len() as i64 - 1;
        // The last window followed by the commit tail within the segment.
        let fits = |k: i64| {
            let g0 = t.g_of(k as f64 * d);
            let need = t.j_of(t.time_of(g0 + w - 1) + STREAM_COMMIT_TAIL_S);
            (need - GRID_TOL).ceil() as i64 <= seg_last
        };
        let seg_end = seg.start + (seg.len() - 1) as f64 / t.rate;
        let mut k_max =
            ((seg_end - (w - 1) as f64 / Self::RATE - STREAM_COMMIT_TAIL_S) / d).floor() as i64 + 1;
        while k_max >= t.k_first && !fits(k_max) {
            k_max -= 1;
        }
        if k_max < t.k_first {
            return Ok(true);
        }
        let g_commit = t.g_of((k_max + 1) as f64 * d);
        if g_commit <= t.commit_from {
            return Ok(true);
        }
        let reach = (STREAM_WIDTH_REACH_S * t.mrate).round() as i64;
        // The curve from `reach` before the commit point (for the peaks'
        // widths), but not before the track's first value; the commit point
        // itself may lie before that, in the first window's blinded start.
        let lo = t.commit_from.min(t.curve_from.max(t.commit_from - reach));
        // Samples before the next window's unblinded part have all their
        // windows.
        let hi = g_commit + blind;
        for k in t.k_first..=k_max {
            let g0 = t.g_of(k as f64 * d);
            if g0 + w - blind <= lo || g0 + blind >= hi || t.windows.contains_key(&k) {
                continue;
            }
            let js = self.preroll_start(t, k);
            let je = self.window_end(t, g0);
            if js < j0 {
                return Ok(false);
            }
            let (ls, le) = ((js - j0) as usize, (je - j0) as usize);
            let m_s = (js as f64 * t.mrate / t.rate).round() as i64;
            let off = (g0 - m_s) as usize;
            let raw = [&seg.z[ls..=le], &seg.n[ls..=le], &seg.e[ls..=le]];
            let Some(prep) = self.prepare_span(raw, t.rate, t.resampled, horiz, off + w as usize)
            else {
                return Ok(false);
            };
            begin();
            let mut input = Vec::with_capacity(3 * w as usize);
            for comp in &prep {
                input.extend_from_slice(&comp[off..off + w as usize]);
            }
            let pred = self.infer(&input, 1)?;
            let wu = w as usize;
            t.windows.insert(
                k,
                Window {
                    g0,
                    p: pred[..wu].to_vec(),
                    s: pred[wu..2 * wu].to_vec(),
                },
            );
            out.windows += 1;
            on_progress(t.time_of(g0 + w - 1));
        }
        // The stacked curves over [lo, hi).
        let n = (hi - lo) as usize;
        let mut sum_p = vec![0.0f64; n];
        let mut sum_s = vec![0.0f64; n];
        let mut cnt = vec![0u32; n];
        for win in t.windows.values() {
            for i in blind..w - blind {
                let g = win.g0 + i;
                if g < lo || g >= hi {
                    continue;
                }
                let (x, iu) = ((g - lo) as usize, i as usize);
                let (vp, vs) = (f64::from(win.p[iu]), f64::from(win.s[iu]));
                match self.config().stacking {
                    Stacking::Avg => {
                        sum_p[x] += vp;
                        sum_s[x] += vs;
                        cnt[x] += 1;
                    }
                    Stacking::Max => {
                        sum_p[x] = sum_p[x].max(vp);
                        sum_s[x] = sum_s[x].max(vs);
                        cnt[x] = 1;
                    }
                }
            }
        }
        for ((p, s), &c) in sum_p.iter_mut().zip(sum_s.iter_mut()).zip(&cnt) {
            if c == 0 {
                *p = f64::NAN;
                *s = f64::NAN;
            } else {
                *p /= f64::from(c);
                *s /= f64::from(c);
            }
        }
        // Runs from the commit point, trigger off there; the commit point
        // pulled back before any run not closed (or whose peak is too close
        // to it for the S-near-P rule).
        let from = (t.commit_from - lo) as usize;
        let curves = self.phase_curves(&sum_p, &sum_s, horiz);
        let runs: Vec<Vec<(usize, Option<usize>)>> = curves
            .iter()
            .map(|(_, curve, thr)| runs_from(curve, from, *thr))
            .collect();
        let margin = if self.config().s_near_p_s > 0.0 {
            self.config().s_near_p_s * t.mrate
        } else {
            f64::NEG_INFINITY
        };
        let mut c = (g_commit - lo) as usize;
        loop {
            let mut next = c;
            for ((_, curve, _), rs) in curves.iter().zip(&runs) {
                for &(on, off) in rs {
                    if on >= next {
                        continue;
                    }
                    let pending = match off {
                        None => true,
                        Some(f) => {
                            f >= next
                                || peak_of(curve, on, f)
                                    .is_some_and(|pk| pk.idx + margin >= next as f64)
                        }
                    };
                    if pending {
                        next = on;
                    }
                }
            }
            if next == c {
                break;
            }
            c = next;
        }
        let mut found = Vec::new();
        for ((phase, curve, _), rs) in curves.iter().zip(&runs) {
            for &(on, off) in rs {
                let Some(f) = off.filter(|_| on < c) else {
                    continue;
                };
                let Some(pk) = peak_of(curve, on, f) else {
                    continue;
                };
                let width_from = pk.sample.saturating_sub(reach as usize);
                let width = half_width_from(curve, pk.sample, width_from).unwrap_or(1.0);
                found.push(Candidate {
                    phase: *phase,
                    time: t.anchor + (lo as f64 + pk.idx) / t.mrate,
                    prob: pk.prob,
                    uncertainty: (width / t.mrate).max(0.01),
                });
            }
        }
        self.finish_picks(tc, seg, t.rate, horiz, found, &mut out.picks);
        let new_commit = lo + c as i64;
        if new_commit > t.commit_from {
            let span = (t.time_of(t.commit_from), t.time_of(new_commit));
            out.committed = Some(match out.committed {
                Some((a, _)) => (a, span.1),
                None => span,
            });
            t.commit_from = new_commit;
        }
        let keep_from = t.curve_from.max(t.commit_from - reach);
        t.windows.retain(|_, win| win.g0 + w - blind > keep_from);
        Ok(true)
    }
}
