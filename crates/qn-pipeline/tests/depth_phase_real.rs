//! Teleseismic depth by depth-phase stacking
//! ([`qn_pipeline::depth_phase`]) on real records: fifteen earthquakes
//! against their catalogue depths, and real noise that must not make a
//! depth.
//!
//! **Earthquakes.** GSN broadband verticals (IU, II; BHZ) 30°–90° away from
//! the EarthScope FDSN services, P picked by the guided AIC picker round
//! AK135's P at the catalogue hypocentre, shifted by the set's common shift
//! (`qn_picker::pick_guided_set`, as the desk's far picks do), then
//! [`measure_depth`] with the default settings at the catalogue epicentre.
//! The events (USGS ComCat, reviewed, Mw 6.1–6.6; each with a GCMT centroid
//! depth in ComCat), chosen for this app: eight from the Taiwan region
//! (Taiwan, the Ryukyus, Japan, the Philippines), offshore sources among
//! them, where water above the source adds pwP; seven elsewhere; five
//! shallow (15–30 km), five intermediate (119–256 km), five deep
//! (460–618 km):
//!
//! | event | USGS | region | USGS depth | GCMT | source |
//! |---|---|---|---|---|---|
//! | 2016-02-05 Meinong, Taiwan, Mww 6.4 | us20004y6h | Taiwan | 23 | 18.2 | land |
//! | 2015-04-20 W of Yonaguni, Mww 6.4 | us200027ps | Taiwan | 29 | 34.5 | sea |
//! | 2014-07-11 off Fukushima, Mww 6.5 | usb000rs50 | Taiwan | 20 | 12 | sea (trench) |
//! | 2015-05-12 Nepal (Kodari), Mww 6.3 | us20002ek5 | elsewhere | 15 | 18.1 | land |
//! | 2014-04-03 off Iquique, Chile, Mww 6.5 | usc000p26f | elsewhere | 24.1 | 33.8 | sea |
//! | 2014-03-02 NW of Okinawa, Mww 6.5 | usb000mzmn | Taiwan | 119 | 127.8 | sea |
//! | 2014-12-10 NE of Taiwan, Mww 6.1 | usc000t5bu | Taiwan | 256 | 265.2 | sea |
//! | 2015-03-10 Bucaramanga, Colombia, Mww 6.2 | us10001ldx | elsewhere | 155 | 155.9 | land |
//! | 2015-12-25 Hindu Kush, Mww 6.3 | us100049i1 | elsewhere | 206 | 207 | land |
//! | 2012-04-28 Tonga, Mww 6.6 | usp000jjqf | elsewhere | 134.7 | 143.3 | sea |
//! | 2015-06-23 Bonin Islands, Mww 6.5 | us10002l37 | Taiwan | 460 | 456.3 | sea |
//! | 2013-04-05 near Vladivostok, Mww 6.3 | usb000g0cq | Taiwan | 563.3 | 574.4 | land |
//! | 2010-07-29 Moro Gulf, Mindanao, Mwc 6.6 | usp000hh3f | Taiwan | 618 | 614 | sea |
//! | 2011-04-03 Fiji, Mww 6.4 | usp000hz6z | elsewhere | 551.7 | 562.3 | sea |
//! | 2011-11-22 Bolivia, Mww 6.6 | usp000jb98 | elsewhere | 549.9 | 553.8 | land |
//!
//! The target: a resolved depth within 15 km of the catalogue's (USGS's or
//! GCMT's, which differ by up to 19 km) at intermediate and deep foci,
//! within 10 km at shallow ones. A wrong depth is worse than none.
//!
//! **Noise.** The same stations at three quiet times after each event (1–14
//! days later, 6 h later in the day, with no M ≥ 5 anywhere from 30 min
//! before to 20 min after the origin, by the USGS event service), with P
//! placed at AK135's time from the event's own hypocentre: 45 networks
//! with nothing but noise (and any smaller event) where the depth phases
//! would be. [`measure_depth`] must resolve none of them, with the default
//! settings and again with the SNR gate off (every station stacked).
//!
//! `#[ignore]`: it needs the network (EarthScope `fdsnws-station` and
//! `fdsnws-dataselect`; the USGS `fdsnws-event` for the quiet times). The
//! downloads are cached under `$QN_DEPTH_PHASE_CACHE` (default: a
//! `qn-depth-phase-cache` directory in the system's temporary directory);
//! nothing is written to the repository. Run with
//! `cargo test -p qn-pipeline --test depth_phase_real -- --ignored --nocapture`.

