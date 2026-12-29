//! The round and turning Earth.

use super::*;
use crate::grid::{EARTH_RADIUS_M, EARTH_ROTATION, GRAVITY};
use crate::solver::Motion;

/// Sets the current of a solver by place, m/s.
fn set_current<S: Scheme>(s: &mut Split<S>, current: impl Fn(f64, f64) -> (f64, f64)) {
    let sheet = &mut s.sheets[0];
    let grid = sheet.grid.clone();
    for j in 0..grid.ny {
        for i in 0..grid.nx {
            let at = (j + EDGE) * sheet.stride + EDGE + i;
            let (u, v) = current(grid.x(i), grid.y(j));
            let h = f64::from(sheet.depth[at] + sheet.state[0][at]);
            let by = if S::VELOCITY { 1.0 } else { h };
            sheet.state[1][at] = (u * by) as f32;
            sheet.state[2][at] = (v * by) as f32;
        }
        sheet.active[j + EDGE] = (EDGE, EDGE + grid.nx);
    }
}

fn spinning(grid: &Grid, surface: impl Fn(f64, f64) -> f64) -> Vec<Level> {
    vec![level(
        Field::new(grid.clone(), 4000.0),
        Field::from_fn(grid.clone(), surface),
    )]
}

/// A current that nothing pushes turns clockwise in the north, once in half a day
/// over the sine of the latitude.
fn inertia<S: Scheme>(model: ModelId) {
    for latitude in [45.0f64, -30.0] {
        let grid = Grid::spherical(140.0, 141.0, latitude - 0.5, latitude + 0.5, 20).unwrap();
        let options = Options {
            manning: 0.0,
            ..Options::default()
        };
        let mut s = Split::<S>::new(spinning(&grid, |_, _| 0.0), Vec::new(), &options).unwrap();
        set_current(&mut s, |_, _| (0.1, 0.0));
        until(&mut s, 3.0 * 3600.0);
        let sheet = &s.sheets[0];
        let at = (10 + EDGE) * sheet.stride + EDGE + 10;
        let by = if S::VELOCITY { 1.0 } else { 4000.0 };
        let (u, v) = (sheet.state[1][at] / by, sheet.state[2][at] / by);
        let angle = f64::from(v.atan2(u));
        let exact = -2.0 * EARTH_ROTATION * latitude.to_radians().sin() * s.time_s();
        println!(
            "{model:?} {latitude}: turned {angle:.4}, exact {exact:.4}, speed {}",
            u.hypot(v)
        );
        assert!(
            (angle / exact - 1.0).abs() < 0.02,
            "{model:?}: {angle} {exact}"
        );
        assert!((u.hypot(v) / 0.1 - 1.0).abs() < 0.02, "{model:?}");
    }
}

#[test]
fn a_free_current_turns_with_the_latitude() {
    inertia::<Most>(ModelId::Most);
    inertia::<GeoClaw>(ModelId::GeoClaw);
    inertia::<HySea>(ModelId::HySea);
}

/// A hill of water around which the current turns so that the Earth's rotation
/// holds it: it stays, while without the rotation it is gone in minutes.
fn balance<S: Scheme>(model: ModelId) {
    let grid = Grid::spherical(130.0, 150.0, 35.0, 55.0, 5).unwrap();
    let (x0, y0, size) = (140.0f64, 45.0f64, 250e3f64);
    let arc = EARTH_RADIUS_M.to_radians();
    let away = |x: f64, y: f64| ((x - x0) * arc * y.to_radians().cos(), (y - y0) * arc);
    let hill = |x: f64, y: f64| {
        let (east, north) = away(x, y);
        (-(east.powi(2) + north.powi(2)) / size.powi(2)).exp()
    };
    let run = |coriolis: bool| {
        let options = Options {
            manning: 0.0,
            coriolis,
            ..Options::default()
        };
        let mut s = Split::<S>::new(spinning(&grid, hill), Vec::new(), &options).unwrap();
        if coriolis {
            set_current(&mut s, |x, y| {
                let (east, north) = away(x, y);
                let f = 2.0 * EARTH_ROTATION * y.to_radians().sin();
                let slope = -2.0 * hill(x, y) / size.powi(2) * GRAVITY / f;
                (-slope * north, slope * east)
            });
        }
        until(&mut s, 3.0 * 3600.0);
        s.surface(0).data.iter().fold(0.0f32, |a, v| a.max(*v))
    };
    let (held, free) = (run(true), run(false));
    println!("{model:?}: 1 m after 3 h: {held:.3} m with the rotation, {free:.3} m without");
    assert!((held - 1.0).abs() < 0.06, "{model:?}: {held}");
    assert!(free < 0.2, "{model:?}: {free}");
}

