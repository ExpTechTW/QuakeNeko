//! The models on the staggered leap-frog grid: TUNAMI-F1, TUNAMI-N2, COMCOT,
//! easyWave and JAGURS.
//!
//! The surface is kept at the cell centres at whole steps, the fluxes at the
//! faces at half steps. What the models have in common is written once:
//!
//! | model | equations | outer grid | grids inside |
//! |---|---|---|---|
//! | TUNAMI-F1 | [`linear`] | linear | linear |
//! | easyWave | [`linear`] | linear, shallow water is land | the same |
//! | TUNAMI-N2 | [`nonlinear`] | non-linear | non-linear |
//! | COMCOT | both, [`dispersion`] | linear with improved dispersion when there are grids inside it | non-linear, land above 50 m left out |
//! | JAGURS | [`nonlinear`] and [`dispersion`] | non-linear, dispersive | the same |
//!
//! TUNAMI-F1 and easyWave solve the same equations with the same scheme and give
//! the same numbers, except in water shallower than `min_depth_m`: TUNAMI-F1
//! deepens it, easyWave takes it for land. COMCOT on one grid differs from
//! TUNAMI-N2 only in the depth of the faces on flooded land, and JAGURS from
//! TUNAMI-N2 only by the dispersive terms. All of them skip still water, which
//! easyWave is known for ([`Sheet`]).

mod dispersion;
mod edge;
mod layout;
mod linear;
mod metric;
mod nest;
mod nonlinear;
mod physics;
mod plan;
mod real;
mod sheet;
mod sweep;
#[cfg(test)]
mod tests;

use std::sync::OnceLock;

pub use edge::SPONGE_CELLS;
use layout::{GHOST, Layout};
use physics::{Physics, felt_depth};
use real::Real;
use sheet::Sheet;

use super::{Extremes, Level, Motion, Options, Solver};
use crate::grid::{Field, GRAVITY, Grid};
use crate::{Error, ModelId};

/// Land higher than this is left out of COMCOT's grids, m.
pub const COMCOT_LAND_M: f64 = 50.0;

/// Water moves where the surface is off by more than this share of the highest
/// disturbance.
const STIR: f64 = 2e-5;

/// Starts one of the models of this family; `None` when `model` is not in it.
pub fn start(
    model: ModelId,
    levels: &[Level],
    motions: &[Motion],
    options: &Options,
) -> Option<Result<Box<dyn Solver>, Error>> {
    equations(model, levels.len()).map(|physics| {
        Leapfrog::<f32>::new(&physics, levels, motions, options)
            .map(|run| Box::new(run) as Box<dyn Solver>)
    })
}

/// See [`super::sea`]; `None` when `model` is not in this family.
pub fn sea(model: ModelId, depth: &Field, options: &Options) -> Option<Field> {
    // Every grid of a model takes the same water for land.
    let [physics, _] = equations(model, 1)?;
    let mut sea = depth.clone();
    for d in &mut sea.data {
        if *d > 0.0 && !physics.is_sea(*d, options) {
            *d = 0.0;
        }
    }
    Some(sea)
}

/// The equations of the outer grid and of the others.
fn equations(model: ModelId, grids: usize) -> Option<[Physics; 2]> {
    let linear = |improved| Physics::Linear {
        shallow_is_land: false,
        improved,
    };
    let nonlinear = Physics::Nonlinear {
        comcot_land: false,
        dispersive: false,
        land_m: f64::INFINITY,
    };
    let comcot = Physics::Nonlinear {
        comcot_land: true,
        dispersive: false,
        land_m: COMCOT_LAND_M,
    };
    Some(match model {
        ModelId::TunamiF1 => [linear(false); 2],
        ModelId::EasyWave => {
            [Physics::Linear {
                shallow_is_land: true,
                improved: false,
            }; 2]
        }
        ModelId::TunamiN2 => [nonlinear; 2],
        ModelId::Comcot => [if grids > 1 { linear(true) } else { comcot }, comcot],
        ModelId::Jagurs => {
            [Physics::Nonlinear {
                comcot_land: false,
                dispersive: true,
                land_m: f64::INFINITY,
            }; 2]
        }
        ModelId::Most | ModelId::GeoClaw | ModelId::HySea => return None,
    })
}

/// A run of one of the models.
pub struct Leapfrog<T: Real> {
    sheets: Vec<Sheet<T>>,
    step_s: f64,
    steps: usize,
    /// Extremes with those of the finer grids in the covered cells, made when
    /// somebody asks.
    merged: Vec<OnceLock<Extremes>>,
}

