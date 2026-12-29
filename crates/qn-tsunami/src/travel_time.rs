//! First arrival of a long wave, from the depth alone.
//!
//! The front moves at √(g·h). Its time is the solution of |∇t| = 1 / √(g·h), found by
//! fast marching with differences of second order (Sethian, 1999). It tells
//! when a wave can arrive, not how high it is, and takes a fraction of a second.
//!
//! A run needs it to know an arrival from what the earthquake does everywhere at
//! once: after a great one the sea floor sinks by centimetres hundreds of kilometres
//! away, and the water there moves at the origin time already.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use crate::grid::{Field, GRAVITY, Geometry};

/// Cells around the start that are timed along straight lines and keep that time:
/// there the front is too curved for differences.
const NEAR: i64 = 4;

/// A cell and the time that a neighbour suggests for it; the earliest is the greatest.
struct Trial(f32, u32);

impl Ord for Trial {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0).then(other.1.cmp(&self.1))
    }
}
impl PartialOrd for Trial {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Trial {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Trial {}

/// Share of the greatest motion of the surface that belongs to the source area.
const SOURCE_SHARE: f32 = 0.05;
/// Shallower water and land count as this deep, m: a wave that comes over them is
/// no faster, and no cell is out of reach because a channel is narrower than a cell.
const SHALLOWEST_M: f32 = 5.0;

/// Part of the travel time that counts. The rim of the source area is not sharp: beside
/// it a wave is there some minutes before the one from the source area.
const SURE: f32 = 0.9;

/// A cell (column, row) that a wave starts from, and when, s.
type Start = (usize, usize, f32);

/// One grid as [`earliest`] needs it.
pub struct Sea<'a> {
    pub depth: &'a Field,
    /// What the earthquake does to the surface, all of it.
    pub surface: &'a Field,
    /// Index of the grid around it, which comes earlier.
    pub parent: Option<usize>,
}

/// Seconds after the origin before which no long wave from the source area can be
/// in a cell, for every cell of every grid; 0 in the source area.
pub fn earliest(seas: &[Sea<'_>]) -> Vec<Vec<f32>> {
    let moved = seas.iter().flat_map(|s| &s.surface.data);
    let most = moved.fold(0.0f32, |m, v| m.max(v.abs()));
    let mut out: Vec<Field> = Vec::with_capacity(seas.len());
    for sea in seas {
        let mut depth = sea.depth.clone();
        for d in &mut depth.data {
            *d = d.max(SHALLOWEST_M);
        }
        let mut start = source_area(sea.surface, SOURCE_SHARE * most);
        if let Some(around) = sea.parent.map(|p| &out[p]) {
            start.extend(rim(&depth, around));
        }
        out.push(travel_time(&depth, &start));
    }
    let known = |t: f32| if t.is_finite() { SURE * t } else { 0.0 };
    out.into_iter()
        .map(|f| f.data.into_iter().map(known).collect())
        .collect()
}

/// The cells at the edge of `depth` with the times of the grid around it.
fn rim(depth: &Field, around: &Field) -> Vec<Start> {
    let g = &depth.grid;
    let rows = (0..g.ny).flat_map(|j| [(0, j), (g.nx - 1, j)]);
    let columns = (0..g.nx).flat_map(|i| [(i, 0), (i, g.ny - 1)]);
    rows.chain(columns)
        .filter_map(|(i, j)| {
            let (ci, cj) = around.grid.cell(g.x(i), g.y(j))?;
            Some((i, j, around.at(ci, cj))).filter(|s| s.2.is_finite())
        })
        .collect()
}

/// The cells whose surface moves by at least `least`: the source area of a wave.
fn source_area(surface: &Field, least: f32) -> Vec<Start> {
    let nx = surface.grid.nx;
    let cells = surface.data.iter().enumerate();
    cells
        .filter(|(_, v)| **v != 0.0 && v.abs() >= least)
        .map(|(n, _)| (n % nx, n / nx, 0.0))
        .collect()
}

/// When a long wave comes to every cell of `depth` that leaves the cells `start` at
/// their times. `NAN` on land and where water does not lead.
fn travel_time(depth: &Field, start: &[Start]) -> Field {
    let march = March::new(depth);
    Field {
        grid: depth.grid.clone(),
        data: march.run(start),
    }
}

struct March<'a> {
    depth: &'a Field,
    nx: i64,
    ny: i64,
    /// The grid goes around the Earth.
    round: bool,
    /// Width of the cells of every row, and their height, m.
    dx: Vec<f64>,
    dy: f64,
}

impl<'a> March<'a> {
    fn new(depth: &'a Field) -> Self {
        let g = &depth.grid;
        Self {
            depth,
            nx: g.nx as i64,
            ny: g.ny as i64,
            round: g.geometry == Geometry::Spherical
                && (g.nx as f64 * g.step - 360.0).abs() < g.step / 2.0,
            dx: (0..g.ny).map(|j| g.dx_m(j)).collect(),
            dy: g.dy_m(),
        }
    }

