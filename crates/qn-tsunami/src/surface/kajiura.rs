//! The water column as a low-pass filter (Kajiura, 1963).
//!
//! A sudden uplift of the floor below water of depth h reaches the surface with
//! each wave number k weakened by 1/cosh(kh). The product form
//!
//! cosh(x) = Π (1 + aₙ x²),  aₙ = (2 / ((2n−1) π))²
//!
//! makes the filter a chain of screened Poisson equations η − ∇·(aₙ h² ∇η) = ζ.
//! For constant depth that is Kajiura's filter; for varying depth each equation
//! moves water between neighbouring cells only, so the volume stays, nothing
//! crosses the coast, and cells much wider than the depth keep their values.

use rayon::prelude::*;

use crate::grid::{Field, Grid};

/// Equations in the chain. The last one takes the rest of Σ aₙ = ½, which leaves
/// less than 0.5 % of error at any wave number.
const STAGES: usize = 4;
/// Largest error of a stage as a part of the highest surface.
const TOLERANCE: f32 = 1e-5;
/// Where the filter changes the surface by less than this part of its highest
/// value, it is left out.
const NEGLIGIBLE: f32 = 1e-4;
/// Width of the margin around the rest, in depths.
const MARGIN: f32 = 6.0;

fn coefficients() -> [f32; STAGES] {
    let mut a: [f64; STAGES] =
        std::array::from_fn(|n| (2.0 / ((2 * n + 1) as f64 * std::f64::consts::PI)).powi(2));
    a[STAGES - 1] = 0.5 - a[..STAGES - 1].iter().sum::<f64>();
    a.map(|v| v as f32)
}

/// Filters the surface of every grid. A grid is given as its depth and the index
/// of the grid around it; at its edge it follows that one, so that waves do not
/// see the border.
pub fn filter(grids: &[(&Field, Option<usize>)], surfaces: &mut [&mut Field]) {
    let mut edges: Vec<Option<Vec<Vec<f32>>>> = vec![None; grids.len()];
    for k in 0..grids.len() {
        let children: Vec<usize> = (0..grids.len())
            .filter(|&c| grids[c].1 == Some(k))
            .collect();
        let places: Vec<Vec<(f64, f64)>> =
            children.iter().map(|&c| ring(&grids[c].0.grid)).collect();
        let values = filter_one(grids[k].0, surfaces[k], edges[k].as_deref(), &places);
        for (c, v) in children.into_iter().zip(values) {
            edges[c] = Some(v);
        }
    }
}

/// Centres of the cells that would surround `grid`: the row south of it with both
/// corners, the row north of it, the column west and the column east.
fn ring(grid: &Grid) -> Vec<(f64, f64)> {
    let x = |i: usize| grid.x0 + (i as f64 - 1.0) * grid.step;
    let y = |j: usize| grid.y0 + (j as f64 - 1.0) * grid.step;
    let (nx, ny) = (grid.nx, grid.ny);
    let row = |j: usize| (0..nx + 2).map(move |i| (x(i), y(j)));
    let column = |i: usize| (1..=ny).map(move |j| (x(i), y(j)));
    row(0)
        .chain(row(ny + 1))
        .chain(column(0))
        .chain(column(nx + 1))
        .collect()
}

/// Index in [`ring`] of the cell (`i`, `j`), counted from the south-western
/// corner of the ring.
fn ring_index(nx: usize, ny: usize, i: usize, j: usize) -> usize {
    match (i, j) {
        (_, 0) => i,
        (_, j) if j == ny + 1 => nx + 2 + i,
        (0, _) => 2 * (nx + 2) + j - 1,
        _ => 2 * (nx + 2) + ny + j - 1,
    }
}

