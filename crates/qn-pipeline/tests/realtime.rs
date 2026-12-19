//! The automatic monitor (`qn_pipeline::realtime`) driven as the engine
//! will drive it: every 15 s, the last `window_s` + 30 s of every channel,
//! cut as a live store would hold it.
//!
//! - The real M5.0 of 2026-09-28 off Hualien (`fixtures/gdms_m5.mseed`, 120 s
//!   of 23 CWA stations; see `fixtures/README.md`) replayed through the
//!   monitor with PhaseNet and TW-H14 1-D + station terms, as `e2e_gdms`
//!   runs the batch pipeline: one event, stable id, final at the end, at the
//!   batch pipeline's hypocentre.
//! - The same M5 at 5 s and 30 s cycles: the same picks (PhaseNet streams on
//!   an absolute grid); none within 5 s of a cut start or after a gap; time
//!   going backwards restarts the stream on the same grid.
//! - Synthetic noise (seeded) through PhaseNet: no event.
//! - A synthetic quake through PhaseNet: one event near the truth; streams
//!   that restart on gaps and when time goes backwards; too few stations.
//! - A weak synthetic quake: its clear but low-probability P onsets are
//!   picked at the recall-first thresholds (and were missed at the former
//!   P 0.5 / S 0.4); a clipped vertical is left out by the QC; vertical-only
//!   stations give their P (no S), and noise at them no event.
//! - Persistence: JSON round trip and restore.
//! - A teleseism (synthetic, IASP91 times): its P across the network make a
//!   ghost unless the sentinel, fed by distant stations, detects it first;
//!   a local quake during the detection is still an event.

mod common;

use std::collections::BTreeSet;

use common::*;
use qn_core::{Event, MagType, Pick, Station, Trace};
use qn_magnitude::{MagnitudeConfig, MlConfig};
use qn_picker::{PhaseNet, PhaseNetConfig};
use qn_pipeline::models::{ModelChoice, ModelRegistry, ResolvedModel};
use qn_pipeline::realtime::{
    AutoEvent, ChangeKind, EventChange, EventStatus, Monitor, MonitorConfig, StepReport,
    auto_event_xml, parse_auto_event_xml,
};
use qn_pipeline::resp::{RespSet, attach_responses};
use qn_pipeline::stations::StationIndex;
use qn_velocity::{BundledModel, GlobalTravelTimes};
use serde::Deserialize;

/// The travel-time catalogue's model `id`.
fn bundled(id: &str) -> BundledModel {
    BundledModel::get(id).expect("in the travel-time catalogue")
}

#[derive(Deserialize)]
struct Doc {
    window: [f64; 2],
}

fn window() -> (f64, f64) {
    let d: Doc =
        serde_json::from_str(&std::fs::read_to_string(fixtures().join("gdms_m5.json")).unwrap())
            .unwrap();
    (d.window[0], d.window[1])
}

fn fixture_traces() -> Vec<Trace> {
    qn_mseed::read_traces(&std::fs::read(fixtures().join("gdms_m5.mseed")).unwrap()).unwrap()
}

/// Every GDMS station, with the fixture's RESP epochs attached.
fn gdms_index() -> StationIndex {
    let mut all: Vec<Station> = gdms_stations();
    let resp = RespSet::load_dir(fixtures().join("resp")).unwrap();
    assert_eq!(attach_responses(&mut all, &resp), 87);
    StationIndex::new(all)
}

fn phasenet() -> PhaseNet {
    PhaseNet::from_path(
        assets().join("models/phasenet_ethz_100hz.onnx"),
        PhaseNetConfig::default(),
    )
    .unwrap()
}

fn resolve(model: BundledModel, terms: bool) -> ResolvedModel {
    ModelRegistry::new(assets().join("traveltime"))
        .resolve(&ModelChoice::new(model).with_terms(terms))
        .unwrap()
}

/// gdms-eq's service magnitude settings, as `e2e_gdms` uses them.
fn magnitudes() -> MagnitudeConfig {
    MagnitudeConfig {
        ml: Some(MlConfig {
            borehole_corr: 0.5,
            ..MlConfig::default()
        }),
        ..MagnitudeConfig::default()
    }
}

/// What a live store holding the last `keep` s would give at `now`.
fn live(traces: &[Trace], now: f64, keep: f64) -> Vec<Trace> {
    traces
        .iter()
        .filter_map(|t| t.slice(now - keep, now))
        .collect()
}

/// Steps `monitor` at `t0 + step, t0 + 2 step, …, ≤ t1` over `traces` as a
/// live store holds them, printing each cycle.
fn replay(
    monitor: &mut Monitor,
    traces: &[Trace],
    (t0, t1): (f64, f64),
    stations: &StationIndex,
    picker: &PhaseNet,
    model: &ResolvedModel,
) -> Vec<(f64, StepReport)> {
    let cfg = monitor.config().clone();
    let keep = cfg.window_s + 30.0;
    let mut out = Vec::new();
    let mut k = 1;
    while t0 + cfg.step_s * k as f64 <= t1 + 1e-9 {
        let now = t0 + cfg.step_s * k as f64;
        let r = monitor
            .step(now, &live(traces, now, keep), stations, picker, model)
            .unwrap();
        let changes: Vec<String> = r
            .changes
            .iter()
            .map(|c| format!("{:?} {} r{}", c.kind, c.event.id, c.event.revision))
            .collect();
        eprintln!(
            "  now +{:5.0} s: {:2} instruments, {:2} picked, +{:2} picks, pool {:3}, took {:6.0} ms {}",
            now - t0,
            r.instruments,
            r.instruments_picked,
            r.picks_added,
            r.pool,
            r.took.as_secs_f64() * 1e3,
            changes.join(", ")
        );
        for j in &r.judged {
            eprintln!("      {}", j.summary());
        }
        out.push((now, r));
        k += 1;
    }
    out
}

fn all_changes(steps: &[(f64, StepReport)]) -> Vec<(f64, EventChange)> {
    steps
        .iter()
        .flat_map(|(now, r)| r.changes.iter().map(move |c| (*now, c.clone())))
        .collect()
}

/// Every event's id is unique, every change of an event carries its id,
/// and revisions only grow.
fn check_ids(monitor: &Monitor, changes: &[(f64, EventChange)]) {
    let ids: BTreeSet<&str> = monitor.events().iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids.len(), monitor.events().len(), "duplicate ids");
    let created: Vec<&str> = changes
        .iter()
        .filter(|(_, c)| c.kind == ChangeKind::Created)
        .map(|(_, c)| c.event.id.as_str())
        .collect();
    assert_eq!(
        created.iter().collect::<BTreeSet<_>>().len(),
        created.len(),
        "an id created twice"
    );
    for e in monitor.events() {
        assert_eq!(e.event.id, e.id);
        let mine: Vec<&AutoEvent> = changes
            .iter()
            .filter(|(_, c)| c.event.id == e.id)
            .map(|(_, c)| &c.event)
            .collect();
        assert_eq!(mine.first().map(|c| c.revision), Some(1));
        assert!(mine.windows(2).all(|w| w[0].revision <= w[1].revision));
        assert!(mine.iter().all(|c| c.event.id == e.id));
    }
}

