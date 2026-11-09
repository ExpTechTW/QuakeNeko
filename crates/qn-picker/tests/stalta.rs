//! The classic STA/LTA + AIC picker on synthetic records with known onsets.

mod common;

use common::*;
use qn_core::{Nslc, Onset, Phase, PickSource, Polarity, Trace};
use qn_picker::{PickerError, StaLtaConfig, StaLtaKind, StaLtaPicker, ThreeComponent};

/// Noise σ = 1 plus a P on Z at `tp` and an S on N/E at `ts`: decaying
/// sinusoid bursts that start exactly at the onset, with peak amplitude
/// `snr` × σ (P: 6 Hz, S: 3 Hz, 1.5× larger).
fn record(
    rate: f64,
    secs: f64,
    tp: f64,
    ts: Option<f64>,
    snr: f64,
    sign: f64,
    seed: u64,
) -> ThreeComponent {
    let n = (secs * rate).round() as usize;
    let mut rng = Rng::new(seed);
    let mut c: [Vec<f32>; 3] = [
        Vec::with_capacity(n),
        Vec::with_capacity(n),
        Vec::with_capacity(n),
    ];
    // the burst's peak is ~0.75 of its envelope's
    let a = snr / 0.75;
    for i in 0..n {
        let t = i as f64 / rate;
        let p = a * burst(t, tp, 6.0, 0.4);
        let s = ts.map_or(0.0, |ts| 1.5 * a * burst(t, ts, 3.0, 1.0));
        c[0].push((rng.normal() + sign * p + 0.2 * s + 500.0) as f32);
        c[1].push((rng.normal() + 0.3 * p + s - 20.0) as f32);
        c[2].push((rng.normal() + 0.2 * p + 0.8 * s) as f32);
    }
    let [z, nn, e] = c;
    let tr = |cha: &str, d| Trace::new(Nslc::new("XX", "CLS", "", cha), T0, rate, d);
    ThreeComponent::new(tr("HHZ", z), Some(tr("HHN", nn)), Some(tr("HHE", e)))
}

fn picker() -> StaLtaPicker {
    StaLtaPicker::new(StaLtaConfig::default()).expect("picker")
}

#[test]
fn p_within_two_samples_at_snr_10() {
    let (tp, ts) = (40.0, 45.0);
    let mut worst = (0.0f64, 0.0f64);
    for seed in 0..20 {
        let picks = picker()
            .pick(&record(100.0, 90.0, tp, Some(ts), 10.0, 1.0, seed))
            .expect("pick");
        let p: Vec<_> = picks.iter().filter(|p| p.phase == Phase::P).collect();
        let s: Vec<_> = picks.iter().filter(|p| p.phase == Phase::S).collect();
        assert_eq!((p.len(), s.len()), (1, 1), "seed {seed}: {picks:?}");
        let ep = (p[0].time - T0 - tp) * 100.0;
        let es = (s[0].time - T0 - ts) * 100.0;
        println!(
            "seed {seed:2}: P {ep:+.0} samples (σ {:.3} s, w{}), S {es:+.0} samples (σ {:.3} s, w{})",
            p[0].uncertainty, p[0].weight, s[0].uncertainty, s[0].weight
        );
        worst = (worst.0.max(ep.abs()), worst.1.max(es.abs()));
    }
    println!("worst: P {} samples, S {} samples", worst.0, worst.1);
    assert!(worst.0 <= 2.0, "P error {} samples", worst.0);
    assert!(worst.1 <= 5.0, "S error {} samples", worst.1);
}

#[test]
fn picks_carry_source_weight_and_channels() {
    let picks = picker()
        .pick(&record(100.0, 90.0, 40.0, Some(45.0), 10.0, 1.0, 1))
        .expect("pick");
    let p = picks.iter().find(|p| p.phase == Phase::P).expect("P");
    let s = picks.iter().find(|p| p.phase == Phase::S).expect("S");
    assert_eq!(p.source, PickSource::StaLta);
    assert_eq!(p.probability, None);
    assert_eq!(p.nslc.cha, "HHZ");
    assert_eq!(s.nslc.cha, "HHN");
    assert_eq!(p.polarity, Polarity::Up);
    assert_eq!(p.onset, Onset::Impulsive);
    assert_eq!(s.polarity, Polarity::Unknown);
    assert!(p.weight <= 1 && s.weight <= 1);
    assert_eq!(
        p.weight,
        qn_core::pick::weight_code(p.uncertainty, &qn_core::pick::DEFAULT_WEIGHT_BOUNDS)
    );
}

