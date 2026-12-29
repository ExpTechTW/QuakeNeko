//! The sea surface that a deformation of the sea floor makes.

mod kajiura;

use std::collections::BTreeMap;

use rayon::prelude::*;

use crate::Error;
use crate::fault::Fault;
use crate::grid::{Field, Grid};
use crate::okada;
use crate::solver::Motion;

/// Most parts of a source that move at times of their own. Each needs a field on
/// every grid.
const MOTIONS: usize = 16;

/// What the faults do on one grid.
#[derive(Clone, Debug)]
pub struct Deformation {
    /// Vertical motion of the ground, m, up is positive.
    pub uplift: Field,
    /// Surface of the sea right after it, m.
    pub surface: Field,
}

/// What the faults do on every grid of a run.
#[derive(Clone, Debug)]
pub struct Source {
    /// One for each grid, all faults together, whenever they slip.
    pub grids: Vec<Deformation>,
    /// One for each grid: the surface that the faults make which slip at once at
    /// the origin time.
    pub initial: Vec<Field>,
    /// The faults that slip later or slowly.
    pub motions: Vec<Motion>,
}

/// Deformation by all `faults` on the grid of `depth`.
pub fn deform(depth: &Field, faults: &[Fault], horizontal: bool, kajiura: bool) -> Deformation {
    let mut source = lift(&[(depth, None)], faults, horizontal, kajiura);
    source.pop().expect("one grid was asked for")
}

/// Deformation on nested grids, each given as its depth and the index of the grid
/// around it, which comes earlier. `progress` gets the faults done and the faults
/// in all between the steps of the work and may end it.
pub fn source(
    grids: &[(&Field, Option<usize>)],
    faults: &[Fault],
    horizontal: bool,
    kajiura: bool,
    progress: &mut dyn FnMut(u64, u64) -> Result<(), Error>,
) -> Result<Source, Error> {
    let still = || {
        grids
            .iter()
            .map(|(depth, _)| Field::new(depth.grid.clone(), 0.0))
            .collect::<Vec<_>>()
    };
    let mut all: Option<Vec<Deformation>> = None;
    let mut initial = None;
    let mut motions = Vec::new();
    let (mut done, total) = (0, faults.len() as u64);
    for (start_s, rise_s, faults) in timings(faults) {
        progress(done, total)?;
        done += faults.len() as u64;
        let part = lift(grids, &faults, horizontal, kajiura);
        let surfaces = part.iter().map(|d| d.surface.clone()).collect();
        if start_s <= 0.0 && rise_s <= 0.0 {
            initial = Some(surfaces);
        } else {
            motions.push(Motion {
                start_s,
                rise_s,
                uplift: surfaces,
            });
        }
        match &mut all {
            None => all = Some(part),
            Some(all) => {
                for (sum, d) in all.iter_mut().zip(&part) {
                    add(&mut sum.uplift.data, &d.uplift.data);
                    add(&mut sum.surface.data, &d.surface.data);
                }
            }
        }
    }
    progress(done, total)?;
    Ok(Source {
        grids: all.unwrap_or_else(|| {
            still()
                .into_iter()
                .map(|f| Deformation {
                    uplift: f.clone(),
                    surface: f,
                })
                .collect()
        }),
        initial: initial.unwrap_or_else(still),
        motions,
    })
}

fn add(sum: &mut [f32], more: &[f32]) {
    for (s, m) in sum.iter_mut().zip(more) {
        *s += m;
    }
}

/// Faults that slip together: start, duration, faults.
type Together = (f64, f64, Vec<Fault>);

/// The faults by the time they slip. When there are more than [`MOTIONS`] different
/// times, those that begin within the same seconds slip together, in the middle of
/// their times and for their mean duration.
fn timings(faults: &[Fault]) -> Vec<Together> {
    match rounded_times(faults) {
        None => groups(faults, |f| [f.start_s, f.rise_s].map(bits))
            .into_iter()
            .map(|f| (f[0].start_s.max(0.0), f[0].rise_s.max(0.0), f))
            .collect(),
        Some(step_s) => groups(faults, |f| [window(f, step_s), 0])
            .into_iter()
            .map(|f| {
                let weight = |f: &Fault| f.length_km * f.width_km * f.slip_m.abs() + 1e-9;
                let sum: f64 = f.iter().map(weight).sum();
                let mean = |v: &dyn Fn(&Fault) -> f64| {
                    f.iter().map(|f| v(f) * weight(f)).sum::<f64>() / sum
                };
                let rise = mean(&|f| f.rise_s.max(0.0));
                let middle = mean(&|f| f.start_s.max(0.0) + f.rise_s.max(0.0) / 2.0);
                ((middle - rise / 2.0).max(0.0), rise, f)
            })
            .collect(),
    }
}

