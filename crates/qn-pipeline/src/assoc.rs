//! Phase association: a port of gdms-eq's `internal/assoc`, a grid-search
//! associator in the manner of REAL (Zhang et al. 2019), taken best first.
//!
//! A window of automatic picks holds arrivals of several earthquakes and of
//! noise; the locator wants one event's arrivals. Every unassigned P pick is
//! tried as an event's first arrival: for each node of a coarse hypocentre
//! grid within reach of the seed's station the seed fixes an origin time,
//! and every other pick is tested against that node's predicted P and S
//! times. The node explaining the most probability-weighted arrivals —
//! each pick's probability discounted by its misfit, half at the tolerance's
//! edge, and only the best pick per station and phase — is the candidate.
//! With [`AssocConfig::site_radius_km`] set, co-located stations are one
//! site: the best pick per site and phase votes, and the station minima
//! count sites.
//!
//! Candidates are taken best first, not in time order: every eligible seed
//! is searched once (in parallel), the best-scoring candidate is offered to
//! the caller's consumer, its picks leave the pool, and any candidate that
//! counted one of them is searched again before it can be offered. Under a
//! large earthquake, a noise pick just before its first P would otherwise
//! seed a distorted copy that steals half its arrivals.
//!
//! Travel times from every node to every station are tabulated once
//! ([`AssocGrid::new`]): the 1-D model's through a (distance, depth) table at
//! node depth + station elevation, replaced by a station's 3-D table where it
//! has one. The arithmetic follows gdms-eq exactly (haversine distances,
//! `f32` times, the same accumulation order), so the candidates are the
//! same; `tests/assoc_parity.rs` checks it against the Go code.
//!
//! Beyond the box, an out-of-network grid ([`AssocGrid::add_outer`],
//! [`OuterConfig`]) holds coarser nodes out to about 10° from the nearest
//! station, spaced wider the farther they lie, timed by the regional 1-D
//! model to 1000 km and a global table beyond. It is searched after the
//! box, over the picks the box's events left, with tolerances that grow
//! with the travel time and stricter counts; its candidates are marked
//! [`Candidate::outer`]. Without it (or with no candidate there) the
//! association is the box's alone, as before.
//!
//! [`associate`] is the convenience form over [`Pick`]s that accepts every
//! candidate; `crate::workflow` runs it with gdms-eq's locate-and-check
//! consumer.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};
use std::sync::Arc;

use parking_lot::Mutex;
use qn_core::traveltime::{Receiver, Source, TravelTimeModel};
use qn_core::{Epoch, Phase, Pick};
use qn_velocity::{LayeredModel, LayeredTable, TableSet};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::error::{PipelineError, Result};
use crate::stations::{StationIndex, receiver_id};

/// Associator settings. [`Default`] is gdms-eq's `assoc` package defaults
/// (Taiwan's box); a non-positive (or NaN) value takes its default when the
/// grid is built, as Go's zero values do.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AssocConfig {
    /// Grid's southern edge, degrees. Default 21.0.
    pub lat_min: f64,
    /// Northern edge. Default 26.5.
    pub lat_max: f64,
    /// Western edge. Default 118.5.
    pub lon_min: f64,
    /// Eastern edge. Default 124.5.
    pub lon_max: f64,
    /// Node spacing, degrees. Default 0.1.
    pub step: f64,
    /// Node depths, km. Default 3, 8, 13, 18, 25, 35, 50, 70, 100, 140, 190, 250.
    pub depths: Vec<f64>,
    /// Only nodes whose P time to the seed's station is under this (s) are
    /// tried: the seed is the earliest P. Default 40.
    pub seed_reach: f64,
    /// P match tolerance at the grid stage, s. Default 2.
    pub tol_p: f64,
    /// S match tolerance, s. Default 3.
    pub tol_s: f64,
    /// Predictions past this travel time are ignored, s. Default 120.
    pub max_tt: f64,
    /// P picks a candidate needs. Default 4.
    pub min_p: usize,
    /// P + S picks a candidate needs. Default 6.
    pub min_picks: usize,
    /// Stations a candidate needs. Default 4.
    pub min_sta: usize,
    /// Picks below this probability neither seed nor vote. Default 0.5.
    pub min_prob: f64,
    /// Stations closer than this horizontally, km (and within
    /// [`Self::site_elev_m`] in elevation), are one site
    /// ([`crate::stations::site_groups`]): per node a site votes once per
    /// phase (its best vote) and counts once toward `min_p` and `min_sta`.
    /// 0 (the default, gdms-eq's grid): every station is its own site. The
    /// automatic pipeline sets [`crate::stations::SITE_RADIUS_KM`].
    pub site_radius_km: f64,
    /// Largest elevation difference within one site, m. Default 100
    /// ([`crate::stations::SITE_ELEV_M`]).
    pub site_elev_m: f64,
}

impl Default for AssocConfig {
    fn default() -> Self {
        Self {
            lat_min: 21.0,
            lat_max: 26.5,
            lon_min: 118.5,
            lon_max: 124.5,
            step: 0.1,
            depths: vec![
                3.0, 8.0, 13.0, 18.0, 25.0, 35.0, 50.0, 70.0, 100.0, 140.0, 190.0, 250.0,
            ],
            seed_reach: 40.0,
            tol_p: 2.0,
            tol_s: 3.0,
            max_tt: 120.0,
            min_p: 4,
            min_picks: 6,
            min_sta: 4,
            min_prob: 0.5,
            site_radius_km: 0.0,
            site_elev_m: crate::stations::SITE_ELEV_M,
        }
    }
}

impl AssocConfig {
    /// The configuration the grid is built with: non-positive or NaN values
    /// replaced by the defaults (gdms-eq `withDefaults`; Go replaces exact
    /// zeros, NaN and negatives are also replaced here).
    pub fn effective(&self) -> AssocConfig {
        let d = AssocConfig::default();
        let pos = |v: f64, def: f64| if v > 0.0 { v } else { def };
        // Edges may legitimately be negative (southern/western hemispheres):
        // only exact zero or NaN takes the default, as in Go.
        let edge = |v: f64, def: f64| if v == 0.0 || v.is_nan() { def } else { v };
        let cnt = |v: usize, def: usize| if v == 0 { def } else { v };
        AssocConfig {
            lat_min: edge(self.lat_min, d.lat_min),
            lat_max: edge(self.lat_max, d.lat_max),
            lon_min: edge(self.lon_min, d.lon_min),
            lon_max: edge(self.lon_max, d.lon_max),
            step: pos(self.step, d.step),
            depths: if self.depths.is_empty() {
                d.depths
            } else {
                self.depths.clone()
            },
            seed_reach: pos(self.seed_reach, d.seed_reach),
            tol_p: pos(self.tol_p, d.tol_p),
            tol_s: pos(self.tol_s, d.tol_s),
            max_tt: pos(self.max_tt, d.max_tt),
            min_p: cnt(self.min_p, d.min_p),
            min_picks: cnt(self.min_picks, d.min_picks),
            min_sta: cnt(self.min_sta, d.min_sta),
            min_prob: pos(self.min_prob, d.min_prob),
            site_radius_km: pos(self.site_radius_km, d.site_radius_km),
            site_elev_m: pos(self.site_elev_m, d.site_elev_m),
        }
    }

    /// This configuration with the grid box set to the stations' extent plus
    /// `margin_deg` on every side (for networks outside Taiwan).
    pub fn around_stations(&self, stations: &[AssocStation], margin_deg: f64) -> AssocConfig {
        let mut c = self.clone();
        let fin = stations
            .iter()
            .filter(|s| s.lat.is_finite() && s.lon.is_finite());
        let (mut a, mut b, mut e, mut f) = (
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
        );
        for s in fin {
            a = a.min(s.lat);
            b = b.max(s.lat);
            e = e.min(s.lon);
            f = f.max(s.lon);
        }
        if a.is_finite() {
            let m = margin_deg.max(0.0);
            c.lat_min = (a - m).max(-90.0);
            c.lat_max = (b + m).min(90.0);
            c.lon_min = e - m;
            c.lon_max = f + m;
        }
        c
    }
}

/// The out-of-network search ([`AssocGrid::add_outer`]): nodes outside the
/// association box out to [`Self::reach_km`] from the nearest station, and
/// what a candidate there needs. Earthquakes beyond the stations reach them
/// from one side, late and at a regional or teleseismic distance where the
/// models are poorer, so the nodes are coarser, the tolerances grow with
/// the travel time and the counts are higher than the box's
/// (`docs/ASSOCIATION.md`, "Out-of-network earthquakes", for the values).
/// The judge's own gates for these candidates are in
/// [`crate::workflow::OuterJudge`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OuterConfig {
    /// Search beyond the box. Default true.
    pub enabled: bool,
    /// Nodes up to this far from the nearest station, km. Default 1100
    /// (about 10°).
    pub reach_km: f64,
    /// Node spacing next to the stations, degrees (north–south; east–west
    /// the same distance in km). Default 0.2.
    pub min_step_deg: f64,
    /// The spacing grows with the distance to the nearest station, to this
    /// share of it (in steps of 1.5×). Default 0.05: at 1000 km a node
    /// 25 km off moves a P 500 km wide across the network by about 1.5 s.
    pub step_share: f64,
    /// Node depths, km. Default 10, 35, 70, 120, 200, 300.
    pub depths: Vec<f64>,
    /// Stations up to this far from a node take part, km. Default 2500.
    pub max_station_km: f64,
    /// Only nodes whose P time to the seed's station is under this take
    /// part, s. Default 150: the P from [`Self::reach_km`].
    pub seed_reach: f64,
    /// Predictions past this travel time are ignored, s. Default 330: the
    /// P from [`Self::max_station_km`].
    pub max_tt: f64,
    /// P tolerance at zero travel time, s: `tol_p + frac·tt`. Default 2.
    pub tol_p: f64,
    /// S tolerance at zero travel time, s. Default 3.
    pub tol_s: f64,
    /// Growth of the tolerances per second of travel time. Default 0.04.
    pub frac: f64,
    /// P sites a candidate needs. Default 6.
    pub min_p: usize,
    /// Sites a candidate needs. Default 6.
    pub min_sta: usize,
    /// P + S picks a candidate needs. Default 6.
    pub min_picks: usize,
}

