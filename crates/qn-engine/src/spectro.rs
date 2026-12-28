//! Spectrogram columns for one viewport row.
//!
//! By default each Hann window spans [`DEFAULT_SPECTRO_WINDOW_S`] (5.0 s) of
//! samples (`nperseg = round(window_s * rate)`, clamped to `[8, 4096]`),
//! zero-padded to `nfft = next_pow2(nperseg)` in `[32, 4096]`.
//! `w = nperseg / rate` and `bins = nfft / 2` (DC dropped), so bin `j` sits at
//! `(j + 1) · rate / nfft` and the top bin is Nyquist. `f_max = rate / 2`.
//!
//! Column `k` covers `[k·dt, (k+1)·dt)` on the absolute grid. `dt` is the
//! smallest power of two, in seconds, that is at least `max(span / 1024, w / 8)`,
//! held through ±10 % of zoom ([`stable_spectro_dt`]).
//!
//! Each column averages the power of Hann windows hopping at most `w / 2`
//! across it (Welch), demeaned per window, as a one-sided PSD density in dB
//! (`10·log10`, units² / Hz): the scaling of
//! `scipy.signal.spectrogram(scaling="density")` and of ObsPy's spectrogram
//! (matplotlib `specgram`). A window needs `nperseg` finite samples from one
//! stitched run (clock-tear seams joined, see
//! [`qn_core::STITCH_TOLERANCE_SAMPLES`]); a column with fewer than
//! half of its windows is a gap (`NaN`).

use qn_core::{Epoch, TraceBuffer};
use qn_dsp::spectrum::RfftScratch;
use qn_dsp::window::Window;

use crate::frame::FreqTick;
use crate::memory::list_bytes;
use crate::pyramid::{Coverage, StitchedRun, stitched_runs};
use crate::time_axis::TimeView;

/// Default spectrogram STFT window duration in seconds.
pub const DEFAULT_SPECTRO_WINDOW_S: f64 = 5.0;
/// Minimum supported spectrogram STFT window duration in seconds.
pub const MIN_SPECTRO_WINDOW_S: f64 = 0.25;
/// Maximum supported spectrogram STFT window duration in seconds.
pub const MAX_SPECTRO_WINDOW_S: f64 = 64.0;

/// Sanitizes an optional spectrogram window duration to `[MIN_SPECTRO_WINDOW_S, MAX_SPECTRO_WINDOW_S]`.
pub(crate) fn normalize_spectro_window_s(window_s: Option<f64>) -> f64 {
    match window_s {
        Some(v) if v.is_finite() && v > 0.0 => v.clamp(MIN_SPECTRO_WINDOW_S, MAX_SPECTRO_WINDOW_S),
        _ => DEFAULT_SPECTRO_WINDOW_S,
    }
}

/// Returns `(nperseg, nfft)` for a spectrogram at `rate` Hz with window duration `window_s` s.
///
/// `nperseg` matches the requested time duration (`round(window_s * rate)`,
/// clamped to `[8, 4096]`), and `nfft` is the next power of two in `[32, 4096]`
/// so `bins = nfft / 2` is always even and within WebGL2 texture limits.
pub(crate) fn spectro_window_sizes(rate: f64, window_s: f64) -> (usize, usize) {
    let w_s = normalize_spectro_window_s(Some(window_s));
    let nperseg = (w_s * rate).round().clamp(8.0, 4096.0) as usize;
    let nfft = nperseg.next_power_of_two().clamp(32, 4096);
    (nperseg, nfft)
}

/// How many samples go into one Hann window at `rate` (used by spectra XY rows).
pub(crate) fn nfft_for_rate(rate: f64) -> usize {
    if rate <= 25.0 {
        128
    } else if rate <= 60.0 {
        256
    } else {
        512
    }
}

/// The narrowest column a view of `span` seconds and a window of `w` seconds
/// wants: about 1024 columns, and no narrower than an eighth of a window.
fn min_column_dt(span: f64, w: f64) -> f64 {
    let from_span = if span.is_finite() && span > 0.0 {
        span / 1024.0
    } else {
        0.0
    };
    let from_window = if w.is_finite() && w > 0.0 {
        w / 8.0
    } else {
        0.0
    };
    from_span.max(from_window)
}

/// Column width for a view of `span` seconds and a window of `w` seconds.
pub(crate) fn spectro_dt(span: f64, w: f64) -> f64 {
    let min = min_column_dt(span, w);
    if min <= 0.0 {
        1.0
    } else {
        next_pow2_seconds(min)
    }
}

/// Relative slack of [`stable_spectro_dt`].
const DT_HYSTERESIS: f64 = 0.1;

/// [`spectro_dt`], but `previous` stays while the span is within 10 % of the
/// band that chose it, so a zoom hovering at a power-of-two threshold does
/// not flip the column width (and the time resolution) by 2× back and forth.
pub(crate) fn stable_spectro_dt(span: f64, w: f64, previous: Option<f64>) -> f64 {
    let dt = spectro_dt(span, w);
    let Some(prev) = previous.filter(|p| p.is_finite() && *p > 0.0) else {
        return dt;
    };
    let min = min_column_dt(span, w);
    if min <= prev * (1.0 + DT_HYSTERESIS) && min > prev * 0.5 / (1.0 + DT_HYSTERESIS) {
        prev
    } else {
        dt
    }
}

pub(crate) fn next_pow2_seconds(min: f64) -> f64 {
    let exp = min.log2().ceil() as i32;
    let mut dt = 2.0_f64.powi(exp);
    let half = dt * 0.5;
    if half > 0.0 && half + 1e-9 >= min {
        dt = half;
    }
    if dt < min {
        dt *= 2.0;
    }
    dt
}

/// 1-2-5 ticks in `(0, f_max]`, between three and five of them when that many exist.
pub(crate) fn freq_ticks(f_max: f64) -> Vec<FreqTick> {
    if !(f_max.is_finite() && f_max > 0.0) {
        return Vec::new();
    }
    let exp0 = f_max.log10().floor() as i32 - 2;
    let mut ladder = Vec::new();
    for exp in exp0..=exp0 + 6 {
        for &step in &[1.0_f64, 2.0, 5.0] {
            let mut f = step * 10.0_f64.powi(exp);
            if !f.is_finite() || f <= 0.0 {
                continue;
            }
            if (f - f_max).abs() <= 1e-6 * f_max.max(1.0) {
                f = f_max;
            }
            if f > f_max {
                continue;
            }
            if ladder
                .last()
                .is_none_or(|prev: &f64| (f - prev).abs() > 1e-9)
            {
                ladder.push(f);
            }
        }
    }
    if ladder.len() > 5 {
        ladder.drain(0..ladder.len() - 5);
    }
    ladder
        .into_iter()
        .map(|f| FreqTick {
            label: freq_label(f),
            f,
        })
        .collect()
}

/// Frequency ticks spanning `[f_min, f_max]`. When `f_min == 0` this matches
/// [`freq_ticks`]; when `f_min > 0` (high-pass / band-pass display filter),
/// ticks stay strictly within `[f_min, f_max]` and always include both edges.
pub(crate) fn freq_ticks_range(f_min: f64, f_max: f64) -> Vec<FreqTick> {
    if !(f_max.is_finite() && f_max > 0.0) {
        return Vec::new();
    }
    if !f_min.is_finite() || f_min <= 0.0 {
        return freq_ticks(f_max);
    }
    if f_min >= f_max {
        return vec![FreqTick {
            label: freq_label(f_max),
            f: f_max,
        }];
    }
    let eps = 1e-6 * f_max.max(1.0);
    let exp0 = f_min.log10().floor() as i32 - 1;
    let exp1 = f_max.log10().ceil() as i32 + 1;
    let mut ladder = Vec::new();
    for exp in exp0..=exp1 {
        for &step in &[1.0_f64, 2.0, 5.0] {
            let mut f = step * 10.0_f64.powi(exp);
            if !f.is_finite() || f <= 0.0 {
                continue;
            }
            if (f - f_min).abs() <= eps {
                f = f_min;
            }
            if (f - f_max).abs() <= eps {
                f = f_max;
            }
            if f < f_min - eps || f > f_max + eps {
                continue;
            }
            if ladder
                .last()
                .is_none_or(|prev: &f64| (f - prev).abs() > 1e-9)
            {
                ladder.push(f);
            }
        }
    }
    if ladder
        .first()
        .is_none_or(|&first| (first - f_min).abs() > eps)
    {
        ladder.insert(0, f_min);
    }
    if ladder.last().is_none_or(|&last| (last - f_max).abs() > eps) {
        ladder.push(f_max);
    }
    if ladder.len() > 5 {
        let low = ladder[0];
        let keep_from = ladder.len() - 4;
        let mut trimmed = Vec::with_capacity(5);
        trimmed.push(low);
        trimmed.extend_from_slice(&ladder[keep_from..]);
        ladder = trimmed;
    }
    ladder
        .into_iter()
        .map(|f| FreqTick {
            label: freq_label(f),
            f,
        })
        .collect()
}

