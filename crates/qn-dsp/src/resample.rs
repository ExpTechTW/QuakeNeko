//! Rate changes: gdms-eq's Kaiser-windowed-sinc resampler and 2:1 FIR
//! decimator (exact ports), and a generic decimator with a zero-phase
//! Butterworth anti-alias filter.

use crate::butter::{Band, butter};
use crate::error::{Result, check_rate, invalid};
use crate::filter::sosfiltfilt_padlen;
use std::collections::HashMap;
use std::sync::LazyLock;

const KAISER_BETA: f64 = 8.0;
const HALF_TAPS: f64 = 16.0;

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
    }
}

/// Modified Bessel function of the first kind, order 0 (gdms-eq series).
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    let q = x * x / 4.0;
    for k in 1..50 {
        term *= q / (k * k) as f64;
        sum += term;
        if term < 1e-12 * sum {
            break;
        }
    }
    sum
}

/// Interpolates `x`, sampled at `fs_in`, onto a grid at `fs_out` starting at
/// the same instant — an exact port of gdms-eq `dsp.Resample`: a
/// Kaiser-windowed sinc (β = 8, 16 input samples a side, scaled by the cut-off
/// when going down in rate, so it low-passes at the output's Nyquist), each
/// output normalised by its weights so a constant stays constant up to the
/// edges. The output has `floor((n − 1)·fs_out/fs_in) + 1` samples.
///
/// An empty input or a non-positive/non-finite rate gives an empty output;
/// equal rates copy. `NaN` input samples poison the outputs whose kernels
/// reach them.
pub fn resample(x: &[f64], fs_in: f64, fs_out: f64) -> Vec<f64> {
    let rates_ok = fs_in.is_finite() && fs_out.is_finite() && fs_in > 0.0 && fs_out > 0.0;
    if x.is_empty() || !rates_ok {
        return Vec::new();
    }
    if fs_in == fs_out {
        return x.to_vec();
    }
    let ratio = fs_in / fs_out;
    let cut = (fs_out / fs_in).min(1.0);
    let a = HALF_TAPS / cut;
    let n = x.len();
    let m = ((n - 1) as f64 / ratio).floor() as usize + 1;
    let mut out = vec![0.0; m];
    // For a rational ratio the fractional offsets repeat; gdms-eq caches the
    // weights by the offset rounded to 1e-9 (up to 4096 entries), and so do we.
    struct Kernel {
        lo: isize,
        weights: Vec<f64>,
        weight_sum: f64,
    }
    let i0 = bessel_i0(KAISER_BETA);
    let build_kernel = |frac: f64, lo: isize, hi: isize, weights: &mut Vec<f64>| -> f64 {
        weights.clear();
        let mut ws = 0.0;
        for j in 0..=(hi - lo) {
            let d = frac - (lo + j) as f64;
            let w = if d.abs() >= a {
                0.0
            } else {
                let r = d / a;
                cut * sinc(cut * d) * bessel_i0(KAISER_BETA * (1.0 - r * r).sqrt()) / i0
            };
            weights.push(w);
            ws += w;
        }
        ws
    };
    let lo = (-a).floor() as isize + 1;
    let hi = a.ceil() as isize;
    let mut cache: HashMap<i64, Kernel> = HashMap::new();
    let mut scratch = Kernel {
        lo,
        weights: Vec::with_capacity((hi - lo + 1) as usize),
        weight_sum: 0.0,
    };
    for (i, o) in out.iter_mut().enumerate() {
        let u = i as f64 * ratio;
        let fl = u.floor();
        let frac = u - fl;
        let key = (frac * 1e9).round() as i64;
        let kernel: &Kernel = if cache.contains_key(&key) {
            &cache[&key]
        } else if cache.len() < 4096 {
            let mut weights = Vec::with_capacity((hi - lo + 1) as usize);
            let weight_sum = build_kernel(frac, lo, hi, &mut weights);
            cache.entry(key).or_insert(Kernel {
                lo,
                weights,
                weight_sum,
            })
        } else {
            scratch.weight_sum = build_kernel(frac, lo, hi, &mut scratch.weights);
            &scratch
        };
        let base = fl as isize + kernel.lo;
        let len = kernel.weights.len();
        if base >= 0 && (base as usize) + len <= n {
            // Fast interior path: every tap is in-bounds and the full weight
            // sum is already known.
            let slice = &x[base as usize..base as usize + len];
            let s: f64 = slice
                .iter()
                .zip(&kernel.weights)
                .map(|(&v, &w)| if w != 0.0 { w * v } else { 0.0 })
                .sum();
            if kernel.weight_sum != 0.0 {
                *o = s / kernel.weight_sum;
            }
        } else {
            let (mut s, mut ws) = (0.0, 0.0);
            for (j, &w) in kernel.weights.iter().enumerate() {
                let k = base + j as isize;
                if k < 0 || k >= n as isize || w == 0.0 {
                    continue;
                }
                s += w * x[k as usize];
                ws += w;
            }
            if ws != 0.0 {
                *o = s / ws;
            }
        }
    }
    out
}