use std::path::{Path, PathBuf};

use qn_core::time::from_ymdhms;
use qn_core::{Epoch, Nslc, Trace, geo};
use qn_net::{Area, DataRequest, EARTHSCOPE_FDSN, EventQuery, FdsnClient, StationQuery, USGS_FDSN};
use qn_picker::{GuidedConfig, pick_guided_set};
use qn_pipeline::depth_phase::{
    DepthPhaseConfig, DepthPhaseInput, DepthPhaseOutcome, Unresolved, measure_depth,
};
use qn_velocity::{DepthPhase, DepthPhaseTable};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/traveltime");

/// At most this many stations, spread in azimuth.
const MAX_STATIONS: usize = 40;
/// Each record: from this long before the predicted P …
const BEFORE_P_S: f64 = 120.0;
/// … to this long after it (sP at 700 km is at most about 190 s after P).
const AFTER_P_S: f64 = 240.0;
const DAY: f64 = 86_400.0;
/// Quiet times per event for the noise test.
const QUIET_PER_EVENT: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Region {
    /// Taiwan, the Ryukyus, Japan, the Philippines.
    Taiwan,
    Elsewhere,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    Shallow,
    Intermediate,
    Deep,
}

struct Quake {
    id: &'static str,
    name: &'static str,
    region: Region,
    time: Epoch,
    lat: f64,
    lon: f64,
    /// USGS's depth, km.
    depth_km: f64,
    /// GCMT's centroid depth in ComCat, km.
    gcmt_km: f64,
    /// Whether the epicentre is at sea.
    sea: bool,
}

impl Quake {
    fn class(&self) -> Class {
        match self.depth_km {
            d if d < 60.0 => Class::Shallow,
            d if d < 300.0 => Class::Intermediate,
            _ => Class::Deep,
        }
    }

    /// The target: the largest acceptable miss, km.
    fn tolerance_km(&self) -> f64 {
        match self.class() {
            Class::Shallow => 10.0,
            Class::Intermediate | Class::Deep => 15.0,
        }
    }

    /// A depth's miss: its distance to the nearer catalogue depth, km.
    fn miss_km(&self, depth_km: f64) -> f64 {
        (depth_km - self.depth_km)
            .abs()
            .min((depth_km - self.gcmt_km).abs())
    }
}

#[allow(clippy::too_many_arguments)]
fn quake(
    id: &'static str,
    name: &'static str,
    region: Region,
    (y, mo, d, h, mi, s): (i32, u32, u32, u32, u32, f64),
    (lat, lon): (f64, f64),
    depth_km: f64,
    gcmt_km: f64,
    sea: bool,
) -> Quake {
    Quake {
        id,
        name,
        region,
        time: from_ymdhms(y, mo, d, h, mi, s),
        lat,
        lon,
        depth_km,
        gcmt_km,
        sea,
    }
}

