//! Synthetic W-phase records for tests outside this crate (the engine's
//! magnitude job), behind the `testkit` feature: a broadband sensor, the
//! station on a ring round a source on the equator, and the vertical record
//! of a moment tensor built from a set of Green's functions.

use std::f64::consts::PI;

use num_complex::Complex64;
use qn_core::{Paz, ResponseUnits};
use qn_dsp::{irfft, next_pow2, rfft};

use super::{WGreens, geographic_lat, stf};

/// An STS-2-like broadband seismometer: flat to velocity from 120 s, 1.5·10⁹
/// counts per m/s.
pub fn broadband_paz() -> Paz {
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

/// The geographic latitude and longitude of the point at geocentric
/// distance `deg` and azimuth `az` (degrees) from a source on the equator
/// at longitude 0.
pub fn ring_point(deg: f64, az: f64) -> (f64, f64) {
    let (d, a) = (deg.to_radians(), az.to_radians());
    let lat = (d.sin() * a.cos()).asin();
    let lon = (a.sin() * d.sin()).atan2(d.cos());
    (geographic_lat(lat.to_degrees()), lon.to_degrees())
}

/// The vertical record (counts through `paz`, a velocity sensor) at `fs` Hz
/// for `secs` from the origin of tensor `mt` (`[Mrr … Mtp]`, N·m) whose
/// moment rate is a triangle of half duration `tau` centred `tau` after the
/// origin, at azimuth `az` and back azimuth `back_az` from the source:
/// `gf` combined, the motion over its last tenth tapered away (so the
/// band-limited interpolation to `fs` does not ring), plus `noise` m of
/// deterministic long-period noise (RMS about `noise`).
#[allow(clippy::too_many_arguments)]
pub fn vertical_counts(
    gf: &WGreens,
    mt: [f64; 6],
    tau: f64,
    az: f64,
    back_az: f64,
    fs: f64,
    secs: f64,
    paz: &Paz,
    noise: f64,
) -> Vec<f32> {
    let syn = gf.synthetic(mt, az, back_az);
    let dt = gf.key.dt_s();
    let l = gf.len();
    let m = next_pow2(4 * l);
    let mut spec = rfft(&syn[0], m);
    for (k, v) in spec.iter_mut().enumerate() {
        *v *= stf(k as f64 / (m as f64 * dt), tau, tau);
    }
    let mut u = irfft(&spec, m);
    u.truncate(l);
    let end = l as f64 * dt;
    let q0 = 0.9 * end;
    for (i, v) in u.iter_mut().enumerate() {
        let t = i as f64 * dt;
        if t > q0 {
            *v *= 0.5 * (1.0 + (PI * (t - q0) / (end - q0)).cos());
        }
    }
    // Interpolated to fs (whole multiples of 1/dt only).
    let up = (fs * dt).round().max(1.0) as usize;
    let big = m * up;
    let spec = rfft(&u, m);
    let mut fine = vec![Complex64::new(0.0, 0.0); big / 2 + 1];
    for (k, v) in spec.iter().enumerate() {
        fine[k] = v * up as f64;
    }
    let mut x = irfft(&fine, big);
    let n = ((secs * fs) as usize).min(x.len());
    x.truncate(n);
    if noise > 0.0 {
        let a = noise * (2.0f64 / 7.0).sqrt();
        for (i, v) in x.iter_mut().enumerate() {
            let t = i as f64 / fs;
            *v += (1..=7)
                .map(|j| {
                    let f = 0.002 * j as f64;
                    a * (2.0 * PI * f * t + 1.3 * j as f64).sin()
                })
                .sum::<f64>();
        }
    }
    record(&x, fs, paz)
}

/// Ground displacement `u` (m, sampled at `fs`) as counts through `paz`, a
/// velocity sensor: differentiated and recorded in the frequency domain.
pub fn record(u: &[f64], fs: f64, paz: &Paz) -> Vec<f32> {
    let n = u.len();
    let nfft = next_pow2(4 * n.max(1));
    let mut spec = rfft(u, nfft);
    for (k, c) in spec.iter_mut().enumerate() {
        let f = k as f64 * fs / nfft as f64;
        *c *= Complex64::new(0.0, 2.0 * PI * f) * paz.response(f);
    }
    irfft(&spec, nfft)[..n].iter().map(|v| *v as f32).collect()
}
