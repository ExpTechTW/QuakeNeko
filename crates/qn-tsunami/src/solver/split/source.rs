//! What acts on every cell by itself: friction, the Earth's rotation, the sponge
//! and the record of extremes.

use super::lanes::row;
use super::scheme::{DRY, G, Scheme};
use crate::solver::MEASURED_M;

const MEASURED: f32 = MEASURED_M as f32;

/// The local forces on one row over one step.
#[derive(Clone, Copy)]
pub struct Force<'a> {
    /// Cosine and sine of the angle by which the Earth turns the current.
    pub turn: (f32, f32),
    /// g·n²·Δt.
    pub friction: f32,
    /// What the sponge leaves of the motion, by column and in the whole row; `None`
    /// without one.
    pub sponge: Option<(&'a [f32], f32)>,
}

/// h^(-1/3) to 2e-5 of its value.
#[inline(always)]
pub fn per_cube_root(h: f32) -> f32 {
    // A third of the exponent gives a few per cent; every step of Newton's method
    // squares the error.
    let mut r = f32::from_bits(0x54a2_2000 - h.to_bits() / 3);
    for _ in 0..2 {
        r *= 1.333_333_4 - 0.333_333_34 * h * r * r * r;
    }
    r
}

/// The state after the local forces, for the columns from `from` on. Water too
/// thin to move stands still.
pub fn apply<S: Scheme>(
    n: usize,
    from: usize,
    force: Force,
    state: [&[f32]; 3],
    depth: &[f32],
    mut out: [&mut [f32]; 3],
) {
    let ([w, x, y], [w1, x1, y1]) = (state, &mut out);
    let (cos, sin) = force.turn;
    if S::VELOCITY {
        turn_velocity(n, cos, sin, force.friction, w, x, y, depth, w1, x1, y1);
    } else {
        turn_discharge(n, cos, sin, force.friction, w, x, y, depth, w1, x1, y1);
    }
    if let Some((columns, whole)) = force.sponge {
        for row in out {
            for (v, &keep) in row[..n].iter_mut().zip(&columns[from..]) {
                *v *= keep * whole;
            }
        }
    }
}

// Manning: g n² |u| u / h^(4/3), taken at the end of the step.

row! { fn turn_discharge(cos: f32, sin: f32, friction: f32; w x y depth -> w1 x1 y1) {
    let h = depth.max(0.0) + w;
    let r = per_cube_root(h.max(DRY));
    let r2 = r * r;
    let drag = friction * (x * x + y * y).sqrt() * r2 * r2 * r2 * r;
    let keep = if h > DRY { 1.0 / (1.0 + drag) } else { 0.0 };
    (w, (cos * x + sin * y) * keep, (cos * y - sin * x) * keep)
}}

row! { fn turn_velocity(cos: f32, sin: f32, friction: f32; w x y depth -> w1 x1 y1) {
    let h = depth.max(0.0) + w;
    let r = per_cube_root(h.max(DRY));
    let r2 = r * r;
    let drag = friction * (x * x + y * y).sqrt() * r2 * r2;
    let keep = if h > DRY { 1.0 / (1.0 + drag) } else { 0.0 };
    (w, (cos * x + sin * y) * keep, (cos * y - sin * x) * keep)
}}

/// What a cell is compared with: the time and the change of the surface that
/// counts as an arrival.
#[derive(Clone, Copy)]
pub struct Moment {
    pub time: f32,
    pub threshold: f32,
}

/// Extremes of one row and the speed of the fastest signal in every cell:
/// (highest, lowest, arrival, speed, signal). `given` is what the earthquake left
/// of the surface and when a wave can be there; the arrival is a change of the
/// threshold from the one, not before the other.
pub fn record<S: Scheme>(
    n: usize,
    moment: Moment,
    state: [&[f32]; 3],
    depth: &[f32],
    so_far: [&[f32]; 4],
    given: [&[f32]; 2],
    out: [&mut [f32]; 5],
) {
    let ([w, x, y], [max, min, arrival, speed]) = (state, so_far);
    let [offset, earliest] = given;
    let [max1, min1, arrival1, speed1, signal] = out;
    let kernel = if S::VELOCITY {
        record_velocity
    } else {
        record_discharge
    };
    kernel(
        n, moment, w, x, y, depth, max, min, arrival, speed, offset, earliest, max1, min1,
        arrival1, speed1, signal,
    );
}

row! { fn record_discharge(m: Moment;
    w x y depth max min arrival speed offset earliest -> max1 min1 arrival1 speed1 signal
) {
    let per = 1.0 / (depth.max(0.0) + w).max(DRY);
    extremes(m, [w, x * per, y * per, depth], [max, min, arrival, speed], [offset, earliest])
}}

row! { fn record_velocity(m: Moment;
    w x y depth max min arrival speed offset earliest -> max1 min1 arrival1 speed1 signal
) {
    extremes(m, [w, x, y, depth], [max, min, arrival, speed], [offset, earliest])
}}

#[inline(always)]
fn extremes(
    moment: Moment,
    [w, u, v, depth]: [f32; 4],
    [max, min, arrival, speed]: [f32; 4],
    [offset, earliest]: [f32; 2],
) -> (f32, f32, f32, f32, f32) {
    let h = depth.max(0.0) + w;
    let eta = w + (-depth).max(0.0);
    let wet = h > DRY;
    // The sea floor counts when it falls dry, the land only when it is wet.
    let seen = wet | (depth > 0.0);
    let current = (u * u + v * v).sqrt();
    let first = seen
        & arrival.is_nan()
        & (moment.time >= earliest)
        & ((eta - offset).abs() >= moment.threshold);
    (
        if wet & (eta > max) { eta } else { max },
        if seen & (eta < min) { eta } else { min },
        if first { moment.time } else { arrival },
        if (h > MEASURED) & (current > speed) {
            current
        } else {
            speed
        },
        if wet {
            (G * h).sqrt() + u.abs().max(v.abs())
        } else {
            0.0
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cube_root_is_good_for_every_depth() {
        for k in 0..2000 {
            let h = 1e-3f32 * 1.0085f32.powi(k);
            let exact = f64::from(h).powf(-1.0 / 3.0);
            let error = f64::from(per_cube_root(h)) / exact - 1.0;
            assert!(error.abs() < 2e-5, "{h}: {error}");
        }
    }

    #[test]
    fn a_film_of_water_has_no_speed_on_record() {
        let moment = Moment {
            time: 1.0,
            threshold: 0.01,
        };
        // 5 cm and 20 cm of water at 3 m/s.
        for (h, expected) in [(0.05f32, 0.0f32), (0.2, 3.0)] {
            let (state, depth) = ([[h; 8], [3.0 * h; 8], [0.0; 8]], [-1.0f32; 8]);
            let mut out = [[0.0f32; 8]; 5];
            let blank = [f32::NEG_INFINITY, f32::INFINITY, f32::NAN, 0.0].map(|v| [v; 8]);
            record::<super::super::geoclaw::GeoClaw>(
                8,
                moment,
                state.each_ref().map(|v| &v[..]),
                &depth,
                blank.each_ref().map(|v| &v[..]),
                [&[0.0; 8], &[0.0; 8]],
                out.each_mut().map(|v| &mut v[..]),
            );
            assert!((out[3][0] - expected).abs() < 1e-6, "{h}: {}", out[3][0]);
            assert_eq!(out[0][0], h + 1.0);
        }
    }
}
