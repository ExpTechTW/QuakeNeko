//! Wood-Anderson torsion seismometer simulation for local magnitude, ported
//! from gdms-eq `dsp.WoodAndersonTrace`.
//!
//! gdms-eq's instrument: natural period 0.8 s, damping 0.8, static
//! magnification 2800 (Richter; Shin 1993 for CWA). The pendulum obeys
//! `ẍ + 2hω₀ẋ + ω₀²x = −ü_g`, so the trace `V·x` responds to ground
//! acceleration with `H_a(s) = −V / (s² + 2hω₀s + ω₀²)`, to velocity with
//! `s·H_a(s)` and to displacement with `s²·H_a(s)`. The response is applied
//! exactly in the frequency domain (as ObsPy's `simulate`), free of the
//! warping a bilinear filter would add near Nyquist. The IASPEI (2013)
//! standard uses magnification 2080 instead ([`WA_GAIN_IASPEI`]).

use crate::detrend::detrend_linear;
use crate::error::{DspError, Result, check_rate, invalid};
use crate::response::{GroundMotion, cos_band};
use crate::spectrum::{irfft, next_pow2, rfft};
use crate::window::taper_seconds;
use num_complex::Complex64;
use qn_core::{Paz, ResponseUnits};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// Natural period, s (gdms-eq `WAPeriod`).
pub const WA_PERIOD: f64 = 0.8;
/// Fraction of critical damping (gdms-eq `WADamp`).
pub const WA_DAMPING: f64 = 0.8;
/// Static magnification used by gdms-eq / CWA / Richter (gdms-eq `WAGain`).
pub const WA_GAIN: f64 = 2800.0;
/// Static magnification of the IASPEI (2013) ML standard (Uhrhammer & Collins 1990).
pub const WA_GAIN_IASPEI: f64 = 2080.0;

/// A Wood-Anderson simulation's instrument and processing parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WoodAnderson {
    /// Natural period, s.
    pub period: f64,
    /// Fraction of critical damping.
    pub damping: f64,
    /// Static magnification.
    pub gain: f64,
    /// Hann taper at each end, s (gdms-eq passes 5).
    pub taper_s: f64,
    /// Cosine band `[f1, f2, f3, f4]` Hz applied in the same pass (gdms-eq's
    /// `preFilt`); `None`: none.
    pub pre_filt: Option<[f64; 4]>,
}

impl Default for WoodAnderson {
    /// gdms-eq's instrument (0.8 s, 0.8, 2800) with a 5 s taper and no
    /// pre-filter.
    fn default() -> Self {
        Self {
            period: WA_PERIOD,
            damping: WA_DAMPING,
            gain: WA_GAIN,
            taper_s: 5.0,
            pre_filt: None,
        }
    }
}

impl WoodAnderson {
    /// The instrument's complex response at `f` Hz to ground `input`
    /// (metres of trace per input unit), including gdms-eq's sign.
    pub fn response(&self, f: f64, input: GroundMotion) -> Complex64 {
        let w0 = 2.0 * PI / self.period;
        let s = Complex64::new(0.0, 2.0 * PI * f);
        let mut h = Complex64::new(-self.gain, 0.0)
            / (s * s
                + Complex64::new(2.0 * self.damping * w0, 0.0) * s
                + Complex64::new(w0 * w0, 0.0));
        for _ in 0..(2 - input.power_of_s()) {
            h *= s;
        }
        h
    }
}

/// Simulates a Wood-Anderson seismogram from ground motion `x` (m, m/s or
/// m/s² per `input`, sampled at `fs`), in **millimetres** — gdms-eq
/// `dsp.WoodAndersonTrace(x, fs, fromVelocity, taper, preFilt)` × 1000,
/// computed the same way: linear detrend, Hann taper of `wa.taper_s` at each
/// end, zero-padding to the next power of two `≥ 2n`, multiplication by the
/// exact response (and the pre-filter band) up to Nyquist, inverse transform.
///
/// Errors on empty or non-finite input (split gaps first), a bad rate,
/// non-positive period/gain, or a malformed `pre_filt`.
pub fn wood_anderson_mm(
    x: &[f64],
    fs: f64,
    input: GroundMotion,
    wa: &WoodAnderson,
) -> Result<Vec<f64>> {
    check_rate("fs", fs)?;
    if x.is_empty() {
        return Err(DspError::EmptyInput);
    }
    if x.iter().any(|v| !v.is_finite()) {
        return Err(invalid("x", "contains non-finite samples (gaps)"));
    }
    if !(wa.period.is_finite() && wa.period > 0.0 && wa.gain.is_finite() && wa.damping.is_finite())
    {
        return Err(invalid(
            "wa",
            format!(
                "period {} / damping {} / gain {}",
                wa.period, wa.damping, wa.gain
            ),
        ));
    }
    if let Some(p) = wa.pre_filt
        && !(p.iter().all(|v| v.is_finite()) && p[0] < p[1] && p[1] <= p[2] && p[2] < p[3])
    {
        return Err(invalid("pre_filt", format!("{p:?} must be increasing")));
    }
    let n = x.len();
    let m = next_pow2(2 * n);
    let mut y = x.to_vec();
    detrend_linear(&mut y);
    taper_seconds(&mut y, fs, wa.taper_s);
    let mut spec = rfft(&y, m);
    for (k, c) in spec.iter_mut().enumerate() {
        let f = k as f64 * fs / m as f64;
        let mut h = wa.response(f, input);
        if let Some(p) = wa.pre_filt {
            h *= cos_band(f, p);
        }
        *c *= h;
    }
    let mut out = irfft(&spec, m);
    out.truncate(n);
    out.iter_mut().for_each(|v| *v *= 1000.0);
    Ok(out)
}

