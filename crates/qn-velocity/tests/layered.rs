//! The 1-D layered model: analytic expectations, invariants, parsers and the
//! `TravelTimeModel` implementation.

use approx::assert_abs_diff_eq;
use qn_core::Phase;
use qn_core::geo::LocalProjection;
use qn_velocity::{
    Homogeneous, Layer, LayeredModel, Receiver, SWARM_DEFAULT_VPVS, Source, TravelTimeModel,
    VelocityError,
};

const TAIWAN_1D: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/traveltime/regional/taiwan/taiwan_1d.vel.gz"
);
const TAIWAN_H14: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/traveltime/regional/taiwan/taiwan_h14_1d.vel.gz"
);
const SWARM: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/traveltime/generic/swarm_default.txt.gz"
);

fn model(layers: &[(f64, f64, f64)]) -> LayeredModel {
    LayeredModel::new(
        "test",
        layers
            .iter()
            .map(|&(t, p, s)| Layer::new(t, p, s))
            .collect(),
    )
    .unwrap()
}

fn taiwan() -> LayeredModel {
    LayeredModel::load_vel(TAIWAN_1D).unwrap()
}

// ---- ports of gdms-eq velmodel_test.go ----

#[test]
fn half_space_is_a_straight_ray() {
    let m = model(&[(0.0, 6.0, 3.5)]);
    for (d, z) in [
        (0.0, 10.0),
        (30.0, 10.0),
        (100.0, 5.0),
        (5.0, 0.0),
        (250.0, 150.0),
    ] {
        let a = m.travel(Phase::P, d, z, 0.0);
        let r = f64::hypot(d, z);
        assert_abs_diff_eq!(a.time, r / 6.0, epsilon = 1e-6);
        assert!(!a.head);
        if r > 0.0 {
            assert_abs_diff_eq!(a.dtdd, d / r / 6.0, epsilon = 1e-6);
            assert_abs_diff_eq!(a.dtdz, z / r / 6.0, epsilon = 1e-6);
        }
    }
}

#[test]
fn head_wave_exact_and_direct_near() {
    let m = model(&[(0.0, 6.0, 3.5), (30.0, 8.0, 4.6)]);
    let eta = (1.0f64 / 36.0 - 1.0 / 64.0).sqrt();
    for d in [200.0, 300.0, 400.0] {
        let a = m.travel(Phase::P, d, 10.0, 0.0);
        assert!(a.head, "d={d}");
        assert_abs_diff_eq!(a.time, d / 8.0 + (30.0 + 20.0) * eta, epsilon = 1e-9);
        assert_abs_diff_eq!(a.dtdd, 1.0 / 8.0, epsilon = 1e-15);
        assert_abs_diff_eq!(a.dtdz, -eta, epsilon = 1e-15);
    }
    let a = m.travel(Phase::P, 20.0, 10.0, 0.0);
    assert!(!a.head);
    assert_abs_diff_eq!(a.time, f64::hypot(20.0, 10.0) / 6.0, epsilon = 1e-6);
}

#[test]
fn elevation_is_a_deeper_source_in_a_thicker_top_layer() {
    let m = model(&[(0.0, 6.0, 3.5)]);
    let a = m.travel(Phase::P, 40.0, 10.0, 2.0);
    assert_abs_diff_eq!(a.time, f64::hypot(40.0, 12.0) / 6.0, epsilon = 1e-6);
    // With layers: shifting the station up by e equals thickening layer 1 by e.
    let m2 = model(&[(0.0, 5.0, 3.0), (10.0, 6.5, 3.8), (30.0, 8.0, 4.6)]);
    let thick = model(&[(0.0, 5.0, 3.0), (10.7, 6.5, 3.8), (30.7, 8.0, 4.6)]);
    for d in [5.0, 50.0, 150.0] {
        let a = m2.travel(Phase::P, d, 12.0, 0.7);
        let b = thick.travel(Phase::P, d, 12.7, 0.0);
        assert_abs_diff_eq!(a.time, b.time, epsilon = 1e-9);
        assert_eq!(a.head, b.head);
    }
}

