//! The state of one grid, with two rows of cells around it that hold what lies
//! beyond its edges.

use rayon::prelude::*;

use super::lanes::LANES;
use super::offset::Offset;
use super::scheme::{DRY, G};
use crate::grid::{EARTH_ROTATION, Field, Geometry, Grid};
use crate::solver::{Edge, Extremes, Level, Options};

/// Cells around a grid on every side.
pub const EDGE: usize = 2;
/// Smaller values than this at the rim of the moving water are taken as 0, m and
/// m²/s: below what 32 bits hold of a wave of a few centimetres.
const STILL: f32 = 1e-9;
/// Cells of the sponge at each edge, and how much a wave that passes it once at
/// the long-wave speed keeps.
pub const SPONGE_CELLS: usize = 30;
const SPONGE_KEEPS: f64 = 0.02;
/// Still water at least this deep needs no thought of a shore, m.
const DEEP: f32 = 100.0;
/// Columns a row can influence in one step: two in each sweep, and as many again
/// for what the second sweep reads.
pub const REACH: usize = 2 * EDGE;

/// What one row needs besides the state.
#[derive(Clone, Copy, Debug)]
pub struct RowMetric {
    /// 1/Δx, 1/m.
    pub per_dx: f64,
    /// Width of the southern and the northern side relative to the middle.
    pub south: f32,
    pub north: f32,
    /// 2Ω sin φ, 1/s.
    pub coriolis: f64,
    /// Rate at which the sponge damps, 1/s.
    pub sponge: f64,
}

/// What lies beyond an edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Beyond {
    /// The cell at the edge goes on, so that a wave leaves.
    Open,
    /// A mirror.
    Wall,
    /// The other end of the grid, which goes round the Earth.
    Joined,
}

pub struct Sheet {
    pub grid: Grid,
    pub parent: Option<usize>,
    /// What lies beyond the first and the last column, and row, of the outer grid.
    pub beyond: [Beyond; 2],
    /// Length of a row in memory.
    pub stride: usize,
    pub depth: Vec<f32>,
    /// (w, x, y) as in [`super::scheme::Cells`]; x and y point east and north.
    pub state: [Vec<f32>; 3],
    /// Columns of every row outside which the state is exactly 0.
    pub active: Vec<(usize, usize)>,
    /// Runs of columns of every row, as the end of each and whether the water is
    /// deep there and in the [`EDGE`] cells around, which is as far as a sweep looks.
    pub runs: Vec<Vec<(usize, bool)>>,
    pub rows: Vec<RowMetric>,
    /// Rate at which the sponge damps, by column; empty without one.
    pub sponge: Vec<f64>,
    pub per_dy: f64,
    pub extremes: Extremes,
    /// What the earthquake has done to the surface so far.
    pub offset: Offset,
    /// See [`Level::earliest_s`].
    pub earliest: Vec<f32>,
    /// Highest Courant number of a step of 1 s in still water and now.
    pub still_pace: f64,
    pub pace: f64,
}

