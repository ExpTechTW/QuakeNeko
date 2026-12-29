//! One step over a grid: both sweeps, the local forces and the record of
//! extremes in a single pass through the memory.
//!
//! The grid is cut into bands of rows. A band first gets copies of the rows
//! around it, so every band can write in place while the others work. Inside a
//! band the rows go through the first sweep one after another; the second sweep
//! follows two rows behind on what is still in the cache. A thread that did the
//! band before goes on with what it has of the rows between them. Every value
//! depends on the state before the step alone, whatever the number of threads.

use std::ops::Range;

use rayon::prelude::*;

use super::lanes::{LANES, Rows, highest};
use super::offset::Offset;
use super::scheme::{Cells, FLUXES, G, JUMPS, Metric, Scheme, Sweeps, derive};
use super::sheet::{Beyond, EDGE, REACH, Sheet, settle};
use super::source::{Force, Moment, apply, record};
use crate::solver::runs::in_runs;

/// Rows of a band. A thread does many of them one after the other.
const BAND: usize = 12;
/// Fewer cells than this are not worth waking other threads for.
const SERIAL_CELLS: usize = 16_384;

/// Which way is swept first. Turning it around in every step makes two steps
/// together accurate to the second order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    EastFirst,
    NorthFirst,
}

/// What a step needs to know.
#[derive(Clone, Copy, Debug)]
pub struct Step {
    pub order: Order,
    pub dt: f64,
    /// Time at the end of the step.
    pub time: f64,
    pub manning: f64,
    pub threshold: f32,
}

/// Which component of the state runs along the sweep.
#[derive(Clone, Copy)]
enum Along {
    East,
    North,
}

/// A row of the state with its depths and velocities, as a sweep sees it.
#[inline(always)]
fn cells<'a>(
    along: Along,
    from: usize,
    [w, x, y]: [&'a [f32]; 3],
    [h, east, north]: [&'a [f32]; 3],
    depth: &'a [f32],
) -> Cells<'a> {
    let (q, t, u, v) = match along {
        Along::East => (x, y, east, north),
        Along::North => (y, x, north, east),
    };
    let all = Cells {
        depth,
        w,
        q,
        t,
        h,
        u,
        v,
    };
    all.skip(from)
}

/// A row on its way through the sweep to the north.
struct Passing {
    state: Rows<3>,
    derived: Rows<3>,
}

/// Room for the rows a band works on in two sweeps.
pub struct Scratch {
    /// The last four rows, the newest last.
    rows: [Passing; 4],
    jumps: [Rows<JUMPS>; 3],
    fluxes: [Rows<FLUXES>; 2],
    line: Line,
    first: Rows<3>,
    second: Rows<3>,
    keep: Keep,
}

/// Room for the end of a step over a row.
pub struct Keep {
    /// The new state.
    pub last: Rows<3>,
    so_far: Rows<4>,
    records: Rows<5>,
    /// 0 but for the time that a row with an offset is recorded.
    offset: Vec<f32>,
}

impl Keep {
    pub fn new(length: usize) -> Self {
        Self {
            last: Rows::new(length),
            so_far: Rows::new(length),
            records: Rows::new(length),
            offset: vec![0.0; length],
        }
    }
}

/// Room for the sweep to the east.
struct Line {
    derived: Rows<3>,
    jumps: Rows<JUMPS>,
    fluxes: Rows<FLUXES>,
    edge: Rows<3>,
}

impl Room for Scratch {
    fn new(stride: usize) -> Self {
        let length = stride + LANES;
        Self {
            rows: std::array::from_fn(|_| Passing {
                state: Rows::new(length),
                derived: Rows::new(length),
            }),
            jumps: std::array::from_fn(|_| Rows::new(length)),
            fluxes: std::array::from_fn(|_| Rows::new(length)),
            line: Line {
                derived: Rows::new(length),
                jumps: Rows::new(length),
                fluxes: Rows::new(length),
                edge: Rows::new(LANES),
            },
            first: Rows::new(length),
            second: Rows::new(length),
            keep: Keep::new(length),
        }
    }
}

/// What a thread needs to work on a band of rows with `stride` columns.
pub trait Room: Send + 'static {
    fn new(stride: usize) -> Self;
}

/// What the steps of a grid work in, kept from one to the next.
pub struct Scratches<R> {
    desks: Vec<Desk<R>>,
    /// See [`Band::around`].
    around: Vec<f32>,
}