/// The M5.0 replayed every 15 s from the fixture's start (18:20:00) to
/// +330 s: the data end at +120 s, and the monitor keeps cycling on what it
/// has until its origin has left the 240 s window. Exactly one event and no
/// withdrawn ghost. PhaseNet streams on its grid and commits a window plus
/// 3 s behind the data, so the picks come one window later than when every
/// cycle re-ran the newest 30 s: created at +90 s (was +60 s), updated at
/// +105 s (r2) and final in the same cycle, once it had been matched twice
/// and the S waves (+ margin) had passed every online station. Its id (from
/// its first origin time) stays through every revision.
///
/// Against `process_window` over the whole 120 s (same picker, model,
/// stations and magnitudes): the monitor's grid windows fall elsewhere, so
/// its picks differ slightly (22 P 10 S against 22 P 11 S). Measured at
/// the recall-first P 0.25 / S 0.2: Δlat 0.0001°, Δlon 0.0020° (0.21 km),
/// Δdepth 0.10 km, Δt0 0.001 s; ML 5.198 against 5.181 (1.13 km, Δt0
/// 0.121 s with 22 P 9 S against 21 P 9 S at P 0.5 / S 0.4; 0.63 km, Δt0
/// 0.051 s with 23 P 11 S against 22 P 11 S before those thresholds, the
/// SNR gate and the grid).
#[test]
fn gdms_m5_replay_matches_the_batch_pipeline() {
    let (w0, w1) = window();
    let tr = fixture_traces();
    let idx = gdms_index();
    let pn = phasenet();
    let model = resolve(bundled("taiwan_h14_1d"), true);
    let cfg = MonitorConfig {
        magnitude: Some(magnitudes()),
        ..MonitorConfig::default()
    };
    let mut monitor = Monitor::new(cfg.clone()).unwrap();
    eprintln!("M5 replay (23 stations, auto picker, H14 1-D + terms):");
    let steps = replay(&mut monitor, &tr, (w0, w0 + 330.0), &idx, &pn, &model);
    let changes = all_changes(&steps);
    check_ids(&monitor, &changes);

    let picking: Vec<f64> = steps
        .iter()
        .filter(|(_, r)| r.instruments_picked > 0)
        .map(|(_, r)| r.took.as_secs_f64())
        .collect();
    let idle: Vec<f64> = steps
        .iter()
        .filter(|(_, r)| r.instruments_picked == 0)
        .map(|(_, r)| r.took.as_secs_f64())
        .collect();
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
    eprintln!(
        "cycle time: {:.0} ms mean with picking ({} cycles, 23 instruments), {:.0} ms without ({} cycles)",
        mean(&picking) * 1e3,
        picking.len(),
        mean(&idle) * 1e3,
        idle.len()
    );
    assert!(steps.iter().all(|(_, r)| !r.no_data && r.instruments == 23));
    assert_eq!(steps[0].1.instruments_picked, 0, "15 s: less than a window");
    // Every instrument runs a new grid window on every cycle that completes
    // one (with the 3 s tail after it). The grid's windows start at
    // +31.12, +46.13, +61.14, +76.15 s (k·15.01 s; the first one 20 s of
    // pre-roll into the data) and complete at +64.13, +79.14, +94.15 and
    // +109.16 s; the one at +91.16 s would need data to +124.17 s.
    for (now, r) in &steps {
        let since = (*now - w0).round() as i64;
        let expect = if [75, 90, 105, 120].contains(&since) {
            23
        } else {
            0
        };
        assert_eq!(r.instruments_picked, expect, "at +{since} s");
    }

    let events: Vec<&AutoEvent> = monitor
        .events()
        .iter()
        .filter(|e| e.status != EventStatus::Withdrawn)
        .collect();
    assert_eq!(events.len(), 1, "{:#?}", monitor.events());
    assert_eq!(monitor.events().len(), 1, "no withdrawn ghosts either");
    let e = events[0];
    assert_eq!(e.status, EventStatus::Final);
    let kinds: Vec<ChangeKind> = changes.iter().map(|(_, c)| c.kind).collect();
    assert_eq!(kinds.first(), Some(&ChangeKind::Created));
    assert_eq!(kinds.last(), Some(&ChangeKind::Finalized));
    assert_eq!(
        kinds
            .iter()
            .filter(|k| **k == ChangeKind::Finalized)
            .count(),
        1
    );
    assert!(!kinds.contains(&ChangeKind::Withdrawn));
    let (final_at, _) = changes.last().unwrap();
    let o = e.event.origin.as_ref().unwrap();
    // Finalizes as soon as theoretical P & S waves (+ margin) have passed every
    // online station, well before the full `window_s` safety horizon.
    assert!(*final_at > o.hypo.time);
    assert!(*final_at - o.hypo.time <= cfg.window_s + cfg.step_s);
    eprintln!(
        "event {} r{}: created at +{:.0} s, last update at +{:.0} s, final at +{:.0} s",
        e.id,
        e.revision,
        e.created_at - w0,
        e.updated_at - w0,
        final_at - w0
    );

    let batch = process_window(
        &tr,
        (w0, w1),
        &idx,
        &pn,
        &model,
        &WindowConfig {
            magnitude: Some(magnitudes()),
            ..WindowConfig::default()
        },
    )
    .unwrap();
    assert_eq!(batch.events.len(), 1);
    let b = batch.events[0].origin.as_ref().unwrap();
    let ml = |e: &Event| {
        e.magnitudes
            .iter()
            .find(|m| m.mag_type == MagType::ML)
            .map(|m| m.value)
    };
    let (dlat, dlon) = (
        (o.hypo.lat - b.hypo.lat).abs(),
        (o.hypo.lon - b.hypo.lon).abs(),
    );
    let dz = (o.hypo.depth_km - b.hypo.depth_km).abs();
    let dt = (o.hypo.time - b.hypo.time).abs();
    eprintln!(
        "monitor {:.4}/{:.4}/{:.2} km {} P {} S rms {:.3} ML {:?}",
        o.hypo.lat,
        o.hypo.lon,
        o.hypo.depth_km,
        o.n_p,
        o.n_s,
        o.rms,
        ml(&e.event)
    );
    eprintln!(
        "batch   {:.4}/{:.4}/{:.2} km {} P {} S rms {:.3} ML {:?}",
        b.hypo.lat,
        b.hypo.lon,
        b.hypo.depth_km,
        b.n_p,
        b.n_s,
        b.rms,
        ml(&batch.events[0])
    );
    eprintln!(
        "Δlat {dlat:.4}° Δlon {dlon:.4}° ({:.2} km) Δdepth {dz:.2} km Δt0 {dt:.3} s",
        km_between(o.hypo.lat, o.hypo.lon, b.hypo.lat, b.hypo.lon)
    );
    assert!(dlat <= 0.05 && dlon <= 0.05, "epicentre");
    assert!(dz <= 5.0, "depth");
    assert!(dt <= 1.0, "origin time");
    let (m, mb) = (ml(&e.event).expect("an ML"), ml(&batch.events[0]).unwrap());
    assert!((m - mb).abs() < 0.2, "ML {m:.3} vs {mb:.3}");

    // Persistence: every change's file reads back identical.
    for (_, c) in &changes {
        let text = auto_event_xml(&c.event);
        let back = parse_auto_event_xml(&text).unwrap();
        assert_eq!(auto_event_xml(&back), text);
        assert_eq!(
            (back.id.as_str(), back.status),
            (c.event.id.as_str(), c.event.status)
        );
    }
    // Restored after a restart in the middle of the event: still open, and
    // tracked on; restored once its origin left the window: final.
    let (open_at, last_open) = changes
        .iter()
        .rev()
        .find(|(_, c)| c.event.status == EventStatus::Open)
        .map(|(t, c)| (*t, c.event.clone()))
        .unwrap();
    let reread = parse_auto_event_xml(&auto_event_xml(&last_open)).unwrap();
    let mut again = Monitor::new(cfg.clone()).unwrap();
    assert!(again.restore(vec![reread.clone()], open_at).is_empty());
    assert_eq!(again.events()[0].status, EventStatus::Open);
    let ch = again.restore(vec![reread], o.hypo.time + cfg.window_s + cfg.step_s);
    assert_eq!(ch.len(), 1);
    assert_eq!(ch[0].kind, ChangeKind::Finalized);
    assert_eq!(ch[0].event.id, e.id);
    assert_eq!(again.events()[0].status, EventStatus::Final);
}

