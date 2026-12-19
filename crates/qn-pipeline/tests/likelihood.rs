//! The association likelihood (`docs/ASSOCIATION.md`): each term against a
//! hand computation, its qualitative behaviour (chattering stations, `q`,
//! amplitudes, detection, the station set), whole candidates (a false
//! 3-station event beside quiet live stations, a real-looking 10-station
//! event, noise), pick ownership, and the evidence builders. Candidates sit
//! in the associator's Taiwan box over a 240 s window (the Occam prior).

use std::f64::consts::PI;

use approx::assert_relative_eq;
use qn_core::traveltime::Homogeneous;
use qn_core::{Hypocenter, Nslc, Phase, Pick, ResponseUnits, Station, StationId, Trace, geo};
use qn_magnitude::{ChannelResponse, Component, Instrument3C, PdConfig, PdSite, pd_one};
use qn_pipeline::assoc::AssocConfig;
use qn_pipeline::likelihood::{
    Candidate, Evidence, LikelihoodConfig, ModelTravelTimes, NotCounted, Prior, Score, StationData,
    StationTravel, TermKind, TravelTimes, amplitude_term, choose_pick, detection_probability,
    laplace_information, measure_noise, measure_pd, normal_cdf, occam_term, predicted_pd, rates,
    score, silent_term, station_magnitude, time_density, time_term,
};
use qn_pipeline::stations::StationIndex;

const LAT0: f64 = 23.5;
const LON0: f64 = 121.0;
const T0: f64 = 1.79e9;
/// The monitor's pool span.
const SPAN: f64 = 600.0;

fn cfg() -> LikelihoodConfig {
    LikelihoodConfig::default()
}

/// The Taiwan grid over the monitor's 240 s window.
fn prior() -> Prior {
    Prior::from_assoc(&AssocConfig::default(), 240.0)
}

fn ln_n(x: f64, mu: f64, s: f64) -> f64 {
    -0.5 * ((x - mu) / s).powi(2) - (s * (2.0 * PI).sqrt()).ln()
}

fn pick(sta: &str, phase: Phase, t: f64, q: f32) -> Pick {
    let cha = if phase == Phase::P { "HHZ" } else { "HHN" };
    let mut p = Pick::manual(Nslc::new("TW", sta, "", cha), phase, t);
    p.probability = Some(q);
    p
}

fn sid(sta: &str) -> StationId {
    StationId::new("TW", sta)
}

// ---------------------------------------------------------------- terms

#[test]
fn time_term_by_hand() {
    let c = cfg();
    // P, TP = 20 s: σ = 0.6, tol = 2.1; r = 0.3, q = 0.8, rate = 1/600.
    let f = 0.95 * ln_n(0.3, 0.0, 0.6).exp() + 0.05 / (2.0 * 2.1);
    assert_relative_eq!(
        time_density(0.3, Phase::P, 20.0, &c),
        f,
        max_relative = 1e-12
    );
    let want = (0.8 * f * 600.0 + 0.2).ln();
    assert_relative_eq!(
        time_term(0.3, Phase::P, 20.0, 0.8, 1.0 / 600.0, &c),
        want,
        max_relative = 1e-12
    );
    // S, TS = 40 s: σ = 1.5, tol = 3.7.
    let f = 0.95 * ln_n(-1.0, 0.0, 1.5).exp() + 0.05 / (2.0 * 3.7);
    let want = (0.6 * f / 0.01 + 0.4).ln();
    assert_relative_eq!(
        time_term(-1.0, Phase::S, 40.0, 0.6, 0.01, &c),
        want,
        max_relative = 1e-12
    );
    // A rate below the floor is floored.
    assert_eq!(
        time_term(0.0, Phase::P, 5.0, 0.9, 1e-9, &c),
        time_term(0.0, Phase::P, 5.0, 0.9, 1.0 / 1800.0, &c)
    );
}

#[test]
fn magnitude_relation_round_trips() {
    // 1 cm at 10 km: 1.673 + 5.003.
    assert_relative_eq!(
        station_magnitude(0.01, 10.0),
        1.673 + 5.003,
        epsilon = 1e-12
    );
    for (m, r) in [(2.0, 15.0), (4.5, 80.0), (6.0, 250.0)] {
        let pd = predicted_pd(m, r);
        assert_relative_eq!(station_magnitude(pd, r), m, epsilon = 1e-12);
    }
}

#[test]
fn amplitude_term_by_hand() {
    let c = cfg();
    let (pd, pred, noise): (f64, f64, f64) = (2e-6, 3e-6, 1e-7);
    let x = pd.log10();
    let want = ln_n(x, pred.log10(), 0.35) - ln_n(x, noise.log10() + 0.3, 0.3);
    assert_relative_eq!(
        amplitude_term(pd, pred, noise, &c),
        want,
        max_relative = 1e-12
    );
    // At the predicted amplitude, far above the noise: strongly for the quake.
    assert!(amplitude_term(1e-5, 1e-5, 1e-7, &c) > 10.0);
}

#[test]
fn detection_and_silence_by_hand() {
    let c = cfg();
    let (pred, noise) = (1e-6, 1e-7);
    let z = ((1e-6f64).log10() - (3e-7f64).log10()) / 0.35;
    let pdet = 0.98 * normal_cdf(z);
    assert_relative_eq!(
        detection_probability(pred, noise, &c),
        pdet,
        max_relative = 1e-12
    );
    assert_relative_eq!(silent_term(pdet), (1.0 - pdet).ln());
    // At exactly k × noise, half of (1 − pfail).
    assert_relative_eq!(detection_probability(3e-7, 1e-7, &c), 0.49, epsilon = 1e-7);
}

#[test]
fn occam_factor_by_hand() {
    let c = cfg();
    let pr = prior();
    let v = pr.volume();
    let tau2 = (2.0 * PI).powi(2);
    // The spec's example: a 3-station solution, ERH 15 km, ERZ 25 km, σt 0.2 s.
    let want = (tau2 * (15.0 / 2f64.sqrt()).powi(2) * 25.0 * 0.2 / v).ln();
    assert_relative_eq!(
        occam_term(15.0, 25.0, 0.2, &pr, &c),
        want,
        max_relative = 1e-12
    );
    assert!((-15.0..-11.0).contains(&want), "{want}");
    // Floors: 0.5 km, 1 km, 0.05 s.
    let floored = (tau2 * 0.25 * 1.0 * 0.05 / v).ln();
    assert_relative_eq!(
        occam_term(0.1, 0.2, 0.01, &pr, &c),
        floored,
        max_relative = 1e-12
    );
    assert_relative_eq!(
        occam_term(0.0, 0.0, 0.0, &pr, &c),
        floored,
        max_relative = 1e-12
    );
    // Per dimension ln(√(2π)·σ / range): the same value, term by term.
    let r2p = (2.0 * PI).sqrt();
    let side = pr.area_km2.sqrt();
    let dim = |sigma: f64, range: f64| (r2p * sigma / range).ln();
    let h = 10.0 / 2f64.sqrt();
    assert_relative_eq!(
        occam_term(10.0, 25.0, 0.2, &pr, &c),
        2.0 * dim(h, side) + dim(25.0, 250.0) + dim(0.2, 240.0),
        max_relative = 1e-12
    );
    // Tighter solutions pay more.
    assert!(occam_term(1.0, 2.0, 0.08, &pr, &c) < want - 5.0);
}

#[test]
fn an_unconstrained_dimension_contributes_zero() {
    let c = cfg();
    let pr = prior();
    let r2p = (2.0 * PI).sqrt();
    let side = pr.area_km2.sqrt();
    let dim = |sigma: f64, range: f64| (r2p * sigma / range).ln();
    let h = 10.0 / 2f64.sqrt();
    // Depth unconstrained (NaN, ∞ or wider than the prior): only x, y, t remain.
    let xyt = 2.0 * dim(h, side) + dim(0.2, 240.0);
    for erz in [f64::NAN, f64::INFINITY, 1e4, 250.0] {
        assert_relative_eq!(
            occam_term(10.0, erz, 0.2, &pr, &c),
            xyt,
            max_relative = 1e-12
        );
    }
    // Horizontal and time likewise.
    assert_relative_eq!(
        occam_term(f64::NAN, 25.0, 0.2, &pr, &c),
        dim(25.0, 250.0) + dim(0.2, 240.0),
        max_relative = 1e-12
    );
    assert_relative_eq!(
        occam_term(10.0, 25.0, f64::INFINITY, &pr, &c),
        2.0 * dim(h, side) + dim(25.0, 250.0),
        max_relative = 1e-12
    );
    // Nothing constrained: exactly no Occam penalty.
    assert!(occam_term(f64::NAN, f64::NAN, f64::NAN, &pr, &c).abs() < 1e-12);
}