#[test]
fn the_rotation_holds_a_hill_of_water() {
    balance::<Most>(ModelId::Most);
    balance::<GeoClaw>(ModelId::GeoClaw);
    balance::<HySea>(ModelId::HySea);
}

/// Linear waves on a sphere from a round hump of 1 m that falls to 1/e over
/// `radius`: a sum of standing waves, each with the Legendre polynomial of a degree.
struct Round {
    /// Share of every degree and its frequency, 1/s.
    parts: Vec<(f64, f64)>,
}

/// Calls `f` with every degree and its Legendre polynomial at cos `arc`.
fn legendre(degrees: usize, arc: f64, mut f: impl FnMut(usize, f64)) {
    let (x, mut before, mut now) = (arc.cos(), 0.0, 1.0);
    for l in 0..degrees {
        f(l, now);
        let n = l as f64;
        (before, now) = (now, ((2.0 * n + 1.0) * x * now - n * before) / (n + 1.0));
    }
}

impl Round {
    fn new(radius: f64, speed: f64) -> Self {
        // The share of a degree l falls as exp(-(l·radius/2)²).
        let degrees = (8.0 / radius) as usize;
        let mut parts: Vec<(f64, f64)> = (0..degrees)
            .map(|l| (0.0, speed / EARTH_RADIUS_M * ((l * (l + 1)) as f64).sqrt()))
            .collect();
        let step = radius / 200.0;
        for k in 0..1200 {
            let arc = (k as f64 + 0.5) * step;
            let weight = (-(arc / radius).powi(2)).exp() * arc.sin() * step;
            legendre(degrees, arc, |l, p| {
                parts[l].0 += (l as f64 + 0.5) * weight * p
            });
        }
        Self { parts }
    }

    fn height(&self, arc: f64, time: f64) -> f64 {
        let mut sum = 0.0;
        legendre(self.parts.len(), arc, |l, p| {
            let (share, omega) = self.parts[l];
            sum += share * (omega * time).cos() * p;
        });
        sum
    }
}

/// From a hump on the equator to a quarter of the globe away, along the equator and
/// across the latitudes: half of the height of the crest is there when it is in the
/// exact solution, and the crest has its height.
#[test]
fn a_wave_crosses_a_quarter_of_the_globe_in_time() {
    // The places are far from the edges, along which waves do not run freely.
    let grid = Grid::spherical(-60.0, 110.0, -45.0, 78.0, 2).unwrap();
    let arc = |x: f64, y: f64| (y.to_radians().cos() * x.to_radians().cos()).acos();
    let radius = 6f64.to_radians();
    let exact = Round::new(radius, (GRAVITY * 4000.0).sqrt());
    // 45°, 90°, 45° and 90° away to the east and the north-east, 70° to the north.
    let places = [
        (45.0, 0.0),
        (90.0, 0.0),
        (35.264, 30.0),
        (90.0, 45.0),
        (0.0, 70.0),
    ];
    let cells = places.map(|(x, y)| grid.cell(x, y).unwrap());
    let arcs = cells.map(|(i, j)| arc(grid.x(i), grid.y(j)));
    let times = || (0..5300).map(|k| 10.0 * f64::from(k));
    let expected = arcs.map(|arc| {
        let crest = times().map(|t| exact.height(arc, t)).fold(0.0, f64::max);
        let front = times().find(|&t| exact.height(arc, t) > crest / 2.0);
        (crest, front.unwrap())
    });
    for model in MODELS {
        let options = Options {
            coriolis: false,
            manning: 0.0,
            ..Options::default()
        };
        // Low enough for the waves to be linear, as the exact ones are.
        let hump = |x: f64, y: f64| (-(arc(x, y) / radius).powi(2)).exp();
        let mut s = open(model, &grid, |_, _| 4000.0, hump, &options);
        let (mut crests, mut fronts) = ([0.0f64; 5], [0.0; 5]);
        while s.time_s() < 53_000.0 {
            s.advance(1);
            for (k, (i, j)) in cells.into_iter().enumerate() {
                let height = f64::from(s.eta(0, i, j));
                if height > expected[k].0 / 2.0 && fronts[k] == 0.0 {
                    fronts[k] = s.time_s();
                }
                crests[k] = crests[k].max(height);
            }
        }
        for (k, place) in places.iter().enumerate() {
            let (crest, front) = expected[k];
            println!(
                "{model:?} {place:?}: {:.0} s, exact {front:.0} s; {:.3} m, exact {crest:.3} m",
                fronts[k], crests[k]
            );
            let (height, time) = (crests[k] / crest, fronts[k] / front);
            assert!((time - 1.0).abs() < 0.01, "{model:?} {place:?}: {time}");
            assert!((height - 1.0).abs() < 0.15, "{model:?} {place:?}: {height}");
        }
    }
}

