//! The outer edge of the outer grid.
//!
//! Between the last cell centre and the edge lies half a cell of water. Its
//! momentum equation, with an outgoing wave η = M/(c·cos θ) at the edge itself,
//!
//! ```text
//! Δx/2·dM/dt = −c²·(M/(c·cos θ) − η₁)
//! ```
//!
//! gives the flux through the edge. It is second order, stable for every step,
//! and only ever takes energy out. Section 5.3 of the TUNAMI manual takes θ from
//! the flux of the moment. That says nothing where a wave passes through zero, so
//! here the squares of both fluxes are summed up, with a slow decay.
//!
//! The sponge damps surface and fluxes alike over its cells, which is what keeps
//! it from reflecting, and ends in the same radiating edge.

use rayon::prelude::*;

use super::layout::{GHOST, Layout, Waves, Window};
use super::metric::Row;
use super::real::Real;
use crate::grid::GRAVITY;
use crate::solver::Edge;

/// Width of the sponge, cells.
pub const SPONGE_CELLS: usize = 20;
/// A wave that crosses the sponge once keeps e^−this of its height.
const SPONGE_DECAY: f64 = 3.0;
/// The flattest angle the radiating edge believes in, as its cosine: below, a
/// wave along the edge would close it.
const LEAST_COSINE: f64 = 0.1;
/// What a step leaves of the sums that tell the direction.
const MEMORY: f64 = 0.998;

pub struct OuterEdge<T> {
    kind: Edge,
    layout: Layout,
    /// Whether the western and eastern edge are one place.
    periodic: bool,
    /// Share of the waves that a cell of the sponge keeps in a step; empty
    /// without a sponge.
    keep: Vec<T>,
    /// Sums of the squared fluxes across and along the western, eastern, southern
    /// and northern edge.
    squares: [Vec<[T; 2]>; 4],
}

/// One face of the edge.
struct Face {
    /// Index of the flux, and of the flux on the other side of the cell.
    flux: usize,
    inner: usize,
    /// The two fluxes along the edge through the sides of the cell.
    along: [usize; 2],
    cell: usize,
    /// +1 where the flux counts outwards, −1 where inwards.
    out: f64,
}

impl<T: Real> OuterEdge<T> {
    /// `depth` is what the waves of the grid feel, 0 or less on land.
    pub fn new(kind: Edge, layout: Layout, rows: &[Row<T>], depth: &[T], periodic: bool) -> Self {
        let mut keep = Vec::new();
        if kind == Edge::Sponge {
            keep = vec![T::ONE; layout.len()];
            let all = layout.all();
            for (j, w) in rows.iter().enumerate().take(all.j1).skip(all.j0) {
                for i in all.i0..all.i1 {
                    let near = (i - all.i0)
                        .min(all.i1 - 1 - i)
                        .min(j - all.j0)
                        .min(all.j1 - 1 - j);
                    let k = layout.at(i, j);
                    // Shallow cells may fall dry, and a dry cell is not to fill.
                    if near >= SPONGE_CELLS || depth[k].f64() < 10.0 {
                        continue;
                    }
                    let x = 1.0 - (near as f64 + 0.5) / SPONGE_CELLS as f64;
                    let step = (GRAVITY * depth[k].f64()).sqrt() * w.rx.at_least(w.qy).f64();
                    let rate = 3.0 * SPONGE_DECAY / SPONGE_CELLS as f64 * x * x * step;
                    keep[k] = T::of((-rate).exp());
                }
            }
        }
        let sums = |n: usize| vec![[T::ZERO; 2]; n];
        let (columns, rows) = (layout.stride, layout.ny + 2 * GHOST);
        Self {
            kind,
            layout,
            periodic,
            keep,
            squares: [sums(rows), sums(rows), sums(columns), sums(columns)],
        }
    }

