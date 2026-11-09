//! End to end on synthetic data: a Taiwan-like network (14 CWA stations)
//! records two overlapping earthquakes in noise, generated in the
//! TW-PS-H14 1-D model with a seeded PRNG (`common::records`). STA/LTA
//! auto-picks → association → location (with rescans) must recover both
//! hypocentres; analyst picks at the model's times must locate exactly;
//! rescanning a sparse manual event must find the missing stations; and the
//! exports must round-trip.

mod common;

use common::*;
use qn_core::{Event, Hypocenter, Phase, Pick, PickSource};
use qn_locate::LocateConfig;
use qn_picker::{Picker, StaLtaConfig, StaLtaPicker};
use qn_pipeline::autopick::{AutoPickConfig, auto_pick};
use qn_pipeline::event_json::{event_from_json, event_to_json};
use qn_pipeline::grouping::{GroupConfig, group_traces};
use qn_pipeline::hypo71::{Hypo71Options, hypo71_phase_cards, hypo71_summary_line};
use qn_pipeline::locate::{RescanConfig, RescanSource, locate_with_rescan};
use qn_pipeline::models::{ModelChoice, ModelRegistry};
use qn_pipeline::mseed_export::{MseedOptions, export_event_mseed};
use qn_pipeline::quakeml::quakeml;
use qn_pipeline::workflow::{WindowConfig, process_window};
use qn_velocity::BundledModel;

const T0: f64 = 1_800_000_000.0;

fn quakes() -> [Quake; 2] {
    [
        Quake {
            lat: 23.85,
            lon: 121.45,
            depth_km: 12.0,
            time: T0 + 30.0,
            amp: 3000.0,
        },
        Quake {
            lat: 24.15,
            lon: 121.15,
            depth_km: 8.0,
            time: T0 + 52.0,
            amp: 2500.0,
        },
    ]
}

fn registry() -> ModelRegistry {
    ModelRegistry::new(assets().join("velocity"))
}

fn stalta() -> Picker {
    Picker::from(StaLtaPicker::new(StaLtaConfig::default()).unwrap())
}

#[test]
fn autopick_associate_locate_two_quakes() {
    let m = h14();
    let (sts, idx) = network();
    let qs = quakes();
    let traces = records(&m, &sts, &qs, T0, 120.0, 42);
    let model = registry()
        .resolve(&ModelChoice::new(BundledModel::TaiwanH14_1D))
        .unwrap();
    let out = process_window(
        &traces,
        (T0, T0 + 120.0),
        &idx,
        &stalta(),
        &model,
        &WindowConfig::default(),
    )
    .unwrap();
    assert_eq!(out.picks.stations.len(), 14);
    assert_eq!(out.picks.failures().count(), 0);
    // P picks of the first quake: every station, within 0.1 s.
    let mut worst = 0.0f64;
    for st in &sts {
        let tp = arrival(&m, &qs[0], st, Phase::P);
        let best = out
            .picks
            .picks
            .iter()
            .filter(|p| p.phase == Phase::P && p.nslc.sta == st.id.sta)
            .map(|p| (p.time - tp).abs())
            .fold(f64::INFINITY, f64::min);
        assert!(best < 0.1, "{}: P off by {best:.3} s", st.id);
        worst = worst.max(best);
    }
    eprintln!("first quake: worst P pick error {worst:.3} s");
    assert_eq!(out.events.len(), 2, "{:#?}", out.events);
    for (e, q) in out.events.iter().zip(&qs) {
        let o = e.origin.as_ref().unwrap();
        let dh = km_between(o.hypo.lat, o.hypo.lon, q.lat, q.lon);
        let dz = (o.hypo.depth_km - q.depth_km).abs();
        let dt = (o.hypo.time - q.time).abs();
        eprintln!(
            "event {}: {:.4}/{:.4}/{:.2} km ({} P, {} S, rms {:.3}): Δh {dh:.2} km, Δz {dz:.2} km, Δt {dt:.3} s",
            e.id, o.hypo.lat, o.hypo.lon, o.hypo.depth_km, o.n_p, o.n_s, o.rms
        );
        // Picks are within ~0.03 s of the model's times, so the solution is
        // within tens of metres; the bounds leave room for platform maths.
        assert!(dh < 0.5, "epicentre {dh:.2} km off");
        assert!(dz < 1.0, "depth {dz:.2} km off");
        assert!(dt < 0.1, "origin time {dt:.3} s off");
        assert!(o.n_p >= 8, "{} P", o.n_p);
        assert_eq!(o.velocity_model, "Taiwan H14 1-D");
        // every pick of the event is the event's own
        for p in &e.picks {
            let st = idx.get(&p.nslc.station_id()).unwrap();
            let truth = arrival(&m, q, st, p.phase);
            assert!(
                (p.time - truth).abs() < 1.0,
                "{} {} misassociated",
                p.nslc,
                p.phase
            );
        }
    }
}

