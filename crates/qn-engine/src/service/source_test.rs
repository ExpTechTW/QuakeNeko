//! The "test connection" check for one data source.

use std::collections::BTreeSet;
use std::time::Duration;

use qn_core::{Nslc, StationId};
use qn_net::{FdsnClient, StationQuery, StreamFilter, WaveServerClient};

use super::source_config::{DataSourceConfig, SourceProtocol, SourceTestResult};
use super::streams::{is_taiwan_stream, station_query_for};

pub(super) fn validate_http_base_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .ok_or_else(|| {
            format!("invalid FDSN URL '{trimmed}' (must start with http:// or https://)")
        })?;
    if rest.is_empty() || rest.starts_with('/') || rest.chars().any(char::is_whitespace) {
        return Err(format!("invalid FDSN URL '{trimmed}'"));
    }
    Ok(())
}

fn probe_paired_fdsn(
    url: &str,
    sample_streams: &[Nslc],
    timeout: Duration,
) -> Result<usize, String> {
    validate_http_base_url(url)?;
    let client = FdsnClient::new(url).with_timeout(timeout);
    let query =
        station_query_for(&sample_streams[..sample_streams.len().min(12)]).unwrap_or_else(|| {
            StationQuery {
                network: Some("TW".into()),
                channel: Some("BH?".into()),
                ..Default::default()
            }
        });
    client
        .stations(&query)
        .map(|stations| stations.len())
        .map_err(|err| format!("FDSN ({url}): {err}"))
}

