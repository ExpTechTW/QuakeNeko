//! Path-conservative finite volumes with a polynomial viscosity, after Castro &
//! Fernández-Nieto (2012), de la Asunción et al. (2013) and Macías et al. (2017).
//!
//! The viscosity is a polynomial of the flux matrix that takes given values at
//! the slowest and the fastest signal and, for the momentum across the sweep, at
//! the speed of the water. With |S| there the scheme is of the first order (HLL);
//! a WAF limiter moves the values towards S²·Δt/Δx, where it is of the second.
//!
//! Over a step of the bed the push of the surface is that of the two waves, each in
//! the water of its own side, as in the exact solution for a wave over a step. With
//! one depth for the whole rise the waves would gain energy at steps of 1:30 and more.
//!
//! Water of less than a millimetre does not move, and near a shore no current is
//! faster than the height of the water around it can make it (`add_fluxes` in
//! [`super::scheme`]). That keeps a discharge over a film from making any speed, and
//! unlike the damped velocity of Kurganov & Petrova (2007) it does not hold back the
//! tip of a wave on a beach.

use super::lanes::row;
use super::scheme::{Cells, DRY, FLUXES, Face, G, JUMPS, Metric, STEEP, Scheme};
use super::scheme::{balance, face, no_more_than_there_is};

pub struct HySea;

/// Van Albada's limiter for the ratio of two jumps.
#[inline(always)]
fn limiter(here: f32, upwind: f32) -> f32 {
    const TINY: f32 = 1e-30;
    let same = here * upwind;
    let share = (upwind * upwind + same) / (here * here + upwind * upwind + TINY);
    if same > 0.0 { share } else { 0.0 }
}

row! {
/// The rise over each of the two waves, for the limiter, and what the viscosity
/// needs at every interface.
fn rises<const DEEP: bool>(;
    zl wl hl ql0 ul vl zr wr hr qr0 ur vr ->
    out_first out_last out_across out_ql out_qr out_slow out_fast out_middle out_through out_wall
) {
    let Face { rise, ql, qr, slow, fast, middle, wall } =
        face::<DEEP>([zl, wl, hl, ql0, ul], [zr, wr, hr, qr0, ur]);
    if DEEP {
        let first = (fast * rise - (qr - ql)) / (fast - slow);
        (first, rise - first, vr - vl, ql, qr, slow, fast, middle, ql + slow * first, wall)
    } else {
        let first = (fast * rise - (qr - ql)) / (fast - slow).max(DRY);
        let last = rise - first;
        let left = if slow < 0.0 { slow * first } else { 0.0 };
        let through = ql + left + if fast < 0.0 { fast * last } else { 0.0 };
        // A side that meets a wall gets the wave of a mirror.
        let mirrored = 1.0 / wall.abs().max(DRY);
        let across = if (hl > 0.0) & (hr > 0.0) { vr - vl } else { 0.0 };
        (
            first + (ql0 - ql) * mirrored,
            last + (qr0 - qr) * mirrored,
            across, ql, qr, slow, fast, middle, through, wall,
        )
    }
}}

