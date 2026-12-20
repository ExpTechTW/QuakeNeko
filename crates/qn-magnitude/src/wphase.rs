//! **Mww**, the W-phase moment magnitude, and its deviatoric moment tensor:
//! the magnitude the USGS headlines for large earthquakes. The W phase is
//! the long-period (100–1000 s) wave train between P and S, a
//! superposition of overtones that travels at upper-mantle speeds, so a
//! point-source moment tensor fitted to it is known about 20 minutes after
//! the origin, before the surface waves, and does not saturate.
//!
//! **The method** — Kanamori & Rivera (2008), GJI 175, 222–238 ("KR");
//! Duputel, Rivera, Kanamori & Hayes (2012), GJI 189, 1125–1147 ("D12",
//! the 1990–2010 W-phase catalogue); Hayes, Rivera & Kanamori (2009), SRL
//! 80, 817–822 ("H09", the USGS operational practice):
//!
//! | step | value | source |
//! |---|---|---|
//! | stations | 5°–90° ([`W_DISTANCE_DEG`]) | D12 §2 ("5° < Δ < 90°"); H09 reads from 10° |
//! | window | P (the model's) to `P + 15 s/° × Δ` ([`W_S_PER_DEG`]): before the large surface waves | KR; D12 §2 |
//! | processing | ground displacement (the channel's poles and zeros), a causal (one-pass) 4th-order Butterworth band-pass ([`W_FILTER_ORDER`]) | KR; D12 §2 "fourth order, causal, Butterworth"; H09 Table 1 "1 pass, 4th order" |
//! | passband by magnitude | ≥ 8.0: 1.0–5.0 mHz; 7.5–8.0: 1.7–6.7; 7.0–7.5: 2.0–8.3; 6.5–7.0: 4.0–10.0 ([`passband`]) | D12 Table 2 (three components) |
//! | below 6.5 | 6.67–20 mHz (150–50 s) | H09 Table 1 (D12 gives none) |
//! | passband update | chosen from the preliminary magnitude, then once more from Mww if that falls in another band | D12 §3.1 ("further updated using the scalar moment estimate") |
//! | moment tensor | deviatoric (trace zero), 5 elements, linear least squares on all samples alike | D12 §3.4, eq. (3) |
//! | source time function | an isosceles triangle of half duration `hc` centred on the centroid delay `τc`; first `hc = 1.2·10⁻⁸ M0^(1/3)` (s, dyne·cm), then `τc` grid-searched with `hc = τc` | D12 eq. (6) and §3.4 ("we assume that hc = τc") |
//! | median screening | peak-to-peak amplitude in the window outside 0.1–3 × the median: rejected ([`MEDIAN_SCREEN`]) | D12 §3.2 |
//! | misfit screening | `ρi = ‖si − di‖ / ‖si‖` above 3, then 2, then 1: rejected, inverting again after each ([`MISFIT_SCREEN`]) | D12 §3.2, eq. (4) |
//! | Green's functions | PREM (anisotropic, 10 s; IRIS Syngine `prem_a_10s`), 1 s, from the origin to 2400 s ([`W_GF_MODEL`]) | D12/H09 use PREM normal-mode sums; 1 sps as H09 |
//! | Mww | `(2/3)(log10 M0 − 9.1)`, M0 (N·m) the best double couple's, `(|λmax| + |λmin|)/2` of the deviatoric tensor, as GCMT | Kanamori (1977), Hanks & Kanamori (1979) |
//! | fewest stations | 5 ([`MIN_STATIONS`]) | H09 ("inversions with five stations above acceptable signal-to-noise ratios") |
//!
//! **What is not done** (phase 1): D12's noise screening (3 hours of
//! pre-event noise against the NHNM — the misfit screening rejects noisy
//! channels instead), the preliminary amplitude magnitude Mw-wprel (the
//! caller's preliminary magnitude picks the first passband), and the
//! centroid location and depth grid search (D12's OL3): the moment tensor
//! is inverted at the catalogue epicentre and depth, the depth held at
//! least [`MIN_CENTROID_DEPTH_KM`] (D12 §3.5's shallowest centroid), where
//! the shallow dip-slip elements `Mrθ`, `Mrφ` are still resolved.
//!
//! **Processing** (QuakeNeko's, in the frequency domain): the counts from
//! [`W_LEAD_S`] before P to [`W_TAPER_S`] after the window, less their mean
//! before P, tapered [`W_TAPER_S`] at each end, zero-padded to four times
//! their length, are divided by the response, integrated to displacement,
//! multiplied by the band-pass's own (digital, at the Green's functions'
//! rate) frequency response and an anti-alias taper at 0.1–0.2 Hz, shifted
//! onto the Green's functions' sample times and read there. The Green's
//! functions go through the same operator and the source time function.
//! The operator is causal — no taper below the band, where a zero-phase one
//! would carry the record's end back into the window, magnified by the
//! instrument's inverse; the band-pass's four zeros at DC keep it finite —
//! so nothing after a window's end reaches it: the record must reach the
//! window's end plus the taper ([`required_span`]).
//!
//! **Data**: broadband seismometers (band B, H, M or L; instrument H or L)
//! with poles and zeros; verticals only ([`WComponents::Vertical`]) or the
//! horizontals too, whatever their orientation ([`WComponents::All`]: each
//! channel is fitted with the synthetic along its own azimuth and dip).
//! Distances, azimuths and back azimuths are taken on geocentric latitudes,
//! as Syngine computes its synthetics ([`geocentric_geometry`]).

pub mod greens;
#[cfg(any(test, feature = "testkit"))]
pub mod testkit;

pub use greens::{
    GF_COMPONENTS, GfKey, GreensCache, GreensError, GreensFetch, GreensProvider, WGreens,
    geocentric_geometry, geocentric_lat, geographic_lat,
};

use std::collections::BTreeSet;
use std::f64::consts::PI;

use num_complex::Complex64;
use qn_core::geo::azimuthal_gap;
use qn_core::{CmtSolution, Epoch, FocalPlane, Hypocenter, StationId, Trace};
use qn_dsp::{Band, GroundMotion, Sos, butter, cos_band, irfft, next_pow2, rfft, sos_response};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::cmt::{MomentTensor, decompose_mt};
use crate::input::ChannelResponse;
use crate::mwp::{counts, mw_of_moment};
use crate::network::median;
use crate::teleseismic::{SkipReason, instrument};

/// The window ends this many seconds per degree of distance after P (KR;
/// D12).
pub const W_S_PER_DEG: f64 = 15.0;
/// The distance range, degrees (D12).
pub const W_DISTANCE_DEG: (f64, f64) = (5.0, 90.0);
/// The Butterworth band-pass's order (causal, one pass; D12, H09).
pub const W_FILTER_ORDER: usize = 4;
/// The passbands by magnitude: from each magnitude up (D12 Table 2; below
/// 6.5 H09 Table 1).
pub const W_PASSBANDS: [(f64, WBand); 5] = [
    (
        8.0,
        WBand {
            lo_hz: 0.001,
            hi_hz: 0.005,
        },
    ),
    (
        7.5,
        WBand {
            lo_hz: 0.0017,
            hi_hz: 0.0067,
        },
    ),
    (
        7.0,
        WBand {
            lo_hz: 0.002,
            hi_hz: 0.0083,
        },
    ),
    (
        6.5,
        WBand {
            lo_hz: 0.004,
            hi_hz: 0.01,
        },
    ),
    (
        f64::NEG_INFINITY,
        WBand {
            lo_hz: 1.0 / 150.0,
            hi_hz: 0.02,
        },
    ),
];
/// Peak-to-peak amplitudes outside these multiples of the median are
/// rejected (D12 §3.2).
pub const MEDIAN_SCREEN: (f64, f64) = (0.1, 3.0);
/// The successive misfit thresholds `ρmax` (D12 §3.2).
pub const MISFIT_SCREEN: [f64; 3] = [3.0, 2.0, 1.0];
/// D12 eq. (6): `hc = 1.2·10⁻⁸ M0^(1/3)`, s, M0 in dyne·cm.
pub const HALF_DURATION_COEFF: f64 = 1.2e-8;
/// At least this many stations (H09).
pub const MIN_STATIONS: usize = 5;
/// The moment tensor is inverted at least this deep, km (D12 §3.5's
/// shallowest centroid).
pub const MIN_CENTROID_DEPTH_KM: f64 = 12.0;
/// A global misfit `‖s − d‖ / ‖d‖` above this is a poor fit (a variance
/// reduction below 36 %; QuakeNeko's).
pub const MAX_MISFIT: f64 = 0.8;
/// The Syngine model of the Green's functions.
pub const W_GF_MODEL: &str = "prem_a_10s";
/// Their sampling interval, s (1 sps, H09; D12's LH data).
pub const W_GF_DT_S: f64 = 1.0;
/// Their length after the origin, s: the window at 90° ends near 2150 s.
pub const W_GF_LENGTH_S: f64 = 2400.0;
/// The record processed starts this long before P, s (the baseline and
/// the start of the causal filter; QuakeNeko's).
pub const W_LEAD_S: f64 = 300.0;
/// The taper at each end of the record, s; the record must reach this far
/// past the window.
pub const W_TAPER_S: f64 = 60.0;
/// The centroid-delay grid: steps of this many seconds …
pub const TAU_STEP_S: f64 = 1.0;
/// … from 0 to the larger of this …
pub const TAU_MIN_SPAN_S: f64 = 20.0;
/// … and this many times the first half duration, extended by as much
/// again while the best delay lies on its far edge (H09: "increased … if
/// the solution is within one cell of the grid edge") …
pub const TAU_SPAN_PER_HC: f64 = 3.0;
/// … to at most this, s.
pub const TAU_MAX_S: f64 = 300.0;

/// dyne·cm per N·m.
const DYNE_CM_PER_NM: f64 = 1e7;

/// A W-phase passband, Hz.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WBand {
    /// Low corner.
    pub lo_hz: f64,
    /// High corner.
    pub hi_hz: f64,
}

/// The passband for magnitude `mw` ([`W_PASSBANDS`]); a magnitude that is
/// not a number gets the 7.0–7.5 band.
pub fn passband(mw: f64) -> WBand {
    let mw = if mw.is_nan() { 7.0 } else { mw };
    W_PASSBANDS
        .iter()
        .find(|(from, _)| mw >= *from)
        .map_or(W_PASSBANDS[4].1, |(_, b)| *b)
}

