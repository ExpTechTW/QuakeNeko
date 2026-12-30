//! Mww against GCMT and the USGS: the fourteen earthquakes of
//! `mwp_parity.rs` (Mw 6.2–8.3, the 2026-12-18 M 7.1 east of Hokkaido
//! among them) and the 2026-07-28 M 6.8 Kumamoto earthquake, each inverted
//! ([`qn_magnitude::wphase::invert_wphase`]) from the stations "add global
//! stations" would add ([`qn_engine::global_stations`]: at most 30 spread by
//! azimuth), all three components of the chosen channel's band and
//! location from EarthScope FDSN with their responses, at the USGS
//! hypocentre with AK135's P (no picks), the first passband from the
//! event's Mwpd as `magnitude_report` measures it on the same records, and
//! the Green's functions from IRIS Syngine (`prem_a_10s`), kept in a
//! [`GreensCache`], the centroid depth searched round the hypocentre's as
//! the desk does. Each event is inverted twice: verticals only (the
//! default, H09) and all components (D12).
//!
//! The references: GCMT's moment tensor and scalar moment of each event
//! (the Global CMT catalogue search, <https://www.globalcmt.org/CMTsearch.html>,
//! retrieved 2026-12-20), GCMT's Mw `(2/3)(log10 M0 − 16.1)` (dyn·cm), and
//! the USGS Mww from the scalar moment of its preferred Mww moment-tensor
//! product (ComCat `fdsnws/event`, the same day); the hypocentres from
//! ComCat.
//!
//! The checks: over the events of GCMT Mw ≥ 6.5 (to 0.05) the median
//! |Mww − GCMT Mw| is at most 0.1, and over every event the median Kagan
//! angle to GCMT's tensor is at most 30°, for verticals only and for all
//! components alike.
//!
//! The result on 2026-12-20 (EarthScope FDSN, Syngine; Mwpd the first
//! passband's magnitude; `sta` stations used, `ch` channels; Kagan the
//! angle to GCMT's tensor; W ends: the latest window end of a channel used,
//! after the origin — the record must reach 60 s further; centroid: the
//! depth of least misfit the search found, verticals / all components;
//! USGS centroid: the `derived-depth` of the USGS Mww moment-tensor
//! product (ComCat, the same day); search keys: the Green's-function keys
//! the centroid-depth search asks besides the hypocentre depth's, each one
//! Syngine request when none is kept):
//!
//! | event | depth km | GCMT Mw | USGS Mww | Mwpd | Mww Z | Kagan Z | sta Z | Mww ZNE | Kagan ZNE | sta (ch) ZNE | W ends s | centroid km | USGS centroid km | search keys |
//! |---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
//! | us10006g7d Accumoli | 4 | 6.20 | 6.19 | 6.26 | 6.14 | 30° | 20 | 6.13 | 22° | 25 (49) | 1738 | 12 / 12 | 11.5 | 125 |
//! | us70006d0m Albania | 22 | 6.43 | 6.37 | 6.63 | 6.51 | 10° | 19 | 6.42 | 9° | 22 (42) | 2103 | 22 / 22 | 19.5 | 132 |
//! | us6000d3zh Petrinja | 10 | 6.38 | 6.36 | 6.49 | 6.33 | 16° | 16 | 6.31 | 27° | 21 (40) | 2054 | 12 / 12 | 13.5 | 105 |
//! | us7000i90q Chishang | 10 | 6.99 | 6.93 | 7.02 | 7.01 | 10° | 14 | 6.98 | 8° | 22 (46) | 1722 | 12 / 12 | 11.5 | 115 |
//! | us7000c7y0 Samos | 21 | 6.99 | 7.01 | 7.05 | 6.92 | 19° | 24 | 6.90 | 17° | 25 (60) | 1761 | 12 / 12 | 11.5 | 152 |
//! | us20005iis Kumamoto | 10 | 7.04 | 7.04 | 7.01 | 7.00 | 3° | 20 | 7.03 | 19° | 21 (49) | 1672 | 12 / 12 | 17.5 | 105 |
//! | us6000dher Fukushima | 44 | 7.10 | 7.06 | 7.25 | 7.13 | 16° | 24 | 7.08 | 6° | 25 (46) | 1823 | 44 / 44 | 60.5 | 200 |
//! | us7000m9g4 Hualien | 40 | 7.37 | 7.37 | 7.40 | 7.43 | 16° | 28 | 7.36 | 5° | 28 (60) | 1730 | 30 / 30 | 35.5 | 224 |
//! | us6000m0xl Noto | 10 | 7.53 | 7.50 | 7.36 | 7.54 | 28° | 24 | 7.51 | 9° | 25 (57) | 1839 | 12 / 12 | 15.5 | 125 |
//! | us1000h3p4 Palu | 20 | 7.57 | 7.53 | 7.36 | 7.55 | 17° | 22 | 7.50 | 19° | 24 (51) | 1957 | 12 / 12 | 13.5 | 146 |
//! | us20002926 Gorkha | 8 | 7.88 | 7.81 | 7.59 | 7.84 | 9° | 23 | 7.84 | 1° | 25 (56) | 1742 | 12 / 12 | 23.5 | 125 |
//! | ak0219neiszm Chignik | 35 | 8.25 | 8.18 | 8.18 | 8.20 | 13° | 25 | 8.25 | 1° | 25 (67) | 2000 | 15 / 15 | 35.5 | 182 |
//! | us1000gcii Fiji | 600 | 8.20 | 8.20 | 8.19 | 8.20 | 4° | 20 | 8.20 | 2° | 22 (50) | 2023 | 560 / 580 | 580.5 | 222 |
//! | us7000u727 Hokkaido | 80 | 7.14 | 7.10 | 7.11 | 7.10 | 9° | 22 | 7.11 | 7° | 21 (38) | 2090 | 60 / 60 | 80.5 | 223 |
//! | us6000tgb9 Kumamoto 2026 | 8 | 6.77 | 6.76 | 6.72 | 6.76 | 9° | 20 | 6.75 | 12° | 21 (47) | 1683 | 12 / 12 | 11.5 | 110 |
//!
//! Over the 12 events of Mw ≥ 6.5, median |Mww − GCMT Mw| 0.03 for
//! verticals only and 0.02 for all components; median Kagan angle over
//! all 15: 13° (verticals) and 9° (all components); median |Mww − USGS
//! Mww| 0.04 and 0.03; median |centroid − USGS centroid| 3.5 km. The
//! centroid-depth search moved six events off the hypocentre's depth
//! (inverted there before it): Samos 21 → 12 km, Hualien 40 → 30, Palu
//! 20 → 12, Chignik 35 → 15 (Mww 8.12 → 8.20, 8.15 → 8.25 with all
//! components), Fiji 600 → 560 / 580, Hokkaido 80 → 60 (Mww 7.06 → 7.10,
//! 7.07 → 7.11; its misfit varies by 2% from 50 to 80 km, a depth the W
//! phase hardly resolves); before it the medians against GCMT were 0.03
//! and 0.03. The search asks 105–224 more Green's functions an event than the
//! hypocentre's depth alone (each station at 6–11 depths).
//! The horizontals change Mww little (at most 0.09, Albania) but
//! halve the condition number and bring several mechanisms closer
//! (Noto 28° → 9°, Fukushima 16° → 6°, Hualien 16° → 5°) while moving a
//! few away (Kumamoto 2016 3° → 19°, Petrinja 16° → 27°); the misfit
//! screening drops 15–33 horizontal channels an event (tilt noise at long
//! periods). The windows of stations out to 90° end 28–35 minutes after
//! the origin. With the stations out to 50° alone (`QN_WPHASE_MAX_DEG=50`:
//! 5–16 of them; measured before the centroid-depth search) every window
//! has ended 21.5 minutes after the origin (at most 1285 s) and the
//! medians hold: |Mww − GCMT Mw| 0.02 (verticals) and 0.04 (all
//! components), Kagan angle 11° and 13°.
//!
//! `#[ignore]`: it needs the network. Run with
//! `cargo test -p qn-engine --release --test wphase_parity -- --ignored --nocapture wphase_against_gcmt`;
//! with `QN_PARITY_CACHE=<dir>` the station lists, responses, records and
//! Green's functions (`<dir>/wphase-gf/`) are kept there and read back on
//! later runs (else the Green's functions go to a temporary directory),
//! `QN_PARITY_VERBOSE=1` prints every channel's fit,
//! `QN_PARITY_ONLY=<id>,<id>` runs those events alone, and
//! `QN_WPHASE_MAX_DEG=<deg>` takes stations only out to that distance.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use qn_core::traveltime::{Receiver as TtReceiver, Source as TtSource};
use qn_core::{Event, Hypocenter, Origin, Phase, Station, StationId, Trace};
use qn_engine::global_stations;
use qn_magnitude::wphase::{
    GfKey, GreensAnswer, GreensCache, GreensProvider, PROBE_TENSOR, W_GF_LENGTH_S, WChannel,
    WGreens, WStation, WphaseConfig, WphaseResult, geocentric_geometry, geographic_lat,
    invert_wphase, kagan_angle, required_span, rtp_to_ned,
};
use qn_magnitude::{ChannelResponse, MagnitudeConfig, median};
use qn_net::{
    DataRequest, EARTHSCOPE_FDSN, FdsnClient, StationQuery, SyngineClient, SyntheticRequest,
};
use qn_pipeline::magnitude::{MagnitudeTravelTimes, magnitude_report};
use qn_pipeline::models::{ModelChoice, ModelRegistry};
use qn_velocity::{BundledModel, Role, TravelTimeModel};

