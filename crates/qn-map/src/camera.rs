//! The map's camera: Web Mercator with a 512 px world at zoom 0 (as MapLibre),
//! north up, no rotation or tilt. Ported from TREM-Lite native
//! (`apps/native/src/map/camera.rs`).
//!
//! `for_bounds` and the flight it starts follow MapLibre's `cameraForBounds` and
//! `flyTo` (van Wijk's optimal path).
//!
//! **No world wrap**: the camera centre is clamped to the Mercator square
//! (longitude −180…180, latitude ±85.05°). Panning past the antimeridian stops
//! there instead of wrapping, so tile and overlay coordinates never need a
//! second world copy.

use serde::{Deserialize, Serialize};

/// Tile size the world is measured in at zoom 0 (MapLibre's).
pub const TILE_SIZE: f64 = 512.0;
/// The latitude limit of Web Mercator.
pub const MAX_LAT: f64 = 85.051_128_779_806_59;
/// Lowest camera zoom.
pub const MIN_ZOOM: f64 = 2.0;
/// Highest camera zoom (DPIP's street display limit).
pub const MAX_ZOOM: f64 = 18.0;

/// Mercator x in 0..1 of a longitude.
pub fn merc_x(lon: f64) -> f64 {
    (lon + 180.0) / 360.0
}

/// Mercator y in 0..1 of a latitude, north at 0.
pub fn merc_y(lat: f64) -> f64 {
    let lat = lat.clamp(-MAX_LAT, MAX_LAT);
    let sin = lat.to_radians().sin();
    0.5 - ((1.0 + sin) / (1.0 - sin)).ln() / (4.0 * std::f64::consts::PI)
}

/// Longitude of a Mercator x.
pub fn lon_of(x: f64) -> f64 {
    x * 360.0 - 180.0
}

/// Latitude of a Mercator y.
pub fn lat_of(y: f64) -> f64 {
    let n = std::f64::consts::PI * (1.0 - 2.0 * y);
    n.sinh().atan().to_degrees()
}

/// World size in logical pixels at `zoom`.
pub fn world_size(zoom: f64) -> f64 {
    TILE_SIZE * 2f64.powf(zoom)
}

/// Padding in logical pixels around a fitted area.
#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Padding {
    /// Top padding.
    pub top: f64,
    /// Bottom padding.
    pub bottom: f64,
    /// Left padding.
    pub left: f64,
    /// Right padding.
    pub right: f64,
}

impl Padding {
    /// The same padding on every side.
    pub fn all(p: f64) -> Self {
        Self {
            top: p,
            bottom: p,
            left: p,
            right: p,
        }
    }
}

/// A geographic box: west, south, east, north in degrees.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    /// Western longitude.
    pub west: f64,
    /// Southern latitude.
    pub south: f64,
    /// Eastern longitude.
    pub east: f64,
    /// Northern latitude.
    pub north: f64,
}

impl Bounds {
    /// Taiwan's main island plus Kinmen, with a little margin (DPIP's `taiwanBounds`).
    pub const TAIWAN: Bounds = Bounds {
        west: 118.15,
        south: 21.87,
        east: 122.05,
        north: 25.32,
    };

    /// The smallest box around `(lat, lon)` points; `None` for no points.
    pub fn around(points: impl IntoIterator<Item = (f64, f64)>) -> Option<Self> {
        let mut out: Option<Self> = None;
        for (lat, lon) in points {
            if !lat.is_finite() || !lon.is_finite() {
                continue;
            }
            let b = out.get_or_insert(Self {
                west: lon,
                south: lat,
                east: lon,
                north: lat,
            });
            b.west = b.west.min(lon);
            b.east = b.east.max(lon);
            b.south = b.south.min(lat);
            b.north = b.north.max(lat);
        }
        out
    }

    /// Whether the box intersects the Mercator rectangle `[x0, x1] × [y0, y1]`.
    pub fn overlaps_merc(&self, x0: f64, y0: f64, x1: f64, y1: f64) -> bool {
        let (bx0, bx1) = (merc_x(self.west), merc_x(self.east));
        let (by0, by1) = (merc_y(self.north), merc_y(self.south));
        bx1 > x0 && bx0 < x1 && by1 > y0 && by0 < y1
    }
}