/// Displayed frequency band `[f_min, f_max]` for a spectrogram at `rate` Hz.
pub(crate) fn display_freq_range(rate: f64, band: Option<qn_dsp::butter::Band>) -> (f64, f64) {
    let nyq = rate / 2.0;
    if !(nyq.is_finite() && nyq > 0.0) {
        return (0.0, 0.0);
    }
    use qn_dsp::butter::Band;
    let (lo, hi) = match band {
        None | Some(Band::Bandstop(_, _)) => (0.0, nyq),
        Some(Band::Highpass(lo)) => (lo.clamp(0.0, nyq), nyq),
        Some(Band::Lowpass(hi)) => (0.0, hi.clamp(0.0, nyq)),
        Some(Band::Bandpass(lo, hi)) => (lo.clamp(0.0, nyq), hi.clamp(0.0, nyq)),
    };
    if hi > lo + 1e-9 { (lo, hi) } else { (0.0, nyq) }
}

fn freq_label(f: f64) -> String {
    if (f - f.round()).abs() < 1e-6 && f.abs() < 1.0e12 {
        (f.round() as i64).to_string()
    } else {
        let mut text = format!("{f:.4}");
        while text.contains('.') && (text.ends_with('0') || text.ends_with('.')) {
            text.pop();
        }
        text
    }
}

/// Keep `(prev_min, prev_max)` while both new edges are within ±3 dB of it.
fn hold_db(prev: Option<(f32, f32)>, new_min: f32, new_max: f32) -> (f32, f32) {
    if !new_min.is_finite() || !new_max.is_finite() {
        return prev.unwrap_or((0.0, 1.0));
    }
    if let Some((lo, hi)) = prev
        && (new_min - lo).abs() <= 3.0
        && (new_max - hi).abs() <= 3.0
    {
        return (lo, hi);
    }
    (new_min, new_max)
}

/// The percentiles the dB range runs between.
const DB_PERCENTILES: [f64; 2] = [0.05, 0.995];

/// Where percentile `p` of `n > 0` sorted values lies: the ranks on its two
/// sides and the weight of the upper one.
fn percentile_ranks(n: usize, p: f64) -> (usize, usize, f32) {
    let x = p.clamp(0.0, 1.0) * (n - 1) as f64;
    let i = x.floor() as usize;
    (i, (i + 1).min(n - 1), (x - i as f64) as f32)
}

/// Whether [`hold_db`] is certain to keep `held` for the percentiles of the
/// finite values in `columns`. Counting the values near each edge answers
/// that without finding the percentiles, in one pass with no copy. `false`
/// decides nothing.
fn range_holds<'a>(columns: impl Iterator<Item = &'a [f32]>, held: (f32, f32)) -> bool {
    // Inside the 3 dB by more than `f32` can round at any level a column holds.
    const REACH: f32 = 2.99;
    let edges = [held.0, held.1].map(|db| (db - REACH, db + REACH));
    let mut n = 0u32;
    let mut below = [0u32; 2];
    let mut up_to = [0u32; 2];
    for &v in columns.flatten() {
        let finite = v.is_finite();
        n += u32::from(finite);
        for (e, &(lo, hi)) in edges.iter().enumerate() {
            below[e] += u32::from(finite & (v < lo));
            up_to[e] += u32::from(finite & (v <= hi));
        }
    }
    n > 0
        && DB_PERCENTILES.iter().enumerate().all(|(e, &p)| {
            let (i, j, _) = percentile_ranks(n as usize, p);
            below[e] as usize <= i && up_to[e] as usize > j
        })
}

/// Exact linear-interpolated percentile via O(N) partial selection (bit-exact
/// with sorting and indexing, without O(N log N) full sort).
fn percentile_select(values: &mut [f32], p: f64) -> f32 {
    if values.is_empty() {
        return f32::NAN;
    }
    let (i, j, frac) = percentile_ranks(values.len(), p);
    let (_, &mut vi, right) = values.select_nth_unstable_by(i, f32::total_cmp);
    let vj = if j == i {
        vi
    } else {
        right.iter().copied().fold(f32::INFINITY, f32::min)
    };
    vi * (1.0 - frac) + vj * frac
}

/// Whether this row's spectrogram bytes go out with the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PayloadChoice {
    /// The whole grid: the viewport spec changed, or the page holds no grid
    /// of this layout.
    Send,
    /// Only columns `[k0, k0 + cols)`, the ones that changed since the last
    /// payload. The page holds every other column of the same layout.
    Patch { k0: i64, cols: u32 },
    /// Content changed, but a payload went out less than 0.5 s ago.
    Defer,
    /// Nothing new to send.
    Skip,
}

/// Where a grid sits: its first column, its columns and bins, and the column
/// width. A patch applies only to a grid of the same layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GridLayout {
    pub k0: i64,
    pub cols: u32,
    pub bins: u32,
    pub dt: f64,
}

/// One draw of the cached grid, without the sample array.
/// The samples stay on [`SpectroCache`] and are copied only when a frame sends them.
#[derive(Clone, Debug)]
pub(crate) struct SpectroGrid {
    pub k0: i64,
    pub dt: f64,
    /// Cached columns, `(k1 - k0)`.
    pub cols: u32,
    pub bins: u32,
    pub f_min: f64,
    pub f_max: f64,
    pub f_nyq: f64,
    pub db_min: f32,
    pub db_max: f32,
    pub freq_ticks: Vec<FreqTick>,
    pub recomputed: usize,
}

/// Columns kept for one spectrogram row, wider than the view by a quarter.
#[derive(Debug)]
pub(crate) struct SpectroCache {
    dt: f64,
    rate: f64,
    nperseg: usize,
    nfft: usize,
    band: Option<crate::viewport::DisplayBand>,
    k0: i64,
    k1: i64,
    values: Vec<f32>,
    hann: Vec<f64>,
    generation: u64,
    sent_generation: u64,
    payload_at: Option<Epoch>,
    /// Columns `[lo, hi)` written since the last payload went out.
    dirty: Option<(i64, i64)>,
    /// Layout of the grid the last payload left on the page. `None` until a
    /// whole grid goes out, and again once the cache moves or a frame goes out
    /// without a grid it could carry: the next payload is whole.
    sent: Option<GridLayout>,
    db: Option<(f32, f32)>,
    db_key: Option<(i64, i64, u64)>,
    fft: FftSlot,
    /// Reused for the dB percentiles.
    db_scratch: Vec<f32>,
    /// The buffer layout of the last update, so removed samples blank their
    /// columns even though no insert range names them.
    coverage: Coverage,
    #[cfg(test)]
    recomputed_ks: Vec<i64>,
}

impl SpectroCache {
    /// The bytes its columns and workspace take.
    pub(crate) fn bytes(&self) -> usize {
        list_bytes(&self.values) + list_bytes(&self.hann) + list_bytes(&self.db_scratch)
    }

    pub(crate) fn new() -> Self {
        Self {
            dt: 0.0,
            rate: 0.0,
            nperseg: 0,
            nfft: 0,
            band: None,
            k0: 0,
            k1: 0,
            values: Vec::new(),
            hann: Vec::new(),
            generation: 0,
            sent_generation: 0,
            payload_at: None,
            dirty: None,
            sent: None,
            db: None,
            db_key: None,
            fft: FftSlot::default(),
            db_scratch: Vec::new(),
            coverage: Coverage::default(),
            #[cfg(test)]
            recomputed_ks: Vec::new(),
        }
    }

