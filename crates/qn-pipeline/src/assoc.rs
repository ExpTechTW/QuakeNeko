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
    n_sta: usize,
    /// The box.
    inner: Grid,
    /// Per station: its site, the lowest station index of its site
    /// ([`AssocConfig::site_radius_km`]; itself when sites are off).
    site: Vec<usize>,
    /// The out-of-network grid, when added ([`Self::add_outer`]).
    outer: Option<Box<Outer>>,
}

/// The out-of-network grid ([`AssocGrid::add_outer`]).
#[derive(Clone, Debug)]
struct Outer {
    cfg: OuterConfig,
    grid: Grid,
    /// The area the nodes stand for, km².
    area_km2: f64,
}

/// What one grid's search follows: the box's [`AssocConfig`] or the
/// out-of-network grid's [`OuterConfig`].
#[derive(Clone, Copy, Debug)]
struct Rules {
    seed_reach: f64,
    max_tt: f64,
    /// P and S tolerances at zero travel time.
    tol: [f64; 2],
    /// Tolerance growth per second of travel time (0 in the box).
    frac: f64,
    min_p: usize,
    min_picks: usize,
    min_sta: usize,
    min_prob: f64,
    outer: bool,
}

/// Where a phase's times, tolerance and votes are.
const P: usize = 0;
const S: usize = 1;

/// How many members a box has, which are worked out side by side.
const WIDE: usize = 16;

/// A value for each member of a box.
type Lanes = [f32; WIDE];

/// One node set with its travel times, and a tree of boxes over the nodes
/// that leads the search to the best one. The members of a box follow each
/// other: nodes in [`Grid::order`], or boxes of the level below.
#[derive(Clone, Debug)]
struct Grid {
    /// Column by column, each at every depth.
    nodes: Vec<Node>,
    /// The nodes in the order the boxes hold them ([`neighbours`]).
    order: Vec<u32>,
    /// Per box of nodes and station, the P times to its members, then the S
    /// times; infinite when there is none.
    tt: Vec<Lanes>,
    /// Level by level, per box of boxes and station, the lowest and the
    /// highest P and then S time over each member; +∞ and −∞ when none is in
    /// use. The last level is one box.
    spans: Vec<Vec<[Lanes; 2]>>,
    rules: Rules,
}

impl Grid {
    /// The nodes `columns` × `depths`. `times(column, station, z, at)` puts
    /// the station's (P, S) times at the column in `at`, a pair per depth of
    /// `z`, in place of infinities.
    fn new(
        columns: &[(f64, f64)],
        depths: &[f64],
        n_sta: usize,
        rules: Rules,
        times: impl Fn((f64, f64), usize, &[f64], &mut [(f64, f64)]) + Sync,
    ) -> Self {
        let nodes: Vec<Node> = columns
            .iter()
            .flat_map(|&(lat, lon)| depths.iter().map(move |&z| Node { lat, lon, z }))
            .collect();
        let order = neighbours(&nodes);
        let column = |n: u32| n as usize / depths.len();
        let row = 2 * n_sta;
        let mut tt = vec![[f32::INFINITY; WIDE]; order.len().div_ceil(WIDE) * row];
        // Many boxes at a time: a column's depths are spread over neighbouring
        // boxes, and its distances are worked out once for all of them.
        const TOGETHER: usize = WIDE * WIDE;
        tt.par_chunks_mut((TOGETHER * row).max(1))
            .zip(order.par_chunks(TOGETHER * WIDE))
            .for_each(|(tt, all)| {
                let mut by_column: Vec<(u32, usize)> = all.iter().copied().zip(0..).collect();
                by_column.sort_unstable();
                let (mut z, mut at) = (Vec::new(), Vec::new());
                for one in by_column.chunk_by(|a, b| column(a.0) == column(b.0)) {
                    z.clear();
                    z.extend(one.iter().map(|n| nodes[n.0 as usize].z));
                    for si in 0..n_sta {
                        at.clear();
                        at.resize(z.len(), (f64::INFINITY, f64::INFINITY));
                        times(columns[column(one[0].0)], si, &z, &mut at);
                        for (&(_, k), &(p, s)) in one.iter().zip(&at) {
                            let time = k / WIDE * row + 2 * si;
                            tt[time + P][k % WIDE] = p as f32;
                            tt[time + S][k % WIDE] = s as f32;
                        }
                    }
                }
            });
        // Every time a seed or a match can use.
        let limit = rules.max_tt.max(rules.seed_reach);
        let used = |t: f32| t.is_finite() && f64::from(t) <= limit;
        let lowest = |v: &Lanes| v.iter().copied().fold(f32::INFINITY, f32::min);
        let highest = |v: &Lanes| v.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let mut spans: Vec<Vec<[Lanes; 2]>> = Vec::new();
        let mut boxes = order.len().div_ceil(WIDE);
        while boxes > 1 {
            let above = boxes.div_ceil(WIDE);
            let none = [[f32::INFINITY; WIDE], [f32::NEG_INFINITY; WIDE]];
            let mut level = vec![none; above * row];
            for i in 0..boxes * row {
                let (number, time) = (i / row, i % row);
                let [lo, hi] = match spans.last() {
                    Some(below) => below[i],
                    None => none.map(|[no, ..]| tt[i].map(|t| if used(t) { t } else { no })),
                };
                let at = &mut level[number / WIDE * row + time];
                at[0][number % WIDE] = lowest(&lo);
                at[1][number % WIDE] = highest(&hi);
            }
            spans.push(level);
            boxes = above;
        }
        Self {
            nodes,
            order,
            tt,
            spans,
            rules,
        }
    }
}

