//! Bit-level pins on the 1-D travel time: `LayeredModel::travel` against a
//! verbatim copy of the implementation before the head-wave precompute
//! (`reference/layered_old.rs`), and `table()` against nodes recomputed with
//! `travel`.

#[path = "reference/layered_old.rs"]
mod layered_old;

use layered_old::OldModel;
use qn_core::Phase;
use qn_velocity::{Arrival, Layer, LayeredModel, SWARM_DEFAULT_VPVS};

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
const ASSETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/traveltime");

fn models() -> Vec<(&'static str, LayeredModel)> {
    let lvz = LayeredModel::new(
        "lvz",
        [
            (0.0, 5.0),
            (5.0, 6.0),
            (10.0, 5.5),
            (20.0, 7.0),
            (30.0, 8.0),
        ]
        .into_iter()
        .map(|(t, v)| Layer::new(t, v, v / 1.75))
        .collect(),
    )
    .unwrap();
    // More layers than the 32-slot stack buffers, with slow layers between.
    let deep = LayeredModel::new(
        "deep",
        (0..40)
            .map(|i| {
                let v = 3.0 + 0.12 * i as f64 - if i % 7 == 3 { 0.5 } else { 0.0 };
                Layer::new(1.5 * i as f64, v, v / 1.73)
            })
            .collect(),
    )
    .unwrap();
    vec![
        (
            "taiwan_1d",
            LayeredModel::load_vel(format!("{ASSETS}/regional/taiwan/taiwan_1d.vel.gz")).unwrap(),
        ),
        (
            "taiwan_h14_1d",
            LayeredModel::load_vel(format!("{ASSETS}/regional/taiwan/taiwan_h14_1d.vel.gz"))
                .unwrap(),
        ),
        (
            "swarm_default",
            LayeredModel::from_swarm_str(
                "swarm_default",
                &qn_velocity::gz::read_to_string(format!("{ASSETS}/generic/swarm_default.txt.gz"))
                    .unwrap(),
                SWARM_DEFAULT_VPVS,
            )
            .unwrap(),
        ),
        ("lvz", lvz),
        ("deep", deep),
    ]
}

fn bits(a: &Arrival) -> [u64; 5] {
    [
        a.time.to_bits(),
        a.dtdd.to_bits(),
        a.dtdz.to_bits(),
        u64::from(a.head),
        a.takeoff_deg.to_bits(),
    ]
}

/// The golden inputs, every layer top at several distances and elevations,
/// NaN and infinite inputs, and seeded random points.
fn inputs(m: &LayeredModel, name: &str) -> Vec<(f64, f64, f64)> {
    let mut v = Vec::new();
    let text = std::fs::read_to_string(format!("{FIX}/velmodel_golden.csv")).unwrap();
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f[0] == name {
            let num = |i: usize| f[i].parse::<f64>().unwrap();
            v.push((num(2), num(3), num(4)));
        }
    }
    for l in m.layers() {
        for d in [0.0, 0.5, 3.0, 17.0, 60.0, 150.0, 320.0, 700.0] {
            for e in [0.0, 0.4, -0.9, -4.0] {
                v.push((d, l.top_km, e));
                v.push((d, l.top_km - e, e));
            }
        }
    }
    let nan = f64::NAN;
    let inf = f64::INFINITY;
    for (d, z, e) in [
        (nan, 10.0, 0.0),
        (50.0, nan, 0.0),
        (50.0, 10.0, nan),
        (inf, 10.0, 0.0),
        (50.0, inf, 0.0),
        (-5.0, 10.0, 0.0),
        (0.0, -3.0, 0.0),
        (0.0, 0.0, 0.0),
    ] {
        v.push((d, z, e));
    }
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut uni = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1u64 << 53) as f64
    };
    for _ in 0..20_000 {
        let d = 600.0 * uni();
        let z = -1.0 + 251.0 * uni() * uni();
        let e = -4.0 + 8.0 * uni();
        v.push((d, z, e));
    }
    v
}