/// The events (module docs), shallow to deep; times, epicentres and depths
/// from their USGS ComCat pages, GCMT depths from the GCMT moment tensors
/// listed there.
fn events() -> Vec<Quake> {
    use Region::{Elsewhere, Taiwan};
    vec![
        quake(
            "us20004y6h",
            "Meinong, Taiwan, Mww 6.4",
            Taiwan,
            (2016, 2, 5, 19, 57, 27.380),
            (22.9375, 120.6014),
            23.0,
            18.2,
            false,
        ),
        quake(
            "us200027ps",
            "W of Yonaguni, Mww 6.4",
            Taiwan,
            (2015, 4, 20, 1, 42, 58.380),
            (24.2026, 122.3158),
            29.0,
            34.5,
            true,
        ),
        quake(
            "usb000rs50",
            "off Fukushima, Japan, Mww 6.5",
            Taiwan,
            (2014, 7, 11, 19, 22, 0.820),
            (37.0052, 142.4525),
            20.0,
            12.0,
            true,
        ),
        quake(
            "us20002ek5",
            "Nepal (Kodari), Mww 6.3",
            Elsewhere,
            (2015, 5, 12, 7, 36, 54.490),
            (27.625, 86.1617),
            15.0,
            18.1,
            false,
        ),
        quake(
            "usc000p26f",
            "off Iquique, Chile, Mww 6.5",
            Elsewhere,
            (2014, 4, 3, 1, 58, 30.530),
            (-20.3113, -70.5756),
            24.07,
            33.8,
            true,
        ),
        quake(
            "usb000mzmn",
            "NW of Okinawa, Mww 6.5",
            Taiwan,
            (2014, 3, 2, 20, 11, 23.430),
            (27.4312, 127.3674),
            119.0,
            127.8,
            true,
        ),
        quake(
            "usc000t5bu",
            "NE of Taiwan, Mww 6.1",
            Taiwan,
            (2014, 12, 10, 21, 3, 39.260),
            (25.5403, 122.4503),
            256.0,
            265.2,
            true,
        ),
        quake(
            "us10001ldx",
            "Bucaramanga, Colombia, Mww 6.2",
            Elsewhere,
            (2015, 3, 10, 20, 55, 44.370),
            (6.7757, -72.9875),
            155.0,
            155.9,
            false,
        ),
        quake(
            "us100049i1",
            "Hindu Kush, Mww 6.3",
            Elsewhere,
            (2015, 12, 25, 19, 14, 47.190),
            (36.4935, 71.1263),
            206.0,
            207.0,
            false,
        ),
        quake(
            "usp000jjqf",
            "Tonga, Mww 6.6",
            Elsewhere,
            (2012, 4, 28, 10, 8, 8.090),
            (-18.685, -174.705),
            134.7,
            143.3,
            true,
        ),
        quake(
            "us10002l37",
            "Bonin Islands, Mww 6.5",
            Taiwan,
            (2015, 6, 23, 12, 18, 30.270),
            (27.7375, 139.7254),
            460.0,
            456.3,
            true,
        ),
        quake(
            "usb000g0cq",
            "near Vladivostok, Mww 6.3",
            Taiwan,
            (2013, 4, 5, 13, 0, 2.130),
            (42.736, 131.003),
            563.3,
            574.4,
            false,
        ),
        quake(
            "usp000hh3f",
            "Moro Gulf, Mindanao, Mwc 6.6",
            Taiwan,
            (2010, 7, 29, 7, 31, 56.240),
            (6.548, 123.222),
            618.0,
            614.0,
            true,
        ),
        quake(
            "usp000hz6z",
            "Fiji, Mww 6.4",
            Elsewhere,
            (2011, 4, 3, 14, 7, 9.330),
            (-17.642, -178.585),
            551.7,
            562.3,
            true,
        ),
        quake(
            "usp000jb98",
            "Bolivia, Mww 6.6",
            Elsewhere,
            (2011, 11, 22, 18, 48, 16.300),
            (-15.364, -65.09),
            549.9,
            553.8,
            false,
        ),
    ]
}

