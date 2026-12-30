//! The monitor's teleseismic sentinel and plane-wave flag.
//!
//! The associator's grid covers the local network only: stations beyond
//! [`crate::likelihood::LikelihoodConfig::max_r_km`] of every node take no
//! part (the 900 km caps), and a distant earthquake's P crossing the local
//! network is a nearly flat front that the locator can fit with a deep
//! source under the network (a ghost: the 2026-12-18 M 7.1 east of
//! Hokkaido made one 3000 km away, `tests/fixtures/teleseism_20261218`).
//!
//! The sentinel watches those distant stations instead. Whenever new P
//! picks arrive on stations farther than the reach from the grid box, it
//! grid-searches the globe (latitude, longitude, depth, origin time; L1 with
//! capped residuals, coarse to fine) with the IASP91 table
//! ([`qn_velocity::GlobalTravelTimes`]). At least
//! [`TeleConfig::min_stations`] distant stations whose P fit within
//! [`TeleConfig::inlier_s`], with an RMS of at most
//! [`TeleConfig::max_rms_s`] (and at least [`TeleConfig::min_fit_share`]
//! of the picks searched), and a source itself beyond the reach make a
//! [`TeleDetection`]. It is refitted as more distant stations' P, and then
//! the network's own P near its prediction ([`TeleConfig::attach_s`]),
//! come in, which pins the distance a one-sided distant network leaves
//! loose.
//!
//! While a detection is active (from its origin until its surface waves
//! have passed the local network), a local candidate the associator
//! accepted is screened: when at least [`TeleConfig::min_share`] of its
//! picks fall within the predicted teleseismic P ± [`TeleConfig::p_tol_s`]
//! or S ± [`TeleConfig::s_tol_s`] at their stations, it is not an event
//! ([`TeleRejection`]) and those picks are marked as teleseismic phases, so
//! the associator does not use them again. An event located within
//! [`TeleConfig::same_source_km`] of a detection's epicentre is kept: the
//! out-of-network association ([`crate::assoc::OuterConfig`]) located that
//! earthquake from the same P, it is not a ghost of it.
//!
//! Separately, every accepted event gets a plane wave fitted to its first P
//! arrivals ([`plane_wave_of`]); a fast front that fits about as well as the
//! location is flagged ([`qn_core::PlaneWave::suspect`]), never removed.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use qn_core::{Epoch, Event, Phase, Pick, PlaneWave, StationId};
use qn_velocity::GlobalTravelTimes;
use serde::{Deserialize, Serialize};

use crate::error::{PipelineError, Result};
use crate::stations::StationIndex;

/// The sentinel's and the plane-wave flag's settings. The defaults come
/// from the 2026-12-18 replay, whose distant P fit IASP91 from the USGS
/// hypocentre within −4.6 … +2.0 s and the network's +2.6 … +3.9 s, and
/// from Monte Carlo runs of random distant picks (the numbers below).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TeleConfig {
    /// Run the sentinel (it also needs the table,
    /// [`super::Monitor::set_global_travel_times`]). Default true.
    pub enabled: bool,
    /// Distant stations whose P must fit. Default 5: four picks determine
    /// the four unknowns exactly, so their RMS says nothing; the fifth is
    /// the first check.
    pub min_stations: usize,
    /// A distant P fits within this, s. Default 6.
    pub inlier_s: f64,
    /// RMS of the fitting P, at most, s. Default 3.
    pub max_rms_s: f64,
    /// The fitting stations must also be at least this share of the
    /// distant P picks searched. Default 0.6: a chance fit of noise picks
    /// grows with their number (`min_stations` alone lets 6 % of searches
    /// over 10 random picks fit, 23 % over 20), a teleseism's P are most
    /// of them.
    pub min_fit_share: f64,
    /// Residual cap of the grid search's L1 misfit, s. Default 10.
    pub cap_s: f64,
    /// P picks of the local network this close to a detection's predicted
    /// P join its fit (kept when the refit fits more stations), s. Default
    /// 20: from distant stations all on one side, the 2026-12-18 fit
    /// predicted the network's P 11–14 s early (the distance trades off
    /// with the origin time); the network's own P pin it.
    pub attach_s: f64,
    /// A local pick matches the predicted teleseismic P within this, s.
    /// Default 6.
    pub p_tol_s: f64,
    /// … or the predicted S within this, s. Default 10.
    pub s_tol_s: f64,
    /// A local candidate with at least this share of matching picks is not
    /// an event. Default 0.5.
    pub min_share: f64,
    /// An accepted event whose epicentre lies within this of a detection's
    /// is that earthquake (the out-of-network association located it from
    /// the same distant P), not its ghost: it is kept, km. Default 600.
    pub same_source_km: f64,
    /// Surface-wave speed that ends a detection at the network's far edge,
    /// km/s. Default 2.8.
    pub surface_km_s: f64,
    /// Added to a detection's end, s. Default 120.
    pub margin_s: f64,
    /// A plane wave is suspect above this apparent velocity, km/s. Default
    /// 9: above any crustal or upper-mantle P.
    pub plane_min_vapp_km_s: f64,
    /// … when its RMS is at most this many times the location's RMS …
    /// Default 2.
    pub plane_rms_factor: f64,
    /// … and the location's RMS taken as at least this, s. Default 0.3.
    pub plane_rms_floor_s: f64,
}

impl Default for TeleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            min_stations: 5,
            inlier_s: 6.0,
            max_rms_s: 3.0,
            min_fit_share: 0.6,
            cap_s: 10.0,
            attach_s: 20.0,
            p_tol_s: 6.0,
            s_tol_s: 10.0,
            min_share: 0.5,
            same_source_km: 600.0,
            surface_km_s: 2.8,
            margin_s: 120.0,
            plane_min_vapp_km_s: 9.0,
            plane_rms_factor: 2.0,
            plane_rms_floor_s: 0.3,
        }
    }
}

impl TeleConfig {
    /// Checks the values: `min_stations` ≥ 4, tolerances and speeds finite
    /// and positive, `min_share` in (0, 1], the margin and floor ≥ 0.
    pub fn validate(&self) -> Result<()> {
        let bad = |what: String| Err(PipelineError::InvalidInput(what));
        if self.min_stations < 4 {
            return bad(format!(
                "teleseism.min_stations {} must be ≥ 4",
                self.min_stations
            ));
        }
        for (name, v) in [
            ("inlier_s", self.inlier_s),
            ("max_rms_s", self.max_rms_s),
            ("cap_s", self.cap_s),
            ("attach_s", self.attach_s),
            ("p_tol_s", self.p_tol_s),
            ("s_tol_s", self.s_tol_s),
            ("surface_km_s", self.surface_km_s),
            ("plane_min_vapp_km_s", self.plane_min_vapp_km_s),
            ("plane_rms_factor", self.plane_rms_factor),
        ] {
            if !(v.is_finite() && v > 0.0) {
                return bad(format!("teleseism.{name} {v} must be finite and > 0"));
            }
        }
        for (name, v) in [
            ("margin_s", self.margin_s),
            ("plane_rms_floor_s", self.plane_rms_floor_s),
        ] {
            if !(v.is_finite() && v >= 0.0) {
                return bad(format!("teleseism.{name} {v} must be finite and ≥ 0"));
            }
        }
        if !(self.min_fit_share >= 0.0 && self.min_fit_share <= 1.0) {
            return bad(format!(
                "teleseism.min_fit_share {} must be in [0, 1]",
                self.min_fit_share
            ));
        }
        if !(self.min_share > 0.0 && self.min_share <= 1.0) {
            return bad(format!(
                "teleseism.min_share {} must be in (0, 1]",
                self.min_share
            ));
        }
        Ok(())
    }
}

/// A distant earthquake the sentinel found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TeleDetection {
    /// 1, 2, … in the order found (per monitor).
    pub id: u64,
    /// Origin time, epoch s.
    pub origin_time: Epoch,
    /// Epicentre latitude, degrees.
    pub lat: f64,
    /// Epicentre longitude, degrees.
    pub lon: f64,
    /// Depth, km (the grid search's node; poorly resolved by P alone).
    pub depth_km: f64,
    /// RMS of the fitting P, s.
    pub rms_s: f64,
    /// Stations whose P fit (`NET.STA`): the distant ones, and the
    /// network's once their P joined the fit ([`TeleConfig::attach_s`]).
    pub stations: Vec<String>,
    /// Epicentral distance to the centre of the association grid, km.
    pub distance_km: f64,
    /// Predicted P at the grid's centre, epoch s.
    pub p_at_network: Option<Epoch>,
    /// Predicted S at the grid's centre, epoch s.
    pub s_at_network: Option<Epoch>,
    /// Monitor time it was found.
    pub detected_at: Epoch,
    /// Monitor time its surface waves have passed the network's far edge
    /// (plus [`TeleConfig::margin_s`]): screening ends, it is dropped.
    pub active_until: Epoch,
}

impl TeleDetection {
    /// Stations whose P fit.
    pub fn n_stations(&self) -> usize {
        self.stations.len()
    }