/// One earthquake: USGS id and place, origin (epoch, lat, lon, depth km),
/// GCMT's tensor `[Mrr, Mtt, Mpp, Mrt, Mrp, Mtp]` and scalar moment
/// (dyn·cm), the USGS Mww's scalar moment (N·m).
struct Quake {
    id: &'static str,
    place: &'static str,
    hypo: Hypocenter,
    gcmt_mt_dyn_cm: [f64; 6],
    gcmt_m0_dyn_cm: f64,
    usgs_mww_m0_nm: f64,
}

impl Quake {
    /// GCMT's Mw: `(2/3)(log10 M0 − 16.1)`.
    fn gcmt_mw(&self) -> f64 {
        (2.0 / 3.0) * (self.gcmt_m0_dyn_cm.log10() - 16.1)
    }

    /// The USGS Mww: `(2/3)(log10 M0 − 9.1)`.
    fn usgs_mww(&self) -> f64 {
        (2.0 / 3.0) * (self.usgs_mww_m0_nm.log10() - 9.1)
    }
}

#[allow(clippy::too_many_arguments)]
const fn ev(
    id: &'static str,
    place: &'static str,
    time: f64,
    lat: f64,
    lon: f64,
    depth_km: f64,
    gcmt_mt_dyn_cm: [f64; 6],
    gcmt_m0_dyn_cm: f64,
    usgs_mww_m0_nm: f64,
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
        gcmt_mt_dyn_cm,
        gcmt_m0_dyn_cm,
        usgs_mww_m0_nm,
    }
}

