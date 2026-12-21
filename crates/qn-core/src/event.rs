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

/// Where an [`Origin`]'s depth comes from.
///
/// [`Origin::depth_fixed`] says whether the depth took part in the
/// inversion; this says what decided it. Every source but [`Free`] and
/// [`DepthPhases`] is a held depth.
///
/// [`Free`]: DepthSource::Free
/// [`DepthPhases`]: DepthSource::DepthPhases
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DepthSource {
    /// Solved from the arrival times with the epicentre and origin time.
    #[default]
    Free,
    /// Constrained by teleseismic depth phases (pP, sP).
    DepthPhases,
    /// Held at the median depth of past earthquakes around the epicentre
    /// (the ISC default-depth method), because the stations cannot resolve
    /// it.
    SeismicityPrior,
    /// Held at the conventional default depth (33 km), because the stations
    /// cannot resolve it and past seismicity gives no depth there.
    Conventional,
    /// Held where the user (or the caller of the locator) fixed it.
    User,
}

impl DepthSource {
    /// Whether a depth from this source is held rather than solved for
    /// ([`Origin::depth_fixed`]).
    pub fn is_held(self) -> bool {
        matches!(
            self,
            Self::SeismicityPrior | Self::Conventional | Self::User
        )
    }

    /// The serde name (`free`, `depth_phases`, `seismicity_prior`,
    /// `conventional`, `user`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Free => "free",
            Self::DepthPhases => "depth_phases",
            Self::SeismicityPrior => "seismicity_prior",
            Self::Conventional => "conventional",
            Self::User => "user",
        }
    }

    /// The source named `name` ([`as_str`](Self::as_str)), if any.
    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::Free,
            Self::DepthPhases,
            Self::SeismicityPrior,
            Self::Conventional,
            Self::User,
        ]
        .into_iter()
        .find(|s| s.as_str() == name)
    }
}

impl fmt::Display for DepthSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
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
    /// The depth did not take part in the inversion (held at a value).
    pub depth_fixed: bool,
    /// What decided the depth ([`DepthSource`]); held sources go with
    /// `depth_fixed`.
    #[serde(default)]
    pub depth_source: DepthSource,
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
    /// The headline from [`MWP_HEADLINE_FROM`] when there is no ML, ML*, Mw
    /// or Mw* ([`headline_magnitude`]).
    Mwp,
    /// Duration–amplitude moment magnitude (Lomax & Michelini 2009): the
    /// area of the absolute vertical P displacement over the rupture's
    /// duration, 5°–90°. The headline instead of Mwp when both reach
    /// [`MWPD_HEADLINE_FROM`] ([`headline_magnitude`]).
    Mwpd,
    /// W-phase moment magnitude (Kanamori & Rivera 2008): the moment of a
    /// deviatoric moment tensor inverted from the W phase (P to
    /// P + 15 s/° × Δ) of broadband records 5°–90° away. The headline from
    /// [`MWW_HEADLINE_FROM`] when there is no ML, ML*, Mw or Mw*, before
    /// Mwp and Mwpd ([`headline_magnitude`]).
    Mww,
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

/// Mwp and Mwpd count for the headline from this many stations (Early-est
/// Users Guide, Table 2: the network value's minimum).
pub const MOMENT_HEADLINE_MIN_STATIONS: usize = 4;

/// From this Mwp up, the teleseismic moment magnitude heads Md, Mpd, Mj
/// and the teleseismic scales (after ML, ML*, Mw and Mw*): about where ML
/// (6.5) and Mpd (6.0) saturate.
pub const MWP_HEADLINE_FROM: f64 = 6.5;

/// When Mwp and Mwpd both reach this, Mwpd is the headline instead of Mwp
/// (Bernardi et al. 2015, NHESS 15; Early-est prefers Mwpd from 7.2).
pub const MWPD_HEADLINE_FROM: f64 = 7.2;

/// Mww counts for the headline from this many stations (the inversion's
/// own minimum).
pub const MWW_HEADLINE_MIN_STATIONS: usize = 5;