    /// One line for the logs.
    pub fn summary(&self) -> String {
        format!(
            "teleseism #{}: {} {:.2}N {:.2}E {:.0} km, {:.0} km from the network, \
             {} stations, RMS {:.2} s; P at the network {}",
            self.id,
            qn_core::time::format_iso(self.origin_time),
            self.lat,
            self.lon,
            self.depth_km,
            self.distance_km,
            self.n_stations(),
            self.rms_s,
            self.p_at_network
                .map_or_else(|| "-".to_string(), qn_core::time::format_iso),
        )
    }
}

/// A local candidate the associator accepted that was a teleseism's phases.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TeleRejection {
    /// The [`TeleDetection::id`] its picks matched.
    pub detection: u64,
    /// The candidate's origin time, epoch s.
    pub origin_time: Epoch,
    /// Its latitude, degrees.
    pub lat: f64,
    /// Its longitude, degrees.
    pub lon: f64,
    /// Its depth, km.
    pub depth_km: f64,
    /// Its picks.
    pub n_picks: usize,
    /// Those that matched the teleseism's P or S.
    pub matched: usize,
}

impl TeleRejection {
    /// One line for the logs.
    pub fn summary(&self) -> String {
        format!(
            "candidate {} {:.3}N {:.3}E {:.1} km not an event: {} of {} picks are \
             teleseism #{}'s P or S",
            qn_core::time::format_iso(self.origin_time),
            self.lat,
            self.lon,
            self.depth_km,
            self.matched,
            self.n_picks,
            self.detection,
        )
    }
}

/// The association grid's box and reach.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Area {
    pub lat_min: f64,
    pub lat_max: f64,
    pub lon_min: f64,
    pub lon_max: f64,
    /// Stations (and sources) farther than this from the box are out of the
    /// associator's reach, km.
    pub reach_km: f64,
}

impl Area {
    /// The box of `locate`'s association grid and the likelihood's reach.
    pub fn of(locate: &crate::workflow::AutoLocateConfig) -> Self {
        let c = locate.assoc.effective();
        Self {
            lat_min: c.lat_min.min(c.lat_max),
            lat_max: c.lat_min.max(c.lat_max),
            lon_min: c.lon_min.min(c.lon_max),
            lon_max: c.lon_min.max(c.lon_max),
            reach_km: locate.likelihood.max_r_km,
        }
    }

    pub fn centre(&self) -> (f64, f64) {
        (
            0.5 * (self.lat_min + self.lat_max),
            0.5 * (self.lon_min + self.lon_max),
        )
    }

    /// Distance from (`lat`, `lon`) to the nearest point of the box, km (0
    /// inside).
    pub fn distance_km(&self, lat: f64, lon: f64) -> f64 {
        let (_, clon) = self.centre();
        let lon = clon + qn_core::geo::normalize_lon(lon - clon);
        let la = lat.clamp(self.lat_min, self.lat_max);
        let lo = lon.clamp(self.lon_min, self.lon_max);
        qn_core::geo::distance_km(lat, lon, la, lo)
    }

    /// Distance from (`lat`, `lon`) to the farthest corner of the box, km.
    pub fn farthest_km(&self, lat: f64, lon: f64) -> f64 {
        [
            (self.lat_min, self.lon_min),
            (self.lat_min, self.lon_max),
            (self.lat_max, self.lon_min),
            (self.lat_max, self.lon_max),
        ]
        .iter()
        .map(|&(a, b)| qn_core::geo::distance_km(lat, lon, a, b))
        .fold(0.0, f64::max)
    }
}

/// A P pick on a distant station.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FarPick {
    pub station: StationId,
    pub lat: f64,
    pub lon: f64,
    pub time: Epoch,
}

/// The grid search's best source.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TeleFit {
    pub origin_time: Epoch,
    pub lat: f64,
    pub lon: f64,
    pub depth_km: f64,
    /// RMS of the inlier stations' residuals about `origin_time`, s.
    pub rms_s: f64,
    /// Stations with a P within [`TeleConfig::inlier_s`].
    pub stations: Vec<StationId>,
}

impl TeleFit {
    /// Enough fitting stations (at least [`TeleConfig::min_stations`], and
    /// at least [`TeleConfig::min_fit_share`] of the `searched` picks) with
    /// an RMS within [`TeleConfig::max_rms_s`].
    pub fn passes(&self, searched: usize, cfg: &TeleConfig) -> bool {
        let n = self.stations.len();
        n >= cfg.min_stations
            && n as f64 >= cfg.min_fit_share * searched as f64
            && self.rms_s <= cfg.max_rms_s
    }
}

/// Earth's flattening (WGS84), for geocentric latitudes.
const FLATTENING: f64 = 1.0 / 298.257_223_563;

/// Unit vector of a geographic position, on the geocentric sphere.
fn unit(lat: f64, lon: f64) -> [f64; 3] {
    let g = ((1.0 - FLATTENING).powi(2) * lat.to_radians().tan()).atan();
    let lo = lon.to_radians();
    [g.cos() * lo.cos(), g.cos() * lo.sin(), g.sin()]
}

fn arc_deg(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    dot.clamp(-1.0, 1.0).acos().to_degrees()
}

/// Geocentric distance in degrees between two geographic positions.
fn delta_deg(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    arc_deg(&unit(lat1, lon1), &unit(lat2, lon2))
}

/// One trial source's misfit.
struct Trial {
    misfit: f64,
    origin_time: Epoch,
    lat: f64,
    lon: f64,
    depth_km: f64,
}

/// The grid search over sources for `picks` (several per station allowed).
struct Search<'a> {
    table: &'a GlobalTravelTimes,
    picks: &'a [FarPick],
    units: Vec<[f64; 3]>,
    cap: f64,
    /// Each pick's distance from the epicentre being tried, degrees.
    arcs: Vec<f64>,
    scratch: Vec<f64>,
}

impl<'a> Search<'a> {
    fn new(table: &'a GlobalTravelTimes, picks: &'a [FarPick], cap: f64) -> Self {
        Self {
            table,
            picks,
            units: picks.iter().map(|p| unit(p.lat, p.lon)).collect(),
            cap,
            arcs: Vec::with_capacity(picks.len()),
            scratch: Vec::with_capacity(picks.len()),
        }
    }

    /// Offers `keep` a trial at (`lat`, `lon`) for each of `depths`, in
    /// their order.
    fn trials(&mut self, lat: f64, lon: f64, depths: &[f64], mut keep: impl FnMut(Trial)) {
        let u = unit(lat, lon);
        self.arcs.clear();
        self.arcs
            .extend(self.units.iter().map(|su| arc_deg(&u, su)));
        for &depth_km in depths {
            let (misfit, origin_time) = self.misfit(depth_km);
            keep(Trial {
                misfit,
                origin_time,
                lat,
                lon,
                depth_km,
            });
        }
    }

    /// The L1 misfit (residuals about their median, capped; a station out
    /// of the table's range counts as the cap) and the origin time of a
    /// source `depth_km` deep, `arcs` away from the picks' stations.
    fn misfit(&mut self, depth_km: f64) -> (f64, Epoch) {
        self.scratch.clear();
        let mut missing = 0usize;
        for (p, &arc) in self.picks.iter().zip(&self.arcs) {
            match self.table.p(arc, depth_km) {
                Some(tt) => self.scratch.push(p.time - tt),
                None => missing += 1,
            }
        }
        if self.scratch.is_empty() {
            return (f64::INFINITY, f64::NAN);
        }
        self.scratch.sort_by(f64::total_cmp);
        let t0 = self.scratch[self.scratch.len() / 2];
        let misfit = self
            .scratch
            .iter()
            .map(|r| (r - t0).abs().min(self.cap))
            .sum::<f64>()
            + missing as f64 * self.cap;
        (misfit, t0)
    }

    /// The best trial on a lat/lon grid of `step` degrees within `half`
    /// degrees of (`lat`, `lon`), over `depths`.
    fn around(&mut self, lat: f64, lon: f64, half: f64, step: f64, depths: &[f64]) -> Trial {
        let n = (half / step).round() as i64;
        let mut best: Option<Trial> = None;
        for i in -n..=n {
            let la = (lat + i as f64 * step).clamp(-90.0, 90.0);
            for j in -n..=n {
                let lo = qn_core::geo::normalize_lon(lon + j as f64 * step);
                self.trials(la, lo, depths, |t| {
                    if best.as_ref().is_none_or(|b| t.misfit < b.misfit) {
                        best = Some(t);
                    }
                });
            }
        }
        best.expect("a grid of at least one node")
    }
}

/// Depths of the global coarse pass, km.
const COARSE_DEPTHS: &[f64] = &[10.0, 35.0, 100.0, 200.0, 400.0, 600.0];
/// Coarse grid step, degrees.
const COARSE_STEP: f64 = 2.0;
/// Coarse minima refined, at least this far apart (degrees).
const SEEDS: usize = 6;
const SEED_SPACING_DEG: f64 = 6.0;

