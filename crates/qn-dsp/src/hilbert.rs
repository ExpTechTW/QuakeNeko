//! The analytic signal and envelope of a real record by the discrete
//! Hilbert transform, as `scipy.signal.hilbert`: the record's DFT with its
//! negative frequencies zeroed and its positive ones doubled, transformed
//! back. No padding: the transform treats the record as one period of a
//! periodic signal, so it is exact for a band-limited periodic record and
//! wraps a little energy from one end to the other otherwise (taper first).

use std::cell::RefCell;
use std::sync::Arc;

use num_complex::Complex64;
use rustfft::{Fft, FftPlanner};

use crate::spectrum::rfft;

thread_local! {
    static PLANNER: RefCell<FftPlanner<f64>> = RefCell::new(FftPlanner::new());
}

fn plan_inverse(n: usize) -> Arc<dyn Fft<f64>> {
    PLANNER.with(|p| p.borrow_mut().plan_fft_inverse(n))
}

/// The analytic signal of `x`, `x + i·H[x]`, equal (to rounding) to
/// `scipy.signal.hilbert(x)`: its real part is `x`, its imaginary part the
/// Hilbert transform of `x`. An empty `x` gives an empty output; a
/// non-finite sample poisons every output (`NaN`).
pub fn analytic_signal(x: &[f64]) -> Vec<Complex64> {
    let n = x.len();
    if n == 0 {
        return Vec::new();
    }
    let spec = rfft(x, n);
    let half = n / 2;
    let mut full = vec![Complex64::new(0.0, 0.0); n];
    full[0] = spec[0];
    if n.is_multiple_of(2) {
        for k in 1..half {
            full[k] = spec[k] * 2.0;
        }
        full[half] = spec[half];
    } else {
        for k in 1..=half {
            full[k] = spec[k] * 2.0;
        }
    }
    plan_inverse(n).process(&mut full);
    let s = 1.0 / n as f64;
    full.iter_mut().for_each(|v| *v *= s);
    full
}

/// The envelope of `x`: the modulus of its [`analytic_signal`],
/// `|x + i·H[x]|` (ObsPy `obspy.signal.filter.envelope`, scipy
/// `abs(hilbert(x))`). Same length as `x`; `NaN` everywhere when a sample
/// is not finite.
pub fn envelope(x: &[f64]) -> Vec<f64> {
    analytic_signal(x).iter().map(|z| z.norm()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_abs_diff_eq;
    use std::f64::consts::PI;

    fn wave(n: usize, f: impl Fn(f64) -> f64) -> Vec<f64> {
        (0..n).map(|i| f(i as f64 / n as f64)).collect()
    }

    #[test]
    fn matches_scipy_on_short_records() {
        // scipy.signal.hilbert([1, 2, 3, 4]) = [1+1j, 2-1j, 3-1j, 4+1j];
        // scipy.signal.hilbert([1, 2, 3]) = [1+j/√3, 2-2j/√3, 3+j/√3].
        let z = analytic_signal(&[1.0, 2.0, 3.0, 4.0]);
        let want = [(1.0, 1.0), (2.0, -1.0), (3.0, -1.0), (4.0, 1.0)];
        for (z, (re, im)) in z.iter().zip(want) {
            assert_abs_diff_eq!(z.re, re, epsilon = 1e-12);
            assert_abs_diff_eq!(z.im, im, epsilon = 1e-12);
        }
        let r = 1.0 / 3f64.sqrt();
        let z = analytic_signal(&[1.0, 2.0, 3.0]);
        let want = [(1.0, r), (2.0, -2.0 * r), (3.0, r)];
        for (z, (re, im)) in z.iter().zip(want) {
            assert_abs_diff_eq!(z.re, re, epsilon = 1e-12);
            assert_abs_diff_eq!(z.im, im, epsilon = 1e-12);
        }
    }

    #[test]
    fn a_periodic_cosine_turns_into_its_sine() {
        for n in [64, 65, 1000, 1001] {
            let x = wave(n, |t| (2.0 * PI * 7.0 * t + 0.3).cos());
            let z = analytic_signal(&x);
            for (i, z) in z.iter().enumerate() {
                let t = i as f64 / n as f64;
                assert_abs_diff_eq!(z.re, x[i], epsilon = 1e-10);
                assert_abs_diff_eq!(z.im, (2.0 * PI * 7.0 * t + 0.3).sin(), epsilon = 1e-10);
            }
            for e in envelope(&x) {
                assert_abs_diff_eq!(e, 1.0, epsilon = 1e-10);
            }
        }
    }

    #[test]
    fn the_envelope_of_an_am_signal_is_its_modulation() {
        // (1 + 0.5 cos 3ωt) cos 40ωt holds only frequencies 37, 40 and 43:
        // all positive, so its envelope is the modulation exactly.
        let n = 2048;
        let m = |t: f64| 1.0 + 0.5 * (2.0 * PI * 3.0 * t).cos();
        let x = wave(n, |t| m(t) * (2.0 * PI * 40.0 * t).cos());
        for (i, e) in envelope(&x).iter().enumerate() {
            assert_abs_diff_eq!(*e, m(i as f64 / n as f64), epsilon = 1e-10);
        }
    }

    #[test]
    fn the_real_part_is_the_record() {
        let x: Vec<f64> = (0..777).map(|i| ((i * 37 % 101) as f64).sin()).collect();
        for (z, x) in analytic_signal(&x).iter().zip(&x) {
            assert_abs_diff_eq!(z.re, *x, epsilon = 1e-10);
        }
    }

    #[test]
    fn edge_inputs() {
        assert!(analytic_signal(&[]).is_empty());
        assert!(envelope(&[]).is_empty());
        assert_eq!(envelope(&[-2.5]), vec![2.5]);
        for e in envelope(&[3.0; 10]) {
            assert_abs_diff_eq!(e, 3.0, epsilon = 1e-12);
        }
        let e = envelope(&[1.0, f64::NAN, 2.0, 0.0]);
        assert!(e.iter().all(|v| v.is_nan()));
    }
}
