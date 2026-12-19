//! The review desk on a large regional earthquake, end to end: the JMA
//! strong-motion records of the 2026-12-18 M 7.1 east of Hokkaido (USGS
//! us7000u727) go through what the desk does — import
//! ([`crate::waveform_io`]), auto-pick, associate and locate
//! ([`crate::auto::integrate`]), then the desk's own locate (the `Locate`
//! command's job: `locate_desk` with the default settings from the event's
//! start — the stations lie outside the chosen Taiwan model's area, so
//! Japan's models whose boxes hold them compete with AK135) — and every
//! pick is printed against the USGS solution, with each candidate's
//! misfit.
//!
//! On 2026-12-19 (50 picks on 49 stations): JMA2001 holds every picked
//! station; JMA2020A holds 11 of 49 (and the start lies 304 km from its
//! box, beyond its 300 km reach), JMA2020B and C none, so JMA2001 is the
//! only other region's model. Its misfit is 0.821 s, AK135's 1.057 s (not
//! 10 % better): kept JMA2001, 47 of 50 picks used, 54.6 km from USGS, the
//! depth held at 33 km (the nearest station about 170 km away). AK135
//! alone, as the desk kept before, was 57.1 km from USGS.
//!
//! `#[ignore]`: the records are not in the repository. Run with
//!
//! ```text
//! QN_JMA_ACC_DIR=~/Downloads/acc cargo test -p qn-engine --lib \
//!     regional_check -- --ignored --nocapture
//! ```

use std::path::{Path, PathBuf};

use qn_core::traveltime::{Source, TravelTimeModel};
use qn_core::{Epoch, Hypocenter, Nslc, Origin, Phase, Station, Trace, geo};
use qn_locate::LocateConfig;
use qn_picker::{PhaseNet, PhaseNetConfig};
use qn_pipeline::autopick::{AutoPickConfig, PickControl, auto_pick_with};
use qn_pipeline::grouping::{GroupConfig, group_traces};
use qn_pipeline::locate::{DeskModels, Kept, locate_desk, locate_with_model, picked_positions};
use qn_pipeline::models::{ModelChoice, ModelRegistry, ResolvedModel};
use qn_pipeline::stations::StationIndex;
use qn_pipeline::workflow::AutoLocateConfig;
use qn_velocity::{BundledModel, Role};

use crate::auto::{AutoContext, AutoWindow, integrate};
use crate::workspace::Workspace;

/// USGS us7000u727 (Mww 7.1).
const USGS: Hypocenter = Hypocenter {
    // 2026-12-18 12:54:45.853 UTC
    time: 1_797_598_485.853,
    lat: 44.0264,
    lon: 147.6085,
    depth_km: 79.7,
};

fn velocity_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime")
}

/// Every `*_acc.csv` in `dir` (sorted), read as the desk imports it.
fn read_jma(dir: &Path) -> (Vec<Trace>, Vec<Station>) {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("the JMA folder")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with("_acc.csv"))
        })
        .collect();
    paths.sort();
    let (mut traces, mut stations) = (Vec::new(), Vec::new());
    for path in paths {
        let bytes = std::fs::read(&path).expect("a JMA file");
        match crate::waveform_io::read_waveform_file(&path, &bytes) {
            Ok(loaded) => {
                traces.extend(loaded.traces);
                stations.extend(loaded.stations);
            }
            Err(err) => eprintln!("{}: {err}", path.display()),
        }
    }
    (traces, stations)
}

fn fmt_t(t: Epoch) -> String {
    qn_core::time::format(t, "%H:%M:%S%.3f")
}

