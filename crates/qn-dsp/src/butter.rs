//! Butterworth filter design as second-order sections, following scipy's
//! `butter(..., output="sos", fs=fs)` step for step: the analogue prototype
//! (`buttap`), the frequency transform (`lp2lp_zpk`, `lp2hp_zpk`,
//! `lp2bp_zpk`, `lp2bs_zpk`) with corners pre-warped by `2·fs·tan(π·f/fs)`,
//! the bilinear transform (`bilinear_zpk`), and `zpk2sos` with
//! `pairing="nearest"` (sections ordered with the poles closest to the unit
//! circle last, the overall gain in the first section).

use crate::error::{Result, invalid};
use num_complex::Complex64;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// One second-order section `(b0 + b1 z⁻¹ + b2 z⁻²) / (a0 + a1 z⁻¹ + a2 z⁻²)`
/// with `a[0] == 1`, the row layout scipy uses (`[b0, b1, b2, a0, a1, a2]`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sos {
    /// Numerator `b0, b1, b2`.
    pub b: [f64; 3],
    /// Denominator `a0 (= 1), a1, a2`.
    pub a: [f64; 3],
}

impl Sos {
    /// From a scipy-style row `[b0, b1, b2, a0, a1, a2]`.
    pub const fn from_row(r: [f64; 6]) -> Self {
        Self {
            b: [r[0], r[1], r[2]],
            a: [r[3], r[4], r[5]],
        }
    }

    /// As a scipy-style row `[b0, b1, b2, a0, a1, a2]`.
    pub fn to_row(&self) -> [f64; 6] {
        [
            self.b[0], self.b[1], self.b[2], self.a[0], self.a[1], self.a[2],
        ]
    }

    /// The section's gain at DC, `Σb / Σa` (`H(z = 1)`).
    pub fn dc_gain(&self) -> f64 {
        (self.b[0] + self.b[1] + self.b[2]) / (self.a[0] + self.a[1] + self.a[2])
    }
}

/// A filter's pass band, corners in Hz.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Band {
    /// Passes below the corner.
    Lowpass(f64),
    /// Passes above the corner.
    Highpass(f64),
    /// Passes between the corners `(low, high)`.
    Bandpass(f64, f64),
    /// Rejects between the corners `(low, high)`.
    Bandstop(f64, f64),
}

/// A digital filter as zeros, poles and gain (z-plane).
#[derive(Clone, Debug, PartialEq)]
pub struct Zpk {
    /// Zeros.
    pub z: Vec<Complex64>,
    /// Poles.
    pub p: Vec<Complex64>,
    /// Gain.
    pub k: f64,
}

/// Butterworth design as second-order sections, equal (to rounding) to
/// `scipy.signal.butter(order, Wn, btype, output="sos", fs=fs)`.
///
/// Errors: `order == 0`, a non-positive or non-finite `fs`, a corner not in
/// `(0, fs/2)`, or band corners not increasing.
pub fn butter(order: usize, band: Band, fs: f64) -> Result<Vec<Sos>> {
    Ok(zpk2sos(&butter_zpk(order, band, fs)?))
}

/// Butterworth design as zeros, poles and gain, equal (to rounding) to
/// `scipy.signal.butter(order, Wn, btype, output="zpk", fs=fs)`.
pub fn butter_zpk(order: usize, band: Band, fs: f64) -> Result<Zpk> {
    if order == 0 {
        return Err(invalid("order", "must be at least 1"));
    }
    if order > 200 {
        return Err(invalid("order", format!("{order} is unreasonably large")));
    }
    crate::error::check_rate("fs", fs)?;
    let nyq = fs / 2.0;
    let norm = |f: f64| -> Result<f64> {
        let wn = f / nyq;
        if !(wn.is_finite() && wn > 0.0 && wn < 1.0) {
            return Err(invalid(
                "band",
                format!("corner {f} Hz must be in (0, {nyq}) Hz"),
            ));
        }
        Ok(wn)
    };
    // scipy: Wn normalised to Nyquist, then fs = 2 and warped = 2·fs·tan(π·Wn/fs).
    let warp = |wn: f64| 4.0 * (PI * wn / 2.0).tan();
    let (z, p, k) = buttap(order);
    let (z, p, k) = match band {
        Band::Lowpass(f) => lp2lp(z, p, k, warp(norm(f)?)),
        Band::Highpass(f) => lp2hp(z, p, k, warp(norm(f)?)),
        Band::Bandpass(lo, hi) | Band::Bandstop(lo, hi) => {
            let (a, b) = (norm(lo)?, norm(hi)?);
            if a >= b {
                return Err(invalid(
                    "band",
                    format!("low corner {lo} must be below high corner {hi}"),
                ));
            }
            let (w0, w1) = (warp(a), warp(b));
            let bw = w1 - w0;
            let wo = (w0 * w1).sqrt();
            if matches!(band, Band::Bandpass(..)) {
                lp2bp(z, p, k, wo, bw)
            } else {
                lp2bs(z, p, k, wo, bw)
            }
        }
    };
    let (z, p, k) = bilinear(z, p, k, 2.0);
    Ok(Zpk { z, p, k })
}

