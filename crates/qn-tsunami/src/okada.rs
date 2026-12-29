//! Deformation of the surface of a half-space by a rectangular fault (Okada, 1985).

use qn_core::geo::EARTH_RADIUS_KM;
use rayon::prelude::*;

use crate::fault::{Fault, FaultReference};
use crate::grid::{Geometry, Grid};

/// μ/(λ+μ) of a Poisson solid.
const ALPHA: f64 = 0.5;
/// Below this cosine of the dip the fault counts as vertical: the general terms
/// lose digits as 1/cos², the vertical ones are wrong by cos.
const VERTICAL: f64 = 1e-5;

/// A rectangle with uniform slip in Okada's coordinates: the origin is at the
/// surface above the lower edge where the strike begins, `x` runs along the
/// strike and `y` to the left of it, against the dip.
#[derive(Clone, Copy, Debug)]
pub struct Rectangle {
    length: f64,
    width: f64,
    /// Depth of the lower edge.
    depth: f64,
    sin: f64,
    cos: f64,
    /// Left-lateral slip.
    strike_slip: f64,
    /// Up-dip slip of the hanging wall.
    dip_slip: f64,
}

impl Rectangle {
    /// Lengths share one unit; the displacement comes in the unit of the slip.
    pub fn new(
        length: f64,
        width: f64,
        lower_depth: f64,
        dip: f64,
        strike_slip: f64,
        dip_slip: f64,
    ) -> Self {
        let (sin, cos) = dip.to_radians().sin_cos();
        let (sin, cos) = if cos.abs() < VERTICAL {
            (1.0, 0.0)
        } else {
            (sin, cos)
        };
        Self {
            length,
            width,
            depth: lower_depth,
            sin,
            cos,
            strike_slip,
            dip_slip,
        }
    }

    /// Displacement of the surface at (`x`, `y`): along `x`, along `y` and up.
    pub fn displacement(&self, x: f64, y: f64) -> [f64; 3] {
        let p = y * self.cos + self.depth * self.sin;
        let q = y * self.sin - self.depth * self.cos;
        let mut u = [0.0; 3];
        for (xi, eta, sign) in [
            (x, p, 1.0),
            (x, p - self.width, -1.0),
            (x - self.length, p, -1.0),
            (x - self.length, p - self.width, 1.0),
        ] {
            let c = self.corner(xi, eta, q);
            for k in 0..3 {
                u[k] += sign * c[k];
            }
        }
        u.map(|v| -v / std::f64::consts::TAU)
    }

    /// The terms of equations 25 and 26 at one corner, with 28 and 29 for the
    /// parts that depend on the medium.
    #[inline]
    fn corner(&self, xi: f64, eta: f64, q: f64) -> [f64; 3] {
        let (sin, cos) = (self.sin, self.cos);
        let r2 = xi * xi + eta * eta + q * q;
        if r2 == 0.0 {
            return [0.0; 3];
        }
        let r = r2.sqrt();
        let y = eta * cos + q * sin;
        let d = eta * sin - q * cos;
        // R + η and R + ξ without the loss of digits on the negative side.
        let r_eta = if eta < 0.0 {
            (xi * xi + q * q) / (r - eta)
        } else {
            r + eta
        };
        let r_xi = if xi < 0.0 {
            (eta * eta + q * q) / (r - xi)
        } else {
            r + xi
        };
        let r_d = r + d;
        // Okada's rules for the singular lines: the fractions vanish there, and
        // ln(R+η) becomes −ln(R−η).
        let (per_eta, ln_eta) = if r_eta > 0.0 {
            (1.0 / r_eta, r_eta.ln())
        } else {
            (0.0, -(r - eta).ln())
        };
        let per_xi = if r_xi > 0.0 { 1.0 / r_xi } else { 0.0 };
        let angle = if q == 0.0 {
            0.0
        } else {
            (xi * eta / (q * r)).atan()
        };

        let (i1, i2, i3, i4, i5);
        if cos == 0.0 {
            i1 = -ALPHA / 2.0 * xi * q / (r_d * r_d);
            i3 = ALPHA / 2.0 * (eta / r_d + y * q / (r_d * r_d) - ln_eta);
            i4 = -ALPHA * q / r_d;
            i5 = -ALPHA * xi * sin / r_d;
        } else {
            let tan = sin / cos;
            i5 = if xi == 0.0 {
                0.0
            } else {
                let x = xi.hypot(q);
                ALPHA * 2.0 / cos
                    * ((eta * (x + q * cos) + x * (r + x) * sin) / (xi * (r + x) * cos)).atan()
            };
            i4 = ALPHA / cos * (r_d.ln() - sin * ln_eta);
            i3 = ALPHA * (y / (cos * r_d) - ln_eta) + tan * i4;
            i1 = -ALPHA / cos * xi / r_d - tan * i5;
        }
        i2 = -ALPHA * ln_eta - i3;

        let (s, t) = (self.strike_slip, self.dip_slip);
        let by_eta = q / r * per_eta;
        let by_xi = q / r * per_xi;
        [
            s * (xi * by_eta + angle + i1 * sin) + t * (q / r - i3 * sin * cos),
            s * (y * by_eta + q * cos * per_eta + i2 * sin)
                + t * (y * by_xi + cos * angle - i1 * sin * cos),
            s * (d * by_eta + q * sin * per_eta + i4 * sin)
                + t * (d * by_xi + sin * angle - i5 * sin * cos),
        ]
    }
}