/// D12 eq. (6): the half duration (s) of a moment `m0_nm` (N·m).
pub fn half_duration_s(m0_nm: f64) -> f64 {
    HALF_DURATION_COEFF * (m0_nm.max(0.0) * DYNE_CM_PER_NM).cbrt()
}

/// The W window at `delta_deg` for a P arrival at `tp`: `[P, P + 15Δ]`.
pub fn window(tp: Epoch, delta_deg: f64) -> (Epoch, Epoch) {
    (tp, tp + W_S_PER_DEG * delta_deg)
}

/// The record the W phase needs at `delta_deg`: from [`W_LEAD_S`] before
/// P to [`W_TAPER_S`] after the window.
pub fn required_span(tp: Epoch, delta_deg: f64) -> (Epoch, Epoch) {
    let (_, end) = window(tp, delta_deg);
    (tp - W_LEAD_S, end + W_TAPER_S)
}

/// Which components are fitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WComponents {
    /// Verticals only (KR, H09).
    Vertical,
    /// Verticals and horizontals (D12).
    All,
}

/// One channel's record and metadata.
#[derive(Clone, Debug, PartialEq)]
pub struct WChannel {
    /// Raw counts (`NaN` marks gaps).
    pub trace: Trace,
    /// The response; the W phase needs its poles and zeros.
    pub response: Option<ChannelResponse>,
    /// Orientation, degrees clockwise from north.
    pub azimuth_deg: f64,
    /// Degrees down from horizontal (−90 = up, as SEED for Z).
    pub dip_deg: f64,
}

/// One station: where it is, its model P arrival, its channels.
#[derive(Clone, Debug, PartialEq)]
pub struct WStation {
    /// The station.
    pub station: StationId,
    /// Geographic latitude and longitude, degrees.
    pub lat: f64,
    pub lon: f64,
    /// The theoretical P arrival (`None`: no window).
    pub tp: Option<Epoch>,
    /// Its channels (any of Z, N/1, E/2).
    pub channels: Vec<WChannel>,
}

/// What [`invert_wphase`] does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WphaseConfig {
    /// Verticals only, or all components.
    pub components: WComponents,
    /// The Green's functions' model, interval (s) and length (s).
    pub gf_model: String,
    pub gf_dt_s: f64,
    pub gf_length_s: f64,
    /// Distance range, degrees.
    pub distance_deg: (f64, f64),
    /// Fewest stations.
    pub min_stations: usize,
    /// Shallowest inversion depth, km.
    pub min_depth_km: f64,
    /// Largest global misfit.
    pub max_misfit: f64,
    /// Counts at or above this are clipped.
    pub clip_counts: f64,
    /// Fetch Green's functions with at most this many threads.
    pub fetch_threads: usize,
}

impl Default for WphaseConfig {
    fn default() -> Self {
        Self {
            components: WComponents::Vertical,
            gf_model: W_GF_MODEL.to_string(),
            gf_dt_s: W_GF_DT_S,
            gf_length_s: W_GF_LENGTH_S,
            distance_deg: W_DISTANCE_DEG,
            min_stations: MIN_STATIONS,
            min_depth_km: MIN_CENTROID_DEPTH_KM,
            max_misfit: MAX_MISFIT,
            clip_counts: 8.0e6,
            fetch_threads: 4,
        }
    }
}

impl WphaseConfig {
    /// The defaults with all components.
    pub fn all_components() -> Self {
        Self {
            components: WComponents::All,
            ..Self::default()
        }
    }

    /// The depth the moment tensor is inverted at for a focus `depth_km`
    /// deep.
    pub fn inversion_depth_km(&self, depth_km: f64) -> f64 {
        depth_km.max(self.min_depth_km)
    }

    /// The Green's-function key, distance, azimuth and back azimuth of a
    /// station at `(lat, lon)` for `hypo`.
    pub fn greens_key(&self, hypo: &Hypocenter, lat: f64, lon: f64) -> (GfKey, f64, f64, f64) {
        let (delta, az, back_az) = geocentric_geometry(hypo.lat, hypo.lon, lat, lon);
        let key = GfKey::new(
            &self.gf_model,
            self.inversion_depth_km(hypo.depth_km),
            delta,
            self.gf_dt_s,
        );
        (key, delta, az, back_az)
    }
}

/// [`WSkipReason::NoResponse`]'s text for a response with only its
/// sensitivity: the W phase divides by the whole response.
pub const NO_POLES_ZEROS: &str = "no poles and zeros";

/// Why a station or channel was not used.
#[derive(Clone, Debug, PartialEq)]
pub enum WSkipReason {
    /// Outside [`WphaseConfig::distance_deg`].
    OutOfRange,
    /// No P time.
    NoPTime,
    /// Not a broadband seismometer, or not a component fitted (the text
    /// says which).
    WrongChannel(String),
    /// No usable response (the text says what).
    NoResponse(String),
    /// The record ends before `need` (epoch): the window plus the taper.
    RecordTooShort {
        /// When the record would have to reach.
        need: Epoch,
    },
    /// The record starts after `need`.
    RecordStartsLate {
        /// When it would have to start.
        need: Epoch,
    },
    /// Gaps in the processed span (the number of runs).
    Gaps(usize),
    /// A raw sample reaches the clip level.
    Clipped,
    /// No Green's functions (why).
    GreensFailed(String),
    /// Peak-to-peak amplitude this many times the median.
    MedianScreen(f64),
    /// Misfit `ρ` above the screening threshold.
    Misfit(f64),
}

impl WSkipReason {
    /// A diagnostic code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::OutOfRange => "out_of_range",
            Self::NoPTime => "no_p_time",
            Self::WrongChannel(_) => "wrong_band",
            Self::NoResponse(_) => "no_response",
            Self::RecordTooShort { .. } => "record_too_short",
            Self::RecordStartsLate { .. } => "record_starts_late",
            Self::Gaps(_) => "insufficient_waveform",
            Self::Clipped => "clipped",
            Self::GreensFailed(_) => "greens_failed",
            Self::MedianScreen(_) => "median_screen",
            Self::Misfit(_) => "misfit_screen",
        }
    }

    /// For the log.
    pub fn describe(&self) -> String {
        match self {
            Self::OutOfRange => "beyond the distance range".into(),
            Self::NoPTime => "no P time".into(),
            Self::WrongChannel(s) | Self::NoResponse(s) | Self::GreensFailed(s) => s.clone(),
            Self::RecordTooShort { need } => format!("record ends before {need:.1}"),
            Self::RecordStartsLate { need } => format!("record starts after {need:.1}"),
            Self::Gaps(n) => format!("{n} segments (gaps)"),
            Self::Clipped => "clipped".into(),
            Self::MedianScreen(r) => format!("peak-to-peak {r:.2} × the median"),
            Self::Misfit(r) => format!("misfit {r:.2}"),
        }
    }
}

/// A station or one of its channels that was not used.
#[derive(Clone, Debug, PartialEq)]
pub struct WSkip {
    /// The station.
    pub station: StationId,
    /// The channel (`None`: the whole station).
    pub channel: Option<String>,
    /// Why.
    pub reason: WSkipReason,
}

/// Why there is no Mww.
#[derive(Clone, Debug, PartialEq)]
pub enum WphaseFailReason {
    /// Too few stations in range with a P time, or left after screening.
    TooFewStations {
        /// Stations left.
        have: usize,
        /// Stations needed.
        need: usize,
    },
    /// Too few stations with poles and zeros.
    NoResponse {
        /// Stations with responses.
        have: usize,
        /// Stations needed.
        need: usize,
    },
    /// Too few records reach the end of their windows yet.
    RecordTooShort {
        /// Stations whose records suffice.
        have: usize,
        /// Stations needed.
        need: usize,
        /// When enough of the short records would suffice (epoch).
        until: Epoch,
    },
    /// Too few stations with Green's functions (the first error).
    GreensFailed(String),
    /// The fit is poor (the global misfit).
    PoorFit {
        /// `‖s − d‖ / ‖d‖`.
        misfit: f64,
    },
}

impl WphaseFailReason {
    /// A diagnostic code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::TooFewStations { .. } => "too_few_stations",
            Self::NoResponse { .. } => "no_response",
            Self::RecordTooShort { .. } => "record_too_short",
            Self::GreensFailed(_) => "greens_failed",
            Self::PoorFit { .. } => "poor_fit",
        }
    }

    /// For the log.
    pub fn describe(&self) -> String {
        match self {
            Self::TooFewStations { have, need } => format!("{have} stations, {need} needed"),
            Self::NoResponse { have, need } => {
                format!("{have} stations with poles and zeros, {need} needed")
            }
            Self::RecordTooShort { have, need, until } => {
                format!("{have} records reach their windows, {need} needed; wait until {until:.1}")
            }
            Self::GreensFailed(e) => format!("no Green's functions: {e}"),
            Self::PoorFit { misfit } => format!("misfit {misfit:.2}"),
        }
    }
}

/// No Mww: why, and every station or channel left out.
#[derive(Clone, Debug, PartialEq)]
pub struct WphaseFailure {
    /// Why.
    pub reason: WphaseFailReason,
    /// What was left out and why.
    pub skipped: Vec<WSkip>,
}

/// One channel's fit.
#[derive(Clone, Debug, PartialEq)]
pub struct WChannelFit {
    /// The station.
    pub station: StationId,
    /// The channel, e.g. `BHZ`.
    pub channel: String,
    /// Distance (geocentric), azimuth from the source, degrees.
    pub distance_deg: f64,
    pub azimuth_deg: f64,
    /// The window (epochs).
    pub window: (Epoch, Epoch),
    /// `ρ = ‖s − d‖ / ‖s‖` with the final tensor.
    pub rho: f64,
    /// The observed and synthetic W phase in the window, m, every
    /// [`WphaseResult::dt_s`].
    pub obs: Vec<f64>,
    pub syn: Vec<f64>,
    /// Used in the final inversion.
    pub used: bool,
}

