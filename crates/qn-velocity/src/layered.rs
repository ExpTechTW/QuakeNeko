//! Flat layered 1-D models and HYPO71-style first-arrival travel times — a
//! port of `gdms-eq/internal/velmodel`.
//!
//! Like HYPO71's TRVDRV, the first arrival is the earlier of the direct ray and
//! every head wave refracted along the top of a faster layer beneath the
//! source, and the partial derivatives Geiger's method needs come from the ray
//! itself: ∂t/∂Δ is the ray parameter, ∂t/∂z is ± the vertical slowness in the
//! source layer (+ for the up-going direct ray, − for a head wave leaving
//! downwards).
//!
//! Station elevation is handled exactly for a flat model whose top layer
//! reaches up to the station: every layer boundary and the source are shifted
//! down by the station's height, which thickens the top layer by that much.
//! There is no Earth-flattening in the 1-D model (gdms-eq has none either).

use std::path::Path;

use qn_core::Phase;
use qn_core::geo;
use qn_core::traveltime::{Receiver, Source, TravelTime, TravelTimeModel};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::error::VelocityError;
use crate::gomath;

/// The Vp/Vs ratio Swarm applies to its HYPO71 crustal model
/// (`SwarmConfig.velocityRatio`, default 1.73).
pub const SWARM_DEFAULT_VPVS: f64 = 1.73;

/// Up to this many layers below the source, `travel` sums each head wave on
/// its own; with more, it sums them all together (independent chains), which
/// is faster for shallow sources in many-layer models. Same result either way.
const FEW_LAYERS_BELOW: usize = 4;

/// One constant-velocity layer.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    /// Depth of the layer's top, km below sea level.
    pub top_km: f64,
    /// P velocity, km/s.
    pub vp: f64,
    /// S velocity, km/s.
    pub vs: f64,
}

impl Layer {
    /// A layer from its top depth (km) and velocities (km/s).
    pub fn new(top_km: f64, vp: f64, vs: f64) -> Self {
        Self { top_km, vp, vs }
    }
}

/// A stack of constant-velocity layers; the last is a half-space.
#[derive(Clone, Debug)]
pub struct LayeredModel {
    name: String,
    top: Vec<f64>,
    vp: Vec<f64>,
    vs: Vec<f64>,
    /// Head-wave terms precomputed from `vp` and `vs`.
    heads_p: Heads,
    heads_s: Heads,
}

/// Equal names and layers (the precomputed terms follow from the layers).
impl PartialEq for LayeredModel {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.top == other.top
            && self.vp == other.vp
            && self.vs == other.vs
    }
}

/// One phase's head-wave terms, which depend only on the velocities: the
/// expressions `travel` used to evaluate on every call, evaluated once.
#[derive(Clone)]
struct Heads {
    /// `prefix_max[i]`: the fastest of layers `0..=i` (Go `math.Max` folded
    /// from 0, as the direct ray's bracket needs it).
    prefix_max: Vec<f64>,
    /// `refr[mm]`: layer `mm` is faster than every layer above it, so a head
    /// wave runs along its top.
    refr: Vec<bool>,
    /// `p[mm] = 1 / v[mm]`: the head wave's ray parameter.
    p: Vec<f64>,
    /// `eta[i * n + mm] = sqrt(1/v[i]² − p[mm]²)` for `i < mm`, the vertical
    /// slowness in layer `i` of the head wave along layer `mm` (0 elsewhere).
    eta: Vec<f64>,
}

impl Heads {
    fn new(v: &[f64]) -> Self {
        let n = v.len();
        let inv_v2: Vec<f64> = v.iter().map(|&v| 1.0 / (v * v)).collect();
        let mut prefix_max = Vec::with_capacity(n);
        let mut vmax = 0.0;
        for &vi in v {
            vmax = gomath::max(vmax, vi);
            prefix_max.push(vmax);
        }
        let mut refr = vec![false; n];
        let mut p = vec![0.0; n];
        let mut eta = vec![0.0; n * n];
        for mm in 1..n {
            refr[mm] = v[mm] > prefix_max[mm - 1];
            let pm = 1.0 / v[mm];
            let p2 = pm * pm;
            p[mm] = pm;
            for (i, &iv2) in inv_v2[..mm].iter().enumerate() {
                eta[i * n + mm] = (iv2 - p2).sqrt();
            }
        }
        Self {
            prefix_max,
            refr,
            p,
            eta,
        }
    }
}

