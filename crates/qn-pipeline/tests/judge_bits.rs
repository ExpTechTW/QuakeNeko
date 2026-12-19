//! Bit snapshot of the association pipeline's verdicts: every candidate
//! [`associate_and_judge`] locates and scores, on synthetic scenes and on
//! the gdms-eq M5.0 fixture, recorded to the last bit of every `f64`
//! (`to_bits`) and compared with `fixtures/judge_bits.txt`. It pins the
//! likelihood and the rescans while they are refactored for speed: any
//! change of a single bit of an LLR, an Occam factor, a magnitude, a
//! station term, a location or a chosen pick fails it.
//!
//! Per scene the golden file holds one line per judged candidate (its
//! verdict, its LLR, Occam and magnitude bits, the hashes of the same
//! candidate scored directly through the model and through a closure, and
//! an FNV-1a hash of all of it: location, picks, every station term), per
//! accepted event and per `rescan_matches` of it, and the hash of every
//! pick's Pd and probability. The full text the hashes are of is written
//! to `$CARGO_TARGET_TMPDIR/judge_bits/<scene>.txt` on every run, for
//! diffing.
//!
//! Regenerate (only for an intended change of the results):
//! `QN_BLESS=1 cargo test -p qn-pipeline --test judge_bits`.
//!
//! The last bits of `sin`/`cos`/`exp`/`ln` come from the platform's libm
//! and the exact build (including the per-package opt-levels of the dev
//! profile in the workspace `Cargo.toml`), so the golden file is recorded on Apple Silicon
//! macOS from the repository root and the test runs only there. A clean
//! checkout of the commit before a refactor, blessed in the same place,
//! is the reference to compare against.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

mod common;

use std::collections::BTreeMap;
use std::fmt::Write as _;

use common::*;
use qn_core::traveltime::TravelTimeModel;
use qn_core::{
    ChannelInfo, Event, Hypocenter, Nslc, Phase, Pick, PickSource, ResponseUnits, Station,
    StationId, Trace,
};
use qn_pipeline::assoc::{AssocGrid, assoc_stations};
use qn_pipeline::likelihood::{
    Candidate, EvidenceSource, ModelTravelTimes, Prior, Score, StationTravel, TermKind,
    TravelTimes, laplace_information, score,
};
use qn_pipeline::models::{ModelChoice, ModelRegistry, ResolvedModel};
use qn_pipeline::resp::{RespSet, attach_responses};
use qn_pipeline::stations::StationIndex;
use qn_pipeline::workflow::{
    AssocOutcome, AutoLocateConfig, Judgement, associate_and_judge, rescan_matches,
};
use qn_velocity::BundledModel;
use serde::Deserialize;

/// The travel-time catalogue's model `id`.
fn bundled(id: &str) -> BundledModel {
    BundledModel::get(id).expect("in the travel-time catalogue")
}

// ------------------------------------------------------------------ bits

fn b(v: f64) -> String {
    format!("{:016x}", v.to_bits())
}

