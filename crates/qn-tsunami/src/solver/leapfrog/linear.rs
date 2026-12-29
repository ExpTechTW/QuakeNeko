//! Linear long waves on the staggered leap-frog grid.
//!
//! ```text
//! ∂η/∂t + 1/(R·cos φ)·[∂M/∂λ + ∂(N·cos φ)/∂φ] = 0
//! ∂M/∂t + g·h/(R·cos φ)·∂η/∂λ = f·N        f = 2·Ω·sin φ
//! ∂N/∂t + g·h/R·∂η/∂φ = −f·M
//! ```
//!
//! after the manual of TUNAMI-FF, the program for the far field (that of TUNAMI has
//! the plane equations only), and equations 2.1–2.3 and 2.16–2.19 of the COMCOT
//! manual (whose f lacks the factor 2; its program has it). The coast is a wall: the
//! flux through a face with land on one side stays zero.
//!
//! The manuals average the four neighbouring fluxes for the Coriolis force. With
//! a depth that changes from cell to cell that average does work and the waves
//! grow, by some e-folds a day over rough ground. Here the mean of the fluxes and
//! of the speeds times the local depth is taken, which is the same where the
//! depth is even and does no work anywhere (Espelid, Berntsen & Barthel, 2000).
//!
//! Land has `NAN` as its surface, so no comparison in the notes ever takes it.

use super::layout::{Layout, Waves, Window, row};
use super::metric::Row;
use super::real::Real;
use super::sweep::{Band, Clock, Offset, Scheme, Seen, join_seam};

pub struct Linear<'a, T> {
    pub layout: Layout,
    pub rows: &'a [Row<T>],
    /// Depth at the eastern and the northern faces, m; 0 where a face is closed.
    pub hx: &'a [T],
    pub hy: &'a [T],
    pub offset: &'a Offset<T>,
    /// See [`Level::earliest_s`](crate::solver::Level::earliest_s).
    pub earliest: &'a [f32],
    pub periodic: bool,
}

/// Mean depths of the faces from the depths of the cells (0 or less is land).
pub fn face_depths<T: Real>(layout: &Layout, depth: &[T]) -> (Vec<T>, Vec<T>) {
    let mean = |a: T, b: T| {
        if a > T::ZERO && b > T::ZERO {
            T::of(0.5) * (a + b)
        } else {
            T::ZERO
        }
    };
    let next = |step: usize| {
        (0..depth.len())
            .map(|k| depth.get(k + step).map_or(T::ZERO, |&d| mean(depth[k], d)))
            .collect::<Vec<_>>()
    };
    (next(1), next(layout.stride))
}

/// Rows a band keeps: the new surface of the row above it, and the speeds.
pub struct Scratch<T> {
    eta: Vec<T>,
    u: [Vec<T>; 2],
    v: [Vec<T>; 2],
}

