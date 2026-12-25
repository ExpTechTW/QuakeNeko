//! Parity with gdms-eq's Go `velmodel` (golden values in tests/fixtures, see
//! the README there for how they were produced).

use qn_core::Phase;
use qn_velocity::{Layer, LayeredModel, SWARM_DEFAULT_VPVS};

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
const ASSETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/traveltime");

fn phase(s: &str) -> Phase {
    match s {
        "P" => Phase::P,
        "S" => Phase::S,
        _ => panic!("bad phase {s}"),
    }
}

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
    ]
}

#[test]
fn travel_matches_go_to_1e_9() {
    let text = std::fs::read_to_string(format!("{FIX}/velmodel_golden.csv")).unwrap();
    let models = models();
    let (mut n, mut worst_t, mut worst_d, mut heads) = (0, 0.0f64, 0.0f64, 0);
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        assert_eq!(f.len(), 9, "{line}");
        let m = &models.iter().find(|(n, _)| *n == f[0]).unwrap().1;
        let num = |i: usize| f[i].parse::<f64>().unwrap();
        let a = m.travel(phase(f[1]), num(2), num(3), num(4));
        let (dt, ddd, ddz) = (
            (a.time - num(5)).abs(),
            (a.dtdd - num(6)).abs(),
            (a.dtdz - num(7)).abs(),
        );
        assert!(
            dt <= 1e-9 && ddd <= 1e-9 && ddz <= 1e-9,
            "{line}: rust {a:?}"
        );
        assert_eq!(a.head, f[8] == "1", "{line}");
        worst_t = worst_t.max(dt);
        worst_d = worst_d.max(ddd).max(ddz);
        heads += usize::from(a.head);
        n += 1;
    }
    assert_eq!(n, 2616);
    assert!(heads > 500, "head waves exercised: {heads}");
    eprintln!("{n} golden rows: max |dT| {worst_t:e} s, max |d deriv| {worst_d:e} s/km");
}

#[test]
fn table_lookup_matches_go() {
    let text = std::fs::read_to_string(format!("{FIX}/velmodel_table_golden.csv")).unwrap();
    let m = LayeredModel::load_vel(format!("{ASSETS}/regional/taiwan/taiwan_1d.vel.gz")).unwrap();
    let t = m.table(100.0, 5.0, 50.0, 5.0).unwrap();
    let mut n = 0;
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        let num = |i: usize| f[i].parse::<f64>().unwrap();
        let got = t.lookup(phase(f[0]), num(1), num(2));
        assert!((got - num(3)).abs() <= 1e-6, "{line}: rust {got}");
        n += 1;
    }
    assert_eq!(n, 100);
}
