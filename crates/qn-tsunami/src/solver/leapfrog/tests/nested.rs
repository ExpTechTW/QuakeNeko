//! Grids inside grids.

use std::slice::from_ref;

use super::{closed, level, run, until};
use crate::ModelId;
use crate::grid::{Field, Geometry, Grid};
use crate::solver::{Edge, Level, Options, Solver};

/// The grid of cells `ratio` times finer over `nx`·`ny` cells of `outer`, whose
/// first is `i`, `j`.
fn inside(outer: &Grid, i: usize, j: usize, nx: usize, ny: usize, ratio: usize) -> Grid {
    let step = outer.step / ratio as f64;
    let first = |edge: f64| edge + step / 2.0;
    Grid::plane(
        first(outer.x(i) - outer.step / 2.0),
        first(outer.y(j) - outer.step / 2.0),
        step,
        nx * ratio,
        ny * ratio,
    )
}

fn nested(
    grids: &[Grid],
    parents: &[Option<usize>],
    depth: impl Fn(f64, f64) -> f64,
    eta: impl Fn(f64, f64) -> f64,
) -> Vec<Level> {
    grids
        .iter()
        .zip(parents)
        .map(|(g, &parent)| Level {
            parent,
            earliest_s: Vec::new(),
            ..level(Field::from_fn(g.clone(), &depth), &eta)
        })
        .collect()
}

/// Greatest difference between the outer grid of `a` and `fine`, a run on cells
/// `ratio` times finer over the same area.
fn against(a: &dyn Solver, fine: &dyn Solver, ratio: usize) -> f64 {
    let (s, f) = (a.surface(0), fine.surface(0));
    let mut most = 0.0_f64;
    for j in 0..s.grid.ny {
        for i in 0..s.grid.nx {
            let mut sum = 0.0;
            for q in 0..ratio * ratio {
                sum += f64::from(f.at(i * ratio + q % ratio, j * ratio + q / ratio));
            }
            most = most.max((f64::from(s.at(i, j)) - sum / (ratio * ratio) as f64).abs());
        }
    }
    most
}

/// Uneven ground from trenches of 7 km to mountains, in metres of depth.
fn uneven(x: f64, y: f64) -> f64 {
    let (x, y) = (x / 1000.0, y / 1000.0);
    2500.0 * ((x * 0.31).sin() * (y * 0.27).cos() + 0.8 * (x * 1.7 + 1.0).sin() * (y * 1.3).sin())
        + 1200.0
}

#[test]
fn a_wave_crosses_a_border_as_if_all_cells_were_fine() {
    let outer = Grid::plane(1500.0, 1500.0, 3000.0, 80, 60);
    let hump = |x: f64, y: f64| {
        (-((x - 60e3).powi(2) + (y - 90e3).powi(2)) / 2.0 / 15e3_f64.powi(2)).exp()
    };
    let depth = |_: f64, _: f64| 4000.0;
    // COMCOT is not here: on one grid it solves other equations.
    for (model, ratio) in [
        (ModelId::TunamiF1, 3),
        (ModelId::TunamiF1, 5),
        (ModelId::TunamiN2, 3),
        (ModelId::Jagurs, 3),
    ] {
        // The wave is about 0.25 m high at the border, where one coarse cell on each
        // side does not disperse it.
        let border = if model == ModelId::Jagurs { 4e-3 } else { 1e-4 };
        let child = inside(&outer, 35, 15, 30, 30, ratio);
        let all = inside(&outer, 0, 0, 80, 60, ratio);
        let mut two = run(
            model,
            &nested(&[outer.clone(), child], &[None, Some(0)], depth, hump),
            &closed(),
        );
        let like = |parts: usize| Options {
            step_s: Some(two.step_s() / parts as f64),
            ..closed()
        };
        let mut one = run(
            model,
            &nested(from_ref(&outer), &[None], depth, hump),
            &like(1),
        );
        let mut fine = run(model, &nested(&[all], &[None], depth, hump), &like(ratio));
        for (seconds, place) in [
            (300.0, "at the border"),
            (500.0, "inside"),
            (800.0, "beyond"),
        ] {
            until(two.as_mut(), seconds);
            // The others to the very same moment.
            let steps = (two.time_s() / one.step_s()).round() as usize;
            one.advance(steps - (one.time_s() / one.step_s()).round() as usize);
            fine.advance(ratio * steps - (fine.time_s() / fine.step_s()).round() as usize);
            let ours = against(two.as_ref(), fine.as_ref(), ratio);
            let coarse = against(one.as_ref(), fine.as_ref(), ratio);
            println!(
                "{model:?} 1:{ratio}, {place}: off a fine grid by {ours:.4} m, one coarse grid by {coarse:.4} m"
            );
            assert!(ours < 1.05 * coarse + border);
        }
        // What the border sends back stays behind it.
        let (a, b) = (two.surface(0), one.surface(0));
        let back = (0..60)
            .flat_map(|j| (0..33).map(move |i| (i, j)))
            .map(|(i, j)| (a.at(i, j) - b.at(i, j)).abs())
            .fold(0.0, f32::max);
        println!("sent back: {back:.4} m");
        assert!(f64::from(back) < border.max(1.5e-3));
    }
}

