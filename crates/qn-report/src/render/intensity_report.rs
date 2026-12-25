//! The intensity map's share image (the map tab's 震度 mode), 1920×1080, in
//! the location report's visual language (its header, badges, footer,
//! palette, fonts and basemap).
//!
//! Layout:
//! - Map (`0..960 × 0..1000`): the basemap fitted to the measured stations
//!   and the epicentre, the graticule, one mark per station in its class's
//!   colours on the chosen scale (higher classes on top, the grey dot below
//!   the first step), the epicentre star.
//! - Legend band (`0..960 × 1000..1080`): the scale's classes, the grey
//!   dot, the star, the scale bar and north.
//! - Panel (`960..1920`): badges and brand, the place, the origin time (or
//!   the window), the maximum intensity with its station, the magnitude and
//!   depth (or the measured count), the stations per class, the stations by
//!   intensity, and a footer with the window, the counts and the method.
//!
//! The scales' colours and marks are [`crate::intensity`]'s, copied from the
//! app; every literal lives in [`labels`].

use qn_core::DepthSource;
use serde::{Deserialize, Serialize};
use tiny_skia::{Color, FillRule, LineJoin, Path, PathBuilder, Pixmap, Stroke, Transform};

use super::{
    CONTENT_R, CONTENT_W, CONTENT_X, Ctx, H, HERO_H, HERO_Y, MAP_H, MAP_W, MagnitudeInput,
    MapViewport, PANEL_X, Palette, SECTION_TITLE_PX, TABLE_HEADER_H, TABLE_ROW_H, TABLE_TITLE_H,
    Theme, W, alpha, depth_class, depth_source_note, distance_text, draw_badge, draw_basemap,
    draw_graticule_labels, draw_graticule_lines, draw_hline, draw_neko_logo, draw_scale_bar,
    draw_vline, fill_rect, fill_rounded_rect, format_lat, format_lon, haversine_km, magnitude_text,
    paint, plan_graticule, rounded_rect_path, words,
};
use crate::basemap::{Basemap, lonlat_to_world, world_to_lonlat};
use crate::intensity::{
    BELOW_SCALE_STYLE, IntensityMark, IntensityScale, LegendStep, MarkKind, SCALE_RING_ALPHA,
    SCALE_RING_WIDTH_PX, ScaleReadingInput, ScaleStyle, scale_needs_ring, significant,
};
use crate::text::{Align, Fonts, Style};

/// Every literal the intensity image prints (zh-TW) beyond the location
/// report's [`words`].
mod labels {
    pub const REPORT: &str = "震度分布圖";
    pub const BADGE: &str = "震度分布";
    pub const WINDOW: &str = "時間窗";
    pub const MAX_INTENSITY: &str = "最大震度";
    pub const MEASURED: &str = "測得測站";
    pub const CLASS_COUNTS: &str = "各級測站數";
    pub const TABLE: &str = "測站震度";
    pub const COL_NAME: &str = "站名／地區";
    pub const COL_INTENSITY: &str = "震度";
    pub const COL_PGA: &str = "PGA (gal)";
    pub const COL_PGV: &str = "PGV (cm/s)";
    pub const PEAKS_NOTE: &str = "PGA、PGV 為 CWA 2020 濾波後三軸合成值";
    pub const PEAKS_NOTE_CWA_OLD: &str = "PGA 為未濾波的最大單軸值，PGV 為 CWA 2020 三軸合成值";
    pub const METHOD: &str = "計算方式：";
    pub const NO_STATIONS: &str = "沒有測得震度的測站，無法產生震度分布圖";

    /// `未達 1`: the grey dot's legend entry (`map.legend_below_scale`).
    pub fn below(first: &str) -> String {
        format!("未達 {first}")
    }

    /// `共 87 站`
    pub fn total(n: usize) -> String {
        format!("共 {n} 站")
    }

    /// `依震度排序 · 共 31 站`, or `依震度排序 · 顯示 24 / 共 87 站`.
    pub fn table_count(shown: usize, total: usize) -> String {
        if shown < total {
            format!("依震度排序 · 顯示 {shown} / 共 {total} 站")
        } else {
            format!("依震度排序 · 共 {total} 站")
        }
    }

    /// `另 63 站未列出`
    pub fn more_rows(n: usize) -> String {
        format!("另 {n} 站未列出")
    }

    /// `測得 87 / 92 站`
    pub fn measured(measured: usize, total: usize) -> String {
        format!("測得 {measured} / {total} 站")
    }

    /// `/ 92 站`
    pub fn of_total(total: usize) -> String {
        format!("/ {total} 站")
    }

    /// The note under the measured count.
    pub fn measured_note(on_scale: usize, measured: usize, total: usize) -> String {
        if on_scale == measured {
            format!("時間窗內有資料 {total} 站")
        } else {
            format!("本分級有讀數 {on_scale} 站 · 有資料 {total} 站")
        }
    }

    /// `另 6 站在圖外`
    pub fn off_map(n: usize) -> String {
        format!("另 {n} 站在圖外")
    }

    /// Every fixed literal, for the font-coverage test.
    #[cfg(test)]
    pub const ALL: &[&str] = &[
        REPORT,
        BADGE,
        WINDOW,
        MAX_INTENSITY,
        MEASURED,
        CLASS_COUNTS,
        TABLE,
        COL_NAME,
        COL_INTENSITY,
        COL_PGA,
        COL_PGV,
        PEAKS_NOTE,
        PEAKS_NOTE_CWA_OLD,
        METHOD,
        NO_STATIONS,
        "未達共依震度排序顯示另站未列出在圖外測得本分級有讀數資料時間窗內⁻⁺",
    ];
}

// =============================================================================
// Input
// =============================================================================

/// One station read on the image's scale.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntensityStationInput {
    /// `NET.STA`.
    pub code: String,
    /// The station's name; empty when unknown (the image prints the
    /// township it stands in).
    #[serde(default)]
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    /// Its reading on the image's scale.
    pub reading: ScaleReadingInput,
    /// CWA 2020 PGA (vector, filtered), gal; on CWA pre-2020 the largest
    /// single-axis PGA (unfiltered) that scale reads.
    pub pga_gal: f64,
    /// CWA 2020 PGV (vector, filtered), cm/s.
    pub pgv_cm_s: f64,
}

/// The current event, when it is located.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntensityEventInput {
    /// Origin time formatted for display, e.g. `"2026-12-13 17:39:06.87 (UTC+8)"`.
    pub origin_time_str: String,
    pub lat: f64,
    pub lon: f64,
    pub depth_km: f64,
    /// The locator held the depth.
    #[serde(default)]
    pub depth_fixed: bool,
    /// What decided the depth (the note under it, as on the location
    /// report).
    #[serde(default)]
    pub depth_source: DepthSource,
    /// The place to print when the basemap names none (a catalogue's).
    #[serde(default)]
    pub place_override: Option<String>,
    /// The headline magnitude.
    #[serde(default)]
    pub magnitude: Option<MagnitudeInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntensityReportInput {
    pub scale: IntensityScale,
    /// The window read, formatted for display, e.g.
    /// `"2026-12-13 17:39:00 – 17:44:00 (UTC+8)"`.
    pub window_str: String,
    /// The stations with a reading on `scale` and a place.
    pub stations: Vec<IntensityStationInput>,
    /// Stations read (on any scale) and stations with data in the window:
    /// the map caption's `measured / total`.
    pub measured: usize,
    pub total: usize,
    /// The current event, when located.
    #[serde(default)]
    pub event: Option<IntensityEventInput>,
    pub app_version: String,
}

/// Renders the intensity map's 1920×1080 PNG share image headlessly. An
/// input without stations is an error.
pub fn render_intensity_report(
    input: &IntensityReportInput,
    theme: Theme,
    fonts: &Fonts,
) -> Result<Vec<u8>, String> {
    if input.stations.is_empty() {
        return Err(labels::NO_STATIONS.into());
    }
    let basemap = Basemap::embedded()?;
    let pal = Palette::new(theme);
    let cx = Ctx {
        pal: &pal,
        fonts,
        epicentre: pal.accent,
    };
    let mut pixmap = Pixmap::new(super::WIDTH, super::HEIGHT)
        .ok_or_else(|| "failed to allocate pixmap".to_string())?;
    pixmap.fill(pal.sea);

    // 1. Map.
    let plan = plan(input);
    draw_basemap(&mut pixmap, basemap, &plan.view, &pal);
    let graticule = plan_graticule(&plan.view, fonts);
    draw_graticule_lines(&mut pixmap, &graticule, &pal);
    let surfaces = [rgb(pal.sea), rgb(pal.land)];
    for m in &plan.marks {
        draw_mark(&mut pixmap, &cx, &m.mark, m.x, m.y, &surfaces);
    }
    if let Some((x, y)) = plan.epicentre {
        draw_star(&mut pixmap, x, y, STAR_OUTER, &pal);
    }
    draw_graticule_labels(&mut pixmap, &cx, &graticule);

    // 2. Panel and legend band.
    fill_rect(&mut pixmap, PANEL_X, 0.0, W - PANEL_X, H, pal.panel);
    fill_rect(&mut pixmap, 0.0, MAP_H, MAP_W, H - MAP_H, pal.panel);
    draw_vline(&mut pixmap, PANEL_X + 0.5, 0.0, H, pal.border, 1.0);
    draw_hline(&mut pixmap, 0.0, MAP_W, MAP_H + 0.5, pal.border, 1.0);
    draw_legend_band(&mut pixmap, &cx, input.scale, &plan);
    draw_panel(&mut pixmap, &cx, input, &plan, basemap);

    pixmap
        .encode_png()
        .map_err(|e| format!("failed to encode PNG: {e}"))
}

