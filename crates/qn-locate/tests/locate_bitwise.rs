//! Bit-level pin of the locator: every `Location` field (all f64 by
//! `to_bits`) for the HypoGo parity cases and the `tests/locate.rs`
//! scenarios, against `tests/fixtures/geiger_snapshot.json` (a self-snapshot,
//! see the README there). Also checks how many travel times a run asks for.
//!
//! The bits depend on how qn-core's geometry and models are compiled (the
//! opt-level each profile gives qn-core in the workspace `Cargo.toml`), so
//! the file holds one section for the dev profile and one for release, and
//! a change of those opt-levels needs both regenerated from unchanged code. Regenerate a section with
//! `QN_UPDATE_GEIGER_SNAPSHOT=1 cargo test [--release] -p qn-locate --test locate_bitwise`.

mod common;

use common::*;
use qn_core::geo;
use qn_core::traveltime::{Homogeneous, Receiver, Source, TravelTime, TravelTimeModel};
use qn_core::{Hypocenter, Nslc, Phase};
use qn_locate::{LocateConfig, LocateError, Location, Loss, Observation, locate_detailed};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

const T0: f64 = 1_700_000_000.0;

/// `travel_time` calls of the whole scenario set before the per-point memo
/// in the locator's evaluator (commit 6aa399c; the same in both profiles).
/// The memo must save at least a quarter of them.
const CALLS_BEFORE_MEMO: usize = 291_776;

/// The snapshot section for this build.
const PROFILE: &str = if cfg!(debug_assertions) {
    "dev"
} else {
    "release"
};

// --- the parity fixture (only what the scenarios need) ----------------------

#[derive(Deserialize)]
struct Fixture {
    model: ModelSpec,
    stations: Vec<Sta>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct ModelSpec {
    vp: f64,
    vs: f64,
}

#[derive(Deserialize)]
struct Sta {
    id: String,
    lat: f64,
    lon: f64,
    elev_km: f64,
}

#[derive(Deserialize)]
struct Obs {
    sta: String,
    phase: String,
    t: f64,
    weight: f64,
}

#[derive(Deserialize)]
struct Hypo {
    lat: f64,
    lon: f64,
    depth: f64,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    field: bool,
    config: LocateConfig,
    start: Option<Hypo>,
    obs: Vec<Obs>,
}

/// The homogeneous model with ±0.5 km central-difference partials, as
/// `tests/parity.rs` evaluates HypoGo's `ttt.Field` case.
struct FieldFd(Homogeneous);

impl TravelTimeModel for FieldFd {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        const H: f64 = 0.5;
        let t = |lat: f64, lon: f64, z: f64| {
            self.0
                .travel_time(
                    phase,
                    &Source {
                        lat,
                        lon,
                        depth_km: z,
                    },
                    rcv,
                )
                .map(|t| t.time)
        };
        let at = |az: f64| {
            let (la, lo) = geo::destination(src.lat, src.lon, az, H);
            t(la, lo, src.depth_km)
        };
        let time = t(src.lat, src.lon, src.depth_km)?;
        let (e, w, n, s) = (at(90.0)?, at(270.0)?, at(0.0)?, at(180.0)?);
        let (down, up) = (
            t(src.lat, src.lon, src.depth_km + H)?,
            t(src.lat, src.lon, src.depth_km - H)?,
        );
        Some(TravelTime {
            time,
            dtdx: (e - w) / (2.0 * H),
            dtdy: (n - s) / (2.0 * H),
            dtdz: (down - up) / (2.0 * H),
            takeoff_deg: f64::NAN,
        })
    }
}

// --- model wrappers ------------------------------------------------------------

/// No travel time for some stations or below a depth; a NaN time for others
/// (as in `tests/locate.rs`).
struct Holes<M> {
    inner: M,
    missing: Vec<&'static str>,
    nan: Vec<&'static str>,
    max_depth: f64,
}

impl<M: TravelTimeModel> TravelTimeModel for Holes<M> {
    fn name(&self) -> &str {
        "holes"
    }

    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        if self.missing.contains(&rcv.id.as_str()) || src.depth_km > self.max_depth {
            return None;
        }
        let mut t = self.inner.travel_time(phase, src, rcv)?;
        if self.nan.contains(&rcv.id.as_str()) {
            t.time = f64::NAN;
        }
        Some(t)
    }
}

