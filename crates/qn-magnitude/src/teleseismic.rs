//! The IASPEI (2013) standard teleseismic magnitudes, for earthquakes too
//! far for every regional scale:
//!
//! - **mb** `= log10(A/T) + Q(Δ, h) − 3.0`: A the P-wave ground displacement
//!   (nm) from the largest trace amplitude of the whole P train on a
//!   simulated WWSSN short-period seismograph ([`qn_dsp::Wwssn`]), divided by
//!   its magnification at T; T < 3 s; 20°–100°.
//! - **mB_BB** `= log10(Vmax/2π) + Q(Δ, h) − 3.0`: Vmax the P train's largest
//!   ground velocity (nm/s) on a record flat in velocity over 0.2–30 s, with
//!   0.2 s < T < 30 s; 20°–100°.
//! - **Ms_20** `= log10(A/T) + 1.66 log10 Δ + 0.3`: A the vertical
//!   Rayleigh-wave ground displacement (nm) on a simulated WWSSN long-period
//!   seismograph, divided by its magnification at T, 18 s ≤ T ≤ 22 s;
//!   20°–160°, focus at most 60 km deep.
//! - **Ms_BB** `= log10(Vmax/2π) + 1.66 log10 Δ + 0.3`: Vmax the surface
//!   waves' largest vertical ground velocity (nm/s) on a record flat in
//!   velocity over 3–60 s, 3 s < T < 60 s; 2°–160°, at most 60 km deep.
//!
//! Q(Δ, h) is Gutenberg & Richter's (1956) PZ function as the standard
//! tabulates it ([`crate::q_table`]). Source of the formulas, ranges and
//! responses: IASPEI CoSOI Magnitude Working Group, *Summary of Magnitude
//! Working Group recommendations on standard procedures for determining
//! earthquake magnitudes from digital data* (2013 March 27), eqs. (3)–(6)
//! and Tables 1–2; Bormann & Dewey (2014), NMSOP-2 IS 3.3.
//!
//! **Measurement.** As the standard asks, an amplitude is half the largest
//! peak-to-adjacent-trough deflection (peak and trough one zero crossing
//! apart; each extreme refined by a parabola through its three samples) and
//! the period twice the peak–trough time; the zero crossing between them
//! must fall inside the window. Ms_20 takes the largest such pair whose
//! period lies in 18–22 s; the others take the largest pair and require
//! its period in range. Counts become ground motion in the frequency
//! domain ([`qn_dsp::remove_response_band`]): through the channel's poles
//! and zeros when the station metadata has them (a band-limited sensor is
//! thereby restituted, which the standard accepts), else through its scalar
//! sensitivity (flat-response sensors). The WWSSN simulations multiply by
//! their exact analog responses; the broadband scales limit the band with a
//! cosine taper outside their flat range.
//!
//! **Windows** (relative to P: the pick when there is one, else the model's
//! time; S is the model's): body waves from [`BODY_LEAD_S`] before P to
//! [`MB_WINDOW_S`] (mb) or [`MB_BB_WINDOW_S`] (mB_BB) after it, ending at
//! the latest [`S_GUARD_S`] before S; surface waves between the group
//! velocities [`SURFACE_FAST_KM_S`] and [`SURFACE_SLOW_KM_S`] plus
//! [`SURFACE_TAIL_S`], never before S. The noise window, processed alike,
//! ends [`NOISE_TO_S`] before P (before the origin when there is no P time)
//! and runs from [`NOISE_FROM_S`] before it, or back as long as the signal
//! window when that is longer; the signal must reach `min_snr` (2) times
//! it. The record must hold the shortest windows plus the taper: a record
//! ending earlier is reported with the time it would have to reach
//! ([`SkipReason::NoDataInWindow`]).
//!
//! **Why as long**: the largest deflection of stationary noise grows with
//! the window it is sought in — a peak-to-trough amplitude slowly (about
//! `√(2 ln n)` for n cycles), Mwp's and Mwpd's `|∫u dt|` at least in
//! proportion (the displacement at the window's start, never quite zero,
//! integrates as that offset times t) and as `t^1.5` where the displacement
//! wanders like a random walk. Read against 55 s of noise, Mwp's 121 s
//! window passes noise alone, `(121/55)^1.5 ≈ 3.3` above its `min_snr` of
//! 3, and the surface waves' 600–4000 s windows pass the noise's largest
//! swings: an Md 2 earthquake in Taiwan (2026-12-15) read Mwp 7.0 at seven
//! of the stations 17°–71° away that way, and Ms_BB too, where nothing
//! could be seen. A noise window never shorter than the signal's removes
//! that bias. Where the record before P is too short for it (the noise
//! window then starts at the taper's end), the signal is compared over as
//! long a stretch from its own window's start — never a longer signal
//! window against a shorter noise window; the value is still the whole
//! window's. The record is processed from as far back as the longer noise
//! window needs, where it runs unbroken and unclipped.
//!
//! **The P must be seen**: the body-wave scales (mb, mB_BB, Mwp, Mwpd) read
//! a station only when its short-period P onset at the P time used stands
//! out — Mwpd's high-frequency check ([`crate::mwpd::p_onset_snr`]): the
//! rms of the 1–5 Hz band over the 25 s after P at least 3 times that of
//! the 10 s before. Equal windows remove the bias, not the scatter: a noise
//! window's `|∫u dt|` is mostly its starting offset times its length, so
//! the ratio of two such readings is about that of two independent
//! Gaussian values, beyond 3 one time in five (with equal windows, 24 % of
//! Mwp's station readings at noise-only times on that day's records still
//! passed), whereas stationary noise practically never triples its
//! 1–5 Hz rms within 25 s (one of those 400 noise-time onsets did). A
//! station that fails is skipped for low SNR, with the onset's ratio.
//!
//! **Channels**: vertical seismometers with a response; accelerometers
//! (instrument code N, or acceleration units) are not used; the surface
//! waves need a broadband or long-period band code (B, H, M, L), the body
//! waves at least [`BODY_MIN_RATE_HZ`] samples per second (Mwp
//! [`crate::mwpd::ONSET_MIN_RATE_HZ`], for the P onset check), mB_BB from a
//! short-period sensor (E, S) its poles and zeros. Every station with
//! vertical records is a candidate, picked or not; the network magnitude
//! combines the stations by the configured rule (median).
//!
//! The P-wave moment magnitude **Mwp** ([`crate::mwp`]) and the
//! duration–amplitude **Mwpd** ([`crate::mwpd`]) are measured on the same
//! sites and reported alike ([`TeleScale::Mwp`], [`TeleScale::Mwpd`]):
//! broadband verticals 5°–105° (Mwpd: 5°–90°) away, the peak of the
//! integrated P displacement (Mwpd: the area of its absolute value over the
//! rupture's duration T0, measured on the high-frequency P envelope).

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;

use num_complex::Complex64;
use qn_core::traveltime::{Receiver, Source, TravelTimeModel};
use qn_core::{
    Epoch, Hypocenter, MagType, Magnitude, Phase, ResponseUnits, Station, StationId,
    StationMagnitude, geo,
};
use qn_dsp::{GroundMotion, Wwssn, remove_response_band};
use serde::{Deserialize, Serialize};

use crate::compute::{MagnitudeDiagnostic, MagnitudeInput};
use crate::config::{MagnitudeConfig, TeleConfig};
use crate::input::{ChannelResponse, Component, Instrument3C, cut, finite_runs, group_channels};
use crate::mwp::{MWP_LOWER_BOUND, MWP_MIN_WINDOW_S, MWP_WINDOW_S, PP_GUARD_S};
use crate::network::{combine_values, spread};
use crate::q_table::q_pz;
use crate::qualifier::{
    BoundReason, MB_BB_LOWER_BOUND, MB_LOWER_BOUND, MS_LOWER_BOUND, MagnitudeQualifier,
};

/// The body-wave windows start this long before P, s.
pub const BODY_LEAD_S: f64 = 1.0;
/// mb's window ends at most this long after P, s.
pub const MB_WINDOW_S: f64 = 60.0;
/// mB_BB's window ends at most this long after P, s: the broadband P train
/// of a large event peaks later than its short-period one.
pub const MB_BB_WINDOW_S: f64 = 120.0;
/// The body-wave windows end at the latest this long before S, s.
pub const S_GUARD_S: f64 = 5.0;
/// Without an S time, S's travel time is taken as at most this many times
/// P's (Mwpd's window and record): AK135's ratio is 1.79–1.83 from 5° to
/// 90°.
pub const S_OVER_P_BOUND: f64 = 1.9;
/// The surface-wave window opens at this group velocity, km/s (and never
/// before S).
pub const SURFACE_FAST_KM_S: f64 = 4.5;
/// … and closes at this one, km/s, plus [`SURFACE_TAIL_S`].
pub const SURFACE_SLOW_KM_S: f64 = 2.5;
/// Added to the slow group-velocity arrival, s.
pub const SURFACE_TAIL_S: f64 = 60.0;
/// The noise window starts this long before P, s …
pub const NOISE_FROM_S: f64 = 60.0;
/// … and ends this long before it, s.
pub const NOISE_TO_S: f64 = 5.0;
/// mb's period must be below this, s.
pub const MB_MAX_PERIOD_S: f64 = 3.0;
/// mB_BB's period lies strictly inside this range, s.
pub const MB_BB_PERIOD_S: (f64, f64) = (0.2, 30.0);
/// Ms_20's period lies inside this range, s, ends included.
pub const MS_20_PERIOD_S: (f64, f64) = (18.0, 22.0);
/// Ms_BB's period lies strictly inside this range, s.
pub const MS_BB_PERIOD_S: (f64, f64) = (3.0, 60.0);
/// The body-wave scales read channels sampled at least this fast, Hz: the
/// 1 s WWSSN-SP band and mB_BB's 0.2 s edge need it.
pub const BODY_MIN_RATE_HZ: f64 = 10.0;

/// nm per metre.
const NM_PER_M: f64 = 1e9;

/// One of the four IASPEI teleseismic scales, Mwp ([`crate::mwp`]) or Mwpd
/// ([`crate::mwpd`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeleScale {
    /// mb.
    Mb,
    /// mB_BB.
    MbBb,
    /// Ms_20.
    Ms20,
    /// Ms_BB.
    MsBb,
    /// Mwp, the P-wave moment magnitude (Tsuboi et al. 1995).
    Mwp,
    /// Mwpd, the duration–amplitude moment magnitude (Lomax & Michelini
    /// 2009).
    Mwpd,
}

impl TeleScale {
    /// All of them, in the order the report lists them.
    pub const ALL: [TeleScale; 6] = [
        Self::Mb,
        Self::MbBb,
        Self::Ms20,
        Self::MsBb,
        Self::Mwp,
        Self::Mwpd,
    ];

    /// The magnitude type.
    pub fn mag_type(self) -> MagType {
        match self {
            Self::Mb => MagType::Mb,
            Self::MbBb => MagType::MbBb,
            Self::Ms20 => MagType::Ms20,
            Self::MsBb => MagType::MsBb,
            Self::Mwp => MagType::Mwp,
            Self::Mwpd => MagType::Mwpd,
        }
    }

    /// Whether a reading has a period (not Mwp and Mwpd, which read areas).
    pub fn has_period(self) -> bool {
        !self.is_moment()
    }

    /// Mwp or Mwpd.
    pub fn is_moment(self) -> bool {
        matches!(self, Self::Mwp | Self::Mwpd)
    }

    /// Ms_20 or Ms_BB.
    pub fn is_surface_wave(self) -> bool {
        matches!(self, Self::Ms20 | Self::MsBb)
    }

