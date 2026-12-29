//! The border between a grid and the finer one inside it.
//!
//! The two grids are one staggered grid whose cells are smaller in the middle:
//! the fluxes across the border belong to the finer grid, one for each of its
//! faces. Their pressure term takes the surface of the coarse cell outside,
//! interpolated along the border, and the coarse cell gets back exactly those
//! fluxes, spread with the transpose of the same interpolation. So no water is
//! lost at the border, and the pressure does no work there that is not in the
//! waves, which is what makes the coupling stable over any sea floor. The Coriolis
//! force on the border fluxes is spread in the same way.
//!
//! The finer grid takes several steps for one of the coarse grid. Meanwhile the
//! ring of coarse cells around it goes along in the small steps, with the other
//! fluxes of these cells held; afterwards the coarse grid does its step with the
//! mean of the border fluxes and finds the same surface in the ring.
//!
//! The manuals of TUNAMI (chapter 7) and COMCOT (section 2.3) interpolate the
//! coarse flux and give back the mean surface instead. That gains some percent
//! of energy a step over rough ground and does not last through a day.
//!
//! Waves of about two steps of the coarse grid can still resonate with it. A
//! light damping of the divergence in the finer cells next to the border holds
//! them down; waves the coarse grid can carry do not notice it.

mod covered;
mod side;

use rayon::prelude::*;

use super::layout::{Layout, RowsMut, Waves, Window};
use super::metric::Row;
use super::real::Real;
pub use covered::{agree, apart, fill_strip, hide_covered, place};
use side::{Side, set};

/// Weight of the change of the surface in the damped cells.
const DAMPING: f64 = 0.05;
/// The largest Courant number at which the damped cells are stable.
pub const MOST_COURANT: f64 = 0.95;
/// Surface and flux over the wave speed that count as movement, m.
const MOVES_M: f64 = 1e-6;

/// The border of one inner grid.
pub struct Nest<T> {
    pub covered: Window,
    pub ratio: usize,
    pub steps: usize,
    sides: Vec<Side<T>>,
}

/// What the border needs to know of a grid.
#[derive(Clone, Copy)]
pub struct View<'a, T> {
    pub layout: Layout,
    pub rows: &'a [Row<T>],
    /// The depth the waves feel, with ghost cells.
    pub depth: &'a [T],
    /// ½·g·n²·Δt; `None` for linear waves, whose border keeps the still depth.
    pub friction: Option<T>,
}

impl<T: Real> Nest<T> {
    /// `steps` small steps of `fine` make one of `coarse`.
    pub fn new(
        covered: Window,
        ratio: usize,
        steps: usize,
        coarse: &View<'_, T>,
        fine: &View<'_, T>,
    ) -> Self {
        let sides = [(true, true), (true, false), (false, true), (false, false)]
            .into_iter()
            .map(|(east, low)| Side::new(covered, ratio, steps, coarse, fine, (east, low)))
            .collect();
        Self {
            covered,
            ratio,
            steps,
            sides,
        }
    }

    /// Takes the ring over from the coarse grid at the start of its step.
    pub fn begin(&mut self, coarse: &View<'_, T>, waves: &Waves<T>, fine: &mut [&mut Waves<T>; 2]) {
        for side in &mut self.sides {
            side.begin(coarse, waves, fine, (self.ratio, self.steps));
        }
    }

    /// Goes on by a small step: `new` holds the surface and the fluxes of the fine
    /// grid without the ones across the border, which this sets.
    pub fn step(&mut self, fine: &View<'_, T>, old: &Waves<T>, new: &mut Waves<T>) {
        for side in &mut self.sides {
            side.step(fine, old, new, self.ratio);
        }
    }

    /// Hands the mean border fluxes to the coarse grid before its own step.
    /// `true` when anything moves there.
    pub fn end(&self, coarse: &mut Waves<T>) -> bool {
        let share = T::of(1.0 / self.steps as f64);
        let mut moves = false;
        for side in &self.sides {
            for (k, &face) in side.coarse.iter().enumerate() {
                let flux = side.sum[k] * share;
                moves |= flux != T::ZERO;
                set(side.east, coarse, face, flux);
            }
        }
        moves
    }

    /// The cells of the fine grid at the border where something comes in.
    pub fn stirred(&self, layout: &Layout, waves: &Waves<T>) -> Window {
        let mut out = Window::EMPTY;
        for side in &self.sides {
            let flux = if side.east { &waves.m } else { &waves.n };
            for (k, &c) in side.cells.iter().enumerate() {
                let h = side.depth[k].f64();
                let moves = h > 0.0
                    && (flux[side.faces[k]].f64().abs() > MOVES_M * (9.81 * h).sqrt()
                        || side.eta[k / self.ratio].f64().abs() > MOVES_M);
                if moves {
                    out.include(c % layout.stride, c / layout.stride);
                }
            }
        }
        out
    }

    /// Damps the divergence in the cells next to the border.
    pub fn damp(&self, fine: &View<'_, T>, window: &Window, old: &Waves<T>, new: &mut Waves<T>) {
        if window.is_empty() {
            return;
        }
        let all = fine.layout.all();
        let (s, wide) = (fine.layout.stride, self.ratio);
        let eta = &new.eta;
        let change = |k: usize| eta[k] - old.eta[k];
        let factor = T::of(0.5 * DAMPING);
        let least = T::of(1.0);
        let spot = |m: &mut RowsMut<'_, T>,
                    n: &mut RowsMut<'_, T>,
                    i: usize,
                    j: usize,
                    rows: bool,
                    columns: bool| {
            let k = j * s + i;
            let h = fine.depth[k];
            if h <= least {
                return;
            }
            let w = &fine.rows[j];
            // Both cells of a face must be in the strip.
            if columns && fine.depth[k + 1] > least {
                let d = factor * (h + fine.depth[k + 1]);
                let flux = &mut m.row_mut(j)[i];
                *flux = *flux - w.gx * d * (change(k + 1) - change(k));
            }
            if rows && fine.depth[k + s] > least {
                let d = factor * (h + fine.depth[k + s]);
                let flux = &mut n.row_mut(j)[i];
                *flux = *flux - w.gy * d * (change(k + s) - change(k));
            }
        };
        let near = |i: usize, j: usize| {
            i < all.i0 + wide || i + wide >= all.i1 || j < all.j0 + wide || j + wide >= all.j1
        };
        let rows = window.j0 * s..window.j1 * s;
        new.m[rows.clone()]
            .par_chunks_mut(s)
            .zip(new.n[rows].par_chunks_mut(s))
            .with_min_len(64)
            .enumerate()
            .for_each(|(k, (m, n))| {
                let j = window.j0 + k;
                let part = |data| RowsMut {
                    first: j,
                    stride: s,
                    data,
                };
                let (mut m, mut n) = (part(m), part(n));
                let whole = j < all.j0 + wide || j + wide >= all.j1;
                let parts = if whole {
                    [window.i0..window.i1, 0..0]
                } else {
                    let left = window.i0..window.i1.min(all.i0 + wide);
                    let right = window.i0.max((all.i1 - wide).max(left.end))..window.i1;
                    [left, right]
                };
                for i in parts.into_iter().flatten() {
                    let columns = i + 1 < all.i1 && near(i + 1, j);
                    let rows = j + 1 < all.j1 && near(i, j + 1);
                    spot(&mut m, &mut n, i, j, rows, columns);
                }
            });
    }
}
