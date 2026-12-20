//! **Mwpd**, the duration–amplitude moment magnitude of Lomax & Michelini
//! (2009a, GJI 176, 200–214), measured the way INGV's Early-est measures
//! it: Mwp's moment ([`crate::mwp`]) from the integral of the absolute P
//! displacement over the rupture's duration T0 instead of the peak of its
//! integral, so that it keeps growing with the rupture where Mwp saturates.
//!
//! **Source duration T0** (each station; Early-est's `calculate_duration`,
//! after Lomax & Michelini 2009a, Appendix B):
//!
//! | step | value | source |
//! |---|---|---|
//! | high-frequency record | the counts through a causal 4th-order Butterworth band-pass, 1–5 Hz ([`T0_BAND_HZ`], [`T0_FILTER_ORDER`]) | Early-est `filter_bp_bu_co_1_5_n_4` (`STREAM_HF_BPFILTER "1-5"`); the paper used a Gaussian filter about 1 Hz |
//! | envelope | the squared record, averaged over the preceding 2 × [`T0_SMOOTHING_HALF_WIDTH_S`] (a causal boxcar of 2·(1 + 5 s/dt) + 1 samples) | Early-est `SMOOTHING_WINDOW_HALF_WIDTH_T50` = 5 s, `applyBoxcarSmoothing(…, 1)`; the paper: a 10 s triangle |
//! | levels | the times after P at which the envelope last fell to 90, 80, 50 and 20 % of its peak ([`T0_LEVELS`]); a rise back above a level forgets it and the ones below | Lomax & Michelini (2009a) App. B step 4; Early-est |
//! | T0 | `(1 − w) T90 + w T20`, `w = [(T80 + T50)/2 − 20 s] / 40 s` within 0–1, at least [`T0_MIN_S`] | Lomax & Michelini (2009a) eq. B1; Early-est `MINIMUN_DURATION` |
//! | end of the search | after [`T0_MIN_SEARCH_S`] once the envelope is below [`T0_END_SNR`] × its value at P or [`T0_END_PEAK_RATIO`] × its peak, or below 20 % and more than twice T0 (and 10 s) after P; at most [`T0_MAX_S`] | Early-est `MIN_MWPD_DUR`, `SIGNAL_TO_NOISE_RATIO_T0_END`, `SIGNAL_TO_PEAK_RATIO_T0_END`, `MAX_MWPD_DUR` |
//! | HF signal-to-noise | the rms over [`T0_A_REF_S`] after P over the rms of the 10 s before, at least [`T0_HF_MIN_SNR`] ([`p_onset_snr`]; every body-wave scale's P-visibility check, [`crate::teleseismic`]) | Early-est `TIME_DELAY_A_REF`, `SIGNAL_TO_NOISE_RATIO_HF_MIN` (its noise is the pick's) |
//! | the station's T0 | T0 less the smoothing width when short: `T0 − 10 s · (1 − min(1, max(0, (T0 − 10 s)/20 s)))` | Early-est `calculate_duration_plot` |
//! | the event's T0 | the median of the stations' T0 (Early-est: a weighted median after trimming; the paper a 20 % trimmed geometric mean) | Early-est `t0LevelStatistics` |
//! | near S | within [`T0_S_MAX_DEG`], a T0 reaching past S by more than [`T0_S_FRACTION`] of S − P loses S − P | Early-est `USE_CLOSE_S_FOR_DURATION`, `SP_FRACTION_CUTOFF` |
//!
//! **The station's Mwpd** (Early-est `calculate_Raw_Mwpd_Mag`): the velocity
//! of [`crate::mwp`] (response removed, the causal 0.005 Hz high-pass) is
//! integrated to displacement u from zero [`crate::mwp::MWP_LEAD_S`] before
//! P, and u's positive and negative parts are integrated separately, from
//! then to P + the station's T0 (with the S correction, not less the
//! smoothing), never past S nor [`T0_MAX_S`]; the larger of the two areas,
//! in place of Mwp's peak, gives the moment through Mwp's constant
//! (Early-est `MWPD_CONST = MWP_CONST`, "since not using geometrical
//! spreading function, better to use Tsuboi constant") and Mwp's distance
//! correction for a focus at most 100 km deep. The paper cut the record
//! 10 s before S and scaled the moment by T0/(S − P) beyond; Early-est stops
//! at S. The peak of |∫u dt| over the same stretch must reach `min_snr` (3)
//! times the noise's, as Mwp's: the noise window ends 5 s before P and
//! runs back 55 s, or as long as the integration when that is longer.
//!
//! **Corrections** (Early-est `calculate_corrected_Mwpd_Mag`), on each
//! station value before the median:
//!
//! - depth: + the PREM step for the focus ([`depth_correction`], Early-est
//!   `depth_corr_mwpd_prem`, `log10` of Vp^(5/2)·ρ^(1/2) at depth over its
//!   value above 71 km, divided by 1.5): 0 to 170 km, −0.01 from 171 km,
//!   then 0.05, 0.06, 0.07, 0.12, 0.15, 0.18, and 0.22 from 600 km;
//! - size: + w · [`MWPD_POWER`] · (Mwpd − [`MWPD_CUTOFF_MAG`]), w rising
//!   from 0 to 1 as the event's T0 goes from 90 to 110 s
//!   ([`MWPD_T0_RAMP_S`]): Lomax & Michelini (2009a) eq. 5a,
//!   `M0 = M̂0 (M̂0 / M0cut)^0.45` with `M0cut ≈ 7.5·10¹⁹ N·m` (Mw 7.2) for
//!   the large interplate and tsunami earthquakes, which Early-est tells by
//!   their duration (`MWPD_MOMENT_CORR_DUR_CUTOFF_LOW/HIGH`).
//!
//! **Stations**: broadband verticals sampled at [`T0_MIN_RATE_HZ`] or more
//! (the 1–5 Hz envelope), 5°–90° away (Early-est
//! `MIN/MAX_EPICENTRAL_DISTANCE_MWPD`), every depth; the network value is
//! the median of at least 4 (as Mwp). The event T0 needs as many.
//!
//! **When Early-est reports it**: Mwpd only counts once both it and Mwp
//! reach 7.0 (`MWPD_MIN_VALUE_USE`, `MIN_MWP_FOR_VALID_MWPD` = 6.95), and is
//! then preferred to Mwp above a configured minimum — 7.2 in Bernardi et
//! al. (2015), with mb below 5.8 and Mwp between. QuakeNeko measures it for
//! every event and lists it; it heads the event instead of Mwp when both
//! reach 7.2 and there is no ML or local Mw ([`qn_core::headline_magnitude`]).