/// The Wood-Anderson instrument as poles and zeros for ground
/// **displacement** in: two zeros at 0, poles `−hω₀ ± iω₀√(1−h²)`, A0 = 1
/// (the response tends to 1 above the natural frequency), sensitivity =
/// magnification (m of trace per m of ground), quoted at 10 Hz. Unlike
/// [`wood_anderson_mm`] it has the conventional positive sign.
pub fn wood_anderson_paz(wa: &WoodAnderson) -> Paz {
    let w0 = 2.0 * PI / wa.period;
    let h = wa.damping;
    let re = -h * w0;
    let im = w0 * (1.0 - h * h).max(0.0).sqrt();
    let poles = if h < 1.0 {
        vec![Complex64::new(re, im), Complex64::new(re, -im)]
    } else {
        let d = w0 * (h * h - 1.0).sqrt();
        vec![Complex64::new(re + d, 0.0), Complex64::new(re - d, 0.0)]
    };
    Paz {
        zeros: vec![Complex64::new(0.0, 0.0); 2],
        poles,
        normalization: 1.0,
        normalization_freq: 10.0,
        sensitivity: wa.gain,
        sensitivity_freq: 10.0,
        input_units: ResponseUnits::Displacement,
        hertz: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paz_matches_the_response_magnitude() {
        let wa = WoodAnderson::default();
        let paz = wood_anderson_paz(&wa);
        for f in [0.1, 1.0, 1.25, 5.0, 20.0] {
            let a = paz.response(f).norm();
            let b = wa.response(f, GroundMotion::Displacement).norm();
            assert!((a - b).abs() / b < 1e-12, "{f}");
        }
        // Static magnification at high frequency, ObsPy's paz_wa poles.
        assert!((wa.response(1e4, GroundMotion::Displacement).norm() - 2800.0).abs() < 1e-2);
        assert!(
            (paz.poles[0] - Complex64::new(-std::f64::consts::TAU, 4.71238898038469)).norm()
                < 1e-12
        );
        let over = wood_anderson_paz(&WoodAnderson {
            damping: 1.5,
            ..wa.clone()
        });
        assert!(over.poles.iter().all(|p| p.im == 0.0 && p.re < 0.0));
    }

    #[test]
    fn errors() {
        let wa = WoodAnderson::default();
        assert!(wood_anderson_mm(&[], 100.0, GroundMotion::Velocity, &wa).is_err());
        assert!(wood_anderson_mm(&[1.0, f64::NAN], 100.0, GroundMotion::Velocity, &wa).is_err());
        assert!(wood_anderson_mm(&[1.0], -1.0, GroundMotion::Velocity, &wa).is_err());
        let bad = WoodAnderson {
            period: 0.0,
            ..wa.clone()
        };
        assert!(wood_anderson_mm(&[1.0], 100.0, GroundMotion::Velocity, &bad).is_err());
        let bad = WoodAnderson {
            pre_filt: Some([1.0, 0.5, 2.0, 3.0]),
            ..wa
        };
        assert!(wood_anderson_mm(&[1.0], 100.0, GroundMotion::Velocity, &bad).is_err());
    }

    #[test]
    fn sinusoid_amplitude_is_the_response() {
        // Steady 2 Hz ground velocity of 1e-4 m/s: WA amplitude = |H_v(2 Hz)|·1e-4 m.
        let fs = 100.0;
        let f = 2.0;
        let x: Vec<f64> = (0..6000)
            .map(|i| 1e-4 * (2.0 * PI * f * i as f64 / fs).sin())
            .collect();
        let wa = WoodAnderson::default();
        let y = wood_anderson_mm(&x, fs, GroundMotion::Velocity, &wa).unwrap();
        let peak = y[2000..4000].iter().fold(0.0f64, |a, v| a.max(v.abs()));
        let want = wa.response(f, GroundMotion::Velocity).norm() * 1e-4 * 1000.0;
        assert!((peak - want).abs() / want < 1e-3, "{peak} vs {want}");
    }
}
