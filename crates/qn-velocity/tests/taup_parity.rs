//! The bundled global tables (`assets/traveltime/global/iasp91.tt.gz`,
//! `ak135.tt.gz`) against ObsPy TauP: the first P and S of TauP's IASP91
//! and AK135 at 2030 points, 0.5–95° and 0–600 km deep
//! (`tests/fixtures/taup/`, see its README).

use std::path::Path;

use qn_core::Phase;
use qn_velocity::{BundledModel, GlobalTravelTimes};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/traveltime");

/// The catalogue's model `id`.
fn bundled(id: &str) -> BundledModel {
    BundledModel::get(id).expect("in the travel-time catalogue")
}
const CSV: &str = include_str!("fixtures/taup/taup_first_arrivals.csv");

/// One fixture row: model name, depth km, distance degrees, TauP's P and
/// S times (s).
struct Row {
    model: String,
    depth: f64,
    delta: f64,
    p: f64,
    s: f64,
}

fn rows() -> Vec<Row> {
    let mut out = Vec::new();
    for line in CSV.lines() {
        if line.starts_with('#') || line.starts_with("model,") || line.is_empty() {
            continue;
        }
        let f: Vec<&str> = line.split(',').collect();
        assert_eq!(f.len(), 7, "{line}");
        let num = |s: &str| s.parse::<f64>().unwrap_or_else(|_| panic!("{line}"));
        out.push(Row {
            model: f[0].to_string(),
            depth: num(f[1]),
            delta: num(f[2]),
            p: num(f[3]),
            s: num(f[5]),
        });
    }
    out
}

/// Mean and largest |table − TauP| of `phase` over `model`'s rows, and
/// where the largest is (depth, distance).
fn errors(table: &GlobalTravelTimes, rows: &[Row], phase: Phase) -> (f64, f64, (f64, f64), usize) {
    let (mut sum, mut max, mut at, mut n) = (0.0, 0.0, (0.0, 0.0), 0usize);
    for r in rows.iter().filter(|r| r.model == table.name()) {
        let want = match phase {
            Phase::P => r.p,
            Phase::S => r.s,
        };
        let got = table
            .time(phase, r.delta, r.depth)
            .unwrap_or_else(|| panic!("{} {phase} {}° {} km", r.model, r.delta, r.depth));
        let e = (got - want).abs();
        sum += e;
        n += 1;
        if e > max {
            max = e;
            at = (r.depth, r.delta);
        }
    }
    (sum / n as f64, max, at, n)
}

/// Measured (2026-12-19, ObsPy 1.5.2), mean / max |table − TauP| over
/// 1015 points each:
///
/// | model  | P               | S               |
/// |--------|-----------------|-----------------|
/// | IASP91 | 0.023 / 0.461 s | 0.026 / 0.635 s |
/// | AK135  | 0.023 / 0.461 s | 0.026 / 0.412 s |
///
/// The means are the tables' 0.1 s rounding and their bilinear
/// interpolation (33 km and the quarter degrees fall between nodes). Every
/// largest error is at 10 km and 1.25°, where the first arrival turns from
/// the crustal wave to Pn (Sn) between the 1° and 1.5° nodes: linear
/// interpolation cuts the corner of the travel-time curve there. The bounds
/// leave a little headroom.
#[test]
fn global_tables_match_taup() {
    let rows = rows();
    assert_eq!(rows.len(), 2030);
    for (model, bounds) in [
        (bundled("iasp91"), [(0.03, 0.5), (0.03, 0.7)]),
        (bundled("ak135"), [(0.03, 0.5), (0.03, 0.45)]),
    ] {
        let table = model.load_table(Path::new(DIR)).unwrap();
        assert_eq!(table.name(), model.name());
        for (phase, (mean_max, max_max)) in [Phase::P, Phase::S].into_iter().zip(bounds) {
            let (mean, max, at, n) = errors(&table, &rows, phase);
            eprintln!(
                "{} {phase}: {n} points, mean |error| {mean:.3} s, max {max:.3} s at {} km {}°",
                model.name(),
                at.0,
                at.1
            );
            assert_eq!(n, 1015);
            assert!(mean <= mean_max, "{} {phase}: mean {mean}", model.name());
            assert!(
                max <= max_max,
                "{} {phase}: max {max} at {at:?}",
                model.name()
            );
        }
    }
}

/// Where the two models differ (AK135's S is slower in the upper mantle)
/// the tables differ as TauP's do: AK135 S minus IASP91 S at 1–30° within
/// 0.3 s of TauP's difference.
#[test]
fn the_models_differ_as_taup_says() {
    let rows = rows();
    let iasp = bundled("iasp91").load_table(Path::new(DIR)).unwrap();
    let ak = bundled("ak135").load_table(Path::new(DIR)).unwrap();
    let mut checked = 0;
    for a in rows.iter().filter(|r| r.model == "AK135") {
        let Some(i) = rows
            .iter()
            .find(|r| r.model == "IASP91" && r.depth == a.depth && r.delta == a.delta)
        else {
            panic!("no IASP91 row for {} km {}°", a.depth, a.delta);
        };
        if !(1.0..=30.0).contains(&a.delta) {
            continue;
        }
        let taup = a.s - i.s;
        let ours = ak.s(a.delta, a.depth).unwrap() - iasp.s(a.delta, a.depth).unwrap();
        assert!(
            (ours - taup).abs() <= 0.3,
            "{} km {}°: {ours:.2} vs TauP {taup:.2}",
            a.depth,
            a.delta
        );
        checked += 1;
    }
    assert!(checked > 700, "{checked}");
}
