//! How the arrays of a grid lie in memory, and the part of it that moves.

use std::ops::Range;

use super::real::Real;
use crate::grid::Grid;

/// Cells around the grid on every side: the edge fluxes and what a finer or
/// coarser grid says about the neighbourhood.
pub const GHOST: usize = 2;

/// Rows of `nx` cells with [`GHOST`] cells before and after, and as many rows
/// below and above. Indices of the solver count from the first ghost cell, so
/// the cell (i, j) of the grid is (i + 2, j + 2) here.
///
/// The flux through the eastern face of a cell has the index of the cell, and so
/// has the one through its northern face.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub nx: usize,
    pub ny: usize,
    pub stride: usize,
}

impl Layout {
    pub fn new(grid: &Grid) -> Self {
        Self {
            nx: grid.nx,
            ny: grid.ny,
            stride: grid.nx + 2 * GHOST,
        }
    }

    pub fn len(&self) -> usize {
        self.stride * (self.ny + 2 * GHOST)
    }

    /// Index of a cell in the solver's count.
    pub fn at(&self, i: usize, j: usize) -> usize {
        j * self.stride + i
    }

    /// Where columns `a..b` of row `j` are in a field without ghost cells.
    #[inline(always)]
    pub fn inner(&self, j: usize, a: usize, b: usize) -> Range<usize> {
        let row = (j - GHOST) * self.nx;
        row + a - GHOST..row + b - GHOST
    }

    /// The first column and row of the grid, and the ones behind the last.
    pub fn all(&self) -> Window {
        Window {
            i0: GHOST,
            i1: GHOST + self.nx,
            j0: GHOST,
            j1: GHOST + self.ny,
        }
    }

    /// `values` of a grid with `outside` in the ghost cells.
    pub fn pad<T: Real>(&self, values: &[f32], outside: f64) -> Vec<T> {
        let mut out = vec![T::of(outside); self.len()];
        for (j, row) in values.chunks_exact(self.nx).enumerate() {
            let at = self.at(GHOST, j + GHOST);
            for (o, &v) in out[at..at + self.nx].iter_mut().zip(row) {
                *o = T::of(f64::from(v));
            }
        }
        out
    }
}

/// A rectangle of cells; the upper bounds are not in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub i0: usize,
    pub i1: usize,
    pub j0: usize,
    pub j1: usize,
}

impl Window {
    /// Holds nothing and grows with [`Window::include`].
    pub const EMPTY: Self = Self {
        i0: usize::MAX,
        i1: 0,
        j0: usize::MAX,
        j1: 0,
    };

    pub fn is_empty(&self) -> bool {
        self.i0 >= self.i1 || self.j0 >= self.j1
    }

    pub fn cells(&self) -> usize {
        if self.is_empty() {
            0
        } else {
            (self.i1 - self.i0) * (self.j1 - self.j0)
        }
    }

    pub fn include(&mut self, i: usize, j: usize) {
        self.i0 = self.i0.min(i);
        self.i1 = self.i1.max(i + 1);
        self.j0 = self.j0.min(j);
        self.j1 = self.j1.max(j + 1);
    }

    pub fn union(&mut self, o: Self) {
        if !o.is_empty() {
            self.include(o.i0, o.j0);
            self.include(o.i1 - 1, o.j1 - 1);
        }
    }

    /// Larger by `by` cells on every side, but not beyond `limit`.
    pub fn grown(&self, by: usize, limit: Self) -> Self {
        if self.is_empty() {
            return *self;
        }
        Self {
            i0: self.i0.saturating_sub(by).max(limit.i0),
            i1: (self.i1 + by).min(limit.i1),
            j0: self.j0.saturating_sub(by).max(limit.j0),
            j1: (self.j1 + by).min(limit.j1),
        }
    }
}

/// Surface and fluxes at one moment: the fluxes are half a step ahead of the
/// surface.
#[derive(Clone, Debug)]
pub struct Waves<T> {
    /// Surface above the still water level, m, never the total depth: that would
    /// cost four digits of an `f32` in the deep sea.
    pub eta: Vec<T>,
    /// Flux to the east through the eastern faces, m²/s.
    pub m: Vec<T>,
    /// Flux to the north through the northern faces, m²/s.
    pub n: Vec<T>,
}

impl<T: Real> Waves<T> {
    pub fn still(eta: Vec<T>) -> Self {
        let zero = vec![T::ZERO; eta.len()];
        Self {
            eta,
            m: zero.clone(),
            n: zero,
        }
    }
}

/// Some whole rows of an array that one thread writes.
pub struct RowsMut<'a, T> {
    pub first: usize,
    pub stride: usize,
    pub data: &'a mut [T],
}

impl<T> RowsMut<'_, T> {
    #[inline(always)]
    pub fn row(&self, j: usize) -> &[T] {
        &self.data[(j - self.first) * self.stride..][..self.stride]
    }
    #[inline(always)]
    pub fn row_mut(&mut self, j: usize) -> &mut [T] {
        &mut self.data[(j - self.first) * self.stride..][..self.stride]
    }
}

/// Row `j` of an array with rows of `stride`.
#[inline(always)]
pub fn row<T>(data: &[T], stride: usize, j: usize) -> &[T] {
    &data[j * stride..][..stride]
}
