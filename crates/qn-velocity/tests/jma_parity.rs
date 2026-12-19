//! JMA's official tables in the catalogue (`assets/traveltime/regional/
//! japan/`, loaded in JMA's own format): exact at JMA's nodes, and the
//! station-height term [`GlobalTravelTimes`] adds against JMA's own tables
//! for stations above and below sea level (`tests/fixtures/jma/`, see its
//! README).

use std::path::Path;

use qn_core::Phase;
use qn_core::geo::KM_PER_DEG;
use qn_core::traveltime::{Receiver, Source, TravelTimeModel};
use qn_velocity::{BundledModel, GlobalTravelTimes, gz};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/traveltime");
const ELEVATION_CSV: &str = include_str!("fixtures/jma/jma_elevation.csv");
const JMA: [&str; 4] = ["jma2001", "jma2020a", "jma2020b", "jma2020c"];

fn table(id: &str) -> GlobalTravelTimes {
    BundledModel::get(id)
        .expect("in the travel-time catalogue")
        .load_table(Path::new(DIR))
        .unwrap()
}

#[test]
fn the_tables_are_jmas_at_every_node() {
    for id in JMA {
        let t = table(id);
        let m = BundledModel::get(id).unwrap();
        let text = gz::read_to_string(m.entry().path(Path::new(DIR))).unwrap();
        let mut n = 0;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let f: Vec<&str> = line.split_whitespace().collect();
            let num = |i: usize| f[i].parse::<f64>().unwrap();
            let (tp, ts, depth, x) = (num(1), num(3), num(4), num(5));
            let delta = x / KM_PER_DEG;
            assert_eq!(t.p(delta, depth), Some(tp), "{id} {depth} km {x} km");
            assert_eq!(t.s(delta, depth), Some(ts), "{id} {depth} km {x} km");
            n += 1;
        }
        // JMA's grid: 106 depths (0-700 km) × 236 distances (0-2000 km).
        assert_eq!(n, 106 * 236, "{id}");
        assert_eq!(t.depths_km().len(), 106);
        assert_eq!(t.distances_deg().len(), 236);
        assert_eq!(
            (t.max_depth_km(), t.max_delta_deg()),
            (700.0, 2000.0 / KM_PER_DEG)
        );
        // Between nodes, linear: halfway along the 0 km row.
        let mid = t.p(1.0 / KM_PER_DEG, 0.0).unwrap();
        let ends = (t.p(0.0, 0.0).unwrap() + t.p(2.0 / KM_PER_DEG, 0.0).unwrap()) / 2.0;
        assert!((mid - ends).abs() < 1e-12, "{id}");
    }
}

/// |ours − JMA's| statistics of one station height and phase.
#[derive(Default)]
struct Stats {
    n: usize,
    sum: f64,
    max: f64,
    /// The same away from the corner where a shallow source is nearly
    /// below the station (source above 10 km and closer than 20 km).
    n_far: usize,
    sum_far: f64,
    max_far: f64,
}

impl Stats {
    fn add(&mut self, e: f64, far: bool) {
        self.n += 1;
        self.sum += e;
        self.max = self.max.max(e);
        if far {
            self.n_far += 1;
            self.sum_far += e;
            self.max_far = self.max_far.max(e);
        }
    }

    fn mean(&self) -> f64 {
        self.sum / self.n as f64
    }

    fn mean_far(&self) -> f64 {
        self.sum_far / self.n_far as f64
    }
}

