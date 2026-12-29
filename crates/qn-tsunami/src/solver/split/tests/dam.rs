//! Dams that break at once, on a wet and on a dry bed (Stoker 1957, Ritter 1892).

use super::*;

const G: f64 = crate::grid::GRAVITY;

/// Depth and velocity at `s` = x/t for depths `a` on the left and `b` on the right.
fn exact(a: f64, b: f64, s: f64) -> (f64, f64) {
    let ca = (G * a).sqrt();
    let fan = |s: f64| ((2.0 * ca - s).powi(2) / (9.0 * G), 2.0 / 3.0 * (ca + s));
    if s <= -ca {
        return (a, 0.0);
    }
    if b == 0.0 {
        return if s < 2.0 * ca { fan(s) } else { (0.0, 0.0) };
    }
    // Depth of the plateau: the same velocity behind the wave and the bore.
    let slip =
        |m: f64| 2.0 * (ca - (G * m).sqrt()) - (m - b) * (0.5 * G * (m + b) / (m * b)).sqrt();
    let (mut low, mut high) = (b, a);
    for _ in 0..80 {
        let m = 0.5 * (low + high);
        if slip(m) > 0.0 { low = m } else { high = m }
    }
    let m = 0.5 * (low + high);
    let u = 2.0 * (ca - (G * m).sqrt());
    let bore = m * u / (m - b);
    if s < u - (G * m).sqrt() {
        fan(s)
    } else if s < bore {
        (m, u)
    } else {
        (b, 0.0)
    }
}

/// Mean error of the depth relative to `a`, and the place where the water ends or
/// the bore stands, against the exact one, in cells.
fn error(model: ModelId, b: f64, n: usize, courant: f64) -> (f64, f64, f64) {
    const LENGTH: f64 = 1000.0;
    let a = 10.0;
    let step = LENGTH / n as f64;
    let grid = Grid::plane(step / 2.0 - LENGTH / 2.0, 0.0, step, n, 1);
    let options = Options { courant, ..basin() };
    // The bed lies 5 m below the level that counts as still.
    let mut s = open(
        model,
        &grid,
        |_, _| 5.0,
        |x, _| if x < 0.0 { a - 5.0 } else { b - 5.0 },
        &options,
    );
    let volume = s.volume_m3();
    until(&mut *s, 18.0);
    let t = s.time_s();
    let depth = |i: usize| {
        let eta = f64::from(s.eta(0, i, 0));
        if eta.is_nan() { 0.0 } else { eta + 5.0 }
    };
    let mean = (0..n)
        .map(|i| (depth(i) - exact(a, b, grid.x(i) / t).0).abs())
        .sum::<f64>()
        / (n as f64 * a);
    let front = |h: &dyn Fn(usize) -> f64| {
        let middle = if b == 0.0 {
            0.01
        } else {
            0.5 * (h(n * 6 / 10) + b)
        };
        (0..n).rev().find(|&i| h(i) > middle).unwrap() as f64
    };
    let place = front(&depth) - front(&|i| exact(a, b, grid.x(i) / t).0);
    let water = 5.0 * LENGTH * step + volume;
    (mean, place, (s.volume_m3() - volume) / water)
}

#[test]
fn the_conservative_schemes_converge_to_the_exact_dam_break() {
    for model in [ModelId::GeoClaw, ModelId::HySea] {
        for b in [1.0, 5.0, 0.0] {
            let results = [200, 400].map(|n| error(model, b, n, 0.8));
            println!("{model:?} b {b}: error, front, volume {results:.5?}");
            let [(coarse, ..), (fine, front, _)] = results;
            // Without friction the published Tsunami-HySEA gets rough where water runs
            // faster than its waves, and finer cells do not help.
            let (most, less) = match model {
                ModelId::HySea if b == 0.0 => (0.0045, 1.0),
                ModelId::HySea => (0.0025, 0.6),
                _ => (0.002, 0.6),
            };
            assert!(fine < most && fine < less * coarse, "{model:?} {b}: {fine}");
            // The bore stands where it should. The thin tip on a dry bed lags.
            let lag = if b == 0.0 { 0.06 * 400.0 } else { 1.0 };
            assert!((-lag..=1.0).contains(&front), "{model:?} {b}: {front}");
            for (.., volume) in results {
                assert!(volume.abs() < 1e-7, "{model:?} {b}: {volume}");
            }
        }
    }
}

/// Without conservation the bore has the wrong speed, more so the higher it is,
/// and finer cells do not mend it. This pins how far off that is.
#[test]
fn the_characteristic_scheme_is_near_the_exact_dam_break() {
    for (b, most, slow) in [(1.0, 0.02, 0.04), (5.0, 0.005, 0.02), (0.0, 0.02, 0.16)] {
        let (mean, front, volume) = error(ModelId::Most, b, 400, 0.8);
        println!("Most b {b}: error {mean:.4}, front {front:+.0} cells, volume {volume:+.1e}");
        assert!(mean < most, "{b}: {mean}");
        assert!((-slow * 400.0..=1.0).contains(&front), "{b}: {front}");
        assert!(volume.abs() < 0.015, "{b}: {volume}");
    }
}
