//! Factored-eikonal fast marching (gdms-eq `tt3d/march.go`; Fomel, Luo &
//! Zhao 2009, with the fast-marching scheme of Treister & Haber 2016).

use crate::error::VelocityError;

use super::model::bracket;

/// A Cartesian grid: `x` and `y` uniform at spacing `h`, `z` at the given
/// levels (increasing, spacing free). Node (i, j, k) is at index
/// (k·ny + j)·nx + i.
#[derive(Clone, Debug, PartialEq)]
pub struct MarchGrid {
    /// Nodes along x.
    pub nx: usize,
    /// Nodes along y.
    pub ny: usize,
    /// x of node i = 0, km.
    pub x0: f64,
    /// y of node j = 0, km.
    pub y0: f64,
    /// Horizontal spacing, km.
    pub h: f64,
    /// Levels, km, strictly increasing.
    pub z: Vec<f64>,
}

impl MarchGrid {
    /// Number of nodes.
    pub fn size(&self) -> usize {
        self.nx * self.ny * self.z.len()
    }

    /// Index of node (i, j, k).
    pub fn index(&self, i: usize, j: usize, k: usize) -> usize {
        (k * self.ny + j) * self.nx + i
    }

    /// Checks the grid is usable: at least 2 nodes along every axis, a
    /// positive finite spacing, finite strictly increasing levels, and at most
    /// `i32::MAX` nodes (the heap stores 32-bit indices, as in gdms-eq).
    pub fn validate(&self) -> Result<(), VelocityError> {
        let err = |m: String| Err(VelocityError::InvalidGrid(m));
        if self.nx < 2 || self.ny < 2 || self.z.len() < 2 {
            return err(format!(
                "need ≥ 2 nodes per axis, have {}×{}×{}",
                self.nx,
                self.ny,
                self.z.len()
            ));
        }
        if !(self.h.is_finite() && self.h > 0.0 && self.x0.is_finite() && self.y0.is_finite()) {
            return err(format!(
                "bad origin or spacing: x0 {} y0 {} h {}",
                self.x0, self.y0, self.h
            ));
        }
        if !self.z.iter().all(|v| v.is_finite()) || self.z.windows(2).any(|w| w[1] <= w[0]) {
            return err("levels must be finite and strictly increasing".into());
        }
        let n = self
            .nx
            .checked_mul(self.ny)
            .and_then(|v| v.checked_mul(self.z.len()));
        match n {
            Some(n) if n <= i32::MAX as usize => Ok(()),
            _ => err(format!(
                "too many nodes: {}×{}×{}",
                self.nx,
                self.ny,
                self.z.len()
            )),
        }
    }
}

const FAR: u8 = 0;
const TRIAL: u8 = 1;
const ACCEPTED: u8 = 2;

#[derive(Clone, Copy)]
struct Item {
    t: f64,
    idx: i32,
}

#[derive(Clone, Copy, Default)]
struct Axis {
    tn: f64,
    sig: f64,
    c0: f64,
    cn: f64,
    p: f64,
}

struct Marcher<'a> {
    g: &'a MarchGrid,
    s: &'a [f32],  // slowness per node, s/km
    tau: Vec<f32>, // T / (s0·r)
    st: Vec<u8>,   // FAR / TRIAL / ACCEPTED
    pos: Vec<i32>, // heap position of a trial node
    hp: Vec<Item>,
    sx: f64,
    sy: f64,
    sz: f64,
    s0: f64,
    nxy: usize,
}

