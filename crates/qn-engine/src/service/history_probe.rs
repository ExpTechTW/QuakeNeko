//! History source queries and the station probe for a map region.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use qn_core::{ChannelInfo, Epoch, Nslc, Station, StationId};
use qn_net::{Area, DataRequest, FdsnClient, StationQuery, StreamFilter, WaveServerClient};
use serde::{Deserialize, Serialize};

use super::discovery::is_broadband_or_short;
use super::source_config::SourceProtocol;
use super::source_test::validate_http_base_url;

/// Source descriptor used to discover queryable stations in History mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorySourceQuery {
    pub id: String,
    #[serde(default)]
    pub protocol: SourceProtocol,
    pub endpoint: String,
    #[serde(default)]
    pub filter: String,
}

/// Discovered stations for one configured history source.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HistorySourceCatalog {
    pub id: String,
    pub stations: Vec<Station>,
    pub error: Option<String>,
}

/// One source and its selected channels for a multi-source historical fetch.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryFetchTarget {
    /// The page's source id (e.g. `earthscope-tw-fdsn`), for the report and logs.
    #[serde(default)]
    pub id: String,
    /// The source's display name, for the report.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub protocol: SourceProtocol,
    pub endpoint: String,
    #[serde(default)]
    pub filter: String,
    #[serde(default)]
    pub channels: Vec<Nslc>,
}

pub(super) fn keep_latest_station_epochs(mut stations: Vec<Station>, now: Epoch) -> Vec<Station> {
    for st in &mut stations {
        let mut by_key: BTreeMap<(String, String), ChannelInfo> = BTreeMap::new();
        for ch in st.channels.drain(..) {
            let key = (ch.loc.clone(), ch.cha.clone());
            let ch_active = ch.active_at(now);
            match by_key.get(&key) {
                Some(prev) => {
                    let prev_active = prev.active_at(now);
                    let better = (ch_active && !prev_active)
                        || (ch_active == prev_active && ch.start >= prev.start);
                    if better {
                        by_key.insert(key, ch);
                    }
                }
                None => {
                    by_key.insert(key, ch);
                }
            }
        }
        st.channels = by_key.into_values().collect();
    }
    stations.retain(|st| !st.channels.is_empty());
    stations.sort_by(|a, b| a.id.cmp(&b.id));
    stations
}

fn is_global_fdsn_archive(endpoint: &str) -> bool {
    let lower = endpoint.to_ascii_lowercase();
    const GLOBAL_HOSTS: &[&str] = &[
        "earthscope.org",
        "iris.edu",
        "gfz-potsdam.de",
        "gfz.de",
        "ethz.ch",
        "resif.fr",
        "ingv.it",
    ];
    GLOBAL_HOSTS.iter().any(|h| lower.contains(h))
}

fn taiwan_broadband_station_query(now: Epoch) -> StationQuery {
    StationQuery {
        channel: Some("BH?,HH?,SH?".into()),
        start: Some(now - 365.0 * 86_400.0),
        area: Some(Area::Rect {
            min_lat: 19.0,
            max_lat: 27.5,
            min_lon: 118.0,
            max_lon: 126.0,
        }),
        ..StationQuery::default()
    }
}

pub(super) fn history_fdsn_queries(
    endpoint: &str,
    sf: &StreamFilter,
    now: Epoch,
) -> Vec<StationQuery> {
    if !sf.is_empty() {
        sf.to_station_queries()
    } else if is_global_fdsn_archive(endpoint) {
        vec![taiwan_broadband_station_query(now)]
    } else {
        vec![StationQuery::default()]
    }
}

fn pick_probe_channel(st: &Station) -> Option<&ChannelInfo> {
    const PREF: [&str; 4] = ["BHZ", "HHZ", "SHZ", "EHZ"];
    for want in PREF {
        if let Some(ch) = st.channels.iter().find(|c| c.cha == want) {
            return Some(ch);
        }
    }
    st.channels
        .iter()
        .find(|c| c.cha.ends_with('Z'))
        .or_else(|| st.channels.first())
}

fn lon_in_range(lon: f64, min_lon: f64, max_lon: f64, full_world: bool) -> bool {
    if full_world {
        return true;
    }
    if min_lon <= max_lon {
        lon >= min_lon && lon <= max_lon
    } else {
        lon >= min_lon || lon <= max_lon
    }
}

