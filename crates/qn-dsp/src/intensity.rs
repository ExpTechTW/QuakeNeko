//! Multi-country seismic intensity and strong-motion engineering analysis.
//!
//! Implements:
//! - Taiwan CWA 2020 seismic intensity (causal 10 Hz LPF / 0.075 Hz HPF,
//!   official PGA/PGV lookup table, continuous reference intensity, per-tier durations)
//! - Taiwan CWA pre-2020 seismic intensity (in force until 2019-12-31): classes
//!   `0`..`7` from PGA alone, the largest of the three axes' own unfiltered peaks
//! - Japan JMA seismic intensity (FFT `FL·FH·FF` filter, 0.3 s cumulative
//!   threshold, realtime intensity curve, official JMA displacement recurrence)
//! - Japan JMA Long-Period Ground Motion (LPGM, classes 0–4 across 1.6–7.8 s)
//! - China CSIS (GB/T 17742-2020 strict minimum-phase 0.1–10 Hz bandpass)
//! - Japan NIED (unfiltered PGA + zero-phase Butterworth HPF PGV)
//! - USGS Modified Mercalli Intensity (Worden et al. 2012)
//! - Fourier Amplitude Spectrum (0.4 Hz Parzen smoothing), Response Spectra
//!   (`Sv` & `Sa`, h = 5%, Nigam-Jennings SDOF), HVSR (Nakamura H/V ratio),
//!   Arias Intensity, Husid cumulative energy curve, `D_5-95` / `D_5-75`, CAV,
//!   and bracketed durations.

use std::f64::consts::PI;

use num_complex::Complex64;
use serde::Serialize;

use crate::butter::{Band, Sos, butter};
use crate::calculus::cumulative_trapezoid;
use crate::detrend::demean;
use crate::filter::{sosfilt, sosfiltfilt};
use crate::spectrum::{irfft, rfft};

/// Standard gravity in `cm/s²` (`gal`).
const G_GAL: f64 = 980.665;

/// Intensity class labels shared by CWA and JMA (`0`..`7`).
pub const INTENSITY_LEVELS: [&str; 10] = ["0", "1", "2", "3", "4", "5-", "5+", "6-", "6+", "7"];

/// CWA 2020 PGA lower bounds (gal) for classes `1`..`7`.
pub const CWA_PGA_BOUNDS: [f64; 9] = [0.8, 2.5, 8.0, 25.0, 80.0, 140.0, 250.0, 440.0, 800.0];
/// CWA 2020 PGV lower bounds (cm/s) for classes `1`..`7`.
pub const CWA_PGV_BOUNDS: [f64; 9] = [0.2, 0.7, 1.9, 5.7, 15.0, 30.0, 50.0, 80.0, 140.0];
/// CWA pre-2020 PGA lower bounds (gal) for classes `1`..`7`: the scale in
/// force until 2019-12-31, read from PGA alone ([`cwa_old_pga`]).
pub const CWA_OLD_PGA_BOUNDS: [f64; 7] = [0.8, 2.5, 8.0, 25.0, 80.0, 250.0, 400.0];
/// JMA continuous intensity lower bounds for classes `0`..`7`.
pub const JMA_LOWER_BOUNDS: [f64; 10] = [0.0, 0.5, 1.5, 2.5, 3.5, 4.5, 5.0, 5.5, 6.0, 6.5];

/// LPGM 32-period index ranges for 1s..7s period bands.
const LPGM_BANDS: [(usize, usize); 7] = [
    (0, 2),
    (2, 7),
    (7, 12),
    (12, 17),
    (17, 22),
    (22, 27),
    (27, 32),
];

/// Peak absolute value per axis (`EW`, `NS`, `UD`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct AxisPeaks {
    pub ew: f64,
    pub ns: f64,
    pub ud: f64,
}

/// Duration (seconds) spent at or above each intensity level (`0`..`7`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TierDuration {
    pub level: String,
    pub cwa_s: f64,
    pub jma_s: f64,
}

/// Taiwan CWA 2020 analysis result.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CwaAnalysis {
    pub intensity: f64,
    pub class_label: String,
    pub pga_gal: f64,
    pub pgv_cm_s: f64,
    pub pgd_cm: f64,
    pub pga_time_s: f64,
    pub pgv_time_s: f64,
    pub pgd_time_s: f64,
    pub max_acc: AxisPeaks,
    pub max_vel: AxisPeaks,
    pub max_disp: AxisPeaks,
    /// True when PGA >= 80 gal (tier determined by PGV table).
    pub uses_pgv: bool,
}

/// Taiwan CWA pre-2020 analysis result: the scale in force until 2019-12-31,
/// read from the largest single-axis PGA, unfiltered ([`cwa_old_pga`]).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CwaOldAnalysis {
    /// Reference value only ([`cwa_old_intensity`]); the class comes from
    /// the PGA table.
    pub intensity: f64,
    /// `0`..`7` ([`cwa_old_class`]).
    pub class_label: String,
    /// The largest of the three axes' own peaks, not their vector sum.
    pub pga_gal: f64,
}

/// Japan JMA analysis result.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct JmaAnalysis {
    pub intensity: f64,
    pub class_label: String,
    pub feature_acc_gal: f64,
    pub pga_gal: f64,
    pub pgv_cm_s: f64,
    pub pgd_cm: f64,
    pub max_acc: AxisPeaks,
    pub max_vel: AxisPeaks,
    pub max_disp: AxisPeaks,
}

/// Japan JMA Long-Period Ground Motion (LPGM, 1.6–7.8 s) result.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LpgmAnalysis {
    pub max_sva_cm_s: f64,
    pub class_level: u8,
    pub periods_s: Vec<f64>,
    pub sva_cm_s: Vec<f64>,
    /// Maximum `Sva` (cm/s) for 1s, 2s, ..., 7s period bands.
    pub sva_by_band: [f64; 7],
    /// LPGM class (`0`..`4`) for 1s, 2s, ..., 7s period bands.
    pub class_by_band: [u8; 7],
}

/// China CSIS (GB/T 17742-2020) result.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CsisAnalysis {
    pub available: bool,
    pub intensity: f64,
    pub level: u8,
    pub roman: String,
    pub pga_m_s2: f64,
    pub pgv_m_s: f64,
    pub max_acc_m_s2: AxisPeaks,
    pub max_vel_m_s: AxisPeaks,
}

/// Japan NIED (K-NET / KiK-net) result.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NiedAnalysis {
    pub pga_gal: f64,
    pub pgv_cm_s: f64,
    pub max_acc: AxisPeaks,
    pub max_vel: AxisPeaks,
}

/// USGS Modified Mercalli Intensity (Worden et al. 2012) result.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MmiAnalysis {
    /// False without a horizontal component to read.
    pub available: bool,
    pub intensity: f64,
    pub level: u8,
    pub roman: String,
    pub from_pga: f64,
    pub from_pgv: f64,
}

/// Engineering ground-motion intensity & duration parameters.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EngineeringMetrics {
    /// Arias Intensity `I_a` (m/s) per axis and total 3D sum.
    pub arias_total_m_s: f64,
    pub arias_axis_m_s: AxisPeaks,
    /// Cumulative Absolute Velocity `CAV` (cm/s) for 3D vector and per axis.
    pub cav_cm_s: f64,
    pub cav_g_s: f64,
    pub cav_axis_cm_s: AxisPeaks,
    /// Trifunac-Brady significant duration `D_5-95` (s) and start/end offsets.
    pub d_5_95_s: f64,
    pub t_5_s: f64,
    pub t_75_s: f64,
    pub t_95_s: f64,
    /// Significant duration `D_5-75` (s).
    pub d_5_75_s: f64,
    /// Bracketed duration (s) where vector acceleration >= 5 gal and >= 0.05g.
    pub bracketed_5gal_s: f64,
    pub bracketed_005g_s: f64,
    /// RMS acceleration (gal) across `D_5-95`.
    pub rms_acc_gal: f64,
    /// Dominant Fourier frequency (Hz) per axis.
    pub dominant_freq_hz: AxisPeaks,
    /// HVSR site resonance frequency `f0` (Hz) and peak H/V ratio `A0`.
    pub hvsr_f0_hz: Option<f64>,
    pub hvsr_a0: Option<f64>,
}

/// Compact downsampled time series for fast canvas plotting.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PlotSeries {
    pub t_s: Vec<f64>,
    pub ns: Vec<f64>,
    pub ew: Vec<f64>,
    pub ud: Vec<f64>,
}

/// Compact single-curve time series for PGA / PGV / JMA realtime / Husid plots.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ScalarSeries {
    pub t_s: Vec<f64>,
    pub values: Vec<f64>,
}

/// Fourier amplitude spectrum (0.4 Hz Parzen smoothed) + HVSR.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FourierData {
    pub freq_hz: Vec<f64>,
    pub ns: Vec<f64>,
    pub ew: Vec<f64>,
    pub ud: Vec<f64>,
    pub hvsr: Vec<f64>,
}

/// Response spectra (`h = 5%`, `0.05`–`20 s`) for relative velocity `Sv` & pseudo-acceleration `Sa`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResponseSpectraData {
    pub periods_s: Vec<f64>,
    pub sv_ns: Vec<f64>,
    pub sv_ew: Vec<f64>,
    pub sv_ud: Vec<f64>,
    pub sv_h: Vec<f64>,
    pub sa_ns_gal: Vec<f64>,
    pub sa_ew_gal: Vec<f64>,
    pub sa_ud_gal: Vec<f64>,
    pub sa_h_gal: Vec<f64>,
}

/// Complete scientific analysis payload computed from calibrated acceleration (`gal`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GroundMotionAnalysis {
    pub sample_rate: f64,
    pub duration_s: f64,
    pub sample_count: usize,
    pub triaxial: bool,
    pub cwa: CwaAnalysis,
    pub cwa_old: CwaOldAnalysis,
    pub jma: JmaAnalysis,
    pub lpgm: LpgmAnalysis,
    pub csis: CsisAnalysis,
    pub nied: NiedAnalysis,
    pub mmi: MmiAnalysis,
    pub durations: Vec<TierDuration>,
    pub engineering: EngineeringMetrics,
    pub acc_plot: PlotSeries,
    pub vel_plot: PlotSeries,
    pub disp_plot: PlotSeries,
    pub pga_plot: ScalarSeries,
    pub pgv_plot: ScalarSeries,
    pub jma_rt_plot: ScalarSeries,
    pub husid_plot: ScalarSeries,
    pub fourier: FourierData,
    pub response_spectra: ResponseSpectraData,
}

fn cwa_table_index(value: f64, bounds: &[f64]) -> usize {
    let mut idx = 0;
    for &b in bounds {
        if value >= b {
            idx += 1;
        }
    }
    idx
}

/// Official Taiwan CWA 2020 seismic intensity class (`0`..`7`).
pub fn cwa_class(pga_gal: f64, pgv_cm_s: f64) -> &'static str {
    if pga_gal <= 0.0 || !pga_gal.is_finite() {
        return INTENSITY_LEVELS[0];
    }
    let i_pga = cwa_table_index(pga_gal, &CWA_PGA_BOUNDS);
    if i_pga < 5 {
        return INTENSITY_LEVELS[i_pga];
    }
    let i_pgv = if pgv_cm_s > 0.0 {
        cwa_table_index(pgv_cm_s, &CWA_PGV_BOUNDS)
    } else {
        0
    };
    INTENSITY_LEVELS[i_pgv.max(4)]
}

/// Taiwan CWA continuous reference intensity (matching `intensity-converter-web`).
pub fn cwa_intensity(pga_gal: f64, pgv_cm_s: f64) -> f64 {
    if pga_gal <= 0.0 || !pga_gal.is_finite() {
        return 0.0;
    }
    if cwa_table_index(pga_gal, &CWA_PGA_BOUNDS) >= 5 {
        if pgv_cm_s > 0.0 {
            let i_pgv = 2.14 * pgv_cm_s.log10() + 1.89;
            return if i_pgv >= 4.5 { i_pgv } else { 4.4 };
        }
        return 4.4;
    }
    (2.0 * pga_gal.log10() + 0.7).max(0.0)
}

/// The PGA (gal) the CWA pre-2020 scale reads: the largest of the three
/// axes' own peaks, vertical included, of the unfiltered acceleration. The
/// 10 Hz low-pass and the three-axis vector sum came with the 2020 scale.
///
/// CWA's reports list the axes' peaks but do not spell the rule out; it is
/// read off the bureau's own old- and new-scale maps of one earthquake
/// (report 109015, see `cwa_old_reads_the_bureau_s_old_scale_map`).
pub fn cwa_old_pga(max_acc: &AxisPeaks) -> f64 {
    max_acc.ew.max(max_acc.ns).max(max_acc.ud)
}