impl<T: Real> Leapfrog<T> {
    fn new(
        physics: &[Physics; 2],
        levels: &[Level],
        motions: &[Motion],
        options: &Options,
    ) -> Result<Self, Error> {
        check(levels, motions)?;
        let covered = levels
            .iter()
            .map(|l| {
                l.parent
                    .map(|p| nest::place(&levels[p].depth.grid, &l.depth.grid))
                    .transpose()
            })
            .collect::<Result<Vec<_>, _>>()?;
        nest::apart(
            levels,
            &covered.iter().map(|c| c.map(|c| c.0)).collect::<Vec<_>>(),
        )?;
        let mut depths: Vec<Vec<T>> = levels
            .iter()
            .enumerate()
            .map(|(k, level)| {
                let holes = covered.iter().enumerate();
                let holes = holes.filter(|(c, _)| levels[*c].parent == Some(k));
                let holes: Vec<_> = holes.filter_map(|(_, c)| c.map(|c| c.0)).collect();
                felt_depth(level, physics[usize::from(k > 0)], options, &holes)
            })
            .collect();
        for (k, level) in levels.iter().enumerate() {
            if let (Some(p), Some(covered)) = (level.parent, covered[k]) {
                let (before, after) = depths.split_at_mut(k);
                let [outer, inner] = [p, k].map(|k| Layout::new(&levels[k].depth.grid));
                nest::agree(&mut before[p], &outer, covered, &after[0], &inner);
            }
        }

        let highest = levels
            .iter()
            .flat_map(|l| l.initial.data.iter().zip(&l.depth.data))
            .filter(|(_, d)| **d > 0.0)
            .map(|(e, _)| f64::from(e.abs()))
            .chain(motions.iter().flat_map(|m| {
                let all = m.uplift.iter().flat_map(|f| &f.data);
                all.map(|v| f64::from(v.abs()))
            }))
            .fold(0.0, f64::max);
        let stir = (STIR * highest).min(options.arrival_m / 50.0);

        let loads: Vec<plan::Load> = levels
            .iter()
            .zip(&depths)
            .enumerate()
            .map(|(k, (level, depth))| load(level, depth, physics[usize::from(k > 0)]))
            .collect();
        let (step_s, parts) = plan::steps(&loads, options)?;

        let mut sheets: Vec<Sheet<T>> = Vec::with_capacity(levels.len());
        for (k, (level, depth)) in levels.iter().zip(depths).enumerate() {
            let step = level.parent.map_or(step_s, |p| sheets[p].step_s()) / parts[k] as f64;
            let lifts = motions
                .iter()
                .map(|m| (m.start_s, m.rise_s, &m.uplift[k]))
                .collect::<Vec<_>>();
            let mut sheet = Sheet::new(
                level,
                depth,
                physics[usize::from(k > 0)],
                options,
                step,
                stir,
                &lifts,
            );
            if let (Some(p), Some((window, ratio))) = (level.parent, covered[k]) {
                sheet.join(&sheets[p], window, ratio, parts[k]);
                sheets[p].children.push(k);
            }
            sheets.push(sheet);
        }
        for sheet in &mut sheets {
            sheet.open_edges(options.edge);
        }
        for k in 0..sheets.len() {
            if let Some(terms) = physics[usize::from(k > 0)].terms() {
                let holes = sheets[k]
                    .children
                    .iter()
                    .filter_map(|&c| sheets[c].covered());
                let holes: Vec<_> = holes.collect();
                sheets[k].disperse(terms, &holes);
            }
        }
        sheet::set_off(&mut sheets);
        let merged = levels.iter().map(|_| OnceLock::new()).collect();
        Ok(Self {
            sheets,
            step_s,
            steps: 0,
            merged,
        })
    }

    /// Whether a finer grid covers the cell, and which of its blocks.
    fn finer(&self, level: usize, i: usize, j: usize) -> Option<(usize, usize, usize)> {
        self.sheets[level].children.iter().find_map(|&c| {
            let w = self.sheets[c].covered()?;
            let (i, j) = (i + GHOST, j + GHOST);
            (i >= w.i0 && i < w.i1 && j >= w.j0 && j < w.j1).then(|| (c, i - w.i0, j - w.j0))
        })
    }
}

/// What a step on this grid may be and costs.
fn load<T: Real>(level: &Level, depth: &[T], physics: Physics) -> plan::Load {
    let grid = &level.depth.grid;
    let stride = grid.nx + 2 * GHOST;
    let nonlinear = physics.is_nonlinear();
    let deepest = |j: usize| {
        (0..grid.nx)
            .map(|i| {
                let d = depth[(j + GHOST) * stride + i + GHOST].f64();
                let high = if nonlinear {
                    f64::from(level.initial.at(i, j)).max(0.0)
                } else {
                    0.0
                };
                if d > 0.0 { d + high } else { 0.0 }
            })
            .fold(0.0, f64::max)
    };
    let current = if nonlinear { plan::CURRENT_MS } else { 0.0 };
    let (mut rate, mut in_current) = (0.0_f64, 0.0_f64);
    for j in 0..grid.ny {
        let depth = deepest(j);
        rate = rate.max(metric::courant_rate(grid, j, depth));
        if depth > 0.0 {
            let speed = (GRAVITY * depth).sqrt() + current;
            in_current = in_current.max(metric::courant_rate(grid, j, speed * speed / GRAVITY));
        }
    }
    plan::Load {
        parent: level.parent,
        rate,
        in_current,
        cost: grid.len() as f64 * physics.cost(),
    }
}

