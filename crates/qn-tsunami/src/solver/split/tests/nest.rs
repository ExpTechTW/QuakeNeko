//! Grids inside grids.

use super::*;
use crate::Error;

const OUTER: (f64, f64, f64, f64) = (140.0, 144.0, 30.0, 34.0);

/// A grid of 10 cells to a degree over [`OUTER`] with the given ones in it, all
/// over the bed `depth`.
fn grids(inner: &[(f64, f64, f64, f64, u32)], depth: impl Fn(f64, f64) -> f64) -> Vec<Level> {
    let hill = |x: f64, y: f64| (-4.0 * ((x - 141.0).powi(2) + (y - 31.0).powi(2))).exp();
    let (w, e, s, n) = OUTER;
    let mut all = vec![(w, e, s, n, 10)];
    all.extend(inner);
    all.iter()
        .enumerate()
        .map(|(k, &(w, e, s, n, per_degree))| {
            let grid = Grid::spherical(w, e, s, n, per_degree).unwrap();
            Level {
                parent: (k > 0).then_some(0),
                earliest_s: Vec::new(),
                ..level(
                    Field::from_fn(grid.clone(), &depth),
                    Field::from_fn(grid, hill),
                )
            }
        })
        .collect()
}

/// 0.2° are two cells of the outer grid.
#[test]
fn a_grid_may_be_two_outer_cells_from_the_edge_and_from_the_next_one() {
    for model in MODELS {
        for per_degree in [10, 20, 30, 40, 80] {
            let inner = [
                (140.2, 141.8, 30.2, 33.8, per_degree),
                (142.0, 143.8, 30.2, 33.8, per_degree),
            ];
            let options = Options {
                edge: Edge::Wall,
                ..Options::default()
            };
            let run = |levels| {
                let mut s = start(model, levels, Vec::new(), &options).unwrap();
                until(&mut *s, 1500.0);
                s
            };
            let one = run(grids(&[], |_, _| 4000.0));
            let two = run(grids(&inner, |_, _| 4000.0));
            // Coarse waves are what both hold; the finer grids change them little.
            let (a, b) = (one.surface(0), two.surface(0));
            let top = a.data.iter().fold(0.0f32, |t, v| t.max(v.abs()));
            let off = a
                .data
                .iter()
                .zip(&b.data)
                .fold(0.0f32, |t, (a, b)| t.max((a - b).abs()));
            println!(
                "{model:?} ratio {}: wave {top:.3} m, largest difference {off:.4} m",
                per_degree / 10
            );
            assert!(b.data.iter().all(|v| v.is_finite()));
            assert!(off < 0.15 * top, "{model:?} {per_degree}: {off} of {top}");
        }
    }
}

#[test]
fn grids_that_break_a_rule_are_refused() {
    let bad = [
        // A cell of 1/10° does not hold a whole number of cells of 1/25°.
        vec![(141.0, 142.0, 31.0, 32.0, 25)],
        // Starts, and ends, inside an outer cell.
        vec![(141.05, 142.0, 31.0, 32.0, 20)],
        vec![(141.0, 142.05, 31.0, 32.0, 20)],
        // One outer cell from the western and from the northern edge.
        vec![(140.1, 142.0, 31.0, 32.0, 20)],
        vec![(141.0, 142.0, 31.0, 33.9, 20)],
        // One outer cell between two grids, and grids over each other.
        vec![
            (140.5, 141.5, 31.0, 32.0, 20),
            (141.6, 142.5, 31.0, 32.0, 20),
        ],
        vec![
            (140.5, 141.5, 31.0, 32.0, 20),
            (141.0, 142.5, 31.5, 32.5, 20),
        ],
    ];
    for inner in bad {
        let result = start(
            ModelId::GeoClaw,
            grids(&inner, |_, _| 100.0),
            Vec::new(),
            &Options::default(),
        );
        assert!(matches!(result, Err(Error::Input("grids", _))), "{inner:?}");
    }
}

