//! Long waves over an even sea floor.

use std::f64::consts::{PI, TAU};
use std::slice::from_ref;

use super::*;
use crate::grid::GRAVITY;

const DEPTH: f64 = 4000.0;

fn celerity() -> f64 {
    (GRAVITY * DEPTH).sqrt()
}

/// A standing wave of a closed channel, one length long.
fn standing_error(model: ModelId, cells: usize, height: f64) -> f64 {
    let length = 400e3;
    let step = length / cells as f64;
    let k = PI / length;
    let options = Options {
        courant: 0.5,
        ..closed()
    };
    let mut run = exact(
        model,
        &[level(flat(cells, 6, step, DEPTH as f32), |x, _| {
            height * (k * x).cos()
        })],
        &options,
    );
    // Where the surface passes through zero an error of the period shows most.
    let period = TAU / (k * celerity());
    until(&mut run, 2.25 * period);
    let phase = |t: f64| (k * celerity() * t).cos();
    let t = run.time_s();
    worst(&run, |x, _| height * (k * x).cos() * phase(t)) / height
}

#[test]
fn a_standing_wave_keeps_its_period_and_the_error_falls_with_the_square_of_the_cell() {
    for model in [ModelId::TunamiF1, ModelId::TunamiN2] {
        let errors: Vec<f64> = [25, 50, 100]
            .map(|n| standing_error(model, n, 1e-4))
            .to_vec();
        println!("{model:?}: {errors:?}");
        for w in errors.windows(2) {
            let order = (w[0] / w[1]).log2();
            assert!(order > 1.9, "{model:?}: order {order:.2} of {errors:?}");
        }
        assert!(errors[2] < 2e-3, "{model:?}: {errors:?}");
    }
}

#[test]
fn a_hump_splits_into_two_halves_that_run_at_the_long_wave_speed() {
    let hump = |x: f64| (-(x / 40e3).powi(2)).exp();
    let depth = flat(800, 6, 2000.0, DEPTH as f32);
    let middle = 800e3;
    let mut run = run(
        ModelId::TunamiF1,
        &[level(depth, |x, _| hump(x - middle))],
        &closed(),
    );
    until(run.as_mut(), 2400.0);
    let d = celerity() * run.time_s();
    let error = worst(run.as_ref(), |x, _| {
        0.5 * (hump(x - middle - d) + hump(x - middle + d))
    });
    println!("d'Alembert error {error:.2e}");
    assert!(error < 2e-3, "{error}");
}

#[test]
fn the_arrival_is_a_change_from_what_the_earthquake_left() {
    // The whole basin lies 5 cm high, which moves nothing; the hump far in the
    // east is what arrives.
    let hump = |x: f64| 0.5 * (-((x - 900e3) / 20e3).powi(2)).exp();
    let depth = flat(500, 6, 2000.0, DEPTH as f32);
    for model in [ModelId::TunamiF1, ModelId::TunamiN2] {
        let start = level(depth.clone(), |x, _| 0.05 + hump(x));
        let mut now = run(model, &[start], &closed());
        until(now.as_mut(), 4000.0);

        // The same from a uniform lift and a hump that come 600 s later.
        let still = level(depth.clone(), |_, _| 0.0);
        let motion = Motion {
            start_s: 600.0,
            rise_s: 0.0,
            uplift: vec![Field::from_fn(depth.grid.clone(), |x, _| 0.05 + hump(x))],
        };
        let mut later = super::super::start(model, &[still], &[motion], &closed())
            .unwrap()
            .unwrap();
        until(later.as_mut(), 4600.0);

        for x in [101e3, 301e3, 601e3] {
            let (i, j) = depth.grid.cell(x, 5e3).unwrap();
            let at = |run: &dyn Solver| f64::from(run.extremes(0).arrival_s[j * depth.grid.nx + i]);
            // Half the hump travels; it is 1 cm high this far ahead of its top.
            let ahead = 20e3 * (0.25f64 / 0.01).ln().sqrt();
            let expected = (900e3 - x - ahead) / celerity();
            let (a, b) = (at(now.as_ref()), at(later.as_ref()) - 600.0);
            println!("{model:?} at {x}: {a:.0} s, {b:.0} s, expected {expected:.0} s");
            assert!((a - expected).abs() < 15.0 && (b - expected).abs() < 25.0);
        }
        let (i, j) = depth.grid.cell(900e3, 5e3).unwrap();
        let source = now.extremes(0).arrival_s[j * depth.grid.nx + i];
        assert!(source > 0.0 && source < 60.0, "{source}");
    }
}

#[test]
fn short_waves_of_the_dispersive_model_run_as_the_boussinesq_relation_says() {
    let height = 1e-4;
    for kh in [0.3, 1.0, 2.0] {
        let k = kh / DEPTH;
        let length = PI / k;
        let cells = 60;
        let start = level(
            flat(cells, 6, length / cells as f64, DEPTH as f32),
            |x, _| height * (k * x).cos(),
        );
        let mut run = exact(
            ModelId::Jagurs,
            &[start],
            &Options {
                courant: 0.4,
                ..closed()
            },
        );
        let omega = k * celerity() / (1.0 + kh * kh / 3.0).sqrt();
        until(&mut run, 2.25 * TAU / omega);
        let now = (omega * run.time_s()).cos();
        let error = worst(&run, |x, _| height * (k * x).cos() * now) / height;
        println!("k·h = {kh}: error {error:.1e} of the height after 2¼ periods");
        assert!(error < 5e-3, "{kh}: {error}");
    }
}

