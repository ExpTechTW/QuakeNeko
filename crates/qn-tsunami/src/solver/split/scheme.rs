//! What the frame asks of a scheme.

use super::band::{Room, Scratches, Step};
use super::lanes::row;
use super::sheet::Sheet;
use super::stages::Refill;
use crate::grid::GRAVITY;

pub const G: f32 = GRAVITY as f32;
/// Thinner water than this does not move, m.
pub const DRY: f32 = 1e-3;
/// No current near a shore is faster, m/s.
const FASTEST: f32 = 50.0;
/// Ratio of the depths on both sides from which on fast water gets no second
/// order: a thin sheet that runs up steps of the bed would gain speed from it.
pub const STEEP: f32 = 3.0;
/// Rows a scheme keeps for every interface between two cells.
pub const JUMPS: usize = 10;
/// Rows that go from an interface to the two cells at it.
pub const FLUXES: usize = 5;

/// A row of cells seen along the sweep. `q` and `t` are the state along and
/// across it: discharges in m²/s or velocities, as the scheme keeps them. `w` is
/// the depth of the water beyond the still one: the elevation of the surface at
/// sea and the depth of the water on land, so that a millimetre over a deep sea
/// is not lost and still water is exactly zero.
#[derive(Clone, Copy)]
pub struct Cells<'a> {
    pub depth: &'a [f32],
    pub w: &'a [f32],
    pub q: &'a [f32],
    pub t: &'a [f32],
    /// Depth of the water; 0 where it is too thin to move.
    pub h: &'a [f32],
    /// Velocity along and across the sweep.
    pub u: &'a [f32],
    pub v: &'a [f32],
}

impl<'a> Cells<'a> {
    /// The same row from column `by` on.
    #[inline(always)]
    pub fn skip(self, by: usize) -> Self {
        Self {
            depth: &self.depth[by..],
            w: &self.w[by..],
            q: &self.q[by..],
            t: &self.t[by..],
            h: &self.h[by..],
            u: &self.u[by..],
            v: &self.v[by..],
        }
    }
}

/// Lengths of one row for one sweep.
#[derive(Clone, Copy, Debug)]
pub struct Metric {
    /// Δt/Δx along the sweep, s/m.
    pub nu: f32,
    /// Width of the interface before and after the cell relative to the cell:
    /// cos φ of the edge over cos φ of the middle for a sweep to the north.
    pub before: f32,
    pub after: f32,
    /// 1 at an open edge, where what lies beyond copies the cells and says nothing
    /// about waves that come in, so that only differences to the inside count;
    /// 0 elsewhere.
    pub lean: f32,
}

/// A scheme for the shallow-water equations over a bed.
pub trait Scheme: Send + Sync + 'static {
    /// The state is (w, u, v); otherwise it is (w, hu, hv).
    const VELOCITY: bool;
    /// The flow of a cell in deep water is that through its eastern and its northern
    /// side, half a step after the surface.
    const STAGGERED: bool;
    /// Highest Courant number a step may have, for water that speeds up within it too.
    const MOST_COURANT: f64;
    /// What a thread needs to work on a band.
    type Room: Room;

    /// The Courant number of a step of 1 s for a signal of 1 m/s.
    fn cells(per_dx: f64, per_dy: f64) -> f64;

    /// Steps a grid whose cells beyond the edges are filled; `refill` does that again
    /// when the surface is that of the end of the step. Returns how many cells were
    /// worked on.
    fn step(
        sheet: &mut Sheet,
        scratches: &mut Scratches<Self::Room>,
        step: Step,
        refill: Refill,
    ) -> usize;
}

/// A scheme that takes one direction after the other.
pub trait Sweeps: Scheme {
    /// Cells at an open edge need [`Metric::lean`].
    const EDGES: bool;

    /// First look at the interfaces between the cells `l` and `r`. `deep` says
    /// that no shore is near, here and below.
    fn jumps(n: usize, deep: bool, l: Cells, r: Cells, out: [&mut [f32]; JUMPS]);