/// The place of one thread.
struct Desk<R> {
    room: R,
    /// First row and columns of the band it did last.
    last: (usize, usize, usize),
    /// The fastest signal in its bands.
    pace: f64,
}

impl<R> Default for Scratches<R> {
    fn default() -> Self {
        Self {
            desks: Vec::new(),
            around: Vec::new(),
        }
    }
}

/// What all bands of a step share.
pub struct Common<'a> {
    pub sheet: Fixed<'a>,
    pub step: Step,
    /// What the sponge leaves, by column of the memory; empty without one.
    sponge: Vec<f32>,
}

/// The parts of a sheet that a step reads only.
pub struct Fixed<'a> {
    depth: &'a [f32],
    pub runs: &'a [Vec<(usize, bool)>],
    pub rows: &'a [super::sheet::RowMetric],
    offset: &'a Offset,
    earliest: &'a [f32],
    /// The first and the last column, and row, if waves leave there.
    open: [Option<[usize; 2]>; 2],
    /// Number of columns, and of rows, if the grid ends there and no other one goes on.
    pub cells: [Option<usize>; 2],
    pub per_dy: f64,
    pub stride: usize,
}

impl Common<'_> {
    pub fn depth(&self, r: usize) -> &[f32] {
        &self.sheet.depth[r * self.sheet.stride..(r + 1) * self.sheet.stride]
    }

    pub fn force(&self, r: usize) -> Force<'_> {
        let (row, dt) = (&self.sheet.rows[r], self.step.dt);
        let (sin, cos) = (row.coriolis * dt).sin_cos();
        Force {
            turn: (cos as f32, sin as f32),
            friction: G * (self.step.manning.powi(2) * dt) as f32,
            sponge: (!self.sponge.is_empty())
                .then(|| (&self.sponge[..], (-row.sponge * dt).exp() as f32)),
        }
    }
}

/// The parts of columns `from..to` that lie in one run each: first column, number
/// of columns, and whether the water is deep. A kernel may write some places too
/// many, so they have to be worked on in this order.
pub fn parts(
    runs: &[(usize, bool)],
    from: usize,
    to: usize,
) -> impl Iterator<Item = (usize, usize, bool)> {
    let mut start = from;
    runs.iter().filter_map(move |&(end, deep)| {
        let end = end.min(to);
        let part = (start < end).then(|| (start, end - start, deep));
        start = start.max(end);
        part
    })
}

/// Sweeps one row to the east: columns `from..to` of `out` from `from - EDGE..to +
/// EDGE` of `state`.
fn sweep_east<S: Sweeps>(
    common: &Common,
    r: usize,
    (from, to): (usize, usize),
    state: [&[f32]; 3],
    line: &mut Line,
    out: &mut Rows<3>,
) {
    let nu = (common.step.dt * common.sheet.rows[r].per_dx) as f32;
    let (depth, runs) = (common.depth(r), &common.sheet.runs[r]);
    let first = from - EDGE;
    derive::<S>(
        to - from + 2 * EDGE,
        state.map(|v| &v[first..]),
        &depth[first..],
        line.derived.tail_mut(first),
    );
    let derived = line.derived.tail(0);
    let at = |c: usize| cells(Along::East, c, state, derived, depth);
    // An interface has the column of the cell to its left.
    for (c, n, deep) in parts(runs, first, to + 1) {
        S::jumps(n, deep, at(c), at(c + 1), line.jumps.tail_mut(c));
    }
    for (c, n, deep) in parts(runs, from - 1, to) {
        let jumps = [c - 1, c, c + 1].map(|c| line.jumps.tail(c));
        S::fluxes(
            n,
            deep,
            nu,
            jumps,
            at(c),
            at(c + 1),
            line.fluxes.tail_mut(c),
        );
    }
    let metric = |lean| Metric {
        nu,
        before: 1.0,
        after: 1.0,
        lean,
    };
    let fluxes = &line.fluxes;
    let update = |c: usize, n: usize, deep: bool, lean: f32, out: [&mut [f32]; 3]| {
        let around = [c - 1, c, c + 1].map(at);
        let (before, after) = (fluxes.tail(c - 1), fluxes.tail(c));
        S::update(n, deep, metric(lean), around, before, after, out);
    };
    for (c, n, deep) in parts(runs, from, to) {
        update(c, n, deep, 0.0, out.tail_mut(c));
    }
    let edges = common.sheet.open[0].filter(|_| S::EDGES);
    for c in edges
        .into_iter()
        .flatten()
        .filter(|c| (from..to).contains(c))
    {
        update(c, 1, false, 1.0, line.edge.tail_mut(0));
        for (row, one) in out.tail_mut(c).into_iter().zip(line.edge.tail(0)) {
            row[0] = one[0];
        }
    }
}