    /// Recomputes columns the view no longer covers, and columns touched by `ranges`.
    #[cfg(test)]
    pub(crate) fn update(
        &mut self,
        buf: &TraceBuffer,
        view: TimeView,
        now: Epoch,
        ranges: &[(Epoch, Epoch)],
    ) -> SpectroGrid {
        self.update_filtered(buf, view, now, ranges, None, DEFAULT_SPECTRO_WINDOW_S)
    }

    /// Recomputes columns the view no longer covers, and columns touched by `ranges`,
    /// optionally applying the display Butterworth `band` before the STFT and using
    /// `window_s` seconds per Hann window.
    pub(crate) fn update_filtered(
        &mut self,
        buf: &TraceBuffer,
        view: TimeView,
        now: Epoch,
        ranges: &[(Epoch, Epoch)],
        band: Option<crate::viewport::DisplayBand>,
        window_s: f64,
    ) -> SpectroGrid {
        self.update_with_dt(buf, view, now, ranges, band, window_s, None)
    }

    /// Like [`Self::update_filtered`], with an optional explicit column width `dt_override`
    /// (used by multi-line spectrogram helicorders so resolution tracks one line rather than
    /// the entire 6–24 hour span).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update_with_dt(
        &mut self,
        buf: &TraceBuffer,
        view: TimeView,
        now: Epoch,
        ranges: &[(Epoch, Epoch)],
        band: Option<crate::viewport::DisplayBand>,
        window_s: f64,
        dt_override: Option<f64>,
    ) -> SpectroGrid {
        let Some(rate) = buf.rate().filter(|rate| rate.is_finite() && *rate > 0.0) else {
            return self.blank();
        };
        let (nperseg, nfft) = spectro_window_sizes(rate, window_s);
        let bins = nfft / 2;
        let w = nperseg as f64 / rate;
        let dt = match dt_override.filter(|d| d.is_finite() && *d > 0.0) {
            Some(forced) => forced,
            None => {
                let previous = (self.nperseg == nperseg
                    && self.nfft == nfft
                    && (self.rate - rate).abs() <= 1e-9
                    && self.dt > 0.0)
                    .then_some(self.dt);
                stable_spectro_dt(view.span(), w, previous)
            }
        };
        let (vk0, vk1) = view_keys(dt, view.t0, view.t1);
        let width = (vk1 - vk0).max(1);
        let pad = if dt_override.is_some() {
            (width / 16).min(64)
        } else {
            width / 4
        };
        let pk0 = vk0.saturating_sub(pad);
        let pk1 = vk1.saturating_add(pad);

        let (moved, mut todo) = self.retarget(vk0, vk1, pk0, pk1, dt, rate, nperseg, nfft, band);
        let removed = self.coverage.update(buf);
        if !ranges.is_empty() || !removed.is_empty() {
            todo.extend(columns_touching(self.k0, self.k1, dt, w, ranges));
            todo.extend(columns_touching(self.k0, self.k1, dt, w, &removed));
            todo.sort_unstable();
            todo.dedup();
        }
        if !todo.is_empty() {
            self.fill(&todo, buf, now, w);
        }
        if moved || !todo.is_empty() {
            self.generation = self.generation.saturating_add(1);
        }
        if moved {
            self.sent = None;
        }
        self.note_dirty(&todo);
        #[cfg(test)]
        {
            self.recomputed_ks = todo.clone();
        }
        let recomputed = todo.len();
        let nyq = rate / 2.0;
        let (f_min, f_max) = display_freq_range(rate, band.map(|b| b.band));
        let (db_min, db_max) = self.observe_db(vk0, vk1, f_min, f_max);
        SpectroGrid {
            k0: self.k0,
            dt: self.dt,
            cols: self.values.len().checked_div(bins).unwrap_or(0) as u32,
            bins: bins as u32,
            f_min,
            f_max,
            f_nyq: nyq,
            db_min,
            db_max,
            freq_ticks: freq_ticks_range(f_min, f_max),
            recomputed,
        }
    }

    /// Column-major samples, bottom bin first. Copied into a frame only on send.
    pub(crate) fn values(&self) -> &[f32] {
        &self.values
    }

    /// Widens the dirty range over the columns `ks` just wrote.
    fn note_dirty(&mut self, ks: &[i64]) {
        let (Some(&lo), Some(&hi)) = (ks.iter().min(), ks.iter().max()) else {
            return;
        };
        let (lo, hi) = (lo.max(self.k0), hi.saturating_add(1).min(self.k1));
        if lo >= hi {
            return;
        }
        self.dirty = Some(match self.dirty {
            Some((a, b)) => (a.min(lo), b.max(hi)),
            None => (lo, hi),
        });
    }

    /// What this frame sends of the grid drawn at `layout`.
    ///
    /// `force` is a viewport spec change: the whole grid goes out, even inside
    /// the 0.5 s gap. Otherwise a grid whose layout is the one the page holds
    /// sends only the columns written since, and any other sends whole.
    pub(crate) fn payload(&mut self, now: Epoch, force: bool, layout: GridLayout) -> PayloadChoice {
        let changed = self.generation != self.sent_generation || self.sent.is_none();
        if !force && !changed {
            return PayloadChoice::Skip;
        }
        let due = self.payload_at.is_none_or(|sent| now - sent + 1e-6 >= 0.5);
        if !force && !due {
            return PayloadChoice::Defer;
        }
        let end = layout.k0.saturating_add(i64::from(layout.cols));
        let patch = self
            .dirty
            .filter(|&(lo, hi)| {
                !force
                    && self.sent == Some(layout)
                    && layout.k0 <= lo
                    && lo < hi
                    && hi <= end
                    && hi - lo < i64::from(layout.cols)
            })
            .and_then(|(lo, hi)| Some((lo, u32::try_from(hi - lo).ok()?)));
        self.sent_generation = self.generation;
        self.payload_at = Some(now);
        self.sent = Some(layout);
        self.dirty = None;
        match patch {
            Some((k0, cols)) => PayloadChoice::Patch { k0, cols },
            None => PayloadChoice::Send,
        }
    }

    /// A frame went out without this row's grid (it had none to send): the
    /// page may hold none, so the next payload is whole.
    pub(crate) fn forget_sent(&mut self) {
        self.sent = None;
    }

    #[cfg(test)]
    fn generation(&self) -> u64 {
        self.generation
    }

    #[cfg(test)]
    fn recomputed_ks(&self) -> &[i64] {
        &self.recomputed_ks
    }

    fn blank(&self) -> SpectroGrid {
        let (db_min, db_max) = self.db.unwrap_or((0.0, 1.0));
        SpectroGrid {
            k0: 0,
            dt: self.dt,
            cols: 0,
            bins: 0,
            f_min: 0.0,
            f_max: 0.0,
            f_nyq: 0.0,
            db_min,
            db_max,
            freq_ticks: Vec::new(),
            recomputed: 0,
        }
    }

    /// Install `[pk0, pk1)` whenever the visible range `[vk0, vk1)` steps outside
    /// the cached range or the grid parameters change, copying already-valid columns.
    #[allow(clippy::too_many_arguments)]
    fn retarget(
        &mut self,
        vk0: i64,
        vk1: i64,
        pk0: i64,
        pk1: i64,
        dt: f64,
        rate: f64,
        nperseg: usize,
        nfft: usize,
        band: Option<crate::viewport::DisplayBand>,
    ) -> (bool, Vec<i64>) {
        let bins = nfft / 2;
        let band_changed = self.band != band;
        let window_changed = self.nperseg != nperseg || self.nfft != nfft;
        let same =
            !window_changed && self.dt == dt && (self.rate - rate).abs() <= 1e-9 && !band_changed;
        let held = (self.k1 - self.k0).max(0) as usize;
        // Hysteresis: keep the existing padded buffer while the visible span
        // `[vk0, vk1)` remains inside `[self.k0, self.k1)`.
        let inside = same && self.k0 <= vk0 && self.k1 >= vk1 && self.values.len() == held * bins;
        if inside {
            return (false, Vec::new());
        }
        if band_changed || window_changed {
            self.db = None;
            self.db_key = None;
        }
        let cols = (pk1 - pk0).max(0) as usize;
        let mut next = vec![f32::NAN; cols * bins];
        let mut copied_lo = pk0;
        let mut copied_hi = pk0;
        if same && bins > 0 && self.values.len() == held * bins {
            copied_lo = self.k0.max(pk0);
            copied_hi = self.k1.min(pk1);
            for k in copied_lo..copied_hi {
                let src = (k - self.k0) as usize * bins;
                let dst = (k - pk0) as usize * bins;
                next[dst..dst + bins].copy_from_slice(&self.values[src..src + bins]);
            }
        }
        let moved = self.k0 != pk0 || self.k1 != pk1 || !same || self.values.is_empty();
        self.values = next;
        self.k0 = pk0;
        self.k1 = pk1;
        self.dt = dt;
        self.rate = rate;
        self.band = band;
        self.nfft = nfft;
        if self.nperseg != nperseg || self.hann.len() != nperseg {
            self.nperseg = nperseg;
            self.hann = Window::Hann.coefficients(nperseg, true);
        }
        let holes = (pk0..pk1)
            .filter(|k| *k < copied_lo || *k >= copied_hi)
            .collect();
        (moved, holes)
    }

    fn fill(&mut self, ks: &[i64], buf: &TraceBuffer, now: Epoch, w: f64) {
        let bins = self.nfft / 2;
        if bins == 0 || self.nperseg == 0 || self.nperseg > self.nfft || self.dt <= 0.0 {
            return;
        }
        let (Some(&kmin), Some(&kmax)) = (ks.iter().min(), ks.iter().max()) else {
            return;
        };
        let (kmin, kmax) = (kmin.max(self.k0), kmax.min(self.k1 - 1));
        if kmin > kmax {
            return;
        }
        if self.hann.len() != self.nperseg {
            self.hann = Window::Hann.coefficients(self.nperseg, true);
        }
        let sos = self.band.and_then(|display| {
            qn_dsp::butter::butter(display.order, display.band, self.rate)
                .ok()
                .map(|s| (display, s))
        });
        let settle = self.band.map_or(0.0, |display| {
            crate::viewport::filter_settle_s(display.band)
        });
        let tail = self
            .band
            .map_or(0.0, crate::viewport::DisplayBand::tail_settle_s);
        let bin_scale = psd_bin_scale(&self.hann, self.rate, bins);
        let fft = self.fft.get(self.nfft);
        let mut acc = vec![0.0_f64; bins];
        let rate = self.rate;

        // Partition sorted column keys into nearby clusters so simultaneous
        // historical backfill (e.g. 14:00) and live tail updates (e.g. 18:35)
        // never stitch or filter hours of untouched waveform in between.
        let mut sorted: Vec<i64> = ks
            .iter()
            .copied()
            .filter(|&k| k >= self.k0 && k < self.k1)
            .collect();
        if sorted.is_empty() {
            return;
        }
        sorted.sort_unstable();
        sorted.dedup();

        let mut start = 0usize;
        while start < sorted.len() {
            let mut end = start + 1;
            while end < sorted.len() && sorted[end] - sorted[end - 1] <= 32 {
                end += 1;
            }
            let cluster = &sorted[start..end];
            let cmin = cluster[0];
            let cmax = cluster[cluster.len() - 1];
            let q0 = cmin as f64 * self.dt - w - settle - 2.0 / rate;
            let q1 = (cmax + 1) as f64 * self.dt + w + tail + 2.0 / rate;
            let series: Vec<Series<'_>> = stitched_runs(buf, q0, q1)
                .into_iter()
                .filter(|run| (run.rate - rate).abs() <= 1e-6 * rate.max(1.0) && !run.is_empty())
                .map(|run| {
                    let filtered = sos
                        .as_ref()
                        .map(|(display, sos)| filter_run(&run, *display, sos));
                    Series { run, filtered }
                })
                .collect();
            for &k in cluster {
                let dst = (k - self.k0) as usize * bins;
                fill_column_db(
                    &series,
                    k,
                    self.dt,
                    now,
                    rate,
                    &self.hann,
                    &bin_scale,
                    fft,
                    &mut acc,
                    &mut self.values[dst..dst + bins],
                );
            }
            start = end;
        }
    }

    fn observe_db(&mut self, vk0: i64, vk1: i64, f_min: f64, f_max: f64) -> (f32, f32) {
        let key = (vk0, vk1, self.generation);
        if self.db_key == Some(key)
            && let Some(held) = self.db
        {
            return held;
        }
        let bins = if self.nfft == 0 { 0 } else { self.nfft / 2 };
        let (b0, b1) = if bins > 0 && self.rate > 0.0 && f_max > f_min {
            let df = self.rate / self.nfft as f64;
            let lo = if f_min > 0.0 {
                ((f_min / df).ceil() as usize).saturating_sub(1).min(bins)
            } else {
                0
            };
            let hi = ((f_max / df + 1e-9).floor() as usize).min(bins);
            if hi > lo { (lo, hi) } else { (0, bins) }
        } else {
            (0, bins)
        };
        let k_lo = vk0.max(self.k0);
        let k_hi = vk1.min(self.k1);
        let n_cols = (k_hi - k_lo).max(0) as usize;
        // Stride wide multi-line helicorder grids (>1024 cols) to ~512 uniform
        // columns so percentile selection stays sub-millisecond on 2 Hz ticks.
        let step = if n_cols > 1024 {
            (n_cols / 512).max(1)
        } else {
            1
        };
        let columns = (k_lo..k_hi).step_by(step).map(|k| {
            let i = (k - self.k0) as usize * bins;
            &self.values[i + b0..i + b1]
        });
        if let Some(held) = self.db
            && range_holds(columns.clone(), held)
        {
            self.db_key = Some(key);
            return held;
        }
        self.db_scratch.clear();
        self.db_scratch
            .extend(columns.flatten().copied().filter(|v| v.is_finite()));
        let [p_lo, p_hi] = DB_PERCENTILES.map(|p| percentile_select(&mut self.db_scratch, p));
        let held = hold_db(self.db, p_lo, p_hi);
        self.db = Some(held);
        self.db_key = Some(key);
        held
    }
}

