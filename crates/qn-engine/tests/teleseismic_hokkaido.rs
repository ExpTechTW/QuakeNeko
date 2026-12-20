//! The IASPEI teleseismic magnitudes of the 2026-12-18 M 7.1 east of
//! Hokkaido (USGS us7000u727, Mww 7.1; JMA Mj 7.2) from GSN broadband
//! verticals (IU, II; BHZ) 20°–100° away, fetched from the EarthScope FDSN
//! services, measured the way the review desk does
//! (`compute_magnitudes_full` with the default configuration, the windows
//! from AK135 through [`MagnitudeTravelTimes`]) at the USGS hypocentre, no
//! picks. Each scale is printed beside the USGS and GFZ GEOFON values
//! (on 2026-12-19: ours mb 7.10, mB_BB 7.47 from about 30 stations; GEOFON
//! mb 7.07, mB 7.35; USGS mb 6.8, Mww 7.1; Ms not read, the focus being
//! 80 km deep).
//!
//!
//! A second check runs 加入全球測站's choice on the same event
//! ([`qn_engine::global_stations`]: the station query, at most 30 stations
//! spread by azimuth, each fetched over its teleseismic span as the desk
//! does) and prints the stations, their distance range and azimuth
//! coverage, and mb / mB_BB from them.
//!
//! A third runs the desk's picker (PhaseNet, default settings, vertical
//! alone with Z copied) on those stations round each one's AK135 P and
//! prints how many get a P near it (on 2026-12-19: 5 of the 25 with data
//! within ±5 s, none more within ±20 s; 7 with a P threshold of 0.3).
//!
//! A fourth checks the guided onset picker in the desk's place: the public
//! stations within 1000 km (all west of the event) locate it alone (or a
//! poorer first origin is given), the global stations' P are read round
//! that origin's AK135 P (shifted by their common shift) and the event is
//! located again; the stations still without a P are read once more round
//! the new origin's AK135 P and, when one reads a P, the event is located
//! once more. On 2026-12-20 (25 of the 30 stations chosen had data; depth
//! held at 33 km throughout): from the near stations' origin, 79 km from
//! USGS, 24 read a P and the event moved to 26.0 km from USGS, GAP 37°;
//! the second pass read IU.SLBS, 23.8 km, GAP 34°. From an origin 1.5°
//! east, 120 km off and 19 s early, 21 read a P, 35.2 km, GAP 82°; the
//! second pass read 3 of the 4 left at the east end of the azimuths
//! (IU.COR, IU.POHA, IU.JOHN; not IU.SLBS), 27.8 km, GAP 37°.
//!
//! A fifth runs the review desk itself ([`qn_engine::Engine`]): the history
//! fetch of the public stations within 1000 km, P picks, Locate,
//! 加入全球測站 and the magnitudes with Mww (its Green's functions from IRIS
//! Syngine), twice with one response store, the second desk finding the
//! global stations' responses stored (`hokkaido_m7_desk_mww`).
//!
//! `#[ignore]`: it needs the network. Run with
//! `cargo test -p qn-engine --test teleseismic_hokkaido -- --ignored --nocapture`.

use std::collections::BTreeSet;
use std::path::Path;

use qn_core::traveltime::{Receiver as TtReceiver, Source as TtSource};
use qn_core::{Event, Hypocenter, MagType, Origin, Phase, geo};
use qn_engine::global_stations;
use qn_magnitude::{MagnitudeConfig, TeleResult, required_span};
use qn_net::{Area, DataRequest, EARTHSCOPE_FDSN, FdsnClient, StationQuery};
use qn_pipeline::magnitude::{MagnitudeTravelTimes, compute_magnitudes_full, magnitude_report};
use qn_pipeline::models::{ModelChoice, ModelRegistry};
use qn_velocity::{BundledModel, Role, TravelTimeModel};

/// USGS us7000u727: 2026-12-18 12:54:45.853 UTC, 44.0264 N 147.6085 E,
/// 79.7 km.
const USGS: Hypocenter = Hypocenter {
    time: 1_797_598_485.853,
    lat: 44.0264,
    lon: 147.6085,
    depth_km: 79.7,
};

/// The USGS magnitudes of the event (its reviewed `phase-data` QuakeML,
/// <https://earthquake.usgs.gov/product/phase-data/us7000u727/us/1797599526040/quakeml.xml>,
/// retrieved 2026-12-19): type, value, uncertainty, stations. USGS lists no
/// Ms for it.
const USGS_MAGNITUDES: [(&str, f64, f64, usize); 2] =
    [("mb", 6.8, 0.022, 877), ("Mww", 7.1, 0.047, 44)];

/// GFZ GEOFON's magnitudes of the event (gfz2026yzhn, SeisComP's mb and mB,
/// <https://geofon.gfz.de/fdsnws/event/1/query?eventid=gfz2026yzhn&includeallmagnitudes=true&format=xml>,
/// retrieved 2026-12-19): type, value, uncertainty, stations.
const GEOFON_MAGNITUDES: [(&str, f64, f64, usize); 3] = [
    ("mb", 7.07, 0.22, 293),
    ("mB", 7.35, 0.14, 298),
    ("Mw", 7.06, f64::NAN, 27),
];

/// The record: from the noise window before the earliest P to the end of
/// the surface-wave window at 100° (Δkm/2.5 + 60 s) plus its 60 s taper.
const BEFORE_S: f64 = 300.0;
const AFTER_S: f64 = 4_700.0;
/// At most this many stations (the closest of each 10° bin first).
const MAX_STATIONS: usize = 40;

