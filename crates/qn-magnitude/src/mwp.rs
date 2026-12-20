//! **Mwp**, the P-wave moment magnitude of Tsuboi et al. (1995), measured
//! the way INGV's Early-est measures it: a moment magnitude for a distant
//! earthquake from the first minutes of its broadband P waves, where the
//! local spectral Mw ([`crate::mw`], ≤ 150 km) does not reach.
//!
//! **The method.** Far from a point source in a homogeneous medium the
//! P displacement is the moment rate, `u(t) = F^P / (4πρα³r) · Ṁ0(t − r/α)`,
//! so the integral of the vertical displacement rises to the moment:
//!
//! ```text
//! M0  = 4π ρ α³ r · max|∫u dt| / F^P
//! Mwp = (2/3) (log10 M0 − 9.1) − f(Δ)          (M0 in N·m)
//! ```
//!
//! | constant | value | source |
//! |---|---|---|
//! | ρ, density along the path | 3400 kg/m³ ([`MWP_DENSITY_KG_M3`]) | Tsuboi et al. (1995), as quoted in Whitmore et al. (2002) eq. 1: "ρ=3.4x10³kg/m³, α=7.9km/s"; Early-est `MWP_CONST` |
//! | α, P velocity along the path | 7900 m/s ([`MWP_P_VELOCITY_M_S`]) | the same |
//! | r | the epicentral distance, m (great circle) | Whitmore et al. (2002) eq. 1 "r is the epicentral distance"; Early-est uses Δ° · 10000/90 km, 0.07 % shorter |
//! | F^P, the average P radiation pattern | 0.5 ([`MWP_RADIATION`]) | Tsuboi et al. (1995) add 0.2 to Mw "to account for F^P" (Whitmore et al. 2002, p. 188), i.e. M0 × 10^0.3 ≈ × 2; Early-est's `MWP_CONST` multiplies by exactly 2.0 ("FP average radiation pattern"), 4.213·10¹⁹ per km (Early-est Users Guide, Table 1) |
//! | Mw from M0 | `(2/3)(log10 M0 − 9.1)` | Kanamori (1977), Hanks & Kanamori (1979), as Tsuboi et al. (1995), Whitmore et al. (2002) and Early-est use it |
//! | f(Δ), the distance correction | `−1.32·10⁻⁶Δ³ + 2.40·10⁻⁴Δ² − 0.0146Δ + 0.314` for a focus at most 100 km deep, else 0 ([`distance_correction`]) | Bernardi et al. (2015), NHESS 15, eq. 1, fitted to Early-est's station residuals against GCMT; Early-est subtracts it from every station's Mwp (`calculate_Mwp_correction_INGV_EE`). Early-est applies no magnitude-dependent correction (Whitmore et al. 2002's `(Mwp − 1.03)/0.843` is the U.S. tsunami warning centres') |
//!
//! No free-surface factor enters, as in Tsuboi's formula: the factor 2 of
//! the radiation term and the free surface's roughly ×2 on the vertical
//! P are what the method's calibration absorbed.
//!
//! **Processing** (Early-est's, with a full response removal in place of
//! its division by the gain): the whole record, less its mean before the
//! noise window's end (no linear trend: S and surface waves later in the
//! record would tilt one), becomes ground velocity through the
//! channel's poles and zeros (else its sensitivity), band-limited by a
//! causal two-pole Butterworth high-pass at [`MWP_HIGH_PASS_HZ`] (Early-est
//! `filter_hp_bu_co_0_005_n_2`) applied as its analogue response in the
//! same frequency-domain step, below which a cosine taper ends the band
//! ([`MWP_BAND_HZ`]). From [`MWP_LEAD_S`] before P (Early-est
//! `START_ANALYSIS_BEFORE_P_BRB_HP`) the velocity is integrated to
//! displacement from zero and the displacement once more; the reading is
//! the peak of |∫u dt| in the window, as SeisComP's Mwp takes it — Tsuboi
//! et al. (1995)'s first peak `|p1|` of the integrated displacement, which
//! the later peaks only replace when they are larger. Tsuboi et al.
//! (1999)'s `|p1 − p2|` (Whitmore et al. 2002 eq. 1) and Early-est's
//! largest lobe of the displacement are not used: the high-pass turns the
//! end of every P pulse into a slow opposite lobe whose area, once the
//! window runs past about 35 s, exceeds the pulse's own (a 2-pole
//! Butterworth's step response falls to −0.21 at `at = π/2`), whereas
//! the running integral only swings back to −0.21 of its peak. Early-est
//! escapes that by ending the window at the station's source duration T0
//! (`calculate_Mwp_Mag`: "end magnitude calculation at T0 duration"); the
//! running peak keeps the whole 120 s window right without one, and read
//! the 14 parity events (`qn-engine/tests/mwp_parity.rs`) closer to GCMT
//! than the T0 window did (median misfit 0.04 against 0.07 for Mw 6–7.5).
//!
//! **Window**: from [`MWP_LEAD_S`] before P (its pick, else the model's) to
//! [`MWP_WINDOW_S`] after it (Tsuboi's 120 s, Whitmore et al. 2002;
//! Early-est `MAX_MWP_DUR`), never past S less
//! [`crate::teleseismic::S_GUARD_S`], and
//! ending [`PP_GUARD_S`] before PP once that leaves at least
//! [`MWP_MIN_WINDOW_S`] (PP follows P more closely than that out to about
//! 25°, where the two cannot be told apart). The noise window, processed
//! alike, ends [`crate::teleseismic::NOISE_TO_S`] before P and is the body
//! waves' ([`crate::teleseismic::NOISE_FROM_S`] before P on) or as long as
//! the signal window when that is longer: the reading must reach `min_snr`
//! (3, Early-est's `SIGNAL_TO_NOISE_RATIO_BRB_HP_INT_MIN`) times the peak
//! of |∫u dt| there, each integrated from its own window's start. The
//! |∫u dt| of noise grows at least in proportion to the window (the
//! displacement's offset at its start, times t) and up to `t^1.5`, so the
//! 121 s window against the 55 s one passed noise alone; where the record
//! before P is shorter, the noise window starts at the taper's end and the
//! reading it is compared with is the peak over as many seconds from the
//! window's start ([`crate::teleseismic`] says more). And the P must be
//! seen: its 1–5 Hz onset ([`crate::mwpd::p_onset_snr`]), else the station
//! is skipped for low SNR.
//!
//! **Stations**: broadband verticals (band B, H, M or L; seismometers) 5° to
//! 105° away, the range the task asked for and SeisComP's Mwp uses (Early-est
//! reads 1°–90°); every depth. **Network value**: the median of the
//! station values (Early-est: the median after trimming below the 10th and
//! above the 90th percentile, Bernardi et al. 2015 — the same median — with
//! weights for the stations' spread), from at least 4 stations (Early-est
//! Users Guide, Table 2); the scatter is the standard deviation.
//!
//! **Saturation**: Mwp follows MwCMT "up to MwCMT ≈ 7.5, but at greater
//! magnitudes [it tends] to increasingly underestimate MwCMT" (Lomax &
//! Michelini 2009, GJI 176, p. 200): a value from [`MWP_LOWER_BOUND`] up is
//! flagged as a lower bound. The high-pass alone lowers the reading of a
//! rupture lasting T by `e^(−aT) sin(aT)/(aT)`, `a = 2π·0.005/√2` per s (a
//! boxcar moment rate): −0.03 at T = 5 s, −0.14 at 20 s, −0.48 at 60 s.

