//! The bundled depth-phase table (`assets/traveltime/global/ak135_depth_phases.tt.gz`,
//! written by `examples/iasp91_table.rs`): against ObsPy TauP's AK135
//! (`tests/fixtures/taup/taup_depth_phases.csv`, see its README), against
//! what the physics says of depth phases, and through the catalogue.

use std::path::Path;
use std::sync::Arc;

use qn_velocity::{BundledModel, Catalog, DepthPhase, DepthPhaseTable, Kind, Role, Scope, gz};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/traveltime");
const CSV: &str = include_str!("fixtures/taup/taup_depth_phases.csv");

fn dir() -> &'static Path {
    Path::new(DIR)
}

fn table() -> Arc<DepthPhaseTable> {
    DepthPhaseTable::bundled(dir()).expect("the bundled depth-phase table")
}

/// One fixture row: depth km, distance degrees, TauP's earliest P, pP and
/// sP (s).
struct Row {
    depth: f64,
    delta: f64,
    times: [f64; 3],
}

fn rows() -> Vec<Row> {
    let mut out = Vec::new();
    for line in CSV.lines() {
        if line.starts_with('#') || line.starts_with("depth_km,") || line.is_empty() {
            continue;
        }
        let f: Vec<&str> = line.split(',').collect();
        assert_eq!(f.len(), 5, "{line}");
        let num = |s: &str| s.parse::<f64>().unwrap_or_else(|_| panic!("{line}"));
        out.push(Row {
            depth: num(f[0]),
            delta: num(f[1]),
            times: [num(f[2]), num(f[3]), num(f[4])],
        });
    }
    out
}

/// Mean and largest |error| over (error, depth, distance) triples, and
/// where the largest is.
fn stats(errors: &[(f64, f64, f64)]) -> (f64, f64, (f64, f64)) {
    let mut max = (0.0f64, (0.0, 0.0));
    let mut sum = 0.0;
    for &(e, z, d) in errors {
        sum += e.abs();
        if e.abs() > max.0 {
            max = (e.abs(), (z, d));
        }
    }
    (sum / errors.len() as f64, max.0, max.1)
}

/// The table against TauP at 174 points (6 depths × 25–95° every 2.5°;
/// TauP's earliest arrival of each phase): mean / largest
/// |table − TauP|, measured 2026-12-22 with TauP of ObsPy 1.5.0:
///
/// | quantity | mean     | largest  | where          |
/// |----------|----------|----------|----------------|
/// | P        | 0.0030 s | 0.0070 s | 10 km, 75°     |
/// | pP       | 0.0030 s | 0.0080 s | 600 km, 90°    |
/// | sP       | 0.0029 s | 0.0070 s | 10 km, 87.5°   |
/// | pP − P   | 0.0032 s | 0.0100 s | 150 km, 75°    |
/// | sP − P   | 0.0033 s | 0.0100 s | 600 km, 62.5°  |
///
/// That is the table's rounding to 0.01 s (TauP's times are to 1 ms):
/// the rays agree, and 33 km and the 2.5° steps off the 0.5° nodes add no
/// visible interpolation error. The bounds leave a little headroom, far
/// inside the 0.3 s the focal-depth use can bear.
#[test]
fn depth_phases_match_taup() {
    let rows = rows();
    assert_eq!(rows.len(), 174);
    let t = table();
    let mut errors: [Vec<(f64, f64, f64)>; 5] = Default::default();
    for r in &rows {
        let got = t
            .times(r.delta, r.depth)
            .unwrap_or_else(|| panic!("no table times at {}°, {} km", r.delta, r.depth));
        let got = [got.p, got.pp, got.sp];
        for k in 0..3 {
            errors[k].push((got[k] - r.times[k], r.depth, r.delta));
        }
        for k in 1..3 {
            let ours = got[k] - got[0];
            let taup = r.times[k] - r.times[0];
            errors[2 + k].push((ours - taup, r.depth, r.delta));
        }
    }
    let labels = ["P", "pP", "sP", "pP - P", "sP - P"];
    let bounds = [
        (0.005, 0.012),
        (0.005, 0.012),
        (0.005, 0.012),
        (0.005, 0.015),
        (0.005, 0.015),
    ];
    for (k, e) in errors.iter().enumerate() {
        let (mean, max, at) = stats(e);
        eprintln!(
            "{}: {} points, mean |error| {mean:.4} s, max {max:.4} s at {} km {}°",
            labels[k],
            e.len(),
            at.0,
            at.1
        );
        assert_eq!(e.len(), 174);
        assert!(
            mean <= bounds[k].0 && max <= bounds[k].1,
            "{}: mean {mean:.4} s, max {max:.4} s at {at:?}",
            labels[k]
        );
    }
}