fn view_keys(dt: f64, t0: f64, t1: f64) -> (i64, i64) {
    if !(dt.is_finite() && dt > 0.0 && t0.is_finite() && t1.is_finite()) {
        return (0, 0);
    }
    let k0 = (t0 / dt).floor() as i64;
    let k1 = (t1 / dt).floor() as i64;
    (k0, k1.max(k0) + 1)
}

fn columns_touching(k0: i64, k1: i64, dt: f64, w: f64, ranges: &[(f64, f64)]) -> Vec<i64> {
    let mut out = Vec::new();
    if !(dt.is_finite() && dt > 0.0) {
        return out;
    }
    for &(a, b) in ranges {
        if !(a.is_finite() && b.is_finite()) || b <= a {
            continue;
        }
        let d0 = ((a - w) / dt).floor() as i64;
        let d1 = ((b + w) / dt).ceil() as i64;
        out.extend(d0.max(k0)..d1.min(k1));
    }
    out
}

const TEN_OVER_LN10: f64 = 10.0 / std::f64::consts::LN_10;

/// Most FFT windows averaged into one column (spans beyond about a month at
/// 100 Hz); past it the hop grows beyond half a window.
const MAX_SUB_WINDOWS: usize = 512;

/// Floor added before the logarithm so an all-zero window stays finite.
const POWER_FLOOR: f64 = 1e-30;

/// FFT windows per column: the hop is at most half a window, so with a Hann
/// window every sample of the column carries weight (Welch's 50 % overlap)
/// and a short event cannot fall between windows. A column narrower than half
/// a window takes one window at its centre; neighbouring columns overlap.
fn sub_window_count(dt: f64, w: f64) -> usize {
    let n_float = (2.0 * dt / w).ceil();
    if n_float.is_finite() {
        n_float.clamp(1.0, MAX_SUB_WINDOWS as f64) as usize
    } else {
        1
    }
}

/// One-sided PSD scale per bin (DC dropped): `1 / (fs · Σw²)`, doubled for
/// every bin but Nyquist, as `scipy.signal.spectrogram(scaling="density")`
/// and matplotlib's `specgram` (ObsPy) compute it.
fn psd_bin_scale(hann: &[f64], rate: f64, bins: usize) -> Vec<f64> {
    let energy: f64 = hann.iter().map(|w| w * w).sum();
    let scale = if energy > 0.0 && rate > 0.0 {
        1.0 / (rate * energy)
    } else {
        1.0
    };
    (0..bins)
        .map(|j| if j + 1 == bins { scale } else { 2.0 * scale })
        .collect()
}

