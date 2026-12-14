//! Spectrogram columns for one viewport row.
//!
//! By default each Hann window spans [`DEFAULT_SPECTRO_WINDOW_S`] (2.0 s) of
//! samples (`nperseg = round(window_s * rate)`, clamped to `[8, 4096]`),
//! zero-padded to `nfft = next_pow2(nperseg)` in `[32, 4096]`.
//! `w = nperseg / rate` and `bins = nfft / 2` (DC dropped), so bin `j` sits at
//! `(j + 1) · rate / nfft` and the top bin is Nyquist. `f_max = rate / 2`.
//!
//! Column `k` covers `[k·dt, (k+1)·dt)` on the absolute grid. `dt` is the
//! smallest power of two, in seconds, that is at least `max(span / 1024, w / 8)`.

use qn_core::{Epoch, TraceBuffer};
use qn_dsp::spectrum::RfftScratch;
use qn_dsp::window::Window;

use crate::frame::FreqTick;
use crate::pyramid::{LineRun, line_runs};
use crate::time_axis::TimeView;

/// Default spectrogram STFT window duration in seconds.
pub const DEFAULT_SPECTRO_WINDOW_S: f64 = 2.0;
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

/// Column width for a view of `span` seconds and a window of `w` seconds.
pub(crate) fn spectro_dt(span: f64, w: f64) -> f64 {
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
    let min = from_span.max(from_window);
    if min <= 0.0 {
        1.0
    } else {
        next_pow2_seconds(min)
    }
}