fn cache_dir() -> PathBuf {
    std::env::var_os("QN_DEPTH_PHASE_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("qn-depth-phase-cache"))
}

fn table() -> std::sync::Arc<DepthPhaseTable> {
    DepthPhaseTable::bundled(Path::new(DIR)).expect("depth-phase table")
}

/// A chosen station: its stream and coordinates.
struct Site {
    nslc: Nslc,
    lat: f64,
    lon: f64,
}

/// The IU and II BHZ stations 30°–90° from `q`, one location code each
/// (00 first, then 10), at most [`MAX_STATIONS`] spread in azimuth; read
/// from the cache when there.
fn sites(q: &Quake, client: &FdsnClient) -> Vec<Site> {
    let path = cache_dir().join(format!("{}.stations.tsv", q.id));
    if let Ok(text) = std::fs::read_to_string(&path) {
        return text
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                Some(Site {
                    nslc: Nslc::new(f.first()?, f.get(1)?, f.get(2)?, f.get(3)?),
                    lat: f.get(4)?.parse().ok()?,
                    lon: f.get(5)?.parse().ok()?,
                })
            })
            .collect();
    }
    let stations = client
        .stations(&StationQuery {
            network: Some("IU,II".into()),
            channel: Some("BHZ".into()),
            start: Some(q.time),
            end: Some(q.time + 3600.0),
            area: Some(Area::Circle {
                lat: q.lat,
                lon: q.lon,
                min_radius: 30.0,
                max_radius: 90.0,
            }),
            ..StationQuery::default()
        })
        .expect("station query");
    let mut found: Vec<(f64, Site)> = stations
        .iter()
        .filter_map(|s| {
            let rank = |loc: &str| match loc {
                "00" => 0,
                "10" => 1,
                _ => 2,
            };
            let ch = s
                .channels
                .iter()
                .filter(|c| c.cha == "BHZ" && c.active_at(q.time))
                .min_by_key(|c| (rank(&c.loc), c.loc.clone()))?;
            let az = geo::azimuth_deg(q.lat, q.lon, s.lat, s.lon);
            Some((
                az,
                Site {
                    nslc: Nslc::new(&s.id.net, &s.id.sta, &ch.loc, &ch.cha),
                    lat: s.lat,
                    lon: s.lon,
                },
            ))
        })
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let n = found.len();
    let keep: Vec<usize> = if n <= MAX_STATIONS {
        (0..n).collect()
    } else {
        (0..MAX_STATIONS).map(|i| i * n / MAX_STATIONS).collect()
    };
    let chosen: Vec<Site> = found
        .into_iter()
        .enumerate()
        .filter(|(i, _)| keep.contains(i))
        .map(|(_, (_, s))| s)
        .collect();
    let text: String = chosen
        .iter()
        .map(|s| {
            format!(
                "{}\t{}\t{}\t{}\t{}\t{}\n",
                s.nslc.net, s.nslc.sta, s.nslc.loc, s.nslc.cha, s.lat, s.lon
            )
        })
        .collect();
    std::fs::create_dir_all(cache_dir()).expect("cache directory");
    std::fs::write(&path, text).expect("cache the station list");
    chosen
}

/// AK135's P at `s` from `q`'s hypocentre for an origin at `origin`,
/// epoch s.
fn predicted_p(q: &Quake, origin: Epoch, s: &Site, table: &DepthPhaseTable) -> Option<Epoch> {
    let delta = geo::distance_deg(q.lat, q.lon, s.lat, s.lon);
    table
        .time(DepthPhase::P, delta, q.depth_km)
        .map(|t| origin + t)
}

/// The records round each site's predicted P for an origin at `origin`
/// (one bulk request), cached as `name`.
fn records(
    name: &str,
    q: &Quake,
    origin: Epoch,
    sites: &[Site],
    table: &DepthPhaseTable,
    client: &FdsnClient,
) -> Vec<Trace> {
    let path = cache_dir().join(format!("{name}.mseed"));
    let raw = match std::fs::read(&path) {
        Ok(raw) => raw,
        Err(_) => {
            let reqs: Vec<DataRequest> = sites
                .iter()
                .filter_map(|s| {
                    let tp = predicted_p(q, origin, s, table)?;
                    Some(DataRequest::from_nslc(
                        &s.nslc,
                        tp - BEFORE_P_S,
                        tp + AFTER_P_S,
                    ))
                })
                .collect();
            let raw = client.dataselect_raw(&reqs).expect("dataselect");
            std::fs::create_dir_all(cache_dir()).expect("cache directory");
            std::fs::write(&path, &raw).expect("cache the records");
            raw
        }
    };
    qn_mseed::read_traces(&raw).expect("miniSEED")
}

/// Each site's longest record holding its predicted P, and that P.
fn with_data<'a>(
    q: &Quake,
    origin: Epoch,
    sites: &'a [Site],
    traces: &'a [Trace],
    table: &DepthPhaseTable,
) -> Vec<(&'a Site, &'a Trace, Epoch)> {
    sites
        .iter()
        .filter_map(|s| {
            let tp = predicted_p(q, origin, s, table)?;
            let tr = traces
                .iter()
                .filter(|t| t.nslc == s.nslc && t.start <= tp && t.end_exclusive() > tp)
                .max_by_key(|t| t.data.len())?;
            Some((s, tr, tp))
        })
        .collect()
}

