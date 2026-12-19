//! Located events: hypocentres, origins with HYPO71 quality fields, magnitudes.

use crate::{Epoch, Nslc, Phase, Pick, StationId};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hypocenter {
    pub time: Epoch,
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub lat: f64,
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub lon: f64,
    /// km below sea level.
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub depth_km: f64,
}

/// One pick as used by a location: parallel to the picks passed to the locator.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Arrival {
    /// Index into [`Event::picks`] (or the slice given to the locator).
    pub pick_index: usize,
    pub nslc: Nslc,
    pub phase: Option<Phase>,
    /// Epicentral distance, km.
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub distance_km: f64,
    /// Station azimuth from the epicentre, degrees clockwise from north.
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub azimuth: f64,
    /// Take-off angle at the source, degrees from down (NaN if unknown).
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub takeoff: f64,
    /// Computed travel time, s (NaN if the model has none).
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub travel_time: f64,
    /// Observed − computed, s (NaN if not computed).
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub residual: f64,
    /// Final weight used in the inversion (0 = not used).
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub weight: f64,
    pub used: bool,
}

/// A hypocentre solution with HYPO71's summary of its quality.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Origin {
    pub hypo: Hypocenter,
    /// Weighted RMS residual, s.
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub rms: f64,
    /// Horizontal and vertical standard errors, km (NaN if undetermined).
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub erh_km: f64,
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub erz_km: f64,
    /// Largest azimuthal gap between stations with used arrivals, degrees.
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub gap_deg: f64,
    /// Distance to the nearest station with a used arrival, km.
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub dmin_km: f64,
    /// HYPO71 overall quality `A`–`D`, and its fit (QS) and geometry (QD) parts.
    pub quality: char,
    pub quality_fit: char,
    pub quality_geometry: char,
    pub n_stations: usize,
    pub n_p: usize,
    pub n_s: usize,
    pub iterations: usize,
    pub converged: bool,
    pub depth_fixed: bool,
    pub arrivals: Vec<Arrival>,
    /// The velocity model's name and the method, for the record.
    pub velocity_model: String,
    pub method: String,
}

