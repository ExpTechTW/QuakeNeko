//! Parity with gdms-eq's Go `tt3d` (golden values in tests/fixtures, see the
//! README there for how they were produced).

use std::path::Path;

use qn_core::Phase;
use qn_velocity::tt3d::{
    BuildParams, Domain, MarchGrid, Station3D, VelocityGrid, build_station, load_station_tables,
    march,
};

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
const H14: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/traveltime/regional/taiwan/tw_ps_h14.bin.gz"
);

fn csv(name: &str) -> Vec<Vec<String>> {
    let text = std::fs::read_to_string(format!("{FIX}/{name}")).unwrap();
    text.lines()
        .skip(1)
        .map(|l| l.split(',').map(str::to_owned).collect())
        .collect()
}

fn num(s: &str) -> f64 {
    s.parse().unwrap()
}

/// The small setup the Go generator builds: SSLB on a 0.5° × 0.4° domain.
pub fn small_params() -> (Station3D, BuildParams) {
    let st = Station3D::new("SSLB", 23.7876, 120.9540, 0.45);
    let domain = Domain {
        lat_min: 23.5,
        lat_max: 24.0,
        lon_min: 120.8,
        lon_max: 121.2,
        max_depth: 40.0,
        margin: 10.0,
    };
    (
        st,
        BuildParams {
            domain,
            march_h: 2.0,
        },
    )
}

#[test]
fn march_matches_go() {
    let (nx, ny, x0, y0, h) = (13, 11, -10.0, -8.0, 1.5);
    let z = vec![0.0, 0.5, 1.2, 2.0, 3.0, 4.5, 6.0, 8.0, 11.0];
    let g = MarchGrid {
        nx,
        ny,
        x0,
        y0,
        h,
        z: z.clone(),
    };
    let mut s = vec![0f32; g.size()];
    for (k, &zz) in z.iter().enumerate() {
        for j in 0..ny {
            for i in 0..nx {
                let x = x0 + i as f64 * h;
                let mut v = 4.0 + 0.3 * zz + 0.05 * x;
                if zz > 3.5 {
                    v += 1.0;
                }
                s[g.index(i, j, k)] = (1.0 / v) as f32;
            }
        }
    }
    let rows = csv("march_golden.csv");
    let mut fields = Vec::new();
    for src in [(-2.5, -2.0, 2.0), (0.3, 0.1, 2.4)] {
        fields.push(march(&g, &s, src.0, src.1, src.2).unwrap());
    }
    let (mut worst, mut differ) = (0.0f64, 0);
    for r in &rows {
        // Go's node order: x fastest, levels slowest.
        let (c, i): (usize, usize) = (r[0].parse().unwrap(), r[1].parse().unwrap());
        let want: f32 = r[2].parse().unwrap();
        let got = fields[c][g.index(i % nx, i / nx % ny, i / (nx * ny))];
        let rel = if got == want {
            0.0
        } else {
            f64::from(((got - want) / want).abs())
        };
        worst = worst.max(rel);
        differ += usize::from(got.to_bits() != want.to_bits());
        assert!(rel <= 1e-6, "case {c} node {i}: rust {got} go {want}");
    }
    assert_eq!(rows.len(), 2 * g.size());
    // The golden field is bit-identical today; any change to the solver's
    // arithmetic or heap order shows up here before it reaches tolerance.
    assert_eq!(
        differ, 0,
        "march no longer bit-identical to the golden field"
    );
    eprintln!(
        "march: {} nodes, {differ} not bit-identical, max relative difference {worst:e}",
        rows.len()
    );
}