/// Reused FFT workspace, so a fill allocates nothing per window.
#[derive(Default)]
struct FftSlot(Option<RfftScratch>);

impl std::fmt::Debug for FftSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FftSlot")
    }
}

impl FftSlot {
    fn get(&mut self, nfft: usize) -> &mut RfftScratch {
        if self.0.as_ref().is_some_and(|s| s.nfft() != nfft) {
            self.0 = None;
        }
        self.0.get_or_insert_with(|| RfftScratch::new(nfft))
    }
}

/// Where a column's FFT windows come from: a stitched run, or its
/// display-filtered copy (same indices).
struct Series<'a> {
    run: StitchedRun<'a>,
    filtered: Option<Vec<f64>>,
}

impl Series<'_> {
    /// Loads the window of `out.len()` samples starting nearest `t0`. `false`
    /// when this series does not hold it whole or a sample is not finite.
    fn load_window(&self, t0: Epoch, out: &mut [f64]) -> bool {
        let Some(i0) = self.run.index_near(t0) else {
            return false;
        };
        match &self.filtered {
            None => self.run.copy_f64(i0, out),
            Some(data) => {
                let Some(src) = i0.checked_add(out.len()).and_then(|i1| data.get(i0..i1)) else {
                    return false;
                };
                if !src.iter().all(|v| v.is_finite()) {
                    return false;
                }
                out.copy_from_slice(src);
                true
            }
        }
    }
}

/// The display-filtered copy of `run`. The filter runs across clock-tear
/// seams; each stretch of finite samples is filtered on its own.
fn filter_run(
    run: &StitchedRun<'_>,
    display: crate::viewport::DisplayBand,
    sos: &[qn_dsp::Sos],
) -> Vec<f64> {
    let mut data: Vec<f64> = run.values().map(f64::from).collect();
    display.apply_sos_finite(sos, &mut data);
    data
}

