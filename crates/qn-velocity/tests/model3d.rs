//! `Model3D`: per-station tables with derivatives by central differences and
//! a 1-D fallback.

use std::sync::{Arc, OnceLock};

use approx::assert_abs_diff_eq;
use qn_core::Phase;
use qn_velocity::tt3d::{
    BuildParams, Domain, Station3D, StationTables, TableSet, VelocityGrid, build_station,
};
use qn_velocity::{Homogeneous, LayeredModel, Model3D, Receiver, Source, TravelTimeModel};

const H14: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/velocity/tw_ps_h14.bin"
);
const H14_1D: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/velocity/taiwan_h14_1d.vel"
);

fn params() -> BuildParams {
    let domain = Domain {
        lat_min: 23.5,
        lat_max: 24.0,
        lon_min: 120.8,
        lon_max: 121.2,
        max_depth: 40.0,
        margin: 10.0,
    };
    BuildParams {
        domain,
        march_h: 2.0,
    }
}

fn sslb() -> Station3D {
    Station3D::new("SSLB", 23.7876, 120.9540, 0.45)
}

fn h14_tables() -> Arc<StationTables> {
    static T: OnceLock<Arc<StationTables>> = OnceLock::new();
    T.get_or_init(|| {
        Arc::new(build_station(&VelocityGrid::load(H14).unwrap(), &sslb(), &params()).unwrap())
    })
    .clone()
}

fn h14_model() -> Model3D<LayeredModel> {
    let mut set = TableSet::new("TW-PS-H14");
    set.insert("SSLB", h14_tables());
    Model3D::new("3-D", set, LayeredModel::load_vel(H14_1D).unwrap())
}

fn rcv(id: &str) -> Receiver {
    let s = sslb();
    Receiver {
        id: id.into(),
        lat: s.lat,
        lon: s.lon,
        elev_km: s.elev_km,
    }
}

#[test]
fn inside_the_table_times_come_from_it() {
    let m = h14_model();
    assert_eq!(m.name(), "3-D");
    assert_eq!(m.fd_step_km(), 0.5);
    assert_eq!(m.tables().len(), 1);
    let src = Source {
        lat: 23.65,
        lon: 121.05,
        depth_km: 12.0,
    };
    for id in ["SSLB", "TW.SSLB"] {
        for ph in [Phase::P, Phase::S] {
            let tt = m.travel_time(ph, &src, &rcv(id)).unwrap();
            assert_eq!(
                Some(tt.time),
                h14_tables().time(ph, src.lat, src.lon, src.depth_km)
            );
            assert_eq!(m.table_time(ph, &src, &rcv(id)), Some(tt));
            // Close to the 1-D model's, which differs by lateral structure only.
            let one = m.fallback().travel_time(ph, &src, &rcv(id)).unwrap();
            assert!(
                (tt.time - one.time).abs() < 0.15 * one.time,
                "{ph:?}: {tt:?} vs {one:?}"
            );
            assert!((tt.dtdx - one.dtdx).abs() < 0.05 && (tt.dtdy - one.dtdy).abs() < 0.05);
            assert!(
                (tt.dtdz - one.dtdz).abs() < 0.08,
                "{ph:?}: {tt:?} vs {one:?}"
            );
            assert!((tt.takeoff_deg - one.takeoff_deg).abs() < 20.0);
        }
    }
}

#[test]
fn derivatives_are_central_differences_of_the_table() {
    let m = h14_model();
    let tab = h14_tables();
    let src = Source {
        lat: 23.62,
        lon: 120.85,
        depth_km: 20.0,
    };
    let tt = m.travel_time(Phase::P, &src, &rcv("SSLB")).unwrap();
    let p = qn_core::geo::LocalProjection::new(src.lat, src.lon);
    let at = |e: f64, n: f64, dz: f64| {
        let (la, lo) = p.to_latlon(e, n);
        tab.time(Phase::P, la, lo, src.depth_km + dz).unwrap()
    };
    assert_abs_diff_eq!(
        tt.dtdx,
        (at(0.5, 0.0, 0.0) - at(-0.5, 0.0, 0.0)) / 1.0,
        epsilon = 1e-15
    );
    assert_abs_diff_eq!(
        tt.dtdy,
        (at(0.0, 0.5, 0.0) - at(0.0, -0.5, 0.0)) / 1.0,
        epsilon = 1e-15
    );
    assert_abs_diff_eq!(
        tt.dtdz,
        (at(0.0, 0.0, 0.5) - at(0.0, 0.0, -0.5)) / 1.0,
        epsilon = 1e-15
    );
    // A smaller step changes them only by the interpolation's piecewise linearity.
    let fine = h14_model()
        .with_fd_step(0.25)
        .travel_time(Phase::P, &src, &rcv("SSLB"))
        .unwrap();
    assert_eq!(fine.time, tt.time);
    assert!((fine.dtdx - tt.dtdx).abs() < 0.02 && (fine.dtdy - tt.dtdy).abs() < 0.02);
    // The source is south-west of the station: moving it north-east shortens the path.
    assert!(tt.dtdx < 0.0 && tt.dtdy < 0.0);
}

