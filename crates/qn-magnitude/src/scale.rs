//! Local-magnitude attenuation functions `−log A0`.
//!
//! `ML = log10 A + (−log A0)`, `A` the Wood-Anderson amplitude in mm. The
//! Taiwan scales are gdms-eq's (`magnitude.Shin1993`, `magnitude.Guan2020`)
//! with `r` the hypocentral and `delta` the epicentral distance, km; the
//! global ones are Hutton & Boore (1987) and the IASPEI (2013) standard.

use crate::error::MagnitudeError;
use serde::{Deserialize, Serialize};

/// Shin (1993, TAO 4:155–170), CWA's ML since 1994 — gdms-eq `Shin1993`:
///
/// - depth > 35 km: `0.83 log R + 0.00326 R + 1.01`
/// - depth ≤ 35 km, Δ ≤ 80 km: `log R + 0.00716 R + 0.39`
/// - depth ≤ 35 km, Δ > 80 km: `0.83 log R + 0.00261 R + 1.07`
pub fn shin1993(r: f64, delta: f64, depth: f64, _lat: f64) -> f64 {
    let lr = r.log10();
    if depth > 35.0 {
        0.83 * lr + 0.00326 * r + 1.01
    } else if delta <= 80.0 {
        lr + 0.00716 * r + 0.39
    } else {
        0.83 * lr + 0.00261 * r + 1.07
    }
}

/// Guan, Kuo-Chen & Sun (2020, TAO 31:479), gdms-eq's ML* — gdms-eq
/// `Guan2020`, with separate deep-event functions north (lat ≥ 23°) and
/// south of 23°N.
pub fn guan2020(r: f64, delta: f64, depth: f64, lat: f64) -> f64 {
    let lr = r.log10();
    if depth > 35.0 && lat >= 23.0 {
        0.83 * lr + 0.00077 * r + 1.26
    } else if depth > 35.0 {
        0.83 * lr + 0.00176 * r + 1.16
    } else if delta <= 80.0 {
        lr + 0.00401 * r + 0.58
    } else {
        0.83 * lr + 0.00234 * r + 1.11
    }
}

/// Hutton & Boore (1987, BSSA 77:2074), southern California:
/// `1.110 log(R/100) + 0.00189 (R − 100) + 3.0`, R hypocentral km, for
/// Wood-Anderson amplitudes in mm (nominal magnification 2800).
pub fn hutton_boore1987(r: f64) -> f64 {
    1.110 * (r / 100.0).log10() + 0.00189 * (r - 100.0) + 3.0
}

/// The IASPEI (2013) standard ML's distance term: `ML = log10(A) + 1.11 log10
/// R + 0.00189 R − 2.09` with `A` the **ground displacement in nm** a
/// Wood-Anderson of magnification 2080 sees (its amplitude divided by 2080)
/// and R hypocentral km. This returns `1.11 log10 R + 0.00189 R − 2.09`; see
/// [`MlScale::ml`] for the conversion from WA millimetres.
pub fn iaspei(r: f64) -> f64 {
    1.11 * r.log10() + 0.00189 * r - 2.09
}

/// A local-magnitude scale.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MlScale {
    /// [`shin1993`] (CWA, Taiwan).
    #[default]
    Shin1993,
    /// [`guan2020`] (gdms-eq's ML*).
    Guan2020,
    /// [`hutton_boore1987`].
    HuttonBoore1987,
    /// [`iaspei`] (IASPEI 2013 standard).
    Iaspei,
}

impl MlScale {
    /// Resolves a scale name — gdms-eq `ScaleByName` (`""`, `"shin1993"`,
    /// `"cwa"`, `"guan2020"`) plus `"hutton_boore1987"`/`"hb1987"` and
    /// `"iaspei"`; case-insensitive.
    pub fn by_name(name: &str) -> Result<Self, MagnitudeError> {
        match name.trim().to_ascii_lowercase().as_str() {
            "" | "shin1993" | "cwa" => Ok(Self::Shin1993),
            "guan2020" => Ok(Self::Guan2020),
            "hutton_boore1987" | "hb1987" | "huttonboore1987" => Ok(Self::HuttonBoore1987),
            "iaspei" => Ok(Self::Iaspei),
            _ => Err(MagnitudeError::UnknownScale(name.to_string())),
        }
    }

