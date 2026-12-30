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
//! | Green's functions | PREM (anisotropic, 10 s; IRIS Syngine `prem_a_10s`), 1 s, from the origin to 2400 s ([`W_GF_MODEL`]), read off synthetics of many stations at a time ([`greens`]) | D12/H09 use PREM normal-mode sums; 1 sps as H09 |
//! | Mww | `(2/3)(log10 M0 − 9.1)`, M0 (N·m) the best double couple's, `(|λmax| + |λmin|)/2` of the deviatoric tensor, as GCMT | Kanamori (1977), Hanks & Kanamori (1979) |
//! | fewest stations | 5 ([`MIN_STATIONS`]) | H09 ("inversions with five stations above acceptable signal-to-noise ratios") |
//! | centroid depth | the inversion depth at the hypocentre ± 50 km every 10 km (± 100 km every 20 km from 300 km down), 12–700 km (12 km standing in for the steps above it when no depth is left within half a step), extended by its half-width while the least misfit lies on its edge (at most 3 times) ([`depth_grid`]); at each depth the channels the hypocentre's inversion kept, with its own delay search; the least global misfit wins and the whole inversion runs again there | D12 §3.5 (the centroid grid search after the delay's); EOST W-phase package `wp_grid_search.py`, `wpinversion_gs.c` (`DDEP` 50 km round the initial depth, the grid extended at its edge, the delay held from its own search) |
//!
//! **What is not done**: D12's noise screening (3 hours of pre-event
//! noise against the NHNM — the misfit screening rejects noisy channels
//! instead), the preliminary amplitude magnitude Mw-wprel (the caller's
//! preliminary magnitude picks the first passband), and the centroid's
//! horizontal position (D12's OL3): the moment tensor is inverted at the
//! catalogue epicentre. Its depth is searched (above), never shallower
//! than [`MIN_CENTROID_DEPTH_KM`] (D12 §3.5's shallowest centroid), where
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
    GF_COMPONENTS, GfKey, GreensAnswer, GreensCache, GreensError, GreensFetch, GreensProvider,
    PROBE_TENSOR, WGreens, geocentric_geometry, geocentric_lat, geographic_lat,
};

use std::collections::{BTreeMap, BTreeSet};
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
/// The centroid-depth grid ([`depth_grid`]): the inversion depth at the
/// hypocentre ± this, km (the EOST W-phase package's `DDEP`, D12's
/// implementation) …
pub const DEPTH_SEARCH_HALF_KM: f64 = 50.0;
/// … in steps of this, km (a coarse grid: the W phase's Mww and mechanism
/// change little within 10 km at 100–1000 s; EOST samples its Green's
/// function depths likewise, one in two) …
pub const DEPTH_SEARCH_STEP_KM: f64 = 10.0;
/// … both doubled from this depth down, km (an intermediate or deep focus,
/// whose centroid the misfit pins less sharply) …
pub const DEEP_FOCUS_KM: f64 = 300.0;
/// … and extended by its half-width while the least misfit lies on its
/// edge, at most this many times (EOST extends likewise) …
pub const DEPTH_SEARCH_EXTENSIONS: usize = 3;
/// … never deeper than this, km (Syngine's `prem_a_10s` deepest source).
pub const MAX_CENTROID_DEPTH_KM: f64 = 700.0;

/// dyne·cm per N·m.
const DYNE_CM_PER_NM: f64 = 1e7;
/// A sensor whose axis has less than this of a horizontal one, the precision of
/// Syngine's samples, is upright and needs the vertical Green's functions only.
const UPRIGHT: f64 = 1e-7;
/// Stations whose Green's functions one request asks for: enough that asking
/// takes little of its time, few enough that the progress moves and a cancelled
/// job ends soon.
const GF_BATCH: usize = 16;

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
    /// Fetch Green's functions with at most this many requests at a time.
    pub fetch_threads: usize,
    /// Search the centroid depth round the hypocentre's ([`depth_grid`]).
    pub depth_search: bool,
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
            fetch_threads: 3,
            depth_search: true,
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

/// One depth of the centroid-depth search: the global misfit there of the
/// channels the inversion at the hypocentre's depth used, at the best
/// centroid delay there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WDepthTrial {
    /// km.
    pub depth_km: f64,
    pub misfit: f64,
    /// s.
    pub tau_c_s: f64,
}

/// What [`invert_wphase_with`] is counting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WStage {
    /// The Green's functions at the hypocentre's depth, one per station.
    Greens,
    /// Those of the centroid-depth search, one per station and depth; the
    /// total grows when the grid is extended.
    Centroid,
}