impl Default for OuterConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            reach_km: 1100.0,
            min_step_deg: 0.2,
            step_share: 0.05,
            depths: vec![10.0, 35.0, 70.0, 120.0, 200.0, 300.0],
            max_station_km: 2500.0,
            seed_reach: 150.0,
            max_tt: 330.0,
            tol_p: 2.0,
            tol_s: 3.0,
            frac: 0.04,
            min_p: 6,
            min_sta: 6,
            min_picks: 6,
        }
    }
}

impl OuterConfig {
    /// Whether the settings make a search: enabled, positive and finite
    /// reach, spacing and tolerances, some finite depths.
    fn usable(&self) -> bool {
        let pos = |v: f64| v.is_finite() && v > 0.0;
        self.enabled
            && pos(self.reach_km)
            && pos(self.min_step_deg)
            && self.step_share.is_finite()
            && self.step_share >= 0.0
            && pos(self.max_station_km)
            && pos(self.seed_reach)
            && pos(self.max_tt)
            && pos(self.tol_p)
            && pos(self.tol_s)
            && self.frac.is_finite()
            && self.frac >= 0.0
            && !self.depths.is_empty()
            && self.depths.iter().all(|z| z.is_finite())
    }

    /// The node spacing, degrees, at `d_km` from the nearest station:
    /// [`Self::min_step_deg`] × 1.5^k, the largest such step not above
    /// [`Self::step_share`] of the distance.
    pub fn step_at(&self, d_km: f64) -> f64 {
        let want = self.step_share * d_km / qn_core::geo::KM_PER_DEG;
        let mut step = self.min_step_deg;
        while step * 1.5 <= want {
            step *= 1.5;
        }
        step
    }
}

/// A site picks can come from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssocStation {
    /// The key its 3-D tables are looked up by (`NET.STA` or a bare code).
    pub code: String,
    /// Latitude, degrees.
    pub lat: f64,
    /// Longitude, degrees.
    pub lon: f64,
    /// km above sea level.
    pub elev_km: f64,
}

/// One arrival offered to the associator.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssocPick {
    /// Index into the station list.
    pub sta: usize,
    /// P or S.
    pub phase: Phase,
    /// Seconds after the caller's reference instant.
    pub t: f64,
    /// Probability (0–1).
    pub prob: f64,
}

/// One association: its picks and the grid node that explained them
/// (gdms-eq `assoc.Event`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    /// Node latitude, degrees.
    pub lat: f64,
    /// Node longitude, degrees.
    pub lon: f64,
    /// Node depth, km.
    pub depth: f64,
    /// Origin time, seconds after the reference instant.
    pub t0: f64,
    /// The P pick the search started from (index into the picks).
    pub seed: usize,
    /// Indices into the picks, ascending: the closest pick per station and
    /// phase within tolerance.
    pub picks: Vec<usize>,
    /// The probability-weighted support.
    pub score: f64,
    /// A node of the out-of-network grid ([`AssocGrid::add_outer`]).
    #[serde(default)]
    pub outer: bool,
}

/// gdms-eq `geo.DistAz`'s distance: haversine on a 6371 km sphere.
fn dist_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    const RAD: f64 = std::f64::consts::PI / 180.0;
    let (p1, p2) = (lat1 * RAD, lat2 * RAD);
    let dl = (lon2 - lon1) * RAD;
    let (sp, sl) = (((p2 - p1) / 2.0).sin(), (dl / 2.0).sin());
    let a = sp * sp + p1.cos() * p2.cos() * sl * sl;
    2.0 * 6371.0 * a.sqrt().min(1.0).asin()
}

/// The out-of-network grid's columns (latitude, longitude) and the area
/// they stand for, km²: outside `inner`'s box, within `cfg.reach_km` of the
/// nearest station, each at the spacing [`OuterConfig::step_at`] its
/// distance asks (a regular grid per spacing, north–south in degrees,
/// east–west the same distance in km).
fn outer_columns(
    stations: &[AssocStation],
    inner: &AssocConfig,
    cfg: &OuterConfig,
) -> Result<(Vec<(f64, f64)>, f64)> {
    use qn_core::geo::{KM_PER_DEG, distance_km};
    let (mut la0, mut la1, mut lo0, mut lo1) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for s in stations {
        la0 = la0.min(s.lat);
        la1 = la1.max(s.lat);
        lo0 = lo0.min(s.lon);
        lo1 = lo1.max(s.lon);
    }
    let reach_deg = cfg.reach_km / KM_PER_DEG;
    let lat_lo = (la0 - reach_deg).max(-89.0);
    let lat_hi = (la1 + reach_deg).min(89.0);
    let in_box = |lat: f64, lon: f64| {
        lat >= inner.lat_min && lat <= inner.lat_max && lon >= inner.lon_min && lon <= inner.lon_max
    };
    let nearest = |lat: f64, lon: f64| {
        stations
            .iter()
            .map(|s| distance_km(lat, lon, s.lat, s.lon))
            .fold(f64::INFINITY, f64::min)
    };
    let mut steps = vec![cfg.min_step_deg];
    while let Some(&last) = steps.last() {
        if cfg.step_at(cfg.reach_km) <= last * 1.0001 {
            break;
        }
        steps.push(last * 1.5);
    }
    let mut columns = Vec::new();
    let mut area = 0.0;
    for &step in &steps {
        let mut lat = (lat_lo / step).floor() * step;
        while lat <= lat_hi + 1e-9 {
            let cos = lat.to_radians().cos().max(0.05);
            let lon_step = step / cos;
            // Wide enough for any station: the cosine at the highest
            // latitude involved.
            let top = lat.abs().max(la0.abs()).max(la1.abs()).min(85.0);
            let widen = reach_deg / top.to_radians().cos();
            let (a, b) = (lo0 - widen, lo1 + widen);
            let mut lon = (a / lon_step).floor() * lon_step;
            while lon <= b + 1e-9 {
                if !in_box(lat, lon) {
                    let d = nearest(lat, lon);
                    if d <= cfg.reach_km && (cfg.step_at(d) - step).abs() <= 1e-9 * step.max(1.0) {
                        columns.push((lat, lon));
                        area += step * KM_PER_DEG * lon_step * KM_PER_DEG * cos;
                        if columns.len() > MAX_OUTER_COLUMNS {
                            return Err(PipelineError::InvalidInput(format!(
                                "out-of-network grid over {MAX_OUTER_COLUMNS} columns"
                            )));
                        }
                    }
                }
                lon += lon_step;
            }
            lat += step;
        }
    }
    Ok((columns, area))
}

#[derive(Clone, Copy, Debug)]
struct Node {
    lat: f64,
    lon: f64,
    z: f64,
}

/// The node set and the station-to-node travel times (gdms-eq `assoc.Grid`).
#[derive(Clone, Debug)]
pub struct AssocGrid {
    cfg: AssocConfig,
    nodes: Vec<Node>,
    n_sta: usize,
    tt_p: Vec<f32>,
    tt_s: Vec<f32>,
    /// Per station: ascending node indices whose P travel time is ≤ `cfg.seed_reach`.
    reachable: Vec<Vec<u32>>,
    /// Per station: its site, the lowest station index of its site
    /// ([`AssocConfig::site_radius_km`]; itself when sites are off).
    site: Vec<usize>,
    /// The out-of-network grid, when added ([`Self::add_outer`]).
    outer: Option<Box<Outer>>,
}

/// The out-of-network grid's nodes and times ([`AssocGrid::add_outer`]).
#[derive(Clone, Debug)]
struct Outer {
    cfg: OuterConfig,
    nodes: Vec<Node>,
    tt_p: Vec<f32>,
    tt_s: Vec<f32>,
    /// Per station: ascending node indices whose P time is ≤ `cfg.seed_reach`.
    reachable: Vec<Vec<u32>>,
    /// The area the nodes stand for, km².
    area_km2: f64,
}

/// What one grid's search follows: the box's [`AssocConfig`] or the
/// out-of-network grid's [`OuterConfig`].
#[derive(Clone, Copy, Debug)]
struct Rules {
    seed_reach: f64,
    max_tt: f64,
    tol_p: f64,
    tol_s: f64,
    /// Tolerance growth per second of travel time (0 in the box).
    frac: f64,
    min_p: usize,
    min_picks: usize,
    min_sta: usize,
    min_prob: f64,
    outer: bool,
}

/// One grid as the search reads it.
struct View<'a> {
    nodes: &'a [Node],
    tt_p: &'a [f32],
    tt_s: &'a [f32],
    reachable: &'a [Vec<u32>],
    rules: Rules,
}

/// The most node × station entries a grid may hold.
pub const MAX_GRID_ENTRIES: usize = 200_000_000;

/// The 1-D travel-time table's reach, km (gdms-eq `NewTable(900, …)`).
/// A node farther than this from a station has no time to it (the table
/// would clamp to its last column): the station's picks cannot match it.
pub const TABLE_MAX_KM: f64 = 900.0;

/// How many 1-D tables [`layered_table`] keeps (each about 3.7 MB for
/// Taiwan's grid down to 250 km).
const TABLE_CACHE_LEN: usize = 6;

/// The out-of-network grid's regional table: to
/// [`crate::magnitude::REGIONAL_TT_MAX_KM`] by this, km …
const OUTER_TABLE_DD_KM: f64 = 2.0;
/// … and in depth by this, km.
const OUTER_TABLE_DZ_KM: f64 = 1.0;

