//! Rows of numbers and the loops that run over them.

/// Cells that are worked on together. Rows are at least this much longer than
/// what is used of them, so that the last group needs no special case.
pub const LANES: usize = 8;

/// Makes a function that works on whole rows: `fn name(constants; inputs ->
/// outputs) { values }`, called as `name(n, constants…, inputs…, outputs…)`. In the
/// body an input is its value in one place, and the body ends with one value for
/// every output. It runs for `n` places and up to `LANES - 1` more.
///
/// Every row is an argument of its own, and the function is never inlined: that is
/// how the compiler knows that no output overlaps another row, which it needs to
/// make vector code. In one large function it would give up. It also gives up when
/// a division or a root stands inside a branch: compute both sides, then choose.
///
/// `fn name<const DEEP: bool>(…)` makes a second version that leaves out what only
/// a shore needs.
macro_rules! row {
    ($(#[$meta:meta])* $see:vis fn $name:ident$(<const $g:ident: bool>)?($($c:ident: $t:ty),*; $($x:ident)+ -> $($y:ident)+) $body:block) => {
        $(#[$meta])*
        #[inline(never)]
        #[allow(clippy::too_many_arguments)]
        $see fn $name$(<const $g: bool>)?(n: usize, $($c: $t,)* $($x: &[f32],)+ $($y: &mut [f32],)+) {
            let n = n.next_multiple_of($crate::solver::split::lanes::LANES);
            $(let $x = &$x[..n];)+
            $(let $y = &mut $y[..n];)+
            for i in 0..n {
                $(let $x = $x[i];)+
                ($($y[i],)+) = $body;
            }
        }
    };
}
pub(super) use row;

/// Highest value of `row`; 0 when nothing is above it.
pub fn highest(row: &[f32]) -> f32 {
    let mut top = [0.0f32; 2 * LANES];
    let (groups, rest) = row.as_chunks::<{ 2 * LANES }>();
    for group in groups {
        for (t, &v) in top.iter_mut().zip(group) {
            *t = if v > *t { v } else { *t };
        }
    }
    top.iter().chain(rest).fold(0.0, |a, &b| a.max(b))
}

/// `N` rows of the same length.
pub struct Rows<const N: usize> {
    data: Vec<f32>,
    length: usize,
}

impl<const N: usize> Rows<N> {
    pub fn new(length: usize) -> Self {
        Self {
            data: vec![0.0; N * length],
            length,
        }
    }

    /// The rows from column `from` on.
    #[inline]
    pub fn tail(&self, from: usize) -> [&[f32]; N] {
        std::array::from_fn(|k| &self.data[k * self.length + from..(k + 1) * self.length])
    }

    #[inline]
    pub fn tail_mut(&mut self, from: usize) -> [&mut [f32]; N] {
        let mut rows = self.data.chunks_exact_mut(self.length);
        std::array::from_fn(|_| &mut rows.next().expect("there are N rows")[from..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    row! { fn sum_and_difference(scale: f32; a b -> x y) {
        (scale * (a + b), scale * (b - a))
    }}

    #[test]
    fn a_loop_covers_every_place_once() {
        let a: Vec<f32> = (0..64).map(|k| k as f32).collect();
        let mut out = Rows::<2>::new(64);
        let [x, y] = out.tail_mut(0);
        sum_and_difference(37, 2.0, &a, &a[1..], x, y);
        let [x, y] = out.tail(0);
        assert!((0..37).all(|k| x[k] == (4 * k + 2) as f32 && y[k] == 2.0));
        assert!(x[40..].iter().chain(&y[40..]).all(|v| *v == 0.0));
    }

    #[test]
    fn the_highest_value_is_found_anywhere() {
        for k in 0..40 {
            let mut row = vec![-1.0f32; 40];
            row[k] = 3.0;
            assert_eq!(highest(&row), 3.0);
        }
        assert_eq!(highest(&[-2.0; 5]), 0.0);
    }
}