/// Filters one grid. `edge` holds the values of its [`ring`] after every stage.
/// Returns the values at `places` after every stage, for each list of places.
fn filter_one(
    depth: &Field,
    surface: &mut Field,
    edge: Option<&[Vec<f32>]>,
    places: &[Vec<(f64, f64)>],
) -> Vec<Vec<Vec<f32>>> {
    let mut asked: Vec<Vec<Vec<f32>>> = vec![Vec::with_capacity(STAGES); places.len()];
    let highest = surface.data.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let mut panel = Panel::new(depth, surface, highest * NEGLIGIBLE, edge.is_some());
    for (stage, a) in coefficients().into_iter().enumerate() {
        if let Some(panel) = &mut panel {
            if let Some(edge) = edge {
                panel.set_ring(&edge[stage]);
            }
            panel.solve(a, highest * TOLERANCE);
            panel.write(surface);
        }
        for (out, places) in asked.iter_mut().zip(places) {
            out.push(
                places
                    .iter()
                    .map(|&(x, y)| wet(depth, surface, x, y))
                    .collect(),
            );
        }
    }
    asked
}

/// Value of `surface` between its cells: cubic where the sixteen cells around are
/// water, for an uplift is often only a few cells wide; else bilinear from the
/// cells of water alone, and `NAN` where there is none.
fn wet(depth: &Field, surface: &Field, x: f64, y: f64) -> f32 {
    let g = &depth.grid;
    let split = |v: f64, n: usize| {
        let v = v.clamp(0.0, (n - 1) as f64);
        let k = (v as usize).min(n.saturating_sub(2));
        (k, (v - k as f64) as f32)
    };
    let (i, fx) = split((g.wrap(x) - g.x0) / g.step, g.nx);
    let (j, fy) = split((y - g.y0) / g.step, g.ny);
    if i > 0 && j > 0 && i + 2 < g.nx && j + 2 < g.ny {
        let (wx, wy) = (cubic(fx), cubic(fy));
        let water = (0..4).all(|b| (0..4).all(|a| depth.at(i + a - 1, j + b - 1) > 0.0));
        if water {
            let row = |b: usize| -> f32 {
                (0..4)
                    .map(|a| wx[a] * surface.at(i + a - 1, j + b - 1))
                    .sum()
            };
            return (0..4).map(|b| wy[b] * row(b)).sum();
        }
    }
    let (mut sum, mut weight) = (0.0, 0.0);
    for (di, wx) in [(0, 1.0 - fx), (1, fx)] {
        for (dj, wy) in [(0, 1.0 - fy), (1, fy)] {
            let (i, j) = ((i + di).min(g.nx - 1), (j + dj).min(g.ny - 1));
            if depth.at(i, j) > 0.0 {
                sum += wx * wy * surface.at(i, j);
                weight += wx * wy;
            }
        }
    }
    if weight > 1e-3 {
        sum / weight
    } else {
        f32::NAN
    }
}

/// Weights of the values at −1, 0, 1 and 2 in the cubic through them, at `t`.
fn cubic(t: f32) -> [f32; 4] {
    let (a, b, c) = (t + 1.0, t - 1.0, t - 2.0);
    [
        -t * b * c / 6.0,
        a * b * c / 2.0,
        -a * t * c / 2.0,
        a * t * b / 6.0,
    ]
}

/// The part of a grid where the filter does something, with a ring of cells
/// around it whose values are fixed.
struct Panel {
    i0: usize,
    j0: usize,
    nx: usize,
    ny: usize,
    /// Cells of a row with the ring.
    stride: usize,
    /// Size of the whole grid.
    whole: (usize, usize),
    /// 1 for a cell of water that is solved, 0 for land and for the ring.
    free: Vec<f32>,
    /// h² × width / distance of the face to the next cell in the east and in the
    /// north; 0 at the coast and at closed edges.
    east: Vec<f32>,
    north: Vec<f32>,
    /// Area of the cells of a row, m².
    area: Vec<f32>,
    eta: Vec<f32>,
}