/// The most out-of-network columns (latitude, longitude) a grid may hold.
pub const MAX_OUTER_COLUMNS: usize = 200_000;

/// The 1-D travel-time table of `model` the grid reads (to
/// [`TABLE_MAX_KM`] by 1 km, to `max_z` by 0.5 km), kept for the next grid
/// of the same model and depth range: the workbench builds a grid per
/// auto-pick and the monitor whenever its stations change, and the table is
/// the same each time (≈ 920 000 ray traces for Taiwan's). Keyed by the
/// bits of the layers and of `max_z`; the most recently used
/// [`TABLE_CACHE_LEN`] are kept.
fn layered_table(model: &LayeredModel, max_z: f64) -> Result<Arc<LayeredTable>> {
    layered_table_with(model, TABLE_MAX_KM, 1.0, max_z, 0.5)
}

/// [`layered_table`] to `max_dist` by `dd` km and to `max_z` by `dz` km
/// (the out-of-network grid's is coarser and reaches farther), kept the
/// same way.
fn layered_table_with(
    model: &LayeredModel,
    max_dist: f64,
    dd: f64,
    max_z: f64,
    dz: f64,
) -> Result<Arc<LayeredTable>> {
    type Key = Vec<u64>;
    static CACHE: Mutex<Vec<(Key, Arc<LayeredTable>)>> = Mutex::new(Vec::new());
    let key: Key = model
        .layers()
        .iter()
        .flat_map(|l| [l.top_km, l.vp, l.vs])
        .chain([max_z, max_dist, dd, dz])
        .map(f64::to_bits)
        .collect();
    {
        let mut cache = CACHE.lock();
        if let Some(pos) = cache.iter().position(|(k, _)| *k == key) {
            let hit = cache.remove(pos);
            let tab = Arc::clone(&hit.1);
            cache.push(hit);
            return Ok(tab);
        }
    }
    // Built without the lock: the build runs on rayon, whose waiting
    // threads may take up another grid's build meanwhile.
    let tab = Arc::new(model.table(max_dist, dd, max_z, dz)?);
    let mut cache = CACHE.lock();
    if !cache.iter().any(|(k, _)| *k == key) {
        if cache.len() >= TABLE_CACHE_LEN {
            cache.remove(0);
        }
        cache.push((key, Arc::clone(&tab)));
    }
    Ok(tab)
}

impl AssocGrid {
    /// Tabulates P and S times from every node to every station: `model`
    /// through a table to [`TABLE_MAX_KM`] and the last depth + 5 km (1 km ×
    /// 0.5 km spacing, gdms-eq `NewTable(900, 1, maxZ, 0.5)`), replaced by
    /// `tables` where a station has its own 3-D table covering the node.
    /// Beyond the table (and without a 3-D time) the time is infinite: the
    /// node neither seeds from nor matches that station.
    ///
    /// Errors on an unusable grid (inverted box, non-finite depths, too many
    /// nodes × stations) or station coordinates.
    pub fn new(
        model: &LayeredModel,
        stations: &[AssocStation],
        cfg: &AssocConfig,
        tables: Option<&TableSet>,
    ) -> Result<Self> {
        let cfg = cfg.effective();
        if !(cfg.lat_min.is_finite()
            && cfg.lat_max.is_finite()
            && cfg.lon_min.is_finite()
            && cfg.lon_max.is_finite()
            && cfg.lat_max >= cfg.lat_min
            && cfg.lon_max >= cfg.lon_min
            && cfg.step.is_finite())
        {
            return Err(PipelineError::InvalidInput(format!(
                "association grid box {}–{} N, {}–{} E by {}°",
                cfg.lat_min, cfg.lat_max, cfg.lon_min, cfg.lon_max, cfg.step
            )));
        }
        if cfg.depths.iter().any(|z| !z.is_finite()) {
            return Err(PipelineError::InvalidInput(format!(
                "association depths {:?}",
                cfg.depths
            )));
        }
        if let Some(s) = stations
            .iter()
            .find(|s| !(s.lat.is_finite() && s.lon.is_finite() && s.elev_km.is_finite()))
        {
            return Err(PipelineError::InvalidInput(format!(
                "station {} has no position",
                s.code
            )));
        }
        let n_lat = ((cfg.lat_max - cfg.lat_min) / cfg.step).floor() + 2.0;
        let n_lon = ((cfg.lon_max - cfg.lon_min) / cfg.step).floor() + 2.0;
        let est = n_lat * n_lon * cfg.depths.len() as f64 * stations.len().max(1) as f64;
        if est > MAX_GRID_ENTRIES as f64 {
            return Err(PipelineError::InvalidInput(format!(
                "association grid too large: ~{est:.0} node × station entries"
            )));
        }
        let mut columns = Vec::new();
        let mut nodes = Vec::new();
        let mut lat = cfg.lat_min;
        while lat <= cfg.lat_max + 1e-9 {
            let mut lon = cfg.lon_min;
            while lon <= cfg.lon_max + 1e-9 {
                columns.push((lat, lon));
                for &z in &cfg.depths {
                    nodes.push(Node { lat, lon, z });
                }
                lon += cfg.step;
            }
            lat += cfg.step;
        }
        let max_z = cfg.depths.last().copied().unwrap_or(0.0) + 5.0;
        let tab = layered_table(model, max_z.max(1.0))?;
        let n_sta = stations.len();
        let n_z = cfg.depths.len();
        let mut tt_p = vec![0f32; nodes.len() * n_sta];
        let mut tt_s = vec![0f32; nodes.len() * n_sta];
        let sta_tables: Vec<_> = stations
            .iter()
            .map(|s| tables.and_then(|t| t.lookup(&s.code)))
            .collect();
        if n_sta > 0 && n_z > 0 {
            let col_stride = n_z * n_sta;
            tt_p.par_chunks_mut(col_stride)
                .zip(tt_s.par_chunks_mut(col_stride))
                .zip(columns.par_iter())
                .for_each(|((cp, cs), &(lat, lon))| {
                    for (si, s) in stations.iter().enumerate() {
                        let d = dist_km(lat, lon, s.lat, s.lon);
                        let proj = sta_tables[si].map(|st| (st, st.project(lat, lon)));
                        for (zi, &z0) in cfg.depths.iter().enumerate() {
                            let off = zi * n_sta + si;
                            let (p3, s3) = match proj {
                                Some((st, (x, y))) => st.at_depth_both(x, y, z0),
                                None => (None, None),
                            };
                            let z = z0 + s.elev_km;
                            let far = d > TABLE_MAX_KM;
                            let one_d = |phase| {
                                if far {
                                    f64::INFINITY
                                } else {
                                    tab.lookup(phase, d, z)
                                }
                            };
                            cp[off] = p3.unwrap_or_else(|| one_d(Phase::P)) as f32;
                            cs[off] = s3.unwrap_or_else(|| one_d(Phase::S)) as f32;
                        }
                    }
                });
        }
        let reach = cfg.seed_reach;
        let reachable: Vec<Vec<u32>> = (0..n_sta)
            .into_par_iter()
            .map(|si| {
                let mut v = Vec::new();
                for ni in 0..nodes.len() {
                    if f64::from(tt_p[ni * n_sta + si]) <= reach {
                        v.push(ni as u32);
                    }
                }
                v
            })
            .collect();
        let positions: Vec<(f64, f64, f64)> = stations
            .iter()
            .map(|s| (s.lat, s.lon, s.elev_km * 1000.0))
            .collect();
        let site = crate::stations::site_groups(&positions, cfg.site_radius_km, cfg.site_elev_m);
        Ok(Self {
            cfg,
            nodes,
            n_sta,
            tt_p,
            tt_s,
            reachable,
            site,
            outer: None,
        })
    }

