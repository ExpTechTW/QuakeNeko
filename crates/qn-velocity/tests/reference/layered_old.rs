//! Verbatim copy of `LayeredModel::travel` / `direct` (and the `gomath`
//! helpers they use) before the head-wave precompute (B8). The reference the
//! bitwise and timing tests compare the library against. Do not edit.

#![allow(dead_code)]

use qn_core::Phase;
use qn_velocity::{Arrival, LayeredModel};

mod gomath {
    pub fn hypot(p: f64, q: f64) -> f64 {
        let (mut p, mut q) = (p.abs(), q.abs());
        if p == f64::INFINITY || q == f64::INFINITY {
            return f64::INFINITY;
        }
        if p.is_nan() || q.is_nan() {
            return f64::NAN;
        }
        if p < q {
            std::mem::swap(&mut p, &mut q);
        }
        if p == 0.0 {
            return 0.0;
        }
        q /= p;
        p * (1.0 + q * q).sqrt()
    }

    /// Go's `math.Max`: NaN-propagating, `+0` over `-0`.
    pub fn max(x: f64, y: f64) -> f64 {
        if x == f64::INFINITY || y == f64::INFINITY {
            return f64::INFINITY;
        }
        if x.is_nan() || y.is_nan() {
            return f64::NAN;
        }
        if x == 0.0 && x == y {
            return if x.is_sign_negative() { y } else { x };
        }
        if x > y { x } else { y }
    }

    /// Go's `math.Min`: NaN-propagating, `-0` over `+0`.
    pub fn min(x: f64, y: f64) -> f64 {
        if x == f64::NEG_INFINITY || y == f64::NEG_INFINITY {
            return f64::NEG_INFINITY;
        }
        if x.is_nan() || y.is_nan() {
            return f64::NAN;
        }
        if x == 0.0 && x == y {
            return if x.is_sign_negative() { x } else { y };
        }
        if x < y { x } else { y }
    }
}

pub struct OldModel {
    top: Vec<f64>,
    vp: Vec<f64>,
    vs: Vec<f64>,
    inv_vp2: Vec<f64>,
    inv_vs2: Vec<f64>,
}

impl OldModel {
    pub fn new(m: &LayeredModel) -> Self {
        let layers = m.layers();
        let top: Vec<f64> = layers.iter().map(|l| l.top_km).collect();
        let vp: Vec<f64> = layers.iter().map(|l| l.vp).collect();
        let vs: Vec<f64> = layers.iter().map(|l| l.vs).collect();
        let inv_vp2 = vp.iter().map(|&v| 1.0 / (v * v)).collect();
        let inv_vs2 = vs.iter().map(|&v| 1.0 / (v * v)).collect();
        Self {
            top,
            vp,
            vs,
            inv_vp2,
            inv_vs2,
        }
    }

    /// `LayeredModel::table`'s node loop before B8 (validation omitted):
    /// rows collected in parallel, then copied into one table per phase.
    pub fn table(&self, max_dist: f64, dd: f64, max_z: f64, dz: f64) -> (Vec<f32>, Vec<f32>) {
        use rayon::prelude::*;
        let (fd, fz) = ((max_dist / dd).trunc(), (max_z / dz).trunc());
        let (nd, nz) = (fd as usize + 1, fz as usize + 1);
        let rows: Vec<(Vec<f32>, Vec<f32>)> = (0..nz)
            .into_par_iter()
            .map(|iz| {
                let z = iz as f64 * dz;
                let mut p = Vec::with_capacity(nd);
                let mut s = Vec::with_capacity(nd);
                for id in 0..nd {
                    let d = id as f64 * dd;
                    p.push(self.travel(Phase::P, d, z, 0.0).time as f32);
                    s.push(self.travel(Phase::S, d, z, 0.0).time as f32);
                }
                (p, s)
            })
            .collect();
        let (mut tp, mut ts) = (Vec::with_capacity(nd * nz), Vec::with_capacity(nd * nz));
        for (p, s) in rows {
            tp.extend(p);
            ts.extend(s);
        }
        (tp, ts)
    }

    fn velocities(&self, phase: Phase) -> (&[f64], &[f64]) {
        match phase {
            Phase::P => (&self.vp, &self.inv_vp2),
            Phase::S => (&self.vs, &self.inv_vs2),
        }
    }

    pub fn travel(&self, phase: Phase, dist_km: f64, depth_km: f64, elev_km: f64) -> Arrival {
        let (v, inv_v2) = self.velocities(phase);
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

        let mut best = direct(&v[..=k], h, dist);

        // Head waves along the top of each faster layer below the source.
        let mut vmax = 0.0;
        for &vi in &v[..=k] {
            vmax = gomath::max(vmax, vi);
        }
        for (mm, &vm) in v.iter().enumerate().skip(k + 1) {
            if vm <= vmax {
                vmax = gomath::max(vmax, vm);
                continue;
            }
            let p = 1.0 / vm;
            let p2 = p * p;
            let (mut t, mut x) = (dist * p, 0.0);
            let mut eta_k = 0.0;
            for (i, &iv2) in inv_v2[..mm].iter().enumerate() {
                // Up-going leg (full layer) plus down-going leg from source.
                // Since η = sqrt(1/vi² - p²) = sqrt(1 - p²·vi²)/vi,
                // p·vi / sqrt(1 - p²·vi²) == p / η (1 sqrt instead of 3).
                let thick = top(i + 1) - top(i);
                let eta = (iv2 - p2).sqrt();
                if i == k {
                    eta_k = eta;
                }
                let leg = if i >= k {
                    thick + if i == k { top(k + 1) - zs } else { thick }
                } else {
                    thick
                };
                t += leg * eta;
                x += leg * p / eta;
            }
            if dist >= x && t < best.time {
                best = Arrival {
                    time: t,
                    dtdd: p,
                    dtdz: -eta_k,
                    head: true,
                    takeoff_deg: gomath::min(p * v[k], 1.0).asin().to_degrees(),
                };
            }
            vmax = vm;
        }
        best
    }
}

fn direct(v: &[f64], h: &[f64], dist: f64) -> Arrival {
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
    let mut vmax = 0.0;
    for &vi in v {
        vmax = gomath::max(vmax, vi);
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