/// Taiwan CWA pre-2020 seismic intensity class (`0`..`7`) from PGA (gal)
/// alone ([`CWA_OLD_PGA_BOUNDS`], lower bounds inclusive). Zero, negative or
/// non-finite PGA is class `0`.
pub fn cwa_old_class(pga_gal: f64) -> u8 {
    if pga_gal <= 0.0 || !pga_gal.is_finite() {
        return 0;
    }
    cwa_table_index(pga_gal, &CWA_OLD_PGA_BOUNDS) as u8
}

/// Taiwan CWA pre-2020 continuous reference intensity: `2·log10(PGA) + 0.7`,
/// at least 0, the PGA formula CWA uses below class 5. A reference value
/// only: the class is [`cwa_old_class`]'s table, not this value rounded.
/// Zero, negative or non-finite PGA reads 0.
pub fn cwa_old_intensity(pga_gal: f64) -> f64 {
    if pga_gal <= 0.0 || !pga_gal.is_finite() {
        return 0.0;
    }
    (2.0 * pga_gal.log10() + 0.7).max(0.0)
}

/// The CWA pre-2020 reading of the unfiltered acceleration's axis peaks
/// (gal).
pub fn cwa_old_analysis(max_acc: &AxisPeaks) -> CwaOldAnalysis {
    let pga_gal = cwa_old_pga(max_acc);
    CwaOldAnalysis {
        intensity: cwa_old_intensity(pga_gal),
        class_label: cwa_old_class(pga_gal).to_string(),
        pga_gal,
    }
}

/// JMA intensity class (round to 2 decimals, floor to 1 decimal, then classify).
pub fn jma_class(intensity: f64) -> &'static str {
    let rounded = (intensity * 100.0).round() / 100.0;
    let floored = (rounded * 10.0).floor() / 10.0;
    for k in (1..JMA_LOWER_BOUNDS.len()).rev() {
        if floored >= JMA_LOWER_BOUNDS[k] {
            return INTENSITY_LEVELS[k];
        }
    }
    INTENSITY_LEVELS[0]
}

/// JMA LPGM class (`0`..`4`) from absolute velocity response `Sva` (cm/s).
pub fn lpgm_class(sva_cm_s: f64) -> u8 {
    if sva_cm_s < 5.0 {
        0
    } else if sva_cm_s < 15.0 {
        1
    } else if sva_cm_s < 50.0 {
        2
    } else if sva_cm_s < 100.0 {
        3
    } else {
        4
    }
}

fn roman_numeral(level: u8) -> &'static str {
    match level {
        1 => "I",
        2 => "II",
        3 => "III",
        4 => "IV",
        5 => "V",
        6 => "VI",
        7 => "VII",
        8 => "VIII",
        9 => "IX",
        10 => "X",
        11 => "XI",
        _ => "XII",
    }
}

/// The axes of a record, `[N, E, Z]`, all of one length.
type Axes = [Vec<f64>; 3];

/// Each axis's peak, and the largest vector sum with its first index.
fn track_peaks([n, e, z]: &Axes) -> (AxisPeaks, f64, usize) {
    let mut axes = AxisPeaks::default();
    let mut max_vec = 0.0_f64;
    let mut peak_idx = 0usize;
    for (i, ((n, e), z)) in n.iter().zip(e).zip(z).enumerate() {
        axes.ew = axes.ew.max(e.abs());
        axes.ns = axes.ns.max(n.abs());
        axes.ud = axes.ud.max(z.abs());
        let v = (e * e + n * n + z * z).sqrt();
        if v > max_vec {
            max_vec = v;
            peak_idx = i;
        }
    }
    (axes, max_vec, peak_idx)
}

fn vector_mag([n, e, z]: &Axes) -> Vec<f64> {
    let axes = n.iter().zip(e).zip(z);
    axes.map(|((n, e), z)| (n * n + e * e + z * z).sqrt())
        .collect()
}

/// JMA FFT frequency-domain filter (`FL · FH · FF`) returning 3D vector magnitude.
fn jma_filter_fft(raw: &Axes, fs: f64) -> Vec<f64> {
    let len = raw[0].len();
    if len == 0 {
        return Vec::new();
    }
    let n_freq = len / 2 + 1;
    let df = fs / len as f64;
    let mut filt = vec![0.0; n_freq];
    for (k, slot) in filt.iter_mut().enumerate().skip(1) {
        let f = k as f64 * df;
        let f2 = f / 0.5;
        let fl = (1.0 - (-(f2 * f2 * f2)).exp()).max(0.0).sqrt();
        let y = f / 10.0;
        let y2 = y * y;
        let y4 = y2 * y2;
        let y6 = y4 * y2;
        let y8 = y4 * y4;
        let y10 = y8 * y2;
        let y12 = y6 * y6;
        let fh_denom_sq = 1.0
            + 0.694 * y2
            + 0.241 * y4
            + 0.0557 * y6
            + 0.009664 * y8
            + 0.00134 * y10
            + 0.000155 * y12;
        let fh = 1.0 / fh_denom_sq.sqrt();
        let ff = (1.0 / f).sqrt();
        *slot = fl * fh * ff;
    }

    vector_mag(&raw.each_ref().map(|x| {
        let mut spec = rfft(x, len);
        for (c, &w) in spec.iter_mut().zip(filt.iter()) {
            *c *= w;
        }
        irfft(&spec, len)
    }))
}

fn kth_largest(data: &mut [f64], k: usize) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    let k = k.clamp(1, data.len());
    let idx = data.len() - k;
    let (_, val, _) = data.select_nth_unstable_by(idx, f64::total_cmp);
    *val
}

/// JMA official mechanical strong-motion displacement filter (T0 = 6 s, h = 0.55).
fn jma_displacement_filter(x: &[f64], dt: f64) -> Vec<f64> {
    let pi_dt = PI * dt;
    let pi_dt2 = pi_dt * pi_dt;
    let denom = 5.0 * pi_dt2 + 33.0 * pi_dt + 180.0;
    let d0 = (45.0 * dt * dt) / denom;
    let c1 = (10.0 * (pi_dt2 - 36.0)) / denom;
    let c2 = (5.0 * pi_dt2 - 33.0 * pi_dt + 180.0) / denom;

    let mut out = vec![0.0; x.len()];
    let (mut a1, mut a2) = (0.0, 0.0);
    let (mut d1, mut d2) = (0.0, 0.0);
    for (i, &a0) in x.iter().enumerate() {
        let d = d0 * (a0 + 2.0 * a1 + a2) - (c1 * d1 + c2 * d2);
        out[i] = d;
        a2 = a1;
        a1 = a0;
        d2 = d1;
        d1 = d;
    }
    out
}

/// NIED / JMA high-pass Butterworth order matching `buttord(0.1, 0.05, 0.1, 10.0, fs)`.
fn nied_highpass_sos(fs: f64) -> Vec<Sos> {
    let wp = (PI * 0.1 / fs).tan();
    let ws = (PI * 0.05 / fs).tan();
    let ratio = wp / ws; // highpass omega ratio
    let gpass_term = 10.0_f64.powf(0.01) - 1.0;
    let gstop_term = 9.0; // 10^(10 dB / 10) - 1
    let order = ((gstop_term / gpass_term).ln() / (2.0 * ratio.ln())).ceil() as usize;
    let order = order.clamp(2, 8);
    let wn_warped = wp / gpass_term.powf(1.0 / (2.0 * order as f64));
    let wn = ((fs / PI) * wn_warped.atan()).clamp(0.01, 0.45 * fs);
    butter(order, Band::Highpass(wn), fs).unwrap_or_default()
}

/// GB/T 17742-2020 A.5 strict minimum-phase 0.1–10 Hz bandpass filter.
fn design_csis_bandpass(fs: f64) -> Option<Vec<Sos>> {
    if fs <= 20.0 {
        return None;
    }
    let order = 4usize;
    let edge_db = 0.45;
    let atten_ratio = (10.0_f64.powf(edge_db / 10.0) - 1.0).powf(1.0 / (2.0 * order as f64));
    let hp_warped = (PI * 0.1 / fs).tan() * atten_ratio;
    let lp_warped = (PI * 10.0 / fs).tan() / atten_ratio;
    let hp_fc = (fs / PI) * hp_warped.atan();
    let lp_fc = (fs / PI) * lp_warped.atan();
    let mut sos = butter(order, Band::Highpass(hp_fc), fs).ok()?;
    let lp = butter(order, Band::Lowpass(lp_fc), fs).ok()?;
    sos.extend(lp);

    // Normalize passband gain at 1 Hz.
    let mag_1hz = sos_mag_at(&sos, 1.0, fs);
    if mag_1hz.is_finite() && mag_1hz > 0.0 && !sos.is_empty() {
        let g = 1.0 / mag_1hz;
        sos[0].b[0] *= g;
        sos[0].b[1] *= g;
        sos[0].b[2] *= g;
    }
    Some(sos)
}

fn sos_mag_at(sections: &[Sos], freq_hz: f64, fs: f64) -> f64 {
    let w = 2.0 * PI * freq_hz / fs;
    let z = Complex64::new(w.cos(), -w.sin());
    let z2 = z * z;
    let mut acc = Complex64::new(1.0, 0.0);
    for s in sections {
        let num = Complex64::new(s.b[0], 0.0) + s.b[1] * z + s.b[2] * z2;
        let den = Complex64::new(s.a[0], 0.0) + s.a[1] * z + s.a[2] * z2;
        acc *= num / den;
    }
    acc.norm()
}

/// Nigam-Jennings exact piecewise-linear SDOF filter (relative velocity & displacement).
struct Sdof {
    a1: f64,
    a2: f64,
    bv: [f64; 3],
    bd: [f64; 3],
}

impl Sdof {
    fn new(period: f64, dt: f64, damping: f64) -> Self {
        let b = damping;
        let root = (1.0 - b * b).sqrt();
        let w = 2.0 * PI / period;
        let (sw, cw) = (w * root * dt).sin_cos();
        let exp = (-b * w * dt).exp();
        let bs = b / root;
        let ws = w * root;
        let w2 = w * w;
        let w3 = w2 * w;
        let t1 = (2.0 * b * b - 1.0) / (w2 * dt) + b / w;
        let t2 = (2.0 * b) / (w3 * dt) + 1.0 / w2;

        let a00 = exp * (bs * sw + cw);
        let a01 = sw * exp / ws;
        let a10 = -sw * exp * w / root;
        let a11 = exp * (cw - bs * sw);
        let b00 = exp * (t1 * sw / ws + t2 * cw) - 2.0 * b / (w3 * dt);
        let b01 = -exp * ((2.0 * b * b - 1.0) / (w2 * dt) * sw / ws + 2.0 * b / (w3 * dt) * cw)
            + 2.0 * b / (w3 * dt)
            - 1.0 / w2;
        let b10 = exp * (t1 * (cw - b * sw / root) - t2 * (ws * sw + b * w * cw)) + 1.0 / (w2 * dt);
        let b11 = -exp
            * ((2.0 * b * b - 1.0) / (w2 * dt) * (cw - b * sw / root)
                - 2.0 * b / (w3 * dt) * (ws * sw + b * w * cw))
            - 1.0 / (w2 * dt);

        Self {
            a1: -2.0 * exp * cw,
            a2: exp * exp,
            bv: [b11, b10 - a00 * b11 + a10 * b01, a10 * b00 - a00 * b10],
            bd: [b01, b00 - a11 * b01 + a01 * b11, a01 * b10 - a11 * b00],
        }
    }
}

/// How many oscillator periods are filtered together.
const LANES: usize = 4;

/// The biquads `b / [1, a1, a2]` of [`LANES`] periods, all fed the same
/// input. They do not depend on each other, so side by side they share
/// vector registers and one pass over the record.
struct Lanes {
    b: [[f64; LANES]; 3],
    a1: [f64; LANES],
    a2: [f64; LANES],
}

impl Lanes {
    fn new(sdofs: &[Sdof; LANES], b: impl Fn(&Sdof) -> [f64; 3]) -> Self {
        Self {
            b: std::array::from_fn(|i| sdofs.each_ref().map(|s| b(s)[i])),
            a1: sdofs.each_ref().map(|s| s.a1),
            a2: sdofs.each_ref().map(|s| s.a2),
        }
    }

    /// One sample in transposed direct form II (state `z`, zero at rest).
    #[inline(always)]
    fn step(&self, z: &mut [[f64; LANES]; 2], x: f64) -> [f64; LANES] {
        let y = std::array::from_fn(|k| self.b[0][k] * x + z[0][k]);
        for k in 0..LANES {
            z[0][k] = self.b[1][k] * x - self.a1[k] * y[k] + z[1][k];
            z[1][k] = self.b[2][k] * x - self.a2[k] * y[k];
        }
        y
    }