use qn_core::{Epoch, Hypocenter, Trace};
use qn_dsp::{Band, butter, sosfilt_steady};

use crate::config::TeleConfig;
use crate::input::{Instrument3C, cut};
use crate::mwp::{
    MWP_HIGH_PASS_HZ, broadband_vertical, counts, equal_readings, ground_velocity, index,
    integral_peak, mwp_of, record,
};
use crate::network::median;
use crate::teleseismic::{SkipReason, TeleReading, TeleResult, TeleScale, TeleSite, windows};

/// The high-frequency band, Hz (Early-est `filter_bp_bu_co_1_5_n_4`).
pub const T0_BAND_HZ: (f64, f64) = (1.0, 5.0);
/// The band-pass's Butterworth order (Early-est: 4).
pub const T0_FILTER_ORDER: usize = 4;
/// The envelope averages the squared record over twice this, s (Early-est
/// `SMOOTHING_WINDOW_HALF_WIDTH_T50`).
pub const T0_SMOOTHING_HALF_WIDTH_S: f64 = 5.0;
/// The envelope levels, fractions of its peak (Lomax & Michelini 2009a).
pub const T0_LEVELS: [f64; 4] = [0.9, 0.8, 0.5, 0.2];
/// Eq. B1's weight: `w = [(T80 + T50)/2 − 20 s] / 40 s`.
pub const T0_WEIGHT_S: (f64, f64) = (20.0, 40.0);
/// The shortest T0, s (Early-est `MINIMUN_DURATION`).
pub const T0_MIN_S: f64 = 0.2;
/// The search for T0 may end from this long after P, s (Early-est
/// `MIN_MWPD_DUR`).
pub const T0_MIN_SEARCH_S: f64 = 20.0;
/// … and ends at the latest this long after P, s; the integration too
/// (Early-est `MAX_MWPD_DUR`).
pub const T0_MAX_S: f64 = 1200.0;
/// The search ends once the envelope is below this many times its value at
/// P … (Early-est `SIGNAL_TO_NOISE_RATIO_T0_END`).
pub const T0_END_SNR: f64 = 3.0;
/// … or this fraction of its peak (Early-est `SIGNAL_TO_PEAK_RATIO_T0_END`).
pub const T0_END_PEAK_RATIO: f64 = 0.025;
/// The high-frequency signal is the rms over this long after P, s
/// (Early-est `TIME_DELAY_A_REF`) …
pub const T0_A_REF_S: f64 = 25.0;
/// … and must reach this many times the rms before P (Early-est
/// `SIGNAL_TO_NOISE_RATIO_HF_MIN`).
pub const T0_HF_MIN_SNR: f64 = 3.0;
/// The S correction applies nearer than this, degrees (Early-est).
pub const T0_S_MAX_DEG: f64 = 30.0;
/// … to a T0 ending later than S + this fraction of S − P (Early-est
/// `SP_FRACTION_CUTOFF`).
pub const T0_S_FRACTION: f64 = 0.25;
/// The lowest sampling rate with the 1–5 Hz band below 0.8 Nyquist, Hz.
pub const T0_MIN_RATE_HZ: f64 = 12.5;
/// The size correction's pivot magnitude (Early-est
/// `MWPD_MOMENT_CORR_MAG_CUTOFF`; Lomax & Michelini 2009a: `M0cut ≈
/// 7.5·10¹⁹ N·m`).
pub const MWPD_CUTOFF_MAG: f64 = 7.2;
/// The size correction's power (Lomax & Michelini 2009a eq. 5a; Early-est
/// `MWPD_MOMENT_CORR_POW`).
pub const MWPD_POWER: f64 = 0.45;
/// The size correction ramps in as the event T0 goes over this range, s
/// (Early-est `MWPD_MOMENT_CORR_DUR_CUTOFF_LOW/HIGH`).
pub const MWPD_T0_RAMP_S: (f64, f64) = (90.0, 110.0);
/// Early-est's PREM depth correction: from each depth (km) down, this is
/// added (Early-est `depth_corr_mwpd_prem`).
pub const MWPD_DEPTH_CORRECTION: [(f64, f64); 11] = [
    (0.0, 0.0),
    (71.0, 0.0),
    (80.0, 0.0),
    (171.0, -0.01),
    (220.0, 0.05),
    (271.0, 0.06),
    (371.0, 0.07),
    (400.0, 0.12),
    (471.0, 0.15),
    (571.0, 0.18),
    (600.0, 0.22),
];

/// nm per metre.
const NM_PER_M: f64 = 1e9;

/// Eq. B1: T0 from the times (s after P) the envelope last fell to 90, 80,
/// 50 and 20 % of its peak; at least [`T0_MIN_S`].
pub fn duration_of_levels(t90: f64, t80: f64, t50: f64, t20: f64) -> f64 {
    let w = (((t80 + t50) / 2.0 - T0_WEIGHT_S.0) / T0_WEIGHT_S.1).clamp(0.0, 1.0);
    ((1.0 - w) * t90 + w * t20).max(T0_MIN_S)
}

/// The station's T0 from eq. B1's: less the smoothing width (10 s) up to
/// 10 s, less a share falling to nothing by 30 s; at least [`T0_MIN_S`].
pub fn station_t0(raw: f64) -> f64 {
    let width = 2.0 * T0_SMOOTHING_HALF_WIDTH_S;
    let f = ((raw - width) / (2.0 * width)).clamp(0.0, 1.0);
    (raw - width * (1.0 - f)).max(T0_MIN_S)
}

/// T0 (s after P at `tp`) with Early-est's S correction: within
/// [`T0_S_MAX_DEG`], when P + T0 passes S + [`T0_S_FRACTION`] (S − P), S − P
/// comes off.
pub fn s_corrected(raw: f64, tp: Epoch, ts: Option<Epoch>, delta_deg: f64) -> f64 {
    match ts {
        Some(ts) if delta_deg < T0_S_MAX_DEG && ts > tp => {
            let sp = ts - tp;
            if tp + raw > ts + T0_S_FRACTION * sp {
                raw - sp
            } else {
                raw
            }
        }
        _ => raw,
    }
}