#[test]
fn the_linear_grid_of_comcot_disperses_short_waves_as_much_as_it_should() {
    // Cells as large as the water is deep: the scheme alone has a quarter of the
    // dispersion.
    let height = 1e-3;
    let k = 0.4 / DEPTH;
    let length = PI / k;
    let grid = Grid::plane(length / 16.0, length / 16.0, length / 8.0, 64, 12);
    let outer = level(Field::new(grid.clone(), DEPTH as f32), |x, _| {
        height * (k * x).cos()
    });
    let omega = k * celerity() / (1.0 + 0.16f64 / 3.0).sqrt();
    let errors = [ModelId::TunamiF1, ModelId::Comcot].map(|model| {
        let mut physics = equations(model, 2).unwrap();
        physics[1] = physics[0];
        let mut run = Leapfrog::<f64>::new(&physics, from_ref(&outer), &[], &closed()).unwrap();
        until(&mut run, 6.25 * TAU / omega);
        let now = (omega * run.time_s()).cos();
        worst(&run, |x, _| height * (k * x).cos() * now) / height
    });
    println!(
        "off the relation by {:.3}, without the terms {:.3} of the height",
        errors[1], errors[0]
    );
    assert!(errors[1] < 0.03 && errors[1] < errors[0] / 10.0);
}

#[test]
fn a_wave_on_a_gentle_slope_grows_as_green_says() {
    // 4000 m to 250 m deep over 600 km, then even.
    let depth = |x: f64| (4000.0 - 3750.0 * ((x - 400e3) / 600e3).clamp(0.0, 1.0)) as f32;
    for model in [ModelId::TunamiF1, ModelId::TunamiN2] {
        let grid = flat(1200, 6, 1000.0, 0.0).grid;
        let field = Field::from_fn(grid, |x, _| f64::from(depth(x)));
        let start = level(field, |x, _| 0.02 * (-((x - 250e3) / 40e3).powi(2)).exp());
        let mut run = run(model, &[start], &closed());
        until(run.as_mut(), 8000.0);
        let top = |x: f64| f64::from(run.extremes(0).max_eta[3 * 1200 + (x / 1000.0) as usize]);
        let growth = top(1050e3) / top(390e3);
        println!("{model:?}: {growth:.3} times as high, the law says 2");
        assert!((growth - 2.0).abs() < 0.06);
    }
}

#[test]
fn neither_threads_nor_the_length_of_a_visit_change_a_number() {
    let depth = shore::rough(300, 120, 1500.0, 5);
    let start = level(depth, |x, y| {
        3.0 * (-((x - 150e3).powi(2) + (y - 90e3).powi(2)) / 2e8).exp()
    });
    let options = Options {
        edge: Edge::Radiation,
        ..Options::default()
    };
    for model in [
        ModelId::TunamiF1,
        ModelId::EasyWave,
        ModelId::TunamiN2,
        ModelId::Comcot,
        ModelId::Jagurs,
    ] {
        let results = [(1, 60), (5, 7)].map(|(threads, visit)| {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            pool.install(|| {
                let mut run = run(model, from_ref(&start), &options);
                let mut left = 60;
                while left > 0 {
                    let steps = left.min(visit);
                    run.advance(steps);
                    left -= steps;
                }
                let e = run.extremes(0);
                [
                    run.surface(0).data,
                    e.max_eta.clone(),
                    e.max_speed.clone(),
                    e.arrival_s.clone(),
                ]
                .map(|v| v.into_iter().map(f32::to_bits).collect::<Vec<_>>())
            })
        });
        assert!(results[0] == results[1], "{model:?}");
    }
}

#[test]
fn leaving_still_water_out_changes_nothing_that_can_be_seen() {
    let hump = |x: f64, y: f64| (-((x - 200e3).powi(2) + (y - 120e3).powi(2)) / 4e8).exp();
    for model in [ModelId::TunamiF1, ModelId::TunamiN2, ModelId::Jagurs] {
        let depth = flat(300, 120, 2000.0, 3000.0);
        let start = [level(depth, hump)];
        let physics = equations(model, 1).unwrap();
        let mut runs = [false, true].map(|whole| {
            let mut run = Leapfrog::<f32>::new(&physics, &start, &[], &closed()).unwrap();
            if whole {
                run.sheets[0].window = Layout::new(&start[0].depth.grid).all();
            }
            run
        });
        runs.iter_mut().for_each(|r| r.advance(40));
        assert!(runs[0].active() < 0.7 && runs[1].active() == 1.0);
        let (a, b) = (runs[0].surface(0), runs[1].surface(0));
        let most = a
            .data
            .iter()
            .zip(&b.data)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        println!("{model:?}: {most:.1e} m, active {:.2}", runs[0].active());
        assert!(most < 1e-4, "{model:?}: {most}");
    }
}

#[test]
fn steps_that_would_not_hold_are_refused() {
    let start = [level(flat(20, 20, 1000.0, 4000.0), |_, _| 0.0)];
    let largest = 1000.0 / (2.0 * GRAVITY * 4000.0).sqrt();
    for (step, sound) in [
        (0.99 * largest, true),
        (1.01 * largest, false),
        (-1.0, false),
        (0.0, false),
        (f64::NAN, false),
    ] {
        for model in [ModelId::TunamiF1, ModelId::TunamiN2, ModelId::Jagurs] {
            let options = Options {
                step_s: Some(step),
                ..closed()
            };
            let result = super::super::start(model, &start, &[], &options).unwrap();
            assert_eq!(result.is_ok(), sound, "{model:?} {step}");
        }
    }
    let courant = |courant| {
        super::super::start(
            ModelId::TunamiN2,
            &start,
            &[],
            &Options {
                courant,
                ..closed()
            },
        )
        .unwrap()
    };
    assert!(courant(0.95).is_ok());
    assert!(courant(1.05).is_err() && courant(0.0).is_err() && courant(f64::NAN).is_err());
}