#[test]
#[ignore = "needs the network: EarthScope FDSN station and dataselect"]
fn hokkaido_m7_teleseismic_magnitudes() {
    let client = FdsnClient::new(EARTHSCOPE_FDSN);
    let query = StationQuery {
        network: Some("IU,II".into()),
        channel: Some("BHZ".into()),
        location: Some("00".into()),
        start: Some(USGS.time),
        end: Some(USGS.time + AFTER_S),
        area: Some(Area::Circle {
            lat: USGS.lat,
            lon: USGS.lon,
            min_radius: 20.0,
            max_radius: 100.0,
        }),
        ..Default::default()
    };
    let mut stations = client.responses(&query).expect("station service");
    stations.sort_by(|a, b| {
        let d = |s: &qn_core::Station| geo::distance_deg(USGS.lat, USGS.lon, s.lat, s.lon);
        d(a).total_cmp(&d(b))
    });
    // Spread over distance: round-robin over 10° bins.
    let mut bins: Vec<Vec<qn_core::Station>> = vec![Vec::new(); 9];
    for s in stations {
        let deg = geo::distance_deg(USGS.lat, USGS.lon, s.lat, s.lon);
        let bin = (((deg - 20.0) / 10.0).floor().max(0.0) as usize).min(8);
        bins[bin].push(s);
    }
    let mut chosen = Vec::new();
    while chosen.len() < MAX_STATIONS && bins.iter().any(|b| !b.is_empty()) {
        for bin in bins.iter_mut() {
            if !bin.is_empty() && chosen.len() < MAX_STATIONS {
                chosen.push(bin.remove(0));
            }
        }
    }
    let requests: Vec<DataRequest> = chosen
        .iter()
        .map(|s| {
            DataRequest::new(
                &s.id.net,
                &s.id.sta,
                "00",
                "BHZ",
                USGS.time - BEFORE_S,
                USGS.time + AFTER_S,
            )
        })
        .collect();
    let traces = client.dataselect(&requests).expect("dataselect");
    println!("{} stations, {} traces", chosen.len(), traces.len());

    let registry =
        ModelRegistry::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime"));
    let choice = ModelChoice::new(BundledModel::with_role(Role::Default));
    let regional = registry.resolve(&choice).expect("the default model");
    let global = registry
        .resolve_global(&choice, BundledModel::with_role(Role::DeskGlobal))
        .expect("AK135");
    let tt = MagnitudeTravelTimes::new(Some(&regional), Some(&global), false);
    let event = Event {
        origin: Some(Origin {
            hypo: USGS,
            ..Default::default()
        }),
        ..Default::default()
    };
    let cfg = MagnitudeConfig::default();
    let outcome = compute_magnitudes_full(&event, &chosen, &traces, Some(&tt), &[], &cfg, None);
    let report = magnitude_report(&event, &chosen, &traces, Some(&tt), &[], &cfg);

    for (name, result) in [
        ("mb", report.mb.as_ref()),
        ("mB_BB", report.mb_bb.as_ref()),
        ("Ms_20", report.ms_20.as_ref()),
        ("Ms_BB", report.ms_bb.as_ref()),
    ] {
        print_scale(name, result);
    }
    println!("network magnitudes:");
    for m in outcome
        .magnitudes
        .iter()
        .filter(|m| m.mag_type.is_teleseismic())
    {
        let flags = outcome
            .qualifiers
            .iter()
            .find(|q| q.mag_type == m.mag_type.to_string());
        println!(
            "  {:<6} {}{:.2} ±{:.2} ({} stations)",
            m.mag_type.to_string(),
            if flags.is_some_and(|q| q.lower_bound) {
                "≥"
            } else {
                ""
            },
            m.value,
            m.uncertainty,
            m.n_used()
        );
    }
    for d in outcome
        .diagnostics
        .iter()
        .filter(|d| d.mag_type.starts_with('m') || d.mag_type.starts_with("Ms"))
    {
        println!(
            "  {:<6} not read: {} {}",
            d.mag_type,
            d.reason,
            d.detail.as_deref().unwrap_or("")
        );
    }
    for (agency, mags) in [
        ("USGS", USGS_MAGNITUDES.as_slice()),
        ("GEOFON", GEOFON_MAGNITUDES.as_slice()),
    ] {
        println!("{agency}:");
        for (t, v, sd, n) in mags {
            println!("  {t:<6} {v:.2} ±{sd:.3} ({n} stations)");
        }
    }
    let preferred = outcome
        .magnitudes
        .iter()
        .find(|m| m.mag_type == MagType::MbBb || m.mag_type == MagType::Mb);
    assert!(preferred.is_some(), "no body-wave magnitude at all");
}