impl<T: Real> Scheme<T> for Linear<'_, T> {
    type Scratch = Scratch<T>;

    fn layout(&self) -> &Layout {
        &self.layout
    }

    fn scratch(&self) -> Scratch<T> {
        let row = || vec![T::ZERO; self.layout.stride];
        Scratch {
            eta: row(),
            u: [row(), row()],
            v: [row(), row()],
        }
    }

    fn band(
        &self,
        old: &Waves<T>,
        window: &Window,
        clock: Clock,
        mut band: Band<'_, T>,
        scratch: &mut Scratch<T>,
    ) {
        let stride = self.layout.stride;
        let (a, b) = (window.i0, window.i1);
        let surface = |out: &mut [T], j: usize| {
            let w = &self.rows[j];
            out[a - 1] = row(&old.eta, stride, j)[a - 1];
            out[b] = row(&old.eta, stride, j)[b];
            continuity(
                &mut out[a..b],
                &row(&old.eta, stride, j)[a..b],
                &row(&old.m, stride, j)[a - 1..b],
                &row(&old.n, stride, j)[a..b],
                &row(&old.n, stride, j - 1)[a..b],
                w,
            );
            if self.periodic {
                join_seam(out);
            }
        };
        let speed = |out: &mut [T], flux: &[T], depth: &[T], j: usize| {
            speeds(
                &mut out[a - 1..b + 1],
                &row(flux, stride, j)[a - 1..b + 1],
                &row(depth, stride, j)[a - 1..b + 1],
            );
        };

        if band.goes_on {
            band.eta.row_mut(band.j0)[a - 1..b + 1].copy_from_slice(&scratch.eta[a - 1..b + 1]);
        } else {
            surface(band.eta.row_mut(band.j0), band.j0);
            speed(&mut scratch.v[0], &old.n, self.hy, band.j0 - 1);
            speed(&mut scratch.u[1], &old.m, self.hx, band.j0);
        }
        for j in band.j0..band.j1 {
            scratch.u.swap(0, 1);
            speed(&mut scratch.u[1], &old.m, self.hx, j + 1);
            speed(&mut scratch.v[1], &old.n, self.hy, j);
            if j + 1 < band.j1 {
                surface(band.eta.row_mut(j + 1), j + 1);
            } else if j + 1 < window.j1 {
                surface(&mut scratch.eta, j + 1);
            }
            let eta = band.eta.row(j);
            let above = if j + 1 < band.j1 {
                band.eta.row(j + 1)
            } else if j + 1 < window.j1 {
                &scratch.eta
            } else {
                row(&old.eta, stride, j + 1)
            };
            let w = &self.rows[j];
            let [u, u_above] = &scratch.u;
            let [v_below, v] = &scratch.v;
            flux_east(
                &mut band.m.row_mut(j)[a..b],
                &row(&old.m, stride, j)[a..b],
                &row(self.hx, stride, j)[a..b],
                &eta[a..b + 1],
                [&v[a..b + 1], &row(&old.n, stride, j)[a..b + 1]],
                [&v_below[a..b + 1], &row(&old.n, stride, j - 1)[a..b + 1]],
                w,
            );
            flux_north(
                &mut band.n.row_mut(j)[a..b],
                &row(&old.n, stride, j)[a..b],
                &row(self.hy, stride, j)[a..b],
                [&eta[a..b], &above[a..b]],
                [&u[a - 1..b], &row(&old.m, stride, j)[a - 1..b]],
                [&u_above[a - 1..b], &row(&old.m, stride, j + 1)[a - 1..b]],
                w,
            );
            note(
                band.seen.row(j, a, b),
                [&eta[a..b], &self.offset.row(j)[a..b]],
                &u[a - 1..b],
                [&v[a..b], &v_below[a..b]],
                &self.earliest[self.layout.inner(j, a, b)],
                clock,
            );
            scratch.v.swap(0, 1);
        }
    }
}

/// The new surface of a row. `m` begins one face to the west.
fn continuity<T: Real>(out: &mut [T], eta: &[T], m: &[T], n: &[T], south: &[T], w: &Row<T>) {
    let k = out.len();
    let (eta, west, east) = (&eta[..k], &m[..k], &m[1..k + 1]);
    let (n, south) = (&n[..k], &south[..k]);
    let (rx, rn, rs) = (w.rx, w.rn, w.rs);
    for i in 0..k {
        out[i] = eta[i] - (rx * (east[i] - west[i]) + (rn * n[i] - rs * south[i]));
    }
}

fn speeds<T: Real>(out: &mut [T], flux: &[T], depth: &[T]) {
    let k = out.len();
    let (flux, depth) = (&flux[..k], &depth[..k]);
    for i in 0..k {
        let u = flux[i] / depth[i];
        out[i] = if depth[i] > T::ZERO { u } else { T::ZERO };
    }
}

