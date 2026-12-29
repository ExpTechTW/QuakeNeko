//! The dispersive terms of JAGURS, and those that COMCOT's linear grids lack.
//!
//! ```text
//! ∂M/∂t + … = h²/3·∂/∂x[∂/∂t(∂M/∂x + ∂N/∂y)]
//! ```
//!
//! and the same for N: the Boussinesq equations of Baba et al. (2015), with
//! ω² = g·k²·h/(1 + (k·h)²/3) for long waves over an even floor. Here h is the
//! still depth; they take the total one, which differs by the height of the wave
//! over the depth, where these terms are small anyway.
//!
//! The terms are implicit. With φ the divergence of what a step changes in the
//! fluxes, and M* the flux without these terms,
//!
//! ```text
//! φ − ∇·(h²/3·∇φ) = ∇·(M* − M_old)        M_new = M* + h²/3·∇φ
//! ```
//!
//! which is one symmetric positive system for φ whatever the floor looks like.
//! It is solved by Chebyshev iteration from the values of the two steps before.
//! Two things keep a solution that is not exact from feeding waves: the number of
//! rounds is fixed, and it is run twice, so that what is left of an error never
//! has the other sign.
//!
//! COMCOT can improve the dispersion of its linear grids. The leap-frog scheme
//! slows short waves down by itself, as a term of (Δx² − g·h·Δt²)/12 would, and
//! Imamura (1988), Cho (1995) and Yoon (2002) add what is missing to h²/3. They do
//! it explicitly, with a wider difference for the pressure. That holds only where
//! the water is less deep than about 0.8 cells, which is where nothing is missing
//! yet or little. So the missing part is solved for here like the whole term, which
//! holds over every floor; where the scheme alone slows waves too much nothing can
//! be added.
//!
//! Left out are faces where the terms do nothing the grid can show, water less
//! deep than 5 m, and the borders between grids with the coarse cells next to
//! them.

use rayon::prelude::*;

use super::layout::{Layout, Waves, Window, row};
use super::metric::Row;
use super::real::Real;
use super::sweep::join_seam;
use crate::grid::GRAVITY;

mod rounds;

use rounds::{Given, Scratch, System, Weights, chebyshev};

/// Least still depth, m. Nearer to the shore waves break, and the terms, which
/// know nothing of that, would sharpen them instead.
const LEAST_DEPTH_M: f64 = 5.0;
/// Least h²/3 over the square of the cell size. Below, a wave of 20 cells runs
/// less than 1/20000 slower.
const LEAST: f64 = 1e-3;
/// What two runs of the iteration leave of the error of the first guess. That
/// guess is good to (ω·Δt)².
const LEFT: f64 = 0.2;
/// Fewer cells than this are not worth a second thread.
const SERIAL_CELLS: usize = 16_384;

/// Which terms a grid gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terms {
    /// h²/3.
    Whole,
    /// h²/3 less what the scheme disperses by itself.
    Missing,
}

pub struct Dispersion<T> {
    /// With h²/3 or the missing part of it, 0 where left out.
    system: System<T>,
    /// The solution of the last step and of the one before.
    last: Vec<T>,
    before: Vec<T>,
    spare: Vec<T>,
    scratch: Vec<Scratch<T>>,
}