use std::f64::consts::{PI, SQRT_2};

use num_complex::Complex64;
use qn_core::{Epoch, Hypocenter, Trace};
use qn_dsp::{GroundMotion, cos_band, irfft, next_pow2, rfft, taper_seconds};

use crate::config::TeleConfig;
use crate::input::{Component, Instrument3C, cut, finite_runs};
use crate::mwpd::visible_p;
use crate::teleseismic::{
    SkipReason, TeleReading, TeleScale, TeleSite, instrument, record_from, windows,
};

/// ρ, the density along the path, kg/m³ (Tsuboi et al. 1995).
pub const MWP_DENSITY_KG_M3: f64 = 3400.0;
/// α, the P velocity along the path, m/s (Tsuboi et al. 1995).
pub const MWP_P_VELOCITY_M_S: f64 = 7900.0;
/// F^P, the average P radiation pattern: Tsuboi's +0.2 on Mw, Early-est's
/// factor 2.0.
pub const MWP_RADIATION: f64 = 0.5;
/// The window ends at most this long after P, s (Tsuboi; Early-est
/// `MAX_MWP_DUR`).
pub const MWP_WINDOW_S: f64 = 120.0;
/// The integrations start this long before P, s (Early-est
/// `START_ANALYSIS_BEFORE_P_BRB_HP`).
pub const MWP_LEAD_S: f64 = 1.0;
/// The causal two-pole Butterworth high-pass, Hz (Early-est).
pub const MWP_HIGH_PASS_HZ: f64 = 0.005;
/// The cosine band edges below which the response removal stops, Hz: a
/// fifth and two fifths of the high-pass corner, where its response is
/// 0.04 and 0.16 — so the band's own (zero-phase) taper hardly reaches the
/// result.
pub const MWP_BAND_HZ: (f64, f64) = (MWP_HIGH_PASS_HZ / 5.0, MWP_HIGH_PASS_HZ / 2.5);
/// The window ends this long before PP, s …
pub const PP_GUARD_S: f64 = 5.0;
/// … unless that leaves less than this after P, s.
pub const MWP_MIN_WINDOW_S: f64 = 30.0;
/// The distance correction applies to foci at most this deep, km (Bernardi
/// et al. 2015; Early-est).
pub const DISTANCE_CORRECTION_MAX_DEPTH_KM: f64 = 100.0;
/// … and is evaluated at most this far, degrees: the farthest distance it
/// was fitted to (Early-est reads Mwp to 90°).
pub const DISTANCE_CORRECTION_MAX_DEG: f64 = 90.0;
/// An Mwp at or above this is a lower bound (Lomax & Michelini 2009).
pub const MWP_LOWER_BOUND: f64 = 7.5;

/// nm per metre.
const NM_PER_M: f64 = 1e9;

/// `4π ρ α³ / F^P`, N·m per (m·s of ∫u dt) per metre of distance.
fn moment_constant() -> f64 {
    4.0 * PI * MWP_DENSITY_KG_M3 * MWP_P_VELOCITY_M_S.powi(3) / MWP_RADIATION
}

/// The seismic moment, N·m, of a peak `|∫u dt|` of `peak_m_s` (m·s) at an
/// epicentral distance of `r_m` metres.
pub fn moment_of_peak(peak_m_s: f64, r_m: f64) -> f64 {
    moment_constant() * r_m * peak_m_s
}

/// The peak `|∫u dt|`, m·s, a point source of moment `m0` (N·m) gives at
/// `r_m` metres: [`moment_of_peak`] inverted.
pub fn peak_of_moment(m0: f64, r_m: f64) -> f64 {
    m0 / (moment_constant() * r_m)
}

/// The vertical far-field P displacement, m, of a moment rate `moment_rate`
/// (N·m/s) at `r_m` metres: `F^P / (4πρα³r) · Ṁ0`.
pub fn displacement_of_moment_rate(moment_rate: f64, r_m: f64) -> f64 {
    moment_rate / (moment_constant() * r_m)
}

/// The moment magnitude of `m0` (N·m): `(2/3)(log10 M0 − 9.1)`.
pub fn mw_of_moment(m0: f64) -> f64 {
    (2.0 / 3.0) * (m0.log10() - 9.1)
}

/// The moment of moment magnitude `mw`, N·m.
pub fn moment_of_mw(mw: f64) -> f64 {
    10f64.powf(1.5 * mw + 9.1)
}