/// The part of a grid that one thread steps.
pub struct Band<'a> {
    /// The row two below the first one, counted in the memory.
    pub below: usize,
    pub rows: usize,
    /// Columns that are stepped.
    pub from: usize,
    pub to: usize,
    nx: usize,
    pub state: [&'a mut [f32]; 3],
    /// Copies of the two rows below and the two above, for w, x and y.
    around: &'a [f32],
    pub active: &'a mut [(usize, usize)],
    extremes: [&'a mut [f32]; 4],
    /// Whether the room still has what the band before this one left there.
    goes_on: bool,
}

impl Band<'_> {
    /// The rows that are still to come, counted from `below`.
    pub fn ahead(&self) -> Range<usize> {
        let done = if self.goes_on { 2 * EDGE } else { 0 };
        done..self.rows + 2 * EDGE
    }

    /// Steps the band and returns the fastest signal in it, in units of the Courant
    /// number per second.
    fn sweep<S: Sweeps>(&mut self, common: &Common, s: &mut Scratch) -> f64 {
        let step = common.step;
        let nu = (step.dt * common.sheet.per_dy) as f32;
        let east_first = step.order == Order::EastFirst;
        // Sweeping north first has to serve the cells beside the range too.
        let (from, to) = match step.order {
            Order::EastFirst => (self.from, self.to),
            Order::NorthFirst => (self.from - EDGE, self.to + EDGE),
        };
        let n = to - from;
        let mut pace = 0.0f64;
        for k in self.ahead() {
            let r = self.below + k;
            s.rows.rotate_left(1);
            let [.., newest] = &mut s.rows;
            let old = self.before(k, common.sheet.stride);
            if east_first {
                sweep_east::<S>(common, r, (from, to), old, &mut s.line, &mut newest.state);
            } else {
                for (row, old) in newest.state.tail_mut(0).into_iter().zip(old) {
                    row[from..to].copy_from_slice(&old[from..to]);
                }
            }
            derive::<S>(
                n,
                newest.state.tail(from),
                &common.depth(r)[from..],
                newest.derived.tail_mut(from),
            );
            let row = |back: usize, c: usize| {
                let passing = &s.rows[3 - back];
                let (state, derived) = (passing.state.tail(0), passing.derived.tail(0));
                cells(Along::North, c, state, derived, common.depth(r - back))
            };
            // An interface has the row of the cell to its south.
            let runs = |back: usize| parts(&common.sheet.runs[r - back], from, to);
            if k >= 1 {
                s.jumps.rotate_left(1);
                for (c, n, deep) in runs(1) {
                    S::jumps(n, deep, row(1, c), row(0, c), s.jumps[2].tail_mut(c));
                }
            }
            if k >= 3 {
                s.fluxes.rotate_left(1);
                for (c, n, deep) in runs(2) {
                    let jumps = [0, 1, 2].map(|i| s.jumps[i].tail(c));
                    let out = s.fluxes[1].tail_mut(c);
                    S::fluxes(n, deep, nu, jumps, row(2, c), row(1, c), out);
                }
            }
            if k >= 4 {
                let r = r - 2;
                let metric = Metric {
                    nu,
                    before: common.sheet.rows[r].south,
                    after: common.sheet.rows[r].north,
                    lean: f32::from(u8::from(
                        common.sheet.open[1].is_some_and(|rows| rows.contains(&r)),
                    )),
                };
                for (c, n, deep) in runs(2) {
                    let around = [row(3, c), row(2, c), row(1, c)];
                    let (before, after) = (s.fluxes[0].tail(c), s.fluxes[1].tail(c));
                    let [w, x, y] = s.first.tail_mut(c);
                    S::update(n, deep, metric, around, before, after, [w, y, x]);
                }
                let swept = if east_first {
                    &s.first
                } else {
                    let range = (self.from, self.to);
                    let state = s.first.tail(0);
                    sweep_east::<S>(common, r, range, state, &mut s.line, &mut s.second);
                    &s.second
                };
                // Last in both orders: water too thin to move must not keep a
                // current, and thin water none that friction has not seen.
                apply::<S>(
                    self.to - self.from,
                    self.from,
                    common.force(r),
                    swept.tail(self.from),
                    &common.depth(r)[self.from..],
                    s.keep.last.tail_mut(self.from),
                );
                pace = pace.max(self.store::<S>(k - 4, r, common, &mut s.keep));
            }
        }
        pace
    }

    /// The state before the step in the row `k` rows above `below`.
    pub fn before(&self, k: usize, stride: usize) -> [&[f32]; 3] {
        let part = |i: usize| i * stride..(i + 1) * stride;
        if k < EDGE {
            std::array::from_fn(|v| &self.around[part(4 * v + k)])
        } else if k < EDGE + self.rows {
            std::array::from_fn(|v| &self.state[v][part(k - EDGE)])
        } else {
            std::array::from_fn(|v| &self.around[part(4 * v + k - self.rows)])
        }
    }

    /// Writes `s.last` to row `j` of the band, which is row `r` of the memory, and
    /// keeps its extremes.
    pub fn store<S: Scheme>(&mut self, j: usize, r: usize, common: &Common, s: &mut Keep) -> f64 {
        let (from, to, n) = (self.from, self.to, self.to - self.from);
        let stride = common.sheet.stride;
        let mut row = self
            .state
            .each_mut()
            .map(|v| &mut v[j * stride..(j + 1) * stride]);
        for (to_row, new) in row.iter_mut().zip(s.last.tail(0)) {
            to_row[from..to].copy_from_slice(&new[from..to]);
        }
        self.active[j] = settle(&mut row, from, to);

        let kept = j * self.nx + from - EDGE..j * self.nx + to - EDGE;
        for (copy, kept_values) in s.so_far.tail_mut(0).into_iter().zip(&self.extremes) {
            copy[..n].copy_from_slice(&kept_values[kept.clone()]);
        }
        let (first, offset) = common.sheet.offset.row(r - EDGE);
        let columns = first + EDGE..first + EDGE + offset.len();
        s.offset[columns.clone()].copy_from_slice(offset);
        record::<S>(
            n,
            Moment {
                time: common.step.time as f32,
                threshold: common.step.threshold,
            },
            row.each_ref().map(|v| &v[from..]),
            &common.depth(r)[from..],
            s.so_far.tail(0),
            [
                &s.offset[from..],
                &common.sheet.earliest[r * stride + from..],
            ],
            s.records.tail_mut(0),
        );
        s.offset[columns].fill(0.0);
        let [records @ .., signal] = s.records.tail(0);
        for (kept_values, new) in self.extremes.iter_mut().zip(records) {
            kept_values[kept.clone()].copy_from_slice(&new[..n]);
        }
        let per_cell = S::cells(common.sheet.rows[r].per_dx, common.sheet.per_dy);
        f64::from(highest(&signal[..n])) * per_cell
    }
}

