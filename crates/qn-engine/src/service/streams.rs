//! Stream lists: the Taiwan defaults, grouping, and search over discovered streams.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use qn_core::{Nslc, Station, StationId};
use qn_net::{FdsnClient, FdsnError, GlobalStationCatalog, StationQuery, StreamRequest};
use serde::Serialize;

use super::Actor;
use super::discovery::is_broadband_or_short;
use super::stations_meta::station_codes;

/// One station advertised by connected SeedLink servers (`INFO STREAMS`),
/// enriched with coordinates and site name from FDSN or the global catalog.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AvailableServerStation {
    pub net: String,
    pub sta: String,
    pub name: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub channels: Vec<String>,
    pub subscribed: bool,
}

pub(super) fn station_query_for(channels: &[Nslc]) -> Option<StationQuery> {
    if channels.is_empty() {
        return None;
    }
    let mut nets: Vec<String> = channels.iter().map(|n| n.net.clone()).collect();
    let mut stas: Vec<String> = channels.iter().map(|n| n.sta.clone()).collect();
    let mut chas: Vec<String> = channels.iter().map(|n| n.cha.clone()).collect();
    nets.sort();
    nets.dedup();
    stas.sort();
    stas.dedup();
    chas.sort();
    chas.dedup();
    Some(StationQuery {
        network: Some(nets.join(",")),
        station: Some(stas.join(",")),
        channel: (chas.len() <= 32).then(|| chas.join(",")),
        ..StationQuery::default()
    })
}

/// Keeps each station under its own network and within ExpTech's 32-code
/// limit. A comma-separated network and station list would form a cross product.
pub(super) fn station_queries_for(channels: &[Nslc]) -> Vec<StationQuery> {
    const MAX_STATIONS_PER_QUERY: usize = 32;
    let mut networks: BTreeMap<&str, BTreeMap<&str, Vec<&Nslc>>> = BTreeMap::new();
    for channel in channels {
        networks
            .entry(&channel.net)
            .or_default()
            .entry(&channel.sta)
            .or_default()
            .push(channel);
    }
    let mut queries = Vec::new();
    for stations in networks.into_values() {
        let stations: Vec<_> = stations.into_values().collect();
        for batch in stations.chunks(MAX_STATIONS_PER_QUERY) {
            let channels: Vec<_> = batch.iter().flatten().map(|&n| n.clone()).collect();
            queries.extend(station_query_for(&channels));
        }
    }
    queries
}

/// Asks `queries` one after another and hands each answer to `each`, the last
/// one with `true`. When none has reached the server, the rest are not sent:
/// each of them would wait for the same timeout.
pub(super) fn ask_stations(
    client: &FdsnClient,
    queries: &[StationQuery],
    mut each: impl FnMut(&StationQuery, Result<Vec<Station>, FdsnError>, bool),
) {
    let mut reached = false;
    for (i, query) in queries.iter().enumerate() {
        let answer = client.stations(query);
        reached |= !matches!(answer, Err(FdsnError::Transport(_)));
        let last = !reached || i + 1 == queries.len();
        each(query, answer, last);
        if last {
            return;
        }
    }
}

/// The station query when a source names no streams: Taiwan broadband
/// (`TW`, `BH?`).
pub(super) fn tw_broadband_query() -> StationQuery {
    StationQuery {
        network: Some("TW".into()),
        channel: Some("BH?".into()),
        ..StationQuery::default()
    }
}

/// `TW.*.*.BH?` or `IU.TATO.00.BH?`. Other networks, location `10`, and
/// non-broadband channels are left out.
pub fn is_taiwan_stream(n: &Nslc) -> bool {
    let bytes = n.cha.as_bytes();
    let broadband = bytes.len() == 3
        && bytes[0].eq_ignore_ascii_case(&b'B')
        && bytes[1].eq_ignore_ascii_case(&b'H');
    if !broadband {
        return false;
    }
    if n.net.eq_ignore_ascii_case("TW") {
        return true;
    }
    n.net.eq_ignore_ascii_case("IU") && n.sta.eq_ignore_ascii_case("TATO") && n.loc == "00"
}