    /// Adds the out-of-network grid ([`OuterConfig`]):
    /// columns outside the box out to [`OuterConfig::reach_km`] from the
    /// nearest of `stations` (the list this grid was built for), spaced
    /// [`OuterConfig::step_at`] that distance, at [`OuterConfig::depths`].
    /// Times: `model` through a table (2 km × 1 km) for a station within
    /// [`crate::magnitude::REGIONAL_TT_MAX_KM`], `global` beyond, none
    /// beyond [`OuterConfig::max_station_km`]; the station's 3-D table is
    /// not read (it covers the box). A disabled or unusable `cfg`, or no
    /// station, removes it.
    ///
    /// Errors, the grid unchanged, when `stations` is not the grid's list,
    /// or the grid would be too large ([`MAX_OUTER_COLUMNS`],
    /// [`MAX_GRID_ENTRIES`]).
    pub fn add_outer(
        &mut self,
        stations: &[AssocStation],
        model: &LayeredModel,
        global: &dyn TravelTimeModel,
        cfg: &OuterConfig,
    ) -> Result<()> {
        if stations.len() != self.n_sta {
            return Err(PipelineError::InvalidInput(format!(
                "out-of-network grid for {} stations, the grid has {}",
                stations.len(),
                self.n_sta
            )));
        }
        if !cfg.usable() || stations.is_empty() {
            self.outer = None;
            return Ok(());
        }
        let (columns, area_km2) = outer_columns(stations, &self.cfg, cfg)?;
        let n_sta = self.n_sta;
        let n_z = cfg.depths.len();
        if columns.len() as f64 * n_z as f64 * n_sta as f64 > MAX_GRID_ENTRIES as f64 {
            return Err(PipelineError::InvalidInput(format!(
                "out-of-network grid too large: {} columns × {n_z} depths × {n_sta} stations",
                columns.len()
            )));
        }
        let max_z = cfg.depths.iter().copied().fold(0.0f64, f64::max) + 5.0;
        let regional_km = crate::magnitude::REGIONAL_TT_MAX_KM;
        let tab = layered_table_with(
            model,
            regional_km,
            OUTER_TABLE_DD_KM,
            max_z.max(1.0),
            OUTER_TABLE_DZ_KM,
        )?;
        let receivers: Vec<Receiver> = stations
            .iter()
            .map(|s| Receiver {
                id: s.code.clone(),
                lat: s.lat,
                lon: s.lon,
                elev_km: s.elev_km,
            })
            .collect();
        let mut nodes = Vec::with_capacity(columns.len() * n_z);
        for &(lat, lon) in &columns {
            for &z in &cfg.depths {
                nodes.push(Node { lat, lon, z });
            }
        }
        let mut tt_p = vec![f32::INFINITY; nodes.len() * n_sta];
        let mut tt_s = vec![f32::INFINITY; nodes.len() * n_sta];
        let col_stride = n_z * n_sta;
        tt_p.par_chunks_mut(col_stride)
            .zip(tt_s.par_chunks_mut(col_stride))
            .zip(columns.par_iter())
            .for_each(|((cp, cs), &(lat, lon))| {
                for (si, s) in stations.iter().enumerate() {
                    let d = qn_core::geo::distance_km(lat, lon, s.lat, s.lon);
                    if d.is_nan() || d > cfg.max_station_km {
                        continue;
                    }
                    for (zi, &z0) in cfg.depths.iter().enumerate() {
                        let off = zi * n_sta + si;
                        let (p, sv) = if d <= regional_km {
                            let z = z0 + s.elev_km;
                            (tab.lookup(Phase::P, d, z), tab.lookup(Phase::S, d, z))
                        } else {
                            let src = Source {
                                lat,
                                lon,
                                depth_km: z0,
                            };
                            let at = |phase| {
                                global
                                    .travel_time(phase, &src, &receivers[si])
                                    .map_or(f64::INFINITY, |t| t.time)
                            };
                            (at(Phase::P), at(Phase::S))
                        };
                        cp[off] = p as f32;
                        cs[off] = sv as f32;
                    }
                }
            });
        let reach = cfg.seed_reach;
        let reachable: Vec<Vec<u32>> = (0..n_sta)
            .into_par_iter()
            .map(|si| {
                (0..nodes.len())
                    .filter(|&ni| f64::from(tt_p[ni * n_sta + si]) <= reach)
                    .map(|ni| ni as u32)
                    .collect()
            })
            .collect();
        self.outer = Some(Box::new(Outer {
            cfg: cfg.clone(),
            nodes,
            tt_p,
            tt_s,
            reachable,
            area_km2,
        }));
        Ok(())
    }

    /// The number of out-of-network nodes (0 without that grid).
    pub fn outer_nodes(&self) -> usize {
        self.outer.as_ref().map_or(0, |o| o.nodes.len())
    }

    /// The out-of-network grid's settings and the area its nodes stand
    /// for, km² (the Occam factor's prior there), when it was added.
    pub fn outer(&self) -> Option<(&OuterConfig, f64)> {
        self.outer.as_ref().map(|o| (&o.cfg, o.area_km2))
    }

    /// The tabulated (P, S) travel times from out-of-network node `node`
    /// to station `sta`.
    pub fn outer_travel_times(&self, node: usize, sta: usize) -> Option<(f32, f32)> {
        let o = self.outer.as_ref()?;
        if node >= o.nodes.len() || sta >= self.n_sta {
            return None;
        }
        let i = node * self.n_sta + sta;
        Some((o.tt_p[i], o.tt_s[i]))
    }

    /// The out-of-network grid's best candidate seeded by pick `seed`
    /// among the picks not `assigned` (sorted by time, as [`Self::run`]
    /// takes them); `None` without that grid or a candidate. The judge asks
    /// it when the box accepts a candidate, to weigh a source beyond the
    /// box against it.
    pub fn outer_candidate(
        &self,
        picks: &[AssocPick],
        assigned: &[bool],
        seed: usize,
    ) -> Option<Candidate> {
        let o = self.outer.as_ref()?;
        if seed >= picks.len() || assigned.len() != picks.len() || picks[seed].phase != Phase::P {
            return None;
        }
        let view = self.outer_view(o);
        let mut sc = Scratch::new(self.n_sta);
        self.try_seed(&view, picks, assigned, seed, &mut sc)
    }