/// Solves the factored eikonal equation |∇T| = s for first-arrival times
/// from the node nearest (`sx`, `sy`, `sz`), and returns T at every node, s
/// (`f32`, +∞ where unreached). `slow` is the slowness at every node, s/km.
///
/// T = T₀·τ with T₀ = s₀·|x − x_s| and s₀ the slowness at the source; the
/// fast-marching update solves Σ_d (∂_dT)² = s² with ∂_dT = T₀·∂_dτ + τ·∂_dT₀
/// and ∂_dτ a one-sided difference toward the accepted neighbour that arrived
/// first along axis d (Godunov upwinding; an axis with none contributes 0),
/// dropping axes, latest neighbour first, until every used difference points
/// upwind and no used neighbour arrived after the node. Where the neighbour
/// beyond is accepted and earlier still, the second-order one-sided
/// difference is used.
///
/// The source is moved to its nearest node: it is the march's only seed, and
/// then along every axis the neighbour nearer the source is the one that
/// arrives first, which makes the scheme exact in a uniform medium.
pub fn march(
    grid: &MarchGrid,
    slow: &[f32],
    sx: f64,
    sy: f64,
    sz: f64,
) -> Result<Vec<f32>, VelocityError> {
    grid.validate()?;
    let n = grid.size();
    if slow.len() != n {
        return Err(VelocityError::InvalidGrid(format!(
            "{} slownesses for {n} nodes",
            slow.len()
        )));
    }
    let g = grid;
    let fi = ((sx - g.x0) / g.h).round();
    let fj = ((sy - g.y0) / g.h).round();
    if !(fi >= 0.0 && fj >= 0.0 && fi < g.nx as f64 && fj < g.ny as f64 && sz.is_finite()) {
        return Err(VelocityError::InvalidGrid(format!(
            "source ({sx}, {sy}, {sz}) is outside the grid"
        )));
    }
    let (si, sj) = (fi as usize, fj as usize);
    let (mut sk, _) = bracket(&g.z, sz);
    if (g.z[sk + 1] - sz).abs() < (g.z[sk] - sz).abs() {
        sk += 1;
    }
    let src = g.index(si, sj, sk);
    let mut m = Marcher {
        g,
        s: slow,
        tau: vec![f32::INFINITY; n],
        st: vec![FAR; n],
        pos: vec![0; n],
        hp: Vec::new(),
        sx: g.x0 + si as f64 * g.h,
        sy: g.y0 + sj as f64 * g.h,
        sz: g.z[sk],
        s0: f64::from(slow[src]),
        nxy: g.nx * g.ny,
    };
    m.tau[src] = 1.0;
    m.st[src] = ACCEPTED;
    m.relax(src);
    while !m.hp.is_empty() {
        let idx = m.pop() as usize;
        m.st[idx] = ACCEPTED;
        m.relax(idx);
    }
    // τ → T in place without integer division per node.
    let mut tau = std::mem::take(&mut m.tau);
    let (nx, ny, nz) = (g.nx, g.ny, g.z.len());
    let mut idx = 0usize;
    for k in 0..nz {
        let dz = g.z[k] - m.sz;
        let dz2 = dz * dz;
        for j in 0..ny {
            let dy = g.y0 + j as f64 * g.h - m.sy;
            let dyz2 = dy * dy + dz2;
            for i in 0..nx {
                let dx = g.x0 + i as f64 * g.h - m.sx;
                let t0 = m.s0 * (dx * dx + dyz2).sqrt();
                tau[idx] = (t0 * f64::from(tau[idx])) as f32;
                idx += 1;
            }
        }
    }
    Ok(tau)
}

