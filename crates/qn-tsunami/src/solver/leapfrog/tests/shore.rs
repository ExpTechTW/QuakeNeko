//! Non-linear water: bores, moving shores, still water and its volume.

use super::*;
use crate::grid::GRAVITY;

const FLOODING: [ModelId; 3] = [ModelId::TunamiN2, ModelId::Comcot, ModelId::Jagurs];

/// Depths between −60 and 6000 m that change from cell to cell, with islands,
/// single-cell bays and flat shores.
pub fn rough(nx: usize, ny: usize, step: f64, seed: u64) -> Field {
    let mut state = seed;
    let mut dice = move || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as f64 / f64::from(1u32 << 31)
    };
    let mut field = flat(nx, ny, step, 0.0);
    for d in &mut field.data {
        let kind = dice();
        *d = if kind < 0.2 {
            -60.0 * dice()
        } else if kind < 0.4 {
            10.0 * dice() - 2.0
        } else {
            6000.0 * dice().powi(3) + 1.0
        } as f32;
    }
    field
}

#[test]
fn still_water_stays_still_to_the_last_bit() {
    for model in FLOODING {
        for height in [-0.75f32, 0.5] {
            let mut depth = rough(60, 50, 500.0, 7);
            // Ground that this height would flood is no shore at rest.
            for d in &mut depth.data {
                if *d <= 0.0 && *d > -0.6 {
                    *d = -0.6;
                }
            }
            let start = [level(depth.clone(), |_, _| f64::from(height))];
            let mut run = run(model, &start, &closed());
            run.advance(300);
            assert!(run.active() > 0.99, "nothing was tested");
            let surface = run.surface(0);
            for (k, (&eta, &d)) in surface.data.iter().zip(&depth.data).enumerate() {
                let expected = if d > 0.0 { height.max(-d) } else { f32::NAN };
                assert!(
                    eta == expected || (eta.is_nan() && expected.is_nan()),
                    "{model:?} {k}: {eta} not {expected}, depth {d}"
                );
            }
            assert!(run.extremes(0).max_speed.iter().all(|&v| v == 0.0));
        }
    }
}

#[test]
fn water_is_neither_made_nor_lost_in_a_closed_basin() {
    for model in FLOODING {
        let depth = rough(80, 70, 500.0, 11);
        let start = [level(depth, |x, y| {
            6.0 * (-((x - 20e3).powi(2) + (y - 18e3).powi(2)) / 5e7).exp()
        })];
        let options = Options {
            manning: 0.025,
            ..closed()
        };
        let mut run = run(model, &start, &options);
        let before = run.volume_m3();
        run.advance(4000);
        let error = (run.volume_m3() / before - 1.0).abs();
        let highest = run
            .surface(0)
            .data
            .iter()
            .fold(0.0f32, |a, v| a.max(v.abs()));
        println!("{model:?}: volume {before:.3e} m³, error {error:.1e}, highest now {highest}");
        assert!(error < 1e-4, "{model:?}: {error:e}");
        assert!(highest < 60.0);
    }
}

/// Mean of |`a`| over the cells where the exact depth is given.
fn channel_error(run: &dyn Solver, depth: &Field, exact: impl Fn(f64) -> f64) -> f64 {
    let s = run.surface(0);
    let nx = s.grid.nx;
    (0..nx)
        .map(|i| {
            let eta = s.at(i, 2);
            let d = if eta.is_nan() {
                0.0
            } else {
                f64::from(eta + depth.at(i, 2))
            };
            (d - exact(s.grid.x(i))).abs()
        })
        .sum::<f64>()
        / nx as f64
}