    /// What passes the interfaces between `l` and `r`. `jumps` are those of the
    /// interface before, this one and the one after.
    fn fluxes(
        n: usize,
        deep: bool,
        nu: f32,
        jumps: [[&[f32]; JUMPS]; 3],
        l: Cells,
        r: Cells,
        out: [&mut [f32]; FLUXES],
    );

    /// The middle one of `around` after the sweep, as (w, q, t).
    fn update(
        n: usize,
        deep: bool,
        metric: Metric,
        around: [Cells; 3],
        before: [&[f32]; FLUXES],
        after: [&[f32]; FLUXES],
        out: [&mut [f32]; 3],
    );
}

/// Depth of the water and velocities of a row of the state.
pub fn derive<S: Scheme>(n: usize, state: [&[f32]; 3], depth: &[f32], out: [&mut [f32]; 3]) {
    let ([w, q, t], [h, u, v]) = (state, out);
    if S::VELOCITY {
        water(n, w, q, t, depth, h, u, v);
    } else {
        water_and_speed(n, w, q, t, depth, h, u, v);
    }
}

// Depth of the water and velocities, for a state of velocities and of discharges.

row! { fn water(; w q t depth -> hs us vs) {
    let h = depth.max(0.0) + w;
    let wet = h > DRY;
    (if wet { h } else { 0.0 }, if wet { q } else { 0.0 }, if wet { t } else { 0.0 })
}}

row! { fn water_and_speed(; w q t depth -> hs us vs) {
    let h = depth.max(0.0) + w;
    let per = if h > DRY { 1.0 / h } else { 0.0 };
    (if h > DRY { h } else { 0.0 }, q * per, t * per)
}}

/// The two sides of an interface as a finite-volume scheme sees them.
///
/// The bed jumps at the interface and the surface is taken as level over the
/// jump: each side meets the difference of the surfaces with its own depth, as
/// in the exact solution for a wave over a step.
///
/// Where the surface of one side is below the ground of the other, there are two
/// problems instead of one: the higher water falls as onto a dry bed, and the
/// lower water meets a wall, which is a mirror.
pub struct Face {
    /// Rise of the surface from left to right, no larger than the water that can
    /// fall over the step.
    pub rise: f32,
    /// Discharges that go through; 0 on the side of a wall.
    pub ql: f32,
    pub qr: f32,
    /// Slowest and fastest signal, and the speed of the water.
    pub slow: f32,
    pub fast: f32,
    pub middle: f32,
    /// Speed of the wave that a wall sends back; 0 where there is none.
    pub wall: f32,
}

#[inline(always)]
pub fn face<const DEEP: bool>(
    [zl, wl, hl, ql, ul]: [f32; 5],
    [zr, wr, hr, qr, ur]: [f32; 5],
) -> Face {
    // Einfeldt's speeds; the mean depth of the two sides is taken over the bed of
    // each side.
    let speeds = |rise: f32| {
        let cl = (G * (hl + 0.5 * rise.max(0.0))).sqrt();
        let cr = (G * (hr + 0.5 * (-rise).max(0.0))).sqrt();
        (cl, cr)
    };
    if DEEP {
        let rise = wr - wl;
        let middle = (ql + qr) / (hl + hr);
        let (cl, cr) = speeds(rise);
        return Face {
            rise,
            ql,
            qr,
            slow: ul.min(middle) - cl,
            fast: ur.max(middle) + cr,
            middle,
            wall: 0.0,
        };
    }
    // Ground above the still water level counts on both sides, never below it.
    let raw = (wr - wl) + ((-zr).max(0.0) - (-zl).max(0.0));
    let rise = raw.max(-hl).min(hr);
    let (wall_r, wall_l) = (raw >= hr, -raw >= hl);
    let ql = if wall_r { 0.0 } else { ql };
    let qr = if wall_l { 0.0 } else { qr };
    let mixed = (ql + qr) / (hl + hr).max(DRY);
    let middle = if wall_r { ur } else { mixed };
    let middle = if wall_l { ul } else { middle };
    let (cl, cr) = speeds(rise);
    // Water that falls has a dry cell before it: the mean depth is half of its own.
    let front = 0.5f32.sqrt();
    let slow = if wall_r {
        ur - front * cr
    } else {
        ul.min(middle) - cl
    };
    let fast = if wall_l {
        ul + front * cl
    } else {
        ur.max(middle) + cr
    };
    let mirror_r = if wall_l { ur + cr } else { 0.0 };
    Face {
        rise,
        ql,
        qr,
        slow,
        fast,
        middle,
        wall: if wall_r { ul - cl } else { mirror_r },
    }
}

