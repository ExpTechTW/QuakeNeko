//! Shared test helpers: a Taiwan-like network, a deterministic PRNG, a
//! layer-over-half-space travel-time model and synthetic arrivals.
#![allow(dead_code)]

use qn_core::geo;
use qn_core::traveltime::{Receiver, Source, TravelTime, TravelTimeModel};
use qn_core::{Hypocenter, Nslc, Phase};
use qn_locate::{Location, Observation};

/// A Taiwan-like broadband network (approximate CWASN-style sites):
/// id, lat, lon, elevation km. The same list as the parity generator's.
pub const NETWORK: [(&str, f64, f64, f64); 20] = [
    ("TW.TAP", 25.038, 121.514, 0.010),
    ("TW.ILA", 24.764, 121.756, 0.007),
    ("TW.HSN", 24.800, 120.968, 0.030),
    ("TW.NSY", 24.430, 121.030, 0.600),
    ("TW.TCU", 24.146, 120.684, 0.084),
    ("TW.HWA", 23.976, 121.614, 0.019),
    ("TW.SML", 23.881, 120.908, 0.750),
    ("TW.TWD", 24.080, 121.320, 2.100),
    ("TW.CHY", 23.496, 120.433, 0.027),
    ("TW.ALS", 23.508, 120.813, 2.413),
    ("TW.YUS", 23.487, 120.959, 3.850),
    ("TW.WGK", 23.380, 121.380, 1.200),
    ("TW.CHK", 23.098, 121.365, 0.040),
    ("TW.TAI", 22.995, 120.204, 0.015),
    ("TW.TTN", 22.752, 121.155, 0.009),
    ("TW.KAU", 22.650, 120.310, 0.002),
    ("TW.SSD", 22.810, 120.630, 0.350),
    ("TW.HEN", 22.004, 120.744, 0.022),
    ("TW.LAY", 22.037, 121.558, 0.324),
    ("TW.PNG", 23.565, 119.563, 0.011),
];

pub fn network() -> Vec<Receiver> {
    NETWORK
        .iter()
        .map(|&(id, lat, lon, elev_km)| Receiver {
            id: id.into(),
            lat,
            lon,
            elev_km,
        })
        .collect()
}

pub fn receiver(id: &str, lat: f64, lon: f64, elev_km: f64) -> Receiver {
    Receiver {
        id: id.into(),
        lat,
        lon,
        elev_km,
    }
}

/// SplitMix64 with Box–Muller normals: tiny, deterministic, dependency-free.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [0, 1).
    pub fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Standard normal.
    pub fn normal(&mut self) -> f64 {
        let u1 = 1.0 - self.uniform(); // (0, 1]
        let u2 = self.uniform();
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }
}

/// A flat layer over a half-space (HYPO71-style): first arrivals — the
/// direct wave or the head wave along the interface — with analytic
/// partials from the ray parameter and the source's vertical slowness. The
/// whole model is shifted down by the station's elevation.
#[derive(Clone, Debug)]
pub struct TwoLayer {
    pub thickness: f64,
    pub vp: [f64; 2],
    pub vs: [f64; 2],
}

impl TwoLayer {
    pub fn taiwanish() -> Self {
        TwoLayer {
            thickness: 20.0,
            vp: [5.6, 7.2],
            vs: [3.3, 4.1],
        }
    }
}

