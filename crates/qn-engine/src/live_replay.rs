//! Recall of the automatic pickers on real data, live and desk.
//!
//! Public EarthScope FDSN data (the TW broadband network, IU.TATO and the
//! nearby JP/PS stations, BH/SH as the EarthScope relay carries them) round
//! catalogued Taiwan-area earthquakes and over quiet hours go through:
//!
//! - **live**: the engine's live chain as it is fed. Every miniSEED record
//!   is one packet, arriving `latency` after its last sample (per channel,
//!   in order); packets go into the live buffers and the STA/LTA wake-up
//!   detector ([`MonitorRuntime::observe_live`]); a cycle runs whenever
//!   [`MonitorRuntime::live_due`] says so, on [`cycle_traces`] of the
//!   buffers, exactly as `pump_live` hands it to the monitor worker.
//!   Beside the monitor, a probe stream (the same instruments and grid, the
//!   gates off) records every candidate the picker saw and the spans it
//!   committed, so each missed arrival can be put down to a gate.
//! - **desk**: 自動挑選 on the same data as history mode runs it
//!   (`run_pick_job`: [`group_traces`] with the default grouping,
//!   [`auto_pick_with`] including its QC exclusion, then [`integrate`]).
//! - **far**: 加入全球測站's PhaseNet picks (stations under 1000 km) as
//!   `service::far_picks::phasenet_pick` makes them, every station taken as
//!   an added one and its predicted P the 1-D P (a perfect common shift).
//!
//! A *clear arrival* is a station with data whose P (bundled Taiwan 1-D
//! model from the catalogue hypocentre) has a 1–8 Hz SNR of at least
//! [`CLEAR_SNR`] on the vertical. Recall is the share of clear arrivals
//! with a pick within [`MATCH_S`].
//!
//! `#[ignore]`: it needs the network (public FDSN only: EarthScope's
//! dataselect and station services) the first time; the records are cached
//! under `QN_LIVEPICK_DIR` (required). Run with
//!
//! ```text
//! QN_LIVEPICK_DIR=/some/scratch/dir cargo test -p qn-engine --lib \
//!     live_replay -- --ignored --nocapture
//! ```
//!
//! Out-of-network earthquakes (Ryukyu, Luzon Strait, Kyushu; M ≥ 4.5 at
//! 200–800 km from the nearest station with data) are scored on whether an
//! event is declared, its P and its location; the 2026-12-18 M 7.1 east of
//! Hokkaido is replayed through the live monitor's Japanese and Taiwanese
//! stations of that day (`Net::Japan`). `QN_LIVEPICK_OUTER=0` runs without
//! the out-of-network association (the models' far part left out);
//! `QN_LIVEPICK_OUTER_MINP`, `QN_LIVEPICK_OUTER_RMS` and
//! `QN_LIVEPICK_OUTER_MARGIN` try other P-site counts, RMS bounds and
//! likelihood margins. An event is an out-of-network earthquake's when at
//! least half (and three) of its P lie within 10 s of AK135 from the
//! catalogue hypocentre, wherever it was located. `QN_LIVEPICK_JUDGED=1`
//! prints the judged candidates, `2` also each event's arrivals and its P
//! against the catalogue hypocentre.
//!
//! `QN_LIVEPICK_VARIANTS` (comma list of variant names, default all) and
//! `QN_LIVEPICK_ONLY` (comma list of window ids) narrow a run;
//! `QN_LIVEPICK_LIVE=0`, `QN_LIVEPICK_DESK=0`, `QN_LIVEPICK_FAR=0` leave a
//! path out; `QN_LIVEPICK_VERTICAL=half` (every other station by code) or
//! `all` drops those stations' horizontals, making them vertical-only.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use qn_core::traveltime::{Source, TravelTimeModel};
use qn_core::{Epoch, Hypocenter, Nslc, Phase, Pick, Station, StationId, Trace, TraceBuffer, geo};
use qn_net::{DataRequest, FdsnClient, StationQuery};
use qn_picker::{PhaseNet, PhaseNetConfig, StreamState};
use qn_pipeline::autopick::{AutoPickConfig, PickControl, auto_pick_with};
use qn_pipeline::grouping::{GroupConfig, group_traces};
use qn_pipeline::models::{ModelChoice, ModelRegistry, ResolvedModel};
use qn_pipeline::realtime::{EventStatus, Monitor, MonitorConfig};
use qn_pipeline::stations::{StationIndex, receiver_of};
use qn_pipeline::workflow::AutoLocateConfig;
use qn_velocity::{BundledModel, Role};

use crate::auto::{AutoContext, AutoWindow, integrate};
use crate::monitor::{MonitorRuntime, MonitorSettings, cycle_traces, monitor_instruments};
use crate::workspace::Workspace;

/// A P with at least this 1–8 Hz SNR on the vertical is a clear arrival.
const CLEAR_SNR: f64 = 5.0;
/// … and an obvious one from this SNR.
const OBVIOUS_SNR: f64 = 10.0;
/// A pick this close to the predicted arrival is that arrival, s.
const MATCH_S: f64 = 3.0;
/// A located event this close to the catalogue's (time, epicentre) is it.
const EVENT_MATCH_S: f64 = 15.0;
const EVENT_MATCH_KM: f64 = 60.0;
/// The probe stream's thresholds: low enough to see what the real gates
/// drop.
const PROBE_THRESHOLD: f64 = 0.08;

const FDSN: &str = "https://service.earthscope.org";

/// The stations, as the EarthScope relay carries them (`NET`, `STA`,
/// `LOC`, channel pattern).
const STATIONS: &[(&str, &str, &str, &str)] = &[
    ("TW", "KMNB", "", "BH?"),
    ("TW", "NACB", "", "BH?"),
    ("TW", "SSLB", "", "BH?"),
    ("TW", "TPUB", "", "BH?"),
    ("TW", "TWGB", "", "BH?"),
    ("TW", "YHNB", "", "BH?"),
    ("TW", "YULB", "", "BH?"),
    ("TW", "TATO", "", "BH?"),
    ("TW", "CHGB", "", "BH?"),
    ("TW", "HGSD", "", "BH?"),
    ("TW", "LYUB", "", "BH?"),
    ("TW", "TDCB", "", "BH?"),
    ("TW", "WFSB", "", "BH?"),
    ("TW", "TWKB", "", "BH?"),
    ("TW", "PHUB", "", "BH?"),
    ("TW", "RLNB", "", "BH?"),
    ("TW", "MATB", "", "BH?"),
    ("IU", "TATO", "00", "BH?"),
    ("JP", "YOJ", "", "BH?"),
    ("PS", "ISG", "", "BH?"),
    ("JP", "JMJ2", "", "SH?"),
    ("JP", "JOW", "", "BH?"),
    ("JP", "JMZ", "", "BH?"),
];

/// The live monitor's Japanese and Taiwanese stations of 2026-12-18
/// (`qn-pipeline/tests/fixtures/teleseism_20261218/stations.csv`, without
/// the ExpTech stations), as EarthScope carries them.
const JAPAN_STATIONS: &[(&str, &str, &str, &str)] = &[
    ("JP", "JKA", "", "BH?"),
    ("JP", "JEM", "", "BH?"),
    ("IU", "YSS", "00", "BH?"),
    ("JP", "JEW", "", "BH?"),
    ("JP", "JTM", "", "BH?"),
    ("JP", "JMM", "", "BH?"),
    ("JP", "JSD", "", "BH?"),
    ("JP", "JYT", "", "BH?"),
    ("JP", "JHJ2", "", "BH?"),
    ("PS", "OGS", "", "BH?"),
    ("IU", "TATO", "00", "BH?"),
    ("TW", "YHNB", "", "BH?"),
    ("TW", "NACB", "", "BH?"),
    ("TW", "SSLB", "", "BH?"),
    ("TW", "YULB", "", "BH?"),
    ("TW", "TPUB", "", "BH?"),
    ("TW", "TWGB", "", "BH?"),
    ("TW", "KMNB", "", "BH?"),
];

/// Which stations a window is replayed through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Net {
    /// [`STATIONS`]: Taiwan and the southern Ryukyus.
    Taiwan,
    /// [`JAPAN_STATIONS`].
    Japan,
}

impl Net {
    fn stations(self) -> &'static [(&'static str, &'static str, &'static str, &'static str)] {
        match self {
            Net::Taiwan => STATIONS,
            Net::Japan => JAPAN_STATIONS,
        }
    }

    fn cache_name(self) -> &'static str {
        match self {
            Net::Taiwan => "stations.xml",
            Net::Japan => "stations_japan.xml",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    /// A catalogued earthquake: its hypocentre, magnitude.
    Event(Hypocenter, f64),
    /// A catalogued earthquake outside the stations' box.
    Outer(Hypocenter, f64),
    /// No catalogued earthquake near Taiwan: scored over `[t0, t1]`.
    Quiet,
}

#[derive(Clone, Copy, Debug)]
struct Window {
    id: &'static str,
    net: Net,
    /// Where the catalogue entry comes from.
    source: &'static str,
    kind: Kind,
    /// The data fetched.
    data: (Epoch, Epoch),
    /// The scored span (quiet hours) after the warm-up.
    scored: (Epoch, Epoch),
}

fn ymdhms(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: f64) -> Epoch {
    qn_core::time::from_ymdhms(y, mo, d, h, mi, s)
}

