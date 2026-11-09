//! End-to-end analytic checks across modules: response removal recovers a
//! known ground motion, simulation agrees with the gdms-eq Wood-Anderson
//! port, and the streaming filter equals the batch one on a real-time-like
//! packet stream with a gap.

use num_complex::Complex64;
use qn_core::{Paz, ResponseUnits};
use qn_dsp::*;
use std::f64::consts::PI;

fn sts2() -> Paz {
    let mut p = Paz {
        zeros: vec![Complex64::new(0.0, 0.0); 2],
        poles: vec![
            Complex64::new(-0.037004, 0.037016),
            Complex64::new(-0.037004, -0.037016),
            Complex64::new(-251.33, 0.0),
            Complex64::new(-131.04, -467.29),
            Complex64::new(-131.04, 467.29),
        ],
        normalization: 1.0,
        normalization_freq: 1.0,
        sensitivity: 2.5e9,
        sensitivity_freq: 1.0,
        input_units: ResponseUnits::Velocity,
        hertz: false,
    };
    p.normalization = p.computed_normalization();
    p
}

/// Counts recorded by `paz` for ground velocity `A·sin(2πft)` in steady state.
fn recorded(paz: &Paz, a: f64, f: f64, fs: f64, n: usize) -> Vec<f64> {
    let h = paz.response(f);
    (0..n)
        .map(|i| a * h.norm() * (2.0 * PI * f * i as f64 / fs + h.arg()).sin())
        .collect()
}

#[test]
fn remove_response_recovers_velocity_and_displacement() {
    let (fs, f, a) = (50.0, 1.0, 2e-6);
    let paz = sts2();
    let counts = recorded(&paz, a, f, fs, 3000);
    let opts = RemoveResponseOptions {
        pre_filt: Some([0.05, 0.1, 10.0, 20.0]),
        ..Default::default()
    };
    let v = remove_response(&counts, fs, &paz, &opts).unwrap();
    let d = remove_response(
        &counts,
        fs,
        &paz,
        &RemoveResponseOptions {
            output: GroundMotion::Displacement,
            ..opts.clone()
        },
    )
    .unwrap();
    let acc = remove_response(
        &counts,
        fs,
        &paz,
        &RemoveResponseOptions {
            output: GroundMotion::Acceleration,
            ..opts
        },
    )
    .unwrap();
    let w = 2.0 * PI * f;
    for i in 1000..2000 {
        let t = i as f64 / fs;
        assert!((v[i] - a * (w * t).sin()).abs() < 1e-3 * a, "vel {i}");
        assert!(
            (d[i] + a / w * (w * t).cos()).abs() < 1e-3 * a / w,
            "disp {i}"
        );
        assert!(
            (acc[i] - a * w * (w * t).cos()).abs() < 1e-3 * a * w,
            "acc {i}"
        );
    }
}

#[test]
fn simulate_wood_anderson_agrees_with_gdms_port() {
    let fs = 100.0;
    let paz = sts2();
    // A 3 Hz burst of ground velocity.
    let ground: Vec<f64> = (0..4000)
        .map(|i| {
            let t = i as f64 / fs;
            1e-5 * (2.0 * PI * 3.0 * t).sin() * (-((t - 20.0) / 3.0).powi(2)).exp()
        })
        .collect();
    let counts: Vec<f64> = ground.iter().map(|v| v * paz.sensitivity).collect();
    let wa_cfg = WoodAnderson::default();
    let sim = simulate(
        &counts,
        fs,
        &paz,
        &wood_anderson_paz(&wa_cfg),
        &RemoveResponseOptions::default(),
    )
    .unwrap();
    let gd = wood_anderson_mm(&ground, fs, GroundMotion::Velocity, &wa_cfg).unwrap();
    let peak = |x: &[f64]| x[1000..3000].iter().fold(0.0f64, |m, v| m.max(v.abs()));
    let (ps, pg) = (peak(&sim) * 1000.0, peak(&gd));
    // STS-2 is flat at 3 Hz to well under 1 %; the conventions differ in sign only.
    assert!(
        (ps - pg).abs() / pg < 0.01,
        "simulate {ps} mm vs gdms {pg} mm"
    );
    let i = (1000..3000)
        .max_by(|&a, &b| gd[a].abs().total_cmp(&gd[b].abs()))
        .unwrap();
    assert!(
        sim[i] * gd[i] < 0.0,
        "gdms-eq's trace has the opposite sign"
    );
}

#[test]
fn streaming_display_filter_over_packets_with_gap() {
    let sos = butter(4, Band::Bandpass(1.0, 8.0), 100.0).unwrap();
    let mut x: Vec<f64> = (0..3000)
        .map(|i| (i as f64 * 0.37).sin() + 0.2 * (i as f64 * 0.011).cos() + 5.0)
        .collect();
    x[1500] = f64::NAN;
    let mut batch = x.clone();
    for_each_finite_run(&mut batch, |r| sosfilt_steady(&sos, r));
    let mut f = SosFilter::new(sos).with_steady_start(true);
    let mut streamed = Vec::new();
    for packet in x.chunks(412) {
        let mut p = packet.to_vec();
        f.process(&mut p);
        streamed.extend(p);
    }
    assert!(streamed[1500].is_nan());
    for i in (0..3000).filter(|&i| i != 1500) {
        assert!((streamed[i] - batch[i]).abs() < 1e-12, "{i}");
    }
}
