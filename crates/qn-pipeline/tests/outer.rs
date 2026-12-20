//! Earthquakes beyond the station network ([`qn_pipeline::assoc::OuterConfig`],
//! [`qn_pipeline::workflow::OuterJudge`]): a quake seen from one side makes
//! an out-of-network event; noise, a moveout no P from beyond the box can
//! have, and too few P do not; earthquakes in the network keep their events
//! bit for bit.

mod common;

use common::*;
use qn_core::traveltime::{Receiver, Source, TravelTimeModel};
use qn_core::{Epoch, Phase, Pick, PickSource, Station, geo};
use qn_pipeline::models::{ModelChoice, ModelRegistry, ResolvedModel};
use qn_pipeline::stations::{StationIndex, receiver_of};
use qn_pipeline::workflow::{AssocOutcome, AutoLocateConfig, associate_and_judge};
use qn_velocity::{BundledModel, Role};

const T0: Epoch = 1_790_000_000.0;

/// The monitor's model (Taiwan) with the far models attached, and the same
/// without them.
fn models() -> (ResolvedModel, ResolvedModel) {
    let r = ModelRegistry::new(assets().join("traveltime"));
    let near = r
        .resolve(&ModelChoice::new(BundledModel::with_role(Role::Default)))
        .unwrap();
    let far = near.clone().with_far(Some(r.far_models().unwrap()));
    (far, near)
}

fn p_pick(st: &Station, time: Epoch, probability: f32) -> Pick {
    let mut p = Pick::manual(
        qn_core::Nslc::new(&st.id.net, &st.id.sta, "", "HHZ"),
        Phase::P,
        time,
    );
    p.source = PickSource::Ml("auto".into());
    p.probability = Some(probability);
    p.uncertainty = 0.1;
    p
}

