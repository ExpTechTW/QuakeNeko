//! Non-linear long waves with bottom friction and a moving shore on the
//! staggered leap-frog grid.
//!
//! ```text
//! ∂η/∂t + 1/(R·cos φ)·[∂M/∂λ + ∂(N·cos φ)/∂φ] = 0
//! ∂M/∂t + 1/(R·cos φ)·∂(M²/D)/∂λ + 1/R·∂(M·N/D)/∂φ + g·D/(R·cos φ)·∂η/∂λ
//!       + g·n²·M·√(M² + N²)/D^(7/3) = f·N + 2·tan φ/R·M·N/D
//! ∂N/∂t + 1/(R·cos φ)·∂(M·N/D)/∂λ + 1/R·∂(N²/D)/∂φ + g·D/R·∂η/∂φ
//!       + g·n²·N·√(M² + N²)/D^(7/3) = −f·M − tan φ/R·(M² − N²)/D
//! ```
//!
//! with the total depth D = h + η: chapters 1, 2 and 6 of the TUNAMI manual, on
//! the sphere as equations 2.8–2.10 of the COMCOT manual. TUNAMI-N2 is a program
//! for plane coordinates; the metric terms (those with tan φ, and the widths of
//! the cells) are what makes the same scheme one for the sphere.
//!
//! * Advection takes the upwind difference, first order. Without friction, ripples
//!   grow on a current faster than twice the wave speed, by at most a tenth of
//!   u/Δx per second; the friction of a real shore outweighs that on cells of more
//!   than about 8 m·D^(4/3).
//! * Friction is the combined implicit form (TUNAMI 2.18, COMCOT 2.31), but never
//!   turns the current round within a step.
//! * A cell is dry when D ≤ 0; its surface is the ground. Water crosses a face
//!   next to a dry cell only when it stands higher than the ground behind it, and
//!   then with the depth above that ground.
//! * The depth of a face between two wet cells is the mean of theirs, in the sea and
//!   on land, in TUNAMI-N2 and in COMCOT alike. Where the lower surface lies below
//!   the higher ground, the face counts as one next to a dry cell; the originals
//!   take the mean there too.
//!
//! Two things are added that the manuals leave to the user's care. A cell never
//! gives away more water than it has: the fluxes out of it are cut together, so
//! no water is made when a cell falls dry. And the current is held below ten
//! times the wave speed (31 m/s where the water is less than 1 m deep), for the
//! moment when the depth at a face collapses.
//!
//! Compared with the listing of TUNAMI-N2 in its manual (v3.1) and the program
//! COMCOT 1.7, term by term, these are the other departures. Together they change a
//! gauge by about 1 % of its highest wave in the median, 3 to 5 % on flooded ground.
//!
//! * Advection divides by the depth at the new time; both programs take the mean of
//!   the old and the new one.
//! * Friction takes the speeds at the faces, not the flux over a depth of at least
//!   1 cm (TUNAMI-N2) or 1 mm (COMCOT).
//! * Water moves from 1 mm on, not from 0.01 mm, and a cell with less is not dry.
//! * All terms stay beside dry cells. COMCOT also leaves advection out in the ten
//!   outermost cells and damps it in a breaking wave, holds the speed below 20 m/s,
//!   and gives a face beside a dry cell half the depth of the wet one.
//! * TUNAMI-N2 never floods land higher than 9.9 m.
//! * The fluxes start half a step ahead of the surface. The programs start them at
//!   zero, so that all their waves come half a step late.

use super::layout::{Layout, Waves, Window, row};
use super::metric::Row;
use super::real::Real;
use super::sweep::{Band, Clock, Offset, Scheme, Seen, join_seam};
use crate::grid::GRAVITY;
use crate::solver::MEASURED_M;

/// Water less deep than this does not flow, m.
pub const DRY_M: f64 = 1e-3;
/// Water less deep than this does not count as flooding in the results, m.
pub const FILM_M: f64 = 1e-2;
/// Highest speed over √(g·D), with D no less than [`SHALLOW_M`]: a front on dry
/// ground runs at twice the wave speed of the water behind it however thin it is,
/// so a limit by its own depth alone would hold it back.
const FROUDE: f64 = 10.0;
/// A speed over √(g·D) that is higher is not recorded. When a cell runs dry the depth
/// at its faces is gone a moment before the flux, and their quotient is no current;
/// a tsunami seldom comes to twice the wave speed.
const FROUDE_SEEN: f64 = 2.0;
const SHALLOW_M: f64 = 1.0;

