//! The teleseismic scales on stationary noise and on a clear P: noise
//! alone gives no network mb, mB_BB, Ms_20, Ms_BB, Mwp or Mwpd and almost
//! never a station reading; an event whose P stands out still reads.
//!
//! Twelve broadband stations 5°–104° from a shallow focus, each with a 20 Hz
//! vertical (the body waves) and a 1 Hz one (the surface waves) through an
//! STS-2-like sensor, record noise only, white or red (a microseism and a
//! long-period drift over a white floor), several realisations of each.
//! Before the equal-length noise windows and the P-visibility gate (the
//! `teleseismic` module doc), the |∫u dt| of 121 s of noise read about
//! (121/55)^1.5 ≈ 3.3 times that of the 55 s noise window and Mwp passed
//! about half the stations; the 1000–2000 s surface-wave windows against
//! 55 s of noise let some Ms_BB readings pass too.
//!
//! The travel times are rough (P `13.6Δ − 0.057Δ²` s, S 1.8 times that):
//! the windows only need to sit where the scales look.

use std::f64::consts::PI;

use num_complex::Complex64;
use qn_core::{Hypocenter, Nslc, Paz, ResponseUnits, StationId, Trace, geo};
use qn_dsp::{irfft, next_pow2, rfft};
use qn_magnitude::mwp::{MWP_DENSITY_KG_M3, MWP_P_VELOCITY_M_S, MWP_RADIATION};
use qn_magnitude::teleseismic::{SURFACE_SLOW_KM_S, SURFACE_TAIL_S};
use qn_magnitude::{
    ChannelResponse, Component, Instrument3C, SkipReason, TeleConfig, TeleResult, TeleScale,
    TeleSite, measure_tele, moment_of_mw,
};

const T0: f64 = 1_000_000.0;
const DISTANCES: [f64; 12] = [
    5.0, 14.0, 23.0, 32.0, 41.0, 50.0, 59.0, 68.0, 77.0, 86.0, 95.0, 104.0,
];
const BODY: [TeleScale; 4] = [
    TeleScale::Mb,
    TeleScale::MbBb,
    TeleScale::Mwp,
    TeleScale::Mwpd,
];
const SURFACE: [TeleScale; 2] = [TeleScale::Ms20, TeleScale::MsBb];
/// Noise realisations of each kind.
const REALISATIONS: u64 = 6;

