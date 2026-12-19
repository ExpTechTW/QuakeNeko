//! The bundled IASP91 and AK135 tables (`assets/traveltime/global/iasp91.tt.gz`,
//! `ak135.tt.gz`) against standard and analytic values (against TauP:
//! `tests/taup_parity.rs`).

use qn_core::traveltime::{Receiver, Source, TravelTimeModel};
use qn_core::{Phase, geo};
use qn_velocity::{BundledModel, GlobalTravelTimes, IASP91_SURFACE_VP, IASP91_SURFACE_VS};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/traveltime");

/// The catalogue's model `id`.
fn bundled(id: &str) -> BundledModel {
    BundledModel::get(id).expect("in the travel-time catalogue")
}

fn table() -> GlobalTravelTimes {
    bundled("iasp91")
        .load_table(std::path::Path::new(DIR))
        .expect("bundled IASP91 table")
}

fn ak135() -> GlobalTravelTimes {
    bundled("ak135")
        .load_table(std::path::Path::new(DIR))
        .expect("bundled AK135 table")
}

fn close(got: Option<f64>, want: f64, tol: f64, what: &str) {
    let got = got.unwrap_or_else(|| panic!("{what}: out of range"));
    assert!(
        (got - want).abs() <= tol,
        "{what}: {got:.3} s, expected {want:.3} ± {tol}"
    );
}

#[test]
fn covers_100_degrees_and_700_km() {
    for (t, model) in [(table(), bundled("iasp91")), (ak135(), bundled("ak135"))] {
        assert_eq!(t.name(), model.name());
        assert_eq!(t.max_delta_deg(), 100.0);
        assert_eq!(t.max_depth_km(), 700.0);
        assert_eq!(t.depths_km()[0], 0.0);
        let same = GlobalTravelTimes::load(format!("{DIR}/{}", model.entry().file)).unwrap();
        assert_eq!(same, t);
    }
    // The same grid; AK135's upper crust has its own S velocity.
    assert_eq!(table().depths_km(), ak135().depths_km());
    assert_eq!(
        table().surface_velocity(),
        (IASP91_SURFACE_VP, IASP91_SURFACE_VS)
    );
    assert_eq!(ak135().surface_velocity(), (5.8, 3.46));
}

/// The standard IASP91 surface-focus times at 30° (P 370.3 s, S 670.3 s)
/// and TauP's IASP91 P for a 55 km source at 67° (647.04 s, the ObsPy
/// `TauPyModel` documentation example).
#[test]
fn standard_values() {
    let t = table();
    close(t.p(30.0, 0.0), 370.3, 0.05, "P 30° surface");
    close(t.s(30.0, 0.0), 670.3, 0.05, "S 30° surface");
    close(t.p(67.0, 55.0), 647.04, 0.3, "P 67° 55 km");
}

/// Straight down: the vertical time through IASP91's crust, the table's
/// 0.1 s rounding the tolerance.
#[test]
fn vertical_times_are_analytic() {
    let t = table();
    close(t.p(0.0, 0.0), 0.0, 1e-9, "P 0° surface");
    close(t.s(0.0, 0.0), 0.0, 1e-9, "S 0° surface");
    close(t.p(0.0, 20.0), 20.0 / 5.8, 0.06, "P 0° 20 km");
    close(t.p(0.0, 35.0), 20.0 / 5.8 + 15.0 / 6.5, 0.06, "P 0° 35 km");
    close(
        t.s(0.0, 35.0),
        20.0 / 3.36 + 15.0 / 3.75,
        0.06,
        "S 0° 35 km",
    );
    // Between the 25 and 30 km nodes the vertical time is linear in depth
    // (one layer, 6.5 km/s), so the interpolation is exact.
    close(t.p(0.0, 27.5), 20.0 / 5.8 + 7.5 / 6.5, 0.06, "P 0° 27.5 km");
    // AK135's crust: IASP91's P, slower S.
    let a = ak135();
    close(
        a.p(0.0, 35.0),
        20.0 / 5.8 + 15.0 / 6.5,
        0.06,
        "AK135 P 0° 35 km",
    );
    close(
        a.s(0.0, 35.0),
        20.0 / 3.46 + 15.0 / 3.85,
        0.06,
        "AK135 S 0° 35 km",
    );
}

/// First arrivals grow with distance, S after P, and deeper sources reach
/// a distant station sooner.
#[test]
fn invariants() {
    for t in [table(), ak135()] {
        invariants_of(&t);
    }
}

