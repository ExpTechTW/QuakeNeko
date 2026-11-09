//! The RESP parser against gdms-eq's `internal/resp` (Go) on the CWA RESP
//! files of the real-data fixture's 87 channels (`fixtures/resp/`, trimmed
//! to the epoch in force on 2026-09-28; `fixtures/resp_golden.json`, made by
//! `fixtures/gen/go/respgolden`, which also checked that the trimmed files
//! parse exactly as the originals).

use std::path::Path;

use num_complex::Complex64;
use qn_core::{Nslc, ResponseUnits, Station};
use qn_pipeline::resp::{RespSet, attach_responses};
use serde::Deserialize;

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct GoEpoch {
    Key: String,
    Start: Option<f64>,
    End: Option<f64>,
    Sensitivity: f64,
    FreqHz: f64,
    InputUnit: String,
    A0: f64,
    Poles: Option<Vec<[f64; 2]>>,
    Zeros: Option<Vec<[f64; 2]>>,
    Velocity: bool,
    Acceleration: bool,
    Resp1Hz: [f64; 2],
}

#[derive(Deserialize)]
struct Golden {
    at: f64,
    epochs: Vec<GoEpoch>,
}

fn fixtures() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

#[test]
fn cwa_resp_matches_gdms_eq() {
    let g: Golden = serde_json::from_str(
        &std::fs::read_to_string(fixtures().join("resp_golden.json")).unwrap(),
    )
    .unwrap();
    let set = RespSet::load_dir(fixtures().join("resp")).unwrap();
    assert_eq!(set.len(), 87);
    assert_eq!(g.epochs.len(), 87);
    for e in &g.epochs {
        let f: Vec<&str> = e.Key.split('.').collect();
        let n = Nslc::new("TW", f[0], f[1], f[2]);
        let r = set
            .at(&n, g.at)
            .unwrap_or_else(|| panic!("{} missing", e.Key));
        assert_eq!(r.nslc, n);
        assert_eq!(r.start, e.Start, "{}", e.Key);
        assert_eq!(r.end, e.End, "{}", e.Key);
        assert_eq!(r.sensitivity, e.Sensitivity, "{}", e.Key);
        assert_eq!(r.sensitivity_freq, e.FreqHz, "{}", e.Key);
        assert_eq!(r.input_units, e.InputUnit, "{}", e.Key);
        assert_eq!(r.a0, e.A0, "{}", e.Key);
        let cx = |v: &Option<Vec<[f64; 2]>>| -> Vec<Complex64> {
            v.iter()
                .flatten()
                .map(|p| Complex64::new(p[0], p[1]))
                .collect()
        };
        assert_eq!(r.poles, cx(&e.Poles), "{}", e.Key);
        assert_eq!(r.zeros, cx(&e.Zeros), "{}", e.Key);
        assert_eq!(
            r.units() == ResponseUnits::Velocity,
            e.Velocity,
            "{}",
            e.Key
        );
        assert_eq!(
            r.units() == ResponseUnits::Acceleration,
            e.Acceleration,
            "{}",
            e.Key
        );
        let h = r.response(1.0);
        let want = Complex64::new(e.Resp1Hz[0], e.Resp1Hz[1]);
        assert!(
            (h - want).norm() <= 1e-9 * want.norm(),
            "{}: {h} vs {want}",
            e.Key
        );
        assert!(!r.hertz);
    }
}

#[test]
fn attaches_to_station_metadata() {
    let set = RespSet::load_dir(fixtures().join("resp")).unwrap();
    let mut sts = vec![
        Station::new("TW", "SHUL", 23.7875, 121.5627, 0.0),
        Station::new("TW", "EGC", 23.7078, 121.5476, 0.0),
    ];
    assert_eq!(attach_responses(&mut sts, &set), 6 + 3);
    let ch = sts[0]
        .channel(&Nslc::new("TW", "SHUL", "10", "HNZ"), Some(1_790_619_645.0))
        .unwrap();
    assert!(ch.sensitivity.unwrap() > 0.0);
    assert_eq!(ch.units, ResponseUnits::Acceleration);
    let bh = sts[0]
        .channel(&Nslc::new("TW", "SHUL", "00", "HH1"), None)
        .unwrap();
    assert_eq!(bh.units, ResponseUnits::Velocity);
    assert!(bh.paz.is_some());
}
