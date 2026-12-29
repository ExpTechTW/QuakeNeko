//! When the wave comes: the first change of the surface, not what the earthquake
//! left there.

use super::*;
use crate::solver::Motion;

const WIDE: f64 = 0.05;

/// A basin of 4000 m whose surface is 5 cm high everywhere, with a small hump at
/// its western end.
fn lifted(x: f64) -> f64 {
    WIDE + 0.2 * (-((x - 100e3) / 30e3).powi(2)).exp()
}

/// Checks the arrivals along the basin for a source that is over at `ready`.
fn check(model: ModelId, s: &mut dyn Solver, ready: f64) {
    until(s, 3000.0);
    let grid = s.grid(0).clone();
    let speed = (crate::grid::GRAVITY * 4000.0).sqrt();
    let arrival = &s.extremes(0).arrival_s;
    assert!(arrival.iter().all(|t| t.is_nan() || *t > 0.0), "{model:?}");
    // The hump goes down at once, where the ground is only lifted nothing happens
    // until the wave is there. Its front is 1 cm high some way before the crest.
    let at = |x: f64| f64::from(arrival[grid.cell(x, 0.0).unwrap().0]);
    assert!(at(100e3) < ready + 200.0, "{model:?} {}", at(100e3));
    for x in [300e3, 400e3, 500e3] {
        let crest = ready + (x - 100e3) / speed;
        let early = crest - at(x);
        assert!(
            (0.0..60e3 / speed).contains(&early),
            "{model:?} {x}: {early}"
        );
    }
    assert!(at(790e3).is_nan(), "{model:?} {}", at(790e3));
}

#[test]
fn a_wide_offset_is_not_an_arrival() {
    let grid = Grid::plane(2500.0, 0.0, 5000.0, 160, 1);
    for model in MODELS {
        let mut s = open(model, &grid, |_, _| 4000.0, |x, _| lifted(x), &basin());
        check(model, &mut *s, 0.0);
    }
}

#[test]
fn what_a_later_motion_lifts_is_not_an_arrival() {
    let grid = Grid::plane(2500.0, 0.0, 5000.0, 160, 1);
    for model in MODELS {
        let still = level(
            Field::new(grid.clone(), 4000.0),
            Field::new(grid.clone(), 0.0),
        );
        let motion = Motion {
            start_s: 100.0,
            rise_s: 40.0,
            uplift: vec![Field::from_fn(grid.clone(), |x, _| lifted(x))],
        };
        let mut s = start(model, vec![still], vec![motion], &basin()).unwrap();
        check(model, &mut *s, 120.0);
        let volume: f64 = (0..grid.nx)
            .map(|i| lifted(grid.x(i)) * 5000.0 * 5000.0)
            .sum();
        assert!((s.volume_m3() / volume - 1.0).abs() < 1e-4, "{model:?}");
    }
}