    /// The box's grid as the search reads it.
    fn inner_view(&self) -> View<'_> {
        let c = &self.cfg;
        View {
            nodes: &self.nodes,
            tt_p: &self.tt_p,
            tt_s: &self.tt_s,
            reachable: &self.reachable,
            rules: Rules {
                seed_reach: c.seed_reach,
                max_tt: c.max_tt,
                tol_p: c.tol_p,
                tol_s: c.tol_s,
                frac: 0.0,
                min_p: c.min_p,
                min_picks: c.min_picks,
                min_sta: c.min_sta,
                min_prob: c.min_prob,
                outer: false,
            },
        }
    }

    /// The out-of-network grid as the search reads it.
    fn outer_view<'a>(&'a self, o: &'a Outer) -> View<'a> {
        let c = &o.cfg;
        View {
            nodes: &o.nodes,
            tt_p: &o.tt_p,
            tt_s: &o.tt_s,
            reachable: &o.reachable,
            rules: Rules {
                seed_reach: c.seed_reach,
                max_tt: c.max_tt,
                tol_p: c.tol_p,
                tol_s: c.tol_s,
                frac: c.frac,
                min_p: c.min_p,
                min_picks: c.min_picks,
                min_sta: c.min_sta,
                min_prob: self.cfg.min_prob,
                outer: true,
            },
        }
    }

    /// Each station's site: the lowest station index of its site (itself
    /// when [`AssocConfig::site_radius_km`] is 0 or it has no neighbour).
    pub fn sites(&self) -> &[usize] {
        &self.site
    }

    /// The number of grid nodes.
    pub fn nodes(&self) -> usize {
        self.nodes.len()
    }

    /// The number of stations.
    pub fn stations(&self) -> usize {
        self.n_sta
    }

    /// The effective configuration.
    pub fn config(&self) -> &AssocConfig {
        &self.cfg
    }

    /// The tabulated (P, S) travel times from node `node` to station `sta`.
    pub fn travel_times(&self, node: usize, sta: usize) -> Option<(f32, f32)> {
        if node >= self.nodes.len() || sta >= self.n_sta {
            return None;
        }
        let i = node * self.n_sta + sta;
        Some((self.tt_p[i], self.tt_s[i]))
    }

    fn check_picks(&self, picks: &[AssocPick]) -> Result<()> {
        for (i, p) in picks.iter().enumerate() {
            if p.sta >= self.n_sta {
                return Err(PipelineError::InvalidInput(format!(
                    "pick {i}: station index {} of {}",
                    p.sta, self.n_sta
                )));
            }
            if !(p.t.is_finite() && p.prob.is_finite()) {
                return Err(PipelineError::InvalidInput(format!(
                    "pick {i}: time {} probability {}",
                    p.t, p.prob
                )));
            }
            if i > 0 && p.t < picks[i - 1].t {
                return Err(PipelineError::InvalidInput(format!(
                    "picks not sorted by time at {i}"
                )));
            }
        }
        Ok(())
    }

    /// Associates `picks` (sorted by time), offering each candidate to
    /// `consume` best first (gdms-eq `Grid.Run`); then, with the
    /// out-of-network grid ([`Self::add_outer`]), the same over the picks
    /// left, its candidates marked [`Candidate::outer`].
    ///
    /// `consume` returns `None` to reject a candidate (nothing changes; its
    /// seed is not tried again), or the picks it used and those it judges to
    /// belong to the event without using them; all of them and the seed leave
    /// the pool. Indices out of range are ignored. Returns the candidates
    /// accepted, in the order offered.
    ///
    /// Errors (before anything is offered) when a pick names an unknown
    /// station, has a non-finite time or probability, or the picks are not
    /// sorted by time.
    pub fn run<F>(&self, picks: &[AssocPick], mut consume: F) -> Result<Vec<Candidate>>
    where
        F: FnMut(&Candidate) -> Option<(Vec<usize>, Vec<usize>)>,
    {
        self.check_picks(picks)?;
        let mut assigned = vec![false; picks.len()];
        let mut accepted = Vec::new();
        self.pass(
            &self.inner_view(),
            picks,
            &mut assigned,
            &mut consume,
            &mut accepted,
        );
        if let Some(o) = &self.outer {
            self.pass(
                &self.outer_view(o),
                picks,
                &mut assigned,
                &mut consume,
                &mut accepted,
            );
        }
        Ok(accepted)
    }

    /// One grid's best-first search over the picks not `assigned`.
    fn pass<F>(
        &self,
        view: &View<'_>,
        picks: &[AssocPick],
        assigned: &mut [bool],
        consume: &mut F,
        accepted: &mut Vec<Candidate>,
    ) where
        F: FnMut(&Candidate) -> Option<(Vec<usize>, Vec<usize>)>,
    {
        let rules = &view.rules;
        let seeds: Vec<usize> = picks
            .iter()
            .enumerate()
            .filter(|&(i, p)| p.phase == Phase::P && p.prob >= rules.min_prob && !assigned[i])
            .map(|(i, _)| i)
            .collect();
        let found: Vec<Option<Candidate>> = {
            let assigned: &[bool] = assigned;
            seeds
                .par_iter()
                .map_init(
                    || Scratch::new(self.n_sta),
                    |sc, &si| self.try_seed(view, picks, assigned, si, sc),
                )
                .collect()
        };
        let mut heap: BinaryHeap<Ranked> = found.into_iter().flatten().map(Ranked).collect();
        let mut sc = Scratch::new(self.n_sta);
        while let Some(Ranked(ev)) = heap.pop() {
            if assigned[ev.seed] {
                continue;
            }
            if ev.picks.iter().any(|&k| assigned[k]) {
                if let Some(ev2) = self.try_seed(view, picks, assigned, ev.seed, &mut sc) {
                    heap.push(Ranked(ev2));
                }
                continue;
            }
            let Some((used, absorbed)) = consume(&ev) else {
                continue;
            };
            for k in used.into_iter().chain(absorbed) {
                if let Some(a) = assigned.get_mut(k) {
                    *a = true;
                }
            }
            assigned[ev.seed] = true;
            accepted.push(ev);
        }
    }

    /// The free picks that could share an origin with the seed, searched.
    /// Stations are counted by site.
    fn try_seed(
        &self,
        view: &View<'_>,
        picks: &[AssocPick],
        assigned: &[bool],
        si: usize,
        sc: &mut Scratch,
    ) -> Option<Candidate> {
        let rules = &view.rules;
        let seed = picks[si];
        let lo = picks.partition_point(|p| p.t < seed.t - rules.seed_reach);
        sc.cand.clear();
        sc.mark += 1;
        let mut p_stations = 0;
        let mut all_stations = 0;
        for (k, p) in picks.iter().enumerate().skip(lo) {
            if p.t > seed.t + rules.max_tt {
                break;
            }
            if assigned[k] || p.prob < rules.min_prob {
                continue;
            }
            sc.cand.push(k);
            let site = self.site[p.sta];
            if sc.seen_any[site] != sc.mark {
                sc.seen_any[site] = sc.mark;
                all_stations += 1;
            }
            if p.phase == Phase::P && sc.seen_p[site] != sc.mark {
                sc.seen_p[site] = sc.mark;
                p_stations += 1;
            }
        }
        if sc.cand.len() < rules.min_picks
            || p_stations < rules.min_p
            || all_stations < rules.min_sta
        {
            return None;
        }
        if rules.outer {
            self.search::<true>(view, picks, si, sc)
        } else {
            self.search::<false>(view, picks, si, sc)
        }
    }

    /// Scans the grid for the seed and returns the best-supported candidate.
    /// Votes and station counts are per site (the best vote of a site's
    /// stations per phase); the candidate keeps the closest pick of every
    /// station and phase. With `GROW` the tolerances grow with the travel
    /// time ([`Rules::frac`]); without, they are the box's constants, and
    /// the arithmetic is gdms-eq's.
    fn search<const GROW: bool>(
        &self,
        view: &View<'_>,
        picks: &[AssocPick],
        si: usize,
        sc: &mut Scratch,
    ) -> Option<Candidate> {
        let rules = &view.rules;
        let seed = picks[si];
        let n = self.n_sta;
        let (mut b_score, mut b_node, mut b_t0) = (-1.0f64, 0usize, 0.0f64);
        let (mut b_np, mut b_ns, mut b_nsta) = (0usize, 0usize, 0usize);
        // Flatten candidate picks once per seed into separate P and S arrays
        // and precompute the maximum possible S score for exact upper-bound
        // pruning (preserving strict `score > b_score` and tie-breaking).
        sc.cand_p.clear();
        sc.cand_s.clear();
        sc.s_mark += 1;
        let sm = sc.s_mark;
        sc.touch.clear();
        for &ci in &sc.cand {
            let p = picks[ci];
            let site = self.site[p.sta];
            let fp = FlatPick {
                sta: p.sta,
                site,
                t: p.t,
                prob: p.prob,
            };
            match p.phase {
                Phase::P => sc.cand_p.push(fp),
                Phase::S => {
                    sc.cand_s.push(fp);
                    if sc.stamp[site] != sm {
                        sc.stamp[site] = sm;
                        sc.bs[site] = p.prob;
                        sc.touch.push(site);
                    } else {
                        sc.bs[site] = go_max(sc.bs[site], p.prob);
                    }
                }
            }
        }
        let max_s_score: f64 = sc.touch.iter().map(|&s| sc.bs[s]).sum();
        let tol_p = rules.tol_p;
        let tol_s = rules.tol_s;
        let frac = rules.frac;
        let half_inv_tol_p = 0.5 / tol_p;
        let half_inv_tol_s = 0.5 / tol_s;
        // The tolerance at travel time `tt` and half its inverse.
        let tol_at = |tol: f64, half_inv: f64, tt: f64| {
            if GROW {
                let t = tol + frac * tt;
                (t, 0.5 / t)
            } else {
                (tol, half_inv)
            }
        };
        let max_tt = rules.max_tt;
        for &ni_u32 in &view.reachable[seed.sta] {
            let ni = ni_u32 as usize;
            let base = ni * n;
            let tp = f64::from(view.tt_p[base + seed.sta]);
            let t0 = seed.t - tp;
            sc.s_mark += 1;
            let mark = sc.s_mark;
            sc.touch.clear();
            let row_p = &view.tt_p[base..base + n];
            for fp in &sc.cand_p {
                let tt = f64::from(row_p[fp.sta]);
                if tt > max_tt {
                    continue;
                }
                let (tol, half_inv) = tol_at(tol_p, half_inv_tol_p, tt);
                let r = (fp.t - t0 - tt).abs();
                if r > tol {
                    continue;
                }
                if sc.stamp[fp.site] != mark {
                    sc.stamp[fp.site] = mark;
                    sc.bp[fp.site] = 0.0;
                    sc.bs[fp.site] = 0.0;
                    sc.touch.push(fp.site);
                }
                let v = fp.prob * (1.0 - r * half_inv);
                sc.bp[fp.site] = go_max(sc.bp[fp.site], v);
            }
            if b_score >= 0.0 {
                let p_score: f64 = sc.touch.iter().map(|&s| sc.bp[s]).sum();
                if p_score + max_s_score <= b_score {
                    continue;
                }
            }
            let row_s = &view.tt_s[base..base + n];
            for fp in &sc.cand_s {
                let tt = f64::from(row_s[fp.sta]);
                if tt > max_tt {
                    continue;
                }
                let (tol, half_inv) = tol_at(tol_s, half_inv_tol_s, tt);
                let r = (fp.t - t0 - tt).abs();
                if r > tol {
                    continue;
                }
                if sc.stamp[fp.site] != mark {
                    sc.stamp[fp.site] = mark;
                    sc.bp[fp.site] = 0.0;
                    sc.bs[fp.site] = 0.0;
                    sc.touch.push(fp.site);
                }
                let v = fp.prob * (1.0 - r * half_inv);
                sc.bs[fp.site] = go_max(sc.bs[fp.site], v);
            }
            let (mut score, mut np, mut ns) = (0.0, 0, 0);
            for &s in &sc.touch {
                score += sc.bp[s] + sc.bs[s];
                if sc.bp[s] > 0.0 {
                    np += 1;
                }
                if sc.bs[s] > 0.0 {
                    ns += 1;
                }
            }
            if score > b_score {
                (b_score, b_node, b_t0) = (score, ni, t0);
                (b_np, b_ns, b_nsta) = (np, ns, sc.touch.len());
            }
        }
        if b_score < 0.0
            || b_np < rules.min_p
            || b_np + b_ns < rules.min_picks
            || b_nsta < rules.min_sta
        {
            return None;
        }
        let nd = view.nodes[b_node];
        let base = b_node * n;
        // The picks the node explains: the closest in time per station and phase.
        let mut chosen: HashMap<(usize, Phase), (usize, f64)> = HashMap::new();
        for &ci in &sc.cand {
            let p = picks[ci];
            let (tt, tol) = match p.phase {
                Phase::P => (f64::from(view.tt_p[base + p.sta]), tol_p),
                Phase::S => (f64::from(view.tt_s[base + p.sta]), tol_s),
            };
            if tt > max_tt {
                continue;
            }
            let tol = if GROW { tol + frac * tt } else { tol };
            let r = (p.t - b_t0 - tt).abs();
            if r > tol {
                continue;
            }
            let e = chosen.entry((p.sta, p.phase)).or_insert((ci, r));
            if r < e.1 {
                *e = (ci, r);
            }
        }
        let mut idx: Vec<usize> = chosen.into_values().map(|(k, _)| k).collect();
        idx.sort_unstable();
        Some(Candidate {
            lat: nd.lat,
            lon: nd.lon,
            depth: nd.z,
            t0: b_t0,
            seed: si,
            picks: idx,
            score: b_score,
            outer: rules.outer,
        })
    }
}

/// Go's `math.Max` for the finite values used here.
fn go_max(a: f64, b: f64) -> f64 {
    if a > b { a } else { b }
}

#[derive(Clone, Copy)]
struct FlatPick {
    /// The station (its travel times).
    sta: usize,
    /// Its site (where it votes).
    site: usize,
    t: f64,
    prob: f64,
}

/// One thread's working memory.
struct Scratch {
    cand: Vec<usize>,
    cand_p: Vec<FlatPick>,
    cand_s: Vec<FlatPick>,
    seen_p: Vec<u64>,
    seen_any: Vec<u64>,
    mark: u64,
    bp: Vec<f64>,
    bs: Vec<f64>,
    stamp: Vec<u64>,
    s_mark: u64,
    touch: Vec<usize>,
}

impl Scratch {
    fn new(n: usize) -> Self {
        Self {
            cand: Vec::new(),
            cand_p: Vec::new(),
            cand_s: Vec::new(),
            seen_p: vec![0; n],
            seen_any: vec![0; n],
            mark: 0,
            bp: vec![0.0; n],
            bs: vec![0.0; n],
            stamp: vec![0; n],
            s_mark: 0,
            touch: Vec::new(),
        }
    }
}

/// Candidates by score, highest first; ties go to the earlier seed.
struct Ranked(Candidate);