    /// The standard's distance range, degrees (Mwp: 5°–105°; Mwpd: 5°–90°,
    /// Early-est's).
    pub fn standard_distance_deg(self) -> (f64, f64) {
        match self {
            Self::Mb | Self::MbBb => (20.0, 100.0),
            Self::Ms20 => (20.0, 160.0),
            Self::MsBb => (2.0, 160.0),
            Self::Mwp => (5.0, 105.0),
            Self::Mwpd => (5.0, 90.0),
        }
    }

    /// Whether a measured period `t` (s) is in the scale's range (any, for
    /// Mwp and Mwpd).
    pub fn period_ok(self, t: f64) -> bool {
        match self {
            Self::Mb => t > 0.0 && t < MB_MAX_PERIOD_S,
            Self::MbBb => t > MB_BB_PERIOD_S.0 && t < MB_BB_PERIOD_S.1,
            Self::Ms20 => (MS_20_PERIOD_S.0..=MS_20_PERIOD_S.1).contains(&t),
            Self::MsBb => t > MS_BB_PERIOD_S.0 && t < MS_BB_PERIOD_S.1,
            Self::Mwp | Self::Mwpd => true,
        }
    }

    /// The period range as the diagnostics write it: `<3 s`, `0.2–30 s`,
    /// `18–22 s`, `3–60 s` (Mwp, Mwpd: none).
    pub fn period_text(self) -> String {
        match self {
            Self::Mb => format!("<{MB_MAX_PERIOD_S} s"),
            Self::MbBb => format!("{}–{} s", MB_BB_PERIOD_S.0, MB_BB_PERIOD_S.1),
            Self::Ms20 => format!("{}–{} s", MS_20_PERIOD_S.0, MS_20_PERIOD_S.1),
            Self::MsBb => format!("{}–{} s", MS_BB_PERIOD_S.0, MS_BB_PERIOD_S.1),
            Self::Mwp | Self::Mwpd => String::new(),
        }
    }

    /// The saturation flag of a network value: mb from
    /// [`MB_LOWER_BOUND`], mB_BB from [`MB_BB_LOWER_BOUND`], Ms_20 and Ms_BB
    /// from [`MS_LOWER_BOUND`], Mwp from [`MWP_LOWER_BOUND`]; Mwpd never
    /// (it grows with the rupture's duration).
    pub fn bound_reason(self, value: f64) -> Option<BoundReason> {
        let (limit, reason) = match self {
            Self::Mb => (MB_LOWER_BOUND, BoundReason::MbSaturation),
            Self::MbBb => (MB_BB_LOWER_BOUND, BoundReason::MbBbSaturation),
            Self::Ms20 => (MS_LOWER_BOUND, BoundReason::Ms20Saturation),
            Self::MsBb => (MS_LOWER_BOUND, BoundReason::MsBbSaturation),
            Self::Mwp => (MWP_LOWER_BOUND, BoundReason::MwpSaturation),
            Self::Mwpd => return None,
        };
        (value.is_finite() && value >= limit).then_some(reason)
    }

    /// The trace the amplitude is read on: a WWSSN simulation (ground
    /// displacement in), or ground velocity.
    fn simulation(self) -> Option<Wwssn> {
        match self {
            Self::Mb => Some(Wwssn::ShortPeriod),
            Self::Ms20 => Some(Wwssn::LongPeriod),
            Self::MbBb | Self::MsBb | Self::Mwp | Self::Mwpd => None,
        }
    }

    /// The cosine band `[f1, f2, f3, f4]` Hz of the processing at sampling
    /// rate `fs`: flat over the scale's band, never past Nyquist.
    fn pre_filt(self, fs: f64) -> [f64; 4] {
        let nyq = fs / 2.0;
        let top = |f3: f64, f4: f64| [f3.min(0.8 * nyq), f4.min(nyq)];
        let ([f1, f2], [f3, f4]) = match self {
            // WWSSN-SP is already below 10⁻⁵ of its peak at 0.02 Hz.
            Self::Mb => ([0.01, 0.02], top(8.0, 10.0)),
            // Flat over 0.2–30 s.
            Self::MbBb => ([1.0 / 60.0, 1.0 / 30.0], top(5.0, 10.0)),
            // WWSSN-LP is 10⁻³ of its peak at 250 s.
            Self::Ms20 => ([1.0 / 500.0, 1.0 / 250.0], top(1.0, 2.0)),
            // Flat over 3–60 s.
            Self::MsBb => ([1.0 / 120.0, 1.0 / 60.0], top(1.0 / 3.0, 2.0 / 3.0)),
            Self::Mwp | Self::Mwpd => {
                let [f1, f2, f3, f4] = crate::mwp::band(fs);
                ([f1, f2], [f3, f4])
            }
        };
        [f1, f2, f3, f4]
    }
}

/// mb of a station: ground amplitude `a_nm` (nm) at period `t_s` (s),
/// distance `delta_deg`, focal depth `depth_km` (negative taken as 0);
/// `None` outside the Q table (20°–100°, 0–700 km).
pub fn mb_of(a_nm: f64, t_s: f64, delta_deg: f64, depth_km: f64) -> Option<f64> {
    Some((a_nm / t_s).log10() + q_pz(delta_deg, depth_km.max(0.0))? - 3.0)
}

/// mB_BB of a station: peak ground velocity `vmax_nm_s` (nm/s); `None`
/// outside the Q table.
pub fn mb_bb_of(vmax_nm_s: f64, delta_deg: f64, depth_km: f64) -> Option<f64> {
    Some((vmax_nm_s / (2.0 * PI)).log10() + q_pz(delta_deg, depth_km.max(0.0))? - 3.0)
}

/// Ms_20 of a station: ground amplitude `a_nm` (nm) at period `t_s` (s),
/// distance `delta_deg`.
pub fn ms_20_of(a_nm: f64, t_s: f64, delta_deg: f64) -> f64 {
    (a_nm / t_s).log10() + 1.66 * delta_deg.log10() + 0.3
}

/// Ms_BB of a station: peak ground velocity `vmax_nm_s` (nm/s).
pub fn ms_bb_of(vmax_nm_s: f64, delta_deg: f64) -> f64 {
    (vmax_nm_s / (2.0 * PI)).log10() + 1.66 * delta_deg.log10() + 0.3
}

/// One station's view of the event.
#[derive(Clone, Debug, PartialEq)]
pub struct TeleSite<'a> {
    /// The station.
    pub station: StationId,
    /// Vertical instruments (the order does not matter: the scale's band
    /// preference sorts them).
    pub instruments: &'a [Instrument3C],
    /// Epicentral distance, degrees.
    pub delta_deg: f64,
    /// Epicentral distance, km.
    pub delta_km: f64,
    /// P arrival: the pick, else the model's (`None`: neither).
    pub tp: Option<Epoch>,
    /// The model's S arrival.
    pub ts: Option<Epoch>,
    /// The model's PP arrival (Mwp's window ends before it); `None`: not
    /// known.
    pub tpp: Option<Epoch>,
}

/// Why a station (or instrument) gave no reading.
#[derive(Clone, Debug, PartialEq)]
pub enum SkipReason {
    /// Outside the scale's distance range.
    OutOfRange,
    /// No usable response (the text says what).
    NoResponse(String),
    /// Not a channel this scale reads (accelerometer, short-period band,
    /// low sampling rate; the text says which).
    WrongBand(String),
    /// Signal over noise below the minimum (the ratio).
    LowSnr(f64),
    /// The measured period is outside the scale's range (that period, s).
    PeriodOutOfRange(f64),
    /// The record ends before `need` (epoch): the signal window plus taper.
    NoDataInWindow {
        /// When the record would have to reach.
        need: Epoch,
    },
    /// The record starts after `need`: the noise window minus taper.
    RecordStartsLate {
        /// When the record would have to start.
        need: Epoch,
    },
    /// Gaps inside the processed span (the number of runs).
    Gaps(usize),
    /// A raw sample reaches the clip level.
    Clipped,
    /// No P time (no pick and no model) for a body-wave window.
    NoPTime,
    /// The processing failed (the error).
    Failed(String),
}

impl SkipReason {
    /// The diagnostic code ([`MagnitudeDiagnostic::reason`]).
    pub fn code(&self) -> &'static str {
        match self {
            Self::OutOfRange => "out_of_range",
            Self::NoResponse(_) => "no_response",
            Self::WrongBand(_) => "wrong_band",
            Self::LowSnr(_) => "low_snr",
            Self::PeriodOutOfRange(_) => "period_out_of_range",
            Self::NoDataInWindow { .. } => "no_data_in_window",
            Self::RecordStartsLate { .. } => "record_starts_late",
            Self::Gaps(_) => "insufficient_waveform",
            Self::Clipped => "clipped",
            Self::NoPTime | Self::Failed(_) => "too_few_stations",
        }
    }

    /// For the log: `SNR 1.3 < 2`, `record ends before 12:34:56`, ….
    pub fn describe(&self) -> String {
        match self {
            Self::OutOfRange => "beyond the distance range".into(),
            Self::NoResponse(s) | Self::WrongBand(s) | Self::Failed(s) => s.clone(),
            Self::LowSnr(r) => format!("SNR {r:.2}"),
            Self::PeriodOutOfRange(t) => format!("period {t:.2} s out of range"),
            Self::NoDataInWindow { need } => format!("record ends before {need:.1}"),
            Self::RecordStartsLate { need } => format!("record starts after {need:.1}"),
            Self::Gaps(n) => format!("{n} segments (gaps)"),
            Self::Clipped => "clipped".into(),
            Self::NoPTime => "no P time".into(),
        }
    }
}

/// A station that gave no reading, with the reason that tells most (a
/// channel's own failure before "not a channel this scale reads").
#[derive(Clone, Debug, PartialEq)]
pub struct TeleSkip {
    /// The station.
    pub station: StationId,
    /// The reason.
    pub reason: SkipReason,
}

/// One station's reading.
#[derive(Clone, Debug, PartialEq)]
pub struct TeleReading {
    /// The station.
    pub station: StationId,
    /// The channel read, e.g. `BHZ`.
    pub channel: String,
    /// Epicentral distance, degrees.
    pub delta_deg: f64,
    /// Epicentral distance, km.
    pub delta_km: f64,
    /// Ground amplitude: displacement in nm (mb, Ms_20), velocity in nm/s
    /// (mB_BB, Ms_BB), the peak of the integrated displacement in nm·s
    /// (Mwp), or the larger area of the positive and negative displacement
    /// in nm·s (Mwpd).
    pub amplitude: f64,
    /// Period, s (Mwp: the time from P to the peak; Mwpd: the station's
    /// source duration T0).
    pub period: f64,
    /// The zero crossing between the peak and trough read (Mwp: the peak's
    /// time; Mwpd: the integration's end), epoch.
    pub time: Epoch,
    /// Signal over noise amplitude.
    pub snr: f64,
    /// The station magnitude.
    pub value: f64,
    /// Used in the network magnitude.
    pub used: bool,
}

/// A scale's network magnitude and what led to it.
#[derive(Clone, Debug, PartialEq)]
pub struct TeleResult {
    /// The scale.
    pub scale: TeleScale,
    /// The network magnitude; `NaN` below `min_stations` or without readings.
    pub value: f64,
    /// Standard deviation of the used readings (`NaN` below two).
    pub sd: f64,
    /// Readings used.
    pub n: usize,
    /// Every reading.
    pub stations: Vec<TeleReading>,
    /// Every station without a reading, with its reason.
    pub skipped: Vec<TeleSkip>,
    /// Each instrument's failure, `STA.LOC.BAND: reason`, for the log.
    pub notes: Vec<String>,
    /// The focus is deeper than the scale measures: nothing was read.
    pub too_deep: bool,
    /// The settings used (with defaults applied).
    pub config: TeleConfig,
    /// The origin time, which the `no_data_in_window` detail counts from.
    pub origin_time: Epoch,
    /// The event's source duration T0, s: Mwpd's median station T0
    /// ([`crate::mwpd`]); `NaN` for the other scales or below
    /// `min_stations` T0s.
    pub duration_s: f64,
}