/// Analyst picks at the model's own times (rounded to 10 ms) locate the
/// quake almost exactly, in any model choice, through the registry.
#[test]
fn manual_picks_locate_exactly() {
    let m = h14();
    let (sts, idx) = network();
    let q = quakes()[0];
    let mut e = Event::default();
    for st in &sts {
        for (ph, cha) in [(Phase::P, "HHZ"), (Phase::S, "HHN")] {
            let t = (arrival(&m, &q, st, ph) * 100.0).round() / 100.0;
            e.picks.push(Pick::manual(
                qn_core::Nslc::new("TW", &st.id.sta, "", cha),
                ph,
                t,
            ));
        }
    }
    let reg = registry();
    let choice = ModelChoice::new(BundledModel::TaiwanH14_1D);
    let o = reg
        .locate_event(&e, &idx, &choice, &LocateConfig::default())
        .unwrap();
    let dh = km_between(o.hypo.lat, o.hypo.lon, q.lat, q.lon);
    let dz = (o.hypo.depth_km - q.depth_km).abs();
    eprintln!("manual: Δh {dh:.3} km Δz {dz:.3} km rms {:.4}", o.rms);
    assert!(dh < 0.2 && dz < 0.3 && (o.hypo.time - q.time).abs() < 0.05);
    assert!(o.n_phases() >= 26, "{}", o.n_phases()); // beyond XFAR (150 km) counts nothing
    assert!(o.rms < 0.02);
    // Another model moves it, but sensibly.
    let o2 = reg
        .locate_event(
            &e,
            &idx,
            &ModelChoice::new(BundledModel::Taiwan1D),
            &LocateConfig::default(),
        )
        .unwrap();
    assert!(km_between(o2.hypo.lat, o2.hypo.lon, q.lat, q.lon) < 5.0);
    // Predicted arrivals for display match the model.
    let arr = reg.theoretical_arrivals(&choice, &o.hypo, &idx).unwrap();
    assert_eq!(arr.len(), 28);
    for a in &arr {
        let st = idx
            .get(&qn_core::StationId::parse(&a.receiver_id).unwrap())
            .unwrap();
        let truth = arrival(&m, &q, st, a.phase);
        assert!(
            (a.time - truth).abs() < 0.05,
            "{} {}",
            a.receiver_id,
            a.phase
        );
    }
}