/// Finite times whose partials are NaN for some stations when the source is
/// shallow, and an infinite time for one station east of a meridian: the
/// locator must treat "time only" and "time and partials" differently.
struct BadPartials<M>(M);

impl<M: TravelTimeModel> TravelTimeModel for BadPartials<M> {
    fn name(&self) -> &str {
        "bad partials"
    }

    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        let mut t = self.0.travel_time(phase, src, rcv)?;
        if ["TW.HWA", "TW.TCU", "TW.SML"].contains(&rcv.id.as_str()) && src.depth_km < 9.0 {
            t.dtdx = f64::NAN;
        }
        if rcv.id == "TW.ALS" && phase == Phase::S && src.depth_km > 7.5 {
            t.dtdz = f64::INFINITY;
        }
        if rcv.id == "TW.CHK" && src.lon > 121.25 {
            t.time = f64::INFINITY;
        }
        Some(t)
    }
}

/// Counts the travel times asked for.
struct Counting<'a> {
    inner: &'a dyn TravelTimeModel,
    n: &'a AtomicUsize,
}

impl TravelTimeModel for Counting<'_> {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        self.n.fetch_add(1, Ordering::Relaxed);
        self.inner.travel_time(phase, src, rcv)
    }
}

// --- scenarios -----------------------------------------------------------------

struct Scenario {
    name: String,
    model: Box<dyn TravelTimeModel>,
    obs: Vec<Observation>,
    start: Option<Hypocenter>,
    cfg: LocateConfig,
}

fn sc(
    name: impl Into<String>,
    model: Box<dyn TravelTimeModel>,
    obs: Vec<Observation>,
    start: Option<Hypocenter>,
    cfg: LocateConfig,
) -> Scenario {
    Scenario {
        name: name.into(),
        model,
        obs,
        start,
        cfg,
    }
}

fn hom() -> Homogeneous {
    Homogeneous::new(6.0, 3.5)
}

fn start_near(ev: &Hypocenter) -> Option<Hypocenter> {
    Some(hypo(ev.lat + 0.3, ev.lon - 0.25, 10.0, 0.0))
}

fn parity_scenarios() -> Vec<Scenario> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/hypogo_geiger_parity.json"
    );
    let fx: Fixture =
        serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("JSON");
    let by_id: HashMap<&str, &Sta> = fx.stations.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut out = Vec::new();
    for c in &fx.cases {
        let obs = c
            .obs
            .iter()
            .enumerate()
            .map(|(i, o)| {
                let s = by_id[o.sta.as_str()];
                let (net, sta) = s.id.split_once('.').unwrap();
                Observation {
                    pick_index: i,
                    nslc: Nslc::new(net, sta, "", "HHZ"),
                    receiver: receiver(&s.id, s.lat, s.lon, s.elev_km),
                    phase: Phase::from_char(o.phase.chars().next().unwrap()).unwrap(),
                    time: o.t,
                    weight: o.weight,
                }
            })
            .collect();
        let hom = Homogeneous::new(fx.model.vp, fx.model.vs);
        let model: Box<dyn TravelTimeModel> = if c.field {
            Box::new(FieldFd(hom))
        } else {
            Box::new(hom)
        };
        let start = c.start.as_ref().map(|h| hypo(h.lat, h.lon, h.depth, 0.0));
        out.push(sc(
            format!("parity/{}", c.name),
            model,
            obs,
            start,
            c.config.clone(),
        ));
        // The same case with the trial starts in parallel.
        if c.name.contains("noisy") {
            let model: Box<dyn TravelTimeModel> =
                Box::new(Homogeneous::new(fx.model.vp, fx.model.vs));
            let obs = out.last().unwrap().obs.clone();
            let cfg = LocateConfig {
                parallel: true,
                ..c.config.clone()
            };
            out.push(sc(
                format!("parity/{}/parallel", c.name),
                model,
                obs,
                start,
                cfg,
            ));
        }
    }
    out
}

