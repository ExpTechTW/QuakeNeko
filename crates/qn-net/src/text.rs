//! Parsers for the FDSN `format=text` station and event responses.

use crate::fdsn::{EventSummary, FdsnError};
use qn_core::{ChannelInfo, Epoch, ResponseUnits, Station};
use std::collections::HashMap;

fn err(line: usize, message: impl Into<String>) -> FdsnError {
    FdsnError::Parse {
        line,
        message: message.into(),
    }
}

fn num(line: usize, what: &str, s: &str) -> Result<f64, FdsnError> {
    s.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| err(line, format!("bad {what} {s:?}")))
}

fn opt_num(line: usize, what: &str, s: &str) -> Result<Option<f64>, FdsnError> {
    if s.is_empty() {
        Ok(None)
    } else {
        num(line, what, s).map(Some)
    }
}

fn opt_time(line: usize, what: &str, s: &str) -> Result<Option<Epoch>, FdsnError> {
    if s.is_empty() {
        return Ok(None);
    }
    qn_core::time::parse(s)
        .map(Some)
        .ok_or_else(|| err(line, format!("bad {what} {s:?}")))
}

/// Data rows of a text response: `(1-based line number, trimmed fields)`.
fn rows(text: &str) -> impl Iterator<Item = (usize, Vec<&str>)> {
    text.lines().enumerate().filter_map(|(i, l)| {
        let l = l.trim();
        if l.is_empty() || l.starts_with('#') {
            None
        } else {
            Some((i + 1, l.split('|').map(str::trim).collect()))
        }
    })
}

/// Collects stations in first-seen order; coordinates are replaced only by a
/// row with a later start time.
#[derive(Default)]
struct Grouper {
    stations: Vec<Station>,
    index: HashMap<(String, String), usize>,
    latest: Vec<Option<Epoch>>,
}

impl Grouper {
    fn station(
        &mut self,
        net: &str,
        sta: &str,
        coords: (f64, f64, f64),
        start: Option<Epoch>,
    ) -> &mut Station {
        let key = (net.to_string(), sta.to_string());
        let i = match self.index.get(&key) {
            Some(&i) => {
                let s = &mut self.stations[i];
                let existing_finite = s.lat.is_finite() && s.lon.is_finite();
                let incoming_finite = coords.0.is_finite() && coords.1.is_finite();
                if (start > self.latest[i] && (incoming_finite || !existing_finite))
                    || (!existing_finite && incoming_finite)
                {
                    (s.lat, s.lon, s.elev_m) = coords;
                    if start > self.latest[i] {
                        self.latest[i] = start;
                    }
                }
                i
            }
            None => {
                self.stations
                    .push(Station::new(net, sta, coords.0, coords.1, coords.2));
                self.latest.push(start);
                self.index.insert(key, self.stations.len() - 1);
                self.stations.len() - 1
            }
        };
        &mut self.stations[i]
    }
}