/// Catalogued Taiwan-area earthquakes (USGS ComCat, EMSC) of 2026-10–12
/// and three hours with none near Taiwan (nor an M ≥ 5 anywhere).
fn windows() -> Vec<Window> {
    let event = |id, source, t: Epoch, lat, lon, depth_km, mag| {
        let hypo = Hypocenter {
            time: t,
            lat,
            lon,
            depth_km,
        };
        Window {
            id,
            net: Net::Taiwan,
            source,
            kind: Kind::Event(hypo, mag),
            data: (t - 900.0, t + 420.0),
            scored: (t - 60.0, t + 240.0),
        }
    };
    let outer = |id, source, net, t: Epoch, lat, lon, depth_km, mag| Window {
        id,
        net,
        source,
        kind: Kind::Outer(
            Hypocenter {
                time: t,
                lat,
                lon,
                depth_km,
            },
            mag,
        ),
        data: (t - 900.0, t + 600.0),
        scored: (t - 60.0, t + 420.0),
    };
    let quiet = |id, t0: Epoch| Window {
        id,
        net: Net::Taiwan,
        source: "quiet",
        kind: Kind::Quiet,
        data: (t0 - 600.0, t0 + 3600.0),
        scored: (t0, t0 + 3600.0),
    };
    vec![
        event(
            "emsc20261106a",
            "EMSC ML3.7",
            ymdhms(2026, 11, 6, 4, 1, 14.13),
            24.0059,
            121.6315,
            19.6,
            3.7,
        ),
        event(
            "emsc20261115",
            "EMSC ML3.9",
            ymdhms(2026, 11, 15, 23, 47, 8.91),
            23.0465,
            120.2290,
            16.0,
            3.9,
        ),
        event(
            "emsc20261029",
            "EMSC ML3.9",
            ymdhms(2026, 10, 29, 6, 38, 47.7),
            23.19,
            120.74,
            5.0,
            3.9,
        ),
        event(
            "emsc20261109",
            "EMSC ML4.0",
            ymdhms(2026, 11, 9, 4, 21, 57.55),
            23.59,
            120.72,
            10.9,
            4.0,
        ),
        event(
            "emsc20261024",
            "EMSC ML4.0",
            ymdhms(2026, 10, 24, 1, 25, 57.8),
            23.18,
            120.74,
            5.0,
            4.0,
        ),
        event(
            "emsc20261013",
            "EMSC ML4.1",
            ymdhms(2026, 10, 13, 9, 30, 10.0),
            23.56,
            121.45,
            33.7,
            4.1,
        ),
        event(
            "us7000tva4",
            "USGS Mwr3.9",
            ymdhms(2026, 11, 3, 15, 22, 5.265),
            24.4266,
            121.86,
            15.3,
            3.9,
        ),
        event(
            "us7000twdk",
            "USGS mb4.1",
            ymdhms(2026, 11, 6, 0, 37, 40.93),
            22.6722,
            121.1628,
            10.0,
            4.1,
        ),
        event(
            "us6000uezb",
            "USGS mb4.4",
            ymdhms(2026, 12, 2, 4, 32, 18.484),
            24.4446,
            122.0069,
            10.0,
            4.4,
        ),
        event(
            "us7000tunq",
            "USGS Mww4.7",
            ymdhms(2026, 11, 1, 8, 20, 7.582),
            24.929,
            122.0497,
            122.1,
            4.7,
        ),
        event(
            "us6000udef",
            "USGS Mww5.3",
            ymdhms(2026, 11, 25, 8, 47, 16.359),
            21.8308,
            121.4702,
            10.0,
            5.3,
        ),
        quiet("quiet20261210n", ymdhms(2026, 12, 10, 18, 0, 0.0)),
        quiet("quiet20261211d", ymdhms(2026, 12, 11, 7, 0, 0.0)),
        quiet("quiet20261212d", ymdhms(2026, 12, 12, 4, 0, 0.0)),
        // Out of the network (USGS ComCat, retrieved 2026-12-20): M ≥ 4.5
        // at 200–800 km from the nearest station with data.
        outer(
            "us6000u4m9",
            "USGS mb4.7",
            Net::Taiwan,
            ymdhms(2026, 10, 24, 11, 48, 9.0),
            19.901,
            121.993,
            10.0,
            4.7,
        ),
        outer(
            "us7000tuv5",
            "USGS mb4.9",
            Net::Taiwan,
            ymdhms(2026, 11, 2, 8, 42, 45.0),
            19.702,
            121.340,
            35.0,
            4.9,
        ),
        outer(
            "us7000tuqy",
            "USGS mb4.6",
            Net::Taiwan,
            ymdhms(2026, 11, 1, 18, 42, 56.0),
            19.778,
            121.330,
            35.0,
            4.6,
        ),
        outer(
            "us6000u1zc",
            "USGS Mww5.0",
            Net::Taiwan,
            ymdhms(2026, 10, 13, 6, 1, 23.0),
            19.318,
            120.964,
            29.0,
            5.0,
        ),
        outer(
            "us7000tth4",
            "USGS Mww4.7",
            Net::Taiwan,
            ymdhms(2026, 10, 27, 16, 7, 53.0),
            18.250,
            119.827,
            10.0,
            4.7,
        ),
        outer(
            "us6000tyf0",
            "USGS mb4.7",
            Net::Taiwan,
            ymdhms(2026, 9, 29, 20, 45, 50.0),
            17.523,
            122.447,
            10.0,
            4.7,
        ),
        outer(
            "us7000tipl",
            "USGS Mww5.1",
            Net::Taiwan,
            ymdhms(2026, 9, 20, 7, 28, 22.0),
            28.444,
            129.327,
            69.0,
            5.1,
        ),
        outer(
            "us7000tj4y",
            "USGS Mww5.0",
            Net::Taiwan,
            ymdhms(2026, 9, 22, 10, 46, 21.0),
            28.990,
            128.908,
            10.0,
            5.0,
        ),
        outer(
            "us6000ufzl",
            "USGS mb4.6",
            Net::Taiwan,
            ymdhms(2026, 12, 5, 20, 28, 38.0),
            29.313,
            129.992,
            74.0,
            4.6,
        ),
        outer(
            "us7000th1q",
            "USGS Mww5.1",
            Net::Taiwan,
            ymdhms(2026, 9, 12, 20, 32, 57.0),
            29.337,
            130.384,
            35.0,
            5.1,
        ),
        outer(
            "us7000tz1n",
            "USGS Mww5.3",
            Net::Taiwan,
            ymdhms(2026, 11, 18, 17, 22, 23.0),
            32.302,
            130.460,
            10.0,
            5.3,
        ),
        outer(
            "us7000u727",
            "USGS Mww7.1",
            Net::Japan,
            ymdhms(2026, 12, 18, 12, 54, 45.853),
            44.0264,
            147.6085,
            79.7,
            7.1,
        ),
    ]
}

/// One configuration of the pickers and the associator.
#[derive(Clone, Debug)]
struct Variant {
    name: &'static str,
    pick: PhaseNetConfig,
    /// The associator's vote floor ([`qn_pipeline::assoc::AssocConfig::min_prob`]).
    min_prob: Option<f64>,
}

fn variants() -> Vec<Variant> {
    let with = |p: f64, s: f64, snr: f64| PhaseNetConfig {
        p_threshold: p,
        s_threshold: s,
        min_snr: snr,
        ..PhaseNetConfig::default()
    };
    let all = vec![
        Variant {
            name: "current",
            pick: PhaseNetConfig::default(),
            min_prob: None,
        },
        Variant {
            name: "old-0.5/0.4/snr2",
            pick: with(0.5, 0.4, 2.0),
            min_prob: Some(0.4),
        },
        Variant {
            name: "0.3/0.3/snr2",
            pick: with(0.3, 0.3, 2.0),
            min_prob: Some(0.3),
        },
        Variant {
            name: "0.25/0.25/snr2",
            pick: with(0.25, 0.25, 2.0),
            min_prob: Some(0.25),
        },
        Variant {
            name: "0.25/0.25/snr1.5",
            pick: with(0.25, 0.25, 1.5),
            min_prob: Some(0.25),
        },
        Variant {
            name: "0.2/0.2/snr2",
            pick: with(0.2, 0.2, 2.0),
            min_prob: Some(0.2),
        },
        Variant {
            name: "0.25/0.2/snr2",
            pick: with(0.25, 0.2, 2.0),
            min_prob: Some(0.2),
        },
        Variant {
            name: "0.2/0.2/snr1.5",
            pick: with(0.2, 0.2, 1.5),
            min_prob: Some(0.2),
        },
    ];
    match std::env::var("QN_LIVEPICK_VARIANTS") {
        Ok(list) => {
            let names: Vec<&str> = list.split(',').map(str::trim).collect();
            all.into_iter()
                .filter(|v| names.contains(&v.name))
                .collect()
        }
        Err(_) => all,
    }
}

// ------------------------------------------------------------- data

fn station_codes(net: Net) -> String {
    let mut s: Vec<&str> = net.stations().iter().map(|s| s.1).collect();
    s.sort();
    s.dedup();
    s.join(",")
}

/// The window's raw miniSEED, fetched once into `dir`.
fn records_of(dir: &Path, w: &Window) -> Vec<u8> {
    let path = dir.join(format!("{}.mseed", w.id));
    if let Ok(bytes) = std::fs::read(&path) {
        return bytes;
    }
    let client = FdsnClient::new(FDSN);
    let reqs: Vec<DataRequest> = w
        .net
        .stations()
        .iter()
        .map(|(n, s, l, c)| {
            DataRequest::new(
                n,
                s,
                if l.is_empty() { "--" } else { l },
                c,
                w.data.0,
                w.data.1,
            )
        })
        .collect();
    let bytes = client.dataselect_raw(&reqs).expect("dataselect");
    std::fs::write(&path, &bytes).expect("cache the records");
    bytes
}

/// The stations with their responses, fetched once into `dir`.
fn stations_of(dir: &Path, net: Net) -> Vec<Station> {
    let path = dir.join(net.cache_name());
    let xml = match std::fs::read_to_string(&path) {
        Ok(xml) => xml,
        Err(_) => {
            let client = FdsnClient::new(FDSN);
            let q = StationQuery {
                network: Some("TW,IU,JP,PS".into()),
                station: Some(station_codes(net)),
                channel: Some("BH?,SH?".into()),
                start: Some(ymdhms(2026, 9, 1, 0, 0, 0.0)),
                end: Some(ymdhms(2026, 12, 19, 0, 0, 0.0)),
                ..StationQuery::default()
            };
            let xml = client
                .responses_xml(&q)
                .expect("station service")
                .expect("stations");
            std::fs::write(&path, &xml).expect("cache the stations");
            xml
        }
    };
    let wanted: HashSet<(String, String)> = net
        .stations()
        .iter()
        .map(|(n, s, _, _)| (n.to_string(), s.to_string()))
        .collect();
    qn_net::parse_station_xml(&xml)
        .expect("StationXML")
        .into_iter()
        .filter(|s| wanted.contains(&(s.id.net.clone(), s.id.sta.clone())))
        .collect()
}

