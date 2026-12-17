//! FDSN client: exact URL building, and end-to-end requests against an
//! in-process HTTP/1.1 mock server.

mod common;

use common::{Reply, fixture, fixture_str, http_server, refused_addr};
use qn_core::Nslc;
use qn_core::time::from_ymdhms;
use qn_net::{
    Area, DataRequest, EventQuery, FdsnClient, FdsnError, Level, OrderBy, StationQuery,
    parse_event_text, parse_station_text, parse_station_xml,
};
use std::time::{Duration, Instant};

fn day(d: u32) -> f64 {
    from_ymdhms(2024, 4, d, 0, 0, 0.0)
}

#[test]
fn station_urls() {
    let c = FdsnClient::new("https://service.earthscope.org/");
    let q = StationQuery {
        network: Some("IU,TW".into()),
        station: Some("ANMO,NAC*".into()),
        location: Some("".into()),
        channel: Some("BH?".into()),
        start: Some(day(2)),
        end: Some(day(3)),
        area: Some(Area::Rect {
            min_lat: 21.5,
            max_lat: 25.5,
            min_lon: 119.0,
            max_lon: 122.5,
        }),
        include_restricted: Some(false),
    };
    assert_eq!(
        c.station_url(&q, Level::Channel, "text"),
        "https://service.earthscope.org/fdsnws/station/1/query?network=IU,TW&station=ANMO,NAC*&location=--\
         &channel=BH%3F&starttime=2024-04-02T00:00:00.000000&endtime=2024-04-03T00:00:00.000000\
         &minlatitude=21.5&maxlatitude=25.5&minlongitude=119&maxlongitude=122.5\
         &includerestricted=false&level=channel&format=text"
    );
    let q = StationQuery {
        location: Some("00,--".into()),
        area: Some(Area::Circle {
            lat: 23.8356,
            lon: 121.5976,
            min_radius: 0.0,
            max_radius: 1.5,
        }),
        ..Default::default()
    };
    assert_eq!(
        c.station_url(&q, Level::Response, "xml"),
        "https://service.earthscope.org/fdsnws/station/1/query?location=00,--\
         &latitude=23.8356&longitude=121.5976&minradius=0&maxradius=1.5&level=response&format=xml"
    );
    assert_eq!(
        c.station_url(&StationQuery::default(), Level::Station, "text"),
        "https://service.earthscope.org/fdsnws/station/1/query?level=station&format=text"
    );
    let q = StationQuery {
        station: Some("A B".into()),
        location: Some("--".into()),
        ..Default::default()
    };
    assert_eq!(
        c.station_url(&q, Level::Network, "text"),
        "https://service.earthscope.org/fdsnws/station/1/query?station=A%20B&location=--&level=network&format=text"
    );
}

#[test]
fn event_urls() {
    let c = FdsnClient::new(qn_net::USGS_FDSN);
    assert_eq!(
        c.event_url(&EventQuery::default()),
        "https://earthquake.usgs.gov/fdsnws/event/1/query?format=text"
    );
    let q = EventQuery {
        start: Some(day(1)),
        end: Some(from_ymdhms(2024, 4, 30, 12, 0, 0.5)),
        area: Some(Area::Rect {
            min_lat: 21.0,
            max_lat: 26.0,
            min_lon: 119.0,
            max_lon: 123.0,
        }),
        min_depth: Some(0.0),
        max_depth: Some(100.0),
        min_magnitude: Some(4.5),
        max_magnitude: Some(9.0),
        magnitude_type: Some("mww".into()),
        event_id: Some("us7000m9g4".into()),
        catalog: Some("us".into()),
        contributor: Some("us".into()),
        limit: Some(20),
        order_by: Some(OrderBy::Magnitude),
    };
    assert_eq!(
        c.event_url(&q),
        "https://earthquake.usgs.gov/fdsnws/event/1/query?starttime=2024-04-01T00:00:00.000000\
         &endtime=2024-04-30T12:00:00.500000&minlatitude=21&maxlatitude=26&minlongitude=119&maxlongitude=123\
         &mindepth=0&maxdepth=100&minmagnitude=4.5&maxmagnitude=9&magnitudetype=mww&eventid=us7000m9g4\
         &catalog=us&contributor=us&limit=20&orderby=magnitude&format=text"
    );
    let q = EventQuery {
        area: Some(Area::Circle {
            lat: 23.8,
            lon: 121.6,
            min_radius: 0.5,
            max_radius: 3.0,
        }),
        order_by: Some(OrderBy::TimeAsc),
        ..Default::default()
    };
    assert_eq!(
        c.event_url(&q),
        "https://earthquake.usgs.gov/fdsnws/event/1/query?latitude=23.8&longitude=121.6&minradius=0.5&maxradius=3\
         &orderby=time-asc&format=text"
    );
}

