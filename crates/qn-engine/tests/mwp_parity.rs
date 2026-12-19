//! Mwp and Mwpd against GCMT: thirteen earthquakes of Mw 6.2–8.3 and the
//! 2026-12-18 M 7.1 east of Hokkaido, each measured from the stations "add
//! global stations" would add ([`qn_engine::global_stations`]: the station
//! query, at most 30 stations spread by azimuth) with their EarthScope FDSN
//! records and responses, at the USGS hypocentre located in AK135 (the
//! windows from AK135 alone, no picks), with the default settings. Each
//! event prints its Mwp and Mwpd, the stations used, their scatter, the
//! event's source duration T0 and GCMT's Mw.
//!
//! The reference: GCMT's scalar moment of each event (the Global CMT
//! catalogue search, <https://www.globalcmt.org/CMTsearch.html>, retrieved
//! 2026-12-19) as `Mw = (2/3)(log10 M0 − 16.1)` (dyn·cm); the hypocentres
//! from USGS ComCat (`fdsnws/event`, the same day).
//!
//! The checks: the median |Mwp − Mw| of the events from Mw 6.0 to 7.5
//! (GCMT, to 0.05) is at most 0.2 (above 7.5 Mwp is known to saturate,
//! Lomax & Michelini 2009: printed, not checked); the median |Mwpd − Mw| of
//! all the events is at most 0.2; and above Mw 7 Mwpd's median misfit is no
//! larger than Mwp's.
//!
//! The result on 2026-12-19 (EarthScope FDSN; `n` stations used, `sd` their
//! standard deviation, T0 the event's source duration):
//!
//! | event | depth km | GCMT Mw | Mwp | n | sd | Mwp − Mw | T0 s | Mwpd | n | sd | Mwpd − Mw |
//! |---|---|---|---|---|---|---|---|---|---|---|---|
//! | us10006g7d Accumoli | 4 | 6.20 | 6.31 | 17 | 0.38 | +0.12 | 10 | 6.26 | 8 | 0.11 | +0.06 |
//! | us70006d0m Albania | 22 | 6.43 | 6.52 | 20 | 0.36 | +0.09 | 34 | 6.63 | 14 | 0.12 | +0.19 |
//! | us6000d3zh Petrinja | 10 | 6.38 | 6.35 | 13 | 0.23 | −0.03 | 43 | 6.49 | 9 | 0.25 | +0.11 |
//! | us7000i90q Chishang | 10 | 6.99 | 6.96 | 19 | 0.19 | −0.03 | 34 | 7.02 | 16 | 0.12 | +0.02 |
//! | us7000c7y0 Samos | 21 | 6.99 | 6.97 | 21 | 0.18 | −0.02 | 34 | 7.05 | 17 | 0.11 | +0.06 |
//! | us20005iis Kumamoto | 10 | 7.04 | 6.99 | 23 | 0.21 | −0.04 | 19 | 7.01 | 18 | 0.16 | −0.02 |
//! | us6000dher Fukushima | 44 | 7.10 | 7.14 | 18 | 0.12 | +0.04 | 41 | 7.25 | 14 | 0.12 | +0.16 |
//! | us7000m9g4 Hualien | 40 | 7.37 | 7.29 | 25 | 0.15 | −0.08 | 42 | 7.40 | 22 | 0.17 | +0.03 |
//! | us6000m0xl Noto | 10 | 7.53 | 7.24 | 24 | 0.15 | −0.29 | 74 | 7.36 | 20 | 0.15 | −0.16 |
//! | us1000h3p4 Palu | 20 | 7.57 | 7.28 | 23 | 0.16 | −0.29 | 61 | 7.36 | 20 | 0.12 | −0.21 |
//! | us20002926 Gorkha | 8 | 7.88 | 7.45 | 25 | 0.15 | −0.43 | 67 | 7.59 | 22 | 0.12 | −0.29 |
//! | ak0219neiszm Chignik | 35 | 8.25 | 7.76 | 25 | 0.13 | −0.49 | 93 | 8.01 | 21 | 0.13 | −0.23 |
//! | us1000gcii Fiji | 600 | 8.20 | 7.94 | 25 | 0.18 | −0.27 | 31 | 8.22 | 18 | 0.17 | +0.02 |
//! | us7000u727 Hokkaido | 80 | 7.14 | 7.15 | 22 | 0.18 | +0.02 | 15 | 7.11 | 16 | 0.15 | −0.03 |
//!
//! Median |Mwp − Mw| from Mw 6.0 to 7.5: 0.04 (10 events); above, Mwp falls
//! 0.27–0.49 short, the saturation the check leaves out. Median |Mwpd − Mw|:
//! 0.08 (14 events). Above Mw 7 (9 events): Mwp 0.27, Mwpd 0.16. Mwpd still
//! falls 0.16–0.29 short for the long shallow ruptures from 7.5 up (its
//! long-rupture correction only starts at a T0 of 90 s), and reads high
//! for some events near 6.5 (Albania +0.19), where Early-est does not use
//! it (below 7.0).
//!
//! `#[ignore]`: it needs the network. Run with
//! `cargo test -p qn-engine --release --test mwp_parity -- --ignored --nocapture`;
//! with `QN_PARITY_CACHE=<dir>` the station lists, responses and records are
//! kept there and read back on later runs, and `QN_PARITY_VERBOSE=1` prints
//! every station.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use qn_core::traveltime::{Receiver as TtReceiver, Source as TtSource};
use qn_core::{Event, Hypocenter, Origin, Phase, Station, Trace};
use qn_engine::global_stations;
use qn_magnitude::{MagnitudeConfig, TeleResult, TeleScale, median};
use qn_net::{DataRequest, EARTHSCOPE_FDSN, FdsnClient, StationQuery};
use qn_pipeline::magnitude::{MagnitudeTravelTimes, magnitude_report};
use qn_pipeline::models::{ModelChoice, ModelRegistry};
use qn_velocity::{BundledModel, Role, TravelTimeModel};

