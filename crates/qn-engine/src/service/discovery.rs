//! SeedLink `INFO STREAMS` discovery, its disk cache, and source stream discovery.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use qn_core::{Nslc, Station};
use qn_net::{FdsnClient, SeedLinkConn, StationQuery, StreamFilter, StreamInfo, WaveServerClient};

use super::MAX_AUTO_DISCOVER_CHANNELS;
use super::jobs::DiscoverHostItem;
use super::source_config::{DataSourceConfig, SourceProtocol};
use super::streams::{
    is_regional_default_stream, is_taiwan_stream, sort_unique, taiwan_fallback_streams,
};

#[derive(serde::Serialize, serde::Deserialize)]
struct SeedlinkInfoCacheFile {
    fetched_at_unix: u64,
    streams: Vec<StreamInfo>,
}

pub(super) fn normalize_host_key(host: &str) -> String {
    host.trim().to_ascii_lowercase()
}

fn is_loopback_host(host: &str) -> bool {
    let bare = host.trim();
    let name = if let Some(rest) = bare.strip_prefix('[') {
        rest.split(']').next().unwrap_or(rest)
    } else {
        bare.rsplit_once(':').map_or(bare, |(h, _)| h)
    };
    let lower = name.to_ascii_lowercase();
    lower == "localhost" || lower == "::1" || lower.starts_with("127.")
}

fn seedlink_cache_path(cache_dir: &Path, host: &str) -> PathBuf {
    let safe: String = normalize_host_key(host)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    cache_dir
        .join("seedlink_streams")
        .join(format!("{safe}.json"))
}

pub(super) fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Small SeedLink servers (<= 500 streams) respond to `INFO STREAMS` in
/// milliseconds on the same reused TCP socket, so cap their startup cache
/// lifetime to 5 minutes to pick up renamed/new stations promptly while keeping
/// the full TTL for huge global rings like EarthScope.
const SMALL_SEEDLINK_CACHE_MAX_STREAMS: usize = 500;
const SMALL_SEEDLINK_CACHE_MAX_SECS: u64 = 5 * 60;

fn read_seedlink_cache(cache_dir: &Path, host: &str, ttl: Duration) -> Option<Vec<StreamInfo>> {
    if ttl.is_zero() || is_loopback_host(host) {
        return None;
    }
    let path = seedlink_cache_path(cache_dir, host);
    let raw = std::fs::read(&path).ok()?;
    let cached: SeedlinkInfoCacheFile = serde_json::from_slice(&raw).ok()?;
    if cached.streams.is_empty() {
        return None;
    }
    let effective_ttl = if cached.streams.len() <= SMALL_SEEDLINK_CACHE_MAX_STREAMS {
        ttl.as_secs().min(SMALL_SEEDLINK_CACHE_MAX_SECS)
    } else {
        ttl.as_secs()
    };
    let age = now_unix_secs().saturating_sub(cached.fetched_at_unix);
    if age > effective_ttl {
        return None;
    }
    Some(cached.streams)
}

