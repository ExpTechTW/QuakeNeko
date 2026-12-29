//! Moving shorelines: Thacker's basin (1981) and run-up on a beach (Synolakis
//! 1987).

use super::*;

const G: f64 = crate::grid::GRAVITY;

/// The curved surface that swells and shrinks in a round basin of depth `H0` and
/// radius `A`.
struct Bowl;

impl Bowl {
    const H0: f64 = 50.0;
    const A: f64 = 60_000.0;
    /// Height of the start at the centre over the depth.
    const RISE: f64 = 0.1;

    fn depth(x: f64, y: f64) -> f64 {
        Self::H0 * (1.0 - (x * x + y * y) / Self::A.powi(2))
    }

    fn period() -> f64 {
        std::f64::consts::TAU / ((8.0 * G * Self::H0).sqrt() / Self::A)
    }

    /// Surface at `t`; below the ground where it is dry.
    fn surface(x: f64, y: f64, t: f64) -> f64 {
        let k = (1.0 + Self::RISE).powi(2);
        let c = (k - 1.0) / (k + 1.0);
        let turn = 1.0 - c * (std::f64::consts::TAU * t / Self::period()).cos();
        let r2 = (x * x + y * y) / Self::A.powi(2);
        let root = (1.0 - c * c).sqrt();
        Self::H0 * (root / turn - 1.0 - r2 * ((1.0 - c * c) / (turn * turn) - 1.0))
    }
}

/// Error of the depth of the water after `periods`, relative to the height of the
/// start, over the volume; the height at the centre against the exact one; change
/// of the volume relative to all water.
fn bowl(model: ModelId, n: usize, periods: f64) -> (f64, f64, f64) {
    let step = 2.0 * 80_000.0 / n as f64;
    let first = -80_000.0 + step / 2.0;
    let grid = Grid::plane(first, first, step, n, n);
    let options = Options {
        courant: 0.8,
        ..basin()
    };
    let start = |x, y| Bowl::surface(x, y, 0.0);
    let mut s = open(model, &grid, Bowl::depth, start, &options);
    let volume = s.volume_m3();
    until(&mut *s, periods * Bowl::period());
    let (mut error, mut size) = (0.0, 0.0);
    for j in 0..n {
        for i in 0..n {
            let (x, y) = (grid.x(i), grid.y(j));
            let z = Bowl::depth(x, y);
            let exact = (z + Bowl::surface(x, y, s.time_s())).max(0.0);
            let eta = f64::from(s.eta(0, i, j));
            let h = if eta.is_nan() { 0.0 } else { z + eta };
            error += (h - exact).abs();
            size += (exact - z.max(0.0)).abs();
        }
    }
    let centre = f64::from(s.eta(0, n / 2, n / 2));
    let exact = Bowl::surface(grid.x(n / 2), grid.y(n / 2), s.time_s());
    let water = std::f64::consts::PI * Bowl::A.powi(2) * Bowl::H0 / 2.0;
    (
        error / size,
        centre / exact,
        (s.volume_m3() - volume) / water,
    )
}

/// Run-up of a solitary wave of height `wave` over the depth 1 m on a beach of 1 in
/// `cot`, in m.
fn runup(model: ModelId, wave: f64, cot: f64, step: f64) -> f64 {
    let gamma = (0.75 * wave).sqrt();
    let toe = cot;
    // The crest starts half a wavelength before the toe.
    let half = (1.0 / 0.05f64.sqrt()).acosh() / gamma;
    let crest = toe + half;
    let last = crest + 2.0 * half;
    let first = -8.0 * wave * cot;
    let n = ((last - first) / step) as usize;
    let grid = Grid::plane(first, 0.0, step, n, 1);
    let shape = |x: f64| wave / (gamma * (x - crest)).cosh().powi(2);
    let depth = Field::from_fn(grid.clone(), |x, _| (x / cot).min(1.0));
    let initial = Field::from_fn(grid.clone(), |x, _| shape(x));
    // The solvers start with water at rest, which sends half of the hill each way;
    // twice the height gives a wave of the height that is wanted.
    let doubled = Field {
        data: initial.data.iter().map(|v| 2.0 * v).collect(),
        ..initial
    };
    let options = Options {
        courant: 0.8,
        ..basin()
    };
    let mut s = start(model, vec![level(depth, doubled)], Vec::new(), &options).unwrap();
    until(&mut *s, (crest + 3.0 * half + cot) / G.sqrt() * 1.6);
    let e = s.extremes(0);
    (0..n)
        .filter(|&i| grid.x(i) < 0.0 && e.max_eta[i].is_finite())
        .map(|i| f64::from(e.max_eta[i]))
        .fold(0.0, f64::max)
}