fn client(base: &str) -> FdsnClient {
    FdsnClient::new(base).with_timeout(Duration::from_secs(5))
}

#[test]
fn stations_station_list_and_responses_end_to_end() {
    let (base, server) = http_server(vec![
        Reply::ok("text/plain", fixture("fdsn/station_channel.txt")),
        Reply::ok("text/plain", fixture("fdsn/station_station.txt")),
        Reply::ok("application/xml", fixture("fdsn/anmo_response.xml")),
    ]);
    let c = client(&base);
    let q = StationQuery {
        network: Some("IU,TW".into()),
        station: Some("ANMO,NACB".into()),
        channel: Some("BH?".into()),
        ..Default::default()
    };
    assert_eq!(
        c.stations(&q).unwrap(),
        parse_station_text(&fixture_str("fdsn/station_channel.txt")).unwrap()
    );
    let q2 = StationQuery {
        network: Some("TW".into()),
        ..Default::default()
    };
    assert_eq!(c.station_list(&q2).unwrap().len(), 21);
    let q3 = StationQuery {
        network: Some("IU".into()),
        station: Some("ANMO".into()),
        location: Some("00".into()),
        channel: Some("BHZ".into()),
        start: Some(day(2)),
        end: Some(day(3)),
        ..Default::default()
    };
    let r = c.responses(&q3).unwrap();
    assert_eq!(
        r,
        parse_station_xml(&fixture_str("fdsn/anmo_response.xml")).unwrap()
    );
    assert!(r[0].channels[0].paz.is_some());

    let seen = server.join().unwrap();
    assert_eq!(seen.len(), 3);
    for req in &seen {
        assert_eq!(req.method, "GET");
        assert_eq!(req.header("User-Agent"), Some("QuakeNeko/0.1"));
    }
    assert_eq!(
        seen[0].target,
        "/fdsnws/station/1/query?network=IU,TW&station=ANMO,NACB&channel=BH%3F&level=channel&format=text"
    );
    assert_eq!(
        seen[1].target,
        "/fdsnws/station/1/query?network=TW&level=station&format=text"
    );
    assert_eq!(
        seen[2].target,
        "/fdsnws/station/1/query?network=IU&station=ANMO&location=00&channel=BHZ\
         &starttime=2024-04-02T00:00:00.000000&endtime=2024-04-03T00:00:00.000000&level=response&format=xml"
    );
}

#[test]
fn events_end_to_end() {
    let (base, server) = http_server(vec![Reply::ok(
        "text/plain",
        fixture("fdsn/usgs_events.txt"),
    )]);
    let q = EventQuery {
        min_magnitude: Some(6.8),
        limit: Some(10),
        ..Default::default()
    };
    let e = client(&base).events(&q).unwrap();
    assert_eq!(
        e,
        parse_event_text(&fixture_str("fdsn/usgs_events.txt")).unwrap()
    );
    let seen = server.join().unwrap();
    assert_eq!(
        seen[0].target,
        "/fdsnws/event/1/query?minmagnitude=6.8&limit=10&format=text"
    );
}

#[test]
fn dataselect_end_to_end() {
    let mseed = fixture("fdsn/anmo_bhz_4rec.mseed");
    let (base, server) = http_server(vec![
        Reply::ok("application/vnd.fdsn.mseed", mseed.clone()),
        Reply::ok("application/vnd.fdsn.mseed", mseed.clone()),
        Reply::status(204, ""),
        Reply::ok(
            "application/vnd.fdsn.mseed",
            b"<html>definitely not miniSEED</html>".to_vec(),
        ),
    ]);
    let c = client(&base);
    let t0 = from_ymdhms(2024, 4, 2, 23, 58, 0.0);
    let reqs = [
        DataRequest::from_nslc(&Nslc::new("IU", "ANMO", "00", "BHZ"), t0, t0 + 10.0),
        DataRequest::new("TW", "NACB", "", "BH?", t0, t0 + 10.0),
    ];
    let traces = c.dataselect(&reqs).unwrap();
    assert_eq!(traces, qn_mseed::read_traces(&mseed).unwrap());
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].nslc.to_string(), "IU.ANMO.00.BHZ");
    assert_eq!(
        (traces[0].start * 1e6).round() as i64,
        1_712_102_280_019_538
    );
    assert_eq!(
        traces[0].len(),
        102 + 552 + 529 + 579,
        "sample counts of the four records"
    );
    assert_eq!(c.dataselect_raw(&reqs).unwrap(), mseed);
    assert_eq!(c.dataselect(&reqs).unwrap(), vec![], "204 → no data");
    assert!(matches!(c.dataselect(&reqs), Err(FdsnError::Mseed(_))));
    // No request at all for an empty list.
    assert_eq!(c.dataselect(&[]).unwrap(), vec![]);

    let seen = server.join().unwrap();
    assert_eq!(seen.len(), 4);
    let r = &seen[0];
    assert_eq!(r.method, "POST");
    assert_eq!(r.target, "/fdsnws/dataselect/1/query");
    assert_eq!(r.header("Content-Type"), Some("text/plain"));
    assert_eq!(r.header("User-Agent"), Some("QuakeNeko/0.1"));
    assert_eq!(
        String::from_utf8(r.body.clone()).unwrap(),
        "IU ANMO 00 BHZ 2024-04-02T23:58:00.000000 2024-04-02T23:58:10.000000\n\
         TW NACB -- BH? 2024-04-02T23:58:00.000000 2024-04-02T23:58:10.000000\n"
    );
}