fn input(s: &Site, tr: &Trace, p_time: Epoch) -> DepthPhaseInput {
    DepthPhaseInput {
        code: s.nslc.station_id().to_string(),
        lat: s.lat,
        lon: s.lon,
        trace: tr.clone(),
        p_time,
    }
}

/// One event's result.
struct Row<'a> {
    q: &'a Quake,
    with_data: usize,
    picked: usize,
    out: DepthPhaseOutcome,
    /// The median observed minus predicted (at USGS's depth) pP and sP
    /// delays, s, and how many stations show each.
    bias: [(f64, usize); 2],
    /// The stack's peak when the search is held to 60 km round the
    /// catalogue depths: what the true depth looks like.
    near: Option<qn_pipeline::depth_phase::StackPeak>,
}

fn median(mut v: Vec<f64>) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(f64::total_cmp);
    let m = v.len() / 2;
    if v.len().is_multiple_of(2) {
        0.5 * (v[m - 1] + v[m])
    } else {
        v[m]
    }
}

fn evaluate<'a>(q: &'a Quake, table: &DepthPhaseTable, client: &FdsnClient) -> Row<'a> {
    let sites = sites(q, client);
    let traces = records(q.id, q, q.time, &sites, table, client);
    let with_data = with_data(q, q.time, &sites, &traces, table);
    let guided: Vec<(&Trace, Epoch)> = with_data.iter().map(|&(_, tr, tp)| (tr, tp)).collect();
    let (_, picks) = pick_guided_set(&guided, &GuidedConfig::default());
    let inputs: Vec<DepthPhaseInput> = with_data
        .iter()
        .zip(&picks)
        .filter_map(|(&(s, tr, _), pick)| Some(input(s, tr, pick.as_ref().ok()?.time)))
        .collect();
    let out = measure_depth((q.lat, q.lon), &inputs, table, &DepthPhaseConfig::default());
    let near_cfg = DepthPhaseConfig {
        min_depth_km: (q.depth_km.min(q.gcmt_km) - 60.0).max(0.0),
        max_depth_km: (q.depth_km.max(q.gcmt_km) + 60.0).min(700.0),
        ..DepthPhaseConfig::default()
    };
    let near = measure_depth((q.lat, q.lon), &inputs, table, &near_cfg).stack_peak();
    let mut bias = [(f64::NAN, 0), (f64::NAN, 0)];
    if let Some(r) = out.resolved() {
        for (j, phase) in [DepthPhase::pP, DepthPhase::sP].into_iter().enumerate() {
            let d: Vec<f64> = r
                .stations
                .iter()
                .filter_map(|s| {
                    let obs = if j == 0 {
                        s.pp_delay_obs
                    } else {
                        s.sp_delay_obs
                    }?;
                    let p = table.time(DepthPhase::P, s.delta_deg, q.depth_km)?;
                    Some(obs - (table.time(phase, s.delta_deg, q.depth_km)? - p))
                })
                .collect();
            bias[j] = (median(d.clone()), d.len());
        }
    }
    Row {
        q,
        with_data: with_data.len(),
        picked: inputs.len(),
        out,
        bias,
        near,
    }
}

/// A short form of an outcome: the depth or the reason, with the stack's
/// numbers.
fn describe(out: &DepthPhaseOutcome) -> String {
    let what = match out {
        DepthPhaseOutcome::Resolved(r) => {
            format!("{:6.1} ± {:4.1} km", r.depth_km, r.uncertainty_km)
        }
        DepthPhaseOutcome::Unresolved { reason } => match reason {
            Unresolved::InvalidConfig(_) => "invalid config".into(),
            Unresolved::TooFewStations { n } => format!("too few stations ({n})"),
            Unresolved::NoCoherentPeak(p) => format!("no peak ({:.0} km)", p.depth_km),
            Unresolved::UnpairedPhases(p) => format!("unpaired ({:.0} km)", p.depth_km),
            Unresolved::Ambiguous { best, second_km } => {
                format!("ambiguous ({:.0}/{second_km:.0} km)", best.depth_km)
            }
            Unresolved::Unstable {
                best,
                uncertainty_km,
            } => format!("unstable ({:.0} ± {uncertainty_km:.0} km)", best.depth_km),
        },
    };
    match out.stack_peak() {
        Some(p) => format!(
            "{what:24} n {:2}  peak {:.2}  contrast {:4.2}  pairs {:.2}",
            p.n_stations, p.peak, p.contrast, p.pair_fraction
        ),
        None => what,
    }
}

