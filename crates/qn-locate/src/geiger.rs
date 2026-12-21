//! The multi-start robust Geiger locator: a line-by-line port of HypoGo's
//! `method/geiger` (`geiger.go`, `solve.go`) and the parts of its `locate`
//! framework that method uses (`input.go`, `problem.go`, `finalize.go`).

// The loops index several parallel per-observation arrays and 4×4 matrices
// exactly as the Go does, which keeps the port checkable line by line.
#![allow(clippy::needless_range_loop)]

use crate::config::LocateConfig;
use crate::observation::Observation;
use crate::quality::{quality_fit, quality_geometry, quality_overall};
use crate::{LocateError, METHOD};
use qn_core::geo;
use qn_core::traveltime::{Receiver, Source, TravelTimeModel};
use qn_core::{Arrival, DepthSource, Hypocenter, Origin, Phase};
use rayon::prelude::*;
use std::collections::HashMap;

/// A 4-vector in (east km, north km, depth km, origin time s) order.
type Vec4 = [f64; 4];
/// A 4×4 matrix in the same order.
pub type Mat4 = [[f64; 4]; 4];

/// A location with the details [`Origin`] has no room for.
#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    /// The solution in QuakeNeko's event model.
    pub origin: Origin,
    /// One-sigma covariance of (east km, north km, depth km, origin time s),
    /// scaled as HYPO71 scales ERH/ERZ; `None` when there were not more than
    /// four used phases or the normal matrix was singular. Row and column 2
    /// are zero for a fixed depth.
    pub covariance: Option<Mat4>,
    /// Unweighted RMS of the used residuals, s.
    pub rms_unweighted: f64,
    /// The truncated misfit that chose this solution among the trial starts.
    pub misfit: f64,
    /// How many trial starts were iterated.
    pub starts: usize,
}

/// Locates an event: [`locate_detailed`] without the details.
pub fn locate(
    model: &dyn TravelTimeModel,
    obs: &[Observation],
    start: Option<Hypocenter>,
    cfg: &LocateConfig,
) -> Result<Origin, LocateError> {
    locate_detailed(model, obs, start, cfg).map(|l| l.origin)
}

/// Locates an event from its arrival times with HypoGo's `geiger` method as
/// gdms-eq runs it.
///
/// `start` is the caller's starting hypocentre (its time is ignored); without
/// one the centroid of the stations with enabled observations is used at
/// `cfg.start_depth`. The result's arrivals are parallel to `obs`.
///
/// Errors: fewer than four usable observations, invalid coordinates /
/// weights / start / fixed depth, or no trial start reaching a solution with
/// at least four phases at three stations.
pub fn locate_detailed(
    model: &dyn TravelTimeModel,
    obs: &[Observation],
    start: Option<Hypocenter>,
    cfg: &LocateConfig,
) -> Result<Location, LocateError> {
    let cfg = cfg.effective();
    if obs.len() < 4 {
        let usable = obs
            .iter()
            .filter(|o| o.weight > 0.0 && o.time.is_finite())
            .count();
        return Err(LocateError::InsufficientData { usable, needed: 4 });
    }
    if let Some(fd) = cfg.fixed_depth
        && !fd.is_finite()
    {
        return Err(LocateError::InvalidInput(format!("fixed depth {fd}")));
    }
    if let Some(h) = start
        && !(h.lat.is_finite() && h.lon.is_finite() && h.depth_km.is_finite())
    {
        return Err(LocateError::InvalidInput(format!("start hypocentre {h:?}")));
    }
    let p = Problem::new(model, obs, cfg.fixed_depth)?;
    let usable = p.count_usable();
    if usable < 4 {
        return Err(LocateError::InsufficientData { usable, needed: 4 });
    }
    let starts = starts(&p, &cfg, start);
    let results: Vec<Option<Trial>> = if cfg.parallel {
        starts.par_iter().map(|s| solve(&p, &cfg, *s)).collect()
    } else {
        starts.iter().map(|s| solve(&p, &cfg, *s)).collect()
    };
    let mut best: Option<Trial> = None;
    for t in results.into_iter().flatten() {
        if t.ok && best.as_ref().is_none_or(|b| t.misfit < b.misfit) {
            best = Some(t);
        }
    }
    let best = best.ok_or(LocateError::NoSolution)?;
    Ok(finalize(&p, best, starts.len()))
}

// ---------------------------------------------------------------------------
// Problem: the observations prepared once (HypoGo locate.Input + Problem).

struct Problem<'a> {
    model: &'a dyn TravelTimeModel,
    obs: &'a [Observation],
    /// Distinct stations by receiver id, first observation's position.
    stations: Vec<&'a Receiver>,
    /// Per observation: index into `stations`.
    sta: Vec<usize>,
    /// Per observation: seconds after `ref_time` (NaN if the time is not finite).
    time: Vec<f64>,
    /// Per observation: a-priori weight (a zero weight reads as 1, unused).
    weight: Vec<f64>,
    /// Per observation: enabled (positive weight, finite time).
    used: Vec<bool>,
    ref_time: f64,
    fixed: Option<f64>,
}

impl<'a> Problem<'a> {
    fn new(
        model: &'a dyn TravelTimeModel,
        obs: &'a [Observation],
        fixed: Option<f64>,
    ) -> Result<Self, LocateError> {
        let ref_time = obs
            .iter()
            .map(|o| o.time)
            .filter(|t| t.is_finite())
            .fold(f64::INFINITY, f64::min);
        let n = obs.len();
        let mut p = Problem {
            model,
            obs,
            stations: Vec::new(),
            sta: Vec::with_capacity(n),
            time: Vec::with_capacity(n),
            weight: Vec::with_capacity(n),
            used: Vec::with_capacity(n),
            ref_time,
            fixed,
        };
        let mut by_id: HashMap<&str, usize> = HashMap::new();
        for (i, o) in obs.iter().enumerate() {
            let r = &o.receiver;
            if !(r.lat.is_finite() && r.lon.is_finite() && r.elev_km.is_finite())
                || r.lat.abs() > 90.0
            {
                return Err(LocateError::InvalidInput(format!(
                    "observation {i}: station {:?} has invalid coordinates",
                    r.id
                )));
            }
            if !(o.weight >= 0.0 && o.weight.is_finite()) {
                return Err(LocateError::InvalidInput(format!(
                    "observation {i}: weight {} is negative or not finite",
                    o.weight
                )));
            }
            let k = *by_id.entry(r.id.as_str()).or_insert_with(|| {
                p.stations.push(r);
                p.stations.len() - 1
            });
            p.sta.push(k);
            p.time.push(o.time - ref_time);
            p.weight.push(if o.weight == 0.0 { 1.0 } else { o.weight });
            p.used.push(o.weight > 0.0 && o.time.is_finite());
        }
        Ok(p)
    }

