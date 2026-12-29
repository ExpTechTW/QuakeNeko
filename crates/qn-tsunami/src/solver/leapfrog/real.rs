//! The number type of a run: `f32` for speed, `f64` for tests that measure the
//! scheme itself.

use std::fmt::Debug;
use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub};

pub trait Real:
    Copy
    + Debug
    + Send
    + Sync
    + PartialOrd
    + Add<Output = Self>
    + Sub<Output = Self>
    + Mul<Output = Self>
    + Div<Output = Self>
    + Neg<Output = Self>
    + AddAssign
    + 'static
{
    const ZERO: Self;
    const ONE: Self;
    const NAN: Self;
    /// The distance from 1 to the next number.
    const EPSILON: Self;

    fn of(v: f64) -> Self;
    fn of_f32(v: f32) -> Self;
    fn f64(self) -> f64;
    fn f32(self) -> f32;
    fn sqrt(self) -> Self;
    fn abs(self) -> Self;
    /// 1/∛x of a positive number; `f32` to about 1e-5 in a form that vectorises.
    fn inv_cbrt(self) -> Self;

    /// The larger one; `o` when `self` is not a number. One instruction on every
    /// processor, unlike `f32::max`.
    #[inline(always)]
    fn at_least(self, o: Self) -> Self {
        if self > o { self } else { o }
    }
    #[inline(always)]
    fn at_most(self, o: Self) -> Self {
        if self < o { self } else { o }
    }
}

impl Real for f32 {
    const ZERO: Self = 0.0;
    const ONE: Self = 1.0;
    const NAN: Self = f32::NAN;
    const EPSILON: Self = f32::EPSILON;

    #[inline(always)]
    fn of(v: f64) -> Self {
        v as f32
    }
    #[inline(always)]
    fn of_f32(v: f32) -> Self {
        v
    }
    #[inline(always)]
    fn f64(self) -> f64 {
        f64::from(self)
    }
    #[inline(always)]
    fn f32(self) -> f32 {
        self
    }
    #[inline(always)]
    fn sqrt(self) -> Self {
        self.sqrt()
    }
    #[inline(always)]
    fn abs(self) -> Self {
        self.abs()
    }
    #[inline(always)]
    fn inv_cbrt(self) -> Self {
        // Dividing the exponent by −3 gives 1/∛x within 4 %; two steps of
        // Newton's method follow.
        let y = f32::from_bits(0x54A2_FA8C - self.to_bits() / 3);
        let third = 1.0 / 3.0;
        let y = y * (4.0 * third - third * self * y * y * y);
        y * (4.0 * third - third * self * y * y * y)
    }
}

impl Real for f64 {
    const ZERO: Self = 0.0;
    const ONE: Self = 1.0;
    const NAN: Self = f64::NAN;
    const EPSILON: Self = f64::EPSILON;

    #[inline(always)]
    fn of(v: f64) -> Self {
        v
    }
    #[inline(always)]
    fn of_f32(v: f32) -> Self {
        f64::from(v)
    }
    #[inline(always)]
    fn f64(self) -> f64 {
        self
    }
    #[inline(always)]
    fn f32(self) -> f32 {
        self as f32
    }
    #[inline(always)]
    fn sqrt(self) -> Self {
        self.sqrt()
    }
    #[inline(always)]
    fn abs(self) -> Self {
        self.abs()
    }
    #[inline(always)]
    fn inv_cbrt(self) -> Self {
        1.0 / self.cbrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fast_cube_root_is_close_enough() {
        let mut x = 1e-4f32;
        while x < 2e4 {
            let exact = 1.0 / f64::from(x).cbrt();
            let error = (f64::from(x.inv_cbrt()) / exact - 1.0).abs();
            assert!(error < 2e-5, "{x}: {error:e}");
            x *= 1.001;
        }
    }
}
