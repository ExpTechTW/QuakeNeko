//! Factored-eikonal fast marching (gdms-eq `tt3d/march.go`; Fomel, Luo &
//! Zhao 2009, with the fast-marching scheme of Treister & Haber 2016).

use crate::error::VelocityError;

use super::model::bracket;

/// A Cartesian grid: `x` and `y` uniform at spacing `h`, `z` at the given
/// levels (increasing, spacing free). Node (i, j, k) is at index
/// (j·nx + i)·nz + k: a column of levels is contiguous, and the wavefront,
/// a curtain around the source, stays in the cache.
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
        (j * self.nx + i) * self.z.len() + k
    }

    /// Checks the grid is usable: at least 2 nodes along every axis, a
    /// positive finite spacing, finite strictly increasing levels, and at most
    /// `i32::MAX` nodes (as in gdms-eq).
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

/// One-sided difference weights from a node to its neighbours one and two
/// steps away on one side of an axis.
#[derive(Clone, Copy, Default)]
struct Step {
    /// Signed distances to them, km.
    delta1: f64,
    delta2: f64,
    /// First-order weight.
    inv_h1: f64,
    /// Second-order weights of the node and of both neighbours.
    w0: f64,
    w1: f64,
    w2: f64,
}

impl Step {
    /// Toward neighbours `h1` and then `h2` km away (`h2` is `None` at the
    /// grid's edge, where only the first-order weight is used).
    fn new(h1: f64, h2: Option<f64>, sign: f64) -> Self {
        let mut st = Self {
            delta1: sign * h1,
            inv_h1: 1.0 / h1,
            ..Self::default()
        };
        if let Some(h2) = h2 {
            let h12 = h1 + h2;
            st.delta2 = sign * h12;
            st.w0 = (2.0 * h1 + h2) / (h1 * h12);
            st.w1 = h12 / (h1 * h2);
            st.w2 = h1 / (h2 * h12);
        }
        st
    }

    /// [`Self::new`] at the uniform spacing `h`: w0 = 3/2h, w1 = 2/h, w2 = 1/2h.
    fn uniform(h: f64, sign: f64) -> Self {
        let inv_h = 1.0 / h;
        Self {
            delta1: sign * h,
            delta2: sign * 2.0 * h,
            inv_h1: inv_h,
            w0: 1.5 * inv_h,
            w1: 2.0 * inv_h,
            w2: 0.5 * inv_h,
        }
    }
}

/// One axis of the grid as the march sees it.
struct Axis {
    /// Index distance between neighbours.
    stride: usize,
    /// Coordinates less the source's, km.
    offset: Vec<f64>,
    /// Steps toward the lower and the upper neighbours, per node; a single
    /// entry when the spacing is uniform.
    steps: Vec<[Step; 2]>,
}

/// What one axis contributes to the update: its difference is a·τ − b,
/// positive when it points upwind.
#[derive(Clone, Copy)]
struct Upwind {
    /// The neighbour's arrival, s; +∞ (with `a` and `b` 0) when neither
    /// neighbour is accepted.
    tn: f64,
    a: f64,
    b: f64,
}

/// The solved field: τ = T / T₀ per node.
pub(crate) struct Marched {
    axes: [Axis; 3],
    nx: usize,
    /// Slowness at the source.
    s0: f64,
    /// τ, negated once a node is accepted; +∞ before any neighbour has
    /// offered it a time.
    tau: Vec<f64>,
}

impl Marched {
    /// The first arrival at node (i, j, k), s; +∞ where unreached.
    pub(crate) fn time(&self, i: usize, j: usize, k: usize) -> f32 {
        let [x, y, z] = &self.axes;
        let (dx, dy, dz) = (x.offset[i], y.offset[j], z.offset[k]);
        let t0 = self.s0 * (dx * dx + (dy * dy + dz * dz)).sqrt();
        (t0 * self.tau[(j * self.nx + i) * z.offset.len() + k].abs()) as f32
    }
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
    let m = solve(grid, slow, sx, sy, sz)?;
    let mut t = Vec::with_capacity(grid.size());
    for j in 0..grid.ny {
        for i in 0..grid.nx {
            t.extend((0..grid.z.len()).map(|k| m.time(i, j, k)));
        }
    }
    Ok(t)
}

