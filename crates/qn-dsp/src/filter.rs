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

/// Most sections [`cascade`] keeps in registers at once.
const BLOCK: usize = 4;

/// Runs `x` in place through the sections `sos`, whose states `z` it
/// updates (`z.len() == sos.len()`), backwards when `reverse`.
///
/// Sample-major: each sample goes through a block of up to [`BLOCK`]
/// sections before the next sample, the block's coefficients and states in
/// fixed-size local arrays. Every section still sees the same input sequence
/// and does the same arithmetic as filtering the whole array one section at
/// a time, so the output is bit-for-bit the same, but the array is read and
/// written once per block instead of once per section, and the independent
/// recurrences overlap.
fn cascade(sos: &[Sos], z: &mut [[f64; 2]], x: &mut [f64], reverse: bool) {
    debug_assert_eq!(sos.len(), z.len());
    for (s, z) in sos.chunks(BLOCK).zip(z.chunks_mut(BLOCK)) {
        match s.len() {
            1 => cascade_block::<1>(s, z, x, reverse),
            2 => cascade_block::<2>(s, z, x, reverse),
            3 => cascade_block::<3>(s, z, x, reverse),
            _ => cascade_block::<BLOCK>(s, z, x, reverse),
        }
    }
}

/// [`cascade`] for exactly `N` sections (`sos.len() == z.len() == N`).
#[inline(always)]
fn cascade_block<const N: usize>(sos: &[Sos], z: &mut [[f64; 2]], x: &mut [f64], reverse: bool) {
    let s: [Sos; N] = std::array::from_fn(|k| sos[k]);
    let mut st: [[f64; 2]; N] = std::array::from_fn(|k| z[k]);
    if reverse {
        run_block(&s, &mut st, x.iter_mut().rev());
    } else {
        run_block(&s, &mut st, x.iter_mut());
    }
    z.copy_from_slice(&st);
}

#[inline(always)]
fn run_block<'a, const N: usize>(
    s: &[Sos; N],
    z: &mut [[f64; 2]; N],
    x: impl Iterator<Item = &'a mut f64>,
) {
    for v in x {
        let mut y = *v;
        for (s, z) in s.iter().zip(z.iter_mut()) {
            y = section_step(s, z, y);
        }
        *v = y;
    }
}

/// Filters `x` in place through the cascade from rest (zero state), as
/// `scipy.signal.sosfilt(sos, x)`.
pub fn sosfilt(sos: &[Sos], x: &mut [f64]) {
    let mut zi = vec![[0.0; 2]; sos.len()];
    cascade(sos, &mut zi, x, false);
}

