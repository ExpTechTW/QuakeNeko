//! Pure-Rust 1920×1080 headless seismological location report renderer.
//!
//! Draws a high-resolution Dark or Light share card with:
//! - Left panel (`0..1040 px`): Taiwan & East Asia vector basemap (`EQBM` v2),
//!   lat/lon graticule, epicenter↔station raypaths, ERH error circle,
//!   residual-colored station triangles with collision-avoided labels,
//!   red epicenter `×`, scale bar, and legend.
//! - Right card (`1060..1884 px`): QuakeNeko brand header, source & quality badges,
//!   geocoded Taiwan place headline, origin time & coordinates, 3 hero metric tiles,
//!   2×4 hypocenter/uncertainty grid, multi-magnitude strip + CMT focal-mechanism
//!   beachball, multi-station vertical waveforms with P/S markers, and station
//!   arrivals table.

use serde::{Deserialize, Serialize};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Rect, Stroke, StrokeDash,
    Transform,
};

use crate::basemap::{Basemap, Ring, is_seam, lonlat_to_world, world_to_lonlat};
use crate::beachball::draw_beachball;
use crate::text::{Align, Fonts, Style};

pub const WIDTH: u32 = 1920;
pub const HEIGHT: u32 = 1080;

const MAP_W: f32 = 1040.0;
const CARD_X: f32 = 1060.0;
const CARD_Y: f32 = 34.0;
const CARD_W: f32 = 826.0;
const CARD_H: f32 = 1012.0;
const CARD_PAD_X: f32 = 34.0;
const CONTENT_X: f32 = CARD_X + CARD_PAD_X;
const CONTENT_W: f32 = CARD_W - CARD_PAD_X * 2.0;
const CONTENT_R: f32 = CONTENT_X + CONTENT_W;
const EARTH_RADIUS_KM: f64 = 6371.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Dark,
    Light,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StationPinInput {
    pub code: String,
    pub lat: f64,
    pub lon: f64,
    pub used: bool,
    /// Mean absolute or signed residual in seconds for coloring (None if unused).
    pub residual_s: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArrivalRowInput {
    pub station: String,
    pub phase: String,
    /// Formatted arrival time string (e.g. `17:39:27.03`).
    pub time_str: String,
    pub distance_km: f64,
    pub azimuth_deg: f64,
    pub residual_s: f64,
    pub weight: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MagnitudeInput {
    pub label: String,
    pub value: f64,
    pub uncertainty: Option<f64>,
    pub stations: Option<usize>,
    pub preferred: bool,
    /// The method saturates: drawn as `≥6.6`.
    #[serde(default)]
    pub lower_bound: bool,
}

/// A magnitude as the report draws it: one decimal, `≥` before a lower
/// bound.
fn magnitude_text(value: f64, lower_bound: bool) -> String {
    if lower_bound {
        format!("≥{value:.1}")
    } else {
        format!("{value:.1}")
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FocalPlaneInput {
    pub strike_deg: f64,
    pub dip_deg: f64,
    pub rake_deg: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CmtInput {
    pub mw: f64,
    pub variance_reduction: f64,
    pub double_couple: f64,
    pub depth_km: f64,
    pub stations: usize,
    pub moment_tensor: [f64; 6],
    pub np1: FocalPlaneInput,
    pub np2: FocalPlaneInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaveformStripInput {
    pub station: String,
    pub channel: String,
    pub distance_km: f64,
    /// Window start offset relative to origin time (seconds).
    pub start_rel_s: f64,
    /// Window duration (seconds).
    pub duration_s: f64,
    /// Normalized vertical-component samples in `[-1.0, 1.0]`.
    pub samples: Vec<f32>,
    /// P pick time relative to origin time (seconds), if available.
    pub p_rel_s: Option<f64>,
    /// S pick time relative to origin time (seconds), if available.
    pub s_rel_s: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocationReportInput {
    /// Source badge label, e.g. `"自動定位"` or `"手動定位"`.
    pub source_label: String,
    /// Optional revision badge, e.g. `"更正報 #2"`.
    pub revision_label: Option<String>,
    /// Optional place override (used if outside embedded Taiwan basemap polygons).
    pub place_override: Option<String>,
    /// Origin time formatted for display, e.g. `"2026-12-13 17:39:06.87 UTC+8"`.
    pub origin_time_str: String,
    pub lat: f64,
    pub lon: f64,
    pub depth_km: f64,
    /// The locator held the depth at `depth_km` (a regional location whose
    /// stations cannot resolve it): drawn as fixed, without an ERZ.
    #[serde(default)]
    pub depth_fixed: bool,
    pub rms_s: f64,
    pub erh_km: Option<f64>,
    pub erz_km: Option<f64>,
    pub gap_deg: f64,
    pub dmin_km: f64,
    pub p_phases: usize,
    pub s_phases: usize,
    pub used_stations: usize,
    /// Quality grade letter (`"A"`, `"B"`, `"C"`, `"D"`).
    pub quality: String,
    pub model_name: String,
    pub preferred_mag_label: Option<String>,
    pub preferred_mag_value: Option<f64>,
    pub preferred_mag_err: Option<f64>,
    pub preferred_mag_stations: Option<usize>,
    /// The preferred magnitude is a lower bound (the method saturates).
    #[serde(default)]
    pub preferred_mag_lower_bound: bool,
    pub magnitudes: Vec<MagnitudeInput>,
    pub cmt: Option<CmtInput>,
    pub stations: Vec<StationPinInput>,
    pub arrivals: Vec<ArrivalRowInput>,
    pub waveforms: Vec<WaveformStripInput>,
    pub app_version: String,
}

#[derive(Clone, Copy)]
struct Palette {
    sea: Color,
    land: Color,
    town_border: Color,
    county_border: Color,
    county_stroke_w: f32,
    graticule: Color,
    raypath: Color,
    card: Color,
    card_edge: Color,
    surface: Color,
    surface_edge: Color,
    title: Color,
    body: Color,
    value: Color,
    label: Color,
    divider: Color,
    pill_bg: Color,
    halo: Color,
    wave_bg: Color,
    wave_line: Color,
    wave_zero: Color,
    accent: Color,
    epicenter: Color,
    epicenter_outline: Color,
    p_color: Color,
    s_color: Color,
    res_good: Color,
    res_mid: Color,
    res_bad: Color,
    unused_sta: Color,
    beach_comp: Color,
    beach_dilat: Color,
    beach_stroke: Color,
    shadow_alpha: f32,
}

fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::from_rgba8(r, g, b, a)
}

fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgba8(r, g, b, 255)
}

fn palette(theme: Theme) -> Palette {
    match theme {
        Theme::Dark => Palette {
            sea: rgb(0x20, 0x21, 0x27),
            land: rgb(0x40, 0x41, 0x47),
            town_border: rgb(0x55, 0x57, 0x5D),
            county_border: rgb(0xA9, 0xB4, 0xBC),
            county_stroke_w: 1.25,
            graticule: rgba(0xFF, 0xFF, 0xFF, 22),
            raypath: rgba(0x60, 0xA5, 0xFA, 90),
            card: rgb(0x25, 0x27, 0x2E),
            card_edge: rgba(0xFF, 0xFF, 0xFF, 24),
            surface: rgb(0x2E, 0x31, 0x3A),
            surface_edge: rgba(0xFF, 0xFF, 0xFF, 18),
            title: rgb(0xF4, 0xF5, 0xF7),
            body: rgb(0xCE, 0xD2, 0xD9),
            value: rgb(0xFF, 0xFF, 0xFF),
            label: rgb(0x96, 0x9C, 0xA6),
            divider: rgb(0x3F, 0x43, 0x4E),
            pill_bg: rgba(0x1E, 0x20, 0x26, 222),
            halo: rgba(0x1B, 0x1C, 0x21, 235),
            wave_bg: rgb(0x1D, 0x1F, 0x25),
            wave_line: rgb(0xD8, 0xE2, 0xEE),
            wave_zero: rgba(0xFF, 0xFF, 0xFF, 24),
            accent: rgb(0xF5, 0x9E, 0x0B),
            epicenter: rgb(0xEF, 0x44, 0x44),
            epicenter_outline: rgb(0xFF, 0xFF, 0xFF),
            p_color: rgb(0xF8, 0x71, 0x71),
            s_color: rgb(0x34, 0xD3, 0x99),
            res_good: rgb(0x22, 0xC5, 0x5E),
            res_mid: rgb(0xF5, 0x9E, 0x0B),
            res_bad: rgb(0xEF, 0x44, 0x44),
            unused_sta: rgb(0x7B, 0x82, 0x90),
            beach_comp: rgb(0xF5, 0x9E, 0x0B),
            beach_dilat: rgb(0x22, 0x24, 0x2B),
            beach_stroke: rgb(0xE5, 0xE7, 0xEB),
            shadow_alpha: 0.34,
        },
        Theme::Light => Palette {
            sea: rgb(0xE0, 0xE0, 0xE0),
            land: rgb(0xAD, 0xAD, 0xAD),
            town_border: rgb(0x9C, 0x9C, 0x9C),
            county_border: rgb(0x75, 0x75, 0x75),
            county_stroke_w: 1.55,
            graticule: rgba(0x00, 0x00, 0x00, 22),
            raypath: rgba(0x25, 0x63, 0xEB, 92),
            card: rgb(0xFC, 0xFC, 0xFC),
            card_edge: rgba(0x00, 0x00, 0x00, 18),
            surface: rgb(0xF3, 0xF5, 0xF6),
            surface_edge: rgba(0x00, 0x00, 0x00, 15),
            title: rgb(0x16, 0x1D, 0x1D),
            body: rgb(0x3B, 0x46, 0x47),
            value: rgb(0x14, 0x26, 0x28),
            label: rgb(0x5E, 0x70, 0x73),
            divider: rgb(0xD2, 0xDA, 0xDC),
            pill_bg: rgba(0xFC, 0xFC, 0xFC, 232),
            halo: rgba(0xFC, 0xFC, 0xFC, 240),
            wave_bg: rgb(0xF6, 0xF8, 0xF9),
            wave_line: rgb(0x1E, 0x29, 0x3B),
            wave_zero: rgba(0x00, 0x00, 0x00, 22),
            accent: rgb(0xD9, 0x77, 0x06),
            epicenter: rgb(0xE5, 0x39, 0x35),
            epicenter_outline: rgb(0xFF, 0xFF, 0xFF),
            p_color: rgb(0xDC, 0x26, 0x26),
            s_color: rgb(0x05, 0x96, 0x69),
            res_good: rgb(0x16, 0xA3, 0x4A),
            res_mid: rgb(0xD9, 0x77, 0x06),
            res_bad: rgb(0xDC, 0x26, 0x26),
            unused_sta: rgb(0x64, 0x74, 0x8B),
            beach_comp: rgb(0x1E, 0x29, 0x3B),
            beach_dilat: rgb(0xFF, 0xFF, 0xFF),
            beach_stroke: rgb(0x1E, 0x29, 0x3B),
            shadow_alpha: 0.14,
        },
    }
}

/// Renders a 1920×1080 PNG report image completely headlessly in pure Rust.
pub fn render_location_report(
    input: &LocationReportInput,
    theme: Theme,
    fonts: &Fonts,
) -> Result<Vec<u8>, String> {
    let basemap = Basemap::embedded()?;
    let pal = palette(theme);
    let mut pixmap =
        Pixmap::new(WIDTH, HEIGHT).ok_or_else(|| "failed to allocate pixmap".to_string())?;
    pixmap.fill(pal.sea);

    // 1. Left-side map canvas (drawn across the full background so the right card floats over it).
    let view = MapViewport::fit(input);
    draw_basemap(&mut pixmap, basemap, &view, &pal);
    draw_graticule(&mut pixmap, &view, &pal, fonts);
    draw_map_overlays(&mut pixmap, input, &view, &pal, fonts);
    draw_scale_bar(&mut pixmap, &view, &pal, fonts);
    draw_map_legend(&mut pixmap, &pal, fonts);

    // 2. Right-side floating rounded report card.
    draw_card_container(&mut pixmap, &pal);
    draw_card_content(&mut pixmap, input, basemap, &pal, fonts);

    pixmap
        .encode_png()
        .map_err(|e| format!("failed to encode PNG: {e}"))
}

// =============================================================================
// Map Viewport & Basemap Rendering
// =============================================================================

struct MapViewport {
    cx_w: f64,
    cy_w: f64,
    scale: f64,
    center_px: f32,
    center_py: f32,
    center_lat: f64,
}

impl MapViewport {
    fn fit(input: &LocationReportInput) -> Self {
        let (ex, ey) = lonlat_to_world(input.lon, input.lat);
        let mut min_x = ex;
        let mut max_x = ex;
        let mut min_y = ey;
        let mut max_y = ey;

        // Include used stations within 600 km so teleseismic outliers never crush Taiwan to a dot.
        let mut included_used = 0usize;
        for sta in &input.stations {
            if !sta.used {
                continue;
            }
            let dist = haversine_km(input.lat, input.lon, sta.lat, sta.lon);
            if dist <= 600.0 {
                let (sx, sy) = lonlat_to_world(sta.lon, sta.lat);
                min_x = min_x.min(sx);
                max_x = max_x.max(sx);
                min_y = min_y.min(sy);
                max_y = max_y.max(sy);
                included_used += 1;
            }
        }

        // If no nearby used stations, include nearby stations for geographic context.
        if included_used == 0 {
            for sta in &input.stations {
                let dist = haversine_km(input.lat, input.lon, sta.lat, sta.lon);
                if dist <= 350.0 {
                    let (sx, sy) = lonlat_to_world(sta.lon, sta.lat);
                    min_x = min_x.min(sx);
                    max_x = max_x.max(sx);
                    min_y = min_y.min(sy);
                    max_y = max_y.max(sy);
                }
            }
        }

        // Keep epicenter comfortably framed near center while showing all used stations.
        let half_x = (max_x - ex).abs().max((ex - min_x).abs());
        let half_y = (max_y - ey).abs().max((ey - min_y).abs());
        let span_x = (max_x - min_x).max(half_x * 1.45);
        let span_y = (max_y - min_y).max(half_y * 1.45);

        // Minimum framing span ~2.2° latitude so Taiwan counties/coastlines keep clean margin.
        let (_, y_n) = lonlat_to_world(input.lon, (input.lat + 1.1).min(82.0));
        let (_, y_s) = lonlat_to_world(input.lon, (input.lat - 1.1).max(-82.0));
        let min_span = (y_s - y_n).abs();

        let padded_w = (span_x.max(min_span) * 1.52).max(min_span);
        let padded_h = (span_y.max(min_span) * 1.48).max(min_span);

        let avail_w = f64::from(MAP_W) - 110.0;
        let avail_h = f64::from(HEIGHT) - 150.0;
        let scale = (avail_w / padded_w).min(avail_h / padded_h);

        // Blend bounding-box midpoint with epicenter (60% bbox midpoint, 40% epicenter)
        // so the epicenter stays prominent while stations remain inside the map window.
        let mid_x = (min_x + max_x) * 0.5;
        let mid_y = (min_y + max_y) * 0.5;
        let cx_w = mid_x * 0.65 + ex * 0.35;
        let cy_w = mid_y * 0.65 + ey * 0.35;
        let (_, center_lat) = world_to_lonlat(cx_w, cy_w);

        Self {
            cx_w,
            cy_w,
            scale,
            center_px: MAP_W * 0.5,
            center_py: (HEIGHT as f32) * 0.49,
            center_lat,
        }
    }

    fn world_to_px(&self, wx: f64, wy: f64) -> (f32, f32) {
        let px = self.center_px + ((wx - self.cx_w) * self.scale) as f32;
        let py = self.center_py + ((wy - self.cy_w) * self.scale) as f32;
        (px, py)
    }

    fn lonlat_to_px(&self, lon: f64, lat: f64) -> (f32, f32) {
        let (wx, wy) = lonlat_to_world(lon, lat);
        self.world_to_px(wx, wy)
    }

    fn px_to_lonlat(&self, px: f32, py: f32) -> (f64, f64) {
        let wx = self.cx_w + f64::from(px - self.center_px) / self.scale;
        let wy = self.cy_w + f64::from(py - self.center_py) / self.scale;
        world_to_lonlat(wx, wy)
    }

    fn km_to_px(&self, km: f64, lat: f64) -> f32 {
        let cos_lat = lat.to_radians().cos().max(0.05);
        let units_per_km = crate::basemap::WORLD / (40_075.017 * cos_lat);
        (km * units_per_km * self.scale) as f32
    }
}

fn draw_basemap(pixmap: &mut Pixmap, map: &Basemap, view: &MapViewport, pal: &Palette) {
    // 1. Land fill (`map.land` holds East Asia outside Taiwan; `map.counties` + `map.towns`
    // hold Taiwan's landmasses). Fill all three with `pal.land` so Taiwan contrasts sharply
    // against the sea.
    let mut land_paint = Paint::default();
    land_paint.set_color(pal.land);
    land_paint.anti_alias = true;
    for rings in [&map.land, &map.counties, &map.towns] {
        if let Some(path) = build_fill_path(rings, view) {
            pixmap.fill_path(
                &path,
                &land_paint,
                FillRule::EvenOdd,
                Transform::identity(),
                None,
            );
        }
    }

    // 1b. Subtle coastline outline on global/East Asia land polygons.
    if let Some(path) = build_border_path(&map.land, view) {
        let mut paint = Paint::default();
        paint.set_color(pal.county_border);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: 0.9,
            line_join: LineJoin::Round,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    // 2. Town boundaries (skipping tile clip seams)
    if let Some(path) = build_border_path(&map.towns, view) {
        let mut paint = Paint::default();
        paint.set_color(pal.town_border);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: 0.75,
            line_join: LineJoin::Round,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    // 3. County boundaries (skipping tile clip seams)
    if let Some(path) = build_border_path(&map.counties, view) {
        let mut paint = Paint::default();
        paint.set_color(pal.county_border);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: pal.county_stroke_w,
            line_join: LineJoin::Round,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn build_fill_path(rings: &[Ring], view: &MapViewport) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let max_x = WIDTH as f32 + 64.0;
    let max_y = HEIGHT as f32 + 64.0;
    for ring in rings {
        if ring.len() < 3 {
            continue;
        }
        let mut any_visible = false;
        let mut r_min_x = f32::INFINITY;
        let mut r_max_x = f32::NEG_INFINITY;
        let mut r_min_y = f32::INFINITY;
        let mut r_max_y = f32::NEG_INFINITY;
        for pt in ring {
            let (px, py) = view.world_to_px(f64::from(pt[0]), f64::from(pt[1]));
            r_min_x = r_min_x.min(px);
            r_max_x = r_max_x.max(px);
            r_min_y = r_min_y.min(py);
            r_max_y = r_max_y.max(py);
        }
        if r_max_x >= -64.0 && r_min_x <= max_x && r_max_y >= -64.0 && r_min_y <= max_y {
            any_visible = true;
        }
        if !any_visible {
            continue;
        }
        for (i, pt) in ring.iter().enumerate() {
            let (px, py) = view.world_to_px(f64::from(pt[0]), f64::from(pt[1]));
            if i == 0 {
                pb.move_to(px, py);
            } else {
                pb.line_to(px, py);
            }
        }
        pb.close();
    }
    pb.finish()
}

fn build_border_path(rings: &[Ring], view: &MapViewport) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let max_x = WIDTH as f32 + 64.0;
    let max_y = HEIGHT as f32 + 64.0;
    for ring in rings {
        let n = ring.len();
        if n < 2 {
            continue;
        }
        let mut r_min_x = f32::INFINITY;
        let mut r_max_x = f32::NEG_INFINITY;
        let mut r_min_y = f32::INFINITY;
        let mut r_max_y = f32::NEG_INFINITY;
        for pt in ring {
            let (px, py) = view.world_to_px(f64::from(pt[0]), f64::from(pt[1]));
            r_min_x = r_min_x.min(px);
            r_max_x = r_max_x.max(px);
            r_min_y = r_min_y.min(py);
            r_max_y = r_max_y.max(py);
        }
        if r_max_x < -64.0 || r_min_x > max_x || r_max_y < -64.0 || r_min_y > max_y {
            continue;
        }
        for i in 0..n {
            let a = ring[i];
            let b = ring[(i + 1) % n];
            if is_seam(a, b) {
                continue;
            }
            let (ax, ay) = view.world_to_px(f64::from(a[0]), f64::from(a[1]));
            let (bx, by) = view.world_to_px(f64::from(b[0]), f64::from(b[1]));
            pb.move_to(ax, ay);
            pb.line_to(bx, by);
        }
    }
    pb.finish()
}

fn draw_graticule(pixmap: &mut Pixmap, view: &MapViewport, pal: &Palette, fonts: &Fonts) {
    let (lon_min, lat_max) = view.px_to_lonlat(0.0, 0.0);
    let (lon_max, lat_min) = view.px_to_lonlat(MAP_W, HEIGHT as f32);
    let lat_span = (lat_max - lat_min).abs();
    let step = if lat_span <= 1.8 {
        0.5
    } else if lat_span <= 5.5 {
        1.0
    } else if lat_span <= 12.0 {
        2.0
    } else {
        5.0
    };

    let mut pb = PathBuilder::new();
    let mut lon = (lon_min / step).floor() * step;
    while lon <= lon_max + step {
        let (x, _) = view.lonlat_to_px(lon, view.center_lat);
        if x > 18.0 && x < MAP_W - 18.0 {
            pb.move_to(x, 0.0);
            pb.line_to(x, HEIGHT as f32);
        }
        lon += step;
    }
    let mut lat = (lat_min / step).floor() * step;
    while lat <= lat_max + step {
        let (_, y) = view.lonlat_to_px(121.0, lat);
        if y > 18.0 && y < HEIGHT as f32 - 18.0 {
            pb.move_to(0.0, y);
            pb.line_to(MAP_W, y);
        }
        lat += step;
    }
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(pal.graticule);
        let stroke = Stroke {
            width: 1.0,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    let lbl_style = Style::new(13.0, pal.label);
    let mut lon = (lon_min / step).floor() * step;
    while lon <= lon_max + step {
        let (x, _) = view.lonlat_to_px(lon, view.center_lat);
        if x > 56.0 && x < MAP_W - 56.0 {
            let txt = format_lon_short(lon, step);
            fonts.draw_halo(
                pixmap,
                &txt,
                x,
                24.0,
                Align::Center,
                &lbl_style,
                pal.halo,
                3.0,
            );
        }
        lon += step;
    }
    let mut lat = (lat_min / step).floor() * step;
    while lat <= lat_max + step {
        let (_, y) = view.lonlat_to_px(121.0, lat);
        if y > 48.0 && y < HEIGHT as f32 - 96.0 {
            let txt = format_lat_short(lat, step);
            fonts.draw_halo(
                pixmap,
                &txt,
                14.0,
                y + 4.0,
                Align::Left,
                &lbl_style,
                pal.halo,
                3.0,
            );
        }
        lat += step;
    }
}

fn draw_map_overlays(
    pixmap: &mut Pixmap,
    input: &LocationReportInput,
    view: &MapViewport,
    pal: &Palette,
    fonts: &Fonts,
) {
    let (ex, ey) = view.lonlat_to_px(input.lon, input.lat);

    // 1. Raypaths from epicenter to used stations.
    let mut ray_pb = PathBuilder::new();
    for sta in &input.stations {
        if !sta.used {
            continue;
        }
        let (sx, sy) = view.lonlat_to_px(sta.lon, sta.lat);
        if !(-200.0..=MAP_W + 200.0).contains(&sx)
            || !(-200.0..=HEIGHT as f32 + 200.0).contains(&sy)
        {
            continue;
        }
        ray_pb.move_to(ex, ey);
        ray_pb.line_to(sx, sy);
    }
    if let Some(path) = ray_pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(pal.raypath);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: 1.5,
            dash: StrokeDash::new(vec![6.0, 5.0], 0.0),
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    // 2. ERH horizontal error circle around epicenter (if reasonable size on screen).
    if let Some(erh_km) = input.erh_km
        && erh_km.is_finite()
        && erh_km >= 0.3
    {
        let r_px = view.km_to_px(erh_km, input.lat);
        if (6.0..=260.0).contains(&r_px)
            && let Some(circle) = PathBuilder::from_circle(ex, ey, r_px)
        {
            let mut fill_p = Paint::default();
            fill_p.set_color(rgba(0xEF, 0x44, 0x44, 34));
            fill_p.anti_alias = true;
            pixmap.fill_path(
                &circle,
                &fill_p,
                FillRule::Winding,
                Transform::identity(),
                None,
            );

            let mut stroke_p = Paint::default();
            stroke_p.set_color(rgba(0xEF, 0x44, 0x44, 180));
            stroke_p.anti_alias = true;
            let stroke = Stroke {
                width: 1.6,
                dash: StrokeDash::new(vec![7.0, 5.0], 0.0),
                ..Stroke::default()
            };
            pixmap.stroke_path(&circle, &stroke_p, &stroke, Transform::identity(), None);
        }
    }

    // 3. Unused reference stations (small muted triangles).
    for sta in &input.stations {
        if sta.used {
            continue;
        }
        let (sx, sy) = view.lonlat_to_px(sta.lon, sta.lat);
        if !(10.0..=MAP_W - 10.0).contains(&sx) || !(10.0..=HEIGHT as f32 - 10.0).contains(&sy) {
            continue;
        }
        draw_triangle(pixmap, sx, sy, 5.2, pal.unused_sta, pal.halo, 1.2);
    }

    // 4. Used stations (larger residual-colored triangles + collision-avoided labels).
    let mut placed_boxes: Vec<[f32; 4]> = vec![
        // Reserve epicenter area and bottom map pills.
        [ex - 26.0, ey - 26.0, ex + 26.0, ey + 26.0],
        [16.0, HEIGHT as f32 - 110.0, 320.0, HEIGHT as f32 - 16.0],
        [
            560.0,
            HEIGHT as f32 - 110.0,
            MAP_W - 12.0,
            HEIGHT as f32 - 16.0,
        ],
    ];
    let sta_lbl_style = Style::new(14.5, pal.title);

    // Draw used stations sorted by distance so nearest stations claim label slots first.
    let mut used_indices: Vec<usize> = input
        .stations
        .iter()
        .enumerate()
        .filter(|(_, s)| s.used)
        .map(|(i, _)| i)
        .collect();
    used_indices.sort_by(|&a, &b| {
        let da = haversine_km(
            input.lat,
            input.lon,
            input.stations[a].lat,
            input.stations[a].lon,
        );
        let db = haversine_km(
            input.lat,
            input.lon,
            input.stations[b].lat,
            input.stations[b].lon,
        );
        da.total_cmp(&db)
    });

    for idx in used_indices {
        let sta = &input.stations[idx];
        let (sx, sy) = view.lonlat_to_px(sta.lon, sta.lat);
        if !(14.0..=MAP_W - 14.0).contains(&sx) || !(14.0..=HEIGHT as f32 - 14.0).contains(&sy) {
            continue;
        }
        let color = residual_color(sta.residual_s, pal);
        draw_triangle(pixmap, sx, sy, 8.6, color, pal.epicenter_outline, 1.8);

        let w = fonts.measure(&sta.code, &sta_lbl_style);
        let h = 16.0_f32;
        let candidates = [
            (sx + 15.0, sy + 5.0, Align::Left),
            (sx - 15.0, sy + 5.0, Align::Right),
            (sx, sy - 15.0, Align::Center),
            (sx, sy + 25.0, Align::Center),
            (sx + 15.0, sy - 10.0, Align::Left),
            (sx - 15.0, sy - 10.0, Align::Right),
            (sx + 15.0, sy + 20.0, Align::Left),
            (sx - 15.0, sy + 20.0, Align::Right),
        ];
        for (lx, ly, align) in candidates {
            let left = match align {
                Align::Left => lx,
                Align::Center => lx - w * 0.5,
                Align::Right => lx - w,
            };
            let rect = [left - 3.0, ly - h, left + w + 3.0, ly + 4.0];
            if rect[0] < 12.0
                || rect[2] > MAP_W - 14.0
                || rect[1] < 28.0
                || rect[3] > HEIGHT as f32 - 20.0
            {
                continue;
            }
            if !placed_boxes.iter().any(|b| rects_overlap(rect, *b)) {
                fonts.draw_halo(
                    pixmap,
                    &sta.code,
                    lx,
                    ly,
                    align,
                    &sta_lbl_style,
                    pal.halo,
                    3.8,
                );
                placed_boxes.push(rect);
                break;
            }
        }
    }

    // 5. Epicenter red `×` with crisp white outline (eq-report-pic signature mark).
    draw_epicenter_cross(pixmap, ex, ey, pal);
}

fn draw_triangle(
    pixmap: &mut Pixmap,
    cx: f32,
    cy: f32,
    r: f32,
    fill: Color,
    outline: Color,
    outline_w: f32,
) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy - r * 1.05);
    pb.line_to(cx + r * 0.96, cy + r * 0.78);
    pb.line_to(cx - r * 0.96, cy + r * 0.78);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut op = Paint::default();
        op.set_color(outline);
        op.anti_alias = true;
        let stroke = Stroke {
            width: outline_w * 2.0,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &op, &stroke, Transform::identity(), None);

        let mut fp = Paint::default();
        fp.set_color(fill);
        fp.anti_alias = true;
        pixmap.fill_path(&path, &fp, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_epicenter_cross(pixmap: &mut Pixmap, cx: f32, cy: f32, pal: &Palette) {
    // Soft outer halo ring
    if let Some(ring) = PathBuilder::from_circle(cx, cy, 24.0) {
        let mut p = Paint::default();
        p.set_color(rgba(0xEF, 0x44, 0x44, 48));
        p.anti_alias = true;
        pixmap.fill_path(&ring, &p, FillRule::Winding, Transform::identity(), None);
    }

    let arm = 13.5_f32;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - arm, cy - arm);
    pb.line_to(cx + arm, cy + arm);
    pb.move_to(cx + arm, cy - arm);
    pb.line_to(cx - arm, cy + arm);
    if let Some(path) = pb.finish() {
        let mut wp = Paint::default();
        wp.set_color(pal.epicenter_outline);
        wp.anti_alias = true;
        let outer = Stroke {
            width: 10.5,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &wp, &outer, Transform::identity(), None);

        let mut rp = Paint::default();
        rp.set_color(pal.epicenter);
        rp.anti_alias = true;
        let inner = Stroke {
            width: 5.5,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &rp, &inner, Transform::identity(), None);
    }
}

fn draw_scale_bar(pixmap: &mut Pixmap, view: &MapViewport, pal: &Palette, fonts: &Fonts) {
    let candidates = [5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 500.0];
    let mut chosen_km = 50.0;
    let mut bar_px = view.km_to_px(50.0, view.center_lat);
    for km in candidates {
        let px = view.km_to_px(km, view.center_lat);
        if (70.0..=190.0).contains(&px) {
            chosen_km = km;
            bar_px = px;
            break;
        }
    }
    bar_px = bar_px.clamp(60.0, 210.0);

    let pill_w = bar_px + 78.0;
    let pill_h = 46.0;
    let x = 24.0;
    let y = HEIGHT as f32 - 24.0 - pill_h;
    fill_rounded_rect(pixmap, x, y, pill_w, pill_h, 12.0, pal.pill_bg);
    stroke_rounded_rect(pixmap, x, y, pill_w, pill_h, 12.0, pal.card_edge, 1.0);

    // Compass `N` indicator on left
    let bx = x + 16.0;
    let by = y + pill_h - 14.0;
    let mut pb = PathBuilder::new();
    pb.move_to(bx, by - 7.0);
    pb.line_to(bx, by);
    pb.line_to(bx + bar_px, by);
    pb.line_to(bx + bar_px, by - 7.0);
    if let Some(path) = pb.finish() {
        let mut p = Paint::default();
        p.set_color(pal.title);
        p.anti_alias = true;
        let stroke = Stroke {
            width: 2.2,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &p, &stroke, Transform::identity(), None);
    }

    let lbl = format!("{:.0} km", chosen_km);
    fonts.draw(
        pixmap,
        &lbl,
        bx + bar_px * 0.5,
        by - 10.0,
        Align::Center,
        &Style::new(13.5, pal.title),
    );
    fonts.draw_mid(
        pixmap,
        "N ↑",
        x + pill_w - 14.0,
        y + pill_h * 0.5,
        Align::Right,
        &Style::new(14.0, pal.label),
    );
}

fn draw_map_legend(pixmap: &mut Pixmap, pal: &Palette, fonts: &Fonts) {
    let st = Style::new(13.0, pal.body);
    let content_w = 12.0
        + fonts.measure("震央", &st)
        + 16.0
        + 15.0
        + fonts.measure("≤0.25s", &st)
        + 13.0
        + 15.0
        + fonts.measure("≤0.6s", &st)
        + 13.0
        + 15.0
        + fonts.measure(">0.6s", &st)
        + 13.0
        + 15.0
        + fonts.measure("ERH", &st);
    let pill_w = content_w + 36.0;
    let pill_h = 46.0;
    let x = MAP_W - 24.0 - pill_w;
    let y = HEIGHT as f32 - 24.0 - pill_h;
    fill_rounded_rect(pixmap, x, y, pill_w, pill_h, 12.0, pal.pill_bg);
    stroke_rounded_rect(pixmap, x, y, pill_w, pill_h, 12.0, pal.card_edge, 1.0);

    let mid_y = y + pill_h * 0.5;
    let mut cur_x = x + 18.0;

    // Red X symbol
    let mut pb = PathBuilder::new();
    pb.move_to(cur_x - 5.0, mid_y - 5.0);
    pb.line_to(cur_x + 5.0, mid_y + 5.0);
    pb.move_to(cur_x + 5.0, mid_y - 5.0);
    pb.line_to(cur_x - 5.0, mid_y + 5.0);
    if let Some(p) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(pal.epicenter);
        paint.anti_alias = true;
        pixmap.stroke_path(
            &p,
            &paint,
            &Stroke {
                width: 2.6,
                line_cap: LineCap::Round,
                ..Stroke::default()
            },
            Transform::identity(),
            None,
        );
    }
    cur_x += 12.0;
    cur_x += fonts.draw_mid(pixmap, "震央", cur_x, mid_y, Align::Left, &st) + 16.0;

    // Residual-colored triangles
    for (color, label) in [
        (pal.res_good, "≤0.25s"),
        (pal.res_mid, "≤0.6s"),
        (pal.res_bad, ">0.6s"),
    ] {
        draw_triangle(
            pixmap,
            cur_x + 4.0,
            mid_y + 1.0,
            5.5,
            color,
            pal.epicenter_outline,
            1.0,
        );
        cur_x += 15.0;
        cur_x += fonts.draw_mid(pixmap, label, cur_x, mid_y, Align::Left, &st) + 13.0;
    }

    // ERH dashed circle
    if let Some(c) = PathBuilder::from_circle(cur_x + 4.0, mid_y, 5.5) {
        let mut p = Paint::default();
        p.set_color(rgba(0xEF, 0x44, 0x44, 210));
        p.anti_alias = true;
        pixmap.stroke_path(
            &c,
            &p,
            &Stroke {
                width: 1.5,
                dash: StrokeDash::new(vec![3.0, 2.0], 0.0),
                ..Stroke::default()
            },
            Transform::identity(),
            None,
        );
    }
    fonts.draw_mid(pixmap, "ERH", cur_x + 15.0, mid_y, Align::Left, &st);
}

// =============================================================================
// Right Floating Report Card
// =============================================================================

fn draw_card_container(pixmap: &mut Pixmap, pal: &Palette) {
    // Soft multi-pass drop shadow
    for (spread, dy, alpha_mul) in [(16.0, 10.0, 0.28), (9.0, 5.0, 0.45), (4.0, 2.0, 0.65)] {
        let a = ((pal.shadow_alpha * alpha_mul) * 255.0).round() as u8;
        fill_rounded_rect(
            pixmap,
            CARD_X - spread * 0.4,
            CARD_Y + dy - spread * 0.2,
            CARD_W + spread * 0.8,
            CARD_H + spread * 0.6,
            34.0 + spread * 0.3,
            rgba(0, 0, 0, a),
        );
    }
    fill_rounded_rect(pixmap, CARD_X, CARD_Y, CARD_W, CARD_H, 32.0, pal.card);
    stroke_rounded_rect(
        pixmap,
        CARD_X,
        CARD_Y,
        CARD_W,
        CARD_H,
        32.0,
        pal.card_edge,
        1.5,
    );
}

fn draw_card_content(
    pixmap: &mut Pixmap,
    input: &LocationReportInput,
    basemap: &Basemap,
    pal: &Palette,
    fonts: &Fonts,
) {
    // --- 1. Header Row (y = 58..94) ---
    let hdr_y = CARD_Y + 26.0;
    let hdr_h = 34.0;
    let hdr_mid = hdr_y + hdr_h * 0.5;

    let src_color = source_badge_color(&input.source_label, pal);
    let mut badge_x = CONTENT_X;
    badge_x += draw_pill(
        pixmap,
        fonts,
        badge_x,
        hdr_y,
        hdr_h,
        &input.source_label,
        src_color,
        with_alpha(src_color, 34),
        14.5,
    ) + 10.0;

    let q_color = quality_color(&input.quality, pal);
    let q_label = format!("品質 {}", input.quality);
    badge_x += draw_pill(
        pixmap,
        fonts,
        badge_x,
        hdr_y,
        hdr_h,
        &q_label,
        q_color,
        with_alpha(q_color, 34),
        14.5,
    ) + 10.0;

    if let Some(rev) = input.revision_label.as_deref().filter(|s| !s.is_empty()) {
        draw_pill(
            pixmap,
            fonts,
            badge_x,
            hdr_y,
            hdr_h,
            rev,
            pal.body,
            pal.surface,
            13.5,
        );
    }

    // Brand mark on right: NekoLogo + QuakeNeko
    let brand_style = Style::new(22.0, pal.title);
    let brand_w = fonts.measure("QuakeNeko", &brand_style);
    fonts.draw_mid(
        pixmap,
        "QuakeNeko",
        CONTENT_R,
        hdr_mid,
        Align::Right,
        &brand_style,
    );
    draw_neko_logo(
        pixmap,
        CONTENT_R - brand_w - 38.0,
        hdr_mid - 15.0,
        30.0,
        pal.title,
        pal.accent,
    );

    // --- 2. Headline Place & Origin Time (y = 104..186) ---
    let place = basemap
        .describe_taiwan_place(input.lon, input.lat)
        .or_else(|| {
            input
                .place_override
                .clone()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| format!("{}  {}", format_lat(input.lat), format_lon(input.lon)));
    let title_style = Style::new(34.0, pal.title);
    let fitted_place = fonts.fit_text(&place, CONTENT_W, &title_style);
    fonts.draw(
        pixmap,
        &fitted_place,
        CONTENT_X,
        CARD_Y + 112.0,
        Align::Left,
        &title_style,
    );

    let sub_y = CARD_Y + 144.0;
    let sub_style = Style::new(16.5, pal.label);
    fonts.draw(
        pixmap,
        &input.origin_time_str,
        CONTENT_X,
        sub_y,
        Align::Left,
        &sub_style,
    );
    let coord_str = format!("{}  {}", format_lat(input.lat), format_lon(input.lon));
    fonts.draw(
        pixmap,
        &coord_str,
        CONTENT_R,
        sub_y,
        Align::Right,
        &Style::new(16.5, pal.body),
    );

    // --- 3. 3-Column Hero Metrics Row (y = 194..286) ---
    let hero_y = CARD_Y + 162.0;
    let hero_h = 92.0;
    let hero_gap = 14.0;
    let hero_w = (CONTENT_W - hero_gap * 2.0) / 3.0;

    // Tile 1: Preferred Magnitude
    draw_hero_magnitude(pixmap, fonts, CONTENT_X, hero_y, hero_w, hero_h, input, pal);

    // Tile 2: Depth
    draw_hero_metric(
        pixmap,
        fonts,
        CONTENT_X + hero_w + hero_gap,
        hero_y,
        hero_w,
        hero_h,
        "震源深度",
        &depth_value_text(input),
        "km",
        &depth_note(input),
        pal.value,
        pal,
    );

    // Tile 3: RMS & Fit
    let rms_note = format!(
        "GAP {:.0}° · {} 站 {} 相",
        input.gap_deg,
        input.used_stations,
        input.p_phases + input.s_phases
    );
    draw_hero_metric(
        pixmap,
        fonts,
        CONTENT_X + (hero_w + hero_gap) * 2.0,
        hero_y,
        hero_w,
        hero_h,
        "均方根殘差 (RMS)",
        &format!("{:.2}", input.rms_s),
        "s",
        &rms_note,
        q_color,
        pal,
    );

    // --- 4. 2×4 Hypocenter & Uncertainty Grid (y = 300..398) ---
    let grid_y = hero_y + hero_h + 14.0;
    let grid_h = 98.0;
    draw_metrics_grid(
        pixmap, fonts, CONTENT_X, grid_y, CONTENT_W, grid_h, input, pal,
    );

    // --- 5. Multi-Magnitude + Optional CMT Beachball ---
    let mut cur_y = grid_y + grid_h + 14.0;
    if let Some(cmt) = &input.cmt {
        let sec_h = 132.0;
        draw_mag_and_cmt_row(
            pixmap,
            fonts,
            CONTENT_X,
            cur_y,
            CONTENT_W,
            sec_h,
            &input.magnitudes,
            cmt,
            pal,
        );
        cur_y += sec_h + 14.0;
    } else if !input.magnitudes.is_empty() {
        let sec_h = 62.0;
        draw_mag_strip_only(
            pixmap,
            fonts,
            CONTENT_X,
            cur_y,
            CONTENT_W,
            sec_h,
            &input.magnitudes,
            pal,
        );
        cur_y += sec_h + 14.0;
    }

    // Footer anchor
    let footer_div_y = CARD_Y + CARD_H - 44.0;
    let avail_bottom = footer_div_y - 12.0;

    // --- 6. Multi-Station Vertical Waveforms (if present) ---
    if !input.waveforms.is_empty() {
        let max_strips = if input.cmt.is_some() { 3 } else { 4 };
        let strips = &input.waveforms[..input.waveforms.len().min(max_strips)];
        let row_h = if input.cmt.is_some() { 40.0 } else { 44.0 };
        let wf_box_h = 10.0 + (strips.len() as f32) * row_h + 6.0;
        let wf_total_h = 22.0 + wf_box_h;
        // Only draw waveforms if enough space remains for at least 3 arrival rows (or if no arrivals).
        let min_arr_h = if input.arrivals.is_empty() {
            0.0
        } else {
            118.0
        };
        if cur_y + wf_total_h + min_arr_h <= avail_bottom {
            draw_waveforms_section(
                pixmap, fonts, CONTENT_X, cur_y, CONTENT_W, row_h, strips, pal,
            );
            cur_y += wf_total_h + 12.0;
        }
    }

    // --- 7. Station Arrivals Table (fills remaining space neatly) ---
    if !input.arrivals.is_empty() && cur_y + 72.0 <= avail_bottom {
        draw_arrivals_table(
            pixmap,
            fonts,
            CONTENT_X,
            cur_y,
            CONTENT_W,
            avail_bottom - cur_y,
            &input.arrivals,
            pal,
        );
    }

    // --- 8. Footer ---
    draw_hline(pixmap, CONTENT_X, CONTENT_R, footer_div_y, pal.divider, 1.0);
    let foot_y = footer_div_y + 27.0;
    let left_foot = if input.app_version.trim().is_empty() {
        "QuakeNeko · 地震定位分析報告".to_string()
    } else {
        format!("QuakeNeko {} · 地震定位分析報告", input.app_version)
    };
    fonts.draw(
        pixmap,
        &left_foot,
        CONTENT_X,
        foot_y,
        Align::Left,
        &Style::new(13.5, pal.label),
    );
    fonts.draw(
        pixmap,
        "底圖資料：ExpTech Studio",
        CONTENT_R,
        foot_y,
        Align::Right,
        &Style::new(13.5, pal.label),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_hero_magnitude(
    pixmap: &mut Pixmap,
    fonts: &Fonts,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    input: &LocationReportInput,
    pal: &Palette,
) {
    let mag_color = match input.preferred_mag_value {
        Some(m) if m >= 6.0 => rgb(0xEF, 0x44, 0x44),
        Some(m) if m >= 4.5 => pal.accent,
        Some(_) => rgb(0x10, 0xB9, 0x81),
        None => pal.label,
    };
    fill_rounded_rect(pixmap, x, y, w, h, 16.0, with_alpha(mag_color, 22));
    stroke_rounded_rect(pixmap, x, y, w, h, 16.0, with_alpha(mag_color, 90), 1.3);

    let top_lbl = match input.preferred_mag_label.as_deref() {
        Some(k) if !k.is_empty() => format!("規模 ({k})"),
        _ => "地震規模".to_string(),
    };
    fonts.draw(
        pixmap,
        &top_lbl,
        x + 16.0,
        y + 24.0,
        Align::Left,
        &Style::new(13.5, pal.label),
    );

    let val_str = match input.preferred_mag_value {
        Some(v) if v.is_finite() => magnitude_text(v, input.preferred_mag_lower_bound),
        _ => "—".to_string(),
    };
    fonts.draw(
        pixmap,
        &val_str,
        x + 16.0,
        y + 66.0,
        Align::Left,
        &Style::new(40.0, mag_color),
    );

    let mut note_parts: Vec<String> = Vec::new();
    if input.preferred_mag_lower_bound && input.preferred_mag_value.is_some() {
        note_parts.push("飽和下限".to_string());
    }
    if let Some(err) = input.preferred_mag_err
        && err.is_finite()
        && err > 0.0
    {
        note_parts.push(format!("±{err:.2}"));
    }
    if let Some(n) = input.preferred_mag_stations
        && n > 0
    {
        note_parts.push(format!("{n} 站"));
    }
    let note = if note_parts.is_empty() {
        if input.preferred_mag_value.is_some() {
            "較佳規模".to_string()
        } else {
            "尚未計算規模".to_string()
        }
    } else {
        note_parts.join(" · ")
    };
    fonts.draw(
        pixmap,
        &note,
        x + 16.0,
        y + 84.0,
        Align::Left,
        &Style::new(12.5, pal.body),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_hero_metric(
    pixmap: &mut Pixmap,
    fonts: &Fonts,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    label: &str,
    value: &str,
    unit: &str,
    note: &str,
    val_color: Color,
    pal: &Palette,
) {
    fill_rounded_rect(pixmap, x, y, w, h, 16.0, pal.surface);
    stroke_rounded_rect(pixmap, x, y, w, h, 16.0, pal.surface_edge, 1.0);

    fonts.draw(
        pixmap,
        label,
        x + 16.0,
        y + 24.0,
        Align::Left,
        &Style::new(13.5, pal.label),
    );
    let val_style = Style::new(38.0, val_color);
    let vw = fonts.draw(pixmap, value, x + 16.0, y + 65.0, Align::Left, &val_style);
    if !unit.is_empty() {
        fonts.draw(
            pixmap,
            unit,
            x + 16.0 + vw + 6.0,
            y + 64.0,
            Align::Left,
            &Style::new(17.0, pal.label),
        );
    }
    let note_style = Style::new(12.5, pal.body);
    let fitted = fonts.fit_text(note, w - 30.0, &note_style);
    fonts.draw(
        pixmap,
        &fitted,
        x + 16.0,
        y + 84.0,
        Align::Left,
        &note_style,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_metrics_grid(
    pixmap: &mut Pixmap,
    fonts: &Fonts,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    input: &LocationReportInput,
    pal: &Palette,
) {
    fill_rounded_rect(pixmap, x, y, w, h, 16.0, pal.surface);
    stroke_rounded_rect(pixmap, x, y, w, h, 16.0, pal.surface_edge, 1.0);

    let col_w = w / 4.0;
    let row_h = h * 0.5;

    // Subtle internal grid dividers
    draw_hline(pixmap, x + 14.0, x + w - 14.0, y + row_h, pal.divider, 1.0);
    for c in 1..4 {
        let vx = x + col_w * (c as f32);
        draw_vline(pixmap, vx, y + 10.0, y + h - 10.0, pal.divider, 1.0);
    }

    let erh_str = input
        .erh_km
        .filter(|v| v.is_finite())
        .map(|v| format!("{v:.2} km"))
        .unwrap_or_else(|| "—".into());
    let erz_str = erz_text(input);
    let gap_str = format!("{:.0}°", input.gap_deg);
    let dmin_str = format!("{:.1} km", input.dmin_km);
    let phases_str = format!("{} P / {} S", input.p_phases, input.s_phases);
    let stas_str = format!("{} 站", input.used_stations);
    let model_str = if input.model_name.trim().is_empty() {
        "—".to_string()
    } else {
        input.model_name.clone()
    };
    let grade_str = format!("{} 級", input.quality);

    let cells = [
        ("水平誤差 ERH", erh_str),
        ("垂直誤差 ERZ", erz_str),
        ("方位空缺 GAP", gap_str),
        ("最近站距 DMIN", dmin_str),
        ("相位數 (P/S)", phases_str),
        ("參與測站", stas_str),
        ("速度模型", model_str),
        ("定位評等", grade_str),
    ];

    let lbl_st = Style::new(12.0, pal.label);
    let val_st = Style::new(16.5, pal.value);
    for (idx, (lbl, val)) in cells.iter().enumerate() {
        let col = idx % 4;
        let row = idx / 4;
        let cx = x + (col as f32) * col_w + 14.0;
        let cy = y + (row as f32) * row_h;
        fonts.draw(pixmap, lbl, cx, cy + 19.0, Align::Left, &lbl_st);
        let fitted = fonts.fit_text(val, col_w - 24.0, &val_st);
        fonts.draw(pixmap, &fitted, cx, cy + 40.0, Align::Left, &val_st);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_mag_and_cmt_row(
    pixmap: &mut Pixmap,
    fonts: &Fonts,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    mags: &[MagnitudeInput],
    cmt: &CmtInput,
    pal: &Palette,
) {
    let gap = 14.0;
    let left_w = 342.0;
    let right_w = w - left_w - gap;

    // Left: multi-scale magnitude grid box
    fill_rounded_rect(pixmap, x, y, left_w, h, 16.0, pal.surface);
    stroke_rounded_rect(pixmap, x, y, left_w, h, 16.0, pal.surface_edge, 1.0);
    fonts.draw(
        pixmap,
        "多尺度規模",
        x + 14.0,
        y + 23.0,
        Align::Left,
        &Style::new(13.5, pal.label),
    );
    let shown = &mags[..mags.len().min(6)];
    let chip_w = (left_w - 28.0 - 16.0) / 3.0;
    let chip_h = 42.0;
    for (i, m) in shown.iter().enumerate() {
        let col = i % 3;
        let row = i / 3;
        let cx = x + 14.0 + (col as f32) * (chip_w + 8.0);
        let cy = y + 34.0 + (row as f32) * (chip_h + 8.0);
        draw_mag_chip(pixmap, fonts, cx, cy, chip_w, chip_h, m, pal);
    }

    // Right: CMT Focal Mechanism Beachball Card
    let rx = x + left_w + gap;
    fill_rounded_rect(pixmap, rx, y, right_w, h, 16.0, pal.surface);
    stroke_rounded_rect(pixmap, rx, y, right_w, h, 16.0, pal.surface_edge, 1.0);

    let r = 46.0;
    let bx = rx + 18.0 + r;
    let by = y + h * 0.5;
    draw_beachball(
        pixmap,
        bx,
        by,
        r,
        cmt.moment_tensor,
        Some((cmt.np1.strike_deg, cmt.np1.dip_deg)),
        Some((cmt.np2.strike_deg, cmt.np2.dip_deg)),
        pal.beach_comp,
        pal.beach_dilat,
        pal.beach_stroke,
    );

    let tx = bx + r + 18.0;
    let max_tw = rx + right_w - tx - 14.0;
    fonts.draw(
        pixmap,
        "震源機制 (CMT)",
        tx,
        y + 25.0,
        Align::Left,
        &Style::new(13.5, pal.label),
    );
    let summary = format!(
        "Mw* {:.2}  ·  VR {:.0}%  ·  DC {:.0}%",
        cmt.mw, cmt.variance_reduction, cmt.double_couple
    );
    let sum_st = Style::new(15.5, pal.value);
    fonts.draw(
        pixmap,
        &fonts.fit_text(&summary, max_tw, &sum_st),
        tx,
        y + 52.0,
        Align::Left,
        &sum_st,
    );

    let np1 = format!(
        "NP1  {:.0}° / {:.0}° / {:.0}°",
        cmt.np1.strike_deg, cmt.np1.dip_deg, cmt.np1.rake_deg
    );
    let np2 = format!(
        "NP2  {:.0}° / {:.0}° / {:.0}°",
        cmt.np2.strike_deg, cmt.np2.dip_deg, cmt.np2.rake_deg
    );
    let sub_st = Style::new(13.5, pal.body);
    fonts.draw(
        pixmap,
        &fonts.fit_text(&np1, max_tw, &sub_st),
        tx,
        y + 79.0,
        Align::Left,
        &sub_st,
    );
    fonts.draw(
        pixmap,
        &fonts.fit_text(&np2, max_tw, &sub_st),
        tx,
        y + 100.0,
        Align::Left,
        &sub_st,
    );

    let cmt_meta = format!("深度 {:.1} km · {} 站反演", cmt.depth_km, cmt.stations);
    fonts.draw(
        pixmap,
        &cmt_meta,
        tx,
        y + 120.0,
        Align::Left,
        &Style::new(12.0, pal.label),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_mag_strip_only(
    pixmap: &mut Pixmap,
    fonts: &Fonts,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    mags: &[MagnitudeInput],
    pal: &Palette,
) {
    fill_rounded_rect(pixmap, x, y, w, h, 14.0, pal.surface);
    stroke_rounded_rect(pixmap, x, y, w, h, 14.0, pal.surface_edge, 1.0);
    fonts.draw_mid(
        pixmap,
        "規模",
        x + 16.0,
        y + h * 0.5,
        Align::Left,
        &Style::new(14.0, pal.label),
    );
    let shown = &mags[..mags.len().min(6)];
    let start_x = x + 64.0;
    let avail = w - 78.0;
    let gap = 8.0;
    let chip_w = ((avail - gap * ((shown.len().max(1) - 1) as f32)) / (shown.len().max(1) as f32))
        .min(116.0);
    let chip_h = h - 18.0;
    for (i, m) in shown.iter().enumerate() {
        let cx = start_x + (i as f32) * (chip_w + gap);
        draw_mag_chip(pixmap, fonts, cx, y + 9.0, chip_w, chip_h, m, pal);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_mag_chip(
    pixmap: &mut Pixmap,
    fonts: &Fonts,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    m: &MagnitudeInput,
    pal: &Palette,
) {
    let bg = if m.preferred {
        with_alpha(pal.accent, 34)
    } else {
        pal.wave_bg
    };
    let edge = if m.preferred {
        with_alpha(pal.accent, 130)
    } else {
        pal.surface_edge
    };
    fill_rounded_rect(pixmap, x, y, w, h, 9.0, bg);
    stroke_rounded_rect(pixmap, x, y, w, h, 9.0, edge, 1.0);

    let lbl_color = if m.preferred { pal.accent } else { pal.label };
    let val_color = if m.preferred { pal.accent } else { pal.value };
    fonts.draw_mid(
        pixmap,
        &m.label,
        x + 9.0,
        y + h * 0.5,
        Align::Left,
        &Style::new(13.0, lbl_color),
    );
    fonts.draw_mid(
        pixmap,
        &magnitude_text(m.value, m.lower_bound),
        x + w - 9.0,
        y + h * 0.5,
        Align::Right,
        &Style::new(16.0, val_color),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_waveforms_section(
    pixmap: &mut Pixmap,
    fonts: &Fonts,
    x: f32,
    y: f32,
    w: f32,
    row_h: f32,
    strips: &[WaveformStripInput],
    pal: &Palette,
) {
    fonts.draw(
        pixmap,
        "測站垂直向波形",
        x + 2.0,
        y + 15.0,
        Align::Left,
        &Style::new(14.0, pal.label),
    );
    if let Some(first) = strips.first() {
        let win_txt = format!(
            "發震時間 {:+.0}s ~ {:+.0}s  ·  紅 P / 綠 S",
            first.start_rel_s,
            first.start_rel_s + first.duration_s
        );
        fonts.draw(
            pixmap,
            &win_txt,
            x + w - 2.0,
            y + 15.0,
            Align::Right,
            &Style::new(12.5, pal.label),
        );
    }

    let box_y = y + 22.0;
    let box_h = 10.0 + (strips.len() as f32) * row_h + 6.0;
    fill_rounded_rect(pixmap, x, box_y, w, box_h, 14.0, pal.wave_bg);
    stroke_rounded_rect(pixmap, x, box_y, w, box_h, 14.0, pal.surface_edge, 1.0);

    let label_col_w = 114.0;
    let trace_x = x + label_col_w;
    let trace_w = w - label_col_w - 14.0;

    for (i, strip) in strips.iter().enumerate() {
        let ry = box_y + 8.0 + (i as f32) * row_h;
        let mid_y = ry + row_h * 0.5;
        if i > 0 {
            draw_hline(pixmap, x + 10.0, x + w - 10.0, ry, pal.wave_zero, 1.0);
        }

        // Left station info
        fonts.draw(
            pixmap,
            &strip.station,
            x + 12.0,
            mid_y - 2.0,
            Align::Left,
            &Style::new(13.5, pal.title),
        );
        let meta = format!("{} · {:.0}km", strip.channel, strip.distance_km);
        fonts.draw(
            pixmap,
            &meta,
            x + 12.0,
            mid_y + 13.0,
            Align::Left,
            &Style::new(11.0, pal.label),
        );

        // Zero baseline
        draw_hline(
            pixmap,
            trace_x,
            trace_x + trace_w,
            mid_y,
            pal.wave_zero,
            1.0,
        );

        // Normalized trace polyline
        if strip.samples.len() >= 2 {
            let amp = row_h * 0.40;
            let n = (strip.samples.len() - 1) as f32;
            let mut pb = PathBuilder::new();
            for (k, &s) in strip.samples.iter().enumerate() {
                let px = trace_x + (k as f32 / n) * trace_w;
                let py = mid_y - s.clamp(-1.0, 1.0) * amp;
                if k == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
            }
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(pal.wave_line);
                paint.anti_alias = true;
                let stroke = Stroke {
                    width: 1.25,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }

        // P & S pick vertical markers
        if strip.duration_s > 0.0 {
            for (rel_opt, color, tag) in [
                (strip.p_rel_s, pal.p_color, "P"),
                (strip.s_rel_s, pal.s_color, "S"),
            ] {
                if let Some(rel) = rel_opt {
                    let frac = (rel - strip.start_rel_s) / strip.duration_s;
                    if (0.0..=1.0).contains(&frac) {
                        let px = trace_x + (frac as f32) * trace_w;
                        draw_vline(pixmap, px, ry + 3.0, ry + row_h - 3.0, color, 1.6);
                        fill_rounded_rect(pixmap, px + 2.0, ry + 3.0, 14.0, 13.0, 3.0, color);
                        fonts.draw_mid(
                            pixmap,
                            tag,
                            px + 9.0,
                            ry + 9.5,
                            Align::Center,
                            &Style::new(10.0, rgb(0xFF, 0xFF, 0xFF)),
                        );
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_arrivals_table(
    pixmap: &mut Pixmap,
    fonts: &Fonts,
    x: f32,
    y: f32,
    w: f32,
    max_h: f32,
    arrivals: &[ArrivalRowInput],
    pal: &Palette,
) {
    let header_bar_h = 26.0;
    let row_h = 23.0;
    let table_top = y + 22.0;
    let avail_rows_h = (max_h - 22.0 - header_bar_h - 8.0).max(0.0);
    let max_rows = ((avail_rows_h / row_h).floor() as usize).clamp(1, 10);
    let shown = &arrivals[..arrivals.len().min(max_rows)];

    fonts.draw(
        pixmap,
        "測站到時與殘差",
        x + 2.0,
        y + 15.0,
        Align::Left,
        &Style::new(14.0, pal.label),
    );
    let count_lbl = if arrivals.len() > shown.len() {
        format!("顯示最近 {} 筆 / 共 {} 筆", shown.len(), arrivals.len())
    } else {
        format!("共 {} 筆到時", arrivals.len())
    };
    fonts.draw(
        pixmap,
        &count_lbl,
        x + w - 2.0,
        y + 15.0,
        Align::Right,
        &Style::new(12.5, pal.label),
    );

    let box_h = header_bar_h + (shown.len() as f32) * row_h + 6.0;
    fill_rounded_rect(pixmap, x, table_top, w, box_h, 14.0, pal.surface);
    stroke_rounded_rect(pixmap, x, table_top, w, box_h, 14.0, pal.surface_edge, 1.0);

    // Column anchors inside [x + 16, x + w - 16]
    let c_sta = x + 16.0;
    let c_phase = x + 132.0;
    let c_time = x + 210.0;
    let c_dist = x + 435.0;
    let c_az = x + 530.0;
    let c_res = x + 645.0;
    let c_wt = x + w - 16.0;

    let hdr_mid = table_top + header_bar_h * 0.5 + 1.0;
    let hdr_st = Style::new(12.0, pal.label);
    fonts.draw_mid(pixmap, "測站", c_sta, hdr_mid, Align::Left, &hdr_st);
    fonts.draw_mid(pixmap, "相", c_phase, hdr_mid, Align::Center, &hdr_st);
    fonts.draw_mid(pixmap, "到時", c_time, hdr_mid, Align::Left, &hdr_st);
    fonts.draw_mid(pixmap, "震央距", c_dist, hdr_mid, Align::Right, &hdr_st);
    fonts.draw_mid(pixmap, "方位", c_az, hdr_mid, Align::Right, &hdr_st);
    fonts.draw_mid(pixmap, "殘差", c_res, hdr_mid, Align::Right, &hdr_st);
    fonts.draw_mid(pixmap, "權重", c_wt, hdr_mid, Align::Right, &hdr_st);

    draw_hline(
        pixmap,
        x + 10.0,
        x + w - 10.0,
        table_top + header_bar_h,
        pal.divider,
        1.0,
    );

    let body_st = Style::new(13.0, pal.body);
    let sta_st = Style::new(13.5, pal.title);
    for (i, row) in shown.iter().enumerate() {
        let ry = table_top + header_bar_h + 2.0 + (i as f32) * row_h;
        let mid = ry + row_h * 0.5;
        if i % 2 == 1 {
            fill_rounded_rect(
                pixmap,
                x + 6.0,
                ry,
                w - 12.0,
                row_h,
                5.0,
                with_alpha(pal.divider, 38),
            );
        }
        let sta_fit = fonts.fit_text(&row.station, 96.0, &sta_st);
        fonts.draw_mid(pixmap, &sta_fit, c_sta, mid, Align::Left, &sta_st);

        let ph_color = if row.phase.starts_with('P') {
            pal.p_color
        } else {
            pal.s_color
        };
        fonts.draw_mid(
            pixmap,
            &row.phase,
            c_phase,
            mid,
            Align::Center,
            &Style::new(13.5, ph_color),
        );
        fonts.draw_mid(pixmap, &row.time_str, c_time, mid, Align::Left, &body_st);
        fonts.draw_mid(
            pixmap,
            &format!("{:.1} km", row.distance_km),
            c_dist,
            mid,
            Align::Right,
            &body_st,
        );
        fonts.draw_mid(
            pixmap,
            &format!("{:.0}°", row.azimuth_deg),
            c_az,
            mid,
            Align::Right,
            &body_st,
        );

        let r_col = residual_color(Some(row.residual_s), pal);
        fonts.draw_mid(
            pixmap,
            &format!("{:+.2} s", row.residual_s),
            c_res,
            mid,
            Align::Right,
            &Style::new(13.0, r_col),
        );
        fonts.draw_mid(
            pixmap,
            &format!("{:.2}", row.weight),
            c_wt,
            mid,
            Align::Right,
            &Style::new(12.5, pal.label),
        );
    }
}

// =============================================================================
// Vector Neko Logo (1:1 with apps/desktop/src/components/NekoLogo.tsx)
// =============================================================================

fn draw_neko_logo(pixmap: &mut Pixmap, x: f32, y: f32, size: f32, fg: Color, accent: Color) {
    let s = size / 32.0;
    let tf = Transform::from_scale(s, s).post_translate(x, y);

    // Cat head silhouette
    let mut pb = PathBuilder::new();
    pb.move_to(5.5, 14.2);
    pb.line_to(5.5, 6.2);
    pb.cubic_to(5.5, 5.3, 6.5, 4.8, 7.2, 5.4);
    pb.line_to(12.1, 9.4);
    pb.cubic_to(13.3, 9.0, 14.6, 8.8, 16.0, 8.8);
    pb.cubic_to(17.4, 8.8, 18.7, 9.0, 19.9, 9.4);
    pb.line_to(24.8, 5.4);
    pb.cubic_to(25.5, 4.8, 26.5, 5.3, 26.5, 6.2);
    pb.line_to(26.5, 14.2);
    pb.cubic_to(27.5, 15.8, 28.0, 17.5, 28.0, 19.3);
    pb.cubic_to(28.0, 24.4, 22.8, 27.8, 16.0, 27.8);
    pb.cubic_to(9.2, 27.8, 4.0, 24.4, 4.0, 19.3);
    pb.cubic_to(4.0, 17.5, 4.5, 15.8, 5.5, 14.2);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut fp = Paint::default();
        fp.set_color(with_alpha(fg, 32));
        fp.anti_alias = true;
        pixmap.fill_path(&path, &fp, FillRule::Winding, tf, None);

        let mut sp = Paint::default();
        sp.set_color(fg);
        sp.anti_alias = true;
        pixmap.stroke_path(
            &path,
            &sp,
            &Stroke {
                width: 1.85,
                line_join: LineJoin::Round,
                ..Stroke::default()
            },
            tf,
            None,
        );
    }

    // Inner ears + seismic pulse across lower face
    let mut ap = Paint::default();
    ap.set_color(accent);
    ap.anti_alias = true;

    let mut ears = PathBuilder::new();
    ears.move_to(7.8, 11.4);
    ears.line_to(7.8, 8.5);
    ears.line_to(10.4, 10.6);
    ears.move_to(24.2, 11.4);
    ears.line_to(24.2, 8.5);
    ears.line_to(21.6, 10.6);
    if let Some(p) = ears.finish() {
        pixmap.stroke_path(
            &p,
            &ap,
            &Stroke {
                width: 1.5,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            },
            tf,
            None,
        );
    }

    // Eyes
    let mut ep = Paint::default();
    ep.set_color(fg);
    ep.anti_alias = true;
    for ex in [11.8_f32, 20.2_f32] {
        if let Some(c) = PathBuilder::from_circle(ex, 15.8, 1.45) {
            pixmap.fill_path(&c, &ep, FillRule::Winding, tf, None);
        }
    }

    // Nose
    let mut nose = PathBuilder::new();
    nose.move_to(14.9, 18.2);
    nose.line_to(17.1, 18.2);
    nose.line_to(16.0, 19.5);
    nose.close();
    if let Some(p) = nose.finish() {
        pixmap.fill_path(&p, &ap, FillRule::Winding, tf, None);
    }

    // Seismic pulse
    let mut pulse = PathBuilder::new();
    for (i, &(px, py)) in [
        (5.6, 22.2),
        (10.8, 22.2),
        (12.5, 20.1),
        (14.4, 24.6),
        (16.3, 19.4),
        (18.1, 24.1),
        (19.6, 21.4),
        (21.0, 22.2),
        (26.4, 22.2),
    ]
    .iter()
    .enumerate()
    {
        if i == 0 {
            pulse.move_to(px, py);
        } else {
            pulse.line_to(px, py);
        }
    }
    if let Some(p) = pulse.finish() {
        pixmap.stroke_path(
            &p,
            &ap,
            &Stroke {
                width: 1.75,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            },
            tf,
            None,
        );
    }
}

// =============================================================================
// Drawing Primitives & Helpers
// =============================================================================

#[allow(clippy::too_many_arguments)]
fn draw_pill(
    pixmap: &mut Pixmap,
    fonts: &Fonts,
    x: f32,
    y: f32,
    h: f32,
    text: &str,
    fg: Color,
    bg: Color,
    size: f32,
) -> f32 {
    let st = Style::new(size, fg);
    let tw = fonts.measure(text, &st);
    let w = tw + 26.0;
    fill_rounded_rect(pixmap, x, y, w, h, h * 0.5, bg);
    stroke_rounded_rect(pixmap, x, y, w, h, h * 0.5, with_alpha(fg, 85), 1.1);
    fonts.draw_mid(pixmap, text, x + w * 0.5, y + h * 0.5, Align::Center, &st);
    w
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    if r <= 0.01 {
        return Rect::from_xywh(x, y, w, h).map(PathBuilder::from_rect);
    }
    let k = r * 0.552_284_8;
    let x1 = x + w;
    let y1 = y + h;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x1 - r, y);
    pb.cubic_to(x1 - r + k, y, x1, y + r - k, x1, y + r);
    pb.line_to(x1, y1 - r);
    pb.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    pb.line_to(x + r, y1);
    pb.cubic_to(x + r - k, y1, x, y1 - r + k, x, y1 - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn fill_rounded_rect(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color) {
    if let Some(path) = rounded_rect_path(x, y, w, h, r) {
        let mut p = Paint::default();
        p.set_color(color);
        p.anti_alias = true;
        pixmap.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    }
}

#[allow(clippy::too_many_arguments)]
fn stroke_rounded_rect(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: Color,
    width: f32,
) {
    if let Some(path) = rounded_rect_path(x, y, w, h, r) {
        let mut p = Paint::default();
        p.set_color(color);
        p.anti_alias = true;
        pixmap.stroke_path(
            &path,
            &p,
            &Stroke {
                width,
                ..Stroke::default()
            },
            Transform::identity(),
            None,
        );
    }
}

fn draw_hline(pixmap: &mut Pixmap, x0: f32, x1: f32, y: f32, color: Color, width: f32) {
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y);
    pb.line_to(x1, y);
    if let Some(path) = pb.finish() {
        let mut p = Paint::default();
        p.set_color(color);
        pixmap.stroke_path(
            &path,
            &p,
            &Stroke {
                width,
                ..Stroke::default()
            },
            Transform::identity(),
            None,
        );
    }
}

fn draw_vline(pixmap: &mut Pixmap, x: f32, y0: f32, y1: f32, color: Color, width: f32) {
    let mut pb = PathBuilder::new();
    pb.move_to(x, y0);
    pb.line_to(x, y1);
    if let Some(path) = pb.finish() {
        let mut p = Paint::default();
        p.set_color(color);
        pixmap.stroke_path(
            &path,
            &p,
            &Stroke {
                width,
                ..Stroke::default()
            },
            Transform::identity(),
            None,
        );
    }
}

fn with_alpha(c: Color, alpha: u8) -> Color {
    Color::from_rgba8(
        (c.red() * 255.0).round() as u8,
        (c.green() * 255.0).round() as u8,
        (c.blue() * 255.0).round() as u8,
        alpha,
    )
}

fn residual_color(res: Option<f64>, pal: &Palette) -> Color {
    match res {
        Some(r) if r.is_finite() => {
            let a = r.abs();
            if a <= 0.25 {
                pal.res_good
            } else if a <= 0.60 {
                pal.res_mid
            } else {
                pal.res_bad
            }
        }
        _ => pal.res_good,
    }
}

fn source_badge_color(label: &str, pal: &Palette) -> Color {
    match label {
        "自動定位" => pal.accent,
        "自動撿拾" => {
            if pal.shadow_alpha > 0.2 {
                rgb(0x38, 0xBD, 0xF8)
            } else {
                rgb(0x02, 0x84, 0xC7)
            }
        }
        "手動撿拾" => pal.s_color,
        _ => pal.accent,
    }
}

fn quality_color(q: &str, pal: &Palette) -> Color {
    match q.chars().next().unwrap_or('D') {
        'A' => pal.res_good,
        'B' => rgb(0x06, 0xB6, 0xD4),
        'C' => pal.res_mid,
        _ => pal.res_bad,
    }
}

/// The depth tile's value: `19.7`, or a held depth as held (`33`).
fn depth_value_text(input: &LocationReportInput) -> String {
    let text = format!("{:.1}", input.depth_km);
    match text.strip_suffix(".0") {
        Some(whole) if input.depth_fixed => whole.to_string(),
        _ => text,
    }
}

/// The depth tile's note: the depth class and the ERZ (`淺層地震 · ±2.2
/// km`), or `固定深度` for a held depth (neither applies to it).
fn depth_note(input: &LocationReportInput) -> String {
    if input.depth_fixed {
        return "固定深度".to_string();
    }
    match input.erz_km {
        Some(erz) if erz.is_finite() => {
            format!("{} · ±{erz:.1} km", depth_class_zh(input.depth_km))
        }
        _ => depth_class_zh(input.depth_km).to_string(),
    }
}

/// The ERZ cell: `2.15 km`, `固定` for a held depth, `—` when unknown.
fn erz_text(input: &LocationReportInput) -> String {
    if input.depth_fixed {
        return "固定".to_string();
    }
    input
        .erz_km
        .filter(|v| v.is_finite())
        .map(|v| format!("{v:.2} km"))
        .unwrap_or_else(|| "—".into())
}

fn depth_class_zh(depth_km: f64) -> &'static str {
    if depth_km < 30.0 {
        "極淺層地震"
    } else if depth_km < 70.0 {
        "淺層地震"
    } else if depth_km < 300.0 {
        "中層地震"
    } else {
        "深層地震"
    }
}

fn format_lat(lat: f64) -> String {
    let hemi = if lat >= 0.0 { 'N' } else { 'S' };
    format!("{:.4}°{hemi}", lat.abs())
}

fn format_lon(lon: f64) -> String {
    let hemi = if lon >= 0.0 { 'E' } else { 'W' };
    format!("{:.4}°{hemi}", lon.abs())
}

fn format_lat_short(lat: f64, step: f64) -> String {
    let hemi = if lat >= 0.0 { 'N' } else { 'S' };
    if step < 1.0 {
        format!("{:.1}°{hemi}", lat.abs())
    } else {
        format!("{:.0}°{hemi}", lat.abs())
    }
}

fn format_lon_short(lon: f64, step: f64) -> String {
    let hemi = if lon >= 0.0 { 'E' } else { 'W' };
    if step < 1.0 {
        format!("{:.1}°{hemi}", lon.abs())
    } else {
        format!("{:.0}°{hemi}", lon.abs())
    }
}

fn rects_overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}

fn haversine_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();
    let a = (dlat * 0.5).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlon * 0.5).sin().powi(2);
    2.0 * EARTH_RADIUS_KM * a.sqrt().min(1.0).asin()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn test_fonts() -> Fonts {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        let f1 = std::fs::read(root.join("mplus-2p-bold.ttf")).expect("read mplus-2p-bold.ttf");
        let f2 =
            std::fs::read(root.join("NotoSansTC-Black.ttf")).expect("read NotoSansTC-Black.ttf");
        Fonts::new(vec![f1, f2]).expect("parse bundled fonts")
    }

    fn synth_wave(p_rel: f64, s_rel: f64) -> Vec<f32> {
        let n = 360usize;
        let start = -6.0_f64;
        let dur = 50.0_f64;
        (0..n)
            .map(|i| {
                let t = start + dur * (i as f64 / (n - 1) as f64);
                let mut v = ((t * 17.0).sin() * 0.03) as f32;
                if t >= p_rel {
                    let dt = t - p_rel;
                    v += ((-(dt * 0.25)).exp() * (dt * 19.0).sin() * 0.42) as f32;
                }
                if t >= s_rel {
                    let dt = t - s_rel;
                    v += ((-(dt * 0.14)).exp() * (dt * 11.5).sin() * 0.92) as f32;
                }
                v.clamp(-1.0, 1.0)
            })
            .collect()
    }

    fn sample_report() -> LocationReportInput {
        LocationReportInput {
            source_label: "自動定位".into(),
            revision_label: Some("更正報 #2".into()),
            place_override: None,
            origin_time_str: "2026-12-13 17:39:06.87 (UTC+8)".into(),
            lat: 23.8557,
            lon: 121.5667,
            depth_km: 19.7,
            depth_fixed: false,
            rms_s: 0.18,
            erh_km: Some(1.42),
            erz_km: Some(2.15),
            gap_deg: 78.0,
            dmin_km: 14.3,
            p_phases: 6,
            s_phases: 5,
            used_stations: 6,
            quality: "A".into(),
            model_name: "TW-PS-H14 3-D".into(),
            preferred_mag_label: Some("ML".into()),
            preferred_mag_value: Some(5.2),
            preferred_mag_err: Some(0.16),
            preferred_mag_stations: Some(6),
            preferred_mag_lower_bound: false,
            magnitudes: vec![
                MagnitudeInput {
                    label: "ML".into(),
                    value: 5.2,
                    uncertainty: Some(0.16),
                    stations: Some(6),
                    preferred: true,
                    lower_bound: false,
                },
                MagnitudeInput {
                    label: "ML*".into(),
                    value: 5.1,
                    uncertainty: Some(0.19),
                    stations: Some(6),
                    preferred: false,
                    lower_bound: false,
                },
                MagnitudeInput {
                    label: "Mw".into(),
                    value: 5.0,
                    uncertainty: Some(0.12),
                    stations: Some(5),
                    preferred: false,
                    lower_bound: false,
                },
                MagnitudeInput {
                    label: "Mw*".into(),
                    value: 5.1,
                    uncertainty: None,
                    stations: Some(5),
                    preferred: false,
                    lower_bound: false,
                },
                MagnitudeInput {
                    label: "Mpd".into(),
                    value: 5.3,
                    uncertainty: None,
                    stations: Some(5),
                    preferred: false,
                    lower_bound: false,
                },
                MagnitudeInput {
                    label: "Md".into(),
                    value: 4.9,
                    uncertainty: None,
                    stations: Some(4),
                    preferred: false,
                    lower_bound: false,
                },
            ],
            cmt: Some({
                // Pure double-couple moment tensor in North-East-Down `[mnn, mee, mdd, mne, mnd, med]`
                // from NP1 (205° / 42° / 76°) via Aki & Richards (4.24).
                let (s, d, r) = (
                    205.0_f64.to_radians(),
                    42.0_f64.to_radians(),
                    76.0_f64.to_radians(),
                );
                let mnn = -(d.sin() * r.cos() * (2.0 * s).sin()
                    + (2.0 * d).sin() * r.sin() * s.sin().powi(2));
                let mee = d.sin() * r.cos() * (2.0 * s).sin()
                    - (2.0 * d).sin() * r.sin() * s.cos().powi(2);
                let mdd = (2.0 * d).sin() * r.sin();
                let mne = d.sin() * r.cos() * (2.0 * s).cos()
                    + 0.5 * (2.0 * d).sin() * r.sin() * (2.0 * s).sin();
                let mnd = -(d.cos() * r.cos() * s.cos() + (2.0 * d).cos() * r.sin() * s.sin());
                let med = -(d.cos() * r.cos() * s.sin() - (2.0 * d).cos() * r.sin() * s.cos());
                CmtInput {
                    mw: 5.1,
                    variance_reduction: 78.4,
                    double_couple: 86.2,
                    depth_km: 18.0,
                    stations: 5,
                    moment_tensor: [mnn, mee, mdd, mne, mnd, med],
                    np1: FocalPlaneInput {
                        strike_deg: 205.0,
                        dip_deg: 42.0,
                        rake_deg: 76.0,
                    },
                    np2: FocalPlaneInput {
                        strike_deg: 43.0,
                        dip_deg: 49.0,
                        rake_deg: 102.0,
                    },
                }
            }),
            stations: vec![
                StationPinInput {
                    code: "NACB".into(),
                    lat: 24.17,
                    lon: 121.59,
                    used: true,
                    residual_s: Some(0.11),
                },
                StationPinInput {
                    code: "YULB".into(),
                    lat: 23.39,
                    lon: 121.30,
                    used: true,
                    residual_s: Some(-0.18),
                },
                StationPinInput {
                    code: "SSLB".into(),
                    lat: 23.79,
                    lon: 120.95,
                    used: true,
                    residual_s: Some(0.32),
                },
                StationPinInput {
                    code: "YHNB".into(),
                    lat: 24.67,
                    lon: 121.38,
                    used: true,
                    residual_s: Some(-0.22),
                },
                StationPinInput {
                    code: "TPUB".into(),
                    lat: 23.30,
                    lon: 120.63,
                    used: true,
                    residual_s: Some(0.68),
                },
                StationPinInput {
                    code: "TATO".into(),
                    lat: 24.97,
                    lon: 121.50,
                    used: true,
                    residual_s: Some(0.15),
                },
                StationPinInput {
                    code: "TWGB".into(),
                    lat: 22.82,
                    lon: 121.08,
                    used: false,
                    residual_s: None,
                },
                StationPinInput {
                    code: "KMNB".into(),
                    lat: 24.46,
                    lon: 118.39,
                    used: false,
                    residual_s: None,
                },
            ],
            arrivals: vec![
                ArrivalRowInput {
                    station: "NACB".into(),
                    phase: "P".into(),
                    time_str: "17:39:13.20".into(),
                    distance_km: 35.1,
                    azimuth_deg: 4.0,
                    residual_s: 0.11,
                    weight: 1.00,
                },
                ArrivalRowInput {
                    station: "NACB".into(),
                    phase: "S".into(),
                    time_str: "17:39:18.02".into(),
                    distance_km: 35.1,
                    azimuth_deg: 4.0,
                    residual_s: -0.14,
                    weight: 0.85,
                },
                ArrivalRowInput {
                    station: "YULB".into(),
                    phase: "P".into(),
                    time_str: "17:39:16.41".into(),
                    distance_km: 58.3,
                    azimuth_deg: 208.0,
                    residual_s: -0.18,
                    weight: 0.96,
                },
                ArrivalRowInput {
                    station: "SSLB".into(),
                    phase: "P".into(),
                    time_str: "17:39:17.28".into(),
                    distance_km: 63.1,
                    azimuth_deg: 263.0,
                    residual_s: 0.32,
                    weight: 0.78,
                },
                ArrivalRowInput {
                    station: "YHNB".into(),
                    phase: "P".into(),
                    time_str: "17:39:21.54".into(),
                    distance_km: 92.4,
                    azimuth_deg: 348.0,
                    residual_s: -0.22,
                    weight: 0.90,
                },
                ArrivalRowInput {
                    station: "TPUB".into(),
                    phase: "S".into(),
                    time_str: "17:39:38.90".into(),
                    distance_km: 113.8,
                    azimuth_deg: 237.0,
                    residual_s: 0.68,
                    weight: 0.52,
                },
                ArrivalRowInput {
                    station: "TATO".into(),
                    phase: "P".into(),
                    time_str: "17:39:26.15".into(),
                    distance_km: 124.2,
                    azimuth_deg: 357.0,
                    residual_s: 0.15,
                    weight: 0.92,
                },
            ],
            waveforms: vec![
                WaveformStripInput {
                    station: "NACB".into(),
                    channel: "BHZ".into(),
                    distance_km: 35.1,
                    start_rel_s: -6.0,
                    duration_s: 50.0,
                    samples: synth_wave(6.3, 11.1),
                    p_rel_s: Some(6.3),
                    s_rel_s: Some(11.1),
                },
                WaveformStripInput {
                    station: "YULB".into(),
                    channel: "BHZ".into(),
                    distance_km: 58.3,
                    start_rel_s: -6.0,
                    duration_s: 50.0,
                    samples: synth_wave(9.5, 16.8),
                    p_rel_s: Some(9.5),
                    s_rel_s: Some(16.8),
                },
                WaveformStripInput {
                    station: "SSLB".into(),
                    channel: "BHZ".into(),
                    distance_km: 63.1,
                    start_rel_s: -6.0,
                    duration_s: 50.0,
                    samples: synth_wave(10.4, 18.2),
                    p_rel_s: Some(10.4),
                    s_rel_s: Some(18.2),
                },
            ],
            app_version: "26w50f".into(),
        }
    }

    /// A lower bound reads `≥6.6`, a value `6.6`; both render.
    #[test]
    fn lower_bounds_are_drawn_with_a_sign() {
        assert_eq!(magnitude_text(6.58, true), "≥6.6");
        assert_eq!(magnitude_text(6.58, false), "6.6");
        let mut report = sample_report();
        report.preferred_mag_label = Some("Mw".into());
        report.preferred_mag_value = Some(6.58);
        report.preferred_mag_lower_bound = true;
        report.magnitudes[2].lower_bound = true;
        let png = render_location_report(&report, Theme::Dark, &test_fonts()).expect("render");
        assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
    }

    /// A held depth reads as held and fixed, without a depth error.
    #[test]
    fn a_held_depth_is_drawn_fixed_without_an_erz() {
        let mut report = sample_report();
        assert_eq!(depth_value_text(&report), "19.7");
        assert_eq!(depth_note(&report), "極淺層地震 · ±2.1 km");
        assert_eq!(erz_text(&report), "2.15 km");
        report.erz_km = None;
        assert_eq!(depth_note(&report), "極淺層地震");
        assert_eq!(erz_text(&report), "—");
        report.depth_km = 33.0;
        report.depth_fixed = true;
        report.erz_km = Some(0.0);
        assert_eq!(depth_value_text(&report), "33");
        assert_eq!(depth_note(&report), "固定深度");
        assert_eq!(erz_text(&report), "固定");
        report.depth_km = 7.5;
        assert_eq!(depth_value_text(&report), "7.5");
        let png = render_location_report(&report, Theme::Light, &test_fonts()).expect("render");
        assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
    }

    #[test]
    fn renders_valid_1920x1080_dark_and_light_pngs() {
        let fonts = test_fonts();
        let report = sample_report();
        for (theme, name) in [
            (Theme::Dark, "report_dark.png"),
            (Theme::Light, "report_light.png"),
        ] {
            let png = render_location_report(&report, theme, &fonts).expect("render png");
            assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
            let w = u32::from_be_bytes(png[16..20].try_into().unwrap());
            let h = u32::from_be_bytes(png[20..24].try_into().unwrap());
            assert_eq!((w, h), (WIDTH, HEIGHT));
            if let Ok(dir) = std::env::var("QN_REPORT_DUMP_DIR") {
                let path = PathBuf::from(dir).join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, &png).unwrap();
            }
        }
    }
}
