//! The outer edge.

use super::{closed, flat, level, run, until};
use crate::ModelId;
use crate::solver::{Edge, Options};

/// Share of the height of a wave that the edges of a square send back, measured by
/// its energy: from the difference to a run on a much larger square. The wave is a
/// ridge between two troughs, `long` times as long as wide, and its way is turned
/// from the x axis. (A ridge alone also leaves a slow swell of about a hundredth of
/// its height behind, longer than the square, which no edge of this kind lets out.)
fn sent_back(model: ModelId, edge: Edge, long: f64, degrees: f64) -> f64 {
    let (n, around, step) = (160, 110, 2000.0);
    let (sin, cos) = degrees.to_radians().sin_cos();
    let ridge = |shift: f64| {
        move |x: f64, y: f64| {
            let (x, y) = (x - shift - 140e3, y - shift - 150e3);
            let (ahead, beside) = (x * cos + y * sin, (y * cos - x * sin) / long);
            let (ahead, beside) = ((ahead / 12e3).powi(2), (beside / 12e3).powi(2));
            (1.0 - ahead) * (-(ahead + beside) / 2.0).exp()
        }
    };
    let options = Options { edge, ..closed() };
    let square = |n: usize, shift: f64| [level(flat(n, n, step, 4000.0), ridge(shift))];
    let mut small = run(model, &square(n, 0.0), &options);
    let mut large = run(
        model,
        &square(n + 2 * around, around as f64 * step),
        &options,
    );
    let squares = |v: &[f32]| v.iter().map(|v| f64::from(v * v)).sum::<f64>();
    let all = squares(&small.surface(0).data);
    // The strip of a sponge damps by intent.
    let strip = if edge == Edge::Sponge { 20 } else { 0 };
    let mut most = 0.0_f64;
    // Until the edge of the large square would answer.
    while small.time_s() < 2100.0 {
        let next = small.time_s() + 75.0;
        until(small.as_mut(), next);
        until(large.as_mut(), next);
        let (a, b) = (small.surface(0), large.surface(0));
        let off: Vec<f32> = (strip..n - strip)
            .flat_map(|j| (strip..n - strip).map(move |i| (i, j)))
            .map(|(i, j)| a.at(i, j) - b.at(i + around, j + around))
            .collect();
        // At the start all energy is in the surface, later half of it.
        most = most.max((2.0 * squares(&off) / all).sqrt());
    }
    most
}

#[test]
fn little_of_a_wave_comes_back_from_the_edge() {
    for (model, long, degrees, most) in [
        (ModelId::TunamiF1, 1.0, 0.0, [0.025, 0.03]),
        (ModelId::TunamiF1, 4.0, 0.0, [0.02, 0.02]),
        (ModelId::TunamiF1, 4.0, 30.0, [0.05, 0.06]),
        (ModelId::TunamiF1, 4.0, 45.0, [0.06, 0.08]),
        (ModelId::TunamiN2, 4.0, 30.0, [0.05, 0.06]),
    ] {
        for (edge, most) in [Edge::Radiation, Edge::Sponge].into_iter().zip(most) {
            let back = sent_back(model, edge, long, degrees);
            println!(
                "{model:?}, {edge:?}, 1:{long}, {degrees}°: {:.1} % comes back",
                back * 100.0
            );
            assert!(back < most);
        }
    }
}