/// The events: USGS ComCat id, place, origin, GCMT tensor and scalar
/// moment, USGS Mww scalar moment.
static QUAKES: [Quake; 15] = [
    // 2016-08-24 01:36:32.870, GCMT 201608240136A, USGS Mww 6.2.
    ev(
        "us10006g7d",
        "Accumoli, Italy",
        1472002592.870,
        42.723,
        13.1877,
        4.44,
        [
            -2.400e25, 0.533e25, 1.860e25, 0.016e25, -0.660e25, -0.985e25,
        ],
        2.48e25,
        2.45e18,
    ),
    // 2019-11-26 02:54:12.872, GCMT 201911260254A, USGS Mww 6.4.
    ev(
        "us70006d0m",
        "Mamurras, Albania",
        1574736852.872,
        41.5138,
        19.5256,
        22.0,
        [
            3.780e25, -0.246e25, -3.530e25, 2.560e25, -3.040e25, 1.680e25,
        ],
        5.65e25,
        4.56e18,
    ),
    // 2020-12-29 11:19:54.762, GCMT 202012291119A, USGS Mww 6.4.
    ev(
        "us6000d3zh",
        "Petrinja, Croatia",
        1609240794.762,
        45.4244,
        16.2573,
        10.0,
        [
            0.173e25, -4.630e25, 4.450e25, -0.022e25, -1.270e25, -0.376e25,
        ],
        4.73e25,
        4.41e18,
    ),
    // 2022-09-18 06:44:13.846, GCMT 202209180644A, USGS Mww 6.9.
    ev(
        "us7000i90q",
        "Chishang, Taiwan",
        1663483453.846,
        23.138,
        121.3439,
        10.0,
        [
            1.730e26, -2.200e26, 0.471e26, 1.120e26, -1.460e26, -2.810e26,
        ],
        3.91e26,
        3.12e19,
    ),
    // 2020-10-30 11:51:27.348, GCMT 202010301151A, USGS Mww 7.0.
    ev(
        "us7000c7y0",
        "Samos, Greece",
        1604058687.348,
        37.8973,
        26.7838,
        21.0,
        [
            -3.470e26, 3.690e26, -0.218e26, -1.380e26, 0.166e26, -0.444e26,
        ],
        3.86e26,
        4.09e19,
    ),
    // 2016-04-15 16:25:06.220, GCMT 201604151625A, USGS Mww 7.0.
    ev(
        "us20005iis",
        "Kumamoto, Japan",
        1460737506.220,
        32.7906,
        130.7543,
        10.0,
        [-1.660e26, 5.060e26, -3.400e26, 0.375e26, 0.940e26, 0.824e26],
        4.51e26,
        4.65e19,
    ),
    // 2021-02-13 14:07:49.797, GCMT 202102131407A, USGS Mww 7.1.
    ev(
        "us6000dher",
        "off Fukushima, Japan",
        1613225269.797,
        37.7265,
        141.7751,
        43.98,
        [
            5.360e26, -0.644e26, -4.720e26, 0.279e26, -1.680e26, -1.670e26,
        ],
        5.6e26,
        4.83e19,
    ),
    // 2024-04-02 23:58:12.173, GCMT 202404022358B, USGS Mww 7.4.
    ev(
        "us7000m9g4",
        "Hualien, Taiwan",
        1712102292.173,
        23.8356,
        121.5976,
        40.0,
        [
            1.200e27, -0.287e27, -0.914e27, -0.015e27, 0.621e27, -0.686e27,
        ],
        1.43e27,
        1.41e20,
    ),
    // 2024-01-01 07:10:09.476, GCMT 202401010710A, USGS Mww 7.5.
    ev(
        "us6000m0xl",
        "Noto, Japan",
        1704093009.476,
        37.4874,
        137.271,
        10.0,
        [
            2.260e27, -0.755e27, -1.500e27, -0.436e27, -0.441e27, -1.300e27,
        ],
        2.45e27,
        2.27e20,
    ),
    // 2018-09-28 10:02:45.250, GCMT 201809281002A, USGS Mww 7.5.
    ev(
        "us1000h3p4",
        "Palu, Indonesia",
        1538128965.250,
        -0.2559,
        119.8462,
        20.0,
        [
            -0.484e27, 0.756e27, -0.272e27, -1.450e27, -0.869e27, -2.190e27,
        ],
        2.82e27,
        2.49e20,
    ),
    // 2015-04-25 06:11:25.950, GCMT 201504250611A, USGS Mww 7.8.
    ev(
        "us20002926",
        "Gorkha, Nepal",
        1429942285.950,
        28.2305,
        84.7314,
        8.22,
        [1.760e27, -1.820e27, 0.058e27, 8.040e27, -1.510e27, 0.475e27],
        8.39e27,
        6.62e20,
    ),
    // 2021-07-29 06:15:49.188, GCMT 202107290615A, USGS Mww 8.2.
    ev(
        "ak0219neiszm",
        "Chignik, Alaska",
        1627539349.188,
        55.3635,
        -157.8876,
        35.0,
        [
            1.030e28, -0.769e28, -0.260e28, 2.390e28, 1.370e28, -0.482e28,
        ],
        2.95e28,
        2.36e21,
    ),
    // 2018-08-19 00:19:40.670, GCMT 201808190019A, USGS Mww 8.2.
    ev(
        "us1000gcii",
        "Fiji (deep)",
        1534637980.670,
        -18.1125,
        -178.153,
        600.0,
        [
            -1.460e28, -0.116e28, 1.580e28, -0.400e28, -1.860e28, 0.719e28,
        ],
        2.52e28,
        2.55e21,
    ),
    // 2026-12-18 12:54:45.853, GCMT 202612181254A, USGS Mww 7.1.
    ev(
        "us7000u727",
        "east of Hokkaido",
        1797598485.853,
        44.0264,
        147.6085,
        79.744,
        [
            -1.270e26, 3.720e26, -2.450e26, 4.730e26, 2.010e26, -1.990e26,
        ],
        6.4e26,
        5.71e19,
    ),
    // 2026-07-28 07:27:14.658, GCMT 202607280727A, USGS Mww 6.8.
    ev(
        "us6000tgb9",
        "Kumamoto, Japan (2026)",
        1785223634.658,
        32.6177,
        130.6601,
        8.0,
        [-0.246e26, 1.660e26, -1.420e26, 0.146e26, 0.314e26, 0.894e26],
        1.82e26,
        1.73e19,
    ),
];