fn next_pow2_seconds(min: f64) -> f64 {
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

/// Exact linear-interpolated percentile via O(N) partial selection (bit-exact
/// with sorting and indexing, without O(N log N) full sort).
fn percentile_select(values: &mut [f32], p: f64) -> f32 {
    if values.is_empty() {
        return f32::NAN;
    }
    if values.len() == 1 {
        return values[0];
    }
    let x = p.clamp(0.0, 1.0) * (values.len() - 1) as f64;
    let i = x.floor() as usize;
    let j = (i + 1).min(values.len() - 1);
    let frac = (x - i as f64) as f32;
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
    /// Content changed, or the viewport spec changed.
    Send,
    /// Content changed, but a payload went out less than 0.5 s ago.
    Defer,
    /// Nothing new to send.
    Skip,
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
    db: Option<(f32, f32)>,
    db_key: Option<(i64, i64, u64)>,
    #[cfg(test)]
    recomputed_ks: Vec<i64>,
}

impl SpectroCache {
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
            db: None,
            db_key: None,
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
        let Some(rate) = buf.rate().filter(|rate| rate.is_finite() && *rate > 0.0) else {
            return self.blank();
        };
        let (nperseg, nfft) = spectro_window_sizes(rate, window_s);
        let bins = nfft / 2;
        let w = nperseg as f64 / rate;
        let dt = spectro_dt(view.span(), w);
        let (vk0, vk1) = view_keys(dt, view.t0, view.t1);
        let width = (vk1 - vk0).max(1);
        let pad = width / 4;
        let pk0 = vk0.saturating_sub(pad);
        let pk1 = vk1.saturating_add(pad);

        let (moved, mut todo) = self.retarget(vk0, vk1, pk0, pk1, dt, rate, nperseg, nfft, band);
        if !ranges.is_empty() {
            todo.extend(columns_touching(self.k0, self.k1, dt, w, ranges));
            todo.sort_unstable();
            todo.dedup();
        }
        if !todo.is_empty() {
            self.fill(&todo, buf, now, w);
        }
        if moved || !todo.is_empty() {
            self.generation = self.generation.saturating_add(1);
        }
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

    /// `force` is a viewport spec change: the payload goes out even inside the 0.5 s gap.
    pub(crate) fn payload(&mut self, now: Epoch, force: bool) -> PayloadChoice {
        let changed = self.generation != self.sent_generation;
        if !force && !changed {
            return PayloadChoice::Skip;
        }
        let due = self.payload_at.is_none_or(|sent| now - sent + 1e-6 >= 0.5);
        if force || due {
            self.sent_generation = self.generation;
            self.payload_at = Some(now);
            PayloadChoice::Send
        } else {
            PayloadChoice::Defer
        }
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
        if bins == 0 || self.nperseg == 0 || self.dt <= 0.0 {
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
        let q0 = self.k0 as f64 * self.dt - w - settle - 2.0 / self.rate;
        let q1 = self.k1 as f64 * self.dt + w + tail + 2.0 / self.rate;
        let raw_runs = line_runs(buf, q0, q1);
        let mut fft = RfftScratch::new(self.nfft);
        let mut acc = vec![0.0_f64; bins];
        if let Some((display, sos)) = sos {
            // Keep filtered runs in f64 directly (avoids f64 -> f32 -> f64 conversion).
            let mut filtered: Vec<(Epoch, f64, Vec<f64>)> = Vec::with_capacity(raw_runs.len());
            for run in &raw_runs {
                if !run.rate.is_finite()
                    || (run.rate - self.rate).abs() > 1e-6 * self.rate.max(1.0)
                    || run.data.is_empty()
                {
                    continue;
                }
                let mut data: Vec<f64> = run.data.iter().map(|&v| f64::from(v)).collect();
                if data.iter().all(|v| v.is_finite()) {
                    display.apply_sos(&sos, &mut data);
                }
                filtered.push((run.start, run.rate, data));
            }
            for &k in ks {
                if k < self.k0 || k >= self.k1 {
                    continue;
                }
                let dst = (k - self.k0) as usize * bins;
                fill_column_db_f64(
                    &filtered,
                    k,
                    self.dt,
                    now,
                    self.rate,
                    self.nperseg,
                    self.nfft,
                    &self.hann,
                    &mut fft,
                    &mut acc,
                    &mut self.values[dst..dst + bins],
                );
            }
        } else {
            for &k in ks {
                if k < self.k0 || k >= self.k1 {
                    continue;
                }
                let dst = (k - self.k0) as usize * bins;
                fill_column_db_f32(
                    &raw_runs,
                    k,
                    self.dt,
                    now,
                    self.rate,
                    self.nperseg,
                    self.nfft,
                    &self.hann,
                    &mut fft,
                    &mut acc,
                    &mut self.values[dst..dst + bins],
                );
            }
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
        let est = (k_hi - k_lo).max(0) as usize * (b1 - b0);
        let mut finite = Vec::with_capacity(est);
        if b1 > b0 {
            for k in k_lo..k_hi {
                let i = (k - self.k0) as usize * bins;
                finite.extend(
                    self.values[i + b0..i + b1]
                        .iter()
                        .copied()
                        .filter(|v| v.is_finite()),
                );
            }
        }
        let p_lo = percentile_select(&mut finite, 0.05);
        let p_hi = percentile_select(&mut finite, 0.995);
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

fn sub_window_count(dt: f64, w: f64) -> usize {
    let n_float = (dt / w).ceil();
    if n_float.is_finite() {
        n_float.clamp(1.0, 8.0) as usize
    } else {
        1
    }
    .max(1)
}

#[allow(clippy::too_many_arguments)]
fn fill_column_db_f32(
    runs: &[LineRun<'_>],
    k: i64,
    dt: f64,
    now: Epoch,
    rate: f64,
    nperseg: usize,
    nfft: usize,
    hann: &[f64],
    fft: &mut RfftScratch,
    acc: &mut [f64],
    out: &mut [f32],
) {
    let start = k as f64 * dt;
    if start >= now || out.is_empty() || rate <= 0.0 || nperseg == 0 {
        out.fill(f32::NAN);
        return;
    }
    let w = nperseg as f64 / rate;
    let n = sub_window_count(dt, w);
    let step = dt / n as f64;
    let inv_nperseg = 1.0 / nperseg as f64;
    acc.fill(0.0);
    let mut count = 0usize;
    for i in 0..n {
        let centre = start + (i as f64 + 0.5) * step;
        let Some(samples) = runs
            .iter()
            .find_map(|run| window_slice(run.start, run.rate, run.data, centre, nperseg, rate))
        else {
            continue;
        };
        accumulate_power_f32(samples, hann, nfft, inv_nperseg, fft, acc);
        count += 1;
    }
    finalize_db(acc, count, out);
}

#[allow(clippy::too_many_arguments)]
fn fill_column_db_f64(
    runs: &[(Epoch, f64, Vec<f64>)],
    k: i64,
    dt: f64,
    now: Epoch,
    rate: f64,
    nperseg: usize,
    nfft: usize,
    hann: &[f64],
    fft: &mut RfftScratch,
    acc: &mut [f64],
    out: &mut [f32],
) {
    let start = k as f64 * dt;
    if start >= now || out.is_empty() || rate <= 0.0 || nperseg == 0 {
        out.fill(f32::NAN);
        return;
    }
    let w = nperseg as f64 / rate;
    let n = sub_window_count(dt, w);
    let step = dt / n as f64;
    let inv_nperseg = 1.0 / nperseg as f64;
    acc.fill(0.0);
    let mut count = 0usize;
    for i in 0..n {
        let centre = start + (i as f64 + 0.5) * step;
        let Some(samples) = runs.iter().find_map(|(r_start, r_rate, data)| {
            window_slice_f64(*r_start, *r_rate, data.as_slice(), centre, nperseg, rate)
        }) else {
            continue;
        };
        accumulate_power_f64(samples, hann, nfft, inv_nperseg, fft, acc);
        count += 1;
    }
    finalize_db(acc, count, out);
}

#[inline]
fn finalize_db(acc: &[f64], count: usize, out: &mut [f32]) {
    if count == 0 {
        out.fill(f32::NAN);
        return;
    }
    let inv_count = 1.0 / count as f64;
    for (dst, &p) in out.iter_mut().zip(acc.iter()) {
        // 10 * log10(x) == (10 / ln(10)) * ln(x)
        *dst = ((p * inv_count + 1e-20).ln() * TEN_OVER_LN10) as f32;
    }
}

fn window_index(
    run_start: Epoch,
    run_rate: f64,
    len: usize,
    centre: f64,
    nfft: usize,
    rate: f64,
) -> Option<(usize, usize)> {
    if !run_rate.is_finite() || (run_rate - rate).abs() > 1e-6 * rate.max(1.0) {
        return None;
    }
    let w = nfft as f64 / rate;
    let t0 = centre - 0.5 * w;
    let t1 = centre + 0.5 * w;
    let run_end = run_start + len as f64 / run_rate;
    let half = 0.5 / rate;
    if t0 < run_start - half || t1 > run_end + half {
        return None;
    }
    let idx = ((t0 - run_start) * rate).round();
    if !idx.is_finite() || idx < 0.0 {
        return None;
    }
    let i0 = idx as usize;
    let i1 = i0.checked_add(nfft)?;
    (i1 <= len).then_some((i0, i1))
}

fn window_slice(
    run_start: Epoch,
    run_rate: f64,
    data: &[f32],
    centre: f64,
    nfft: usize,
    rate: f64,
) -> Option<&[f32]> {
    let (i0, i1) = window_index(run_start, run_rate, data.len(), centre, nfft, rate)?;
    let slice = &data[i0..i1];
    slice.iter().all(|v| v.is_finite()).then_some(slice)
}

fn window_slice_f64(
    run_start: Epoch,
    run_rate: f64,
    data: &[f64],
    centre: f64,
    nfft: usize,
    rate: f64,
) -> Option<&[f64]> {
    let (i0, i1) = window_index(run_start, run_rate, data.len(), centre, nfft, rate)?;
    let slice = &data[i0..i1];
    slice.iter().all(|v| v.is_finite()).then_some(slice)
}

fn accumulate_power_f32(
    samples: &[f32],
    hann: &[f64],
    nfft: usize,
    inv_nperseg: f64,
    fft: &mut RfftScratch,
    acc: &mut [f64],
) {
    let nperseg = samples.len();
    let mut mean = 0.0;
    for &sample in samples {
        mean += f64::from(sample);
    }
    mean *= inv_nperseg;
    let input = fft.input_mut();
    for i in 0..nperseg {
        input[i] = (f64::from(samples[i]) - mean) * hann[i];
    }
    input[nperseg..nfft].fill(0.0);
    let spec = fft.process();
    let bins = acc.len();
    for (sum, bin) in acc.iter_mut().zip(&spec[1..=bins]) {
        *sum += bin.re * bin.re + bin.im * bin.im;
    }
}

fn accumulate_power_f64(
    samples: &[f64],
    hann: &[f64],
    nfft: usize,
    inv_nperseg: f64,
    fft: &mut RfftScratch,
    acc: &mut [f64],
) {
    let nperseg = samples.len();
    let mut mean = 0.0;
    for &sample in samples {
        mean += sample;
    }
    mean *= inv_nperseg;
    let input = fft.input_mut();
    for i in 0..nperseg {
        input[i] = (samples[i] - mean) * hann[i];
    }
    input[nperseg..nfft].fill(0.0);
    let spec = fft.process();
    let bins = acc.len();
    for (sum, bin) in acc.iter_mut().zip(&spec[1..=bins]) {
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

    #[test]
    fn db_hold_keeps_three_db_and_adopts_a_larger_move() {
        assert_eq!(hold_db(Some((-10.0, 20.0)), -13.0, 23.0), (-10.0, 20.0));
        assert_eq!(hold_db(Some((-10.0, 20.0)), -13.5, 20.0), (-13.5, 20.0));
        assert_eq!(hold_db(Some((-10.0, 20.0)), -10.0, 23.5), (-10.0, 23.5));
        assert_eq!(hold_db(None, 1.0, 4.0), (1.0, 4.0));
        assert_eq!(hold_db(Some((1.0, 4.0)), f32::NAN, 9.0), (1.0, 4.0));

        let mut buf = TraceBuffer::new(Some(10_000.0));
        push(&mut buf, 0.0, 20.0, sine(0.0, 20.0, 40.0, 5.0, 1.0));
        push(
            &mut buf,
            100.0,
            20.0,
            sine(100.0, 20.0, 40.0, 5.0, 10.0_f64.powf(0.05)),
        );
        push(
            &mut buf,
            200.0,
            20.0,
            sine(200.0, 20.0, 40.0, 5.0, 10.0_f64.powf(0.5)),
        );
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