impl std::fmt::Debug for Heads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Heads").finish_non_exhaustive()
    }
}

/// A first arrival and its partial derivatives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arrival {
    /// Travel time, s.
    pub time: f64,
    /// ∂t/∂(epicentral distance), s/km: the ray parameter.
    pub dtdd: f64,
    /// ∂t/∂(source depth), s/km.
    pub dtdz: f64,
    /// Refracted (head wave) rather than direct.
    pub head: bool,
    /// Take-off angle at the source, degrees from straight down (180 = up).
    pub takeoff_deg: f64,
}

impl LayeredModel {
    fn from_parts(
        name: String,
        top: Vec<f64>,
        vp: Vec<f64>,
        vs: Vec<f64>,
    ) -> Result<Self, VelocityError> {
        let heads_p = Heads::new(&vp);
        let heads_s = Heads::new(&vs);
        let m = Self {
            name,
            top,
            vp,
            vs,
            heads_p,
            heads_s,
        };
        m.validate()?;
        Ok(m)
    }

    /// A model from its layers, top first; the first must start at 0 km, tops
    /// must increase, and every layer needs `0 < vs < vp`.
    pub fn new(name: impl Into<String>, layers: Vec<Layer>) -> Result<Self, VelocityError> {
        let top = layers.iter().map(|l| l.top_km).collect();
        let vp = layers.iter().map(|l| l.vp).collect();
        let vs = layers.iter().map(|l| l.vs).collect();
        Self::from_parts(name.into(), top, vp, vs)
    }

    /// Parses the `.vel` format: one layer per line, `top_km vp [vs]`, with
    /// `#` comments and an optional `vpvs R` line supplying Vs where a layer
    /// omits it (gdms-eq `velmodel.Load`).
    pub fn from_vel_str(name: impl Into<String>, text: &str) -> Result<Self, VelocityError> {
        let name = name.into();
        let mut ratio = 0.0;
        let mut missing = Vec::new();
        let (mut top, mut vp, mut vs) = (Vec::new(), Vec::new(), Vec::new());
        for (i, line) in text.lines().enumerate() {
            let ln = i + 1;
            let line = line.split('#').next().unwrap_or("");
            let fs: Vec<&str> = line.split_whitespace().collect();
            if fs.is_empty() {
                continue;
            }
            if fs[0].eq_ignore_ascii_case("vpvs") && fs.len() == 2 {
                ratio = parse_num(&name, ln, fs[1])?;
                continue;
            }
            if fs.len() < 2 {
                return Err(VelocityError::parse(&name, ln, "want `top vp [vs]`"));
            }
            let mut v = [0.0; 3];
            for (j, f) in fs.iter().take(3).enumerate() {
                v[j] = parse_num(&name, ln, f)?;
            }
            if fs.len() < 3 {
                missing.push(top.len());
            }
            top.push(v[0]);
            vp.push(v[1]);
            vs.push(v[2]);
        }
        if !missing.is_empty() {
            if ratio.is_nan() || ratio <= 0.0 {
                return Err(VelocityError::InvalidModel(format!(
                    "{name}: layers without vs need a `vpvs` line"
                )));
            }
            for i in missing {
                vs[i] = vp[i] / ratio;
            }
        }
        Self::from_parts(name, top, vp, vs)
    }