/// The scheme that is not conservative loses water at a moving shoreline.
fn kept(model: ModelId) -> f64 {
    if model == ModelId::Most { 0.015 } else { 1e-7 }
}

#[test]
fn the_water_swings_in_a_bowl_as_in_the_exact_solution() {
    for model in MODELS {
        let results = [50, 100].map(|n| bowl(model, n, 1.0));
        println!("{model:?}: error, centre, volume {results:.4?}");
        for ((error, centre, volume), most, least) in
            [(results[0], 0.25, 0.7), (results[1], 0.12, 0.85)]
        {
            assert!(error < most, "{model:?}: {error}");
            assert!((least..1.05).contains(&centre), "{model:?}: {centre}");
            assert!(volume.abs() < kept(model), "{model:?}: {volume}");
        }
        assert!(results[1].0 < 0.6 * results[0].0, "{model:?} converges");
    }
}

/// The law holds for waves that do not break, within the scatter of the
/// experiments behind it.
#[test]
fn a_solitary_wave_runs_up_a_beach_as_high_as_the_law_says() {
    for model in MODELS {
        for (wave, cot) in [(0.005, 19.85), (0.0185, 19.85), (0.01, 10.0)] {
            let law = 2.831 * f64::sqrt(cot) * f64::powf(wave, 1.25);
            let ratio = runup(model, wave, cot, 0.1) / law;
            println!("{model:?} H/d {wave}, 1:{cot}: {ratio:.3} of the law");
            assert!((ratio - 1.0).abs() < 0.13, "{model:?} {wave}: {ratio}");
        }
    }
}

/// Waves that flood and leave islands and a coast. No water may run faster than
/// `most`, m/s.
fn never_negative<S: Scheme>(model: ModelId, manning: f64, most: f32) {
    let grid = Grid::plane(500.0, 500.0, 1000.0, 90, 70);
    let bed = |x: f64, y: f64| {
        let islands = (x / 7e3).sin() * (y / 6e3).cos();
        30.0 * (islands + 0.35) + 15.0 * (x / 2.3e3 + y / 3.1e3).sin()
    };
    let hill = |x: f64, y: f64| 12.0 * (-((x - 45e3).hypot(y - 35e3) / 12e3).powi(2)).exp();
    let depth = Field::from_fn(grid.clone(), bed);
    let water: f64 = depth
        .data
        .iter()
        .map(|z| f64::from(z.max(0.0)))
        .sum::<f64>()
        * 1e6;
    let levels = vec![level(depth, Field::from_fn(grid, hill))];
    let options = Options { manning, ..basin() };
    let mut s = Split::<S>::new(levels, Vec::new(), &options).unwrap();
    let volume = s.volume_m3();
    let mut wet = (usize::MAX, 0);
    for _ in 0..600 {
        s.advance(1);
        let sheet = &s.sheets[0];
        let pairs = || sheet.state[0].iter().zip(&sheet.depth);
        assert!(pairs().all(|(w, z)| z.max(0.0) + w >= 0.0), "{model:?}");
        assert!(sheet.state.iter().flatten().all(|v| v.is_finite()));
        let now = pairs().filter(|(w, z)| z.max(0.0) + **w > DRY).count();
        wet = (wet.0.min(now), wet.1.max(now));
    }
    let change = (s.volume_m3() - volume) / water;
    let fastest = s
        .extremes(0)
        .max_speed
        .iter()
        .fold(0.0f32, |a, v| a.max(*v));
    println!("{model:?}: wet cells {wet:?}, volume {change:+.1e}, up to {fastest:.1} m/s");
    assert!(wet.1 > wet.0 + 150);
    assert!(change.abs() < kept(model), "{model:?}: {change}");
    assert!(fastest < most, "{model:?}: {fastest}");
}

#[test]
fn no_depth_is_negative_and_no_water_is_lost_while_land_floods_and_falls_dry() {
    never_negative::<Most>(ModelId::Most, 0.0, 25.0);
    never_negative::<GeoClaw>(ModelId::GeoClaw, 0.0, 25.0);
    // Water that drains into a cell before a wall keeps its momentum in this scheme.
    // Without friction only the limit of 100 m/s holds it, in the program too.
    never_negative::<HySea>(ModelId::HySea, 0.0, 100.1);
    never_negative::<HySea>(ModelId::HySea, 0.025, 25.0);
}

