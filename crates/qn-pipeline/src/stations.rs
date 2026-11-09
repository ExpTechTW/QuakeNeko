//! Station metadata as the pipeline looks it up: by [`StationId`], and as
//! the travel-time models' [`Receiver`]s.

use std::collections::HashMap;
use std::path::Path;

use qn_core::traveltime::Receiver;
use qn_core::{Station, StationId};

use crate::error::{PipelineError, Result};

/// The receiver id used for a station everywhere in the pipeline: `NET.STA`
/// (the velocity crate's per-station data fall back to the bare code).
pub fn receiver_id(id: &StationId) -> String {
    id.to_string()
}

/// A station as the travel-time models see it (`id` = `NET.STA`, elevation
/// in km).
pub fn receiver_of(st: &Station) -> Receiver {
    Receiver {
        id: receiver_id(&st.id),
        lat: st.lat,
        lon: st.lon,
        elev_km: st.elev_km(),
    }
}

/// Stations by id. Cheap to query from many threads (`&self` only).
#[derive(Clone, Debug, Default)]
pub struct StationIndex {
    stations: Vec<Station>,
    by_id: HashMap<StationId, usize>,
}

impl StationIndex {
    /// Indexes `stations`; a later duplicate id replaces an earlier one.
    /// Stations with non-finite coordinates are left out.
    pub fn new(stations: impl IntoIterator<Item = Station>) -> Self {
        let mut idx = Self::default();
        for s in stations {
            idx.insert(s);
        }
        idx
    }

    /// Adds or replaces a station (ignored when its coordinates are not finite).
    pub fn insert(&mut self, st: Station) {
        if !(st.lat.is_finite() && st.lon.is_finite() && st.elev_m.is_finite()) {
            return;
        }
        match self.by_id.get(&st.id) {
            Some(&i) => self.stations[i] = st,
            None => {
                self.by_id.insert(st.id.clone(), self.stations.len());
                self.stations.push(st);
            }
        }
    }

    /// The station with this id.
    pub fn get(&self, id: &StationId) -> Option<&Station> {
        self.by_id.get(id).map(|&i| &self.stations[i])
    }

    /// Mutable access, e.g. to attach responses.
    pub fn get_mut(&mut self, id: &StationId) -> Option<&mut Station> {
        self.by_id.get(id).map(|&i| &mut self.stations[i])
    }

    /// The station's receiver.
    pub fn receiver(&self, id: &StationId) -> Option<Receiver> {
        self.get(id).map(receiver_of)
    }

    /// Every station, in insertion order.
    pub fn stations(&self) -> &[Station] {
        &self.stations
    }

    /// Every station's receiver, in insertion order.
    pub fn receivers(&self) -> Vec<Receiver> {
        self.stations.iter().map(receiver_of).collect()
    }

    /// Number of stations.
    pub fn len(&self) -> usize {
        self.stations.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.stations.is_empty()
    }
}

impl FromIterator<Station> for StationIndex {
    fn from_iter<I: IntoIterator<Item = Station>>(iter: I) -> Self {
        Self::new(iter)
    }
}

/// Parses a station list `network,station,lat,lon,elevation_m` (the GDMS
/// `GDMSstations.csv` layout). A header row, blank lines, `#` comments and a
/// UTF-8 BOM are skipped; a row with too few fields or a bad number is an
/// error naming its line. `network` replaces the file's network column
/// (GDMS lists `CWASN`/`TSMIP` where the miniSEED says `TW`).
pub fn parse_station_csv(text: &str, network: Option<&str>) -> Result<Vec<Station>> {
    let mut out = Vec::new();
    let mut header_skipped = false;
    for (i, line) in text.lines().enumerate() {
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line
            .split(',')
            .map(|s| s.trim().trim_matches('"'))
            .collect();
        if f.len() < 5 {
            return Err(PipelineError::parse(
                "station list",
                i + 1,
                format!("{} fields, want network,station,lat,lon,elevation", f.len()),
            ));
        }
        let nums: Vec<Option<f64>> = f[2..5]
            .iter()
            .map(|s| s.parse::<f64>().ok().filter(|v| v.is_finite()))
            .collect();
        let (Some(lat), Some(lon), Some(elev)) = (nums[0], nums[1], nums[2]) else {
            if out.is_empty() && !header_skipped {
                header_skipped = true;
                continue; // a header
            }
            return Err(PipelineError::parse(
                "station list",
                i + 1,
                format!("bad coordinates {:?}", &f[2..5]),
            ));
        };
        if f[1].is_empty() {
            return Err(PipelineError::parse(
                "station list",
                i + 1,
                "empty station code",
            ));
        }
        out.push(Station::new(network.unwrap_or(f[0]), f[1], lat, lon, elev));
    }
    Ok(out)
}

