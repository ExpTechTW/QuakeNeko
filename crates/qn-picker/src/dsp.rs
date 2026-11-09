//! The few filters the pickers need, ported one for one from gdms-eq
//! (`internal/dsp/dsp.go`, `internal/dsp/resample.go`) so that the picks match
//! the Go service sample for sample.
//!
//! Kept private on purpose: `qn-dsp` is the workspace's general filter crate;
//! these copies exist only to pin gdms-eq's exact semantics (steady-state
//! causal start, Kaiser-sinc resampling) and may be swapped for `qn-dsp` once
//! it provides the same behaviour. All arithmetic is `f64`.

use std::collections::HashMap;

/// One second-order section: `b0 b1 b2 a0 a1 a2` with `a0 = 1`.
pub(crate) type Sos = [f64; 6];

/// Whether a sample rate is usable at all: finite and positive.
pub(crate) fn positive_finite(rate: f64) -> bool {
    rate.is_finite() && rate > 0.0
}

/// Subtracts the mean in place and returns it (0 for an empty slice).
pub(crate) fn demean(x: &mut [f64]) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    let m = x.iter().sum::<f64>() / x.len() as f64;
    for v in x.iter_mut() {
        *v -= m;
    }
    m
}

/// Removes the mean and the least-squares line in place (gdms-eq `Detrend`).
pub(crate) fn detrend(x: &mut [f64]) {
    let n = x.len() as f64;
    if x.len() < 2 {
        demean(x);
        return;
    }
    let (mut sx, mut sy, mut sxx, mut sxy) = (0.0, 0.0, 0.0, 0.0);
    for (i, &v) in x.iter().enumerate() {
        let t = i as f64;
        sx += t;
        sy += v;
        sxx += t * t;
        sxy += t * v;
    }
    let den = n * sxx - sx * sx;
    let b = if den != 0.0 {
        (n * sxy - sx * sy) / den
    } else {
        0.0
    };
    let a = (sy - b * sx) / n;
    for (i, v) in x.iter_mut().enumerate() {
        *v -= a + b * i as f64;
    }
}

/// Even-order Butterworth high-pass by the bilinear transform with the corner
/// pre-warped — ObsPy's `filter("highpass", corners=order, zerophase=False)`
/// as sections (gdms-eq `ButterHighpass`). An odd order is rounded down.
pub(crate) fn butter_highpass(order: usize, fc: f64, fs: f64) -> Vec<Sos> {
    let w = 2.0 * fs * (std::f64::consts::PI * fc / fs).tan();
    let c = 2.0 * fs;
    (0..order / 2)
        .map(|k| {
            let theta = std::f64::consts::PI * (2 * k + 1) as f64 / (2 * order) as f64;
            let b = 2.0 * theta.sin() * w;
            let a0 = c * c + b * c + w * w;
            [
                c * c / a0,
                -2.0 * c * c / a0,
                c * c / a0,
                1.0,
                (2.0 * w * w - 2.0 * c * c) / a0,
                (c * c - b * c + w * w) / a0,
            ]
        })
        .collect()
}

/// The low-pass counterpart of [`butter_highpass`] (gdms-eq `ButterLowpass`).
pub(crate) fn butter_lowpass(order: usize, fc: f64, fs: f64) -> Vec<Sos> {
    let w = 2.0 * fs * (std::f64::consts::PI * fc / fs).tan();
    let c = 2.0 * fs;
    (0..order / 2)
        .map(|k| {
            let theta = std::f64::consts::PI * (2 * k + 1) as f64 / (2 * order) as f64;
            let b = 2.0 * theta.sin() * w;
            let a0 = c * c + b * c + w * w;
            [
                w * w / a0,
                2.0 * w * w / a0,
                w * w / a0,
                1.0,
                (2.0 * w * w - 2.0 * c * c) / a0,
                (c * c - b * c + w * w) / a0,
            ]
        })
        .collect()
}

/// Runs the cascade causally over `x` in place (transposed direct form II).
///
/// With `steady`, each section starts in the state it would hold had the input
/// been `x[0]` forever (scipy `sosfilt_zi` scaled by `x[0]`), so a record that
/// begins off zero enters a high-pass without ringing — the transient that would
/// otherwise hand the picker a false onset at every gap edge (gdms-eq `SosFilt`).
pub(crate) fn sosfilt(sos: &[Sos], x: &mut [f64], steady: bool) {
    let Some(&first) = x.first() else {
        return;
    };
    let mut in0 = first;
    for s in sos {
        let (b0, b1, b2, a1, a2) = (s[0], s[1], s[2], s[4], s[5]);
        let (mut z1, mut z2) = (0.0, 0.0);
        if steady {
            let g = (b0 + b1 + b2) / (1.0 + a1 + a2);
            z2 = (b2 - a2 * g) * in0;
            z1 = (b1 - a1 * g) * in0 + z2;
            in0 *= g;
        }
        for v in x.iter_mut() {
            let u = *v;
            let y = b0 * u + z1;
            z1 = b1 * u - a1 * y + z2;
            z2 = b2 * u - a2 * y;
            *v = y;
        }
    }
}