#[test]
fn h14_interpolation_matches_go() {
    let m = VelocityGrid::load(H14).unwrap();
    let rows = csv("h14_at_golden.csv");
    let mut worst = 0.0f64;
    for r in &rows {
        let (vp, vs) = m.at(num(&r[0]), num(&r[1]), num(&r[2]));
        let d = (vp - num(&r[3])).abs().max((vs - num(&r[4])).abs());
        assert!(d <= 1e-12, "{r:?}: rust {vp} {vs}");
        // Bit-identical today: pins the column interpolation's arithmetic.
        assert_eq!(
            (vp.to_bits(), vs.to_bits()),
            (num(&r[3]).to_bits(), num(&r[4]).to_bits()),
            "{r:?}: rust {vp} {vs}"
        );
        worst = worst.max(d);
    }
    assert_eq!(rows.len(), 109);
    eprintln!(
        "Model.At: {} points, max difference {worst:e} km/s",
        rows.len()
    );
}

#[test]
fn go_written_table_file_loads_and_gives_go_times() {
    let (h, t) = load_station_tables(Path::new(&format!("{FIX}/sslb_small.tt3d"))).unwrap();
    let (st, params) = small_params();
    assert_eq!(h.version, 1);
    assert_eq!(h.model, "TW-PS-H14");
    assert_eq!(h.station, st);
    assert_eq!(h.domain, params.domain);
    assert_eq!(h.march_h, None);
    let rows = csv("sslb_small_times.csv");
    let (mut worst, mut inside) = (0.0f64, 0);
    for r in &rows {
        let ph = if r[0] == "P" { Phase::P } else { Phase::S };
        let got = t.time(ph, num(&r[1]), num(&r[2]), num(&r[3]));
        match (got, r[4] == "1") {
            (Some(v), true) => {
                let d = (v - num(&r[5])).abs();
                assert!(d <= 1e-9, "{r:?}: rust {v}");
                worst = worst.max(d);
                inside += 1;
            }
            (None, false) => {}
            (g, _) => panic!("{r:?}: rust {g:?}"),
        }
    }
    assert_eq!(rows.len(), 400);
    assert!(inside > 150, "{inside} points inside");
    eprintln!(
        "Go table file: {inside} of {} lookups inside, max difference {worst:e} s",
        rows.len()
    );
}

#[test]
fn rust_build_matches_go_build() {
    let (_, go) = load_station_tables(Path::new(&format!("{FIX}/sslb_small.tt3d"))).unwrap();
    let m = VelocityGrid::load(H14).unwrap();
    let (st, params) = small_params();
    let ours = build_station(&m, &st, &params).unwrap();
    for (ph, a, b) in [("P", &ours.p, &go.p), ("S", &ours.s, &go.s)] {
        assert_eq!(a.dims(), b.dims(), "{ph}");
        assert_eq!(a.origin(), b.origin(), "{ph}");
        assert_eq!(a.spacing(), b.spacing(), "{ph}");
        for (za, zb) in a.depths().iter().zip(b.depths()) {
            assert!((za - zb).abs() <= 1e-12, "{ph}: levels {za} {zb}");
        }
        let (da, db) = (a.deviations(), b.deviations());
        let differ = da.iter().zip(&db).filter(|(x, y)| x != y).count();
        let worst = da
            .iter()
            .zip(&db)
            .map(|(x, y)| (i32::from(*x) - i32::from(*y)).abs())
            .max()
            .unwrap_or(0);
        eprintln!(
            "{ph}: {} stored values, {differ} differ from Go's, by at most {worst} × 2 ms",
            da.len()
        );
        assert!(
            worst <= 1 && differ * 1000 <= da.len(),
            "{ph}: {differ} differ, worst {worst}"
        );
    }
    // Times at the golden sample points agree within one storage unit.
    for r in csv("sslb_small_times.csv") {
        let ph = if r[0] == "P" { Phase::P } else { Phase::S };
        let got = ours.time(ph, num(&r[1]), num(&r[2]), num(&r[3]));
        assert_eq!(got.is_some(), r[4] == "1", "{r:?}");
        if let Some(v) = got {
            assert!((v - num(&r[5])).abs() <= 0.002 + 1e-9, "{r:?}: rust {v}");
        }
    }
}