/// Our station-height term (`elev × η₀` through the structure's surface
/// velocities, [`GlobalTravelTimes`]'s `travel_time`) against JMA's tables
/// for stations 0.5, 1 and 2 km up and 0.5 km down (JMA2001A) and on the
/// sea floor 1, 3 and 6 km down (JMA2020A/B/C), at 204 nodes each. JMA
/// carries the ray through the structure itself (extended upwards with
/// its top gradient; below sea level the station sits inside it), so the
/// difference grows with the height and is largest for a shallow source
/// below the station.
#[test]
fn the_station_height_term_against_jmas_tables() {
    let tables: Vec<(&str, GlobalTravelTimes)> = JMA.iter().map(|id| (*id, table(id))).collect();
    // (model, height m, phase) → statistics, in fixture order.
    let mut stats: Vec<((String, i32, Phase), Stats)> = Vec::new();
    for line in ELEVATION_CSV.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        assert_eq!(f.len(), 6, "{line}");
        let num = |i: usize| f[i].parse::<f64>().unwrap();
        let (height, depth, x) = (num(1), num(2), num(3));
        // JMA2001A is JMA2001 with station heights.
        let id = match f[0] {
            "JMA2001A" => "jma2001".to_string(),
            m => m.to_lowercase(),
        };
        let t = &tables
            .iter()
            .find(|(i, _)| *i == id)
            .expect("a JMA model")
            .1;
        // Just off the node, on the side away from the table's end, so
        // the slowness is that of a known cell.
        let x = if x < 2000.0 { x + 1e-6 } else { x - 1e-6 };
        let src = Source {
            lat: 0.0,
            lon: 0.0,
            depth_km: depth,
        };
        let rcv = Receiver {
            id: "JP.X".into(),
            lat: 0.0,
            lon: x / KM_PER_DEG,
            elev_km: height / 1000.0,
        };
        for (phase, want) in [(Phase::P, num(4)), (Phase::S, num(5))] {
            let got = t.travel_time(phase, &src, &rcv).expect("inside").time;
            let key = (f[0].to_string(), height as i32, phase);
            let far = depth >= 10.0 || x >= 20.0;
            match stats.iter_mut().find(|(k, _)| *k == key) {
                Some((_, s)) => s.add((got - want).abs(), far),
                None => {
                    let mut s = Stats::default();
                    s.add((got - want).abs(), far);
                    stats.push((key, s));
                }
            }
        }
    }
    // Pinned: (model, height m, phase, mean, max, max away from the
    // corner), s. Measured 2026-12-19 (mean / max / max away):
    // JMA2001A +500 m P 0.0039 / 0.100 / 0.016, S 0.0070 / 0.175 / 0.029;
    // +1000 m P 0.0091 / 0.203 / 0.028, S 0.0159 / 0.354 / 0.050;
    // +2000 m P 0.0283 / 0.421 / 0.048, S 0.0480 / 0.732 / 0.080;
    // -500 m P 0.0056 / 0.109 / 0.019, S 0.0098 / 0.178 / 0.036.
    // JMA2020A -1000 m P 0.0081 / 0.208 / 0.036, S 0.0145 / 0.368 / 0.065;
    // -3000 m P 0.0281 / 0.622 / 0.110, S 0.0494 / 1.100 / 0.197;
    // -6000 m P 0.0837 / 1.225 / 0.242, S 0.1446 / 2.170 / 0.431.
    // JMA2020B -1000 m P 0.0080 / 0.208 / 0.038, S 0.0139 / 0.362 / 0.066;
    // -3000 m P 0.0282 / 0.622 / 0.127, S 0.0490 / 1.083 / 0.218;
    // -6000 m P 0.0701 / 1.239 / 0.403, S 0.1219 / 2.156 / 0.696.
    // JMA2020C -1000 m P 0.0083 / 0.208 / 0.061, S 0.0151 / 0.368 / 0.158;
    // -3000 m P 0.0272 / 0.623 / 0.107, S 0.0481 / 1.102 / 0.198;
    // -6000 m P 0.0668 / 1.242 / 0.221, S 0.1159 / 2.199 / 0.396.
    // The largest are a source at 0-2 km nearly below the station, where
    // a constant top velocity is furthest from JMA's ray.
    let pins: [(&str, i32, Phase, f64, f64, f64); 26] = [
        ("JMA2001A", 500, Phase::P, 0.005, 0.111, 0.020),
        ("JMA2001A", 500, Phase::S, 0.009, 0.192, 0.035),
        ("JMA2001A", 1000, Phase::P, 0.011, 0.224, 0.034),
        ("JMA2001A", 1000, Phase::S, 0.020, 0.390, 0.060),
        ("JMA2001A", 2000, Phase::P, 0.034, 0.464, 0.058),
        ("JMA2001A", 2000, Phase::S, 0.058, 0.805, 0.097),
        ("JMA2001A", -500, Phase::P, 0.007, 0.120, 0.024),
        ("JMA2001A", -500, Phase::S, 0.012, 0.196, 0.043),
        ("JMA2020A", -1000, Phase::P, 0.010, 0.229, 0.043),
        ("JMA2020A", -1000, Phase::S, 0.018, 0.405, 0.078),
        ("JMA2020A", -3000, Phase::P, 0.034, 0.685, 0.132),
        ("JMA2020A", -3000, Phase::S, 0.060, 1.210, 0.237),
        ("JMA2020A", -6000, Phase::P, 0.101, 1.348, 0.291),
        ("JMA2020A", -6000, Phase::S, 0.174, 2.387, 0.518),
        ("JMA2020B", -1000, Phase::P, 0.010, 0.229, 0.046),
        ("JMA2020B", -1000, Phase::S, 0.017, 0.399, 0.080),
        ("JMA2020B", -3000, Phase::P, 0.034, 0.685, 0.152),
        ("JMA2020B", -3000, Phase::S, 0.059, 1.192, 0.262),
        ("JMA2020B", -6000, Phase::P, 0.085, 1.363, 0.484),
        ("JMA2020B", -6000, Phase::S, 0.147, 2.372, 0.835),
        ("JMA2020C", -1000, Phase::P, 0.010, 0.229, 0.074),
        ("JMA2020C", -1000, Phase::S, 0.019, 0.405, 0.190),
        ("JMA2020C", -3000, Phase::P, 0.033, 0.686, 0.129),
        ("JMA2020C", -3000, Phase::S, 0.058, 1.212, 0.238),
        ("JMA2020C", -6000, Phase::P, 0.081, 1.367, 0.266),
        ("JMA2020C", -6000, Phase::S, 0.140, 2.419, 0.475),
    ];
    assert_eq!(stats.len(), pins.len());
    for ((model, h, phase), s) in &stats {
        let what = format!(
            "{model} {h:+} m {phase:?}: mean {:.4} s, max {:.4} s, away from the corner max {:.4} s",
            s.mean(),
            s.max,
            s.max_far
        );
        assert_eq!(s.n, 204, "{what}");
        let &(_, _, _, mean, max, max_far) = pins
            .iter()
            .find(|p| p.0 == model && p.1 == *h && p.2 == *phase)
            .unwrap_or_else(|| panic!("no pin for {what}"));
        assert!(
            s.mean() <= mean && s.max <= max && s.max_far <= max_far,
            "{what}"
        );
        assert!(s.mean_far() <= s.mean() * 1.01, "{what}");
    }
}