/// Regional default subset used when a SeedLink source leaves its filter empty
/// on a large global relay (> [`MAX_AUTO_DISCOVER_CHANNELS`]), so Taiwan and
/// nearby ExpTech / IU stations are preferred over arbitrary alphabetical
/// networks (`1E`, `3A`, `4O`, ...).
///
/// [`MAX_AUTO_DISCOVER_CHANNELS`]: super::MAX_AUTO_DISCOVER_CHANNELS
pub(super) fn is_regional_default_stream(n: &Nslc) -> bool {
    if is_taiwan_stream(n) {
        return true;
    }
    if n.net.eq_ignore_ascii_case("ET") && is_broadband_or_short(&n.cha) {
        return true;
    }
    let bytes = n.cha.as_bytes();
    let broadband = bytes.len() == 3
        && bytes[0].eq_ignore_ascii_case(&b'B')
        && bytes[1].eq_ignore_ascii_case(&b'H');
    broadband
        && n.net.eq_ignore_ascii_case("IU")
        && n.loc == "00"
        && matches!(
            n.sta.to_ascii_uppercase().as_str(),
            "MAJO" | "GUMO" | "INCN"
        )
}

/// Stations used when `INFO STREAMS` fails: the BATS broadband sites and
/// `IU.TATO.00.BH?`.
pub fn taiwan_fallback_streams() -> Vec<Nslc> {
    const STATIONS: &[&str] = &["KMNB", "NACB", "SSLB", "TPUB", "TWGB", "YHNB", "YULB"];
    let mut out = Vec::with_capacity(STATIONS.len() * 3 + 3);
    for sta in STATIONS {
        for cha in ["BHE", "BHN", "BHZ"] {
            out.push(Nslc::new("TW", sta, "", cha));
        }
    }
    for cha in ["BH1", "BH2", "BHZ"] {
        out.push(Nslc::new("IU", "TATO", "00", cha));
    }
    out
}

/// The eight vertical channels of [`taiwan_fallback_streams`].
pub fn taiwan_bhz() -> Vec<Nslc> {
    taiwan_fallback_streams()
        .into_iter()
        .filter(|n| n.cha == "BHZ")
        .collect()
}

impl Actor {
    /// Station metadata by id: what the engines learned (the shared
    /// registry), overridden by this engine's own stations.
    fn station_meta_lookup(&self) -> HashMap<StationId, Station> {
        let mut by_id: HashMap<StationId, Station> = self
            .station_registry
            .snapshot()
            .into_iter()
            .map(|st| (st.id.clone(), st))
            .collect();
        for st in &self.stations {
            by_id.insert(st.id.clone(), st.clone());
        }
        by_id
    }

    pub(super) fn search_available_streams(&self, query: &str, limit: usize) -> Vec<Nslc> {
        let needle = query.trim().to_ascii_uppercase();
        if needle.is_empty() || limit == 0 {
            return Vec::new();
        }
        let max_items = limit.min(200);
        let mut code = String::new();
        let mut site_names = SiteNameMatch::new(self, &needle);
        let mut ranked: Vec<(u8, &Nslc)> = Vec::new();
        for nslc in &self.available_streams {
            if self.subscribed.binary_search(nslc).is_ok() {
                continue;
            }
            let rank = match code_rank(nslc, &needle, &mut code) {
                Some(rank) => rank,
                None if site_names.matches(nslc) => 4,
                None => continue,
            };
            ranked.push((rank, nslc));
        }
        ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        ranked
            .into_iter()
            .take(max_items)
            .map(|(_, n)| n.clone())
            .collect()
    }

