//! The "test connection" check for one data source.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use qn_core::{Nslc, StationId};
use qn_net::{FdsnClient, StreamFilter, WaveServerClient};

use crate::sources::{DataSourceConfig, SourceProtocol, SourceTestResult};

use super::discovery::is_data_stream;
use super::streams::{is_taiwan_stream, station_queries_for, tw_broadband_query};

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
    filter: &StreamFilter,
    timeout: Duration,
) -> Result<usize, String> {
    validate_http_base_url(url)?;
    let client = FdsnClient::new_with_timeout(url, timeout);
    // The sample streams say what to ask for; without them the source's own
    // filter does. Asking for `TW.*.*.BH?` of a source that serves one device
    // (or another network) can only 404. The Taiwan broadband default stands
    // in for no filter, and for a pattern that names neither a network nor a
    // station: that lists a whole archive, and EarthScope's takes longer than
    // the test may.
    let mut queries = station_queries_for(&sample_streams[..sample_streams.len().min(12)]);
    if queries.is_empty() {
        queries = filter.to_station_queries();
        queries.retain(|q| q.network.is_some() || q.station.is_some());
    }
    if queries.is_empty() {
        queries.push(tw_broadband_query());
    }
    // One station can answer more than one query; count it once. The source
    // works when any of them is answered.
    let started = Instant::now();
    let mut stations = BTreeSet::new();
    let mut failure = None;
    let mut answered = false;
    for query in &queries {
        match client.stations(query) {
            Ok(found) => {
                answered = true;
                stations.extend(found.into_iter().map(|station| station.id));
            }
            Err(err) => failure = Some(err),
        }
        if started.elapsed() >= timeout {
            break;
        }
    }
    match failure {
        Some(err) if !answered => Err(format!("FDSN ({url}): {err}")),
        _ => Ok(stations.len()),
    }
}

/// The result of a stream listing that matched `matched`, described by
/// `detail`; with a paired FDSN URL, also its probe, whose failure fails
/// the test with the counts kept.
fn matched_result(
    protocol: SourceProtocol,
    endpoint: String,
    matched: &[Nslc],
    detail: String,
    paired_fdsn: Option<&str>,
    filter: &StreamFilter,
    timeout: Duration,
) -> SourceTestResult {
    let stations: BTreeSet<StationId> = matched.iter().map(Nslc::station_id).collect();
    let counted = SourceTestResult::ok(protocol, endpoint, matched.len(), stations.len(), detail);
    match paired_fdsn.map(|url| probe_paired_fdsn(url, matched, filter, timeout)) {
        None => counted,
        Some(Ok(n)) => SourceTestResult {
            detail: format!("{} · FDSN OK ({n} stations)", counted.detail),
            ..counted
        },
        Some(Err(err)) => SourceTestResult {
            ok: false,
            detail: err,
            ..counted
        },
    }
}

