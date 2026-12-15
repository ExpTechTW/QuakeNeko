//! The likelihood inside the association pipeline
//! ([`associate_and_judge`]): silent near stations reject a candidate only
//! when they had data, and the rescans keep, per station and phase, the pick
//! with the most evidence rather than the one nearest in time.

mod common;

use common::*;
use qn_core::{ChannelInfo, Phase, Pick, PickSource, ResponseUnits, Station, Trace};
use qn_pipeline::likelihood::EvidenceSource;
use qn_pipeline::models::ResolvedModel;
use qn_pipeline::stations::StationIndex;
use qn_pipeline::workflow::{AutoLocateConfig, Judgement, associate_and_judge};

/// `st` with Z/N/E channels of a flat velocity response of `sensitivity`
/// counts per m/s (the same counts are quieter in m/s on a more sensitive
/// channel).
fn with_response(mut st: Station, sensitivity: f64) -> Station {
    for (cha, azimuth, dip) in [("HHZ", 0.0, -90.0), ("HHN", 0.0, 0.0), ("HHE", 90.0, 0.0)] {
        st.channels.push(ChannelInfo {
            loc: String::new(),
            cha: cha.into(),
            rate: 100.0,
            azimuth,
            dip,
            depth_m: 0.0,
            start: None,
            end: None,
            sensitivity: Some(sensitivity),
            sensitivity_freq: Some(1.0),
            units: ResponseUnits::Velocity,
            paz: None,
        });
    }
    st
}

fn ml_pick(st: &Station, phase: Phase, time: f64, probability: f32) -> Pick {
    let mut p = Pick::manual(
        qn_core::Nslc::new(&st.id.net, &st.id.sta, "", "HHZ"),
        phase,
        time,
    );
    p.source = PickSource::Ml("PhaseNet".into());
    p.probability = Some(probability);
    p.uncertainty = 0.1;
    p
}

fn model() -> ResolvedModel {
    ResolvedModel::layered_only(h14())
}

/// The judgement of the candidate nearest `q` (origin within 5 s).
fn near<'a>(judged: &'a [Judgement], q: &Quake) -> Option<&'a Judgement> {
    judged
        .iter()
        .filter(|j| (j.origin.hypo.time - q.time).abs() < 5.0)
        .min_by(|a, b| {
            let d = |j: &Judgement| km_between(j.origin.hypo.lat, j.origin.hypo.lon, q.lat, q.lon);
            d(a).total_cmp(&d(b))
        })
}

/// A "quake" seen at three southern stations only (three P and one S, with
/// the waveforms to measure Pd from), and four near stations whose data
/// are quiet: the pipeline rejects it on their silence. With no data at
/// those four (offline, not quiet), the same picks make an event.
#[test]
fn quiet_near_stations_reject_a_three_station_candidate_only_when_online() {
    // Noisy picked stations, near stations a hundred times quieter.
    let picked: Vec<Station> = stations_named(&["CHK", "ECB", "STY"])
        .into_iter()
        .map(|s| with_response(s, 6.0e8))
        .collect();
    let quiet: Vec<Station> = stations_named(&["YUS", "EGC", "ESL", "WNT"])
        .into_iter()
        .map(|s| with_response(s, 6.0e10))
        .collect();
    let all: Vec<Station> = picked.iter().chain(&quiet).cloned().collect();
    let idx = StationIndex::new(all.clone());
    let t0 = 1_800_000_000.0;
    let q = Quake {
        lat: 23.15,
        lon: 121.15,
        depth_km: 10.0,
        time: t0 + 120.0,
        amp: 900.0,
    };
    let m = h14();
    let mut traces: Vec<Trace> = records(&m, &picked, &[q], t0, 300.0, 11);
    let quiet_traces = records(&m, &quiet, &[], t0, 300.0, 12);
    // The screenshot's shape: three P and one S, of middling probability,
    // a little off the model.
    let at = |k: usize, phase: Phase, dt: f64, prob: f32| {
        ml_pick(
            &picked[k],
            phase,
            arrival(&m, &q, &picked[k], phase) + dt,
            prob,
        )
    };
    let picks = vec![
        at(0, Phase::P, 0.2, 0.6),
        at(1, Phase::P, -0.15, 0.55),
        at(2, Phase::P, 0.1, 0.5),
        at(0, Phase::S, -0.2, 0.5),
    ];
    let cfg = AutoLocateConfig::default();
    let lcfg = cfg.likelihood_config();
    let judge = |traces: &[Trace]| {
        let ev = EvidenceSource::from_traces(traces, &idx, t0 + 300.0, &picks, 600.0, 300.0, &lcfg);
        associate_and_judge(&picks, &idx, &model(), &cfg, None, None, Some(&ev)).unwrap()
    };

    let offline = judge(&traces);
    traces.extend(quiet_traces);
    let online = judge(&traces);
    let (on, off) = (
        near(&online.judged, &q).unwrap(),
        near(&offline.judged, &q).unwrap(),
    );
    eprintln!("online:  {}\noffline: {}", on.summary(), off.summary());

    assert_eq!((on.picks.len(), off.picks.len()), (4, 4));
    assert!(on.score.floor && off.score.floor && on.gate && off.gate);
    assert!(on.inside && off.inside && on.rescans && off.rescans);
    // The same estimate of the size from the picked stations' Pd.
    let (m_on, m_off) = (on.score.magnitude.unwrap(), off.score.magnitude.unwrap());
    assert!((m_on - m_off).abs() < 1e-9 && m_on > 1.0, "M {m_on}");
    // Quiet near stations: each would have seen it.
    assert!(!on.accepted && on.score.llr < lcfg.threshold);
    assert!(online.events.is_empty());
    assert_eq!(on.score.silent.len(), 4);
    assert!(on.score.silent.iter().all(|(_, p)| *p > 0.9));
    let d = on.detection();
    assert_eq!(d.silent.len(), 4);
    assert!(d.silent.iter().any(|s| s.station == "TW.YUS"));
    // No data there: not counted, and the picks make an event that carries
    // its verdict.
    assert!(off.accepted && off.score.llr >= lcfg.threshold);
    assert!(off.score.silent.is_empty());
    assert_eq!(offline.events.len(), 1);
    let det = offline.events[0].detection.as_ref().expect("the verdict");
    assert!((det.llr - off.score.llr).abs() < 1e-9);
    assert_eq!(det.magnitude, off.score.magnitude);
    assert!(on.score.llr < off.score.llr - 10.0);
}