#[test]
fn still_water_stays_still_over_the_edges_of_nested_grids() {
    let rough = |x: f64, y: f64| 2000.0 * ((3.0 * x).sin() * (4.0 * y).cos() + 0.5);
    let inner = [
        (140.5, 141.5, 30.5, 33.0, 40),
        (142.0, 143.5, 31.0, 32.0, 20),
    ];
    for model in MODELS {
        let mut levels = grids(&inner, rough);
        for l in &mut levels {
            l.initial.data.fill(0.0);
        }
        // Water that moves far from the inner grids keeps all of them at work.
        *levels[0].initial.at_mut(38, 38) = 1e-3;
        let mut s = start(model, levels, Vec::new(), &Options::default()).unwrap();
        s.advance(3);
        for k in 1..3 {
            assert!(
                s.surface(k).data.iter().all(|v| v.is_nan() || *v == 0.0),
                "{model:?} {k}"
            );
        }
    }
}

/// A channel of cells of 2 km with an inner grid of cells of `2 km / ratio` in its
/// middle, and a wave that runs through it.
fn channel(model: ModelId, ratio: Option<usize>) -> Box<dyn Solver> {
    let outer = Grid::plane(1e3, 1e3, 2e3, 400, 8);
    let hump = |x: f64, _: f64| 0.2 * (-((x - 100e3) / 20e3).powi(2)).exp();
    let mut grids = vec![outer];
    if let Some(ratio) = ratio {
        let step = 2e3 / ratio as f64;
        let first = |cells: f64| cells * 2e3 + step / 2.0;
        grids.push(Grid::plane(
            first(150.0),
            first(2.0),
            step,
            100 * ratio,
            4 * ratio,
        ));
    }
    let levels = grids.into_iter().enumerate().map(|(k, grid)| Level {
        parent: (k > 0).then_some(0),
        earliest_s: Vec::new(),
        ..level(Field::new(grid.clone(), 4000.0), Field::from_fn(grid, hump))
    });
    let options = Options {
        edge: Edge::Radiation,
        ..basin()
    };
    start(model, levels.collect(), Vec::new(), &options).unwrap()
}

/// Whatever the borders send back or change is a difference to the channel without
/// an inner grid.
#[test]
fn a_wave_passes_the_borders_of_an_inner_grid() {
    let speed = (crate::grid::GRAVITY * 4000.0f64).sqrt();
    for model in MODELS {
        for ratio in [1, 3, 5] {
            // The crest is in the inner grid, 100 km behind its first border.
            let inside = 300e3 / speed;
            let (mut one, mut two) = (channel(model, None), channel(model, Some(ratio)));
            until(&mut *one, inside);
            until(&mut *two, inside);
            let before = |i: usize| (one.eta(0, i, 4) - two.eta(0, i, 4)).abs();
            let back = (0..150).map(before).fold(0.0f32, f32::max) / 0.1;
            let through = 620e3 / speed;
            until(&mut *one, through);
            until(&mut *two, through);
            let top = |s: &dyn Solver| (250..400).map(|i| s.eta(0, i, 4)).fold(0.0f32, f32::max);
            let passed = top(&*two) / top(&*one);
            println!("{model:?} ratio {ratio}: {back:.4} comes back, {passed:.4} passes");
            assert!(back < 0.01, "{model:?} {ratio}: {back}");
            assert!((passed - 1.0).abs() < 0.03, "{model:?} {ratio}: {passed}");
        }
    }
}