/// One earthquake: USGS id and place, origin (epoch, lat, lon, depth km),
/// GCMT scalar moment (dyn·cm).
struct Quake {
    id: &'static str,
    place: &'static str,
    hypo: Hypocenter,
    gcmt_m0_dyn_cm: f64,
}

impl Quake {
    /// GCMT's Mw: `(2/3)(log10 M0 − 16.1)`.
    fn gcmt_mw(&self) -> f64 {
        (2.0 / 3.0) * (self.gcmt_m0_dyn_cm.log10() - 16.1)
    }
}

const fn ev(
    id: &'static str,
    place: &'static str,
    time: f64,
    lat: f64,
    lon: f64,
    depth_km: f64,
    gcmt_m0_dyn_cm: f64,
) -> Quake {
    Quake {
        id,
        place,
        hypo: Hypocenter {
            time,
            lat,
            lon,
            depth_km,
        },
        gcmt_m0_dyn_cm,
    }
}

/// The events: USGS ComCat id, place, origin, GCMT scalar moment.
const QUAKES: [Quake; 14] = [
    // 2016-08-24 01:36:32.870, GCMT 201608240136A, Mw 6.20.
    ev(
        "us10006g7d",
        "Accumoli, Italy",
        1472002592.870,
        42.723,
        13.1877,
        4.44,
        2.48e25,
    ),
    // 2019-11-26 02:54:12.872, GCMT 201911260254A, Mw 6.43.
    ev(
        "us70006d0m",
        "Mamurras, Albania",
        1574736852.872,
        41.5138,
        19.5256,
        22.0,
        5.65e25,
    ),
    // 2020-12-29 11:19:54.762, GCMT 202012291119A, Mw 6.38.
    ev(
        "us6000d3zh",
        "Petrinja, Croatia",
        1609240794.762,
        45.4244,
        16.2573,
        10.0,
        4.73e25,
    ),
    // 2022-09-18 06:44:13.846, GCMT 202209180644A, Mw 6.99.
    ev(
        "us7000i90q",
        "Chishang, Taiwan",
        1663483453.846,
        23.138,
        121.3439,
        10.0,
        3.91e26,
    ),
    // 2020-10-30 11:51:27.348, GCMT 202010301151A, Mw 6.99.
    ev(
        "us7000c7y0",
        "Samos, Greece",
        1604058687.348,
        37.8973,
        26.7838,
        21.0,
        3.86e26,
    ),
    // 2016-04-15 16:25:06.220, GCMT 201604151625A, Mw 7.04.
    ev(
        "us20005iis",
        "Kumamoto, Japan",
        1460737506.220,
        32.7906,
        130.7543,
        10.0,
        4.51e26,
    ),
    // 2021-02-13 14:07:49.797, GCMT 202102131407A, Mw 7.10.
    ev(
        "us6000dher",
        "off Fukushima, Japan",
        1613225269.797,
        37.7265,
        141.7751,
        43.98,
        5.6e26,
    ),
    // 2024-04-02 23:58:12.173, GCMT 202404022358B, Mw 7.37.
    ev(
        "us7000m9g4",
        "Hualien, Taiwan",
        1712102292.173,
        23.8356,
        121.5976,
        40.0,
        1.43e27,
    ),
    // 2024-01-01 07:10:09.476, GCMT 202401010710A, Mw 7.53.
    ev(
        "us6000m0xl",
        "Noto, Japan",
        1704093009.476,
        37.4874,
        137.271,
        10.0,
        2.45e27,
    ),
    // 2018-09-28 10:02:45.250, GCMT 201809281002A, Mw 7.57.
    ev(
        "us1000h3p4",
        "Palu, Indonesia",
        1538128965.250,
        -0.2559,
        119.8462,
        20.0,
        2.82e27,
    ),
    // 2015-04-25 06:11:25.950, GCMT 201504250611A, Mw 7.88.
    ev(
        "us20002926",
        "Gorkha, Nepal",
        1429942285.950,
        28.2305,
        84.7314,
        8.22,
        8.39e27,
    ),
    // 2021-07-29 06:15:49.188, GCMT 202107290615A, Mw 8.25.
    ev(
        "ak0219neiszm",
        "Chignik, Alaska",
        1627539349.188,
        55.3635,
        -157.8876,
        35.0,
        2.95e28,
    ),
    // 2018-08-19 00:19:40.670, GCMT 201808190019A, Mw 8.20.
    ev(
        "us1000gcii",
        "Fiji (deep)",
        1534637980.670,
        -18.1125,
        -178.153,
        600.0,
        2.52e28,
    ),
    // 2026-12-18 12:54:45.853, GCMT 202612181254A, Mw 7.14 (USGS Mww 7.1).
    ev(
        "us7000u727",
        "east of Hokkaido",
        1797598485.853,
        44.0264,
        147.6085,
        79.744,
        6.4e26,
    ),
];