/// An Mww and its moment tensor.
#[derive(Clone, Debug, PartialEq)]
pub struct WphaseResult {
    /// Epicentre (degrees) and the centroid depth, the inversion's (km).
    pub lat: f64,
    pub lon: f64,
    pub depth_km: f64,
    /// The inversion depth at the hypocentre, round which the centroid
    /// depth was searched, km.
    pub hypo_depth_km: f64,
    /// Every depth the search tried, shallowest first; empty without the
    /// search.
    pub depth_trials: Vec<WDepthTrial>,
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
                let (rows_before_q, rows_from_q) = a.split_at_mut(q);
                let row_p = &mut rows_before_q[p];
                let row_q = &mut rows_from_q[0];
                for (apk, aqk) in row_p.iter_mut().zip(row_q.iter_mut()) {
                    let (old_p, old_q) = (*apk, *aqk);
                    *apk = c * old_p - s * old_q;
                    *aqk = s * old_p + c * old_q;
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
/// rate, a cosine taper at 0.1–0.2 Hz above it (lower where that rate's
/// Nyquist frequency needs it). Causal but for the taper (whose impulse
/// response lasts seconds, where the band-pass is 10⁻⁴ of its peak).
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

    /// The operator at 0, `df`, 2 `df`, … as far as it is not zero.
    fn gains(&self, df: f64) -> Vec<Complex64> {
        (0..)
            .map(|k| f64::from(k) * df)
            .take_while(|f| *f < self.edges[3])
            .map(|f| self.at(f))
            .collect()
    }

    fn at(&self, f: f64) -> Complex64 {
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
/// seismograms (`[element][Z, N, E]`, band operator applied, as far as it
/// is not zero; N and E empty where all its sensors are upright).
type StationSpectra = (usize, [[Vec<Complex64>; 3]; 5]);

/// A channel ready to invert: its W phase in the window and the spectra of
/// its five deviatoric basis seismograms (band operator applied, as far as
/// it is not zero).
struct Ready {
    prep: usize,
    d: Vec<f64>,
    spectra: [Vec<Complex64>; 5],
    m_gf: usize,
}

impl Ready {
    /// The five basis seismograms in the window for the source time
    /// function `stf` ([`stf_spectra`]).
    fn basis(&self, prep: &Prepared, stf: &StfSpectra) -> Basis {
        let stf = &stf[&self.m_gf];
        self.spectra.each_ref().map(|spectrum| {
            let spec: Vec<Complex64> = spectrum.iter().zip(stf).map(|(c, s)| c * s).collect();
            let full = irfft(&spec, self.m_gf);
            full[prep.j0..prep.j0 + prep.n].to_vec()
        })
    }

    /// The channel's fit by tensor `m`, from its [`basis`](Self::basis).
    fn fit(&self, basis: &Basis, m: &[f64; 5]) -> ChannelFit {
        let syn: Vec<f64> = (0..self.d.len())
            .map(|j| (0..5).map(|k| m[k] * basis[k][j]).sum())
            .collect();
        let res: f64 = syn
            .iter()
            .zip(&self.d)
            .map(|(s, d)| (s - d) * (s - d))
            .sum();
        let ss = dot(&syn, &syn);
        let rho = if ss > 0.0 {
            (res / ss).sqrt()
        } else {
            f64::INFINITY
        };
        ChannelFit { syn, res, rho }
    }
}

/// A channel's five deviatoric basis seismograms in its window.
type Basis = [Vec<f64>; 5];

/// How a tensor and a channel agree: the synthetic `s`, `‖s − d‖²` and
/// `ρ = ‖s − d‖ / ‖s‖`.
struct ChannelFit {
    syn: Vec<f64>,
    res: f64,
    rho: f64,
}

/// A source time function's spectrum by FFT length.
type StfSpectra = BTreeMap<usize, Vec<Complex64>>;

/// The spectrum of the triangle of delay and half duration `tau` at the bins
/// of the channels `set`: every station has the same one.
fn stf_spectra(set: &[usize], tau: f64, ready: &[Ready], dt: f64) -> StfSpectra {
    let mut out = StfSpectra::new();
    for &i in set {
        let (m, bins) = (ready[i].m_gf, ready[i].spectra[0].len());
        out.entry(m).or_insert_with(|| {
            let df = 1.0 / (m as f64 * dt);
            (0..bins).map(|k| stf(k as f64 * df, tau, tau)).collect()
        });
    }
    out
}

/// A least-squares solution on a set of channels.
struct Solution {
    m: [f64; 5],
    misfit: f64,
    condition: f64,
    /// ρ per channel, in the set's order.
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
    let df = fs / m as f64;
    let gains = op.gains(df);
    spec.truncate(gains.len());
    for (k, (c, h)) in spec.iter_mut().zip(gains).enumerate() {
        let f = k as f64 * df;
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
    // The cosine of 90° is not quite 0 in floating point.
    let cd = if cd.abs() < UPRIGHT { 0.0 } else { cd };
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
    invert_wphase_with(stations, hypo, prelim_mw, greens, cfg, &|_, _, _| {})
}

/// [`invert_wphase`], telling `progress` how many of the Green's functions
/// have come (`stage`, `done`, `total`): those of the stations at the
/// hypocentre's depth ([`WStage::Greens`]), `(0, total)` before the first
/// is asked for, then once as each one comes (or fails); then those of the
/// centroid-depth search ([`WStage::Centroid`]), told alike, the total
/// told again whenever the grid grows. Nothing is told when the inversion
/// stops before it needs them.
pub fn invert_wphase_with(
    stations: &[WStation],
    hypo: &Hypocenter,
    prelim_mw: f64,
    greens: &dyn GreensProvider,
    cfg: &WphaseConfig,
    progress: &(dyn Fn(WStage, usize, usize) + Sync),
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
            if let Err(r) = instrument(Some(resp)) {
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
            let upright = |p: &Prepared| p.along[1] == 0.0 && p.along[2] == 0.0;
            geometry[si] = Some(Geometry {
                key: GfKey {
                    vertical_only: prepared[before..].iter().all(upright),
                    ..key
                },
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

    // Green's functions, a few requests at a time.
    let line = FetchLine::new(greens, cfg.fetch_threads);
    let keys: Vec<(usize, GfKey)> = geometry
        .iter()
        .enumerate()
        .filter_map(|(i, g)| g.as_ref().map(|g| (i, g.key.clone())))
        .collect();
    let total = keys.len();
    let done = std::sync::atomic::AtomicUsize::new(0);
    progress(WStage::Greens, 0, total);
    let fetched = line.fetch(&keys, &|| {
        let n = done.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        progress(WStage::Greens, n, total);
    });
    let mut gfs: Vec<Option<WGreens>> = vec![None; stations.len()];
    let mut first_error: Option<String> = None;
    for (i, r) in fetched {
        match r.and_then(|g| covering(g, i, &prepared, dt)) {
            Ok(g) => gfs[i] = Some(g),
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
    let (r0, used0) = loop {
        let (r, used) = invert_band(
            stations, hypo, &geometry, &gfs, &prepared, band, mw, cfg, &skipped,
        )?;
        let next = passband(r.mww);
        if attempt == 0 && next != band {
            attempt += 1;
            mw = r.mww;
            band = next;
            continue;
        }
        break (r, used);
    };
    if !cfg.depth_search {
        return Ok(r0);
    }
    Ok(centroid_depth(
        &DepthSearch {
            stations,
            hypo,
            geometry: &geometry,
            prepared: &prepared,
            line: &line,
            cfg,
            progress,
            skipped: &skipped,
        },
        &gfs,
        r0,
        &used0,
    ))
}

/// `g` when it is sampled every `dt` and reaches the end of station `si`'s
/// windows, else why not.
fn covering(g: WGreens, si: usize, prepared: &[Prepared], dt: f64) -> GreensAnswer {
    let max_end = prepared
        .iter()
        .filter(|p| p.station == si)
        .map(|p| p.j0 + p.n)
        .max()
        .unwrap_or(0);
    if g.len() >= max_end && (g.key.dt_s() - dt).abs() < 1e-9 {
        Ok(g)
    } else {
        Err(format!(
            "Green's functions of {} samples end before the window ({max_end})",
            g.len()
        ))
    }
}

/// What stays the same through the centroid-depth search.
struct DepthSearch<'a> {
    stations: &'a [WStation],
    hypo: &'a Hypocenter,
    geometry: &'a [Option<Geometry>],
    prepared: &'a [Prepared],
    line: &'a FetchLine<'a>,
    cfg: &'a WphaseConfig,
    progress: &'a (dyn Fn(WStage, usize, usize) + Sync),
    skipped: &'a [WSkip],
}

impl DepthSearch<'_> {
    /// The Green's functions of `sta` (station indices) at depth `z`,
    /// ticked on `count` as they come (the caller grew its total), by
    /// station; `None` where they could not be had (or are too short for the
    /// station's windows).
    fn fetch(&self, z: f64, sta: &BTreeSet<usize>, count: &Counter) -> Vec<Option<WGreens>> {
        let dt = self.cfg.gf_dt_s;
        let asks: Vec<(usize, GfKey)> = sta
            .iter()
            .filter_map(|&si| Some((si, self.geometry[si].as_ref()?.key.at_depth(z))))
            .collect();
        let mut out = vec![None; self.stations.len()];
        for (si, gf) in self.line.fetch(&asks, &|| count.tick(self.progress)) {
            out[si] = gf.and_then(|g| covering(g, si, self.prepared, dt)).ok();
        }
        out
    }

    /// [`fetch`](Self::fetch) at each of `depths`, the next one asked for
    /// while the last is on its way; `found` gets each with its place in
    /// `depths` as it is whole, on the calling thread.
    fn fetch_each(
        &self,
        depths: &[f64],
        sta: &BTreeSet<usize>,
        count: &Counter,
        mut found: impl FnMut(usize, Vec<Option<WGreens>>),
    ) {
        // One waits at most: more would only be held.
        let (give, take) = std::sync::mpsc::sync_channel(1);
        std::thread::scope(|scope| {
            scope.spawn(move || {
                self.line.install(|| {
                    let each = depths.par_iter().enumerate().with_max_len(1);
                    each.for_each(|(i, &z)| {
                        // Nobody takes it once the search has stopped.
                        let _ = give.send((i, self.fetch(z, sta, count)));
                    });
                });
            });
            for (i, gfs) in take {
                found(i, gfs);
            }
        });
    }
}

/// The requests for Green's functions, a few at a time.
struct FetchLine<'a> {
    greens: &'a dyn GreensProvider,
    pool: Option<rayon::ThreadPool>,
}

impl<'a> FetchLine<'a> {
    fn new(greens: &'a dyn GreensProvider, requests: usize) -> Self {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(requests.max(1))
            .build();
        Self {
            greens,
            pool: pool.ok(),
        }
    }

    fn install<R: Send>(&self, f: impl FnOnce() -> R + Send) -> R {
        match &self.pool {
            Some(pool) => pool.install(f),
            None => f(),
        }
    }

    /// The Green's functions of each `(station, key)` of `asks`, in the
    /// stations' order: each distinct key asked for once, [`GF_BATCH`] in a
    /// request; `tick` is called once per station as its key's answer comes.
    fn fetch(
        &self,
        asks: &[(usize, GfKey)],
        tick: &(dyn Fn() + Sync),
    ) -> Vec<(usize, GreensAnswer)> {
        let mut by_key: BTreeMap<&GfKey, Vec<usize>> = BTreeMap::new();
        for (si, key) in asks {
            by_key.entry(key).or_default().push(*si);
        }
        let keys: Vec<GfKey> = by_key.keys().map(|key| (*key).clone()).collect();
        let batches: Vec<&[GfKey]> = keys
            .chunk_by(|a, b| a.same_request(b))
            .flat_map(|keys| keys.chunks(GF_BATCH))
            .collect();
        let answer = |keys: &[GfKey]| -> Vec<(usize, GreensAnswer)> {
            let mut out = Vec::new();
            for (key, gf) in keys.iter().zip(self.greens.greens_batch(keys)) {
                for &si in &by_key[key] {
                    tick();
                    out.push((si, gf.clone()));
                }
            }
            out
        };
        let mut got: Vec<_> = self.install(|| {
            let each = batches.par_iter().with_max_len(1);
            each.flat_map_iter(|keys| answer(keys)).collect()
        });
        got.sort_by_key(|a| a.0);
        got
    }
}

/// The centroid-depth search's Green's-function count, `(done, total)`,
/// told as [`WStage::Centroid`].
#[derive(Default)]
struct Counter {
    done: std::sync::atomic::AtomicUsize,
    total: std::sync::atomic::AtomicUsize,
}

impl Counter {
    fn grow(&self, more: usize, progress: &(dyn Fn(WStage, usize, usize) + Sync)) {
        use std::sync::atomic::Ordering::SeqCst;
        let total = self.total.fetch_add(more, SeqCst) + more;
        progress(WStage::Centroid, self.done.load(SeqCst), total);
    }

    fn tick(&self, progress: &(dyn Fn(WStage, usize, usize) + Sync)) {
        use std::sync::atomic::Ordering::SeqCst;
        let done = self.done.fetch_add(1, SeqCst) + 1;
        progress(WStage::Centroid, done, self.total.load(SeqCst));
    }
}

/// The half-width and step of the centroid-depth grid round an inversion
/// depth `z0`, km.
fn depth_steps(z0: f64) -> (f64, f64) {
    if z0 >= DEEP_FOCUS_KM {
        (2.0 * DEPTH_SEARCH_HALF_KM, 2.0 * DEPTH_SEARCH_STEP_KM)
    } else {
        (DEPTH_SEARCH_HALF_KM, DEPTH_SEARCH_STEP_KM)
    }
}

/// The centroid depths first tried round an inversion depth `z0`, km:
/// `z0` and every step from it within the half-width ([`DEPTH_SEARCH_HALF_KM`]
/// and [`DEPTH_SEARCH_STEP_KM`], both doubled from [`DEEP_FOCUS_KM`] down),
/// none deeper than [`MAX_CENTROID_DEPTH_KM`] nor shallower than `min_km`,
/// which takes the place of the steps above it when the shallowest left
/// is more than half a step deeper ([`floored`]); shallowest first.
pub fn depth_grid(z0: f64, min_km: f64) -> Vec<f64> {
    let (half, step) = depth_steps(z0);
    let n = (half / step).round() as i32;
    floored(
        (-n..=n).map(|k| z0 + f64::from(k) * step),
        f64::INFINITY,
        min_km,
        step,
    )
}

/// `depths` without those deeper than [`MAX_CENTROID_DEPTH_KM`] or
/// shallower than `min_km`, sorted; where some were shallower, `min_km`
/// too unless a depth within half a `step` of it is left or is `tried`
/// (the shallowest depth already tried).
fn floored(depths: impl Iterator<Item = f64>, tried: f64, min_km: f64, step: f64) -> Vec<f64> {
    let mut out: Vec<f64> = depths
        .filter(|z| *z <= MAX_CENTROID_DEPTH_KM + 1e-9)
        .collect();
    let cut = out.iter().any(|z| *z < min_km - 1e-9);
    out.retain(|z| *z >= min_km - 1e-9);
    out.sort_by(f64::total_cmp);
    let shallowest = out.first().copied().unwrap_or(f64::INFINITY).min(tried);
    if cut && shallowest > min_km + 0.5 * step + 1e-9 {
        out.insert(0, min_km);
    }
    out
}

/// The W phase's centroid depth (D12 §3.5; the EOST W-phase package's
/// `grid_search_xyz`): the channels `used0` that the inversion `r0` at the
/// hypocentre's depth kept, in its passband, inverted again at each depth
/// of [`depth_grid`] with the centroid-delay search; the grid extended by
/// its half-width while the least misfit lies on its edge (at most
/// [`DEPTH_SEARCH_EXTENSIONS`] times); then the whole inversion
/// (screening, delay) at the depth of least misfit. `r0` itself when that
/// is the hypocentre's depth or when the inversion there fails. Every
/// depth tried is in [`WphaseResult::depth_trials`].
fn centroid_depth(
    fx: &DepthSearch,
    gfs0: &[Option<WGreens>],
    r0: WphaseResult,
    used0: &[usize],
) -> WphaseResult {
    let cfg = fx.cfg;
    let dt = cfg.gf_dt_s;
    let z0 = r0.depth_km;
    let Some(op) = BandOp::new(r0.band, dt) else {
        return r0;
    };
    let data: Vec<(usize, Vec<f64>)> = used0
        .par_iter()
        .filter_map(|&pi| Some((pi, w_data(&fx.prepared[pi], &op, fx.hypo, dt)?)))
        .collect();
    let used_sta: BTreeSet<usize> = used0.iter().map(|&pi| fx.prepared[pi].station).collect();
    let hc0 = half_duration_s(r0.m0);
    // The misfit of the channels used, with the stations' Green's
    // functions `gfs`, at the best delay.
    let trial = |z: f64, gfs: &[Option<WGreens>]| -> Option<WDepthTrial> {
        let spectra = station_spectra(gfs, fx.geometry, &op, dt);
        let ready = data
            .par_iter()
            .map(|(pi, d)| {
                let p = &fx.prepared[*pi];
                Some(make_ready(*pi, p, d.clone(), spectra[p.station].as_ref()?))
            })
            .collect::<Option<Vec<Ready>>>()?;
        let set: Vec<usize> = (0..ready.len()).collect();
        let (tau, misfit) = tau_search(&set, hc0, &ready, fx.prepared, dt)?;
        misfit.is_finite().then_some(WDepthTrial {
            depth_km: z,
            misfit,
            tau_c_s: tau,
        })
    };
    let mut only_used: Vec<Option<WGreens>> = vec![None; gfs0.len()];
    for &si in &used_sta {
        only_used[si] = gfs0[si].clone();
    }
    let Some(first) = trial(z0, &only_used) else {
        return r0;
    };
    // The depth of least misfit so far, its misfit, its place in the order of
    // trying and its Green's functions (`None`: the hypocentre's). Of equal
    // misfits the first in that order wins, whichever came first.
    let (mut best, mut best_misfit, mut best_place) = (z0, first.misfit, 0);
    let mut best_gfs: Option<Vec<Option<WGreens>>> = None;
    let mut trials = vec![first];
    let count = Counter::default();
    let (half, step) = depth_steps(z0);
    let mut next: Vec<f64> = depth_grid(z0, cfg.min_depth_km)
        .into_iter()
        .filter(|z| (z - z0).abs() > 1e-9)
        .collect();
    let mut extensions = 0;
    let (mut shallowest, mut deepest) = (z0, z0);
    let mut tried = 1;
    while !next.is_empty() {
        count.grow(next.len() * used_sta.len(), fx.progress);
        fx.fetch_each(&next, &used_sta, &count, |i, gfs| {
            let Some(t) = trial(next[i], &gfs) else {
                return;
            };
            trials.push(t);
            let place = tried + i;
            if t.misfit < best_misfit || (t.misfit == best_misfit && place < best_place) {
                (best, best_misfit, best_place) = (t.depth_km, t.misfit, place);
                best_gfs = Some(gfs);
            }
        });
        tried += next.len();
        shallowest = next.iter().copied().fold(shallowest, f64::min);
        deepest = next.iter().copied().fold(deepest, f64::max);
        // Extended where the least misfit lies on the edge of the depths
        // asked (not where those depths gave nothing).
        next = Vec::new();
        if extensions < DEPTH_SEARCH_EXTENSIONS {
            let n = (half / step).round() as i32;
            if best >= deepest - 1e-9 && deepest < MAX_CENTROID_DEPTH_KM - 1e-9 {
                next = (1..=n)
                    .map(|k| deepest + f64::from(k) * step)
                    .filter(|z| *z <= MAX_CENTROID_DEPTH_KM + 1e-9)
                    .collect();
            } else if best <= shallowest + 1e-9 && shallowest > cfg.min_depth_km + 1e-9 {
                next = floored(
                    (1..=n).map(|k| shallowest - f64::from(k) * step),
                    shallowest,
                    cfg.min_depth_km,
                    step,
                );
                next.reverse();
            }
            extensions += 1;
        }
    }
    trials.sort_by(|a, b| a.depth_km.total_cmp(&b.depth_km));
    let Some(mut gfs) = best_gfs else {
        return WphaseResult {
            depth_trials: trials,
            ..r0
        };
    };
    // The whole inversion at the best depth, every station with records.
    let rest: BTreeSet<usize> = fx
        .prepared
        .iter()
        .map(|p| p.station)
        .filter(|si| !used_sta.contains(si) && gfs0[*si].is_some())
        .collect();
    if !rest.is_empty() {
        count.grow(rest.len(), fx.progress);
        let mut got = fx.fetch(best, &rest, &count);
        for &si in &rest {
            gfs[si] = got[si].take();
        }
    }
    let mut skipped = fx.skipped.to_vec();
    for si in rest.iter().filter(|si| gfs[**si].is_none()) {
        skipped.push(WSkip {
            station: fx.stations[*si].station.clone(),
            channel: None,
            reason: WSkipReason::GreensFailed(format!("none at {best:.0} km")),
        });
    }
    let at = Hypocenter {
        depth_km: best,
        ..*fx.hypo
    };
    match invert_band(
        fx.stations,
        &at,
        fx.geometry,
        &gfs,
        fx.prepared,
        r0.band,
        r0.mww,
        cfg,
        &skipped,
    ) {
        Ok((r, _)) => WphaseResult {
            hypo_depth_km: z0,
            depth_trials: trials,
            ..r
        },
        Err(_) => WphaseResult {
            depth_trials: trials,
            ..r0
        },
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
) -> Result<(WphaseResult, Vec<usize>), WphaseFailure> {
    let dt = cfg.gf_dt_s;
    let mut skipped = skipped_before.to_vec();
    let need = cfg.min_stations.max(1);
    let Some(op) = BandOp::new(band, dt) else {
        return Err(WphaseFailure {
            reason: WphaseFailReason::GreensFailed(format!("no band-pass {:?} at {dt} s", band)),
            skipped,
        });
    };
    let station_spectra = station_spectra(gfs, geometry, &op, dt);
    // The data.
    let ready: Vec<Ready> = prepared
        .par_iter()
        .enumerate()
        .filter_map(|(pi, p)| {
            let spec = station_spectra[p.station].as_ref()?;
            let d = w_data(p, &op, hypo, dt)?;
            Some(make_ready(pi, p, d, spec))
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

    let solve = |set: &[usize], tau: f64| solve_set(set, tau, &ready, prepared, dt);

    // Misfit screening at `tau`, from `set`: ρmax 3, 2, 1, inverting again
    // after each.
    let screen = |set: &[usize], tau: f64, skipped: &mut Vec<WSkip>| -> Vec<usize> {
        let mut set = set.to_vec();
        for &rho_max in &MISFIT_SCREEN {
            let Some(sol) = solve(&set, tau) else {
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
    let Some((tau, _)) = tau_search(&first, hc0, &ready, prepared, dt) else {
        return Err(too_few(&first, skipped));
    };
    // Screening again at the delay, from the median-screened set.
    let used = screen(&screened, tau, &mut skipped);
    if n_sta(&used) < need {
        return Err(too_few(&used, skipped));
    }
    let Some(sol) = solve(&used, tau) else {
        return Err(too_few(&used, skipped));
    };
    // Fits of every channel that reached the inversion.
    let stf = stf_spectra(&screened, tau, &ready, dt);
    let used_set: BTreeSet<usize> = used.iter().copied().collect();
    let mut fits: Vec<WChannelFit> = screened
        .par_iter()
        .map(|&i| {
            let r = &ready[i];
            let p = &prepared[r.prep];
            let ChannelFit { syn, rho, .. } = r.fit(&r.basis(p, &stf), &sol.m);
            let g = geometry[p.station].as_ref();
            WChannelFit {
                station: stations[p.station].station.clone(),
                channel: p.channel.clone(),
                distance_deg: g.map_or(f64::NAN, |g| g.delta),
                azimuth_deg: g.map_or(f64::NAN, |g| g.az),
                window: p.window,
                rho,
                obs: r.d.clone(),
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
    let used_prep = used.iter().map(|&i| ready[i].prep).collect();
    let depth_km = cfg.inversion_depth_km(hypo.depth_km);
    let result = WphaseResult {
        lat: hypo.lat,
        lon: hypo.lon,
        depth_km,
        hypo_depth_km: depth_km,
        depth_trials: Vec::new(),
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
    };
    Ok((result, used_prep))
}

/// Each station's basis spectra (`[element][Z, N, E]`, the band operator
/// applied) from its Green's functions, `None` without them.
fn station_spectra(
    gfs: &[Option<WGreens>],
    geometry: &[Option<Geometry>],
    op: &BandOp,
    dt: f64,
) -> Vec<Option<StationSpectra>> {
    gfs.par_iter()
        .zip(geometry.par_iter())
        .map(|(g, geo)| {
            let (g, geo) = (g.as_ref()?, geo.as_ref()?);
            let basis = g.basis(geo.az, geo.back_az);
            let m = next_pow2(4 * g.len());
            let df = 1.0 / (m as f64 * dt);
            let gains = op.gains(df);
            let spectra = basis.map(|components| {
                components.map(|x| {
                    // Not held where no sensor sees it.
                    if x.is_empty() {
                        return Vec::new();
                    }
                    let mut s = rfft(&x, m);
                    s.truncate(gains.len());
                    for (v, h) in s.iter_mut().zip(&gains) {
                        *v *= h;
                    }
                    s
                })
            });
            Some((m, spectra))
        })
        .collect()
}

/// A channel's W phase in its window through the band operator, m.
fn w_data(p: &Prepared, op: &BandOp, hypo: &Hypocenter, dt: f64) -> Option<Vec<f64>> {
    let (motion, response) = instrument(Some(&p.response)).ok()?;
    Some(w_trace(
        &p.counts, p.start, p.fs, &response, motion, p.baseline, op, hypo.time, dt, p.j0, p.n,
    ))
}

/// Channel `pi` (`p`) ready to invert: its data `d` and its station's
/// basis spectra seen along its sensor.
fn make_ready(pi: usize, p: &Prepared, d: Vec<f64>, spec: &StationSpectra) -> Ready {
    let (m_gf, spec) = spec;
    let [up, north, east] = p.along;
    let spectra = spec.each_ref().map(|[z, n, e]| {
        if n.is_empty() {
            return z.iter().map(|z| z * up).collect();
        }
        (0..z.len())
            .map(|i| z[i] * up + n[i] * north + e[i] * east)
            .collect()
    });
    Ready {
        prep: pi,
        d,
        spectra,
        m_gf: *m_gf,
    }
}

/// The deviatoric tensor fitting the channels `set` (indices into
/// `ready`) at delay `tau` by least squares, with its misfit.
fn solve_set(
    set: &[usize],
    tau: f64,
    ready: &[Ready],
    prepared: &[Prepared],
    dt: f64,
) -> Option<Solution> {
    let stf = stf_spectra(set, tau, ready, dt);
    // Each channel's basis seismograms and its part of the normal equations.
    let channels: Vec<(Basis, [[f64; 5]; 5], [f64; 5])> = set
        .par_iter()
        .map(|&i| {
            let b = ready[i].basis(&prepared[ready[i].prep], &stf);
            let mut a = [[0.0; 5]; 5];
            for k in 0..5 {
                for l in k..5 {
                    a[k][l] = dot(&b[k], &b[l]);
                }
            }
            let r = b.each_ref().map(|b| dot(b, &ready[i].d));
            (b, a, r)
        })
        .collect();
    let mut a = [[0.0; 5]; 5];
    let mut r = [0.0; 5];
    for (_, part, rhs) in &channels {
        for k in 0..5 {
            r[k] += rhs[k];
            for l in k..5 {
                a[k][l] += part[k][l];
            }
        }
    }
    let upper = a;
    for (k, row) in a.iter_mut().enumerate() {
        for (l, cell) in row.iter_mut().enumerate() {
            if l < k {
                *cell = upper[l][k];
            }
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
    let fits: Vec<(f64, f64)> = channels
        .iter()
        .zip(set)
        .map(|((b, _, _), &i)| {
            let fit = ready[i].fit(b, &m);
            (fit.res, fit.rho)
        })
        .collect();
    let res_all: f64 = fits.iter().map(|(res, _)| res).sum();
    let dd_all: f64 = set.iter().flat_map(|&i| &ready[i].d).map(|d| d * d).sum();
    let misfit = if dd_all > 0.0 {
        (res_all / dd_all).sqrt()
    } else {
        f64::INFINITY
    };
    Some(Solution {
        m,
        misfit,
        condition,
        rho: fits.into_iter().map(|(_, rho)| rho).collect(),
    })
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// The centroid delay of least misfit on `set` and that misfit: a grid of
/// [`TAU_STEP_S`] from 0 to the larger of [`TAU_MIN_SPAN_S`] and
/// [`TAU_SPAN_PER_HC`] × `hc0`, doubled while the best lies on its far
/// edge, up to [`TAU_MAX_S`] (H09).
fn tau_search(
    set: &[usize],
    hc0: f64,
    ready: &[Ready],
    prepared: &[Prepared],
    dt: f64,
) -> Option<(f64, f64)> {
    let mut span = TAU_MIN_SPAN_S.max(TAU_SPAN_PER_HC * hc0).min(TAU_MAX_S);
    let mut best: Option<(f64, f64)> = None;
    let mut done = -TAU_STEP_S;
    loop {
        let mut tau = done + TAU_STEP_S;
        while tau <= span + 1e-9 {
            if let Some(sol) = solve_set(set, tau, ready, prepared, dt)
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
            _ => return best,
        }
    }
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
        fn greens(&self, key: &GfKey) -> GreensAnswer {
            let all = GfKey {
                vertical_only: false,
                ..key.clone()
            };
            if all == self.0.key {
                Ok(self.0.clone())
            } else {
                Err(format!("no {key:?}"))
            }
        }
    }

    /// Serves none.
    struct Failing;

    impl GreensProvider for Failing {
        fn greens(&self, _: &GfKey) -> GreensAnswer {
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

    /// A channel's basis seismograms are, bit for bit, those of the whole
    /// spectra: every bin of each element's seismograms through the band
    /// operator, combined along the sensor, times the source time function.
    #[test]
    fn basis_matches_the_whole_spectra() {
        let gf = fixture();
        let (az, back_az) = (37.0, 221.5);
        let geometry = [Some(Geometry {
            key: gf.key.clone(),
            delta: 45.0,
            az,
            back_az,
        })];
        let prep = Prepared {
            station: 0,
            channel: "BHZ".into(),
            response: response(&bb_paz()),
            start: T0,
            fs: 1.0,
            counts: Vec::new(),
            baseline: 1,
            j0: 240,
            n: 338,
            window: (T0, T0),
            along: [0.3, -0.5, 0.81],
        };
        let basis = gf.basis(az, back_az);
        let m = next_pow2(4 * gf.len());
        let hz = |i: usize| i as f64 * (1.0 / (m as f64 * FIX_DT));
        for mw in [6.0, 7.2, 8.5] {
            let op = BandOp::new(passband(mw), FIX_DT).unwrap();
            let spectra = station_spectra(&[Some(gf.clone())], &geometry, &op, FIX_DT);
            let ready = [make_ready(0, &prep, vec![], spectra[0].as_ref().unwrap())];
            for tau in [0.0, 1.0, 12.0, 77.0] {
                let got = ready[0].basis(&prep, &stf_spectra(&[0], tau, &ready, FIX_DT));
                for (k, got) in got.iter().enumerate() {
                    let of = |c: usize| -> Vec<Complex64> {
                        let bins = rfft(&basis[k][c], m).into_iter().enumerate();
                        bins.map(|(i, v)| v * op.at(hz(i))).collect()
                    };
                    let [z, n, e] = [of(0), of(1), of(2)];
                    let whole: Vec<Complex64> = (0..=m / 2)
                        .map(|i| {
                            let [u, v, w] = prep.along;
                            (z[i] * u + n[i] * v + e[i] * w) * stf(hz(i), tau, tau)
                        })
                        .collect();
                    let want = &irfft(&whole, m)[prep.j0..prep.j0 + prep.n];
                    assert!(
                        got.iter()
                            .zip(want)
                            .all(|(a, b)| a.to_bits() == b.to_bits()),
                        "Mw {mw}, tau {tau}, element {k}"
                    );
                }
            }
        }
    }

    /// Forty stations, two of them at one distance, some with a tilted
    /// sensor: each key is asked for once, together with others that one
    /// request can hold and no more than a request takes; the answers come in
    /// the stations' order, each told once.
    #[test]
    fn many_stations_share_a_request() {
        struct Batches(std::sync::Mutex<Vec<Vec<GfKey>>>);
        impl GreensProvider for Batches {
            fn greens(&self, _: &GfKey) -> GreensAnswer {
                unreachable!("asked for together")
            }
            fn greens_batch(&self, keys: &[GfKey]) -> Vec<GreensAnswer> {
                self.0.lock().unwrap().push(keys.to_vec());
                let name = |key: &GfKey| Err(key.file_name().display().to_string());
                keys.iter().map(name).collect()
            }
        }
        let asks: Vec<(usize, GfKey)> = (0..40)
            .map(|i| {
                let deg = if i == 39 { 85.0 } else { 85.0 - i as f64 };
                let key = GfKey::new(W_GF_MODEL, 30.0, deg, 1.0);
                let vertical_only = i % 5 != 1;
                (
                    i,
                    GfKey {
                        vertical_only,
                        ..key
                    },
                )
            })
            .collect();
        let provider = Batches(Default::default());
        let ticks = std::sync::atomic::AtomicUsize::new(0);
        let got = FetchLine::new(&provider, 3).fetch(&asks, &|| {
            ticks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        assert_eq!(ticks.into_inner(), 40);
        for ((i, key), (si, answer)) in asks.iter().zip(&got) {
            assert_eq!(i, si);
            let name = key.file_name().display().to_string();
            assert_eq!(answer.as_ref().unwrap_err(), &name);
        }
        let batches = provider.0.into_inner().unwrap();
        // 31 upright distances and 8 with all components.
        assert_eq!(batches.len(), 3);
        for batch in &batches {
            assert!(batch.len() <= GF_BATCH);
            assert!(batch.iter().all(|key| key.same_request(&batch[0])));
        }
        let mut keys: Vec<GfKey> = batches.concat();
        keys.sort();
        keys.dedup();
        assert_eq!((keys.len(), batches.concat().len()), (39, 39));
    }

    /// The Green's functions are counted as they come: `(0, n)` first, then
    /// up to `(n, n)`, one station each; then the depth search's, one per
    /// station and depth (six depths round 30 km: none to be had there,
    /// and no edge to extend from); nothing when the inversion stops
    /// before it needs them.
    #[test]
    fn greens_progress_counts_the_stations() {
        let (plane, m0) = source();
        let mt = ned_to_rtp(double_couple(plane, m0));
        let stations = ring_stations(6, mt, 8.0, 0.0);
        let c = cfg(WComponents::Vertical);
        let seen = std::sync::Mutex::new(Vec::new());
        let note = |stage: WStage, done: usize, total: usize| {
            seen.lock().unwrap().push((stage, done, total));
        };
        let r = invert_wphase_with(&stations, &hypo(), 7.2, &Fixed(fixture()), &c, &note);
        let r = r.expect("Mww");
        assert_eq!(r.depth_km, 30.0);
        assert_eq!(r.depth_trials.len(), 1, "only 30 km has Green's functions");
        let got = seen.lock().unwrap().clone();
        let stage = |s: WStage| -> Vec<(usize, usize)> {
            got.iter()
                .filter(|(g, _, _)| *g == s)
                .map(|(_, d, t)| (*d, *t))
                .collect()
        };
        let mut greens = stage(WStage::Greens);
        assert_eq!(greens.first(), Some(&(0, 6)));
        greens.sort();
        assert_eq!(greens, (0..=6).map(|k| (k, 6)).collect::<Vec<_>>());
        let mut centroid = stage(WStage::Centroid);
        // Seven more depths (12, 20, 40, …, 80 km) for the six stations.
        assert_eq!(centroid.first(), Some(&(0, 42)));
        centroid.sort();
        assert_eq!(centroid, (0..=42).map(|k| (k, 42)).collect::<Vec<_>>());
        let last_greens = got.iter().rposition(|(s, _, _)| *s == WStage::Greens);
        let first_centroid = got.iter().position(|(s, _, _)| *s == WStage::Centroid);
        assert!(last_greens < first_centroid);
        seen.lock().unwrap().clear();
        let r = invert_wphase_with(&stations[..4], &hypo(), 7.2, &Fixed(fixture()), &c, &note);
        assert!(r.is_err());
        assert!(seen.lock().unwrap().is_empty());
    }

    /// The fixture (45°) as if its source were `true_km` deep: asked for
    /// another depth, its dip-slip seismograms (ZDS, RDS, TDS) come one
    /// sample (2 s) later per 10 km deeper, earlier per 10 km shallower.
    /// Counts what it is asked.
    struct Depthed {
        gf: WGreens,
        true_km: f64,
        asked: std::sync::Mutex<Vec<f64>>,
    }

    impl Depthed {
        fn new(true_km: f64) -> Self {
            Self {
                gf: fixture(),
                true_km,
                asked: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    impl GreensProvider for Depthed {
        fn greens(&self, key: &GfKey) -> GreensAnswer {
            self.asked.lock().unwrap().push(key.depth_km());
            let own = &self.gf.key;
            if (key.model.as_str(), key.distance_cdeg, key.dt_ms)
                != (own.model.as_str(), own.distance_cdeg, own.dt_ms)
            {
                return Err(format!("no {key:?}"));
            }
            let shift = ((key.depth_km() - self.true_km) / 10.0).round() as i64;
            let mut g = self.gf.clone();
            g.key = key.clone();
            for k in [1, 4, 7] {
                let old = g.g[k].clone();
                for (i, v) in g.g[k].iter_mut().enumerate() {
                    let j = i as i64 - shift;
                    *v = if j >= 0 {
                        old.get(j as usize).copied().unwrap_or(0.0)
                    } else {
                        0.0
                    };
                }
            }
            Ok(g)
        }
    }

    /// The grid: the depth ± 50 km every 10 km, from 12 km and to 700 km;
    /// ± 100 km every 20 km from 300 km down.
    #[test]
    fn depth_grids() {
        assert_eq!(
            depth_grid(33.0, 12.0),
            vec![13.0, 23.0, 33.0, 43.0, 53.0, 63.0, 73.0, 83.0]
        );
        assert_eq!(
            depth_grid(12.0, 12.0),
            vec![12.0, 22.0, 32.0, 42.0, 52.0, 62.0]
        );
        // The shallowest depth stands in for the steps above it when none
        // is left within half a step (21 − 10 = 11 < 12).
        assert_eq!(
            depth_grid(21.0, 12.0),
            vec![12.0, 21.0, 31.0, 41.0, 51.0, 61.0, 71.0]
        );
        assert_eq!(depth_grid(16.0, 12.0)[0], 16.0);
        assert_eq!(depth_grid(150.0, 12.0).len(), 11);
        let deep = depth_grid(400.0, 12.0);
        assert_eq!(
            (deep[0], deep[deep.len() - 1], deep.len()),
            (300.0, 500.0, 11)
        );
        assert_eq!(depth_grid(660.0, 12.0).last(), Some(&700.0));
    }

    /// A source 60 km deep located at 30 km: the search finds 60 km (the
    /// least misfit there, near nothing), and the inversion there gives
    /// the tensor back; held at 30 km it fits worse. Every depth of the
    /// grid is asked once per station.
    #[test]
    fn finds_the_centroid_depth() {
        let (plane, m0) = source();
        let mt = ned_to_rtp(double_couple(plane, m0));
        let stations = ring_stations(8, mt, 12.0, 0.0);
        let c = cfg(WComponents::Vertical);
        let gf = Depthed::new(60.0);
        let r = invert_wphase(&stations, &hypo(), 7.2, &gf, &c)
            .unwrap_or_else(|f| panic!("{:?} {:?}", f.reason, f.skipped));
        assert_eq!((r.depth_km, r.hypo_depth_km), (60.0, 30.0));
        let depths: Vec<f64> = r.depth_trials.iter().map(|t| t.depth_km).collect();
        assert_eq!(depths, vec![12.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0]);
        let at = |z: f64| {
            r.depth_trials
                .iter()
                .find(|t| t.depth_km == z)
                .unwrap()
                .misfit
        };
        assert!(at(60.0) < 0.01, "{:?}", r.depth_trials);
        assert!(at(50.0) > 2.0 * at(60.0) && at(70.0) > 2.0 * at(60.0));
        assert!(at(30.0) > at(50.0), "{:?}", r.depth_trials);
        assert!((r.m0 / m0 - 1.0).abs() < 2e-3, "M0 ratio {}", r.m0 / m0);
        assert!(plane_error(&r, plane) < 0.5);
        assert_eq!(r.tau_c_s, 12.0);
        assert_eq!(r.to_solution().depth_km, 60.0);
        // The eight stations share one key per depth, asked once: 30 km
        // (the hypocentre's), then the seven other depths, and 60 km is not
        // asked again for the final inversion (every station was used).
        let mut asked = gf.asked.lock().unwrap().clone();
        asked.sort_by(f64::total_cmp);
        assert_eq!(asked, depths);

        let held = invert_wphase(
            &stations,
            &hypo(),
            7.2,
            &Depthed::new(60.0),
            &WphaseConfig {
                depth_search: false,
                ..c
            },
        )
        .expect("Mww at 30 km");
        assert_eq!(held.depth_km, 30.0);
        assert!(held.depth_trials.is_empty());
        assert!(held.misfit > 3.0 * r.misfit, "{} {}", held.misfit, r.misfit);
    }

    /// The least misfit on the grid's deep edge: the grid is extended by
    /// its half-width and finds a source 110 km deep; the search's
    /// progress total grows with it.
    #[test]
    fn the_depth_grid_extends_at_its_edge() {
        let (plane, m0) = source();
        let mt = ned_to_rtp(double_couple(plane, m0));
        let stations = ring_stations(6, mt, 12.0, 0.0);
        let c = cfg(WComponents::Vertical);
        let seen = std::sync::Mutex::new(Vec::new());
        let note = |stage: WStage, done: usize, total: usize| {
            if stage == WStage::Centroid {
                seen.lock().unwrap().push((done, total));
            }
        };
        let r = invert_wphase_with(&stations, &hypo(), 7.2, &Depthed::new(110.0), &c, &note)
            .unwrap_or_else(|f| panic!("{:?} {:?}", f.reason, f.skipped));
        assert_eq!(r.depth_km, 110.0);
        let deepest = r.depth_trials.last().map(|t| t.depth_km);
        assert_eq!(deepest, Some(130.0));
        assert!((r.m0 / m0 - 1.0).abs() < 2e-3);
        let totals: BTreeSet<usize> = seen.lock().unwrap().iter().map(|(_, t)| *t).collect();
        assert_eq!(totals, BTreeSet::from([7 * 6, 7 * 6 + 5 * 6]));
    }

    /// The least misfit on the grid's shallow edge, 21 km for a source
    /// located at 71 km, and the next step (11 km) above the shallowest
    /// centroid: the extension tries that (12 km) alone, and finds the
    /// source there.
    #[test]
    fn the_shallowest_depth_ends_the_grid() {
        let (plane, m0) = source();
        let mt = ned_to_rtp(double_couple(plane, m0));
        let stations = ring_stations(6, mt, 12.0, 0.0);
        let c = cfg(WComponents::Vertical);
        let at = Hypocenter {
            depth_km: 71.0,
            ..hypo()
        };
        let seen = std::sync::Mutex::new(Vec::new());
        let note = |stage: WStage, done: usize, total: usize| {
            if stage == WStage::Centroid {
                seen.lock().unwrap().push((done, total));
            }
        };
        let r = invert_wphase_with(&stations, &at, 7.2, &Depthed::new(12.0), &c, &note)
            .unwrap_or_else(|f| panic!("{:?} {:?}", f.reason, f.skipped));
        assert_eq!(r.depth_km, 12.0);
        assert_eq!(r.hypo_depth_km, 71.0);
        let depths: Vec<f64> = r.depth_trials.iter().map(|t| t.depth_km).collect();
        assert_eq!(depths.first(), Some(&12.0));
        assert_eq!(depths.get(1), Some(&21.0));
        assert!((r.m0 / m0 - 1.0).abs() < 2e-3);
        let totals: BTreeSet<usize> = seen.lock().unwrap().iter().map(|(_, t)| *t).collect();
        assert_eq!(totals, BTreeSet::from([10 * 6, 10 * 6 + 6]));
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
                    ch.trace.data = record(&n, ch.trace.rate, &bb_paz()).into();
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