/// Bernardi et al. (2015)'s distance correction, subtracted from a station
/// Mwp: `−1.32·10⁻⁶Δ³ + 2.40·10⁻⁴Δ² − 0.0146Δ + 0.314` at `delta_deg`
/// (at most [`DISTANCE_CORRECTION_MAX_DEG`]) for a focus at most
/// [`DISTANCE_CORRECTION_MAX_DEPTH_KM`] deep; 0 for a deeper one.
pub fn distance_correction(delta_deg: f64, depth_km: f64) -> f64 {
    if delta_deg.is_nan() || delta_deg < 0.0 || depth_km > DISTANCE_CORRECTION_MAX_DEPTH_KM {
        return 0.0;
    }
    let d = delta_deg.min(DISTANCE_CORRECTION_MAX_DEG);
    -1.32e-6 * d.powi(3) + 2.40e-4 * d.powi(2) - 0.0146 * d + 0.314
}

/// A station's Mwp: the peak `|∫u dt|` (m·s) at `delta_km` (`delta_deg`)
/// from a focus `depth_km` deep, its distance correction subtracted.
pub fn mwp_of(peak_m_s: f64, delta_deg: f64, delta_km: f64, depth_km: f64) -> f64 {
    mw_of_moment(moment_of_peak(peak_m_s, delta_km * 1e3))
        - distance_correction(delta_deg, depth_km)
}

/// The analogue two-pole Butterworth high-pass at `fc` Hz, at `f` Hz:
/// `s² / (s² + √2 ωc s + ωc²)`. 1 when `fc` is not positive.
pub fn high_pass(f: f64, fc: f64) -> Complex64 {
    if fc.is_nan() || fc <= 0.0 {
        return Complex64::new(1.0, 0.0);
    }
    let s = Complex64::new(0.0, 2.0 * PI * f);
    let wc = 2.0 * PI * fc;
    s * s / (s * s + SQRT_2 * wc * s + wc * wc)
}

/// The peak of `|∫u dt|`: its value and where it falls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IntegralPeak {
    /// The largest `|∫u dt|`, input units × s².
    pub value: f64,
    /// Its sample (relative to the input).
    pub index: usize,
}

/// The peak of `|∫u dt|` of velocity `v` (sampled every `dt` s): the
/// velocity integrated to displacement from zero at its first sample, the
/// displacement integrated again (rectangle rule, as Early-est). `None`
/// when `v` is empty.
pub fn integral_peak(v: &[f64], dt: f64) -> Option<IntegralPeak> {
    let (mut u, mut i_u) = (0.0, 0.0);
    let mut best: Option<IntegralPeak> = None;
    for (index, &x) in v.iter().enumerate() {
        u += x * dt;
        i_u += u * dt;
        if best.is_none_or(|b| i_u.abs() > b.value) {
            best = Some(IntegralPeak {
                value: i_u.abs(),
                index,
            });
        }
    }
    best
}

/// The response-removal band `[f1, f2, f3, f4]` Hz at sampling rate `fs`:
/// [`MWP_BAND_HZ`] at the bottom, 5–10 Hz (never past Nyquist) at the top.
pub(crate) fn band(fs: f64) -> [f64; 4] {
    let nyq = fs / 2.0;
    [
        MWP_BAND_HZ.0,
        MWP_BAND_HZ.1,
        5f64.min(0.8 * nyq),
        10f64.min(nyq),
    ]
}

/// Ground velocity, m/s, of counts `x` (sampled at `fs`) through
/// `response` (counts per `motion`), high-passed at `hp_hz` (causal,
/// two-pole Butterworth; none when not positive) within [`band`]: the mean
/// of the first `baseline` samples (the record before P) taken off — not a
/// fitted line, which the P waves themselves would tilt, leaving a slope
/// that the double integration turns into a false signal before P —, then
/// tapered `taper_s` at each end, zero-padded to the next power of two
/// `≥ 2n`, and divided in the frequency domain (as
/// [`qn_dsp::remove_response_band`] does after its linear detrend). Empty
/// for an empty `x`.
pub(crate) fn ground_velocity(
    x: &[f64],
    fs: f64,
    response: &dyn Fn(f64) -> Complex64,
    motion: GroundMotion,
    hp_hz: f64,
    taper_s: f64,
    baseline: usize,
) -> Vec<f64> {
    let n = x.len();
    if n == 0 {
        return Vec::new();
    }
    let b = baseline.clamp(1, n);
    let mean = x[..b].iter().sum::<f64>() / b as f64;
    let mut y: Vec<f64> = x.iter().map(|v| v - mean).collect();
    taper_seconds(&mut y, fs, taper_s);
    let m = next_pow2(2 * n);
    let mut spec = rfft(&y, m);
    let pre = band(fs);
    let steps = motion.power_of_s() - GroundMotion::Velocity.power_of_s();
    for (k, c) in spec.iter_mut().enumerate() {
        let f = k as f64 * fs / m as f64;
        let w = cos_band(f, pre);
        if w == 0.0 {
            *c = Complex64::new(0.0, 0.0);
            continue;
        }
        let s = Complex64::new(0.0, 2.0 * PI * f);
        let mut v = *c * high_pass(f, hp_hz) / response(f) * w;
        for _ in 0..steps.max(0) {
            v /= s;
        }
        for _ in 0..(-steps).max(0) {
            v *= s;
        }
        *c = v;
    }
    let mut out = irfft(&spec, m);
    out.truncate(n);
    out
}

/// The index of epoch `t` in a series starting at `start`, sampled at `fs`
/// (rounded, clamped to `0..=len`).
pub(crate) fn index(t: Epoch, start: Epoch, fs: f64, len: usize) -> usize {
    let i = ((t - start) * fs).round();
    if i.is_nan() {
        0
    } else {
        i.clamp(0.0, len as f64) as usize
    }
}