static HALFBAND: LazyLock<[f64; 81]> = LazyLock::new(|| {
    const N: usize = 81;
    const FC: f64 = 0.2;
    let pi = std::f64::consts::PI;
    let m = (N - 1) as f64 / 2.0;
    let mut h = [0.0; N];
    let mut sum = 0.0;
    for (i, slot) in h.iter_mut().enumerate() {
        let t = i as f64 - m;
        let s = if t != 0.0 {
            (2.0 * pi * FC * t).sin() / (pi * t)
        } else {
            2.0 * FC
        };
        let w = 0.42 - 0.5 * (2.0 * pi * i as f64 / (N - 1) as f64).cos()
            + 0.08 * (4.0 * pi * i as f64 / (N - 1) as f64).cos();
        let v = s * w;
        *slot = v;
        sum += v;
    }
    for v in &mut h {
        *v /= sum;
    }
    h
});

/// gdms-eq's 2:1 anti-alias FIR: 81-tap Blackman-windowed sinc, cut-off 0.2
/// cycles/sample (20 Hz at 100 Hz), normalised to unit DC gain.
pub fn halfband_taps() -> Vec<f64> {
    HALFBAND.to_vec()
}

/// Low-passes and keeps every other sample, zero-phase — exact port of
/// gdms-eq `dsp.Decimate2`. Output sample `j` sits at input index
/// `offset + 2j`; the first and last 40 input samples, which the filter cannot
/// see around, are dropped. Returns `(y, offset)`, empty with offset 0 when
/// the input has 80 samples or fewer.
pub fn decimate2(x: &[f64]) -> (Vec<f64>, usize) {
    let h = &*HALFBAND;
    let half = (h.len() - 1) / 2;
    if x.len() <= 2 * half {
        return (Vec::new(), 0);
    }
    let off = half;
    let n = (x.len() - 2 * half).div_ceil(2);
    let y = (0..n)
        .map(|j| {
            let c = off + 2 * j;
            x[c - half..=c + half]
                .iter()
                .zip(h)
                .map(|(v, k)| k * v)
                .sum()
        })
        .collect();
    (y, off)
}

/// Decimates by an integer `factor`: a zero-phase order-8 Butterworth
/// low-pass at 0.8 × the new Nyquist (`0.8·fs/(2·factor)`), then every
/// `factor`-th sample from the first — `sosfiltfilt(butter(8, …), x)[::factor]`
/// in scipy terms. A record shorter than the filter's padding is padded by
/// `len − 1` instead. `factor == 1` copies.
pub fn decimate(x: &[f64], factor: usize, fs: f64) -> Result<Vec<f64>> {
    check_rate("fs", fs)?;
    if factor == 0 {
        return Err(invalid("factor", "must be at least 1"));
    }
    if factor == 1 || x.is_empty() {
        return Ok(x.to_vec());
    }
    let sos = butter(8, Band::Lowpass(0.8 * fs / (2.0 * factor as f64)), fs)?;
    let mut y = x.to_vec();
    let pad = crate::filter::default_padlen(&sos).min(y.len() - 1);
    sosfiltfilt_padlen(&sos, &mut y, pad)?;
    Ok(y.into_iter().step_by(factor).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_degenerate_inputs() {
        assert!(resample(&[], 20.0, 100.0).is_empty());
        assert!(resample(&[1.0], 0.0, 100.0).is_empty());
        assert!(resample(&[1.0], 20.0, f64::NAN).is_empty());
        assert_eq!(resample(&[1.0, 2.0], 50.0, 50.0), vec![1.0, 2.0]);
        assert_eq!(resample(&[4.0], 20.0, 100.0), vec![4.0]);
    }

    #[test]
    fn resample_keeps_constants_and_band_limited_signals() {
        for fs_in in [20.0, 40.0] {
            let n = (60.0 * fs_in) as usize;
            let sig = |t: f64| {
                (2.0 * std::f64::consts::PI * 1.3 * t).sin()
                    + 0.5 * (2.0 * std::f64::consts::PI * 0.37 * t + 0.4).cos()
            };
            let x: Vec<f64> = (0..n).map(|i| sig(i as f64 / fs_in)).collect();
            let y = resample(&x, fs_in, 100.0);
            assert_eq!(
                y.len(),
                ((n - 1) as f64 * 100.0 / fs_in).floor() as usize + 1
            );
            let worst = (200..y.len() - 200)
                .map(|i| (y[i] - sig(i as f64 / 100.0)).abs())
                .fold(0.0, f64::max);
            assert!(worst < 2e-3, "{fs_in}: {worst}");
            let c = resample(&vec![7.0; n], fs_in, 100.0);
            assert!(c.iter().all(|v| (v - 7.0).abs() < 1e-9));
        }
    }

    #[test]
    fn decimators() {
        let h = halfband_taps();
        assert_eq!(h.len(), 81);
        assert!((h.iter().sum::<f64>() - 1.0).abs() < 1e-12);
        assert_eq!(decimate2(&[1.0; 80]), (vec![], 0));
        let (y, off) = decimate2(&[2.0; 85]);
        assert_eq!(off, 40);
        assert_eq!(y.len(), 3);
        assert!(y.iter().all(|v| (v - 2.0).abs() < 1e-12));
        let x: Vec<f64> = (0..1000).map(|i| (i as f64 * 0.01).sin()).collect();
        let d = decimate(&x, 4, 100.0).unwrap();
        assert_eq!(d.len(), 250);
        for (j, v) in d.iter().enumerate().skip(10).take(230) {
            assert!((v - x[4 * j]).abs() < 1e-3);
        }
        assert!(decimate(&x, 0, 100.0).is_err());
        assert!(decimate(&x, 2, -1.0).is_err());
        assert_eq!(decimate(&x, 1, 100.0).unwrap(), x);
        assert_eq!(decimate(&[1.0, 2.0, 3.0], 2, 100.0).unwrap().len(), 2);
    }
}