/// The record fetched round each station's AK135 P, s: Mwpd's (300 s
/// before, 900 s after) or the W phase's ([`required_span`]) if longer,
/// with this margin.
const BEFORE_P_S: f64 = 300.0;
const AFTER_P_S: f64 = 900.0;
const MARGIN_S: f64 = 60.0;

/// The checked events (GCMT Mw, to 0.05) and the pass marks.
const CHECKED_FROM: f64 = 6.45;
const MAX_MEDIAN_MISFIT: f64 = 0.1;
const MAX_MEDIAN_KAGAN: f64 = 30.0;

/// Syngine fetches are tried this many times.
const GF_TRIES: usize = 3;

/// The centroid depth (km) of each event's USGS Mww moment tensor (the
/// `derived-depth` of its preferred `moment-tensor` product, ComCat
/// `fdsnws/event`, retrieved 2026-12-20).
const USGS_CENTROID_KM: [(&str, f64); 15] = [
    ("us10006g7d", 11.5),
    ("us70006d0m", 19.5),
    ("us6000d3zh", 13.5),
    ("us7000i90q", 11.5),
    ("us7000c7y0", 11.5),
    ("us20005iis", 17.5),
    ("us6000dher", 60.5),
    ("us7000m9g4", 35.5),
    ("us6000m0xl", 15.5),
    ("us1000h3p4", 13.5),
    ("us20002926", 23.5),
    ("ak0219neiszm", 35.5),
    ("us1000gcii", 580.5),
    ("us7000u727", 80.5),
    ("us6000tgb9", 11.5),
];

fn usgs_centroid_km(id: &str) -> f64 {
    USGS_CENTROID_KM
        .iter()
        .find(|(i, _)| *i == id)
        .map_or(f64::NAN, |(_, z)| *z)
}

/// The cache, keeping every key it is asked for.
struct Asked<'a> {
    gf: &'a GreensCache,
    keys: std::sync::Mutex<BTreeSet<GfKey>>,
}

impl GreensProvider for Asked<'_> {
    fn greens(&self, key: &GfKey) -> GreensAnswer {
        self.greens_batch(std::slice::from_ref(key)).remove(0)
    }

    fn greens_batch(&self, keys: &[GfKey]) -> Vec<GreensAnswer> {
        if let Ok(mut asked) = self.keys.lock() {
            asked.extend(keys.iter().cloned());
        }
        self.gf.greens_batch(keys)
    }
}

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

