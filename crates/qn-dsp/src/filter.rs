//! Applying second-order sections: causal (`sosfilt`), with initial
//! conditions (`sosfilt_zi`), zero-phase (`sosfiltfilt`), gdms-eq's
//! steady-state starts, a streaming filter for real-time display, and
//! gap-aware helpers that filter each finite run separately.
//!
//! All filtering is transposed direct form II per section, as scipy and
//! gdms-eq compute it. `NaN` propagates through the plain functions (a `NaN`
//! poisons the state from there on); use the `_gappy` variants or
//! [`SosFilter`] for data with gaps.

use crate::butter::Sos;
use crate::error::{DspError, Result};

/// One sample through one section, updating its state `z`.
#[inline]
fn section_step(s: &Sos, z: &mut [f64; 2], x: f64) -> f64 {
    let y = s.b[0] * x + z[0];
    z[0] = s.b[1] * x - s.a[1] * y + z[1];
    z[1] = s.b[2] * x - s.a[2] * y;
    y
}

/// Filters `x` in place through the cascade from rest (zero state), as
/// `scipy.signal.sosfilt(sos, x)`.
pub fn sosfilt(sos: &[Sos], x: &mut [f64]) {
    let mut zi = vec![[0.0; 2]; sos.len()];
    sosfilt_with_state(sos, x, &mut zi);
}

/// Filters `x` in place starting from (and updating) the per-section state
/// `zi`, as `y, zf = scipy.signal.sosfilt(sos, x, zi=zi)`. Sections without a
/// state entry (when `zi` is shorter than `sos`) start from zero and their
/// final state is discarded.
pub fn sosfilt_with_state(sos: &[Sos], x: &mut [f64], zi: &mut [[f64; 2]]) {
    for (k, s) in sos.iter().enumerate() {
        let mut z = zi.get(k).copied().unwrap_or([0.0; 2]);
        for v in x.iter_mut() {
            *v = section_step(s, &mut z, *v);
        }
        if let Some(slot) = zi.get_mut(k) {
            *slot = z;
        }
    }
}

/// Initial conditions for a unit step's steady state, as
/// `scipy.signal.sosfilt_zi(sos)`: section `k`'s state for a constant input
/// of 1 entering the cascade, scaled by the DC gain of the sections before
/// it. Multiply by the first sample to start a record without a transient.
pub fn sosfilt_zi(sos: &[Sos]) -> Vec<[f64; 2]> {
    let mut scale = 1.0;
    sos.iter()
        .map(|s| {
            let den = s.a[0] + s.a[1] + s.a[2];
            let g = if den != 0.0 {
                (s.b[0] + s.b[1] + s.b[2]) / den
            } else {
                0.0
            };
            // y = g·u at rest: z2 = (b2 − a2·g)·u, z1 = (b1 − a1·g)·u + z2.
            let z2 = s.b[2] - s.a[2] * g;
            let z1 = s.b[1] - s.a[1] * g + z2;
            let zi = [scale * z1, scale * z2];
            scale *= g;
            zi
        })
        .collect()
}

/// Filters causally from the steady state for `x[0]` — gdms-eq
/// `dsp.SosFilt(sos, x, steady=true)`, computed the same way: a record that
/// begins off zero enters a high-pass without a step transient.
pub fn sosfilt_steady(sos: &[Sos], x: &mut [f64]) {
    let Some(&first) = x.first() else { return };
    let mut in0 = first;
    for s in sos {
        let (b0, b1, b2, a1, a2) = (s.b[0], s.b[1], s.b[2], s.a[1], s.a[2]);
        let g = (b0 + b1 + b2) / (1.0 + a1 + a2);
        let mut z = [0.0; 2];
        z[1] = (b2 - a2 * g) * in0;
        z[0] = (b1 - a1 * g) * in0 + z[1];
        in0 *= g;
        for v in x.iter_mut() {
            *v = section_step(s, &mut z, *v);
        }
    }
}