#[test]
fn the_occam_factor_is_never_positive() {
    let c = cfg();
    let values = [
        0.0,
        1e-6,
        0.05,
        0.3,
        2.0,
        15.0,
        80.0,
        300.0,
        1e5,
        f64::NAN,
        f64::INFINITY,
    ];
    let tiny = Prior {
        area_km2: 0.2,
        depth_range_km: 0.5,
        span_s: 0.01,
    };
    for pr in [
        prior(),
        Prior::from_assoc(&AssocConfig::default(), 3600.0),
        tiny,
    ] {
        for &h in &values {
            for &z in &values {
                for &t in &values {
                    let o = occam_term(h, z, t, &pr, &c);
                    assert!(o <= 1e-12, "{pr:?} ERH {h} ERZ {z} σt {t}: {o}");
                }
            }
        }
    }
}

#[test]
fn a_chattering_station_gives_less_evidence() {
    let c = cfg();
    let quiet = rates(&[], SPAN, &c);
    let chatter: Vec<Pick> = (0..40)
        .map(|k| pick("A", Phase::P, T0 + 15.0 * k as f64, 0.6))
        .collect();
    let noisy = rates(&chatter, SPAN, &c);
    let (rq, rn) = (
        quiet.rate(&sid("A"), Phase::P),
        noisy.rate(&sid("A"), Phase::P),
    );
    assert_relative_eq!(rq, 1.0 / SPAN);
    assert_relative_eq!(rn, 41.0 / SPAN);
    let lq = time_term(0.1, Phase::P, 10.0, 0.9, rq, &c);
    let ln = time_term(0.1, Phase::P, 10.0, 0.9, rn, &c);
    assert!(lq > ln + 3.0, "quiet {lq:.2} vs chattering {ln:.2}");
    assert!(ln > 0.0);
}

#[test]
fn q_weighting_goes_to_zero() {
    let c = cfg();
    let mut last = f64::INFINITY;
    for q in [1.0, 0.9, 0.5, 0.1, 0.01, 0.001, 0.0] {
        let l = time_term(0.0, Phase::P, 10.0, q, 1.0 / SPAN, &c);
        assert!(l < last, "q {q}: {l}");
        last = l;
    }
    assert_eq!(time_term(0.0, Phase::P, 10.0, 0.0, 1.0 / SPAN, &c), 0.0);
    assert!(time_term(0.0, Phase::P, 10.0, 1e-6, 1.0 / SPAN, &c).abs() < 1e-3);
    // A misfit pick even at q = 1 is negative evidence, and q → 0 still 0.
    assert!(time_term(5.0, Phase::P, 10.0, 1.0, 1.0 / SPAN, &c) < 0.0);
    assert_eq!(time_term(5.0, Phase::P, 10.0, 0.0, 1.0 / SPAN, &c), 0.0);
}

#[test]
fn amplitude_prefers_the_predicted_pick_over_a_noise_one() {
    let c = cfg();
    let (pred, noise) = (5e-6, 1e-7);
    let at_pred = amplitude_term(pred, pred, noise, &c);
    let at_noise = amplitude_term(2.0 * noise, pred, noise, &c);
    assert!(at_pred > 0.0, "{at_pred}");
    assert!(at_noise < 0.0, "{at_noise}");
    // And a weak quake whose prediction sits at the noise: evidence either way is small.
    assert!(amplitude_term(2e-7, 2e-7, 1e-7, &c).abs() < 0.5);
}

#[test]
fn pdet_is_monotonic_in_m_and_r_and_capped() {
    let c = cfg();
    let noise = 1e-7;
    let mut last = 0.0;
    for m in [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0] {
        let p = detection_probability(predicted_pd(m, 50.0), noise, &c);
        assert!(p >= last && p <= 0.98 + 1e-12, "M {m}: {p}");
        last = p;
    }
    assert!(last > 0.979);
    let mut last = 1.0;
    for r in [5.0, 10.0, 30.0, 100.0, 300.0, 1000.0] {
        let p = detection_probability(predicted_pd(3.0, r), noise, &c);
        assert!(p <= last, "R {r}: {p}");
        last = p;
    }
    assert!(last < 1e-3);
    // The cap: a station silent by chance costs at most ln 0.02.
    let worst = silent_term(detection_probability(1.0, noise, &c));
    assert_relative_eq!(worst, 0.02f64.ln(), epsilon = 1e-6);
    assert!(worst > -4.0);
}

// ---------------------------------------------------------- whole events

/// Stations by name, epicentral distance (km) and azimuth from the
/// epicentre; a homogeneous half-space (6, 3.5 km/s).
struct Net {
    index: StationIndex,
    model: Homogeneous,
}

impl Net {
    fn new(sites: &[(&str, f64, f64)]) -> Self {
        let stations = sites.iter().map(|&(name, d, az)| {
            let (lat, lon) = geo::destination(LAT0, LON0, az, d);
            Station::new("TW", name, lat, lon, 0.0)
        });
        Self {
            index: StationIndex::new(stations),
            model: Homogeneous::new(6.0, 3.5),
        }
    }

    fn tt(&self) -> ModelTravelTimes<'_> {
        ModelTravelTimes {
            model: &self.model,
            stations: &self.index,
        }
    }

    fn travel(&self, hypo: &Hypocenter, sta: &str) -> StationTravel {
        self.tt().travel(hypo, &sid(sta)).unwrap()
    }
}

fn hypo(depth_km: f64) -> Hypocenter {
    Hypocenter {
        time: T0,
        lat: LAT0,
        lon: LON0,
        depth_km,
    }
}

/// One station of a scenario: noise (m), and its picks as (phase, residual
/// s, q, Pd over the prediction or `None`).
struct Site<'a> {
    name: &'a str,
    noise: Option<f64>,
    picks: Vec<(Phase, f64, f32, Option<f64>)>,
    /// Background picks of each phase in the pool, besides the event's.
    background: usize,
    online: bool,
}

/// The locator's spreads: RMS s, ERH km, ERZ km (no origin-time error, so
/// σt = RMS/√nP).
#[derive(Clone, Copy)]
struct Loc(f64, f64, f64);

/// Builds the picks, the evidence (rates over `span` s, data ±300 s around
/// the origin for online stations) and the candidate (every scenario pick).
/// Pd values are given in metres directly.
fn scenario(
    net: &Net,
    h: &Hypocenter,
    sites: &[Site],
    loc: Loc,
    span: f64,
) -> (Vec<Pick>, Evidence, Candidate) {
    let mut picks = Vec::new();
    let mut pds = Vec::new();
    let mut own = Vec::new();
    for s in sites {
        let tr = net.travel(h, s.name);
        for &(phase, r, q, pd) in &s.picks {
            let tt = if phase == Phase::P {
                tr.tp
            } else {
                tr.ts.unwrap()
            };
            own.push(picks.len());
            picks.push(pick(s.name, phase, h.time + tt + r, q));
            pds.push(pd);
        }
        for k in 0..s.background {
            for phase in [Phase::P, Phase::S] {
                picks.push(pick(s.name, phase, h.time - 290.0 + 25.0 * k as f64, 0.6));
                pds.push(None);
            }
        }
    }
    let c = cfg();
    let mut ev = Evidence::from_picks(&picks, span, &c);
    ev.pd = pds;
    for s in sites.iter().filter(|s| s.online) {
        ev.set_station(sid(s.name), h.time - 300.0, h.time + 300.0, s.noise);
    }
    let cand = Candidate {
        hypo: *h,
        rms_s: loc.0,
        erh_km: loc.1,
        erz_km: loc.2,
        sigma_t_s: None,
        information: None,
        picks: own,
    };
    (picks, ev, cand)
}

fn contribution(s: &Score, sta: &str) -> f64 {
    s.per_station
        .iter()
        .find(|t| t.station == sid(sta))
        .unwrap()
        .contribution
}