/// 加入全球測站 at the USGS hypocentre, located in AK135: the stations the
/// desk would add, and the body-wave magnitudes they give.
#[test]
#[ignore = "needs the network: EarthScope FDSN station and dataselect"]
fn hokkaido_m7_global_stations() {
    let client = FdsnClient::new(EARTHSCOPE_FDSN);
    let listed = client
        .stations(&global_stations::station_query(&USGS))
        .expect("station service");
    let candidates = global_stations::candidates(&listed, &USGS);
    let chosen = global_stations::select(&candidates, &BTreeSet::new());
    let coverage = global_stations::coverage(&chosen).expect("some stations");
    println!(
        "{} stations listed, {} candidates; {} chosen, {:.1}°–{:.1}°, azimuth coverage {}/{}",
        listed.len(),
        candidates.len(),
        chosen.len(),
        coverage.min_deg,
        coverage.max_deg,
        coverage.bins,
        global_stations::AZIMUTH_BINS
    );
    for c in &chosen {
        println!(
            "  {:<16} Δ {:6.2}°  az {:5.1}°  bin {:2}",
            c.nslc.to_string(),
            c.distance_deg,
            c.azimuth_deg,
            c.bin()
        );
    }
    assert!(!chosen.is_empty() && chosen.len() <= global_stations::MAX_STATIONS);
    assert!(
        chosen
            .iter()
            .all(|c| (2.0..=100.0).contains(&c.distance_deg))
    );

    let registry =
        ModelRegistry::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime"));
    let choice = ModelChoice::new(BundledModel::with_role(Role::Default));
    let regional = registry.resolve(&choice).expect("the default model");
    let global = registry
        .resolve_global(&choice, BundledModel::with_role(Role::DeskGlobal))
        .expect("AK135");
    let tt = MagnitudeTravelTimes::new(Some(&regional), Some(&global), true);
    let cfg = MagnitudeConfig::default();
    let src = TtSource {
        lat: USGS.lat,
        lon: USGS.lon,
        depth_km: USGS.depth_km,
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
            let tp = tt
                .travel_time(Phase::P, &src, &rcv)
                .map(|t| USGS.time + t.time);
            let km = geo::distance_km(USGS.lat, USGS.lon, s.lat, s.lon);
            let (t0, t1) = required_span(&USGS, c.distance_deg, km, tp, &cfg)?;
            Some(DataRequest::from_nslc(&c.nslc, t0, t1))
        })
        .collect();
    let traces = client.dataselect(&requests).expect("dataselect");
    let ids: BTreeSet<_> = chosen.iter().map(|c| c.nslc.station_id()).collect();
    let join = |codes: BTreeSet<&str>| codes.into_iter().collect::<Vec<_>>().join(",");
    let stations: Vec<qn_core::Station> = client
        .responses(&StationQuery {
            network: Some(join(ids.iter().map(|id| id.net.as_str()).collect())),
            station: Some(join(ids.iter().map(|id| id.sta.as_str()).collect())),
            channel: Some(global_stations::CHANNELS.join(",")),
            start: Some(USGS.time),
            end: Some(USGS.time),
            ..Default::default()
        })
        .expect("responses")
        .into_iter()
        .filter(|s| ids.contains(&s.id))
        .collect();
    let with_data: BTreeSet<_> = traces.iter().map(|t| t.nslc.station_id()).collect();
    println!(
        "{} spans asked, {} traces from {} stations, {} stations with responses",
        requests.len(),
        traces.len(),
        with_data.len(),
        stations.len()
    );

    let event = Event {
        origin: Some(Origin {
            hypo: USGS,
            velocity_model: "AK135".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let outcome = compute_magnitudes_full(&event, &stations, &traces, Some(&tt), &[], &cfg, None);
    let report = magnitude_report(&event, &stations, &traces, Some(&tt), &[], &cfg);
    print_scale("mb", report.mb.as_ref());
    print_scale("mB_BB", report.mb_bb.as_ref());
    for m in outcome
        .magnitudes
        .iter()
        .filter(|m| matches!(m.mag_type, MagType::Mb | MagType::MbBb))
    {
        println!(
            "  network {:<6} {:.2} ±{:.2} ({} stations)",
            m.mag_type.to_string(),
            m.value,
            m.uncertainty,
            m.n_used()
        );
    }
    assert!(
        outcome
            .magnitudes
            .iter()
            .any(|m| m.mag_type == MagType::Mb || m.mag_type == MagType::MbBb),
        "no body-wave magnitude from the global stations"
    );
}

fn print_scale(name: &str, result: Option<&TeleResult>) {
    let Some(r) = result else {
        println!("{name}: not configured");
        return;
    };
    println!("{name}: {:.2} ±{:.2}, {} stations", r.value, r.sd, r.n);
    for s in &r.stations {
        println!(
            "  {:<10} {:<4} Δ {:6.2}°  A {:10.1}  T {:5.2} s  SNR {:6.1}  {:.2}{}",
            s.station.to_string(),
            s.channel,
            s.delta_deg,
            s.amplitude,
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
        println!("  skipped: {reasons:?}");
    }
}

/// Half the record read round each global station's AK135 P, s.
const P_HALF_WINDOW_S: f64 = 60.0;

/// PhaseNet on 加入全球測站's stations as the desk picks (the bundled
/// model, its default settings, one instrument per station, a vertical
/// alone with Z copied into the horizontals), over 60 s either side of
/// each station's AK135 P for the USGS hypocentre: per station the
/// strongest P probability and P pick within ±5 s and ±20 s of it.
#[test]
#[ignore = "needs the network: EarthScope FDSN station and dataselect"]
fn hokkaido_m7_global_p_picks() {
    use qn_picker::{PhaseNet, PhaseNetConfig};
    use qn_pipeline::autopick::{AutoPickConfig, auto_pick};
    use qn_pipeline::grouping::{GroupConfig, group_traces};

    let client = FdsnClient::new(EARTHSCOPE_FDSN);
    let listed = client
        .stations(&global_stations::station_query(&USGS))
        .expect("station service");
    let candidates = global_stations::candidates(&listed, &USGS);
    let chosen = global_stations::select(&candidates, &BTreeSet::new());
    let registry =
        ModelRegistry::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime"));
    let choice = ModelChoice::new(BundledModel::with_role(Role::Default));
    let global = registry
        .resolve_global(&choice, BundledModel::with_role(Role::DeskGlobal))
        .expect("AK135");
    let src = TtSource {
        lat: USGS.lat,
        lon: USGS.lon,
        depth_km: USGS.depth_km,
    };
    let mut theory = std::collections::BTreeMap::new();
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
            let tp = USGS.time + global.travel_time(Phase::P, &src, &rcv)?.time;
            theory.insert(c.nslc.station_id(), (tp, c.distance_deg, c.nslc.clone()));
            Some(DataRequest::from_nslc(
                &c.nslc,
                tp - P_HALF_WINDOW_S,
                tp + P_HALF_WINDOW_S,
            ))
        })
        .collect();
    let traces = client.dataselect(&requests).expect("dataselect");
    let picker = PhaseNet::from_onnx_bytes(
        &std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/models/phasenet_ethz_100hz.onnx"),
        )
        .expect("model"),
        PhaseNetConfig::default(),
    )
    .expect("PhaseNet");
    let instruments = group_traces(&traces, None, &GroupConfig::default()).expect("grouping");
    let picked = auto_pick(
        &picker,
        &instruments,
        &AutoPickConfig {
            keep_curves: true,
            ..AutoPickConfig::default()
        },
    );
    println!(
        "{} chosen, {} with an AK135 P, {} instruments with data",
        chosen.len(),
        theory.len(),
        instruments.len()
    );
    let (mut pick5, mut pick20, mut prob5, mut prob20) = (0, 0, 0, 0);
    let mut residuals = Vec::new();
    let mut peaks = Vec::new();
    for (id, (tp, deg, nslc)) in &theory {
        let Some(station) = picked.stations.iter().find(|s| &s.station == id) else {
            println!("  {nslc:<16} Δ {deg:6.2}°  no data");
            continue;
        };
        let peak = |half: f64| {
            station.curves.as_ref().and_then(|c| {
                (0..c.curves.len())
                    .filter(|&i| (c.curves.time_at(i) - tp).abs() <= half)
                    .filter(|&i| c.curves.p[i].is_finite())
                    .max_by(|&a, &b| c.curves.p[a].total_cmp(&c.curves.p[b]))
                    .map(|i| (c.curves.p[i], c.curves.time_at(i) - tp))
            })
        };
        let best_pick = |half: f64| {
            station
                .picks
                .iter()
                .filter(|p| p.phase == Phase::P && (p.time - tp).abs() <= half)
                .max_by(|a, b| {
                    a.probability
                        .unwrap_or(0.0)
                        .total_cmp(&b.probability.unwrap_or(0.0))
                })
        };
        let (p5, p20) = (peak(5.0), peak(20.0));
        if p5.is_some_and(|(p, _)| p >= 0.5) {
            prob5 += 1;
        }
        if p20.is_some_and(|(p, _)| p >= 0.5) {
            prob20 += 1;
        }
        if let Some((p, _)) = p20 {
            peaks.push(p);
        }
        if best_pick(5.0).is_some() {
            pick5 += 1;
        }
        let pick = best_pick(20.0);
        if let Some(p) = pick {
            pick20 += 1;
            residuals.push(p.time - tp);
        }
        let all_p: Vec<String> = station
            .picks
            .iter()
            .filter(|p| p.phase == Phase::P)
            .map(|p| {
                format!(
                    "{:+.1}s p{:.2} snr{:.1} w{}",
                    p.time - tp,
                    p.probability.unwrap_or(f32::NAN),
                    p.snr.unwrap_or(f32::NAN),
                    p.weight
                )
            })
            .collect();
        println!(
            "  {:<16} Δ {deg:6.2}°  peak±5 {}  peak±20 {}  P picks [{}]{}",
            nslc.to_string(),
            p5.map_or("-".into(), |(p, dt)| format!("{p:.2}@{dt:+.1}s")),
            p20.map_or("-".into(), |(p, dt)| format!("{p:.2}@{dt:+.1}s")),
            all_p.join(", "),
            station
                .error
                .as_deref()
                .map_or(String::new(), |e| format!("  error: {e}"))
        );
    }
    peaks.sort_by(f32::total_cmp);
    residuals.sort_by(f64::total_cmp);
    let q = |v: &[f32], f: f64| {
        v.get(((v.len() as f64 - 1.0) * f).round() as usize)
            .copied()
    };
    println!(
        "P picks within ±5 s: {pick5}, within ±20 s: {pick20} of {}; curve peak ≥ 0.5 within ±5 s: {prob5}, ±20 s: {prob20}",
        theory.len()
    );
    println!(
        "peak P probability within ±20 s: min {:?} q25 {:?} median {:?} q75 {:?} max {:?}",
        q(&peaks, 0.0),
        q(&peaks, 0.25),
        q(&peaks, 0.5),
        q(&peaks, 0.75),
        q(&peaks, 1.0)
    );
    println!("pick − AK135 P residuals within ±20 s: {residuals:.1?}");

    // The same records under other settings, for comparison only: no
    // high-pass (how SeisBench runs the model), and a lower P threshold.
    let bytes = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/models/phasenet_ethz_100hz.onnx"),
    )
    .expect("model");
    for (label, config) in [
        (
            "no high-pass",
            PhaseNetConfig {
                high_pass_hz: 0.0,
                ..PhaseNetConfig::default()
            },
        ),
        (
            "P threshold 0.3",
            PhaseNetConfig {
                p_threshold: 0.3,
                ..PhaseNetConfig::default()
            },
        ),
        (
            "no high-pass, P threshold 0.3",
            PhaseNetConfig {
                high_pass_hz: 0.0,
                p_threshold: 0.3,
                ..PhaseNetConfig::default()
            },
        ),
    ] {
        let picker = PhaseNet::from_onnx_bytes(&bytes, config).expect("PhaseNet");
        let picked = auto_pick(&picker, &instruments, &AutoPickConfig::default());
        let mut within = (0, 0);
        let mut res = Vec::new();
        for (id, (tp, _, _)) in &theory {
            let Some(station) = picked.stations.iter().find(|s| &s.station == id) else {
                continue;
            };
            let near = |half: f64| {
                station
                    .picks
                    .iter()
                    .filter(|p| p.phase == Phase::P && (p.time - tp).abs() <= half)
                    .max_by(|a, b| {
                        a.probability
                            .unwrap_or(0.0)
                            .total_cmp(&b.probability.unwrap_or(0.0))
                    })
                    .map(|p| p.time - tp)
            };
            if near(5.0).is_some() {
                within.0 += 1;
            }
            if let Some(dt) = near(20.0) {
                within.1 += 1;
                res.push(dt);
            }
        }
        res.sort_by(f64::total_cmp);
        println!(
            "{label}: P picks within ±5 s: {}, ±20 s: {}; residuals {res:.1?}",
            within.0, within.1
        );
    }
}

