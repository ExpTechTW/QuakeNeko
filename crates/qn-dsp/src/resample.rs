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
    // For a rational ratio the fractional offsets repeat; gdms-eq keeps the
    // weights by the offset rounded to 1e-9 (up to 4096 entries), and so do we.
    struct Kernel {
        key: i64,
        weights: Vec<f64>,
        weight_sum: f64,
    }
    let lo = (-a).floor() as isize + 1;
    let hi = a.ceil() as isize;
    let i0 = bessel_i0(KAISER_BETA);
    // Fills `weights`, whatever it held, so one buffer serves every offset
    // that is not kept.
    let build = |key: i64, frac: f64, mut weights: Vec<f64>| {
        let weight = |j: isize| {
            let d = frac - j as f64;
            if d.abs() >= a {
                return 0.0;
            }
            let r = d / a;
            cut * sinc(cut * d) * bessel_i0(KAISER_BETA * (1.0 - r * r).sqrt()) / i0
        };
        weights.clear();
        weights.extend((lo..=hi).map(weight));
        let weight_sum = weights.iter().fold(0.0, |s, w| s + w);
        Kernel {
            key,
            weights,
            weight_sum,
        }
    };
    let mut kernels: Vec<Kernel> = Vec::new();
    let mut by_key: HashMap<i64, usize> = HashMap::new();
    let mut uncached = Kernel {
        key: 0,
        weights: Vec::new(),
        weight_sum: 0.0,
    };
    // The offsets repeat in the order they first came in, so the kernel after
    // the last one used is nearly always the next one needed.
    let mut next = 0;
    for (i, o) in out.iter_mut().enumerate() {
        let u = i as f64 * ratio;
        let fl = u.floor();
        let frac = u - fl;
        let key = (frac * 1e9).round() as i64;
        if kernels.get(next).is_none_or(|k| k.key != key) {
            next = by_key.get(&key).copied().unwrap_or(kernels.len());
            if next == kernels.len() && next < 4096 {
                by_key.insert(key, next);
                kernels.push(build(key, frac, Vec::new()));
            }
        }
        let kernel = match kernels.get(next) {
            Some(k) => k,
            None => {
                uncached = build(key, frac, std::mem::take(&mut uncached.weights));
                &uncached
            }
        };
        next = if next + 1 < kernels.len() {
            next + 1
        } else {
            0
        };
        let base = fl as isize + lo;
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

    /// The plain form: the kernel of every output looked up by its offset.
    fn resample_by_lookup(x: &[f64], fs_in: f64, fs_out: f64) -> Vec<f64> {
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

    #[test]
    fn resample_equals_a_lookup_per_output() {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let rates = [
            (20.0, 100.0),
            (40.0, 100.0),
            (50.0, 100.0),
            (62.5, 100.0),
            (99.9987, 100.0),
            (100.0, 40.0),
            (100.0, 99.0),
            (125.0, 100.0),
            (200.0, 100.0),
            (250.0, 100.0),
            (31.0 * std::f64::consts::PI, 100.0),
            (100.0 / 3.0, 100.0),
            (1.0, 100.0),
        ];
        for (fs_in, fs_out) in rates {
            for n in [1, 2, 15, 16, 17, 33, 64, 700, 9000] {
                for kind in 0..4 {
                    let mut x: Vec<f64> = (0..n)
                        .map(|_| (next() % 200_001) as f64 * 0.01 - 1000.0)
                        .collect();
                    match kind {
                        1 => x.fill(0.0),
                        2 => x.fill(-0.0),
                        3 => {
                            for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                                x[next() as usize % n] = bad;
                            }
                        }
                        _ => {}
                    }
                    let got = resample(&x, fs_in, fs_out);
                    let want = resample_by_lookup(&x, fs_in, fs_out);
                    assert_eq!(got.len(), want.len());
                    for (i, (g, w)) in got.iter().zip(&want).enumerate() {
                        let same = g.to_bits() == w.to_bits() || g.is_nan() && w.is_nan();
                        assert!(same, "{fs_in} -> {fs_out}, {n} in, out {i}: {g} {w}");
                    }
                }
            }
        }
    }
}
