//! Station terms (static and source-specific) and `WithStationTerms`.

use std::path::Path;

use approx::assert_abs_diff_eq;
use qn_core::Phase;
use qn_velocity::terms::{CELL_DEPTHS, depth_index};
use qn_velocity::{
    Homogeneous, Receiver, Source, StationTerms, TravelTimeModel, VelocityError, WithStationTerms,
};

const TERMS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/traveltime/regional/taiwan/station_terms.csv.gz"
);

fn bundled() -> StationTerms {
    StationTerms::load(TERMS, None).unwrap()
}

#[test]
fn bundled_static_terms() {
    let t = bundled();
    assert_eq!(t.len(), 74);
    assert!(!t.is_empty());
    assert_eq!(t.ssst_len(), 0);
    assert_eq!(t.static_term("ALS", Phase::P), Some(0.026));
    assert_eq!(t.static_term("ALS", Phase::S), Some(0.110));
    assert_eq!(
        t.static_term("TW.ALS", Phase::S),
        Some(0.110),
        "NET.STA resolves to the bare code"
    );
    assert_eq!(t.static_term("TW.ALS.10.HHZ", Phase::P), Some(0.026));
    assert_eq!(t.static_term("KAU", Phase::S), Some(1.294));
    assert_eq!(t.static_term("NOPE", Phase::P), None);
    assert_eq!(t.calibrated_on("ALS"), Some("10"));
    assert_eq!(t.calibrated_on("TW.ISG"), Some(""), "empty loc column");
    assert_eq!(t.calibrated_on("NOPE"), None);
    assert_eq!(t.term("TW.ANP", Phase::P, 23.5, 121.0, 10.0), -0.396);
    assert_eq!(t.term("ANP", Phase::S, 0.0, 0.0, 0.0), -0.692);
    assert_eq!(t.term("TW.NOPE", Phase::S, 23.5, 121.0, 10.0), 0.0);
    assert_eq!(
        StationTerms::new().term("ALS", Phase::P, 0.0, 0.0, 0.0),
        0.0
    );
}

#[test]
fn an_exact_net_sta_key_wins() {
    let t =
        StationTerms::from_static_csv("station,p,s\nALS,0.1,0.2\nTW.ALS,0.3,0.4\n", "t").unwrap();
    assert_eq!(t.static_term("TW.ALS", Phase::P), Some(0.3));
    assert_eq!(t.static_term("XX.ALS", Phase::P), Some(0.1));
    assert_eq!(t.calibrated_on("ALS"), Some(""), "no loc column");
}