impl PartialEq for Ranked {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Ranked {}
impl PartialOrd for Ranked {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Ranked {
    fn cmp(&self, o: &Self) -> Ordering {
        self.0
            .score
            .total_cmp(&o.0.score)
            .then(o.0.seed.cmp(&self.0.seed))
    }
}

/// The associator's probability of a pick: its own when it has one (ML
/// picks), else the middle of the band PhaseNet's weight code would have
/// given it (weight 0 → 0.95, 1 → 0.825, 2 → 0.625, 3 → 0.4, 4 → 0), so
/// manual picks vote by their quality.
pub fn pick_probability(p: &Pick) -> f64 {
    match p.probability {
        Some(v) if v.is_finite() => f64::from(v).clamp(0.0, 1.0),
        _ => match p.weight {
            0 => 0.95,
            1 => 0.825,
            2 => 0.625,
            3 => 0.4,
            _ => 0.0,
        },
    }
}

/// An associated event: the grid node and the picks it explains.
#[derive(Clone, Debug, PartialEq)]
pub struct Association {
    /// The grid node's latitude, degrees.
    pub lat: f64,
    /// Longitude, degrees.
    pub lon: f64,
    /// Depth, km.
    pub depth_km: f64,
    /// Origin time at the node.
    pub origin_time: Epoch,
    /// The support score.
    pub score: f64,
    /// The picks, by time.
    pub picks: Vec<Pick>,
    /// Their indices into the slice given to [`associate`].
    pub pick_indices: Vec<usize>,
}

/// The stations of `picks` that `stations` knows, as the associator's list
/// (sorted by id), and each pick's station index (`None` when unknown).
pub fn assoc_stations(
    picks: &[Pick],
    stations: &StationIndex,
) -> (Vec<AssocStation>, Vec<Option<usize>>) {
    let mut ids: Vec<_> = picks
        .iter()
        .map(|p| p.nslc.station_id())
        .filter(|id| stations.get(id).is_some())
        .collect();
    ids.sort();
    ids.dedup();
    let list: Vec<AssocStation> = ids
        .iter()
        .filter_map(|id| {
            let s = stations.get(id)?;
            Some(AssocStation {
                code: receiver_id(id),
                lat: s.lat,
                lon: s.lon,
                elev_km: s.elev_km(),
            })
        })
        .collect();
    let pos: HashMap<_, usize> = ids.into_iter().enumerate().map(|(i, id)| (id, i)).collect();
    let map = picks
        .iter()
        .map(|p| pos.get(&p.nslc.station_id()).copied())
        .collect();
    (list, map)
}

/// The picks as the associator's input: those on known stations with a
/// finite time, sorted by time (ties keep their order), with times relative
/// to `reference`. Returns them and each one's index into `picks`.
pub fn assoc_picks(
    picks: &[Pick],
    station_of: &[Option<usize>],
    reference: Epoch,
) -> (Vec<AssocPick>, Vec<usize>) {
    let mut order: Vec<usize> = (0..picks.len())
        .filter(|&i| station_of.get(i).copied().flatten().is_some() && picks[i].time.is_finite())
        .collect();
    order.sort_by(|&a, &b| picks[a].time.total_cmp(&picks[b].time));
    let ap = order
        .iter()
        .map(|&i| AssocPick {
            sta: station_of[i].unwrap_or(0),
            phase: picks[i].phase,
            t: picks[i].time - reference,
            prob: pick_probability(&picks[i]),
        })
        .collect();
    (ap, order)
}

/// Associates `picks` into events, accepting every candidate the grid
/// offers (best first); picks on stations `stations` does not know are
/// ignored. `model` (1-D) and optionally `tables` (3-D per station) give
/// the grid's travel times. The events come back by origin time.
///
/// This is association alone: noise can still form a candidate, which
/// locating and checking its quality rejects (see
/// [`crate::workflow::associate_and_locate`]).
pub fn associate(
    picks: &[Pick],
    stations: &StationIndex,
    model: &LayeredModel,
    tables: Option<&TableSet>,
    cfg: &AssocConfig,
) -> Result<Vec<Association>> {
    let (list, sta_of) = assoc_stations(picks, stations);
    let reference = picks
        .iter()
        .map(|p| p.time)
        .filter(|t| t.is_finite())
        .fold(f64::INFINITY, f64::min);
    if list.is_empty() || !reference.is_finite() {
        return Ok(Vec::new());
    }
    let reference = reference.floor();
    let (ap, order) = assoc_picks(picks, &sta_of, reference);
    let grid = AssocGrid::new(model, &list, cfg, tables)?;
    let cands = grid.run(&ap, |c| Some((c.picks.clone(), Vec::new())))?;
    let mut out: Vec<Association> = cands
        .into_iter()
        .map(|c| {
            let pick_indices: Vec<usize> = c.picks.iter().map(|&k| order[k]).collect();
            let mut ps: Vec<(usize, Pick)> = pick_indices
                .iter()
                .map(|&i| (i, picks[i].clone()))
                .collect();
            ps.sort_by(|a, b| a.1.time.total_cmp(&b.1.time));
            Association {
                lat: c.lat,
                lon: c.lon,
                depth_km: c.depth,
                origin_time: reference + c.t0,
                score: c.score,
                pick_indices: ps.iter().map(|(i, _)| *i).collect(),
                picks: ps.into_iter().map(|(_, p)| p).collect(),
            }
        })
        .collect();
    out.sort_by(|a, b| a.origin_time.total_cmp(&b.origin_time));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{Nslc, Station};
    use qn_velocity::Layer;

    fn model() -> LayeredModel {
        LayeredModel::new(
            "test",
            vec![
                Layer::new(0.0, 5.5, 3.2),
                Layer::new(15.0, 6.5, 3.75),
                Layer::new(35.0, 8.0, 4.6),
            ],
        )
        .unwrap()
    }

    fn net() -> Vec<AssocStation> {
        let mut v = Vec::new();
        for (i, (la, lo)) in [
            (23.5, 121.0),
            (23.9, 121.2),
            (24.2, 121.6),
            (23.2, 121.3),
            (23.7, 121.5),
            (24.0, 120.8),
        ]
        .iter()
        .enumerate()
        {
            v.push(AssocStation {
                code: format!("S{i}"),
                lat: *la,
                lon: *lo,
                elev_km: 0.0,
            });
        }
        v
    }

    fn small_cfg() -> AssocConfig {
        AssocConfig {
            lat_min: 23.0,
            lat_max: 24.5,
            lon_min: 120.5,
            lon_max: 122.0,
            step: 0.1,
            depths: vec![5.0, 10.0, 20.0],
            ..AssocConfig::default()
        }
    }

    fn event_picks(
        m: &LayeredModel,
        sts: &[AssocStation],
        lat: f64,
        lon: f64,
        z: f64,
        t0: f64,
    ) -> Vec<AssocPick> {
        let mut v = Vec::new();
        for (i, s) in sts.iter().enumerate() {
            let d = dist_km(lat, lon, s.lat, s.lon);
            for ph in [Phase::P, Phase::S] {
                let t = m.travel(ph, d, z, s.elev_km).time;
                v.push(AssocPick {
                    sta: i,
                    phase: ph,
                    t: t0 + t,
                    prob: 0.9,
                });
            }
        }
        v
    }

    #[test]
    fn config_defaults_and_effective() {
        let d = AssocConfig::default();
        assert_eq!(d.effective(), d);
        let z = AssocConfig {
            lat_min: 0.0,
            step: -1.0,
            depths: vec![],
            min_p: 0,
            min_prob: f64::NAN,
            ..d.clone()
        }
        .effective();
        assert_eq!(z, d);
        let south = AssocConfig {
            lat_min: -30.0,
            lat_max: -20.0,
            ..d.clone()
        };
        assert_eq!(south.effective().lat_min, -30.0);
        let a = d.around_stations(&net(), 0.5);
        assert_eq!((a.lat_min, a.lat_max), (22.7, 24.7));
        assert!((a.lon_min - 120.3).abs() < 1e-12 && (a.lon_max - 122.1).abs() < 1e-12);
        assert_eq!(d.around_stations(&[], 1.0), d);
    }

    #[test]
    fn grid_sizes_and_errors() {
        let m = model();
        let sts = net();
        let g = AssocGrid::new(&m, &sts, &small_cfg(), None).unwrap();
        assert_eq!(g.nodes(), 16 * 16 * 3);
        assert_eq!(g.stations(), 6);
        assert_eq!(g.config(), &small_cfg().effective());
        assert!(g.travel_times(0, 0).is_some());
        assert!(g.travel_times(g.nodes(), 0).is_none());
        assert!(g.travel_times(0, 6).is_none());
        let bad = AssocConfig {
            lat_min: 25.0,
            lat_max: 24.0,
            ..small_cfg()
        };
        assert!(AssocGrid::new(&m, &sts, &bad, None).is_err());
        let bad = AssocConfig {
            depths: vec![f64::NAN],
            ..small_cfg()
        };
        assert!(AssocGrid::new(&m, &sts, &bad, None).is_err());
        let huge = AssocConfig {
            lat_min: -80.0,
            lat_max: 80.0,
            lon_min: -180.0,
            lon_max: 180.0,
            step: 0.01,
            ..small_cfg()
        };
        assert!(AssocGrid::new(&m, &sts, &huge, None).is_err());
        let mut nan = sts.clone();
        nan[0].lat = f64::NAN;
        assert!(AssocGrid::new(&m, &nan, &small_cfg(), None).is_err());
        // no stations: a grid that associates nothing
        let g = AssocGrid::new(&m, &[], &small_cfg(), None).unwrap();
        assert!(g.run(&[], |_| None).unwrap().is_empty());
    }

    /// A station farther than the table's 900 km from a node has no time
    /// to it (the table would clamp to its 900 km column, so its picks
    /// would match a node any distance away): the node neither seeds from
    /// nor matches that station. Nearer nodes keep the table's times.
    /// FNV-1a over the bits of every node's P and S times to every station.
    fn tt_hash(g: &AssocGrid) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for v in g.tt_p.iter().chain(&g.tt_s) {
            for byte in v.to_bits().to_le_bytes() {
                h ^= u64::from(byte);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        h
    }

    /// The grid's travel times to the bit, built again and again (the 1-D
    /// table reused) and for another model and another depth range (tables
    /// of their own): the hashes of the grids of 2026-12-15, which built the
    /// table for every grid.
    #[test]
    fn grid_travel_times_are_pinned_to_the_bit() {
        let mut sts = net();
        sts.push(AssocStation {
            code: "FAR".into(),
            lat: 32.0,
            lon: 121.0,
            elev_km: 0.3,
        });
        let other = LayeredModel::new(
            "other",
            vec![Layer::new(0.0, 5.0, 2.9), Layer::new(20.0, 7.0, 4.0)],
        )
        .unwrap();
        let deeper = AssocConfig {
            depths: vec![5.0, 30.0, 60.0],
            ..small_cfg()
        };
        let hash = |m: &LayeredModel, cfg: &AssocConfig| {
            tt_hash(&AssocGrid::new(m, &sts, cfg, None).unwrap())
        };
        // The cached table is a fresh build's, node by node.
        let cached = layered_table(&model(), 25.0).unwrap();
        let fresh = model().table(TABLE_MAX_KM, 1.0, 25.0, 0.5).unwrap();
        assert_eq!(cached.spacing(), fresh.spacing());
        for phase in [Phase::P, Phase::S] {
            for iz in 0..=51 {
                for id in 0..=901 {
                    let (a, b) = (cached.node(phase, id, iz), fresh.node(phase, id, iz));
                    assert_eq!(a.map(f32::to_bits), b.map(f32::to_bits));
                }
            }
        }
        let first = hash(&model(), &small_cfg());
        for _ in 0..3 {
            assert_eq!(hash(&model(), &small_cfg()), first);
        }
        let got = [first, hash(&other, &small_cfg()), hash(&model(), &deeper)];
        assert_eq!(
            got,
            [
                0x63a6_df15_746e_bddb,
                0xa9fd_57cb_45aa_d551,
                0x9179_5f5b_8c89_0a65
            ],
            "{got:#018x?}"
        );
    }

    #[test]
    fn nodes_beyond_the_table_have_no_time_to_a_station() {
        let m = model();
        let mut sts = net();
        // 830–1000 km north of the grid.
        sts.push(AssocStation {
            code: "FAR".into(),
            lat: 32.0,
            lon: 121.0,
            elev_km: 0.0,
        });
        let g = AssocGrid::new(&m, &sts, &small_cfg(), None).unwrap();
        let (mut beyond, mut within) = (0, 0);
        for (ni, n) in g.nodes.iter().enumerate() {
            let d = dist_km(n.lat, n.lon, 32.0, 121.0);
            let (tp, ts) = g.travel_times(ni, 6).unwrap();
            if d > TABLE_MAX_KM {
                beyond += 1;
                assert!(tp.is_infinite() && ts.is_infinite(), "{n:?} {d}");
            } else {
                within += 1;
                let want = m.travel(Phase::P, d, n.z, 0.0).time;
                assert!((f64::from(tp) - want).abs() < 0.5, "{n:?} {d} {tp} {want}");
                assert!(ts > tp);
            }
        }
        assert!(beyond > 0 && within > 0);
        assert!(g.reachable[6].is_empty());
        // An event in the grid's south: its picks at the six near stations
        // and a P at FAR at the time its table would clamp to make one
        // candidate, without FAR's pick.
        let mut picks = event_picks(&m, &sts[..6], 23.2, 121.2, 10.0, 100.0);
        let clamped = 100.0 + m.travel(Phase::P, TABLE_MAX_KM, 10.0, 0.0).time;
        picks.push(AssocPick {
            sta: 6,
            phase: Phase::P,
            t: clamped,
            prob: 0.9,
        });
        picks.sort_by(|a, b| a.t.total_cmp(&b.t));
        let got = g.run(&picks, |c| Some((c.picks.clone(), vec![]))).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].picks.len(), 12);
        assert!(got[0].picks.iter().all(|&i| picks[i].sta != 6));
    }

