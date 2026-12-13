//! Instrument response: removal and simulation in the frequency domain
//! (ObsPy's `remove_response` conventions, and gdms-eq's band-limited
//! variant), scalar-sensitivity correction, and conversions between
//! displacement, velocity and acceleration.

use crate::calculus::{cumulative_trapezoid, differentiate};
use crate::detrend::{demean, detrend_linear};
use crate::error::{DspError, Result, check_rate, invalid};
use crate::spectrum::{irfft, next_pow2, rfft};
use crate::window::{cosine_taper, taper_seconds};
use num_complex::Complex64;
use qn_core::{Paz, ResponseUnits};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// A kind of ground motion: what a sensor responds to or what a corrected
/// trace is in (m, m/s, m/s²).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GroundMotion {
    /// m.
    Displacement,
    /// m/s.
    Velocity,
    /// m/s².
    Acceleration,
}

impl GroundMotion {
    /// The motion a response's input units describe; [`DspError::UnsupportedUnits`]
    /// for anything else (e.g. pressure, volts).
    pub fn from_units(u: &ResponseUnits) -> Result<Self> {
        match u {
            ResponseUnits::Displacement => Ok(Self::Displacement),
            ResponseUnits::Velocity => Ok(Self::Velocity),
            ResponseUnits::Acceleration => Ok(Self::Acceleration),
            ResponseUnits::Other(s) => Err(DspError::UnsupportedUnits(s.clone())),
        }
    }

    /// The number of time derivatives of displacement: 0, 1 or 2.
    pub fn power_of_s(self) -> i32 {
        match self {
            Self::Displacement => 0,
            Self::Velocity => 1,
            Self::Acceleration => 2,
        }
    }
}

/// `s^k` for integer `k` (negative powers divide; `0^-k` gives ∞/NaN as IEEE).
fn s_pow(s: Complex64, k: i32) -> Complex64 {
    let one = Complex64::new(1.0, 0.0);
    match k {
        0 => one,
        k if k > 0 => (0..k).fold(one, |a, _| a * s),
        k => (0..-k).fold(one, |a, _| a / s),
    }
}

/// gdms-eq's `cosBand`, the value at `f` of ObsPy's `cosine_sac_taper` over
/// `pre_filt = [f1, f2, f3, f4]` Hz: 0 outside `(f1, f4)`, a rising half
/// cosine on `[f1, f2]`, 1 on `[f2, f3]`, a falling one on `[f3, f4]`.
pub fn cos_band(f: f64, p: [f64; 4]) -> f64 {
    if f <= p[0] || f >= p[3] {
        0.0
    } else if f < p[1] {
        0.5 * (1.0 - (PI * (f - p[0]) / (p[1] - p[0])).cos())
    } else if f <= p[2] {
        1.0
    } else {
        0.5 * (1.0 + (PI * (f - p[2]) / (p[3] - p[2])).cos())
    }
}

fn check_pre_filt(p: [f64; 4]) -> Result<()> {
    let ok = p.iter().all(|v| v.is_finite())
        && p[0] >= 0.0
        && p[0] < p[1]
        && p[1] <= p[2]
        && p[2] < p[3];
    if ok {
        Ok(())
    } else {
        Err(invalid(
            "pre_filt",
            format!("{p:?} must be finite with 0 <= f1 < f2 <= f3 < f4"),
        ))
    }
}

/// Inverts a response spectrum in place with a water level, as ObsPy
/// `invert_spectrum(spec, wlev)`: values whose magnitude is below
/// `max|spec| · 10^(−wlev/20)` are raised to that magnitude (keeping their
/// phase) before `1/spec`; zeros stay zero.
pub fn invert_spectrum_water_level(spec: &mut [Complex64], water_level_db: f64) {
    let max = spec.iter().map(|c| c.norm_sqr()).fold(0.0, f64::max).sqrt();
    let swamp = max * 10f64.powf(-water_level_db / 20.0);
    for c in spec.iter_mut() {
        let a = c.norm();
        if a == 0.0 {
            *c = Complex64::new(0.0, 0.0);
            continue;
        }
        if a < swamp {
            *c *= swamp / a;
        }
        *c = 1.0 / *c;
    }
}