/// A seamount in an inner grid, against fine cells everywhere and against coarse
/// cells everywhere.
#[test]
fn an_inner_grid_gives_what_fine_cells_everywhere_give() {
    let round = |x: f64, y: f64, size: f64| (-(x.powi(2) + y.powi(2)) / size.powi(2)).exp();
    let bed = |x: f64, y: f64| 2000.0 - 1900.0 * round(x - 150e3, y - 110e3, 15e3);
    let hump = |x: f64, y: f64| round(x - 70e3, y - 100e3, 40e3);
    let make = |step: f64, (x, y): (f64, f64), (nx, ny): (usize, usize), parent| {
        let grid = Grid::plane(x + step / 2.0, y + step / 2.0, step, nx, ny);
        Level {
            parent,
            earliest_s: Vec::new(),
            ..level(
                Field::from_fn(grid.clone(), bed),
                Field::from_fn(grid, hump),
            )
        }
    };
    let coarse = || make(4e3, (0.0, 0.0), (60, 50), None);
    let fine = || make(1e3, (0.0, 0.0), (240, 200), None);
    let inner = || make(1e3, (100e3, 60e3), (100, 100), Some(0));
    for model in MODELS {
        // Steps that end at the same time.
        let run = |levels, step| {
            let options = Options {
                step_s: Some(step),
                ..basin()
            };
            let mut s = start(model, levels, Vec::new(), &options).unwrap();
            until(&mut *s, 900.0);
            s
        };
        let (whole, rough) = (run(vec![fine()], 4.5), run(vec![coarse()], 18.0));
        let nested = run(vec![coarse(), inner()], 18.0);
        let (mut top, mut off, mut off_rough) = (0.0f32, 0.0f32, 0.0f32);
        for k in 0..100 * 100 {
            let (i, j) = (k % 100, k / 100);
            let exact = whole.eta(0, i + 100, j + 60);
            top = top.max(exact.abs());
            off = off.max((nested.eta(1, i, j) - exact).abs());
            off_rough = off_rough.max((rough.eta(0, (i + 100) / 4, (j + 60) / 4) - exact).abs());
        }
        println!(
            "{model:?}: wave {top:.3} m, nested off by {off:.4} m, coarse by {off_rough:.4} m"
        );
        assert!(
            off < 0.05 * top && off < 0.4 * off_rough,
            "{model:?}: {off}"
        );
    }
}

/// Grids from data that do not agree, in a basin that is closed: only the inner one
/// knows the island in its middle, and only the outer one a second island, over water
/// that the inner one lifts at the start.
fn grids_that_disagree() -> Vec<Level> {
    let mut levels = grids(&[(141.4, 142.6, 31.4, 32.6, 20)], |_, _| 200.0);
    let places = [(141.6, 31.6, 0.1), (142.0, 32.0, 0.3)];
    for (l, (x0, y0, size)) in levels.iter_mut().zip(places) {
        l.depth = Field::from_fn(l.depth.grid.clone(), |x, y| {
            let island = (x - x0).abs() < size && (y - y0).abs() < size;
            if island { -30.0 } else { 200.0 }
        });
        for (w, z) in l.initial.data.iter_mut().zip(&l.depth.data) {
            *w = if *z > 0.0 { *w } else { 0.0 };
        }
    }
    levels
}

/// Where the outer grid has 200 m of water and the inner one land there must not be a
/// hole that the sea pours into, and where the outer one has land the water that the
/// inner one lifts is not an arrival.
#[test]
fn an_outer_grid_takes_the_bed_of_the_inner_one() {
    for model in MODELS {
        let mut s = start(model, grids_that_disagree(), Vec::new(), &basin()).unwrap();
        let volume = s.volume_m3();
        s.advance(1);
        let island = s.grid(0).cell(141.6, 31.6).unwrap();
        assert!(s.eta(0, island.0, island.1) > 0.05);
        let arrival = s.extremes(0).arrival_s[island.1 * s.grid(0).nx + island.0];
        assert!(arrival.is_nan(), "{model:?}: {arrival}");

        until(&mut *s, 3.0 * 3600.0);
        let change = s.volume_m3() / volume - 1.0;
        let speeds = (0..2).flat_map(|k| s.extremes(k).max_speed.clone());
        let fastest = speeds.fold(0.0f32, f32::max);
        println!("{model:?}: volume {change:+.4}, up to {fastest:.2} m/s");
        // A wave of 1 m over 200 m has √(g/h) = 0.22 m/s.
        assert!(fastest < 0.5, "{model:?}: {fastest}");
        assert!(change.abs() < 0.02, "{model:?}: {change}");
    }
}
