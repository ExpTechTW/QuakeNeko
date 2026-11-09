//! Behaviour of the locator on synthetic Taiwan-like networks: exact
//! recovery, noise, weighting, the residual gate, fixed depth, degenerate
//! input and the summary fields.

mod common;

use common::*;
use qn_core::geo;
use qn_core::traveltime::{Homogeneous, Receiver, Source, TravelTime, TravelTimeModel};
use qn_core::{Hypocenter, Nslc, Phase, Pick};
use qn_locate::*;

const T0: f64 = 1_700_000_000.0; // origin times at a present-day epoch

fn hom() -> Homogeneous {
    Homogeneous::new(6.0, 3.5)
}

fn cfg() -> LocateConfig {
    LocateConfig::default()
}

fn run(
    model: &dyn TravelTimeModel,
    obs: &[Observation],
    start: Option<Hypocenter>,
    c: &LocateConfig,
) -> Location {
    locate_detailed(model, obs, start, c).expect("location")
}

/// A start 30–40 km from the event at 10 km depth.
fn start_near(ev: &Hypocenter) -> Option<Hypocenter> {
    Some(hypo(ev.lat + 0.3, ev.lon - 0.25, 10.0, 0.0))
}

fn assert_exact(l: &Location, ev: &Hypocenter, what: &str) {
    let (epi, dz, dt) = errors(l, ev);
    assert!(
        epi <= 1e-3 && dz <= 1e-3 && dt <= 1e-3,
        "{what}: epi {epi:.2e} km dz {dz:.2e} km dt {dt:.2e} s ({:?})",
        l.origin.hypo
    );
    assert!(l.origin.rms < 1e-3, "{what}: rms {}", l.origin.rms);
    assert!(l.origin.converged, "{what}: not converged");
}

// --- exact recovery --------------------------------------------------------

#[test]
fn noiseless_recovery_homogeneous() {
    let m = hom();
    let net = network();
    for ev in [
        hypo(23.80, 121.20, 8.0, T0),   // inland, shallow
        hypo(23.40, 120.70, 2.0, T0),   // very shallow, under the stations
        hypo(24.60, 122.00, 70.0, T0),  // Ryukyu slab, deep, north-east of the network
        hypo(23.10, 121.00, 150.0, T0), // deep under the network
        hypo(23.75, 121.85, 16.3, T0),  // offshore Hualien, all stations to the west
        hypo(22.30, 122.00, 25.0, T0),  // offshore south-east, outside the network
    ] {
        let obs = synth(&m, &ev, &net, &PS, 0.0, None, 250.0);
        let l = run(&m, &obs, start_near(&ev), &cfg());
        assert_exact(&l, &ev, &format!("{ev:?}"));
        assert_eq!(l.origin.velocity_model, "homogeneous");
        assert_eq!(l.origin.method, METHOD);
    }
}

#[test]
fn noiseless_recovery_layered() {
    let m = TwoLayer::taiwanish();
    let net = network();
    for ev in [
        hypo(23.80, 121.20, 8.0, T0),  // in the layer: head waves beyond ~40 km
        hypo(24.10, 121.00, 15.0, T0), // in the layer, near the interface
        hypo(23.40, 120.90, 35.0, T0), // in the half-space
        hypo(24.60, 122.00, 70.0, T0), // deep, outside the network
        hypo(23.75, 121.85, 16.3, T0), // offshore
    ] {
        let obs = synth(&m, &ev, &net, &PS, 0.0, None, 250.0);
        let l = run(&m, &obs, start_near(&ev), &cfg());
        assert_exact(&l, &ev, &format!("layered {ev:?}"));
        assert_eq!(l.origin.velocity_model, "two-layer test");
    }
}

#[test]
fn two_layer_test_model_partials_match_finite_differences() {
    let m = TwoLayer::taiwanish();
    let r = receiver("TW.X", 24.0, 121.5, 0.4);
    for (lat, lon, z) in [
        (23.8, 121.2, 8.0),
        (23.9, 121.4, 12.0),
        (23.5, 121.0, 35.0),
        (24.5, 122.1, 70.0),
    ] {
        for phase in PS {
            let s = Source {
                lat,
                lon,
                depth_km: z,
            };
            let tt = m.travel_time(phase, &s, &r).unwrap();
            let p = geo::LocalProjection::new(lat, lon);
            let h = 1e-3;
            let at = |x: f64, y: f64, dz: f64| {
                let (la, lo) = p.to_latlon(x, y);
                m.travel_time(
                    phase,
                    &Source {
                        lat: la,
                        lon: lo,
                        depth_km: z + dz,
                    },
                    &r,
                )
                .unwrap()
                .time
            };
            let fd = [
                (at(h, 0.0, 0.0) - at(-h, 0.0, 0.0)) / (2.0 * h),
                (at(0.0, h, 0.0) - at(0.0, -h, 0.0)) / (2.0 * h),
                (at(0.0, 0.0, h) - at(0.0, 0.0, -h)) / (2.0 * h),
            ];
            for (a, b) in [tt.dtdx, tt.dtdy, tt.dtdz].iter().zip(fd) {
                assert!((a - b).abs() < 1e-5, "{phase} at {z} km: {a} vs {b}");
            }
        }
    }
    // Continuity across the interface and at the head-wave crossover.
    let (a, ..) = two_layer_first_arrival(5.6, 7.2, 20.0, 50.0, 20.0);
    let (b, ..) = two_layer_first_arrival(5.6, 7.2, 20.0, 50.0, 20.0 + 1e-9);
    assert!((a - b).abs() < 1e-8);
    assert_eq!(
        two_layer_first_arrival(5.6, 7.2, 20.0, 0.0, 0.0),
        (0.0, 0.0, 1.0 / 5.6)
    );
}