/// An Mww and its moment tensor.
#[derive(Clone, Debug, PartialEq)]
pub struct WphaseResult {
    /// Epicentre (degrees) and inversion depth (km).
    pub lat: f64,
    pub lon: f64,
    pub depth_km: f64,
    /// Deviatoric moment tensor, North–East–Down, N·m (as [`crate::cmt`]).
    pub mt: MomentTensor,
    /// The same as `[Mrr, Mtt, Mpp, Mrt, Mrp, Mtp]` (GCMT's order), N·m.
    pub mt_rtp: [f64; 6],
    /// Scalar moment, N·m.
    pub m0: f64,
    /// `(2/3)(log10 M0 − 9.1)`.
    pub mww: f64,
    /// Double-couple fraction, 0–1.
    pub dc: f64,
    /// The best double couple's nodal planes.
    pub plane1: FocalPlane,
    pub plane2: FocalPlane,
    /// `‖s − d‖ / ‖d‖` over the channels used.
    pub misfit: f64,
    /// The normal equations' condition number.
    pub condition: f64,
    /// Centroid delay after the origin and half duration, s.
    pub tau_c_s: f64,
    pub half_duration_s: f64,
    /// The passband.
    pub band: WBand,
    /// The components fitted.
    pub components: WComponents,
    /// Stations and channels used, azimuthal gap (degrees).
    pub n_stations: usize,
    pub n_channels: usize,
    pub gap_deg: f64,
    /// The sampling interval of the fits, s.
    pub dt_s: f64,
    /// Every channel that reached the inversion, nearest first.
    pub fits: Vec<WChannelFit>,
    /// What was left out and why.
    pub skipped: Vec<WSkip>,
    /// The latest window end of a channel used (epoch): the data latency.
    pub window_end: Epoch,
    /// When the records used had to reach (the window end plus the taper).
    pub data_until: Epoch,
}

impl WphaseResult {
    /// The double-couple percentage.
    pub fn percent_dc(&self) -> f64 {
        100.0 * self.dc
    }

    /// As a [`CmtSolution`] for the focal-mechanism view: the centroid
    /// delay as `shift_s`, the variance reduction `1 − misfit²`, quality
    /// `A` when D12's full-solution condition holds (at least 30 channels,
    /// gap at most 270°), else `B`; no waveform fits.
    pub fn to_solution(&self) -> CmtSolution {
        CmtSolution {
            lat: self.lat,
            lon: self.lon,
            depth_km: self.depth_km,
            shift_s: self.tau_c_s,
            mt: self.mt,
            m0: self.m0,
            mw: self.mww,
            dc: self.dc,
            plane1: self.plane1,
            plane2: self.plane2,
            vr: 1.0 - self.misfit * self.misfit,
            n_sta: self.n_stations,
            n_comp: self.n_channels,
            gap_deg: self.gap_deg,
            band_lo: self.band.lo_hz,
            band_hi: self.band.hi_hz,
            quality: if self.n_channels >= 30 && self.gap_deg <= 270.0 {
                'A'
            } else {
                'B'
            },
            fits: Vec::new(),
        }
    }
}

/// `[Mrr, Mtt, Mpp, Mrt, Mrp, Mtp]` as North–East–Down
/// `[Mnn, Mee, Mdd, Mne, Mnd, Med]` (θ south, φ east, r up).
pub fn rtp_to_ned(m: [f64; 6]) -> MomentTensor {
    [m[1], m[2], m[0], -m[5], m[3], -m[4]]
}

/// [`rtp_to_ned`] inverted.
pub fn ned_to_rtp(m: MomentTensor) -> [f64; 6] {
    [m[2], m[0], m[1], m[4], -m[5], -m[3]]
}

/// The Kagan angle (degrees, 0–120) between two moment tensors (NED): the
/// smallest rotation taking the principal axes of `b` onto those of `a`
/// (Kagan 1991; D12 Appendix, eq. A1).
pub fn kagan_angle(a: MomentTensor, b: MomentTensor) -> f64 {
    let axes = |m: MomentTensor| {
        let iso = (m[0] + m[1] + m[2]) / 3.0;
        let (_, v) = jacobi([
            [m[0] - iso, m[3], m[4]],
            [m[3], m[1] - iso, m[5]],
            [m[4], m[5], m[2] - iso],
        ]);
        // Columns P, N, T (ascending eigenvalues); made right-handed.
        let mut v = v;
        if det3(&v) < 0.0 {
            for row in v.iter_mut() {
                row[2] = -row[2];
            }
        }
        v
    };
    let (pa, pb) = (axes(a), axes(b));
    let mut best = f64::INFINITY;
    for signs in [
        [1.0, 1.0, 1.0],
        [1.0, -1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, -1.0, 1.0],
    ] {
        // trace(Pa · (Pb S)ᵀ) = Σ_k s_k (column k of Pa) · (column k of Pb).
        let tr: f64 = (0..3)
            .map(|k| signs[k] * (0..3).map(|i| pa[i][k] * pb[i][k]).sum::<f64>())
            .sum();
        let angle = ((tr - 1.0) / 2.0).clamp(-1.0, 1.0).acos().to_degrees();
        best = best.min(angle);
    }
    best
}

fn det3(v: &[[f64; 3]; 3]) -> f64 {
    v[0][0] * (v[1][1] * v[2][2] - v[1][2] * v[2][1])
        - v[0][1] * (v[1][0] * v[2][2] - v[1][2] * v[2][0])
        + v[0][2] * (v[1][0] * v[2][1] - v[1][1] * v[2][0])
}

/// Jacobi eigendecomposition of a symmetric matrix: eigenvalues ascending,
/// eigenvectors as the matching columns.
fn jacobi<const N: usize>(mut a: [[f64; N]; N]) -> ([f64; N], [[f64; N]; N]) {
    let mut v = [[0.0; N]; N];
    for (i, row) in v.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    for _ in 0..100 {
        let mut off = 0.0;
        let mut diag = 0.0;
        for (p, row) in a.iter().enumerate() {
            diag += row[p] * row[p];
            off += row[p + 1..].iter().map(|x| x * x).sum::<f64>();
        }
        if off <= 1e-30 * diag || off == 0.0 {
            break;
        }
        for p in 0..N {
            for q in (p + 1)..N {
                if a[p][q] == 0.0 {
                    continue;
                }
                let th = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
                let t = 1.0f64.copysign(th) / (th.abs() + (th * th + 1.0).sqrt());
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for row in a.iter_mut() {
                    let (akp, akq) = (row[p], row[q]);
                    row[p] = c * akp - s * akq;
                    row[q] = s * akp + c * akq;
                }
                for k in 0..N {
                    let (apk, aqk) = (a[p][k], a[q][k]);
                    a[p][k] = c * apk - s * aqk;
                    a[q][k] = s * apk + c * aqk;
                }
                for row in v.iter_mut() {
                    let (vkp, vkq) = (row[p], row[q]);
                    row[p] = c * vkp - s * vkq;
                    row[q] = s * vkp + c * vkq;
                }
            }
        }
    }
    let mut idx: [usize; N] = std::array::from_fn(|i| i);
    idx.sort_by(|&i, &j| a[i][i].total_cmp(&a[j][j]));
    let vals = std::array::from_fn(|k| a[idx[k]][idx[k]]);
    let mut vecs = [[0.0; N]; N];
    for (k, &i) in idx.iter().enumerate() {
        for r in 0..N {
            vecs[r][k] = v[r][i];
        }
    }
    (vals, vecs)
}

/// The band operator shared by data and Green's functions: the digital
/// Butterworth band-pass's frequency response at the Green's functions'
/// rate, a cosine taper at 0.1–0.2 Hz above it, zero from that rate's
/// Nyquist frequency up. Causal but for the taper (whose impulse response
/// lasts seconds, where the band-pass is 10⁻⁴ of its peak).
struct BandOp {
    sos: Vec<Sos>,
    fs: f64,
    edges: [f64; 4],
}

impl BandOp {
    fn new(band: WBand, dt: f64) -> Option<Self> {
        let fs = 1.0 / dt;
        let sos = butter(W_FILTER_ORDER, Band::Bandpass(band.lo_hz, band.hi_hz), fs).ok()?;
        // No taper below the band: a zero-phase one would carry the
        // record's end back into the window, magnified by the instrument's
        // inverse at long periods; the band-pass's four zeros at DC already
        // outweigh the inverse's (velocity sensor and integration: three
        // poles there). Above it, an anti-alias taper for the grid.
        let edges = [0.0, 0.0, 0.1f64.min(0.2 * fs), 0.2f64.min(0.4 * fs)];
        Some(Self { sos, fs, edges })
    }

    fn at(&self, f: f64) -> Complex64 {
        if f >= 0.5 * self.fs {
            return Complex64::new(0.0, 0.0);
        }
        let w = cos_band(f, self.edges);
        if w == 0.0 {
            return Complex64::new(0.0, 0.0);
        }
        sos_response(&self.sos, f, self.fs) * w
    }
}

/// The isosceles triangle of half duration `h` centred on `tau` (unit
/// area), at `f` Hz: `sinc²(f h) e^(−i2πf tau)`.
fn stf(f: f64, tau: f64, h: f64) -> Complex64 {
    let x = PI * f * h;
    let sinc = if x.abs() < 1e-12 { 1.0 } else { x.sin() / x };
    Complex64::from_polar(sinc * sinc, -2.0 * PI * f * tau)
}

/// A channel that passed every check up to the processing.
struct Prepared {
    station: usize,
    channel: String,
    response: ChannelResponse,
    start: Epoch,
    fs: f64,
    counts: Vec<f64>,
    /// Samples before P (the baseline).
    baseline: usize,
    /// The window in Green's-function samples: first sample, count.
    j0: usize,
    n: usize,
    window: (Epoch, Epoch),
    /// Unit vector of the sensor along (up, north, east).
    along: [f64; 3],
}

/// A station's geometry.
struct Geometry {
    key: GfKey,
    delta: f64,
    az: f64,
    back_az: f64,
}

/// A station's FFT length and the spectra of its five deviatoric basis
/// seismograms (`[element][Z, N, E]`, band operator applied).
type StationSpectra = (usize, [[Vec<Complex64>; 3]; 5]);

/// A channel ready to invert: its W phase in the window and the spectra of
/// its five deviatoric basis seismograms (band operator applied).
struct Ready {
    prep: usize,
    d: Vec<f64>,
    spectra: [Vec<Complex64>; 5],
    m_gf: usize,
}

impl Ready {
    /// The five basis seismograms in the window for delay `tau` (half
    /// duration `tau`).
    fn basis(&self, prep: &Prepared, tau: f64, dt: f64) -> [Vec<f64>; 5] {
        let m = self.m_gf;
        let df = 1.0 / (m as f64 * dt);
        std::array::from_fn(|k| {
            let spec: Vec<Complex64> = self.spectra[k]
                .iter()
                .enumerate()
                .map(|(i, c)| c * stf(i as f64 * df, tau, tau))
                .collect();
            let full = irfft(&spec, m);
            full[prep.j0..prep.j0 + prep.n].to_vec()
        })
    }
}