impl Panel {
    /// `None` when the filter changes no cell by more than `least`. `nested`: the
    /// ring gets values where it lies outside of the grid; otherwise the edge of
    /// the grid is closed.
    fn new(depth: &Field, surface: &Field, least: f32, nested: bool) -> Option<Self> {
        let g = &depth.grid;
        let (i0, i1, j0, j1) = touched(depth, surface, least)?;
        let (nx, ny) = (i1 - i0, j1 - j0);
        let stride = nx + 2;
        let n = stride * (ny + 2);
        let mut panel = Self {
            i0,
            j0,
            nx,
            ny,
            stride,
            whole: (g.nx, g.ny),
            free: vec![0.0; n],
            east: vec![0.0; n],
            north: vec![0.0; n],
            area: Vec::with_capacity(ny + 2),
            eta: vec![0.0; n],
        };
        // Depth with the ring; the ring outside of the grid takes the depth of
        // the edge when it is nested and is dry when it is closed.
        let mut h = vec![0.0f32; n];
        for j in 0..ny + 2 {
            let row = (j0 + j).saturating_sub(1).min(g.ny - 1);
            panel.area.push(g.cell_area_m2(row) as f32);
            for i in 0..stride {
                let column = (i0 + i).saturating_sub(1).min(g.nx - 1);
                let inside = (1..=g.nx).contains(&(i0 + i)) && (1..=g.ny).contains(&(j0 + j));
                let k = j * stride + i;
                if inside || nested {
                    h[k] = depth.at(column, row).max(0.0);
                }
                if inside && h[k] > 0.0 {
                    panel.eta[k] = surface.at(column, row);
                    if (1..=nx).contains(&i) && (1..=ny).contains(&j) {
                        panel.free[k] = 1.0;
                    }
                }
            }
        }
        let face = |a: f32, b: f32| {
            if a > 0.0 && b > 0.0 {
                ((a + b) / 2.0).powi(2)
            } else {
                0.0
            }
        };
        for j in 0..ny + 2 {
            let row = (j0 + j).saturating_sub(1).min(g.ny - 1);
            let (dx, dy) = (g.dx_m(row) as f32, g.dy_m() as f32);
            for i in 0..stride {
                let k = j * stride + i;
                if i + 1 < stride {
                    panel.east[k] = face(h[k], h[k + 1]) * dy / dx;
                }
                if j < ny + 1 {
                    panel.north[k] = face(h[k], h[k + stride]) * dx / dy;
                }
            }
        }
        Some(panel)
    }

    /// Puts the values around the grid into the ring where it lies outside.
    fn set_ring(&mut self, values: &[f32]) {
        let (gx, gy) = self.whole;
        for j in 0..self.ny + 2 {
            for i in 0..self.stride {
                let (gi, gj) = (self.i0 + i, self.j0 + j);
                if (1..=gx).contains(&gi) && (1..=gy).contains(&gj) {
                    continue;
                }
                let k = j * self.stride + i;
                let v = values[ring_index(gx, gy, gi, gj)];
                if v.is_nan() {
                    // Land in the grid around: no water comes from there.
                    if i == 0 {
                        self.east[k] = 0.0;
                    } else if i == self.nx + 1 {
                        self.east[k - 1] = 0.0;
                    }
                    if j == 0 {
                        self.north[k] = 0.0;
                    } else if j == self.ny + 1 {
                        self.north[k - self.stride] = 0.0;
                    }
                } else {
                    self.eta[k] = v;
                }
            }
        }
    }

    /// Solves η − ∇·(a h² ∇η) = ζ with ζ = `eta` by conjugate gradients.
    ///
    /// The matrix has no positive value beside the diagonal and its rows add up
    /// to the area of the cell, so no error is larger than the largest residual
    /// for each unit of area.
    fn solve(&mut self, a: f32, tolerance: f32) {
        let n = self.eta.len();
        let stride = self.stride;
        // From ζ itself the residual is a ∇·(h² ∇ζ).
        let mut r = vec![0.0f32; n];
        self.rows(&mut r, |k, _| a * self.exchange(&self.eta, k));
        let mut z = vec![0.0f32; n];
        let mut p = vec![0.0f32; n];
        let mut q = vec![0.0f32; n];
        let mut rho = 0.0f64;
        for _ in 0..2000 {
            let worst = r
                .par_chunks(stride)
                .zip(&self.area)
                .map(|(row, area)| row.iter().fold(0.0f32, |m, v| m.max(v.abs())) / area)
                .reduce(|| 0.0, f32::max);
            if worst <= tolerance {
                break;
            }
            self.rows(&mut z, |k, area| r[k] / (area + a * self.outflow(k)));
            let new = dot(&r, &z, stride);
            let beta = if rho == 0.0 { 0.0 } else { (new / rho) as f32 };
            rho = new;
            p.par_iter_mut()
                .zip(&z)
                .for_each(|(p, z)| *p = z + beta * *p);
            self.rows(&mut q, |k, area| area * p[k] - a * self.exchange(&p, k));
            let alpha = (rho / dot(&p, &q, stride)) as f32;
            self.eta
                .par_iter_mut()
                .zip(&p)
                .for_each(|(e, p)| *e += alpha * p);
            r.par_iter_mut().zip(&q).for_each(|(r, q)| *r -= alpha * q);
        }
    }