/// One live packet: a record and when it reaches the engine.
#[derive(Clone, Debug)]
struct Packet {
    arrival: Epoch,
    trace: Trace,
}

/// A deterministic number in `[0, 1)` from `key`.
fn unit_hash(key: &str, salt: u64) -> f64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ salt;
    for b in key.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// How the live feed misbehaves: the share of packets lost on the way
/// (the archive, which the desk reads, still has them), and the share
/// delivered late, out of order (20–150 s after their turn).
#[derive(Clone, Copy, Debug, Default)]
struct Impair {
    drop: f64,
    late: f64,
}

impl Impair {
    fn from_env() -> Self {
        let mut out = Self::default();
        if let Ok(spec) = std::env::var("QN_LIVEPICK_IMPAIR") {
            for part in spec.split(',') {
                if let Some((k, v)) = part.split_once(':') {
                    let v: f64 = v.trim().parse().unwrap_or(0.0);
                    match k.trim() {
                        "drop" => out.drop = v,
                        "late" => out.late = v,
                        _ => {}
                    }
                }
            }
        }
        out
    }
}

/// The records as packets: each channel's base latency drawn from
/// `latency` (s), each packet up to 3 s more, in order per channel
/// (but for `impair`'s lost and late ones).
fn packets(raw: &[u8], latency: (f64, f64), impair: Impair) -> Vec<Packet> {
    let mut by_channel: BTreeMap<Nslc, Vec<Trace>> = BTreeMap::new();
    for rec in qn_mseed::records(raw).flatten() {
        if let Some(t) = rec.to_trace()
            && !t.data.is_empty()
        {
            by_channel.entry(t.nslc.clone()).or_default().push(t);
        }
    }
    let mut out = Vec::new();
    for (nslc, mut traces) in by_channel {
        traces.sort_by(|a, b| a.start.total_cmp(&b.start));
        let key = nslc.to_string();
        let base = latency.0 + (latency.1 - latency.0) * unit_hash(&key, 1);
        let mut last = f64::NEG_INFINITY;
        for t in traces {
            let tag = format!("{key}{}", t.start);
            if unit_hash(&tag, 3) < impair.drop {
                continue;
            }
            let jitter = 3.0 * unit_hash(&tag, 2);
            let arrival = (t.end_exclusive() + base + jitter).max(last);
            last = arrival;
            let extra = if unit_hash(&tag, 4) < impair.late {
                20.0 + 130.0 * unit_hash(&tag, 5)
            } else {
                0.0
            };
            out.push(Packet {
                arrival: arrival + extra,
                trace: t,
            });
        }
    }
    out.sort_by(|a, b| a.arrival.total_cmp(&b.arrival));
    out
}

fn merged(raw: &[u8]) -> Vec<Trace> {
    qn_mseed::read_traces(raw).unwrap_or_default()
}

// ------------------------------------------------------------- arrivals

/// The 1–8 Hz RMS ratio of `[t + δ, t + δ + 3 s]` over `[t − 14, t − 4]`,
/// the largest for δ in ±1.5 s, over `traces` (several channels: mean
/// squares summed). `None` without gap-free data there.
fn arrival_snr(traces: &[&Trace], t: Epoch, noise: (f64, f64)) -> Option<f64> {
    let (mut sig_best, mut nse) = (Vec::new(), 0.0);
    for tr in traces {
        let seg = tr.slice(t - 40.0, t + 8.0)?;
        if seg.data.iter().any(|v| !v.is_finite()) || seg.data.len() < 10 {
            return None;
        }
        let rate = seg.rate;
        let hi = 8.0f64.min(0.45 * rate);
        let sos = qn_dsp::butter(4, qn_dsp::Band::Bandpass(1.0, hi), rate).ok()?;
        let mut x: Vec<f64> = seg.data.iter().map(|&v| f64::from(v)).collect();
        qn_dsp::demean(&mut x);
        qn_dsp::sosfilt_steady(&sos, &mut x);
        let ms = |a: Epoch, b: Epoch| -> Option<f64> {
            let i0 = ((a - seg.start) * rate).round();
            let i1 = ((b - seg.start) * rate).round();
            if i0 < 0.0 || i1 as usize > x.len() || i1 <= i0 {
                return None;
            }
            let (i0, i1) = (i0 as usize, i1 as usize);
            Some(x[i0..i1].iter().map(|v| v * v).sum::<f64>() / (i1 - i0) as f64)
        };
        nse += ms(t + noise.0, t + noise.1)?;
        let mut sig = Vec::new();
        for k in -6..=6 {
            let d = f64::from(k) * 0.25;
            sig.push(ms(t + d, t + d + 3.0)?);
        }
        if sig_best.is_empty() {
            sig_best = sig;
        } else {
            for (a, b) in sig_best.iter_mut().zip(sig) {
                *a += b;
            }
        }
    }
    let best = sig_best.into_iter().fold(0.0, f64::max);
    (nse > 0.0).then(|| (best / nse).sqrt())
}

/// One station's arrival of a catalogued event.
#[derive(Clone, Debug)]
struct Arrival {
    station: StationId,
    km: f64,
    tp: Epoch,
    ts: Epoch,
    snr_p: Option<f64>,
    snr_s: Option<f64>,
}

fn arrivals(
    hypo: &Hypocenter,
    index: &StationIndex,
    traces: &[Trace],
    model: &dyn TravelTimeModel,
) -> Vec<Arrival> {
    let src = Source {
        lat: hypo.lat,
        lon: hypo.lon,
        depth_km: hypo.depth_km,
    };
    let mut out = Vec::new();
    for st in index.stations() {
        let chans: Vec<&Trace> = traces
            .iter()
            .filter(|t| t.nslc.station_id() == st.id)
            .collect();
        if chans.is_empty() {
            continue;
        }
        let rcv = receiver_of(st);
        let Some(tp) = model
            .travel_time(Phase::P, &src, &rcv)
            .map(|t| hypo.time + t.time)
        else {
            continue;
        };
        let ts = model
            .travel_time(Phase::S, &src, &rcv)
            .map_or(f64::NAN, |t| hypo.time + t.time);
        let z: Vec<&Trace> = chans
            .iter()
            .copied()
            .filter(|t| t.nslc.is_vertical() && t.start <= tp - 40.0 && t.end() >= tp + 8.0)
            .collect();
        let h: Vec<&Trace> = chans
            .iter()
            .copied()
            .filter(|t| !t.nslc.is_vertical() && t.start <= ts - 40.0 && t.end() >= ts + 8.0)
            .collect();
        let snr_p = z.first().and_then(|t| arrival_snr(&[t], tp, (-14.0, -4.0)));
        // S against the P coda just before it, when S−P leaves room.
        let snr_s = (ts - tp > 7.0 && h.len() == 2)
            .then(|| arrival_snr(&h, ts, (-6.0, -2.5)))
            .flatten();
        out.push(Arrival {
            station: st.id.clone(),
            km: geo::distance_km(hypo.lat, hypo.lon, st.lat, st.lon),
            tp,
            ts,
            snr_p,
            snr_s,
        });
    }
    out.sort_by(|a, b| a.km.total_cmp(&b.km));
    out
}

fn nearest<'a>(
    picks: impl Iterator<Item = &'a Pick>,
    station: &StationId,
    phase: Phase,
    t: Epoch,
) -> Option<&'a Pick> {
    picks
        .filter(|p| {
            p.phase == phase && &p.nslc.station_id() == station && (p.time - t).abs() <= MATCH_S
        })
        .min_by(|a, b| (a.time - t).abs().total_cmp(&(b.time - t).abs()))
}

// ------------------------------------------------------------- live

/// What the live chain did over one window.
#[derive(Default)]
struct LiveRun {
    /// Every pick the pool ever held (the last version of each).
    picks: Vec<Pick>,
    /// When each pool pick was first there (monitor clock).
    first_seen: HashMap<(Nslc, Phase, i64), Epoch>,
    /// The probe stream's candidates (gates off).
    probe: Vec<Pick>,
    /// Each instrument's committed spans (probe).
    committed: HashMap<StationId, Vec<(Epoch, Epoch)>>,
    /// Stations the monitor streamed at least once.
    live: HashSet<StationId>,
    /// Each station's holes in the live buffers at the end (data that never
    /// came), any component.
    lost: HashMap<StationId, Vec<(Epoch, Epoch)>>,
    /// Instrument-cycles the waveform QC left out.
    qc_excluded: usize,
    events: Vec<qn_pipeline::realtime::AutoEvent>,
    cycles: usize,
    triggered_cycles: usize,
    /// Wall-clock seconds in `Monitor::step`, and the windows run.
    step_s: f64,
    windows_run: usize,
}

fn key_of(p: &Pick) -> (Nslc, Phase, i64) {
    (p.nslc.clone(), p.phase, (p.time * 1000.0).round() as i64)
}

