//! Full multi-stage instrument response evaluation and deconvolution,
//! ported from ObsPy's `evalresp` 3.x (`check_channel` → `norm_resp` →
//! `calc_resp`) and `Trace.remove_response`.
//!
//! Supports arbitrary multi-stage responses parsed from SEED RESP, SeisComP3
//! XML (`sc3ml`), and FDSN StationXML — including Laplace (rad/s & Hz)
//! poles-and-zeros, symmetric/asymmetric FIR stages, decimation delay
//! correction, per-stage gain normalization, unit scaling (`cm`/`mm`/`nm`),
//! and frequency-domain conversion between displacement, velocity, and
//! acceleration.

use std::f64::consts::PI;

use num_complex::Complex64;
use qn_core::{Nslc, Paz, ResponseUnits};
use serde::{Deserialize, Serialize};

use crate::detrend::{demean, detrend_linear};
use crate::error::{DspError, Result};
use crate::response::{GroundMotion, cos_band, invert_spectrum_water_level, npts2nfft};
use crate::spectrum::{irfft, rfft};
use crate::window::{TaperKind, taper};

/// Default pre-filter corners `[f1, f2, f3, f4]` (Hz) for strong-motion / broadband deconvolution.
pub const DEFAULT_PRE_FILT: [f64; 4] = [0.01, 0.02, 40.0, 45.0];
/// Default water level (dB) matching ObsPy / `calibrate.py`.
pub const DEFAULT_WATER_LEVEL_DB: f64 = 60.0;
/// Default total cosine taper fraction (2.5% per end, capped at 30 s per end).
pub const DEFAULT_TAPER_FRACTION: f64 = 0.05;
/// Maximum cosine taper per side in seconds.
pub const DEFAULT_TAPER_MAX_S: f64 = 30.0;
/// Minimum continuous trace length (seconds) required for frequency-domain deconvolution.
pub const MIN_DECONV_DURATION_S: f64 = 4.0;

const FIR_NORM_TOL: f64 = 0.02;

/// Analogue or digital-flat poles-and-zeros stage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RespPaz {
    /// `false` = Laplace rad/s (SEED `A`), `true` = Laplace Hz (SEED `B`).
    pub laplace_hz: bool,
    pub a0: f64,
    pub a0_freq: f64,
    pub zeros: Vec<Complex64>,
    pub poles: Vec<Complex64>,
}

/// FIR coefficient symmetry (SEED B061 / B054).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FirSymmetry {
    Asym,
    /// Odd-length symmetric FIR (half + center stored).
    Sym1,
    /// Even-length symmetric FIR (half stored).
    Sym2,
}

/// Digital FIR filter stage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RespFir {
    pub symmetry: FirSymmetry,
    pub coeffs: Vec<f64>,
}

/// Filter attached to a response stage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RespFilter {
    Paz(RespPaz),
    Fir(RespFir),
}

/// Decimation metadata (SEED B057 / StationXML `<Decimation>`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RespDecimation {
    pub input_sample_rate: f64,
    pub factor: u32,
    pub offset: i32,
    pub estimated_delay: f64,
    pub correction_applied: f64,
}

/// One stage in a multi-stage instrument response chain.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RespStage {
    pub sequence: u32,
    pub input_units: String,
    pub output_units: String,
    pub filter: Option<RespFilter>,
    pub decimation: Option<RespDecimation>,
    /// `(gain_value, gain_frequency_hz)`.
    pub gain: Option<(f64, f64)>,
}

/// One time-bounded response epoch for a single SEED channel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RespEpoch {
    pub net: String,
    pub sta: String,
    pub loc: String,
    pub cha: String,
    /// Inclusive start timestamp (Unix epoch seconds, UTC).
    pub start: f64,
    /// Optional inclusive end timestamp (Unix epoch seconds, UTC); `None` = open-ended.
    pub end: Option<f64>,
    /// Stages ordered by `sequence >= 1`.
    pub stages: Vec<RespStage>,
    /// Overall stage-0 sensitivity `(value, frequency_hz)` if declared.
    pub sensitivity: Option<(f64, f64)>,
    /// Display name of the file this epoch came from.
    pub source_file: String,
    /// Format label (`"SEED RESP"`, `"SeisComP XML"`, `"StationXML"`, `"FDSN PAZ"`).
    pub format: String,
}

impl RespEpoch {
    /// Returns true if `epoch_s` falls within `[self.start, self.end]`.
    pub fn contains(&self, epoch_s: f64) -> bool {
        epoch_s >= self.start && self.end.is_none_or(|e| epoch_s <= e)
    }

    /// Primary physical input unit (`M/S`, `M/S**2`, `M`, ...) declared by stage 1.
    pub fn input_units(&self) -> &str {
        self.stages
            .first()
            .map(|s| s.input_units.as_str())
            .unwrap_or("")
    }

    /// Overall scalar sensitivity (product of stage gains, or stage-0 sensitivity).
    pub fn overall_sensitivity(&self) -> f64 {
        if let Some((v, _)) = self.sensitivity
            && v.is_finite()
            && v != 0.0
        {
            return v;
        }
        let mut prod = 1.0;
        let mut any = false;
        for s in &self.stages {
            if let Some((g, _)) = s.gain
                && g.is_finite()
                && g != 0.0
            {
                prod *= g;
                any = true;
            }
        }
        if any { prod } else { 0.0 }
    }