    fn cell(&self, i: i64, j: i64) -> Option<usize> {
        let i = if self.round { i.rem_euclid(self.nx) } else { i };
        (i >= 0 && i < self.nx && j >= 0 && j < self.ny).then_some((j * self.nx + i) as usize)
    }

    /// Seconds for a metre.
    fn slowness(&self, n: usize) -> f64 {
        1.0 / (GRAVITY * f64::from(self.depth.data[n])).sqrt()
    }

    fn wet(&self, n: usize) -> bool {
        self.depth.data[n] > 0.0
    }

    fn run(&self, start: &[Start]) -> Vec<f32> {
        let mut time = vec![f32::INFINITY; self.depth.data.len()];
        let mut fixed = vec![false; self.depth.data.len()];
        let mut trials = BinaryHeap::new();
        for &(i, j, t) in start {
            let n = j * self.nx as usize + i;
            if self.wet(n) && t < time[n] {
                time[n] = t;
                trials.push(Trial(t, n as u32));
            }
        }
        for &(i, j, t) in start {
            if self.wet(j * self.nx as usize + i) {
                self.around(i as i64, j as i64, t, &mut time, &mut trials);
            }
        }
        let near: Vec<bool> = time.iter().map(|t| t.is_finite()).collect();
        while let Some(Trial(t, n)) = trials.pop() {
            let n = n as usize;
            if fixed[n] || t > time[n] {
                continue;
            }
            fixed[n] = true;
            let (i, j) = (n as i64 % self.nx, n as i64 / self.nx);
            for (i, j) in [(i - 1, j), (i + 1, j), (i, j - 1), (i, j + 1)] {
                let Some(m) = self.cell(i, j) else { continue };
                if fixed[m] || near[m] || !self.wet(m) {
                    continue;
                }
                let new = self.solve(i, j, m, &time, &fixed) as f32;
                if new < time[m] {
                    time[m] = new;
                    trials.push(Trial(new, m as u32));
                }
            }
        }
        for t in &mut time {
            if t.is_infinite() {
                *t = f32::NAN;
            }
        }
        time
    }

    /// Times the cells near a start along straight lines over water.
    fn around(&self, i: i64, j: i64, t: f32, time: &mut [f32], trials: &mut BinaryHeap<Trial>) {
        let edge = [(i - 1, j), (i + 1, j), (i, j - 1), (i, j + 1)]
            .iter()
            .any(|&(i, j)| self.cell(i, j).is_some_and(|n| time[n] > t));
        if !edge {
            return;
        }
        for dj in -NEAR..=NEAR {
            for di in -NEAR..=NEAR {
                let steps = di.abs().max(dj.abs());
                let Some(n) = self.cell(i + di, j + dj).filter(|_| steps > 0) else {
                    continue;
                };
                // Mean slowness along the line; the ends count half.
                let mut sum = 0.0;
                let mut open = true;
                for k in 0..=steps {
                    let part = |d: i64| (d as f64 * k as f64 / steps as f64).round() as i64;
                    match self.cell(i + part(di), j + part(dj)) {
                        Some(n) if self.wet(n) => {
                            let half = k == 0 || k == steps;
                            sum += self.slowness(n) * if half { 0.5 } else { 1.0 };
                        }
                        _ => open = false,
                    }
                }
                let middle = (self.dx[j as usize] + self.dx[(j + dj) as usize]) / 2.0;
                let metres = (di as f64 * middle).hypot(dj as f64 * self.dy);
                let new = t + (metres * sum / steps as f64) as f32;
                if open && new < time[n] {
                    time[n] = new;
                    trials.push(Trial(new, n as u32));
                }
            }
        }
    }

