//! Parsers for SeedLink `INFO` answers: XML from v3, JSON from v4.

use crate::seedlink::SeedLinkError;
use qn_core::{Epoch, Nslc};
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;
use serde::Deserialize;
use serde_json::Value;
use std::borrow::Cow;

/// One station from `INFO STATIONS`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StationInfo {
    pub net: String,
    pub sta: String,
    pub description: String,
    /// Oldest packet sequence number in the server's ring (in the XML of
    /// SeedLink 3: decimal from SeedLink 4 servers, else hex).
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

/// One attribute as `(local name, unescaped trimmed value)`, borrowed from
/// the document where possible.
type Attr<'a> = (Cow<'a, str>, Cow<'a, str>);
type Attrs<'a> = [Attr<'a>];

fn attrs<'a>(e: &'a BytesStart<'_>) -> Result<Vec<Attr<'a>>, SeedLinkError> {
    e.attributes()
        .map(|a| {
            let a = a.map_err(xml_err)?;
            let k = String::from_utf8_lossy(a.key.local_name().into_inner());
            let v = match a.unescape_value().map_err(xml_err)? {
                Cow::Borrowed(v) => Cow::Borrowed(v.trim()),
                Cow::Owned(v) => Cow::Owned(v.trim().to_string()),
            };
            Ok((k, v))
        })
        .collect()
}

fn get<'s>(a: &'s Attrs<'_>, key: &str) -> &'s str {
    a.iter().find(|(k, _)| k == key).map_or("", |(_, v)| v)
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
        let s: Cow<'_, str> = if s.contains('/') {
            s.replace('/', "-").into()
        } else {
            s.into()
        };
        qn_core::time::parse(&s)
    }
}