    /// Builds a single-stage `RespEpoch` from an FDSN `Paz` (open time range).
    pub fn from_paz(nslc: &Nslc, paz: &Paz, source_file: &str) -> Self {
        let input_units = match &paz.input_units {
            ResponseUnits::Displacement => "M".to_string(),
            ResponseUnits::Velocity => "M/S".to_string(),
            ResponseUnits::Acceleration => "M/S**2".to_string(),
            ResponseUnits::Other(s) => s.clone(),
        };
        let freq = if paz.sensitivity_freq.is_finite() && paz.sensitivity_freq > 0.0 {
            paz.sensitivity_freq
        } else {
            1.0
        };
        let stage = RespStage {
            sequence: 1,
            input_units,
            output_units: "COUNTS".to_string(),
            filter: Some(RespFilter::Paz(RespPaz {
                laplace_hz: paz.hertz,
                a0: paz.normalization,
                a0_freq: if paz.normalization_freq.is_finite() && paz.normalization_freq > 0.0 {
                    paz.normalization_freq
                } else {
                    freq
                },
                zeros: paz.zeros.clone(),
                poles: paz.poles.clone(),
            })),
            decimation: None,
            gain: Some((paz.sensitivity, freq)),
        };
        Self {
            net: nslc.net.clone(),
            sta: nslc.sta.clone(),
            loc: nslc.loc.clone(),
            cha: nslc.cha.clone(),
            start: f64::NEG_INFINITY,
            end: None,
            stages: vec![stage],
            sensitivity: Some((paz.sensitivity, freq)),
            source_file: source_file.to_string(),
            format: "FDSN PAZ".to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnitCode {
    Dis,
    Vel,
    Acc,
    Volts,
    Counts,
    Tesla,
    Pressure,
    Undef,
}

fn unit_code(raw: &str) -> UnitCode {
    match ResponseUnits::from_seed(raw).0 {
        ResponseUnits::Displacement => return UnitCode::Dis,
        ResponseUnits::Velocity => return UnitCode::Vel,
        ResponseUnits::Acceleration => return UnitCode::Acc,
        ResponseUnits::Other(_) => {}
    }
    match raw.trim().to_ascii_uppercase().as_str() {
        "M/M" | "M**3/M**3" => UnitCode::Dis,
        "V" | "VOLT" | "VOLTS" | "V/M" => UnitCode::Volts,
        "COUNT" | "COUNTS" => UnitCode::Counts,
        "T" => UnitCode::Tesla,
        "PA" | "PASCAL" | "PASCALS" | "MBAR" => UnitCode::Pressure,
        _ => UnitCode::Undef,
    }
}

enum PreparedFilter {
    Paz {
        laplace_hz: bool,
        a0: f64,
        a0_freq: f64,
        zeros: Vec<Complex64>,
        poles: Vec<Complex64>,
    },
    Fir {
        symmetry: FirSymmetry,
        coeffs: Vec<f64>,
        h0: f64,
        boxcar: bool,
    },
}

struct PreparedStage {
    filter: Option<PreparedFilter>,
    sample_interval: f64,
    correction_applied: f64,
    gain: Option<(f64, f64)>,
}

fn prepare_fir(mut symmetry: FirSymmetry, source: &[f64]) -> PreparedFilter {
    let mut coeffs = source.to_vec();
    let nc = coeffs.len();
    if symmetry == FirSymmetry::Asym && nc > 0 {
        let sum: f64 = coeffs.iter().sum();
        if sum != 0.0 && !sum.is_nan() && !(1.0 - FIR_NORM_TOL..=1.0 + FIR_NORM_TOL).contains(&sum)
        {
            for c in &mut coeffs {
                *c /= sum;
            }
        }
        if nc.is_multiple_of(2) {
            let n0 = nc / 2;
            let symmetric = (0..n0).all(|k| coeffs[n0 + k] == coeffs[n0 - k - 1]);
            if symmetric {
                symmetry = FirSymmetry::Sym2;
                coeffs.truncate(n0);
            }
        } else {
            let n0 = (nc - 1) / 2;
            let symmetric = (1..(nc - n0)).all(|k| coeffs[n0 + k] == coeffs[n0 - k]);
            if symmetric {
                symmetry = FirSymmetry::Sym1;
                coeffs.truncate(nc - n0);
            }
        }
    }
    let boxcar = !coeffs.is_empty() && coeffs.iter().all(|&c| c == coeffs[0]);
    PreparedFilter::Fir {
        symmetry,
        coeffs,
        h0: 1.0,
        boxcar,
    }
}

fn analog_trans(
    laplace_hz: bool,
    a0: f64,
    zeros: &[Complex64],
    poles: &[Complex64],
    freq: f64,
) -> Complex64 {
    let omega = if laplace_hz { freq } else { 2.0 * PI * freq };
    let s = Complex64::new(0.0, omega);
    let mut num = Complex64::new(1.0, 0.0);
    for &z in zeros {
        num *= s - z;
    }
    let mut den = Complex64::new(1.0, 0.0);
    for &p in poles {
        den *= s - p;
    }
    let mod2 = den.norm_sqr();
    let ratio = if mod2 != 0.0 {
        num * den.conj() / mod2
    } else {
        num * den.conj()
    };
    ratio * a0
}

fn fir_trans(
    symmetry: FirSymmetry,
    coeffs: &[f64],
    h0: f64,
    boxcar: bool,
    w: f64,
    sint: f64,
) -> Complex64 {
    let na = coeffs.len();
    if na == 0 {
        return Complex64::new(1.0, 0.0);
    }
    let theta = w * sint;
    if symmetry == FirSymmetry::Asym {
        if boxcar {
            let re = if theta == 0.0 {
                1.0
            } else {
                ((theta / 2.0) * na as f64).sin() / (theta / 2.0).sin() * coeffs[0]
            };
            return Complex64::new(re, 0.0);
        }
        let z = Complex64::new(theta.cos(), -theta.sin());
        let mut acc = Complex64::new(coeffs[na - 1], 0.0);
        for &c in coeffs[..na - 1].iter().rev() {
            acc = acc * z + Complex64::new(c, 0.0);
        }
        return acc * h0;
    }
    let step = Complex64::new(theta.cos(), theta.sin());
    let mut c = match symmetry {
        FirSymmetry::Sym1 => step,
        FirSymmetry::Sym2 => Complex64::new((theta / 2.0).cos(), (theta / 2.0).sin()),
        FirSymmetry::Asym => unreachable!(),
    };
    let last = match symmetry {
        FirSymmetry::Sym1 => na.saturating_sub(2),
        FirSymmetry::Sym2 => na.saturating_sub(1),
        FirSymmetry::Asym => unreachable!(),
    };
    let mut sum = 0.0;
    if symmetry == FirSymmetry::Sym2 || na > 1 {
        for &coeff in coeffs[..=last].iter().rev() {
            sum += coeff * c.re;
            c *= step;
        }
    }
    let val = match symmetry {
        FirSymmetry::Sym1 => (coeffs[na - 1] + 2.0 * sum) * h0,
        FirSymmetry::Sym2 => 2.0 * sum * h0,
        FirSymmetry::Asym => unreachable!(),
    };
    Complex64::new(val, 0.0)
}

/// Frequencies [`fir_trans_block`] evaluates together.
const FIR_BLOCK: usize = 64;

/// `fir_trans(symmetry, coeffs, h0, boxcar, 2π·f, sint)` into `out[j]` for
/// each `f = freqs[j]` (at most [`FIR_BLOCK`] of them), bit for bit, with
/// the loops swapped: coefficients outside, frequencies inside, so the
/// frequencies' independent recurrences overlap instead of each waiting on
/// its own chain. Every frequency still gets exactly `fir_trans`'s
/// operations in its order: `num_complex`'s `Mul` then `+ (c, 0)` for the
/// Horner step, its `MulAssign` for the symmetric rotation.
fn fir_trans_block(
    symmetry: FirSymmetry,
    coeffs: &[f64],
    h0: f64,
    boxcar: bool,
    freqs: &[f64],
    sint: f64,
    out: &mut [Complex64],
) {
    let na = coeffs.len();
    let m = freqs.len();
    debug_assert!(m <= FIR_BLOCK && out.len() == m);
    // Paths without a coefficient recurrence stay per frequency.
    let direct = na == 0
        || match symmetry {
            FirSymmetry::Asym => boxcar,
            FirSymmetry::Sym1 => na < 2,
            FirSymmetry::Sym2 => false,
        };
    if direct {
        for (o, &f) in out.iter_mut().zip(freqs) {
            *o = fir_trans(symmetry, coeffs, h0, boxcar, 2.0 * PI * f, sint);
        }
        return;
    }
    let mut zr = [0.0; FIR_BLOCK];
    let mut zi = [0.0; FIR_BLOCK];
    let mut ar = [0.0; FIR_BLOCK];
    let mut ai = [0.0; FIR_BLOCK];
    let (zr, zi) = (&mut zr[..m], &mut zi[..m]);
    let (ar, ai) = (&mut ar[..m], &mut ai[..m]);
    if symmetry == FirSymmetry::Asym {
        // acc = c[na-1]; acc = acc·z + c[k] for k = na-2 down to 0; z = e^(−iθ).
        for (j, &f) in freqs.iter().enumerate() {
            let theta = 2.0 * PI * f * sint;
            zr[j] = theta.cos();
            zi[j] = -theta.sin();
            ar[j] = coeffs[na - 1];
            ai[j] = 0.0;
        }
        for &c in coeffs[..na - 1].iter().rev() {
            for j in 0..m {
                let re = ar[j] * zr[j] - ai[j] * zi[j];
                let im = ar[j] * zi[j] + ai[j] * zr[j];
                ar[j] = re + c;
                ai[j] = im + 0.0;
            }
        }
        for j in 0..m {
            out[j] = Complex64::new(ar[j], ai[j]) * h0;
        }
        return;
    }
    // sum += coeff·Re(c); c *= step, from the last stored tap down; step =
    // e^(iθ), c starting at step (Sym1) or e^(iθ/2) (Sym2).
    let sym1 = symmetry == FirSymmetry::Sym1;
    let mut sum = [0.0; FIR_BLOCK];
    let sum = &mut sum[..m];
    for (j, &f) in freqs.iter().enumerate() {
        let theta = 2.0 * PI * f * sint;
        zr[j] = theta.cos();
        zi[j] = theta.sin();
        if sym1 {
            ar[j] = zr[j];
            ai[j] = zi[j];
        } else {
            ar[j] = (theta / 2.0).cos();
            ai[j] = (theta / 2.0).sin();
        }
    }
    let last = if sym1 { na - 2 } else { na - 1 };
    for &coeff in coeffs[..=last].iter().rev() {
        for j in 0..m {
            sum[j] += coeff * ar[j];
            let re = ar[j] * zr[j] - ai[j] * zi[j];
            let im = ai[j] * zr[j] + ar[j] * zi[j];
            ar[j] = re;
            ai[j] = im;
        }
    }
    for j in 0..m {
        let val = if sym1 {
            (coeffs[na - 1] + 2.0 * sum[j]) * h0
        } else {
            2.0 * sum[j] * h0
        };
        out[j] = Complex64::new(val, 0.0);
    }
}

fn prepare_epoch(epoch: &RespEpoch) -> Result<(Vec<PreparedStage>, f64, String)> {
    let id = format!("{}.{}.{}.{}", epoch.net, epoch.sta, epoch.loc, epoch.cha);
    if epoch.stages.is_empty() {
        return Err(DspError::InvalidParameter {
            name: "resp.stages",
            reason: format!("RESP {id} has no response stages"),
        });
    }
    let mut stages: Vec<PreparedStage> = Vec::with_capacity(epoch.stages.len());
    for s in &epoch.stages {
        let filter = match &s.filter {
            None => None,
            Some(RespFilter::Paz(p)) => Some(PreparedFilter::Paz {
                laplace_hz: p.laplace_hz,
                a0: p.a0,
                a0_freq: p.a0_freq,
                zeros: p.zeros.clone(),
                poles: p.poles.clone(),
            }),
            Some(RespFilter::Fir(f)) => Some(prepare_fir(f.symmetry, &f.coeffs)),
        };
        if let Some((g, _)) = s.gain
            && (!g.is_finite() || g == 0.0)
        {
            return Err(DspError::InvalidParameter {
                name: "resp.gain",
                reason: format!("RESP {id} stage {} has zero/non-finite gain", s.sequence),
            });
        }
        let rate = s
            .decimation
            .as_ref()
            .map(|d| d.input_sample_rate)
            .unwrap_or(0.0);
        stages.push(PreparedStage {
            filter,
            sample_interval: if rate > 0.0 { 1.0 / rate } else { 0.0 },
            correction_applied: s
                .decimation
                .as_ref()
                .map(|d| d.correction_applied)
                .unwrap_or(0.0),
            gain: s.gain,
        });
    }
    if let Some((sv, _)) = epoch.sensitivity
        && (!sv.is_finite() || sv == 0.0)
    {
        return Err(DspError::InvalidParameter {
            name: "resp.sensitivity",
            reason: format!("RESP {id} has zero/non-finite overall sensitivity"),
        });
    }

    let mut sensfreq = epoch.sensitivity.map(|(_, f)| f).unwrap_or(0.0);
    if epoch.sensitivity.is_none() {
        for s in &stages {
            if let Some((_, f)) = s.gain
                && f != 0.0
            {
                sensfreq = f;
            }
        }
    }

    let mut calc_sensit = 1.0;
    let mut any_stage_gain = false;
    for s in &mut stages {
        let Some((mut gval, mut gfreq)) = s.gain else {
            continue;
        };
        any_stage_gain = true;
        let need_norm = gfreq != sensfreq
            || matches!(
                s.filter,
                Some(PreparedFilter::Paz { a0_freq, .. }) if a0_freq != sensfreq
            );
        if need_norm && sensfreq > 0.0 {
            let (df, of) = match &mut s.filter {
                Some(PreparedFilter::Paz {
                    laplace_hz,
                    a0,
                    zeros,
                    poles,
                    ..
                }) if !zeros.is_empty() || !poles.is_empty() => {
                    *a0 = 1.0;
                    let df = analog_trans(*laplace_hz, 1.0, zeros, poles, gfreq);
                    let of = analog_trans(*laplace_hz, 1.0, zeros, poles, sensfreq);
                    (Some(df), Some(of))
                }
                Some(PreparedFilter::Fir {
                    symmetry,
                    coeffs,
                    h0,
                    boxcar,
                }) if !coeffs.is_empty() && s.sample_interval > 0.0 => {
                    *h0 = 1.0;
                    let df = fir_trans(
                        *symmetry,
                        coeffs,
                        1.0,
                        *boxcar,
                        2.0 * PI * gfreq,
                        s.sample_interval,
                    );
                    let of = fir_trans(
                        *symmetry,
                        coeffs,
                        1.0,
                        *boxcar,
                        2.0 * PI * sensfreq,
                        s.sample_interval,
                    );
                    (Some(df), Some(of))
                }
                _ => (None, None),
            };
            if let (Some(df), Some(of)) = (df, of) {
                let df_abs = df.norm();
                let of_abs = of.norm();
                if df_abs > 0.0 && of_abs > 0.0 {
                    gval = (gval / df_abs) * of_abs;
                    gfreq = sensfreq;
                    match &mut s.filter {
                        Some(PreparedFilter::Paz { a0, a0_freq, .. }) => {
                            *a0 = 1.0 / of_abs;
                            *a0_freq = sensfreq;
                        }
                        Some(PreparedFilter::Fir { h0, .. }) => {
                            *h0 = 1.0 / of_abs;
                        }
                        None => {}
                    }
                }
            }
        }
        s.gain = Some((gval, gfreq));
        calc_sensit *= gval;
    }

    if !any_stage_gain && let Some((sv, _)) = epoch.sensitivity {
        calc_sensit = sv;
    }

    let input_unit = epoch
        .stages
        .iter()
        .find(|s| !s.input_units.trim().is_empty())
        .map(|s| s.input_units.clone())
        .unwrap_or_default();

    Ok((stages, calc_sensit, input_unit))
}

/// Evaluates the complex instrument transfer function `H(f)` (`counts / SI output`)
/// at the given frequencies (Hz), matching ObsPy's `get_evalresp_response_for_frequencies`.
pub fn eval_response(
    epoch: &RespEpoch,
    freqs: &[f64],
    output: GroundMotion,
) -> Result<Vec<Complex64>> {
    let (stages, calc_sensit, input_unit) = prepare_epoch(epoch)?;
    let input = match unit_code(&input_unit) {
        UnitCode::Dis => GroundMotion::Displacement,
        UnitCode::Vel => GroundMotion::Velocity,
        UnitCode::Acc => GroundMotion::Acceleration,
        _ => {
            return Err(DspError::UnsupportedUnits(input_unit));
        }
    };

    let n = freqs.len();
    let mut out = vec![Complex64::new(1.0, 0.0); n];

    for s in &stages {
        match &s.filter {
            None => continue,
            Some(PreparedFilter::Paz {
                laplace_hz,
                a0,
                zeros,
                poles,
                ..
            }) => {
                for (o, &f) in out.iter_mut().zip(freqs) {
                    *o *= analog_trans(*laplace_hz, *a0, zeros, poles, f);
                }
            }
            Some(PreparedFilter::Fir { coeffs, .. }) if coeffs.is_empty() => continue,
            Some(PreparedFilter::Fir {
                symmetry,
                coeffs,
                h0,
                boxcar,
            }) => {
                let correct = *symmetry == FirSymmetry::Asym && s.correction_applied != 0.0;
                let mut block = [Complex64::new(0.0, 0.0); FIR_BLOCK];
                for (fc, oc) in freqs.chunks(FIR_BLOCK).zip(out.chunks_mut(FIR_BLOCK)) {
                    let hs = &mut block[..fc.len()];
                    fir_trans_block(*symmetry, coeffs, *h0, *boxcar, fc, s.sample_interval, hs);
                    for ((o, &f), h) in oc.iter_mut().zip(fc).zip(hs.iter_mut()) {
                        if correct {
                            let phase = 2.0 * PI * f * s.correction_applied;
                            *h *= Complex64::new(phase.cos(), phase.sin());
                        }
                        *o *= *h;
                    }
                }
            }
        }
    }

    let scale = calc_sensit * ResponseUnits::from_seed(&input_unit).1;
    let to_vel: i8 = match input {
        GroundMotion::Displacement => -1,
        GroundMotion::Velocity => 0,
        GroundMotion::Acceleration => 1,
    };
    let from_vel: i8 = match output {
        GroundMotion::Displacement => 1,
        GroundMotion::Velocity => 0,
        GroundMotion::Acceleration => -1,
    };

    for (i, &f) in freqs.iter().enumerate() {
        out[i] *= scale;
        if input == output {
            continue;
        }
        let w = 2.0 * PI * f;
        for dir in [to_vel, from_vel] {
            match dir {
                1 => out[i] *= Complex64::new(0.0, w),
                -1 => {
                    if w == 0.0 {
                        out[i] = Complex64::new(0.0, 0.0);
                    } else {
                        out[i] *= Complex64::new(0.0, -1.0 / w);
                    }
                }
                _ => {}
            }
        }
    }

    Ok(out)
}

/// Adjusts `[f1, f2, f3, f4]` safely below the Nyquist frequency for arbitrary sample rates.
pub fn clamp_pre_filt(pre_filt: [f64; 4], sample_rate: f64) -> [f64; 4] {
    let nyq = 0.5 * sample_rate;
    let f4 = pre_filt[3].min(0.95 * nyq).max(0.1);
    let f3 = pre_filt[2].min(0.85 * nyq).min(f4 * 0.92).max(0.05);
    let f2 = pre_filt[1].min(f3 * 0.5).max(0.002);
    let f1 = pre_filt[0].min(f2 * 0.5).max(0.001);
    [f1, f2, f3, f4]
}

/// Removes a full multi-stage instrument response from a continuous raw count
/// trace, returning physical ground motion in SI units (`m/s²`, `m/s`, or `m`).
///
/// Follows ObsPy `Trace.remove_response` + `calibrate.py`:
/// `demean` → `detrend_linear` → SAC cosine taper (capped at 30 s/end) →
/// zero-padded `rfft` (`npts2nfft`) → `cos_band(pre_filt)` →
/// `invert_spectrum_water_level(water_level_db)` → `irfft`.
pub fn remove_response_epoch(
    samples: &[f64],
    sample_rate: f64,
    epoch: &RespEpoch,
    output: GroundMotion,
    pre_filt: [f64; 4],
    water_level_db: f64,
) -> Result<Vec<f64>> {
    if !sample_rate.is_finite() || sample_rate <= 0.0 {
        return Err(DspError::InvalidParameter {
            name: "sample_rate",
            reason: format!("must be finite and > 0, got {sample_rate}"),
        });
    }
    let npts = samples.len();
    if npts < 8 {
        return Err(DspError::TooShort {
            needed: 8,
            got: npts,
        });
    }
    if samples.iter().any(|v| !v.is_finite()) {
        return Err(DspError::InvalidParameter {
            name: "samples",
            reason: "contains non-finite sample".into(),
        });
    }

    let mut data = samples.to_vec();
    demean(&mut data);
    detrend_linear(&mut data);
    demean(&mut data);

    let dur = npts as f64 / sample_rate;
    let taper_frac = DEFAULT_TAPER_FRACTION.min((2.0 * DEFAULT_TAPER_MAX_S) / dur.max(1e-6));
    if taper_frac > 0.0 {
        taper(&mut data, taper_frac, TaperKind::Cosine);
    }

    let nfft = npts2nfft(npts);
    let mut spec = rfft(&data, nfft);

    let n_freq = spec.len();
    let nyq = 0.5 * sample_rate;
    let step = nyq / (n_freq.saturating_sub(1).max(1)) as f64;
    let mut freqs = Vec::with_capacity(n_freq);
    for k in 0..n_freq {
        freqs.push(if k + 1 == n_freq {
            nyq
        } else {
            k as f64 * step
        });
    }

    let eff_pre = clamp_pre_filt(pre_filt, sample_rate);
    let mut resp = eval_response(epoch, &freqs, output)?;
    invert_spectrum_water_level(&mut resp, water_level_db);

    for k in 0..n_freq {
        let w = cos_band(freqs[k], eff_pre);
        spec[k] = spec[k] * w * resp[k];
    }
    if let Some(last) = spec.last_mut() {
        *last = Complex64::new(last.norm(), 0.0);
    }
    if let Some(first) = spec.first_mut() {
        first.im = 0.0;
    }

    let mut out = irfft(&spec, nfft);
    out.truncate(npts);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An epoch made of poles and zeros evaluates to what they do, whether
    /// they are in rad/s or in Hz.
    #[test]
    fn an_epoch_of_poles_and_zeros_keeps_their_unit() {
        for hertz in [false, true] {
            let mut paz = Paz {
                zeros: vec![Complex64::new(0.0, 0.0); 2],
                poles: vec![Complex64::new(-0.7, 0.7), Complex64::new(-0.7, -0.7)],
                normalization: 1.0,
                normalization_freq: 5.0,
                sensitivity: 850.0,
                sensitivity_freq: 5.0,
                input_units: ResponseUnits::Velocity,
                hertz,
            };
            paz.normalization = paz.computed_normalization();
            let nslc = Nslc::new("XX", "HZ", "", "EHZ");
            let epoch = RespEpoch::from_paz(&nslc, &paz, "x.xml");
            let freqs = [0.1, 0.2, 1.0, 5.0, 20.0];
            let got = eval_response(&epoch, &freqs, GroundMotion::Velocity).unwrap();
            for (f, h) in freqs.into_iter().zip(got) {
                let want = paz.response(f);
                assert!(
                    (h - want).norm() < 1e-9 * want.norm(),
                    "hertz {hertz}, {f} Hz: {h} is not {want}"
                );
            }
        }
    }

    #[test]
    fn flat_acc_response_recovers_exact_amplitude() {
        // Matches SeisComP3 LSM6DSR accelerometer: gain = 1670.703 counts / (m/s^2).
        let gain = 1670.7030433430377;
        let epoch = RespEpoch {
            net: "CN".into(),
            sta: "NMODS".into(),
            loc: "00".into(),
            cha: "ENZ".into(),
            start: 0.0,
            end: None,
            stages: vec![RespStage {
                sequence: 1,
                input_units: "M/S**2".into(),
                output_units: "COUNTS".into(),
                filter: Some(RespFilter::Paz(RespPaz {
                    laplace_hz: false,
                    a0: 1.0,
                    a0_freq: 1.0,
                    zeros: Vec::new(),
                    poles: Vec::new(),
                })),
                decimation: None,
                gain: Some((gain, 1.0)),
            }],
            sensitivity: Some((gain, 1.0)),
            source_file: "test.xml".into(),
            format: "SeisComP XML".into(),
        };
        let fs = 250.0;
        let n = 250 * 20;
        let amp_mps2 = 0.5;
        let counts: Vec<f64> = (0..n)
            .map(|i| amp_mps2 * gain * (2.0 * PI * 2.0 * i as f64 / fs).sin())
            .collect();
        let acc = remove_response_epoch(
            &counts,
            fs,
            &epoch,
            GroundMotion::Acceleration,
            DEFAULT_PRE_FILT,
            DEFAULT_WATER_LEVEL_DB,
        )
        .expect("deconv succeeds");
        let mid_peak = acc[n / 4..3 * n / 4]
            .iter()
            .fold(0.0_f64, |m, &v| m.max(v.abs()));
        assert!(
            (mid_peak - amp_mps2).abs() < 0.01,
            "expected ~{amp_mps2} m/s^2, got {mid_peak}"
        );
    }

    #[test]
    fn velocity_sensor_deconvolves_to_ground_acceleration() {
        // LGT-4.5C velocity sensor (from seiscomp_xml.xml)
        let epoch = RespEpoch {
            net: "CN".into(),
            sta: "NMODS".into(),
            loc: "00".into(),
            cha: "EHZ".into(),
            start: 0.0,
            end: None,
            stages: vec![
                RespStage {
                    sequence: 1,
                    input_units: "M/S".into(),
                    output_units: "V".into(),
                    filter: Some(RespFilter::Paz(RespPaz {
                        laplace_hz: false,
                        a0: 171.99852139050935,
                        a0_freq: 4.5,
                        zeros: vec![Complex64::new(0.0, 0.0); 2],
                        poles: vec![
                            Complex64::new(-2.2211060060879837, 2.221776881419294),
                            Complex64::new(-2.2211060060879837, -2.221776881419294),
                            Complex64::new(-169.64600329384882, 0.0),
                        ],
                    })),
                    decimation: None,
                    gain: Some((100.0, 4.5)),
                },
                RespStage {
                    sequence: 2,
                    input_units: "V".into(),
                    output_units: "COUNTS".into(),
                    filter: None,
                    decimation: None,
                    gain: Some((858_993_458.8, 4.5)),
                },
            ],
            sensitivity: Some((85_899_345_880.0, 4.5)),
            source_file: "seiscomp_xml.xml".into(),
            format: "SeisComP XML".into(),
        };
        let freqs = [4.5];
        let h_vel = eval_response(&epoch, &freqs, GroundMotion::Velocity).unwrap();
        let h_acc = eval_response(&epoch, &freqs, GroundMotion::Acceleration).unwrap();
        // At f = 4.5 Hz, |H_vel| ≈ overall sensitivity 8.5899e10; |H_acc| = |H_vel| / (2πf).
        let sens = 85_899_345_880.0;
        assert!((h_vel[0].norm() / sens - 1.0).abs() < 0.01);
        let expected_ratio = 1.0 / (2.0 * PI * 4.5);
        assert!(((h_acc[0].norm() / h_vel[0].norm()) - expected_ratio).abs() < 1e-4);
    }

    /// `eval_response` as it was before the FIR loops were swapped (one
    /// `fir_trans` call per frequency and stage), kept verbatim so the
    /// bitwise tests below pin the rewrite to it.
    mod reference {
        use super::super::*;

        fn filter_trans(stage: &PreparedStage, freq: f64) -> Complex64 {
            match &stage.filter {
                None => Complex64::new(1.0, 0.0),
                Some(PreparedFilter::Paz {
                    laplace_hz,
                    a0,
                    zeros,
                    poles,
                    ..
                }) => analog_trans(*laplace_hz, *a0, zeros, poles, freq),
                Some(PreparedFilter::Fir {
                    symmetry,
                    coeffs,
                    h0,
                    boxcar,
                }) => fir_trans(
                    *symmetry,
                    coeffs,
                    *h0,
                    *boxcar,
                    2.0 * PI * freq,
                    stage.sample_interval,
                ),
            }
        }

        pub fn eval_response(
            epoch: &RespEpoch,
            freqs: &[f64],
            output: GroundMotion,
        ) -> Result<Vec<Complex64>> {
            let (stages, calc_sensit, input_unit) = prepare_epoch(epoch)?;
            let input = match unit_code(&input_unit) {
                UnitCode::Dis => GroundMotion::Displacement,
                UnitCode::Vel => GroundMotion::Velocity,
                UnitCode::Acc => GroundMotion::Acceleration,
                _ => {
                    return Err(DspError::UnsupportedUnits(input_unit));
                }
            };

            let n = freqs.len();
            let mut out = vec![Complex64::new(1.0, 0.0); n];

            for s in &stages {
                match &s.filter {
                    None => continue,
                    Some(PreparedFilter::Fir { coeffs, .. }) if coeffs.is_empty() => continue,
                    Some(PreparedFilter::Fir {
                        symmetry: FirSymmetry::Asym,
                        ..
                    }) => {
                        for (i, &f) in freqs.iter().enumerate() {
                            let mut h = filter_trans(s, f);
                            if s.correction_applied != 0.0 {
                                let phase = 2.0 * PI * f * s.correction_applied;
                                h *= Complex64::new(phase.cos(), phase.sin());
                            }
                            out[i] *= h;
                        }
                    }
                    _ => {
                        for (i, &f) in freqs.iter().enumerate() {
                            out[i] *= filter_trans(s, f);
                        }
                    }
                }
            }

            let scale = calc_sensit * ResponseUnits::from_seed(&input_unit).1;
            let to_vel: i8 = match input {
                GroundMotion::Displacement => -1,
                GroundMotion::Velocity => 0,
                GroundMotion::Acceleration => 1,
            };
            let from_vel: i8 = match output {
                GroundMotion::Displacement => 1,
                GroundMotion::Velocity => 0,
                GroundMotion::Acceleration => -1,
            };

            for (i, &f) in freqs.iter().enumerate() {
                out[i] *= scale;
                if input == output {
                    continue;
                }
                let w = 2.0 * PI * f;
                for dir in [to_vel, from_vel] {
                    match dir {
                        1 => out[i] *= Complex64::new(0.0, w),
                        -1 => {
                            if w == 0.0 {
                                out[i] = Complex64::new(0.0, 0.0);
                            } else {
                                out[i] *= Complex64::new(0.0, -1.0 / w);
                            }
                        }
                        _ => {}
                    }
                }
            }

            Ok(out)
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

    /// A Hamming-windowed sinc low-pass of `n` taps, mirrored so that it is
    /// exactly symmetric.
    fn sinc_taps(n: usize, cut: f64) -> Vec<f64> {
        let m = (n - 1) as f64 / 2.0;
        let mut h: Vec<f64> = (0..n)
            .map(|i| {
                let t = i as f64 - m;
                let s = if t == 0.0 {
                    2.0 * cut
                } else {
                    (2.0 * PI * cut * t).sin() / (PI * t)
                };
                s * (0.54 - 0.46 * (2.0 * PI * i as f64 / (n - 1) as f64).cos())
            })
            .collect();
        for i in 0..n / 2 {
            h[n - 1 - i] = h[i];
        }
        h
    }

    fn stage(
        sequence: u32,
        units: (&str, &str),
        filter: Option<RespFilter>,
        rate_and_correction: Option<(f64, f64)>,
        gain: Option<(f64, f64)>,
    ) -> RespStage {
        RespStage {
            sequence,
            input_units: units.0.into(),
            output_units: units.1.into(),
            filter,
            decimation: rate_and_correction.map(|(rate, corr)| RespDecimation {
                input_sample_rate: rate,
                factor: 2,
                offset: 0,
                estimated_delay: corr,
                correction_applied: corr,
            }),
            gain,
        }
    }

    fn fir(symmetry: FirSymmetry, coeffs: Vec<f64>) -> Option<RespFilter> {
        Some(RespFilter::Fir(RespFir { symmetry, coeffs }))
    }

    fn epoch(input: &str, stages: Vec<RespStage>, sensitivity: Option<(f64, f64)>) -> RespEpoch {
        RespEpoch {
            net: "XX".into(),
            sta: "TEST".into(),
            loc: "".into(),
            cha: "HHZ".into(),
            start: 0.0,
            end: None,
            stages: {
                let mut s = stages;
                s[0].input_units = input.into();
                s
            },
            sensitivity,
            source_file: "test".into(),
            format: "test".into(),
        }
    }

    /// Multi-stage epochs covering every FIR path: coefficients given as
    /// `Asym` and found symmetric (odd → `Sym1`, even → `Sym2`), truly
    /// asymmetric (normalised and not), declared `Sym1`/`Sym2` with 1–2
    /// stored taps, a single tap, all-equal taps, a `NaN` tap, an empty FIR,
    /// FIR stages without a decimation rate, delay corrections, and gain
    /// frequencies off the sensitivity frequency (so both PAZ and FIR
    /// normalisation run).
    fn epochs() -> Vec<RespEpoch> {
        let paz_rad = Some(RespFilter::Paz(RespPaz {
            laplace_hz: false,
            a0: 6.0077e7,
            a0_freq: 1.0,
            zeros: vec![Complex64::new(0.0, 0.0); 2],
            poles: vec![
                Complex64::new(-0.037004, 0.037016),
                Complex64::new(-0.037004, -0.037016),
                Complex64::new(-251.33, 0.0),
                Complex64::new(-131.04, -467.29),
                Complex64::new(-131.04, 467.29),
            ],
        }));
        let paz_hz = Some(RespFilter::Paz(RespPaz {
            laplace_hz: true,
            a0: 1.0,
            a0_freq: 5.0,
            zeros: vec![],
            poles: vec![Complex64::new(-30.0, 0.0), Complex64::new(-20.0, 15.0)],
        }));
        let asym: Vec<f64> = noise(57, 3)
            .iter()
            .enumerate()
            .map(|(i, v)| v * (-(i as f64) / 9.0).exp())
            .collect();
        let asym_unit: Vec<f64> = {
            let s: f64 = asym.iter().sum();
            asym.iter().map(|v| v / s).collect()
        };
        let mut nan_taps = sinc_taps(16, 0.2);
        nan_taps[3] = f64::NAN;
        vec![
            epoch(
                "M/S",
                vec![
                    stage(1, ("", "V"), paz_rad.clone(), None, Some((1500.0, 0.5))),
                    stage(2, ("V", "COUNTS"), None, None, Some((419_430.0, 0.0))),
                    stage(
                        3,
                        ("COUNTS", "COUNTS"),
                        fir(FirSymmetry::Asym, sinc_taps(129, 0.2)),
                        Some((2000.0, 0.0)),
                        Some((1.0, 0.0)),
                    ),
                    stage(
                        4,
                        ("COUNTS", "COUNTS"),
                        fir(FirSymmetry::Asym, sinc_taps(98, 0.21)),
                        Some((1000.0, 0.0)),
                        Some((1.0, 1.0)),
                    ),
                    stage(
                        5,
                        ("COUNTS", "COUNTS"),
                        fir(FirSymmetry::Asym, asym.clone()),
                        Some((500.0, 0.0123)),
                        Some((1.0, 0.5)),
                    ),
                    stage(
                        6,
                        ("COUNTS", "COUNTS"),
                        fir(FirSymmetry::Asym, vec![1.0]),
                        Some((200.0, 0.0)),
                        Some((1.0, 1.0)),
                    ),
                    stage(
                        7,
                        ("COUNTS", "COUNTS"),
                        fir(FirSymmetry::Asym, asym_unit.clone()),
                        Some((200.0, -0.004)),
                        None,
                    ),
                    stage(
                        8,
                        ("COUNTS", "COUNTS"),
                        fir(FirSymmetry::Asym, vec![0.25; 4]),
                        Some((100.0, 0.0)),
                        Some((1.0, 1.0)),
                    ),
                ],
                Some((6.3e8, 1.0)),
            ),
            epoch(
                "CM/S**2",
                vec![
                    stage(1, ("", "V"), paz_hz, None, Some((2.5, 2.0))),
                    stage(
                        2,
                        ("V", "COUNTS"),
                        fir(FirSymmetry::Sym1, sinc_taps(31, 0.1)[..16].to_vec()),
                        Some((400.0, 0.002)),
                        Some((1.0e6, 2.0)),
                    ),
                    stage(
                        3,
                        ("COUNTS", "COUNTS"),
                        fir(FirSymmetry::Sym2, sinc_taps(40, 0.15)[..20].to_vec()),
                        None,
                        Some((1.0, 3.0)),
                    ),
                    stage(
                        4,
                        ("COUNTS", "COUNTS"),
                        fir(FirSymmetry::Sym1, vec![0.7]),
                        Some((200.0, 0.0)),
                        None,
                    ),
                    stage(
                        5,
                        ("COUNTS", "COUNTS"),
                        fir(FirSymmetry::Sym1, vec![0.2, 0.6]),
                        Some((200.0, 0.0)),
                        Some((1.0, 4.0)),
                    ),
                    stage(
                        6,
                        ("COUNTS", "COUNTS"),
                        fir(FirSymmetry::Sym2, vec![0.5]),
                        Some((100.0, 0.0)),
                        Some((1.0, 1.0)),
                    ),
                    stage(
                        7,
                        ("COUNTS", "COUNTS"),
                        fir(FirSymmetry::Sym2, vec![0.3; 6]),
                        Some((100.0, 0.0)),
                        Some((1.0, 0.25)),
                    ),
                    stage(8, ("COUNTS", "COUNTS"), None, None, Some((1.0, 1.0))),
                ],
                None,
            ),
            epoch(
                "M",
                vec![
                    stage(1, ("", "V"), paz_rad, None, Some((800.0, 1.0))),
                    stage(
                        2,
                        ("V", "COUNTS"),
                        fir(FirSymmetry::Asym, nan_taps),
                        Some((200.0, 0.01)),
                        Some((1.0, 1.0)),
                    ),
                    stage(
                        3,
                        ("COUNTS", "COUNTS"),
                        fir(FirSymmetry::Asym, vec![]),
                        Some((200.0, 0.0)),
                        None,
                    ),
                    stage(
                        4,
                        ("COUNTS", "COUNTS"),
                        fir(FirSymmetry::Asym, asym),
                        None,
                        Some((1.0, 1.0)),
                    ),
                    stage(
                        5,
                        ("COUNTS", "COUNTS"),
                        fir(FirSymmetry::Asym, asym_unit),
                        Some((100.0, 0.0)),
                        Some((1.0, 1.0)),
                    ),
                ],
                Some((1.0e9, 1.0)),
            ),
        ]
    }

    /// Frequency sets: the `remove_response_epoch` grid (0 to Nyquist) at
    /// lengths around the evaluation block size, and odd values (negative,
    /// huge, `NaN`, infinite).
    fn frequency_sets() -> Vec<Vec<f64>> {
        let mut out: Vec<Vec<f64>> = [0usize, 1, 2, 63, 64, 65, 129, 501]
            .into_iter()
            .map(|nb| {
                let nyq = 50.0;
                let step = nyq / (nb.saturating_sub(1).max(1)) as f64;
                (0..nb)
                    .map(|k| if k + 1 == nb { nyq } else { k as f64 * step })
                    .collect()
            })
            .collect();
        out.push(vec![
            -3.0,
            1e-9,
            0.5,
            1e6,
            f64::NAN,
            f64::INFINITY,
            0.0,
            f64::MIN_POSITIVE,
        ]);
        out
    }

    #[test]
    fn test_epochs_reach_every_fir_path() {
        let mut seen = std::collections::BTreeSet::new();
        for ep in epochs() {
            let (stages, _, _) = prepare_epoch(&ep).unwrap();
            for (s, source) in stages.iter().zip(&ep.stages) {
                if let (
                    Some(PreparedFilter::Fir { symmetry, .. }),
                    Some(RespFilter::Fir(RespFir {
                        symmetry: FirSymmetry::Asym,
                        ..
                    })),
                ) = (&s.filter, &source.filter)
                {
                    seen.insert(format!("Asym found {symmetry:?}"));
                }
                if let Some(PreparedFilter::Fir {
                    symmetry,
                    coeffs,
                    h0,
                    ..
                }) = &s.filter
                {
                    let taps = coeffs.len().min(2);
                    seen.insert(format!("{symmetry:?} taps>={taps}"));
                    if *h0 != 1.0 {
                        seen.insert(format!("{symmetry:?} normalised"));
                    }
                    if s.sample_interval == 0.0 {
                        seen.insert("no rate".into());
                    }
                    if *symmetry == FirSymmetry::Asym && s.correction_applied != 0.0 {
                        seen.insert("delay correction".into());
                    }
                }
            }
        }
        for path in [
            "Asym taps>=0",
            "Asym taps>=2",
            "Asym normalised",
            "Sym1 taps>=1",
            "Sym1 taps>=2",
            "Sym1 normalised",
            "Sym2 taps>=1",
            "Sym2 taps>=2",
            "Sym2 normalised",
            "Asym found Sym1",
            "Asym found Sym2",
            "no rate",
            "delay correction",
        ] {
            assert!(seen.contains(path), "{path} not covered: {seen:?}");
        }
    }

    #[test]
    fn eval_response_is_bitwise_the_per_frequency_reference() {
        for (e, ep) in epochs().iter().enumerate() {
            for (k, freqs) in frequency_sets().iter().enumerate() {
                for output in [
                    GroundMotion::Displacement,
                    GroundMotion::Velocity,
                    GroundMotion::Acceleration,
                ] {
                    let a = eval_response(ep, freqs, output).unwrap();
                    let b = reference::eval_response(ep, freqs, output).unwrap();
                    assert_eq!(a.len(), b.len());
                    for (i, (x, y)) in a.iter().zip(&b).enumerate() {
                        assert!(
                            x.re.to_bits() == y.re.to_bits() && x.im.to_bits() == y.im.to_bits(),
                            "epoch {e}, freq set {k}, {output:?}, bin {i}: {x} vs {y}"
                        );
                    }
                }
            }
        }
    }
}