/// Options for [`remove_response`] and [`simulate`], ObsPy's
/// `Trace.remove_response` keywords.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoveResponseOptions {
    /// The ground motion to output.
    pub output: GroundMotion,
    /// Water level in dB below the response's maximum (`None`: plain
    /// division, the DC bin zeroed).
    pub water_level_db: Option<f64>,
    /// Cosine band `[f1, f2, f3, f4]` Hz applied to the spectrum.
    pub pre_filt: Option<[f64; 4]>,
    /// Remove the mean first.
    pub zero_mean: bool,
    /// Fraction of the record covered by the SAC-style cosine taper (both
    /// ends together); `None`: no taper.
    pub taper_fraction: Option<f64>,
}

impl Default for RemoveResponseOptions {
    /// ObsPy's defaults: velocity, water level 60 dB, no pre-filter, zero
    /// mean, 5 % taper.
    fn default() -> Self {
        Self {
            output: GroundMotion::Velocity,
            water_level_db: Some(60.0),
            pre_filt: None,
            zero_mean: true,
            taper_fraction: Some(0.05),
        }
    }
}

/// ObsPy `util._npts2nfft`: `2·npts` (rounded up to even), bumped above 5000
/// to a length whose largest prime factor is below 500.
pub fn npts2nfft(npts: usize) -> usize {
    let mut nfft = if !npts.is_multiple_of(2) {
        2 * (npts + 1)
    } else {
        2 * npts
    };
    let good = |mut x: usize| {
        let mut f = 2;
        let mut largest = 1;
        while f * f <= x {
            while x.is_multiple_of(f) {
                largest = largest.max(f);
                x /= f;
            }
            f += 1;
        }
        largest.max(x) < 500
    };
    if nfft > 5000 && !good(nfft) {
        nfft = (1..=10)
            .map(|i| nfft + 2 * i)
            .find(|&t| good(t))
            .unwrap_or_else(|| next_pow2(nfft));
    }
    nfft
}