/// Tests reachability of a [`DataSourceConfig`] (both primary stream endpoint
/// and optional paired FDSN URL) and counts matching streams/stations.
pub fn test_source_connection(src: &DataSourceConfig, timeout: Duration) -> SourceTestResult {
    let filter = StreamFilter::parse(&src.filter);
    let protocol = src.protocol;
    match protocol {
        SourceProtocol::Seedlink => {
            let host = src.effective_host();
            if let Some(url) = src.configured_fdsn()
                && let Err(err) = validate_http_base_url(url)
            {
                return SourceTestResult::fail(protocol, host, err);
            }
            if !src.seedlink_enabled() {
                let Some(url) = src.effective_fdsn() else {
                    return SourceTestResult::fail(protocol, host, "FDSN URL is empty");
                };
                return match probe_paired_fdsn(url, &[], &filter, timeout) {
                    Ok(n) => {
                        SourceTestResult::ok(protocol, url, 0, n, format!("FDSN OK ({n} stations)"))
                    }
                    Err(err) => SourceTestResult::fail(protocol, url, err),
                };
            }
            if host.is_empty() {
                return SourceTestResult::fail(protocol, host, "empty SeedLink host");
            }
            match qn_net::list_streams(&host, timeout) {
                Ok(list) => {
                    let matched: Vec<Nslc> = list
                        .iter()
                        .filter(|s| is_data_stream(s))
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
                    let detail = format!(
                        "SeedLink OK ({} matched / {} total streams)",
                        matched.len(),
                        list.len()
                    );
                    matched_result(
                        protocol,
                        host,
                        &matched,
                        detail,
                        src.configured_fdsn(),
                        &filter,
                        timeout,
                    )
                }
                Err(err) => SourceTestResult::fail(protocol, host, err.to_string()),
            }
        }
        SourceProtocol::Fdsn => {
            let Some(url) = src.effective_fdsn() else {
                return SourceTestResult::fail(protocol, "", "empty FDSN base URL");
            };
            if let Err(err) = validate_http_base_url(url) {
                return SourceTestResult::fail(protocol, url, err);
            }
            let client = FdsnClient::new_with_timeout(url, timeout);
            let queries = if filter.is_empty() {
                vec![tw_broadband_query()]
            } else {
                filter.to_station_queries()
            };
            let mut stations = Vec::new();
            for q in &queries {
                match client.stations(q) {
                    Ok(mut found) => stations.append(&mut found),
                    Err(err) => return SourceTestResult::fail(protocol, url, err.to_string()),
                }
            }
            let channels: usize = stations.iter().map(|s| s.channels.len()).sum();
            let detail = format!(
                "FDSN OK ({} stations, {} channels)",
                stations.len(),
                channels
            );
            SourceTestResult::ok(protocol, url, channels, stations.len(), detail)
        }
        SourceProtocol::Winston | SourceProtocol::Earthworm => {
            let host = src.effective_host();
            if host.is_empty() {
                return SourceTestResult::fail(protocol, host, "empty WaveServer host");
            }
            if let Some(url) = src.effective_fdsn()
                && let Err(err) = validate_http_base_url(url)
            {
                return SourceTestResult::fail(protocol, host, err);
            }
            let client = WaveServerClient::new(&host).with_timeout(timeout);
            match client.menu() {
                Ok(entries) => {
                    let matched: Vec<Nslc> = entries
                        .iter()
                        .map(|e| e.nslc.clone())
                        .filter(|n| filter.is_empty() || filter.matches(n))
                        .collect();
                    let detail = format!(
                        "{} OK ({} matched / {} total channels)",
                        if protocol == SourceProtocol::Winston {
                            "Winston"
                        } else {
                            "WaveServerV"
                        },
                        matched.len(),
                        entries.len()
                    );
                    matched_result(
                        protocol,
                        host,
                        &matched,
                        detail,
                        src.effective_fdsn(),
                        &filter,
                        timeout,
                    )
                }
                Err(err) => SourceTestResult::fail(protocol, host, err.to_string()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use qn_net::{Level, StationQuery};

    use super::*;
    use crate::service::streams::tests::mock_stations;

    const TIMEOUT: Duration = Duration::from_secs(5);

    const STATION_TEXT: &str = "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n\
        TW|NACB||BHZ|24.17|121.59|700|0|0|-90|||||20|2010-01-01T00:00:00|\n\
        TW|NACB||BHE|24.17|121.59|700|0|90|0|||||20|2010-01-01T00:00:00|\n\
        TW|SSLB||BHZ|23.79|120.95|2300|0|0|-90|||||20|2010-01-01T00:00:00|\n";

    /// A loopback HTTP server answering every request with `status` and
    /// `body`; returns its base URL and the request targets it saw.
    fn mock_http(status: u16, body: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&log);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let Ok(mut writer) = stream.try_clone() else {
                    continue;
                };
                let mut reader = BufReader::new(stream);
                let mut first = String::new();
                let _ = reader.read_line(&mut first);
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) if line.trim().is_empty() => break,
                        Ok(_) => {}
                    }
                }
                let target = first.split_whitespace().nth(1).unwrap_or("").to_string();
                seen.lock().unwrap().push(target);
                let head = format!(
                    "HTTP/1.1 {status} Reply\r\nContent-Type: text/plain\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = writer.write_all(head.as_bytes());
                let _ = writer.write_all(body.as_bytes());
            }
        });
        (format!("http://{addr}"), log)
    }

    /// A loopback line server: each command line gets `reply(line)`, and
    /// `None` closes the connection. Returns `host:port`.
    fn mock_lines(reply: impl Fn(&str) -> Option<Vec<u8>> + Send + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let Ok(mut writer) = stream.try_clone() else {
                    continue;
                };
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else {
                        break;
                    };
                    let Some(bytes) = reply(line.trim_end()) else {
                        break;
                    };
                    if writer
                        .write_all(&bytes)
                        .and_then(|()| writer.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            }
        });
        addr.to_string()
    }

    /// A SeedLink server whose `INFO STREAMS` answers `xml`.
    fn mock_seedlink(xml: &'static str) -> String {
        mock_lines(move |cmd| {
            if cmd == "HELLO" {
                Some(b"SeedLink v3.1 (mock) :: SLPROTO:3.1\r\nMock Ring\r\n".to_vec())
            } else if cmd.starts_with("INFO") {
                let records =
                    qn_mseed::write_text(&Nslc::new("XX", "INFO", "", "INF"), 1.7e9, xml, 512, 1)
                        .unwrap();
                let n = records.len() / 512;
                let mut out = Vec::new();
                for (i, rec) in records.chunks(512).enumerate() {
                    out.extend_from_slice(if i + 1 < n { b"SLINFO *" } else { b"SLINFO  " });
                    out.extend_from_slice(rec);
                }
                Some(out)
            } else if cmd == "BYE" {
                None
            } else {
                Some(b"OK\r\n".to_vec())
            }
        })
    }

    /// A WaveServer whose `MENU` answers `menu`.
    fn mock_wave_server(menu: &'static str) -> String {
        mock_lines(move |cmd| cmd.starts_with("MENU:").then(|| menu.as_bytes().to_vec()))
    }

    fn source(protocol: SourceProtocol, endpoint: &str, fdsn: &str) -> DataSourceConfig {
        DataSourceConfig {
            id: "test".into(),
            name: "Test".into(),
            enabled: true,
            protocol,
            endpoint: endpoint.into(),
            fdsn: fdsn.into(),
            filter: String::new(),
            use_seedlink: true,
            use_fdsn: !fdsn.is_empty(),
            auto_connect: true,
            discover_taiwan: false,
            poll_secs: 10,
            streams: Vec::new(),
        }
    }

    fn result(
        ok: bool,
        protocol: SourceProtocol,
        endpoint: &str,
        (channels, stations): (usize, usize),
        detail: &str,
    ) -> SourceTestResult {
        SourceTestResult {
            ok,
            protocol,
            endpoint: endpoint.into(),
            channels,
            stations,
            detail: detail.into(),
        }
    }

    /// The request target `query` turns into on `url`.
    fn target(url: &str, query: &StationQuery) -> String {
        let full = FdsnClient::new(url).station_url(query, Level::Channel, "text");
        full.strip_prefix(url).unwrap().to_string()
    }

    fn tw_bh() -> StationQuery {
        StationQuery {
            network: Some("TW".into()),
            channel: Some("BH?".into()),
            ..Default::default()
        }
    }

    #[test]
    fn fdsn_source_counts_stations_and_channels_of_the_tw_broadband_query() {
        let (url, log) = mock_http(200, STATION_TEXT);
        let got = test_source_connection(&source(SourceProtocol::Fdsn, &url, ""), TIMEOUT);
        assert_eq!(
            got,
            result(
                true,
                SourceProtocol::Fdsn,
                &url,
                (3, 2),
                "FDSN OK (2 stations, 3 channels)"
            )
        );
        assert_eq!(*log.lock().unwrap(), [target(&url, &tw_bh())]);
    }

    #[test]
    fn fdsn_source_reports_a_server_error_an_empty_and_a_malformed_url() {
        let (url, _) = mock_http(500, "down");
        let got = test_source_connection(&source(SourceProtocol::Fdsn, &url, ""), TIMEOUT);
        assert_eq!(
            got,
            result(false, SourceProtocol::Fdsn, &url, (0, 0), "HTTP 500: down")
        );

        let got = test_source_connection(&source(SourceProtocol::Fdsn, " ", ""), TIMEOUT);
        assert_eq!(
            got,
            result(
                false,
                SourceProtocol::Fdsn,
                "",
                (0, 0),
                "empty FDSN base URL"
            )
        );

        let got = test_source_connection(&source(SourceProtocol::Fdsn, "ftp://x", ""), TIMEOUT);
        assert_eq!(
            got,
            result(
                false,
                SourceProtocol::Fdsn,
                "ftp://x",
                (0, 0),
                "invalid FDSN URL 'ftp://x' (must start with http:// or https://)"
            )
        );
    }

    #[test]
    fn seedlink_source_with_an_empty_host_fails_at_once() {
        let got = test_source_connection(&source(SourceProtocol::Seedlink, "", ""), TIMEOUT);
        assert_eq!(
            got,
            result(
                false,
                SourceProtocol::Seedlink,
                "",
                (0, 0),
                "empty SeedLink host"
            )
        );
    }

    /// SeedLink off: only the paired FDSN is probed — with the filter's own
    /// stations, or the TW broadband default when the source has no filter.
    #[test]
    fn fdsn_only_seedlink_source_probes_the_paired_fdsn() {
        let (url, log) = mock_http(200, STATION_TEXT);
        let mut src = source(SourceProtocol::Seedlink, "seedlink.invalid:18000", &url);
        src.use_seedlink = false;
        let got = test_source_connection(&src, TIMEOUT);
        assert_eq!(
            got,
            result(
                true,
                SourceProtocol::Seedlink,
                &url,
                (0, 2),
                "FDSN OK (2 stations)"
            )
        );
        assert_eq!(*log.lock().unwrap(), [target(&url, &tw_bh())]);

        let (url, log) = mock_http(200, STATION_TEXT);
        src.fdsn = url.clone();
        src.filter = "ES.686D0.00.SN?".into();
        let got = test_source_connection(&src, TIMEOUT);
        assert_eq!(
            got,
            result(
                true,
                SourceProtocol::Seedlink,
                &url,
                (0, 2),
                "FDSN OK (2 stations)"
            )
        );
        let asked = StationQuery {
            network: Some("ES".into()),
            station: Some("686D0".into()),
            location: Some("00".into()),
            channel: Some("SN?".into()),
            ..Default::default()
        };
        assert_eq!(*log.lock().unwrap(), [target(&url, &asked)]);

        let (url, _) = mock_http(500, "down");
        src.fdsn = url.clone();
        let got = test_source_connection(&src, TIMEOUT);
        assert_eq!(
            got,
            result(
                false,
                SourceProtocol::Seedlink,
                &url,
                (0, 0),
                &format!("FDSN ({url}): HTTP 500: down")
            )
        );
    }

    /// One station can answer several filter patterns; it is counted once.
    #[test]
    fn fdsn_only_seedlink_source_counts_each_station_once_across_filter_queries() {
        let (url, log) = mock_http(200, STATION_TEXT);
        let mut src = source(SourceProtocol::Seedlink, "seedlink.invalid:18000", &url);
        src.use_seedlink = false;
        src.filter = "TW.*.*.BH?, XX.TAO1.00.EHZ".into();
        let got = test_source_connection(&src, TIMEOUT);
        assert_eq!(
            got,
            result(
                true,
                SourceProtocol::Seedlink,
                &url,
                (0, 2),
                "FDSN OK (2 stations)"
            )
        );
        assert_eq!(log.lock().unwrap().len(), 2);
    }

    /// SeedLink off: a pattern for every network lists a whole archive, which
    /// takes longer than the test may, so the TW broadband query stands in.
    #[test]
    fn fdsn_only_seedlink_source_does_not_list_a_whole_archive() {
        for filter in ["*", "*.*.*.?H?"] {
            let (url, log) = mock_http(200, STATION_TEXT);
            let mut src = source(SourceProtocol::Seedlink, "seedlink.invalid:18000", &url);
            src.use_seedlink = false;
            src.filter = filter.into();
            assert!(test_source_connection(&src, TIMEOUT).ok);
            assert_eq!(*log.lock().unwrap(), [target(&url, &tw_bh())]);
        }
    }

    /// One pattern the service cannot answer does not fail the source.
    #[test]
    fn fdsn_only_seedlink_source_works_when_one_pattern_is_answered() {
        let (url, log) = mock_stations(|target| {
            if target.contains("network=XX") {
                (500, "down")
            } else {
                (200, STATION_TEXT)
            }
        });
        let mut src = source(SourceProtocol::Seedlink, "seedlink.invalid:18000", &url);
        src.use_seedlink = false;
        src.filter = "XX.*.*.BH?, TW.*.*.BH?".into();
        let got = test_source_connection(&src, TIMEOUT);
        assert_eq!(
            (got.ok, got.detail.as_str()),
            (true, "FDSN OK (2 stations)")
        );
        assert_eq!(log.lock().unwrap().len(), 2);
    }

    /// `INFO STREAMS` counts data streams (not the log stream), and the
    /// paired FDSN is asked for the matched stations.
    #[test]
    fn seedlink_source_counts_matched_streams_and_probes_the_paired_fdsn() {
        let xml = "<seedlink>\
            <station name=\"NACB\" network=\"TW\">\
              <stream location=\"\" seedname=\"BHZ\" type=\"D\"/>\
              <stream location=\"\" seedname=\"BHE\" type=\"D\"/>\
              <stream location=\"\" seedname=\"LOG\" type=\"L\"/>\
            </station>\
            <station name=\"TAO1\" network=\"XX\">\
              <stream location=\"00\" seedname=\"EHZ\" type=\"D\"/>\
            </station>\
            </seedlink>";
        let host = mock_seedlink(xml);
        let got = test_source_connection(&source(SourceProtocol::Seedlink, &host, ""), TIMEOUT);
        assert_eq!(
            got,
            result(
                true,
                SourceProtocol::Seedlink,
                &host,
                (3, 2),
                "SeedLink OK (3 matched / 4 total streams)"
            )
        );

        let (url, log) = mock_http(200, STATION_TEXT);
        let mut src = source(SourceProtocol::Seedlink, &host, &url);
        src.filter = "TW".into();
        let got = test_source_connection(&src, TIMEOUT);
        assert_eq!(
            got,
            result(
                true,
                SourceProtocol::Seedlink,
                &host,
                (2, 1),
                "SeedLink OK (2 matched / 4 total streams) · FDSN OK (2 stations)"
            )
        );
        let asked = StationQuery {
            network: Some("TW".into()),
            station: Some("NACB".into()),
            channel: Some("BHE,BHZ".into()),
            ..Default::default()
        };
        assert_eq!(*log.lock().unwrap(), [target(&url, &asked)]);
    }

    #[test]
    fn wave_server_source_with_an_empty_host_fails_at_once() {
        for protocol in [SourceProtocol::Winston, SourceProtocol::Earthworm] {
            let got = test_source_connection(&source(protocol, "", ""), TIMEOUT);
            assert_eq!(
                got,
                result(false, protocol, "", (0, 0), "empty WaveServer host")
            );
        }
    }

    #[test]
    fn wave_server_source_counts_menu_channels_and_probes_the_paired_fdsn() {
        let host = mock_wave_server(
            "1 101 NACB BHZ TW -- 1700000000.0 1700003600.0 i4 \
             102 NACB HHZ TW -- 1700000000.0 1700003600.0 i4 \
             103 TAO1 EHZ XX 00 1700000000.0 1700003600.0 i4\n",
        );
        let mut src = source(SourceProtocol::Earthworm, &host, "");
        src.filter = "TW.*.*.BH?".into();
        let got = test_source_connection(&src, TIMEOUT);
        assert_eq!(
            got,
            result(
                true,
                SourceProtocol::Earthworm,
                &host,
                (1, 1),
                "WaveServerV OK (1 matched / 3 total channels)"
            )
        );

        let (url, log) = mock_http(200, STATION_TEXT);
        let got = test_source_connection(&source(SourceProtocol::Winston, &host, &url), TIMEOUT);
        assert_eq!(
            got,
            result(
                true,
                SourceProtocol::Winston,
                &host,
                (3, 2),
                "Winston OK (3 matched / 3 total channels) · FDSN OK (2 stations)"
            )
        );
        assert_eq!(log.lock().unwrap().len(), 2);

        let (url, _) = mock_http(500, "down");
        let got = test_source_connection(&source(SourceProtocol::Winston, &host, &url), TIMEOUT);
        assert_eq!(
            got,
            result(
                false,
                SourceProtocol::Winston,
                &host,
                (3, 2),
                &format!("FDSN ({url}): HTTP 500: down")
            )
        );

        let got = test_source_connection(
            &source(SourceProtocol::Winston, &host, "https:bad"),
            TIMEOUT,
        );
        assert_eq!(
            got,
            result(
                false,
                SourceProtocol::Winston,
                &host,
                (0, 0),
                "invalid FDSN URL 'https:bad' (must start with http:// or https://)"
            )
        );
    }
}