type Zp = (Vec<Complex64>, Vec<Complex64>, f64);

/// Complex division as numpy computes it (Smith's algorithm, with the fused
/// multiply-adds its arm64 build contracts the expressions into), so that
/// pole positions — and hence scipy's tie-breaking between nearly
/// equidistant poles and zeros in `zpk2sos` — agree to the last bit.
fn cdiv(a: Complex64, b: Complex64) -> Complex64 {
    let (ar, ai, br, bi) = (a.re, a.im, b.re, b.im);
    if br.abs() >= bi.abs() {
        if br == 0.0 && bi == 0.0 {
            return Complex64::new(ar / br.abs(), ai / br.abs());
        }
        let rat = bi / br;
        let scl = 1.0 / bi.mul_add(rat, br);
        Complex64::new(ai.mul_add(rat, ar) * scl, (-ar).mul_add(rat, ai) * scl)
    } else {
        let rat = br / bi;
        let scl = 1.0 / br.mul_add(rat, bi);
        Complex64::new(ar.mul_add(rat, ai) * scl, ai.mul_add(rat, -ar) * scl)
    }
}

/// Principal complex square root by the C99 `csqrt` algorithm numpy uses.
fn csqrt(z: Complex64) -> Complex64 {
    let (a, b) = (z.re, z.im);
    if a == 0.0 && b == 0.0 {
        return Complex64::new(0.0, b);
    }
    let h = a.hypot(b);
    if a >= 0.0 {
        let t = ((a + h) * 0.5).sqrt();
        Complex64::new(t, b / (2.0 * t))
    } else {
        let t = ((-a + h) * 0.5).sqrt();
        Complex64::new(b.abs() / (2.0 * t), t.copysign(b))
    }
}

/// scipy `buttap`: poles `−exp(iπm/(2N))`, `m = −N+1, −N+3, …, N−1`.
fn buttap(n: usize) -> Zp {
    let p = (0..n)
        .map(|i| {
            let m = -(n as f64) + 1.0 + 2.0 * i as f64;
            -Complex64::new(0.0, PI * m / (2.0 * n as f64)).exp()
        })
        .collect();
    (vec![], p, 1.0)
}

fn prod(mut v: impl Iterator<Item = Complex64>) -> Complex64 {
    match v.next() {
        Some(first) => v.fold(first, |a, b| a * b),
        None => Complex64::new(1.0, 0.0),
    }
}

fn lp2lp(z: Vec<Complex64>, p: Vec<Complex64>, k: f64, wo: f64) -> Zp {
    let degree = p.len() - z.len();
    let z = z.iter().map(|z| z * wo).collect();
    let p = p.iter().map(|p| p * wo).collect();
    (z, p, k * wo.powi(degree as i32))
}

fn lp2hp(z: Vec<Complex64>, p: Vec<Complex64>, k: f64, wo: f64) -> Zp {
    let degree = p.len() - z.len();
    let kz = k * cdiv(prod(z.iter().map(|z| -z)), prod(p.iter().map(|p| -p))).re;
    let wc = Complex64::new(wo, 0.0);
    let mut zh: Vec<Complex64> = z.iter().map(|z| cdiv(wc, *z)).collect();
    zh.extend(std::iter::repeat_n(Complex64::new(0.0, 0.0), degree));
    let ph = p.iter().map(|p| cdiv(wc, *p)).collect();
    (zh, ph, kz)
}