impl TeleResult {
    /// An empty result for `scale` under `config`, for an event at
    /// `origin_time`.
    pub(crate) fn new(scale: TeleScale, config: TeleConfig, origin_time: Epoch) -> Self {
        Self {
            scale,
            value: f64::NAN,
            sd: f64::NAN,
            n: 0,
            stations: Vec::new(),
            skipped: Vec::new(),
            notes: Vec::new(),
            too_deep: false,
            config,
            origin_time,
            duration_s: f64::NAN,
        }
    }

    /// The station readings combined by `config.combine`; `NaN` below
    /// `config.min_stations`.
    fn combine(&mut self) {
        let values: Vec<f64> = self.stations.iter().map(|r| r.value).collect();
        let (used, value) = combine_values(&values, self.config.combine);
        let mut u = Vec::new();
        for (r, f) in self.stations.iter_mut().zip(&used) {
            r.used = *f;
            if *f {
                u.push(r.value);
            }
        }
        self.n = u.len();
        self.sd = spread(&u);
        self.value = if self.n >= self.config.min_stations.max(1) {
            value
        } else {
            f64::NAN
        };
    }

    /// [`TeleScale::bound_reason`] of the network value.
    pub fn bound_reason(&self) -> Option<BoundReason> {
        self.scale.bound_reason(self.value)
    }

    /// The saturation flag of the network value; `None` without one.
    pub fn qualifier(&self) -> Option<MagnitudeQualifier> {
        self.value
            .is_finite()
            .then(|| MagnitudeQualifier::new(self.scale.mag_type(), self.bound_reason(), false))
    }

    /// As a network [`Magnitude`]: amplitude in nm, nm/s or nm·s, the
    /// period (none for Mwp), the epicentral distance in km; `None` without
    /// a value.
    pub fn to_magnitude(&self) -> Option<Magnitude> {
        let mag_type = self.scale.mag_type();
        self.value.is_finite().then(|| Magnitude {
            mag_type,
            value: self.value,
            uncertainty: self.sd,
            station_magnitudes: self
                .stations
                .iter()
                .map(|r| StationMagnitude {
                    station: r.station.clone(),
                    channel: r.channel.clone(),
                    mag_type,
                    value: r.value,
                    amplitude: r.amplitude,
                    period: self.scale.has_period().then_some(r.period),
                    distance_km: r.delta_km,
                    used: r.used,
                })
                .collect(),
        })
    }

    /// Why there is no value, `None` when there is one: `no_waveforms`
    /// (no records at all), `too_deep` (detail `≤60 km`), `out_of_range`
    /// when every station lies outside the range (detail `20°–100°`),
    /// else the commonest reason among the stations in range —
    /// `no_data_in_window` (detail: how far after the origin, s, the record
    /// would have to reach, the earliest such station's), `record_starts_late`
    /// (detail: how long before P it must start), `no_response`,
    /// `wrong_band` (also when no station has a vertical record),
    /// `low_snr`, `period_out_of_range` (detail: the range), `clipped`,
    /// `insufficient_waveform` — or `too_few_stations`.
    pub fn diagnostic(&self, has_traces: bool) -> Option<MagnitudeDiagnostic> {
        if self.value.is_finite() {
            return None;
        }
        let c = &self.config;
        let diag = |reason: &str, detail: Option<String>| MagnitudeDiagnostic {
            mag_type: self.scale.mag_type().to_string(),
            reason: reason.into(),
            detail,
            n_valid: self.n,
            min_stations: c.min_stations.max(1),
        };
        if !has_traces {
            return Some(diag("no_waveforms", None));
        }
        if self.too_deep {
            return Some(diag("too_deep", Some(format!("≤{:.0} km", c.max_depth_km))));
        }
        let in_range: Vec<&SkipReason> = self
            .skipped
            .iter()
            .map(|s| &s.reason)
            .filter(|r| !matches!(r, SkipReason::OutOfRange))
            .collect();
        if in_range.is_empty() {
            return Some(if self.stations.is_empty() && !self.skipped.is_empty() {
                diag(
                    "out_of_range",
                    Some(format!("{:.0}°–{:.0}°", c.min_dist_deg, c.max_dist_deg)),
                )
            } else if self.stations.is_empty() {
                diag("wrong_band", None)
            } else {
                diag("too_few_stations", None)
            });
        }
        // The commonest reason; ties go to the more actionable one.
        const PRIORITY: [&str; 9] = [
            "no_data_in_window",
            "record_starts_late",
            "no_response",
            "wrong_band",
            "low_snr",
            "period_out_of_range",
            "clipped",
            "insufficient_waveform",
            "too_few_stations",
        ];
        let count = |code: &str| in_range.iter().filter(|r| r.code() == code).count();
        let best = PRIORITY
            .iter()
            .copied()
            .fold(("too_few_stations", 0), |best, code| {
                let n = count(code);
                if n > best.1 { (code, n) } else { best }
            })
            .0;
        let detail = match best {
            "no_data_in_window" => in_range
                .iter()
                .filter_map(|r| match r {
                    SkipReason::NoDataInWindow { need } => Some(*need),
                    _ => None,
                })
                .min_by(f64::total_cmp)
                .map(|need| format!("{:.0}", (need - self.origin_time).ceil())),
            "record_starts_late" => Some(format!("{:.0} s", NOISE_FROM_S + c.taper_s)),
            "period_out_of_range" => Some(self.scale.period_text()),
            _ => None,
        };
        Some(diag(best, detail))
    }
}

/// A half-cycle's extreme: its time and signed value.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Extreme {
    t: f64,
    v: f64,
}

/// A peak-to-adjacent-trough reading on a trace: half the deflection, twice
/// the peak–trough time, the zero crossing between them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PeakTrough {
    /// Half the peak-to-trough deflection, trace units.
    pub amplitude: f64,
    /// Twice the peak–trough time, s.
    pub period: f64,
    /// The zero crossing between peak and trough (epoch).
    pub time: Epoch,
}

/// The extreme of each half-cycle of `y` (sampled at `fs` from `t0`) and the
/// zero crossings between consecutive ones (linear interpolation). An
/// extreme is refined by the parabola through it and its neighbours.
fn half_cycles(y: &[f64], t0: Epoch, fs: f64) -> (Vec<Extreme>, Vec<Epoch>) {
    let mut extremes = Vec::new();
    let mut crossings = Vec::new();
    let refine = |i: usize| -> Extreme {
        let t = t0 + i as f64 / fs;
        if i == 0 || i + 1 >= y.len() {
            return Extreme { t, v: y[i] };
        }
        let (a, b, c) = (y[i - 1], y[i], y[i + 1]);
        let den = a - 2.0 * b + c;
        if den == 0.0 {
            return Extreme { t, v: b };
        }
        let d = (0.5 * (a - c) / den).clamp(-0.5, 0.5);
        Extreme {
            t: t + d / fs,
            v: b - 0.25 * (a - c) * d,
        }
    };
    let mut sign = 0.0f64;
    let mut best: Option<usize> = None;
    for (i, &v) in y.iter().enumerate() {
        let s = if v > 0.0 {
            1.0
        } else if v < 0.0 {
            -1.0
        } else {
            sign
        };
        if s != sign && sign != 0.0 && s != 0.0 {
            if let Some(b) = best {
                extremes.push(refine(b));
            }
            // y[i-1] and y[i] straddle zero (a zero sample keeps the sign).
            let (y0, y1) = (y[i - 1], v);
            let frac = if y0 != y1 { y0 / (y0 - y1) } else { 0.0 };
            crossings.push(t0 + (i as f64 - 1.0 + frac.clamp(0.0, 1.0)) / fs);
            best = None;
        }
        if s != 0.0 {
            sign = s;
            if best.is_none_or(|b| v.abs() > y[b].abs()) {
                best = Some(i);
            }
        }
    }
    if let Some(b) = best {
        extremes.push(refine(b));
    }
    // One crossing between each consecutive pair of extremes.
    if crossings.len() + 1 != extremes.len() {
        crossings.truncate(extremes.len().saturating_sub(1));
    }
    (extremes, crossings)
}

/// The largest peak-to-adjacent-trough reading of `y` whose zero crossing
/// lies in `[from, to]` and whose period `period_ok` accepts.
fn largest_pair(
    extremes: &[Extreme],
    crossings: &[Epoch],
    from: Epoch,
    to: Epoch,
    period_ok: impl Fn(f64) -> bool,
) -> Option<PeakTrough> {
    extremes
        .windows(2)
        .zip(crossings)
        .filter(|(_, z)| (from..=to).contains(*z))
        .map(|(w, z)| PeakTrough {
            amplitude: 0.5 * (w[0].v.abs() + w[1].v.abs()),
            period: 2.0 * (w[1].t - w[0].t).abs(),
            time: *z,
        })
        .filter(|p| period_ok(p.period))
        .max_by(|a, b| a.amplitude.total_cmp(&b.amplitude))
}

/// [`largest_pair`] of a trace (any period): the reading the standard asks
/// for, for callers and tests outside this module.
pub fn peak_to_trough(y: &[f64], t0: Epoch, fs: f64, from: Epoch, to: Epoch) -> Option<PeakTrough> {
    let (e, z) = half_cycles(y, t0, fs);
    largest_pair(&e, &z, from, to, |_| true)
}

/// A time window, `(from, to)` epochs.
type Window = (Epoch, Epoch);

/// The signal and noise windows of `scale` at a station `delta_km` from
/// `hypo`, P at `tp`, S at `ts` and PP at `tpp` ([`TeleSite`]), or why there
/// are none.
pub(crate) fn windows(
    scale: TeleScale,
    tp: Option<Epoch>,
    ts: Option<Epoch>,
    tpp: Option<Epoch>,
    delta_km: f64,
    hypo: &Hypocenter,
) -> Result<(Window, Window), SkipReason> {
    let p_ref = match (scale.is_surface_wave(), tp) {
        (_, Some(p)) => p,
        (true, None) => hypo.time,
        (false, None) => return Err(SkipReason::NoPTime),
    };
    let noise = (p_ref - NOISE_FROM_S, p_ref - NOISE_TO_S);
    let signal = if scale.is_surface_wave() {
        let fast = hypo.time + delta_km / SURFACE_FAST_KM_S;
        let from = ts.map_or(fast, |s| fast.max(s));
        let to = hypo.time + delta_km / SURFACE_SLOW_KM_S + SURFACE_TAIL_S;
        (from, to.max(from))
    } else if scale == TeleScale::Mwp {
        let mut to = p_ref + MWP_WINDOW_S;
        if let Some(pp) = tpp {
            to = to.min((pp - PP_GUARD_S).max(p_ref + MWP_MIN_WINDOW_S));
        }
        if let Some(s) = ts {
            to = to.min(s - S_GUARD_S);
        }
        let from = p_ref - crate::mwp::MWP_LEAD_S;
        (from, to.max(from))
    } else if scale == TeleScale::Mwpd {
        // To S (Early-est stops the integration there), or without S its
        // bound; never past the longest duration.
        let s = ts.unwrap_or(hypo.time + S_OVER_P_BOUND * (p_ref - hypo.time).max(0.0));
        let to = s.min(p_ref + crate::mwpd::T0_MAX_S);
        let from = p_ref - crate::mwp::MWP_LEAD_S;
        (from, to.max(from))
    } else {
        let len = if scale == TeleScale::Mb {
            MB_WINDOW_S
        } else {
            MB_BB_WINDOW_S
        };
        let mut to = p_ref + len;
        if let Some(s) = ts {
            to = to.min(s - S_GUARD_S);
        }
        let from = p_ref - BODY_LEAD_S;
        (from, to.max(from))
    };
    Ok((signal, noise))
}

