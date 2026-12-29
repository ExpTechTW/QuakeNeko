//! A step in two stages with both directions at once: first the water with the
//! discharges, then the discharges with the surface that this has left.
//!
//! Each stage is a pass over the bands of the grid (see [`band`](super::band)) that
//! looks at two cells on every side.

use super::band::{Band, Common, Keep, Room, Scratches, Step, parts};
use super::hysea::{HySea, Sides, Way, fill, flow, look, pass, push};
use super::lanes::{LANES, Rows};
use super::sheet::{EDGE, Sheet};
use super::source::{Force, apply};

/// Fills the cells beyond the edges for the second stage.
pub type Refill<'a> = &'a dyn Fn(&mut Sheet);

/// Room for the rows a band works on.
pub struct Rooms {
    /// The last four rows, the newest last: w, x, y and what [`look`] makes of them.
    rows: [Rows<7>; 4],
    /// What passes the eastern sides of a row, and the northern sides of two rows.
    east: Rows<3>,
    north: [Rows<3>; 2],
    /// The same for a single interface.
    one: Rows<3>,
    new: Rows<3>,
    keep: Keep,
}

impl Room for Rooms {
    fn new(stride: usize) -> Self {
        let length = stride + LANES;
        Self {
            rows: std::array::from_fn(|_| Rows::new(length)),
            east: Rows::new(length),
            north: std::array::from_fn(|_| Rows::new(length)),
            one: Rows::new(length),
            new: Rows::new(length),
            keep: Keep::new(length),
        }
    }
}

/// What a stage computes at an interface.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Water,
    Currents,
}

/// The two numbers of an interface in a row of the memory: the first or the second
/// next to the edge of `cells` cells.
fn at_edge(cells: Option<usize>, k: usize) -> bool {
    cells.is_some_and(|n| k <= EDGE || k + 2 >= EDGE + n)
}

pub fn step_in_two(
    sheet: &mut Sheet,
    scratches: &Scratches<Rooms>,
    step: Step,
    refill: Refill,
) -> usize {
    sheet.over_bands(scratches, step, |band, common, s| {
        band.stage(Stage::Water, common, s)
    });
    refill(sheet);
    sheet.over_bands(scratches, step, |band, common, s| {
        band.stage(Stage::Currents, common, s)
    })
}

/// `n` interfaces between the cells of four rows of cells `m`, `l`, `r` and `p`, each as
/// (w, x, y, eta, h, u, v).
fn interfaces(
    stage: Stage,
    n: usize,
    deep: bool,
    way: Way,
    north: bool,
    [m, l, r, p]: [[&[f32]; 7]; 4],
    out: [&mut [f32]; 3],
) {
    let [_, xl, yl, el, hl, ul, vl] = l;
    let [_, xr, yr, er, hr, ur, vr] = r;
    let [.., em, hm, um, vm] = m;
    let [.., ep, hp, up, vp] = p;
    // Along and across the way.
    let ((ql, tl, ul, vl), (qr, tr, ur, vr), vm, vp) = if north {
        ((yl, xl, vl, ul), (yr, xr, vr, ur), um, up)
    } else {
        ((xl, yl, ul, vl), (xr, yr, ur, vr), vm, vp)
    };
    let [a, b, c] = out;
    if stage == Stage::Water {
        let kernel = if deep { flow::<true> } else { flow::<false> };
        kernel(n, way, em, hm, el, hl, ql, ul, er, hr, qr, ur, ep, hp, a);
    } else {
        let kernel = if deep { push::<true> } else { push::<false> };
        kernel(
            n, way, em, hm, vm, el, hl, ql, tl, ul, vl, er, hr, qr, tr, ur, vr, ep, hp, vp, a, b, c,
        );
    }
}

