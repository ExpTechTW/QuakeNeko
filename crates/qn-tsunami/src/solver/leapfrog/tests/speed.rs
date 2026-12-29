//! How many cells the kernels take on in a second.

use std::time::Instant;

use super::*;

/// An ocean of `n` × `n` cells of 2′ with a rough floor and land in the west,
/// disturbed everywhere so that nothing is skipped.
fn ocean(n: usize) -> Level {
    let grid = Grid::spherical(
        120.0,
        120.0 + n as f64 / 30.0,
        -15.0,
        -15.0 + n as f64 / 30.0,
        30,
    )
    .unwrap();
    let side = n as f64 / 30.0;
    let depth = Field::from_fn(grid, |x, y| {
        let coast = (x - 120.0) / side - 0.15 - 0.05 * (y * 1.7).sin();
        (coast * 30_000.0).clamp(-800.0, 4500.0) + 600.0 * (x * 9.0).sin() * (y * 7.0).cos()
    });
    level(depth, |x, y| 0.1 * (x * 2.0).sin() * (y * 3.0).cos())
}

/// Every kernel on one thread for some seconds, for a profiler.
#[test]
#[ignore = "timing only"]
fn one_thread() {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    pool.install(|| {
        let kernels = [
            ("linear", ModelId::TunamiF1, 1),
            ("linear, improved", ModelId::Comcot, 2),
            ("non-linear", ModelId::TunamiN2, 1),
            ("dispersive", ModelId::Jagurs, 1),
        ];
        for (name, model, grids) in kernels {
            let equations = [equations(model, grids).unwrap()[0]; 2];
            let mut run =
                Leapfrog::<f32>::new(&equations, &[ocean(1200)], &[], &Options::default()).unwrap();
            let start = Instant::now();
            run.advance(100);
            let rate = 1200.0 * 1200.0 * 100.0 / start.elapsed().as_secs_f64() / 1e6;
            println!("{name}: {rate:.0} M/s");
        }
    });
}

#[test]
#[ignore = "timing only"]
fn cells_a_second() {
    for n in [600, 1200, 2700] {
        let level = [ocean(n)];
        for model in [
            ModelId::TunamiF1,
            ModelId::TunamiN2,
            ModelId::Comcot,
            ModelId::Jagurs,
        ] {
            let mut line = format!("{n:5}² {model:?}:");
            for threads in [1, 4, 12, 16] {
                let pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .unwrap();
                pool.install(|| {
                    let mut run = run(model, &level, &Options::default());
                    run.advance(3);
                    let steps = (3_000_000 * threads / (n * n)).clamp(4, 400);
                    let best = (0..5)
                        .map(|_| {
                            let start = Instant::now();
                            run.advance(steps);
                            start.elapsed().as_secs_f64()
                        })
                        .fold(f64::INFINITY, f64::min);
                    let rate = (n * n * steps) as f64 / best / 1e6;
                    line += &format!("  {threads:2} threads {rate:6.0} M/s");
                });
            }
            println!("{line}");
        }
    }
}