/// The record fetched round each station's AK135 P, s: enough for Mwp's
/// noise, window and taper, and for longer windows.
const BEFORE_P_S: f64 = 300.0;
const AFTER_P_S: f64 = 900.0;

/// Mwp's checked range of GCMT Mw (to 0.05) and the pass mark (Mwpd's
/// over every event).
const CHECKED: (f64, f64) = (5.95, 7.55);
const MAX_MEDIAN_MISFIT: f64 = 0.2;
/// Above this GCMT Mw, Mwpd must do at least as well as Mwp.
const LARGE: f64 = 7.0;

fn cache_dir() -> Option<PathBuf> {
    std::env::var_os("QN_PARITY_CACHE").map(PathBuf::from)
}

/// `name` from the cache, else `fetch()` written to it.
fn cached(name: &str, fetch: impl FnOnce() -> Vec<u8>) -> Vec<u8> {
    let Some(dir) = cache_dir() else {
        return fetch();
    };
    let path = dir.join(name);
    if let Ok(bytes) = std::fs::read(&path) {
        return bytes;
    }
    let bytes = fetch();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(&path, &bytes);
    bytes
}

fn registry() -> ModelRegistry {
    ModelRegistry::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime"))
}

/// The stations 加入全球測站 adds for `q`, their responses, and their
/// records round AK135's P.
fn records(
    q: &Quake,
    client: &FdsnClient,
    global: &dyn TravelTimeModel,
) -> (Vec<Station>, Vec<Trace>) {
    let h = q.hypo;
    let listed: Vec<Station> =
        serde_json::from_slice(&cached(&format!("{}.stations.json", q.id), || {
            let s = client
                .stations(&global_stations::station_query(&h))
                .expect("station service");
            serde_json::to_vec(&s).expect("json")
        }))
        .expect("station list");
    let candidates = global_stations::candidates(&listed, &h);
    let chosen = global_stations::select(&candidates, &BTreeSet::new());
    let src = TtSource {
        lat: h.lat,
        lon: h.lon,
        depth_km: h.depth_km,
    };
    let requests: Vec<DataRequest> = chosen
        .iter()
        .filter_map(|c| {
            let s = &c.station;
            let rcv = TtReceiver {
                id: s.id.to_string(),
                lat: s.lat,
                lon: s.lon,
                elev_km: s.elev_km(),
            };
            let tp = h.time + global.travel_time(Phase::P, &src, &rcv)?.time;
            Some(DataRequest::from_nslc(
                &c.nslc,
                tp - BEFORE_P_S,
                tp + AFTER_P_S,
            ))
        })
        .collect();
    let raw = cached(&format!("{}.mseed", q.id), || {
        client.dataselect_raw(&requests).expect("dataselect")
    });
    let traces = qn_mseed::read_traces(&raw).expect("miniSEED");
    let ids: BTreeSet<_> = chosen.iter().map(|c| c.nslc.station_id()).collect();
    let join = |codes: BTreeSet<&str>| codes.into_iter().collect::<Vec<_>>().join(",");
    let stations: Vec<Station> =
        serde_json::from_slice(&cached(&format!("{}.responses.json", q.id), || {
            let s = client
                .responses(&StationQuery {
                    network: Some(join(ids.iter().map(|id| id.net.as_str()).collect())),
                    station: Some(join(ids.iter().map(|id| id.sta.as_str()).collect())),
                    channel: Some(global_stations::CHANNELS.join(",")),
                    start: Some(h.time),
                    end: Some(h.time),
                    ..Default::default()
                })
                .expect("responses");
            serde_json::to_vec(&s).expect("json")
        }))
        .expect("responses");
    let stations = stations
        .into_iter()
        .filter(|s| ids.contains(&s.id))
        .collect();
    (stations, traces)
}