/// Where a flight or jump ends.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Target {
    /// Centre longitude.
    pub lon: f64,
    /// Centre latitude.
    pub lat: f64,
    /// Zoom.
    pub zoom: f64,
}

/// The cubic-bezier(0.25, 0.1, 0.25, 1) MapLibre eases with.
pub(crate) fn default_easing(t: f64) -> f64 {
    const X1: f64 = 0.25;
    const Y1: f64 = 0.1;
    const X2: f64 = 0.25;
    const Y2: f64 = 1.0;
    let bezier = |a: f64, b: f64, s: f64| {
        let m = 1.0 - s;
        3.0 * m * m * s * a + 3.0 * m * s * s * b + s * s * s
    };
    let mut s = t;
    for _ in 0..8 {
        let x = bezier(X1, X2, s) - t;
        let m = 1.0 - s;
        let dx = 3.0 * m * m * X1 + 6.0 * m * s * (X2 - X1) + 3.0 * s * s * (1.0 - X2);
        if dx.abs() < 1e-6 {
            break;
        }
        s = (s - x / dx).clamp(0.0, 1.0);
    }
    bezier(Y1, Y2, s)
}

/// A flight in progress: `flyTo`'s path through (s, w(s), u(s)).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Flight {
    start: (f64, f64),
    start_zoom: f64,
    delta: (f64, f64),
    end_zoom: f64,
    duration: f64,
    began: f64,
    s_total: f64,
    r0: f64,
    rho: f64,
    w0: f64,
    u1: f64,
    /// A flight with no ground to cover only changes scale.
    zoom_only: Option<f64>,
}

impl Flight {
    fn state(&self, k: f64) -> (f64, f64) {
        let s = k * self.s_total;
        match self.zoom_only {
            Some(sign) => {
                let w = (sign * self.rho * s).exp();
                (0.0, 1.0 / w)
            }
            None => {
                let rho2 = self.rho * self.rho;
                let w = self.r0.cosh() / (self.r0 + self.rho * s).cosh();
                let u = self.w0
                    * ((self.r0.cosh() * (self.r0 + self.rho * s).tanh() - self.r0.sinh()) / rho2)
                    / self.u1;
                (u, 1.0 / w)
            }
        }
    }
}

/// The camera: centre in Mercator 0..1, zoom, and the viewport in logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Camera {
    /// Centre Mercator x (0..1).
    pub x: f64,
    /// Centre Mercator y (0..1, north at 0).
    pub y: f64,
    /// Zoom (world = 512·2^zoom logical px).
    pub zoom: f64,
    /// Viewport width, logical px.
    pub width: f64,
    /// Viewport height, logical px.
    pub height: f64,
    flight: Option<Flight>,
}

impl Camera {
    /// A camera centred on `(lon, lat)` at `zoom`, clamped to the valid range.
    pub fn new(lon: f64, lat: f64, zoom: f64, width: f64, height: f64) -> Self {
        let mut cam = Self {
            x: merc_x(lon),
            y: merc_y(lat),
            zoom: clamp_zoom(zoom),
            width,
            height,
            flight: None,
        };
        cam.clamp();
        cam
    }

    /// The centre as `(lon, lat)`.
    pub fn center(&self) -> (f64, f64) {
        (lon_of(self.x), lat_of(self.y))
    }

    /// Changes the viewport size (logical px).
    pub fn resize(&mut self, width: f64, height: f64) {
        self.width = width;
        self.height = height;
    }

    /// Whether a flight is running.
    pub fn is_moving(&self) -> bool {
        self.flight.is_some()
    }

    /// Stops a running flight where it is.
    pub fn stop(&mut self) {
        self.flight = None;
    }

    pub(crate) fn flight(&self) -> Option<Flight> {
        self.flight
    }

    pub(crate) fn set_flight(&mut self, flight: Option<Flight>) {
        self.flight = flight;
    }