/// `0xRRGGBB` of an opaque colour.
fn rgb(c: Color) -> u32 {
    let u = c.to_color_u8();
    (u32::from(u.red()) << 16) | (u32::from(u.green()) << 8) | u32::from(u.blue())
}

/// The opaque colour of `0xRRGGBB` (a scale table's entry).
fn color(v: u32) -> Color {
    Color::from_rgba8((v >> 16) as u8, (v >> 8) as u8, v as u8, 255)
}

// =============================================================================
// Plan (testable): where everything goes
// =============================================================================

/// A station's mark placed on the map.
#[derive(Debug, Clone)]
struct PlacedMark {
    /// Index into the input's stations.
    station: usize,
    mark: IntensityMark,
    x: f32,
    y: f32,
}

struct Plan {
    view: MapViewport,
    /// The marks on the map, lowest rank first, so higher classes are
    /// drawn on top.
    marks: Vec<PlacedMark>,
    /// Marked stations outside the map's frame.
    off_map: usize,
    /// The epicentre in pixels, when it is on the map.
    epicentre: Option<(f32, f32)>,
    /// The input's stations, highest intensity first: the maximum is the
    /// first.
    ranked: Vec<usize>,
    /// Each station's mark, by input index.
    station_marks: Vec<Option<IntensityMark>>,
    /// Stations per class: the grey dot first, then each felt step of
    /// [`IntensityScale::legend_steps`], lowest first.
    counts: Vec<usize>,
}

/// The epicentre takes part in the map's frame only within this distance
/// of a measured station, so a distant event never shrinks the stations.
const EPICENTRE_FRAME_KM: f64 = 300.0;
/// With fewer stations the map frames every one of them.
const CORE_MIN_STATIONS: usize = 12;
/// The core's reach: this times the stations' 90th-percentile distance
/// from their median position, and at least [`CORE_MIN_REACH_KM`].
const CORE_REACH_FACTOR: f64 = 1.5;
const CORE_MIN_REACH_KM: f64 = 150.0;
/// The map's frame is at least this many degrees of latitude tall.
const MIN_SPAN_DEG: f64 = 1.2;
/// Pixels kept clear round the frame for the marks and graticule labels.
const FRAME_MARGIN_PX: f64 = 72.0;

fn plan(input: &IntensityReportInput) -> Plan {
    let scale = input.scale;
    let station_marks: Vec<Option<IntensityMark>> = input
        .stations
        .iter()
        .map(|s| scale.mark(&s.reading))
        .collect();

    let rank_of = |i: usize| station_marks[i].as_ref().map_or(-2, |m| m.rank);
    let mut ranked: Vec<usize> = (0..input.stations.len()).collect();
    ranked.sort_by(|&a, &b| {
        let (sa, sb) = (&input.stations[a], &input.stations[b]);
        rank_of(b)
            .cmp(&rank_of(a))
            .then(finite_or_low(sb.reading.value).total_cmp(&finite_or_low(sa.reading.value)))
            .then(finite_or_low(sb.pga_gal).total_cmp(&finite_or_low(sa.pga_gal)))
            .then(sa.code.cmp(&sb.code))
    });

    let placed: Vec<(f64, f64)> = input
        .stations
        .iter()
        .filter(|s| s.lat.is_finite() && s.lon.is_finite())
        .map(|s| (s.lon, s.lat))
        .collect();
    let strongest = ranked
        .first()
        .map(|&i| &input.stations[i])
        .filter(|s| s.lat.is_finite() && s.lon.is_finite())
        .map(|s| (s.lon, s.lat));
    let mut frame = core_frame(&placed);
    frame.extend(strongest);
    if let Some(ev) = input
        .event
        .as_ref()
        .filter(|e| e.lat.is_finite() && e.lon.is_finite())
    {
        let near = placed
            .iter()
            .any(|&(lon, lat)| haversine_km(ev.lat, ev.lon, lat, lon) <= EPICENTRE_FRAME_KM);
        if near || placed.is_empty() {
            frame.push((ev.lon, ev.lat));
        }
    }
    let view = fit_view(&frame);

    let mut off_map = 0;
    let mut marks: Vec<PlacedMark> = input
        .stations
        .iter()
        .enumerate()
        .filter(|(_, s)| s.lat.is_finite() && s.lon.is_finite())
        .filter_map(|(i, s)| {
            let mark = station_marks[i].clone()?;
            let (x, y) = view.lonlat_to_px(s.lon, s.lat);
            let on_map = (0.0..=MAP_W).contains(&x) && (0.0..=MAP_H).contains(&y);
            if !on_map {
                off_map += 1;
            }
            on_map.then_some(PlacedMark {
                station: i,
                mark,
                x,
                y,
            })
        })
        .collect();
    // Lowest first; among equals the lower value first, so the stronger
    // reading of one class is on top.
    marks.sort_by(|a, b| {
        a.mark.rank.cmp(&b.mark.rank).then(
            input.stations[a.station]
                .reading
                .value
                .total_cmp(&input.stations[b.station].reading.value),
        )
    });

    let epicentre = input.event.as_ref().and_then(|ev| {
        let (x, y) = view.lonlat_to_px(ev.lon, ev.lat);
        ((8.0..=MAP_W - 8.0).contains(&x) && (8.0..=MAP_H - 8.0).contains(&y)).then_some((x, y))
    });

    let steps = scale.legend_steps();
    let mut counts = vec![0usize; steps.len() + 1];
    for mark in station_marks.iter().flatten() {
        match mark.kind {
            MarkKind::Dot => counts[0] += 1,
            MarkKind::Ball => {
                let at = steps.iter().position(|s| s.rank == mark.rank).unwrap_or(
                    if mark.rank > steps.last().map_or(0, |s| s.rank) {
                        steps.len() - 1
                    } else {
                        0
                    },
                );
                counts[at + 1] += 1;
            }
        }
    }

    Plan {
        view,
        marks,
        off_map,
        epicentre,
        ranked,
        station_marks,
        counts,
    }
}

/// The stations the map frames: all of them when there are few, else
/// those within [`CORE_REACH_FACTOR`] times the 90th-percentile distance
/// from their median position (at least [`CORE_MIN_REACH_KM`]), so a
/// handful of outlying islands never shrinks the network.
fn core_frame(placed: &[(f64, f64)]) -> Vec<(f64, f64)> {
    if placed.len() < CORE_MIN_STATIONS {
        return placed.to_vec();
    }
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let lon = median(placed.iter().map(|p| p.0).collect());
    let lat = median(placed.iter().map(|p| p.1).collect());
    let dist: Vec<f64> = placed
        .iter()
        .map(|&(plon, plat)| haversine_km(lat, lon, plat, plon))
        .collect();
    let mut sorted = dist.clone();
    sorted.sort_by(f64::total_cmp);
    let q90 = sorted[(sorted.len() - 1) * 9 / 10];
    let reach = (q90 * CORE_REACH_FACTOR).max(CORE_MIN_REACH_KM);
    placed
        .iter()
        .zip(&dist)
        .filter(|&(_, &d)| d <= reach)
        .map(|(&p, _)| p)
        .collect()
}

fn finite_or_low(v: f64) -> f64 {
    if v.is_finite() { v } else { f64::NEG_INFINITY }
}