#[test]
fn travel_matches_the_reference_bit_for_bit() {
    let (mut n, mut heads) = (0usize, 0usize);
    for (name, m) in models() {
        let old = OldModel::new(&m);
        for (d, z, e) in inputs(&m, name) {
            for ph in [Phase::P, Phase::S] {
                let want = old.travel(ph, d, z, e);
                let got = m.travel(ph, d, z, e);
                assert_eq!(
                    bits(&got),
                    bits(&want),
                    "{name} {ph:?} d {d} z {z} e {e}: {got:?} vs {want:?}"
                );
                n += 1;
                heads += usize::from(got.head);
            }
        }
    }
    assert!(n > 200_000, "{n} comparisons");
    assert!(heads > 20_000, "head waves exercised: {heads}");
}

#[test]
fn table_nodes_are_travel_times() {
    for (_, m) in models() {
        let t = m.table(180.0, 1.5, 60.0, 2.5).unwrap();
        let (nd, nz) = t.dims();
        assert_eq!((nd, nz), (121, 25));
        for iz in 0..nz {
            for id in 0..nd {
                let (d, z) = (id as f64 * 1.5, iz as f64 * 2.5);
                for ph in [Phase::P, Phase::S] {
                    let want = m.travel(ph, d, z, 0.0).time as f32;
                    assert_eq!(
                        t.node(ph, id, iz).unwrap().to_bits(),
                        want.to_bits(),
                        "{ph:?} node ({id}, {iz})"
                    );
                }
            }
        }
    }
}

/// `cargo test --release -p qn-velocity --test layered_bitwise -- --ignored --nocapture`
#[test]
#[ignore = "timing, not a check"]
fn time_travel_against_the_reference() {
    use std::hint::black_box;
    use std::time::Instant;
    let models = models();
    for name in ["taiwan_h14_1d", "taiwan_1d"] {
        let m = &models.iter().find(|(n, _)| *n == name).unwrap().1;
        let old = OldModel::new(m);
        let shallow_top = m.layers()[1].top_km;
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut uni = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let shallow: Vec<(f64, f64)> = (0..20_000)
            .map(|_| (300.0 * uni(), shallow_top * uni()))
            .collect();
        let random: Vec<(f64, f64)> = (0..20_000)
            .map(|_| (300.0 * uni(), 200.0 * uni()))
            .collect();
        for (label, pts) in [("shallow", &shallow), ("random", &random)] {
            let (mut t_old, mut t_new) = (f64::INFINITY, f64::INFINITY);
            for _ in 0..15 {
                let t = Instant::now();
                for &(d, z) in pts {
                    black_box(old.travel(Phase::P, black_box(d), z, 0.0));
                }
                t_old = t_old.min(t.elapsed().as_secs_f64());
                let t = Instant::now();
                for &(d, z) in pts {
                    black_box(m.travel(Phase::P, black_box(d), z, 0.0));
                }
                t_new = t_new.min(t.elapsed().as_secs_f64());
            }
            let per = |s: f64| s * 1e9 / pts.len() as f64;
            eprintln!(
                "travel {name} {label}: reference {:.0} ns, library {:.0} ns",
                per(t_old),
                per(t_new)
            );
        }
    }
    // The associator's table, on one thread: the old routine (rows collected,
    // then copied) over the reference travel, against the library.
    let m = &models
        .iter()
        .find(|(n, _)| *n == "taiwan_h14_1d")
        .unwrap()
        .1;
    let old = OldModel::new(m);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let (mut t_old, mut t_new) = (f64::INFINITY, f64::INFINITY);
    for _ in 0..3 {
        let t = Instant::now();
        black_box(pool.install(|| old.table(900.0, 1.0, 255.0, 0.5)));
        t_old = t_old.min(t.elapsed().as_secs_f64());
        let t = Instant::now();
        black_box(pool.install(|| m.table(900.0, 1.0, 255.0, 0.5).unwrap()));
        t_new = t_new.min(t.elapsed().as_secs_f64());
    }
    eprintln!(
        "table(900, 1, 255, 0.5) h14, 1 thread: reference {:.0} ms, library {:.0} ms",
        t_old * 1e3,
        t_new * 1e3
    );
}