#[test]
fn down_first_motion() {
    let picks = picker()
        .pick(&record(100.0, 90.0, 40.0, None, 20.0, -1.0, 2))
        .expect("pick");
    let p = picks.iter().find(|p| p.phase == Phase::P).expect("P");
    assert_eq!(p.polarity, Polarity::Down);
    let cfg = StaLtaConfig {
        polarity: false,
        ..Default::default()
    };
    let p = StaLtaPicker::new(cfg)
        .expect("picker")
        .pick(&record(100.0, 90.0, 40.0, None, 20.0, -1.0, 2))
        .expect("pick");
    assert_eq!(p[0].polarity, Polarity::Unknown);
    assert_eq!(p[0].onset, Onset::Impulsive); // from the SNR
}

#[test]
fn no_picks_on_pure_noise() {
    for seed in 0..5 {
        for kind in [StaLtaKind::Classic, StaLtaKind::Recursive] {
            let p = StaLtaPicker::new(StaLtaConfig {
                kind,
                ..Default::default()
            })
            .expect("picker");
            let picks = p
                .pick(&record(100.0, 300.0, 1e9, None, 0.0, 1.0, 100 + seed))
                .expect("pick");
            assert!(picks.is_empty(), "seed {seed} {kind:?}: {picks:?}");
        }
    }
}

#[test]
fn lower_snr_means_larger_uncertainty() {
    let pick_at = |snr: f64| {
        let picks = picker()
            .pick(&record(100.0, 90.0, 40.0, None, snr, 1.0, 3))
            .expect("pick");
        picks.into_iter().find(|p| p.phase == Phase::P).expect("P")
    };
    let (hi, lo) = (pick_at(40.0), pick_at(4.0));
    assert!(
        lo.uncertainty > hi.uncertainty,
        "{} vs {}",
        lo.uncertainty,
        hi.uncertainty
    );
    assert!(lo.weight >= hi.weight);
    assert!((lo.time - T0 - 40.0).abs() < 0.05);
}

#[test]
fn recursive_sta_lta_also_picks() {
    let p = StaLtaPicker::new(StaLtaConfig {
        kind: StaLtaKind::Recursive,
        ..Default::default()
    })
    .expect("picker");
    let picks = p
        .pick(&record(100.0, 90.0, 40.0, Some(45.0), 10.0, 1.0, 4))
        .expect("pick");
    let pp = picks.iter().find(|p| p.phase == Phase::P).expect("P");
    assert!((pp.time - T0 - 40.0).abs() <= 0.02);
}

#[test]
fn s_window_follows_vp_vs() {
    // S − P = 25 s: beyond the default 150 km bound (18.25 s), within 250 km.
    let tc = record(100.0, 120.0, 40.0, Some(65.0), 10.0, 1.0, 5);
    let picks = picker().pick(&tc).expect("pick");
    assert!(
        !picks
            .iter()
            .any(|p| p.phase == Phase::S && (p.time - T0 - 65.0).abs() < 0.1),
        "{picks:?}"
    );
    let far = StaLtaPicker::new(StaLtaConfig {
        max_distance_km: 250.0,
        ..Default::default()
    })
    .expect("picker");
    let picks = far.pick(&tc).expect("pick");
    let s = picks.iter().find(|p| p.phase == Phase::S).expect("S");
    assert!((s.time - T0 - 65.0).abs() <= 0.02);
    // A known distance centres the window: S − P = d / vp · (vp/vs − 1).
    let d = 25.0 / (0.73 / 6.0);
    let picks = picker().pick_with_distance(&tc, Some(d)).expect("pick");
    let s = picks
        .iter()
        .find(|p| p.phase == Phase::S)
        .expect("S with distance");
    assert!((s.time - T0 - 65.0).abs() <= 0.02);
    let cfg = StaLtaConfig {
        pick_s: false,
        ..Default::default()
    };
    let picks = StaLtaPicker::new(cfg)
        .expect("picker")
        .pick(&record(100.0, 90.0, 40.0, Some(45.0), 10.0, 1.0, 5))
        .expect("pick");
    assert!(picks.iter().all(|p| p.phase == Phase::P));
}