/// [`march`], leaving the times to be read node by node.
pub(crate) fn solve(
    g: &MarchGrid,
    slow: &[f32],
    sx: f64,
    sy: f64,
    sz: f64,
) -> Result<Marched, VelocityError> {
    g.validate()?;
    let n = g.size();
    if slow.len() != n {
        return Err(VelocityError::InvalidGrid(format!(
            "{} slownesses for {n} nodes",
            slow.len()
        )));
    }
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
    let nz = g.z.len();
    let uniform = |origin: f64, n: usize, source: usize, stride: usize| {
        let s = origin + source as f64 * g.h;
        Axis {
            stride,
            offset: (0..n).map(|i| origin + i as f64 * g.h - s).collect(),
            steps: vec![[Step::uniform(g.h, -1.0), Step::uniform(g.h, 1.0)]],
        }
    };
    // The spacing between levels k and k + 1.
    let dz: Vec<f64> = g.z.windows(2).map(|w| w[1] - w[0]).collect();
    // A front node is about one step's travel time behind its neighbours.
    let h_max = dz.iter().copied().fold(g.h, f64::max);
    let s_mean = slow.iter().map(|&s| f64::from(s)).sum::<f64>() / n as f64;
    let mut m = Marcher {
        s: slow,
        front: Front::new(s_mean * h_max),
        f: Marched {
            axes: [
                uniform(g.x0, g.nx, si, nz),
                uniform(g.y0, g.ny, sj, nz * g.nx),
                Axis {
                    stride: 1,
                    offset: g.z.iter().map(|z| z - g.z[sk]).collect(),
                    steps: (0..nz)
                        .map(|k| {
                            let side = |h1: Option<&f64>, h2: Option<&f64>, sign| {
                                h1.map_or(Step::default(), |&h1| Step::new(h1, h2.copied(), sign))
                            };
                            let at = |back: usize| k.checked_sub(back).and_then(|q| dz.get(q));
                            [
                                side(at(1), at(2), -1.0),
                                side(dz.get(k), dz.get(k + 1), 1.0),
                            ]
                        })
                        .collect(),
                },
            ],
            nx: g.nx,
            s0: f64::from(slow[src]),
            tau: vec![f64::INFINITY; n],
        },
    };
    m.f.tau[src] = -1.0;
    m.relax(src);
    while let Some(idx) = m.front.pop(&m.f.tau) {
        m.f.tau[idx] = -f64::from(m.f.tau[idx] as f32);
        m.relax(idx);
    }
    Ok(m.f)
}

/// The offered times, handed out earliest first. Exactly equal times go by
/// node index, not in the order of gdms-eq's heap: in a medium with such ties
/// the times can differ from gdms-eq's, but the tables of the shipped models
/// come out the same byte for byte. Only the current slice of time is kept
/// sorted; the later ones are plain lists, so most offers are an append, and
/// those a better offer has overtaken are dropped before they are ever sorted.
struct Front {
    /// The offers before slice `next`, latest first: the time's bits (times
    /// are positive, so they sort as the times do) above the node's index.
    now: Vec<u128>,
    /// Slice `b`'s offers are in list `b % SLICES`.
    later: Vec<Vec<u128>>,
    next: usize,
    per_s: f64,
}

/// Time slices the front spreads over.
const SLICES: usize = 1024;

impl Front {
    /// A front whose offers are normally within `spread` s of each other
    /// (any value gives the same order).
    fn new(spread: f64) -> Self {
        let per_s = SLICES as f64 / spread;
        Self {
            now: Vec::new(),
            later: vec![Vec::new(); SLICES],
            next: 0,
            per_s: if per_s.is_finite() { per_s } else { 0.0 },
        }
    }

    fn slice(&self, offer: u128) -> usize {
        (f64::from_bits((offer >> 64) as u64) * self.per_s).min(1e15) as usize
    }

    fn push(&mut self, t: f64, idx: usize) {
        let offer = u128::from(t.to_bits()) << 64 | idx as u128;
        let b = self.slice(offer);
        if b < self.next {
            let at = self.now.partition_point(|&o| o > offer);
            self.now.insert(at, offer);
        } else {
            self.later[b % SLICES].push(offer);
        }
    }

    /// The node offered the earliest time, less the accepted ones (`tau`
    /// tells them).
    fn pop(&mut self, tau: &[f64]) -> Option<usize> {
        let open = |offer: u128| tau[offer as u32 as usize] > 0.0;
        loop {
            while let Some(offer) = self.now.pop() {
                if open(offer) {
                    return Some(offer as u32 as usize);
                }
            }
            let lap = self.next + SLICES;
            while self.now.is_empty() && self.next < lap {
                let mut list = std::mem::take(&mut self.later[self.next % SLICES]);
                self.next += 1;
                self.now.resize(list.len(), 0);
                let mut n = 0;
                list.retain(|&offer| {
                    self.now[n] = offer;
                    let due = self.slice(offer) < self.next;
                    n += usize::from(open(offer) & due);
                    !due
                });
                self.now.truncate(n);
                self.now.sort_unstable_by(|a, b| b.cmp(a));
                // Offers a whole lap away stay in their list.
                self.later[(self.next - 1) % SLICES] = list;
            }
            if self.now.is_empty() {
                // Nothing within a lap: on to the earliest slice there is.
                let offers = self.later.iter().flatten();
                self.next = offers.map(|&offer| self.slice(offer)).min()?;
            }
        }
    }
}