    /// Fills the free cells of `out`, given the index and the area of the cell.
    fn rows(&self, out: &mut [f32], f: impl Fn(usize, f32) -> f32 + Sync) {
        let stride = self.stride;
        out.par_chunks_mut(stride)
            .enumerate()
            .skip(1)
            .take(self.ny)
            .for_each(|(j, row)| {
                let area = self.area[j];
                for (i, o) in row.iter_mut().enumerate().take(self.nx + 1).skip(1) {
                    let k = j * stride + i;
                    *o = self.free[k] * f(k, area);
                }
            });
    }

    /// What the neighbours of a cell give to it.
    #[inline]
    fn exchange(&self, v: &[f32], k: usize) -> f32 {
        let s = self.stride;
        self.east[k] * (v[k + 1] - v[k])
            + self.east[k - 1] * (v[k - 1] - v[k])
            + self.north[k] * (v[k + s] - v[k])
            + self.north[k - s] * (v[k - s] - v[k])
    }

    #[inline]
    fn outflow(&self, k: usize) -> f32 {
        self.east[k] + self.east[k - 1] + self.north[k] + self.north[k - self.stride]
    }

    /// Copies the solved cells to the grid.
    fn write(&self, surface: &mut Field) {
        let width = surface.grid.nx;
        for j in 1..=self.ny {
            for i in 1..=self.nx {
                let k = j * self.stride + i;
                if self.free[k] > 0.0 {
                    surface.data[(self.j0 + j - 1) * width + self.i0 + i - 1] = self.eta[k];
                }
            }
        }
    }
}

fn dot(a: &[f32], b: &[f32], stride: usize) -> f64 {
    a.par_chunks(stride)
        .zip(b.par_chunks(stride))
        .map(|(a, b)| {
            a.iter()
                .zip(b)
                .map(|(a, b)| f64::from(*a) * f64::from(*b))
                .sum::<f64>()
        })
        .sum()
}

