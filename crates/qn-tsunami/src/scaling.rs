//! Size of a fault from its moment magnitude.
//!
//! Every relation is used at the magnitude that is given, also outside of the
//! range of its data; [`crate::resolve()`] then warns.

use serde::{Deserialize, Serialize};

/// A published relation between moment magnitude and fault size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScalingId {
    /// Strasser et al. (2010), interface.
    StrasserInterface,
    /// Strasser et al. (2010), intraslab.
    StrasserIntraslab,
    /// Allen & Hayes (2017), interface.
    AllenHayesInterface,
    /// Allen & Hayes (2017), intraslab.
    AllenHayesIntraslab,
    /// Blaser et al. (2010), reverse faults, all regions.
    BlaserReverse,
    /// Murotani et al. (2013), plate boundary.
    Murotani,
    /// Thingbaijam et al. (2017), interface.
    ThingbaijamInterface,
    /// Wells & Coppersmith (1994), all slip types.
    WellsCoppersmith,
    /// Yen & Ma (2011), Taiwan and other collision zones.
    YenMa,
}

/// The kind of earthquake a relation was made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Setting {
    Interface,
    Intraslab,
    /// Reverse faults of any setting.
    Reverse,
    /// Shallow crust, all slip types.
    Crustal,
    /// Crust of a collision zone.
    Collision,
}

/// What is known about a relation, for lists and for the report.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ScalingInfo {
    pub id: ScalingId,
    /// The authors and the year.
    pub name: &'static str,
    pub reference: &'static str,
    pub setting: Setting,
    /// Moment magnitudes of the data.
    pub mw_min: f64,
    pub mw_max: f64,
    /// Published standard deviations of log₁₀ L and log₁₀ W; `None` where the
    /// relation gives the area.
    pub sigma_length: Option<f64>,
    pub sigma_width: Option<f64>,
}

/// Every relation, in the order of the lists.
pub const SCALINGS: [ScalingInfo; 9] = [
    ScalingInfo {
        id: ScalingId::StrasserInterface,
        name: "Strasser et al. (2010)",
        reference: "Strasser, Arango & Bommer (2010), Seismol. Res. Lett. 81, 941",
        setting: Setting::Interface,
        mw_min: 6.3,
        mw_max: 9.4,
        sigma_length: Some(0.180),
        sigma_width: Some(0.173),
    },
    ScalingInfo {
        id: ScalingId::AllenHayesInterface,
        name: "Allen & Hayes (2017)",
        reference: "Allen & Hayes (2017), Bull. Seismol. Soc. Am. 107, 1240",
        setting: Setting::Interface,
        mw_min: 7.1,
        mw_max: 9.5,
        sigma_length: Some(0.182),
        sigma_width: Some(0.137),
    },
    ScalingInfo {
        id: ScalingId::ThingbaijamInterface,
        name: "Thingbaijam et al. (2017)",
        reference: "Thingbaijam, Mai & Goda (2017), Bull. Seismol. Soc. Am. 107, 2225",
        setting: Setting::Interface,
        mw_min: 6.7,
        mw_max: 9.2,
        sigma_length: Some(0.107),
        sigma_width: Some(0.099),
    },
    ScalingInfo {
        id: ScalingId::Murotani,
        name: "Murotani et al. (2013)",
        reference: "Murotani, Satake & Fujii (2013), Geophys. Res. Lett. 40, 5070",
        setting: Setting::Interface,
        mw_min: 6.7,
        mw_max: 9.2,
        sigma_length: None,
        sigma_width: None,
    },
    ScalingInfo {
        id: ScalingId::StrasserIntraslab,
        name: "Strasser et al. (2010)",
        reference: "Strasser, Arango & Bommer (2010), Seismol. Res. Lett. 81, 941",
        setting: Setting::Intraslab,
        mw_min: 5.9,
        mw_max: 7.8,
        sigma_length: Some(0.146),
        sigma_width: Some(0.067),
    },
    ScalingInfo {
        id: ScalingId::AllenHayesIntraslab,
        name: "Allen & Hayes (2017)",
        reference: "Allen & Hayes (2017), Bull. Seismol. Soc. Am. 107, 1240",
        setting: Setting::Intraslab,
        mw_min: 7.3,
        mw_max: 8.3,
        sigma_length: Some(0.14),
        sigma_width: Some(0.15),
    },
    ScalingInfo {
        id: ScalingId::BlaserReverse,
        name: "Blaser et al. (2010)",
        reference: "Blaser, Krüger, Ohrnberger & Scherbaum (2010), Bull. Seismol. Soc. Am. 100, 2914",
        setting: Setting::Reverse,
        mw_min: 6.1,
        mw_max: 9.5,
        sigma_length: Some(0.18),
        sigma_width: Some(0.17),
    },
    ScalingInfo {
        id: ScalingId::WellsCoppersmith,
        name: "Wells & Coppersmith (1994)",
        reference: "Wells & Coppersmith (1994), Bull. Seismol. Soc. Am. 84, 974",
        setting: Setting::Crustal,
        mw_min: 4.8,
        mw_max: 8.1,
        sigma_length: Some(0.16),
        sigma_width: Some(0.15),
    },
    ScalingInfo {
        id: ScalingId::YenMa,
        name: "Yen & Ma (2011)",
        reference: "Yen & Ma (2011), Bull. Seismol. Soc. Am. 101, 464",
        setting: Setting::Collision,
        mw_min: 4.6,
        mw_max: 8.9,
        sigma_length: None,
        sigma_width: None,
    },
];

