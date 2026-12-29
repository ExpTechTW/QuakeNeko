//! A finer grid inside a coarser one.
//!
//! The cells beyond the edges of the inner grid get the surface and the flow of
//! the outer grid, linear in space between the centres of its cells and in time
//! over its step. The surface is taken over and not the depth of the water, so
//! that still water stays still over any bed. After the step the outer cells
//! under the inner grid get the mean of what lies in them.
//!
//! The farthest cell beyond the edge is one and a half inner cells away. Between
//! centres of outer cells that takes the second outer cell beyond the edge at
//! most, so a grid needs [`MARGIN`] outer cells to every other edge.

use rayon::prelude::*;

use super::hysea::OPEN;
use super::scheme::{DRY, Scheme};
use super::sheet::{EDGE, Sheet, include};
use crate::Error;
use crate::grid::Grid;
use crate::solver::Level;

/// Outer cells between an inner grid and the edge of the outer one or another
/// inner grid, at least.
const MARGIN: usize = 2;

/// A cell beyond the edge of the inner grid.
struct Ghost {
    /// Row and column in the memory of the inner grid.
    row: usize,
    column: usize,
    /// The four cells of the outer grid around it and their weights, for the surface
    /// and for the flow to the east and to the north.
    from: [[(usize, f32); 4]; 3],
}

/// Shares of the step of the outer grid that are over, for the surface and for the
/// flow beyond the edges of the inner one.
#[derive(Clone, Copy, Debug)]
pub struct Moment {
    pub surface: f32,
    pub flow: f32,
}

impl Moment {
    /// `part` of `parts` steps of the inner grid are over, and in a staggered scheme the
    /// flow of both grids is half a step ahead.
    pub fn new<S: Scheme>(part: usize, parts: usize) -> Self {
        let share = |ahead: f32| (part as f32 + ahead) / parts as f32 - ahead;
        Self {
            surface: share(0.0),
            flow: share(if S::STAGGERED { 0.5 } else { 0.0 }),
        }
    }
}

pub struct Nest {
    pub place: Place,
    ghosts: Vec<Ghost>,
    /// Surface and flow of the outer grid at the ghosts before and after its step.
    seen: [Vec<[f32; 3]>; 2],
}

/// Where an inner grid lies in the outer one.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    /// Inner cells along one side of an outer cell.
    ratio: usize,
    /// The outer cells under the inner grid: first column and row, number of
    /// columns and rows.
    first: (usize, usize),
    size: (usize, usize),
}

impl Place {
    pub fn new(o: &Grid, i: &Grid) -> Result<Self, Error> {
        let bad = |why: &str| Error::Input("grids", why.into());
        let ratio = (o.step / i.step).round();
        if ratio < 1.0 || (o.step / i.step - ratio).abs() > 1e-6 * ratio {
            return Err(bad(
                "the outer cell is not a whole number of inner cells wide",
            ));
        }
        let ratio = ratio as usize;
        // Outer cells from the edge of the outer grid to the first inner cell.
        let (west, _, south, _) = o.edges();
        let shift = o.wrap(i.x0) - i.x0;
        let place = |at: f64, edge: f64| {
            let cells = (at - i.step / 2.0 - edge) / o.step;
            let whole = (cells - cells.round()).abs() < 1e-3 / ratio as f64;
            whole.then_some(cells.round())
        };
        let (Some(x), Some(y)) = (place(i.x0 + shift, west), place(i.y0, south)) else {
            return Err(bad(
                "an inner grid does not start at an edge of an outer cell",
            ));
        };
        if !i.nx.is_multiple_of(ratio) || !i.ny.is_multiple_of(ratio) {
            return Err(bad(
                "an inner grid does not end at an edge of an outer cell",
            ));
        }
        let size = (i.nx / ratio, i.ny / ratio);
        let inside = |first: f64, count: usize, all: usize| {
            first >= MARGIN as f64 && first as usize + count + MARGIN <= all
        };
        if !inside(x, size.0, o.nx) || !inside(y, size.1, o.ny) {
            return Err(bad(
                "an inner grid is too close to the edge of the one around it",
            ));
        }
        Ok(Self {
            ratio,
            first: (x as usize, y as usize),
            size,
        })
    }