    /// Screen position (logical px from the viewport's top left) of a Mercator point.
    pub fn to_screen(&self, mx: f64, my: f64) -> (f64, f64) {
        let w = world_size(self.zoom);
        (
            (mx - self.x) * w + self.width / 2.0,
            (my - self.y) * w + self.height / 2.0,
        )
    }

    /// Screen position of `(lon, lat)`.
    pub fn lonlat_to_screen(&self, lon: f64, lat: f64) -> (f64, f64) {
        self.to_screen(merc_x(lon), merc_y(lat))
    }

    /// Mercator point under a screen position.
    pub fn screen_to_merc(&self, sx: f64, sy: f64) -> (f64, f64) {
        let w = world_size(self.zoom);
        (
            (sx - self.width / 2.0) / w + self.x,
            (sy - self.height / 2.0) / w + self.y,
        )
    }

    /// `(lon, lat)` under a screen position.
    pub fn screen_to_lonlat(&self, sx: f64, sy: f64) -> (f64, f64) {
        let (mx, my) = self.screen_to_merc(sx, sy);
        (lon_of(mx), lat_of(my))
    }

    /// MapLibre's `cameraForBounds` at bearing 0. `None` when the padding leaves no room.
    pub fn for_bounds(&self, bounds: Bounds, padding: Padding, max_zoom: f64) -> Option<Target> {
        let z0 = world_size(self.zoom);
        let tl = (merc_x(bounds.west) * z0, merc_y(bounds.north) * z0);
        let br = (merc_x(bounds.east) * z0, merc_y(bounds.south) * z0);
        let size = ((br.0 - tl.0).max(1e-9), (br.1 - tl.1).max(1e-9));
        let scale_x = (self.width - padding.left - padding.right) / size.0;
        let scale_y = (self.height - padding.top - padding.bottom) / size.1;
        if scale_y <= 0.0 || scale_x <= 0.0 || !scale_x.is_finite() || !scale_y.is_finite() {
            return None;
        }
        let scale = scale_x.min(scale_y);
        let zoom = (self.zoom + scale.log2())
            .min(max_zoom.min(MAX_ZOOM))
            .max(MIN_ZOOM);
        // The padding's offset, in pixels at the final zoom.
        let offset_x = (padding.left - padding.right) / 2.0;
        let offset_y = (padding.top - padding.bottom) / 2.0;
        let w = world_size(zoom);
        let cx = (merc_x(bounds.west) + merc_x(bounds.east)) / 2.0 - offset_x / w;
        let cy = (merc_y(bounds.north) + merc_y(bounds.south)) / 2.0 - offset_y / w;
        Some(Target {
            lon: lon_of(cx),
            lat: lat_of(cy),
            zoom,
        })
    }

    /// Moves straight to `target`, cancelling any flight.
    pub fn jump(&mut self, target: Target) {
        self.flight = None;
        self.x = merc_x(target.lon);
        self.y = merc_y(target.lat);
        self.zoom = clamp_zoom(target.zoom);
        self.clamp();
    }

    /// `flyTo` with a set duration (seconds of `now`'s clock). Zero jumps there.
    pub fn fly(&mut self, target: Target, duration: f64, now: f64) {
        if duration <= 0.0 {
            self.jump(target);
            return;
        }
        let end = (
            merc_x(target.lon).clamp(0.0, 1.0),
            merc_y(target.lat).clamp(0.0, 1.0),
        );
        let zoom = clamp_zoom(target.zoom);
        let rho: f64 = 1.42;
        let rho2 = rho * rho;
        let scale_of_zoom = 2f64.powf(zoom - self.zoom);
        let w0 = self.width.max(self.height).max(1.0);
        let w1 = w0 / scale_of_zoom;
        let w = world_size(self.zoom);
        let u1 = ((end.0 - self.x) * w).hypot((end.1 - self.y) * w);
        let zoom_out = |descent: bool| {
            let sign = if descent { -1.0 } else { 1.0 };
            let b = (w1 * w1 - w0 * w0 + sign * rho2 * rho2 * u1 * u1)
                / (2.0 * (if descent { w1 } else { w0 }) * rho2 * u1);
            ((b * b + 1.0).sqrt() - b).ln()
        };
        let r0 = zoom_out(false);
        let mut s_total = (zoom_out(true) - r0) / rho;
        let mut zoom_only = None;
        if u1.abs() < 0.000002 || !s_total.is_finite() {
            if (w0 - w1).abs() < 0.000001 {
                self.jump(target);
                return;
            }
            let k = if w1 < w0 { -1.0 } else { 1.0 };
            s_total = (w1 / w0).ln().abs() / rho;
            zoom_only = Some(k);
        }
        self.flight = Some(Flight {
            start: (self.x, self.y),
            start_zoom: self.zoom,
            delta: (end.0 - self.x, end.1 - self.y),
            end_zoom: zoom,
            duration,
            began: now,
            s_total,
            r0,
            rho,
            w0,
            u1,
            zoom_only,
        });
    }