/// The Earth in cells of 4° from the longitude `west` on, with land, deep and
/// shallow water, and a finer grid from 96° to 156° over a coast. The surface starts
/// with a hump at 180°, and a second one rises beside it for ten minutes.
fn whole_earth(model: ModelId, west: f64, edge: Edge) -> Box<dyn Solver> {
    let grid = |x0, y0, step, nx, ny| Grid {
        x0,
        y0,
        step,
        nx,
        ny,
        geometry: crate::grid::Geometry::Spherical,
    };
    let grids = [
        grid(west + 2.0, -58.0, 4.0, 90, 30),
        grid(96.5, -19.5, 1.0, 60, 60),
    ];
    // Exact for these longitudes, so that the same place has the same numbers.
    let from_0 = |x: f64| x.rem_euclid(360.0);
    let bed = |x: f64, y: f64| {
        let x = from_0(x).to_radians();
        let sea = 2600.0 + 2550.0 * (3.0 * x).sin() * (5.0 * y).to_radians().cos();
        let land = (8.0 * x).cos() > 0.9 && y > 20.0;
        if land { -200.0 } else { sea }
    };
    let hump = |x0: f64, y0: f64| {
        move |x: f64, y: f64| {
            let r2 = (from_0(x) - x0).powi(2) + (y - y0).powi(2);
            if r2 < 400.0 { (-r2 / 60.0).exp() } else { 0.0 }
        }
    };
    let on = |f: &dyn Fn(f64, f64) -> f64| grids.clone().map(|g| Field::from_fn(g, f));
    let levels = on(&bed).into_iter().zip(on(&hump(180.0, -10.0)));
    let levels = levels.enumerate().map(|(k, (depth, initial))| Level {
        parent: (k > 0).then_some(0),
        ..level(depth, initial)
    });
    let motion = Motion {
        start_s: 0.0,
        rise_s: 600.0,
        uplift: on(&hump(170.0, 10.0)).to_vec(),
    };
    let options = Options {
        edge,
        ..Options::default()
    };
    start(model, levels.collect(), vec![motion], &options).unwrap()
}

/// One grid has its seam in the source, the other one has it far from there and two
/// cells beside the finer grid. Every number is the same in both but for the rim of
/// the waves, where what is below 1e-9 is dropped at another place.
#[test]
fn a_wave_round_the_earth_does_not_see_the_seam() {
    let numbers = |s: &dyn Solver, k: usize| {
        let e = s.extremes(k);
        let kept = [&e.max_eta, &e.min_eta, &e.arrival_s, &e.max_speed].map(Vec::clone);
        [vec![s.surface(k).data], kept.to_vec()].concat()
    };
    for model in MODELS {
        for edge in [Edge::Radiation, Edge::Sponge, Edge::Wall] {
            let mut runs = [-180.0, 88.0].map(|west| whole_earth(model, west, edge));
            for steps in [1, 9, 200] {
                for run in &mut runs {
                    run.advance(steps);
                }
                let [a, b] = &runs;
                if steps == 1 {
                    assert!(b.active() < 0.5, "{model:?}: {}", b.active());
                }
                for k in 0..2 {
                    let Grid { nx, .. } = *a.grid(k);
                    let turned = if k == 0 { 23 } else { 0 };
                    let pairs = numbers(&**a, k).into_iter().zip(numbers(&**b, k));
                    for (what, (p, q)) in pairs.enumerate() {
                        for (at, p) in p.iter().enumerate() {
                            let (i, j) = (at % nx, at / nx);
                            let q = q[j * nx + (i + turned) % nx];
                            assert!(
                                *p == q || (p - q).abs() < 1e-6 || p.is_nan() && q.is_nan(),
                                "{model:?} {edge:?}, grid {k}, number {what} of {i}, {j}: {p} {q}"
                            );
                        }
                    }
                }
            }
            // Waves went from the source to both sides, all around the Earth.
            let first = runs[1].extremes(0);
            let reached = first.arrival_s.iter().filter(|t| !t.is_nan()).count();
            assert!(reached > 1800, "{model:?} {edge:?}: {reached}");
        }
    }
}
