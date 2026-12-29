//! Solves φ − ∇·(κ·∇φ) = source by Chebyshev iteration, all rounds in one visit
//! to a row.
//!
//! A round needs the row above from the round before. So while the first round is
//! at one row, the second is one row behind it and so on, and only the rows between
//! the first and the last round have to stay in the cache. A band works out for
//! itself what it needs of its neighbours: as many rows on both sides as there are
//! rounds. The result does not depend on the bands.

use rayon::prelude::*;

use super::super::layout::{Layout, Waves, Window, row};
use super::super::metric::Row;
use super::super::real::Real;
use super::super::sweep::join_seam;
use super::SERIAL_CELLS;

/// The rows of a band are at least this many times the rounds. One over this is the
/// share of the work done twice; with more, a small grid in deep water, which takes
/// some 30 rounds, would have fewer bands than there are threads.
const ROWS_A_ROUND: usize = 2;
const BAND_ROWS: usize = 20;

/// The matrix, and how the iteration goes about it.
pub struct System<T> {
    pub layout: Layout,
    pub periodic: bool,
    /// κ over the square of the time step at the eastern and the northern faces.
    pub kx: Vec<T>,
    pub ky: Vec<T>,
    /// Weights of the last change and of the residual in each round.
    pub rounds: Vec<[T; 2]>,
}

/// The last rows of the newest two states, which change places every round, and of
/// the source.
pub struct Scratch<T> {
    states: [Vec<Vec<T>>; 2],
    source: Vec<Vec<T>>,
}

/// What a step starts from.
pub struct Given<'a, T> {
    pub rows: &'a [Row<T>],
    pub window: &'a Window,
    /// The source is the divergence of `new` less `old`.
    pub old: &'a Waves<T>,
    pub new: &'a Waves<T>,
    /// The solutions of the last step and of the one before, from which the first
    /// guess goes on in a straight line.
    pub last: &'a [T],
    pub before: &'a [T],
}

impl<T: Real> System<T> {
    /// Writes the solution into the rows of the window in `out`.
    pub fn solve(&self, given: &Given<'_, T>, out: &mut [T], scratch: &mut Vec<Scratch<T>>) {
        let (window, stride) = (given.window, self.layout.stride);
        let rows = window.j1 - window.j0;
        let threads = rayon::current_num_threads();
        let height = if threads == 1 || window.cells() < SERIAL_CELLS {
            rows
        } else {
            rows.div_ceil(2 * threads)
                .max(ROWS_A_ROUND * self.rounds.len())
                .max(BAND_ROWS)
        };
        while scratch.len() < rows.div_ceil(height) {
            // Between the guess of a row and the last use of its solution.
            let kept = self.rounds.len() + 2;
            let ring = || vec![vec![T::ZERO; stride]; kept];
            scratch.push(Scratch {
                states: [ring(), ring()],
                source: ring(),
            });
        }
        out[window.j0 * stride..window.j1 * stride]
            .par_chunks_mut(height * stride)
            .zip(scratch.par_iter_mut())
            .enumerate()
            .for_each(|(k, (out, scratch))| self.band(given, window.j0 + k * height, out, scratch));
    }

    /// The rows from `first` on.
    fn band(&self, given: &Given<'_, T>, first: usize, out: &mut [T], s: &mut Scratch<T>) {
        let (w, stride) = (given.window, self.layout.stride);
        let (count, kept) = (self.rounds.len(), s.source.len());
        let end = first + out.len() / stride;
        for top in first.saturating_sub(count).max(w.j0 - 1)..end + count {
            if top <= w.j1 {
                self.guess(given, top, s);
            }
            for (round, &weights) in self.rounds.iter().enumerate() {
                // Rows that the rounds after this one still need.
                let margin = count - 1 - round;
                let j = match top.checked_sub(round + 1) {
                    Some(j) if j >= w.j0 && j + margin >= first => j,
                    _ => break,
                };
                if j < w.j1 && j < end + margin {
                    let [even, odd] = &mut s.states;
                    let (x, to) = if round % 2 == 0 {
                        (&*even, odd)
                    } else {
                        (&*odd, even)
                    };
                    let beside = [&x[(j + 1) % kept][..], &x[(j - 1) % kept]];
                    let to = &mut to[j % kept];
                    self.one_round(
                        given,
                        j,
                        &x[j % kept],
                        beside,
                        &s.source[j % kept],
                        weights,
                        to,
                    );
                }
            }
            if top >= first + count {
                let j = top - count;
                let done = &s.states[count % 2][j % kept];
                out[(j - first) * stride..][..stride].copy_from_slice(done);
            }
        }
    }

    /// The first guess and the source of row `j`. Outside the window nothing moves.
    fn guess(&self, given: &Given<'_, T>, j: usize, s: &mut Scratch<T>) {
        let (w, stride, kept) = (given.window, self.layout.stride, s.source.len());
        if j < w.j0 || j >= w.j1 {
            for state in &mut s.states {
                state[j % kept].fill(T::ZERO);
            }
            return;
        }
        let (last, before) = (row(given.last, stride, j), row(given.before, stride, j));
        let guess = &mut s.states[0][j % kept];
        for (o, (&l, &b)) in guess.iter_mut().zip(last.iter().zip(before)) {
            *o = (l + l) - b;
        }
        divergence(&mut s.source[j % kept][w.i0..w.i1], given, stride, j);
    }