/// A deterministic spread in [-1, 1): pick errors and noise times.
fn jitter(k: usize) -> f64 {
    let x = (k as u64)
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    ((x >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
}

/// The global table's P from `src` at `st`.
fn far_p(global: &dyn TravelTimeModel, src: &Source, st: &Station) -> f64 {
    let r: Receiver = receiver_of(st);
    global.travel_time(Phase::P, src, &r).unwrap().time
}

fn judge(picks: &[Pick], idx: &StationIndex, model: &ResolvedModel) -> AssocOutcome {
    associate_and_judge(picks, idx, model, &AutoLocateConfig::default(), None, None).unwrap()
}

/// Accepted events beyond the box, and all accepted events.
fn outer_events(out: &AssocOutcome) -> (usize, usize) {
    let accepted = out.judged.iter().filter(|j| j.accepted);
    let outer = accepted.clone().filter(|j| j.outer.is_some()).count();
    (outer, accepted.count())
}

/// A Ryukyu earthquake ~700 km east-northeast of the eastern Taiwan stations
/// (P only, all from one side, ±0.4 s errors): one event, beyond the box,
/// with every P site, located on the right side of the network.
#[test]
fn a_quake_beyond_the_box_seen_from_one_side_makes_an_out_of_network_event() {
    let (with_far, _) = models();
    let global = with_far.far.as_ref().unwrap().global.clone();
    let (stations, idx) = network();
    let src = Source {
        lat: 27.0,
        lon: 127.6,
        depth_km: 30.0,
    };
    let picks: Vec<Pick> = stations
        .iter()
        .enumerate()
        .map(|(k, st)| {
            p_pick(
                st,
                T0 + far_p(global.as_ref(), &src, st) + 0.4 * jitter(k),
                0.8,
            )
        })
        .collect();
    let out = judge(&picks, &idx, &with_far);
    assert_eq!(out.events.len(), 1, "{:#?}", summaries(&out));
    let o = out.events[0].origin.as_ref().unwrap();
    let j = out.judged.iter().find(|j| j.accepted).unwrap();
    let check = j.outer.as_ref().expect("an out-of-network judgement");
    assert!(check.passes);
    assert_eq!(check.p_sites, stations.len());
    let cfg = AutoLocateConfig::default().assoc;
    assert!(
        o.hypo.lon > cfg.lon_max || o.hypo.lat > cfg.lat_max,
        "beyond the box: {:?}",
        o.hypo
    );
    // One-sided P pins the direction, loosely the distance.
    let err = geo::distance_km(o.hypo.lat, o.hypo.lon, src.lat, src.lon);
    assert!(err < 150.0, "{err:.0} km off: {:?}", o.hypo);
}

/// Picks at random times on every station (three each in ten minutes):
/// nothing beyond the box.
#[test]
fn noise_makes_no_out_of_network_event() {
    let (with_far, _) = models();
    let (stations, idx) = network();
    let mut picks = Vec::new();
    for (i, st) in stations.iter().enumerate() {
        for k in 0..3 {
            let t = T0 + 300.0 + 300.0 * jitter(31 * i + k + 1);
            picks.push(p_pick(st, t, 0.5));
        }
    }
    let out = judge(&picks, &idx, &with_far);
    assert_eq!(outer_events(&out), (0, 0), "{:#?}", summaries(&out));
}

/// One-sided picks with a moveout no P from within reach can have: a plane
/// wave sweeping the network from the north at 20 km/s (a teleseism, the
/// sentinel's) and one at 3.5 km/s (slower than any P). Neither is an
/// out-of-network event.
#[test]
fn a_moveout_no_near_p_can_have_is_not_an_out_of_network_event() {
    let (with_far, _) = models();
    let (stations, idx) = network();
    let north = stations.iter().map(|s| s.lat).fold(f64::MIN, f64::max);
    for vapp in [20.0, 3.5] {
        let picks: Vec<Pick> = stations
            .iter()
            .enumerate()
            .map(|(k, st)| {
                let along = (north - st.lat) * geo::KM_PER_DEG;
                p_pick(st, T0 + 60.0 + along / vapp + 0.2 * jitter(k), 0.8)
            })
            .collect();
        let out = judge(&picks, &idx, &with_far);
        assert_eq!(
            outer_events(&out).0,
            0,
            "{vapp} km/s: {:#?}",
            summaries(&out)
        );
    }
}

/// The Ryukyu earthquake seen at five stations only: not enough P for an
/// event beyond the box.
#[test]
fn five_p_are_too_few_beyond_the_box() {
    let (with_far, _) = models();
    let global = with_far.far.as_ref().unwrap().global.clone();
    let (stations, _) = network();
    let src = Source {
        lat: 27.0,
        lon: 127.6,
        depth_km: 30.0,
    };
    let five: Vec<Station> = stations.iter().step_by(3).take(5).cloned().collect();
    let idx = StationIndex::new(five.clone());
    let picks: Vec<Pick> = five
        .iter()
        .enumerate()
        .map(|(k, st)| {
            p_pick(
                st,
                T0 + far_p(global.as_ref(), &src, st) + 0.4 * jitter(k),
                0.8,
            )
        })
        .collect();
    let out = judge(&picks, &idx, &with_far);
    assert_eq!(outer_events(&out).0, 0, "{:#?}", summaries(&out));
}

/// Earthquakes in the network (P and S at the 14 stations, H14 1-D) make the
/// same events, bit for bit, with the outer search as without it.
#[test]
fn quakes_in_the_network_keep_their_events_with_the_outer_search() {
    let (with_far, without) = models();
    let (stations, idx) = network();
    let h14 = h14();
    let quakes = [
        Quake {
            lat: 23.8,
            lon: 121.6,
            depth_km: 12.0,
            time: T0,
            amp: 1.0,
        },
        Quake {
            lat: 22.4,
            lon: 121.3,
            depth_km: 25.0,
            time: T0 + 140.0,
            amp: 1.0,
        },
        Quake {
            lat: 24.6,
            lon: 122.3,
            depth_km: 60.0,
            time: T0 + 290.0,
            amp: 1.0,
        },
    ];
    let mut picks = Vec::new();
    for (n, q) in quakes.iter().enumerate() {
        for (k, st) in stations.iter().enumerate() {
            for (m, phase) in [Phase::P, Phase::S].into_iter().enumerate() {
                let t = arrival(&h14, q, st, phase) + 0.1 * jitter(100 * n + 2 * k + m);
                let mut p = p_pick(st, t, 0.8);
                p.phase = phase;
                picks.push(p);
            }
        }
    }
    let a = judge(&picks, &idx, &with_far);
    let b = judge(&picks, &idx, &without);
    assert_eq!(a.events.len(), quakes.len(), "{:#?}", summaries(&a));
    assert_eq!(a.events.len(), b.events.len());
    for (x, y) in a.events.iter().zip(&b.events) {
        let (ox, oy) = (x.origin.as_ref().unwrap(), y.origin.as_ref().unwrap());
        assert_eq!(ox.hypo.time.to_bits(), oy.hypo.time.to_bits());
        assert_eq!(ox.hypo.lat.to_bits(), oy.hypo.lat.to_bits());
        assert_eq!(ox.hypo.lon.to_bits(), oy.hypo.lon.to_bits());
        assert_eq!(ox.hypo.depth_km.to_bits(), oy.hypo.depth_km.to_bits());
        assert_eq!(x.picks.len(), y.picks.len());
        assert_eq!(
            x.detection.as_ref().map(|d| d.llr.to_bits()),
            y.detection.as_ref().map(|d| d.llr.to_bits())
        );
    }
    assert!(a.judged.iter().all(|j| j.outer.is_none() || !j.accepted));
}

fn summaries(out: &AssocOutcome) -> Vec<String> {
    out.judged.iter().map(|j| j.summary()).collect()
}
