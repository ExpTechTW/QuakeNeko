//! Station travel-time corrections (gdms-eq `internal/pipeline/terms.go`):
//! what a velocity model cannot hold of each station's travel times.
//!
//! Static terms are one pair per station, P and S — the ground beneath it and
//! the average of the paths it sits at the end of (`station_terms.csv`:
//! `station,p,s,loc`). Source-specific station terms (SSST; Richards-Dinger &
//! Shearer 2000, Lin & Shearer 2005) are the station's correction for
//! sources near a point, kept on a grid of 0.1° cells and depth slabs and
//! looked up at the nearest (`station_terms_ssst.csv`:
//! `station,phase,lat,lon,depth,term`); a cell without one falls back to the
//! static term. Terms are added to the model's travel time.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use qn_core::Phase;
use qn_core::traveltime::{Receiver, Source, TravelTime, TravelTimeModel};

use crate::error::VelocityError;

/// SSST horizontal cell size, degrees.
pub const CELL_STEP: f64 = 0.1;
/// SSST depth slabs' centres, km.
pub const CELL_DEPTHS: [f64; 9] = [5.0, 12.0, 20.0, 30.0, 45.0, 70.0, 100.0, 150.0, 220.0];

/// Index of the depth slab nearest `z` (the first on ties).
pub fn depth_index(z: f64) -> usize {
    let (mut best, mut bd) = (0, f64::INFINITY);
    for (i, &c) in CELL_DEPTHS.iter().enumerate() {
        let d = (z - c).abs();
        if d < bd {
            (best, bd) = (i, d);
        }
    }
    best
}

/// A source cell: phase, latitude and longitude in cells, depth slab.
type Cell = (Phase, i16, i16, u8);

fn cell(phase: Phase, lat: f64, lon: f64, z: f64) -> Cell {
    // `as` saturates where Go's conversion would wrap; both are far outside any use.
    (
        phase,
        (lat / CELL_STEP).round() as i16,
        (lon / CELL_STEP).round() as i16,
        depth_index(z) as u8,
    )
}

/// Static and source-specific station terms, s.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StationTerms {
    static_terms: HashMap<String, [f64; 2]>,
    loc: HashMap<String, String>,
    source: HashMap<String, HashMap<Cell, f32>>,
    known: HashSet<String>,
}

fn rows(text: &str) -> impl Iterator<Item = (usize, Vec<&str>)> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| {
            (
                i + 1,
                l.split(',').map(|f| f.trim().trim_matches('"')).collect(),
            )
        })
}

fn phase_index(phase: Phase) -> usize {
    match phase {
        Phase::P => 0,
        Phase::S => 1,
    }
}

impl StationTerms {
    /// No terms (every lookup gives 0).
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses static terms, `station,p,s[,loc]`; the first row is a header
    /// and is skipped, rows with fewer than three fields are skipped, a bad
    /// number is an error (gdms-eq `LoadCorrections`). Fields are trimmed.
    pub fn from_static_csv(text: &str, origin: &str) -> Result<Self, VelocityError> {
        let mut t = Self::new();
        let mut loc_col = None;
        for (n, (line, r)) in rows(text).enumerate() {
            if n == 0 {
                loc_col = r.iter().position(|h| *h == "loc");
                continue;
            }
            if r.len() < 3 {
                continue;
            }
            let num = |s: &str| {
                s.parse::<f64>().map_err(|_| {
                    VelocityError::parse(origin, line, format!("bad correction {s:?}"))
                })
            };
            let (p, s) = (num(r[1])?, num(r[2])?);
            let code = r[0].to_owned();
            if let Some(v) = loc_col.and_then(|c| r.get(c)) {
                t.loc.insert(code.clone(), (*v).to_owned());
            }
            t.static_terms.insert(code.clone(), [p, s]);
            t.known.insert(code);
        }
        Ok(t)
    }

    /// Adds source-specific terms, `station,phase,lat,lon,depth,term`; the
    /// first row is a header and is skipped, as are rows with fewer than six
    /// fields or a phase other than `P`/`S`; a bad number is an error.
    pub fn add_ssst_csv(&mut self, text: &str, origin: &str) -> Result<(), VelocityError> {
        for (n, (line, r)) in rows(text).enumerate() {
            if n == 0 || r.len() < 6 {
                continue;
            }
            let phase = match r[1] {
                "P" => Phase::P,
                "S" => Phase::S,
                _ => continue,
            };
            let mut v = [0.0; 4];
            for (j, f) in r[2..6].iter().enumerate() {
                v[j] = f
                    .parse()
                    .map_err(|_| VelocityError::parse(origin, line, format!("bad number {f:?}")))?;
            }
            let code = r[0].to_owned();
            self.source
                .entry(code.clone())
                .or_default()
                .insert(cell(phase, v[0], v[1], v[2]), v[3] as f32);
            self.known.insert(code);
        }
        Ok(())
    }