impl<T: Real> Dispersion<T> {
    /// `depth` has ghost cells. The cells in `apart`, which finer grids cover, and
    /// the ring around them take no part: the fluxes of the ring to the finer grid
    /// are not known when this grid is solved, and a guess would feed waves. `None`
    /// when no face is left.
    pub fn new(
        terms: Terms,
        layout: Layout,
        rows: &[Row<T>],
        depth: &[T],
        dt: f64,
        periodic: bool,
        apart: &[Window],
    ) -> Option<Self> {
        let all = layout.all();
        let apart: Vec<Window> = apart.iter().map(|w| w.grown(1, all)).collect();
        let mut free = vec![false; layout.len()];
        for j in all.j0..all.j1 {
            for i in all.i0..all.i1 {
                let hidden = |w: &Window| i >= w.i0 && i < w.i1 && j >= w.j0 && j < w.j1;
                let k = layout.at(i, j);
                free[k] = depth[k].f64() >= LEAST_DEPTH_M && !apart.iter().any(hidden);
            }
            if periodic {
                let row = &mut free[j * layout.stride..][..layout.stride];
                row[all.i1] = row[all.i0];
                row[all.i0 - 1] = row[all.i1 - 1];
            }
        }
        let faces = |step: usize, ratio: &dyn Fn(usize) -> f64| -> Vec<T> {
            (0..layout.len())
                .map(|k| {
                    if !free[k] || !free.get(k + step).is_some_and(|&f| f) {
                        return T::ZERO;
                    }
                    let h = 0.5 * (depth[k].f64() + depth[k + step].f64());
                    let ratio2 = ratio(k / layout.stride).powi(2);
                    let own = match terms {
                        Terms::Whole => 0.0,
                        Terms::Missing => (1.0 / ratio2 - GRAVITY * h) / 12.0,
                    };
                    let k2 = h * h / 3.0 / (dt * dt) - own;
                    if k2 * ratio2 < LEAST {
                        T::ZERO
                    } else {
                        T::of(k2)
                    }
                })
                .collect()
        };
        let kx = faces(1, &|j| rows[j].rx.f64());
        let ky = faces(layout.stride, &|j| rows[j].qy.f64());
        let s = layout.stride;
        let most = (all.j0..all.j1)
            .flat_map(|j| (all.i0..all.i1).map(move |i| (j, layout.at(i, j))))
            .map(|(j, k)| {
                let w = Weights::of(&rows[j]);
                (w.x * (kx[k] + kx[k - 1]) + (w.n * ky[k] + w.s * ky[k - s])).f64()
            })
            .fold(0.0, f64::max);
        if most == 0.0 {
            return None;
        }
        let zero = || vec![T::ZERO; layout.len()];
        Some(Self {
            system: System {
                layout,
                periodic,
                kx,
                ky,
                rounds: chebyshev(1.0 + 2.0 * most, LEFT.sqrt()),
            },
            last: zero(),
            before: zero(),
            spare: zero(),
            scratch: Vec::new(),
        })
    }

    /// Adds the terms to the fluxes of `new`, which start from those of `old`.
    pub fn apply(&mut self, rows: &[Row<T>], window: &Window, old: &Waves<T>, new: &mut Waves<T>) {
        if window.is_empty() {
            return;
        }
        self.join(window, &mut new.m);
        self.solve(rows, window, old, new);
        std::mem::swap(&mut self.before, &mut self.spare);
        self.push(rows, window, new);
    }

    /// As [`Self::apply`] for the first step, which has no steps before it.
    pub fn begin(&mut self, rows: &[Row<T>], window: &Window, old: &Waves<T>, new: &mut Waves<T>) {
        if window.is_empty() {
            return;
        }
        self.join(window, &mut new.m);
        for _ in 0..8 {
            self.solve(rows, window, old, new);
            self.before.copy_from_slice(&self.last);
        }
        self.push(rows, window, new);
    }

    /// Gives the western face of the first column the flux of the last column's
    /// eastern face, which is the same face on a grid round the Earth. The sweep
    /// leaves the one of an older step there.
    fn join(&self, window: &Window, m: &mut [T]) {
        if self.system.periodic {
            let s = self.system.layout.stride;
            let rows = m[window.j0 * s..window.j1 * s].chunks_exact_mut(s);
            rows.for_each(join_seam);
        }
    }

    /// Puts the solution into `last`, and the last one into `spare`.
    fn solve(&mut self, rows: &[Row<T>], window: &Window, old: &Waves<T>, new: &Waves<T>) {
        let given = Given {
            rows,
            window,
            old,
            new,
            last: &self.last,
            before: &self.before,
        };
        self.system
            .solve(&given, &mut self.spare, &mut self.scratch);
        std::mem::swap(&mut self.last, &mut self.spare);
    }

