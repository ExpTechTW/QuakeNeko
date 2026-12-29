//! Splitting along characteristics, after Titov & Synolakis (1995, 1998) and
//! Titov & González (1997).
//!
//! Along a sweep the equations are those of the invariants p = u + 2√(gh) and
//! q = u − 2√(gh), which travel at u ± √(gh), and of the velocity across, which
//! travels at u. Explicit differences of the second order step them, in the form
//! that averages the slopes to the left and to the right of a cell (equations 6
//! and 8 of the Cliffs manual, Tolkova 2018, arXiv:1410.0753). The scheme is not
//! conservative: neither volume nor momentum is kept exactly, and the speed of a
//! bore is not that of the exact solution.
//!
//! The shoreline lies between the last wet cell and the ground beyond, where the
//! level of that cell meets the slope. When the level is above the next ground,
//! that cell becomes wet with the velocity of its neighbour and at most the same
//! level.
//!
//! Three things are added to the published scheme. A cell fills no faster than the
//! water can run into it: here the level of the last wet cell decides alone, and a
//! plain would flood by one cell in every step. The differences turn one-sided along
//! each characteristic, the more the steeper the surface is for the depth, where the
//! depth changes by more than a factor of 4 to the next cell, and wholly beside dry
//! cells: the published differences are unstable where the depth changes abruptly
//! (section 4.3 there), and its remedy, to smooth the depths beforehand until no
//! neighbours differ by more than that factor, would give this model another sea bed
//! than the others.
//!
//! And the jump of the velocity between two cells counts with their mean depth
//! instead of the square of their mean speed √(gh). Then a steady current over a step
//! of the bed carries the same water on both sides. With the published mean the
//! water behind a shoal of 4 m in a sea of 200 m would run against the current over
//! it, and the shoal would swallow the sea for as long as nothing slows the current.
//!
//! Compared with the program of NOAA (MOST v2.5), term by term, these are the other
//! departures. With all of them undone the two agree within 0.05 % of the highest
//! wave in the deep sea and 1.1 % at a coast.
//!
//! * The change over a step is that of Cliffs, from both slopes at a cell. MOST takes
//!   one difference over two cells: up to 6 % rms at a coast.
//! * The sweeps change their order from step to step; MOST goes east first always.
//! * Friction and the Coriolis force are steps of their own, friction implicit. MOST
//!   has friction inside the sweeps and no Coriolis force.
//! * A wall is half a cell beyond the last wet cell, in MOST in that cell.
//! * A cell is dry below 1 mm, in MOST below 0.1 m, and the sea reaches to land in
//!   every depth. MOST takes water of less than a depth to be chosen for land.
//! * At an open edge the invariant that comes in stays what it was; MOST sets it to
//!   that of still water in every step.

use super::band::{Scratch, Scratches, Step};
use super::lanes::row;
use super::scheme::{Cells, DRY, FLUXES, G, JUMPS, Metric, Scheme, Sweeps};
use super::sheet::Sheet;
use super::stages::Refill;
use crate::model::{ModelId, most_courant};

pub struct Most;

/// Least distance from the last wet cell to the shoreline, in cells.
const NEAREST: f32 = 0.5;
/// Level of the water where there is none, m.
const NONE: f32 = -1e9;
/// Ratio of the depths of two neighbours up to which the centred differences hold:
/// that of √h may be 2, as in the program that prepares the depths for Cliffs.
const ABRUPT: f32 = 4.0;

/// How abrupt the depth changes at the cell in the middle: 0 up to a ratio of
/// [`ABRUPT`] to a neighbour, 1 at twice that, and more beyond. An even slope is not
/// abrupt, however steep: one-sided differences there would only wear the wave down.
#[inline(always)]
fn abrupt(hl: f32, h: f32, hr: f32) -> f32 {
    let ratio = |a: f32, b: f32| a.max(b) / a.min(b).max(DRY);
    (ratio(hl, h).max(ratio(h, hr)) / ABRUPT - 1.0).max(0.0)
}