    fn n(&self) -> usize {
        self.obs.len()
    }

    fn is_s(&self, i: usize) -> bool {
        self.obs[i].phase == Phase::S
    }

    /// Number of usable observations.
    fn count_usable(&self) -> usize {
        self.used.iter().filter(|&&u| u).count()
    }

    /// The centroid of the stations with enabled observations (HypoGo
    /// `Input.StationCentroid` / `geo.Centroid`: mean latitude, circular mean
    /// longitude).
    fn station_centroid(&self) -> (f64, f64) {
        let mut seen = vec![false; self.stations.len()];
        let (mut lat, mut s, mut c, mut n) = (0.0, 0.0, 0.0, 0usize);
        for i in 0..self.n() {
            let k = self.sta[i];
            if self.used[i] && !seen[k] {
                seen[k] = true;
                let r = self.stations[k];
                lat += r.lat;
                let (sl, cl) = r.lon.to_radians().sin_cos();
                s += sl;
                c += cl;
                n += 1;
            }
        }
        if n == 0 {
            return (0.0, 0.0);
        }
        (lat / n as f64, s.atan2(c).to_degrees())
    }
}

// ---------------------------------------------------------------------------
// Geometry helpers matching HypoGo's geo package on its Sphere shape.

/// Moves a point by `east` and `north` km along a great circle (HypoGo
/// `geo.Offset` on the sphere).
fn offset(lat: f64, lon: f64, east: f64, north: f64) -> (f64, f64) {
    if east == 0.0 && north == 0.0 {
        return (lat, lon);
    }
    let h = east.hypot(north);
    let dist = h / geo::EARTH_RADIUS_KM;
    let (sin_az, cos_az) = (east / h, north / h);
    let (sp1, cp1) = lat.to_radians().sin_cos();
    let (sd, cd) = dist.sin_cos();
    let sp2 = (sp1 * cd + cp1 * sd * cos_az).clamp(-1.0, 1.0);
    let phi2 = sp2.asin();
    let lam2 = lon.to_radians() + (sin_az * sd * cp1).atan2(cd - sp1 * sp2);
    (phi2.to_degrees(), normalize_lon(lam2.to_degrees()))
}

/// Wraps a longitude into [−180, 180), leaving in-range values untouched
/// (HypoGo `geo.NormalizeLon`).
fn normalize_lon(lon: f64) -> f64 {
    if (-180.0..180.0).contains(&lon) {
        return lon;
    }
    let l = (lon + 180.0) % 360.0;
    (if l < 0.0 { l + 360.0 } else { l }) - 180.0
}

// ---------------------------------------------------------------------------
// Evaluator: travel times and partials of every observation at a source.

/// Travel times and partials at one source point, remembered per
/// observation: the step search, the next linearisation, the next gate round
/// and the final summary all come back to the point last evaluated, and the
/// model (a deterministic function of its arguments) need not be asked again.
struct Evaluator {
    /// Per station: epicentral distance (km) and azimuth (degrees) from the source.
    dist: Vec<f64>,
    az: Vec<f64>,
    /// Per observation: the outcome of the last `at` call.
    ok: Vec<bool>,
    /// Per observation: the model's answer at `key` (valid where `have`).
    tt: Vec<f64>,
    gx: Vec<f64>,
    gy: Vec<f64>,
    gz: Vec<f64>,
    takeoff: Vec<f64>,
    /// The source point (lat, lon, depth bits) the memo holds.
    key: Option<[u64; 3]>,
    /// Per observation: the model has been asked at `key`.
    have: Vec<bool>,
    /// Per observation: it gave a finite time; and finite partials too.
    ok_time: Vec<bool>,
    ok_part: Vec<bool>,
    /// `dist` / `az` hold the distances from `key`.
    geo_done: bool,
}

impl Evaluator {
    fn new(p: &Problem) -> Self {
        let n = p.n();
        let ns = p.stations.len();
        Evaluator {
            dist: vec![0.0; ns],
            az: vec![0.0; ns],
            ok: vec![false; n],
            tt: vec![0.0; n],
            gx: vec![0.0; n],
            gy: vec![0.0; n],
            gz: vec![0.0; n],
            takeoff: vec![f64::NAN; n],
            key: None,
            have: vec![false; n],
            ok_time: vec![false; n],
            ok_part: vec![false; n],
            geo_done: false,
        }
    }