/// Early-est's PREM depth correction for a focus `depth_km` deep: the step
/// of [`MWPD_DEPTH_CORRECTION`] at or above it (0 above the surface).
pub fn depth_correction(depth_km: f64) -> f64 {
    MWPD_DEPTH_CORRECTION
        .iter()
        .rev()
        .find(|(d, _)| *d <= depth_km)
        .map_or(0.0, |(_, c)| *c)
}

/// The corrected Mwpd of a station's `raw` value for an event T0 of
/// `event_t0` s (`None`: not determined, no size correction) and a focus
/// `depth_km` deep.
pub fn mwpd_corrected(raw: f64, event_t0: Option<f64>, depth_km: f64) -> f64 {
    let (lo, hi) = MWPD_T0_RAMP_S;
    let w = event_t0.map_or(0.0, |t| ((t - lo) / (hi - lo)).clamp(0.0, 1.0));
    raw + depth_correction(depth_km) + w * MWPD_POWER * (raw - MWPD_CUTOFF_MAG)
}

/// The areas of the positive and negative displacement, `∫u⁺dt` and
/// `∫|u⁻|dt`, of velocity `v` (sampled every `dt` s) integrated to
/// displacement from zero at its first sample (rectangle rule, as
/// Early-est).
pub fn displacement_areas(v: &[f64], dt: f64) -> (f64, f64) {
    let (mut u, mut pos, mut neg) = (0.0, 0.0, 0.0);
    for &x in v {
        u += x * dt;
        if u >= 0.0 {
            pos += u * dt;
        } else {
            neg -= u * dt;
        }
    }
    (pos, neg)
}

/// The band of the high-frequency record at sampling rate `fs`, Hz:
/// [`T0_BAND_HZ`], its top corner no higher than 0.4 `fs` (from
/// [`T0_MIN_RATE_HZ`] up, the whole band).
pub fn hf_band(fs: f64) -> (f64, f64) {
    (T0_BAND_HZ.0, T0_BAND_HZ.1.min(0.4 * fs))
}

/// Counts `x` (sampled at `fs`) through the causal [`hf_band`] band-pass,
/// from the steady state of the first sample.
fn band_passed(x: &[f64], fs: f64) -> Result<Vec<f64>, qn_dsp::DspError> {
    let (lo, hi) = hf_band(fs);
    let sos = butter(T0_FILTER_ORDER, Band::Bandpass(lo, hi), fs)?;
    let mut y = x.to_vec();
    sosfilt_steady(&sos, &mut y);
    Ok(y)
}

/// The width of the envelope's boxcar in samples at `fs`: 2·(1 + round(5 s
/// · fs)) + 1, Early-est's.
fn envelope_width(fs: f64) -> usize {
    2 * (1 + (T0_SMOOTHING_HALF_WIDTH_S * fs).round() as usize) + 1
}

/// The high-frequency envelope of counts `x` (sampled at `fs`): the causal
/// [`T0_BAND_HZ`] band-pass (from the steady state of the first sample),
/// squared, averaged over each sample and those of the preceding 10 s
/// (fewer at the start).
pub fn hf_envelope(x: &[f64], fs: f64) -> Result<Vec<f64>, qn_dsp::DspError> {
    Ok(causal_mean(&band_passed(x, fs)?, envelope_width(fs)))
}

/// The mean square of `y` over each sample and the `width − 1` before it
/// (fewer at the start).
fn causal_mean(y: &[f64], width: usize) -> Vec<f64> {
    let mut out = Vec::with_capacity(y.len());
    let mut sum = 0.0;
    for i in 0..y.len() {
        sum += y[i] * y[i];
        if i >= width {
            sum -= y[i - width] * y[i - width];
        }
        out.push(sum.max(0.0) / (i + 1).min(width) as f64);
    }
    out
}

/// A station's source duration from its high-frequency envelope.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SourceDuration {
    /// Eq. B1's T0, s after P, on the envelope (which the smoothing
    /// delays): where the integrations end (Early-est `duration_raw`).
    pub raw: f64,
    /// The station's T0, s: `raw` less the smoothing ([`station_t0`]); the
    /// event T0 is their median.
    pub t0: f64,
    /// The high-frequency signal-to-noise ratio (amplitudes).
    pub snr: f64,
}

/// Why a station has no T0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoDuration {
    /// The high-frequency signal-to-noise ratio is below
    /// [`T0_HF_MIN_SNR`] (the ratio).
    LowSnr(f64),
    /// The envelope never fell to 20 % of its peak in the record.
    NoEnd,
    /// The record ends before P + [`T0_A_REF_S`].
    Short,
}

/// T0 on envelope `env` (sampled at `fs`), P at sample `ip`: Early-est's
/// search (see the module doc). `None` when the envelope never falls to
/// 20 % of its peak.
pub fn duration_of_envelope(env: &[f64], fs: f64, ip: usize) -> Option<f64> {
    let noise = *env.get(ip)?;
    let last = env
        .len()
        .checked_sub(1)?
        .min(ip + (T0_MAX_S * fs).round() as usize);
    let samples = |s: f64| (0.5 + s * fs) as usize;
    let mut peak = f64::NEG_INFINITY;
    let mut at: [Option<usize>; 4] = [None; 4];
    let mut raw: Option<f64> = None;
    for (k, &a) in env[ip..=last].iter().enumerate() {
        if a > peak {
            peak = a;
            at = [None; 4];
        } else {
            for (j, level) in T0_LEVELS.iter().enumerate() {
                if at[j].is_none() {
                    if a <= level * peak {
                        at[j] = Some(k);
                        if j == 3 {
                            let t = |i: usize| at[i].map_or(0.0, |n| n as f64 / fs);
                            raw = Some(duration_of_levels(t(0), t(1), t(2), t(3)));
                        }
                    }
                } else if a > level * peak {
                    at[j..].fill(None);
                }
            }
            if k > samples(T0_MIN_SEARCH_S)
                && (a / noise < T0_END_SNR || a / peak < T0_END_PEAK_RATIO)
            {
                break;
            }
        }
        if let Some(r) = raw
            && at[3].is_some()
            && k > samples(2.0 * r)
            && k > samples(2.0 * T0_SMOOTHING_HALF_WIDTH_S)
        {
            break;
        }
    }
    raw
}

