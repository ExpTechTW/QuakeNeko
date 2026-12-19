//! 加入全球測站: the open global broadband stations a distant event's
//! teleseismic magnitudes read when the workspace holds few distant ones.
//!
//! The station service is asked for the vertical broadband channels of the
//! global networks ([`NETWORKS`], [`CHANNELS`]) operating at the origin time
//! within [`MIN_DISTANCE_DEG`]–[`MAX_DISTANCE_DEG`] of the epicentre
//! ([`station_query`]). Each station offers one channel, and of stations
//! sharing a site ([`COLOCATED_KM`]) only one ([`candidates`]); at most
//! [`MAX_STATIONS`] are taken for azimuthal coverage
//! ([`select`]): [`AZIMUTH_BINS`] bins round the epicentre, filled round-robin,
//! each bin's station nearest the middle of the distance range first.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use qn_core::{ChannelInfo, Hypocenter, Nslc, Station, StationId, geo};
use qn_net::{Area, StationQuery};

/// The open global broadband networks asked for, in the order a tie between
/// two equally placed stations is broken: IU (GSN, USGS ASL), II (GSN,
/// IDA), then IC (China–US), CU (Caribbean) and GT (Global Telemetered).
pub const NETWORKS: [&str; 5] = ["IU", "II", "IC", "CU", "GT"];

/// The vertical channels asked for, preferred first: broadband at 20–40 Hz,
/// else high broadband at 80–100 Hz for a station without one.
pub const CHANNELS: [&str; 2] = ["BHZ", "HHZ"];

/// The nearest epicentral distance taken, degrees: Ms_BB's minimum (the
/// teleseismic scales read nothing nearer).
pub const MIN_DISTANCE_DEG: f64 = 2.0;

/// The farthest epicentral distance taken, degrees: mb and mB_BB's maximum
/// (beyond it P is diffracted round the core).
pub const MAX_DISTANCE_DEG: f64 = 100.0;

/// At most this many stations are added at once: enough for a network mean
/// in every azimuth, few enough to fetch in a minute.
pub const MAX_STATIONS: usize = 30;

/// Azimuth bins round the epicentre, 30° each.
pub const AZIMUTH_BINS: usize = 12;

/// Two stations this close, kilometres, share a site (a second
/// installation, or a test station such as II.XPFO beside II.PFO): they
/// record the same thing, so only one is offered.
pub const COLOCATED_KM: f64 = 5.0;

/// The location codes of a channel, preferred first: the primary sensor
/// (`00`), the blank code, the secondary sensor (`10`); any other code comes
/// after them, in code order.
const LOCATION_ORDER: [&str; 3] = ["00", "", "10"];

/// Distances to the middle of the range are compared to this step, degrees,
/// so co-located stations tie and the network order decides between them.
const DISTANCE_STEP_DEG: f64 = 0.1;

/// The station query of [`station_query`] for an origin at `hypo`: the
/// networks, the channels, epochs covering the origin time, the annulus.
/// Channel level: coordinates and epochs, no responses.
pub fn station_query(hypo: &Hypocenter) -> StationQuery {
    StationQuery {
        network: Some(NETWORKS.join(",")),
        channel: Some(CHANNELS.join(",")),
        start: Some(hypo.time),
        end: Some(hypo.time),
        area: Some(Area::Circle {
            lat: hypo.lat,
            lon: hypo.lon,
            min_radius: MIN_DISTANCE_DEG,
            max_radius: MAX_DISTANCE_DEG,
        }),
        ..StationQuery::default()
    }
}

/// One station that may be added: its channel, where it lies from the
/// epicentre, and the station with that channel's epoch at the origin time
/// as its only channel.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub station: Station,
    pub nslc: Nslc,
    pub distance_deg: f64,
    /// Degrees clockwise from north, from the epicentre to the station.
    pub azimuth_deg: f64,
}

impl Candidate {
    /// The azimuth bin, `0..AZIMUTH_BINS`.
    pub fn bin(&self) -> usize {
        azimuth_bin(self.azimuth_deg)
    }

    fn network_rank(&self) -> usize {
        network_rank(&self.nslc.net)
    }

    /// The distance from the middle of the range, in [`DISTANCE_STEP_DEG`].
    fn off_middle(&self) -> i64 {
        let middle = 0.5 * (MIN_DISTANCE_DEG + MAX_DISTANCE_DEG);
        ((self.distance_deg - middle).abs() / DISTANCE_STEP_DEG).round() as i64
    }
}