/// The box of cells that the filter changes by more than `least`, with a margin:
/// first and one past the last column and row. The change is taken as its first
/// term, ∇·(h²/2 ∇ζ).
fn touched(depth: &Field, surface: &Field, least: f32) -> Option<(usize, usize, usize, usize)> {
    let g = &depth.grid;
    let (nx, ny) = (g.nx, g.ny);
    let (dy, none) = (g.dy_m() as f32, (nx, 0, ny, 0, 0.0f32));
    let (i0, i1, j0, j1, deepest) = (0..ny)
        .into_par_iter()
        .map(|j| {
            let dx = g.dx_m(j) as f32;
            let mut found = none;
            for i in 0..nx {
                let k = j * nx + i;
                let (h, v) = (depth.data[k], surface.data[k]);
                if h <= 0.0 {
                    continue;
                }
                let give = |inside: bool, other: usize, distance: f32| {
                    if inside && depth.data[other] > 0.0 {
                        let h = (h + depth.data[other]) / 2.0;
                        h * h * (surface.data[other] - v) / (distance * distance)
                    } else {
                        0.0
                    }
                };
                let change = give(i > 0, k.wrapping_sub(1), dx)
                    + give(i + 1 < nx, k + 1, dx)
                    + give(j > 0, k.wrapping_sub(nx), dy)
                    + give(j + 1 < ny, k + nx, dy);
                if change.abs() / 2.0 > least {
                    found = (found.0.min(i), i + 1, j, j + 1, found.4.max(h));
                }
            }
            found
        })
        .reduce(
            || none,
            |a, b| {
                (
                    a.0.min(b.0),
                    a.1.max(b.1),
                    a.2.min(b.2),
                    a.3.max(b.3),
                    a.4.max(b.4),
                )
            },
        );
    if i0 >= i1 {
        return None;
    }
    let cells = |size: f32| (MARGIN * deepest / size).ceil() as usize + 1;
    let (mx, my) = (cells(g.dx_m((j0 + j1) / 2) as f32), cells(dy));
    Some((
        i0.saturating_sub(mx),
        (i1 + mx).min(nx),
        j0.saturating_sub(my),
        (j1 + my).min(ny),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Filters `f` over a flat floor of depth `h` on a plane grid.
    fn over_flat(grid: &Grid, h: f32, f: impl Fn(f64, f64) -> f64) -> Field {
        let depth = Field::new(grid.clone(), h);
        let mut surface = Field::from_fn(grid.clone(), f);
        filter(&[(&depth, None)], &mut [&mut surface]);
        surface
    }

    #[test]
    fn the_product_is_the_filter_of_kajiura() {
        let a = coefficients();
        assert!((a.iter().sum::<f32>() - 0.5).abs() < 1e-6);
        let worst = (1..2000)
            .map(|k| {
                let x = f64::from(k) * 0.01;
                let product: f64 = a.iter().map(|&a| 1.0 + f64::from(a) * x * x).product();
                (1.0 / product - 1.0 / x.cosh()).abs()
            })
            .fold(0.0, f64::max);
        println!("largest error of the transfer function {worst:.4}");
        assert!(worst < 0.005, "{worst}");
    }

    #[test]
    fn a_wave_is_weakened_by_the_cosine() {
        // Half waves between closed edges are solutions of the discrete problem.
        let (n, step, h) = (400, 500.0, 5000.0f32);
        let grid = Grid::plane(step / 2.0, 0.0, step, n, 9);
        for waves in [4.0, 10.0, 20.0, 40.0] {
            let k = waves * std::f64::consts::PI / (n as f64 * step);
            let out = over_flat(&grid, h, |x, _| (k * x).cos());
            let expected = 1.0 / (k * f64::from(h)).cosh();
            let got = f64::from(out.at(0, 4)) / (k * step / 2.0).cos();
            assert!((got - expected).abs() < 0.007, "{waves}: {got} {expected}");
        }
    }

    /// Kajiura's Green's function, h = 1.
    fn green(r: f64) -> f64 {
        // An alternating series: the mean of two partial sums converges faster.
        let term = |n: i32| {
            let m = f64::from(2 * n + 1);
            f64::from(1 - 2 * (n % 2)) * m / (m * m + r * r).powf(1.5)
        };
        let sum: f64 = (0..4000).map(term).sum();
        (sum + term(4000) / 2.0) / std::f64::consts::PI
    }

    #[test]
    fn a_lifted_block_spreads_as_with_the_green_function() {
        // A block of 4 h × 4 h, cells of h/5.
        let (h, step) = (3000.0, 600.0);
        let grid = Grid::plane(-60.0 * step, -60.0 * step, step, 121, 121);
        let block = |x: f64, y: f64| f64::from(x.abs() < 2.0 * h + 1.0 && y.abs() < 2.0 * h + 1.0);
        let out = over_flat(&grid, h as f32, block);
        for (i, j) in [(60, 60), (66, 60), (70, 60), (75, 66), (80, 80)] {
            let mut sum = 0.0;
            for b in 0..121 {
                for a in 0..121 {
                    let (x, y) = (grid.x(a), grid.y(b));
                    if block(x, y) > 0.0 {
                        let r = (x - grid.x(i)).hypot(y - grid.y(j)) / h;
                        sum += green(r) * (step / h).powi(2);
                    }
                }
            }
            let got = f64::from(out.at(i, j));
            assert!((got - sum).abs() < 0.01, "{i} {j}: {got} {sum}");
        }
    }

    #[test]
    fn wide_cells_keep_their_values() {
        let grid = Grid::plane(0.0, 0.0, 20_000.0, 30, 30);
        let hill = |x: f64, y: f64| {
            (-((x - 3e5).powi(2) + (y - 3e5).powi(2)) / (2.0 * 6e4f64.powi(2))).exp()
        };
        let out = over_flat(&grid, 200.0, hill);
        for (k, v) in out.data.iter().enumerate() {
            let raw = hill(grid.x(k % 30), grid.y(k / 30));
            assert!((f64::from(*v) - raw).abs() < 1e-4);
        }
    }

    #[test]
    fn no_new_extremes_and_no_water_across_a_wall() {
        let grid = Grid::plane(0.0, 0.0, 1000.0, 80, 60);
        // A wall of land from south to north, uplift only west of it.
        let depth = Field::from_fn(grid.clone(), |x, _| {
            if (x - 40_000.0).abs() < 600.0 {
                -10.0
            } else {
                6000.0 - x / 50.0
            }
        });
        let raw = Field::from_fn(grid, |x, y| {
            f64::from((25_000.0..39_500.0).contains(&x) && (20_000.0..40_000.0).contains(&y))
        });
        let mut out = raw.clone();
        filter(&[(&depth, None)], &mut [&mut out]);
        assert!(out.data.iter().all(|&v| (-1e-4..=1.0001).contains(&v)));
        for j in 0..60 {
            assert!(out.row(j)[40..].iter().all(|&v| v == 0.0));
        }
        let sum = |f: &Field| f.data.iter().map(|&v| f64::from(v)).sum::<f64>();
        assert!((sum(&out) / sum(&raw) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn the_border_of_a_nested_grid_leaves_no_mark() {
        // The uplift crosses the border. The inner grid has to give what a grid
        // with its cells over the whole area gives.
        let outer = Grid::spherical(140.0, 144.0, 36.0, 40.0, 30).unwrap();
        let inner = Grid::spherical(142.0, 143.0, 37.0, 38.5, 120).unwrap();
        let whole = Grid::spherical(140.0, 144.0, 36.0, 40.0, 120).unwrap();
        let floor = |x: f64, y: f64| 5000.0 + 1500.0 * ((x * 3.0).sin() + (y * 4.0).cos());
        let hill = |x: f64, y: f64| {
            3.0 * (-((x - 142.05).powi(2) + (y - 37.6).powi(2)) / (2.0 * 0.07f64.powi(2))).exp()
        };
        let made = |grid: &Grid| {
            (
                Field::from_fn(grid.clone(), floor),
                Field::from_fn(grid.clone(), hill),
            )
        };
        let (depth, mut exact) = made(&whole);
        let raw = exact.clone();
        filter(&[(&depth, None)], &mut [&mut exact]);
        let error = |parent: Option<usize>| {
            let ((a, mut coarse), (b, mut fine)) = (made(&outer), made(&inner));
            filter(&[(&a, None), (&b, parent)], &mut [&mut coarse, &mut fine]);
            let mut worst = 0.0f32;
            for j in 0..inner.ny {
                for i in 0..inner.nx {
                    let (x, y) = whole.cell(inner.x(i), inner.y(j)).unwrap();
                    worst = worst.max((fine.at(i, j) - exact.at(x, y)).abs());
                }
            }
            worst
        };
        let change = raw
            .data
            .iter()
            .zip(&exact.data)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        let (follows, closed) = (error(Some(0)), error(None));
        println!("the filter changes {change:.3} m; border {follows:.4} m, closed {closed:.4} m");
        assert!(follows < 0.02 * change && closed > 0.2 * change);
    }

    #[test]
    fn the_cells_around_a_grid_have_one_place_each() {
        let grid = Grid::spherical(140.0, 141.0, 36.0, 36.5, 10).unwrap();
        let places = ring(&grid);
        assert_eq!(places.len(), 2 * (grid.nx + 2) + 2 * grid.ny);
        for j in 0..grid.ny + 2 {
            for i in 0..grid.nx + 2 {
                if (1..=grid.nx).contains(&i) && (1..=grid.ny).contains(&j) {
                    continue;
                }
                let (x, y) = places[ring_index(grid.nx, grid.ny, i, j)];
                assert!((x - (grid.x0 + (i as f64 - 1.0) * grid.step)).abs() < 1e-9);
                assert!((y - (grid.y0 + (j as f64 - 1.0) * grid.step)).abs() < 1e-9);
            }
        }
    }
}
