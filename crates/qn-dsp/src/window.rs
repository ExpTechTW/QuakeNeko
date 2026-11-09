//! Window functions (scipy `get_window`) and time-domain tapers (ObsPy
//! `Trace.taper`, ObsPy `cosine_taper`, and gdms-eq's taper by seconds).

use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// A data window, as scipy's `get_window` names them.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Window {
    /// All ones (`boxcar`).
    Rectangular,
    /// `hann`.
    Hann,
    /// `hamming` (0.54 / 0.46).
    Hamming,
    /// `blackman` (0.42 / 0.50 / 0.08).
    Blackman,
    /// `("tukey", alpha)`: a flat top with cosine edges spanning `alpha` of
    /// the window (0 = rectangular, 1 = Hann).
    Tukey(f64),
}

impl Window {
    /// `n` window coefficients, equal to `scipy.signal.get_window(w, n,
    /// fftbins=periodic)`: periodic windows (for spectral analysis) are the
    /// first `n` points of the symmetric window of length `n + 1`.
    /// `n == 0` gives an empty vector, `n == 1` gives `[1.0]`.
    pub fn coefficients(&self, n: usize, periodic: bool) -> Vec<f64> {
        if n <= 1 {
            return vec![1.0; n];
        }
        let m = if periodic { n + 1 } else { n };
        let mut w = match *self {
            Window::Rectangular => vec![1.0; m],
            Window::Hann => general_cosine(m, &[0.5, 0.5]),
            Window::Hamming => general_cosine(m, &[0.54, 0.46]),
            Window::Blackman => general_cosine(m, &[0.42, 0.50, 0.08]),
            Window::Tukey(alpha) => tukey(m, alpha),
        };
        w.truncate(n);
        w
    }
}

/// `numpy.linspace(start, stop, num)` (endpoint included).
fn linspace(start: f64, stop: f64, num: usize) -> Vec<f64> {
    match num {
        0 => vec![],
        1 => vec![start],
        _ => {
            let step = (stop - start) / (num - 1) as f64;
            let mut v: Vec<f64> = (0..num).map(|i| start + i as f64 * step).collect();
            v[num - 1] = stop;
            v
        }
    }
}

/// scipy `general_cosine(m, a)` (symmetric), `m >= 2`.
fn general_cosine(m: usize, a: &[f64]) -> Vec<f64> {
    let fac = linspace(-PI, PI, m);
    let mut w = vec![0.0; m];
    for (k, &ak) in a.iter().enumerate() {
        for (wi, &f) in w.iter_mut().zip(&fac) {
            *wi += ak * (k as f64 * f).cos();
        }
    }
    w
}

/// scipy `tukey(m, alpha, sym=True)`, `m >= 2`.
fn tukey(m: usize, alpha: f64) -> Vec<f64> {
    if alpha.is_nan() || alpha <= 0.0 {
        return vec![1.0; m];
    }
    if alpha >= 1.0 {
        return general_cosine(m, &[0.5, 0.5]);
    }
    let mm1 = (m - 1) as f64;
    let width = (alpha * mm1 / 2.0).floor() as usize;
    (0..m)
        .map(|i| {
            let n = i as f64;
            if i <= width {
                0.5 * (1.0 + (PI * (-1.0 + 2.0 * n / alpha / mm1)).cos())
            } else if i < m - width - 1 {
                1.0
            } else {
                0.5 * (1.0 + (PI * (-2.0 / alpha + 1.0 + 2.0 * n / alpha / mm1)).cos())
            }
        })
        .collect()
}

/// The shape of [`taper`]'s ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaperKind {
    /// ObsPy `type="hann"` (scipy symmetric Hann).
    Hann,
    /// ObsPy `type="cosine"` (ObsPy `cosine_taper` with `p = 1`).
    Cosine,
}

/// Tapers both ends in place, equal to ObsPy `Trace.taper(max_percentage =
/// max_fraction, type, side="both")`: each end of `int(max_fraction · n)`
/// samples (at most `n / 2`) follows half of a window of length `2·wlen + 1`
/// (or `2·wlen` when that is `n`). `NaN` samples stay `NaN`; a non-finite or
/// non-positive fraction leaves `x` unchanged.
pub fn taper(x: &mut [f64], max_fraction: f64, kind: TaperKind) {
    let n = x.len();
    if n == 0 || !max_fraction.is_finite() || max_fraction <= 0.0 {
        return;
    }
    let wlen = ((max_fraction * n as f64) as usize).min(n / 2);
    if wlen == 0 {
        return;
    }
    let len = if 2 * wlen == n {
        2 * wlen
    } else {
        2 * wlen + 1
    };
    let sides = match kind {
        TaperKind::Hann => Window::Hann.coefficients(len, false),
        TaperKind::Cosine => cosine_taper(len, 1.0, true, false),
    };
    for i in 0..wlen {
        x[i] *= sides[i];
        x[n - wlen + i] *= sides[len - wlen + i];
    }
}