    /// Reads the static terms and, when given, the source-specific ones
    /// (each file plain or gzip).
    pub fn load(
        static_path: impl AsRef<Path>,
        ssst_path: Option<&Path>,
    ) -> Result<Self, VelocityError> {
        let read = |p: &Path| crate::gz::read_to_string(p);
        let sp = static_path.as_ref();
        let mut t = Self::from_static_csv(&read(sp)?, &sp.display().to_string())?;
        if let Some(p) = ssst_path {
            t.add_ssst_csv(&read(p)?, &p.display().to_string())?;
        }
        Ok(t)
    }

    /// The key a receiver id's terms are stored under, if any: the full id,
    /// else its bare station code (gdms-eq keys by bare code).
    fn key<'a>(&self, id: &'a str) -> Option<&'a str> {
        crate::station_key_candidates(id).find(|k| self.known.contains(*k))
    }

    /// The correction for a station and phase, for a source at `lat`, `lon`,
    /// `depth_km`: the SSST cell's when there is one, else the static term,
    /// else 0 (gdms-eq `Corrections.Term`).
    pub fn term(&self, id: &str, phase: Phase, lat: f64, lon: f64, depth_km: f64) -> f64 {
        let Some(key) = self.key(id) else { return 0.0 };
        if let Some(v) = self
            .source
            .get(key)
            .and_then(|m| m.get(&cell(phase, lat, lon, depth_km)))
        {
            return f64::from(*v);
        }
        self.static_terms
            .get(key)
            .map_or(0.0, |t| t[phase_index(phase)])
    }

    /// The static term of a station and phase, if it has one.
    pub fn static_term(&self, id: &str, phase: Phase) -> Option<f64> {
        let key = self.key(id)?;
        self.static_terms.get(key).map(|t| t[phase_index(phase)])
    }

    /// The location code of the sensor a station's terms were estimated
    /// from (`""` when the file does not say), or `None` without static
    /// terms (gdms-eq `CalibratedOn`).
    pub fn calibrated_on(&self, id: &str) -> Option<&str> {
        let key = self.key(id)?;
        self.static_terms.get(key)?;
        Some(self.loc.get(key).map_or("", String::as_str))
    }

    /// Number of stations with static terms.
    pub fn len(&self) -> usize {
        self.static_terms.len()
    }

    /// Whether there are no static terms.
    pub fn is_empty(&self) -> bool {
        self.static_terms.is_empty()
    }

    /// Number of source-specific cells.
    pub fn ssst_len(&self) -> usize {
        self.source.values().map(HashMap::len).sum()
    }
}

/// Appended to a model's name when station terms are added to it
/// ([`WithStationTerms`]): the name an origin located with them reports.
pub const NAME_SUFFIX: &str = " + station terms";

/// A model with station terms added to its travel times; derivatives and
/// take-off angles are the inner model's (the terms are piecewise constant).
#[derive(Clone, Debug)]
pub struct WithStationTerms<M: TravelTimeModel> {
    inner: M,
    terms: Arc<StationTerms>,
    name: String,
}

impl<M: TravelTimeModel> WithStationTerms<M> {
    /// Wraps `inner`.
    pub fn new(inner: M, terms: impl Into<Arc<StationTerms>>) -> Self {
        let name = format!("{}{NAME_SUFFIX}", inner.name());
        Self {
            inner,
            terms: terms.into(),
            name,
        }
    }

    /// The wrapped model.
    pub fn inner(&self) -> &M {
        &self.inner
    }

    /// The terms.
    pub fn terms(&self) -> &StationTerms {
        &self.terms
    }
}

impl<M: TravelTimeModel> TravelTimeModel for WithStationTerms<M> {
    fn name(&self) -> &str {
        &self.name
    }

    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        let mut t = self.inner.travel_time(phase, src, rcv)?;
        t.time += self
            .terms
            .term(&rcv.id, phase, src.lat, src.lon, src.depth_km);
        Some(t)
    }
}
