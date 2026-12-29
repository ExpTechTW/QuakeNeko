//! Numbers of the original programs on small seas made from formulas: the same depths,
//! the same wave and the same steps.
//!
//! Tsunami-HySEA is version 1.3.0: its kernels in double precision on a processor, with
//! walls around, without its strip that calms the edges, and with the parameters of its
//! example. GeoClaw is commit 9e9f6c49 of 2026-12-21, on one grid without refinement,
//! with the second order and the monotonized-central limiter. MOST is version 2.5 of
//! NOAA.

use super::*;
use crate::grid::EARTH_RADIUS_M;

/// A place, and the surface there at each of the times, m.
type Gauge<const N: usize> = ((usize, usize), [f64; N]);

/// The largest difference to the program at the gauges, m. `depth` and `surface` are
/// given by the number of the cell; one of `per_degree` cells is a degree of latitude
/// wide.
fn off<const N: usize>(
    model: ModelId,
    (nx, ny, per_degree): (usize, usize, u32),
    depth: impl Fn(f64, f64) -> f64,
    surface: impl Fn(f64, f64) -> f64,
    (step_s, manning): (f64, f64),
    times: [f64; N],
    gauges: &[Gauge<N>],
) -> f64 {
    let grid = Grid::plane(0.0, 0.0, 1.0, nx, ny);
    let depth = Field::from_fn(grid.clone(), depth);
    let mut initial = Field::from_fn(grid, surface);
    for (w, z) in initial.data.iter_mut().zip(&depth.data) {
        *w = if *z > 0.0 { *w } else { 0.0 };
    }
    let step = EARTH_RADIUS_M * (1.0 / f64::from(per_degree)).to_radians();
    let grid = Grid::plane(0.0, 0.0, step, nx, ny);
    let place = |field: Field| Field {
        grid: grid.clone(),
        ..field
    };
    let options = Options {
        step_s: Some(step_s),
        manning,
        ..basin()
    };
    let levels = vec![level(place(depth), place(initial))];
    let mut s = start(model, levels, Vec::new(), &options).unwrap();
    let mut most = 0.0f64;
    for (k, time) in times.into_iter().enumerate() {
        until(&mut *s, time);
        for ((i, j), theirs) in gauges {
            let ours = f64::from(s.eta(0, *i, *j));
            println!(
                "{time} s, cell {i}, {j}: {ours:.5}, the program {:.5}",
                theirs[k]
            );
            most = most.max((ours - theirs[k]).abs());
        }
    }
    most
}

/// A hump of eight cells in deep water, and a step of the bed: a scheme that damps
/// more or less than the published one shows here first.
#[test]
fn a_short_wave_is_damped_as_much_as_in_the_published_program() {
    let most = off(
        ModelId::HySea,
        (300, 1, 60),
        |i, _| if i < 180.0 { 5000.0 } else { 1200.0 },
        |i, _| (-((i - 100.0) / 4.0).powi(2)).exp(),
        (3.0, 0.0),
        [255.0, 630.0, 690.0, 1035.0, 1095.0],
        &[
            ((130, 0), [0.46869, 0.0, 0.0, 0.03056, 0.13089]),
            ((175, 0), [0.0, 0.42695, 0.11980, -0.00007, -0.00003]),
            ((200, 0), [0.0, 0.0, 0.0, 0.49641, -0.06382]),
        ],
    );
    assert!(most < 1e-4, "{most}");
}

/// A wave of 2 m that floods a beach of 1 in 62 with friction.
#[test]
fn a_wave_runs_up_a_beach_as_in_the_published_program() {
    let most = off(
        ModelId::HySea,
        (360, 1, 1200),
        |i, _| (60.0 - (i - 250.0).max(0.0) * 1.5).max(-8.0),
        |i, _| 2.0 * (-((i - 86.0) / 20.0).powi(2)).exp(),
        (1.0, 0.025),
        [900.0, 1200.0, 1500.0],
        &[
            ((150, 0), [0.93823, 0.16339, 0.60400]),
            ((278, 0), [0.39566, -0.49203, 0.73510]),
            ((288, 0), [1.94446, -0.42702, 2.15006]),
            ((292, 0), [3.35012, 3.00442, 3.00359]),
        ],
    );
    assert!(most < 1e-4, "{most}");
}

