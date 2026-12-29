//! Regular grids and the fields on them.

use crate::Error;

/// Mean Earth radius in metres, as `qn_core::geo::EARTH_RADIUS_KM`.
pub const EARTH_RADIUS_M: f64 = qn_core::geo::EARTH_RADIUS_KM * 1000.0;
/// Standard gravity, m/s².
pub const GRAVITY: f64 = 9.81;
/// Angular velocity of the Earth, rad/s.
pub const EARTH_ROTATION: f64 = 7.292_115e-5;

/// What the coordinates of a [`Grid`] are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Geometry {
    /// Degrees of longitude and latitude.
    Spherical,
    /// Metres; `x0`/`y0` too. For analytic and laboratory cases.
    Plane,
}

/// Square cells on a regular grid. `x0`, `y0` is the centre of the first cell,
/// the south-western one; rows run from south to north, columns from west to
/// east. Longitudes may pass 180°.
#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    pub x0: f64,
    pub y0: f64,
    pub step: f64,
    pub nx: usize,
    pub ny: usize,
    pub geometry: Geometry,
}

impl Grid {
    /// The spherical grid whose cells fill `west..east` × `south..north`,
    /// `per_degree` cells to a degree. The edges are moved outwards to whole
    /// cells counted from 0°, so grids of the same area and different steps
    /// share their edges when one step divides the other.
    pub fn spherical(
        west: f64,
        east: f64,
        south: f64,
        north: f64,
        per_degree: u32,
    ) -> Result<Self, Error> {
        let n = f64::from(per_degree);
        let valid = per_degree > 0
            && [west, east, south, north].iter().all(|v| v.is_finite())
            && west < east
            && east - west <= 360.0
            && south < north
            && south >= -89.0
            && north <= 89.0;
        if !valid {
            return Err(Error::Input(
                "area",
                format!("{west}..{east} E, {south}..{north} N at {per_degree} per degree"),
            ));
        }
        let outwards = 1e-6;
        let i0 = (west * n + outwards).floor();
        let i1 = (east * n - outwards).ceil();
        let j0 = (south * n + outwards).floor();
        let j1 = (north * n - outwards).ceil();
        Ok(Self {
            x0: (i0 + 0.5) / n,
            y0: (j0 + 0.5) / n,
            step: 1.0 / n,
            nx: (i1 - i0) as usize,
            ny: (j1 - j0) as usize,
            geometry: Geometry::Spherical,
        })
    }

    /// A plane grid with cells of `step` metres whose first cell centre is at
    /// (`x0`, `y0`).
    pub fn plane(x0: f64, y0: f64, step: f64, nx: usize, ny: usize) -> Self {
        Self {
            x0,
            y0,
            step,
            nx,
            ny,
            geometry: Geometry::Plane,
        }
    }

    pub fn len(&self) -> usize {
        self.nx * self.ny
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Centre of column `i`.
    pub fn x(&self, i: usize) -> f64 {
        self.x0 + i as f64 * self.step
    }

    /// Centre of row `j`.
    pub fn y(&self, j: usize) -> f64 {
        self.y0 + j as f64 * self.step
    }

    /// Outer edges: west, east, south, north.
    pub fn edges(&self) -> (f64, f64, f64, f64) {
        let half = self.step / 2.0;
        (
            self.x0 - half,
            self.x(self.nx - 1) + half,
            self.y0 - half,
            self.y(self.ny - 1) + half,
        )
    }

    /// The longitude equal to `x` that is nearest to the middle of the grid.
    pub fn wrap(&self, x: f64) -> f64 {
        if self.geometry == Geometry::Plane {
            return x;
        }
        let middle = self.x0 + (self.nx - 1) as f64 * self.step / 2.0;
        x + 360.0 * ((middle - x) / 360.0).round()
    }

    /// The cell that holds (`x`, `y`), as (column, row).
    pub fn cell(&self, x: f64, y: f64) -> Option<(usize, usize)> {
        let i = ((self.wrap(x) - self.x0) / self.step).round();
        let j = ((y - self.y0) / self.step).round();
        (i >= 0.0 && j >= 0.0 && i < self.nx as f64 && j < self.ny as f64)
            .then_some((i as usize, j as usize))
    }

    /// Width of a cell of row `j` from west to east, in metres.
    pub fn dx_m(&self, j: usize) -> f64 {
        match self.geometry {
            Geometry::Spherical => {
                EARTH_RADIUS_M * self.step.to_radians() * self.y(j).to_radians().cos()
            }
            Geometry::Plane => self.step,
        }
    }

    /// Height of a cell from south to north, in metres.
    pub fn dy_m(&self) -> f64 {
        match self.geometry {
            Geometry::Spherical => EARTH_RADIUS_M * self.step.to_radians(),
            Geometry::Plane => self.step,
        }
    }

    /// Area of a cell of row `j` in m².
    pub fn cell_area_m2(&self, j: usize) -> f64 {
        self.dx_m(j) * self.dy_m()
    }
}

/// One value per cell, row by row from the south-west.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub grid: Grid,
    pub data: Vec<f32>,
}