/// The viewport framing `points` (`(lon, lat)`) on the map, with at least
/// [`MIN_SPAN_DEG`] of latitude and [`FRAME_MARGIN_PX`] round them.
fn fit_view(points: &[(f64, f64)]) -> MapViewport {
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for &(lon, lat) in points {
        let (x, y) = lonlat_to_world(lon, lat.clamp(-82.0, 82.0));
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    if !(min_x.is_finite() && min_y.is_finite()) {
        // Nothing placed: Taiwan.
        let (x, y) = lonlat_to_world(121.0, 23.7);
        (min_x, max_x, min_y, max_y) = (x, x, y, y);
    }
    let cx_w = 0.5 * (min_x + max_x);
    let cy_w = 0.5 * (min_y + max_y);
    let (center_lon, center_lat) = world_to_lonlat(cx_w, cy_w);
    let (_, y_n) = lonlat_to_world(center_lon, (center_lat + MIN_SPAN_DEG * 0.5).min(82.0));
    let (_, y_s) = lonlat_to_world(center_lon, (center_lat - MIN_SPAN_DEG * 0.5).max(-82.0));
    let min_span = (y_s - y_n).abs();
    let span_x = (max_x - min_x).max(min_span) * 1.06;
    let span_y = (max_y - min_y).max(min_span) * 1.06;
    let avail_w = f64::from(MAP_W) - 2.0 * FRAME_MARGIN_PX;
    let avail_h = f64::from(MAP_H) - 2.0 * FRAME_MARGIN_PX;
    let scale = (avail_w / span_x).min(avail_h / span_y);
    MapViewport {
        cx_w,
        cy_w,
        scale,
        center_px: MAP_W * 0.5,
        center_py: MAP_H * 0.5,
        center_lat,
    }
}

// =============================================================================
// Marks
// =============================================================================

/// A ball's height and its label's size; a grey dot's diameter.
const BALL_PX: f32 = 22.0;
const BALL_LABEL_PX: f32 = 13.0;
const DOT_PX: f32 = 9.0;
/// The epicentre star's outer radius.
const STAR_OUTER: f32 = 15.0;

/// A pill of height `h` round `(x, y)`, `w` wide (a circle when `w == h`),
/// grown by `grow` on every side.
fn pill(x: f32, y: f32, w: f32, h: f32, grow: f32) -> Option<Path> {
    let (w, h) = (w + 2.0 * grow, h + 2.0 * grow);
    rounded_rect_path(x - w * 0.5, y - h * 0.5, w, h, h * 0.5)
}

/// Whether `fill` is below 3:1 on any of `surfaces` (`0xRRGGBB`): the
/// map's sea and land (`markNeedsRing` in map/intensityMarkers.ts).
fn needs_ring(fill: u32, surfaces: &[u32]) -> bool {
    surfaces.iter().any(|&s| scale_needs_ring(fill, s))
}

/// The width of a ball holding `label`.
fn ball_width(fonts: &Fonts, label: &str) -> f32 {
    let st = Style::new(BALL_LABEL_PX, Color::BLACK).bold();
    BALL_PX.max(fonts.measure(label, &st) + 8.0)
}

/// A class mark as the map draws it (map/intensityMarkers.ts): a soft drop
/// shadow, the `--foreground` ring at 60 % where the class colour is
/// low-contrast on `surfaces` (else a 1 px `--background` keyline), the
/// fill, and a ball's label in the class's text colour.
fn draw_mark(
    pixmap: &mut Pixmap,
    cx: &Ctx,
    mark: &IntensityMark,
    x: f32,
    y: f32,
    surfaces: &[u32],
) {
    let pal = cx.pal;
    let (w, h) = match mark.kind {
        MarkKind::Ball => (ball_width(cx.fonts, &mark.label), BALL_PX),
        MarkKind::Dot => (DOT_PX, DOT_PX),
    };
    let fill_shape = |grow: f32, dy: f32, c: Color, pixmap: &mut Pixmap| {
        if let Some(path) = pill(x, y + dy, w, h, grow) {
            pixmap.fill_path(
                &path,
                &paint(c),
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    };
    // Drop shadow: `0 1px 2px rgb(0 0 0 / 0.45)`.
    fill_shape(1.6, 1.0, Color::from_rgba8(0, 0, 0, 40), pixmap);
    fill_shape(0.6, 1.0, Color::from_rgba8(0, 0, 0, 70), pixmap);
    if needs_ring(mark.style.bg, surfaces) {
        fill_shape(
            SCALE_RING_WIDTH_PX,
            0.0,
            alpha(pal.fg, SCALE_RING_ALPHA),
            pixmap,
        );
    } else {
        fill_shape(1.0, 0.0, pal.background, pixmap);
    }
    fill_shape(0.0, 0.0, color(mark.style.bg), pixmap);
    if mark.kind == MarkKind::Ball {
        let st = Style::new(BALL_LABEL_PX, color(mark.style.fg)).bold();
        cx.fonts
            .draw_mid(pixmap, &mark.label, x, y, Align::Center, &st);
    }
}

/// A class chip on the panel: the fill, the ring where the colour is below
/// 3:1 on the panel (the legend's rule), and the label centred.
#[allow(clippy::too_many_arguments)]
fn draw_chip(
    pixmap: &mut Pixmap,
    cx: &Ctx,
    style: ScaleStyle,
    label: &str,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    text_px: f32,
    faded: bool,
) {
    let pal = cx.pal;
    let r = 4.0_f32.min(h * 0.5);
    if faded {
        fill_rounded_rect(pixmap, x, y, w, h, r, alpha(color(style.bg), 0.22));
    } else {
        if scale_needs_ring(style.bg, rgb(pal.panel)) {
            fill_rounded_rect(
                pixmap,
                x - SCALE_RING_WIDTH_PX,
                y - SCALE_RING_WIDTH_PX,
                w + 2.0 * SCALE_RING_WIDTH_PX,
                h + 2.0 * SCALE_RING_WIDTH_PX,
                r + SCALE_RING_WIDTH_PX,
                alpha(pal.fg, SCALE_RING_ALPHA),
            );
        }
        fill_rounded_rect(pixmap, x, y, w, h, r, color(style.bg));
    }
    if !label.is_empty() {
        let ink = if faded { pal.dim } else { color(style.fg) };
        let st = Style::new(text_px, ink).bold();
        cx.fonts.draw_mid(
            pixmap,
            &cx.fonts.fit_text(label, w - 4.0, &st),
            x + w * 0.5,
            y + h * 0.5,
            Align::Center,
            &st,
        );
    }
}

/// The epicentre star as the app's map draws it (map/marks.ts): five tips,
/// filled in `--accent` with a `--background` outline.
fn draw_star(pixmap: &mut Pixmap, x: f32, y: f32, outer: f32, pal: &Palette) {
    // The app's star: outer 9, inner 22 / 5 = 4.4 in its 22 px square.
    let inner = outer * 4.4 / 9.0;
    let mut pb = PathBuilder::new();
    for i in 0..10 {
        let r = if i % 2 == 0 { outer } else { inner };
        let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / 5.0;
        let (px, py) = (x + r * a.cos(), y + r * a.sin());
        if i == 0 {
            pb.move_to(px, py);
        } else {
            pb.line_to(px, py);
        }
    }
    pb.close();
    if let Some(path) = pb.finish() {
        let width = (outer / 9.0 * 1.5).max(1.5);
        pixmap.stroke_path(
            &path,
            &paint(pal.background),
            &Stroke {
                width: width * 2.0,
                line_join: LineJoin::Round,
                ..Stroke::default()
            },
            Transform::identity(),
            None,
        );
        pixmap.fill_path(
            &path,
            &paint(pal.accent),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

// =============================================================================
// Legend band
// =============================================================================

const LEGEND_TEXT_PX: f32 = 14.0;
const LEGEND_CELL_W: f32 = 34.0;
const LEGEND_CELL_H: f32 = 22.0;

/// The legend band: the scale's name and its felt classes as a row of
/// chips, then the grey dot and the epicentre star, the scale bar and north
/// on the right.
fn draw_legend_band(pixmap: &mut Pixmap, cx: &Ctx, scale: IntensityScale, plan: &Plan) {
    let pal = cx.pal;
    let rows = [MAP_H + 27.0, MAP_H + 58.0];
    let x0 = 24.0;

    // Row 1: the classes.
    let name = Style::new(13.0, pal.muted);
    let mut x = x0
        + cx.fonts
            .draw_mid(pixmap, scale.name(), x0, rows[0], Align::Left, &name)
        + 14.0;
    let steps = scale.legend_steps();
    let cell_text = Style::new(12.5, Color::BLACK).bold();
    for step in &steps {
        let w = LEGEND_CELL_W.max(cx.fonts.measure(&step.label, &cell_text) + 10.0);
        draw_chip(
            pixmap,
            cx,
            step.style,
            &step.label,
            x,
            rows[0] - LEGEND_CELL_H * 0.5,
            w,
            LEGEND_CELL_H,
            12.5,
            false,
        );
        x += w + 3.0;
    }

    // Row 2: below the first step, and the epicentre.
    let text = Style::new(LEGEND_TEXT_PX, pal.fg);
    let surfaces = [rgb(pal.sea), rgb(pal.land)];
    let first = steps.first().map_or("", |s| s.label.as_str());
    let mut x = x0 + 12.0;
    let dot = IntensityMark {
        kind: MarkKind::Dot,
        label: String::new(),
        style: BELOW_SCALE_STYLE,
        rank: -1,
    };
    draw_mark(pixmap, cx, &dot, x, rows[1], &surfaces);
    x += 16.0;
    x += cx.fonts.draw_mid(
        pixmap,
        &labels::below(first),
        x,
        rows[1],
        Align::Left,
        &text,
    ) + 26.0;
    if plan.epicentre.is_some() {
        draw_star(pixmap, x + 4.0, rows[1], 9.0, pal);
        x += 20.0;
        x += cx
            .fonts
            .draw_mid(pixmap, words::EPICENTRE, x, rows[1], Align::Left, &text)
            + 26.0;
    }
    if plan.off_map > 0 {
        let muted = Style::new(LEGEND_TEXT_PX, pal.muted);
        cx.fonts.draw_mid(
            pixmap,
            &labels::off_map(plan.off_map),
            x,
            rows[1],
            Align::Left,
            &muted,
        );
    }

    draw_scale_bar(pixmap, cx, &plan.view, MAP_W - 24.0, MAP_H + 46.0);
}

// =============================================================================
// Panel
// =============================================================================

/// The footer's rule: two lines below it.
const FOOTER_TOP: f32 = H - 62.0;

fn draw_panel(
    pixmap: &mut Pixmap,
    cx: &Ctx,
    input: &IntensityReportInput,
    plan: &Plan,
    basemap: &Basemap,
) {
    draw_header(pixmap, cx, input, plan, basemap);
    draw_hero(pixmap, cx, input, plan, basemap);
    let mut y = HERO_Y + HERO_H + 12.0;
    draw_hline(pixmap, CONTENT_X, CONTENT_R, y + 0.5, cx.pal.border, 1.0);
    y = draw_counts(pixmap, cx, input.scale, plan, y + 12.0);
    draw_hline(pixmap, CONTENT_X, CONTENT_R, y + 0.5, cx.pal.border, 1.0);
    draw_table(pixmap, cx, input, plan, basemap, y + 12.0, FOOTER_TOP - 8.0);
    draw_footer(pixmap, cx, input);
}

/// The place in the title: the epicentre's (the basemap's, else the
/// event's own), else the area of the station with the maximum, else
/// coordinates.
fn title_place(input: &IntensityReportInput, plan: &Plan, basemap: &Basemap) -> String {
    let coords = |lat: f64, lon: f64| format!("{}  {}", format_lat(lat), format_lon(lon));
    if let Some(ev) = &input.event {
        return basemap
            .describe_taiwan_place(ev.lon, ev.lat)
            .or_else(|| ev.place_override.clone().filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| coords(ev.lat, ev.lon));
    }
    match plan.ranked.first().map(|&i| &input.stations[i]) {
        Some(s) => basemap
            .describe_taiwan_place(s.lon, s.lat)
            .unwrap_or_else(|| coords(s.lat, s.lon)),
        None => String::new(),
    }
}

/// A station's name, else the township it stands in, else `—`. A name that
/// is only another code (a TSMIP station's `TAP002`) gets the township too.
fn station_name(s: &IntensityStationInput, basemap: &Basemap) -> String {
    let name = s.name.trim();
    let code = name.bytes().any(|b| b.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_uppercase());
    if !(name.is_empty() || code) {
        return name.to_string();
    }
    match (basemap.describe_taiwan_place(s.lon, s.lat), code) {
        (Some(place), true) => format!("{name} {place}"),
        (Some(place), false) => place,
        (None, true) => name.to_string(),
        (None, false) => words::NONE.to_string(),
    }
}

fn draw_header(
    pixmap: &mut Pixmap,
    cx: &Ctx,
    input: &IntensityReportInput,
    plan: &Plan,
    basemap: &Basemap,
) {
    let pal = cx.pal;
    let mut x = CONTENT_X;
    for label in [labels::BADGE, input.scale.name()] {
        x += draw_badge(pixmap, cx, x, 22.0, 28.0, label) + 8.0;
    }

    // Brand, as the location report draws it.
    let brand = Style::new(20.0, pal.fg).bold();
    let brand_w = cx.fonts.measure(words::BRAND, &brand);
    cx.fonts
        .draw_mid(pixmap, words::BRAND, CONTENT_R, 36.0, Align::Right, &brand);
    draw_neko_logo(
        pixmap,
        CONTENT_R - brand_w - 34.0,
        36.0 - 14.0,
        28.0,
        pal.fg,
        pal.accent,
    );

    let title = Style::new(34.0, pal.fg).bold();
    cx.fonts.draw(
        pixmap,
        &cx.fonts
            .fit_text(&title_place(input, plan, basemap), CONTENT_W, &title),
        CONTENT_X,
        96.0,
        Align::Left,
        &title,
    );

    let (label, value) = match &input.event {
        Some(ev) => (words::ORIGIN_TIME, ev.origin_time_str.as_str()),
        None => (labels::WINDOW, input.window_str.as_str()),
    };
    let lbl = Style::new(15.0, pal.muted);
    let w = cx
        .fonts
        .draw(pixmap, label, CONTENT_X, 127.0, Align::Left, &lbl);
    let val = Style::new(18.0, pal.fg);
    cx.fonts.draw(
        pixmap,
        &cx.fonts.fit_text(value, CONTENT_W - w - 10.0, &val),
        CONTENT_X + w + 10.0,
        127.0,
        Align::Left,
        &val,
    );
}

/// Where the hero's right half starts, and how wide the maximum block is.
const HERO_RIGHT_X: f32 = CONTENT_X + 470.0;

/// The headline row: the maximum intensity and its station on the left;
/// the magnitude and depth (or the measured count) on the right.
fn draw_hero(
    pixmap: &mut Pixmap,
    cx: &Ctx,
    input: &IntensityReportInput,
    plan: &Plan,
    basemap: &Basemap,
) {
    let pal = cx.pal;
    let y = HERO_Y;
    let label = Style::new(14.0, pal.muted);
    let note = Style::new(14.0, pal.muted);

    // The maximum: its class as a large tile, then its station.
    if let Some(&top) = plan.ranked.first() {
        let s = &input.stations[top];
        let mark = plan.station_marks[top].as_ref();
        let class = mark
            .filter(|m| m.kind == MarkKind::Ball)
            .map_or_else(|| s.reading.class.trim().to_string(), |m| m.label.clone());
        let big = Style::new(60.0, Color::BLACK).bold();
        let tile_h: f32 = 108.0;
        let tile_w = tile_h.max(cx.fonts.measure(&class, &big) + 36.0);
        let style = mark.map_or(
            ScaleStyle {
                bg: rgb(pal.raised),
                fg: rgb(pal.fg),
            },
            |m| m.style,
        );
        draw_chip(
            pixmap,
            cx,
            style,
            "",
            CONTENT_X,
            y + 4.0,
            tile_w,
            tile_h,
            60.0,
            false,
        );
        cx.fonts.draw_mid(
            pixmap,
            &class,
            CONTENT_X + tile_w * 0.5,
            y + 4.0 + tile_h * 0.5,
            Align::Center,
            &Style::new(60.0, color(style.fg)).bold(),
        );

        let tx = CONTENT_X + tile_w + 20.0;
        let max_w = HERO_RIGHT_X - 28.0 - tx;
        cx.fonts.draw(
            pixmap,
            labels::MAX_INTENSITY,
            tx,
            y + 18.0,
            Align::Left,
            &label,
        );
        let code = Style::new(28.0, pal.fg).bold();
        cx.fonts.draw(
            pixmap,
            &cx.fonts.fit_text(&s.code, max_w, &code),
            tx,
            y + 56.0,
            Align::Left,
            &code,
        );
        let name = Style::new(18.0, pal.fg);
        cx.fonts.draw(
            pixmap,
            &cx.fonts.fit_text(&station_name(s, basemap), max_w, &name),
            tx,
            y + 83.0,
            Align::Left,
            &name,
        );
        let reading = match input.scale {
            IntensityScale::Lpgm => format!("Sva {} cm/s", input.scale.value_text(s.reading.value)),
            scale => format!(
                "{} {}",
                scale.value_title(),
                scale.value_text(s.reading.value)
            ),
        };
        let value = format!(
            "{reading}{}PGA {} gal{}PGV {} cm/s",
            words::SEP,
            significant(s.pga_gal, 3),
            words::SEP,
            significant(s.pgv_cm_s, 3),
        );
        cx.fonts.draw(
            pixmap,
            &cx.fonts.fit_text(&value, max_w, &note),
            tx,
            y + 106.0,
            Align::Left,
            &note,
        );
    }

    match &input.event {
        Some(ev) => draw_event(pixmap, cx, ev),
        None => {
            let x = HERO_RIGHT_X;
            cx.fonts
                .draw(pixmap, labels::MEASURED, x, y + 18.0, Align::Left, &label);
            let w = cx.fonts.draw(
                pixmap,
                &input.measured.to_string(),
                x,
                y + 80.0,
                Align::Left,
                &Style::new(64.0, pal.fg).bold(),
            );
            cx.fonts.draw(
                pixmap,
                &labels::of_total(input.total),
                x + w + 10.0,
                y + 80.0,
                Align::Left,
                &Style::new(22.0, pal.muted),
            );
            cx.fonts.draw(
                pixmap,
                &labels::measured_note(input.stations.len(), input.measured, input.total),
                x,
                y + 106.0,
                Align::Left,
                &note,
            );
        }
    }
}

/// The note under the headline magnitude (the location report's).
fn magnitude_note(m: Option<&MagnitudeInput>) -> String {
    let Some(m) = m else {
        return words::NO_MAGNITUDE.into();
    };
    let mut parts: Vec<String> = Vec::new();
    if m.lower_bound {
        parts.push(words::LOWER_BOUND.into());
    }
    if m.inaccurate {
        parts.push(words::INACCURATE.into());
    }
    if let Some(err) = m.uncertainty.filter(|e| e.is_finite() && *e > 0.0) {
        parts.push(format!("±{err:.2}"));
    }
    if let Some(n) = m.stations.filter(|n| *n > 0) {
        parts.push(words::stations(n));
    }
    if parts.is_empty() {
        words::PREFERRED.into()
    } else {
        parts.join(words::SEP)
    }
}

/// The event's magnitude and depth in the hero's right half.
fn draw_event(pixmap: &mut Pixmap, cx: &Ctx, ev: &IntensityEventInput) {
    let pal = cx.pal;
    let y = HERO_Y;
    let label = Style::new(14.0, pal.muted);
    let note = Style::new(14.0, pal.muted);
    let x = HERO_RIGHT_X;
    let magnitude = ev.magnitude.as_ref().filter(|m| m.value.is_finite());

    cx.fonts
        .draw(pixmap, words::MAGNITUDE, x, y + 18.0, Align::Left, &label);
    let mag_end = match magnitude {
        Some(m) => {
            let kind = m.label.trim();
            let text = magnitude_text(m.value, m.lower_bound, m.inaccurate);
            let kind_st = Style::new(30.0, pal.fg);
            let kind_w = if kind.is_empty() {
                0.0
            } else {
                cx.fonts.measure(kind, &kind_st) + 10.0
            };
            // A long value shrinks so the depth keeps its place.
            let mut value_st = Style::new(64.0, pal.fg).bold();
            if kind_w + cx.fonts.measure(&text, &value_st) > 200.0 {
                value_st = Style::new(52.0, pal.fg).bold();
            }
            if !kind.is_empty() {
                cx.fonts
                    .draw(pixmap, kind, x, y + 80.0, Align::Left, &kind_st);
            }
            x + kind_w
                + cx.fonts
                    .draw(pixmap, &text, x + kind_w, y + 80.0, Align::Left, &value_st)
        }
        None => {
            x + cx.fonts.draw(
                pixmap,
                words::NONE,
                x,
                y + 80.0,
                Align::Left,
                &Style::new(64.0, pal.muted).bold(),
            )
        }
    };
    cx.fonts.draw(
        pixmap,
        &magnitude_note(magnitude),
        x,
        y + 106.0,
        Align::Left,
        &note,
    );

    let x = (CONTENT_X + 700.0).max(mag_end + 36.0);
    cx.fonts
        .draw(pixmap, words::DEPTH, x, y + 18.0, Align::Left, &label);
    let depth = if ev.depth_fixed {
        format!("{:.0}", ev.depth_km)
    } else {
        format!("{:.1}", ev.depth_km)
    };
    let vw = cx.fonts.draw(
        pixmap,
        &depth,
        x,
        y + 80.0,
        Align::Left,
        &Style::new(52.0, pal.fg).bold(),
    );
    cx.fonts.draw(
        pixmap,
        words::KM,
        x + vw + 8.0,
        y + 80.0,
        Align::Left,
        &Style::new(22.0, pal.muted),
    );
    let depth_note = depth_source_note(ev.depth_fixed, ev.depth_source)
        .unwrap_or_else(|| depth_class(ev.depth_km));
    cx.fonts
        .draw(pixmap, depth_note, x, y + 106.0, Align::Left, &note);
}

/// The per-class counts: one chip per class (the grey dot's first, then
/// the felt steps upwards), side by side as one colour bar, each with its
/// count below. A class with no station is faded. The bottom.
fn draw_counts(pixmap: &mut Pixmap, cx: &Ctx, scale: IntensityScale, plan: &Plan, y: f32) -> f32 {
    let pal = cx.pal;
    let w = cx.fonts.draw(
        pixmap,
        labels::CLASS_COUNTS,
        CONTENT_X,
        y + 18.0,
        Align::Left,
        &Style::new(SECTION_TITLE_PX, pal.fg).bold(),
    );
    let marked: usize = plan.counts.iter().sum();
    cx.fonts.draw(
        pixmap,
        &labels::total(marked),
        CONTENT_X + w + 14.0,
        y + 18.0,
        Align::Left,
        &Style::new(13.0, pal.muted),
    );

    let steps = scale.legend_steps();
    let first = steps.first().map_or("", |s| s.label.as_str());
    let cells: Vec<LegendStep> = std::iter::once(LegendStep {
        label: labels::below(first),
        style: BELOW_SCALE_STYLE,
        rank: -1,
    })
    .chain(steps)
    .collect();
    let gap = 4.0;
    let n = cells.len() as f32;
    let cell_w = (CONTENT_W - gap * (n - 1.0)) / n;
    let chip_y = y + 32.0;
    let chip_h = 26.0;
    for (k, (cell, &count)) in cells.iter().zip(&plan.counts).enumerate() {
        let x = CONTENT_X + k as f32 * (cell_w + gap);
        let text_px = if k == 0 { 12.5 } else { 14.0 };
        draw_chip(
            pixmap,
            cx,
            cell.style,
            &cell.label,
            x,
            chip_y,
            cell_w,
            chip_h,
            text_px,
            count == 0,
        );
        let st = if count == 0 {
            Style::new(18.0, pal.dim)
        } else {
            Style::new(18.0, pal.fg).bold()
        };
        cx.fonts.draw(
            pixmap,
            &count.to_string(),
            x + cell_w * 0.5,
            chip_y + chip_h + 24.0,
            Align::Center,
            &st,
        );
    }
    chip_y + chip_h + 34.0
}

/// A column of the stations table.
#[derive(Clone, Copy)]
struct Column {
    title: &'static str,
    /// Anchor as a fraction of the content width.
    at: f32,
    align: Align,
}

/// The table's columns: with the epicentral distance when located.
fn table_columns(scale: IntensityScale, located: bool) -> Vec<Column> {
    let col = |title, at, align| Column { title, at, align };
    let mut out = vec![
        col(words::COL_STATION, 0.0, Align::Left),
        col(labels::COL_NAME, 0.15, Align::Left),
    ];
    if located {
        out.push(col(words::COL_DISTANCE, 0.50, Align::Right));
        out.push(col(labels::COL_INTENSITY, 0.575, Align::Center));
        out.push(col(scale.value_title(), 0.71, Align::Right));
    } else {
        out.push(col(labels::COL_INTENSITY, 0.52, Align::Center));
        out.push(col(scale.value_title(), 0.67, Align::Right));
    }
    out.push(col(labels::COL_PGA, 0.85, Align::Right));
    out.push(col(labels::COL_PGV, 1.0, Align::Right));
    out
}

/// How many station rows fit between `y` and `bottom`.
fn table_rows(y: f32, bottom: f32) -> usize {
    ((bottom - y - TABLE_TITLE_H - TABLE_HEADER_H) / TABLE_ROW_H)
        .floor()
        .max(1.0) as usize
}

/// The stations by intensity, as many as fit from `y` to `bottom`.
#[allow(clippy::too_many_arguments)]
fn draw_table(
    pixmap: &mut Pixmap,
    cx: &Ctx,
    input: &IntensityReportInput,
    plan: &Plan,
    basemap: &Basemap,
    y: f32,
    bottom: f32,
) {
    let pal = cx.pal;
    let rows = table_rows(y, bottom);
    let total = plan.ranked.len();
    let overflow = total > rows;
    let shown = if overflow { rows - 1 } else { total };

    let w = cx.fonts.draw(
        pixmap,
        labels::TABLE,
        CONTENT_X,
        y + 18.0,
        Align::Left,
        &Style::new(SECTION_TITLE_PX, pal.fg).bold(),
    );
    let small = Style::new(13.0, pal.muted);
    cx.fonts.draw(
        pixmap,
        &labels::table_count(shown, total),
        CONTENT_X + w + 14.0,
        y + 18.0,
        Align::Left,
        &small,
    );
    cx.fonts.draw(
        pixmap,
        match input.scale {
            IntensityScale::CwaOld => labels::PEAKS_NOTE_CWA_OLD,
            _ => labels::PEAKS_NOTE,
        },
        CONTENT_R,
        y + 18.0,
        Align::Right,
        &small,
    );

    let located = input.event.is_some();
    let columns = table_columns(input.scale, located);
    let header_y = y + TABLE_TITLE_H;
    let body_y = header_y + TABLE_HEADER_H;
    let head = Style::new(13.0, pal.muted);
    let body = Style::new(14.0, pal.fg);
    let dim = Style::new(14.0, pal.muted);
    let at = |c: &Column| CONTENT_X + c.at * CONTENT_W;
    for c in &columns {
        cx.fonts.draw_mid(
            pixmap,
            c.title,
            at(c),
            header_y + TABLE_HEADER_H * 0.5,
            c.align,
            &head,
        );
    }
    draw_hline(pixmap, CONTENT_X, CONTENT_R, body_y - 0.5, pal.border, 1.0);
    // The name column runs to the next column's text.
    let name_w = (columns[2].at - columns[1].at) * CONTENT_W - 84.0;
    let code_w = (columns[1].at - columns[0].at) * CONTENT_W - 10.0;

    for (r, &i) in plan.ranked[..shown].iter().enumerate() {
        let s = &input.stations[i];
        let ry = body_y + r as f32 * TABLE_ROW_H;
        let mid = ry + TABLE_ROW_H * 0.5;
        if r % 2 == 1 {
            fill_rect(
                pixmap,
                CONTENT_X,
                ry,
                CONTENT_W,
                TABLE_ROW_H,
                alpha(pal.background, 0.55),
            );
        }
        for c in &columns {
            let x = at(c);
            match c.title {
                t if t == words::COL_STATION => {
                    let code = cx.fonts.fit_text(&s.code, code_w, &body);
                    cx.fonts.draw_mid(pixmap, &code, x, mid, c.align, &body);
                }
                t if t == labels::COL_NAME => {
                    let name = cx.fonts.fit_text(&station_name(s, basemap), name_w, &body);
                    cx.fonts.draw_mid(pixmap, &name, x, mid, c.align, &body);
                }
                t if t == words::COL_DISTANCE => {
                    let km = input
                        .event
                        .as_ref()
                        .map_or(f64::NAN, |ev| haversine_km(ev.lat, ev.lon, s.lat, s.lon));
                    cx.fonts
                        .draw_mid(pixmap, &distance_text(km), x, mid, c.align, &body);
                }
                t if t == labels::COL_INTENSITY => {
                    draw_row_class(pixmap, cx, s, plan.station_marks[i].as_ref(), x, mid);
                }
                t if t == labels::COL_PGA => {
                    cx.fonts
                        .draw_mid(pixmap, &significant(s.pga_gal, 3), x, mid, c.align, &body);
                }
                t if t == labels::COL_PGV => {
                    cx.fonts
                        .draw_mid(pixmap, &significant(s.pgv_cm_s, 3), x, mid, c.align, &body);
                }
                _ => {
                    cx.fonts.draw_mid(
                        pixmap,
                        &input.scale.value_text(s.reading.value),
                        x,
                        mid,
                        c.align,
                        &body,
                    );
                }
            }
        }
    }
    if overflow {
        let ry = body_y + shown as f32 * TABLE_ROW_H;
        cx.fonts.draw_mid(
            pixmap,
            &labels::more_rows(total - shown),
            CONTENT_X,
            ry + TABLE_ROW_H * 0.5,
            Align::Left,
            &dim,
        );
    }
}

/// A row's class: a chip in the class's colours (grey for a station below
/// the first step), or the bare class in muted ink when it has no mark.
fn draw_row_class(
    pixmap: &mut Pixmap,
    cx: &Ctx,
    s: &IntensityStationInput,
    mark: Option<&IntensityMark>,
    x: f32,
    mid: f32,
) {
    let text_px = 12.5;
    let label = match mark {
        Some(m) if m.kind == MarkKind::Ball => m.label.clone(),
        _ => s.reading.class.trim().to_string(),
    };
    match mark {
        Some(m) => {
            let st = Style::new(text_px, Color::BLACK).bold();
            let w = 30.0_f32.max(cx.fonts.measure(&label, &st) + 12.0);
            draw_chip(
                pixmap,
                cx,
                m.style,
                &label,
                x - w * 0.5,
                mid - 9.0,
                w,
                18.0,
                text_px,
                false,
            );
        }
        None => {
            cx.fonts.draw_mid(
                pixmap,
                &label,
                x,
                mid,
                Align::Center,
                &Style::new(14.0, cx.pal.muted),
            );
        }
    }
}

fn draw_footer(pixmap: &mut Pixmap, cx: &Ctx, input: &IntensityReportInput) {
    let pal = cx.pal;
    draw_hline(
        pixmap,
        CONTENT_X,
        CONTENT_R,
        FOOTER_TOP + 0.5,
        pal.border,
        1.0,
    );
    let st = Style::new(13.0, pal.muted);
    let credit_w = cx.fonts.measure(words::BASEMAP_CREDIT, &st);
    let brand = if input.app_version.trim().is_empty() {
        format!("{}{}{}", words::BRAND, words::SEP, labels::REPORT)
    } else {
        format!(
            "{} {}{}{}",
            words::BRAND,
            input.app_version.trim(),
            words::SEP,
            labels::REPORT
        )
    };
    let left = [
        brand,
        format!("{} {}", labels::WINDOW, input.window_str),
        labels::measured(input.measured, input.total),
    ]
    .join(words::SEP);
    let line1 = FOOTER_TOP + 25.0;
    cx.fonts.draw(
        pixmap,
        &cx.fonts.fit_text(&left, CONTENT_W - credit_w - 24.0, &st),
        CONTENT_X,
        line1,
        Align::Left,
        &st,
    );
    cx.fonts.draw(
        pixmap,
        words::BASEMAP_CREDIT,
        CONTENT_R,
        line1,
        Align::Right,
        &st,
    );
    let method = format!("{}{}", labels::METHOD, input.scale.method());
    let dim = Style::new(13.0, pal.dim);
    cx.fonts.draw(
        pixmap,
        &cx.fonts.fit_text(&method, CONTENT_W, &dim),
        CONTENT_X,
        line1 + 22.0,
        Align::Left,
        &dim,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use crate::intensity::INTENSITY_STEPS;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn test_fonts() -> Fonts {
        let dir = repo_root().join("assets/fonts");
        let read = |name: &str| {
            std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("read {name}: {e}"))
        };
        Fonts::with_weights(
            vec![read("NotoSansCJKtc-Regular-subset.otf")],
            vec![read("mplus-2p-bold.ttf"), read("NotoSansTC-Black.ttf")],
        )
        .expect("parse bundled fonts")
    }

    /// `(TW.STA, lat, lon)` of every station of `assets/stations/GDMSstations.csv`.
    fn gdms_stations() -> Vec<(String, f64, f64)> {
        let csv = std::fs::read_to_string(repo_root().join("assets/stations/GDMSstations.csv"))
            .expect("read GDMSstations.csv");
        csv.lines()
            .filter_map(|line| {
                let cols: Vec<&str> = line.split(',').map(str::trim).collect();
                let lat = cols.get(2)?.parse().ok()?;
                let lon = cols.get(3)?.parse().ok()?;
                // TSMIP lists `F068(HWA068)`: the code in brackets.
                let sta = cols[1]
                    .split_once('(')
                    .map_or(cols[1], |(_, rest)| rest.trim_end_matches(')'));
                Some((format!("TW.{sta}"), lat, lon))
            })
            .collect()
    }

    fn roman(level: u8) -> String {
        [
            "", "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X", "XI", "XII",
        ][usize::from(level.min(12))]
        .to_string()
    }

    /// Every scale's reading of a vector PGA (gal) and PGV (cm/s), by the
    /// scales' published rules (the tables of `qn_dsp::intensity`; JMA,
    /// LPGM and CSIS from simple stand-ins for the filtered quantities).
    fn readings(pga: f64, pgv: f64) -> Vec<(IntensityScale, ScaleReadingInput)> {
        let index = |v: f64, bounds: &[f64]| bounds.iter().filter(|&&b| v >= b).count();
        let reading = |value: f64, class: String, level: u8| ScaleReadingInput {
            value,
            class,
            level,
        };
        let cwa_pga = [0.8, 2.5, 8.0, 25.0, 80.0, 140.0, 250.0, 440.0, 800.0];
        let cwa_pgv = [0.2, 0.7, 1.9, 5.7, 15.0, 30.0, 50.0, 80.0, 140.0];
        let i_pga = index(pga, &cwa_pga);
        let (cwa_step, cwa_value) = if i_pga < 5 {
            (i_pga, (2.0 * pga.log10() + 0.7).max(0.0))
        } else {
            (
                index(pgv, &cwa_pgv).max(4),
                (2.14 * pgv.log10() + 1.89).max(4.4),
            )
        };
        let old = index(pga, &[0.8, 2.5, 8.0, 25.0, 80.0, 250.0, 400.0]);
        let jma_value = (2.0 * pga.log10() + 0.6).max(0.0);
        let jma_bounds = [0.0, 0.5, 1.5, 2.5, 3.5, 4.5, 5.0, 5.5, 6.0, 6.5];
        let floored = (jma_value * 10.0).floor() / 10.0;
        let jma_step = (1..10)
            .rev()
            .find(|&k| floored >= jma_bounds[k])
            .unwrap_or(0);
        let sva = pgv * 0.7;
        let lpgm = index(sva, &[5.0, 15.0, 50.0, 100.0]) as u8;
        let mmi_pga = if pga.log10() <= 1.57 {
            1.78 + 1.55 * pga.log10()
        } else {
            -1.60 + 3.70 * pga.log10()
        };
        let mmi_pgv = if pgv.log10() <= 0.53 {
            3.78 + 1.47 * pgv.log10()
        } else {
            2.89 + 3.16 * pgv.log10()
        };
        let mmi = if mmi_pga < 4.5 {
            mmi_pga
        } else if mmi_pgv > 5.5 {
            mmi_pgv
        } else {
            0.5 * (mmi_pga + mmi_pgv)
        }
        .clamp(1.0, 10.0);
        let mmi_level = mmi.round() as u8;
        let i_a = 3.17 * (pga / 100.0).log10() + 6.59;
        let i_v = 3.0 * (pgv / 100.0).log10() + 9.77;
        let csis = if i_a >= 6.0 && i_v >= 6.0 {
            i_v
        } else {
            0.5 * (i_a + i_v)
        }
        .clamp(1.0, 12.0);
        let csis_level = (csis + 0.5).floor() as u8;
        vec![
            (
                IntensityScale::Cwa,
                reading(cwa_value, INTENSITY_STEPS[cwa_step].into(), cwa_step as u8),
            ),
            (
                IntensityScale::CwaOld,
                reading(cwa_value, old.to_string(), old as u8),
            ),
            (
                IntensityScale::Jma,
                reading(jma_value, INTENSITY_STEPS[jma_step].into(), jma_step as u8),
            ),
            (IntensityScale::Lpgm, reading(sva, lpgm.to_string(), lpgm)),
            (
                IntensityScale::Mmi,
                reading(mmi, roman(mmi_level), mmi_level),
            ),
            (
                IntensityScale::Csis,
                reading(csis, roman(csis_level), csis_level),
            ),
        ]
    }

    fn station(
        code: &str,
        lat: f64,
        lon: f64,
        scale: IntensityScale,
        pga: f64,
    ) -> IntensityStationInput {
        let pgv = pga / 6.0;
        let reading = readings(pga, pgv)
            .into_iter()
            .find(|(s, _)| *s == scale)
            .map(|(_, r)| r)
            .expect("every scale");
        IntensityStationInput {
            code: code.into(),
            name: String::new(),
            lat,
            lon,
            reading,
            pga_gal: pga,
            pgv_cm_s: pgv,
        }
    }

    /// A station's site factor: a stable ±0.2 in log10 from its code.
    fn site(code: &str) -> f64 {
        let h = code.bytes().fold(2_166_136_261_u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(16_777_619)
        });
        (f64::from(h % 1000) / 1000.0 - 0.5) * 0.4
    }

    /// PGA (gal) at `km` hypocentral distance from a magnitude `mag` event.
    fn pga_at(mag: f64, km: f64, code: &str) -> f64 {
        10f64.powf(0.5 * mag - 1.45 * (km + 10.0).log10() + 1.65 + site(code))
    }

    /// The GDMS stations' readings on `scale` of an event at `(lat, lon)`,
    /// `depth` km, magnitude `mag`, those within `reach_km`.
    fn shaken(
        scale: IntensityScale,
        (lat, lon, depth, mag): (f64, f64, f64, f64),
        reach_km: f64,
    ) -> Vec<IntensityStationInput> {
        gdms_stations()
            .into_iter()
            .filter_map(|(code, slat, slon)| {
                let epi = haversine_km(lat, lon, slat, slon);
                (epi <= reach_km).then(|| {
                    let hypo = (epi * epi + depth * depth).sqrt();
                    station(&code, slat, slon, scale, pga_at(mag, hypo, &code))
                })
            })
            .collect()
    }

    const HUALIEN: (f64, f64, f64, f64) = (23.86, 121.65, 15.5, 6.4);
    const CHIAYI: (f64, f64, f64, f64) = (23.42, 120.62, 9.0, 5.1);

    fn hualien_event() -> IntensityEventInput {
        IntensityEventInput {
            origin_time_str: "2026-12-13 17:39:06.87 (UTC+8)".into(),
            lat: HUALIEN.0,
            lon: HUALIEN.1,
            depth_km: HUALIEN.2,
            depth_fixed: false,
            depth_source: DepthSource::Free,
            place_override: None,
            magnitude: Some(MagnitudeInput {
                label: "ML".into(),
                value: HUALIEN.3,
                uncertainty: Some(0.12),
                stations: Some(42),
                preferred: true,
                lower_bound: false,
                inaccurate: false,
            }),
        }
    }

    /// The Hualien event on `scale`, every GDMS station read.
    fn hualien(scale: IntensityScale) -> IntensityReportInput {
        let stations = shaken(scale, HUALIEN, 1000.0);
        IntensityReportInput {
            scale,
            window_str: "2026-12-13 17:38:50 – 17:41:50 (UTC+8)".into(),
            measured: stations.len(),
            total: stations.len() + 7,
            stations,
            event: Some(hualien_event()),
            app_version: "26w51b".into(),
        }
    }

    /// A smaller event near Chiayi with no event located: the stations
    /// within 110 km.
    fn chiayi_window(scale: IntensityScale) -> IntensityReportInput {
        let stations = shaken(scale, CHIAYI, 110.0);
        IntensityReportInput {
            scale,
            window_str: "2026-12-20 03:12:00 – 03:14:00 (UTC+8)".into(),
            measured: stations.len(),
            total: stations.len() + 3,
            stations,
            event: None,
            app_version: "26w51b".into(),
        }
    }

    fn decode(png: &[u8]) -> Pixmap {
        let pixmap = Pixmap::decode_png(png).expect("the PNG decodes");
        assert_eq!(
            (pixmap.width(), pixmap.height()),
            (super::super::WIDTH, super::super::HEIGHT)
        );
        pixmap
    }

    /// The colour of `p` at `(x, y)`, `0xRRGGBB`.
    fn pixel(p: &Pixmap, x: f32, y: f32) -> u32 {
        let c = p
            .pixel(x.floor() as u32, y.floor() as u32)
            .expect("on the image")
            .demultiply();
        (u32::from(c.red()) << 16) | (u32::from(c.green()) << 8) | u32::from(c.blue())
    }

    /// Every scale renders, with and without an event, in both themes.
    #[test]
    fn every_scale_renders_in_both_themes() {
        let fonts = test_fonts();
        for scale in IntensityScale::ALL {
            for theme in [Theme::Dark, Theme::Light] {
                for input in [hualien(scale), chiayi_window(scale)] {
                    let png = render_intensity_report(&input, theme, &fonts)
                        .unwrap_or_else(|e| panic!("{scale:?} {theme:?}: {e}"));
                    decode(&png);
                }
            }
        }
    }

    /// A station of class 5弱 is drawn in that class's colour at its mark,
    /// on either theme.
    #[test]
    fn a_5_minus_station_shows_its_colour() {
        let fonts = test_fonts();
        let mut input = chiayi_window(IntensityScale::Cwa);
        input.stations = vec![
            station("TW.FIVE", 23.70, 121.00, IntensityScale::Cwa, 100.0),
            station("TW.WEAK", 24.30, 120.70, IntensityScale::Cwa, 3.0),
        ];
        assert_eq!(input.stations[0].reading.class, "5-");
        let plan = plan(&input);
        let m = plan
            .marks
            .iter()
            .find(|m| input.stations[m.station].code == "TW.FIVE")
            .expect("the station is drawn");
        assert_eq!(m.mark.label, "5⁻");
        for theme in [Theme::Dark, Theme::Light] {
            let p = decode(&render_intensity_report(&input, theme, &fonts).expect("render"));
            for (dx, dy) in [(0.0, 8.0), (0.0, -8.5), (-8.5, 0.0), (8.5, 0.0)] {
                assert_eq!(
                    pixel(&p, m.x + dx, m.y + dy),
                    0xff9600,
                    "{theme:?} ({dx}, {dy})"
                );
            }
        }
    }

    /// Where two marks overlap, the higher class is on top, whichever comes
    /// first in the input.
    #[test]
    fn higher_classes_are_drawn_on_top() {
        let fonts = test_fonts();
        let low = station("TW.LOW", 23.70, 121.00, IntensityScale::Cwa, 10.0);
        let high = station("TW.HIGH", 23.70, 121.00, IntensityScale::Cwa, 400.0);
        let other = station("TW.FAR", 24.40, 120.80, IntensityScale::Cwa, 1.5);
        assert_eq!(low.reading.class, "3");
        assert_eq!(high.reading.class, "6-");
        for order in [
            vec![low.clone(), high.clone(), other.clone()],
            vec![high.clone(), low.clone(), other.clone()],
        ] {
            let mut input = chiayi_window(IntensityScale::Cwa);
            input.stations = order;
            let plan = plan(&input);
            let ranks: Vec<i32> = plan.marks.iter().map(|m| m.mark.rank).collect();
            assert!(ranks.windows(2).all(|w| w[0] <= w[1]), "{ranks:?}");
            let m = plan.marks.last().expect("marks");
            assert_eq!(input.stations[m.station].code, "TW.HIGH");
            let p = decode(&render_intensity_report(&input, Theme::Dark, &fonts).expect("render"));
            assert_eq!(pixel(&p, m.x, m.y + 8.0), 0xff0000);
        }
    }

    /// The maximum is the station of the highest class, then the higher
    /// value; it heads the table, and names the title when no event is
    /// located.
    #[test]
    fn the_maximum_names_the_strongest_station() {
        let fonts = test_fonts();
        let basemap = Basemap::embedded().expect("basemap");
        let mut input = chiayi_window(IntensityScale::Cwa);
        input.stations = vec![
            station("TW.A", 23.40, 120.40, IntensityScale::Cwa, 30.0),
            station("TW.B", 23.98, 121.60, IntensityScale::Cwa, 120.0),
            station("TW.C", 24.10, 120.70, IntensityScale::Cwa, 95.0),
            station("TW.D", 22.70, 121.10, IntensityScale::Cwa, 0.5),
        ];
        // B and C are both 5弱 (PGV 20 and 15.8 cm/s): B reads higher.
        assert_eq!(input.stations[1].reading.class, "5-");
        assert_eq!(input.stations[2].reading.class, "5-");
        let plan = plan(&input);
        let order: Vec<&str> = plan
            .ranked
            .iter()
            .map(|&i| input.stations[i].code.as_str())
            .collect();
        assert_eq!(order, ["TW.B", "TW.C", "TW.A", "TW.D"]);
        let top = &input.stations[plan.ranked[0]];
        assert_eq!(
            title_place(&input, &plan, basemap),
            basemap
                .describe_taiwan_place(top.lon, top.lat)
                .expect("in Taiwan")
        );
        // Below the first step: the grey dot's count; 5弱 holds two.
        assert_eq!(plan.counts[0], 1);
        assert_eq!(plan.counts[5], 2);
        assert_eq!(plan.counts.iter().sum::<usize>(), 4);
        // With an event, the title is the epicentre's.
        input.event = Some(hualien_event());
        let plan = super::plan(&input);
        assert_eq!(
            title_place(&input, &plan, basemap),
            basemap
                .describe_taiwan_place(HUALIEN.1, HUALIEN.0)
                .expect("in Taiwan")
        );
        render_intensity_report(&input, Theme::Light, &fonts).expect("render");
    }

    /// Outlying islands do not shrink the network: the map frames the
    /// core, and counts the rest as off the map; the strongest station is
    /// always framed, and a handful of stations are all framed.
    #[test]
    fn the_map_frames_the_core_of_the_network() {
        let input = hualien(IntensityScale::Cwa);
        let dongsha = input
            .stations
            .iter()
            .position(|s| s.lat < 21.0 && s.lon < 117.5)
            .expect("Dongsha is a GDMS station");
        let plan = plan(&input);
        assert!(plan.off_map > 0);
        assert!(plan.off_map * 50 < input.stations.len(), "{}", plan.off_map);
        assert!(plan.marks.iter().all(|m| m.station != dongsha));
        assert_eq!(plan.marks.len() + plan.off_map, input.stations.len());
        let strongest = plan.ranked[0];
        assert!(plan.marks.iter().any(|m| m.station == strongest));

        // The strongest station is framed even when it is the outlier.
        let mut lifted = input.clone();
        lifted.stations[dongsha] = station("TW.DONG", 20.70, 116.72, IntensityScale::Cwa, 900.0);
        let plan = super::plan(&lifted);
        assert_eq!(plan.ranked[0], dongsha);
        assert!(plan.marks.iter().any(|m| m.station == dongsha));

        // Below CORE_MIN_STATIONS every station is framed.
        let mut few = input.clone();
        few.stations = vec![
            station("TW.A", 23.90, 121.60, IntensityScale::Cwa, 120.0),
            station("TW.B", 26.15, 119.95, IntensityScale::Cwa, 3.0),
            station("TW.C", 20.70, 116.72, IntensityScale::Cwa, 1.0),
        ];
        let plan = super::plan(&few);
        assert_eq!((plan.marks.len(), plan.off_map), (3, 0));
    }

    /// Outside Taiwan the image still frames the stations; the title falls
    /// back on coordinates.
    #[test]
    fn stations_outside_taiwan_fall_back_on_coordinates() {
        let fonts = test_fonts();
        let basemap = Basemap::embedded().expect("basemap");
        let mut input = chiayi_window(IntensityScale::Mmi);
        input.stations = vec![
            station("CI.PASC", 34.17, -118.19, IntensityScale::Mmi, 60.0),
            station("CI.USC", 34.02, -118.29, IntensityScale::Mmi, 20.0),
        ];
        let plan = plan(&input);
        assert_eq!(plan.marks.len(), 2);
        assert!(title_place(&input, &plan, basemap).contains("°N"));
        decode(&render_intensity_report(&input, Theme::Dark, &fonts).expect("render"));
    }

    /// A station without a name shows its township, one whose name is only
    /// another code (TSMIP's) shows both, a real name stands alone.
    #[test]
    fn a_code_for_a_name_keeps_the_township() {
        let basemap = Basemap::embedded().expect("basemap");
        let named = |name: &str, lat: f64, lon: f64| {
            let mut s = station("TW.F049", lat, lon, IntensityScale::Cwa, 100.0);
            s.name = name.into();
            station_name(&s, basemap)
        };
        let township = named("", 23.98, 121.60);
        assert!(township.starts_with("花蓮縣"), "{township}");
        assert_eq!(named("HWA049", 23.98, 121.60), format!("HWA049 {township}"));
        assert_eq!(named("HWA049", 10.0, 150.0), "HWA049");
        assert_eq!(named("Hualien", 23.98, 121.60), "Hualien");
        assert_eq!(named("", 10.0, 150.0), words::NONE);
    }

    /// Nothing measured on the scale: an error, not an empty image.
    #[test]
    fn no_station_is_an_error() {
        let mut input = hualien(IntensityScale::Cwa);
        input.stations.clear();
        assert_eq!(
            render_intensity_report(&input, Theme::Dark, &test_fonts()),
            Err(labels::NO_STATIONS.to_string())
        );
    }

    /// The faces cover every literal the image prints, the scales' names
    /// and methods, and the class labels.
    #[test]
    fn the_faces_cover_every_literal() {
        let fonts = test_fonts();
        let mut missing: BTreeSet<char> = BTreeSet::new();
        let mut texts: Vec<String> = labels::ALL.iter().map(|s| s.to_string()).collect();
        for scale in IntensityScale::ALL {
            texts.extend([scale.name(), scale.method(), scale.value_title()].map(String::from));
        }
        for text in texts {
            for ch in text.chars().filter(|c| !c.is_whitespace()) {
                let covered = fonts.covers(crate::text::Weight::Regular, ch)
                    || fonts.covers(crate::text::Weight::Bold, ch);
                if !covered {
                    missing.insert(ch);
                }
            }
        }
        let missing: String = missing.into_iter().collect();
        assert!(missing.is_empty(), "no face has: {missing}");
        // The superscript signs of 5⁻ 5⁺ 6⁻ 6⁺ come from the bold face.
        assert!(fonts.covers(crate::text::Weight::Bold, '⁻'));
        assert!(fonts.covers(crate::text::Weight::Bold, '⁺'));
    }

    /// Sample PNGs, written to `QN_REPORT_DUMP_DIR` when it is set.
    #[test]
    fn writes_sample_pngs() {
        let Some(dir) = std::env::var_os("QN_REPORT_DUMP_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).expect("create the dump directory");
        let fonts = test_fonts();
        let samples = [
            (
                "intensity_cwa_dark",
                hualien(IntensityScale::Cwa),
                Theme::Dark,
            ),
            (
                "intensity_cwa_old_dark",
                hualien(IntensityScale::CwaOld),
                Theme::Dark,
            ),
            (
                "intensity_jma_dark",
                hualien(IntensityScale::Jma),
                Theme::Dark,
            ),
            (
                "intensity_mmi_dark",
                hualien(IntensityScale::Mmi),
                Theme::Dark,
            ),
            (
                "intensity_lpgm_dark",
                hualien(IntensityScale::Lpgm),
                Theme::Dark,
            ),
            (
                "intensity_csis_dark",
                hualien(IntensityScale::Csis),
                Theme::Dark,
            ),
            (
                "intensity_cwa_light",
                hualien(IntensityScale::Cwa),
                Theme::Light,
            ),
            (
                "intensity_mmi_light",
                hualien(IntensityScale::Mmi),
                Theme::Light,
            ),
            (
                "intensity_cwa_no_event_dark",
                chiayi_window(IntensityScale::Cwa),
                Theme::Dark,
            ),
            (
                "intensity_jma_no_event_light",
                chiayi_window(IntensityScale::Jma),
                Theme::Light,
            ),
        ];
        for (name, input, theme) in samples {
            let png = render_intensity_report(&input, theme, &fonts).expect("render");
            std::fs::write(dir.join(format!("{name}.png")), png).expect("write the PNG");
        }
    }
}
