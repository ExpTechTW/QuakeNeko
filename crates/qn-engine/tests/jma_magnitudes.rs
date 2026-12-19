//! Magnitudes of the 2026-12-18 M7.1 east of Hokkaido (USGS us7000u727,
//! Mww 7.1; JMA Mj 7.2) from JMA strong-motion records, read the way the
//! app reads them (`waveform_io`), measured the way the review desk does
//! (`compute_magnitudes_full`) — nothing located here: the USGS epicentre at
//! JMA's 40 km depth, P and S from the IASP91 table, one P pick per station
//! at the predicted time.
//!
//! The records are not committed (193 files, 137 MB): the test is ignored
//! and reads the folder named by `QN_JMA_ACC_DIR` (the `*_acc.csv` files of
//! JMA's strong-motion download); `QN_JMA_VERBOSE` lists every station's
//! reading. Run with
//! `QN_JMA_ACC_DIR=… cargo test -p qn-engine --test jma_magnitudes -- --ignored --nocapture`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use qn_core::traveltime::{Receiver, Source, TravelTime, TravelTimeModel};
use qn_core::{Event, Hypocenter, MagType, Nslc, Origin, Phase, Pick, Station, Trace, geo};
use qn_magnitude::{MagnitudeConfig, median, spread};
use qn_pipeline::magnitude::{compute_magnitudes_full, magnitude_report};
use qn_velocity::GlobalTravelTimes;

/// USGS origin time, 2026-12-18 12:54:45.853 UTC.
const ORIGIN: f64 = 1_797_598_485.853;
const LAT: f64 = 44.0264;
const LON: f64 = 147.6085;
/// JMA's depth (USGS: 79.7 km).
const DEPTH_KM: f64 = 40.0;

/// IASP91 first arrivals as a travel-time model (times only).
struct Iasp91(GlobalTravelTimes);

impl TravelTimeModel for Iasp91 {
    fn name(&self) -> &str {
        "iasp91"
    }

    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        let deg = geo::distance_km(src.lat, src.lon, rcv.lat, rcv.lon) / geo::KM_PER_DEG;
        Some(TravelTime {
            time: self.0.time(phase, deg, src.depth_km)?,
            dtdx: f64::NAN,
            dtdy: f64::NAN,
            dtdz: f64::NAN,
            takeoff_deg: f64::NAN,
        })
    }
}

fn read_folder(dir: &Path) -> (Vec<Station>, Vec<Trace>) {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("QN_JMA_ACC_DIR is a folder")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.to_string_lossy().ends_with("_acc.csv"))
        .collect();
    files.sort();
    let (mut stations, mut traces) = (Vec::new(), Vec::new());
    for path in &files {
        let bytes = std::fs::read(path).expect("readable record");
        let loaded = qn_engine::waveform_io::read_waveform_file(path, &bytes)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        stations.extend(loaded.stations);
        traces.extend(loaded.traces);
    }
    (stations, traces)
}

