//! Whether a reported magnitude is only a lower bound, or was measured
//! outside the region its formula was calibrated for.
//!
//! Every magnitude here saturates for large earthquakes:
//!
//! - **ML / ML\***: the Wood-Anderson peak (0.8 s instrument) stops growing
//!   with the source above about 6.5 ([`ML_LOWER_BOUND`]). Shin (1993) and
//!   Guan et al. (2020) are fitted to Taiwan's records: outside Taiwan they
//!   are indicative only.
//! - **Mpd**: the 3 s P window misses most of a larger rupture; gdms-eq
//!   notes it "starts to saturate above 6" (the 2025 Dapu M6.4 read 6.26),
//!   hence [`MPD_LOWER_BOUND`].
//! - **Mw** (Brune spectral fit): a S window of at most 20 s and a 0.2 Hz
//!   floor cannot see the plateau of an event whose corner frequency lies
//!   below the band, so the plateau is read off the ω² fall-off: a spectral
//!   Mw at or above [`MW_SPECTRAL_LOWER_BOUND`], or a fitted corner within
//!   [`MW_CORNER_BAND_FACTOR`] of the lowest frequency fitted, is a lower
//!   bound. (The large-event correction lifts the value; it was calibrated
//!   on Taiwan events up to about 6.5, not on larger ones.) So is one whose
//!   fitted corner implies a stress drop above [`MW_MAX_STRESS_DROP_MPA`]
//!   (no source has that corner: it is the window's), or whose band starts
//!   at the floor at most stations while the Brune corner of an event its
//!   size at [`MW_BRUNE_STRESS_DROP_MPA`] lies within
//!   [`MW_CORNER_BAND_FACTOR`] of the floor (the 2026-07-28 Kumamoto Mww
//!   6.8 read a spectral 5.99, corrected 6.30, from a corner at 0.87 Hz:
//!   162 MPa).
//! - **Mw\*** (the regional CMT) does not saturate in its band, but its
//!   Green's functions are those of a Taiwan crust: outside Taiwan another
//!   crust shifts the depth, the moment and the mechanism, so it is
//!   indicative only.
//! - **Md** is withheld outright instead ([`crate::md::MD_MAX`]).
//! - **Mj** (5 s displacement seismograph) saturates above about 8
//!   ([`MJ_LOWER_BOUND`]). Tsuboi's formula is JMA's for shallow events in
//!   and around Japan: deeper than [`crate::mj::MJ_MAX_DEPTH_KM`] it does not
//!   strictly apply (`deep_source`), and outside Japan
//!   ([`crate::mj::in_mj_region`]) it is outside its calibration region.
//! - **mb** (1 s WWSSN-SP P waves) saturates near 6 ([`MB_LOWER_BOUND`]);
//!   **mB_BB**, **Ms_20** and **Ms_BB** near 8 ([`MB_BB_LOWER_BOUND`],
//!   [`MS_LOWER_BOUND`]; Bormann & Dewey 2014, NMSOP-2 IS 3.3). They are
//!   global scales: no region note.
//! - **Mwp** (the integrated P displacement within 120 s) underestimates
//!   from about 7.5 ([`crate::mwp::MWP_LOWER_BOUND`]; Lomax & Michelini
//!   2009).
//!
//! The measured results carry the rules ([`crate::MlResult::bound_reason`],
//! [`crate::PdResult::bound_reason`], [`crate::MwResult::bound_reason`],
//! [`crate::MjResult::qualifier`]); [`qualify_value`] applies those that need
//! only the value and the hypocentre, for magnitudes whose measurements are
//! gone (an event read from a file, the monitor).

use qn_core::{Hypocenter, MagType};
use serde::{Deserialize, Serialize};

use crate::config::{MagnitudeConfig, MwConfig};
use crate::mj::{MJ_MAX_DEPTH_KM, in_mj_region};
use crate::mw::large_event_corrected;
use crate::teleseismic::TeleScale;
use crate::warning::WarningReason;

