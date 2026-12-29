//! Numbers of the original programs on two small seas made from formulas.
//!
//! They were made in double precision with g = 9.81 m/s² and the radius and the
//! rotation of [`crate::grid`]. Ours start the fluxes with half a step. COMCOT and
//! TUNAMI-N2 leave them at zero for the first step, JAGURS and easyWave start with a
//! whole one, so that their waves are half a step late or early: the numbers are the
//! means of the steps `n` and `n + 1`, or of `n - 1` and `n`.

use super::{closed, level, run};
use crate::ModelId;
use crate::grid::{Field, Geometry, Grid};
use crate::solver::{Options, Solver};

/// A gauge: column, row, the highest |η| there, and η at some steps.
type Gauge<'a> = (usize, usize, f64, &'a [(usize, f64)]);

/// The greatest difference from the gauges, in shares of their highest wave.
fn apart(run: &mut dyn Solver, steps: usize, gauges: &[Gauge<'_>]) -> f64 {
    let mut most = 0.0f64;
    for step in 1..=steps {
        run.advance(1);
        for &(i, j, peak, values) in gauges {
            for &(_, value) in values.iter().filter(|(at, _)| *at == step) {
                let off = (f64::from(run.eta(0, i, j)) - value) / peak;
                println!("({i}, {j}) step {step}: {value} and {:.3} %", 100.0 * off);
                most = most.max(off.abs());
            }
        }
    }
    most
}

/// Land in the three outermost cells, as the programs were given it.
fn walled(grid: &Grid, i: usize, j: usize, depth: f64) -> f64 {
    let inside = (3..grid.nx - 3).contains(&i) && (3..grid.ny - 3).contains(&j);
    if inside { depth } else { -999.0 }
}

fn sea(grid: Grid, depth: impl Fn(f64, f64) -> f64) -> Field {
    let mut field = Field::new(grid.clone(), 0.0);
    for j in 0..grid.ny {
        for i in 0..grid.nx {
            *field.at_mut(i, j) = walled(&grid, i, j, depth(grid.x(i), grid.y(j))) as f32;
        }
    }
    field
}

/// COMCOT 1.7, linear on the sphere with the Coriolis force. The scheme printed in
/// the manual of TUNAMI-FF gives the same numbers to 1e-12.
#[test]
fn the_linear_scheme_gives_the_waves_of_comcot_and_tunami_f1() {
    let step = 1.0 / 6.0;
    let grid = Grid {
        geometry: Geometry::Spherical,
        ..Grid::plane(140.0 + step / 2.0, 30.0 + step / 2.0, step, 150, 120)
    };
    let depth = sea(grid, |x, y| {
        4000.0 + 1500.0 * (40.0 * x).to_radians().sin() * (25.0 * y).to_radians().cos()
    });
    let start = [level(depth, |x, y| {
        2.0 * (-(((x - 150.0) * 0.8).powi(2) + (y - 38.0).powi(2))).exp()
    })];
    let options = Options {
        step_s: Some(20.0),
        coriolis: true,
        ..closed()
    };
    let gauges: [Gauge<'_>; 4] = [
        (
            60,
            48,
            1.9774,
            &[(45, -0.46902), (90, -0.07827), (359, 0.03061)],
        ),
        (
            110,
            90,
            0.1753,
            &[(225, 0.09026), (315, -0.03045), (359, -0.02975)],
        ),
        (
            75,
            12,
            0.2352,
            &[(135, 0.13950), (225, 0.07310), (315, -0.05573)],
        ),
        (
            15,
            70,
            0.2561,
            &[
                (180, 0.25597),
                (225, -0.11737),
                (270, 0.18816),
                (315, -0.16721),
            ],
        ),
    ];
    let mut run = run(ModelId::TunamiF1, &start, &options);
    let most = apart(run.as_mut(), 359, &gauges);
    assert!(most < 5e-4, "{most}");
    // That is the outer grid of COMCOT: the program has no dispersive terms on the sphere.
    let outer = |model, grids| super::equations(model, grids).unwrap()[0];
    assert_eq!(outer(ModelId::Comcot, 2), outer(ModelId::TunamiF1, 1));
}

/// The listing of TUNAMI-N2 in its manual (v3.1), non-linear on the plane with
/// friction and a flooded valley. Where it is compared, ours differs from it by up
/// to 0.3 %; right at the water's edge single moments differ by up to 19 %.
#[test]
fn a_flooded_valley_is_that_of_tunami_n2() {
    let depth = sea(Grid::plane(50.0, 50.0, 100.0, 160, 60), |x, y| {
        let inland = x - 8400.0;
        if inland < 0.0 {
            (-inland / 60.0).min(40.0)
        } else {
            -inland / 200.0 * (1.0 + 0.5 * (std::f64::consts::TAU * y / 6000.0).cos())
        }
    });
    let options = Options {
        step_s: Some(2.0),
        manning: 0.025,
        ..closed()
    };
    let gauges: [Gauge<'_>; 3] = [
        (
            55,
            40,
            2.0675,
            &[
                (50, 0.91853),
                (100, 0.39304),
                (150, 1.14670),
                (200, 1.50347),
                (300, 0.58939),
            ],
        ),
        (
            78,
            30,
            2.2789,
            &[(100, 0.86004), (150, 1.50386), (200, 1.26593)],
        ),
        (
            86,
            30,
            2.7837,
            &[
                (150, 0.66131),
                (200, 2.08129),
                (300, 1.45341),
                (400, 1.63038),
                (600, 1.13784),
                (899, 1.05504),
            ],
        ),
    ];
    // All land is below the 50 m that COMCOT leaves out.
    for model in [ModelId::TunamiN2, ModelId::Comcot] {
        let start = [level(depth.clone(), |x, y| {
            6.0 * (-((x - 3000.0).powi(2) + (y - 2000.0).powi(2)) / 2e6).exp()
        })];
        let mut run = run(model, &start, &options);
        let most = apart(run.as_mut(), 900, &gauges);
        assert!(most < 5e-3, "{model:?}: {most}");
        let highest = run.extremes(0).max_eta.iter().zip(&depth.data);
        let water: Vec<f64> = highest
            .filter(|(e, d)| **d <= 0.0 && e.is_finite())
            .map(|(e, d)| f64::from(e + d))
            .collect();
        let sum = water.iter().sum::<f64>();
        println!(
            "{model:?}: {} cells of land, {sum:.2} m of water",
            water.len()
        );
        assert!(water.len().abs_diff(381) <= 4, "{}", water.len());
        assert!((sum / 586.54 - 1.0).abs() < 0.01, "{sum}");
    }
}

/// JAGURS (V0704) with its dispersive terms solved to 1e-12. A hump of 12 km in
/// 5000 m of water leaves a train of waves; without the terms the first gauge has
/// -0.085 m instead of -0.207 m at step 90.
#[test]
fn a_dispersive_train_of_waves_is_that_of_jagurs() {
    let step = 1.0 / 30.0;
    let grid = Grid {
        geometry: Geometry::Spherical,
        ..Grid::plane(146.0 + step / 2.0, 36.0 + step / 2.0, step, 150, 120)
    };
    let depth = sea(grid, |x, y| {
        5000.0 + 2000.0 * (120.0 * x).to_radians().sin() * (90.0 * y).to_radians().cos()
    });
    let start = [level(depth, |x, y| {
        3.0 * (-(((x - 148.0) * 0.79).powi(2) + (y - 37.8).powi(2)) / 0.012).exp()
    })];
    let options = Options {
        step_s: Some(6.0),
        coriolis: true,
        ..closed()
    };
    let gauges: [Gauge<'_>; 4] = [
        (
            90,
            54,
            0.2069,
            &[(60, 0.14492), (90, -0.20690), (120, -0.05751)],
        ),
        (
            60,
            90,
            0.2212,
            &[(120, 0.15967), (150, -0.09122), (240, 0.05122)],
        ),
        (
            120,
            80,
            0.1248,
            &[(150, 0.10751), (180, -0.10138), (210, -0.05781)],
        ),
        (
            20,
            30,
            0.2128,
            &[(120, 0.16827), (150, -0.16654), (240, 0.10677)],
        ),
    ];
    let mut run = run(ModelId::Jagurs, &start, &options);
    let most = apart(run.as_mut(), 240, &gauges);
    assert!(most < 3e-3, "{most}");
}

/// easyWave (master of December 2026), with a shelf of 5 m that it deepens to 10 m.
#[test]
fn waves_on_a_shallow_shelf_are_those_of_easy_wave() {
    let step = 1.0 / 60.0;
    let grid = Grid {
        geometry: Geometry::Spherical,
        ..Grid::plane(140.0 + step / 2.0, 38.0 + step / 2.0, step, 120, 60)
    };
    let depth = sea(grid, |x, _| match x {
        ..140.3 => -50.0,
        ..140.6 => 5.0,
        _ => (5.0 + 4000.0 * (x - 140.6)).min(3000.0),
    });
    let start = [level(depth, |x, y| {
        2.0 * (-(((x - 141.3) * 0.785).powi(2) + (y - 38.5).powi(2)) / 0.02).exp()
    })];
    let options = Options {
        step_s: Some(3.0),
        coriolis: true,
        ..closed()
    };
    let gauges: [Gauge<'_>; 4] = [
        (
            70,
            30,
            1.2315,
            &[(75, -0.32524), (300, 0.31695), (600, 0.54465)],
        ),
        (
            40,
            30,
            0.6855,
            &[(150, 0.66766), (300, 0.60884), (450, 0.29479)],
        ),
        (
            33,
            25,
            0.9031,
            &[(300, 0.33270), (450, -0.41752), (525, 0.88733)],
        ),
        (
            30,
            35,
            0.4215,
            &[(375, 0.03224), (450, 0.28484), (600, -0.29328)],
        ),
    ];
    let mut run = run(ModelId::EasyWave, &start, &options);
    let most = apart(run.as_mut(), 600, &gauges);
    assert!(most < 3e-3, "{most}");
}