fn invariants_of(t: &GlobalTravelTimes) {
    for &z in t.depths_km() {
        let mut prev = (-1.0, -1.0);
        for i in 0..=200 {
            let d = i as f64 * 0.5;
            let (p, s) = (t.p(d, z).unwrap(), t.s(d, z).unwrap());
            assert!(p >= prev.0 && s >= prev.1, "not increasing at {d}° {z} km");
            assert!(s > p || (d == 0.0 && z == 0.0), "S before P at {d}° {z} km");
            prev = (p, s);
        }
    }
    for d in [20.0, 50.0, 90.0] {
        assert!(t.p(d, 600.0).unwrap() < t.p(d, 10.0).unwrap(), "{d}°");
    }
}

#[test]
fn interpolates_between_nodes_and_rejects_outside() {
    let t = table();
    let (a, b) = (t.p(40.0, 100.0).unwrap(), t.p(40.5, 100.0).unwrap());
    let mid = t.p(40.25, 100.0).unwrap();
    assert!((mid - 0.5 * (a + b)).abs() < 1e-9);
    let (a, b) = (t.p(40.0, 100.0).unwrap(), t.p(40.0, 120.0).unwrap());
    let mid = t.p(40.0, 110.0).unwrap();
    assert!((mid - 0.5 * (a + b)).abs() < 1e-9);
    assert_eq!(t.p(100.01, 10.0), None);
    assert_eq!(t.s(50.0, 700.1), None);
    assert_eq!(t.p(-1.0, 10.0), None);
    assert_eq!(t.s(10.0, -0.1), None);
}

/// The source of the 2026-12-18 M 7.1 east of Hokkaido (USGS us7000u727).
const HOKKAIDO: Source = Source {
    lat: 44.0264,
    lon: 147.6085,
    depth_km: 79.7,
};

/// A receiver at sea level `delta` degrees from `src` along `az` degrees.
fn receiver_at(src: &Source, az: f64, delta: f64) -> Receiver {
    let (lat, lon) = geo::destination(src.lat, src.lon, az, delta * geo::KM_PER_DEG);
    Receiver {
        id: "XX.TEST".into(),
        lat,
        lon,
        elev_km: 0.0,
    }
}

/// As a travel-time model the table gives its own time over the
/// great-circle distance in degrees.
#[test]
fn travel_times_are_the_tables_at_the_great_circle_distance() {
    let t = table();
    assert_eq!(TravelTimeModel::name(&t), "IASP91");
    for delta in [1.3, 2.0, 5.25, 7.4, 20.25, 61.0, 95.5] {
        for az in [0.0, 117.0, 250.0] {
            let rcv = receiver_at(&HOKKAIDO, az, delta);
            let d =
                geo::distance_km(HOKKAIDO.lat, HOKKAIDO.lon, rcv.lat, rcv.lon) / geo::KM_PER_DEG;
            assert!((d - delta).abs() < 1e-6, "{d} {delta}");
            for phase in [Phase::P, Phase::S] {
                let got = t.travel_time(phase, &HOKKAIDO, &rcv).unwrap();
                let want = t.time(phase, d, HOKKAIDO.depth_km).unwrap();
                assert!((got.time - want).abs() < 1e-9, "{phase} {delta}° {az}°");
            }
        }
    }
}

/// The partials are those of the interpolant: central differences of the
/// time for the source moving 0.5 km east, north and down, inside one cell
/// of the table.
#[test]
fn partials_match_finite_differences() {
    let t = table();
    let h = 0.5;
    let dlat = h / geo::KM_PER_DEG;
    for (delta, az, depth) in [
        (2.25, 260.0, 55.0),
        (5.25, 230.0, 27.5),
        (20.25, 100.0, 142.5),
        (61.25, 30.0, 485.0),
    ] {
        let src = Source {
            depth_km: depth,
            ..HOKKAIDO
        };
        let rcv = receiver_at(&src, az, delta);
        let dlon = dlat / src.lat.to_radians().cos();
        for phase in [Phase::P, Phase::S] {
            let tt = |s: Source| t.travel_time(phase, &s, &rcv).unwrap().time;
            let at = t.travel_time(phase, &src, &rcv).unwrap();
            let east = (tt(Source {
                lon: src.lon + dlon,
                ..src
            }) - tt(Source {
                lon: src.lon - dlon,
                ..src
            })) / (2.0 * h);
            let north = (tt(Source {
                lat: src.lat + dlat,
                ..src
            }) - tt(Source {
                lat: src.lat - dlat,
                ..src
            })) / (2.0 * h);
            let down = (tt(Source {
                depth_km: depth + h,
                ..src
            }) - tt(Source {
                depth_km: depth - h,
                ..src
            })) / (2.0 * h);
            let what = format!("{phase} {delta}° az {az}° {depth} km");
            assert!(
                (at.dtdx - east).abs() < 1e-4,
                "{what}: {} vs {east}",
                at.dtdx
            );
            assert!(
                (at.dtdy - north).abs() < 1e-4,
                "{what}: {} vs {north}",
                at.dtdy
            );
            assert!(
                (at.dtdz - down).abs() < 1e-9,
                "{what}: {} vs {down}",
                at.dtdz
            );
            // Moving toward the station shortens the path.
            let toward = at.dtdx * az.to_radians().sin() + at.dtdy * az.to_radians().cos();
            assert!(toward < 0.0, "{what}");
        }
    }
}