    /// One round for row `j`, where the state is `x`, and in the rows to the north
    /// and the south `beside`. `out` holds the state before that one.
    #[allow(clippy::too_many_arguments)]
    fn one_round(
        &self,
        given: &Given<'_, T>,
        j: usize,
        x: &[T],
        beside: [&[T]; 2],
        source: &[T],
        weights: [T; 2],
        out: &mut [T],
    ) {
        let (a, b, stride) = (given.window.i0, given.window.i1, self.layout.stride);
        relax(
            &mut out[a..b],
            &x[a - 1..b + 1],
            beside.map(|x| &x[a..b]),
            &row(&self.kx, stride, j)[a - 1..b],
            [
                &row(&self.ky, stride, j)[a..b],
                &row(&self.ky, stride, j - 1)[a..b],
            ],
            &source[a..b],
            &Weights::of(&given.rows[j]),
            weights,
        );
        if self.periodic {
            join_seam(out);
        }
    }
}

/// The divergence of what changed in the fluxes around the cells of row `j`.
#[inline(never)]
pub fn divergence<T: Real>(out: &mut [T], given: &Given<'_, T>, s: usize, j: usize) {
    let (a, b, w) = (given.window.i0, given.window.i1, &given.rows[j]);
    let (new, old) = (given.new, given.old);
    let (m, m0) = (&row(&new.m, s, j)[a - 1..b], &row(&old.m, s, j)[a - 1..b]);
    let (n, n0) = (&row(&new.n, s, j)[a..b], &row(&old.n, s, j)[a..b]);
    let (r, r0) = (&row(&new.n, s, j - 1)[a..b], &row(&old.n, s, j - 1)[a..b]);
    let k = out.len();
    let (east, east0, west, west0) = (&m[1..k + 1], &m0[1..k + 1], &m[..k], &m0[..k]);
    let (n, n0, r, r0) = (&n[..k], &n0[..k], &r[..k], &r0[..k]);
    let (rx, rn, rs) = (w.rx, w.rn, w.rs);
    for i in 0..k {
        out[i] = rx * ((east[i] - east0[i]) - (west[i] - west0[i]))
            + (rn * (n[i] - n0[i]) - rs * (r[i] - r0[i]));
    }
}

/// What a face adds to the divergence, for each side of a cell.
pub struct Weights<T> {
    pub x: T,
    pub n: T,
    pub s: T,
}

impl<T: Real> Weights<T> {
    #[inline(always)]
    pub fn of(w: &Row<T>) -> Self {
        Self {
            x: w.rx * w.rx,
            n: w.rn * w.qy,
            s: w.rs * w.qy,
        }
    }
}

/// `out` ← x + `change`·(x − `out`) + `residual`·(source − A·x). `wide` and `kx`
/// begin one cell to the west.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn relax<T: Real>(
    out: &mut [T],
    wide: &[T],
    beside: [&[T]; 2],
    kx: &[T],
    ky: [&[T]; 2],
    source: &[T],
    w: &Weights<T>,
    [change, residual]: [T; 2],
) {
    let k = out.len();
    let (west, x, east) = (&wide[..k], &wide[1..k + 1], &wide[2..k + 2]);
    let (north, south, source) = (&beside[0][..k], &beside[1][..k], &source[..k]);
    let (kw, ke, kn, ks) = (&kx[..k], &kx[1..k + 1], &ky[0][..k], &ky[1][..k]);
    let (wx, wn, ws) = (w.x, w.n, w.s);
    for i in 0..k {
        let here = x[i];
        let spread = wx * (ke[i] * (east[i] - here) - kw[i] * (here - west[i]))
            + (wn * kn[i] * (north[i] - here) - ws * ks[i] * (here - south[i]));
        out[i] = here + change * (here - out[i]) + residual * ((source[i] - here) + spread);
    }
}

/// The weights of Chebyshev's iteration for eigenvalues between 1 and `most`, run
/// twice, each time until `left` of an error is left.
pub fn chebyshev<T: Real>(most: f64, left: f64) -> Vec<[T; 2]> {
    let (middle, half) = ((most + 1.0) / 2.0, (most - 1.0) / 2.0);
    let sigma = middle / half;
    // The error after k rounds is 1/T_k(sigma).
    let count = ((1.0 / left).acosh() / sigma.acosh()).ceil().max(1.0) as usize;
    let mut once = vec![[T::ZERO, T::of(1.0 / middle)]];
    let mut rho = 1.0 / sigma;
    for _ in 1..count {
        let next = 1.0 / (2.0 * sigma - rho);
        once.push([T::of(next * rho), T::of(2.0 * next / half)]);
        rho = next;
    }
    let again = once.clone();
    once.extend(again);
    once
}