#[test]
fn dataselect_reply_keeps_the_status() {
    let mseed = fixture("fdsn/anmo_bhz_4rec.mseed");
    let (base, server) = http_server(vec![
        Reply::ok("application/vnd.fdsn.mseed", mseed.clone()),
        Reply::status(204, ""),
        Reply::status(404, "Error 404: No data matched selection"),
        Reply::ok("application/vnd.fdsn.mseed", Vec::<u8>::new()),
        Reply::status(500, "Internal error"),
    ]);
    let c = client(&base);
    let t0 = from_ymdhms(2024, 4, 2, 23, 58, 0.0);
    let reqs = [DataRequest::from_nslc(
        &Nslc::new("IU", "ANMO", "00", "BHZ"),
        t0,
        t0 + 10.0,
    )];
    let got = c.dataselect_reply(&reqs).unwrap();
    assert_eq!(got.status, 200);
    assert_eq!(got.traces, qn_mseed::read_traces(&mseed).unwrap());
    let none = c.dataselect_reply(&reqs).unwrap();
    assert_eq!((none.status, none.traces.len()), (204, 0));
    let missing = c.dataselect_reply(&reqs).unwrap();
    assert_eq!((missing.status, missing.traces.len()), (404, 0));
    let empty = c.dataselect_reply(&reqs).unwrap();
    assert_eq!((empty.status, empty.traces.len()), (200, 0), "empty 200");
    assert_eq!(
        c.dataselect_reply(&reqs),
        Err(FdsnError::Http {
            status: 500,
            message: "Internal error".into()
        })
    );
    // An empty list sends nothing.
    let nothing = c.dataselect_reply(&[]).unwrap();
    assert_eq!((nothing.status, nothing.traces.len()), (204, 0));
    assert_eq!(server.join().unwrap().len(), 5);
}

#[test]
fn http_statuses() {
    let (base, server) = http_server(vec![
        Reply::status(204, ""),
        Reply::status(404, "Error 404: No data matched selection"),
        Reply::status(
            400,
            "Error 400: Bad Request\n\nUnrecognized parameter: bogus\n",
        ),
        Reply::status(500, &"x".repeat(5000)),
        Reply::ok("text/html", "<html><body>maintenance</body></html>"),
        Reply::status(413, "too much"),
    ]);
    let c = client(&base);
    let q = StationQuery::default();
    assert_eq!(c.stations(&q), Ok(vec![]));
    assert_eq!(c.events(&EventQuery::default()), Ok(vec![]));
    assert_eq!(
        c.responses(&q),
        Err(FdsnError::Http {
            status: 400,
            message: "Error 400: Bad Request\n\nUnrecognized parameter: bogus".into()
        })
    );
    let Err(FdsnError::Http {
        status: 500,
        message,
    }) = c.station_list(&q)
    else {
        panic!()
    };
    assert_eq!(message.len(), 2000, "long messages are truncated");
    assert!(matches!(
        c.stations(&q),
        Err(FdsnError::Parse { line: 1, .. })
    ));
    let reqs = [DataRequest::new("IU", "ANMO", "00", "BHZ", 0.0, 1.0)];
    assert_eq!(
        c.dataselect_raw(&reqs),
        Err(FdsnError::Http {
            status: 413,
            message: "too much".into()
        })
    );
    assert_eq!(server.join().unwrap().len(), 6);
}