/// ML and ML* at or above this are lower bounds (Wood-Anderson saturation).
pub const ML_LOWER_BOUND: f64 = 6.5;
/// Mpd at or above this is a lower bound (the 3 s P window saturates).
pub const MPD_LOWER_BOUND: f64 = 6.0;
/// A spectral Mw (before the large-event correction) at or above this is a
/// lower bound: its corner frequency lies below the 0.2 Hz band floor.
pub const MW_SPECTRAL_LOWER_BOUND: f64 = 6.0;
/// A fitted corner frequency at or below this many times the lowest
/// frequency fitted makes Mw a lower bound: the plateau is not in the band.
pub const MW_CORNER_BAND_FACTOR: f64 = 2.0;
/// A fitted corner implying a stress drop above this, MPa, makes Mw a
/// lower bound: global earthquakes' stress drops lie between about 0.3 and
/// 50 MPa, median 4 MPa (Allmann & Shearer 2009, JGR 114, B01310), so such
/// a corner is not the source's but the window's or the attenuation's.
pub const MW_MAX_STRESS_DROP_MPA: f64 = 100.0;
/// The stress drop, MPa, of the Brune corner an Mw is checked against when
/// most stations start their band at the floor: high for crustal events,
/// so the corner it gives is on the high side.
pub const MW_BRUNE_STRESS_DROP_MPA: f64 = 10.0;
/// Mj at or above this is a lower bound (the 5 s displacement peak
/// saturates).
pub const MJ_LOWER_BOUND: f64 = 8.0;
/// mb at or above this is a lower bound (the 1 s P amplitude saturates).
pub const MB_LOWER_BOUND: f64 = 6.0;
/// mB_BB at or above this is a lower bound.
pub const MB_BB_LOWER_BOUND: f64 = 8.0;
/// Ms_20 and Ms_BB at or above this are lower bounds (20 s and broadband
/// surface waves saturate).
pub const MS_LOWER_BOUND: f64 = 8.0;

/// Why a magnitude is a lower bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundReason {
    /// Mw: the spectral value is at least [`MW_SPECTRAL_LOWER_BOUND`].
    SpectralSaturation,
    /// Mw: the fitted corner frequency is at most [`MW_CORNER_BAND_FACTOR`]
    /// × the lowest frequency fitted.
    CornerBelowBand,
    /// Mw: the fitted corner implies a stress drop above
    /// [`MW_MAX_STRESS_DROP_MPA`].
    StressDropImplausible,
    /// Mw: most bands start at the floor and the Brune corner of the Mw at
    /// [`MW_BRUNE_STRESS_DROP_MPA`] is within [`MW_CORNER_BAND_FACTOR`] of
    /// it.
    PlateauBelowBand,
    /// Mpd: at least [`MPD_LOWER_BOUND`].
    PdSaturation,
    /// ML / ML*: at least [`ML_LOWER_BOUND`].
    MlSaturation,
    /// Mj: at least [`MJ_LOWER_BOUND`].
    MjSaturation,
    /// mb: at least [`MB_LOWER_BOUND`].
    MbSaturation,
    /// mB_BB: at least [`MB_BB_LOWER_BOUND`].
    MbBbSaturation,
    /// Ms_20: at least [`MS_LOWER_BOUND`].
    #[serde(rename = "ms_20_saturation")]
    Ms20Saturation,
    /// Ms_BB: at least [`MS_LOWER_BOUND`].
    MsBbSaturation,
    /// Mwp: at least [`crate::mwp::MWP_LOWER_BOUND`].
    MwpSaturation,
}

impl BoundReason {
    /// The `snake_case` name the views and files carry.
    pub fn code(self) -> &'static str {
        match self {
            Self::SpectralSaturation => "spectral_saturation",
            Self::CornerBelowBand => "corner_below_band",
            Self::StressDropImplausible => "stress_drop_implausible",
            Self::PlateauBelowBand => "plateau_below_band",
            Self::PdSaturation => "pd_saturation",
            Self::MlSaturation => "ml_saturation",
            Self::MjSaturation => "mj_saturation",
            Self::MbSaturation => "mb_saturation",
            Self::MbBbSaturation => "mb_bb_saturation",
            Self::Ms20Saturation => "ms_20_saturation",
            Self::MsBbSaturation => "ms_bb_saturation",
            Self::MwpSaturation => "mwp_saturation",
        }
    }
}