    /// Evaluates the observations with `want[i]` (all when `None`) at the
    /// source. With `partials`, also the station distances and azimuths and
    /// the travel-time derivatives (HypoGo `Evaluator.At`); without, only
    /// `ok` and `tt` (`Evaluator.TimesAt`). A travel time that is not finite,
    /// or (with partials) has non-finite derivatives, counts as missing.
    /// `tt`, `gx`, `gy`, `gz` and `takeoff` are meaningful where `ok`.
    fn at(
        &mut self,
        p: &Problem,
        lat: f64,
        lon: f64,
        depth: f64,
        want: Option<&[bool]>,
        partials: bool,
    ) {
        let key = [lat.to_bits(), lon.to_bits(), depth.to_bits()];
        if self.key != Some(key) {
            self.key = Some(key);
            self.have.fill(false);
            self.geo_done = false;
        }
        if partials && !self.geo_done {
            for (k, r) in p.stations.iter().enumerate() {
                let (dist, az, _) = geo::distance_azimuth(lat, lon, r.lat, r.lon);
                self.dist[k] = dist;
                self.az[k] = az;
            }
            self.geo_done = true;
        }
        let src = Source {
            lat,
            lon,
            depth_km: depth,
        };
        for i in 0..p.n() {
            self.ok[i] = false;
            if want.is_some_and(|w| !w[i]) {
                continue;
            }
            if !self.have[i] {
                self.have[i] = true;
                (self.ok_time[i], self.ok_part[i]) = (false, false);
                if let Some(t) = p
                    .model
                    .travel_time(p.obs[i].phase, &src, p.stations[p.sta[i]])
                {
                    self.tt[i] = t.time;
                    self.gx[i] = t.dtdx;
                    self.gy[i] = t.dtdy;
                    self.gz[i] = t.dtdz;
                    self.takeoff[i] = t.takeoff_deg;
                    self.ok_time[i] = t.time.is_finite();
                    self.ok_part[i] = self.ok_time[i]
                        && t.dtdx.is_finite()
                        && t.dtdy.is_finite()
                        && t.dtdz.is_finite();
                }
            }
            self.ok[i] = if partials {
                self.ok_part[i]
            } else {
                self.ok_time[i]
            };
        }
    }
}

// ---------------------------------------------------------------------------
// Trial starts.