    pub(super) fn list_available_stations(&self) -> Vec<AvailableServerStation> {
        let mut grouped: BTreeMap<(&str, &str), Vec<&Nslc>> = BTreeMap::new();
        for nslc in &self.available_streams {
            grouped.entry(station_codes(nslc)).or_default().push(nslc);
        }
        let local_meta = self.station_meta_lookup();
        let global = qn_net::global_catalog();
        let mut out = Vec::with_capacity(grouped.len());
        for ((net, sta), nslcs) in grouped {
            let sid = StationId::new(net, sta);
            let local = local_meta.get(&sid);
            let glob = global.as_ref().and_then(|g| g.get(&sid));
            let (lat, lon) = match local {
                Some(st) if st.lat.is_finite() && st.lon.is_finite() => {
                    (Some(st.lat), Some(st.lon))
                }
                _ => match glob {
                    Some(g) if g.lat.is_finite() && g.lon.is_finite() => (Some(g.lat), Some(g.lon)),
                    _ => (None, None),
                },
            };
            let name = local
                .map(|st| st.name.as_str())
                .filter(|s| !s.is_empty() && *s != sta)
                .or_else(|| glob.map(|g| g.name.as_str()).filter(|s| !s.is_empty()))
                .unwrap_or("")
                .to_string();
            let subscribed = nslcs
                .iter()
                .any(|n| self.subscribed.binary_search(n).is_ok());
            let channels = nslcs.into_iter().map(ToString::to_string).collect();
            out.push(AvailableServerStation {
                net: net.to_string(),
                sta: sta.to_string(),
                name,
                lat,
                lon,
                channels,
                subscribed,
            });
        }
        out
    }
}

/// How the code of `nslc` matches `needle` (in ASCII upper case): 0 for the
/// station code, 1 for a prefix of it, 2 for a prefix of
/// `NET.STA.LOC.CHA`, 3 for any part of that; `None` otherwise. `code` is
/// scratch space for the upper-case code.
fn code_rank(nslc: &Nslc, needle: &str, code: &mut String) -> Option<u8> {
    code.clear();
    for (i, part) in [&nslc.net, &nslc.sta, &nslc.loc, &nslc.cha]
        .into_iter()
        .enumerate()
    {
        if i > 0 {
            code.push('.');
        }
        code.push_str(part);
    }
    code.make_ascii_uppercase();
    let sta_start = nslc.net.len() + 1;
    let sta = &code[sta_start..sta_start + nslc.sta.len()];
    if sta == needle {
        Some(0)
    } else if sta.starts_with(needle) {
        Some(1)
    } else if code.starts_with(needle) {
        Some(2)
    } else if code.contains(needle) {
        Some(3)
    } else {
        None
    }
}

/// Station metadata by id ([`Actor::station_meta_lookup`]) and the global
/// catalogue.
type SiteLookup = (
    HashMap<StationId, Station>,
    Option<Arc<GlobalStationCatalog>>,
);

/// Whether the site name of a stream's station holds the search text: the
/// name of this engine's station, else the shared registry's, else the
/// global catalogue's. The lookup is built when first needed, and a
/// station's answer is kept for its next streams.
struct SiteNameMatch<'a> {
    actor: &'a Actor,
    needle: &'a str,
    lookup: Option<SiteLookup>,
    last: Option<(&'a Nslc, bool)>,
}

impl<'a> SiteNameMatch<'a> {
    fn new(actor: &'a Actor, needle: &'a str) -> Self {
        Self {
            actor,
            needle,
            lookup: None,
            last: None,
        }
    }

    fn matches(&mut self, nslc: &'a Nslc) -> bool {
        if let Some((prev, hit)) = self.last
            && prev.net == nslc.net
            && prev.sta == nslc.sta
        {
            return hit;
        }
        let actor = self.actor;
        let (local, global) = self
            .lookup
            .get_or_insert_with(|| (actor.station_meta_lookup(), qn_net::global_catalog()));
        let sid = nslc.station_id();
        let name = local
            .get(&sid)
            .map(|s| s.name.as_str())
            .or_else(|| {
                global
                    .as_ref()
                    .and_then(|g| g.get(&sid))
                    .map(|e| e.name.as_str())
            })
            .unwrap_or("");
        let hit = !name.is_empty() && name.to_ascii_uppercase().contains(self.needle);
        self.last = Some((nslc, hit));
        hit
    }
}