#[test]
fn noiseless_recovery_without_start_and_p_only() {
    let m = hom();
    let net = network();
    let ev = hypo(23.40, 120.70, 11.0, T0);
    let obs = synth(&m, &ev, &net, &PS, 0.0, None, 250.0);
    let l = run(&m, &obs, None, &cfg());
    assert_exact(&l, &ev, "station-centroid start");
    let obs = synth(&m, &ev, &net, &[Phase::P], 0.0, None, 250.0);
    let l = run(&m, &obs, start_near(&ev), &cfg());
    assert_exact(&l, &ev, "P only");
    assert_eq!(l.origin.n_s, 0);
    // Five P arrivals: just more phases than unknowns.
    let few: Vec<Receiver> = [4, 5, 6, 9, 11].iter().map(|&i| net[i].clone()).collect();
    let ev = hypo(23.70, 121.00, 15.0, T0);
    let obs = synth(&m, &ev, &few, &[Phase::P], 0.0, None, 250.0);
    let l = run(&m, &obs, start_near(&ev), &cfg());
    assert_exact(&l, &ev, "five P");
    assert_eq!((l.origin.n_p, l.origin.n_stations), (5, 5));
}

#[test]
fn absolute_epoch_and_parallel_trials() {
    let m = hom();
    let ev = hypo(23.80, 121.20, 8.0, 1.8e9 + 0.123_456);
    let obs = synth(&m, &ev, &network(), &PS, 0.0, None, 250.0);
    let seq = run(&m, &obs, start_near(&ev), &cfg());
    assert_exact(&seq, &ev, "epoch");
    let par = run(
        &m,
        &obs,
        start_near(&ev),
        &LocateConfig {
            parallel: true,
            ..cfg()
        },
    );
    assert_eq!(format!("{seq:?}"), format!("{par:?}"));
    // 2 epicentres × (the 10 km start depth + the 5 trial depths more than
    // 2 km from it).
    assert_eq!(seq.starts, 12);
}

// --- noise -----------------------------------------------------------------

/// Mean epicentral error, mean depth error, mean ERH, mean ERZ over seeds.
fn noisy_stats(noise: f64, c: &LocateConfig) -> (f64, f64, f64, f64) {
    let m = hom();
    let net = network();
    let ev = hypo(23.60, 121.00, 12.0, T0);
    let n = 12;
    let (mut e, mut z, mut h, mut v) = (0.0, 0.0, 0.0, 0.0);
    for seed in 0..n {
        let mut rng = Rng::new(1000 + seed);
        let obs = synth(&m, &ev, &net, &PS, noise, Some(&mut rng), 250.0);
        let l = run(&m, &obs, start_near(&ev), c);
        let (epi, dz, _) = errors(&l, &ev);
        e += epi;
        z += dz;
        h += l.origin.erh_km;
        v += l.origin.erz_km;
    }
    let k = n as f64;
    (e / k, z / k, h / k, v / k)
}

#[test]
fn noisy_recovery_and_errors_scale_with_noise() {
    // Without the reading-error floor ERH/ERZ follow the residuals.
    let raw = LocateConfig {
        min_reading_err: 1e-9,
        ..cfg()
    };
    let (e1, z1, h1, v1) = noisy_stats(0.05, &raw);
    let (e2, z2, h2, v2) = noisy_stats(0.2, &raw);
    eprintln!(
        "σ 0.05: epi {e1:.3} dz {z1:.3} ERH {h1:.3} ERZ {v1:.3}; σ 0.2: epi {e2:.3} dz {z2:.3} ERH {h2:.3} ERZ {v2:.3}"
    );
    assert!(e1 < 0.5 && z1 < 1.0, "σ 0.05: epi {e1} dz {z1}");
    assert!(e2 < 2.0 && z2 < 4.0, "σ 0.2: epi {e2} dz {z2}");
    let (rh, rv) = (h2 / h1, v2 / v1);
    assert!(
        (2.5..6.0).contains(&rh) && (2.5..6.0).contains(&rv),
        "ERH ×{rh} ERZ ×{rv}"
    );
    // The reported errors are realistic: mean error within ~2 ERH/ERZ.
    assert!(
        e1 < 2.0 * h1 && e2 < 2.0 * h2,
        "epi {e1}/{e2} vs ERH {h1}/{h2}"
    );
    assert!(
        z1 < 2.0 * v1 && z2 < 2.0 * v2,
        "dz {z1}/{z2} vs ERZ {v1}/{v2}"
    );
    // The default floor (0.1 s per reading) keeps a quiet event's errors up.
    let (_, _, hf, vf) = noisy_stats(0.01, &cfg());
    let (_, _, hr, vr) = noisy_stats(0.01, &raw);
    eprintln!("σ 0.01: floor ERH {hf:.3} ERZ {vf:.3}, raw ERH {hr:.3} ERZ {vr:.3}");
    assert!(
        hf > 3.0 * hr && vf > 3.0 * vr,
        "floor {hf}/{vf} raw {hr}/{vr}"
    );
}