impl Origin {
    pub fn n_phases(&self) -> usize {
        self.n_p + self.n_s
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MagType {
    /// Local magnitude (Wood-Anderson), e.g. Shin (1993) for Taiwan.
    ML,
    /// Revised local magnitude (Guan, Kuo-Chen & Sun 2020, gdms-eq's ML*).
    #[serde(rename = "ML*")]
    MlStar,
    /// Duration magnitude.
    Md,
    /// Moment magnitude from S-wave displacement spectra (Brune ω²).
    Mw,
    /// Centroid moment tensor (CMT) moment magnitude (gdms-eq's Mw*).
    #[serde(rename = "Mw*")]
    MwStar,
    /// Peak-displacement magnitude from the P wave.
    Mpd,
    /// JMA displacement magnitude (Tsuboi 1954): the horizontal peak of a
    /// 5 s displacement seismograph and the epicentral distance.
    Mj,
    /// IASPEI (2013) short-period body-wave magnitude: the P-wave train on a
    /// simulated WWSSN short-period seismograph, 20°–100°.
    #[serde(rename = "mb")]
    Mb,
    /// IASPEI (2013) broadband body-wave magnitude: the P-wave train's peak
    /// ground velocity, 20°–100°.
    #[serde(rename = "mB_BB")]
    MbBb,
    /// IASPEI (2013) surface-wave magnitude at periods near 20 s, on a
    /// simulated WWSSN long-period seismograph, 20°–160°.
    #[serde(rename = "Ms_20")]
    Ms20,
    /// IASPEI (2013) broadband surface-wave magnitude: the Rayleigh waves'
    /// peak ground velocity at 3–60 s, 2°–160°.
    #[serde(rename = "Ms_BB")]
    MsBb,
    /// P-wave moment magnitude (Tsuboi et al. 1995): the peak of the
    /// integrated vertical P displacement on broadband records, 5°–105°.
    /// Never the headline magnitude.
    Mwp,
    /// Duration–amplitude moment magnitude (Lomax & Michelini 2009): the
    /// area of the absolute vertical P displacement over the rupture's
    /// duration, 5°–90°. Never the headline magnitude.
    Mwpd,
}

impl MagType {
    /// The IASPEI (2013) teleseismic scales, in their default order of
    /// preference ([`teleseismic_preference`]).
    pub const TELESEISMIC: [MagType; 4] =
        [MagType::Mb, MagType::MbBb, MagType::MsBb, MagType::Ms20];

    /// One of the IASPEI teleseismic scales (mb, mB_BB, Ms_20, Ms_BB).
    pub fn is_teleseismic(self) -> bool {
        Self::TELESEISMIC.contains(&self)
    }
}

/// From this broadband magnitude up (mB_BB or Ms_BB), the broadband scales
/// lead the teleseismic ones: mb saturates near 6.
pub const TELESEISMIC_BROADBAND_FROM: f64 = 6.0;

/// The deepest focus, km, the surface-wave magnitudes (Ms_20, Ms_BB) are
/// measured for: deeper sources excite surface waves less efficiently
/// (IASPEI 2013: "some agencies compute Ms only for shallow-focus
/// earthquakes … shallower than 50 or 60 km").
pub const SURFACE_WAVE_MAX_DEPTH_KM: f64 = 60.0;

/// The IASPEI teleseismic scales in the order a headline prefers them, given
/// each one's value (`value(t)`, `None` or non-finite when not determined)
/// and the focal depth (`NaN`: unknown, taken as shallow): when the larger
/// of mB_BB and Ms_BB is at least [`TELESEISMIC_BROADBAND_FROM`], Ms_BB
/// first if the focus is at most [`SURFACE_WAVE_MAX_DEPTH_KM`] deep and it
/// was determined, else mB_BB; then, and otherwise, mb, mB_BB, Ms_BB,
/// Ms_20.
pub fn teleseismic_preference(
    value: impl Fn(MagType) -> Option<f64>,
    depth_km: f64,
) -> Vec<MagType> {
    let known = |t: MagType| value(t).filter(|v| v.is_finite());
    let large = [MagType::MbBb, MagType::MsBb]
        .into_iter()
        .filter_map(known)
        .any(|v| v >= TELESEISMIC_BROADBAND_FROM);
    let mut order = MagType::TELESEISMIC.to_vec();
    if large {
        let shallow = depth_km.is_nan() || depth_km <= SURFACE_WAVE_MAX_DEPTH_KM;
        let first = if shallow && known(MagType::MsBb).is_some() {
            MagType::MsBb
        } else {
            MagType::MbBb
        };
        order.retain(|t| *t != first);
        order.insert(0, first);
    }
    order
}

impl fmt::Display for MagType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            MagType::ML => "ML",
            MagType::MlStar => "ML*",
            MagType::Md => "Md",
            MagType::Mw => "Mw",
            MagType::MwStar => "Mw*",
            MagType::Mpd => "Mpd",
            MagType::Mj => "Mj",
            MagType::Mb => "mb",
            MagType::MbBb => "mB_BB",
            MagType::Ms20 => "Ms_20",
            MagType::MsBb => "Ms_BB",
            MagType::Mwp => "Mwp",
            MagType::Mwpd => "Mwpd",
        };
        f.write_str(s)
    }
}

/// One nodal plane of a double-couple focal mechanism (Aki & Richards convention, degrees).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FocalPlane {
    pub strike: f64,
    pub dip: f64,
    pub rake: f64,
}

/// One station's observed vs synthetic CMT waveforms (component order `[N, E, Z]`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CmtWaveformFit {
    pub station: StationId,
    #[serde(default)]
    pub loc: String,
    pub dist_km: f64,
    pub az_deg: f64,
    pub shift_s: f64,
    pub window_from_s: f64,
    pub window_len_s: f64,
    /// Per-component correlation coefficient (`[N, E, Z]`).
    pub cc: [Option<f64>; 3],
    /// Downsampled observed displacement traces (`[N, E, Z]`).
    pub obs: [Option<Vec<f32>>; 3],
    /// Downsampled synthetic displacement traces (`[N, E, Z]`).
    pub syn: [Option<Vec<f32>>; 3],
}