pub struct Nonlinear<'a, T> {
    pub layout: Layout,
    pub rows: &'a [Row<T>],
    /// Depth below the still water level, m; negative on land.
    pub depth: &'a [T],
    pub offset: &'a Offset<T>,
    /// See [`Level::earliest_s`](crate::solver::Level::earliest_s).
    pub earliest: &'a [f32],
    pub periodic: bool,
    /// ½·g·n²·Δt.
    pub friction: T,
}

/// The last four rows of an intermediate quantity.
struct Ring<T>([Vec<T>; 4]);

impl<T: Real> Ring<T> {
    fn new(stride: usize) -> Self {
        Self(std::array::from_fn(|_| vec![T::ZERO; stride]))
    }
    #[inline(always)]
    fn at(&self, j: usize) -> &[T] {
        &self.0[j & 3]
    }
    #[inline(always)]
    fn at_mut(&mut self, j: usize) -> &mut [T] {
        &mut self.0[j & 3]
    }
}

pub struct Scratch<T> {
    /// Share of the outflow of a cell that its water allows.
    share: Ring<T>,
    m: Ring<T>,
    n: Ring<T>,
    eta: Ring<T>,
    /// Speed, depth and pressure term at the eastern faces.
    u: Ring<T>,
    dx: Ring<T>,
    px: Ring<T>,
    /// The same at the northern faces.
    v: Ring<T>,
    dy: Ring<T>,
    py: Ring<T>,
    /// Flux to the north at the eastern faces.
    n_mean: Ring<T>,
    /// What advection carries northwards: of M, and of N.
    fy: Ring<T>,
    gy: Ring<T>,
    m_mean: Vec<T>,
    gx: Vec<T>,
}

impl<T: Real> Scheme<T> for Nonlinear<'_, T> {
    type Scratch = Scratch<T>;

    fn layout(&self) -> &Layout {
        &self.layout
    }

    fn scratch(&self) -> Scratch<T> {
        let ring = || Ring::new(self.layout.stride);
        let row = || vec![T::ZERO; self.layout.stride];
        Scratch {
            share: ring(),
            m: ring(),
            n: ring(),
            eta: ring(),
            u: ring(),
            dx: ring(),
            px: ring(),
            v: ring(),
            dy: ring(),
            py: ring(),
            n_mean: ring(),
            fy: ring(),
            gy: ring(),
            m_mean: row(),
            gx: row(),
        }
    }

    fn band(
        &self,
        old: &Waves<T>,
        window: &Window,
        clock: Clock,
        band: Band<'_, T>,
        scratch: &mut Scratch<T>,
    ) {
        self.run(old, window, clock, band, scratch);
    }
}