const KAISER_BETA: f64 = 8.0;
const HALF_TAPS: f64 = 16.0;

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
    }
}

/// Modified Bessel function of the first kind, order 0 (series).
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

/// Interpolates `x`, sampled at `fs_in`, onto a grid at `fs_out` that starts at
/// the same instant (gdms-eq `Resample`): a Kaiser-windowed sinc (β 8, 16 input
/// samples a side), normalised so a constant stays constant up to the edges;
/// going down in rate it low-passes at the output's Nyquist first. The output
/// has `floor((n − 1)·fs_out/fs_in) + 1` samples. Empty for empty input or
/// non-positive rates; a copy when the rates are equal.
pub(crate) fn resample(x: &[f64], fs_in: f64, fs_out: f64) -> Vec<f64> {
    if x.is_empty() || !positive_finite(fs_in) || !positive_finite(fs_out) {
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
    let i0 = bessel_i0(KAISER_BETA);
    let lo = (-a).floor() as i64 + 1;
    let hi = a.ceil() as i64;
    // For a rational ratio the fractional offsets repeat; keep their weights.
    let mut cache: HashMap<i64, Vec<f64>> = HashMap::new();
    let mut out = Vec::with_capacity(m);
    for i in 0..m {
        let u = i as f64 * ratio;
        let fl = u.floor();
        let frac = u - fl;
        let key = (frac * 1e9).round() as i64;
        let kernel = cache.entry(key).or_insert_with(|| {
            (lo..=hi)
                .map(|k| {
                    let d = frac - k as f64;
                    if d.abs() >= a {
                        return 0.0;
                    }
                    let r = d / a;
                    cut * sinc(cut * d) * bessel_i0(KAISER_BETA * (1.0 - r * r).sqrt()) / i0
                })
                .collect()
        });
        let base = fl as i64 + lo;
        let (mut s, mut ws) = (0.0, 0.0);
        for (j, &w) in kernel.iter().enumerate() {
            let k = base + j as i64;
            if k < 0 || k >= n as i64 || w == 0.0 {
                continue;
            }
            s += w * x[k as usize];
            ws += w;
        }
        out.push(if ws != 0.0 { s / ws } else { 0.0 });
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::PathBuf;

    pub(crate) fn fixture(rel: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(rel)
    }

    pub(crate) fn read_f64(rel: &str) -> Vec<f64> {
        let b = std::fs::read(fixture(rel)).expect("fixture");
        b.chunks_exact(8)
            .map(|c| f64::from_le_bytes(c.try_into().expect("8 bytes")))
            .collect()
    }

    pub(crate) fn read_i32(rel: &str) -> Vec<i32> {
        let b = std::fs::read(fixture(rel)).expect("fixture");
        b.chunks_exact(4)
            .map(|c| i32::from_le_bytes(c.try_into().expect("4 bytes")))
            .collect()
    }

    fn max_abs_diff(a: &[f64], b: &[f64]) -> f64 {
        assert_eq!(a.len(), b.len());
        a.iter()
            .zip(b)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f64::max)
    }

    /// Complex gain of the cascade at `f` Hz.
    fn gain(sos: &[Sos], f: f64, fs: f64) -> f64 {
        let w = 2.0 * std::f64::consts::PI * f / fs;
        let (c1, s1, c2, s2) = (w.cos(), -w.sin(), (2.0 * w).cos(), -(2.0 * w).sin());
        sos.iter()
            .map(|s| {
                let nr = s[0] + s[1] * c1 + s[2] * c2;
                let ni = s[1] * s1 + s[2] * s2;
                let dr = 1.0 + s[4] * c1 + s[5] * c2;
                let di = s[4] * s1 + s[5] * s2;
                ((nr * nr + ni * ni) / (dr * dr + di * di)).sqrt()
            })
            .product()
    }

    #[test]
    fn demean_and_detrend() {
        let mut x: Vec<f64> = (0..100).map(|i| 3.0 + 0.5 * i as f64).collect();
        detrend(&mut x);
        assert!(x.iter().all(|v| v.abs() < 1e-9));
        let mut y = vec![1.0, 2.0, 6.0];
        assert_eq!(demean(&mut y), 3.0);
        assert_eq!(y, vec![-2.0, -1.0, 3.0]);
        let mut e: Vec<f64> = vec![];
        assert_eq!(demean(&mut e), 0.0);
        detrend(&mut e);
        let mut one = vec![5.0];
        detrend(&mut one);
        assert_eq!(one, vec![0.0]);
    }

    #[test]
    fn detrend_matches_gdms_eq() {
        let mut x = read_f64("go/detrend_in.f64");
        detrend(&mut x);
        assert!(max_abs_diff(&x, &read_f64("go/detrend_out.f64")) < 1e-9);
    }

    #[test]
    fn butterworth_coefficients_match_gdms_eq() {
        let flat = |s: Vec<Sos>| s.into_iter().flatten().collect::<Vec<f64>>();
        assert!(
            max_abs_diff(
                &flat(butter_highpass(4, 1.0, 100.0)),
                &read_f64("go/sos_hp_4_1_100.f64")
            ) < 1e-15
        );
        assert!(
            max_abs_diff(
                &flat(butter_highpass(2, 4.0, 100.0)),
                &read_f64("go/sos_hp_2_4_100.f64")
            ) < 1e-15
        );
        assert!(
            max_abs_diff(
                &flat(butter_lowpass(4, 10.0, 100.0)),
                &read_f64("go/sos_lp_4_10_100.f64")
            ) < 1e-15
        );
    }

    #[test]
    fn butterworth_gains() {
        let hp = butter_highpass(4, 1.0, 100.0);
        assert!(gain(&hp, 1e-6, 100.0) < 1e-12);
        assert!((gain(&hp, 49.9, 100.0) - 1.0).abs() < 1e-3);
        assert!((gain(&hp, 1.0, 100.0) - 0.5f64.sqrt()).abs() < 1e-9);
        let lp = butter_lowpass(4, 10.0, 100.0);
        assert!((gain(&lp, 0.0, 100.0) - 1.0).abs() < 1e-12);
        assert!(gain(&lp, 50.0, 100.0) < 1e-9);
        assert!((gain(&lp, 10.0, 100.0) - 0.5f64.sqrt()).abs() < 1e-9);
        assert!(butter_highpass(1, 1.0, 100.0).is_empty());
    }

    #[test]
    fn sosfilt_matches_gdms_eq() {
        let x = read_f64("go/hp_steady_in.f64");
        let hp = butter_highpass(4, 1.0, 100.0);
        let mut y = x.clone();
        sosfilt(&hp, &mut y, true);
        let want = read_f64("go/hp_steady_out.f64");
        assert!(
            max_abs_diff(&y, &want) < 1e-9,
            "{}",
            max_abs_diff(&y, &want)
        );
        let mut z = x;
        sosfilt(&hp, &mut z, false);
        assert!(max_abs_diff(&z, &read_f64("go/hp_zero_out.f64")) < 1e-9);
    }

    #[test]
    fn sosfilt_steady_start_has_no_transient() {
        let hp = butter_highpass(4, 1.0, 100.0);
        let mut x = vec![1000.0; 500];
        sosfilt(&hp, &mut x, true);
        assert!(x.iter().all(|v| v.abs() < 1e-6), "{:?}", &x[..3]);
        let mut y = vec![1000.0; 500];
        sosfilt(&hp, &mut y, false);
        assert!(y[0].abs() > 100.0);
        let mut e: Vec<f64> = vec![];
        sosfilt(&hp, &mut e, true);
    }

    #[test]
    fn resample_matches_gdms_eq() {
        let x = read_f64("go/resample_in.f64");
        for (fi, fo) in [
            (20.0, 100.0),
            (40.0, 100.0),
            (50.0, 100.0),
            (125.0, 100.0),
            (200.0, 100.0),
            (100.0, 40.0),
        ] {
            let got = resample(&x, fi, fo);
            let want = read_f64(&format!("go/resample_{fi}_{fo}.f64"));
            assert_eq!(got.len(), want.len(), "{fi}->{fo}");
            let d = max_abs_diff(&got, &want);
            assert!(d < 1e-12, "{fi}->{fo}: {d}");
        }
    }

    #[test]
    fn resample_properties() {
        let c = resample(&[7.0; 400], 40.0, 100.0);
        assert_eq!(c.len(), 998);
        assert!(c.iter().all(|v| (v - 7.0).abs() < 1e-12));
        let x: Vec<f64> = (0..400)
            .map(|i| (2.0 * std::f64::consts::PI * 2.0 * i as f64 / 40.0).sin())
            .collect();
        let y = resample(&x, 40.0, 100.0);
        for (i, v) in y.iter().enumerate().skip(100).take(y.len() - 200) {
            let want = (2.0 * std::f64::consts::PI * 2.0 * i as f64 / 100.0).sin();
            assert!((v - want).abs() < 1e-3, "{i}: {v} vs {want}");
        }
        assert_eq!(resample(&x, 40.0, 40.0), x);
        assert!(resample(&[], 40.0, 100.0).is_empty());
        assert!(resample(&x, 0.0, 100.0).is_empty());
        assert!(resample(&x, 40.0, f64::NAN).is_empty());
    }
}