/// Where the record processed for a reading over `signal` starts: far
/// enough back for a noise window as long as the signal window, ending at
/// `noise.1` ([`NOISE_TO_S`] before P), plus `taper_s` — as far as `trace`
/// runs unbroken and below `clip` counts before `noise.0 − taper_s`, the
/// start the shortest noise window needs (which the caller checks: the
/// record must reach it, unbroken and unclipped from there). Never later
/// than that start; that start itself when the signal window is no longer
/// than the shortest noise window or the record holds nothing usable
/// before it. Each sample moved back is a sample of `trace` (the epoch
/// [`cut`] starts at).
pub(crate) fn record_from(
    trace: &qn_core::Trace,
    signal: Window,
    noise: Window,
    taper_s: f64,
    clip: f64,
) -> Epoch {
    let need = noise.0 - taper_s;
    let want = noise.1 - (signal.1 - signal.0) - taper_s;
    let fs = trace.rate;
    if !(want < need && fs > 0.0 && fs.is_finite()) {
        return need;
    }
    // The first sample `cut` takes at an epoch.
    let first = |t: Epoch| ((t - trace.start) * fs - 1e-3).ceil();
    let (i_need, i_want) = (first(need), first(want).max(0.0));
    if !(i_need > 0.0 && i_need <= trace.data.len() as f64 && i_want < i_need) {
        return need;
    }
    let (mut i, floor) = (i_need as usize, i_want as usize);
    while i > floor {
        let v = f64::from(trace.data[i - 1]);
        if !(v.is_finite() && v.abs() < clip) {
            break;
        }
        i -= 1;
    }
    if i == i_need as usize {
        need
    } else {
        trace.start + i as f64 / fs
    }
}

/// The noise window a reading over `signal` is compared with: ending at
/// `noise.1`, as long as `signal` when that is longer than `noise` (else
/// `noise` itself), but starting no earlier than `taper_s` after the
/// record's first sample at `start` (the taper never enters it). When it
/// comes out shorter than `signal` (the record before P is short), the
/// reading compared with it is the signal's own over the same length from
/// `signal.0`, the second window returned; otherwise that is `signal`.
/// Never a longer signal window against a shorter noise window.
pub(crate) fn equal_windows(
    signal: Window,
    noise: Window,
    start: Epoch,
    taper_s: f64,
) -> (Window, Window) {
    let len = (signal.1 - signal.0).max(0.0);
    let from = (noise.1 - len.max(noise.1 - noise.0))
        .max(start + taper_s)
        .min(noise.1);
    let compared = (signal.0, signal.0 + (noise.1 - from).min(len));
    ((from, noise.1), compared)
}

/// The record a station needs for the teleseismic scales ends at most this
/// long after the origin, s: [`required_span`]'s cap. The surface waves at
/// 160° (the standard's farthest) end 7236 s after the origin with their
/// taper, inside it.
pub const SPAN_MAX_AFTER_ORIGIN_S: f64 = 7300.0;

/// The record `(from, to)` (epochs) the configured teleseismic scales need
/// at a station `delta_deg` (`delta_km`) from `hypo`, P at `tp` (its pick,
/// else the model's; `None`: neither): from the earliest noise window less
/// its scale's taper to the latest signal window plus its taper — the span
/// [`measure_tele`] checks a record against ([`SkipReason::RecordStartsLate`],
/// [`SkipReason::NoDataInWindow`]). With the defaults that is P −
/// [`NOISE_FROM_S`] − 60 s to origin + Δkm / [`SURFACE_SLOW_KM_S`] +
/// [`SURFACE_TAIL_S`] + 60 s (surface waves, focus at most 60 km deep), or
/// P − 70 s to P + [`MB_BB_WINDOW_S`] + 10 s (body waves alone). S is not
/// known here, so the body waves' end before S is not applied: the span is
/// never shorter than the measurement needs. The end is capped at
/// [`SPAN_MAX_AFTER_ORIGIN_S`] after the origin. `None` when no configured
/// scale measures the station: nearer than its minimum distance (2° by
/// default) or beyond its maximum (160°), deeper than the surface waves'
/// limit without a P time for the body waves, or non-finite inputs.
pub fn required_span(
    hypo: &Hypocenter,
    delta_deg: f64,
    delta_km: f64,
    tp: Option<Epoch>,
    cfg: &MagnitudeConfig,
) -> Option<(Epoch, Epoch)> {
    if !(hypo.time.is_finite() && delta_deg.is_finite() && delta_km.is_finite()) {
        return None;
    }
    let tp = tp.filter(|t| t.is_finite());
    let mut span: Option<(Epoch, Epoch)> = None;
    for scale in TeleScale::ALL {
        let Some((c, signal, noise)) = planned_windows(scale, hypo, delta_deg, delta_km, tp, cfg)
        else {
            continue;
        };
        let (from, to) = (noise.0 - c.taper_s, signal.1 + c.taper_s);
        span = Some(span.map_or((from, to), |(a, b)| (a.min(from), b.max(to))));
    }
    let (from, to) = span?;
    let to = to.min(hypo.time + SPAN_MAX_AFTER_ORIGIN_S);
    (to > from).then_some((from, to))
}

/// `scale`'s settings (its defaults applied) and its signal and shortest
/// noise windows ([`windows`]) at a station `delta_deg` (`delta_km`) from
/// `hypo`, P at `tp`, S and PP unknown — when the scale measures there:
/// configured, the focus no deeper than its limit, the station in its
/// distance range, and a P time for the body waves. What [`required_span`]
/// and the fetch planner ([`crate::fetch`]) read.
pub(crate) fn planned_windows(
    scale: TeleScale,
    hypo: &Hypocenter,
    delta_deg: f64,
    delta_km: f64,
    tp: Option<Epoch>,
    cfg: &MagnitudeConfig,
) -> Option<(TeleConfig, Window, Window)> {
    let c = cfg.tele(scale)?.with_defaults(scale);
    if hypo.depth_km > c.max_depth_km
        || !(delta_deg >= c.min_dist_deg && delta_deg <= c.max_dist_deg)
    {
        return None;
    }
    let (signal, noise) = windows(scale, tp, None, None, delta_km, hypo).ok()?;
    Some((c, signal, noise))
}

/// The instrument response the processing divides by: the poles and zeros
/// when the metadata has a usable set, else the scalar sensitivity. Its
/// input motion; accelerometers and unknown units are refused.
#[allow(clippy::type_complexity)]
pub(crate) fn instrument(
    resp: &ChannelResponse,
) -> Result<(GroundMotion, Box<dyn Fn(f64) -> Complex64>), SkipReason> {
    let paz = resp.paz.as_ref().filter(|p| {
        p.sensitivity.is_finite()
            && p.sensitivity != 0.0
            && p.normalization.is_finite()
            && p.normalization != 0.0
            && !matches!(p.input_units, ResponseUnits::Other(_))
    });
    let units = paz.map_or(&resp.units, |p| &p.input_units);
    let motion = match units {
        ResponseUnits::Velocity => GroundMotion::Velocity,
        ResponseUnits::Displacement => GroundMotion::Displacement,
        ResponseUnits::Acceleration => {
            return Err(SkipReason::WrongBand("accelerometer".into()));
        }
        ResponseUnits::Other(u) => {
            return Err(SkipReason::NoResponse(format!("RESP input unit {u}")));
        }
    };
    let f: Box<dyn Fn(f64) -> Complex64> = match paz {
        Some(p) => {
            let p = p.clone();
            Box::new(move |f| p.response(f))
        }
        None => {
            let s = resp.sensitivity;
            Box::new(move |_| Complex64::new(s, 0.0))
        }
    };
    Ok((motion, f))
}

/// The band preference of `scale`: lower ranks are tried first.
fn band_rank(scale: TeleScale, band: &str) -> usize {
    let order: &[&str] = if scale.is_surface_wave() {
        // The 1 Hz channel of a broadband sensor holds the surface waves
        // and is the cheapest to process.
        &["LH", "MH", "BH", "HH"]
    } else if scale.is_moment() {
        &["BH", "HH", "MH", "LH"]
    } else {
        &["BH", "HH", "SH", "EH", "MH"]
    };
    order.iter().position(|b| *b == band).unwrap_or(order.len())
}