/// gdms-eq `dsp.SosFiltFilt`: [`sosfilt_steady`] forward, then backward, with
/// no padding.
pub fn sosfiltfilt_steady(sos: &[Sos], x: &mut [f64]) {
    sosfilt_steady(sos, x);
    let Some(&last) = x.last() else { return };
    let mut in0 = last;
    for s in sos {
        let (b0, b1, b2, a1, a2) = (s.b[0], s.b[1], s.b[2], s.a[1], s.a[2]);
        let g = (b0 + b1 + b2) / (1.0 + a1 + a2);
        let mut z = [0.0; 2];
        z[1] = (b2 - a2 * g) * in0;
        z[0] = (b1 - a1 * g) * in0 + z[1];
        in0 *= g;
        for v in x.iter_mut().rev() {
            *v = section_step(s, &mut z, *v);
        }
    }
}

/// scipy's default `sosfiltfilt` padding length for `sos`:
/// `3·(2·n_sections + 1 − min(#(b2 == 0), #(a2 == 0)))`.
pub fn default_padlen(sos: &[Sos]) -> usize {
    let nb = sos.iter().filter(|s| s.b[2] == 0.0).count();
    let na = sos.iter().filter(|s| s.a[2] == 0.0).count();
    3 * (2 * sos.len() + 1 - nb.min(na))
}

/// Zero-phase forward–backward filtering with scipy's defaults, as
/// `scipy.signal.sosfiltfilt(sos, x)`: odd extension by
/// [`default_padlen`] samples at each end, each pass started from
/// `sosfilt_zi` times the first sample it sees.
///
/// Errors with [`DspError::TooShort`] when `x.len() <= padlen` (scipy raises
/// there too). An empty `sos` leaves `x` unchanged.
pub fn sosfiltfilt(sos: &[Sos], x: &mut [f64]) -> Result<()> {
    sosfiltfilt_padlen(sos, x, default_padlen(sos))
}

/// [`sosfiltfilt`] with an explicit odd-extension length (`padlen = 0`: no
/// padding). Errors with [`DspError::TooShort`] when `x.len() <= padlen`.
pub fn sosfiltfilt_padlen(sos: &[Sos], x: &mut [f64], padlen: usize) -> Result<()> {
    let n = x.len();
    if n <= padlen {
        return Err(DspError::TooShort {
            needed: padlen,
            got: n,
        });
    }
    if sos.is_empty() {
        return Ok(());
    }
    // Odd extension: 2·x[0] − x[padlen..1], x, 2·x[n−1] − x[n−2..n−padlen−1].
    let mut ext = Vec::with_capacity(n + 2 * padlen);
    ext.extend((1..=padlen).rev().map(|i| 2.0 * x[0] - x[i]));
    ext.extend_from_slice(x);
    ext.extend((1..=padlen).map(|i| 2.0 * x[n - 1] - x[n - 1 - i]));
    let zi = sosfilt_zi(sos);
    let x0 = ext[0];
    for (s, zk) in sos.iter().zip(&zi) {
        let mut z = [zk[0] * x0, zk[1] * x0];
        for v in &mut ext {
            *v = section_step(s, &mut z, *v);
        }
    }
    let xn = ext[ext.len() - 1];
    for (s, zk) in sos.iter().zip(&zi) {
        let mut z = [zk[0] * xn, zk[1] * xn];
        for v in ext.iter_mut().rev() {
            *v = section_step(s, &mut z, *v);
        }
    }
    x.copy_from_slice(&ext[padlen..padlen + n]);
    Ok(())
}

/// Calls `f` on each maximal run of finite samples of `x` (the data between
/// `NaN`/infinite gap markers), leaving the markers untouched.
pub fn for_each_finite_run(x: &mut [f64], mut f: impl FnMut(&mut [f64])) {
    let mut i = 0;
    while i < x.len() {
        if !x[i].is_finite() {
            i += 1;
            continue;
        }
        let start = i;
        while i < x.len() && x[i].is_finite() {
            i += 1;
        }
        f(&mut x[start..i]);
    }
}

/// [`sosfilt`] applied to each finite run separately (each from rest);
/// gap markers stay in place.
pub fn sosfilt_gappy(sos: &[Sos], x: &mut [f64]) {
    for_each_finite_run(x, |run| sosfilt(sos, run));
}

/// [`sosfiltfilt`] applied to each finite run separately; a run shorter than
/// the default padding uses `padlen = len − 1`, and a run of one sample is
/// left as it is. Gap markers stay in place.
pub fn sosfiltfilt_gappy(sos: &[Sos], x: &mut [f64]) {
    let pad = default_padlen(sos);
    for_each_finite_run(x, |run| {
        if run.len() >= 2 {
            // Cannot fail: padlen < len.
            let _ = sosfiltfilt_padlen(sos, run, pad.min(run.len() - 1));
        }
    });
}