    /// With sites on, a station 0.2 km from another is the same site: a
    /// node counts the pair once toward `min_sta`, `min_p` and the phase
    /// count, and takes the pair's best vote once per phase; the candidate
    /// still keeps both stations' picks. Off (gdms-eq's default) they
    /// count twice.
    #[test]
    fn co_located_stations_vote_and_count_once() {
        let m = model();
        let mut sts: Vec<AssocStation> = net()[..2].to_vec();
        sts.push(AssocStation {
            code: "S0b".into(),
            lat: 23.5018,
            lon: 121.0,
            elev_km: 0.0,
        });
        let sorted = |mut v: Vec<AssocPick>| {
            v.sort_by(|a, b| a.t.total_cmp(&b.t));
            v
        };
        let take = |c: &Candidate| Some((c.picks.clone(), vec![]));
        let cfg = AssocConfig {
            min_p: 3,
            min_picks: 6,
            min_sta: 3,
            ..small_cfg()
        };
        let on_cfg = AssocConfig {
            site_radius_km: 1.0,
            ..cfg.clone()
        };
        let picks = sorted(event_picks(&m, &sts, 23.7, 121.2, 10.0, 100.0));
        let off = AssocGrid::new(&m, &sts, &cfg, None).unwrap();
        assert_eq!(off.sites(), &[0, 1, 2]);
        assert_eq!(off.run(&picks, take).unwrap().len(), 1);
        let on = AssocGrid::new(&m, &sts, &on_cfg, None).unwrap();
        assert_eq!(on.sites(), &[0, 1, 0]);
        assert!(on.run(&picks, take).unwrap().is_empty(), "two sites");
        // With a third site the event is found; the pair votes once.
        sts.push(net()[2].clone());
        let picks = sorted(event_picks(&m, &sts, 23.7, 121.2, 10.0, 100.0));
        let off = AssocGrid::new(&m, &sts, &cfg, None).unwrap();
        let on = AssocGrid::new(&m, &sts, &on_cfg, None).unwrap();
        let (a, b) = (
            on.run(&picks, take).unwrap(),
            off.run(&picks, take).unwrap(),
        );
        assert_eq!((a.len(), b.len()), (1, 1));
        assert_eq!(a[0].picks.len(), 8, "every station's P and S");
        assert!(a[0].score <= 3.0 * 2.0 * 0.9 + 1e-9, "{}", a[0].score);
        assert!(
            a[0].score < b[0].score - 1.0,
            "{} {}",
            a[0].score,
            b[0].score
        );
        // `effective` keeps 0 (off) and fills a NaN radius with it.
        assert_eq!(AssocConfig::default().site_radius_km, 0.0);
        let nan = AssocConfig {
            site_radius_km: f64::NAN,
            ..AssocConfig::default()
        };
        assert_eq!(nan.effective().site_radius_km, 0.0);
        assert_eq!(on_cfg.effective().site_radius_km, 1.0);
    }

    #[test]
    fn finds_an_event_and_rejects_bad_input() {
        let m = model();
        let sts = net();
        let g = AssocGrid::new(&m, &sts, &small_cfg(), None).unwrap();
        let mut picks = event_picks(&m, &sts, 23.7, 121.2, 10.0, 100.0);
        picks.push(AssocPick {
            sta: 2,
            phase: Phase::P,
            t: 300.0,
            prob: 0.9,
        });
        picks.sort_by(|a, b| a.t.total_cmp(&b.t));
        let mut offered = 0;
        let got = g
            .run(&picks, |c| {
                offered += 1;
                Some((c.picks.clone(), vec![]))
            })
            .unwrap();
        assert_eq!(offered, 1);
        assert_eq!(got.len(), 1);
        let c = &got[0];
        assert_eq!(c.picks.len(), 12);
        assert!(
            (c.lat - 23.7).abs() < 0.11 && (c.lon - 121.2).abs() < 0.11,
            "{c:?}"
        );
        assert!((c.t0 - 100.0).abs() < 1.0, "{}", c.t0);
        assert!(c.score > 9.0);
        // a rejecting consumer: nothing accepted, each seed offered once at most
        let mut n = 0;
        let got = g
            .run(&picks, |_| {
                n += 1;
                None
            })
            .unwrap();
        assert!(got.is_empty());
        assert!((1..=6).contains(&n));
        // bad input
        let mut unsorted = picks.clone();
        unsorted.swap(0, 3);
        assert!(g.run(&unsorted, |_| None).is_err());
        let mut far = picks.clone();
        far[0].sta = 99;
        assert!(g.run(&far, |_| None).is_err());
        let mut nan = picks.clone();
        nan[0].prob = f64::NAN;
        assert!(g.run(&nan, |_| None).is_err());
    }

    #[test]
    fn best_first_and_stale_research() {
        let m = model();
        let sts = net();
        let g = AssocGrid::new(&m, &sts, &small_cfg(), None).unwrap();
        // Two events 5 s apart; the second is stronger (higher probabilities).
        let mut a = event_picks(&m, &sts, 23.5, 121.0, 10.0, 100.0);
        for p in &mut a {
            p.prob = 0.6;
        }
        let b = event_picks(&m, &sts, 24.1, 121.5, 5.0, 105.0);
        let mut picks: Vec<AssocPick> = a.into_iter().chain(b).collect();
        picks.sort_by(|x, y| x.t.total_cmp(&y.t));
        let got = g.run(&picks, |c| Some((c.picks.clone(), vec![]))).unwrap();
        assert!(got.len() >= 2);
        assert!(got[0].score > got[1].score);
        assert!((got[0].lat - 24.1).abs() < 0.11, "{:?}", got[0]);
        assert!((got[1].lat - 23.5).abs() < 0.11, "{:?}", got[1]);
        // absorbed picks leave the pool too
        let got = g
            .run(&picks, |_| Some((vec![], (0..picks.len()).collect())))
            .unwrap();
        assert_eq!(got.len(), 1);
        // out-of-range indices from the consumer are ignored
        assert!(g.run(&picks, |_| Some((vec![usize::MAX], vec![]))).is_ok());
    }

