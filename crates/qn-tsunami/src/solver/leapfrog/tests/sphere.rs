//! The metric of the sphere, the seam and the rotation of the Earth.

use std::f64::consts::TAU;

use super::{Leapfrog, closed, equations, exact, level, until, worst};
use crate::ModelId;
use crate::grid::{EARTH_RADIUS_M, Field, GRAVITY, Geometry, Grid};
use crate::solver::{Level, Options, Solver};

fn sphere(x0: f64, y0: f64, step: f64, nx: usize, ny: usize) -> Grid {
    Grid {
        geometry: Geometry::Spherical,
        ..Grid::plane(x0, y0, step, nx, ny)
    }
}

/// A swing of the whole ocean of a sphere without land, between two meridians 90°
/// apart where nothing flows across: η = cos²φ·cos 2λ·cos ωt with
/// ω² = 6·g·h/R².
#[test]
fn the_ocean_of_a_whole_sphere_swings_as_its_harmonics_do() {
    let depth = 4000.0;
    let omega = (6.0 * GRAVITY * depth).sqrt() / EARTH_RADIUS_M;
    let shape = |x: f64, y: f64| y.to_radians().cos().powi(2) * (2.0 * x).to_radians().cos();
    for model in [ModelId::TunamiF1, ModelId::TunamiN2] {
        let errors: Vec<f64> = [5.0, 2.5]
            .iter()
            .map(|&step| {
                let (nx, ny) = ((90.0 / step) as usize, (180.0 / step) as usize);
                let grid = sphere(step / 2.0, step / 2.0 - 90.0, step, nx, ny);
                let height = 1e-3;
                let start = level(Field::new(grid, depth as f32), |x, y| height * shape(x, y));
                let mut run = exact(model, &[start], &closed());
                until(&mut run, 1.25 * TAU / omega);
                let now = (omega * run.time_s()).cos();
                worst(&run, |x, y| height * shape(x, y) * now) / height
            })
            .collect();
        println!("{model:?}: {errors:?}");
        assert!(
            errors[1] < 5e-3 && errors[1] < errors[0] / 3.5,
            "{errors:?}"
        );
    }
}

#[test]
fn a_wave_round_the_earth_does_not_see_the_seam() {
    let depth = |shift: usize| {
        Field::from_fn(sphere(-178.0, -58.0, 4.0, 90, 30), move |x, y| {
            let x = x + 4.0 * shift as f64;
            3000.0 + 2500.0 * (3.0 * x).to_radians().sin() * (5.0 * y).to_radians().cos()
                - if (8.0 * x).to_radians().cos() > 0.9 && y > 20.0 {
                    6000.0
                } else {
                    0.0
                }
        })
    };
    let hump = |shift: usize| {
        move |x: f64, y: f64| {
            let away = (x + 4.0 * shift as f64 + 540.0).rem_euclid(360.0) - 180.0;
            (-(away.powi(2) + (y + 10.0).powi(2)) / 200.0).exp()
        }
    };
    for model in [ModelId::TunamiF1, ModelId::TunamiN2, ModelId::Jagurs] {
        let options = Options {
            coriolis: true,
            ..closed()
        };
        // The hump lies in the middle of the one and on the seam of the other.
        let mut runs =
            [0, 45].map(|shift| exact(model, &[level(depth(shift), hump(shift))], &options));
        for run in &mut runs {
            until(run, 60e3);
        }
        let [a, b] = [runs[0].surface(0), runs[1].surface(0)];
        let mut most = 0.0f32;
        for j in 0..30 {
            for i in 0..90 {
                let (p, q) = (a.at((i + 45) % 90, j), b.at(i, j));
                assert_eq!(p.is_nan(), q.is_nan());
                most = most.max(if p.is_nan() { 0.0 } else { (p - q).abs() });
            }
        }
        assert!(most < 1e-6, "{model:?}: {most}");
    }
}

/// A flat ocean round the Earth at 75° north in cells of 14 km, where short waves
/// disperse, with a hump at the longitude `x0`; and the two kinds of equations that
/// have dispersive terms.
fn northern_ring(x0: f64) -> Level {
    let grid = sphere(-179.75, 70.25, 0.5, 720, 20);
    level(Field::new(grid, 5000.0), move |x, y| {
        let away = (x - x0 + 540.0).rem_euclid(360.0) - 180.0;
        (-((away * 0.26).powi(2) + (y - 75.0).powi(2)) / 0.5).exp()
    })
}

fn dispersive(model: ModelId, start: &Level) -> Leapfrog<f64> {
    // COMCOT adds the terms to its outer grid when there are grids inside it.
    let physics = [equations(model, 2).unwrap()[0]; 2];
    let options = Options {
        coriolis: true,
        ..closed()
    };
    Leapfrog::new(&physics, std::slice::from_ref(start), &[], &options).unwrap()
}

#[test]
fn a_dispersive_wave_does_not_see_the_seam() {
    for model in [ModelId::Jagurs, ModelId::Comcot] {
        // The second hump lies on the seam, half of the Earth from the first.
        let [a, b] = [-0.25, 179.75].map(|x0| {
            let mut run = dispersive(model, &northern_ring(x0));
            until(&mut run, 3600.0);
            run.surface(0)
        });
        let mut most = 0.0f32;
        for j in 0..20 {
            for i in 0..720 {
                most = most.max((a.at((i + 360) % 720, j) - b.at(i, j)).abs());
            }
        }
        println!("{model:?}: {most:e} m of a hump of 1 m");
        assert!(most < 1e-6, "{model:?}: {most}");
    }
}

