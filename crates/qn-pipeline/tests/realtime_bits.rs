//! Bit snapshot of the automatic monitor (`qn_pipeline::realtime`): every
//! cycle's report (each change with its whole event, the counters, every
//! judged candidate) and, at the end, every event and every pool pick, as
//! `{:?}` text (which prints every `f64` exactly), hashed with FNV-1a and
//! compared with constants recorded before the monitor's cycle was split
//! up and its magnitudes measured on traces cleaned once per cycle. Any
//! change of a single bit fails it; the wall-clock `took` is left out. The
//! texts go to `$CARGO_TARGET_TMPDIR/realtime_bits/<scene>.txt` for diffing.
//!
//! Scene: the gdms-eq M5.0 replayed through PhaseNet with magnitudes. (The
//! synthetic scenes ran the STA/LTA picker and left with it.)
//!
//! The last bits of `sin`/`exp`/`ln` and of tract's kernels depend on the
//! platform, so the constants are recorded on Apple Silicon macOS and the
//! test runs only there.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

mod common;

use std::fmt::Write as _;

use common::*;
use qn_core::{Station, Trace};
use qn_magnitude::{MagnitudeConfig, MdConfig, MlConfig};
use qn_picker::{PhaseNet, PhaseNetConfig};
use qn_pipeline::models::{ModelChoice, ModelRegistry, ResolvedModel};
use qn_pipeline::realtime::{Monitor, MonitorConfig, StepReport};
use qn_pipeline::resp::{RespSet, attach_responses};
use qn_pipeline::stations::StationIndex;
use qn_velocity::BundledModel;
use serde::Deserialize;

