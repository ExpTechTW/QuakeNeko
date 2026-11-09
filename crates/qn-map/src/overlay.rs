//! Seismic overlays: stations, the epicentre with its error ellipse, great-circle
//! paths, P/S wavefronts and catalogue events — what the app hands the map each
//! frame ([`MapOverlays`]), and the geometry they become on the GPU
//! ([`OverlayMesh`]).
//!
//! Geometry is built in Web Mercator relative to an origin near the content
//! (f32 keeps sub-pixel precision there at any zoom), only when the overlays
//! change or a wavefront grows by a pixel; panning and zooming only move a
//! uniform. Markers (triangles, star, circles) keep their pixel size and are
//! drawn as signed-distance shapes, so they need no MSAA.

use bytemuck::{Pod, Zeroable};
use egui::Color32;
use qn_core::Epoch;

use crate::camera::{merc_x, merc_y, world_size};
use crate::tessellate::{self, NORMAL_SCALE};

/// One station marker (an upward triangle).
#[derive(Clone, Debug, PartialEq)]
pub struct StationMarker {
    /// Returned in events.
    pub id: String,
    /// Latitude, degrees.
    pub lat: f64,
    /// Longitude, degrees.
    pub lon: f64,
    /// Fill (status, residual…).
    pub fill: Color32,
    /// Outline.
    pub outline: Color32,
    /// Circumradius, logical px.
    pub size: f32,
    /// Drawn with a highlight ring.
    pub selected: bool,
    /// Hover text; `None` shows the id.
    pub tooltip: Option<String>,
}

impl StationMarker {
    /// A marker with the default size and a dark outline.
    pub fn new(id: impl Into<String>, lat: f64, lon: f64, fill: Color32) -> Self {
        Self {
            id: id.into(),
            lat,
            lon,
            fill,
            outline: Color32::from_black_alpha(200),
            size: 7.0,
            selected: false,
            tooltip: None,
        }
    }
}

/// A location's horizontal error: an ellipse, or a circle of ERH.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ErrorEllipse {
    /// Semi-major axis, km.
    pub semi_major_km: f64,
    /// Semi-minor axis, km.
    pub semi_minor_km: f64,
    /// Azimuth of the major axis, degrees clockwise from north.
    pub azimuth_deg: f64,
}

impl ErrorEllipse {
    /// A circle of radius `erh_km` (HYPO71's ERH).
    pub fn circle(erh_km: f64) -> Self {
        Self {
            semi_major_km: erh_km,
            semi_minor_km: erh_km,
            azimuth_deg: 0.0,
        }
    }
}

/// The located epicentre.
#[derive(Clone, Debug, PartialEq)]
pub struct Epicenter {
    /// Latitude, degrees.
    pub lat: f64,
    /// Longitude, degrees.
    pub lon: f64,
    /// Horizontal error, drawn around it.
    pub error: Option<ErrorEllipse>,
    /// Text beside the star (e.g. `ML 4.2`).
    pub label: Option<String>,
    /// Star fill.
    pub color: Color32,
    /// Star outer radius, logical px.
    pub size: f32,
}

impl Epicenter {
    /// A yellow star at `(lat, lon)`.
    pub fn new(lat: f64, lon: f64) -> Self {
        Self {
            lat,
            lon,
            error: None,
            label: None,
            color: Color32::from_rgb(0xFF, 0xD1, 0x66),
            size: 11.0,
        }
    }
}

/// A great-circle path (epicentre to station).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GreatCircle {
    /// Start `(lat, lon)`.
    pub from: (f64, f64),
    /// End `(lat, lon)`.
    pub to: (f64, f64),
    /// Colour.
    pub color: Color32,
    /// Width, logical px.
    pub width: f32,
}

