//! The 3-D model, the fast-marching solver, per-station tables and their
//! cache: analytic expectations, invariants and malformed input.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use approx::assert_abs_diff_eq;
use qn_core::Phase;
use qn_velocity::tt3d::{
    BuildParams, Domain, MarchGrid, Station3D, TableCache, TableSet, VelocityGrid, build_station,
    load_station_tables, march, save_station_tables, station_tables_from_bytes,
};
use qn_velocity::{Layer, LayeredModel, VelocityError};

const H14: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/traveltime/regional/taiwan/tw_ps_h14.bin.gz"
);
const H14_1D: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/traveltime/regional/taiwan/taiwan_h14_1d.vel.gz"
);

fn h14() -> VelocityGrid {
    VelocityGrid::load(H14).unwrap()
}

/// A unique scratch directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "qn-velocity-{tag}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn small() -> (Station3D, BuildParams) {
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

// ---- VelocityGrid ----

#[test]
fn bundled_h14_model() {
    let m = h14();
    assert_eq!(m.name(), "TW-PS-H14");
    assert_eq!(
        (m.lon().len(), m.lat().len(), m.depth().len()),
        (76, 61, 27)
    );
    assert_eq!((m.lon()[0], m.lat()[0], m.depth()[0]), (119.0, 21.3, -5.0));
    assert_eq!(
        (*m.lon().last().unwrap(), *m.depth().last().unwrap()),
        (125.0, 300.0)
    );
    // At nodes (at or below sea level), the stored values (Vs capped at Vp/1.4).
    for (i, j, k) in [(10, 20, 3), (40, 30, 8), (75, 60, 26), (0, 0, 1)] {
        let (vp, vs) = m.node(i, j, k).unwrap();
        let (a, b) = m.at(m.lat()[j], m.lon()[i], m.depth()[k]);
        assert_eq!(a, f64::from(vp));
        assert_eq!(b, f64::from(vs).min(f64::from(vp) / 1.4));
    }
    assert_eq!(m.node(76, 0, 0), None);
    // Vs never exceeds Vp/1.4 anywhere.
    for k in 0..27 {
        let (vp, vs) = m.at(23.5, 121.0, m.depth()[k]);
        assert!(vs <= vp / 1.4 + 1e-12);
    }
}

fn synthetic() -> VelocityGrid {
    // Vp linear in lon, lat and depth; Vs = Vp / 1.8.
    let (lon, lat, depth) = (
        vec![120.0, 121.0, 122.0],
        vec![23.0, 24.0],
        vec![-2.0, 0.0, 10.0, 30.0],
    );
    let f = |lo: f64, la: f64, d: f64| 5.0 + 0.5 * (lo - 120.0) + 0.25 * (la - 23.0) + 0.1 * d;
    let (mut vp, mut vs) = (Vec::new(), Vec::new());
    for &d in &depth {
        for &la in &lat {
            for &lo in &lon {
                let v = f(lo, la, d);
                vp.push(v as f32);
                vs.push((v / 1.8) as f32);
            }
        }
    }
    VelocityGrid::new("synthetic", lon, lat, depth, vp, vs).unwrap()
}

#[test]
fn grid_interpolation_clamping_and_surface_rules() {
    let m = synthetic();
    let f = |lo: f64, la: f64, d: f64| 5.0 + 0.5 * (lo - 120.0) + 0.25 * (la - 23.0) + 0.1 * d;
    // Linear fields are reproduced inside the box (values stored as f32).
    for (la, lo, d) in [(23.5, 120.5, 5.0), (23.1, 121.7, 22.0), (23.9, 120.2, 0.0)] {
        let (vp, vs) = m.at(la, lo, d);
        assert_abs_diff_eq!(vp, f(lo, la, d), epsilon = 1e-5);
        assert_abs_diff_eq!(vs, f(lo, la, d) / 1.8, epsilon = 1e-5);
    }
    // Outside the box: the nearest edge column; below the deepest level, that level.
    assert_eq!(m.at(25.0, 125.0, 50.0), m.at(24.0, 122.0, 30.0));
    assert_eq!(m.at(20.0, 110.0, 10.0), m.at(23.0, 120.0, 10.0));
    // Above sea level no faster than at sea level (here the grid is faster at
    // -2 km than... no: it is slower, so the interpolated value stands).
    let (vp, _) = m.at(23.5, 121.0, -1.0);
    assert_abs_diff_eq!(vp, f(121.0, 23.5, -1.0), epsilon = 1e-5);
    // A model faster in the air is capped at its sea-level value.
    let fast_air = VelocityGrid::new(
        "air",
        vec![0.0, 1.0],
        vec![0.0, 1.0],
        vec![-2.0, 0.0, 5.0],
        vec![9.0, 9.0, 9.0, 9.0, 5.0, 5.0, 5.0, 5.0, 6.0, 6.0, 6.0, 6.0],
        vec![6.0, 6.0, 6.0, 6.0, 2.0, 2.0, 2.0, 2.0, 3.0, 3.0, 3.0, 3.0],
    )
    .unwrap();
    assert_eq!(fast_air.at(0.5, 0.5, -1.0), (5.0, 2.0));
    // Vp/Vs below 1.4 is capped.
    let low_ratio = VelocityGrid::new(
        "r",
        vec![0.0, 1.0],
        vec![0.0, 1.0],
        vec![0.0, 1.0],
        vec![5.0; 8],
        vec![4.5; 8],
    )
    .unwrap();
    assert_eq!(low_ratio.at(0.5, 0.5, 0.5), (5.0, 5.0 / 1.4));
}

