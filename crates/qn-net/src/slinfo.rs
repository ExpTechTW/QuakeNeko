//! Parsers for SeedLink `INFO STATIONS` / `INFO STREAMS` XML.

use crate::seedlink::SeedLinkError;
use qn_core::{Epoch, Nslc};
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;

/// One station from `INFO STATIONS`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StationInfo {
    pub net: String,
    pub sta: String,
    pub description: String,
    /// Oldest packet sequence number in the server's ring (decimal in
    /// SeedLink 4 servers; hex in classic SeedLink 3).
    pub begin_seq: Option<u64>,
    /// Newest packet sequence number.
    pub end_seq: Option<u64>,
}

/// One stream from `INFO STREAMS`.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StreamInfo {
    pub net: String,
    pub sta: String,
    pub loc: String,
    pub cha: String,
    /// Packet type: `D` data, `E` event, `C` calibration, `T` timing, `L` log…
    pub kind: char,
    pub begin: Option<Epoch>,
    pub end: Option<Epoch>,
}

impl StreamInfo {
    /// The stream's identifier.
    pub fn nslc(&self) -> Nslc {
        Nslc::new(&self.net, &self.sta, &self.loc, &self.cha)
    }
}

fn xml_err(e: impl std::fmt::Display) -> SeedLinkError {
    SeedLinkError::Xml(e.to_string())
}

fn attrs(e: &BytesStart<'_>) -> Result<Vec<(String, String)>, SeedLinkError> {
    e.attributes()
        .map(|a| {
            let a = a.map_err(xml_err)?;
            let k = String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned();
            let v = a.unescape_value().map_err(xml_err)?.trim().to_string();
            Ok((k, v))
        })
        .collect()
}

fn get(a: &[(String, String)], key: &str) -> String {
    a.iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

/// Sequence numbers: decimal when all digits, otherwise hexadecimal.
fn parse_seq(s: &str) -> Option<u64> {
    if s.is_empty() {
        None
    } else if s.bytes().all(|b| b.is_ascii_digit()) {
        s.parse().ok()
    } else {
        u64::from_str_radix(s, 16).ok()
    }
}

/// Stream times: `2026-11-07T10:57:47.220000Z` or `2021/01/01 00:00:00.0000`.
fn parse_time(s: &str) -> Option<Epoch> {
    if s.is_empty() {
        None
    } else {
        qn_core::time::parse(&s.replace('/', "-"))
    }
}

/// Walks the document, calling `f(name, attributes, is_start)` for every
/// element start (`true`) and end (`false`); checks the root and balance.
fn walk(
    xml: &str,
    mut f: impl FnMut(&str, &[(String, String)], bool),
) -> Result<(), SeedLinkError> {
    let mut r = Reader::from_str(xml);
    let mut depth = 0usize;
    let mut saw_root = false;
    loop {
        let ev = r.read_event().map_err(xml_err)?;
        match &ev {
            Event::Start(e) | Event::Empty(e) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if depth == 0 {
                    if saw_root || name != "seedlink" {
                        return Err(SeedLinkError::Xml(format!(
                            "unexpected root element <{name}>"
                        )));
                    }
                    saw_root = true;
                }
                let a = attrs(e)?;
                f(&name, &a, true);
                if matches!(ev, Event::Empty(_)) {
                    f(&name, &a, false);
                } else {
                    depth += 1;
                }
            }
            Event::End(e) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                depth = depth.saturating_sub(1);
                f(&name, &[], false);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !saw_root {
        return Err(SeedLinkError::Xml("no <seedlink> element".into()));
    }
    if depth != 0 {
        return Err(SeedLinkError::Xml("document ends inside an element".into()));
    }
    Ok(())
}

/// Parses the XML of an `INFO STATIONS` response.
pub fn parse_info_stations(xml: &str) -> Result<Vec<StationInfo>, SeedLinkError> {
    let mut out = Vec::new();
    walk(xml, |name, a, start| {
        if start && name == "station" {
            out.push(StationInfo {
                net: get(a, "network"),
                sta: get(a, "name"),
                description: get(a, "description"),
                begin_seq: parse_seq(&get(a, "begin_seq")),
                end_seq: parse_seq(&get(a, "end_seq")),
            });
        }
    })?;
    Ok(out)
}

/// Parses the XML of an `INFO STREAMS` response (streams nested in stations).
pub fn parse_info_streams(xml: &str) -> Result<Vec<StreamInfo>, SeedLinkError> {
    let mut out = Vec::new();
    let mut station: Option<(String, String)> = None;
    walk(xml, |name, a, start| match (name, start) {
        ("station", true) => station = Some((get(a, "network"), get(a, "name"))),
        ("station", false) => station = None,
        ("stream", true) => {
            let (net, sta) = station.clone().unwrap_or_default();
            out.push(StreamInfo {
                net,
                sta,
                loc: get(a, "location"),
                cha: get(a, "seedname"),
                kind: get(a, "type").chars().next().unwrap_or('D'),
                begin: parse_time(&get(a, "begin_time")),
                end: parse_time(&get(a, "end_time")),
            });
        }
        _ => {}
    })?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::time::from_ymdhms;

    #[test]
    fn stations_and_sequence_forms() {
        let xml = r#"<?xml version="1.0"?><seedlink software="x"><station name="ANMO" network="IU" description="Albuquerque &amp; NM" begin_seq="107865599537" end_seq="107896175191"/><station name="X" network="XX" begin_seq="00A1F0" end_seq=""/></seedlink>"#;
        let s = parse_info_stations(xml).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].description, "Albuquerque & NM");
        assert_eq!(s[0].begin_seq, Some(107_865_599_537));
        assert_eq!(s[1].begin_seq, Some(0xA1F0));
        assert_eq!(s[1].end_seq, None);
        assert_eq!(s[1].description, "");
    }

    #[test]
    fn streams_with_both_time_formats() {
        let xml = r#"<seedlink><station name="NACB" network="TW"><stream location="" seedname="BHZ" type="D" begin_time="2026-11-07T10:56:43.869538Z" end_time="2026-11-07T12:38:40.169539Z"/><stream location="00" seedname="LOG" type="L" begin_time="2021/01/01 00:00:00.0000" end_time="bogus"/></station><station name="E" network="XX"></station></seedlink>"#;
        let s = parse_info_streams(xml).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].nslc(), Nslc::new("TW", "NACB", "", "BHZ"));
        assert_eq!(s[0].kind, 'D');
        let b = s[0].begin.unwrap();
        assert!((b - (from_ymdhms(2026, 11, 7, 10, 56, 43.0) + 0.869_538)).abs() < 1e-6);
        assert_eq!(s[1].begin, Some(from_ymdhms(2021, 1, 1, 0, 0, 0.0)));
        assert_eq!(s[1].end, None);
        assert_eq!(s[1].kind, 'L');
        assert_eq!(s[1].loc, "00");
    }

    #[test]
    fn malformed_documents() {
        for bad in [
            "",
            "plain text",
            "<html><body/></html>",
            "<seedlink><station name=\"A\"></seedlink>",
            "<seedlink><station name=\"A\" network=\"B\">",
            "<seedlink/><seedlink/>",
            "<seedlink><station name=\"A></seedlink>",
        ] {
            assert!(
                matches!(parse_info_streams(bad), Err(SeedLinkError::Xml(_))),
                "{bad:?}"
            );
            assert!(parse_info_stations(bad).is_err(), "{bad:?}");
        }
        assert_eq!(parse_info_stations("<seedlink/>").unwrap(), vec![]);
        assert_eq!(parse_seq("zz"), None);
        assert_eq!(parse_time(""), None);
    }
}