/// The lowest sampling rate the P onset check reads, Hz: the top of its
/// band ([`hf_band`]) is then 2 Hz, an octave above the bottom.
pub const ONSET_MIN_RATE_HZ: f64 = 5.0;

/// Why a record shows no P onset ([`p_onset_snr`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoOnset {
    /// The onset's signal-to-noise ratio is below [`T0_HF_MIN_SNR`] (the
    /// ratio).
    LowSnr(f64),
    /// The record holds no sample before P, or ends, breaks or clips before
    /// P + [`T0_A_REF_S`].
    Short,
    /// Sampled below [`ONSET_MIN_RATE_HZ`] (the rate, Hz).
    LowRate(f64),
}

/// The high-frequency record of a trace round P: the counts from a start
/// well before P as far as they run unbroken and below the clip level
/// (to the end asked for), through the causal [`hf_band`] band-pass; the
/// samples of P and of P + [`T0_A_REF_S`].
struct HfRecord {
    y: Vec<f64>,
    ip: usize,
    a_ref_end: usize,
}

/// [`HfRecord`] of `trace` from `from` to `to`, P at `tp`, clipping at
/// `clip` counts.
fn hf_record(
    trace: &Trace,
    from: Epoch,
    tp: Epoch,
    to: Epoch,
    clip: f64,
) -> Result<HfRecord, NoOnset> {
    let fs = trace.rate;
    if !(fs >= ONSET_MIN_RATE_HZ && fs.is_finite()) {
        return Err(NoOnset::LowRate(fs));
    }
    let seg = cut(trace, from, to);
    let x: Vec<f64> = seg
        .data
        .iter()
        .map(|v| f64::from(*v))
        .take_while(|v| v.is_finite() && v.abs() < clip)
        .collect();
    let ip = index(tp, seg.start, fs, x.len());
    let a_ref_end = index(tp + T0_A_REF_S, seg.start, fs, x.len());
    if ip == 0 || a_ref_end >= x.len() || a_ref_end <= ip {
        return Err(NoOnset::Short);
    }
    let y = band_passed(&x, fs).map_err(|_| NoOnset::Short)?;
    Ok(HfRecord { y, ip, a_ref_end })
}

/// The onset's signal-to-noise ratio of `rec` (amplitudes): the rms over
/// [`T0_A_REF_S`] after P over the root of `env_at_p`, the envelope at P
/// (the mean square of the 10 s before).
fn onset_ratio(rec: &HfRecord, env_at_p: f64) -> f64 {
    let after = &rec.y[rec.ip..rec.a_ref_end];
    let sig = after.iter().map(|v| v * v).sum::<f64>() / after.len() as f64;
    (sig / env_at_p).sqrt()
}

/// The short-period P onset of `trace` at `tp`, Mwpd's high-frequency
/// signal-to-noise check (see the module doc) and the P-visibility gate of
/// every body-wave teleseismic reading ([`crate::teleseismic`]): the counts
/// from `from` (well before P) through the causal 1–5 Hz band-pass
/// ([`hf_band`]; from the steady state of the first sample), the rms over
/// [`T0_A_REF_S`] after P over the rms of the 10 s before (the envelope at
/// P). The ratio when it reaches [`T0_HF_MIN_SNR`]; else why not.
pub fn p_onset_snr(trace: &Trace, from: Epoch, tp: Epoch, clip: f64) -> Result<f64, NoOnset> {
    let fs = trace.rate;
    let rec = hf_record(trace, from, tp, tp + T0_A_REF_S + 2.0 / fs, clip)?;
    let env = causal_mean(&rec.y[..=rec.ip], envelope_width(fs));
    let snr = onset_ratio(&rec, env[rec.ip]);
    if snr.is_nan() || snr < T0_HF_MIN_SNR {
        return Err(NoOnset::LowSnr(if snr.is_finite() { snr } else { 0.0 }));
    }
    Ok(snr)
}

/// [`p_onset_snr`] as a reading's skip reason: a P not seen is
/// [`SkipReason::LowSnr`] (its ratio); a record too short for the check
/// ends before `tp` + [`T0_A_REF_S`] ([`SkipReason::NoDataInWindow`]); a
/// rate too low for it is not a channel the check reads
/// ([`SkipReason::WrongBand`]).
pub(crate) fn visible_p(
    trace: &Trace,
    from: Epoch,
    tp: Epoch,
    clip: f64,
) -> Result<f64, SkipReason> {
    p_onset_snr(trace, from, tp, clip).map_err(|e| match e {
        NoOnset::LowSnr(r) => SkipReason::LowSnr(r),
        NoOnset::Short => SkipReason::NoDataInWindow {
            need: tp + T0_A_REF_S,
        },
        NoOnset::LowRate(fs) => SkipReason::WrongBand(format!(
            "{fs} Hz: the P onset check needs {ONSET_MIN_RATE_HZ} Hz"
        )),
    })
}

/// The source duration of `trace` for P at `tp`: its counts from `from`
/// (well before P) as far as they run unbroken and below `clip`, up to
/// P + [`T0_MAX_S`], once their P onset passes [`p_onset_snr`]'s check. The
/// rate must be at least [`T0_MIN_RATE_HZ`] (checked by the caller).
pub fn source_duration(
    trace: &Trace,
    from: Epoch,
    tp: Epoch,
    clip: f64,
) -> Result<SourceDuration, NoDuration> {
    let fs = trace.rate;
    let rec = hf_record(trace, from, tp, tp + T0_MAX_S + 1.0 / fs, clip)
        .map_err(|_| NoDuration::Short)?;
    let env = causal_mean(&rec.y, envelope_width(fs));
    let snr = onset_ratio(&rec, env[rec.ip]);
    if snr.is_nan() || snr < T0_HF_MIN_SNR {
        return Err(NoDuration::LowSnr(if snr.is_finite() { snr } else { 0.0 }));
    }
    let raw = duration_of_envelope(&env, fs, rec.ip).ok_or(NoDuration::NoEnd)?;
    Ok(SourceDuration {
        raw,
        t0: station_t0(raw),
        snr,
    })
}