impl<T: Real> Nonlinear<'_, T> {
    fn run(
        &self,
        old: &Waves<T>,
        window: &Window,
        clock: Clock,
        mut band: Band<'_, T>,
        s: &mut Scratch<T>,
    ) {
        // The first row that the momentum needs is `j0 - 1`, with the fluxes of the row
        // below it as `faces` leaves them. Nothing holds those outside the window.
        let first = if band.j0 > window.j0 {
            band.j0 - 2
        } else {
            band.j0 - 1
        };
        self.shares(old, window, first - 1, s);
        for top in first - 1..band.j1 + 2 {
            self.shares(old, window, top + 1, s);
            self.fluxes(old, window, top, s);
            if top < first {
                continue;
            }
            self.surface(old, window, top, s);
            if top <= first {
                continue;
            }
            self.faces(window, top - 1, s);
            if top < band.j0 + 2 {
                continue;
            }
            self.momentum(window, clock, top - 2, &mut band, s);
        }
    }

    /// How much of its outflow every cell of row `j` can pay for.
    fn shares(&self, old: &Waves<T>, window: &Window, j: usize, s: &mut Scratch<T>) {
        let (a, b) = (window.i0, window.i1);
        let out = s.share.at_mut(j);
        if j < window.j0 || j >= window.j1 {
            out[a - 1..b + 1].fill(T::ONE);
            return;
        }
        let stride = self.layout.stride;
        let w = &self.rows[j];
        out[a - 1] = T::ONE;
        out[b] = T::ONE;
        outflow_shares(
            &mut out[a..b],
            [
                &row(&old.eta, stride, j)[a..b],
                &row(self.depth, stride, j)[a..b],
            ],
            &row(&old.m, stride, j)[a - 1..b],
            [
                &row(&old.n, stride, j)[a..b],
                &row(&old.n, stride, j - 1)[a..b],
            ],
            w,
        );
        if self.periodic {
            join_seam(out);
        }
    }

    /// The old fluxes of row `j`, cut to what the cells can give.
    fn fluxes(&self, old: &Waves<T>, window: &Window, j: usize, s: &mut Scratch<T>) {
        let stride = self.layout.stride;
        let (a, b) = (window.i0, window.i1);
        let (m, n) = (row(&old.m, stride, j), row(&old.n, stride, j));
        let (m_out, n_out) = (s.m.at_mut(j), s.n.at_mut(j));
        m_out[a - 2..b + 1].copy_from_slice(&m[a - 2..b + 1]);
        n_out[a - 2..b + 1].copy_from_slice(&n[a - 2..b + 1]);
        let share = s.share.at(j);
        if j >= window.j0 && j < window.j1 {
            cut(&mut m_out[a - 1..b], &share[a - 1..b], &share[a..b + 1]);
        }
        if j + 1 >= window.j0 && j < window.j1 {
            cut(&mut n_out[a..b], &share[a..b], &s.share.at(j + 1)[a..b]);
        }
        if self.periodic {
            join_seam(m_out);
            join_seam(n_out);
        }
    }

    fn surface(&self, old: &Waves<T>, window: &Window, j: usize, s: &mut Scratch<T>) {
        let stride = self.layout.stride;
        let (a, b) = (window.i0, window.i1);
        let eta = row(&old.eta, stride, j);
        let out = s.eta.at_mut(j);
        if j < window.j0 || j >= window.j1 {
            out[a - 1..b + 2].copy_from_slice(&eta[a - 1..b + 2]);
            return;
        }
        out[a - 1] = eta[a - 1];
        out[b] = eta[b];
        out[b + 1] = eta[b + 1];
        continuity(
            &mut out[a..b],
            [&eta[a..b], &row(self.depth, stride, j)[a..b]],
            &s.m.at(j)[a - 1..b],
            [&s.n.at(j)[a..b], &s.n.at(j - 1)[a..b]],
            &self.rows[j],
        );
        if self.periodic {
            join_seam(out);
        }
    }

    /// Depth, speed and pressure term at the faces of row `j`, and what
    /// advection carries northwards through them.
    fn faces(&self, window: &Window, j: usize, s: &mut Scratch<T>) {
        let stride = self.layout.stride;
        let (a, b) = (window.i0 - 1, window.i1 + 1);
        let w = &self.rows[j];
        let depth = row(self.depth, stride, j);
        let above = row(self.depth, stride, j + 1);
        let eta = s.eta.at(j);
        face_state(
            [
                &mut s.u.at_mut(j)[a..b],
                &mut s.dx.at_mut(j)[a..b],
                &mut s.px.at_mut(j)[a..b],
                &mut s.m.at_mut(j)[a..b],
            ],
            [&eta[a..b], &eta[a + 1..b + 1]],
            [&depth[a..b], &depth[a + 1..b + 1]],
            w.gx,
        );
        face_state(
            [
                &mut s.v.at_mut(j)[a..b],
                &mut s.dy.at_mut(j)[a..b],
                &mut s.py.at_mut(j)[a..b],
                &mut s.n.at_mut(j)[a..b],
            ],
            [&eta[a..b], &s.eta.at(j + 1)[a..b]],
            [&depth[a..b], &above[a..b]],
            w.gy,
        );
        let (a, b) = (window.i0, window.i1);
        carried_north(
            [
                &mut s.n_mean.at_mut(j)[a..b],
                &mut s.fy.at_mut(j)[a..b],
                &mut s.gy.at_mut(j)[a..b],
            ],
            &s.u.at(j)[a..b],
            &s.v.at(j)[a..b],
            &s.n.at(j)[a..b + 1],
            &s.n.at(j - 1)[a..b + 1],
        );
    }

    fn momentum(
        &self,
        window: &Window,
        clock: Clock,
        j: usize,
        band: &mut Band<'_, T>,
        s: &mut Scratch<T>,
    ) {
        let stride = self.layout.stride;
        let (a, b) = (window.i0, window.i1);
        let w = &self.rows[j];
        band.eta.row_mut(j)[a..b].copy_from_slice(&s.eta.at(j)[a..b]);
        east(
            &mut band.m.row_mut(j)[a..b],
            [
                &s.m.at(j)[a - 1..b + 1],
                &s.u.at(j)[a - 1..b + 1],
                &s.v.at(j)[a..b + 1],
                &s.v.at(j - 1)[a..b + 1],
            ],
            [
                &s.dx.at(j)[a..b],
                &s.px.at(j)[a..b],
                &s.n_mean.at(j)[a..b],
                &s.fy.at(j - 1)[a..b],
                &s.fy.at(j)[a..b],
                &s.fy.at(j + 1)[a..b],
            ],
            w,
            self.friction,
        );
        carried_east(
            &mut s.m_mean[a - 1..b + 1],
            &mut s.gx[a - 1..b + 1],
            &s.v.at(j)[a - 1..b + 1],
            &s.m.at(j)[a - 2..b + 1],
            &s.m.at(j + 1)[a - 2..b + 1],
        );
        north(
            &mut band.n.row_mut(j)[a..b],
            [
                &s.gx[a - 1..b + 1],
                &s.u.at(j)[a - 1..b],
                &s.u.at(j + 1)[a - 1..b],
            ],
            [
                &s.n.at(j)[a..b],
                &s.v.at(j)[a..b],
                &s.dy.at(j)[a..b],
                &s.py.at(j)[a..b],
                &s.m_mean[a..b],
                &s.gy.at(j - 1)[a..b],
                &s.gy.at(j)[a..b],
                &s.gy.at(j + 1)[a..b],
            ],
            w,
            self.friction,
        );
        note(
            band.seen.row(j, a, b),
            [
                &s.eta.at(j)[a..b],
                &row(self.depth, stride, j)[a..b],
                &self.offset.row(j)[a..b],
            ],
            [&s.m.at(j)[a - 1..b], &s.dx.at(j)[a - 1..b]],
            [
                [&s.n.at(j)[a..b], &s.dy.at(j)[a..b]],
                [&s.n.at(j - 1)[a..b], &s.dy.at(j - 1)[a..b]],
            ],
            &self.earliest[self.layout.inner(j, a, b)],
            clock,
        );
    }
}

