//! How fast the solvers are. Run with
//! `cargo test --release -p qn-tsunami split::tests::speed -- --ignored --nocapture`.
//! `QN_SCHEME` and `QN_THREADS` choose one case.

use std::time::Instant;

use super::*;

#[test]
#[ignore = "a measurement, not a check"]
fn cells_per_second() {
    let chosen = |name: &str| std::env::var(name).unwrap_or_default();
    let threads: Vec<usize> = match chosen("QN_THREADS").parse() {
        Ok(n) => vec![n],
        Err(_) => vec![1, 4, 0],
    };
    let wide: usize = chosen("QN_NX").parse().unwrap_or(3000);
    let grid = Grid {
        nx: wide,
        ny: 6_300_000 / wide,
        ..Grid::plane(0.0, 0.0, 3000.0, 1, 1)
    };
    let scheme = chosen("QN_SCHEME");
    for model in MODELS
        .into_iter()
        .filter(|m| format!("{m:?}").contains(&scheme))
    {
        for &threads in &threads {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            pool.install(|| {
                let deep = |x: f64, y: f64| 4000.0 + 1000.0 * (x * 3e-6).sin() * (y * 4e-6).cos();
                let hill = |x: f64, y: f64| 0.5 * (x * 8e-6).sin() * (y * 9e-6).cos();
                let mut s = open(model, &grid, deep, hill, &Options::default());
                s.advance(2);
                let mut best = f64::MAX;
                let steps = if threads == 1 { 2 } else { 6 };
                for _ in 0..8 {
                    let start = Instant::now();
                    s.advance(steps);
                    best = best.min(start.elapsed().as_secs_f64());
                }
                println!(
                    "{model:?} {threads} threads: {:.0} million cells/s, active {:.2}",
                    (steps * grid.len()) as f64 / best / 1e6,
                    s.active()
                );
            });
        }
    }
}