/// A [`Fault`] on the sphere, ready to be asked at many places.
///
/// The half-space touches the sphere above the middle of the rectangle. Places
/// are laid on it by their great-circle distance and azimuth from there, and the
/// horizontal motion is turned back by the azimuth at the place. The strike line
/// keeps its length; across it distances grow by (r/R)²/6, which is 0.1 % at the
/// ends of a fault 1000 km long and 0.9 % at 1500 km from the middle.
#[derive(Clone, Copy, Debug)]
pub struct Rupture {
    geometry: Geometry,
    /// Middle of the rectangle, seen from above.
    pub lat: f64,
    pub lon: f64,
    /// Depth of the middle, km.
    pub depth_km: f64,
    /// Strike at the middle.
    pub strike: f64,
    rectangle: Rectangle,
    /// Half length and half width as seen from above, and depth of the upper
    /// edge, km.
    half: (f64, f64),
    top_km: f64,
    /// Sine and cosine of the strike, the latitude and the longitude.
    strike_unit: (f64, f64),
    lat_unit: (f64, f64),
    lon_unit: (f64, f64),
}

/// A place in the form the many evaluations need: on the sphere sine and cosine
/// of latitude and longitude, on a plane metres.
#[derive(Clone, Copy)]
struct Place {
    lat: (f64, f64),
    lon: (f64, f64),
}

impl Place {
    fn new(geometry: Geometry, x: f64, y: f64) -> Self {
        Self {
            lat: axis(geometry, y),
            lon: axis(geometry, x),
        }
    }
}

fn axis(geometry: Geometry, v: f64) -> (f64, f64) {
    match geometry {
        Geometry::Spherical => v.to_radians().sin_cos(),
        Geometry::Plane => (v, 0.0),
    }
}

/// Position of a place in kilometres east and north of the origin, and the
/// directions (sine and cosine of the azimuth) of the line between them at both
/// ends.
struct Offset {
    east: f64,
    north: f64,
    here: (f64, f64),
    there: (f64, f64),
}

impl Rupture {
    /// On [`Geometry::Plane`] the longitude and latitude of the fault are metres,
    /// as those of the grid.
    pub fn new(fault: &Fault, geometry: Geometry) -> Self {
        let (sin_dip, cos_dip) = fault.dip.to_radians().sin_cos();
        let across = fault.width_km / 2.0 * cos_dip;
        let down = fault.width_km / 2.0 * sin_dip;
        let (along, right, below) = match fault.reference {
            FaultReference::Centre => (0.0, 0.0, 0.0),
            FaultReference::TopCentre => (0.0, across, down),
            FaultReference::TopCorner => (fault.length_km / 2.0, across, down),
        };
        let (lat, lon, strike) = go(fault, geometry, along, right);
        let depth_km = fault.depth_km + below;
        let (sin_rake, cos_rake) = fault.rake.to_radians().sin_cos();
        Self {
            geometry,
            lat,
            lon,
            depth_km,
            strike,
            rectangle: Rectangle::new(
                fault.length_km,
                fault.width_km,
                depth_km + down,
                fault.dip,
                fault.slip_m * cos_rake,
                fault.slip_m * sin_rake,
            ),
            half: (fault.length_km / 2.0, across),
            top_km: depth_km - down,
            strike_unit: strike.to_radians().sin_cos(),
            lat_unit: axis(geometry, lat),
            lon_unit: axis(geometry, lon),
        }
    }

    /// Dip in degrees.
    pub fn dip(&self) -> f64 {
        self.rectangle.sin.atan2(self.rectangle.cos).to_degrees()
    }

    /// Depth of the upper and the lower edge, km.
    pub fn depths_km(&self) -> (f64, f64) {
        (self.top_km, self.rectangle.depth)
    }