impl Sheet {
    /// `uplifts` are the later motions of the sea floor on this grid, `cells` is that
    /// of the scheme.
    pub fn new<'a>(
        level: &'a Level,
        uplifts: impl Iterator<Item = &'a Field>,
        options: &Options,
        cells: fn(f64, f64) -> f64,
    ) -> Self {
        let grid = level.depth.grid.clone();
        let (nx, ny) = (grid.nx, grid.ny);
        let stride = (nx + 2 * EDGE).next_multiple_of(LANES) + LANES;
        let size = stride * (ny + 2 * EDGE);
        let outer = level.parent.is_none();
        let edge = if outer && options.edge == Edge::Wall {
            Beyond::Wall
        } else {
            Beyond::Open
        };
        let round = outer
            && grid.geometry == Geometry::Spherical
            && (nx as f64 * grid.step - 360.0).abs() < 1e-6;
        let beyond = [if round { Beyond::Joined } else { edge }, edge];
        let mut sheet = Self {
            parent: level.parent,
            beyond,
            stride,
            depth: vec![0.0; size],
            state: std::array::from_fn(|_| vec![0.0; size]),
            active: vec![(0, 0); ny + 2 * EDGE],
            runs: Vec::new(),
            rows: Vec::new(),
            sponge: Vec::new(),
            per_dy: 1.0 / grid.dy_m(),
            extremes: Extremes {
                max_eta: vec![f32::NEG_INFINITY; nx * ny],
                min_eta: vec![f32::INFINITY; nx * ny],
                arrival_s: vec![f32::NAN; nx * ny],
                max_speed: vec![0.0; nx * ny],
            },
            offset: Offset::around(uplifts.chain([&level.initial])),
            earliest: vec![0.0; size],
            still_pace: 0.0,
            pace: 0.0,
            grid,
        };
        sheet.fill(level);
        for r in 0..ny + 2 * EDGE {
            let start = inside(r, ny, beyond[1]) * stride;
            sheet.depth.copy_within(start..start + stride, r * stride);
            let row = &mut sheet.depth[r * stride..(r + 1) * stride];
            for c in outside(nx) {
                row[c] = row[inside(c, nx, beyond[0])];
            }
        }
        sheet.runs = runs(&sheet.depth, stride);
        sheet.measure(options, outer, cells);
        sheet
    }

    /// Takes over the depth and the surface at the start.
    fn fill(&mut self, level: &Level) {
        let nx = self.grid.nx;
        let earliest = level.earliest();
        for j in 0..self.grid.ny {
            let at = (j + EDGE) * self.stride + EDGE;
            self.earliest[at..at + nx].copy_from_slice(&earliest[j * nx..(j + 1) * nx]);
            self.depth[at..at + nx].copy_from_slice(level.depth.row(j));
            let mut moving = (usize::MAX, 0);
            for (i, (&z, &eta)) in level
                .depth
                .row(j)
                .iter()
                .zip(level.initial.row(j))
                .enumerate()
            {
                if z <= 0.0 {
                    continue;
                }
                let w = eta.max(-z);
                self.state[0][at + i] = w;
                if eta != 0.0 {
                    self.offset.add(i, j, w);
                }
                if w != 0.0 {
                    moving = (moving.0.min(i + EDGE), i + EDGE + 1);
                }
                let k = j * nx + i;
                if z + w > DRY {
                    self.extremes.max_eta[k] = w;
                }
                self.extremes.min_eta[k] = w;
            }
            if moving.1 > 0 {
                self.active[j + EDGE] = moving;
            }
        }
    }

    fn measure(&mut self, options: &Options, outer: bool, cells: fn(f64, f64) -> f64) {
        let (nx, ny) = (self.grid.nx, self.grid.ny);
        let spherical = self.grid.geometry == Geometry::Spherical;
        // Speed of a long wave in the deepest water, for the strength of the sponge.
        let deepest = self.depth.iter().fold(0.0f32, |a, &z| a.max(z));
        let fastest = f64::from((G * deepest).sqrt());
        let sponge = |k: usize, n: usize, cell_m: f64| {
            if !outer || options.edge != Edge::Sponge {
                return 0.0;
            }
            // The rate grows with the square of the way into the sponge.
            let width = SPONGE_CELLS.min(n / 4).max(1);
            let inside = k.min(n - 1 - k);
            let way = (1.0 - (inside as f64 + 0.5) / width as f64).max(0.0);
            let whole = 3.0 * (1.0 / SPONGE_KEEPS).ln() * fastest / (width as f64 * cell_m);
            whole * way * way
        };
        let row = |r: usize| {
            let j = r.clamp(EDGE, ny + EDGE - 1) - EDGE;
            let y = self.grid.y(j).to_radians();
            let half = self.grid.step.to_radians() / 2.0;
            let relative = |edge: f64| {
                if spherical {
                    (edge.cos() / y.cos()) as f32
                } else {
                    1.0
                }
            };
            RowMetric {
                per_dx: 1.0 / self.grid.dx_m(j),
                south: relative(y - half),
                north: relative(y + half),
                coriolis: if options.coriolis && spherical {
                    2.0 * EARTH_ROTATION * y.sin()
                } else {
                    0.0
                },
                sponge: sponge(j, ny, self.grid.dy_m()),
            }
        };
        self.rows = (0..ny + 2 * EDGE).map(row).collect();
        if outer && options.edge == Edge::Sponge {
            let middle = self.grid.dx_m(ny / 2);
            let joined = self.beyond[0] == Beyond::Joined;
            let column = |i| if joined { 0.0 } else { sponge(i, nx, middle) };
            self.sponge = (0..nx).map(column).collect();
        }
        let mut pace = 0.0f64;
        for j in 0..ny {
            let deepest = (0..nx).fold(0.0f32, |a, i| {
                let at = (j + EDGE) * self.stride + EDGE + i;
                a.max(self.depth[at].max(0.0) + self.state[0][at])
            });
            let c = f64::from((G * deepest).sqrt());
            pace = pace.max(c * cells(self.rows[j + EDGE].per_dx, self.per_dy));
        }
        (self.still_pace, self.pace) = (pace, pace);
    }

    /// Fills the cells beyond the edges of the outer grid from those inside.
    pub fn close(&mut self) {
        let (nx, ny, stride) = (self.grid.nx, self.grid.ny, self.stride);
        let [columns, rows] = self.beyond;
        for r in EDGE..EDGE + ny {
            for (k, values) in self.state.iter_mut().enumerate() {
                let row = &mut values[r * stride..(r + 1) * stride];
                for c in outside(nx) {
                    let v = row[inside(c, nx, columns)];
                    row[c] = if columns == Beyond::Wall && k == 1 {
                        -v
                    } else {
                        v
                    };
                }
            }
            let (start, end) = self.active[r];
            if start < end {
                let (first, last) = (start < 2 * EDGE, end > nx);
                // What comes near the seam can be on both sides after the step.
                let both =
                    columns == Beyond::Joined && (start < EDGE + REACH || end + REACH > EDGE + nx);
                self.active[r] = (
                    if first || both { 0 } else { start },
                    if last || both { nx + 2 * EDGE } else { end },
                );
            }
        }
        for r in outside(ny) {
            let source = inside(r, ny, rows);
            self.active[r] = self.active[source];
            for (k, values) in self.state.iter_mut().enumerate() {
                values.copy_within(source * stride..(source + 1) * stride, r * stride);
                if rows == Beyond::Wall && k == 2 {
                    for v in &mut values[r * stride..(r + 1) * stride] {
                        *v = -*v;
                    }
                }
            }
        }
    }

    /// Elevation of the surface in a cell of the memory; `NAN` when it is dry.
    #[inline]
    pub fn level_at(&self, at: usize) -> f32 {
        let (z, w) = (self.depth[at], self.state[0][at]);
        if z.max(0.0) + w > DRY {
            w + (-z).max(0.0)
        } else {
            f32::NAN
        }
    }

    pub fn surface(&self) -> Field {
        let mut field = Field::new(self.grid.clone(), 0.0);
        let rows = field.data.par_chunks_exact_mut(self.grid.nx).enumerate();
        rows.for_each(|(j, row)| {
            let at = (j + EDGE) * self.stride + EDGE;
            for (i, v) in row.iter_mut().enumerate() {
                *v = self.level_at(at + i);
            }
        });
        field
    }

    /// Volume of water above the still water level, m³, but for the cells that `skip`
    /// names by column and row.
    pub fn volume_m3(&self, skip: impl Fn(usize, usize) -> bool) -> f64 {
        (0..self.grid.ny)
            .map(|j| {
                let at = (j + EDGE) * self.stride + EDGE;
                let row = self.state[0][at..at + self.grid.nx].iter().enumerate();
                let sum: f64 = row
                    .filter(|&(i, _)| !skip(i, j))
                    .map(|(_, &w)| f64::from(w))
                    .sum();
                sum * self.grid.cell_area_m2(j)
            })
            .sum()
    }

    /// Adds `share` of `uplift` to the surface of the sea.
    pub fn lift(&mut self, uplift: &Field, share: f32) {
        for j in 0..self.grid.ny {
            let r = j + EDGE;
            let at = r * self.stride + EDGE;
            for (i, &up) in uplift.row(j).iter().enumerate() {
                let z = self.depth[at + i];
                if up == 0.0 || z <= 0.0 || z + self.state[0][at + i] <= DRY {
                    continue;
                }
                let w = &mut self.state[0][at + i];
                let new = (*w + up * share).max(-z);
                self.offset.add(i, j, new - *w);
                *w = new;
                include(&mut self.active[r], i + EDGE);
            }
        }
    }
}

