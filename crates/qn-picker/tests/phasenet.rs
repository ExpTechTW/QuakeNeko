//! PhaseNet behaviour on synthetic records with known arrivals, and its
//! error cases.

mod common;

use common::*;
use qn_core::{Nslc, Phase, Polarity, Trace};
use qn_picker::{PhaseNet, PhaseNetConfig, PickerError, Stacking, ThreeComponent};

const TP: f64 = 40.0;
const TS: f64 = 46.0;

fn event(rate: f64, p_amp: f64, seed: u64) -> ThreeComponent {
    synth(&Synth {
        rate,
        secs: 90.0,
        noise: 30.0,
        p: Some((TP, p_amp)),
        s: Some((TS, 2500.0)),
        seed,
    })
}

#[test]
fn phasenet_is_send_sync_and_debug() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<PhaseNet>();
    assert!(format!("{:?}", phasenet()).contains("window: 3001"));
}

#[test]
fn loads_from_path_and_rejects_garbage() {
    let net = PhaseNet::from_path(MODEL, PhaseNetConfig::default()).expect("model");
    assert_eq!(net.window_len(), 3001);
    assert_eq!(net.config(), &PhaseNetConfig::default());
    assert!(matches!(
        PhaseNet::from_onnx_bytes(b"not an onnx model", PhaseNetConfig::default()),
        Err(PickerError::Model(_))
    ));
    assert!(matches!(
        PhaseNet::from_path("/nonexistent/model.onnx", PhaseNetConfig::default()),
        Err(PickerError::Io(_))
    ));
    let bad = PhaseNetConfig {
        p_threshold: 0.0,
        ..Default::default()
    };
    assert!(matches!(
        PhaseNet::from_onnx_bytes(model_bytes(), bad),
        Err(PickerError::InvalidConfig(_))
    ));
}

#[test]
fn predict_windows_gives_probabilities() {
    let net = phasenet();
    let w = net.window_len();
    let mut rng = Rng::new(7);
    let x: Vec<f32> = (0..3 * 3 * w)
        .map(|_| (1000.0 * rng.normal()) as f32)
        .collect();
    let out = net.predict_windows(&x, 3).expect("predict");
    assert_eq!(out.len(), x.len());
    for b in 0..3 {
        for t in 0..w {
            let (p, s, n) = (
                out[b * 3 * w + t],
                out[b * 3 * w + w + t],
                out[b * 3 * w + 2 * w + t],
            );
            assert!(
                (0.0..=1.0).contains(&p) && (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&n)
            );
            assert!((p + s + n - 1.0).abs() < 1e-4, "{p} {s} {n}");
        }
    }
    assert!(matches!(
        net.predict_windows(&x[1..], 3),
        Err(PickerError::InvalidArgument(_))
    ));
    assert!(net.predict_windows(&[], 0).expect("empty").is_empty());
}

#[test]
fn synthetic_event_is_picked() {
    let tc = event(100.0, 2000.0, 1);
    let out = phasenet().run(&tc).expect("run");
    assert_eq!(out.curves.start, T0);
    assert_eq!(out.curves.rate, 100.0);
    assert_eq!(out.curves.len(), 9000);
    // blinded record ends are NaN, the interior is covered
    assert!(out.curves.p[..250].iter().all(|v| v.is_nan()));
    assert!(out.curves.p[250..8750].iter().all(|v| v.is_finite()));
    assert!(out.curves.s[8750..].iter().all(|v| v.is_nan()));
    assert_eq!((out.stats.segments, out.stats.short), (1, 0));
    assert_eq!(out.stats.windows, 5); // starts 0, 1501, 3002, 4503, 5999
    assert!((out.stats.seconds - 90.0).abs() < 1e-9);

    let p: Vec<_> = out.picks.iter().filter(|p| p.phase == Phase::P).collect();
    let s: Vec<_> = out.picks.iter().filter(|p| p.phase == Phase::S).collect();
    assert_eq!((p.len(), s.len()), (1, 1), "{:?}", out.picks);
    let (p, s) = (p[0], s[0]);
    println!(
        "P err {:+.3} s p {:?}, S err {:+.3} s p {:?}",
        p.time - T0 - TP,
        p.probability,
        s.time - T0 - TS,
        s.probability
    );
    assert!((p.time - (T0 + TP)).abs() < 0.1);
    assert!((s.time - (T0 + TS)).abs() < 0.1);
    assert_eq!(p.polarity, Polarity::Up);
    assert_eq!(p.nslc.cha, "HHZ");
    assert_eq!(s.nslc.cha, "HHN");
    assert_eq!(s.polarity, Polarity::Unknown);
    assert!(p.probability.expect("p") > 0.5);
    assert!(out.picks.windows(2).all(|w| w[0].time <= w[1].time));
}