/// The trial hypocentres: the caller's start (or the station centroid) and a
/// point beside the earliest usable P's station, each at the start depth and
/// at every trial depth more than 2 km from it (only the start depth when the
/// depth is fixed).
fn starts(p: &Problem, cfg: &LocateConfig, start: Option<Hypocenter>) -> Vec<[f64; 3]> {
    let (lat0, lon0, mut z0) = match start {
        Some(h) => (h.lat, h.lon, h.depth_km),
        None => {
            let (la, lo) = p.station_centroid();
            (la, lo, cfg.start_depth)
        }
    };
    if let Some(fd) = p.fixed {
        z0 = fd;
    }
    let mut epis = vec![(lat0, lon0)];
    let mut first: Option<usize> = None;
    for i in 0..p.n() {
        if p.used[i] && !p.is_s(i) && first.is_none_or(|f| p.time[i] < p.time[f]) {
            first = Some(i);
        }
    }
    if let Some(f) = first {
        let site = p.stations[p.sta[f]];
        epis.push(if cfg.start_offset_deg > 0.0 {
            (
                site.lat + cfg.start_offset_deg,
                site.lon + cfg.start_offset_deg,
            )
        } else {
            offset(site.lat, site.lon, cfg.start_offset_km, cfg.start_offset_km)
        });
    }
    let mut out = Vec::new();
    for (la, lo) in epis {
        out.push([la, lo, z0]);
        if p.fixed.is_some() {
            continue;
        }
        for &z in &cfg.trial_depths {
            if (z - z0).abs() > 2.0 {
                out.push([la, lo, z]);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// One trial start (HypoGo solve.go).

/// One start's outcome.
struct Trial {
    lat: f64,
    lon: f64,
    depth: f64,
    t0: f64,
    /// Final weights, 0 = not used.
    w: Vec<f64>,
    cov: Option<Mat4>,
    iterations: usize,
    converged: bool,
    misfit: f64,
    ok: bool,
    /// The evaluator, holding the travel times at the solution.
    e: Evaluator,
}

/// One trial start's working set; arrays are per observation.
struct State<'p, 'a> {
    cfg: &'p LocateConfig,
    p: &'p Problem<'a>,
    e: Evaluator,
    fixed: bool,

    keep: Vec<bool>,
    /// Pick weight × `s_weight` for S.
    apriori: Vec<f64>,
    /// Usable distance, km.
    maxd: Vec<f64>,
    /// Gate floor, s.
    gmin: Vec<f64>,

    dist: Vec<f64>,
    tt: Vec<f64>,
    resid: Vec<f64>,
    w: Vec<f64>,
    g: Vec<Vec4>,
    sort_buf: Vec<f64>,
    live: Vec<bool>,

    lat: f64,
    lon: f64,
    z: f64,
    t0: f64,
    iterations: usize,
    converged: bool,
}

fn solve(p: &Problem, cfg: &LocateConfig, start: [f64; 3]) -> Option<Trial> {
    let mut s = State::new(p, cfg);
    let [mut lat, mut lon, mut z] = start;
    for _ in 0..cfg.gate_rounds {
        if !s.iterate(lat, lon, z) {
            return None;
        }
        (lat, lon, z) = (s.lat, s.lon, s.z);
        if !s.gate() {
            break;
        }
    }
    Some(s.finish())
}

impl<'p, 'a> State<'p, 'a> {
    fn new(p: &'p Problem<'a>, cfg: &'p LocateConfig) -> Self {
        let n = p.n();
        let mut s = State {
            cfg,
            p,
            e: Evaluator::new(p),
            fixed: p.fixed.is_some(),
            keep: p.used.clone(),
            apriori: p.weight.clone(),
            maxd: vec![0.0; n],
            gmin: vec![0.0; n],
            dist: vec![0.0; n],
            tt: vec![0.0; n],
            resid: vec![0.0; n],
            w: vec![0.0; n],
            g: vec![[0.0; 4]; n],
            sort_buf: Vec::with_capacity(n),
            live: vec![false; n],
            lat: 0.0,
            lon: 0.0,
            z: 0.0,
            t0: 0.0,
            iterations: 0,
            converged: false,
        };
        for i in 0..n {
            let (mut maxd, gmin) = if p.is_s(i) {
                s.apriori[i] *= cfg.s_weight;
                (cfg.max_dist_s, cfg.gate_min_s)
            } else {
                (cfg.max_dist_p, cfg.gate_min_p)
            };
            if maxd <= 0.0 {
                maxd = f64::INFINITY;
            }
            s.maxd[i] = maxd;
            s.gmin[i] = gmin;
        }
        s
    }

    /// Geiger's method over the kept arrivals from (lat, lon, z). Returns
    /// false when no arrival keeps a weight.
    fn iterate(&mut self, mut lat: f64, mut lon: f64, mut z: f64) -> bool {
        let cfg = self.cfg;
        let mut t0 = 0.0;
        let mut prev = f64::INFINITY;
        let mut converged = false;
        let mut it = 0;
        while it < cfg.max_iter {
            let Some(misfit) = self.linearise(lat, lon, z, &mut t0, it == 0, it) else {
                return false;
            };
            let Some(mut step) = self.normal_step() else {
                break;
            };
            // Step, halving while the misfit grows (HYPO71 does the same when
            // an iteration overshoots).
            let mut accepted = false;
            for h in 0..6 {
                let (nlat, nlon) = offset(lat, lon, step[0], step[1]);
                let mut nz = z + step[2];
                if nz < 0.0 {
                    nz = z / 2.0; // HYPO71: an airquake is folded back, not clamped
                }
                nz = nz.min(cfg.max_depth);
                let nt0 = t0 + step[3];
                let mis = self.eval_misfit(nlat, nlon, nz, nt0);
                if mis <= misfit || h == 5 {
                    (lat, lon, z, t0) = (nlat, nlon, nz, nt0);
                    accepted = mis <= misfit;
                    break;
                }
                for v in &mut step {
                    *v /= 2.0;
                }
            }
            let mv = (step[0] * step[0] + step[1] * step[1] + step[2] * step[2]).sqrt();
            it += 1;
            if !accepted || mv < 0.005 || (prev - misfit).abs() < 1e-9 {
                converged = true;
                break;
            }
            prev = misfit;
        }
        if self
            .linearise(lat, lon, z, &mut t0, false, cfg.max_iter)
            .is_none()
        {
            return false;
        }
        (self.lat, self.lon, self.z, self.t0) = (lat, lon, z, t0);
        self.iterations = it;
        self.converged = converged;
        true
    }

    /// Travel times, residuals, weights and partials at a hypocentre,
    /// re-centring the origin time on the weighted residuals when asked.
    /// Returns the weighted misfit Σw·r²/Σw, or `None` when no arrival has
    /// weight.
    fn linearise(
        &mut self,
        lat: f64,
        lon: f64,
        z: f64,
        t0: &mut f64,
        reset_t0: bool,
        it: usize,
    ) -> Option<f64> {
        let (cfg, p) = (self.cfg, self.p);
        self.e.at(p, lat, lon, z, None, true);
        let e = &self.e;
        // Distances first: the distance weighting depends on the ranking.
        self.sort_buf.clear();
        for i in 0..p.n() {
            self.dist[i] = e.dist[p.sta[i]];
            if self.keep[i] {
                self.sort_buf.push(self.dist[i]);
            }
        }
        let (xnear, xfar) = window(cfg, &mut self.sort_buf);
        let (mut sw, mut swr) = (0.0, 0.0);
        for i in 0..p.n() {
            self.tt[i] = f64::NAN;
            self.g[i] = [0.0; 4];
            self.w[i] = 0.0;
            if !e.ok[i] {
                continue;
            }
            self.tt[i] = e.tt[i];
            self.g[i] = [e.gx[i], e.gy[i], e.gz[i], 1.0];
            if self.fixed {
                self.g[i][2] = 0.0;
            }
            if self.keep[i] && self.dist[i] <= self.maxd[i] {
                let w = self.apriori[i] * distance_weight(self.dist[i], xnear, xfar);
                self.w[i] = w;
                if w > 0.0 {
                    sw += w;
                    swr += w * (p.time[i] - self.tt[i]);
                }
            }
        }
        if sw <= 0.0 {
            return None;
        }
        if reset_t0 {
            *t0 = swr / sw;
        }
        let mut mis = 0.0;
        for i in 0..p.n() {
            self.resid[i] = p.time[i] - *t0 - self.tt[i];
            if self.w[i] > 0.0 {
                mis += self.w[i] * self.resid[i] * self.resid[i];
            }
        }
        // Residual weighting from the third iteration, so the first steps are
        // not steered by a bad start's residuals.
        if it >= 2 {
            let k = cfg.huber.max(1.5 * (mis / sw).sqrt());
            for i in 0..p.n() {
                if self.w[i] > 0.0 {
                    self.w[i] *= cfg.loss.weight(self.resid[i].abs() / k);
                }
            }
        }
        (sw, mis) = (0.0, 0.0);
        for i in 0..p.n() {
            if self.w[i] > 0.0 {
                sw += self.w[i];
                mis += self.w[i] * self.resid[i] * self.resid[i];
            }
        }
        if sw <= 0.0 {
            return None;
        }
        Some(mis / sw)
    }

    /// The weighted misfit at a trial point, weights held fixed; infinite
    /// when a weighted arrival has no travel time there.
    fn eval_misfit(&mut self, lat: f64, lon: f64, z: f64, t0: f64) -> f64 {
        let p = self.p;
        for i in 0..p.n() {
            self.live[i] = self.keep[i] && self.w[i] > 0.0;
        }
        self.e.at(p, lat, lon, z, Some(&self.live), false);
        let (mut sw, mut sum) = (0.0, 0.0);
        for i in 0..p.n() {
            if !self.keep[i] || self.w[i] <= 0.0 {
                continue;
            }
            if !self.e.ok[i] {
                return f64::INFINITY;
            }
            let r = p.time[i] - t0 - self.e.tt[i];
            sum += self.w[i] * r * r;
            sw += self.w[i];
        }
        if sw == 0.0 {
            return f64::INFINITY;
        }
        sum / sw
    }

    /// Solves the weighted normal equations for (east, north, down km,
    /// origin s), with a little damping on the spatial terms and the step
    /// limits.
    fn normal_step(&self) -> Option<Vec4> {
        let mut a: Mat4 = [[0.0; 4]; 4];
        let mut b: Vec4 = [0.0; 4];
        for i in 0..self.p.n() {
            let w = self.w[i];
            if !self.keep[i] || w <= 0.0 {
                continue;
            }
            let g = &self.g[i];
            for r in 0..4 {
                b[r] += w * g[r] * self.resid[i];
                for c in 0..4 {
                    a[r][c] += w * g[r] * g[c];
                }
            }
        }
        // Levenberg damping relative to the diagonal keeps a poorly resolved
        // depth from running away while it is being constrained.
        for (r, row) in a.iter_mut().enumerate().take(3) {
            row[r] *= 1.001;
            row[r] += 1e-6;
        }
        if self.fixed {
            a[2] = [0.0, 0.0, 1.0, 0.0];
            b[2] = 0.0;
            for (q, row) in a.iter_mut().enumerate() {
                if q != 2 {
                    row[2] = 0.0;
                }
            }
        }
        let mut x = solve4(a, b)?;
        let h = x[0].hypot(x[1]);
        if h > self.cfg.step_km {
            x[0] *= self.cfg.step_km / h;
            x[1] *= self.cfg.step_km / h;
        }
        if x[2].abs() > self.cfg.step_z {
            x[2] = self.cfg.step_z.copysign(x[2]);
        }
        Some(x)
    }

    /// Drops arrivals far from the median residual, and those the current
    /// location puts beyond their phase's reach. Returns whether the kept set
    /// changed; never drops below four arrivals.
    fn gate(&mut self) -> bool {
        let mut rs = Vec::new();
        let mut nk = 0;
        for i in 0..self.p.n() {
            if !self.keep[i] {
                continue;
            }
            nk += 1;
            if !self.resid[i].is_nan() {
                rs.push(self.resid[i]);
            }
        }
        if rs.len() < 6 {
            return false;
        }
        let med = median(&rs);
        let dev: Vec<f64> = rs.iter().map(|v| (v - med).abs()).collect();
        let sig = 1.4826 * median(&dev);
        let mut cs: Vec<(usize, f64)> = Vec::new();
        for i in 0..self.p.n() {
            if !self.keep[i] {
                continue;
            }
            let lim = self.gmin[i].max(self.cfg.gate_k * sig);
            let mut d = (self.resid[i] - med).abs();
            if d.is_nan() {
                d = f64::INFINITY;
            }
            if d > lim || self.dist[i] > self.maxd[i] {
                cs.push((i, d));
            }
        }
        // Drop worst first, so one gross outlier cannot drag the rest out.
        cs.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut changed = false;
        for (i, _) in cs {
            if nk <= 4 {
                break;
            }
            self.keep[i] = false;
            nk -= 1;
            changed = true;
        }
        changed
    }

    /// Counts the used arrivals, computes the HYPO71 standard errors and the
    /// truncated misfit that chooses between trial starts.
    fn finish(self) -> Trial {
        let (cfg, p) = (self.cfg, self.p);
        let n = p.n();
        let mut t = Trial {
            lat: self.lat,
            lon: self.lon,
            depth: self.z,
            t0: self.t0,
            w: vec![0.0; n],
            cov: None,
            iterations: self.iterations,
            converged: self.converged,
            misfit: 0.0,
            ok: false,
            e: Evaluator::new(p),
        };
        let mut stations = vec![false; p.stations.len()];
        let (mut nph, mut nsta) = (0usize, 0usize);
        let (mut sw, mut swr2) = (0.0, 0.0);
        let mut a: Mat4 = [[0.0; 4]; 4];
        for i in 0..n {
            if !self.keep[i] || self.w[i] <= 0.0 {
                continue;
            }
            let w = self.w[i];
            t.w[i] = w;
            nph += 1;
            if !stations[p.sta[i]] {
                stations[p.sta[i]] = true;
                nsta += 1;
            }
            sw += w;
            swr2 += w * self.resid[i] * self.resid[i];
            let g = &self.g[i];
            for r in 0..4 {
                for c in 0..4 {
                    a[r][c] += w * g[r] * g[c];
                }
            }
        }
        if sw > 0.0 && nph > 4 {
            // Weights normalised to a mean of one, so the covariance is in
            // units of a typical arrival's variance.
            let norm = nph as f64 / sw;
            for row in &mut a {
                for v in row.iter_mut() {
                    *v *= norm;
                }
            }
            if self.fixed {
                a[2] = [0.0, 0.0, 1.0, 0.0];
                a[0][2] = 0.0;
                a[1][2] = 0.0;
                a[3][2] = 0.0;
            }
            if let Some(mut inv) = invert4(a) {
                let s2 =
                    (swr2 * norm / (nph - 4) as f64).max(cfg.min_reading_err * cfg.min_reading_err);
                for row in &mut inv {
                    for v in row.iter_mut() {
                        *v *= s2;
                    }
                }
                if self.fixed {
                    for k in 0..4 {
                        inv[2][k] = 0.0;
                        inv[k][2] = 0.0;
                    }
                }
                t.cov = Some(inv);
            }
        }
        // Truncated misfit over every usable arrival, used or not: a start
        // that explains more arrivals wins over one that fits few tightly.
        let cap2 = cfg.misfit_cap * cfg.misfit_cap;
        for i in 0..n {
            if !p.used[i] {
                continue;
            }
            let mut v = self.resid[i] * self.resid[i];
            if v.is_nan() || v > cap2 || self.dist[i] > self.maxd[i] {
                v = cap2;
            }
            t.misfit += self.apriori[i] * v;
        }
        t.ok = nph >= 4 && nsta >= 3;
        t.e = self.e;
        t
    }
}

/// Widens XNEAR so the nearest `near_stations` arrivals keep full weight,
/// and XFAR with it. Sorts `d`.
///
/// With [`LocateConfig::regional_window`], regional geometry — even the
/// nearest arrival lies beyond the configured XFAR, so no station is near
/// the source — keeps the configured window's shape instead of its 50 km
/// taper: XFAR is pushed out to `XNEAR × x_far / x_near` (3 × XNEAR by
/// default). Without it, a network 150–1000 km away keeps only its six
/// nearest arrivals and the next 50 km (the 2026-12-18 M 7.1 east of
/// Hokkaido on JMA's stations: 12 of 50 picks used). A local network has a
/// station within XFAR and is not affected either way.
///
/// Without [`LocateConfig::distance_taper`] both are infinite: every
/// arrival keeps full distance weight.
fn window(cfg: &LocateConfig, d: &mut [f64]) -> (f64, f64) {
    let mut xnear = cfg.x_near;
    let mut regional = false;
    if !d.is_empty() {
        d.sort_by(f64::total_cmp);
        if !cfg.distance_taper {
            return (f64::INFINITY, f64::INFINITY);
        }
        let k = cfg.near_stations.min(d.len()).max(1) - 1;
        xnear = xnear.max(d[k]);
        regional = cfg.regional_window && d[0] > cfg.x_far;
    }
    let mut xfar = cfg.x_far.max(xnear + 50.0);
    if cfg.far_factor > 0.0 {
        xfar = xfar.max(cfg.far_factor * xnear);
    }
    if regional {
        xfar = xfar.max(xnear * cfg.x_far / cfg.x_near);
    }
    (xnear, xfar)
}

/// HYPO71 distance weight: 1 out to `xnear`, falling linearly to 0 at `xfar`.
pub fn distance_weight(d: f64, xnear: f64, xfar: f64) -> f64 {
    if d <= xnear {
        1.0
    } else if d >= xfar {
        0.0
    } else {
        (xfar - d) / (xfar - xnear)
    }
}

/// Gaussian elimination with partial pivoting (HypoGo `solve4`); `None` when
/// a pivot is below 1e-14 in magnitude (or not a number).
fn solve4(mut a: Mat4, mut b: Vec4) -> Option<Vec4> {
    let mut x = [0.0; 4];
    for c in 0..4 {
        let mut p = c;
        for r in c + 1..4 {
            if a[r][c].abs() > a[p][c].abs() {
                p = r;
            }
        }
        if a[p][c].is_nan() || a[p][c].abs() < 1e-14 {
            return None;
        }
        a.swap(c, p);
        b.swap(c, p);
        for r in c + 1..4 {
            let f = a[r][c] / a[c][c];
            for k in c..4 {
                a[r][k] -= f * a[c][k];
            }
            b[r] -= f * b[c];
        }
    }
    for c in (0..4).rev() {
        let mut v = b[c];
        for k in c + 1..4 {
            v -= a[c][k] * x[k];
        }
        x[c] = v / a[c][c];
    }
    Some(x)
}

/// The inverse (HypoGo `invert4`, four `solve4` calls on the unit vectors):
/// one elimination carrying the four right-hand sides, then four back
/// substitutions, each the very arithmetic `solve4` does for its column.
fn invert4(mut a: Mat4) -> Option<Mat4> {
    let mut b: Mat4 = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    for c in 0..4 {
        let mut p = c;
        for r in c + 1..4 {
            if a[r][c].abs() > a[p][c].abs() {
                p = r;
            }
        }
        if a[p][c].is_nan() || a[p][c].abs() < 1e-14 {
            return None;
        }
        a.swap(c, p);
        b.swap(c, p);
        for r in c + 1..4 {
            let f = a[r][c] / a[c][c];
            for k in c..4 {
                a[r][k] -= f * a[c][k];
            }
            for j in 0..4 {
                b[r][j] -= f * b[c][j];
            }
        }
    }
    let mut inv = [[0.0; 4]; 4];
    for j in 0..4 {
        for c in (0..4).rev() {
            let mut v = b[c][j];
            for k in c + 1..4 {
                v -= a[c][k] * inv[k][j];
            }
            inv[c][j] = v / a[c][c];
        }
    }
    Some(inv)
}

/// The median (mean of the middle two for an even count); NaN when empty.
fn median(x: &[f64]) -> f64 {
    let mut v = x.to_vec();
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n == 0 {
        return f64::NAN;
    }
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

// ---------------------------------------------------------------------------
// Finalize (HypoGo locate.Finalize + classify, gdms-eq's Result).

fn finalize(p: &Problem, s: Trial, starts: usize) -> Location {
    // The winner's evaluator: its last evaluation was at this point.
    let mut e = s.e;
    e.at(p, s.lat, s.lon, s.depth, None, true);
    let mut arrivals = Vec::with_capacity(p.n());
    let (mut n_used, mut n_p, mut n_s, mut n_sta) = (0usize, 0usize, 0usize, 0usize);
    let (mut sum_r2, mut sum_wr2, mut sum_w) = (0.0, 0.0, 0.0);
    let mut used_sta = vec![false; p.stations.len()];
    let mut azimuths = Vec::new();
    let mut dmin = f64::INFINITY;
    for (i, ob) in p.obs.iter().enumerate() {
        let k = p.sta[i];
        let mut a = Arrival {
            pick_index: ob.pick_index,
            nslc: ob.nslc.clone(),
            phase: Some(ob.phase),
            distance_km: e.dist[k],
            azimuth: e.az[k],
            takeoff: f64::NAN,
            travel_time: f64::NAN,
            residual: f64::NAN,
            weight: 0.0,
            used: false,
        };
        if e.ok[i] {
            let r = p.time[i] - e.tt[i] - s.t0;
            a.travel_time = e.tt[i];
            a.residual = r;
            a.takeoff = e.takeoff[i];
            let w = s.w[i];
            if p.used[i] && w > 0.0 {
                a.used = true;
                a.weight = w;
                n_used += 1;
                match ob.phase {
                    Phase::P => n_p += 1,
                    Phase::S => n_s += 1,
                }
                sum_r2 += r * r;
                sum_wr2 += w * r * r;
                sum_w += w;
                if !used_sta[k] {
                    used_sta[k] = true;
                    n_sta += 1;
                    azimuths.push(e.az[k]);
                    dmin = dmin.min(e.dist[k]);
                }
            }
        }
        arrivals.push(a);
    }
    let (rms, rms_unweighted) = if n_used > 0 {
        ((sum_wr2 / sum_w).sqrt(), (sum_r2 / n_used as f64).sqrt())
    } else {
        (0.0, 0.0)
    };
    if n_sta == 0 {
        dmin = 0.0;
    }
    let gap = geo::azimuthal_gap(&azimuths);
    let sd = |v: f64| v.max(0.0).sqrt();
    let (erh, erz) = match &s.cov {
        Some(c) => (sd(c[0][0]).hypot(sd(c[1][1])), sd(c[2][2])),
        None => (f64::NAN, f64::NAN),
    };
    let fixed = p.fixed.is_some();
    // HYPO71 classes: missing errors count as infinite, a fixed depth's ERZ as 0.
    let erh_q = if s.cov.is_some() { erh } else { f64::INFINITY };
    let erz_q = if fixed {
        0.0
    } else if s.cov.is_some() {
        erz
    } else {
        f64::INFINITY
    };
    let qs = quality_fit(rms, erh_q, erz_q);
    let qd = quality_geometry(n_used, gap, dmin, s.depth);
    let origin = Origin {
        hypo: Hypocenter {
            time: p.ref_time + s.t0,
            lat: s.lat,
            lon: normalize_lon(s.lon),
            depth_km: s.depth,
        },
        rms,
        erh_km: erh,
        erz_km: erz,
        gap_deg: gap,
        dmin_km: dmin,
        quality: quality_overall(qs, qd),
        quality_fit: qs,
        quality_geometry: qd,
        n_stations: n_sta,
        n_p,
        n_s,
        iterations: s.iterations,
        converged: s.converged,
        depth_fixed: fixed,
        // The caller held the depth (`LocateConfig::fixed_depth`); a caller
        // that holds it for its own reason re-marks the source.
        depth_source: if fixed {
            DepthSource::User
        } else {
            DepthSource::Free
        },
        arrivals,
        velocity_model: p.model.name().to_string(),
        method: METHOD.to_string(),
    };
    Location {
        origin,
        covariance: s.cov,
        rms_unweighted,
        misfit: s.misfit,
        starts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_weight_ramp() {
        assert_eq!(distance_weight(0.0, 50.0, 150.0), 1.0);
        assert_eq!(distance_weight(50.0, 50.0, 150.0), 1.0);
        assert_eq!(distance_weight(100.0, 50.0, 150.0), 0.5);
        assert_eq!(distance_weight(125.0, 50.0, 150.0), 0.25);
        assert_eq!(distance_weight(150.0, 50.0, 150.0), 0.0);
        assert_eq!(distance_weight(500.0, 50.0, 150.0), 0.0);
    }

    #[test]
    fn window_widens_to_near_arrivals() {
        let cfg = LocateConfig::default();
        // Fewer than near_stations arrivals: the farthest one sets XNEAR.
        let mut d = vec![120.0, 30.0, 80.0];
        assert_eq!(window(&cfg, &mut d), (120.0, 170.0));
        assert_eq!(d, vec![30.0, 80.0, 120.0]);
        // The sixth nearest arrival sets XNEAR when beyond 50 km.
        let mut d = vec![10.0, 20.0, 30.0, 40.0, 45.0, 70.0, 75.0, 300.0];
        assert_eq!(window(&cfg, &mut d), (70.0, 150.0));
        // Close network: the configured window stands.
        let mut d = vec![1.0; 10];
        assert_eq!(window(&cfg, &mut d), (50.0, 150.0));
        assert_eq!(window(&cfg, &mut []), (50.0, 150.0));
        let far = LocateConfig {
            far_factor: 4.0,
            ..LocateConfig::default()
        };
        assert_eq!(window(&far, &mut []), (50.0, 200.0));
    }

    #[test]
    fn regional_window_keeps_the_configured_shape() {
        let cfg = LocateConfig {
            regional_window: true,
            ..LocateConfig::default()
        };
        // Every arrival beyond XFAR (150 km): XNEAR is the sixth nearest,
        // XFAR three times that (x_far / x_near) …
        let mut d = vec![
            167.0, 180.0, 210.0, 212.0, 223.0, 235.0, 300.0, 450.0, 600.0, 800.0,
        ];
        assert_eq!(window(&cfg, &mut d), (235.0, 705.0));
        // … where HypoGo's window (the default) ends 50 km past XNEAR.
        assert_eq!(window(&LocateConfig::default(), &mut d), (235.0, 285.0));
        // One arrival within XFAR is a local network: the 50 km taper stays.
        let mut d = vec![
            150.0, 180.0, 210.0, 212.0, 223.0, 235.0, 300.0, 450.0, 600.0, 800.0,
        ];
        assert_eq!(window(&cfg, &mut d), (235.0, 285.0));
        // The ratio follows the configured window, and far_factor still
        // pushes beyond it.
        let wide = LocateConfig {
            x_near: 100.0,
            x_far: 150.0,
            ..cfg.clone()
        };
        let mut d = vec![200.0; 8];
        assert_eq!(window(&wide, &mut d), (200.0, 300.0));
        let far = LocateConfig {
            far_factor: 4.0,
            ..cfg
        };
        let mut d = vec![200.0; 8];
        assert_eq!(window(&far, &mut d), (200.0, 800.0));
    }

    #[test]
    fn without_the_taper_every_arrival_keeps_full_weight() {
        let cfg = LocateConfig {
            distance_taper: false,
            regional_window: true,
            ..LocateConfig::default()
        };
        let mut d = vec![9000.0, 170.0, 3000.0, 250.0];
        let (xnear, xfar) = window(&cfg, &mut d);
        assert_eq!((xnear, xfar), (f64::INFINITY, f64::INFINITY));
        assert_eq!(d, [170.0, 250.0, 3000.0, 9000.0], "still sorted");
        assert!(d.iter().all(|&km| distance_weight(km, xnear, xfar) == 1.0));
    }

    #[test]
    fn median_cases() {
        assert!(median(&[]).is_nan());
        assert_eq!(median(&[3.0]), 3.0);
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[4.0, 1.0, 3.0, 2.0]), 2.5);
    }

    #[test]
    fn solve4_and_invert4() {
        let a = [
            [4.0, 1.0, 0.0, 2.0],
            [1.0, 3.0, 0.5, 0.0],
            [0.0, 0.5, 2.0, 1.0],
            [2.0, 0.0, 1.0, 5.0],
        ];
        let x_true = [1.0, -2.0, 0.5, 3.0];
        let mut b = [0.0; 4];
        for r in 0..4 {
            for c in 0..4 {
                b[r] += a[r][c] * x_true[c];
            }
        }
        let x = solve4(a, b).unwrap();
        for k in 0..4 {
            assert!((x[k] - x_true[k]).abs() < 1e-12);
        }
        let inv = invert4(a).unwrap();
        for r in 0..4 {
            for c in 0..4 {
                let v: f64 = (0..4).map(|k| a[r][k] * inv[k][c]).sum();
                assert!((v - if r == c { 1.0 } else { 0.0 }).abs() < 1e-12);
            }
        }
        // Needs pivoting: zero leading entry.
        let p = [
            [0.0, 1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 0.0],
        ];
        assert_eq!(
            solve4(p, [1.0, 2.0, 3.0, 4.0]).unwrap(),
            [2.0, 1.0, 4.0, 3.0]
        );
        // Singular and NaN systems are refused.
        let mut s = a;
        s[3] = s[2];
        assert!(solve4(s, b).is_none());
        assert!(invert4(s).is_none());
        let mut n = a;
        n[0][0] = f64::NAN;
        assert!(solve4(n, b).is_none());
    }

    /// SplitMix64, uniform in [0, 1).
    struct Rng(u64);

    impl Rng {
        fn u(&mut self) -> f64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// The inverse by four full solves: `invert4` as HypoGo writes it, kept
    /// as the reference for the single-elimination version.
    fn invert4_reference(a: Mat4) -> Option<Mat4> {
        let mut inv = [[0.0; 4]; 4];
        for c in 0..4 {
            let mut e = [0.0; 4];
            e[c] = 1.0;
            let x = solve4(a, e)?;
            for r in 0..4 {
                inv[r][c] = x[r];
            }
        }
        Some(inv)
    }

    #[test]
    fn invert4_is_bit_identical_to_four_solves() {
        let mut rng = Rng(20261215);
        let (mut some, mut none) = (0, 0);
        for m in 0..20_000 {
            let mut a: Mat4 = [[0.0; 4]; 4];
            match m % 5 {
                // Normal equations Σ w g gᵀ with Levenberg damping, as `finish`
                // builds them (origin-time column of ones).
                0 | 1 => {
                    for _ in 0..(4 + m % 29) {
                        let g = [rng.u() - 0.5, rng.u() - 0.5, 0.3 * rng.u() - 0.1, 1.0];
                        let w = rng.u();
                        for r in 0..4 {
                            for c in 0..4 {
                                a[r][c] += w * g[r] * g[c];
                            }
                        }
                    }
                    if m % 10 == 1 {
                        // Fixed depth.
                        a[2] = [0.0, 0.0, 1.0, 0.0];
                        a[0][2] = 0.0;
                        a[1][2] = 0.0;
                        a[3][2] = 0.0;
                    }
                }
                // Symmetric, signed, wide dynamic range.
                2 | 3 => {
                    for r in 0..4 {
                        for c in r..4 {
                            let v = (rng.u() - 0.5) * 10f64.powf(8.0 * rng.u() - 4.0);
                            a[r][c] = v;
                            a[c][r] = v;
                        }
                    }
                }
                // Singular, nearly singular, or with NaN / infinite entries.
                _ => {
                    for r in 0..4 {
                        for c in 0..4 {
                            a[r][c] = rng.u() - 0.5;
                        }
                    }
                    match (m / 5) % 4 {
                        0 => a[3] = a[1],
                        1 => {
                            a[2] = a[0];
                            a[2][3] += 1e-15;
                        }
                        2 => a[(m / 20) % 4][(m / 80) % 4] = f64::NAN,
                        _ => a[(m / 20) % 4][(m / 80) % 4] = f64::INFINITY,
                    }
                }
            }
            match (invert4(a), invert4_reference(a)) {
                (Some(x), Some(y)) => {
                    some += 1;
                    for r in 0..4 {
                        for c in 0..4 {
                            assert_eq!(x[r][c].to_bits(), y[r][c].to_bits(), "matrix {m} {a:?}");
                        }
                    }
                }
                (None, None) => none += 1,
                (x, y) => panic!("matrix {m}: {x:?} vs {y:?}"),
            }
        }
        assert!(
            some > 15_000 && none > 500,
            "{some} invertible, {none} refused"
        );
    }

    #[test]
    fn offset_matches_great_circle_destination() {
        let (la, lo) = offset(23.5, 121.0, 30.0, -40.0);
        let (d, az, _) = geo::distance_azimuth(23.5, 121.0, la, lo);
        assert!((d - 50.0).abs() < 1e-9);
        assert!((az - 30f64.atan2(-40.0).to_degrees().rem_euclid(360.0)).abs() < 1e-9);
        assert_eq!(offset(23.5, 121.0, 0.0, 0.0), (23.5, 121.0));
        // Across the antimeridian the longitude wraps.
        let (_, lo) = offset(0.0, 179.9, 50.0, 0.0);
        assert!((-180.0..-179.0).contains(&lo), "{lo}");
    }

    #[test]
    fn normalize_lon_like_hypogo() {
        assert_eq!(normalize_lon(121.3), 121.3);
        assert_eq!(normalize_lon(-180.0), -180.0);
        assert_eq!(normalize_lon(180.0), -180.0);
        assert!((normalize_lon(190.0) + 170.0).abs() < 1e-12);
        assert!((normalize_lon(-190.0) - 170.0).abs() < 1e-12);
        assert!((normalize_lon(540.0) + 180.0).abs() < 1e-12);
    }
}