    /// Motion of the ground at a place in metres: east, north and up.
    pub fn at(&self, lat: f64, lon: f64) -> [f64; 3] {
        self.at_place(Place::new(self.geometry, lon, lat))
    }

    #[inline]
    fn offset(&self, place: Place) -> Offset {
        if self.geometry == Geometry::Plane {
            return Offset {
                east: (place.lon.0 - self.lon_unit.0) / 1000.0,
                north: (place.lat.0 - self.lat_unit.0) / 1000.0,
                here: (0.0, 1.0),
                there: (0.0, 1.0),
            };
        }
        let ((s1, c1), (s2, c2)) = (self.lat_unit, place.lat);
        let sin = place.lon.0 * self.lon_unit.1 - place.lon.1 * self.lon_unit.0;
        let cos = place.lon.1 * self.lon_unit.1 + place.lon.0 * self.lon_unit.0;
        let (a, b) = (c2 * sin, c1 * s2 - s1 * c2 * cos);
        let r = a.hypot(b);
        if r == 0.0 {
            return Offset {
                east: 0.0,
                north: 0.0,
                here: (0.0, 1.0),
                there: (0.0, 1.0),
            };
        }
        let scale = EARTH_RADIUS_KM * r.atan2(s1 * s2 + c1 * c2 * cos) / r;
        Offset {
            east: a * scale,
            north: b * scale,
            here: (a / r, b / r),
            there: (sin * c1 / r, (s2 * c1 * cos - c2 * s1) / r),
        }
    }

    /// Along the strike and to the left of it, from the middle, km.
    #[inline]
    fn along_and_left(&self, o: &Offset) -> (f64, f64) {
        let (sin, cos) = self.strike_unit;
        (o.east * sin + o.north * cos, o.north * sin - o.east * cos)
    }

    #[inline]
    fn at_place(&self, place: Place) -> [f64; 3] {
        let o = self.offset(place);
        let (x, y) = self.along_and_left(&o);
        let [ux, uy, up] = self
            .rectangle
            .displacement(x + self.half.0, y + self.half.1);
        let (sin, cos) = self.strike_unit;
        let (east, north) = (ux * sin - uy * cos, ux * cos + uy * sin);
        // The part along the great circle and the part across it keep their
        // names at the far end; only the azimuth of the circle is another one.
        let along = east * o.here.0 + north * o.here.1;
        let across = east * o.here.1 - north * o.here.0;
        [
            along * o.there.0 + across * o.there.1,
            along * o.there.1 - across * o.there.0,
            up,
        ]
    }

    /// A distance in km that no point of the rectangle is nearer than.
    fn clearance_km(&self, place: Place) -> f64 {
        let (x, y) = self.along_and_left(&self.offset(place));
        let (dx, dy) = (
            (x.abs() - self.half.0).max(0.0),
            (y.abs() - self.half.1).max(0.0),
        );
        (dx * dx + dy * dy + self.top_km * self.top_km).sqrt()
    }
}

/// The place `along` km on the strike and `right` km down the dip from the
/// reference point of `fault`, and the strike there.
fn go(fault: &Fault, geometry: Geometry, along: f64, right: f64) -> (f64, f64, f64) {
    let distance = along.hypot(right);
    if distance == 0.0 {
        return (fault.lat, fault.lon, fault.strike);
    }
    let azimuth = fault.strike + right.atan2(along).to_degrees();
    if geometry == Geometry::Plane {
        let (sin, cos) = azimuth.to_radians().sin_cos();
        return (
            fault.lat + 1000.0 * distance * cos,
            fault.lon + 1000.0 * distance * sin,
            fault.strike,
        );
    }
    let (lat, lon) = qn_core::geo::destination(fault.lat, fault.lon, azimuth, distance);
    let (_, _, back) = qn_core::geo::distance_azimuth(fault.lat, fault.lon, lat, lon);
    let turn = back + 180.0 - azimuth;
    (lat, lon, (fault.strike + turn).rem_euclid(360.0))
}

/// Motion of the ground on a grid, one value for each cell as in
/// [`crate::Field`], metres.
#[derive(Clone, Debug)]
pub struct Displacement {
    pub east: Vec<f32>,
    pub north: Vec<f32>,
    pub up: Vec<f32>,
}

/// Cells of a side of the squares that far faults are interpolated on.
const TILE: usize = 16;
/// Points of a side at which such a square is evaluated.
const NODES: usize = 4;
/// How many sides of the square a fault has to be away. The displacement falls
/// with the square of the distance `r` from the rectangle, so a cubic through
/// Chebyshev points of a side `h` is wrong by less than 0.04 (h/r)⁴ of the value
/// for each direction: 0.1 % at this distance, and less farther away.
const FAR: f64 = 3.0;