fn synthetic_scenarios() -> Vec<Scenario> {
    let net = network();
    let cfg = LocateConfig::default;
    let mut out = Vec::new();
    for (k, ev) in [
        hypo(23.80, 121.20, 8.0, T0),
        hypo(23.40, 120.70, 2.0, T0),
        hypo(24.60, 122.00, 70.0, T0),
        hypo(23.10, 121.00, 150.0, T0),
        hypo(23.75, 121.85, 16.3, T0),
        hypo(22.30, 122.00, 25.0, T0),
    ]
    .into_iter()
    .enumerate()
    {
        let obs = synth(&hom(), &ev, &net, &PS, 0.0, None, 250.0);
        out.push(sc(
            format!("homogeneous/{k}"),
            Box::new(hom()),
            obs,
            start_near(&ev),
            cfg(),
        ));
    }
    let two = TwoLayer::taiwanish;
    for (k, ev) in [
        hypo(23.80, 121.20, 8.0, T0),
        hypo(24.10, 121.00, 15.0, T0),
        hypo(23.40, 120.90, 35.0, T0),
        hypo(23.75, 121.85, 16.3, T0),
    ]
    .into_iter()
    .enumerate()
    {
        let obs = synth(&two(), &ev, &net, &PS, 0.0, None, 250.0);
        out.push(sc(
            format!("two-layer/{k}"),
            Box::new(two()),
            obs,
            start_near(&ev),
            cfg(),
        ));
    }
    // Station-centroid start, P only, five P.
    let ev = hypo(23.40, 120.70, 11.0, T0);
    let obs = synth(&hom(), &ev, &net, &PS, 0.0, None, 250.0);
    out.push(sc("centroid-start", Box::new(hom()), obs, None, cfg()));
    let obs = synth(&hom(), &ev, &net, &[Phase::P], 0.0, None, 250.0);
    out.push(sc("p-only", Box::new(hom()), obs, start_near(&ev), cfg()));
    let few: Vec<Receiver> = [4, 5, 6, 9, 11].iter().map(|&i| net[i].clone()).collect();
    let ev5 = hypo(23.70, 121.00, 15.0, T0);
    let obs = synth(&hom(), &ev5, &few, &[Phase::P], 0.0, None, 250.0);
    out.push(sc("five-p", Box::new(hom()), obs, start_near(&ev5), cfg()));
    // Absolute epoch, parallel trials.
    let ev = hypo(23.80, 121.20, 8.0, 1.8e9 + 0.123_456);
    let obs = synth(&hom(), &ev, &net, &PS, 0.0, None, 250.0);
    out.push(sc(
        "epoch-parallel",
        Box::new(hom()),
        obs,
        start_near(&ev),
        LocateConfig {
            parallel: true,
            ..cfg()
        },
    ));
    // Noise, with and without the reading-error floor; the layered model too.
    let raw = LocateConfig {
        min_reading_err: 1e-9,
        ..cfg()
    };
    let ev = hypo(23.60, 121.00, 12.0, T0);
    for (noise, seed) in [(0.05, 1000), (0.2, 1001), (0.01, 1002)] {
        let mut rng = Rng::new(seed);
        let obs = synth(&hom(), &ev, &net, &PS, noise, Some(&mut rng), 250.0);
        out.push(sc(
            format!("noisy/{noise}/raw"),
            Box::new(hom()),
            obs.clone(),
            start_near(&ev),
            raw.clone(),
        ));
        out.push(sc(
            format!("noisy/{noise}"),
            Box::new(hom()),
            obs,
            start_near(&ev),
            cfg(),
        ));
    }
    let mut rng = Rng::new(5);
    let evl = hypo(23.90, 121.10, 22.0, T0);
    let obs = synth(&two(), &evl, &net, &PS, 0.08, Some(&mut rng), 250.0);
    out.push(sc(
        "noisy/two-layer",
        Box::new(two()),
        obs,
        start_near(&evl),
        cfg(),
    ));
    // Gross outliers (gated), a small one (Cauchy, then Huber).
    let ev = hypo(23.30, 121.40, 12.0, T0);
    let mut rng = Rng::new(7);
    let mut obs = synth(&hom(), &ev, &net, &PS, 0.03, Some(&mut rng), 250.0);
    for (k, &i) in [2usize, 9, 20].iter().enumerate() {
        obs[i].time += 4.0 + 2.0 * k as f64;
    }
    out.push(sc("outliers", Box::new(hom()), obs, start_near(&ev), cfg()));
    let ev = hypo(23.80, 121.20, 8.0, T0);
    let mut obs = synth(&hom(), &ev, &net, &PS, 0.0, None, 250.0);
    let i = obs
        .iter()
        .position(|o| o.receiver.id == "TW.SML" && o.phase == Phase::P)
        .unwrap();
    obs[i].time += 0.8;
    out.push(sc(
        "small-outlier",
        Box::new(hom()),
        obs.clone(),
        start_near(&ev),
        cfg(),
    ));
    out.push(sc(
        "small-outlier/huber",
        Box::new(hom()),
        obs,
        start_near(&ev),
        LocateConfig {
            loss: Loss::Huber,
            ..cfg()
        },
    ));
    // The gate stops at four arrivals.
    let six: Vec<Receiver> = [3, 5, 6, 7, 10, 11]
        .iter()
        .map(|&i| net[i].clone())
        .collect();
    let mut rng = Rng::new(3);
    let mut obs = synth(&hom(), &ev, &six, &[Phase::P], 0.02, Some(&mut rng), 250.0);
    obs[0].time += 5.0;
    obs[1].time -= 4.0;
    obs[2].time += 3.0;
    out.push(sc(
        "gate-floor",
        Box::new(hom()),
        obs,
        start_near(&ev),
        cfg(),
    ));
    // Distance weighting and phase distance limits.
    let evd = hypo(23.70, 121.00, 10.0, T0);
    let obs = synth(&hom(), &evd, &net, &PS, 0.0, None, 400.0);
    out.push(sc(
        "max-distances",
        Box::new(hom()),
        obs.clone(),
        start_near(&evd),
        LocateConfig {
            max_dist_p: 120.0,
            max_dist_s: 60.0,
            ..cfg()
        },
    ));
    out.push(sc(
        "distance-window",
        Box::new(hom()),
        obs,
        start_near(&evd),
        LocateConfig {
            x_near: 20.0,
            x_far: 60.0,
            near_stations: 3,
            far_factor: 4.0,
            s_weight: 1.0,
            ..cfg()
        },
    ));
    // Disabled picks.
    let mut obs = synth(&hom(), &ev, &net, &PS, 0.0, None, 250.0);
    obs[3].weight = 0.0;
    obs[3].time += 9.0;
    obs[4].time = f64::NAN;
    out.push(sc(
        "disabled-picks",
        Box::new(hom()),
        obs,
        start_near(&ev),
        cfg(),
    ));
    // Fixed depth (right and wrong), airquake folding, the depth cap.
    let obs = synth(&hom(), &ev, &net, &PS, 0.0, None, 250.0);
    for z in [8.0, 25.0] {
        out.push(sc(
            format!("fixed-depth/{z}"),
            Box::new(hom()),
            obs.clone(),
            start_near(&ev),
            LocateConfig {
                fixed_depth: Some(z),
                ..cfg()
            },
        ));
    }
    let eva = hypo(23.90, 121.30, 0.8, T0);
    let obs = synth(&hom(), &eva, &net, &PS, 0.0, None, 250.0);
    out.push(sc(
        "airquake",
        Box::new(hom()),
        obs,
        Some(hypo(23.95, 121.25, 0.0, 0.0)),
        LocateConfig {
            trial_depths: vec![],
            ..cfg()
        },
    ));
    let evc = hypo(23.60, 121.00, 60.0, T0);
    let obs = synth(&hom(), &evc, &net, &PS, 0.0, None, 250.0);
    out.push(sc(
        "depth-cap",
        Box::new(hom()),
        obs,
        start_near(&evc),
        LocateConfig {
            max_depth: 30.0,
            ..cfg()
        },
    ));
    // Models without some travel times or partials.
    let obs = synth(&hom(), &ev, &net, &PS, 0.0, None, 250.0);
    out.push(sc(
        "holes",
        Box::new(Holes {
            inner: hom(),
            missing: vec!["TW.SML", "TW.TWD"],
            nan: vec!["TW.ALS"],
            max_depth: 50.0,
        }),
        obs.clone(),
        start_near(&ev),
        cfg(),
    ));
    out.push(sc(
        "holes/none",
        Box::new(Holes {
            inner: hom(),
            missing: vec![],
            nan: vec![],
            max_depth: -1e9,
        }),
        obs.clone(),
        start_near(&ev),
        cfg(),
    ));
    let mut rng = Rng::new(11);
    let evb = hypo(23.85, 121.15, 9.5, T0);
    let obsb = synth(&two(), &evb, &net, &PS, 0.04, Some(&mut rng), 250.0);
    out.push(sc(
        "bad-partials",
        Box::new(BadPartials(two())),
        obsb.clone(),
        start_near(&evb),
        cfg(),
    ));
    out.push(sc(
        "bad-partials/surface-start",
        Box::new(BadPartials(two())),
        obsb,
        Some(hypo(23.70, 121.35, 1.0, 0.0)),
        cfg(),
    ));
    // Degenerate input.
    let one = &net[5..6];
    let mut o1 = synth(&hom(), &ev, one, &PS, 0.0, None, 250.0);
    o1.extend(synth(&hom(), &ev, one, &PS, 0.0, None, 250.0));
    o1[2].time += 0.1;
    out.push(sc(
        "one-station",
        Box::new(hom()),
        o1,
        start_near(&ev),
        cfg(),
    ));
    let line: Vec<Receiver> = (0..8)
        .map(|k| receiver(&format!("TW.L{k}"), 23.3 + 0.15 * k as f64, 121.2, 0.0))
        .collect();
    let obs = synth(&hom(), &ev, &line, &PS, 0.0, None, 250.0);
    out.push(sc("line", Box::new(hom()), obs, start_near(&ev), cfg()));
    let same: Vec<Receiver> = (0..6)
        .map(|k| receiver(&format!("TW.C{k}"), 23.9, 121.4, 0.0))
        .collect();
    let obs = synth(&hom(), &ev, &same, &PS, 0.0, None, 250.0);
    out.push(sc(
        "same-place",
        Box::new(hom()),
        obs,
        start_near(&ev),
        cfg(),
    ));
    let s = &net[6];
    let obs = synth(&hom(), &ev, &net, &PS, 0.0, None, 250.0);
    out.push(sc(
        "start-on-station",
        Box::new(hom()),
        obs.clone(),
        Some(hypo(s.lat, s.lon, -s.elev_km, 0.0)),
        cfg(),
    ));
    // Duplicate station ids: the first position wins.
    let mut dup = obs;
    let mut extra = dup[10].clone();
    extra.receiver.lat += 0.05;
    extra.pick_index = dup.len();
    extra.time += 0.02;
    dup.push(extra);
    out.push(sc(
        "duplicate-ids",
        Box::new(hom()),
        dup,
        start_near(&ev),
        cfg(),
    ));
    out
}