#[test]
fn grids_in_grids_keep_the_water_and_stay_calm_over_uneven_ground() {
    let outer = Grid::plane(1000.0, 1000.0, 2000.0, 40, 40);
    let child = inside(&outer, 10, 12, 16, 15, 4);
    let grand = inside(&child, 20, 15, 20, 24, 3);
    let hump = |x: f64, y: f64| {
        let off = ((x - 25e3).powi(2) + (y - 50e3).powi(2)) / 2.0 / 6e3_f64.powi(2);
        if uneven(x, y) > 0.0 {
            2.0 * (-off).exp()
        } else {
            0.0
        }
    };
    let levels = nested(
        &[outer, child, grand],
        &[None, Some(0), Some(1)],
        uneven,
        hump,
    );
    for model in [
        ModelId::TunamiF1,
        ModelId::EasyWave,
        ModelId::TunamiN2,
        ModelId::Comcot,
        ModelId::Jagurs,
    ] {
        let mut r = run(model, &levels, &closed());
        let before = r.volume_m3();
        let mut most = 0.0;
        for _ in 0..3 {
            r.advance(400);
            most = (0..3)
                .flat_map(|k| r.surface(k).data.into_iter().zip(&levels[k].depth.data))
                .filter(|(e, d)| !e.is_nan() && **d > 0.0)
                .fold(0.0_f32, |a, (e, _)| a.max(e.abs()));
            let change = r.volume_m3() / before - 1.0;
            println!(
                "{model:?}, {:.0} s: volume {change:+.1e}, highest {most:.2} m",
                r.time_s()
            );
            assert!(change.abs() < 1e-6, "{change:e}");
        }
        assert!(most < 3.0);
    }
}

#[test]
fn a_shore_in_a_finer_grid_is_flooded_as_if_all_cells_were_fine() {
    // 400 m deep, then a beach of 1 : 50 with a bay in the middle.
    let depth = |x: f64, y: f64| {
        let bay = 1500.0 * (-((y - 20e3) / 4e3).powi(2)).exp();
        (400.0f64).min((44e3 + bay - x) / 50.0)
    };
    let hump = |x: f64, y: f64| {
        3.0 * (-((x - 12e3).powi(2) + ((y - 20e3) / 3.0).powi(2)) / 2.0 / 3e3_f64.powi(2)).exp()
    };
    let outer = Grid::plane(400.0, 400.0, 800.0, 62, 50);
    let child = inside(&outer, 34, 10, 26, 30, 4);
    let all = inside(&outer, 0, 0, 62, 50, 4);
    for model in [ModelId::TunamiN2, ModelId::Comcot, ModelId::Jagurs] {
        let options = Options {
            manning: 0.025,
            ..closed()
        };
        let mut two = run(
            model,
            &nested(
                &[outer.clone(), child.clone()],
                &[None, Some(0)],
                depth,
                hump,
            ),
            &options,
        );
        let mut one = run(
            model,
            &nested(from_ref(&all), &[None], depth, hump),
            &options,
        );
        for r in [&mut two, &mut one] {
            until(r.as_mut(), 1500.0);
        }
        // Along the shore of the bay and beside it: how high the water came, and
        // how far inland.
        let shore = |r: &dyn Solver, level: usize, y: f64| {
            let g = r.grid(level).clone();
            let (_, j) = g.cell(42e3, y).unwrap();
            let e = r.extremes(level);
            let high = (0..g.nx)
                .filter(|&i| depth(g.x(i), y) < 0.0 && e.max_eta[j * g.nx + i].is_finite())
                .map(|i| (e.max_eta[j * g.nx + i], g.x(i)));
            high.fold((0.0f32, 0.0f64), |a, b| (a.0.max(b.0), a.1.max(b.1)))
        };
        for y in [14.1e3, 17.1e3, 20.1e3, 23.1e3] {
            let (a, b) = (shore(two.as_ref(), 1, y), shore(one.as_ref(), 0, y));
            println!(
                "{model:?}, y = {y}: {:.3} m and {:.0} m, all fine {:.3} m and {:.0} m",
                a.0, a.1, b.0, b.1
            );
            assert!((a.0 / b.0 - 1.0).abs() < 0.05 && (a.1 - b.1).abs() < 250.0);
        }
    }
}