#[allow(clippy::too_many_arguments)]
fn run_live(
    w: &Window,
    packets: &[Packet],
    stations: &[Station],
    model: &ResolvedModel,
    variant: &Variant,
) -> LiveRun {
    let settings = MonitorSettings::default();
    let mut cfg: MonitorConfig = crate::monitor::monitor_config(&settings);
    cfg.magnitude = None;
    if let Some(p) = variant.min_prob {
        cfg.locate.assoc.min_prob = p;
    }
    tune_locate(&mut cfg.locate);
    let group_cfg = cfg.group.clone();
    let mut monitor = Monitor::new(cfg).expect("monitor config");
    monitor.set_global_travel_times(crate::assets::global_travel_times(BundledModel::with_role(
        Role::Teleseism,
    )));
    let picker = PhaseNet::from_onnx_bytes(crate::assets::PHASENET_ONNX, variant.pick.clone())
        .expect("PhaseNet");
    let probe_picker = PhaseNet::from_onnx_bytes(
        crate::assets::PHASENET_ONNX,
        PhaseNetConfig {
            p_threshold: PROBE_THRESHOLD,
            s_threshold: PROBE_THRESHOLD,
            min_snr: 0.0,
            s_near_p_s: 0.0,
            ..variant.pick.clone()
        },
    )
    .expect("probe PhaseNet");
    let index = StationIndex::new(stations.to_vec());
    let mut streams: Vec<Nslc> = packets.iter().map(|p| p.trace.nslc.clone()).collect();
    streams.sort();
    streams.dedup();
    let instruments = monitor_instruments(&streams, &settings);
    let mut rt = MonitorRuntime::new();
    rt.running = true;
    let mut buffers: HashMap<Nslc, TraceBuffer> = HashMap::new();
    let mut run = LiveRun::default();
    let mut pool: BTreeMap<(Nslc, Phase, i64), Pick> = BTreeMap::new();
    let mut probe: BTreeMap<(Nslc, Phase, i64), Pick> = BTreeMap::new();
    let mut probe_states: HashMap<String, StreamState> = HashMap::new();
    // Start once the backfill would hold the window: everything that has
    // arrived by then is in.
    let start = w.data.0 + settings.window_s + 60.0;
    let end = packets.last().map_or(w.data.1, |p| p.arrival) + 30.0;
    let mut next = 0;
    let mut now = start;
    let mut warmed = false;
    while now <= end {
        while next < packets.len() && packets[next].arrival <= now {
            let p = &packets[next];
            buffers
                .entry(p.trace.nslc.clone())
                .or_insert_with(|| TraceBuffer::new(None))
                .insert_dedup(p.trace.clone());
            if warmed {
                rt.observe_live(&p.trace, p.arrival);
            }
            next += 1;
        }
        if !warmed {
            rt.sta.warm_up(&instruments, now, |n| buffers.get(n));
            warmed = true;
        }
        if rt.live_due(now) {
            let triggered = rt.next_periodic_at.is_some_and(|t| now < t);
            let traces = cycle_traces(&instruments, now, settings.window_s, |n| buffers.get(n));
            if rt.sta_due_at.is_none_or(|t| now >= t) {
                rt.sta_pending = false;
                rt.sta_due_at = None;
            }
            let t0 = std::time::Instant::now();
            let report = monitor
                .step(now, &traces, &index, &picker, model)
                .expect("monitor step");
            run.step_s += t0.elapsed().as_secs_f64();
            run.cycles += 1;
            run.triggered_cycles += usize::from(triggered);
            if std::env::var("QN_LIVEPICK_JUDGED").is_ok_and(|v| v == "1" || v == "2") {
                let mut shown = HashSet::new();
                for j in report
                    .judged
                    .iter()
                    .filter(|j| j.outer.is_some() || j.accepted)
                {
                    let line = j.summary();
                    if shown.insert(line.clone()) {
                        eprintln!("  [live judged {} @{}] {line}", w.id, fmt_t(now));
                        print_arrivals(&j.origin);
                    }
                }
                for r in &report.teleseismic_rejected {
                    eprintln!("  [live tele-rejected {} @{}] {r:?}", w.id, fmt_t(now));
                }
                for d in report.new_teleseisms.iter() {
                    if let Some(t) = report.teleseisms.iter().find(|t| t.id == *d) {
                        eprintln!(
                            "  [live teleseism {} @{}] {} {:.2}N {:.2}E {:.0} km, {} stations",
                            w.id,
                            fmt_t(now),
                            fmt_t(t.origin_time),
                            t.lat,
                            t.lon,
                            t.depth_km,
                            t.stations.len()
                        );
                    }
                }
            }
            for p in monitor.pool().picks() {
                pool.insert(key_of(p), p.clone());
                run.first_seen.entry(key_of(p)).or_insert(now);
            }
            // The probe: the same instruments and grid, the gates off.
            let insts = group_traces(&traces, None, &group_cfg).unwrap_or_default();
            let mut seen = HashSet::new();
            let mut kept = HashMap::new();
            for inst in &insts {
                let key = format!("{}.{}.{}", inst.station, inst.location, inst.band);
                if !seen.insert(key.clone()) {
                    continue;
                }
                run.live.insert(inst.station.clone());
                if qn_pipeline::qc::check_instrument_qc(inst).is_some_and(|i| i.excludes_picks()) {
                    run.qc_excluded += 1;
                }
                let mut state = probe_states.remove(&key).unwrap_or_default();
                if let Ok(out) =
                    probe_picker.pick_stream(&mut state, &inst.components, &|| {}, &|_| {})
                {
                    run.windows_run += out.windows;
                    for p in out.picks {
                        probe.insert(key_of(&p), p);
                    }
                    if let Some(span) = out.committed {
                        run.committed
                            .entry(inst.station.clone())
                            .or_default()
                            .push(span);
                    }
                }
                kept.insert(key, state);
            }
            probe_states = kept;
            let _ = report;
            rt.note_live_finished(now);
        }
        now += 0.5;
    }
    for (nslc, buf) in &buffers {
        let segs = buf.segments();
        for pair in segs.windows(2) {
            let (a, b) = (pair[0].end_exclusive(), pair[1].start);
            if b - a > 0.5 / pair[0].rate {
                run.lost.entry(nslc.station_id()).or_default().push((a, b));
            }
        }
    }
    run.picks = pool.into_values().collect();
    run.probe = probe.into_values().collect();
    run.events = monitor.events().to_vec();
    run
}

/// `QN_LIVEPICK_TOLP` / `QN_LIVEPICK_TOLFRAC`: the rescan tolerance's P
/// half-width at zero travel time and its growth with travel time, for
/// trying other values (live and desk alike).
fn tune_locate(locate: &mut AutoLocateConfig) {
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<f64>().ok());
    if let Some(v) = env("QN_LIVEPICK_TOLP") {
        locate.rescan.tol_p = v;
    }
    if let Some(v) = env("QN_LIVEPICK_TOLFRAC") {
        locate.rescan.frac = v;
    }
    // The out-of-network evidence: P sites (candidate and event alike),
    // the residual RMS bound and the likelihood margin.
    if let Some(v) = env("QN_LIVEPICK_OUTER_MINP") {
        let n = v as usize;
        locate.outer.min_p = n;
        locate.outer.min_sta = n;
        locate.outer.min_picks = n;
        locate.outer_judge.min_p = n;
    }
    if let Some(v) = env("QN_LIVEPICK_OUTER_RMS") {
        locate.outer_judge.max_rms_s = v;
    }
    if let Some(v) = env("QN_LIVEPICK_OUTER_MARGIN") {
        locate.outer_judge.llr_margin = v;
    }
}

// ------------------------------------------------------------- desk

struct DeskRun {
    picks: Vec<Pick>,
    /// Each created event: its picks and origin.
    events: Vec<qn_core::Event>,
    qc_excluded: Vec<String>,
}

fn run_desk(
    w: &Window,
    traces: &[Trace],
    stations: &[Station],
    model: &ResolvedModel,
    variant: &Variant,
) -> DeskRun {
    let picker = PhaseNet::from_onnx_bytes(crate::assets::PHASENET_ONNX, variant.pick.clone())
        .expect("PhaseNet");
    let (t0, t1) = w.data;
    let instruments = group_traces(traces, Some((t0, t1)), &GroupConfig::default()).expect("group");
    let picked = auto_pick_with(
        &picker,
        &instruments,
        &AutoPickConfig::default(),
        &PickControl::default(),
    );
    let qc_excluded = picked
        .stations
        .iter()
        .filter_map(|s| s.error.as_ref().map(|e| format!("{} {e}", s.station)))
        .collect();
    let index = StationIndex::new(stations.to_vec());
    let mut locate = AutoLocateConfig::default();
    if let Some(p) = variant.min_prob {
        locate.assoc.min_prob = p;
    }
    tune_locate(&mut locate);
    let mut channels: Vec<Nslc> = traces.iter().map(|t| t.nslc.clone()).collect();
    channels.sort();
    channels.dedup();
    let ctx = AutoContext {
        stations: &index,
        model,
        traces,
        locate: &locate,
        magnitude: None,
        gf_store: None,
        cancel: None,
    };
    let mut ws = Workspace::new();
    let window = AutoWindow { t0, t1, channels };
    let all = picked.picks.clone();
    let summary = integrate(&mut ws, picked.picks, &window, &ctx, &mut |_, _, _| {})
        .expect("integrate")
        .expect("not cancelled");
    let events = summary
        .created
        .iter()
        .filter_map(|id| ws.core_event(id))
        .collect();
    DeskRun {
        picks: all,
        events,
        qc_excluded,
    }
}

/// `service::far_picks`: PhaseNet reads ±60 s of the vertical round the
/// predicted P and keeps its most probable P within ±20 s.
const FAR_HALF_S: f64 = 60.0;
const FAR_ACCEPT_S: f64 = 20.0;

