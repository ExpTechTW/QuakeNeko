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