    /// Advances a flight to `now`. True while one is running.
    pub fn tick(&mut self, now: f64) -> bool {
        let Some(flight) = self.flight else {
            return false;
        };
        let t = ((now - flight.began) / flight.duration).clamp(0.0, 1.0);
        if t >= 1.0 {
            self.x = flight.start.0 + flight.delta.0;
            self.y = flight.start.1 + flight.delta.1;
            self.zoom = flight.end_zoom;
            self.flight = None;
            self.clamp();
            return false;
        }
        let k = default_easing(t);
        let (u, scale) = flight.state(k);
        self.zoom = clamp_zoom(flight.start_zoom + scale.log2());
        self.x = flight.start.0 + flight.delta.0 * u;
        self.y = flight.start.1 + flight.delta.1 * u;
        self.clamp();
        true
    }

    /// Moves the map by a screen delta (content follows the pointer).
    pub fn pan_by(&mut self, dx: f64, dy: f64) {
        let w = world_size(self.zoom);
        self.flight = None;
        self.x -= dx / w;
        self.y -= dy / w;
        self.clamp();
    }

    /// Zooms by `delta`, keeping the map under `(sx, sy)` where it is.
    pub fn zoom_at(&mut self, delta: f64, sx: f64, sy: f64) {
        self.flight = None;
        let (mx, my) = self.screen_to_merc(sx, sy);
        self.zoom = clamp_zoom(self.zoom + delta);
        let w = world_size(self.zoom);
        self.x = mx - (sx - self.width / 2.0) / w;
        self.y = my - (sy - self.height / 2.0) / w;
        self.clamp();
    }

    /// The zoom-about-a-point target without moving: for animated zooms.
    pub fn zoom_target(&self, delta: f64, sx: f64, sy: f64) -> Target {
        let mut probe = self.clone();
        probe.zoom_at(delta, sx, sy);
        let (lon, lat) = probe.center();
        Target {
            lon,
            lat,
            zoom: probe.zoom,
        }
    }

    /// Keeps the centre on the Mercator square (no world wrap).
    fn clamp(&mut self) {
        if !self.x.is_finite() {
            self.x = 0.5;
        }
        if !self.y.is_finite() {
            self.y = 0.5;
        }
        self.x = self.x.clamp(0.0, 1.0);
        self.y = self.y.clamp(merc_y(MAX_LAT), merc_y(-MAX_LAT));
    }
}