    /// The time of a cell from the times of its fixed neighbours.
    fn solve(&self, i: i64, j: i64, n: usize, time: &[f32], fixed: &[bool]) -> f64 {
        let s = self.slowness(n);
        let known = |i: i64, j: i64| {
            let n = self.cell(i, j).filter(|&n| fixed[n])?;
            Some(f64::from(time[n]))
        };
        // For each axis: weight a and time t of a·(T − t)² in the sum of squares.
        let axis = |di: i64, dj: i64, h: f64| {
            let side = |k: i64| known(i + k * di, j + k * dj).map(|t| (t, k));
            let (first, k) = match (side(-1), side(1)) {
                (Some(a), Some(b)) => {
                    if a.0 <= b.0 {
                        a
                    } else {
                        b
                    }
                }
                (a, b) => a.or(b)?,
            };
            match known(i + 2 * k * di, j + 2 * k * dj) {
                // Not over the source area, where the time is even.
                Some(second) if second < first => {
                    Some((2.25 / (h * h), (4.0 * first - second) / 3.0))
                }
                _ => Some((1.0 / (h * h), first)),
            }
        };
        let x = axis(1, 0, self.dx[j as usize]);
        let y = axis(0, 1, self.dy);
        let alone = |(a, t): (f64, f64)| t + s / a.sqrt();
        match (x, y) {
            (Some(x), Some(y)) => {
                let (a, b) = (x.0 + y.0, x.0 * x.1 + y.0 * y.1);
                let c = x.0 * x.1 * x.1 + y.0 * y.1 * y.1 - s * s;
                let root = b * b - a * c;
                let both = (b + root.max(0.0).sqrt()) / a;
                if root >= 0.0 && both >= x.1.max(y.1) {
                    both
                } else {
                    alone(x).min(alone(y))
                }
            }
            (x, y) => x.or(y).map_or(f64::INFINITY, alone),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Grid;

    fn flat(west: f64, east: f64, south: f64, north: f64, per_degree: u32) -> Field {
        Field::new(
            Grid::spherical(west, east, south, north, per_degree).unwrap(),
            4000.0,
        )
    }

    fn greatest_error(t: &Field, from: (f64, f64), beyond_km: f64) -> f64 {
        let speed = (GRAVITY * 4000.0).sqrt() / 1000.0;
        let g = &t.grid;
        (0..g.len())
            .map(|n| {
                let (lon, lat) = (g.x(n % g.nx), g.y(n / g.nx));
                let km = qn_core::geo::distance_km(from.1, from.0, lat, lon);
                if km < beyond_km {
                    return 0.0;
                }
                (f64::from(t.data[n]) * speed / km - 1.0).abs()
            })
            .fold(0.0, f64::max)
    }

    #[test]
    fn over_an_even_floor_the_time_is_that_of_the_great_circle() {
        let d = flat(130.0, 170.0, 5.0, 65.0, 15);
        let start = d.grid.cell(150.0, 35.0).unwrap();
        let t = travel_time(&d, &[(start.0, start.1, 0.0)]);
        let from = (d.grid.x(start.0), d.grid.y(start.1));
        assert_eq!(t.at(start.0, start.1), 0.0);
        let error = greatest_error(&t, from, 0.0);
        assert!(error < 0.01, "{error}");
        let far = greatest_error(&t, from, 200.0);
        assert!(far < 0.004, "{far}");
    }

    #[test]
    fn a_wave_goes_round_the_earth_both_ways() {
        let d = flat(-180.0, 180.0, -60.0, 60.0, 2);
        let start = d.grid.cell(175.0, 0.0).unwrap();
        let t = travel_time(&d, &[(start.0, start.1, 0.0)]);
        let from = (d.grid.x(start.0), d.grid.y(start.1));
        // Within 60° the great circle stays on the grid.
        let speed = (GRAVITY * 4000.0f64).sqrt() / 1000.0;
        for lon in [-130.0, 120.0, -175.0] {
            let (i, j) = d.grid.cell(lon, 20.0).unwrap();
            let km = qn_core::geo::distance_km(from.1, from.0, d.grid.y(j), d.grid.x(i));
            let error = f64::from(t.at(i, j)) * speed / km - 1.0;
            assert!(error.abs() < 0.01, "{lon}: {error}");
        }
    }

    /// Off a plane beach the rays are cycloids; straight up the slope the time is
    /// 2·(√h₁ − √h₂) / (√g·slope).
    #[test]
    fn up_a_slope_the_time_is_the_exact_one() {
        let grid = Grid::plane(500.0, 500.0, 1000.0, 400, 41);
        let d = Field::from_fn(grid, |x, _| 0.01 * x);
        let line: Vec<_> = (0..41).map(|j| (399, j, 0.0)).collect();
        let t = travel_time(&d, &line);
        for i in [10, 50, 200, 390] {
            let (deep, here) = (0.01 * d.grid.x(399), 0.01 * d.grid.x(i));
            let exact = 2.0 * (deep.sqrt() - here.sqrt()) / (GRAVITY.sqrt() * 0.01);
            let error = f64::from(t.at(i, 20)) / exact - 1.0;
            assert!(error.abs() < 0.005, "{i}: {error}");
        }
    }

    #[test]
    fn land_is_gone_round_and_closed_water_is_not_reached() {
        // A wall with a gap at the top, 100 cells of 1 km from the start.
        let grid = Grid::plane(0.0, 0.0, 1000.0, 201, 201);
        let mut d = Field::new(grid, 1000.0);
        for j in 0..201 {
            if j != 200 {
                *d.at_mut(100, j) = -5.0;
            }
        }
        for (i, j) in [(150, 49), (150, 51), (149, 50), (151, 50)] {
            *d.at_mut(i, j) = -5.0;
        }
        let t = travel_time(&d, &[(50, 100, 0.0)]);
        assert!(t.at(100, 50).is_nan() && t.at(150, 50).is_nan());
        let speed = (GRAVITY * 1000.0f64).sqrt() / 1000.0;
        let around = 2.0 * 50f64.hypot(100.0) / speed;
        let error = f64::from(t.at(150, 100)) / around - 1.0;
        assert!(error.abs() < 0.015, "{error}");
    }

    #[test]
    fn an_area_sends_from_its_rim() {
        let d = flat(140.0, 150.0, 30.0, 40.0, 15);
        let mut surface = Field::new(d.grid.clone(), 0.0);
        for j in 60..90 {
            for i in 60..90 {
                *surface.at_mut(i, j) = if i < 75 { 2.0 } else { -1.0 };
            }
        }
        *surface.at_mut(10, 10) = 0.1;
        let area = source_area(&surface, 0.2);
        assert_eq!(area.len(), 900);
        let t = travel_time(&d, &area);
        assert_eq!(t.at(70, 70), 0.0);
        let speed = (GRAVITY * 4000.0f64).sqrt();
        let exact = 40.0 * d.grid.dx_m(75) / speed;
        assert!((f64::from(t.at(129, 75)) / exact - 1.0).abs() < 0.005);
        assert!(source_area(&Field::new(d.grid, 0.0), 0.0).is_empty());
    }

    /// The coarse grid has no water where the fine one has a channel, and the fine
    /// one does not hold the source.
    #[test]
    fn a_finer_grid_goes_on_from_the_one_around_it() {
        let coarse = flat(140.0, 150.0, 30.0, 40.0, 15);
        let mut surface = Field::new(coarse.grid.clone(), 0.0);
        let (i, j) = coarse.grid.cell(142.0, 35.0).unwrap();
        *surface.at_mut(i, j) = 1.0;
        let fine = flat(146.0, 148.0, 34.0, 36.0, 60);
        let still = Field::new(fine.grid.clone(), 0.0);
        let mut dry = coarse.clone();
        for v in &mut dry.data[coarse.grid.nx * 75..coarse.grid.nx * 76] {
            *v = -100.0;
        }
        let seas = |outer| {
            let outer = Sea {
                depth: outer,
                surface: &surface,
                parent: None,
            };
            let inner = Sea {
                depth: &fine,
                surface: &still,
                parent: Some(0),
            };
            earliest(&[outer, inner])
        };
        let at = |times: &[Vec<f32>], lon, lat| {
            let (a, b) = (coarse.grid.cell(lon, lat), fine.grid.cell(lon, lat));
            let (a, b) = (a.unwrap(), b.unwrap());
            (
                times[0][a.1 * coarse.grid.nx + a.0],
                times[1][b.1 * fine.grid.nx + b.0],
            )
        };
        let times = seas(&coarse);
        assert_eq!(times[0][j * coarse.grid.nx + i], 0.0);
        let (outer, inner) = at(&times, 147.0, 35.0);
        let km = qn_core::geo::distance_km(35.0, 142.0, 35.0, 147.0);
        let exact = f64::from(SURE) * km * 1000.0 / (GRAVITY * 4000.0).sqrt();
        assert!(
            (f64::from(outer) / exact - 1.0).abs() < 0.03,
            "{outer} {exact}"
        );
        assert!((inner / outer - 1.0).abs() < 0.02, "{inner} {outer}");
        assert!(seas(&dry).iter().flatten().all(|t| t.is_finite()));
    }

    #[test]
    fn without_an_earthquake_every_moment_counts() {
        let depth = flat(140.0, 142.0, 30.0, 32.0, 15);
        let sea = Sea {
            depth: &depth,
            surface: &Field::new(depth.grid.clone(), 0.0),
            parent: None,
        };
        assert!(earliest(&[sea])[0].iter().all(|t| *t == 0.0));
    }
}