fn print_stations(r: &TeleResult) {
    let mwpd = r.scale == TeleScale::Mwpd;
    for s in &r.stations {
        println!(
            "    {:<10} {:<4} Δ {:6.2}°  ∫u {:10.1} nm·s  {} {:6.1} s  SNR {:7.1}  {:.2}{}",
            s.station.to_string(),
            s.channel,
            s.delta_deg,
            s.amplitude,
            if mwpd { "T0" } else { "to peak" },
            s.period,
            s.snr,
            s.value,
            if s.used { "" } else { " (not used)" }
        );
    }
    let mut reasons: Vec<(String, usize)> = Vec::new();
    for skip in &r.skipped {
        let code = skip.reason.code().to_string();
        match reasons.iter_mut().find(|(c, _)| *c == code) {
            Some((_, n)) => *n += 1,
            None => reasons.push((code, 1)),
        }
    }
    if !reasons.is_empty() {
        println!("    skipped: {reasons:?}");
    }
    for note in &r.notes {
        println!("    note: {note}");
    }
}

/// The median absolute misfit of `(Mw, value)` pairs.
fn median_misfit(rows: &[(f64, f64)]) -> f64 {
    let d: Vec<f64> = rows.iter().map(|(mw, v)| (v - mw).abs()).collect();
    median(&d)
}