    #[test]
    fn probability_of_picks() {
        let mut p = Pick::manual(Nslc::new("TW", "A", "", "HHZ"), Phase::P, 0.0);
        assert_eq!(pick_probability(&p), 0.95);
        for (w, v) in [(1, 0.825), (2, 0.625), (3, 0.4), (4, 0.0), (9, 0.0)] {
            p.weight = w;
            assert_eq!(pick_probability(&p), v);
        }
        p.probability = Some(0.7);
        assert!((pick_probability(&p) - 0.7).abs() < 1e-6);
        p.probability = Some(f32::NAN);
        assert_eq!(pick_probability(&p), 0.0);
        p.probability = Some(3.0);
        assert_eq!(pick_probability(&p), 1.0);
    }

    #[test]
    fn associate_picks_end_to_end() {
        let m = model();
        let sts = net();
        let index = StationIndex::new(
            sts.iter()
                .map(|s| Station::new("TW", &s.code, s.lat, s.lon, 0.0)),
        );
        let t_ref = 1.79e9;
        let mut picks: Vec<Pick> = event_picks(&m, &sts, 23.7, 121.2, 10.0, 50.0)
            .into_iter()
            .map(|p| {
                let cha = if p.phase == Phase::P { "HHZ" } else { "HHN" };
                let mut k = Pick::manual(
                    Nslc::new("TW", &sts[p.sta].code, "", cha),
                    p.phase,
                    t_ref + p.t,
                );
                k.probability = Some(0.9);
                k
            })
            .collect();
        picks.reverse(); // any order
        picks.push(Pick::manual(
            Nslc::new("XX", "UNKNOWN", "", "HHZ"),
            Phase::P,
            t_ref + 60.0,
        ));
        let mut nan = picks[0].clone();
        nan.time = f64::NAN;
        picks.push(nan);
        let got = associate(&picks, &index, &m, None, &small_cfg()).unwrap();
        assert_eq!(got.len(), 1);
        let a = &got[0];
        assert_eq!(a.picks.len(), 12);
        assert!(a.picks.windows(2).all(|w| w[0].time <= w[1].time));
        assert!((a.origin_time - (t_ref + 50.0)).abs() < 1.0);
        for (p, &i) in a.picks.iter().zip(&a.pick_indices) {
            assert_eq!(*p, picks[i]);
        }
        assert!(
            associate(&[], &index, &m, None, &small_cfg())
                .unwrap()
                .is_empty()
        );
        let (list, map) = assoc_stations(&picks, &index);
        assert_eq!(list.len(), 6);
        assert_eq!(list[0].code, "TW.S0");
        assert!(map[picks.len() - 2].is_none());
        let (ap, order) = assoc_picks(&picks, &map, t_ref);
        assert_eq!(ap.len(), 12);
        assert_eq!(order.len(), 12);
        assert!(ap.windows(2).all(|w| w[0].t <= w[1].t));
    }

    /// The outer spacing: the minimum near the network, ×1.5 steps once 5 %
    /// of the distance allows them, never shrinking with distance.
    #[test]
    fn outer_spacing_grows_with_distance() {
        let c = OuterConfig::default();
        assert_eq!(c.step_at(0.0), 0.2);
        assert_eq!(c.step_at(600.0), 0.2);
        assert!((c.step_at(700.0) - 0.3).abs() < 1e-12);
        assert!((c.step_at(1100.0) - 0.45).abs() < 1e-12);
        let mut last = 0.0;
        for d in (0..=1100).step_by(5) {
            let s = c.step_at(f64::from(d));
            assert!(s >= last && s <= c.min_step_deg.max(0.05 * f64::from(d) / 111.0));
            last = s;
        }
    }

    /// The outer grid: every column outside the box, within reach of a
    /// station, at the spacing its distance asks; times from the regional
    /// table out to 1000 km and the global model beyond; seeds within
    /// `seed_reach`. The box's own times keep their bits. Bad input leaves
    /// the grid as it was.
    #[test]
    fn outer_grid_surrounds_the_box_and_keeps_the_inner_bits() {
        let m = model();
        let sts = net();
        let mut g = AssocGrid::new(&m, &sts, &small_cfg(), None).unwrap();
        let before = tt_hash(&g);
        let global = qn_core::traveltime::Homogeneous::new(8.0, 4.6);
        let cfg = OuterConfig {
            depths: vec![10.0, 100.0],
            ..OuterConfig::default()
        };
        assert!(g.add_outer(&sts[..3], &m, &global, &cfg).is_err());
        assert!(g.outer().is_none());
        g.add_outer(&sts, &m, &global, &cfg).unwrap();
        assert_eq!(tt_hash(&g), before);
        let (got_cfg, area) = g.outer().unwrap();
        assert_eq!(got_cfg, &cfg);
        // The disc within reach of the stations, less the box.
        let disc = std::f64::consts::PI * 1100.0f64.powi(2);
        assert!(area > 0.8 * disc && area < 1.3 * disc, "{area}");
        let o = g.outer.as_ref().unwrap();
        assert_eq!(o.nodes.len(), g.outer_nodes());
        let box_cfg = g.config().clone();
        let (mut regional, mut far) = (0, 0);
        for (ni, n) in o.nodes.iter().enumerate() {
            assert!(
                !(n.lat >= box_cfg.lat_min
                    && n.lat <= box_cfg.lat_max
                    && n.lon >= box_cfg.lon_min
                    && n.lon <= box_cfg.lon_max),
                "{n:?} in the box"
            );
            let near = sts
                .iter()
                .map(|s| qn_core::geo::distance_km(n.lat, n.lon, s.lat, s.lon))
                .fold(f64::INFINITY, f64::min);
            assert!(near <= cfg.reach_km);
            for (si, s) in sts.iter().enumerate() {
                let d = qn_core::geo::distance_km(n.lat, n.lon, s.lat, s.lon);
                let (tp, ts) = g.outer_travel_times(ni, si).unwrap();
                let want = if d <= crate::magnitude::REGIONAL_TT_MAX_KM {
                    regional += 1;
                    m.travel(Phase::P, d, n.z, 0.0).time
                } else {
                    far += 1;
                    let src = Source {
                        lat: n.lat,
                        lon: n.lon,
                        depth_km: n.z,
                    };
                    let rcv = Receiver {
                        id: s.code.clone(),
                        lat: s.lat,
                        lon: s.lon,
                        elev_km: 0.0,
                    };
                    global.travel_time(Phase::P, &src, &rcv).unwrap().time
                };
                assert!((f64::from(tp) - want).abs() < 0.05, "{n:?} {d} {tp} {want}");
                assert!(ts > tp);
                let seeds = o.reachable[si].contains(&(ni as u32));
                assert_eq!(seeds, f64::from(tp) <= cfg.seed_reach);
            }
        }
        assert!(regional > 0 && far > 0);
        assert!(g.outer_travel_times(o.nodes.len(), 0).is_none());
        // Too fine a grid: an error, the grid kept.
        let fine = OuterConfig {
            min_step_deg: 0.01,
            step_share: 0.0,
            ..cfg.clone()
        };
        assert!(g.add_outer(&sts, &m, &global, &fine).is_err());
        assert_eq!(g.outer().unwrap().0, &cfg);
        // Disabled: removed.
        let off = OuterConfig {
            enabled: false,
            ..cfg
        };
        g.add_outer(&sts, &m, &global, &off).unwrap();
        assert!(g.outer().is_none() && g.outer_nodes() == 0);
    }

    /// A quake 400 km east of the stations (P only, from one side): the box
    /// at most fits it at its edge; with the outer grid (the box's
    /// candidates turned down), one candidate there, marked outer, with
    /// every P. Picks at random times make none.
    #[test]
    fn the_outer_grid_finds_a_quake_beyond_the_box() {
        let m = model();
        let sts = net();
        let mut g = AssocGrid::new(&m, &sts, &small_cfg(), None).unwrap();
        let global = qn_core::traveltime::Homogeneous::new(8.0, 4.6);
        let (lat, lon) = (25.5, 125.0);
        let mut picks: Vec<AssocPick> = event_picks(&m, &sts, lat, lon, 35.0, 100.0)
            .into_iter()
            .filter(|p| p.phase == Phase::P)
            .collect();
        picks.sort_by(|a, b| a.t.total_cmp(&b.t));
        let accept = |c: &Candidate| Some((c.picks.clone(), vec![]));
        let only_outer = |c: &Candidate| c.outer.then(|| (c.picks.clone(), vec![]));
        assert!(g.run(&picks, accept).unwrap().iter().all(|c| !c.outer));
        g.add_outer(&sts, &m, &global, &OuterConfig::default())
            .unwrap();
        let got = g.run(&picks, only_outer).unwrap();
        assert_eq!(got.len(), 1, "{got:?}");
        let c = &got[0];
        assert!(c.outer);
        assert_eq!(c.picks.len(), sts.len());
        assert!(dist_km(c.lat, c.lon, lat, lon) < 150.0, "{c:?}");
        assert_eq!(
            g.outer_candidate(&picks, &vec![false; picks.len()], c.seed)
                .map(|o| o.picks),
            Some(c.picks.clone())
        );
        // An S seed, or a wrong mask: none.
        assert!(g.outer_candidate(&picks, &[false], c.seed).is_none());
        let mut noise = Vec::new();
        for i in 0..sts.len() {
            for k in 0..3usize {
                let x = ((i * 7 + k * 13) * 2_654_435_761usize) % 600;
                noise.push(AssocPick {
                    sta: i,
                    phase: Phase::P,
                    t: x as f64,
                    prob: 0.5,
                });
            }
        }
        noise.sort_by(|a, b| a.t.total_cmp(&b.t));
        assert!(g.run(&noise, accept).unwrap().is_empty());
    }
}