    /// The peaks of `|n|`, `|e|`, `|z|` and `hypot(n, e)` of the filtered
    /// axes, per period.
    fn peaks(&self, n: &[f64], e: &[f64], z: &[f64]) -> [[f64; LANES]; 4] {
        let mut state = [[[0.0; LANES]; 2]; 3];
        let mut axis = [[0.0_f64; LANES]; 3];
        let mut h = [0.0_f64; LANES];
        // Below this `n² + e²` the vector is certainly below its peak `h`,
        // rounding included, and `hypot` need not be called. Peaks too small
        // for their square to be exact enough do not take the short cut. A
        // single-component record has zeros for both axes: nothing to call.
        let missing = n.iter().chain(e).all(|&v| v == 0.0);
        let mut below = [if missing { f64::INFINITY } else { 0.0 }; LANES];
        for ((&xn, &xe), &xz) in n.iter().zip(e).zip(z) {
            let y = [
                self.step(&mut state[0], xn),
                self.step(&mut state[1], xe),
                self.step(&mut state[2], xz),
            ];
            for (peak, y) in axis.iter_mut().zip(&y) {
                for k in 0..LANES {
                    peak[k] = peak[k].max(y[k].abs());
                }
            }
            let sq: [f64; LANES] = std::array::from_fn(|k| y[0][k] * y[0][k] + y[1][k] * y[1][k]);
            let skip = (0..LANES).fold(true, |all, k| all & (sq[k] < below[k]));
            if !skip {
                for k in 0..LANES {
                    h[k] = h[k].max(y[0][k].hypot(y[1][k]));
                    below[k] = if h[k] > 1e-140 {
                        h[k] * h[k] * (1.0 - 1e-12)
                    } else {
                        0.0
                    };
                }
            }
        }
        let [n, e, z] = axis;
        [n, e, z, h]
    }
}

/// Parzen spectral smoothing (Ohsaki SWIN, bandwidth in Hz) of the first
/// `upto` bins; the bins after them are returned unsmoothed.
fn parzen_smooth(freq: &[f64], spec: &[f64], bandwidth_hz: f64, upto: usize) -> Vec<f64> {
    let n = freq.len().min(spec.len());
    let mut out = spec[..n].to_vec();
    if n < 3 {
        return out;
    }
    let df = freq[1] - freq[0];
    if df <= 0.0 {
        return out;
    }
    let u = 280.0 / (151.0 * bandwidth_hz);
    let half = (2.0 / u / df) as usize;
    if half < 1 || 2 * half + 1 > n {
        return out;
    }
    let mut w = vec![0.0; 2 * half + 1];
    let mut sum = 0.0;
    for (i, slot) in w.iter_mut().enumerate() {
        let x = u * PI * (i as isize - half as isize) as f64 * df / 2.0;
        let s = if x.abs() > 1e-8 { x.sin() / x } else { 1.0 };
        let v = 0.75 * u * s * s * s * s;
        *slot = v;
        sum += v;
    }
    if sum > 0.0 {
        for slot in &mut w {
            *slot /= sum;
        }
    }
    // A bin whose window fits sums every weight, in the same order: once.
    let full_norm = w.iter().fold(0.0, |acc, &wj| acc + wj);
    for (i, slot) in out.iter_mut().enumerate().take(upto) {
        let lo = i.saturating_sub(half);
        let hi = (i + half).min(n - 1);
        let ws = &w[lo + half - i..=hi + half - i];
        let v = spec[lo..=hi]
            .iter()
            .zip(ws)
            .fold(0.0, |acc, (&s, &wj)| acc + s * wj);
        let norm = if hi - lo == 2 * half {
            full_norm
        } else {
            ws.iter().fold(0.0, |acc, &wj| acc + wj)
        };
        *slot = if norm > 0.0 { v / norm } else { spec[i] };
    }
    out
}

fn logspace(lo: f64, hi: f64, n: usize) -> Vec<f64> {
    if n <= 1 {
        return vec![lo];
    }
    let a = lo.log10();
    let b = hi.log10();
    (0..n)
        .map(|i| 10.0_f64.powf(a + (b - a) * i as f64 / (n - 1) as f64))
        .collect()
}

/// Min-max envelope downsampling so plots stay sharp (< ~1600 pts) without losing peaks.
fn downsample_triaxial(axes: &Axes, fs: f64, max_pts: usize) -> PlotSeries {
    let n = axes[0].len();
    if n <= max_pts || max_pts < 4 {
        let [ns, ew, ud] = axes.clone();
        return PlotSeries {
            t_s: (0..n).map(|i| i as f64 / fs).collect(),
            ns,
            ew,
            ud,
        };
    }
    let buckets = max_pts / 2;
    let ranges = (0..buckets).map(|b| {
        let i0 = b * n / buckets;
        i0..((b + 1) * n / buckets).max(i0 + 1).min(n)
    });
    let [ns, ew, ud] = axes.each_ref().map(|x| {
        let ends = ranges.clone().flat_map(|r| {
            let x = &x[r];
            let lo = x.iter().fold(f64::INFINITY, |a, &v| a.min(v));
            [lo, x.iter().fold(f64::NEG_INFINITY, |a, &v| a.max(v))]
        });
        ends.collect()
    });
    PlotSeries {
        t_s: ranges
            .flat_map(|r| [r.start as f64 / fs, (r.end - 1) as f64 / fs])
            .collect(),
        ns,
        ew,
        ud,
    }
}

fn downsample_scalar_max(x: &[f64], fs: f64, max_pts: usize) -> ScalarSeries {
    let n = x.len();
    if n <= max_pts || max_pts < 2 {
        return ScalarSeries {
            t_s: (0..n).map(|i| i as f64 / fs).collect(),
            values: x.to_vec(),
        };
    }
    let mut t_s = Vec::with_capacity(max_pts);
    let mut values = Vec::with_capacity(max_pts);
    for b in 0..max_pts {
        let i0 = b * n / max_pts;
        let i1 = ((b + 1) * n / max_pts).max(i0 + 1).min(n);
        let mut peak = x[i0];
        let mut peak_i = i0;
        for (i, &v) in x.iter().enumerate().take(i1).skip(i0) {
            if v > peak {
                peak = v;
                peak_i = i;
            }
        }
        t_s.push(peak_i as f64 / fs);
        values.push(peak);
    }
    ScalarSeries { t_s, values }
}

/// MMI from the larger of the two horizontal peaks, the vertical left out:
/// what ShakeMap takes PGA and PGV as ("We depict the larger of the two
/// horizontal components, rather than as either a vector sum, or as a mean
/// value", ShakeMap manual, USGS Techniques and Methods 12-A1), and with it
/// the equations of Worden et al. (2012). A vertical alone has no MMI.
fn mmi_of(nied: &NiedAnalysis) -> MmiAnalysis {
    let larger = |peaks: &AxisPeaks| peaks.ns.max(peaks.ew);
    analyze_mmi(larger(&nied.max_acc), larger(&nied.max_vel))
}

/// Worden et al. (2012) reversible PGA/PGV-to-MMI equations (`pga` in gal, `pgv` in cm/s).
fn analyze_mmi(pga_gal: f64, pgv_cm_s: f64) -> MmiAnalysis {
    let from_pga = if pga_gal > 0.0 {
        let log_a = pga_gal.log10();
        if log_a <= 1.57 {
            1.78 + 1.55 * log_a
        } else {
            -1.60 + 3.70 * log_a
        }
    } else {
        1.0
    };
    let from_pgv = if pgv_cm_s > 0.0 {
        let log_v = pgv_cm_s.log10();
        if log_v <= 0.53 {
            3.78 + 1.47 * log_v
        } else {
            2.89 + 3.16 * log_v
        }
    } else {
        1.0
    };
    // Blend smoothly: PGA dominates below MMI 5, PGV dominates above MMI 5.
    // A single source is used as-is: no placeholder fills the missing
    // source and dilutes or suppresses it. With both sources, high PGV
    // takes precedence over low PGA; the remaining transition band keeps
    // the average, and low PGA keeps the PGA reading.
    let raw = if pga_gal > 0.0 && pgv_cm_s <= 0.0 {
        from_pga
    } else if pgv_cm_s > 0.0 && pga_gal <= 0.0 {
        from_pgv
    } else if from_pgv > 5.5 {
        from_pgv
    } else if from_pga < 4.5 {
        from_pga
    } else {
        0.5 * (from_pga + from_pgv)
    };
    let intensity = raw.clamp(1.0, 10.0);
    let level = intensity.round().clamp(1.0, 10.0) as u8;
    MmiAnalysis {
        available: pga_gal > 0.0 || pgv_cm_s > 0.0,
        intensity,
        level,
        roman: roman_numeral(level).to_string(),
        from_pga: from_pga.clamp(1.0, 10.0),
        from_pgv: from_pgv.clamp(1.0, 10.0),
    }
}

/// The three axes cut to their common length and demeaned: what every scale
/// starts from.
fn demeaned_axes(ns_gal: &[f64], ew_gal: &[f64], ud_gal: &[f64]) -> Axes {
    let n = ns_gal.len().min(ew_gal.len()).min(ud_gal.len());
    [ns_gal, ew_gal, ud_gal].map(|x| {
        let mut x = x[..n].to_vec();
        demean(&mut x);
        x
    })
}

/// The CWA 2020 causal path: acceleration through a 10 Hz low-pass (when
/// `fs > 20 Hz`), velocity and displacement integrated with a 0.075 Hz drift
/// high-pass, and the scale read from their peaks.
struct CwaPath {
    acc: Axes,
    vel: Axes,
    disp: Axes,
    analysis: CwaAnalysis,
}

fn cwa_path(raw: &Axes, sample_rate: f64) -> CwaPath {
    let dt = 1.0 / sample_rate;
    let lpf = if sample_rate > 20.5 {
        butter(4, Band::Lowpass(10.0), sample_rate).ok()
    } else {
        None
    };
    let drift = butter(4, Band::Highpass(0.075), sample_rate).ok();
    let filtered = |sos: &Option<Vec<Sos>>, mut x: Vec<f64>| {
        if let Some(sos) = sos {
            sosfilt(sos, &mut x);
        }
        x
    };
    let acc = raw.each_ref().map(|x| filtered(&lpf, x.clone()));
    let integrated = |x: &Vec<f64>| filtered(&drift, cumulative_trapezoid(x, dt));
    let vel = raw.each_ref().map(integrated);
    let disp = vel.each_ref().map(integrated);

    let (cwa_max_acc, cwa_pga, pga_idx) = track_peaks(&acc);
    let (cwa_max_vel, cwa_pgv, pgv_idx) = track_peaks(&vel);
    let (cwa_max_disp, cwa_pgd, pgd_idx) = track_peaks(&disp);

    let analysis = CwaAnalysis {
        intensity: cwa_intensity(cwa_pga, cwa_pgv),
        class_label: cwa_class(cwa_pga, cwa_pgv).to_string(),
        pga_gal: cwa_pga,
        pgv_cm_s: cwa_pgv,
        pgd_cm: cwa_pgd,
        pga_time_s: pga_idx as f64 * dt,
        pgv_time_s: pgv_idx as f64 * dt,
        pgd_time_s: pgd_idx as f64 * dt,
        max_acc: cwa_max_acc,
        max_vel: cwa_max_vel,
        max_disp: cwa_max_disp,
        uses_pgv: cwa_pga >= 80.0,
    };
    CwaPath {
        acc,
        vel,
        disp,
        analysis,
    }
}

/// NIED (K-NET / KiK-net): the unfiltered PGA and the PGV of a zero-phase
/// high-passed, integrated velocity.
fn nied_analysis(raw: &Axes, sample_rate: f64) -> NiedAnalysis {
    let dt = 1.0 / sample_rate;
    let (raw_max_acc, raw_pga, _) = track_peaks(raw);
    let hp_sos = nied_highpass_sos(sample_rate);
    let vel = raw.each_ref().map(|x| {
        let mut x = x.clone();
        if !hp_sos.is_empty() {
            let _ = sosfiltfilt(&hp_sos, &mut x);
        }
        cumulative_trapezoid(&x, dt)
    });
    let (nied_max_vel, nied_pgv, _) = track_peaks(&vel);

    NiedAnalysis {
        pga_gal: raw_pga,
        pgv_cm_s: nied_pgv,
        max_acc: raw_max_acc,
        max_vel: nied_max_vel,
    }
}

/// JMA seismic intensity: the `FL·FH·FF` filtered vector acceleration, its
/// 0.3 s cumulative threshold, and the official displacement filter.
struct JmaPath {
    /// The filtered vector acceleration (gal).
    vector: Vec<f64>,
    /// Samples in 0.3 s, the cumulative-duration threshold.
    hold_samples: usize,
    analysis: JmaAnalysis,
}

