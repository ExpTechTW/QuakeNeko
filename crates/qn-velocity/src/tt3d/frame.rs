//! The station-centred horizontal frame and the Earth-flattening transform
//! (gdms-eq `tt3d/frame.go`).

use std::f64::consts::PI;

use crate::gomath;

/// The sphere the projection and the flattening assume, km — the same as
/// `qn_core::geo`'s, so distances agree.
pub const EARTH_KM: f64 = 6371.0;

/// An azimuthal equidistant projection centred on a station: `x` east, `y`
/// north, km. Distances from the centre are exact along every azimuth; the
/// transverse scale is 1 + ρ²/6R² (0.07 % at 400 km).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    lat0: f64, // radians
    lon0: f64,
    sin0: f64,
    cos0: f64,
}

impl Frame {
    /// A frame centred on (`lat_deg`, `lon_deg`).
    pub fn new(lat_deg: f64, lon_deg: f64) -> Self {
        let p = lat_deg * PI / 180.0;
        Self {
            lat0: p,
            lon0: lon_deg * PI / 180.0,
            sin0: p.sin(),
            cos0: p.cos(),
        }
    }

    /// The centre, degrees (latitude, longitude).
    pub fn centre(&self) -> (f64, f64) {
        (self.lat0 * 180.0 / PI, self.lon0 * 180.0 / PI)
    }

    /// (`x` east, `y` north), km, of a point.
    pub fn forward(&self, lat_deg: f64, lon_deg: f64) -> (f64, f64) {
        let p = lat_deg * PI / 180.0;
        let dl = lon_deg * PI / 180.0 - self.lon0;
        let (sp, cp) = p.sin_cos();
        let (sdl, cdl) = dl.sin_cos();
        // Angular distance by the haversine, stable at small separations.
        let (hp, hl) = (((p - self.lat0) / 2.0).sin(), (dl / 2.0).sin());
        let c = 2.0 * gomath::min(1.0, (hp * hp + self.cos0 * cp * hl * hl).sqrt()).asin();
        let k = if c > 1e-12 { c / c.sin() } else { 1.0 };
        (
            EARTH_KM * k * cp * sdl,
            EARTH_KM * k * (self.cos0 * sp - self.sin0 * cp * cdl),
        )
    }

    /// The point (latitude, longitude), degrees, at (`x`, `y`) km.
    pub fn inverse(&self, x: f64, y: f64) -> (f64, f64) {
        let rho = gomath::hypot(x, y);
        if rho < 1e-9 {
            return (self.lat0 * 180.0 / PI, self.lon0 * 180.0 / PI);
        }
        let c = rho / EARTH_KM;
        let (sc, cc) = c.sin_cos();
        let p = gomath::max(
            -1.0,
            gomath::min(1.0, cc * self.sin0 + y * sc * self.cos0 / rho),
        )
        .asin();
        let l = self.lon0 + (x * sc).atan2(rho * self.cos0 * cc - y * self.sin0 * sc);
        (p * 180.0 / PI, l * 180.0 / PI)
    }
}

/// Maps depth below the sphere (km, negative above it) to the flat grid's
/// `z`. The Earth-flattening transformation is exact for rays in a
/// spherically symmetric Earth, and is what makes a flat grid's head waves at
/// 300 km arrive when the sphere's do.
pub fn flatten(z: f64) -> f64 {
    EARTH_KM * (EARTH_KM / (EARTH_KM - z)).ln()
}

/// The inverse of [`flatten`].
pub fn unflatten(zf: f64) -> f64 {
    EARTH_KM * (1.0 - (-zf / EARTH_KM).exp())
}

/// Carries a slowness `s` at depth `z` to the flat grid.
pub fn flat_slow(s: f64, z: f64) -> f64 {
    s * (EARTH_KM - z) / EARTH_KM
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_abs_diff_eq;

    #[test]
    fn forward_inverse_round_trip_and_exact_distance() {
        let f = Frame::new(23.7876, 120.954);
        assert_eq!(f.forward(23.7876, 120.954), (0.0, 0.0));
        assert_eq!(f.inverse(0.0, 0.0), f.centre());
        assert_abs_diff_eq!(f.centre().0, 23.7876, epsilon = 1e-12);
        for (lat, lon) in [(24.5, 121.9), (21.0, 118.5), (26.9, 124.9), (23.79, 120.95)] {
            let (x, y) = f.forward(lat, lon);
            let d = qn_core::geo::distance_km(23.7876, 120.954, lat, lon);
            assert_abs_diff_eq!(x.hypot(y), d, epsilon = 1e-6);
            let az = qn_core::geo::azimuth_deg(23.7876, 120.954, lat, lon).to_radians();
            assert_abs_diff_eq!(x, d * az.sin(), epsilon = 1e-6);
            assert_abs_diff_eq!(y, d * az.cos(), epsilon = 1e-6);
            let (la, lo) = f.inverse(x, y);
            assert_abs_diff_eq!(la, lat, epsilon = 1e-10);
            assert_abs_diff_eq!(lo, lon, epsilon = 1e-10);
        }
    }

    #[test]
    fn flattening() {
        assert_eq!(flatten(0.0), 0.0);
        assert_eq!(unflatten(0.0), 0.0);
        for z in [-4.0, -0.5, 1.0, 33.0, 220.0, 660.0] {
            assert_abs_diff_eq!(unflatten(flatten(z)), z, epsilon = 1e-9);
            // Deeper in the sphere is further still in the flat grid.
            assert!(flatten(z) >= z);
        }
        assert_eq!(flat_slow(0.25, 0.0), 0.25);
        assert_abs_diff_eq!(
            flat_slow(1.0 / 8.0, 100.0),
            (6271.0 / 6371.0) / 8.0,
            epsilon = 1e-15
        );
    }
}
