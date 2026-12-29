//! The numbers of a grid that depend on the latitude only.

use super::layout::GHOST;
use super::real::Real;
use crate::grid::{EARTH_RADIUS_M, EARTH_ROTATION, GRAVITY, Geometry, Grid};

/// Factors of one row. "Face" is the northern face of the row.
#[derive(Clone, Copy, Debug)]
pub struct Row<T> {
    /// Δt over the width of a cell, and over its height with the width of the
    /// northern and southern face relative to that of the cell.
    pub rx: T,
    pub rn: T,
    pub rs: T,
    /// Δt over the width at the face, for what is carried east there.
    pub rx_face: T,
    /// g·Δt over the distance of the cell centres.
    pub gx: T,
    pub gy: T,
    /// Δt over the height of a cell.
    pub qy: T,
    /// f·Δt for the flux to the east: the parts of the northern and southern
    /// neighbours. Their weights make the work of the Coriolis force zero.
    pub fn_: T,
    pub fs: T,
    /// f·Δt at the face, for the flux to the north.
    pub ff: T,
    /// Keeps the speed of a turning current: Δt·f taken explicitly would make it
    /// grow by (f·Δt)²/2 a step.
    pub keep: T,
    /// Δt·tan(latitude)/R at the centre and at the face.
    pub tan: T,
    pub tan_face: T,
}

/// The rows of `grid` with the ghost rows, for a step of `dt` seconds.
pub fn rows<T: Real>(grid: &Grid, dt: f64, coriolis: bool) -> Vec<Row<T>> {
    let dy = grid.dy_m();
    (0..grid.ny + 2 * GHOST)
        .map(|j| {
            let y = grid.y0 + (j as f64 - GHOST as f64) * grid.step;
            let north = y + grid.step / 2.0;
            let south = y - grid.step / 2.0;
            let sphere = grid.geometry == Geometry::Spherical;
            let cos = |lat: f64| if sphere { lat.to_radians().cos() } else { 1.0 };
            let turn = |lat: f64| {
                if sphere && coriolis {
                    2.0 * EARTH_ROTATION * lat.to_radians().sin() * dt
                } else {
                    0.0
                }
            };
            let tan = |lat: f64| {
                if sphere {
                    dt * lat.to_radians().tan() / EARTH_RADIUS_M
                } else {
                    0.0
                }
            };
            let dx = dy * cos(y);
            Row {
                rx: T::of(dt / dx),
                rn: T::of(dt / dy * cos(north) / cos(y)),
                rs: T::of(dt / dy * cos(south) / cos(y)),
                rx_face: T::of(dt / (dy * cos(north))),
                gx: T::of(GRAVITY * dt / dx),
                gy: T::of(GRAVITY * dt / dy),
                qy: T::of(dt / dy),
                fn_: T::of(turn(north) * cos(north) / cos(y)),
                fs: T::of(turn(south) * cos(south) / cos(y)),
                ff: T::of(turn(north)),
                keep: T::of(1.0 / (1.0 + turn(y).powi(2)).sqrt()),
                tan: T::of(tan(y)),
                tan_face: T::of(tan(north)),
            }
        })
        .collect()
}

/// The Courant number of a step of one second in row `j` of the grid over water
/// of `depth` metres. The scheme is stable up to 1.
///
/// With square cells it is √(2·g·h)·Δt/Δx, the usual form for the leap-frog
/// scheme in two dimensions.
pub fn courant_rate(grid: &Grid, j: usize, depth: f64) -> f64 {
    let (dx, dy) = (grid.dx_m(j), grid.dy_m());
    (GRAVITY * depth.max(0.0) * (dx.powi(-2) + dy.powi(-2))).sqrt()
}