row! {
/// λ·Δp − g·Δd, the same for q and for the velocity across, and the distance to
/// the shoreline as each side sees it, with a minus sign where there is one.
fn slopes(; zl wl hl ul vl zr wr hr ur vr -> out_p out_q out_across out_l out_r) {
    let raw = (wr - wl) + ((-zr).max(0.0) - (-zl).max(0.0));
    let (wet_l, wet_r) = (hl > 0.0, hr > 0.0);
    let (shore_r, shore_l) = (raw >= hr, -raw >= hl);
    // The depth a dry cell gets when its neighbour floods it.
    let hr1 = if wet_r { hr } else { (-raw).max(0.0) };
    let hl1 = if wet_l { hl } else { raw.max(0.0) };
    let both = wet_l && wet_r;
    let rise = if both { raw } else { 0.0 };
    let ur = if wet_r { ur } else { ul };
    let ul = if wet_l { ul } else { ur };
    let across = if both { vr - vl } else { 0.0 };

    let u = 0.5 * (ul + ur);
    let c = (0.5 * ((G * hl1).sqrt() + (G * hr1).sqrt())).max(DRY);
    let carried = u / c * G * (hr1 - hl1);
    let faster = ur - ul;
    // √(gh) of the mean depth, squared, over the mean of √(gh).
    let spread = if both { 0.5 * G * (hl + hr) / c } else { c };
    let gap_l = if shore_r {
        -(hl / (hl + raw - hr).max(DRY)).max(NEAREST)
    } else if shore_l {
        -1.0
    } else {
        1.0
    };
    let gap_r = if shore_l {
        -(hr / (hr - raw - hl).max(DRY)).max(NEAREST)
    } else if shore_r {
        -1.0
    } else {
        1.0
    };
    (
        (u + spread) * faster + carried + G * rise,
        (u - spread) * faster - carried + G * rise,
        u * across,
        gap_l,
        gap_r,
    )
}}

row! {
/// [`slopes`] where no shore is near. A cell nearer to one may read the distances.
fn deep_slopes(; wl hl ul vl wr hr ur vr -> out_p out_q out_across out_l out_r) {
    let u = 0.5 * (ul + ur);
    let c = 0.5 * ((G * hl).sqrt() + (G * hr).sqrt());
    let (rise, carried, faster) = (G * (wr - wl), u / c * G * (hr - hl), ur - ul);
    let spread = 0.5 * G * (hl + hr) / c;
    (
        (u + spread) * faster + carried + rise,
        (u - spread) * faster - carried + rise,
        u * (vr - vl),
        1.0,
        1.0,
    )
}}

row! {
/// The cell after the sweep.
fn step(m: Metric;
    z w h u v p0 q0 v0 gap0 p1 q1 v1 gap1 zl wl hl ul vl zr wr hr ur vr -> out_w out_u out_v
) {
    let Metric { nu, before: wb, after: wa, lean } = m;
    let c = (G * h).sqrt();
    // At the shoreline the depth is 0 and the rest as in the cell.
    let end = 2.0 * u * c;
    let (p0, q0, v0) = if gap0 < 0.0 { (end, -end, 0.0) } else { (p0, q0, v0) };
    let (p1, q1, v1) = if gap1 < 0.0 { (-end, end, 0.0) } else { (p1, q1, v1) };
    let (a, b) = (gap0.abs(), gap1.abs());
    // From 0, centred, to 1, one-sided.
    let ends = gap0 < 0.0 || gap1 < 0.0 || hl == 0.0 || hr == 0.0;
    let rise = ((wr - wl) + ((-zr).max(0.0) - (-zl).max(0.0))).abs();
    let steep = (2.0 * rise / h.max(DRY) + abrupt(hl, h, hr)).max(lean).min(1.0);
    let steep = if ends { 1.0 } else { steep };
    let per = nu / (a + b);
    let (per_a, per_b) = (nu / a, nu / b);
    let change = |speed: f32, g0: f32, g1: f32| {
        let side = steep * 1.0f32.copysign(speed);
        let rest = (1.0 - steep) * speed;
        per * (g1 * (rest * per_b + side) - g0 * (rest * per_a + side) - (g0 + g1))
    };
    let (dp, dq) = (change(u + c, p0, p1), change(u - c, q0, q1));
    let dc = 0.25 * (dp - dq) + 0.5 * c * u * nu * (wb - wa);
    let dc = dc.max(-c);
    let moved = [
        (w + dc * (2.0 * c + dc) / G).max(-z.max(0.0)),
        u + 0.5 * (dp + dq),
        v + change(u, v0, v1),
    ];

    // A dry cell takes water from the side with the higher level.
    let ground = (-z).max(0.0);
    let level_l = if hl > 0.0 { wl + (-zl).max(0.0) } else { NONE };
    let level_r = if hr > 0.0 { wr + (-zr).max(0.0) } else { NONE };
    let from_l = level_l >= level_r;
    let (level, deep) = if from_l { (level_l, hl) } else { (level_r, hr) };
    let (un, vn) = if from_l { (ul, vl) } else { (ur, vr) };
    let over = (level - ground - w).max(0.0);
    let toward = (if from_l { un } else { -un }).max(0.0);
    let runs_in = nu * (toward * 0.5 * (deep + over) + 0.3 * (G * over).sqrt() * over);
    let flood = over > DRY;
    let filled = [
        if flood { w + over.min(runs_in) } else { w },
        if flood { un } else { 0.0 },
        if flood { vn } else { 0.0 },
    ];
    let wet = h > 0.0;
    (
        if wet { moved[0] } else { filled[0] },
        if wet { moved[1] } else { filled[1] },
        if wet { moved[2] } else { filled[2] },
    )
}}