/// What is known about a relation.
pub fn scaling(id: ScalingId) -> &'static ScalingInfo {
    SCALINGS
        .iter()
        .find(|s| s.id == id)
        .expect("every relation is in the list")
}

/// Seismic moment in N·m (Hanks & Kanamori, 1979, in the form of the IASPEI
/// standard).
pub fn moment(mw: f64) -> f64 {
    10f64.powf(1.5 * mw + 9.1)
}

/// Moment magnitude of a seismic moment in N·m.
pub fn magnitude(m0: f64) -> f64 {
    (m0.log10() - 9.1) / 1.5
}

/// Murotani et al. give the area. The rectangle is twice as long as it is wide,
/// up to this width in km, which the widest ruptures of plate boundaries reach.
const MUROTANI_WIDTH_KM: f64 = 200.0;

/// Seismic moment in N·m at which the relation of Yen & Ma changes.
const YEN_MA_BREAK: f64 = 1e20;

/// Whether an earthquake is on the branch of Yen & Ma for large ones. The other
/// one has a slip of 0.48 m at every magnitude, a quarter of what the first one and
/// every other relation give at the break.
pub(crate) fn yen_ma_is_large(mw: f64) -> bool {
    moment(mw) >= YEN_MA_BREAK
}

/// Length and width in km.
pub fn size(id: ScalingId, mw: f64) -> (f64, f64) {
    let line = |a: f64, b: f64| 10f64.powf(a + b * mw);
    match id {
        ScalingId::StrasserInterface => (line(-2.477, 0.585), line(-0.882, 0.351)),
        ScalingId::StrasserIntraslab => (line(-2.350, 0.562), line(-1.058, 0.356)),
        ScalingId::AllenHayesInterface => {
            let width = if mw <= 8.67 {
                line(-1.91, 0.48)
            } else {
                10f64.powf(2.29)
            };
            (line(-2.90, 0.63), width)
        }
        ScalingId::AllenHayesIntraslab => (line(-3.03, 0.63), line(-1.01, 0.35)),
        ScalingId::BlaserReverse => (line(-2.37, 0.57), line(-1.86, 0.46)),
        ScalingId::ThingbaijamInterface => (line(-2.412, 0.583), line(-0.880, 0.366)),
        ScalingId::WellsCoppersmith => (line(-2.44, 0.59), line(-1.01, 0.32)),
        ScalingId::Murotani => {
            let area = 1.34e-10 * moment(mw).powf(2.0 / 3.0);
            let width = (area / 2.0).sqrt().min(MUROTANI_WIDTH_KM);
            (area / width, width)
        }
        ScalingId::YenMa => {
            // The two branches do not meet: at the break the lower one gives
            // four times the area of the upper one.
            let m0 = moment(mw);
            let log = m0.log10();
            if m0 < YEN_MA_BREAK {
                let side = 10f64.powf(log / 2.0 - 8.08);
                (side, side)
            } else {
                (10f64.powf(log / 3.0 - 4.84), 10f64.powf(log / 3.0 - 5.27))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [ScalingId; 9] = [
        ScalingId::StrasserInterface,
        ScalingId::StrasserIntraslab,
        ScalingId::AllenHayesInterface,
        ScalingId::AllenHayesIntraslab,
        ScalingId::BlaserReverse,
        ScalingId::Murotani,
        ScalingId::ThingbaijamInterface,
        ScalingId::WellsCoppersmith,
        ScalingId::YenMa,
    ];

    #[test]
    fn every_relation_is_listed_once() {
        for id in ALL {
            assert_eq!(SCALINGS.iter().filter(|s| s.id == id).count(), 1);
            let s = scaling(id);
            assert!(s.mw_min < s.mw_max);
        }
    }

    #[test]
    fn moment_and_magnitude_are_inverse() {
        assert!((moment(6.0) / 1.2589e18 - 1.0).abs() < 1e-4);
        for mw in [5.0, 7.3, 9.1] {
            assert!((magnitude(moment(mw)) - mw).abs() < 1e-12);
        }
    }

    /// The papers fit the area on its own as well. Length times width has to
    /// agree with it within the standard deviation of that fit, which finds a
    /// wrong coefficient in either.
    #[test]
    fn length_times_width_is_the_published_area() {
        for (id, a, b, sigma) in [
            (ScalingId::StrasserInterface, -3.476, 0.952, 0.304),
            (ScalingId::StrasserIntraslab, -3.225, 0.890, 0.184),
            (ScalingId::AllenHayesInterface, -5.62, 1.22, 0.256),
            (ScalingId::AllenHayesIntraslab, -3.89, 0.96, 0.19),
            (ScalingId::ThingbaijamInterface, -3.292, 0.949, 0.150),
            (ScalingId::WellsCoppersmith, -3.49, 0.91, 0.24),
        ] {
            let info = scaling(id);
            for k in 0..=10 {
                let mw = info.mw_min + (info.mw_max.min(8.6) - info.mw_min) * f64::from(k) / 10.0;
                let (l, w) = size(id, mw);
                let off = (l * w).log10() - (a + b * mw);
                assert!(off.abs() < sigma, "{id:?} at {mw}: {off}");
            }
        }
        let (l, w) = size(ScalingId::Murotani, 9.1);
        assert!((l * w / (1.34e-10 * moment(9.1).powf(2.0 / 3.0)) - 1.0).abs() < 1e-12);
    }

    /// The papers that give a mean slip too: with length and width it has to make
    /// the moment at a rigidity of rock.
    #[test]
    fn the_published_slip_closes_the_moment() {
        for mw in [7.5, 8.0, 8.8] {
            let m0 = moment(mw);
            let (l, w) = size(ScalingId::YenMa, mw);
            let slip = 10f64.powf(m0.log10() / 3.0 - 4.37) / 100.0;
            let rigidity = m0 / (l * w * 1e6 * slip);
            assert!((rigidity / 3.02e10 - 1.0).abs() < 0.01, "{rigidity:e}");
            let (l, w) = size(ScalingId::Murotani, mw);
            let rigidity = m0 / (l * w * 1e6 * 1.66e-7 * m0.cbrt());
            assert!((rigidity / 4.5e10 - 1.0).abs() < 0.01, "{rigidity:e}");
        }
        // The lower branch of Yen & Ma has one slip, 10^1.68 cm.
        let m0 = moment(6.5);
        let (l, w) = size(ScalingId::YenMa, 6.5);
        let rigidity = m0 / (l * w * 1e6 * 10f64.powf(1.68) / 100.0);
        assert!((rigidity / 3.02e10 - 1.0).abs() < 0.01, "{rigidity:e}");
    }

    #[test]
    fn faults_grow_with_the_magnitude() {
        for info in &SCALINGS {
            let mut last = 0.0;
            let steps = ((info.mw_max - info.mw_min) / 0.05) as i32;
            for k in 0..=steps {
                let mw = info.mw_min + f64::from(k) * 0.05;
                let (l, w) = size(info.id, mw);
                // Yen & Ma's area falls back at the break between its branches.
                let broken = info.id == ScalingId::YenMa && (7.25..7.35).contains(&mw);
                assert!(l * w > last || broken, "{:?} at {mw}", info.id);
                // Some relations make small ruptures wider than long.
                assert!(l > 0.7 * w, "{:?} at {mw}: {l} × {w}", info.id);
                last = l * w;
            }
        }
    }

    #[test]
    fn a_great_earthquake_has_the_size_of_the_known_ones() {
        // 2011 Tohoku and 2010 Maule: 450–600 km by 150–220 km.
        for id in [
            ScalingId::StrasserInterface,
            ScalingId::AllenHayesInterface,
            ScalingId::ThingbaijamInterface,
            ScalingId::Murotani,
        ] {
            let (l, w) = size(id, 9.0);
            assert!((450.0..800.0).contains(&l), "{id:?} {l}");
            assert!((150.0..290.0).contains(&w), "{id:?} {w}");
        }
    }
}
