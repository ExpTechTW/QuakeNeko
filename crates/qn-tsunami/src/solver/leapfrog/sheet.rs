//! One grid of a run: its water, the part of it that moves, and its steps.

use super::dispersion::{Dispersion, Terms};
use super::edge::OuterEdge;
use super::layout::{GHOST, Layout, Waves, Window};
use super::linear::{self, Linear, face_depths};
use super::metric::{self, Row};
use super::nest::{self, Nest, View};
use super::nonlinear::{self, Nonlinear};
use super::physics::Physics;
use super::real::Real;
use super::sweep::{Clock, Offset, join_seam, sweep};
use crate::grid::{Field, GRAVITY, Geometry, Grid};
use crate::solver::{Edge, Extremes, Level, Options};

mod moving;
#[cfg(test)]
mod tests;
mod told;

use moving::GROWTH;
use told::first_extremes;

/// A part of the source that moves while the waves are already on their way.
struct Lift<T> {
    start_s: f64,
    rise_s: f64,
    uplift: Vec<T>,
}

impl<T> Lift<T> {
    /// How much of it is done at `time`.
    fn share(&self, time: f64) -> f64 {
        if time <= self.start_s {
            0.0
        } else if self.rise_s > 0.0 {
            ((time - self.start_s) / self.rise_s).min(1.0)
        } else {
            1.0
        }
    }
}

enum Waters<T> {
    Linear {
        hx: Vec<T>,
        hy: Vec<T>,
        scratch: Vec<linear::Scratch<T>>,
    },
    Nonlinear {
        friction: T,
        comcot_land: bool,
        scratch: Vec<nonlinear::Scratch<T>>,
    },
}

/// One grid.
///
/// Only the window of it that moves is worked on. Still water is a solution of
/// every scheme here to the last bit, so leaving it out changes nothing but what
/// is smaller than the threshold `stir`.
pub struct Sheet<T: Real> {
    grid: Grid,
    layout: Layout,
    rows: Vec<Row<T>>,
    /// See [`felt_depth`](super::physics::felt_depth).
    depth: Vec<T>,
    waters: Waters<T>,
    now: Waves<T>,
    next: Waves<T>,
    lifts: Vec<Lift<T>>,
    /// Zero on land.
    offset: Offset<T>,
    earliest: Vec<f32>,
    edge: Option<OuterEdge<T>>,
    nest: Option<Nest<T>>,
    dispersion: Option<Dispersion<T>>,
    /// Whether the columns at both ends are neighbours, round the Earth.
    periodic: bool,
    pub children: Vec<usize>,
    pub window: Window,
    pub seen: Extremes,
    step_s: f64,
    stir: T,
    arrival_m: f32,
}