    fn push(&self, rows: &[Row<T>], window: &Window, new: &mut Waves<T>) {
        let (a, b) = (window.i0, window.i1);
        let s = self.system.layout.stride;
        let (x, kx, ky) = (&self.last, &self.system.kx, &self.system.ky);
        let inside = window.j0 * s..window.j1 * s;
        let one = |(k, (m, n)): (usize, (&mut [T], &mut [T]))| {
            let j = window.j0 + k;
            let (x, above) = (&row(x, s, j)[a..b + 1], &row(x, s, j + 1)[a..b]);
            slope(&mut m[a..b], &row(kx, s, j)[a..b], x, &x[1..], rows[j].rx);
            slope(&mut n[a..b], &row(ky, s, j)[a..b], x, above, rows[j].qy);
        };
        let m = new.m[inside.clone()].par_chunks_exact_mut(s);
        let n = new.n[inside].par_chunks_exact_mut(s);
        let least = if window.cells() < SERIAL_CELLS {
            window.j1 - window.j0
        } else {
            16
        };
        m.zip(n).enumerate().with_min_len(least).for_each(one);
    }
}

/// Adds what the slope between `behind` and `ahead` gives the fluxes.
#[inline(never)]
fn slope<T: Real>(flux: &mut [T], k: &[T], behind: &[T], ahead: &[T], ratio: T) {
    let len = flux.len();
    let (k, behind, ahead) = (&k[..len], &behind[..len], &ahead[..len]);
    for i in 0..len {
        flux[i] += ratio * k[i] * (ahead[i] - behind[i]);
    }
}

#[cfg(test)]
mod tests {
    use super::rounds::divergence;
    use super::*;
    use crate::grid::Grid;
    use crate::solver::leapfrog::metric;

    #[test]
    fn two_runs_leave_the_promised_share_of_an_error_and_never_turn_it() {
        for most in [1.05, 3.0, 17.0, 450.0] {
            let rounds = chebyshev::<f64>(most, LEFT.sqrt());
            println!("eigenvalues up to {most}: {} rounds", rounds.len());
            for k in 0..=200 {
                let eigen = 1.0 + (most - 1.0) * f64::from(k) / 200.0;
                let (mut x, mut older) = (1.0, 0.0);
                for [change, residual] in &rounds {
                    let new = x + change * (x - older) - residual * eigen * x;
                    (older, x) = (x, new);
                }
                assert!((-1e-12..=LEFT + 1e-12).contains(&x), "{most} {eigen}: {x}");
            }
        }
    }

    #[test]
    fn the_solution_satisfies_the_equation_over_a_rough_floor() {
        let grid = Grid::plane(0.0, 0.0, 2000.0, 40, 30);
        let layout = Layout::new(&grid);
        let dt = 5.0;
        let rows = metric::rows::<f64>(&grid, dt, false);
        let pseudo = |k: usize, a: usize| ((k * a) % 1009) as f64 / 1009.0;
        let mut depth = vec![-1.0; layout.len()];
        let all = layout.all();
        for j in all.j0..all.j1 {
            for i in all.i0..all.i1 {
                let k = layout.at(i, j);
                depth[k] = 9000.0 * pseudo(k, 7919).powi(2) - 200.0;
            }
        }
        let still = Waves::still(vec![0.0; layout.len()]);
        let mut new = still.clone();
        for j in all.j0..all.j1 - 1 {
            for i in all.i0..all.i1 - 1 {
                let k = layout.at(i, j);
                new.m[k] = pseudo(k, 104_729) - 0.5;
                new.n[k] = pseudo(k, 1_299_709) - 0.5;
            }
        }
        let before = new.clone();
        let mut terms =
            Dispersion::new(Terms::Whole, layout, &rows, &depth, dt, false, &[]).unwrap();
        terms.begin(&rows, &all, &still, &mut new);
        // φ is the divergence of the change in the fluxes, terms included.
        let given = Given {
            rows: &rows,
            window: &all,
            old: &still,
            new: &new,
            last: &[],
            before: &[],
        };
        let mut found = vec![0.0; all.i1 - all.i0];
        let mut worst = 0.0_f64;
        for j in all.j0..all.j1 {
            divergence(&mut found, &given, layout.stride, j);
            for (a, b) in found
                .iter()
                .zip(&row(&terms.last, layout.stride, j)[all.i0..])
            {
                worst = worst.max((a - b).abs());
            }
        }
        let size = terms.last.iter().fold(0.0_f64, |a, b| a.max(b.abs()));
        assert!(worst < 2e-5 * size, "{worst} of {size}");
        assert!(
            before
                .m
                .iter()
                .zip(&new.m)
                .any(|(a, b)| (a - b).abs() > 0.1)
        );
    }
}