/// Tests reachability of a [`DataSourceConfig`] (both primary stream endpoint
/// and optional paired FDSN URL) and counts matching streams/stations.
pub fn test_source_connection(src: &DataSourceConfig, timeout: Duration) -> SourceTestResult {
    let filter = StreamFilter::parse(&src.filter);
    match src.protocol {
        SourceProtocol::Seedlink => {
            let host = src.effective_host();
            if let Some(url) = src.configured_fdsn()
                && let Err(err) = validate_http_base_url(url)
            {
                return SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: host,
                    channels: 0,
                    stations: 0,
                    detail: err,
                };
            }
            if !src.seedlink_enabled() {
                let Some(url) = src.effective_fdsn() else {
                    return SourceTestResult {
                        ok: false,
                        protocol: src.protocol,
                        endpoint: host,
                        channels: 0,
                        stations: 0,
                        detail: "FDSN URL is empty".into(),
                    };
                };
                return match probe_paired_fdsn(url, &[], timeout) {
                    Ok(n) => SourceTestResult {
                        ok: true,
                        protocol: src.protocol,
                        endpoint: url.to_string(),
                        channels: 0,
                        stations: n,
                        detail: format!("FDSN OK ({n} stations)"),
                    },
                    Err(err) => SourceTestResult {
                        ok: false,
                        protocol: src.protocol,
                        endpoint: url.to_string(),
                        channels: 0,
                        stations: 0,
                        detail: err,
                    },
                };
            }
            if host.is_empty() {
                return SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: host,
                    channels: 0,
                    stations: 0,
                    detail: "empty SeedLink host".into(),
                };
            }
            match qn_net::list_streams(&host, timeout) {
                Ok(list) => {
                    let matched: Vec<Nslc> = list
                        .iter()
                        .filter(|s| s.kind == 'D' || s.kind == '\0')
                        .map(|s| s.nslc())
                        .filter(|n| {
                            if !filter.is_empty() {
                                filter.matches(n)
                            } else if src.discover_taiwan {
                                is_taiwan_stream(n)
                            } else {
                                true
                            }
                        })
                        .collect();
                    let stations: BTreeSet<StationId> =
                        matched.iter().map(Nslc::station_id).collect();
                    let fdsn_note = if let Some(url) = src.configured_fdsn() {
                        match probe_paired_fdsn(url, &matched, timeout) {
                            Ok(n) => format!(" · FDSN OK ({n} stations)"),
                            Err(err) => {
                                return SourceTestResult {
                                    ok: false,
                                    protocol: src.protocol,
                                    endpoint: host,
                                    channels: matched.len(),
                                    stations: stations.len(),
                                    detail: err,
                                };
                            }
                        }
                    } else {
                        String::new()
                    };
                    SourceTestResult {
                        ok: true,
                        protocol: src.protocol,
                        endpoint: host,
                        channels: matched.len(),
                        stations: stations.len(),
                        detail: format!(
                            "SeedLink OK ({} matched / {} total streams){fdsn_note}",
                            matched.len(),
                            list.len()
                        ),
                    }
                }
                Err(err) => SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: host,
                    channels: 0,
                    stations: 0,
                    detail: err.to_string(),
                },
            }
        }
        SourceProtocol::Fdsn => {
            let Some(url) = src.effective_fdsn() else {
                return SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: String::new(),
                    channels: 0,
                    stations: 0,
                    detail: "empty FDSN base URL".into(),
                };
            };
            if let Err(err) = validate_http_base_url(url) {
                return SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: url.to_string(),
                    channels: 0,
                    stations: 0,
                    detail: err,
                };
            }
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
                        return SourceTestResult {
                            ok: false,
                            protocol: src.protocol,
                            endpoint: url.to_string(),
                            channels: 0,
                            stations: 0,
                            detail: err.to_string(),
                        };
                    }
                }
            }
            let channels: usize = stations.iter().map(|s| s.channels.len()).sum();
            SourceTestResult {
                ok: true,
                protocol: src.protocol,
                endpoint: url.to_string(),
                channels,
                stations: stations.len(),
                detail: format!(
                    "FDSN OK ({} stations, {} channels)",
                    stations.len(),
                    channels
                ),
            }
        }
        SourceProtocol::Winston | SourceProtocol::Earthworm => {
            let host = src.effective_host();
            if host.is_empty() {
                return SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: host,
                    channels: 0,
                    stations: 0,
                    detail: "empty WaveServer host".into(),
                };
            }
            if let Some(url) = src.effective_fdsn()
                && let Err(err) = validate_http_base_url(url)
            {
                return SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: host,
                    channels: 0,
                    stations: 0,
                    detail: err,
                };
            }
            let client = WaveServerClient::new(&host).with_timeout(timeout);
            match client.menu() {
                Ok(entries) => {
                    let matched: Vec<Nslc> = entries
                        .iter()
                        .map(|e| e.nslc.clone())
                        .filter(|n| filter.is_empty() || filter.matches(n))
                        .collect();
                    let stations: BTreeSet<StationId> =
                        matched.iter().map(Nslc::station_id).collect();
                    let fdsn_note = if let Some(url) = src.effective_fdsn() {
                        match probe_paired_fdsn(url, &matched, timeout) {
                            Ok(n) => format!(" · FDSN OK ({n} stations)"),
                            Err(err) => {
                                return SourceTestResult {
                                    ok: false,
                                    protocol: src.protocol,
                                    endpoint: host,
                                    channels: matched.len(),
                                    stations: stations.len(),
                                    detail: err,
                                };
                            }
                        }
                    } else {
                        String::new()
                    };
                    SourceTestResult {
                        ok: true,
                        protocol: src.protocol,
                        endpoint: host,
                        channels: matched.len(),
                        stations: stations.len(),
                        detail: format!(
                            "{} OK ({} matched / {} total channels){fdsn_note}",
                            if src.protocol == SourceProtocol::Winston {
                                "Winston"
                            } else {
                                "WaveServerV"
                            },
                            matched.len(),
                            entries.len()
                        ),
                    }
                }
                Err(err) => SourceTestResult {
                    ok: false,
                    protocol: src.protocol,
                    endpoint: host,
                    channels: 0,
                    stations: 0,
                    detail: err.to_string(),
                },
            }
        }
    }
}
