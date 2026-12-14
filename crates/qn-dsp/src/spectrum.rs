//! Fourier transforms and spectra: real FFT wrappers (numpy conventions),
//! gdms-eq's amplitude spectrum, Welch power spectral density, and the
//! spectrogram used for display (row-major dB, ready for a GPU texture).

use crate::detrend::{Detrend, detrend};
use crate::error::{Result, check_rate, invalid};
use crate::window::Window;
use num_complex::Complex64;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::sync::Arc;

thread_local! {
    static FFT_PLANNER: RefCell<RealFftPlanner<f64>> = RefCell::new(RealFftPlanner::new());
}

fn plan_forward(nfft: usize) -> Arc<dyn RealToComplex<f64>> {
    FFT_PLANNER.with(|p| p.borrow_mut().plan_fft_forward(nfft))
}

fn plan_inverse(nfft: usize) -> Arc<dyn ComplexToReal<f64>> {
    FFT_PLANNER.with(|p| p.borrow_mut().plan_fft_inverse(nfft))
}

/// The smallest power of two `>= n` (1 for `n == 0`).
pub fn next_pow2(n: usize) -> usize {
    n.max(1).next_power_of_two()
}

/// Reusable workspace for repeated real-to-complex FFTs of the same `nfft`.
/// Avoids per-call TLS planner lookups and heap allocations in hot STFT loops.
pub struct RfftScratch {
    nfft: usize,
    plan: Arc<dyn RealToComplex<f64>>,
    input: Vec<f64>,
    output: Vec<Complex64>,
    scratch: Vec<Complex64>,
}

impl RfftScratch {
    pub fn new(nfft: usize) -> Self {
        let n = nfft.max(1);
        let plan = plan_forward(n);
        let output = plan.make_output_vec();
        let scratch = plan.make_scratch_vec();
        Self {
            nfft,
            plan,
            input: vec![0.0; n],
            output,
            scratch,
        }
    }

    pub fn nfft(&self) -> usize {
        self.nfft
    }

    /// Mutable input buffer of length `nfft`. Fill it, then call [`process`].
    #[inline]
    pub fn input_mut(&mut self) -> &mut [f64] {
        &mut self.input[..self.nfft]
    }

    /// Runs the forward real FFT on the current input buffer and returns the
    /// one-sided spectrum (`nfft / 2 + 1` bins).
    #[inline]
    pub fn process(&mut self) -> &[Complex64] {
        if self.nfft == 0 {
            return &[];
        }
        let _ =
            self.plan
                .process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch);
        &self.output
    }
}

/// The one-sided DFT of `x` zero-padded (or truncated) to `nfft` points:
/// `nfft/2 + 1` bins, unnormalised, as `numpy.fft.rfft(x, nfft)`. `nfft == 0`
/// gives an empty spectrum.
pub fn rfft(x: &[f64], nfft: usize) -> Vec<Complex64> {
    if nfft == 0 {
        return Vec::new();
    }
    let plan = plan_forward(nfft);
    let mut input = vec![0.0; nfft];
    let k = x.len().min(nfft);
    input[..k].copy_from_slice(&x[..k]);
    let mut out = plan.make_output_vec();
    let mut scratch = plan.make_scratch_vec();
    // Lengths come from the plan itself, so this cannot fail.
    let _ = plan.process_with_scratch(&mut input, &mut out, &mut scratch);
    out
}

/// The real signal of `nfft` samples whose one-sided spectrum is `spec`
/// (truncated or zero-padded to `nfft/2 + 1` bins), scaled by `1/nfft`, as
/// `numpy.fft.irfft(spec, nfft)`. The imaginary parts of the DC and (for even
/// `nfft`) Nyquist bins are ignored.
pub fn irfft(spec: &[Complex64], nfft: usize) -> Vec<f64> {
    if nfft == 0 {
        return Vec::new();
    }
    let plan = plan_inverse(nfft);
    let mut input = plan.make_input_vec();
    let k = spec.len().min(input.len());
    input[..k].copy_from_slice(&spec[..k]);
    input[0].im = 0.0;
    if nfft.is_multiple_of(2)
        && let Some(last) = input.last_mut()
    {
        last.im = 0.0;
    }
    let mut out = plan.make_output_vec();
    let mut scratch = plan.make_scratch_vec();
    let _ = plan.process_with_scratch(&mut input, &mut out, &mut scratch);
    let s = 1.0 / nfft as f64;
    out.iter_mut().for_each(|v| *v *= s);
    out
}