/// The table's depth nodes within `k` nodes of `z`.
fn depths_near(table: &GlobalTravelTimes, z: f64, k: usize) -> Vec<f64> {
    let d = table.depths_km();
    let i = d
        .iter()
        .enumerate()
        .min_by(|a, b| (a.1 - z).abs().total_cmp(&(b.1 - z).abs()))
        .map_or(0, |(i, _)| i);
    d[i.saturating_sub(k)..(i + k + 1).min(d.len())].to_vec()
}

/// The trials to refine, best first: each the least misfit (the first of
/// equals) more than [`SEED_SPACING_DEG`] from those before it.
fn seeds(coarse: &[Trial]) -> Vec<&Trial> {
    let mut seeds: Vec<&Trial> = Vec::new();
    while seeds.len() < SEEDS {
        let mut next: Option<&Trial> = None;
        for t in coarse {
            if next.is_none_or(|b| t.misfit < b.misfit)
                && seeds
                    .iter()
                    .all(|s| delta_deg(s.lat, s.lon, t.lat, t.lon) > SEED_SPACING_DEG)
            {
                next = Some(t);
            }
        }
        let Some(t) = next else { break };
        seeds.push(t);
    }
    seeds
}

/// Grid-searches a source for distant P `picks`: the globe at 2° over six
/// depths, then the best minima (at least 6° apart) at 0.5° over every
/// depth node of the table, 0.1° and 0.02°. `None` with fewer than
/// `cfg.min_stations` stations.
pub(crate) fn locate(
    table: &GlobalTravelTimes,
    picks: &[FarPick],
    cfg: &TeleConfig,
) -> Option<TeleFit> {
    let stations: HashSet<&StationId> = picks.iter().map(|p| &p.station).collect();
    if stations.len() < cfg.min_stations {
        return None;
    }
    let mut search = Search::new(table, picks, cfg.cap_s);
    let mut coarse = Vec::new();
    let rows = (180.0 / COARSE_STEP) as i64;
    let cols = (360.0 / COARSE_STEP) as i64;
    for i in 0..=rows {
        let lat = (-90.0 + i as f64 * COARSE_STEP).clamp(-88.0, 88.0);
        for j in 0..cols {
            let lon = -180.0 + j as f64 * COARSE_STEP;
            search.trials(lat, lon, COARSE_DEPTHS, |t| {
                if t.misfit.is_finite() {
                    coarse.push(t);
                }
            });
        }
    }
    let all_depths = table.depths_km().to_vec();
    let mut best: Option<Trial> = None;
    for seed in seeds(&coarse) {
        let a = search.around(seed.lat, seed.lon, 3.0, 0.5, &all_depths);
        let b = search.around(a.lat, a.lon, 0.6, 0.1, &depths_near(table, a.depth_km, 2));
        let c = search.around(b.lat, b.lon, 0.12, 0.02, &depths_near(table, b.depth_km, 1));
        if best.as_ref().is_none_or(|x| c.misfit < x.misfit) {
            best = Some(c);
        }
    }
    let best = best?;
    // Each station's pick closest to the L1 origin time; those within the
    // inlier tolerance are the fit's stations.
    let mut chosen: Vec<(usize, f64)> = Vec::new();
    for (i, p) in picks.iter().enumerate() {
        let Some(tt) = table.p(delta_deg(best.lat, best.lon, p.lat, p.lon), best.depth_km) else {
            continue;
        };
        let r = p.time - tt - best.origin_time;
        match chosen
            .iter_mut()
            .find(|(j, _)| picks[*j].station == p.station)
        {
            Some(prev) => {
                if r.abs() < prev.1.abs() {
                    *prev = (i, r);
                }
            }
            None => chosen.push((i, r)),
        }
    }
    chosen.retain(|(_, r)| r.abs() <= cfg.inlier_s);
    if chosen.is_empty() {
        return None;
    }
    // Least squares on the inliers about the L1 source: their mean residual
    // is the origin time, their spread about it the RMS.
    let inliers: Vec<FarPick> = chosen.iter().map(|(i, _)| picks[*i].clone()).collect();
    let units: Vec<[f64; 3]> = inliers.iter().map(|p| unit(p.lat, p.lon)).collect();
    let arcs = |lat: f64, lon: f64| -> Vec<f64> {
        let u = unit(lat, lon);
        units.iter().map(|su| arc_deg(&u, su)).collect()
    };
    let l2 = |arcs: &[f64], z: f64| -> Option<(f64, f64)> {
        let r: Vec<f64> = inliers
            .iter()
            .zip(arcs)
            .map(|(p, &arc)| table.p(arc, z).map(|tt| p.time - tt))
            .collect::<Option<_>>()?;
        let n = r.len() as f64;
        let t0 = r.iter().sum::<f64>() / n;
        let rms = (r.iter().map(|v| (v - t0).powi(2)).sum::<f64>() / n).sqrt();
        Some((t0, rms))
    };
    let mut fit = (best.lat, best.lon, best.depth_km);
    let (mut t0, mut rms) = l2(&arcs(fit.0, fit.1), fit.2)?;
    let n = 15i64;
    let mut nodes = Vec::new();
    for i in -n..=n {
        let la = (best.lat + i as f64 * 0.02).clamp(-90.0, 90.0);
        for j in -n..=n {
            let lo = qn_core::geo::normalize_lon(best.lon + j as f64 * 0.02);
            nodes.push((la, lo, arcs(la, lo)));
        }
    }
    for z in depths_near(table, best.depth_km, 2) {
        for (la, lo, arcs) in &nodes {
            if let Some((t, r)) = l2(arcs, z)
                && r < rms
            {
                (fit, t0, rms) = ((*la, *lo, z), t, r);
            }
        }
    }
    let mut stations: Vec<StationId> = inliers.into_iter().map(|p| p.station).collect();
    stations.sort();
    Some(TeleFit {
        origin_time: t0,
        lat: fit.0,
        lon: fit.1,
        depth_km: fit.2,
        rms_s: rms,
        stations,
    })
}

/// The predicted P and S arrival times of detection `d` at (`lat`, `lon`).
fn predicted(
    table: &GlobalTravelTimes,
    d: &TeleDetection,
    lat: f64,
    lon: f64,
) -> (Option<Epoch>, Option<Epoch>) {
    let delta = delta_deg(d.lat, d.lon, lat, lon);
    (
        table.p(delta, d.depth_km).map(|t| d.origin_time + t),
        table.s(delta, d.depth_km).map(|t| d.origin_time + t),
    )
}

/// The picks of `picks` that `fit` explains: one per fitting station, the
/// closest to its prediction.
fn fitted_picks(
    table: &GlobalTravelTimes,
    fit: &TeleFit,
    picks: &[FarPick],
    cfg: &TeleConfig,
) -> Vec<FarPick> {
    let mut out: Vec<(FarPick, f64)> = Vec::new();
    for p in picks.iter().filter(|p| fit.stations.contains(&p.station)) {
        let Some(tt) = table.p(delta_deg(fit.lat, fit.lon, p.lat, p.lon), fit.depth_km) else {
            continue;
        };
        let r = (p.time - tt - fit.origin_time).abs();
        if r > cfg.inlier_s {
            continue;
        }
        match out.iter_mut().find(|(q, _)| q.station == p.station) {
            Some(prev) if r < prev.1 => *prev = (p.clone(), r),
            Some(_) => {}
            None => out.push((p.clone(), r)),
        }
    }
    out.into_iter().map(|(p, _)| p).collect()
}

/// Sets `d`'s solution from `fit`: the source, its stations, the distance
/// and predicted P and S at the grid's centre, and its end — when the
/// surface waves (at [`TeleConfig::surface_km_s`]) have crossed to the
/// box's farthest corner, or a window after the S there if later, plus
/// [`TeleConfig::margin_s`].
fn apply_fit(
    d: &mut TeleDetection,
    fit: &TeleFit,
    table: &GlobalTravelTimes,
    area: &Area,
    window_s: f64,
    cfg: &TeleConfig,
) {
    let (clat, clon) = area.centre();
    d.origin_time = fit.origin_time;
    d.lat = fit.lat;
    d.lon = fit.lon;
    d.depth_km = fit.depth_km;
    d.rms_s = fit.rms_s;
    d.stations = fit.stations.iter().map(ToString::to_string).collect();
    d.distance_km = qn_core::geo::distance_km(fit.lat, fit.lon, clat, clon);
    (d.p_at_network, d.s_at_network) = predicted(table, d, clat, clon);
    let far_edge = area.farthest_km(fit.lat, fit.lon);
    let far_delta = (far_edge / 111.195).min(table.max_delta_deg());
    let s_far = table.s(far_delta, fit.depth_km).unwrap_or(0.0);
    let until = (far_edge / cfg.surface_km_s).max(s_far + window_s) + cfg.margin_s;
    d.active_until = fit.origin_time + until;
}

/// A pick marked as a teleseismic phase.
#[derive(Clone, Debug, PartialEq)]
struct Mark {
    station: StationId,
    phase: Phase,
    time: Epoch,
}

