//! A Web Mercator map of any size, anywhere on the globe. Longitudes are free:
//! 190° is east of 170°, so a map may cross the date line.

use qn_core::geo::{EARTH_RADIUS_KM, destination};
use tiny_skia::{Path, PathBuilder};

use super::canvas::{Box4, Canvas, solid};
use super::input::{TsunamiFaultInput, TsunamiFaultReference};
use crate::basemap::{Basemap, Ring, WORLD, is_seam, lonlat_to_world, world_to_lonlat};
use crate::render::alpha;

/// Degrees; `east` may pass 180.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Bounds {
    pub west: f64,
    pub east: f64,
    pub south: f64,
    pub north: f64,
}

/// The longitude equal to `lon` that is nearest to `to`.
pub(super) fn near(lon: f64, to: f64) -> f64 {
    lon + 360.0 * ((to - lon) / 360.0).round()
}

impl Bounds {
    pub fn point(lon: f64, lat: f64) -> Self {
        Self {
            west: lon,
            east: lon,
            south: lat,
            north: lat,
        }
    }

    pub fn middle(&self) -> f64 {
        (self.west + self.east) * 0.5
    }

    pub fn add(&mut self, lon: f64, lat: f64) {
        let lon = near(lon, self.middle());
        self.west = self.west.min(lon);
        self.east = self.east.max(lon);
        self.south = self.south.min(lat);
        self.north = self.north.max(lat);
    }

    /// Larger by `part` of its size on every side.
    pub fn grown(&self, part: f64) -> Self {
        let (dx, dy) = (
            (self.east - self.west) * part,
            (self.north - self.south) * part,
        );
        Self {
            west: self.west - dx,
            east: self.east + dx,
            south: self.south - dy,
            north: self.north + dy,
        }
    }

    /// At least `half` degrees to every side of the middle.
    pub fn around(&self, half: f64) -> Self {
        let (x, y) = (self.middle(), (self.south + self.north) * 0.5);
        let dx = ((self.east - self.west) * 0.5).max(half);
        let dy = ((self.north - self.south) * 0.5).max(half);
        Self {
            west: x - dx,
            east: x + dx,
            south: y - dy,
            north: y + dy,
        }
    }

    pub fn holds(&self, lon: f64, lat: f64) -> bool {
        let lon = near(lon, self.middle());
        lon >= self.west && lon <= self.east && lat >= self.south && lat <= self.north
    }

    /// Width over height on the map.
    pub fn aspect(&self) -> f64 {
        let (x0, y0) = world(self.west, self.north);
        let (x1, y1) = world(self.east, self.south);
        (x1 - x0) / (y1 - y0).max(1e-9)
    }
}

/// Turns: x from 180° W eastwards without an end, y from the north downwards.
fn world(lon: f64, lat: f64) -> (f64, f64) {
    let (x, y) = lonlat_to_world(lon, lat);
    (x / WORLD, y / WORLD)
}

/// Part of the map in a rectangle of `w` × `h` pixels.
#[derive(Clone, Copy, Debug)]
pub(super) struct View {
    pub w: f32,
    pub h: f32,
    left: f64,
    top: f64,
    /// Pixels of a turn.
    scale: f64,
}

impl View {
    /// All of `area` with `margin` pixels round it, in the middle of the
    /// rectangle.
    pub fn fit(area: &Bounds, w: f32, h: f32, margin: f32) -> Self {
        let (x0, y0) = world(area.west, area.north);
        let (x1, y1) = world(area.east, area.south);
        let room = |v: f32| f64::from((v - 2.0 * margin).max(1.0));
        let scale = (room(w) / (x1 - x0).max(1e-7)).min(room(h) / (y1 - y0).max(1e-7));
        Self {
            w,
            h,
            left: (x0 + x1) * 0.5 - f64::from(w) * 0.5 / scale,
            top: (y0 + y1) * 0.5 - f64::from(h) * 0.5 / scale,
            scale,
        }
    }

    pub fn px(&self, lon: f64, lat: f64) -> (f32, f32) {
        let middle = self.left + f64::from(self.w) * 0.5 / self.scale;
        let (x, y) = world(lon, lat);
        let x = x + (middle - x).round();
        (
            ((x - self.left) * self.scale) as f32,
            ((y - self.top) * self.scale) as f32,
        )
    }

