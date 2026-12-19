//! A damped pendulum seismograph driven by ground motion: the displacement
//! seismograph of the JMA magnitude Mj (natural period 5 s, damping 0.55).
//!
//! The pendulum obeys `ẍ + 2hω₀ẋ + ω₀²x = −ü_g`, so its displacement `x`
//! responds to ground acceleration with `H_a(s) = −1 / (s² + 2hω₀s + ω₀²)`,
//! to ground velocity with `s·H_a(s)` and to ground displacement with
//! `s²·H_a(s)`. For periods well below `T₀`, `|s²·H_a| → 1`: the trace is the
//! ground displacement; for longer periods it falls off as `(T₀/T)²`.
//!
//! [`seismograph`] runs it in the time domain as one second-order IIR
//! section from the bilinear transform of `H`, in `f64`, starting at rest.
//! The transform maps analog `ω` to digital `2/Δ · tan(ωΔ/2)`: at 100 Hz the
//! response is off by 0.13 % at 2 Hz and 0.8 % at 5 Hz, and the pendulum's
//! own resonance (0.2 Hz) by 3·10⁻⁵ — far below what a magnitude reads.

use crate::butter::Sos;
use crate::error::{DspError, Result, check_rate, invalid};
use crate::filter::sosfilt;
use crate::response::GroundMotion;
use num_complex::Complex64;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// A pendulum seismograph's natural period and damping.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Seismograph {
    /// Natural period `T₀`, s.
    pub period: f64,
    /// Fraction of critical damping `h`.
    pub damping: f64,
}

impl Seismograph {
    /// The JMA displacement seismograph behind Mj (Tsuboi 1954): `T₀ = 5 s`,
    /// `h = 0.55`.
    pub const JMA_DISPLACEMENT: Self = Self {
        period: 5.0,
        damping: 0.55,
    };

    /// `ω₀ = 2π / T₀`, rad/s.
    pub fn omega0(&self) -> f64 {
        2.0 * PI / self.period
    }

    /// The pendulum displacement's complex response at `f` Hz to ground
    /// `input` (metres per input unit), with the equation's sign.
    pub fn response(&self, f: f64, input: GroundMotion) -> Complex64 {
        let w0 = self.omega0();
        let s = Complex64::new(0.0, 2.0 * PI * f);
        let mut h = Complex64::new(-1.0, 0.0)
            / (s * s
                + Complex64::new(2.0 * self.damping * w0, 0.0) * s
                + Complex64::new(w0 * w0, 0.0));
        for _ in 0..(2 - input.power_of_s()) {
            h *= s;
        }
        h
    }

    /// The bilinear transform of [`Self::response`] at sampling rate `fs`,
    /// `s = 2fs·(1 − z⁻¹)/(1 + z⁻¹)`, as one section. Errors on a bad rate,
    /// a non-positive period or a negative damping.
    pub fn sos(&self, fs: f64, input: GroundMotion) -> Result<Sos> {
        check_rate("fs", fs)?;
        if !(self.period.is_finite() && self.period > 0.0) {
            return Err(invalid(
                "period",
                format!("must be > 0, got {}", self.period),
            ));
        }
        if !(self.damping.is_finite() && self.damping >= 0.0) {
            return Err(invalid(
                "damping",
                format!("must be >= 0, got {}", self.damping),
            ));
        }
        let k = 2.0 * fs;
        let w0 = self.omega0();
        let (k2, c, w2) = (k * k, 2.0 * self.damping * w0 * k, w0 * w0);
        // (s² + 2hω₀s + ω₀²)·(1 + z⁻¹)² in powers of z⁻¹.
        let a0 = k2 + c + w2;
        let a = [1.0, 2.0 * (w2 - k2) / a0, (k2 - c + w2) / a0];
        // −s^(2−p)·(1 + z⁻¹)²: −(1 + z⁻¹)², −k(1 − z⁻²), −k²(1 − z⁻¹)².
        let num = match input {
            GroundMotion::Acceleration => [-1.0, -2.0, -1.0],
            GroundMotion::Velocity => [-k, 0.0, k],
            GroundMotion::Displacement => [-k2, 2.0 * k2, -k2],
        };
        Ok(Sos {
            b: num.map(|v| v / a0),
            a,
        })
    }
}