/// The new flux to the east. `north` and `south` are the speed and the flux to
/// the north on both sides of the row, one longer than the row.
fn flux_east<T: Real>(
    out: &mut [T],
    m: &[T],
    depth: &[T],
    eta: &[T],
    north: [&[T]; 2],
    south: [&[T]; 2],
    w: &Row<T>,
) {
    let k = out.len();
    let (m, depth, here, east) = (&m[..k], &depth[..k], &eta[..k], &eta[1..k + 1]);
    let (vn, vn_e, n, n_e) = (
        &north[0][..k],
        &north[0][1..k + 1],
        &north[1][..k],
        &north[1][1..k + 1],
    );
    let (vs, vs_e, s, s_e) = (
        &south[0][..k],
        &south[0][1..k + 1],
        &south[1][..k],
        &south[1][1..k + 1],
    );
    let eighth = T::of(0.125);
    let (g, fn_, fs, keep) = (w.gx, eighth * w.fn_, eighth * w.fs, w.keep);
    for i in 0..k {
        let turn = depth[i] * (fn_ * (vn[i] + vn_e[i]) + fs * (vs[i] + vs_e[i]))
            + (fn_ * (n[i] + n_e[i]) + fs * (s[i] + s_e[i]));
        let flux = keep * (m[i] - g * depth[i] * (east[i] - here[i]) + turn);
        out[i] = if depth[i] > T::ZERO { flux } else { T::ZERO };
    }
}

/// The new flux to the north. `here` and `above` are the speed and the flux to
/// the east in the rows on both sides of the face, beginning one face to the west.
fn flux_north<T: Real>(
    out: &mut [T],
    n: &[T],
    depth: &[T],
    eta: [&[T]; 2],
    here: [&[T]; 2],
    above: [&[T]; 2],
    w: &Row<T>,
) {
    let k = out.len();
    let (n, depth, low, high) = (&n[..k], &depth[..k], &eta[0][..k], &eta[1][..k]);
    let (u, u_e, m, m_e) = (
        &here[0][..k],
        &here[0][1..k + 1],
        &here[1][..k],
        &here[1][1..k + 1],
    );
    let (a, a_e, b, b_e) = (
        &above[0][..k],
        &above[0][1..k + 1],
        &above[1][..k],
        &above[1][1..k + 1],
    );
    let (g, f, keep) = (w.gy, T::of(0.125) * w.ff, w.keep);
    for i in 0..k {
        let turn = f
            * (depth[i] * ((u[i] + u_e[i]) + (a[i] + a_e[i]))
                + ((m[i] + m_e[i]) + (b[i] + b_e[i])));
        let flux = keep * (n[i] - g * depth[i] * (high[i] - low[i]) - turn);
        out[i] = if depth[i] > T::ZERO { flux } else { T::ZERO };
    }
}

/// Keeps the extremes of a row. `u` begins one face to the west.
fn note<T: Real>(
    seen: Seen<'_>,
    cell: [&[T]; 2],
    u: &[T],
    v: [&[T]; 2],
    earliest: &[f32],
    clock: Clock,
) {
    let k = seen.max_eta.len();
    let earliest = &earliest[..k];
    let (eta, offset) = (&cell[0][..k], &cell[1][..k]);
    let (west, east, v, south) = (&u[..k], &u[1..k + 1], &v[0][..k], &v[1][..k]);
    let (max_eta, min_eta) = (&mut seen.max_eta[..k], &mut seen.min_eta[..k]);
    let (arrival, speed) = (&mut seen.arrival_s[..k], &mut seen.max_speed[..k]);
    let (time, height) = (clock.time_s, clock.arrival_m);
    let half = T::of(0.5);
    for i in 0..k {
        let e = eta[i].f32();
        max_eta[i] = if e > max_eta[i] { e } else { max_eta[i] };
        min_eta[i] = if e < min_eta[i] { e } else { min_eta[i] };
        let change = (eta[i] - offset[i]).abs().f32();
        let first = (change >= height) & (time >= earliest[i]) & arrival[i].is_nan();
        arrival[i] = if first { time } else { arrival[i] };
        let (x, y) = (half * (west[i] + east[i]), half * (v[i] + south[i]));
        let s = (x * x + y * y).sqrt().f32();
        speed[i] = if s > speed[i] { s } else { speed[i] };
    }
}
