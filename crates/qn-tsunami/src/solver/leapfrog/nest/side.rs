//! One side of the border: the fine faces on it, the coarse cells outside, and how
//! the one speaks to the other.

use super::super::layout::Waves;
use super::super::layout::Window;
use super::super::metric::Row;
use super::super::nonlinear::DRY_M;
use super::super::real::Real;
use super::{DAMPING, View};

/// Shallower water does not cross a border, m: the border cannot follow a shore.
const LEAST_DEPTH_M: f64 = 5.0;

/// One of the four sides of the border.
pub struct Side<T> {
    /// Whether the flux across counts to the east (or to the north).
    pub east: bool,
    /// The coarse cells outside, and their surface in the small steps.
    ring: Vec<usize>,
    pub eta: Vec<T>,
    /// What their other fluxes add to the surface in a small step.
    held: Vec<T>,
    /// Surface that a unit of flux into the cell adds in a small step.
    gain: T,
    gains: Vec<T>,
    /// The two coarse cells whose difference is the slope along the border, and
    /// the slope's weight.
    along: Vec<(usize, usize, T)>,
    /// Sum of the fluxes back to the ring over the small steps.
    pub sum: Vec<T>,
    /// The border faces of the coarse grid, in the array of the flux across.
    pub coarse: Vec<usize>,
    /// Of every fine face: its flux, the cell inside, the ghost cell outside, the
    /// depth (0 is closed) and the row.
    pub faces: Vec<usize>,
    pub cells: Vec<usize>,
    ghosts: Vec<usize>,
    pub depth: Vec<T>,
    rows: Vec<usize>,
    /// Step of the index of a fine cell away from the border.
    inwards: isize,
    turn: Turn<T>,
    /// +1 where a flux with a positive sign leads into the finer grid.
    into: T,
}

/// The Coriolis force on the fluxes across a side: which fluxes along the border it
/// comes from, and their weights. They are the transpose of what those get from the
/// fluxes across, so the force does no work here either.
struct Turn<T> {
    /// For every fine face the two fluxes inside.
    inner: Vec<[(usize, T); 2]>,
    /// For every coarse face the two outside, whose weights are for one metre of
    /// depth of the fine face.
    outer: Vec<[(usize, T); 2]>,
    /// The sum over `outer`, which stands still during the small steps.
    held: Vec<T>,
}

impl<T: Real> Turn<T> {
    /// `ring` are the coarse cells outside, `faces` the coarse faces of the border
    /// and `cells` the fine cells inside.
    fn new(
        coarse: &View<'_, T>,
        fine: &View<'_, T>,
        ring: &[usize],
        faces: &[usize],
        cells: &[usize],
        (east, low): (bool, bool),
        steps: usize,
    ) -> Self {
        let (cs, fs) = (coarse.layout.stride, fine.layout.stride);
        let ratio = cells.len() / ring.len();
        let face = |depth: &[T], k: usize, step: usize| {
            let (a, b) = (depth[k].f64(), depth[k + step].f64());
            if a > 0.0 && b > 0.0 {
                (a + b) / 2.0
            } else {
                0.0
            }
        };
        let over = |a: f64, b: f64| if b > 0.0 { a / b } else { 0.0 };
        // Of the four fluxes around a face the two inside are nearer by the ratio.
        let inside = 1.0 / (2.0 * (ratio as f64 + 1.0));
        let outside = inside * ratio as f64;
        // Of a pair of fluxes along the border, `rows` tells where the force on the
        // flux across is found, and `near` is the index of the later one.
        let force = |rows: &[Row<T>], stride: usize, across: usize, near: usize| {
            let row = &rows[across / stride];
            if east {
                [(near, row.fn_.f64()), (near - stride, row.fs.f64())]
            } else {
                [(near, -row.ff.f64()), (near - 1, -row.ff.f64())]
            }
        };
        let (along_c, along_f) = if east { (cs, fs) } else { (1, 1) };
        let (across_c, across_f) = if east { (1, 1) } else { (cs, fs) };
        let inner = cells
            .iter()
            .map(|&c| {
                let border = if low { c - across_f } else { c };
                let h = face(fine.depth, border, across_f);
                force(fine.rows, fs, border, c).map(|(k, f)| {
                    let own = face(fine.depth, k, along_f);
                    (k, T::of(f * inside * 0.5 * (over(h, own) + 1.0)))
                })
            })
            .collect();
        let outer = ring
            .iter()
            .zip(faces)
            .map(|(&c, &border)| {
                let h = face(coarse.depth, border, across_c);
                force(coarse.rows, cs, border, c).map(|(k, f)| {
                    let own = face(coarse.depth, k, along_c);
                    let weight = f / steps as f64 * outside * 0.5;
                    (k, T::of(weight * (over(1.0, own) + over(1.0, h))))
                })
            })
            .collect();
        Self {
            inner,
            outer,
            held: vec![T::ZERO; ring.len()],
        }
    }
}

