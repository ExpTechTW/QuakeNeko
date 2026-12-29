//! Forces on an even current, which only the inside of a grid can be given.

use super::super::physics::felt_depth;
use super::*;
use crate::grid::EARTH_RADIUS_M;

const LINEAR: Physics = Physics::Linear;
const NONLINEAR: Physics = Physics::Nonlinear {
    dispersive: false,
    land_m: f64::INFINITY,
};

/// A square of even depth. What happens in its middle knows nothing of the
/// walls until a wave has come from there.
fn square(
    physics: Physics,
    cells: usize,
    step: f64,
    depth: f64,
    options: &Options,
    dt: f64,
) -> Sheet<f64> {
    let grid = Grid::plane(0.0, 0.0, step, cells, cells);
    basin(physics, grid, depth, options, dt)
}

fn basin(physics: Physics, grid: Grid, depth: f64, options: &Options, dt: f64) -> Sheet<f64> {
    let level = Level {
        depth: Field::new(grid.clone(), depth as f32),
        initial: Field::new(grid.clone(), 0.0),
        parent: None,
        earliest_s: Vec::new(),
    };
    let felt = felt_depth(&level, physics, options, &[]);
    let mut sheet = Sheet::new(&level, felt, physics, options, dt, 0.0, &[]);
    sheet.window = sheet.layout.all();
    sheet
}

fn turn(sheet: &mut Sheet<f64>, f: f64) {
    let turn = f * sheet.step_s;
    for w in &mut sheet.rows {
        (w.fn_, w.fs, w.ff) = (turn, turn, turn);
        w.keep = 1.0 / (1.0 + turn * turn).sqrt();
    }
}

fn go(sheet: &mut Sheet<f64>, steps: usize) {
    for k in 0..steps {
        let time = k as f64 * sheet.step_s;
        step(std::slice::from_mut(sheet), 0, time);
    }
}

const OPTIONS: Options = Options {
    step_s: None,
    courant: 0.7,
    manning: 0.0,
    coriolis: false,
    min_depth_m: 1.0,
    edge: Edge::Wall,
    arrival_m: 0.01,
};

#[test]
fn a_current_turns_to_the_right_once_in_an_inertial_period() {
    for physics in [LINEAR, NONLINEAR] {
        let (f, dt) = (0.01, 5.0);
        let mut sheet = square(physics, 120, 500.0, 100.0, &OPTIONS, dt);
        turn(&mut sheet, f);
        sheet.now.m.fill(10.0);
        let middle = sheet.layout.at(62, 62);
        for quarter in 1..=4 {
            go(&mut sheet, 31);
            // The two fluxes are taken at the same moment.
            let angle = f * dt * 31.0 * f64::from(quarter);
            let (m, n) = (sheet.now.m[middle] / 10.0, sheet.now.n[middle] / 10.0);
            println!("{physics:?}: {angle:.2} rad: {m:.3} {n:.3}");
            assert!((m - angle.cos()).abs() < 0.03 && (n + angle.sin()).abs() < 0.03);
        }
    }
}

#[test]
fn a_slope_of_the_surface_holds_a_current_across_it() {
    for physics in [LINEAR, NONLINEAR] {
        let (f, dt, h) = (0.01, 1.0, 100.0);
        let mut sheet = square(physics, 120, 500.0, h, &OPTIONS, dt);
        turn(&mut sheet, f);
        let slope = 1e-6;
        let speed = -GRAVITY * slope / f;
        let layout = sheet.layout;
        for j in 0..layout.ny + 2 * GHOST {
            let eta = slope * (j as f64 - 62.0) * 500.0;
            for i in 0..layout.stride {
                let k = layout.at(i, j);
                sheet.now.eta[k] = eta;
                sheet.now.m[k] = speed * (h + eta);
            }
        }
        go(&mut sheet, 600);
        let k = layout.at(62, 62);
        let (m, n) = (sheet.now.m[k] / (speed * h), sheet.now.n[k] / (speed * h));
        assert!(
            (m - 1.0).abs() < 2e-3 && n.abs() < 2e-3,
            "{physics:?}: {m} {n}"
        );
    }
}

#[test]
fn friction_slows_a_current_as_manning_says() {
    let (depth, speed, dt, n) = (5.0_f64, 2.0, 0.5, 0.05);
    let options = Options {
        manning: n,
        ..OPTIONS
    };
    let mut sheet = square(NONLINEAR, 80, 50.0, depth, &options, dt);
    sheet.now.m.fill(0.6 * speed * depth);
    sheet.now.n.fill(-0.8 * speed * depth);
    go(&mut sheet, 200);
    // du/dt = −g·n²·u²/D^(4/3)
    let rate = GRAVITY * n * n / depth.powf(4.0 / 3.0);
    let expected = speed / (1.0 + speed * rate * 100.0);
    let k = sheet.layout.at(42, 42);
    let (u, v) = (sheet.now.m[k] / depth, sheet.now.n[k] / depth);
    println!("{:.4} m/s, expected {expected:.4}", u.hypot(v));
    assert!((u.hypot(v) / expected - 1.0).abs() < 2e-3);
    assert!((u / v + 0.75).abs() < 1e-9);
}

#[test]
fn a_current_carries_the_flux_to_the_north_over_the_width_at_its_own_face() {
    // Large cells far in the north, where the northern face of a cell is 3 % narrower
    // than its middle.
    let (lat, step, depth, dt, speed) = (60.0, 2.0, 1000.0, 60.0, 5.0);
    let grid = Grid {
        geometry: Geometry::Spherical,
        ..Grid::plane(0.0, lat - 10.0 * step, step, 20, 20)
    };
    let slope = 1e-3;
    let change = |speed: f64| {
        let mut sheet = basin(NONLINEAR, grid.clone(), depth, &OPTIONS, dt);
        let layout = sheet.layout;
        sheet.now.m.fill(speed * depth);
        for (k, n) in sheet.now.n.iter_mut().enumerate() {
            *n = slope * (k % layout.stride) as f64;
        }
        let k = layout.at(10 + GHOST, 10 + GHOST);
        let before = sheet.now.n[k];
        go(&mut sheet, 1);
        sheet.now.n[k] - before
    };
    // What does not turn round with the current is no advection by it.
    let carried = 0.5 * (change(speed) - change(-speed));
    let width = |lat: f64| EARTH_RADIUS_M * lat.to_radians().cos() * step.to_radians();
    let expected = -dt * speed * slope / width(lat + 0.5 * step);
    println!("{carried:e}, expected {expected:e}");
    assert!((carried / expected - 1.0).abs() < 1e-4);
}