/// 加入全球測站's PhaseNet pick at every station under 1000 km with data
/// (as `far_picks::phasenet_pick`: QC first, Z alone): (clear P, clear P
/// picked within [`MATCH_S`], picks off the arrival or at stations
/// without a clear P).
fn run_far(traces: &[Trace], arr: &[Arrival], variant: &Variant) -> (usize, usize, usize) {
    let picker = PhaseNet::from_onnx_bytes(crate::assets::PHASENET_ONNX, variant.pick.clone())
        .expect("PhaseNet");
    let (mut clear, mut hit, mut wrong) = (0, 0, 0);
    for a in arr.iter().filter(|a| a.km < 1000.0) {
        let Some(z) = traces
            .iter()
            .filter(|t| {
                t.nslc.station_id() == a.station && t.nslc.component().eq_ignore_ascii_case(&'Z')
            })
            .filter(|t| t.start <= a.tp && t.end_exclusive() > a.tp)
            .max_by_key(|t| t.data.len())
        else {
            continue;
        };
        let is_clear = a.snr_p.is_some_and(|s| s >= CLEAR_SNR);
        clear += usize::from(is_clear);
        let Some(record) = z.slice(a.tp - FAR_HALF_S, a.tp + FAR_HALF_S) else {
            continue;
        };
        if qn_pipeline::qc::check_trace_qc(&record).is_some_and(|i| i.excludes_picks()) {
            continue;
        }
        let Ok(out) = picker.run(&qn_picker::ThreeComponent::vertical_only(record)) else {
            continue;
        };
        let best = out
            .picks
            .into_iter()
            .filter(|p| p.phase == Phase::P && (p.time - a.tp).abs() <= FAR_ACCEPT_S)
            .max_by(|x, y| {
                x.probability
                    .unwrap_or(0.0)
                    .total_cmp(&y.probability.unwrap_or(0.0))
            });
        match best {
            Some(p) if is_clear && (p.time - a.tp).abs() <= MATCH_S => hit += 1,
            Some(_) => wrong += 1,
            None => {}
        }
    }
    (clear, hit, wrong)
}

/// Why each clear P that was picked is not in the event that matches the
/// catalogue's: the rules of [`associate_and_judge`]'s pick choice
/// ([`choose_pick`]: within tolP of the event's predicted P, largest
/// evidence `ℓt + ℓa`, only if > 0), applied at the event's final origin
/// with the window's evidence; and, live, when the pick reached the pool
/// against when the event last changed. One line each.
#[allow(clippy::too_many_arguments)]
fn explain_not_taken(
    label: &str,
    w: &Window,
    hypo: &Hypocenter,
    arrivals: &[Arrival],
    picks: &[Pick],
    events: &[(qn_core::Event, Option<Epoch>)],
    first_seen: Option<&HashMap<(Nslc, Phase, i64), Epoch>>,
    traces: &[Trace],
    index: &StationIndex,
    model: &ResolvedModel,
    locate: &AutoLocateConfig,
) {
    use qn_pipeline::likelihood::{
        Candidate, EvidenceSource, ModelTravelTimes, Prior, TermKind, choose_pick, score,
    };
    let Some(e) = matching(hypo, events.iter().map(|(e, _)| e)) else {
        return;
    };
    let updated = events
        .iter()
        .find(|(x, _)| x.id == e.id)
        .and_then(|(_, t)| *t);
    let Some(o) = e.origin.as_ref() else {
        return;
    };
    let lcfg = locate.likelihood_config();
    let mut all: Vec<Pick> = e.picks.clone();
    for p in picks {
        if !all.iter().any(|q| key_of(q) == key_of(p)) {
            all.push(p.clone());
        }
    }
    let own: Vec<usize> = (0..e.picks.len()).collect();
    let span = w.data.1 - w.data.0;
    let source = EvidenceSource::from_traces(traces, index, o.hypo.time, &all, span, span, &lcfg);
    let ev = source.evidence(&all);
    let tm: &dyn TravelTimeModel = model.model.as_ref();
    let tt = ModelTravelTimes {
        model: tm,
        stations: index,
    };
    let prior = Prior::from_assoc(&locate.assoc, span.min(lcfg.occam_span_s));
    let cand = Candidate::from_origin(o, own.clone());
    let base = score(&cand, &all, &ev, &tt, &prior, &lcfg);
    for a in arrivals
        .iter()
        .filter(|a| a.snr_p.is_some_and(|s| s >= CLEAR_SNR))
    {
        let Some(p) = nearest(picks.iter(), &a.station, Phase::P, a.tp) else {
            continue;
        };
        if e.picks.iter().any(|q| {
            q.phase == Phase::P
                && q.nslc.station_id() == a.station
                && (q.time - a.tp).abs() <= MATCH_S
        }) {
            continue;
        }
        let Some(i) = all.iter().position(|q| key_of(q) == key_of(p)) else {
            continue;
        };
        let own_p = e
            .picks
            .iter()
            .find(|q| q.phase == Phase::P && q.nslc.station_id() == a.station)
            .map(|q| format!("{:+.2}", q.time - p.time));
        let elsewhere = events
            .iter()
            .find(|(x, _)| x.id != e.id && x.picks.iter().any(|q| key_of(q) == key_of(p)))
            .map(|(x, _)| x.id.clone());
        let pred = index.get(&a.station).and_then(|st| {
            let src = Source {
                lat: o.hypo.lat,
                lon: o.hypo.lon,
                depth_km: o.hypo.depth_km,
            };
            tm.travel_time(Phase::P, &src, &receiver_of(st))
                .map(|t| t.time)
        });
        let (r, tol, sigma) = pred.map_or((f64::NAN, f64::NAN, f64::NAN), |tt_p| {
            (
                p.time - (o.hypo.time + tt_p),
                lcfg.tolerance(Phase::P, tt_p),
                lcfg.sigma(Phase::P, tt_p),
            )
        });
        let chosen = choose_pick(&a.station, Phase::P, &all, &[i], &cand, &ev, &tt, &lcfg);
        let mut with = own.clone();
        with.push(i);
        let s_with = score(
            &Candidate::from_origin(o, with),
            &all,
            &ev,
            &tt,
            &prior,
            &lcfg,
        );
        let terms = |sc: &qn_pipeline::likelihood::Score| {
            sc.per_station
                .iter()
                .find(|t| t.station == a.station)
                .map(|t| match &t.kind {
                    TermKind::Triggered { time, amp, .. } => {
                        format!(
                            "time {time:+.2} amp {}",
                            amp.map_or("-".into(), |v| format!("{v:+.2}"))
                        )
                    }
                    TermKind::Silent { pdet } => format!("silent pdet {pdet:?}"),
                    TermKind::NotCounted(n) => format!("not counted {n:?}"),
                })
                .unwrap_or_else(|| "-".into())
        };
        let seen = first_seen.and_then(|f| f.get(&key_of(p))).map(|t| {
            format!(
                ", in the pool at {}, event last changed {}",
                fmt_t(*t),
                updated.map_or("-".into(), fmt_t)
            )
        });
        eprintln!(
            "    WHY [{label}] {} {}: P {:+.2} s from 1-D (prob {:.2}, snr {:.1}); event P there {:?}; in event {:?}; r {r:+.2} s vs tolP {tol:.2} (σP {sigma:.2}); choose_pick {}; with it {} (now {}), ΔLLR {:+.2}{}",
            w.id,
            a.station,
            p.time - a.tp,
            p.probability.unwrap_or(0.0),
            p.snr.unwrap_or(0.0),
            own_p,
            elsewhere,
            if chosen.is_some() {
                "takes it"
            } else {
                "refuses"
            },
            terms(&s_with),
            terms(&base),
            s_with.llr - base.llr,
            seen.unwrap_or_default()
        );
    }
}

// ------------------------------------------------------------- scoring

#[derive(Clone, Debug, Default)]
struct Tally {
    clear: usize,
    clear_picked: usize,
    obvious: usize,
    obvious_picked: usize,
    clear_associated: usize,
    s_clear: usize,
    s_picked: usize,
    gates: BTreeMap<&'static str, usize>,
    events: usize,
    declared: usize,
    declared_m3: usize,
    events_m3: usize,
    loc_err_km: Vec<f64>,
    dt_err_s: Vec<f64>,
    other_events: usize,
    quiet_hours: f64,
    quiet_station_hours: f64,
    quiet_picks: usize,
    quiet_events: usize,
    quiet_withdrawn: usize,
    cycles: usize,
    step_s: f64,
    windows_run: usize,
}

/// The probe's candidates, committed spans, streamed stations and the
/// live data's holes.
type Probe<'a> = (
    &'a [Pick],
    &'a HashMap<StationId, Vec<(Epoch, Epoch)>>,
    &'a HashSet<StationId>,
    &'a HashMap<StationId, Vec<(Epoch, Epoch)>>,
);

fn in_spans(spans: Option<&Vec<(Epoch, Epoch)>>, t: Epoch) -> bool {
    spans.is_some_and(|s| s.iter().any(|&(a, b)| t >= a && t < b))
}

fn fmt_t(t: Epoch) -> String {
    qn_core::time::format(t, "%m-%d %H:%M:%S")
}

/// The event matching the catalogue's, of `events` (time, epicentre).
fn matching<'a>(
    hypo: &Hypocenter,
    events: impl Iterator<Item = &'a qn_core::Event>,
) -> Option<&'a qn_core::Event> {
    events
        .filter_map(|e| e.origin.as_ref().map(|o| (e, o.hypo)))
        .filter(|(_, h)| {
            (h.time - hypo.time).abs() <= EVENT_MATCH_S
                && geo::distance_km(h.lat, h.lon, hypo.lat, hypo.lon) <= EVENT_MATCH_KM
        })
        .min_by(|a, b| {
            (a.1.time - hypo.time)
                .abs()
                .total_cmp(&(b.1.time - hypo.time).abs())
        })
        .map(|(e, _)| e)
}