/// From this Mww up, the W-phase moment magnitude heads Mwp, Mwpd and the
/// rest (after ML, ML*, Mw and Mw*): the W phase resolves the moment of
/// large earthquakes without saturating (USGS reports Mww from about 6).
pub const MWW_HEADLINE_FROM: f64 = 6.0;

/// What the headline rule needs to know of a magnitude besides its type and
/// value: whether it is only a lower bound (the method saturates), whether
/// it was measured outside its calibration region, and whether it may be
/// inaccurate (a warning: its stations scatter, disagree with the other
/// scales or sit too close to the rupture).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeadlineFlags {
    pub lower_bound: bool,
    pub out_of_region: bool,
    pub inaccurate: bool,
}

/// The teleseismic moment magnitude a headline takes, if any: Mwp from at
/// least [`MOMENT_HEADLINE_MIN_STATIONS`] stations and at least
/// [`MWP_HEADLINE_FROM`]; Mwpd instead when it too has the stations and
/// both reach [`MWPD_HEADLINE_FROM`]. `find` gives a type's finite
/// magnitude.
fn moment_headline<'a>(find: impl Fn(MagType) -> Option<&'a Magnitude>) -> Option<&'a Magnitude> {
    let counted = |t: MagType| find(t).filter(|m| m.n_used() >= MOMENT_HEADLINE_MIN_STATIONS);
    let mwp = counted(MagType::Mwp).filter(|m| m.value >= MWP_HEADLINE_FROM)?;
    let mwpd = counted(MagType::Mwpd)
        .filter(|d| mwp.value >= MWPD_HEADLINE_FROM && d.value >= MWPD_HEADLINE_FROM);
    Some(mwpd.unwrap_or(mwp))
}

/// The W-phase moment magnitude a headline takes, if any: Mww from at
/// least [`MWW_HEADLINE_MIN_STATIONS`] stations and at least
/// [`MWW_HEADLINE_FROM`]. `find` gives a type's finite magnitude.
fn wphase_headline<'a>(find: impl Fn(MagType) -> Option<&'a Magnitude>) -> Option<&'a Magnitude> {
    find(MagType::Mww)
        .filter(|m| m.n_used() >= MWW_HEADLINE_MIN_STATIONS && m.value >= MWW_HEADLINE_FROM)
}

