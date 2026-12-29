//! Wave propagation with f-waves, after LeVeque, George & Berger (2011), Bale et
//! al. (2003) and George (2008).
//!
//! The difference of the fluxes and the push of the bed are split together into
//! waves: two gravity waves at Einfeldt's speeds, which leave the depth between
//! them positive, and a third one that carries what the two do not. Upwind waves
//! give the first order; the waves limited with the monotonized-central limiter
//! give the second. As by default in the original program, water of less than a
//! millimetre does not move (`dry_tolerance`) and no current is faster than 50 m/s
//! (`speed_limit`).
//!
//! These things differ from the original program on purpose:
//!
//! - The grid is swept along x and y in turn. The program takes both directions at
//!   once with transverse waves. This changes the wave by less than 1 %.
//! - Over a step of the bed each wave pushes with the depth of its own side, its speed
//!   comes from that depth and the limiter compares the rise of the waves (`face` in
//!   [`super::scheme`]). The program takes one mean depth for both. Still water stays
//!   still to the last bit this way and no wave grows beside a cliff. Deep water gets
//!   0.6 % lower, and a coast differs by some 3 %.
//! - Water before a wall of dry ground meets a mirror. Over a steep step a fast current
//!   has the first order; with the second one a wave climbed a beach twice as high as it
//!   should. The program climbs 7 to 11 % higher on a beach of 1 in 60.
//! - No side takes more water than there is (`no_more_than_there_is`). The program sets
//!   a negative depth to 0, which makes water.
//! - The nested grids are fixed; the program refines where the wave is.
//!
//! Near a shore a current has a limit from the height of the water around it
//! (`add_fluxes`). With the rules above it changes nothing that was measured.

use super::band::{Scratch, Scratches, Step};
use super::lanes::row;
use super::scheme::{Cells, DRY, FLUXES, Face, G, JUMPS, Metric, STEEP, Scheme, Sweeps};
use super::scheme::{balance, face, no_more_than_there_is};
use super::sheet::Sheet;
use super::stages::Refill;
use crate::model::{ModelId, most_courant};

pub struct GeoClaw;

/// Monotonized-central limiter of a jump by the one it comes from.
#[inline(always)]
fn limited(here: f32, upwind: f32) -> f32 {
    let size = (0.5 * (here + upwind).abs())
        .min(2.0 * here.abs())
        .min(2.0 * upwind.abs());
    if here * upwind > 0.0 {
        size.copysign(here)
    } else {
        0.0
    }
}

row! {
/// The waves at every interface, by their discharge; a wall sends one back too.
fn waves<const DEEP: bool>(;
    zl wl hl ql0 ul vl zr wr hr qr0 ur vr ->
    out_first out_last out_rest out_across out_slow out_fast out_middle out_rise out_through
    out_wall
) {
    let Face { rise, ql, qr, slow, fast, middle, wall } =
        face::<DEEP>([zl, wl, hl, ql0, ul], [zr, wr, hr, qr0, ur]);
    let per = 1.0 / if DEEP { fast - slow } else { (fast - slow).max(DRY) };
    let first = (fast * rise - (qr - ql)) * per;
    let last = rise - first;
    let push = G * ((hl + 0.5 * first) * first + (hr - 0.5 * last) * last) + (qr * ur - ql * ul);
    let rest = push - slow * slow * first - fast * fast * last;
    let (first, last) = (slow * first, fast * last);
    if DEEP {
        (first, last, rest, vr - vl, slow, fast, middle, rise, ql + first, wall)
    } else {
        let across = if (hl > 0.0) & (hr > 0.0) { vr - vl } else { 0.0 };
        let left = if slow < 0.0 { first } else { 0.0 };
        let through = ql + left + if fast < 0.0 { last } else { 0.0 };
        let (first, last) = (first - (ql0 - ql), last + (qr0 - qr));
        (first, last, rest, across, slow, fast, middle, rise, through, wall)
    }
}}