impl<T: Real> Sheet<T> {
    pub fn new(
        level: &Level,
        depth: Vec<T>,
        physics: Physics,
        options: &Options,
        step_s: f64,
        stir: f64,
        lifts: &[(f64, f64, &Field)],
    ) -> Self {
        let grid = level.depth.grid.clone();
        let layout = Layout::new(&grid);
        let rows = metric::rows(&grid, step_s, options.coriolis);
        let periodic = grid.geometry == Geometry::Spherical
            && (grid.nx as f64 * grid.step - 360.0).abs() < 1e-6;
        let mut depth = depth;
        if periodic {
            depth.chunks_exact_mut(layout.stride).for_each(join_seam);
        }

        let mut eta = layout.pad::<T>(&level.initial.data, 0.0);
        let linear = !physics.is_nonlinear();
        for (e, &d) in eta.iter_mut().zip(&depth) {
            let water = d > T::ZERO;
            *e = match (linear, water) {
                (true, true) => *e,
                (true, false) => T::NAN,
                (false, true) => e.at_least(-d),
                (false, false) => -d,
            };
        }
        let waters = if let Physics::Nonlinear { comcot_land, .. } = physics {
            Waters::Nonlinear {
                friction: T::of(0.5 * GRAVITY * options.manning.powi(2) * step_s),
                comcot_land,
                scratch: Vec::new(),
            }
        } else {
            let (hx, hy) = face_depths(&layout, &depth);
            Waters::Linear {
                hx,
                hy,
                scratch: Vec::new(),
            }
        };
        let stir = T::of(stir);
        let mut window = Window::EMPTY;
        let all = layout.all();
        let lifts: Vec<Lift<T>> = lifts
            .iter()
            .map(|&(start_s, rise_s, field)| {
                let mut uplift = layout.pad::<T>(&field.data, 0.0);
                for (u, &d) in uplift.iter_mut().zip(&depth) {
                    if d <= T::ZERO {
                        *u = T::ZERO;
                    }
                }
                Lift {
                    start_s,
                    rise_s,
                    uplift,
                }
            })
            .collect();
        for j in all.j0..all.j1 {
            for i in all.i0..all.i1 {
                let k = layout.at(i, j);
                let moves = |v: T| v.abs() > stir;
                if depth[k] > T::ZERO && (moves(eta[k]) || lifts.iter().any(|l| moves(l.uplift[k])))
                {
                    window.include(i, j);
                }
            }
        }
        window = window.grown(GROWTH, all);
        if periodic && !window.is_empty() {
            (window.i0, window.i1) = (all.i0, all.i1);
        }

        let seen = first_extremes(level, &layout, &depth, &eta);
        let mut offset = eta.clone();
        for (o, &d) in offset.iter_mut().zip(&depth) {
            if d <= T::ZERO {
                *o = T::ZERO;
            }
        }
        let now = Waves::still(eta);
        Self {
            grid,
            layout,
            rows,
            depth,
            waters,
            next: now.clone(),
            now,
            lifts,
            offset: Offset::new(layout.stride, offset),
            earliest: level.earliest(),
            edge: None,
            nest: None,
            dispersion: None,
            periodic,
            children: Vec::new(),
            window,
            seen,
            step_s,
            stir,
            arrival_m: options.arrival_m as f32,
        }
    }

    /// Joins this grid to the one around it.
    pub fn join(&mut self, coarse: &Self, covered: Window, ratio: usize, steps: usize) {
        // The ghost cells are cells of the coarse grid.
        let all = self.layout.all();
        let outside = |i: usize, j: usize| {
            let c = |k: usize, first: usize| (first + (k + ratio - GHOST) / ratio) - 1;
            let (ci, cj) = (c(i, covered.i0), c(j, covered.j0));
            coarse.depth[coarse.layout.at(ci, cj)]
        };
        for j in all.j0 - 1..all.j1 + 1 {
            for i in all.i0 - 1..all.i1 + 1 {
                let inside = i >= all.i0 && i < all.i1 && j >= all.j0 && j < all.j1;
                if !inside {
                    let k = self.layout.at(i, j);
                    self.depth[k] = outside(i, j);
                    let still = if self.depth[k] > T::ZERO {
                        T::ZERO
                    } else {
                        -self.depth[k]
                    };
                    self.now.eta[k] = still;
                    self.next.eta[k] = still;
                }
            }
        }
        if let Waters::Linear { hx, hy, .. } = &mut self.waters {
            (*hx, *hy) = face_depths(&self.layout, &self.depth);
        }
        self.nest = Some(Nest::new(
            covered,
            ratio,
            steps,
            &coarse.view(),
            &self.view(),
        ));
    }

    /// Gives a grid without a parent its outer edge.
    pub fn open_edges(&mut self, edge: Edge) {
        if self.nest.is_none() {
            self.edge = Some(OuterEdge::new(
                edge,
                self.layout,
                &self.rows,
                &self.depth,
                self.periodic,
            ));
            self.copy_outwards(true);
        }
    }

    /// Adds the dispersive terms; `holes` are covered by finer grids.
    pub fn disperse(&mut self, terms: Terms, holes: &[Window]) {
        self.dispersion = Dispersion::new(
            terms,
            self.layout,
            &self.rows,
            &self.depth,
            self.step_s,
            self.periodic,
            holes,
        );
    }

    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    pub fn step_s(&self) -> f64 {
        self.step_s
    }