/// Centroid moment tensor solution (gdms-eq `cmt.Result`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CmtSolution {
    pub lat: f64,
    pub lon: f64,
    pub depth_km: f64,
    /// Centroid time shift after origin time, seconds.
    pub shift_s: f64,
    /// Deviatoric moment tensor in North–East–Down (N·m): `[Mnn, Mee, Mdd, Mne, Mnd, Med]`.
    pub mt: [f64; 6],
    /// Scalar seismic moment in N·m.
    pub m0: f64,
    /// Moment magnitude `Mw*`.
    pub mw: f64,
    /// Double-couple fraction (0..=1).
    pub dc: f64,
    pub plane1: FocalPlane,
    pub plane2: FocalPlane,
    /// Unweighted waveform variance reduction (0..=1).
    pub vr: f64,
    pub n_sta: usize,
    pub n_comp: usize,
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub gap_deg: f64,
    pub band_lo: f64,
    pub band_hi: f64,
    /// AQUA-style quality grade `A`–`D`.
    pub quality: char,
    /// Per-station observed vs synthetic waveform fits (nearest first).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fits: Vec<CmtWaveformFit>,
}

/// One station's (or channel's) magnitude reading.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StationMagnitude {
    pub station: StationId,
    /// The channel(s) measured, e.g. `HHN` or `HH?`.
    pub channel: String,
    pub mag_type: MagType,
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub value: f64,
    /// The measured amplitude in the magnitude's own units (e.g. mm for ML).
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub amplitude: f64,
    pub period: Option<f64>,
    /// Hypocentral or epicentral distance as the formula uses, km.
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub distance_km: f64,
    pub used: bool,
}

/// A network magnitude.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Magnitude {
    pub mag_type: MagType,
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub value: f64,
    /// Standard deviation of the station magnitudes used.
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub uncertainty: f64,
    pub station_magnitudes: Vec<StationMagnitude>,
}

impl Magnitude {
    pub fn n_used(&self) -> usize {
        self.station_magnitudes.iter().filter(|m| m.used).count()
    }
}

/// An event: picks, an optional origin, magnitudes, and optional CMT solution.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub id: String,
    pub picks: Vec<Pick>,
    pub origin: Option<Origin>,
    pub magnitudes: Vec<Magnitude>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmt: Option<CmtSolution>,
    pub comment: String,
    /// Why the automatic association took it for an earthquake
    /// (`docs/ASSOCIATION.md`); `None` for manual and older events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detection: Option<Detection>,
}

/// A counting station that did not pick the P, and how likely it was to.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SilentStation {
    /// `NET.STA`.
    pub station: String,
    /// The probability that it would have picked the P (`Pdet`).
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub pdet: f64,
}

/// The likelihood-ratio verdict of an automatic association
/// (`docs/ASSOCIATION.md`): its log-likelihood ratio, the magnitude it
/// assumed, and the stations that should have picked the P and did not.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Detection {
    /// Log-likelihood ratio (natural log, Occam factor included).
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub llr: f64,
    /// The magnitude estimate `M` (median station Mpd of the P picks with
    /// a Pd), when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnitude: Option<f64>,
    /// Silent counting stations, largest `Pdet` first (at most
    /// [`Detection::MAX_SILENT`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub silent: Vec<SilentStation>,
    /// A plane wave fitted to the first P of each station, when at least
    /// four stations have one (the automatic monitor's teleseismic flag).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plane_wave: Option<PlaneWave>,
}

/// A plane wave least-squares fitted to an event's first P arrivals
/// (`t = t0 + s·x`, stations projected on a local plane). A P that crosses
/// the network as a nearly flat front (apparent velocity above any crustal
/// or upper-mantle P, and fitting about as well as the location) is what a
/// distant earthquake's P looks like, so such an event is
/// [`PlaneWave::suspect`]: flagged, never removed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaneWave {
    /// Apparent velocity across the network, km/s (`1/|s|`; ∞ for a front
    /// arriving everywhere at once).
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub apparent_velocity_km_s: f64,
    /// Direction the wave comes from, degrees clockwise from north.
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub back_azimuth_deg: f64,
    /// RMS of the plane's residuals, s.
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub rms_s: f64,
    /// Stations fitted (one first P each).
    pub n_stations: usize,
    /// The front looks teleseismic: fast and fitting about as well as the
    /// location did.
    pub suspect: bool,
}