/// The bin of azimuth `az` (degrees, any turn).
fn azimuth_bin(az: f64) -> usize {
    let width = 360.0 / AZIMUTH_BINS as f64;
    let turned = az.rem_euclid(360.0);
    ((turned / width).floor() as usize).min(AZIMUTH_BINS - 1)
}

/// `net`'s place in [`NETWORKS`]: IU first, II second, the others after.
fn network_rank(net: &str) -> usize {
    match net {
        "IU" => 0,
        "II" => 1,
        _ => 2,
    }
}

/// `loc`'s place in [`LOCATION_ORDER`]; any other code after them.
fn location_rank(loc: &str) -> usize {
    LOCATION_ORDER
        .iter()
        .position(|l| *l == loc)
        .unwrap_or(LOCATION_ORDER.len())
}

/// `cha`'s place in [`CHANNELS`]; `None` for any other channel.
fn channel_rank(cha: &str) -> Option<usize> {
    CHANNELS.iter().position(|c| *c == cha)
}

/// The order two channels of one station are preferred in: BHZ before HHZ
/// ([`CHANNELS`]), then by location ([`LOCATION_ORDER`]), then by location
/// code.
fn channel_order(a: &ChannelInfo, b: &ChannelInfo) -> Ordering {
    let rank = |c: &ChannelInfo| {
        (
            channel_rank(&c.cha).unwrap_or(usize::MAX),
            location_rank(&c.loc),
        )
    };
    rank(a).cmp(&rank(b)).then_with(|| a.loc.cmp(&b.loc))
}

/// Every station of `stations` that may be added for an origin at `hypo`,
/// one per `NET.STA`, in code order: one of [`NETWORKS`], with coordinates,
/// [`MIN_DISTANCE_DEG`]–[`MAX_DISTANCE_DEG`] from the epicentre, and a
/// [`CHANNELS`] channel whose epoch covers the origin time; its preferred
/// such channel ([`channel_order`]: BHZ, falling back to HHZ only when the
/// station has no BHZ). A station listed twice (two epochs, two answers)
/// counts once with all its channels. Of stations sharing a site
/// ([`COLOCATED_KM`]) one is kept ([`drop_colocated`]).
pub fn candidates(stations: &[Station], hypo: &Hypocenter) -> Vec<Candidate> {
    if !(hypo.time.is_finite() && hypo.lat.is_finite() && hypo.lon.is_finite()) {
        return Vec::new();
    }
    let mut by_id: BTreeMap<StationId, Station> = BTreeMap::new();
    for station in stations {
        if !NETWORKS.contains(&station.id.net.as_str()) {
            continue;
        }
        by_id
            .entry(station.id.clone())
            .and_modify(|known| {
                if !(known.lat.is_finite() && known.lon.is_finite()) {
                    known.lat = station.lat;
                    known.lon = station.lon;
                    known.elev_m = station.elev_m;
                }
                known.channels.extend(station.channels.iter().cloned());
            })
            .or_insert_with(|| station.clone());
    }
    let mut out = Vec::new();
    for (id, station) in by_id {
        if !(station.lat.is_finite() && station.lon.is_finite()) {
            continue;
        }
        let distance_deg = geo::distance_deg(hypo.lat, hypo.lon, station.lat, station.lon);
        if !(MIN_DISTANCE_DEG..=MAX_DISTANCE_DEG).contains(&distance_deg) {
            continue;
        }
        let Some(channel) = station
            .channels
            .iter()
            .filter(|c| channel_rank(&c.cha).is_some() && c.active_at(hypo.time))
            .min_by(|a, b| channel_order(a, b))
            .cloned()
        else {
            continue;
        };
        let nslc = Nslc::new(&id.net, &id.sta, &channel.loc, &channel.cha);
        let azimuth_deg = geo::azimuth_deg(hypo.lat, hypo.lon, station.lat, station.lon);
        out.push(Candidate {
            station: Station {
                channels: vec![channel],
                ..station
            },
            nslc,
            distance_deg,
            azimuth_deg,
        });
    }
    drop_colocated(out)
}