/// A least-squares solution on a set of channels.
struct Solution {
    m: [f64; 5],
    misfit: f64,
    condition: f64,
    /// Per channel (same order as the set): ρ, ‖s − d‖², ‖d‖².
    rho: Vec<f64>,
}

/// The ground displacement through the band operator, m, of counts `x`
/// (from `start`, at `fs`) read every `dt` from the origin for `n` samples
/// from `j0`.
#[allow(clippy::too_many_arguments)]
fn w_trace(
    x: &[f64],
    start: Epoch,
    fs: f64,
    response: &dyn Fn(f64) -> Complex64,
    motion: GroundMotion,
    baseline: usize,
    op: &BandOp,
    origin: Epoch,
    dt: f64,
    j0: usize,
    n: usize,
) -> Vec<f64> {
    let len = x.len();
    let b = baseline.clamp(1, len);
    let mean = x[..b].iter().sum::<f64>() / b as f64;
    let mut y: Vec<f64> = x.iter().map(|v| v - mean).collect();
    qn_dsp::taper_seconds(&mut y, fs, W_TAPER_S);
    let m = next_pow2(4 * len);
    let mut spec = rfft(&y, m);
    // Shift by ε < one sample so that samples fall on origin + k / fs.
    let q = (start - origin) * fs;
    let k0 = q.floor();
    let eps = (q - k0) / fs;
    let steps = motion.power_of_s() - GroundMotion::Displacement.power_of_s();
    for (k, c) in spec.iter_mut().enumerate() {
        let f = k as f64 * fs / m as f64;
        let h = op.at(f);
        if h == Complex64::new(0.0, 0.0) {
            *c = Complex64::new(0.0, 0.0);
            continue;
        }
        let s = Complex64::new(0.0, 2.0 * PI * f);
        let mut v = *c / response(f) * h * Complex64::from_polar(1.0, -2.0 * PI * f * eps);
        for _ in 0..steps.max(0) {
            v /= s;
        }
        for _ in 0..(-steps).max(0) {
            v *= s;
        }
        *c = v;
    }
    let out = irfft(&spec, m);
    (0..n)
        .map(|i| {
            let pos = (j0 + i) as f64 * dt * fs - k0;
            let i0 = pos.floor();
            let w = pos - i0;
            let i0 = i0.max(0.0) as usize;
            let a = out.get(i0).copied().unwrap_or(0.0);
            if w < 1e-9 {
                a
            } else {
                let b = out.get(i0 + 1).copied().unwrap_or(a);
                (1.0 - w) * a + w * b
            }
        })
        .collect()
}

/// A broadband seismometer channel of a fitted component: its unit vector
/// along (up, north, east), or why not.
fn channel_ok(ch: &WChannel, components: WComponents) -> Result<[f64; 3], WSkipReason> {
    let code = ch.trace.nslc.cha.as_bytes();
    let (band, inst) = match code {
        [b, i, _] => (*b, *i),
        _ => {
            return Err(WSkipReason::WrongChannel(format!(
                "channel {}",
                ch.trace.nslc.cha
            )));
        }
    };
    if !matches!(band, b'B' | b'H' | b'M' | b'L') {
        return Err(WSkipReason::WrongChannel("not broadband".into()));
    }
    if !matches!(inst, b'H' | b'L') {
        return Err(WSkipReason::WrongChannel("not a seismometer".into()));
    }
    let (sd, cd) = ch.dip_deg.to_radians().sin_cos();
    let (sa, ca) = ch.azimuth_deg.to_radians().sin_cos();
    let along = [-sd, cd * ca, cd * sa];
    let vertical = sd.abs() > 0.9;
    let horizontal = sd.abs() < 0.1;
    match components {
        WComponents::Vertical if !vertical => Err(WSkipReason::WrongChannel("not vertical".into())),
        WComponents::All if !vertical && !horizontal => {
            Err(WSkipReason::WrongChannel("oblique".into()))
        }
        _ => Ok(along),
    }
}

/// Inverts the W phase of `stations` for the deviatoric moment tensor of
/// the event at `hypo`, starting from the passband of `prelim_mw`, with
/// Green's functions from `greens`.
pub fn invert_wphase(
    stations: &[WStation],
    hypo: &Hypocenter,
    prelim_mw: f64,
    greens: &dyn GreensProvider,
    cfg: &WphaseConfig,
) -> Result<WphaseResult, WphaseFailure> {
    invert_wphase_with(stations, hypo, prelim_mw, greens, cfg, &|_, _| {})
}