/// The numbers of `nodes` with neighbours together: halved across the
/// longest side again and again, at a whole number of the largest boxes that
/// fit, so that every box of every level is compact.
fn neighbours(nodes: &[Node]) -> Vec<u32> {
    use qn_core::geo::KM_PER_DEG;
    // km, on a flat map.
    let at: Vec<[f64; 3]> = nodes
        .iter()
        .map(|n| {
            let east = n.lon * n.lat.to_radians().cos();
            [n.lat * KM_PER_DEG, east * KM_PER_DEG, n.z]
        })
        .collect();
    let mut order: Vec<u32> = (0..nodes.len() as u32).collect();
    let mut parts = vec![&mut order[..]];
    while let Some(part) = parts.pop() {
        if part.len() <= WIDE {
            part.sort_unstable();
            continue;
        }
        let length = |d: usize| {
            let v = part.iter().map(|&n| at[n as usize][d]);
            v.clone().fold(f64::NEG_INFINITY, f64::max) - v.fold(f64::INFINITY, f64::min)
        };
        let length = [length(0), length(1), length(2)];
        let d = (0..3).fold(0, |a, b| if length[b] > length[a] { b } else { a });
        let mut unit = WIDE;
        while unit * WIDE < part.len() {
            unit *= WIDE;
        }
        let half = (part.len() / 2).next_multiple_of(unit);
        let side = |n: &u32| at[*n as usize][d];
        part.select_nth_unstable_by(half, |a, b| side(a).total_cmp(&side(b)).then(a.cmp(b)));
        let (a, b) = part.split_at_mut(half);
        parts.extend([a, b]);
    }
    order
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
        let mut lat = cfg.lat_min;
        while lat <= cfg.lat_max + 1e-9 {
            let mut lon = cfg.lon_min;
            while lon <= cfg.lon_max + 1e-9 {
                columns.push((lat, lon));
                lon += cfg.step;
            }
            lat += cfg.step;
        }
        let max_z = cfg.depths.last().copied().unwrap_or(0.0) + 5.0;
        let tab = layered_table(model, max_z.max(1.0))?;
        let sta_tables: Vec<_> = stations
            .iter()
            .map(|s| tables.and_then(|t| t.lookup(&s.code)))
            .collect();
        let rules = Rules {
            // Finite: a time that is missing is infinite.
            seed_reach: cfg.seed_reach.min(f64::MAX),
            max_tt: cfg.max_tt.min(f64::MAX),
            tol: [cfg.tol_p, cfg.tol_s],
            frac: 0.0,
            min_p: cfg.min_p,
            min_picks: cfg.min_picks,
            min_sta: cfg.min_sta,
            min_prob: cfg.min_prob,
            outer: false,
        };
        let times = |(lat, lon): (f64, f64), si: usize, z: &[f64], at: &mut [(f64, f64)]| {
            let s = &stations[si];
            let d = dist_km(lat, lon, s.lat, s.lon);
            let proj = sta_tables[si].map(|st| (st, st.project(lat, lon)));
            for (at, &z0) in at.iter_mut().zip(z) {
                let (p3, s3) = match proj {
                    Some((st, (x, y))) => st.at_depth_both(x, y, z0),
                    None => (None, None),
                };
                let z = z0 + s.elev_km;
                let one_d = |phase| {
                    if d > TABLE_MAX_KM {
                        f64::INFINITY
                    } else {
                        tab.lookup(phase, d, z)
                    }
                };
                *at = (
                    p3.unwrap_or_else(|| one_d(Phase::P)),
                    s3.unwrap_or_else(|| one_d(Phase::S)),
                );
            }
        };
        let inner = Grid::new(&columns, &cfg.depths, stations.len(), rules, times);
        let positions: Vec<(f64, f64, f64)> = stations
            .iter()
            .map(|s| (s.lat, s.lon, s.elev_km * 1000.0))
            .collect();
        let site = crate::stations::site_groups(&positions, cfg.site_radius_km, cfg.site_elev_m);
        Ok(Self {
            n_sta: stations.len(),
            cfg,
            inner,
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
        let rules = Rules {
            seed_reach: cfg.seed_reach,
            max_tt: cfg.max_tt,
            tol: [cfg.tol_p, cfg.tol_s],
            frac: cfg.frac,
            min_p: cfg.min_p,
            min_picks: cfg.min_picks,
            min_sta: cfg.min_sta,
            min_prob: self.cfg.min_prob,
            outer: true,
        };
        let times = |(lat, lon): (f64, f64), si: usize, z: &[f64], at: &mut [(f64, f64)]| {
            let s = &stations[si];
            let d = qn_core::geo::distance_km(lat, lon, s.lat, s.lon);
            if d.is_nan() || d > cfg.max_station_km {
                return;
            }
            for (at, &z0) in at.iter_mut().zip(z) {
                *at = if d <= regional_km {
                    let z = z0 + s.elev_km;
                    (tab.lookup(Phase::P, d, z), tab.lookup(Phase::S, d, z))
                } else {
                    let src = Source {
                        lat,
                        lon,
                        depth_km: z0,
                    };
                    let time = |phase| {
                        global
                            .travel_time(phase, &src, &receivers[si])
                            .map_or(f64::INFINITY, |t| t.time)
                    };
                    (time(Phase::P), time(Phase::S))
                };
            }
        };
        self.outer = Some(Box::new(Outer {
            cfg: cfg.clone(),
            grid: Grid::new(&columns, &cfg.depths, n_sta, rules, times),
            area_km2,
        }));
        Ok(())
    }

    /// The out-of-network grid's settings and the area its nodes stand
    /// for, km² (the Occam factor's prior there), when it was added.
    pub fn outer(&self) -> Option<(&OuterConfig, f64)> {
        self.outer.as_ref().map(|o| (&o.cfg, o.area_km2))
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
        let mut sc = Scratch::new(self.n_sta);
        self.try_seed(&o.grid, picks, assigned, seed, &mut sc)
    }

    /// Each station's site: the lowest station index of its site (itself
    /// when [`AssocConfig::site_radius_km`] is 0 or it has no neighbour).
    pub fn sites(&self) -> &[usize] {
        &self.site
    }

    /// The number of grid nodes.
    pub fn nodes(&self) -> usize {
        self.inner.nodes.len()
    }

    /// The number of stations.
    pub fn stations(&self) -> usize {
        self.n_sta
    }

    /// The effective configuration.
    pub fn config(&self) -> &AssocConfig {
        &self.cfg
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
        for grid in std::iter::once(&self.inner).chain(self.outer.as_ref().map(|o| &o.grid)) {
            self.pass(grid, picks, &mut assigned, &mut consume, &mut accepted);
        }
        Ok(accepted)
    }

    /// One grid's best-first search over the picks not `assigned`.
    fn pass<F>(
        &self,
        grid: &Grid,
        picks: &[AssocPick],
        assigned: &mut [bool],
        consume: &mut F,
        accepted: &mut Vec<Candidate>,
    ) where
        F: FnMut(&Candidate) -> Option<(Vec<usize>, Vec<usize>)>,
    {
        let rules = &grid.rules;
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
                    |sc, &si| self.try_seed(grid, picks, assigned, si, sc),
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
                if let Some(ev2) = self.try_seed(grid, picks, assigned, ev.seed, &mut sc) {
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
        grid: &Grid,
        picks: &[AssocPick],
        assigned: &[bool],
        si: usize,
        sc: &mut Scratch,
    ) -> Option<Candidate> {
        let rules = &grid.rules;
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
        self.search(grid, picks, si, sc)
    }

    /// The seed's best node, the lowest-numbered of equals, and the picks it
    /// explains. Votes and station counts are per site (the best vote of a
    /// site's stations per phase); the candidate keeps the closest pick of
    /// every station and phase. The scores are gdms-eq's.
    ///
    /// Branch and bound: what the picks can add at most to any node of a box
    /// follows from the box's range of travel times, and the box with the
    /// highest such bound is always the next to be looked into. Once that
    /// bound is below a node's score, no node left can beat it.
    fn search(
        &self,
        grid: &Grid,
        picks: &[AssocPick],
        si: usize,
        sc: &mut Scratch,
    ) -> Option<Candidate> {
        /// More than the bounds' sums can lose to rounding.
        const MARGIN: f64 = 1.0 + 1e-3;
        let rules = &grid.rules;
        let seed = picks[si];
        sc.take_votes(rules, picks, &self.site, &seed);
        let row = 2 * self.n_sta;
        let own = 2 * seed.sta + P;
        let mut best = Best {
            score: -1.0,
            place: 0,
            t0: 0.0,
            counts: (0, 0, 0),
        };
        sc.open.clear();
        if !grid.nodes.is_empty() {
            sc.open.push(Open {
                bound: f32::INFINITY,
                level: grid.spans.len(),
                number: 0,
            });
        }
        while let Some(o) = sc.open.pop() {
            if f64::from(o.bound) * MARGIN < best.score {
                break;
            }
            // The picks one of its nodes can match.
            sc.near.clear();
            match grid.spans.get(o.level) {
                Some(level) => {
                    let spans = &level[o.number / WIDE * row..][..row];
                    let span = |i: u32| {
                        let [lo, hi] = &spans[i as usize];
                        [lo[o.number % WIDE], hi[o.number % WIDE]]
                    };
                    let own = span(own as u32);
                    let near = sc
                        .bounds
                        .iter()
                        .filter(|v| v.most(rules, own, span(v.time)) > 0.0);
                    sc.near.extend(near);
                }
                None => sc.near.extend(&sc.bounds),
            }
            let first = o.number * WIDE;
            if o.level > 0 {
                let spans = &grid.spans[o.level - 1][o.number * row..][..row];
                let most = most(rules, &sc.near, own, |i| spans[i].each_ref());
                for (lane, &bound) in most.iter().enumerate() {
                    if f64::from(bound) * MARGIN >= best.score {
                        sc.open.push(Open {
                            bound,
                            level: o.level - 1,
                            number: first + lane,
                        });
                    }
                }
                continue;
            }
            let tt = &grid.tt[o.number * row..][..row];
            let most = most(rules, &sc.near, own, |i| [&tt[i]; 2]);
            for (lane, &bound) in most.iter().enumerate() {
                if f64::from(bound) * MARGIN < best.score {
                    continue;
                }
                let place = first + lane;
                let t0 = seed.t - f64::from(tt[own][lane]);
                let (score, counts) = sc.score(rules, t0, |i| f64::from(tt[i][lane]));
                if score > best.score
                    || (score == best.score && grid.order[place] < grid.order[best.place])
                {
                    best = Best {
                        score,
                        place,
                        t0,
                        counts,
                    };
                }
            }
        }
        let (np, ns, nsta) = best.counts;
        if best.score < 0.0 || np < rules.min_p || np + ns < rules.min_picks || nsta < rules.min_sta
        {
            return None;
        }
        // The picks the node explains: the closest in time per station and phase.
        let mut chosen: HashMap<(usize, Phase), (usize, f64)> = HashMap::new();
        for &ci in &sc.cand {
            let p = picks[ci];
            let phase = if p.phase == Phase::P { P } else { S };
            let times = &grid.tt[best.place / WIDE * row + 2 * p.sta + phase];
            let tt = f64::from(times[best.place % WIDE]);
            let Some((r, _)) = rules.misfit(rules.tol[phase], p.t - best.t0, tt) else {
                continue;
            };
            let e = chosen.entry((p.sta, p.phase)).or_insert((ci, r));
            if r < e.1 {
                *e = (ci, r);
            }
        }
        let mut idx: Vec<usize> = chosen.into_values().map(|(k, _)| k).collect();
        idx.sort_unstable();
        let nd = grid.nodes[grid.order[best.place] as usize];
        Some(Candidate {
            lat: nd.lat,
            lon: nd.lon,
            depth: nd.z,
            t0: best.t0,
            seed: si,
            picks: idx,
            score: best.score,
            outer: rules.outer,
        })
    }
}

impl Rules {
    /// How far a pick `t` after the origin is from the travel time `tt`,
    /// and the tolerance there, `tol` at zero; `None` when it does not match.
    fn misfit(&self, tol: f64, t: f64, tt: f64) -> Option<(f64, f64)> {
        if tt > self.max_tt {
            return None;
        }
        let tol = tol + self.frac * tt;
        let r = (t - tt).abs();
        if r > tol { None } else { Some((r, tol)) }
    }
}

/// A seed's best node so far.
struct Best {
    score: f64,
    /// Its place in [`Grid::order`].
    place: usize,
    t0: f64,
    /// P votes, S votes, sites.
    counts: (usize, usize, usize),
}

/// A box still to be looked into: the highest bound first.
struct Open {
    /// No node of it has a higher score.
    bound: f32,
    /// Its members' level: 0 for nodes, `k` for the boxes of
    /// [`Grid::spans`]`[k - 1]`.
    level: usize,
    number: usize,
}

impl PartialEq for Open {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Open {}
impl PartialOrd for Open {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Open {
    fn cmp(&self, o: &Self) -> Ordering {
        self.bound.total_cmp(&o.bound)
    }
}

/// Go's `math.Max` for the finite values used here.
fn go_max(a: f64, b: f64) -> f64 {
    if a > b { a } else { b }
}

/// A candidate pick as the score reads it.
struct Vote {
    /// Where its travel time is among a node's: P and S by station.
    time: u32,
    /// Its site and phase, numbered the same way.
    of: u32,
    /// Its tolerance at zero travel time.
    tol: f64,
    t: f64,
    prob: f64,
}

/// A [`Vote`] as the bounds read it.
#[derive(Clone, Copy)]
struct Bound {
    time: u32,
    of: u32,
    /// How long after the seed the pick is, less and plus a little: more
    /// than the times lose in `f32`.
    dt: [f32; 2],
    tol: f32,
    prob: f32,
}

impl Bound {
    /// The most the pick can vote for a node whose time to the seed's
    /// station is within `own` and to its own within `span`: 0 when it
    /// matches none.
    #[inline(always)]
    fn most(&self, rules: &Rules, own: [f32; 2], [lo, hi]: [f32; 2]) -> f32 {
        // Comparisons and no branches: the members of a box are worked out
        // in vector registers.
        let max = |a: f32, b: f32| if a > b { a } else { b };
        let r = max(lo - (own[1] + self.dt[1]), own[0] + self.dt[0] - hi);
        let tol = self.tol + rules.frac as f32 * hi;
        let vote = self.prob * (1.0 - max(r, 0.0) * (0.5 / tol));
        if (r <= tol) & (lo <= rules.max_tt as f32) {
            vote
        } else {
            0.0
        }
    }
}

/// The most the picks `near` add up to at any node of each member of a box:
/// per site and phase the best vote counts. `span(i)` are the members'
/// lowest and highest times `i`, `own` is the seed's. −∞ for a member out of
/// the seed's reach.
fn most<'a>(
    rules: &Rules,
    near: &[Bound],
    own: usize,
    span: impl Fn(usize) -> [&'a Lanes; 2],
) -> Lanes {
    let own = span(own);
    let (mut sum, mut top, mut of) = ([0.0; WIDE], [0.0; WIDE], u32::MAX);
    for v in near {
        if v.of != of {
            for l in 0..WIDE {
                sum[l] += top[l];
            }
            (top, of) = ([0.0; WIDE], v.of);
        }
        let [lo, hi] = span(v.time as usize);
        for l in 0..WIDE {
            let vote = v.most(rules, [own[0][l], own[1][l]], [lo[l], hi[l]]);
            top[l] = if vote > top[l] { vote } else { top[l] };
        }
    }
    for l in 0..WIDE {
        let within = f64::from(own[0][l]) <= rules.seed_reach;
        sum[l] = if within {
            sum[l] + top[l]
        } else {
            f32::NEG_INFINITY
        };
    }
    sum
}

/// One thread's working memory.
struct Scratch {
    cand: Vec<usize>,
    seen_p: Vec<u64>,
    seen_any: Vec<u64>,
    mark: u64,
    /// The candidate picks as the score reads them: P before S, the order
    /// the sites get their votes in, and so the order a score is summed in.
    votes: Vec<Vote>,
    /// The same as the bounds read them, by site and phase.
    bounds: Vec<Bound>,
    /// Those a node of the box at hand can match.
    near: Vec<Bound>,
    open: BinaryHeap<Open>,
    /// Each site's best P and S vote, valid where `stamp` is `s_mark`.
    best: Vec<[f64; 2]>,
    stamp: Vec<u64>,
    s_mark: u64,
    /// The sites with a vote, in the order they got it.
    touch: Vec<usize>,
}

impl Scratch {
    fn new(n: usize) -> Self {
        Self {
            cand: Vec::new(),
            seen_p: vec![0; n],
            seen_any: vec![0; n],
            mark: 0,
            votes: Vec::new(),
            bounds: Vec::new(),
            near: Vec::new(),
            open: BinaryHeap::new(),
            best: vec![[0.0; 2]; n],
            stamp: vec![0; n],
            s_mark: 0,
            touch: Vec::new(),
        }
    }

    /// Fills [`Self::votes`] and [`Self::bounds`] from the candidate picks.
    fn take_votes(&mut self, rules: &Rules, picks: &[AssocPick], site: &[usize], seed: &AssocPick) {
        self.votes.clear();
        for (phase, ph) in [(Phase::P, P), (Phase::S, S)] {
            let of_phase = self
                .cand
                .iter()
                .map(|&k| &picks[k])
                .filter(|p| p.phase == phase);
            self.votes.extend(of_phase.map(|p| Vote {
                time: (2 * p.sta + ph) as u32,
                of: (2 * site[p.sta] + ph) as u32,
                tol: rules.tol[ph],
                t: p.t,
                prob: p.prob,
            }));
        }
        self.bounds.clear();
        self.bounds.extend(self.votes.iter().map(|v| {
            let dt = v.t - seed.t;
            let slack = 1e-3 + 1e-6 * dt.abs();
            Bound {
                time: v.time,
                of: v.of,
                dt: [(dt - slack) as f32, (dt + slack) as f32],
                tol: v.tol as f32,
                prob: v.prob as f32,
            }
        }));
        self.bounds.sort_by_key(|v| v.of);
    }

    /// The score of a node, `time(i)` from the stations, with the origin at
    /// `t0`, and its P votes, S votes and sites. Per site and phase the best
    /// vote counts.
    fn score(
        &mut self,
        rules: &Rules,
        t0: f64,
        time: impl Fn(usize) -> f64,
    ) -> (f64, (usize, usize, usize)) {
        self.s_mark += 1;
        self.touch.clear();
        for v in &self.votes {
            let Some((r, tol)) = rules.misfit(v.tol, v.t - t0, time(v.time as usize)) else {
                continue;
            };
            let (site, phase) = (v.of as usize / 2, v.of as usize % 2);
            if self.stamp[site] != self.s_mark {
                self.stamp[site] = self.s_mark;
                self.best[site] = [0.0; 2];
                self.touch.push(site);
            }
            let best = &mut self.best[site][phase];
            *best = go_max(*best, v.prob * (1.0 - r * (0.5 / tol)));
        }
        let (mut score, mut np, mut ns) = (0.0, 0, 0);
        for &s in &self.touch {
            let [p, s] = self.best[s];
            score += p + s;
            np += usize::from(p > 0.0);
            ns += usize::from(s > 0.0);
        }
        (score, (np, ns, self.touch.len()))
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
    use std::collections::HashSet;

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

    /// Node by node, every station's P and S times.
    fn times(g: &Grid) -> Vec<Vec<[f32; 2]>> {
        let mut all = vec![Vec::new(); g.nodes.len()];
        let row = g.tt.len() / g.nodes.len().div_ceil(WIDE);
        for (place, &node) in g.order.iter().enumerate() {
            let tt = &g.tt[place / WIDE * row..][..row];
            let one = tt.chunks(2).map(|t| [P, S].map(|ph| t[ph][place % WIDE]));
            all[node as usize] = one.collect();
        }
        all
    }

    /// FNV-1a over the bits of every node's P and S times to every station.
    fn tt_hash(g: &AssocGrid) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let all = times(&g.inner);
        let tt = |ph: usize| all.iter().flatten().map(move |t| t[ph]);
        for v in tt(P).chain(tt(S)) {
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

    /// A station farther than the table's 900 km from a node has no time
    /// to it (the table would clamp to its 900 km column, so its picks
    /// would match a node any distance away): the node neither seeds from
    /// nor matches that station. Nearer nodes keep the table's times.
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
        for (n, tt) in g.inner.nodes.iter().zip(times(&g.inner)) {
            let d = dist_km(n.lat, n.lon, 32.0, 121.0);
            let [tp, ts] = tt[6];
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
        assert!(
            times(&g.inner)
                .iter()
                .all(|tt| f64::from(tt[6][P]) > g.config().seed_reach)
        );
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
        // With an endless reach, a seed at a station without a single time
        // still has no node.
        sts[6].lat = 40.0;
        let endless = AssocConfig {
            seed_reach: f64::INFINITY,
            ..small_cfg()
        };
        let g = AssocGrid::new(&m, &sts, &endless, None).unwrap();
        let again = g.run(&picks, |c| Some((c.picks.clone(), vec![]))).unwrap();
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].picks, got[0].picks);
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

    /// [`AssocGrid::try_seed`] by scoring every node in turn: the first with
    /// the highest score, and whether others have it too.
    fn scan(
        g: &AssocGrid,
        grid: &Grid,
        tt: &[Vec<[f32; 2]>],
        picks: &[AssocPick],
        assigned: &[bool],
        si: usize,
    ) -> (Option<Candidate>, bool) {
        let (rules, seed) = (&grid.rules, picks[si]);
        let cand: Vec<usize> = (0..picks.len())
            .filter(|&k| {
                let p = &picks[k];
                !assigned[k]
                    && p.prob >= rules.min_prob
                    && p.t >= seed.t - rules.seed_reach
                    && p.t <= seed.t + rules.max_tt
            })
            .collect();
        let sites = |only_p: bool| {
            let v = cand.iter().map(|&k| picks[k]);
            let v = v.filter(|p| !only_p || p.phase == Phase::P);
            v.map(|p| g.site[p.sta]).collect::<HashSet<_>>().len()
        };
        if cand.len() < rules.min_picks || sites(true) < rules.min_p || sites(false) < rules.min_sta
        {
            return (None, false);
        }
        // A pick's misfit at a node and the tolerance there. A time that is
        // no number passes both limits and spoils the score.
        let misfit = |node: usize, t0: f64, p: &AssocPick| {
            let phase = if p.phase == Phase::P { P } else { S };
            let tt = f64::from(tt[node][p.sta][phase]);
            let tol = if rules.frac > 0.0 {
                rules.tol[phase] + rules.frac * tt
            } else {
                rules.tol[phase]
            };
            let r = (p.t - t0 - tt).abs();
            if tt > rules.max_tt || r > tol {
                return None;
            }
            Some((r, tol))
        };
        let mut best = (-1.0, 0, 0.0, (0, 0, 0));
        let mut tied = false;
        for (node, times) in tt.iter().enumerate() {
            let tp = f64::from(times[seed.sta][P]);
            if tp.is_nan() || tp > rules.seed_reach {
                continue;
            }
            let t0 = seed.t - tp;
            // The sites in the order of their first vote, all P first.
            let mut votes: Vec<(usize, [f64; 2])> = Vec::new();
            for (ph, phase) in [Phase::P, Phase::S].into_iter().enumerate() {
                for p in cand.iter().map(|&k| &picks[k]).filter(|p| p.phase == phase) {
                    let Some((r, tol)) = misfit(node, t0, p) else {
                        continue;
                    };
                    let site = g.site[p.sta];
                    let at = votes.iter().position(|v| v.0 == site).unwrap_or_else(|| {
                        votes.push((site, [0.0; 2]));
                        votes.len() - 1
                    });
                    let v = p.prob * (1.0 - r * (0.5 / tol));
                    votes[at].1[ph] = go_max(votes[at].1[ph], v);
                }
            }
            let score = votes.iter().fold(0.0, |sum, (_, [p, s])| sum + (p + s));
            let count = |ph: usize| votes.iter().filter(|v| v.1[ph] > 0.0).count();
            tied = score == best.0 || (tied && score < best.0);
            if score > best.0 {
                best = (score, node, t0, (count(P), count(S), votes.len()));
            }
        }
        let (score, node, t0, (np, ns, nsta)) = best;
        if score < 0.0 || np < rules.min_p || np + ns < rules.min_picks || nsta < rules.min_sta {
            return (None, false);
        }
        let mut chosen: Vec<(usize, f64)> = Vec::new();
        for &k in &cand {
            let Some((r, _)) = misfit(node, t0, &picks[k]) else {
                continue;
            };
            let same = |&(j, _): &(usize, f64)| {
                (picks[j].sta, picks[j].phase) == (picks[k].sta, picks[k].phase)
            };
            match chosen.iter_mut().find(|c| same(c)) {
                Some(c) if r < c.1 => *c = (k, r),
                Some(_) => {}
                None => chosen.push((k, r)),
            }
        }
        let mut idx: Vec<usize> = chosen.into_iter().map(|c| c.0).collect();
        idx.sort_unstable();
        let nd = grid.nodes[node];
        let found = Candidate {
            lat: nd.lat,
            lon: nd.lon,
            depth: nd.z,
            t0,
            seed: si,
            picks: idx,
            score,
            outer: rules.outer,
        };
        (Some(found), tied)
    }

    /// The search divides boxes and drops most of them; it finds what
    /// scoring every node finds, to the bit: in the box and beyond it (the
    /// tolerances growing), with sites, picks already taken, stations out
    /// of reach, equal times and equal scores, short and long limits, and
    /// times like epoch seconds.
    #[test]
    fn the_search_equals_scoring_every_node() {
        let mut state = 20_261_225u64;
        let mut rnd = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as f64 / (1u64 << 31) as f64
        };
        let m = model();
        let global = qn_core::traveltime::Homogeneous::new(8.0, 4.6);
        let (mut found, mut found_outer, mut none, mut ties) = (0, 0, 0, 0);
        for round in 0..72 {
            let mut sts = net();
            for k in 0..(rnd() * 8.0) as usize {
                sts.push(AssocStation {
                    code: format!("R{k}"),
                    lat: 22.5 + 2.5 * rnd(),
                    lon: 120.0 + 2.5 * rnd(),
                    elev_km: 2.0 * rnd(),
                });
            }
            // A neighbour of the first station, and one the box cannot reach.
            sts.push(AssocStation {
                lat: 23.5018,
                ..sts[0].clone()
            });
            sts.push(AssocStation {
                lat: 31.8,
                ..sts[1].clone()
            });
            let cfg = AssocConfig {
                step: [0.1, 0.17, 0.4][round % 3],
                depths: vec![3.0, 8.0, 18.0, 35.0, 90.0],
                site_radius_km: [0.0, 1.0][round % 2],
                seed_reach: [40.0, 12.0, 60.0][round / 3 % 3],
                max_tt: [120.0, 30.0][round / 9 % 2],
                min_p: 1 + round % 4,
                min_picks: 1 + round % 6,
                min_sta: 1 + round % 3,
                min_prob: 0.2,
                ..small_cfg()
            };
            let mut g = AssocGrid::new(&m, &sts, &cfg, None).unwrap();
            let outer = OuterConfig {
                reach_km: 500.0,
                min_step_deg: 0.7,
                depths: vec![10.0, 70.0],
                frac: [0.04, 0.0, 0.3][round % 3],
                min_p: 2,
                min_picks: 3,
                min_sta: 2,
                ..OuterConfig::default()
            };
            g.add_outer(&sts, &m, &global, &outer).unwrap();
            let t_ref = [0.0, 1.79e9][round % 2];
            let mut picks = Vec::new();
            // Now and then a few lone picks, which most nodes fit as well.
            let few = round % 12 == 0;
            for _ in 0..if few { 0 } else { (rnd() * 4.0) as usize } {
                let (lat, lon) = (22.5 + 2.5 * rnd(), 120.0 + 3.5 * rnd());
                picks.extend(event_picks(&m, &sts, lat, lon, 80.0 * rnd(), 60.0 * rnd()));
            }
            for p in &mut picks {
                p.t += 2.0 * rnd() - 1.0;
            }
            for _ in 0..if few { 12 } else { (rnd() * 60.0) as usize } {
                picks.push(AssocPick {
                    sta: (rnd() * sts.len() as f64) as usize,
                    phase: if rnd() < 0.6 { Phase::P } else { Phase::S },
                    t: if few { 2000.0 } else { 120.0 } * rnd(),
                    prob: 0.0,
                });
            }
            picks.retain(|_| rnd() < 0.8);
            for p in &mut picks {
                p.prob = rnd();
                if round % 4 == 0 {
                    // Whole seconds, whose sums with the times are exact,
                    // and few probabilities: equal scores.
                    p.t = p.t.round();
                    p.prob = (p.prob * 3.0).ceil() / 3.0;
                }
                p.t += t_ref;
            }
            picks.sort_by(|a, b| a.t.total_cmp(&b.t));
            let assigned: Vec<bool> = picks.iter().map(|_| rnd() < 0.1).collect();
            let mut sc = Scratch::new(sts.len());
            let grids = [&g.inner, &g.outer.as_ref().unwrap().grid].map(|g| (g, times(g)));
            for si in (0..picks.len()).filter(|&i| picks[i].phase == Phase::P) {
                for (grid, tt) in &grids {
                    let (want, tied) = scan(&g, grid, tt, &picks, &assigned, si);
                    let got = g.try_seed(grid, &picks, &assigned, si, &mut sc);
                    assert_eq!(got, want, "round {round}, seed {si}");
                    match want {
                        Some(c) if c.outer => found_outer += 1,
                        Some(_) => found += 1,
                        None => none += 1,
                    }
                    ties += usize::from(tied);
                }
            }
        }
        assert!(
            found > 300 && found_outer > 200 && none > 300 && ties > 10,
            "{found} {found_outer} {none} {ties}"
        );
    }

    /// Where a bound is as low as it can be, the best node is not lost:
    /// picks exactly at the tolerance of one node, and exactly on one of
    /// many nodes that score the same (the times do not tell the depths
    /// apart), whose lowest-numbered wins. Times that are no number or
    /// missing do not hide a node beside them, and a node with one is
    /// passed over as when every node is scored.
    #[test]
    fn the_bounds_keep_the_best_node() {
        let mut state = 20_261_226u64;
        let mut rnd = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as f64 / (1u64 << 31) as f64
        };
        let sts = net();
        let n = sts.len();
        let mut g = AssocGrid::new(&model(), &sts, &small_cfg(), None).unwrap();
        let columns: Vec<(f64, f64)> = (0..100)
            .map(|k| {
                (
                    23.0 + 0.1 * f64::from(k / 10),
                    120.6 + 0.1 * f64::from(k % 10),
                )
            })
            .collect();
        let depths: Vec<f64> = (0..40).map(|z| 10.0 * f64::from(z)).collect();
        let (mut at_gate, mut ties, mut spoilt) = (0, 0, 0);
        for round in 0..300 {
            let (gate, broken) = (round % 2 == 0, round % 3 == 0);
            let rules = Rules {
                frac: [0.0, 0.04][round / 2 % 2],
                min_p: 1,
                min_picks: 1,
                min_sta: 1,
                ..g.inner.rules
            };
            // Bad times by column and station: none, not a number, missing.
            let bad: Vec<f64> = (0..columns.len() * n)
                .map(|_| match (rnd() * 40.0) as usize {
                    0 if broken => f64::NAN,
                    1 if broken => f64::INFINITY,
                    _ => 0.0,
                })
                .collect();
            let number = |at: (f64, f64)| columns.iter().position(|&c| c == at).unwrap();
            let grid = Grid::new(&columns, &depths, n, rules, |at, si, z, tt| {
                for (tt, z) in tt.iter_mut().zip(z) {
                    let deep = if gate { z / 50.0 } else { 0.0 };
                    let p = dist_km(at.0, at.1, sts[si].lat, sts[si].lon) / 6.0 + deep;
                    *tt = (p + bad[number(at) * n + si], 1.7 * p);
                }
            });
            let tt = times(&grid);
            let node = &tt[(rnd() * tt.len() as f64) as usize];
            let mut picks = Vec::new();
            for (sta, times) in node.iter().enumerate() {
                for (ph, phase) in [Phase::P, Phase::S].into_iter().enumerate() {
                    let time = f64::from(times[ph]);
                    let tol = rules.tol[ph] + rules.frac * time;
                    let off = match (rnd() * 4.0) as usize {
                        _ if !gate || (sta, ph) == (0, P) => 0.0,
                        0 => tol,
                        1 => -tol,
                        _ => 0.0,
                    };
                    picks.push(AssocPick {
                        sta,
                        phase,
                        t: 1000.0 + time + off,
                        prob: 0.5 + 0.5 * rnd(),
                    });
                }
            }
            picks.retain(|p| p.t.is_finite());
            picks.sort_by(|a, b| a.t.total_cmp(&b.t));
            let assigned = vec![false; picks.len()];
            let mut sc = Scratch::new(n);
            for si in (0..picks.len()).filter(|&i| picks[i].phase == Phase::P) {
                let (want, tied) = scan(&g, &grid, &tt, &picks, &assigned, si);
                let got = g.try_seed(&grid, &picks, &assigned, si, &mut sc);
                assert_eq!(got, want, "round {round}, seed {si}");
                let whole = want.is_some_and(|c| c.picks.len() == picks.len());
                at_gate += usize::from(gate && whole);
                ties += usize::from(!gate && tied);
            }
            spoilt += tt.iter().flatten().filter(|t| t[P].is_nan()).count();
        }
        assert!(
            at_gate > 15 && ties > 100 && spoilt > 1000,
            "{at_gate} {ties} {spoilt}"
        );
        // A grid without nodes finds nothing.
        g.inner = Grid::new(&[], &depths, n, g.inner.rules, |_, _, _, _| {});
        let mut picks = event_picks(&model(), &sts, 23.5, 121.2, 10.0, 0.0);
        picks.sort_by(|a, b| a.t.total_cmp(&b.t));
        assert!(g.run(&picks, |_| None).unwrap().is_empty());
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
        let o = &g.outer.as_ref().unwrap().grid;
        let tt = times(o);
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
                let [tp, ts] = tt[ni][si];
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
            }
        }
        assert!(regional > 0 && far > 0);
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
        assert!(g.outer().is_none());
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