#[allow(clippy::too_many_arguments)]
fn fill_column_db(
    series: &[Series<'_>],
    k: i64,
    dt: f64,
    now: Epoch,
    rate: f64,
    hann: &[f64],
    bin_scale: &[f64],
    fft: &mut RfftScratch,
    acc: &mut [f64],
    out: &mut [f32],
) {
    let start = k as f64 * dt;
    // `hann` spans one window (`nperseg` samples); the FFT zero-pads it to `nfft`.
    let nperseg = hann.len();
    if start >= now || out.is_empty() || rate <= 0.0 || nperseg == 0 || nperseg > fft.nfft() {
        out.fill(f32::NAN);
        return;
    }
    let w = nperseg as f64 / rate;
    let n = sub_window_count(dt, w);
    let step = dt / n as f64;
    acc.fill(0.0);
    let mut count = 0usize;
    for i in 0..n {
        let centre = start + (i as f64 + 0.5) * step;
        let t0 = centre - 0.5 * w;
        let window = &mut fft.input_mut()[..nperseg];
        if !series.iter().any(|s| s.load_window(t0, window)) {
            continue;
        }
        accumulate_power(hann, fft, acc);
        count += 1;
    }
    finalize_db(acc, count, n, bin_scale, out);
}

/// A column is drawn only when at least half of its windows had data;
/// otherwise a little data would paint a mostly empty column.
#[inline]
fn finalize_db(acc: &[f64], count: usize, windows: usize, bin_scale: &[f64], out: &mut [f32]) {
    if count == 0 || count * 2 < windows {
        out.fill(f32::NAN);
        return;
    }
    let inv_count = 1.0 / count as f64;
    for ((dst, &p), &scale) in out.iter_mut().zip(acc).zip(bin_scale) {
        // 10 * log10(x) == (10 / ln(10)) * ln(x)
        *dst = ((p * inv_count * scale + POWER_FLOOR).ln() * TEN_OVER_LN10) as f32;
    }
}

/// Adds the window's periodogram (bins 1..=nfft/2) to `acc`: the first
/// `hann.len()` inputs (the loaded window) are demeaned (scipy
/// `detrend="constant"`) and Hann-weighted, and the rest is zero padding, as
/// `scipy.signal.spectrogram(nperseg=hann.len(), nfft=nfft)`.
fn accumulate_power(hann: &[f64], fft: &mut RfftScratch, acc: &mut [f64]) {
    let (window, padding) = fft.input_mut().split_at_mut(hann.len());
    let mean = window.iter().sum::<f64>() / window.len().max(1) as f64;
    for (x, &w) in window.iter_mut().zip(hann) {
        *x = (*x - mean) * w;
    }
    // The FFT uses its input as scratch, so the padding is cleared every window.
    padding.fill(0.0);
    let spec = fft.process();
    for (sum, bin) in acc.iter_mut().zip(spec.iter().skip(1)) {
        *sum += bin.re * bin.re + bin.im * bin.im;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{Nslc, Trace};

    fn nslc() -> Nslc {
        Nslc::new("TW", "NACB", "", "BHZ")
    }

    fn sine(start: f64, rate: f64, seconds: f64, f0: f64, amp: f64) -> Vec<f32> {
        let n = (seconds * rate).round() as usize;
        (0..n)
            .map(|i| {
                let t = start + i as f64 / rate;
                (amp * (2.0 * std::f64::consts::PI * f0 * t).sin()) as f32
            })
            .collect()
    }

    fn push(buf: &mut TraceBuffer, start: f64, rate: f64, data: Vec<f32>) {
        buf.insert(Trace::new(nslc(), start, rate, data));
    }

    fn zeros(seconds: f64, rate: f64) -> Vec<f32> {
        vec![0.0; (seconds * rate).round() as usize]
    }

    fn column<'a>(values: &'a [f32], grid: &SpectroGrid, k: i64) -> &'a [f32] {
        let bins = grid.bins as usize;
        let i = (k - grid.k0) as usize * bins;
        &values[i..i + bins]
    }

    fn same_bits(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
    }

    fn power_of_two(dt: f64) -> bool {
        dt.is_finite() && dt > 0.0 && {
            let exp = dt.log2().round();
            (dt - 2.0_f64.powf(exp)).abs() < 1e-9 * dt
        }
    }

    fn on_ladder(f: f64) -> bool {
        if !(f.is_finite() && f > 0.0) {
            return false;
        }
        let exp = f.log10().floor();
        let norm = f / 10.0_f64.powf(exp);
        [1.0, 2.0, 5.0, 10.0]
            .iter()
            .any(|step| (norm - step).abs() < 1e-6)
    }

    #[test]
    fn nfft_follows_the_rate_steps() {
        assert_eq!(nfft_for_rate(20.0), 128);
        assert_eq!(nfft_for_rate(25.0), 128);
        assert_eq!(nfft_for_rate(40.0), 256);
        assert_eq!(nfft_for_rate(60.0), 256);
        assert_eq!(nfft_for_rate(100.0), 512);
    }

    #[test]
    fn column_dt_is_a_power_of_two_and_stable_under_a_one_percent_zoom() {
        let w = 512.0 / 100.0;
        let span = 1536.0;
        let dt = spectro_dt(span, w);
        assert!(power_of_two(dt), "{dt}");
        assert!((dt - 2.0).abs() < 1e-12);
        assert!((spectro_dt(span * 1.01, w) - dt).abs() < 1e-12);
        assert!((spectro_dt(span * 0.99, w) - dt).abs() < 1e-12);
        let fine = spectro_dt(10.0, 512.0 / 200.0);
        assert!(power_of_two(fine), "{fine}");
        assert!((fine - 0.5).abs() < 1e-12);
    }

    #[test]
    fn sine_peaks_within_one_bin_and_the_top_bin_is_nyquist() {
        for rate in [20.0, 40.0, 100.0] {
            let f0 = 5.0;
            let (_, nfft) = spectro_window_sizes(rate, DEFAULT_SPECTRO_WINDOW_S);
            let df = rate / nfft as f64;
            let expect = ((f0 / df) - 1.0).round() as isize;
            let mut buf = TraceBuffer::new(Some(10_000.0));
            push(&mut buf, -40.0, rate, sine(-40.0, rate, 120.0, f0, 1.0));
            let mut cache = SpectroCache::new();
            let grid = cache.update(&buf, TimeView { t0: 0.0, t1: 24.0 }, 10_000.0, &[]);
            assert_eq!(grid.bins as usize, nfft / 2, "rate {rate}");
            assert!((grid.f_max - rate / 2.0).abs() < 1e-9, "rate {rate}");
            let top = f64::from(grid.bins) * rate / nfft as f64;
            assert!((top - rate / 2.0).abs() < 1e-9, "rate {rate} top bin {top}");
            if rate == 20.0 || rate == 100.0 {
                let ticks = &grid.freq_ticks;
                assert!(
                    (3..=5).contains(&ticks.len()),
                    "rate {rate} ticks {ticks:?}"
                );
                assert!(
                    ticks
                        .iter()
                        .all(|tick| tick.f > 0.0 && tick.f <= grid.f_max + 1e-9)
                );
                assert!((ticks.last().unwrap().f - grid.f_max).abs() < 1e-6);
            }
            let mut full = 0usize;
            let values = cache.values();
            let cols = values.len() / grid.bins as usize;
            for i in 0..cols {
                let k = grid.k0 + i as i64;
                let col = column(values, &grid, k);
                if col.iter().all(|v| v.is_finite()) {
                    full += 1;
                    let peak = col
                        .iter()
                        .enumerate()
                        .max_by(|a, b| a.1.total_cmp(b.1))
                        .unwrap()
                        .0 as isize;
                    assert!(
                        (peak - expect).abs() <= 1,
                        "rate {rate} column {k} peak {peak} expect {expect}"
                    );
                }
            }
            assert!(full > 0, "rate {rate} produced no full column");
        }
    }

    #[test]
    fn freq_ticks_stay_inside_nyquist_for_20_and_100_hz() {
        for f_max in [10.0, 50.0] {
            let ticks = freq_ticks(f_max);
            assert!(
                (3..=5).contains(&ticks.len()),
                "{f_max} {:?}",
                ticks.iter().map(|tick| tick.f).collect::<Vec<_>>()
            );
            assert!(
                ticks
                    .windows(2)
                    .all(|pair| pair[1].f > pair[0].f && on_ladder(pair[0].f))
            );
            assert!(
                ticks
                    .iter()
                    .all(|tick| tick.f <= f_max + 1e-9 && on_ladder(tick.f))
            );
            assert!(!ticks.iter().any(|tick| tick.label.is_empty()));
            assert!((ticks.last().unwrap().f - f_max).abs() < 1e-6);
        }
    }

    #[test]
    fn scrolling_inside_the_cache_recomputes_nothing() {
        let mut buf = TraceBuffer::new(Some(10_000.0));
        push(&mut buf, -40.0, 20.0, sine(-40.0, 20.0, 120.0, 5.0, 1.0));
        let mut cache = SpectroCache::new();
        let now = 10_000.0;
        let first = cache.update(&buf, TimeView { t0: 0.0, t1: 32.0 }, now, &[]);
        assert!(first.recomputed > 0);
        let generation = cache.generation();
        let before = column(cache.values(), &first, 10).to_vec();
        assert!(before.iter().all(|v| v.is_finite()));
        let second = cache.update(&buf, TimeView { t0: 0.2, t1: 32.2 }, now, &[]);
        assert_eq!(second.recomputed, 0);
        assert!(cache.recomputed_ks().is_empty());
        assert_eq!(cache.generation(), generation);
        assert_eq!(second.k0, first.k0);
        assert_eq!(second.dt, first.dt);
        assert!(same_bits(column(cache.values(), &second, 10), &before));
    }

    #[test]
    fn a_gap_and_columns_past_now_are_nan() {
        let mut buf = TraceBuffer::new(Some(10_000.0));
        push(&mut buf, 0.0, 20.0, zeros(30.0, 20.0));
        push(&mut buf, 50.0, 20.0, zeros(40.0, 20.0));
        let mut cache = SpectroCache::new();
        let grid = cache.update(&buf, TimeView { t0: 0.0, t1: 90.0 }, 70.0, &[]);
        let k_at = |t: f64| (t / grid.dt).floor() as i64;
        let values = cache.values();
        assert!(
            column(values, &grid, k_at(40.0)).iter().all(|v| v.is_nan()),
            "a window over the gap has no continuous run"
        );
        assert!(
            column(values, &grid, k_at(10.0))
                .iter()
                .all(|v| v.is_finite())
        );
        assert!(
            column(values, &grid, k_at(60.0))
                .iter()
                .all(|v| v.is_finite()),
            "data continues past now, so this column is finite"
        );
        assert!(
            column(values, &grid, k_at(75.0)).iter().all(|v| v.is_nan()),
            "column at 75 s starts past now (70 s)"
        );
    }

    #[test]
    fn samples_the_buffer_dropped_blank_their_columns() {
        let mut buf = TraceBuffer::new(Some(10_000.0));
        push(&mut buf, 0.0, 20.0, zeros(100.0, 20.0));
        let mut cache = SpectroCache::new();
        let view = TimeView { t0: 0.0, t1: 100.0 };
        let first = cache.update(&buf, view, 1_000.0, &[]);
        let k_at = |t: f64| (t / first.dt).floor() as i64;
        assert!(
            column(cache.values(), &first, k_at(20.0))
                .iter()
                .all(|v| v.is_finite())
        );
        // Replaced by the second half only; the insert range names just that.
        buf.clear();
        push(&mut buf, 50.0, 20.0, zeros(50.0, 20.0));
        let second = cache.update(&buf, view, 1_000.0, &[(50.0, 100.0)]);
        assert_eq!(second.dt, first.dt);
        assert!(
            column(cache.values(), &second, k_at(20.0))
                .iter()
                .all(|v| v.is_nan())
        );
        assert!(
            column(cache.values(), &second, k_at(80.0))
                .iter()
                .all(|v| v.is_finite())
        );
    }

    #[test]
    fn a_sample_insert_recomputes_only_the_overlapping_columns() {
        let mut buf = TraceBuffer::new(Some(10_000.0));
        push(&mut buf, 0.0, 20.0, zeros(50.0, 20.0));
        push(&mut buf, 70.0, 20.0, zeros(30.0, 20.0));
        let mut cache = SpectroCache::new();
        let view = TimeView { t0: 0.0, t1: 100.0 };
        let now = 1_000.0;
        let first = cache.update(&buf, view, now, &[]);
        let k_at = |t: f64| (t / first.dt).floor() as i64;
        let k_early = k_at(10.0);
        let k_gap = k_at(55.0);
        let before = column(cache.values(), &first, k_early).to_vec();
        assert!(
            column(cache.values(), &first, k_gap)
                .iter()
                .all(|v| v.is_nan())
        );
        push(&mut buf, 50.0, 20.0, zeros(20.0, 20.0));
        let w = spectro_window_sizes(20.0, DEFAULT_SPECTRO_WINDOW_S).0 as f64 / 20.0;
        let (a, b) = (50.0, 70.0);
        let second = cache.update(&buf, view, now, &[(a, b)]);
        let d0 = ((a - w) / second.dt).floor() as i64;
        let d1 = ((b + w) / second.dt).ceil() as i64;
        let cols = cache.values().len() / second.bins as usize;
        let cache_k1 = second.k0 + cols as i64;
        let expected: Vec<i64> = (d0.max(second.k0)..d1.min(cache_k1)).collect();
        assert_eq!(cache.recomputed_ks(), expected.as_slice());
        assert!(expected.contains(&k_gap));
        assert!(!expected.contains(&k_early));
        assert!(same_bits(column(cache.values(), &second, k_early), &before));
        assert!(
            column(cache.values(), &second, k_gap)
                .iter()
                .all(|v| v.is_finite())
        );
    }

    /// Counting may only say "held" where the percentiles, found by sorting,
    /// hold the range; and it says so whenever both moved by a little less
    /// than the 3 dB, so the percentiles are looked for only on a real move.
    #[test]
    fn counting_agrees_with_the_sorted_percentiles() {
        let mut state = 7u64;
        let mut random = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let (mut kept, mut moved) = (0, 0);
        for round in 0..4_000 {
            let bins = 1 + (random() * 40.0) as usize;
            let cols = (random() * 30.0) as usize;
            let level = -200.0 + 300.0 * random();
            let spread = 60.0 * random();
            let columns: Vec<Vec<f32>> = (0..cols)
                .map(|_| {
                    let blank = random() < 0.1;
                    (0..bins)
                        .map(|_| match blank {
                            true => f32::NAN,
                            // Steps of half a dB now and then, for equal values.
                            false if round % 3 == 0 => {
                                ((level + spread * random()) * 2.0).round() as f32 / 2.0
                            }
                            false => (level + spread * random()) as f32,
                        })
                        .collect()
                })
                .collect();
            let mut sorted: Vec<f32> = columns.iter().flatten().copied().collect();
            sorted.retain(|v| v.is_finite());
            sorted.sort_by(f32::total_cmp);
            let slices = || columns.iter().map(Vec::as_slice);
            if sorted.is_empty() {
                assert!(!range_holds(slices(), (0.0, 1.0)));
                continue;
            }
            let [lo, hi] = DB_PERCENTILES.map(|p| {
                let x = p * (sorted.len() - 1) as f64;
                let i = x.floor() as usize;
                let frac = (x - i as f64) as f32;
                sorted[i] * (1.0 - frac) + sorted[(i + 1).min(sorted.len() - 1)] * frac
            });
            for p in 0..2 {
                // By value: which of 0 and -0 comes first is up to the search.
                let selected = percentile_select(&mut sorted.clone(), DB_PERCENTILES[p]);
                assert_eq!(selected, [lo, hi][p]);
            }
            let held = (
                lo + (8.0 * random() - 4.0) as f32,
                hi + (8.0 * random() - 4.0) as f32,
            );
            if range_holds(slices(), held) {
                assert_eq!(hold_db(Some(held), lo, hi), held, "round {round}");
                kept += 1;
            } else {
                moved += usize::from(hold_db(Some(held), lo, hi) != held);
            }
            // One value on both sides of each percentile: only the move counts.
            let flat = [level as f32; 12];
            let near = |by: f32| (flat[0] + by, flat[0] - by);
            assert!(range_holds(std::iter::once(&flat[..]), near(2.98)));
            assert!(!range_holds(std::iter::once(&flat[..]), near(3.01)));
        }
        assert!(kept > 500 && moved > 500, "{kept} kept, {moved} moved");
    }

    #[test]
    fn db_hold_keeps_three_db_and_adopts_a_larger_move() {
        assert_eq!(hold_db(Some((-10.0, 20.0)), -13.0, 23.0), (-10.0, 20.0));
        assert_eq!(hold_db(Some((-10.0, 20.0)), -13.5, 20.0), (-13.5, 20.0));
        assert_eq!(hold_db(Some((-10.0, 20.0)), -10.0, 23.5), (-10.0, 23.5));
        assert_eq!(hold_db(None, 1.0, 4.0), (1.0, 4.0));
        assert_eq!(hold_db(Some((1.0, 4.0)), f32::NAN, 9.0), (1.0, 4.0));

        // A little noise under the sine, scaled with it, so every percentile
        // moves by the same dB (a pure sine's low percentile is FFT round-off).
        let tone = |t0: f64, db: f64| -> Vec<f32> {
            let gain = 10.0_f64.powf(db / 20.0);
            sine(t0, 20.0, 40.0, 5.0, 1.0)
                .into_iter()
                .zip(noise(11, 800, 1e-3))
                .map(|(s, n)| ((f64::from(s) + n) * gain) as f32)
                .collect()
        };
        let mut buf = TraceBuffer::new(Some(10_000.0));
        push(&mut buf, 0.0, 20.0, tone(0.0, 0.0));
        push(&mut buf, 100.0, 20.0, tone(100.0, 1.0));
        push(&mut buf, 200.0, 20.0, tone(200.0, 10.0));
        let mut cache = SpectroCache::new();
        let now = 1_000.0;
        let quiet = cache.update(&buf, TimeView { t0: 8.0, t1: 28.0 }, now, &[]);
        let slight = cache.update(
            &buf,
            TimeView {
                t0: 108.0,
                t1: 128.0,
            },
            now,
            &[],
        );
        assert!(
            (slight.db_min - quiet.db_min).abs() < 1e-3
                && (slight.db_max - quiet.db_max).abs() < 1e-3,
            "1 dB move held {:?} -> {:?}",
            (quiet.db_min, quiet.db_max),
            (slight.db_min, slight.db_max)
        );
        let loud = cache.update(
            &buf,
            TimeView {
                t0: 208.0,
                t1: 228.0,
            },
            now,
            &[],
        );
        assert!(
            (loud.db_max - quiet.db_max).abs() > 3.0,
            "10 dB move adopted {:?} -> {:?}",
            (quiet.db_min, quiet.db_max),
            (loud.db_min, loud.db_max)
        );
    }

    #[test]
    fn freq_ticks_range_follows_display_filter_passband() {
        use qn_dsp::butter::Band;
        assert_eq!(display_freq_range(20.0, None), (0.0, 10.0));
        assert_eq!(
            display_freq_range(20.0, Some(Band::Highpass(1.0))),
            (1.0, 10.0)
        );
        assert_eq!(
            display_freq_range(100.0, Some(Band::Bandpass(1.0, 10.0))),
            (1.0, 10.0)
        );
        assert_eq!(
            display_freq_range(100.0, Some(Band::Lowpass(5.0))),
            (0.0, 5.0)
        );
        let bp_ticks: Vec<String> = freq_ticks_range(1.0, 10.0)
            .into_iter()
            .map(|t| t.label)
            .collect();
        assert_eq!(bp_ticks, ["1", "2", "5", "10"]);
        let custom_ticks: Vec<String> = freq_ticks_range(2.0, 8.0)
            .into_iter()
            .map(|t| t.label)
            .collect();
        assert_eq!(custom_ticks, ["2", "5", "8"]);
        assert_eq!(freq_ticks_range(0.0, 10.0), freq_ticks(10.0));
    }

    /// A 256-sample window at 50 Hz, the geometry the seam and Welch tests use.
    const W256: f64 = 256.0 / 50.0;

    fn noise(seed: u64, n: usize, amp: f64) -> Vec<f64> {
        let mut x = seed;
        (0..n)
            .map(|_| {
                x = x
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                ((x >> 33) as f64 / (1u64 << 31) as f64 - 0.5) * 2.0 * amp
            })
            .collect()
    }

    #[test]
    fn psd_matches_the_scipy_density_periodogram() {
        let rate = 50.0;
        let data: Vec<f32> = noise(7, 3000, 10.0)
            .into_iter()
            .enumerate()
            .map(|(i, n)| {
                let t = i as f64 / rate;
                (n + 300.0 * (2.0 * std::f64::consts::PI * 7.3 * t).sin() + 1000.0) as f32
            })
            .collect();
        let mut buf = TraceBuffer::new(None);
        push(&mut buf, 0.0, rate, data.clone());
        // The default 5 s window is 250 samples zero-padded to 256; 256 samples
        // need no padding.
        for (window_s, nperseg, nfft) in [(DEFAULT_SPECTRO_WINDOW_S, 250, 256), (W256, 256, 256)] {
            assert_eq!(spectro_window_sizes(rate, window_s), (nperseg, nfft));
            let mut cache = SpectroCache::new();
            let view = TimeView { t0: 0.0, t1: 20.0 };
            let grid = cache.update_filtered(&buf, view, 1e9, &[], None, window_s);
            let w = nperseg as f64 / rate;
            assert_eq!(sub_window_count(grid.dt, w), 1, "one window per column");
            let k = (10.0 / grid.dt) as i64;
            let centre = (k as f64 + 0.5) * grid.dt;
            let i0 = ((centre - 0.5 * w) * rate).round() as usize;
            let x: Vec<f64> = data[i0..i0 + nperseg]
                .iter()
                .map(|&v| f64::from(v))
                .collect();
            let cfg = qn_dsp::spectrum::WelchConfig {
                nperseg,
                noverlap: Some(0),
                nfft: Some(nfft),
                window: Window::Hann,
                detrend: qn_dsp::Detrend::Constant,
                scaling: qn_dsp::spectrum::PsdScaling::Density,
                average: qn_dsp::spectrum::PsdAverage::Mean,
            };
            let psd = qn_dsp::spectrum::welch(&x, rate, &cfg).unwrap();
            let got = column(cache.values(), &grid, k);
            assert_eq!(got.len(), nfft / 2);
            for (j, &db) in got.iter().enumerate() {
                let want = 10.0 * psd.values[j + 1].log10();
                assert!(
                    (f64::from(db) - want).abs() < 1e-3,
                    "nperseg {nperseg}, bin {j}: {db} vs {want}"
                );
            }
        }
    }

    /// A 50 Hz sine whose second segment is stamped 11 ms late (a clock tear):
    /// the samples continue, only the timestamp jumps.
    fn torn_and_whole(f0: f64) -> (TraceBuffer, TraceBuffer) {
        let rate = 50.0;
        let mut torn = TraceBuffer::new(None);
        push(&mut torn, 0.0, rate, sine(0.0, rate, 60.0, f0, 100.0));
        push(&mut torn, 60.011, rate, sine(60.0, rate, 60.0, f0, 100.0));
        assert_eq!(torn.segments().len(), 2, "the buffer splits at the tear");
        let mut whole = TraceBuffer::new(None);
        push(&mut whole, 0.0, rate, sine(0.0, rate, 120.0, f0, 100.0));
        (torn, whole)
    }

    #[test]
    fn a_clock_tear_seam_does_not_blank_columns_but_a_gap_does() {
        let f0 = 26.0 * 50.0 / 256.0; // bin-centred
        let bin = 25;
        let (torn, whole) = torn_and_whole(f0);
        let view = TimeView { t0: 40.0, t1: 80.0 };
        let (mut a, mut b) = (SpectroCache::new(), SpectroCache::new());
        let ga = a.update_filtered(&torn, view, 1e9, &[], None, W256);
        let gb = b.update_filtered(&whole, view, 1e9, &[], None, W256);
        assert_eq!(ga.dt, 1.0);
        for k in 52..68 {
            let (ca, cb) = (column(a.values(), &ga, k), column(b.values(), &gb, k));
            assert!(ca.iter().all(|v| v.is_finite()), "column {k} blank");
            assert!(
                (ca[bin] - cb[bin]).abs() < 0.2,
                "column {k}: {} vs {}",
                ca[bin],
                cb[bin]
            );
        }
        // A real 2 s gap still blanks the columns whose windows straddle it.
        let mut gap = TraceBuffer::new(None);
        push(&mut gap, 0.0, 50.0, sine(0.0, 50.0, 60.0, f0, 100.0));
        push(&mut gap, 62.0, 50.0, sine(62.0, 50.0, 60.0, f0, 100.0));
        let mut c = SpectroCache::new();
        let gc = c.update_filtered(&gap, view, 1e9, &[], None, W256);
        for k in 58..63 {
            assert!(
                column(c.values(), &gc, k).iter().all(|v| v.is_nan()),
                "column {k}"
            );
        }
    }

    #[test]
    fn the_display_filter_runs_across_a_clock_tear() {
        let f0 = 26.0 * 50.0 / 256.0;
        let (torn, whole) = torn_and_whole(f0);
        let band = crate::viewport::DisplayBand {
            band: qn_dsp::Band::Highpass(1.0),
            order: 4,
            zero_phase: false,
        };
        let view = TimeView { t0: 40.0, t1: 80.0 };
        let (mut a, mut b) = (SpectroCache::new(), SpectroCache::new());
        let ga = a.update_filtered(&torn, view, 1e9, &[], Some(band), W256);
        let gb = b.update_filtered(&whole, view, 1e9, &[], Some(band), W256);
        for k in 52..68 {
            let (ca, cb) = (column(a.values(), &ga, k), column(b.values(), &gb, k));
            assert!(
                (ca[25] - cb[25]).abs() < 0.2,
                "column {k}: {} vs {}",
                ca[25],
                cb[25]
            );
            // A filter restarted at the seam rings below its corner; a continuous
            // one leaves that band near the window's leakage floor.
            let low = ca[..4].iter().copied().fold(f32::MIN, f32::max);
            assert!(
                low < ca[25] - 60.0,
                "column {k}: low band {low} vs peak {}",
                ca[25]
            );
        }
    }

    #[test]
    fn wide_columns_cover_every_sample_and_mostly_empty_ones_stay_blank() {
        let rate = 50.0;
        let w = 256.0 / rate;
        assert_eq!(sub_window_count(64.0, w), 25, "hop at most half a window");
        assert_eq!(sub_window_count(0.5, w), 1);
        let k = 1000_i64;
        let col0 = k as f64 * 64.0;
        // A 1 s, 10 Hz burst 7.5 s into the column: between the windows of a
        // scheme capped at 8 windows per column.
        let n = (84.0 * rate) as usize;
        let start = col0 - 10.0;
        let data: Vec<f32> = noise(3, n, 1.0)
            .into_iter()
            .enumerate()
            .map(|(i, v)| {
                let t = start + i as f64 / rate;
                let burst = if (col0 + 7.5..col0 + 8.5).contains(&t) {
                    1000.0 * (2.0 * std::f64::consts::PI * 10.0 * t).sin()
                } else {
                    0.0
                };
                (v + burst) as f32
            })
            .collect();
        let view = TimeView {
            t0: col0 - 30_000.0,
            t1: col0 + 28_982.0,
        };
        let mut buf = TraceBuffer::new(None);
        push(&mut buf, start, rate, data);
        let mut cache = SpectroCache::new();
        let grid = cache.update_filtered(&buf, view, 1e12, &[], None, W256);
        assert_eq!(grid.dt, 64.0);
        let c = column(cache.values(), &grid, k);
        let burst_bin = (10.0 / (rate / 256.0)).round() as usize - 1;
        assert!(
            c[burst_bin] > c[100] + 20.0,
            "{} vs {}",
            c[burst_bin],
            c[100]
        );

        // Data under fewer than half of the column's windows: blank.
        let mut part = TraceBuffer::new(None);
        push(&mut part, col0, rate, zeros(20.0, rate));
        let mut cache = SpectroCache::new();
        let grid = cache.update_filtered(&part, view, 1e12, &[], None, W256);
        assert!(column(cache.values(), &grid, k).iter().all(|v| v.is_nan()));
        // Under more than half: drawn.
        let mut most = TraceBuffer::new(None);
        push(&mut most, col0 - 5.0, rate, zeros(50.0, rate));
        let mut cache = SpectroCache::new();
        let grid = cache.update_filtered(&most, view, 1e12, &[], None, W256);
        assert!(
            column(cache.values(), &grid, k)
                .iter()
                .all(|v| v.is_finite())
        );
    }

    #[test]
    fn column_width_holds_through_small_zooms_across_a_threshold() {
        let w = 0.1;
        assert_eq!(spectro_dt(1000.0, w), 1.0);
        assert_eq!(spectro_dt(1040.0, w), 2.0);
        assert_eq!(stable_spectro_dt(1040.0, w, Some(1.0)), 1.0, "within 10 %");
        assert_eq!(stable_spectro_dt(1200.0, w, Some(1.0)), 2.0);
        assert_eq!(stable_spectro_dt(1000.0, w, Some(2.0)), 2.0);
        assert_eq!(stable_spectro_dt(900.0, w, Some(2.0)), 1.0);
        assert_eq!(stable_spectro_dt(1000.0, w, None), 1.0);
        assert_eq!(stable_spectro_dt(1000.0, w, Some(f64::NAN)), 1.0);
    }

    #[test]
    fn custom_window_size_scales_frequency_resolution_and_recomputes() {
        let rate = 20.0;
        assert_eq!(spectro_window_sizes(rate, 2.0), (40, 64));
        assert_eq!(spectro_window_sizes(rate, 8.0), (160, 256));
        assert_eq!(spectro_window_sizes(250.0, 2.0), (500, 512));

        let mut buf = TraceBuffer::new(Some(10_000.0));
        push(&mut buf, -40.0, rate, sine(-40.0, rate, 120.0, 5.0, 1.0));
        let mut cache = SpectroCache::new();
        let view = TimeView { t0: 0.0, t1: 30.0 };
        let g2 = cache.update_filtered(&buf, view, 10_000.0, &[], None, 2.0);
        let g8 = cache.update_filtered(&buf, view, 10_000.0, &[], None, 8.0);
        assert_eq!(g2.bins, 32);
        assert_eq!(g8.bins, 128);
        assert!(g8.recomputed > 0);
    }
}