/// The rows or columns of the memory beyond the edges of `n` cells.
fn outside(n: usize) -> [usize; 4] {
    [0, 1, EDGE + n, EDGE + n + 1]
}

/// The cell whose state and depth the cell `k` of the memory has when it lies
/// beyond the edges of `n` cells.
fn inside(k: usize, n: usize, beyond: Beyond) -> usize {
    let (first, last) = (EDGE, EDGE + n - 1);
    match beyond {
        Beyond::Joined if k < first => k + n,
        Beyond::Joined if k > last => k - n,
        Beyond::Wall if k < first => (2 * first - 1 - k).min(last),
        Beyond::Wall if k > last => (2 * last + 1 - k).max(first),
        _ => k.clamp(first, last),
    }
}

/// Where deep and other water lies in every row, in groups of [`LANES`] columns.
fn runs(depth: &[f32], stride: usize) -> Vec<Vec<(usize, bool)>> {
    let rows = depth.len() / stride;
    let deep = |r: usize, start: usize| {
        let near = start.saturating_sub(EDGE)..(start + LANES + EDGE).min(stride);
        (r.saturating_sub(EDGE)..=(r + EDGE).min(rows - 1))
            .all(|r| depth[r * stride..][near.clone()].iter().all(|&z| z >= DEEP))
    };
    let row = |r: usize| {
        let mut runs: Vec<(usize, bool)> = Vec::new();
        for start in (0..stride).step_by(LANES) {
            let (end, here) = (start + LANES, deep(r, start));
            match runs.last_mut() {
                Some(last) if last.1 == here => last.0 = end,
                _ => runs.push((end, here)),
            }
        }
        runs
    };
    (0..rows).into_par_iter().map(row).collect()
}

/// Makes a range of columns hold `c`.
pub fn include(range: &mut (usize, usize), c: usize) {
    *range = if range.0 == range.1 {
        (c, c + 1)
    } else {
        (range.0.min(c), range.1.max(c + 1))
    };
}

/// The part of `from..to` where a row moves. The rim, where it moves less than
/// can be held, is set to 0.
pub fn settle(state: &mut [&mut [f32]; 3], from: usize, to: usize) -> (usize, usize) {
    let moves = |state: &[&mut [f32]; 3], c: usize| state.iter().any(|v| v[c].abs() > STILL);
    let Some(first) = (from..to).find(|&c| moves(state, c)) else {
        for values in state {
            values[from..to].fill(0.0);
        }
        return (0, 0);
    };
    let last = (first..to)
        .rev()
        .find(|&c| moves(state, c))
        .unwrap_or(first);
    for values in state {
        values[from..first].fill(0.0);
        values[last + 1..to].fill(0.0);
    }
    (first, last + 1)
}
