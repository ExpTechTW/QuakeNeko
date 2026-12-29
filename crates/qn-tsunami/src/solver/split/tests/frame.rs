//! What must not change the result: the number of threads, the direction, the
//! window of moving water and the short cut for deep water.

use super::*;
use crate::solver::Extremes;

/// Two grids with a coast, islands and deep water, and a hill of water with an
/// edge, beyond which nothing moves at first. A degree has `per` cells of the outer one.
fn coast(per: u32) -> Vec<Level> {
    let bed = |x: f64, y: f64| {
        let islands = (x * 9.0).sin() * (y * 8.0).cos();
        2500.0 * (x - 141.0 + 0.4 * islands)
    };
    let hill = |x: f64, y: f64| {
        let r2 = (x - 142.6).powi(2) + (y - 32.4).powi(2);
        if r2 < 0.3 {
            3.0 * (-9.0 * r2).exp()
        } else {
            0.0
        }
    };
    let area = [
        (140.0, 144.0, 30.0, 34.0, per),
        (140.8, 141.8, 31.4, 32.6, 3 * per),
    ];
    let grids = area.map(|(w, e, s, n, per)| Grid::spherical(w, e, s, n, per).unwrap());
    let mut parent = None;
    grids
        .into_iter()
        .map(|grid| Level {
            parent: parent.replace(0),
            earliest_s: Vec::new(),
            ..level(
                Field::from_fn(grid.clone(), bed),
                Field::from_fn(grid, hill),
            )
        })
        .collect()
}

fn bits(s: &dyn Solver) -> Vec<u32> {
    (0..s.levels())
        .flat_map(|k| {
            let Extremes {
                max_eta,
                min_eta,
                arrival_s,
                max_speed,
            } = s.extremes(k);
            [&s.surface(k).data, max_eta, min_eta, arrival_s, max_speed]
                .into_iter()
                .flatten()
                .map(|v| v.to_bits())
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn the_number_of_threads_does_not_change_a_bit() {
    for model in MODELS {
        let run = |threads: usize| {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            pool.install(|| {
                // Small grids are left to one thread.
                let mut s = start(model, coast(60), Vec::new(), &Options::default()).unwrap();
                s.advance(200);
                assert!(s.active() > 0.4, "{}", s.active());
                bits(&*s)
            })
        };
        let one = run(1);
        for threads in [2, 5, 8] {
            assert!(run(threads) == one, "{model:?} with {threads} threads");
        }
    }
}

fn started<S: Scheme>() -> Split<S> {
    Split::<S>::new(coast(30), Vec::new(), &Options::default()).unwrap()
}

/// The kernels for deep water leave out what is 0 there.
fn deep<S: Scheme>(model: ModelId) {
    let (mut short, mut long) = (started::<S>(), started::<S>());
    let whole = |r: &Vec<(usize, bool)>| r.iter().any(|(_, deep)| *deep);
    assert!(short.sheets.iter().all(|s| s.runs.iter().any(whole)));
    for sheet in &mut long.sheets {
        sheet.runs.fill(vec![(sheet.stride, false)]);
    }
    short.advance(80);
    long.advance(80);
    assert!(bits(&short) == bits(&long), "{model:?}");
}

#[test]
fn the_short_cut_for_deep_water_does_not_change_a_bit() {
    deep::<Most>(ModelId::Most);
    deep::<GeoClaw>(ModelId::GeoClaw);
    deep::<HySea>(ModelId::HySea);
}

/// Steps only where the water moves, against steps everywhere.
fn window<S: Scheme>(model: ModelId) {
    let (mut part, mut all) = (started::<S>(), started::<S>());
    part.advance(1);
    let first = part.active();
    part.advance(39);
    for _ in 0..40 {
        for sheet in &mut all.sheets {
            let columns = (EDGE, EDGE + sheet.grid.nx);
            sheet.active.fill(columns);
        }
        all.advance(1);
    }
    // The inner grid takes several steps in one of these, each with less to do.
    assert!(all.active() > 0.8, "{}", all.active());
    assert!(first < 0.3, "{first}");
    for k in 0..2 {
        let (a, b) = (part.surface(k), all.surface(k));
        let off = a.data.iter().zip(&b.data).filter(|(a, _)| !a.is_nan());
        let off = off.fold(0.0f32, |t, (a, b)| t.max((a - b).abs()));
        println!("{model:?}: {first:.2} of the cells at first, difference {off:.1e} m");
        assert!(off < 1e-5, "{model:?}: {off}");
    }
}

#[test]
fn water_that_is_still_may_be_skipped() {
    window::<Most>(ModelId::Most);
    window::<GeoClaw>(ModelId::GeoClaw);
    window::<HySea>(ModelId::HySea);
}

#[test]
fn a_wave_to_the_north_is_a_wave_to_the_east_turned_around() {
    let bed = |s: f64| 60.0 - 0.002 * s;
    let hill = |s: f64| 3.0 * (-((s - 12e3) / 3e3).powi(2)).exp();
    for model in MODELS {
        let east = Grid::plane(100.0, 0.0, 200.0, 200, 7);
        let north = Grid::plane(0.0, 100.0, 200.0, 7, 200);
        let mut a = open(model, &east, |x, _| bed(x), |x, _| hill(x), &basin());
        let mut b = open(model, &north, |_, y| bed(y), |_, y| hill(y), &basin());
        a.advance(400);
        b.advance(400);
        for i in 0..200 {
            let (a, b) = (a.eta(0, i, 3), b.eta(0, 3, i));
            assert!(a.to_bits() == b.to_bits(), "{model:?} cell {i}: {a} {b}");
        }
    }
}

/// In two dimensions the sweeps come in another order, which is an error of the
/// second order.
#[test]
fn a_problem_turned_over_the_diagonal_has_the_same_result() {
    let bed = |x: f64, y: f64| 50.0 + 30.0 * (x / 9e3).sin() * (y / 6e3).cos() + 0.4e-3 * x;
    let hill = |x: f64, y: f64| 2.0 * (-((x - 30e3).hypot(y - 45e3) / 8e3).powi(2)).exp();
    let grid = Grid::plane(500.0, 500.0, 1000.0, 80, 80);
    for model in MODELS {
        let mut a = open(model, &grid, bed, hill, &basin());
        let mut b = open(model, &grid, |x, y| bed(y, x), |x, y| hill(y, x), &basin());
        until(&mut *a, 1500.0);
        until(&mut *b, 1500.0);
        let (mut top, mut off) = (0.0f32, 0.0f32);
        for k in 0..80 * 80 {
            let (i, j) = (k % 80, k / 80);
            let (a, b) = (a.eta(0, i, j), b.eta(0, j, i));
            top = top.max(a.abs());
            off = off.max((a - b).abs());
        }
        println!("{model:?}: {off:.4} m of {top:.3} m");
        assert!(off < 0.03 * top, "{model:?}: {off} of {top}");
    }
}