/// One instrument's reading for `scale` at `site`.
fn tele_one(
    scale: TeleScale,
    site: &TeleSite<'_>,
    inst: &Instrument3C,
    hypo: &Hypocenter,
    cfg: &TeleConfig,
) -> Result<TeleReading, SkipReason> {
    if scale == TeleScale::Mwp {
        return crate::mwp::mwp_one(site, inst, hypo, cfg);
    }
    if scale == TeleScale::Mwpd {
        return crate::mwpd::mwpd_one(site, inst, hypo, cfg);
    }
    let band = inst.band().as_bytes();
    let (band_code, inst_code) = match band {
        [b, i] => (*b, *i),
        _ => return Err(SkipReason::WrongBand(format!("band {}", inst.band()))),
    };
    if inst_code == b'N' {
        return Err(SkipReason::WrongBand("accelerometer".into()));
    }
    if !matches!(inst_code, b'H' | b'L') {
        return Err(SkipReason::WrongBand("not a seismometer".into()));
    }
    let Some(Component { trace, response }) = inst.z.as_ref() else {
        return Err(SkipReason::WrongBand("no vertical channel".into()));
    };
    let resp = response
        .as_ref()
        .ok_or_else(|| SkipReason::NoResponse("no RESP epoch".into()))?;
    let (motion, response_fn) = instrument(resp)?;
    let fs = trace.rate;
    if scale.is_surface_wave() {
        if !matches!(band_code, b'B' | b'H' | b'M' | b'L') {
            return Err(SkipReason::WrongBand("short-period band".into()));
        }
    } else {
        if fs.is_nan() || fs < BODY_MIN_RATE_HZ {
            return Err(SkipReason::WrongBand(format!(
                "sampled below {BODY_MIN_RATE_HZ} Hz"
            )));
        }
        if scale == TeleScale::MbBb && matches!(band_code, b'E' | b'S') && resp.paz.is_none() {
            return Err(SkipReason::WrongBand(
                "short-period sensor without poles and zeros".into(),
            ));
        }
    }
    let (signal, noise) = windows(scale, site.tp, site.ts, site.tpp, site.delta_km, hypo)?;
    let need_start = noise.0 - cfg.taper_s;
    let need_end = signal.1 + cfg.taper_s;
    let tolerance = 1.0 / fs;
    if trace.end_exclusive() + tolerance < need_end {
        return Err(SkipReason::NoDataInWindow { need: need_end });
    }
    if trace.start - tolerance > need_start {
        return Err(SkipReason::RecordStartsLate { need: need_start });
    }
    let seg = cut(trace, need_start, need_end);
    let runs = finite_runs(&seg.data);
    if runs != 1 {
        return Err(SkipReason::Gaps(runs));
    }
    if seg
        .data
        .iter()
        .any(|v| f64::from(*v).abs() >= cfg.clip_counts)
    {
        return Err(SkipReason::Clipped);
    }
    // The body waves' P must be seen: its short-period onset.
    if !scale.is_surface_wave() {
        let tp = site.tp.ok_or(SkipReason::NoPTime)?;
        crate::mwpd::visible_p(trace, need_start, tp, cfg.clip_counts)?;
    }
    // Back as far as the noise window as long as the signal's needs, where
    // the record holds it (unbroken and unclipped, as `record_from` sees).
    let from = record_from(trace, signal, noise, cfg.taper_s, cfg.clip_counts);
    let seg = if from < need_start {
        cut(trace, from, need_end)
    } else {
        seg
    };
    let x: Vec<f64> = seg.data.iter().map(|v| f64::from(*v)).collect();
    let sim = scale.simulation();
    let output = if sim.is_some() {
        GroundMotion::Displacement
    } else {
        GroundMotion::Velocity
    };
    // The trace = counts × simulation / instrument: dividing by
    // `instrument / simulation` (the simulation of ground displacement).
    let y = remove_response_band(
        &x,
        fs,
        |f| match sim {
            Some(w) => response_fn(f) / w.response(f, GroundMotion::Displacement),
            None => response_fn(f),
        },
        motion,
        output,
        scale.pre_filt(fs),
        cfg.taper_s,
    )
    .map_err(|e| SkipReason::Failed(e.to_string()))?;
    let y: Vec<f64> = y.iter().map(|v| v * NM_PER_M).collect();
    let (extremes, crossings) = half_cycles(&y, seg.start, fs);
    let any = |_: f64| true;
    let signal_pair = if scale == TeleScale::Ms20 {
        match largest_pair(&extremes, &crossings, signal.0, signal.1, |t| {
            scale.period_ok(t)
        }) {
            Some(p) => p,
            None => {
                return Err(
                    match largest_pair(&extremes, &crossings, signal.0, signal.1, any) {
                        Some(p) => SkipReason::PeriodOutOfRange(p.period),
                        None => SkipReason::LowSnr(0.0),
                    },
                );
            }
        }
    } else {
        largest_pair(&extremes, &crossings, signal.0, signal.1, any)
            .ok_or(SkipReason::LowSnr(0.0))?
    };
    // Noise over as long a window as the signal's; where the record before
    // P is shorter, the signal's own reading over the same length.
    let (noise_win, compared) = equal_windows(signal, noise, seg.start, cfg.taper_s);
    let compared_amp = if compared.1 < signal.1 - 0.5 / fs {
        largest_pair(&extremes, &crossings, compared.0, compared.1, |t| {
            scale != TeleScale::Ms20 || scale.period_ok(t)
        })
        .map_or(0.0, |p| p.amplitude)
    } else {
        signal_pair.amplitude
    };
    let noise_amp = largest_pair(&extremes, &crossings, noise_win.0, noise_win.1, any)
        .map_or(0.0, |p| p.amplitude);
    let snr = if noise_amp > 0.0 {
        compared_amp / noise_amp
    } else {
        f64::INFINITY
    };
    if signal_pair.amplitude.is_nan() || signal_pair.amplitude <= 0.0 || snr < cfg.min_snr {
        return Err(SkipReason::LowSnr(if snr.is_finite() { snr } else { 0.0 }));
    }
    let t = signal_pair.period;
    if !scale.period_ok(t) {
        return Err(SkipReason::PeriodOutOfRange(t));
    }
    let amplitude = match sim {
        Some(w) => signal_pair.amplitude / w.magnification(t),
        None => signal_pair.amplitude,
    };
    let depth = hypo.depth_km;
    let value = match scale {
        TeleScale::Mb => mb_of(amplitude, t, site.delta_deg, depth),
        TeleScale::MbBb => mb_bb_of(amplitude, site.delta_deg, depth),
        TeleScale::Ms20 => Some(ms_20_of(amplitude, t, site.delta_deg)),
        TeleScale::MsBb => Some(ms_bb_of(amplitude, site.delta_deg)),
        // Measured by `crate::mwp::mwp_one` and `crate::mwpd::mwpd_one` above.
        TeleScale::Mwp | TeleScale::Mwpd => None,
    }
    .filter(|v| v.is_finite())
    .ok_or_else(|| SkipReason::Failed("outside the Q table".into()))?;
    Ok(TeleReading {
        station: site.station.clone(),
        channel: trace.nslc.cha.clone(),
        delta_deg: site.delta_deg,
        delta_km: site.delta_km,
        amplitude,
        period: t,
        time: signal_pair.time,
        snr,
        value,
        used: false,
    })
}