/// Incoherent glitches: at each station, `per_station` 2 s bursts (6 Hz,
/// `amp` counts, on all three components) at random times — impulsive
/// noise PhaseNet picks, never aligned with any hypocentre.
fn add_glitches(traces: &mut [Trace], per_station: usize, amp: f64, seed: u64) {
    let mut by_station: Vec<String> = traces.iter().map(|t| t.nslc.sta.clone()).collect();
    by_station.dedup();
    for (k, sta) in by_station.iter().enumerate() {
        let mut rng = Rng::new(seed + k as u64);
        let Some(first) = traces.iter().find(|t| &t.nslc.sta == sta) else {
            continue;
        };
        let (start, len) = (first.start, first.duration());
        let times: Vec<f64> = (0..per_station)
            .map(|_| start + 5.0 + rng.uniform() * (len - 10.0))
            .collect();
        for t in traces.iter_mut().filter(|t| &t.nslc.sta == sta) {
            for &tb in &times {
                let i0 = ((tb - t.start) * t.rate) as usize;
                for i in i0..(i0 + (2.0 * t.rate) as usize).min(t.data.len()) {
                    let dt = (i - i0) as f64 / t.rate;
                    let v = amp * (-dt / 0.4).exp() * (2.0 * std::f64::consts::PI * 6.0 * dt).sin();
                    t.data[i] += v as f32;
                }
            }
        }
    }
}

/// Five and a half minutes of seeded noise (σ 20 counts plus a 0.2 Hz
/// microseism at 14 stations) with incoherent glitches at every station:
/// PhaseNet, at its recall-first thresholds, picks many of them, and the
/// association's likelihood never makes an event of them.
#[test]
fn noise_makes_no_event() {
    let (sts, idx) = network();
    let t0 = 1_800_000_000.0;
    let mut traces = records(&h14(), &sts, &[], t0, 330.0, 2024);
    add_glitches(&mut traces, 3, 3000.0, 99);
    let model = resolve(bundled("taiwan_h14_1d"), false);
    let mut monitor = Monitor::new(MonitorConfig::default()).unwrap();
    eprintln!("noise and glitches (14 stations, auto picker):");
    let steps = replay(
        &mut monitor,
        &traces,
        (t0, t0 + 330.0),
        &idx,
        &phasenet(),
        &model,
    );
    let picks: usize = steps.iter().map(|(_, r)| r.picks_added).sum();
    let most = steps.iter().map(|(_, r)| r.pool).max().unwrap_or(0);
    eprintln!(
        "{picks} noise picks in {} cycles, at most {most} in the pool",
        steps.len()
    );
    assert!(picks >= 20, "the associator must see noise picks");
    assert!(
        steps
            .iter()
            .all(|(_, r)| r.changes.is_empty() && !r.no_data)
    );
    assert!(monitor.events().is_empty());
}

/// Dense incoherent glitches (6 per station in 330 s), where the batch
/// gate itself accepts a chance alignment of glitch picks (a matter of the
/// pipeline's quality, not of the monitor). The monitor, which associates
/// afresh every cycle, finalizes no more events than `process_window`
/// accepts over the same data: ghosts that flicker at the window's edge are
/// withdrawn, not finalized. Replayed until every origin has left the
/// window (the data end at +330 s).
#[test]
fn dense_glitches_finalize_no_more_than_the_batch_accepts() {
    let (sts, idx) = network();
    let t0 = 1_800_000_000.0;
    let mut traces = records(&h14(), &sts, &[], t0, 330.0, 2024);
    add_glitches(&mut traces, 6, 3000.0, 99);
    let model = resolve(bundled("taiwan_h14_1d"), false);
    let pn = phasenet();
    let batch = process_window(
        &traces,
        (t0, t0 + 330.0),
        &idx,
        &pn,
        &model,
        &WindowConfig::default(),
    )
    .unwrap();
    let mut monitor = Monitor::new(MonitorConfig::default()).unwrap();
    eprintln!("dense glitches (14 stations, auto picker):");
    let steps = replay(&mut monitor, &traces, (t0, t0 + 585.0), &idx, &pn, &model);
    check_ids(&monitor, &all_changes(&steps));
    let finals: Vec<&str> = monitor
        .events()
        .iter()
        .filter(|e| e.status == EventStatus::Final)
        .map(|e| e.id.as_str())
        .collect();
    let batch_ids: Vec<&str> = batch.events.iter().map(|e| e.id.as_str()).collect();
    eprintln!(
        "monitor: {} events, final {finals:?}; batch accepts {batch_ids:?}",
        monitor.events().len()
    );
    assert!(
        monitor
            .events()
            .iter()
            .all(|e| e.status != EventStatus::Open)
    );
    assert!(finals.len() <= batch.events.len());
}

/// A synthetic M~3 inside a 14-station network through PhaseNet: one event,
/// near the truth, final in the end.
#[test]
fn synthetic_quake_through_phasenet() {
    let (sts, idx) = network();
    let m = h14();
    let t0 = 1_800_000_000.0;
    let q = Quake {
        lat: 23.85,
        lon: 121.45,
        depth_km: 12.0,
        time: t0 + 100.0,
        amp: 3000.0,
    };
    let traces = records(&m, &sts, &[q], t0, 420.0, 7);
    let model = resolve(bundled("taiwan_h14_1d"), false);
    let mut monitor = Monitor::new(MonitorConfig::default()).unwrap();
    eprintln!("synthetic quake (14 stations, auto picker):");
    let steps = replay(
        &mut monitor,
        &traces,
        (t0, t0 + 420.0),
        &idx,
        &phasenet(),
        &model,
    );
    check_ids(&monitor, &all_changes(&steps));
    assert_eq!(monitor.events().len(), 1, "{:#?}", monitor.events());
    let e = &monitor.events()[0];
    assert_eq!(e.status, EventStatus::Final);
    let o = e.event.origin.as_ref().unwrap();
    let dh = km_between(o.hypo.lat, o.hypo.lon, q.lat, q.lon);
    eprintln!(
        "event {} r{}: Δh {dh:.2} km Δz {:.2} km Δt {:.3} s",
        e.id,
        e.revision,
        (o.hypo.depth_km - q.depth_km).abs(),
        (o.hypo.time - q.time).abs()
    );
    assert!(dh < 2.0 && (o.hypo.depth_km - q.depth_km).abs() < 3.0);
    assert!((o.hypo.time - q.time).abs() < 0.5);
}