/// From the surface the three phases are the same ray; in the top layer
/// (5.8 and 3.46 km/s down to 20 km) the delays are the classic
/// `pP − P = 2·z·η_P` and `sP − P = z·(η_P + η_S)`, `η = √(1/v² − u²)` the
/// vertical slowness for the P ray's horizontal slowness `u`, never more
/// than with vertical rays (`η ≤ 1/v`), and they shrink to 0 with the
/// depth.
#[test]
fn delays_vanish_with_the_depth() {
    let t = table();
    let (vp, vs) = (5.8, 3.46);
    for i in 0..171 {
        let d = 15.0 + 0.5 * i as f64;
        assert_eq!(t.delays(d, 0.0), Some((0.0, 0.0)), "{d}°");
        let mut last = (0.0, 0.0);
        for z in [2.0, 4.0, 6.0, 10.0, 14.0, 18.0] {
            let (dpp, dsp) = t.delays(d, z).unwrap();
            assert!(dpp > last.0 && dsp > last.1, "{d}° {z} km: {dpp} {dsp}");
            assert!(dpp <= 2.0 * z / vp + 0.01, "{d}° {z} km: pP − P {dpp}");
            assert!(
                dsp <= z * (1.0 / vp + 1.0 / vs) + 0.01,
                "{d}° {z} km: sP − P {dsp}"
            );
            last = (dpp, dsp);
        }
    }
    let mut worst = (0.0f64, 0.0f64);
    for i in 0..=120 {
        let d = 30.0 + 0.5 * i as f64;
        for z in [2.0, 4.0, 10.0, 18.0] {
            // u (s/km) from the P times' slope over 1° (s/deg, to s/rad)
            // at the source's radius.
            let slope = t.time(DepthPhase::P, d + 0.5, z).unwrap()
                - t.time(DepthPhase::P, d - 0.5, z).unwrap();
            let u = slope.to_degrees() / (6371.0 - z);
            let eta = |v: f64| (1.0 / (v * v) - u * u).sqrt();
            let (dpp, dsp) = t.delays(d, z).unwrap();
            worst.0 = worst.0.max((dpp - 2.0 * z * eta(vp)).abs());
            worst.1 = worst.1.max((dsp - z * (eta(vp) + eta(vs))).abs());
        }
    }
    // Measured 2026-12-22: 0.0102 s and 0.0096 s, the rounding of the
    // three times (and of the P slope u comes from).
    eprintln!(
        "top-layer formula: pP − P within {:.4} s, sP − P within {:.4} s",
        worst.0, worst.1
    );
    assert!(worst.0 <= 0.015 && worst.1 <= 0.015, "{worst:?}");
}

/// pP − P and sP − P grow with the depth at every distance from 30° to 90°
/// (`d(pP − P)/dz = 2·η_P > 0`), and sP − P is the larger
/// (`η_S > η_P`) wherever both are.
#[test]
fn delays_grow_with_depth_and_sp_is_later() {
    let t = table();
    let depths = t.depths_km();
    for i in 0..=120 {
        let d = 30.0 + 0.5 * i as f64;
        let mut last: Option<(f64, f64)> = None;
        for &z in &depths {
            let Some((dpp, dsp)) = t.delays(d, z) else {
                // Only pP from the deepest sources before about 37°.
                assert!(z > 650.0 && d < 37.0, "no delays at {d}°, {z} km");
                continue;
            };
            if let Some((a, b)) = last {
                assert!(
                    dpp > a && dsp > b,
                    "{d}° {z} km: {dpp} after {a}, {dsp} after {b}"
                );
            }
            if z > 0.0 {
                assert!(dsp > dpp, "{d}° {z} km: sP − P {dsp} ≤ pP − P {dpp}");
            }
            last = Some((dpp, dsp));
        }
    }
    // Over the whole grid, wherever both phases are there.
    for k in 1..depths.len() {
        for i in 0..171 {
            let at = |p| t.node(p, i, k);
            if let (Some(p), Some(pp), Some(sp)) =
                (at(DepthPhase::P), at(DepthPhase::pP), at(DepthPhase::sP))
            {
                assert!(sp > pp && pp > p, "node {i}, {k}: {p} {pp} {sp}");
            }
        }
    }
}