#[allow(clippy::too_many_arguments)]
fn score_event(
    label: &str,
    w: &Window,
    hypo: &Hypocenter,
    mag: f64,
    arrivals: &[Arrival],
    picks: &[Pick],
    probe: Option<Probe<'_>>,
    events: &[qn_core::Event],
    pick: &PhaseNetConfig,
    tally: &mut Tally,
    verbose: bool,
) {
    let matched = matching(hypo, events.iter());
    tally.events += 1;
    if mag >= 3.0 {
        tally.events_m3 += 1;
    }
    let mut lines = Vec::new();
    for a in arrivals {
        let snr = a.snr_p.unwrap_or(0.0);
        let p = nearest(picks.iter(), &a.station, Phase::P, a.tp);
        let s = nearest(picks.iter(), &a.station, Phase::S, a.ts);
        // In the event: it holds a P of the station within MATCH_S of the
        // 1-D P (one P per station: a second trigger on the same arrival
        // stays free).
        let assoc = p.is_some()
            && matched.is_some_and(|e| {
                e.picks.iter().any(|q| {
                    q.phase == Phase::P
                        && q.nslc.station_id() == a.station
                        && (q.time - a.tp).abs() <= MATCH_S
                })
            });
        let mut why = "";
        if snr >= CLEAR_SNR {
            tally.clear += 1;
            if snr >= OBVIOUS_SNR {
                tally.obvious += 1;
            }
            if p.is_some() {
                tally.clear_picked += 1;
                if snr >= OBVIOUS_SNR {
                    tally.obvious_picked += 1;
                }
                if assoc {
                    tally.clear_associated += 1;
                } else {
                    why = if matched.is_some() {
                        "not taken"
                    } else {
                        "no event"
                    };
                    *tally.gates.entry(why).or_default() += 1;
                    why = "";
                }
            } else {
                why = match probe {
                    Some((cands, committed, live, lost)) => {
                        let lost_here = lost.get(&a.station).is_some_and(|g| {
                            g.iter().any(|&(x, y)| y > a.tp - 12.0 && x < a.tp + 5.0)
                        });
                        if !live.contains(&a.station) {
                            "not live"
                        } else if let Some(c) = nearest(cands.iter(), &a.station, Phase::P, a.tp) {
                            let prob = f64::from(c.probability.unwrap_or(0.0));
                            let snr_c = c.snr.map_or(0.0, f64::from);
                            if prob < pick.p_threshold {
                                "below threshold"
                            } else if pick.min_snr > 0.0 && snr_c < pick.min_snr {
                                "SNR gate"
                            } else {
                                "S-near-P/other"
                            }
                        } else if lost_here {
                            "data never came"
                        } else if !in_spans(committed.get(&a.station), a.tp) {
                            "not covered"
                        } else {
                            "prob<0.08"
                        }
                    }
                    None => "desk: none",
                };
                *tally.gates.entry(why).or_default() += 1;
            }
        }
        if a.snr_s.is_some_and(|v| v >= 3.0) {
            tally.s_clear += 1;
            if s.is_some() {
                tally.s_picked += 1;
            }
        }
        if verbose {
            let cand = probe
                .and_then(|(c, _, _, _)| nearest(c.iter(), &a.station, Phase::P, a.tp))
                .map_or(String::from("-"), |c| {
                    format!(
                        "{:.2}/{:.1}",
                        c.probability.unwrap_or(0.0),
                        c.snr.unwrap_or(0.0)
                    )
                });
            lines.push(format!(
                "    {:<9} {:6.1} km snrP {:6.1} snrS {:5.1} | P {} S {} {} cand {} {}",
                a.station.to_string(),
                a.km,
                snr,
                a.snr_s.unwrap_or(f64::NAN),
                p.map_or(String::from("--"), |p| format!(
                    "{:+.2}({:.2})",
                    p.time - a.tp,
                    p.probability.unwrap_or(0.0)
                )),
                s.map_or(String::from("--"), |p| format!(
                    "{:+.2}({:.2})",
                    p.time - a.ts,
                    p.probability.unwrap_or(0.0)
                )),
                if assoc { "A" } else { " " },
                cand,
                why
            ));
        }
    }
    let loc = matched.and_then(|e| e.origin.as_ref()).map(|o| {
        let km = geo::distance_km(o.hypo.lat, o.hypo.lon, hypo.lat, hypo.lon);
        (km, o.hypo.time - hypo.time, o.hypo.depth_km, e_llr(matched))
    });
    if let Some((km, dt, _, _)) = loc {
        tally.declared += 1;
        if mag >= 3.0 {
            tally.declared_m3 += 1;
        }
        tally.loc_err_km.push(km);
        tally.dt_err_s.push(dt);
    }
    tally.other_events += events.len() - usize::from(matched.is_some());
    eprintln!(
        "  [{label}] {} {} M{mag:.1}: {} | {} picks in window",
        w.id,
        w.source,
        match loc {
            Some((km, dt, z, llr)) => format!(
                "declared {km:.1} km off, dt {dt:+.2} s, depth {z:.1} (cat {:.1}), {} picks, LLR {llr:.1}",
                hypo.depth_km,
                matched.map_or(0, |e| e.picks.len())
            ),
            None => "NOT declared".into(),
        },
        picks
            .iter()
            .filter(|p| p.time >= w.scored.0 && p.time <= w.scored.1)
            .count()
    );
    for l in lines {
        eprintln!("{l}");
    }
    for e in events
        .iter()
        .filter(|e| !std::ptr::eq(*e, matched.map_or(std::ptr::null(), |m| m as *const _)))
    {
        if let Some(o) = &e.origin {
            eprintln!(
                "    other event {} {:.3}N {:.3}E {:.1} km, {} picks, LLR {:.1}",
                fmt_t(o.hypo.time),
                o.hypo.lat,
                o.hypo.lon,
                o.hypo.depth_km,
                e.picks.len(),
                e.detection.as_ref().map_or(f64::NAN, |d| d.llr)
            );
        }
    }
}

fn e_llr(e: Option<&qn_core::Event>) -> f64 {
    e.and_then(|e| e.detection.as_ref())
        .map_or(f64::NAN, |d| d.llr)
}

/// What a quiet-hour event's own predicted P look like on the waveforms:
/// how many stations within 300 km show an arrival (SNR ≥ 3) there, picked
/// or not. A real earthquake shows up beyond its picks; an alignment of
/// noise picks does not.
struct Verify<'a> {
    index: &'a StationIndex,
    traces: &'a [Trace],
    model: &'a dyn TravelTimeModel,
}

