//! The cells of a coarse grid under a finer one: where they are, how deep they are,
//! and what they show.

use super::super::layout::{GHOST, Layout, Waves, Window};
use super::super::real::Real;
use super::{Nest, View};
use crate::grid::Grid;
use crate::{Error, solver::Level};

/// Where the grid `inner` lies in `outer`: the cells it covers and how many of
/// its cells make one of theirs.
pub fn place(outer: &Grid, inner: &Grid) -> Result<(Window, usize), Error> {
    let bad = |what: &str| Error::Input("grids", what.into());
    if outer.geometry != inner.geometry {
        return Err(bad("a grid and the one in it have different coordinates"));
    }
    let ratio = (outer.step / inner.step).round();
    if ratio < 1.0 || (outer.step / inner.step - ratio).abs() > 1e-6 * ratio {
        return Err(bad(
            "the cells of a grid are not a whole number of cells of the one in it",
        ));
    }
    let r = ratio as usize;
    let (west, _, south, _) = inner.edges();
    let (w, _, s, _) = outer.edges();
    let i = (outer.wrap(west + inner.step / 2.0) - inner.step / 2.0 - w) / outer.step;
    let j = (south - s) / outer.step;
    let whole = |v: f64| (v - v.round()).abs() < 1e-3;
    if !whole(i) || !whole(j) || !inner.nx.is_multiple_of(r) || !inner.ny.is_multiple_of(r) {
        return Err(bad(
            "a grid does not begin and end at cells of the one around it",
        ));
    }
    let (i, j) = (i.round(), j.round());
    let (nx, ny) = (inner.nx / r, inner.ny / r);
    // The ring around the inner grid must not be the edge of the outer one.
    if i < 2.0 || j < 2.0 || i as usize + nx + 2 > outer.nx || j as usize + ny + 2 > outer.ny {
        return Err(bad(
            "a grid is less than two cells inside the one around it",
        ));
    }
    let (i, j) = (i as usize + GHOST, j as usize + GHOST);
    let window = Window {
        i0: i,
        i1: i + nx,
        j0: j,
        j1: j + ny,
    };
    Ok((window, r))
}

/// The covered cells keep only their outermost ring in the coarse grid; the rest
/// becomes land there.
pub fn hide_covered(depth: &mut [f32], nx: usize, covered: &Window, land: f32) {
    for j in covered.j0 + 1..covered.j1.saturating_sub(1) {
        for i in covered.i0 + 1..covered.i1.saturating_sub(1) {
            depth[(j - GHOST) * nx + i - GHOST] = land;
        }
    }
}

/// Gives the outermost covered cells the mean depth of the finer cells with water
/// in them. The coarse grid must not take a cell for dry that the finer one lets
/// water flow out of.
pub fn agree<T: Real>(
    coarse: &mut [T],
    layout: &Layout,
    (covered, ratio): (Window, usize),
    fine: &[T],
    fine_layout: &Layout,
) {
    for j in covered.j0..covered.j1 {
        for i in covered.i0..covered.i1 {
            let ring =
                i == covered.i0 || i + 1 == covered.i1 || j == covered.j0 || j + 1 == covered.j1;
            if !ring {
                continue;
            }
            let (x, y) = (
                GHOST + (i - covered.i0) * ratio,
                GHOST + (j - covered.j0) * ratio,
            );
            let wet: Vec<f64> = (0..ratio * ratio)
                .map(|q| fine[fine_layout.at(x + q % ratio, y + q / ratio)].f64())
                .filter(|&d| d > 0.0)
                .collect();
            if !wet.is_empty() {
                coarse[layout.at(i, j)] = T::of(wet.iter().sum::<f64>() / wet.len() as f64);
            }
        }
    }
}

/// Checks that no two grids of one parent touch.
pub fn apart(levels: &[Level], covered: &[Option<Window>]) -> Result<(), Error> {
    for (a, wa) in covered.iter().enumerate() {
        for (b, wb) in covered.iter().enumerate().skip(a + 1) {
            let (Some(wa), Some(wb)) = (wa, wb) else {
                continue;
            };
            let clear = wa.i1 + 2 <= wb.i0
                || wb.i1 + 2 <= wa.i0
                || wa.j1 + 2 <= wb.j0
                || wb.j1 + 2 <= wa.j0;
            if levels[a].parent == levels[b].parent && !clear {
                return Err(Error::Input(
                    "grids",
                    "two grids in the same one touch".into(),
                ));
            }
        }
    }
    Ok(())
}

/// What the finer grid says about the coarse cells it covers: the mean surface
/// over its wet cells, `NAN` where all are dry.
pub fn mean_surface<T: Real>(
    ratio: usize,
    fine: &Layout,
    eta: &[T],
    wet: impl Fn(usize) -> bool,
    i: usize,
    j: usize,
) -> f32 {
    let (mut sum, mut count) = (0.0, 0.0);
    for b in 0..ratio {
        let at = fine.at(GHOST + i * ratio, GHOST + j * ratio + b);
        for (k, e) in eta.iter().enumerate().skip(at).take(ratio) {
            if wet(k) {
                sum += e.f64();
                count += 1.0;
            }
        }
    }
    if count > 0.0 {
        (sum / count) as f32
    } else {
        f32::NAN
    }
}

/// Fills the outermost covered cells of a coarse grid with the means of the finer
/// one: advection outside the border looks at them.
pub fn fill_strip<T: Real>(
    nest: &Nest<T>,
    coarse: &View<'_, T>,
    waves: &mut Waves<T>,
    fine: &View<'_, T>,
    from: &Waves<T>,
) {
    let (c, r) = (&nest.covered, nest.ratio);
    let (cl, fl) = (&coarse.layout, &fine.layout);
    let share = T::of(1.0 / r as f64);
    let mut cell = |i: usize, j: usize| {
        let k = cl.at(i, j);
        if coarse.depth[k] <= T::ZERO {
            return;
        }
        let (fi, fj) = (GHOST + (i - c.i0) * r, GHOST + (j - c.j0) * r);
        let mean = mean_surface(
            r,
            fl,
            &from.eta,
            |k| fine.depth[k] > T::ZERO,
            i - c.i0,
            j - c.j0,
        );
        if !mean.is_nan() {
            waves.eta[k] = T::of(f64::from(mean)).at_least(-coarse.depth[k]);
        }
        let (mut m, mut n) = (T::ZERO, T::ZERO);
        for q in 0..r {
            m += from.m[fl.at(fi + r - 1, fj + q)];
            n += from.n[fl.at(fi + q, fj + r - 1)];
        }
        // The border faces themselves are set by `Nest::end`.
        if i + 1 < c.i1 {
            waves.m[k] = m * share;
        }
        if j + 1 < c.j1 {
            waves.n[k] = n * share;
        }
    };
    for j in c.j0..c.j1 {
        cell(c.i0, j);
        cell(c.i1 - 1, j);
    }
    for i in c.i0..c.i1 {
        cell(i, c.j0);
        cell(i, c.j1 - 1);
    }
}
