//! Solvers of the shallow-water equations with the state of a cell in one place.
//!
//! One frame serves three schemes. [`most`] and [`geoclaw`] sweep along the rows and
//! the columns in turn ([`band`]); [`hysea`] takes both directions at once, in two
//! stages ([`stages`]). The frame holds the state ([`sheet`]), adds friction and the
//! Earth's rotation ([`source`]) and joins nested grids ([`nest`]).
//!
//! On the sphere the lengths of the cells and of their sides follow the latitude,
//! and the flow turns with 2Ω sin φ. The terms u·v·tan φ/R of the momentum are left
//! out: they are 10⁻⁵ of the others at most.

mod band;
mod geoclaw;
mod hysea;
mod lanes;
mod most;
mod nest;
mod offset;
mod scheme;
mod sheet;
mod source;
mod stages;
#[cfg(test)]
mod tests;

use std::marker::PhantomData;

use self::band::{Order, Scratches, Step};
use self::nest::Moment;
use self::nest::{Nest, Place};
use self::scheme::Scheme;
pub use self::sheet::SPONGE_CELLS;
use self::sheet::{EDGE, Sheet};
use super::{Extremes, Level, Motion, Options, Solver};
use crate::grid::{Field, Grid};
use crate::{Error, ModelId};

/// Starts one of the models of this family.
pub(super) fn start(
    model: ModelId,
    levels: Vec<Level>,
    motions: Vec<Motion>,
    options: &Options,
) -> Result<Box<dyn Solver>, Error> {
    Ok(match model {
        ModelId::Most => Box::new(Split::<most::Most>::new(levels, motions, options)?),
        ModelId::HySea => Box::new(Split::<hysea::HySea>::new(levels, motions, options)?),
        _ => Box::new(Split::<geoclaw::GeoClaw>::new(levels, motions, options)?),
    })
}

struct Split<S: Scheme> {
    sheets: Vec<Sheet>,
    /// The link of every grid but the first to the grid around it.
    nests: Vec<Option<Nest>>,
    /// Least number of steps of every grid in one step of its parent.
    parts: Vec<usize>,
    /// Steps of every grid so far, for the order of the sweeps.
    turns: Vec<usize>,
    motions: Vec<Motion>,
    /// Share of every motion that every grid has had.
    moved: Vec<Vec<f64>>,
    options: Options,
    step_s: f64,
    steps: usize,
    courant: f64,
    /// Cells worked on in the last step, and cells there were to work on.
    work: (usize, usize),
    scratches: Vec<Scratches<S::Room>>,
    scheme: PhantomData<S>,
}

impl<S: Scheme> Split<S> {
    fn new(mut levels: Vec<Level>, motions: Vec<Motion>, options: &Options) -> Result<Self, Error> {
        check(&levels, &motions, options)?;
        let places = levels
            .iter()
            .map(|l| {
                l.parent
                    .map(|p| Place::new(&levels[p].depth.grid, &l.depth.grid))
                    .transpose()
            })
            .collect::<Result<Vec<_>, _>>()?;
        for (k, level) in levels.iter().enumerate() {
            let beside = |c: &usize| levels[*c].parent == level.parent;
            for (a, b) in (0..k)
                .filter(beside)
                .filter_map(|c| places[c].zip(places[k]))
            {
                if !a.apart(&b) {
                    let why = "two inner grids are too close to each other";
                    return Err(Error::Input("grids", why.into()));
                }
            }
        }
        // From the finest on, so that every grid hands on what it was given.
        for k in (1..levels.len()).rev() {
            let (before, after) = levels.split_at_mut(k);
            if let Some((parent, place)) = after[0].parent.zip(places[k]) {
                place.agree(&mut before[parent], &after[0]);
            }
        }
        let sheets: Vec<Sheet> = levels
            .iter()
            .enumerate()
            .map(|(k, l)| Sheet::new(l, motions.iter().map(|m| &m.uplift[k]), options, S::cells))
            .collect();
        let nests: Vec<Option<Nest>> = sheets
            .iter()
            .zip(&places)
            .map(|(sheet, place)| {
                let (parent, place) = sheet.parent.zip(*place)?;
                Some(Nest::new::<S>(place, &sheets[parent], sheet))
            })
            .collect();
        let courant = options.courant.min(S::MOST_COURANT);
        let pace = sheets[0].still_pace.max(f64::MIN_POSITIVE);
        let step_s = match options.step_s {
            Some(step) if step * pace > S::MOST_COURANT => {
                return Err(Error::Input(
                    "step_s",
                    format!("{step} s is longer than {:.3} s", S::MOST_COURANT / pace),
                ));
            }
            Some(step) => step,
            None => (courant / pace).min(3600.0),
        };
        let mut lengths = vec![step_s; sheets.len()];
        let mut parts = vec![1; sheets.len()];
        for k in 1..sheets.len() {
            let whole = lengths[sheets[k].parent.unwrap_or(0)];
            parts[k] = whole_parts(whole * sheets[k].still_pace / courant);
            lengths[k] = whole / parts[k] as f64;
        }
        Ok(Self {
            nests,
            parts,
            turns: vec![0; sheets.len()],
            moved: vec![vec![0.0; motions.len()]; sheets.len()],
            motions,
            options: *options,
            step_s,
            steps: 0,
            courant: 0.0,
            work: (0, 1),
            scratches: sheets.iter().map(|_| Scratches::default()).collect(),
            sheets,
            scheme: PhantomData,
        })
    }

