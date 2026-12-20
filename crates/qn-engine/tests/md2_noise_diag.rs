//! Diagnosis scaffolding, not product code: the 2026-12-15 07:21:39.9 UTC
//! Md 2.1 in central Taiwan (23.852 N 120.582 E, 23.5 km) that headlined
//! Mwp 7.0 once 加入全球測站 had added the global stations — noise read as
//! teleseismic magnitudes.
//!
//! - `md2_desk`: the review desk itself ([`qn_engine::Engine`]): the
//!   event's miniSEED imported, P and S placed on the 15 nearest stations at
//!   the default model's times from the reported origin, Locate, then
//!   加入全球測站 (EarthScope FDSN) and the magnitudes, Mww among them.
//!   Prints the magnitude table and the diagnostics, and keeps the origin
//!   and the picks for the next test (`desk_view.json`).
//! - `md2_readings`: the same global stations through
//!   [`qn_engine::global_stations`], fetched over the spans the desk asks
//!   for, and every teleseismic scale station by station: distance, signal
//!   and noise readings, SNR, window lengths; and each station's record
//!   start against the 300 s before P the W phase reads.
//! - `md2_noise_false_pass`: the same channels over six and a half hours
//!   before the event, and every scale at false origins every 5 minutes (at
//!   the same epicentre, a station left out while a catalogued earthquake
//!   of M 4.5 or more is within reach): the stations' SNR distribution and
//!   how often noise passes.
//! - `real_events_all_scales`: every teleseismic scale of the shallow
//!   parity earthquakes (`mwp_parity.rs`'s `QN_PARITY_CACHE`), on whole
//!   records and cut to the spans a desk holds — what the noise gates cost
//!   real events.
//!
//! `md2_desk` also moves every pick 0.3 s earlier after 加入全球測站 and
//! locates again: the global records then start after the 300 s before P
//! that Mww reads (they were fetched from exactly there), which is how the
//! desk came to say "記錄起點太晚" for every station.
//!
//! `QN_MD2_MSEED`: the event's miniSEED (198 TW HH channels, 66 stations
//! within 2.03°; a copy: it is only read); `QN_MD2_OUT`: where the fetched
//! records are kept and the dumps go. Public FDSN services only (EarthScope
//! station, dataselect, response; USGS ComCat events; IRIS Syngine for the
//! desk's Mww). Run with
//! `cargo test -p qn-engine --release --test md2_noise_diag -- --ignored --nocapture --test-threads 1`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError};
use qn_core::traveltime::{Receiver as Rcv, Source, TravelTimeModel};
use qn_core::{
    Epoch, Event, Hypocenter, Nslc, Origin, Phase, Pick, Station, StationId, Trace, geo,
};
use qn_engine::{
    Engine, EngineClock, EngineCommand, EngineConfig, EngineEvent, EventView, ManualClock,
    global_stations,
};
use qn_magnitude::{
    MagnitudeConfig, SkipReason, TeleConfig, TeleResult, TeleScale, fetch_span, pp_time,
    required_span,
};
use qn_net::{DataRequest, EARTHSCOPE_FDSN, EventQuery, FdsnClient, StationQuery, USGS_FDSN};
use qn_pipeline::magnitude::{MagnitudeTravelTimes, magnitude_report};
use qn_pipeline::models::{ModelChoice, ModelRegistry};
use qn_velocity::{BundledModel, Role};

/// The origin the desk reported: 2026-12-15 07:21:39.936 UTC, 23.8520 N
/// 120.5823 E, 23.5 km.
const REPORTED: Hypocenter = Hypocenter {
    time: 1_797_319_299.936,
    lat: 23.8520,
    lon: 120.5823,
    depth_km: 23.5,
};

/// Stations given a P and an S for the location.
const N_PICKED: usize = 15;

fn mseed_path() -> Option<PathBuf> {
    std::env::var_os("QN_MD2_MSEED").map(PathBuf::from)
}

fn out_dir() -> PathBuf {
    let p = std::env::var_os("QN_MD2_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("qn-md2-diag"));
    std::fs::create_dir_all(&p).expect("out dir");
    p
}

/// `name` from the out dir, else `fetch()` written there.
fn cached(name: &str, fetch: impl FnOnce() -> Vec<u8>) -> Vec<u8> {
    let path = out_dir().join(name);
    if let Ok(bytes) = std::fs::read(&path) {
        return bytes;
    }
    let bytes = fetch();
    std::fs::write(&path, &bytes).expect("cache write");
    bytes
}

fn utc(t: Epoch) -> String {
    let s = t.floor();
    let ms = ((t - s) * 1000.0).round() as i64;
    let dt = chrono::DateTime::from_timestamp(s as i64, 0).expect("time");
    format!("{}.{:03}", dt.format("%Y-%m-%d %H:%M:%S"), ms)
}

fn velocity_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime")
}

fn rcv(s: &Station) -> Rcv {
    Rcv {
        id: s.id.to_string(),
        lat: s.lat,
        lon: s.lon,
        elev_km: s.elev_km(),
    }
}

fn src(h: &Hypocenter) -> Source {
    Source {
        lat: h.lat,
        lon: h.lon,
        depth_km: h.depth_km,
    }
}

/// The bundled GDMS station list, by station code.
fn gdms() -> BTreeMap<String, Station> {
    qn_pipeline::stations::parse_station_csv(qn_engine::assets::GDMS_STATIONS_CSV, None)
        .expect("GDMS list")
        .into_iter()
        .map(|s| (s.id.sta.clone(), s))
        .collect()
}

// ------------------------------------------------------------ the desk

fn wait_view(
    rx: &Receiver<EngineEvent>,
    timeout: Duration,
    mut ready: impl FnMut(&EventView) -> bool,
) -> Option<EventView> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(EngineEvent::EventChanged(view)) => {
                if ready(&view) {
                    return Some(*view);
                }
            }
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    None
}

fn idle_view(rx: &Receiver<EngineEvent>, first: EventView) -> EventView {
    let mut view = first;
    loop {
        match wait_view(rx, Duration::from_secs(5), |_| true) {
            Some(next) => view = next,
            None if view.pending.is_none() && view.measuring.is_none() => return view,
            None => {}
        }
    }
}