/// A manual event picked at five stations: rescanning the auto-picks (or
/// the waveforms by AIC) brings in the other stations' arrivals.
#[test]
fn rescan_fills_missing_stations() {
    let m = h14();
    let (sts, idx) = network();
    let q = quakes()[0];
    let traces = records(&m, &sts, &[q], T0, 120.0, 7);
    let insts = group_traces(&traces, Some((T0, T0 + 120.0)), &GroupConfig::default()).unwrap();
    let auto = auto_pick(
        &stalta(),
        &insts,
        Some(&idx),
        None,
        &AutoPickConfig::default(),
    );
    let mut e = Event::default();
    for st in sts.iter().take(5) {
        for ph in [Phase::P, Phase::S] {
            let t = arrival(&m, &q, st, ph);
            let cha = if ph == Phase::P { "HHZ" } else { "HHN" };
            e.picks.push(Pick::manual(
                qn_core::Nslc::new("TW", &st.id.sta, "", cha),
                ph,
                t,
            ));
        }
    }
    let model = registry()
        .resolve(&ModelChoice::new(BundledModel::TaiwanH14_1D))
        .unwrap();
    let cfg = RescanConfig::default();
    let r = locate_with_rescan(
        &e,
        &idx,
        &model,
        &LocateConfig::default(),
        None,
        &[RescanSource::Picks(&auto.picks)],
        &cfg,
    )
    .unwrap();
    assert_eq!(r.passes, 2);
    let stations: std::collections::BTreeSet<_> =
        r.event.picks.iter().map(|p| p.nslc.sta.clone()).collect();
    assert_eq!(stations.len(), 14, "{stations:?}");
    assert!(r.added.len() >= 9);
    assert!(r.added.iter().all(|p| p.source == PickSource::StaLta));
    // the analyst's picks are kept as they were
    for p in &e.picks {
        assert!(r.event.picks.contains(p));
    }
    let o = r.event.origin.as_ref().unwrap();
    assert!(km_between(o.hypo.lat, o.hypo.lon, q.lat, q.lon) < 1.0);
    // Waveform rescan (AIC) finds P where there is no pick pool.
    let w = locate_with_rescan(
        &e,
        &idx,
        &model,
        &LocateConfig::default(),
        None,
        &[RescanSource::Waveforms(&insts)],
        &cfg,
    )
    .unwrap();
    let added_p = w.added.iter().filter(|p| p.phase == Phase::P).count();
    assert!(added_p >= 8, "{added_p} P added by AIC");
    for p in &w.added {
        let st = idx.get(&p.nslc.station_id()).unwrap();
        assert!(
            (p.time - arrival(&m, &q, st, Phase::P)).abs() < 0.1,
            "{}",
            p.nslc
        );
    }
    // reselect: every station chosen from the pool afresh
    let all = RescanConfig {
        reselect: true,
        ..cfg
    };
    let s = locate_with_rescan(
        &e,
        &idx,
        &model,
        &LocateConfig::default(),
        Some(Hypocenter {
            lat: 23.9,
            lon: 121.4,
            depth_km: 10.0,
            time: 0.0,
        }),
        &[RescanSource::Picks(&auto.picks)],
        &all,
    )
    .unwrap();
    assert!(s.event.picks.iter().all(|p| p.source == PickSource::StaLta));
}

/// The located event survives the exports.
#[test]
fn exports_round_trip() {
    let m = h14();
    let (sts, idx) = network();
    let q = quakes()[0];
    let traces = records(&m, &sts, &[q], T0, 120.0, 11);
    let model = registry()
        .resolve(&ModelChoice::new(BundledModel::TaiwanH14_1D).with_terms(true))
        .unwrap();
    let out = process_window(
        &traces,
        (T0, T0 + 120.0),
        &idx,
        &stalta(),
        &model,
        &WindowConfig::default(),
    )
    .unwrap();
    assert_eq!(out.events.len(), 1);
    let e = &out.events[0];
    assert_eq!(
        e.origin.as_ref().unwrap().velocity_model,
        "Taiwan H14 1-D + station terms"
    );
    let back = event_from_json(&event_to_json(e).unwrap()).unwrap();
    assert_eq!(back.picks, e.picks);
    assert_eq!(
        back.origin.as_ref().unwrap().hypo,
        e.origin.as_ref().unwrap().hypo
    );
    let cards = hypo71_phase_cards(e, &Hypo71Options::default()).unwrap();
    assert_eq!(cards.lines().filter(|l| !l.is_empty()).count(), 14);
    let summary = hypo71_summary_line(e).unwrap();
    assert_eq!(summary.len(), 80);
    let x = quakeml(std::slice::from_ref(e));
    // (QN_QUAKEML_OUT=<file> keeps the document, e.g. to validate it against
    // the QuakeML 1.2 schema with ObsPy.)
    if let Ok(p) = std::env::var("QN_QUAKEML_OUT") {
        std::fs::write(p, &x).unwrap();
    }
    assert_eq!(x.matches("<pick ").count(), e.picks.len());
    let ms = export_event_mseed(e, &traces, 10.0, 20.0, true, &MseedOptions::default()).unwrap();
    let rt = qn_mseed::read_traces(&ms).unwrap();
    assert_eq!(rt.len(), 42);
    let orig = traces.iter().find(|t| t.nslc == rt[0].nslc).unwrap();
    let i0 = ((rt[0].start - orig.start) * 100.0).round() as usize;
    assert_eq!(&orig.data[i0..i0 + rt[0].len()], &rt[0].data[..]);
}
