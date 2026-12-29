//! Water at rest.

use super::*;

/// Islands, a trench beside them and shallow banks. The first and the last three
/// columns are a moat between high walls.
fn rough(grid: &Grid, x: f64, y: f64) -> f64 {
    let i = ((x - grid.x0) / grid.step).round() as usize;
    match i.min(grid.nx - 1 - i) {
        1 => return 500.0,
        0 | 2 => return -4000.0,
        _ => {}
    }
    let wave = (x * 0.9).sin() * (y * 0.7).cos() + 0.4 * (x * 2.3 + y).sin();
    if wave < -0.6 {
        3000.0 * (wave + 0.6)
    } else {
        9000.0 * (wave + 0.6) / 2.0
    }
}

/// The water in the moats moves, which keeps the solver at work on all that lies
/// between them; still water alone would be skipped.
#[test]
fn a_lake_at_rest_with_islands_stays_exactly_still() {
    let grid = Grid::spherical(140.0, 150.0, 30.0, 38.0, 10).unwrap();
    let moat = |i: usize| i.min(grid.nx - 1 - i) == 1;
    for model in MODELS {
        for edge in [Edge::Radiation, Edge::Sponge, Edge::Wall] {
            let options = Options {
                edge,
                ..Options::default()
            };
            let waves = |x: f64, y: f64| {
                let i = ((x - grid.x0) / grid.step).round() as usize;
                if moat(i) { (y * 3.0).sin() } else { 0.0 }
            };
            let mut s = open(model, &grid, |x, y| rough(&grid, x, y), waves, &options);
            for _ in 0..50 {
                s.advance(1);
                assert!(s.active() > 0.99, "{model:?}: {}", s.active());
            }
            let (eta, e) = (s.surface(0), s.extremes(0));
            let mut islands = 0;
            for k in (0..grid.len()).filter(|k| (3..grid.nx - 3).contains(&(k % grid.nx))) {
                let v = eta.data[k];
                islands += usize::from(v.is_nan());
                assert!(
                    v.is_nan() || v == 0.0,
                    "{model:?} {edge:?}: {v} in cell {k}"
                );
                assert_eq!(e.max_speed[k], 0.0);
            }
            assert!(islands > 500);
        }
    }
}