#[test]
fn noiseless_errors_come_from_the_reading_error_floor() {
    let m = hom();
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let obs = synth(&m, &ev, &network(), &PS, 0.0, None, 250.0);
    let a = run(&m, &obs, start_near(&ev), &cfg());
    let b = run(
        &m,
        &obs,
        start_near(&ev),
        &LocateConfig {
            min_reading_err: 0.2,
            ..cfg()
        },
    );
    assert!(a.origin.erh_km > 0.0 && a.origin.erz_km > 0.0);
    // ERH/ERZ scale linearly with the floor when the fit is perfect.
    assert!((b.origin.erh_km / a.origin.erh_km - 2.0).abs() < 1e-3);
    assert!((b.origin.erz_km / a.origin.erz_km - 2.0).abs() < 1e-3);
    let c = a.covariance.unwrap();
    let erh = c[0][0].sqrt().hypot(c[1][1].sqrt());
    assert!((erh - a.origin.erh_km).abs() < 1e-12);
    assert!((c[2][2].sqrt() - a.origin.erz_km).abs() < 1e-12);
    for (r, row) in c.iter().enumerate() {
        for (k, v) in row.iter().enumerate() {
            assert!(
                (v - c[k][r]).abs() < 1e-9 * c[r][r].abs().max(1e-12),
                "covariance not symmetric"
            );
        }
    }
}

// --- the residual gate and residual weighting --------------------------------

#[test]
fn outlier_is_removed_by_the_gate() {
    let m = hom();
    let ev = hypo(23.30, 121.40, 12.0, T0);
    let mut rng = Rng::new(7);
    let mut obs = synth(&m, &ev, &network(), &PS, 0.03, Some(&mut rng), 250.0);
    let bad = [2, 9, 20]; // two P and one S arrival, gross errors
    for (k, &i) in bad.iter().enumerate() {
        obs[i].time += 4.0 + 2.0 * k as f64;
    }
    let l = run(&m, &obs, start_near(&ev), &cfg());
    let (epi, dz, dt) = errors(&l, &ev);
    assert!(
        epi < 0.3 && dz < 1.0 && dt < 0.1,
        "epi {epi} dz {dz} dt {dt}"
    );
    for &i in &bad {
        let a = &l.origin.arrivals[i];
        assert!(!a.used && a.weight == 0.0, "outlier {i} kept: {a:?}");
        assert!(a.residual > 3.5, "outlier {i} residual {}", a.residual);
    }
    assert!(l.origin.rms < 0.1);
    assert_eq!(
        l.origin.n_phases(),
        l.origin.arrivals.iter().filter(|a| a.used).count()
    );
}

#[test]
fn small_outlier_is_kept_but_down_weighted() {
    let m = hom();
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let mut obs = synth(&m, &ev, &network(), &PS, 0.0, None, 250.0);
    // Inside the 1 s P gate floor: kept, but Cauchy-weighted.
    let i = obs
        .iter()
        .position(|o| o.receiver.id == "TW.SML" && o.phase == Phase::P)
        .unwrap();
    obs[i].time += 0.8;
    let l = run(&m, &obs, start_near(&ev), &cfg());
    let a = &l.origin.arrivals[i];
    assert!(a.used, "{a:?}");
    let full = l
        .origin
        .arrivals
        .iter()
        .filter(|b| b.used && b.phase == Some(Phase::P) && b.distance_km < 50.0)
        .map(|b| b.weight)
        .fold(0.0, f64::max);
    assert!(
        a.weight < 0.5 * full,
        "outlier weight {} vs {full}",
        a.weight
    );
    let (epi, dz, _) = errors(&l, &ev);
    assert!(epi < 0.2 && dz < 0.5, "epi {epi} dz {dz}");
    // Huber keeps more of its weight than Cauchy does.
    let h = run(
        &m,
        &obs,
        start_near(&ev),
        &LocateConfig {
            loss: Loss::Huber,
            ..cfg()
        },
    );
    assert!(h.origin.arrivals[i].weight > a.weight);
}

#[test]
fn gate_never_drops_below_four_arrivals() {
    let m = hom();
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let mut rng = Rng::new(3);
    let net = network();
    let five: Vec<Receiver> = [3, 5, 6, 7, 10, 11]
        .iter()
        .map(|&i| net[i].clone())
        .collect();
    let mut obs = synth(&m, &ev, &five, &[Phase::P], 0.02, Some(&mut rng), 250.0);
    obs[0].time += 5.0;
    obs[1].time -= 4.0;
    obs[2].time += 3.0;
    let l = run(&m, &obs, start_near(&ev), &cfg());
    assert!(l.origin.n_phases() >= 4, "{}", l.origin.n_phases());
}

// --- a-priori and distance weights ------------------------------------------