/// How far a reported magnitude can be taken: a lower bound, outside the
/// region its formula was calibrated for, deeper than its formula is for,
/// and/or possibly inaccurate ([`crate::warning`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MagnitudeQualifier {
    /// `ML`, `ML*`, `Mw`, `Mpd`, `Mj` (as [`MagType`]'s `Display`).
    pub mag_type: String,
    /// The method saturates at this value: the magnitude is at least this.
    #[serde(default)]
    pub lower_bound: bool,
    /// Why it is a lower bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_reason: Option<BoundReason>,
    /// ML / ML* on a Taiwan scale and Mw* for an epicentre outside Taiwan;
    /// Mj for an epicentre outside Japan.
    #[serde(default)]
    pub out_of_region: bool,
    /// Mj for a focus deeper than [`MJ_MAX_DEPTH_KM`]: Tsuboi's formula is
    /// for shallow events.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deep_source: bool,
    /// Why the value may be inaccurate ([`crate::warning`]), apart from
    /// being a lower bound; empty when nothing is known against it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<WarningReason>,
}

impl MagnitudeQualifier {
    /// A qualifier for `mag_type` with a lower bound for `reason` (when
    /// `Some`) and the region flag.
    pub fn new(mag_type: MagType, reason: Option<BoundReason>, out_of_region: bool) -> Self {
        Self {
            mag_type: mag_type.to_string(),
            lower_bound: reason.is_some(),
            bound_reason: reason,
            out_of_region,
            deep_source: false,
            warnings: Vec::new(),
        }
    }

    /// Whether it says anything (a lower bound, out of region, too deep,
    /// possibly inaccurate).
    pub fn is_flagged(&self) -> bool {
        self.lower_bound || self.out_of_region || self.deep_source || self.is_inaccurate()
    }

    /// Whether the value may be inaccurate ([`Self::warnings`]).
    pub fn is_inaccurate(&self) -> bool {
        !self.warnings.is_empty()
    }

    /// Adds `other`'s flags (for the same magnitude type): each flag set in
    /// either is set; the reason is this one's, else `other`'s; `other`'s
    /// warnings of a kind this one lacks are added.
    pub fn merge(&mut self, other: &Self) {
        self.lower_bound |= other.lower_bound;
        self.out_of_region |= other.out_of_region;
        self.deep_source |= other.deep_source;
        if self.bound_reason.is_none() {
            self.bound_reason = other.bound_reason;
        }
        for w in &other.warnings {
            if !self.warnings.iter().any(|mine| mine.code() == w.code()) {
                self.warnings.push(w.clone());
            }
        }
    }
}

/// The value a final (large-event corrected) Mw has when its spectral value
/// is [`MW_SPECTRAL_LOWER_BOUND`] under `cfg`: the lower-bound threshold
/// for an Mw whose spectral value is no longer known.
pub fn mw_lower_bound_value(cfg: &MwConfig) -> f64 {
    large_event_corrected(MW_SPECTRAL_LOWER_BOUND, &cfg.with_defaults())
}

/// Where an event is, as the region and depth rules read it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SourcePlace {
    /// The epicentre lies in the region the Taiwan ML scales were
    /// calibrated and Mw*'s Green's functions computed for (true when
    /// unknown: no note).
    pub in_taiwan: bool,
    /// The hypocentre, for Mj's region and depth (`None`: unknown, no note).
    pub hypocentre: Option<Hypocenter>,
}

impl SourcePlace {
    /// Nowhere known: no region or depth notes.
    pub const UNKNOWN: Self = Self {
        in_taiwan: true,
        hypocentre: None,
    };

    /// Mj's notes for this place: out of region outside Japan, too deep
    /// below [`MJ_MAX_DEPTH_KM`]. Unknown or non-finite coordinates give no
    /// note.
    pub fn mj_notes(&self) -> (bool, bool) {
        self.hypocentre.map_or((false, false), |h| {
            let known = h.lat.is_finite() && h.lon.is_finite();
            (
                known && !in_mj_region(h.lat, h.lon),
                h.depth_km > MJ_MAX_DEPTH_KM,
            )
        })
    }
}