#[allow(clippy::too_many_arguments)]
fn probe_one_history_source(
    src: &HistorySourceQuery,
    min_lat: f64,
    max_lat: f64,
    min_lon: f64,
    max_lon: f64,
    t0: Epoch,
    t1: Epoch,
    timeout: Duration,
) -> HistorySourceCatalog {
    const MAX_PROBE_CANDIDATES: usize = 60;
    const PROBE_CHUNK: usize = 20;

    let endpoint = src.endpoint.trim();
    if endpoint.is_empty() {
        return HistorySourceCatalog {
            id: src.id.clone(),
            stations: Vec::new(),
            error: Some("empty endpoint".into()),
        };
    }

    let lo_lat = min_lat.min(max_lat).clamp(-90.0, 90.0);
    let hi_lat = min_lat.max(max_lat).clamp(-90.0, 90.0);
    let full_world = (max_lon - min_lon).abs() >= 359.5;
    let mid_lat = 0.5 * (lo_lat + hi_lat);
    let mid_lon = if full_world {
        0.0
    } else if min_lon <= max_lon {
        0.5 * (min_lon + max_lon)
    } else {
        let span = (180.0 - min_lon) + (max_lon + 180.0);
        let m = min_lon + 0.5 * span;
        if m > 180.0 { m - 360.0 } else { m }
    };
    let mid_t = 0.5 * (t0 + t1);

    match src.protocol {
        SourceProtocol::Winston | SourceProtocol::Earthworm => {
            let client = WaveServerClient::new(endpoint).with_timeout(timeout);
            let Ok(entries) = client.menu() else {
                return HistorySourceCatalog {
                    id: src.id.clone(),
                    stations: Vec::new(),
                    error: Some("menu query failed".into()),
                };
            };
            let mut by_id: HashMap<StationId, Station> = HashMap::new();
            if src.protocol == SourceProtocol::Winston
                && let Ok(meta) = client.winston_channels()
            {
                for st in meta {
                    by_id.insert(st.id.clone(), st);
                }
            }
            let mut active: HashMap<StationId, Station> = HashMap::new();
            for entry in entries {
                if entry.end < t0 || entry.start > t1 {
                    continue;
                }
                if !is_broadband_or_short(&entry.nslc.cha) {
                    continue;
                }
                let sid = entry.nslc.station_id();
                let st = active.entry(sid.clone()).or_insert_with(|| {
                    if let Some(meta) = by_id.get(&sid) {
                        Station {
                            id: sid.clone(),
                            lat: meta.lat,
                            lon: meta.lon,
                            elev_m: meta.elev_m,
                            name: meta.name.clone(),
                            channels: Vec::new(),
                        }
                    } else if let Some(g) = qn_net::lookup_global_station(&sid) {
                        g.to_station()
                    } else {
                        Station {
                            id: sid.clone(),
                            lat: f64::NAN,
                            lon: f64::NAN,
                            elev_m: 0.0,
                            name: String::new(),
                            channels: Vec::new(),
                        }
                    }
                });
                if !st
                    .channels
                    .iter()
                    .any(|c| c.loc == entry.nslc.loc && c.cha == entry.nslc.cha)
                {
                    st.channels.push(ChannelInfo {
                        loc: entry.nslc.loc,
                        cha: entry.nslc.cha,
                        rate: 0.0,
                        ..ChannelInfo::default()
                    });
                }
            }
            let mut stations: Vec<Station> = active
                .into_values()
                .filter(|st| {
                    st.lat.is_finite()
                        && st.lon.is_finite()
                        && st.lat >= lo_lat
                        && st.lat <= hi_lat
                        && lon_in_range(st.lon, min_lon, max_lon, full_world)
                })
                .collect();
            stations.sort_by(|a, b| a.id.net.cmp(&b.id.net).then(a.id.sta.cmp(&b.id.sta)));
            HistorySourceCatalog {
                id: src.id.clone(),
                stations,
                error: None,
            }
        }
        SourceProtocol::Fdsn | SourceProtocol::Seedlink => {
            if let Err(err) = validate_http_base_url(endpoint) {
                return HistorySourceCatalog {
                    id: src.id.clone(),
                    stations: Vec::new(),
                    error: Some(err),
                };
            }
            let client = FdsnClient::new(endpoint).with_timeout(timeout);
            let rects: Vec<(f64, f64)> = if full_world {
                vec![(-180.0, 180.0)]
            } else if min_lon <= max_lon {
                vec![(min_lon, max_lon)]
            } else {
                vec![(min_lon, 180.0), (-180.0, max_lon)]
            };

            let mut raw = Vec::new();
            let mut last_err: Option<String> = None;
            for (r_min_lon, r_max_lon) in rects {
                let mut q = StationQuery {
                    channel: Some("BH?,HH?,SH?,EH?".into()),
                    start: Some(t0),
                    end: Some(t1),
                    area: Some(Area::Rect {
                        min_lat: lo_lat,
                        max_lat: hi_lat,
                        min_lon: r_min_lon,
                        max_lon: r_max_lon,
                    }),
                    include_restricted: Some(false),
                    ..StationQuery::default()
                };
                let res = match client.stations(&q) {
                    Err(qn_net::FdsnError::Http {
                        status: 400 | 410, ..
                    }) => {
                        q.include_restricted = None;
                        client.stations(&q)
                    }
                    other => other,
                };
                match res {
                    Ok(found) => raw.extend(found),
                    Err(err) => last_err = Some(err.to_string()),
                }
            }

            let mut candidates: Vec<Station> = keep_latest_station_epochs(raw, mid_t)
                .into_iter()
                .filter(|st| {
                    st.lat.is_finite()
                        && st.lon.is_finite()
                        && !st.channels.is_empty()
                        && st.lat >= lo_lat
                        && st.lat <= hi_lat
                        && lon_in_range(st.lon, min_lon, max_lon, full_world)
                })
                .collect();

            if candidates.is_empty() {
                return HistorySourceCatalog {
                    id: src.id.clone(),
                    stations: Vec::new(),
                    error: last_err,
                };
            }

            // Keep candidates closest to the map centre so wide views stay fast.
            let cos_lat = mid_lat.to_radians().cos().abs().max(0.1);
            candidates.sort_by(|a, b| {
                let da = (a.lat - mid_lat).hypot((a.lon - mid_lon) * cos_lat);
                let db = (b.lat - mid_lat).hypot((b.lon - mid_lon) * cos_lat);
                da.total_cmp(&db)
            });
            candidates.truncate(MAX_PROBE_CANDIDATES);

            // Ground-truth 2-second dataselect POST probe: only stations that
            // actually return waveform samples inside `[t0, t1]` are kept.
            let probe_t0 = t0 + ((t1 - t0) * 0.25).min(60.0);
            let probe_t1 = (probe_t0 + 2.0).min(t1).max(probe_t0 + 1.0);
            let reqs: Vec<DataRequest> = candidates
                .iter()
                .filter_map(|st| {
                    let ch = pick_probe_channel(st)?;
                    let nslc = Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha);
                    Some(DataRequest::from_nslc(&nslc, probe_t0, probe_t1))
                })
                .collect();

            let verified_ids: HashSet<StationId> = std::thread::scope(|scope| {
                let handles: Vec<_> = reqs
                    .chunks(PROBE_CHUNK)
                    .map(|chunk| {
                        let c = client.clone();
                        scope.spawn(move || {
                            let mut ok = HashSet::new();
                            if let Ok(traces) = c.dataselect(chunk) {
                                for tr in traces {
                                    if !tr.data.is_empty() {
                                        ok.insert(tr.nslc.station_id());
                                    }
                                }
                            }
                            ok
                        })
                    })
                    .collect();
                let mut merged = HashSet::new();
                for h in handles {
                    if let Ok(part) = h.join() {
                        merged.extend(part);
                    }
                }
                merged
            });

            let mut verified: Vec<Station> = candidates
                .into_iter()
                .filter(|st| verified_ids.contains(&st.id))
                .collect();
            verified.sort_by(|a, b| a.id.net.cmp(&b.id.net).then(a.id.sta.cmp(&b.id.sta)));
            HistorySourceCatalog {
                id: src.id.clone(),
                stations: verified,
                error: None,
            }
        }
    }
}

