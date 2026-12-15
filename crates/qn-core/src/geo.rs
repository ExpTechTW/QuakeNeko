//! Spherical-Earth geometry: distances, azimuths, and a local projection.

/// Mean Earth radius, km (the sphere every crate in the workspace uses).
pub const EARTH_RADIUS_KM: f64 = 6371.0;
/// Kilometres per degree of great-circle arc.
pub const KM_PER_DEG: f64 = EARTH_RADIUS_KM * std::f64::consts::PI / 180.0;

/// Great-circle distance in km between two points (haversine).
pub fn distance_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    distance_deg(lat1, lon1, lat2, lon2) * KM_PER_DEG
}

/// The terms shared by every great-circle formula here, from point 1 to 2:
/// the sines and cosines of both latitudes and of the longitude difference,
/// `a = cos φ2 sin Δλ`, `b = cos φ1 sin φ2 − sin φ1 cos φ2 cos Δλ` and
/// `c = sin φ1 sin φ2 + cos φ1 cos φ2 cos Δλ`.
struct Sph {
    sp1: f64,
    cp1: f64,
    sp2: f64,
    cp2: f64,
    sdl: f64,
    cdl: f64,
    a: f64,
    b: f64,
    c: f64,
}

#[inline(always)]
fn sph(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> Sph {
    let (sp1, cp1) = lat1.to_radians().sin_cos();
    let (sp2, cp2) = lat2.to_radians().sin_cos();
    let (sdl, cdl) = (lon2 - lon1).to_radians().sin_cos();
    let a = cp2 * sdl;
    let b = cp1 * sp2 - sp1 * cp2 * cdl;
    let c = sp1 * sp2 + cp1 * cp2 * cdl;
    Sph {
        sp1,
        cp1,
        sp2,
        cp2,
        sdl,
        cdl,
        a,
        b,
        c,
    }
}

/// Great-circle distance in km and unit azimuth vector `(sin_az, cos_az)`
/// from point 1 to point 2, computed in a single trig pass.
pub fn distance_and_azimuth_unit(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> (f64, f64, f64) {
    let Sph { a, b, c, .. } = sph(lat1, lon1, lat2, lon2);
    let r = a.hypot(b);
    let dist_km = r.atan2(c).to_degrees() * KM_PER_DEG;
    if r == 0.0 {
        (dist_km, 0.0, 1.0)
    } else {
        (dist_km, a / r, b / r)
    }
}

/// Great-circle distance in degrees of arc (the atan2 form of Vincenty's
/// spherical formula: accurate from coincident points to antipodes).
pub fn distance_deg(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let Sph { a, b, c, .. } = sph(lat1, lon1, lat2, lon2);
    a.hypot(b).atan2(c).to_degrees()
}

/// Azimuth (degrees clockwise from north, in [0, 360)) from point 1 to point 2.
pub fn azimuth_deg(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let Sph { a, b, .. } = sph(lat1, lon1, lat2, lon2);
    (a.atan2(b).to_degrees() + 360.0) % 360.0
}

/// Distance (km), azimuth and back-azimuth (degrees) from 1 to 2.
pub fn distance_azimuth(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> (f64, f64, f64) {
    let Sph {
        sp1,
        cp1,
        sp2,
        cp2,
        sdl,
        cdl,
        a,
        b,
        c,
    } = sph(lat1, lon1, lat2, lon2);
    let d = a.hypot(b).atan2(c).to_degrees() * KM_PER_DEG;
    let az = (a.atan2(b).to_degrees() + 360.0) % 360.0;
    let by = -sdl * cp1;
    let bx = cp2 * sp1 - sp2 * cp1 * cdl;
    let back_az = (by.atan2(bx).to_degrees() + 360.0) % 360.0;
    (d, az, back_az)
}

/// Hypocentral distance in km from a source at `depth_km` (positive down)
/// to a station at `sta_elev_km` (positive up): the epicentral distance and
/// the vertical offset `depth_km + sta_elev_km` as the sides of a right angle.
pub fn hypocentral_km(
    lat: f64,
    lon: f64,
    depth_km: f64,
    sta_lat: f64,
    sta_lon: f64,
    sta_elev_km: f64,
) -> f64 {
    distance_km(lat, lon, sta_lat, sta_lon).hypot(depth_km + sta_elev_km)
}

/// The point at `dist_km` along azimuth `az_deg` from (lat, lon).
pub fn destination(lat: f64, lon: f64, az_deg: f64, dist_km: f64) -> (f64, f64) {
    let (sth, cth) = az_deg.to_radians().sin_cos();
    destination_unit(lat, lon, sth, cth, dist_km)
}

fn destination_unit(lat: f64, lon: f64, sth: f64, cth: f64, dist_km: f64) -> (f64, f64) {
    let (sd, cd) = (dist_km / EARTH_RADIUS_KM).sin_cos();
    let (sp1, cp1) = lat.to_radians().sin_cos();
    let l1 = lon.to_radians();
    let sp2 = sp1 * cd + cp1 * sd * cth;
    let p2 = sp2.asin();
    let l2 = l1 + (sth * sd * cp1).atan2(cd - sp1 * sp2);
    (p2.to_degrees(), normalize_lon(l2.to_degrees()))
}

/// Wraps a longitude into [−180, 180).
pub fn normalize_lon(lon: f64) -> f64 {
    let l = (lon + 180.0).rem_euclid(360.0) - 180.0;
    if l == 180.0 { -180.0 } else { l }
}

/// Largest azimuthal gap (degrees) among the given azimuths; 360 for fewer than two.
pub fn azimuthal_gap(azimuths: &[f64]) -> f64 {
    if azimuths.len() < 2 {
        return 360.0;
    }
    let mut a: Vec<f64> = azimuths.iter().map(|x| x.rem_euclid(360.0)).collect();
    a.sort_by(f64::total_cmp);
    let mut gap = 360.0 - a[a.len() - 1] + a[0];
    for w in a.windows(2) {
        gap = gap.max(w[1] - w[0]);
    }
    gap
}

/// Azimuthal-equidistant projection about (lat0, lon0): `x` east, `y` north, km.
/// Distances and azimuths from the centre are exact on the sphere.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalProjection {
    pub lat0: f64,
    pub lon0: f64,
}

impl LocalProjection {
    pub fn new(lat0: f64, lon0: f64) -> Self {
        Self { lat0, lon0 }
    }

    pub fn to_xy(&self, lat: f64, lon: f64) -> (f64, f64) {
        let (d, saz, caz) = distance_and_azimuth_unit(self.lat0, self.lon0, lat, lon);
        if d == 0.0 {
            return (0.0, 0.0);
        }
        (d * saz, d * caz)
    }

    pub fn to_latlon(&self, x: f64, y: f64) -> (f64, f64) {
        let d = x.hypot(y);
        if d == 0.0 {
            return (self.lat0, self.lon0);
        }
        destination_unit(self.lat0, self.lon0, x / d, y / d, d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_abs_diff_eq;

    #[test]
    fn one_degree_on_equator() {
        assert_abs_diff_eq!(distance_km(0.0, 0.0, 0.0, 1.0), KM_PER_DEG, epsilon = 1e-9);
        assert_abs_diff_eq!(KM_PER_DEG, 111.194_926_6, epsilon = 1e-6);
        assert_abs_diff_eq!(distance_deg(0.0, 0.0, 90.0, 0.0), 90.0, epsilon = 1e-9);
        assert_abs_diff_eq!(
            distance_deg(10.0, 20.0, -10.0, -160.0),
            180.0,
            epsilon = 1e-6
        );
    }

    #[test]
    fn taipei_hualien_distance_and_azimuth() {
        // Taipei (25.033, 121.565) to Hualien (23.977, 121.604): ~117 km, nearly due south.
        let (d, az, baz) = distance_azimuth(25.033, 121.565, 23.977, 121.604);
        assert_abs_diff_eq!(d, 117.5, epsilon = 0.5);
        assert!((175.0..180.0).contains(&az), "az {az}");
        assert!(!(5.0..=355.0).contains(&baz), "baz {baz}");
    }

    #[test]
    fn cardinal_azimuths() {
        assert_abs_diff_eq!(azimuth_deg(0.0, 0.0, 1.0, 0.0), 0.0, epsilon = 1e-9);
        assert_abs_diff_eq!(azimuth_deg(0.0, 0.0, 0.0, 1.0), 90.0, epsilon = 1e-9);
        assert_abs_diff_eq!(azimuth_deg(0.0, 0.0, -1.0, 0.0), 180.0, epsilon = 1e-9);
        assert_abs_diff_eq!(azimuth_deg(0.0, 0.0, 0.0, -1.0), 270.0, epsilon = 1e-9);
    }

    #[test]
    fn destination_inverts_distance_azimuth() {
        for &(lat, lon, az, d) in &[
            (23.5, 121.0, 37.0, 80.0),
            (-60.0, 179.9, 100.0, 500.0),
            (0.0, 0.0, 270.0, 1.0),
        ] {
            let (la, lo) = destination(lat, lon, az, d);
            let (d2, az2, _) = distance_azimuth(lat, lon, la, lo);
            assert_abs_diff_eq!(d2, d, epsilon = 1e-6);
            assert_abs_diff_eq!(az2, az, epsilon = 1e-6);
        }
    }

    #[test]
    fn normalize_lon_wraps() {
        assert_abs_diff_eq!(normalize_lon(190.0), -170.0);
        assert_abs_diff_eq!(normalize_lon(-190.0), 170.0);
        assert_abs_diff_eq!(normalize_lon(180.0), -180.0);
        assert_abs_diff_eq!(normalize_lon(45.0), 45.0);
    }

    #[test]
    fn gap_cases() {
        assert_eq!(azimuthal_gap(&[]), 360.0);
        assert_eq!(azimuthal_gap(&[10.0]), 360.0);
        assert_abs_diff_eq!(azimuthal_gap(&[0.0, 90.0, 180.0, 270.0]), 90.0);
        assert_abs_diff_eq!(azimuthal_gap(&[350.0, 10.0]), 340.0);
        assert_abs_diff_eq!(azimuthal_gap(&[10.0, 20.0, 30.0]), 340.0);
        assert_abs_diff_eq!(azimuthal_gap(&[-10.0, 10.0, 180.0]), 170.0);
    }

    #[test]
    fn projection_round_trip_and_exact_centre_distance() {
        let p = LocalProjection::new(23.8, 121.0);
        assert_eq!(p.to_xy(23.8, 121.0), (0.0, 0.0));
        let (x, y) = p.to_xy(24.5, 121.9);
        assert!(x > 0.0 && y > 0.0);
        assert_abs_diff_eq!(
            x.hypot(y),
            distance_km(23.8, 121.0, 24.5, 121.9),
            epsilon = 1e-9
        );
        let (la, lo) = p.to_latlon(x, y);
        assert_abs_diff_eq!(la, 24.5, epsilon = 1e-9);
        assert_abs_diff_eq!(lo, 121.9, epsilon = 1e-9);
        assert_eq!(p.to_latlon(0.0, 0.0), (23.8, 121.0));
    }

    /// Verbatim copies of the distance/azimuth functions before they shared
    /// one private kernel.
    mod old {
        use super::super::KM_PER_DEG;

        pub fn distance_and_azimuth_unit(
            lat1: f64,
            lon1: f64,
            lat2: f64,
            lon2: f64,
        ) -> (f64, f64, f64) {
            let (sp1, cp1) = lat1.to_radians().sin_cos();
            let (sp2, cp2) = lat2.to_radians().sin_cos();
            let (sdl, cdl) = (lon2 - lon1).to_radians().sin_cos();
            let a = cp2 * sdl;
            let b = cp1 * sp2 - sp1 * cp2 * cdl;
            let c = sp1 * sp2 + cp1 * cp2 * cdl;
            let r = a.hypot(b);
            let dist_km = r.atan2(c).to_degrees() * KM_PER_DEG;
            if r == 0.0 {
                (dist_km, 0.0, 1.0)
            } else {
                (dist_km, a / r, b / r)
            }
        }

        pub fn distance_deg(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
            let (sp1, cp1) = lat1.to_radians().sin_cos();
            let (sp2, cp2) = lat2.to_radians().sin_cos();
            let (sdl, cdl) = (lon2 - lon1).to_radians().sin_cos();
            let a = cp2 * sdl;
            let b = cp1 * sp2 - sp1 * cp2 * cdl;
            let c = sp1 * sp2 + cp1 * cp2 * cdl;
            a.hypot(b).atan2(c).to_degrees()
        }

        pub fn azimuth_deg(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
            let (sp1, cp1) = lat1.to_radians().sin_cos();
            let (sp2, cp2) = lat2.to_radians().sin_cos();
            let (sdl, cdl) = (lon2 - lon1).to_radians().sin_cos();
            let y = sdl * cp2;
            let x = cp1 * sp2 - sp1 * cp2 * cdl;
            let az = y.atan2(x).to_degrees();
            (az + 360.0) % 360.0
        }

        pub fn distance_azimuth(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> (f64, f64, f64) {
            let (sp1, cp1) = lat1.to_radians().sin_cos();
            let (sp2, cp2) = lat2.to_radians().sin_cos();
            let (sdl, cdl) = (lon2 - lon1).to_radians().sin_cos();
            let a = cp2 * sdl;
            let b = cp1 * sp2 - sp1 * cp2 * cdl;
            let c = sp1 * sp2 + cp1 * cp2 * cdl;
            let d = a.hypot(b).atan2(c).to_degrees() * KM_PER_DEG;
            let az = (a.atan2(b).to_degrees() + 360.0) % 360.0;
            let by = -sdl * cp1;
            let bx = cp2 * sp1 - sp2 * cp1 * cdl;
            let back_az = (by.atan2(bx).to_degrees() + 360.0) % 360.0;
            (d, az, back_az)
        }
    }

    /// Random and special point pairs: coincident, poles, antipodes, the
    /// date line, NaN and infinities.
    fn point_pairs() -> Vec<[f64; 4]> {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut u = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut v: Vec<[f64; 4]> = (0..20_000)
            .map(|_| {
                [
                    u() * 180.0 - 90.0,
                    u() * 1080.0 - 540.0,
                    u() * 180.0 - 90.0,
                    u() * 1080.0 - 540.0,
                ]
            })
            .collect();
        for _ in 0..5_000 {
            let (la, lo) = (u() * 4.0 + 22.0, u() * 3.0 + 120.0);
            v.push([la, lo, la + (u() - 0.5) * 1e-3, lo + (u() - 0.5) * 1e-3]);
        }
        let sp = [
            0.0,
            -0.0,
            90.0,
            -90.0,
            180.0,
            -180.0,
            45.0,
            f64::NAN,
            f64::INFINITY,
        ];
        for &a in &sp {
            for &b in &sp {
                v.push([a, b, -a, b + 180.0]);
                v.push([a, b, a, b]);
                v.push([23.5, 121.0, a, b]);
            }
        }
        v
    }

    #[test]
    fn shared_kernel_matches_the_old_functions_bit_for_bit() {
        let b = |x: f64| x.to_bits();
        let b3 = |t: (f64, f64, f64)| (t.0.to_bits(), t.1.to_bits(), t.2.to_bits());
        for [la1, lo1, la2, lo2] in point_pairs() {
            assert_eq!(
                b(distance_deg(la1, lo1, la2, lo2)),
                b(old::distance_deg(la1, lo1, la2, lo2))
            );
            assert_eq!(
                b(distance_km(la1, lo1, la2, lo2)),
                b(old::distance_deg(la1, lo1, la2, lo2) * KM_PER_DEG)
            );
            assert_eq!(
                b(azimuth_deg(la1, lo1, la2, lo2)),
                b(old::azimuth_deg(la1, lo1, la2, lo2))
            );
            assert_eq!(
                b3(distance_azimuth(la1, lo1, la2, lo2)),
                b3(old::distance_azimuth(la1, lo1, la2, lo2))
            );
            assert_eq!(
                b3(distance_and_azimuth_unit(la1, lo1, la2, lo2)),
                b3(old::distance_and_azimuth_unit(la1, lo1, la2, lo2))
            );
        }
    }

    #[test]
    fn hypocentral_km_is_the_epicentral_hypot() {
        for [la1, lo1, la2, lo2] in point_pairs().into_iter().take(2_000) {
            for (z, e) in [(10.0, 0.25), (0.0, 0.0), (-1.5, 3.9), (300.0, -0.1)] {
                assert_eq!(
                    hypocentral_km(la1, lo1, z, la2, lo2, e).to_bits(),
                    distance_km(la1, lo1, la2, lo2).hypot(z + e).to_bits()
                );
            }
        }
        assert_abs_diff_eq!(hypocentral_km(23.0, 121.0, 3.0, 23.0, 121.0, 1.0), 4.0);
    }

    /// `cargo test --release -p qn-core --lib time_geo -- --ignored --nocapture`
    #[test]
    #[ignore = "timing only"]
    fn time_geo_kernel() {
        let pts = point_pairs();
        let time = |f: &dyn Fn([f64; 4]) -> f64| {
            (0..7)
                .map(|_| {
                    let t = std::time::Instant::now();
                    let s: f64 = pts.iter().map(|&p| f(std::hint::black_box(p))).sum();
                    std::hint::black_box(s);
                    t.elapsed().as_secs_f64() / pts.len() as f64 * 1e9
                })
                .fold(f64::INFINITY, f64::min)
        };
        let o = time(&|[a, b, c, d]| {
            old::distance_azimuth(a, b, c, d).1 + old::azimuth_deg(a, b, c, d)
        });
        let n = time(&|[a, b, c, d]| distance_azimuth(a, b, c, d).1 + azimuth_deg(a, b, c, d));
        println!("distance_azimuth + azimuth_deg: old {o:.1} ns, new {n:.1} ns");
    }
}
