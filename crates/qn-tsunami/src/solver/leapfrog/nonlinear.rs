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

use std::ops::Range;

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

/// Cells that are looked at together: where none of them needs a costly term, it is
/// left out for all of them. The result is the same to the last bit.
const PART: usize = 32;

/// The part of a row that begins at `i`. With the length in the type the loops over
/// it need no checks and are vectorised.
#[inline(always)]
fn part<T>(row: &[T], i: usize) -> &[T; PART] {
    row[i..].first_chunk().expect("a whole part")
}

#[inline(always)]
fn part_mut<T>(row: &mut [T], i: usize) -> &mut [T; PART] {
    row[i..].first_chunk_mut().expect("a whole part")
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
    /// Share of the outflow of a cell that its water allows, and whether there is one
    /// below 1 in the row. Where there is none the row is not kept.
    share: Ring<T>,
    cuts: [bool; 4],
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
    pushed: Pushed<T>,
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
            cuts: [false; 4],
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
            pushed: Pushed {
                push: row(),
                speed2: row(),
            },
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
        let from = if band.goes_on {
            band.j0 + 2
        } else {
            self.shares(old, window, first - 1, s);
            first - 1
        };
        for top in from..band.j1 + 2 {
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
        s.cuts[j & 3] = false;
        if j < window.j0 || j >= window.j1 {
            return;
        }
        let stride = self.layout.stride;
        let out = s.share.at_mut(j);
        let cuts = outflow_shares(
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
            &self.rows[j],
        );
        if cuts {
            s.cuts[j & 3] = true;
            out[a - 1] = T::ONE;
            out[b] = T::ONE;
            if self.periodic {
                join_seam(out);
            }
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
        let [here, above] = [j, j + 1].map(|j| s.cuts[j & 3].then(|| s.share.at(j)));
        if let Some(share) = here {
            cut(
                &mut m_out[a - 1..b],
                Some(&share[a - 1..b]),
                Some(&share[a..b + 1]),
            );
        }
        if here.is_some() || above.is_some() {
            cut(
                &mut n_out[a..b],
                here.map(|s| &s[a..b]),
                above.map(|s| &s[a..b]),
            );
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
        let pushed = &mut s.pushed;
        east(
            &mut pushed.push[..b - a],
            &mut pushed.speed2,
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
        );
        moved(
            &mut band.m.row_mut(j)[a..b],
            &s.m.at(j)[a..b],
            pushed,
            &s.dx.at(j)[a..b],
            [w.keep, self.friction],
        );
        carried_east(
            &mut s.m_mean[a - 1..b + 1],
            &mut s.gx[a - 1..b + 1],
            &s.v.at(j)[a - 1..b + 1],
            &s.m.at(j)[a - 2..b + 1],
            &s.m.at(j + 1)[a - 2..b + 1],
        );
        north(
            &mut pushed.push[..b - a],
            &mut pushed.speed2,
            [
                &s.gx[a - 1..b + 1],
                &s.u.at(j)[a - 1..b],
                &s.u.at(j + 1)[a - 1..b],
            ],
            [
                &s.v.at(j)[a..b],
                &s.dy.at(j)[a..b],
                &s.py.at(j)[a..b],
                &s.m_mean[a..b],
                &s.gy.at(j - 1)[a..b],
                &s.gy.at(j)[a..b],
                &s.gy.at(j + 1)[a..b],
            ],
            w,
        );
        moved(
            &mut band.n.row_mut(j)[a..b],
            &s.n.at(j)[a..b],
            pushed,
            &s.dy.at(j)[a..b],
            [w.keep, self.friction],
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

/// Whether a cell cannot pay for its outflow; `out` is written only then. `m` begins
/// one face to the west.
#[inline(never)]
fn outflow_shares<T: Real>(
    out: &mut [T],
    cell: [&[T]; 2],
    m: &[T],
    n: [&[T]; 2],
    w: &Row<T>,
) -> bool {
    let k = out.len();
    let (eta, depth, west, east) = (&cell[0][..k], &cell[1][..k], &m[..k], &m[1..k + 1]);
    let (n, south) = (&n[0][..k], &n[1][..k]);
    let (rx, rn, rs) = (w.rx, w.rn, w.rs);
    let gone = |i: usize| {
        rx * (east[i].at_least(T::ZERO) - west[i].at_most(T::ZERO))
            + (rn * n[i].at_least(T::ZERO) - rs * south[i].at_most(T::ZERO))
    };
    let has = |i: usize| (depth[i] + eta[i]).at_least(T::ZERO);
    let mut short = 0;
    for i in 0..k {
        short |= u32::from(gone(i) > has(i));
    }
    if short == 0 {
        return false;
    }
    for (i, out) in out.iter_mut().enumerate() {
        let (gone, has) = (gone(i), has(i));
        let share = has / gone;
        *out = if gone > has { share } else { T::ONE };
    }
    true
}

/// Cuts fluxes to the share of the cell they come from; `None` is a row that can pay.
fn cut<T: Real>(flux: &mut [T], behind: Option<&[T]>, ahead: Option<&[T]>) {
    match (behind, ahead) {
        (Some(behind), Some(ahead)) => cut_by(flux, |i| behind[i], |i| ahead[i]),
        (Some(behind), None) => cut_by(flux, |i| behind[i], |_| T::ONE),
        (None, Some(ahead)) => cut_by(flux, |_| T::ONE, |i| ahead[i]),
        (None, None) => {}
    }
}

#[inline(always)]
fn cut_by<T: Real>(flux: &mut [T], behind: impl Fn(usize) -> T, ahead: impl Fn(usize) -> T) {
    for (i, flux) in flux.iter_mut().enumerate() {
        // Both are read first: a read that depends on the sign would keep the
        // loop from being vectorised.
        let (from_behind, from_ahead) = (behind(i), ahead(i));
        let q = *flux;
        *flux = q * if q > T::ZERO { from_behind } else { from_ahead };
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
    let ([e0, e1], [h0, h1]) = (eta, depth);
    let k = speed.len();
    let whole = k - k % PART;
    for i in (0..whole).step_by(PART) {
        let open = open_faces(
            part_mut(speed, i),
            part_mut(over, i),
            part_mut(pressure, i),
            part(flux, i),
            [part(e0, i), part(e1, i)],
            [part(h0, i), part(h1, i)],
            gravity,
        );
        if !open {
            let r = i..i + PART;
            any_faces(
                &mut speed[r.clone()],
                &mut over[r.clone()],
                &mut pressure[r.clone()],
                &mut flux[r.clone()],
                [&e0[r.clone()], &e1[r.clone()]],
                [&h0[r.clone()], &h1[r]],
                gravity,
            );
        }
    }
    any_faces(
        &mut speed[whole..],
        &mut over[whole..],
        &mut pressure[whole..],
        &mut flux[whole..],
        [&e0[whole..], &e1[whole..]],
        [&h0[whole..], &h1[whole..]],
        gravity,
    );
}

/// What [`any_faces`] gives where there is water on both sides and no current near the
/// limit; `false` when that is not so everywhere.
#[inline(never)]
fn open_faces<T: Real>(
    speed: &mut [T; PART],
    over: &mut [T; PART],
    pressure: &mut [T; PART],
    flux: &[T; PART],
    [e0, e1]: [&[T; PART]; 2],
    [h0, h1]: [&[T; PART]; 2],
    gravity: T,
) -> bool {
    let (half, dry) = (T::of(0.5), T::of(DRY_M));
    // The limit is at least this times the depth.
    let limit = T::of(FROUDE * GRAVITY.sqrt());
    let mut other = 0;
    for i in 0..PART {
        let sill = -h0[i].at_most(h1[i]);
        let low = e0[i].at_most(e1[i]);
        let d = half * ((h0[i] + e0[i]) + (h1[i] + e1[i]));
        let open = (low > sill) & (d > dry) & (flux[i].abs() <= limit * d);
        other |= u32::from(!open);
        over[i] = d;
        speed[i] = flux[i] / d;
        pressure[i] = gravity * d * (e1[i] - e0[i]);
    }
    other == 0
}

#[inline(never)]
fn any_faces<T: Real>(
    speed: &mut [T],
    over: &mut [T],
    pressure: &mut [T],
    flux: &mut [T],
    [e0, e1]: [&[T]; 2],
    [h0, h1]: [&[T]; 2],
    gravity: T,
) {
    let k = speed.len();
    let (over, pressure, flux) = (&mut over[..k], &mut pressure[..k], &mut flux[..k]);
    let (e0, e1, h0, h1) = (&e0[..k], &e1[..k], &h0[..k], &h1[..k]);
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

/// The fluxes `out` after friction and a push: what [`rubbed`] gives, or 0 in a dry
/// face. Where friction is less than the type can tell from none it is left out.
fn moved<T: Real>(out: &mut [T], old: &[T], pushed: &Pushed<T>, d: &[T], [keep, k]: [T; 2]) {
    let n = out.len();
    let (push, speed2) = (&pushed.push[..n], &pushed.speed2[..n]);
    let whole = n - n % PART;
    for i in (0..whole).step_by(PART) {
        if smooth(part(speed2, i), part(d, i), k) {
            let (out, old, push) = (part_mut(out, i), part(old, i), part(push, i));
            for c in 0..PART {
                out[c] = keep * (old[c] + push[c]);
            }
        } else {
            let r = i..i + PART;
            let (out, old) = (&mut out[r.clone()], &old[r.clone()]);
            rough(
                out,
                old,
                &push[r.clone()],
                &speed2[r.clone()],
                &d[r],
                [keep, k],
            );
        }
    }
    let r = whole..n;
    let (out, old) = (&mut out[r.clone()], &old[r.clone()]);
    rough(
        out,
        old,
        &push[r.clone()],
        &speed2[r.clone()],
        &d[r],
        [keep, k],
    );
}

/// Whether all faces are wet and 1 − r and 1 + r of [`rubbed`] are 1 in all of them.
#[inline(always)]
fn smooth<T: Real>(speed2: &[T; PART], d: &[T; PART], k: T) -> bool {
    // Neither is negative, and then their bits have the same order as they. The
    // processor finds the greatest of whole numbers without a branch.
    let (mut fastest, mut least) = (0, i32::MAX);
    for i in 0..PART {
        fastest = fastest.max(speed2[i].f32().to_bits() as i32);
        least = least.min(d[i].f32().to_bits() as i32);
    }
    let [fastest, least] = [fastest, least].map(|v| T::of_f32(f32::from_bits(v as u32)));
    let root = least.inv_cbrt();
    let root2 = root * root;
    // A quarter of the step from 1 to the next number, less a margin for rounding.
    let none = T::of(0.24) * T::EPSILON;
    least > T::of(DRY_M) && k * fastest.sqrt() * (root2 * root2) <= none
}

#[inline(never)]
fn rough<T: Real>(
    out: &mut [T],
    old: &[T],
    push: &[T],
    speed2: &[T],
    d: &[T],
    [keep, friction]: [T; 2],
) {
    let n = out.len();
    let (old, push, speed2, d) = (&old[..n], &push[..n], &speed2[..n], &d[..n]);
    let dry = T::of(DRY_M);
    for i in 0..n {
        let wet = d[i] > dry;
        let depth = if wet { d[i] } else { T::ONE };
        let new = keep * rubbed(old[i], push[i], friction, speed2[i], depth);
        out[i] = if wet { new } else { T::ZERO };
    }
}

/// What drives the new fluxes of a row, and the square of the speed at its faces.
struct Pushed<T> {
    push: Vec<T>,
    speed2: Vec<T>,
}

/// The push to the east. `wide` are M and u from one face to the west to one to the
/// east, and v in this row and the one below, one longer than the row.
#[inline(never)]
fn east<T: Real>(push: &mut [T], speed2: &mut [T], wide: [&[T]; 4], row: [&[T]; 6], w: &Row<T>) {
    let k = push.len();
    let speed2 = &mut speed2[..k];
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
    let (half, quarter) = (T::of(0.5), T::of(0.25));
    let (rx, qy, tan) = (w.rx, w.qy, T::of(2.0) * w.tan);
    let f = half * (w.fn_ + w.fs) * half;
    for i in 0..k {
        let carried = rx * upwind(u[i], m_w[i] * u_w[i], m[i] * u[i], m_e[i] * u_e[i])
            + qy * upwind(n[i], below[i], here[i], above[i]);
        let v_mean = quarter * ((v[i] + v_e[i]) + (s[i] + s_e[i]));
        let turn = f * (d[i] * v_mean + n[i]) + tan * here[i];
        speed2[i] = u[i] * u[i] + v_mean * v_mean;
        push[i] = turn - carried - p[i];
    }
}

/// The push to the north. `wide` is what is carried eastwards, from one face to the
/// west to one to the east, and u in this row and the one above, beginning one face
/// to the west.
#[inline(never)]
fn north<T: Real>(push: &mut [T], speed2: &mut [T], wide: [&[T]; 3], row: [&[T]; 7], w: &Row<T>) {
    let k = push.len();
    let speed2 = &mut speed2[..k];
    let (g_w, g, g_e) = (&wide[0][..k], &wide[0][1..k + 1], &wide[0][2..k + 2]);
    let (u_w, u, a_w, a) = (
        &wide[1][..k],
        &wide[1][1..k + 1],
        &wide[2][..k],
        &wide[2][1..k + 1],
    );
    let (v, d, p) = (&row[0][..k], &row[1][..k], &row[2][..k]);
    let (m, below, here, above) = (&row[3][..k], &row[4][..k], &row[5][..k], &row[6][..k]);
    let (half, quarter) = (T::of(0.5), T::of(0.25));
    let (rx, qy, tan) = (w.rx_face, w.qy, w.tan_face);
    let f = half * w.ff;
    for i in 0..k {
        let carried = rx * upwind(m[i], g_w[i], g[i], g_e[i])
            + qy * upwind(v[i], below[i], here[i], above[i]);
        let u_mean = quarter * ((u[i] + u_w[i]) + (a[i] + a_w[i]));
        let turn = f * (d[i] * u_mean + m[i]) + tan * (u_mean * m[i] - here[i]);
        speed2[i] = v[i] * v[i] + u_mean * u_mean;
        push[i] = -(turn + carried + p[i]);
    }
}

/// Keeps the extremes of a row. `m` has the fluxes and the depths of the eastern faces
/// from one to the west on, `n` those of the northern and the southern faces.
///
/// The speed is that of the two faces weighted by their depths. A face to a dry cell is
/// some millimetres deep and as fast as a film can be, and beside a steep slope the
/// flux of the deep side would be too much for the depth of the cell itself. What
/// [`FROUDE_SEEN`] excludes does not count.
fn note<T: Real>(
    mut seen: Seen<'_>,
    cell: [&[T]; 3],
    m: [&[T]; 2],
    n: [[&[T]; 2]; 2],
    earliest: &[f32],
    clock: Clock,
) {
    let k = seen.max_eta.len();
    let ([eta, depth, offset], [m, dm], [[n, dn], [s, ds]]) = (cell, m, n);
    let (east, east_d) = (&m[1..], &dm[1..]);
    let surface = |seen: &mut Seen<'_>, r: Range<usize>| {
        note_surface(
            &mut seen.max_eta[r.clone()],
            &mut seen.min_eta[r.clone()],
            &mut seen.arrival_s[r.clone()],
            [&eta[r.clone()], &depth[r.clone()], &offset[r.clone()]],
            &earliest[r],
            clock,
        );
    };
    let speed = |seen: &mut Seen<'_>, r: Range<usize>| {
        note_speed(
            &mut seen.max_speed[r.clone()],
            [&eta[r.clone()], &depth[r.clone()]],
            [m, east, n, s].map(|x| &x[r.clone()]),
            [dm, east_d, dn, ds].map(|x| &x[r.clone()]),
        );
    };
    let whole = k - k % PART;
    for i in (0..whole).step_by(PART) {
        // Seldom, once the first waves are through.
        if new_surface(
            part(seen.max_eta, i),
            part(seen.min_eta, i),
            part(seen.arrival_s, i),
            [part(eta, i), part(depth, i), part(offset, i)],
            clock.arrival_m,
        ) {
            surface(&mut seen, i..i + PART);
        }
        if new_speed(
            part(seen.max_speed, i),
            [part(eta, i), part(depth, i)],
            [m, east, n, s].map(|x| part(x, i)),
            [dm, east_d, dn, ds].map(|x| part(x, i)),
        ) {
            speed(&mut seen, i..i + PART);
        }
    }
    surface(&mut seen, whole..k);
    speed(&mut seen, whole..k);
}

/// Whether [`note_surface`] may change anything.
#[inline(never)]
fn new_surface<T: Real>(
    max_eta: &[f32; PART],
    min_eta: &[f32; PART],
    arrival: &[f32; PART],
    [eta, depth, offset]: [&[T; PART]; 3],
    height: f32,
) -> bool {
    let film = T::of(FILM_M);
    let mut new = 0;
    for i in 0..PART {
        let counts = (depth[i] + eta[i] > film) | (depth[i] > T::ZERO);
        let e = eta[i].f32();
        let change = (eta[i] - offset[i]).abs().f32();
        let first = (change >= height) & arrival[i].is_nan();
        new |= u32::from(counts & ((e > max_eta[i]) | (e < min_eta[i]) | first));
    }
    new != 0
}

#[inline(never)]
fn note_surface<T: Real>(
    max_eta: &mut [f32],
    min_eta: &mut [f32],
    arrival: &mut [f32],
    [eta, depth, offset]: [&[T]; 3],
    earliest: &[f32],
    clock: Clock,
) {
    let k = max_eta.len();
    let (min_eta, arrival, earliest) = (&mut min_eta[..k], &mut arrival[..k], &earliest[..k]);
    let (eta, depth, offset) = (&eta[..k], &depth[..k], &offset[..k]);
    let (time, height, film) = (clock.time_s, clock.arrival_m, T::of(FILM_M));
    for i in 0..k {
        let counts = (depth[i] + eta[i] > film) | (depth[i] > T::ZERO);
        let e = eta[i].f32();
        let more = counts & (e > max_eta[i]);
        max_eta[i] = if more { e } else { max_eta[i] };
        let less = counts & (e < min_eta[i]);
        min_eta[i] = if less { e } else { min_eta[i] };
        let change = (eta[i] - offset[i]).abs().f32();
        let first = counts & (change >= height) & (time >= earliest[i]) & arrival[i].is_nan();
        arrival[i] = if first { time } else { arrival[i] };
    }
}

/// Whether [`note_speed`] may change anything, without its divisions and its root, with a
/// margin for rounding. Speeds of less than 1e-16 m/s, whose squares are too small for
/// the type, may be missed. `flux` and `over` are those of the faces in the west, east,
/// north and south.
#[inline(never)]
fn new_speed<T: Real>(
    speed: &[f32; PART],
    [eta, depth]: [&[T; PART]; 2],
    flux: [&[T; PART]; 4],
    over: [&[T; PART]; 4],
) -> bool {
    let ([west, east, north, south], [west_d, east_d, north_d, south_d]) = (flux, over);
    let (dry, measured) = (T::of(DRY_M), T::of(MEASURED_M));
    let shy = T::of(1.0 - 1e-5);
    let mut new = 0;
    for i in 0..PART {
        let dx = (west_d[i] + east_d[i]).at_least(dry);
        let dy = (north_d[i] + south_d[i]).at_least(dry);
        let x = (west[i] + east[i]) * dy;
        let y = (north[i] + south[i]) * dx;
        let most = T::of_f32(speed[i]) * dx * dy;
        let squared = x * x + y * y;
        let faster = (squared >= shy * (most * most)) & (squared > T::ZERO);
        new |= u32::from((depth[i] + eta[i] > measured) & faster);
    }
    new != 0
}

#[inline(never)]
fn note_speed<T: Real>(
    speed: &mut [f32],
    [eta, depth]: [&[T]; 2],
    flux: [&[T]; 4],
    over: [&[T]; 4],
) {
    let k = speed.len();
    let (eta, depth) = (&eta[..k], &depth[..k]);
    let [west, east, north, south] = flux.map(|x| &x[..k]);
    let [west_d, east_d, north_d, south_d] = over.map(|x| &x[..k]);
    let (dry, measured) = (T::of(DRY_M), T::of(MEASURED_M));
    let seen_most = T::of(FROUDE_SEEN * FROUDE_SEEN * GRAVITY);
    for i in 0..k {
        let water = depth[i] + eta[i];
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