/// Syngine's Green's functions for `keys`, retried.
fn syngine_greens(client: &SyngineClient, keys: &[GfKey], length_s: f64) -> Vec<GreensAnswer> {
    let request = SyntheticRequest {
        model: keys[0].model.clone(),
        source_lat: 90.0,
        source_lon: 0.0,
        depth_m: keys[0].depth_m,
        receivers: keys.iter().flat_map(GfKey::probes).collect(),
        moment_tensor: PROBE_TENSOR,
        components: if keys[0].vertical_only { "Z" } else { "ZRT" }.into(),
        dt_s: keys[0].dt_s(),
        length_s,
    };
    let mut last = String::new();
    for attempt in 0..GF_TRIES {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(5 * attempt as u64));
        }
        match client.synthetic(&request) {
            Ok(traces) => {
                let (at, _) = traces.as_chunks::<3>();
                let read = |(key, at): (&GfKey, &[Vec<Trace>; 3])| {
                    WGreens::from_probes(key.clone(), at.each_ref().map(Vec::as_slice))
                        .map_err(|e| e.to_string())
                };
                return keys.iter().zip(at).map(read).collect();
            }
            Err(e) => last = e.to_string(),
        }
    }
    vec![Err(last); keys.len()]
}

/// The data of one event: the stations' metadata and records, the AK135 P
/// time and the chosen location and band of each station.
struct Records {
    stations: Vec<Station>,
    traces: Vec<Trace>,
    tp: BTreeMap<StationId, f64>,
    chosen: BTreeMap<StationId, (String, String)>,
}