impl<T: Real> Side<T> {
    /// `east` tells whether the side lies across the x axis, `low` whether it is the
    /// western or southern one.
    pub fn new(
        covered: Window,
        ratio: usize,
        steps: usize,
        coarse: &View<'_, T>,
        fine: &View<'_, T>,
        (east, low): (bool, bool),
    ) -> Self {
        let all = fine.layout.all();
        let (cl, fl) = (&coarse.layout, &fine.layout);
        let count = if east {
            covered.j1 - covered.j0
        } else {
            covered.i1 - covered.i0
        };
        let ring: Vec<usize> = (0..count)
            .map(|k| match (east, low) {
                (true, true) => cl.at(covered.i0 - 1, covered.j0 + k),
                (true, false) => cl.at(covered.i1, covered.j0 + k),
                (false, true) => cl.at(covered.i0 + k, covered.j0 - 1),
                (false, false) => cl.at(covered.i0 + k, covered.j1),
            })
            .collect();
        let step = if east { 1 } else { cl.stride };
        let coarse_faces: Vec<usize> = ring
            .iter()
            .map(|&c| if low { c } else { c - step })
            .collect();
        let step = if east { 1 } else { fl.stride };
        let cells: Vec<usize> = (0..count * ratio)
            .map(|k| match (east, low) {
                (true, true) => fl.at(all.i0, all.j0 + k),
                (true, false) => fl.at(all.i1 - 1, all.j0 + k),
                (false, true) => fl.at(all.i0 + k, all.j0),
                (false, false) => fl.at(all.i0 + k, all.j1 - 1),
            })
            .collect();
        let outside = |c: usize| if low { c - step } else { c + step };
        let depth = cells
            .iter()
            .enumerate()
            .map(|(k, &c)| {
                let (a, b) = (coarse.depth[ring[k / ratio]].f64(), fine.depth[c].f64());
                if a.min(b) < LEAST_DEPTH_M {
                    T::ZERO
                } else {
                    T::of((a + b) / 2.0)
                }
            })
            .collect();
        let turn = Turn::new(
            coarse,
            fine,
            &ring,
            &coarse_faces,
            &cells,
            (east, low),
            steps,
        );
        let water = |k: usize| coarse.depth[ring[k]].f64() >= LEAST_DEPTH_M;
        let along = (0..count)
            .map(|k| {
                let (a, b) = (k.saturating_sub(1), (k + 1).min(count - 1));
                let weight = if b > a && water(a) && water(b) && water(k) {
                    1.0 / (b - a) as f64
                } else {
                    0.0
                };
                (a, b, T::of(weight))
            })
            .collect();
        let gains = ring
            .iter()
            .map(|&c| {
                let w = &coarse.rows[c / cl.stride];
                let g = match (east, low) {
                    (true, _) => w.rx,
                    (false, true) => w.rn,
                    (false, false) => w.rs,
                };
                T::of(g.f64() / steps as f64)
            })
            .collect();
        Side {
            east,
            eta: vec![T::ZERO; count],
            held: vec![T::ZERO; count],
            gain: T::of(1.0 / ratio as f64),
            gains,
            along,
            sum: vec![T::ZERO; count],
            coarse: coarse_faces,
            faces: cells
                .iter()
                .map(|&c| if low { c - step } else { c })
                .collect(),
            ghosts: cells.iter().map(|&c| outside(c)).collect(),
            rows: cells.iter().map(|&c| c / fl.stride).collect(),
            cells,
            depth,
            inwards: if low { step as isize } else { -(step as isize) },
            turn,
            into: if low { T::ONE } else { -T::ONE },
            ring,
        }
    }

    /// See [`super::Nest::begin`].
    pub fn begin(
        &mut self,
        coarse: &View<'_, T>,
        waves: &Waves<T>,
        fine: &mut [&mut Waves<T>; 2],
        (ratio, steps): (usize, usize),
    ) {
        let s = coarse.layout.stride;
        let share = T::of(1.0 / steps as f64);
        self.sum.fill(T::ZERO);
        for (k, &c) in self.ring.iter().enumerate() {
            let w = &coarse.rows[c / s];
            self.eta[k] = waves.eta[c];
            let border = self.coarse[k];
            let m = |f: usize| {
                if self.east && f == border {
                    T::ZERO
                } else {
                    waves.m[f]
                }
            };
            let n = |f: usize| {
                if !self.east && f == border {
                    T::ZERO
                } else {
                    waves.n[f]
                }
            };
            self.held[k] = -(w.rx * (m(c) - m(c - 1)) + (w.rn * n(c) - w.rs * n(c - s))) * share;
        }
        for (held, outer) in self.turn.held.iter_mut().zip(&self.turn.outer) {
            let along = if self.east { &waves.n } else { &waves.m };
            *held = outer[0].1 * along[outer[0].0] + outer[1].1 * along[outer[1].0];
        }
        // What advection finds outside the border.
        for (k, &g) in self.ghosts.iter().enumerate() {
            let c = self.ring[k / ratio];
            let x = T::of(((k % ratio) as f64 + 1.0) / ratio as f64);
            let (across, beside, back) = if self.east {
                (&waves.m, &waves.n, s)
            } else {
                (&waves.n, &waves.m, 1)
            };
            let near = beside[c - back] + x * (beside[c] - beside[c - back]);
            // The flux on the far side of the ring cell.
            let far = if self.into > T::ZERO {
                c - if self.east { 1 } else { s }
            } else {
                c
            };
            let beyond = if self.into > T::ZERO {
                g.wrapping_add_signed(-self.inwards)
            } else {
                g
            };
            for f in fine.iter_mut() {
                let (a, b) = if self.east {
                    (&mut f.m, &mut f.n)
                } else {
                    (&mut f.n, &mut f.m)
                };
                a[beyond] = across[far];
                b[g] = near;
            }
        }
    }