/// The 2026-12-18 M 7.1 east of Hokkaido (USGS us7000u727), at a
/// synthetic time.
const TELE: (f64, f64, f64) = (44.0264, 147.6085, 79.7);

/// Geocentric distance (degrees), as travel-time tables take it.
fn geocentric_deg(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let f = 1.0 / 298.257_223_563;
    let unit = |lat: f64, lon: f64| {
        let g = ((1.0f64 - f).powi(2) * lat.to_radians().tan()).atan();
        let lo = lon.to_radians();
        [g.cos() * lo.cos(), g.cos() * lo.sin(), g.sin()]
    };
    let (a, b) = (unit(lat1, lon1), unit(lat2, lon2));
    (a[0] * b[0] + a[1] * b[1] + a[2] * b[2])
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees()
}

fn iasp91() -> GlobalTravelTimes {
    GlobalTravelTimes::load(assets().join("traveltime/global/iasp91.tt.gz")).unwrap()
}

/// Seven distant stations (Japan, Korea, China, Russia: beyond the
/// associator's 900 km of the Taiwan grid).
fn distant_stations() -> Vec<Station> {
    [
        ("S1", 35.7, 139.7),
        ("S2", 34.7, 135.5),
        ("S3", 33.6, 130.4),
        ("S4", 37.5, 127.0),
        ("S5", 43.1, 141.3),
        ("S6", 39.9, 116.4),
        ("S7", 48.5, 135.1),
    ]
    .iter()
    .map(|&(s, la, lo)| Station::new("XX", s, la, lo, 0.0))
    .collect()
}

/// A teleseism's P (IASP91, from `t0`) at every station, the distant ones
/// and the 14 of the network, and a local M~3 at `t0 + 480 s` in the
/// network (its P and S at the network only), through PhaseNet with the
/// sentinel's table or without. Returns the monitor and its cycles.
fn teleseism_run(with_table: bool, local: bool) -> (Monitor, Vec<(f64, StepReport)>, f64) {
    let (net, _) = network();
    let far = distant_stations();
    let all: Vec<Station> = far.iter().chain(&net).cloned().collect();
    let idx = StationIndex::new(all.clone());
    let table = iasp91();
    let t0 = 1_800_000_000.0;
    let quake = Quake {
        lat: 23.85,
        lon: 121.45,
        depth_km: 12.0,
        time: t0 + 480.0,
        amp: 3000.0,
    };
    let m = h14();
    let arrivals: Vec<Vec<(f64, Option<f64>, f64)>> = all
        .iter()
        .map(|st| {
            let d = geocentric_deg(TELE.0, TELE.1, st.lat, st.lon);
            let mut waves = vec![(t0 + table.p(d, TELE.2).unwrap(), None, 1500.0)];
            if local && st.id.net == "TW" {
                let r = km_between(quake.lat, quake.lon, st.lat, st.lon).hypot(quake.depth_km);
                waves.push((
                    arrival(&m, &quake, st, qn_core::Phase::P),
                    Some(arrival(&m, &quake, st, qn_core::Phase::S)),
                    quake.amp * 30.0 / r.max(5.0),
                ));
            }
            waves
        })
        .collect();
    let len = 780.0;
    let traces = records_at(&all, &arrivals, t0, len, 23);
    let model = resolve(bundled("taiwan_h14_1d"), false);
    let mut monitor = Monitor::new(MonitorConfig::default()).unwrap();
    if with_table {
        monitor.set_global_travel_times(Some(std::sync::Arc::new(table)));
    }
    let steps = replay(
        &mut monitor,
        &traces,
        (t0, t0 + len),
        &idx,
        &phasenet(),
        &model,
    );
    check_ids(&monitor, &all_changes(&steps));
    (monitor, steps, t0)
}

/// Without the table, the teleseism's P alone (no S) across the network
/// make an event under it: a ghost, deep and fitted as a plane wave.
/// With it, the sentinel detects the teleseism from the distant P before
/// its P reaches the network (near the truth), and the ghost is not an
/// event: no event at all.
#[test]
fn teleseism_ghost_without_the_sentinel_and_none_with_it() {
    eprintln!("teleseism without the sentinel:");
    let (control, _, t0) = teleseism_run(false, false);
    let ghosts: Vec<&AutoEvent> = control.events().iter().collect();
    for g in &ghosts {
        let o = g.event.origin.as_ref().unwrap();
        let pw = g
            .event
            .detection
            .as_ref()
            .and_then(|d| d.plane_wave.clone());
        eprintln!(
            "  ghost {} {:?}: {:.2}N {:.2}E {:.0} km, RMS {:.2}, plane {pw:?}",
            g.id, g.status, o.hypo.lat, o.hypo.lon, o.hypo.depth_km, o.rms
        );
    }
    assert!(!ghosts.is_empty(), "the teleseism's P make no ghost");
    assert!(ghosts.iter().all(|g| {
        g.event
            .detection
            .as_ref()
            .and_then(|d| d.plane_wave.as_ref())
            .is_some_and(|p| p.suspect && p.apparent_velocity_km_s > 9.0)
    }));
    assert!(control.teleseisms().is_empty());

    eprintln!("teleseism with the sentinel:");
    let (monitor, steps, _) = teleseism_run(true, false);
    let found: Vec<(f64, &qn_pipeline::realtime::TeleDetection)> = steps
        .iter()
        .flat_map(|(now, r)| {
            r.teleseisms
                .iter()
                .filter(|d| r.new_teleseisms.contains(&d.id))
                .map(move |d| (*now, d))
        })
        .collect();
    assert_eq!(found.len(), 1, "{found:#?}");
    let (at, d) = found[0];
    eprintln!("  {} (at +{:.0} s)", d.summary(), at - t0);
    let p_network = d.p_at_network.unwrap();
    assert!(at < p_network, "detected after the P reached the network");
    assert!(km_between(d.lat, d.lon, TELE.0, TELE.1) < 100.0);
    assert!((d.origin_time - t0).abs() < 5.0);
    assert!(d.n_stations() >= 5);
    let rejected: Vec<_> = steps
        .iter()
        .flat_map(|(_, r)| r.teleseismic_rejected.iter())
        .collect();
    for r in &rejected {
        eprintln!("  {}", r.summary());
    }
    assert!(!rejected.is_empty());
    assert!(monitor.events().is_empty(), "{:#?}", monitor.events());
    // Refitted as the other distant P and then the network's came in.
    let last = steps
        .iter()
        .rev()
        .find_map(|(_, r)| r.teleseisms.first())
        .unwrap();
    eprintln!("  last: {}", last.summary());
    assert_eq!(last.id, d.id);
    assert!(last.n_stations() >= 7 + 10, "{last:?}");
    assert!(km_between(last.lat, last.lon, TELE.0, TELE.1) < 20.0);
    assert!((last.origin_time - t0).abs() < 1.0);
}