#[test]
fn polarity_follows_the_first_motion() {
    let picks = phasenet().pick(&event(100.0, -2000.0, 2)).expect("pick");
    let p = picks.iter().find(|p| p.phase == Phase::P).expect("P");
    assert_eq!(p.polarity, Polarity::Down);
    let cfg = PhaseNetConfig {
        polarity: false,
        ..Default::default()
    };
    let net = PhaseNet::from_onnx_bytes(model_bytes(), cfg).expect("model");
    let p = net
        .pick(&event(100.0, -2000.0, 2))
        .expect("pick")
        .into_iter()
        .find(|p| p.phase == Phase::P)
        .expect("P");
    assert_eq!(p.polarity, Polarity::Unknown);
}

#[test]
fn pure_noise_gives_no_picks() {
    let tc = synth(&Synth {
        rate: 100.0,
        secs: 120.0,
        noise: 30.0,
        p: None,
        s: None,
        seed: 3,
    });
    let out = phasenet().run(&tc).expect("run");
    let max = |c: &[f32]| {
        c.iter()
            .copied()
            .filter(|v| v.is_finite())
            .fold(0f32, f32::max)
    };
    println!(
        "noise: max P {:.3}, max S {:.3}",
        max(&out.curves.p),
        max(&out.curves.s)
    );
    assert!(out.picks.is_empty(), "{:?}", out.picks);
}

#[test]
fn short_record_gives_nothing() {
    let tc = synth(&Synth {
        rate: 100.0,
        secs: 20.0,
        noise: 30.0,
        p: Some((10.0, 2000.0)),
        s: None,
        seed: 4,
    });
    let out = phasenet().run(&tc).expect("run");
    assert!(out.picks.is_empty());
    assert_eq!(
        (out.stats.segments, out.stats.short, out.stats.windows),
        (0, 1, 0)
    );
    assert_eq!(out.curves.len(), 2000);
    assert!(out.curves.p.iter().chain(&out.curves.s).all(|v| v.is_nan()));
    // empty traces are not an error either
    let empty = ThreeComponent::vertical_only(Trace::new(
        Nslc::new("XX", "E", "", "HHZ"),
        T0,
        100.0,
        vec![],
    ));
    let out = phasenet().run(&empty).expect("run");
    assert!(out.curves.is_empty() && out.picks.is_empty());
}

#[test]
fn bad_rates_are_errors() {
    let mut tc = event(100.0, 2000.0, 5);
    tc.z.rate = 10.0;
    assert!(matches!(
        phasenet().pick(&tc),
        Err(PickerError::UnsupportedRate { .. })
    ));
    let mut tc = event(100.0, 2000.0, 5);
    if let Some(e) = tc.e.as_mut() {
        e.rate = 50.0;
    }
    assert!(matches!(
        phasenet().pick(&tc),
        Err(PickerError::RateMismatch { .. })
    ));
    let mut tc = event(100.0, 2000.0, 5);
    tc.z.rate = f64::NAN;
    assert!(matches!(
        phasenet().curves(&tc),
        Err(PickerError::UnsupportedRate { .. })
    ));
}

/// A recorded BATS channel (TW.NACB, 20 Hz Steim2) goes through the same auto-pick
/// path as a live packet. The probability curves come back on PhaseNet's 100 Hz grid.
#[test]
fn recorded_twenty_hz_taiwan_trace_is_resampled_to_100() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../quakeneko/tests/fixtures/taiwan.mseed");
    let traces = qn_mseed::read_traces(&std::fs::read(&path).expect("taiwan.mseed"))
        .expect("decode taiwan.mseed");
    let take = |cha: &str| {
        let t = traces
            .iter()
            .find(|t| t.nslc == Nslc::new("TW", "NACB", "", cha))
            .unwrap_or_else(|| panic!("NACB {cha}"))
            .clone();
        assert!((t.rate - 20.0).abs() < 1e-6, "{cha} rate {}", t.rate);
        // One model window at 100 Hz is 30.01 s; 45 s of the record is enough.
        let n = ((45.0 * t.rate) as usize).min(t.len());
        Trace::new(t.nslc.clone(), t.start, t.rate, t.data[..n].to_vec())
    };
    let z = take("BHZ");
    let tc = ThreeComponent::from_traces([take("BHE"), take("BHN"), z.clone()]).unwrap();
    let out = phasenet().run(&tc).expect("run");
    assert!((out.curves.rate - 100.0).abs() < 1e-6);
    let expect = ((z.len() - 1) as f64 * 100.0 / 20.0).floor() as usize + 1;
    assert_eq!(out.curves.len(), expect);
}