/// The pendulum displacement (m) of seismograph `s` driven by ground motion
/// `x` (m, m/s or m/s² per `input`, sampled at `fs`), starting at rest: one
/// pass of [`Seismograph::sos`]. Remove the mean (and taper) first — a
/// constant acceleration `a` alone holds the pendulum at `−a/ω₀²`.
///
/// Errors on empty or non-finite input (split gaps first), a bad rate, or a
/// bad period or damping.
pub fn seismograph(x: &[f64], fs: f64, input: GroundMotion, s: &Seismograph) -> Result<Vec<f64>> {
    if x.is_empty() {
        return Err(DspError::EmptyInput);
    }
    if x.iter().any(|v| !v.is_finite()) {
        return Err(invalid("x", "contains non-finite samples (gaps)"));
    }
    let section = s.sos(fs, input)?;
    let mut y = x.to_vec();
    sosfilt(&[section], &mut y);
    Ok(y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::butter::sos_response;

    const JMA: Seismograph = Seismograph::JMA_DISPLACEMENT;

    /// `|x / u_g|` of the analog pendulum at period `t`: `ω² / √((ω₀² −
    /// ω²)² + (2hω₀ω)²)`, written out independently of [`Seismograph::response`].
    fn displacement_gain(s: &Seismograph, t: f64) -> f64 {
        let (w, w0) = (2.0 * PI / t, s.omega0());
        w * w / ((w0 * w0 - w * w).powi(2) + (2.0 * s.damping * w0 * w).powi(2)).sqrt()
    }

    /// The steady amplitude (m) of the pendulum for a ground sine of period
    /// `t` (a whole number of samples), amplitude `amp` in the units of
    /// `input`, after the start-up has decayed: √2 × the RMS of the last two
    /// periods (a sampled peak would miss the crest by up to 1 − cos(π/N)).
    fn steady_peak(t: f64, amp: f64, input: GroundMotion, fs: f64) -> f64 {
        // 1/(hω₀) = 1.45 s: 40 s plus ten periods is e^-27 of the start.
        let n = ((40.0 + 12.0 * t) * fs) as usize;
        let x: Vec<f64> = (0..n)
            .map(|i| amp * (2.0 * PI * i as f64 / fs / t).sin())
            .collect();
        let y = seismograph(&x, fs, input, &JMA).unwrap();
        let tail = (2.0 * t * fs).round() as usize;
        let ms = y[n - tail..].iter().map(|v| v * v).sum::<f64>() / tail as f64;
        (2.0 * ms).sqrt()
    }

    /// The analog response is the closed form at every period: ≈ 1 in
    /// displacement for T ≪ T₀, `2h`'s resonance at T₀, `(T/T₀)²` beyond.
    #[test]
    fn analog_response_is_the_pendulum() {
        for t in [0.1, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0] {
            let h = JMA.response(1.0 / t, GroundMotion::Displacement).norm();
            assert!((h - displacement_gain(&JMA, t)).abs() < 1e-12, "T = {t}");
        }
        assert!((JMA.response(10.0, GroundMotion::Displacement).norm() - 1.0).abs() < 1e-3);
        let at_t0 = JMA.response(0.2, GroundMotion::Displacement).norm();
        assert!((at_t0 - 1.0 / (2.0 * 0.55)).abs() < 1e-12);
        let long = JMA.response(1.0 / 100.0, GroundMotion::Displacement).norm();
        assert!((long / (5.0f64 / 100.0).powi(2) - 1.0).abs() < 0.01);
        // Acceleration and velocity inputs divide by ω² and ω.
        let w = 2.0 * PI * 0.5;
        let d = JMA.response(0.5, GroundMotion::Displacement).norm();
        assert!((JMA.response(0.5, GroundMotion::Velocity).norm() * w - d).abs() < 1e-12);
        assert!((JMA.response(0.5, GroundMotion::Acceleration).norm() * w * w - d).abs() < 1e-12);
    }

    /// The digital section matches the analog pendulum within the bilinear
    /// warping, for each input kind.
    #[test]
    fn digital_section_matches_the_analog_response() {
        let fs = 100.0;
        for input in [
            GroundMotion::Acceleration,
            GroundMotion::Velocity,
            GroundMotion::Displacement,
        ] {
            let sos = JMA.sos(fs, input).unwrap();
            for t in [0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0] {
                let f = 1.0 / t;
                let want = JMA.response(f, input);
                let got = sos_response(&[sos], f, fs);
                assert!(
                    ((got - want).norm() / want.norm()) < 3e-3,
                    "{input:?} T = {t}: {got} vs {want}"
                );
            }
        }
    }

    /// A ground sine of known period and amplitude drives the pendulum to
    /// the transfer function's amplitude: displacement ≈ the ground's for
    /// T ≪ T₀ (0.5 s: within 0.4 %), 1/(2h) at T₀, falling off beyond —
    /// from acceleration (as Mj reads strong-motion records) and velocity.
    #[test]
    fn sine_amplitude_is_the_transfer_function() {
        let fs = 100.0;
        let d = 1e-3; // 1 mm of ground displacement
        for t in [0.5, 1.0, 2.0, 5.0, 10.0, 20.0] {
            let w = 2.0 * PI / t;
            let want = displacement_gain(&JMA, t) * d;
            let from_acc = steady_peak(t, d * w * w, GroundMotion::Acceleration, fs);
            let from_vel = steady_peak(t, d * w, GroundMotion::Velocity, fs);
            for (name, got) in [("acc", from_acc), ("vel", from_vel)] {
                assert!(
                    (got - want).abs() / want < 3e-3,
                    "{name} T = {t}: {got} vs {want}"
                );
            }
        }
        let short = steady_peak(0.5, d * (4.0 * PI).powi(2), GroundMotion::Acceleration, fs);
        assert!((short / d - 1.0).abs() < 0.006, "{short}");
    }

    /// A constant acceleration holds the pendulum at `−a/ω₀²`: why the mean
    /// must come off first.
    #[test]
    fn constant_acceleration_is_a_static_offset() {
        let fs = 100.0;
        let a = 0.01; // 1 gal
        let y = seismograph(&vec![a; 6000], fs, GroundMotion::Acceleration, &JMA).unwrap();
        let w0 = JMA.omega0();
        assert!((y[5999] + a / (w0 * w0)).abs() < 1e-9 * a);
    }

    #[test]
    fn errors() {
        let ok = [1.0, 2.0];
        assert!(seismograph(&[], 100.0, GroundMotion::Velocity, &JMA).is_err());
        assert!(seismograph(&[1.0, f64::NAN], 100.0, GroundMotion::Velocity, &JMA).is_err());
        assert!(seismograph(&ok, 0.0, GroundMotion::Velocity, &JMA).is_err());
        let bad = Seismograph {
            period: 0.0,
            damping: 0.55,
        };
        assert!(seismograph(&ok, 100.0, GroundMotion::Velocity, &bad).is_err());
        let bad = Seismograph {
            period: 5.0,
            damping: -0.1,
        };
        assert!(seismograph(&ok, 100.0, GroundMotion::Velocity, &bad).is_err());
    }
}
