//! Times PhaseNet (and the classic picker) on one hour of synthetic 3-C
//! 100 Hz data, for each batch size.
//!
//! ```text
//! CARGO_TARGET_DIR=target/pick cargo run --release -p qn-picker --example bench_phasenet
//! ```

use qn_core::{Nslc, Trace};
use qn_picker::{PhaseNet, PhaseNetConfig, StaLtaConfig, StaLtaPicker, ThreeComponent};
use std::time::Instant;

const MODEL: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/models/phasenet_ethz_100hz.onnx"
);

/// SplitMix64 + Box–Muller.
struct Rng(u64);
impl Rng {
    fn normal(&mut self) -> f64 {
        let mut u = [0.0; 2];
        for v in &mut u {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            *v = (((z ^ (z >> 31)) >> 11) as f64 + 0.5) / (1u64 << 53) as f64;
        }
        (-2.0 * u[0].ln()).sqrt() * (2.0 * std::f64::consts::PI * u[1]).cos()
    }
}

fn hour(rate: f64) -> ThreeComponent {
    let n = (3600.0 * rate) as usize;
    let mut rng = Rng(1);
    let mut c: [Vec<f32>; 3] = [
        Vec::with_capacity(n),
        Vec::with_capacity(n),
        Vec::with_capacity(n),
    ];
    for i in 0..n {
        let t = i as f64 / rate;
        // an event every 5 minutes
        let d = t % 300.0 - 100.0;
        let p = if d >= 0.0 {
            (2.0 * std::f64::consts::PI * 6.0 * d).sin() * (-d / 0.6).exp()
        } else {
            0.0
        };
        let ds = d - 6.0;
        let s = if ds >= 0.0 {
            (2.0 * std::f64::consts::PI * 3.0 * ds).sin() * (-ds / 1.5).exp()
        } else {
            0.0
        };
        c[0].push((30.0 * rng.normal() + 2000.0 * p) as f32);
        c[1].push((30.0 * rng.normal() + 2500.0 * s) as f32);
        c[2].push((30.0 * rng.normal() + 2000.0 * s) as f32);
    }
    let [z, nn, e] = c;
    let tr = |cha: &str, d| Trace::new(Nslc::new("XX", "BENCH", "", cha), 0.0, rate, d);
    ThreeComponent::new(tr("HHZ", z), Some(tr("HHN", nn)), Some(tr("HHE", e)))
}

fn main() {
    let bytes = std::fs::read(MODEL).expect("model");
    let tc = hour(100.0);
    println!(
        "one hour of 3-C 100 Hz data ({} samples per component)",
        tc.z.len()
    );
    for b in [1usize, 4, 8, 16, 32] {
        let t = Instant::now();
        let net = PhaseNet::from_onnx_bytes(
            &bytes,
            PhaseNetConfig {
                batch_size: b,
                ..Default::default()
            },
        )
        .expect("model");
        let load = t.elapsed().as_secs_f64();
        let _ = net.run(&tc).expect("warm-up");
        let reps = 3;
        let t = Instant::now();
        let mut out = None;
        for _ in 0..reps {
            out = Some(net.run(&tc).expect("run"));
        }
        let per = t.elapsed().as_secs_f64() / reps as f64;
        let out = out.expect("ran");
        println!(
            "batch {b:>2}: load {load:.2} s, run {per:.3} s/hour ({} windows, {:.1} ms/window), {} picks",
            out.stats.windows,
            1e3 * per / out.stats.windows as f64,
            out.picks.len()
        );
    }
    let tc40 = hour(40.0);
    let net = PhaseNet::from_onnx_bytes(&bytes, PhaseNetConfig::default()).expect("model");
    let t = Instant::now();
    let out = net.run(&tc40).expect("run");
    println!(
        "40 Hz input (resampled): {:.3} s/hour, {} picks",
        t.elapsed().as_secs_f64(),
        out.picks.len()
    );
    let classic = StaLtaPicker::new(StaLtaConfig::default()).expect("picker");
    let t = Instant::now();
    let picks = classic.pick(&tc).expect("pick");
    println!(
        "STA/LTA+AIC: {:.3} s/hour, {} picks",
        t.elapsed().as_secs_f64(),
        picks.len()
    );
}
