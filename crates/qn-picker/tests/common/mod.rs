//! Shared helpers for the integration tests: fixtures, the model, and
//! deterministic synthetic seismograms.
#![allow(dead_code)]

use qn_core::{Nslc, Trace};
use qn_picker::{PhaseNet, PhaseNetConfig, ThreeComponent};
use std::path::PathBuf;
use std::sync::OnceLock;

pub const MODEL: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/models/phasenet_ethz_100hz.onnx"
);

pub fn fixture(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(rel)
}

pub fn read_f32(rel: &str) -> Vec<f32> {
    let b = std::fs::read(fixture(rel)).expect("fixture");
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

pub fn read_i32(rel: &str) -> Vec<i32> {
    let b = std::fs::read(fixture(rel)).expect("fixture");
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| i32::from_le_bytes(*c))
        .collect()
}

pub fn read_json(rel: &str) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(fixture(rel)).expect("fixture")).expect("json")
}

pub fn model_bytes() -> &'static [u8] {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    BYTES.get_or_init(|| std::fs::read(MODEL).expect("model file"))
}

/// The default-config model, loaded once per test binary.
pub fn phasenet() -> &'static PhaseNet {
    static NET: OnceLock<PhaseNet> = OnceLock::new();
    NET.get_or_init(|| {
        PhaseNet::from_onnx_bytes(model_bytes(), PhaseNetConfig::default()).expect("model")
    })
}

/// gdms-eq's picking: thresholds 0.3 / 0.3, no SNR gate, no S-near-P rule
/// (what the SeisBench `classify` fixtures were made with).
pub fn gdms_eq_picking() -> PhaseNetConfig {
    PhaseNetConfig {
        p_threshold: 0.3,
        s_threshold: 0.3,
        min_snr: 0.0,
        s_near_p_s: 0.0,
        ..PhaseNetConfig::default()
    }
}

/// SplitMix64 with a Box–Muller normal: reproducible noise without a crate.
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

    pub fn uniform(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    pub fn normal(&mut self) -> f64 {
        let (u1, u2) = (self.uniform(), self.uniform());
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
}

/// A one-sided exponentially decaying sinusoid starting at `t0`.
pub fn burst(t: f64, t0: f64, f: f64, tau: f64) -> f64 {
    let d = t - t0;
    if d < 0.0 {
        0.0
    } else {
        (2.0 * std::f64::consts::PI * f * d).sin() * (-d / tau).exp()
    }
}

/// A Ricker wavelet centred at `t0` with peak frequency `f`.
pub fn ricker(t: f64, t0: f64, f: f64) -> f64 {
    let a = (std::f64::consts::PI * f * (t - t0)).powi(2);
    (1.0 - 2.0 * a) * (-a).exp()
}

pub struct Synth {
    pub rate: f64,
    pub secs: f64,
    pub noise: f64,
    /// P onset time (s from start) and amplitude on Z (sign = first motion).
    pub p: Option<(f64, f64)>,
    /// S onset time and amplitude on N/E.
    pub s: Option<(f64, f64)>,
    pub seed: u64,
}

pub const T0: f64 = 1_790_000_000.0;

/// Noise plus a 6 Hz decaying P burst on Z (smaller on N/E) and a 3 Hz decaying
/// S burst on N and E (smaller on Z): the arrivals the exported model fires on
/// with probability > 0.9 (see tests/fixtures/model, window 1).
pub fn synth(s: &Synth) -> ThreeComponent {
    let n = (s.secs * s.rate).round() as usize;
    let mut rng = Rng::new(s.seed);
    let mut comps: [Vec<f32>; 3] = [
        Vec::with_capacity(n),
        Vec::with_capacity(n),
        Vec::with_capacity(n),
    ];
    for i in 0..n {
        let t = i as f64 / s.rate;
        let (mut z, mut nn, mut e) = (
            s.noise * rng.normal() + 1000.0,
            s.noise * rng.normal() - 300.0,
            s.noise * rng.normal() + 50.0,
        );
        if let Some((tp, a)) = s.p {
            let b = burst(t, tp, 6.0, 0.6);
            z += a * b;
            nn += 0.3 * a.abs() * burst(t, tp, 6.0, 0.6);
            e += 0.25 * a.abs() * burst(t, tp + 0.01, 6.0, 0.6);
        }
        if let Some((ts, a)) = s.s {
            nn += a * burst(t, ts, 3.0, 1.5);
            e += 0.8 * a * burst(t, ts + 0.05, 3.0, 1.5);
            z += 0.2 * a * burst(t, ts, 3.0, 1.5);
        }
        comps[0].push(z as f32);
        comps[1].push(nn as f32);
        comps[2].push(e as f32);
    }
    let [z, nn, e] = comps;
    ThreeComponent::new(
        Trace::new(Nslc::new("XX", "SYN", "00", "HHZ"), T0, s.rate, z),
        Some(Trace::new(
            Nslc::new("XX", "SYN", "00", "HHN"),
            T0,
            s.rate,
            nn,
        )),
        Some(Trace::new(
            Nslc::new("XX", "SYN", "00", "HHE"),
            T0,
            s.rate,
            e,
        )),
    )
}

/// A station fixture (`station/<STA>.i32` + `.json`) as a ThreeComponent of raw counts.
pub fn station(sta: &str) -> (ThreeComponent, serde_json::Value) {
    let meta = read_json(&format!("station/{sta}.json"));
    let n = meta["n"].as_u64().expect("n") as usize;
    let raw = read_i32(&format!("station/{sta}.i32"));
    assert_eq!(raw.len(), 3 * n);
    let start = meta["start"].as_f64().expect("start");
    let rate = meta["rate"].as_f64().expect("rate");
    let s = |k: &str| meta[k].as_str().expect("code").to_string();
    let tr = |c: usize| {
        let cha = meta["cha"][c].as_str().expect("cha");
        Trace::new(
            Nslc::new(&s("net"), &s("sta"), &s("loc"), cha),
            start,
            rate,
            raw[c * n..(c + 1) * n].iter().map(|&v| v as f32).collect(),
        )
    };
    (ThreeComponent::new(tr(0), Some(tr(1)), Some(tr(2))), meta)
}
