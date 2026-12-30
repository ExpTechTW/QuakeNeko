//! SeedLink `INFO STREAMS` discovery, its cache, and source stream discovery.
//!
//! The listings are cached in the store's `cache_seedlink_streams` table
//! (docs/STATE.md, "The store"), one row per normalised `host:port`. This
//! module is the table's only writer.

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use qn_core::{Nslc, Station, StationId};
use qn_net::{
    FdsnClient, SeedLinkConn, StreamFilter, StreamInfo, WaveMenuEntry, WaveServerClient,
    WaveServerSession,
};
use qn_store::{Store, StoreError};
use rusqlite::{OptionalExtension, params};

use crate::sources::{DataSourceConfig, SourceProtocol, normalize_host_key};

use super::MAX_AUTO_DISCOVER_CHANNELS;
use super::jobs::DiscoverHostItem;
use super::streams::{
    ask_stations, is_regional_default_stream, is_taiwan_stream, sort_unique,
    taiwan_fallback_streams, tw_broadband_query,
};

/// The store table the `INFO STREAMS` listings are cached in. Regenerable,
/// never exported, emptied by `clear_caches`.
pub const SEEDLINK_STREAMS_TABLE: &str = "cache_seedlink_streams";

/// How long a cached listing is good for. Loopback hosts are never cached.
pub(super) const INFO_CACHE_TTL: Duration = Duration::from_secs(6 * 3600);

/// The TTL that accepts any cached listing, however old: the fallback when
/// `INFO STREAMS` fails.
const STALE_TTL: Duration = Duration::from_secs(u64::MAX / 2);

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

