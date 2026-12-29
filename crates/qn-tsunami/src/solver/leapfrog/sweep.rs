//! Goes once over a grid in bands of rows, on all threads.
//!
//! A band reads the old waves everywhere and writes the new ones in its own rows
//! only. What it needs of the new surface in its neighbours it works out again
//! for itself, so the bands never wait for each other and the result does not
//! depend on how many there are.

use std::ops::Range;

use rayon::prelude::*;

use super::layout::{GHOST, Layout, RowsMut, Waves, Window};
use super::real::Real;
use crate::solver::Extremes;

/// Fewer cells than this are not worth waking other threads for.
const SERIAL_CELLS: usize = 16_384;
/// Fewer rows cost too much for what a band works out twice.
const BAND_ROWS: usize = 20;

/// The rows of a sweep that one thread writes.
pub struct Band<'a, T> {
    pub j0: usize,
    pub j1: usize,
    pub eta: RowsMut<'a, T>,
    pub m: RowsMut<'a, T>,
    pub n: RowsMut<'a, T>,
    pub seen: SeenRows<'a>,
}

/// The rows of [`Extremes`] that belong to a [`Band`].
pub struct SeenRows<'a> {
    first: usize,
    nx: usize,
    max_eta: &'a mut [f32],
    min_eta: &'a mut [f32],
    arrival_s: &'a mut [f32],
    max_speed: &'a mut [f32],
}

/// One row of [`Extremes`].
pub struct Seen<'a> {
    pub max_eta: &'a mut [f32],
    pub min_eta: &'a mut [f32],
    pub arrival_s: &'a mut [f32],
    pub max_speed: &'a mut [f32],
}

impl SeenRows<'_> {
    /// Columns `i0..i1` of row `j`, in the solver's count.
    pub fn row(&mut self, j: usize, i0: usize, i1: usize) -> Seen<'_> {
        let from = (j - self.first) * self.nx + i0 - GHOST;
        let to = from + i1 - i0;
        Seen {
            max_eta: &mut self.max_eta[from..to],
            min_eta: &mut self.min_eta[from..to],
            arrival_s: &mut self.arrival_s[from..to],
            max_speed: &mut self.max_speed[from..to],
        }
    }
}

/// The equations of a grid.
pub trait Scheme<T: Real>: Sync {
    /// Rows that a band keeps between its steps.
    type Scratch: Send;
    fn layout(&self) -> &Layout;
    fn scratch(&self) -> Self::Scratch;
    /// The new waves in the rows of `band` inside `window`.
    fn band(
        &self,
        old: &Waves<T>,
        window: &Window,
        clock: Clock,
        band: Band<'_, T>,
        scratch: &mut Self::Scratch,
    );
}

/// What the notes of a step need to know.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    /// Seconds after the origin of the new surface.
    pub time_s: f32,
    /// Change of the surface that counts as the arrival, m.
    pub arrival_m: f32,
}

/// The surface that the earthquake itself left, without any wave: the arrival is
/// a change from it.
#[derive(Clone, Debug)]
pub struct Offset<T> {
    stride: usize,
    data: Vec<T>,
    /// The rows where it is not zero everywhere, and a row for the others: most
    /// of an ocean then needs no memory for it.
    rows: Range<usize>,
    zero: Vec<T>,
}

impl<T: Real> Offset<T> {
    pub fn new(stride: usize, data: Vec<T>) -> Self {
        let mut out = Self {
            stride,
            data,
            rows: 0..0,
            zero: vec![T::ZERO; stride],
        };
        out.measure();
        out
    }

    /// Changes it; `f` gets all of it.
    pub fn change(&mut self, f: impl FnOnce(&mut [T])) {
        f(&mut self.data);
        self.measure();
    }

    fn measure(&mut self) {
        let used = |(j, row): (usize, &[T])| row.iter().any(|v| *v != T::ZERO).then_some(j);
        let mut rows = self
            .data
            .chunks_exact(self.stride)
            .enumerate()
            .filter_map(used);
        let first = rows.next();
        self.rows = first.map_or(0..0, |a| a..rows.last().unwrap_or(a) + 1);
    }

