//! Stream lists: the Taiwan defaults, grouping, and search over discovered streams.

use std::collections::{BTreeMap, HashMap};

use qn_core::{Nslc, Station, StationId};
use qn_net::{StationQuery, StreamRequest};
use serde::Serialize;

use super::Actor;
use super::discovery::is_broadband_or_short;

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
        let local_meta = self.station_meta_lookup();
        let global = qn_net::global_catalog();
        let mut ranked: Vec<(u8, &Nslc)> = Vec::new();
        for nslc in &self.available_streams {
            if self.subscribed.binary_search(nslc).is_ok() {
                continue;
            }
            let sta = nslc.sta.to_ascii_uppercase();
            let net = nslc.net.to_ascii_uppercase();
            let cha = nslc.cha.to_ascii_uppercase();
            let loc = nslc.loc.to_ascii_uppercase();
            let rank = if sta == needle {
                0
            } else if sta.starts_with(&needle) {
                1
            } else if format!("{net}.{sta}").starts_with(&needle)
                || format!("{net}.{sta}.{loc}.{cha}").starts_with(&needle)
            {
                2
            } else if sta.contains(&needle)
                || net == needle
                || format!("{net}.{sta}.{loc}.{cha}").contains(&needle)
            {
                3
            } else {
                let sid = StationId::new(&nslc.net, &nslc.sta);
                let name = local_meta
                    .get(&sid)
                    .map(|s| s.name.as_str())
                    .or_else(|| {
                        global
                            .as_ref()
                            .and_then(|g| g.get(&sid))
                            .map(|e| e.name.as_str())
                    })
                    .unwrap_or("");
                if !name.is_empty() && name.to_ascii_uppercase().contains(&needle) {
                    4
                } else {
                    continue;
                }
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
        let mut grouped: BTreeMap<(String, String), Vec<&Nslc>> = BTreeMap::new();
        for nslc in &self.available_streams {
            grouped
                .entry((nslc.net.clone(), nslc.sta.clone()))
                .or_default()
                .push(nslc);
        }
        let local_meta = self.station_meta_lookup();
        let global = qn_net::global_catalog();
        let mut out = Vec::with_capacity(grouped.len());
        for ((net, sta), nslcs) in grouped {
            let sid = StationId::new(&net, &sta);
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
                net,
                sta,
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

pub(super) fn group_streams(nslcs: &[Nslc]) -> Vec<StreamRequest> {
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
}

pub(super) fn sort_unique(nslcs: &mut Vec<Nslc>) {
    nslcs.sort();
    nslcs.dedup();
}

#[cfg(test)]
mod tests {
    use super::*;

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