/// Expanding P and S wavefronts from an origin time (TREM-Lite's wave rings).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wavefront {
    /// Epicentre latitude.
    pub lat: f64,
    /// Epicentre longitude.
    pub lon: f64,
    /// Hypocentre depth, km.
    pub depth_km: f64,
    /// Origin time.
    pub origin_time: Epoch,
    /// P velocity, km/s.
    pub vp: f64,
    /// S velocity, km/s.
    pub vs: f64,
    /// Rings stop drawing past this surface radius, km.
    pub max_radius_km: f64,
    /// P ring colour.
    pub p_color: Color32,
    /// S ring colour (its fill is this at a quarter opacity).
    pub s_color: Color32,
    /// Fill the S disc.
    pub s_fill: bool,
}

impl Wavefront {
    /// Rings for a hypocentre, with crustal velocities (6.0 / 3.5 km/s) and
    /// TREM-Lite's colours.
    pub fn new(lat: f64, lon: f64, depth_km: f64, origin_time: Epoch) -> Self {
        Self {
            lat,
            lon,
            depth_km,
            origin_time,
            vp: 6.0,
            vs: 3.5,
            max_radius_km: 800.0,
            p_color: Color32::from_rgb(0x00, 0xca, 0xca),
            s_color: Color32::from_rgb(0xff, 0xaa, 0x00),
            s_fill: true,
        }
    }

    /// Surface radii (km) of the P and S fronts at `now`; `None` before a front
    /// reaches the surface.
    pub fn radii(&self, now: Epoch) -> (Option<f64>, Option<f64>) {
        let t = now - self.origin_time;
        let radius = |v: f64| {
            let r = v * t;
            let d = self.depth_km.max(0.0);
            (t > 0.0 && r > d).then(|| (r * r - d * d).sqrt())
        };
        (radius(self.vp), radius(self.vs))
    }

    /// Whether anything is still to be drawn at `now`.
    pub fn active(&self, now: Epoch) -> bool {
        let t = now - self.origin_time;
        let s_end = (self.max_radius_km.hypot(self.depth_km)) / self.vs.max(0.1);
        t >= 0.0 && t <= s_end
    }
}

/// A catalogue event: a circle sized by magnitude.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CatalogEvent {
    /// Latitude.
    pub lat: f64,
    /// Longitude.
    pub lon: f64,
    /// Magnitude (sizes the circle; unknown draws as M2).
    pub magnitude: Option<f64>,
    /// Outline.
    pub stroke: Color32,
    /// Fill.
    pub fill: Color32,
}

/// Circle radius (logical px) of a catalogue event: 2 + 1.6·M px.
pub fn catalog_radius(magnitude: Option<f64>) -> f32 {
    2.0 + 1.6 * magnitude.unwrap_or(2.0).clamp(0.0, 10.0) as f32
}

/// Everything the app draws over the map this frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MapOverlays {
    /// Stations (triangles), hover- and click-testable.
    pub stations: Vec<StationMarker>,
    /// The epicentre star and error ellipse.
    pub epicenter: Option<Epicenter>,
    /// Great-circle paths.
    pub paths: Vec<GreatCircle>,
    /// P/S wavefronts.
    pub wavefront: Option<Wavefront>,
    /// Catalogue events.
    pub catalog: Vec<CatalogEvent>,
    /// The time the wavefronts are drawn at (the app's clock: live or replay).
    pub now: Option<Epoch>,
}

/// Marker shapes the shader knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Shape {
    /// Circle (a ring with a transparent fill).
    Circle = 0,
    /// Upward equilateral triangle.
    Triangle = 1,
    /// Five-pointed star.
    Star = 2,
}

/// One marker instance.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct MarkerInstance {
    /// Mercator position relative to the mesh origin.
    pub pos: [f32; 2],
    /// Size (radius), logical px.
    pub size: f32,
    /// [`Shape`].
    pub shape: u32,
    /// Fill, straight alpha.
    pub fill: [u8; 4],
    /// Stroke, straight alpha.
    pub stroke: [u8; 4],
    /// Stroke width, logical px.
    pub stroke_width: f32,
    /// Padding.
    pub _pad: f32,
}

/// One stroked overlay line vertex.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct OverlayLineVertex {
    /// Mercator position relative to the mesh origin.
    pub pos: [f32; 2],
    /// Extrusion x at 1/64.
    pub nx: i8,
    /// Extrusion y at 1/64.
    pub ny: i8,
    /// Side, −1 or 1.
    pub side: i8,
    /// Padding.
    pub _pad: i8,
    /// Colour, straight alpha.
    pub color: [u8; 4],
    /// Width, logical px.
    pub width: f32,
}