    /// Reads a `.vel` file (see [`from_vel_str`](Self::from_vel_str)); the
    /// model is named after the path, as gdms-eq does.
    pub fn load_vel(path: impl AsRef<Path>) -> Result<Self, VelocityError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|e| VelocityError::io(path, e))?;
        Self::from_vel_str(path.display().to_string(), &text)
    }

    /// Parses Swarm's HYPO71 crustal model (`DefaultVelocityModel.txt`): one
    /// layer per line, `vp top_km` — velocity first — with Vs = Vp / `vpvs`
    /// (Swarm's "Vp/Vs Ratio" option, [`SWARM_DEFAULT_VPVS`] by default).
    /// Blank lines and `#` comments are skipped; any other line must start
    /// with two numbers.
    pub fn from_swarm_str(
        name: impl Into<String>,
        text: &str,
        vpvs: f64,
    ) -> Result<Self, VelocityError> {
        let name = name.into();
        if !(vpvs.is_finite() && vpvs > 1.0) {
            return Err(VelocityError::InvalidModel(format!(
                "{name}: Vp/Vs ratio must be a number > 1, got {vpvs}"
            )));
        }
        let (mut top, mut vp, mut vs) = (Vec::new(), Vec::new(), Vec::new());
        for (i, line) in text.lines().enumerate() {
            let ln = i + 1;
            let line = line.split('#').next().unwrap_or("");
            let fs: Vec<&str> = line.split_whitespace().collect();
            if fs.is_empty() {
                continue;
            }
            if fs.len() < 2 {
                return Err(VelocityError::parse(&name, ln, "want `vp top`"));
            }
            let v = parse_num(&name, ln, fs[0])?;
            let t = parse_num(&name, ln, fs[1])?;
            top.push(t);
            vp.push(v);
            vs.push(v / vpvs);
        }
        Self::from_parts(name, top, vp, vs)
    }

    /// Reads a Swarm crustal model file (see [`from_swarm_str`](Self::from_swarm_str)).
    pub fn load_swarm(path: impl AsRef<Path>, vpvs: f64) -> Result<Self, VelocityError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|e| VelocityError::io(path, e))?;
        Self::from_swarm_str(path.display().to_string(), &text, vpvs)
    }

    /// The same model under another name.
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// The model's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The layers, top first.
    pub fn layers(&self) -> Vec<Layer> {
        (0..self.top.len())
            .map(|i| Layer::new(self.top[i], self.vp[i], self.vs[i]))
            .collect()
    }

    /// Number of layers (the last is a half-space).
    pub fn len(&self) -> usize {
        self.top.len()
    }

    /// Whether the model has no layers (never true for a validated model).
    pub fn is_empty(&self) -> bool {
        self.top.is_empty()
    }

    fn validate(&self) -> Result<(), VelocityError> {
        if self.top.is_empty() || self.top[0] != 0.0 {
            return Err(VelocityError::InvalidModel(format!(
                "{}: first layer must start at 0 km",
                self.name
            )));
        }
        for i in 0..self.top.len() {
            let (vp, vs, top) = (self.vp[i], self.vs[i], self.top[i]);
            // Non-finite values are rejected too (Go lets NaN through).
            if !(vp.is_finite() && vs.is_finite() && top.is_finite())
                || vp <= 0.0
                || vs <= 0.0
                || vs >= vp
            {
                return Err(VelocityError::InvalidModel(format!(
                    "{}: layer {i}: bad velocities vp={vp} vs={vs}",
                    self.name
                )));
            }
            if i > 0 && top <= self.top[i - 1] {
                return Err(VelocityError::InvalidModel(format!(
                    "{}: layer tops must increase (layer {i})",
                    self.name
                )));
            }
        }
        Ok(())
    }

    fn velocities(&self, phase: Phase) -> (&[f64], &Heads) {
        match phase {
            Phase::P => (&self.vp, &self.heads_p),
            Phase::S => (&self.vs, &self.heads_s),
        }
    }

    /// The first arrival of `phase` from a source `depth_km` below sea level
    /// to a station `elev_km` above sea level, `dist_km` away (gdms-eq
    /// `Model.Travel`). A station below sea level may not thin the top layer
    /// away: its elevation is clamped to 1 m above the second layer's top.
    /// NaN inputs give NaN times or a vertical ray, as in Go.
    pub fn travel(&self, phase: Phase, dist_km: f64, depth_km: f64, elev_km: f64) -> Arrival {
        let (v, hw) = self.velocities(phase);
        let dist = dist_km;
        let n = v.len();
        let mut elev = elev_km;
        if n > 1 {
            elev = gomath::max(elev, -(self.top[1] - 1e-3));
        }
        let zs = gomath::max(depth_km + elev, 0.0);
        let top = |i: usize| if i == 0 { 0.0 } else { self.top[i] + elev };
        // Source layer k: the one containing zs. A source exactly on a
        // boundary belongs to the layer above, so the direct ray always has a
        // partial leg.
        let mut k = 0;
        while k + 1 < n && zs > top(k + 1) {
            k += 1;
        }
        // Thickness of each layer the up-going ray crosses.
        let mut hbuf = [0.0f64; 32];
        let mut hvec = Vec::new();
        let h: &mut [f64] = if k < hbuf.len() {
            &mut hbuf[..=k]
        } else {
            hvec.resize(k + 1, 0.0);
            &mut hvec
        };
        for (i, hi) in h[..k].iter_mut().enumerate() {
            *hi = top(i + 1) - top(i);
        }
        h[k] = zs - top(k);

        let mut best = direct(&v[..=k], h, dist, hw.prefix_max[k]);
        if k + 1 == n {
            return best;
        }

        // Head waves along the top of each faster layer mm below the source:
        // t = Δ·p + Σ_{i<mm} leg_i·η_i, x = Σ_{i<mm} leg_i·p/η_i, where leg_i
        // is the up-going leg (full layer) plus the down-going one from the
        // source. η = sqrt(1/vi² − p²) = sqrt(1 − p²·vi²)/vi, so
        // p·vi / sqrt(1 − p²·vi²) == p/η. Either loop order adds each mm's
        // terms in increasing i, so both give the same bits.
        let leg = |i: usize| {
            let thick = top(i + 1) - top(i);
            if i >= k {
                thick + if i == k { top(k + 1) - zs } else { thick }
            } else {
                thick
            }
        };
        let mut tbuf = [0.0f64; 32];
        let mut xbuf = [0.0f64; 32];
        let (mut tvec, mut xvec) = (Vec::new(), Vec::new());
        let (tt, xx): (&mut [f64], &mut [f64]) = if n <= tbuf.len() {
            (&mut tbuf[..n], &mut xbuf[..n])
        } else {
            tvec.resize(n, 0.0);
            xvec.resize(n, 0.0);
            (&mut tvec, &mut xvec)
        };
        if n - (k + 1) <= FEW_LAYERS_BELOW {
            for mm in k + 1..n {
                if !hw.refr[mm] {
                    continue;
                }
                let p = hw.p[mm];
                let (mut t, mut x) = (dist * p, 0.0);
                for i in 0..mm {
                    let eta = hw.eta[i * n + mm];
                    let leg = leg(i);
                    t += leg * eta;
                    x += leg * p / eta;
                }
                tt[mm] = t;
                xx[mm] = x;
            }
        } else {
            // Every candidate mm's sums advance together, layer by layer
            // (non-refractors too; they are skipped below).
            for (t, &p) in tt[k + 1..].iter_mut().zip(&hw.p[k + 1..]) {
                *t = dist * p;
            }
            for i in 0..n - 1 {
                let lo = (k + 1).max(i + 1);
                let leg = leg(i);
                let row = i * n;
                for (((t, x), &eta), &p) in tt[lo..]
                    .iter_mut()
                    .zip(&mut xx[lo..])
                    .zip(&hw.eta[row + lo..row + n])
                    .zip(&hw.p[lo..])
                {
                    *t += leg * eta;
                    *x += leg * p / eta;
                }
            }
        }
        for mm in k + 1..n {
            if !hw.refr[mm] {
                continue;
            }
            let (t, x, p) = (tt[mm], xx[mm], hw.p[mm]);
            if dist >= x && t < best.time {
                best = Arrival {
                    time: t,
                    dtdd: p,
                    dtdz: -hw.eta[k * n + mm],
                    head: true,
                    takeoff_deg: gomath::min(p * v[k], 1.0).asin().to_degrees(),
                };
            }
        }
        best
    }

    /// Tabulates first arrivals for a surface station on a regular grid,
    /// distance 0..`max_dist` km by `dd` and depth 0..`max_z` km by `dz`
    /// (gdms-eq `Model.NewTable`), rows computed in parallel.
    pub fn table(
        &self,
        max_dist: f64,
        dd: f64,
        max_z: f64,
        dz: f64,
    ) -> Result<LayeredTable, VelocityError> {
        let ok = |v: f64| v.is_finite() && v > 0.0;
        if !(ok(dd) && ok(dz) && ok(max_dist) && ok(max_z)) {
            return Err(VelocityError::InvalidGrid(format!(
                "table spacing and extent must be positive: dist {max_dist}/{dd}, depth {max_z}/{dz}"
            )));
        }
        let (fd, fz) = ((max_dist / dd).trunc(), (max_z / dz).trunc());
        if fd < 1.0 || fz < 1.0 || (fd + 1.0) * (fz + 1.0) > 1e8 {
            return Err(VelocityError::InvalidGrid(format!(
                "table needs 2 to 1e8 nodes per axis product, got {} × {}",
                fd + 1.0,
                fz + 1.0
            )));
        }
        let (nd, nz) = (fd as usize + 1, fz as usize + 1);
        let mut t = LayeredTable {
            dd,
            dz,
            nd,
            nz,
            p: vec![0.0; nd * nz],
            s: vec![0.0; nd * nz],
        };
        t.p.par_chunks_mut(nd)
            .zip(t.s.par_chunks_mut(nd))
            .enumerate()
            .for_each(|(iz, (p, s))| {
                let z = iz as f64 * dz;
                for (id, (p, s)) in p.iter_mut().zip(s).enumerate() {
                    let d = id as f64 * dd;
                    *p = self.travel(Phase::P, d, z, 0.0).time as f32;
                    *s = self.travel(Phase::S, d, z, 0.0).time as f32;
                }
            });
        Ok(t)
    }
}

