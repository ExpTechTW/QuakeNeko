//! Smooth waves: speed, order of convergence, very low waves over deep water, and a
//! steady flow.

use super::*;

use std::f64::consts::TAU;

/// Mean error of a standing wave of `height` over `depth` after `periods`, relative
/// to its height.
fn standing(model: ModelId, n: usize, periods: f64, (depth, height): (f64, f64)) -> f64 {
    const LENGTH: f64 = 400_000.0;
    let step = LENGTH / n as f64;
    let grid = Grid::plane(step / 2.0, 0.0, step, n, 1);
    let k = TAU / LENGTH;
    let shape = |x: f64| height * (k * x).cos();
    let mut s = open(model, &grid, |_, _| depth, |x, _| shape(x), &basin());
    let omega = k * (crate::grid::GRAVITY * depth).sqrt();
    until(&mut *s, periods * TAU / omega);
    let now = (omega * s.time_s()).cos();
    (0..n)
        .map(|i| (f64::from(s.eta(0, i, 0)) - now * shape(grid.x(i))).abs())
        .sum::<f64>()
        / (n as f64 * height)
}

/// Tsunami-HySEA has the first order at the two interfaces next to a wall, as the
/// published program does.
#[test]
fn a_standing_wave_converges_with_the_second_order() {
    for model in MODELS {
        let e = [20, 40, 80].map(|n| standing(model, n, 1.0, (4000.0, 0.01)));
        println!("{model:?}: errors {e:.5?}");
        let (coarse, fine, order) = match model {
            ModelId::HySea => (0.12, 0.013, 1.5),
            _ => (0.05, 0.003, 1.7),
        };
        assert!(e[0] < coarse && e[2] < fine, "{model:?} {e:?}");
        assert!(e[2] < e[0] / 4f64.powf(order), "{model:?} {e:?}");
    }
}

/// 32 bits hold about 1 mm of 9 km; the solvers keep the change of the depth only.
#[test]
fn a_wave_of_a_millimetre_crosses_nine_kilometres_of_water() {
    for model in MODELS {
        let low = standing(model, 80, 3.0, (9000.0, 1e-3));
        let high = standing(model, 80, 3.0, (9000.0, 0.1));
        println!("{model:?}: 1 mm {low:.6}, 10 cm {high:.6}");
        let most = if model == ModelId::HySea { 0.04 } else { 0.01 };
        assert!(low < most, "{model:?}: {low}");
        assert!((low - high).abs() < 1e-3, "{model:?}: {low} {high}");
    }
}

/// Flow over a bank from the west to the east, slower than the waves: the same
/// discharge and the same head everywhere. The state starts there and has to stay.
fn steady<S: Scheme>(model: ModelId) {
    const G: f64 = crate::grid::GRAVITY;
    let (n, flow, deep) = (200, 20.0f64, 10.0f64);
    let grid = Grid::plane(50.0, 0.0, 100.0, n, 1);
    let bank = |x: f64| deep - 2.0 * (-((x - 10e3) / 1500.0).powi(2)).exp();
    let head = deep + (flow / deep).powi(2) / (2.0 * G);
    let surface = |x: f64| {
        let z = bank(x);
        let mut h = z;
        for _ in 0..50 {
            h = z + (head - deep) - (flow / h).powi(2) / (2.0 * G);
        }
        h - z
    };
    let options = Options {
        edge: Edge::Radiation,
        ..basin()
    };
    let depth = Field::from_fn(grid.clone(), |x, _| bank(x));
    let initial = Field::from_fn(grid.clone(), |x, _| surface(x));
    let mut s = Split::<S>::new(vec![level(depth, initial)], Vec::new(), &options).unwrap();
    let sheet = &mut s.sheets[0];
    for i in 0..n {
        let x = grid.x(i);
        let h = bank(x) + surface(x);
        let at = EDGE * sheet.stride + EDGE + i;
        sheet.state[1][at] = if S::VELOCITY { flow / h } else { flow } as f32;
    }
    sheet.active[EDGE] = (EDGE, EDGE + n);
    until(&mut s, 7200.0);
    let dip = -surface(10e3);
    let off = (0..n)
        .map(|i| (f64::from(s.eta(0, i, 0)) - surface(grid.x(i))).abs())
        .fold(0.0, f64::max);
    println!("{model:?}: the surface dips {dip:.4} m, largest error {off:.5} m");
    assert!(dip > 0.1 && off < 0.05 * dip, "{model:?}: {off} of {dip}");
}

#[test]
fn a_steady_flow_over_a_bank_stays() {
    steady::<Most>(ModelId::Most);
    steady::<GeoClaw>(ModelId::GeoClaw);
    steady::<HySea>(ModelId::HySea);
}

/// A wave climbs from 4000 m to a shelf of 60 m within four cells of 2′. The heights
/// are those of cells nine times finer, in which NOAA's MOST v2.5, this model and
/// GeoClaw agree within 1.5 %. One-sided differences on the whole slope would leave
/// 0.63 of them at the edge of the shelf.
#[test]
fn a_wave_keeps_its_height_on_a_continental_slope() {
    let grid = Grid::spherical(140.0, 144.0, 35.0, 38.0, 30).unwrap();
    let depth = |x: f64, _: f64| match ((x - 140.0) * 30.0) as usize {
        ..50 => 4000.0,
        50 => 1500.0,
        51 => 500.0,
        52 => 170.0,
        _ => 60.0,
    };
    let hump =
        |x: f64, y: f64| 2.0 * (-((x - 141.1) / 0.4).powi(2) - ((y - 36.6) / 0.6).powi(2)).exp();
    let options = Options {
        manning: 0.0,
        coriolis: false,
        courant: 0.68,
        ..Options::default()
    };
    let mut s = open(ModelId::Most, &grid, depth, hump, &options);
    until(&mut *s, 1800.0);
    let e = s.extremes(0);
    for (i, j, fine) in [(51, 48, 1.362), (53, 48, 1.601), (53, 58, 1.324)] {
        let height = f64::from(e.max_eta[j * grid.nx + i]) / fine;
        println!("{i} {j}: {height:.3} of the height in fine cells");
        assert!((0.85..1.15).contains(&height), "{i} {j}: {height}");
    }
}