#[test]
fn a_dam_break_over_dry_ground_follows_ritter() {
    let h0 = 10.0;
    let c0 = (GRAVITY * h0).sqrt();
    let mut errors = Vec::new();
    // The front runs at twice the wave speed. With shorter steps than these, ripples
    // grow behind it, as there is no friction here.
    for step in [10.0, 5.0] {
        let nx = (4000.0 / step) as usize;
        let ground = 1e-3;
        let depth = flat(nx, 5, step, ground as f32);
        let options = Options {
            courant: 0.8,
            ..closed()
        };
        let start = [level(depth.clone(), |x, _| {
            if x < 2000.0 { h0 - ground } else { -1.0 }
        })];
        let mut run = run(ModelId::TunamiN2, &start, &options);
        until(run.as_mut(), 60.0);
        let t = run.time_s();
        let exact = |x: f64| {
            let s = (x - 2000.0) / t;
            if s < -c0 {
                h0
            } else if s > 2.0 * c0 {
                0.0
            } else {
                (2.0 * c0 - s).powi(2) / (9.0 * GRAVITY)
            }
        };
        let error = channel_error(run.as_ref(), &depth, exact) / h0;
        println!("Ritter, {step} m: mean error {error:.4} of the depth");
        errors.push(error);
    }
    assert!(
        errors[1] < 0.01 && errors[1] < 0.75 * errors[0],
        "{errors:?}"
    );
}

/// Depth and speed behind the bore, and the speed of the bore, of a dam break
/// from `hl` into water of depth `hr` (Stoker, 1957).
fn stoker(hl: f64, hr: f64) -> (f64, f64, f64) {
    let c = |h: f64| (GRAVITY * h).sqrt();
    let (mut low, mut high) = (hr, hl);
    for _ in 0..80 {
        let h = 0.5 * (low + high);
        let behind = 2.0 * (c(hl) - c(h));
        let bore = (h - hr) * (0.5 * GRAVITY * (h + hr) / (h * hr)).sqrt();
        if behind > bore { low = h } else { high = h }
    }
    let u = 2.0 * (c(hl) - c(low));
    (low, u, low * u / (low - hr))
}

#[test]
fn a_dam_break_into_water_makes_a_bore_of_the_right_height_and_speed() {
    let (hl, hr) = (10.0, 2.0);
    let (hm, um, speed) = stoker(hl, hr);
    let depth = flat(800, 5, 5.0, hr as f32);
    let options = Options {
        courant: 0.4,
        ..closed()
    };
    let start = [level(depth, |x, _| if x < 2000.0 { hl - hr } else { 0.0 })];
    let mut run = run(ModelId::TunamiN2, &start, &options);
    until(run.as_mut(), 100.0);
    let t = run.time_s();
    let s = run.surface(0);
    let level_at = |x: f64| f64::from(s.at(s.grid.cell(x, 12.0).unwrap().0, 2)) + hr;
    // Somewhere between the end of the fan and the bore.
    let plateau = level_at(2000.0 + t * 0.5 * (speed + um - (GRAVITY * hm).sqrt()));
    let front = (0..800)
        .rev()
        .find(|&i| f64::from(s.at(i, 2)) + hr > 0.5 * (hm + hr))
        .unwrap();
    let bore = (s.grid.x(front) - 2000.0) / t;
    println!("Stoker: depth {plateau:.3} of {hm:.3} m, bore {bore:.2} of {speed:.2} m/s");
    assert!((plateau / hm - 1.0).abs() < 0.02);
    assert!((bore / speed - 1.0).abs() < 0.02);
}

#[test]
fn a_solitary_wave_climbs_a_beach_as_high_as_synolakis_found() {
    let (d, cot, ratio) = (100f64, 19.85f64, 0.0185f64);
    let step = 5.0;
    let height = ratio * d;
    let k = (0.75 * height / d.powi(3)).sqrt();
    let half_length = (20f64.sqrt()).acosh() / k;
    // The beach rises from the toe at x = 0 to the east.
    let toe = 6.0 * half_length;
    let nx = ((toe + (d + 4.0 * height) * cot + 200.0) / step) as usize;
    let mut depth = flat(nx, 5, step, 0.0);
    depth = Field::from_fn(depth.grid, |x, _| d - ((x - toe) / cot).max(0.0));
    let law = 2.831 * cot.sqrt() * ratio.powf(1.25) * d;
    for model in FLOODING {
        // At rest twice the wave: half of it goes east.
        let start = [level(depth.clone(), |x, _| {
            2.0 * height / (k * (x - toe + 1.2 * half_length)).cosh().powi(2)
        })];
        let mut run = run(model, &start, &closed());
        until(
            run.as_mut(),
            6.0 * half_length / (GRAVITY * d).sqrt() + 200.0,
        );
        let e = run.extremes(0);
        let climbed = (0..nx)
            .filter(|&i| depth.at(i, 2) < 0.0 && e.max_eta[2 * nx + i].is_finite())
            .map(|i| f64::from(e.max_eta[2 * nx + i]))
            .fold(0.0, f64::max);
        println!("{model:?}: run-up {climbed:.2} m, the law says {law:.2} m");
        assert!(
            (climbed / law - 1.0).abs() < 0.1,
            "{model:?}: {climbed} of {law}"
        );
    }
}