/// One overlay fill vertex.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct OverlayFillVertex {
    /// Mercator position relative to the mesh origin.
    pub pos: [f32; 2],
    /// Colour, straight alpha.
    pub color: [u8; 4],
}

/// An index or instance range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Range {
    /// First.
    pub start: u32,
    /// Count.
    pub count: u32,
}

impl Range {
    fn since(start: usize, len: usize) -> Self {
        Self {
            start: start as u32,
            count: (len - start) as u32,
        }
    }
}

/// Overlay geometry, in draw order: the S-wave fill (drawn with the basemap,
/// under the county fills, so it shows over the sea as in TREM-Lite), then the
/// ellipse fill, catalogue, paths, wavefront rings, ellipse outline, stations,
/// star.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OverlayMesh {
    /// Mercator origin the positions are relative to.
    pub origin: (f64, f64),
    /// Markers.
    pub markers: Vec<MarkerInstance>,
    /// Line vertices.
    pub line_vertices: Vec<OverlayLineVertex>,
    /// Line indices.
    pub line_indices: Vec<u32>,
    /// Fill vertices.
    pub fill_vertices: Vec<OverlayFillVertex>,
    /// Fill indices.
    pub fill_indices: Vec<u32>,
    /// The S-wave disc (drawn under the land fills).
    pub wave_fill: Range,
    /// The error ellipse's fill.
    pub fills: Range,
    /// Catalogue circles.
    pub catalog: Range,
    /// Paths, rings, ellipse outline.
    pub lines: Range,
    /// Station triangles (and selection rings).
    pub stations: Range,
    /// The star.
    pub star: Range,
}

/// Points along the great circle from `a` to `b` (`(lat, lon)`), `n ≥ 2`, ends included.
pub fn great_circle_points(a: (f64, f64), b: (f64, f64), n: usize) -> Vec<(f64, f64)> {
    let n = n.max(2);
    let (dist, az, _) = qn_core::geo::distance_azimuth(a.0, a.1, b.0, b.1);
    (0..n)
        .map(|i| {
            if i == n - 1 {
                b
            } else {
                qn_core::geo::destination(a.0, a.1, az, dist * i as f64 / (n - 1) as f64)
            }
        })
        .collect()
}

/// A closed ring (`(lat, lon)`, first point repeated) of `steps` points around
/// an ellipse on the ground.
pub fn ellipse_ring(lat: f64, lon: f64, e: ErrorEllipse, steps: usize) -> Vec<(f64, f64)> {
    let steps = steps.max(8);
    let phi = e.azimuth_deg.to_radians();
    let major = (phi.sin(), phi.cos()); // (east, north)
    let minor = (phi.cos(), -phi.sin());
    let mut out: Vec<(f64, f64)> = (0..steps)
        .map(|i| {
            let t = std::f64::consts::TAU * i as f64 / steps as f64;
            let (a, b) = (e.semi_major_km * t.cos(), e.semi_minor_km * t.sin());
            let east = a * major.0 + b * minor.0;
            let north = a * major.1 + b * minor.1;
            let dist = east.hypot(north);
            let bearing = east.atan2(north).to_degrees();
            qn_core::geo::destination(lat, lon, bearing, dist)
        })
        .collect();
    if let Some(&first) = out.first() {
        out.push(first);
    }
    out
}

/// A great-circle ring of `radius_km` around `(lat, lon)` with a vertex about
/// every 8 px at `zoom` (16 to 256 vertices), closed.
pub fn circle_ring(lat: f64, lon: f64, radius_km: f64, zoom: f64) -> Vec<(f64, f64)> {
    let mpp = 156_543.033_92 * lat.to_radians().cos() / 2f64.powf(zoom);
    let circumference_px = std::f64::consts::TAU * radius_km * 1000.0 / mpp.max(1e-9);
    let steps = ((circumference_px / 8.0).ceil() as usize).clamp(16, 256);
    ellipse_ring(lat, lon, ErrorEllipse::circle(radius_km), steps)
}