/// A local quake two minutes after the teleseism's P crossed the network,
/// while the detection is active: still an event, near the truth, its
/// plane wave not suspect.
#[test]
fn local_quake_during_a_teleseism_is_an_event() {
    let (monitor, steps, t0) = teleseism_run(true, true);
    assert!(steps.iter().any(|(_, r)| !r.teleseisms.is_empty()));
    let events: Vec<&AutoEvent> = monitor
        .events()
        .iter()
        .filter(|e| e.status != EventStatus::Withdrawn)
        .collect();
    assert_eq!(events.len(), 1, "{:#?}", monitor.events());
    let o = events[0].event.origin.as_ref().unwrap();
    let dh = km_between(o.hypo.lat, o.hypo.lon, 23.85, 121.45);
    eprintln!(
        "local event: Δh {dh:.2} km, Δt {:.2} s, plane {:?}",
        o.hypo.time - (t0 + 480.0),
        events[0]
            .event
            .detection
            .as_ref()
            .and_then(|d| d.plane_wave.as_ref())
    );
    assert!(dh < 3.0 && (o.hypo.time - (t0 + 480.0)).abs() < 0.5);
    let plane = events[0]
        .event
        .detection
        .as_ref()
        .and_then(|d| d.plane_wave.as_ref())
        .unwrap();
    assert!(!plane.suspect);
}

/// The streams at the monitor level: no new data → nothing picked; a gap →
/// the new data are picked once they hold the 20 s pre-roll and a window;
/// time going backwards → picked again from the new data; fewer than 4
/// stations → no association.
#[test]
fn streams_gaps_time_going_back_and_too_few_stations() {
    let (sts, idx) = network();
    let t0 = 1_800_000_000.0;
    let traces = records(&h14(), &sts, &[], t0, 240.0, 11);
    let model = resolve(bundled("taiwan_h14_1d"), false);
    let picker = phasenet();
    let mut monitor = Monitor::new(MonitorConfig::default()).unwrap();
    let cut = |a: f64, b: f64| -> Vec<Trace> {
        traces
            .iter()
            .filter_map(|t| t.slice(t0 + a, t0 + b))
            .collect()
    };
    let mut step = |now: f64, tr: &[Trace]| -> StepReport {
        monitor.step(t0 + now, tr, &idx, &picker, &model).unwrap()
    };
    let r = step(60.0, &cut(0.0, 60.0));
    assert_eq!((r.instruments, r.instruments_picked), (14, 14));
    // The same data again: nothing new.
    let r = step(75.0, &cut(0.0, 60.0));
    assert_eq!(
        (r.instruments, r.instruments_picked, r.picks_added),
        (14, 0, 0)
    );
    // A 30 s gap, then 30 s of data: the stream restarts at the new data,
    // too short for its pre-roll and a window, and picks them once they are
    // long enough.
    let gap: Vec<Trace> = cut(0.0, 60.0).into_iter().chain(cut(90.0, 120.0)).collect();
    let r = step(120.0, &gap);
    assert_eq!(r.instruments_picked, 0);
    let r = step(135.0, &gap);
    assert_eq!(r.instruments_picked, 0);
    let longer: Vec<Trace> = cut(0.0, 60.0).into_iter().chain(cut(90.0, 150.0)).collect();
    let r = step(150.0, &longer);
    assert_eq!(r.instruments_picked, 14);
    // A replay restarted earlier: the data end before the streams.
    let r = step(60.0, &cut(0.0, 60.0));
    assert_eq!(r.instruments_picked, 14);
    // A station whose data stop leaves the pick step.
    let fewer: Vec<Trace> = cut(0.0, 75.0)
        .into_iter()
        .filter(|t| t.nslc.sta != "HWA")
        .collect();
    let r = step(75.0, &fewer);
    assert_eq!((r.instruments, r.instruments_picked), (13, 13));
    // Three stations: no association, reported.
    let three: Vec<Trace> = cut(0.0, 90.0)
        .into_iter()
        .filter(|t| ["EGC", "ESL", "ETM"].contains(&t.nslc.sta.as_str()))
        .collect();
    let r = step(90.0, &three);
    assert!(r.no_data);
    assert_eq!(r.instruments, 3);
    assert!(r.changes.is_empty());
    let r = step(105.0, &[]);
    assert!(r.no_data && r.instruments == 0 && r.instruments_picked == 0);
    // A non-finite time is refused.
    assert!(monitor.step(f64::NAN, &[], &idx, &picker, &model).is_err());
}

/// Every pick in `monitor`'s pool, as `(station, phase, time)`, sorted.
fn pool_picks(monitor: &Monitor) -> Vec<(String, String, f64)> {
    let mut v: Vec<(String, String, f64)> = monitor
        .pool()
        .picks()
        .iter()
        .map(|p: &Pick| (p.nslc.sta.clone(), format!("{:?}", p.phase), p.time))
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.total_cmp(&b.2)));
    v
}

/// The M5 replayed at 5 s and at 30 s cycles (and 13 s, off both grids)
/// gives the same picks to 0.01 s: PhaseNet's windows lie on an absolute
/// grid and a pick is committed only once its window and the 3 s after it
/// are in, whenever the cycle comes. (When every cycle re-ran its newest
/// 30 s, a 5 s cadence made about twice the picks of a 30 s one.)
#[test]
fn phasenet_picks_do_not_depend_on_the_cycle() {
    let (w0, _) = window();
    let tr = fixture_traces();
    let idx = gdms_index();
    let pn = phasenet();
    let model = resolve(bundled("taiwan_h14_1d"), true);
    let run = |step_s: f64| {
        let mut monitor = Monitor::new(MonitorConfig {
            step_s,
            ..MonitorConfig::default()
        })
        .unwrap();
        eprintln!("M5 every {step_s} s:");
        replay(&mut monitor, &tr, (w0, w0 + 150.0), &idx, &pn, &model);
        pool_picks(&monitor)
    };
    let thirty = run(30.0);
    assert!(thirty.len() >= 25, "{thirty:?}");
    for step_s in [5.0, 13.0] {
        let other = run(step_s);
        assert_eq!(
            other.len(),
            thirty.len(),
            "{step_s} s: {other:?}\n30 s: {thirty:?}"
        );
        for (a, b) in other.iter().zip(&thirty) {
            assert!(
                a.0 == b.0 && a.1 == b.1 && (a.2 - b.2).abs() <= 0.01,
                "{step_s} s: {a:?} against 30 s: {b:?}"
            );
        }
    }
}

