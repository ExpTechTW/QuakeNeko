//! End to end on real data against gdms-eq: the M5.0 of 2026-09-28 18:20 UTC
//! off Hualien, 120 s of 15 CWA stations (17 instruments, raw counts,
//! `fixtures/gdms_m5.mseed`) with their RESP responses (`fixtures/resp/`).
//! QuakeNeko's pipeline — PhaseNet → association → location with rescans →
//! ML — is compared with gdms-eq's catalogue entry for the event and with
//! gdms-eq's own picks and station magnitudes (`fixtures/gdms_m5.json`; see
//! `fixtures/README.md` for how they were made and the tolerances).

mod common;

use std::collections::BTreeMap;
use std::time::Duration;

use common::*;
use qn_core::{Event, MagType, Phase, Pick, Station};
use qn_magnitude::{MagnitudeConfig, MlConfig};
use qn_picker::{PhaseNet, PhaseNetConfig};
use qn_pipeline::models::{ModelChoice, ModelRegistry, ResolvedModel};
use qn_pipeline::resp::{RespSet, attach_responses};
use qn_pipeline::stations::StationIndex;
use qn_velocity::{BuildParams, BundledModel};
use serde::Deserialize;

/// The travel-time catalogue's model `id`.
fn bundled(id: &str) -> BundledModel {
    BundledModel::get(id).expect("in the travel-time catalogue")
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct GoPick {
    Station: String,
    Phase: String,
    Time: f64,
    Prob: f64,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct GoAmp {
    Station: String,
    Instrument: String,
    ML: Option<f64>,
    Used: bool,
}

/// One of the `full` run's located phases.
#[derive(Deserialize)]
#[allow(non_snake_case)]
struct GoPhase {
    Instrument: String,
    Phase: String,
    Time: f64,
    WeightCode: u8,
}

#[derive(Deserialize)]
struct Hypo {
    lat: f64,
    lon: f64,
    depth_km: f64,
    ml: Option<f64>,
}

#[derive(Deserialize)]
struct Doc {
    stations: Vec<String>,
    window: [f64; 2],
    catalogue: Hypo,
    rerun: BTreeMap<String, Hypo>,
    solve: BTreeMap<String, Hypo>,
    amplitudes: Vec<GoAmp>,
    picks: Vec<GoPick>,
    phases: Vec<GoPhase>,
}

/// gdms-eq picked the hour from 17:54:00 with PhaseNet windows every 1501
/// samples (3001 − 1500 overlap); 18:20:01.04 = 17:54:00 + 104 × 15.01 s puts
/// QuakeNeko's windows on the same grid.
const ALIGN_S: f64 = 1.04;

fn doc() -> Doc {
    serde_json::from_str(&std::fs::read_to_string(fixtures().join("gdms_m5.json")).unwrap())
        .unwrap()
}

fn traces() -> Vec<qn_core::Trace> {
    qn_mseed::read_traces(&std::fs::read(fixtures().join("gdms_m5.mseed")).unwrap()).unwrap()
}

/// Every GDMS station, with the fixture's RESP epochs attached.
fn stations() -> (Vec<Station>, StationIndex) {
    let mut all = gdms_stations();
    let resp = RespSet::load_dir(fixtures().join("resp")).unwrap();
    assert_eq!(attach_responses(&mut all, &resp), 87);
    let idx = StationIndex::new(all.clone());
    (all, idx)
}

/// PhaseNet as gdms-eq picks: thresholds 0.3/0.3, no SNR gate, no S-near-P
/// rule. QuakeNeko's defaults (P 0.25 / S 0.2, SNR ≥ 2, docs/ASSOCIATION.md)
/// differ by the gates; its former P 0.5 / S 0.4 still made the one event
/// here, but with fewer phases than gdms-eq's pick pool: measured on its
/// grid, 22 P 7 S at 22 stations against 23 P 13 S at 23.
fn phasenet() -> PhaseNet {
    PhaseNet::from_path(
        assets().join("models/phasenet_ethz_100hz.onnx"),
        PhaseNetConfig {
            p_threshold: 0.3,
            s_threshold: 0.3,
            min_snr: 0.0,
            s_near_p_s: 0.0,
            ..PhaseNetConfig::default()
        },
    )
    .unwrap()
}

fn config() -> WindowConfig {
    WindowConfig {
        magnitude: Some(MagnitudeConfig {
            // gdms-eq's service settings (MLBoreholeCorr).
            ml: Some(MlConfig {
                borehole_corr: 0.5,
                ..MlConfig::default()
            }),
            ..MagnitudeConfig::default()
        }),
        ..WindowConfig::default()
    }
}

fn h14_terms() -> ResolvedModel {
    ModelRegistry::new(assets().join("traveltime"))
        .resolve(&ModelChoice::new(bundled("taiwan_h14_1d")).with_terms(true))
        .unwrap()
}

/// The whole pipeline over the fixture from `align` s after its start.
fn run(model: &ResolvedModel, align: f64) -> (Doc, WindowOutput) {
    let d = doc();
    let tr = traces();
    let (_, idx) = stations();
    let out = process_window(
        &tr,
        (d.window[0] + align, d.window[1]),
        &idx,
        &phasenet(),
        model,
        &config(),
    )
    .unwrap();
    (d, out)
}

fn the_event(out: &WindowOutput) -> &Event {
    assert_eq!(out.events.len(), 1, "{:#?}", out.events);
    &out.events[0]
}

/// (epicentre km, |depth| km) between the event and a reference.
fn offsets(e: &Event, h: &Hypo) -> (f64, f64) {
    let o = e.origin.as_ref().unwrap();
    (
        km_between(o.hypo.lat, o.hypo.lon, h.lat, h.lon),
        (o.hypo.depth_km - h.depth_km).abs(),
    )
}

fn ml(e: &Event) -> &qn_core::Magnitude {
    e.magnitudes
        .iter()
        .find(|m| m.mag_type == MagType::ML)
        .expect("an ML")
}

/// Per gdms-eq pick: the time difference of QuakeNeko's nearest pick of
/// the same station and phase within 0.5 s (`None`: no such pick).
fn pick_differences(d: &Doc, picks: &[Pick]) -> Vec<(f64, Option<f64>)> {
    d.picks
        .iter()
        .map(|g| {
            let phase = if g.Phase == "P" { Phase::P } else { Phase::S };
            let near = picks
                .iter()
                .filter(|p| p.phase == phase && p.nslc.sta == g.Station)
                .map(|p| p.time - g.Time)
                .min_by(|a, b| a.abs().total_cmp(&b.abs()))
                .filter(|dt| dt.abs() < 0.5);
            match near {
                Some(dt) => eprintln!(
                    "  {} {} {:6.2} s: Δt {:+.4} s",
                    g.Station,
                    g.Phase,
                    g.Time - d.window[0],
                    dt
                ),
                None => eprintln!(
                    "  {} {} {:6.2} s (p {:.2}): no QuakeNeko pick",
                    g.Station,
                    g.Phase,
                    g.Time - d.window[0],
                    g.Prob
                ),
            }
            (g.Time, near)
        })
        .collect()
}

/// With its windows on gdms-eq's grid, PhaseNet reproduces gdms-eq's picks:
/// to 1 ms until the last 30 s of the record (where gdms-eq still had
/// windows reaching past it), to 0.05 s after. Started 1.04 s off that grid
/// (the fixture's own start) the picks move by up to ~0.09 s — PhaseNet's
/// stacked probabilities depend on where its windows fall.
#[test]
fn phasenet_picks_match_gdms_eq() {
    let d = doc();
    let tr = traces();
    let insts = qn_pipeline::grouping::group_traces(
        &tr,
        Some((d.window[0] + ALIGN_S, d.window[1])),
        &qn_pipeline::grouping::GroupConfig::default(),
    )
    .unwrap();
    assert_eq!(insts.len(), d.stations.len());
    // The instruments gdms-eq picks: the borehole broadband where there is one.
    let ids: Vec<String> = insts.iter().map(|i| i.id()).collect();
    for want in [
        "SHUL.00.HH",
        "HWA.00.HH",
        "EAH.00.HH",
        "ESA.10.HN",
        "EGC.10.HL",
    ] {
        assert!(ids.iter().any(|i| i == want), "{want} not among {ids:?}");
    }
    let pn = phasenet();
    let cfg = qn_pipeline::autopick::AutoPickConfig::default();
    let aligned = qn_pipeline::autopick::auto_pick(&pn, &insts, &cfg);
    assert_eq!(aligned.failures().count(), 0);
    let tail = d.window[1] - 30.0;
    let mut worst = (0.0f64, 0.0f64);
    for (t, dt) in pick_differences(&d, &aligned.picks) {
        if t < d.window[0] + 16.0 {
            continue; // within the first window, which gdms-eq's earlier windows also covered
        }
        let dt = dt.expect("every gdms-eq pick has a QuakeNeko pick").abs();
        if t < tail {
            worst.0 = worst.0.max(dt);
        } else {
            worst.1 = worst.1.max(dt);
        }
    }
    eprintln!(
        "aligned: worst {:.4} s before the last 30 s, {:.4} s in it",
        worst.0, worst.1
    );
    assert!(worst.0 < 0.001 && worst.1 < 0.05);

    // The fixture's own start, 1.04 s off the grid.
    let insts = qn_pipeline::grouping::group_traces(
        &tr,
        Some((d.window[0], d.window[1])),
        &qn_pipeline::grouping::GroupConfig::default(),
    )
    .unwrap();
    let off = qn_pipeline::autopick::auto_pick(&pn, &insts, &cfg);
    let diffs = pick_differences(&d, &off.picks);
    let event: Vec<f64> = diffs
        .iter()
        .filter(|(t, _)| *t > d.window[0] + 45.0 && *t < d.window[0] + 82.0)
        .map(|(_, dt)| dt.expect("event pick matched").abs())
        .collect();
    let within = event.iter().filter(|dt| **dt <= 0.05).count();
    let worst = event.iter().copied().fold(0.0, f64::max);
    eprintln!(
        "off-grid: {} event picks, {within} within 0.05 s, worst {worst:.4} s",
        event.len()
    );
    assert_eq!(event.len(), 36);
    assert!(worst < 0.1 && within as f64 >= 0.8 * event.len() as f64);
}

/// The pipeline on the same picks as gdms-eq (windows on its grid), in the
/// same model with the same station terms, against gdms-eq's associator →
/// locator → rescan → relocate (`pipeline.Solve`) on its own picks at these
/// 23 stations — and against its catalogue, located with all ~70 stations
/// in the 3-D model.
#[test]
fn pipeline_matches_gdms_eq_1d_with_terms() {
    let (d, out) = run(&h14_terms(), ALIGN_S);
    let e = the_event(&out);
    let o = e.origin.as_ref().unwrap();
    let s = &d.solve["1d_terms"];
    let (dh, dz) = offsets(e, s);
    let (ch, cz) = offsets(e, &d.catalogue);
    let m = ml(e);
    eprintln!(
        "QuakeNeko H14 1-D + terms: {:.4}/{:.4}/{:.2} km, {} P {} S at {} stations, rms {:.3}, ERH {:.2} ERZ {:.2}; ML {:.3} ({} st)",
        o.hypo.lat,
        o.hypo.lon,
        o.hypo.depth_km,
        o.n_p,
        o.n_s,
        o.n_stations,
        o.rms,
        o.erh_km,
        o.erz_km,
        m.value,
        m.n_used()
    );
    eprintln!("  vs gdms-eq Solve (same stations, model, terms): Δh {dh:.3} km Δz {dz:.3} km");
    eprintln!(
        "  vs catalogue (3-D, all stations): Δh {ch:.2} km Δz {cz:.2} km ΔML {:+.3}",
        m.value - d.catalogue.ml.unwrap()
    );
    let (rh, rz) = offsets(e, &d.rerun["1d_terms"]);
    eprintln!("  vs gdms-eq's hour in this model (all stations): Δh {rh:.2} km Δz {rz:.2} km");
    assert_eq!(o.n_stations, 23);
    assert!(dh < 0.5 && dz < 0.5, "Δh {dh:.3} Δz {dz:.3}");
    // 1-D against the 3-D catalogue: gdms-eq's own Solve on these stations
    // is 1.0 km / 8.1 km from it in 1-D and 0.3 km / 1.8 km in 3-D.
    assert!(ch < 3.0, "epicentre {ch:.2} km from the catalogue");
    assert!(cz < 9.0, "depth {cz:.2} km from the catalogue");
    // ML: the catalogue's is the mean of ~60 stations; these 23 average
    // 0.05 lower in gdms-eq's own readings.
    assert!(
        (m.value - d.catalogue.ml.unwrap()).abs() < 0.2,
        "ML {:.3}",
        m.value
    );
    let mut worst = 0.0f64;
    let mut compared = 0;
    for sm in &m.station_magnitudes {
        let Some(g) = d.amplitudes.iter().find(|a| a.Station == sm.station.sta) else {
            continue;
        };
        let Some(gml) = g.ML else { continue };
        eprintln!(
            "  {} ML {:.3} vs gdms-eq {} {:.3} ({})",
            sm.station.sta,
            sm.value,
            g.Instrument,
            gml,
            if g.Used { "used" } else { "unused" }
        );
        worst = worst.max((sm.value - gml).abs());
        compared += 1;
    }
    eprintln!("  station ML: {compared} compared, worst difference {worst:.3}");
    assert!(compared >= 20);
    assert!(worst < 0.1);
}

/// The rescan step on real data: an analyst event picked at the six
/// nearest stations, rescanned on PhaseNet's curves, gains the other
/// stations' arrivals at PhaseNet's own pick times, and relocates near where
/// the automatic pipeline does.
#[test]
fn rescan_on_phasenet_curves() {
    let (_, idx) = stations();
    let d = doc();
    let tr = traces();
    let insts = qn_pipeline::grouping::group_traces(
        &tr,
        Some((d.window[0] + ALIGN_S, d.window[1])),
        &qn_pipeline::grouping::GroupConfig::default(),
    )
    .unwrap();
    let cfg = qn_pipeline::autopick::AutoPickConfig {
        keep_curves: true,
        ..Default::default()
    };
    let auto = qn_pipeline::autopick::auto_pick(&phasenet(), &insts, &cfg);
    let curves = auto.curves();
    assert_eq!(curves.len(), 23);
    let near = ["SHUL", "EGC", "HWA", "ESL", "ETM", "ECB"];
    let mut e = Event::default();
    for p in &auto.picks {
        if near.contains(&p.nslc.sta.as_str())
            && p.time > d.window[0] + 45.0
            && p.time < d.window[0] + 70.0
        {
            e.picks.push(p.clone());
        }
    }
    assert_eq!(e.picks.len(), 11, "{:?}", e.picks); // HWA has no S
    let model = h14_terms();
    let rc = qn_pipeline::locate::RescanConfig::default();
    let r = locate_with_rescan(
        &e,
        &idx,
        &model,
        &qn_locate::LocateConfig::default(),
        None,
        &[qn_pipeline::locate::RescanSource::Curves(&curves)],
        &rc,
    )
    .unwrap();
    assert_eq!(r.passes, 2);
    let added_p = r.added.iter().filter(|p| p.phase == Phase::P).count();
    eprintln!("curves rescan: {} added ({added_p} P)", r.added.len());
    assert_eq!(added_p, 17, "every other station's P");
    let mut worst = 0.0f64;
    for p in &r.added {
        let q = auto
            .picks
            .iter()
            .filter(|q| q.phase == p.phase && q.nslc.sta == p.nslc.sta)
            .map(|q| (q.time - p.time).abs())
            .fold(f64::INFINITY, f64::min);
        if p.probability.unwrap_or(0.0) >= 0.3 {
            if q > 0.005 {
                eprintln!(
                    "  {} {} p {:?}: {q:.4} s from the auto picker's pick",
                    p.nslc, p.phase, p.probability
                );
            }
            worst = worst.max(q);
        }
    }
    eprintln!("  added picks vs the auto picker's own: worst {worst:.4} s");
    assert!(worst < 0.005);
    let o = r.event.origin.as_ref().unwrap();
    let (dh, dz) = offsets(&r.event, &d.solve["1d_terms"]);
    eprintln!(
        "  relocated {:.4}/{:.4}/{:.2}: vs Solve Δh {dh:.2} Δz {dz:.2}",
        o.hypo.lat, o.hypo.lon, o.hypo.depth_km
    );
    // The curves also give S peaks below PhaseNet's 0.3 threshold (weight
    // 3), which gdms-eq's pick pool lacks: close to, not at, its solution.
    assert!(dh < 3.0 && dz < 3.0);
    // One rescan by hand: from the first location, only what is missing.
    let first = qn_pipeline::locate::locate_with_model(
        &e,
        &idx,
        &model,
        &qn_locate::LocateConfig::default(),
        None,
    )
    .unwrap();
    let found = qn_pipeline::locate::rescan(
        &e,
        &first,
        &idx,
        &model,
        &[qn_pipeline::locate::RescanSource::Picks(&auto.picks)],
        &rc,
    );
    assert!(found.len() >= 17);
    assert!(found.iter().all(|p| !near.contains(&p.nslc.sta.as_str())));
    assert!(found.windows(2).all(|w| w[0].time <= w[1].time));
}

/// From the fixture's own start (picks within ~0.09 s of gdms-eq's) the
/// solution stays within a kilometre or so of gdms-eq's.
#[test]
fn pipeline_off_grid_and_other_models() {
    let (d, out) = run(&h14_terms(), 0.0);
    let e = the_event(&out);
    let (dh, dz) = offsets(e, &d.solve["1d_terms"]);
    let (ch, cz) = offsets(e, &d.catalogue);
    eprintln!(
        "off-grid H14 1-D + terms: vs Solve Δh {dh:.2} Δz {dz:.2}; vs catalogue Δh {ch:.2} Δz {cz:.2}"
    );
    assert!(dh < 1.5 && dz < 1.5);
    assert!((ml(e).value - d.catalogue.ml.unwrap()).abs() < 0.2);
    let model = ModelRegistry::new(assets().join("traveltime"))
        .resolve(&ModelChoice::new(bundled("taiwan_1d")).with_terms(true))
        .unwrap();
    let (d, out) = run(&model, ALIGN_S);
    let (ch, cz) = offsets(the_event(&out), &d.catalogue);
    eprintln!("Taiwan 1-D + terms vs catalogue: Δh {ch:.2} km Δz {cz:.2} km");
    assert!(ch < 5.0 && cz < 9.0);
}

/// With TW-PS-H14's 3-D tables (built in the background: ~10 s per station
/// in a release build, far longer in a debug build) and the station terms,
/// as gdms-eq's catalogue was located.
#[test]
#[ignore = "builds 23 stations' 3-D tables (minutes; run with --release)"]
fn pipeline_matches_gdms_eq_3d_with_terms() {
    let cache = std::env::temp_dir().join("qn-pipeline-tt3d-test");
    let reg = ModelRegistry::with_table_cache(
        assets().join("traveltime"),
        &cache,
        BuildParams::default(),
        8,
    )
    .unwrap();
    let d = doc();
    let (all, _) = stations();
    let want: Vec<Station> = all
        .into_iter()
        .filter(|s| d.stations.contains(&s.id.sta))
        .collect();
    assert_eq!(reg.request_tables(&want), 23);
    // Immediately: nothing ready, the 1-D fallback answers.
    let early = reg
        .resolve(&ModelChoice::new(bundled("tw_ps_h14")).with_terms(true))
        .unwrap();
    let p = reg.table_progress();
    eprintln!(
        "just asked: {p:?}, {} tables in the snapshot",
        early.tables_ready()
    );
    assert_eq!(p.requested, 23);
    assert!(reg.wait_for_tables(Duration::from_secs(3600)));
    let p = reg.table_progress();
    assert_eq!((p.ready, p.failed, p.pending), (23, 0, 0), "{p:?}");
    let model = reg
        .resolve(&ModelChoice::new(bundled("tw_ps_h14")).with_terms(true))
        .unwrap();
    assert_eq!(model.tables_ready(), 23);
    let (d, out) = run(&model, ALIGN_S);
    let e = the_event(&out);
    let o = e.origin.as_ref().unwrap();
    let (dh, dz) = offsets(e, &d.solve["3d_terms"]);
    let (ch, cz) = offsets(e, &d.catalogue);
    eprintln!(
        "3-D + terms: {:.4}/{:.4}/{:.2} km {} P {} S; vs Solve Δh {dh:.3} Δz {dz:.3}; vs catalogue Δh {ch:.2} Δz {cz:.2}; ML {:.3}",
        o.hypo.lat,
        o.hypo.lon,
        o.hypo.depth_km,
        o.n_p,
        o.n_s,
        ml(e).value
    );
    assert!(dh < 0.5 && dz < 0.5);
    assert!(ch < 2.0 && cz < 3.0);
    assert!((ml(e).value - d.catalogue.ml.unwrap()).abs() < 0.2);
}

/// Diagnostic: QuakeNeko's PhaseNet on the same span gdms-eq picked
/// (17:54:00–19:06:00 of the archive hour, not the fixture's 120 s) gives
/// gdms-eq's picks to within a few milliseconds — so the larger differences
/// of the 120-s fixture come from the window, not the picker. Needs the
/// decompressed hourly archive: `QN_GDMS_HOUR=<surface.mseed>:<borehole.mseed>`
/// (`zstd -d ../gdms-eq/20260928_18_{surface,borehole}.mseed.zst`).
#[test]
#[ignore = "needs gdms-eq's decompressed hourly archive (QN_GDMS_HOUR)"]
fn phasenet_on_the_whole_hour_matches_gdms_eq() {
    let Ok(paths) = std::env::var("QN_GDMS_HOUR") else {
        eprintln!("QN_GDMS_HOUR not set");
        return;
    };
    let d = doc();
    let mut tr = Vec::new();
    for p in paths.split(':') {
        let all = qn_mseed::read_traces(&std::fs::read(p).unwrap()).unwrap();
        tr.extend(all.into_iter().filter(|t| d.stations.contains(&t.nslc.sta)));
    }
    let span: Vec<f64> = std::env::var("QN_SPAN")
        .unwrap_or_else(|_| "-1560,2760".into())
        .split(',')
        .map(|v| v.parse().unwrap())
        .collect();
    let from = d.window[0] + span[0]; // 17:54:00, gdms-eq's picking start
    let to = d.window[0] + span[1]; // 19:06:00
    let insts = qn_pipeline::grouping::group_traces(
        &tr,
        Some((from, to)),
        &qn_pipeline::grouping::GroupConfig::default(),
    )
    .unwrap();
    assert_eq!(insts.len(), d.stations.len());
    let r = qn_pipeline::autopick::auto_pick(
        &phasenet(),
        &insts,
        &qn_pipeline::autopick::AutoPickConfig::default(),
    );
    let diffs = pick_differences(&d, &r.picks);
    let worst = diffs
        .iter()
        .map(|(_, dt)| dt.expect("matched").abs())
        .fold(0.0, f64::max);
    eprintln!("whole hour: worst {worst:.5} s");
    assert!(worst < 0.001);
}

/// The desk's locate of gdms-eq's 129 phases of the M5.0 (P and S at 70
/// stations to 335 km, with gdms-eq's weight codes): the chosen model's
/// solution (H14 1-D with station terms) is kept, exactly as the chosen
/// model alone gives it.
///
/// Only just: measured, its misfit is 0.962 s and AK135's 0.949 s, kept by
/// [`qn_pipeline::locate::GLOBAL_MISFIT_RATIO`] (AK135 would need < 0.866
/// s). Both models leave ±1–2.4 s at the 150–335 km stations (the full run
/// used the 3-D tables and SSST terms); AK135 fits the S of the near
/// stations worse.
#[test]
fn the_desk_keeps_the_taiwan_model_for_the_m5() {
    use qn_locate::LocateConfig;
    use qn_pipeline::locate::{DeskModels, locate_desk, locate_regional, locate_with_model};

    let d = doc();
    let (_, idx) = stations();
    let picks: Vec<Pick> = d
        .phases
        .iter()
        .map(|g| {
            let parts: Vec<&str> = g.Instrument.split('.').collect();
            let phase = if g.Phase == "P" { Phase::P } else { Phase::S };
            let mut p = Pick::manual(
                qn_core::Nslc::new("TW", parts[0], parts[1], &format!("{}Z", parts[2])),
                phase,
                g.Time,
            );
            p.weight = g.WeightCode;
            p
        })
        .collect();
    assert_eq!(picks.len(), 129);
    let event = Event {
        picks,
        ..Default::default()
    };
    let registry = ModelRegistry::new(assets().join("traveltime"));
    let choice = ModelChoice::new(bundled("taiwan_h14_1d")).with_terms(true);
    let chosen = registry.resolve(&choice).unwrap();
    let global = registry.resolve_global(&choice, bundled("ak135")).unwrap();
    let cfg = LocateConfig::default();
    let time = |f: &dyn Fn()| {
        let t = std::time::Instant::now();
        f();
        t.elapsed().as_secs_f64() * 1e3
    };
    // No other region's model holds Taiwan's network: the desk weighs the
    // chosen model against AK135 alone.
    let picked = qn_pipeline::locate::picked_positions(&event, &idx);
    assert!(
        registry
            .resolve_other_regions(&choice, &picked, None)
            .is_empty()
    );
    let models = DeskModels {
        chosen: &chosen,
        validity: chosen.validity.as_ref(),
        others: &[],
        global: &global,
    };
    let own = locate_with_model(&event, &idx, &chosen, &cfg, None).unwrap();
    let desk = locate_desk(&event, &idx, &models, &cfg, None).unwrap();
    let (c, g) = (desk.chosen_misfit.unwrap(), desk.global_misfit.unwrap());
    let ms_chosen = time(&|| {
        locate_with_model(&event, &idx, &chosen, &cfg, None).unwrap();
    });
    let ms_global = time(&|| {
        locate_regional(&event, &idx, &global, &cfg, None).unwrap();
    });
    let ms_desk = time(&|| {
        locate_desk(&event, &idx, &models, &cfg, None).unwrap();
    });
    eprintln!(
        "M5.0: misfit {} {c:.3} s, AK135 {g:.3} s; chosen {ms_chosen:.1} ms, AK135 {ms_global:.1} ms, \
         desk {ms_desk:.1} ms; AK135 at {:?}",
        chosen.name(),
        locate_regional(&event, &idx, &global, &cfg, None)
            .unwrap()
            .hypo
    );
    assert!(chosen.validity.is_some());
    assert!(!desk.global() && !desk.outside, "chosen {c} s, AK135 {g} s");
    assert_eq!(desk.origin, own);
    assert!((c - 0.962).abs() < 0.01, "{c}");
    assert!((g - 0.949).abs() < 0.01, "{g}");
    assert!(
        g >= qn_pipeline::locate::GLOBAL_MISFIT_RATIO * c,
        "{g} vs {c}"
    );
}