/// The guided onset picker ([`qn_picker::guided`]) on the same stations as
/// [`hokkaido_m7_global_p_picks`], in two bands, beside PhaseNet's picks;
/// and on noise alone (a predicted time 150 s before P) for the SNR a
/// pick on nothing reaches.
#[test]
#[ignore = "needs the network: EarthScope FDSN station and dataselect"]
fn hokkaido_m7_guided_p_picks() {
    use qn_picker::{GuidedConfig, GuidedMiss, PhaseNet, PhaseNetConfig, pick_guided};
    use qn_pipeline::autopick::{AutoPickConfig, auto_pick};
    use qn_pipeline::grouping::{GroupConfig, group_traces};

    let client = FdsnClient::new(EARTHSCOPE_FDSN);
    let listed = client
        .stations(&global_stations::station_query(&USGS))
        .expect("station service");
    let candidates = global_stations::candidates(&listed, &USGS);
    let chosen = global_stations::select(&candidates, &BTreeSet::new());
    let registry =
        ModelRegistry::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime"));
    let choice = ModelChoice::new(BundledModel::with_role(Role::Default));
    let global = registry
        .resolve_global(&choice, BundledModel::with_role(Role::DeskGlobal))
        .expect("AK135");
    let src = TtSource {
        lat: USGS.lat,
        lon: USGS.lon,
        depth_km: USGS.depth_km,
    };
    let mut theory = Vec::new();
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
            let tp = USGS.time + global.travel_time(Phase::P, &src, &rcv)?.time;
            theory.push((c.nslc.clone(), tp, c.distance_deg));
            Some(DataRequest::from_nslc(&c.nslc, tp - 240.0, tp + 60.0))
        })
        .collect();
    let traces = client.dataselect(&requests).expect("dataselect");
    // PhaseNet as the desk runs it, over P ± 60 s.
    let near: Vec<qn_core::Trace> = theory
        .iter()
        .flat_map(|(nslc, tp, _)| {
            traces
                .iter()
                .filter(|t| &t.nslc == nslc)
                .filter_map(|t| t.slice(tp - 60.0, tp + 60.0))
                .collect::<Vec<_>>()
        })
        .collect();
    let picker = PhaseNet::from_onnx_bytes(
        &std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/models/phasenet_ethz_100hz.onnx"),
        )
        .expect("model"),
        PhaseNetConfig::default(),
    )
    .expect("PhaseNet");
    let instruments = group_traces(&near, None, &GroupConfig::default()).expect("grouping");
    let phasenet = auto_pick(&picker, &instruments, &AutoPickConfig::default());

    let open = GuidedConfig {
        min_snr: 0.0,
        ..GuidedConfig::default()
    };
    for band in [(0.7, 2.0), (0.5, 2.0)] {
        let cfg = GuidedConfig {
            band_hz: band,
            ..open.clone()
        };
        println!("band {:.1}–{:.1} Hz:", band.0, band.1);
        let mut found = Vec::new();
        let mut noise_snr = Vec::new();
        let mut with_data = 0;
        for (nslc, tp, deg) in &theory {
            let Some(z) = traces
                .iter()
                .filter(|t| &t.nslc == nslc)
                .max_by_key(|t| t.data.len())
            else {
                continue;
            };
            with_data += 1;
            let pn = phasenet
                .picks
                .iter()
                .find(|p| &p.nslc == nslc && p.phase == Phase::P && (p.time - tp).abs() <= 20.0)
                .map(|p| p.time - tp);
            let got = pick_guided(z, *tp, &cfg);
            let text = match got {
                Ok(p) => {
                    found.push((p.time - tp, p.snr, pn.map(|t| p.time - tp - t)));
                    format!("{:+6.2}s snr {:6.1} w{}", p.time - tp, p.snr, p.weight)
                }
                Err(GuidedMiss::OffTime { time, snr }) => {
                    format!("off time {:+.1}s snr {snr:.1}", time - tp)
                }
                Err(miss) => format!("{miss:?}"),
            };
            match pick_guided(z, tp - 150.0, &cfg) {
                Ok(p) => noise_snr.push(p.snr),
                Err(GuidedMiss::OffTime { snr, .. } | GuidedMiss::LowSnr { snr, .. }) => {
                    noise_snr.push(snr);
                }
                Err(_) => noise_snr.push(0.0),
            }
            println!(
                "  {:<16} Δ {deg:6.2}°  {text}  PhaseNet {}",
                nslc.to_string(),
                pn.map_or("-".into(), |t| format!("{t:+.2}s"))
            );
        }
        noise_snr.sort_by(f64::total_cmp);
        let mut snrs: Vec<f64> = found.iter().map(|f| f.1).collect();
        snrs.sort_by(f64::total_cmp);
        let within = |half: f64, min: f64| {
            found
                .iter()
                .filter(|f| f.0.abs() <= half && f.1 >= min)
                .count()
        };
        for min in [0.0, 2.0, 3.0, 4.0, 5.0, 8.0] {
            println!(
                "  SNR ≥ {min}: within ±5 s {} / ±10 s {} of {with_data}",
                within(5.0, min),
                within(10.0, min)
            );
        }
        let diffs: Vec<String> = found
            .iter()
            .filter_map(|f| f.2.map(|d| format!("{d:+.2}")))
            .collect();
        println!("  guided − PhaseNet: [{}]", diffs.join(", "));
        println!("  SNR on noise alone: {noise_snr:.1?}");
        println!("  SNR of the picks: {snrs:.1?}");
    }
}

/// The public stations within 1000 km of the event (JMA's JP stations,
/// II.ERM, IU.YSS on EarthScope; all west and north-west of it, as the
/// user's Japanese network is) are read for 4 min from the origin.
const NEAR_RECORD_S: (f64, f64) = (-30.0, 240.0);