#[test]
fn stations_not_yet_reached_or_without_data_add_exactly_zero() {
    let net = Net::new(&[
        ("A", 10.0, 0.0),
        ("B", 20.0, 120.0),
        ("C", 30.0, 240.0),
        ("LATE", 15.0, 60.0),
        ("NOW", 25.0, 300.0),
        ("GONE", 12.0, 180.0),
        ("FAR", 400.0, 90.0),
    ]);
    let h = hypo(10.0);
    let m3 = |sta: &str| Some(predicted_pd(3.0, net.travel(&h, sta).r_km));
    let site = |name, picks| Site {
        name,
        noise: Some(1e-7),
        picks,
        background: 0,
        online: true,
    };
    let sites = vec![
        site(
            "A",
            vec![(Phase::P, 0.0, 0.9, m3("A")), (Phase::S, 0.1, 0.9, None)],
        ),
        site(
            "B",
            vec![(Phase::P, 0.1, 0.9, m3("B")), (Phase::S, -0.2, 0.9, None)],
        ),
        site("C", vec![(Phase::P, -0.1, 0.9, m3("C"))]),
        site("LATE", vec![]),
        site("NOW", vec![]),
        site("GONE", vec![(Phase::P, 0.0, 0.9, m3("GONE"))]),
        site("FAR", vec![]),
    ];
    let (picks, mut ev, cand) = scenario(&net, &h, &sites, Loc(0.1, 1.0, 1.5), SPAN);
    let tau = |sta: &str| h.time + net.travel(&h, sta).tp;
    // LATE's data start 4 s before its P; NOW's end 2 s after (the P is
    // just arriving); GONE has no data at all though it has a pick; FAR's P
    // (67 s) has not arrived when the data end.
    ev.set_station(sid("LATE"), tau("LATE") - 4.0, h.time + 300.0, Some(1e-7));
    ev.set_station(sid("NOW"), h.time - 300.0, tau("NOW") + 2.0, Some(1e-7));
    ev.stations.remove(&sid("GONE"));
    ev.set_station(sid("FAR"), h.time - 300.0, tau("FAR") + 2.9, Some(1e-9));
    let s = score(&cand, &picks, &ev, &net.tt(), &prior(), &cfg());
    let kind = |sta: &str| {
        s.per_station
            .iter()
            .find(|t| t.station == sid(sta))
            .unwrap()
            .kind
    };
    assert_eq!(kind("LATE"), TermKind::NotCounted(NotCounted::LateStart));
    assert_eq!(kind("NOW"), TermKind::NotCounted(NotCounted::NotArrived));
    assert_eq!(kind("GONE"), TermKind::NotCounted(NotCounted::NoData));
    assert_eq!(kind("FAR"), TermKind::NotCounted(NotCounted::NotArrived));
    for sta in ["LATE", "NOW", "GONE", "FAR"] {
        assert_eq!(contribution(&s, sta), 0.0, "{sta}");
    }
    assert!(s.silent.is_empty());
    // The LLR is exactly the counting stations' terms plus the Occam factor.
    let counted: f64 = ["A", "B", "C"].iter().map(|x| contribution(&s, x)).sum();
    assert_eq!(s.llr, counted + s.occam);
    // σt = RMS/√nP (4 P picks), or the locator's when it gives one.
    let pr = prior();
    assert_eq!(s.occam, occam_term(1.0, 1.5, 0.1 / 2.0, &pr, &cfg()));
    let mut with_t = cand.clone();
    with_t.sigma_t_s = Some(0.3);
    let st = score(&with_t, &picks, &ev, &net.tt(), &pr, &cfg());
    assert_eq!(st.occam, occam_term(1.0, 1.5, 0.3, &pr, &cfg()));
    // GONE's pick still sets M and still counts for the floor.
    assert_relative_eq!(s.magnitude.unwrap(), 3.0, epsilon = 1e-9);
    assert!(s.floor && s.accepted);
    // A station the model cannot reach.
    let blind = |hh: &Hypocenter, st: &StationId| {
        if st.sta == "C" {
            None
        } else {
            net.tt().travel(hh, st)
        }
    };
    let s2 = score(&cand, &picks, &ev, &blind, &prior(), &cfg());
    assert_eq!(
        s2.per_station
            .iter()
            .find(|t| t.station == sid("C"))
            .unwrap()
            .kind,
        TermKind::NotCounted(NotCounted::NoTravelTime)
    );
    assert_eq!(contribution(&s2, "C"), 0.0);
}

/// A station counts where one of its runs of data covers its predicted P
/// (from 5 s before to 3 s after), whatever gaps it has elsewhere: one
/// second missing an hour later, in a six-hour window, no longer takes
/// its picks out (the Hualien M4.2 of 2026-12-14 went from LLR 56 to −18
/// that way). A hole across its P does.
#[test]
fn a_gap_elsewhere_keeps_a_station_counting_but_a_gap_at_its_p_does_not() {
    let net = Net::new(&[
        ("A", 10.0, 0.0),
        ("B", 20.0, 120.0),
        ("C", 30.0, 240.0),
        ("D", 25.0, 60.0),
    ]);
    let h = hypo(10.0);
    let m3 = |sta: &str| Some(predicted_pd(3.0, net.travel(&h, sta).r_km));
    let site = |name, picks| Site {
        name,
        noise: Some(1e-7),
        picks,
        background: 0,
        online: true,
    };
    let sites = vec![
        site(
            "A",
            vec![(Phase::P, 0.0, 0.9, m3("A")), (Phase::S, 0.1, 0.9, None)],
        ),
        site(
            "B",
            vec![(Phase::P, 0.1, 0.9, m3("B")), (Phase::S, -0.2, 0.9, None)],
        ),
        site("C", vec![(Phase::P, -0.1, 0.9, m3("C"))]),
        site("D", vec![]),
    ];
    let (picks, mut ev, cand) = scenario(&net, &h, &sites, Loc(0.1, 1.0, 1.5), SPAN);
    let whole = score(&cand, &picks, &ev, &net.tt(), &prior(), &cfg());
    let tau = |sta: &str| h.time + net.travel(&h, sta).tp;
    let six_hours = |gaps: Vec<(f64, f64)>| StationData {
        data_start: h.time - 3.0 * 3600.0,
        data_end: h.time + 3.0 * 3600.0,
        gaps,
        noise: Some(1e-7),
    };
    // A and D: a 1 s hole an hour later (their data's longest run then
    // starts after the quake); B: one an hour before; C: across its P.
    let later = vec![(h.time + 3600.0, h.time + 3601.0)];
    ev.stations.insert(sid("A"), six_hours(later.clone()));
    ev.stations.insert(sid("D"), six_hours(later));
    ev.stations.insert(
        sid("B"),
        six_hours(vec![(h.time - 3600.0, h.time - 3599.0)]),
    );
    ev.stations
        .insert(sid("C"), six_hours(vec![(tau("C") + 1.0, tau("C") + 2.0)]));
    let s = score(&cand, &picks, &ev, &net.tt(), &prior(), &cfg());
    let kind = |sta: &str| {
        s.per_station
            .iter()
            .find(|t| t.station == sid(sta))
            .unwrap()
            .kind
    };
    assert!(matches!(kind("A"), TermKind::Triggered { .. }));
    assert!(matches!(kind("B"), TermKind::Triggered { .. }));
    assert!(matches!(kind("D"), TermKind::Silent { pdet: Some(_) }));
    assert_eq!(kind("C"), TermKind::NotCounted(NotCounted::Gap));
    assert_eq!(contribution(&s, "C"), 0.0);
    for sta in ["A", "B", "D"] {
        assert_relative_eq!(
            contribution(&s, sta),
            contribution(&whole, sta),
            epsilon = 1e-12
        );
    }
    // The hole's edges: a gap ending 5 s before the P, or starting 3 s
    // after it, leaves the station counting.
    for gap in [
        (tau("C") - 20.0, tau("C") - 5.0),
        (tau("C") + 3.0, tau("C") + 20.0),
    ] {
        ev.stations.insert(sid("C"), six_hours(vec![gap]));
        let s = score(&cand, &picks, &ev, &net.tt(), &prior(), &cfg());
        assert!(
            s.per_station
                .iter()
                .any(|t| t.station == sid("C") && matches!(t.kind, TermKind::Triggered { .. })),
            "{gap:?}"
        );
    }
}