fn jma_path(raw: &Axes, sample_rate: f64, nied: &NiedAnalysis) -> JmaPath {
    let dt = 1.0 / sample_rate;
    let jma_vec = jma_filter_fft(raw, sample_rate);
    let hold_samples = (0.3 * sample_rate - 1e-9).ceil().max(1.0) as usize;
    let feature_acc = if jma_vec.len() >= hold_samples {
        let mut copy = jma_vec.clone();
        kth_largest(&mut copy, hold_samples)
    } else {
        jma_vec.iter().copied().fold(f64::INFINITY, f64::min)
    };
    let jma_inten = if feature_acc.is_finite() && feature_acc > 0.0 {
        ((2.0 * feature_acc.log10() + 0.94) * 100.0).round() / 100.0
    } else {
        0.0
    }
    .max(0.0);

    let disp = raw.each_ref().map(|x| jma_displacement_filter(x, dt));
    let (jma_max_disp, jma_pgd, _) = track_peaks(&disp);

    let analysis = JmaAnalysis {
        intensity: jma_inten,
        class_label: jma_class(jma_inten).to_string(),
        feature_acc_gal: if feature_acc.is_finite() {
            feature_acc
        } else {
            0.0
        },
        pga_gal: nied.pga_gal,
        pgv_cm_s: nied.pgv_cm_s,
        pgd_cm: jma_pgd,
        max_acc: nied.max_acc,
        max_vel: nied.max_vel,
        max_disp: jma_max_disp,
    };
    JmaPath {
        vector: jma_vec,
        hold_samples,
        analysis,
    }
}

/// The JMA realtime intensity over a trailing 60 s window, every 0.2 s, or
/// every 1/400 of a record longer than 80 s.
fn jma_realtime_curve(jma_vec: &[f64], hold_samples: usize, sample_rate: f64) -> ScalarSeries {
    let n = jma_vec.len();
    let dt = 1.0 / sample_rate;
    let win_samples = (60.0 * sample_rate).round().max(1.0) as usize;
    let step_samples = ((0.2 * sample_rate).round().max(1.0) as usize).max(n / 400);
    let mut curve = ScalarSeries {
        t_s: Vec::new(),
        values: Vec::new(),
    };
    let mut scratch = Vec::with_capacity(win_samples.min(n));
    let mut held = f64::INFINITY;
    for idx in (0..n).step_by(step_samples) {
        let window = &jma_vec[idx.saturating_sub(win_samples - 1)..=idx];
        let a = if window.len() >= hold_samples {
            // While at least `hold_samples` values reach the last reading,
            // the next one is among them; most windows hold few of those.
            scratch.clear();
            scratch.extend(window.iter().filter(|v| v.total_cmp(&held).is_ge()));
            if scratch.len() < hold_samples {
                scratch.clear();
                scratch.extend_from_slice(window);
            }
            held = kth_largest(&mut scratch, hold_samples);
            held
        } else {
            window.iter().copied().fold(0.0_f64, f64::max)
        };
        let iv = if a > 0.0 {
            (2.0 * a.log10() + 0.94).max(0.0)
        } else {
            0.0
        };
        curve.t_s.push(idx as f64 * dt);
        curve.values.push(iv);
    }
    curve
}

/// The intensity scales alone: what a map of many stations needs, without
/// the spectra, plots, durations and engineering metrics of
/// [`analyze_ground_motion`]. Every value is the one `analyze_ground_motion`
/// gives for the same input.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct IntensitySummary {
    pub sample_rate: f64,
    pub duration_s: f64,
    pub sample_count: usize,
    pub cwa: CwaAnalysis,
    pub cwa_old: CwaOldAnalysis,
    pub jma: JmaAnalysis,
    pub lpgm: LpgmAnalysis,
    pub csis: CsisAnalysis,
    pub nied: NiedAnalysis,
    pub mmi: MmiAnalysis,
}

/// The CWA (2020 and pre-2020), JMA, JMA long-period, CSIS, NIED and MMI readings of
/// baseline-corrected acceleration in **`gal` (`cm/s²`)**, through the same
/// stages as [`analyze_ground_motion`]. Pass zeros for a missing axis.
pub fn analyze_intensity(
    ns_gal: &[f64],
    ew_gal: &[f64],
    ud_gal: &[f64],
    sample_rate: f64,
) -> IntensitySummary {
    let raw = demeaned_axes(ns_gal, ew_gal, ud_gal);
    let n = raw[0].len();
    let cwa = cwa_path(&raw, sample_rate).analysis;
    let nied = nied_analysis(&raw, sample_rate);
    let cwa_old = cwa_old_analysis(&nied.max_acc);
    let jma = jma_path(&raw, sample_rate, &nied).analysis;
    let lpgm = compute_lpgm(&raw[0], &raw[1], sample_rate);
    let csis = compute_csis(&raw, sample_rate);
    let mmi = mmi_of(&nied);
    IntensitySummary {
        sample_rate,
        duration_s: n as f64 / sample_rate,
        sample_count: n,
        cwa,
        cwa_old,
        jma,
        lpgm,
        csis,
        nied,
        mmi,
    }
}

/// Runs the complete multi-country intensity & engineering ground-motion suite
/// on baseline-corrected acceleration arrays in **`gal` (`cm/s²`)**.
///
/// For single-component channels, pass zeros for the missing axes and set
/// `triaxial = false`.
pub fn analyze_ground_motion(
    ns_gal: &[f64],
    ew_gal: &[f64],
    ud_gal: &[f64],
    sample_rate: f64,
    triaxial: bool,
) -> GroundMotionAnalysis {
    let raw = demeaned_axes(ns_gal, ew_gal, ud_gal);
    let n = raw[0].len();
    let dt = 1.0 / sample_rate;
    let duration_s = n as f64 * dt;

    // 1. CWA causal path (10 Hz LPF when fs > 20 Hz + 0.075 Hz HPF drift removal).
    let CwaPath {
        acc,
        vel,
        disp,
        analysis: cwa,
    } = cwa_path(&raw, sample_rate);
    let acc_vec = vector_mag(&acc);
    let vel_vec = vector_mag(&vel);

    // 2. NIED / JMA raw PGA + zero-phase HPF PGV.
    let nied = nied_analysis(&raw, sample_rate);
    // Taiwan CWA pre-2020: the largest raw axis peak through the old table.
    let cwa_old = cwa_old_analysis(&nied.max_acc);

    // 3. JMA seismic intensity & realtime intensity curve & official displacement.
    let JmaPath {
        vector: jma_vec,
        hold_samples,
        analysis: jma,
    } = jma_path(&raw, sample_rate, &nied);
    let jma_rt_plot = jma_realtime_curve(&jma_vec, hold_samples, sample_rate);

    // 4. Per-tier durations (CWA & JMA).
    let durations: Vec<TierDuration> = INTENSITY_LEVELS
        .iter()
        .enumerate()
        .map(|(k, &lvl)| {
            if k == 0 {
                return TierDuration {
                    level: lvl.to_string(),
                    cwa_s: duration_s,
                    jma_s: duration_s,
                };
            }
            let cwa_cnt = if k <= 4 {
                let b = CWA_PGA_BOUNDS[k - 1];
                acc_vec.iter().filter(|&&v| v >= b).count()
            } else {
                let b = CWA_PGV_BOUNDS[k - 1];
                vel_vec.iter().filter(|&&v| v >= b).count()
            };
            let jma_a = 10.0_f64.powf((JMA_LOWER_BOUNDS[k] - 0.94) / 2.0);
            let jma_cnt = jma_vec.iter().filter(|&&v| v >= jma_a).count();
            TierDuration {
                level: lvl.to_string(),
                cwa_s: cwa_cnt as f64 * dt,
                jma_s: jma_cnt as f64 * dt,
            }
        })
        .collect();

    // 5. JMA Long-Period Ground Motion (LPGM, 1.6–7.8 s, 32 periods).
    let lpgm = compute_lpgm(&raw[0], &raw[1], sample_rate);

    // 6. China CSIS (GB/T 17742-2020).
    let csis = compute_csis(&raw, sample_rate);

    // 7. USGS MMI (Worden et al. 2012).
    let mmi = mmi_of(&nied);

    // 8. Wideband acceleration (0.05 Hz 2nd-order HPF) for FAS, HVSR, and Response Spectra.
    let wb_sos = butter(2, Band::Highpass(0.05), sample_rate).ok();
    let [wide_n, wide_e, wide_z] = raw.each_ref().map(|x| {
        let mut x = x.clone();
        demean(&mut x);
        if let Some(sos) = &wb_sos {
            sosfilt(sos, &mut x);
        }
        x
    });

    // Fourier Amplitude Spectrum (0.4 Hz Parzen smoothing) + HVSR.
    let (fourier, dominant_freq_hz, hvsr_f0_hz, hvsr_a0) =
        compute_fourier_and_hvsr(&wide_n, &wide_e, &wide_z, sample_rate, triaxial);

    // Relative Velocity & Pseudo-Acceleration Response Spectra (h = 5%, 0.05–20 s).
    let response_spectra = compute_response_spectra(&wide_n, &wide_e, &wide_z, sample_rate);

    // 9. Engineering metrics (Arias Intensity, Husid, D_5-95, D_5-75, CAV, Bracketed).
    let (engineering, husid_plot) =
        compute_engineering(&raw, sample_rate, dominant_freq_hz, hvsr_f0_hz, hvsr_a0);

    GroundMotionAnalysis {
        sample_rate,
        duration_s,
        sample_count: n,
        triaxial,
        cwa,
        cwa_old,
        jma,
        lpgm,
        csis,
        nied,
        mmi,
        durations,
        engineering,
        acc_plot: downsample_triaxial(&acc, sample_rate, 1600),
        vel_plot: downsample_triaxial(&vel, sample_rate, 1600),
        disp_plot: downsample_triaxial(&disp, sample_rate, 1600),
        pga_plot: downsample_scalar_max(&acc_vec, sample_rate, 1200),
        pgv_plot: downsample_scalar_max(&vel_vec, sample_rate, 1200),
        jma_rt_plot,
        husid_plot,
        fourier,
        response_spectra,
    }
}

fn compute_lpgm(raw_n: &[f64], raw_e: &[f64], fs: f64) -> LpgmAnalysis {
    let dt = 1.0 / fs;
    let n = raw_n.len().min(raw_e.len());
    let hp = butter(2, Band::Highpass(0.05), fs).ok();
    let first_n = raw_n.first().copied().unwrap_or(0.0);
    let first_e = raw_e.first().copied().unwrap_or(0.0);
    let mut hn: Vec<f64> = raw_n[..n].iter().map(|&v| v - first_n).collect();
    let mut he: Vec<f64> = raw_e[..n].iter().map(|&v| v - first_e).collect();
    if let Some(sos) = &hp {
        sosfilt(sos, &mut hn);
        sosfilt(sos, &mut he);
    }
    let mut vn = cumulative_trapezoid(&hn, dt);
    let mut ve = cumulative_trapezoid(&he, dt);
    let off_n = hn.first().copied().unwrap_or(0.0) * dt * 0.5;
    let off_e = he.first().copied().unwrap_or(0.0) * dt * 0.5;
    for v in &mut vn {
        *v += off_n;
    }
    for v in &mut ve {
        *v += off_e;
    }

    let periods: [f64; 32] = std::array::from_fn(|k| 1.6 + (k as f64 * (7.8 - 1.6)) / 31.0);
    let mut sva_cm_s = Vec::with_capacity(periods.len());
    for &periods in periods.as_chunks::<LANES>().0 {
        let velocity = Lanes::new(&periods.map(|p| Sdof::new(p, dt, 0.05)), |s| s.bv);
        let (mut zn, mut ze) = ([[0.0; LANES]; 2], [[0.0; LANES]; 2]);
        let mut peak = [0.0_f64; LANES];
        for (((&h_n, &h_e), &v_n), &v_e) in hn.iter().zip(&he).zip(&vn).zip(&ve) {
            let a = velocity.step(&mut zn, h_n);
            let b = velocity.step(&mut ze, h_e);
            for k in 0..LANES {
                let (a, b) = (a[k] + v_n, b[k] + v_e);
                peak[k] = peak[k].max(a * a + b * b);
            }
        }
        sva_cm_s.extend(peak.map(f64::sqrt));
    }
    let max_sva_cm_s = sva_cm_s.iter().copied().fold(0.0_f64, f64::max);
    let mut sva_by_band = [0.0; 7];
    let mut class_by_band = [0u8; 7];
    let mut class_level = 0u8;
    for (i, &(s, e)) in LPGM_BANDS.iter().enumerate() {
        let band_max = sva_cm_s[s..e].iter().copied().fold(0.0_f64, f64::max);
        sva_by_band[i] = band_max;
        class_by_band[i] = lpgm_class(band_max);
        class_level = class_level.max(class_by_band[i]);
    }
    LpgmAnalysis {
        max_sva_cm_s,
        class_level,
        periods_s: periods.to_vec(),
        sva_cm_s,
        sva_by_band,
        class_by_band,
    }
}