fn ob(v: Option<f64>) -> String {
    v.map_or_else(|| "-".to_string(), b)
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in s.bytes() {
        h ^= u64::from(byte);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn pick_bits(out: &mut String, p: &Pick) {
    let _ = writeln!(
        out,
        "  pick {} {:?} t={} unc={} prob={} snr={}",
        p.nslc,
        p.phase,
        b(p.time),
        b(p.uncertainty),
        p.probability
            .map_or_else(|| "-".to_string(), |v| format!("{:08x}", v.to_bits())),
        p.snr
            .map_or_else(|| "-".to_string(), |v| format!("{:08x}", v.to_bits())),
    );
}

fn hypo_bits(h: &Hypocenter) -> String {
    format!(
        "t={} lat={} lon={} z={}",
        b(h.time),
        b(h.lat),
        b(h.lon),
        b(h.depth_km)
    )
}

fn origin_bits(out: &mut String, o: &qn_core::Origin) {
    let _ = writeln!(
        out,
        "  origin {} rms={} erh={} erz={} gap={} dmin={} q={}{}{} n={}/{}/{} it={} conv={} fixed={} model={} method={}",
        hypo_bits(&o.hypo),
        b(o.rms),
        b(o.erh_km),
        b(o.erz_km),
        b(o.gap_deg),
        b(o.dmin_km),
        o.quality,
        o.quality_fit,
        o.quality_geometry,
        o.n_stations,
        o.n_p,
        o.n_s,
        o.iterations,
        o.converged,
        o.depth_fixed,
        o.velocity_model,
        o.method,
    );
    for a in &o.arrivals {
        let _ = writeln!(
            out,
            "  arr {} {} {:?} d={} az={} to={} tt={} res={} w={} used={}",
            a.pick_index,
            a.nslc,
            a.phase,
            b(a.distance_km),
            b(a.azimuth),
            b(a.takeoff),
            b(a.travel_time),
            b(a.residual),
            b(a.weight),
            a.used,
        );
    }
}

fn kind_bits(k: &TermKind) -> String {
    match k {
        TermKind::Triggered { time, amp, pdet } => {
            format!("trig time={} amp={} pdet={}", b(*time), ob(*amp), ob(*pdet))
        }
        TermKind::Silent { pdet } => format!("silent pdet={}", ob(*pdet)),
        TermKind::NotCounted(why) => format!("not {why:?}"),
    }
}

fn score_bits(out: &mut String, s: &Score) {
    let _ = writeln!(
        out,
        "  score llr={} occam={} m={} floor={} accepted={}",
        b(s.llr),
        b(s.occam),
        ob(s.magnitude),
        s.floor,
        s.accepted
    );
    for t in &s.per_station {
        let _ = writeln!(
            out,
            "  st {} {} c={}",
            t.station,
            kind_bits(&t.kind),
            b(t.contribution)
        );
    }
    for (sid, p) in &s.silent {
        let _ = writeln!(out, "  quiet {sid} {}", b(*p));
    }
}

/// The scene's lines for the golden file (`golden`) and the full text
/// (`full`).
#[derive(Default)]
struct Snap {
    golden: String,
    full: String,
}

impl Snap {
    /// One golden line `tag head | hash` of the detailed text `detail`.
    fn add(&mut self, tag: &str, head: &str, detail: &str) {
        let _ = writeln!(self.golden, "{tag} {head} | {:016x}", fnv(detail));
        let _ = writeln!(self.full, "== {tag} {head}\n{detail}");
    }
}

fn judgement_detail(j: &Judgement) -> String {
    let mut d = String::new();
    let _ = writeln!(
        d,
        "  gate={} inside={} rescans={} accepted={}",
        j.gate, j.inside, j.rescans, j.accepted
    );
    origin_bits(&mut d, &j.origin);
    for p in &j.picks {
        pick_bits(&mut d, p);
    }
    score_bits(&mut d, &j.score);
    d
}

fn event_detail(e: &Event) -> String {
    let mut d = String::new();
    let _ = writeln!(d, "  id={} comment={:?}", e.id, e.comment);
    if let Some(o) = &e.origin {
        origin_bits(&mut d, o);
    }
    for p in &e.picks {
        pick_bits(&mut d, p);
    }
    if let Some(det) = &e.detection {
        let _ = writeln!(d, "  det llr={} m={}", b(det.llr), ob(det.magnitude));
        for s in &det.silent {
            let _ = writeln!(d, "  det quiet {} {}", s.station, b(s.pdet));
        }
    }
    d
}

/// Everything about one association run: its verdicts and events, each
/// candidate rescored directly (through the model and through a closure,
/// the trait's default methods), the rescans of each event, and the Pd of
/// every pick.
#[allow(clippy::too_many_arguments)]
fn snap_run(
    snap: &mut Snap,
    tag: &str,
    out: &AssocOutcome,
    picks: &[Pick],
    idx: &StationIndex,
    model: &ResolvedModel,
    cfg: &AutoLocateConfig,
    source: &EvidenceSource,
) {
    let lcfg = cfg.likelihood_config();
    let tm: &dyn TravelTimeModel = model.model.as_ref();
    let tt = ModelTravelTimes {
        model: tm,
        stations: idx,
    };
    let closure = |h: &Hypocenter, s: &StationId| -> Option<StationTravel> { tt.travel(h, s) };
    let ev = source.evidence(picks);
    let mut pd = String::new();
    for (i, v) in ev.pd.iter().enumerate() {
        let _ = writeln!(pd, "  pd {i} {} q={}", ob(*v), b(ev.q[i]));
    }
    snap.add(&format!("{tag} pd"), &format!("{} picks", picks.len()), &pd);
    let prior = Prior::from_assoc(&cfg.assoc, source.window_s.min(lcfg.occam_span_s));
    for (k, j) in out.judged.iter().enumerate() {
        // The same candidate scored directly: indices of its picks among
        // the run's, the Occam information at the solution.
        let own: Vec<usize> = j
            .picks
            .iter()
            .filter_map(|p| {
                picks.iter().position(|q| {
                    q.nslc == p.nslc && q.phase == p.phase && q.time.to_bits() == p.time.to_bits()
                })
            })
            .collect();
        let mut c = Candidate::from_origin(&j.origin, own);
        c.information = Some(laplace_information(
            &j.origin.hypo,
            picks,
            &c.picks,
            &tt,
            &lcfg,
        ));
        let by_model = score(&c, picks, &ev, &tt, &prior, &lcfg);
        let by_closure = score(&c, picks, &ev, &closure, &prior, &lcfg);
        let mut detail = judgement_detail(j);
        let mut hashes = vec![fnv(&detail)];
        for (name, s) in [("model", &by_model), ("closure", &by_closure)] {
            let mut d = String::new();
            score_bits(&mut d, s);
            hashes.push(fnv(&d));
            let _ = write!(detail, "  -- score by {name}\n{d}");
        }
        let summary = j.summary();
        let why = summary.split(':').next().unwrap_or_default();
        snap.add(
            &format!("{tag} judged#{k}"),
            &format!(
                "{why} llr {} occam {} m {} score {:016x} {:016x}",
                b(j.score.llr),
                b(j.score.occam),
                ob(j.score.magnitude),
                hashes[1],
                hashes[2],
            ),
            &format!("  {summary}\n{detail}"),
        );
    }
    for (k, e) in out.events.iter().enumerate() {
        let o = e.origin.as_ref().expect("an event has an origin");
        snap.add(
            &format!("{tag} event#{k}"),
            &format!("{} {} picks", e.id, e.picks.len()),
            &event_detail(e),
        );
        let found = rescan_matches(o, &e.picks, picks, idx, tm, cfg, source);
        snap.add(
            &format!("{tag} rescan#{k}"),
            &format!("{found:?}"),
            &format!("  {found:?}\n"),
        );
    }
}

// ---------------------------------------------------------------- scenes

/// `st` with Z/N/E channels of a flat velocity response of `sensitivity`.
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
    let mut p = Pick::manual(Nslc::new(&st.id.net, &st.id.sta, "", "HHZ"), phase, time);
    p.source = PickSource::Ml("auto".into());
    p.probability = Some(probability);
    p.uncertainty = 0.1;
    p
}

fn h14_model() -> ResolvedModel {
    ResolvedModel::layered_only(h14())
}

/// `judge.rs`'s three-station candidate beside four quiet stations, with
/// and without the quiet stations' data.
fn scene_quiet(snap: &mut Snap) {
    let picked: Vec<Station> = stations_named(&["CHK", "ECB", "STY"])
        .into_iter()
        .map(|s| with_response(s, 6.0e8))
        .collect();
    let quiet: Vec<Station> = stations_named(&["YUS", "EGC", "ESL", "WNT"])
        .into_iter()
        .map(|s| with_response(s, 6.0e10))
        .collect();
    let all: Vec<Station> = picked.iter().chain(&quiet).cloned().collect();
    let idx = StationIndex::new(all);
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
    let cfg = recorded_config();
    let lcfg = cfg.likelihood_config();
    let model = h14_model();
    let mut run = |tag: &str, traces: &[Trace]| {
        let ev = EvidenceSource::from_traces(traces, &idx, t0 + 300.0, &picks, 600.0, 300.0, &lcfg);
        let out = associate_and_judge(&picks, &idx, &model, &cfg, None, Some(&ev)).unwrap();
        snap_run(snap, tag, &out, &picks, &idx, &model, &cfg, &ev);
    };
    run("quiet/offline", &traces);
    traces.extend(quiet_traces);
    run("quiet/online", &traces);
}

/// `judge.rs`'s records with a one-second hole after the quake.
fn scene_holed(snap: &mut Snap) {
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
    let cfg = recorded_config();
    let lcfg = cfg.likelihood_config();
    let model = h14_model();
    for (tag, traces, window_s) in [
        ("holed/whole", &whole, 600.0),
        ("holed/holed", &holed, 600.0),
        ("holed/whole-6h", &whole, 21_600.0),
        ("holed/whole-100s", &whole, 100.0),
    ] {
        let ev =
            EvidenceSource::from_traces(traces, &idx, t0 + 600.0, &picks, 600.0, window_s, &lcfg);
        let out = associate_and_judge(&picks, &idx, &model, &cfg, None, Some(&ev)).unwrap();
        snap_run(snap, tag, &out, &picks, &idx, &model, &cfg, &ev);
    }
}

/// `judge.rs`'s rescan scene (no waveforms: the evidence of the picks
/// alone), both orders of the two competing picks.
fn scene_rescans(snap: &mut Snap) {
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
    let cfg = recorded_config();
    let lcfg = cfg.likelihood_config();
    let model = h14_model();
    for (tag, order) in [
        ("rescans/near-first", [&near_pick, &sure_pick]),
        ("rescans/sure-first", [&sure_pick, &near_pick]),
    ] {
        let mut all = picks.clone();
        all.extend(order.iter().map(|p| (*p).clone()));
        all.sort_by(|a, b| a.time.total_cmp(&b.time));
        let out = associate_and_judge(&all, &idx, &model, &cfg, None, None).unwrap();
        // The source associate_and_judge falls back to.
        let span = {
            let (lo, hi) = all
                .iter()
                .map(|p| p.time)
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), t| {
                    (a.min(t), b.max(t))
                });
            if hi > lo { (hi - lo).max(60.0) } else { 60.0 }
        };
        let src = EvidenceSource::from_picks(&all, span, span, &lcfg).with_sites(&idx, &lcfg);
        snap_run(snap, tag, &out, &all, &idx, &model, &cfg, &src);
    }
}