fn print_magnitudes(v: &EventView) {
    if let Some(o) = &v.origin {
        println!(
            "origin {} {:?} N {:?} E {:?} km, rms {:?}, nP {} nS {}, {} stations, {}",
            o.time.map(utc).unwrap_or_default(),
            o.lat,
            o.lon,
            o.depth_km,
            o.rms,
            o.n_p,
            o.n_s,
            o.n_stations,
            o.velocity_model
        );
    }
    for m in &v.magnitudes {
        println!(
            "  {:<6} {:?} ±{:?} n {} preferred {} lower_bound {} stations {:?}",
            m.mag_type, m.value, m.uncertainty, m.n_used, m.preferred, m.lower_bound, m.stations
        );
    }
    for d in &v.magnitude_diagnostics {
        println!(
            "  {:<6} not read: {} {:?} ({}/{})",
            d.mag_type, d.reason, d.detail, d.n_valid, d.min_stations
        );
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct DeskResult {
    origin: Option<(f64, f64, f64, f64)>,
    picks: Vec<(String, String, f64)>,
}

/// The review desk: import, P and S on the 15 nearest stations at the
/// default model's times from the reported origin, Locate, 加入全球測站.
#[test]
#[ignore = "diagnosis: needs QN_MD2_MSEED and the network (EarthScope FDSN, IRIS Syngine)"]
fn md2_desk() {
    let Some(path) = mseed_path() else { return };
    let out = out_dir();
    let shared =
        qn_engine::SharedState::in_memory(qn_engine::ClockSpec::System).expect("shared state");
    shared
        .config
        .apply(qn_engine::ConfigCommand::SourceUpsert {
            source: serde_json::json!({
                "id": "earthscope-fdsn-test", "name": "EarthScope", "protocol": "fdsn",
                "enabled": true, "auto_connect": false, "endpoint": EARTHSCOPE_FDSN,
            }),
        })
        .expect("source");
    shared.install_responses();
    let data_dir = out.join("engine_data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let engine = Engine::spawn(
        EngineConfig {
            tick: Duration::from_millis(20),
            offline: true,
            catalog_url: Some("http://127.0.0.1:1".into()),
            data_dir: Some(data_dir),
            events_dir: None,
            shared: Some(Arc::clone(&shared)),
            magnitude_settle: Duration::ZERO,
            magnitude_relocate_settle: Duration::ZERO,
            ..EngineConfig::default()
        },
        Arc::new(ManualClock::new(REPORTED.time + 86_400.0)) as Arc<dyn EngineClock>,
    );
    let rx = engine.events();
    engine
        .send(EngineCommand::LoadMseed {
            paths: vec![path],
            append: false,
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(300);
    let loaded = loop {
        assert!(Instant::now() < deadline, "MseedLoaded");
        if let Ok(EngineEvent::MseedLoaded(v)) = rx.recv_timeout(Duration::from_millis(50)) {
            break v;
        }
    };
    println!(
        "imported {} channels, {} .. {}",
        loaded.channels.len(),
        utc(loaded.t0),
        utc(loaded.t1)
    );
    let list = gdms();
    let registry = ModelRegistry::new(velocity_dir());
    let model = registry
        .resolve(&ModelChoice::new(BundledModel::with_role(Role::Default)))
        .expect("default model");
    let s = src(&REPORTED);
    let mut by_station: BTreeMap<StationId, Vec<Nslc>> = BTreeMap::new();
    for n in &loaded.channels {
        by_station
            .entry(n.station_id())
            .or_default()
            .push(n.clone());
    }
    let mut near: Vec<(f64, &Station, &Vec<Nslc>)> = by_station
        .iter()
        .filter_map(|(id, chans)| {
            let st = list.get(&id.sta)?;
            let km = geo::distance_km(REPORTED.lat, REPORTED.lon, st.lat, st.lon);
            Some((km, st, chans))
        })
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut placed = (0, 0);
    for (km, st, chans) in near.iter().take(N_PICKED) {
        let z = chans.iter().find(|n| n.is_vertical());
        let h = chans
            .iter()
            .find(|n| !n.is_vertical() && n.cha.ends_with(['E', 'N', '1', '2']));
        let (Some(z), Some(h)) = (z, h) else { continue };
        let r = rcv(st);
        if let Some(tp) = model.travel_time(Phase::P, &s, &r) {
            engine
                .send(EngineCommand::PlacePick {
                    nslc: z.clone(),
                    phase: Phase::P,
                    time: REPORTED.time + tp.time,
                })
                .unwrap();
            placed.0 += 1;
        }
        if let Some(ts) = model.travel_time(Phase::S, &s, &r) {
            engine
                .send(EngineCommand::PlacePick {
                    nslc: h.clone(),
                    phase: Phase::S,
                    time: REPORTED.time + ts.time,
                })
                .unwrap();
            placed.1 += 1;
        }
        println!("  pick {} at {km:.1} km", st.id.sta);
    }
    println!("{} P and {} S placed", placed.0, placed.1);
    engine
        .send(EngineCommand::Locate {
            model: "taiwan_h14_1d".into(),
            station_terms: false,
        })
        .unwrap();
    assert!(
        wait_view(&rx, Duration::from_secs(120), |v| v.pending.as_deref()
            == Some("locating"))
        .is_some(),
        "Locate did not start"
    );
    let located =
        wait_view(&rx, Duration::from_secs(900), |v| v.pending.is_none()).expect("located");
    let located = idle_view(&rx, located);
    println!("== located");
    print_magnitudes(&located);
    engine.send(EngineCommand::AddGlobalStations).unwrap();
    let sent = Instant::now();
    let mut adding = false;
    let mut stages: Vec<(String, f64)> = Vec::new();
    let added = wait_view(&rx, Duration::from_secs(1800), |v| {
        adding |= v.pending.as_deref() == Some("global_stations");
        if let Some(p) = v.progress.as_ref().or(v.measuring.as_ref())
            && stages.last().map(|(s, _)| s) != Some(&p.stage)
        {
            stages.push((p.stage.clone(), sent.elapsed().as_secs_f64()));
        }
        let done = adding && v.pending.is_none() && v.measuring.is_none();
        if done {
            stages.push(("done".into(), sent.elapsed().as_secs_f64()));
        }
        done
    })
    .expect("global stations");
    let timeline: Vec<String> = stages
        .iter()
        .map(|(s, t)| format!("{s} at {t:.1} s"))
        .collect();
    println!("加入全球測站 stages: {}", timeline.join(", "));
    let view = idle_view(&rx, added);
    println!("== after 加入全球測站");
    if let Some(m) = &view.message {
        println!("message: {} {:?}", m.key, m.args);
    }
    print_magnitudes(&view);
    let global_picks: Vec<_> = view
        .picks
        .iter()
        .filter(|p| !p.nslc.starts_with("TW."))
        .collect();
    println!("picks on global stations: {}", global_picks.len());
    for p in &global_picks {
        println!("  {} {} {} {}", p.nslc, p.phase, utc(p.time), p.method);
    }
    if let Some(w) = &view.wphase {
        println!(
            "W phase: Mww {:?} from {} stations",
            w.solution.mw, w.solution.n_sta
        );
    }
    let result = DeskResult {
        origin: view
            .origin
            .as_ref()
            .and_then(|o| Some((o.time?, o.lat?, o.lon?, o.depth_km?))),
        picks: view
            .picks
            .iter()
            .map(|p| (p.nslc.clone(), p.phase.clone(), p.time))
            .collect(),
    };
    std::fs::write(
        out.join("desk_view.json"),
        serde_json::to_vec_pretty(&result).unwrap(),
    )
    .unwrap();
    std::fs::write(
        out.join("desk_full_view.json"),
        serde_json::to_vec_pretty(&view).unwrap(),
    )
    .unwrap();
    // Every pick 0.3 s earlier and Locate again: the origin moves 0.3 s
    // earlier, and with it each P the W phase reads from (P − 300 s), while
    // the global stations' records stay as 加入全球測站 fetched them.
    for p in &view.picks {
        engine
            .send(EngineCommand::MovePick {
                id: p.id.clone(),
                time: p.time - 0.3,
            })
            .unwrap();
    }
    engine
        .send(EngineCommand::Locate {
            model: "taiwan_h14_1d".into(),
            station_terms: false,
        })
        .unwrap();
    let mut saw = false;
    let moved = wait_view(&rx, Duration::from_secs(1800), |v| {
        saw |= v.pending.as_deref() == Some("locating");
        saw && v.pending.is_none() && v.measuring.is_none()
    })
    .expect("relocated");
    let moved = idle_view(&rx, moved);
    println!("== every pick 0.3 s earlier, located again");
    print_magnitudes(&moved);
    engine.shutdown();
}

// ------------------------------------------------------------ readings

/// The origin and picks the desk left (`desk_view.json`), else the
/// reported origin without picks.
fn desk_event() -> (Hypocenter, Vec<Pick>) {
    let path = out_dir().join("desk_view.json");
    let Some(r) = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<DeskResult>(&b).ok())
    else {
        println!("no desk_view.json: the reported origin, no picks");
        return (REPORTED, Vec::new());
    };
    let hypo = r
        .origin
        .map_or(REPORTED, |(time, lat, lon, depth_km)| Hypocenter {
            time,
            lat,
            lon,
            depth_km,
        });
    let picks = r
        .picks
        .iter()
        .filter_map(|(nslc, phase, time)| {
            let phase = match phase.as_str() {
                "P" => Phase::P,
                "S" => Phase::S,
                _ => return None,
            };
            Some(Pick::manual(Nslc::parse(nslc)?, phase, *time))
        })
        .collect();
    (hypo, picks)
}

/// The Taiwan records and their stations (GDMS coordinates).
fn taiwan() -> (Vec<Station>, Vec<Trace>) {
    let Some(path) = mseed_path() else {
        return (Vec::new(), Vec::new());
    };
    let traces = qn_mseed::read_traces(&std::fs::read(path).expect("mseed")).expect("miniSEED");
    let list = gdms();
    let ids: BTreeSet<StationId> = traces.iter().map(|t| t.nslc.station_id()).collect();
    let stations = ids
        .iter()
        .filter_map(|id| {
            let mut s = list.get(&id.sta)?.clone();
            s.id = id.clone();
            Some(s)
        })
        .collect();
    (stations, traces)
}

/// The global stations 加入全球測站 adds at `hypo` (the scope holding
/// `in_scope`): the chosen candidates, their responses, and their records
/// over the spans the desk asks for ([`fetch_span`] with the W phase, P the
/// pick else the model's), each request `(nslc, from, to)`. Prints what
/// each asks for beyond the span asked before the fetch margin (the
/// teleseismic span joined to the W phase's).
#[allow(clippy::type_complexity)]
fn global(
    hypo: &Hypocenter,
    picks: &[Pick],
    in_scope: &BTreeSet<StationId>,
    tt: &dyn TravelTimeModel,
) -> (
    Vec<global_stations::Candidate>,
    Vec<Station>,
    Vec<Trace>,
    Vec<(Nslc, Epoch, Epoch)>,
) {
    let client = FdsnClient::new(EARTHSCOPE_FDSN);
    let listed: Vec<Station> = serde_json::from_slice(&cached("global.stations.json", || {
        let s = client
            .stations(&global_stations::station_query(hypo))
            .expect("station service");
        serde_json::to_vec(&s).expect("json")
    }))
    .expect("station list");
    let candidates = global_stations::candidates(&listed, hypo);
    let chosen = global_stations::select(&candidates, in_scope);
    let s = src(hypo);
    let cfg = MagnitudeConfig::default();
    let mut asked = Vec::new();
    let mut before = Vec::new();
    for c in &chosen {
        let st = &c.station;
        let id = c.nslc.station_id();
        let tp = picks
            .iter()
            .filter(|p| p.phase == Phase::P && p.nslc.station_id() == id)
            .map(|p| p.time)
            .reduce(f64::min)
            .or_else(|| {
                tt.travel_time(Phase::P, &s, &rcv(st))
                    .map(|t| hypo.time + t.time)
            });
        let deg = geo::distance_deg(hypo.lat, hypo.lon, st.lat, st.lon);
        let km = geo::distance_km(hypo.lat, hypo.lon, st.lat, st.lon);
        let w = w_delta(hypo, st);
        let old = old_span(hypo, deg, km, tp, w);
        if let Some((a, b)) = fetch_span(hypo, deg, km, tp, &cfg, w) {
            asked.push((c.nslc.clone(), a, b));
            before.push((c.nslc.clone(), deg, old));
        }
    }
    let requests: Vec<DataRequest> = asked
        .iter()
        .map(|(n, a, b)| DataRequest::from_nslc(n, *a, *b))
        .collect();
    let raw = cached("global.mseed", || {
        client.dataselect_raw(&requests).expect("dataselect")
    });
    let traces = qn_mseed::read_traces(&raw).expect("miniSEED");
    println!(
        "global.mseed: {} bytes, {} samples",
        raw.len(),
        traces.iter().map(|t| t.data.len()).sum::<usize>()
    );
    println!("extra record asked per station against the span before the margin:");
    let mut extra_s = Vec::new();
    let mut extra_n = Vec::new();
    for ((nslc, a, b), (_, deg, old)) in asked.iter().zip(&before) {
        let rate = traces
            .iter()
            .find(|t| &t.nslc == nslc)
            .map_or(f64::NAN, |t| t.rate);
        let Some((o0, o1)) = *old else { continue };
        let s = (o0 - a) + (b - o1);
        extra_s.push(s);
        extra_n.push(s * rate);
        println!(
            "  {:<16} Δ {deg:6.2}°  {rate:5.1} Hz  before {:7.1} s  after {:7.1} s  +{s:7.1} s  +{:8.0} samples",
            nslc.to_string(),
            o1 - o0,
            b - a,
            s * rate
        );
    }
    let med = |v: &mut Vec<f64>| {
        v.retain(|x| x.is_finite());
        v.sort_by(f64::total_cmp);
        v.get(v.len() / 2).copied().unwrap_or(f64::NAN)
    };
    let total: f64 = extra_n.iter().filter(|x| x.is_finite()).sum();
    println!(
        "  median +{:.0} s, +{:.0} samples per station; {:.0} samples in all",
        med(&mut extra_s),
        med(&mut extra_n),
        total
    );
    let stations = responses(&client, &chosen, hypo.time, "global.responses.json");
    (chosen, stations, traces, asked)
}

/// The station's W-phase distance when the W phase measures it: a desk's
/// rule (the default W distance range, the geocentric distance).
fn w_delta(h: &Hypocenter, st: &Station) -> Option<f64> {
    let cfg = qn_magnitude::wphase::WphaseConfig::default();
    let (_, delta, _, _) = cfg.greens_key(h, st.lat, st.lon);
    (delta >= cfg.distance_deg.0 && delta <= cfg.distance_deg.1).then_some(delta)
}

/// The span a desk asked for before the fetch margin: the teleseismic span
/// joined to the W phase's.
fn old_span(
    h: &Hypocenter,
    deg: f64,
    km: f64,
    tp: Option<Epoch>,
    w: Option<f64>,
) -> Option<(Epoch, Epoch)> {
    let span = required_span(h, deg, km, tp, &MagnitudeConfig::default());
    match (tp, w) {
        (Some(tp), Some(w)) => {
            let w = qn_magnitude::wphase::required_span(tp, w);
            Some(span.map_or(w, |(a, b)| (a.min(w.0), b.max(w.1))))
        }
        _ => span,
    }
}

/// The chosen stations with their responses at `at`, cached as `name`.
fn responses(
    client: &FdsnClient,
    chosen: &[global_stations::Candidate],
    at: Epoch,
    name: &str,
) -> Vec<Station> {
    let ids: BTreeSet<StationId> = chosen.iter().map(|c| c.nslc.station_id()).collect();
    let join = |codes: BTreeSet<&str>| codes.into_iter().collect::<Vec<_>>().join(",");
    let stations: Vec<Station> = serde_json::from_slice(&cached(name, || {
        let s = client
            .responses(&StationQuery {
                network: Some(join(ids.iter().map(|id| id.net.as_str()).collect())),
                station: Some(join(ids.iter().map(|id| id.sta.as_str()).collect())),
                channel: Some(global_stations::CHANNELS.join(",")),
                start: Some(at),
                end: Some(at),
                ..Default::default()
            })
            .expect("responses");
        serde_json::to_vec(&s).expect("json")
    }))
    .expect("responses");
    stations
        .into_iter()
        .filter(|s| ids.contains(&s.id))
        .collect()
}

fn models() -> (
    qn_pipeline::models::ResolvedModel,
    qn_pipeline::models::ResolvedModel,
) {
    let registry = ModelRegistry::new(velocity_dir());
    let choice = ModelChoice::new(BundledModel::with_role(Role::Default));
    let regional = registry.resolve(&choice).expect("default model");
    let global = registry
        .resolve_global(&choice, BundledModel::with_role(Role::DeskGlobal))
        .expect("AK135");
    (regional, global)
}

/// The signal window of `scale` at `st` (as `teleseismic::windows`): P the
/// pick else the model's, S and PP the model's.
fn signal_window(
    scale: TeleScale,
    hypo: &Hypocenter,
    tp: Option<Epoch>,
    ts: Option<Epoch>,
    tpp: Option<Epoch>,
    km: f64,
) -> Option<(Epoch, Epoch)> {
    match scale {
        TeleScale::Ms20 | TeleScale::MsBb => {
            let fast = hypo.time + km / 4.5;
            let from = ts.map_or(fast, |s| fast.max(s));
            let to = hypo.time + km / 2.5 + 60.0;
            Some((from, to.max(from)))
        }
        TeleScale::Mwp => {
            let p = tp?;
            let mut to = p + 120.0;
            if let Some(pp) = tpp {
                to = to.min((pp - 5.0).max(p + 30.0));
            }
            if let Some(s) = ts {
                to = to.min(s - 5.0);
            }
            Some((p - 1.0, to.max(p - 1.0)))
        }
        TeleScale::Mwpd => {
            let p = tp?;
            let s = ts.unwrap_or(hypo.time + 1.9 * (p - hypo.time).max(0.0));
            Some((p - 1.0, s.min(p + 1200.0).max(p - 1.0)))
        }
        TeleScale::Mb | TeleScale::MbBb => {
            let p = tp?;
            let len = if scale == TeleScale::Mb { 60.0 } else { 120.0 };
            let to = ts.map_or(p + len, |s| (p + len).min(s - 5.0));
            Some((p - 1.0, to.max(p - 1.0)))
        }
    }
}

fn scale_name(s: TeleScale) -> String {
    s.mag_type().to_string()
}

fn result_of(report: &qn_magnitude::MagnitudeReport, s: TeleScale) -> Option<&TeleResult> {
    match s {
        TeleScale::Mb => report.mb.as_ref(),
        TeleScale::MbBb => report.mb_bb.as_ref(),
        TeleScale::Ms20 => report.ms_20.as_ref(),
        TeleScale::MsBb => report.ms_bb.as_ref(),
        TeleScale::Mwp => report.mwp.as_ref(),
        TeleScale::Mwpd => report.mwpd.as_ref(),
    }
}

/// Only the teleseismic scales, `min_snr` (when given) for every one.
fn tele_cfg(min_snr: Option<f64>) -> MagnitudeConfig {
    let tele = |s: TeleScale| {
        let mut c = TeleConfig::standard(s);
        if let Some(m) = min_snr {
            c.min_snr = m;
        }
        Some(c)
    };
    MagnitudeConfig {
        ml: None,
        mpd: None,
        mw: None,
        md: None,
        mj: None,
        mb: tele(TeleScale::Mb),
        mb_bb: tele(TeleScale::MbBb),
        ms_20: tele(TeleScale::Ms20),
        ms_bb: tele(TeleScale::MsBb),
        mwp: tele(TeleScale::Mwp),
        mwpd: tele(TeleScale::Mwpd),
        ..MagnitudeConfig::default()
    }
}

/// Every teleseismic scale station by station for the desk's event and
/// the global stations it added.
#[test]
#[ignore = "diagnosis: needs QN_MD2_MSEED and the network (EarthScope FDSN)"]
fn md2_readings() {
    if mseed_path().is_none() {
        return;
    }
    let (hypo, picks) = desk_event();
    println!(
        "origin {} {:.4} N {:.4} E {:.1} km, {} picks",
        utc(hypo.time),
        hypo.lat,
        hypo.lon,
        hypo.depth_km,
        picks.len()
    );
    let (tw_stations, tw_traces) = taiwan();
    let (regional, global_model) = models();
    let tt = MagnitudeTravelTimes::new(Some(&regional), Some(&global_model), false);
    let in_scope: BTreeSet<StationId> = tw_stations.iter().map(|s| s.id.clone()).collect();
    let (chosen, g_stations, g_traces, asked) = global(&hypo, &picks, &in_scope, &tt);
    println!(
        "{} global stations chosen, {} spans asked, {} traces, {} stations with responses",
        chosen.len(),
        asked.len(),
        g_traces.len(),
        g_stations.len()
    );
    // The W phase's record: from 300 s before the model's P.
    let s = src(&hypo);
    println!("record start against the W phase's need (P − 300 s):");
    for (nslc, a, b) in &asked {
        let st = chosen
            .iter()
            .find(|c| &c.nslc == nslc)
            .map(|c| &c.station)
            .expect("chosen");
        let deg = geo::distance_deg(hypo.lat, hypo.lon, st.lat, st.lon);
        let tp = tt
            .travel_time(Phase::P, &s, &rcv(st))
            .map(|t| hypo.time + t.time);
        let first = g_traces
            .iter()
            .filter(|t| &t.nslc == nslc)
            .map(|t| t.start)
            .reduce(f64::min);
        println!(
            "  {:<16} Δ {:6.2}°  asked {} .. {}  record from {}  W needs from {}  {}",
            nslc.to_string(),
            deg,
            utc(*a),
            utc(*b),
            first.map(utc).unwrap_or_else(|| "—".into()),
            tp.map(|t| utc(t - 300.0)).unwrap_or_default(),
            match (first, tp) {
                (Some(f), Some(t)) if f > t - 300.0 + 0.05 => "LATE",
                (Some(_), Some(_)) => "ok",
                _ => "",
            }
        );
    }
    let stations: Vec<Station> = tw_stations.iter().chain(&g_stations).cloned().collect();
    let traces: Vec<Trace> = tw_traces.iter().chain(&g_traces).cloned().collect();
    let event = Event {
        origin: Some(Origin {
            hypo,
            velocity_model: "taiwan_h14_1d".into(),
            ..Default::default()
        }),
        picks: picks.clone(),
        ..Default::default()
    };
    let report = magnitude_report(
        &event,
        &stations,
        &traces,
        Some(&tt),
        &[],
        &MagnitudeConfig::default(),
    );
    let by_id: BTreeMap<StationId, &Station> = stations.iter().map(|s| (s.id.clone(), s)).collect();
    for scale in TeleScale::ALL {
        let Some(r) = result_of(&report, scale) else {
            continue;
        };
        println!(
            "{}: {:.2} ±{:.2} from {} (min {}), {} readings",
            scale_name(scale),
            r.value,
            r.sd,
            r.n,
            r.config.min_stations,
            r.stations.len()
        );
        for x in &r.stations {
            let st = by_id[&x.station];
            let tp = picks
                .iter()
                .filter(|p| p.phase == Phase::P && p.nslc.station_id() == x.station)
                .map(|p| p.time)
                .reduce(f64::min)
                .or_else(|| {
                    tt.travel_time(Phase::P, &s, &rcv(st))
                        .map(|t| hypo.time + t.time)
                });
            let ts = tt
                .travel_time(Phase::S, &s, &rcv(st))
                .map(|t| hypo.time + t.time);
            let tpp = (scale == TeleScale::Mwp)
                .then(|| pp_time(&global_model, &s, &rcv(st)).map(|t| hypo.time + t))
                .flatten();
            let win = signal_window(scale, &hypo, tp, ts, tpp, x.delta_km);
            let noise = x.amplitude / x.snr;
            println!(
                "  {:<9} {:<4} Δ {:6.2}°  signal {:12.4e}  noise {:12.4e}  SNR {:7.2}  value {:.2}  window {:6.1} s (noise {:.1} s)  P {}{}",
                x.station.to_string(),
                x.channel,
                x.delta_deg,
                x.amplitude,
                noise,
                x.snr,
                x.value,
                win.map_or(f64::NAN, |(a, b)| b - a),
                // The noise window: 55 s, or as long as the signal's.
                win.map_or(55.0, |(a, b)| (b - a).max(55.0)),
                tp.map(utc).unwrap_or_default(),
                if x.used { "" } else { " (not used)" }
            );
        }
        let mut reasons: BTreeMap<&str, usize> = BTreeMap::new();
        for k in &r.skipped {
            *reasons.entry(k.reason.code()).or_default() += 1;
        }
        println!("  skipped: {reasons:?}");
        for k in r
            .skipped
            .iter()
            .filter(|k| matches!(k.reason, SkipReason::LowSnr(_)))
        {
            println!("    {} {}", k.station, k.reason.describe());
        }
    }
}

// ------------------------------------------------------------ noise

/// Where a scale's station readings at the false origins fall.
#[derive(Default)]
struct Tally {
    /// Station measurements that got as far as the SNR (or passed).
    measured: usize,
    /// Passed with the standard settings.
    passed: usize,
    /// SNRs with every threshold at the floor (the SNR distribution).
    snr: Vec<f64>,
    /// False origins with a network value.
    networks: usize,
}

fn percentile(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let i = ((p / 100.0) * (s.len() - 1) as f64).round() as usize;
    s[i]
}

/// The same global channels over 00:00–06:30 UTC the day of the event,
/// every scale at false origins every 5 minutes from 00:30 to 05:10 at the
/// event's epicentre, those within reach of an M 4.5+ earthquake left out.
#[test]
#[ignore = "diagnosis: needs QN_MD2_MSEED and the network (EarthScope FDSN, USGS ComCat)"]
fn md2_noise_false_pass() {
    if mseed_path().is_none() {
        return;
    }
    let (hypo, _) = desk_event();
    let (tw_stations, _) = taiwan();
    let (regional, global_model) = models();
    let tt = MagnitudeTravelTimes::new(Some(&regional), Some(&global_model), false);
    let in_scope: BTreeSet<StationId> = tw_stations.iter().map(|s| s.id.clone()).collect();
    let (chosen, g_stations, _, _) = global(&hypo, &[], &in_scope, &tt);
    let day = 1_797_292_800.0; // 2026-12-15 00:00 UTC
    assert_eq!(utc(day), "2026-12-15 00:00:00.000");
    let (from, to) = (day, day + 6.5 * 3600.0);
    let client = FdsnClient::new(EARTHSCOPE_FDSN);
    let mut raw = Vec::new();
    for (k, group) in chosen.chunks(6).enumerate() {
        let requests: Vec<DataRequest> = group
            .iter()
            .map(|c| DataRequest::from_nslc(&c.nslc, from, to))
            .collect();
        raw.extend(cached(&format!("long.{k}.mseed"), || {
            client.dataselect_raw(&requests).expect("dataselect")
        }));
    }
    let traces = qn_mseed::read_traces(&raw).expect("miniSEED");
    println!(
        "{} traces of {} channels over {} .. {}",
        traces.len(),
        traces
            .iter()
            .map(|t| &t.nslc)
            .collect::<BTreeSet<_>>()
            .len(),
        utc(from),
        utc(to)
    );
    // The catalogue: M 4.5 and up from the evening before.
    let usgs = FdsnClient::new(USGS_FDSN);
    #[allow(clippy::type_complexity)]
    let quakes: Vec<(Epoch, f64, f64, f64, f64, String)> =
        serde_json::from_slice(&cached("usgs.events2.json", || {
            let e = usgs
                .events(&EventQuery {
                    start: Some(from - 6.0 * 3600.0),
                    end: Some(to),
                    min_magnitude: Some(4.5),
                    ..Default::default()
                })
                .expect("event service");
            let rows: Vec<(Epoch, f64, f64, f64, f64, String)> = e
                .iter()
                .map(|q| {
                    (
                        q.time,
                        q.magnitude.unwrap_or(f64::NAN),
                        q.lat,
                        q.lon,
                        if q.depth_km.is_finite() {
                            q.depth_km
                        } else {
                            10.0
                        },
                        format!("{} {}", q.mag_type, q.location_name),
                    )
                })
                .collect();
            serde_json::to_vec(&rows).expect("json")
        }))
        .expect("events");
    for (t, m, lat, lon, _, what) in &quakes {
        println!("  catalogue: {} M {m:.1} {lat:.1} {lon:.1} {what}", utc(*t));
    }
    // A station's trial at a false origin uses its record from 2200 s
    // before its P to 180 s after the 2.5 km/s arrival; it is left out when
    // a catalogued earthquake's waves reach the station then: from 60 s
    // before its P to 10 min (M 5.5 and up: 40 min) after its 2.5 km/s
    // arrival.
    let reached = |t0: Epoch, st: &Station| -> bool {
        let km0 = geo::distance_km(hypo.lat, hypo.lon, st.lat, st.lon);
        let tp0 = global_model
            .travel_time(Phase::P, &src(&hypo), &rcv(st))
            .map_or(0.0, |t| t.time);
        let (use0, use1) = (t0 + tp0 - 2200.0, t0 + km0 / 2.5 + 180.0);
        quakes.iter().any(|(q, m, lat, lon, depth, _)| {
            let e = Source {
                lat: *lat,
                lon: *lon,
                depth_km: *depth,
            };
            let km = geo::distance_km(*lat, *lon, st.lat, st.lon);
            let tp = global_model
                .travel_time(Phase::P, &e, &rcv(st))
                .map_or(km / 12.0, |t| t.time);
            let tail = if *m >= 5.5 { 2400.0 } else { 600.0 };
            let (a0, a1) = (q + tp - 60.0, q + km / 2.5 + tail);
            a0 < use1 && a1 > use0
        })
    };
    let mut origins = Vec::new();
    let mut t = day + 1800.0;
    while t <= day + 5.0 * 3600.0 + 600.0 {
        origins.push(t);
        t += 300.0;
    }
    let mut left_out = 0;
    let excluded: BTreeMap<u64, BTreeSet<StationId>> = origins
        .iter()
        .map(|&t0| {
            let ids: BTreeSet<StationId> = g_stations
                .iter()
                .filter(|st| reached(t0, st))
                .map(|st| st.id.clone())
                .collect();
            left_out += ids.len();
            (t0.to_bits(), ids)
        })
        .collect();
    println!(
        "{} false origins, {} station trials left out for a catalogued earthquake",
        origins.len(),
        left_out
    );
    let strict = tele_cfg(None);
    let floor = tele_cfg(Some(1e-6));
    let mut tallies: BTreeMap<String, Tally> = BTreeMap::new();
    let mut passes: Vec<String> = Vec::new();
    for &t0 in &origins {
        let event = Event {
            origin: Some(Origin {
                hypo: Hypocenter { time: t0, ..hypo },
                velocity_model: "taiwan_h14_1d".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let out = &excluded[&t0.to_bits()];
        let keep: Vec<Station> = g_stations
            .iter()
            .filter(|s| !out.contains(&s.id))
            .cloned()
            .collect();
        let a = magnitude_report(&event, &keep, &traces, Some(&tt), &[], &strict);
        let b = magnitude_report(&event, &keep, &traces, Some(&tt), &[], &floor);
        for scale in TeleScale::ALL {
            let tally = tallies.entry(scale_name(scale)).or_default();
            if let Some(r) = result_of(&a, scale) {
                let low = r
                    .skipped
                    .iter()
                    .filter(|k| {
                        matches!(
                            k.reason,
                            SkipReason::LowSnr(_) | SkipReason::PeriodOutOfRange(_)
                        )
                    })
                    .count();
                tally.measured += r.stations.len() + low;
                tally.passed += r.stations.len();
                if r.value.is_finite() {
                    tally.networks += 1;
                }
                for x in &r.stations {
                    passes.push(format!(
                        "{} {} {} Δ {:.1}° SNR {:.2} value {:.2}",
                        utc(t0),
                        scale_name(scale),
                        x.station,
                        x.delta_deg,
                        x.snr,
                        x.value
                    ));
                }
            }
            if let Some(r) = result_of(&b, scale) {
                tally.snr.extend(r.stations.iter().map(|x| x.snr));
                tally
                    .snr
                    .extend(r.skipped.iter().filter_map(|k| match k.reason {
                        SkipReason::LowSnr(x) => Some(x),
                        _ => None,
                    }));
            }
        }
    }
    println!(
        "| scale | station trials | passed | rate | SNR p50 | p90 | p99 | max | ≥ min SNR (floor run) | false origins with a value |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|");
    for scale in TeleScale::ALL {
        let name = scale_name(scale);
        let Some(t) = tallies.get(&name) else {
            continue;
        };
        let min_snr = TeleConfig::standard(scale).min_snr;
        let above = t.snr.iter().filter(|x| **x >= min_snr).count();
        println!(
            "| {name} | {} | {} | {:.1} % | {:.2} | {:.2} | {:.2} | {:.2} | {} of {} ({:.1} %) | {} of {} |",
            t.measured,
            t.passed,
            100.0 * t.passed as f64 / t.measured.max(1) as f64,
            percentile(&t.snr, 50.0),
            percentile(&t.snr, 90.0),
            percentile(&t.snr, 99.0),
            percentile(&t.snr, 100.0),
            above,
            t.snr.len(),
            100.0 * above as f64 / t.snr.len().max(1) as f64,
            t.networks,
            origins.len()
        );
    }
    println!("passes with the standard settings:");
    for p in &passes {
        println!("  {p}");
    }
}

// ------------------------------------------------------------ real Ms

/// The shallow (≤ 60 km) earthquakes of `mwp_parity.rs`: USGS id, origin.
const SHALLOW: [(&str, Hypocenter); 12] = [
    ("us10006g7d", hy(1472002592.870, 42.723, 13.1877, 4.44)),
    ("us70006d0m", hy(1574736852.872, 41.5138, 19.5256, 22.0)),
    ("us6000d3zh", hy(1609240794.762, 45.4244, 16.2573, 10.0)),
    ("us7000i90q", hy(1663483453.846, 23.138, 121.3439, 10.0)),
    ("us7000c7y0", hy(1604058687.348, 37.8973, 26.7838, 21.0)),
    ("us20005iis", hy(1460737506.220, 32.7906, 130.7543, 10.0)),
    ("us6000dher", hy(1613225269.797, 37.7265, 141.7751, 43.98)),
    ("us7000m9g4", hy(1712102292.173, 23.8356, 121.5976, 40.0)),
    ("us6000m0xl", hy(1704093009.476, 37.4874, 137.271, 10.0)),
    ("us1000h3p4", hy(1538128965.250, -0.2559, 119.8462, 20.0)),
    ("us20002926", hy(1429942285.950, 28.2305, 84.7314, 8.22)),
    ("ak0219neiszm", hy(1627539349.188, 55.3635, -157.8876, 35.0)),
];

const fn hy(time: f64, lat: f64, lon: f64, depth_km: f64) -> Hypocenter {
    Hypocenter {
        time,
        lat,
        lon,
        depth_km,
    }
}

/// Every teleseismic scale of each shallow parity earthquake from the
/// stations 加入全球測站 adds (the station lists and responses of
/// `QN_PARITY_CACHE`), their records from 2300 s before P to 200 s past the
/// 2.5 km/s arrival (kept in `QN_MD2_OUT`): once whole, once cut to the span
/// the desk asks for ([`fetch_span`] with the W phase), once to the span
/// without it (a streaming session's archive fetch).
#[test]
#[ignore = "diagnosis: needs QN_PARITY_CACHE and the network (EarthScope FDSN)"]
fn real_events_all_scales() {
    let Some(cache) = std::env::var_os("QN_PARITY_CACHE").map(PathBuf::from) else {
        return;
    };
    let (regional, global_model) = models();
    let tt = MagnitudeTravelTimes::new(Some(&regional), Some(&global_model), true);
    let client = FdsnClient::new(EARTHSCOPE_FDSN);
    let cfg = tele_cfg(None);
    println!(
        "| event | scale | whole: value | n | desk span: value | n | teleseismic span: value | n |"
    );
    println!("|---|---|---|---|---|---|---|---|");
    for (id, h) in &SHALLOW {
        let read = |name: &str| -> Vec<u8> {
            std::fs::read(cache.join(format!("{id}.{name}"))).expect("parity cache")
        };
        let listed: Vec<Station> = serde_json::from_slice(&read("stations.json")).expect("list");
        let stations: Vec<Station> =
            serde_json::from_slice(&read("responses.json")).expect("responses");
        let chosen =
            global_stations::select(&global_stations::candidates(&listed, h), &BTreeSet::new());
        let s = src(h);
        let mut long = Vec::new();
        let mut desk = Vec::new();
        let mut tele = Vec::new();
        for c in &chosen {
            let st = &c.station;
            let Some(tp) = global_model
                .travel_time(Phase::P, &s, &rcv(st))
                .map(|t| h.time + t.time)
            else {
                continue;
            };
            let deg = geo::distance_deg(h.lat, h.lon, st.lat, st.lon);
            let km = geo::distance_km(h.lat, h.lon, st.lat, st.lon);
            long.push(DataRequest::from_nslc(
                &c.nslc,
                tp - 2300.0,
                h.time + km / 2.5 + 200.0,
            ));
            let plan = MagnitudeConfig::default();
            if let Some(span) = fetch_span(h, deg, km, Some(tp), &plan, None) {
                tele.push((c.nslc.clone(), span));
            }
            if let Some(span) = fetch_span(h, deg, km, Some(tp), &plan, w_delta(h, st)) {
                desk.push((c.nslc.clone(), span));
            }
        }
        let raw = cached(&format!("{id}.long.mseed"), || {
            let mut all = Vec::new();
            for group in long.chunks(6) {
                all.extend(client.dataselect_raw(group).expect("dataselect"));
            }
            all
        });
        let whole = qn_mseed::read_traces(&raw).expect("miniSEED");
        let cut_to = |spans: &[(Nslc, (f64, f64))]| -> Vec<Trace> {
            whole
                .iter()
                .filter_map(|t| {
                    let (_, (a, b)) = spans.iter().find(|(n, _)| *n == t.nslc)?;
                    let c = qn_magnitude::cut(t, *a, *b);
                    (!c.data.is_empty()).then_some(c)
                })
                .collect()
        };
        let event = Event {
            origin: Some(Origin {
                hypo: *h,
                velocity_model: "AK135".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let a = magnitude_report(&event, &stations, &whole, Some(&tt), &[], &cfg);
        let b = magnitude_report(&event, &stations, &cut_to(&desk), Some(&tt), &[], &cfg);
        let c = magnitude_report(&event, &stations, &cut_to(&tele), Some(&tt), &[], &cfg);
        for scale in TeleScale::ALL {
            let (Some(x), Some(y), Some(z)) = (
                result_of(&a, scale),
                result_of(&b, scale),
                result_of(&c, scale),
            ) else {
                continue;
            };
            println!(
                "| {id} | {} | {:.2} | {} | {:.2} | {} | {:.2} | {} |",
                scale_name(scale),
                x.value,
                x.n,
                y.value,
                y.n,
                z.value,
                z.n
            );
            if std::env::var_os("QN_MD2_VERBOSE").is_some() {
                // Stations read whole but not on the desk's span: why.
                for r in x.stations.iter().filter(|r| r.used) {
                    if y.stations.iter().any(|q| q.used && q.station == r.station) {
                        continue;
                    }
                    let why = y
                        .stations
                        .iter()
                        .find(|q| q.station == r.station)
                        .map(|q| format!("read, unused, snr {:.2}", q.snr))
                        .or_else(|| {
                            y.skipped
                                .iter()
                                .find(|k| k.station == r.station)
                                .map(|k| format!("{:?}", k.reason))
                        })
                        .unwrap_or_else(|| "absent".into());
                    let span = desk
                        .iter()
                        .find(|(n, _)| n.station_id() == r.station)
                        .map(|(n, (a, b))| format!("{n} {:.0}..{:.0}", a - h.time, b - h.time));
                    let notes: Vec<&String> = y
                        .notes
                        .iter()
                        .filter(|t| t.contains(r.station.sta.as_str()))
                        .collect();
                    let held = whole
                        .iter()
                        .filter(|t| t.nslc.station_id() == r.station && t.nslc.cha.ends_with('Z'))
                        .map(|t| {
                            format!(
                                "{} {:.0}..{:.0}",
                                t.nslc,
                                t.start - h.time,
                                t.end_exclusive() - h.time
                            )
                        })
                        .collect::<Vec<_>>();
                    // Waveform QC (magnitude_report drops faulty traces) of
                    // the record whole, cut to the desk's span, and cut to
                    // the span asked before the margin.
                    let qc = |cut: Option<(f64, f64)>| -> Vec<String> {
                        whole
                            .iter()
                            .filter(|t| {
                                t.nslc.station_id() == r.station && t.nslc.cha.ends_with('Z')
                            })
                            .map(|t| {
                                let t = cut
                                    .map_or_else(|| t.clone(), |(a, b)| qn_magnitude::cut(t, a, b));
                                format!("{:?}", qn_pipeline::qc::check_trace_qc(&t))
                            })
                            .collect()
                    };
                    let st = stations.iter().find(|s| s.id == r.station);
                    let old = st.and_then(|st| {
                        let tp = global_model
                            .travel_time(Phase::P, &s, &rcv(st))
                            .map(|t| h.time + t.time)?;
                        old_span(h, r.delta_deg, r.delta_km, Some(tp), w_delta(h, st))
                    });
                    let new = desk
                        .iter()
                        .find(|(n, _)| n.station_id() == r.station)
                        .map(|(_, x)| *x);
                    println!(
                        "    {} {} Δ {:.1}° whole snr {:.2}; desk: {why}; notes {notes:?}; desk span {span:?}, whole {held:?}; QC whole {:?} new {:?} old {:?}",
                        r.station,
                        r.channel,
                        r.delta_deg,
                        r.snr,
                        qc(None),
                        qc(new),
                        qc(old)
                    );
                }
            }
        }
    }
}