fn lp2bp(z: Vec<Complex64>, p: Vec<Complex64>, k: f64, wo: f64, bw: f64) -> Zp {
    let degree = p.len() - z.len();
    let split = |v: &[Complex64]| -> Vec<Complex64> {
        let lp: Vec<Complex64> = v.iter().map(|x| x * bw / 2.0).collect();
        let mut out: Vec<Complex64> = lp.iter().map(|x| x + csqrt(x * x - wo * wo)).collect();
        out.extend(lp.iter().map(|x| x - csqrt(x * x - wo * wo)));
        out
    };
    let mut zb = split(&z);
    zb.extend(std::iter::repeat_n(Complex64::new(0.0, 0.0), degree));
    (zb, split(&p), k * bw.powi(degree as i32))
}

fn lp2bs(z: Vec<Complex64>, p: Vec<Complex64>, k: f64, wo: f64, bw: f64) -> Zp {
    let degree = p.len() - z.len();
    let half = Complex64::new(bw / 2.0, 0.0);
    let split = |v: &[Complex64]| -> Vec<Complex64> {
        let hp: Vec<Complex64> = v.iter().map(|x| cdiv(half, *x)).collect();
        let mut out: Vec<Complex64> = hp.iter().map(|x| x + csqrt(x * x - wo * wo)).collect();
        out.extend(hp.iter().map(|x| x - csqrt(x * x - wo * wo)));
        out
    };
    let kz = k * cdiv(prod(z.iter().map(|z| -z)), prod(p.iter().map(|p| -p))).re;
    let mut zb = split(&z);
    zb.extend(std::iter::repeat_n(Complex64::new(0.0, wo), degree));
    zb.extend(std::iter::repeat_n(Complex64::new(0.0, -wo), degree));
    (zb, split(&p), kz)
}

/// scipy `bilinear_zpk`.
fn bilinear(z: Vec<Complex64>, p: Vec<Complex64>, k: f64, fs: f64) -> Zp {
    let degree = p.len() - z.len();
    let fs2 = Complex64::new(2.0 * fs, 0.0);
    let mut zz: Vec<Complex64> = z.iter().map(|z| cdiv(fs2 + z, fs2 - z)).collect();
    zz.extend(std::iter::repeat_n(Complex64::new(-1.0, 0.0), degree));
    let pz = p.iter().map(|p| cdiv(fs2 + p, fs2 - p)).collect();
    let kz = k * cdiv(
        prod(z.iter().map(|z| fs2 - z)),
        prod(p.iter().map(|p| fs2 - p)),
    )
    .re;
    (zz, pz, kz)
}

fn is_real(c: &Complex64) -> bool {
    c.im == 0.0
}

/// scipy `_cplxreal`: the positive-imaginary halves of conjugate pairs (sorted
/// by real part, then |imag|), followed by the real values. Unpaired complex
/// values are kept as they are.
fn cplxreal(v: &[Complex64]) -> Vec<Complex64> {
    let tol = 100.0 * f64::EPSILON;
    let mut z: Vec<Complex64> = v.to_vec();
    z.sort_by(|a, b| {
        a.re.total_cmp(&b.re)
            .then(a.im.abs().total_cmp(&b.im.abs()))
    });
    let (real, cplx): (Vec<Complex64>, Vec<Complex64>) =
        z.into_iter().partition(|c| c.im.abs() <= tol * c.norm());
    let mut zp: Vec<Complex64> = cplx.iter().copied().filter(|c| c.im > 0.0).collect();
    let mut zn: Vec<Complex64> = cplx.iter().copied().filter(|c| c.im < 0.0).collect();
    // Runs of (nearly) the same real part sorted by |imag|.
    let sort_runs = |w: &mut Vec<Complex64>| {
        let mut s = 0;
        while s < w.len() {
            let mut e = s + 1;
            while e < w.len() && (w[e].re - w[e - 1].re) <= tol * w[e - 1].norm() {
                e += 1;
            }
            w[s..e].sort_by(|a, b| a.im.abs().total_cmp(&b.im.abs()));
            s = e;
        }
    };
    sort_runs(&mut zp);
    sort_runs(&mut zn);
    let mut out: Vec<Complex64> = Vec::with_capacity(v.len());
    if zp.len() == zn.len() {
        out.extend(zp.iter().zip(&zn).map(|(a, b)| (a + b.conj()) / 2.0));
    } else {
        out.extend(zp);
        out.extend(zn);
    }
    out.extend(real.iter().map(|c| Complex64::new(c.re, 0.0)));
    out
}

