//! Station metadata as the pipeline looks it up: by [`StationId`], and as
//! the travel-time models' [`Receiver`]s; co-located stations as one site
//! ([`Sites`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use qn_core::traveltime::Receiver;
use qn_core::{Phase, Pick, Station, StationId, geo};

use crate::error::{PipelineError, Result};

/// Stations closer than this horizontally are one site, km: the same vault
/// listed under two network codes (G.INU and PS.INU, KG.TJN and PS.TJN,
/// IU.TATO and TW.TATO), whose picks are the same arrivals. Association and
/// the likelihood count each site once (`docs/ASSOCIATION.md`).
pub const SITE_RADIUS_KM: f64 = 1.0;

/// ... when their elevations differ by at most this, m: a borehole sensor
/// hundreds of metres below a surface one records its own arrivals.
pub const SITE_ELEV_M: f64 = 100.0;

/// For each of `points` (latitude and longitude in degrees, elevation in
/// m), the index of its site: the lowest index among the points linked to
/// it by pairs within `radius_km` horizontally and `elev_m` vertically
/// (linked transitively). A point with non-finite coordinates, and every
/// point when `radius_km` is not positive, is its own site.
pub fn site_groups(points: &[(f64, f64, f64)], radius_km: f64, elev_m: f64) -> Vec<usize> {
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut parent: Vec<usize> = (0..points.len()).collect();
    if radius_km.is_nan() || radius_km <= 0.0 {
        return parent;
    }
    let mut order: Vec<usize> = (0..points.len())
        .filter(|&i| points[i].0.is_finite() && points[i].1.is_finite())
        .collect();
    order.sort_by(|&a, &b| points[a].0.total_cmp(&points[b].0));
    let reach_deg = radius_km / geo::KM_PER_DEG;
    for (k, &i) in order.iter().enumerate() {
        let (lat, lon, elev) = points[i];
        for &j in &order[k + 1..] {
            let (lat2, lon2, elev2) = points[j];
            if lat2 - lat > reach_deg {
                break;
            }
            if (elev - elev2).abs() <= elev_m && geo::distance_km(lat, lon, lat2, lon2) <= radius_km
            {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                // The lower root stays: each root is its group's lowest index.
                parent[a.max(b)] = a.min(b);
            }
        }
    }
    (0..points.len()).map(|i| root(&mut parent, i)).collect()
}

/// Co-located stations ([`SITE_RADIUS_KM`], [`SITE_ELEV_M`], or the radius
/// and elevation given): each station's site, named by the lowest station
/// id among its members. A station alone at its site, or unknown here, is
/// its own site; [`Default`] makes every station its own site.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sites {
    /// Stations that share their site with another, to the site's name.
    shared: BTreeMap<StationId, StationId>,
}