/// `scale` at every site: sites outside its distance range are skipped as
/// such; the others read their instruments in the scale's band preference
/// until one gives a reading. A focus deeper than `cfg.max_depth_km` gives
/// nothing ([`TeleResult::too_deep`]). The readings are combined by
/// `cfg.combine`.
pub fn measure_tele(
    scale: TeleScale,
    sites: &[TeleSite<'_>],
    hypo: &Hypocenter,
    cfg: &TeleConfig,
) -> TeleResult {
    let cfg = cfg.with_defaults(scale);
    let mut res = TeleResult::new(scale, cfg.clone(), hypo.time);
    if hypo.depth_km > cfg.max_depth_km {
        res.too_deep = true;
        return res;
    }
    for site in sites {
        if !(site.delta_deg >= cfg.min_dist_deg && site.delta_deg <= cfg.max_dist_deg) {
            res.skipped.push(TeleSkip {
                station: site.station.clone(),
                reason: SkipReason::OutOfRange,
            });
            continue;
        }
        let mut order: Vec<&Instrument3C> = site.instruments.iter().collect();
        order.sort_by(|a, b| {
            band_rank(scale, a.band())
                .cmp(&band_rank(scale, b.band()))
                .then(a.borehole.cmp(&b.borehole))
                .then(a.id.cmp(&b.id))
        });
        let mut why: Option<SkipReason> = None;
        let mut found = None;
        for inst in order {
            match tele_one(scale, site, inst, hypo, &cfg) {
                Ok(r) => {
                    found = Some(r);
                    break;
                }
                Err(reason) => {
                    res.notes
                        .push(format!("{}: {}", inst.id, reason.describe()));
                    let better = match &why {
                        None => true,
                        Some(SkipReason::WrongBand(_)) => {
                            !matches!(reason, SkipReason::WrongBand(_))
                        }
                        Some(_) => false,
                    };
                    if better {
                        why = Some(reason);
                    }
                }
            }
        }
        match found {
            Some(r) => res.stations.push(r),
            None => res.skipped.push(TeleSkip {
                station: site.station.clone(),
                reason: why.unwrap_or_else(|| SkipReason::WrongBand("no vertical channel".into())),
            }),
        }
    }
    if scale == TeleScale::Mwpd {
        crate::mwpd::correct(&mut res, hypo.depth_km);
    }
    res.combine();
    res
}

/// The scales' results ([`crate::MagnitudeReport`]'s `mb`, `mb_bb`,
/// `ms_20`, `ms_bb`, `mwp`, `mwpd`), `None` for those not configured.
#[derive(Clone, Debug, Default)]
pub(crate) struct TeleResults {
    pub(crate) mb: Option<TeleResult>,
    pub(crate) mb_bb: Option<TeleResult>,
    pub(crate) ms_20: Option<TeleResult>,
    pub(crate) ms_bb: Option<TeleResult>,
    pub(crate) mwp: Option<TeleResult>,
    pub(crate) mwpd: Option<TeleResult>,
}

/// The receiver of a station for the travel-time model.
fn receiver(s: &Station) -> Receiver {
    Receiver {
        id: s.id.to_string(),
        lat: s.lat,
        lon: s.lon,
        elev_km: s.elev_km(),
    }
}

/// The bounce points [`pp_time`] tries, as fractions of the way from the
/// epicentre: PP's surface reflection lies near the middle, a little nearer
/// the source for a deep focus.
const PP_BOUNCE: (f64, f64, usize) = (0.35, 0.65, 25);

/// The PP arrival time after the origin at `rcv` from `src` by `model`'s
/// first-arrival P: the quickest P from the focus to a surface point on the
/// great circle between them plus P from that point on (a surface source),
/// over the bounce points of [`PP_BOUNCE`]. `None` when the model has no
/// time for some leg tried, or the two coincide.
pub fn pp_time(model: &dyn TravelTimeModel, src: &Source, rcv: &Receiver) -> Option<f64> {
    let (km, az, _) = geo::distance_azimuth(src.lat, src.lon, rcv.lat, rcv.lon);
    if km.is_nan() || km <= 0.0 {
        return None;
    }
    let (lo, hi, n) = PP_BOUNCE;
    let mut best: Option<f64> = None;
    for k in 0..n {
        let x = km * (lo + (hi - lo) * k as f64 / (n - 1) as f64);
        let (lat, lon) = geo::destination(src.lat, src.lon, az, x);
        let bounce = Receiver {
            id: String::new(),
            lat,
            lon,
            elev_km: 0.0,
        };
        let up = model.travel_time(Phase::P, src, &bounce)?.time;
        let on = Source {
            lat,
            lon,
            depth_km: 0.0,
        };
        let t = up + model.travel_time(Phase::P, &on, rcv)?.time;
        if t.is_finite() && best.is_none_or(|b| t < b) {
            best = Some(t);
        }
    }
    best
}

/// Every configured teleseismic scale for `input`'s located event: the
/// candidates are the stations with vertical records (picked or not), P
/// their earliest P pick or the model's, S the model's
/// (`input.travel_times`; without one the body waves need a pick and the
/// surface-wave noise window ends before the origin), PP the model's
/// ([`pp_time`]) where Mwp measures. Only the stations inside some
/// configured scale's range have their records merged.
pub(crate) fn measure_all(input: &MagnitudeInput<'_>, cfg: &MagnitudeConfig) -> TeleResults {
    let mut out = TeleResults::default();
    let Some(origin) = input.event.origin.as_ref() else {
        return out;
    };
    let h = origin.hypo;
    let scales: Vec<(TeleScale, TeleConfig)> = TeleScale::ALL
        .into_iter()
        .filter_map(|s| cfg.tele(s).map(|c| (s, c.with_defaults(s))))
        .collect();
    if scales.is_empty() {
        return out;
    }
    let vertical: BTreeSet<StationId> = input
        .traces
        .iter()
        .filter(|t| !t.is_empty() && t.nslc.cha.len() == 3 && t.nslc.cha.ends_with('Z'))
        .map(|t| t.nslc.station_id())
        .collect();
    let mut seen = BTreeSet::new();
    let stations: Vec<(&Station, f64, f64)> = input
        .stations
        .iter()
        .filter(|s| vertical.contains(&s.id) && seen.insert(s.id.clone()))
        .map(|s| {
            (
                s,
                geo::distance_deg(h.lat, h.lon, s.lat, s.lon),
                geo::distance_km(h.lat, h.lon, s.lat, s.lon),
            )
        })
        .collect();
    let wanted: BTreeSet<StationId> = stations
        .iter()
        .filter(|(_, deg, _)| {
            scales.iter().any(|(_, c)| {
                h.depth_km <= c.max_depth_km && *deg >= c.min_dist_deg && *deg <= c.max_dist_deg
            })
        })
        .map(|(s, _, _)| s.id.clone())
        .collect();
    let mut groups = if wanted.is_empty() {
        BTreeMap::new()
    } else {
        group_channels(
            input.stations,
            input.traces,
            h.time,
            &cfg.borehole_locations,
            |nslc| nslc.cha.ends_with('Z') && wanted.contains(&nslc.station_id()),
        )
    };
    let mut pick_p: BTreeMap<StationId, Epoch> = BTreeMap::new();
    for p in input.event.picks.iter().filter(|p| p.phase == Phase::P) {
        let e = pick_p.entry(p.nslc.station_id()).or_insert(p.time);
        *e = e.min(p.time);
    }
    let src = Source {
        lat: h.lat,
        lon: h.lon,
        depth_km: h.depth_km,
    };
    let model_time = |phase: Phase, s: &Station| {
        input
            .travel_times
            .and_then(|m| m.travel_time(phase, &src, &receiver(s)))
            .map(|t| h.time + t.time)
            .filter(|t| t.is_finite())
    };
    let mwp_range = scales
        .iter()
        .find(|(s, _)| *s == TeleScale::Mwp)
        .map(|(_, c)| (c.min_dist_deg, c.max_dist_deg));
    let pp = |s: &Station, deg: f64| {
        let (lo, hi) = mwp_range?;
        if !(deg >= lo && deg <= hi) {
            return None;
        }
        let model = input.travel_times?;
        pp_time(model, &src, &receiver(s))
            .map(|t| h.time + t)
            .filter(|t| t.is_finite())
    };
    let instruments: Vec<(StationId, Vec<Instrument3C>)> = stations
        .iter()
        .map(|(s, _, _)| (s.id.clone(), groups.remove(&s.id).unwrap_or_default()))
        .collect();
    let mut sites: Vec<TeleSite> = stations
        .iter()
        .zip(&instruments)
        .map(|((s, deg, km), (_, inst))| {
            let near = wanted.contains(&s.id);
            TeleSite {
                station: s.id.clone(),
                instruments: inst,
                delta_deg: *deg,
                delta_km: *km,
                tp: pick_p
                    .get(&s.id)
                    .copied()
                    .or_else(|| near.then(|| model_time(Phase::P, s)).flatten()),
                ts: near.then(|| model_time(Phase::S, s)).flatten(),
                tpp: pp(s, *deg),
            }
        })
        .collect();
    sites.sort_by(|a, b| a.delta_deg.total_cmp(&b.delta_deg));
    for (scale, c) in scales {
        let r = Some(measure_tele(scale, &sites, &h, &c));
        match scale {
            TeleScale::Mb => out.mb = r,
            TeleScale::MbBb => out.mb_bb = r,
            TeleScale::Ms20 => out.ms_20 = r,
            TeleScale::MsBb => out.ms_bb = r,
            TeleScale::Mwp => out.mwp = r,
            TeleScale::Mwpd => out.mwpd = r,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::Combine;
    use qn_core::{Nslc, Paz, Trace};
    use qn_dsp::{irfft, next_pow2, rfft};

    const T0: f64 = 1_000_000.0;

    /// IASPEI's own worked numbers: the formulas term by term.
    #[test]
    fn station_formulas() {
        // mb: log10(1000/1) + Q(50°, 0) − 3 = 3 + 6.7 − 3.
        assert!((mb_of(1000.0, 1.0, 50.0, 0.0).unwrap() - 6.7).abs() < 1e-12);
        // Halving T adds log10 2.
        let a = mb_of(500.0, 0.5, 50.0, 0.0).unwrap();
        assert!((a - 6.7).abs() < 1e-12);
        assert!(mb_of(1000.0, 1.0, 19.0, 0.0).is_none());
        assert!(mb_of(1000.0, 1.0, 50.0, 701.0).is_none());
        // A focus above sea level reads the surface row.
        assert_eq!(mb_of(10.0, 1.0, 50.0, -1.0), mb_of(10.0, 1.0, 50.0, 0.0));
        // mB_BB: Vmax = 2π·1000 nm/s gives log10 1000 + Q − 3.
        let v = 2.0 * PI * 1000.0;
        assert!((mb_bb_of(v, 50.0, 0.0).unwrap() - 6.7).abs() < 1e-12);
        // Ms_20: A/T = 100 nm/s at 100°: 2 + 3.32 + 0.3.
        assert!((ms_20_of(2000.0, 20.0, 100.0) - (2.0 + 1.66 * 2.0 + 0.3)).abs() < 1e-12);
        // Ms_BB at 10°: log10(Vmax/2π) + 1.66 + 0.3.
        assert!((ms_bb_of(2.0 * PI * 1e3, 10.0) - (3.0 + 1.66 + 0.3)).abs() < 1e-12);
        // Ms_BB of a monochromatic wave equals Ms_20's log10(A/T) form:
        // Vmax/2π = A/T.
        let (amp, t) = (5000.0, 20.0);
        let vmax = 2.0 * PI * amp / t;
        assert!((ms_bb_of(vmax, 40.0) - ms_20_of(amp, t, 40.0)).abs() < 1e-12);
    }

    #[test]
    fn scales() {
        assert_eq!(TeleScale::Mb.mag_type().to_string(), "mb");
        assert_eq!(TeleScale::MsBb.mag_type(), MagType::MsBb);
        assert!(TeleScale::Ms20.is_surface_wave() && !TeleScale::MbBb.is_surface_wave());
        assert!(TeleScale::Mb.period_ok(2.99) && !TeleScale::Mb.period_ok(3.0));
        assert!(TeleScale::Ms20.period_ok(18.0) && TeleScale::Ms20.period_ok(22.0));
        assert!(!TeleScale::Ms20.period_ok(17.9));
        assert!(!TeleScale::MbBb.period_ok(0.2) && TeleScale::MbBb.period_ok(29.9));
        assert!(!TeleScale::MsBb.period_ok(3.0) && TeleScale::MsBb.period_ok(59.0));
        assert_eq!(TeleScale::Mb.period_text(), "<3 s");
        assert_eq!(TeleScale::Ms20.period_text(), "18–22 s");
        assert_eq!(TeleScale::MbBb.period_text(), "0.2–30 s");
        assert_eq!(TeleScale::MsBb.period_text(), "3–60 s");
        assert_eq!(
            TeleScale::Mb.bound_reason(6.0),
            Some(BoundReason::MbSaturation)
        );
        assert_eq!(TeleScale::Mb.bound_reason(5.99), None);
        assert_eq!(TeleScale::MbBb.bound_reason(7.99), None);
        assert_eq!(
            TeleScale::MsBb.bound_reason(8.0),
            Some(BoundReason::MsBbSaturation)
        );
        assert_eq!(TeleScale::Ms20.bound_reason(f64::NAN), None);
    }

    /// Half the peak-to-trough deflection and twice the peak–trough time of
    /// a sampled sine, the extremes refined between samples.
    #[test]
    fn peak_to_trough_of_a_sine() {
        let fs = 20.0;
        let y: Vec<f64> = (0..400)
            .map(|i| 3.0 * (2.0 * PI * 0.8 * i as f64 / fs + 0.3).sin())
            .collect();
        let p = peak_to_trough(&y, 0.0, fs, 2.0, 18.0).unwrap();
        assert!((p.amplitude - 3.0).abs() < 3e-3 * 3.0, "{p:?}");
        assert!((p.period - 1.25).abs() < 0.01, "{p:?}");
        // An asymmetric pair: (4 + 2)/2, the zero crossing between them.
        let y = [0.0, 1.0, 4.0, 1.0, -1.0, -2.0, -1.0, 0.5, 0.2];
        let p = peak_to_trough(&y, 10.0, 1.0, 10.0, 20.0).unwrap();
        assert!((p.amplitude - 3.0).abs() < 1e-12);
        assert!((p.period - 6.0).abs() < 1e-12);
        assert!((p.time - 13.5).abs() < 1e-12);
        // The window holds no crossing: nothing.
        assert!(peak_to_trough(&y, 10.0, 1.0, 10.0, 13.0).is_none());
        assert!(peak_to_trough(&[], 0.0, 1.0, 0.0, 1.0).is_none());
        assert!(peak_to_trough(&[1.0, 2.0, 1.0], 0.0, 1.0, 0.0, 3.0).is_none());
    }

    /// A broadband velocity sensor: 120 s, 0.707 critical, 1.5·10⁹ counts
    /// per m/s (STS-2-like), normalised at 1 Hz.
    fn bb_paz() -> Paz {
        let w = 2.0 * PI / 120.0;
        let mut p = Paz {
            zeros: vec![Complex64::new(0.0, 0.0); 2],
            poles: vec![
                Complex64::new(-0.707 * w, 0.707 * w),
                Complex64::new(-0.707 * w, -0.707 * w),
            ],
            normalization: 1.0,
            normalization_freq: 1.0,
            sensitivity: 1.5e9,
            sensitivity_freq: 1.0,
            input_units: ResponseUnits::Velocity,
            hertz: false,
        };
        p.normalization = p.computed_normalization();
        p
    }

    /// Ground displacement `u(t)` (m), recorded as velocity through `paz`
    /// (counts), computed in the frequency domain.
    fn record(u: &dyn Fn(f64) -> f64, start: f64, secs: f64, fs: f64, paz: &Paz) -> Vec<f32> {
        let n = (secs * fs) as usize;
        let d: Vec<f64> = (0..n).map(|i| u(start + i as f64 / fs)).collect();
        let nfft = next_pow2(2 * n);
        let mut spec = rfft(&d, nfft);
        for (k, c) in spec.iter_mut().enumerate() {
            let f = k as f64 * fs / nfft as f64;
            let s = Complex64::new(0.0, 2.0 * PI * f);
            *c *= s * paz.response(f);
        }
        irfft(&spec, nfft)[..n].iter().map(|v| *v as f32).collect()
    }

    /// A Hann-windowed sine of ground displacement amplitude `amp` (m),
    /// period `period`, `cycles` long, centred on `t_mid`.
    fn burst(amp: f64, period: f64, cycles: f64, t_mid: f64) -> impl Fn(f64) -> f64 {
        move |t: f64| {
            let half = 0.5 * cycles * period;
            let x = (t - t_mid) / half;
            if x.abs() >= 1.0 {
                return 0.0;
            }
            amp * 0.5 * (1.0 + (PI * x).cos()) * (2.0 * PI * (t - t_mid) / period).sin()
        }
    }

    fn vertical(cha: &str, start: f64, fs: f64, data: Vec<f32>, paz: Option<Paz>) -> Instrument3C {
        let sensitivity = paz.as_ref().map_or(1.5e9, |p| p.sensitivity);
        Instrument3C {
            id: format!("A..{}", &cha[..2]),
            borehole: false,
            z: Some(Component {
                trace: Trace::new(Nslc::new("XX", "A", "", cha), start, fs, data),
                response: Some(ChannelResponse {
                    sensitivity,
                    units: ResponseUnits::Velocity,
                    paz,
                }),
            }),
            n: None,
            e: None,
        }
    }

    fn hypo(depth_km: f64) -> Hypocenter {
        Hypocenter {
            time: T0,
            lat: 0.0,
            lon: 0.0,
            depth_km,
        }
    }

    /// A site at 30°: P 370 s, S 670 s after the origin.
    fn site(instruments: &[Instrument3C], delta_deg: f64) -> TeleSite<'_> {
        TeleSite {
            station: StationId::new("XX", "A"),
            instruments,
            delta_deg,
            delta_km: delta_deg * geo::KM_PER_DEG,
            tp: Some(T0 + 370.0),
            ts: Some(T0 + 670.0),
            tpp: None,
        }
    }

    /// A 1 s P wave of 100 nm ground displacement through a broadband
    /// sensor's poles and zeros: the WWSSN-SP simulation, divided by its
    /// magnification at the measured period, gives back 100 nm (2 %), and
    /// mb its formula.
    #[test]
    fn mb_recovers_the_ground_amplitude() {
        let fs = 40.0;
        let paz = bb_paz();
        let u = burst(100e-9, 1.0, 30.0, T0 + 390.0);
        let data = record(&u, T0 + 250.0, 250.0, fs, &paz);
        let inst = [vertical("BHZ", T0 + 250.0, fs, data, Some(paz))];
        let cfg = TeleConfig::standard(TeleScale::Mb);
        let r = measure_tele(TeleScale::Mb, &[site(&inst, 30.0)], &hypo(10.0), &cfg);
        assert_eq!(r.n, 1, "{:?} {:?}", r.skipped, r.notes);
        let s = &r.stations[0];
        assert!((s.amplitude / 100.0 - 1.0).abs() < 0.02, "{s:?}");
        assert!((s.period - 1.0).abs() < 0.03, "{s:?}");
        assert_eq!(s.channel, "BHZ");
        let want = mb_of(s.amplitude, s.period, 30.0, 10.0).unwrap();
        assert!((s.value - want).abs() < 1e-12);
        assert!((r.value - (100.0f64).log10() - q_pz(30.0, 10.0).unwrap() + 3.0).abs() < 0.03);
        assert!(r.diagnostic(true).is_none());
        assert!(r.qualifier().is_some_and(|q| !q.is_flagged()));
        let m = r.to_magnitude().unwrap();
        assert_eq!(m.mag_type, MagType::Mb);
        assert_eq!(m.station_magnitudes[0].period, Some(s.period));
    }

    /// A 20 s Rayleigh wave of 10 μm through the same sensor, read through
    /// the WWSSN-LP simulation: 10 μm back (2 %); scalar sensitivity alone
    /// reads it too (the sensor is flat at 20 s within 0.1 %).
    #[test]
    fn ms_20_recovers_the_ground_amplitude() {
        let fs = 1.0;
        let paz = bb_paz();
        // 30°: the window runs 741–1394 s after the origin; the record
        // holds a noise window as long before P − 5 s, and the taper.
        let u = burst(10e-6, 20.0, 12.0, T0 + 1000.0);
        let start = T0 - 400.0;
        let data = record(&u, start, 1950.0, fs, &paz);
        let cfg = TeleConfig::standard(TeleScale::Ms20);
        for with_paz in [true, false] {
            let inst = [vertical(
                "LHZ",
                start,
                fs,
                data.clone(),
                with_paz.then(|| paz.clone()),
            )];
            let r = measure_tele(TeleScale::Ms20, &[site(&inst, 30.0)], &hypo(10.0), &cfg);
            assert_eq!(r.n, 1, "{:?} {:?}", r.skipped, r.notes);
            let s = &r.stations[0];
            assert!((s.amplitude / 1e4 - 1.0).abs() < 0.02, "{with_paz}: {s:?}");
            assert!((s.period - 20.0).abs() < 0.5, "{s:?}");
            let want = ms_20_of(s.amplitude, s.period, 30.0);
            assert!((s.value - want).abs() < 1e-12);
        }
    }

    /// The noise window a reading is compared with: as long as the signal
    /// window when that is longer, ending 5 s before P; the standard 55 s
    /// when the signal's is shorter; from the taper's end when the record
    /// starts later, the signal's reading then over as long a stretch from
    /// its start.
    #[test]
    fn equal_noise_windows() {
        let noise = (T0 + 310.0, T0 + 365.0);
        // Ms at 30°: 653 s of surface waves, a record from long before.
        let signal = (T0 + 741.0, T0 + 1394.0);
        assert_eq!(
            equal_windows(signal, noise, T0 - 400.0, 60.0),
            ((T0 - 288.0, T0 + 365.0), signal)
        );
        // The record from T0 + 150 s: 195 s of noise after the taper, and
        // the surface waves' first 195 s.
        assert_eq!(
            equal_windows(signal, noise, T0 + 150.0, 20.0),
            ((T0 + 170.0, T0 + 365.0), (T0 + 741.0, T0 + 936.0))
        );
        // A 30 s window: the standard noise window and the whole signal.
        let short = (T0 + 369.0, T0 + 399.0);
        assert_eq!(
            equal_windows(short, noise, T0 + 250.0, 20.0),
            (noise, short)
        );
    }

    /// How far back a reading's record reaches: a noise window as long as
    /// the signal's plus the taper, on a sample; no further than the
    /// record's start, a gap or a clipped sample; the shortest noise
    /// window's start when the signal's is no longer, or the record starts
    /// after that (which the caller reports).
    #[test]
    fn record_from_reaches_back() {
        let fs = 20.0;
        let trace = |start: f64, secs: f64| {
            Trace::new(
                Nslc::new("XX", "A", "", "BHZ"),
                start,
                fs,
                vec![1.0; (secs * fs) as usize],
            )
        };
        // Mwp: 121 s from P − 1 s, P at 400 s.
        let (signal, noise) = ((T0 + 399.0, T0 + 520.0), (T0 + 340.0, T0 + 395.0));
        let need = T0 + 320.0;
        let long = trace(T0 + 100.0, 600.0);
        let from = record_from(&long, signal, noise, 20.0, 8e6);
        assert!((from - (T0 + 395.0 - 121.0 - 20.0)).abs() < 1e-9, "{from}");
        let late = trace(T0 + 300.0, 400.0);
        assert_eq!(record_from(&late, signal, noise, 20.0, 8e6), T0 + 300.0);
        // A gap at 280 s, then a clipped sample there: from the next one.
        let mut broken = long.clone();
        let i = (180.0 * fs) as usize;
        for bad in [f32::NAN, 9e6] {
            broken.data[i] = bad;
            let from = record_from(&broken, signal, noise, 20.0, 8e6);
            assert!(
                (from - (T0 + 280.0 + 1.0 / fs)).abs() < 1e-9,
                "{bad}: {from}"
            );
        }
        let short = (T0 + 399.0, T0 + 430.0);
        assert_eq!(record_from(&long, short, noise, 20.0, 8e6), need);
        let after = trace(T0 + 330.0, 400.0);
        assert_eq!(record_from(&after, signal, noise, 20.0, 8e6), need);
    }

    /// A record holding less before P than the surface waves' window is
    /// long: the noise window starts at its taper, and the signal compared
    /// with it is the window's start, as long — a Rayleigh wave arriving
    /// later is not read (low SNR); from long before P it is.
    #[test]
    fn a_short_record_before_p_compares_the_window_s_start() {
        let fs = 1.0;
        let paz = bb_paz();
        // 30°: the window runs 741–1394 s; the wave 1080–1320 s.
        let u = burst(10e-6, 20.0, 12.0, T0 + 1200.0);
        let cfg = TeleConfig::standard(TeleScale::MsBb);
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut read = |start: f64| {
            let data: Vec<f32> = record(&u, start, T0 + 1550.0 - start, fs, &paz)
                .iter()
                .map(|v| {
                    seed = seed
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1_442_695_040_888_963_407);
                    v + (40.0 * ((seed >> 11) as f64 / (1u64 << 53) as f64) - 20.0) as f32
                })
                .collect();
            let inst = [vertical("LHZ", start, fs, data, Some(paz.clone()))];
            measure_tele(TeleScale::MsBb, &[site(&inst, 30.0)], &hypo(10.0), &cfg)
        };
        let long = read(T0 - 400.0);
        assert_eq!(long.n, 1, "{:?} {:?}", long.skipped, long.notes);
        assert!(long.stations[0].snr > 20.0, "{:?}", long.stations[0]);
        // From T0 + 150 s: 195 s of noise against 741–936 s.
        let short = read(T0 + 150.0);
        assert_eq!(short.n, 0);
        assert!(
            matches!(short.skipped[0].reason, SkipReason::LowSnr(r) if r < 2.0),
            "{:?}",
            short.skipped
        );
    }

    /// The broadband scales read the peak ground velocity: a 6 s P wave and
    /// a 20 s Rayleigh wave.
    #[test]
    fn broadband_scales_read_ground_velocity() {
        let paz = bb_paz();
        let fs = 20.0;
        let u = burst(1e-6, 6.0, 10.0, T0 + 420.0);
        let data = record(&u, T0 + 250.0, 400.0, fs, &paz);
        let inst = [vertical("BHZ", T0 + 250.0, fs, data, Some(paz.clone()))];
        let r = measure_tele(
            TeleScale::MbBb,
            &[site(&inst, 30.0)],
            &hypo(10.0),
            &TeleConfig::standard(TeleScale::MbBb),
        );
        assert_eq!(r.n, 1, "{:?} {:?}", r.skipped, r.notes);
        let vmax = 2.0 * PI * 1000.0 / 6.0;
        let s = &r.stations[0];
        assert!((s.amplitude / vmax - 1.0).abs() < 0.02, "{s:?} vs {vmax}");
        let u = burst(10e-6, 20.0, 12.0, T0 + 1000.0);
        let data = record(&u, T0 + 150.0, 1400.0, 1.0, &paz);
        let inst = [vertical("LHZ", T0 + 150.0, 1.0, data, Some(paz))];
        let r = measure_tele(
            TeleScale::MsBb,
            &[site(&inst, 30.0)],
            &hypo(10.0),
            &TeleConfig::standard(TeleScale::MsBb),
        );
        assert_eq!(r.n, 1, "{:?} {:?}", r.skipped, r.notes);
        let vmax = 2.0 * PI * 1e4 / 20.0;
        assert!((r.stations[0].amplitude / vmax - 1.0).abs() < 0.02);
    }

    /// Out of range, too deep, accelerometers, short-period bands, low
    /// rates, short records, late records, noise, wrong periods: each
    /// skipped with its reason, and the diagnostics say so.
    #[test]
    fn skips_and_diagnostics() {
        let paz = bb_paz();
        let fs = 20.0;
        let u = burst(100e-9, 1.0, 30.0, T0 + 390.0);
        let data = record(&u, T0 + 250.0, 250.0, fs, &paz);
        let good = [vertical(
            "BHZ",
            T0 + 250.0,
            fs,
            data.clone(),
            Some(paz.clone()),
        )];
        let one = |inst: &[Instrument3C], delta: f64, scale: TeleScale, depth: f64| {
            measure_tele(
                scale,
                &[site(inst, delta)],
                &hypo(depth),
                &TeleConfig::standard(scale),
            )
        };
        let reason = |r: &TeleResult| r.skipped.first().map(|s| s.reason.clone());
        // 15°: out of range for mb.
        let r = one(&good, 15.0, TeleScale::Mb, 10.0);
        assert_eq!(reason(&r), Some(SkipReason::OutOfRange));
        let d = r.diagnostic(true).unwrap();
        assert_eq!(
            (d.mag_type.as_str(), d.reason.as_str()),
            ("mb", "out_of_range")
        );
        assert_eq!(d.detail.as_deref(), Some("20°–100°"));
        // No records at all.
        assert_eq!(r.diagnostic(false).unwrap().reason, "no_waveforms");
        // Ms at 100 km depth: too deep, nothing read.
        let r = one(&good, 30.0, TeleScale::MsBb, 100.0);
        assert!(r.too_deep && r.skipped.is_empty());
        let d = r.diagnostic(true).unwrap();
        assert_eq!(
            (d.reason.as_str(), d.detail.as_deref()),
            ("too_deep", Some("≤60 km"))
        );
        // An accelerometer, by code and by units.
        let acc = [vertical(
            "HNZ",
            T0 + 250.0,
            fs,
            data.clone(),
            Some(paz.clone()),
        )];
        let r = one(&acc, 30.0, TeleScale::Mb, 10.0);
        assert_eq!(
            reason(&r),
            Some(SkipReason::WrongBand("accelerometer".into()))
        );
        assert_eq!(r.diagnostic(true).unwrap().reason, "wrong_band");
        let mut acc_units = good.clone();
        if let Some(z) = acc_units[0].z.as_mut()
            && let Some(resp) = z.response.as_mut()
        {
            resp.paz = None;
            resp.units = ResponseUnits::Acceleration;
        }
        assert_eq!(
            reason(&one(&acc_units, 30.0, TeleScale::Mb, 10.0)),
            Some(SkipReason::WrongBand("accelerometer".into()))
        );
        // No response.
        let mut no_resp = good.clone();
        if let Some(z) = no_resp[0].z.as_mut() {
            z.response = None;
        }
        let r = one(&no_resp, 30.0, TeleScale::Mb, 10.0);
        assert_eq!(r.diagnostic(true).unwrap().reason, "no_response");
        // A short-period band for Ms; a 1 Hz channel for mb.
        let sp = [vertical(
            "SHZ",
            T0 + 250.0,
            fs,
            data.clone(),
            Some(paz.clone()),
        )];
        let r = one(&sp, 30.0, TeleScale::Ms20, 10.0);
        assert_eq!(
            reason(&r),
            Some(SkipReason::WrongBand("short-period band".into()))
        );
        let lh = [vertical(
            "LHZ",
            T0 + 250.0,
            1.0,
            vec![0.0; 250],
            Some(paz.clone()),
        )];
        let r = one(&lh, 30.0, TeleScale::Mb, 10.0);
        assert!(matches!(reason(&r), Some(SkipReason::WrongBand(_))));
        // The SP sensor reads mb (its poles and zeros restitute it).
        assert_eq!(one(&sp, 30.0, TeleScale::Mb, 10.0).n, 1);
        // mB_BB from a short-period sensor needs its poles and zeros.
        let mut sp_flat = sp.clone();
        if let Some(z) = sp_flat[0].z.as_mut()
            && let Some(resp) = z.response.as_mut()
        {
            resp.paz = None;
        }
        assert!(matches!(
            reason(&one(&sp_flat, 30.0, TeleScale::MbBb, 10.0)),
            Some(SkipReason::WrongBand(_))
        ));
        // The record ends before the surface waves: the time it would have
        // to reach, as seconds after the origin.
        let r = one(&good, 30.0, TeleScale::MsBb, 10.0);
        let need = T0 + 30.0 * geo::KM_PER_DEG / 2.5 + 60.0 + 60.0;
        assert_eq!(reason(&r), Some(SkipReason::NoDataInWindow { need }));
        let d = r.diagnostic(true).unwrap();
        assert_eq!(d.reason, "no_data_in_window");
        assert_eq!(d.detail, Some(format!("{:.0}", (need - T0).ceil())));
        // A record starting after the noise window.
        let late = [vertical(
            "BHZ",
            T0 + 340.0,
            fs,
            data[1800..].to_vec(),
            Some(paz.clone()),
        )];
        let r = one(&late, 30.0, TeleScale::Mb, 10.0);
        assert_eq!(
            reason(&r),
            Some(SkipReason::RecordStartsLate {
                need: T0 + 370.0 - 70.0
            })
        );
        let d = r.diagnostic(true).unwrap();
        assert_eq!(
            (d.reason.as_str(), d.detail.as_deref()),
            ("record_starts_late", Some("70 s"))
        );
        // Noise as large as the signal.
        let noisy = record(
            &|t| burst(100e-9, 1.0, 30.0, T0 + 390.0)(t) + burst(100e-9, 1.0, 40.0, T0 + 335.0)(t),
            T0 + 250.0,
            250.0,
            fs,
            &paz,
        );
        let inst = [vertical("BHZ", T0 + 250.0, fs, noisy, Some(paz.clone()))];
        let r = one(&inst, 30.0, TeleScale::Mb, 10.0);
        assert!(
            matches!(reason(&r), Some(SkipReason::LowSnr(x)) if x < 2.0),
            "{r:?}"
        );
        assert_eq!(r.diagnostic(true).unwrap().reason, "low_snr");
        // A 5 s P wave: beyond mb's 3 s.
        let long = record(
            &burst(1e-6, 5.0, 8.0, T0 + 400.0),
            T0 + 250.0,
            250.0,
            fs,
            &paz,
        );
        let inst = [vertical("BHZ", T0 + 250.0, fs, long, Some(paz.clone()))];
        let r = one(&inst, 30.0, TeleScale::Mb, 10.0);
        assert!(
            matches!(reason(&r), Some(SkipReason::PeriodOutOfRange(t)) if t > 3.0),
            "{r:?}"
        );
        let d = r.diagnostic(true).unwrap();
        assert_eq!(
            (d.reason.as_str(), d.detail.as_deref()),
            ("period_out_of_range", Some("<3 s"))
        );
        // Gaps and clipping.
        let mut gappy = data.clone();
        gappy[2600] = f32::NAN;
        let inst = [vertical("BHZ", T0 + 250.0, fs, gappy, Some(paz.clone()))];
        assert_eq!(
            reason(&one(&inst, 30.0, TeleScale::Mb, 10.0)),
            Some(SkipReason::Gaps(2))
        );
        let mut clipped = data;
        clipped[2700] = 9e6;
        let inst = [vertical("BHZ", T0 + 250.0, fs, clipped, Some(paz))];
        assert_eq!(
            reason(&one(&inst, 30.0, TeleScale::Mb, 10.0)),
            Some(SkipReason::Clipped)
        );
    }

    /// The network value is the median; below the minimum, none, and the
    /// diagnostic says too few.
    #[test]
    fn network_value() {
        let reading = |v: f64| TeleReading {
            station: StationId::new("XX", "A"),
            channel: "BHZ".into(),
            delta_deg: 40.0,
            delta_km: 4448.0,
            amplitude: 1.0,
            period: 1.0,
            time: 0.0,
            snr: 10.0,
            value: v,
            used: false,
        };
        let mut r = TeleResult::new(TeleScale::Mb, TeleConfig::standard(TeleScale::Mb), 0.0);
        r.stations = [5.0, 5.4, 5.2].map(reading).to_vec();
        r.combine();
        assert!((r.value - 5.2).abs() < 1e-12 && r.n == 3);
        r.config.combine = Combine::Mean;
        r.combine();
        assert!((r.value - 5.2).abs() < 1e-12);
        r.config.min_stations = 4;
        r.combine();
        assert!(r.value.is_nan());
        let d = r.diagnostic(true).unwrap();
        assert_eq!(
            (d.reason.as_str(), d.n_valid, d.min_stations),
            ("too_few_stations", 3, 4)
        );
        let empty = TeleResult::new(TeleScale::Mb, TeleConfig::standard(TeleScale::Mb), 0.0);
        assert_eq!(empty.diagnostic(true).unwrap().reason, "wrong_band");
    }

    /// The record the defaults need, term by term: P − 60 s noise − 60 s
    /// taper to origin + Δkm / 2.5 + 60 s tail + 60 s taper for a shallow
    /// focus (the surface waves' taper is the longer); the body waves, Mwp
    /// and Mwpd alone for a deep one; 160° inside the cap, which only a wider
    /// range than the standard's reaches; nothing nearer than 2°.
    #[test]
    fn required_span_of_the_default_scales() {
        let cfg = MagnitudeConfig::default();
        let span = |deg: f64, tp: Option<f64>, depth: f64| {
            required_span(&hypo(depth), deg, deg * geo::KM_PER_DEG, tp, &cfg)
                .map(|(a, b)| (a - T0, b - T0))
        };
        let close = |got: Option<(f64, f64)>, want: (f64, f64)| {
            let (a, b) = got.expect("a span");
            assert!(
                (a - want.0).abs() < 1e-6 && (b - want.1).abs() < 1e-6,
                "{a} {b} vs {want:?}"
            );
        };
        // 2°: Ms_BB alone (from 2°), P 30 s after the origin.
        close(
            span(2.0, Some(T0 + 30.0), 10.0),
            (30.0 - 120.0, 2.0 * geo::KM_PER_DEG / 2.5 + 120.0),
        );
        // 30°: every scale; the surface waves start and end it.
        close(
            span(30.0, Some(T0 + 370.0), 10.0),
            (370.0 - 120.0, 30.0 * geo::KM_PER_DEG / 2.5 + 120.0),
        );
        // Without a P time the surface waves count from the origin and the
        // body waves are left out.
        close(
            span(30.0, None, 10.0),
            (-120.0, 30.0 * geo::KM_PER_DEG / 2.5 + 120.0),
        );
        // 150°: the surface waves alone (the body waves end at 100°).
        close(
            span(150.0, Some(T0 + 1_150.0), 10.0),
            (1_150.0 - 120.0, 150.0 * geo::KM_PER_DEG / 2.5 + 120.0),
        );
        // 160°: Δkm / 2.5 + 120 s is 7236 s, inside the cap.
        const { assert!(160.0 * geo::KM_PER_DEG / 2.5 + 120.0 < SPAN_MAX_AFTER_ORIGIN_S) };
        close(
            span(160.0, Some(T0 + 1_200.0), 10.0),
            (1_200.0 - 120.0, 160.0 * geo::KM_PER_DEG / 2.5 + 120.0),
        );
        // Ms_BB out to 180° (8126 s): capped.
        let antipode = MagnitudeConfig {
            ms_bb: Some(TeleConfig {
                max_dist_deg: 180.0,
                ..TeleConfig::default()
            }),
            ..MagnitudeConfig::default()
        };
        assert_eq!(
            required_span(
                &hypo(10.0),
                180.0,
                180.0 * geo::KM_PER_DEG,
                Some(T0 + 1_300.0),
                &antipode
            ),
            Some((T0 + 1_300.0 - 120.0, T0 + SPAN_MAX_AFTER_ORIGIN_S))
        );
        // A deep focus (no surface waves): Mwp's and Mwpd's 60 s noise with
        // their 20 s taper (mB_BB's: 10 s), to Mwpd's end at the S bound,
        // 1.9 × P's travel time, plus its taper.
        close(
            span(30.0, Some(T0 + 370.0), 100.0),
            (290.0, S_OVER_P_BOUND * 370.0 + 20.0),
        );
        // 3°: Mwp and Mwpd start at 5°, so nothing for a deep focus …
        assert_eq!(span(3.0, Some(T0 + 45.0), 100.0), None);
        // … and at 102° Mwp alone (Mwpd stops at 90°).
        close(span(102.0, Some(T0 + 830.0), 100.0), (750.0, 970.0));
        // … and nothing without a P time.
        assert_eq!(span(30.0, None, 100.0), None);
        // Nearer than 2° or beyond 160°: no scale measures the station.
        assert_eq!(span(1.99, Some(T0 + 29.0), 10.0), None);
        assert_eq!(span(0.5, None, 10.0), None);
        assert_eq!(span(161.0, Some(T0 + 1_200.0), 10.0), None);
        assert_eq!(span(f64::NAN, None, 10.0), None);
        // The scales switched off measure nothing; settings change the taper.
        let body = MagnitudeConfig {
            ms_20: None,
            ms_bb: None,
            mwp: None,
            mwpd: None,
            mb: Some(TeleConfig {
                taper_s: 30.0,
                ..TeleConfig::default()
            }),
            ..MagnitudeConfig::default()
        };
        let h = hypo(10.0);
        let km = 30.0 * geo::KM_PER_DEG;
        assert_eq!(
            required_span(&h, 30.0, km, Some(T0 + 370.0), &body),
            Some((T0 + 370.0 - 90.0, T0 + 500.0))
        );
        assert_eq!(
            required_span(&h, 10.0, km / 3.0, Some(T0 + 140.0), &body),
            None
        );
        let none = MagnitudeConfig {
            mb: None,
            mb_bb: None,
            ..body
        };
        assert_eq!(required_span(&h, 30.0, km, Some(T0 + 370.0), &none), None);
    }
}