// The loops below are functions of their own because the compiler then knows that
// `out` overlaps nothing else, which it needs to vectorise them.

/// `m` begins one face to the west.
#[inline(never)]
fn outflow_shares<T: Real>(out: &mut [T], cell: [&[T]; 2], m: &[T], n: [&[T]; 2], w: &Row<T>) {
    let k = out.len();
    let (eta, depth, west, east) = (&cell[0][..k], &cell[1][..k], &m[..k], &m[1..k + 1]);
    let (n, south) = (&n[0][..k], &n[1][..k]);
    let (rx, rn, rs) = (w.rx, w.rn, w.rs);
    for i in 0..k {
        let gone = rx * (east[i].at_least(T::ZERO) - west[i].at_most(T::ZERO))
            + (rn * n[i].at_least(T::ZERO) - rs * south[i].at_most(T::ZERO));
        let has = (depth[i] + eta[i]).at_least(T::ZERO);
        let share = has / gone;
        out[i] = if gone > has { share } else { T::ONE };
    }
}

/// Cuts fluxes to the share of the cell they come from.
#[inline(never)]
fn cut<T: Real>(flux: &mut [T], behind: &[T], ahead: &[T]) {
    let k = flux.len();
    let (behind, ahead) = (&behind[..k], &ahead[..k]);
    for i in 0..k {
        // Both are read first: a read that depends on the sign would keep the
        // loop from being vectorised.
        let (from_behind, from_ahead) = (behind[i], ahead[i]);
        let q = flux[i];
        flux[i] = q * if q > T::ZERO { from_behind } else { from_ahead };
    }
}