/// ObsPy `obspy.signal.invsim.cosine_taper(npts, p, halfcosine, sactaper)`
/// (without its frequency form): a window of `npts` that rises over
/// `p / 2` of the samples at each end. `halfcosine` gives the
/// `0.5·(1 − cos)` shape, otherwise a quarter cosine; `sactaper` widens the
/// flat part by one sample at each end as SAC does. A `p` outside `[0, 1]`
/// is clamped. Tiny `npts` follow ObsPy's index arithmetic; the
/// combinations for which ObsPy itself raises (`npts = 1` with `sactaper`)
/// give all ones.
pub fn cosine_taper(npts: usize, p: f64, halfcosine: bool, sactaper: bool) -> Vec<f64> {
    if npts == 0 {
        return vec![];
    }
    let p = if p.is_nan() { 0.0 } else { p.clamp(0.0, 1.0) };
    let n = npts as isize;
    let frac = if p == 0.0 || p == 1.0 {
        (npts as f64 * p / 2.0) as isize
    } else {
        (npts as f64 * p / 2.0 + 0.5) as isize
    };
    let idx1: isize = 0;
    let mut idx2 = frac - 1;
    let mut idx3 = n - frac;
    let idx4 = n - 1;
    if sactaper {
        idx2 += 1;
        idx3 -= 1;
    }
    if idx1 == idx2 {
        idx2 += 1;
    }
    if idx3 == idx4 {
        idx3 -= 1;
    }
    let mut w = vec![0.0; npts];
    // Python slice `w[a:b] = f(arange(a, b))`; skipped (as ObsPy would fail)
    // when negative indices make the two lengths differ.
    let mut assign = |a: isize, b: isize, f: &dyn Fn(f64) -> f64| -> bool {
        let norm = |i: isize| if i < 0 { (i + n).max(0) } else { i.min(n) };
        let (sa, sb) = (norm(a), norm(b));
        let lhs = (sb - sa).max(0);
        let rhs = (b - a).max(0);
        if lhs != rhs {
            return false;
        }
        for k in 0..lhs {
            w[(sa + k) as usize] = f((a + k) as f64);
        }
        true
    };
    let (f1, f2, f3, f4) = (idx1 as f64, idx2 as f64, idx3 as f64, idx4 as f64);
    let ok = if halfcosine {
        assign(idx1, idx2 + 1, &|i| {
            0.5 * (1.0 - (PI * (i - f1) / (f2 - f1)).cos())
        }) && assign(idx2 + 1, idx3, &|_| 1.0)
            && assign(idx3, idx4 + 1, &|i| {
                0.5 * (1.0 + (PI * (f3 - i) / (f4 - f3)).cos())
            })
    } else {
        assign(idx1, idx2 + 1, &|i| {
            (-(PI / 2.0 * (f2 - i) / (f2 - f1))).cos()
        }) && assign(idx2 + 1, idx3, &|_| 1.0)
            && assign(idx3, idx4 + 1, &|i| (PI / 2.0 * (f3 - i) / (f4 - f3)).cos())
    };
    if !ok {
        return vec![1.0; npts];
    }
    if idx1 == idx2 {
        w[0] = 0.0;
    }
    if idx3 == idx4 && (0..n).contains(&idx3) {
        w[idx3 as usize] = 0.0;
    }
    w
}