    /// `−log A0` for Wood-Anderson amplitudes in mm. For [`MlScale::Iaspei`]
    /// this assumes the IASPEI magnification 2080 (`iaspei(r) + log10(1e6/2080)`);
    /// [`MlScale::ml`] handles any magnification.
    pub fn minus_log_a0(&self, r: f64, delta: f64, depth: f64, lat: f64) -> f64 {
        match self {
            Self::Shin1993 => shin1993(r, delta, depth, lat),
            Self::Guan2020 => guan2020(r, delta, depth, lat),
            Self::HuttonBoore1987 => hutton_boore1987(r),
            Self::Iaspei => iaspei(r) + (1e6 / qn_dsp::WA_GAIN_IASPEI).log10(),
        }
    }

    /// A station's ML from a Wood-Anderson amplitude `amp_mm` simulated with
    /// magnification `wa_gain`: `log10(amp_mm) − log A0` (gdms-eq's form),
    /// except [`MlScale::Iaspei`], which first converts to ground displacement
    /// in nm (`amp_mm · 1e6 / wa_gain`), so it is independent of the
    /// magnification simulated. `NaN` for a non-positive amplitude.
    pub fn ml(&self, amp_mm: f64, wa_gain: f64, r: f64, delta: f64, depth: f64, lat: f64) -> f64 {
        if amp_mm.is_nan() || amp_mm <= 0.0 {
            return f64::NAN;
        }
        match self {
            Self::Iaspei => (amp_mm * 1e6 / wa_gain).log10() + iaspei(r),
            _ => amp_mm.log10() + self.minus_log_a0(r, delta, depth, lat),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_at_100_km() {
        // Richter's −log A0(100 km) = 3.
        assert!((shin1993(100.0, 99.5, 10.0, 24.0) - 2.99).abs() < 0.01);
        assert!((hutton_boore1987(100.0) - 3.0).abs() < 1e-15);
        assert!((MlScale::Iaspei.minus_log_a0(100.0, 100.0, 10.0, 0.0) - 3.0).abs() < 0.005);
        // Branches meet near 80 km (2.866 / 2.859 at R = 80).
        assert!(
            (shin1993(80.0, 80.0, 10.0, 24.0) - shin1993(80.0, 80.0001, 10.0, 24.0)).abs() < 0.01
        );
    }

    #[test]
    fn iaspei_is_independent_of_magnification() {
        let ground_nm = 1000.0;
        let a2080 = ground_nm * 2080.0 / 1e6;
        let a2800 = ground_nm * 2800.0 / 1e6;
        let m1 = MlScale::Iaspei.ml(a2080, 2080.0, 50.0, 48.0, 10.0, 0.0);
        let m2 = MlScale::Iaspei.ml(a2800, 2800.0, 50.0, 48.0, 10.0, 0.0);
        assert!((m1 - m2).abs() < 1e-12);
        assert!((m1 - (3.0 + iaspei(50.0))).abs() < 1e-12);
        assert!(
            (m1 - (a2080.log10() + MlScale::Iaspei.minus_log_a0(50.0, 48.0, 10.0, 0.0))).abs()
                < 1e-12
        );
        assert!(
            MlScale::Shin1993
                .ml(0.0, 2800.0, 50.0, 48.0, 10.0, 0.0)
                .is_nan()
        );
        assert!(
            MlScale::Shin1993
                .ml(f64::NAN, 2800.0, 50.0, 48.0, 10.0, 0.0)
                .is_nan()
        );
    }

    #[test]
    fn names() {
        assert_eq!(MlScale::by_name("").unwrap(), MlScale::Shin1993);
        assert_eq!(MlScale::by_name("CWA").unwrap(), MlScale::Shin1993);
        assert_eq!(MlScale::by_name("guan2020").unwrap(), MlScale::Guan2020);
        assert_eq!(
            MlScale::by_name("hb1987").unwrap(),
            MlScale::HuttonBoore1987
        );
        assert_eq!(MlScale::by_name("iaspei").unwrap(), MlScale::Iaspei);
        assert_eq!(
            MlScale::by_name("nope"),
            Err(MagnitudeError::UnknownScale("nope".into()))
        );
        assert_eq!(MlScale::default(), MlScale::Shin1993);
        assert_eq!(
            serde_json::to_string(&MlScale::HuttonBoore1987).unwrap(),
            "\"hutton_boore1987\""
        );
    }
}