/// Time, ∂T/∂Δ and ∂T/∂z of the first arrival at epicentral distance
/// `delta` from a source `z` km below the receiver, interface `h` km down.
pub fn two_layer_first_arrival(v1: f64, v2: f64, h: f64, delta: f64, z: f64) -> (f64, f64, f64) {
    if z <= h {
        let r = delta.hypot(z);
        let (mut t, mut p, mut q) = if r > 0.0 {
            (r / v1, delta / (r * v1), z / (r * v1))
        } else {
            (0.0, 0.0, 1.0 / v1)
        };
        let sin_c = v1 / v2;
        let cos_c = (1.0 - sin_c * sin_c).sqrt();
        if delta >= (2.0 * h - z) * sin_c / cos_c {
            let th = delta / v2 + (2.0 * h - z) * cos_c / v1;
            if th < t {
                (t, p, q) = (th, 1.0 / v2, -cos_c / v1);
            }
        }
        (t, p, q)
    } else {
        // Direct ray from the half-space: φ is its angle from the vertical
        // there, the ray parameter p = sin φ / v2.
        let (d2, k) = (z - h, v1 / v2);
        let x = |phi: f64| {
            let s = phi.sin();
            d2 * phi.tan() + h * k * s / (1.0 - k * k * s * s).sqrt()
        };
        let (mut lo, mut hi) = (0.0, std::f64::consts::FRAC_PI_2);
        for _ in 0..200 {
            let mid = 0.5 * (lo + hi);
            if x(mid) < delta {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let phi = 0.5 * (lo + hi);
        let (s, c2) = phi.sin_cos();
        let c1 = (1.0 - k * k * s * s).sqrt();
        let p = s / v2;
        // dT = p dX: correct the last bit of the distance mismatch.
        let t = d2 / (v2 * c2) + h / (v1 * c1) + p * (delta - x(phi));
        (t, p, c2 / v2)
    }
}

impl TravelTimeModel for TwoLayer {
    fn name(&self) -> &str {
        "two-layer test"
    }

    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        let v = match phase {
            Phase::P => self.vp,
            Phase::S => self.vs,
        };
        let delta = geo::distance_km(src.lat, src.lon, rcv.lat, rcv.lon);
        let az = geo::azimuth_deg(src.lat, src.lon, rcv.lat, rcv.lon).to_radians();
        let (t, p, q) = two_layer_first_arrival(
            v[0],
            v[1],
            self.thickness + rcv.elev_km,
            delta,
            src.depth_km + rcv.elev_km,
        );
        Some(TravelTime {
            time: t,
            dtdx: -p * az.sin(),
            dtdy: -p * az.cos(),
            dtdz: q,
            takeoff_deg: f64::NAN,
        })
    }
}

/// Arrival times of `phases` at the stations within `max_km` of the event,
/// Gaussian noise of `noise` s on P and twice that on S (none without an
/// RNG). Weight 1, pick indices in order.
pub fn synth(
    model: &dyn TravelTimeModel,
    ev: &Hypocenter,
    stations: &[Receiver],
    phases: &[Phase],
    noise: f64,
    mut rng: Option<&mut Rng>,
    max_km: f64,
) -> Vec<Observation> {
    let src = Source {
        lat: ev.lat,
        lon: ev.lon,
        depth_km: ev.depth_km,
    };
    let mut out = Vec::new();
    for r in stations {
        if geo::distance_km(ev.lat, ev.lon, r.lat, r.lon) > max_km {
            continue;
        }
        for &phase in phases {
            let Some(tt) = model.travel_time(phase, &src, r) else {
                continue;
            };
            let sd = if phase == Phase::S {
                2.0 * noise
            } else {
                noise
            };
            let e = rng.as_deref_mut().map_or(0.0, |g| g.normal() * sd);
            let (net, sta) = r.id.split_once('.').unwrap_or(("XX", &r.id));
            out.push(Observation {
                pick_index: out.len(),
                nslc: Nslc::new(net, sta, "", "HHZ"),
                receiver: r.clone(),
                phase,
                time: ev.time + tt.time + e,
                weight: 1.0,
            });
        }
    }
    out
}

pub const PS: [Phase; 2] = [Phase::P, Phase::S];

pub fn hypo(lat: f64, lon: f64, depth_km: f64, time: f64) -> Hypocenter {
    Hypocenter {
        time,
        lat,
        lon,
        depth_km,
    }
}

/// Epicentral (km), depth (km) and origin-time (s) errors.
pub fn errors(l: &Location, ev: &Hypocenter) -> (f64, f64, f64) {
    let h = &l.origin.hypo;
    (
        geo::distance_km(h.lat, h.lon, ev.lat, ev.lon),
        (h.depth_km - ev.depth_km).abs(),
        (h.time - ev.time).abs(),
    )
}