#[test]
fn derivatives_match_finite_differences() {
    let m = taiwan();
    let mut checked = 0;
    for ph in [Phase::P, Phase::S] {
        for d in [3.0, 15.0, 42.0, 90.0, 180.0, 320.0] {
            for z in [1.0, 7.3, 14.0, 27.0, 45.0, 95.0, 160.0] {
                let a = m.travel(ph, d, z, 0.4);
                let h = 1e-4;
                let side = [
                    m.travel(ph, d + h, z, 0.4),
                    m.travel(ph, d - h, z, 0.4),
                    m.travel(ph, d, z + h, 0.4),
                    m.travel(ph, d, z - h, 0.4),
                ];
                let dd = (side[0].time - side[1].time) / (2.0 * h);
                let dz = (side[2].time - side[3].time) / (2.0 * h);
                assert!(
                    (dd - a.dtdd).abs() <= 1e-4 && (dz - a.dtdz).abs() <= 1e-4,
                    "{ph:?} d={d} z={z}: analytic ({}, {}) fd ({dd}, {dz})",
                    a.dtdd,
                    a.dtdz
                );
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 84);
}

#[test]
fn surface_source() {
    let a = taiwan().travel(Phase::P, 10.0, 0.0, 0.0);
    assert_abs_diff_eq!(a.time, 10.0 / 4.4, epsilon = 1e-6);
    // The grazing ray leaves horizontally.
    assert_abs_diff_eq!(a.takeoff_deg, 90.0, epsilon = 1e-4);
}

// ---- analytic expectations ----

#[test]
fn crossover_distance_and_intercept_time() {
    // One 20 km layer at 6 km/s over 8 km/s, surface source and station.
    let (h, v1, v2) = (20.0, 6.0, 8.0);
    let m = model(&[(0.0, v1, 3.5), (h, v2, 4.6)]);
    let xc = 2.0 * h * ((v2 + v1) / (v2 - v1)).sqrt();
    let ti = 2.0 * h * (1.0 / (v1 * v1) - 1.0 / (v2 * v2)).sqrt();
    let near = m.travel(Phase::P, xc - 1.0, 0.0, 0.0);
    let far = m.travel(Phase::P, xc + 1.0, 0.0, 0.0);
    assert!(!near.head && far.head);
    assert_abs_diff_eq!(near.time, (xc - 1.0) / v1, epsilon = 1e-9);
    assert_abs_diff_eq!(far.time, (xc + 1.0) / v2 + ti, epsilon = 1e-9);
    // Direct and head times are equal at the crossover.
    assert_abs_diff_eq!(xc / v1, xc / v2 + ti, epsilon = 1e-9);
    assert_abs_diff_eq!(
        m.travel(Phase::P, xc, 0.0, 0.0).time,
        xc / v1,
        epsilon = 1e-9
    );
}

#[test]
fn s_uses_vs() {
    let r = 1.75;
    let m = model(&[
        (0.0, 5.0, 5.0 / r),
        (8.0, 6.2, 6.2 / r),
        (25.0, 7.9, 7.9 / r),
    ]);
    for (d, z) in [
        (0.0, 5.0),
        (12.0, 3.0),
        (60.0, 15.0),
        (250.0, 10.0),
        (90.0, 40.0),
    ] {
        let p = m.travel(Phase::P, d, z, 0.0);
        let s = m.travel(Phase::S, d, z, 0.0);
        assert_abs_diff_eq!(s.time, p.time * r, epsilon = 1e-6);
        assert_eq!(s.head, p.head);
    }
}

#[test]
fn a_slower_layer_carries_no_head_wave() {
    // 7.0 at 10-20 km, then 6.5 (slower than the layer above it, faster than the source's).
    let m = model(&[
        (0.0, 6.0, 3.5),
        (10.0, 7.0, 4.0),
        (20.0, 6.5, 3.8),
        (40.0, 8.0, 4.6),
    ]);
    for d in [50.0, 100.0, 150.0, 250.0, 400.0] {
        let a = m.travel(Phase::P, d, 5.0, 0.0);
        assert!(
            a.dtdd != 1.0 / 6.5,
            "d={d}: refracted along the slower layer"
        );
        if a.head {
            assert!(a.dtdd == 1.0 / 7.0 || a.dtdd == 1.0 / 8.0);
        }
    }
    // A low-velocity zone beneath the source is skipped too.
    let lvz = model(&[(0.0, 6.0, 3.5), (10.0, 5.0, 2.9), (20.0, 7.5, 4.3)]);
    for d in [80.0, 200.0, 350.0] {
        let a = lvz.travel(Phase::P, d, 5.0, 0.0);
        assert!(a.dtdd != 1.0 / 5.0);
    }
    assert!(lvz.travel(Phase::P, 350.0, 5.0, 0.0).head);
}

#[test]
fn station_below_sea_level_is_clamped() {
    let m = taiwan(); // second layer at 2 km
    let a = m.travel(Phase::P, 30.0, 10.0, -5.0);
    let b = m.travel(Phase::P, 30.0, 10.0, -(2.0 - 1e-3));
    assert_eq!(a, b);
    // A mild negative elevation is honoured.
    let c = m.travel(Phase::P, 30.0, 10.0, -0.5);
    assert!(c.time < m.travel(Phase::P, 30.0, 10.0, 0.0).time);
}

#[test]
fn source_above_the_datum_is_at_the_surface() {
    let m = taiwan();
    assert_eq!(
        m.travel(Phase::P, 20.0, -1.0, 0.0),
        m.travel(Phase::P, 20.0, 0.0, 0.0)
    );
    let one_layer = model(&[(0.0, 6.0, 3.5)]);
    assert_eq!(
        one_layer.travel(Phase::S, 7.0, -3.0, 1.0),
        one_layer.travel(Phase::S, 7.0, 0.0, 0.0)
    );
}

#[test]
fn a_source_on_a_boundary_belongs_to_the_layer_above() {
    let m = model(&[(0.0, 5.0, 3.0), (10.0, 6.0, 3.5)]);
    let a = m.travel(Phase::P, 3.0, 10.0, 0.0);
    assert!(!a.head);
    assert_abs_diff_eq!(a.time, f64::hypot(3.0, 10.0) / 5.0, epsilon = 1e-6);
    assert_abs_diff_eq!(
        a.dtdz,
        (1.0 / 25.0 - a.dtdd * a.dtdd).sqrt(),
        epsilon = 1e-15
    );
    // Just below it, the source is in the faster layer.
    let b = m.travel(Phase::P, 3.0, 10.0 + 1e-9, 0.0);
    assert_abs_diff_eq!(
        b.dtdz,
        (1.0 / 36.0 - b.dtdd * b.dtdd).sqrt(),
        epsilon = 1e-9
    );
}

#[test]
fn takeoff_angles() {
    let m = taiwan();
    assert_eq!(m.travel(Phase::P, 0.0, 10.0, 0.0).takeoff_deg, 180.0);
    // Direct rays: flatter with distance.
    let mut last = 180.0;
    for d in [1.0, 3.0, 6.0, 10.0, 20.0, 40.0] {
        let a = m.travel(Phase::P, d, 12.0, 0.0);
        assert!(!a.head);
        assert!(
            a.takeoff_deg < last && a.takeoff_deg > 90.0,
            "d={d}: {}",
            a.takeoff_deg
        );
        last = a.takeoff_deg;
    }
    // Head waves leave downward at the critical angle of the refractor.
    let two = model(&[(0.0, 6.0, 3.5), (30.0, 8.0, 4.6)]);
    let a = two.travel(Phase::P, 300.0, 10.0, 0.0);
    assert!(a.head);
    assert_abs_diff_eq!(
        a.takeoff_deg,
        (6.0f64 / 8.0).asin().to_degrees(),
        epsilon = 1e-12
    );
}

// ---- parsers ----

#[test]
fn bundled_vel_files() {
    let m = taiwan();
    assert_eq!(m.len(), 10);
    assert!(!m.is_empty());
    assert_eq!(m.name(), TAIWAN_1D);
    let l = m.layers();
    assert_eq!(l[0], Layer::new(0.0, 4.40, 2.54));
    assert_eq!(l[9], Layer::new(250.0, 8.30, 4.78));
    let h = LayeredModel::load_vel(TAIWAN_H14).unwrap();
    assert_eq!(h.len(), 26);
    assert_eq!(h.layers()[0], Layer::new(0.0, 3.60, 2.04));
    assert_eq!(h.layers()[25], Layer::new(200.0, 8.44, 4.79));
    // layers() round-trips through new().
    let again = LayeredModel::new(m.name(), m.layers()).unwrap();
    assert_eq!(again, m);
    assert_eq!(m.clone().with_name("x").name(), "x");
}

#[test]
fn vpvs_line_fills_missing_vs() {
    let text = "# comment only\r\n\r\n0 5.0   # vs from vpvs\r\n10 6.0 3.5\r\nVPVS 1.75\r\n20 7\n";
    let m = LayeredModel::from_vel_str("t", text).unwrap();
    let l = m.layers();
    assert_eq!(l.len(), 3);
    assert_eq!(l[0].vs, 5.0 / 1.75);
    assert_eq!(l[1].vs, 3.5);
    assert_eq!(l[2].vs, 7.0 / 1.75);
    // Extra columns beyond vs are ignored.
    let m = LayeredModel::from_vel_str("t", "0 5 3 extra stuff\n").unwrap();
    assert_eq!(m.layers()[0], Layer::new(0.0, 5.0, 3.0));
}

fn parse_line(r: Result<LayeredModel, VelocityError>) -> usize {
    match r {
        Err(VelocityError::Parse { line, .. }) => line,
        other => panic!("want a parse error, got {other:?}"),
    }
}

fn is_invalid(r: Result<LayeredModel, VelocityError>) -> bool {
    matches!(r, Err(VelocityError::InvalidModel(_)))
}

#[test]
fn vel_parse_errors() {
    assert_eq!(
        parse_line(LayeredModel::from_vel_str("t", "0 5 3\n\n10 x 3\n")),
        3
    );
    assert_eq!(parse_line(LayeredModel::from_vel_str("t", "0 5 3\n7\n")), 2);
    assert_eq!(
        parse_line(LayeredModel::from_vel_str("t", "vpvs abc\n0 5\n")),
        1
    );
    // `vpvs` with the wrong number of fields is read as a layer, and fails.
    assert_eq!(
        parse_line(LayeredModel::from_vel_str("t", "0 5 3\nvpvs 1.7 2\n")),
        2
    );
    let e = LayeredModel::from_vel_str("named", "0 5 3\n10 x 3\n").unwrap_err();
    assert!(e.to_string().starts_with("named:2:"), "{e}");
}

#[test]
fn vel_validation_errors() {
    assert!(
        is_invalid(LayeredModel::from_vel_str("t", "0 5\n")),
        "missing vs without vpvs"
    );
    assert!(is_invalid(LayeredModel::from_vel_str("t", "vpvs 0\n0 5\n")));
    assert!(is_invalid(LayeredModel::from_vel_str("t", "")));
    assert!(is_invalid(LayeredModel::from_vel_str("t", "# nothing\n")));
    assert!(
        is_invalid(LayeredModel::from_vel_str("t", "1 5 3\n")),
        "first top not 0"
    );
    assert!(is_invalid(LayeredModel::from_vel_str(
        "t",
        "0 5 3\n10 6 3.5\n10 7 4\n"
    )));
    assert!(is_invalid(LayeredModel::from_vel_str(
        "t",
        "0 5 3\n10 6 3.5\n8 7 4\n"
    )));
    assert!(
        is_invalid(LayeredModel::from_vel_str("t", "0 5 5\n")),
        "vs >= vp"
    );
    assert!(
        is_invalid(LayeredModel::from_vel_str("t", "0 -5 -6\n")),
        "vp <= 0"
    );
    assert!(
        is_invalid(LayeredModel::from_vel_str("t", "0 5 0\n")),
        "vs <= 0"
    );
    assert!(
        is_invalid(LayeredModel::from_vel_str("t", "0 NaN 3\n")),
        "NaN"
    );
    assert!(
        is_invalid(LayeredModel::from_vel_str("t", "0 5 3\ninf 6 3\n")),
        "inf top"
    );
    assert!(is_invalid(LayeredModel::new("t", vec![])));
}

#[test]
fn swarm_default_model() {
    let m = LayeredModel::load_swarm(SWARM, SWARM_DEFAULT_VPVS).unwrap();
    assert_eq!(SWARM_DEFAULT_VPVS, 1.73);
    let l = m.layers();
    assert_eq!(l.len(), 5);
    let want = [
        (0.0, 3.30),
        (1.0, 5.00),
        (4.0, 5.70),
        (15.0, 6.70),
        (25.0, 8.00),
    ];
    for (layer, (top, vp)) in l.iter().zip(want) {
        assert_eq!(layer.top_km, top);
        assert_eq!(layer.vp, vp);
        assert_eq!(layer.vs, vp / 1.73);
    }
}

#[test]
fn swarm_parse_errors() {
    let ok = LayeredModel::from_swarm_str("s", "# c\n\n3.3 0 extra\r\n6.0 5\n", 1.8).unwrap();
    assert_eq!(ok.layers()[1], Layer::new(5.0, 6.0, 6.0 / 1.8));
    assert_eq!(
        parse_line(LayeredModel::from_swarm_str("s", "3.3 0\n5.0\n", 1.73)),
        2
    );
    assert_eq!(
        parse_line(LayeredModel::from_swarm_str("s", "3.3 0\nfast 1\n", 1.73)),
        2
    );
    assert!(is_invalid(LayeredModel::from_swarm_str(
        "s", "3.3 0\n", 1.0
    )));
    assert!(is_invalid(LayeredModel::from_swarm_str(
        "s",
        "3.3 0\n",
        f64::NAN
    )));
    assert!(
        is_invalid(LayeredModel::from_swarm_str("s", "3.3 1\n", 1.73)),
        "first top not 0"
    );
    assert!(is_invalid(LayeredModel::from_swarm_str("s", "", 1.73)));
}

#[test]
fn missing_files_are_io_errors() {
    let p = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/no_such_model.vel"
    );
    assert!(matches!(
        LayeredModel::load_vel(p),
        Err(VelocityError::Io { .. })
    ));
    assert!(matches!(
        LayeredModel::load_swarm(p, 1.73),
        Err(VelocityError::Io { .. })
    ));
}

// ---- TravelTimeModel ----

fn rcv(lat: f64, lon: f64, elev_km: f64) -> Receiver {
    Receiver {
        id: "TW.TEST".into(),
        lat,
        lon,
        elev_km,
    }
}

#[test]
fn trait_derivatives_match_finite_differences_of_source_moves() {
    let m = taiwan();
    let st = rcv(23.9, 121.4, 0.3);
    let h = 0.02;
    let mut checked = 0;
    for ph in [Phase::P, Phase::S] {
        for (az, dist) in [
            (0.0, 12.0),
            (90.0, 30.0),
            (180.0, 55.0),
            (270.0, 8.0),
            (37.0, 140.0),
            (215.0, 260.0),
        ] {
            for depth in [3.0, 11.0, 25.0, 64.0] {
                // (away from layer tops: dt/dz jumps across a boundary)
                // Put the source `dist` km from the station along `az`.
                let (la, lo) = qn_core::geo::destination(st.lat, st.lon, az, dist);
                let src = Source {
                    lat: la,
                    lon: lo,
                    depth_km: depth,
                };
                let tt = m.travel_time(ph, &src, &st).unwrap();
                let p = LocalProjection::new(src.lat, src.lon);
                let at = |x: f64, y: f64, z: f64| {
                    let (a, b) = p.to_latlon(x, y);
                    let s = Source {
                        lat: a,
                        lon: b,
                        depth_km: depth + z,
                    };
                    let d = qn_core::geo::distance_km(s.lat, s.lon, st.lat, st.lon);
                    (
                        m.travel_time(ph, &s, &st).unwrap().time,
                        m.travel(ph, d, s.depth_km, st.elev_km).head,
                    )
                };
                let pts = [
                    at(h, 0.0, 0.0),
                    at(-h, 0.0, 0.0),
                    at(0.0, h, 0.0),
                    at(0.0, -h, 0.0),
                    at(0.0, 0.0, h),
                    at(0.0, 0.0, -h),
                ];
                if pts.iter().any(|q| q.1 != pts[0].1) {
                    continue; // straddles a direct/head crossover
                }
                let fx = (pts[0].0 - pts[1].0) / (2.0 * h);
                let fy = (pts[2].0 - pts[3].0) / (2.0 * h);
                let fz = (pts[4].0 - pts[5].0) / (2.0 * h);
                assert_abs_diff_eq!(tt.dtdx, fx, epsilon = 1e-4);
                assert_abs_diff_eq!(tt.dtdy, fy, epsilon = 1e-4);
                assert!(
                    (tt.dtdz - fz).abs() < 1e-4,
                    "{ph:?} az {az} dist {dist} depth {depth}: {tt:?} fz {fz}"
                );
                checked += 1;
            }
        }
    }
    assert!(checked >= 40, "only {checked} points checked");
}

#[test]
fn trait_signs_and_name() {
    let m = taiwan().with_name("Taiwan 1-D");
    assert_eq!(TravelTimeModel::name(&m), "Taiwan 1-D");
    let st = rcv(24.0, 121.0, 0.0);
    // Source due south of the station: moving it north (toward) shortens the path.
    let src = Source {
        lat: 23.7,
        lon: 121.0,
        depth_km: 8.0,
    };
    let tt = m.travel_time(Phase::P, &src, &st).unwrap();
    assert!(tt.dtdy < 0.0);
    assert_abs_diff_eq!(tt.dtdx, 0.0, epsilon = 1e-12);
    // Source due east: moving it east (away) lengthens the path.
    let src = Source {
        lat: 24.0,
        lon: 121.3,
        depth_km: 8.0,
    };
    let tt = m.travel_time(Phase::P, &src, &st).unwrap();
    assert!(tt.dtdx > 0.0);
    assert!(
        tt.dtdz > 0.0,
        "a direct up-going ray lengthens as the source deepens"
    );
}

#[test]
fn trait_vertical_ray_and_bad_input() {
    let m = taiwan();
    let st = rcv(23.5, 121.0, 0.2);
    let tt = m
        .travel_time(
            Phase::P,
            &Source {
                lat: 23.5,
                lon: 121.0,
                depth_km: 1.0,
            },
            &st,
        )
        .unwrap();
    assert_eq!((tt.dtdx, tt.dtdy), (0.0, 0.0));
    assert_abs_diff_eq!(tt.time, 1.2 / 4.4, epsilon = 1e-12);
    assert_eq!(tt.takeoff_deg, 180.0);
    let bad = Source {
        lat: f64::NAN,
        lon: 121.0,
        depth_km: 1.0,
    };
    assert!(m.travel_time(Phase::P, &bad, &st).is_none());
    let bad = Source {
        lat: 23.0,
        lon: 121.0,
        depth_km: f64::INFINITY,
    };
    assert!(m.travel_time(Phase::S, &bad, &st).is_none());
    assert!(
        m.travel_time(
            Phase::S,
            &Source {
                lat: 23.0,
                lon: 121.0,
                depth_km: 5.0
            },
            &rcv(23.0, 121.0, f64::NAN)
        )
        .is_none()
    );
}

#[test]
fn trait_agrees_with_homogeneous_for_a_half_space() {
    let m = model(&[(0.0, 6.0, 3.5)]);
    let hom = Homogeneous::new(6.0, 3.5);
    let st = rcv(23.8, 121.2, 0.6);
    for (lat, lon, depth) in [
        (23.5, 121.0, 10.0),
        (24.3, 121.9, 30.0),
        (23.81, 121.2, 2.0),
    ] {
        let src = Source {
            lat,
            lon,
            depth_km: depth,
        };
        for ph in [Phase::P, Phase::S] {
            let a = m.travel_time(ph, &src, &st).unwrap();
            let b = hom.travel_time(ph, &src, &st).unwrap();
            assert_abs_diff_eq!(a.time, b.time, epsilon = 1e-6);
            assert_abs_diff_eq!(a.dtdx, b.dtdx, epsilon = 1e-6);
            assert_abs_diff_eq!(a.dtdy, b.dtdy, epsilon = 1e-6);
            assert_abs_diff_eq!(a.dtdz, b.dtdz, epsilon = 1e-6);
            assert_abs_diff_eq!(a.takeoff_deg, b.takeoff_deg, epsilon = 1e-4);
        }
    }
}

// ---- LayeredTable ----

#[test]
fn table_nodes_clamping_and_interpolation() {
    let m = taiwan();
    let t = m.table(100.0, 5.0, 50.0, 5.0).unwrap();
    assert_eq!(t.dims(), (21, 11));
    assert_eq!(t.spacing(), (5.0, 5.0));
    for (id, iz) in [(0, 0), (3, 2), (20, 10), (7, 9)] {
        for ph in [Phase::P, Phase::S] {
            let want = m.travel(ph, id as f64 * 5.0, iz as f64 * 5.0, 0.0).time as f32;
            assert_eq!(t.node(ph, id, iz), Some(want));
            if id < 20 && iz < 10 {
                assert_abs_diff_eq!(
                    t.lookup(ph, id as f64 * 5.0, iz as f64 * 5.0),
                    f64::from(want),
                    epsilon = 1e-12
                );
            }
        }
    }
    assert_eq!(t.node(Phase::P, 21, 0), None);
    assert_eq!(t.node(Phase::P, 0, 11), None);
    // Clamped beyond the grid.
    assert_abs_diff_eq!(
        t.lookup(Phase::P, -30.0, -2.0),
        f64::from(t.node(Phase::P, 0, 0).unwrap()),
        epsilon = 1e-12
    );
    assert_abs_diff_eq!(
        t.lookup(Phase::S, 500.0, 300.0),
        f64::from(t.node(Phase::S, 20, 10).unwrap()),
        epsilon = 1e-6
    );
    // Bilinear: the cell centre is the mean of its corners.
    let c = [(2, 3), (3, 3), (2, 4), (3, 4)]
        .map(|(i, k)| f64::from(t.node(Phase::P, i, k).unwrap()))
        .iter()
        .sum::<f64>()
        / 4.0;
    assert_abs_diff_eq!(t.lookup(Phase::P, 12.5, 17.5), c, epsilon = 1e-12);
    assert!(t.lookup(Phase::P, f64::NAN, 1.0).is_nan());
}

#[test]
fn table_rejects_bad_spacing() {
    let m = taiwan();
    assert!(matches!(
        m.table(100.0, 0.0, 50.0, 5.0),
        Err(VelocityError::InvalidGrid(_))
    ));
    assert!(matches!(
        m.table(100.0, 5.0, 50.0, -1.0),
        Err(VelocityError::InvalidGrid(_))
    ));
    assert!(matches!(
        m.table(3.0, 5.0, 50.0, 5.0),
        Err(VelocityError::InvalidGrid(_))
    ));
    assert!(matches!(
        m.table(f64::NAN, 5.0, 50.0, 5.0),
        Err(VelocityError::InvalidGrid(_))
    ));
    assert!(matches!(
        m.table(1e9, 1e-3, 50.0, 5.0),
        Err(VelocityError::InvalidGrid(_))
    ));
}