/// The stations 加入全球測站 adds for `q`, the responses of all three
/// components of each one's chosen band and location, and their records
/// round AK135's P.
fn records(q: &Quake, client: &FdsnClient, global: &dyn TravelTimeModel) -> Records {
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
    let mut tp = BTreeMap::new();
    let mut picked = BTreeMap::new();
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
            let p = h.time + global.travel_time(Phase::P, &src, &rcv)?.time;
            let (delta, _, _) = geocentric_geometry(h.lat, h.lon, s.lat, s.lon);
            let (w0, w1) = required_span(p, delta);
            let start = (p - BEFORE_P_S).min(w0) - MARGIN_S;
            let end = (p + AFTER_P_S).max(w1) + MARGIN_S;
            let band = c.nslc.cha.get(..2)?.to_string();
            tp.insert(s.id.clone(), p);
            picked.insert(s.id.clone(), (c.nslc.loc.clone(), band.clone()));
            Some(DataRequest::new(
                &c.nslc.net,
                &c.nslc.sta,
                &c.nslc.loc,
                &format!("{band}?"),
                start,
                end,
            ))
        })
        .collect();
    let raw = cached(&format!("{}.wphase.mseed", q.id), || {
        client.dataselect_raw(&requests).expect("dataselect")
    });
    let traces = qn_mseed::read_traces(&raw).expect("miniSEED");
    let ids: BTreeSet<_> = chosen.iter().map(|c| c.nslc.station_id()).collect();
    let join = |codes: BTreeSet<&str>| codes.into_iter().collect::<Vec<_>>().join(",");
    let bands: BTreeSet<String> = picked.values().map(|(_, b)| format!("{b}?")).collect();
    let stations: Vec<Station> =
        serde_json::from_slice(&cached(&format!("{}.wphase.responses.json", q.id), || {
            let s = client
                .responses(&StationQuery {
                    network: Some(join(ids.iter().map(|id| id.net.as_str()).collect())),
                    station: Some(join(ids.iter().map(|id| id.sta.as_str()).collect())),
                    channel: Some(bands.iter().cloned().collect::<Vec<_>>().join(",")),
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
    Records {
        stations,
        traces,
        tp,
        chosen: picked,
    }
}

/// The W-phase input of `r`: each chosen station with the longest record
/// of each channel of its band and location, and that channel's response
/// and orientation at the origin time.
fn w_stations(r: &Records, origin: f64) -> Vec<WStation> {
    let mut out = Vec::new();
    for s in &r.stations {
        let Some((loc, band)) = r.chosen.get(&s.id) else {
            continue;
        };
        let mut longest: BTreeMap<&str, &Trace> = BTreeMap::new();
        for t in &r.traces {
            if t.nslc.station_id() != s.id || &t.nslc.loc != loc || !t.nslc.cha.starts_with(band) {
                continue;
            }
            let e = longest.entry(t.nslc.cha.as_str()).or_insert(t);
            if t.data.len() > e.data.len() {
                *e = t;
            }
        }
        let channels = longest
            .into_iter()
            .filter_map(|(cha, t)| {
                let info = s
                    .channels
                    .iter()
                    .find(|c| &c.loc == loc && c.cha == cha && c.active_at(origin))?;
                Some(WChannel {
                    trace: t.clone(),
                    response: ChannelResponse::from_channel(info),
                    azimuth_deg: info.azimuth,
                    dip_deg: info.dip,
                })
            })
            .collect();
        out.push(WStation {
            station: s.id.clone(),
            lat: s.lat,
            lon: s.lon,
            tp: r.tp.get(&s.id).copied(),
            channels,
        });
    }
    out
}

/// The skips by code, counted.
fn skip_summary(skipped: &[qn_magnitude::wphase::WSkip]) -> Vec<(String, usize)> {
    let mut reasons: Vec<(String, usize)> = Vec::new();
    for skip in skipped {
        let code = skip.reason.code().to_string();
        match reasons.iter_mut().find(|(c, _)| *c == code) {
            Some((_, n)) => *n += 1,
            None => reasons.push((code, 1)),
        }
    }
    reasons
}

fn print_fits(r: &WphaseResult, origin: f64) {
    for f in &r.fits {
        println!(
            "    {:<10} {:<4} Δ {:6.2}°  az {:5.1}°  W {:5.0}–{:5.0} s  ρ {:5.2}{}",
            f.station.to_string(),
            f.channel,
            f.distance_deg,
            f.azimuth_deg,
            f.window.0 - origin,
            f.window.1 - origin,
            f.rho,
            if f.used { "" } else { " (not used)" }
        );
    }
}

/// One inversion: Mww, Kagan angle to GCMT, stations and channels used,
/// the latest window end after the origin (s), and a line for the log.
struct Row {
    mww: Option<f64>,
    kagan: f64,
    n_sta: usize,
    n_ch: usize,
    latency_s: f64,
    /// The centroid depth, km.
    depth_km: Option<f64>,
    text: String,
}

fn run(
    q: &Quake,
    stations: &[WStation],
    prelim: f64,
    gf: &dyn GreensProvider,
    cfg: &WphaseConfig,
    verbose: bool,
) -> Row {
    let gcmt = rtp_to_ned(q.gcmt_mt_dyn_cm.map(|v| v * 1e-7));
    match invert_wphase(stations, &q.hypo, prelim, gf, cfg) {
        Ok(r) => {
            let kagan = kagan_angle(r.mt, gcmt);
            let trials: Vec<String> = r
                .depth_trials
                .iter()
                .map(|t| format!("{:.0}:{:.3}", t.depth_km, t.misfit))
                .collect();
            let text = format!(
                "Mww {:.2} (centroid {:.0} km, from {:.0} km; misfit by depth {}) ({} sta, {} ch, misfit {:.2}, τc {:.0} s, {:.1}–{:.1} mHz, DC {:.0}%, {:.0}/{:.0}/{:.0}, gap {:.0}°, cond {:.0}) Kagan {:.0}°, W ends {:.0} s after the origin; skipped {:?}",
                r.mww,
                r.depth_km,
                r.hypo_depth_km,
                trials.join(" "),
                r.n_stations,
                r.n_channels,
                r.misfit,
                r.tau_c_s,
                r.band.lo_hz * 1e3,
                r.band.hi_hz * 1e3,
                r.percent_dc(),
                r.plane1.strike,
                r.plane1.dip,
                r.plane1.rake,
                r.gap_deg,
                r.condition,
                kagan,
                r.window_end - q.hypo.time,
                skip_summary(&r.skipped)
            );
            if verbose {
                print_fits(&r, q.hypo.time);
            }
            Row {
                mww: Some(r.mww),
                kagan,
                n_sta: r.n_stations,
                n_ch: r.n_channels,
                latency_s: r.window_end - q.hypo.time,
                depth_km: Some(r.depth_km),
                text,
            }
        }
        Err(f) => Row {
            mww: None,
            kagan: f64::NAN,
            n_sta: 0,
            n_ch: 0,
            latency_s: f64::NAN,
            depth_km: None,
            text: format!(
                "no Mww: {} ({}); skipped {:?}",
                f.reason.code(),
                f.reason.describe(),
                skip_summary(&f.skipped)
            ),
        },
    }
}

/// One event's two inversions and the preliminary magnitude they started
/// from.
struct Outcome {
    q: &'static Quake,
    prelim: f64,
    z: Row,
    all: Row,
    /// The Green's-function keys the centroid-depth search asked for
    /// (both inversions), and the Syngine requests the event made.
    search_keys: usize,
    requests: usize,
}

fn fmt_opt(v: Option<f64>) -> String {
    v.map_or("—".into(), |v| format!("{v:.2}"))
}

/// The pass marks over `rows` for one configuration (`pick` its row);
/// the failures.
fn check(name: &str, rows: &[Outcome], pick: fn(&Outcome) -> &Row) -> Vec<String> {
    let misfits: Vec<f64> = rows
        .iter()
        .filter(|r| r.q.gcmt_mw() >= CHECKED_FROM)
        .map(|r| {
            pick(r)
                .mww
                .map_or(f64::INFINITY, |m| (m - r.q.gcmt_mw()).abs())
        })
        .collect();
    let kagans: Vec<f64> = rows
        .iter()
        .map(|r| {
            let k = pick(r).kagan;
            if k.is_finite() { k } else { 120.0 }
        })
        .collect();
    let usgs: Vec<f64> = rows
        .iter()
        .filter_map(|r| pick(r).mww.map(|m| (m - r.q.usgs_mww()).abs()))
        .collect();
    let latest = rows
        .iter()
        .map(|r| pick(r).latency_s)
        .filter(|v| v.is_finite())
        .fold(f64::NEG_INFINITY, f64::max);
    let (m, k) = (median(&misfits), median(&kagans));
    println!(
        "{name}: median |Mww − GCMT Mw| over {} events of Mw ≥ 6.5: {m:.2}; median Kagan angle over {}: {k:.0}°; median |Mww − USGS Mww| over {}: {:.2}; latest W window end {latest:.0} s after the origin",
        misfits.len(),
        kagans.len(),
        usgs.len(),
        median(&usgs)
    );
    let mut failed = Vec::new();
    if m.is_nan() || m > MAX_MEDIAN_MISFIT {
        failed.push(format!("{name}: median |Mww − GCMT Mw| {m:.2}"));
    }
    if k.is_nan() || k > MAX_MEDIAN_KAGAN {
        failed.push(format!("{name}: median Kagan angle {k:.0}°"));
    }
    failed
}

#[test]
#[ignore = "needs the network: EarthScope FDSN station, dataselect and response, IRIS Syngine"]
fn wphase_against_gcmt() {
    let client = FdsnClient::new_with_timeout(EARTHSCOPE_FDSN, Duration::from_secs(300));
    let registry = registry();
    let choice = ModelChoice::new(BundledModel::with_role(Role::Default));
    let regional = registry.resolve(&choice).expect("the default model");
    let global = registry
        .resolve_global(&choice, BundledModel::with_role(Role::DeskGlobal))
        .expect("AK135");
    let tt = MagnitudeTravelTimes::new(Some(&regional), Some(&global), true);
    let mag_cfg = MagnitudeConfig {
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
    let temp_gf = std::env::temp_dir().join(format!("qn-wphase-parity-{}", std::process::id()));
    let gf_dir = cache_dir().map_or_else(|| temp_gf.clone(), |d| d.join("wphase-gf"));
    let syngine = SyngineClient::default();
    let requests = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = std::sync::Arc::clone(&requests);
    let cache = GreensCache::new(&gf_dir).with_fetch(move |keys| {
        counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        syngine_greens(&syngine, keys, W_GF_LENGTH_S)
    });
    let gf = Asked {
        gf: &cache,
        keys: std::sync::Mutex::new(BTreeSet::new()),
    };
    let verbose = std::env::var_os("QN_PARITY_VERBOSE").is_some();
    let max_deg: Option<f64> = std::env::var("QN_WPHASE_MAX_DEG")
        .ok()
        .and_then(|v| v.parse().ok());
    let mut z_cfg = WphaseConfig::default();
    let mut all_cfg = WphaseConfig::all_components();
    if let Some(d) = max_deg {
        z_cfg.distance_deg.1 = d;
        all_cfg.distance_deg.1 = d;
    }
    let only = std::env::var("QN_PARITY_ONLY").ok();
    let mut rows = Vec::new();
    for q in &QUAKES {
        if only
            .as_ref()
            .is_some_and(|ids| !ids.split(',').any(|id| id == q.id))
        {
            continue;
        }
        let rec = records(q, &client, &global);
        let event = Event {
            origin: Some(Origin {
                hypo: q.hypo,
                velocity_model: "AK135".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let report = magnitude_report(&event, &rec.stations, &rec.traces, Some(&tt), &[], &mag_cfg);
        let mwpd = report
            .mwpd
            .as_ref()
            .map(|r| r.value)
            .filter(|v| v.is_finite());
        let mwp = report
            .mwp
            .as_ref()
            .map(|r| r.value)
            .filter(|v| v.is_finite());
        let prelim = mwpd.or(mwp).unwrap_or(7.0);
        let stations = w_stations(&rec, q.hypo.time);
        println!(
            "{:<12} {:<22} {:5.1} km  GCMT Mw {:.2}  USGS Mww {:.2}  Mwpd {}  ({} stations, {} traces)",
            q.id,
            q.place,
            q.hypo.depth_km,
            q.gcmt_mw(),
            q.usgs_mww(),
            fmt_opt(mwpd),
            stations.len(),
            rec.traces.len()
        );
        gf.keys.lock().unwrap().clear();
        let before = requests.load(std::sync::atomic::Ordering::SeqCst);
        let z = run(q, &stations, prelim, &gf, &z_cfg, verbose);
        println!("  Z:   {}", z.text);
        let a = run(q, &stations, prelim, &gf, &all_cfg, verbose);
        println!("  ZNE: {}", a.text);
        let hypo_key_m =
            GfKey::new("", z_cfg.inversion_depth_km(q.hypo.depth_km), 0.0, 1.0).depth_m;
        let search_keys = gf
            .keys
            .lock()
            .unwrap()
            .iter()
            .filter(|k| k.depth_m != hypo_key_m)
            .count();
        let made = requests.load(std::sync::atomic::Ordering::SeqCst) - before;
        println!(
            "  centroid-depth search: {search_keys} Green's-function keys besides the hypocentre's; {made} Syngine requests this run; USGS Mww centroid {:.1} km",
            usgs_centroid_km(q.id)
        );
        rows.push(Outcome {
            q,
            prelim,
            z,
            all: a,
            search_keys,
            requests: made,
        });
    }
    println!();
    println!(
        "| event | depth km | GCMT Mw | USGS Mww | Mwpd | Mww Z | Kagan Z | sta Z | Mww ZNE | Kagan ZNE | sta (ch) ZNE | W ends s | centroid Z / ZNE km | USGS centroid km | search keys (requests) |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    let depth = |d: Option<f64>| d.map_or("—".into(), |d| format!("{d:.0}"));
    for Outcome {
        q,
        prelim,
        z,
        all: a,
        search_keys,
        requests,
    } in &rows
    {
        println!(
            "| {} {} | {:.0} | {:.2} | {:.2} | {:.2} | {} | {:.0}° | {} | {} | {:.0}° | {} ({}) | {:.0} | {} / {} | {:.1} | {} ({}) |",
            q.id,
            q.place,
            q.hypo.depth_km,
            q.gcmt_mw(),
            q.usgs_mww(),
            prelim,
            fmt_opt(z.mww),
            z.kagan,
            z.n_sta,
            fmt_opt(a.mww),
            a.kagan,
            a.n_sta,
            a.n_ch,
            z.latency_s.max(a.latency_s),
            depth(z.depth_km),
            depth(a.depth_km),
            usgs_centroid_km(q.id),
            search_keys,
            requests
        );
    }
    let offsets: Vec<f64> = rows
        .iter()
        .filter_map(|r| r.z.depth_km.map(|d| (d - usgs_centroid_km(r.q.id)).abs()))
        .collect();
    println!(
        "median |centroid depth − USGS's| (verticals) over {}: {:.1} km",
        offsets.len(),
        median(&offsets)
    );
    let mut failed = check("Z", &rows, |r| &r.z);
    failed.extend(check("ZNE", &rows, |r| &r.all));
    if cache_dir().is_none() {
        let _ = std::fs::remove_dir_all(&temp_gf);
    }
    assert!(failed.is_empty(), "{failed:?}");
}

/// The geometry of the Green's-function convention fixture: a source on
/// the equator, 30 km deep, and a receiver at geocentric latitude 30°
/// whose geocentric distance is exactly 45°.
fn convention_geometry() -> (f64, f64, f64) {
    let lat_gc: f64 = 30.0;
    let lon = (45f64.to_radians().cos() / lat_gc.to_radians().cos())
        .acos()
        .to_degrees();
    (geographic_lat(lat_gc), lon, 30_000.0)
}

/// The tensor of the fixture, `[Mrr, Mtt, Mpp, Mrt, Mrp, Mtp]`, N·m.
const CONVENTION_MT: [f64; 6] = [1.0e19, -0.4e19, -0.6e19, 0.7e19, -0.3e19, 0.5e19];

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../qn-magnitude/tests/fixtures/wphase")
}

/// Syngine's Green's functions combined by `qn_magnitude::wphase` against
/// Syngine's own ZNE synthetic of the same tensor; with
/// `QN_WRITE_FIXTURE=1` both are written to
/// `crates/qn-magnitude/tests/fixtures/wphase/`.
#[test]
#[ignore = "needs the network: IRIS Syngine"]
fn syngine_conventions() {
    let client = SyngineClient::default();
    let (rlat, rlon, depth_m) = convention_geometry();
    let (delta, az, back_az) = geocentric_geometry(0.0, 0.0, rlat, rlon);
    assert!((delta - 45.0).abs() < 1e-9, "{delta}");
    let (dt, length) = (2.0, 1300.0);
    let key = GfKey::new("prem_a_10s", depth_m / 1000.0, delta, dt);
    let gf = syngine_greens(&client, &[key], length)
        .remove(0)
        .expect("Syngine's Green's functions");
    let syn = client
        .synthetic(&SyntheticRequest {
            model: "prem_a_10s".into(),
            source_lat: 0.0,
            source_lon: 0.0,
            depth_m: depth_m as u32,
            receivers: vec![(rlat, rlon)],
            moment_tensor: CONVENTION_MT,
            components: "ZNE".into(),
            dt_s: dt,
            length_s: length,
        })
        .expect("Syngine synthetic")
        .remove(0);
    let mine = gf.synthetic(CONVENTION_MT, az, back_az);
    let mut columns = Vec::new();
    for (c, comp) in ["Z", "N", "E"].iter().enumerate() {
        let tr = syn
            .iter()
            .find(|t| t.nslc.cha.ends_with(comp))
            .expect("component");
        let theirs: Vec<f64> = tr.data.iter().map(|v| f64::from(*v)).collect();
        let n = theirs.len().min(mine[c].len());
        let res: f64 = (0..n).map(|i| (mine[c][i] - theirs[i]).powi(2)).sum();
        let norm: f64 = theirs[..n].iter().map(|v| v * v).sum();
        let rel = (res / norm).sqrt();
        println!("{comp}: {n} samples, relative residual {rel:.2e}");
        assert!(rel < 1e-4, "{comp}: {rel}");
        columns.push(theirs);
    }
    if std::env::var_os("QN_WRITE_FIXTURE").is_some() {
        let dir = fixture_dir();
        std::fs::create_dir_all(&dir).expect("fixture dir");
        std::fs::write(
            dir.join("gf_prem_a_10s_d30000_x4500_t2000.qngf"),
            gf.to_bytes(),
        )
        .expect("write");
        let mut csv = String::from("z,n,e\n");
        for (z, (n, e)) in columns[0]
            .iter()
            .zip(columns[1].iter().zip(columns[2].iter()))
        {
            csv.push_str(&format!(
                "{:e},{:e},{:e}\n",
                *z as f32, *n as f32, *e as f32
            ));
        }
        std::fs::write(dir.join("syngine_zne.csv"), csv).expect("write");
        println!("written to {}", dir.display());
    }
}