/// The desk's locate of `event` and a per-pick table.
fn report(
    label: &str,
    origin: &Origin,
    event: &qn_core::Event,
    index: &StationIndex,
    traces: &[Trace],
    model: &dyn TravelTimeModel,
    regional_window: bool,
) {
    let h = origin.hypo;
    let off = geo::distance_km(h.lat, h.lon, USGS.lat, USGS.lon);
    let used = origin.arrivals.iter().filter(|a| a.used).count();
    let used_sta = {
        let mut s: Vec<_> = origin
            .arrivals
            .iter()
            .filter(|a| a.used)
            .map(|a| a.nslc.station_id())
            .collect();
        s.sort();
        s.dedup();
        s.len()
    };
    let picked_sta = {
        let mut s: Vec<_> = event.picks.iter().map(|p| p.nslc.station_id()).collect();
        s.sort();
        s.dedup();
        s.len()
    };
    let n_s = event.picks.iter().filter(|p| p.phase == Phase::S).count();
    eprintln!(
        "\n== {label}: {:.4} N {:.4} E depth {:.1} km (ERH {:.1}, ERZ {:.1}) time {} RMS {:.3} s GAP {:.0}° \
         model {:?}\n   {used} used ({} P / {} S) on {used_sta} stations of {} picks ({n_s} S) on \
         {picked_sta} stations; {off:.1} km from USGS, Δt0 {:+.2} s",
        h.lat,
        h.lon,
        h.depth_km,
        origin.erh_km,
        origin.erz_km,
        fmt_t(h.time),
        origin.rms,
        origin.gap_deg,
        origin.velocity_model,
        origin.n_p,
        origin.n_s,
        event.picks.len(),
        h.time - USGS.time,
    );
    let ak135 = crate::assets::global_travel_times(BundledModel::with_role(Role::DeskGlobal))
        .expect("AK135");
    let usgs_src = Source {
        lat: USGS.lat,
        lon: USGS.lon,
        depth_km: USGS.depth_km,
    };
    // HYPO71's distance window as the locator forms it at the solution.
    let cfg = LocateConfig::default();
    let mut dists: Vec<f64> = origin
        .arrivals
        .iter()
        .filter(|a| event.picks[a.pick_index].weight_factor() > 0.0)
        .map(|a| a.distance_km)
        .collect();
    dists.sort_by(f64::total_cmp);
    let k = cfg.near_stations.min(dists.len()).max(1) - 1;
    let xnear = cfg.x_near.max(dists.get(k).copied().unwrap_or(0.0));
    let mut xfar = cfg.x_far.max(xnear + 50.0);
    // The regional window: the desk's locate in a global table or another
    // region's model (`locate_regional`).
    if regional_window && dists.first().is_some_and(|&d| d > cfg.x_far) {
        xfar = xfar.max(xnear * cfg.x_far / cfg.x_near);
    }
    eprintln!("   distance window at the solution: XNEAR {xnear:.0} km, XFAR {xfar:.0} km");
    eprintln!(
        "   {:<14} {:>3} {:>7} {:>11} {:>8} {:>8} {:>8} {:>8} {:>8} {:>7} {:>5} reason",
        "station",
        "ph",
        "Δ km",
        "pick UTC",
        "rec−pick",
        "obs tt",
        "AK135",
        "model",
        "resAK",
        "res",
        "w"
    );
    let mut rows: Vec<_> = origin.arrivals.iter().collect();
    rows.sort_by(|a, b| {
        let pa = &event.picks[a.pick_index];
        let pb = &event.picks[b.pick_index];
        let da = index.get(&pa.nslc.station_id()).map_or(f64::INFINITY, |s| {
            geo::distance_km(USGS.lat, USGS.lon, s.lat, s.lon)
        });
        let db = index.get(&pb.nslc.station_id()).map_or(f64::INFINITY, |s| {
            geo::distance_km(USGS.lat, USGS.lon, s.lat, s.lon)
        });
        da.total_cmp(&db)
    });
    for a in rows {
        let pick = &event.picks[a.pick_index];
        let Some(st) = index.get(&pick.nslc.station_id()) else {
            continue;
        };
        let rcv = index.receiver(&pick.nslc.station_id()).expect("receiver");
        let d = geo::distance_km(USGS.lat, USGS.lon, st.lat, st.lon);
        let start = traces
            .iter()
            .filter(|t| t.nslc.station_id() == pick.nslc.station_id())
            .map(|t| t.start)
            .fold(f64::INFINITY, f64::min);
        let tt_ak = ak135
            .time(pick.phase, d / geo::KM_PER_DEG, USGS.depth_km)
            .unwrap_or(f64::NAN);
        let ttm = model
            .travel_time(pick.phase, &usgs_src, &rcv)
            .map_or(f64::NAN, |t| t.time);
        let obs = pick.time - USGS.time;
        let reason = if a.used {
            String::new()
        } else if pick.weight_factor() == 0.0 {
            "weight 0".into()
        } else if a.distance_km >= xfar {
            format!("distance weight 0 ({:.0} km ≥ XFAR)", a.distance_km)
        } else if !a.residual.is_finite() {
            "no travel time".into()
        } else {
            format!("gated (|res| {:.2} s)", a.residual.abs())
        };
        eprintln!(
            "   {:<14} {:>3} {:>7.1} {:>11} {:>8.2} {:>8.2} {:>8.2} {:>8.2} {:>8.2} {:>7.2} {:>5.2} {}",
            pick.nslc.to_string(),
            pick.phase.to_string(),
            d,
            fmt_t(pick.time),
            start - pick.time,
            obs,
            tt_ak,
            ttm,
            obs - tt_ak,
            a.residual,
            a.weight,
            reason
        );
    }
}