/// [`invert_wphase`], telling `progress` how many of the stations' Green's
/// functions have come (`done`, `total`): `(0, total)` before the first
/// is asked for, then once as each one comes (or fails). Nothing is told
/// when the inversion stops before it needs them.
pub fn invert_wphase_with(
    stations: &[WStation],
    hypo: &Hypocenter,
    prelim_mw: f64,
    greens: &dyn GreensProvider,
    cfg: &WphaseConfig,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<WphaseResult, WphaseFailure> {
    let dt = cfg.gf_dt_s;
    let mut skipped: Vec<WSkip> = Vec::new();
    let skip_station = |skipped: &mut Vec<WSkip>, s: &WStation, reason: WSkipReason| {
        skipped.push(WSkip {
            station: s.station.clone(),
            channel: None,
            reason,
        });
    };
    // Stage counts: in range with a P time, with a response, with records.
    let (mut n_range, mut n_resp) = (0usize, 0usize);
    let mut short_needs: Vec<Epoch> = Vec::new();
    let mut geometry: Vec<Option<Geometry>> = Vec::with_capacity(stations.len());
    let mut prepared: Vec<Prepared> = Vec::new();
    for (si, s) in stations.iter().enumerate() {
        let (key, delta, az, back_az) = cfg.greens_key(hypo, s.lat, s.lon);
        geometry.push(None);
        if !(delta >= cfg.distance_deg.0 && delta <= cfg.distance_deg.1) {
            skip_station(&mut skipped, s, WSkipReason::OutOfRange);
            continue;
        }
        let Some(tp) = s.tp else {
            skip_station(&mut skipped, s, WSkipReason::NoPTime);
            continue;
        };
        n_range += 1;
        let win = window(tp, delta);
        let span = required_span(tp, delta);
        let j0 = ((win.0 - hypo.time) / dt).ceil().max(0.0) as usize;
        let j1 = ((win.1 - hypo.time) / dt).floor().max(0.0) as usize;
        let mut any_resp = false;
        let mut need_short: Option<Epoch> = None;
        let before = prepared.len();
        for ch in &s.channels {
            let cha = ch.trace.nslc.cha.clone();
            let mut skip = |reason: WSkipReason| {
                skipped.push(WSkip {
                    station: s.station.clone(),
                    channel: Some(cha.clone()),
                    reason,
                });
            };
            let along = match channel_ok(ch, cfg.components) {
                Ok(a) => a,
                Err(r) => {
                    skip(r);
                    continue;
                }
            };
            let Some(resp) = ch.response.as_ref() else {
                skip(WSkipReason::NoResponse("no response".into()));
                continue;
            };
            if resp.paz.is_none() {
                skip(WSkipReason::NoResponse(NO_POLES_ZEROS.into()));
                continue;
            }
            if let Err(r) = instrument(resp) {
                skip(match r {
                    SkipReason::WrongBand(t) => WSkipReason::WrongChannel(t),
                    other => WSkipReason::NoResponse(other.describe()),
                });
                continue;
            }
            any_resp = true;
            let fs = ch.trace.rate;
            if !(fs.is_finite() && fs * dt >= 1.0 - 1e-9) {
                skip(WSkipReason::WrongChannel(format!("{fs} Hz")));
                continue;
            }
            match counts(&ch.trace, span.0, span.1, cfg.clip_counts) {
                Ok((start, x)) => {
                    let baseline = ((tp - start) * fs).floor().max(1.0) as usize;
                    prepared.push(Prepared {
                        station: si,
                        channel: cha.clone(),
                        response: resp.clone(),
                        start,
                        fs,
                        counts: x,
                        baseline,
                        j0,
                        n: j1.saturating_sub(j0) + 1,
                        window: win,
                        along,
                    });
                }
                Err(SkipReason::NoDataInWindow { need }) => {
                    need_short = Some(need_short.map_or(need, |n: f64| n.min(need)));
                    skip(WSkipReason::RecordTooShort { need });
                }
                Err(SkipReason::RecordStartsLate { need }) => {
                    skip(WSkipReason::RecordStartsLate { need })
                }
                Err(SkipReason::Gaps(n)) => skip(WSkipReason::Gaps(n)),
                Err(SkipReason::Clipped) => skip(WSkipReason::Clipped),
                Err(other) => skip(WSkipReason::NoResponse(other.describe())),
            }
        }
        if any_resp {
            n_resp += 1;
        }
        if prepared.len() > before {
            geometry[si] = Some(Geometry {
                key,
                delta,
                az,
                back_az,
            });
        } else if let Some(need) = need_short {
            short_needs.push(need);
        }
    }
    let need = cfg.min_stations.max(1);
    let fail = |reason: WphaseFailReason, skipped: Vec<WSkip>| WphaseFailure { reason, skipped };
    let n_records = geometry.iter().filter(|g| g.is_some()).count();
    if n_range < need {
        return Err(fail(
            WphaseFailReason::TooFewStations {
                have: n_range,
                need,
            },
            skipped,
        ));
    }
    if n_resp < need {
        return Err(fail(
            WphaseFailReason::NoResponse { have: n_resp, need },
            skipped,
        ));
    }
    if n_records < need {
        short_needs.sort_by(f64::total_cmp);
        if n_records + short_needs.len() >= need {
            return Err(fail(
                WphaseFailReason::RecordTooShort {
                    have: n_records,
                    need,
                    until: short_needs[need - n_records - 1],
                },
                skipped,
            ));
        }
        return Err(fail(
            WphaseFailReason::TooFewStations {
                have: n_records,
                need,
            },
            skipped,
        ));
    }

    // Green's functions, a few fetches at a time.
    let keys: Vec<(usize, GfKey)> = geometry
        .iter()
        .enumerate()
        .filter_map(|(i, g)| g.as_ref().map(|g| (i, g.key.clone())))
        .collect();
    let total = keys.len();
    let done = std::sync::atomic::AtomicUsize::new(0);
    progress(0, total);
    let fetch = || -> Vec<(usize, Result<WGreens, String>)> {
        keys.par_iter()
            .map(|(i, k)| {
                let gf = greens.greens(k);
                let n = done.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                progress(n, total);
                (*i, gf)
            })
            .collect()
    };
    let fetched = match rayon::ThreadPoolBuilder::new()
        .num_threads(cfg.fetch_threads.max(1))
        .build()
    {
        Ok(pool) => pool.install(fetch),
        Err(_) => fetch(),
    };
    let mut gfs: Vec<Option<WGreens>> = vec![None; stations.len()];
    let mut first_error: Option<String> = None;
    for (i, r) in fetched {
        let max_end = prepared
            .iter()
            .filter(|p| p.station == i)
            .map(|p| p.j0 + p.n)
            .max()
            .unwrap_or(0);
        match r {
            Ok(g) if g.len() >= max_end && (g.key.dt_s() - dt).abs() < 1e-9 => gfs[i] = Some(g),
            Ok(g) => {
                let e = format!(
                    "Green's functions of {} samples end before the window ({max_end})",
                    g.len()
                );
                first_error.get_or_insert(e.clone());
                skip_station(&mut skipped, &stations[i], WSkipReason::GreensFailed(e));
            }
            Err(e) => {
                first_error.get_or_insert(e.clone());
                skip_station(&mut skipped, &stations[i], WSkipReason::GreensFailed(e));
            }
        }
    }
    let n_gf = gfs.iter().filter(|g| g.is_some()).count();
    if n_gf < need {
        return Err(fail(
            WphaseFailReason::GreensFailed(first_error.unwrap_or_else(|| "none".into())),
            skipped,
        ));
    }
    prepared.retain(|p| gfs[p.station].is_some());

    let mut mw = prelim_mw;
    let mut band = passband(mw);
    let mut attempt = 0;
    loop {
        let r = invert_band(
            stations, hypo, &geometry, &gfs, &prepared, band, mw, cfg, &skipped,
        )?;
        let next = passband(r.mww);
        if attempt == 0 && next != band {
            attempt += 1;
            mw = r.mww;
            band = next;
            continue;
        }
        return Ok(r);
    }
}

/// One inversion in `band` (screening, centroid delay, screening again).
#[allow(clippy::too_many_arguments)]
fn invert_band(
    stations: &[WStation],
    hypo: &Hypocenter,
    geometry: &[Option<Geometry>],
    gfs: &[Option<WGreens>],
    prepared: &[Prepared],
    band: WBand,
    mw: f64,
    cfg: &WphaseConfig,
    skipped_before: &[WSkip],
) -> Result<WphaseResult, WphaseFailure> {
    let dt = cfg.gf_dt_s;
    let mut skipped = skipped_before.to_vec();
    let need = cfg.min_stations.max(1);
    let Some(op) = BandOp::new(band, dt) else {
        return Err(WphaseFailure {
            reason: WphaseFailReason::GreensFailed(format!("no band-pass {:?} at {dt} s", band)),
            skipped,
        });
    };
    // Basis spectra per station: [element][Z, N, E] with the operator.
    let station_spectra: Vec<Option<StationSpectra>> = gfs
        .par_iter()
        .zip(geometry.par_iter())
        .map(|(g, geo)| {
            let (g, geo) = (g.as_ref()?, geo.as_ref()?);
            let six = g.basis(geo.az, geo.back_az);
            let m = next_pow2(4 * g.len());
            let df = 1.0 / (m as f64 * dt);
            let opv: Vec<Complex64> = (0..=m / 2).map(|i| op.at(i as f64 * df)).collect();
            // Deviatoric: Mpp = −Mrr − Mtt.
            let dev = |k: usize, c: usize| -> Vec<f64> {
                match k {
                    0 => six[0][c]
                        .iter()
                        .zip(&six[2][c])
                        .map(|(a, b)| a - b)
                        .collect(),
                    1 => six[1][c]
                        .iter()
                        .zip(&six[2][c])
                        .map(|(a, b)| a - b)
                        .collect(),
                    _ => six[k + 1][c].clone(),
                }
            };
            let spectra = std::array::from_fn(|k| {
                std::array::from_fn(|c| {
                    let mut s = rfft(&dev(k, c), m);
                    for (v, h) in s.iter_mut().zip(&opv) {
                        *v *= h;
                    }
                    s
                })
            });
            Some((m, spectra))
        })
        .collect();
    // The data.
    let ready: Vec<Ready> = prepared
        .par_iter()
        .enumerate()
        .filter_map(|(pi, p)| {
            let (m_gf, spec) = station_spectra[p.station].as_ref()?;
            let (motion, response) = instrument(&p.response).ok()?;
            let d = w_trace(
                &p.counts, p.start, p.fs, &response, motion, p.baseline, &op, hypo.time, dt, p.j0,
                p.n,
            );
            let spectra = std::array::from_fn(|k| {
                (0..spec[k][0].len())
                    .map(|i| {
                        spec[k][0][i] * p.along[0]
                            + spec[k][1][i] * p.along[1]
                            + spec[k][2][i] * p.along[2]
                    })
                    .collect()
            });
            Some(Ready {
                prep: pi,
                d,
                spectra,
                m_gf: *m_gf,
            })
        })
        .collect();

    // Median screening on the peak-to-peak amplitudes.
    let p2p: Vec<f64> = ready
        .iter()
        .map(|r| {
            let (lo, hi) =
                r.d.iter()
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                        (lo.min(*v), hi.max(*v))
                    });
            hi - lo
        })
        .collect();
    let med = median(&p2p);
    let mut screened: Vec<usize> = Vec::new();
    for (i, r) in ready.iter().enumerate() {
        let ratio = p2p[i] / med;
        if med > 0.0 && ratio.is_finite() && (MEDIAN_SCREEN.0..=MEDIAN_SCREEN.1).contains(&ratio) {
            screened.push(i);
        } else {
            let p = &prepared[r.prep];
            skipped.push(WSkip {
                station: stations[p.station].station.clone(),
                channel: Some(p.channel.clone()),
                reason: WSkipReason::MedianScreen(ratio),
            });
        }
    }

    let n_sta = |set: &[usize]| -> usize {
        set.iter()
            .map(|&i| prepared[ready[i].prep].station)
            .collect::<BTreeSet<_>>()
            .len()
    };
    let too_few = |set: &[usize], skipped: Vec<WSkip>| WphaseFailure {
        reason: WphaseFailReason::TooFewStations {
            have: n_sta(set),
            need,
        },
        skipped,
    };
    if n_sta(&screened) < need {
        return Err(too_few(&screened, skipped));
    }

    let solve = |set: &[usize], tau: f64| -> Option<(Solution, Vec<[Vec<f64>; 5]>)> {
        let bases: Vec<[Vec<f64>; 5]> = set
            .par_iter()
            .map(|&i| ready[i].basis(&prepared[ready[i].prep], tau, dt))
            .collect();
        let mut a = [[0.0; 5]; 5];
        let mut r = [0.0; 5];
        for (b, &i) in bases.iter().zip(set) {
            let d = &ready[i].d;
            for k in 0..5 {
                r[k] += b[k].iter().zip(d).map(|(x, y)| x * y).sum::<f64>();
                for l in k..5 {
                    a[k][l] += b[k].iter().zip(&b[l]).map(|(x, y)| x * y).sum::<f64>();
                }
            }
        }
        for k in 0..5 {
            for l in 0..k {
                a[k][l] = a[l][k];
            }
        }
        let (vals, vecs) = jacobi(a);
        let top = vals[4];
        if !(top > 0.0 && top.is_finite()) {
            return None;
        }
        let mut m = [0.0; 5];
        for e in 0..5 {
            if vals[e] <= top * 1e-12 {
                continue;
            }
            let proj: f64 = (0..5).map(|k| vecs[k][e] * r[k]).sum::<f64>() / vals[e];
            for (k, mk) in m.iter_mut().enumerate() {
                *mk += proj * vecs[k][e];
            }
        }
        let condition = if vals[0] > 0.0 {
            top / vals[0]
        } else {
            f64::INFINITY
        };
        let (mut res_all, mut dd_all) = (0.0, 0.0);
        let rho = bases
            .iter()
            .zip(set)
            .map(|(b, &i)| {
                let d = &ready[i].d;
                let (mut res, mut ss) = (0.0, 0.0);
                for j in 0..d.len() {
                    let s: f64 = (0..5).map(|k| m[k] * b[k][j]).sum();
                    res += (s - d[j]) * (s - d[j]);
                    ss += s * s;
                    dd_all += d[j] * d[j];
                }
                res_all += res;
                if ss > 0.0 {
                    (res / ss).sqrt()
                } else {
                    f64::INFINITY
                }
            })
            .collect();
        let misfit = if dd_all > 0.0 {
            (res_all / dd_all).sqrt()
        } else {
            f64::INFINITY
        };
        Some((
            Solution {
                m,
                misfit,
                condition,
                rho,
            },
            bases,
        ))
    };

    // Misfit screening at `tau`, from `set`: ρmax 3, 2, 1, inverting again
    // after each.
    let screen = |set: &[usize], tau: f64, skipped: &mut Vec<WSkip>| -> Vec<usize> {
        let mut set = set.to_vec();
        for &rho_max in &MISFIT_SCREEN {
            let Some((sol, _)) = solve(&set, tau) else {
                break;
            };
            let keep: Vec<usize> = set
                .iter()
                .zip(&sol.rho)
                .filter(|(_, rho)| **rho <= rho_max)
                .map(|(&i, _)| i)
                .collect();
            if keep.len() == set.len() {
                continue;
            }
            if n_sta(&keep) < need {
                break;
            }
            for (&i, rho) in set.iter().zip(&sol.rho) {
                if *rho > rho_max {
                    let p = &prepared[ready[i].prep];
                    skipped.push(WSkip {
                        station: stations[p.station].station.clone(),
                        channel: Some(p.channel.clone()),
                        reason: WSkipReason::Misfit(*rho),
                    });
                }
            }
            set = keep;
        }
        set
    };

    // First guess of the delay from the preliminary moment.
    let hc0 = half_duration_s(crate::mwp::moment_of_mw(mw));
    let tau0 = (hc0 / TAU_STEP_S).round() * TAU_STEP_S;
    let mut scratch = Vec::new();
    let first = screen(&screened, tau0, &mut scratch);
    // The delay grid.
    let mut span = TAU_MIN_SPAN_S.max(TAU_SPAN_PER_HC * hc0).min(TAU_MAX_S);
    let mut best: Option<(f64, f64)> = None;
    let mut done = -TAU_STEP_S;
    loop {
        let mut tau = done + TAU_STEP_S;
        while tau <= span + 1e-9 {
            if let Some((sol, _)) = solve(&first, tau)
                && best.is_none_or(|(_, m)| sol.misfit < m)
            {
                best = Some((tau, sol.misfit));
            }
            tau += TAU_STEP_S;
        }
        done = span;
        match best {
            Some((t, _)) if t >= span - TAU_STEP_S - 1e-9 && span < TAU_MAX_S => {
                span = (2.0 * span).min(TAU_MAX_S);
            }
            _ => break,
        }
    }
    let Some((tau, _)) = best else {
        return Err(too_few(&first, skipped));
    };
    // Screening again at the delay, from the median-screened set.
    let used = screen(&screened, tau, &mut skipped);
    if n_sta(&used) < need {
        return Err(too_few(&used, skipped));
    }
    let Some((sol, _)) = solve(&used, tau) else {
        return Err(too_few(&used, skipped));
    };
    // Fits of every channel that reached the inversion.
    let fit_set: Vec<usize> = screened.clone();
    let Some((all, bases)) = solve_with(&fit_set, tau, &sol.m, &ready, prepared, dt) else {
        return Err(too_few(&used, skipped));
    };
    let used_set: BTreeSet<usize> = used.iter().copied().collect();
    let mut fits: Vec<WChannelFit> = fit_set
        .iter()
        .zip(bases)
        .zip(&all)
        .map(|((&i, syn), rho)| {
            let p = &prepared[ready[i].prep];
            let g = geometry[p.station].as_ref();
            WChannelFit {
                station: stations[p.station].station.clone(),
                channel: p.channel.clone(),
                distance_deg: g.map_or(f64::NAN, |g| g.delta),
                azimuth_deg: g.map_or(f64::NAN, |g| g.az),
                window: p.window,
                rho: *rho,
                obs: ready[i].d.clone(),
                syn,
                used: used_set.contains(&i),
            }
        })
        .collect();
    fits.sort_by(|a, b| a.distance_deg.total_cmp(&b.distance_deg));
    if sol.misfit.is_nan() || sol.misfit > cfg.max_misfit {
        return Err(WphaseFailure {
            reason: WphaseFailReason::PoorFit { misfit: sol.misfit },
            skipped,
        });
    }
    let [mrr, mtt, mrt, mrp, mtp] = sol.m;
    let mt_rtp = [mrr, mtt, -mrr - mtt, mrt, mrp, mtp];
    let mt = rtp_to_ned(mt_rtp);
    let (m0, dc, plane1, plane2) = decompose_mt(mt);
    let used_stations: BTreeSet<usize> = used
        .iter()
        .map(|&i| prepared[ready[i].prep].station)
        .collect();
    let azimuths: Vec<f64> = used_stations
        .iter()
        .filter_map(|&s| geometry[s].as_ref().map(|g| g.az))
        .collect();
    let window_end = used
        .iter()
        .map(|&i| prepared[ready[i].prep].window.1)
        .fold(f64::NEG_INFINITY, f64::max);
    Ok(WphaseResult {
        lat: hypo.lat,
        lon: hypo.lon,
        depth_km: cfg.inversion_depth_km(hypo.depth_km),
        mt,
        mt_rtp,
        m0,
        mww: mw_of_moment(m0),
        dc,
        plane1,
        plane2,
        misfit: sol.misfit,
        condition: sol.condition,
        tau_c_s: tau,
        half_duration_s: tau,
        band,
        components: cfg.components,
        n_stations: used_stations.len(),
        n_channels: used.len(),
        gap_deg: azimuthal_gap(&azimuths),
        dt_s: dt,
        fits,
        skipped,
        window_end,
        data_until: window_end + W_TAPER_S,
    })
}

