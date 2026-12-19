//! The associator against gdms-eq's `internal/assoc` (Go) on the scene of
//! its own test: two overlapping events and 50 noise picks over Taiwan's
//! CWASN stations (`fixtures/assoc_golden.json`, made by
//! `fixtures/gen/go/assocgolden`). Every candidate the grid offers — in
//! order, with its node, origin time, seed, picks and score — must be
//! gdms-eq's, for a consumer that accepts everything and for one that
//! rejects, uses and absorbs (which exercises the stale re-search).

use std::path::Path;

use qn_core::Phase;
use qn_pipeline::assoc::{AssocConfig, AssocGrid, AssocPick, AssocStation, Candidate};
use qn_velocity::LayeredModel;
use serde::Deserialize;

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct GoStation {
    Code: String,
    Lat: f64,
    Lon: f64,
    ElevKm: f64,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct GoPick {
    Sta: usize,
    Phase: String,
    T: f64,
    Prob: f64,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct GoEvent {
    Lat: f64,
    Lon: f64,
    Depth: f64,
    T0: f64,
    Score: f64,
    Seed: usize,
    Picks: Vec<usize>,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct Golden {
    Stations: Vec<GoStation>,
    Picks: Vec<GoPick>,
    Nodes: usize,
    accept_all: Vec<GoEvent>,
    mixed: Vec<GoEvent>,
}

fn load() -> (Golden, Vec<AssocStation>, Vec<AssocPick>, AssocGrid) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(dir.join("tests/fixtures/assoc_golden.json")).unwrap();
    let g: Golden = serde_json::from_str(&text).unwrap();
    let stations: Vec<AssocStation> = g
        .Stations
        .iter()
        .map(|s| AssocStation {
            code: s.Code.clone(),
            lat: s.Lat,
            lon: s.Lon,
            elev_km: s.ElevKm,
        })
        .collect();
    let picks: Vec<AssocPick> = g
        .Picks
        .iter()
        .map(|p| AssocPick {
            sta: p.Sta,
            phase: if p.Phase == "P" { Phase::P } else { Phase::S },
            t: p.T,
            prob: p.Prob,
        })
        .collect();
    let model = LayeredModel::load_vel(
        dir.join("../../assets/traveltime/regional/taiwan/taiwan_h14_1d.vel.gz"),
    )
    .unwrap();
    let grid = AssocGrid::new(&model, &stations, &AssocConfig::default(), None).unwrap();
    (g, stations, picks, grid)
}

fn compare(label: &str, got: &[Candidate], want: &[GoEvent]) {
    assert_eq!(got.len(), want.len(), "{label}: candidates offered");
    for (i, (a, b)) in got.iter().zip(want).enumerate() {
        // (serde_json's default float parsing may be off by an ulp from Go's text)
        let node = (a.lat - b.Lat)
            .abs()
            .max((a.lon - b.Lon).abs())
            .max((a.depth - b.Depth).abs());
        assert!(
            node < 1e-9,
            "{label} #{i}: node {:?} vs {:?}",
            (a.lat, a.lon, a.depth),
            (b.Lat, b.Lon, b.Depth)
        );
        assert_eq!(a.seed, b.Seed, "{label} #{i}: seed");
        assert_eq!(a.picks, b.Picks, "{label} #{i}: picks");
        assert!(
            (a.t0 - b.T0).abs() < 1e-9,
            "{label} #{i}: t0 {} vs {}",
            a.t0,
            b.T0
        );
        assert!(
            (a.score - b.Score).abs() < 1e-9,
            "{label} #{i}: score {} vs {}",
            a.score,
            b.Score
        );
    }
}

#[test]
fn grid_matches_gdms_eq() {
    let (g, stations, _, grid) = load();
    assert_eq!(grid.nodes(), g.Nodes);
    assert_eq!(grid.stations(), stations.len());
}

#[test]
fn accept_all_matches_gdms_eq() {
    let (g, _, picks, grid) = load();
    let mut offered = Vec::new();
    let accepted = grid
        .run(&picks, |c| {
            offered.push(c.clone());
            Some((c.picks.clone(), Vec::new()))
        })
        .unwrap();
    compare("accept all", &offered, &g.accept_all);
    assert_eq!(accepted, offered);
    // The two real events come first, best first (gdms-eq's own test).
    assert!(offered[0].picks.len() > 150 && offered[1].picks.len() > 150);
}

#[test]
fn mixed_consumer_matches_gdms_eq() {
    let (g, _, picks, grid) = load();
    let mut offered = Vec::new();
    let accepted = grid
        .run(&picks, |c| {
            offered.push(c.clone());
            if c.picks.len() < 10 {
                return None;
            }
            let mut used = Vec::new();
            let mut abs = Vec::new();
            for (i, &k) in c.picks.iter().enumerate() {
                if i % 2 == 0 {
                    used.push(k);
                } else {
                    abs.push(k);
                }
            }
            let ts = picks[c.seed].t;
            for (k, p) in picks.iter().enumerate() {
                let d = p.t - ts;
                if (-1.0..=1.0).contains(&d) {
                    abs.push(k);
                }
            }
            Some((used, abs))
        })
        .unwrap();
    compare("mixed", &offered, &g.mixed);
    assert_eq!(accepted.len(), 2);
}
