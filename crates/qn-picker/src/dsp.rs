//! The few filters the pickers need, delegating baselines, steady-state
//! filtering, and Kaiser-sinc resampling to `qn-dsp`, while keeping gdms-eq's
//! per-section Butterworth factorisation for bit-exact parity.

/// One second-order section, re-exported from `qn-dsp`.
pub(crate) type Sos = qn_dsp::Sos;

/// Whether a sample rate is usable at all: finite and positive.
pub(crate) fn positive_finite(rate: f64) -> bool {
    rate.is_finite() && rate > 0.0
}

/// Subtracts the mean in place and returns it (0 for an empty slice).
pub(crate) fn demean(x: &mut [f64]) -> f64 {
    qn_dsp::demean(x)
}

/// Removes the mean and the least-squares line in place (gdms-eq `Detrend`).
pub(crate) fn detrend(x: &mut [f64]) {
    qn_dsp::detrend_linear(x);
}

/// Even-order Butterworth high-pass by the bilinear transform with the corner
/// pre-warped — ObsPy's `filter("highpass", corners=order, zerophase=False)`
/// as sections (gdms-eq `ButterHighpass`). An odd order is rounded down.
pub(crate) fn butter_highpass(order: usize, fc: f64, fs: f64) -> Vec<Sos> {
    butter_sections(order, fc, fs, true)
}

/// The low-pass counterpart of [`butter_highpass`] (gdms-eq `ButterLowpass`).
/// No picker filters with it; the tests keep it to pin the shared section
/// builder against gdms-eq.
#[cfg(test)]
pub(crate) fn butter_lowpass(order: usize, fc: f64, fs: f64) -> Vec<Sos> {
    butter_sections(order, fc, fs, false)
}

/// The sections shared by [`butter_highpass`] and [`butter_lowpass`]; only
/// the numerator differs.
fn butter_sections(order: usize, fc: f64, fs: f64, high: bool) -> Vec<Sos> {
    let w = 2.0 * fs * (std::f64::consts::PI * fc / fs).tan();
    let c = 2.0 * fs;
    (0..order / 2)
        .map(|k| {
            let theta = std::f64::consts::PI * (2 * k + 1) as f64 / (2 * order) as f64;
            let b = 2.0 * theta.sin() * w;
            let a0 = c * c + b * c + w * w;
            let num = if high {
                [c * c / a0, -2.0 * c * c / a0, c * c / a0]
            } else {
                [w * w / a0, 2.0 * w * w / a0, w * w / a0]
            };
            Sos::from_row([
                num[0],
                num[1],
                num[2],
                1.0,
                (2.0 * w * w - 2.0 * c * c) / a0,
                (c * c - b * c + w * w) / a0,
            ])
        })
        .collect()
}

/// Runs the cascade causally over `x` in place (transposed direct form II).
pub(crate) fn sosfilt(sos: &[Sos], x: &mut [f64], steady: bool) {
    if steady {
        qn_dsp::sosfilt_steady(sos, x);
    } else {
        qn_dsp::sosfilt(sos, x);
    }
}

/// Interpolates `x`, sampled at `fs_in`, onto a grid at `fs_out` starting at
/// the same instant (gdms-eq `Resample`, via `qn-dsp`).
pub(crate) fn resample(x: &[f64], fs_in: f64, fs_out: f64) -> Vec<f64> {
    qn_dsp::resample(x, fs_in, fs_out)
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
        b.as_chunks::<8>()
            .0
            .iter()
            .map(|c| f64::from_le_bytes(*c))
            .collect()
    }

    pub(crate) fn read_i32(rel: &str) -> Vec<i32> {
        let b = std::fs::read(fixture(rel)).expect("fixture");
        b.as_chunks::<4>()
            .0
            .iter()
            .map(|c| i32::from_le_bytes(*c))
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
                let nr = s.b[0] + s.b[1] * c1 + s.b[2] * c2;
                let ni = s.b[1] * s1 + s.b[2] * s2;
                let dr = 1.0 + s.a[1] * c1 + s.a[2] * c2;
                let di = s.a[1] * s1 + s.a[2] * s2;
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
        let flat = |s: Vec<Sos>| s.into_iter().flat_map(|x| x.to_row()).collect::<Vec<f64>>();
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

    /// Verbatim copies of the high- and low-pass designs before they shared
    /// one section builder.
    fn old_butter_highpass(order: usize, fc: f64, fs: f64) -> Vec<Sos> {
        let w = 2.0 * fs * (std::f64::consts::PI * fc / fs).tan();
        let c = 2.0 * fs;
        (0..order / 2)
            .map(|k| {
                let theta = std::f64::consts::PI * (2 * k + 1) as f64 / (2 * order) as f64;
                let b = 2.0 * theta.sin() * w;
                let a0 = c * c + b * c + w * w;
                Sos::from_row([
                    c * c / a0,
                    -2.0 * c * c / a0,
                    c * c / a0,
                    1.0,
                    (2.0 * w * w - 2.0 * c * c) / a0,
                    (c * c - b * c + w * w) / a0,
                ])
            })
            .collect()
    }

    fn old_butter_lowpass(order: usize, fc: f64, fs: f64) -> Vec<Sos> {
        let w = 2.0 * fs * (std::f64::consts::PI * fc / fs).tan();
        let c = 2.0 * fs;
        (0..order / 2)
            .map(|k| {
                let theta = std::f64::consts::PI * (2 * k + 1) as f64 / (2 * order) as f64;
                let b = 2.0 * theta.sin() * w;
                let a0 = c * c + b * c + w * w;
                Sos::from_row([
                    w * w / a0,
                    2.0 * w * w / a0,
                    w * w / a0,
                    1.0,
                    (2.0 * w * w - 2.0 * c * c) / a0,
                    (c * c - b * c + w * w) / a0,
                ])
            })
            .collect()
    }

    #[test]
    fn butterworth_coefficient_bits_are_pinned() {
        let bits = |s: &[Sos]| -> Vec<u64> {
            s.iter()
                .flat_map(|x| x.to_row())
                .map(f64::to_bits)
                .collect()
        };
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for order in [1, 2, 3, 4, 6, 8, 10] {
            for fs in [20.0, 40.0, 50.0, 100.0, 200.0] {
                for fc in [0.05, 0.5, 1.0, 2.0, 4.0, 7.5, 9.99] {
                    let (hp, lp) = (
                        butter_highpass(order, fc, fs),
                        butter_lowpass(order, fc, fs),
                    );
                    assert_eq!(bits(&hp), bits(&old_butter_highpass(order, fc, fs)));
                    assert_eq!(bits(&lp), bits(&old_butter_lowpass(order, fc, fs)));
                    for b in bits(&hp).into_iter().chain(bits(&lp)) {
                        h = (h ^ b).wrapping_mul(0x0000_0100_0000_01b3);
                    }
                }
            }
        }
        // The design goes through the platform libm (`tan`, `cos`), whose last
        // bits differ between macOS and glibc: the constant pins the platform
        // it was captured on (Apple Silicon macOS); the copy check runs anywhere.
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            assert_eq!(
                h, 9_691_346_474_353_007_685,
                "FNV-1a over every coefficient's bits"
            );
        }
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