/// The sentinel's state (see the module docs).
#[derive(Clone, Debug, Default)]
pub(crate) struct Sentinel {
    table: Option<Arc<GlobalTravelTimes>>,
    next_id: u64,
    /// Active detections, oldest first.
    detections: Vec<TeleDetection>,
    /// Each detection's P picks (one per station; distant ones, and the
    /// network's once they joined), refitted when another station's P is
    /// attributed to it.
    fitted: Vec<Vec<FarPick>>,
    /// Each detection's network P picks already offered to its fit.
    tried: Vec<HashSet<(StationId, u64)>>,
    /// The unexplained distant P picks of the last search (a hash): the
    /// search runs again only when they change.
    last_key: Option<u64>,
    marks: Vec<Mark>,
    last_now: Option<Epoch>,
}

/// A new fit this close to an active detection (degrees, s) is the same
/// earthquake: merged into it.
const SAME_DEG: f64 = 10.0;
const SAME_S: f64 = 120.0;

impl Sentinel {
    pub fn set_table(&mut self, table: Option<Arc<GlobalTravelTimes>>) {
        self.table = table;
        self.last_key = None;
    }

    pub fn detections(&self) -> &[TeleDetection] {
        &self.detections
    }

    /// One cycle at `now`: drops ended detections (everything, when the
    /// clock went backwards) and marks older than `keep_s`, attributes
    /// distant P picks of `pool` that an active detection predicts within
    /// [`TeleConfig::inlier_s`] (refitting it with them), and searches the
    /// rest when they changed: a fit that passes is a new detection, or the
    /// same earthquake as an active one (within 10° and 120 s), merged.
    /// Returns the new detections' ids.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        now: Epoch,
        pool: &[Pick],
        stations: &StationIndex,
        area: &Area,
        window_s: f64,
        keep_s: f64,
        cfg: &TeleConfig,
    ) -> Vec<u64> {
        if self.last_now.is_some_and(|t| now < t) {
            self.detections.clear();
            self.fitted.clear();
            self.tried.clear();
            self.marks.clear();
            self.last_key = None;
        }
        self.last_now = Some(now);
        let mut k = 0;
        while k < self.detections.len() {
            if self.detections[k].active_until < now {
                self.detections.remove(k);
                self.fitted.remove(k);
                self.tried.remove(k);
            } else {
                k += 1;
            }
        }
        self.marks.retain(|m| m.time >= now - keep_s);
        let Some(table) = self.table.clone().filter(|_| cfg.enabled) else {
            return Vec::new();
        };
        let mut far: Vec<FarPick> = Vec::new();
        let n_det = self.detections.len();
        let mut grown = vec![false; n_det];
        let mut near: Vec<Vec<FarPick>> = vec![Vec::new(); n_det];
        let mut near_new = vec![false; n_det];
        for p in pool.iter().filter(|p| p.phase == Phase::P) {
            let station = p.nslc.station_id();
            let Some(st) = stations.get(&station) else {
                continue;
            };
            if !(st.lat.is_finite() && st.lon.is_finite()) {
                continue;
            }
            let pick = FarPick {
                station,
                lat: st.lat,
                lon: st.lon,
                time: p.time,
            };
            if area.distance_km(st.lat, st.lon) <= area.reach_km {
                // The network's P near a detection's prediction: offered to
                // its fit.
                for k in 0..n_det {
                    let close = predicted(&table, &self.detections[k], st.lat, st.lon)
                        .0
                        .is_some_and(|tp| (p.time - tp).abs() <= cfg.attach_s);
                    if close && !self.fitted[k].iter().any(|q| q.station == pick.station) {
                        near_new[k] |=
                            !self.tried[k].contains(&(pick.station.clone(), p.time.to_bits()));
                        near[k].push(pick.clone());
                    }
                }
                continue;
            }
            let explained = self.detections.iter().position(|d| {
                predicted(&table, d, st.lat, st.lon)
                    .0
                    .is_some_and(|tp| (p.time - tp).abs() <= cfg.inlier_s)
            });
            match explained {
                Some(k) => {
                    if !self.fitted[k].iter().any(|q| q.station == pick.station) {
                        self.fitted[k].push(pick);
                        grown[k] = true;
                    }
                }
                None => far.push(pick),
            }
        }
        for (k, grew) in grown.into_iter().enumerate() {
            if grew {
                self.refit(k, &table, area, window_s, cfg);
            }
        }
        for k in 0..n_det {
            if !near_new[k] {
                continue;
            }
            for p in &near[k] {
                self.tried[k].insert((p.station.clone(), p.time.to_bits()));
            }
            let mut trial = self.fitted[k].clone();
            trial.extend(near[k].iter().cloned());
            self.adopt_if_more(k, &trial, &table, area, window_s, cfg);
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for p in &far {
            p.station.hash(&mut hasher);
            p.time.to_bits().hash(&mut hasher);
        }
        let key = hasher.finish();
        if self.last_key == Some(key) {
            return Vec::new();
        }
        self.last_key = Some(key);
        // A first fit from a few stations on one side can predict the others
        // too far off to attribute them: refit each detection with them, and
        // keep the refit when it fits more stations.
        for k in 0..self.detections.len() {
            if far.is_empty() {
                break;
            }
            let mut trial = self.fitted[k].clone();
            trial.extend(far.iter().cloned());
            if self.adopt_if_more(k, &trial, &table, area, window_s, cfg) {
                let fitted = &self.fitted[k];
                far.retain(|p| !fitted.contains(p));
            }
        }
        let Some(fit) = locate(&table, &far, cfg) else {
            return Vec::new();
        };
        if !fit.passes(far.len(), cfg)
            || area.distance_km(fit.lat, fit.lon) <= area.reach_km
            || fit.origin_time > now
        {
            return Vec::new();
        }
        let picks = fitted_picks(&table, &fit, &far, cfg);
        if let Some(k) = self.detections.iter().position(|d| {
            delta_deg(d.lat, d.lon, fit.lat, fit.lon) < SAME_DEG
                && (d.origin_time - fit.origin_time).abs() < SAME_S
        }) {
            for p in picks {
                if !self.fitted[k].iter().any(|q| q.station == p.station) {
                    self.fitted[k].push(p);
                }
            }
            self.refit(k, &table, area, window_s, cfg);
            return Vec::new();
        }
        self.next_id += 1;
        let mut d = TeleDetection {
            id: self.next_id,
            origin_time: f64::NAN,
            lat: f64::NAN,
            lon: f64::NAN,
            depth_km: f64::NAN,
            rms_s: f64::NAN,
            stations: Vec::new(),
            distance_km: f64::NAN,
            p_at_network: None,
            s_at_network: None,
            detected_at: now,
            active_until: f64::NAN,
        };
        apply_fit(&mut d, &fit, &table, area, window_s, cfg);
        let id = d.id;
        self.detections.push(d);
        self.fitted.push(picks);
        self.tried.push(HashSet::new());
        vec![id]
    }

    /// Refits detection `k` with `trial` (its picks and others) and keeps
    /// the refit when it passes, fits more stations than now and stays
    /// beyond the reach. Whether it was kept.
    fn adopt_if_more(
        &mut self,
        k: usize,
        trial: &[FarPick],
        table: &GlobalTravelTimes,
        area: &Area,
        window_s: f64,
        cfg: &TeleConfig,
    ) -> bool {
        let Some(fit) = locate(table, trial, cfg).filter(|f| {
            f.passes(trial.len(), cfg)
                && f.stations.len() > self.fitted[k].len()
                && area.distance_km(f.lat, f.lon) > area.reach_km
        }) else {
            return false;
        };
        self.fitted[k] = fitted_picks(table, &fit, trial, cfg);
        apply_fit(&mut self.detections[k], &fit, table, area, window_s, cfg);
        true
    }

    /// Refits detection `k` with its picks; keeps the old solution (with
    /// the new stations listed) when the refit does not pass.
    fn refit(
        &mut self,
        k: usize,
        table: &GlobalTravelTimes,
        area: &Area,
        window_s: f64,
        cfg: &TeleConfig,
    ) {
        let picks = &self.fitted[k];
        match locate(table, picks, cfg).filter(|f| {
            f.passes(picks.len(), cfg) && area.distance_km(f.lat, f.lon) > area.reach_km
        }) {
            Some(fit) => apply_fit(&mut self.detections[k], &fit, table, area, window_s, cfg),
            None => {
                let d = &mut self.detections[k];
                for p in picks {
                    let code = p.station.to_string();
                    if !d.stations.contains(&code) {
                        d.stations.push(code);
                    }
                }
            }
        }
    }

    /// Whether `pick` was marked as a teleseismic phase (the same station
    /// and phase within `tol` s).
    pub fn is_marked(&self, pick: &Pick, tol: f64) -> bool {
        !self.marks.is_empty() && {
            let station = pick.nslc.station_id();
            self.marks.iter().any(|m| {
                m.phase == pick.phase && m.station == station && (m.time - pick.time).abs() <= tol
            })
        }
    }

    pub fn has_marks(&self) -> bool {
        !self.marks.is_empty()
    }

    /// Splits accepted local candidates into events and teleseismic phases
    /// (see the module docs), marking the matching picks of the latter.
    pub fn screen(
        &mut self,
        events: Vec<Event>,
        stations: &StationIndex,
        cfg: &TeleConfig,
    ) -> (Vec<Event>, Vec<TeleRejection>) {
        let Some(table) = self.table.clone().filter(|_| !self.detections.is_empty()) else {
            return (events, Vec::new());
        };
        let mut kept = Vec::new();
        let mut rejected = Vec::new();
        for e in events {
            let same_source = e.origin.as_ref().is_some_and(|o| {
                self.detections.iter().any(|d| {
                    qn_core::geo::distance_km(o.hypo.lat, o.hypo.lon, d.lat, d.lon)
                        <= cfg.same_source_km
                })
            });
            if same_source {
                kept.push(e);
                continue;
            }
            let mut best: Option<(u64, Vec<usize>)> = None;
            for d in &self.detections {
                let matched = matching_picks(&table, d, &e, stations, cfg);
                if best.as_ref().is_none_or(|b| matched.len() > b.1.len()) {
                    best = Some((d.id, matched));
                }
            }
            let Some((id, matched)) = best else {
                kept.push(e);
                continue;
            };
            let n = e.picks.len();
            if n == 0 || (matched.len() as f64) < cfg.min_share * n as f64 {
                kept.push(e);
                continue;
            }
            for &i in &matched {
                let p = &e.picks[i];
                self.marks.push(Mark {
                    station: p.nslc.station_id(),
                    phase: p.phase,
                    time: p.time,
                });
            }
            let (t, lat, lon, z) = e
                .origin
                .as_ref()
                .map_or((f64::NAN, f64::NAN, f64::NAN, f64::NAN), |o| {
                    (o.hypo.time, o.hypo.lat, o.hypo.lon, o.hypo.depth_km)
                });
            rejected.push(TeleRejection {
                detection: id,
                origin_time: t,
                lat,
                lon,
                depth_km: z,
                n_picks: n,
                matched: matched.len(),
            });
        }
        (kept, rejected)
    }
}

