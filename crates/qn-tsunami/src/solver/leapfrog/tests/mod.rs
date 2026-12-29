//! Checks of the schemes against exact solutions and invariants.

mod edges;
mod given;
mod nested;
mod original;
pub(super) mod shore;
mod speed;
mod sphere;
mod waves;

use super::layout::Layout;
use super::{Leapfrog, equations};
use crate::ModelId;
use crate::grid::{Field, Grid};
use crate::solver::{Edge, Level, Motion, Options, Solver};

/// A run without friction and Coriolis force between walls.
pub fn closed() -> Options {
    Options {
        manning: 0.0,
        coriolis: false,
        edge: Edge::Wall,
        ..Options::default()
    }
}

pub fn level(depth: Field, initial: impl Fn(f64, f64) -> f64) -> Level {
    Level {
        initial: Field::from_fn(depth.grid.clone(), initial),
        depth,
        parent: None,
        earliest_s: Vec::new(),
    }
}

/// A run in double precision, for errors below those of `f32`.
pub fn exact(model: ModelId, levels: &[Level], options: &Options) -> Leapfrog<f64> {
    let physics = equations(model, levels.len()).expect("a model of this family");
    Leapfrog::new(&physics, levels, &[], options).expect("a sound setup")
}

pub fn run(model: ModelId, levels: &[Level], options: &Options) -> Box<dyn Solver> {
    super::start(model, levels, &[], options)
        .expect("a model of this family")
        .expect("a sound setup")
}

/// Goes on to `time_s`, or to the first step after it.
pub fn until(solver: &mut dyn Solver, time_s: f64) {
    let left = (time_s - solver.time_s()) / solver.step_s();
    solver.advance((left - 1e-9).ceil().max(0.0) as usize);
}

/// Greatest difference between the surface and `exact`.
pub fn worst(solver: &dyn Solver, exact: impl Fn(f64, f64) -> f64) -> f64 {
    let s = solver.surface(0);
    let g = &s.grid;
    (0..g.ny)
        .flat_map(|j| (0..g.nx).map(move |i| (i, j)))
        .map(|(i, j)| (f64::from(s.at(i, j)) - exact(g.x(i), g.y(j))).abs())
        .fold(0.0, f64::max)
}

pub fn flat(nx: usize, ny: usize, step: f64, depth: f32) -> Field {
    Field::new(Grid::plane(step / 2.0, step / 2.0, step, nx, ny), depth)
}