#[test]
fn forty_hz_input_is_resampled() {
    let tc = event(40.0, 2000.0, 6);
    let out = phasenet().run(&tc).expect("run");
    assert_eq!(out.curves.rate, 100.0);
    assert_eq!(
        out.curves.len(),
        (3599.0f64 * 100.0 / 40.0).floor() as usize + 1
    );
    let p = out
        .picks
        .iter()
        .find(|p| p.phase == Phase::P)
        .expect("P at 40 Hz");
    println!("40 Hz: P err {:+.3} s", p.time - T0 - TP);
    assert!((p.time - (T0 + TP)).abs() < 0.1);
    assert_eq!(p.polarity, Polarity::Up);
}

#[test]
fn nan_gap_splits_the_record() {
    let mut tc = synth(&Synth {
        rate: 100.0,
        secs: 130.0,
        noise: 30.0,
        p: Some((TP, 2000.0)),
        s: Some((TS, 2500.0)),
        seed: 7,
    });
    // 5 s gap from 60 s: after the S, well clear of P and S.
    for i in 6000..6500 {
        tc.n.as_mut().expect("n").data[i] = f32::NAN;
    }
    let out = phasenet().run(&tc).expect("run");
    assert_eq!((out.stats.segments, out.stats.short), (2, 0));
    assert!((out.stats.seconds - 125.0).abs() < 1e-9);
    assert!(out.curves.p[6000..6500].iter().all(|v| v.is_nan()));
    let (g0, g1) = (T0 + 60.0, T0 + 65.0);
    let edge = phasenet().config().edge_s;
    for p in &out.picks {
        assert!(
            !(p.time > g0 - edge && p.time < g1 + edge),
            "pick in the gap's edge: {p:?}"
        );
    }
    assert!(
        out.picks
            .iter()
            .any(|p| p.phase == Phase::P && (p.time - T0 - TP).abs() < 0.1)
    );
    // a gap leaving a 25 s tail: that tail is too short to run
    let mut tc = event(100.0, 2000.0, 7);
    for i in 6000..6500 {
        tc.z.data[i] = f32::NAN;
    }
    let out = phasenet().run(&tc).expect("run");
    assert_eq!((out.stats.segments, out.stats.short), (1, 1));
    assert!(out.curves.p[6500..].iter().all(|v| v.is_nan()));
}

#[test]
fn vertical_only_gives_p_but_no_s() {
    let full = event(100.0, 2000.0, 8);
    let z_only = ThreeComponent::vertical_only(full.z.clone());
    let picks = phasenet().pick(&z_only).expect("pick");
    assert!(
        picks
            .iter()
            .any(|p| p.phase == Phase::P && (p.time - T0 - TP).abs() < 0.1),
        "{picks:?}"
    );
    assert!(picks.iter().all(|p| p.phase == Phase::P));
    let cfg = PhaseNetConfig {
        vertical_only_s: true,
        ..Default::default()
    };
    let net = PhaseNet::from_onnx_bytes(model_bytes(), cfg).expect("model");
    let curves = net.curves(&z_only).expect("curves");
    assert!(curves.s.iter().any(|v| v.is_finite()));
    // one horizontal stands in for the other
    let one = ThreeComponent::new(full.z.clone(), full.n.clone(), None);
    let picks = phasenet().pick(&one).expect("pick");
    assert!(
        picks
            .iter()
            .any(|p| p.phase == Phase::S && p.nslc.cha == "HHN")
    );
}

#[test]
fn batch_size_and_stacking() {
    let tc = event(100.0, 2000.0, 9);
    let a = phasenet().curves(&tc).expect("curves");
    let cfg = PhaseNetConfig {
        batch_size: 1,
        ..Default::default()
    };
    let b = PhaseNet::from_onnx_bytes(model_bytes(), cfg)
        .expect("model")
        .curves(&tc)
        .expect("curves");
    let d =
        a.p.iter()
            .zip(&b.p)
            .filter(|(x, _)| x.is_finite())
            .map(|(x, y)| (x - y).abs())
            .fold(0f32, f32::max);
    assert!(d < 1e-5, "{d}");
    let cfg = PhaseNetConfig {
        stacking: Stacking::Max,
        ..Default::default()
    };
    let m = PhaseNet::from_onnx_bytes(model_bytes(), cfg)
        .expect("model")
        .curves(&tc)
        .expect("curves");
    // the max over windows is never below their mean
    assert!(
        m.p.iter()
            .zip(&a.p)
            .filter(|(x, _)| x.is_finite())
            .all(|(x, y)| x + 1e-6 >= *y)
    );
}