#[test]
#[ignore = "needs the network: EarthScope FDSN station, dataselect and response"]
fn mwp_and_mwpd_against_gcmt() {
    let client = FdsnClient::new(EARTHSCOPE_FDSN);
    let registry = registry();
    let choice = ModelChoice::new(BundledModel::with_role(Role::Default));
    let regional = registry.resolve(&choice).expect("the default model");
    let global = registry
        .resolve_global(&choice, BundledModel::with_role(Role::DeskGlobal))
        .expect("AK135");
    let tt = MagnitudeTravelTimes::new(Some(&regional), Some(&global), true);
    let cfg = MagnitudeConfig {
        ml: None,
        mpd: None,
        mw: None,
        md: None,
        mj: None,
        mb: None,
        mb_bb: None,
        ms_20: None,
        ms_bb: None,
        ..MagnitudeConfig::default()
    };
    let verbose = std::env::var_os("QN_PARITY_VERBOSE").is_some();
    let mut rows = Vec::new();
    for q in &QUAKES {
        let (stations, traces) = records(q, &client, &global);
        let event = Event {
            origin: Some(Origin {
                hypo: q.hypo,
                velocity_model: "AK135".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let report = magnitude_report(&event, &stations, &traces, Some(&tt), &[], &cfg);
        let p = report.mwp.expect("Mwp configured");
        let d = report.mwpd.expect("Mwpd configured");
        let mw = q.gcmt_mw();
        println!(
            "{:<12} {:<20} {:5.1} km  GCMT Mw {:.2}  Mwp {:.2} ±{:.2} ({})  Mwpd {:.2} ±{:.2} ({}, T0 {:.0} s)  of {} stations, {} traces",
            q.id,
            q.place,
            q.hypo.depth_km,
            mw,
            p.value,
            p.sd,
            p.n,
            d.value,
            d.sd,
            d.n,
            d.duration_s,
            stations.len(),
            traces.len()
        );
        if verbose {
            println!("  Mwp:");
            print_stations(&p);
            println!("  Mwpd:");
            print_stations(&d);
        }
        rows.push((q, mw, p, d));
    }
    println!();
    println!(
        "| event | depth km | GCMT Mw | Mwp | n | sd | Mwp − Mw | T0 s | Mwpd | n | sd | Mwpd − Mw |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|");
    for (q, mw, p, d) in &rows {
        println!(
            "| {} {} | {:.0} | {:.2} | {:.2} | {} | {:.2} | {:+.2} | {:.0} | {:.2} | {} | {:.2} | {:+.2} |",
            q.id,
            q.place,
            q.hypo.depth_km,
            mw,
            p.value,
            p.n,
            p.sd,
            p.value - mw,
            d.duration_s,
            d.value,
            d.n,
            d.sd,
            d.value - mw
        );
    }
    let pairs = |pick: &dyn Fn(f64) -> bool, mwpd: bool| -> Vec<(f64, f64)> {
        rows.iter()
            .filter(|(_, mw, _, _)| pick(*mw))
            .map(|(_, mw, p, d)| (*mw, if mwpd { d.value } else { p.value }))
            .collect()
    };
    let checked = |mw: f64| (CHECKED.0..CHECKED.1).contains(&mw);
    let large = |mw: f64| mw > LARGE;
    let mwp_checked = pairs(&checked, false);
    let mwpd_all = pairs(&|_| true, true);
    let (mwp_large, mwpd_large) = (pairs(&large, false), pairs(&large, true));
    let above: Vec<String> = pairs(&|mw| mw >= CHECKED.1, false)
        .iter()
        .map(|(mw, v)| format!("{:+.2}", v - mw))
        .collect();
    let m = median_misfit(&mwp_checked);
    let md = median_misfit(&mwpd_all);
    let (ml, mdl) = (median_misfit(&mwp_large), median_misfit(&mwpd_large));
    println!(
        "median |Mwp − Mw| over {} events of Mw 6.0–7.5: {m:.2}; above 7.5 (saturation), Mwp − Mw: {above:?}",
        mwp_checked.len()
    );
    println!(
        "median |Mwpd − Mw| over all {} events: {md:.2}",
        mwpd_all.len()
    );
    println!(
        "above Mw {LARGE} ({} events): median |Mwp − Mw| {ml:.2}, median |Mwpd − Mw| {mdl:.2}",
        mwp_large.len()
    );
    assert!(
        mwp_checked
            .iter()
            .chain(&mwpd_all)
            .all(|(_, v)| v.is_finite()),
        "an event without Mwp or Mwpd"
    );
    assert!(m <= MAX_MEDIAN_MISFIT, "Mwp: median misfit {m:.2}");
    assert!(md <= MAX_MEDIAN_MISFIT, "Mwpd: median misfit {md:.2}");
    assert!(
        mdl <= ml,
        "Mwpd above Mw {LARGE}: {mdl:.2} worse than Mwp's {ml:.2}"
    );
}