    /// The cells of the grid around it that this one covers.
    pub fn covered(&self) -> Option<Window> {
        self.nest.as_ref().map(|n| n.covered)
    }

    pub fn ratio(&self) -> usize {
        self.nest.as_ref().map_or(1, |n| n.ratio)
    }

    pub fn steps_in_parent(&self) -> usize {
        self.nest.as_ref().map_or(1, |n| n.steps)
    }

    fn view(&self) -> View<'_, T> {
        View {
            layout: self.layout,
            rows: &self.rows,
            depth: &self.depth,
            friction: match self.waters {
                Waters::Linear { .. } => None,
                Waters::Nonlinear { friction, .. } => Some(friction),
            },
        }
    }

    /// Adds what the sea floor lifts between two moments.
    fn lift(&mut self, from: f64, to: f64) {
        for lift in &self.lifts {
            let share = T::of(lift.share(to) - lift.share(from));
            if share > T::ZERO {
                let (eta, depth) = (&mut self.now.eta, &self.depth);
                self.offset.change(|offset| {
                    for (k, &u) in lift.uplift.iter().enumerate() {
                        if u != T::ZERO {
                            let new = (eta[k] + share * u).at_least(-depth[k]);
                            offset[k] += new - eta[k];
                            eta[k] = new;
                        }
                    }
                });
            }
        }
    }

    /// The new waves without the fluxes across the border of the grid.
    fn sweep(&mut self, time: f64) {
        let clock = Clock {
            time_s: time as f32,
            arrival_m: self.arrival_m,
        };
        match &mut self.waters {
            Waters::Linear { hx, hy, scratch } => {
                let scheme = Linear {
                    layout: self.layout,
                    rows: &self.rows,
                    hx,
                    hy,
                    offset: &self.offset,
                    earliest: &self.earliest,
                    periodic: self.periodic,
                };
                sweep(
                    &scheme,
                    &self.window,
                    clock,
                    &self.now,
                    &mut self.next,
                    &mut self.seen,
                    scratch,
                );
            }
            Waters::Nonlinear {
                friction,
                comcot_land,
                scratch,
            } => {
                let scheme = Nonlinear {
                    layout: self.layout,
                    rows: &self.rows,
                    depth: &self.depth,
                    offset: &self.offset,
                    earliest: &self.earliest,
                    periodic: self.periodic,
                    friction: *friction,
                    comcot_land: *comcot_land,
                };
                sweep(
                    &scheme,
                    &self.window,
                    clock,
                    &self.now,
                    &mut self.next,
                    &mut self.seen,
                    scratch,
                );
            }
        }
    }

    /// What is left of a step after the sweep: the dispersive terms, the fluxes
    /// across the border, and what lies beyond. `first` is the step from rest.
    fn close(&mut self, first: bool) {
        if let Some(edge) = &mut self.edge {
            edge.close(
                &self.rows,
                &self.depth,
                &self.window,
                &self.now,
                &mut self.next,
            );
        }
        if let Some(mut nest) = self.nest.take() {
            let view = View {
                layout: self.layout,
                rows: &self.rows,
                depth: &self.depth,
                friction: match self.waters {
                    Waters::Linear { .. } => None,
                    Waters::Nonlinear { friction, .. } => Some(friction),
                },
            };
            nest.step(&view, &self.now, &mut self.next);
            nest.damp(&view, &self.window, &self.now, &mut self.next);
            self.nest = Some(nest);
        }
        if let Some(terms) = &mut self.dispersion {
            if first {
                terms.begin(&self.rows, &self.window, &self.now, &mut self.next);
            } else {
                terms.apply(&self.rows, &self.window, &self.now, &mut self.next);
            }
        }
        self.shut_window();
        if self.edge.is_some() {
            self.copy_outwards(false);
        }
    }

    /// Repeats the outermost cells outside the edge, or joins the seam. `first`
    /// does it for the depth and both states, once.
    fn copy_outwards(&mut self, first: bool) {
        let s = self.layout.stride;
        let all = self.layout.all();
        let w = if first { all } else { self.window };
        if w.is_empty() {
            return;
        }
        let mut arrays: Vec<&mut Vec<T>> =
            vec![&mut self.next.eta, &mut self.next.m, &mut self.next.n];
        if first {
            arrays.extend([&mut self.now.eta, &mut self.depth]);
        }
        for (k, array) in arrays.into_iter().enumerate() {
            let (m, n) = (k == 1, k == 2);
            for j in w.j0..w.j1 {
                let row = &mut array[j * s..(j + 1) * s];
                if self.periodic {
                    join_seam(row);
                    continue;
                }
                // The flux through the western edge itself has the index of the
                // ghost cell.
                if w.i0 == all.i0 && !m {
                    row[all.i0 - 1] = row[all.i0];
                }
                if w.i1 == all.i1 {
                    row[all.i1] = row[all.i1 - 1];
                }
            }
            if w.j0 == all.j0 && !n {
                array.copy_within(all.j0 * s..(all.j0 + 1) * s, (all.j0 - 1) * s);
            }
            if w.j1 == all.j1 {
                array.copy_within((all.j1 - 1) * s..all.j1 * s, all.j1 * s);
            }
        }
        if let (true, Waters::Linear { hx, hy, .. }) = (first, &mut self.waters) {
            (*hx, *hy) = face_depths(&self.layout, &self.depth);
        }
    }
}