/// Parses a station-service text response at `level=channel` (17 columns:
/// `Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|
/// Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|
/// StartTime|EndTime`) or `level=station` (8 columns:
/// `Network|Station|Latitude|Longitude|Elevation|SiteName|StartTime|EndTime`).
///
/// Rows are grouped into one [`Station`] per network and station code, in
/// first-seen order. A station's coordinates come from its first channel
/// row, or, at station level, from its latest epoch.
/// Channel rows become [`ChannelInfo`]s with `sensitivity = Scale`
/// (counts per `ScaleUnits`); empty numeric fields become 0 / `None`.
pub fn parse_station_text(text: &str) -> Result<Vec<Station>, FdsnError> {
    let mut g = Grouper::default();
    for (line, f) in rows(text) {
        match f.len() {
            17 => {
                let coords = (
                    opt_num(line, "latitude", f[4])?.unwrap_or(f64::NAN),
                    opt_num(line, "longitude", f[5])?.unwrap_or(f64::NAN),
                    opt_num(line, "elevation", f[6])?.unwrap_or(0.0),
                );
                let start = opt_time(line, "start time", f[15])?;
                let (units, per_si) = if f[13].is_empty() {
                    (ResponseUnits::default(), 1.0)
                } else {
                    ResponseUnits::from_seed(f[13])
                };
                let ch = ChannelInfo {
                    loc: if f[2] == "--" {
                        String::new()
                    } else {
                        f[2].to_string()
                    },
                    cha: f[3].to_string(),
                    rate: opt_num(line, "sample rate", f[14])?.unwrap_or(0.0),
                    azimuth: opt_num(line, "azimuth", f[8])?.unwrap_or(0.0),
                    dip: opt_num(line, "dip", f[9])?.unwrap_or(0.0),
                    depth_m: opt_num(line, "depth", f[7])?.unwrap_or(0.0),
                    start,
                    end: opt_time(line, "end time", f[16])?,
                    sensitivity: opt_num(line, "scale", f[11])?.map(|s| s * per_si),
                    sensitivity_freq: opt_num(line, "scale frequency", f[12])?,
                    units,
                    paz: None,
                };
                // Channel rows: the station takes its first row's coordinates.
                g.station(f[0], f[1], coords, None).channels.push(ch);
            }
            8 => {
                let coords = (
                    opt_num(line, "latitude", f[2])?.unwrap_or(f64::NAN),
                    opt_num(line, "longitude", f[3])?.unwrap_or(f64::NAN),
                    opt_num(line, "elevation", f[4])?.unwrap_or(0.0),
                );
                let start = opt_time(line, "start time", f[6])?;
                opt_time(line, "end time", f[7])?;
                let latest = g
                    .index
                    .get(&(f[0].to_string(), f[1].to_string()))
                    .map(|&i| g.latest[i]);
                let newer = latest.is_none_or(|l| start > l);
                let s = g.station(f[0], f[1], coords, start);
                if newer || s.name.is_empty() {
                    s.name = f[5].to_string();
                }
            }
            n => {
                return Err(err(
                    line,
                    format!("expected 17 (channel) or 8 (station) columns, found {n}"),
                ));
            }
        }
    }
    Ok(g.stations)
}

