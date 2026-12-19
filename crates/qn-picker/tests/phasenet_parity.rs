//! PhaseNet parity: tract vs onnxruntime (model level) and the whole pipeline
//! vs SeisBench `annotate()` / `classify()` on real data around the M5.0 of
//! 2026-09-28 18:20 UTC off Hualien. Provenance in tests/fixtures/README.md.

mod common;

use common::*;
use qn_core::Phase;
use qn_picker::{PhaseNet, PhaseNetConfig};

/// Model level: max |tract − onnxruntime| over every probability.
const MODEL_TOL: f32 = 1e-4;
/// Pipeline level: max |Rust curves − SeisBench annotate| where both are defined.
const CURVE_TOL: f32 = 1e-4;
/// Pick time agreement with SeisBench classify, s (SeisBench reports the
/// arg-max sample; gdms-eq refines to sub-sample, ≤ half a sample away).
const PICK_TOL_S: f64 = 0.01;

#[test]
fn model_matches_onnxruntime() {
    let meta = read_json("model/meta.json");
    let w = meta["samples"].as_u64().expect("samples") as usize;
    let k = meta["k"].as_u64().expect("k") as usize;
    let mut windows = read_f32("model/windows.f32");
    // The real windows are raw counts of the ECB fixture at the recorded offsets.
    let ecb = read_i32("station/ECB.i32");
    let n = ecb.len() / 3;
    for off in meta["real"]["offsets"].as_array().expect("offsets") {
        let off = off.as_u64().expect("offset") as usize;
        for c in 0..3 {
            windows.extend(ecb[c * n + off..c * n + off + w].iter().map(|&v| v as f32));
        }
    }
    assert_eq!(windows.len(), k * 3 * w);
    let want = read_f32("model/ort_out.f32");
    for batch in [1, 4, 8] {
        let cfg = PhaseNetConfig {
            batch_size: batch,
            ..Default::default()
        };
        let net = PhaseNet::from_onnx_bytes(model_bytes(), cfg).expect("model");
        let got = net.predict_windows(&windows, k).expect("predict");
        assert_eq!(got.len(), want.len());
        let d = got
            .iter()
            .zip(&want)
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        println!("batch {batch}: max |tract − onnxruntime| = {d:.2e}");
        assert!(d <= MODEL_TOL, "batch {batch}: {d}");
    }
}

fn compare_curves(sta: &str, setting: &str) {
    let (tc, meta) = station(sta);
    let set = &meta["settings"][setting];
    // SeisBench's classify ran at gdms-eq's thresholds (0.3 / 0.3) with no
    // gate: compare the same settings.
    let cfg = PhaseNetConfig {
        high_pass_hz: set["high_pass_hz"].as_f64().expect("hp"),
        ..gdms_eq_picking()
    };
    let net = PhaseNet::from_onnx_bytes(model_bytes(), cfg).expect("model");
    let out = net.run(&tc).expect("run");
    let n = meta["n"].as_u64().expect("n") as usize;
    assert_eq!(out.curves.len(), n);
    assert_eq!(out.curves.start, tc.z.start);
    assert_eq!(out.curves.rate, 100.0);
    assert_eq!(out.stats.segments, 1);

    let mut worst = 0f32;
    for (name, got) in [("p", &out.curves.p), ("s", &out.curves.s)] {
        let want = read_f32(&format!(
            "station/{}",
            set["curves"][name].as_str().expect("file")
        ));
        assert_eq!(want.len(), n);
        let mut both = 0;
        for (i, (g, w)) in got.iter().zip(&want).enumerate() {
            assert_eq!(
                g.is_nan(),
                w.is_nan(),
                "{sta} {setting} {name}: NaN pattern differs at {i}"
            );
            if !g.is_nan() {
                both += 1;
                worst = worst.max((g - w).abs());
            }
        }
        assert!(both > n - 600, "{sta}: only {both} comparable samples");
    }
    println!("{sta} {setting}: max |Rust − SeisBench| = {worst:.2e}");
    assert!(worst <= CURVE_TOL, "{sta} {setting}: {worst}");

    // Picks: every SeisBench classify pick away from the record ends has a
    // Rust pick of the same phase within PICK_TOL_S, and vice versa.
    let edge = 2.0;
    let (t0, t1) = (tc.z.start + edge, tc.z.end() - edge);
    let want: Vec<(Phase, f64, f64)> = set["picks"]
        .as_array()
        .expect("picks")
        .iter()
        .map(|p| {
            let ph = if p["phase"] == "P" {
                Phase::P
            } else {
                Phase::S
            };
            (
                ph,
                p["peak_time"].as_f64().expect("t"),
                p["peak_value"].as_f64().expect("v"),
            )
        })
        .filter(|&(_, t, _)| t > t0 && t < t1)
        .collect();
    assert!(!want.is_empty());
    assert_eq!(
        out.picks.len(),
        want.len(),
        "{sta} {setting}: {:?} vs {want:?}",
        out.picks
    );
    for (ph, t, v) in &want {
        let got = out
            .picks
            .iter()
            .find(|p| p.phase == *ph && (p.time - t).abs() <= PICK_TOL_S)
            .unwrap_or_else(|| panic!("{sta} {setting}: no Rust {ph} pick near SeisBench {t:.3}"));
        let dp = (f64::from(got.probability.expect("prob")) - v).abs();
        println!(
            "  {ph} Δt {:+.4} s  p {:.3} (Δ {dp:.1e}) w{} σ {:.3} s {:?} {:?}",
            got.time - t,
            v,
            got.weight,
            got.uncertainty,
            got.polarity,
            got.onset
        );
        assert!(dp < 1e-4);
    }
}

#[test]
fn ecb_unfiltered_matches_seisbench() {
    compare_curves("ECB", "hp0");
}

#[test]
fn ecb_highpassed_matches_seisbench() {
    compare_curves("ECB", "hp1");
}

#[test]
fn eah_highpassed_matches_seisbench() {
    // A borehole broadband with horizontals 1/2.
    compare_curves("EAH", "hp1");
}

#[test]
fn ecb_real_event_picks_are_sensible() {
    let (tc, _) = station("ECB");
    let picks = phasenet().pick(&tc).expect("pick");
    let p = picks
        .iter()
        .find(|p| p.phase == Phase::P && p.probability > Some(0.8))
        .expect("P");
    let s = picks.iter().find(|p| p.phase == Phase::S).expect("S");
    assert!(
        s.time - p.time > 7.0 && s.time - p.time < 9.5,
        "S − P {}",
        s.time - p.time
    );
    assert_eq!(p.nslc.cha, "HLZ");
    assert_eq!(s.nslc.cha, "HLN");
    assert_eq!(p.weight, 1); // p ≈ 0.88
    assert!(p.uncertainty > 0.01 && p.uncertainty < 0.5);
    assert!(matches!(p.source, qn_core::PickSource::Ml(ref m) if m == PhaseNet::MODEL_NAME));
}