impl Marcher<'_> {
    #[inline]
    fn coords(&self, idx: usize) -> (usize, usize, usize) {
        let k = idx / self.nxy;
        let r = idx - k * self.nxy;
        let j = r / self.g.nx;
        (r - j * self.g.nx, j, k)
    }

    /// Offers every neighbour of a newly accepted node a new time.
    fn relax(&mut self, idx: usize) {
        let (i, j, k) = self.coords(idx);
        let (nx, ny, nz) = (self.g.nx, self.g.ny, self.g.z.len());
        if i > 0 {
            self.try_node(i - 1, j, k);
        }
        if i + 1 < nx {
            self.try_node(i + 1, j, k);
        }
        if j > 0 {
            self.try_node(i, j - 1, k);
        }
        if j + 1 < ny {
            self.try_node(i, j + 1, k);
        }
        if k > 0 {
            self.try_node(i, j, k - 1);
        }
        if k + 1 < nz {
            self.try_node(i, j, k + 1);
        }
    }

    #[inline]
    fn try_node(&mut self, ni: usize, nj: usize, nk: usize) {
        let nb = self.g.index(ni, nj, nk);
        if self.st[nb] == ACCEPTED {
            return;
        }
        let (tau, t) = self.solve(ni, nj, nk);
        if tau == f64::INFINITY {
            return;
        }
        match self.st[nb] {
            FAR => {
                self.tau[nb] = tau as f32;
                self.st[nb] = TRIAL;
                self.push(Item { t, idx: nb as i32 });
            }
            TRIAL => {
                let p = self.pos[nb] as usize;
                if t < self.hp[p].t {
                    self.tau[nb] = tau as f32;
                    self.decrease(p, t);
                }
            }
            _ => {}
        }
    }

    /// One side of an axis: the neighbour one step away (`n1`, spacing `h1`)
    /// and, two steps away, `n2` (`h2` beyond `n1`); `u` is the axis's
    /// direction toward them.
    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn side(
        &self,
        d: [f64; 3],
        p: f64,
        sig: f64,
        n1: Option<usize>,
        n2: Option<usize>,
        h1: f64,
        h2: f64,
        u: [f64; 3],
    ) -> Option<Axis> {
        let n1 = n1.filter(|&n| self.st[n] == ACCEPTED)?;
        let nb_t0 = |ddx: f64, ddy: f64, ddz: f64| {
            self.s0
                * ((d[0] + ddx) * (d[0] + ddx)
                    + (d[1] + ddy) * (d[1] + ddy)
                    + (d[2] + ddz) * (d[2] + ddz))
                    .sqrt()
        };
        let tau1 = f64::from(self.tau[n1]);
        let t1 = nb_t0(u[0] * h1, u[1] * h1, u[2] * h1) * tau1;
        let mut a = Axis {
            tn: t1,
            sig,
            c0: 1.0 / h1,
            cn: tau1 / h1,
            p,
        };
        if let Some(n2) = n2.filter(|&n| self.st[n] == ACCEPTED) {
            let tau2 = f64::from(self.tau[n2]);
            let t2 = nb_t0(u[0] * (h1 + h2), u[1] * (h1 + h2), u[2] * (h1 + h2)) * tau2;
            if t2 <= t1 {
                let w0 = (2.0 * h1 + h2) / (h1 * (h1 + h2));
                let w1 = (h1 + h2) / (h1 * h2);
                let w2 = h1 / (h2 * (h1 + h2));
                a.c0 = w0;
                a.cn = w1 * tau1 - w2 * tau2;
            }
        }
        Some(a)
    }

    /// The factored upwind update `(tau, t0 * tau)` at node (i, j, k) from its
    /// accepted neighbours; `(+∞, +∞)` when no consistent one exists.
    fn solve(&self, i: usize, j: usize, k: usize) -> (f64, f64) {
        let g = self.g;
        let (x, y, z) = (g.x0 + i as f64 * g.h, g.y0 + j as f64 * g.h, g.z[k]);
        let (dx, dy, dz) = (x - self.sx, y - self.sy, z - self.sz);
        let r = (dx * dx + dy * dy + dz * dz).sqrt();
        if r < 1e-12 {
            return (1.0, self.s0 * r);
        }
        let t0 = self.s0 * r;
        let p = [self.s0 * dx / r, self.s0 * dy / r, self.s0 * dz / r];
        let d = [dx, dy, dz];
        let idx = g.index(i, j, k);
        let mut ax = [Axis::default(); 3];
        let mut na = 0;
        // One axis: the accepted neighbour with the earlier arrival, if any.
        let mut consider = |am: Option<Axis>, ap: Option<Axis>| match (am, ap) {
            (Some(m), None) => {
                ax[na] = m;
                na += 1;
            }
            (Some(m), Some(pp)) => {
                ax[na] = if m.tn <= pp.tn { m } else { pp };
                na += 1;
            }
            (None, Some(pp)) => {
                ax[na] = pp;
                na += 1;
            }
            (None, None) => {}
        };
        let h = g.h;
        let (nx, ny, nz, nxy) = (g.nx, g.ny, g.z.len(), self.nxy);
        let at = |ok: bool, n: usize| ok.then_some(n);
        consider(
            self.side(
                d,
                p[0],
                1.0,
                at(i > 0, idx.wrapping_sub(1)),
                at(i > 1, idx.wrapping_sub(2)),
                h,
                h,
                [-1.0, 0.0, 0.0],
            ),
            self.side(
                d,
                p[0],
                -1.0,
                at(i + 1 < nx, idx + 1),
                at(i + 2 < nx, idx + 2),
                h,
                h,
                [1.0, 0.0, 0.0],
            ),
        );
        consider(
            self.side(
                d,
                p[1],
                1.0,
                at(j > 0, idx.wrapping_sub(nx)),
                at(j > 1, idx.wrapping_sub(2 * nx)),
                h,
                h,
                [0.0, -1.0, 0.0],
            ),
            self.side(
                d,
                p[1],
                -1.0,
                at(j + 1 < ny, idx + nx),
                at(j + 2 < ny, idx + 2 * nx),
                h,
                h,
                [0.0, 1.0, 0.0],
            ),
        );
        let ki = k as isize;
        let hz = |a: isize, b: isize| {
            let n = nz as isize;
            if a < 0 || b < 0 || a >= n || b >= n {
                1.0
            } else {
                (g.z[b as usize] - g.z[a as usize]).abs()
            }
        };
        consider(
            self.side(
                d,
                p[2],
                1.0,
                at(k > 0, idx.wrapping_sub(nxy)),
                at(k > 1, idx.wrapping_sub(2 * nxy)),
                hz(ki - 1, ki),
                hz(ki - 2, ki - 1),
                [0.0, 0.0, -1.0],
            ),
            self.side(
                d,
                p[2],
                -1.0,
                at(k + 1 < nz, idx + nxy),
                at(k + 2 < nz, idx + 2 * nxy),
                hz(ki, ki + 1),
                hz(ki + 1, ki + 2),
                [0.0, 0.0, 1.0],
            ),
        );
        if na == 0 {
            return (f64::INFINITY, f64::INFINITY);
        }
        // Earliest neighbour first.
        for a in 1..na {
            let mut b = a;
            while b > 0 && ax[b].tn < ax[b - 1].tn {
                ax.swap(b, b - 1);
                b -= 1;
            }
        }
        let s = f64::from(self.s[idx]);
        let mut aa = [0.0; 3];
        let mut bb = [0.0; 3];
        for q in 0..na {
            aa[q] = ax[q].sig * t0 * ax[q].c0 + ax[q].p;
            bb[q] = ax[q].sig * t0 * ax[q].cn;
        }
        for used in (1..=na).rev() {
            let (mut aa_sum, mut b_sum, mut c_sum) = (0.0, 0.0, -s * s);
            for q in 0..used {
                aa_sum += aa[q] * aa[q];
                b_sum += aa[q] * bb[q];
                c_sum += bb[q] * bb[q];
            }
            let disc = b_sum * b_sum - aa_sum * c_sum;
            if disc >= 0.0 && aa_sum > 0.0 {
                let tau = (b_sum + disc.sqrt()) / aa_sum;
                let t = t0 * tau;
                let ok = (0..used)
                    .all(|q| !(ax[q].sig * (aa[q] * tau - bb[q]) < -1e-12 || t < ax[q].tn - 1e-9));
                if ok {
                    return (tau, t);
                }
            }
        }
        (f64::INFINITY, f64::INFINITY)
    }

    // Binary min-heap on t, with positions for decrease-key.

    fn push(&mut self, it: Item) {
        self.hp.push(it);
        let last = self.hp.len() - 1;
        self.pos[it.idx as usize] = last as i32;
        self.up(last);
    }

    fn pop(&mut self) -> i32 {
        let top = self.hp[0].idx;
        let last = self.hp.len() - 1;
        self.hp[0] = self.hp[last];
        self.pos[self.hp[0].idx as usize] = 0;
        self.hp.truncate(last);
        if last > 0 {
            self.down(0);
        }
        top
    }

    fn decrease(&mut self, p: usize, t: f64) {
        self.hp[p].t = t;
        self.up(p);
    }

    fn up(&mut self, mut p: usize) {
        while p > 0 {
            let q = (p - 1) / 2;
            if self.hp[q].t <= self.hp[p].t {
                return;
            }
            self.hp.swap(p, q);
            self.pos[self.hp[p].idx as usize] = p as i32;
            self.pos[self.hp[q].idx as usize] = q as i32;
            p = q;
        }
    }

    fn down(&mut self, mut p: usize) {
        let n = self.hp.len();
        loop {
            let l = 2 * p + 1;
            if l >= n {
                return;
            }
            let mut c = l;
            let r = l + 1;
            if r < n && self.hp[r].t < self.hp[l].t {
                c = r;
            }
            if self.hp[p].t <= self.hp[c].t {
                return;
            }
            self.hp.swap(p, c);
            self.pos[self.hp[p].idx as usize] = p as i32;
            self.pos[self.hp[c].idx as usize] = c as i32;
            p = c;
        }
    }
}