/// Walks the document, calling `f(name, attributes, is_start)` for every
/// element start (`true`) and end (`false`); checks the root and balance.
fn walk(xml: &str, mut f: impl FnMut(&str, &Attrs<'_>, bool)) -> Result<(), SeedLinkError> {
    let mut r = Reader::from_str(xml);
    let mut depth = 0usize;
    let mut saw_root = false;
    loop {
        let ev = r.read_event().map_err(xml_err)?;
        match &ev {
            Event::Start(e) | Event::Empty(e) => {
                let name = String::from_utf8_lossy(e.local_name().into_inner());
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
                let name = String::from_utf8_lossy(e.local_name().into_inner());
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

/// What `INFO STATIONS` and `INFO STREAMS` answer in v4. Servers add keys of
/// their own, and leave out what they have nothing for.
#[derive(Deserialize)]
struct JsonInfo {
    station: Option<Vec<JsonStation>>,
}

#[derive(Deserialize)]
struct JsonStation {
    /// `NET_STA`.
    id: String,
    description: Option<String>,
    start_seq: Option<serde_json::Number>,
    /// The number after the newest packet's.
    end_seq: Option<serde_json::Number>,
    stream: Option<Vec<JsonStream>>,
}

#[derive(Deserialize)]
struct JsonStream {
    /// `LOC_B_S_SS`.
    id: String,
    format: Option<String>,
    subformat: Option<String>,
    start_time: Option<String>,
    end_time: Option<String>,
}

fn parse_json(json: &str) -> Result<Vec<JsonStation>, SeedLinkError> {
    serde_json::from_str::<JsonInfo>(json)
        .map(|info| info.station.unwrap_or_default())
        .map_err(|e| SeedLinkError::Json(e.to_string()))
}

fn is_json(text: &str) -> bool {
    text.trim_start().starts_with('{')
}

/// Whether the JSON of `INFO CAPABILITIES` or `INFO FORMATS` names `name`
/// under `key`: in a list, or as a key of an object. False for any other
/// text, and when there is no `key`.
pub(crate) fn info_lists(json: &str, key: &str, name: &str) -> bool {
    match serde_json::from_str::<Value>(json) {
        Ok(info) => match &info[key] {
            Value::Array(names) => names.iter().any(|n| n == name),
            Value::Object(names) => names.contains_key(name),
            _ => false,
        },
        Err(_) => false,
    }
}

/// The error of a refused v4 `INFO`: `CODE message`.
pub(crate) fn info_error(json: &str) -> String {
    let info: Value = serde_json::from_str(json).unwrap_or_default();
    match (
        info["error"]["code"].as_str(),
        info["error"]["message"].as_str(),
    ) {
        (Some(code), Some(message)) => format!("{code} {message}"),
        (Some(text), None) | (None, Some(text)) => text.to_string(),
        (None, None) => "INFO refused".to_string(),
    }
}

/// Parses the answer to `INFO STATIONS`, XML or JSON.
pub fn parse_info_stations(text: &str) -> Result<Vec<StationInfo>, SeedLinkError> {
    if is_json(text) {
        return Ok(parse_json(text)?
            .into_iter()
            .map(|s| {
                let begin = s.start_seq.and_then(|n| n.as_u64());
                let next = s.end_seq.and_then(|n| n.as_u64());
                let (net, sta) = s.id.split_once('_').unwrap_or(("", &s.id));
                StationInfo {
                    net: net.to_string(),
                    sta: sta.to_string(),
                    description: s.description.unwrap_or_default(),
                    begin_seq: begin,
                    // An empty ring has no newest packet.
                    end_seq: next
                        .filter(|n| Some(*n) > begin)
                        .and_then(|n| n.checked_sub(1)),
                }
            })
            .collect());
    }
    let mut out = Vec::new();
    walk(text, |name, a, start| {
        if start && name == "station" {
            out.push(StationInfo {
                net: get(a, "network").to_string(),
                sta: get(a, "name").to_string(),
                description: get(a, "description").to_string(),
                begin_seq: parse_seq(get(a, "begin_seq")),
                end_seq: parse_seq(get(a, "end_seq")),
            });
        }
    })?;
    Ok(out)
}

/// Parses the answer to `INFO STREAMS` (streams nested in stations), XML or
/// JSON. Of a JSON answer only miniSEED streams with FDSN codes are listed,
/// and once each: a server that converts lists them in both formats.
pub fn parse_info_streams(text: &str) -> Result<Vec<StreamInfo>, SeedLinkError> {
    let mut out = Vec::new();
    if is_json(text) {
        for station in parse_json(text)? {
            let first = out.len();
            for s in station.stream.unwrap_or_default() {
                if !matches!(s.format.as_deref(), None | Some("2" | "3")) {
                    continue;
                }
                // The same codes as in the records of the stream.
                let sid = format!("FDSN:{}_{}", station.id, s.id);
                let Ok(nslc) = qn_mseed::sid_to_nslc(&sid) else {
                    continue;
                };
                let kind = s.subformat.and_then(|f| f.chars().next()).unwrap_or('D');
                let listed = |o: &StreamInfo| o.kind == kind && o.nslc() == nslc;
                if out[first..].iter().any(listed) {
                    continue;
                }
                out.push(StreamInfo {
                    net: nslc.net,
                    sta: nslc.sta,
                    loc: nslc.loc,
                    cha: nslc.cha,
                    kind,
                    begin: s.start_time.as_deref().and_then(parse_time),
                    end: s.end_time.as_deref().and_then(parse_time),
                });
            }
        }
        return Ok(out);
    }
    let mut station: Option<(String, String)> = None;
    walk(text, |name, a, start| match (name, start) {
        ("station", true) => {
            station = Some((get(a, "network").to_string(), get(a, "name").to_string()))
        }
        ("station", false) => station = None,
        ("stream", true) => {
            let (net, sta) = station.clone().unwrap_or_default();
            out.push(StreamInfo {
                net,
                sta,
                loc: get(a, "location").to_string(),
                cha: get(a, "seedname").to_string(),
                kind: get(a, "type").chars().next().unwrap_or('D'),
                begin: parse_time(get(a, "begin_time")),
                end: parse_time(get(a, "end_time")),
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
    fn attributes_are_unescaped_trimmed_and_matched_by_local_name() {
        let xml = r#"<seedlink><x:station x:name=" ANMO " network="IU&#x20;" description=" a &amp; b " begin_seq=" 10 "><stream seedname=" BHZ " location=" 00 " type="" end_time=" 2021/01/01 00:00:01.5000 "/><y:stream seedname="LHZ" network="ignored" type="Ex"/></x:station><stream seedname="ORPHAN"/></seedlink>"#;
        let st = parse_info_stations(xml).unwrap();
        assert_eq!(
            st,
            vec![StationInfo {
                net: "IU".into(),
                sta: "ANMO".into(),
                description: "a & b".into(),
                begin_seq: Some(10),
                end_seq: None,
            }]
        );
        let s = parse_info_streams(xml).unwrap();
        assert_eq!(s.len(), 3);
        assert_eq!(
            (
                s[0].net.as_str(),
                s[0].sta.as_str(),
                s[0].loc.as_str(),
                s[0].cha.as_str()
            ),
            ("IU", "ANMO", "00", "BHZ")
        );
        assert_eq!(s[0].kind, 'D', "empty type");
        assert_eq!(s[0].begin, None);
        assert_eq!(s[0].end, Some(from_ymdhms(2021, 1, 1, 0, 0, 1.5)));
        assert_eq!(
            (s[1].cha.as_str(), s[1].loc.as_str(), s[1].kind),
            ("LHZ", "", 'E')
        );
        assert_eq!(s[1].net, "IU");
        // A stream outside any station.
        assert_eq!(
            (
                s[2].net.as_str(),
                s[2].sta.as_str(),
                s[2].cha.as_str(),
                s[2].kind
            ),
            ("", "", "ORPHAN", 'D')
        );
        // Repeated attributes and bad escapes are errors.
        assert!(matches!(
            parse_info_stations(r#"<seedlink><station name="A" name="B"/></seedlink>"#),
            Err(SeedLinkError::Xml(_))
        ));
        assert!(matches!(
            parse_info_stations(r#"<seedlink><station name="&bogus;"/></seedlink>"#),
            Err(SeedLinkError::Xml(_))
        ));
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

    #[test]
    fn json_lists_and_errors() {
        let caps = r#"{"software":"x","capability":["SLPROTO:4.0","TIME"]}"#;
        assert!(info_lists(caps, "capability", "TIME"));
        assert!(!info_lists(caps, "capability", "SEQWILDCARD"));
        assert!(!info_lists(caps, "filter", "3"), "no such key");
        let formats = r#"{"format":{"3":{}},"filter":{"native":"","3":"miniSEED 3"}}"#;
        assert!(info_lists(formats, "filter", "3"));
        assert!(!info_lists(r#"{"filter":{"native":""}}"#, "filter", "3"));
        for other in ["", "<seedlink/>", "[]", r#"{"filter":3}"#] {
            assert!(!info_lists(other, "filter", "3"), "{other:?}");
        }
        let refusal = r#"{"error":{"code":"LIMIT","message":"too large"}}"#;
        assert_eq!(info_error(refusal), "LIMIT too large");
        assert_eq!(info_error(r#"{"error":{"code":"AUTH"}}"#), "AUTH");
        assert_eq!(info_error("not JSON"), "INFO refused");
    }

    #[test]
    fn json_stations_and_streams() {
        let json = r#" {"software":"x","started":1,"station":[
            {"id":"TW_NACB","description":null,"start_seq":0,"end_seq":0,"stream":[
                {"id":"_B_H_Z","format":"3","subformat":"D","start_time":"2026-11-07T10:56:43.5Z"},
                {"id":"00_BB_H_Z1"},
                {"id":"OCF","format":"2","subformat":"O"},
                {"id":"00_B_H_Z","format":"X","subformat":"D"}]},
            {"id":"LONE","start_seq":-1,"end_seq":7}]}"#;
        let s = parse_info_streams(json).unwrap();
        assert_eq!(s.len(), 2, "miniSEED with FDSN codes only: {s:?}");
        assert_eq!(s[0].nslc(), Nslc::new("TW", "NACB", "", "BHZ"));
        assert_eq!(
            (s[0].kind, s[0].begin, s[0].end),
            ('D', Some(from_ymdhms(2026, 11, 7, 10, 56, 43.5)), None)
        );
        assert_eq!(s[1].nslc(), Nslc::new("TW", "NACB", "00", "BB_H_Z1"));
        let st = parse_info_stations(json).unwrap();
        assert_eq!((st[0].begin_seq, st[0].end_seq), (Some(0), None));
        assert_eq!((st[1].net.as_str(), st[1].sta.as_str()), ("", "LONE"));
        assert_eq!((st[1].begin_seq, st[1].end_seq), (None, Some(6)));
        assert_eq!(parse_info_stations(r#"{"software":"x"}"#), Ok(vec![]));
        for bad in ["{", r#"{"station":[{}]}"#, r#"{"station":7}"#] {
            assert!(
                matches!(parse_info_streams(bad), Err(SeedLinkError::Json(_))),
                "{bad:?}"
            );
        }
    }

    /// Two formats of a stream are one stream. Null and missing members are
    /// empty lists.
    #[test]
    fn json_lists_with_formats_and_nulls() {
        let json = r#"{"station":[
            {"id":"IU_ANMO","stream":[
                {"id":"00_B_H_Z","format":"2","subformat":"D","end_time":"2026-12-26T04:35:04Z"},
                {"id":"00_B_H_Z","format":"3","subformat":"D","origin":"converted"},
                {"id":"00_B_H_Z","format":"2","subformat":"L"}]},
            {"id":"IU_COLA","stream":null},
            {"id":"IU_MAJO"},
            {"id":"IU_TATO","stream":[{"id":"00_B_H_Z","format":"3"}]}]}"#;
        let streams = parse_info_streams(json).unwrap();
        let short: Vec<_> = streams
            .iter()
            .map(|s| (s.sta.as_str(), s.kind, s.end.is_some()))
            .collect();
        assert_eq!(
            short,
            [
                ("ANMO", 'D', true),
                ("ANMO", 'L', false),
                ("TATO", 'D', false)
            ]
        );
        assert_eq!(parse_info_stations(json).unwrap().len(), 4);
        assert_eq!(parse_info_stations(r#"{"station":null}"#), Ok(Vec::new()));
        assert_eq!(parse_info_streams("{}"), Ok(Vec::new()));
    }
}