/// Final weights of the noiseless event, keyed by (station, phase).
fn weights(l: &Location, phase: Phase) -> Vec<(f64, f64)> {
    l.origin
        .arrivals
        .iter()
        .filter(|a| a.phase == Some(phase))
        .map(|a| (a.distance_km, a.weight))
        .collect()
}

#[test]
fn s_arrivals_are_down_weighted() {
    let m = hom();
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let mut obs = synth(&m, &ev, &network(), &PS, 0.0, None, 250.0);
    for o in obs.iter_mut().filter(|o| o.receiver.id == "TW.SML") {
        o.weight = 0.75; // HYPO71 weight code 1
    }
    for (s_weight, want) in [(0.5, 0.5), (0.8, 0.8), (1.0, 1.0)] {
        let l = run(
            &m,
            &obs,
            start_near(&ev),
            &LocateConfig { s_weight, ..cfg() },
        );
        assert_exact(&l, &ev, "s_weight");
        for (a, o) in l.origin.arrivals.iter().zip(&obs) {
            if a.distance_km > 50.0 {
                continue; // inside XNEAR only: no distance weighting
            }
            let apriori = o.weight * if o.phase == Phase::S { want } else { 1.0 };
            // At a perfect fit the residual weight is 1.
            assert!(
                (a.weight - apriori).abs() < 1e-6,
                "{} {}: {} vs {apriori}",
                o.receiver.id,
                o.phase,
                a.weight
            );
        }
    }
}

#[test]
fn distance_weighting_follows_xnear_xfar() {
    let m = hom();
    let mut net = network();
    // A dense network: six extra stations 8–45 km out, so the 6th nearest
    // arrival is within 50 km and the window stays 50/150 km.
    let ev = hypo(23.70, 121.00, 10.0, T0);
    for (k, (az, d)) in [
        (10.0, 8.0),
        (80.0, 15.0),
        (150.0, 22.0),
        (220.0, 30.0),
        (290.0, 38.0),
        (340.0, 45.0),
    ]
    .into_iter()
    .enumerate()
    {
        let (la, lo) = geo::destination(ev.lat, ev.lon, az, d);
        net.push(receiver(&format!("TW.D{k}"), la, lo, 0.0));
    }
    let obs = synth(&m, &ev, &net, &[Phase::P], 0.0, None, 400.0);
    let l = run(&m, &obs, start_near(&ev), &cfg());
    assert_exact(&l, &ev, "dense");
    let w = weights(&l, Phase::P);
    let mut d: Vec<f64> = w.iter().map(|x| x.0).collect();
    d.sort_by(f64::total_cmp);
    assert!(d[5] < 50.0);
    for &(dist, wt) in &w {
        assert!(
            (wt - distance_weight(dist, 50.0, 150.0)).abs() < 1e-6,
            "{dist} km: {wt}"
        );
    }
    assert!(w.iter().any(|&(d, wt)| d > 150.0 && wt == 0.0));
    assert!(
        w.iter()
            .any(|&(d, wt)| d > 50.0 && d < 150.0 && wt > 0.0 && wt < 1.0)
    );
    // Arrivals beyond XFAR are reported but not used.
    for a in &l.origin.arrivals {
        assert_eq!(a.used, a.distance_km < 150.0, "{a:?}");
    }

    // Outside the network: XNEAR widens to the 6th nearest arrival so six
    // arrivals keep full weight, and XFAR to XNEAR + 50.
    let ev = hypo(22.30, 122.00, 25.0, T0);
    let obs = synth(&m, &ev, &net, &[Phase::P], 0.0, None, 400.0);
    let l = run(&m, &obs, start_near(&ev), &cfg());
    assert_exact(&l, &ev, "outside");
    let w = weights(&l, Phase::P);
    let mut d: Vec<f64> = w.iter().map(|x| x.0).collect();
    d.sort_by(f64::total_cmp);
    let (xnear, xfar) = (d[5], d[5] + 50.0);
    assert!(xnear > 50.0);
    assert_eq!(w.iter().filter(|x| x.1 > 1.0 - 1e-9).count(), 6);
    for &(dist, wt) in &w {
        assert!(
            (wt - distance_weight(dist, xnear, xfar)).abs() < 1e-6,
            "{dist} km: {wt}"
        );
    }

    // A smaller window and NearStations count arrivals (P and S of a
    // station count twice).
    let ev = hypo(23.70, 121.00, 10.0, T0);
    let obs = synth(&m, &ev, &net, &PS, 0.0, None, 400.0);
    let c = LocateConfig {
        x_near: 10.0,
        x_far: 30.0,
        near_stations: 4,
        s_weight: 1.0,
        ..cfg()
    };
    let l = run(&m, &obs, start_near(&ev), &c);
    assert_exact(&l, &ev, "small window");
    let mut d: Vec<f64> = l.origin.arrivals.iter().map(|a| a.distance_km).collect();
    d.sort_by(f64::total_cmp);
    let xnear = d[3].max(10.0);
    let xfar = 30f64.max(xnear + 50.0);
    for a in &l.origin.arrivals {
        assert!(
            (a.weight - distance_weight(a.distance_km, xnear, xfar)).abs() < 1e-6,
            "{a:?}"
        );
    }
}

