//! `PhaseNet::pick_stream`: the live grid picker's picks do not depend on how
//! often it is called, never sit at the start of a cut, and restart on gaps
//! and when time goes backwards.

mod common;

use common::*;
use qn_core::{Nslc, Phase, Pick, Trace};
use qn_picker::stream::{STREAM_COMMIT_TAIL_S, STREAM_PREROLL_S};
use qn_picker::{PhaseNet, PhaseNetConfig, StreamState, ThreeComponent};

/// Arrivals (P onset s from the start, P amplitude on Z); S follows 5.5 s
/// later at 1.2× on the horizontals. Strong and weak ones, some close.
const EVENTS: [(f64, f64); 7] = [
    (47.3, 2000.0),
    (121.9, 400.0),
    (190.2, 2500.0),
    (233.7, 150.0),
    (301.1, 900.0),
    (395.55, 3000.0),
    (470.8, 250.0),
];

/// `secs` of seeded noise (σ 30) with [`EVENTS`] at `rate`, from `start`.
fn record(rate: f64, secs: f64, start: f64, seed: u64) -> ThreeComponent {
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
        comps[0].push(z as f32);
        comps[1].push(nn as f32);
        comps[2].push(e as f32);
    }
    let [z, nn, e] = comps;
    let tr = |cha: &str, d: Vec<f32>| Trace::new(Nslc::new("XX", "STR", "", cha), start, rate, d);
    ThreeComponent::new(tr("HHZ", z), Some(tr("HHN", nn)), Some(tr("HHE", e)))
}

/// What a live store keeping `keep` s holds at `now`.
fn live(tc: &ThreeComponent, now: f64, keep: f64) -> Option<ThreeComponent> {
    let cut = |t: &Trace| t.slice(now - keep, now - 0.5 / t.rate);
    Some(ThreeComponent::new(
        cut(&tc.z)?,
        tc.n.as_ref().and_then(cut),
        tc.e.as_ref().and_then(cut),
    ))
}

/// Every pick of calls at `first`, `first + step`, … up to `last`.
fn run(net: &PhaseNet, tc: &ThreeComponent, first: f64, last: f64, step: f64) -> Vec<Pick> {
    let mut state = StreamState::new();
    let mut picks = Vec::new();
    let mut now = first;
    while now <= last + 1e-9 {
        if let Some(l) = live(tc, now, 300.0) {
            let out = net
                .pick_stream(&mut state, &l, &|| {}, &|_| {})
                .expect("stream");
            picks.extend(out.picks);
        }
        now += step;
    }
    picks
}

fn same_picks(a: &[Pick], b: &[Pick]) -> Result<(), String> {
    if a.len() != b.len() {
        return Err(format!("{} picks vs {}", a.len(), b.len()));
    }
    for (x, y) in a.iter().zip(b) {
        if x.phase != y.phase
            || (x.time - y.time).abs() > 0.01
            || (x.probability.unwrap() - y.probability.unwrap()).abs() > 1e-4
        {
            return Err(format!("{x:?}\nvs\n{y:?}"));
        }
    }
    Ok(())
}

fn summary(picks: &[Pick], t0: f64) -> Vec<String> {
    picks
        .iter()
        .map(|p| {
            format!(
                "{}{:.2} p{:.2} snr{:.1}",
                p.phase,
                p.time - t0,
                p.probability.unwrap_or(f32::NAN),
                p.snr.unwrap_or(f32::NAN)
            )
        })
        .collect()
}