row! {
/// What passes: mass, momentum for the left cell and from the right cell, and
/// momentum across.
fn passing<const DEEP: bool>(nu: f32;
    a0 b0 c0 d0 m0 first last rest across slow fast middle rise through wall a2 b2 c2 d2 m2
    hl ql0 vl hr qr0 vr ->
    out_mass out_give out_take out_across
) {
    let (deep_l, deep_r) = (hl + 0.5 * rise, hr - 0.5 * rise);
    // Half of what a wave leaves uncovered in a step.
    let part = |speed: f32| (0.5 * (1.0 - nu * speed.abs())).copysign(speed);
    let rest2 = part(middle) * limited(rest, if middle > 0.0 { c0 } else { c2 });
    let (rest_l, rest_r) = if middle < 0.0 { (rest, 0.0) } else { (0.0, rest) };
    let slip = 0.5 * (1.0 - nu * middle.abs());
    let from_l = slip * limited(across, d0);
    let from_r = slip * limited(across, d2);
    // Each side takes a wave of the other side with its own depth.
    if DEEP {
        let first2 = part(slow) * limited(first, a2);
        let last2 = part(fast) * limited(last, b0);
        let mass = through + first2 + last2;
        let to_r = deep_r / deep_l;
        let to_l = deep_l / deep_r;
        let give = slow * first + rest_l + slow * first2 + fast * last2 * to_l + rest2;
        let take = fast * last + rest_r - fast * last2 - slow * first2 * to_r - rest2;
        let v = if mass > 0.0 { vl + from_l } else { vr - from_r };
        (mass, give, take, mass * v)
    } else {
        let wall_r = rise >= hr;
        let wall_l = -rise >= hl;
        let mirrored_l = if wall_r { ql0 } else { 0.0 };
        let mirrored_r = if wall_l { qr0 } else { 0.0 };
        let (first, last) = (first + mirrored_l, last - mirrored_r);

        let even = (deep_l < STEEP * deep_r) & (deep_r < STEEP * deep_l);
        let calm = middle.abs() < 0.5 * fast.min(-slow);
        let smooth = if (even | calm) & !wall_l & !wall_r { 1.0 } else { 0.0 };
        let first2 = smooth * part(slow) * limited(first, if slow < 0.0 { a2 } else { a0 });
        let last2 = smooth * part(fast) * limited(last, if fast > 0.0 { b0 } else { b2 });
        let rest2 = smooth * rest2;
        let mass = through + first2 + last2;
        let mass = no_more_than_there_is(mass, [m0, through, m2], hl, hr, nu);

        // Behind a wall lies the mirror image of what is before it.
        let ahead = 1.0 - nu * wall.abs();
        let bounce_l = -wall * (mirrored_l + ahead * limited(-mirrored_l, b0));
        let bounce_r = wall * (mirrored_r - ahead * limited(mirrored_r, a2));

        let to_r = deep_r / deep_l.max(DRY);
        let to_l = deep_l / deep_r.max(DRY);
        let left = if slow < 0.0 { slow * first } else { 0.0 };
        let right = if fast > 0.0 { fast * last } else { 0.0 };
        let give = left + (fast * last - right) + rest_l + bounce_l
            + slow * first2 + fast * last2 * to_l + rest2;
        let take = right + (slow * first - left) + rest_r + bounce_r
            - fast * last2 - slow * first2 * to_r - rest2;
        let v = if mass > 0.0 { vl + smooth * from_l } else { vr - smooth * from_r };
        (mass, give, take, mass * v)
    }
}}

impl Scheme for GeoClaw {
    const VELOCITY: bool = false;
    const STAGGERED: bool = false;
    const MOST_COURANT: f64 = most_courant(ModelId::GeoClaw);
    type Room = Scratch;

    fn cells(per_dx: f64, per_dy: f64) -> f64 {
        per_dx.max(per_dy)
    }

    fn step(sheet: &mut Sheet, scratches: &mut Scratches<Scratch>, step: Step, _: Refill) -> usize {
        sheet.sweep::<Self>(scratches, step)
    }
}

impl Sweeps for GeoClaw {
    const EDGES: bool = false;

    fn jumps(n: usize, deep: bool, l: Cells, r: Cells, out: [&mut [f32]; JUMPS]) {
        let [a, b, c, d, e, f, g, h, i, j] = out;
        let kernel = if deep { waves::<true> } else { waves::<false> };
        kernel(
            n, l.depth, l.w, l.h, l.q, l.u, l.v, r.depth, r.w, r.h, r.q, r.u, r.v, a, b, c, d, e,
            f, g, h, i, j,
        );
    }

    fn fluxes(
        n: usize,
        deep: bool,
        nu: f32,
        jumps: [[&[f32]; JUMPS]; 3],
        l: Cells,
        r: Cells,
        out: [&mut [f32]; FLUXES],
    ) {
        let [before, here, after] = jumps;
        let [a0, b0, c0, d0, _, _, _, _, m0, _] = before;
        let [a1, b1, c1, d1, slow, fast, middle, rise, m1, wall] = here;
        let [a2, b2, c2, d2, _, _, _, _, m2, _] = after;
        let [mass, give, take, across, _] = out;
        let kernel = if deep {
            passing::<true>
        } else {
            passing::<false>
        };
        kernel(
            n, nu, a0, b0, c0, d0, m0, a1, b1, c1, d1, slow, fast, middle, rise, m1, wall, a2, b2,
            c2, d2, m2, l.h, l.q, l.v, r.h, r.q, r.v, mass, give, take, across,
        );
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
        balance(n, deep, metric, around, before, after, out);
    }
}