#[test]
fn maximum_phase_distances_exclude_far_arrivals() {
    let m = hom();
    let ev = hypo(23.70, 121.00, 10.0, T0);
    let obs = synth(&m, &ev, &network(), &PS, 0.0, None, 400.0);
    let c = LocateConfig {
        max_dist_p: 120.0,
        max_dist_s: 60.0,
        ..cfg()
    };
    let l = run(&m, &obs, start_near(&ev), &c);
    assert_exact(&l, &ev, "max distances");
    for a in &l.origin.arrivals {
        let lim = if a.phase == Some(Phase::S) {
            60.0
        } else {
            120.0
        };
        if a.distance_km > lim {
            assert!(!a.used, "{a:?}");
        }
    }
    assert!(
        l.origin
            .arrivals
            .iter()
            .any(|a| a.used && a.phase == Some(Phase::S))
    );
}

#[test]
fn zero_weight_and_nan_time_are_reported_not_used() {
    let m = hom();
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let mut obs = synth(&m, &ev, &network(), &PS, 0.0, None, 250.0);
    obs[3].weight = 0.0;
    obs[3].time += 9.0;
    obs[4].time = f64::NAN;
    let l = run(&m, &obs, start_near(&ev), &cfg());
    assert_exact(&l, &ev, "disabled picks");
    let a = &l.origin.arrivals[3];
    assert!(!a.used && a.weight == 0.0);
    assert!((a.residual - 9.0).abs() < 1e-3, "residual {}", a.residual);
    assert!(a.travel_time > 0.0);
    let b = &l.origin.arrivals[4];
    assert!(!b.used && b.residual.is_nan() && b.travel_time > 0.0);
}

// --- fixed depth, airquakes, depth bounds -------------------------------------

#[test]
fn fixed_depth() {
    let m = hom();
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let obs = synth(&m, &ev, &network(), &PS, 0.0, None, 250.0);
    let c = LocateConfig {
        fixed_depth: Some(8.0),
        ..cfg()
    };
    let l = run(&m, &obs, start_near(&ev), &c);
    assert_exact(&l, &ev, "fixed at the true depth");
    let o = &l.origin;
    assert!(o.depth_fixed && o.hypo.depth_km == 8.0);
    assert_eq!(o.erz_km, 0.0); // HYPO71 leaves ERZ blank for a fixed depth
    assert!(o.erh_km > 0.0 && o.erh_km.is_finite());
    assert_eq!(l.starts, 2); // no trial depths
    let cov = l.covariance.unwrap();
    assert!((0..4).all(|k| cov[2][k] == 0.0 && cov[k][2] == 0.0));
    // A wrong fixed depth stays fixed and leaves residuals.
    let c = LocateConfig {
        fixed_depth: Some(25.0),
        ..cfg()
    };
    let l = run(&m, &obs, start_near(&ev), &c);
    assert_eq!(l.origin.hypo.depth_km, 25.0);
    assert!(l.origin.rms > 0.01);
    let (epi, ..) = errors(&l, &ev);
    assert!(epi < 5.0, "epi {epi}");
}

#[test]
fn shallow_event_from_a_surface_start_stays_below_ground() {
    let m = hom();
    let ev = hypo(23.90, 121.30, 0.8, T0);
    let obs = synth(&m, &ev, &network(), &PS, 0.0, None, 250.0);
    let l = run(
        &m,
        &obs,
        Some(hypo(23.95, 121.25, 0.0, 0.0)),
        &LocateConfig {
            trial_depths: vec![],
            ..cfg()
        },
    );
    assert_exact(&l, &ev, "airquake folding");
    assert!(l.origin.hypo.depth_km > 0.0);
    assert_eq!(l.starts, 2);
}

#[test]
fn depth_is_capped_at_max_depth() {
    let m = hom();
    let ev = hypo(23.60, 121.00, 60.0, T0);
    let obs = synth(&m, &ev, &network(), &PS, 0.0, None, 250.0);
    let l = run(
        &m,
        &obs,
        start_near(&ev),
        &LocateConfig {
            max_depth: 30.0,
            ..cfg()
        },
    );
    assert!(l.origin.hypo.depth_km <= 30.0, "{}", l.origin.hypo.depth_km);
    assert!(l.origin.rms > 0.01);
}

// --- models without travel times --------------------------------------------

/// Wraps a model, giving no travel time for some stations, below some depth,
/// or a NaN time for some station.
struct Holes<M> {
    inner: M,
    missing: Vec<&'static str>,
    nan: Vec<&'static str>,
    max_depth: f64,
}

impl<M: TravelTimeModel> TravelTimeModel for Holes<M> {
    fn name(&self) -> &str {
        "holes"
    }

    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        if self.missing.contains(&rcv.id.as_str()) || src.depth_km > self.max_depth {
            return None;
        }
        let mut t = self.inner.travel_time(phase, src, rcv)?;
        if self.nan.contains(&rcv.id.as_str()) {
            t.time = f64::NAN;
        }
        Some(t)
    }
}