/// The seconds within which faults have to begin to slip together, when they slip
/// at more than [`MOTIONS`] different times.
pub(crate) fn rounded_times(faults: &[Fault]) -> Option<f64> {
    if groups(faults, |f| [f.start_s, f.rise_s].map(bits)).len() <= MOTIONS {
        return None;
    }
    let fits = |step_s: &f64| groups(faults, |f| [window(f, *step_s), 0]).len() <= MOTIONS;
    let steps = std::iter::successors(Some(1.0f64), |s| Some((s * 1.25).ceil()));
    steps.into_iter().find(fits)
}

/// The bits of a positive number, which sort as the number does.
fn bits(t: f64) -> u64 {
    t.max(0.0).to_bits()
}

fn window(fault: &Fault, step_s: f64) -> u64 {
    (fault.start_s.max(0.0) / step_s) as u64
}

fn groups(faults: &[Fault], key: impl Fn(&Fault) -> [u64; 2]) -> Vec<Vec<Fault>> {
    let mut groups: BTreeMap<[u64; 2], Vec<Fault>> = BTreeMap::new();
    for f in faults {
        groups.entry(key(f)).or_default().push(f.clone());
    }
    groups.into_values().collect()
}

/// Deformation by faults that slip together.
fn lift(
    grids: &[(&Field, Option<usize>)],
    faults: &[Fault],
    horizontal: bool,
    kajiura: bool,
) -> Vec<Deformation> {
    let mut out: Vec<Deformation> = grids
        .iter()
        .map(|(depth, _)| {
            let motion = okada::displacement(&depth.grid, faults);
            let surface = raised(depth, &motion, horizontal);
            Deformation {
                uplift: Field {
                    grid: depth.grid.clone(),
                    data: motion.up,
                },
                surface: Field {
                    grid: depth.grid.clone(),
                    data: surface,
                },
            }
        })
        .collect();
    if kajiura {
        kajiura::filter(
            grids,
            &mut out.iter_mut().map(|d| &mut d.surface).collect::<Vec<_>>(),
        );
    }
    out
}

/// How much the sea floor rises at a fixed place, m; 0 on land, which pushes no
/// water.
///
/// The floor is at −H, with the depth H positive down. A particle that ends at
/// `x` came from `x − u`, so the floor there is now at −H(x − u) + w, which is
/// higher than before by w + u·∇H (Tanioka & Satake, 1996).
fn raised(depth: &Field, motion: &okada::Displacement, horizontal: bool) -> Vec<f32> {
    let grid = &depth.grid;
    let mut out = motion.up.clone();
    out.par_chunks_mut(grid.nx)
        .enumerate()
        .for_each(|(j, row)| {
            let (dx, dy) = (grid.dx_m(j) as f32, grid.dy_m() as f32);
            for (i, up) in row.iter_mut().enumerate() {
                if depth.at(i, j) <= 0.0 {
                    *up = 0.0;
                } else if horizontal {
                    let (east, north) = slope(depth, grid, i, j);
                    let k = j * grid.nx + i;
                    *up += motion.east[k] * east / dx + motion.north[k] * north / dy;
                }
            }
        });
    out
}