/// scipy `_nearest_real_complex_idx`: the index in `fro` of the element
/// nearest `to`, restricted to real (`Some(true)`), complex (`Some(false)`)
/// or any (`None`) elements.
fn nearest(fro: &[Complex64], to: Complex64, which: Option<bool>) -> Option<usize> {
    let mut order: Vec<usize> = (0..fro.len()).collect();
    order.sort_by(|&a, &b| (fro[a] - to).norm().total_cmp(&(fro[b] - to).norm()));
    order
        .into_iter()
        .find(|&i| which.is_none_or(|r| is_real(&fro[i]) == r))
}

/// numpy `poly`: monic polynomial with the given roots (real part kept).
fn poly(roots: &[Complex64]) -> Vec<f64> {
    let mut a = vec![Complex64::new(1.0, 0.0)];
    for r in roots {
        let mut next = vec![Complex64::new(0.0, 0.0); a.len() + 1];
        for (i, c) in a.iter().enumerate() {
            next[i] += c;
            next[i + 1] += c * (-r);
        }
        a = next;
    }
    a.iter().map(|c| c.re).collect()
}

/// scipy `_single_zpksos` with unit gain.
fn single_sos(z: &[Complex64], p: &[Complex64]) -> Sos {
    let b = poly(z);
    let a = poly(p);
    let mut row = [0.0; 6];
    row[3 - b.len()..3].copy_from_slice(&b);
    row[6 - a.len()..6].copy_from_slice(&a);
    Sos::from_row(row)
}

fn take(v: &mut Vec<Complex64>, i: usize) -> Complex64 {
    v.remove(i)
}

/// Converts zeros, poles and gain to second-order sections, equal (to
/// rounding) to scipy `zpk2sos(z, p, k, pairing="nearest")` for a digital
/// filter: each pole (pair) is matched with its nearest zero(s), the sections
/// are ordered so the poles closest to the unit circle come last, and the
/// gain multiplies the first section's numerator.
pub fn zpk2sos(zpk: &Zpk) -> Vec<Sos> {
    let (mut z, mut p) = (zpk.z.clone(), zpk.p.clone());
    if z.is_empty() && p.is_empty() {
        return vec![Sos::from_row([zpk.k, 0.0, 0.0, 1.0, 0.0, 0.0])];
    }
    let zero = Complex64::new(0.0, 0.0);
    while p.len() < z.len() {
        p.push(zero);
    }
    while z.len() < p.len() {
        z.push(zero);
    }
    let n_sections = p.len().div_ceil(2);
    if p.len() % 2 == 1 {
        p.push(zero);
        z.push(zero);
    }
    let mut z = cplxreal(&z);
    let mut p = cplxreal(&p);
    let worst = |v: &[Complex64]| -> usize {
        let mut best = 0;
        for (i, c) in v.iter().enumerate() {
            if (1.0 - c.norm()).abs() < (1.0 - v[best].norm()).abs() {
                best = i;
            }
        }
        best
    };
    let mut sos = vec![Sos::from_row([0.0; 6]); n_sections];
    for si in (0..n_sections).rev() {
        if p.is_empty() {
            break;
        }
        let w = worst(&p);
        let p1 = take(&mut p, w);
        let n_real_p = p.iter().filter(|c| is_real(c)).count();
        if is_real(&p1) && n_real_p == 0 {
            // Last remaining real pole: pair with the nearest real zero.
            let z1 = match nearest(&z, p1, Some(true)) {
                Some(i) => take(&mut z, i),
                None => zero,
            };
            sos[si] = single_sos(&[z1, zero], &[p1, zero]);
        } else if p.len() + 1 == z.len()
            && !is_real(&p1)
            && n_real_p == 1
            && z.iter().filter(|c| is_real(c)).count() == 1
        {
            // One real pole and one real zero left: must take a complex zero.
            let z1 = match nearest(&z, p1, Some(false)) {
                Some(i) => take(&mut z, i),
                None => zero,
            };
            sos[si] = single_sos(&[z1, z1.conj()], &[p1, p1.conj()]);
        } else {
            let p2 = if is_real(&p1) {
                let reals: Vec<usize> = (0..p.len()).filter(|&i| is_real(&p[i])).collect();
                let rv: Vec<Complex64> = reals.iter().map(|&i| p[i]).collect();
                let idx = reals[worst(&rv)];
                take(&mut p, idx)
            } else {
                p1.conj()
            };
            if let Some(i) = nearest(&z, p1, None) {
                let z1 = take(&mut z, i);
                if !is_real(&z1) {
                    sos[si] = single_sos(&[z1, z1.conj()], &[p1, p2]);
                } else if let Some(j) = nearest(&z, p1, Some(true)) {
                    let z2 = take(&mut z, j);
                    sos[si] = single_sos(&[z1, z2], &[p1, p2]);
                } else {
                    sos[si] = single_sos(&[z1], &[p1, p2]);
                }
            } else {
                sos[si] = single_sos(&[], &[p1, p2]);
            }
        }
    }
    for b in sos[0].b.iter_mut() {
        *b *= zpk.k;
    }
    sos
}