/// One instrument's raw Mwpd at `site` ([`crate::teleseismic::measure_tele`]
/// for [`TeleScale::Mwpd`]), before the event's corrections
/// ([`correct`]). The reading's amplitude is the larger displacement area
/// in nm·s, its period the station's T0, its time the integration's end.
pub(crate) fn mwpd_one(
    site: &TeleSite<'_>,
    inst: &Instrument3C,
    hypo: &Hypocenter,
    cfg: &TeleConfig,
) -> Result<TeleReading, SkipReason> {
    let (trace, motion, response_fn) = broadband_vertical(inst)?;
    let fs = trace.rate;
    if fs < T0_MIN_RATE_HZ {
        return Err(SkipReason::WrongBand(format!(
            "{fs} Hz: the 1–5 Hz envelope needs {T0_MIN_RATE_HZ} Hz"
        )));
    }
    let (signal, noise) = windows(
        TeleScale::Mwpd,
        site.tp,
        site.ts,
        site.tpp,
        site.delta_km,
        hypo,
    )?;
    let tp = site.tp.ok_or(SkipReason::NoPTime)?;
    let from = noise.0 - cfg.taper_s;
    counts(trace, from, signal.1 + cfg.taper_s, cfg.clip_counts)?;
    let duration = source_duration(trace, from, tp, cfg.clip_counts).map_err(|e| match e {
        NoDuration::LowSnr(r) => SkipReason::LowSnr(r),
        NoDuration::NoEnd => SkipReason::Failed(
            "no source duration: the 1–5 Hz envelope never fell to 20 % of its peak".into(),
        ),
        NoDuration::Short => SkipReason::Failed("no source duration: record too short".into()),
    })?;
    let end = (tp + s_corrected(duration.raw, tp, site.ts, site.delta_deg)).min(signal.1);
    // The record from as far back as a noise window as long as the
    // integration's needs (where it holds one).
    let (start, x) = record(
        trace,
        (signal.0, end.max(signal.0)),
        noise,
        signal.1 + cfg.taper_s,
        cfg,
    )?;
    let dt = 1.0 / fs;
    let v = ground_velocity(
        &x,
        fs,
        &response_fn,
        motion,
        MWP_HIGH_PASS_HZ,
        cfg.taper_s,
        index(noise.1, start, fs, x.len()),
    );
    let at = |t: Epoch| index(t, start, fs, v.len());
    let (s0, s1) = (at(signal.0), at(end).max(at(signal.0) + 1).min(v.len()));
    let (pos, neg) = displacement_areas(&v[s0..s1], dt);
    let area = pos.max(neg);
    let (peak, noise) = equal_readings(
        &v,
        dt,
        (s0, s1),
        (at(noise.0), at(noise.1)),
        at(start + cfg.taper_s),
    )
    .map_or(
        (integral_peak(&v[s0..s1], dt).map_or(0.0, |p| p.value), 0.0),
        |(c, n)| (c.value, n.value),
    );
    let snr = if noise > 0.0 {
        peak / noise
    } else {
        f64::INFINITY
    };
    if area.is_nan() || area <= 0.0 || snr < cfg.min_snr {
        return Err(SkipReason::LowSnr(if snr.is_finite() { snr } else { 0.0 }));
    }
    let value = mwp_of(area, site.delta_deg, site.delta_km, hypo.depth_km);
    if !value.is_finite() {
        return Err(SkipReason::Failed("no moment".into()));
    }
    Ok(TeleReading {
        station: site.station.clone(),
        channel: trace.nslc.cha.clone(),
        delta_deg: site.delta_deg,
        delta_km: site.delta_km,
        amplitude: area * NM_PER_M,
        period: duration.t0,
        time: start + s1 as f64 * dt,
        snr,
        value,
        used: false,
    })
}