/// The new surface; the ground where nothing is left. `m` begins one face to the
/// west.
#[inline(never)]
fn continuity<T: Real>(out: &mut [T], cell: [&[T]; 2], m: &[T], n: [&[T]; 2], w: &Row<T>) {
    let k = out.len();
    let (eta, depth, west, east) = (&cell[0][..k], &cell[1][..k], &m[..k], &m[1..k + 1]);
    let (n, south) = (&n[0][..k], &n[1][..k]);
    let (rx, rn, rs) = (w.rx, w.rn, w.rs);
    for i in 0..k {
        let new = eta[i] - (rx * (east[i] - west[i]) + (rn * n[i] - rs * south[i]));
        out[i] = new.at_least(-depth[i]);
    }
}

/// Speed, depth and pressure term of a row of faces between the cells `eta[0]`,
/// `depth[0]` and `eta[1]`, `depth[1]`; the last of `out` is the flux.
fn face_state<T: Real>(out: [&mut [T]; 4], eta: [&[T]; 2], depth: [&[T]; 2], gravity: T) {
    let [speed, over, pressure, flux] = out;
    let k = speed.len();
    let (over, pressure, flux) = (&mut over[..k], &mut pressure[..k], &mut flux[..k]);
    let (e0, e1, h0, h1) = (&eta[0][..k], &eta[1][..k], &depth[0][..k], &depth[1][..k]);
    let (half, dry, shallow) = (T::of(0.5), T::of(DRY_M), T::of(SHALLOW_M));
    let limit = T::of(FROUDE * GRAVITY.sqrt());
    for i in 0..k {
        let sill = -h0[i].at_most(h1[i]);
        let high = e0[i].at_least(e1[i]);
        let low = e0[i].at_most(e1[i]);
        let mean = half * ((h0[i] + e0[i]) + (h1[i] + e1[i]));
        let above = (high - sill).at_least(T::ZERO);
        let d = if low > sill { mean } else { above };
        let wet = d > dry;
        let top = limit * d * d.at_least(shallow).sqrt();
        let q = flux[i].at_most(top).at_least(-top);
        let q = if wet { q } else { T::ZERO };
        let u = q / d;
        flux[i] = q;
        over[i] = d;
        speed[i] = if wet { u } else { T::ZERO };
        pressure[i] = gravity * d * (e1[i].at_least(sill) - e0[i].at_least(sill));
    }
}

/// Mean flux to the north at the eastern faces, and what it carries of M and N.
/// `n` and `south` are one longer than the row.
fn carried_north<T: Real>(out: [&mut [T]; 3], u: &[T], v: &[T], n: &[T], south: &[T]) {
    let [mean, fy, gy] = out;
    let k = mean.len();
    let (fy, gy, u, v) = (&mut fy[..k], &mut gy[..k], &u[..k], &v[..k]);
    let (n, n_e, s, s_e) = (&n[..k], &n[1..k + 1], &south[..k], &south[1..k + 1]);
    let quarter = T::of(0.25);
    for i in 0..k {
        let q = quarter * ((n[i] + n_e[i]) + (s[i] + s_e[i]));
        mean[i] = q;
        fy[i] = u[i] * q;
        gy[i] = v[i] * n[i];
    }
}

/// Mean flux to the east at the northern faces, and what it carries of N. `m` and
/// `above` begin one face to the west.
#[inline(never)]
fn carried_east<T: Real>(mean: &mut [T], gx: &mut [T], v: &[T], m: &[T], above: &[T]) {
    let k = mean.len();
    let (gx, v) = (&mut gx[..k], &v[..k]);
    let (m, m_e, a, a_e) = (&m[..k], &m[1..k + 1], &above[..k], &above[1..k + 1]);
    let quarter = T::of(0.25);
    for i in 0..k {
        let q = quarter * ((m[i] + m_e[i]) + (a[i] + a_e[i]));
        mean[i] = q;
        gx[i] = v[i] * q;
    }
}

#[inline(always)]
fn upwind<T: Real>(along: T, behind: T, here: T, ahead: T) -> T {
    if along >= T::ZERO {
        here - behind
    } else {
        ahead - here
    }
}

/// The flux after friction `k`·|u|/D^(4/3), half of it taken at the new time.
#[inline(always)]
fn rubbed<T: Real>(old: T, push: T, k: T, speed2: T, d: T) -> T {
    let root = d.inv_cbrt();
    let root2 = root * root;
    let r = k * speed2.sqrt() * (root2 * root2);
    ((T::ONE - r).at_least(T::ZERO) * old + push) / (T::ONE + r)
}