/// A station's height adds its path through the model's upper crust at the
/// ray's slowness, which for a refracted ray is what the source saves by
/// sinking as far into that crust (∂t/∂z at the surface, within the
/// table's 0.1 s rounding over its 5 km step).
#[test]
fn station_height_adds_the_upper_crust_path() {
    for t in [table(), ak135()] {
        station_height_of(&t);
    }
}

fn station_height_of(t: &GlobalTravelTimes) {
    let src = Source {
        depth_km: 2.5,
        ..HOKKAIDO
    };
    let (vp, vs) = t.surface_velocity();
    for (phase, v0) in [(Phase::P, vp), (Phase::S, vs)] {
        for delta in [3.25, 6.25, 9.75] {
            let low = receiver_at(&src, 250.0, delta);
            let high = Receiver {
                elev_km: 1.2,
                ..low.clone()
            };
            let a = t.travel_time(phase, &src, &low).unwrap();
            let b = t.travel_time(phase, &src, &high).unwrap();
            let it = t.interpolate(phase, delta, src.depth_km).unwrap();
            let p = it.dt_ddelta / geo::KM_PER_DEG;
            let eta = (1.0 / (v0 * v0) - p * p).sqrt();
            assert!(p < 1.0 / v0, "{phase} {delta}°: a refracted ray");
            assert!(
                (b.time - a.time - 1.2 * eta).abs() < 1e-9,
                "{phase} {delta}°"
            );
            assert!(
                (eta + it.dt_dz).abs() < 0.03,
                "{phase} {delta}°: {eta} vs {}",
                -it.dt_dz
            );
            assert_eq!((a.dtdx, a.dtdy, a.dtdz), (b.dtdx, b.dtdy, b.dtdz));
        }
    }
}

/// Take-off angles: down-going to a distant station, up-going from a deep
/// source to a near one.
#[test]
fn takeoff_angles() {
    let t = table();
    let shallow = Source {
        depth_km: 10.0,
        ..HOKKAIDO
    };
    let deep = Source {
        depth_km: 600.0,
        ..HOKKAIDO
    };
    let far = t
        .travel_time(Phase::P, &shallow, &receiver_at(&shallow, 200.0, 40.0))
        .unwrap();
    assert!(
        far.takeoff_deg > 0.0 && far.takeoff_deg < 90.0,
        "{}",
        far.takeoff_deg
    );
    let near = t
        .travel_time(Phase::P, &deep, &receiver_at(&deep, 200.0, 2.0))
        .unwrap();
    assert!(
        near.takeoff_deg > 90.0 && near.takeoff_deg < 180.0,
        "{}",
        near.takeoff_deg
    );
}

/// Out of the table (beyond 100°, below 700 km) or non-finite: no time.
#[test]
fn outside_the_table_is_none() {
    let t = table();
    let rcv = receiver_at(&HOKKAIDO, 90.0, 50.0);
    assert!(t.travel_time(Phase::P, &HOKKAIDO, &rcv).is_some());
    let beyond = receiver_at(&HOKKAIDO, 90.0, 120.0);
    assert!(t.travel_time(Phase::P, &HOKKAIDO, &beyond).is_none());
    let too_deep = Source {
        depth_km: 701.0,
        ..HOKKAIDO
    };
    assert!(t.travel_time(Phase::S, &too_deep, &rcv).is_none());
    let above = Source {
        depth_km: -1.0,
        ..HOKKAIDO
    };
    assert!(t.travel_time(Phase::P, &above, &rcv).is_none());
    let nan = Source {
        lat: f64::NAN,
        ..HOKKAIDO
    };
    assert!(t.travel_time(Phase::P, &nan, &rcv).is_none());
    let bad = Receiver {
        elev_km: f64::INFINITY,
        ..rcv
    };
    assert!(t.travel_time(Phase::P, &HOKKAIDO, &bad).is_none());
}