/// Two synthetic quakes (+100 s and +200 s) at 14 stations; the data stop
/// at +80 s and start again at +106 s, inside the first quake's arrivals.
/// The stream restarts at each start of data and its first window begins
/// 20 s into it, so nothing is picked within 5 s of a cut start. The gap's
/// hole is picked once the data after it are in: the first quake's P that
/// arrive after +108.5 s (the gap's end plus the model's 2.5 s blinding)
/// are picked, which before the holes were picked never were; nothing
/// within 2.5 s of either side of the gap. The second quake is picked
/// whole. (When every cycle re-ran its newest data, a cut start inside a
/// coda made a pick right at it.)
#[test]
fn phasenet_picks_nothing_near_a_cut_start_and_picks_the_gaps_hole() {
    let (sts, idx) = network();
    let m = h14();
    let t0 = 1_800_000_000.0;
    let quake = |time: f64| Quake {
        lat: 23.85,
        lon: 121.45,
        depth_km: 12.0,
        time,
        amp: 3000.0,
    };
    let quakes = [quake(t0 + 100.0), quake(t0 + 200.0)];
    let traces = records(&m, &sts, &quakes, t0, 330.0, 31);
    let model = resolve(bundled("taiwan_h14_1d"), false);
    let pn = phasenet();
    let (hole0, hole1) = (t0 + 80.0, t0 + 106.0);
    let cut: Vec<Trace> = traces
        .iter()
        .flat_map(|t| [t.slice(t0, hole0), t.slice(hole1, t0 + 330.0)])
        .flatten()
        .collect();
    let mut monitor = Monitor::new(MonitorConfig::default()).unwrap();
    for k in 1..=22 {
        let now = t0 + 15.0 * k as f64;
        let live: Vec<Trace> = cut.iter().filter_map(|t| t.slice(t0, now)).collect();
        monitor.step(now, &live, &idx, &pn, &model).unwrap();
    }
    let picks = pool_picks(&monitor);
    for (sta, phase, t) in &picks {
        assert!(*t >= t0 + 5.0, "{sta} {phase} at +{:.2} s", t - t0);
        assert!(
            *t < hole0 - 2.5 || *t >= hole1 + 2.5,
            "{sta} {phase} at +{:.2} s, within 2.5 s of the gap (+80 to +106 s)",
            t - t0
        );
    }
    // The first quake's P after the gap, in its hole (the stream's own
    // first window after the restart starts at +126 s).
    let in_hole: Vec<&Station> = sts
        .iter()
        .filter(|st| {
            let tp = arrival(&m, &quakes[0], st, qn_core::Phase::P);
            tp >= hole1 + 2.5 && tp < hole1 + 20.0
        })
        .collect();
    let found = in_hole
        .iter()
        .filter(|st| {
            let tp = arrival(&m, &quakes[0], st, qn_core::Phase::P);
            picks
                .iter()
                .any(|(sta, phase, t)| sta == &st.id.sta && phase == "P" && (t - tp).abs() < 0.5)
        })
        .count();
    assert!(in_hole.len() >= 5, "{} stations", in_hole.len());
    assert_eq!(found, in_hole.len(), "{picks:?}");
    // The second quake: a P at 13 of the 14 stations (not at LAY, the
    // farthest).
    let second: BTreeSet<&str> = picks
        .iter()
        .filter(|(_, phase, t)| phase == "P" && *t > t0 + 200.0 && *t < t0 + 230.0)
        .map(|(sta, _, _)| sta.as_str())
        .collect();
    assert!(second.len() >= sts.len() - 1, "{picks:?}");
}

/// A replay that starts over (time goes backwards) restarts every
/// instrument's stream: it runs its windows again on the same grid and
/// makes the same picks, so nothing new reaches the pool.
#[test]
fn phasenet_time_going_backwards_restarts_on_the_same_grid() {
    let (w0, _) = window();
    let tr = fixture_traces();
    let idx = gdms_index();
    let pn = phasenet();
    let model = resolve(bundled("taiwan_h14_1d"), true);
    let mut monitor = Monitor::new(MonitorConfig::default()).unwrap();
    let r = monitor
        .step(w0 + 120.0, &live(&tr, w0 + 120.0, 270.0), &idx, &pn, &model)
        .unwrap();
    assert_eq!(r.instruments_picked, 23);
    let before = pool_picks(&monitor);
    assert!(!before.is_empty());
    // The same data again: nothing new.
    let r = monitor
        .step(w0 + 135.0, &live(&tr, w0 + 120.0, 270.0), &idx, &pn, &model)
        .unwrap();
    assert_eq!((r.instruments_picked, r.picks_added), (0, 0));
    // Back to +80 s, before the commit point (+91.16 s): every stream
    // restarts and re-picks the same arrivals up to +61.14 s.
    let r = monitor
        .step(w0 + 80.0, &live(&tr, w0 + 80.0, 270.0), &idx, &pn, &model)
        .unwrap();
    assert_eq!((r.instruments_picked, r.picks_added), (23, 0));
    assert_eq!(pool_picks(&monitor), before);
    // Forward again to +120 s: the rest comes back, nothing new either.
    let r = monitor
        .step(w0 + 120.0, &live(&tr, w0 + 120.0, 270.0), &idx, &pn, &model)
        .unwrap();
    assert_eq!((r.instruments_picked, r.picks_added), (23, 0));
    assert_eq!(pool_picks(&monitor), before);
}

