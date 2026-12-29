//! What comes back from the edges of the outer grid.

use super::*;

/// Highest surface left in a channel after a hump has left it on both sides,
/// relative to the two waves it falls into.
fn left_behind(model: ModelId, edge: Edge) -> f64 {
    let grid = Grid::plane(0.0, 0.0, 2000.0, 300, 1);
    let middle = grid.x(150);
    let hump = |x: f64| 0.2 * (-((x - middle) / 30e3).powi(2)).exp();
    let options = Options { edge, ..basin() };
    let mut s = open(model, &grid, |_, _| 4000.0, |x, _| hump(x), &options);
    // Time for one and a half channels: what comes back is on its way inwards.
    until(
        &mut *s,
        1.5 * 600e3 / (crate::grid::GRAVITY * 4000.0).sqrt(),
    );
    let left = s.surface(0).data.iter().fold(0.0f32, |a, v| a.max(v.abs()));
    f64::from(left) / 0.1
}

#[test]
fn a_wave_leaves_through_an_open_edge() {
    for model in MODELS {
        let part = [Edge::Radiation, Edge::Sponge, Edge::Wall].map(|e| left_behind(model, e));
        println!("{model:?}: radiation, sponge, wall {part:.4?}");
        assert!(part[0] < 0.01, "{model:?}: {}", part[0]);
        assert!(part[1] < 0.03, "{model:?}: {}", part[1]);
        assert!((0.95..2.05).contains(&part[2]), "{model:?}: {}", part[2]);
    }
}

/// The same for a round wave, which meets the edges at every angle: the largest
/// difference to a sea without edges farther than a sponge from them, relative to the
/// wave at the edge.
fn sent_back(model: ModelId, edge: Edge) -> f64 {
    let hump = |x: f64, y: f64| (-((x / 60e3).powi(2) + (y / 60e3).powi(2))).exp();
    let options = Options { edge, ..basin() };
    let run = |n: usize| {
        let first = -10e3 * (n as f64 - 1.0) / 2.0;
        let grid = Grid::plane(first, first, 10e3, n, n);
        let mut s = open(model, &grid, |_, _| 4000.0, hump, &options);
        until(&mut *s, 4500.0);
        s
    };
    let (small, large) = (run(100), run(240));
    let highest = &large.extremes(0).max_eta;
    let wave = f64::from(highest[120 * 240 + 70]);
    let off = (0..40 * 40)
        .map(|k| {
            let (i, j) = (30 + k % 40, 30 + k / 40);
            (small.eta(0, i, j) - large.eta(0, i + 70, j + 70)).abs()
        })
        .fold(0.0f32, f32::max);
    f64::from(off) / wave
}

#[test]
fn little_of_a_round_wave_comes_back() {
    for model in MODELS {
        let part = [Edge::Radiation, Edge::Sponge].map(|e| sent_back(model, e));
        println!("{model:?}: radiation, sponge {part:.4?}");
        assert!(part[0] < 0.09, "{model:?}: {}", part[0]);
        assert!(part[1] < 0.08, "{model:?}: {}", part[1]);
    }
}