#[test]
fn transport_errors_and_timeouts() {
    let c = client(&format!("http://{}", refused_addr()));
    assert!(matches!(
        c.stations(&StationQuery::default()),
        Err(FdsnError::Transport(_))
    ));

    let makers: [fn(&str) -> FdsnClient; 2] = [
        |b| FdsnClient::new(b).with_timeout(Duration::from_millis(300)),
        |b| FdsnClient::new_with_timeout(b, Duration::from_millis(300)),
    ];
    let servers: Vec<_> = makers
        .iter()
        .map(|_| http_server(vec![Reply::Hang(Duration::from_secs(2))]))
        .collect();
    for (make, (base, _)) in makers.iter().zip(&servers) {
        let c = make(base);
        let t = Instant::now();
        let r = c.events(&EventQuery::default());
        assert!(matches!(r, Err(FdsnError::Transport(_))), "{r:?}");
        assert!(
            t.elapsed() < Duration::from_millis(1500),
            "{:?}",
            t.elapsed()
        );
    }
    for (_, server) in servers {
        server.join().unwrap();
    }
}

#[test]
fn invalid_queries_are_not_sent() {
    // Nothing listens here: an attempted request would be a Transport error.
    let c = client(&format!("http://{}", refused_addr()));
    let q = StationQuery {
        start: Some(day(3)),
        end: Some(day(2)),
        ..Default::default()
    };
    assert!(matches!(c.stations(&q), Err(FdsnError::InvalidQuery(_))));
    let q = StationQuery {
        area: Some(Area::Circle {
            lat: 0.0,
            lon: 0.0,
            min_radius: 2.0,
            max_radius: 1.0,
        }),
        ..Default::default()
    };
    assert!(matches!(c.responses(&q), Err(FdsnError::InvalidQuery(_))));
    let q = EventQuery {
        start: Some(f64::NAN),
        ..Default::default()
    };
    assert!(matches!(c.events(&q), Err(FdsnError::InvalidQuery(_))));
    for r in [
        DataRequest::new("IU", "ANMO", "00", "BHZ", 10.0, 5.0),
        DataRequest::new("IU", "", "00", "BHZ", 0.0, 5.0),
        DataRequest::new("IU", "AN MO", "00", "BHZ", 0.0, 5.0),
    ] {
        assert!(matches!(
            c.dataselect_raw(&[r]),
            Err(FdsnError::InvalidQuery(_))
        ));
    }
}

#[test]
fn sends_gzip_and_revalidates_etag_with_304() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let body = fixture("fdsn/station_channel.txt");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server_body = body.clone();
    let server = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for idx in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
            }
            let head = String::from_utf8_lossy(&raw).to_string();
            seen.push(head);
            if idx == 0 {
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nETag: \"stations-v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    server_body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
                stream.write_all(&server_body).unwrap();
            } else {
                let resp = "HTTP/1.1 304 Not Modified\r\nETag: \"stations-v1\"\r\nConnection: close\r\n\r\n";
                stream.write_all(resp.as_bytes()).unwrap();
            }
            stream.flush().unwrap();
        }
        seen
    });

    let client = FdsnClient::new(&format!("http://{addr}"));
    let q = StationQuery {
        network: Some("TW".into()),
        ..Default::default()
    };
    let first = client.stations(&q).unwrap();
    let second = client.stations(&q).unwrap();
    assert_eq!(first, second);
    assert!(!first.is_empty());

    let heads = server.join().unwrap();
    assert!(
        heads[0]
            .to_ascii_lowercase()
            .contains("accept-encoding: gzip"),
        "missing Accept-Encoding: gzip in first request:\n{}",
        heads[0]
    );
    assert!(
        heads[1]
            .to_ascii_lowercase()
            .contains("accept-encoding: gzip"),
        "missing Accept-Encoding: gzip in second request:\n{}",
        heads[1]
    );
    assert!(
        heads[1]
            .to_ascii_lowercase()
            .contains("if-none-match: \"stations-v1\""),
        "missing If-None-Match in second request:\n{}",
        heads[1]
    );
}