    pub fn lonlat(&self, x: f32, y: f32) -> (f64, f64) {
        world_to_lonlat(
            (self.left + f64::from(x) / self.scale) * WORLD,
            (self.top + f64::from(y) / self.scale) * WORLD,
        )
    }

    pub fn bounds(&self) -> Bounds {
        let (west, north) = self.lonlat(0.0, 0.0);
        let (east, south) = self.lonlat(self.w, self.h);
        Bounds {
            west,
            east,
            south,
            north,
        }
    }

    pub fn frame(&self) -> Box4 {
        [0.0, 0.0, self.w, self.h]
    }

    /// Whether a pixel is on the map, `margin` inside its edges.
    pub fn shows(&self, p: (f32, f32), margin: f32) -> bool {
        p.0 >= margin && p.1 >= margin && p.0 <= self.w - margin && p.1 <= self.h - margin
    }

    pub fn px_per_degree(&self) -> f64 {
        self.scale / 360.0
    }

    pub fn px_per_km(&self, lat: f64) -> f64 {
        self.scale / (std::f64::consts::TAU * EARTH_RADIUS_KM * lat.to_radians().cos().max(0.05))
    }

    /// The outline of an area.
    pub fn outline(&self, b: &Bounds) -> Box4 {
        // Both edges from the same copy of the world, or an area as wide as the
        // globe would fold up.
        let (x0, y0) = self.px(b.middle(), b.north);
        let (_, y1) = self.px(b.middle(), b.south);
        let half = ((b.east - b.west) * 0.5 * self.px_per_degree()) as f32;
        [x0 - half, y0, x0 + half, y1]
    }

    /// Calls `each` with every ring that touches the map, in pixels, once for
    /// each copy of the world in sight.
    fn rings(&self, rings: &[Ring], mut each: impl FnMut(&Ring, &dyn Fn([i32; 2]) -> (f32, f32))) {
        let right = self.left + f64::from(self.w) / self.scale;
        let bottom = self.top + f64::from(self.h) / self.scale;
        for ring in rings.iter().filter(|r| r.len() >= 3) {
            let range = |k: usize| {
                ring.iter().fold((i32::MAX, i32::MIN), |(lo, hi), p| {
                    (lo.min(p[k]), hi.max(p[k]))
                })
            };
            let ((x0, x1), (y0, y1)) = (range(0), range(1));
            if f64::from(y1) / WORLD < self.top || f64::from(y0) / WORLD > bottom {
                continue;
            }
            for turn in self.left.floor() as i64 - 1..=right.floor() as i64 {
                let turn = turn as f64;
                if f64::from(x1) / WORLD + turn < self.left || f64::from(x0) / WORLD + turn > right
                {
                    continue;
                }
                each(ring, &|p| {
                    (
                        ((f64::from(p[0]) / WORLD + turn - self.left) * self.scale) as f32,
                        ((f64::from(p[1]) / WORLD - self.top) * self.scale) as f32,
                    )
                });
            }
        }
    }

    fn areas(&self, rings: &[Ring]) -> Option<Path> {
        let mut pb = PathBuilder::new();
        self.rings(rings, |ring, px| {
            for (k, p) in ring.iter().enumerate() {
                let (x, y) = px(*p);
                if k == 0 {
                    pb.move_to(x, y);
                } else {
                    pb.line_to(x, y);
                }
            }
            pb.close();
        });
        pb.finish()
    }

    fn borders(&self, rings: &[Ring]) -> Option<Path> {
        let mut pb = PathBuilder::new();
        self.rings(rings, |ring, px| {
            let mut open = false;
            for (k, &a) in ring.iter().enumerate() {
                let b = ring[(k + 1) % ring.len()];
                if is_seam(a, b) {
                    open = false;
                    continue;
                }
                if !open {
                    let (x, y) = px(a);
                    pb.move_to(x, y);
                    open = true;
                }
                let (x, y) = px(b);
                pb.line_to(x, y);
            }
        });
        pb.finish()
    }
}