/// Traces the up-going ray from the bottom of the last leg in `h` through
/// layers of velocity `v` (`v[i]` for thickness `h[i]`) to the surface, `dist`
/// away (gdms-eq `direct`). `vmax` is the fastest of `v` (Go `math.Max`
/// folded from 0: [`Heads::prefix_max`]).
fn direct(v: &[f64], h: &[f64], dist: f64, vmax: f64) -> Arrival {
    let k = v.len() - 1;
    // Closed-form straight ray when the source sits strictly inside the top layer.
    if k == 0 && h[0] > 0.0 {
        let v0 = v[0];
        let h0 = h[0];
        let r = gomath::hypot(dist, h0);
        let (p, t) = if r > 0.0 {
            (dist / (r * v0), r / v0)
        } else {
            (0.0, 0.0)
        };
        return Arrival {
            time: t,
            dtdd: p,
            dtdz: if r > 0.0 { h0 / (r * v0) } else { 1.0 / v0 },
            head: false,
            takeoff_deg: 180.0 - gomath::min(p * v0, 1.0).asin().to_degrees(),
        };
    }
    let x = |p: f64| -> (f64, f64) {
        let (mut x, mut dx) = (0.0, 0.0);
        for (i, &vi) in v.iter().enumerate() {
            let hi = h[i];
            if hi == 0.0 {
                continue;
            }
            let s = p * vi;
            // 1 / c³ == (1 / c) · (1 / c)²: 1 division per layer instead of 2.
            let inv_c = 1.0 / (1.0 - s * s).sqrt();
            let h_inv_c = hi * inv_c;
            x += h_inv_c * s;
            dx += h_inv_c * vi * (inv_c * inv_c);
        }
        (x, dx)
    };
    let (mut p, mut graze) = (0.0, 0.0);
    if dist > 0.0 {
        // Newton on p, safeguarded by bisection over [0, 1/vmax).
        let (mut lo, mut hi) = (0.0, (1.0 - 1e-12) / vmax);
        let (xh, _) = x(hi);
        if xh < dist {
            // Only when the legs at vmax have no thickness — a source on the
            // surface. The ray grazes: the rest of the distance is covered
            // horizontally at vmax.
            p = hi;
            graze = (dist - xh) / vmax;
        } else {
            // Start from the straight line through a uniform medium at vmax.
            let mut zt = 0.0;
            for &hh in h {
                zt += hh;
            }
            p = dist / gomath::hypot(dist, zt) / vmax;
            for _ in 0..60 {
                let (xv, dxv) = x(p);
                let f = xv - dist;
                if f.abs() < 1e-7 {
                    break;
                }
                if f > 0.0 {
                    hi = p;
                } else {
                    lo = p;
                }
                let mut np = p - f / dxv;
                if !(np > lo && np < hi) {
                    np = 0.5 * (lo + hi);
                }
                p = np;
            }
        }
    }
    let mut t = graze;
    for (i, &vi) in v.iter().enumerate() {
        t += h[i] / (vi * (1.0 - p * p * vi * vi).sqrt());
    }
    let vk = v[k];
    Arrival {
        time: t,
        dtdd: p,
        dtdz: gomath::max(1.0 / (vk * vk) - p * p, 0.0).sqrt(),
        head: false,
        takeoff_deg: 180.0 - gomath::min(p * vk, 1.0).asin().to_degrees(),
    }
}

