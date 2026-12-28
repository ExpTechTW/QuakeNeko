//! History source queries and the station probe for a map region.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use qn_core::{ChannelInfo, Epoch, Nslc, Station, StationId};
use qn_net::{
    Area, DataRequest, FdsnClient, StationQuery, StreamFilter, WaveServerClient, WaveServerSession,
};
use serde::{Deserialize, Serialize};

use crate::sources::{HistorySourceQuery, SourceProtocol};

use super::discovery::{STATION_QUERY_CHANNELS, is_broadband_or_short, is_velocity};
use super::source_test::validate_http_base_url;

/// Discovered stations for one configured history source.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HistorySourceCatalog {
    pub id: String,
    pub stations: Vec<Station>,
    pub error: Option<String>,
}

impl HistorySourceCatalog {
    /// No stations from source `id`, because of `error`.
    fn failed(id: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            stations: Vec::new(),
            error: Some(error.into()),
        }
    }
}

/// Runs `f` on each of `items`, one scoped thread each, and returns the
/// results in item order; an item whose thread panicked gets `on_panic`.
pub(super) fn scoped_map<I, R>(
    items: I,
    f: impl Fn(I::Item) -> R + Sync,
    on_panic: impl Fn(I::Item) -> R,
) -> Vec<R>
where
    I: IntoIterator,
    I::Item: Copy + Send,
    R: Send,
{
    let f = &f;
    std::thread::scope(|scope| {
        let handles: Vec<_> = items
            .into_iter()
            .map(|item| (item, scope.spawn(move || f(item))))
            .collect();
        handles
            .into_iter()
            .map(|(item, handle)| handle.join().unwrap_or_else(|_| on_panic(item)))
            .collect()
    })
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
        channel: Some(STATION_QUERY_CHANNELS.into()),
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
        return HistorySourceCatalog::failed(&src.id, "empty endpoint");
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
            let mut session = match WaveServerSession::new(&client) {
                Ok(s) => s,
                Err(_) => return HistorySourceCatalog::failed(&src.id, "menu query failed"),
            };
            let Ok(entries) = session.menu() else {
                return HistorySourceCatalog::failed(&src.id, "menu query failed");
            };
            let mut by_id: HashMap<StationId, Station> = HashMap::new();
            if src.protocol == SourceProtocol::Winston
                && let Ok(meta) = session.winston_channels()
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
                return HistorySourceCatalog::failed(&src.id, err);
            }
            let client = FdsnClient::new_with_timeout(endpoint, timeout);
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
                    channel: Some(STATION_QUERY_CHANNELS.into()),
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

            // Keep the candidates closest to the map centre so wide views stay
            // fast, those with a seismometer first.
            let cos_lat = mid_lat.to_radians().cos().abs().max(0.1);
            candidates.sort_by(|a, b| {
                let da = (a.lat - mid_lat).hypot((a.lon - mid_lon) * cos_lat);
                let db = (b.lat - mid_lat).hypot((b.lon - mid_lon) * cos_lat);
                da.total_cmp(&db)
            });
            candidates.sort_by_key(|st| !st.channels.iter().any(|c| is_velocity(&c.cha)));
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

            let verified_ids: HashSet<StationId> = scoped_map(
                reqs.chunks(PROBE_CHUNK),
                |chunk| {
                    let mut ok = HashSet::new();
                    if let Ok(traces) = client.dataselect(chunk) {
                        for tr in traces {
                            if !tr.data.is_empty() {
                                ok.insert(tr.nslc.station_id());
                            }
                        }
                    }
                    ok
                },
                |_| HashSet::new(),
            )
            .into_iter()
            .flatten()
            .collect();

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
            .map(|s| HistorySourceCatalog::failed(&s.id, "invalid time range"))
            .collect();
    }
    scoped_map(
        sources,
        |src| probe_one_history_source(src, min_lat, max_lat, min_lon, max_lon, t0, t1, timeout),
        |_| HistorySourceCatalog::failed("", "region probe panicked"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Results come back in item order, each from its own thread; a thread
    /// that panics gets the fallback for its item.
    #[test]
    fn scoped_map_keeps_the_order_and_replaces_panics() {
        let items = [3_u64, 1, 4, 1, 5];
        let out = scoped_map(
            &items,
            |&n| {
                assert_ne!(n, 4, "a worker panics");
                (n * 10, std::thread::current().id())
            },
            |&n| (n + 1000, std::thread::current().id()),
        );
        let values: Vec<u64> = out.iter().map(|(v, _)| *v).collect();
        assert_eq!(values, [30, 10, 1004, 10, 50]);
        let caller = std::thread::current().id();
        assert!(
            out.iter()
                .enumerate()
                .all(|(i, (_, id))| (*id == caller) == (i == 2))
        );
        assert!(scoped_map(Vec::<u8>::new(), |n| n, |n| n).is_empty());
    }
}