// --- digest and snapshot -------------------------------------------------------

/// FNV-1a over a canonical byte stream of every field.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
    fn bytes(&mut self, b: &[u8]) {
        for &x in b {
            self.0 ^= x as u64;
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn u(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }
    fn f(&mut self, v: f64) {
        self.u(v.to_bits());
    }
    fn s(&mut self, v: &str) {
        self.u(v.len() as u64);
        self.bytes(v.as_bytes());
    }
}

fn digest(l: &Location) -> u64 {
    let mut h = Fnv::new();
    let o = &l.origin;
    for v in [o.hypo.time, o.hypo.lat, o.hypo.lon, o.hypo.depth_km] {
        h.f(v);
    }
    for v in [o.rms, o.erh_km, o.erz_km, o.gap_deg, o.dmin_km] {
        h.f(v);
    }
    for c in [o.quality, o.quality_fit, o.quality_geometry] {
        h.u(c as u64);
    }
    for v in [o.n_stations, o.n_p, o.n_s, o.iterations] {
        h.u(v as u64);
    }
    h.u(o.converged as u64);
    h.u(o.depth_fixed as u64);
    h.s(&o.velocity_model);
    h.s(&o.method);
    h.u(o.arrivals.len() as u64);
    for a in &o.arrivals {
        h.u(a.pick_index as u64);
        for v in [&a.nslc.net, &a.nslc.sta, &a.nslc.loc, &a.nslc.cha] {
            h.s(v);
        }
        h.u(match a.phase {
            None => 0,
            Some(Phase::P) => 1,
            Some(Phase::S) => 2,
        });
        for v in [
            a.distance_km,
            a.azimuth,
            a.takeoff,
            a.travel_time,
            a.residual,
            a.weight,
        ] {
            h.f(v);
        }
        h.u(a.used as u64);
    }
    match &l.covariance {
        None => h.u(0),
        Some(c) => {
            h.u(1);
            for row in c {
                for &v in row {
                    h.f(v);
                }
            }
        }
    }
    h.f(l.rms_unweighted);
    h.f(l.misfit);
    h.u(l.starts as u64);
    h.0
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Snap {
    name: String,
    /// "ok" or the error.
    result: String,
    /// Headline values as `f64::to_bits` in hex (diagnostics; the digest
    /// covers everything).
    time: String,
    lat: String,
    lon: String,
    depth_km: String,
    misfit: String,
    iterations: usize,
    starts: usize,
    /// FNV-1a of every field's bits.
    digest: String,
}

fn hex(v: f64) -> String {
    format!("{:016x}", v.to_bits())
}

fn snap(name: &str, r: &Result<Location, LocateError>) -> Snap {
    match r {
        Ok(l) => {
            let h = &l.origin.hypo;
            Snap {
                name: name.into(),
                result: "ok".into(),
                time: hex(h.time),
                lat: hex(h.lat),
                lon: hex(h.lon),
                depth_km: hex(h.depth_km),
                misfit: hex(l.misfit),
                iterations: l.origin.iterations,
                starts: l.starts,
                digest: format!("{:016x}", digest(l)),
            }
        }
        Err(e) => Snap {
            name: name.into(),
            result: format!("{e:?}"),
            time: String::new(),
            lat: String::new(),
            lon: String::new(),
            depth_km: String::new(),
            misfit: String::new(),
            iterations: 0,
            starts: 0,
            digest: String::new(),
        },
    }
}

#[derive(Serialize, Deserialize, Default)]
struct SnapFile {
    note: String,
    /// Scenario results by build profile (`dev`, `release`).
    profiles: std::collections::BTreeMap<String, Vec<Snap>>,
}

fn snapshot_path() -> String {
    std::env::var("QN_GEIGER_SNAPSHOT_PATH").unwrap_or_else(|_| {
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/geiger_snapshot.json"
        )
        .into()
    })
}

#[test]
fn locations_are_bit_identical_to_the_snapshot() {
    let calls = AtomicUsize::new(0);
    let mut got = Vec::new();
    for s in parity_scenarios().into_iter().chain(synthetic_scenarios()) {
        let model = Counting {
            inner: s.model.as_ref(),
            n: &calls,
        };
        let r = locate_detailed(&model, &s.obs, s.start, &s.cfg);
        got.push(snap(&s.name, &r));
    }
    let calls = calls.load(Ordering::Relaxed);
    eprintln!("{} scenarios, {calls} travel_time calls", got.len());
    assert!(got.len() >= 50, "{}", got.len());
    assert!(
        got.iter().filter(|s| s.result == "ok").count() >= 45,
        "most scenarios locate"
    );
    let path = snapshot_path();
    let mut file: SnapFile = std::fs::read_to_string(&path)
        .map(|t| serde_json::from_str(&t).expect("snapshot JSON"))
        .unwrap_or_default();
    if std::env::var_os("QN_UPDATE_GEIGER_SNAPSHOT").is_some() {
        file.note = "Self-snapshot of qn-locate's output; see README.md".into();
        file.profiles.insert(PROFILE.into(), got);
        let text = serde_json::to_string_pretty(&file).unwrap() + "\n";
        std::fs::write(&path, text).unwrap();
        return;
    }
    assert!(
        4 * calls <= 3 * CALLS_BEFORE_MEMO,
        "{calls} travel_time calls, {CALLS_BEFORE_MEMO} before the memo"
    );
    // The snapshot went through the platform libm (`sin`, `cos`, `atan2`, …),
    // whose last bits differ between macOS and glibc: it pins the platform it
    // was captured on (Apple Silicon macOS) and is skipped elsewhere, e.g. CI.
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        eprintln!("snapshot comparison skipped: captured on aarch64 macOS");
        return;
    }
    let want = file
        .profiles
        .get(PROFILE)
        .unwrap_or_else(|| panic!("no `{PROFILE}` section in {path}"));
    assert_eq!(got.len(), want.len(), "scenario count");
    for (g, w) in got.iter().zip(want) {
        assert_eq!(g, w, "{PROFILE}: {}", w.name);
    }
}
