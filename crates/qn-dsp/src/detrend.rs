//! Baseline removal: mean (constant) and least-squares line (linear).
//!
//! `NaN` samples (gaps) are ignored when the mean or the line is estimated and
//! stay `NaN`; every finite sample is corrected.

use serde::{Deserialize, Serialize};

/// What [`detrend`] removes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Detrend {
    /// Nothing.
    None,
    /// The mean (scipy `detrend="constant"`).
    #[default]
    Constant,
    /// The least-squares straight line (scipy `detrend="linear"`).
    Linear,
}

/// Subtracts the mean of the finite samples in place and returns it — the
/// port of gdms-eq `dsp.Demean`. Returns 0 (and changes nothing) for an empty
/// or all-`NaN` input.
pub fn demean(x: &mut [f64]) -> f64 {
    let (mut s, mut n) = (0.0, 0usize);
    for &v in x.iter().filter(|v| v.is_finite()) {
        s += v;
        n += 1;
    }
    if n == 0 {
        return 0.0;
    }
    let m = s / n as f64;
    for v in x.iter_mut() {
        *v -= m;
    }
    m
}

/// Removes the least-squares line `a + b·i` (abscissa = sample index) in
/// place — the port of gdms-eq `dsp.Detrend`, whose sums it reproduces. Fewer
/// than two finite samples fall back to [`demean`].
pub fn detrend_linear(x: &mut [f64]) {
    let finite = x.iter().filter(|v| v.is_finite()).count();
    if finite < 2 {
        demean(x);
        return;
    }
    let n = finite as f64;
    let (mut sx, mut sy, mut sxx, mut sxy) = (0.0, 0.0, 0.0, 0.0);
    for (i, &v) in x.iter().enumerate() {
        if !v.is_finite() {
            continue;
        }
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

/// Removes the baseline `kind` in place.
pub fn detrend(x: &mut [f64], kind: Detrend) {
    match kind {
        Detrend::None => {}
        Detrend::Constant => {
            demean(x);
        }
        Detrend::Linear => detrend_linear(x),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demean_returns_mean_and_skips_nan() {
        let mut x = vec![1.0, f64::NAN, 3.0];
        assert_eq!(demean(&mut x), 2.0);
        assert_eq!(x[0], -1.0);
        assert!(x[1].is_nan());
        assert_eq!(x[2], 1.0);
        let mut e: Vec<f64> = vec![];
        assert_eq!(demean(&mut e), 0.0);
        let mut n = vec![f64::NAN; 3];
        assert_eq!(demean(&mut n), 0.0);
        assert!(n.iter().all(|v| v.is_nan()));
    }

    #[test]
    fn linear_removes_a_line_exactly() {
        let mut x: Vec<f64> = (0..50).map(|i| 3.0 - 0.25 * i as f64).collect();
        detrend_linear(&mut x);
        assert!(x.iter().all(|v| v.abs() < 1e-12));
        // With a gap the line is fitted to what is there.
        let mut x: Vec<f64> = (0..50).map(|i| 1.0 + 2.0 * i as f64).collect();
        x[10] = f64::NAN;
        detrend_linear(&mut x);
        assert!(x[10].is_nan());
        assert!(x.iter().filter(|v| v.is_finite()).all(|v| v.abs() < 1e-10));
    }

    #[test]
    fn linear_short_falls_back_to_demean() {
        let mut x = vec![5.0];
        detrend_linear(&mut x);
        assert_eq!(x, vec![0.0]);
        let mut x = vec![f64::NAN, 4.0];
        detrend_linear(&mut x);
        assert_eq!(x[1], 0.0);
    }

    #[test]
    fn detrend_dispatch() {
        let base: Vec<f64> = (0..10).map(|i| 1.0 + i as f64).collect();
        let mut x = base.clone();
        detrend(&mut x, Detrend::None);
        assert_eq!(x, base);
        detrend(&mut x, Detrend::Constant);
        assert!((x.iter().sum::<f64>()).abs() < 1e-12);
        detrend(&mut x, Detrend::Linear);
        assert!(x.iter().all(|v| v.abs() < 1e-12));
        assert_eq!(Detrend::default(), Detrend::Constant);
    }
}