#[test]
fn model_without_times_for_some_stations_or_depths() {
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let obs = synth(&hom(), &ev, &network(), &PS, 0.0, None, 250.0);
    let m = Holes {
        inner: hom(),
        missing: vec!["TW.SML", "TW.TWD"],
        nan: vec!["TW.ALS"],
        max_depth: 50.0,
    };
    // The 80 and 150 km trial depths have no travel times at all: those
    // starts fail, the others locate.
    let l = run(&m, &obs, start_near(&ev), &cfg());
    assert_exact(&l, &ev, "holes");
    for (a, o) in l.origin.arrivals.iter().zip(&obs) {
        let hole = ["TW.SML", "TW.TWD", "TW.ALS"].contains(&o.receiver.id.as_str());
        if hole {
            assert!(
                !a.used && a.travel_time.is_nan() && a.residual.is_nan() && a.weight == 0.0,
                "{a:?}"
            );
        }
    }
    // A model with no travel times anywhere gives an error, not a panic.
    let none = Holes {
        inner: hom(),
        missing: vec![],
        nan: vec![],
        max_depth: -1e9,
    };
    assert_eq!(
        locate(&none, &obs, start_near(&ev), &cfg()),
        Err(LocateError::NoSolution)
    );
}

// --- degenerate input ---------------------------------------------------------

#[test]
fn too_few_observations() {
    let m = hom();
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let obs = synth(&m, &ev, &network()[..2], &PS, 0.0, None, 250.0);
    assert_eq!(obs.len(), 4);
    assert_eq!(
        locate(&m, &[], None, &cfg()),
        Err(LocateError::InsufficientData {
            usable: 0,
            needed: 4
        })
    );
    assert_eq!(
        locate(&m, &obs[..3], None, &cfg()),
        Err(LocateError::InsufficientData {
            usable: 3,
            needed: 4
        })
    );
    let mut o = obs.clone();
    o[0].weight = 0.0;
    assert_eq!(
        locate(&m, &o, None, &cfg()),
        Err(LocateError::InsufficientData {
            usable: 3,
            needed: 4
        })
    );
    let mut o = obs.clone();
    for x in &mut o {
        x.time = f64::NAN;
    }
    assert_eq!(
        locate(&m, &o, None, &cfg()),
        Err(LocateError::InsufficientData {
            usable: 0,
            needed: 4
        })
    );
    // Four arrivals at two stations: no solution has three stations.
    assert_eq!(locate(&m, &obs, None, &cfg()), Err(LocateError::NoSolution));
}

#[test]
fn all_picks_at_one_station() {
    let m = hom();
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let one = &network()[5..6];
    let mut obs = synth(&m, &ev, one, &PS, 0.0, None, 250.0);
    obs.extend(synth(&m, &ev, one, &PS, 0.0, None, 250.0));
    obs[2].time += 0.1;
    assert_eq!(obs.len(), 4);
    assert_eq!(
        locate(&m, &obs, start_near(&ev), &cfg()),
        Err(LocateError::NoSolution)
    );
}

#[test]
fn degenerate_geometry_does_not_panic() {
    let m = hom();
    let ev = hypo(23.80, 121.20, 8.0, T0);
    // Stations on one meridian through the epicentre: east-west is
    // unresolved.
    let line: Vec<Receiver> = (0..8)
        .map(|k| receiver(&format!("TW.L{k}"), 23.3 + 0.15 * k as f64, 121.2, 0.0))
        .collect();
    let obs = synth(&m, &ev, &line, &PS, 0.0, None, 250.0);
    if let Ok(o) = locate(&m, &obs, start_near(&ev), &cfg()) {
        assert!(o.hypo.lat.is_finite() && o.hypo.lon.is_finite() && o.hypo.depth_km.is_finite());
    }
    // Every station at the same place.
    let same: Vec<Receiver> = (0..6)
        .map(|k| receiver(&format!("TW.C{k}"), 23.9, 121.4, 0.0))
        .collect();
    let obs = synth(&m, &ev, &same, &PS, 0.0, None, 250.0);
    if let Ok(o) = locate(&m, &obs, start_near(&ev), &cfg()) {
        assert!(o.hypo.lat.is_finite() && o.hypo.lon.is_finite() && o.hypo.depth_km.is_finite());
    }
    // A start on top of a station (zero distance, zero-length ray).
    let obs = synth(&m, &ev, &network(), &PS, 0.0, None, 250.0);
    let s = &network()[6];
    let l = run(&m, &obs, Some(hypo(s.lat, s.lon, -s.elev_km, 0.0)), &cfg());
    assert_exact(&l, &ev, "start on a station");
}

#[test]
fn invalid_input_is_an_error() {
    let m = hom();
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let obs = synth(&m, &ev, &network(), &PS, 0.0, None, 250.0);
    let invalid =
        |r: Result<qn_core::Origin, LocateError>| matches!(r, Err(LocateError::InvalidInput(_)));
    let mut o = obs.clone();
    o[0].weight = -1.0;
    assert!(invalid(locate(&m, &o, None, &cfg())));
    o[0].weight = f64::NAN;
    assert!(invalid(locate(&m, &o, None, &cfg())));
    o[0].weight = f64::INFINITY;
    assert!(invalid(locate(&m, &o, None, &cfg())));
    let mut o = obs.clone();
    o[1].receiver.lat = 91.0;
    assert!(invalid(locate(&m, &o, None, &cfg())));
    o[1].receiver.lat = f64::NAN;
    assert!(invalid(locate(&m, &o, None, &cfg())));
    let mut o = obs.clone();
    o[1].receiver.elev_km = f64::NAN;
    assert!(invalid(locate(&m, &o, None, &cfg())));
    assert!(invalid(locate(
        &m,
        &obs,
        Some(hypo(f64::NAN, 121.0, 10.0, 0.0)),
        &cfg()
    )));
    let c = LocateConfig {
        fixed_depth: Some(f64::INFINITY),
        ..cfg()
    };
    assert!(invalid(locate(&m, &obs, None, &c)));
    let e = LocateError::InsufficientData {
        usable: 2,
        needed: 4,
    };
    assert_eq!(e.to_string(), "insufficient data: 2 usable phases, need 4");
}