#[test]
fn dataselect_revalidates_with_rotating_etags_until_cleared() {
    let mseed = fixture("fdsn/anmo_bhz_4rec.mseed");
    let (base, server) = http_server(vec![
        Reply::etag(200, Some("\"v1\""), mseed.clone()),
        // 304 with a new tag: the cached body is served and re-tagged.
        Reply::etag(304, Some("\"v2\""), Vec::new()),
        // 304 without a tag: the cached body and tag stay.
        Reply::etag(304, None, Vec::new()),
        // An error leaves the cache alone.
        Reply::etag(500, Some("\"err\""), "boom"),
        Reply::etag(304, None, Vec::new()),
        // An empty 200 with a tag replaces the cached body.
        Reply::etag(200, Some("\"v3\""), Vec::new()),
        Reply::etag(304, None, Vec::new()),
        // After clear_etag_cache: no If-None-Match, and a stray 304 is "no body".
        Reply::etag(304, None, Vec::new()),
    ]);
    let c = client(&base);
    let t0 = from_ymdhms(2024, 4, 2, 23, 58, 0.0);
    let reqs = [DataRequest::from_nslc(
        &Nslc::new("IU", "ANMO", "00", "BHZ"),
        t0,
        t0 + 10.0,
    )];
    let want = qn_mseed::read_traces(&mseed).unwrap();
    for i in 0..3 {
        let got = c.dataselect_reply(&reqs).unwrap();
        assert_eq!(got.status, 200, "reply {i}");
        assert_eq!(got.traces, want, "reply {i}");
    }
    assert_eq!(
        c.dataselect_reply(&reqs),
        Err(FdsnError::Http {
            status: 500,
            message: "boom".into()
        })
    );
    assert_eq!(c.dataselect_raw(&reqs).unwrap(), mseed);
    let empty = c.dataselect_reply(&reqs).unwrap();
    assert_eq!((empty.status, empty.traces.len()), (200, 0));
    let cached_empty = c.dataselect_reply(&reqs).unwrap();
    assert_eq!((cached_empty.status, cached_empty.traces.len()), (200, 0));
    c.clear_etag_cache();
    let stray = c.dataselect_reply(&reqs).unwrap();
    assert_eq!((stray.status, stray.traces.len()), (304, 0));

    let seen = server.join().unwrap();
    let tags: Vec<Option<&str>> = seen.iter().map(|r| r.header("If-None-Match")).collect();
    assert_eq!(
        tags,
        [
            None,
            Some("\"v1\""),
            Some("\"v2\""),
            Some("\"v2\""),
            Some("\"v2\""),
            Some("\"v2\""),
            Some("\"v3\""),
            None,
        ]
    );
    for r in &seen {
        assert_eq!(r.method, "POST");
        assert_eq!(r.body, seen[0].body);
    }
}

#[test]
fn get_revalidation_is_keyed_by_url_and_a_stray_304_is_no_data() {
    let body = fixture("fdsn/station_channel.txt");
    let (base, server) = http_server(vec![
        Reply::etag(200, Some("\"tw\""), body.clone()),
        // Another URL has no cached entry: no If-None-Match is sent, and a
        // 304 without a cached body counts as "no data".
        Reply::etag(304, None, Vec::new()),
        Reply::etag(304, None, Vec::new()),
    ]);
    let c = client(&base);
    let tw = StationQuery {
        network: Some("TW".into()),
        ..Default::default()
    };
    let iu = StationQuery {
        network: Some("IU".into()),
        ..Default::default()
    };
    let first = c.stations(&tw).unwrap();
    assert!(!first.is_empty());
    assert_eq!(c.stations(&iu), Ok(vec![]));
    // A clone shares the cache.
    assert_eq!(c.clone().stations(&tw).unwrap(), first);

    let seen = server.join().unwrap();
    let tags: Vec<Option<&str>> = seen.iter().map(|r| r.header("If-None-Match")).collect();
    assert_eq!(tags, [None, None, Some("\"tw\"")]);
}

/// Live smoke tests; need the network.
#[test]
#[ignore = "needs network access to service.earthscope.org and earthquake.usgs.gov"]
fn live_fdsn() {
    let c = FdsnClient::new(qn_net::EARTHSCOPE_FDSN);
    let q = StationQuery {
        network: Some("IU".into()),
        station: Some("ANMO".into()),
        location: Some("00".into()),
        channel: Some("BHZ".into()),
        start: Some(day(2)),
        end: Some(day(3)),
        ..Default::default()
    };
    assert_eq!(c.stations(&q).unwrap()[0].channels.len(), 1);
    assert!(c.responses(&q).unwrap()[0].channels[0].paz.is_some());
    let t0 = from_ymdhms(2024, 4, 2, 23, 58, 0.0);
    let tr = c
        .dataselect(&[DataRequest::from_nslc(
            &Nslc::new("IU", "ANMO", "00", "BHZ"),
            t0,
            t0 + 60.0,
        )])
        .unwrap();
    assert!(tr[0].len() >= 2400);
    let e = FdsnClient::new(qn_net::USGS_FDSN)
        .events(&EventQuery {
            start: Some(t0 - 3600.0),
            end: Some(t0 + 3600.0),
            min_magnitude: Some(7.0),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        (e[0].id.as_str(), e[0].magnitude),
        ("us7000m9g4", Some(7.4))
    );
}