fn parse_num(origin: &str, line: usize, field: &str) -> Result<f64, VelocityError> {
    field
        .parse::<f64>()
        .map_err(|e| VelocityError::parse(origin, line, format!("{field:?}: {e}")))
}

/// Travel times on a regular (depth, distance) grid for a surface station,
/// for bulk lookups where interpolation error is far below the use's
/// tolerance (gdms-eq `velmodel.Table`). Values are stored as `f32`.
#[derive(Clone, Debug, PartialEq)]
pub struct LayeredTable {
    dd: f64,
    dz: f64,
    nd: usize,
    nz: usize,
    p: Vec<f32>,
    s: Vec<f32>,
}

impl LayeredTable {
    /// Interpolates bilinearly, clamping to the grid (gdms-eq `Table.Lookup`).
    /// NaN inputs give NaN.
    pub fn lookup(&self, phase: Phase, dist: f64, z: f64) -> f64 {
        if dist.is_nan() || z.is_nan() {
            return f64::NAN;
        }
        let g = match phase {
            Phase::P => &self.p,
            Phase::S => &self.s,
        };
        let fd = gomath::min(
            gomath::max(dist / self.dd, 0.0),
            (self.nd - 1) as f64 - 1e-9,
        );
        let fz = gomath::min(gomath::max(z / self.dz, 0.0), (self.nz - 1) as f64 - 1e-9);
        let (id, iz) = (fd as usize, fz as usize);
        let (ad, az) = (fd - id as f64, fz - iz as f64);
        let r0 = iz * self.nd;
        let r1 = r0 + self.nd;
        let a = f64::from(g[r0 + id]) * (1.0 - ad) + f64::from(g[r0 + id + 1]) * ad;
        let b = f64::from(g[r1 + id]) * (1.0 - ad) + f64::from(g[r1 + id + 1]) * ad;
        a * (1.0 - az) + b * az
    }