/// The 14-station network plus two stations duplicated under another
/// network code (one site each), two quakes, missed picks, picks several
/// tenths off, a second S per station (and non-finite ones), and noise
/// picks; records for the evidence; run without and with a cached grid.
fn scene_network(snap: &mut Snap) {
    let (base, _) = network();
    let mut sts: Vec<Station> = base
        .iter()
        .enumerate()
        .map(|(k, s)| with_response(s.clone(), if k % 5 == 3 { 6.0e10 } else { 6.0e8 }))
        .collect();
    for code in ["HWA", "EGC"] {
        let s = base.iter().find(|s| s.id.sta == code).unwrap();
        sts.push(with_response(
            Station::new("TT", code, s.lat, s.lon, s.elev_m),
            6.0e8,
        ));
    }
    let idx = StationIndex::new(sts.clone());
    let t0 = 1_800_000_000.0;
    let quakes = [
        Quake {
            lat: 23.75,
            lon: 121.3,
            depth_km: 12.0,
            time: t0 + 100.0,
            amp: 1.0e4,
        },
        Quake {
            lat: 23.3,
            lon: 121.4,
            depth_km: 25.0,
            time: t0 + 400.0,
            amp: 3.0e3,
        },
    ];
    let m = h14();
    let traces = records(&m, &sts, &quakes, t0, 600.0, 21);
    let mut rng = Rng::new(77);
    let mut picks: Vec<Pick> = Vec::new();
    for q in &quakes {
        for st in &sts {
            let d = km_between(st.lat, st.lon, q.lat, q.lon);
            if rng.uniform() < 0.12 {
                continue; // missed
            }
            let prob = (0.45 + 0.5 * rng.uniform()) as f32;
            let dt = 0.08 * rng.normal();
            let mut p = ml_pick(st, Phase::P, arrival(&m, q, st, Phase::P) + dt, prob);
            p.snr = Some((2.0 + 20.0 * rng.uniform()) as f32);
            picks.push(p);
            if d < 70.0 {
                let ds = 0.2 * rng.normal();
                picks.push(ml_pick(
                    st,
                    Phase::S,
                    arrival(&m, q, st, Phase::S) + ds,
                    (0.4 + 0.5 * rng.uniform()) as f32,
                ));
                if rng.uniform() < 0.3 {
                    // A second S a little later.
                    picks.push(ml_pick(
                        st,
                        Phase::S,
                        arrival(&m, q, st, Phase::S) + 1.0 + rng.uniform(),
                        0.45,
                    ));
                }
            }
        }
    }
    // Non-finite S times on two stations.
    picks.push(ml_pick(&sts[0], Phase::S, f64::NAN, 0.6));
    picks.push(ml_pick(&sts[1], Phase::S, f64::INFINITY, 0.6));
    // Noise.
    for _ in 0..30 {
        let st = &sts[(rng.uniform() * sts.len() as f64) as usize % sts.len()];
        let phase = if rng.uniform() < 0.6 {
            Phase::P
        } else {
            Phase::S
        };
        let t = t0 + 600.0 * rng.uniform();
        picks.push(ml_pick(st, phase, t, (0.4 + 0.3 * rng.uniform()) as f32));
    }
    picks.sort_by(|a, b| a.time.total_cmp(&b.time));
    let cfg = recorded_config();
    let lcfg = cfg.likelihood_config();
    let model = h14_model();
    let ev = EvidenceSource::from_traces(&traces, &idx, t0 + 300.0, &picks, 600.0, 600.0, &lcfg);
    let out = associate_and_judge(&picks, &idx, &model, &cfg, None, Some(&ev)).unwrap();
    snap_run(snap, "network", &out, &picks, &idx, &model, &cfg, &ev);
    let (list, _) = assoc_stations(&picks, &idx);
    let grid = AssocGrid::new(&model.layered, &list, &cfg.assoc, None).unwrap();
    let cached =
        associate_and_judge(&picks, &idx, &model, &cfg, Some((&list, &grid)), Some(&ev)).unwrap();
    snap_run(
        snap,
        "network/cached",
        &cached,
        &picks,
        &idx,
        &model,
        &cfg,
        &ev,
    );

    // Noise alone: chance alignments, with and without the records.
    let quiet = records(&m, &sts, &[], t0, 600.0, 22);
    let mut noise: Vec<Pick> = (0..160)
        .map(|_| {
            let st = &sts[(rng.uniform() * sts.len() as f64) as usize % sts.len()];
            let phase = if rng.uniform() < 0.6 {
                Phase::P
            } else {
                Phase::S
            };
            let t = t0 + 600.0 * rng.uniform();
            ml_pick(st, phase, t, (0.4 + 0.55 * rng.uniform()) as f32)
        })
        .collect();
    noise.sort_by(|a, b| a.time.total_cmp(&b.time));
    let ev = EvidenceSource::from_traces(&quiet, &idx, t0 + 300.0, &noise, 600.0, 600.0, &lcfg);
    let out = associate_and_judge(&noise, &idx, &model, &cfg, None, Some(&ev)).unwrap();
    snap_run(snap, "noise", &out, &noise, &idx, &model, &cfg, &ev);
    let src = EvidenceSource::from_picks(&noise, 600.0, 600.0, &lcfg).with_sites(&idx, &lcfg);
    let out = associate_and_judge(&noise, &idx, &model, &cfg, None, Some(&src)).unwrap();
    snap_run(snap, "noise/picks", &out, &noise, &idx, &model, &cfg, &src);
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct GoPick {
    Instrument: String,
    Phase: String,
    Time: f64,
    Prob: f64,
}

#[derive(Deserialize)]
struct Doc {
    window: [f64; 2],
    picks: Vec<GoPick>,
}

/// The defaults with the vote floor and windows the golden file was
/// recorded with (`min_prob` 0.4, the S threshold then; windows growing by
/// 0.03 of the travel time): since the picker's thresholds became
/// recall-first the default floor follows them (0.2), which lets gdms-eq's
/// 0.3–0.4 picks vote, and the windows grow by `ASSOC_TOL_FRAC`; the
/// snapshot keeps pinning the code.
fn recorded_config() -> AutoLocateConfig {
    let mut cfg = AutoLocateConfig::default();
    cfg.assoc.min_prob = 0.4;
    cfg.rescan.frac = 0.03;
    cfg
}

/// gdms-eq's own picks on the M5.0 fixture (real records, RESP responses),
/// the 1-D model with station terms.
fn scene_gdms(snap: &mut Snap) {
    let doc: Doc =
        serde_json::from_str(&std::fs::read_to_string(fixtures().join("gdms_m5.json")).unwrap())
            .unwrap();
    let traces =
        qn_mseed::read_traces(&std::fs::read(fixtures().join("gdms_m5.mseed")).unwrap()).unwrap();
    let mut all = gdms_stations();
    let resp = RespSet::load_dir(fixtures().join("resp")).unwrap();
    attach_responses(&mut all, &resp);
    let idx = StationIndex::new(all);
    let mut picks: Vec<Pick> = doc
        .picks
        .iter()
        .map(|g| {
            let parts: Vec<&str> = g.Instrument.split('.').collect();
            let phase = if g.Phase == "P" { Phase::P } else { Phase::S };
            let mut p = Pick::manual(
                Nslc::new("TW", parts[0], parts[1], &format!("{}Z", parts[2])),
                phase,
                g.Time,
            );
            p.source = PickSource::Ml("auto".into());
            p.probability = Some(g.Prob as f32);
            p.uncertainty = 0.1;
            p
        })
        .collect();
    picks.sort_by(|a, b| a.time.total_cmp(&b.time));
    let model = ModelRegistry::new(assets().join("traveltime"))
        .resolve(&ModelChoice::new(bundled("taiwan_h14_1d")).with_terms(true))
        .unwrap();
    let cfg = recorded_config();
    let lcfg = cfg.likelihood_config();
    let span = doc.window[1] - doc.window[0];
    let ev = EvidenceSource::from_traces(
        &traces,
        &idx,
        0.5 * (doc.window[0] + doc.window[1]),
        &picks,
        span,
        span,
        &lcfg,
    );
    let out = associate_and_judge(&picks, &idx, &model, &cfg, None, Some(&ev)).unwrap();
    snap_run(snap, "gdms", &out, &picks, &idx, &model, &cfg, &ev);
}

#[test]
fn judged_candidates_are_bit_identical_to_the_golden_snapshot() {
    type Scene = fn(&mut Snap);
    let scenes: [(&str, Scene); 5] = [
        ("quiet", scene_quiet),
        ("holed", scene_holed),
        ("rescans", scene_rescans),
        ("network", scene_network),
        ("gdms", scene_gdms),
    ];
    let dump = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("judge_bits");
    std::fs::create_dir_all(&dump).unwrap();
    let mut golden = String::new();
    let mut counts = BTreeMap::new();
    for (name, scene) in scenes {
        let mut snap = Snap::default();
        scene(&mut snap);
        std::fs::write(dump.join(format!("{name}.txt")), &snap.full).unwrap();
        counts.insert(name, snap.golden.lines().count());
        golden.push_str(&snap.golden);
    }
    eprintln!(
        "lines per scene: {counts:?}; full text in {}",
        dump.display()
    );
    // Every scene judges something, and some candidates are accepted.
    assert!(counts.values().all(|&n| n > 2), "{counts:?}");
    assert!(golden.contains(" event#"));
    let path = fixtures().join("judge_bits.txt");
    if std::env::var_os("QN_BLESS").is_some() {
        std::fs::write(&path, &golden).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).expect("golden snapshot (QN_BLESS=1 makes it)");
    if want != golden {
        std::fs::write(dump.join("actual.txt"), &golden).unwrap();
        let first = want
            .lines()
            .zip(golden.lines())
            .find(|(a, b)| a != b)
            .map_or_else(
                || "(one is a prefix of the other)".to_string(),
                |(a, b)| format!("want {a}\n got {b}"),
            );
        panic!(
            "judge bits changed ({} → {} lines); first difference:\n{first}\nactual: {}",
            want.lines().count(),
            golden.lines().count(),
            dump.join("actual.txt").display()
        );
    }
}