/// PhaseNet over every instrument of `traces` in `window`, as the desk's
/// auto-pick runs it.
fn pick_all(
    traces: &[Trace],
    window: (Epoch, Epoch),
    config: PhaseNetConfig,
    keep_curves: bool,
) -> qn_pipeline::autopick::AutoPickResult {
    let instruments = group_traces(traces, Some(window), &GroupConfig::default()).unwrap();
    let picker = PhaseNet::from_onnx_bytes(crate::assets::PHASENET_ONNX, config).unwrap();
    auto_pick_with(
        &picker,
        &instruments,
        &AutoPickConfig {
            keep_curves,
            ..AutoPickConfig::default()
        },
        &PickControl {
            on_station: None,
            cancel: None,
            on_start: None,
            on_position: None,
            on_finish: None,
            on_failure: None,
        },
    )
}

/// Every PhaseNet pick without the SNR gate and the S-near-P rule, by
/// station, against IASP91 from the USGS hypocentre and the record start.
#[test]
#[ignore = "needs the JMA records of 2026-12-18 (QN_JMA_ACC_DIR)"]
fn hokkaido_20261218_raw_picks() {
    let Some(dir) = std::env::var_os("QN_JMA_ACC_DIR") else {
        eprintln!("QN_JMA_ACC_DIR is not set");
        return;
    };
    let (traces, stations) = read_jma(Path::new(&dir));
    let index = StationIndex::new(stations);
    let t0 = traces.iter().map(|t| t.start).fold(f64::INFINITY, f64::min);
    let t1 = traces
        .iter()
        .map(|t| t.end())
        .fold(f64::NEG_INFINITY, f64::max);
    let kept = pick_all(&traces, (t0, t1), PhaseNetConfig::default(), false).picks;
    let raw = pick_all(
        &traces,
        (t0, t1),
        PhaseNetConfig {
            min_snr: 0.0,
            s_near_p_s: 0.0,
            ..PhaseNetConfig::default()
        },
        true,
    );
    let curves = raw.curves();
    let raw = raw.picks;
    let iasp = crate::assets::global_travel_times(BundledModel::with_role(Role::Teleseism))
        .expect("IASP91");
    let mut rows: Vec<(f64, &Station)> = index
        .stations()
        .iter()
        .map(|s| (geo::distance_km(USGS.lat, USGS.lon, s.lat, s.lon), s))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut late, mut late_picked) = (0, 0);
    for (d, st) in rows {
        let delta = d / geo::KM_PER_DEG;
        let p91 = USGS.time + iasp.p(delta, USGS.depth_km).unwrap_or(f64::NAN);
        let s91 = USGS.time + iasp.s(delta, USGS.depth_km).unwrap_or(f64::NAN);
        let start = traces
            .iter()
            .filter(|t| t.nslc.station_id() == st.id)
            .map(|t| t.start)
            .fold(f64::INFINITY, f64::min);
        let picks: Vec<String> = raw
            .iter()
            .filter(|p| p.nslc.station_id() == st.id)
            .map(|p| {
                let theory = if p.phase == Phase::P { p91 } else { s91 };
                let keep = kept
                    .iter()
                    .any(|k| k.nslc == p.nslc && k.phase == p.phase && k.time == p.time);
                format!(
                    "{}{} @start{:+.1} res91 {:+.1} p {:.2} snr {:.1}",
                    if keep { "" } else { "~" },
                    p.phase,
                    p.time - start,
                    p.time - theory,
                    p.probability.unwrap_or(f32::NAN),
                    p.snr.unwrap_or(f32::NAN)
                )
            })
            .collect();
        if start > p91 - 1.0 {
            late += 1;
            if kept
                .iter()
                .any(|k| k.nslc.station_id() == st.id && k.phase == Phase::P)
            {
                late_picked += 1;
            }
        }
        // The largest S probability within 15 s of IASP91's S, and anywhere.
        let (mut s_near, mut s_any) = (0f32, 0f32);
        if let Some(c) = curves.iter().find(|c| c.station == st.id) {
            for (i, &v) in c.curves.s.iter().enumerate() {
                let t = c.curves.start + i as f64 / c.curves.rate;
                s_any = s_any.max(v);
                if (t - s91).abs() <= 15.0 {
                    s_near = s_near.max(v);
                }
            }
        }
        eprintln!(
            "{:<8} {d:6.1} km start−P {:+7.2} start−S {:+7.2} maxS(S91±15) {s_near:.2} maxS {s_any:.2}  {}",
            st.id.sta,
            start - p91,
            start - s91,
            picks.join(" | ")
        );
    }
    eprintln!("records starting after P − 1 s: {late}, with a kept P pick: {late_picked}");
}