/// gdms-eq `dsp.AmplitudeSpectrum`: `|X(f)| / fs` — the continuous Fourier
/// amplitude in the record's unit × s — of the linearly detrended record
/// tapered with a Hann window scaled by 2 (so a sinusoid keeps its
/// amplitude), zero-padded to the next power of two `m`. Returns the
/// `m/2 + 1` amplitudes (bin `k` at `k·df`) and `df = fs/m`.
///
/// An empty record gives `([0.0], fs)` as gdms-eq does; a single sample is
/// windowed by 1 (gdms-eq would give `NaN`). Non-finite samples poison the
/// spectrum.
pub fn amplitude_spectrum(x: &[f64], fs: f64) -> (Vec<f64>, f64) {
    let n = x.len();
    let m = next_pow2(n);
    let plan = plan_forward(m);
    let mut y = vec![0.0; m];
    y[..n].copy_from_slice(x);
    crate::detrend::detrend_linear(&mut y[..n]);
    if n > 1 {
        // Algebraic identity: 0.5 * (1 - cos(θ)) * 2 == 1 - cos(θ), and the
        // symmetric Hann window satisfies w[n - 1 - i] == w[i], halving cos calls.
        let step = 2.0 * std::f64::consts::PI / (n - 1) as f64;
        let half = n / 2;
        for i in 0..half {
            let w = 1.0 - (step * i as f64).cos();
            y[i] *= w;
            y[n - 1 - i] *= w;
        }
        if n % 2 == 1 {
            // Midpoint θ = π => 1 - cos(π) = 2.0.
            y[half] *= 2.0;
        }
    }
    let mut spec = plan.make_output_vec();
    let mut scratch = plan.make_scratch_vec();
    let _ = plan.process_with_scratch(&mut y, &mut spec, &mut scratch);
    let inv_fs = 1.0 / fs;
    (
        spec.iter().map(|c| c.norm() * inv_fs).collect(),
        fs / m as f64,
    )
}

/// How [`welch`] scales the power.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PsdScaling {
    /// Power spectral density, unit²/Hz (scipy `scaling="density"`).
    #[default]
    Density,
    /// Power spectrum, unit² (scipy `scaling="spectrum"`).
    Spectrum,
}

/// How [`welch`] averages the segments' periodograms.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PsdAverage {
    /// Arithmetic mean.
    #[default]
    Mean,
    /// Median, divided by scipy's bias correction for its number of segments.
    Median,
}

/// Welch PSD settings, mirroring `scipy.signal.welch`'s arguments.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WelchConfig {
    /// Segment length, samples (reduced to the record length if longer).
    pub nperseg: usize,
    /// Overlap, samples; `None` = `nperseg / 2`.
    pub noverlap: Option<usize>,
    /// FFT length (≥ `nperseg`); `None` = `nperseg`.
    pub nfft: Option<usize>,
    /// Window applied to each segment (periodic form).
    pub window: Window,
    /// Baseline removed from each segment before windowing.
    pub detrend: Detrend,
    /// Density or spectrum.
    pub scaling: PsdScaling,
    /// Mean or median of the segments.
    pub average: PsdAverage,
}

impl Default for WelchConfig {
    /// scipy's defaults with a 256-sample segment: Hann, 50 % overlap,
    /// constant detrend, density, mean.
    fn default() -> Self {
        Self {
            nperseg: 256,
            noverlap: None,
            nfft: None,
            window: Window::Hann,
            detrend: Detrend::Constant,
            scaling: PsdScaling::Density,
            average: PsdAverage::Mean,
        }
    }
}

