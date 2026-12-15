//! Bit snapshot of the automatic monitor (`qn_pipeline::realtime`): every
//! cycle's report (each change with its whole event, the counters, every
//! judged candidate) and, at the end, every event and every pool pick, as
//! `{:?}` text (which prints every `f64` exactly), hashed with FNV-1a and
//! compared with constants recorded before the monitor's cycle was split
//! up and its magnitudes measured on traces cleaned once per cycle. Any
//! change of a single bit fails it; the wall-clock `took` is left out. The
//! texts go to `$CARGO_TARGET_TMPDIR/realtime_bits/<scene>.txt` for diffing.
//!
//! Scenes: the gdms-eq M5.0 replayed through PhaseNet with magnitudes; a
//! synthetic quake with a dead channel and an aftershock through STA/LTA
//! with magnitudes; the STA/LTA cursors over gaps, time going backwards and
//! too few stations; dense glitches (withdrawn and final events).
//!
//! The last bits of `sin`/`exp`/`ln` and of tract's kernels depend on the
//! platform, so the constants are recorded on Apple Silicon macOS and the
//! test runs only there.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

mod common;

use std::fmt::Write as _;

use common::*;
use qn_core::{ChannelInfo, ResponseUnits, Station, Trace};
use qn_magnitude::{MagnitudeConfig, MdConfig, MlConfig};
use qn_picker::{PhaseNet, PhaseNetConfig, Picker, StaLtaConfig, StaLtaPicker};
use qn_pipeline::models::{ModelChoice, ModelRegistry, ResolvedModel};
use qn_pipeline::realtime::{Monitor, MonitorConfig, StepReport};
use qn_pipeline::resp::{RespSet, attach_responses};
use qn_pipeline::stations::StationIndex;
use qn_velocity::BundledModel;
use serde::Deserialize;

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
    ModelRegistry::new(assets().join("velocity"))
        .resolve(&ModelChoice::new(model).with_terms(terms))
        .unwrap()
}

fn stalta() -> Picker {
    Picker::from(StaLtaPicker::new(StaLtaConfig::default()).unwrap())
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

/// `st` with Z/N/E channels of a flat velocity response.
fn with_response(mut st: Station) -> Station {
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
            sensitivity: Some(2.0e9),
            sensitivity_freq: Some(1.0),
            units: ResponseUnits::Velocity,
            paz: None,
        });
    }
    st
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

/// Steps every `step_s` from `t0 + step_s` to `t1` over a live store's view.
fn replay(
    monitor: &mut Monitor,
    traces: &[Trace],
    (t0, t1): (f64, f64),
    stations: &StationIndex,
    picker: &Picker,
    model: &ResolvedModel,
) -> String {
    let cfg = monitor.config().clone();
    let keep = cfg.window_s + cfg.pick_lead_s;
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
    let pn = Picker::from(
        PhaseNet::from_path(
            assets().join("models/phasenet_ethz_100hz.onnx"),
            PhaseNetConfig::default(),
        )
        .unwrap(),
    );
    let model = resolve(BundledModel::TaiwanH14_1D, true);
    let cfg = MonitorConfig {
        magnitude: Some(magnitudes()),
        ..MonitorConfig::default()
    };
    let mut monitor = Monitor::new(cfg).unwrap();
    replay(&mut monitor, &tr, (w0, w0 + 330.0), &idx, &pn, &model)
}