/// Every time `run_with_progress` reported, in order.
fn progress_of(net: &PhaseNet, tc: &ThreeComponent) -> (Vec<f64>, qn_picker::PhaseNetOutput) {
    let seen = std::cell::RefCell::new(Vec::new());
    let out = net
        .run_with_progress(tc, &|t| seen.borrow_mut().push(t))
        .expect("run");
    (seen.into_inner(), out)
}

#[test]
fn progress_reports_the_end_of_each_window_in_order() {
    // 90 s at 100 Hz = 9000 samples: 3001-sample windows overlapping by 1500
    // start at 0, 1501, 3002, 4503 and the end-aligned 5999, so they end on
    // samples 3000, 4501, 6002, 7503, 8999.
    let tc = event(100.0, 2000.0, 21);
    let (seen, out) = progress_of(phasenet(), &tc);
    let want: Vec<f64> = [3000.0, 4501.0, 6002.0, 7503.0, 8999.0]
        .iter()
        .map(|i| T0 + i / 100.0)
        .collect();
    assert_eq!(seen.len(), want.len(), "{seen:?}");
    for (got, want) in seen.iter().zip(&want) {
        assert!((got - want).abs() < 1e-9, "{got} vs {want}");
    }
    assert_eq!(out.stats.windows, want.len());
    // Reporting changes nothing (curves compared bit for bit: NaN ≠ NaN).
    let plain = phasenet().run(&tc).expect("run");
    assert_eq!((&out.picks, out.stats), (&plain.picks, plain.stats));
    let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&out.curves.p), bits(&plain.curves.p));
    assert_eq!(bits(&out.curves.s), bits(&plain.curves.s));
    assert_eq!(
        phasenet().pick_with_progress(&tc, &|_| {}).expect("pick"),
        out.picks
    );

    // A batch of two reports once per batch, at its furthest window.
    let cfg = PhaseNetConfig {
        batch_size: 2,
        ..Default::default()
    };
    let net = PhaseNet::from_onnx_bytes(model_bytes(), cfg).expect("model");
    let (batched, _) = progress_of(&net, &tc);
    let want: Vec<f64> = [4501.0, 7503.0, 8999.0]
        .iter()
        .map(|i| T0 + i / 100.0)
        .collect();
    assert_eq!(batched.len(), want.len(), "{batched:?}");
    for (got, want) in batched.iter().zip(&want) {
        assert!((got - want).abs() < 1e-9, "{got} vs {want}");
    }
}

#[test]
fn progress_only_grows_and_never_passes_the_data() {
    // A gap splits the record: both segments report, in time order, and no
    // report falls inside the gap.
    let mut tc = synth(&Synth {
        rate: 100.0,
        secs: 130.0,
        noise: 30.0,
        p: Some((TP, 2000.0)),
        s: Some((TS, 2500.0)),
        seed: 22,
    });
    for i in 6000..6500 {
        tc.n.as_mut().expect("n").data[i] = f32::NAN;
    }
    let (seen, out) = progress_of(phasenet(), &tc);
    assert_eq!(out.stats.segments, 2);
    assert!(seen.windows(2).all(|w| w[0] < w[1]), "{seen:?}");
    assert!(
        seen.iter().all(|t| !(T0 + 60.0..T0 + 65.0).contains(t)),
        "{seen:?}"
    );
    assert!(seen.iter().any(|t| *t < T0 + 60.0));
    let last_sample = T0 + 12_999.0 / 100.0;
    assert!((seen.last().copied().unwrap() - last_sample).abs() < 1e-9);

    // Resampled 40 Hz input: the model grid's last sample is not after the
    // record's last sample.
    let tc = event(40.0, 2000.0, 23);
    let (seen, _) = progress_of(phasenet(), &tc);
    assert!(!seen.is_empty());
    assert!(seen.windows(2).all(|w| w[0] < w[1]), "{seen:?}");
    let last_input = T0 + (tc.z.len() - 1) as f64 / 40.0;
    assert!(seen.iter().all(|t| *t > T0 && *t <= last_input + 1e-9));

    // Too short for one window, or no data: nothing to report.
    let short = synth(&Synth {
        rate: 100.0,
        secs: 20.0,
        noise: 30.0,
        p: None,
        s: None,
        seed: 24,
    });
    assert!(progress_of(phasenet(), &short).0.is_empty());
    // A bad rate fails before any window.
    let mut bad = event(100.0, 2000.0, 25);
    bad.z.rate = 10.0;
    let called = std::cell::Cell::new(false);
    assert!(
        phasenet()
            .run_with_progress(&bad, &|_| called.set(true))
            .is_err()
    );
    assert!(!called.get());
}