/// A clear P (q 0.83) 165 km away (28 s of P travel), 2.55 s after its
/// prediction from a first location that is off, as TPUB's was for the
/// 2026-12-02 M4.4: the association's windows (`AutoLocateConfig`, 1.5 +
/// 0.045·tt = 2.74 s) offer it, its evidence is positive and the event
/// takes it; gdms-eq's analyst windows (0.03: 2.33 s) left it out. A pick
/// 4 s off is still refused.
#[test]
fn a_clear_p_late_from_an_off_location_is_offered_to_the_event() {
    let net = Net::new(&[
        ("A", 10.0, 0.0),
        ("B", 20.0, 120.0),
        ("C", 30.0, 240.0),
        ("FAR", 165.0, 60.0),
    ]);
    let h = hypo(10.0);
    let assoc = qn_pipeline::workflow::AutoLocateConfig::default().likelihood_config();
    let gdms = LikelihoodConfig::default();
    let tt = net.travel(&h, "FAR").tp;
    assert!((27.0..28.5).contains(&tt), "{tt}");
    for (late, taken) in [(2.55, true), (4.0, false)] {
        let site = |name, picks| Site {
            name,
            noise: Some(1e-7),
            picks,
            background: 0,
            online: true,
        };
        let sites = vec![
            site("A", vec![(Phase::P, 0.0, 0.9, None)]),
            site("B", vec![(Phase::P, 0.1, 0.9, None)]),
            site("C", vec![(Phase::P, -0.1, 0.9, None)]),
            site("FAR", vec![(Phase::P, late, 0.83, None)]),
        ];
        let (picks, ev, mut cand) = scenario(&net, &h, &sites, Loc(0.1, 1.0, 1.5), SPAN);
        let far: Vec<usize> = (0..picks.len())
            .filter(|&i| picks[i].nslc.sta == "FAR")
            .collect();
        cand.picks.retain(|i| !far.contains(i));
        let choose = |c: &LikelihoodConfig| {
            choose_pick(
                &sid("FAR"),
                Phase::P,
                &picks,
                &far,
                &cand,
                &ev,
                &net.tt(),
                c,
            )
        };
        assert_eq!(choose(&assoc), taken.then_some(far[0]), "{late} s late");
        assert_eq!(choose(&gdms), None, "{late} s late, gdms-eq's windows");
    }
}

/// Beyond the travel-time model's range (900 km) a station gives nothing:
/// no silence however quiet, no time term for a pick that happens to fit,
/// and `choose_pick` does not take that pick. Within 900 km but beyond the
/// Mpd relation's 150 km a station gives its time terms only: no amplitude
/// term, no silence, and its Pd does not move `M`.
#[test]
fn far_stations_give_time_terms_only_and_beyond_the_model_nothing() {
    let net = Net::new(&[
        ("A", 10.0, 0.0),
        ("B", 20.0, 120.0),
        ("C", 30.0, 240.0),
        ("MID", 300.0, 60.0),
        ("QUIET", 280.0, 200.0),
        ("FAR", 1500.0, 30.0),
        ("DEAD", 2000.0, 90.0),
    ]);
    let h = hypo(10.0);
    let m3 = |sta: &str| Some(predicted_pd(3.0, net.travel(&h, sta).r_km));
    let site = |name, noise, picks| Site {
        name,
        noise: Some(noise),
        picks,
        background: 0,
        online: true,
    };
    let sites = vec![
        site(
            "A",
            1e-7,
            vec![(Phase::P, 0.0, 0.9, m3("A")), (Phase::S, 0.1, 0.9, None)],
        ),
        site("B", 1e-7, vec![(Phase::P, 0.1, 0.9, m3("B"))]),
        site("C", 1e-7, vec![(Phase::P, -0.1, 0.9, m3("C"))]),
        // A P at 300 km whose Pd says M 5, a quiet station at 280 km, a
        // fitting pick 1500 km away and a dead channel (noise ~0) at 2000 km.
        site(
            "MID",
            1e-7,
            vec![(
                Phase::P,
                0.2,
                0.9,
                Some(predicted_pd(5.0, net.travel(&h, "MID").r_km)),
            )],
        ),
        site("QUIET", 1e-12, vec![]),
        site("FAR", 1e-7, vec![(Phase::P, 0.0, 0.9, None)]),
        site("DEAD", 1e-30, vec![]),
    ];
    let (picks, mut ev, cand) = scenario(&net, &h, &sites, Loc(0.1, 1.0, 1.5), SPAN);
    // Data long enough for the far P to have arrived.
    for sta in ["FAR", "DEAD", "MID", "QUIET"] {
        ev.set_station(
            sid(sta),
            h.time - 3600.0,
            h.time + 3600.0,
            ev.stations[&sid(sta)].noise,
        );
    }
    let c = cfg();
    let s = score(&cand, &picks, &ev, &net.tt(), &prior(), &c);
    let kind = |sta: &str| {
        s.per_station
            .iter()
            .find(|t| t.station == sid(sta))
            .unwrap()
            .kind
    };
    assert_eq!(kind("FAR"), TermKind::NotCounted(NotCounted::OutOfRange));
    assert_eq!(kind("DEAD"), TermKind::NotCounted(NotCounted::OutOfRange));
    assert_eq!(kind("QUIET"), TermKind::Silent { pdet: None });
    match kind("MID") {
        TermKind::Triggered { time, amp, pdet } => {
            assert!(time > 0.0);
            assert_eq!((amp, pdet), (None, None));
        }
        other => panic!("MID {other:?}"),
    }
    for sta in ["FAR", "DEAD", "QUIET"] {
        assert_eq!(contribution(&s, sta), 0.0, "{sta}");
    }
    assert!(s.silent.is_empty());
    // M from the three near stations only (each says 3.0).
    assert_relative_eq!(s.magnitude.unwrap(), 3.0, epsilon = 1e-9);
    // The far pick is not taken.
    let far_pick: Vec<usize> = (0..picks.len())
        .filter(|&i| picks[i].nslc.sta == "FAR")
        .collect();
    assert_eq!(far_pick.len(), 1);
    assert_eq!(
        choose_pick(
            &sid("FAR"),
            Phase::P,
            &picks,
            &far_pick,
            &cand,
            &ev,
            &net.tt(),
            &c
        ),
        None
    );
    let wide = LikelihoodConfig {
        max_r_km: 3000.0,
        amp_max_r_km: 3000.0,
        ..c.clone()
    };
    assert_eq!(
        choose_pick(
            &sid("FAR"),
            Phase::P,
            &picks,
            &far_pick,
            &cand,
            &ev,
            &net.tt(),
            &wide
        ),
        Some(far_pick[0])
    );
    // Without the limits the far stations would have weighed in.
    let s_wide = score(&cand, &picks, &ev, &net.tt(), &prior(), &wide);
    assert!(
        s_wide.per_station.iter().any(|t| t.station == sid("MID")
            && matches!(t.kind, TermKind::Triggered { amp: Some(_), .. }))
    );
    assert!(
        s_wide
            .silent
            .iter()
            .any(|(st, p)| st.sta == "QUIET" && *p > 0.9)
    );
}