/// How far (km) a ring grows before it moves a pixel at `zoom`.
pub fn ring_step_km(lat: f64, zoom: f64) -> f64 {
    156_543.033_92 * lat.to_radians().cos() / 2f64.powf(zoom) / 1000.0
}

fn rgba(c: Color32) -> [u8; 4] {
    c.to_srgba_unmultiplied()
}

/// How one marker looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marker {
    /// Its shape.
    pub shape: Shape,
    /// Radius, logical px.
    pub size: f32,
    /// Fill.
    pub fill: Color32,
    /// Outline.
    pub stroke: Color32,
    /// Outline width, logical px.
    pub stroke_width: f32,
}

/// Builds overlay geometry.
pub struct MeshBuilder {
    origin: (f64, f64),
    mesh: OverlayMesh,
}

impl MeshBuilder {
    /// A builder whose positions are relative to the Mercator `origin`.
    pub fn new(origin: (f64, f64)) -> Self {
        Self {
            origin,
            mesh: OverlayMesh {
                origin,
                ..OverlayMesh::default()
            },
        }
    }

    fn rel(&self, lat: f64, lon: f64) -> [f32; 2] {
        [
            (merc_x(lon) - self.origin.0) as f32,
            (merc_y(lat) - self.origin.1) as f32,
        ]
    }

    /// A marker.
    pub fn marker(&mut self, lat: f64, lon: f64, m: Marker) {
        let pos = self.rel(lat, lon);
        self.mesh.markers.push(MarkerInstance {
            pos,
            size: m.size,
            shape: m.shape as u32,
            fill: rgba(m.fill),
            stroke: rgba(m.stroke),
            stroke_width: m.stroke_width,
            _pad: 0.0,
        });
    }

    /// A polyline of `(lat, lon)` points; closed when first == last.
    pub fn line(&mut self, points: &[(f64, f64)], color: Color32, width: f32) {
        let pts: Vec<[f32; 2]> = points.iter().map(|&(la, lo)| self.rel(la, lo)).collect();
        stroke_overlay(
            &pts,
            rgba(color),
            width,
            &mut self.mesh.line_vertices,
            &mut self.mesh.line_indices,
        );
    }

    /// A filled fan around `center` through the closed `ring` (star-shaped rings only).
    pub fn fan(&mut self, center: (f64, f64), ring: &[(f64, f64)], color: Color32) {
        if ring.len() < 3 {
            return;
        }
        let open = if ring.first() == ring.last() {
            &ring[..ring.len() - 1]
        } else {
            ring
        };
        let base = self.mesh.fill_vertices.len() as u32;
        let c = rgba(color);
        let pos = self.rel(center.0, center.1);
        self.mesh
            .fill_vertices
            .push(OverlayFillVertex { pos, color: c });
        for &(la, lo) in open {
            let pos = self.rel(la, lo);
            self.mesh
                .fill_vertices
                .push(OverlayFillVertex { pos, color: c });
        }
        let n = open.len() as u32;
        for i in 0..n {
            self.mesh
                .fill_indices
                .extend_from_slice(&[base, base + 1 + i, base + 1 + (i + 1) % n]);
        }
    }

    /// The finished mesh.
    pub fn finish(self) -> OverlayMesh {
        self.mesh
    }
}