#[test]
fn picks_do_not_depend_on_the_cadence() {
    let net = phasenet();
    for (rate, seed) in [(100.0, 1), (40.0, 2)] {
        let tc = record(rate, 560.0, T0, seed);
        let first = T0 + 15.0;
        let last = T0 + 600.0;
        let five = run(net, &tc, first, last, 5.0);
        let thirty = run(net, &tc, first, last, 30.0);
        let odd = run(net, &tc, first, last, 13.7);
        println!("{rate} Hz, every 5 s: {:?}", summary(&five, T0));
        same_picks(&five, &thirty).unwrap_or_else(|e| panic!("{rate} Hz, 5 s vs 30 s: {e}"));
        same_picks(&five, &odd).unwrap_or_else(|e| panic!("{rate} Hz, 5 s vs 13.7 s: {e}"));
        // The strong arrivals are all there, P and S.
        for &(tp, a) in &EVENTS {
            if a < 900.0 {
                continue;
            }
            for (ph, t) in [(Phase::P, tp), (Phase::S, tp + 5.5)] {
                assert!(
                    five.iter()
                        .any(|p| p.phase == ph && (p.time - T0 - t).abs() < 0.3),
                    "{rate} Hz: no {ph} near {t}"
                );
            }
        }
        // Every pick passed the gates.
        let cfg = net.config();
        for p in &five {
            let thr = if p.phase == Phase::P {
                cfg.p_threshold
            } else {
                cfg.s_threshold
            };
            assert!(f64::from(p.probability.unwrap()) > thr, "{p:?}");
            assert!(f64::from(p.snr.expect("snr")) >= cfg.min_snr, "{p:?}");
        }
        // The batch run over the whole record finds the same arrivals (its
        // windows lie elsewhere, so an emergent peak may move a little).
        let batch = net.pick(&tc).expect("batch");
        println!("{rate} Hz, batch: {:?}", summary(&batch, T0));
        for p in &five {
            assert!(
                batch
                    .iter()
                    .any(|b| b.phase == p.phase && (b.time - p.time).abs() < 0.3),
                "{rate} Hz: stream pick {p:?} not in the batch run"
            );
        }
    }
}

#[test]
fn nothing_is_picked_near_a_cut_start_and_gaps_restart() {
    let net = phasenet();
    let mut tc = record(100.0, 560.0, T0, 3);
    // A 7 s hole in N at 180 s: after the 121.9 s event, before the 190.2 s one.
    let n = tc.n.as_mut().expect("n");
    n.data[18_000..18_700].fill(f32::NAN);
    let gap_end = T0 + 187.0;
    let picks = run(net, &tc, T0 + 15.0, T0 + 600.0, 5.0);
    println!("{:?}", summary(&picks, T0));
    assert!(!picks.is_empty());
    for p in &picks {
        // Not within 20 s of the data's start, nor of the gap's end.
        assert!(p.time >= T0 + STREAM_PREROLL_S + 2.5, "{p:?}");
        assert!(
            !(gap_end..gap_end + STREAM_PREROLL_S + 2.5).contains(&p.time),
            "{p:?}"
        );
        assert!(!(T0 + 180.0..gap_end).contains(&p.time), "{p:?}");
    }
    // The 190.2 s P is 3.2 s after the gap: the restart skips it; the
    // 395.55 s event is found.
    assert!(!picks.iter().any(|p| (p.time - T0 - 190.2).abs() < 1.0));
    assert!(picks.iter().any(|p| (p.time - T0 - 395.55).abs() < 0.2));
    // Same with 30 s calls.
    let thirty = run(net, &tc, T0 + 15.0, T0 + 600.0, 30.0);
    same_picks(&picks, &thirty).unwrap();
}

