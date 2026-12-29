//! Exact solutions, invariants and measured errors of the split solvers.

mod arrival;
mod dam;
mod edges;
mod frame;
mod nest;
mod original;
mod real;
mod shore;
mod smooth;
mod speed;
mod sphere;
mod steps;
mod still;

use super::Split;
use super::geoclaw::GeoClaw;
use super::hysea::HySea;
use super::most::Most;
use super::scheme::{DRY, Scheme};
use super::sheet::EDGE;
use crate::ModelId;
use crate::grid::{Field, Grid};
use crate::model::{courant_rate, most_courant};
use crate::solver::{Edge, Level, Options, Solver, start};

const MODELS: [ModelId; 3] = [ModelId::Most, ModelId::GeoClaw, ModelId::HySea];

/// No friction, no rotation, walls around.
fn basin() -> Options {
    Options {
        manning: 0.0,
        coriolis: false,
        edge: Edge::Wall,
        ..Options::default()
    }
}

fn level(depth: Field, initial: Field) -> Level {
    Level {
        depth,
        initial,
        parent: None,
        earliest_s: Vec::new(),
    }
}

/// One grid with a depth and a surface given by place.
fn open(
    model: ModelId,
    grid: &Grid,
    depth: impl Fn(f64, f64) -> f64,
    surface: impl Fn(f64, f64) -> f64,
    options: &Options,
) -> Box<dyn Solver> {
    let depth = Field::from_fn(grid.clone(), depth);
    let initial = Field::from_fn(grid.clone(), surface);
    start(model, vec![level(depth, initial)], Vec::new(), options).unwrap()
}

/// Goes on until `time`, and a step beyond at most.
fn until(solver: &mut dyn Solver, time: f64) {
    let steps = ((time - solver.time_s()) / solver.step_s() - 1e-9).ceil();
    solver.advance(steps.max(0.0) as usize);
}