/// Parses an event-service text response:
/// `EventID|Time|Latitude|Longitude|Depth/km|Author|Catalog|Contributor|
/// ContributorID|MagType|Magnitude|MagAuthor|EventLocationName` — the first
/// five columns are required, later ones may be missing, extra trailing
/// columns (USGS `EventType`) are ignored. An empty depth gives `NaN`, an
/// empty magnitude `None`.
pub fn parse_event_text(text: &str) -> Result<Vec<EventSummary>, FdsnError> {
    let mut out = Vec::new();
    for (line, f) in rows(text) {
        if f.len() < 5 {
            return Err(err(
                line,
                format!("expected at least 5 columns, found {}", f.len()),
            ));
        }
        let col = |i: usize| f.get(i).copied().unwrap_or("").to_string();
        let time =
            qn_core::time::parse(f[1]).ok_or_else(|| err(line, format!("bad time {:?}", f[1])))?;
        out.push(EventSummary {
            id: f[0].to_string(),
            time,
            lat: num(line, "latitude", f[2])?,
            lon: num(line, "longitude", f[3])?,
            depth_km: opt_num(line, "depth", f[4])?.unwrap_or(f64::NAN),
            author: col(5),
            catalog: col(6),
            contributor: col(7),
            contributor_id: col(8),
            mag_type: col(9),
            magnitude: opt_num(line, "magnitude", f.get(10).copied().unwrap_or(""))?,
            mag_author: col(11),
            location_name: col(12),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_rows_group_and_fill() {
        let t = "#Network | Station | Location | Channel | Latitude | Longitude | Elevation | Depth | Azimuth | Dip | SensorDescription | Scale | ScaleFreq | ScaleUnits | SampleRate | StartTime | EndTime\n\
                 TW|NACB||BHZ|24.1738|121.594704|130.0|0.0|0.0|-90.0|STS-2|2.50877E9|0.2|M/S|20.0|2007-09-11T07:25:20.0000|\n\
                 \n\
                 TW|NACB|--|BHN|24.1738|121.594704|130.0|0.0|0.0|0.0|STS-2|||||2007-09-11T07:25:20.0000|2010-01-01T00:00:00\n";
        let s = parse_station_text(t).unwrap();
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].id.to_string(), "TW.NACB");
        assert_eq!(s[0].channels.len(), 2);
        let z = &s[0].channels[0];
        assert_eq!(
            (z.loc.as_str(), z.cha.as_str(), z.rate, z.dip),
            ("", "BHZ", 20.0, -90.0)
        );
        assert_eq!(z.sensitivity, Some(2.50877e9));
        assert_eq!(z.sensitivity_freq, Some(0.2));
        assert_eq!(z.units, ResponseUnits::Velocity);
        assert_eq!(z.end, None);
        let n = &s[0].channels[1];
        assert_eq!(n.loc, "");
        assert_eq!(
            (n.sensitivity, n.sensitivity_freq, n.rate),
            (None, None, 0.0)
        );
        assert_eq!(n.units, ResponseUnits::Velocity);
        assert_eq!(n.end, qn_core::time::parse("2010-01-01T00:00:00"));
    }

    #[test]
    fn channel_rows_allow_empty_coordinates_without_dropping_located_stations() {
        let t = "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n\
                 IU|GUMO|00|BHZ|||||||||||40|2026-12-14T02:34:26.494500|\n\
                 XX|TAO1|00|EHZ|24.9293|121.3168|81|0|0|-90|||||250|2026-12-14T02:34:28.392000|\n";
        let s = parse_station_text(t).unwrap();
        assert_eq!(s.len(), 2);
        assert!(s[0].lat.is_nan() && s[0].lon.is_nan());
        assert_eq!(s[1].id.to_string(), "XX.TAO1");
        assert_eq!((s[1].lat, s[1].lon, s[1].elev_m), (24.9293, 121.3168, 81.0));
        assert_eq!(s[1].channels[0].rate, 250.0);
    }

    #[test]
    fn station_rows_keep_latest_epoch() {
        let t = "TW|LYUB|22.0017|121.584|40.0|Lanyu|1997-08-07T00:00:00|1998-07-16T00:00:00\n\
                 TW|LYUB|22.0485|121.5121|45.3|Lanyu new|2012-05-29T09:00:00|\n\
                 TW|LYUB|22.0373|121.5581|324.0|Lanyu mid|1998-07-16T00:00:00|2012-05-29T09:00:00\n";
        let s = parse_station_text(t).unwrap();
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].lat, s[0].lon, s[0].elev_m), (22.0485, 121.5121, 45.3));
        assert_eq!(s[0].name, "Lanyu new");
        assert!(s[0].channels.is_empty());
    }

    #[test]
    fn station_text_errors() {
        let e = parse_station_text("# header\nTW|NACB|x|121|1|n|2020-01-01|\n").unwrap_err();
        assert_eq!(
            e,
            FdsnError::Parse {
                line: 2,
                message: "bad latitude \"x\"".into()
            }
        );
        let e = parse_station_text("TW|NACB|1|2\n").unwrap_err();
        assert!(matches!(e, FdsnError::Parse { line: 1, .. }));
        let e = parse_station_text("TW|NACB|1|2|3|n|yesterday|\n").unwrap_err();
        assert!(matches!(e, FdsnError::Parse { line: 1, .. }));
        let e = parse_station_text("TW|NACB|1|2|NaN|n||\n").unwrap_err();
        assert!(matches!(e, FdsnError::Parse { .. }));
        assert_eq!(parse_station_text("").unwrap(), vec![]);
        assert_eq!(
            parse_station_text("<html>oops</html>").unwrap_err(),
            FdsnError::Parse {
                line: 1,
                message: "expected 17 (channel) or 8 (station) columns, found 1".into()
            }
        );
    }

    #[test]
    fn events_tolerate_missing_and_extra_columns() {
        let t = "#EventID|Time|Latitude|Longitude|Depth/km|Author|Catalog|Contributor|ContributorID|MagType|Magnitude|MagAuthor|EventLocationName|EventType\n\
                 a1|2024-04-02T23:58:12.173|23.8356|121.5976|40|us|us|us|a1|mww|7.4|us|Hualien|earthquake\n\
                 b2|2024-04-03T00:00:00|1|2|\n\
                 c3|2024-04-03T00:00:00|1|2|3|||||Mw||\n";
        let e = parse_event_text(t).unwrap();
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].magnitude, Some(7.4));
        assert_eq!(e[0].location_name, "Hualien");
        assert_eq!(
            e[0].time,
            qn_core::time::from_ymdhms(2024, 4, 2, 23, 58, 12.173)
        );
        assert!(e[1].depth_km.is_nan());
        assert_eq!(e[1].magnitude, None);
        assert_eq!(e[1].author, "");
        assert_eq!(e[2].mag_type, "Mw");
        assert_eq!(e[2].magnitude, None);
        assert!(parse_event_text("x|2024-01-01|1|2\n").is_err());
        assert!(parse_event_text("x|notatime|1|2|3\n").is_err());
        assert!(parse_event_text("x|2024-01-01|1|2|3|a|b|c|d|M|big\n").is_err());
    }
}