/// The picked stations' records (600 s) each miss one second at t0+200,
/// after the quake: their longer run of data (t0+201 onwards) does not
/// hold the quake, the shorter one does. Each run counts (the longest run
/// alone took the picks' stations out, and with them the event): the
/// event is accepted with the likelihood it has without the hole.
#[test]
fn a_hole_after_the_quake_does_not_take_its_stations_out() {
    let picked: Vec<Station> = stations_named(&["CHK", "ECB", "STY", "TAI"])
        .into_iter()
        .map(|s| with_response(s, 6.0e8))
        .collect();
    let idx = StationIndex::new(picked.clone());
    let t0 = 1_800_000_000.0;
    let q = Quake {
        lat: 23.15,
        lon: 121.15,
        depth_km: 10.0,
        time: t0 + 120.0,
        amp: 900.0,
    };
    let m = h14();
    let whole: Vec<Trace> = records(&m, &picked, &[q], t0, 600.0, 11);
    let holed: Vec<Trace> = whole
        .iter()
        .flat_map(|t| {
            [
                t.slice(t0, t0 + 200.0).unwrap(),
                t.slice(t0 + 201.0, t0 + 600.0).unwrap(),
            ]
        })
        .collect();
    let mut picks: Vec<Pick> = picked
        .iter()
        .map(|st| ml_pick(st, Phase::P, arrival(&m, &q, st, Phase::P) + 0.05, 0.8))
        .collect();
    picks.push(ml_pick(
        &picked[0],
        Phase::S,
        arrival(&m, &q, &picked[0], Phase::S) - 0.1,
        0.7,
    ));
    let cfg = AutoLocateConfig::default();
    let lcfg = cfg.likelihood_config();
    let judge = |traces: &[Trace]| {
        let ev = EvidenceSource::from_traces(traces, &idx, t0 + 600.0, &picks, 600.0, 600.0, &lcfg);
        let sd = &ev.stations[&picked[0].id];
        let out = associate_and_judge(&picks, &idx, &model(), &cfg, None, None, Some(&ev)).unwrap();
        (sd.clone(), out)
    };
    let (sd_whole, whole) = judge(&whole);
    let (sd_holed, holed) = judge(&holed);
    assert!(sd_whole.gaps.is_empty());
    assert_eq!(sd_holed.gaps.len(), 1);
    assert!((sd_holed.data_start - t0).abs() < 0.02 && sd_holed.data_end > t0 + 599.0);
    assert!(!sd_holed.covers(t0 + 199.0, t0 + 202.0));
    assert!(sd_holed.covers(q.time, q.time + 60.0));
    let (w, h) = (
        near(&whole.judged, &q).unwrap(),
        near(&holed.judged, &q).unwrap(),
    );
    eprintln!("whole: {}\nholed: {}", w.summary(), h.summary());
    assert!(w.accepted && h.accepted);
    assert_eq!((whole.events.len(), holed.events.len()), (1, 1));
    assert_eq!(h.picks.len(), 5);
    assert!(
        !h.score
            .per_station
            .iter()
            .any(|t| matches!(t.kind, qn_pipeline::likelihood::TermKind::NotCounted(_)))
    );
    // The same terms but for the noise level measured on 599 s instead of
    // 600 s.
    assert!(
        (h.score.llr - w.score.llr).abs() < 0.05 * w.score.llr.abs(),
        "{} {}",
        h.score.llr,
        w.score.llr
    );
}