/// A polyline in relative Mercator stroked into a quad strip, with capped miters
/// (TREM-Lite's `stroke_overlay`, with a per-vertex width).
pub fn stroke_overlay(
    pts: &[[f32; 2]],
    color: [u8; 4],
    width: f32,
    out: &mut Vec<OverlayLineVertex>,
    indices: &mut Vec<u32>,
) {
    if pts.len() < 2 {
        return;
    }
    let closed = pts.first() == pts.last();
    let count = if closed { pts.len() - 1 } else { pts.len() };
    if count < 2 {
        return;
    }
    let at = |i: isize| pts[i.rem_euclid(count as isize) as usize];
    let normal = |a: [f32; 2], b: [f32; 2]| -> Option<(f32, f32)> {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = dx.hypot(dy);
        if len < 1e-12 {
            return None;
        }
        Some((-dy / len, dx / len))
    };
    let base = out.len() as u32;
    let mut pushed = 0u32;
    let vertices = if closed { count } else { pts.len() };
    for i in 0..vertices {
        let i = i as isize;
        let prev = if closed || i > 0 {
            normal(at(i - 1), at(i))
        } else {
            None
        };
        let next = if closed || (i as usize) + 1 < pts.len() {
            normal(at(i), at(i + 1))
        } else {
            None
        };
        let n = match (prev, next) {
            (Some(p), Some(n)) => capped_join(p, n),
            (Some(p), None) => p,
            (None, Some(n)) => n,
            (None, None) => continue,
        };
        let nx = (n.0 * NORMAL_SCALE).round().clamp(-127.0, 127.0) as i8;
        let ny = (n.1 * NORMAL_SCALE).round().clamp(-127.0, 127.0) as i8;
        let pos = at(i);
        for (side, (x, y)) in [(1i8, (nx, ny)), (-1, (-nx, -ny))] {
            out.push(OverlayLineVertex {
                pos,
                nx: x,
                ny: y,
                side,
                _pad: 0,
                color,
                width,
            });
        }
        pushed += 1;
    }
    let quads = if closed {
        pushed
    } else {
        pushed.saturating_sub(1)
    };
    for q in 0..quads {
        let a = base + q * 2;
        let b = base + ((q + 1) % pushed.max(1)) * 2;
        indices.extend_from_slice(&[a, a + 1, b, b, a + 1, b + 1]);
    }
}

/// The miter of two unit normals, capped at 2 (rings have gentle corners).
fn capped_join(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    let (n, bevel) = tessellate::join(Some(a), b);
    if !bevel {
        return n;
    }
    let sum = (a.0 + b.0, a.1 + b.1);
    let len = sum.0.hypot(sum.1);
    if len < 1e-3 {
        return b;
    }
    let unit = (sum.0 / len, sum.1 / len);
    (unit.0 * 2.0, unit.1 * 2.0)
}

/// The overlay's own state for a frame: which wavefront radii the mesh was built
/// for, so rings rebuild only when they move a pixel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WaveKey {
    /// P radius, km (or −1).
    pub p: f64,
    /// S radius, km (or −1).
    pub s: f64,
    /// Zoom the rings were sampled for.
    pub zoom: f64,
}

/// The wavefront radii to draw at `now` and zoom, snapped so that a change of
/// less than a pixel keeps the previous key.
pub fn wave_key(w: &Wavefront, now: Epoch, zoom: f64, prev: Option<WaveKey>) -> Option<WaveKey> {
    if !w.active(now) {
        return None;
    }
    let (p, s) = w.radii(now);
    let clip = |r: Option<f64>| r.filter(|r| *r <= w.max_radius_km).unwrap_or(-1.0);
    let key = WaveKey {
        p: clip(p),
        s: clip(s),
        zoom: (zoom * 1000.0).round() / 1000.0,
    };
    if let Some(prev) = prev {
        let step = ring_step_km(w.lat, zoom);
        if prev.zoom == key.zoom
            && (prev.p - key.p).abs() < step
            && (prev.s - key.s).abs() < step
            && (prev.p < 0.0) == (key.p < 0.0)
            && (prev.s < 0.0) == (key.s < 0.0)
        {
            return Some(prev);
        }
    }
    Some(key)
}