/// The parents and the fields must fit together.
fn check(levels: &[Level], motions: &[Motion]) -> Result<(), Error> {
    let bad = |what: &str| Err(Error::Input("grids", what.into()));
    if levels.is_empty() {
        return bad("there is none");
    }
    for (k, level) in levels.iter().enumerate() {
        let grid = &level.depth.grid;
        let sound = level.parent.is_none() == (k == 0)
            && level.parent.is_none_or(|p| p < k)
            && level.initial.grid == *grid
            && level.depth.data.len() == grid.len()
            && level.initial.data.len() == grid.len();
        if !sound || grid.nx < 4 || grid.ny < 4 {
            return bad("their order, their fields or their size do not fit");
        }
        if !level.depth.data.iter().all(|d| d.is_finite()) {
            return Err(Error::Bathymetry("a depth is not a number".into()));
        }
    }
    let fits = |m: &Motion| {
        m.uplift.len() == levels.len()
            && m.uplift
                .iter()
                .zip(levels)
                .all(|(f, l)| f.data.len() == l.depth.data.len())
    };
    if !motions.iter().all(fits) {
        return Err(Error::Input(
            "motions",
            "one field for each grid is needed".into(),
        ));
    }
    Ok(())
}

impl<T: Real> Solver for Leapfrog<T> {
    fn step_s(&self) -> f64 {
        self.step_s
    }

    fn time_s(&self) -> f64 {
        self.steps as f64 * self.step_s
    }

    fn advance(&mut self, steps: usize) {
        // Every step hands out work some dozen times. From a thread of the pool
        // that costs less than from the outside, where each time one thread waits
        // and another wakes up.
        rayon::scope(|_| {
            for _ in 0..steps {
                let time = self.time_s();
                sheet::step(&mut self.sheets, 0, time);
                self.steps += 1;
            }
        });
        if steps > 0 {
            self.merged.iter_mut().for_each(|m| {
                m.take();
            });
        }
    }

    fn grid(&self, level: usize) -> &Grid {
        self.sheets[level].grid()
    }

    fn levels(&self) -> usize {
        self.sheets.len()
    }

    fn surface(&self, level: usize) -> Field {
        let grid = self.grid(level).clone();
        let mut data = Vec::with_capacity(grid.len());
        for j in 0..grid.ny {
            data.extend((0..grid.nx).map(|i| self.eta(level, i, j)));
        }
        Field { grid, data }
    }

    fn eta(&self, level: usize, i: usize, j: usize) -> f32 {
        match self.finer(level, i, j) {
            Some((c, bi, bj)) => {
                let fine = &self.sheets[c];
                let r = fine.ratio();
                let (mut sum, mut count) = (0.0, 0.0);
                for y in bj * r..(bj + 1) * r {
                    for x in bi * r..(bi + 1) * r {
                        let v = f64::from(self.eta(c, x, y));
                        if !v.is_nan() {
                            sum += v;
                            count += 1.0;
                        }
                    }
                }
                if count > 0.0 {
                    (sum / count) as f32
                } else {
                    f32::NAN
                }
            }
            None => self.sheets[level].surface_at(i, j),
        }
    }

    fn extremes(&self, level: usize) -> &Extremes {
        let sheet = &self.sheets[level];
        if sheet.children.is_empty() {
            return &sheet.seen;
        }
        self.merged[level].get_or_init(|| {
            let mut all = sheet.seen.clone();
            for &c in &sheet.children {
                self.sheets[c].tell_extremes(self.extremes(c), &mut all, sheet.grid().nx);
            }
            all
        })
    }

    fn courant(&self) -> f64 {
        self.sheets.iter().map(Sheet::courant).fold(0.0, f64::max)
    }

    fn volume_m3(&self) -> f64 {
        self.sheets
            .iter()
            .enumerate()
            .map(|(k, sheet)| sheet.volume_m3(|i, j| self.finer(k, i, j).is_some()))
            .sum()
    }

    fn active(&self) -> f64 {
        let mut each = vec![1.0; self.sheets.len()];
        let (mut moving, mut all) = (0.0, 0.0);
        for (k, sheet) in self.sheets.iter().enumerate() {
            for &c in &sheet.children {
                each[c] = each[k] * self.sheets[c].steps_in_parent() as f64;
            }
            moving += each[k] * sheet.window.cells() as f64;
            all += each[k] * sheet.grid().len() as f64;
        }
        moving / all
    }
}