/// The motion that all `faults` make together.
///
/// The exact formula is only needed near a fault. Elsewhere it is evaluated at
/// [`NODES`]² points of a square of cells and interpolated.
pub fn displacement(grid: &Grid, faults: &[Fault]) -> Displacement {
    let ruptures: Vec<Rupture> = faults
        .iter()
        .map(|f| Rupture::new(f, grid.geometry))
        .collect();
    let columns: Vec<(f64, f64)> = (0..grid.nx)
        .map(|i| axis(grid.geometry, grid.x(i)))
        .collect();
    let zeros = || vec![0.0f32; grid.len()];
    let mut out = Displacement {
        east: zeros(),
        north: zeros(),
        up: zeros(),
    };
    let rows = TILE * grid.nx;
    out.east
        .par_chunks_mut(rows)
        .zip(out.north.par_chunks_mut(rows))
        .zip(out.up.par_chunks_mut(rows))
        .enumerate()
        .for_each(|(band, ((east, north), up))| {
            let j0 = band * TILE;
            let ny = up.len() / grid.nx;
            for i0 in (0..grid.nx).step_by(TILE) {
                let tile = Tile {
                    i0,
                    j0,
                    nx: TILE.min(grid.nx - i0),
                    ny,
                };
                let values = tile.displacement(grid, &ruptures, &columns);
                for j in 0..ny {
                    let from = j * grid.nx + i0;
                    for (i, v) in values[j * tile.nx..][..tile.nx].iter().enumerate() {
                        east[from + i] = v[0] as f32;
                        north[from + i] = v[1] as f32;
                        up[from + i] = v[2] as f32;
                    }
                }
            }
        });
    out
}

/// A square of cells, smaller at the edges of the grid.
struct Tile {
    i0: usize,
    j0: usize,
    nx: usize,
    ny: usize,
}

impl Tile {
    fn displacement(
        &self,
        grid: &Grid,
        ruptures: &[Rupture],
        columns: &[(f64, f64)],
    ) -> Vec<[f64; 3]> {
        let mut out = vec![[0.0; 3]; self.nx * self.ny];
        let x = |t: f64| grid.x0 + (self.i0 as f64 + t) * grid.step;
        let y = |t: f64| grid.y0 + (self.j0 as f64 + t) * grid.step;
        let middle = (x((self.nx - 1) as f64 / 2.0), y((self.ny - 1) as f64 / 2.0));
        let middle = Place::new(grid.geometry, middle.0, middle.1);
        let side = |n: usize, cell_m: f64| n as f64 * cell_m / 1000.0;
        let (width, height) = (
            side(
                self.nx,
                grid.dx_m(self.j0).max(grid.dx_m(self.j0 + self.ny - 1)),
            ),
            side(self.ny, grid.dy_m()),
        );
        let (reach, half) = (FAR * width.max(height), width.hypot(height) / 2.0);
        let (far, near): (Vec<&Rupture>, Vec<&Rupture>) = ruptures
            .iter()
            .partition(|r| r.clearance_km(middle) - half >= reach);

        if self.nx * self.ny <= NODES * NODES {
            self.exact(grid, columns, &far, &mut out);
        } else if !far.is_empty() {
            let (across, up) = (nodes(self.nx), nodes(self.ny));
            let mut at = [[[0.0; 3]; NODES]; NODES];
            for (row, &v) in at.iter_mut().zip(&up) {
                for (value, &u) in row.iter_mut().zip(&across) {
                    let place = Place::new(grid.geometry, x(u), y(v));
                    for r in &far {
                        add(value, r.at_place(place));
                    }
                }
            }
            let (across, up) = (weights(self.nx), weights(self.ny));
            for (j, up) in up.iter().enumerate() {
                let mut line = [[0.0; 3]; NODES];
                for (row, w) in at.iter().zip(up) {
                    for (l, v) in line.iter_mut().zip(row) {
                        add(l, v.map(|v| v * w));
                    }
                }
                for (i, across) in across.iter().enumerate() {
                    for (v, w) in line.iter().zip(across) {
                        add(&mut out[j * self.nx + i], v.map(|v| v * w));
                    }
                }
            }
        }
        self.exact(grid, columns, &near, &mut out);
        out
    }

    fn exact(
        &self,
        grid: &Grid,
        columns: &[(f64, f64)],
        ruptures: &[&Rupture],
        out: &mut [[f64; 3]],
    ) {
        if ruptures.is_empty() {
            return;
        }
        for (j, row) in out.chunks_mut(self.nx).enumerate() {
            let lat = axis(grid.geometry, grid.y(self.j0 + j));
            for (value, &lon) in row.iter_mut().zip(&columns[self.i0..]) {
                for r in ruptures {
                    add(value, r.at_place(Place { lat, lon }));
                }
            }
        }
    }
}

