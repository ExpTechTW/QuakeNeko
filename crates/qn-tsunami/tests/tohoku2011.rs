//! The tsunami of 11 March 2011 against four deep-sea buoys.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use qn_tsunami::outcome::Frame;
use qn_tsunami::run::Watch;
use qn_tsunami::setup::{Area, Entry, GaugePoint, RunRequest, SourceRequest};
use qn_tsunami::{Fault, FaultReference, ModelId, Outcome, Progress, Request, World};

const FAULTS: &str = include_str!("fixtures/tohoku2011/faults.csv");
const DART: &str = include_str!("fixtures/tohoku2011/dart.csv");
/// The records hold the shaking of the sea floor before this time.
const SHAKING_S: f64 = 1200.0;

struct Buoy {
    name: String,
    lat: f64,
    lon: f64,
    /// Residual sea level, m, every minute from the origin.
    eta: Vec<f64>,
}

fn fields(line: &str) -> Vec<&str> {
    line.split(',').collect()
}

fn faults() -> Vec<Fault> {
    FAULTS
        .lines()
        .skip(1)
        .map(|line| {
            let v: Vec<f64> = fields(line)[1..]
                .iter()
                .map(|v| v.parse().unwrap())
                .collect();
            Fault {
                lat: v[0],
                lon: v[1],
                depth_km: v[2],
                reference: FaultReference::TopCorner,
                length_km: v[3],
                width_km: v[4],
                strike: v[5],
                dip: v[6],
                rake: v[7],
                slip_m: v[8],
                start_s: 0.0,
                rise_s: 0.0,
            }
        })
        .collect()
}

fn buoys() -> Vec<Buoy> {
    let mut buoys: Vec<Buoy> = Vec::new();
    for line in DART.lines().skip(1) {
        let v = fields(line);
        if buoys.last().is_none_or(|b| b.name != v[0]) {
            buoys.push(Buoy {
                name: v[0].into(),
                lat: v[1].parse().unwrap(),
                lon: v[2].parse().unwrap(),
                eta: Vec::new(),
            });
        }
        buoys.last_mut().unwrap().eta.push(v[4].parse().unwrap());
    }
    buoys
}

struct Quiet;
impl Watch for Quiet {
    fn progress(&mut self, _: Progress) {}
    fn frame(&mut self, _: &Frame) {}
}

fn simulate(model: ModelId, buoys: &[Buoy]) -> Outcome {
    let packs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/tsunami");
    let world = World::open(&packs, Path::new("/nonexistent")).unwrap();
    assert!(world.missing.is_empty());
    let request = Request {
        source: SourceRequest {
            lat: Some(Entry::user(38.322)),
            lon: Some(Entry::user(142.369)),
            mw: Some(Entry::user(9.0)),
            faults: faults(),
            ..SourceRequest::default()
        },
        run: RunRequest {
            model: Some(Entry::user(model)),
            detail: Some(Entry::user(qn_tsunami::setup::Detail::Fast)),
            area: Some(Entry::user(Area {
                west: 128.0,
                east: 162.0,
                south: 22.0,
                north: 50.0,
            })),
            hours: Some(Entry::user(4.0)),
            gauges: buoys
                .iter()
                .map(|b| GaugePoint {
                    name: b.name.clone(),
                    lat: b.lat,
                    lon: b.lon,
                })
                .collect(),
            ..RunRequest::default()
        },
    };
    let setup = qn_tsunami::resolve(&request, Some(&world)).unwrap();
    let outcome = qn_tsunami::run(&setup, &world, &mut Quiet, &AtomicBool::new(false)).unwrap();
    // What the form says of the cost beforehand.
    let steps = qn_tsunami::resolve::estimate_steps(&setup, Some(&world.bathymetry)) as f64;
    let ratio = steps / outcome.diagnostics.steps as f64;
    assert!((0.85..1.1).contains(&ratio), "{ratio}");
    outcome
}

/// Highest value after the shaking and its time in minutes.
fn peak(step_s: f64, eta: impl Iterator<Item = f64>) -> (f64, f64) {
    eta.enumerate()
        .map(|(k, v)| (v, k as f64 * step_s))
        .filter(|&(_, t)| t > SHAKING_S)
        .fold((f64::MIN, 0.0), |a, b| if b.0 > a.0 { b } else { a })
}

fn check(model: ModelId) {
    let buoys = buoys();
    let outcome = simulate(model, &buoys);
    let d = &outcome.diagnostics;
    println!(
        "{model:?}: {} cells, {} steps of {:.2} s, {:.1} s",
        d.cells, d.steps, d.step_s, d.elapsed_s
    );
    for b in &buoys {
        let g = outcome.gauges.iter().find(|g| g.name == b.name).unwrap();
        let seen = peak(60.0, b.eta.iter().copied());
        let solved = peak(g.step_s, g.eta.iter().map(|&v| f64::from(v)));
        println!(
            "  {}: {:.2} m at {:.0} min, observed {:.2} m at {:.0} min",
            b.name,
            solved.0,
            solved.1 / 60.0,
            seen.0,
            seen.1 / 60.0
        );
        assert!((solved.0 / seen.0 - 1.0).abs() < 0.35, "{}", b.name);
        assert!((solved.1 - seen.1).abs() < 600.0, "{}", b.name);
    }
}

/// Every model with the same earthquake; takes a while.
#[test]
#[ignore = "a survey of all models, for a release build"]
fn every_model_agrees_with_the_buoys() {
    for model in &qn_tsunami::model::MODELS {
        check(model.id);
    }
}

#[test]
fn tunami_n2_agrees_with_the_buoys() {
    check(ModelId::TunamiN2);
}