impl Sheet {
    /// Steps the grid by a sweep in each direction. The cells beyond the edges must be
    /// filled. Returns how many cells were worked on.
    pub fn sweep<S: Sweeps>(&mut self, scratches: &mut Scratches<Scratch>, step: Step) -> usize {
        self.over_bands(scratches, step, |band, common, s| {
            band.sweep::<S>(common, s)
        })
    }

    /// Lets `work` do every band where water moves. It returns the fastest signal in the
    /// band.
    pub fn over_bands<R: Room>(
        &mut self,
        scratches: &mut Scratches<R>,
        step: Step,
        work: impl Fn(&mut Band, &Common, &mut R) -> f64 + Sync,
    ) -> usize {
        let (nx, ny, stride) = (self.grid.nx, self.grid.ny, self.stride);
        let ranges: Vec<_> = (0..ny).step_by(BAND).map(|j| self.reach(j)).collect();
        let Scratches { desks, around } = scratches;
        around.resize(12 * stride * ranges.len(), 0.0);
        let copies = around.par_chunks_exact_mut(12 * stride).zip(&ranges);
        let copy = |(k, (copy, range)): (usize, (&mut [f32], &(usize, usize)))| {
            if range.0 < range.1 {
                self.copy_around(k * BAND, copy);
            }
        };
        copies.enumerate().with_min_len(4).for_each(copy);
        let column = |c: usize| self.sponge[c.clamp(EDGE, EDGE + nx - 1) - EDGE];
        let outer = self.parent.is_none();
        let open = |beyond: Beyond, n: usize| {
            (outer && beyond == Beyond::Open).then_some([EDGE, EDGE + n - 1])
        };
        let ends = |beyond: Beyond, n: usize| (outer && beyond != Beyond::Joined).then_some(n);
        let common = Common {
            sponge: if self.sponge.is_empty() {
                Vec::new()
            } else {
                (0..stride)
                    .map(|c| (-column(c) * step.dt).exp() as f32)
                    .collect()
            },
            sheet: Fixed {
                depth: &self.depth,
                runs: &self.runs,
                rows: &self.rows,
                offset: &self.offset,
                earliest: &self.earliest,
                open: [open(self.beyond[0], nx), open(self.beyond[1], ny)],
                cells: [ends(self.beyond[0], nx), ends(self.beyond[1], ny)],
                per_dy: self.per_dy,
                stride,
            },
            step,
        };

        let inner = EDGE * stride..(EDGE + ny) * stride;
        let mut state = self
            .state
            .each_mut()
            .map(|v| v[inner.clone()].chunks_mut(BAND * stride));
        let e = &mut self.extremes;
        let mut extremes = [
            &mut e.max_eta,
            &mut e.min_eta,
            &mut e.arrival_s,
            &mut e.max_speed,
        ]
        .map(|v| v.chunks_mut(BAND * nx));
        let active = self.active[EDGE..EDGE + ny].chunks_mut(BAND);
        let bands: Vec<Band> = active
            .zip(ranges)
            .zip(around.chunks_exact(12 * stride))
            .enumerate()
            .map(|(k, ((active, (from, to)), around))| Band {
                below: k * BAND,
                rows: active.len(),
                from,
                to,
                nx,
                state: state
                    .each_mut()
                    .map(|v| v.next().expect("one part for each band")),
                around,
                active,
                extremes: extremes
                    .each_mut()
                    .map(|v| v.next().expect("one part for each band")),
                goes_on: false,
            })
            .filter(|band| band.from < band.to)
            .collect();
        let worked = bands.iter().map(|b| b.rows * (b.to - b.from)).sum();
        let threads = if worked < SERIAL_CELLS {
            1
        } else {
            rayon::current_num_threads().min(bands.len().div_ceil(2))
        };
        while desks.len() < threads {
            desks.push(Desk {
                room: R::new(stride),
                last: (0, 0, 0),
                pace: 0.0,
            });
        }
        let desks = &mut desks[..threads];
        in_runs(bands, desks, |mut band, desk, next| {
            let (below, from, to) = desk.last;
            band.goes_on = next && band.below == below + BAND && from <= band.from && band.to <= to;
            desk.last = (band.below, band.from, band.to);
            desk.pace = desk.pace.max(work(&mut band, &common, &mut desk.room));
        });
        let paces = desks.iter_mut().map(|d| std::mem::take(&mut d.pace));
        self.pace = paces.fold(self.still_pace, f64::max);
        worked
    }

    /// Columns that can change in the band from row `j` on.
    fn reach(&self, j: usize) -> (usize, usize) {
        let near = &self.active[j..(j + BAND).min(self.grid.ny) + 2 * EDGE];
        let moving = near.iter().filter(|(a, b)| a < b);
        let from = moving.clone().map(|r| r.0).min().unwrap_or(usize::MAX);
        let to = moving.map(|r| r.1).max().unwrap_or(0);
        (
            from.saturating_sub(REACH).max(EDGE),
            (to + REACH).min(EDGE + self.grid.nx),
        )
    }

    /// Copies the rows around the band from row `j` on.
    fn copy_around(&self, j: usize, copy: &mut [f32]) {
        let end = (j + BAND).min(self.grid.ny) + EDGE;
        let mut copy = copy.chunks_exact_mut(self.stride);
        for values in &self.state {
            let rows =
                [j, j + 1, end, end + 1].map(|r| &values[r * self.stride..(r + 1) * self.stride]);
            for (row, copy) in rows.into_iter().zip(copy.by_ref()) {
                copy.copy_from_slice(row);
            }
        }
    }
}