impl Band<'_> {
    /// Returns the fastest signal in the band after the second stage, in units of the
    /// Courant number per second.
    fn stage(&mut self, stage: Stage, common: &Common, s: &mut Rooms) -> f64 {
        let sheet = &common.sheet;
        let (from, to, n) = (self.from, self.to, self.to - self.from);
        let nu_north = (common.step.dt * sheet.per_dy) as f32;
        let mut pace = 0.0f64;
        for k in 0..self.rows + 2 * EDGE {
            let r = self.below + k;
            s.rows.rotate_left(1);
            {
                let [w, x, y, eta, h, u, v] = s.rows[3].tail_mut(0);
                let old = self.before(k, sheet.stride);
                let part = from - EDGE..to + EDGE;
                for (row, old) in [&mut *w, &mut *x, &mut *y].into_iter().zip(old) {
                    row[part.clone()].copy_from_slice(&old[part.clone()]);
                }
                let c = part.start;
                let [w, x, y] = [w, x, y].map(|row| &row[c..]);
                let depth = &common.depth(r)[c..];
                look(
                    n + 2 * EDGE,
                    w,
                    x,
                    y,
                    depth,
                    &mut eta[c..],
                    &mut h[c..],
                    &mut u[c..],
                    &mut v[c..],
                );
            }
            if k < 3 {
                continue;
            }
            // Water passes from the row `r - 2` to the row `r - 1`.
            let r = r - 2;
            let row = sheet.rows[r];
            let widest = row.south.max(row.north).max(sheet.rows[r + 1].south);
            s.north.rotate_left(1);
            let north = Way {
                nu: nu_north,
                quarter: 0.25 / (nu_north * widest),
                edge: at_edge(sheet.cells[1], r),
            };
            for (c, n, deep) in parts(&sheet.runs[r], from, to) {
                let cells = [0, 1, 2, 3].map(|i| s.rows[i].tail(c));
                let out = s.north[1].tail_mut(c);
                interfaces(stage, n, deep && !north.edge, north, true, cells, out);
            }
            if k < 4 {
                continue;
            }
            let nu_east = (common.step.dt * row.per_dx) as f32;
            let east = |edge: bool| Way {
                nu: nu_east,
                quarter: 0.25 / nu_east,
                edge,
            };
            let beside = |c: usize| [c - 1, c, c + 1, c + 2].map(|c| s.rows[1].tail(c));
            for (c, n, deep) in parts(&sheet.runs[r], from - 1, to) {
                let out = s.east.tail_mut(c);
                interfaces(stage, n, deep, east(false), false, beside(c), out);
            }
            for c in (from - 1..to).filter(|&c| at_edge(sheet.cells[0], c)) {
                let out = s.one.tail_mut(0);
                interfaces(stage, 1, false, east(true), false, beside(c), out);
                for (row, one) in s.east.tail_mut(c).into_iter().zip(s.one.tail(0)) {
                    row[0] = one[0];
                }
            }
            let sides = Sides {
                east: nu_east,
                north: nu_north,
                before: row.south,
                after: row.north,
            };
            let [w, x, y, _, h, u, v] = s.rows[1].tail(from);
            let (west, east) = (s.east.tail(from - 1), s.east.tail(from));
            let (south, north) = (s.north[0].tail(from), s.north[1].tail(from));
            let depth = &common.depth(r)[from..];
            let j = k - 4;
            if stage == Stage::Water {
                let [new, ..] = s.new.tail_mut(from);
                fill(
                    n, sides, depth, w, west[0], east[0], south[0], north[0], new,
                );
                let at = j * sheet.stride + from;
                self.state[0][at..at + n].copy_from_slice(&new[..n]);
                self.active[j] = (from, to);
            } else {
                let friction = common.force(r).friction;
                let ([_, take_w, across_w], [give_e, _, across_e]) = (west, east);
                let ([_, take_s, across_s], [give_n, _, across_n]) = (south, north);
                let [_, x1, y1] = s.new.tail_mut(from);
                pass(
                    n, sides, friction, h, u, v, x, y, take_w, across_w, give_e, across_e, take_s,
                    across_s, give_n, across_n, x1, y1,
                );
                let [_, x1, y1] = s.new.tail(from);
                let out = s.keep.last.tail_mut(from);
                let force = Force {
                    friction: 0.0,
                    ..common.force(r)
                };
                apply::<HySea>(n, from, force, [w, x1, y1], depth, out);
                pace = pace.max(self.store::<HySea>(j, r, common, &mut s.keep));
            }
        }
        pace
    }
}