/// Probes all configured history sources concurrently for stations inside
/// `[min_lat, max_lat]` × `[min_lon, max_lon]` that actually have waveform data
/// during `[t0, t1]` (verified via a lightweight 2 s bulk `dataselect` POST).
#[allow(clippy::too_many_arguments)]
pub fn probe_history_region(
    sources: &[HistorySourceQuery],
    min_lat: f64,
    max_lat: f64,
    min_lon: f64,
    max_lon: f64,
    t0: Epoch,
    t1: Epoch,
    timeout: Duration,
) -> Vec<HistorySourceCatalog> {
    if !(t0.is_finite() && t1.is_finite() && t1 > t0) {
        return sources
            .iter()
            .map(|s| HistorySourceCatalog {
                id: s.id.clone(),
                stations: Vec::new(),
                error: Some("invalid time range".into()),
            })
            .collect();
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = sources
            .iter()
            .map(|src| {
                scope.spawn(move || {
                    probe_one_history_source(
                        src, min_lat, max_lat, min_lon, max_lon, t0, t1, timeout,
                    )
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join().unwrap_or_else(|_| HistorySourceCatalog {
                    id: String::new(),
                    stations: Vec::new(),
                    error: Some("region probe panicked".into()),
                })
            })
            .collect()
    })
}