row! {
/// What passes: mass, momentum for the left cell and from the right cell, and
/// momentum across.
fn passing<const DEEP: bool>(nu: f32;
    a0 b0 v0 m0 first last across ql qr slow fast middle through wall a2 b2 v2 m2
    zl wl hl ql0 ul vl zr wr hr qr0 ur vr ->
    out_mass out_give out_take out_across
) {
    let raw = (wr - wl) + if DEEP { 0.0 } else { (-zr).max(0.0) - (-zl).max(0.0) };
    let rise = if DEEP { raw } else { raw.max(-hl).min(hr) };
    let (deep_l, deep_r) = (hl + 0.5 * rise, hr - 0.5 * rise);
    let even = (deep_l < STEEP * deep_r) & (deep_r < STEEP * deep_l);
    let calm = middle.abs() < 0.5 * fast.min(-slow);
    let smooth = DEEP | ((even | calm) & (raw < hr) & (-raw < hl));
    let smooth = if smooth { 1.0 } else { 0.0 };
    let value = |speed: f32, limiter: f32| {
        let size = speed.abs();
        size * (1.0 - smooth * limiter * (1.0 - nu * size))
    };
    let at_slow = value(slow, limiter(first, if DEEP | (slow < 0.0) { a2 } else { a0 }));
    let at_fast = value(fast, limiter(last, if DEEP | (fast > 0.0) { b0 } else { b2 }));
    let per = 1.0 / if DEEP { fast - slow } else { (fast - slow).max(DRY) };
    let constant = (fast * at_slow - slow * at_fast) * per;
    let linear = (at_fast - at_slow) * per;

    let more = qr - ql;
    let mass = 0.5 * (ql + qr - constant * rise - linear * more);
    let mass = if DEEP { mass } else {
        no_more_than_there_is(mass, [m0, through, m2], hl, hr, nu)
    };
    // The surface rises over the slow wave in the water of the left side and over the
    // fast one in that of the right side.
    let low = if DEEP { first } else { (fast * rise - more) / (fast - slow).max(DRY) };
    let high = if DEEP { last } else { rise - low };
    let push = qr * ur - ql * ul + G * ((hl + 0.5 * low) * low + (hr - 0.5 * high) * high);
    let spread = constant * more + linear * push;
    let (give, take) = (0.5 * (push - spread), 0.5 * (push + spread));
    // Each side takes the second order of a wave of the other side with its own depth.
    let low2 = 0.5 * (slow.abs() - at_slow) * low;
    let high2 = 0.5 * (fast.abs() - at_fast) * high;
    let tilt = (deep_l - deep_r) / (deep_l.max(DRY) * deep_r.max(DRY));
    let give = give + fast * high2 * tilt * deep_l;
    let take = take + slow * low2 * tilt * deep_r;
    let (give, take) = if DEEP { (give, take) } else {
        // Behind a wall lies the mirror image of what is before it.
        let size = wall.abs();
        let (mirrored_l, mirrored_r) = (ql0 - ql, qr0 - qr);
        let back_l = value(size, 0.0) - size * (1.0 - nu * size) * limiter(mirrored_l, -b0);
        let back_r = value(size, 0.0) - size * (1.0 - nu * size) * limiter(mirrored_r, a2);
        (give + back_l * mirrored_l, take + back_r * mirrored_r)
    };

    let slip = 0.5 * smooth * (1.0 - nu * middle.abs());
    let from_l = vl + slip * limiter(across, v0) * across;
    let from_r = vr - slip * limiter(across, v2) * across;
    (mass, give, take, mass * if mass > 0.0 { from_l } else { from_r })
}}

impl Scheme for HySea {
    const VELOCITY: bool = false;
    const EDGES: bool = false;

    fn jumps(n: usize, deep: bool, l: Cells, r: Cells, out: [&mut [f32]; JUMPS]) {
        let [a, b, c, d, e, f, g, h, i, j] = out;
        let kernel = if deep { rises::<true> } else { rises::<false> };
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
        let [a0, b0, v0, _, _, _, _, _, m0, _] = before;
        let [a1, b1, v1, ql, qr, slow, fast, middle, m1, wall] = here;
        let [a2, b2, v2, _, _, _, _, _, m2, _] = after;
        let [mass, give, take, across, _] = out;
        let kernel = if deep {
            passing::<true>
        } else {
            passing::<false>
        };
        kernel(
            n, nu, a0, b0, v0, m0, a1, b1, v1, ql, qr, slow, fast, middle, m1, wall, a2, b2, v2,
            m2, l.depth, l.w, l.h, l.q, l.u, l.v, r.depth, r.w, r.h, r.q, r.u, r.v, mass, give,
            take, across,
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