/// Gives the fluxes their value half a step after the surface. Left at rest they
/// would make every wave late by half a step.
pub fn set_off<T: Real>(sheets: &mut [Sheet<T>]) {
    for k in 0..sheets.len() {
        for c in sheets[k].children.clone() {
            let (before, after) = sheets.split_at_mut(c);
            let (coarse, fine) = (&before[k], &mut after[0]);
            if let Some(mut nest) = fine.nest.take() {
                nest.begin(
                    &coarse.view(),
                    &coarse.now,
                    &mut [&mut fine.now, &mut fine.next],
                );
                fine.nest = Some(nest);
            }
        }
    }
    for sheet in sheets {
        sheet.sweep(0.0);
        sheet.close(true);
        let half = T::of(0.5);
        for (now, next) in [
            (&mut sheet.now.m, &mut sheet.next.m),
            (&mut sheet.now.n, &mut sheet.next.n),
        ] {
            for (a, b) in now.iter_mut().zip(next) {
                *a = half * *b;
                *b = *a;
            }
        }
        sheet.next.eta.copy_from_slice(&sheet.now.eta);
    }
}

/// Takes grid `k`, and with it the grids inside it, one of its steps on from
/// `time` seconds after the origin.
pub fn step<T: Real>(sheets: &mut [Sheet<T>], k: usize, time: f64) {
    let dt = sheets[k].step_s;
    sheets[k].lift(time, time + dt);
    for c in sheets[k].children.clone() {
        if !sheets[c].awake(&sheets[k]) {
            continue;
        }
        let Some(mut nest) = sheets[c].nest.take() else {
            continue;
        };
        let (before, after) = sheets.split_at_mut(c);
        let (coarse, fine) = (&before[k], &mut after[0]);
        nest.begin(
            &coarse.view(),
            &coarse.now,
            &mut [&mut fine.now, &mut fine.next],
        );
        let parts = nest.steps;
        fine.nest = Some(nest);
        for q in 0..parts {
            let part = sheets[c].step_s;
            step(sheets, c, time + q as f64 * part);
        }
        let (before, after) = sheets.split_at_mut(c);
        let (coarse, fine) = (&mut before[k], &after[0]);
        if let Some(nest) = &fine.nest {
            let view = View {
                layout: coarse.layout,
                rows: &coarse.rows,
                depth: &coarse.depth,
                friction: None,
            };
            nest::fill_strip(nest, &view, &mut coarse.now, &fine.view(), &fine.now);
            if nest.end(&mut coarse.now) {
                let ring = nest.covered.grown(1, coarse.layout.all());
                coarse.window.union(ring);
            }
        }
    }
    let sheet = &mut sheets[k];
    sheet.sweep(time + dt);
    sheet.close(false);
    sheet.follow();
    std::mem::swap(&mut sheet.now, &mut sheet.next);
}