/// A one-sided power spectrum: `values[k]` is at `f0 + k·df` Hz.
#[derive(Clone, Debug, PartialEq)]
pub struct Psd {
    /// Frequency of the first value, Hz (0).
    pub f0: f64,
    /// Frequency step, Hz.
    pub df: f64,
    /// Power: unit²/Hz (density) or unit² (spectrum).
    pub values: Vec<f64>,
}

impl Psd {
    /// The frequency of value `k`, Hz.
    pub fn freq(&self, k: usize) -> f64 {
        self.f0 + k as f64 * self.df
    }
}

/// Segment layout shared by Welch and the spectrogram.
struct Segments {
    nperseg: usize,
    step: usize,
    nfft: usize,
    count: usize,
    win: Vec<f64>,
}

fn segments(
    n: usize,
    nperseg: usize,
    noverlap: usize,
    nfft: Option<usize>,
    window: Window,
) -> Result<Segments> {
    if nperseg == 0 {
        return Err(invalid("nperseg", "must be at least 1"));
    }
    if noverlap >= nperseg {
        return Err(invalid(
            "noverlap",
            format!("{noverlap} must be below nperseg {nperseg}"),
        ));
    }
    let nfft = nfft.unwrap_or(nperseg);
    if nfft < nperseg {
        return Err(invalid(
            "nfft",
            format!("{nfft} must be at least nperseg {nperseg}"),
        ));
    }
    let step = nperseg - noverlap;
    let count = if n >= nperseg {
        (n - noverlap) / step
    } else {
        0
    };
    Ok(Segments {
        nperseg,
        step,
        nfft,
        count,
        win: window.coefficients(nperseg, true),
    })
}

/// Streams each segment's scaled one-sided periodogram into `sink`, reusing
/// FFT input/output/scratch buffers across all segments.
fn for_each_periodogram(
    x: &[f64],
    fs: f64,
    seg: &Segments,
    det: Detrend,
    scaling: PsdScaling,
    mut sink: impl FnMut(&[f64]),
) {
    let scale = match scaling {
        PsdScaling::Density => 1.0 / (fs * seg.win.iter().map(|w| w * w).sum::<f64>()),
        PsdScaling::Spectrum => 1.0 / seg.win.iter().sum::<f64>().powi(2),
    };
    let plan = plan_forward(seg.nfft);
    let mut buf = vec![0.0; seg.nfft];
    let mut out = plan.make_output_vec();
    let mut scratch = plan.make_scratch_vec();
    let nbins = out.len();
    let mut p = vec![0.0; nbins];
    let last = if seg.nfft.is_multiple_of(2) {
        nbins - 1
    } else {
        nbins
    };
    for s in 0..seg.count {
        let start = s * seg.step;
        let head = &mut buf[..seg.nperseg];
        head.copy_from_slice(&x[start..start + seg.nperseg]);
        detrend(head, det);
        for (v, &w) in head.iter_mut().zip(&seg.win) {
            *v *= w;
        }
        buf[seg.nperseg..].fill(0.0);
        let _ = plan.process_with_scratch(&mut buf, &mut out, &mut scratch);
        for (dst, c) in p.iter_mut().zip(&out) {
            *dst = c.norm_sqr() * scale;
        }
        for v in p.iter_mut().take(last).skip(1) {
            *v *= 2.0;
        }
        sink(&p);
    }
}

/// scipy's `_median_bias(n)`.
fn median_bias(n: usize) -> f64 {
    let m = (n.saturating_sub(1)) / 2;
    1.0 + (1..=m)
        .map(|i| 1.0 / (2.0 * i as f64 + 1.0) - 1.0 / (2.0 * i as f64))
        .sum::<f64>()
}