row! {
/// [`step`] where no shore is near.
fn deep_step(m: Metric; w h u v p0 q0 v0 p1 q1 v1 wl hl wr hr -> out_w out_u out_v) {
    let Metric { nu, before: wb, after: wa, lean } = m;
    let c = (G * h).sqrt();
    let steep = (2.0 * (wr - wl).abs() / h + abrupt(hl, h, hr)).max(lean).min(1.0);
    let change = |speed: f32, g0: f32, g1: f32| {
        let along = (1.0 - steep) * speed * nu + steep * 1.0f32.copysign(speed);
        0.5 * nu * (along * g1 - along * g0 - (g0 + g1))
    };
    let (dp, dq) = (change(u + c, p0, p1), change(u - c, q0, q1));
    let dc = 0.25 * (dp - dq) + 0.5 * c * u * nu * (wb - wa);
    (w + dc * (2.0 * c + dc) / G, u + 0.5 * (dp + dq), v + change(u, v0, v1))
}}

impl Scheme for Most {
    const VELOCITY: bool = true;
    const STAGGERED: bool = false;
    const MOST_COURANT: f64 = most_courant(ModelId::Most);
    type Room = Scratch;

    fn cells(per_dx: f64, per_dy: f64) -> f64 {
        per_dx.max(per_dy)
    }

    fn step(sheet: &mut Sheet, scratches: &mut Scratches<Scratch>, step: Step, _: Refill) -> usize {
        sheet.sweep::<Self>(scratches, step)
    }
}

impl Sweeps for Most {
    const EDGES: bool = true;

    fn jumps(_: usize, _: bool, _: Cells, _: Cells, _: [&mut [f32]; JUMPS]) {}

    fn fluxes(
        n: usize,
        deep: bool,
        _: f32,
        _: [[&[f32]; JUMPS]; 3],
        l: Cells,
        r: Cells,
        out: [&mut [f32]; FLUXES],
    ) {
        let [p, q, v, gap_l, gap_r] = out;
        if deep {
            deep_slopes(
                n, l.w, l.h, l.u, l.v, r.w, r.h, r.u, r.v, p, q, v, gap_l, gap_r,
            );
        } else {
            slopes(
                n, l.depth, l.w, l.h, l.u, l.v, r.depth, r.w, r.h, r.u, r.v, p, q, v, gap_l, gap_r,
            );
        }
    }

    fn update(
        n: usize,
        deep: bool,
        metric: Metric,
        around: [Cells; 3],
        before: [&[f32]; FLUXES],
        after: [&[f32]; FLUXES],
        out: [&mut [f32]; 3],
    ) {
        let [l, c, r] = around;
        let [p0, q0, v0, _, gap0] = before;
        let [p1, q1, v1, gap1, _] = after;
        let [w, u, v] = out;
        if deep {
            deep_step(
                n, metric, c.w, c.h, c.u, c.v, p0, q0, v0, p1, q1, v1, l.w, l.h, r.w, r.h, w, u, v,
            );
        } else {
            step(
                n, metric, c.depth, c.w, c.h, c.u, c.v, p0, q0, v0, gap0, p1, q1, v1, gap1,
                l.depth, l.w, l.h, l.u, l.v, r.depth, r.w, r.h, r.u, r.v, w, u, v,
            );
        }
    }
}