/// The JMA records give Mj near JMA's 7.2 with no strong trend with
/// distance; ML, ML* and Md say why they cannot be read.
#[test]
#[ignore = "needs the JMA strong-motion records (QN_JMA_ACC_DIR), not committed"]
fn hokkaido_m7_mj_from_jma_records() {
    let Some(dir) = std::env::var_os("QN_JMA_ACC_DIR") else {
        eprintln!("QN_JMA_ACC_DIR not set: nothing to read");
        return;
    };
    let (stations, traces) = read_folder(Path::new(&dir));
    println!("{} stations, {} traces", stations.len(), traces.len());
    let table =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime/global/iasp91.tt.gz");
    let model = Iasp91(GlobalTravelTimes::load(&table).expect("IASP91 table"));
    let hypo = Hypocenter {
        time: ORIGIN,
        lat: LAT,
        lon: LON,
        depth_km: DEPTH_KM,
    };
    let src = Source {
        lat: LAT,
        lon: LON,
        depth_km: DEPTH_KM,
    };
    let picks: Vec<Pick> = stations
        .iter()
        .filter_map(|s| {
            let rcv = Receiver {
                id: s.id.to_string(),
                lat: s.lat,
                lon: s.lon,
                elev_km: s.elev_km(),
            };
            let tp = model.travel_time(Phase::P, &src, &rcv)?.time;
            Some(Pick::manual(
                Nslc::new(&s.id.net, &s.id.sta, "", "HNZ"),
                Phase::P,
                ORIGIN + tp,
            ))
        })
        .collect();
    let event = Event {
        origin: Some(Origin {
            hypo,
            ..Default::default()
        }),
        picks,
        ..Default::default()
    };
    let cfg = MagnitudeConfig::default();
    let outcome =
        compute_magnitudes_full(&event, &stations, &traces, Some(&model), &[], &cfg, None);
    let report = magnitude_report(&event, &stations, &traces, Some(&model), &[], &cfg);

    for m in &outcome.magnitudes {
        println!(
            "{:<4} {:.2} ±{:.2} ({} stations)",
            m.mag_type.to_string(),
            m.value,
            m.uncertainty,
            m.n_used()
        );
    }
    for d in &outcome.diagnostics {
        println!(
            "{:<4} not read: {} {} ({}/{})",
            d.mag_type,
            d.reason,
            d.detail.as_deref().unwrap_or(""),
            d.n_valid,
            d.min_stations
        );
    }
    for q in &outcome.qualifiers {
        println!("flags {q:?}");
    }
    // Skip reasons by kind (the text after `ID: `, numbers dropped).
    let kinds = |skipped: &[String]| {
        let mut by: BTreeMap<String, usize> = BTreeMap::new();
        for s in skipped {
            let why = s.split_once(": ").map_or(s.as_str(), |(_, r)| r);
            let kind: String = why
                .split(" (")
                .next()
                .unwrap_or(why)
                .chars()
                .map(|c| {
                    if c.is_ascii_digit() || c == '.' {
                        '#'
                    } else {
                        c
                    }
                })
                .collect();
            *by.entry(kind).or_default() += 1;
        }
        by
    };
    if let Some(ml) = &report.ml {
        println!("ML skips: {:?}", kinds(&ml.skipped));
    }
    if let Some(md) = &report.md {
        println!("Md skips: {:?}", kinds(&md.skipped));
    }
    let mj = report.mj.as_ref().expect("Mj configured");
    println!("Mj skips: {:?}", kinds(&mj.skipped));

    if std::env::var_os("QN_JMA_VERBOSE").is_some() {
        for r in &mj.stations {
            println!(
                "  {} {:7.1} km  A_N {:8.1}  A_E {:8.1} μm  Mj {:.3}",
                r.station, r.delta_km, r.amp_n_um, r.amp_e_um, r.mj
            );
        }
    }
    let values: Vec<f64> = mj.stations.iter().map(|r| r.mj).collect();
    let (m, sd) = (median(&values), spread(&values));
    println!(
        "Mj median {m:.2} ±{sd:.2} from {} stations ({} record-limited)",
        values.len(),
        mj.record_limited
    );
    for (lo, hi) in [
        (0.0, 300.0),
        (300.0, 500.0),
        (500.0, 700.0),
        (700.0, 900.0),
        (900.0, 1100.0),
        (1100.0, 2000.0),
    ] {
        let band: Vec<f64> = mj
            .stations
            .iter()
            .filter(|r| r.delta_km >= lo && r.delta_km < hi)
            .map(|r| r.mj)
            .collect();
        if !band.is_empty() {
            println!(
                "  {lo:>4.0}–{hi:<4.0} km: median {:.2} ±{:.2} (n {})",
                median(&band),
                spread(&band),
                band.len()
            );
        }
    }

    let reported = outcome
        .magnitudes
        .iter()
        .find(|m| m.mag_type == MagType::Mj)
        .expect("an Mj");
    assert!((reported.value - m).abs() < 1e-12);
    assert!(values.len() >= 50, "{} stations", values.len());
    assert!((m - 7.2).abs() < 0.4, "Mj {m:.2} vs JMA 7.2");
    // The shallow formula at JMA's 40 km, inside Japan: no flag.
    assert!(!outcome.qualifiers.iter().any(|q| q.mag_type == "Mj"));
    // ML and Md cannot be read from triggered records, and say why.
    for t in ["ML", "Md"] {
        let d = outcome
            .diagnostics
            .iter()
            .find(|d| d.mag_type == t)
            .unwrap_or_else(|| panic!("{t} diagnosed"));
        assert_ne!(d.reason, "insufficient_waveform", "{t}: {d:?}");
    }
}