/// The shape of the false event of `docs/ASSOCIATION.md` (3 stations, 5
/// phases, consistent times: RMS 0.4 s, ERH 15 km, ERZ 25 km) beside 4 quiet
/// near stations (Pd noise 5e-8 m) with live data and no arrival, at `depth`
/// km. The picked stations lie 100–120 km away; their Pd is about 4 × their
/// noise (2e-7 m), so M ≈ 4 at 60 km depth. `chatter`: they trigger 6 more
/// times per phase in the 600 s pool; otherwise they are quiet (no other
/// pick in a 3600 s run: their rates sit at the floor).
fn screenshot_at(depth: f64, chatter: bool, near_online: bool) -> Score {
    let net = Net::new(&[
        ("FA", 100.0, 20.0),
        ("FB", 110.0, 140.0),
        ("FC", 120.0, 260.0),
        ("N1", 10.0, 0.0),
        ("N2", 20.0, 120.0),
        ("N3", 30.0, 240.0),
        ("N4", 40.0, 300.0),
    ]);
    let h = hypo(depth);
    let far = 2e-7;
    let near = 5e-8;
    let (background, span) = if chatter { (6, SPAN) } else { (0, 3600.0) };
    let picked = |name, picks| Site {
        name,
        noise: Some(far),
        picks,
        background,
        online: true,
    };
    let quiet = |name| Site {
        name,
        noise: Some(near),
        picks: vec![],
        background: 0,
        online: near_online,
    };
    let sites = vec![
        picked(
            "FA",
            vec![
                (Phase::P, 0.2, 0.6, Some(4.0 * far)),
                (Phase::S, -0.5, 0.6, None),
            ],
        ),
        picked(
            "FB",
            vec![
                (Phase::P, -0.3, 0.6, Some(4.5 * far)),
                (Phase::S, 0.6, 0.6, None),
            ],
        ),
        picked("FC", vec![(Phase::P, 0.1, 0.6, Some(3.5 * far))]),
        quiet("N1"),
        quiet("N2"),
        quiet("N3"),
        quiet("N4"),
    ];
    let (picks, ev, cand) = scenario(&net, &h, &sites, Loc(0.4, 15.0, 25.0), span);
    score(&cand, &picks, &ev, &net.tt(), &prior(), &cfg())
}

/// [`screenshot_at`] 60 km deep: every station within the Mpd relation's
/// 150 km.
fn screenshot(chatter: bool, near_online: bool) -> Score {
    screenshot_at(60.0, chatter, near_online)
}

#[test]
fn the_screenshot_false_event_is_rejected_by_its_quiet_near_stations() {
    let c = cfg();
    let online = screenshot(false, true);
    let offline = screenshot(false, false);
    eprintln!(
        "3-station false event, quiet picked stations: LLR {:.2} with the near stations live, {:.2} without; M {:.2?}; Occam {:.2}; silent {:?}",
        online.llr, offline.llr, online.magnitude, online.occam, online.silent
    );
    assert!(online.floor && offline.floor);
    assert!(online.llr < c.threshold, "{online:#?}");
    assert!(!online.accepted);
    assert!(offline.llr >= c.threshold, "{offline:#?}");
    assert!(offline.accepted);
    // The near stations are what tells them apart, largest Pdet first.
    assert_eq!(online.silent.len(), 4);
    assert!(online.silent.windows(2).all(|w| w[0].1 >= w[1].1));
    assert!(online.silent.iter().all(|(_, p)| *p > 0.95));
    assert!(offline.silent.is_empty());
    for sta in ["N1", "N2", "N3", "N4"] {
        assert!(contribution(&online, sta) < -3.0);
        // Offline: no data and no pick, so not even looked at.
        assert!(offline.per_station.iter().all(|t| t.station != sid(sta)));
    }
}

#[test]
fn the_screenshot_on_chattering_stations_is_rejected_either_way() {
    let c = cfg();
    let online = screenshot(true, true);
    let offline = screenshot(true, false);
    eprintln!(
        "3-station false event, chattering picked stations: LLR {:.2} live, {:.2} offline",
        online.llr, offline.llr
    );
    assert!(online.floor && offline.floor);
    assert!(online.llr < c.threshold && !online.accepted);
    assert!(offline.llr < c.threshold && !offline.accepted);
    // Chattering is weaker evidence than quiet for the same picks.
    assert!(offline.llr < screenshot(false, false).llr - 10.0);
}

/// The same picks 172 km deep (the real screenshot's depth): every station
/// is beyond the Mpd relation's 150 km (hypocentral), so there is no `M`,
/// no amplitude term and no silence; only the time terms and the Occam
/// factor judge it, the same whether the near stations are live or not.
#[test]
fn beyond_the_mpd_range_silence_and_amplitudes_do_not_count() {
    let c = cfg();
    let online = screenshot_at(172.0, false, true);
    let offline = screenshot_at(172.0, false, false);
    assert_eq!((online.magnitude, offline.magnitude), (None, None));
    assert!(online.silent.is_empty());
    for t in &online.per_station {
        match t.kind {
            TermKind::Triggered { amp, pdet, .. } => assert_eq!((amp, pdet), (None, None)),
            TermKind::Silent { pdet } => {
                assert_eq!(pdet, None);
                assert_eq!(t.contribution, 0.0);
            }
            TermKind::NotCounted(why) => panic!("{} not counted: {why:?}", t.station),
        }
    }
    assert_relative_eq!(online.llr, offline.llr, epsilon = 1e-9);
    // The 150 km is the relation's range: `amp_max_r_km` moves it.
    let net = Net::new(&[("FA", 100.0, 20.0), ("N1", 10.0, 0.0)]);
    let site = |name, noise, picks| Site {
        name,
        noise: Some(noise),
        picks,
        background: 0,
        online: true,
    };
    let sites = vec![
        site("FA", 2e-7, vec![(Phase::P, 0.0, 0.6, Some(8e-7))]),
        site("N1", 5e-8, vec![]),
    ];
    let (picks, ev, cand) = scenario(&net, &hypo(172.0), &sites, Loc(0.4, 15.0, 25.0), 3600.0);
    let narrow = score(&cand, &picks, &ev, &net.tt(), &prior(), &c);
    let wide = LikelihoodConfig {
        amp_max_r_km: 400.0,
        ..c.clone()
    };
    let wide = score(&cand, &picks, &ev, &net.tt(), &prior(), &wide);
    assert!(narrow.magnitude.is_none() && narrow.silent.is_empty());
    assert!(wide.magnitude.is_some() && wide.silent.len() == 1);
}

#[test]
fn a_real_looking_ten_station_event_is_far_above_threshold() {
    let sites_def = [
        ("S01", 8.0, 10.0),
        ("S02", 15.0, 80.0),
        ("S03", 22.0, 150.0),
        ("S04", 28.0, 200.0),
        ("S05", 35.0, 260.0),
        ("S06", 41.0, 320.0),
        ("S07", 50.0, 40.0),
        ("S08", 58.0, 110.0),
        ("S09", 66.0, 230.0),
        ("S10", 75.0, 290.0),
        ("S11", 120.0, 180.0),
    ];
    let net = Net::new(&sites_def);
    let h = hypo(12.0);
    let m = 3.8;
    // Residuals and Pd scatter (log10) of a good automatic solution.
    let res = [0.05, -0.12, 0.2, -0.08, 0.15, -0.25, 0.1, 0.3, -0.2, 0.05];
    let scat = [0.1, -0.15, 0.05, 0.2, -0.1, 0.0, 0.12, -0.2, 0.08, -0.05];
    let mut sites = Vec::new();
    for (k, &(name, _, _)) in sites_def.iter().enumerate().take(10) {
        let pd = predicted_pd(m, net.travel(&h, name).r_km) * 10f64.powf(scat[k]);
        let mut picks = vec![(Phase::P, res[k], 0.9, Some(pd))];
        if k % 3 != 2 {
            picks.push((Phase::S, -1.5 * res[k], 0.8, None));
        }
        sites.push(Site {
            name,
            noise: Some(1e-7),
            picks,
            background: 1,
            online: true,
        });
    }
    // S11, 120 km away, missed it: a small price.
    sites.push(Site {
        name: "S11",
        noise: Some(1e-7),
        picks: vec![],
        background: 0,
        online: true,
    });
    let (picks, ev, cand) = scenario(&net, &h, &sites, Loc(0.25, 1.0, 2.0), SPAN);
    let s = score(&cand, &picks, &ev, &net.tt(), &prior(), &cfg());
    eprintln!(
        "10-station event: LLR {:.1}, M {:.2?}, silent {:?}",
        s.llr, s.magnitude, s.silent
    );
    assert!(s.accepted);
    assert!(s.llr > 10.0 * cfg().threshold, "{}", s.llr);
    assert!((s.magnitude.unwrap() - m).abs() < 0.2);
    assert_eq!(s.silent.len(), 1);
    assert!(contribution(&s, "S11") < 0.0);
    for t in &s.per_station {
        if let TermKind::Triggered { time, amp, .. } = t.kind {
            assert!(time > 0.0 && amp.unwrap() > 0.0, "{t:?}");
        }
    }
}