/// The indices of `event`'s picks (of either phase) within detection `d`'s
/// predicted P ± [`TeleConfig::p_tol_s`] or S ± [`TeleConfig::s_tol_s`]
/// at their stations (`table` the sentinel's travel times).
pub fn matching_picks(
    table: &GlobalTravelTimes,
    d: &TeleDetection,
    event: &Event,
    stations: &StationIndex,
    cfg: &TeleConfig,
) -> Vec<usize> {
    event
        .picks
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            stations.get(&p.nslc.station_id()).is_some_and(|st| {
                let (tp, ts) = predicted(table, d, st.lat, st.lon);
                tp.is_some_and(|t| (p.time - t).abs() <= cfg.p_tol_s)
                    || ts.is_some_and(|t| (p.time - t).abs() <= cfg.s_tol_s)
            })
        })
        .map(|(i, _)| i)
        .collect()
}

/// The plane wave through `event`'s first P per station (at least four
/// stations with coordinates in `stations`), suspect per `cfg` against the
/// event's location RMS.
pub fn plane_wave_of(
    event: &Event,
    stations: &StationIndex,
    cfg: &TeleConfig,
) -> Option<PlaneWave> {
    let mut first: Vec<(StationId, Epoch)> = Vec::new();
    for p in event.picks.iter().filter(|p| p.phase == Phase::P) {
        let id = p.nslc.station_id();
        match first.iter_mut().find(|(s, _)| *s == id) {
            Some((_, t)) => *t = t.min(p.time),
            None => first.push((id, p.time)),
        }
    }
    let pts: Vec<(f64, f64, f64)> = first
        .iter()
        .filter_map(|(id, t)| {
            let st = stations.get(id)?;
            (st.lat.is_finite() && st.lon.is_finite()).then_some((st.lat, st.lon, *t))
        })
        .collect();
    let (vapp, back_azimuth, rms) = plane_fit(&pts)?;
    let loc_rms = event.origin.as_ref().map_or(f64::NAN, |o| o.rms);
    let floor = if loc_rms.is_finite() {
        loc_rms.max(cfg.plane_rms_floor_s)
    } else {
        cfg.plane_rms_floor_s
    };
    Some(PlaneWave {
        apparent_velocity_km_s: vapp,
        back_azimuth_deg: back_azimuth,
        rms_s: rms,
        n_stations: pts.len(),
        suspect: vapp > cfg.plane_min_vapp_km_s && rms <= cfg.plane_rms_factor * floor,
    })
}

/// Least-squares plane wave `t = a + sx·x + sy·y` through (lat, lon, t),
/// stations projected on a plane tangent at their centroid: apparent
/// velocity (km/s, ∞ for a zero slowness), back azimuth (degrees, where
/// the wave comes from) and the RMS of the residuals (s). `None` for fewer
/// than four points or a degenerate (collinear) layout.
pub(crate) fn plane_fit(pts: &[(f64, f64, f64)]) -> Option<(f64, f64, f64)> {
    let n = pts.len();
    if n < 4 {
        return None;
    }
    let lat0 = pts.iter().map(|p| p.0).sum::<f64>() / n as f64;
    let lon0 = pts.iter().map(|p| p.1).sum::<f64>() / n as f64;
    let proj = qn_core::geo::LocalProjection::new(lat0, lon0);
    let t_ref = pts[0].2;
    let xy: Vec<(f64, f64, f64)> = pts
        .iter()
        .map(|&(la, lo, t)| {
            let (x, y) = proj.to_xy(la, lo);
            (x, y, t - t_ref)
        })
        .collect();
    let mut a = [[0.0f64; 3]; 3];
    let mut b = [0.0f64; 3];
    for &(x, y, t) in &xy {
        let r = [1.0, x, y];
        for i in 0..3 {
            for j in 0..3 {
                a[i][j] += r[i] * r[j];
            }
            b[i] += r[i] * t;
        }
    }
    let sol = solve3(a, b)?;
    let (sx, sy) = (sol[1], sol[2]);
    let s = sx.hypot(sy);
    let ss: f64 = xy
        .iter()
        .map(|&(x, y, t)| (t - (sol[0] + sx * x + sy * y)).powi(2))
        .sum();
    let rms = (ss / n as f64).sqrt();
    let vapp = if s > 0.0 { 1.0 / s } else { f64::INFINITY };
    let back_azimuth = (-sx).atan2(-sy).to_degrees().rem_euclid(360.0);
    Some((vapp, back_azimuth, rms))
}