/// SplitMix64, and Gaussian samples from it (Box–Muller).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform in (0, 1).
    fn uniform(&mut self) -> f64 {
        ((self.next() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    fn gauss(&mut self) -> f64 {
        (-2.0 * self.uniform().ln()).sqrt() * (2.0 * PI * self.uniform()).cos()
    }
}

#[derive(Clone, Copy, Debug)]
enum Noise {
    White,
    Red,
}

/// `x` scaled to an rms of `rms`.
fn scaled(mut x: Vec<f64>, rms: f64) -> Vec<f64> {
    let r = (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt();
    x.iter_mut().for_each(|v| *v *= rms / r);
    x
}

/// `n` samples at `fs` of a microseism: white noise through a Gaussian
/// band about 6 s (σ 0.04 Hz), filtered over a power-of-two length in the
/// frequency domain (circularly, so stationary to the ends).
fn microseism(n: usize, fs: f64, rng: &mut Rng) -> Vec<f64> {
    let m = next_pow2(n);
    let white: Vec<f64> = (0..m).map(|_| rng.gauss()).collect();
    let mut spec = rfft(&white, m);
    for (k, c) in spec.iter_mut().enumerate() {
        let f = k as f64 * fs / m as f64;
        *c *= (-0.5 * ((f - 1.0 / 6.0) / 0.04).powi(2)).exp();
    }
    irfft(&spec, m)[..n].to_vec()
}

/// `n` samples at `fs` of white noise through a one-pole low-pass at `fc`
/// Hz (an AR(1) process, past its start-up): red above `fc`.
fn drift(n: usize, fs: f64, fc: f64, rng: &mut Rng) -> Vec<f64> {
    let a = (-2.0 * PI * fc / fs).exp();
    let burn = (10.0 / (2.0 * PI * fc) * fs) as usize;
    let mut y = 0.0;
    let mut out = Vec::with_capacity(n);
    for i in 0..burn + n {
        y = a * y + rng.gauss();
        if i >= burn {
            out.push(y);
        }
    }
    out
}

/// `n` samples at `fs` of stationary noise, counts of the sensor's
/// 1.5·10⁹ per m/s: white, rms 30 counts (20 nm/s); red, that floor plus a
/// microseism (6 s) of rms 300 counts (0.2 μm/s, about 0.2 μm) and a
/// drift (corner 0.01 Hz) of rms 10 counts (0.1 μm at 100 s).
fn noise(kind: Noise, n: usize, fs: f64, rng: &mut Rng) -> Vec<f64> {
    let mut x = scaled((0..n).map(|_| rng.gauss()).collect(), 30.0);
    if let Noise::Red = kind {
        let micro = scaled(microseism(n, fs, rng), 300.0);
        let slow = scaled(drift(n, fs, 0.01, rng), 10.0);
        for ((v, m), s) in x.iter_mut().zip(micro).zip(slow) {
            *v += m + s;
        }
    }
    x
}

/// A broadband velocity sensor: 120 s, 0.707 critical, 1.5·10⁹ counts per
/// m/s (STS-2-like), normalised at 1 Hz.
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

/// Ground displacement `u` (m, sampled at `fs`) as the sensor's counts.
fn recorded(u: &[f64], fs: f64, paz: &Paz) -> Vec<f64> {
    let n = u.len();
    let nfft = next_pow2(4 * n);
    let mut spec = rfft(u, nfft);
    for (k, c) in spec.iter_mut().enumerate() {
        let f = k as f64 * fs / nfft as f64;
        *c *= Complex64::new(0.0, 2.0 * PI * f) * paz.response(f);
    }
    irfft(&spec, nfft)[..n].to_vec()
}

/// P and S, s after the origin, `delta` degrees away.
fn times(delta: f64) -> (f64, f64) {
    let tp = 13.6 * delta - 0.057 * delta * delta;
    (tp, 1.8 * tp)
}

fn hypo() -> Hypocenter {
    Hypocenter {
        time: T0,
        lat: 0.0,
        lon: 0.0,
        depth_km: 10.0,
    }
}

fn vertical(sta: &str, cha: &str, start: f64, fs: f64, data: Vec<f64>) -> Instrument3C {
    let paz = bb_paz();
    Instrument3C {
        id: format!("XX.{sta}..{}", &cha[..2]),
        borehole: false,
        z: Some(Component {
            trace: Trace::new(
                Nslc::new("XX", sta, "", cha),
                start,
                fs,
                data.iter().map(|v| *v as f32).collect(),
            ),
            response: Some(ChannelResponse {
                sensitivity: paz.sensitivity,
                units: ResponseUnits::Velocity,
                paz: Some(paz),
            }),
        }),
        n: None,
        e: None,
    }
}

/// One station's records: a 20 Hz vertical from 420 s before P to 60 s
/// past S (and P + 130 s), and a 1 Hz one reaching back from the end of
/// the surface waves twice their window's length before P. `event`, if
/// any, adds ground displacement (m) at an epoch.
struct Station {
    name: String,
    delta: f64,
    body: [Instrument3C; 1],
    surface: [Instrument3C; 1],
}

fn station(
    i: usize,
    kind: Noise,
    rng: &mut Rng,
    event: Option<&dyn Fn(f64, f64) -> f64>,
) -> Station {
    let delta = DISTANCES[i];
    let name = format!("S{i:02}");
    let (tp, ts) = times(delta);
    let make = |fs: f64, from: f64, to: f64, rng: &mut Rng| {
        let n = ((to - from) * fs) as usize;
        let mut x = noise(kind, n, fs, rng);
        if let Some(u) = event {
            let d: Vec<f64> = (0..n).map(|k| u(delta, from + k as f64 / fs)).collect();
            for (v, c) in x.iter_mut().zip(recorded(&d, fs, &bb_paz())) {
                *v += c;
            }
        }
        x
    };
    let (b0, b1) = (T0 + tp - 420.0, T0 + ts.max(tp + 130.0) + 60.0);
    let body = make(20.0, b0, b1, rng);
    let km = delta * geo::KM_PER_DEG;
    let end = T0 + km / SURFACE_SLOW_KM_S + SURFACE_TAIL_S;
    let (s0, s1) = (T0 + tp - 2.0 * (end - T0 - tp) - 60.0, end + 60.0);
    let surface = make(1.0, s0, s1, rng);
    Station {
        body: [vertical(&name, "BHZ", b0, 20.0, body)],
        surface: [vertical(&name, "LHZ", s0, 1.0, surface)],
        name,
        delta,
    }
}

fn sites<'a>(stations: &'a [Station], surface: bool) -> Vec<TeleSite<'a>> {
    stations
        .iter()
        .map(|s| {
            let (tp, ts) = times(s.delta);
            TeleSite {
                station: StationId::new("XX", &s.name),
                instruments: if surface { &s.surface } else { &s.body },
                delta_deg: s.delta,
                delta_km: s.delta * geo::KM_PER_DEG,
                tp: Some(T0 + tp),
                ts: Some(T0 + ts),
                tpp: None,
            }
        })
        .collect()
}

fn measure(scale: TeleScale, stations: &[Station]) -> TeleResult {
    let sites = sites(stations, scale.is_surface_wave());
    measure_tele(scale, &sites, &hypo(), &TeleConfig::standard(scale))
}

/// The stations a scale measured (in range): its readings and the skips
/// for anything but the distance.
fn in_range(r: &TeleResult) -> usize {
    r.stations.len()
        + r.skipped
            .iter()
            .filter(|s| s.reason != SkipReason::OutOfRange)
            .count()
}

/// Noise only, white and red, six realisations of each on the twelve
/// stations: no realisation gives a network value on any scale, and fewer
/// than 1 % of the station measurements pass (none here). Every station in
/// range is measured and rejected for its signal-to-noise ratio (or, mb on
/// noise, for the period it found), never for want of record.
#[test]
fn stationary_noise_gives_no_teleseismic_magnitude() {
    let scales: Vec<TeleScale> = BODY.iter().chain(SURFACE.iter()).copied().collect();
    let mut tally = vec![(0usize, 0usize, 0.0f64); scales.len()];
    for kind in [Noise::White, Noise::Red] {
        for k in 0..REALISATIONS {
            let mut rng = Rng(0x5eed_0000 + k + 1000 * kind as u64);
            let stations: Vec<Station> = (0..DISTANCES.len())
                .map(|i| station(i, kind, &mut rng, None))
                .collect();
            for (j, &scale) in scales.iter().enumerate() {
                let r = measure(scale, &stations);
                assert!(
                    !r.value.is_finite(),
                    "{kind:?} #{k}: network {scale:?} {} from {:?}",
                    r.value,
                    r.stations
                );
                for s in &r.skipped {
                    assert!(
                        matches!(
                            s.reason,
                            SkipReason::OutOfRange
                                | SkipReason::LowSnr(_)
                                | SkipReason::PeriodOutOfRange(_)
                        ),
                        "{kind:?} #{k} {scale:?}: {s:?}"
                    );
                }
                let worst = r
                    .skipped
                    .iter()
                    .filter_map(|s| match s.reason {
                        SkipReason::LowSnr(x) => Some(x),
                        _ => None,
                    })
                    .fold(0.0f64, f64::max);
                let t = &mut tally[j];
                *t = (t.0 + in_range(&r), t.1 + r.stations.len(), t.2.max(worst));
            }
        }
    }
    for (scale, (trials, passed, worst)) in scales.iter().zip(&tally) {
        println!(
            "{scale:?}: {passed} of {trials} station measurements passed, highest SNR {worst:.2}"
        );
        assert!(
            *trials >= 9 * 2 * REALISATIONS as usize,
            "{scale:?}: {trials}"
        );
        assert!(
            (*passed as f64) < 0.01 * *trials as f64,
            "{scale:?}: {passed} of {trials}"
        );
    }
}

/// The ground displacement (m) of a Mw 7.2 earthquake `delta` degrees away
/// at epoch `t`: the far-field P of a 10 s moment rate (Mwp's own model),
/// flat between 2 s cosine ramps, and a 300 nm, 1 Hz P coda over the first
/// 20 s.
fn clear_p(delta: f64, t: f64) -> f64 {
    let (tp, _) = times(delta);
    let dt = t - (T0 + tp);
    if !(0.0..20.0).contains(&dt) {
        return 0.0;
    }
    let r_m = delta * geo::KM_PER_DEG * 1e3;
    let (t_rup, ramp) = (10.0, 2.0);
    // The ramps keep the moment: the shape's area is t_rup − ramp.
    let rate = moment_of_mw(7.2) / (t_rup - ramp);
    let far =
        MWP_RADIATION * rate / (4.0 * PI * MWP_DENSITY_KG_M3 * MWP_P_VELOCITY_M_S.powi(3) * r_m);
    let edge = dt.min(t_rup - dt);
    let shape = if edge <= 0.0 {
        0.0
    } else if edge < ramp {
        0.5 * (1.0 - (PI * edge / ramp).cos())
    } else {
        1.0
    };
    let pulse = far * shape;
    let coda = 300e-9 * (PI * dt / 20.0).sin().powi(2) * (2.0 * PI * dt).sin();
    pulse + coda
}

/// The same red noise with that earthquake in it: every body-wave scale
/// gives its network value from (nearly) every station in range, Mwp
/// within 0.25 of 7.2.
#[test]
fn a_clear_p_still_reads() {
    let mut rng = Rng(0x0e7e_0001);
    let stations: Vec<Station> = (0..DISTANCES.len())
        .map(|i| station(i, Noise::Red, &mut rng, Some(&clear_p)))
        .collect();
    for scale in BODY {
        let r = measure(scale, &stations);
        let n = in_range(&r);
        assert!(
            r.value.is_finite() && r.stations.len() + 1 >= n,
            "{scale:?}: {} of {n}, {:?} {:?}",
            r.stations.len(),
            r.skipped,
            r.notes
        );
        if scale == TeleScale::Mwp {
            assert!((r.value - 7.2).abs() < 0.25, "Mwp {}", r.value);
        }
    }
}
