//! Goes once over a grid in bands of rows, on all threads.
//!
//! A band reads the old waves everywhere and writes the new ones in its own rows
//! only. What it needs of the new surface in its neighbours it works out again
//! for itself, unless the thread has it from the band before. So the bands never
//! wait for each other, and the result does not depend on who does which.

use std::ops::Range;

use super::layout::{GHOST, Layout, RowsMut, Waves, Window};
use super::real::Real;
use crate::solver::Extremes;
use crate::solver::runs::in_runs;

/// Fewer cells than this are not worth waking other threads for.
const SERIAL_CELLS: usize = 16_384;
/// Rows of a band. A thread does many of them one after the other.
const BAND_ROWS: usize = 4;

/// The rows of a sweep that one thread writes.
pub struct Band<'a, T> {
    pub j0: usize,
    pub j1: usize,
    pub eta: RowsMut<'a, T>,
    pub m: RowsMut<'a, T>,
    pub n: RowsMut<'a, T>,
    pub seen: SeenRows<'a>,
    /// Whether the scratch still has what the band before this one left there.
    pub goes_on: bool,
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
    let threads = if window.cells() < SERIAL_CELLS {
        1
    } else {
        rayon::current_num_threads().min(rows.div_ceil(2 * BAND_ROWS))
    };
    while scratch.len() < threads {
        scratch.push(scheme.scratch());
    }
    let bands = bands(scheme.layout(), window, new, seen);
    in_runs(bands, &mut scratch[..threads], |band, scratch, goes_on| {
        scheme.band(old, window, clock, Band { goes_on, ..band }, scratch);
    });
}

/// The rows of `window` in bands, from the south to the north.
fn bands<'a, T: Real>(
    layout: &Layout,
    window: &Window,
    new: &'a mut Waves<T>,
    seen: &'a mut Extremes,
) -> impl Iterator<Item = Band<'a, T>> {
    let (stride, nx) = (layout.stride, layout.nx);
    let waves = window.j0 * stride..window.j1 * stride;
    let cells = (window.j0 - GHOST) * nx..(window.j1 - GHOST) * nx;
    let (a, b) = (BAND_ROWS * stride, BAND_ROWS * nx);
    let mut eta = new.eta[waves.clone()].chunks_mut(a);
    let mut m = new.m[waves.clone()].chunks_mut(a);
    let mut n = new.n[waves].chunks_mut(a);
    let mut max_eta = seen.max_eta[cells.clone()].chunks_mut(b);
    let mut min_eta = seen.min_eta[cells.clone()].chunks_mut(b);
    let mut arrival_s = seen.arrival_s[cells.clone()].chunks_mut(b);
    let mut max_speed = seen.max_speed[cells].chunks_mut(b);
    let end = window.j1;
    (window.j0..end).step_by(BAND_ROWS).map_while(move |first| {
        let rows = |data| RowsMut {
            first,
            stride,
            data,
        };
        Some(Band {
            j0: first,
            j1: (first + BAND_ROWS).min(end),
            eta: rows(eta.next()?),
            m: rows(m.next()?),
            n: rows(n.next()?),
            seen: SeenRows {
                first,
                nx,
                max_eta: max_eta.next()?,
                min_eta: min_eta.next()?,
                arrival_s: arrival_s.next()?,
                max_speed: max_speed.next()?,
            },
            goes_on: false,
        })
    })
}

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
    use super::super::linear::{Linear, face_depths};
    use super::super::metric;
    use super::super::nonlinear::Nonlinear;
    use super::super::tests::shore::rough;
    use super::*;

    /// A band that begins anew works out the rows around it for itself. It has to come
    /// to what the band before it would have left, also where fluxes are cut and held
    /// below the limit, or the result would depend on the threads.
    #[test]
    fn a_band_that_begins_anew_gives_what_one_that_goes_on_gives() {
        let field = rough(60, 41, 200.0, 11);
        let layout = Layout::new(&field.grid);
        let rows = metric::rows::<f32>(&field.grid, 1.0, true);
        let noise = |seed, size| {
            let field = rough(64, 45, 200.0, seed);
            let bounded = |d: &f32| size * (d / 60.0).clamp(-1.0, 1.0);
            field.data.iter().map(bounded).collect::<Vec<f32>>()
        };
        let old = Waves {
            eta: noise(1, 5.0),
            m: noise(2, 400.0),
            n: noise(3, 400.0),
        };
        let depth = layout.pad(&field.data, -100.0);
        let offset = Offset::new(layout.stride, vec![0.0; layout.len()]);
        let earliest = vec![0.0; field.data.len()];
        let nonlinear = Nonlinear {
            layout,
            rows: &rows,
            depth: &depth,
            offset: &offset,
            earliest: &earliest,
            periodic: false,
            friction: 0.003,
        };
        bands_join(&nonlinear, &old);
        let (hx, hy) = face_depths(&layout, &depth);
        let linear = Linear {
            layout,
            rows: &rows,
            hx: &hx,
            hy: &hy,
            offset: &offset,
            earliest: &earliest,
            periodic: false,
        };
        bands_join(&linear, &old);
    }

    fn bands_join<S: Scheme<f32>>(scheme: &S, old: &Waves<f32>) {
        let layout = scheme.layout();
        let all = layout.all();
        let clock = Clock {
            time_s: 1.0,
            arrival_m: 0.01,
        };
        let results = [false, true].map(|anew| {
            let mut new = old.clone();
            let none = vec![0.0; layout.nx * layout.ny];
            let mut seen = Extremes {
                max_eta: none.clone(),
                min_eta: none.clone(),
                arrival_s: none.clone(),
                max_speed: none,
            };
            let mut scratch = scheme.scratch();
            for (k, band) in bands(layout, &all, &mut new, &mut seen).enumerate() {
                let goes_on = k > 0 && !anew;
                if anew {
                    scratch = scheme.scratch();
                }
                scheme.band(old, &all, clock, Band { goes_on, ..band }, &mut scratch);
            }
            [new.eta, new.m, new.n, seen.max_speed]
                .map(|v| v.into_iter().map(f32::to_bits).collect::<Vec<_>>())
        });
        for (goes_on, anew) in results[0].iter().zip(&results[1]) {
            let differ = goes_on.iter().zip(anew).filter(|(a, b)| a != b).count();
            assert_eq!(differ, 0, "of {}", anew.len());
        }
    }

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