/// Welch's power spectral density estimate, equal (to rounding) to
/// `scipy.signal.welch(x, fs, window, nperseg, noverlap, nfft, detrend,
/// return_onesided=True, scaling, average)`.
///
/// Errors on an empty or non-finite input, a bad rate, `noverlap >=
/// nperseg` or `nfft < nperseg`. A record shorter than `nperseg` uses one
/// segment of its own length, as scipy does.
pub fn welch(x: &[f64], fs: f64, cfg: &WelchConfig) -> Result<Psd> {
    check_rate("fs", fs)?;
    if x.is_empty() {
        return Err(crate::DspError::EmptyInput);
    }
    if x.iter().any(|v| !v.is_finite()) {
        return Err(invalid("x", "contains non-finite samples"));
    }
    let nperseg = cfg.nperseg.min(x.len());
    let noverlap = cfg.noverlap.unwrap_or(nperseg / 2);
    let nfft = cfg.nfft.map(|n| n.max(nperseg));
    let seg = segments(x.len(), nperseg, noverlap, nfft, cfg.window)?;
    let nbins = seg.nfft / 2 + 1;
    let values = match cfg.average {
        PsdAverage::Mean => {
            let mut acc = vec![0.0; nbins];
            for_each_periodogram(x, fs, &seg, cfg.detrend, cfg.scaling, |p| {
                for (a, &v) in acc.iter_mut().zip(p) {
                    *a += v;
                }
            });
            let inv = 1.0 / seg.count as f64;
            for a in &mut acc {
                *a *= inv;
            }
            acc
        }
        PsdAverage::Median => {
            let mut all = Vec::with_capacity(seg.count * nbins);
            for_each_periodogram(x, fs, &seg, cfg.detrend, cfg.scaling, |p| {
                all.extend_from_slice(p);
            });
            let bias = median_bias(seg.count);
            let m = seg.count;
            let mut col = vec![0.0; m];
            (0..nbins)
                .map(|k| {
                    for (s, dst) in col.iter_mut().enumerate() {
                        *dst = all[s * nbins + k];
                    }
                    let mid = m / 2;
                    let med = if m % 2 == 1 {
                        *col.select_nth_unstable_by(mid, f64::total_cmp).1
                    } else {
                        let (_, &mut hi, _) = col.select_nth_unstable_by(mid, f64::total_cmp);
                        let lo = col[..mid].iter().copied().fold(f64::NEG_INFINITY, f64::max);
                        (lo + hi) / 2.0
                    };
                    med / bias
                })
                .collect()
        }
    };
    Ok(Psd {
        f0: 0.0,
        df: fs / seg.nfft as f64,
        values,
    })
}

/// Spectrogram settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpectrogramConfig {
    /// Window (segment) length, samples.
    pub nperseg: usize,
    /// Overlap between consecutive windows, samples (< `nperseg`).
    pub noverlap: usize,
    /// FFT length (≥ `nperseg`); `None` = `nperseg`.
    pub nfft: Option<usize>,
    /// Window function (periodic form).
    pub window: Window,
    /// Baseline removed from each segment.
    pub detrend: Detrend,
    /// Lower clamp for the dB values (zero power would be −∞).
    pub floor_db: f32,
}

impl Default for SpectrogramConfig {
    /// 256-sample Hann windows overlapping by half, constant detrend, floor
    /// −300 dB.
    fn default() -> Self {
        Self {
            nperseg: 256,
            noverlap: 128,
            nfft: None,
            window: Window::Hann,
            detrend: Detrend::Constant,
            floor_db: -300.0,
        }
    }
}

/// A power spectrogram on a regular time–frequency grid, in dB of the PSD
/// (unit²/Hz), stored row-major `[time][freq]` so a row is one spectrum —
/// suitable for uploading as an `n_freqs × n_times` texture.
#[derive(Clone, Debug, PartialEq)]
pub struct Spectrogram {
    /// Time of the first column (centre of the first window), epoch seconds
    /// or whatever time base `t0` was given in.
    pub t0: f64,
    /// Time step between columns, s.
    pub dt: f64,
    /// Frequency of the first bin, Hz (0).
    pub f0: f64,
    /// Frequency step, Hz.
    pub df: f64,
    /// Number of time columns.
    pub n_times: usize,
    /// Number of frequency bins per column.
    pub n_freqs: usize,
    /// `10·log10(PSD)` clamped below at the configured floor,
    /// index `it * n_freqs + jf`.
    pub power_db: Vec<f32>,
}