/// Filters `x` in place starting from (and updating) the per-section state
/// `zi`, as `y, zf = scipy.signal.sosfilt(sos, x, zi=zi)`. Sections without a
/// state entry (when `zi` is shorter than `sos`) start from zero and their
/// final state is discarded.
pub fn sosfilt_with_state(sos: &[Sos], x: &mut [f64], zi: &mut [[f64; 2]]) {
    let k = zi.len().min(sos.len());
    let (with_state, from_rest) = sos.split_at(k);
    cascade(with_state, &mut zi[..k], x, false);
    if !from_rest.is_empty() {
        let mut z = vec![[0.0; 2]; from_rest.len()];
        cascade(from_rest, &mut z, x, false);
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
    let mut z = steady_state(sos, first);
    cascade(sos, &mut z, x, false);
}

/// gdms-eq `dsp.SosFiltFilt`: [`sosfilt_steady`] forward, then backward, with
/// no padding.
pub fn sosfiltfilt_steady(sos: &[Sos], x: &mut [f64]) {
    sosfilt_steady(sos, x);
    let Some(&last) = x.last() else { return };
    let mut z = steady_state(sos, last);
    cascade(sos, &mut z, x, true);
}

/// gdms-eq's steady-state start: each section's state for the constant `u`
/// entering the cascade, scaled through the DC gains of the sections before
/// it (`g = Σb / (1 + a1 + a2)`, unlike [`sosfilt_zi`]'s guarded division).
fn steady_state(sos: &[Sos], u: f64) -> Vec<[f64; 2]> {
    let mut in0 = u;
    sos.iter()
        .map(|s| {
            let (b0, b1, b2, a1, a2) = (s.b[0], s.b[1], s.b[2], s.a[1], s.a[2]);
            let g = (b0 + b1 + b2) / (1.0 + a1 + a2);
            let z1 = (b2 - a2 * g) * in0;
            let z0 = (b1 - a1 * g) * in0 + z1;
            in0 *= g;
            [z0, z1]
        })
        .collect()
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
    let scaled = |u: f64| -> Vec<[f64; 2]> { zi.iter().map(|zk| [zk[0] * u, zk[1] * u]).collect() };
    let mut z = scaled(ext[0]);
    cascade(sos, &mut z, &mut ext, false);
    let mut z = scaled(ext[ext.len() - 1]);
    cascade(sos, &mut z, &mut ext, true);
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

    /// The section-major implementation (one section over the whole array,
    /// then the next) as it was before the sample-major cascade, kept
    /// verbatim so the bitwise tests below pin the rewrite to it.
    mod reference {
        use super::super::{SosFilter, section_step, sosfilt_zi};
        use crate::butter::Sos;
        use crate::error::{DspError, Result};

        pub fn sosfilt(sos: &[Sos], x: &mut [f64]) {
            let mut zi = vec![[0.0; 2]; sos.len()];
            sosfilt_with_state(sos, x, &mut zi);
        }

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

        /// `SosFilter::process` as it was, on the filter's private state.
        pub fn process(f: &mut SosFilter, x: &mut [f64]) {
            let mut i = 0;
            while i < x.len() {
                if !x[i].is_finite() {
                    f.reset();
                    x[i] = f64::NAN;
                    i += 1;
                    continue;
                }
                let start = i;
                i += 1;
                while i < x.len() && x[i].is_finite() {
                    i += 1;
                }
                if !f.primed {
                    if f.steady_start {
                        let first = x[start];
                        for (s, z) in f.state.iter_mut().zip(&f.zi) {
                            *s = [z[0] * first, z[1] * first];
                        }
                    }
                    f.primed = true;
                }
                sosfilt_with_state(&f.sos, &mut x[start..i], &mut f.state);
            }
        }
    }

    /// Deterministic noise in [-0.5, 0.5) (SplitMix64).
    fn noise(n: usize, seed: u64) -> Vec<f64> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = s;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64 - 0.5
            })
            .collect()
    }

    /// Cascades of 0 to 10 sections (bandpass order k has k sections), plus
    /// high/low-pass designs, gdms-eq's ML band and an unstable cascade that
    /// overflows to infinity and `NaN`.
    fn cascades() -> Vec<Vec<Sos>> {
        let mut out = vec![Vec::new()];
        for k in 1..=10 {
            let sos = butter(k, Band::Bandpass(1.0, 8.0), 100.0).unwrap();
            assert_eq!(sos.len(), k);
            out.push(sos);
        }
        out.push(butter(4, Band::Highpass(1.0), 100.0).unwrap());
        out.push(butter(5, Band::Lowpass(10.0), 100.0).unwrap());
        out.push(butter(14, Band::Lowpass(20.0), 100.0).unwrap());
        out.push(crate::gdms::ML_BAND_50HZ.to_vec());
        out.push(vec![
            Sos {
                b: [1.0, 0.5, -0.25],
                a: [1.0, -2.5, 1.7],
            };
            3
        ]);
        out
    }

    /// Inputs: noise with an offset, an impulse, a step, noise with `NaN`
    /// and infinite gaps, and every length from 0 to 9 plus block-edge
    /// lengths.
    fn inputs() -> Vec<Vec<f64>> {
        let mut out = Vec::new();
        for (k, n) in [0usize, 1, 2, 3, 4, 5, 6, 7, 8, 9, 63, 64, 65, 1000, 4099]
            .into_iter()
            .enumerate()
        {
            out.push(
                noise(n, 11 + k as u64)
                    .iter()
                    .map(|v| 1000.0 * v + 300.0)
                    .collect(),
            );
        }
        let mut imp = vec![0.0; 2000];
        imp[700] = 1.0;
        out.push(imp);
        let mut step = vec![0.0; 1500];
        step[200..].iter_mut().for_each(|v| *v = -3.5);
        out.push(step);
        let mut gappy: Vec<f64> = noise(3000, 5).iter().map(|v| 50.0 * v).collect();
        for i in [0, 1, 400, 401, 402, 1777, 2999] {
            gappy[i] = f64::NAN;
        }
        gappy[1200] = f64::INFINITY;
        gappy[1201] = f64::NEG_INFINITY;
        out.push(gappy);
        out
    }

    #[track_caller]
    fn assert_bits(a: &[f64], b: &[f64], what: &str) {
        assert_eq!(a.len(), b.len(), "{what}: length");
        for (i, (x, y)) in a.iter().zip(b).enumerate() {
            assert_eq!(x.to_bits(), y.to_bits(), "{what}: sample {i}: {x} vs {y}");
        }
    }

    #[track_caller]
    fn assert_state_bits(a: &[[f64; 2]], b: &[[f64; 2]], what: &str) {
        let flat = |s: &[[f64; 2]]| s.iter().flatten().copied().collect::<Vec<f64>>();
        assert_bits(&flat(a), &flat(b), what);
    }

    #[test]
    fn causal_filters_are_bitwise_the_section_major_reference() {
        for (c, sos) in cascades().iter().enumerate() {
            for (j, x) in inputs().iter().enumerate() {
                let ctx = format!("cascade {c} ({} sections), input {j}", sos.len());
                let (mut a, mut b) = (x.clone(), x.clone());
                sosfilt(sos, &mut a);
                reference::sosfilt(sos, &mut b);
                assert_bits(&a, &b, &format!("sosfilt, {ctx}"));

                let (mut a, mut b) = (x.clone(), x.clone());
                sosfilt_steady(sos, &mut a);
                reference::sosfilt_steady(sos, &mut b);
                assert_bits(&a, &b, &format!("sosfilt_steady, {ctx}"));

                let (mut a, mut b) = (x.clone(), x.clone());
                sosfiltfilt_steady(sos, &mut a);
                reference::sosfiltfilt_steady(sos, &mut b);
                assert_bits(&a, &b, &format!("sosfiltfilt_steady, {ctx}"));

                // Explicit state: random, shorter than the cascade (the rest
                // start from rest), and longer (the extra entries untouched).
                let r = noise(2 * sos.len() + 4, 99 + c as u64);
                for len in [sos.len(), sos.len() / 2, sos.len() + 2] {
                    let zi: Vec<[f64; 2]> = (0..len).map(|k| [r[2 * k], r[2 * k + 1]]).collect();
                    let (mut za, mut zb) = (zi.clone(), zi);
                    let (mut a, mut b) = (x.clone(), x.clone());
                    sosfilt_with_state(sos, &mut a, &mut za);
                    reference::sosfilt_with_state(sos, &mut b, &mut zb);
                    assert_bits(&a, &b, &format!("sosfilt_with_state zi {len}, {ctx}"));
                    assert_state_bits(&za, &zb, &format!("final state zi {len}, {ctx}"));
                }
            }
        }
    }

    #[test]
    fn zero_phase_filters_are_bitwise_the_section_major_reference() {
        for (c, sos) in cascades().iter().enumerate() {
            for (j, x) in inputs().iter().enumerate() {
                let ctx = format!("cascade {c} ({} sections), input {j}", sos.len());
                let (mut a, mut b) = (x.clone(), x.clone());
                let ra = sosfiltfilt(sos, &mut a);
                let rb = reference::sosfiltfilt_padlen(sos, &mut b, default_padlen(sos));
                assert_eq!(ra, rb, "sosfiltfilt result, {ctx}");
                assert_bits(&a, &b, &format!("sosfiltfilt, {ctx}"));
                for pad in [0, 1, 7, 64] {
                    let (mut a, mut b) = (x.clone(), x.clone());
                    let ra = sosfiltfilt_padlen(sos, &mut a, pad);
                    let rb = reference::sosfiltfilt_padlen(sos, &mut b, pad);
                    assert_eq!(ra, rb, "sosfiltfilt_padlen {pad} result, {ctx}");
                    assert_bits(&a, &b, &format!("sosfiltfilt_padlen {pad}, {ctx}"));
                }
            }
        }
    }

    #[test]
    fn gappy_and_streaming_filters_are_bitwise_the_section_major_reference() {
        for (c, sos) in cascades().iter().enumerate() {
            for (j, x) in inputs().iter().enumerate() {
                let ctx = format!("cascade {c} ({} sections), input {j}", sos.len());
                let (mut a, mut b) = (x.clone(), x.clone());
                sosfilt_gappy(sos, &mut a);
                for_each_finite_run(&mut b, |run| reference::sosfilt(sos, run));
                assert_bits(&a, &b, &format!("sosfilt_gappy, {ctx}"));

                let (mut a, mut b) = (x.clone(), x.clone());
                sosfiltfilt_gappy(sos, &mut a);
                let pad = default_padlen(sos);
                for_each_finite_run(&mut b, |run| {
                    if run.len() >= 2 {
                        let _ = reference::sosfiltfilt_padlen(sos, run, pad.min(run.len() - 1));
                    }
                });
                assert_bits(&a, &b, &format!("sosfiltfilt_gappy, {ctx}"));

                for steady in [false, true] {
                    for packet in [1, 7, 100, x.len().max(1)] {
                        let mut fa = SosFilter::new(sos.clone()).with_steady_start(steady);
                        let mut fb = fa.clone();
                        let (mut a, mut b) = (x.clone(), x.clone());
                        for (pa, pb) in a.chunks_mut(packet).zip(b.chunks_mut(packet)) {
                            fa.process(pa);
                            reference::process(&mut fb, pb);
                        }
                        let what = format!("SosFilter steady {steady} packet {packet}, {ctx}");
                        assert_bits(&a, &b, &what);
                        assert_state_bits(&fa.state, &fb.state, &what);
                        assert_eq!(fa.primed, fb.primed, "{what}");
                    }
                }
            }
        }
    }
}