/// Keeps the flux `mass` from taking more water than there is, for a step of `nu`.
/// `through` are fluxes of the first order at the interface before, at this one
/// and at the one after: a cell that loses water on both sides shares it out in
/// their proportion. Every side has a claim to a little of it, because the flux of
/// the second order can run out where that of the first order runs in.
#[inline(always)]
pub fn no_more_than_there_is(mass: f32, through: [f32; 3], hl: f32, hr: f32, nu: f32) -> f32 {
    const TINY: f32 = 1e-20;
    let [before, here, after] = through;
    let most = |h: f32, this: f32, other: f32| {
        let all = h / nu;
        let claim = 0.01 * all + TINY;
        all * (this.max(0.0) + claim) / (this.max(0.0) + other.max(0.0) + 2.0 * claim)
    };
    mass.min(most(hl, here, -before))
        .max(-most(hr, -here, after))
}

/// New state of the middle one of `around` for a finite-volume scheme, from the
/// fluxes (mass, momentum given to the left cell, momentum taken from the right
/// cell, momentum across, –).
pub fn balance(
    n: usize,
    deep: bool,
    metric: Metric,
    around: [Cells; 3],
    before: [&[f32]; FLUXES],
    after: [&[f32]; FLUXES],
    out: [&mut [f32]; 3],
) {
    let [l, c, r] = around;
    let [mass0, _, right0, across0, _] = before;
    let [mass1, left1, _, across1, _] = after;
    let [w, q, t] = out;
    let kernel = if deep {
        add_fluxes::<true>
    } else {
        add_fluxes::<false>
    };
    kernel(
        n, metric, c.depth, c.w, c.q, c.t, l.depth, l.w, l.h, l.u, l.v, c.h, c.u, c.v, r.depth,
        r.w, r.h, r.u, r.v, mass0, right0, across0, mass1, left1, across1, w, q, t,
    );
}

row! {
/// A cell that gives away nearly all its water keeps momentum that belongs to what
/// has left, and the rest would run at any speed. So near a shore no water runs
/// faster than a front on dry ground from what the neighbours have above its ground,
/// or than its own height can make it.
fn add_fluxes<const DEEP: bool>(m: Metric;
    z w q t zl wl hl ul vl h u v zr wr hr ur vr mass0 right0 across0 mass1 left1 across1 ->
    w1 q1 t1
) {
    let new = w - m.nu * (m.after * mass1 - m.before * mass0);
    let q = q - m.nu * (left1 + right0);
    let t = t - m.nu * (m.after * across1 - m.before * across0);
    if DEEP {
        (new, q, t)
    } else {
        let still = z.max(0.0);
        let new = new.max(-still);
        let front = |z1: f32, w1: f32, h1: f32, u1: f32, v1: f32| {
            let above = (w1 + (-z1).max(0.0) + z).max(0.0).min(h1);
            u1.abs().max(v1.abs()) + 2.0 * (G * above).sqrt()
        };
        let own = (u.abs().max(v.abs()).powi(2) + 4.0 * G * h).sqrt();
        let most = own.max(front(zl, wl, hl, ul, vl)).max(front(zr, wr, hr, ur, vr));
        let most = most.min(FASTEST) * (still + new);
        (new, q.max(-most).min(most), t.max(-most).min(most))
    }
}}
