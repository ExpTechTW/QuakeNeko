//! Rate changes: gdms-eq's Kaiser-windowed-sinc resampler (exact port).

use std::collections::HashMap;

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
}