    /// Whether two inner grids of one outer grid have enough of it between them.
    pub fn apart(&self, other: &Self) -> bool {
        let clear = |a: usize, n: usize, b: usize| a + n + MARGIN <= b;
        clear(self.first.0, self.size.0, other.first.0)
            || clear(other.first.0, other.size.0, self.first.0)
            || clear(self.first.1, self.size.1, other.first.1)
            || clear(other.first.1, other.size.1, self.first.1)
    }

    /// Whether the inner grid lies over the outer cell.
    pub fn covers(&self, column: usize, row: usize) -> bool {
        let within = |at: usize, first: usize, n: usize| (first..first + n).contains(&at);
        within(column, self.first.0, self.size.0) && within(row, self.first.1, self.size.1)
    }

    /// Gives the outer cells under the inner grid the bed and the surface of the cells
    /// in them: the means of those with water at rest, or the mean height of the
    /// ground where there are none. The depths of two grids often come from different
    /// data. A deep outer cell with nothing but land in it would be a pit that the sea
    /// around it falls into for the whole run.
    pub fn agree(&self, outer: &mut Level, inner: &Level) {
        let (ratio, (columns, rows)) = (self.ratio, self.size);
        for r in 0..rows {
            for c in 0..columns {
                let (mut sea, mut land, mut level, mut wet) = (0.0f64, 0.0f64, 0.0f64, 0.0);
                for j in r * ratio..(r + 1) * ratio {
                    let cells = c * ratio..(c + 1) * ratio;
                    let depths = &inner.depth.row(j)[cells.clone()];
                    for (&z, &eta) in depths.iter().zip(&inner.initial.row(j)[cells]) {
                        if z > 0.0 {
                            sea += f64::from(z);
                            level += f64::from(eta.max(-z));
                            wet += 1.0;
                        } else {
                            land += f64::from(z);
                        }
                    }
                }
                let (z, eta) = if wet > 0.0 {
                    (sea / wet, level / wet)
                } else {
                    (land / (ratio * ratio) as f64, 0.0)
                };
                let (i, j) = (self.first.0 + c, self.first.1 + r);
                *outer.depth.at_mut(i, j) = z as f32;
                *outer.initial.at_mut(i, j) = eta as f32;
            }
        }
    }
}

impl Nest {
    pub fn new<S: Scheme>(place: Place, outer: &Sheet, inner: &Sheet) -> Self {
        let Place { ratio, first, .. } = place;
        let i = &inner.grid;
        let along = |first: usize, k: usize, side: bool| {
            // Place of the centre of inner cell `k` in outer cells, or that of its far side
            // among the far sides of those.
            let part = if side { 1.0 } else { 0.5 };
            let at = first as f64 + (k as f64 - EDGE as f64 + part) / ratio as f64 - part;
            let low = at.floor();
            (low as usize, (at - low) as f32)
        };
        let (rows, columns) = (i.ny + 2 * EDGE, i.nx + 2 * EDGE);
        let edge = |k: usize, n: usize| k < EDGE || k >= n - EDGE;
        let mut ghosts = Vec::new();
        for row in 0..rows {
            for column in 0..columns {
                if !edge(row, rows) && !edge(column, columns) {
                    continue;
                }
                let at = |c: usize, r: usize| (r + EDGE) * outer.stride + c + EDGE;
                let around = |east: bool, north: bool| {
                    let (c0, fx) = along(first.0, column, east);
                    let (r0, fy) = along(first.1, row, north);
                    [
                        (at(c0, r0), (1.0 - fx) * (1.0 - fy)),
                        (at(c0 + 1, r0), fx * (1.0 - fy)),
                        (at(c0, r0 + 1), (1.0 - fx) * fy),
                        (at(c0 + 1, r0 + 1), fx * fy),
                    ]
                };
                let side = S::STAGGERED && inner.depth[row * inner.stride + column] > OPEN;
                ghosts.push(Ghost {
                    row,
                    column,
                    from: [
                        around(false, false),
                        around(side, false),
                        around(false, side),
                    ],
                });
            }
        }
        Self {
            place,
            seen: std::array::from_fn(|_| vec![[0.0; 3]; ghosts.len()]),
            ghosts,
        }
    }