#[test]
fn falls_back_outside_the_tables() {
    let m = h14_model();
    let fb = LayeredModel::load_vel(H14_1D).unwrap();
    let cases = [
        (
            Source {
                lat: 25.5,
                lon: 121.0,
                depth_km: 10.0,
            },
            "SSLB",
        ), // outside horizontally
        (
            Source {
                lat: 23.7,
                lon: 121.0,
                depth_km: 80.0,
            },
            "SSLB",
        ), // below the table
        (
            Source {
                lat: 23.7,
                lon: 121.0,
                depth_km: 10.0,
            },
            "TW.NOPE",
        ), // no table
        (
            Source {
                lat: 23.7,
                lon: 121.0,
                depth_km: 39.8,
            },
            "SSLB",
        ), // a neighbour below the table
    ];
    for (src, id) in cases {
        for ph in [Phase::P, Phase::S] {
            assert_eq!(m.table_time(ph, &src, &rcv(id)), None, "{src:?} {id}");
            assert_eq!(
                m.travel_time(ph, &src, &rcv(id)),
                fb.travel_time(ph, &src, &rcv(id))
            );
        }
    }
    // The last case's source itself is inside the table.
    assert!(h14_tables().time(Phase::P, 23.7, 121.0, 39.8).is_some());
    let nan = Source {
        lat: f64::NAN,
        lon: 121.0,
        depth_km: 10.0,
    };
    assert_eq!(m.travel_time(Phase::P, &nan, &rcv("SSLB")), None);
}

#[test]
fn set_tables_and_accessors() {
    let mut m = h14_model();
    let src = Source {
        lat: 23.7,
        lon: 121.0,
        depth_km: 10.0,
    };
    assert!(m.table_time(Phase::P, &src, &rcv("SSLB")).is_some());
    m.set_tables(TableSet::new("empty"));
    assert!(m.tables().is_empty());
    assert_eq!(m.table_time(Phase::P, &src, &rcv("SSLB")), None);
    assert_eq!(
        m.travel_time(Phase::P, &src, &rcv("SSLB")),
        m.fallback().travel_time(Phase::P, &src, &rcv("SSLB"))
    );
}

/// Tables through a uniform medium against straight rays: the factored
/// scheme is exact there, so what remains is the 2 ms storage step and the
/// Earth flattening (a uniform sphere is not uniform once flattened).
#[test]
fn uniform_medium_tables_match_straight_rays() {
    let (vp, vs) = (6.0f32, 3.5f32);
    let grid = VelocityGrid::new(
        "uniform",
        vec![120.0, 122.0],
        vec![23.0, 24.5],
        vec![-5.0, 60.0],
        vec![vp; 8],
        vec![vs; 8],
    )
    .unwrap();
    let st = Station3D::new("U", 23.75, 121.0, 0.0);
    let mut set = TableSet::new("uniform");
    set.insert("U", Arc::new(build_station(&grid, &st, &params()).unwrap()));
    let m = Model3D::new("u", set, Homogeneous::new(6.0, 3.5));
    let hom = Homogeneous::new(6.0, 3.5);
    let r = Receiver {
        id: "XX.U".into(),
        lat: st.lat,
        lon: st.lon,
        elev_km: 0.0,
    };
    let mut n = 0;
    for (lat, lon, depth) in [
        (23.6, 120.9, 5.0),
        (23.9, 121.1, 15.0),
        (23.55, 121.15, 30.0),
        (23.76, 121.01, 8.0),
    ] {
        let src = Source {
            lat,
            lon,
            depth_km: depth,
        };
        for ph in [Phase::P, Phase::S] {
            let a = m.table_time(ph, &src, &r).unwrap();
            let b = hom.travel_time(ph, &src, &r).unwrap();
            assert!(
                (a.time - b.time).abs() <= 0.004 * b.time + 0.003,
                "{src:?} {ph:?}: {} vs {}",
                a.time,
                b.time
            );
            assert!(
                (a.dtdx - b.dtdx).abs() < 0.01 && (a.dtdy - b.dtdy).abs() < 0.01,
                "{a:?} {b:?}"
            );
            assert!((a.dtdz - b.dtdz).abs() < 0.01, "{a:?} {b:?}");
            assert!((a.takeoff_deg - b.takeoff_deg).abs() < 3.0, "{a:?} {b:?}");
            n += 1;
        }
    }
    assert_eq!(n, 8);
}