/// A causal cascade that keeps its state between calls, for filtering a
/// real-time stream packet by packet: feeding a signal in any number of
/// pieces gives exactly what one [`sosfilt`] call over the whole gives.
///
/// A non-finite sample (a gap) comes out as `NaN` and resets the state, so
/// the next run starts afresh — from rest, or with
/// [`with_steady_start`](Self::with_steady_start) from the steady state for
/// its first sample.
#[derive(Clone, Debug, PartialEq)]
pub struct SosFilter {
    sos: Vec<Sos>,
    zi: Vec<[f64; 2]>,
    state: Vec<[f64; 2]>,
    steady_start: bool,
    primed: bool,
}

impl SosFilter {
    /// A filter at rest.
    pub fn new(sos: Vec<Sos>) -> Self {
        let zi = sosfilt_zi(&sos);
        let state = vec![[0.0; 2]; sos.len()];
        Self {
            sos,
            zi,
            state,
            steady_start: false,
            primed: false,
        }
    }

    /// Whether each run (after creation, [`reset`](Self::reset) or a gap)
    /// starts in the steady state for its first sample, as gdms-eq's
    /// `SosFilt(steady=true)` does.
    pub fn with_steady_start(mut self, on: bool) -> Self {
        self.steady_start = on;
        self
    }

    /// The sections.
    pub fn sections(&self) -> &[Sos] {
        &self.sos
    }

    /// Back to rest: the next sample starts a new run.
    pub fn reset(&mut self) {
        self.state.iter_mut().for_each(|z| *z = [0.0; 2]);
        self.primed = false;
    }

    /// Filters one sample.
    pub fn process_sample(&mut self, v: f64) -> f64 {
        if !v.is_finite() {
            self.reset();
            return f64::NAN;
        }
        if !self.primed {
            if self.steady_start {
                for (s, z) in self.state.iter_mut().zip(&self.zi) {
                    *s = [z[0] * v, z[1] * v];
                }
            }
            self.primed = true;
        }
        let mut y = v;
        for (s, z) in self.sos.iter().zip(self.state.iter_mut()) {
            y = section_step(s, z, y);
        }
        y
    }