/// One row of [`SEEDLINK_STREAMS_TABLE`]: when the listing was fetched
/// (unix seconds) and the listing.
fn read_cached_listing(
    store: &Store,
    host: &str,
) -> Result<Option<(u64, Vec<StreamInfo>)>, StoreError> {
    let row: Option<(i64, String)> = store.read(|conn| {
        conn.query_row(
            "SELECT fetched_at, data FROM cache_seedlink_streams WHERE host = ?1",
            [normalize_host_key(host)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(StoreError::from)
    })?;
    let Some((fetched_at, data)) = row else {
        return Ok(None);
    };
    let streams: Vec<StreamInfo> = serde_json::from_str(&data)?;
    Ok(Some((u64::try_from(fetched_at).unwrap_or(0), streams)))
}

/// The cached listing of `host` while it is younger than `ttl` (at most
/// [`SMALL_SEEDLINK_CACHE_MAX_SECS`] for a small server). A zero TTL, a
/// loopback host, an empty or unreadable row give `None`.
fn read_seedlink_cache(store: &Store, host: &str, ttl: Duration) -> Option<Vec<StreamInfo>> {
    if ttl.is_zero() || is_loopback_host(host) {
        return None;
    }
    let (fetched_at, streams) = match read_cached_listing(store, host) {
        Ok(Some(row)) => row,
        Ok(None) => return None,
        Err(err) => {
            log::debug!("seedlink: cannot read the cached INFO STREAMS of {host}: {err}");
            return None;
        }
    };
    if streams.is_empty() {
        return None;
    }
    let effective_ttl = if streams.len() <= SMALL_SEEDLINK_CACHE_MAX_STREAMS {
        ttl.as_secs().min(SMALL_SEEDLINK_CACHE_MAX_SECS)
    } else {
        ttl.as_secs()
    };
    let age = now_unix_secs().saturating_sub(fetched_at);
    if age > effective_ttl {
        return None;
    }
    Some(streams)
}

/// Cache `streams` as the listing of `host` fetched at `fetched_at` (unix
/// seconds), replacing the previous one. Empty listings and loopback hosts
/// are never cached.
fn write_seedlink_cache_at(
    store: &Store,
    host: &str,
    streams: &[StreamInfo],
    fetched_at: u64,
) -> Result<(), StoreError> {
    if streams.is_empty() || is_loopback_host(host) {
        return Ok(());
    }
    let data = serde_json::to_string(streams)?;
    let count = i64::try_from(streams.len()).unwrap_or(i64::MAX);
    let fetched_at = i64::try_from(fetched_at).unwrap_or(i64::MAX);
    store.write(|tx| {
        tx.execute(
            "INSERT INTO cache_seedlink_streams (host, fetched_at, stream_count, data)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (host) DO UPDATE SET
                 fetched_at = excluded.fetched_at,
                 stream_count = excluded.stream_count,
                 data = excluded.data",
            params![normalize_host_key(host), fetched_at, count, data],
        )?;
        tx.touch_table(SEEDLINK_STREAMS_TABLE);
        Ok(())
    })
}

/// Cache a listing fetched now. A store that cannot be written (one from a
/// newer build) only costs the next start a fresh `INFO STREAMS`.
fn write_seedlink_cache(store: &Store, host: &str, streams: &[StreamInfo]) {
    if let Err(err) = write_seedlink_cache_at(store, host, streams, now_unix_secs()) {
        log::debug!("seedlink: cannot cache the INFO STREAMS of {host}: {err}");
    }
}

/// A data stream of an `INFO STREAMS` listing (type `D`, or none given).
pub(super) fn is_data_stream(s: &StreamInfo) -> bool {
    s.kind == 'D' || s.kind == '\0'
}

fn filter_seedlink_streams(
    list: &[StreamInfo],
    config: &DataSourceConfig,
) -> (Vec<Nslc>, Option<String>) {
    let filter = StreamFilter::parse(&config.filter);
    let mut streams: Vec<Nslc> = list
        .iter()
        .filter(|s| is_data_stream(s))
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
        .filter(|s| is_data_stream(s))
        .map(StreamInfo::nslc)
        .collect();
    sort_unique(&mut out);
    out
}

/// One item per source from the listing `list`, each with its filtered
/// streams and the warning `warning` gives for it.
fn items_from_listing(
    list: &[StreamInfo],
    sources: &[(usize, DataSourceConfig)],
    warning: impl Fn(&DataSourceConfig) -> Option<String>,
) -> Vec<DiscoverHostItem> {
    sources
        .iter()
        .map(|(idx, cfg)| {
            let (streams, error) = filter_seedlink_streams(list, cfg);
            DiscoverHostItem {
                source_idx: *idx,
                streams,
                warning: warning(cfg),
                error,
            }
        })
        .collect()
}

pub(super) fn discover_seedlink_host(
    host: &str,
    sources: &[(usize, DataSourceConfig)],
    timeout: Duration,
    cache: Option<&Store>,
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

    if let Some(store) = cache
        && let Some(cached) = read_seedlink_cache(store, host, cache_ttl)
    {
        log::info!(
            "seedlink: using cached INFO STREAMS for {host} ({} streams)",
            cached.len()
        );
        let items = items_from_listing(&cached, sources, |_| None);
        return (items, data_nslcs_from_info(&cached), None);
    }

    match qn_net::list_streams_keep_conn(host, timeout, cancel) {
        Ok((list, conn)) => {
            if let Some(store) = cache {
                write_seedlink_cache(store, host, &list);
            }
            let items = items_from_listing(&list, sources, |_| None);
            (items, data_nslcs_from_info(&list), Some(conn))
        }
        Err(err) => {
            if let Some(store) = cache
                && let Some(stale) = read_seedlink_cache(store, host, STALE_TTL)
            {
                let items = items_from_listing(&stale, sources, |cfg| {
                    Some(format!(
                        "{}: INFO STREAMS failed ({err}); using cached stream list",
                        cfg.name
                    ))
                });
                return (items, data_nslcs_from_info(&stale), None);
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

/// Channel patterns the FDSN station queries ask for. The list mirrors the
/// instrument codes [`is_broadband_or_short`] accepts, because one station can
/// be published under different instruments: `BH?`/`HH?` for broadbands, `HL?`
/// for the ExpTech accelerometers that only carry HL*, and `SN?` for the
/// ES-Net series. Keeping it in one place stops the queries from drifting apart.
pub(super) const STATION_QUERY_CHANNELS: &str = "BH?,BL?,BN?,HH?,HL?,HN?,EH?,EL?,EN?,SH?,SL?,SN?";

/// A seismometer channel (`BHZ`, `EHZ`), not an accelerometer or a low-gain
/// one (`HNZ`, `HLZ`). Limited lists take these first: accelerometers often
/// have no continuous data.
pub(super) fn is_velocity(cha: &str) -> bool {
    cha.as_bytes()
        .get(1)
        .is_some_and(|b| b.eq_ignore_ascii_case(&b'H'))
}

pub(super) fn is_broadband_or_short(cha: &str) -> bool {
    let bytes = cha.as_bytes();
    bytes.len() == 3
        && matches!(bytes[0], b'B' | b'H' | b'E' | b'S')
        && matches!(bytes[1], b'H' | b'L' | b'N')
}

/// The channels of a WaveServer `MENU` that `filter` matches (broadband
/// and short-period ones without a filter), sorted, each once, at most `cap`.
pub(super) fn menu_streams(
    entries: Vec<WaveMenuEntry>,
    filter: &StreamFilter,
    cap: usize,
) -> Vec<Nslc> {
    let mut streams: Vec<Nslc> = entries
        .into_iter()
        .map(|e| e.nslc)
        .filter(|n| {
            if filter.is_empty() {
                is_broadband_or_short(&n.cha)
            } else {
                filter.matches(n)
            }
        })
        .collect();
    sort_unique(&mut streams);
    streams.truncate(cap);
    streams
}

pub(super) fn discover_source_streams(
    config: &DataSourceConfig,
    timeout: Duration,
) -> (Vec<Nslc>, Vec<Station>, Option<String>, Option<String>) {
    let filter = StreamFilter::parse(&config.filter);
    match config.protocol {
        SourceProtocol::Seedlink => {
            // SeedLink sources are discovered per host (`Job::DiscoverSeedlinkHost`);
            // this is the same discovery for one source, without a cache.
            let never = AtomicBool::new(false);
            let sources = [(0, config.clone())];
            let host = config.effective_host();
            let (items, _, _) =
                discover_seedlink_host(&host, &sources, timeout, None, Duration::ZERO, &never);
            match items.into_iter().next() {
                Some(item) => (item.streams, Vec::new(), item.warning, item.error),
                None => (Vec::new(), Vec::new(), None, None),
            }
        }
        SourceProtocol::Fdsn => {
            let Some(url) = config.effective_fdsn() else {
                return (Vec::new(), Vec::new(), None, Some("empty FDSN URL".into()));
            };
            let client = FdsnClient::new_with_timeout(url, timeout);
            let queries = if filter.is_empty() {
                vec![tw_broadband_query()]
            } else {
                filter.to_station_queries()
            };
            let mut stations = Vec::new();
            let mut failures: Vec<String> = Vec::new();
            ask_stations(&client, &queries, |_, answer, _| match answer {
                Ok(found) => stations.extend(found),
                Err(err) => failures.push(format!("{url}: {err}")),
            });
            if stations.is_empty() && !failures.is_empty() {
                return (Vec::new(), Vec::new(), None, Some(failures.join("; ")));
            }
            let partial_warning = (!failures.is_empty()).then(|| failures.join("; "));
            let mut streams = Vec::new();
            for st in &stations {
                for ch in &st.channels {
                    let nslc = Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha);
                    if filter.is_empty() || filter.matches(&nslc) {
                        streams.push(nslc);
                    }
                }
            }
            if !failures.is_empty() {
                // Channels named in full need no listing: those of a query
                // that failed stay in the source.
                let answered: HashSet<&StationId> = stations.iter().map(|st| &st.id).collect();
                streams.extend(
                    filter
                        .exact_nslcs()
                        .into_iter()
                        .filter(|n| !answered.contains(&n.station_id())),
                );
            }
            sort_unique(&mut streams);
            if streams.len() > MAX_AUTO_DISCOVER_CHANNELS {
                streams.truncate(MAX_AUTO_DISCOVER_CHANNELS);
            }
            if streams.is_empty() {
                let exact = filter.exact_nslcs();
                if !exact.is_empty() {
                    return (exact, stations, partial_warning, None);
                }
                let mut detail = format!("{}: FDSN returned no matching channels", config.name);
                if !failures.is_empty() {
                    detail.push_str(&format!("; {}", failures.join("; ")));
                }
                return (Vec::new(), stations, None, Some(detail));
            }
            (streams, stations, partial_warning, None)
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
            let mut session = match WaveServerSession::new(&client) {
                Ok(s) => s,
                Err(err) => {
                    return (Vec::new(), Vec::new(), None, Some(format!("{host}: {err}")));
                }
            };
            let entries = match session.menu() {
                Ok(entries) => entries,
                Err(err) => {
                    return (Vec::new(), Vec::new(), None, Some(format!("{host}: {err}")));
                }
            };
            let streams = menu_streams(entries, &filter, MAX_AUTO_DISCOVER_CHANNELS);
            let stations = if config.protocol == SourceProtocol::Winston {
                session.winston_channels().unwrap_or_default()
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
    use crate::service::streams::tests::mock_stations;

    fn stream(net: &str, sta: &str, cha: &str) -> StreamInfo {
        StreamInfo {
            net: net.into(),
            sta: sta.into(),
            loc: String::new(),
            cha: cha.into(),
            kind: 'D',
            begin: None,
            end: None,
        }
    }

    /// More than [`SMALL_SEEDLINK_CACHE_MAX_STREAMS`] streams: a large
    /// server, cached for the full TTL.
    fn large_listing() -> Vec<StreamInfo> {
        (0..=SMALL_SEEDLINK_CACHE_MAX_STREAMS)
            .map(|i| stream("TW", &format!("S{i:03}"), "BHZ"))
            .collect()
    }

    fn rows(store: &Store) -> Vec<(String, i64, i64)> {
        store
            .read(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT host, fetched_at, stream_count FROM cache_seedlink_streams \
                     ORDER BY host",
                )?;
                let rows = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok::<_, StoreError>(rows)
            })
            .unwrap()
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "qn-sl-cache-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The listing is written to and read from the store's table, keyed by
    /// the normalised `host:port`, with a `StoreChange` naming the table;
    /// a zero TTL reads nothing, loopback hosts and empty listings are never
    /// cached, and `clear_caches` empties it.
    #[test]
    fn seedlink_streams_cache_round_trips_through_the_store_and_skips_loopback() {
        let store = Store::in_memory().unwrap();
        let changes = store.subscribe();
        let sample = vec![stream("TW", "NACB", "BHZ")];
        let host = "RTServe.EarthScope.org:18000";
        write_seedlink_cache(&store, host, &sample);
        let change = changes.try_recv().expect("a store change");
        assert_eq!(change.tables, [SEEDLINK_STREAMS_TABLE]);
        assert!(change.sections.is_empty(), "no settings section changes");
        let stored = rows(&store);
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].0, "rtserve.earthscope.org:18000");
        assert_eq!(stored[0].2, 1);
        let age = now_unix_secs().saturating_sub(u64::try_from(stored[0].1).unwrap());
        assert!(age < 60, "fetched_at is now (unix seconds), age {age}");

        let ttl = Duration::from_secs(6 * 3600);
        assert_eq!(read_seedlink_cache(&store, host, ttl), Some(sample.clone()));
        assert_eq!(
            read_seedlink_cache(&store, "rtserve.earthscope.org:18000", ttl),
            Some(sample.clone()),
            "the key is normalised"
        );
        // Zero TTL disables reading the cache.
        assert_eq!(read_seedlink_cache(&store, host, Duration::ZERO), None);
        // Loopback hosts and empty listings are never cached.
        write_seedlink_cache(&store, "127.0.0.1:18000", &sample);
        write_seedlink_cache(&store, "localhost:18000", &sample);
        write_seedlink_cache(&store, "seedlink.example:18000", &[]);
        assert_eq!(rows(&store).len(), 1);
        assert_eq!(
            read_seedlink_cache(&store, "127.0.0.1:18000", Duration::from_secs(3600)),
            None
        );
        // A newer listing replaces the row.
        let two = vec![stream("TW", "NACB", "BHZ"), stream("TW", "SSLB", "BHZ")];
        write_seedlink_cache(&store, host, &two);
        assert_eq!(read_seedlink_cache(&store, host, ttl), Some(two));
        assert_eq!(rows(&store)[0].2, 2);

        assert_eq!(store.clear_caches().unwrap(), [SEEDLINK_STREAMS_TABLE]);
        assert_eq!(read_seedlink_cache(&store, host, ttl), None);
    }

    /// Small servers (<= 500 streams) are cached for at most five minutes
    /// even with a 6-hour TTL; large ones keep the TTL. The stale read (the
    /// fallback when `INFO STREAMS` fails) accepts a large listing of any
    /// age, while a small one stays capped at five minutes.
    #[test]
    fn small_listings_expire_after_five_minutes_and_large_ones_keep_the_ttl() {
        let store = Store::in_memory().unwrap();
        let ttl = Duration::from_secs(6 * 3600);
        let now = now_unix_secs();
        let small = vec![stream("ET", "KHH1", "EHZ")];
        let large = large_listing();

        let fresh_small = now - (SMALL_SEEDLINK_CACHE_MAX_SECS - 60);
        write_seedlink_cache_at(&store, "small.example:18000", &small, fresh_small).unwrap();
        assert_eq!(
            read_seedlink_cache(&store, "small.example:18000", ttl),
            Some(small.clone())
        );
        let old_small = now - (SMALL_SEEDLINK_CACHE_MAX_SECS + 60);
        write_seedlink_cache_at(&store, "small.example:18000", &small, old_small).unwrap();
        assert_eq!(
            read_seedlink_cache(&store, "small.example:18000", ttl),
            None
        );
        assert_eq!(
            read_seedlink_cache(&store, "small.example:18000", STALE_TTL),
            None
        );

        // An hour old: past the small cap, within the TTL.
        write_seedlink_cache_at(&store, "large.example:18000", &large, now - 3600).unwrap();
        assert_eq!(
            read_seedlink_cache(&store, "large.example:18000", ttl),
            Some(large.clone())
        );
        // Past the TTL: only the stale read takes it.
        write_seedlink_cache_at(&store, "large.example:18000", &large, now - 7 * 3600).unwrap();
        assert_eq!(
            read_seedlink_cache(&store, "large.example:18000", ttl),
            None
        );
        assert_eq!(
            read_seedlink_cache(&store, "large.example:18000", STALE_TTL),
            Some(large)
        );
    }

    /// The cache is the store file's table: it is there after the store is
    /// closed and opened again, as after a restart of the app.
    #[test]
    fn seedlink_streams_cache_survives_a_restart() {
        let dir = temp_dir("restart");
        let path = dir.join("quakeneko.db");
        let host = "seedlink.example:18000";
        let sample = vec![stream("TW", "NACB", "BHZ"), stream("TW", "YULB", "BHZ")];
        {
            let store = Store::open(&path).unwrap();
            write_seedlink_cache(&store, host, &sample);
        }
        let reopened = Store::open(&path).unwrap();
        assert_eq!(
            read_seedlink_cache(&reopened, host, Duration::from_secs(3600)),
            Some(sample)
        );
        drop(reopened);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn seedlink_source(name: &str) -> DataSourceConfig {
        DataSourceConfig {
            id: name.to_ascii_lowercase(),
            name: name.into(),
            enabled: true,
            protocol: SourceProtocol::Seedlink,
            endpoint: CACHE_ONLY_HOST.into(),
            fdsn: String::new(),
            filter: String::new(),
            use_seedlink: true,
            use_fdsn: false,
            auto_connect: true,
            discover_taiwan: false,
            poll_secs: 10,
            streams: Vec::new(),
        }
    }

    /// A host whose port does not parse: `INFO STREAMS` fails at once,
    /// before any name lookup or connection, so the test stays offline.
    const CACHE_ONLY_HOST: &str = "cache-only.invalid:noport";

    /// Discovery answers from a cached listing younger than the TTL without
    /// asking the server, and falls back to an older one, with a warning,
    /// when `INFO STREAMS` fails.
    #[test]
    fn discovery_uses_the_cached_listing_and_falls_back_to_a_stale_one() {
        let store = Store::in_memory().unwrap();
        let sources = vec![(3, seedlink_source("Cached"))];
        let ttl = Duration::from_secs(6 * 3600);
        let timeout = Duration::from_millis(200);
        let cancel = AtomicBool::new(false);
        let large = large_listing();

        // Without a cache, the failure is reported.
        let (items, all, conn) =
            discover_seedlink_host(CACHE_ONLY_HOST, &sources, timeout, None, ttl, &cancel);
        assert!(all.is_empty() && conn.is_none());
        assert!(items[0].error.is_some(), "{:?}", items[0].error);

        // A fresh listing: no server needed, no warning.
        write_seedlink_cache_at(&store, CACHE_ONLY_HOST, &large, now_unix_secs()).unwrap();
        let (items, all, conn) = discover_seedlink_host(
            CACHE_ONLY_HOST,
            &sources,
            timeout,
            Some(&store),
            ttl,
            &cancel,
        );
        assert!(conn.is_none());
        assert_eq!(all.len(), large.len());
        assert_eq!(items[0].source_idx, 3);
        assert!(!items[0].streams.is_empty());
        assert_eq!(items[0].warning, None);
        assert_eq!(items[0].error, None);

        // Past the TTL: INFO STREAMS is tried, fails, and the stale listing
        // is used with a warning.
        write_seedlink_cache_at(&store, CACHE_ONLY_HOST, &large, now_unix_secs() - 7 * 3600)
            .unwrap();
        let (items, all, conn) = discover_seedlink_host(
            CACHE_ONLY_HOST,
            &sources,
            timeout,
            Some(&store),
            ttl,
            &cancel,
        );
        assert!(conn.is_none());
        assert_eq!(all.len(), large.len());
        assert!(!items[0].streams.is_empty());
        let warning = items[0].warning.as_deref().unwrap_or_default();
        assert!(warning.contains("using cached stream list"), "{warning}");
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
            auto_connect: true,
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

    /// A channel named in full stays in the source when the query that would
    /// have listed it failed; one the service left out of its answer does not.
    #[test]
    fn exact_channels_survive_a_failed_station_query() {
        const X2: &str = "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n\
            X2|BBB||BHZ|24.17|121.59|700|0|0|-90|||||20|2010-01-01T00:00:00|\n";
        let (url, _) = mock_stations(|target| {
            if target.contains("network=X1") {
                (500, "down")
            } else {
                (200, X2)
            }
        });
        let mut config = seedlink_source("a");
        config.protocol = SourceProtocol::Fdsn;
        config.endpoint = url;
        config.filter = "X1.AAA..HHZ, X2.BBB..BHZ, X2.BBB..HHZ".into();
        let (streams, _, warning, error) = discover_source_streams(&config, Duration::from_secs(5));
        assert_eq!(
            streams,
            [
                Nslc::new("X1", "AAA", "", "HHZ"),
                Nslc::new("X2", "BBB", "", "BHZ")
            ]
        );
        assert!(warning.unwrap().contains("500"));
        assert_eq!(error, None);
    }

    #[test]
    fn station_query_channels_cover_every_accepted_instrument() {
        let listed: Vec<&str> = STATION_QUERY_CHANNELS.split(',').collect();
        for band in ['B', 'H', 'E', 'S'] {
            for instrument in ['H', 'L', 'N'] {
                let channel = format!("{band}{instrument}Z");
                assert!(
                    is_broadband_or_short(&channel),
                    "{channel} is a station channel"
                );
                let pattern = format!("{band}{instrument}?");
                assert!(
                    listed.contains(&pattern.as_str()),
                    "{pattern} missing from the station queries"
                );
            }
        }
    }

    /// The station queries and grouping must not drift apart: a code that is
    /// queried but absent from `DEFAULT_BANDS` is subscribed, counted, and
    /// then dropped before auto-pick and the auto monitor ever see it.
    #[test]
    fn station_query_channels_are_all_grouping_bands() {
        for code in STATION_QUERY_CHANNELS.split(',') {
            let band = code.trim().trim_end_matches('?');
            assert_eq!(band.len(), 2, "{code} is not a band + instrument code");
            assert!(
                qn_pipeline::grouping::DEFAULT_BANDS
                    .iter()
                    .any(|b| b.eq_ignore_ascii_case(band)),
                "{code} is queried but missing from DEFAULT_BANDS"
            );
        }
    }
}