impl Sites {
    /// The sites of `stations` ([`site_groups`] over their positions).
    pub fn new<'a>(
        stations: impl IntoIterator<Item = &'a Station>,
        radius_km: f64,
        elev_m: f64,
    ) -> Self {
        let mut list: Vec<&Station> = stations.into_iter().collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        list.dedup_by(|a, b| a.id == b.id);
        let points: Vec<(f64, f64, f64)> = list.iter().map(|s| (s.lat, s.lon, s.elev_m)).collect();
        let group = site_groups(&points, radius_km, elev_m);
        let mut size = vec![0usize; list.len()];
        for &g in &group {
            size[g] += 1;
        }
        let shared = group
            .iter()
            .enumerate()
            .filter(|&(_, &g)| size[g] > 1)
            .map(|(i, &g)| (list[i].id.clone(), list[g].id.clone()))
            .collect();
        Self { shared }
    }

    /// The site of `station`: the lowest id among its site's stations.
    pub fn site(&self, station: &StationId) -> StationId {
        self.shared
            .get(station)
            .cloned()
            .unwrap_or_else(|| station.clone())
    }

    /// Whether every station is its own site.
    pub fn is_empty(&self) -> bool {
        self.shared.is_empty()
    }

    /// The stations that share their site with another, and the site's
    /// name, by station.
    pub fn shared(&self) -> impl Iterator<Item = (&StationId, &StationId)> {
        self.shared.iter()
    }

    /// The distinct (site, phase) pairs among `picks`: a phase picked on two
    /// stations of one site counts once.
    pub fn phases<'a>(&self, picks: impl IntoIterator<Item = &'a Pick>) -> usize {
        picks
            .into_iter()
            .map(|p| (self.site(&p.nslc.station_id()), p.phase))
            .collect::<BTreeSet<(StationId, Phase)>>()
            .len()
    }
}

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
///
/// A code written `A002(TAP002)` (GDMS's TSMIP rows) is station `A002`, the
/// code its miniSEED and RESP files carry, named `TAP002`, its older code.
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
        let (code, name) = match f[1].strip_suffix(')').and_then(|c| c.split_once('(')) {
            Some((code, older)) if !code.trim().is_empty() => (code.trim(), older.trim()),
            _ => (f[1], ""),
        };
        out.push(Station {
            name: name.into(),
            ..Station::new(network.unwrap_or(f[0]), code, lat, lon, elev)
        });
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
        // TSMIP rows carry both codes: the miniSEED's, then the older one.
        let s = parse_station_csv("TSMIP,A002(TAP002),25.1258,121.4669,10.00\n", Some("TW"));
        let s = s.unwrap();
        assert_eq!(s[0].id, StationId::new("TW", "A002"));
        assert_eq!(s[0].name, "TAP002");
        let s = parse_station_csv("TW,(TAP002),1,2,3\nTW,A(,1,2,3\n", None).unwrap();
        assert_eq!((s[0].id.sta.as_str(), s[0].name.as_str()), ("(TAP002)", ""));
        assert_eq!((s[1].id.sta.as_str(), s[1].name.as_str()), ("A(", ""));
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

    /// Sites: the stations within 1 km and 100 m of each other, linked
    /// transitively, named by their lowest id (G.INU and PS.INU 0.2 km
    /// apart, KG.TJN and PS.TJN 0.4 km); a station 1.5 km away, a borehole
    /// 300 m below, a far station, and everything at radius 0 stay alone.
    #[test]
    fn co_located_stations_are_one_site() {
        let sts = [
            Station::new("PS", "INU", 35.3482, 137.0285, 132.3),
            Station::new("G", "INU", 35.35, 137.029, 132.0),
            Station::new("KG", "TJN", 36.38052, 127.36174, 86.1),
            Station::new("PS", "TJN", 36.3772, 127.3638, 60.0),
            Station::new("XX", "NEAR", 35.3482, 137.045, 132.0), // 1.5 km east
            Station::new("XX", "BORE", 35.35, 137.029, -170.0),  // 302 m below
            Station::new("TW", "A", 23.5, 121.0, 0.0),
            // A chain: B–C 0.8 km, C–D 0.8 km (B–D 1.6 km).
            Station::new("TW", "B", 24.0, 121.0, 0.0),
            Station::new("TW", "C", 24.0072, 121.0, 0.0),
            Station::new("TW", "D", 24.0144, 121.0, 0.0),
        ];
        let s = Sites::new(&sts, SITE_RADIUS_KM, SITE_ELEV_M);
        let id = |n: &str, c: &str| StationId::new(n, c);
        assert_eq!(s.site(&id("PS", "INU")), id("G", "INU"));
        assert_eq!(s.site(&id("G", "INU")), id("G", "INU"));
        assert_eq!(s.site(&id("PS", "TJN")), id("KG", "TJN"));
        for alone in [
            id("XX", "NEAR"),
            id("XX", "BORE"),
            id("TW", "A"),
            id("ZZ", "Q"),
        ] {
            assert_eq!(s.site(&alone), alone);
        }
        for chained in ["B", "C", "D"] {
            assert_eq!(s.site(&id("TW", chained)), id("TW", "B"));
        }
        assert_eq!(s.shared().count(), 7);
        assert!(!s.is_empty());
        assert!(Sites::new(&sts, 0.0, SITE_ELEV_M).is_empty());
        assert!(Sites::new(&sts, f64::NAN, SITE_ELEV_M).is_empty());
        assert!(Sites::default().is_empty());
        // The groups by index, and a point without coordinates.
        let pts = [
            (35.35, 137.029, 0.0),
            (f64::NAN, 137.0, 0.0),
            (35.3482, 137.0285, 0.0),
        ];
        assert_eq!(site_groups(&pts, 1.0, 100.0), vec![0, 1, 0]);
        // One phase on both stations of a site counts once.
        let p =
            |net: &str, phase| Pick::manual(qn_core::Nslc::new(net, "INU", "", "HHZ"), phase, 1.0);
        let picks = [p("G", Phase::P), p("PS", Phase::P), p("PS", Phase::S)];
        assert_eq!(s.phases(&picks), 2);
        assert_eq!(Sites::default().phases(&picks), 3);
    }
}