/// The new flux to the east. `wide` are M and u from one face to the west to one
/// to the east, and v in this row and the one below, one longer than the row.
#[inline(never)]
fn east<T: Real>(out: &mut [T], wide: [&[T]; 4], row: [&[T]; 6], w: &Row<T>, friction: T) {
    let k = out.len();
    let (m_w, m, m_e) = (&wide[0][..k], &wide[0][1..k + 1], &wide[0][2..k + 2]);
    let (u_w, u, u_e) = (&wide[1][..k], &wide[1][1..k + 1], &wide[1][2..k + 2]);
    let (v, v_e, s, s_e) = (
        &wide[2][..k],
        &wide[2][1..k + 1],
        &wide[3][..k],
        &wide[3][1..k + 1],
    );
    let (d, p, n) = (&row[0][..k], &row[1][..k], &row[2][..k]);
    let (below, here, above) = (&row[3][..k], &row[4][..k], &row[5][..k]);
    let (half, quarter, dry) = (T::of(0.5), T::of(0.25), T::of(DRY_M));
    let (rx, qy, tan, keep) = (w.rx, w.qy, T::of(2.0) * w.tan, w.keep);
    let f = half * (w.fn_ + w.fs) * half;
    for i in 0..k {
        let carried = rx * upwind(u[i], m_w[i] * u_w[i], m[i] * u[i], m_e[i] * u_e[i])
            + qy * upwind(n[i], below[i], here[i], above[i]);
        let v_mean = quarter * ((v[i] + v_e[i]) + (s[i] + s_e[i]));
        let turn = f * (d[i] * v_mean + n[i]) + tan * here[i];
        let speed2 = u[i] * u[i] + v_mean * v_mean;
        let wet = d[i] > dry;
        let depth = if wet { d[i] } else { T::ONE };
        let new = keep * rubbed(m[i], turn - carried - p[i], friction, speed2, depth);
        out[i] = if wet { new } else { T::ZERO };
    }
}

/// The new flux to the north. `wide` is what is carried eastwards, from one face
/// to the west to one to the east, and u in this row and the one above, beginning
/// one face to the west.
#[inline(never)]
fn north<T: Real>(out: &mut [T], wide: [&[T]; 3], row: [&[T]; 8], w: &Row<T>, friction: T) {
    let k = out.len();
    let (g_w, g, g_e) = (&wide[0][..k], &wide[0][1..k + 1], &wide[0][2..k + 2]);
    let (u_w, u, a_w, a) = (
        &wide[1][..k],
        &wide[1][1..k + 1],
        &wide[2][..k],
        &wide[2][1..k + 1],
    );
    let (n, v, d, p) = (&row[0][..k], &row[1][..k], &row[2][..k], &row[3][..k]);
    let (m, below, here, above) = (&row[4][..k], &row[5][..k], &row[6][..k], &row[7][..k]);
    let (half, quarter, dry) = (T::of(0.5), T::of(0.25), T::of(DRY_M));
    let (rx, qy, tan, keep) = (w.rx_face, w.qy, w.tan_face, w.keep);
    let f = half * w.ff;
    for i in 0..k {
        let carried = rx * upwind(m[i], g_w[i], g[i], g_e[i])
            + qy * upwind(v[i], below[i], here[i], above[i]);
        let u_mean = quarter * ((u[i] + u_w[i]) + (a[i] + a_w[i]));
        let turn = f * (d[i] * u_mean + m[i]) + tan * (u_mean * m[i] - here[i]);
        let speed2 = v[i] * v[i] + u_mean * u_mean;
        let wet = d[i] > dry;
        let depth = if wet { d[i] } else { T::ONE };
        let new = keep * rubbed(n[i], -(turn + carried + p[i]), friction, speed2, depth);
        out[i] = if wet { new } else { T::ZERO };
    }
}