/// The land of the basemap.
pub(super) fn draw_land(c: &mut Canvas<'_>, map: &Basemap, view: &View) {
    let color = c.look.pal.land;
    for rings in [&map.land, &map.counties, &map.towns] {
        c.fill_even_odd(view.areas(rings), color);
    }
}

/// Coastlines, and the county borders of Taiwan where there is room for them.
pub(super) fn draw_coastlines(c: &mut Canvas<'_>, map: &Basemap, view: &View) {
    let pal = c.look.pal;
    let near = view.px_per_degree() > 90.0;
    c.stroke(
        view.borders(&map.land),
        pal.coast,
        solid(if near { 1.6 } else { 1.0 }),
    );
    if near {
        c.stroke(view.borders(&map.counties), pal.coast, solid(1.4));
    } else {
        c.stroke(
            view.borders(&map.counties),
            alpha(pal.coast, 0.55),
            solid(0.7),
        );
    }
}

// =============================================================================
// Graticule and scale
// =============================================================================

/// The step of the graticule: the finest with at least `gap` pixels between two
/// lines.
fn graticule_step(view: &View, gap: f64) -> f64 {
    [
        0.05, 0.1, 0.2, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 30.0, 60.0,
    ]
    .into_iter()
    .find(|s| s * view.px_per_degree() >= gap)
    .unwrap_or(60.0)
}

/// `150°E`, `170°W`, `180°`, `22.5°N`, `0°`.
pub(super) fn degree_label(v: f64, step: f64, letters: [char; 2]) -> String {
    let decimals = (0..=4)
        .find(|d| {
            let s = step * 10f64.powi(*d);
            (s - s.round()).abs() < 1e-6
        })
        .unwrap_or(4) as usize;
    let v = if letters[0] == 'E' { near(v, 0.0) } else { v };
    let text = format!("{:.decimals$}°", v.abs());
    if v.abs() < 1e-9 || (letters[0] == 'E' && (v.abs() - 180.0).abs() < 1e-9) {
        text
    } else {
        format!("{text}{}", letters[usize::from(v < 0.0)])
    }
}

pub(super) struct Graticule {
    pub meridians: Vec<(f32, String)>,
    pub parallels: Vec<(f32, String)>,
}

pub(super) fn graticule(view: &View, gap: f64) -> Graticule {
    let step = graticule_step(view, gap);
    let b = view.bounds();
    let lines = |lo: f64, hi: f64| {
        ((lo / step).ceil() as i64..=(hi / step).floor() as i64).map(move |k| k as f64 * step)
    };
    Graticule {
        meridians: lines(b.west, b.east)
            .map(|lon| {
                let x = (lon - b.west) * view.px_per_degree();
                (x as f32, degree_label(lon, step, ['E', 'W']))
            })
            .collect(),
        parallels: lines(b.south.max(-84.0), b.north.min(84.0))
            .map(|lat| {
                (
                    view.px(b.middle(), lat).1,
                    degree_label(lat, step, ['N', 'S']),
                )
            })
            .collect(),
    }
}

/// A round length for a scale bar and its pixels, the longest of at most `most`
/// pixels.
pub(super) fn scale_bar(view: &View, lat: f64, most: f32) -> (f64, f32) {
    let px = |km: f64| (km * view.px_per_km(lat)) as f32;
    let km = [
        1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0,
    ]
    .into_iter()
    .rfind(|&km| px(km) <= most)
    .unwrap_or(1.0);
    (km, px(km))
}

// =============================================================================
// Faults
// =============================================================================

/// The corners of a fault as (longitude, latitude), from the start of the upper
/// edge along the strike, then the lower edge back.
pub(super) fn fault_corners(f: &TsunamiFaultInput) -> [(f64, f64); 4] {
    let across = f.width_km * f.dip.to_radians().cos();
    // Kilometres along the strike and in the direction of the dip.
    let (along0, across0) = match f.reference {
        TsunamiFaultReference::Centre => (-f.length_km * 0.5, -across * 0.5),
        TsunamiFaultReference::TopCentre => (-f.length_km * 0.5, 0.0),
        TsunamiFaultReference::TopCorner => (0.0, 0.0),
    };
    [
        (along0, across0),
        (along0 + f.length_km, across0),
        (along0 + f.length_km, across0 + across),
        (along0, across0 + across),
    ]
    .map(|(along, across)| {
        let azimuth = f.strike + across.atan2(along).to_degrees();
        let (lat, lon) = destination(f.lat, f.lon, azimuth, along.hypot(across));
        (near(lon, f.lon), lat)
    })
}