    #[inline(always)]
    pub fn row(&self, j: usize) -> &[T] {
        if self.rows.contains(&j) {
            &self.data[j * self.stride..][..self.stride]
        } else {
            &self.zero
        }
    }
}

/// One step of `scheme` inside `window`; `new` is not touched outside it.
pub fn sweep<T: Real, S: Scheme<T>>(
    scheme: &S,
    window: &Window,
    clock: Clock,
    old: &Waves<T>,
    new: &mut Waves<T>,
    seen: &mut Extremes,
    scratch: &mut Vec<S::Scratch>,
) {
    if window.is_empty() {
        return;
    }
    let rows = window.j1 - window.j0;
    let threads = rayon::current_num_threads();
    let height = if threads == 1 || window.cells() < SERIAL_CELLS {
        rows
    } else {
        rows.div_ceil(3 * threads).max(BAND_ROWS)
    };
    while scratch.len() < rows.div_ceil(height) {
        scratch.push(scheme.scratch());
    }
    let layout = scheme.layout();
    let stride = layout.stride;
    let waves = window.j0 * stride..window.j1 * stride;
    let cells = (window.j0 - GHOST) * layout.nx..(window.j1 - GHOST) * layout.nx;
    let (a, b) = (height * stride, height * layout.nx);
    let bands = (
        new.eta[waves.clone()].par_chunks_mut(a),
        new.m[waves.clone()].par_chunks_mut(a),
        new.n[waves].par_chunks_mut(a),
        seen.max_eta[cells.clone()].par_chunks_mut(b),
        seen.min_eta[cells.clone()].par_chunks_mut(b),
        seen.arrival_s[cells.clone()].par_chunks_mut(b),
        seen.max_speed[cells].par_chunks_mut(b),
        scratch.par_iter_mut(),
    );
    let work =
        |k: usize,
         (eta, m, n, max_eta, min_eta, arrival_s, max_speed, scratch): Parts<'_, T, S>| {
            let first = window.j0 + k * height;
            let rows = |data| RowsMut {
                first,
                stride,
                data,
            };
            let band = Band {
                j0: first,
                j1: (first + height).min(window.j1),
                eta: rows(eta),
                m: rows(m),
                n: rows(n),
                seen: SeenRows {
                    first,
                    nx: layout.nx,
                    max_eta,
                    min_eta,
                    arrival_s,
                    max_speed,
                },
            };
            scheme.band(old, window, clock, band, scratch);
        };
    bands
        .into_par_iter()
        .enumerate()
        .for_each(|(k, parts)| work(k, parts));
}

type Parts<'a, T, S> = (
    &'a mut [T],
    &'a mut [T],
    &'a mut [T],
    &'a mut [f32],
    &'a mut [f32],
    &'a mut [f32],
    &'a mut [f32],
    &'a mut <S as Scheme<T>>::Scratch,
);

/// Copies the columns at the seam of a grid that goes round the Earth into the
/// ghost cells on the other side.
#[inline(always)]
pub fn join_seam<T: Copy>(row: &mut [T]) {
    let n = row.len();
    row[0] = row[n - 4];
    row[1] = row[n - 3];
    row[n - 2] = row[2];
    row[n - 1] = row[3];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_seam_joins_both_sides() {
        let mut row = [0, 0, 1, 2, 3, 4, 5, 0, 0];
        join_seam(&mut row);
        assert_eq!(row, [4, 5, 1, 2, 3, 4, 5, 1, 2]);
    }

    #[test]
    fn an_offset_keeps_only_the_rows_it_needs() {
        let mut offset = Offset::new(2, vec![0.0f32; 10]);
        assert_eq!(offset.rows, 0..0);
        offset.change(|d| (d[3], d[6]) = (1.0, 2.0));
        assert_eq!(offset.rows, 1..4);
        assert_eq!(
            (offset.row(1), offset.row(0)),
            (&[0.0, 1.0][..], &[0.0, 0.0][..])
        );
    }
}