#[test]
#[ignore = "needs the JMA records of 2026-12-18 (QN_JMA_ACC_DIR)"]
fn hokkaido_20261218_through_the_desk() {
    let Some(dir) = std::env::var_os("QN_JMA_ACC_DIR") else {
        eprintln!("QN_JMA_ACC_DIR is not set");
        return;
    };
    let (traces, stations) = read_jma(Path::new(&dir));
    let index = StationIndex::new(stations);
    let t0 = traces.iter().map(|t| t.start).fold(f64::INFINITY, f64::min);
    let t1 = traces
        .iter()
        .map(|t| t.end())
        .fold(f64::NEG_INFINITY, f64::max);
    let mut channels: Vec<Nslc> = traces.iter().map(|t| t.nslc.clone()).collect();
    channels.sort();
    channels.dedup();
    eprintln!(
        "{} traces on {} stations, {} – {}",
        traces.len(),
        index.stations().len(),
        fmt_t(t0),
        fmt_t(t1)
    );

    let picked = pick_all(&traces, (t0, t1), PhaseNetConfig::default(), false);
    let n_p = picked.picks.iter().filter(|p| p.phase == Phase::P).count();
    eprintln!(
        "auto picks: {} ({n_p} P, {} S)",
        picked.picks.len(),
        picked.picks.len() - n_p
    );

    let registry = ModelRegistry::new(velocity_dir());
    // The workbench associates in the monitor's model (TW-H14 1-D before
    // any 3-D table is built).
    let monitor: ResolvedModel = registry
        .resolve(&ModelChoice::new(BundledModel::with_role(Role::Default)))
        .unwrap();
    let locate = AutoLocateConfig::default();
    let ctx = AutoContext {
        stations: &index,
        model: &monitor,
        traces: &traces,
        locate: &locate,
        magnitude: None,
        gf_store: None,
        cancel: None,
    };
    let mut ws = Workspace::new();
    let window = AutoWindow { t0, t1, channels };
    let summary = integrate(&mut ws, picked.picks, &window, &ctx, &mut |_, _, _| {})
        .unwrap()
        .unwrap();
    eprintln!(
        "integrate: {} events, {} associated, {} unassociated",
        summary.events, summary.associated, summary.unassociated
    );
    let Some(id) = summary
        .created
        .iter()
        .max_by_key(|id| ws.event_picks(id).count())
    else {
        panic!("no event");
    };
    let event = ws.core_event(id).unwrap();
    if let Some(origin) = &event.origin {
        report(
            "auto-pick location",
            origin,
            &event,
            &index,
            &traces,
            &monitor,
            false,
        );
    }

    // The desk's locate (manual mode): the chosen model (default TW-H14
    // 1-D with station terms) and AK135, the default settings, from the
    // event's start; the solution the picks fit better is kept — or AK135
    // alone, the stations lying outside the Taiwan models' area.
    let start = ws.event(id).and_then(|e| e.start);
    let choice = ModelChoice::new(BundledModel::with_role(Role::Default)).with_terms(true);
    let chosen = registry.resolve(&choice).unwrap();
    let global = registry
        .resolve_global(&choice, BundledModel::with_role(Role::DeskGlobal))
        .unwrap();
    // Before: the chosen model alone, HypoGo's window, the locator's own
    // starts (as the desk located without a global model).
    for (label, from) in [("before, event start", start), ("before, no start", None)] {
        match locate_with_model(&event, &index, &chosen, &LocateConfig::default(), from) {
            Ok(origin) => report(label, &origin, &event, &index, &traces, &chosen, false),
            Err(err) => eprintln!("{label} failed: {err}"),
        }
    }
    for (label, from) in [("desk locate", start), ("desk locate, no start", None)] {
        // The other regions' models the desk tries: those whose box holds
        // the picked stations and reaches the start.
        let picked = picked_positions(&event, &index);
        let source = from.map(|h| (h.lat, h.lon));
        for b in BundledModel::locatable().filter(|b| b.entry().region == "japan") {
            let Some(v) = registry.validity(&b.into()) else {
                continue;
            };
            let held = picked
                .iter()
                .filter(|&&(la, lo)| v.holds_station(la, lo))
                .count();
            eprintln!(
                "   {label}: {} holds {held} of {} picked stations, start {} → {}",
                b.name(),
                picked.len(),
                source.map_or("unknown".to_owned(), |(la, lo)| format!(
                    "{:.0} km from its box",
                    v.distance_km(la, lo)
                )),
                if v.leaves(&picked, source) {
                    "no candidate"
                } else {
                    "a candidate"
                }
            );
        }
        let others = registry.resolve_other_regions(&choice, &picked, source);
        let other_models: Vec<&dyn TravelTimeModel> =
            others.iter().map(|m| m as &dyn TravelTimeModel).collect();
        let begun = std::time::Instant::now();
        let desk = locate_desk(
            &event,
            &index,
            &DeskModels {
                chosen: &chosen,
                validity: chosen.validity.as_ref(),
                others: &other_models,
                global: &global,
            },
            &LocateConfig::default(),
            from,
        );
        let ms = begun.elapsed().as_secs_f64() * 1e3;
        match desk {
            Ok(desk) => {
                let kept: &ResolvedModel = match desk.kept {
                    Kept::Chosen => &chosen,
                    Kept::Other(i) => &others[i],
                    Kept::Global => &global,
                };
                let fmt = |m: Option<f64>| m.map_or("failed".to_owned(), |m| format!("{m:.3} s"));
                let chosen_misfit = if desk.outside {
                    "not a candidate (stations outside its area)".to_owned()
                } else {
                    fmt(desk.chosen_misfit)
                };
                let other_misfits: Vec<String> = others
                    .iter()
                    .zip(&desk.other_misfits)
                    .map(|(m, &misfit)| format!("{} {}", m.name(), fmt(misfit)))
                    .collect();
                let h = desk.origin.hypo;
                eprintln!(
                    "\n== {label}: misfit {} {chosen_misfit}, other regions [{}], {} {} → kept {} \
                     ({ms:.0} ms): {:.1} km from USGS, depth {:.1} km{}",
                    chosen.name(),
                    other_misfits.join(", "),
                    global.name(),
                    fmt(desk.global_misfit),
                    kept.name(),
                    geo::distance_km(h.lat, h.lon, USGS.lat, USGS.lon),
                    h.depth_km,
                    if desk.origin.depth_fixed {
                        " (held)"
                    } else {
                        ""
                    },
                );
                report(
                    label,
                    &desk.origin,
                    &event,
                    &index,
                    &traces,
                    kept,
                    desk.kept != Kept::Chosen,
                );
            }
            Err(err) => eprintln!("{label} failed: {err}"),
        }
        // Each other region's model alone, as the desk locates it.
        for m in &others {
            match qn_pipeline::locate::locate_regional(
                &event,
                &index,
                m,
                &LocateConfig::default(),
                from,
            ) {
                Ok(origin) => {
                    let h = origin.hypo;
                    eprintln!(
                        "   {label}, {} alone: {:.4} N {:.4} E depth {:.1} km{}, {:.1} km from USGS",
                        m.name(),
                        h.lat,
                        h.lon,
                        h.depth_km,
                        if origin.depth_fixed { " (held)" } else { "" },
                        geo::distance_km(h.lat, h.lon, USGS.lat, USGS.lon),
                    );
                }
                Err(err) => eprintln!("   {label}, {} alone failed: {err}", m.name()),
            }
        }
    }
}