fn twh14_bytes(header: &str, values: &[f32]) -> Vec<u8> {
    let mut b = b"TWH14\x00\x00\x01".to_vec();
    b.extend_from_slice(&(header.len() as u32).to_le_bytes());
    b.extend_from_slice(header.as_bytes());
    for v in values {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b
}

#[test]
fn twh14_parsing_and_malformed_files() {
    let p = Path::new("mem.bin");
    let vals: Vec<f32> = [5.0; 8].into_iter().chain([3.0; 8]).collect();
    // Keys are matched case-insensitively, as Go's encoding/json does.
    let ok = r#"{"MODEL":"m","Lon":[0,1],"lat":[0,1],"DEPTH":[0,1],"extra":1}"#;
    let m = VelocityGrid::from_bytes(p, &twh14_bytes(ok, &vals)).unwrap();
    assert_eq!(m.name(), "m");
    assert_eq!(m.at(0.5, 0.5, 0.5), (5.0, 3.0));
    let no_name = r#"{"lon":[0,1],"lat":[0,1],"depth":[0,1]}"#;
    assert_eq!(
        VelocityGrid::from_bytes(p, &twh14_bytes(no_name, &vals))
            .unwrap()
            .name(),
        ""
    );

    let bad = |b: Vec<u8>| {
        matches!(
            VelocityGrid::from_bytes(p, &b),
            Err(VelocityError::BadFile { .. })
        )
    };
    assert!(bad(b"TWH1".to_vec()), "short");
    let mut magic = twh14_bytes(ok, &vals);
    magic[0] = b'X';
    assert!(bad(magic), "magic");
    let mut trunc = twh14_bytes(ok, &vals);
    trunc[8..12].copy_from_slice(&10_000u32.to_le_bytes());
    assert!(bad(trunc), "truncated header");
    let mut huge = twh14_bytes(ok, &vals);
    huge[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(bad(huge), "absurd header length");
    assert!(bad(twh14_bytes("{not json", &vals)), "bad JSON");
    assert!(bad(twh14_bytes("[1,2]", &vals)), "not an object");
    assert!(bad(twh14_bytes(ok, &vals[..15])), "short body");
    assert!(
        bad(twh14_bytes(ok, &[vals.clone(), vec![1.0]].concat())),
        "long body"
    );
    assert!(
        bad(twh14_bytes(r#"{"lon":[0,1],"lat":[0,1]}"#, &vals)),
        "missing axis"
    );
    assert!(
        bad(twh14_bytes(
            r#"{"lon":[0,1],"lat":[0,"x"],"depth":[0,1]}"#,
            &vals
        )),
        "non-number"
    );
    assert!(
        bad(twh14_bytes(
            r#"{"lon":[0],"lat":[0,1,2,3],"depth":[0,1]}"#,
            &vals
        )),
        "1-node axis"
    );
    assert!(
        bad(twh14_bytes(
            r#"{"lon":[1,0],"lat":[0,1],"depth":[0,1]}"#,
            &vals
        )),
        "decreasing axis"
    );
    assert!(
        bad(twh14_bytes(r#"{"lon":[],"lat":[],"depth":[]}"#, &[])),
        "empty"
    );
    let mut zero = vals.clone();
    zero[3] = 0.0;
    assert!(bad(twh14_bytes(ok, &zero)), "zero velocity");
    let mut nan = vals.clone();
    nan[12] = f32::NAN;
    assert!(bad(twh14_bytes(ok, &nan)), "NaN velocity");
    assert!(matches!(
        VelocityGrid::load("/nonexistent/x.bin"),
        Err(VelocityError::Io { .. })
    ));
    assert!(matches!(
        VelocityGrid::new(
            "x",
            vec![0.0, 1.0],
            vec![0.0, 1.0],
            vec![0.0],
            vec![1.0; 4],
            vec![0.5; 4]
        ),
        Err(VelocityError::InvalidModel(_))
    ));
    assert!(matches!(
        VelocityGrid::new(
            "x",
            vec![0.0, 1.0],
            vec![0.0, 1.0],
            vec![0.0, 1.0],
            vec![1.0; 7],
            vec![0.5; 8]
        ),
        Err(VelocityError::InvalidModel(_))
    ));
}

// ---- march ----

fn levels(max: f64) -> Vec<f64> {
    // gdms-eq's march_test.go levels.
    let mut z = Vec::new();
    let mut v = 0.0;
    while v <= max + 1e-9 {
        z.push(v);
        v += if v < 4.0 {
            0.5
        } else if v < 20.0 {
            1.0
        } else if v < 60.0 {
            2.0
        } else {
            4.0
        };
    }
    z
}

fn fill(g: &MarchGrid, v: impl Fn(f64) -> f64) -> Vec<f32> {
    let mut s = vec![0f32; g.size()];
    for (k, &z) in g.z.iter().enumerate() {
        for j in 0..g.ny {
            for i in 0..g.nx {
                s[g.index(i, j, k)] = (1.0 / v(z)) as f32;
            }
        }
    }
    s
}

/// A uniform medium is solved exactly: the factored form's τ is 1 everywhere.
#[test]
fn march_uniform_medium_is_exact() {
    let g = MarchGrid {
        nx: 61,
        ny: 41,
        x0: -40.0,
        y0: -40.0,
        h: 2.0,
        z: levels(60.0),
    };
    let s = fill(&g, |_| 6.0);
    let tt = march(&g, &s, 0.0, 0.0, 0.0).unwrap();
    let mut worst = 0.0f64;
    for (k, &z) in g.z.iter().enumerate() {
        for j in 0..g.ny {
            for i in 0..g.nx {
                let (x, y) = (g.x0 + i as f64 * g.h, g.y0 + j as f64 * g.h);
                let want = (x * x + y * y + z * z).sqrt() / 6.0;
                worst = worst.max((f64::from(tt[g.index(i, j, k)]) - want).abs());
            }
        }
    }
    assert!(worst <= 1e-4, "worst {worst:e}");
}

/// v = v₀ + g·z has the closed form T = acosh(1 + g²d²/(2v₁v₂))/g.
fn gradient_case(g: &MarchGrid, margin: usize) -> f64 {
    let (v0, gr) = (4.0, 0.04);
    let v = |z: f64| v0 + gr * z;
    let s = fill(g, v);
    let tt = march(g, &s, 0.0, 0.0, 0.0).unwrap();
    let mut worst = 0.0f64;
    for (k, &z) in g.z[..g.z.len() - margin].iter().enumerate() {
        for j in margin..g.ny - margin {
            for i in margin..g.nx - margin {
                let (x, y) = (g.x0 + i as f64 * g.h, g.y0 + j as f64 * g.h);
                let d2 = x * x + y * y + z * z;
                let want = (1.0 + gr * gr * d2 / (2.0 * v(z) * v(0.0))).acosh() / gr;
                worst = worst.max((f64::from(tt[g.index(i, j, k)]) - want).abs());
            }
        }
    }
    worst
}

#[test]
fn march_gradient_medium_small() {
    let g = MarchGrid {
        nx: 51,
        ny: 41,
        x0: -50.0,
        y0: -40.0,
        h: 2.0,
        z: levels(60.0),
    };
    let worst = gradient_case(&g, 3);
    assert!(worst <= 0.005, "worst {worst} s");
}

/// gdms-eq's `TestMarchGradient` grid (151 × 101 × 58). Slow in debug builds:
/// `cargo test -p qn-velocity --release --test tt3d -- --ignored march_gradient_medium_full`.
#[test]
#[ignore = "large grid; run in release"]
fn march_gradient_medium_full() {
    let g = MarchGrid {
        nx: 151,
        ny: 101,
        x0: -100.0,
        y0: -100.0,
        h: 2.0,
        z: levels(100.0),
    };
    let t0 = std::time::Instant::now();
    let worst = gradient_case(&g, 3);
    eprintln!(
        "{} nodes in {:?}, worst {worst:.4} s",
        g.size(),
        t0.elapsed()
    );
    assert!(worst <= 0.005, "worst {worst} s");
}

/// A flat two-layer medium against the 1-D model's direct and head waves.
#[test]
fn march_two_layers_against_the_1d_head_wave() {
    let g = MarchGrid {
        nx: 101,
        ny: 3,
        x0: 0.0,
        y0: -2.0,
        h: 2.0,
        z: (0..=40).map(f64::from).collect(),
    };
    let s = fill(&g, |z| if z < 20.0 { 6.0 } else { 8.0 });
    let tt = march(&g, &s, 0.0, 0.0, 10.0).unwrap();
    // On the grid the interface lies between the 6 km/s node at 19 km and
    // the 8 km/s node at 20 km.
    let one_d = LayeredModel::new(
        "2l",
        vec![Layer::new(0.0, 6.0, 3.5), Layer::new(19.5, 8.0, 4.6)],
    )
    .unwrap();
    let mut worst = 0.0f64;
    let mut heads = 0;
    for i in 5..g.nx {
        let x = i as f64 * g.h;
        let a = one_d.travel(Phase::P, x, 10.0, 0.0);
        heads += usize::from(a.head);
        let t = f64::from(tt[g.index(i, 1, 0)]);
        worst = worst.max((t - a.time).abs() / a.time);
    }
    assert!(heads > 40, "head waves first at {heads} receivers");
    assert!(worst <= 0.01, "worst relative error {worst}");
}

#[test]
fn march_reciprocity() {
    let g = MarchGrid {
        nx: 31,
        ny: 25,
        x0: -30.0,
        y0: -24.0,
        h: 2.0,
        z: levels(30.0),
    };
    let mut s = vec![0f32; g.size()];
    for (k, &z) in g.z.iter().enumerate() {
        for j in 0..g.ny {
            for i in 0..g.nx {
                let x = g.x0 + i as f64 * g.h;
                let v = 4.5 + 0.08 * z + 0.02 * x + if z > 12.0 { 0.8 } else { 0.0 };
                s[g.index(i, j, k)] = (1.0 / v) as f32;
            }
        }
    }
    let pts = [
        (-20.0, -10.0, 0.0),
        (16.0, 12.0, 8.0),
        (2.0, -20.0, 24.0),
        (-26.0, 18.0, 15.0),
    ];
    let at = |tt: &[f32], p: (f64, f64, f64)| {
        let i = ((p.0 - g.x0) / g.h) as usize;
        let j = ((p.1 - g.y0) / g.h) as usize;
        let k = g.z.iter().position(|&z| z == p.2).unwrap();
        f64::from(tt[g.index(i, j, k)])
    };
    let fields: Vec<Vec<f32>> = pts
        .iter()
        .map(|p| march(&g, &s, p.0, p.1, p.2).unwrap())
        .collect();
    for a in 0..pts.len() {
        for b in a + 1..pts.len() {
            let (ab, ba) = (at(&fields[a], pts[b]), at(&fields[b], pts[a]));
            assert!(
                (ab - ba).abs() <= 0.01 * ab.max(ba),
                "{a}->{b} {ab} vs {b}->{a} {ba}"
            );
        }
    }
}

#[test]
fn march_rejects_bad_input() {
    let g = MarchGrid {
        nx: 5,
        ny: 5,
        x0: 0.0,
        y0: 0.0,
        h: 1.0,
        z: vec![0.0, 1.0, 2.0],
    };
    let s = vec![0.2f32; g.size()];
    assert!(march(&g, &s, 2.0, 2.0, 1.0).is_ok());
    let err = |g: &MarchGrid, s: &[f32], x: f64, y: f64, z: f64| {
        matches!(march(g, s, x, y, z), Err(VelocityError::InvalidGrid(_)))
    };
    assert!(err(&g, &s[..10], 2.0, 2.0, 1.0), "slowness count");
    assert!(err(&g, &s, -3.0, 2.0, 1.0), "source west of the grid");
    assert!(err(&g, &s, 2.0, 7.0, 1.0), "source north of the grid");
    assert!(err(&g, &s, f64::NAN, 2.0, 1.0), "NaN source");
    assert!(err(&g, &s, 2.0, 2.0, f64::INFINITY), "infinite depth");
    let mut g2 = g.clone();
    g2.nx = 1;
    assert!(err(&g2, &s[..15], 0.0, 0.0, 1.0), "one column");
    let mut g3 = g.clone();
    g3.z = vec![0.0, 2.0, 1.0];
    assert!(err(&g3, &s, 2.0, 2.0, 1.0), "levels not increasing");
    let mut g4 = g.clone();
    g4.h = 0.0;
    assert!(err(&g4, &s, 2.0, 2.0, 1.0), "zero spacing");
    let g5 = MarchGrid {
        nx: 50_000,
        ny: 50_000,
        x0: 0.0,
        y0: 0.0,
        h: 1.0,
        z: vec![0.0, 1.0],
    };
    assert!(g5.validate().is_err(), "too many nodes");
    // The source moves to its nearest node: on it, T is 0.
    let tt = march(&g, &s, 2.2, 1.9, 1.2).unwrap();
    assert_eq!(tt[g.index(2, 2, 1)], 0.0);
    assert_abs_diff_eq!(f64::from(tt[g.index(4, 2, 1)]), 2.0 * 0.2, epsilon = 1e-6);
}

// ---- per-station tables ----

#[test]
fn small_domain_tables_against_the_1d_model() {
    let m = h14();
    let vm = LayeredModel::load_vel(H14_1D).unwrap();
    let (st, params) = small();
    let t = build_station(&m, &st, &params).unwrap();
    assert_eq!(t.station, st);
    assert_eq!(t.p.dims(), t.s.dims());
    assert_eq!(t.p.spacing(), 4.0);
    assert_abs_diff_eq!(t.p.centre().0, 23.7876, epsilon = 1e-12);
    let d = t.p.depths();
    assert!(
        (d[0] - -4.0).abs() < 1e-9 && (d[d.len() - 1] - 40.0).abs() < 1e-9,
        "{d:?}"
    );
    assert!(t.memory_bytes() > 0);
    let mut n = 0;
    for (az, dist, depth) in [
        (0.0, 5.0, 10.0),
        (90.0, 20.0, 10.0),
        (180.0, 25.0, 15.0),
        (270.0, 15.0, 30.0),
        (45.0, 30.0, 5.0),
    ] {
        let (lat, lon) = qn_core::geo::destination(st.lat, st.lon, az, dist);
        let tp = t.time(Phase::P, lat, lon, depth).unwrap();
        let ts = t.time(Phase::S, lat, lon, depth).unwrap();
        let p1 = vm.travel(Phase::P, dist, depth, st.elev_km).time;
        let s1 = vm.travel(Phase::S, dist, depth, st.elev_km).time;
        assert!(
            (tp - p1).abs() <= 0.1 * p1 + 1.0,
            "P az {az} dist {dist}: 3-D {tp} 1-D {p1}"
        );
        assert!(
            (ts - s1).abs() <= 0.1 * s1 + 1.5,
            "S az {az} dist {dist}: 3-D {ts} 1-D {s1}"
        );
        n += 1;
    }
    assert_eq!(n, 5);
    // At the station itself the time is ~0; outside the table there is none.
    assert!(t.time(Phase::P, st.lat, st.lon, -st.elev_km).unwrap().abs() < 0.01);
    assert_eq!(t.time(Phase::P, 25.0, 121.0, 10.0), None);
    assert_eq!(t.time(Phase::S, st.lat, st.lon, 60.0), None);
    assert_eq!(t.time(Phase::S, st.lat, st.lon, -5.0), None);
}

/// A model so slow that travel times overflow the stored `i16` range.
fn slow_model() -> VelocityGrid {
    VelocityGrid::new(
        "slow",
        vec![120.0, 122.0],
        vec![23.0, 24.5],
        vec![-5.0, 50.0],
        vec![0.2; 8],
        vec![0.1; 8],
    )
    .unwrap()
}

#[test]
fn build_errors() {
    let m = synthetic();
    let (_, params) = small();
    match build_station(
        &slow_model(),
        &Station3D::new("SLOW", 23.7, 121.0, 0.0),
        &params,
    ) {
        Err(VelocityError::Build { station, msg }) => {
            assert_eq!(station, "SLOW");
            assert!(msg.contains("outside the stored range"), "{msg}");
        }
        other => panic!("{other:?}"),
    }
    // gdms-eq's "elevation outside the grid" check cannot fire: the
    // station's own level is always inserted. A high station just extends
    // the grid upward.
    let high = build_station(&m, &Station3D::new("HIGH", 23.5, 121.0, 10.0), &params).unwrap();
    assert!((high.p.depths()[0] - -4.0).abs() < 1e-9);
    assert!(high.p.time(23.5, 121.0, -4.0).is_some());
    let mut bad = params;
    bad.domain.lon_max = bad.domain.lon_min;
    assert!(matches!(
        build_station(&m, &Station3D::new("A", 23.5, 121.0, 0.0), &bad),
        Err(VelocityError::InvalidGrid(_))
    ));
    let nan = Station3D::new("N", f64::NAN, 121.0, 0.0);
    assert!(matches!(
        build_station(&m, &nan, &params),
        Err(VelocityError::Build { .. })
    ));
}

#[test]
fn table_set_lookup() {
    let m = h14();
    let (st, params) = small();
    let t = Arc::new(build_station(&m, &st, &params).unwrap());
    let mut set = TableSet::new("TW-PS-H14");
    assert!(set.is_empty());
    set.insert("SSLB", t.clone());
    assert_eq!(set.len(), 1);
    assert_eq!(set.model(), "TW-PS-H14");
    assert!(set.has("SSLB") && !set.has("TW.SSLB"));
    assert!(set.get("SSLB").is_some());
    assert!(
        set.lookup("TW.SSLB").is_some(),
        "NET.STA falls back to the bare code"
    );
    assert!(set.lookup("TW.SSLB.10.HHZ").is_some());
    assert!(set.lookup("XX").is_none());
    assert_eq!(set.codes().collect::<Vec<_>>(), vec!["SSLB"]);
    let want = t.time(Phase::S, 23.7, 121.0, 12.0);
    assert!(want.is_some());
    assert_eq!(set.time("TW.SSLB", Phase::S, 23.7, 121.0, 12.0), want);
    assert_eq!(set.time("NOPE", Phase::S, 23.7, 121.0, 12.0), None);
}

// ---- files and cache ----

#[test]
fn table_file_round_trip() {
    let m = h14();
    let (st, params) = small();
    let t = build_station(&m, &st, &params).unwrap();
    let dir = TempDir::new("rt");
    let path = dir.0.join("SSLB.tt3d");
    save_station_tables(&path, m.name(), &params, &t).unwrap();
    assert!(!dir.0.join("SSLB.tt3d.tmp").exists());
    let (h, back) = load_station_tables(&path).unwrap();
    assert_eq!(h.version, 1);
    assert_eq!(h.model, "TW-PS-H14");
    assert_eq!(h.domain, params.domain);
    assert_eq!(h.station, st);
    assert_eq!(
        h.march_h, None,
        "default spacing writes gdms-eq's exact header fields"
    );
    assert_eq!(h.march_h(), 2.0);
    assert_eq!(back.p.deviations(), t.p.deviations());
    assert_eq!(back.s.deviations(), t.s.deviations());
    assert_eq!(back.p.dims(), t.p.dims());
    // Read in place: the file's values take no memory of the process.
    assert_eq!(back.mapped_bytes(), t.memory_bytes() - back.memory_bytes());
    assert!(back.memory_bytes() < 4096 && t.mapped_bytes() == 0);
    let copied = station_tables_from_bytes(&path, &std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(copied.1, back);
    // Another file renamed over the mapped one leaves its values as they were.
    let moved = Station3D {
        lat: st.lat + 0.1,
        ..st.clone()
    };
    let other = build_station(&m, &moved, &params).unwrap();
    save_station_tables(&path, m.name(), &params, &other).unwrap();
    assert_eq!(back.p.deviations(), t.p.deviations());
    let replaced = load_station_tables(&path).unwrap().1;
    assert_eq!(replaced.p.deviations(), other.p.deviations());
    for (lat, lon, d) in [
        (23.6, 120.9, 10.0),
        (23.9, 121.1, 30.0),
        (23.79, 120.95, 0.0),
    ] {
        for ph in [Phase::P, Phase::S] {
            let (a, b) = (
                t.time(ph, lat, lon, d).unwrap(),
                back.time(ph, lat, lon, d).unwrap(),
            );
            // The frame's centre goes through degrees in the header.
            assert_abs_diff_eq!(a, b, epsilon = 1e-12);
        }
    }
    // A non-default spacing is recorded.
    let p2 = BuildParams {
        march_h: 3.0,
        ..params
    };
    save_station_tables(&path, m.name(), &p2, &t).unwrap();
    assert_eq!(load_station_tables(&path).unwrap().0.march_h, Some(3.0));
    // Missing directory → I/O error.
    assert!(matches!(
        save_station_tables(&dir.0.join("no/such/dir/x.tt3d"), m.name(), &params, &t),
        Err(VelocityError::Io { .. })
    ));
}

#[test]
fn malformed_table_files() {
    let m = h14();
    let (st, params) = small();
    let t = build_station(&m, &st, &params).unwrap();
    let dir = TempDir::new("bad");
    let path = dir.0.join("SSLB.tt3d");
    save_station_tables(&path, m.name(), &params, &t).unwrap();
    let good = std::fs::read(&path).unwrap();
    let p = Path::new("x.tt3d");
    assert!(station_tables_from_bytes(p, &good).is_ok());
    let bad = |b: &[u8]| {
        matches!(
            station_tables_from_bytes(p, b),
            Err(VelocityError::BadFile { .. })
        )
    };
    assert!(bad(&good[..7]), "short");
    let mut magic = good.clone();
    magic[7] = 1;
    assert!(bad(&magic), "magic version byte");
    assert!(bad(&good[..good.len() - 1]), "truncated body");
    assert!(bad(&[good.clone(), vec![0, 0]].concat()), "extra body");
    let hlen = u32::from_le_bytes([good[8], good[9], good[10], good[11]]) as usize;
    assert!(bad(&good[..12 + hlen / 2]), "truncated header");
    let mut huge = good.clone();
    huge[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(bad(&huge), "absurd header length");
    let header = std::str::from_utf8(&good[12..12 + hlen])
        .unwrap()
        .to_owned();
    let with = |h: &str| {
        let mut b = good[..8].to_vec();
        b.extend_from_slice(&(h.len() as u32).to_le_bytes());
        b.extend_from_slice(h.as_bytes());
        b.extend_from_slice(&good[12 + hlen..]);
        b
    };
    assert!(!bad(&with(&header)), "rebuilt file is fine");
    assert!(bad(&with("{oops")), "bad JSON");
    assert!(
        bad(&with(&header.replacen(
            "\"NX\":",
            "\"NX\":99999999999,\"X\":",
            1
        ))),
        "absurd NX"
    );
    assert!(
        bad(&with(&header.replacen("\"NX\":", "\"NX\":1,\"X\":", 1))),
        "one column"
    );
    assert!(
        bad(&with(&header.replacen("\"H\":", "\"H\":-4,\"X\":", 1))),
        "negative spacing"
    );
    assert!(
        bad(&with(&header.replacen(
            "\"Version\":1",
            "\"Version\":\"one\"",
            1
        ))),
        "wrong type"
    );
    let reversed = {
        let v: serde_json::Value = serde_json::from_str(&header).unwrap();
        let mut v = v;
        let z = v["P"]["Z"].as_array_mut().unwrap();
        z.reverse();
        serde_json::to_string(&v).unwrap()
    };
    assert!(bad(&with(&reversed)), "levels decreasing");
    assert!(matches!(
        load_station_tables(&dir.0.join("missing.tt3d")),
        Err(VelocityError::Io { .. })
    ));
    let empty = dir.0.join("empty.tt3d");
    std::fs::write(&empty, b"").unwrap();
    assert!(matches!(
        load_station_tables(&empty),
        Err(VelocityError::BadFile { .. })
    ));
}

#[test]
fn cache_builds_loads_and_rebuilds() {
    let m = Arc::new(h14());
    let (st, params) = small();
    let dir = TempDir::new("cache");
    let c1 = TableCache::new(&dir.0, m.clone(), params).with_workers(2);
    assert_eq!(c1.dir(), dir.0.as_path());
    assert_eq!(c1.params(), &params);
    let far = Station3D::new("FAR", 10.0, 100.0, 0.0);
    let weird = Station3D::new("../EVIL", 23.7, 121.0, 0.0);
    let s1 = c1.ensure(&[st.clone(), far.clone(), weird]);
    assert!(s1.has("SSLB"));
    assert!(!s1.has("FAR"), "outside the domain → 1-D");
    assert!(!s1.has("../EVIL"));
    assert_eq!(s1.len(), 1);
    assert!(c1.path_for("SSLB").exists());
    assert!(!dir.0.join("FAR.tt3d").exists());
    assert_eq!(c1.builds(), 1, "only SSLB was built");
    let (held, mapped) = s1.bytes();
    assert!(
        held < 4096 && mapped > 16 * held,
        "just built, read from its file"
    );
    // A second ensure on the same cache is a no-op.
    assert_eq!(c1.ensure(std::slice::from_ref(&st)).len(), 1);
    assert_eq!(c1.builds(), 1);

    // A new cache on the same directory loads the file instead of building:
    // prove it by planting a file whose tables differ from a fresh build.
    let (h, mut planted) = load_station_tables(&c1.path_for("SSLB")).unwrap();
    assert_eq!(h.station, st);
    planted.p = planted.s.clone();
    save_station_tables(&c1.path_for("SSLB"), m.name(), &params, &planted).unwrap();
    let c2 = TableCache::new(&dir.0, m.clone(), params);
    let s2 = c2.ensure(std::slice::from_ref(&st));
    assert_eq!(c2.builds(), 0, "a load is not a build");
    let q = (23.6, 120.9, 10.0);
    assert_eq!(
        s2.time("SSLB", Phase::P, q.0, q.1, q.2),
        planted.s.time(q.0, q.1, q.2),
        "loaded, not built"
    );

    // A moved station is rebuilt (and the file replaced).
    let mut moved = st.clone();
    moved.lat += 0.01;
    let c3 = TableCache::new(&dir.0, m.clone(), params);
    let s3 = c3.ensure(&[moved.clone()]);
    assert_eq!(s3.get("SSLB").unwrap().station, moved);
    assert_eq!(
        load_station_tables(&c3.path_for("SSLB")).unwrap().0.station,
        moved
    );

    // The same cache instance also rebuilds a station that moves mid-session.
    let mut moved_again = moved.clone();
    moved_again.lon += 0.01;
    let s3b = c3.ensure(std::slice::from_ref(&moved_again));
    assert_eq!(s3b.get("SSLB").unwrap().station, moved_again);
    assert_eq!(s3b.len(), 1);

    // Another spacing does not reuse the file.
    let c4 = TableCache::new(
        &dir.0,
        m.clone(),
        BuildParams {
            march_h: 4.0,
            ..params
        },
    );
    let s4 = c4.ensure(&[moved.clone()]);
    assert_eq!(s4.get("SSLB").unwrap().p.spacing(), 8.0);
}

#[test]
fn cache_remembers_failed_builds() {
    let slow = Arc::new(slow_model());
    let (good_st, params) = small();
    let dir = TempDir::new("fail");
    let c = TableCache::new(&dir.0, slow.clone(), params).with_workers(1);
    let st = Station3D::new("SLOW", 23.7, 121.0, 0.0);
    assert!(!c.forget_failure("SLOW"), "nothing failed yet");
    assert!(!c.ensure(std::slice::from_ref(&st)).has("SLOW"));
    assert!(!c.path_for("SLOW").exists());
    assert_eq!(c.builds(), 1, "a failed build counts");
    assert!(!c.ensure(std::slice::from_ref(&st)).has("SLOW"));
    assert_eq!(c.builds(), 1, "not retried while the station is unchanged");
    // Once its failure is forgotten, the next ensure tries it again.
    assert!(c.forget_failure("SLOW"));
    assert!(!c.forget_failure("SLOW"));
    assert!(!c.ensure(std::slice::from_ref(&st)).has("SLOW"));
    assert_eq!(c.builds(), 2);
    // Plant a valid file for the station: the cache that saw the failure
    // does not retry it while the station is unchanged, a fresh one loads it.
    let t = build_station(&h14(), &good_st, &params).unwrap();
    let planted = qn_velocity::StationTables {
        station: st.clone(),
        ..t
    };
    save_station_tables(&c.path_for("SLOW"), slow.name(), &params, &planted).unwrap();
    assert!(!c.ensure(std::slice::from_ref(&st)).has("SLOW"));
    assert!(
        TableCache::new(&dir.0, slow.clone(), params)
            .ensure(std::slice::from_ref(&st))
            .has("SLOW")
    );
    // A moved station is tried again (and fails again: no file, no tables).
    let moved = Station3D { lat: 23.71, ..st };
    assert!(!c.ensure(&[moved]).has("SLOW"));
}

/// One real station with gdms-eq's default domain: build time, grid size and
/// memory, and gdms-eq's `TestBuildAgainst1D` comparison. Run with
/// `cargo test -p qn-velocity --release --test tt3d -- --ignored --nocapture default_domain`.
#[test]
#[ignore = "builds a full-size table (~9 s in release, minutes in debug)"]
fn default_domain_build() {
    let m = h14();
    let vm = LayeredModel::load_vel(H14_1D).unwrap();
    let st = Station3D::new("SSLB", 23.7876, 120.9540, 0.45);
    let t0 = std::time::Instant::now();
    let t = build_station(&m, &st, &BuildParams::default()).unwrap();
    let (nx, ny, nz) = t.p.dims();
    eprintln!(
        "built in {:?}: lookup {nx}×{ny}×{nz} = {:.1} MB per phase (march grid {}×{}×~89 nodes)",
        t0.elapsed(),
        t.p.memory_bytes() as f64 / 1e6,
        2 * (nx - 1) + 1,
        2 * (ny - 1) + 1
    );
    for (az, dist, depth) in [
        (0.0, 5.0, 10.0),
        (90.0, 20.0, 10.0),
        (180.0, 50.0, 15.0),
        (270.0, 100.0, 10.0),
        (45.0, 150.0, 30.0),
        (135.0, 250.0, 20.0),
        (90.0, 60.0, 80.0),
    ] {
        let (lat, lon) = qn_core::geo::destination(st.lat, st.lon, az, dist);
        let tp = t.time(Phase::P, lat, lon, depth).unwrap();
        let ts = t.time(Phase::S, lat, lon, depth).unwrap();
        let d = qn_core::geo::distance_km(lat, lon, st.lat, st.lon);
        let p1 = vm.travel(Phase::P, d, depth, st.elev_km).time;
        let s1 = vm.travel(Phase::S, d, depth, st.elev_km).time;
        eprintln!(
            "az {az:3.0} {dist:5.0} km, depth {depth:3.0}: P 3-D {tp:6.2} 1-D {p1:6.2} ({:+.2})   S 3-D {ts:6.2} 1-D {s1:6.2} ({:+.2})",
            tp - p1,
            ts - s1
        );
        assert!((tp - p1).abs() <= 0.1 * p1 + 1.0 && (ts - s1).abs() <= 0.1 * s1 + 1.5);
    }
}