/// Reads [`parse_station_csv`] from a file.
pub fn load_station_csv(path: impl AsRef<Path>, network: Option<&str>) -> Result<Vec<Station>> {
    let p = path.as_ref();
    let text = std::fs::read_to_string(p).map_err(|e| PipelineError::io(p, e))?;
    parse_station_csv(&text, network).map_err(|e| match e {
        PipelineError::Parse { line, msg, .. } => {
            PipelineError::parse(p.display().to_string(), line, msg)
        }
        other => other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_parses_header_comments_and_override() {
        let t = "\u{feff}network,code,lat,lon,elev\n# c\nCWASN,ALS,23.5084,120.8134,2417.00\n\nTSMIP, B011 ,22.1,120.7,-5\n";
        let s = parse_station_csv(t, None).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].id, StationId::new("CWASN", "ALS"));
        assert_eq!(s[1].id.sta, "B011");
        assert_eq!(s[1].elev_m, -5.0);
        let s = parse_station_csv(t, Some("TW")).unwrap();
        assert_eq!(s[0].id, StationId::new("TW", "ALS"));
        assert!(matches!(
            parse_station_csv("TW,A,1,2\n", None),
            Err(PipelineError::Parse { line: 1, .. })
        ));
        assert!(matches!(
            parse_station_csv("TW,A,1,2,3\nTW,B,x,2,3\n", None),
            Err(PipelineError::Parse { line: 2, .. })
        ));
        assert!(parse_station_csv("TW,,1,2,3\n", None).is_err());
        assert!(parse_station_csv("", None).unwrap().is_empty());
    }

    #[test]
    fn load_reports_path() {
        let e = load_station_csv("/nonexistent/x.csv", None).unwrap_err();
        assert!(matches!(e, PipelineError::Io { .. }));
        let dir = std::env::temp_dir().join(format!("qnp-sta-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("s.csv");
        std::fs::write(&p, "TW,A,1,2,3\nTW,B,1,2\n").unwrap();
        match load_station_csv(&p, None).unwrap_err() {
            PipelineError::Parse { origin, line, .. } => {
                assert!(origin.ends_with("s.csv"));
                assert_eq!(line, 2);
            }
            e => panic!("{e}"),
        }
        std::fs::write(&p, "TW,A,1,2,3\n").unwrap();
        assert_eq!(load_station_csv(&p, Some("XX")).unwrap()[0].id.net, "XX");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn index_lookup_replace_and_receivers() {
        let mut idx = StationIndex::new([
            Station::new("TW", "A", 23.0, 121.0, 100.0),
            Station::new("TW", "B", 24.0, 121.5, 0.0),
            Station::new("TW", "NAN", f64::NAN, 121.5, 0.0),
        ]);
        assert_eq!(idx.len(), 2);
        assert!(!idx.is_empty());
        let a = StationId::new("TW", "A");
        let r = idx.receiver(&a).unwrap();
        assert_eq!(r.id, "TW.A");
        assert!((r.elev_km - 0.1).abs() < 1e-12);
        idx.insert(Station::new("TW", "A", 23.5, 121.0, 0.0));
        assert_eq!(idx.len(), 2);
        assert_eq!(idx.get(&a).unwrap().lat, 23.5);
        idx.get_mut(&a).unwrap().name = "x".into();
        assert_eq!(idx.stations()[0].name, "x");
        assert_eq!(idx.receivers().len(), 2);
        assert!(idx.get(&StationId::new("TW", "Z")).is_none());
        let c: StationIndex = vec![Station::new("TW", "C", 1.0, 2.0, 3.0)]
            .into_iter()
            .collect();
        assert_eq!(c.len(), 1);
        assert_eq!(receiver_id(&a), "TW.A");
    }
}