    /// Sets the fluxes through the edge that `new` starts its next step with, and
    /// damps the sponge.
    pub fn close(
        &mut self,
        rows: &[Row<T>],
        depth: &[T],
        window: &Window,
        old: &Waves<T>,
        new: &mut Waves<T>,
    ) {
        if window.is_empty() {
            return;
        }
        if !self.keep.is_empty() {
            self.damp(window, new);
        }
        let layout = self.layout;
        let all = layout.all();
        let s = layout.stride;
        let kind = self.kind;
        let [west, east, south, north] = &mut self.squares;
        if !self.periodic {
            for j in window.j0..window.j1 {
                let side = |i: usize, out: f64| {
                    let cell = layout.at(i, j);
                    let (flux, inner) = if out > 0.0 {
                        (cell, cell - 1)
                    } else {
                        (cell - 1, cell)
                    };
                    Face {
                        flux,
                        inner,
                        along: [cell, cell - s],
                        cell,
                        out,
                    }
                };
                if window.i0 == all.i0 {
                    let f = side(all.i0, -1.0);
                    new.m[f.flux] = flux(
                        kind,
                        &f,
                        &mut west[j],
                        rows[j].rx,
                        depth,
                        [&old.m, &old.n],
                        &new.eta,
                    );
                }
                if window.i1 == all.i1 {
                    let f = side(all.i1 - 1, 1.0);
                    new.m[f.flux] = flux(
                        kind,
                        &f,
                        &mut east[j],
                        rows[j].rx,
                        depth,
                        [&old.m, &old.n],
                        &new.eta,
                    );
                }
            }
        }
        for i in window.i0..window.i1 {
            let side = |j: usize, out: f64| {
                let cell = layout.at(i, j);
                let (flux, inner) = if out > 0.0 {
                    (cell, cell - s)
                } else {
                    (cell - s, cell)
                };
                Face {
                    flux,
                    inner,
                    along: [cell, cell - 1],
                    cell,
                    out,
                }
            };
            if window.j0 == all.j0 {
                let f = side(all.j0, -1.0);
                new.n[f.flux] = flux(
                    kind,
                    &f,
                    &mut south[i],
                    rows[all.j0].qy,
                    depth,
                    [&old.n, &old.m],
                    &new.eta,
                );
            }
            if window.j1 == all.j1 {
                let f = side(all.j1 - 1, 1.0);
                new.n[f.flux] = flux(
                    kind,
                    &f,
                    &mut north[i],
                    rows[all.j1 - 1].qy,
                    depth,
                    [&old.n, &old.m],
                    &new.eta,
                );
            }
        }
    }

    fn damp(&self, window: &Window, new: &mut Waves<T>) {
        let layout = &self.layout;
        let all = layout.all();
        let s = layout.stride;
        let left = window.i0..window.i1.min(all.i0 + SPONGE_CELLS);
        let right = window
            .i0
            .max((all.i1 - SPONGE_CELLS.min(layout.nx)).max(left.end))
            ..window.i1;
        let rows = window.j0 * s..window.j1 * s;
        (
            new.eta[rows.clone()].par_chunks_mut(s),
            new.m[rows.clone()].par_chunks_mut(s),
            new.n[rows.clone()].par_chunks_mut(s),
            self.keep[rows].par_chunks(s),
        )
            .into_par_iter()
            .with_min_len(32)
            .enumerate()
            .for_each(|(k, (eta, m, n, keep))| {
                let j = window.j0 + k;
                let whole = j < all.j0 + SPONGE_CELLS || j + SPONGE_CELLS >= all.j1;
                let parts = if whole {
                    [window.i0..window.i1, 0..0]
                } else {
                    [left.clone(), right.clone()]
                };
                for part in parts {
                    for i in part {
                        eta[i] = eta[i] * keep[i];
                        m[i] = m[i] * keep[i];
                        n[i] = n[i] * keep[i];
                    }
                }
            });
        debug_assert!(all.i0 == GHOST);
    }
}

/// The new flux through a face. `fluxes` are the old ones in its direction and
/// along the edge, `squares` their sums, `ratio` is Δt/Δx.
fn flux<T: Real>(
    kind: Edge,
    f: &Face,
    squares: &mut [T; 2],
    ratio: T,
    depth: &[T],
    fluxes: [&[T]; 2],
    eta: &[T],
) -> T {
    let h = depth[f.cell];
    if kind == Edge::Wall || h <= T::ZERO || eta[f.cell] + h <= T::ZERO {
        return T::ZERO;
    }
    let [across, beside] = fluxes;
    let half = T::of(0.5);
    let old = across[f.flux];
    let m = half * (old + across[f.inner]);
    let n = half * (beside[f.along[0]] + beside[f.along[1]]);
    let memory = T::of(MEMORY);
    let [m2, n2] = [memory * squares[0] + m * m, memory * squares[1] + n * n];
    *squares = [m2, n2];
    let all = m2 + n2;
    let cosine = if all > T::ZERO {
        (m2 / all).sqrt()
    } else {
        T::ONE
    };
    let slowness = T::ONE / cosine.at_least(T::of(LEAST_COSINE));
    let speed = (T::of(GRAVITY) * h).sqrt();
    let a = T::ONE / (ratio * speed);
    let push = T::of(2.0 * f.out) * speed * eta[f.cell];
    ((a - slowness) * old + push) / (a + slowness)
}