#[test]
fn a_noise_alignment_scores_far_below_threshold() {
    let net = Net::new(&[
        ("A", 30.0, 0.0),
        ("B", 45.0, 120.0),
        ("C", 60.0, 240.0),
        ("Q1", 12.0, 60.0),
        ("Q2", 18.0, 180.0),
        ("Q3", 25.0, 300.0),
        ("Q4", 35.0, 90.0),
    ]);
    let h = hypo(15.0);
    let noise = 2e-7;
    // Chattering stations (a pick every 25 s), loose fits, Pd at the noise.
    let chatter = |name, picks| Site {
        name,
        noise: Some(noise),
        picks,
        background: 24,
        online: true,
    };
    let quiet = |name| Site {
        name,
        noise: Some(noise),
        picks: vec![],
        background: 0,
        online: true,
    };
    let sites = vec![
        chatter(
            "A",
            vec![
                (Phase::P, 0.9, 0.55, Some(2.2 * noise)),
                (Phase::S, -1.6, 0.5, None),
            ],
        ),
        chatter("B", vec![(Phase::P, -1.0, 0.5, Some(1.8 * noise))]),
        chatter("C", vec![(Phase::P, 1.2, 0.6, Some(2.5 * noise))]),
        quiet("Q1"),
        quiet("Q2"),
        quiet("Q3"),
        quiet("Q4"),
    ];
    let (picks, ev, cand) = scenario(&net, &h, &sites, Loc(1.1, 10.0, 8.0), SPAN);
    let s = score(&cand, &picks, &ev, &net.tt(), &prior(), &cfg());
    eprintln!("noise alignment: LLR {:.2}, M {:.2?}", s.llr, s.magnitude);
    assert!(s.floor);
    assert!(s.llr < -2.0 * cfg().threshold, "{s:#?}");
    assert!(!s.accepted);
}

#[test]
fn the_structural_floor() {
    let net = Net::new(&[("A", 10.0, 0.0), ("B", 20.0, 120.0), ("C", 30.0, 240.0)]);
    let h = hypo(10.0);
    let site = |name, picks| Site {
        name,
        noise: None,
        picks,
        background: 0,
        online: true,
    };
    // 2 stations, 4 phases: strong evidence but below the floor.
    let two = vec![
        site(
            "A",
            vec![(Phase::P, 0.0, 0.99, None), (Phase::S, 0.0, 0.99, None)],
        ),
        site(
            "B",
            vec![(Phase::P, 0.0, 0.99, None), (Phase::S, 0.0, 0.99, None)],
        ),
    ];
    let (picks, ev, cand) = scenario(&net, &h, &two, Loc(0.2, 5.0, 5.0), 3600.0);
    let s = score(&cand, &picks, &ev, &net.tt(), &prior(), &cfg());
    assert!(s.llr > cfg().threshold && !s.floor && !s.accepted);
    // 3 stations, 4 phases, but only one P.
    let one_p = vec![
        site(
            "A",
            vec![(Phase::P, 0.0, 0.99, None), (Phase::S, 0.0, 0.99, None)],
        ),
        site("B", vec![(Phase::S, 0.0, 0.99, None)]),
        site("C", vec![(Phase::S, 0.0, 0.99, None)]),
    ];
    let (picks, ev, cand) = scenario(&net, &h, &one_p, Loc(0.2, 5.0, 5.0), 3600.0);
    let s = score(&cand, &picks, &ev, &net.tt(), &prior(), &cfg());
    assert!(!s.floor && !s.accepted);
    // Without sensitivities: time terms only, no magnitude, no silence.
    assert!(s.magnitude.is_none() && s.silent.is_empty());
}

/// `index` with a copy of each of `stations` under network `PS` at the
/// same place: a vault listed under two network codes (G.INU and PS.INU).
fn with_copies(index: &StationIndex, stations: &[&str]) -> StationIndex {
    let mut out = index.clone();
    for sta in stations {
        let mut st = index.get(&sid(sta)).unwrap().clone();
        st.id = StationId::new("PS", sta);
        out.insert(st);
    }
    out
}

/// The picks, evidence and candidate with every pick, data record, noise
/// and Pd of `stations` duplicated on their `PS` copies; the evidence's
/// sites are those of `index`.
fn duplicated(
    picks: &[Pick],
    ev: &Evidence,
    cand: &Candidate,
    stations: &[&str],
    index: &StationIndex,
) -> (Vec<Pick>, Evidence, Candidate) {
    let (mut picks2, mut ev2, mut cand2) = (picks.to_vec(), ev.clone(), cand.clone());
    for (i, p) in picks.iter().enumerate() {
        if p.nslc.net == "TW" && stations.contains(&p.nslc.sta.as_str()) {
            let mut copy = p.clone();
            copy.nslc.net = "PS".into();
            if cand.picks.contains(&i) {
                cand2.picks.push(picks2.len());
            }
            picks2.push(copy);
            ev2.pd.push(ev.pd[i]);
            ev2.q.push(ev.q[i]);
        }
    }
    ev2.rates = rates(&picks2, ev.rates.span_s, &cfg());
    for sta in stations {
        if let Some(d) = ev.stations.get(&sid(sta)) {
            ev2.stations.insert(StationId::new("PS", sta), d.clone());
        }
    }
    ev2.sites = cfg().sites(index.stations());
    (picks2, ev2, cand2)
}

/// A vault listed under two network codes is one site: copying a
/// triggered station (P and S, with Pd) and a silent one, with the same
/// picks, data, noise and Pd, leaves the LLR (time, amplitude, silence and
/// Occam terms), `M`, the silent list and the floor as they were. Without
/// sites the copy counts again.
#[test]
fn duplicating_a_station_does_not_change_the_llr() {
    let net = Net::new(&[
        ("A", 10.0, 0.0),
        ("B", 20.0, 120.0),
        ("C", 30.0, 240.0),
        ("Q", 15.0, 300.0),
    ]);
    let h = hypo(10.0);
    let m = 3.2;
    let pd = |sta: &str| Some(predicted_pd(m, net.travel(&h, sta).r_km));
    let site = |name, picks| Site {
        name,
        noise: Some(1e-7),
        picks,
        background: 1,
        online: true,
    };
    let sites = vec![
        site(
            "A",
            vec![(Phase::P, 0.1, 0.9, pd("A")), (Phase::S, -0.2, 0.8, None)],
        ),
        site("B", vec![(Phase::P, -0.1, 0.85, pd("B"))]),
        site("C", vec![(Phase::P, 0.2, 0.7, pd("C"))]),
        site("Q", vec![]),
    ];
    let c = cfg();
    let (picks, ev, mut cand) = scenario(&net, &h, &sites, Loc(0.15, 1.0, 1.5), SPAN);
    cand.information = Some(laplace_information(&h, &picks, &cand.picks, &net.tt(), &c));
    let base = score(&cand, &picks, &ev, &net.tt(), &prior(), &c);
    assert!(base.floor && base.silent.len() == 1, "{base:?}");

    let copies = ["A", "Q"];
    let index2 = with_copies(&net.index, &copies);
    let tt2 = ModelTravelTimes {
        model: &net.model,
        stations: &index2,
    };
    let (picks2, ev2, mut cand2) = duplicated(&picks, &ev, &cand, &copies, &index2);
    assert_eq!(
        ev2.sites.site(&StationId::new("TW", "A")),
        StationId::new("PS", "A")
    );
    cand2.information = Some(laplace_information(&h, &picks2, &cand2.picks, &tt2, &c));
    assert_eq!(
        cand2.information, cand.information,
        "one row per site and phase"
    );
    let dup = score(&cand2, &picks2, &ev2, &tt2, &prior(), &c);
    assert_relative_eq!(dup.llr, base.llr, epsilon = 1e-9);
    assert_eq!(dup.occam, base.occam);
    assert_eq!(dup.magnitude, base.magnitude);
    assert_eq!(dup.floor, base.floor);
    assert_eq!(dup.silent.len(), 1);
    assert_relative_eq!(dup.silent[0].1, base.silent[0].1, epsilon = 1e-12);
    // One station of each pair carries the site; the other is "same site".
    for sta in copies {
        let kinds: Vec<TermKind> = dup
            .per_station
            .iter()
            .filter(|t| t.station.sta == sta)
            .map(|t| t.kind)
            .collect();
        assert_eq!(kinds.len(), 2, "{sta}");
        assert_eq!(
            kinds
                .iter()
                .filter(|k| **k == TermKind::NotCounted(NotCounted::SameSite))
                .count(),
            1,
            "{sta} {kinds:?}"
        );
    }

    // Without sites both copies weigh in.
    let off = LikelihoodConfig {
        site_radius_km: 0.0,
        ..c.clone()
    };
    let mut ev_off = ev2.clone();
    ev_off.sites = off.sites(index2.stations());
    assert!(ev_off.sites.is_empty());
    let mut cand_off = cand2.clone();
    cand_off.information = Some(laplace_information(&h, &picks2, &cand2.picks, &tt2, &off));
    let twice = score(&cand_off, &picks2, &ev_off, &tt2, &prior(), &off);
    let term = |s: &Score, net: &str, sta: &str| {
        s.per_station
            .iter()
            .find(|t| t.station == StationId::new(net, sta))
            .unwrap()
            .contribution
    };
    assert!(term(&twice, "PS", "A") > 0.0);
    assert_relative_eq!(
        term(&twice, "PS", "A"),
        term(&twice, "TW", "A"),
        epsilon = 1e-12
    );
    assert_eq!(twice.silent.len(), 2);
    assert!(
        (twice.llr - base.llr).abs() > 1.0,
        "{} {}",
        twice.llr,
        base.llr
    );
}