/// A reef that is hardly covered, steep on both sides, in a sea without friction:
/// what runs over it once must not go on for ever and take the sea with it.
#[test]
fn no_current_over_a_reef_feeds_itself() {
    let grid = Grid::spherical(125.0, 129.0, 24.0, 28.0, 30).unwrap();
    // Any number between 0 and 1 for every cell.
    let any = |x: f64, y: f64| {
        let v = (x * 1297.0).sin() * 43_758.5 + (y * 783.0).sin() * 23_421.6;
        v - v.floor()
    };
    let bed = |x: f64, y: f64| {
        let ridge = (x - 127.0).abs() < 0.1 || (y - 26.0).abs() < 0.1;
        match any(x, y) {
            v if ridge && v < 0.2 => -20.0,
            v if ridge => 4.0 + 300.0 * (v - 0.2).powi(2),
            v => 200.0 + 300.0 * v,
        }
    };
    let hump = |x: f64, y: f64| {
        let r2 = (x - 126.0).powi(2) + (y - 25.0).powi(2);
        if bed(x, y) > 0.0 {
            3.0 * (-9.0 * r2).exp()
        } else {
            0.0
        }
    };
    for model in MODELS {
        let mut s = open(model, &grid, bed, hump, &basin());
        let volume = s.volume_m3();
        let mut lost = Vec::new();
        for hour in [2.0, 4.0, 6.0] {
            until(&mut *s, hour * 3600.0);
            lost.push(s.volume_m3() / volume - 1.0);
        }
        println!("{model:?}: volume {lost:+.4?}");
        let most = if model == ModelId::Most { 0.1 } else { 1e-3 };
        assert!(lost.iter().all(|v| v.abs() < most), "{model:?}: {lost:?}");
    }
}

/// The earthquake lifts a coast by 1 m and with it 0.6 m of water out of the sea.
/// The wave that this leaves behind is no higher anywhere than a wall can make it.
#[test]
fn beside_a_coast_that_was_lifted_no_wave_grows() {
    for step in [100.0, 500.0, 2000.0] {
        let grid = Grid::plane(step / 2.0, step / 2.0, step, 60, 6);
        let cell = |x: f64| (x / step) as usize;
        let bed = |x: f64, _: f64| match cell(x) {
            k @ ..38 => 20.0 * (40 - k) as f64 - 1.0,
            38 | 39 => -0.4,
            _ => -6.0,
        };
        let lifted = |x: f64, _: f64| f64::from(u8::from(cell(x) > 29));
        for model in MODELS {
            let mut s = open(model, &grid, bed, lifted, &basin());
            until(&mut *s, 3600.0);
            let top = s.extremes(0).max_eta.iter().fold(0.0f32, |a, v| a.max(*v));
            println!("{model:?}, cells of {step} m: up to {top:.2} m");
            assert!(top < 1.5, "{model:?} {step}: {top}");
        }
    }
}

/// Beds that jump by any factor up to 300 from one cell to the next, in a closed
/// channel without friction. The energy is that of the hump at the start.
#[test]
fn no_wave_grows_over_steps_of_the_bed() {
    let grid = Grid::plane(250.0, 250.0, 500.0, 80, 1);
    for model in MODELS {
        let (mut highest, mut left) = (0.0f32, 0.0f32);
        for channel in 0..60 {
            let part = |k: usize| {
                let v = (f64::from(channel) * 12.9898 + (k / 3) as f64 * 78.233).sin() * 43_758.5;
                v - v.floor()
            };
            let bed = |x: f64, _: f64| match part((x / 500.0) as usize) {
                v if v < 0.1 => -10.0,
                v => 10.0 * 300f64.powf((v - 0.1) / 0.9),
            };
            let hump = |x: f64, y: f64| {
                let wet = bed(x, y) > 0.0;
                f64::from(u8::from(wet)) * (-((x - 20e3) / 3e3).powi(2)).exp()
            };
            let mut s = open(model, &grid, bed, hump, &basin());
            until(&mut *s, 7200.0);
            highest = s.extremes(0).max_eta.iter().fold(highest, |a, v| a.max(*v));
            let now = s.surface(0).data.into_iter().filter(|v| !v.is_nan());
            left = now.fold(left, |a, v| a.max(v.abs()));
        }
        println!("{model:?}: up to {highest:.2} m, {left:.2} m left");
        assert!(highest < 1.5, "{model:?}: {highest}");
        assert!(left < 1.0, "{model:?}: {left}");
    }
}
