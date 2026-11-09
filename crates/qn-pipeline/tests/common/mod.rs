//! Shared test helpers: paths, and a synthetic Taiwan-like network with
//! three-component records of known earthquakes.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use qn_core::{Epoch, Nslc, Phase, Station, StationId, Trace, geo};
use qn_pipeline::stations::{StationIndex, parse_station_csv};
use qn_velocity::LayeredModel;

pub fn manifest() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

pub fn assets() -> PathBuf {
    manifest().join("../../assets")
}

pub fn fixtures() -> PathBuf {
    manifest().join("tests/fixtures")
}

/// Every GDMS station (network `TW`, as the miniSEED names it).
pub fn gdms_stations() -> Vec<Station> {
    let text = std::fs::read_to_string(assets().join("stations/GDMSstations.csv")).unwrap();
    parse_station_csv(&text, Some("TW")).unwrap()
}

/// The CWA (CWASN) stations among `codes`, in that order.
pub fn stations_named(codes: &[&str]) -> Vec<Station> {
    let all = gdms_stations();
    codes
        .iter()
        .map(|c| {
            all.iter()
                .find(|s| s.id.sta == *c)
                .unwrap_or_else(|| panic!("no station {c}"))
                .clone()
        })
        .collect()
}

pub fn h14() -> LayeredModel {
    LayeredModel::load_vel(assets().join("velocity/taiwan_h14_1d.vel"))
        .unwrap()
        .with_name("Taiwan H14 1-D")
}

/// A deterministic PRNG (64-bit LCG + Box-Muller).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn uniform(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    pub fn normal(&mut self) -> f64 {
        let (u, v) = (self.uniform(), self.uniform());
        (-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * v).cos()
    }
}

/// A synthetic earthquake.
#[derive(Clone, Copy, Debug)]
pub struct Quake {
    pub lat: f64,
    pub lon: f64,
    pub depth_km: f64,
    pub time: Epoch,
    /// P amplitude at 30 km, counts.
    pub amp: f64,
}

/// The arrival time of `phase` at `st` from `q` in `m`.
pub fn arrival(m: &LayeredModel, q: &Quake, st: &Station, phase: Phase) -> Epoch {
    let d = geo::distance_km(q.lat, q.lon, st.lat, st.lon);
    q.time + m.travel(phase, d, q.depth_km, st.elev_km()).time
}

/// One damped wavelet starting at `t0`.
fn wavelet(t: f64, t0: f64, f: f64, tau: f64) -> f64 {
    if t < t0 {
        return 0.0;
    }
    let dt = t - t0;
    (1.0 - (-dt / 0.05).exp()) * (-dt / tau).exp() * (2.0 * std::f64::consts::PI * f * dt).sin()
}

/// Three-component records (HHZ/HHN/HHE, 100 Hz, `len_s` from `start`) of
/// `quakes` at `stations`: Gaussian noise (σ 20 counts plus a 0.2 Hz
/// microseism) and, at each station, a P wavelet (6 Hz, mostly vertical)
/// and an S wavelet (3 Hz, twice as large, mostly horizontal) at the
/// model's arrival times, decaying as 1/distance.
pub fn records(
    m: &LayeredModel,
    stations: &[Station],
    quakes: &[Quake],
    start: Epoch,
    len_s: f64,
    seed: u64,
) -> Vec<Trace> {
    let rate = 100.0;
    let n = (len_s * rate) as usize;
    let mut out = Vec::new();
    for (k, st) in stations.iter().enumerate() {
        let mut rng = Rng::new(seed + k as u64 * 7919);
        let phase0 = rng.uniform() * std::f64::consts::TAU;
        let arrivals: Vec<(f64, f64, f64)> = quakes
            .iter()
            .map(|q| {
                let d = geo::distance_km(q.lat, q.lon, st.lat, st.lon).hypot(q.depth_km);
                let a = q.amp * 30.0 / d.max(5.0);
                (arrival(m, q, st, Phase::P), arrival(m, q, st, Phase::S), a)
            })
            .collect();
        for (c, (pw, sw)) in [('Z', (1.0, 0.3)), ('N', (0.35, 1.0)), ('E', (0.3, 0.9))] {
            let data: Vec<f32> = (0..n)
                .map(|i| {
                    let t = start + i as f64 / rate;
                    let mut v = 20.0 * rng.normal()
                        + 60.0 * (2.0 * std::f64::consts::PI * 0.2 * (t - start) + phase0).sin();
                    for &(tp, ts, a) in &arrivals {
                        v += a * pw * wavelet(t, tp, 6.0, 1.5);
                        v += 2.0 * a * sw * wavelet(t, ts, 3.0, 2.5);
                    }
                    v.round() as f32
                })
                .collect();
            out.push(Trace::new(
                Nslc::new(&st.id.net, &st.id.sta, "", &format!("HH{c}")),
                start,
                rate,
                data,
            ));
        }
    }
    out
}

/// A Taiwan-like network: 14 CWA stations around eastern Taiwan.
pub const NETWORK: [&str; 14] = [
    "HWA", "EGC", "ESL", "ETM", "ECB", "EHP", "ENA", "CHK", "YUS", "WPL", "NSK", "WNT", "STY",
    "LAY",
];

pub fn network() -> (Vec<Station>, StationIndex) {
    let s = stations_named(&NETWORK);
    let idx = StationIndex::new(s.clone());
    (s, idx)
}

pub fn station_id(code: &str) -> StationId {
    StationId::new("TW", code)
}

pub fn km_between(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    geo::distance_km(lat1, lon1, lat2, lon2)
}

pub fn exists(p: &Path) -> bool {
    p.exists()
}