/// Builds the overlay mesh for `o` (wavefront radii from `wave`).
pub fn build(o: &MapOverlays, wave: Option<WaveKey>) -> OverlayMesh {
    let origin = mesh_origin(o);
    let mut b = MeshBuilder::new(origin);

    // Fills: the S disc (under the land) and the error ellipse.
    let mut rings: Vec<(Vec<(f64, f64)>, Color32)> = Vec::new();
    if let (Some(w), Some(key)) = (&o.wavefront, wave) {
        if key.s > 0.0 {
            let ring = circle_ring(w.lat, w.lon, key.s, key.zoom);
            if w.s_fill {
                b.fan((w.lat, w.lon), &ring, w.s_color.gamma_multiply(0.25));
            }
            rings.push((ring, w.s_color));
        }
        if key.p > 0.0 {
            rings.insert(0, (circle_ring(w.lat, w.lon, key.p, key.zoom), w.p_color));
        }
    }
    b.mesh.wave_fill = Range::since(0, b.mesh.fill_indices.len());
    let fills_start = b.mesh.fill_indices.len();
    let mut ellipse: Option<(Vec<(f64, f64)>, Color32)> = None;
    if let Some(e) = &o.epicenter
        && let Some(err) = e.error
        && err.semi_major_km > 0.0
    {
        let ring = ellipse_ring(e.lat, e.lon, err, 96);
        b.fan((e.lat, e.lon), &ring, e.color.gamma_multiply(0.12));
        ellipse = Some((ring, e.color));
    }
    b.mesh.fills = Range::since(fills_start, b.mesh.fill_indices.len());

    // Catalogue circles.
    let start = b.mesh.markers.len();
    for ev in &o.catalog {
        b.marker(
            ev.lat,
            ev.lon,
            Marker {
                shape: Shape::Circle,
                size: catalog_radius(ev.magnitude),
                fill: ev.fill,
                stroke: ev.stroke,
                stroke_width: 1.2,
            },
        );
    }
    b.mesh.catalog = Range::since(start, b.mesh.markers.len());

    // Paths, rings, the ellipse outline.
    let start = b.mesh.line_indices.len();
    for p in &o.paths {
        let (dist, _, _) = qn_core::geo::distance_azimuth(p.from.0, p.from.1, p.to.0, p.to.1);
        let n = ((dist / 20.0).ceil() as usize).clamp(2, 128);
        b.line(&great_circle_points(p.from, p.to, n), p.color, p.width);
    }
    for (ring, color) in &rings {
        b.line(ring, *color, 1.5);
    }
    if let Some((ring, color)) = &ellipse {
        b.line(ring, *color, 1.5);
    }
    b.mesh.lines = Range::since(start, b.mesh.line_indices.len());

    // Stations: selection rings under their triangles.
    let start = b.mesh.markers.len();
    for st in o.stations.iter().filter(|s| s.selected) {
        b.marker(
            st.lat,
            st.lon,
            Marker {
                shape: Shape::Circle,
                size: st.size + 4.0,
                fill: Color32::TRANSPARENT,
                stroke: Color32::from_rgb(0x4f, 0xc3, 0xf7),
                stroke_width: 2.0,
            },
        );
    }
    for st in &o.stations {
        b.marker(
            st.lat,
            st.lon,
            Marker {
                shape: Shape::Triangle,
                size: st.size,
                fill: st.fill,
                stroke: st.outline,
                stroke_width: 1.0,
            },
        );
    }
    b.mesh.stations = Range::since(start, b.mesh.markers.len());

    let start = b.mesh.markers.len();
    if let Some(e) = &o.epicenter {
        b.marker(
            e.lat,
            e.lon,
            Marker {
                shape: Shape::Star,
                size: e.size,
                fill: e.color,
                stroke: Color32::BLACK,
                stroke_width: 1.5,
            },
        );
    }
    b.mesh.star = Range::since(start, b.mesh.markers.len());
    b.finish()
}

/// The Mercator point the mesh is built around: the epicentre, else the first
/// station or event.
fn mesh_origin(o: &MapOverlays) -> (f64, f64) {
    let (lat, lon) = o
        .epicenter
        .as_ref()
        .map(|e| (e.lat, e.lon))
        .or_else(|| o.stations.first().map(|s| (s.lat, s.lon)))
        .or_else(|| o.catalog.first().map(|c| (c.lat, c.lon)))
        .or_else(|| o.wavefront.as_ref().map(|w| (w.lat, w.lon)))
        .unwrap_or((23.5, 121.0));
    (merc_x(lon), merc_y(lat))
}

