//! Bit snapshot of PhaseNet's batch [`PhaseNet::run_with_progress`] and live
//! [`PhaseNet::pick_stream`]: the stitched curves (every `f32` bit), the
//! picks and the stream's per-call outputs (`{:?}`, which prints every
//! `f64`/`f32` exactly), hashed with FNV-1a and compared with constants
//! recorded before the stacking, inference and high-pass design were shared
//! between the batch and the stream code. Any change of a single bit fails
//! it. The full text the hashes are of is written to
//! `$CARGO_TARGET_TMPDIR/stream_bitwise/<case>.txt` for diffing.
//!
//! The model runs on tract's CPU kernels and the filters use the platform's
//! libm, so the constants are recorded on Apple Silicon macOS and the test
//! runs only there.
//!
//! The snapshot keeps the thresholds it was recorded with (P 0.5, S 0.4),
//! not the recall-first defaults, so that it goes on pinning the code. One
//! constant was recorded again on purpose: `stream_gap_15`, when the stream
//! began to pick the hole its gap leaves (the S at 239.18 s, lost before;
//! `qn_picker::stream`).

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

mod common;

use std::fmt::Write as _;

use common::*;
use qn_core::{Nslc, Trace};
use qn_picker::{PhaseNet, PhaseNetConfig, Stacking, StreamState, ThreeComponent};

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in s.bytes() {
        h ^= u64::from(byte);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn fnv_f32(v: &[f32]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for x in v {
        for byte in x.to_bits().to_le_bytes() {
            h ^= u64::from(byte);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

/// Arrivals (P onset s from the start, P amplitude on Z); S 5.5 s later.
const EVENTS: [(f64, f64); 6] = [
    (47.3, 2000.0),
    (121.9, 400.0),
    (190.2, 2500.0),
    (233.7, 150.0),
    (301.1, 900.0),
    (395.55, 3000.0),
];

/// `secs` of seeded noise with [`EVENTS`] at `rate`, from `start`; samples
/// in `[gap.0, gap.1)` s are NaN on every component.
fn record(rate: f64, secs: f64, start: f64, seed: u64, gap: Option<(f64, f64)>) -> ThreeComponent {
    let n = (secs * rate).round() as usize;
    let mut rng = Rng::new(seed);
    let mut comps: [Vec<f32>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for i in 0..n {
        let t = i as f64 / rate;
        let mut z = 30.0 * rng.normal() + 500.0;
        let mut nn = 30.0 * rng.normal() - 200.0;
        let mut e = 30.0 * rng.normal();
        for &(tp, a) in &EVENTS {
            z += a * burst(t, tp, 6.0, 0.6);
            nn += 0.3 * a * burst(t, tp, 6.0, 0.6);
            e += 0.25 * a * burst(t, tp + 0.01, 6.0, 0.6);
            let ts = tp + 5.5;
            nn += 1.2 * a * burst(t, ts, 3.0, 1.5);
            e += a * burst(t, ts + 0.05, 3.0, 1.5);
            z += 0.25 * a * burst(t, ts, 3.0, 1.5);
        }
        let hole = gap.is_some_and(|(a, b)| t >= a && t < b);
        for (c, v) in comps.iter_mut().zip([z, nn, e]) {
            c.push(if hole { f32::NAN } else { v as f32 });
        }
    }
    let [z, nn, e] = comps;
    let tr = |cha: &str, d: Vec<f32>| Trace::new(Nslc::new("XX", "BIT", "", cha), start, rate, d);
    ThreeComponent::new(tr("HHZ", z), Some(tr("HHN", nn)), Some(tr("HHE", e)))
}

fn live(tc: &ThreeComponent, now: f64, keep: f64) -> Option<ThreeComponent> {
    let cut = |t: &Trace| t.slice(now - keep, now - 0.5 / t.rate);
    Some(ThreeComponent::new(
        cut(&tc.z)?,
        tc.n.as_ref().and_then(cut),
        tc.e.as_ref().and_then(cut),
    ))
}

/// The batch run: curves' bits, stats and picks.
fn batch_text(net: &PhaseNet, tc: &ThreeComponent) -> String {
    let out = net.run_with_progress(tc, &|_| {}).expect("run");
    let mut s = String::new();
    let c = &out.curves;
    let _ = writeln!(
        s,
        "curves start={:016x} rate={:016x} n={} p={:016x} s={:016x}",
        c.start.to_bits(),
        c.rate.to_bits(),
        c.p.len(),
        fnv_f32(&c.p),
        fnv_f32(&c.s)
    );
    let _ = writeln!(s, "stats {:?}", out.stats);
    for p in &out.picks {
        let _ = writeln!(s, "pick {p:?}");
    }
    // The picks-only path (no curves kept) gives the same picks.
    let picks = net.pick_with_progress(tc, &|_| {}).expect("pick");
    let _ = writeln!(
        s,
        "picks-only same: {}",
        format!("{picks:?}") == format!("{:?}", out.picks)
    );
    s
}

/// The stream every `step` s from `first` to `last`: every call's output.
fn stream_text(net: &PhaseNet, tc: &ThreeComponent, first: f64, last: f64, step: f64) -> String {
    let mut state = StreamState::new();
    let mut s = String::new();
    let mut now = first;
    while now <= last + 1e-9 {
        if let Some(l) = live(tc, now, 300.0) {
            let out = net
                .pick_stream(&mut state, &l, &|| {}, &|_| {})
                .expect("stream");
            let _ = writeln!(
                s,
                "now {:016x} windows {} committed {:?} restarts {} kept {} commit {:?}",
                now.to_bits(),
                out.windows,
                out.committed,
                out.restarts,
                state.windows_kept(),
                state.commit_time()
            );
            for p in &out.picks {
                let _ = writeln!(s, "  pick {p:?}");
            }
        }
        now += step;
    }
    s
}

fn check(case: &str, text: &str, want: u64) -> Option<String> {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream_bitwise");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(format!("{case}.txt")), text);
    let got = fnv(text);
    (got != want).then(|| format!("{case}: got 0x{got:016x}, want 0x{want:016x}"))
}

/// The thresholds the snapshot was recorded with.
fn recorded() -> PhaseNetConfig {
    PhaseNetConfig {
        p_threshold: 0.5,
        s_threshold: 0.4,
        ..PhaseNetConfig::default()
    }
}

#[test]
fn batch_and_stream_picking_are_bit_identical_to_the_snapshot() {
    let max_cfg = PhaseNetConfig {
        stacking: Stacking::Max,
        high_pass_hz: 0.0,
        batch_size: 4,
        ..recorded()
    };
    let max_net = PhaseNet::from_onnx_bytes(model_bytes(), max_cfg).expect("model");
    let net = &PhaseNet::from_onnx_bytes(model_bytes(), recorded()).expect("model");
    let hz100 = record(100.0, 470.0, T0, 1, None);
    let hz40 = record(40.0, 470.0, T0, 2, None);
    let gappy = record(100.0, 470.0, T0, 3, Some((250.0, 262.5)));
    let (first, last) = (T0 + 15.0, T0 + 500.0);
    let cases: Vec<(&str, String, u64)> = vec![
        ("batch_100", batch_text(net, &hz100), 0x9ab6_7fad_dc7b_8749),
        ("batch_40", batch_text(net, &hz40), 0x71f9_302f_7ead_f0ec),
        ("batch_gap", batch_text(net, &gappy), 0xc034_a4af_0d47_7e19),
        (
            "batch_max_100",
            batch_text(&max_net, &hz100),
            0xb7f7_150f_5acd_31b1,
        ),
        (
            "batch_max_40",
            batch_text(&max_net, &hz40),
            0x072b_ed70_72c6_e113,
        ),
        (
            "stream_100_5",
            stream_text(net, &hz100, first, last, 5.0),
            0x4559_935f_65ea_ac97,
        ),
        (
            "stream_100_30",
            stream_text(net, &hz100, first, last, 30.0),
            0xb82f_213e_b88a_8beb,
        ),
        (
            "stream_40_5",
            stream_text(net, &hz40, first, last, 5.0),
            0xaeb4_0d42_a395_f22d,
        ),
        (
            "stream_gap_15",
            stream_text(net, &gappy, first, last, 15.0),
            0x9e59_906e_08ef_7eac,
        ),
        (
            "stream_max_100_15",
            stream_text(&max_net, &hz100, first, last, 15.0),
            0x13bc_4795_7b31_8eca,
        ),
        (
            "stream_max_40_15",
            stream_text(&max_net, &hz40, first, last, 15.0),
            0x618d_a393_b386_dd45,
        ),
    ];
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|(case, text, want)| check(case, text, *want))
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
