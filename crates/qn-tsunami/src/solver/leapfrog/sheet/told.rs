//! What a grid tells of its water.

use super::super::layout::{GHOST, Layout};
use super::super::metric::courant_rate;
use super::super::nonlinear::FILM_M;
use super::super::real::Real;
use super::{Sheet, Waters};
use crate::solver::{Extremes, Level};

impl<T: Real> Sheet<T> {
    pub fn surface_at(&self, i: usize, j: usize) -> f32 {
        let k = self.layout.at(i + GHOST, j + GHOST);
        let (eta, depth) = (self.now.eta[k], self.depth[k]);
        let nonlinear = matches!(self.waters, Waters::Nonlinear { .. });
        if nonlinear && depth <= T::ZERO && depth + eta <= T::of(FILM_M) {
            return f32::NAN;
        }
        eta.f32()
    }

    /// Puts the extremes `own` of this grid into those of the grid around it,
    /// which has `nx` columns: means over the cells with water, and the first
    /// arrival.
    pub fn tell_extremes(&self, own: &Extremes, coarse: &mut Extremes, nx: usize) {
        let Some(nest) = &self.nest else { return };
        let (w, r) = (nest.covered, nest.ratio);
        for j in w.j0..w.j1 {
            for i in w.i0..w.i1 {
                let (mut count, mut max, mut min, mut speed) = (0.0, 0.0, 0.0, 0.0);
                let mut arrival = f32::NAN;
                for y in (j - w.j0) * r..(j - w.j0 + 1) * r {
                    for x in (i - w.i0) * r..(i - w.i0 + 1) * r {
                        let k = y * self.grid.nx + x;
                        if !own.max_eta[k].is_finite() {
                            continue;
                        }
                        count += 1.0;
                        max += own.max_eta[k];
                        min += own.min_eta[k];
                        speed += own.max_speed[k];
                        arrival = arrival.min(own.arrival_s[k]);
                    }
                }
                let k = (j - GHOST) * nx + i - GHOST;
                let any = count > 0.0;
                coarse.max_eta[k] = if any { max / count } else { f32::NEG_INFINITY };
                coarse.min_eta[k] = if any { min / count } else { f32::INFINITY };
                coarse.max_speed[k] = if any { speed / count } else { 0.0 };
                coarse.arrival_s[k] = arrival;
            }
        }
    }

    /// The highest Courant number so far. With flooding the highest water counts,
    /// not the speed of the current.
    pub fn courant(&self) -> f64 {
        let nonlinear = matches!(self.waters, Waters::Nonlinear { .. });
        let nx = self.grid.nx;
        (0..self.grid.ny)
            .map(|j| {
                let deepest = (0..nx)
                    .map(|i| {
                        let d = self.depth[self.layout.at(i + GHOST, j + GHOST)].f64();
                        let high = f64::from(self.seen.max_eta[j * nx + i]);
                        if nonlinear && high.is_finite() {
                            d + high.max(0.0)
                        } else {
                            d
                        }
                    })
                    .fold(0.0, f64::max);
                courant_rate(&self.grid, j, deepest) * self.step_s
            })
            .fold(0.0, f64::max)
    }

    /// Water above the still water level outside the cells that `skip`, and all
    /// water on land.
    pub fn volume_m3(&self, skip: impl Fn(usize, usize) -> bool) -> f64 {
        (0..self.grid.ny)
            .map(|j| {
                let sum: f64 = (0..self.grid.nx)
                    .filter(|&i| !skip(i, j))
                    .map(|i| {
                        let k = self.layout.at(i + GHOST, j + GHOST);
                        let (eta, depth) = (self.now.eta[k].f64(), self.depth[k].f64());
                        match (depth > 0.0, &self.waters) {
                            (true, _) => eta,
                            (false, Waters::Linear { .. }) => 0.0,
                            (false, Waters::Nonlinear { .. }) => (depth + eta).max(0.0),
                        }
                    })
                    .sum();
                sum * self.grid.cell_area_m2(j)
            })
            .sum()
    }
}

/// What the first moment leaves in the extremes.
pub fn first_extremes<T: Real>(level: &Level, layout: &Layout, depth: &[T], eta: &[T]) -> Extremes {
    let grid = &level.depth.grid;
    let n = grid.len();
    let mut seen = Extremes {
        max_eta: vec![f32::NEG_INFINITY; n],
        min_eta: vec![f32::INFINITY; n],
        arrival_s: vec![f32::NAN; n],
        max_speed: vec![0.0; n],
    };
    for j in 0..grid.ny {
        for i in 0..grid.nx {
            let k = layout.at(i + GHOST, j + GHOST);
            if depth[k] > T::ZERO {
                let (e, at) = (eta[k].f32(), j * grid.nx + i);
                seen.max_eta[at] = e;
                seen.min_eta[at] = e;
            }
        }
    }
    seen
}