/// The station under `pointer` (logical px in the map rect), nearest first,
/// within its size plus `slop` px. `project` maps `(lat, lon)` to the same space.
pub fn hit_station(
    stations: &[StationMarker],
    pointer: (f64, f64),
    slop: f64,
    mut project: impl FnMut(f64, f64) -> (f64, f64),
) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (i, s) in stations.iter().enumerate() {
        let (x, y) = project(s.lat, s.lon);
        let d = (x - pointer.0).hypot(y - pointer.1);
        if d <= f64::from(s.size) + slop && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((i, d));
        }
    }
    best.map(|(i, _)| i)
}

/// Pixels per Mercator unit at `zoom` (for converting the mesh to screen).
pub fn merc_scale(zoom: f64) -> f64 {
    world_size(zoom)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, eps: f64) -> bool {
        (a - b).abs() < eps
    }

    #[test]
    fn great_circle_endpoints_and_spacing() {
        let pts = great_circle_points((23.0, 120.0), (25.0, 122.0), 11);
        assert_eq!(pts.len(), 11);
        assert_eq!(pts[0], (23.0, 120.0));
        assert_eq!(pts[10], (25.0, 122.0));
        let d = |a: (f64, f64), b: (f64, f64)| qn_core::geo::distance_km(a.0, a.1, b.0, b.1);
        let step = d(pts[0], pts[1]);
        for w in pts.windows(2) {
            assert!((d(w[0], w[1]) - step).abs() < 1e-3);
        }
        assert_eq!(great_circle_points((0.0, 0.0), (0.0, 1.0), 0).len(), 2);
    }

    #[test]
    fn an_ellipse_has_its_axes_where_its_azimuth_says() {
        let e = ErrorEllipse {
            semi_major_km: 10.0,
            semi_minor_km: 4.0,
            azimuth_deg: 90.0,
        };
        // Fewer than 8 steps are raised to 8.
        let ring = ellipse_ring(23.0, 121.0, e, 4);
        assert_eq!(ring.len(), 9);
        assert_eq!(ring[0], ring[8]);
        let d = |p: (f64, f64)| qn_core::geo::distance_km(23.0, 121.0, p.0, p.1);
        // t = 0 is along the major axis (east), t = 90° along the minor (south).
        assert!(close(d(ring[0]), 10.0, 1e-6));
        assert!(ring[0].1 > 121.0 && close(ring[0].0, 23.0, 1e-3));
        assert!(close(d(ring[2]), 4.0, 1e-6));
        assert!(ring[2].0 < 23.0);
        let c = ErrorEllipse::circle(5.0);
        assert!(
            ellipse_ring(23.0, 121.0, c, 32)
                .iter()
                .all(|p| close(d(*p), 5.0, 1e-6))
        );
    }

    #[test]
    fn rings_get_finer_with_zoom() {
        let coarse = circle_ring(23.0, 121.0, 10.0, 5.0);
        let fine = circle_ring(23.0, 121.0, 100.0, 12.0);
        assert_eq!(coarse.len(), 17, "16 at least, closed");
        assert_eq!(fine.len(), 257, "256 at most, closed");
        assert!(ring_step_km(23.0, 7.0) > ring_step_km(23.0, 8.0));
    }

    #[test]
    fn wavefronts_surface_after_the_depth_and_stop_at_their_reach() {
        let w = Wavefront::new(23.0, 121.0, 30.0, 100.0);
        assert_eq!(w.radii(100.0), (None, None));
        // 10 s: P has travelled 60 km (surface radius √(60² − 30²)), S 35 km.
        let (p, s) = w.radii(110.0);
        assert!(close(p.unwrap(), (60f64 * 60.0 - 900.0).sqrt(), 1e-9));
        assert!(close(s.unwrap(), (35f64 * 35.0 - 900.0).sqrt(), 1e-9));
        assert!(w.active(110.0) && !w.active(99.0));
        assert!(!w.active(100.0 + 1000.0));
    }

    #[test]
    fn a_ring_moving_less_than_a_pixel_keeps_its_key() {
        let w = Wavefront::new(23.0, 121.0, 10.0, 0.0);
        let k1 = wave_key(&w, 20.0, 7.0, None).unwrap();
        let step = ring_step_km(23.0, 7.0);
        let small_dt = step / w.vp * 0.3;
        let k2 = wave_key(&w, 20.0 + small_dt, 7.0, Some(k1)).unwrap();
        assert_eq!(k1, k2);
        let k3 = wave_key(&w, 25.0, 7.0, Some(k1)).unwrap();
        assert!(k3.p > k1.p);
        assert!(wave_key(&w, -5.0, 7.0, Some(k1)).is_none());
    }

    #[test]
    fn the_mesh_puts_each_overlay_in_its_range() {
        let mut o = MapOverlays::default();
        let mut st = StationMarker::new("TW.A", 24.0, 121.5, Color32::RED);
        st.selected = true;
        o.stations = vec![st, StationMarker::new("TW.B", 23.5, 120.5, Color32::GREEN)];
        let mut e = Epicenter::new(23.8, 121.2);
        e.error = Some(ErrorEllipse::circle(5.0));
        o.epicenter = Some(e);
        o.paths = vec![GreatCircle {
            from: (23.8, 121.2),
            to: (24.0, 121.5),
            color: Color32::WHITE,
            width: 1.5,
        }];
        o.catalog = vec![CatalogEvent {
            lat: 22.0,
            lon: 120.0,
            magnitude: Some(5.0),
            stroke: Color32::WHITE,
            fill: Color32::TRANSPARENT,
        }];
        o.wavefront = Some(Wavefront::new(23.8, 121.2, 10.0, 0.0));
        let key = wave_key(o.wavefront.as_ref().unwrap(), 10.0, 7.0, None);
        let m = build(&o, key);
        assert_eq!(m.catalog, Range { start: 0, count: 1 });
        // A selection ring, then the two triangles.
        assert_eq!(m.stations, Range { start: 1, count: 3 });
        assert_eq!(m.markers[1].shape, Shape::Circle as u32);
        assert_eq!(m.markers[2].shape, Shape::Triangle as u32);
        assert_eq!(m.star, Range { start: 4, count: 1 });
        assert_eq!(m.markers[4].shape, Shape::Star as u32);
        // The star sits on the origin.
        assert_eq!(m.markers[4].pos, [0.0, 0.0]);
        assert!(m.fills.count > 0 && m.lines.count > 0 && m.wave_fill.count > 0);
        assert_eq!(m.wave_fill.start + m.wave_fill.count, m.fills.start);
        assert_eq!(m.lines.start + m.lines.count, m.line_indices.len() as u32);
        assert!(
            m.line_indices
                .iter()
                .all(|&i| (i as usize) < m.line_vertices.len())
        );
        assert!(
            m.fill_indices
                .iter()
                .all(|&i| (i as usize) < m.fill_vertices.len())
        );
        assert_eq!(catalog_radius(Some(5.0)), 10.0);
        assert_eq!(catalog_radius(None), 5.2);
    }

    #[test]
    fn a_closed_ring_strokes_into_a_closed_strip() {
        let (mut v, mut i) = (Vec::new(), Vec::new());
        let ring = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 0.0]];
        stroke_overlay(&ring, [255; 4], 2.0, &mut v, &mut i);
        assert_eq!(v.len(), 6);
        assert_eq!(i.len(), 18);
        assert!(v.iter().all(|v| v.width == 2.0));
    }

    #[test]
    fn hover_hits_the_nearest_station_within_reach() {
        let st = vec![
            StationMarker::new("A", 0.0, 0.0, Color32::RED),
            StationMarker::new("B", 0.0, 0.0, Color32::RED),
        ];
        // Project A to (100, 100), B to (106, 100).
        let mut k = 0;
        let project = |_: f64, _: f64| {
            k += 1;
            if k % 2 == 1 {
                (100.0, 100.0)
            } else {
                (106.0, 100.0)
            }
        };
        assert_eq!(hit_station(&st, (104.0, 100.0), 3.0, project), Some(1));
        assert_eq!(
            hit_station(&st, (300.0, 100.0), 3.0, |_, _| (100.0, 100.0)),
            None
        );
    }
}
