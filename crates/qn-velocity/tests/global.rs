//! The bundled IASP91 table (`assets/velocity/iasp91_tt.txt`) against
//! standard and analytic values.

use qn_velocity::{GLOBAL_TT_FILE, GlobalTravelTimes, load_global_travel_times};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/velocity");

fn table() -> GlobalTravelTimes {
    load_global_travel_times(std::path::Path::new(DIR)).expect("bundled IASP91 table")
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
    let t = table();
    assert_eq!(t.name(), "IASP91");
    assert_eq!(t.max_delta_deg(), 100.0);
    assert_eq!(t.max_depth_km(), 700.0);
    assert_eq!(t.depths_km()[0], 0.0);
    let same = GlobalTravelTimes::load(format!("{DIR}/{GLOBAL_TT_FILE}")).unwrap();
    assert_eq!(same, t);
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
}

/// First arrivals grow with distance, S after P, and deeper sources reach
/// a distant station sooner.
#[test]
fn invariants() {
    let t = table();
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