#[test]
fn commit_point_lags_by_a_window_and_the_tail() {
    let net = phasenet();
    let tc = record(100.0, 200.0, T0, 4);
    let mut state = StreamState::new();
    // Less than the pre-roll, a window and the tail: nothing committed.
    let l = live(&tc, T0 + 60.0, 300.0).unwrap();
    let out = net.pick_stream(&mut state, &l, &|| {}, &|_| {}).unwrap();
    assert_eq!(out.restarts, 1);
    let commit = state.commit_time().unwrap();
    let d = net.grid_stride_s();
    // The first window starts on the grid at least 20 s into the data.
    assert!(commit >= T0 + STREAM_PREROLL_S && commit < T0 + STREAM_PREROLL_S + d + 0.01);
    assert!(
        ((commit / d).round() * d - commit).abs() < 0.006,
        "on the grid"
    );
    assert!(state.curve_start().unwrap() - commit > 2.49);
    // Data to 100 s: windows up to the one ending 3 s before it are run.
    let ran = std::cell::RefCell::new(Vec::new());
    let started = std::cell::Cell::new(0);
    let l = live(&tc, T0 + 100.0, 300.0).unwrap();
    let out = net
        .pick_stream(&mut state, &l, &|| started.set(started.get() + 1), &|t| {
            ran.borrow_mut().push(t)
        })
        .unwrap();
    let ran = ran.into_inner();
    assert_eq!(started.get(), 1, "on_start once, before the first window");
    assert_eq!(out.windows, ran.len());
    assert!(!ran.is_empty() && ran.windows(2).all(|w| w[1] > w[0]));
    assert!(*ran.last().unwrap() + STREAM_COMMIT_TAIL_S <= T0 + 100.0);
    let (from, to) = out.committed.expect("committed");
    assert!((from - commit).abs() < 1e-9);
    assert!(to <= *ran.last().unwrap() - 15.0 + 0.02, "{to} vs {ran:?}");
    for p in &out.picks {
        assert!((from..to).contains(&p.time), "{p:?}");
        assert!(net.stream_commit_time(p.time) <= T0 + 100.0 + 0.01);
    }
    // The same data again: nothing new, no window run.
    let out = net
        .pick_stream(&mut state, &l, &|| panic!("no window"), &|_| {})
        .unwrap();
    assert!(out.picks.is_empty() && out.windows == 0 && out.committed.is_none());
    assert_eq!(out.restarts, 0);
    assert!(state.windows_kept() <= 4, "{}", state.windows_kept());
}

#[test]
fn time_going_backwards_starts_over() {
    let net = phasenet();
    let tc = record(100.0, 300.0, T0, 5);
    let mut state = StreamState::new();
    let mut first = Vec::new();
    for now in [100.0, 160.0, 220.0] {
        let l = live(&tc, T0 + now, 300.0).unwrap();
        first.extend(
            net.pick_stream(&mut state, &l, &|| {}, &|_| {})
                .unwrap()
                .picks,
        );
    }
    assert!(first.iter().any(|p| (p.time - T0 - 47.3).abs() < 0.2));
    // A replay restarted at the beginning: data end before the commit point.
    let mut again = Vec::new();
    for (k, now) in [100.0, 160.0, 220.0].into_iter().enumerate() {
        let l = live(&tc, T0 + now, 300.0).unwrap();
        let out = net.pick_stream(&mut state, &l, &|| {}, &|_| {}).unwrap();
        assert_eq!(out.restarts, usize::from(k == 0), "at {now}");
        again.extend(out.picks);
    }
    same_picks(&first, &again).unwrap();
    // A rate change starts over too.
    let slow = record(40.0, 300.0, T0, 5);
    let l = live(&slow, T0 + 220.0, 300.0).unwrap();
    let out = net.pick_stream(&mut state, &l, &|| {}, &|_| {}).unwrap();
    assert_eq!(out.restarts, 1);
    assert!(out.picks.iter().any(|p| (p.time - T0 - 47.3).abs() < 0.2));
    state.reset();
    assert!(state.commit_time().is_none());
}

#[test]
fn thresholds_apply_to_the_stream() {
    // Raised thresholds keep a subset of the default picks.
    let tc = record(100.0, 560.0, T0, 6);
    let base = run(phasenet(), &tc, T0 + 15.0, T0 + 600.0, 30.0);
    let strict = PhaseNet::from_onnx_bytes(
        model_bytes(),
        PhaseNetConfig {
            p_threshold: 0.9,
            s_threshold: 0.9,
            ..Default::default()
        },
    )
    .unwrap();
    let few = run(&strict, &tc, T0 + 15.0, T0 + 600.0, 30.0);
    assert!(few.len() < base.len(), "{} vs {}", few.len(), base.len());
    for p in &few {
        assert!(p.probability.unwrap() > 0.9);
        assert!(
            base.iter()
                .any(|b| b.phase == p.phase && (b.time - p.time).abs() < 0.05)
        );
    }
}