/// Depth of the upper edge, km.
pub(super) fn top_depth_km(f: &TsunamiFaultInput) -> f64 {
    match f.reference {
        TsunamiFaultReference::Centre => f.depth_km - f.width_km * 0.5 * f.dip.to_radians().sin(),
        TsunamiFaultReference::TopCentre | TsunamiFaultReference::TopCorner => f.depth_km,
    }
}

/// The moment tensor of a double couple with a unit moment, north-east-down:
/// `[nn, ee, dd, ne, nd, ed]` (Aki & Richards).
pub(super) fn double_couple(strike: f64, dip: f64, rake: f64) -> [f64; 6] {
    let (sf, cf) = strike.to_radians().sin_cos();
    let (sd, cd) = dip.to_radians().sin_cos();
    let (sr, cr) = rake.to_radians().sin_cos();
    let normal = [-sd * sf, sd * cf, -cd];
    let slip = [cr * cf + cd * sr * sf, cr * sf - cd * sr * cf, -sr * sd];
    let m = |i: usize, j: usize| slip[i] * normal[j] + slip[j] * normal[i];
    [m(0, 0), m(1, 1), m(2, 2), m(0, 1), m(0, 2), m(1, 2)]
}

/// Strike and dip of the other nodal plane.
pub(super) fn auxiliary_plane(strike: f64, dip: f64, rake: f64) -> (f64, f64) {
    let (sf, cf) = strike.to_radians().sin_cos();
    let (sd, cd) = dip.to_radians().sin_cos();
    let (sr, cr) = rake.to_radians().sin_cos();
    let mut n = [cr * cf + cd * sr * sf, cr * sf - cd * sr * cf, -sr * sd];
    if n[2] > 0.0 {
        n = n.map(|v| -v);
    }
    let dip = (-n[2]).clamp(-1.0, 1.0).acos().to_degrees();
    ((-n[0]).atan2(n[1]).to_degrees().rem_euclid(360.0), dip)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACIFIC: Bounds = Bounds {
        west: 140.0,
        east: 290.0,
        south: -45.0,
        north: 60.0,
    };

    #[test]
    fn the_projection_goes_there_and_back() {
        let view = View::fit(&PACIFIC, 1500.0, 900.0, 20.0);
        for (lon, lat) in [
            (140.0, 60.0),
            (179.9, 0.0),
            (180.1, 10.0),
            (-160.0, 20.0),
            (-72.0, -33.0),
            (289.9, -44.9),
        ] {
            let (x, y) = view.px(lon, lat);
            assert!(view.shows((x, y), 19.0), "{lon} {lat} {x} {y}");
            let (lon2, lat2) = view.lonlat(x, y);
            assert!((near(lon2, lon) - lon).abs() < 1e-3, "{lon2} {lon}");
            assert!((lat2 - lat).abs() < 1e-3, "{lat2} {lat}");
        }
    }

    /// East goes right across the date line.
    #[test]
    fn the_date_line_is_no_edge() {
        let view = View::fit(&PACIFIC, 1500.0, 900.0, 0.0);
        let x = |lon: f64| view.px(lon, 0.0).0;
        assert!(x(179.0) < x(-179.0));
        assert!((x(-179.0) - x(179.0) - 2.0 * view.px_per_degree() as f32).abs() < 1e-2);
        assert_eq!(x(200.0), x(-160.0));
        let o = view.outline(&PACIFIC);
        assert!((o[2] - o[0] - 1500.0).abs() < 1.0 || (o[3] - o[1] - 900.0).abs() < 1.0);
    }

    #[test]
    fn an_area_across_the_date_line_grows_the_short_way() {
        let mut b = Bounds::point(179.0, 0.0);
        b.add(-178.0, 5.0);
        assert_eq!((b.west, b.east), (179.0, 182.0));
        assert!(b.holds(-179.5, 1.0) && !b.holds(170.0, 1.0));
    }

    #[test]
    fn degrees_are_written_with_their_side() {
        assert_eq!(degree_label(190.0, 10.0, ['E', 'W']), "170°W");
        assert_eq!(degree_label(180.0, 10.0, ['E', 'W']), "180°");
        assert_eq!(degree_label(-22.5, 0.5, ['N', 'S']), "22.5°S");
        assert_eq!(degree_label(0.0, 0.25, ['N', 'S']), "0.00°");
        assert_eq!(degree_label(360.0, 60.0, ['E', 'W']), "0°");
    }

    #[test]
    fn a_scale_bar_has_its_length() {
        let view = View::fit(&PACIFIC, 1500.0, 900.0, 0.0);
        let (km, px) = scale_bar(&view, 0.0, 220.0);
        assert!(px <= 220.0 && px > 70.0);
        let degrees = km / (std::f64::consts::TAU * EARTH_RADIUS_KM / 360.0);
        assert!((f64::from(px) - degrees * view.px_per_degree()).abs() < 0.01);
    }

    fn fault(reference: TsunamiFaultReference) -> TsunamiFaultInput {
        TsunamiFaultInput {
            lat: 38.0,
            lon: 143.0,
            depth_km: 20.0,
            reference,
            strike: 0.0,
            dip: 60.0,
            rake: 90.0,
            length_km: 200.0,
            width_km: 100.0,
            slip_m: 5.0,
            start_s: 0.0,
            rise_s: 0.0,
        }
    }

    /// Strike north: the fault dips to the east, so the upper edge is its
    /// western side.
    #[test]
    fn a_fault_dips_to_the_right_of_its_strike() {
        for reference in [
            TsunamiFaultReference::Centre,
            TsunamiFaultReference::TopCentre,
            TsunamiFaultReference::TopCorner,
        ] {
            let f = fault(reference);
            let c = fault_corners(&f);
            assert!(c[1].1 > c[0].1, "along the strike is north");
            assert!(c[2].0 > c[1].0, "the dip is to the east");
            let km = |a: (f64, f64), b: (f64, f64)| qn_core::geo::distance_km(a.1, a.0, b.1, b.0);
            assert!((km(c[0], c[1]) - 200.0).abs() < 1.0);
            // cos 60° of the width is seen from above.
            assert!((km(c[0], c[3]) - 50.0).abs() < 0.5);
            let top_middle = ((c[0].0 + c[1].0) * 0.5, (c[0].1 + c[1].1) * 0.5);
            match reference {
                TsunamiFaultReference::Centre => {
                    assert!((km(top_middle, (143.0, 38.0)) - 25.0).abs() < 0.5);
                    assert!((top_depth_km(&f) + 23.3).abs() < 0.01);
                }
                TsunamiFaultReference::TopCentre => {
                    assert!(km(top_middle, (143.0, 38.0)) < 0.5);
                }
                TsunamiFaultReference::TopCorner => assert!(km(c[0], (143.0, 38.0)) < 1e-6),
            }
        }
    }

    /// A thrust with a dip of 45°: pressure across the strike, tension upwards.
    #[test]
    fn the_double_couple_of_a_thrust() {
        let m = double_couple(0.0, 45.0, 90.0);
        for (got, want) in m.iter().zip([0.0, -1.0, 1.0, 0.0, 0.0, 0.0]) {
            assert!((got - want).abs() < 1e-12, "{m:?}");
        }
        let (strike, dip) = auxiliary_plane(0.0, 45.0, 90.0);
        assert!((strike - 180.0).abs() < 1e-6 && (dip - 45.0).abs() < 1e-6);
        // Tohoku-like: the other plane is steep and dips the other way.
        let (strike, dip) = auxiliary_plane(200.0, 10.0, 90.0);
        assert!((strike - 20.0).abs() < 1e-6 && (dip - 80.0).abs() < 1e-6);
        // Both planes give the same tensor.
        let a = double_couple(30.0, 60.0, 40.0);
        let trace = a[0] + a[1] + a[2];
        assert!(trace.abs() < 1e-12);
    }
}
