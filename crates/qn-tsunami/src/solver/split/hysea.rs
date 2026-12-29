//! Tsunami-HySEA as published (version 1.3.0): a staggered scheme of two stages in
//! deep water, joined to a WAF scheme of finite volumes near the shore.
//!
//! After Macías et al. (2017), de la Asunción et al. (2013) and Castro &
//! Fernández-Nieto (2012). In water deeper than [`OPEN`] the discharge of a cell
//! belongs to its eastern and its northern side. The first stage moves the water with
//! it, the second one pushes it with the surface that this has left, both directions at
//! once. A little viscosity ([`DAMPING`]) calms waves of a few cells. In water of less
//! than about half of [`OPEN`] the discharge belongs to the middle of the cell, and the
//! viscosity is a polynomial of the flux matrix: that of HLL, which a WAF limiter on the
//! surface lowers to the second order. Between the two depths they are mixed. The two
//! interfaces next to the edge of the outer grid have the HLL scheme.
//!
//! The directions must not be taken in turn here. Each half of a sweep is a shear, so
//! the eigenvalues of a step have the product 1, and with two directions none of them
//! is 1: one of them grows.
//!
//! The parameters are those of the example that comes with the program. As in the
//! program, the flux of water has no viscosity from the discharge: where water runs
//! faster than its waves only the friction of the bed calms it, so a flood needs
//! friction. These things are different here:
//!
//! - The rotation of the Earth and the nested grids are those of the frame.
//! - At an open edge the frame lets a wave out. The program calms four cells there,
//!   which send back some 80 % of a wave.
//! - Water of 1 mm or less stands still. The program slows it down by a factor that
//!   depends on the units it computes in.
//! - A step becomes shorter only beyond the highest Courant number. The program finds
//!   every step anew.

use super::band::{Scratches, Step};
use super::lanes::row;
use super::scheme::{DRY, G, Scheme};
use super::sheet::Sheet;
use super::source::per_cube_root;
use super::stages::{Refill, Rooms, step_in_two};
use crate::model::{ModelId, most_courant};

pub struct HySea;

/// Water deeper than this has the staggered scheme, m.
pub const OPEN: f32 = 20.0;
/// Thinner water than this is slower than its discharge says (Kurganov & Petrova
/// 2007), m.
const THIN: f32 = 5e-3;
/// Viscosity of the staggered scheme for the discharge, in c²·Δt.
const DAMPING: f32 = 0.1;
/// No current in water with the shallow scheme is faster, m/s.
const FASTEST: f32 = 100.0;

const TINY: f32 = 1e-30;

/// The numbers of a sweep in one direction.
#[derive(Clone, Copy, Debug)]
pub struct Way {
    /// Δt/Δx along the direction, s/m.
    pub nu: f32,
    /// A quarter of Δx/Δt: no side of a cell takes more than a quarter of its water.
    pub quarter: f32,
    /// The interface is one of the two next to the edge of the outer grid.
    pub edge: bool,
}

/// Lengths of one row: Δt/Δx to the east and to the north, and the width of the
/// southern and the northern side relative to the middle.
#[derive(Clone, Copy, Debug)]
pub struct Sides {
    pub east: f32,
    pub north: f32,
    pub before: f32,
    pub after: f32,
}

row! {
/// Elevation of the surface, or of the ground where it is dry, depth of the water and
/// velocities.
pub fn look(; w x y z -> out_eta out_h out_u out_v) {
    let h = (z.max(0.0) + w).max(0.0);
    (w + (-z).max(0.0), h, x * per_depth(h), y * per_depth(h))
}}

/// 1/h, and less for a film of water.
#[inline(always)]
fn per_depth(h: f32) -> f32 {
    const THIN4: f32 = THIN * THIN * THIN * THIN;
    let damped = std::f32::consts::SQRT_2 * h / ((h * h) * (h * h) + THIN4).sqrt();
    if h >= THIN { 1.0 / h.max(THIN) } else { damped }
}

/// 1/(1 + exp(-x)) to 1e-6, without a call that would keep the loops from being
/// vector code.
#[inline(always)]
fn logistic(x: f32) -> f32 {
    let bits = (-x).clamp(-60.0, 60.0) * std::f32::consts::LOG2_E;
    // Adding 1.5·2²³ leaves the nearest whole number in the last bits.
    const SHIFT: f32 = 12_582_912.0;
    let shifted = bits + SHIFT;
    let f = bits - (shifted - SHIFT);
    let whole = shifted.to_bits().wrapping_sub(SHIFT.to_bits());
    let power = f32::from_bits(whole.wrapping_add(127) << 23);
    let part = 1.0
        + f * (std::f32::consts::LN_2
            + f * (0.240_226_5 + f * (0.055_504_1 + f * (0.009_618_1 + f * 0.001_333_4))));
    1.0 / (1.0 + power * part)
}