#[inline]
fn add(sum: &mut [f64; 3], v: [f64; 3]) {
    for (s, v) in sum.iter_mut().zip(v) {
        *s += v;
    }
}

/// Chebyshev points of a side of `n` cells, counted in cells from the centre of
/// the first one.
fn nodes(n: usize) -> [f64; NODES] {
    let (middle, half) = ((n - 1) as f64 / 2.0, n as f64 / 2.0);
    std::array::from_fn(|k| {
        let angle = (2 * k + 1) as f64 / (2 * NODES) as f64 * std::f64::consts::PI;
        middle - half * angle.cos()
    })
}

/// For each of `n` cells the weights of the values at [`nodes`].
fn weights(n: usize) -> Vec<[f64; NODES]> {
    let at = nodes(n);
    (0..n)
        .map(|i| {
            std::array::from_fn(|k| {
                (0..NODES)
                    .filter(|&m| m != k)
                    .map(|m| (i as f64 - at[m]) / (at[k] - at[m]))
                    .product()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{PI, TAU};

    /// Table 2 of Okada (1985): x, y, d, δ, then the motion by unit strike slip
    /// and by unit dip slip of a fault with L = 3 and W = 2.
    const TABLE_2: [([f64; 4], [f64; 3], [f64; 3]); 3] = [
        (
            [2.0, 3.0, 4.0, 70.0],
            [-8.689e-3, -4.298e-3, -2.747e-3],
            [-4.682e-3, -3.527e-2, -3.564e-2],
        ),
        ([0.0, 0.0, 4.0, 90.0], [0.0, 5.253e-3, 0.0], [0.0; 3]),
        ([0.0, 0.0, 4.0, -90.0], [0.0, -1.303e-3, 0.0], [0.0; 3]),
    ];

    #[test]
    fn the_check_list_of_the_paper_is_met() {
        for ([x, y, d, dip], strike, dips) in TABLE_2 {
            for (slip, expected) in [((1.0, 0.0), strike), ((0.0, 1.0), dips)] {
                // At −90° the fault goes down from the depth `d`, not up.
                let mut r = Rectangle::new(3.0, 2.0, d, dip.abs(), slip.0, slip.1);
                r.sin *= dip.signum();
                let u = r.displacement(x, y);
                for k in 0..3 {
                    assert!(
                        (u[k] - expected[k]).abs() < 6e-6,
                        "{x} {y} {d} {dip}: {u:?}"
                    );
                }
            }
        }
    }

    /// Motion of the surface by a point source of unit potency at depth `d` below
    /// the origin (equations 8 to 10 of the paper).
    fn point(x: f64, y: f64, d: f64, dip: f64, strike_slip: f64, dip_slip: f64) -> [f64; 3] {
        let (sin, cos) = dip.to_radians().sin_cos();
        let (p, q) = (y * cos + d * sin, y * sin - d * cos);
        let r = (x * x + y * y + d * d).sqrt();
        let (r3, r5, rd) = (r.powi(3), r.powi(5), r + d);
        let cube = r3 * rd.powi(3);
        let i1 = ALPHA * y * (1.0 / (r * rd * rd) - x * x * (3.0 * r + d) / cube);
        let i2 = ALPHA * x * (1.0 / (r * rd * rd) - y * y * (3.0 * r + d) / cube);
        let i3 = ALPHA * x / r3 - i2;
        let i4 = -ALPHA * x * y * (2.0 * r + d) / (r3 * rd * rd);
        let i5 = ALPHA * (1.0 / (r * rd) - x * x * (2.0 * r + d) / (r3 * rd * rd));
        let (a, b) = (3.0 * x * q / r5, 3.0 * p * q / r5);
        [
            strike_slip * (x * a + i1 * sin) + dip_slip * (x * b - i3 * sin * cos),
            strike_slip * (y * a + i2 * sin) + dip_slip * (y * b - i1 * sin * cos),
            strike_slip * (d * a + i4 * sin) + dip_slip * (d * b - i5 * sin * cos),
        ]
        .map(|v| -v / TAU)
    }

    #[test]
    fn a_rectangle_is_the_sum_of_its_points() {
        let (length, width, depth) = (30.0, 18.0, 22.0);
        for dip in [0.0f64, 8.0, 45.0, 70.0, 90.0] {
            let (sin, cos) = dip.to_radians().sin_cos();
            for slip in [(1.0, 0.0), (0.0, 1.0), (0.6, -0.8)] {
                let r = Rectangle::new(length, width, depth, dip, slip.0, slip.1);
                for (x, y) in [(12.0, 5.0), (-7.0, 25.0), (40.0, -30.0), (15.0, 9.0)] {
                    // Midpoint rule: the error falls with the square of the step.
                    let sum = |n: usize| {
                        let (dl, dw) = (length / n as f64, width / n as f64);
                        let mut u = [0.0; 3];
                        for a in 0..n {
                            for b in 0..n {
                                let (l, w) = ((a as f64 + 0.5) * dl, (b as f64 + 0.5) * dw);
                                add(
                                    &mut u,
                                    point(x - l, y - w * cos, depth - w * sin, dip, slip.0, slip.1),
                                );
                            }
                        }
                        u.map(|v| v * dl * dw)
                    };
                    let (coarse, fine) = (sum(60), sum(120));
                    let exact = r.displacement(x, y);
                    for k in 0..3 {
                        let sum = (4.0 * fine[k] - coarse[k]) / 3.0;
                        assert!(
                            (sum - exact[k]).abs() < 1e-6,
                            "dip {dip} slip {slip:?} at {x} {y}: {sum} {}",
                            exact[k]
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_long_vertical_fault_moves_the_ground_as_a_screw_dislocation() {
        let r = Rectangle::new(2e6, 10.0, 15.0, 90.0, 1.0, 0.0);
        for y in [-40.0f64, -6.0, -0.5, 0.5, 6.0, 40.0] {
            let [along, _, up] = r.displacement(1e6, y);
            let exact = -((y / 5.0).atan() - (y / 15.0).atan()) / PI;
            assert!((along - exact).abs() < 1e-9, "{y}: {along} {exact}");
            assert!(up.abs() < 1e-9);
        }
    }

    /// Betti's theorem with the load of a very wide disc as the other state. Under
    /// it the vertical strain is twice each horizontal one, (1+ν)(1−2ν)/E per
    /// unit load, so the ground gains (1−2ν)/4 · potency · sin 2δ sin λ: an eighth
    /// in a Poisson solid.
    #[test]
    fn a_thrust_lifts_the_volume_that_reciprocity_gives() {
        for (dip, rake) in [(10.0f64, 90.0f64), (45.0, 90.0), (45.0, -60.0), (70.0, 0.0)] {
            let (s, c) = rake.to_radians().sin_cos();
            let r = Rectangle::new(20.0, 10.0, 15.0, dip, 3.0 * c, 3.0 * s);
            let centre = (10.0, 5.0 * dip.to_radians().cos());
            // Rings around the middle: the leading 1/r² part has no mean on them.
            let (rings, turns) = (4000, 180);
            let grow = (2e5f64 / 0.01).powf(1.0 / rings as f64);
            let mut volume = 0.0;
            for k in 0..rings {
                let (a, b) = (0.01 * grow.powi(k), 0.01 * grow.powi(k + 1));
                let radius = (a * b).sqrt();
                let mean = (0..turns)
                    .map(|t| {
                        let angle = f64::from(t) * TAU / f64::from(turns);
                        r.displacement(
                            centre.0 + radius * angle.cos(),
                            centre.1 + radius * angle.sin(),
                        )[2]
                    })
                    .sum::<f64>()
                    / f64::from(turns);
                volume += mean * PI * (b * b - a * a);
            }
            let exact = 600.0 / 8.0 * (2.0 * dip).to_radians().sin() * s;
            assert!(
                (volume - exact).abs() < 0.05,
                "{dip} {rake}: {volume} {exact}"
            );
        }
    }

    #[test]
    fn the_singular_lines_have_the_values_of_their_surroundings() {
        for dip in [0.0, 30.0, 90.0] {
            for slip in [(1.0, 0.0), (0.0, 1.0)] {
                let r = Rectangle::new(10.0, 6.0, 9.0, dip, slip.0, slip.1);
                let (sin, cos) = f64::to_radians(dip).sin_cos();
                // Above the ends of the fault, on the line of its upper and lower
                // edge, and where the plane of the fault meets the surface.
                let lines = [
                    (0.0, 2.0),
                    (10.0, 2.0),
                    (3.0, 6.0 * cos),
                    (0.0, 0.0),
                    (-5.0, if sin > 0.0 { 9.0 * cos / sin } else { 0.0 }),
                ];
                for (x, y) in lines {
                    let (at, near) = (r.displacement(x, y), r.displacement(x + 1e-7, y + 1e-7));
                    for k in 0..3 {
                        assert!(
                            at[k].is_finite() && (at[k] - near[k]).abs() < 1e-6,
                            "dip {dip} at {x} {y}: {at:?} {near:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_fault_that_breaks_the_surface_has_finite_motion_everywhere() {
        let r = Rectangle::new(10.0, 5.0, 5.0 * 40f64.to_radians().sin(), 40.0, 0.5, 2.0);
        let trace = 5.0 * 40f64.to_radians().cos();
        for x in [-3.0, 0.0, 4.0, 10.0, 12.0] {
            for y in [trace, trace - 1e-9, trace + 1e-9, 0.0] {
                let u = r.displacement(x, y);
                // Where the slip ends at the surface the solution itself grows
                // with the logarithm of the distance.
                let corner = y != 0.0 && (x == 0.0 || x == 10.0);
                let limit = if corner { 20.0 } else { 2.1 };
                assert!(u.iter().all(|v| v.abs() < limit), "{x} {y}: {u:?}");
            }
        }
        // Across the trace the ground steps by the slip vector.
        let (above, below) = (
            r.displacement(5.0, trace - 1e-9),
            r.displacement(5.0, trace + 1e-9),
        );
        let step: Vec<f64> = above.iter().zip(below).map(|(a, b)| a - b).collect();
        let (sin, cos) = 40f64.to_radians().sin_cos();
        for (got, expected) in step.iter().zip([0.5, 2.0 * cos, 2.0 * sin]) {
            assert!((got - expected).abs() < 1e-6, "{step:?}");
        }
    }

    #[test]
    fn a_nearly_vertical_fault_joins_the_vertical_one() {
        for slip in [(1.0, 0.0), (0.0, 1.0)] {
            let at =
                |dip| Rectangle::new(10.0, 6.0, 9.0, dip, slip.0, slip.1).displacement(3.0, 4.0);
            for off in [1e-2f64, 1e-3, 6e-4, 5e-4] {
                let (tilted, vertical) = (at(90.0 - off), at(90.0));
                for k in 0..3 {
                    let error = (tilted[k] - vertical[k]).abs();
                    assert!(error < off.to_radians() + 1e-6, "{off}: {error}");
                }
            }
        }
    }

    fn fault(lon: f64, lat: f64, reference: FaultReference) -> Fault {
        Fault {
            lon,
            lat,
            depth_km: 21.0,
            reference,
            strike: 193.0,
            dip: 14.0,
            rake: 81.0,
            length_km: 400.0,
            width_km: 150.0,
            slip_m: 20.0,
            start_s: 0.0,
            rise_s: 0.0,
        }
    }

    #[test]
    fn a_thrust_lifts_the_ground_above_its_upper_edge() {
        // Strike south, so the fault dips to the west and the edge is in the east.
        let r = Rupture::new(
            &fault(143.0, 38.0, FaultReference::Centre),
            Geometry::Spherical,
        );
        assert!(r.at(38.0, 143.6)[2] > 3.0);
        assert!(r.at(38.0, 141.8)[2] < -1.0);
        // The hanging wall goes east, over the plate that is thrust under it.
        assert!(r.at(38.0, 143.6)[0] > 3.0);
    }

    #[test]
    fn the_three_reference_points_describe_the_same_fault() {
        let centre = fault(143.0, 38.0, FaultReference::Centre);
        let (sin, cos) = centre.dip.to_radians().sin_cos();
        let there = |along: f64, up_dip: f64| {
            let azimuth = centre.strike - up_dip.atan2(along).to_degrees();
            let distance = along.hypot(up_dip);
            let (lat, lon) = qn_core::geo::destination(38.0, 143.0, azimuth, distance);
            let (_, _, back) = qn_core::geo::distance_azimuth(38.0, 143.0, lat, lon);
            (lat, lon, centre.strike + back + 180.0 - azimuth)
        };
        let reach = Rupture::new(&centre, Geometry::Spherical);
        for (reference, along) in [
            (FaultReference::TopCentre, 0.0),
            (FaultReference::TopCorner, -200.0),
        ] {
            let (lat, lon, strike) = there(along, 75.0 * cos);
            let other = Rupture::new(
                &Fault {
                    lat,
                    lon,
                    strike,
                    depth_km: 21.0 - 75.0 * sin,
                    reference,
                    ..centre.clone()
                },
                Geometry::Spherical,
            );
            assert!(qn_core::geo::distance_km(other.lat, other.lon, 38.0, 143.0) < 1e-6);
            assert!((other.strike - 193.0).abs() < 1e-9 && (other.depth_km - 21.0).abs() < 1e-9);
            for (a, b) in reach.at(39.0, 142.0).iter().zip(other.at(39.0, 142.0)) {
                assert!((a - b).abs() < 1e-6);
            }
        }
    }

    /// The same fault as one rectangle and as pieces along the great circle of
    /// its strike, each with its own tangent plane.
    #[test]
    fn a_long_fault_on_the_sphere_is_the_sum_of_short_ones() {
        let whole = Fault {
            length_km: 1000.0,
            width_km: 120.0,
            depth_km: 20.0,
            dip: 15.0,
            rake: 90.0,
            slip_m: 10.0,
            strike: 200.0,
            ..fault(143.0, 40.0, FaultReference::Centre)
        };
        let pieces: Vec<Rupture> = (0..40)
            .map(|k| {
                let along = (f64::from(k) - 19.5) * 25.0;
                let azimuth = if along < 0.0 { 20.0 } else { 200.0 };
                let (lat, lon) =
                    qn_core::geo::destination(whole.lat, whole.lon, azimuth, along.abs());
                let (_, _, back) = qn_core::geo::distance_azimuth(whole.lat, whole.lon, lat, lon);
                let strike = if along < 0.0 { back } else { back + 180.0 };
                let piece = Fault {
                    lat,
                    lon,
                    strike,
                    length_km: 25.0,
                    ..whole.clone()
                };
                Rupture::new(&piece, Geometry::Spherical)
            })
            .collect();
        let one = Rupture::new(&whole, Geometry::Spherical);
        let (mut worst, mut far) = (0.0f64, 0.0f64);
        for j in 0..60 {
            for i in 0..60 {
                let (lat, lon) = (30.0 + f64::from(j) / 3.0, 133.0 + f64::from(i) / 3.0);
                let mut sum = [0.0; 3];
                for p in &pieces {
                    add(&mut sum, p.at(lat, lon));
                }
                let u = one.at(lat, lon);
                let error = (0..3).map(|k| (u[k] - sum[k]).abs()).fold(0.0, f64::max);
                worst = worst.max(error);
                if one.clearance_km(Place::new(Geometry::Spherical, lon, lat)) > 300.0 {
                    far = far.max(error);
                }
            }
        }
        println!("1000 km fault, slip 10 m: worst {worst:.4} m, beyond 300 km {far:.4} m");
        assert!(worst < 0.04 && far < 0.001, "{worst} {far}");
    }

    #[test]
    fn interpolated_squares_agree_with_the_exact_formula() {
        for per_degree in [15, 60] {
            let grid = Grid::spherical(139.0, 149.3, 33.0, 43.1, per_degree).unwrap();
            let faults = [
                fault(143.0, 38.0, FaultReference::Centre),
                Fault {
                    length_km: 25.0,
                    width_km: 15.0,
                    depth_km: 5.0,
                    rake: 20.0,
                    dip: 60.0,
                    slip_m: 6.0,
                    ..fault(146.0, 35.0, FaultReference::Centre)
                },
            ];
            let fast = displacement(&grid, &faults);
            let exact: Vec<Rupture> = faults
                .iter()
                .map(|f| Rupture::new(f, Geometry::Spherical))
                .collect();
            let mut worst = 0.0f64;
            for j in (0..grid.ny).step_by(3) {
                for i in (0..grid.nx).step_by(3) {
                    let mut u = [0.0; 3];
                    for r in &exact {
                        add(&mut u, r.at(grid.y(j), grid.x(i)));
                    }
                    let k = j * grid.nx + i;
                    let v = [fast.east[k], fast.north[k], fast.up[k]];
                    for (a, b) in u.iter().zip(v) {
                        worst = worst.max((a - f64::from(b)).abs());
                    }
                }
            }
            println!("{per_degree} per degree: worst {worst:.2e} m");
            assert!(worst < 1e-3, "{per_degree}: {worst}");
        }
    }

    #[test]
    fn a_plane_grid_has_no_curvature() {
        let f = Fault {
            lon: 5_000.0,
            lat: -3_000.0,
            strike: 0.0,
            ..fault(0.0, 0.0, FaultReference::Centre)
        };
        let u = Rupture::new(&f, Geometry::Plane).at(-3_000.0, -45_000.0);
        let (sin, cos) = 14f64.to_radians().sin_cos();
        let (s, c) = 81f64.to_radians().sin_cos();
        let flat = Rectangle::new(400.0, 150.0, 21.0 + 75.0 * sin, 14.0, 20.0 * c, 20.0 * s);
        let [along, left, up] = flat.displacement(200.0, 50.0 + 75.0 * cos);
        assert!((u[0] + left).abs() < 1e-12 && (u[1] - along).abs() < 1e-12);
        assert_eq!(u[2], up);
    }
}