/// The Occam factor's origin-time range is the association window up to
/// `occam_span_s` (300 s): a six-hour workbench window scores an event as
/// a 300 s monitor window does, a shorter window by about `ln(300 /
/// window)` less.
#[test]
fn the_occam_time_range_is_capped_at_the_calibrated_span() {
    let picked: Vec<Station> = stations_named(&["CHK", "ECB", "STY", "TAI"])
        .into_iter()
        .map(|s| with_response(s, 6.0e8))
        .collect();
    let idx = StationIndex::new(picked.clone());
    let t0 = 1_800_000_000.0;
    let q = Quake {
        lat: 23.15,
        lon: 121.15,
        depth_km: 10.0,
        time: t0 + 120.0,
        amp: 900.0,
    };
    let m = h14();
    let traces: Vec<Trace> = records(&m, &picked, &[q], t0, 600.0, 11);
    let picks: Vec<Pick> = picked
        .iter()
        .map(|st| ml_pick(st, Phase::P, arrival(&m, &q, st, Phase::P) + 0.05, 0.8))
        .collect();
    let cfg = AutoLocateConfig::default();
    let lcfg = cfg.likelihood_config();
    assert_eq!(lcfg.occam_span_s, 300.0);
    let judge = |window_s: f64| {
        let ev =
            EvidenceSource::from_traces(&traces, &idx, t0 + 600.0, &picks, 600.0, window_s, &lcfg);
        let out = associate_and_judge(&picks, &idx, &model(), &cfg, None, None, Some(&ev)).unwrap();
        near(&out.judged, &q).unwrap().score.clone()
    };
    let (w300, w6h, w100) = (judge(300.0), judge(21_600.0), judge(100.0));
    assert!(w300.accepted && w6h.accepted);
    assert_eq!(w6h.occam, w300.occam);
    assert_eq!(w6h.llr, w300.llr);
    // ln 3, but for the Gaussian prior's own weight on the origin time.
    assert!(
        (w100.occam - w300.occam - 3f64.ln()).abs() < 1e-3,
        "{} {}",
        w100.occam,
        w300.occam
    );
}

/// Every station of the network picked P (and the nearest four S) exactly;
/// at one station a second P pick of probability 0.42 lies 0.05 s from the
/// predicted time while the sure pick (0.95) is 0.35 s off. The rescans
/// keep the sure pick (the closest-pick rule took the near one), whichever
/// of the two the grid voted for.
#[test]
fn rescans_keep_the_pick_with_the_most_evidence_not_the_nearest() {
    let (sts, idx) = network();
    let q = Quake {
        lat: 23.75,
        lon: 121.3,
        depth_km: 12.0,
        time: 1_800_000_100.0,
        amp: 1.0e4,
    };
    let m = h14();
    let mut by_dist = sts.clone();
    by_dist.sort_by(|a, b| {
        let d = |s: &Station| km_between(s.lat, s.lon, q.lat, q.lon);
        d(a).total_cmp(&d(b))
    });
    let mut picks: Vec<Pick> = Vec::new();
    for (k, st) in by_dist.iter().enumerate() {
        if st.id.sta == "WPL" {
            continue;
        }
        picks.push(ml_pick(st, Phase::P, arrival(&m, &q, st, Phase::P), 0.9));
        if k < 4 {
            picks.push(ml_pick(st, Phase::S, arrival(&m, &q, st, Phase::S), 0.9));
        }
    }
    let wpl = sts.iter().find(|s| s.id.sta == "WPL").unwrap();
    let tp = arrival(&m, &q, wpl, Phase::P);
    let near_pick = ml_pick(wpl, Phase::P, tp - 0.05, 0.42);
    let sure_pick = ml_pick(wpl, Phase::P, tp + 0.35, 0.95);
    let cfg = AutoLocateConfig::default();
    for order in [[&near_pick, &sure_pick], [&sure_pick, &near_pick]] {
        let mut all = picks.clone();
        all.extend(order.iter().map(|p| (*p).clone()));
        all.sort_by(|a, b| a.time.total_cmp(&b.time));
        let out = associate_and_judge(&all, &idx, &model(), &cfg, None, None, None).unwrap();
        assert_eq!(out.events.len(), 1, "one event");
        let ev = &out.events[0];
        let at_wpl: Vec<&Pick> = ev
            .picks
            .iter()
            .filter(|p| p.nslc.sta == "WPL" && p.phase == Phase::P)
            .collect();
        assert_eq!(at_wpl.len(), 1);
        assert_eq!(at_wpl[0].probability, Some(0.95), "{:?}", at_wpl[0]);
        assert_eq!(at_wpl[0].time.to_bits(), sure_pick.time.to_bits());
        let o = ev.origin.as_ref().unwrap();
        assert!(km_between(o.hypo.lat, o.hypo.lon, q.lat, q.lon) < 2.0);
    }
}
