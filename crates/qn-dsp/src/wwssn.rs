//! The classical WWSSN short-period and long-period seismographs behind the
//! IASPEI (2013) standard teleseismic magnitudes mb and Ms_20.
//!
//! Source: IASPEI Commission on Seismological Observation and
//! Interpretation, Magnitude Working Group, *Summary of Magnitude Working
//! Group recommendations on standard procedures for determining earthquake
//! magnitudes from digital data* (2013 March 27), Table 1 (poles and zeros
//! courtesy of C. R. Hutt, USGS), retrieved 2026-12-19 from
//! <http://www.iaspei.org/commissions/commission-on-seismological-observation-and-interpretation/Summary_WG_recommendations_20130327.pdf>;
//! the same values are in Bormann & Dewey (2014), NMSOP-2 IS 3.3, §3.1.
//!
//! Each is a displacement transfer function, poles and zeros in rad/s,
//!
//! `H(s) = A₀ · s³ / Π (s − pₖ)`,
//!
//! normalised by `A₀` to unit magnification at `f_n` (WWSSN-SP: 1 Hz,
//! `A₀ = 532.14`; WWSSN-LP: 0.04 Hz, `A₀ = 0.97866`). WWSSN-SP is the
//! "100 000 magnification" short-period instrument (`Tₛ = 0.867 s`,
//! `T_g = 0.729 s` with the coupling folded into the poles), WWSSN-LP the
//! "1500 magnification" long-period vertical (`Tₛ = 15.29 s`,
//! `T_g = 96.18 s`). A simulated trace in nm of ground displacement through
//! `H` divided by [`Wwssn::magnification`] at the measured period gives the
//! ground amplitude in nm, as the standard asks.

use crate::response::GroundMotion;
use num_complex::Complex64;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// A WWSSN standard seismograph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wwssn {
    /// The short-period seismograph of mb (IASPEI Table 1, WWSSN-SP).
    ShortPeriod,
    /// The long-period vertical seismograph of Ms_20 (IASPEI Table 1,
    /// WWSSN-LP).
    LongPeriod,
}

/// WWSSN-SP poles, rad/s (IASPEI 2013 Table 1, p1–p5).
pub const WWSSN_SP_POLES: [(f64, f64); 5] = [
    (-3.72500, -6.22000),
    (-3.72500, 6.22000),
    (-5.61200, 0.0),
    (-13.2400, 0.0),
    (-21.0800, 0.0),
];
/// WWSSN-SP normalisation `A₀` at [`WWSSN_SP_FN`].
pub const WWSSN_SP_A0: f64 = 532.14;
/// WWSSN-SP normalisation frequency, Hz.
pub const WWSSN_SP_FN: f64 = 1.0;
/// WWSSN-LP poles, rad/s (IASPEI 2013 Table 1).
pub const WWSSN_LP_POLES: [(f64, f64); 4] = [
    (-0.40180, -0.08559),
    (-0.40180, 0.08559),
    (-0.04841, 0.0),
    (-0.08816, 0.0),
];
/// WWSSN-LP normalisation `A₀` at [`WWSSN_LP_FN`].
pub const WWSSN_LP_A0: f64 = 0.97866;
/// WWSSN-LP normalisation frequency, Hz.
pub const WWSSN_LP_FN: f64 = 0.04;
/// Both have three zeros at the origin (displacement).
pub const WWSSN_ZEROS: usize = 3;

impl Wwssn {
    /// The poles, rad/s.
    pub fn poles(self) -> Vec<Complex64> {
        let list: &[(f64, f64)] = match self {
            Self::ShortPeriod => &WWSSN_SP_POLES,
            Self::LongPeriod => &WWSSN_LP_POLES,
        };
        list.iter()
            .map(|&(re, im)| Complex64::new(re, im))
            .collect()
    }

    /// The normalisation factor `A₀`.
    pub fn a0(self) -> f64 {
        match self {
            Self::ShortPeriod => WWSSN_SP_A0,
            Self::LongPeriod => WWSSN_LP_A0,
        }
    }

    /// The frequency, Hz, of unit magnification.
    pub fn normalization_freq(self) -> f64 {
        match self {
            Self::ShortPeriod => WWSSN_SP_FN,
            Self::LongPeriod => WWSSN_LP_FN,
        }
    }

    /// The trace's complex response at `f` Hz per unit ground `input`
    /// (displacement: `H(2πif)`; velocity and acceleration divide by `s`
    /// once or twice). 0 at 0 Hz.
    pub fn response(self, f: f64, input: GroundMotion) -> Complex64 {
        let s = Complex64::new(0.0, 2.0 * PI * f);
        let den: Complex64 = self.poles().iter().map(|p| s - p).product();
        let power = WWSSN_ZEROS as i32 - input.power_of_s();
        let mut num = Complex64::new(self.a0(), 0.0);
        for _ in 0..power {
            num *= s;
        }
        num / den
    }

    /// `|H|` for ground displacement at period `period_s` — what a simulated
    /// trace amplitude is divided by to give the ground amplitude. 1 at the
    /// normalisation frequency.
    pub fn magnification(self, period_s: f64) -> f64 {
        self.response(1.0 / period_s, GroundMotion::Displacement)
            .norm()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `A₀` normalises each response to 1 at its `f_n`, to the five digits
    /// the standard gives.
    #[test]
    fn unit_magnification_at_the_normalisation_frequency() {
        assert!((Wwssn::ShortPeriod.magnification(1.0) - 1.0).abs() < 1e-5);
        assert!((Wwssn::LongPeriod.magnification(25.0) - 1.0).abs() < 2e-6);
    }

    /// The shapes of the standard's Figure 1: SP peaks near 1.5 Hz at about
    /// 1.4 and falls as f³ below 1 Hz; LP peaks near 15 s at about 1.2 and
    /// falls as f⁻¹ above its peak.
    #[test]
    fn response_shapes() {
        let sp = Wwssn::ShortPeriod;
        let (f_peak, peak) = (1..400)
            .map(|k| {
                let f = k as f64 * 0.01;
                (f, sp.magnification(1.0 / f))
            })
            .fold((0.0, 0.0), |a, b| if b.1 > a.1 { b } else { a });
        assert!((1.3..1.7).contains(&f_peak), "{f_peak}");
        assert!((1.3..1.5).contains(&peak), "{peak}");
        let low = sp.magnification(100.0) / sp.magnification(50.0);
        assert!((low - 0.125).abs() < 0.002, "{low}");
        let lp = Wwssn::LongPeriod;
        let peak = (5..60)
            .map(|t| lp.magnification(t as f64))
            .fold(0.0, f64::max);
        assert!((1.15..1.25).contains(&peak), "{peak}");
        let high = lp.magnification(0.5) / lp.magnification(1.0);
        assert!((high - 0.5).abs() < 0.01, "{high}");
        // Values in the 18–22 s band of Ms_20.
        assert!((lp.magnification(20.0) - 1.1167).abs() < 1e-3);
    }

    /// Velocity and acceleration inputs divide by `s`.
    #[test]
    fn input_motions() {
        for w in [Wwssn::ShortPeriod, Wwssn::LongPeriod] {
            let f = 0.3;
            let s = Complex64::new(0.0, 2.0 * PI * f);
            let d = w.response(f, GroundMotion::Displacement);
            assert!((w.response(f, GroundMotion::Velocity) * s - d).norm() < 1e-12 * d.norm());
            assert!(
                (w.response(f, GroundMotion::Acceleration) * s * s - d).norm() < 1e-12 * d.norm()
            );
            assert_eq!(w.response(0.0, GroundMotion::Displacement).norm(), 0.0);
        }
    }
}