    /// Filters a packet in place, continuing from the previous one.
    pub fn process(&mut self, x: &mut [f64]) {
        let mut i = 0;
        while i < x.len() {
            if !x[i].is_finite() {
                self.reset();
                x[i] = f64::NAN;
                i += 1;
                continue;
            }
            let start = i;
            i += 1;
            while i < x.len() && x[i].is_finite() {
                i += 1;
            }
            if !self.primed {
                if self.steady_start {
                    let first = x[start];
                    for (s, z) in self.state.iter_mut().zip(&self.zi) {
                        *s = [z[0] * first, z[1] * first];
                    }
                }
                self.primed = true;
            }
            sosfilt_with_state(&self.sos, &mut x[start..i], &mut self.state);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::butter::{Band, butter};

    fn signal(n: usize) -> Vec<f64> {
        (0..n)
            .map(|i| (i as f64 * 0.3).sin() + 0.5 * (i as f64 * 0.05).cos() + 2.0)
            .collect()
    }

    #[test]
    fn streaming_equals_one_shot() {
        let sos = butter(4, Band::Bandpass(1.0, 10.0), 100.0).unwrap();
        let x = signal(1000);
        let mut whole = x.clone();
        sosfilt(&sos, &mut whole);
        let mut f = SosFilter::new(sos.clone());
        let mut out = Vec::new();
        for chunk in x.chunks(37) {
            let mut c = chunk.to_vec();
            f.process(&mut c);
            out.extend(c);
        }
        assert_eq!(out, whole);
        assert_eq!(f.sections().len(), sos.len());
        f.reset();
        let mut again = x.clone();
        f.process(&mut again);
        assert_eq!(again, whole);
    }

    #[test]
    fn steady_start_has_no_transient() {
        let sos = butter(4, Band::Lowpass(5.0), 100.0).unwrap();
        let mut x = vec![3.0; 200];
        sosfilt_steady(&sos, &mut x);
        assert!(x.iter().all(|v| (v - 3.0).abs() < 1e-12));
        let mut f = SosFilter::new(sos.clone()).with_steady_start(true);
        let mut y = vec![3.0; 50];
        f.process(&mut y);
        assert!(y.iter().all(|v| (v - 3.0).abs() < 1e-12));
        // High-pass steady state on a constant is zero.
        let hp = butter(2, Band::Highpass(1.0), 100.0).unwrap();
        let mut z = vec![-7.0; 100];
        sosfilt_steady(&hp, &mut z);
        assert!(z.iter().all(|v| v.abs() < 1e-12));
        let mut zz = vec![-7.0; 100];
        let mut st: Vec<[f64; 2]> = sosfilt_zi(&hp)
            .iter()
            .map(|z| [z[0] * -7.0, z[1] * -7.0])
            .collect();
        sosfilt_with_state(&hp, &mut zz, &mut st);
        assert!(zz.iter().all(|v| v.abs() < 1e-12));
        let mut e: Vec<f64> = vec![];
        sosfilt_steady(&hp, &mut e);
        sosfiltfilt_steady(&hp, &mut e);
    }

    #[test]
    fn streaming_gap_resets_state() {
        let sos = butter(2, Band::Lowpass(5.0), 100.0).unwrap();
        let mut f = SosFilter::new(sos.clone());
        let mut x = signal(30);
        x[10] = f64::NAN;
        f.process(&mut x);
        assert!(x[10].is_nan());
        let mut tail = signal(30)[11..].to_vec();
        sosfilt(&sos, &mut tail);
        assert_eq!(&x[11..], &tail[..]);
    }

    #[test]
    fn filtfilt_is_zero_phase() {
        let sos = butter(4, Band::Lowpass(10.0), 100.0).unwrap();
        let n = 1001;
        let mut imp = vec![0.0; n];
        imp[500] = 1.0;
        sosfiltfilt(&sos, &mut imp).unwrap();
        for k in 1..200 {
            assert!((imp[500 - k] - imp[500 + k]).abs() < 1e-12);
        }
        let mut short = vec![1.0; default_padlen(&sos)];
        assert_eq!(
            sosfiltfilt(&sos, &mut short),
            Err(DspError::TooShort {
                needed: default_padlen(&sos),
                got: short.len()
            })
        );
        let mut empty: Vec<f64> = vec![];
        assert!(sosfiltfilt_padlen(&sos, &mut empty, 0).is_err());
        let mut one = vec![2.0];
        sosfiltfilt_padlen(&[], &mut one, 0).unwrap();
        assert_eq!(one, vec![2.0]);
    }

    #[test]
    fn gappy_filters_runs_independently() {
        let sos = butter(2, Band::Highpass(1.0), 50.0).unwrap();
        let base = signal(300);
        let mut x = base.clone();
        x[100] = f64::NAN;
        x[101] = f64::INFINITY;
        x[250] = f64::NAN;
        let mut y = x.clone();
        sosfilt_gappy(&sos, &mut y);
        assert!(y[100].is_nan() && y[101].is_infinite() && y[250].is_nan());
        let mut a = base[..100].to_vec();
        sosfilt(&sos, &mut a);
        assert_eq!(&y[..100], &a[..]);
        let mut b = base[102..250].to_vec();
        sosfilt(&sos, &mut b);
        assert_eq!(&y[102..250], &b[..]);
        let mut z = x.clone();
        sosfiltfilt_gappy(&sos, &mut z);
        let mut c = base[..100].to_vec();
        sosfiltfilt(&sos, &mut c).unwrap();
        assert_eq!(&z[..100], &c[..]);
        // Short runs: shortened padding; single samples untouched.
        let mut s = vec![1.0, 2.0, 3.0, f64::NAN, 5.0];
        sosfiltfilt_gappy(&sos, &mut s);
        assert_eq!(s[4], 5.0);
        assert!(s[..3].iter().all(|v| v.is_finite()));
        let mut runs = 0;
        for_each_finite_run(&mut [f64::NAN, 1.0, 2.0, f64::NAN, f64::NAN, 3.0], |_| {
            runs += 1
        });
        assert_eq!(runs, 2);
    }
}