/// Limiter for the jump `here` by the one on the side where the wave comes from.
#[inline(always)]
fn limiter(here: f32, upwind: f32) -> f32 {
    let (a, b) = (here.abs(), upwind.abs());
    let apart = (b - a).abs() / (a + b).max(TINY);
    let b = 0.5 * (a + b) * (1.0 - apart * apart * apart);
    let ratio = a.min(b) / a.max(b).max(TINY);
    let share = ratio * (1.0 + ratio) / (1.0 + ratio * ratio);
    let share = if here * upwind >= 0.0 { share } else { 0.0 };
    if a == 0.0 { 1.0 } else { share }
}

/// One of three jumps in a row, for something that moves with `speed` over the middle
/// one: the one behind it.
#[inline(always)]
fn behind(speed: f32, [a, b, c, d]: [f32; 4]) -> f32 {
    let still = 0.5 * (d - a);
    let moving = if speed > 0.0 { b - a } else { d - c };
    if speed == 0.0 { still } else { moving }
}

/// What both stages need of an interface near a shore.
struct Shore {
    /// Rise of the surface, no larger than the water that can fall over the step.
    rise: f32,
    /// Discharges and velocities; 0 where dry ground above the water is ahead.
    q: [f32; 2],
    u: [f32; 2],
    /// Mean velocity (Roe) and mean depth.
    middle: f32,
    mean: f32,
    fastest: f32,
    /// Constant and linear part of the viscosity.
    constant: f32,
    linear: f32,
    /// Share of the staggered scheme.
    open: f32,
}

#[inline(always)]
fn shore(way: Way, eta: [f32; 4], h: [f32; 2], q: [f32; 2], u: [f32; 2]) -> Shore {
    let raw = eta[2] - eta[1];
    let (wall_r, wall_l) = ((h[1] < THIN) & (raw > h[1]), (h[0] < THIN) & (raw < -h[0]));
    let held = |k: usize| if h[k] < THIN { u[k] * h[k] } else { q[k] };
    let q = [
        if wall_r { 0.0 } else { held(0) },
        if wall_l { 0.0 } else { held(1) },
    ];
    let u = [
        if wall_r { 0.0 } else { u[0] },
        if wall_l { 0.0 } else { u[1] },
    ];
    let roots = h.map(f32::sqrt);
    let middle = (roots[0] * u[0] + roots[1] * u[1]) / (roots[0] + roots[1]).max(TINY);
    let mean = 0.5 * (h[0] + h[1]);
    let c = (G * mean).sqrt();
    let root_g = G.sqrt();
    let slow = (middle - c).min(u[0] - root_g * roots[0]);
    let fast = (middle + c).max(u[1] + root_g * roots[1]);
    // Between the first order and that of Lax & Wendroff, for each wave.
    let value = |speed: f32| {
        let smooth = if way.edge {
            0.0
        } else {
            limiter(raw, behind(speed, eta))
        };
        let size = speed.abs();
        size * (1.0 - smooth) + way.nu * size * size * smooth
    };
    let (at_slow, at_fast) = (value(slow), value(fast));
    let per = 1.0 / (fast - slow).max(TINY);
    let shallow = logistic(15.0 * (1.0 - 0.5 * OPEN / mean.max(TINY)));
    let open = if mean >= OPEN { 1.0 } else { shallow };
    Shore {
        rise: raw.max(-h[0]).min(h[1]),
        q,
        u,
        middle,
        mean,
        fastest: fast.abs().max(slow.abs()),
        constant: (fast * at_slow - slow * at_fast) * per,
        linear: (at_fast - at_slow) * per,
        open: if way.edge { 0.0 } else { open },
    }
}

row! {
/// First stage: the water that passes between the cells `l` and `r`. `m` and `p` are
/// the cells before and after.
pub fn flow<const DEEP: bool>(way: Way;
    em hm el hl ql ul er hr qr ur ep hp -> out
) {
    if DEEP {
        (ql,)
    } else {
        let s = shore(way, [em, el, er, ep], [hl, hr], [ql, qr], [ul, ur]);
        let finite = 0.5 * (s.q[0] + s.q[1] - s.constant * s.rise);
        let mixed = s.open * s.q[0] + (1.0 - s.open) * finite;
        let mixed = mixed.min(way.quarter * hl).max(-way.quarter * hr);
        let deep = (hm > OPEN) & (hl > OPEN) & (hr > OPEN) & (hp > OPEN) & !way.edge;
        (if deep { ql } else { mixed },)
    }
}}