fn compute_csis(raw: &Axes, fs: f64) -> CsisAnalysis {
    let Some(bp) = design_csis_bandpass(fs) else {
        return CsisAnalysis {
            available: false,
            intensity: 1.0,
            level: 1,
            roman: "I".to_string(),
            pga_m_s2: 0.0,
            pgv_m_s: 0.0,
            max_acc_m_s2: AxisPeaks::default(),
            max_vel_m_s: AxisPeaks::default(),
        };
    };
    let dt = 1.0 / fs;
    let filtered = |mut x: Vec<f64>| {
        sosfilt(&bp, &mut x);
        x
    };
    let acc = raw.each_ref().map(|x| filtered(x.clone()));
    let vel = raw
        .each_ref()
        .map(|x| filtered(cumulative_trapezoid(x, dt)));

    let (max_a, pga_gal, _) = track_peaks(&acc);
    let (max_v, pgv_cm_s, _) = track_peaks(&vel);
    let pga = pga_gal / 100.0;
    let pgv = pgv_cm_s / 100.0;
    let i_a = if pga > 0.0 {
        3.17 * pga.log10() + 6.59
    } else {
        f64::NEG_INFINITY
    };
    let i_v = if pgv > 0.0 {
        3.0 * pgv.log10() + 9.77
    } else {
        f64::NEG_INFINITY
    };
    let calc = if i_a >= 6.0 && i_v >= 6.0 {
        i_v
    } else {
        0.5 * (i_a + i_v)
    };
    let intensity = calc.clamp(1.0, 12.0);
    let level = (intensity + 0.5).floor().clamp(1.0, 12.0) as u8;
    CsisAnalysis {
        available: true,
        intensity,
        level,
        roman: roman_numeral(level).to_string(),
        pga_m_s2: pga,
        pgv_m_s: pgv,
        max_acc_m_s2: AxisPeaks {
            ew: max_a.ew / 100.0,
            ns: max_a.ns / 100.0,
            ud: max_a.ud / 100.0,
        },
        max_vel_m_s: AxisPeaks {
            ew: max_v.ew / 100.0,
            ns: max_v.ns / 100.0,
            ud: max_v.ud / 100.0,
        },
    }
}

fn compute_fourier_and_hvsr(
    wide_n: &[f64],
    wide_e: &[f64],
    wide_z: &[f64],
    fs: f64,
    triaxial: bool,
) -> (FourierData, AxisPeaks, Option<f64>, Option<f64>) {
    let n = wide_n.len().min(wide_e.len()).min(wide_z.len());
    if n < 8 {
        return (
            FourierData {
                freq_hz: Vec::new(),
                ns: Vec::new(),
                ew: Vec::new(),
                ud: Vec::new(),
                hvsr: Vec::new(),
            },
            AxisPeaks::default(),
            None,
            None,
        );
    }
    let dt = 1.0 / fs;
    let fas = |x: &[f64]| -> Vec<f64> { rfft(x, x.len()).iter().map(|c| c.norm() * dt).collect() };
    let (an, ae, az) = (fas(&wide_n[..n]), fas(&wide_e[..n]), fas(&wide_z[..n]));
    let df = fs / n as f64;
    let freqs: Vec<f64> = (0..an.len()).map(|k| k as f64 * df).collect();

    let f_min = 0.1_f64;
    let f_max = (0.8 * fs * 0.5).min(40.0).max(f_min * 2.0);
    let grid = logspace(f_min, f_max, 240);

    // Only the bins read below need smoothing: those up to `f_max` (the
    // dominant frequency) and the interpolation neighbours of every grid
    // point (the same index arithmetic as `interp`).
    let last = freqs.len() - 1;
    let interp_need = grid
        .iter()
        .map(|&f| {
            let pos = (f / (freqs[1] - freqs[0])).clamp(0.0, last as f64);
            (pos.floor() as usize + 1).min(last) + 1
        })
        .max()
        .unwrap_or(0);
    let dom_need = freqs.iter().rposition(|&f| f <= f_max).map_or(0, |k| k + 1);
    let need = interp_need.max(dom_need);
    let sn = parzen_smooth(&freqs, &an, 0.4, need);
    let se = parzen_smooth(&freqs, &ae, 0.4, need);
    let sz = parzen_smooth(&freqs, &az, 0.4, need);

    let dom_freq = |s: &[f64]| -> f64 {
        let mut best_f = 0.0;
        let mut best_a = 0.0;
        for (&f, &a) in freqs.iter().zip(s.iter()).skip(1) {
            if f >= f_min && f <= f_max && a > best_a {
                best_a = a;
                best_f = f;
            }
        }
        best_f
    };
    let dominant = AxisPeaks {
        ew: dom_freq(&se),
        ns: dom_freq(&sn),
        ud: dom_freq(&sz),
    };

    // Resample onto 240 log-spaced frequency points in [f_min, f_max] for crisp log-log plotting.
    let interp = |y: &[f64], f: f64| -> f64 {
        let df = freqs[1] - freqs[0];
        if df <= 0.0 {
            return 0.0;
        }
        let pos = (f / df).clamp(0.0, (y.len() - 1) as f64);
        let i0 = pos.floor() as usize;
        let i1 = (i0 + 1).min(y.len() - 1);
        let frac = pos - i0 as f64;
        y[i0] * (1.0 - frac) + y[i1] * frac
    };
    let mut o_n = Vec::with_capacity(grid.len());
    let mut o_e = Vec::with_capacity(grid.len());
    let mut o_z = Vec::with_capacity(grid.len());
    let mut o_hv = Vec::with_capacity(grid.len());
    let mut hvsr_f0 = None;
    let mut hvsr_a0 = 0.0_f64;
    for &f in &grid {
        let vn = interp(&sn, f);
        let ve = interp(&se, f);
        let vz = interp(&sz, f);
        o_n.push(vn);
        o_e.push(ve);
        o_z.push(vz);
        let hv = if triaxial && vz > 1e-12 {
            ((vn * vn + ve * ve) * 0.5).sqrt() / vz
        } else {
            0.0
        };
        if triaxial && (0.2..=20.0).contains(&f) && hv > hvsr_a0 {
            hvsr_a0 = hv;
            hvsr_f0 = Some(f);
        }
        o_hv.push(hv);
    }

    (
        FourierData {
            freq_hz: grid,
            ns: o_n,
            ew: o_e,
            ud: o_z,
            hvsr: o_hv,
        },
        dominant,
        hvsr_f0,
        hvsr_f0.map(|_| hvsr_a0),
    )
}

fn compute_response_spectra(
    wide_n: &[f64],
    wide_e: &[f64],
    wide_z: &[f64],
    fs: f64,
) -> ResponseSpectraData {
    let dt = 1.0 / fs;
    let n = wide_n.len().min(wide_e.len()).min(wide_z.len());
    let (wide_n, wide_e, wide_z) = (&wide_n[..n], &wide_e[..n], &wide_z[..n]);
    let periods_s = logspace(0.05, 20.0, 96);
    let mut sv: [Vec<f64>; 4] = Default::default();
    let mut sa: [Vec<f64>; 4] = Default::default();
    for &periods in periods_s.as_chunks::<LANES>().0 {
        let sdofs = periods.map(|p| Sdof::new(p, dt, 0.05));
        let vel = Lanes::new(&sdofs, |s| s.bv).peaks(wide_n, wide_e, wide_z);
        let disp = Lanes::new(&sdofs, |s| s.bd).peaks(wide_n, wide_e, wide_z);
        for (out, peak) in sv.iter_mut().zip(vel) {
            out.extend(peak);
        }
        // Pseudo-acceleration PSa = ω² · Sd (in gal).
        for (out, peak) in sa.iter_mut().zip(disp) {
            out.extend(periods.iter().zip(peak).map(|(period, sd)| {
                let w = 2.0 * PI / period;
                w * w * sd
            }));
        }
    }
    let [sv_ns, sv_ew, sv_ud, sv_h] = sv;
    let [sa_ns_gal, sa_ew_gal, sa_ud_gal, sa_h_gal] = sa;
    ResponseSpectraData {
        periods_s,
        sv_ns,
        sv_ew,
        sv_ud,
        sv_h,
        sa_ns_gal,
        sa_ew_gal,
        sa_ud_gal,
        sa_h_gal,
    }
}