    /// The stored value at node (distance index, depth index), s.
    pub fn node(&self, phase: Phase, id: usize, iz: usize) -> Option<f32> {
        if id >= self.nd || iz >= self.nz {
            return None;
        }
        let g = match phase {
            Phase::P => &self.p,
            Phase::S => &self.s,
        };
        Some(g[iz * self.nd + id])
    }

    /// Distance and depth spacing, km.
    pub fn spacing(&self) -> (f64, f64) {
        (self.dd, self.dz)
    }

    /// Number of distance and depth nodes.
    pub fn dims(&self) -> (usize, usize) {
        (self.nd, self.nz)
    }
}

impl TravelTimeModel for LayeredModel {
    fn name(&self) -> &str {
        &self.name
    }

    /// The 1-D first arrival over the great-circle distance; ∂t/∂x and ∂t/∂y
    /// are −(dt/dΔ)·(sin az, cos az) with az the source→station azimuth, as
    /// HypoGo's Geiger uses them. `None` for non-finite inputs.
    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        let inputs = [
            src.lat,
            src.lon,
            src.depth_km,
            rcv.lat,
            rcv.lon,
            rcv.elev_km,
        ];
        if !inputs.iter().all(|v| v.is_finite()) {
            return None;
        }
        let (dist, saz, caz) = geo::distance_and_azimuth_unit(src.lat, src.lon, rcv.lat, rcv.lon);
        let a = self.travel(phase, dist, src.depth_km, rcv.elev_km);
        if !a.time.is_finite() {
            return None;
        }
        let (dtdx, dtdy) = if dist > 0.0 {
            (-a.dtdd * saz, -a.dtdd * caz)
        } else {
            (0.0, 0.0)
        };
        Some(TravelTime {
            time: a.time,
            dtdx,
            dtdy,
            dtdz: a.dtdz,
            takeoff_deg: a.takeoff_deg,
        })
    }
}