/// 加入全球測站 on the event as the desk runs it, before and after: the
/// public stations within 1000 km (PhaseNet over their three components,
/// each station's P and S nearest the AK135 times from a start origin)
/// locate it first, as a network to its west alone does (or a poorer
/// first origin is given); then the global stations' P, read by the guided
/// onset picker round the AK135 P of that first origin, join, and the
/// event is located again from it. The second pass follows: the global
/// stations still without a P are read round the new origin's AK135 P,
/// moved by the median offset of the distant P in hand from it, and the
/// event is located once more when one reads a P. Every location goes
/// through `locate_desk` with the desk's models (the catalogue's default,
/// the other regions' models whose validity holds the stations within
/// 1000 km, AK135). Prints, for each, the distance from the USGS
/// epicentre, depth, GAP, RMS, picks used and the model, and what the
/// second pass read.
#[test]
#[ignore = "needs the network: EarthScope FDSN station and dataselect"]
fn hokkaido_m7_relocates_with_the_global_stations() {
    use qn_core::pick::DEFAULT_WEIGHT_BOUNDS;
    use qn_core::{Pick, PickSource, Station, Trace};
    use qn_locate::LocateConfig;
    use qn_picker::guided::MIN_DISTANCE_KM;
    use qn_picker::{
        GuidedConfig, GuidedPick, PhaseNet, PhaseNetConfig, common_shift, median_shift,
        pick_guided, pick_guided_set,
    };
    use qn_pipeline::autopick::{AutoPickConfig, auto_pick};
    use qn_pipeline::grouping::{GroupConfig, group_traces};
    use qn_pipeline::locate::{DeskLocation, DeskModels, locate_desk, regional_positions};
    use qn_pipeline::stations::StationIndex;

    let client = FdsnClient::new(EARTHSCOPE_FDSN);
    let registry =
        ModelRegistry::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime"));
    let choice = ModelChoice::new(BundledModel::with_role(Role::Default));
    let chosen_model = registry.resolve(&choice).expect("the default model");
    let global = registry
        .resolve_global(&choice, BundledModel::with_role(Role::DeskGlobal))
        .expect("AK135");
    let arrival = |hypo: &Hypocenter, phase: Phase, s: &Station| {
        let src = TtSource {
            lat: hypo.lat,
            lon: hypo.lon,
            depth_km: hypo.depth_km,
        };
        let rcv = TtReceiver {
            id: s.id.to_string(),
            lat: s.lat,
            lon: s.lon,
            elev_km: s.elev_km(),
        };
        global
            .travel_time(phase, &src, &rcv)
            .map(|t| hypo.time + t.time)
    };
    // Where a network to the west alone would start: 0.5° west of the
    // USGS epicentre, 33 km deep, 3 s late.
    let start = Hypocenter {
        time: USGS.time + 3.0,
        lat: USGS.lat,
        lon: USGS.lon - 0.5,
        depth_km: 33.0,
    };

    // The near stations: three components, PhaseNet as the desk runs it.
    let near_stations: Vec<Station> = client
        .stations(&StationQuery {
            network: Some("II,IU,JP,G,PS".into()),
            channel: Some("BH?".into()),
            start: Some(USGS.time),
            end: Some(USGS.time),
            area: Some(Area::Circle {
                lat: USGS.lat,
                lon: USGS.lon,
                min_radius: 0.0,
                max_radius: 1000.0 / geo::KM_PER_DEG,
            }),
            ..StationQuery::default()
        })
        .expect("station service")
        .into_iter()
        .filter(|s| geo::distance_km(USGS.lat, USGS.lon, s.lat, s.lon) < 1000.0)
        .collect();
    let requests: Vec<DataRequest> = near_stations
        .iter()
        .flat_map(|s| {
            let first_loc = s
                .channels
                .first()
                .map(|c| c.loc.clone())
                .unwrap_or_default();
            s.channels
                .iter()
                .filter(move |c| c.loc == first_loc)
                .map(move |c| {
                    DataRequest::from_nslc(
                        &qn_core::Nslc::new(&s.id.net, &s.id.sta, &c.loc, &c.cha),
                        USGS.time + NEAR_RECORD_S.0,
                        USGS.time + NEAR_RECORD_S.1,
                    )
                })
        })
        .collect();
    let near_traces = client.dataselect(&requests).expect("dataselect");
    let picker = PhaseNet::from_onnx_bytes(
        &std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/models/phasenet_ethz_100hz.onnx"),
        )
        .expect("model"),
        PhaseNetConfig::default(),
    )
    .expect("PhaseNet");
    let instruments = group_traces(&near_traces, None, &GroupConfig::default()).expect("grouping");
    let phasenet = auto_pick(&picker, &instruments, &AutoPickConfig::default());
    let mut near_picks: Vec<Pick> = Vec::new();
    for s in &near_stations {
        for phase in [Phase::P, Phase::S] {
            let Some(t) = arrival(&start, phase, s) else {
                continue;
            };
            if let Some(best) = phasenet
                .picks
                .iter()
                .filter(|p| p.nslc.station_id() == s.id && p.phase == phase)
                .filter(|p| (p.time - t).abs() <= 15.0)
                .max_by(|a, b| {
                    a.probability
                        .unwrap_or(0.0)
                        .total_cmp(&b.probability.unwrap_or(0.0))
                })
            {
                near_picks.push(best.clone());
            }
        }
    }
    println!(
        "near: {} stations within 1000 km, {} P and {} S read",
        near_stations.len(),
        near_picks.iter().filter(|p| p.phase == Phase::P).count(),
        near_picks.iter().filter(|p| p.phase == Phase::S).count()
    );

    let listed = client
        .stations(&global_stations::station_query(&USGS))
        .expect("station service");
    let candidates = global_stations::candidates(&listed, &USGS);
    let chosen = global_stations::select(&candidates, &BTreeSet::new());
    let mut stations: Vec<Station> = near_stations.clone();
    stations.extend(chosen.iter().map(|c| c.station.clone()));
    let index = StationIndex::new(stations);

    let locate = |picks: &[Pick], start: Option<Hypocenter>| -> Option<DeskLocation> {
        let event = Event {
            picks: picks.to_vec(),
            ..Event::default()
        };
        let positions = regional_positions(&event, &index, start.as_ref());
        let others =
            registry.resolve_other_regions(&choice, &positions, start.map(|h| (h.lat, h.lon)));
        let others: Vec<&dyn TravelTimeModel> =
            others.iter().map(|m| m as &dyn TravelTimeModel).collect();
        let desk = locate_desk(
            &event,
            &index,
            &DeskModels {
                chosen: &chosen_model,
                validity: chosen_model.validity.as_ref(),
                others: &others,
                global: &global,
            },
            &LocateConfig::default(),
            start,
        );
        match desk {
            Ok(desk) => Some(desk),
            Err(err) => {
                println!("  no location: {err}");
                None
            }
        }
    };
    let report = |name: &str, desk: &DeskLocation| {
        let o = &desk.origin;
        let used = o.arrivals.iter().filter(|a| a.used && a.weight > 0.0);
        let (p, s) = used.fold((0, 0), |(p, s), a| match a.phase {
            Some(Phase::S) => (p, s + 1),
            _ => (p + 1, s),
        });
        println!(
            "{name}: {:.4}N {:.4}E, {:.1} km from USGS, depth {:.1} km{}, origin {:+.2} s, \
             GAP {:.0}°, RMS {:.2} s, quality {}, {p} P / {s} S used, model {} (kept {:?}, \
             far picks {}), misfits chosen {:?} others {:?} global {:?}",
            o.hypo.lat,
            o.hypo.lon,
            geo::distance_km(USGS.lat, USGS.lon, o.hypo.lat, o.hypo.lon),
            o.hypo.depth_km,
            if o.depth_fixed { " (fixed)" } else { "" },
            o.hypo.time - USGS.time,
            o.gap_deg,
            o.rms,
            o.quality,
            o.velocity_model,
            desk.kept,
            desk.far_picks,
            desk.chosen_misfit,
            desk.other_misfits,
            desk.global_misfit,
        );
    };

    // A poorer first origin than the near stations give: 1.5° east, 33 km
    // deep, 19 s early.
    let poor = Hypocenter {
        time: USGS.time - 19.0,
        lon: USGS.lon + 1.5,
        depth_km: 33.0,
        ..USGS
    };
    for (label, from, given) in [
        ("from the start", Some(start), None),
        ("without a start", None, None),
        ("from a poor first origin", None, Some(poor)),
    ] {
        println!("--- {label}");
        let first = match given {
            Some(first) => {
                println!(
                    "before: given, {:.1} km from USGS, depth {:.1} km, origin {:+.2} s",
                    geo::distance_km(USGS.lat, USGS.lon, first.lat, first.lon),
                    first.depth_km,
                    first.time - USGS.time
                );
                first
            }
            None => {
                let Some(before) = locate(&near_picks, from) else {
                    continue;
                };
                report("before", &before);
                before.origin.hypo
            }
        };
        // The guided picker round each global station's AK135 P from the
        // first origin, as the desk predicts it.
        let cfg = GuidedConfig::default();
        let wanted: Vec<DataRequest> = chosen
            .iter()
            .filter_map(|c| {
                let tp = arrival(&first, Phase::P, &c.station)?;
                let (t0, t1) = cfg.set_span(tp);
                Some(DataRequest::from_nslc(&c.nslc, t0 - 5.0, t1 + 5.0))
            })
            .collect();
        let far_traces = client.dataselect(&wanted).expect("dataselect");
        let held: Vec<(&global_stations::Candidate, &Trace, f64)> = chosen
            .iter()
            .filter_map(|c| {
                let tp = arrival(&first, Phase::P, &c.station)?;
                let z = far_traces
                    .iter()
                    .filter(|t: &&Trace| t.nslc == c.nslc)
                    .max_by_key(|t| t.data.len())?;
                Some((c, z, tp))
            })
            .collect();
        let set: Vec<(&Trace, f64)> = held.iter().map(|&(_, z, tp)| (z, tp)).collect();
        let alone = set
            .iter()
            .filter(|&&(z, tp)| pick_guided(z, tp, &cfg).is_ok())
            .count();
        let (shift, found) = pick_guided_set(&set, &cfg);
        println!(
            "  {alone} of {} held read a P round the first origin's AK135 P; shifted by \
             {shift:+.1?} s, {}",
            set.len(),
            found.iter().filter(|f| f.is_ok()).count()
        );
        let guided_pick = |c: &global_stations::Candidate, found: qn_picker::GuidedPick| Pick {
            nslc: c.nslc.clone(),
            phase: Phase::P,
            time: found.time,
            uncertainty: DEFAULT_WEIGHT_BOUNDS[usize::from(found.weight.min(3))],
            weight: found.weight,
            polarity: GuidedPick::POLARITY,
            onset: GuidedPick::ONSET,
            source: PickSource::Ml(PhaseNet::MODEL_NAME.into()),
            probability: None,
            snr: Some(found.snr as f32),
        };
        let mut picks = near_picks.clone();
        let mut read = 0;
        let mut missed: Vec<&global_stations::Candidate> = Vec::new();
        for (&(c, _, _), found) in held.iter().zip(found) {
            match found {
                Ok(found) => {
                    read += 1;
                    picks.push(guided_pick(c, found));
                }
                Err(_) => missed.push(c),
            }
        }
        println!("  {read} of {} global stations read a P", chosen.len());
        let again = from.or(Some(first));
        let Some(after) = locate(&picks, again) else {
            continue;
        };
        report("after", &after);

        // The second pass, as the desk runs it: the global stations
        // still without a P, round the new origin's AK135 P moved by the
        // median offset of the P picks in hand 1000 km or more from it.
        let second = after.origin.hypo;
        let far_km = |s: &Station| geo::distance_km(second.lat, second.lon, s.lat, s.lon);
        let offsets: Vec<f64> = picks
            .iter()
            .filter(|p| p.phase == Phase::P)
            .filter_map(|p| {
                let s = index.get(&p.nslc.station_id())?;
                if far_km(s) < MIN_DISTANCE_KM {
                    return None;
                }
                Some(p.time - arrival(&second, Phase::P, s)?)
            })
            .collect();
        let targets: Vec<(&global_stations::Candidate, f64)> = missed
            .iter()
            .filter(|c| far_km(&c.station) >= MIN_DISTANCE_KM)
            .filter_map(|&c| Some((c, arrival(&second, Phase::P, &c.station)?)))
            .collect();
        let wanted: Vec<DataRequest> = targets
            .iter()
            .map(|&(c, tp)| {
                let (t0, t1) = cfg.set_span(tp);
                DataRequest::from_nslc(&c.nslc, t0 - 5.0, t1 + 5.0)
            })
            .collect();
        let again_traces = if wanted.is_empty() {
            Vec::new()
        } else {
            client.dataselect(&wanted).expect("dataselect")
        };
        let records: Vec<(&global_stations::Candidate, &Trace, f64)> = targets
            .iter()
            .filter_map(|&(c, tp)| {
                let z = again_traces
                    .iter()
                    .filter(|t: &&Trace| t.nslc == c.nslc)
                    .max_by_key(|t| t.data.len())?;
                Some((c, z, tp))
            })
            .collect();
        let known = median_shift(&offsets, &cfg);
        let set: Vec<(&Trace, f64)> = records.iter().map(|&(_, z, tp)| (z, tp)).collect();
        let shift = known.or_else(|| common_shift(&set, &cfg)).unwrap_or(0.0);
        println!(
            "  second pass: {} without a P ({}), {} with data; shift {shift:+.2} s ({})",
            missed.len(),
            missed
                .iter()
                .map(|c| format!("{} Δ{:.0}° az{:.0}°", c.nslc, c.distance_deg, c.azimuth_deg))
                .collect::<Vec<_>>()
                .join(", "),
            records.len(),
            if known.is_some() {
                format!("median of {} P in hand", offsets.len())
            } else {
                "their own common shift".into()
            }
        );
        let mut read_again = 0;
        for &(c, z, tp) in &records {
            match pick_guided(z, tp + shift, &cfg) {
                Ok(found) => {
                    read_again += 1;
                    println!(
                        "    {}: P {:+.2} s from the new AK135 P, SNR {:.1}",
                        c.nslc,
                        found.time - tp,
                        found.snr
                    );
                    picks.push(guided_pick(c, found));
                }
                Err(miss) => println!("    {}: {miss:?}", c.nslc),
            }
        }
        println!(
            "  {} of {} global stations read a P after the second pass",
            read + read_again,
            chosen.len()
        );
        if read_again > 0
            && let Some(last) = locate(&picks, from.or(Some(second)))
        {
            report("after the second pass", &last);
        }
    }
}