/// The travel-time catalogue's model `id`.
fn bundled(id: &str) -> BundledModel {
    BundledModel::get(id).expect("in the travel-time catalogue")
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in s.bytes() {
        h ^= u64::from(byte);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[derive(Deserialize)]
struct Doc {
    window: [f64; 2],
}

fn resolve(model: BundledModel, terms: bool) -> ResolvedModel {
    ModelRegistry::new(assets().join("traveltime"))
        .resolve(&ModelChoice::new(model).with_terms(terms))
        .unwrap()
}

fn magnitudes() -> MagnitudeConfig {
    MagnitudeConfig {
        ml: Some(MlConfig {
            borehole_corr: 0.5,
            ..MlConfig::default()
        }),
        md: Some(MdConfig::default()),
        ..MagnitudeConfig::default()
    }
}

fn live(traces: &[Trace], now: f64, keep: f64) -> Vec<Trace> {
    traces
        .iter()
        .filter_map(|t| t.slice(now - keep, now))
        .collect()
}

fn report_text(out: &mut String, now: f64, r: &StepReport) {
    let _ = writeln!(
        out,
        "now {:016x}: instruments {} picked {} added {} pool {} no_data {}",
        now.to_bits(),
        r.instruments,
        r.instruments_picked,
        r.picks_added,
        r.pool,
        r.no_data
    );
    for c in &r.changes {
        let _ = writeln!(out, "  change {:?} {:?}", c.kind, c.event);
    }
    for j in &r.judged {
        let _ = writeln!(out, "  judged {j:?}");
    }
}

fn final_text(out: &mut String, monitor: &Monitor) {
    for e in monitor.events() {
        let _ = writeln!(out, "event {e:?}");
    }
    for p in monitor.pool().picks() {
        let _ = writeln!(out, "pool {p:?}");
    }
}

/// Steps every `step_s` from `t0 + step_s` to `t1` over a live store's view:
/// the window and the 30 s before it, as the engine keeps.
fn replay(
    monitor: &mut Monitor,
    traces: &[Trace],
    (t0, t1): (f64, f64),
    stations: &StationIndex,
    picker: &PhaseNet,
    model: &ResolvedModel,
) -> String {
    let cfg = monitor.config().clone();
    let keep = cfg.window_s + 30.0;
    let mut out = String::new();
    let mut k = 1;
    while t0 + cfg.step_s * k as f64 <= t1 + 1e-9 {
        let now = t0 + cfg.step_s * k as f64;
        let r = monitor
            .step(now, &live(traces, now, keep), stations, picker, model)
            .unwrap();
        report_text(&mut out, now, &r);
        k += 1;
    }
    final_text(&mut out, monitor);
    out
}

fn scene_gdms() -> String {
    let d: Doc =
        serde_json::from_str(&std::fs::read_to_string(fixtures().join("gdms_m5.json")).unwrap())
            .unwrap();
    let w0 = d.window[0];
    let tr =
        qn_mseed::read_traces(&std::fs::read(fixtures().join("gdms_m5.mseed")).unwrap()).unwrap();
    let mut all: Vec<Station> = gdms_stations();
    let resp = RespSet::load_dir(fixtures().join("resp")).unwrap();
    attach_responses(&mut all, &resp);
    let idx = StationIndex::new(all);
    // The thresholds, vote floor and windows the snapshot was recorded with
    // (P 0.5, S 0.4, votes from 0.4, windows growing by 0.03 of the travel
    // time), not the recall-first defaults, so that it goes on pinning the
    // code.
    let pn = PhaseNet::from_path(
        assets().join("models/phasenet_ethz_100hz.onnx"),
        PhaseNetConfig {
            p_threshold: 0.5,
            s_threshold: 0.4,
            ..PhaseNetConfig::default()
        },
    )
    .unwrap();
    let model = resolve(bundled("taiwan_h14_1d"), true);
    let mut cfg = MonitorConfig {
        magnitude: Some(magnitudes()),
        ..MonitorConfig::default()
    };
    cfg.locate.assoc.min_prob = 0.4;
    cfg.locate.rescan.frac = 0.03;
    let mut monitor = Monitor::new(cfg).unwrap();
    replay(&mut monitor, &tr, (w0, w0 + 330.0), &idx, &pn, &model)
}

#[test]
fn monitor_cycles_are_bit_identical_to_the_snapshot() {
    type Scene = fn() -> String;
    // 2026-12-19: events carry a plane-wave fit (`Detection::plane_wave`);
    // with its four `, plane_wave: …` fields cut from the text the hash is
    // the one before, 0x8dfc_ed86_f9fb_f19d. Then judgements carry their
    // grid node (`Judgement::node`), and the M5.0's Md 2.24, whose coda ran
    // past the window, is withheld (`md::MD_MAX`, record-limited coda);
    // nothing else changed. Then events carry the JMA Mj (on by default);
    // with `mj: None` the hash is the one before, 0x1770_1e75_d494_81d6.
    // Then automatic picks carry the neutral picker name `Ml("auto")`; with
    // the old name in its place the hash is the one before,
    // 0xdd79_56f2_d5fa_8ad9. Then events carry the W-phase tensor
    // (`Event::wphase`, Mww); with its four `, wphase: None` fields cut
    // from the text the hash is the one before, 0xdd25_8d46_17bb_1ecf.
    // Then judgements carry the out-of-network check and the superseded
    // flag (`Judgement::outer`, `superseded`); with their 15
    // `, outer: None, superseded: false` cut from the text the hash is the
    // one before, 0x7885_917d_5114_deef (this model has no far models, so
    // no outer search). 2026-12-22: origins carry their depth source
    // (`Origin::depth_source`, all 28 `Free` here); with the 28
    // `, depth_source: Free` cut from the text the hash is the one before,
    // 0x72a4_0234_8e61_f06f.
    let scenes: [(&str, Scene, u64); 1] = [("gdms", scene_gdms, 0x141f_ec12_8a29_f9bf)];
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("realtime_bits");
    let _ = std::fs::create_dir_all(&dir);
    let mut bad = Vec::new();
    for (name, scene, want) in scenes {
        let text = scene();
        let _ = std::fs::write(dir.join(format!("{name}.txt")), &text);
        let got = fnv(&text);
        eprintln!("{name}: {} lines, 0x{got:016x}", text.lines().count());
        if got != want {
            bad.push(format!("{name}: got 0x{got:016x}, want 0x{want:016x}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