    /// See [`super::Nest::step`].
    pub fn step(&mut self, fine: &View<'_, T>, old: &Waves<T>, new: &mut Waves<T>, ratio: usize) {
        let width = T::of(2.0 / (ratio as f64 + 1.0));
        let half = T::of(0.5);
        let damping = T::of(DAMPING);
        let before = self.eta.clone();
        let back = self.back(old, ratio);
        for (k, &flux) in back.iter().enumerate() {
            self.sum[k] += flux;
            self.eta[k] = self.eta[k] + self.held[k] - self.into * self.gains[k] * flux;
        }
        for k in 0..self.faces.len() {
            let (outside, was) = (
                self.along(&self.eta, k, ratio),
                self.along(&before, k, ratio),
            );
            let (face, cell, ghost) = (self.faces[k], self.cells[k], self.ghosts[k]);
            let h = self.depth[k];
            if h <= T::ZERO {
                set(self.east, new, face, T::ZERO);
                continue;
            }
            new.eta[ghost] = outside;
            let inside = new.eta[cell];
            let w = &fine.rows[self.rows[k]];
            let slope = (inside - outside) + damping * ((inside - old.eta[cell]) - (outside - was));
            let d = match fine.friction {
                Some(_) => h + half * (inside + outside),
                None => h,
            };
            let (across, beside) = if self.east {
                (&old.m, &old.n)
            } else {
                (&old.n, &old.m)
            };
            let flux = across[face];
            let [a, b] = self.turn.inner[k];
            let turn = (a.1 * beside[a.0] + b.1 * beside[b.0]) + h * self.turn.held[k / ratio];
            let g = if self.east { w.gx } else { w.gy };
            let push = turn - self.into * width * g * d * slope;
            let new_flux = if d > T::of(DRY_M) {
                let rub = fine.friction.map_or(T::ZERO, |k| {
                    let y = d.inv_cbrt();
                    k * (flux / d).abs() * (y * y) * (y * y)
                });
                w.keep * (((T::ONE - rub).at_least(T::ZERO) * flux + push) / (T::ONE + rub))
            } else {
                T::ZERO
            };
            set(self.east, new, face, new_flux);
        }
    }

    /// The coarse surface `eta` at the fine face `k`.
    fn along(&self, eta: &[T], k: usize, ratio: usize) -> T {
        let (a, b, weight) = self.along[k / ratio];
        if weight > T::ZERO {
            eta[k / ratio] + offset::<T>(k, ratio) * weight * (eta[b] - eta[a])
        } else {
            eta[k / ratio]
        }
    }

    /// The flux through every coarse border face that the fine ones make: the
    /// transpose of [`Side::along`].
    fn back(&self, waves: &Waves<T>, ratio: usize) -> Vec<T> {
        let flux = if self.east { &waves.m } else { &waves.n };
        let mut out = vec![T::ZERO; self.ring.len()];
        for (k, block) in self.faces.chunks_exact(ratio).enumerate() {
            let (mut sum, mut moment) = (T::ZERO, T::ZERO);
            for (q, &f) in block.iter().enumerate() {
                sum += flux[f];
                moment += offset::<T>(q, ratio) * flux[f];
            }
            out[k] += sum * self.gain;
            let (a, b, weight) = self.along[k];
            out[b] += moment * weight * self.gain;
            out[a] += -(moment * weight * self.gain);
        }
        out
    }
}

/// Place of a fine face along its coarse one, −½ to ½.
fn offset<T: Real>(k: usize, ratio: usize) -> T {
    T::of(((k % ratio) as f64 + 0.5) / ratio as f64 - 0.5)
}

pub fn set<T>(east: bool, waves: &mut Waves<T>, face: usize, flux: T) {
    if east {
        waves.m[face] = flux;
    } else {
        waves.n[face] = flux;
    }
}