/// ρ and the synthetics of tensor `m` on every channel of `set`.
fn solve_with(
    set: &[usize],
    tau: f64,
    m: &[f64; 5],
    ready: &[Ready],
    prepared: &[Prepared],
    dt: f64,
) -> Option<(Vec<f64>, Vec<Vec<f64>>)> {
    let mut rho = Vec::with_capacity(set.len());
    let mut syn = Vec::with_capacity(set.len());
    for &i in set {
        let r = ready.get(i)?;
        let b = r.basis(&prepared[r.prep], tau, dt);
        let s: Vec<f64> = (0..r.d.len())
            .map(|j| (0..5).map(|k| m[k] * b[k][j]).sum())
            .collect();
        let res: f64 = s.iter().zip(&r.d).map(|(a, b)| (a - b) * (a - b)).sum();
        let ss: f64 = s.iter().map(|a| a * a).sum();
        rho.push(if ss > 0.0 {
            (res / ss).sqrt()
        } else {
            f64::INFINITY
        });
        syn.push(s);
    }
    Some((rho, syn))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmt::double_couple;
    use crate::mwp::moment_of_mw;
    use crate::mwp::tests::{bb_paz, record};
    use qn_core::{Nslc, Paz, ResponseUnits};

    const T0: f64 = 1_000_000.0;
    /// The fixture's interval and length, s.
    const FIX_DT: f64 = 2.0;
    const FIX_LEN_S: f64 = 1300.0;
    /// The model P arrival the tests use at 45°, s after the origin.
    const TP_S: f64 = 480.0;

    /// Syngine's Green's functions at 45°, 30 km, every 2 s
    /// (`tests/fixtures/wphase/README.md`).
    fn fixture() -> WGreens {
        WGreens::from_bytes(include_bytes!(
            "../tests/fixtures/wphase/gf_prem_a_10s_d30000_x4500_t2000.qngf"
        ))
        .unwrap()
    }

    /// Serves one set of Green's functions, for its own key only.
    struct Fixed(WGreens);

    impl GreensProvider for Fixed {
        fn greens(&self, key: &GfKey) -> Result<WGreens, String> {
            if *key == self.0.key {
                Ok(self.0.clone())
            } else {
                Err(format!("no {key:?}"))
            }
        }
    }

    /// Serves none.
    struct Failing;

    impl GreensProvider for Failing {
        fn greens(&self, _: &GfKey) -> Result<WGreens, String> {
            Err("HTTP 503: Service Unavailable".into())
        }
    }

    fn hypo() -> Hypocenter {
        Hypocenter {
            time: T0,
            lat: 0.0,
            lon: 0.0,
            depth_km: 30.0,
        }
    }

    fn cfg(components: WComponents) -> WphaseConfig {
        WphaseConfig {
            components,
            gf_dt_s: FIX_DT,
            gf_length_s: FIX_LEN_S,
            ..WphaseConfig::default()
        }
    }

    /// Geographic coordinates of the point at geocentric distance 45°,
    /// azimuth `az`, from the source on the equator at longitude 0.
    fn ring(az: f64) -> (f64, f64) {
        let (d, a) = (45f64.to_radians(), az.to_radians());
        let lat = (d.sin() * a.cos()).asin();
        let lon = (a.sin() * d.sin()).atan2(d.cos());
        (geographic_lat(lat.to_degrees()), lon.to_degrees())
    }

    /// A deterministic generator in [0, 1).
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// Ground displacement `[Z, N, E]` (m) at `fs` for `secs` from
    /// `offset` s after the origin, of tensor `mt` (`[Mrr … Mtp]`) with
    /// delay and half duration `tau`, at azimuth `az` (back azimuth
    /// `back_az`): the Green's functions combined, the triangle applied, the
    /// motion after the windows tapered away (so the band-limited
    /// interpolation to `fs` does not ring), interpolated exactly.
    #[allow(clippy::too_many_arguments)]
    fn ground(
        gf: &WGreens,
        mt: [f64; 6],
        az: f64,
        back_az: f64,
        tau: f64,
        offset: f64,
        fs: f64,
        secs: f64,
    ) -> [Vec<f64>; 3] {
        let syn = gf.synthetic(mt, az, back_az);
        let dt = gf.key.dt_s();
        let l = gf.len();
        let m = next_pow2(4 * l);
        let up = (fs * dt).round() as usize;
        let big = m * up;
        std::array::from_fn(|c| {
            let mut spec = rfft(&syn[c], m);
            for (k, v) in spec.iter_mut().enumerate() {
                *v *= stf(k as f64 / (m as f64 * dt), tau, tau);
            }
            let mut u = irfft(&spec, m);
            u.truncate(l);
            let (q0, q1) = (1160.0, FIX_LEN_S);
            for (i, v) in u.iter_mut().enumerate() {
                let t = i as f64 * dt;
                if t >= q1 {
                    *v = 0.0;
                } else if t > q0 {
                    *v *= 0.5 * (1.0 + (PI * (t - q0) / (q1 - q0)).cos());
                }
            }
            let spec = rfft(&u, m);
            let mut fine = vec![Complex64::new(0.0, 0.0); big / 2 + 1];
            for (k, v) in spec.iter().enumerate() {
                let f = k as f64 / (m as f64 * dt);
                fine[k] = v * up as f64 * Complex64::from_polar(1.0, 2.0 * PI * f * offset);
            }
            let x = irfft(&fine, big);
            x[..(secs * fs) as usize].to_vec()
        })
    }

    /// Band-limited noise (1.5–15 mHz) of RMS about `rms`.
    fn noise(rng: &mut Lcg, rms: f64, fs: f64, n: usize, offset: f64) -> Vec<f64> {
        let waves: Vec<(f64, f64)> = (0..30)
            .map(|_| (0.0015 + 0.0135 * rng.next(), 2.0 * PI * rng.next()))
            .collect();
        let a = rms * (2.0 / waves.len() as f64).sqrt();
        (0..n)
            .map(|i| {
                let t = offset + i as f64 / fs;
                waves
                    .iter()
                    .map(|(f, p)| a * (2.0 * PI * f * t + p).sin())
                    .sum()
            })
            .collect()
    }

    fn response(paz: &Paz) -> ChannelResponse {
        ChannelResponse {
            sensitivity: paz.sensitivity,
            units: ResponseUnits::Velocity,
            paz: Some(paz.clone()),
        }
    }

    /// A station at azimuth `az` on the 45° ring recording `mt` (delay
    /// `tau`) at 20 Hz from `offset` s after the origin to 1300 s, Z, N and
    /// E through an STS-2-like sensor, with noise of `noise_frac` of the
    /// window's peak displacement.
    fn station(
        gf: &WGreens,
        name: &str,
        az: f64,
        mt: [f64; 6],
        tau: f64,
        noise_frac: f64,
        rng: &mut Lcg,
    ) -> WStation {
        let (lat, lon) = ring(az);
        let (_, a, back_az) = geocentric_geometry(0.0, 0.0, lat, lon);
        let (fs, offset) = (20.0, 0.025);
        let secs = FIX_LEN_S - 2.0;
        let u = ground(gf, mt, a, back_az, tau, offset, fs, secs);
        let paz = bb_paz();
        let orient = [("BHZ", 0.0, -90.0), ("BHN", 0.0, 0.0), ("BHE", 90.0, 0.0)];
        let channels = orient
            .iter()
            .zip(u)
            .map(|((cha, azimuth_deg, dip_deg), mut x)| {
                let (w0, w1) = (
                    ((TP_S - offset) * fs) as usize,
                    ((TP_S + 675.0 - offset) * fs) as usize,
                );
                let peak = x[w0..w1].iter().fold(0.0f64, |m, v| m.max(v.abs()));
                if noise_frac > 0.0 {
                    let n = noise(rng, noise_frac * peak, fs, x.len(), offset);
                    for (v, e) in x.iter_mut().zip(n) {
                        *v += e;
                    }
                }
                WChannel {
                    trace: Trace::new(
                        Nslc::new("XX", name, "00", cha),
                        T0 + offset,
                        fs,
                        record(&x, fs, &paz),
                    ),
                    response: Some(response(&paz)),
                    azimuth_deg: *azimuth_deg,
                    dip_deg: *dip_deg,
                }
            })
            .collect();
        WStation {
            station: StationId::new("XX", name),
            lat,
            lon,
            tp: Some(T0 + TP_S),
            channels,
        }
    }

    /// The source of the recovery tests: a thrust, Mw 7.27.
    fn source() -> (FocalPlane, f64) {
        (
            FocalPlane {
                strike: 30.0,
                dip: 40.0,
                rake: 95.0,
            },
            1e20,
        )
    }

    fn ring_stations(n: usize, mt: [f64; 6], tau: f64, noise_frac: f64) -> Vec<WStation> {
        let gf = fixture();
        let mut rng = Lcg(7);
        (0..n)
            .map(|i| {
                let az = 10.0 + 360.0 * i as f64 / n as f64;
                station(&gf, &format!("S{i:02}"), az, mt, tau, noise_frac, &mut rng)
            })
            .collect()
    }

    /// The smallest angle between `want` and either nodal plane of `r`.
    fn plane_error(r: &WphaseResult, want: FocalPlane) -> f64 {
        let d = |p: FocalPlane| {
            let ds = (p.strike - want.strike + 180.0).rem_euclid(360.0) - 180.0;
            let dr = (p.rake - want.rake + 180.0).rem_euclid(360.0) - 180.0;
            ds.abs().max((p.dip - want.dip).abs()).max(dr.abs())
        };
        d(r.plane1).min(d(r.plane2))
    }

    /// D12's passbands at their edges, H09's below 6.5; the window and the
    /// record by distance; D12's half duration (12 s at 10²⁷ dyne·cm).
    #[test]
    fn passbands_and_windows() {
        let b = |mw: f64| {
            let b = passband(mw);
            (b.lo_hz * 1e3, b.hi_hz * 1e3)
        };
        assert_eq!(b(9.1), (1.0, 5.0));
        assert_eq!(b(8.0), (1.0, 5.0));
        assert_eq!(b(7.99), (1.7, 6.7));
        assert_eq!(b(7.5), (1.7, 6.7));
        assert_eq!(b(7.49), (2.0, 8.3));
        assert_eq!(b(7.0), (2.0, 8.3));
        assert_eq!(b(6.99), (4.0, 10.0));
        assert_eq!(b(6.5), (4.0, 10.0));
        let low = b(6.49);
        assert!((low.0 - 6.6667).abs() < 1e-3 && (low.1 - 20.0).abs() < 1e-9);
        assert_eq!(b(5.0), low);
        assert_eq!(b(f64::NAN), (2.0, 8.3));
        // P to P + 15 s/°; the record from 300 s before P to 60 s after.
        assert_eq!(window(T0, 50.0), (T0, T0 + 750.0));
        assert_eq!(window(T0, 5.0), (T0, T0 + 75.0));
        assert_eq!(window(T0, 90.0), (T0, T0 + 1350.0));
        assert_eq!(required_span(T0, 90.0), (T0 - 300.0, T0 + 1410.0));
        assert!((half_duration_s(1e20) - 12.0).abs() < 1e-9);
        assert!((half_duration_s(moment_of_mw(9.0)) - 88.3).abs() < 0.1);
        // The inversion depth is held at 12 km at least.
        let c = WphaseConfig::default();
        assert_eq!(c.inversion_depth_km(4.4), 12.0);
        assert_eq!(c.inversion_depth_km(600.0), 600.0);
        let (key, d, _, _) = c.greens_key(&hypo(), 10.0, 40.0);
        assert_eq!(key.model, "prem_a_10s");
        assert_eq!(key.depth_m, 30_000);
        assert_eq!(key.distance_cdeg, (d * 100.0).round() as u32);
    }

    /// The combination of Syngine's Green's functions is Syngine's own
    /// synthetic: ZNE of `[1, −0.4, −0.6, 0.7, −0.3, 0.5]·10¹⁹ N·m` at 45°
    /// (azimuth 54.7°) to float precision.
    #[test]
    fn greens_match_syngine() {
        let gf = fixture();
        assert_eq!(gf.len(), 651);
        let lat_gc: f64 = 30.0;
        let lon = (45f64.to_radians().cos() / lat_gc.to_radians().cos())
            .acos()
            .to_degrees();
        let (d, az, back_az) = geocentric_geometry(0.0, 0.0, geographic_lat(lat_gc), lon);
        assert!((d - 45.0).abs() < 1e-9);
        let mine = gf.synthetic(
            [1.0e19, -0.4e19, -0.6e19, 0.7e19, -0.3e19, 0.5e19],
            az,
            back_az,
        );
        let csv = include_str!("../tests/fixtures/wphase/syngine_zne.csv");
        let rows: Vec<Vec<f64>> = csv
            .lines()
            .skip(1)
            .map(|l| l.split(',').map(|v| v.parse().unwrap()).collect())
            .collect();
        assert_eq!(rows.len(), 651);
        for c in 0..3 {
            let res: f64 = rows
                .iter()
                .enumerate()
                .map(|(i, r)| (mine[c][i] - r[c]).powi(2))
                .sum();
            let norm: f64 = rows.iter().map(|r| r[c] * r[c]).sum();
            assert!((res / norm).sqrt() < 1e-6, "component {c}");
        }
    }

    /// Records made from the same Green's functions and a known thrust
    /// (Mw 7.27, 12 s centroid delay and half duration, recorded through
    /// an STS-2-like response at 20 Hz from a sample 0.025 s off the
    /// Green's functions' grid) give it back: sixteen stations round the
    /// 45° ring, verticals only and all components; exact without noise
    /// (M0 to 0.2 %, 0.2°); with band-limited noise (1.5–15 mHz, RMS 0.3 %
    /// of the window's peak ground displacement: a misfit near 0.04) M0
    /// within 1 % and the double couple within a degree (Kagan angle), its
    /// planes' angles within 1.5°; the delay found on the grid.
    #[test]
    fn recovers_a_known_tensor() {
        let (plane, m0) = source();
        let mt = ned_to_rtp(double_couple(plane, m0));
        let tau = 12.0;
        // (noise, M0 tolerance, Kagan angle and plane-angle tolerances °)
        for (noise_frac, m0_tol, kagan_tol, plane_tol) in
            [(0.0, 2e-3, 0.2, 0.2), (0.003, 1e-2, 1.0, 1.5)]
        {
            let n = 16;
            let stations = ring_stations(n, mt, tau, noise_frac);
            for comps in [WComponents::Vertical, WComponents::All] {
                let r = invert_wphase(&stations, &hypo(), 7.2, &Fixed(fixture()), &cfg(comps))
                    .unwrap_or_else(|f| panic!("{:?} {:?}", f.reason, f.skipped));
                let what = format!(
                    "{comps:?}, noise {noise_frac}: M0 ratio {:.5} misfit {:.4} {:?} {:?} kagan {:.2}",
                    r.m0 / m0,
                    r.misfit,
                    r.plane1,
                    r.plane2,
                    kagan_angle(r.mt, double_couple(plane, m0))
                );
                if std::env::var_os("QN_DEBUG").is_some() {
                    for f in &r.fits {
                        let peak = f.obs.iter().fold(0.0f64, |m, v| m.max(v.abs()));
                        eprintln!(
                            "{comps:?} {noise_frac} {} {} rho {:.4} peak {:e} first {:e} last {:e} syn0 {:e}",
                            f.station.sta,
                            f.channel,
                            f.rho,
                            peak,
                            f.obs[0],
                            f.obs[f.obs.len() - 1],
                            f.syn[0]
                        );
                    }
                }
                assert!((r.m0 / m0 - 1.0).abs() < m0_tol, "M0 {what}");
                assert!(plane_error(&r, plane) < plane_tol, "planes {what}");
                assert!(
                    kagan_angle(r.mt, double_couple(plane, m0)) < kagan_tol,
                    "{what}"
                );
                assert_eq!(r.tau_c_s, tau, "{what}");
                assert!((r.mww - mw_of_moment(m0)).abs() < 0.01);
                assert!(r.dc > 0.97, "{what}");
                assert_eq!(r.band, passband(7.27));
                assert_eq!(r.n_stations, n);
                let per = if comps == WComponents::All { 3 } else { 1 };
                assert_eq!(r.n_channels, n * per, "{:?}", r.skipped);
                assert!(
                    r.misfit < if noise_frac > 0.0 { 0.2 } else { 0.01 },
                    "{what}"
                );
                assert_eq!(r.depth_km, 30.0);
                // The data needed reach P + 15 s/° × 45° plus the taper.
                assert!((r.window_end - (T0 + TP_S + 675.0)).abs() < 1e-9);
                assert!((r.data_until - r.window_end - W_TAPER_S).abs() < 1e-9);
                assert!(r.gap_deg <= 360.0 / n as f64 + 1e-6);
                let sol = r.to_solution();
                assert_eq!(
                    (sol.mw, sol.shift_s, sol.quality),
                    (r.mww, 12.0, if per == 3 { 'A' } else { 'B' })
                );
            }
        }
    }

    /// The Green's functions are counted as they come: `(0, n)` first, then
    /// up to `(n, n)`, one station each; nothing when the inversion stops
    /// before it needs them.
    #[test]
    fn greens_progress_counts_the_stations() {
        let (plane, m0) = source();
        let mt = ned_to_rtp(double_couple(plane, m0));
        let stations = ring_stations(6, mt, 8.0, 0.0);
        let c = cfg(WComponents::Vertical);
        let seen = std::sync::Mutex::new(Vec::new());
        let note = |done: usize, total: usize| seen.lock().unwrap().push((done, total));
        let r = invert_wphase_with(&stations, &hypo(), 7.2, &Fixed(fixture()), &c, &note);
        assert!(r.is_ok());
        let mut got = seen.lock().unwrap().clone();
        assert_eq!(got.first(), Some(&(0, 6)));
        got.sort();
        assert_eq!(got, (0..=6).map(|k| (k, 6)).collect::<Vec<_>>());
        seen.lock().unwrap().clear();
        let r = invert_wphase_with(&stations[..4], &hypo(), 7.2, &Fixed(fixture()), &c, &note);
        assert!(r.is_err());
        assert!(seen.lock().unwrap().is_empty());
    }

    /// The test kit's ring station and record: the W phase of a known
    /// tensor at 1 Hz, vertical only, inverted back.
    #[test]
    fn testkit_records_invert_back() {
        use testkit::{broadband_paz, ring_point, vertical_counts};
        let (plane, m0) = source();
        let mt = ned_to_rtp(double_couple(plane, m0));
        let gf = fixture();
        let paz = broadband_paz();
        let stations: Vec<WStation> = (0..8)
            .map(|i| {
                let az = 20.0 + 45.0 * i as f64;
                let (lat, lon) = ring_point(45.0, az);
                let (_, a, back_az) = geocentric_geometry(0.0, 0.0, lat, lon);
                let x = vertical_counts(&gf, mt, 12.0, a, back_az, 1.0, 1298.0, &paz, 1e-7);
                WStation {
                    station: StationId::new("XX", &format!("R{i}")),
                    lat,
                    lon,
                    tp: Some(T0 + TP_S),
                    channels: vec![WChannel {
                        trace: Trace::new(
                            Nslc::new("XX", &format!("R{i}"), "00", "LHZ"),
                            T0,
                            1.0,
                            x,
                        ),
                        response: Some(response(&paz)),
                        azimuth_deg: 0.0,
                        dip_deg: -90.0,
                    }],
                }
            })
            .collect();
        let r = invert_wphase(
            &stations,
            &hypo(),
            7.0,
            &Fixed(gf),
            &cfg(WComponents::Vertical),
        )
        .unwrap_or_else(|f| panic!("{:?} {:?}", f.reason, f.skipped));
        assert!((r.mww - mw_of_moment(m0)).abs() < 0.05, "{}", r.mww);
        assert!(kagan_angle(r.mt, double_couple(plane, m0)) < 10.0);
        assert_eq!(r.n_stations, 8);
    }

    /// A first passband from a wrong preliminary magnitude is replaced by
    /// Mww's.
    #[test]
    fn the_passband_follows_mww() {
        let (plane, m0) = source();
        let mt = ned_to_rtp(double_couple(plane, m0));
        let stations = ring_stations(8, mt, 10.0, 0.0);
        let r = invert_wphase(
            &stations,
            &hypo(),
            8.3,
            &Fixed(fixture()),
            &cfg(WComponents::Vertical),
        )
        .unwrap();
        assert_eq!(r.band, passband(7.27));
        assert!((r.m0 / m0 - 1.0).abs() < 2e-3);
    }

    fn reasons(skipped: &[WSkip]) -> Vec<&'static str> {
        let mut v: Vec<&'static str> = skipped.iter().map(|s| s.reason.code()).collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Too few stations, no poles and zeros, records too short (with when
    /// they will suffice), Green's functions unavailable, a poor fit; and
    /// per channel: out of range, accelerometers and short-period sensors,
    /// the median and misfit screenings.
    #[test]
    fn skip_reasons() {
        let (plane, m0) = source();
        let mt = ned_to_rtp(double_couple(plane, m0));
        let stations = ring_stations(6, mt, 8.0, 0.0);
        let gf = Fixed(fixture());
        let c = cfg(WComponents::Vertical);
        let run = |st: &[WStation], g: &dyn GreensProvider| invert_wphase(st, &hypo(), 7.2, g, &c);
        // Four stations.
        let f = run(&stations[..4], &gf).unwrap_err();
        assert_eq!(
            f.reason,
            WphaseFailReason::TooFewStations { have: 4, need: 5 }
        );
        assert_eq!(f.reason.code(), "too_few_stations");
        // No poles and zeros.
        let mut no_paz = stations.clone();
        for s in &mut no_paz[1..] {
            for ch in &mut s.channels {
                if let Some(r) = ch.response.as_mut() {
                    r.paz = None;
                }
            }
        }
        let f = run(&no_paz, &gf).unwrap_err();
        assert_eq!(f.reason, WphaseFailReason::NoResponse { have: 1, need: 5 });
        assert!(
            f.skipped
                .iter()
                .any(|s| s.reason == WSkipReason::NoResponse(NO_POLES_ZEROS.into()))
        );
        // Records ending 100 s before the window does (P + 675 s + 60 s):
        // enough of them at T0 + 1215 s.
        let mut short = stations.clone();
        for s in &mut short[2..] {
            for ch in &mut s.channels {
                let keep = ((T0 + TP_S + 575.0 - ch.trace.start) * ch.trace.rate) as usize;
                ch.trace.data.truncate(keep);
            }
        }
        let f = run(&short, &gf).unwrap_err();
        assert_eq!(
            f.reason,
            WphaseFailReason::RecordTooShort {
                have: 2,
                need: 5,
                until: T0 + TP_S + 675.0 + W_TAPER_S
            }
        );
        assert_eq!(reasons(&f.skipped), ["record_too_short", "wrong_band"]);
        // No Green's functions.
        let f = run(&stations, &Failing).unwrap_err();
        assert_eq!(
            f.reason,
            WphaseFailReason::GreensFailed("HTTP 503: Service Unavailable".into())
        );
        assert_eq!(f.reason.code(), "greens_failed");
        // Records that no tensor explains: band-limited noise alone.
        let mut rng = Lcg(3);
        let mixed: Vec<WStation> = stations[..5]
            .iter()
            .map(|s| {
                let mut s = s.clone();
                for ch in &mut s.channels {
                    let n = noise(&mut rng, 1e-5, ch.trace.rate, ch.trace.data.len(), 0.0);
                    ch.trace.data = record(&n, ch.trace.rate, &bb_paz());
                }
                s
            })
            .collect();
        let f = run(&mixed, &gf).unwrap_err();
        assert!(
            matches!(f.reason, WphaseFailReason::PoorFit { misfit } if misfit > MAX_MISFIT),
            "{:?}",
            f.reason
        );
        // Per channel: a station at 100°, an accelerometer and a
        // short-period sensor, a dead channel (median screening), a channel
        // of reversed polarity (misfit screening).
        let mut extra = ring_stations(7, mt, 8.0, 0.0);
        let mut far = extra[0].clone();
        far.station = StationId::new("XX", "FAR");
        far.lat = 0.0;
        far.lon = 100.0;
        extra.push(far);
        extra[1].channels[0].trace.nslc.cha = "HNZ".into();
        extra[2].channels[0].trace.nslc.cha = "SHZ".into();
        for v in &mut extra[3].channels[0].trace.data {
            *v *= 1e-3;
        }
        for v in &mut extra[4].channels[0].trace.data {
            *v = -*v;
        }
        let r = invert_wphase(&extra, &hypo(), 7.2, &gf, &cfg(WComponents::All)).unwrap();
        let why = |sta: &str, cha: Option<&str>| {
            r.skipped
                .iter()
                .filter(|s| s.station.sta == sta && s.channel.as_deref() == cha)
                .map(|s| s.reason.code())
                .collect::<Vec<_>>()
        };
        assert_eq!(why("FAR", None), ["out_of_range"]);
        assert_eq!(why("S01", Some("HNZ")), ["wrong_band"]);
        assert_eq!(why("S02", Some("SHZ")), ["wrong_band"]);
        assert_eq!(why("S03", Some("BHZ")), ["median_screen"]);
        assert_eq!(why("S04", Some("BHZ")), ["misfit_screen"]);
        assert_eq!(r.n_stations, 7);
        assert_eq!(r.n_channels, 7 * 3 - 4);
        assert!((r.m0 / m0 - 1.0).abs() < 5e-3, "{}", r.m0 / m0);
        // The fits: every channel past the median screening, nearest first.
        assert_eq!(r.fits.len(), 7 * 3 - 3);
        assert_eq!(r.fits.iter().filter(|f| !f.used).count(), 1);
        assert!(
            r.fits
                .iter()
                .all(|f| f.obs.len() == f.syn.len() && f.obs.len() == 338)
        );
    }

    /// Kagan angles: none to itself or its auxiliary plane, the strike's
    /// rotation for a vertical strike-slip, 90° to its opposite, 120° at
    /// most.
    #[test]
    fn kagan_angles() {
        let ss = |strike: f64| {
            double_couple(
                FocalPlane {
                    strike,
                    dip: 90.0,
                    rake: 0.0,
                },
                1e19,
            )
        };
        assert!(kagan_angle(ss(10.0), ss(10.0)) < 1e-6);
        assert!((kagan_angle(ss(10.0), ss(40.0)) - 30.0).abs() < 1e-6);
        let thrust = FocalPlane {
            strike: 30.0,
            dip: 40.0,
            rake: 95.0,
        };
        let a = double_couple(thrust, 1e20);
        let aux = double_couple(crate::cmt::auxiliary_plane(thrust), 3e20);
        assert!(kagan_angle(a, aux) < 1e-6);
        let neg = a.map(|v| -v);
        assert!((kagan_angle(a, neg) - 90.0).abs() < 1e-6);
        let mut rng = Lcg(11);
        for _ in 0..50 {
            let p = |r: &mut Lcg| FocalPlane {
                strike: 360.0 * r.next(),
                dip: 90.0 * r.next(),
                rake: 360.0 * r.next() - 180.0,
            };
            let k = kagan_angle(
                double_couple(p(&mut rng), 1.0),
                double_couple(p(&mut rng), 1.0),
            );
            assert!((0.0..=120.0 + 1e-9).contains(&k), "{k}");
        }
    }

    /// `[Mrr … Mtp]` and NED round trip; GCMT's convention (θ south).
    #[test]
    fn tensor_orders() {
        let rtp = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        assert_eq!(rtp_to_ned(rtp), [2.0, 3.0, 1.0, -6.0, 4.0, -5.0]);
        assert_eq!(ned_to_rtp(rtp_to_ned(rtp)), rtp);
    }
}