#[test]
fn vertical_only_and_gaps() {
    let full = record(100.0, 150.0, 40.0, Some(45.0), 10.0, 1.0, 6);
    let picks = picker()
        .pick(&ThreeComponent::vertical_only(full.z.clone()))
        .expect("pick");
    assert_eq!(picks.len(), 1);
    assert_eq!(picks[0].phase, Phase::P);
    // a NaN gap: segments are picked independently, nothing in the gap
    let mut tc = full;
    for v in &mut tc.z.data[7000..7300] {
        *v = f32::NAN;
    }
    let picks = picker().pick(&tc).expect("pick");
    assert!(
        picks
            .iter()
            .any(|p| p.phase == Phase::P && (p.time - T0 - 40.0).abs() < 0.02)
    );
    assert!(
        picks
            .iter()
            .all(|p| !(p.time > T0 + 70.0 && p.time < T0 + 73.0))
    );
}

#[test]
fn other_sample_rates() {
    for (rate, tol) in [(40.0, 2.0 / 40.0), (200.0, 2.0 / 200.0), (20.0, 2.0 / 20.0)] {
        let picks = picker()
            .pick(&record(rate, 90.0, 40.0, Some(45.0), 10.0, 1.0, 7))
            .expect("pick");
        let p = picks
            .iter()
            .find(|p| p.phase == Phase::P)
            .unwrap_or_else(|| panic!("{rate} Hz: {picks:?}"));
        println!("{rate} Hz: P error {:+.4} s", p.time - T0 - 40.0);
        assert!(
            (p.time - T0 - 40.0).abs() <= tol,
            "{rate} Hz: {}",
            p.time - T0 - 40.0
        );
    }
}

#[test]
fn errors_and_short_records() {
    let mut tc = record(100.0, 30.0, 20.0, None, 10.0, 1.0, 8);
    for t in [Some(&mut tc.z), tc.n.as_mut(), tc.e.as_mut()]
        .into_iter()
        .flatten()
    {
        t.rate = 4.0; // the 2 Hz high-pass corner needs more than 4 Hz
    }
    assert!(matches!(
        picker().pick(&tc),
        Err(PickerError::UnsupportedRate { .. })
    ));
    let mut tc = record(100.0, 30.0, 20.0, None, 10.0, 1.0, 8);
    tc.n.as_mut().expect("n").rate = 50.0;
    assert!(matches!(
        picker().pick(&tc),
        Err(PickerError::RateMismatch { .. })
    ));
    let mut tc = record(100.0, 30.0, 20.0, None, 10.0, 1.0, 8);
    tc.z.rate = -1.0;
    assert!(picker().pick(&tc).is_err());
    // shorter than the LTA: nothing, no error
    let tc = record(100.0, 8.0, 4.0, None, 10.0, 1.0, 8);
    assert!(picker().pick(&tc).expect("pick").is_empty());
    assert!(
        StaLtaPicker::new(StaLtaConfig {
            sta_s: -1.0,
            ..Default::default()
        })
        .is_err()
    );
    assert_eq!(picker().config(), &StaLtaConfig::default());
}

#[test]
fn real_m5_onsets_agree_with_seisbench() {
    // ECB (accelerometer) and EAH (borehole broadband): the classic P within
    // 0.1 s of SeisBench PhaseNet's.
    for (sta, setting) in [("ECB", "hp1"), ("EAH", "hp1")] {
        let (tc, meta) = station(sta);
        let picks = picker().pick(&tc).expect("pick");
        let sb_p = meta["settings"][setting]["picks"]
            .as_array()
            .expect("picks")
            .iter()
            .filter(|p| p["phase"] == "P")
            .max_by(|a, b| {
                a["peak_value"]
                    .as_f64()
                    .expect("v")
                    .total_cmp(&b["peak_value"].as_f64().expect("v"))
            })
            .and_then(|p| p["peak_time"].as_f64())
            .expect("SeisBench P");
        let p = picks
            .iter()
            .filter(|p| p.phase == Phase::P)
            .min_by(|a, b| (a.time - sb_p).abs().total_cmp(&(b.time - sb_p).abs()))
            .expect("classic P");
        println!(
            "{sta}: classic P − SeisBench P = {:+.3} s ({} picks: {:?})",
            p.time - sb_p,
            picks.len(),
            picks
                .iter()
                .map(|p| (p.phase, p.time - tc.z.start))
                .collect::<Vec<_>>()
        );
        assert!((p.time - sb_p).abs() < 0.1, "{sta}: {}", p.time - sb_p);
    }
}