#[test]
fn water_swings_in_a_paraboloid_as_thacker_found() {
    // A plane surface that rocks in a round bowl: the lake moves to and fro as a
    // whole, and every shore cell falls dry and is flooded again.
    let (h0, a, offset) = (100.0, 20e3, 4e3);
    let omega = (2.0 * GRAVITY * h0).sqrt() / a;
    let period = std::f64::consts::TAU / omega;
    let mut errors = Vec::new();
    for step in [800.0, 400.0] {
        let n = (56e3 / step) as usize;
        let middle = n as f64 * step / 2.0;
        let grid = flat(n, n, step, 0.0).grid;
        let depth = Field::from_fn(grid, |x, y| {
            h0 * (1.0 - ((x - middle).powi(2) + (y - middle).powi(2)) / (a * a))
        });
        let plane = |x: f64, t: f64| {
            offset * h0 / (a * a)
                * (2.0 * (x - middle) * (omega * t).cos() - offset * (omega * t).cos().powi(2))
        };
        // Ground above the still water level starts dry, so that level is put
        // above the whole swing.
        let lift = 60.0;
        let deep = Field::from_fn(depth.grid.clone(), |x, y| {
            depth.interpolate(x, y).unwrap() + lift
        });
        let start = [level(deep.clone(), |x, _| plane(x, 0.0) - lift)];
        let mut run = run(ModelId::TunamiN2, &start, &closed());
        until(run.as_mut(), period);
        let s = run.surface(0);
        let t = run.time_s();
        let (mut sum, mut count) = (0.0, 0.0);
        for j in 0..n {
            for i in 0..n {
                let d = (plane(deep.grid.x(i), t) + f64::from(depth.at(i, j))).max(0.0);
                let got = f64::from(s.at(i, j) + deep.at(i, j)).max(0.0);
                let got = if got.is_nan() { 0.0 } else { got };
                if d > 0.0 || got > 0.0 {
                    sum += (got - d).abs();
                    count += 1.0;
                }
            }
        }
        errors.push(sum / count / (offset * h0 / a * 2.0));
        println!(
            "Thacker, {step} m: mean error {:.4} of the swing after a period",
            errors[errors.len() - 1]
        );
    }
    assert!(
        errors[1] < 0.06 && errors[1] < 0.75 * errors[0],
        "{errors:?}"
    );
}

#[test]
fn comcot_on_one_grid_is_tunami_n2_where_no_land_is_high() {
    let mut depth = rough(80, 70, 500.0, 11);
    for d in &mut depth.data {
        *d = d.max(-45.0);
    }
    let options = Options {
        manning: 0.025,
        ..closed()
    };
    let [a, b] = [ModelId::TunamiN2, ModelId::Comcot].map(|model| {
        let start = [level(depth.clone(), |x, y| {
            6.0 * (-((x - 20e3).powi(2) + (y - 18e3).powi(2)) / 5e7).exp()
        })];
        let mut run = run(model, &start, &options);
        run.advance(1000);
        let surface = run.surface(0).data;
        let highest = run.extremes(0).max_eta.clone();
        (surface, highest)
    });
    let same = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits());
    let flooded = a.1.iter().zip(&depth.data);
    let flooded = flooded.filter(|(e, d)| **d < 0.0 && e.is_finite()).count();
    assert!(flooded > 50, "{flooded} cells of land were wet");
    assert!(same(&a.0, &b.0) && same(&a.1, &b.1));
}