/// The shared path of [`remove_response`] and [`simulate`]: time-domain
/// preparation, division by the response converted to `opts.output`, an
/// optional extra factor per frequency, inverse transform.
fn deconvolve(
    x: &[f64],
    fs: f64,
    paz: &Paz,
    opts: &RemoveResponseOptions,
    extra: Option<&dyn Fn(f64) -> Complex64>,
) -> Result<Vec<f64>> {
    check_rate("fs", fs)?;
    if x.is_empty() {
        return Err(DspError::EmptyInput);
    }
    if x.iter().any(|v| !v.is_finite()) {
        return Err(invalid("x", "contains non-finite samples (gaps)"));
    }
    if let Some(p) = opts.pre_filt {
        check_pre_filt(p)?;
    }
    if let Some(t) = opts.taper_fraction
        && !(t.is_finite() && (0.0..=1.0).contains(&t))
    {
        return Err(invalid("taper_fraction", format!("{t} must be in [0, 1]")));
    }
    if !paz.sensitivity.is_finite() || paz.sensitivity == 0.0 {
        return Err(invalid(
            "paz.sensitivity",
            format!("{} must be finite and non-zero", paz.sensitivity),
        ));
    }
    let input = GroundMotion::from_units(&paz.input_units)?;
    let npts = x.len();
    let mut data = x.to_vec();
    if opts.zero_mean {
        demean(&mut data);
    }
    if let Some(t) = opts.taper_fraction {
        let w = cosine_taper(npts, t, false, true);
        data.iter_mut().zip(&w).for_each(|(v, w)| *v *= w);
    }
    let nfft = npts2nfft(npts);
    let mut spec = rfft(&data, nfft);
    let nb = spec.len();
    let fy = fs / 2.0;
    let freq = |k: usize| {
        if nb > 1 {
            fy * k as f64 / (nb - 1) as f64
        } else {
            0.0
        }
    };
    if let Some(p) = opts.pre_filt {
        for (k, c) in spec.iter_mut().enumerate() {
            *c *= cos_band_inclusive(freq(k), p);
        }
    }
    // Response in counts per output unit: H_in · s^(p_in − p_out).
    let dk = input.power_of_s() - opts.output.power_of_s();
    let mut resp: Vec<Complex64> = (0..nb)
        .map(|k| {
            let f = freq(k);
            let r = paz.response(f) * s_pow(Complex64::new(0.0, 2.0 * PI * f), dk);
            if r.re.is_finite() && r.im.is_finite() {
                r
            } else {
                Complex64::new(0.0, 0.0)
            }
        })
        .collect();
    match opts.water_level_db {
        Some(wl) => invert_spectrum_water_level(&mut resp, wl),
        None => {
            resp[0] = Complex64::new(0.0, 0.0);
            for r in resp.iter_mut().skip(1) {
                *r = if r.norm() > 0.0 {
                    1.0 / *r
                } else {
                    Complex64::new(0.0, 0.0)
                };
            }
        }
    }
    for (k, (c, r)) in spec.iter_mut().zip(&resp).enumerate() {
        *c *= r;
        if let Some(e) = extra {
            *c *= e(freq(k));
        }
    }
    if let Some(last) = spec.last_mut() {
        *last = Complex64::new(last.norm(), 0.0);
    }
    let mut out = irfft(&spec, nfft);
    out.truncate(npts);
    Ok(out)
}

/// ObsPy's `cosine_sac_taper` value (closed intervals at the corners).
fn cos_band_inclusive(f: f64, p: [f64; 4]) -> f64 {
    if p[0] <= f && f <= p[1] {
        0.5 * (1.0 - (PI * (f - p[0]) / (p[1] - p[0])).cos())
    } else if p[1] < f && f < p[2] {
        1.0
    } else if p[2] <= f && f <= p[3] {
        0.5 * (1.0 + (PI * (f - p[2]) / (p[3] - p[2])).cos())
    } else {
        0.0
    }
}

/// Removes an instrument response given as poles and zeros, converting
/// counts to `opts.output` (m, m/s or m/s²) — ObsPy
/// `Trace.remove_response(output, water_level, pre_filt, zero_mean, taper,
/// taper_fraction)` for a response of one PAZ stage with overall
/// sensitivity `paz.sensitivity`:
///
/// 1. demean; SAC cosine taper over `taper_fraction` (ObsPy `cosine_taper(n,
///    p, sactaper=True, halfcosine=False)`);
/// 2. real FFT of [`npts2nfft`] points; frequencies `k·(fs/2)/(nfft/2)`;
/// 3. times the pre-filter band; divided by `paz.response(f)·(2πif)^(p_in −
///    p_out)` inverted with the water level (bins where that is not finite,
///    e.g. 0 Hz to a higher derivative, count as zero);
/// 4. the Nyquist bin replaced by its magnitude (as ObsPy does); inverse
///    FFT, first `npts` samples.
///
/// Errors on empty or non-finite input (split gaps first), a bad rate,
/// unsupported input units, a zero sensitivity, or a malformed
/// `pre_filt`/`taper_fraction`.
pub fn remove_response(
    x: &[f64],
    fs: f64,
    paz: &Paz,
    opts: &RemoveResponseOptions,
) -> Result<Vec<f64>> {
    deconvolve(x, fs, paz, opts, None)
}