impl Verify<'_> {
    fn coherent(&self, hypo: &Hypocenter, picked: &HashSet<StationId>) -> String {
        let arr = arrivals(hypo, self.index, self.traces, self.model);
        let near: Vec<&Arrival> = arr.iter().filter(|a| a.km <= 300.0).collect();
        let lit: Vec<String> = near
            .iter()
            .filter(|a| a.snr_p.is_some_and(|s| s >= 3.0))
            .map(|a| {
                format!(
                    "{}{}",
                    a.station.sta,
                    if picked.contains(&a.station) { "" } else { "*" }
                )
            })
            .collect();
        let unpicked_lit = lit.iter().filter(|s| s.ends_with('*')).count();
        format!(
            "coherent P at {}/{} stations ≤300 km ({unpicked_lit} not picked): {}",
            lit.len(),
            near.len(),
            lit.join(" ")
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn score_quiet(
    label: &str,
    w: &Window,
    picks: &[Pick],
    events: &[(qn_core::Event, &'static str)],
    stations: usize,
    verify: &Verify<'_>,
    tally: &mut Tally,
) {
    let (t0, t1) = w.scored;
    let hours = (t1 - t0) / 3600.0;
    let n = picks.iter().filter(|p| p.time >= t0 && p.time < t1).count();
    let in_span: Vec<&(qn_core::Event, &str)> = events
        .iter()
        .filter(|(e, _)| {
            e.origin
                .as_ref()
                .is_some_and(|o| o.hypo.time >= t0 && o.hypo.time < t1)
        })
        .collect();
    let declared = in_span.iter().filter(|(_, s)| *s != "withdrawn").count();
    tally.quiet_hours += hours;
    tally.quiet_station_hours += hours * stations as f64;
    tally.quiet_picks += n;
    tally.quiet_events += declared;
    tally.quiet_withdrawn += in_span.len() - declared;
    eprintln!(
        "  [{label}] {}: {n} picks on {stations} stations ({:.1} per station-hour), {declared} events, {} withdrawn",
        w.id,
        n as f64 / (hours * stations as f64),
        in_span.len() - declared
    );
    for (e, status) in in_span {
        if let Some(o) = &e.origin {
            let mut sta: Vec<String> = e
                .picks
                .iter()
                .map(|p| format!("{}{}", p.nslc.sta, p.phase))
                .collect();
            sta.sort();
            eprintln!(
                "    {status} {} {:.3}N {:.3}E {:.1} km rms {:.2} LLR {:.1} M {:.1}: {}",
                fmt_t(o.hypo.time),
                o.hypo.lat,
                o.hypo.lon,
                o.hypo.depth_km,
                o.rms,
                e.detection.as_ref().map_or(f64::NAN, |d| d.llr),
                e.detection
                    .as_ref()
                    .and_then(|d| d.magnitude)
                    .unwrap_or(f64::NAN),
                sta.join(" ")
            );
            let picked: HashSet<StationId> = e.picks.iter().map(|p| p.nslc.station_id()).collect();
            eprintln!("      {}", verify.coherent(&o.hypo, &picked));
        }
    }
}

fn median(v: &[f64]) -> f64 {
    let mut v: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn summary(label: &str, t: &Tally) {
    let pct = |a: usize, b: usize| {
        if b == 0 {
            f64::NAN
        } else {
            100.0 * a as f64 / b as f64
        }
    };
    eprintln!(
        "SUMMARY {label}: clear P {}/{} ({:.0}%), obvious {}/{} ({:.0}%), clear P associated {}/{}, S {}/{} ({:.0}%); \
         events declared {}/{} (M≥3 {}/{}), loc err median {:.1} km (max {:.1}), |dt| median {:.2} s, other events in event windows {}; \
         quiet: {:.2} picks/station-hour, {} events ({} withdrawn) in {:.0} h; gates {:?}; cycles {} step {:.1} s ({:.0} ms/cycle), probe windows {}",
        t.clear_picked,
        t.clear,
        pct(t.clear_picked, t.clear),
        t.obvious_picked,
        t.obvious,
        pct(t.obvious_picked, t.obvious),
        t.clear_associated,
        t.clear,
        t.s_picked,
        t.s_clear,
        pct(t.s_picked, t.s_clear),
        t.declared,
        t.events,
        t.declared_m3,
        t.events_m3,
        median(&t.loc_err_km),
        t.loc_err_km.iter().copied().fold(f64::NAN, f64::max),
        median(&t.dt_err_s.iter().map(|v| v.abs()).collect::<Vec<_>>()),
        t.other_events,
        t.quiet_picks as f64 / t.quiet_station_hours.max(1e-9),
        t.quiet_events,
        t.quiet_withdrawn,
        t.quiet_hours,
        t.gates,
        t.cycles,
        t.step_s,
        1000.0 * t.step_s / t.cycles.max(1) as f64,
        t.windows_run,
    );
}

/// With `QN_LIVEPICK_JUDGED`, the desk's candidates as `integrate` logs
/// them (`qn_engine::auto`, debug) go to stderr.
struct StderrLog;

impl log::Log for StderrLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.target().starts_with("qn_engine::auto") || m.level() <= log::Level::Warn
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("  [log {}] {}", r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

static STDERR_LOG: StderrLog = StderrLog;

/// With `QN_LIVEPICK_JUDGED=2`, `origin`'s arrivals: station, phase,
/// distance, residual, weight, used.
fn print_arrivals(origin: &qn_core::Origin) {
    if std::env::var("QN_LIVEPICK_JUDGED").as_deref() != Ok("2") {
        return;
    }
    for a in &origin.arrivals {
        eprintln!(
            "      {:<10} {:?} {:6.0} km r {:+6.2} s w {:.2}{}",
            a.nslc.station_id().to_string(),
            a.phase,
            a.distance_km,
            a.residual,
            a.weight,
            if a.used { "" } else { " (unused)" }
        );
    }
}

/// Out-of-network events: declared, their P and their locations.
#[derive(Default)]
struct OuterTally {
    events: usize,
    declared: usize,
    loc_err_km: Vec<f64>,
    other_events: usize,
}

impl OuterTally {
    fn summary(&self, label: &str) {
        if self.events == 0 {
            return;
        }
        eprintln!(
            "SUMMARY outer {label}: declared {}/{}, loc err median {:.0} km (max {:.0}), other events {}",
            self.declared,
            self.events,
            median(&self.loc_err_km),
            self.loc_err_km.iter().copied().fold(f64::NAN, f64::max),
            self.other_events
        );
    }
}

/// One out-of-network window: the P picked near the global table's P from
/// the catalogue hypocentre (±10 s), and the event declared for it (if
/// any), with its P, S and location error; every other event declared in
/// the window.
#[allow(clippy::too_many_arguments)]
fn score_outer(
    label: &str,
    w: &Window,
    h: &Hypocenter,
    mag: f64,
    picks: &[Pick],
    events: &[qn_core::Event],
    index: &StationIndex,
    model: &ResolvedModel,
    tally: &mut OuterTally,
) {
    tally.events += 1;
    let src = Source {
        lat: h.lat,
        lon: h.lon,
        depth_km: h.depth_km,
    };
    let mut near_p = 0;
    let mut nearest = f64::INFINITY;
    let mut sta: Vec<StationId> = picks.iter().map(|p| p.nslc.station_id()).collect();
    sta.sort();
    sta.dedup();
    for st in index.stations() {
        let d = geo::distance_km(h.lat, h.lon, st.lat, st.lon);
        if sta.contains(&st.id) {
            nearest = nearest.min(d);
        }
        let tp = model.far.as_ref().and_then(|f| {
            f.global
                .travel_time(Phase::P, &src, &receiver_of(st))
                .map(|t| h.time + t.time)
        });
        if let Some(tp) = tp
            && picks.iter().any(|p| {
                p.phase == Phase::P && p.nslc.station_id() == st.id && (p.time - tp).abs() <= 10.0
            })
        {
            near_p += 1;
        }
    }
    // The earthquake's event: the one whose P are this earthquake's P (at
    // least three, and at least half of its P, within 10 s of AK135), the
    // most of them, wherever it was located.
    let own_p = |e: &qn_core::Event| {
        let mut own = 0;
        let mut all = 0;
        for p in e.picks.iter().filter(|p| p.phase == Phase::P) {
            all += 1;
            let tp = index.get(&p.nslc.station_id()).and_then(|st| {
                model.far.as_ref().and_then(|f| {
                    f.global
                        .travel_time(Phase::P, &src, &receiver_of(st))
                        .map(|t| h.time + t.time)
                })
            });
            if tp.is_some_and(|tp| (p.time - tp).abs() <= 10.0) {
                own += 1;
            }
        }
        (own, all)
    };
    let found = events
        .iter()
        .filter_map(|e| e.origin.as_ref().map(|o| (e, o)))
        .filter(|(e, _)| {
            let (own, all) = own_p(e);
            own >= 3 && 2 * own >= all
        })
        .max_by_key(|(e, _)| own_p(e).0);
    let head = format!(
        "OUTER {label} {} {} M{mag:.1} {:.2}N {:.2}E {:.0} km, nearest picked station {:.0} km, {near_p} P within 10 s of AK135",
        w.id, w.source, h.lat, h.lon, h.depth_km, nearest
    );
    match found {
        Some((e, o)) => {
            tally.declared += 1;
            let err = geo::distance_km(o.hypo.lat, o.hypo.lon, h.lat, h.lon);
            tally.loc_err_km.push(err);
            let np = e.picks.iter().filter(|p| p.phase == Phase::P).count();
            let ns = e.picks.len() - np;
            eprintln!(
                "{head}: DECLARED {} P {ns} S, {:.3}N {:.3}E {:.0} km{} dt {:+.1} s, error {err:.0} km, GAP {:.0}°, RMS {:.2} s, model {}, LLR {:.1}",
                np,
                o.hypo.lat,
                o.hypo.lon,
                o.hypo.depth_km,
                if o.depth_fixed { " (fixed)" } else { "" },
                o.hypo.time - h.time,
                o.gap_deg,
                o.rms,
                o.velocity_model,
                e_llr(Some(e)),
            );
        }
        None => eprintln!("{head}: missed"),
    }
    for e in events {
        let Some(o) = e.origin.as_ref() else { continue };
        if found.is_some_and(|(f, _)| std::ptr::eq(f, e)) {
            truth_fit(h, e, index, model);
            continue;
        }
        tally.other_events += 1;
        eprintln!(
            "  [{label}] {} other event {} {:.3}N {:.3}E {:.0} km, {} picks, LLR {:.1}, model {}",
            w.id,
            fmt_t(o.hypo.time),
            o.hypo.lat,
            o.hypo.lon,
            o.hypo.depth_km,
            e.picks.len(),
            e_llr(Some(e)),
            o.velocity_model
        );
        truth_fit(h, e, index, model);
    }
}

/// With `QN_LIVEPICK_JUDGED=2`: an event's P picks against the catalogue
/// hypocentre, AK135 and the regional model, each residual and the RMS
/// with the mean (an origin-time shift) removed.
fn truth_fit(h: &Hypocenter, e: &qn_core::Event, index: &StationIndex, model: &ResolvedModel) {
    if std::env::var("QN_LIVEPICK_JUDGED").as_deref() != Ok("2") {
        return;
    }
    let Some(far) = model.far.as_ref() else {
        return;
    };
    let src = Source {
        lat: h.lat,
        lon: h.lon,
        depth_km: h.depth_km,
    };
    let mut rows = Vec::new();
    for p in e.picks.iter().filter(|p| p.phase == Phase::P) {
        let Some(st) = index.get(&p.nslc.station_id()) else {
            continue;
        };
        let r = receiver_of(st);
        let d = geo::distance_km(h.lat, h.lon, st.lat, st.lon);
        let g = far
            .global
            .travel_time(Phase::P, &src, &r)
            .map(|t| p.time - h.time - t.time);
        let l = model
            .model
            .travel_time(Phase::P, &src, &r)
            .map(|t| p.time - h.time - t.time);
        rows.push((p.nslc.station_id().to_string(), d, g, l));
    }
    let rms = |v: Vec<f64>| {
        if v.is_empty() {
            return f64::NAN;
        }
        let m = v.iter().sum::<f64>() / v.len() as f64;
        (v.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / v.len() as f64).sqrt()
    };
    let g_rms = rms(rows.iter().filter_map(|r| r.2).collect());
    let l_rms = rms(rows.iter().filter_map(|r| r.3).collect());
    eprintln!("      truth fit: AK135 RMS {g_rms:.2} s, regional RMS {l_rms:.2} s (mean removed)");
    for (code, d, g, l) in rows {
        eprintln!(
            "        {code:<10} {d:6.0} km  AK135 {}  regional {}",
            g.map_or("   -   ".into(), |x| format!("{x:+7.2}")),
            l.map_or("   -   ".into(), |x| format!("{x:+7.2}")),
        );
    }
}

fn velocity_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime")
}

#[test]
#[ignore = "needs the network (public EarthScope FDSN) or a filled QN_LIVEPICK_DIR"]
fn live_and_desk_recall_on_real_data() {
    let Some(dir) = std::env::var_os("QN_LIVEPICK_DIR").map(PathBuf::from) else {
        eprintln!("QN_LIVEPICK_DIR is not set");
        return;
    };
    std::fs::create_dir_all(&dir).expect("cache dir");
    let only: Option<Vec<String>> = std::env::var("QN_LIVEPICK_ONLY")
        .ok()
        .map(|s| s.split(',').map(|x| x.trim().to_string()).collect());
    let latency = match std::env::var("QN_LIVEPICK_LATENCY").as_deref() {
        Ok("low") => (2.0, 8.0),
        _ => (30.0, 60.0),
    };
    let impair = Impair::from_env();
    eprintln!("latency {latency:?}, {impair:?}");
    let desk_on = std::env::var("QN_LIVEPICK_DESK").as_deref() != Ok("0");
    let live_on = std::env::var("QN_LIVEPICK_LIVE").as_deref() != Ok("0");
    let verbose = std::env::var("QN_LIVEPICK_VERBOSE").as_deref() == Ok("1");
    let far_on = std::env::var("QN_LIVEPICK_FAR").as_deref() != Ok("0");
    let explain = std::env::var("QN_LIVEPICK_EXPLAIN").as_deref() == Ok("1");
    let outer_on = std::env::var("QN_LIVEPICK_OUTER").as_deref() != Ok("0");
    if std::env::var("QN_LIVEPICK_JUDGED").is_ok() && log::set_logger(&STDERR_LOG).is_ok() {
        log::set_max_level(log::LevelFilter::Debug);
    }
    let registry = ModelRegistry::new(velocity_dir());
    let model = registry
        .resolve(&ModelChoice::new(BundledModel::with_role(Role::Default)))
        .expect("Taiwan 1-D")
        .with_far(outer_on.then(|| registry.far_models().expect("far models")));
    // Out-of-network windows are scored with the global table either way.
    let scored = model
        .clone()
        .with_far(Some(registry.far_models().expect("far models")));
    eprintln!("out-of-network association: {outer_on}");
    let wins: Vec<Window> = windows()
        .into_iter()
        .filter(|w| only.as_ref().is_none_or(|o| o.iter().any(|x| x == w.id)))
        .collect();
    let mut nets: HashMap<Net, (Vec<Station>, StationIndex)> = HashMap::new();
    for w in &wins {
        nets.entry(w.net).or_insert_with(|| {
            let stations = stations_of(&dir, w.net);
            eprintln!("{:?}: {} stations with metadata", w.net, stations.len());
            let index = StationIndex::new(stations.clone());
            (stations, index)
        });
    }
    let vertical = std::env::var("QN_LIVEPICK_VERTICAL").unwrap_or_default();
    let mut data = Vec::new();
    for w in &wins {
        let (_, index) = &nets[&w.net];
        let raw = records_of(&dir, w);
        let mut traces = merged(&raw);
        let mut pk = packets(&raw, latency, impair);
        if !vertical.is_empty() {
            let mut codes: Vec<String> = traces
                .iter()
                .map(|t| t.nslc.station_id().to_string())
                .collect();
            codes.sort();
            codes.dedup();
            let drop: HashSet<String> = codes
                .iter()
                .enumerate()
                .filter(|(k, _)| vertical == "all" || k % 2 == 0)
                .map(|(_, c)| c.clone())
                .collect();
            let horizontal = |n: &Nslc| {
                !n.component().eq_ignore_ascii_case(&'Z')
                    && drop.contains(&n.station_id().to_string())
            };
            traces.retain(|t| !horizontal(&t.nslc));
            pk.retain(|p| !horizontal(&p.trace.nslc));
            eprintln!("{}: vertical-only {:?}", w.id, {
                let mut d: Vec<&String> = drop.iter().collect();
                d.sort();
                d
            });
        }
        let arr = match w.kind {
            Kind::Event(h, _) => arrivals(&h, index, &traces, &model),
            Kind::Outer(..) | Kind::Quiet => Vec::new(),
        };
        let mut sta: Vec<StationId> = traces.iter().map(|t| t.nslc.station_id()).collect();
        sta.sort();
        sta.dedup();
        eprintln!(
            "{}: {} packets, {} channels on {} stations, {} arrivals with SNR ≥ {CLEAR_SNR}",
            w.id,
            pk.len(),
            traces.iter().map(|t| &t.nslc).collect::<HashSet<_>>().len(),
            sta.len(),
            arr.iter()
                .filter(|a| a.snr_p.is_some_and(|s| s >= CLEAR_SNR))
                .count()
        );
        data.push((w, raw, traces, pk, arr, sta.len()));
    }
    for v in variants() {
        eprintln!(
            "\n=== variant {} ({:?}, min_prob {:?})",
            v.name,
            (v.pick.p_threshold, v.pick.s_threshold, v.pick.min_snr),
            v.min_prob
        );
        let (mut live_tally, mut desk_tally) = (Tally::default(), Tally::default());
        let (mut live_outer, mut desk_outer) = (OuterTally::default(), OuterTally::default());
        let mut far = (0, 0, 0);
        for (w, _raw, traces, pk, arr, n_sta) in &data {
            let (stations, index) = &nets[&w.net];
            if live_on {
                let run = run_live(w, pk, stations, &model, &v);
                if run.qc_excluded > 0 {
                    eprintln!(
                        "  [live] {}: {} instrument-cycles QC excluded",
                        w.id, run.qc_excluded
                    );
                }
                live_tally.cycles += run.cycles;
                live_tally.step_s += run.step_s;
                live_tally.windows_run += run.windows_run;
                match w.kind {
                    Kind::Event(h, mag) => {
                        let events: Vec<qn_core::Event> = run
                            .events
                            .iter()
                            .filter(|e| e.status != EventStatus::Withdrawn)
                            .map(|e| e.event.clone())
                            .collect();
                        score_event(
                            "live",
                            w,
                            &h,
                            mag,
                            arr,
                            &run.picks,
                            Some((&run.probe, &run.committed, &run.live, &run.lost)),
                            &events,
                            &v.pick,
                            &mut live_tally,
                            verbose,
                        );
                        if explain {
                            let with_times: Vec<(qn_core::Event, Option<Epoch>)> = run
                                .events
                                .iter()
                                .filter(|e| e.status != EventStatus::Withdrawn)
                                .map(|e| (e.event.clone(), Some(e.updated_at)))
                                .collect();
                            let mut locate =
                                crate::monitor::monitor_config(&MonitorSettings::default()).locate;
                            if let Some(p) = v.min_prob {
                                locate.assoc.min_prob = p;
                            }
                            tune_locate(&mut locate);
                            explain_not_taken(
                                "live",
                                w,
                                &h,
                                arr,
                                &run.picks,
                                &with_times,
                                Some(&run.first_seen),
                                traces,
                                index,
                                &model,
                                &locate,
                            );
                        }
                    }
                    Kind::Outer(h, mag) => {
                        let events: Vec<qn_core::Event> = run
                            .events
                            .iter()
                            .filter(|e| e.status != EventStatus::Withdrawn)
                            .map(|e| e.event.clone())
                            .collect();
                        score_outer(
                            "live",
                            w,
                            &h,
                            mag,
                            &run.picks,
                            &events,
                            index,
                            &scored,
                            &mut live_outer,
                        );
                    }
                    Kind::Quiet => {
                        let events: Vec<(qn_core::Event, &'static str)> = run
                            .events
                            .iter()
                            .map(|e| {
                                (
                                    e.event.clone(),
                                    match e.status {
                                        EventStatus::Withdrawn => "withdrawn",
                                        EventStatus::Final => "final",
                                        EventStatus::Open => "open",
                                    },
                                )
                            })
                            .collect();
                        let verify = Verify {
                            index,
                            traces,
                            model: &model,
                        };
                        score_quiet(
                            "live",
                            w,
                            &run.picks,
                            &events,
                            run.live.len(),
                            &verify,
                            &mut live_tally,
                        );
                    }
                }
            }
            if far_on && w.net == Net::Taiwan && matches!(w.kind, Kind::Event(..)) {
                let (c, h, x) = run_far(traces, arr, &v);
                far = (far.0 + c, far.1 + h, far.2 + x);
            }
            if desk_on {
                let t0 = std::time::Instant::now();
                let desk = run_desk(w, traces, stations, &model, &v);
                desk_tally.step_s += t0.elapsed().as_secs_f64();
                desk_tally.cycles += 1;
                if !desk.qc_excluded.is_empty() {
                    eprintln!("  [desk] {}: {:?}", w.id, desk.qc_excluded);
                }
                match w.kind {
                    Kind::Event(h, mag) => {
                        score_event(
                            "desk",
                            w,
                            &h,
                            mag,
                            arr,
                            &desk.picks,
                            None,
                            &desk.events,
                            &v.pick,
                            &mut desk_tally,
                            verbose,
                        );
                        if explain {
                            let with_times: Vec<(qn_core::Event, Option<Epoch>)> =
                                desk.events.iter().map(|e| (e.clone(), None)).collect();
                            let mut locate = AutoLocateConfig::default();
                            if let Some(p) = v.min_prob {
                                locate.assoc.min_prob = p;
                            }
                            tune_locate(&mut locate);
                            explain_not_taken(
                                "desk",
                                w,
                                &h,
                                arr,
                                &desk.picks,
                                &with_times,
                                None,
                                traces,
                                index,
                                &model,
                                &locate,
                            );
                        }
                    }
                    Kind::Outer(h, mag) => {
                        score_outer(
                            "desk",
                            w,
                            &h,
                            mag,
                            &desk.picks,
                            &desk.events,
                            index,
                            &scored,
                            &mut desk_outer,
                        );
                    }
                    Kind::Quiet => {
                        let events: Vec<(qn_core::Event, &'static str)> =
                            desk.events.iter().map(|e| (e.clone(), "created")).collect();
                        let verify = Verify {
                            index,
                            traces,
                            model: &model,
                        };
                        score_quiet(
                            "desk",
                            w,
                            &desk.picks,
                            &events,
                            *n_sta,
                            &verify,
                            &mut desk_tally,
                        );
                    }
                }
            }
        }
        if live_on {
            summary(&format!("live {}", v.name), &live_tally);
            live_outer.summary(&format!("live {}", v.name));
        }
        if desk_on {
            summary(&format!("desk {}", v.name), &desk_tally);
            desk_outer.summary(&format!("desk {}", v.name));
        }
        if far_on {
            eprintln!(
                "SUMMARY far {}: clear P {}/{} ({:.0}%) picked within {MATCH_S} s; {} picks off the arrival or without a clear P",
                v.name,
                far.1,
                far.0,
                100.0 * far.1 as f64 / far.0.max(1) as f64,
                far.2
            );
        }
    }
}