    /// Reads the outer grid before (0) or after (1) its step.
    pub fn look(&mut self, outer: &Sheet, when: usize) {
        for (ghost, seen) in self.ghosts.iter().zip(&mut self.seen[when]) {
            // Dry cells have no surface to go on from; the others stand in.
            *seen = std::array::from_fn(|v| {
                let (mut sum, mut weight) = (0.0f32, 0.0);
                for (at, share) in ghost.from[v] {
                    let level = outer.level_at(at);
                    if level.is_nan() {
                        continue;
                    }
                    weight += share;
                    sum += share * if v == 0 { level } else { outer.state[v][at] };
                }
                if weight > 0.0 { sum / weight } else { 0.0 }
            });
        }
    }

    /// Fills the cells beyond the edges of the inner grid with the outer grid at `now`.
    pub fn close(&self, inner: &mut Sheet, now: Moment) {
        for (k, ghost) in self.ghosts.iter().enumerate() {
            let [level, x, y] = std::array::from_fn(|v| {
                let (a, b) = (self.seen[0][k][v], self.seen[1][k][v]);
                a + (b - a) * if v == 0 { now.surface } else { now.flow }
            });
            let at = ghost.row * inner.stride + ghost.column;
            let z = inner.depth[at];
            let h = (z + level).max(0.0);
            let wet = h > DRY;
            let w = if z > 0.0 { level.max(-z) } else { h };
            let new = [w, if wet { x } else { 0.0 }, if wet { y } else { 0.0 }];
            for (values, v) in inner.state.iter_mut().zip(new) {
                values[at] = v;
            }
            if new != [0.0; 3] {
                include(&mut inner.active[ghost.row], ghost.column);
            }
        }
    }

    /// Gives the outer cells under the inner grid the mean of the inner cells.
    pub fn give_back<S: Scheme>(&self, outer: &mut Sheet, inner: &Sheet) {
        let Place { ratio, first, size } = self.place;
        let ((c0, r0), (columns, rows), stride) = (first, size, outer.stride);
        let from = (r0 + EDGE) * stride;
        let part = from..from + rows * stride;
        let depth = &outer.depth;
        let [w, x, y] = &mut outer.state;
        w[part.clone()]
            .par_chunks_mut(stride)
            .zip(x[part.clone()].par_chunks_mut(stride))
            .zip(y[part].par_chunks_mut(stride))
            .zip(outer.active[r0 + EDGE..].par_iter_mut())
            .enumerate()
            .for_each(|(k, (((w, x), y), active))| {
                let first = k * ratio + EDGE;
                let moving = |a: &(usize, usize)| a.0 < a.1;
                if !moving(active) && !inner.active[first..first + ratio].iter().any(moving) {
                    return;
                }
                for c in 0..columns {
                    let column = c0 + c + EDGE;
                    let z = depth[(r0 + k + EDGE) * stride + column];
                    let corner = first * inner.stride + c * ratio + EDGE;
                    let new = mean::<S>(inner, corner, ratio, z);
                    (w[column], x[column], y[column]) = (new[0], new[1], new[2]);
                    if new != [0.0; 3] {
                        include(active, column);
                    }
                }
            });
    }
}

/// State of an outer cell of depth `z` from the inner cells in it.
fn mean<S: Scheme>(inner: &Sheet, corner: usize, ratio: usize, z: f32) -> [f32; 3] {
    let (mut level, mut wet, mut flow) = (0.0f32, 0.0f32, [0.0f32; 2]);
    for r in 0..ratio {
        for at in corner + r * inner.stride..corner + r * inner.stride + ratio {
            let eta = inner.level_at(at);
            if eta.is_nan() {
                continue;
            }
            level += eta;
            wet += 1.0;
            flow[0] += inner.state[1][at];
            flow[1] += inner.state[2][at];
        }
    }
    if wet == 0.0 {
        return [if z > 0.0 { -z } else { 0.0 }, 0.0, 0.0];
    }
    let h = z + level / wet;
    if h <= DRY {
        return [if z > 0.0 { -z } else { 0.0 }, 0.0, 0.0];
    }
    let w = if z > 0.0 { level / wet } else { h };
    if S::STAGGERED && z > OPEN {
        // What passes the far sides of the outer cell passes those of the last inner ones.
        let last = ratio - 1;
        let sum = |v: usize, first: usize, by: usize| -> f32 {
            (0..ratio).map(|k| inner.state[v][first + k * by]).sum()
        };
        let east = sum(1, corner + last, inner.stride);
        let north = sum(2, corner + last * inner.stride, 1);
        return [w, east / ratio as f32, north / ratio as f32];
    }
    let cells = (ratio * ratio) as f32;
    [w, flow[0] / cells, flow[1] / cells]
}