    /// Volume of water above the still water level in grid `k` where no finer grid
    /// lies over it, m³. An outer cell under a coast has a surface, but not its share
    /// of land.
    fn volume_of(&self, k: usize) -> f64 {
        let over: Vec<Place> = (k + 1..self.sheets.len())
            .filter(|&c| self.sheets[c].parent == Some(k))
            .filter_map(|c| Some(self.nests[c].as_ref()?.place))
            .collect();
        self.sheets[k].volume_m3(|i, j| over.iter().any(|p| p.covers(i, j)))
    }

    /// Takes grid `k` and those inside it from `t0` to `t1`.
    ///
    /// The Courant number that is asked for holds for still water. Currents and the
    /// height of the wave add to it, by 0.4 % for a wave of 1 m in 20 m of water, and
    /// only beyond the limit of the scheme is a step cut in two: a limit at the asked
    /// number would double the work for the first centimetre of a wave.
    fn go(&mut self, k: usize, t0: f64, t1: f64) {
        let whole = t1 - t0;
        let parts = self.parts[k].max(whole_parts(whole * self.sheets[k].pace / S::MOST_COURANT));
        let dt = whole / parts as f64;
        let inside: Vec<usize> = (k + 1..self.sheets.len())
            .filter(|&c| self.sheets[c].parent == Some(k))
            .collect();
        for part in 0..parts {
            let start = t0 + whole * part as f64 / parts as f64;
            let end = t0 + whole * (part + 1) as f64 / parts as f64;
            self.shake(k, end);
            let now = Moment::new::<S>(part, parts);
            close(&mut self.sheets[k], self.nests[k].as_ref(), now);
            for &c in &inside {
                let nest = self.nests[c].as_mut().expect("an inner grid has a link");
                nest.look(&self.sheets[k], 0);
            }
            let order = if self.turns[k].is_multiple_of(2) {
                Order::EastFirst
            } else {
                Order::NorthFirst
            };
            let step = Step {
                order,
                dt,
                time: end,
                manning: self.options.manning,
                threshold: self.options.arrival_m as f32,
            };
            self.courant = self.courant.max(dt * self.sheets[k].pace);
            let nest = self.nests[k].as_ref();
            let refill = |sheet: &mut Sheet| {
                let surface = (part + 1) as f32 / parts as f32;
                close(sheet, nest, Moment { surface, ..now });
            };
            self.work.0 += S::step(&mut self.sheets[k], &mut self.scratches[k], step, &refill);
            self.work.1 += self.sheets[k].grid.len();
            self.turns[k] += 1;
            for &c in &inside {
                let nest = self.nests[c].as_mut().expect("an inner grid has a link");
                nest.look(&self.sheets[k], 1);
                self.go(c, start, end);
                let (outer, inner) = self.sheets.split_at_mut(c);
                let nest = self.nests[c].as_ref().expect("an inner grid has a link");
                nest.give_back::<S>(&mut outer[k], &inner[0]);
            }
        }
    }