row! {
/// Second stage: momentum along the direction for the cell `l` and from the cell `r`,
/// and momentum across.
pub fn push<const DEEP: bool>(way: Way;
    em hm vm el hl ql tl ul vl er hr qr tr ur vr ep hp vp -> out_give out_take out_across
) {
    let nu = way.nu;
    // The staggered scheme: the whole push for the cell whose side this is.
    let mean = 0.5 * (hl + hr);
    let roots = [hl.sqrt(), hr.sqrt()];
    let middle = (roots[0] * ul + roots[1] * ur) / (roots[0] + roots[1]).max(TINY);
    let signal = middle.abs() + (G * mean).sqrt();
    let staggered = |middle: f32, u: [f32; 2], q: [f32; 2], rise: f32, damping: f32, signal: f32| {
        let (along, across) = if middle < 0.0 {
            (u[1] * q[1], u[1] * tr)
        } else {
            (u[0] * q[0], u[0] * tl)
        };
        let calm = damping * nu * signal * signal * (q[1] - q[0]);
        (along + G * mean * rise - calm, calm - along, across)
    };
    let open = staggered(middle, [ul, ur], [ql, qr], er - el, DAMPING, signal);
    if DEEP {
        open
    } else {
        let s = shore(way, [em, el, er, ep], [hl, hr], [ql, qr], [ul, ur]);
        let damping = 0.5 - (0.5 - DAMPING) * logistic(20.0 * (1.0 - OPEN / mean.max(TINY)));
        let near = staggered(s.middle, s.u, s.q, s.rise, damping, s.fastest);

        let carried = [s.u[0] * s.q[0], s.u[1] * s.q[1]];
        let raise = carried[1] - carried[0] + G * s.mean * s.rise;
        let spread = s.constant * (s.q[1] - s.q[0]) + s.linear * raise;
        let mass = 0.5 * (s.q[0] + s.q[1] - s.constant * s.rise);
        let sign = if mass > 0.0 { 1.0 } else { 0.0 } - if mass < 0.0 { 1.0 } else { 0.0 };
        let speed = s.middle.abs() * sign;
        let smooth = if way.edge { 0.0 } else { limiter(vr - vl, behind(speed, [vm, vl, vr, vp])) };
        let v = 0.5 * (vl + vr) - 0.5 * ((1.0 - smooth) * sign + smooth * speed * nu) * (vr - vl);
        let finite = (
            0.5 * (raise - spread) + carried[0],
            0.5 * (raise + spread) - carried[1],
            mass * v,
        );

        let deep = (hm > OPEN) & (hl > OPEN) & (hr > OPEN) & (hp > OPEN) & !way.edge;
        let mix = |a: f32, b: f32, c: f32| if deep { a } else { s.open * b + (1.0 - s.open) * c };
        (
            mix(open.0, near.0, finite.0),
            mix(open.1, near.1, finite.1),
            mix(open.2, near.2, finite.2),
        )
    }
}}

row! {
/// The water of a row after the first stage.
pub fn fill(s: Sides; z w west east south north -> out) {
    let new = w - s.east * (east - west) - s.north * (s.after * north - s.before * south);
    (new.max(-z.max(0.0)),)
}}

row! {
/// The discharges of a row after the second stage, in which it saw the depth `h` and
/// the velocity (`u`, `v`). `friction` is g·n²·Δt.
pub fn pass(s: Sides, friction: f32;
    h u v x y take_w across_w give_e across_e take_s across_s give_n across_n -> out_x out_y
) {
    let x = x - s.east * (give_e + take_w) - s.north * (s.after * across_n - s.before * across_s);
    let y = y - s.north * (give_n + take_s) - s.east * (across_e - across_w);
    // The discharge of a film becomes that of its damped speed.
    let film = if h < THIN { per_depth(h) * h } else { 1.0 };
    let most = FASTEST * h / (film * (x * x + y * y).sqrt()).max(TINY);
    let r = per_cube_root(h.max(DRY));
    let drag = friction * (u * u + v * v).sqrt() * (r * r) * (r * r);
    let keep = if h <= OPEN { film * most.min(1.0) / (1.0 + drag) } else { 1.0 };
    (x * keep, y * keep)
}}

impl Scheme for HySea {
    const VELOCITY: bool = false;
    const STAGGERED: bool = true;
    const MOST_COURANT: f64 = most_courant(ModelId::HySea);
    type Room = Rooms;

    /// The sum over both directions, as the program counts it.
    fn cells(per_dx: f64, per_dy: f64) -> f64 {
        per_dx + per_dy
    }

    fn step(
        sheet: &mut Sheet,
        scratches: &mut Scratches<Rooms>,
        step: Step,
        refill: Refill,
    ) -> usize {
        step_in_two(sheet, scratches, step, refill)
    }
}