impl Spectrogram {
    /// The value at time column `it` and frequency bin `jf`.
    pub fn get(&self, it: usize, jf: usize) -> Option<f32> {
        if it < self.n_times && jf < self.n_freqs {
            self.power_db.get(it * self.n_freqs + jf).copied()
        } else {
            None
        }
    }

    /// The time of column `it`.
    pub fn time(&self, it: usize) -> f64 {
        self.t0 + it as f64 * self.dt
    }

    /// The frequency of bin `jf`, Hz.
    pub fn freq(&self, jf: usize) -> f64 {
        self.f0 + jf as f64 * self.df
    }
}

/// The spectrogram of `x` (first sample at time `t0`, rate `fs`), equal to
/// `10·log10` of `scipy.signal.spectrogram(x, fs, window, nperseg, noverlap,
/// nfft, detrend, scaling="density", mode="psd")` with the result
/// transposed to `[time][freq]`; the first column's time is `t0 +
/// nperseg/(2·fs)`, as scipy's `t[0]`.
///
/// Errors on bad settings or rate. A record shorter than one window, or one
/// with non-finite samples, is an error too — split gappy data first.
pub fn spectrogram(x: &[f64], t0: f64, fs: f64, cfg: &SpectrogramConfig) -> Result<Spectrogram> {
    check_rate("fs", fs)?;
    let seg = segments(x.len(), cfg.nperseg, cfg.noverlap, cfg.nfft, cfg.window)?;
    if seg.count == 0 {
        return Err(crate::DspError::TooShort {
            needed: cfg.nperseg - 1,
            got: x.len(),
        });
    }
    if x.iter().any(|v| !v.is_finite()) {
        return Err(invalid("x", "contains non-finite samples"));
    }
    let n_freqs = seg.nfft / 2 + 1;
    let mut power_db = Vec::with_capacity(seg.count * n_freqs);
    for_each_periodogram(x, fs, &seg, cfg.detrend, PsdScaling::Density, |p| {
        power_db.extend(p.iter().map(|&v| {
            let db = (10.0 * v.log10()) as f32;
            if db.is_nan() || db < cfg.floor_db {
                cfg.floor_db
            } else {
                db
            }
        }));
    });
    Ok(Spectrogram {
        t0: t0 + seg.nperseg as f64 / 2.0 / fs,
        dt: seg.step as f64 / fs,
        f0: 0.0,
        df: fs / seg.nfft as f64,
        n_times: seg.count,
        n_freqs,
        power_db,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfft_round_trip_and_sizes() {
        assert_eq!(next_pow2(0), 1);
        assert_eq!(next_pow2(5), 8);
        assert_eq!(next_pow2(8), 8);
        let x: Vec<f64> = (0..10).map(|i| (i as f64).sin()).collect();
        for nfft in [10, 11, 16] {
            let s = rfft(&x, nfft);
            assert_eq!(s.len(), nfft / 2 + 1);
            let y = irfft(&s, nfft);
            for i in 0..10 {
                assert!((y[i] - x[i]).abs() < 1e-12);
            }
        }
        assert!(rfft(&x, 0).is_empty());
        assert!(irfft(&[], 0).is_empty());
        // Truncation.
        assert_eq!(rfft(&x, 4).len(), 3);
    }

    #[test]
    fn amplitude_spectrum_of_a_sinusoid() {
        let fs = 100.0;
        let n = 1024;
        let f = 12.5; // on a bin
        let x: Vec<f64> = (0..n)
            .map(|i| 3.0 * (2.0 * std::f64::consts::PI * f * i as f64 / fs).sin())
            .collect();
        let (a, df) = amplitude_spectrum(&x, fs);
        assert_eq!(a.len(), 513);
        assert!((df - fs / 1024.0).abs() < 1e-15);
        let k = (f / df).round() as usize;
        // |X|/fs of A·sin over T: A·T/2.
        let t = n as f64 / fs;
        assert!((a[k] - 3.0 * t / 2.0).abs() / (3.0 * t / 2.0) < 0.01);
        assert_eq!(amplitude_spectrum(&[], fs), (vec![0.0], fs));
        assert_eq!(amplitude_spectrum(&[2.0], fs).0.len(), 1);
    }

    #[test]
    fn welch_white_noise_parseval_and_errors() {
        // Spectrum scaling: a sinusoid's peak power is A²/2 (Hann, on a bin).
        let fs = 64.0;
        let x: Vec<f64> = (0..4096)
            .map(|i| 2.0 * (2.0 * std::f64::consts::PI * 8.0 * i as f64 / fs).cos())
            .collect();
        let cfg = WelchConfig {
            nperseg: 256,
            scaling: PsdScaling::Spectrum,
            ..Default::default()
        };
        let p = welch(&x, fs, &cfg).unwrap();
        let k = (8.0 / p.df).round() as usize;
        assert!((p.values[k] - 2.0).abs() < 1e-9);
        assert!((p.freq(k) - 8.0).abs() < 1e-12);
        let med = welch(
            &x,
            fs,
            &WelchConfig {
                average: PsdAverage::Median,
                ..cfg.clone()
            },
        )
        .unwrap();
        assert_eq!(med.values.len(), p.values.len());
        assert!(welch(&[], fs, &cfg).is_err());
        assert!(welch(&x, 0.0, &cfg).is_err());
        assert!(welch(&[1.0, f64::NAN], fs, &cfg).is_err());
        assert!(
            welch(
                &x,
                fs,
                &WelchConfig {
                    noverlap: Some(256),
                    ..cfg.clone()
                }
            )
            .is_err()
        );
        assert!(
            welch(
                &x,
                fs,
                &WelchConfig {
                    nperseg: 0,
                    ..cfg.clone()
                }
            )
            .is_err()
        );
        // Short record: one segment of its own length.
        assert_eq!(welch(&x[..100], fs, &cfg).unwrap().values.len(), 51);
        assert!((median_bias(1) - 1.0).abs() < 1e-15);
        assert!((median_bias(3) - (1.0 + 1.0 / 3.0 - 0.5)).abs() < 1e-15);
    }

    #[test]
    fn spectrogram_grid_and_errors() {
        let fs = 100.0;
        let x: Vec<f64> = (0..1000)
            .map(|i| (2.0 * std::f64::consts::PI * 10.0 * i as f64 / fs).sin())
            .collect();
        let cfg = SpectrogramConfig {
            nperseg: 100,
            noverlap: 50,
            ..Default::default()
        };
        let s = spectrogram(&x, 1000.0, fs, &cfg).unwrap();
        assert_eq!(s.n_times, 19);
        assert_eq!(s.n_freqs, 51);
        assert_eq!(s.power_db.len(), 19 * 51);
        assert!((s.t0 - 1000.5).abs() < 1e-12);
        assert!((s.dt - 0.5).abs() < 1e-12);
        assert!((s.time(2) - 1001.5).abs() < 1e-12);
        assert!((s.freq(10) - 10.0).abs() < 1e-12);
        let row: Vec<f32> = (0..s.n_freqs).map(|j| s.get(3, j).unwrap()).collect();
        let peak = row
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        assert_eq!(peak, 10);
        assert!(s.get(19, 0).is_none() && s.get(0, 51).is_none());
        let zero = spectrogram(&[0.0; 300], 0.0, fs, &cfg).unwrap();
        assert!(zero.power_db.iter().all(|&v| v == -300.0));
        assert!(spectrogram(&x[..50], 0.0, fs, &cfg).is_err());
        assert!(
            spectrogram(
                &x,
                0.0,
                fs,
                &SpectrogramConfig {
                    noverlap: 100,
                    ..cfg.clone()
                }
            )
            .is_err()
        );
        assert!(
            spectrogram(
                &x,
                0.0,
                fs,
                &SpectrogramConfig {
                    nfft: Some(10),
                    ..cfg.clone()
                }
            )
            .is_err()
        );
        let mut g = x.clone();
        g[5] = f64::NAN;
        assert!(spectrogram(&g, 0.0, fs, &cfg).is_err());
    }
}