impl Detection {
    /// How many silent stations are kept.
    pub const MAX_SILENT: usize = 5;
}

impl Event {
    /// The preferred magnitude: Mw, Mw*, ML, ML*, Md, Mpd, Mj, then the
    /// teleseismic scales in [`teleseismic_preference`]'s order for this
    /// event's values and focal depth.
    pub fn preferred_magnitude(&self) -> Option<&Magnitude> {
        let find = |t: MagType| self.magnitudes.iter().find(|m| m.mag_type == t);
        let depth = self.origin.as_ref().map_or(f64::NAN, |o| o.hypo.depth_km);
        let tele = teleseismic_preference(|t| find(t).map(|m| m.value), depth);
        [
            MagType::Mw,
            MagType::MwStar,
            MagType::ML,
            MagType::MlStar,
            MagType::Md,
            MagType::Mpd,
            MagType::Mj,
        ]
        .into_iter()
        .chain(tele)
        .find_map(find)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mag(t: MagType, v: f64) -> Magnitude {
        Magnitude {
            mag_type: t,
            value: v,
            uncertainty: 0.0,
            station_magnitudes: vec![],
        }
    }

    #[test]
    fn undetermined_fields_survive_json_round_trip() {
        let e = Event {
            origin: Some(Origin {
                erh_km: f64::NAN,
                erz_km: f64::NAN,
                rms: 0.12,
                arrivals: vec![Arrival {
                    takeoff: f64::NAN,
                    travel_time: f64::NAN,
                    residual: f64::NAN,
                    distance_km: 12.5,
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let json = serde_json::to_string(&e).unwrap();
        let back: Event = serde_json::from_str(&json).unwrap();
        let (o, b) = (e.origin.unwrap(), back.origin.unwrap());
        assert!(b.erh_km.is_nan() && b.erz_km.is_nan());
        assert_eq!(b.rms, o.rms);
        let a = &b.arrivals[0];
        assert!(a.takeoff.is_nan() && a.travel_time.is_nan() && a.residual.is_nan());
        assert_eq!(a.distance_km, 12.5);
        // A field missing from an older file reads as NaN, not an error.
        let old: Arrival = serde_json::from_str(r#"{"pick_index":0,"nslc":{"net":"","sta":"","loc":"","cha":""},"phase":null,"used":false}"#).unwrap();
        assert!(old.residual.is_nan());
    }

    #[test]
    fn preferred_magnitude_order() {
        let mut e = Event::default();
        assert!(e.preferred_magnitude().is_none());
        e.magnitudes = vec![mag(MagType::Mj, 5.1)];
        assert_eq!(e.preferred_magnitude().unwrap().mag_type, MagType::Mj);
        e.magnitudes = vec![
            mag(MagType::Mj, 5.1),
            mag(MagType::Mpd, 4.0),
            mag(MagType::ML, 5.0),
        ];
        assert_eq!(e.preferred_magnitude().unwrap().mag_type, MagType::ML);
        e.magnitudes.push(mag(MagType::Mw, 5.2));
        assert_eq!(e.preferred_magnitude().unwrap().value, 5.2);
    }

    #[test]
    fn counts() {
        let o = Origin {
            n_p: 5,
            n_s: 3,
            ..Default::default()
        };
        assert_eq!(o.n_phases(), 8);
        let sm = |used| StationMagnitude {
            station: StationId::new("TW", "A"),
            channel: "HHN".into(),
            mag_type: MagType::ML,
            value: 3.0,
            amplitude: 1.0,
            period: None,
            distance_km: 10.0,
            used,
        };
        let m = Magnitude {
            mag_type: MagType::ML,
            value: 3.0,
            uncertainty: 0.1,
            station_magnitudes: vec![sm(true), sm(false), sm(true)],
        };
        assert_eq!(m.n_used(), 2);
        assert_eq!(MagType::Mpd.to_string(), "Mpd");
        assert_eq!(MagType::Mj.to_string(), "Mj");
        assert_eq!(serde_json::to_string(&MagType::Mj).unwrap(), r#""Mj""#);
    }

    /// The IASPEI names, in Display and serde alike.
    #[test]
    fn teleseismic_names() {
        for (t, name) in [
            (MagType::Mb, "mb"),
            (MagType::MbBb, "mB_BB"),
            (MagType::Ms20, "Ms_20"),
            (MagType::MsBb, "Ms_BB"),
        ] {
            assert_eq!(t.to_string(), name);
            assert_eq!(serde_json::to_string(&t).unwrap(), format!("\"{name}\""));
            assert_eq!(
                serde_json::from_str::<MagType>(&format!("\"{name}\"")).unwrap(),
                t
            );
            assert!(t.is_teleseismic());
        }
        assert!(!MagType::Mj.is_teleseismic() && !MagType::ML.is_teleseismic());
    }

    /// Mwp and Mwpd keep their names and stay out of the teleseismic
    /// headline order, so they are listed but never chosen while another
    /// magnitude exists.
    #[test]
    fn mwp_is_listed_not_headlined() {
        for (t, name) in [(MagType::Mwp, "Mwp"), (MagType::Mwpd, "Mwpd")] {
            assert_eq!(t.to_string(), name);
            assert_eq!(serde_json::to_string(&t).unwrap(), format!("\"{name}\""));
            assert_eq!(
                serde_json::from_str::<MagType>(&format!("\"{name}\"")).unwrap(),
                t
            );
            assert!(!t.is_teleseismic());
        }
        let e = Event {
            magnitudes: vec![
                mag(MagType::Mwpd, 7.4),
                mag(MagType::Mwp, 7.0),
                mag(MagType::Mb, 6.1),
            ],
            ..Default::default()
        };
        assert_eq!(e.preferred_magnitude().unwrap().mag_type, MagType::Mb);
    }

    /// Below 6 the default order; from 6 (mB_BB or Ms_BB) Ms_BB first for a
    /// shallow focus, mB_BB for a deep one or when Ms_BB is missing.
    #[test]
    fn teleseismic_order() {
        use MagType::{Mb, MbBb, Ms20, MsBb};
        let of = |vals: &[(MagType, f64)], depth: f64| {
            let vals = vals.to_vec();
            teleseismic_preference(
                move |t| vals.iter().find(|(k, _)| *k == t).map(|(_, v)| *v),
                depth,
            )
        };
        assert_eq!(of(&[], 10.0), [Mb, MbBb, MsBb, Ms20]);
        assert_eq!(of(&[(Mb, 5.5), (MbBb, 5.9)], 10.0), [Mb, MbBb, MsBb, Ms20]);
        assert_eq!(
            of(&[(Mb, 6.0), (MbBb, 6.4), (MsBb, 6.6)], 33.0),
            [MsBb, Mb, MbBb, Ms20]
        );
        assert_eq!(
            of(&[(Mb, 6.0), (MbBb, 6.4), (MsBb, 6.6)], 80.0),
            [MbBb, Mb, MsBb, Ms20]
        );
        assert_eq!(of(&[(MbBb, 6.4)], 10.0), [MbBb, Mb, MsBb, Ms20]);
        assert_eq!(of(&[(MsBb, 6.1)], f64::NAN), [MsBb, Mb, MbBb, Ms20]);
        assert_eq!(of(&[(MbBb, f64::NAN)], 10.0), [Mb, MbBb, MsBb, Ms20]);
    }

    #[test]
    fn preferred_magnitude_falls_back_to_teleseismic_scales() {
        let mut e = Event {
            origin: Some(Origin {
                hypo: Hypocenter {
                    depth_km: 20.0,
                    ..Default::default()
                },
                ..Default::default()
            }),
            ..Default::default()
        };
        e.magnitudes = vec![mag(MagType::Ms20, 5.0), mag(MagType::Mb, 5.2)];
        assert_eq!(e.preferred_magnitude().unwrap().mag_type, MagType::Mb);
        e.magnitudes = vec![
            mag(MagType::Mb, 6.1),
            mag(MagType::MbBb, 6.9),
            mag(MagType::MsBb, 7.2),
        ];
        assert_eq!(e.preferred_magnitude().unwrap().mag_type, MagType::MsBb);
        e.magnitudes.push(mag(MagType::Mj, 7.0));
        assert_eq!(e.preferred_magnitude().unwrap().mag_type, MagType::Mj);
    }
}