/// The headline (preferred) magnitude of `magnitudes` for a focus
/// `depth_km` deep (`NaN`: unknown), finite values only, `flags` telling
/// each one's lower bound and region:
///
/// 1. ML, then ML*;
/// 2. Mw, then Mw*;
/// 3. the W-phase moment magnitude: Mww from at least
///    [`MWW_HEADLINE_MIN_STATIONS`] stations and [`MWW_HEADLINE_FROM`] up;
/// 4. the teleseismic moment magnitude: Mwp from at least
///    [`MOMENT_HEADLINE_MIN_STATIONS`] stations and [`MWP_HEADLINE_FROM`] up,
///    or Mwpd (as many stations) when both reach [`MWPD_HEADLINE_FROM`];
/// 5. Md, Mpd, Mj;
/// 6. the teleseismic scales in [`teleseismic_preference`]'s order;
/// 7. the first finite one.
///
/// A lower bound or a possibly inaccurate value chosen by any step but 3
/// and 4 gives way to the first of the Mww of 3, the moment magnitude of 4,
/// Mj, then the teleseismic scales in that order, that is none of a lower
/// bound, out of its region or possibly inaccurate. Without one, a lower
/// bound still gives way to the first that is neither a lower bound nor out
/// of its region (inaccurate or not), and an inaccurate value stays. The
/// moment magnitudes of 3 and 4 themselves never give way (a saturated Mwp
/// stays, as a lower bound).
pub fn headline_magnitude(
    magnitudes: &[Magnitude],
    depth_km: f64,
    flags: impl Fn(&Magnitude) -> HeadlineFlags,
) -> Option<&Magnitude> {
    let find = move |t: MagType| {
        magnitudes
            .iter()
            .find(|m| m.mag_type == t && m.value.is_finite())
    };
    let tele = teleseismic_preference(|t| find(t).map(|m| m.value), depth_km);
    let wphase = wphase_headline(find);
    let moment = moment_headline(find);
    let chosen = [MagType::ML, MagType::MlStar, MagType::Mw, MagType::MwStar]
        .into_iter()
        .find_map(find)
        .or(wphase)
        .or(moment)
        .or_else(|| {
            [MagType::Md, MagType::Mpd, MagType::Mj]
                .into_iter()
                .chain(tele.iter().copied())
                .find_map(find)
        })
        .or_else(|| magnitudes.iter().find(|m| m.value.is_finite()))?;
    let is_moment = [wphase, moment]
        .into_iter()
        .flatten()
        .any(|m| std::ptr::eq(m, chosen));
    let own = flags(chosen);
    if is_moment || !(own.lower_bound || own.inaccurate) {
        return Some(chosen);
    }
    let candidates = || {
        wphase.into_iter().chain(moment).chain(
            std::iter::once(MagType::Mj)
                .chain(tele.iter().copied())
                .filter(|t| *t != chosen.mag_type)
                .filter_map(find),
        )
    };
    let sound = candidates().find(|m| {
        let f = flags(m);
        !f.lower_bound && !f.out_of_region && !f.inaccurate
    });
    if let Some(m) = sound {
        return Some(m);
    }
    if !own.lower_bound {
        return Some(chosen);
    }
    let definite = candidates().find(|m| {
        let f = flags(m);
        !f.lower_bound && !f.out_of_region
    });
    Some(definite.unwrap_or(chosen))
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
            MagType::Mww => "Mww",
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
    /// The W-phase moment tensor (Mww), as a solution: `mw` is Mww,
    /// `shift_s` the centroid delay, `vr` one less the squared misfit,
    /// `band_lo`/`band_hi` the W passband.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wphase: Option<CmtSolution>,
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
    /// The preferred (headline) magnitude by [`headline_magnitude`] for this
    /// event's focal depth, nothing flagged as a lower bound or out of
    /// region (the flags need `qn-magnitude`'s rules: see
    /// `qn_pipeline::magnitude::headline_magnitude`).
    pub fn preferred_magnitude(&self) -> Option<&Magnitude> {
        let depth = self.origin.as_ref().map_or(f64::NAN, |o| o.hypo.depth_km);
        headline_magnitude(&self.magnitudes, depth, |_| HeadlineFlags::default())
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

    /// A magnitude from `n` used stations.
    fn mag_n(t: MagType, v: f64, n: usize) -> Magnitude {
        let sm = |i: usize| StationMagnitude {
            station: StationId::new("IU", &format!("S{i}")),
            channel: "BHZ".into(),
            mag_type: t,
            value: v,
            amplitude: f64::NAN,
            period: None,
            distance_km: 5_000.0,
            used: true,
        };
        Magnitude {
            station_magnitudes: (0..n).map(sm).collect(),
            ..mag(t, v)
        }
    }

    /// The headline of `mags` (focus 30 km deep), nothing flagged.
    fn headline(mags: &[Magnitude]) -> Option<(MagType, f64)> {
        headline_magnitude(mags, 30.0, |_| HeadlineFlags::default()).map(|m| (m.mag_type, m.value))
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
    fn depth_sources_are_snake_case_and_default_to_free() {
        for (s, name, held) in [
            (DepthSource::Free, "free", false),
            (DepthSource::DepthPhases, "depth_phases", false),
            (DepthSource::SeismicityPrior, "seismicity_prior", true),
            (DepthSource::Conventional, "conventional", true),
            (DepthSource::User, "user", true),
        ] {
            assert_eq!(serde_json::to_string(&s).unwrap(), format!("\"{name}\""));
            assert_eq!(
                serde_json::from_str::<DepthSource>(&format!("\"{name}\"")).unwrap(),
                s
            );
            assert_eq!(
                (s.as_str(), s.to_string(), s.is_held()),
                (name, name.into(), held)
            );
            assert_eq!(DepthSource::from_name(name), Some(s));
        }
        assert_eq!(DepthSource::from_name("fixed"), None);
        assert_eq!(DepthSource::default(), DepthSource::Free);
        let o = Origin {
            depth_fixed: true,
            depth_source: DepthSource::SeismicityPrior,
            ..Default::default()
        };
        let json = serde_json::to_value(&o).unwrap();
        assert_eq!(json["depth_source"], "seismicity_prior");
        let back: Origin = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(back.depth_source, DepthSource::SeismicityPrior);
        let mut without = json;
        without.as_object_mut().unwrap().remove("depth_source");
        let back: Origin = serde_json::from_value(without).unwrap();
        assert_eq!(back.depth_source, DepthSource::Free);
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
        assert_eq!(e.preferred_magnitude().unwrap().value, 5.0);
        e.magnitudes[2].value = f64::NAN;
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

    /// Mwp and Mwpd keep their names and stay out of the IASPEI
    /// teleseismic scales; without the stations they are listed, not
    /// headlined, while another magnitude exists.
    #[test]
    fn mwp_names_and_too_few_stations() {
        for (t, name) in [
            (MagType::Mwp, "Mwp"),
            (MagType::Mwpd, "Mwpd"),
            (MagType::Mww, "Mww"),
        ] {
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

    /// ML (then ML*) heads Mw; Mw (then Mw*) heads even a large Mwp.
    #[test]
    fn headline_ml_then_local_mw() {
        let mwp = || mag_n(MagType::Mwp, 7.15, 12);
        let mwpd = || mag_n(MagType::Mwpd, 7.4, 12);
        // A Taiwan local event with ML and Mw: ML.
        let mags = [mag(MagType::Mw, 4.1), mag(MagType::ML, 3.9)];
        assert_eq!(headline(&mags), Some((MagType::ML, 3.9)));
        let mags = [mag(MagType::Mw, 4.1), mag(MagType::MlStar, 4.0)];
        assert_eq!(headline(&mags), Some((MagType::MlStar, 4.0)));
        let mags = [mwp(), mag(MagType::MwStar, 7.0), mag(MagType::ML, 6.0)];
        assert_eq!(headline(&mags), Some((MagType::ML, 6.0)));
        // Mw only: Mw.
        assert_eq!(headline(&[mag(MagType::Mw, 4.4)]), Some((MagType::Mw, 4.4)));
        let mags = [mwp(), mwpd(), mag(MagType::Mj, 7.5), mag(MagType::Mw, 6.9)];
        assert_eq!(headline(&mags), Some((MagType::Mw, 6.9)));
        let mags = [mwp(), mag(MagType::MwStar, 7.0), mag(MagType::Mj, 7.4)];
        assert_eq!(headline(&mags), Some((MagType::MwStar, 7.0)));
        // A Mw or ML that was not determined does not count.
        let mags = [
            mag(MagType::ML, f64::NAN),
            mag(MagType::Mw, f64::NAN),
            mwp(),
        ];
        assert_eq!(headline(&mags), Some((MagType::Mwp, 7.15)));
    }

    /// Below 6.5 the Mwp is only listed: Mj (or Mpd, Md) as before.
    #[test]
    fn headline_small_mwp_gives_way_to_the_regional_scales() {
        let mwp = || mag_n(MagType::Mwp, 6.4, 12);
        let mags = [mwp(), mag(MagType::Mj, 6.6), mag(MagType::Mpd, 6.2)];
        assert_eq!(headline(&mags), Some((MagType::Mpd, 6.2)));
        let mags = [mwp(), mag(MagType::Mj, 6.6)];
        assert_eq!(headline(&mags), Some((MagType::Mj, 6.6)));
        // With nothing else, the first finite one: the Mwp.
        assert_eq!(headline(&[mwp()]), Some((MagType::Mwp, 6.4)));
        // From exactly 6.5 it heads Md, Mpd and Mj.
        let mags = [
            mag_n(MagType::Mwp, 6.5, 4),
            mag(MagType::Mj, 6.6),
            mag(MagType::Md, 6.0),
        ];
        assert_eq!(headline(&mags), Some((MagType::Mwp, 6.5)));
    }

    /// The 2026-12-18 Hokkaido event: Mj 7.51, Mwp 7.15, Mwpd 7.11, no
    /// local Mw. Mwp is under 7.2, so the headline is Mwp, not Mj.
    #[test]
    fn headline_hokkaido_takes_mwp() {
        let mags = [
            mag(MagType::Mj, 7.51),
            mag_n(MagType::Mwp, 7.15, 30),
            mag_n(MagType::Mwpd, 7.11, 30),
            mag(MagType::Mb, 6.3),
        ];
        assert_eq!(headline(&mags), Some((MagType::Mwp, 7.15)));
        let e = Event {
            magnitudes: mags.to_vec(),
            ..Default::default()
        };
        assert_eq!(e.preferred_magnitude().unwrap().value, 7.15);
    }

    /// Mwpd from 7.2 when both reach it; Mwp without an Mwpd, or with one
    /// below 7.2 or from too few stations.
    #[test]
    fn headline_mwpd_from_seven_point_two() {
        let mags = [
            mag_n(MagType::Mwp, 7.3, 8),
            mag_n(MagType::Mwpd, 7.45, 6),
            mag(MagType::Mj, 7.6),
        ];
        assert_eq!(headline(&mags), Some((MagType::Mwpd, 7.45)));
        let mags = [mag_n(MagType::Mwp, 7.3, 8), mag(MagType::Mj, 7.6)];
        assert_eq!(headline(&mags), Some((MagType::Mwp, 7.3)));
        let mags = [mag_n(MagType::Mwp, 7.3, 8), mag_n(MagType::Mwpd, 7.1, 8)];
        assert_eq!(headline(&mags), Some((MagType::Mwp, 7.3)));
        let mags = [mag_n(MagType::Mwp, 7.1, 8), mag_n(MagType::Mwpd, 7.3, 8)];
        assert_eq!(headline(&mags), Some((MagType::Mwp, 7.1)));
        let mags = [mag_n(MagType::Mwp, 7.3, 8), mag_n(MagType::Mwpd, 7.45, 3)];
        assert_eq!(headline(&mags), Some((MagType::Mwp, 7.3)));
    }

    /// An Mwp from 3 stations is ignored: so is its Mwpd.
    #[test]
    fn headline_needs_four_mwp_stations() {
        let mags = [
            mag_n(MagType::Mwp, 7.3, 3),
            mag_n(MagType::Mwpd, 7.45, 8),
            mag(MagType::Mj, 7.6),
        ];
        assert_eq!(headline(&mags), Some((MagType::Mj, 7.6)));
        // Unused station readings do not count.
        let mut mwp = mag_n(MagType::Mwp, 7.3, 5);
        mwp.station_magnitudes[0].used = false;
        mwp.station_magnitudes[1].used = false;
        let mags = [mwp, mag(MagType::ML, 6.6)];
        assert_eq!(headline(&mags), Some((MagType::ML, 6.6)));
    }

    /// A saturated Mwp (7.5 up) stays the headline as a lower bound; a
    /// lower-bound ML or Mw gives way to the moment magnitude, then to Mj or
    /// a teleseismic scale, as before.
    #[test]
    fn headline_lower_bounds() {
        let bound = |types: &'static [MagType]| {
            move |m: &Magnitude| HeadlineFlags {
                lower_bound: types.contains(&m.mag_type),
                ..HeadlineFlags::default()
            }
        };
        let of = |mags: &[Magnitude], types: &'static [MagType]| {
            headline_magnitude(mags, 30.0, bound(types)).map(|m| (m.mag_type, m.value))
        };
        let saturated = [
            mag_n(MagType::Mwp, 7.6, 20),
            mag(MagType::Mj, 7.9),
            mag(MagType::MsBb, 7.8),
        ];
        assert_eq!(of(&saturated, &[MagType::Mwp]), Some((MagType::Mwp, 7.6)));
        let mw_bound = [
            mag(MagType::Mw, 6.58),
            mag_n(MagType::Mwp, 7.15, 20),
            mag(MagType::Mj, 7.51),
        ];
        assert_eq!(of(&mw_bound, &[MagType::Mw]), Some((MagType::Mwp, 7.15)));
        // The moment magnitude a lower bound too: Mj.
        assert_eq!(
            of(&mw_bound, &[MagType::Mw, MagType::Mwp]),
            Some((MagType::Mj, 7.51))
        );
        // No give-way without flags.
        assert_eq!(of(&mw_bound, &[]), Some((MagType::Mw, 6.58)));
        // A lower-bound ML gives way to an Mwp 7.3 (four stations) ahead
        // of the Mj; the yield chain has no Mw in it.
        let ml_bound = [
            mag(MagType::ML, 6.8),
            mag(MagType::Mw, 6.2),
            mag(MagType::Mj, 7.4),
            mag_n(MagType::Mwp, 7.3, 4),
        ];
        assert_eq!(of(&ml_bound, &[MagType::ML]), Some((MagType::Mwp, 7.3)));
        assert_eq!(of(&ml_bound, &[]), Some((MagType::ML, 6.8)));
        // An ML lower bound gives way to Mj as before; Mj out of region
        // does not take it.
        let ml = [mag(MagType::ML, 6.7), mag(MagType::Mj, 7.0)];
        assert_eq!(of(&ml, &[MagType::ML]), Some((MagType::Mj, 7.0)));
        let outside = headline_magnitude(&ml, 30.0, |m| HeadlineFlags {
            lower_bound: m.mag_type == MagType::ML,
            out_of_region: m.mag_type == MagType::Mj,
            ..HeadlineFlags::default()
        });
        assert_eq!(outside.map(|m| m.mag_type), Some(MagType::ML));
    }

    /// A possibly inaccurate value gives way like a lower bound, but only
    /// to a candidate that is sound (no lower bound, in region, no
    /// warning). The 2026-07-28 Kumamoto Mww 6.8: Mw ≥6.30 (flagged too)
    /// gives way to Mwp 6.65, though Mj 6.82 is flagged; offline (no Mwp)
    /// the flagged Mj still takes over from the lower bound.
    #[test]
    fn headline_inaccurate_values_give_way_to_sound_ones() {
        let flags = |bound: &'static [MagType], warned: &'static [MagType]| {
            move |m: &Magnitude| HeadlineFlags {
                lower_bound: bound.contains(&m.mag_type),
                inaccurate: warned.contains(&m.mag_type),
                ..HeadlineFlags::default()
            }
        };
        let of = |mags: &[Magnitude], bound: &'static [MagType], warned: &'static [MagType]| {
            headline_magnitude(mags, 10.0, flags(bound, warned)).map(|m| (m.mag_type, m.value))
        };
        use MagType::{MbBb, Mj, Mw, Mwp, Mwpd};
        let kumamoto = [
            mag_n(Mw, 6.30, 37),
            mag(Mj, 6.82),
            mag_n(Mwp, 6.65, 16),
            mag_n(Mwpd, 6.71, 10),
            mag(MbBb, 6.70),
        ];
        assert_eq!(of(&kumamoto, &[Mw], &[Mw, Mj]), Some((Mwp, 6.65)));
        // Flagged only (no lower bound): Mw gives way all the same.
        assert_eq!(of(&kumamoto, &[], &[Mw]), Some((Mwp, 6.65)));
        // The moment magnitude flagged too: past the flagged Mj to mB_BB.
        assert_eq!(of(&kumamoto, &[Mw], &[Mw, Mj, Mwp]), Some((MbBb, 6.70)));
        // Everything flagged: a lower bound falls back to the old rule (the
        // moment magnitude first), an inaccurate value stays.
        assert_eq!(
            of(&kumamoto, &[Mw], &[Mw, Mj, Mwp, MbBb]),
            Some((Mwp, 6.65))
        );
        assert_eq!(of(&kumamoto, &[], &[Mw, Mj, Mwp, MbBb]), Some((Mw, 6.30)));
        // Offline: no teleseismic scales.
        let offline = [mag_n(Mw, 6.30, 37), mag(Mj, 6.82)];
        assert_eq!(of(&offline, &[Mw], &[Mw, Mj]), Some((Mj, 6.82)));
        assert_eq!(of(&offline, &[], &[Mw, Mj]), Some((Mw, 6.30)));
        assert_eq!(of(&offline, &[], &[Mw]), Some((Mj, 6.82)));
        // A flagged moment headline never gives way.
        let moment = [mag_n(Mwp, 6.9, 12), mag(Mj, 7.0)];
        assert_eq!(of(&moment, &[], &[Mwp]), Some((Mwp, 6.9)));
        // A sound candidate out of region does not take it.
        let ml = [mag(MagType::ML, 6.7), mag(Mj, 7.0)];
        let outside = headline_magnitude(&ml, 30.0, |m| HeadlineFlags {
            inaccurate: m.mag_type == MagType::ML,
            out_of_region: m.mag_type == Mj,
            ..HeadlineFlags::default()
        });
        assert_eq!(outside.map(|m| m.mag_type), Some(MagType::ML));
    }

    /// Mww from five stations and 6.0 up heads Mwp, Mwpd and the regional
    /// scales after ML, ML*, Mw and Mw*; below either it is only listed.
    #[test]
    fn headline_mww_before_mwp() {
        use MagType::{ML, Mj, Mw, Mwp, Mwpd, Mww};
        let mags = [
            mag(Mj, 7.51),
            mag_n(Mwp, 7.15, 30),
            mag_n(Mwpd, 7.3, 30),
            mag_n(Mww, 7.42, 25),
        ];
        assert_eq!(headline(&mags), Some((Mww, 7.42)));
        // The local scales come first.
        let local = [mag(ML, 6.4), mag_n(Mww, 6.5, 12)];
        assert_eq!(headline(&local), Some((ML, 6.4)));
        let local = [mag_n(Mw, 6.2, 9), mag_n(Mww, 6.5, 12)];
        assert_eq!(headline(&local), Some((Mw, 6.2)));
        // From exactly 6.0 and five stations.
        let edge = [mag_n(Mww, 6.0, 5), mag(Mj, 6.3)];
        assert_eq!(headline(&edge), Some((Mww, 6.0)));
        let small = [mag_n(Mww, 5.9, 12), mag(Mj, 6.3)];
        assert_eq!(headline(&small), Some((Mj, 6.3)));
        let few = [mag_n(Mww, 6.8, 4), mag_n(Mwp, 6.7, 8)];
        assert_eq!(headline(&few), Some((Mwp, 6.7)));
    }

    /// Kumamoto 2016 again: the local Mw 6.30 is flagged, and once the W
    /// phase gives Mww 6.76 the headline is Mww, before the Mwp.
    #[test]
    fn headline_flagged_mw_gives_way_to_mww() {
        use MagType::{MbBb, Mj, Mw, Mwp, Mwpd, Mww};
        let flags = |m: &Magnitude| HeadlineFlags {
            lower_bound: m.mag_type == Mw,
            inaccurate: matches!(m.mag_type, Mw | Mj),
            ..HeadlineFlags::default()
        };
        let mut kumamoto = vec![
            mag_n(Mw, 6.30, 37),
            mag(Mj, 6.82),
            mag_n(Mwp, 6.65, 16),
            mag_n(Mwpd, 6.71, 10),
            mag(MbBb, 6.70),
        ];
        let of = |mags: &[Magnitude]| {
            headline_magnitude(mags, 10.0, flags).map(|m| (m.mag_type, m.value))
        };
        assert_eq!(of(&kumamoto), Some((Mwp, 6.65)));
        kumamoto.push(mag_n(Mww, 6.76, 21));
        assert_eq!(of(&kumamoto), Some((Mww, 6.76)));
        // A flagged Mww chosen as the headline stays.
        let warned = |m: &Magnitude| HeadlineFlags {
            inaccurate: m.mag_type == Mww,
            ..HeadlineFlags::default()
        };
        let mww = [mag_n(Mww, 6.9, 8), mag(Mj, 7.0)];
        let chosen = headline_magnitude(&mww, 10.0, warned).map(|m| m.mag_type);
        assert_eq!(chosen, Some(Mww));
        // Too few stations: the flagged Mw yields to the Mwp as before.
        let few = [
            mag_n(Mw, 6.30, 37),
            mag_n(Mwp, 6.65, 16),
            mag_n(Mww, 6.76, 4),
        ];
        assert_eq!(of(&few), Some((Mwp, 6.65)));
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