fn write_seedlink_cache(cache_dir: &Path, host: &str, streams: &[StreamInfo]) {
    if streams.is_empty() || is_loopback_host(host) {
        return;
    }
    let path = seedlink_cache_path(cache_dir, host);
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let payload = SeedlinkInfoCacheFile {
        fetched_at_unix: now_unix_secs(),
        streams: streams.to_vec(),
    };
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

fn filter_seedlink_streams(
    list: &[StreamInfo],
    config: &DataSourceConfig,
) -> (Vec<Nslc>, Option<String>) {
    let filter = StreamFilter::parse(&config.filter);
    let mut streams: Vec<Nslc> = list
        .iter()
        .filter(|s| s.kind == 'D' || s.kind == '\0')
        .map(|s| s.nslc())
        .filter(|n| {
            if !filter.is_empty() {
                filter.matches(n)
            } else if config.discover_taiwan {
                is_taiwan_stream(n)
            } else {
                is_broadband_or_short(&n.cha)
            }
        })
        .collect();
    if streams.is_empty() && !filter.is_empty() {
        streams = filter.exact_nslcs();
    }
    sort_unique(&mut streams);
    if filter.is_empty() && !config.discover_taiwan && streams.len() > MAX_AUTO_DISCOVER_CHANNELS {
        let regional: Vec<Nslc> = streams
            .iter()
            .filter(|n| is_regional_default_stream(n))
            .cloned()
            .collect();
        if !regional.is_empty() {
            streams = regional;
        }
        if streams.len() > MAX_AUTO_DISCOVER_CHANNELS {
            streams.truncate(MAX_AUTO_DISCOVER_CHANNELS);
        }
    }
    if streams.is_empty() {
        let msg = if config.discover_taiwan && filter.is_empty() {
            "discovery returned no Taiwan streams".to_string()
        } else {
            format!("{}: no matching streams found", config.name)
        };
        (Vec::new(), Some(msg))
    } else {
        (streams, None)
    }
}

fn data_nslcs_from_info(list: &[StreamInfo]) -> Vec<Nslc> {
    let mut out: Vec<Nslc> = list
        .iter()
        .filter(|s| s.kind == 'D' || s.kind == '\0')
        .map(StreamInfo::nslc)
        .collect();
    sort_unique(&mut out);
    out
}

pub(super) fn discover_seedlink_host(
    host: &str,
    sources: &[(usize, DataSourceConfig)],
    timeout: Duration,
    cache_dir: Option<&Path>,
    cache_ttl: Duration,
    cancel: &AtomicBool,
) -> (Vec<DiscoverHostItem>, Vec<Nslc>, Option<SeedLinkConn>) {
    if host.is_empty() {
        let items = sources
            .iter()
            .map(|(idx, _)| DiscoverHostItem {
                source_idx: *idx,
                streams: Vec::new(),
                warning: None,
                error: Some("empty SeedLink host".into()),
            })
            .collect();
        return (items, Vec::new(), None);
    }

    if let Some(dir) = cache_dir
        && let Some(cached) = read_seedlink_cache(dir, host, cache_ttl)
    {
        log::info!(
            "seedlink: using cached INFO STREAMS for {host} ({} streams)",
            cached.len()
        );
        let all_streams = data_nslcs_from_info(&cached);
        let items = sources
            .iter()
            .map(|(idx, cfg)| {
                let (streams, error) = filter_seedlink_streams(&cached, cfg);
                DiscoverHostItem {
                    source_idx: *idx,
                    streams,
                    warning: None,
                    error,
                }
            })
            .collect();
        return (items, all_streams, None);
    }

    match qn_net::list_streams_keep_conn(host, timeout, cancel) {
        Ok((list, conn)) => {
            if let Some(dir) = cache_dir {
                write_seedlink_cache(dir, host, &list);
            }
            let all_streams = data_nslcs_from_info(&list);
            let items = sources
                .iter()
                .map(|(idx, cfg)| {
                    let (streams, error) = filter_seedlink_streams(&list, cfg);
                    DiscoverHostItem {
                        source_idx: *idx,
                        streams,
                        warning: None,
                        error,
                    }
                })
                .collect();
            (items, all_streams, Some(conn))
        }
        Err(err) => {
            if let Some(dir) = cache_dir
                && let Some(stale) =
                    read_seedlink_cache(dir, host, Duration::from_secs(u64::MAX / 2))
            {
                let all_streams = data_nslcs_from_info(&stale);
                let items = sources
                    .iter()
                    .map(|(idx, cfg)| {
                        let (streams, error) = filter_seedlink_streams(&stale, cfg);
                        DiscoverHostItem {
                            source_idx: *idx,
                            streams,
                            warning: Some(format!(
                                "{}: INFO STREAMS failed ({err}); using cached stream list",
                                cfg.name
                            )),
                            error,
                        }
                    })
                    .collect();
                return (items, all_streams, None);
            }
            let items = sources
                .iter()
                .map(|(idx, cfg)| {
                    let filter = StreamFilter::parse(&cfg.filter);
                    let exact = filter.exact_nslcs();
                    if !exact.is_empty() {
                        let warn = format!(
                            "{}: INFO STREAMS failed ({err}); subscribing explicit filter channels",
                            cfg.name
                        );
                        DiscoverHostItem {
                            source_idx: *idx,
                            streams: exact,
                            warning: Some(warn),
                            error: None,
                        }
                    } else if cfg.discover_taiwan {
                        let warn =
                            format!("INFO STREAMS failed ({err}); using the fallback station list");
                        DiscoverHostItem {
                            source_idx: *idx,
                            streams: taiwan_fallback_streams(),
                            warning: Some(warn),
                            error: None,
                        }
                    } else {
                        DiscoverHostItem {
                            source_idx: *idx,
                            streams: Vec::new(),
                            warning: None,
                            error: Some(format!("{host}: {err}")),
                        }
                    }
                })
                .collect();
            (items, Vec::new(), None)
        }
    }
}

pub(super) fn is_broadband_or_short(cha: &str) -> bool {
    let bytes = cha.as_bytes();
    bytes.len() == 3
        && matches!(bytes[0], b'B' | b'H' | b'E' | b'S')
        && matches!(bytes[1], b'H' | b'L' | b'N')
}

pub(super) fn discover_source_streams(
    config: &DataSourceConfig,
    timeout: Duration,
) -> (Vec<Nslc>, Vec<Station>, Option<String>, Option<String>) {
    let filter = StreamFilter::parse(&config.filter);
    match config.protocol {
        SourceProtocol::Seedlink => {
            let host = config.effective_host();
            if host.is_empty() {
                return (
                    Vec::new(),
                    Vec::new(),
                    None,
                    Some("empty SeedLink host".into()),
                );
            }
            match qn_net::list_streams(&host, timeout) {
                Ok(list) => {
                    let mut streams: Vec<Nslc> = list
                        .iter()
                        .filter(|s| s.kind == 'D' || s.kind == '\0')
                        .map(|s| s.nslc())
                        .filter(|n| {
                            if !filter.is_empty() {
                                filter.matches(n)
                            } else if config.discover_taiwan {
                                is_taiwan_stream(n)
                            } else {
                                is_broadband_or_short(&n.cha)
                            }
                        })
                        .collect();
                    if streams.is_empty() && !filter.is_empty() {
                        streams = filter.exact_nslcs();
                    }
                    sort_unique(&mut streams);
                    if filter.is_empty()
                        && !config.discover_taiwan
                        && streams.len() > MAX_AUTO_DISCOVER_CHANNELS
                    {
                        let regional: Vec<Nslc> = streams
                            .iter()
                            .filter(|n| is_regional_default_stream(n))
                            .cloned()
                            .collect();
                        if !regional.is_empty() {
                            streams = regional;
                        }
                        if streams.len() > MAX_AUTO_DISCOVER_CHANNELS {
                            streams.truncate(MAX_AUTO_DISCOVER_CHANNELS);
                        }
                    }
                    if streams.is_empty() {
                        let msg = if config.discover_taiwan && filter.is_empty() {
                            "discovery returned no Taiwan streams".to_string()
                        } else {
                            format!("{}: no matching streams found", config.name)
                        };
                        (Vec::new(), Vec::new(), None, Some(msg))
                    } else {
                        (streams, Vec::new(), None, None)
                    }
                }
                Err(err) => {
                    let exact = filter.exact_nslcs();
                    if !exact.is_empty() {
                        let warn = format!(
                            "{}: INFO STREAMS failed ({err}); subscribing explicit filter channels",
                            config.name
                        );
                        (exact, Vec::new(), Some(warn), None)
                    } else if config.discover_taiwan {
                        let warn =
                            format!("INFO STREAMS failed ({err}); using the fallback station list");
                        (taiwan_fallback_streams(), Vec::new(), Some(warn), None)
                    } else {
                        (Vec::new(), Vec::new(), None, Some(format!("{host}: {err}")))
                    }
                }
            }
        }
        SourceProtocol::Fdsn => {
            let Some(url) = config.effective_fdsn() else {
                return (Vec::new(), Vec::new(), None, Some("empty FDSN URL".into()));
            };
            let client = FdsnClient::new(url).with_timeout(timeout);
            let queries = if filter.is_empty() {
                vec![StationQuery {
                    network: Some("TW".into()),
                    channel: Some("BH?".into()),
                    ..Default::default()
                }]
            } else {
                filter.to_station_queries()
            };
            let mut stations = Vec::new();
            for q in &queries {
                match client.stations(q) {
                    Ok(mut found) => stations.append(&mut found),
                    Err(err) => {
                        return (Vec::new(), Vec::new(), None, Some(format!("{url}: {err}")));
                    }
                }
            }
            let mut streams = Vec::new();
            for st in &stations {
                for ch in &st.channels {
                    let nslc = Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha);
                    if filter.is_empty() || filter.matches(&nslc) {
                        streams.push(nslc);
                    }
                }
            }
            sort_unique(&mut streams);
            if streams.len() > MAX_AUTO_DISCOVER_CHANNELS {
                streams.truncate(MAX_AUTO_DISCOVER_CHANNELS);
            }
            if streams.is_empty() {
                let exact = filter.exact_nslcs();
                if !exact.is_empty() {
                    return (exact, stations, None, None);
                }
                return (
                    Vec::new(),
                    stations,
                    None,
                    Some(format!(
                        "{}: FDSN returned no matching channels",
                        config.name
                    )),
                );
            }
            (streams, stations, None, None)
        }
        SourceProtocol::Winston | SourceProtocol::Earthworm => {
            let host = config.effective_host();
            if host.is_empty() {
                return (
                    Vec::new(),
                    Vec::new(),
                    None,
                    Some("empty WaveServer host".into()),
                );
            }
            let client = WaveServerClient::new(&host).with_timeout(timeout);
            let entries = match client.menu() {
                Ok(entries) => entries,
                Err(err) => {
                    return (Vec::new(), Vec::new(), None, Some(format!("{host}: {err}")));
                }
            };
            let mut streams: Vec<Nslc> = entries
                .into_iter()
                .map(|e| e.nslc)
                .filter(|n| {
                    if !filter.is_empty() {
                        filter.matches(n)
                    } else {
                        is_broadband_or_short(&n.cha)
                    }
                })
                .collect();
            sort_unique(&mut streams);
            if streams.len() > MAX_AUTO_DISCOVER_CHANNELS {
                streams.truncate(MAX_AUTO_DISCOVER_CHANNELS);
            }
            let stations = if config.protocol == SourceProtocol::Winston {
                client.winston_channels().unwrap_or_default()
            } else {
                Vec::new()
            };
            if streams.is_empty() {
                return (
                    Vec::new(),
                    stations,
                    None,
                    Some(format!(
                        "{}: WaveServer returned no matching channels",
                        config.name
                    )),
                );
            }
            (streams, stations, None, None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seedlink_info_disk_cache_round_trips_and_skips_loopback() {
        let dir = std::env::temp_dir().join(format!(
            "qn-sl-cache-test-{}-{}",
            std::process::id(),
            now_unix_secs()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let sample = vec![StreamInfo {
            net: "TW".into(),
            sta: "NACB".into(),
            loc: String::new(),
            cha: "BHZ".into(),
            kind: 'D',
            begin: None,
            end: None,
        }];
        let host = "rtserve.earthscope.org:18000";
        write_seedlink_cache(&dir, host, &sample);
        let hit = read_seedlink_cache(&dir, host, Duration::from_secs(6 * 3600));
        assert_eq!(hit, Some(sample.clone()));
        // Zero TTL disables reading cache.
        assert_eq!(read_seedlink_cache(&dir, host, Duration::ZERO), None);
        // Loopback hosts are never cached.
        write_seedlink_cache(&dir, "127.0.0.1:18000", &sample);
        assert_eq!(
            read_seedlink_cache(&dir, "127.0.0.1:18000", Duration::from_secs(3600)),
            None
        );
        // Small server caches expire after SMALL_SEEDLINK_CACHE_MAX_SECS even
        // when the configured TTL is 6 hours.
        let stale_path = seedlink_cache_path(&dir, "seedlink.exptech.dev:18000");
        let stale_payload = SeedlinkInfoCacheFile {
            fetched_at_unix: now_unix_secs().saturating_sub(SMALL_SEEDLINK_CACHE_MAX_SECS + 60),
            streams: sample,
        };
        std::fs::write(&stale_path, serde_json::to_vec(&stale_payload).unwrap()).unwrap();
        assert_eq!(
            read_seedlink_cache(
                &dir,
                "seedlink.exptech.dev:18000",
                Duration::from_secs(6 * 3600)
            ),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_filter_on_large_global_seedlink_prefers_regional_default_streams() {
        let mut raw = Vec::new();
        // 150 alphabetical US-like streams that would previously fill all 120 slots.
        for i in 0..50 {
            let sta = format!("S{i:03}");
            for cha in ["HHZ", "HHN", "HHE"] {
                raw.push(StreamInfo {
                    net: "1E".into(),
                    sta: sta.clone(),
                    loc: "00".into(),
                    cha: cha.into(),
                    kind: 'D',
                    begin: None,
                    end: None,
                });
            }
        }
        // ExpTech + Taiwan + regional IU stations later in the alphabet.
        for (net, sta, loc, cha) in [
            ("ET", "KHH1", "", "EHZ"),
            ("ET", "NAN1", "", "HHZ"),
            ("TW", "NACB", "", "BHZ"),
            ("IU", "TATO", "00", "BHZ"),
            ("IU", "MAJO", "00", "BHZ"),
            ("IU", "ANMO", "00", "BHZ"),
        ] {
            raw.push(StreamInfo {
                net: net.into(),
                sta: sta.into(),
                loc: loc.into(),
                cha: cha.into(),
                kind: 'D',
                begin: None,
                end: None,
            });
        }
        let cfg = DataSourceConfig {
            id: "exptech-studio".into(),
            name: "ExpTech Studio".into(),
            enabled: true,
            protocol: SourceProtocol::Seedlink,
            endpoint: "seedlink.exptech.dev:18000".into(),
            fdsn: "https://fdsn.exptech.dev".into(),
            filter: String::new(),
            use_seedlink: true,
            use_fdsn: true,
            discover_taiwan: false,
            poll_secs: 10,
            streams: Vec::new(),
        };
        let (picked, err) = filter_seedlink_streams(&raw, &cfg);
        assert!(err.is_none());
        assert!(picked.iter().any(|n| n.net == "ET" && n.sta == "KHH1"));
        assert!(picked.iter().any(|n| n.net == "TW" && n.sta == "NACB"));
        assert!(picked.iter().any(|n| n.net == "IU" && n.sta == "TATO"));
        assert!(picked.iter().any(|n| n.net == "IU" && n.sta == "MAJO"));
        assert!(!picked.iter().any(|n| n.net == "1E"));
        assert!(!picked.iter().any(|n| n.sta == "ANMO"));
    }
}