/// Six stations of the M5 (a sparse network: 3-station associations): two
/// deliver their data a cycle before the other four. The picks of both
/// cycles meet in the pool and make one event, and the quiet cycles after
/// (no new data, nothing picked) never withdraw it; it finalizes once the
/// waves have passed every online station. (This used to exercise the
/// sparse-network 1.5 Hz / 0.2 fallback pass over added 1.05 Hz microseism;
/// the fallback is gone, docs/ASSOCIATION.md decision 2.)
#[test]
fn sparse_network_staggered_arrivals_and_quiet_cycles_keep_event_alive() {
    let tr = fixture_traces();
    let idx = gdms_index();
    let keep_sta: [&str; 6] = ["EGC", "ESL", "ETM", "HWA", "SHUL", "TWD"];
    let mut sparse: Vec<Trace> = tr
        .into_iter()
        .filter(|t| keep_sta.contains(&t.nslc.sta.as_str()))
        .collect();
    // Keep only those 6 stations that actually exist in the fixture; if fewer
    // than 5 match, take the first 6 distinct stations from the fixture.
    let mut distinct: Vec<String> = sparse.iter().map(|t| t.nslc.sta.clone()).collect();
    distinct.sort();
    distinct.dedup();
    if distinct.len() < 5 {
        let all_tr = fixture_traces();
        let mut all_sta: Vec<String> = all_tr.iter().map(|t| t.nslc.sta.clone()).collect();
        all_sta.sort();
        all_sta.dedup();
        all_sta.truncate(6);
        sparse = all_tr
            .into_iter()
            .filter(|t| all_sta.contains(&t.nslc.sta))
            .collect();
        distinct = all_sta;
    }
    assert!(distinct.len() >= 5 && distinct.len() <= 12);

    let w0 = sparse.iter().map(|t| t.start).fold(f64::INFINITY, f64::min);
    let w1 = sparse
        .iter()
        .map(|t| t.end_exclusive())
        .fold(f64::NEG_INFINITY, f64::max);
    let model = resolve(bundled("taiwan_h14_1d"), false);
    let pn = phasenet();
    let cfg = MonitorConfig {
        step_s: 30.0,
        window_s: 3600.0,
        pool_keep_s: 3600.0,
        magnitude: Some(magnitudes()),
        ..MonitorConfig::default()
    };
    let mut monitor = Monitor::new(cfg).unwrap();

    // Cycle 1: staggered arrival — first 2 stations have the earthquake, other
    // stations only have the quiet pre-event prefix (first 30 s).
    let early_sta = &distinct[..2];
    let cycle1: Vec<Trace> = sparse
        .iter()
        .filter_map(|t| {
            if early_sta.contains(&t.nslc.sta) {
                Some(t.clone())
            } else {
                t.slice(w0, w0 + 35.0)
            }
        })
        .collect();
    let r1 = monitor.step(w1, &cycle1, &idx, &pn, &model).unwrap();
    assert!(!r1.no_data);
    assert!(
        monitor
            .events()
            .iter()
            .all(|e| e.status == EventStatus::Withdrawn),
        "2 stations alone cannot locate yet"
    );

    // Cycle 2: the other stations arrive 30 s later; the pool combines Cycle
    // 1's picks with Cycle 2's to locate the event.
    let r2 = monitor.step(w1 + 30.0, &sparse, &idx, &pn, &model).unwrap();
    assert!(!r2.no_data);
    let active_after_2: Vec<&AutoEvent> = monitor
        .events()
        .iter()
        .filter(|e| e.status == EventStatus::Open)
        .collect();
    assert_eq!(
        active_after_2.len(),
        1,
        "staggered stations across cycles must combine into 1 open event: {:#?}",
        monitor.events()
    );

    // Cycles 3, 4, 5: three quiet cycles with no new data (no new window).
    // The event MUST NEVER be withdrawn; once steady (streak >= 2) and all
    // online stations' theoretical P/S waves have passed, it finalizes cleanly.
    for k in 2..=4 {
        let r = monitor
            .step(w1 + 30.0 * k as f64, &sparse, &idx, &pn, &model)
            .unwrap();
        assert_eq!(r.instruments_picked, 0);
        let withdrawn = monitor
            .events()
            .iter()
            .filter(|e| e.status == EventStatus::Withdrawn)
            .count();
        assert_eq!(
            withdrawn,
            0,
            "quiet cycle {k} must never withdraw the event: {:#?}",
            monitor.events()
        );
        let active = monitor
            .events()
            .iter()
            .filter(|e| matches!(e.status, EventStatus::Open | EventStatus::Final))
            .count();
        assert_eq!(active, 1);
    }
    assert_eq!(
        monitor.events()[0].status,
        EventStatus::Final,
        "event must finalize once theoretical P/S waves pass all online stations"
    );
}

#[test]
fn wave_passage_waits_for_online_stations_and_ignores_offline_ones() {
    let tr = fixture_traces();
    let idx = gdms_index();
    let model = resolve(bundled("taiwan_h14_1d"), true);
    let pn = phasenet();
    let (w0, w1) = window();
    let cfg = MonitorConfig {
        step_s: 30.0,
        window_s: 3600.0,
        pool_keep_s: 3600.0,
        magnitude: Some(magnitudes()),
        ..MonitorConfig::default()
    };
    let mut monitor = Monitor::new(cfg).unwrap();

    // First cut at +80 s: near stations have P/S so the event is created, while
    // farther online stations have not yet received theoretical S + 15 s.
    // (+65 s before PhaseNet streamed on a grid: data to +80 s commit the
    // picks to +61.14 s, data to +65 s only to +46.13 s, before the first P.)
    let early: Vec<Trace> = tr.iter().filter_map(|t| t.slice(w0, w0 + 80.0)).collect();
    monitor.step(w0 + 80.0, &early, &idx, &pn, &model).unwrap();
    monitor.step(w0 + 85.0, &early, &idx, &pn, &model).unwrap();
    assert_eq!(monitor.events().len(), 1);
    assert_eq!(
        monitor.events()[0].status,
        EventStatus::Open,
        "must stay Open while theoretical P/S have not passed all online stations"
    );

    // Advance all stations except one offline station (whose data ended >180 s
    // earlier) past the full 120 s record (well past theoretical S + 15 s, yet
    // 3500 s before the 1-hour window_s cap).
    let mut all_sta: Vec<String> = tr.iter().map(|t| t.nslc.sta.clone()).collect();
    all_sta.sort();
    all_sta.dedup();
    let offline_sta = all_sta.last().unwrap().clone();
    let full_with_offline: Vec<Trace> = tr
        .iter()
        .filter_map(|t| {
            if t.nslc.sta == offline_sta {
                let mut old = t.slice(w0, w0 + 35.0)?;
                old.start -= 240.0;
                Some(old)
            } else {
                Some(t.clone())
            }
        })
        .collect();
    let r = monitor
        .step(w1, &full_with_offline, &idx, &pn, &model)
        .unwrap();
    assert!(
        r.changes.iter().any(|c| c.kind == ChangeKind::Finalized),
        "must finalize as soon as P/S pass all online stations, ignoring offline station: {:#?}",
        r.changes
    );
    assert_eq!(monitor.events()[0].status, EventStatus::Final);
}

/// A PhaseNet with the thresholds before they were made recall-first (P 0.5,
/// S 0.4), and the associator's vote floor that went with them.
fn strict_phasenet() -> (PhaseNet, MonitorConfig) {
    let pn = PhaseNet::from_path(
        assets().join("models/phasenet_ethz_100hz.onnx"),
        PhaseNetConfig {
            p_threshold: 0.5,
            s_threshold: 0.4,
            ..PhaseNetConfig::default()
        },
    )
    .unwrap();
    let mut cfg = MonitorConfig::default();
    cfg.locate.assoc.min_prob = 0.4;
    (pn, cfg)
}

/// The stations whose P is in `monitor`'s pool within 0.5 s of `q`'s.
fn p_picked(monitor: &Monitor, sts: &[Station], q: &Quake) -> BTreeSet<String> {
    let picks = pool_picks(monitor);
    let m = h14();
    sts.iter()
        .filter(|st| {
            let tp = arrival(&m, q, st, qn_core::Phase::P);
            picks
                .iter()
                .any(|(s, ph, t)| s == &st.id.sta && ph == "P" && (t - tp).abs() < 0.5)
        })
        .map(|st| st.id.sta.clone())
        .collect()
}