/// The cascade's complex frequency response at `f` Hz (sampling rate `fs`),
/// as `scipy.signal.sosfreqz(sos, worN=[f], fs=fs)`.
pub fn sos_response(sos: &[Sos], f: f64, fs: f64) -> Complex64 {
    let w = 2.0 * PI * f / fs;
    let z1 = Complex64::from_polar(1.0, -w);
    let z2 = z1 * z1;
    sos.iter().fold(Complex64::new(1.0, 0.0), |h, s| {
        let num = s.b[0] + z1 * s.b[1] + z2 * s.b[2];
        let den = s.a[0] + z1 * s.a[1] + z2 * s.a[2];
        h * num / den
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corner_gain_is_minus_3db() {
        let g = 1.0 / 2f64.sqrt();
        for order in 1..=8 {
            let lp = butter(order, Band::Lowpass(5.0), 100.0).unwrap();
            assert!((sos_response(&lp, 5.0, 100.0).norm() - g).abs() < 1e-9);
            assert!((sos_response(&lp, 0.0, 100.0).norm() - 1.0).abs() < 1e-12);
            let hp = butter(order, Band::Highpass(5.0), 100.0).unwrap();
            assert!((sos_response(&hp, 5.0, 100.0).norm() - g).abs() < 1e-9);
            assert!(sos_response(&hp, 0.0, 100.0).norm() < 1e-12);
            let bp = butter(order, Band::Bandpass(1.0, 10.0), 100.0).unwrap();
            for f in [1.0, 10.0] {
                assert!((sos_response(&bp, f, 100.0).norm() - g).abs() < 1e-9);
            }
            assert!(sos_response(&bp, 0.0, 100.0).norm() < 1e-12);
            let bs = butter(order, Band::Bandstop(1.0, 10.0), 100.0).unwrap();
            assert!((sos_response(&bs, 0.0, 100.0).norm() - 1.0).abs() < 1e-9);
            assert_eq!(lp.len(), order.div_ceil(2));
            assert_eq!(bp.len(), order);
        }
    }

    #[test]
    fn rejects_bad_parameters() {
        assert!(butter(0, Band::Lowpass(1.0), 100.0).is_err());
        assert!(butter(2, Band::Lowpass(50.0), 100.0).is_err());
        assert!(butter(2, Band::Lowpass(0.0), 100.0).is_err());
        assert!(butter(2, Band::Lowpass(f64::NAN), 100.0).is_err());
        assert!(butter(2, Band::Highpass(1.0), 0.0).is_err());
        assert!(butter(2, Band::Highpass(1.0), f64::INFINITY).is_err());
        assert!(butter(2, Band::Bandpass(5.0, 1.0), 100.0).is_err());
        assert!(butter(2, Band::Bandstop(1.0, 1.0), 100.0).is_err());
        assert!(butter(500, Band::Lowpass(1.0), 100.0).is_err());
    }

    #[test]
    fn rows_round_trip_and_empty_zpk() {
        let r = [1.0, 2.0, 3.0, 1.0, 0.5, 0.25];
        assert_eq!(Sos::from_row(r).to_row(), r);
        let s = zpk2sos(&Zpk {
            z: vec![],
            p: vec![],
            k: 2.5,
        });
        assert_eq!(s, vec![Sos::from_row([2.5, 0.0, 0.0, 1.0, 0.0, 0.0])]);
        assert!((Sos::from_row(r).dc_gain() - 6.0 / 1.75).abs() < 1e-15);
    }
}