/// Depth and land drawn for every cell anew: trenches of 9 km beside land, bays of
/// one cell, and none of it the same in the finer grid.
#[test]
fn long_runs_over_the_roughest_ground_end_calmer_than_they_began() {
    let dice = |x: f64, y: f64| {
        let v = (x * 12.9898 + y * 78.233).sin() * 43_758.545;
        v - v.floor()
    };
    let depth = |x: f64, y: f64| {
        let (kind, size) = (dice(x, y), dice(y, x + 1.0));
        if kind < 0.15 {
            -300.0 * size
        } else if kind < 0.3 {
            30.0 * size - 5.0
        } else {
            9000.0 * size * size + 1.0
        }
    };
    let sphere = |g: Grid, x0: f64, y0: f64| Grid {
        geometry: Geometry::Spherical,
        x0,
        y0,
        ..g
    };
    let step = 1.0 / 15.0;
    let outer = sphere(
        Grid::plane(0.0, 0.0, step, 30, 28),
        140.0 + step / 2.0,
        30.0 + step / 2.0,
    );
    let small = step / 4.0;
    let child = sphere(
        Grid::plane(0.0, 0.0, small, 40, 36),
        140.0 + 10.0 * step + small / 2.0,
        30.0 + 9.0 * step + small / 2.0,
    );
    let hump = |x: f64, y: f64| {
        if depth(x, y) > 0.0 {
            5.0 * (-((x - 141.0).powi(2) + (y - 31.0).powi(2)) * 20.0).exp()
        } else {
            0.0
        }
    };
    let levels = nested(&[outer, child], &[None, Some(0)], depth, hump);
    for (model, edge, days) in [
        // Linear water between walls keeps its energy, so this one would show a
        // border or a turning force that feeds waves.
        (ModelId::TunamiF1, Edge::Wall, 8.0),
        (ModelId::TunamiF1, Edge::Radiation, 1.0),
        (ModelId::EasyWave, Edge::Sponge, 1.0),
        (ModelId::TunamiN2, Edge::Wall, 1.0),
        (ModelId::Comcot, Edge::Radiation, 1.0),
        (ModelId::Jagurs, Edge::Wall, 1.0),
    ] {
        let options = Options {
            edge,
            courant: 0.8,
            manning: 0.0,
            ..Options::default()
        };
        let mut r = run(model, &levels, &options);
        let mut mean = |hours: f64| {
            until(r.as_mut(), hours * 3600.0);
            let (mut sum, mut count) = (0.0, 0.0);
            for _ in 0..20 {
                r.advance(7);
                for (e, d) in
                    (0..2).flat_map(|k| r.surface(k).data.into_iter().zip(&levels[k].depth.data))
                {
                    if *d > 0.0 && !e.is_nan() {
                        sum += f64::from(e * e);
                        count += 1.0;
                    }
                }
            }
            (sum / count).sqrt()
        };
        let heights = [1.0, 12.0 * days, 23.0 * days].map(&mut mean);
        println!(
            "{model:?}, {edge:?}: {heights:.4?} m on the mean after an hour, {} days and {days} days",
            days / 2.0
        );
        assert!(heights[2] < 1.05 * heights[0]);
    }
}