fn compute_engineering(
    [raw_n, raw_e, raw_z]: &Axes,
    fs: f64,
    dominant_freq_hz: AxisPeaks,
    hvsr_f0_hz: Option<f64>,
    hvsr_a0: Option<f64>,
) -> (EngineeringMetrics, ScalarSeries) {
    let n = raw_n.len();
    let dt = 1.0 / fs;
    // Arias Intensity I_a = (π / (2 g)) ∫ a(t)² dt  (with a in m/s², g = 9.80665 m/s² -> m/s).
    let factor = PI / (2.0 * 9.80665) * dt / 10_000.0; // (gal / 100)² = gal² / 1e4
    let mut cum_e = vec![0.0; n];
    let (mut ia_n, mut ia_e, mut ia_z) = (0.0, 0.0, 0.0);
    let (mut cav_n, mut cav_e, mut cav_z, mut cav_3d) = (0.0, 0.0, 0.0, 0.0);
    let (mut first_5, mut last_5) = (None, None);
    let (mut first_005g, mut last_005g) = (None, None);
    let thresh_005g = 0.05 * G_GAL;

    for i in 0..n {
        let an = raw_n[i];
        let ae = raw_e[i];
        let az = raw_z[i];
        ia_n += an * an * factor;
        ia_e += ae * ae * factor;
        ia_z += az * az * factor;
        cum_e[i] = ia_n + ia_e + ia_z;

        cav_n += an.abs() * dt;
        cav_e += ae.abs() * dt;
        cav_z += az.abs() * dt;
        let vec = (an * an + ae * ae + az * az).sqrt();
        cav_3d += vec * dt;

        if vec >= 5.0 {
            if first_5.is_none() {
                first_5 = Some(i);
            }
            last_5 = Some(i);
        }
        if vec >= thresh_005g {
            if first_005g.is_none() {
                first_005g = Some(i);
            }
            last_005g = Some(i);
        }
    }

    let total_ia = cum_e.last().copied().unwrap_or(0.0);
    let mut husid_pct = vec![0.0; n];
    let (mut t5, mut t75, mut t95) = (0.0, 0.0, 0.0);
    let (mut found5, mut found75, mut found95) = (false, false, false);
    if total_ia > 0.0 {
        for i in 0..n {
            let p = (cum_e[i] / total_ia) * 100.0;
            husid_pct[i] = p;
            if !found5 && p >= 5.0 {
                t5 = i as f64 * dt;
                found5 = true;
            }
            if !found75 && p >= 75.0 {
                t75 = i as f64 * dt;
                found75 = true;
            }
            if !found95 && p >= 95.0 {
                t95 = i as f64 * dt;
                found95 = true;
            }
        }
    }
    let d_5_95_s = (t95 - t5).max(0.0);
    let d_5_75_s = (t75 - t5).max(0.0);

    let i5 = (t5 * fs).round() as usize;
    let i95 = ((t95 * fs).round() as usize).min(n.saturating_sub(1));
    let rms_acc_gal = if i95 > i5 {
        let mut sq = 0.0;
        for i in i5..=i95 {
            sq += raw_n[i] * raw_n[i] + raw_e[i] * raw_e[i] + raw_z[i] * raw_z[i];
        }
        (sq / (i95 - i5 + 1) as f64).sqrt()
    } else {
        0.0
    };

    let bracketed_5gal_s = match (first_5, last_5) {
        (Some(a), Some(b)) if b > a => (b - a) as f64 * dt,
        _ => 0.0,
    };
    let bracketed_005g_s = match (first_005g, last_005g) {
        (Some(a), Some(b)) if b > a => (b - a) as f64 * dt,
        _ => 0.0,
    };

    let husid_plot = downsample_scalar_max(&husid_pct, fs, 600);
    (
        EngineeringMetrics {
            arias_total_m_s: total_ia,
            arias_axis_m_s: AxisPeaks {
                ew: ia_e,
                ns: ia_n,
                ud: ia_z,
            },
            cav_cm_s: cav_3d,
            cav_g_s: cav_3d / G_GAL,
            cav_axis_cm_s: AxisPeaks {
                ew: cav_e,
                ns: cav_n,
                ud: cav_z,
            },
            d_5_95_s,
            t_5_s: t5,
            t_75_s: t75,
            t_95_s: t95,
            d_5_75_s,
            bracketed_5gal_s,
            bracketed_005g_s,
            rms_acc_gal,
            dominant_freq_hz,
            hvsr_f0_hz,
            hvsr_a0,
        },
        husid_plot,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cwa_and_jma_classification_tables_match_official_boundaries() {
        assert_eq!(cwa_class(0.5, 0.0), "0");
        assert_eq!(cwa_class(0.8, 0.0), "1");
        assert_eq!(cwa_class(25.0, 2.0), "4");
        assert_eq!(cwa_class(100.0, 10.0), "4"); // PGA >= 80 but PGV < 15 -> 4
        assert_eq!(cwa_class(100.0, 15.0), "5-");
        assert_eq!(cwa_class(100.0, 30.0), "5+");
        assert_eq!(cwa_class(100.0, 50.0), "6-");
        assert_eq!(cwa_class(100.0, 80.0), "6+");
        assert_eq!(cwa_class(100.0, 140.0), "7");

        assert_eq!(jma_class(0.44), "0");
        assert_eq!(jma_class(0.50), "1");
        assert_eq!(jma_class(4.496), "5-");
        assert_eq!(jma_class(5.49), "5+");
        assert_eq!(jma_class(6.50), "7");
    }

    /// Every CWA pre-2020 bound: just under it is the class below, the bound
    /// itself the class above (lower bounds inclusive, as in `cwa_class`).
    #[test]
    fn cwa_old_classes_follow_the_pga_table_at_every_bound() {
        let cases = [
            (0.79, 0),
            (0.8, 1),
            (2.49, 1),
            (2.5, 2),
            (7.99, 2),
            (8.0, 3),
            (24.99, 3),
            (25.0, 4),
            (79.99, 4),
            (80.0, 5),
            (249.9, 5),
            (250.0, 6),
            (399.9, 6),
            (400.0, 7),
            (2500.0, 7),
        ];
        for (pga, class) in cases {
            assert_eq!(cwa_old_class(pga), class, "{pga} gal");
            for (ew, ns, ud) in [(pga, 0.1, 0.2), (0.1, pga, 0.2), (0.1, 0.2, pga)] {
                let reading = cwa_old_analysis(&AxisPeaks { ew, ns, ud });
                assert_eq!(reading.class_label, class.to_string(), "{pga} gal");
                assert_eq!(reading.pga_gal, pga);
            }
        }
        for pga in [0.0, -3.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(cwa_old_class(pga), 0, "{pga}");
            assert_eq!(cwa_old_intensity(pga), 0.0, "{pga}");
        }
        let still = AxisPeaks {
            ew: 0.0,
            ns: 0.0,
            ud: 0.0,
        };
        assert_eq!(cwa_old_analysis(&still).class_label, "0");
    }

    /// The bureau drew report 109015 (2020-02-25, ML 5.0, Datong, Yilan) on
    /// both scales: 蕭乃祺, 「我國新地震震度分級制度」, slide 13,
    /// https://www.ncdr.nat.gov.tw/CEOCworkshop/cwb_2.pdf. The axis peaks and
    /// `PGA(SUM)` (10 Hz low-passed vector) are the same report's station
    /// file. At the stations where the readings of a PGA part, the old map
    /// follows the largest raw axis, vertical included, and neither the
    /// vector sum nor the larger horizontal.
    #[test]
    fn cwa_old_reads_the_bureau_s_old_scale_map() {
        // (station, V, NS, EW, PGA(SUM), old map, new map)
        let stations = [
            ("NNS", 97.67, 423.33, 364.26, 411.98, 7, "5-"),
            ("ETLH", 41.20, 47.03, 34.87, 41.75, 4, "4"),
            ("ENA", 7.28, 20.88, 25.92, 14.35, 4, "3"),
            ("NSK", 3.29, 8.68, 9.90, 6.02, 3, "2"),
            ("ETM", 4.46, 8.49, 5.86, 5.72, 3, "2"),
            ("TWC", 1.54, 2.57, 1.89, 2.21, 2, "1"),
            ("TWQ1", 2.36, 2.16, 2.30, 3.26, 1, "2"),
            ("TIPB", 1.15, 0.71, 0.64, 1.18, 1, "1"),
            ("ELD", 0.43, 0.61, 0.65, 0.87, 0, "1"),
        ];
        for (code, ud, ns, ew, sum, old, new) in stations {
            let reading = cwa_old_analysis(&AxisPeaks { ew, ns, ud });
            assert_eq!(reading.class_label, old.to_string(), "{code}");
            // NNS, over 80 gal, reads its PGV on the new scale.
            let pgv = if code == "NNS" { 18.75 } else { 0.0 };
            assert_eq!(cwa_class(sum, pgv), new, "{code}");
        }
        // The rules the map rules out: the vector sum and the horizontals.
        assert_ne!(cwa_old_class(3.26), 1, "TWQ1's vector");
        assert_ne!(cwa_old_class(0.87), 0, "ELD's vector");
        assert_ne!(cwa_old_class(0.71), 1, "TIPB's larger horizontal");
    }

    /// The reference value is `2·log10(PGA) + 0.7`, at least 0; under 80 gal
    /// the old scale and CWA 2020 read the same value and class.
    #[test]
    fn cwa_old_reference_intensity_is_the_pga_formula() {
        for (pga, value) in [(10.0, 2.7), (100.0, 4.7), (1000.0, 6.7), (1.0, 0.7)] {
            assert!((cwa_old_intensity(pga) - value).abs() < 1e-12, "{pga} gal");
        }
        // 2·log10(0.1) + 0.7 = −1.3: clamped to 0.
        assert_eq!(cwa_old_intensity(0.1), 0.0);
        for pga in [0.5, 1.0, 3.0, 9.0, 30.0, 79.0] {
            assert_eq!(cwa_old_intensity(pga), cwa_intensity(pga, 0.0), "{pga}");
            assert_eq!(cwa_old_class(pga).to_string(), cwa_class(pga, 0.0), "{pga}");
        }
        // From 80 gal CWA 2020 reads PGV; the old scale stays on PGA.
        assert_eq!(cwa_old_class(300.0), 6);
        assert_eq!(cwa_class(300.0, 10.0), "4");
    }

    /// Single-source readings are used as-is, high PGV is not suppressed
    /// by low PGA, and the both-present transition band keeps averaging.
    /// Expected intensities are the Worden et al. (2012) formula outputs
    /// (or their average in the transition band), not the diluted
    /// placeholder-filled values the old code produced.
    #[test]
    fn analyze_mmi_single_source_and_pgv_precedence() {
        // (pga_gal, pgv_cm_s, expected intensity, expected level)
        let cases: &[(f64, f64, f64, u8)] = &[
            (100.0, 0.0, 5.8, 6),   // PGA-only high
            (50.0, 0.0, 4.686, 5),  // PGA-only, above the 4.5 MMI threshold
            (0.0, 8.0, 5.744, 6),   // PGV-only
            (0.0, 100.0, 9.21, 9),  // PGV-only high
            (0.0, 2.0, 4.223, 4),   // PGV-only low
            (10.0, 100.0, 9.21, 9), // low PGA, high PGV
            (10.0, 8.0, 5.744, 6),  // low PGA, high PGV
            (100.0, 2.0, 5.011, 5), // both present, transition average
            (10.0, 2.0, 3.33, 3),   // both present, low PGA dominates
            (10.0, 0.0, 3.33, 3),   // PGA-only low
        ];
        for &(pga, pgv, want_intensity, want_level) in cases {
            let got = analyze_mmi(pga, pgv);
            assert!(got.available, "({pga}, {pgv}) must be available");
            assert_eq!(got.level, want_level, "({pga}, {pgv}) level");
            assert!(
                (got.intensity - want_intensity).abs() < 0.01,
                "({pga}, {pgv}) intensity {} != {want_intensity}",
                got.intensity
            );
        }
        // No source at all: no MMI.
        let none = analyze_mmi(0.0, 0.0);
        assert!(!none.available);
        assert_eq!(none.intensity, 1.0);
        assert_eq!(none.level, 1);
    }

    /// MMI reads the larger horizontal peak: a stronger vertical and the
    /// other horizontal do not raise it, whichever axis is the larger.
    #[test]
    fn mmi_reads_the_larger_horizontal() {
        let peaks = |ns, ew, ud| AxisPeaks { ns, ew, ud };
        let mmi = |acc, vel| {
            mmi_of(&NiedAnalysis {
                pga_gal: 999.0,
                pgv_cm_s: 99.0,
                max_acc: acc,
                max_vel: vel,
            })
        };
        let want = analyze_mmi(100.0, 8.0);
        let read = mmi(peaks(100.0, 80.0, 300.0), peaks(5.0, 8.0, 20.0));
        assert_eq!(read, want);
        let turned = mmi(peaks(80.0, 100.0, 300.0), peaks(8.0, 5.0, 20.0));
        assert_eq!(turned, want);
        // −1.60 + 3.70·log10 100 = 5.8 and 2.89 + 3.16·log10 8 = 5.74.
        assert!((read.from_pga - 5.8).abs() < 1e-12);
        assert!((read.intensity - (2.89 + 3.16 * 8f64.log10())).abs() < 1e-12);
        // One horizontal is read; a vertical alone is no "not felt".
        assert!(mmi(peaks(0.0, 80.0, 300.0), peaks(0.0, 5.0, 20.0)).available);
        assert!(!mmi(peaks(0.0, 0.0, 300.0), peaks(0.0, 0.0, 20.0)).available);
    }

    #[test]
    fn synthetic_strong_motion_produces_consistent_multi_country_intensities() {
        let fs = 100.0;
        let n = 100 * 30;
        let mut ns = vec![0.0; n];
        let mut ew = vec![0.0; n];
        let mut ud = vec![0.0; n];
        // 5-second burst of 2 Hz 100 gal sine wave.
        for i in 1000..1500 {
            let t = (i - 1000) as f64 / fs;
            let env = (PI * t / 5.0).sin();
            ns[i] = 100.0 * env * (2.0 * PI * 2.0 * t).sin();
            ew[i] = 60.0 * env * (2.0 * PI * 2.0 * t).cos();
            ud[i] = 40.0 * env * (2.0 * PI * 3.0 * t).sin();
        }
        let res = analyze_ground_motion(&ns, &ew, &ud, fs, true);
        assert!(res.cwa.pga_gal > 80.0 && res.cwa.pga_gal < 130.0);
        assert_eq!(res.cwa_old.class_label, "5");
        assert!(res.jma.intensity > 3.5 && res.jma.intensity < 5.5);
        assert!(res.csis.available && res.csis.level >= 5);
        assert!(res.mmi.level >= 5);
        assert!(res.engineering.arias_total_m_s > 0.0);
        assert!(res.engineering.d_5_95_s > 1.0 && res.engineering.d_5_95_s < 6.0);
        assert!((res.engineering.dominant_freq_hz.ns - 2.0).abs() < 0.5);
        assert_eq!(res.response_spectra.periods_s.len(), 96);
        assert_eq!(res.lpgm.periods_s.len(), 32);
    }

    /// The CWA pre-2020 reading of a full analysis is the largest raw axis
    /// peak through the old table, and serialises as
    /// `{ intensity, class_label, pga_gal }`.
    #[test]
    fn full_analysis_reads_cwa_old_from_the_largest_axis_peak() {
        let fs = 100.0;
        let n = 100 * 30;
        for (amp, expected) in [
            (0.0, "0"),
            (1.5, "1"),
            (30.0, "4"),
            (300.0, "6"),
            (600.0, "7"),
        ] {
            let ns: Vec<f64> = (0..n)
                .map(|i| amp * (2.0 * PI * 1.0 * i as f64 / fs).sin())
                .collect();
            let ew: Vec<f64> = ns.iter().map(|v| 0.9 * v).collect();
            let ud = vec![0.0; n];
            let res = analyze_ground_motion(&ns, &ew, &ud, fs, true);
            let pga = res.cwa_old.pga_gal;
            assert!((pga - amp).abs() <= 1e-9 * amp.max(1.0), "{amp}: {pga}");
            // The in-phase vector is √1.81 ≈ 1.35 times the largest axis.
            assert!(res.cwa.pga_gal >= 1.3 * pga, "{amp}");
            assert_eq!(res.cwa_old.intensity, cwa_old_intensity(pga), "{amp}");
            assert_eq!(res.cwa_old.class_label, cwa_old_class(pga).to_string());
            assert_eq!(res.cwa_old.class_label, expected, "{amp} gal: {pga}");
        }

        // 20 Hz on the vertical: the old scale takes it whole, the 2020
        // path's 10 Hz low-pass removes nearly all of it.
        let zeros = vec![0.0; n];
        let ud: Vec<f64> = (0..n)
            .map(|i| 30.0 * (2.0 * PI * 20.0 * i as f64 / fs + 0.3).sin())
            .collect();
        let res = analyze_ground_motion(&zeros, &zeros, &ud, fs, true);
        assert!(res.cwa_old.pga_gal > 28.0, "{}", res.cwa_old.pga_gal);
        assert_eq!(res.cwa_old.class_label, "4");
        assert!(res.cwa.pga_gal < 8.0, "{}", res.cwa.pga_gal);

        let res = analyze_ground_motion(&[3.0; 400], &[0.0; 400], &[0.0; 400], fs, false);
        let json = serde_json::to_value(&res.cwa_old).expect("serialises");
        let mut keys: Vec<&str> = json
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["class_label", "intensity", "pga_gal"]);
        assert_eq!(json["class_label"], "0");
    }

    /// `analyze_intensity` reads every scale exactly as
    /// `analyze_ground_motion` does, from the same stages, single-component
    /// input included.
    #[test]
    fn intensity_summary_is_bitwise_the_full_analysis() {
        let fs = 100.0;
        let n = 100 * 40;
        let mut ns = vec![0.0; n];
        let mut ew = vec![0.0; n];
        let mut ud = vec![0.0; n];
        for i in 500..2500 {
            let t = (i - 500) as f64 / fs;
            let env = (PI * t / 20.0).sin();
            ns[i] = 35.0 * env * (2.0 * PI * 1.3 * t).sin() + 0.4;
            ew[i] = 22.0 * env * (2.0 * PI * 0.7 * t).cos();
            ud[i] = 9.0 * env * (2.0 * PI * 4.1 * t).sin() - 0.2;
        }
        let full = analyze_ground_motion(&ns, &ew, &ud, fs, true);
        let lite = analyze_intensity(&ns, &ew, &ud, fs);
        assert_eq!(lite.cwa, full.cwa);
        assert_eq!(lite.cwa_old, full.cwa_old);
        assert_eq!(lite.jma, full.jma);
        assert_eq!(lite.lpgm, full.lpgm);
        assert_eq!(lite.csis, full.csis);
        assert_eq!(lite.nied, full.nied);
        assert_eq!(lite.mmi, full.mmi);
        assert_eq!(lite.sample_count, full.sample_count);
        assert_eq!(lite.duration_s, full.duration_s);
        assert_eq!(lite.cwa.class_label, "4");
        assert_eq!(lite.cwa_old.class_label, "4");

        let zeros = vec![0.0; n];
        let full = analyze_ground_motion(&zeros, &zeros, &ud, fs, false);
        let lite = analyze_intensity(&zeros, &zeros, &ud, fs);
        assert_eq!(lite.cwa, full.cwa);
        assert_eq!(lite.cwa_old, full.cwa_old);
        assert_eq!(lite.jma, full.jma);
        assert_eq!(lite.mmi, full.mmi);
    }

    /// The response-spectrum, LPGM and Fourier/HVSR stages as they were
    /// before the fused single-pass rewrite (one `n`-length array per SDOF
    /// filter, then a separate peak pass; Parzen smoothing of every bin),
    /// kept verbatim so the bitwise tests below pin the rewrite to it.
    mod reference {
        use super::super::*;

        fn lfilter_2(b: [f64; 3], a1: f64, a2: f64, x: &[f64]) -> Vec<f64> {
            let mut out = vec![0.0; x.len()];
            let (mut z0, mut z1) = (0.0, 0.0);
            for (i, &xi) in x.iter().enumerate() {
                let y = b[0] * xi + z0;
                z0 = b[1] * xi - a1 * y + z1;
                z1 = b[2] * xi - a2 * y;
                out[i] = y;
            }
            out
        }

        fn velocity(sdof: &Sdof, x: &[f64]) -> Vec<f64> {
            lfilter_2(sdof.bv, sdof.a1, sdof.a2, x)
        }

        fn displacement(sdof: &Sdof, x: &[f64]) -> Vec<f64> {
            lfilter_2(sdof.bd, sdof.a1, sdof.a2, x)
        }

        pub fn parzen_smooth(freq: &[f64], spec: &[f64], bandwidth_hz: f64) -> Vec<f64> {
            let n = freq.len().min(spec.len());
            let mut out = spec[..n].to_vec();
            if n < 3 {
                return out;
            }
            let df = freq[1] - freq[0];
            if df <= 0.0 {
                return out;
            }
            let u = 280.0 / (151.0 * bandwidth_hz);
            let half = (2.0 / u / df) as usize;
            if half < 1 || 2 * half + 1 > n {
                return out;
            }
            let mut w = vec![0.0; 2 * half + 1];
            let mut sum = 0.0;
            for (i, slot) in w.iter_mut().enumerate() {
                let x = u * PI * (i as isize - half as isize) as f64 * df / 2.0;
                let s = if x.abs() > 1e-8 { x.sin() / x } else { 1.0 };
                let v = 0.75 * u * s * s * s * s;
                *slot = v;
                sum += v;
            }
            if sum > 0.0 {
                for slot in &mut w {
                    *slot /= sum;
                }
            }
            for (i, slot) in out.iter_mut().enumerate() {
                let lo = i.saturating_sub(half);
                let hi = (i + half).min(n - 1);
                let mut v = 0.0;
                let mut norm = 0.0;
                for j in lo..=hi {
                    let wj = w[j + half - i];
                    v += spec[j] * wj;
                    norm += wj;
                }
                *slot = if norm > 0.0 { v / norm } else { spec[i] };
            }
            out
        }

        pub fn compute_lpgm(raw_n: &[f64], raw_e: &[f64], fs: f64) -> LpgmAnalysis {
            let dt = 1.0 / fs;
            let n = raw_n.len().min(raw_e.len());
            let hp = butter(2, Band::Highpass(0.05), fs).ok();
            let mut hn: Vec<f64> = raw_n[..n]
                .iter()
                .map(|&v| v - raw_n.first().copied().unwrap_or(0.0))
                .collect();
            let mut he: Vec<f64> = raw_e[..n]
                .iter()
                .map(|&v| v - raw_e.first().copied().unwrap_or(0.0))
                .collect();
            if let Some(sos) = &hp {
                sosfilt(sos, &mut hn);
                sosfilt(sos, &mut he);
            }
            let mut vn = cumulative_trapezoid(&hn, dt);
            let mut ve = cumulative_trapezoid(&he, dt);
            let off_n = hn.first().copied().unwrap_or(0.0) * dt * 0.5;
            let off_e = he.first().copied().unwrap_or(0.0) * dt * 0.5;
            for v in &mut vn {
                *v += off_n;
            }
            for v in &mut ve {
                *v += off_e;
            }

            let mut periods_s = Vec::with_capacity(32);
            let mut sva_cm_s = Vec::with_capacity(32);
            for k in 0..32 {
                let period = 1.6 + (k as f64 * (7.8 - 1.6)) / 31.0;
                periods_s.push(period);
                let sdof = Sdof::new(period, dt, 0.05);
                let xn = velocity(&sdof, &hn);
                let xe = velocity(&sdof, &he);
                let mut peak = 0.0_f64;
                for i in 0..n {
                    let a = xn[i] + vn[i];
                    let b = xe[i] + ve[i];
                    peak = peak.max(a * a + b * b);
                }
                sva_cm_s.push(peak.sqrt());
            }
            let max_sva_cm_s = sva_cm_s.iter().copied().fold(0.0_f64, f64::max);
            let mut sva_by_band = [0.0; 7];
            let mut class_by_band = [0u8; 7];
            let mut class_level = 0u8;
            for (i, &(s, e)) in LPGM_BANDS.iter().enumerate() {
                let band_max = sva_cm_s[s..e].iter().copied().fold(0.0_f64, f64::max);
                sva_by_band[i] = band_max;
                class_by_band[i] = lpgm_class(band_max);
                class_level = class_level.max(class_by_band[i]);
            }
            LpgmAnalysis {
                max_sva_cm_s,
                class_level,
                periods_s,
                sva_cm_s,
                sva_by_band,
                class_by_band,
            }
        }

        pub fn compute_fourier_and_hvsr(
            wide_n: &[f64],
            wide_e: &[f64],
            wide_z: &[f64],
            fs: f64,
            triaxial: bool,
        ) -> (FourierData, AxisPeaks, Option<f64>, Option<f64>) {
            let n = wide_n.len().min(wide_e.len()).min(wide_z.len());
            if n < 8 {
                return (
                    FourierData {
                        freq_hz: Vec::new(),
                        ns: Vec::new(),
                        ew: Vec::new(),
                        ud: Vec::new(),
                        hvsr: Vec::new(),
                    },
                    AxisPeaks::default(),
                    None,
                    None,
                );
            }
            let dt = 1.0 / fs;
            let fas = |x: &[f64]| -> (Vec<f64>, Vec<f64>) {
                let spec = rfft(x, x.len());
                let df = fs / x.len() as f64;
                let freqs: Vec<f64> = (0..spec.len()).map(|k| k as f64 * df).collect();
                let amps: Vec<f64> = spec.iter().map(|c| c.norm() * dt).collect();
                let smoothed = parzen_smooth(&freqs, &amps, 0.4);
                (freqs, smoothed)
            };
            let (freqs, sn) = fas(&wide_n[..n]);
            let (_, se) = fas(&wide_e[..n]);
            let (_, sz) = fas(&wide_z[..n]);

            let f_min = 0.1_f64;
            let f_max = (0.8 * fs * 0.5).min(40.0).max(f_min * 2.0);

            let dom_freq = |s: &[f64]| -> f64 {
                let mut best_f = 0.0;
                let mut best_a = 0.0;
                for (&f, &a) in freqs.iter().zip(s.iter()).skip(1) {
                    if f >= f_min && f <= f_max && a > best_a {
                        best_a = a;
                        best_f = f;
                    }
                }
                best_f
            };
            let dominant = AxisPeaks {
                ew: dom_freq(&se),
                ns: dom_freq(&sn),
                ud: dom_freq(&sz),
            };

            let grid = logspace(f_min, f_max, 240);
            let interp = |y: &[f64], f: f64| -> f64 {
                let df = freqs[1] - freqs[0];
                if df <= 0.0 {
                    return 0.0;
                }
                let pos = (f / df).clamp(0.0, (y.len() - 1) as f64);
                let i0 = pos.floor() as usize;
                let i1 = (i0 + 1).min(y.len() - 1);
                let frac = pos - i0 as f64;
                y[i0] * (1.0 - frac) + y[i1] * frac
            };
            let mut o_n = Vec::with_capacity(grid.len());
            let mut o_e = Vec::with_capacity(grid.len());
            let mut o_z = Vec::with_capacity(grid.len());
            let mut o_hv = Vec::with_capacity(grid.len());
            let mut hvsr_f0 = None;
            let mut hvsr_a0 = 0.0_f64;
            for &f in &grid {
                let vn = interp(&sn, f);
                let ve = interp(&se, f);
                let vz = interp(&sz, f);
                o_n.push(vn);
                o_e.push(ve);
                o_z.push(vz);
                let hv = if triaxial && vz > 1e-12 {
                    ((vn * vn + ve * ve) * 0.5).sqrt() / vz
                } else {
                    0.0
                };
                if triaxial && (0.2..=20.0).contains(&f) && hv > hvsr_a0 {
                    hvsr_a0 = hv;
                    hvsr_f0 = Some(f);
                }
                o_hv.push(hv);
            }

            (
                FourierData {
                    freq_hz: grid,
                    ns: o_n,
                    ew: o_e,
                    ud: o_z,
                    hvsr: o_hv,
                },
                dominant,
                hvsr_f0,
                hvsr_f0.map(|_| hvsr_a0),
            )
        }

        pub fn compute_response_spectra(
            wide_n: &[f64],
            wide_e: &[f64],
            wide_z: &[f64],
            fs: f64,
        ) -> ResponseSpectraData {
            let dt = 1.0 / fs;
            let periods_s = logspace(0.05, 20.0, 96);
            let mut sv_ns = Vec::with_capacity(periods_s.len());
            let mut sv_ew = Vec::with_capacity(periods_s.len());
            let mut sv_ud = Vec::with_capacity(periods_s.len());
            let mut sv_h = Vec::with_capacity(periods_s.len());
            let mut sa_ns_gal = Vec::with_capacity(periods_s.len());
            let mut sa_ew_gal = Vec::with_capacity(periods_s.len());
            let mut sa_ud_gal = Vec::with_capacity(periods_s.len());
            let mut sa_h_gal = Vec::with_capacity(periods_s.len());

            let n = wide_n.len().min(wide_e.len()).min(wide_z.len());
            for &period in &periods_s {
                let sdof = Sdof::new(period, dt, 0.05);
                let vn = velocity(&sdof, &wide_n[..n]);
                let ve = velocity(&sdof, &wide_e[..n]);
                let vz = velocity(&sdof, &wide_z[..n]);
                let dn = displacement(&sdof, &wide_n[..n]);
                let de = displacement(&sdof, &wide_e[..n]);
                let dz = displacement(&sdof, &wide_z[..n]);

                let mut pn = 0.0_f64;
                let mut pe = 0.0_f64;
                let mut pz = 0.0_f64;
                let mut ph = 0.0_f64;
                let mut sdn = 0.0_f64;
                let mut sde = 0.0_f64;
                let mut sdz = 0.0_f64;
                let mut sdh = 0.0_f64;
                for i in 0..n {
                    pn = pn.max(vn[i].abs());
                    pe = pe.max(ve[i].abs());
                    pz = pz.max(vz[i].abs());
                    ph = ph.max(vn[i].hypot(ve[i]));
                    sdn = sdn.max(dn[i].abs());
                    sde = sde.max(de[i].abs());
                    sdz = sdz.max(dz[i].abs());
                    sdh = sdh.max(dn[i].hypot(de[i]));
                }
                let w = 2.0 * PI / period;
                let w2 = w * w;
                sv_ns.push(pn);
                sv_ew.push(pe);
                sv_ud.push(pz);
                sv_h.push(ph);
                sa_ns_gal.push(w2 * sdn);
                sa_ew_gal.push(w2 * sde);
                sa_ud_gal.push(w2 * sdz);
                sa_h_gal.push(w2 * sdh);
            }

            ResponseSpectraData {
                periods_s,
                sv_ns,
                sv_ew,
                sv_ud,
                sv_h,
                sa_ns_gal,
                sa_ew_gal,
                sa_ud_gal,
                sa_h_gal,
            }
        }
    }

    /// Deterministic noise in [-0.5, 0.5) (SplitMix64).
    fn noise(n: usize, seed: u64) -> Vec<f64> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = s;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64 - 0.5
            })
            .collect()
    }

    /// Three components of `n` samples at `fs`: noise plus a 20 s strong
    /// burst a quarter of the way in (as in the audit benchmark).
    fn quake(n: usize, fs: f64, seed: u64) -> [Vec<f64>; 3] {
        let mut c = [noise(n, seed), noise(n, seed + 1), noise(n, seed + 2)];
        let i0 = n / 4;
        let len = ((20.0 * fs) as usize).min(n - i0);
        for k in 0..len {
            let t = k as f64 / fs;
            let env = (PI * t / 20.0).sin().powi(2);
            c[0][i0 + k] +=
                120.0 * env * (2.0 * PI * 1.7 * t).sin() + 30.0 * env * (2.0 * PI * 0.3 * t).sin();
            c[1][i0 + k] += 90.0 * env * (2.0 * PI * 2.3 * t + 0.4).cos();
            c[2][i0 + k] += 50.0 * env * (2.0 * PI * 4.1 * t).sin();
        }
        c
    }

    /// `(label, ns, ew, ud, fs)` cases: bursts at several rates and lengths
    /// (including every length up to 9 and lengths that differ between the
    /// components), an impulse, a zero vertical and inputs with `NaN` and
    /// infinite samples.
    #[allow(clippy::type_complexity)]
    fn cases() -> Vec<(String, Vec<f64>, Vec<f64>, Vec<f64>, f64)> {
        let mut out = Vec::new();
        for n in 0..=9 {
            let [a, b, c] = quake(n, 100.0, 3 + n as u64);
            out.push((format!("len {n}"), a, b, c, 100.0));
        }
        for (fs, secs) in [(100.0, 60.0), (100.0, 61.37), (50.0, 40.0), (200.0, 30.0)] {
            for fs_scale in [1.0, 0.75] {
                let rate = fs * fs_scale;
                let n = (secs * rate) as usize;
                let [a, b, c] = quake(n, rate, 7);
                out.push((format!("burst {secs} s at {rate} Hz"), a, b, c, rate));
            }
        }
        let [a, mut b, c] = quake(3001, 100.0, 21);
        b.truncate(2500);
        out.push(("unequal lengths".into(), a, b, c, 100.0));
        let mut imp = vec![0.0; 4000];
        imp[1234] = 1000.0;
        out.push((
            "impulse, zero vertical".into(),
            imp.clone(),
            imp.iter().map(|v| -0.5 * v).collect(),
            vec![0.0; 4000],
            100.0,
        ));
        let [mut a, mut b, mut c] = quake(3000, 100.0, 31);
        a[1500] = f64::NAN;
        b[10] = f64::INFINITY;
        c[2999] = f64::NAN;
        out.push(("non-finite samples".into(), a, b, c, 100.0));
        let [_, _, c] = quake(2000, 100.0, 51);
        out.push((
            "vertical only".into(),
            vec![0.0; 2000],
            vec![-0.0; 2000],
            c,
            100.0,
        ));
        for scale in [1e-158, 1e-140, 1e150, 1e160] {
            let c = quake(2000, 100.0, 41).map(|x| x.iter().map(|v| v * scale).collect());
            let [a, b, c]: [Vec<f64>; 3] = c;
            out.push((format!("amplitudes around {scale}"), a, b, c, 100.0));
        }
        out
    }

    #[track_caller]
    fn assert_bits(a: &[f64], b: &[f64], what: &str) {
        assert_eq!(a.len(), b.len(), "{what}: length");
        for (i, (x, y)) in a.iter().zip(b).enumerate() {
            // A NaN's sign and payload depend on the CPU (x86 makes the
            // default NaN negative, ARM positive), so any NaN matches any NaN.
            if x.is_nan() && y.is_nan() {
                continue;
            }
            assert_eq!(x.to_bits(), y.to_bits(), "{what}[{i}]: {x} vs {y}");
        }
    }

    #[track_caller]
    fn assert_peaks_bits(a: &AxisPeaks, b: &AxisPeaks, what: &str) {
        assert_bits(&[a.ew, a.ns, a.ud], &[b.ew, b.ns, b.ud], what);
    }

    #[test]
    fn response_spectra_are_bitwise_the_reference() {
        for (label, ns, ew, ud, fs) in cases() {
            let a = compute_response_spectra(&ns, &ew, &ud, fs);
            let b = reference::compute_response_spectra(&ns, &ew, &ud, fs);
            for (name, x, y) in [
                ("periods_s", &a.periods_s, &b.periods_s),
                ("sv_ns", &a.sv_ns, &b.sv_ns),
                ("sv_ew", &a.sv_ew, &b.sv_ew),
                ("sv_ud", &a.sv_ud, &b.sv_ud),
                ("sv_h", &a.sv_h, &b.sv_h),
                ("sa_ns_gal", &a.sa_ns_gal, &b.sa_ns_gal),
                ("sa_ew_gal", &a.sa_ew_gal, &b.sa_ew_gal),
                ("sa_ud_gal", &a.sa_ud_gal, &b.sa_ud_gal),
                ("sa_h_gal", &a.sa_h_gal, &b.sa_h_gal),
            ] {
                assert_bits(x, y, &format!("{label}: {name}"));
            }
        }
    }

    #[test]
    fn lpgm_is_bitwise_the_reference() {
        for (label, ns, ew, _, fs) in cases() {
            let a = compute_lpgm(&ns, &ew, fs);
            let b = reference::compute_lpgm(&ns, &ew, fs);
            assert_bits(&a.periods_s, &b.periods_s, &format!("{label}: periods"));
            assert_bits(&a.sva_cm_s, &b.sva_cm_s, &format!("{label}: sva"));
            assert_bits(&a.sva_by_band, &b.sva_by_band, &format!("{label}: bands"));
            assert_bits(
                &[a.max_sva_cm_s],
                &[b.max_sva_cm_s],
                &format!("{label}: max"),
            );
            assert_eq!(a.class_by_band, b.class_by_band, "{label}");
            assert_eq!(a.class_level, b.class_level, "{label}");
        }
    }

    #[test]
    fn fourier_and_hvsr_are_bitwise_the_reference() {
        for (label, ns, ew, ud, fs) in cases() {
            for triaxial in [true, false] {
                let what = format!("{label}, triaxial {triaxial}");
                let (fa, da, f0a, a0a) = compute_fourier_and_hvsr(&ns, &ew, &ud, fs, triaxial);
                let (fb, db, f0b, a0b) =
                    reference::compute_fourier_and_hvsr(&ns, &ew, &ud, fs, triaxial);
                assert_bits(&fa.freq_hz, &fb.freq_hz, &format!("{what}: freq"));
                assert_bits(&fa.ns, &fb.ns, &format!("{what}: ns"));
                assert_bits(&fa.ew, &fb.ew, &format!("{what}: ew"));
                assert_bits(&fa.ud, &fb.ud, &format!("{what}: ud"));
                assert_bits(&fa.hvsr, &fb.hvsr, &format!("{what}: hvsr"));
                assert_peaks_bits(&da, &db, &format!("{what}: dominant"));
                assert_eq!(f0a.map(f64::to_bits), f0b.map(f64::to_bits), "{what}: f0");
                assert_eq!(a0a.map(f64::to_bits), a0b.map(f64::to_bits), "{what}: a0");
            }
        }
    }

    #[test]
    fn parzen_smoothing_is_bitwise_the_reference() {
        for (n, df, bw) in [
            (0usize, 0.1, 0.4),
            (2, 0.1, 0.4),
            (5, 0.1, 0.4),
            (7, 0.5, 0.4),
            (9, 0.25, 0.4),
            (200, 0.05, 0.4),
            (3001, 0.01, 0.4),
            (3001, 0.01, 2.0),
            (64, 0.0, 0.4),
        ] {
            let freq: Vec<f64> = (0..n).map(|k| k as f64 * df).collect();
            let mut spec: Vec<f64> = noise(n, 41 + n as u64).iter().map(|v| v.abs()).collect();
            if n > 4 {
                spec[n / 2] = f64::NAN;
            }
            let b = reference::parzen_smooth(&freq, &spec, bw);
            let a = parzen_smooth(&freq, &spec, bw, n);
            assert_bits(&a, &b, &format!("n {n}, df {df}, bw {bw}"));
            // Smoothing only a prefix leaves those bins as they were and
            // the rest unsmoothed.
            for upto in [0, 1, n / 3, n.saturating_sub(1)] {
                let upto = upto.min(n);
                let a = parzen_smooth(&freq, &spec, bw, upto);
                assert_bits(&a[..upto], &b[..upto], &format!("n {n} upto {upto}"));
                assert_bits(&a[upto..], &spec[upto..], &format!("n {n} rest {upto}"));
            }
        }
    }

    #[test]
    fn realtime_curve_selects_the_held_level_of_every_window() {
        for (label, ns, ew, ud, fs) in cases() {
            for vector in [
                jma_filter_fft(&demeaned_axes(&ns, &ew, &ud), fs),
                // Ties, a long decay and plateaus.
                ns.iter().map(|v| (v.abs() * 0.1).round()).collect(),
                (0..ns.len()).map(|i| (-(i as f64) / 900.0).exp()).collect(),
                (0..ns.len()).map(|i| (i / 700 % 3) as f64).collect(),
            ] {
                let n = vector.len();
                let hold = (0.3 * fs - 1e-9).ceil().max(1.0) as usize;
                let win = (60.0 * fs).round() as usize;
                let step = ((0.2 * fs).round() as usize).max(n / 400).max(1);
                let (mut t, mut want) = (Vec::new(), Vec::new());
                for i in (0..n).step_by(step) {
                    let mut w = vector[(i + 1).saturating_sub(win)..=i].to_vec();
                    w.sort_unstable_by(f64::total_cmp);
                    let a = if w.len() >= hold {
                        w[w.len() - hold]
                    } else {
                        w.iter().copied().fold(0.0, f64::max)
                    };
                    t.push(i as f64 * (1.0 / fs));
                    want.push(if a > 0.0 {
                        (2.0 * a.log10() + 0.94).max(0.0)
                    } else {
                        0.0
                    });
                }
                let got = jma_realtime_curve(&vector, hold, fs);
                assert_bits(&got.t_s, &t, &format!("{label}: times"));
                assert_bits(&got.values, &want, &format!("{label}: realtime"));
            }
        }
    }

    #[test]
    fn plots_keep_the_extremes_of_every_bucket() {
        for (n, max_pts) in [(0, 8), (8, 8), (9, 8), (1601, 1600), (5000, 64), (50, 2)] {
            let axes = quake(n, 100.0, 5);
            let plot = downsample_triaxial(&axes, 100.0, max_pts);
            let (mut t, mut want) = (Vec::new(), [vec![], vec![], vec![]]);
            if n <= max_pts || max_pts < 4 {
                t.extend((0..n).map(|i| i as f64 / 100.0));
                want = axes;
            } else {
                let buckets = max_pts / 2;
                for b in 0..buckets {
                    let (i0, i1) = (b * n / buckets, (b + 1) * n / buckets);
                    t.extend([i0 as f64 / 100.0, (i1 - 1) as f64 / 100.0]);
                    for (out, x) in want.iter_mut().zip(&axes) {
                        let mut x = x[i0..i1].to_vec();
                        x.sort_unstable_by(f64::total_cmp);
                        out.extend([x[0], x[x.len() - 1]]);
                    }
                }
            }
            assert_eq!(plot.t_s, t, "{n} to {max_pts}");
            assert_eq!([plot.ns, plot.ew, plot.ud], want, "{n} to {max_pts}");
        }
    }
}
