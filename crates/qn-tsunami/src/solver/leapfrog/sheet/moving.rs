//! The part of a grid that moves.

use super::super::nonlinear::DRY_M;
use super::super::real::Real;
use super::Sheet;

/// Cells the moving part grows by when a wave comes near its border.
pub const GROWTH: usize = 8;

impl<T: Real> Sheet<T> {
    /// Lets no water out of the window, where nothing would take it up. The
    /// western and southern faces belong to cells outside and are never set.
    pub(super) fn shut_window(&mut self) {
        let (w, all, s) = (self.window, self.layout.all(), self.layout.stride);
        if w.is_empty() {
            return;
        }
        if w.i1 < all.i1 {
            for j in w.j0..w.j1 {
                self.next.m[j * s + w.i1 - 1] = T::ZERO;
            }
        }
        if w.j1 < all.j1 {
            self.next.n[(w.j1 - 1) * s..][w.i0..w.i1].fill(T::ZERO);
        }
    }

    /// Whether the water of a cell is off its rest.
    #[inline(always)]
    fn stirs(&self, k: usize) -> bool {
        let (eta, depth) = (self.next.eta[k], self.depth[k]);
        if depth > T::ZERO {
            eta.abs() > self.stir
        } else {
            depth + eta > T::of(DRY_M)
        }
    }

    /// Lets the window follow the waves; a wave crosses less than a cell a step.
    pub(super) fn follow(&mut self) {
        let all = self.layout.all();
        let mut w = self.window;
        if let Some(nest) = &self.nest {
            w.union(nest.stirred(&self.layout, &self.next));
        }
        if !w.is_empty() {
            let row = |j: usize| (w.i0..w.i1).any(|i| self.stirs(self.layout.at(i, j)));
            let column = |i: usize| (w.j0..w.j1).any(|j| self.stirs(self.layout.at(i, j)));
            let (south, north) = (w.j0 > all.j0, w.j1 < all.j1);
            let (west, east) = (w.i0 > all.i0, w.i1 < all.i1);
            let south = south && (row(w.j0) || row(w.j0 + 1));
            let north = north && (row(w.j1 - 1) || row(w.j1 - 2));
            let west = west && (column(w.i0) || column(w.i0 + 1));
            let east = east && (column(w.i1 - 1) || column(w.i1 - 2));
            let grown = w.grown(GROWTH, all);
            if south {
                w.j0 = grown.j0;
            }
            if north {
                w.j1 = grown.j1;
            }
            if west {
                w.i0 = grown.i0;
            }
            if east {
                w.i1 = grown.i1;
            }
        }
        self.window = w;
    }

    /// Whether waves can reach the grid from the one around it.
    pub(super) fn awake(&self, coarse: &Self) -> bool {
        let Some(nest) = &self.nest else {
            return true;
        };
        let (a, b) = (coarse.window, nest.covered.grown(1, coarse.layout.all()));
        !self.window.is_empty() || (a.i0 < b.i1 && b.i0 < a.i1 && a.j0 < b.j1 && b.j0 < a.j1)
    }
}