/// How long one stage of the desk run may take.
const DESK_STAGE: std::time::Duration = std::time::Duration::from_secs(900);

/// The views `engine` sends until `ready` holds for one, which is
/// returned; `None` after `timeout`. Progress is printed every 30 s.
fn wait_desk(
    engine: &qn_engine::EngineHandle,
    timeout: std::time::Duration,
    mut ready: impl FnMut(&qn_engine::EventView) -> bool,
) -> Option<qn_engine::EventView> {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + timeout;
    let mut noted = Instant::now();
    while Instant::now() < deadline {
        match engine.events().recv_timeout(Duration::from_millis(50)) {
            Ok(qn_engine::EngineEvent::EventChanged(view)) => {
                if noted.elapsed() > Duration::from_secs(30) {
                    println!(
                        "    .. pending {:?} progress {:?} measuring {:?}",
                        view.pending,
                        view.progress
                            .as_ref()
                            .map(|p| (p.stage.clone(), p.done, p.total)),
                        view.measuring
                            .as_ref()
                            .map(|p| (p.stage.clone(), p.done, p.total)),
                    );
                    noted = Instant::now();
                }
                if ready(&view) {
                    return Some(*view);
                }
            }
            Ok(_) | Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
    }
    None
}

/// The view once the event is idle: nothing pending or measuring, and no
/// other view within 3 s.
fn idle_desk(
    engine: &qn_engine::EngineHandle,
    first: qn_engine::EventView,
) -> qn_engine::EventView {
    let mut view = first;
    loop {
        match wait_desk(engine, std::time::Duration::from_secs(3), |_| true) {
            Some(next) => view = next,
            None if view.pending.is_none() && view.measuring.is_none() => return view,
            None => {}
        }
    }
}

/// One review desk as the app runs it: the history fetch of the public
/// stations within 1000 km from EarthScope over the user's window
/// (12:55:00–13:03:30 UTC), a P placed on each vertical (AK135's from the
/// USGS hypocentre), Locate, then 加入全球測站 (its
/// stations' P, the relocation and the magnitudes, Mww among them, its
/// Green's functions from IRIS Syngine cached under `data_dir`). Returns
/// the event's view once idle.
fn desk_mww_run(data_dir: &Path, what: &str) -> qn_engine::EventView {
    use qn_engine::{
        Engine, EngineClock, EngineCommand, EngineConfig, EngineEvent, HistoryFetchTarget,
        ManualClock, SourceProtocol,
    };
    use std::sync::Arc;
    use std::time::Duration;

    println!("== desk run: {what}");
    let client = FdsnClient::new(EARTHSCOPE_FDSN);
    let near = client
        .stations(&StationQuery {
            network: Some("II,IU,JP,G,PS".into()),
            channel: Some("BH?".into()),
            start: Some(USGS.time),
            end: Some(USGS.time),
            area: Some(Area::Circle {
                lat: USGS.lat,
                lon: USGS.lon,
                min_radius: 0.0,
                max_radius: 1000.0 / geo::KM_PER_DEG,
            }),
            ..StationQuery::default()
        })
        .expect("station service");
    let channels: Vec<qn_core::Nslc> = near
        .iter()
        .flat_map(|s| {
            s.channels
                .iter()
                .map(|c| qn_core::Nslc::new(&s.id.net, &s.id.sta, &c.loc, &c.cha))
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let t0 = 1_797_598_500.0; // 2026-12-18 12:55:00 UTC
    let t1 = t0 + 510.0; // 13:03:30
    let engine = Engine::spawn(
        EngineConfig {
            tick: Duration::from_millis(20),
            offline: true,
            catalog_url: Some("http://127.0.0.1:1".into()),
            data_dir: Some(data_dir.to_path_buf()),
            events_dir: None,
            magnitude_settle: Duration::ZERO,
            magnitude_relocate_settle: Duration::ZERO,
            ..EngineConfig::default()
        },
        Arc::new(ManualClock::new(USGS.time + 86_400.0)) as Arc<dyn EngineClock>,
    );
    engine
        .send(EngineCommand::FetchHistory {
            t0,
            t1,
            targets: vec![HistoryFetchTarget {
                id: "earthscope".into(),
                name: "EarthScope".into(),
                protocol: SourceProtocol::Fdsn,
                endpoint: EARTHSCOPE_FDSN.into(),
                filter: String::new(),
                channels,
            }],
            fallback_sources: Vec::new(),
        })
        .expect("engine");
    let deadline = std::time::Instant::now() + DESK_STAGE;
    let loaded = loop {
        assert!(std::time::Instant::now() < deadline, "history fetch");
        if let Ok(EngineEvent::HistoryState(v)) =
            engine.events().recv_timeout(Duration::from_millis(50))
        {
            match v.state.as_str() {
                "ready" => break v,
                "error" => panic!("history fetch: {:?}", v.error),
                _ => {}
            }
        }
    };
    println!(
        "  history: {} channels, {} traces",
        loaded.channels.len(),
        loaded.traces
    );
    // The analyst's P on each vertical: AK135's from the USGS hypocentre.
    let registry =
        ModelRegistry::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime"));
    let global = registry
        .resolve_global(
            &ModelChoice::new(BundledModel::with_role(Role::Default)),
            BundledModel::with_role(Role::DeskGlobal),
        )
        .expect("AK135");
    let src = TtSource {
        lat: USGS.lat,
        lon: USGS.lon,
        depth_km: USGS.depth_km,
    };
    let mut placed = 0;
    for nslc in loaded.channels.iter().filter(|n| n.is_vertical()) {
        let Some(st) = near.iter().find(|s| s.id == nslc.station_id()) else {
            continue;
        };
        let rcv = TtReceiver {
            id: st.id.to_string(),
            lat: st.lat,
            lon: st.lon,
            elev_km: st.elev_km(),
        };
        let Some(tp) = global.travel_time(Phase::P, &src, &rcv) else {
            continue;
        };
        engine
            .send(EngineCommand::PlacePick {
                nslc: nslc.clone(),
                phase: Phase::P,
                time: USGS.time + tp.time,
            })
            .expect("engine");
        placed += 1;
    }
    println!("  {placed} P placed");
    engine
        .send(EngineCommand::Locate {
            model: "taiwan_h14_1d".into(),
            station_terms: false,
        })
        .expect("engine");
    let mut locating = false;
    let located = wait_desk(&engine, DESK_STAGE, |v| {
        locating |= v.pending.as_deref() == Some("locating");
        locating && v.pending.is_none() && v.origin.is_some()
    })
    .expect("located");
    let located = idle_desk(&engine, located);
    if let Some(o) = &located.origin {
        println!(
            "  located: {:?} N {:?} E {:?} km, {} model",
            o.lat, o.lon, o.depth_km, o.velocity_model
        );
    }
    engine
        .send(EngineCommand::AddGlobalStations)
        .expect("engine");
    let mut adding = false;
    let added = wait_desk(&engine, DESK_STAGE, |v| {
        adding |= v.pending.as_deref() == Some("global_stations");
        adding
            && v.pending.is_none()
            && v.measuring.is_none()
            && v.magnitudes.iter().any(|m| m.mag_type == "mb")
    })
    .expect("global stations");
    let view = idle_desk(&engine, added);
    if let Some(m) = &view.message {
        println!("  message: {} {:?}", m.key, m.args);
    }
    if let Some(o) = &view.origin {
        println!(
            "  origin: {:?} N {:?} E {:?} km, GAP {:?}, {} model",
            o.lat, o.lon, o.depth_km, o.gap_deg, o.velocity_model
        );
    }
    for m in &view.magnitudes {
        println!(
            "  {:<6} {:?} ({} st){}",
            m.mag_type,
            m.value,
            m.n_used,
            if m.lower_bound { " lower bound" } else { "" }
        );
    }
    for d in &view.magnitude_diagnostics {
        println!(
            "  {:<6} not read: {} {:?} ({}/{})",
            d.mag_type, d.reason, d.detail, d.n_valid, d.min_stations
        );
    }
    if let Some(w) = &view.wphase {
        let s = &w.solution;
        println!(
            "  W phase: Mww {:?}, {} st, misfit {:?}, DC {:.0}%, depth {:.0} km, NP1 {:.0}/{:.0}/{:.0}, NP2 {:.0}/{:.0}/{:.0}, band {:.4}–{:.4} Hz",
            s.mw,
            s.n_sta,
            w.misfit,
            s.dc * 100.0,
            s.depth_km,
            s.plane1.strike,
            s.plane1.dip,
            s.plane1.rake,
            s.plane2.strike,
            s.plane2.dip,
            s.plane2.rake,
            s.band_lo,
            s.band_hi
        );
    }
    engine.shutdown();
    view
}

/// The review desk's Mww of the event, as the app computes it: history
/// data, P picks, Locate, 加入全球測站 ([`desk_mww_run`]), twice with
/// one response store. The first desk finds the store empty and fetches
/// the stations' responses; the second finds them stored, as every desk
/// after the first does, and its station metadata gets them from the store
/// (once only the sensitivity, which left the W phase without poles and
/// zeros: `no_response` while every teleseismic scale was read). Both
/// measure the same Mww from the global stations, with its mechanism.
///
/// On 2026-12-20: the desk located the event 14 km from USGS with the
/// depth held at 33 km (USGS: 79.7 km); 25 global stations read a P (26°–
/// 89°, 5 more without data). Mww 7.11 from 21 stations, misfit 0.38,
/// DC 95%, NP1 148/38/−10, NP2 246/84/−128, the band 2.0–8.3 mHz, the
/// centroid 53 km (searched 13–83 km), both times, and every other scale
/// alike (mb 7.23, mB_BB 7.52, Ms_20 6.74, Ms_BB 6.92, Mwp 7.16, Mwpd
/// 7.11, Mj 6.98). The first desk fetched 179 Green's functions, the
/// second 1. Held at 33 km (no centroid-depth search) the desk gave Mww
/// 7.18. At the USGS hypocentre the same stations give 7.10, centroid
/// 60 km (`wphase_parity.rs`; USGS Mww 7.10, centroid 80.5 km; GCMT Mw
/// 7.14): the misfit varies by 2% from 50 to 80 km. Before the poles and
/// zeros came from the store the second desk had no Mww: `no_response`,
/// all 27 stations in range without poles and zeros.
#[test]
#[ignore = "needs the network: EarthScope FDSN station and dataselect, IRIS Syngine"]
fn hokkaido_m7_desk_mww() {
    qn_engine::install_responses(qn_engine::ResponseStore::open_in_memory().expect("store"));
    let data_dir = std::env::temp_dir().join(format!("qn-hokkaido-desk-{}", std::process::id()));
    std::fs::create_dir_all(&data_dir).expect("data dir");
    // The Green's functions the desks kept: one file per key fetched.
    let kept = || {
        std::fs::read_dir(data_dir.join("wphase-gf").join("prem_a_10s")).map_or(0, |d| d.count())
    };
    let first = desk_mww_run(&data_dir, "an empty response store");
    let after_first = kept();
    let second = desk_mww_run(&data_dir, "the responses stored by the first desk");
    println!(
        "  Green's functions fetched: {after_first} by the first desk, {} more by the second",
        kept() - after_first
    );
    let runs = [first, second];
    let _ = std::fs::remove_dir_all(&data_dir);
    for view in &runs {
        let mww = view
            .magnitudes
            .iter()
            .find(|m| m.mag_type == "Mww")
            .unwrap_or_else(|| {
                panic!(
                    "no Mww: {:?}",
                    view.magnitude_diagnostics
                        .iter()
                        .find(|d| d.mag_type == "Mww")
                )
            });
        let value = mww.value.expect("Mww value");
        assert!((7.0..=7.2).contains(&value), "Mww {value}");
        assert!(mww.n_used >= 15, "Mww from {} stations", mww.n_used);
        let w = view.wphase.as_ref().expect("the W-phase solution");
        assert_eq!(w.solution.n_sta, mww.n_used);
        // The centroid is found below the 33 km the location holds.
        let z = w.solution.depth_km;
        assert!(z > 40.0 && z <= 100.0, "centroid {z} km");
        assert!(w.misfit.is_some_and(|m| m < 0.6), "misfit {:?}", w.misfit);
        assert!(w.solution.dc > 0.5, "DC {}", w.solution.dc);
    }
    let mww = |v: &qn_engine::EventView| {
        v.magnitudes
            .iter()
            .find(|m| m.mag_type == "Mww")
            .and_then(|m| m.value.map(|x| (x, m.n_used)))
    };
    let (first, second) = (mww(&runs[0]).unwrap(), mww(&runs[1]).unwrap());
    assert!(
        (first.0 - second.0).abs() < 0.01 && first.1 == second.1,
        "the stored responses give {second:?}, fetched ones {first:?}"
    );
    same_scales(&runs[0], &runs[1]);
}

/// Every scale of the first desk beside the second's (value, stations);
/// panics unless each agrees (to 0.005) with the same stations, and the
/// W-phase solutions with them (Mww, centroid depth).
fn same_scales(first: &qn_engine::EventView, second: &qn_engine::EventView) {
    let row = |v: &qn_engine::EventView, t: &str| {
        v.magnitudes
            .iter()
            .find(|m| m.mag_type == t)
            .map(|m| (m.value, m.n_used))
    };
    let types: BTreeSet<&str> = first
        .magnitudes
        .iter()
        .chain(&second.magnitudes)
        .map(|m| m.mag_type.as_str())
        .collect();
    let shown = |r: Option<(Option<f64>, usize)>| match r {
        Some((Some(v), n)) => format!("{v:.3} ({n})"),
        Some((None, n)) => format!("— ({n})"),
        None => "—".into(),
    };
    println!("  scale  first desk      second desk");
    let mut differ = Vec::new();
    for t in types {
        let (a, b) = (row(first, t), row(second, t));
        println!("  {t:<6} {:<15} {}", shown(a), shown(b));
        let agree = match (a, b) {
            (Some((Some(x), n)), Some((Some(y), m))) => (x - y).abs() < 0.005 && n == m,
            (Some((None, n)), Some((None, m))) => n == m,
            _ => false,
        };
        if !agree {
            differ.push(t.to_string());
        }
    }
    let w = |v: &qn_engine::EventView| {
        v.wphase
            .as_ref()
            .map(|w| (w.solution.mw, w.solution.depth_km, w.solution.n_sta))
    };
    println!(
        "  W phase (Mww, centroid km, stations): {:?} {:?}",
        w(first),
        w(second)
    );
    let wa = w(first).zip(w(second)).is_some_and(|(a, b)| {
        a.0.zip(b.0).is_some_and(|(x, y)| (x - y).abs() < 0.005) && a.1 == b.1 && a.2 == b.2
    });
    if !wa {
        differ.push("W phase".into());
    }
    assert!(differ.is_empty(), "the desks differ in {differ:?}");
}