#[test]
fn nonsense_config_falls_back_to_defaults() {
    let m = hom();
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let obs = synth(&m, &ev, &network(), &PS, 0.0, None, 250.0);
    let c = LocateConfig {
        x_near: -1.0,
        gate_k: 0.0,
        max_iter: 0,
        gate_rounds: 0,
        step_km: f64::NAN,
        near_stations: 0,
        ..cfg()
    };
    let a = run(&m, &obs, start_near(&ev), &c);
    let b = run(&m, &obs, start_near(&ev), &cfg());
    assert_eq!(format!("{a:?}"), format!("{b:?}"));
}

#[test]
fn duplicate_station_ids_share_the_first_position() {
    let m = hom();
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let mut obs = synth(&m, &ev, &network(), &PS, 0.0, None, 250.0);
    // The S arrival of the first station claims a wrong position: ignored.
    assert_eq!(obs[1].receiver.id, obs[0].receiver.id);
    obs[1].receiver.lat += 1.0;
    let l = run(&m, &obs, start_near(&ev), &cfg());
    assert_exact(&l, &ev, "duplicate ids");
    assert_eq!(
        l.origin.arrivals[0].distance_km,
        l.origin.arrivals[1].distance_km
    );
}

// --- summary: counts, GAP, DMIN, quality ------------------------------------------

#[test]
fn gap_dmin_and_counts() {
    let m = hom();
    let ev = hypo(23.50, 121.00, 10.0, T0);
    // Stations at known azimuths and distances from the epicentre.
    let ring = [
        (0.0, 30.0),
        (90.0, 12.0),
        (180.0, 40.0),
        (200.0, 25.0),
        (270.0, 35.0),
        (300.0, 60.0),
    ];
    let net: Vec<Receiver> = ring
        .iter()
        .enumerate()
        .map(|(k, &(az, d))| {
            let (la, lo) = geo::destination(ev.lat, ev.lon, az, d);
            receiver(&format!("TW.R{k}"), la, lo, 0.0)
        })
        .collect();
    let obs = synth(&m, &ev, &net, &PS, 0.0, None, 250.0);
    let l = run(&m, &obs, start_near(&ev), &cfg());
    assert_exact(&l, &ev, "ring");
    let o = &l.origin;
    assert!((o.gap_deg - 90.0).abs() < 1e-6, "gap {}", o.gap_deg);
    assert!((o.dmin_km - 12.0).abs() < 1e-6, "dmin {}", o.dmin_km);
    assert_eq!((o.n_stations, o.n_p, o.n_s, o.n_phases()), (6, 6, 6, 12));
    for (a, &(az, d)) in o.arrivals.iter().step_by(2).zip(&ring) {
        assert!(
            (a.distance_km - d).abs() < 1e-6
                && ((a.azimuth - az + 540.0) % 360.0 - 180.0).abs() < 1e-6
        );
    }
    for (k, a) in o.arrivals.iter().enumerate() {
        assert_eq!(a.pick_index, k);
        assert_eq!(a.nslc, obs[k].nslc);
        assert_eq!(a.phase, Some(obs[k].phase));
        assert!(a.residual.abs() < 1e-3 && a.travel_time > 0.0);
    }
    // Homogeneous gives take-off angles: up-going for the nearest station.
    assert!(o.arrivals.iter().all(|a| a.takeoff.is_finite()));
    // Drop the east station: the gap grows to 180, DMIN to 25 km.
    let obs2: Vec<Observation> = obs
        .iter()
        .filter(|o| o.receiver.id != "TW.R1")
        .cloned()
        .collect();
    let o = run(&m, &obs2, start_near(&ev), &cfg()).origin;
    assert!((o.gap_deg - 180.0).abs() < 1e-6, "gap {}", o.gap_deg);
    assert!((o.dmin_km - 25.0).abs() < 1e-6, "dmin {}", o.dmin_km);
}