/// Keeps the extremes of a row. `m` has the fluxes and the depths of the eastern faces
/// from one to the west on, `n` those of the northern and the southern faces.
///
/// The speed is that of the two faces weighted by their depths. A face to a dry cell is
/// some millimetres deep and as fast as a film can be, and beside a steep slope the
/// flux of the deep side would be too much for the depth of the cell itself. What
/// [`FROUDE_SEEN`] excludes does not count.
#[inline(never)]
fn note<T: Real>(
    seen: Seen<'_>,
    cell: [&[T]; 3],
    m: [&[T]; 2],
    n: [[&[T]; 2]; 2],
    earliest: &[f32],
    clock: Clock,
) {
    let k = seen.max_eta.len();
    let earliest = &earliest[..k];
    let (eta, depth, offset) = (&cell[0][..k], &cell[1][..k], &cell[2][..k]);
    let ([m, dm], [[n, dn], [s, ds]]) = (m, n);
    let (west, east, west_d, east_d) = (&m[..k], &m[1..k + 1], &dm[..k], &dm[1..k + 1]);
    let (north, south, north_d, south_d) = (&n[..k], &s[..k], &dn[..k], &ds[..k]);
    let (max_eta, min_eta) = (&mut seen.max_eta[..k], &mut seen.min_eta[..k]);
    let (arrival, speed) = (&mut seen.arrival_s[..k], &mut seen.max_speed[..k]);
    let (time, height) = (clock.time_s, clock.arrival_m);
    let (dry, film, measured) = (T::of(DRY_M), T::of(FILM_M), T::of(MEASURED_M));
    let seen_most = T::of(FROUDE_SEEN * FROUDE_SEEN * GRAVITY);
    for i in 0..k {
        let water = depth[i] + eta[i];
        let wet = water > film;
        let counts = wet | (depth[i] > T::ZERO);
        let e = eta[i].f32();
        max_eta[i] = if counts & (e > max_eta[i]) {
            e
        } else {
            max_eta[i]
        };
        min_eta[i] = if counts & (e < min_eta[i]) {
            e
        } else {
            min_eta[i]
        };
        let change = (eta[i] - offset[i]).abs().f32();
        let first = counts & (change >= height) & (time >= earliest[i]) & arrival[i].is_nan();
        arrival[i] = if first { time } else { arrival[i] };
        let x = (west[i] + east[i]) / (west_d[i] + east_d[i]).at_least(dry);
        let y = (north[i] + south[i]) / (north_d[i] + south_d[i]).at_least(dry);
        let squared = x * x + y * y;
        let s = squared.sqrt().f32();
        let real = (water > measured) & (squared <= seen_most * water);
        speed[i] = if real & (s > speed[i]) { s } else { speed[i] };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The speed on record of a cell with this much water, whose western and eastern
    /// faces have a flux and a depth.
    fn recorded(water: f32, west: [f32; 2], east: [f32; 2]) -> f32 {
        let (mut max_eta, mut min_eta) = ([f32::NEG_INFINITY], [f32::INFINITY]);
        let (mut arrival_s, mut max_speed) = ([f32::NAN], [0.0]);
        let seen = Seen {
            max_eta: &mut max_eta,
            min_eta: &mut min_eta,
            arrival_s: &mut arrival_s,
            max_speed: &mut max_speed,
        };
        let still = [&[0.0][..], &[10.0][..]];
        let clock = Clock {
            time_s: 1.0,
            arrival_m: 0.01,
        };
        note(
            seen,
            [&[0.0], &[water], &[0.0]],
            [&[west[0], east[0]], &[west[1], east[1]]],
            [still, still],
            &[0.0],
            clock,
        );
        max_speed[0]
    }

    #[test]
    fn the_speed_on_record_is_that_of_the_water_and_not_of_a_film() {
        let near = |a: f32, b: f32| assert!((a - b).abs() < 0.01, "{a} {b}");
        // 3 m/s from side to side.
        near(recorded(10.0, [30.0, 10.0], [30.0, 10.0]), 3.0);
        // Land in the west, with a millimetre as fast as the limit allows.
        near(recorded(13.0, [0.0313, 0.001], [0.0, 15.0]), 0.0);
        // A shallow cell beside a deep one: not 40 m/s.
        near(recorded(1.0, [2.0, 1.0], [40.0, 20.0]), 2.0);
        // The cell runs dry: the depth at the face is gone, the flux not yet.
        near(recorded(0.5, [0.0, 0.0], [3.0, 0.1]), 0.0);
        // Five centimetres do not count.
        near(recorded(0.05, [0.05, 0.05], [0.05, 0.05]), 0.0);
    }
}