#[test]
fn a_dispersive_wave_goes_round_the_earth_without_growing() {
    for model in [ModelId::Jagurs, ModelId::Comcot] {
        let mut run = dispersive(model, &northern_ring(179.75));
        let mut mean_square = |from_s: f64| {
            until(&mut run, from_s);
            let mut sum = 0.0;
            for _ in 0..20 {
                let next = run.time_s() + 180.0;
                until(&mut run, next);
                sum += run
                    .surface(0)
                    .data
                    .iter()
                    .map(|v| f64::from(v * v))
                    .sum::<f64>();
            }
            sum / 20.0
        };
        let (early, late) = (mean_square(3600.0), mean_square(82_800.0));
        println!("{model:?}: mean square after an hour {early:.4}, after a day {late:.4}");
        assert!(late < 1.05 * early, "{model:?}: {early} {late}");
    }
}

/// The surface at the angle `gamma` from the middle of a round hump of the width
/// `width` on a sphere without land: a sum of Legendre's polynomials P_l, each of
/// which swings with ω² = l·(l + 1)·g·h/R². All angles in radians, `turn` = c·t/R.
fn round_hump(width: f64, gamma: f64, turn: f64) -> f64 {
    let legendre = |x: f64, most: usize| {
        let mut p = vec![1.0, x];
        for l in 1..most {
            let n = l as f64;
            p.push(((2.0 * n + 1.0) * x * p[l] - n * p[l - 1]) / (n + 1.0));
        }
        p
    };
    let most = 90;
    let there = legendre(gamma.cos(), most);
    let parts = 4000;
    let mut weights = vec![0.0; most];
    for k in 0..parts {
        let g = (f64::from(k) + 0.5) * std::f64::consts::PI / f64::from(parts);
        let f =
            (-(g / width).powi(2) / 2.0).exp() * g.sin() * std::f64::consts::PI / f64::from(parts);
        for (w, p) in weights.iter_mut().zip(legendre(g.cos(), most)) {
            *w += f * p;
        }
    }
    (0..most)
        .map(|l| {
            let n = l as f64;
            (n + 0.5) * weights[l] * there[l] * ((n * (n + 1.0)).sqrt() * turn).cos()
        })
        .sum()
}

#[test]
fn a_wave_meets_itself_on_the_far_side_of_the_earth() {
    let depth = 4000.0;
    let grid = sphere(-179.0, -89.0, 2.0, 180, 90);
    let away = |x: f64, y: f64| {
        (x.to_radians().cos() * y.to_radians().cos())
            .clamp(-1.0, 1.0)
            .acos()
    };
    let width = 12.0_f64.to_radians();
    let start = [level(Field::new(grid.clone(), depth as f32), |x, y| {
        (-(away(x, y) / width).powi(2) / 2.0).exp()
    })];
    let mut run = super::run(ModelId::TunamiF1, &start, &closed());
    // One place over the pole, one along the equator, and the far side.
    for (x, y, half_turns) in [
        (91.0, 1.0, 0.5),
        (179.0, 61.0, 0.67),
        (179.0, 1.0, 0.95),
        (179.0, 1.0, 1.05),
    ] {
        let seconds = half_turns * std::f64::consts::PI * EARTH_RADIUS_M / (GRAVITY * depth).sqrt();
        until(run.as_mut(), seconds);
        let turn = run.time_s() * (GRAVITY * depth).sqrt() / EARTH_RADIUS_M;
        let expected = round_hump(width, away(x, y), turn);
        let (i, j) = grid.cell(x, y).unwrap();
        let got = f64::from(run.eta(0, i, j));
        println!("{x}, {y} after {seconds:.0} s: {got:.4} m, expected {expected:.4} m");
        assert!((got - expected).abs() < 0.02);
    }
}

/// The turning force does no work: water in a basin with uneven ground is no
/// higher after a day.
#[test]
fn a_day_of_rotation_over_uneven_ground_feeds_no_waves() {
    let grid = sphere(140.0, 25.0, 0.25, 60, 60);
    let ground = |x: f64, y: f64| {
        let v = 4000.0
            + 3900.0 * (x * 9.7).sin() * (y * 11.3).cos()
            + 1500.0 * (x * 31.0 + y * 23.0).sin();
        if v < 50.0 { -100.0 } else { v }
    };
    let depth = Field::from_fn(grid, ground);
    let start = level(depth, |x, y| {
        (-((x - 147.0).powi(2) + (y - 32.0).powi(2)) / 2.0).exp()
    });
    let mut run = super::run(
        ModelId::TunamiF1,
        &[start],
        &Options {
            coriolis: true,
            ..closed()
        },
    );
    let mut squares = |time: f64| {
        until(run.as_mut(), time);
        // The mean over two hours, so that it does not matter where the waves are.
        let mut sum = 0.0;
        for _ in 0..40 {
            let next = run.time_s() + 180.0;
            until(run.as_mut(), next);
            let s = run.surface(0);
            sum += s
                .data
                .iter()
                .filter(|v| !v.is_nan())
                .map(|v| f64::from(v * v))
                .sum::<f64>();
        }
        sum
    };
    let (early, late) = (squares(7200.0), squares(86_400.0));
    println!("mean square after 2 hours {early:.4}, after a day {late:.4}");
    assert!(late < 1.1 * early);
}