#[test]
fn quality_fields_follow_the_hypo71_rules() {
    let m = hom();
    let net = network();
    let mut seen = std::collections::HashSet::new();
    for (k, (ev, noise)) in [
        (hypo(23.80, 121.20, 8.0, T0), 0.0),
        (hypo(23.60, 121.00, 12.0, T0), 0.1),
        (hypo(23.75, 121.85, 16.3, T0), 0.05),
        (hypo(22.30, 122.00, 25.0, T0), 0.3),
        (hypo(24.60, 122.00, 70.0, T0), 0.2),
    ]
    .into_iter()
    .enumerate()
    {
        let mut rng = Rng::new(k as u64);
        let obs = synth(&m, &ev, &net, &PS, noise, Some(&mut rng), 250.0);
        let o = run(&m, &obs, start_near(&ev), &cfg()).origin;
        let qs = quality_fit(o.rms, o.erh_km, o.erz_km);
        let qd = quality_geometry(o.n_phases(), o.gap_deg, o.dmin_km, o.hypo.depth_km);
        assert_eq!(
            (o.quality_fit, o.quality_geometry, o.quality),
            (qs, qd, quality_overall(qs, qd)),
            "{ev:?}"
        );
        seen.insert(o.quality);
    }
    assert!(seen.len() >= 2, "{seen:?}");
    // The noiseless inland event with the error floor is a QS A.
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let o = run(
        &m,
        &synth(&m, &ev, &net, &PS, 0.0, None, 250.0),
        start_near(&ev),
        &cfg(),
    )
    .origin;
    assert_eq!(o.quality_fit, 'A');
}

// --- pick conversion and predicted arrivals ---------------------------------------

#[test]
fn observations_from_picks_use_hypo71_weight_factors() {
    let net = network();
    let lookup = |id: &qn_core::StationId| net.iter().find(|r| r.id == id.to_string()).cloned();
    let mut picks = Vec::new();
    for (k, code) in [0u8, 1, 2, 3, 4].iter().enumerate() {
        let mut p = Pick::manual(
            Nslc::new("TW", "HWA", "", "HHZ"),
            Phase::P,
            100.0 + k as f64,
        );
        p.weight = *code;
        picks.push(p);
    }
    picks.push(Pick::manual(
        Nslc::new("TW", "NOPE", "", "HHZ"),
        Phase::P,
        1.0,
    ));
    picks.push(Pick::manual(
        Nslc::new("TW", "TCU", "00", "HHN"),
        Phase::S,
        7.5,
    ));
    let obs = observations_from_picks(&picks, lookup);
    assert_eq!(obs.len(), 6); // the unknown station is skipped
    let w: Vec<f64> = obs.iter().map(|o| o.weight).collect();
    assert_eq!(w, vec![1.0, 0.75, 0.5, 0.25, 0.0, 1.0]);
    let last = &obs[5];
    assert_eq!(last.pick_index, 6);
    assert_eq!(last.nslc, Nslc::new("TW", "TCU", "00", "HHN"));
    assert_eq!((last.phase, last.time), (Phase::S, 7.5));
    assert_eq!(last.receiver.id, "TW.TCU");
    assert_eq!(obs[2].receiver.id, "TW.HWA");
    assert!(observations_from_picks(&picks, |_| None).is_empty());
}

#[test]
fn picks_round_trip_through_the_locator() {
    let m = hom();
    let net = network();
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let picks: Vec<Pick> = theoretical_arrivals(&m, &ev, &net)
        .into_iter()
        .filter(|a| {
            geo::distance_km(
                ev.lat,
                ev.lon,
                net_pos(&net, &a.receiver_id).0,
                net_pos(&net, &a.receiver_id).1,
            ) < 250.0
        })
        .map(|a| {
            let (n, s) = a.receiver_id.split_once('.').unwrap();
            Pick::manual(Nslc::new(n, s, "", "HHZ"), a.phase, a.time)
        })
        .collect();
    let obs = observations_from_picks(&picks, |id| {
        net.iter().find(|r| r.id == id.to_string()).cloned()
    });
    let l = run(&m, &obs, start_near(&ev), &cfg());
    assert_exact(&l, &ev, "picks");
    assert_eq!(
        l.origin.n_phases(),
        l.origin.arrivals.iter().filter(|a| a.used).count()
    );
}

fn net_pos(net: &[Receiver], id: &str) -> (f64, f64) {
    let r = net.iter().find(|r| r.id == id).unwrap();
    (r.lat, r.lon)
}

#[test]
fn theoretical_arrivals_predict_p_and_s() {
    let m = hom();
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let rs = vec![
        receiver("TW.A", 23.80, 121.20, 0.0),
        receiver("TW.B", 24.00, 121.50, 1.0),
    ];
    let t = theoretical_arrivals(&m, &ev, &rs);
    assert_eq!(t.len(), 4);
    assert_eq!((t[0].receiver_id.as_str(), t[0].phase), ("TW.A", Phase::P));
    assert_eq!((t[1].receiver_id.as_str(), t[1].phase), ("TW.A", Phase::S));
    assert!((t[0].travel_time - 8.0 / 6.0).abs() < 1e-12);
    assert!((t[1].travel_time - 8.0 / 3.5).abs() < 1e-12);
    assert_eq!(t[0].time, T0 + t[0].travel_time);
    let d = geo::distance_km(ev.lat, ev.lon, 24.0, 121.5);
    assert!((t[2].travel_time - d.hypot(9.0) / 6.0).abs() < 1e-9);
    // Stations without travel times are left out.
    let holes = Holes {
        inner: hom(),
        missing: vec!["TW.A"],
        nan: vec!["TW.B"],
        max_depth: 1e9,
    };
    assert!(theoretical_arrivals(&holes, &ev, &rs).is_empty());
    assert!(theoretical_arrivals(&m, &ev, &[]).is_empty());
}