#[test]
fn static_csv_parsing() {
    let text = "station , p , s , loc\r\n\r\nAAA, 0.5 ,-0.25,00\r\nshort,1\r\n\"BBB\",1,2,\n";
    let t = StationTerms::from_static_csv(text, "t").unwrap();
    assert_eq!(t.len(), 2);
    assert_eq!(t.static_term("AAA", Phase::P), Some(0.5));
    assert_eq!(t.static_term("BBB", Phase::S), Some(2.0));
    assert_eq!(t.calibrated_on("AAA"), Some("00"));
    assert_eq!(t.static_term("short", Phase::P), None);
    match StationTerms::from_static_csv("station,p,s\nA,1,2\nB,x,2\n", "f.csv") {
        Err(VelocityError::Parse { origin, line, .. }) => {
            assert_eq!((origin.as_str(), line), ("f.csv", 3))
        }
        other => panic!("{other:?}"),
    }
    assert!(StationTerms::from_static_csv("", "t").unwrap().is_empty());
    assert!(
        StationTerms::from_static_csv("station,p,s\n", "t")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn depth_slabs() {
    assert_eq!(depth_index(0.0), 0);
    assert_eq!(depth_index(-10.0), 0);
    assert_eq!(depth_index(8.5), 0, "ties go to the first slab");
    assert_eq!(depth_index(8.6), 1);
    assert_eq!(depth_index(25.0), 2, "tie between 20 and 30");
    assert_eq!(depth_index(1000.0), 8);
    assert_eq!(depth_index(f64::NAN), 0);
    for (i, &c) in CELL_DEPTHS.iter().enumerate() {
        assert_eq!(depth_index(c), i);
    }
}

const SSST: &str = "station,phase,lat,lon,depth,term\n\
ALS,P,22.3,120.9,5,-0.158\n\
ALS,S,22.3,120.9,12,0.300\n\
NEW,P,23.0,121.0,45,0.5\n\
ALS,X,22.3,120.9,5,9\n\
ALS,P,22.3\n";

#[test]
fn source_specific_terms() {
    let mut t = bundled();
    t.add_ssst_csv(SSST, "ssst").unwrap();
    assert_eq!(t.ssst_len(), 3);
    // A hit: the nearest cell (0.1°) and depth slab.
    assert_abs_diff_eq!(
        t.term("ALS", Phase::P, 22.27, 120.93, 3.0),
        -0.158,
        epsilon = 1e-7
    );
    assert_abs_diff_eq!(
        t.term("TW.ALS", Phase::P, 22.34, 120.86, 8.0),
        -0.158,
        epsilon = 1e-7
    );
    assert_abs_diff_eq!(
        t.term("ALS", Phase::S, 22.3, 120.9, 14.0),
        0.3,
        epsilon = 1e-7
    );
    // Misses fall back to the static term: another cell, slab or phase.
    assert_eq!(t.term("ALS", Phase::P, 22.36, 120.9, 5.0), 0.026);
    assert_eq!(t.term("ALS", Phase::P, 22.3, 120.9, 12.0), 0.026);
    assert_eq!(t.term("ALS", Phase::S, 22.3, 120.9, 5.0), 0.110);
    // A station known only by its SSST has no static term.
    assert_abs_diff_eq!(
        t.term("TW.NEW", Phase::P, 23.04, 120.96, 40.0),
        0.5,
        epsilon = 1e-7
    );
    assert_eq!(t.term("NEW", Phase::P, 24.0, 121.0, 40.0), 0.0);
    assert_eq!(t.static_term("NEW", Phase::P), None);
    assert_eq!(t.calibrated_on("NEW"), None);
    match t.add_ssst_csv("h\nA,P,1,2,x,4\n", "bad.csv") {
        Err(VelocityError::Parse { line, .. }) => assert_eq!(line, 2),
        other => panic!("{other:?}"),
    }
}

#[test]
fn load_from_files() {
    let dir = std::env::temp_dir().join(format!("qn-velocity-terms-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ssst = dir.join("ssst.csv");
    std::fs::write(&ssst, SSST).unwrap();
    let t = StationTerms::load(TERMS, Some(&ssst)).unwrap();
    assert_eq!((t.len(), t.ssst_len()), (74, 3));
    assert!(matches!(
        StationTerms::load(dir.join("none.csv"), None),
        Err(VelocityError::Io { .. })
    ));
    assert!(matches!(
        StationTerms::load(TERMS, Some(&dir.join("none.csv"))),
        Err(VelocityError::Io { .. })
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

/// gdms-eq's full SSST file, when that repository is checked out beside this one.
#[test]
#[ignore = "reads ../gdms-eq/resource/station_terms_ssst.csv (58k rows) if present"]
fn gdms_eq_ssst_file() {
    let p = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../gdms-eq/resource/station_terms_ssst.csv"
    ));
    if !p.exists() {
        eprintln!("{} not found; skipped", p.display());
        return;
    }
    let t = StationTerms::load(TERMS, Some(p)).unwrap();
    eprintln!("{} SSST cells", t.ssst_len());
    assert!(t.ssst_len() > 50_000);
    assert_abs_diff_eq!(
        t.term("ALS", Phase::P, 22.3, 120.9, 5.0),
        -0.158,
        epsilon = 1e-7
    );
}

#[test]
fn with_station_terms_adds_the_term_only() {
    let mut terms = bundled();
    terms.add_ssst_csv(SSST, "ssst").unwrap();
    let m = WithStationTerms::new(Homogeneous::new(6.0, 3.5), terms);
    assert_eq!(m.name(), "homogeneous + station terms");
    assert_eq!(m.inner().vp, 6.0);
    assert_eq!(m.terms().len(), 74);
    let r = Receiver {
        id: "TW.KAU".into(),
        lat: 22.7,
        lon: 120.3,
        elev_km: 0.1,
    };
    let src = Source {
        lat: 22.5,
        lon: 120.5,
        depth_km: 15.0,
    };
    for (ph, term) in [(Phase::P, 0.634), (Phase::S, 1.294)] {
        let a = m.travel_time(ph, &src, &r).unwrap();
        let b = m.inner().travel_time(ph, &src, &r).unwrap();
        assert_eq!(a.time, b.time + term);
        assert_eq!(
            (a.dtdx, a.dtdy, a.dtdz, a.takeoff_deg),
            (b.dtdx, b.dtdy, b.dtdz, b.takeoff_deg)
        );
    }
    // An SSST cell applies through the wrapper too.
    let als = Receiver {
        id: "TW.ALS".into(),
        lat: 22.5,
        lon: 120.9,
        elev_km: 0.0,
    };
    let near = Source {
        lat: 22.3,
        lon: 120.9,
        depth_km: 5.0,
    };
    let d = m.travel_time(Phase::P, &near, &als).unwrap().time
        - m.inner().travel_time(Phase::P, &near, &als).unwrap().time;
    assert_abs_diff_eq!(d, -0.158, epsilon = 1e-7);
    // No term: unchanged.
    let other = Receiver {
        id: "XX.ZZZ".into(),
        ..r
    };
    assert_eq!(
        m.travel_time(Phase::P, &src, &other),
        m.inner().travel_time(Phase::P, &src, &other)
    );
}