#[test]
#[ignore = "network: EarthScope FDSN station and dataselect"]
fn real_events_resolve_near_their_catalogue_depths_or_not_at_all() {
    let table = table();
    let client = FdsnClient::new(EARTHSCOPE_FDSN);
    let events = events();
    let rows: Vec<Row> = events
        .iter()
        .map(|q| evaluate(q, &table, &client))
        .collect();
    println!(
        "\n{:10} {:6} {:5} {:>6} {:>6}  {:>4}/{:<4} {:55} {:>6}  pP−pred(n)   sP−pred(n)    \
         held to ±60 km: depth peak contrast pairs",
        "event", "region", "class", "USGS", "GCMT", "pick", "data", "outcome", "miss"
    );
    let mut wrong = Vec::new();
    for row in &rows {
        let q = row.q;
        let miss = row.out.resolved().map(|r| q.miss_km(r.depth_km));
        let flag = match miss {
            Some(m) if m > q.tolerance_km() => {
                wrong.push(q.id);
                " WRONG"
            }
            _ => "",
        };
        let bias = |(b, n): (f64, usize)| {
            if n > 0 {
                format!("{b:+5.2} s ({n:2})")
            } else {
                "     -      ".into()
            }
        };
        println!(
            "{:10} {:6} {:5} {:6.1} {:6.1}  {:>4}/{:<4} {:55} {:>6}{flag}  {}  {}  {}  {}",
            q.id,
            match (q.region, q.sea) {
                (Region::Taiwan, true) => "TW sea",
                (Region::Taiwan, false) => "TW",
                (Region::Elsewhere, true) => "ww sea",
                (Region::Elsewhere, false) => "ww",
            },
            match q.class() {
                Class::Shallow => "shal",
                Class::Intermediate => "inter",
                Class::Deep => "deep",
            },
            q.depth_km,
            q.gcmt_km,
            row.picked,
            row.with_data,
            describe(&row.out),
            miss.map_or("-".into(), |m| format!("{m:.1}")),
            bias(row.bias[0]),
            bias(row.bias[1]),
            row.near.map_or("-".into(), |p| format!(
                "{:5.0} {:.2} {:4.2} {:.2}",
                p.depth_km, p.peak, p.contrast, p.pair_fraction
            )),
            q.name,
        );
    }
    let resolved = |c: Class| {
        rows.iter()
            .filter(|r| r.q.class() == c && r.out.resolved().is_some())
            .count()
    };
    println!(
        "resolved: shallow {}/5, intermediate {}/5, deep {}/5; outside the target: {}",
        resolved(Class::Shallow),
        resolved(Class::Intermediate),
        resolved(Class::Deep),
        wrong.len()
    );
    assert!(wrong.is_empty(), "wrong depths: {wrong:?}");
    // Recall as measured (2026-12): the four intermediate and deep sources
    // under land; none at sea, none shallow (module docs of `depth_phase`).
    let total: usize = [Class::Shallow, Class::Intermediate, Class::Deep]
        .into_iter()
        .map(resolved)
        .sum();
    assert!(total >= 4, "only {total} resolved");
}