pub(super) fn group_streams(nslcs: &[Nslc]) -> Vec<StreamRequest> {
    let mut ordered: Vec<&Nslc> = nslcs.iter().collect();
    ordered.sort();
    let mut out: Vec<StreamRequest> = Vec::new();
    for n in ordered {
        // Sorted, so the streams of one station follow each other.
        if let Some(req) = out.last_mut()
            && req.net == n.net
            && req.sta == n.sta
        {
            let sel = n.seedlink_selector();
            if !req.selectors.contains(&sel) {
                req.selectors.push(sel);
            }
        } else {
            out.push(StreamRequest::from_nslc(n));
        }
    }
    out
}

pub(super) fn sort_unique(nslcs: &mut Vec<Nslc>) {
    nslcs.sort();
    nslcs.dedup();
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;
    use std::time::Duration;

    use crossbeam_channel::unbounded;

    use crate::service::{EngineConfig, ManualClock};

    /// A loopback station service: each request target gets the status and
    /// body `answer` has for it. Returns its base URL and the targets it saw.
    pub(in crate::service) fn mock_stations(
        answer: fn(&str) -> (u16, &'static str),
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&log);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let head: Vec<String> = BufReader::new(&stream)
                    .lines()
                    .map_while(Result::ok)
                    .take_while(|line| !line.is_empty())
                    .collect();
                let target = head
                    .first()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or_default()
                    .to_string();
                let (status, body) = answer(&target);
                seen.lock().unwrap().push(target);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Reply\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (url, log)
    }

    /// The queries after a failed one are still asked, unless no server was
    /// reached at all: then each would wait for the same timeout.
    #[test]
    fn ask_stations_stops_only_when_no_server_is_there() {
        let queries: Vec<StationQuery> = ["X1", "X2", "X3"]
            .map(|net| StationQuery {
                network: Some(net.into()),
                ..StationQuery::default()
            })
            .to_vec();
        let run = |url: &str| {
            let client = FdsnClient::new_with_timeout(url, Duration::from_secs(5));
            let mut answers = Vec::new();
            ask_stations(&client, &queries, |query, answer, last| {
                answers.push((query.network.clone().unwrap(), answer.is_ok(), last));
            });
            answers
        };
        let (url, _) = mock_stations(|target| {
            if target.contains("network=X1") {
                (500, "down")
            } else {
                (204, "")
            }
        });
        assert_eq!(
            run(&url),
            [
                ("X1".into(), false, false),
                ("X2".into(), true, false),
                ("X3".into(), true, true)
            ]
        );
        assert_eq!(run("http://127.0.0.1:1"), [("X1".into(), false, true)]);
    }

    /// An actor with no worker threads or sources.
    fn actor() -> Actor {
        let (events, _) = unbounded();
        let (jobs, _) = unbounded();
        let (analysis_tx, _) = unbounded();
        let analysis = std::thread::spawn(|| {});
        Actor::new(
            EngineConfig::default(),
            Arc::new(ManualClock::new(1.7e9)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        )
    }

    fn located(net: &str, sta: &str, name: &str) -> Station {
        Station {
            id: StationId::new(net, sta),
            lat: 24.0,
            lon: 121.0,
            elev_m: 0.0,
            name: name.into(),
            channels: Vec::new(),
        }
    }

    #[test]
    fn station_queries_for_isolates_networks_and_batches_stations() {
        let channels = vec![
            Nslc::new("ET", "TAO1", "00", "EHZ"),
            Nslc::new("IU", "TATO", "00", "BHZ"),
            Nslc::new("ET", "TAO1", "00", "SHZ"),
        ];
        let queries = station_queries_for(&channels);
        assert_eq!(queries.len(), 2);
        assert_eq!(queries[0].network.as_deref(), Some("ET"));
        assert_eq!(queries[0].station.as_deref(), Some("TAO1"));
        assert_eq!(queries[0].channel.as_deref(), Some("EHZ,SHZ"));
        assert_eq!(queries[1].network.as_deref(), Some("IU"));
        assert_eq!(queries[1].station.as_deref(), Some("TATO"));
        assert_eq!(queries[1].channel.as_deref(), Some("BHZ"));

        let mut many = Vec::new();
        for i in 0..33 {
            many.push(Nslc::new("TW", &format!("S{i:02}"), "", "BHZ"));
        }
        let queries = station_queries_for(&many);
        assert_eq!(queries.len(), 2);
        assert_eq!(queries[0].station.as_ref().unwrap().split(',').count(), 32);
        assert_eq!(queries[1].station.as_deref(), Some("S32"));
    }

    /// Ranks: station code equal (0), station code prefix (1), `NET.STA`
    /// or full-code prefix (2), substring of the code (3), then site name
    /// (4); ties in code order, ASCII case ignored, subscribed streams
    /// left out. A site name comes from this engine's station, else the
    /// shared registry's, even when this engine's is empty.
    #[test]
    fn stream_search_ranks_code_matches_before_site_names() {
        let mut actor = actor();
        let n = Nslc::new;
        let mut streams = vec![
            n("QZ", "AB", "", "HHZ"),
            n("QZ", "ABC", "", "HHZ"),
            n("QZ", "ABD", "", "HHZ"),
            n("AB", "XYZ", "", "HHZ"),
            n("qz", "cab", "", "hhz"),
            n("QZ", "XYZ", "AB", "HHZ"),
            n("QZ", "NAME", "", "HHZ"),
            n("QZ", "NAME", "", "HHE"),
            n("QZ", "REG", "", "HHZ"),
            n("QZ", "SHAD", "", "HHZ"),
            n("QZ", "SHAD", "", "HHE"),
            n("QZ", "NONE", "", "HHZ"),
        ];
        streams.sort();
        actor.available_streams = streams;
        actor.subscribed = vec![n("QZ", "ABD", "", "HHZ")];
        actor.stations = vec![
            located("QZ", "NAME", "Abbey Road"),
            located("QZ", "SHAD", ""),
        ];
        actor.station_registry.record(&[
            located("QZ", "REG", "Grab Hill"),
            located("QZ", "SHAD", "Abc"),
            located("QZ", "NAME", "Other"),
        ]);
        let search = |query: &str, limit: usize| -> Vec<String> {
            actor
                .search_available_streams(query, limit)
                .iter()
                .map(ToString::to_string)
                .collect()
        };
        let by_rank = [
            "QZ.AB..HHZ",
            "QZ.ABC..HHZ",
            "AB.XYZ..HHZ",
            "QZ.XYZ.AB.HHZ",
            "qz.cab..hhz",
            "QZ.NAME..HHE",
            "QZ.NAME..HHZ",
            "QZ.REG..HHZ",
        ];
        assert_eq!(search("ab", 50), by_rank);
        assert_eq!(search(" AB ", 50), by_rank);
        assert_eq!(search("ab", 3), by_rank[..3]);
        assert_eq!(search("qz.ab", 50), ["QZ.AB..HHZ", "QZ.ABC..HHZ"]);
        assert_eq!(search("QZ.XYZ.A", 50), ["QZ.XYZ.AB.HHZ"]);
        assert_eq!(search("cab", 50), ["qz.cab..hhz"]);
        assert_eq!(search("Z.c", 50), ["qz.cab..hhz"]);
        assert_eq!(search("road", 50), ["QZ.NAME..HHE", "QZ.NAME..HHZ"]);
        assert_eq!(search("other", 50), Vec::<String>::new());
        assert_eq!(
            search("hhz", 50),
            [
                "AB.XYZ..HHZ",
                "QZ.AB..HHZ",
                "QZ.ABC..HHZ",
                "QZ.NAME..HHZ",
                "QZ.NONE..HHZ",
                "QZ.REG..HHZ",
                "QZ.SHAD..HHZ",
                "QZ.XYZ.AB.HHZ",
                "qz.cab..hhz",
            ]
        );
        assert!(search("  ", 50).is_empty());
        assert!(search("ab", 0).is_empty());

        // At most 200 results.
        actor.available_streams = (0..250)
            .map(|i| n("QZ", &format!("S{i:03}"), "", "HHZ"))
            .collect();
        let many: Vec<String> = actor
            .search_available_streams("qz", 500)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(many.len(), 200);
        assert_eq!(many[0], "QZ.S000..HHZ");
        assert_eq!(many[199], "QZ.S199..HHZ");
    }

    #[test]
    fn taiwan_filter_keeps_only_the_broadband_set() {
        assert!(is_taiwan_stream(&Nslc::new("TW", "NACB", "", "BHZ")));
        assert!(is_taiwan_stream(&Nslc::new("TW", "TATO", "", "BHE")));
        assert!(is_taiwan_stream(&Nslc::new("IU", "TATO", "00", "BH1")));
        assert!(!is_taiwan_stream(&Nslc::new("IU", "TATO", "10", "BHZ")));
        assert!(!is_taiwan_stream(&Nslc::new("IU", "TATO", "", "BHZ")));
        assert!(!is_taiwan_stream(&Nslc::new("IU", "ANMO", "00", "BHZ")));
        assert!(!is_taiwan_stream(&Nslc::new("TW", "NACB", "", "HHZ")));
        assert!(!is_taiwan_stream(&Nslc::new("GE", "WLF", "", "BHZ")));
    }

    #[test]
    fn fallback_lists_the_known_stations_and_tato() {
        let streams = taiwan_fallback_streams();
        for sta in ["KMNB", "NACB", "SSLB", "TPUB", "TWGB", "YHNB", "YULB"] {
            assert!(streams.contains(&Nslc::new("TW", sta, "", "BHZ")), "{sta}");
        }
        assert!(streams.contains(&Nslc::new("IU", "TATO", "00", "BHZ")));
        assert!(streams.iter().all(is_taiwan_stream));
        assert!(streams.iter().all(|n| n.loc != "10"));
        let bhz = taiwan_bhz();
        assert_eq!(bhz.len(), 8);
        assert!(bhz.iter().all(|n| n.cha == "BHZ"));
    }

    /// Numbers below the one it is called with, the same for the same `seed`.
    pub(in crate::service) fn random(mut seed: u64) -> impl FnMut(usize) -> usize {
        move |below| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % below
        }
    }

    /// `n` streams of few codes, so that many are equal or share a station.
    pub(in crate::service) fn random_streams(
        rand: &mut impl FnMut(usize) -> usize,
        n: usize,
    ) -> Vec<Nslc> {
        (0..n)
            .map(|_| {
                Nslc::new(
                    ["TW", "IU", "XX"][rand(3)],
                    ["NACB", "TATO", "YULB", "A"][rand(4)],
                    ["", "00", "10"][rand(3)],
                    ["BHZ", "BHN", "HHZ"][rand(3)],
                )
            })
            .collect()
    }

    /// The requests are those of a search for the station of every stream.
    #[test]
    fn random_streams_are_grouped_as_by_a_search() {
        let searched = |nslcs: &[Nslc]| {
            let mut ordered = nslcs.to_vec();
            ordered.sort();
            let mut out: Vec<StreamRequest> = Vec::new();
            for n in ordered {
                let sel = n.seedlink_selector();
                if let Some(req) = out.iter_mut().find(|r| r.net == n.net && r.sta == n.sta) {
                    if !req.selectors.contains(&sel) {
                        req.selectors.push(sel);
                    }
                } else {
                    out.push(StreamRequest::from_nslc(&n));
                }
            }
            out
        };
        let mut rand = random(1);
        for round in 0..300 {
            let nslcs = random_streams(&mut rand, round % 40);
            assert_eq!(
                format!("{:?}", group_streams(&nslcs)),
                format!("{:?}", searched(&nslcs))
            );
        }
    }

    #[test]
    fn selectors_for_one_station_are_grouped() {
        let reqs = group_streams(&[
            Nslc::new("TW", "NACB", "", "BHZ"),
            Nslc::new("TW", "NACB", "", "BHE"),
            Nslc::new("IU", "TATO", "00", "BHZ"),
        ]);
        assert_eq!(reqs.len(), 2);
        let nacb = reqs.iter().find(|r| r.sta == "NACB").unwrap();
        assert_eq!(nacb.net, "TW");
        assert!(nacb.selectors.contains(&"--BHZ".to_string()));
        assert!(nacb.selectors.contains(&"--BHE".to_string()));
        let tato = reqs.iter().find(|r| r.sta == "TATO").unwrap();
        assert_eq!(tato.selectors, vec!["00BHZ".to_string()]);
    }
}