    /// Adds what the sea floor lifts in grid `k` until `time`.
    fn shake(&mut self, k: usize, time: f64) {
        for (motion, moved) in self.motions.iter().zip(&mut self.moved[k]) {
            let share = if motion.rise_s > 0.0 {
                ((time - motion.start_s) / motion.rise_s).clamp(0.0, 1.0)
            } else {
                f64::from(u8::from(time > motion.start_s))
            };
            if share > *moved {
                self.sheets[k].lift(&motion.uplift[k], (share - *moved) as f32);
                *moved = share;
            }
        }
    }
}

/// Fills the cells beyond the edges of a grid, from itself or from the one around it.
fn close(sheet: &mut Sheet, nest: Option<&Nest>, now: Moment) {
    match nest {
        None => sheet.close(),
        Some(nest) => nest.close(sheet, now),
    }
}

/// How many equal parts keep a Courant number below 1 when the whole has `number`.
fn whole_parts(number: f64) -> usize {
    ((number - 1e-6).ceil() as usize).max(1)
}

fn check(levels: &[Level], motions: &[Motion], options: &Options) -> Result<(), Error> {
    let bad = |what, why: &str| Err(Error::Input(what, why.into()));
    let Some(first) = levels.first() else {
        return bad("grids", "there is none");
    };
    if first.parent.is_some() || levels[1..].iter().any(|l| l.parent.is_none()) {
        return bad("grids", "only the first one has no grid around it");
    }
    for (k, level) in levels.iter().enumerate() {
        let n = level.depth.grid.len();
        if n == 0 || level.depth.data.len() != n || level.initial.data.len() != n {
            return bad("grids", "the fields do not have the size of the grid");
        }
        if level.parent.is_some_and(|p| p >= k) {
            return bad("grids", "a grid comes before the one around it");
        }
        let number = |v: &f32| v.is_finite();
        if !level.depth.data.iter().all(number) || !level.initial.data.iter().all(number) {
            return bad("depth", "a value is not a number");
        }
    }
    let fits = |m: &Motion| {
        m.uplift.len() == levels.len()
            && m.uplift
                .iter()
                .zip(levels)
                .all(|(u, l)| u.data.len() == l.depth.data.len())
    };
    if !motions.iter().all(fits) {
        return bad("motions", "the fields do not have the size of the grids");
    }
    if !(options.courant > 0.0 && options.courant <= 1.0) {
        return bad("courant", "it is not between 0 and 1");
    }
    if options.step_s.is_some_and(|s| !(s > 0.0 && s.is_finite())) {
        return bad("step_s", "it is not a positive number");
    }
    if !(options.manning >= 0.0 && options.manning.is_finite()) {
        return bad("manning", "it is not a number from 0 up");
    }
    Ok(())
}

impl<S: Scheme> Solver for Split<S> {
    fn step_s(&self) -> f64 {
        self.step_s
    }

    fn time_s(&self) -> f64 {
        self.steps as f64 * self.step_s
    }

    fn advance(&mut self, steps: usize) {
        for _ in 0..steps {
            let start = self.time_s();
            self.steps += 1;
            let end = self.time_s();
            self.work = (0, 0);
            self.go(0, start, end);
        }
    }

    fn grid(&self, level: usize) -> &Grid {
        &self.sheets[level].grid
    }

    fn levels(&self) -> usize {
        self.sheets.len()
    }

    fn surface(&self, level: usize) -> Field {
        self.sheets[level].surface()
    }

    fn eta(&self, level: usize, i: usize, j: usize) -> f32 {
        let sheet = &self.sheets[level];
        sheet.level_at((j + EDGE) * sheet.stride + i + EDGE)
    }

    fn extremes(&self, level: usize) -> &Extremes {
        &self.sheets[level].extremes
    }

    fn courant(&self) -> f64 {
        self.courant
    }

    fn volume_m3(&self) -> f64 {
        (0..self.sheets.len()).map(|k| self.volume_of(k)).sum()
    }

    fn active(&self) -> f64 {
        self.work.0 as f64 / self.work.1.max(1) as f64
    }
}