/// Two stations of one site count once in the structural floor: A, its
/// copy PS.A and B, each with P and S, are three stations and six station
/// phases but two sites with four phases, below the floor's three sites;
/// counted by station they pass it.
#[test]
fn co_located_stations_count_as_one_site_in_the_floor() {
    let net = Net::new(&[("A", 10.0, 0.0), ("B", 20.0, 120.0), ("C", 30.0, 240.0)]);
    let h = hypo(10.0);
    let site = |name, picks| Site {
        name,
        noise: None,
        picks,
        background: 0,
        online: true,
    };
    let both = vec![(Phase::P, 0.0, 0.99, None), (Phase::S, 0.0, 0.99, None)];
    let two = vec![site("A", both.clone()), site("B", both)];
    let (picks, ev, cand) = scenario(&net, &h, &two, Loc(0.2, 5.0, 5.0), 3600.0);
    let index2 = with_copies(&net.index, &["A"]);
    let tt2 = ModelTravelTimes {
        model: &net.model,
        stations: &index2,
    };
    let (picks2, ev2, cand2) = duplicated(&picks, &ev, &cand, &["A"], &index2);
    assert_eq!(cand2.picks.len(), 6);
    let c = cfg();
    let s = score(&cand2, &picks2, &ev2, &tt2, &prior(), &c);
    assert!(!s.floor && !s.accepted, "two sites");
    let mut by_station = ev2.clone();
    by_station.sites = Default::default();
    let s = score(&cand2, &picks2, &by_station, &tt2, &prior(), &c);
    assert!(s.floor, "three stations");
}

#[test]
fn an_s_only_station_also_pays_for_its_missing_p() {
    let net = Net::new(&[("A", 10.0, 0.0), ("B", 20.0, 120.0), ("C", 30.0, 240.0)]);
    let h = hypo(10.0);
    let m = 4.0;
    let pd = |sta: &str| Some(predicted_pd(m, net.travel(&h, sta).r_km));
    let site = |name, picks| Site {
        name,
        noise: Some(1e-7),
        picks,
        background: 0,
        online: true,
    };
    let sites = vec![
        site("A", vec![(Phase::P, 0.0, 0.9, pd("A"))]),
        site("B", vec![(Phase::P, 0.0, 0.9, pd("B"))]),
        site("C", vec![(Phase::S, 0.0, 0.9, None)]),
    ];
    let (picks, ev, cand) = scenario(&net, &h, &sites, Loc(0.1, 2.0, 3.0), SPAN);
    let s = score(&cand, &picks, &ev, &net.tt(), &prior(), &cfg());
    let c = s
        .per_station
        .iter()
        .find(|t| t.station == sid("C"))
        .unwrap();
    let TermKind::Triggered { time, amp, pdet } = c.kind else {
        panic!("{c:?}")
    };
    let pdet = pdet.unwrap();
    assert!(amp.is_none() && pdet > 0.9);
    assert_relative_eq!(c.contribution, time + silent_term(pdet), epsilon = 1e-12);
    assert_eq!(s.silent, vec![(sid("C"), pdet)]);
}

// --------------------------------------------------------- pick ownership

#[test]
fn choose_pick_takes_the_best_fit_and_rejects_negative_evidence() {
    let net = Net::new(&[("A", 10.0, 0.0), ("B", 20.0, 120.0), ("C", 30.0, 240.0)]);
    let h = hypo(10.0);
    let c = cfg();
    let ta = net.travel(&h, "A");
    let tp = h.time + ta.tp;
    let ts = h.time + ta.ts.unwrap();
    let picks = vec![
        pick("A", Phase::P, tp + 0.9, 0.95), // 0: closer to nothing, high q
        pick("A", Phase::P, tp - 0.05, 0.8), // 1: right on time
        pick("A", Phase::P, tp + 1.2, 0.99), // 2: off by 3 σ
        pick("B", Phase::P, tp, 0.9),        // 3: another station
        pick("A", Phase::S, tp, 0.9),        // 4: another phase
        pick("A", Phase::S, ts + 1.4, 0.9),  // 5: S, 2.4 σ off
        pick("A", Phase::P, tp + 30.0, 0.9), // 6: outside the tolerance
    ];
    let ev = Evidence::from_picks(&picks, SPAN, &c);
    let cand = Candidate {
        hypo: h,
        rms_s: 0.1,
        erh_km: 1.0,
        erz_km: 1.0,
        sigma_t_s: None,
        information: None,
        picks: vec![],
    };
    let tt = net.tt();
    let all: Vec<usize> = (0..picks.len()).collect();
    assert_eq!(
        choose_pick(&sid("A"), Phase::P, &picks, &all, &cand, &ev, &tt, &c),
        Some(1)
    );
    // Without the on-time pick, the next best fit (not the highest q).
    assert_eq!(
        choose_pick(
            &sid("A"),
            Phase::P,
            &picks,
            &[0, 2, 3, 4, 6],
            &cand,
            &ev,
            &tt,
            &c
        ),
        Some(0)
    );
    // Off by 3 σ on a chattering station: negative, left free.
    let chatter: Vec<Pick> = (0..60)
        .map(|k| pick("A", Phase::P, T0 - 300.0 + 10.0 * k as f64, 0.6))
        .chain(picks.iter().cloned())
        .collect();
    let ev2 = Evidence::from_picks(&chatter, SPAN, &c);
    let i2 = 60 + 2;
    let r2 = picks[2].time - tp;
    let l2 = time_term(
        r2,
        Phase::P,
        ta.tp,
        0.99,
        ev2.rates.rate(&sid("A"), Phase::P),
        &c,
    );
    assert!(l2 < 0.0, "{l2}");
    assert_eq!(
        choose_pick(&sid("A"), Phase::P, &chatter, &[i2], &cand, &ev2, &tt, &c),
        None
    );
    // Outside the tolerance: never.
    assert_eq!(
        choose_pick(&sid("A"), Phase::P, &picks, &[6], &cand, &ev, &tt, &c),
        None
    );
    // S looks at S picks only.
    assert_eq!(
        choose_pick(&sid("A"), Phase::S, &picks, &all, &cand, &ev, &tt, &c),
        Some(5)
    );
}