/// Gauss–Jordan with partial pivoting; `None` when singular.
fn solve3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    let scale = a
        .iter()
        .flatten()
        .fold(0.0f64, |m, v| m.max(v.abs()))
        .max(f64::MIN_POSITIVE);
    for c in 0..3 {
        let piv = (c..3).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
        if a[piv][c].abs() < 1e-9 * scale {
            return None;
        }
        a.swap(c, piv);
        b.swap(c, piv);
        let prow = a[c];
        for r in 0..3 {
            if r != c {
                let f = a[r][c] / a[c][c];
                for (cell, &pv) in a[r].iter_mut().zip(prow.iter()) {
                    *cell -= f * pv;
                }
                b[r] -= f * b[c];
            }
        }
    }
    Some([b[0] / a[0][0], b[1] / a[1][1], b[2] / a[2][2]])
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{Hypocenter, Nslc, Origin, Station};

    fn table() -> Arc<GlobalTravelTimes> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/traveltime/global/iasp91.tt.gz"
        );
        Arc::new(GlobalTravelTimes::load(path).expect("bundled IASP91 table"))
    }

    /// The 2026-12-18 M 7.1 east of Hokkaido (USGS us7000u727).
    const SRC: (f64, f64, f64) = (44.0264, 147.6085, 79.7);
    const T0: Epoch = 1_797_598_485.853;

    /// Distant stations around the Sea of Japan and in China (beyond 900 km
    /// of the Taiwan grid box).
    fn far_stations() -> Vec<Station> {
        [
            ("S1", 35.7, 139.7),
            ("S2", 34.7, 135.5),
            ("S3", 33.6, 130.4),
            ("S4", 37.5, 127.0),
            ("S5", 43.1, 141.3),
            ("S6", 39.9, 116.4),
            ("S7", 48.5, 135.1),
        ]
        .iter()
        .map(|&(s, la, lo)| Station::new("XX", s, la, lo, 0.0))
        .collect()
    }

    /// A Taiwan-like network inside the grid box.
    fn local_stations() -> Vec<Station> {
        [
            ("L1", 24.0, 121.6),
            ("L2", 23.0, 121.2),
            ("L3", 25.0, 121.5),
            ("L4", 22.5, 120.6),
            ("L5", 24.5, 120.8),
            ("L6", 23.5, 120.5),
        ]
        .iter()
        .map(|&(s, la, lo)| Station::new("TW", s, la, lo, 0.0))
        .collect()
    }

    fn area() -> Area {
        Area::of(&crate::workflow::AutoLocateConfig::default())
    }

    fn pick(st: &Station, phase: Phase, time: Epoch) -> Pick {
        Pick::manual(Nslc::new(&st.id.net, &st.id.sta, "", "HHZ"), phase, time)
    }

    /// The IASP91 P (or S) of the source at `st`, plus `dt`.
    fn tele(t: &GlobalTravelTimes, st: &Station, phase: Phase, dt: f64) -> Epoch {
        let d = delta_deg(SRC.0, SRC.1, st.lat, st.lon);
        T0 + t.time(phase, d, SRC.2).unwrap() + dt
    }

    fn far_picks(t: &GlobalTravelTimes, stations: &[Station], noise: &[f64]) -> Vec<FarPick> {
        stations
            .iter()
            .zip(noise.iter().cycle())
            .map(|(st, dt)| FarPick {
                station: st.id.clone(),
                lat: st.lat,
                lon: st.lon,
                time: tele(t, st, Phase::P, *dt),
            })
            .collect()
    }

    #[test]
    fn config_defaults_validate_and_bad_values_do_not() {
        let c = TeleConfig::default();
        assert!(c.validate().is_ok());
        assert_eq!((c.min_stations, c.inlier_s, c.max_rms_s), (5, 6.0, 3.0));
        assert_eq!((c.p_tol_s, c.s_tol_s, c.min_share), (6.0, 10.0, 0.5));
        for bad in [
            TeleConfig {
                min_stations: 3,
                ..c.clone()
            },
            TeleConfig {
                inlier_s: 0.0,
                ..c.clone()
            },
            TeleConfig {
                surface_km_s: f64::NAN,
                ..c.clone()
            },
            TeleConfig {
                margin_s: -1.0,
                ..c.clone()
            },
            TeleConfig {
                min_share: 1.5,
                ..c.clone()
            },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn area_distances() {
        let a = area();
        assert_eq!(a.distance_km(24.0, 121.0), 0.0);
        // Due north of the box's top edge, 1° of latitude.
        let d = a.distance_km(a.lat_max + 1.0, 0.5 * (a.lon_min + a.lon_max));
        assert!((d - 111.2).abs() < 0.5, "{d}");
        assert!(a.farthest_km(24.0, 121.0) > a.distance_km(30.0, 121.0));
        assert!(a.distance_km(SRC.0, SRC.1) > a.reach_km);
        assert!(a.reach_km == 900.0);
    }

    /// Exact distant P from a known source: the grid search finds it.
    /// With ±2 s errors and two wild picks, within 50 km and 2 s.
    #[test]
    fn grid_search_recovers_a_distant_source() {
        let t = table();
        let cfg = TeleConfig::default();
        let st = far_stations();
        for noise in [vec![0.0], vec![1.5, -2.0, 0.5, 2.0, -1.0, -0.5, 1.0]] {
            let mut picks = far_picks(&t, &st, &noise);
            if noise.len() > 1 {
                // Two picks of noise, one on a station that has its P.
                picks.push(FarPick {
                    time: T0 - 200.0,
                    ..picks[0].clone()
                });
                picks.push(FarPick {
                    time: T0 + 900.0,
                    ..picks[3].clone()
                });
            }
            let fit = locate(&t, &picks, &cfg).expect("a source");
            let dh = qn_core::geo::distance_km(fit.lat, fit.lon, SRC.0, SRC.1);
            let dt = fit.origin_time - T0;
            eprintln!(
                "fit {:.2}N {:.2}E {:.0} km, Δh {dh:.1} km Δt {dt:.2} s, rms {:.2}, {} stations",
                fit.lat,
                fit.lon,
                fit.depth_km,
                fit.rms_s,
                fit.stations.len()
            );
            assert!(dh < 50.0 && dt.abs() < 2.0, "{fit:?}");
            assert_eq!(fit.stations.len(), 7);
            assert!(fit.rms_s <= if noise.len() > 1 { 2.0 } else { 0.2 });
        }
    }

    /// Random numbers in 0–1.
    fn random(seed: u64) -> impl FnMut() -> f64 {
        let mut state = seed;
        move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as f64 / (1u64 << 31) as f64
        }
    }

    /// The located source, to the bit, for stations and sources anywhere,
    /// several picks per station, wild picks, picks at whole seconds, and
    /// stations out of the P's reach: the fits of 2026-12-24, whose search
    /// timed every trial on its own and sorted all of them. The last bits
    /// of `sin` and `cos` are the platform's.
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn located_sources_are_pinned_to_the_bit() {
        let t = table();
        let mut rnd = random(7);
        let mut got = Vec::new();
        for round in 0..10 {
            let src = (170.0 * rnd() - 85.0, 360.0 * rnd() - 180.0, 600.0 * rnd());
            let spread = [20.0, 60.0, 180.0][round % 3];
            let mut picks = Vec::new();
            for k in 0..5 + (12.0 * rnd()) as usize {
                let lat = (src.0 + 30.0 + spread * (rnd() - 0.5)).clamp(-89.0, 89.0);
                let lon = qn_core::geo::normalize_lon(src.1 + 2.0 * spread * (rnd() - 0.5));
                let tt = t.p(delta_deg(src.0, src.1, lat, lon), src.2);
                for _ in 0..1 + (1.4 * rnd()) as usize {
                    let wild = rnd() < 0.2;
                    let dt = if wild {
                        600.0 * rnd()
                    } else {
                        3.0 * rnd() - 1.5
                    };
                    let time = T0 + tt.unwrap_or(700.0) + dt;
                    picks.push(FarPick {
                        station: StationId::parse(&format!("XX.R{k}")).unwrap(),
                        lat,
                        lon,
                        time: if round % 4 == 3 { time.round() } else { time },
                    });
                }
            }
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for byte in format!("{:?}", locate(&t, &picks, &TeleConfig::default())).bytes() {
                h = (h ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
            }
            got.push(h);
        }
        assert_eq!(
            got,
            [
                0xa574_dbfa_2e20_e176,
                0x314e_3681_e2c7_93f2,
                0x6215_33e0_81b5_9ba5,
                0x9aea_e275_1385_e401,
                0xf2e4_9d11_31ee_0a71,
                0x9b2b_bc4a_4567_390a,
                0x73aa_9f27_2f5f_2881,
                0x125f_18d1_f7ff_f00d,
                0x0fe1_b5b9_2c06_7ea9,
                0x1c96_ea99_662b_68e4,
            ],
            "{got:#018x?}"
        );
    }

    /// The seeds are those of going through the trials sorted by misfit,
    /// equal misfits in their order.
    #[test]
    fn seeds_equal_going_through_the_sorted_trials() {
        let mut rnd = random(11);
        for round in 0..200 {
            let trials: Vec<Trial> = (0..round)
                .map(|_| Trial {
                    misfit: (20.0 * rnd()).floor(),
                    origin_time: 0.0,
                    lat: (30.0 * rnd()).floor(),
                    lon: (20.0 * rnd()).floor(),
                    depth_km: 10.0,
                })
                .collect();
            let mut sorted: Vec<&Trial> = trials.iter().collect();
            sorted.sort_by(|a, b| a.misfit.total_cmp(&b.misfit));
            let mut want: Vec<&Trial> = Vec::new();
            for t in sorted {
                if want.len() < SEEDS
                    && want
                        .iter()
                        .all(|s| delta_deg(s.lat, s.lon, t.lat, t.lon) > SEED_SPACING_DEG)
                {
                    want.push(t);
                }
            }
            let got = seeds(&trials);
            assert_eq!(got.len(), want.len());
            assert!(got.iter().zip(&want).all(|(a, b)| std::ptr::eq(*a, *b)));
        }
    }

    #[test]
    fn grid_search_needs_min_stations() {
        let t = table();
        let st = far_stations();
        let picks = far_picks(&t, &st[..4], &[0.0]);
        assert!(locate(&t, &picks, &TeleConfig::default()).is_none());
        // Two picks on one station count once.
        let mut picks = far_picks(&t, &st[..4], &[0.0]);
        picks.push(FarPick {
            time: picks[0].time + 30.0,
            ..picks[0].clone()
        });
        assert!(locate(&t, &picks, &TeleConfig::default()).is_none());
    }

    fn index() -> StationIndex {
        StationIndex::new(far_stations().into_iter().chain(local_stations()))
    }

    fn far_pool(t: &GlobalTravelTimes, n: usize) -> Vec<Pick> {
        let mut pool: Vec<Pick> = far_stations()[..n]
            .iter()
            .map(|st| pick(st, Phase::P, tele(t, st, Phase::P, 0.0)))
            .collect();
        pool.sort_by(|a, b| a.time.total_cmp(&b.time));
        pool
    }

    #[test]
    fn sentinel_detects_attributes_caches_and_expires() {
        let t = table();
        let cfg = TeleConfig::default();
        let idx = index();
        let a = area();
        let mut s = Sentinel::default();
        let now = T0 + 400.0;
        // No table: off.
        assert!(
            s.update(now, &far_pool(&t, 7), &idx, &a, 300.0, 600.0, &cfg)
                .is_empty()
        );
        s.set_table(Some(t.clone()));
        // Four distant stations: not enough.
        assert!(
            s.update(now, &far_pool(&t, 4), &idx, &a, 300.0, 600.0, &cfg)
                .is_empty()
        );
        let new = s.update(now, &far_pool(&t, 5), &idx, &a, 300.0, 600.0, &cfg);
        assert_eq!(new, vec![1]);
        let d = s.detections()[0].clone();
        // The same picks again: not searched again.
        assert!(
            s.update(now + 15.0, &far_pool(&t, 5), &idx, &a, 300.0, 600.0, &cfg)
                .is_empty()
        );
        assert_eq!(s.detections(), std::slice::from_ref(&d));
        eprintln!("{}", d.summary());
        assert_eq!(d.n_stations(), 5);
        assert!(qn_core::geo::distance_km(d.lat, d.lon, SRC.0, SRC.1) < 50.0);
        assert!((d.origin_time - T0).abs() < 2.0);
        assert!((d.distance_km - 3270.0).abs() < 30.0, "{}", d.distance_km);
        let tp = d.p_at_network.unwrap() - T0;
        assert!(tp > 330.0 && tp < 400.0, "{tp}");
        assert!(d.s_at_network.unwrap() > d.p_at_network.unwrap());
        // Surface waves at 2.8 km/s across ~3500 km, plus the margin.
        let until = d.active_until - T0;
        assert!(until > 1200.0 && until < 1700.0, "{until}");
        // More picks of the same event: attributed and refitted, no new
        // detection.
        assert!(
            s.update(now + 30.0, &far_pool(&t, 7), &idx, &a, 300.0, 600.0, &cfg)
                .is_empty()
        );
        assert_eq!(s.detections().len(), 1);
        let e = &s.detections()[0];
        assert_eq!((e.id, e.n_stations(), e.detected_at), (1, 7, now));
        assert!(qn_core::geo::distance_km(e.lat, e.lon, SRC.0, SRC.1) < 20.0);
        // The network's P within 20 s of the prediction join the fit (one
        // 25 s off does not); a pick never offered twice.
        let local = local_stations();
        let mut pool = far_pool(&t, 7);
        pool.extend(
            local
                .iter()
                .zip([0.5, -1.0, 1.5, 25.0, 0.0, -0.5])
                .map(|(st, dt)| pick(st, Phase::P, tele(&t, st, Phase::P, dt))),
        );
        pool.sort_by(|a, b| a.time.total_cmp(&b.time));
        assert!(
            s.update(now + 60.0, &pool, &idx, &a, 300.0, 600.0, &cfg)
                .is_empty()
        );
        let e = s.detections()[0].clone();
        assert_eq!(e.n_stations(), 12, "{e:?}");
        assert!(!e.stations.contains(&"TW.L4".to_string()));
        assert!(qn_core::geo::distance_km(e.lat, e.lon, SRC.0, SRC.1) < 20.0);
        s.update(now + 75.0, &pool, &idx, &a, 300.0, 600.0, &cfg);
        assert_eq!(s.detections(), std::slice::from_ref(&e));
        // Ends after its surface waves.
        s.update(d.active_until + 1.0, &[], &idx, &a, 300.0, 600.0, &cfg);
        assert!(s.detections().is_empty());
        // Time going backwards resets.
        let mut s2 = Sentinel::default();
        s2.set_table(Some(t.clone()));
        s2.update(now, &far_pool(&t, 7), &idx, &a, 300.0, 600.0, &cfg);
        assert_eq!(s2.detections().len(), 1);
        s2.update(now - 100.0, &[], &idx, &a, 300.0, 600.0, &cfg);
        assert!(s2.detections().is_empty());
    }

    #[test]
    fn sentinel_rejects_bad_fits_and_sources_within_reach() {
        let t = table();
        let cfg = TeleConfig::default();
        let idx = index();
        let a = area();
        let mut s = Sentinel::default();
        s.set_table(Some(t.clone()));
        // Ten picks of noise over ten minutes on the seven stations: no
        // detection (they could fit five stations by chance, but not 60 %
        // of them).
        let st = far_stations();
        let mut pool: Vec<Pick> = [
            (0, 12.0),
            (1, 431.0),
            (2, 77.0),
            (3, 250.0),
            (4, 333.0),
            (5, 590.0),
            (6, 140.0),
            (0, 505.0),
            (3, 41.0),
            (5, 288.0),
        ]
        .iter()
        .map(|&(k, dt)| pick(&st[k], Phase::P, T0 + dt))
        .collect();
        pool.sort_by(|a, b| a.time.total_cmp(&b.time));
        assert!(
            s.update(T0 + 600.0, &pool, &idx, &a, 300.0, 600.0, &cfg)
                .is_empty()
        );
        // A source inside the reach (off north-eastern Taiwan) seen by the
        // distant stations: the associator's, not a teleseism.
        let (la, lo, z, t0) = (25.5, 123.0, 30.0, T0);
        let mut pool: Vec<Pick> = st
            .iter()
            .map(|st| {
                let d = delta_deg(la, lo, st.lat, st.lon);
                pick(st, Phase::P, t0 + t.p(d, z).unwrap())
            })
            .collect();
        pool.sort_by(|a, b| a.time.total_cmp(&b.time));
        assert!(
            s.update(T0 + 400.0, &pool, &idx, &a, 300.0, 600.0, &cfg)
                .is_empty()
        );
        // Local stations' picks never feed the search.
        let local: Vec<Pick> = local_stations()
            .iter()
            .map(|st| pick(st, Phase::P, tele(&t, st, Phase::P, 0.0)))
            .collect();
        assert!(
            s.update(T0 + 500.0, &local, &idx, &a, 300.0, 600.0, &cfg)
                .is_empty()
        );
    }

    fn event(picks: Vec<Pick>, rms: f64) -> Event {
        Event {
            picks,
            origin: Some(Origin {
                hypo: Hypocenter {
                    time: T0 + 350.0,
                    lat: 24.5,
                    lon: 121.7,
                    depth_km: 185.0,
                },
                rms,
                ..Origin::default()
            }),
            ..Event::default()
        }
    }

    #[test]
    fn screening_rejects_the_teleseisms_phases_and_keeps_a_local_event() {
        let t = table();
        let cfg = TeleConfig::default();
        let idx = index();
        let mut s = Sentinel::default();
        s.set_table(Some(t.clone()));
        s.update(
            T0 + 400.0,
            &far_pool(&t, 7),
            &idx,
            &area(),
            300.0,
            600.0,
            &cfg,
        );
        assert_eq!(s.detections().len(), 1);
        let local = local_stations();
        // The teleseism's P at five local stations (within 3 s) and one
        // unrelated pick: rejected, the five marked.
        let mut picks: Vec<Pick> = local[..5]
            .iter()
            .zip([0.5, -1.0, 2.0, -3.0, 1.0])
            .map(|(st, dt)| pick(st, Phase::P, tele(&t, st, Phase::P, dt)))
            .collect();
        picks.push(pick(&local[5], Phase::P, T0 + 100.0));
        let ghost = event(picks.clone(), 0.2);
        // A local event a few minutes later: P and S off the predictions.
        let quake = T0 + 450.0;
        let real: Vec<Pick> = local
            .iter()
            .flat_map(|st| {
                let d = qn_core::geo::distance_km(23.8, 121.5, st.lat, st.lon);
                [
                    pick(st, Phase::P, quake + d / 6.0),
                    pick(st, Phase::S, quake + d / 3.5),
                ]
            })
            .collect();
        let real_event = event(real.clone(), 0.2);
        let (kept, why) = s.screen(vec![ghost, real_event.clone()], &idx, &cfg);
        assert_eq!(kept, vec![real_event]);
        assert_eq!(why.len(), 1);
        assert_eq!(
            (why[0].detection, why[0].n_picks, why[0].matched),
            (1, 6, 5)
        );
        eprintln!("{}", why[0].summary());
        for p in &picks[..5] {
            assert!(s.is_marked(p, 0.5));
        }
        assert!(!s.is_marked(&picks[5], 0.5));
        assert!(real.iter().all(|p| !s.is_marked(p, 0.5)));
        // Fewer than half matching: kept.
        let half: Vec<Pick> = picks[..2]
            .iter()
            .cloned()
            .chain(real[..3].iter().cloned())
            .collect();
        let (kept, why) = s.screen(vec![event(half, 0.2)], &idx, &cfg);
        assert_eq!((kept.len(), why.len()), (1, 0));
        // The teleseism's S matches within 10 s.
        let s_picks: Vec<Pick> = local
            .iter()
            .map(|st| pick(st, Phase::S, tele(&t, st, Phase::S, 8.0)))
            .collect();
        let (kept, why) = s.screen(vec![event(s_picks, 0.2)], &idx, &cfg);
        assert_eq!((kept.len(), why.len()), (0, 1));
        // The same picks in an event located near the detection's source
        // (the out-of-network association's): that earthquake, kept;
        // beyond `same_source_km` of it, screened.
        let d = s.detections()[0].clone();
        let mut at_source = event(picks.clone(), 0.2);
        if let Some(o) = at_source.origin.as_mut() {
            o.hypo.lat = d.lat + 2.0;
            o.hypo.lon = d.lon;
        }
        let (kept, why) = s.screen(vec![at_source.clone()], &idx, &cfg);
        assert_eq!((kept.len(), why.len()), (1, 0));
        let narrow = TeleConfig {
            same_source_km: 100.0,
            ..cfg.clone()
        };
        let (kept, why) = s.screen(vec![at_source], &idx, &narrow);
        assert_eq!((kept.len(), why.len()), (0, 1));
        // No detection: nothing screened.
        let mut idle = Sentinel::default();
        idle.set_table(Some(t));
        let (kept, why) = idle.screen(vec![event(picks, 0.2)], &idx, &cfg);
        assert_eq!((kept.len(), why.len()), (1, 0));
    }

    #[test]
    fn plane_fit_is_exact_for_a_plane_wave() {
        // A front from the north-east (back azimuth 40°) at 12.5 km/s.
        let (vapp, from_deg) = (12.5f64, 40.0f64);
        let proj = qn_core::geo::LocalProjection::new(23.7, 121.0);
        let (sx, sy) = (
            -from_deg.to_radians().sin() / vapp,
            -from_deg.to_radians().cos() / vapp,
        );
        let pts: Vec<(f64, f64, f64)> = local_stations()
            .iter()
            .map(|s| {
                let (x, y) = proj.to_xy(s.lat, s.lon);
                (s.lat, s.lon, 100.0 + sx * x + sy * y)
            })
            .collect();
        let (v, b, rms) = plane_fit(&pts).unwrap();
        // The fit projects about the stations' centroid, not (23.7, 121.0):
        // the same plane to well under a percent.
        assert!((v - vapp).abs() < 0.05, "{v}");
        assert!((b - from_deg).abs() < 0.5, "{b}");
        assert!(rms < 0.01, "{rms}");
        assert!(plane_fit(&pts[..3]).is_none());
        // Collinear stations: no plane.
        let line: Vec<(f64, f64, f64)> = (0..5)
            .map(|i| (23.0 + 0.2 * i as f64, 121.0, i as f64))
            .collect();
        assert!(plane_fit(&line).is_none());
        // Everywhere at once: infinite apparent velocity.
        let flat: Vec<(f64, f64, f64)> = pts.iter().map(|p| (p.0, p.1, 5.0)).collect();
        assert_eq!(plane_fit(&flat).unwrap().0, f64::INFINITY);
    }

    #[test]
    fn plane_wave_flags_a_teleseismic_front_not_a_local_quake() {
        let t = table();
        let cfg = TeleConfig::default();
        let idx = index();
        let local = local_stations();
        // The teleseism's P across the network.
        let tele_p: Vec<Pick> = local
            .iter()
            .map(|st| pick(st, Phase::P, tele(&t, st, Phase::P, 0.0)))
            .collect();
        let pw = plane_wave_of(&event(tele_p.clone(), 0.05), &idx, &cfg).unwrap();
        eprintln!("teleseism: {pw:?}");
        assert!(pw.suspect && pw.apparent_velocity_km_s > 9.0 && pw.n_stations == 6);
        assert!((pw.back_azimuth_deg - 40.0).abs() < 10.0, "{pw:?}");
        // Fits much worse than the location: not suspect.
        let mut jitter = tele_p.clone();
        for (k, p) in jitter.iter_mut().enumerate() {
            p.time += if k % 2 == 0 { 2.0 } else { -2.0 };
        }
        let pw = plane_wave_of(&event(jitter, 0.1), &idx, &cfg).unwrap();
        assert!(!pw.suspect, "{pw:?}");
        // A shallow quake inside the network: a cone, not a plane (the
        // plane fits far worse than the location).
        let quake = T0;
        let cone = |la: f64, lo: f64, z: f64, v: f64| -> Vec<Pick> {
            local
                .iter()
                .map(|st| {
                    let d = qn_core::geo::distance_km(la, lo, st.lat, st.lon).hypot(z);
                    pick(st, Phase::P, quake + d / v)
                })
                .collect()
        };
        let pw = plane_wave_of(&event(cone(23.8, 121.2, 10.0, 6.0), 0.1), &idx, &cfg).unwrap();
        eprintln!("inside: {pw:?}");
        assert!(!pw.suspect && pw.rms_s > 1.0, "{pw:?}");
        // Offshore to the east: nearly plane, but slow.
        let pw = plane_wave_of(&event(cone(23.8, 123.0, 20.0, 6.5), 0.1), &idx, &cfg).unwrap();
        eprintln!("offshore: {pw:?}");
        assert!(!pw.suspect && pw.apparent_velocity_km_s < 9.0, "{pw:?}");
        assert!((pw.back_azimuth_deg - 90.0).abs() < 25.0, "{pw:?}");
        // Three stations: no plane; S picks do not count.
        let three: Vec<Pick> = local[..3]
            .iter()
            .map(|st| pick(st, Phase::P, T0))
            .chain(local[3..].iter().map(|st| pick(st, Phase::S, T0)))
            .collect();
        assert!(plane_wave_of(&event(three, 0.1), &idx, &cfg).is_none());
    }

    /// The 2026-12-18 replay's picks (`tests/fixtures/teleseism_20261218`,
    /// see its README) with the hypothetical P of the stations that missed
    /// it, cycle by cycle as the monitor's pool would hold them: the
    /// associator (TW-H14 1-D) accepts a ghost from the network's P; the
    /// sentinel detects the teleseism at 12:57:00 from the distant P, and no
    /// candidate it accepts survives the screening.
    #[test]
    fn nemuro_ghost_is_suppressed() {
        use crate::models::{ModelChoice, ModelRegistry};
        use crate::workflow::associate_and_judge;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let dir = root.join("tests/fixtures/teleseism_20261218");
        let rows = |name: &str| -> Vec<Vec<String>> {
            std::fs::read_to_string(dir.join(name))
                .unwrap()
                .lines()
                .filter(|l| !l.starts_with('#'))
                .skip(1)
                .map(|l| l.split(',').map(str::to_string).collect())
                .collect()
        };
        let idx = StationIndex::new(rows("stations.csv").iter().map(|r| {
            Station::new(
                &r[0],
                &r[1],
                r[2].parse().unwrap(),
                r[3].parse().unwrap(),
                0.0,
            )
        }));
        let time = |s: &str| qn_core::time::parse(s).unwrap();
        let picks: Vec<(Pick, Epoch)> = rows("picks.csv")
            .iter()
            .map(|r| {
                let phase = if r[4] == "P" { Phase::P } else { Phase::S };
                let mut p = Pick::manual(Nslc::new(&r[0], &r[1], &r[2], &r[3]), phase, time(&r[5]));
                p.source = qn_core::PickSource::Ml("auto".into());
                p.probability = Some(r[7].parse().unwrap());
                (p, time(&r[6]))
            })
            .collect();
        let h14 = qn_velocity::BundledModel::get("taiwan_h14_1d").expect("bundled");
        let model = ModelRegistry::new(root.join("../../assets/traveltime"))
            .resolve(&ModelChoice::new(h14))
            .unwrap();
        let cfg = crate::realtime::MonitorConfig::default();
        let tcfg = TeleConfig::default();
        let area = Area::of(&cfg.locate);
        let mut slot = None;
        let mut s = Sentinel::default();
        s.set_table(Some(table()));
        let (mut detected, mut ghosts, mut rejected) = (None, 0, 0);
        let mut now = time("2026-12-18T12:55:00Z");
        while now <= time("2026-12-18T13:06:00Z") {
            let mut pool: Vec<Pick> = picks
                .iter()
                .filter(|(p, seen)| *seen <= now && p.time >= now - 600.0)
                .map(|(p, _)| p.clone())
                .collect();
            pool.sort_by(|a, b| a.time.total_cmp(&b.time));
            if !s
                .update(now, &pool, &idx, &area, 300.0, 600.0, &tcfg)
                .is_empty()
            {
                detected = Some((now, s.detections()[0].clone()));
            }
            let win: Vec<Pick> = pool
                .iter()
                .filter(|p| p.time >= now - 300.0 && !s.is_marked(p, 0.5))
                .cloned()
                .collect();
            let (list, grid) =
                crate::realtime::cached_grid_for(&mut slot, &idx, &model, &cfg.locate).unwrap();
            let out =
                associate_and_judge(&win, &idx, &model, &cfg.locate, Some((list, grid)), None)
                    .unwrap();
            ghosts += out.events.len();
            let (kept, why) = s.screen(out.events, &idx, &tcfg);
            for r in &why {
                eprintln!("{} at {}", r.summary(), qn_core::time::format_iso(now));
            }
            assert!(kept.is_empty(), "{kept:#?}");
            rejected += why.len();
            now += 30.0;
        }
        let (at, d) = detected.expect("a detection");
        eprintln!("{} at {}", d.summary(), qn_core::time::format_iso(at));
        assert_eq!(at, time("2026-12-18T12:57:00Z"));
        assert!(qn_core::geo::distance_km(d.lat, d.lon, SRC.0, SRC.1) < 100.0);
        assert!((d.origin_time - time("2026-12-18T12:54:45.853Z")).abs() < 10.0);
        assert!(ghosts > 0 && rejected == ghosts, "{ghosts} {rejected}");
    }
}