/// Both directions at once, between islands. Films of water are not treated quite as
/// in the program, which costs some millimetres.
#[test]
fn a_wave_between_islands_is_that_of_the_published_program() {
    let most = off(
        ModelId::HySea,
        (90, 70, 120),
        |i, j| 30.0 * ((i / 7.0).sin() * (j / 6.0).cos() + 0.35) + 15.0 * (i / 2.3 + j / 3.1).sin(),
        |i, j| 12.0 * (-((i - 45.0).powi(2) + (j - 35.0).powi(2)) / 144.0).exp(),
        (10.0, 0.025),
        [600.0, 1200.0, 1800.0],
        &[
            ((45, 35), [3.46680, 0.42465, 2.25070]),
            ((20, 20), [0.10854, 0.87689, 1.66628]),
            ((58, 40), [3.92195, 4.41674, 1.76497]),
            ((75, 15), [0.03398, 0.18707, 1.58719]),
        ],
    );
    assert!(most < 5e-3, "{most}");
}

/// Over a level bed the two are alike. Over steps of the bed they are not, on purpose:
/// see the head of the file of the scheme.
#[test]
fn a_wave_over_a_level_bed_is_that_of_the_published_geoclaw() {
    let most = off(
        ModelId::GeoClaw,
        (300, 1, 1200),
        |_, _| 60.0,
        |i, _| 2.0 * (-((i - 100.0) / 8.0).powi(2)).exp(),
        (2.0, 0.0),
        [110.0, 370.0, 600.0],
        &[
            ((130, 0), [0.96860, 0.0, 0.0]),
            ((200, 0), [0.0, 0.94375, 0.0]),
            ((260, 0), [0.0, 0.0, 0.92972]),
        ],
    );
    assert!(most < 2e-4, "{most}");
}

/// NOAA's MOST v2.5 on hills under 1000 to 5500 m of water, without friction and
/// without the Coriolis force, which it does not have. It was run with our radius of
/// the Earth: the 111 320 m that it takes for a degree are 0.1 % more. After 700 s
/// the wave is at the open edges, where ours differs.
#[test]
fn most_gives_the_waves_of_the_program_of_noaa() {
    let grid = Grid::spherical(140.0, 144.0, 35.0, 38.0, 30).unwrap();
    let place = |x: f64, y: f64| (x - 142.0, y - 36.5);
    let depth = |x: f64, y: f64| {
        let (x, y) = place(x, y);
        3000.0 + 1500.0 * (3.0 * x).sin() * (4.0 * y).cos() + 500.0 * x
    };
    let hump = |x: f64, y: f64| {
        let (x, y) = place(x, y);
        2.0 * (-((x + 0.3) / 0.25).powi(2) - ((y - 0.1) / 0.4).powi(2)).exp()
    };
    let options = Options {
        manning: 0.0,
        coriolis: false,
        step_s: Some(10.0),
        ..Options::default()
    };
    // Column, row, the highest wave, and the surface every 100 s from 100 s on.
    let gauges = [
        (
            51,
            48,
            1.9877,
            [1.20651, -0.07776, -0.60809, -0.57631, -0.37488, -0.18898],
        ),
        (
            90,
            45,
            0.3967,
            [0.00000, 0.00001, 0.00228, 0.05569, 0.27289, 0.39672],
        ),
        (
            55,
            75,
            0.1893,
            [0.01948, 0.06386, 0.13643, 0.18928, 0.18261, 0.12575],
        ),
        (
            60,
            15,
            0.1680,
            [0.00151, 0.00998, 0.03869, 0.09139, 0.14438, 0.16798],
        ),
    ];
    let mut s = open(ModelId::Most, &grid, depth, hump, &options);
    let mut most = 0.0f64;
    for at in 0..6 {
        until(&mut *s, 100.0 * (at + 1) as f64);
        for (i, j, highest, values) in gauges {
            let off = (f64::from(s.eta(0, i, j)) - values[at]) / highest;
            println!("{} s ({i}, {j}): {:.2} %", s.time_s(), 100.0 * off);
            most = most.max(off.abs());
        }
    }
    assert!(most < 0.01, "{most}");
}