/// `list` (in code order) without the stations that share a site
/// ([`COLOCATED_KM`]) with a better one: IU before II before the other
/// networks, then a station before its test installation ([`test_of`]),
/// then the one nearer the middle of the distance range, then by code. The
/// kept stations stay in their order.
fn drop_colocated(list: Vec<Candidate>) -> Vec<Candidate> {
    let colocated = |a: &Candidate, b: &Candidate| {
        geo::distance_km(a.station.lat, a.station.lon, b.station.lat, b.station.lon) <= COLOCATED_KM
    };
    let tests: Vec<bool> = list
        .iter()
        .map(|c| list.iter().any(|o| test_of(c, o) && colocated(c, o)))
        .collect();
    let mut order: Vec<usize> = (0..list.len()).collect();
    order.sort_by(|&a, &b| {
        let (x, y) = (&list[a], &list[b]);
        x.network_rank()
            .cmp(&y.network_rank())
            .then(tests[a].cmp(&tests[b]))
            .then_with(|| x.off_middle().cmp(&y.off_middle()))
            .then_with(|| x.nslc.cmp(&y.nslc))
    });
    let mut kept: Vec<usize> = Vec::new();
    for i in order {
        if !kept.iter().any(|&k| colocated(&list[i], &list[k])) {
            kept.push(i);
        }
    }
    let kept: BTreeSet<usize> = kept.into_iter().collect();
    list.into_iter()
        .enumerate()
        .filter_map(|(i, c)| kept.contains(&i).then_some(c))
        .collect()
}

/// Whether `a` is a test installation of `b`: `b`'s code with an `X`
/// before it, in the same network (II.XPFO of II.PFO).
fn test_of(a: &Candidate, b: &Candidate) -> bool {
    a.nslc.net == b.nslc.net && a.nslc.sta.strip_prefix('X') == Some(b.nslc.sta.as_str())
}

/// At most [`MAX_STATIONS`] of `candidates` for azimuthal coverage, leaving
/// out the stations in `in_scope`: the candidates go into [`AZIMUTH_BINS`]
/// bins by azimuth; within a bin the station nearest the middle of the
/// distance range comes first (to [`DISTANCE_STEP_DEG`]), IU before II
/// before the other networks on a tie, then by code; the bins are then
/// taken round-robin from north clockwise, one station from each non-empty
/// bin per round, until the cap or the candidates run out.
pub fn select(candidates: &[Candidate], in_scope: &BTreeSet<StationId>) -> Vec<Candidate> {
    let mut bins: Vec<Vec<&Candidate>> = vec![Vec::new(); AZIMUTH_BINS];
    for candidate in candidates {
        if !in_scope.contains(&candidate.nslc.station_id()) {
            bins[candidate.bin()].push(candidate);
        }
    }
    for bin in &mut bins {
        bin.sort_by(|a, b| {
            a.off_middle()
                .cmp(&b.off_middle())
                .then_with(|| a.network_rank().cmp(&b.network_rank()))
                .then_with(|| a.nslc.cmp(&b.nslc))
        });
    }
    let mut chosen = Vec::new();
    let mut round = 0;
    while chosen.len() < MAX_STATIONS {
        let mut took = false;
        for bin in &bins {
            if chosen.len() >= MAX_STATIONS {
                break;
            }
            if let Some(candidate) = bin.get(round) {
                chosen.push((*candidate).clone());
                took = true;
            }
        }
        if !took {
            break;
        }
        round += 1;
    }
    chosen
}

/// How many of `candidates` lie outside `in_scope`: what [`select`] could
/// still add.
pub fn remaining(candidates: &[Candidate], in_scope: &BTreeSet<StationId>) -> usize {
    candidates
        .iter()
        .filter(|c| !in_scope.contains(&c.nslc.station_id()))
        .count()
}

/// What a set of stations covers: the distance range, degrees, and how many
/// of the [`AZIMUTH_BINS`] bins hold at least one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coverage {
    pub min_deg: f64,
    pub max_deg: f64,
    pub bins: usize,
}