/// Replaces one instrument by another: removes `paz_remove` as
/// [`remove_response`] does with `opts.output` set to `paz_simulate`'s input
/// motion, then multiplies by `paz_simulate.response(f)` in the same pass.
/// The output is in `paz_simulate`'s output units (e.g. a Wood-Anderson
/// trace in m with [`crate::wood_anderson_paz`]).
pub fn simulate(
    x: &[f64],
    fs: f64,
    paz_remove: &Paz,
    paz_simulate: &Paz,
    opts: &RemoveResponseOptions,
) -> Result<Vec<f64>> {
    let output = GroundMotion::from_units(&paz_simulate.input_units)?;
    let o = RemoveResponseOptions {
        output,
        ..opts.clone()
    };
    let sim = |f: f64| paz_simulate.response(f);
    deconvolve(x, fs, paz_remove, &o, Some(&sim))
}

/// gdms-eq `dsp.RemoveResponse`, generalised to any input and output
/// motion: the record is linearly detrended, tapered `taper_s` seconds at
/// each end ([`taper_seconds`]), zero-padded to the next power of two `≥ 2n`,
/// transformed, divided by `response(f)` (counts per `input` unit) inside the
/// cosine band `pre_filt` and zero outside it, integrated or differentiated
/// by powers of `2πif` from `input` to `output`, and transformed back.
///
/// Errors on empty or non-finite input, a bad rate or a malformed
/// `pre_filt` (which must start at ≥ 0 Hz so the DC bin is zeroed).
pub fn remove_response_band(
    x: &[f64],
    fs: f64,
    response: impl Fn(f64) -> Complex64,
    input: GroundMotion,
    output: GroundMotion,
    pre_filt: [f64; 4],
    taper_s: f64,
) -> Result<Vec<f64>> {
    check_rate("fs", fs)?;
    check_pre_filt(pre_filt)?;
    if x.is_empty() {
        return Err(DspError::EmptyInput);
    }
    if x.iter().any(|v| !v.is_finite()) {
        return Err(invalid("x", "contains non-finite samples (gaps)"));
    }
    let n = x.len();
    let m = next_pow2(2 * n);
    let mut y = x.to_vec();
    detrend_linear(&mut y);
    taper_seconds(&mut y, fs, taper_s);
    let mut spec = rfft(&y, m);
    let steps = input.power_of_s() - output.power_of_s();
    for (k, c) in spec.iter_mut().enumerate() {
        let f = k as f64 * fs / m as f64;
        let b = cos_band(f, pre_filt);
        if b == 0.0 {
            *c = Complex64::new(0.0, 0.0);
            continue;
        }
        let s = Complex64::new(0.0, 2.0 * PI * f);
        let mut v = *c / response(f) * b;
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
    Ok(out)
}

/// Converts counts to ground units with a scalar sensitivity (counts per
/// unit), in place — valid inside the flat passband of the instrument.
/// Errors when `sensitivity` is zero or not finite (`x` unchanged).
pub fn remove_sensitivity(x: &mut [f64], sensitivity: f64) -> Result<()> {
    if !sensitivity.is_finite() || sensitivity == 0.0 {
        return Err(invalid(
            "sensitivity",
            format!("{sensitivity} must be finite and non-zero"),
        ));
    }
    let inv = 1.0 / sensitivity;
    x.iter_mut().for_each(|v| *v *= inv);
    Ok(())
}

/// Converts between displacement, velocity and acceleration in the time
/// domain: [`cumulative_trapezoid`] per integration, [`differentiate`] per
/// derivative (`dt` = sample interval). No baseline handling: detrend or
/// high-pass around it as needed.
pub fn convert_motion(x: &[f64], dt: f64, from: GroundMotion, to: GroundMotion) -> Vec<f64> {
    let mut y = x.to_vec();
    let d = from.power_of_s() - to.power_of_s();
    for _ in 0..d.max(0) {
        y = cumulative_trapezoid(&y, dt);
    }
    for _ in 0..(-d).max(0) {
        y = differentiate(&y, dt);
    }
    y
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_paz(units: ResponseUnits) -> Paz {
        Paz {
            zeros: vec![],
            poles: vec![],
            normalization: 1.0,
            normalization_freq: 1.0,
            sensitivity: 1000.0,
            sensitivity_freq: 1.0,
            input_units: units,
            hertz: false,
        }
    }

    #[test]
    fn motion_units() {
        assert_eq!(
            GroundMotion::from_units(&ResponseUnits::Velocity).unwrap(),
            GroundMotion::Velocity
        );
        assert_eq!(
            GroundMotion::from_units(&ResponseUnits::Displacement)
                .unwrap()
                .power_of_s(),
            0
        );
        assert_eq!(
            GroundMotion::from_units(&ResponseUnits::Acceleration)
                .unwrap()
                .power_of_s(),
            2
        );
        assert!(matches!(
            GroundMotion::from_units(&ResponseUnits::Other("PA".into())),
            Err(DspError::UnsupportedUnits(_))
        ));
        assert_eq!(
            s_pow(Complex64::new(0.0, 2.0), -1),
            Complex64::new(0.0, -0.5)
        );
    }

    #[test]
    fn cos_band_shape() {
        let p = [1.0, 2.0, 8.0, 10.0];
        assert_eq!(cos_band(0.5, p), 0.0);
        assert_eq!(cos_band(1.0, p), 0.0);
        assert!((cos_band(1.5, p) - 0.5).abs() < 1e-15);
        assert_eq!(cos_band(5.0, p), 1.0);
        assert!((cos_band(9.0, p) - 0.5).abs() < 1e-15);
        assert_eq!(cos_band(10.0, p), 0.0);
        for f in [0.0, 1.0, 1.3, 2.0, 5.0, 8.0, 9.7, 10.0, 11.0] {
            assert!((cos_band(f, p) - cos_band_inclusive(f, p)).abs() < 1e-15);
        }
    }

    #[test]
    fn water_level_inversion() {
        let mut s = vec![
            Complex64::new(0.0, 0.0),
            Complex64::new(100.0, 0.0),
            Complex64::new(0.0, 0.01),
        ];
        invert_spectrum_water_level(&mut s, 20.0); // level 10
        assert_eq!(s[0], Complex64::new(0.0, 0.0));
        assert!((s[1] - Complex64::new(0.01, 0.0)).norm() < 1e-15);
        assert!((s[2] - Complex64::new(0.0, -0.1)).norm() < 1e-15);
    }

    #[test]
    fn nfft_rules() {
        assert_eq!(npts2nfft(100), 200);
        assert_eq!(npts2nfft(101), 204);
        // 2·2503 = 5006 = 2·2503 (prime) → bumped to a smooth length.
        let n = npts2nfft(2503);
        assert!(n > 5006 && n <= 5026 && n.is_multiple_of(2));
    }

    #[test]
    fn flat_response_is_a_scale() {
        let x: Vec<f64> = (0..500).map(|i| 1000.0 * (i as f64 * 0.2).sin()).collect();
        let opts = RemoveResponseOptions {
            water_level_db: None,
            taper_fraction: None,
            zero_mean: false,
            ..Default::default()
        };
        let y = remove_response(&x, 50.0, &flat_paz(ResponseUnits::Velocity), &opts).unwrap();
        for i in 0..500 {
            assert!(
                (y[i] - x[i] / 1000.0).abs() < 1e-3,
                "{i}: {} vs {}",
                y[i],
                x[i] / 1000.0
            );
        }
        let mut z = x.clone();
        remove_sensitivity(&mut z, 1000.0).unwrap();
        assert!((z[7] - x[7] / 1000.0).abs() < 1e-15);
        assert!(remove_sensitivity(&mut z, 0.0).is_err());
        assert!(remove_sensitivity(&mut z, f64::NAN).is_err());
    }

    #[test]
    fn remove_response_errors() {
        let p = flat_paz(ResponseUnits::Velocity);
        let o = RemoveResponseOptions::default();
        assert_eq!(
            remove_response(&[], 100.0, &p, &o),
            Err(DspError::EmptyInput)
        );
        assert!(remove_response(&[1.0, f64::NAN], 100.0, &p, &o).is_err());
        assert!(remove_response(&[1.0; 10], 0.0, &p, &o).is_err());
        let bad = RemoveResponseOptions {
            pre_filt: Some([2.0, 1.0, 3.0, 4.0]),
            ..o.clone()
        };
        assert!(remove_response(&[1.0; 10], 100.0, &p, &bad).is_err());
        let bad = RemoveResponseOptions {
            taper_fraction: Some(2.0),
            ..o.clone()
        };
        assert!(remove_response(&[1.0; 10], 100.0, &p, &bad).is_err());
        let other = flat_paz(ResponseUnits::Other("V".into()));
        assert!(matches!(
            remove_response(&[1.0; 10], 100.0, &other, &o),
            Err(DspError::UnsupportedUnits(_))
        ));
        let zero = Paz {
            sensitivity: 0.0,
            ..p.clone()
        };
        assert!(remove_response(&[1.0; 10], 100.0, &zero, &o).is_err());
        assert!(
            remove_response_band(
                &[],
                100.0,
                |_| Complex64::new(1.0, 0.0),
                GroundMotion::Velocity,
                GroundMotion::Displacement,
                [0.1, 0.2, 10.0, 20.0],
                1.0
            )
            .is_err()
        );
        assert!(
            remove_response_band(
                &[1.0],
                100.0,
                |_| Complex64::new(1.0, 0.0),
                GroundMotion::Velocity,
                GroundMotion::Displacement,
                [-0.1, 0.2, 10.0, 20.0],
                1.0
            )
            .is_err()
        );
    }

    #[test]
    fn band_removal_integrates_a_sinusoid() {
        // Velocity A·cos(ωt) at 2 Hz → displacement (A/ω)·sin(ωt), mid-record.
        let fs = 100.0;
        let w = 2.0 * PI * 2.0;
        let x: Vec<f64> = (0..4000)
            .map(|i| 500.0 * (w * i as f64 / fs).cos())
            .collect();
        let d = remove_response_band(
            &x,
            fs,
            |_| Complex64::new(500.0, 0.0),
            GroundMotion::Velocity,
            GroundMotion::Displacement,
            [0.2, 0.5, 20.0, 30.0],
            2.0,
        )
        .unwrap();
        for (i, v) in d.iter().enumerate().take(3000).skip(1000) {
            let want = (w * i as f64 / fs).sin() / w;
            assert!((v - want).abs() < 1e-3 / w, "{i}");
        }
        // And back up to acceleration: −A·ω·sin.
        let a = remove_response_band(
            &x,
            fs,
            |_| Complex64::new(500.0, 0.0),
            GroundMotion::Velocity,
            GroundMotion::Acceleration,
            [0.2, 0.5, 20.0, 30.0],
            2.0,
        )
        .unwrap();
        for (i, v) in a.iter().enumerate().take(3000).skip(1000) {
            let want = -w * (w * i as f64 / fs).sin();
            assert!((v - want).abs() < 1e-2 * w, "{i}");
        }
    }

    #[test]
    fn convert_motion_round_trip() {
        let dt = 0.01;
        let x: Vec<f64> = (0..500).map(|i| (i as f64 * dt * 2.0).sin()).collect();
        let v = convert_motion(
            &x,
            dt,
            GroundMotion::Displacement,
            GroundMotion::Acceleration,
        );
        let back = convert_motion(&v, dt, GroundMotion::Acceleration, GroundMotion::Velocity);
        let d1 = differentiate(&x, dt);
        for i in 5..495 {
            assert!((back[i] - (d1[i] - d1[0])).abs() < 1e-2);
        }
        assert_eq!(
            convert_motion(&x, dt, GroundMotion::Velocity, GroundMotion::Velocity),
            x
        );
    }
}