fn scene_stalta_quakes() -> String {
    let (sts, _) = network();
    let sts: Vec<Station> = sts.into_iter().map(with_response).collect();
    let idx = StationIndex::new(sts.clone());
    let m = h14();
    let t0 = 1_800_000_000.0;
    let quakes = [
        Quake {
            lat: 23.85,
            lon: 121.45,
            depth_km: 12.0,
            time: t0 + 100.0,
            amp: 3000.0,
        },
        Quake {
            lat: 23.95,
            lon: 121.55,
            depth_km: 8.0,
            time: t0 + 160.0,
            amp: 1500.0,
        },
    ];
    let mut traces = records(&m, &sts, &quakes, t0, 420.0, 7);
    // A dead vertical (QC drops it from the magnitudes) and a railed north.
    for t in traces.iter_mut() {
        if t.nslc.sta == "ESL" && t.nslc.cha == "HHZ" {
            t.data.iter_mut().for_each(|v| *v = 0.0);
        }
        if t.nslc.sta == "CHK" && t.nslc.cha == "HHN" {
            t.data.iter_mut().for_each(|v| *v = 8_388_607.0);
        }
    }
    let model = resolve(BundledModel::TaiwanH14_1D, false);
    let cfg = MonitorConfig {
        magnitude: Some(magnitudes()),
        ..MonitorConfig::default()
    };
    let mut monitor = Monitor::new(cfg).unwrap();
    replay(
        &mut monitor,
        &traces,
        (t0, t0 + 420.0),
        &idx,
        &stalta(),
        &model,
    )
}

fn scene_cursors() -> String {
    let (sts, idx) = network();
    let t0 = 1_800_000_000.0;
    let q = Quake {
        lat: 23.85,
        lon: 121.45,
        depth_km: 12.0,
        time: t0 + 40.0,
        amp: 3000.0,
    };
    let traces = records(&h14(), &sts, &[q], t0, 240.0, 11);
    let model = resolve(BundledModel::TaiwanH14_1D, false);
    let picker = stalta();
    let mut monitor = Monitor::new(MonitorConfig::default()).unwrap();
    let cut = |a: f64, b: f64| -> Vec<Trace> {
        traces
            .iter()
            .filter_map(|t| t.slice(t0 + a, t0 + b))
            .collect()
    };
    let gap: Vec<Trace> = cut(0.0, 60.0).into_iter().chain(cut(90.0, 120.0)).collect();
    let fewer: Vec<Trace> = cut(0.0, 75.0)
        .into_iter()
        .filter(|t| t.nslc.sta != "HWA")
        .collect();
    let three: Vec<Trace> = cut(0.0, 90.0)
        .into_iter()
        .filter(|t| ["EGC", "ESL", "ETM"].contains(&t.nslc.sta.as_str()))
        .collect();
    let mut out = String::new();
    for (now, tr) in [
        (60.0, cut(0.0, 60.0)),
        (75.0, cut(0.0, 60.0)),
        (120.0, gap.clone()),
        (135.0, gap),
        (60.0, cut(0.0, 60.0)),
        (75.0, fewer),
        (90.0, three),
        (105.0, vec![]),
        (150.0, cut(0.0, 150.0)),
        (165.0, cut(0.0, 165.0)),
        (240.0, cut(0.0, 240.0)),
    ] {
        let r = monitor.step(t0 + now, &tr, &idx, &picker, &model).unwrap();
        report_text(&mut out, t0 + now, &r);
    }
    final_text(&mut out, &monitor);
    out
}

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

fn scene_glitches() -> String {
    let (sts, idx) = network();
    let t0 = 1_800_000_000.0;
    let mut traces = records(&h14(), &sts, &[], t0, 330.0, 2024);
    add_glitches(&mut traces, 8, 4000.0, 99);
    let model = resolve(BundledModel::TaiwanH14_1D, false);
    let mut monitor = Monitor::new(MonitorConfig::default()).unwrap();
    replay(
        &mut monitor,
        &traces,
        (t0, t0 + 585.0),
        &idx,
        &stalta(),
        &model,
    )
}

#[test]
fn monitor_cycles_are_bit_identical_to_the_snapshot() {
    type Scene = fn() -> String;
    let scenes: [(&str, Scene, u64); 4] = [
        ("gdms", scene_gdms, 0x8dfc_ed86_f9fb_f19d),
        ("stalta_quakes", scene_stalta_quakes, 0xe66c_9d3e_9ae5_f5bc),
        ("cursors", scene_cursors, 0x6ad0_c703_4b2c_e0c2),
        ("glitches", scene_glitches, 0x20ae_39db_af2f_1231),
    ];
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