/// The [`Coverage`] of `stations`; `None` without any.
pub fn coverage(stations: &[Candidate]) -> Option<Coverage> {
    let min_deg = stations.iter().map(|c| c.distance_deg).reduce(f64::min)?;
    let max_deg = stations.iter().map(|c| c.distance_deg).reduce(f64::max)?;
    let bins: BTreeSet<usize> = stations.iter().map(Candidate::bin).collect();
    Some(Coverage {
        min_deg,
        max_deg,
        bins: bins.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::Epoch;

    const T: Epoch = 1_797_598_485.853;

    fn hypo() -> Hypocenter {
        Hypocenter {
            time: T,
            lat: 0.0,
            lon: 0.0,
            depth_km: 10.0,
        }
    }

    fn channel(loc: &str, cha: &str) -> ChannelInfo {
        ChannelInfo {
            loc: loc.into(),
            cha: cha.into(),
            rate: 40.0,
            dip: -90.0,
            start: Some(T - 1.0e8),
            end: None,
            ..ChannelInfo::default()
        }
    }

    /// A station `deg` degrees from the epicentre (0°, 0°) at azimuth `az`,
    /// with `channels`.
    fn at(net: &str, sta: &str, deg: f64, az: f64, channels: Vec<ChannelInfo>) -> Station {
        let (lat, lon) = geo::destination(0.0, 0.0, az, deg * geo::KM_PER_DEG);
        Station {
            channels,
            ..Station::new(net, sta, lat, lon, 0.0)
        }
    }

    fn bhz(net: &str, sta: &str, deg: f64, az: f64) -> Station {
        at(net, sta, deg, az, vec![channel("00", "BHZ")])
    }

    fn codes(list: &[Candidate]) -> Vec<String> {
        list.iter().map(|c| c.nslc.to_string()).collect()
    }

    #[test]
    fn the_query_asks_for_the_networks_channels_epoch_and_annulus() {
        let q = station_query(&hypo());
        assert_eq!(q.network.as_deref(), Some("IU,II,IC,CU,GT"));
        assert_eq!(q.channel.as_deref(), Some("BHZ,HHZ"));
        assert_eq!((q.start, q.end), (Some(T), Some(T)));
        assert_eq!(q.location, None, "every location code");
        assert_eq!(
            q.area,
            Some(Area::Circle {
                lat: 0.0,
                lon: 0.0,
                min_radius: 2.0,
                max_radius: 100.0,
            })
        );
    }

    #[test]
    fn azimuths_fall_in_thirty_degree_bins() {
        assert_eq!(azimuth_bin(0.0), 0);
        assert_eq!(azimuth_bin(29.999), 0);
        assert_eq!(azimuth_bin(30.0), 1);
        assert_eq!(azimuth_bin(359.9), 11);
        assert_eq!(azimuth_bin(360.0), 0);
        assert_eq!(azimuth_bin(-15.0), 11);
    }

    /// The distance window, the networks, channels operating at the origin,
    /// coordinates, one channel per station.
    #[test]
    fn candidates_keep_the_global_networks_in_the_window() {
        let mut retired = channel("00", "BHZ");
        retired.end = Some(T - 10.0);
        let mut future = channel("00", "BHZ");
        future.start = Some(T + 10.0);
        let mut nowhere = bhz("IU", "NOWH", 50.0, 10.0);
        nowhere.lat = f64::NAN;
        let stations = vec![
            bhz("IU", "NEAR", 1.9, 10.0),
            bhz("IU", "EDGE", 2.05, 10.0),
            bhz("IU", "MID", 51.0, 10.0),
            bhz("IU", "FAR", 99.95, 10.0),
            bhz("IU", "BEYD", 100.1, 10.0),
            bhz("TW", "NACB", 50.0, 10.0),
            at("IU", "RETR", 50.0, 10.0, vec![retired]),
            at("IU", "LATE", 50.0, 10.0, vec![future]),
            at("IU", "HORZ", 50.0, 10.0, vec![channel("00", "BH1")]),
            nowhere,
            bhz("GT", "LBTB", 40.0, 200.0),
            bhz("CU", "ANWB", 40.0, 250.0),
            bhz("IC", "BJT", 40.0, 300.0),
            bhz("II", "KDAK", 40.0, 330.0),
        ];
        let found = candidates(&stations, &hypo());
        assert_eq!(
            codes(&found),
            [
                "CU.ANWB.00.BHZ",
                "GT.LBTB.00.BHZ",
                "IC.BJT.00.BHZ",
                "II.KDAK.00.BHZ",
                "IU.EDGE.00.BHZ",
                "IU.FAR.00.BHZ",
                "IU.MID.00.BHZ",
            ]
        );
        let mid = found.iter().find(|c| c.nslc.sta == "MID").unwrap();
        assert!(
            (mid.distance_deg - 51.0).abs() < 1e-6,
            "{}",
            mid.distance_deg
        );
        assert!((mid.azimuth_deg - 10.0).abs() < 1e-6, "{}", mid.azimuth_deg);
        assert_eq!(mid.bin(), 0);
        assert_eq!(mid.station.channels.len(), 1);
        assert_eq!(candidates(&stations, &Hypocenter::default()), Vec::new());
    }

    /// BHZ wherever a station has one (00 before blank before 10 before the
    /// rest); HHZ only for a station without BHZ.
    #[test]
    fn bhz_is_preferred_and_hhz_is_the_fallback() {
        let stations = vec![
            at(
                "IU",
                "BOTH",
                50.0,
                0.0,
                vec![channel("00", "HHZ"), channel("10", "BHZ")],
            ),
            at(
                "IU",
                "LOCS",
                50.0,
                40.0,
                vec![
                    channel("60", "BHZ"),
                    channel("10", "BHZ"),
                    channel("", "BHZ"),
                    channel("00", "BHZ"),
                ],
            ),
            at(
                "IU",
                "BLNK",
                50.0,
                80.0,
                vec![
                    channel("20", "BHZ"),
                    channel("10", "BHZ"),
                    channel("", "BHZ"),
                ],
            ),
            at(
                "IU",
                "ODDS",
                50.0,
                120.0,
                vec![channel("70", "BHZ"), channel("60", "BHZ")],
            ),
            at(
                "II",
                "HHON",
                50.0,
                160.0,
                vec![channel("10", "HHZ"), channel("00", "HHZ")],
            ),
        ];
        let found = candidates(&stations, &hypo());
        assert_eq!(
            codes(&found),
            [
                "II.HHON.00.HHZ",
                "IU.BLNK..BHZ",
                "IU.BOTH.10.BHZ",
                "IU.LOCS.00.BHZ",
                "IU.ODDS.60.BHZ",
            ]
        );
        // A station listed twice counts once with every channel.
        let split = vec![
            at("IU", "TWCE", 50.0, 0.0, vec![channel("00", "HHZ")]),
            at("IU", "TWCE", 50.0, 0.0, vec![channel("00", "BHZ")]),
        ];
        assert_eq!(codes(&candidates(&split, &hypo())), ["IU.TWCE.00.BHZ"]);
    }

    /// Round-robin over the azimuth bins, the station nearest the middle of
    /// the range (51°) first in each bin.
    #[test]
    fn selection_fills_the_bins_round_robin_nearest_the_middle_first() {
        let stations = vec![
            bhz("IU", "N1", 30.0, 5.0),
            bhz("IU", "N2", 55.0, 10.0),
            bhz("IU", "N3", 90.0, 20.0),
            bhz("IU", "E1", 20.0, 95.0),
            bhz("IU", "E2", 70.0, 100.0),
            bhz("IU", "S1", 45.0, 185.0),
        ];
        let found = candidates(&stations, &hypo());
        let chosen = select(&found, &BTreeSet::new());
        // Round 1: bin 0 (N2, 4° off the middle), bin 3 (E2, 19°), bin 6 (S1);
        // round 2: bin 0 (N1, 21°), bin 3 (E1, 31°); round 3: bin 0 (N3, 39°).
        assert_eq!(
            codes(&chosen),
            [
                "IU.N2.00.BHZ",
                "IU.E2.00.BHZ",
                "IU.S1.00.BHZ",
                "IU.N1.00.BHZ",
                "IU.E1.00.BHZ",
                "IU.N3.00.BHZ",
            ]
        );
        let cover = coverage(&chosen).unwrap();
        assert_eq!(cover.bins, 3);
        assert!((cover.min_deg - 20.0).abs() < 1e-6 && (cover.max_deg - 90.0).abs() < 1e-6);
        assert_eq!(coverage(&[]), None);
    }

    /// On a tie (to 0.1°) IU comes before II before the others, then by
    /// code.
    #[test]
    fn ties_go_to_iu_then_ii_then_the_others() {
        // One bin, apart in azimuth (hundreds of kilometres).
        let stations = vec![
            bhz("CU", "AAA", 51.0, 5.0),
            bhz("GT", "BBB", 51.02, 10.0),
            bhz("II", "ZZZ", 51.04, 15.0),
            bhz("IU", "YYY", 50.98, 20.0),
            bhz("IC", "CCC", 51.0, 25.0),
        ];
        let found = candidates(&stations, &hypo());
        let chosen = select(&found, &BTreeSet::new());
        assert_eq!(
            codes(&chosen),
            [
                "IU.YYY.00.BHZ",
                "II.ZZZ.00.BHZ",
                "CU.AAA.00.BHZ",
                "GT.BBB.00.BHZ",
                "IC.CCC.00.BHZ",
            ]
        );
    }

    /// Of stations sharing a site one is offered: IU before II before the
    /// others, a station before its test installation, then the one nearer
    /// the middle of the range. Stations farther apart than 5 km both stay,
    /// and a code that merely starts with X (IU.XMAS) is no test station.
    #[test]
    fn co_located_stations_count_once() {
        let km = |k: f64| k / geo::KM_PER_DEG;
        let stations = vec![
            // A test installation at the same place as its station.
            bhz("II", "XPFO", 71.17, 61.1),
            bhz("II", "PFO", 71.17, 61.1),
            // IU wins 3 km away even though II is nearer the middle.
            bhz("II", "NEAR", 51.0, 120.0),
            bhz("IU", "FARR", 51.0 + km(3.0), 120.0),
            // Same rank: the one nearer the middle.
            bhz("CU", "ONE", 60.0, 200.0),
            bhz("GT", "TWO", 60.0 + km(4.0), 200.0),
            // 10 km apart: both.
            bhz("IC", "AAA", 40.0, 300.0),
            bhz("IC", "BBB", 40.0 + km(10.0), 300.0),
            bhz("IU", "XMAS", 30.0, 330.0),
        ];
        let found = candidates(&stations, &hypo());
        assert_eq!(
            codes(&found),
            [
                "CU.ONE.00.BHZ",
                "IC.AAA.00.BHZ",
                "IC.BBB.00.BHZ",
                "II.PFO.00.BHZ",
                "IU.FARR.00.BHZ",
                "IU.XMAS.00.BHZ",
            ]
        );
        // A test installation alone is a station like any other.
        assert_eq!(
            codes(&candidates(&[bhz("II", "XPFO", 71.0, 61.0)], &hypo())),
            ["II.XPFO.00.BHZ"]
        );
    }

    /// Stations already in the scope are left out, whatever channel the
    /// scope holds of them.
    #[test]
    fn stations_in_the_scope_are_skipped() {
        let stations = vec![
            bhz("IU", "MAJO", 20.0, 200.0),
            bhz("II", "ERM", 22.0, 210.0),
            bhz("IU", "TATO", 30.0, 230.0),
        ];
        let found = candidates(&stations, &hypo());
        let in_scope: BTreeSet<StationId> = [StationId::new("IU", "MAJO")].into();
        let chosen = select(&found, &in_scope);
        assert_eq!(codes(&chosen), ["IU.TATO.00.BHZ", "II.ERM.00.BHZ"]);
        assert_eq!(remaining(&found, &in_scope), 2);
        let all: BTreeSet<StationId> = found.iter().map(|c| c.nslc.station_id()).collect();
        assert!(select(&found, &all).is_empty());
        assert_eq!(remaining(&found, &all), 0);
    }

    /// Never more than the cap: forty stations in four bins give thirty,
    /// every bin's best before any bin's next; the bins first in azimuth
    /// order give the last round's two.
    #[test]
    fn at_most_thirty_stations_are_chosen() {
        let stations: Vec<Station> = (0..40)
            .map(|i| {
                let az = 90.0 * f64::from(i % 4) + 5.0;
                let deg = 10.0 + 2.0 * f64::from(i);
                bhz("IU", &format!("S{i:02}"), deg, az)
            })
            .collect();
        let found = candidates(&stations, &hypo());
        assert_eq!(found.len(), 40);
        let chosen = select(&found, &BTreeSet::new());
        assert_eq!(chosen.len(), MAX_STATIONS);
        for (round, four) in chosen.chunks(4).enumerate() {
            let bins: Vec<usize> = four.iter().map(Candidate::bin).collect();
            let want: &[usize] = if round < 7 { &[0, 3, 6, 9] } else { &[0, 3] };
            assert_eq!(bins, want, "round {round}");
        }
        // Within each bin the chosen are the bin's nearest the middle.
        for bin in [0, 3, 6, 9] {
            let mut all: Vec<&Candidate> = found.iter().filter(|c| c.bin() == bin).collect();
            all.sort_by_key(|c| c.off_middle());
            let taken: Vec<&Candidate> = chosen.iter().filter(|c| c.bin() == bin).collect();
            let best: Vec<&Nslc> = all[..taken.len()].iter().map(|c| &c.nslc).collect();
            let got: Vec<&Nslc> = taken.iter().map(|c| &c.nslc).collect();
            assert_eq!(got, best, "bin {bin}");
        }
    }
}