/// The delays vary slowly with the distance from 30° to 90°: at every
/// depth they change by little from one 0.5° node to the next, and
/// smoothly.
#[test]
fn delays_vary_slowly_with_distance() {
    let t = table();
    // Per quantity (pP − P, sP − P): the largest change per 0.5° beyond the
    // rounding (0.02 s) relative to the delay, the largest second
    // difference, and where.
    let mut step = [(0.0f64, (0.0, 0.0)); 2];
    let mut bend = [(0.0f64, (0.0, 0.0)); 2];
    let mut ratio = (f64::INFINITY, 0.0f64);
    for &z in t.depths_km().iter().skip(1) {
        let delays: Vec<Option<(f64, f64)>> = (0..=120)
            .map(|i| t.delays(30.0 + 0.5 * i as f64, z))
            .collect();
        for (i, w) in delays.windows(3).enumerate() {
            let d = 30.5 + 0.5 * i as f64;
            let (Some(a), Some(b), Some(c)) = (w[0], w[1], w[2]) else {
                continue;
            };
            for (k, (x, y, w)) in [(a.0, b.0, c.0), (a.1, b.1, c.1)].into_iter().enumerate() {
                let rel = ((y - x).abs() - 0.02).max(0.0) / x;
                if rel > step[k].0 {
                    step[k] = (rel, (z, d));
                }
                let second = (w - 2.0 * y + x).abs();
                if second > bend[k].0 {
                    bend[k] = (second, (z, d));
                }
            }
        }
        if let (Some(a), Some(b)) = (delays[0], delays[120]) {
            ratio = (ratio.0.min(b.0 / a.0), ratio.1.max(b.0 / a.0));
        }
    }
    eprintln!(
        "change per 0.5° beyond 0.02 s, relative: pP − P {:?}, sP − P {:?}; second differences: {:?} {:?}; pP − P at 90° over 30°: {ratio:?}",
        step[0], step[1], bend[0], bend[1]
    );
    // Measured 2026-12-22: beyond the rounding, at most 0.45 % (pP − P, at
    // 698 km and 37°, where pP begins) and 0.16 % (sP − P) per 0.5°; the
    // second differences 0.04 s at most, the rounding alone; and from 30°
    // to 90° pP − P grows by 8–39 %.
    for k in 0..2 {
        assert!(step[k].0 <= 0.006, "{k}: {:?}", step[k]);
        assert!(bend[k].0 <= 0.045, "{k}: {:?}", bend[k]);
    }
    assert!(ratio.0 >= 1.05 && ratio.1 <= 1.45, "{ratio:?}");
}

/// Outside the grid, for NaN, and next to a blank node there is nothing;
/// a phase that is there still is where another is not.
#[test]
fn outside_the_grid_is_none() {
    let t = table();
    let deg = t.distances_deg();
    assert_eq!((deg[0], deg[deg.len() - 1]), (15.0, 100.0));
    assert_eq!(t.depth_range_km(), (0.0, 700.0));
    for (d, z) in [
        (14.99, 100.0),
        (100.01, 100.0),
        (50.0, -0.01),
        (50.0, 700.01),
        (f64::NAN, 100.0),
        (50.0, f64::NAN),
        (f64::INFINITY, 100.0),
    ] {
        assert_eq!(t.times(d, z), None, "{d}° {z} km");
        assert_eq!(t.delays(d, z), None, "{d}° {z} km");
        for p in DepthPhase::ALL {
            assert_eq!(t.time(p, d, z), None, "{p} {d}° {z} km");
        }
    }
    // The corners are in.
    for (d, z) in [(15.0, 0.0), (100.0, 0.0), (15.0, 700.0), (100.0, 700.0)] {
        assert!(t.time(DepthPhase::P, d, z).is_some(), "{d}° {z} km");
    }
    // pP does not reach 20° from 700 km; P and sP do.
    assert_eq!(t.time(DepthPhase::pP, 20.0, 700.0), None);
    assert_eq!(t.times(20.0, 700.0), None);
    assert_eq!(t.delays(20.0, 700.0), None);
    assert!(t.time(DepthPhase::P, 20.0, 700.0).is_some());
    assert!(t.time(DepthPhase::sP, 20.0, 700.0).is_some());
}