impl Field {
    pub fn new(grid: Grid, value: f32) -> Self {
        let data = vec![value; grid.len()];
        Self { grid, data }
    }

    pub fn from_fn(grid: Grid, f: impl Fn(f64, f64) -> f64) -> Self {
        let data = (0..grid.ny)
            .flat_map(|j| (0..grid.nx).map(move |i| (i, j)))
            .map(|(i, j)| f(grid.x(i), grid.y(j)) as f32)
            .collect();
        Self { grid, data }
    }

    pub fn at(&self, i: usize, j: usize) -> f32 {
        self.data[j * self.grid.nx + i]
    }

    pub fn at_mut(&mut self, i: usize, j: usize) -> &mut f32 {
        &mut self.data[j * self.grid.nx + i]
    }

    pub fn row(&self, j: usize) -> &[f32] {
        &self.data[j * self.grid.nx..(j + 1) * self.grid.nx]
    }

    /// Bilinear value at (`x`, `y`); the edge value within half a cell of the
    /// edge, `None` outside.
    pub fn interpolate(&self, x: f64, y: f64) -> Option<f64> {
        self.grid.cell(x, y)?;
        let split = |v: f64, n: usize| {
            let v = v.clamp(0.0, (n - 1) as f64);
            let k = (v.floor() as usize).min(n.saturating_sub(2));
            (k, v - k as f64)
        };
        let (i, fx) = split(
            (self.grid.wrap(x) - self.grid.x0) / self.grid.step,
            self.grid.nx,
        );
        let (j, fy) = split((y - self.grid.y0) / self.grid.step, self.grid.ny);
        let (i2, j2) = ((i + 1).min(self.grid.nx - 1), (j + 1).min(self.grid.ny - 1));
        let v = |i, j| f64::from(self.at(i, j));
        Some(
            (v(i, j) * (1.0 - fx) + v(i2, j) * fx) * (1.0 - fy)
                + (v(i, j2) * (1.0 - fx) + v(i2, j2) * fx) * fy,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grids_of_one_area_share_their_edges() {
        let coarse = Grid::spherical(119.9, 150.0, 20.0, 45.95, 15).unwrap();
        let fine = Grid::spherical(119.9, 150.0, 20.0, 45.95, 60).unwrap();
        assert!((coarse.edges().0 - (1798.0 / 15.0)).abs() < 1e-9);
        assert!(coarse.edges().0 <= fine.edges().0 && coarse.edges().3 >= fine.edges().3);
        assert_eq!(
            fine.nx,
            (150.0f64 * 60.0 - (119.9f64 * 60.0)).round() as usize
        );
    }

    #[test]
    fn an_area_that_is_no_area_is_refused() {
        assert!(Grid::spherical(130.0, 120.0, 20.0, 30.0, 15).is_err());
        assert!(Grid::spherical(120.0, 130.0, 20.0, 90.0, 15).is_err());
        assert!(Grid::spherical(120.0, 130.0, 20.0, f64::NAN, 15).is_err());
    }

    #[test]
    fn a_cell_is_found_on_both_sides_of_the_date_line() {
        let g = Grid::spherical(170.0, 190.0, -10.0, 10.0, 4).unwrap();
        assert_eq!(g.cell(-179.9, 0.1), g.cell(180.1, 0.1));
        assert_eq!(g.cell(169.0, 0.0), None);
    }

    #[test]
    fn interpolation_is_exact_for_a_plane() {
        let f = Field::from_fn(
            Grid::spherical(120.0, 122.0, 22.0, 24.0, 10).unwrap(),
            |x, y| 3.0 * x - 2.0 * y,
        );
        let v = f.interpolate(121.234, 23.456).unwrap();
        assert!((v - (3.0 * 121.234 - 2.0 * 23.456)).abs() < 1e-3, "{v}");
        assert!(f.interpolate(125.0, 23.0).is_none());
    }

    #[test]
    fn the_cells_of_the_sphere_have_its_area() {
        let g = Grid::spherical(0.0, 360.0, -89.0, 89.0, 1).unwrap();
        let sum: f64 = (0..g.ny).map(|j| g.cell_area_m2(j) * g.nx as f64).sum();
        let exact = 4.0 * std::f64::consts::PI * EARTH_RADIUS_M.powi(2) * 89f64.to_radians().sin();
        assert!((sum / exact - 1.0).abs() < 1e-4, "{}", sum / exact);
    }
}