/// How much the depth grows to the east and to the north, per cell.
#[inline]
fn slope(depth: &Field, grid: &Grid, i: usize, j: usize) -> (f32, f32) {
    let (w, e) = (i.saturating_sub(1), (i + 1).min(grid.nx - 1));
    let (s, n) = (j.saturating_sub(1), (j + 1).min(grid.ny - 1));
    (
        (depth.at(e, j) - depth.at(w, j)) / (e - w).max(1) as f32,
        (depth.at(i, n) - depth.at(i, s)) / (n - s).max(1) as f32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fault::FaultReference;

    fn thrust(lon: f64, lat: f64) -> Fault {
        Fault {
            lon,
            lat,
            depth_km: 15.0,
            reference: FaultReference::Centre,
            strike: 200.0,
            dip: 20.0,
            rake: 90.0,
            length_km: 80.0,
            width_km: 40.0,
            slip_m: 4.0,
            start_s: 0.0,
            rise_s: 0.0,
        }
    }

    fn volume(field: &Field) -> f64 {
        (0..field.grid.ny)
            .map(|j| {
                let sum: f64 = field.row(j).iter().map(|&v| f64::from(v)).sum();
                sum * field.grid.cell_area_m2(j)
            })
            .sum()
    }

    #[test]
    fn a_slope_that_moves_uphill_side_first_lowers_the_floor_behind_it() {
        // The floor rises to the east by 1 m in 20 m. When it moves 2 m to the
        // east, every place gets the floor that was 2 m to the west: 0.1 m lower.
        let grid = Grid::plane(0.0, 0.0, 500.0, 40, 30);
        let depth = Field::from_fn(grid.clone(), |x, _| 3000.0 - x / 20.0);
        let n = grid.len();
        let motion = okada::Displacement {
            east: vec![2.0; n],
            north: vec![0.0; n],
            up: vec![0.3; n],
        };
        for v in raised(&depth, &motion, true) {
            assert!((v - 0.2).abs() < 1e-3, "{v}");
        }
        assert!(raised(&depth, &motion, false).iter().all(|&v| v == 0.3));
        // To the north the floor falls: moving north brings higher ground.
        let depth = Field::from_fn(grid, |_, y| 3000.0 + y / 20.0);
        let motion = okada::Displacement {
            east: vec![0.0; n],
            north: vec![2.0; n],
            up: vec![0.0; n],
        };
        for v in raised(&depth, &motion, true) {
            assert!((v - 0.1).abs() < 1e-3, "{v}");
        }
    }

    #[test]
    fn a_moved_sea_mount_is_the_sea_mount_at_its_new_place() {
        // First order in the motion: compare with the exact shifted shape.
        let grid = Grid::plane(-40_000.0, -40_000.0, 400.0, 201, 201);
        let mount = |x: f64, y: f64| 4000.0 - 2500.0 * (-(x * x + y * y) / 1.5e8).exp();
        let depth = Field::from_fn(grid.clone(), mount);
        let (east, north) = (6.0, -3.0);
        let n = grid.len();
        let motion = okada::Displacement {
            east: vec![east; n],
            north: vec![north; n],
            up: vec![0.0; n],
        };
        let got = raised(&depth, &motion, true);
        let mut worst = 0.0f64;
        for j in 1..200 {
            for i in 1..200 {
                let (x, y) = (grid.x(i), grid.y(j));
                let exact = mount(x, y) - mount(x - f64::from(east), y - f64::from(north));
                worst = worst.max((f64::from(got[j * 201 + i]) - exact).abs());
            }
        }
        assert!(worst < 0.004, "{worst}");
    }

    #[test]
    fn land_rises_but_pushes_no_water() {
        let grid = Grid::spherical(141.0, 145.0, 36.0, 40.0, 15).unwrap();
        let depth = Field::from_fn(grid, |x, _| if x < 143.0 { -50.0 } else { 2000.0 });
        let d = deform(&depth, &[thrust(143.0, 38.0)], true, true);
        let land = |f: &Field| {
            (0..f.grid.len())
                .filter(|&k| depth.data[k] <= 0.0)
                .map(|k| f.data[k].abs())
                .fold(0.0, f32::max)
        };
        assert!(land(&d.uplift) > 0.5);
        assert_eq!(land(&d.surface), 0.0);
    }

    #[test]
    fn a_flat_floor_gives_the_uplift_to_the_surface() {
        let grid = Grid::spherical(141.0, 145.0, 36.0, 40.0, 15).unwrap();
        let depth = Field::new(grid, 3000.0);
        let d = deform(&depth, &[thrust(143.0, 38.0)], true, false);
        assert_eq!(d.uplift, d.surface);
        assert!(d.uplift.data.iter().copied().fold(0.0, f32::max) > 1.0);
    }

    #[test]
    fn faults_that_slip_later_become_motions() {
        let grid = Grid::spherical(141.0, 145.0, 36.0, 40.0, 10).unwrap();
        let depth = Field::from_fn(grid, |x, _| 1000.0 * (x - 140.0));
        let (now, mut later, mut slow) = (
            thrust(142.5, 38.0),
            thrust(143.0, 38.5),
            thrust(143.5, 37.5),
        );
        later.start_s = 60.0;
        slow.rise_s = 40.0;
        let faults = [now.clone(), later.clone(), later.clone(), slow];
        let s = source(&[(&depth, None)], &faults, true, true, &mut |_, _| Ok(())).unwrap();
        let times: Vec<_> = s.motions.iter().map(|m| (m.start_s, m.rise_s)).collect();
        assert_eq!(times, [(0.0, 40.0), (60.0, 0.0)]);
        assert_eq!(s.initial[0], deform(&depth, &[now], true, true).surface);
        // The parts add up to the whole.
        let together = deform(&depth, &faults, true, true);
        for (k, whole) in together.surface.data.iter().enumerate() {
            let parts: f32 =
                s.initial[0].data[k] + s.motions.iter().map(|m| m.uplift[0].data[k]).sum::<f32>();
            assert!((parts - whole).abs() < 2e-3, "{parts} {whole}");
            assert!((parts - s.grids[0].surface.data[k]).abs() < 1e-5);
            assert!((s.grids[0].uplift.data[k] - together.uplift.data[k]).abs() < 1e-5);
        }
    }

    #[test]
    fn many_different_times_are_rounded() {
        let faults: Vec<Fault> = (0..200)
            .map(|k| Fault {
                start_s: f64::from(k) * 0.9,
                rise_s: 7.0,
                ..thrust(143.0, 38.0)
            })
            .collect();
        let groups = timings(&faults);
        assert!(groups.len() <= MOTIONS && groups.len() > MOTIONS / 2 - 1);
        let step = rounded_times(&faults).unwrap();
        for (start_s, rise_s, group) in &groups {
            assert!((rise_s - 7.0).abs() < 1e-9);
            assert!(group.iter().all(|f| (f.start_s - start_s).abs() <= step));
        }
        assert_eq!(groups.iter().map(|g| g.2.len()).sum::<usize>(), 200);
        assert_eq!(timings(&faults[..5]).len(), 5);
        assert_eq!(rounded_times(&faults[..5]), None);
        // The shortest that is enough: 180 s in 16 parts.
        assert!((11.3..14.0).contains(&step), "{step}");
    }

    #[test]
    fn a_source_can_be_stopped() {
        let depth = Field::new(Grid::spherical(141.0, 145.0, 36.0, 40.0, 5).unwrap(), 100.0);
        let stopped = source(
            &[(&depth, None)],
            &[thrust(143.0, 38.0)],
            true,
            true,
            &mut |_, _| Err(Error::Cancelled),
        );
        assert!(matches!(stopped, Err(Error::Cancelled)));
        let none = source(&[(&depth, None)], &[], true, true, &mut |_, _| Ok(())).unwrap();
        assert!(none.motions.is_empty() && none.initial[0].data.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn the_filter_keeps_the_volume_over_a_rough_floor() {
        let grid = Grid::spherical(140.0, 146.0, 35.0, 41.0, 30).unwrap();
        let depth = Field::from_fn(grid, |x, y| {
            let (a, b) = ((x * 9.0).sin(), (y * 13.0).cos());
            (x - 141.0) * 1800.0 + 700.0 * a * b
        });
        let fault = [thrust(143.0, 38.0)];
        let (raw, smooth) = (
            deform(&depth, &fault, true, false).surface,
            deform(&depth, &fault, true, true).surface,
        );
        let gross: f64 = volume(&Field {
            grid: raw.grid.clone(),
            data: raw.data.iter().map(|v| v.abs()).collect(),
        });
        let lost = (volume(&raw) - volume(&smooth)).abs() / gross;
        println!("volume changed by {lost:.1e} of what was moved");
        assert!(lost < 1e-4, "{lost}");
        let top = |f: &Field| f.data.iter().copied().fold(0.0, f32::max);
        assert!(top(&smooth) < 0.98 * top(&raw));
    }
}