/// The event's corrections on `res`'s raw station values: the event T0, the
/// median of the station T0s once there are `min_stations` of them
/// ([`TeleResult::duration_s`]), and [`mwpd_corrected`] for a focus
/// `depth_km` deep.
pub(crate) fn correct(res: &mut TeleResult, depth_km: f64) {
    let t0s: Vec<f64> = res
        .stations
        .iter()
        .map(|r| r.period)
        .filter(|t| t.is_finite())
        .collect();
    let event_t0 =
        (!t0s.is_empty() && t0s.len() >= res.config.min_stations.max(1)).then(|| median(&t0s));
    res.duration_s = event_t0.unwrap_or(f64::NAN);
    for r in &mut res.stations {
        r.value = mwpd_corrected(r.value, event_t0, depth_km);
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{PI, SQRT_2};

    use super::*;
    use crate::config::MagnitudeConfig;
    use crate::mwp::tests::{T0, bb_paz, far_field, hypo, record, site, vertical};
    use crate::mwp::{distance_correction, moment_of_mw};
    use crate::teleseismic::{TeleSkip, measure_tele, required_span};
    use qn_core::{MagType, Nslc, StationId, geo};

    fn cfg() -> TeleConfig {
        TeleConfig::standard(TeleScale::Mwpd)
    }

    /// Eq. B1: T90 while (T80 + T50)/2 is at most 20 s, T20 from 60 s, the
    /// weighted mean between; never below 0.2 s.
    #[test]
    fn eq_b1() {
        assert_eq!(duration_of_levels(12.0, 15.0, 20.0, 30.0), 12.0);
        assert_eq!(duration_of_levels(50.0, 60.0, 80.0, 120.0), 120.0);
        // (35 + 45)/2 = 40 s: w = 0.5.
        assert_eq!(duration_of_levels(30.0, 35.0, 45.0, 70.0), 50.0);
        assert_eq!(duration_of_levels(0.0, 0.0, 0.0, 0.0), T0_MIN_S);
    }

    /// The smoothing comes off a short T0 (all 10 s up to 10 s, half at
    /// 20 s, none from 30 s); the S correction within 30°.
    #[test]
    fn station_t0_and_the_s_correction() {
        assert_eq!(station_t0(5.0), T0_MIN_S);
        assert_eq!(station_t0(10.0), T0_MIN_S);
        assert_eq!(station_t0(20.0), 15.0);
        assert_eq!(station_t0(30.0), 30.0);
        assert_eq!(station_t0(80.0), 80.0);
        // S − P = 100 s: past S + 25 s, S − P comes off.
        assert_eq!(s_corrected(120.0, 0.0, Some(100.0), 20.0), 120.0);
        assert_eq!(s_corrected(130.0, 0.0, Some(100.0), 20.0), 30.0);
        assert_eq!(s_corrected(130.0, 0.0, Some(100.0), 30.0), 130.0);
        assert_eq!(s_corrected(130.0, 0.0, None, 20.0), 130.0);
    }

    /// Early-est's PREM steps, and the size correction's ramp from an
    /// event T0 of 90 s to 110 s.
    #[test]
    fn the_corrections() {
        for (depth, want) in [
            (-3.0, 0.0),
            (0.0, 0.0),
            (170.0, 0.0),
            (171.0, -0.01),
            (219.9, -0.01),
            (220.0, 0.05),
            (599.0, 0.18),
            (600.0, 0.22),
            (700.0, 0.22),
        ] {
            assert_eq!(depth_correction(depth), want, "{depth} km");
        }
        assert_eq!(mwpd_corrected(7.0, None, 30.0), 7.0);
        assert_eq!(mwpd_corrected(6.5, Some(80.0), 30.0), 6.5);
        assert!((mwpd_corrected(8.0, Some(100.0), 30.0) - 8.18).abs() < 1e-12);
        assert!((mwpd_corrected(8.0, Some(150.0), 600.0) - 8.58).abs() < 1e-12);
        // Below the pivot the size correction lowers the value.
        assert!((mwpd_corrected(7.0, Some(120.0), 30.0) - 6.91).abs() < 1e-12);
    }

    /// The areas of a displacement +1 for 2 s then −0.5 for 1 s, from its
    /// velocity: 2 and 0.5.
    #[test]
    fn displacement_areas_of_a_known_displacement() {
        let dt = 0.1;
        let u: Vec<f64> = (0..50)
            .map(|i| match i {
                1..=20 => 1.0,
                21..=30 => -0.5,
                _ => 0.0,
            })
            .collect();
        let v: Vec<f64> = (0..u.len())
            .map(|i| (u[i] - if i > 0 { u[i - 1] } else { 0.0 }) / dt)
            .collect();
        let (pos, neg) = displacement_areas(&v, dt);
        assert!(
            (pos - 2.0).abs() < 1e-9 && (neg - 0.5).abs() < 1e-9,
            "{pos} {neg}"
        );
    }

    /// A 2.2 Hz sine of amplitude 100 gives an envelope of its mean square,
    /// 5000 (the band-pass flat there within 2 %); a 0.1 Hz one almost
    /// nothing.
    #[test]
    fn the_envelope_of_a_sine() {
        let fs = 20.0;
        let sine = |f: f64| -> Vec<f64> {
            (0..(60.0 * fs) as usize)
                .map(|i| 100.0 * (2.0 * PI * f * i as f64 / fs).sin())
                .collect()
        };
        let env = hf_envelope(&sine(2.2), fs).unwrap();
        let last = *env.last().unwrap();
        assert!((last / 5000.0 - 1.0).abs() < 0.02, "{last}");
        let low = hf_envelope(&sine(0.1), fs).unwrap();
        assert!(*low.last().unwrap() < 5.0, "{}", low.last().unwrap());
    }

    /// An envelope falling straight from its peak just after P to nothing
    /// 100 s later: T90 = 10, T80 = 20, T50 = 50, T20 = 80 s, w = 0.375,
    /// T0 = 36.25 s (to the sampling: each level is read at the first sample
    /// at or below it, 0.05 s here, and the peak is the first sample's). A
    /// later, higher peak starts the levels again; an envelope that never
    /// falls gives none.
    #[test]
    fn the_duration_of_an_envelope() {
        let fs = 20.0;
        let ip = 200;
        let env = |a: &dyn Fn(f64) -> f64| -> Vec<f64> {
            (0..ip + (300.0 * fs) as usize)
                .map(|i| {
                    if i <= ip {
                        1.0
                    } else {
                        a((i - ip) as f64 / fs).max(1.0)
                    }
                })
                .collect()
        };
        let falling = env(&|t| 1000.0 * (1.0 - t / 100.0));
        let t0 = duration_of_envelope(&falling, fs, ip).unwrap();
        assert!((t0 - 36.25).abs() < 0.2, "{t0}");
        // Down to 300 at 30 s (never 20 %), up to 1200 at 40 s, down to 0
        // at 100 s: T90 = 46, T80 = 52, T50 = 70, T20 = 88 s, w = 1, T0 =
        // 88 s.
        let twice = |dip: f64| {
            env(&move |t| {
                if t <= 30.0 {
                    1000.0 - (1000.0 - dip) * t / 30.0
                } else if t <= 40.0 {
                    dip + (1200.0 - dip) * (t - 30.0) / 10.0
                } else {
                    1200.0 * (100.0 - t) / 60.0
                }
            })
        };
        let t0 = duration_of_envelope(&twice(300.0), fs, ip).unwrap();
        assert!((t0 - 88.0).abs() < 0.2, "{t0}");
        // Down to 100 (10 %) first: T0 = T90 = 3.3 s, and the search stops
        // once twice that has passed below 20 % — the later peak (another
        // event's P) is not taken.
        let t0 = duration_of_envelope(&twice(100.0), fs, ip).unwrap();
        assert!((t0 - 10.0 / 3.0).abs() < 0.2, "{t0}");
        assert_eq!(duration_of_envelope(&env(&|_| 1000.0), fs, ip), None);
        assert_eq!(duration_of_envelope(&falling, fs, falling.len()), None);
    }

    /// Deterministic noise in ±`amp`.
    fn noise(n: usize, amp: f64) -> Vec<f64> {
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        (0..n)
            .map(|_| {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                amp * (2.0 * ((seed >> 11) as f64 / (1u64 << 53) as f64) - 1.0)
            })
            .collect()
    }

    /// A 30 s burst of 2.2 Hz from P in weak noise: the 10 s envelope peaks
    /// from P + 10 s to P + 30 s and falls through 90, 80, 50 and 20 % at
    /// about 31, 32, 35 and 38 s, so T0 ≈ 33.4 s; noise alone is too weak;
    /// a record ending before P + 25 s too short.
    #[test]
    fn the_duration_of_a_burst() {
        let fs = 20.0;
        let tp = T0 + 100.0;
        let trace = |burst: bool, secs: f64| {
            let data: Vec<f32> = noise((secs * fs) as usize, 1.0)
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    let t = T0 + i as f64 / fs;
                    let b = if burst && t >= tp && t < tp + 30.0 {
                        1000.0 * (2.0 * PI * 2.2 * (t - tp)).sin()
                    } else {
                        0.0
                    };
                    (n + b) as f32
                })
                .collect();
            Trace::new(Nslc::new("XX", "A", "", "BHZ"), T0, fs, data)
        };
        let d = source_duration(&trace(true, 400.0), T0 + 20.0, tp, 8e6).unwrap();
        assert!((32.5..35.0).contains(&d.raw), "{d:?}");
        assert_eq!(d.t0, station_t0(d.raw));
        assert!(d.snr > 100.0, "{d:?}");
        let quiet = source_duration(&trace(false, 400.0), T0 + 20.0, tp, 8e6);
        assert!(
            matches!(quiet, Err(NoDuration::LowSnr(r)) if r < T0_HF_MIN_SNR),
            "{quiet:?}"
        );
        assert_eq!(
            source_duration(&trace(true, 120.0), T0 + 20.0, tp, 8e6),
            Err(NoDuration::Short)
        );
        // The burst runs to the end of the record: the envelope never falls.
        let long: Vec<f32> = (0..(400.0 * fs) as usize)
            .map(|i| {
                let t = T0 + i as f64 / fs;
                if t >= tp {
                    (1000.0 * (2.0 * PI * 2.2 * (t - tp)).sin()) as f32
                } else {
                    0.5
                }
            })
            .collect();
        let long = Trace::new(Nslc::new("XX", "A", "", "BHZ"), T0, fs, long);
        assert_eq!(
            source_duration(&long, T0 + 20.0, tp, 8e6),
            Err(NoDuration::NoEnd)
        );
    }

    /// The P onset check by itself: a burst from P stands out, by the
    /// source duration's own ratio; noise alone does not. A record ending
    /// before P + 25 s, starting at P or clipping before then is too short;
    /// one sampled at 4 Hz too slow; at 10 Hz the band stops at 4 Hz. As a
    /// reading's skip reason: low SNR, a record ending before P + 25 s, a
    /// band the check cannot read.
    #[test]
    fn the_p_onset_check() {
        let tp = T0 + 100.0;
        let trace = |fs: f64, burst: bool, secs: f64| {
            let data: Vec<f32> = noise((secs * fs) as usize, 1.0)
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    let t = T0 + i as f64 / fs;
                    let b = if burst && t >= tp && t < tp + 30.0 {
                        1000.0 * (2.0 * PI * 2.2 * (t - tp)).sin()
                    } else {
                        0.0
                    };
                    (n + b) as f32
                })
                .collect();
            Trace::new(Nslc::new("XX", "A", "", "BHZ"), T0, fs, data)
        };
        let from = T0 + 20.0;
        let loud = trace(20.0, true, 400.0);
        let r = p_onset_snr(&loud, from, tp, 8e6).unwrap();
        let d = source_duration(&loud, from, tp, 8e6).unwrap();
        assert!(r > 100.0 && r == d.snr, "{r} {d:?}");
        let quiet = trace(20.0, false, 400.0);
        let q = p_onset_snr(&quiet, from, tp, 8e6);
        assert!(
            matches!(q, Err(NoOnset::LowSnr(x)) if (0.5..2.0).contains(&x)),
            "{q:?}"
        );
        let short = trace(20.0, true, 120.0);
        assert_eq!(p_onset_snr(&short, from, tp, 8e6), Err(NoOnset::Short));
        assert_eq!(p_onset_snr(&loud, tp, tp, 8e6), Err(NoOnset::Short));
        assert_eq!(p_onset_snr(&loud, from, tp, 500.0), Err(NoOnset::Short));
        let slow = trace(4.0, true, 400.0);
        assert_eq!(
            p_onset_snr(&slow, from, tp, 8e6),
            Err(NoOnset::LowRate(4.0))
        );
        assert_eq!(hf_band(10.0), (1.0, 4.0));
        assert_eq!(hf_band(T0_MIN_RATE_HZ), T0_BAND_HZ);
        assert!(p_onset_snr(&trace(10.0, true, 400.0), from, tp, 8e6).unwrap() > 100.0);
        assert_eq!(visible_p(&loud, from, tp, 8e6), Ok(r));
        assert!(matches!(
            visible_p(&quiet, from, tp, 8e6),
            Err(SkipReason::LowSnr(x)) if x < T0_HF_MIN_SNR
        ));
        assert_eq!(
            visible_p(&short, from, tp, 8e6),
            Err(SkipReason::NoDataInWindow {
                need: tp + T0_A_REF_S
            })
        );
        assert!(matches!(
            visible_p(&slow, from, tp, 8e6),
            Err(SkipReason::WrongBand(_))
        ));
    }

    /// The whole station measurement: a 6 s rupture of Mw 6.5 at 50°, 30 km
    /// deep, through the broadband sensor. Its two edges are the
    /// high-frequency P, so T0 lasts past the rupture and the positive area
    /// is the whole pulse's: Mwpd = Mwp = 6.5 + the high-pass loss − f(50°)
    /// (no depth correction, an event T0 under 90 s). Four stations make the
    /// network value and the event T0.
    #[test]
    fn a_station_reads_mwpd() {
        let fs = 20.0;
        let delta = 50.0;
        let r_m = delta * geo::KM_PER_DEG * 1e3;
        let t_rup = 6.0;
        let u = far_field(
            moment_of_mw(6.5),
            t_rup,
            T0 + 400.0,
            r_m,
            T0 + 250.0,
            600.0,
            fs,
        );
        let paz = bb_paz();
        let inst = [vertical(
            "BHZ",
            T0 + 250.0,
            fs,
            record(&u, fs, &paz),
            Some(paz),
        )];
        let one = measure_tele(TeleScale::Mwpd, &[site(&inst, delta)], &hypo(30.0), &cfg());
        assert_eq!(one.stations.len(), 1, "{:?} {:?}", one.skipped, one.notes);
        let s = &one.stations[0];
        let a = 2.0 * PI * MWP_HIGH_PASS_HZ / SQRT_2;
        let loss = (-a * t_rup).exp() * (a * t_rup).sin() / (a * t_rup);
        let want = 6.5 + loss.log10() / 1.5 - distance_correction(delta, 30.0);
        assert!((s.value - want).abs() < 0.01, "{} vs {want}", s.value);
        assert!(s.period > T0_MIN_S && s.period < 20.0, "{s:?}");
        assert!(s.time > T0 + 400.0 + t_rup && s.time < T0 + 430.0, "{s:?}");
        assert!(one.value.is_nan() && one.duration_s.is_nan());
        let d = one.diagnostic(true).unwrap();
        assert_eq!(
            (d.reason.as_str(), d.n_valid, d.min_stations),
            ("too_few_stations", 1, 4)
        );
        let four: Vec<TeleSite> = (0..4).map(|_| site(&inst, delta)).collect();
        let net = measure_tele(TeleScale::Mwpd, &four, &hypo(30.0), &cfg());
        assert_eq!(net.n, 4);
        assert!((net.value - want).abs() < 0.01);
        assert_eq!(net.duration_s, s.period);
        let m = net.to_magnitude().unwrap();
        assert_eq!(m.mag_type, MagType::Mwpd);
        assert_eq!(m.station_magnitudes[0].period, None);
        assert!(net.qualifier().is_some_and(|q| !q.is_flagged()));
        // 600 km deep: + 0.22, and no distance correction.
        let deep = measure_tele(TeleScale::Mwpd, &four, &hypo(600.0), &cfg());
        let want_deep = 6.5 + loss.log10() / 1.5 + 0.22;
        assert!((deep.value - want_deep).abs() < 0.01, "{}", deep.value);
    }

    /// The event's corrections on the raw station values: the median T0
    /// (125 s here) takes the whole size correction; below four T0s there
    /// is no event T0 and only the depth correction.
    #[test]
    fn the_event_corrections_on_the_readings() {
        let reading = |value: f64, t0: f64| TeleReading {
            station: StationId::new("XX", "A"),
            channel: "BHZ".into(),
            delta_deg: 50.0,
            delta_km: 5560.0,
            amplitude: 1.0,
            period: t0,
            time: T0,
            snr: 10.0,
            value,
            used: false,
        };
        let mut res = TeleResult::new(TeleScale::Mwpd, cfg(), T0);
        res.stations = vec![
            reading(8.0, 100.0),
            reading(8.2, 120.0),
            reading(8.4, 130.0),
            reading(8.6, 140.0),
        ];
        correct(&mut res, 230.0);
        assert_eq!(res.duration_s, 125.0);
        for (r, raw) in res.stations.iter().zip([8.0, 8.2, 8.4, 8.6]) {
            let want = raw + 0.05 + 0.45 * (raw - 7.2);
            assert!((r.value - want).abs() < 1e-12, "{} vs {want}", r.value);
        }
        let mut few = TeleResult::new(TeleScale::Mwpd, cfg(), T0);
        few.stations = vec![reading(8.0, 130.0), reading(8.2, 140.0)];
        correct(&mut few, 30.0);
        assert!(few.duration_s.is_nan());
        assert_eq!(few.stations[0].value, 8.0);
    }

    /// A 1 Hz channel cannot hold the 1–5 Hz envelope; 95° is out of
    /// range; a record of noise has no high-frequency P.
    #[test]
    fn skips() {
        let fs = 20.0;
        let lh = [vertical(
            "LHZ",
            T0 + 250.0,
            1.0,
            vec![0.0; 600],
            Some(bb_paz()),
        )];
        let r = measure_tele(TeleScale::Mwpd, &[site(&lh, 50.0)], &hypo(30.0), &cfg());
        assert!(
            matches!(&r.skipped[0].reason, SkipReason::WrongBand(s) if s.contains("12.5 Hz")),
            "{:?}",
            r.skipped
        );
        let far = measure_tele(TeleScale::Mwpd, &[site(&lh, 95.0)], &hypo(30.0), &cfg());
        assert_eq!(far.skipped[0].reason, SkipReason::OutOfRange);
        assert_eq!(
            far.diagnostic(true).unwrap().detail.as_deref(),
            Some("5°–90°")
        );
        let quiet: Vec<f32> = noise((600.0 * fs) as usize, 100.0)
            .iter()
            .map(|v| *v as f32)
            .collect();
        let inst = [vertical("BHZ", T0 + 250.0, fs, quiet, Some(bb_paz()))];
        let r = measure_tele(TeleScale::Mwpd, &[site(&inst, 50.0)], &hypo(30.0), &cfg());
        assert!(
            matches!(r.skipped[..], [TeleSkip { reason: SkipReason::LowSnr(x), .. }] if x < 3.0),
            "{:?}",
            r.skipped
        );
    }

    /// Mwpd's record: from P − 60 s noise − 20 s taper to S (here its bound,
    /// 1.9 × P's travel time) + 20 s; 5°–90°.
    #[test]
    fn required_span_of_mwpd() {
        let only = MagnitudeConfig {
            mb: None,
            mb_bb: None,
            ms_20: None,
            ms_bb: None,
            mwp: None,
            ..MagnitudeConfig::default()
        };
        let span = |deg: f64, tp: f64, depth: f64| {
            required_span(
                &hypo(depth),
                deg,
                deg * geo::KM_PER_DEG,
                Some(T0 + tp),
                &only,
            )
            .map(|(a, b)| (a - T0, b - T0))
        };
        let (a, b) = span(50.0, 500.0, 30.0).unwrap();
        assert!(
            (a - 420.0).abs() < 1e-6 && (b - 970.0).abs() < 1e-6,
            "{a} {b}"
        );
        let (a, b) = span(30.0, 340.0, 600.0).unwrap();
        assert!(
            (a - 260.0).abs() < 1e-6 && (b - 666.0).abs() < 1e-6,
            "{a} {b}"
        );
        assert_eq!(span(4.9, 70.0, 30.0), None);
        assert_eq!(span(90.1, 780.0, 30.0), None);
    }
}