/// Up to `n` origins after `q`'s, each `k` days and 6 h later (k = 1–14),
/// with no M ≥ 5 event anywhere from 30 min before to 20 min after it (the
/// last record ends about 17 min after the origin); the USGS list is
/// cached.
fn quiet_origins(q: &Quake, n: usize) -> Vec<Epoch> {
    let (from, to) = (q.time + DAY - 3600.0, q.time + 15.0 * DAY + 3600.0);
    let path = cache_dir().join(format!("{}.m5.txt", q.id));
    let times: Vec<Epoch> = match std::fs::read_to_string(&path) {
        Ok(text) => text
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| l.trim().parse().ok())
            .collect(),
        Err(_) => {
            let found = FdsnClient::new(USGS_FDSN)
                .events(&EventQuery {
                    start: Some(from),
                    end: Some(to),
                    min_magnitude: Some(5.0),
                    ..EventQuery::default()
                })
                .expect("USGS event query");
            let mut text = format!("# USGS M >= 5 events, {from} to {to}\n");
            for e in &found {
                text.push_str(&format!("{}\n", e.time));
            }
            std::fs::create_dir_all(cache_dir()).expect("cache directory");
            std::fs::write(&path, text).expect("cache the event list");
            found.iter().map(|e| e.time).collect()
        }
    };
    (1..=14)
        .map(|k| q.time + f64::from(k) * DAY + 6.0 * 3600.0)
        .filter(|&t| !times.iter().any(|&e| e > t - 1800.0 && e < t + 1200.0))
        .take(n)
        .collect()
}

#[test]
#[ignore = "network: EarthScope FDSN station and dataselect, USGS event"]
fn real_noise_makes_no_depth() {
    let table = table();
    let client = FdsnClient::new(EARTHSCOPE_FDSN);
    let gate_off = DepthPhaseConfig {
        min_snr: 0.0,
        ..DepthPhaseConfig::default()
    };
    let mut networks = 0;
    let mut resolved = Vec::new();
    let mut peaks = Vec::new();
    println!();
    for q in &events() {
        let sites = sites(q, &client);
        for (k, origin) in quiet_origins(q, QUIET_PER_EVENT).into_iter().enumerate() {
            let traces = records(
                &format!("{}.noise{k}", q.id),
                q,
                origin,
                &sites,
                &table,
                &client,
            );
            let inputs: Vec<DepthPhaseInput> = with_data(q, origin, &sites, &traces, &table)
                .into_iter()
                .map(|(s, tr, tp)| input(s, tr, tp))
                .collect();
            networks += 1;
            for (label, cfg) in [
                ("default", DepthPhaseConfig::default()),
                ("SNR gate off", gate_off.clone()),
            ] {
                let out = measure_depth((q.lat, q.lon), &inputs, &table, &cfg);
                println!(
                    "{} noise {k} ({:.0}), {label:12}: {} records: {}",
                    q.id,
                    origin,
                    inputs.len(),
                    describe(&out)
                );
                if let Some(p) = out.stack_peak() {
                    peaks.push((label, p.contrast, p.peak, p.pair_fraction, q.id, k));
                }
                if out.resolved().is_some() {
                    resolved.push(format!("{} noise {k} ({label})", q.id));
                }
            }
        }
    }
    peaks.sort_by(|a, b| b.1.total_cmp(&a.1));
    println!("highest contrasts on noise:");
    for p in peaks.iter().take(8) {
        println!(
            "  {:12} contrast {:.2} peak {:.2} pairs {:.2}  {} noise {}",
            p.0, p.1, p.2, p.3, p.4, p.5
        );
    }
    println!("{networks} noise networks, {} resolved", resolved.len());
    assert!(networks >= 40, "only {networks} quiet networks");
    assert!(resolved.is_empty(), "noise made depths: {resolved:?}");
}

#[test]
fn the_event_table_spans_the_regions_and_depths() {
    let events = events();
    assert_eq!(events.len(), 15);
    for c in [Class::Shallow, Class::Intermediate, Class::Deep] {
        assert_eq!(events.iter().filter(|q| q.class() == c).count(), 5);
    }
    let taiwan = events.iter().filter(|q| q.region == Region::Taiwan);
    assert_eq!(taiwan.clone().count(), 8);
    assert!(taiwan.filter(|q| q.sea).count() >= 5);
    // The tolerance and the miss read both catalogue depths.
    let q = &events[2];
    assert_eq!((q.depth_km, q.gcmt_km), (20.0, 12.0));
    assert_eq!(q.miss_km(14.0), 2.0);
    assert_eq!(q.tolerance_km(), 10.0);
    // Origins: 2016-02-05 19:57:27.380 UTC is epoch 1 454 702 247.380.
    assert!((events[0].time - 1_454_702_247.380).abs() < 1e-3);
}