fn clamp_zoom(zoom: f64) -> f64 {
    if zoom.is_finite() {
        zoom.clamp(MIN_ZOOM, MAX_ZOOM)
    } else {
        MIN_ZOOM
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, eps: f64) -> bool {
        (a - b).abs() < eps
    }

    #[test]
    fn mercator_round_trips() {
        for (lon, lat) in [(121.6, 23.5), (118.0, 21.2), (-73.0, 40.7), (0.0, 0.0)] {
            assert!(close(lon_of(merc_x(lon)), lon, 1e-9));
            assert!(close(lat_of(merc_y(lat)), lat, 1e-9));
        }
        assert!(close(merc_x(0.0), 0.5, 1e-12));
        assert!(close(merc_y(0.0), 0.5, 1e-12));
        assert!(close(merc_y(MAX_LAT), 0.0, 1e-9));
        assert!(close(merc_y(-MAX_LAT), 1.0, 1e-9));
        assert!(close(world_size(0.0), 512.0, 1e-12));
        assert!(close(world_size(7.0), 65536.0, 1e-9));
    }

    #[test]
    fn the_centre_of_the_camera_is_the_middle_of_the_screen() {
        let cam = Camera::new(121.6, 23.5, 6.8, 1280.0, 815.0);
        let (sx, sy) = cam.lonlat_to_screen(121.6, 23.5);
        assert!(close(sx, 640.0, 1e-6) && close(sy, 407.5, 1e-6));
        let (mx, my) = cam.screen_to_merc(100.0, 50.0);
        let (bx, by) = cam.to_screen(mx, my);
        assert!(close(bx, 100.0, 1e-6) && close(by, 50.0, 1e-6));
        let (lon, lat) = cam.screen_to_lonlat(640.0, 407.5);
        assert!(close(lon, 121.6, 1e-9) && close(lat, 23.5, 1e-9));
    }

    /// `map.cameraForBounds([[118, 21.2], [124, 25.8]], {padding: 20})` on a 1280×815
    /// map in MapLibre fits on the width of the screen less 40 px.
    #[test]
    fn fitting_taiwan_matches_the_formula_of_maplibre() {
        let cam = Camera::new(121.6, 23.5, 6.8, 1280.0, 815.0);
        let bounds = Bounds {
            west: 118.0,
            south: 21.2,
            east: 124.0,
            north: 25.8,
        };
        let t = cam
            .for_bounds(bounds, Padding::all(20.0), MAX_ZOOM)
            .unwrap();
        let world0 = 512.0;
        let span_x = (merc_x(124.0) - merc_x(118.0)) * world0;
        let span_y = (merc_y(21.2) - merc_y(25.8)) * world0;
        let want = ((1280.0 - 40.0) / span_x)
            .min((815.0 - 40.0) / span_y)
            .log2();
        assert!(close(t.zoom, want, 1e-9), "{} vs {want}", t.zoom);
        assert!(close(t.lon, 121.0, 1e-9));
        let mid = (merc_y(25.8) + merc_y(21.2)) / 2.0;
        assert!(close(merc_y(t.lat), mid, 1e-12));
    }

    #[test]
    fn uneven_padding_shifts_the_centre_and_max_zoom_caps_it() {
        let cam = Camera::new(121.6, 23.5, 6.8, 1000.0, 800.0);
        let bounds = Bounds {
            west: 121.0,
            south: 24.0,
            east: 121.0001,
            north: 24.0001,
        };
        let pad = Padding {
            top: 150.0,
            bottom: 150.0,
            left: 300.0,
            right: 100.0,
        };
        let t = cam.for_bounds(bounds, pad, 8.0).unwrap();
        assert!(close(t.zoom, 8.0, 1e-12));
        let mut c = cam.clone();
        c.jump(t);
        let (sx, _) = c.lonlat_to_screen(121.00005, 24.00005);
        // The point lands in the middle of the space the padding leaves: 300..900.
        assert!(close(sx, 600.0, 1e-6), "{sx}");
    }

    #[test]
    fn padding_with_no_room_gives_nothing() {
        let cam = Camera::new(121.6, 23.5, 6.8, 200.0, 200.0);
        let bounds = Bounds {
            west: 120.0,
            south: 22.0,
            east: 122.0,
            north: 25.0,
        };
        assert!(cam.for_bounds(bounds, Padding::all(150.0), 8.0).is_none());
    }

    #[test]
    fn a_single_point_fits_at_max_zoom() {
        let cam = Camera::new(121.6, 23.5, 6.8, 800.0, 600.0);
        let b = Bounds::around([(23.0, 121.0)]).unwrap();
        let t = cam.for_bounds(b, Padding::all(10.0), 11.0).unwrap();
        assert!(close(t.zoom, 11.0, 1e-12));
        assert!(close(t.lon, 121.0, 1e-9) && close(t.lat, 23.0, 1e-9));
        assert!(Bounds::around(std::iter::empty()).is_none());
    }

    #[test]
    fn a_flight_starts_where_it_is_and_lands_on_target() {
        let mut cam = Camera::new(121.0, 23.5, 7.0, 1280.0, 815.0);
        let target = Target {
            lon: 121.6,
            lat: 24.0,
            zoom: 8.0,
        };
        cam.fly(target, 0.5, 1.0);
        assert!(cam.is_moving());
        assert!(cam.tick(1.0));
        assert!(close(cam.zoom, 7.0, 1e-6));
        assert!(cam.tick(1.25));
        assert!(!cam.tick(1.5));
        assert!(!cam.is_moving());
        let (lon, lat) = cam.center();
        assert!(close(lon, 121.6, 1e-9) && close(lat, 24.0, 1e-9));
        assert!(close(cam.zoom, 8.0, 1e-12));
    }

    #[test]
    fn a_flight_to_the_same_place_at_another_zoom_only_scales() {
        let mut cam = Camera::new(121.0, 23.5, 7.0, 1280.0, 815.0);
        let (lon, lat) = cam.center();
        cam.fly(
            Target {
                lon,
                lat,
                zoom: 9.0,
            },
            0.5,
            0.0,
        );
        assert!(cam.tick(0.25));
        assert!(cam.zoom > 7.0 && cam.zoom < 9.0);
        assert!(!cam.tick(0.5));
        assert!(close(cam.zoom, 9.0, 1e-12));
    }

    #[test]
    fn duration_zero_is_a_jump() {
        let mut cam = Camera::new(121.0, 23.5, 7.0, 1280.0, 815.0);
        cam.fly(
            Target {
                lon: 120.0,
                lat: 23.0,
                zoom: 6.0,
            },
            0.0,
            0.0,
        );
        assert!(!cam.is_moving());
        assert!(close(cam.zoom, 6.0, 1e-12));
    }

    #[test]
    fn zooming_keeps_the_point_under_the_cursor() {
        let mut cam = Camera::new(121.0, 23.5, 7.0, 1000.0, 800.0);
        let before = cam.screen_to_merc(200.0, 300.0);
        cam.zoom_at(1.5, 200.0, 300.0);
        let after = cam.screen_to_merc(200.0, 300.0);
        assert!(close(before.0, after.0, 1e-12) && close(before.1, after.1, 1e-12));
        assert!(close(cam.zoom, 8.5, 1e-12));
        let t = cam.zoom_target(1.0, 200.0, 300.0);
        assert!(close(t.zoom, 9.5, 1e-12));
        assert!(close(cam.zoom, 8.5, 1e-12), "zoom_target must not move");
    }

    #[test]
    fn zoom_and_position_are_clamped() {
        let mut cam = Camera::new(121.0, 23.5, 30.0, 1000.0, 800.0);
        assert_eq!(cam.zoom, MAX_ZOOM);
        cam.zoom_at(-100.0, 500.0, 400.0);
        assert_eq!(cam.zoom, MIN_ZOOM);
        // Panning far east stops at the antimeridian: no wrap.
        cam.pan_by(-1.0e7, 0.0);
        assert!(close(cam.x, 1.0, 1e-12));
        cam.pan_by(0.0, 1.0e7);
        assert!(close(cam.y, merc_y(MAX_LAT), 1e-12));
        let bad = Camera::new(f64::NAN, f64::NAN, f64::NAN, 10.0, 10.0);
        assert!(bad.x.is_finite() && bad.y.is_finite() && bad.zoom == MIN_ZOOM);
    }

    #[test]
    fn the_easing_runs_from_zero_to_one_and_never_back() {
        assert!(close(default_easing(0.0), 0.0, 1e-9));
        assert!(close(default_easing(1.0), 1.0, 1e-9));
        let mut last = 0.0;
        for i in 1..=20 {
            let v = default_easing(i as f64 / 20.0);
            assert!(v >= last);
            last = v;
        }
    }

    #[test]
    fn bounds_overlap_in_mercator() {
        let tw = Bounds::TAIWAN;
        assert!(tw.overlaps_merc(merc_x(120.0), merc_y(25.0), merc_x(121.0), merc_y(24.0)));
        assert!(!tw.overlaps_merc(merc_x(0.0), merc_y(10.0), merc_x(1.0), merc_y(9.0)));
    }
}