struct Marcher<'a> {
    /// Slowness per node, s/km.
    s: &'a [f32],
    f: Marched,
    front: Front,
}

impl Marcher<'_> {
    /// Offers every neighbour of a newly accepted node a new time.
    fn relax(&mut self, idx: usize) {
        let nz = self.f.axes[2].offset.len();
        let (column, k) = (idx / nz, idx % nz);
        let pos = [column % self.f.nx, column / self.f.nx, k];
        for a in 0..3 {
            let (stride, n) = (self.f.axes[a].stride, self.f.axes[a].offset.len());
            if pos[a] > 0 {
                let mut q = pos;
                q[a] -= 1;
                self.offer(q, idx - stride);
            }
            if pos[a] + 1 < n {
                let mut q = pos;
                q[a] += 1;
                self.offer(q, idx + stride);
            }
        }
    }

    /// The factored upwind update of node `idx` at `pos` from its accepted
    /// neighbours, kept when it is earlier than what the node has.
    #[inline]
    fn offer(&mut self, pos: [usize; 3], idx: usize) {
        let tau = &self.f.tau[..];
        let old = tau[idx];
        if old < 0.0 {
            return;
        }
        let (s0, axes) = (self.f.s0, &self.f.axes);
        let d: [f64; 3] = std::array::from_fn(|a| axes[a].offset[pos[a]]);
        let r2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
        let r = r2.sqrt();
        let t0 = s0 * r;
        let s0_over_r = s0 / r;
        let mut up: [Upwind; 3] = std::array::from_fn(|q| {
            let (axis, d) = (&axes[q], d[q]);
            let (i, n, stride) = (pos[q], axis.offset.len(), axis.stride);
            let steps = &axis.steps[i.min(axis.steps.len() - 1)];
            // The arrival at the node `delta` km along the axis, by
            // |d + δ·e|² = r² + δ·(2·d + δ); +∞ when it is not accepted.
            // Beyond the grid's edge stands the node itself, which is not.
            let arrival = |at: usize, delta: f64| {
                let r = (r2 + delta * (2.0 * d + delta)).max(0.0).sqrt();
                let (t, tau) = (s0 * r * -tau[at], -tau[at]);
                (if tau > 0.0 { t } else { f64::INFINITY }, tau)
            };
            let (tl, lower) = arrival(idx - if i > 0 { stride } else { 0 }, steps[0].delta1);
            let (tu, upper) = arrival(idx + if i + 1 < n { stride } else { 0 }, steps[1].delta1);
            // The accepted neighbour with the earlier arrival, if any.
            let (tn, tau1, step, two, p) = if tl <= tu {
                (
                    tl,
                    lower,
                    &steps[0],
                    idx - if i > 1 { 2 * stride } else { 0 },
                    d * s0_over_r,
                )
            } else {
                (
                    tu,
                    upper,
                    &steps[1],
                    idx + if i + 2 < n { 2 * stride } else { 0 },
                    -(d * s0_over_r),
                )
            };
            if tn == f64::INFINITY {
                return Upwind { tn, a: 0.0, b: 0.0 };
            }
            let (t2, tau2) = arrival(two, step.delta2);
            let (c0, cn) = if t2 <= tn {
                (step.w0, step.w1 * tau1 - step.w2 * tau2)
            } else {
                (step.inv_h1, tau1 * step.inv_h1)
            };
            Upwind {
                tn,
                a: t0 * c0 + p,
                b: t0 * cn,
            }
        });
        // Earliest neighbour first.
        for (l, m) in [(0, 1), (1, 2), (0, 1)] {
            if up[m].tn < up[l].tn {
                up.swap(l, m);
            }
        }
        let s = f64::from(self.s[idx]);
        let (mut aa, mut ab, mut bb) = (0.0, 0.0, -s * s);
        for u in &up {
            aa += u.a * u.a;
            ab += u.a * u.b;
            bb += u.b * u.b;
        }
        let mut used = &up[..];
        while let [rest @ .., last] = used {
            let disc = ab * ab - aa * bb;
            if disc >= 0.0 && aa > 0.0 {
                let tau = (ab + disc.sqrt()) / aa;
                let t = t0 * tau;
                if (used.iter()).all(|u| !(u.a * tau - u.b < -1e-12 || t < u.tn - 1e-9)) {
                    if t < t0 * old {
                        self.f.tau[idx] = tau;
                        self.front.push(t, idx);
                    }
                    return;
                }
            }
            aa -= last.a * last.a;
            ab -= last.a * last.b;
            bb -= last.b * last.b;
            used = rest;
        }
    }
}