/// P and sP are everywhere; pP, once it reaches a distance from a source,
/// reaches every distance beyond it; and from the surface the three are
/// the same.
#[test]
fn where_the_phases_are() {
    let t = table();
    let (nd, nz) = (t.distances_deg().len(), t.depths_km().len());
    assert_eq!((nd, nz), (171, 351));
    let mut blank = 0;
    for k in 0..nz {
        let mut reached = false;
        for i in 0..nd {
            assert!(t.node(DepthPhase::P, i, k).is_some(), "P at {i}, {k}");
            assert!(t.node(DepthPhase::sP, i, k).is_some(), "sP at {i}, {k}");
            match t.node(DepthPhase::pP, i, k) {
                Some(_) => reached = true,
                None => {
                    assert!(!reached, "pP gap at node {i}, {k}");
                    blank += 1;
                }
            }
            if k == 0 {
                let p = t.node(DepthPhase::P, i, 0);
                assert_eq!(t.node(DepthPhase::pP, i, 0), p);
                assert_eq!(t.node(DepthPhase::sP, i, 0), p);
            }
        }
        assert!(reached, "no pP from depth node {k}");
    }
    assert_eq!(blank, 3923);
}

/// The table comes from the catalogue: its role's model, loaded through
/// its kind, the same from every path, cached, and the file's numbers as
/// written.
#[test]
fn the_table_round_trips_through_the_catalogue() {
    let entry = Catalog::bundled()
        .with_role(Role::DepthPhases)
        .expect("a depth-phase table");
    assert_eq!(entry.id, "ak135_depth_phases");
    assert_eq!(
        (entry.kind, entry.scope),
        (Kind::DepthPhaseTable, Scope::Global)
    );
    assert_eq!(Catalog::load(dir()).unwrap().get(&entry.id), Some(entry));
    let path = entry.path(dir());
    let model = BundledModel::with_role(Role::DepthPhases);
    let loaded = model.load_depth_phases(dir()).unwrap();
    let bundled = table();
    assert!(*bundled == loaded);
    assert!(loaded == entry.load_depth_phases(dir()).unwrap());
    assert!(loaded == DepthPhaseTable::load(&path).unwrap());
    assert!(Arc::ptr_eq(&bundled, &table()), "read once");
    assert_eq!(loaded.name(), entry.name);
    // Not a velocity model: no first-arrival table, no 1-D model.
    assert!(model.load_table(dir()).is_err() && model.load_layered(dir()).is_err());
    // The nodes are the file's numbers.
    let text = String::from_utf8(gz::decompress(&std::fs::read(&path).unwrap()).unwrap()).unwrap();
    let depths = loaded.depths_km();
    let mut rows = 0;
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let mut f = line.split_whitespace();
        let phase = match f.next() {
            Some("P") => DepthPhase::P,
            Some("pP") => DepthPhase::pP,
            Some("sP") => DepthPhase::sP,
            _ => continue,
        };
        let z: f64 = f.next().unwrap().parse().unwrap();
        let k = depths.iter().position(|&d| d == z).unwrap();
        for (i, v) in f.enumerate() {
            let want = (v != "-").then(|| v.parse::<f64>().unwrap());
            assert_eq!(loaded.node(phase, i, k), want, "{phase} {z} km, node {i}");
        }
        rows += 1;
    }
    assert_eq!(rows, 3 * 351);
}