/// A weak quake (a tenth of `synthetic_quake_through_phasenet`'s) in seeded
/// noise, streamed live: beyond 50 km its P onsets are clear (1–8 Hz SNR 5
/// to 10) but PhaseNet gives them only 0.25–0.6. The recall-first defaults
/// pick the P at all 13 stations within 110 km (not at LAY, 200 km, where
/// it is at the noise); the former thresholds missed 4 of them (ECB, EHP,
/// STY, YUS). Both find the event; the extra picks join it.
#[test]
fn weak_onsets_are_picked_at_the_recall_first_thresholds() {
    let (sts, idx) = network();
    let m = h14();
    let t0 = 1_800_000_000.0;
    let q = Quake {
        lat: 23.85,
        lon: 121.45,
        depth_km: 12.0,
        time: t0 + 100.0,
        amp: 400.0,
    };
    let traces = records(&m, &sts, &[q], t0, 420.0, 7);
    let model = resolve(bundled("taiwan_h14_1d"), false);
    let (strict, strict_cfg) = strict_phasenet();
    let mut found = Vec::new();
    for (name, pn, cfg) in [
        ("recall-first", phasenet(), MonitorConfig::default()),
        ("strict", strict, strict_cfg),
    ] {
        let mut monitor = Monitor::new(cfg).unwrap();
        eprintln!("weak quake, {name} thresholds:");
        let steps = replay(&mut monitor, &traces, (t0, t0 + 420.0), &idx, &pn, &model);
        check_ids(&monitor, &all_changes(&steps));
        assert_eq!(monitor.events().len(), 1, "{name}: {:#?}", monitor.events());
        let e = &monitor.events()[0];
        assert_eq!(e.status, EventStatus::Final);
        let o = e.event.origin.as_ref().unwrap();
        let dh = km_between(o.hypo.lat, o.hypo.lon, q.lat, q.lon);
        let picked = p_picked(&monitor, &sts, &q);
        eprintln!(
            "{name}: P at {} stations {picked:?}, event Δh {dh:.2} km Δz {:.2} km, {} arrivals",
            picked.len(),
            (o.hypo.depth_km - q.depth_km).abs(),
            o.arrivals.len()
        );
        assert!(dh < 3.0 && (o.hypo.depth_km - q.depth_km).abs() < 5.0);
        found.push(picked);
    }
    let (recall_first, strict) = (&found[0], &found[1]);
    assert!(strict.is_subset(recall_first));
    assert!(recall_first.len() >= 12, "{recall_first:?}");
    assert!(recall_first.len() >= strict.len() + 3, "{strict:?}");
}

/// The synthetic M~3 with every other station vertical-only (its
/// horizontals dropped): the monitor picks their P, as the desk does (Z on
/// all three channels), and no S from them; one event near the truth.
/// Noise and glitches at 14 vertical-only stations make no event.
#[test]
fn vertical_only_stations_are_picked_live_for_their_p() {
    let (sts, idx) = network();
    let m = h14();
    let t0 = 1_800_000_000.0;
    let q = Quake {
        lat: 23.85,
        lon: 121.45,
        depth_km: 12.0,
        time: t0 + 100.0,
        amp: 3000.0,
    };
    let vertical: BTreeSet<&str> = sts.iter().step_by(2).map(|s| s.id.sta.as_str()).collect();
    let traces: Vec<Trace> = records(&m, &sts, &[q], t0, 420.0, 7)
        .into_iter()
        .filter(|t| t.nslc.cha.ends_with('Z') || !vertical.contains(t.nslc.sta.as_str()))
        .collect();
    let model = resolve(bundled("taiwan_h14_1d"), false);
    let mut monitor = Monitor::new(MonitorConfig::default()).unwrap();
    let steps = replay(
        &mut monitor,
        &traces,
        (t0, t0 + 420.0),
        &idx,
        &phasenet(),
        &model,
    );
    assert!(steps.iter().all(|(_, r)| r.instruments == sts.len()));
    let picks = pool_picks(&monitor);
    let p_at = p_picked(&monitor, &sts, &q);
    for sta in &vertical {
        assert!(
            picks.iter().all(|(s, ph, _)| s != sta || ph == "P"),
            "an S at vertical-only {sta}: {picks:?}"
        );
    }
    let vertical_p = vertical.iter().filter(|s| p_at.contains(**s)).count();
    eprintln!(
        "P at {} stations, {vertical_p} of {} vertical-only",
        p_at.len(),
        vertical.len()
    );
    assert!(vertical_p >= vertical.len() - 1, "{p_at:?}");
    assert_eq!(monitor.events().len(), 1, "{:#?}", monitor.events());
    let o = monitor.events()[0].event.origin.as_ref().unwrap();
    assert!(km_between(o.hypo.lat, o.hypo.lon, q.lat, q.lon) < 3.0);

    let mut noise: Vec<Trace> = records(&m, &sts, &[], t0, 330.0, 2024)
        .into_iter()
        .filter(|t| t.nslc.cha.ends_with('Z'))
        .collect();
    add_glitches(&mut noise, 3, 3000.0, 99);
    let mut monitor = Monitor::new(MonitorConfig::default()).unwrap();
    let steps = replay(
        &mut monitor,
        &noise,
        (t0, t0 + 330.0),
        &idx,
        &phasenet(),
        &model,
    );
    let picks: usize = steps.iter().map(|(_, r)| r.picks_added).sum();
    eprintln!("{picks} noise picks at 14 vertical-only stations");
    assert!(picks >= 10, "the associator must see noise picks");
    assert!(monitor.events().is_empty());
}

/// A vertical pinned at its rails (QC: clipped) is not picked live, as the
/// desk's auto-pick leaves it out: PhaseNet runs no window on it, while the
/// other 13 stations still make the event.
#[test]
fn a_clipped_vertical_is_not_picked_live() {
    let (sts, idx) = network();
    let m = h14();
    let t0 = 1_800_000_000.0;
    let q = Quake {
        lat: 23.85,
        lon: 121.45,
        depth_km: 12.0,
        time: t0 + 100.0,
        amp: 3000.0,
    };
    let mut traces = records(&m, &sts, &[q], t0, 420.0, 7);
    let z = traces
        .iter_mut()
        .find(|t| t.nslc.sta == "ESL" && t.nslc.cha == "HHZ")
        .unwrap();
    for v in z.data.iter_mut() {
        *v = (*v * 10.0).clamp(-200.0, 200.0);
    }
    assert_eq!(
        qn_pipeline::qc::check_trace_qc(z),
        Some(qn_pipeline::qc::QcIssue::Clipped)
    );
    let model = resolve(bundled("taiwan_h14_1d"), false);
    let mut monitor = Monitor::new(MonitorConfig::default()).unwrap();
    let steps = replay(
        &mut monitor,
        &traces,
        (t0, t0 + 420.0),
        &idx,
        &phasenet(),
        &model,
    );
    assert!(steps.iter().all(|(_, r)| r.instruments == sts.len()));
    let most = steps.iter().map(|(_, r)| r.instruments_picked).max();
    assert_eq!(most, Some(sts.len() - 1));
    let picks = pool_picks(&monitor);
    assert!(picks.iter().all(|(sta, _, _)| sta != "ESL"), "{picks:?}");
    assert_eq!(monitor.events().len(), 1, "{:#?}", monitor.events());
    let o = monitor.events()[0].event.origin.as_ref().unwrap();
    assert!(km_between(o.hypo.lat, o.hypo.lon, q.lat, q.lon) < 3.0);
}