#[test]
fn choose_pick_weighs_amplitude() {
    let net = Net::new(&[("A", 10.0, 0.0), ("B", 20.0, 120.0), ("C", 30.0, 240.0)]);
    let h = hypo(10.0);
    let c = cfg();
    let m = 3.5;
    let pred = |sta: &str| predicted_pd(m, net.travel(&h, sta).r_km);
    let tp = |sta: &str| h.time + net.travel(&h, sta).tp;
    let picks = vec![
        pick("B", Phase::P, tp("B"), 0.9),
        pick("C", Phase::P, tp("C"), 0.9),
        pick("A", Phase::P, tp("A") + 0.1, 0.9), // 2: noise-sized
        pick("A", Phase::P, tp("A") - 0.1, 0.9), // 3: quake-sized
    ];
    let mut ev = Evidence::from_picks(&picks, SPAN, &c);
    ev.pd = vec![
        Some(pred("B")),
        Some(pred("C")),
        Some(2e-7),
        Some(pred("A")),
    ];
    for s in ["A", "B", "C"] {
        ev.set_station(sid(s), h.time - 300.0, h.time + 300.0, Some(1e-7));
    }
    let cand = Candidate {
        hypo: h,
        rms_s: 0.1,
        erh_km: 1.0,
        erz_km: 1.0,
        sigma_t_s: None,
        information: None,
        picks: vec![0, 1],
    };
    let tt = net.tt();
    assert_eq!(
        choose_pick(&sid("A"), Phase::P, &picks, &[2, 3], &cand, &ev, &tt, &c),
        Some(3)
    );
    // Same times swapped: the amplitude still decides.
    ev.pd.swap(2, 3);
    assert_eq!(
        choose_pick(&sid("A"), Phase::P, &picks, &[2, 3], &cand, &ev, &tt, &c),
        Some(2)
    );
}

// ---------------------------------------------------------------- builders

fn velocity(sensitivity: f64) -> ChannelResponse {
    ChannelResponse {
        sensitivity,
        units: ResponseUnits::Velocity,
        paz: None,
    }
}

/// 100 Hz vertical (counts) of a velocity sensor: `amp(t)` m/s at `f` Hz.
fn record(start: f64, secs: f64, f: f64, sens: f64, amp: impl Fn(f64) -> f64) -> Trace {
    let fs = 100.0;
    let n = (secs * fs) as usize;
    let data = (0..n)
        .map(|i| {
            let t = i as f64 / fs;
            (sens * amp(t) * (2.0 * PI * f * t).sin()) as f32
        })
        .collect();
    Trace::new(Nslc::new("TW", "AAA", "", "HHZ"), start, fs, data)
}

#[test]
fn measure_noise_leaves_out_the_windows_around_picks() {
    let c = cfg();
    let sens = 1e9;
    let (f, quiet, loud) = (2.0, 1e-6, 1e-4);
    // 60 s; a long loud stretch over [20, 50) s, i.e. most of the windows.
    let tr = record(T0, 60.0, f, sens, |t| {
        if (20.0..50.0).contains(&t) {
            loud
        } else {
            quiet
        }
    });
    let resp = velocity(sens);
    // A sine of velocity amplitude A at f is a displacement of A / (2πf),
    // through two 0.5 Hz 2-pole high-passes (0.4 % at 2 Hz).
    let gain = 1.0 / (1.0 + (0.5f64 / f).powi(4));
    let d = |a: f64| a / (2.0 * PI * f) * gain;
    let all = measure_noise(&tr, &resp, &[], &c).unwrap();
    assert!(all > 10.0 * d(quiet), "no exclusion: {all}");
    let picks: Vec<Pick> = [20.5, 30.0, 40.0]
        .iter()
        .map(|&s| pick("AAA", Phase::P, T0 + s, 0.9))
        .collect();
    let n = measure_noise(&tr, &resp, &picks, &c).unwrap();
    assert_relative_eq!(n, d(quiet), max_relative = 0.03);
    // Every window excluded: none.
    let everywhere: Vec<Pick> = (0..7)
        .map(|k| pick("AAA", Phase::P, T0 + 10.0 * k as f64, 0.9))
        .collect();
    assert_eq!(measure_noise(&tr, &resp, &everywhere, &c), None);
    // A gap splits the runs; each settles on its own.
    let mut gappy = tr.clone();
    for v in &mut gappy.data[1800..1900] {
        *v = f32::NAN;
    }
    let g = measure_noise(&gappy, &resp, &picks, &c).unwrap();
    assert_relative_eq!(g, d(quiet), max_relative = 0.03);
    // A dead channel (JP.JSG on 2026-12-14: railed at 8388611 counts for
    // hours) has no noise to measure, not a noise of ~0 that would make its
    // silence a near-certain miss at any distance; one that still moves by
    // a count or two (digitizer noise) is measured.
    let mut dead = tr.clone();
    dead.data.iter_mut().for_each(|v| *v = 8_388_611.0);
    assert_eq!(measure_noise(&dead, &resp, &[], &c), None);
    let mut lsb = dead.clone();
    for (i, v) in lsb.data.iter_mut().enumerate() {
        *v += (i % 3) as f32;
    }
    assert!(measure_noise(&lsb, &resp, &[], &c).is_some_and(|n| n > 0.0));
    // No usable response.
    let disp = ChannelResponse {
        units: ResponseUnits::Displacement,
        ..velocity(sens)
    };
    assert_eq!(measure_noise(&tr, &disp, &picks, &c), None);
}

#[test]
fn measure_pd_is_pd_one() {
    let sens = 1e9;
    let p = T0 + 20.0;
    // Quiet until P at 20 s, then a 3 Hz arrival growing over 2 s.
    let tr = record(T0, 40.0, 3.0, sens, |t| {
        if t < 20.0 {
            2e-7
        } else {
            2e-7 + 5e-5 * ((t - 20.0) / 2.0).min(1.0)
        }
    });
    let resp = velocity(sens);
    let instr = Instrument3C {
        id: "AAA..HH".into(),
        borehole: false,
        z: Some(Component {
            trace: tr.clone(),
            response: Some(resp.clone()),
        }),
        n: None,
        e: None,
    };
    let site = |ts: Option<f64>| PdSite {
        station: sid("AAA"),
        instruments: &[],
        r_km: 20.0,
        tp: p,
        ts,
        until: None,
        picked: true,
    };
    let cfg = PdConfig::default();
    let direct = pd_one(&site(None), &instr, &cfg).unwrap().pd_cm / 100.0;
    let got = measure_pd(&tr, &resp, p, None).unwrap();
    assert_relative_eq!(got, direct, max_relative = 1e-12);
    // Never past the S pick.
    let direct_s = pd_one(&site(Some(p + 1.5)), &instr, &cfg).unwrap().pd_cm / 100.0;
    let got_s = measure_pd(&tr, &resp, p, Some(p + 1.5)).unwrap();
    assert_relative_eq!(got_s, direct_s, max_relative = 1e-12);
    assert!(got_s < got);
    // Data ending 2 s after P: a 2 s window (pd_one alone would refuse).
    let short = Trace::new(tr.nslc.clone(), tr.start, tr.rate, tr.data[..2200].to_vec());
    let got_short = measure_pd(&short, &resp, p, None).unwrap();
    let mut s2 = site(None);
    s2.until = Some(p + 2.0);
    assert_relative_eq!(
        got_short,
        pd_one(&s2, &instr, &cfg).unwrap().pd_cm / 100.0,
        max_relative = 1e-12
    );
    // Less than 1 s after the pick, or no usable response: none.
    let tiny = Trace::new(tr.nslc.clone(), tr.start, tr.rate, tr.data[..2080].to_vec());
    assert_eq!(measure_pd(&tiny, &resp, p, None), None);
    let other = ChannelResponse {
        units: ResponseUnits::Other("COUNTS".into()),
        ..velocity(sens)
    };
    assert_eq!(measure_pd(&tr, &other, p, None), None);
}

#[test]
fn evidence_from_picks_and_the_rate_floor() {
    let c = cfg();
    let mut picks = vec![
        pick("A", Phase::P, T0, 0.7),
        pick("A", Phase::P, T0 + 100.0, 0.9),
    ];
    let mut manual = Pick::manual(Nslc::new("TW", "B", "", "HHZ"), Phase::P, T0);
    manual.weight = 2;
    picks.push(manual);
    let ev = Evidence::from_picks(&picks, 4000.0, &c);
    assert_eq!(ev.pd, vec![None, None, None]);
    assert_relative_eq!(ev.q[0], 0.7, epsilon = 1e-6);
    assert_eq!(ev.q[2], 0.625);
    // 3 / 4000 is above the floor, 2 / 4000 and 1 / 4000 below it.
    assert_relative_eq!(ev.rates.rate(&sid("A"), Phase::P), 3.0 / 4000.0);
    assert_relative_eq!(ev.rates.rate(&sid("B"), Phase::P), 1.0 / 1800.0);
    assert_relative_eq!(ev.rates.rate(&sid("A"), Phase::S), 1.0 / 1800.0);
}