/// The rules that need only the value and the place, under `cfg` (its ML
/// scales and Mw correction): ML / ML* at or above [`ML_LOWER_BOUND`], and
/// out of region on a Taiwan scale outside Taiwan (`place.in_taiwan`); Mpd
/// at or above [`MPD_LOWER_BOUND`]; Mw at or above [`mw_lower_bound_value`];
/// Mw* out of region outside Taiwan;
/// Mj at or above [`MJ_LOWER_BOUND`], with [`SourcePlace::mj_notes`]; the
/// teleseismic scales by [`TeleScale::bound_reason`]. Other types,
/// non-finite values and unconfigured magnitudes get no flags.
pub fn qualify_value(
    mag_type: MagType,
    value: f64,
    cfg: &MagnitudeConfig,
    place: &SourcePlace,
) -> MagnitudeQualifier {
    if !value.is_finite() {
        return MagnitudeQualifier::new(mag_type, None, false);
    }
    let in_region = place.in_taiwan;
    let at_least = |limit: f64, reason: BoundReason| (value >= limit).then_some(reason);
    if let Some(scale) = TeleScale::ALL
        .into_iter()
        .find(|s| s.mag_type() == mag_type)
    {
        let reason = cfg.tele(scale).and_then(|_| scale.bound_reason(value));
        return MagnitudeQualifier::new(mag_type, reason, false);
    }
    if mag_type == MagType::Mj {
        if cfg.mj.is_none() {
            return MagnitudeQualifier::new(mag_type, None, false);
        }
        let (out_of_region, deep_source) = place.mj_notes();
        return MagnitudeQualifier {
            deep_source,
            ..MagnitudeQualifier::new(
                mag_type,
                at_least(MJ_LOWER_BOUND, BoundReason::MjSaturation),
                out_of_region,
            )
        };
    }
    let (reason, out_of_region) = match mag_type {
        MagType::ML | MagType::MlStar => {
            let scale = cfg.ml.as_ref().and_then(|c| {
                if mag_type == MagType::ML {
                    Some(c.scale)
                } else {
                    c.star_scale
                }
            });
            (
                at_least(ML_LOWER_BOUND, BoundReason::MlSaturation),
                !in_region && scale.is_some_and(|s| s.is_taiwan()),
            )
        }
        MagType::Mpd => (at_least(MPD_LOWER_BOUND, BoundReason::PdSaturation), false),
        MagType::Mw => {
            let mw = cfg.mw.clone().unwrap_or_default();
            (
                at_least(mw_lower_bound_value(&mw), BoundReason::SpectralSaturation),
                false,
            )
        }
        MagType::MwStar => (None, !in_region),
        _ => (None, false),
    };
    MagnitudeQualifier::new(mag_type, reason, out_of_region)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scale::MlScale;

    fn taiwan(inside: bool) -> SourcePlace {
        SourcePlace {
            in_taiwan: inside,
            hypocentre: None,
        }
    }

    #[test]
    fn value_rules() {
        let cfg = MagnitudeConfig::default();
        let q = |t: MagType, v: f64, inside: bool| qualify_value(t, v, &cfg, &taiwan(inside));
        assert!(!q(MagType::ML, 6.49, true).is_flagged());
        let ml = q(MagType::ML, 6.5, true);
        assert!(ml.lower_bound && !ml.out_of_region);
        assert_eq!(ml.bound_reason, Some(BoundReason::MlSaturation));
        assert_eq!(ml.mag_type, "ML");
        let star = q(MagType::MlStar, 3.0, false);
        assert!(!star.lower_bound && star.out_of_region);
        assert_eq!(star.mag_type, "ML*");
        assert!(q(MagType::Mpd, 6.0, true).lower_bound);
        assert!(!q(MagType::Mpd, 5.99, true).lower_bound);
        assert!(!q(MagType::Mpd, 7.0, false).out_of_region);
        // Spectral 6.0 → 6.0 + 0.278 × 1.1 after the large-event correction.
        let edge = 6.0 + 0.278 * (6.0 - 4.9);
        assert!((mw_lower_bound_value(&MwConfig::default()) - edge).abs() < 1e-12);
        assert!(!q(MagType::Mw, edge - 1e-9, true).lower_bound);
        let mw = q(MagType::Mw, 6.58, true);
        assert_eq!(mw.bound_reason, Some(BoundReason::SpectralSaturation));
        let cmt = q(MagType::MwStar, 7.5, false);
        assert!(cmt.out_of_region && !cmt.lower_bound && cmt.mag_type == "Mw*");
        assert!(!q(MagType::MwStar, 7.5, true).is_flagged());
        assert!(!q(MagType::Md, 6.0, false).is_flagged());
        assert!(!q(MagType::ML, f64::NAN, false).is_flagged());
    }

    /// The region note follows the configured scale: none for global ML
    /// scales, none when ML is not configured.
    #[test]
    fn region_follows_the_scale() {
        let mut cfg = MagnitudeConfig::default();
        if let Some(ml) = cfg.ml.as_mut() {
            ml.scale = MlScale::HuttonBoore1987;
            ml.star_scale = None;
        }
        let outside = taiwan(false);
        assert!(!qualify_value(MagType::ML, 4.0, &cfg, &outside).out_of_region);
        assert!(!qualify_value(MagType::MlStar, 4.0, &cfg, &outside).out_of_region);
        cfg.ml = None;
        assert!(!qualify_value(MagType::ML, 4.0, &cfg, &outside).out_of_region);
    }

    /// Mj: a lower bound from 8.0; out of region outside Japan, too deep
    /// below 60 km, nothing when the place is unknown or Mj is off.
    #[test]
    fn mj_rules() {
        let mut cfg = MagnitudeConfig::default();
        let at = |lat: f64, lon: f64, depth_km: f64| SourcePlace {
            in_taiwan: false,
            hypocentre: Some(Hypocenter {
                time: 0.0,
                lat,
                lon,
                depth_km,
            }),
        };
        let hokkaido = at(44.03, 147.61, 40.0);
        let q = qualify_value(MagType::Mj, 7.2, &cfg, &hokkaido);
        assert!(!q.is_flagged(), "{q:?}");
        let q = qualify_value(MagType::Mj, 8.0, &cfg, &hokkaido);
        assert_eq!(q.bound_reason, Some(BoundReason::MjSaturation));
        assert!(q.lower_bound && !q.out_of_region && !q.deep_source);
        assert!(!qualify_value(MagType::Mj, 7.99, &cfg, &hokkaido).lower_bound);
        let deep = qualify_value(MagType::Mj, 7.2, &cfg, &at(44.03, 147.61, 79.7));
        assert!(deep.deep_source && !deep.lower_bound && !deep.out_of_region);
        assert!(!qualify_value(MagType::Mj, 7.2, &cfg, &at(44.0, 147.6, 60.0)).deep_source);
        let taiwan_event = qualify_value(MagType::Mj, 5.0, &cfg, &at(23.5, 121.0, 10.0));
        assert!(taiwan_event.out_of_region && !taiwan_event.deep_source);
        let nan = qualify_value(MagType::Mj, 5.0, &cfg, &at(f64::NAN, 121.0, f64::NAN));
        assert!(!nan.is_flagged());
        assert!(!qualify_value(MagType::Mj, 5.0, &cfg, &SourcePlace::UNKNOWN).is_flagged());
        // The Taiwan flag does not touch Mj, nor Mj's place the others.
        assert!(!qualify_value(MagType::ML, 4.0, &cfg, &hokkaido).deep_source);
        cfg.mj = None;
        assert!(!qualify_value(MagType::Mj, 8.5, &cfg, &hokkaido).is_flagged());
    }

    /// mb from 6.0, Mwp from 7.5, the others from 8.0; global scales, no
    /// region note;
    /// nothing when the scale is off.
    #[test]
    fn teleseismic_rules() {
        let mut cfg = MagnitudeConfig::default();
        let place = taiwan(false);
        let q = |t: MagType, v: f64, cfg: &MagnitudeConfig| qualify_value(t, v, cfg, &place);
        assert!(!q(MagType::Mb, 5.99, &cfg).is_flagged());
        let mb = q(MagType::Mb, 6.0, &cfg);
        assert_eq!(mb.bound_reason, Some(BoundReason::MbSaturation));
        assert!(mb.lower_bound && !mb.out_of_region && mb.mag_type == "mb");
        assert!(!q(MagType::MbBb, 7.99, &cfg).lower_bound);
        assert_eq!(
            q(MagType::MbBb, 8.0, &cfg).bound_reason,
            Some(BoundReason::MbBbSaturation)
        );
        assert_eq!(
            q(MagType::Ms20, 8.2, &cfg).bound_reason,
            Some(BoundReason::Ms20Saturation)
        );
        assert_eq!(
            q(MagType::MsBb, 8.0, &cfg).bound_reason,
            Some(BoundReason::MsBbSaturation)
        );
        assert!(!q(MagType::MsBb, 7.9, &cfg).is_flagged());
        assert!(!q(MagType::Mwp, 7.49, &cfg).is_flagged());
        let mwp = q(MagType::Mwp, 7.5, &cfg);
        assert_eq!(mwp.bound_reason, Some(BoundReason::MwpSaturation));
        assert!(mwp.lower_bound && !mwp.out_of_region && mwp.mag_type == "Mwp");
        cfg.mb = None;
        assert!(!q(MagType::Mb, 6.5, &cfg).is_flagged());
    }

    #[test]
    fn merge_and_codes() {
        let mut a = MagnitudeQualifier::new(MagType::Mw, None, false);
        let b = MagnitudeQualifier::new(MagType::Mw, Some(BoundReason::CornerBelowBand), false);
        a.merge(&b);
        assert!(a.lower_bound);
        assert_eq!(a.bound_reason, Some(BoundReason::CornerBelowBand));
        let mut c =
            MagnitudeQualifier::new(MagType::Mw, Some(BoundReason::SpectralSaturation), false);
        c.merge(&b);
        assert_eq!(c.bound_reason, Some(BoundReason::SpectralSaturation));
        // Warnings: flagged and inaccurate; a kind already held stays as it is.
        let mut d = MagnitudeQualifier::new(MagType::Mw, None, false);
        assert!(!d.is_flagged() && !d.is_inaccurate());
        d.warnings = vec![WarningReason::FewStations { n: 2 }];
        assert!(d.is_flagged() && d.is_inaccurate() && !d.lower_bound);
        let other = MagnitudeQualifier {
            warnings: vec![
                WarningReason::FewStations { n: 1 },
                WarningReason::Scatter { sigma: 0.4, n: 3 },
            ],
            ..MagnitudeQualifier::new(MagType::Mw, None, false)
        };
        d.merge(&other);
        assert_eq!(
            d.warnings,
            [
                WarningReason::FewStations { n: 2 },
                WarningReason::Scatter { sigma: 0.4, n: 3 }
            ]
        );
        for (r, code) in [
            (BoundReason::SpectralSaturation, "spectral_saturation"),
            (BoundReason::CornerBelowBand, "corner_below_band"),
            (
                BoundReason::StressDropImplausible,
                "stress_drop_implausible",
            ),
            (BoundReason::PlateauBelowBand, "plateau_below_band"),
            (BoundReason::PdSaturation, "pd_saturation"),
            (BoundReason::MlSaturation, "ml_saturation"),
            (BoundReason::MjSaturation, "mj_saturation"),
            (BoundReason::MbSaturation, "mb_saturation"),
            (BoundReason::MbBbSaturation, "mb_bb_saturation"),
            (BoundReason::Ms20Saturation, "ms_20_saturation"),
            (BoundReason::MsBbSaturation, "ms_bb_saturation"),
            (BoundReason::MwpSaturation, "mwp_saturation"),
        ] {
            assert_eq!(r.code(), code);
            assert_eq!(serde_json::to_value(r).unwrap(), code);
        }
        let json = serde_json::to_value(&c).unwrap();
        // `deep_source` is written only when set.
        assert!(json.get("deep_source").is_none());
        assert_eq!(json["bound_reason"], "spectral_saturation");
        assert_eq!(json["lower_bound"], true);
        let back: MagnitudeQualifier = serde_json::from_value(json).unwrap();
        assert_eq!(back, c);
        let bare: MagnitudeQualifier = serde_json::from_str(r#"{"mag_type":"ML"}"#).unwrap();
        assert!(!bare.is_flagged());
        // `deep_source` merges like the others.
        let mut mj = MagnitudeQualifier::new(MagType::Mj, None, false);
        mj.merge(&MagnitudeQualifier {
            deep_source: true,
            ..MagnitudeQualifier::new(MagType::Mj, None, false)
        });
        assert!(mj.deep_source && mj.is_flagged());
        assert_eq!(serde_json::to_value(&mj).unwrap()["deep_source"], true);
    }
}