/// A broadband vertical seismometer's record and response, checked for
/// Mwp and Mwpd: band B, H, M or L, instrument H or L (accelerometers
/// refused), a usable response and sampling rate.
#[allow(clippy::type_complexity)]
pub(crate) fn broadband_vertical(
    inst: &Instrument3C,
) -> Result<(&Trace, GroundMotion, Box<dyn Fn(f64) -> Complex64>), SkipReason> {
    let band_code = inst.band().as_bytes();
    let (band_code, inst_code) = match band_code {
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
    if !matches!(band_code, b'B' | b'H' | b'M' | b'L') {
        return Err(SkipReason::WrongBand("short-period band".into()));
    }
    let resp = response
        .as_ref()
        .ok_or_else(|| SkipReason::NoResponse("no RESP epoch".into()))?;
    let (motion, response_fn) = instrument(resp)?;
    let fs = trace.rate;
    if !(fs > 0.0 && fs.is_finite()) {
        return Err(SkipReason::WrongBand("no sampling rate".into()));
    }
    Ok((trace, motion, response_fn))
}

/// The counts of `trace` from `from` to `to` (epochs), checked: the record
/// covers the span, without gaps, below `clip` counts. Returns the first
/// sample's epoch and the counts.
pub(crate) fn counts(
    trace: &Trace,
    from: Epoch,
    to: Epoch,
    clip: f64,
) -> Result<(Epoch, Vec<f64>), SkipReason> {
    let tolerance = 1.0 / trace.rate;
    if trace.end_exclusive() + tolerance < to {
        return Err(SkipReason::NoDataInWindow { need: to });
    }
    if trace.start - tolerance > from {
        return Err(SkipReason::RecordStartsLate { need: from });
    }
    let seg = cut(trace, from, to);
    let runs = finite_runs(&seg.data);
    if runs != 1 {
        return Err(SkipReason::Gaps(runs));
    }
    let mut x = Vec::with_capacity(seg.len());
    for &v in &seg.data {
        let v = f64::from(v);
        if v.abs() >= clip {
            return Err(SkipReason::Clipped);
        }
        x.push(v);
    }
    Ok((seg.start, x))
}

/// The counts of `trace` a reading over `signal` processes, to `to`, with
/// `noise` the shortest noise window: checked from `noise.0 − taper` (the
/// record covers it, without gaps, below the clip level: [`counts`]), then
/// reaching back as far as a noise window as long as `signal` needs where
/// the record holds it ([`record_from`]). The first sample's epoch and the
/// counts.
pub(crate) fn record(
    trace: &Trace,
    signal: (Epoch, Epoch),
    noise: (Epoch, Epoch),
    to: Epoch,
    cfg: &TeleConfig,
) -> Result<(Epoch, Vec<f64>), SkipReason> {
    let need = noise.0 - cfg.taper_s;
    let checked = counts(trace, need, to, cfg.clip_counts)?;
    let from = record_from(trace, signal, noise, cfg.taper_s, cfg.clip_counts);
    if from < need {
        Ok(counts(trace, from, to, cfg.clip_counts).unwrap_or(checked))
    } else {
        Ok(checked)
    }
}

/// The two peaks of `|∫u dt|` a signal-to-noise ratio compares, of velocity
/// `v` (sampled every `dt` s), each integrated from its own window's start:
/// the noise's over the samples ending at `n1` (exclusive) — as many as the
/// signal window `s0..s1` holds when that is longer than the standard
/// noise window `n0..n1`, else that window's —, none before `n_min` (the
/// end of the record's taper); and the signal's over at most as many
/// samples from `s0`: the whole window when the record before P holds a
/// noise window as long. `None` when either is empty.
pub(crate) fn equal_readings(
    v: &[f64],
    dt: f64,
    (s0, s1): (usize, usize),
    (n0, n1): (usize, usize),
    n_min: usize,
) -> Option<(IntegralPeak, IntegralPeak)> {
    let s1 = s1.min(v.len());
    let n_sig = s1.saturating_sub(s0);
    let n1 = n1.min(s0).min(v.len());
    let want = n_sig.max(n1.saturating_sub(n0));
    let from = n1.saturating_sub(want).max(n_min.min(n1));
    let len = (n1 - from).min(n_sig);
    let compared = integral_peak(&v[s0..s0 + len], dt)?;
    let noise = integral_peak(&v[from..n1], dt)?;
    Some((compared, noise))
}

/// One instrument's Mwp at `site` ([`crate::teleseismic::measure_tele`]
/// for [`TeleScale::Mwp`]). The reading's amplitude is the peak `|∫u dt|`
/// in nm·s, its period the time from P to that peak, its time the peak's.
pub(crate) fn mwp_one(
    site: &TeleSite<'_>,
    inst: &Instrument3C,
    hypo: &Hypocenter,
    cfg: &TeleConfig,
) -> Result<TeleReading, SkipReason> {
    let (trace, motion, response_fn) = broadband_vertical(inst)?;
    let fs = trace.rate;
    let (signal, noise) = windows(
        TeleScale::Mwp,
        site.tp,
        site.ts,
        site.tpp,
        site.delta_km,
        hypo,
    )?;
    let (start, x) = record(trace, signal, noise, signal.1 + cfg.taper_s, cfg)?;
    // The P must be seen: its short-period onset ([`crate::mwpd::p_onset_snr`]).
    let tp = site.tp.ok_or(SkipReason::NoPTime)?;
    visible_p(trace, noise.0 - cfg.taper_s, tp, cfg.clip_counts)?;
    let v = ground_velocity(
        &x,
        fs,
        &response_fn,
        motion,
        MWP_HIGH_PASS_HZ,
        cfg.taper_s,
        index(noise.1, start, fs, x.len()),
    );
    let dt = 1.0 / fs;
    let at = |t: Epoch| index(t, start, fs, v.len());
    let (s0, s1) = (
        at(signal.0),
        at(signal.1).max(at(signal.0) + 1).min(v.len()),
    );
    let peak = integral_peak(&v[s0..s1.max(s0)], dt).ok_or(SkipReason::LowSnr(0.0))?;
    let (compared, noise) = equal_readings(
        &v,
        dt,
        (s0, s1),
        (at(noise.0), at(noise.1)),
        at(start + cfg.taper_s),
    )
    .map_or((peak.value, 0.0), |(c, n)| (c.value, n.value));
    let snr = if noise > 0.0 {
        compared / noise
    } else {
        f64::INFINITY
    };
    if peak.value.is_nan() || peak.value <= 0.0 || snr < cfg.min_snr {
        return Err(SkipReason::LowSnr(if snr.is_finite() { snr } else { 0.0 }));
    }
    let value = mwp_of(peak.value, site.delta_deg, site.delta_km, hypo.depth_km);
    if !value.is_finite() {
        return Err(SkipReason::Failed("no moment".into()));
    }
    Ok(TeleReading {
        station: site.station.clone(),
        channel: trace.nslc.cha.clone(),
        delta_deg: site.delta_deg,
        delta_km: site.delta_km,
        amplitude: peak.value * NM_PER_M,
        period: peak.index as f64 * dt + (signal.0 - site.tp.unwrap_or(signal.0)),
        time: start + (s0 + peak.index) as f64 * dt,
        snr,
        value,
        used: false,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::MagnitudeConfig;
    use crate::input::ChannelResponse;
    use crate::teleseismic::{S_GUARD_S, TeleResult, measure_tele, required_span};
    use qn_core::{MagType, Nslc, Paz, ResponseUnits, StationId, Trace, geo};
    use qn_dsp::{irfft, next_pow2, rfft};

    pub(crate) const T0: f64 = 1_000_000.0;

    /// 4πρα³ / F^P with Tsuboi's numbers is Early-est's 4.213·10¹⁹ N·m per
    /// (m·s) per km once Δ is in Early-est's 10000/90 km per degree.
    #[test]
    fn the_constant_is_early_est_s() {
        let per_km = moment_constant() * 1e3;
        assert!((per_km / 4.213e19 - 1.0).abs() < 1e-3, "{per_km:e}");
        // Tsuboi's "+0.2": F^P = 0.5 adds log10(2)/1.5 to Mw.
        let with = mw_of_moment(moment_of_peak(1e-5, 5e6));
        let without = mw_of_moment(moment_of_peak(1e-5, 5e6) * MWP_RADIATION);
        assert!((with - without - 0.2).abs() < 1e-3);
    }

    /// M0 → peak → M0 and Mw → M0 → Mw, exactly; Mw 7 is 3.98·10¹⁹ N·m.
    #[test]
    fn formulas_invert_exactly() {
        for &(m0, r_m) in &[(1e17, 5.5e5), (3.98e19, 4.4e6), (1e22, 1.1e7)] {
            let peak = peak_of_moment(m0, r_m);
            assert!((moment_of_peak(peak, r_m) / m0 - 1.0).abs() < 1e-14);
        }
        for mw in [5.0, 6.3, 7.1, 8.3] {
            assert!((mw_of_moment(moment_of_mw(mw)) - mw).abs() < 1e-12);
        }
        assert!((moment_of_mw(7.0) / 3.981e19 - 1.0).abs() < 1e-3);
        // mwp_of: no correction for a deep focus; the polynomial for a
        // shallow one (0.0563 at 30°, 0.314 at 0°, the 90° value beyond).
        let (deg, km) = (30.0, 30.0 * geo::KM_PER_DEG);
        let peak = peak_of_moment(moment_of_mw(6.5), km * 1e3);
        assert!((mwp_of(peak, deg, km, 200.0) - 6.5).abs() < 1e-12);
        let f30 = -1.32e-6 * 27_000.0 + 2.40e-4 * 900.0 - 0.0146 * 30.0 + 0.314;
        assert!((mwp_of(peak, deg, km, 33.0) - (6.5 - f30)).abs() < 1e-12);
        assert!((distance_correction(0.0, 10.0) - 0.314).abs() < 1e-15);
        assert_eq!(
            distance_correction(105.0, 10.0),
            distance_correction(90.0, 10.0)
        );
        assert_eq!(distance_correction(30.0, 100.1), 0.0);
        assert_eq!(distance_correction(f64::NAN, 10.0), 0.0);
    }

    /// The peak of |∫u dt|: a displacement boxcar is a ramp to its area;
    /// a smaller opposite pulse after it does not replace that; a larger
    /// one does, by what it exceeds it.
    #[test]
    fn integral_peaks() {
        let dt = 0.1;
        // Velocity steps of the displacement: 1 from sample 10, 0 from 30.
        let mut v = vec![0.0; 100];
        v[10] = 1.0 / dt;
        v[30] = -1.0 / dt;
        let p = integral_peak(&v, dt).unwrap();
        assert!((p.value - 2.0).abs() < 1e-12 && p.index == 29, "{p:?}");
        // Then −1 for 1 s: back to 1; still 2 at sample 29.
        v[30] = -2.0 / dt;
        v[40] = 1.0 / dt;
        let p = integral_peak(&v, dt).unwrap();
        assert!((p.value - 2.0).abs() < 1e-12 && p.index == 29, "{p:?}");
        // −5 for 1 s: down to −3, the peak.
        v[30] = -6.0 / dt;
        v[40] = 5.0 / dt;
        let p = integral_peak(&v, dt).unwrap();
        assert!((p.value - 3.0).abs() < 1e-12 && p.index >= 39, "{p:?}");
        assert!(integral_peak(&[], dt).is_none());
        assert_eq!(integral_peak(&[0.0; 5], dt).unwrap().value, 0.0);
    }

    /// The two |∫u dt| peaks a signal-to-noise ratio compares, each from
    /// its own window's start: as long as the signal window when that is
    /// longer than the standard noise window; that window when the signal's
    /// is shorter; from the taper's end when the record starts later, the
    /// signal's then over as many samples.
    #[test]
    fn equal_readings_compare_equal_lengths() {
        let dt = 0.5;
        // Unit velocity: |∫u dt| over m samples peaks at dt² m(m + 1)/2.
        let v = vec![1.0; 1000];
        let peak = |m: usize| dt * dt * (m * (m + 1)) as f64 / 2.0;
        let pair = |s: (usize, usize), n_min: usize| {
            equal_readings(&v, dt, s, (450, 560), n_min).map(|(c, n)| (c.value, n.value))
        };
        assert_eq!(pair((600, 800), 40), Some((peak(200), peak(200))));
        assert_eq!(pair((600, 800), 400), Some((peak(160), peak(160))));
        assert_eq!(pair((600, 650), 40), Some((peak(50), peak(110))));
        assert_eq!(pair((600, 600), 40), None);
    }

    /// The analogue high-pass: 0 at DC, −3 dB at the corner, 1 far above.
    #[test]
    fn high_pass_response() {
        assert_eq!(high_pass(0.0, 0.005).norm(), 0.0);
        assert!((high_pass(0.005, 0.005).norm() - SQRT_2.recip()).abs() < 1e-12);
        assert!((high_pass(1.0, 0.005).norm() - 1.0).abs() < 1e-8);
        assert_eq!(high_pass(0.3, 0.0), Complex64::new(1.0, 0.0));
    }

    /// A broadband velocity sensor: 120 s, 0.707 critical, 1.5·10⁹ counts
    /// per m/s (STS-2-like), normalised at 1 Hz.
    pub(crate) fn bb_paz() -> Paz {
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

    /// Ground displacement `u` (m) sampled from `start` for `secs`, recorded
    /// as velocity through `paz` (counts), in the frequency domain.
    pub(crate) fn record(u: &[f64], fs: f64, paz: &Paz) -> Vec<f32> {
        let n = u.len();
        let nfft = next_pow2(4 * n);
        let mut spec = rfft(u, nfft);
        for (k, c) in spec.iter_mut().enumerate() {
            let f = k as f64 * fs / nfft as f64;
            *c *= Complex64::new(0.0, 2.0 * PI * f) * paz.response(f);
        }
        irfft(&spec, nfft)[..n].iter().map(|v| *v as f32).collect()
    }

    /// The far-field P displacement (m) of a point source of moment `m0`
    /// released at a constant rate over `t_rup` s from `t_p`, at `r_m`
    /// metres, sampled at `fs` from `start` for `secs`.
    pub(crate) fn far_field(
        m0: f64,
        t_rup: f64,
        t_p: f64,
        r_m: f64,
        start: f64,
        secs: f64,
        fs: f64,
    ) -> Vec<f64> {
        (0..(secs * fs) as usize)
            .map(|i| {
                let t = start + i as f64 / fs;
                if t >= t_p && t < t_p + t_rup {
                    displacement_of_moment_rate(m0 / t_rup, r_m)
                } else {
                    0.0
                }
            })
            .collect()
    }

    pub(crate) fn vertical(
        cha: &str,
        start: f64,
        fs: f64,
        data: Vec<f32>,
        paz: Option<Paz>,
    ) -> Instrument3C {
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

    pub(crate) fn hypo(depth_km: f64) -> Hypocenter {
        Hypocenter {
            time: T0,
            lat: 0.0,
            lon: 0.0,
            depth_km,
        }
    }

    /// A site `delta_deg` away: P 400 s, S 720 s after the origin, no PP.
    pub(crate) fn site(instruments: &[Instrument3C], delta_deg: f64) -> TeleSite<'_> {
        TeleSite {
            station: StationId::new("XX", "A"),
            instruments,
            delta_deg,
            delta_km: delta_deg * geo::KM_PER_DEG,
            tp: Some(T0 + 400.0),
            ts: Some(T0 + 720.0),
            tpp: None,
        }
    }

    /// Ground displacement back from the counts (the response removal's
    /// round trip): a 10 s Hann pulse through the broadband sensor, its
    /// velocity restituted without the high-pass and integrated, is the
    /// pulse again within 1 % of its peak.
    #[test]
    fn response_removal_round_trip() {
        let fs = 20.0;
        let u: Vec<f64> = (0..(600.0 * fs) as usize)
            .map(|i| {
                let t = i as f64 / fs - 200.0;
                if (0.0..10.0).contains(&t) {
                    5e-6 * 0.5 * (1.0 - (2.0 * PI * t / 10.0).cos())
                } else {
                    0.0
                }
            })
            .collect();
        let counts: Vec<f64> = record(&u, fs, &bb_paz())
            .iter()
            .map(|v| f64::from(*v))
            .collect();
        let paz = bb_paz();
        let v = ground_velocity(
            &counts,
            fs,
            &|f| paz.response(f),
            GroundMotion::Velocity,
            0.0,
            20.0,
            (180.0 * fs) as usize,
        );
        let peak = u.iter().fold(0.0f64, |m, x| m.max(x.abs()));
        let mut d = 0.0;
        let mut worst = 0.0f64;
        // Integrated from 20 s before the pulse (displacement zero there).
        for i in (180.0 * fs) as usize..(260.0 * fs) as usize {
            d += v[i] / fs;
            worst = worst.max((d - u[i]).abs());
        }
        assert!(worst < 0.01 * peak, "{worst} vs {peak}");
    }

    /// A point source of known moment, its far-field P through the same
    /// constants: without the high-pass the measured |∫u dt| gives back M0
    /// (0.5 %), hence Mwp; with it, M0 times the analogue filter's
    /// `e^(−aT) sin(aT)/(aT)` for the 8 s rupture (0.5 %).
    #[test]
    fn a_point_source_gives_back_its_moment() {
        let fs = 20.0;
        let r_m = 50.0 * geo::KM_PER_DEG * 1e3;
        let (m0, t_rup) = (moment_of_mw(6.8), 8.0);
        let u = far_field(m0, t_rup, 400.0, r_m, 200.0, 400.0, fs);
        let paz = bb_paz();
        let counts: Vec<f64> = record(&u, fs, &paz).iter().map(|v| f64::from(*v)).collect();
        let peak_at = |hp: f64, secs: f64| {
            let v = ground_velocity(
                &counts,
                fs,
                &|f| paz.response(f),
                GroundMotion::Velocity,
                hp,
                20.0,
                ((400.0 - 5.0 - 200.0) * fs) as usize,
            );
            let s0 = ((400.0 - MWP_LEAD_S - 200.0) * fs) as usize;
            integral_peak(&v[s0..s0 + (secs * fs) as usize], 1.0 / fs).unwrap()
        };
        // Unfiltered, read just after the rupture (the band's slow
        // zero-phase edge would tilt a longer window by about 1 %).
        let flat = peak_at(0.0, MWP_LEAD_S + t_rup + 2.0);
        assert!(
            (moment_of_peak(flat.value, r_m) / m0 - 1.0).abs() < 5e-3,
            "{flat:?}"
        );
        let a = 2.0 * PI * MWP_HIGH_PASS_HZ / SQRT_2;
        let loss = (-a * t_rup).exp() * (a * t_rup).sin() / (a * t_rup);
        let filtered = peak_at(MWP_HIGH_PASS_HZ, MWP_WINDOW_S);
        let got = moment_of_peak(filtered.value, r_m) / m0;
        // The peak at the rupture's end, P + 8 s.
        assert!((filtered.index as f64 / fs - MWP_LEAD_S - t_rup).abs() < 0.2);
        assert!((got / loss - 1.0).abs() < 5e-3, "{got} vs {loss}");
        // And the other way: the Mwp of the flat reading is 6.8 less f(50°).
        let mwp = mwp_of(flat.value, 50.0, r_m / 1e3, 30.0);
        assert!(
            (mwp - (6.8 - distance_correction(50.0, 30.0))).abs() < 3e-3,
            "{mwp}"
        );
    }

    fn cfg() -> TeleConfig {
        TeleConfig::standard(TeleScale::Mwp)
    }

    /// The whole station measurement: a 6 s rupture of Mw 6.5 at 50°,
    /// 30 km deep, through the broadband sensor's poles and zeros, gives
    /// Mwp = 6.5 + the high-pass loss − f(50°); the network needs four
    /// stations.
    #[test]
    fn a_station_reads_mwp() {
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
            400.0,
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
        let one = measure_tele(TeleScale::Mwp, &[site(&inst, delta)], &hypo(30.0), &cfg());
        assert_eq!(one.stations.len(), 1, "{:?} {:?}", one.skipped, one.notes);
        let s = &one.stations[0];
        let a = 2.0 * PI * MWP_HIGH_PASS_HZ / SQRT_2;
        let loss = (-a * t_rup).exp() * (a * t_rup).sin() / (a * t_rup);
        let want = 6.5 + loss.log10() / 1.5 - distance_correction(delta, 30.0);
        assert!((s.value - want).abs() < 0.01, "{} vs {want}", s.value);
        assert!((s.period - t_rup).abs() < 0.3, "{s:?}");
        assert!((s.time - (T0 + 406.0)).abs() < 0.3, "{s:?}");
        assert_eq!(s.channel, "BHZ");
        assert!(s.snr.is_infinite() || s.snr > 100.0, "{s:?}");
        // One station is too few for the network value.
        assert!(one.value.is_nan() && one.n == 1);
        let d = one.diagnostic(true).unwrap();
        assert_eq!(
            (d.reason.as_str(), d.n_valid, d.min_stations),
            ("too_few_stations", 1, 4)
        );
        let four: Vec<TeleSite> = (0..4).map(|_| site(&inst, delta)).collect();
        let net = measure_tele(TeleScale::Mwp, &four, &hypo(30.0), &cfg());
        assert_eq!(net.n, 4);
        assert!((net.value - want).abs() < 0.01);
        let m = net.to_magnitude().unwrap();
        assert_eq!(m.mag_type, MagType::Mwp);
        assert_eq!(m.station_magnitudes[0].period, None);
        assert!(net.qualifier().is_some_and(|q| !q.is_flagged()));
    }

    /// The window: to 120 s after P, cut 5 s before S, 5 s before PP once
    /// that leaves 30 s; from 1 s before P; nothing without a P time.
    #[test]
    fn the_window() {
        let h = hypo(10.0);
        let w = |ts: Option<f64>, tpp: Option<f64>| {
            windows(TeleScale::Mwp, Some(T0 + 400.0), ts, tpp, 1e4, &h)
                .map(|(s, n)| (s.0 - T0, s.1 - T0, n.0 - T0, n.1 - T0))
        };
        assert_eq!(w(None, None), Ok((399.0, 520.0, 340.0, 395.0)));
        assert_eq!(
            w(Some(T0 + 480.0), None),
            Ok((399.0, 480.0 - S_GUARD_S, 340.0, 395.0))
        );
        assert_eq!(w(None, Some(T0 + 470.0)), Ok((399.0, 465.0, 340.0, 395.0)));
        // PP 20 s after P: the window keeps its 30 s.
        assert_eq!(w(None, Some(T0 + 420.0)), Ok((399.0, 430.0, 340.0, 395.0)));
        // … but never past S.
        assert_eq!(
            w(Some(T0 + 420.0), Some(T0 + 410.0)),
            Ok((399.0, 415.0, 340.0, 395.0))
        );
        assert_eq!(
            windows(TeleScale::Mwp, None, None, None, 1e4, &h),
            Err(SkipReason::NoPTime)
        );
    }

    /// Out of range, accelerometers, short-period bands, no response, short
    /// and late records, gaps, clipping and noise: each skipped with its
    /// reason, and the diagnostics say so.
    #[test]
    fn skips_and_diagnostics() {
        let fs = 20.0;
        let r_m = 50.0 * geo::KM_PER_DEG * 1e3;
        let u = far_field(
            moment_of_mw(6.5),
            6.0,
            T0 + 400.0,
            r_m,
            T0 + 250.0,
            400.0,
            fs,
        );
        let paz = bb_paz();
        let data = record(&u, fs, &paz);
        let good = [vertical(
            "BHZ",
            T0 + 250.0,
            fs,
            data.clone(),
            Some(paz.clone()),
        )];
        let one = |inst: &[Instrument3C], delta: f64| {
            measure_tele(TeleScale::Mwp, &[site(inst, delta)], &hypo(30.0), &cfg())
        };
        let reason = |r: &TeleResult| r.skipped.first().map(|s| s.reason.clone());
        // 4° and 106°: out of range.
        for delta in [4.0, 106.0] {
            let r = one(&good, delta);
            assert_eq!(reason(&r), Some(SkipReason::OutOfRange));
            let d = r.diagnostic(true).unwrap();
            assert_eq!(
                (d.mag_type.as_str(), d.reason.as_str(), d.detail.as_deref()),
                ("Mwp", "out_of_range", Some("5°–105°"))
            );
        }
        assert_eq!(one(&good, 50.0).stations.len(), 1);
        // Accelerometer; short-period sensor.
        let acc = [vertical(
            "HNZ",
            T0 + 250.0,
            fs,
            data.clone(),
            Some(paz.clone()),
        )];
        assert_eq!(
            reason(&one(&acc, 50.0)),
            Some(SkipReason::WrongBand("accelerometer".into()))
        );
        let sp = [vertical(
            "SHZ",
            T0 + 250.0,
            fs,
            data.clone(),
            Some(paz.clone()),
        )];
        let r = one(&sp, 50.0);
        assert_eq!(
            reason(&r),
            Some(SkipReason::WrongBand("short-period band".into()))
        );
        assert_eq!(r.diagnostic(true).unwrap().reason, "wrong_band");
        // No response.
        let mut no_resp = good.clone();
        if let Some(z) = no_resp[0].z.as_mut() {
            z.response = None;
        }
        assert_eq!(
            one(&no_resp, 50.0).diagnostic(true).unwrap().reason,
            "no_response"
        );
        // The record ends before the window: P + 120 s + the 20 s taper.
        let short = [vertical(
            "BHZ",
            T0 + 250.0,
            fs,
            data[..5000].to_vec(),
            Some(paz.clone()),
        )];
        let r = one(&short, 50.0);
        assert_eq!(
            reason(&r),
            Some(SkipReason::NoDataInWindow { need: T0 + 540.0 })
        );
        let d = r.diagnostic(true).unwrap();
        assert_eq!(
            (d.reason.as_str(), d.detail.as_deref()),
            ("no_data_in_window", Some("540"))
        );
        // A record starting after the noise window less the taper.
        let late = [vertical(
            "BHZ",
            T0 + 340.0,
            fs,
            data[1800..].to_vec(),
            Some(paz.clone()),
        )];
        let r = one(&late, 50.0);
        assert_eq!(
            reason(&r),
            Some(SkipReason::RecordStartsLate { need: T0 + 320.0 })
        );
        assert_eq!(r.diagnostic(true).unwrap().reason, "record_starts_late");
        // Gaps and clipping.
        let mut gappy = data.clone();
        gappy[4000] = f32::NAN;
        let inst = [vertical("BHZ", T0 + 250.0, fs, gappy, Some(paz.clone()))];
        assert_eq!(reason(&one(&inst, 50.0)), Some(SkipReason::Gaps(2)));
        let mut clipped = data.clone();
        clipped[3100] = 9e6;
        let inst = [vertical("BHZ", T0 + 250.0, fs, clipped, Some(paz.clone()))];
        let r = one(&inst, 50.0);
        assert_eq!(reason(&r), Some(SkipReason::Clipped));
        assert_eq!(r.diagnostic(true).unwrap().reason, "clipped");
        // A pulse as large in the noise window as after P.
        let noisy: Vec<f64> = u
            .iter()
            .enumerate()
            .map(|(i, x)| x + u.get(i + (60.0 * fs) as usize).copied().unwrap_or(0.0))
            .collect();
        let inst = [vertical(
            "BHZ",
            T0 + 250.0,
            fs,
            record(&noisy, fs, &paz),
            Some(paz),
        )];
        let r = one(&inst, 50.0);
        assert!(
            matches!(reason(&r), Some(SkipReason::LowSnr(x)) if x < 3.0),
            "{r:?}"
        );
        assert_eq!(r.diagnostic(true).unwrap().reason, "low_snr");
    }

    /// The record Mwp alone needs: P − 60 s noise − 20 s taper to P + 120 s
    /// + 20 s; from 5° to 105°, at any depth; nothing without a P time.
    #[test]
    fn required_span_of_mwp() {
        let only = MagnitudeConfig {
            mb: None,
            mb_bb: None,
            ms_20: None,
            ms_bb: None,
            mwpd: None,
            ..MagnitudeConfig::default()
        };
        let span = |deg: f64, tp: Option<f64>, depth: f64| {
            required_span(&hypo(depth), deg, deg * geo::KM_PER_DEG, tp, &only)
                .map(|(a, b)| (a - T0, b - T0))
        };
        assert_eq!(span(50.0, Some(T0 + 530.0), 30.0), Some((450.0, 670.0)));
        assert_eq!(span(5.0, Some(T0 + 75.0), 600.0), Some((-5.0, 215.0)));
        assert_eq!(span(105.0, Some(T0 + 840.0), 10.0), Some((760.0, 980.0)));
        assert_eq!(span(4.9, Some(T0 + 74.0), 30.0), None);
        assert_eq!(span(105.1, Some(T0 + 840.0), 30.0), None);
        assert_eq!(span(50.0, None, 30.0), None);
    }
}
