//! What the models take from the depth and the options they are given.

use super::*;
use crate::grid::Geometry;
use crate::model::MODELS;

/// A shelf of 6 to 60 m with islands next to deep water, on the sphere, and a finer
/// grid over the middle of it.
fn shelf(grids: usize) -> Vec<Level> {
    let ground = |x: f64, y: f64| {
        let shelf = 33.0 + 27.0 * (x * 37.0).sin() * (y * 41.0).cos();
        if (x * 23.0).cos() * (y * 29.0).sin() > 0.9 {
            -20.0
        } else if x < 141.0 {
            3000.0
        } else {
            shelf
        }
    };
    let hump = |x: f64, y: f64| (-((x - 140.8).powi(2) + (y - 36.0).powi(2)) / 0.02).exp();
    let grid = |x0: f64, y0: f64, step: f64, nx: usize, ny: usize| Grid {
        geometry: Geometry::Spherical,
        ..Grid::plane(x0 + step / 2.0, y0 + step / 2.0, step, nx, ny)
    };
    let all = [
        grid(140.0, 35.0, 0.05, 40, 40),
        grid(140.75, 35.75, 0.05 / 3.0, 30, 30),
    ];
    all.into_iter()
        .take(grids)
        .enumerate()
        .map(|(k, g)| Level {
            parent: k.checked_sub(1),
            ..level(Field::from_fn(g, ground), hump)
        })
        .collect()
}

#[test]
fn every_model_moves_and_records_all_of_the_sea() {
    let options = closed();
    for model in MODELS.iter().map(|m| m.id) {
        let levels = shelf(1);
        let wet: Vec<bool> = levels[0].depth.data.iter().map(|&d| d > 0.0).collect();
        let mut run = crate::solver::start(model, levels, Vec::new(), &options).unwrap();
        let recorded = |run: &dyn Solver| -> Vec<bool> {
            let e = run.extremes(0);
            e.max_eta.iter().map(|v| v.is_finite()).collect()
        };
        assert_eq!(recorded(run.as_ref()), wet, "{model:?}");
        run.advance(100);
        // The islands are too high to be flooded.
        assert_eq!(recorded(run.as_ref()), wet, "{model:?}");
        let surface = run.surface(0).data;
        assert!(surface.iter().zip(&wet).all(|(v, w)| *w || v.is_nan()));
    }
}

/// easyWave sets no water to land. `ewGrid.cpp` of the program raises a depth between 0
/// and `-min_depth` to that depth, so a wave runs over a shelf of 4 m as over one of
/// 10 m, at √(g·10 m).
#[test]
fn easy_wave_carries_waves_over_shallow_water_as_if_it_were_deeper() {
    let step = 100.0;
    let shelf = |depth_m: f64, model: ModelId| {
        let grid = Grid::plane(step / 2.0, step / 2.0, step, 200, 6);
        let depth = Field::from_fn(grid, |_, _| depth_m);
        let hump = |x: f64, _: f64| (-((x - 3000.0) / 800.0).powi(2)).exp();
        let mut run =
            crate::solver::start(model, vec![level(depth, hump)], Vec::new(), &closed()).unwrap();
        until(run.as_mut(), 900.0);
        run.surface(0).data[..200].to_vec()
    };
    let shallow = shelf(4.0, ModelId::EasyWave);
    assert_eq!(shallow, shelf(10.0, ModelId::EasyWave));
    assert_eq!(shallow, shelf(4.0, ModelId::TunamiF1));
    // Half of the hump runs east; the other half has come back from the western wall and
    // is 6 km behind.
    let top = (90..200)
        .max_by(|&a, &b| shallow[a].total_cmp(&shallow[b]))
        .unwrap();
    let arrived = (top as f64 + 0.5) * step;
    let expected = 3000.0 + 900.0 * (crate::grid::GRAVITY * 10.0).sqrt();
    assert!(
        (arrived - expected).abs() < 2.0 * step,
        "{arrived} {expected}"
    );
    assert!((shallow[top] - 0.5).abs() < 0.02, "{}", shallow[top]);
}

/// The earthquake lifts a coast by 1 m and with it 0.6 m of water out of the sea.
/// That is land from then on: without a height where the shore is a wall, with that
/// of the water where the sea comes back over it.
#[test]
fn sea_floor_raised_out_of_the_water_has_a_height_only_once_it_is_flooded() {
    let step = 500.0;
    let grid = Grid::plane(step / 2.0, step / 2.0, step, 60, 6);
    let cell = |x: f64| (x / step) as usize;
    let depth = Field::from_fn(grid, |x, _| match cell(x) {
        k @ ..38 => 20.0 * (40 - k) as f64 - 1.0,
        38 | 39 => -0.4,
        _ => -6.0,
    });
    for model in MODELS.iter() {
        let start = level(depth.clone(), |x, _| f64::from(u8::from(cell(x) > 29)));
        let mut run = crate::solver::start(model.id, vec![start], Vec::new(), &closed()).unwrap();
        let heights = |run: &dyn Solver| run.extremes(0).max_eta[37..41].to_vec();
        let dry = f32::NEG_INFINITY;
        assert_eq!(
            heights(run.as_ref()),
            [1.0, dry, dry, dry],
            "{:?}",
            model.id
        );
        until(run.as_mut(), 3600.0);
        let now = heights(run.as_ref());
        for v in &now[1..3] {
            let flooded = *v > 0.4;
            assert!(
                if model.inundation { flooded } else { *v == dry },
                "{:?}: {now:?}",
                model.id
            );
        }
        assert_eq!(now[3], dry, "{:?}", model.id);
    }
}

/// `min_depth_m`, `manning` and `coriolis`, each with the models and numbers of
/// grids whose results it changes.
#[test]
fn a_model_uses_the_numbers_it_says_and_no_others() {
    use ModelId::{Comcot, EasyWave, Jagurs, TunamiF1, TunamiN2};
    let given = Options {
        manning: 0.025,
        coriolis: true,
        min_depth_m: 10.0,
        ..closed()
    };
    let changed = [
        Options {
            min_depth_m: 30.0,
            ..given
        },
        Options {
            manning: 0.05,
            ..given
        },
        Options {
            coriolis: false,
            ..given
        },
    ];
    for (model, grids, uses) in [
        (TunamiF1, 1, [true, false, true]),
        (TunamiF1, 2, [true, false, true]),
        (EasyWave, 1, [true, false, true]),
        (EasyWave, 2, [true, false, true]),
        (TunamiN2, 1, [false, true, true]),
        (TunamiN2, 2, [false, true, true]),
        (Comcot, 1, [false, true, true]),
        (Comcot, 2, [true, true, true]),
        (Jagurs, 1, [false, true, true]),
        (Jagurs, 2, [false, true, true]),
    ] {
        let highest = |options: &Options| -> Vec<Vec<u32>> {
            let options = Options {
                // The same steps whatever the depth counts as.
                step_s: Some(10.0),
                ..*options
            };
            let mut run = run(model, &shelf(grids), &options);
            run.advance(120);
            let of = |k: usize| run.extremes(k).max_eta.iter().map(|v| v.to_bits());
            (0..grids).map(|k| of(k).collect()).collect()
        };
        let before = highest(&given);
        let found = changed.map(|options| highest(&options) != before);
        assert_eq!(found, uses, "{model:?} on {grids} grids");
    }
}