/// Tapers `seconds` at each end with a Hann half-window, in place — the taper
/// gdms-eq's `WoodAndersonTrace` and `RemoveResponse` apply:
/// `nt = min(int(seconds·fs), n/2)`, `w(i) = 0.5·(1 − cos(π·i/nt))` for the
/// first `nt` samples and mirrored at the end. Non-finite or non-positive
/// `seconds`/`fs` leave `x` unchanged.
pub fn taper_seconds(x: &mut [f64], fs: f64, seconds: f64) {
    let n = x.len();
    let len = seconds * fs;
    if !(len.is_finite() && len > 0.0) {
        return;
    }
    let nt = (len as usize).min(n / 2);
    if nt == 0 {
        return;
    }
    let w = |i: usize| 0.5 * (1.0 - (PI * i as f64 / nt as f64).cos());
    for (i, v) in x.iter_mut().enumerate() {
        if i < nt {
            *v *= w(i);
        } else if n - 1 - i < nt {
            *v *= w(n - 1 - i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_and_symmetric_windows() {
        for w in [
            Window::Rectangular,
            Window::Hann,
            Window::Hamming,
            Window::Blackman,
            Window::Tukey(0.5),
        ] {
            assert!(w.coefficients(0, true).is_empty());
            assert_eq!(w.coefficients(1, false), vec![1.0]);
            let s = w.coefficients(9, false);
            for i in 0..9 {
                assert!((s[i] - s[8 - i]).abs() < 1e-15, "{w:?} not symmetric");
            }
            // Periodic = symmetric of n + 1 without its last point.
            let p = w.coefficients(8, true);
            assert_eq!(p.len(), 8);
            assert!(p.iter().zip(&s).all(|(a, b)| (a - b).abs() < 1e-15));
        }
        let h = Window::Hann.coefficients(5, false);
        assert!(h[0].abs() < 1e-15 && (h[2] - 1.0).abs() < 1e-15 && (h[1] - 0.5).abs() < 1e-15);
        assert_eq!(Window::Tukey(0.0).coefficients(6, false), vec![1.0; 6]);
        assert_eq!(Window::Tukey(f64::NAN).coefficients(3, false), vec![1.0; 3]);
        assert_eq!(
            Window::Tukey(1.0).coefficients(7, true),
            Window::Hann.coefficients(7, true)
        );
    }

    #[test]
    fn taper_leaves_middle_and_zeroes_ends() {
        let mut x = vec![1.0; 100];
        taper(&mut x, 0.1, TaperKind::Hann);
        assert_eq!(x[0], 0.0);
        assert_eq!(x[99], 0.0);
        assert!(x[10..90].iter().all(|&v| v == 1.0));
        assert!(x[5] > 0.0 && x[5] < 1.0);
        let mut y = vec![1.0; 100];
        taper(&mut y, 0.0, TaperKind::Cosine);
        assert_eq!(y, vec![1.0; 100]);
        taper(&mut y, f64::NAN, TaperKind::Cosine);
        assert_eq!(y, vec![1.0; 100]);
        let mut e: Vec<f64> = vec![];
        taper(&mut e, 0.5, TaperKind::Hann);
        // A huge fraction is limited to half the record.
        let mut z = vec![1.0; 10];
        taper(&mut z, 3.0, TaperKind::Hann);
        assert_eq!(z[0], 0.0);
    }

    #[test]
    fn cosine_taper_edge_cases() {
        assert!(cosine_taper(0, 0.1, true, false).is_empty());
        let w = cosine_taper(100, 0.1, true, false);
        assert_eq!(w[0], 0.0);
        assert_eq!(w[99], 0.0);
        assert_eq!(w[50], 1.0);
        // ObsPy raises for one sample with sactaper; we give ones.
        assert_eq!(cosine_taper(1, 0.05, false, true), vec![1.0]);
        let w2 = cosine_taper(2, 0.05, false, true);
        assert_eq!(w2.len(), 2);
        assert!((w2[0] - 1.0).abs() < 1e-15 && w2[1].abs() < 1e-15);
    }

    #[test]
    fn taper_seconds_matches_gdms_shape() {
        let mut x = vec![1.0; 21];
        taper_seconds(&mut x, 10.0, 0.4); // nt = 4
        assert_eq!(x[0], 0.0);
        assert!((x[2] - 0.5).abs() < 1e-15);
        assert_eq!(x[4], 1.0);
        assert_eq!(x[20], 0.0);
        assert!((x[18] - 0.5).abs() < 1e-15);
        let mut y = vec![1.0; 4];
        taper_seconds(&mut y, 100.0, 10.0); // limited to n/2 = 2
        assert_eq!(y[0], 0.0);
        assert_eq!(y[3], 0.0);
        let mut z = vec![1.0; 4];
        taper_seconds(&mut z, f64::NAN, 1.0);
        assert_eq!(z, vec![1.0; 4]);
    }
}
