//! Names on the map, drawn with egui's painter over the GPU layer: township
//! labels from DPIP's baked points, and the street map's place, road, peak,
//! water, airport, POI and house-number names.
//!
//! Placement is first come, first served in priority order (townships first,
//! then places by size, peaks, airports, water, roads, POIs, house numbers);
//! a label that would overlap one already placed (plus padding) is left out,
//! as DPIP's `PointLabelLayer` does. Each label has a halo drawn as the text
//! offset around it in the halo colour.

use std::sync::Arc;

use egui::epaint::TextShape;
use egui::{Color32, FontId, Painter, Pos2, Rect, Vec2, pos2, vec2};

use crate::camera::{Camera, merc_x, merc_y};
use crate::palette::{self, MapPalette, hex};
use crate::store::TileData;
use crate::streets::{StreetGroups, StreetSymbol, SymbolRule};
use crate::town_labels_data::TOWN_LABELS;

/// The most labels placed in one frame.
const MAX_LABELS: usize = 800;
/// Grid cell size for collision tests, logical px.
const CELL: f32 = 64.0;
/// Two road names with the same text are kept at least this far apart, px.
const ROAD_NAME_SPACING: f32 = 220.0;

/// One township label: `(code, name, lat, lon)`.
pub fn town_labels() -> &'static [(u32, &'static str, f64, f64)] {
    TOWN_LABELS
}

/// Placed rectangles bucketed by cell, so a test looks only at its neighbours.
#[derive(Default)]
pub(crate) struct Grid {
    origin: Pos2,
    cols: usize,
    rows: usize,
    cells: Vec<Vec<Rect>>,
    placed: usize,
}

impl Grid {
    /// Clears the grid for a viewport, keeping its allocations.
    pub(crate) fn reset(&mut self, rect: Rect) {
        self.origin = rect.min;
        self.cols = ((rect.width() / CELL).ceil() as usize).max(1);
        self.rows = ((rect.height() / CELL).ceil() as usize).max(1);
        let n = self.cols * self.rows;
        if self.cells.len() < n {
            self.cells.resize_with(n, Vec::new);
        }
        for c in &mut self.cells {
            c.clear();
        }
        self.placed = 0;
    }

    fn range(&self, r: Rect) -> (usize, usize, usize, usize) {
        let f = |v: f32, max: usize| ((v / CELL).floor().max(0.0) as usize).min(max - 1);
        (
            f(r.min.x - self.origin.x, self.cols),
            f(r.max.x - self.origin.x, self.cols),
            f(r.min.y - self.origin.y, self.rows),
            f(r.max.y - self.origin.y, self.rows),
        )
    }

    /// Places `r` unless it overlaps something placed. True when placed.
    pub(crate) fn try_place(&mut self, r: Rect) -> bool {
        if self.placed >= MAX_LABELS {
            return false;
        }
        let (x0, x1, y0, y1) = self.range(r);
        for y in y0..=y1 {
            for x in x0..=x1 {
                if self.cells[y * self.cols + x]
                    .iter()
                    .any(|o| o.intersects(r))
                {
                    return false;
                }
            }
        }
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.cells[y * self.cols + x].push(r);
            }
        }
        self.placed += 1;
        true
    }

    /// How many labels were placed.
    #[cfg(test)]
    pub(crate) fn placed(&self) -> usize {
        self.placed
    }
}

/// Draws `galley` at `pos` (its top-left) with a halo of `halo_width` px.
fn halo_text(
    painter: &Painter,
    pos: Pos2,
    galley: &Arc<egui::Galley>,
    color: Color32,
    halo: Color32,
    halo_width: f32,
    angle: f32,
) {
    if halo_width > 0.0 && halo.a() > 0 {
        const DIRS: [(f32, f32); 8] = [
            (1.0, 0.0),
            (0.707, 0.707),
            (0.0, 1.0),
            (-0.707, 0.707),
            (-1.0, 0.0),
            (-0.707, -0.707),
            (0.0, -1.0),
            (0.707, -0.707),
        ];
        for (dx, dy) in DIRS {
            let shape = TextShape::new(pos + vec2(dx, dy) * halo_width, Arc::clone(galley), halo)
                .with_override_text_color(halo)
                .with_angle(angle);
            painter.add(shape);
        }
    }
    painter.add(
        TextShape::new(pos, Arc::clone(galley), color)
            .with_override_text_color(color)
            .with_angle(angle),
    );
}

/// What the labels need to know about the frame.
pub(crate) struct LabelFrame<'a> {
    pub painter: &'a Painter,
    pub rect: Rect,
    pub camera: &'a Camera,
    pub dark: bool,
}

impl LabelFrame<'_> {
    fn screen(&self, mx: f64, my: f64) -> Pos2 {
        let (x, y) = self.camera.to_screen(mx, my);
        self.rect.min + vec2(x as f32, y as f32)
    }

    fn visible(&self, p: Pos2, margin: f32) -> bool {
        self.rect.expand(margin).contains(p)
    }
}

/// Township labels (zoom ≥ 8.5, fading in to 9.5). Returns how many were drawn.
pub(crate) fn draw_towns(f: &LabelFrame<'_>, palette: &MapPalette, grid: &mut Grid) -> usize {
    let zoom = f.camera.zoom;
    let opacity = palette::town_label_opacity(zoom);
    if opacity <= 0.0 {
        return 0;
    }
    let size = palette::town_label_size(zoom);
    let font = FontId::proportional(size);
    let color = palette.label.gamma_multiply(opacity);
    let halo = palette.label_halo.gamma_multiply(opacity);
    let mut drawn = 0;
    for &(_, name, lat, lon) in TOWN_LABELS {
        let p = f.screen(merc_x(lon), merc_y(lat));
        if !f.visible(p, 60.0) {
            continue;
        }
        let galley = f
            .painter
            .layout_no_wrap(name.to_string(), font.clone(), palette.label);
        let size = galley.size();
        let top_left = p - size / 2.0;
        let r = Rect::from_min_size(top_left, size).expand(palette::LABEL_PADDING);
        if !grid.try_place(r) {
            continue;
        }
        halo_text(
            f.painter,
            top_left,
            &galley,
            color,
            halo,
            palette::TOWN_LABEL_HALO,
            0.0,
        );
        drawn += 1;
    }
    drawn
}

/// The order rules are placed in (first wins a collision).
const PLACEMENT: [SymbolRule; 7] = [
    SymbolRule::Place,
    SymbolRule::Peak,
    SymbolRule::AirportName,
    SymbolRule::WaterName,
    SymbolRule::RoadName,
    SymbolRule::Poi,
    SymbolRule::HouseNumber,
];

/// Per-frame scratch for street labels, reused across frames.
#[derive(Default)]
pub(crate) struct StreetScratch {
    road_names: Vec<(u64, Pos2)>,
}

fn text_hash(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Street-map names from the street tiles drawn this frame. Returns how many.
pub(crate) fn draw_streets(
    f: &LabelFrame<'_>,
    tiles: &[Arc<TileData>],
    groups: StreetGroups,
    grid: &mut Grid,
    scratch: &mut StreetScratch,
) -> usize {
    let zoom = f.camera.zoom;
    scratch.road_names.clear();
    let mut drawn = 0;
    for rule in PLACEMENT {
        if !groups.contains(rule.group()) || zoom < rule.min_zoom() {
            continue;
        }
        let style = rule.text_style(f.dark);
        let (color, halo) = (hex(style.color), hex(style.halo));
        for tile in tiles {
            let (tx, ty, ts) = tile.id.merc_rect();
            for sym in tile.symbols.iter().filter(|s| s.rule == rule) {
                let p = f.screen(tx + f64::from(sym.at.0) * ts, ty + f64::from(sym.at.1) * ts);
                if !f.visible(p, 0.0) {
                    continue;
                }
                if rule == SymbolRule::RoadName {
                    let h = text_hash(&sym.text);
                    if scratch
                        .road_names
                        .iter()
                        .any(|(o, q)| *o == h && q.distance(p) < ROAD_NAME_SPACING)
                    {
                        continue;
                    }
                    if draw_symbol(f, sym, p, color, halo, style, grid) {
                        scratch.road_names.push((h, p));
                        drawn += 1;
                    }
                } else if draw_symbol(f, sym, p, color, halo, style, grid) {
                    drawn += 1;
                }
            }
        }
    }
    drawn
}

fn draw_symbol(
    f: &LabelFrame<'_>,
    sym: &StreetSymbol,
    p: Pos2,
    color: Color32,
    halo: Color32,
    style: crate::streets::TextStyle,
    grid: &mut Grid,
) -> bool {
    let galley = f
        .painter
        .layout_no_wrap(sym.text.clone(), FontId::proportional(sym.size), color);
    let sub = sym.sub.as_ref().map(|s| {
        f.painter
            .layout_no_wrap(s.clone(), FontId::proportional(sym.size * 0.85), color)
    });
    let main = galley.size();
    let sub_size = sub.as_ref().map_or(Vec2::ZERO, |g| g.size());
    let block = vec2(main.x.max(sub_size.x), main.y + sub_size.y);
    let top = if style.anchor_top {
        p.y + style.offset_em * sym.size
    } else {
        p.y - block.y / 2.0
    };
    let angle = sym.angle;
    // The collision box: the rotated block's bounds.
    let (sin, cos) = angle.sin_cos();
    let half = block / 2.0;
    let ext = vec2(
        half.x * cos.abs() + half.y * sin.abs(),
        half.x * sin.abs() + half.y * cos.abs(),
    );
    let centre = pos2(p.x, top + half.y);
    let r = Rect::from_center_size(centre, ext * 2.0).expand(palette::LABEL_PADDING);
    if !grid.try_place(r) {
        return false;
    }
    // TextShape rotates about its top-left: start from the rotated corner.
    let corner = |off: Vec2| centre + vec2(off.x * cos - off.y * sin, off.x * sin + off.y * cos);
    let main_pos = corner(vec2(-main.x / 2.0, -half.y));
    halo_text(
        f.painter,
        main_pos,
        &galley,
        color,
        halo,
        style.halo_width,
        angle,
    );
    if let Some(sub) = &sub {
        let sub_pos = corner(vec2(-sub_size.x / 2.0, -half.y + main.y));
        halo_text(
            f.painter,
            sub_pos,
            sub,
            color,
            halo,
            style.halo_width,
            angle,
        );
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grid_refuses_overlaps_and_accepts_neighbours() {
        let mut g = Grid::default();
        g.reset(Rect::from_min_size(Pos2::ZERO, vec2(500.0, 300.0)));
        let a = Rect::from_min_size(pos2(10.0, 10.0), vec2(100.0, 20.0));
        assert!(g.try_place(a));
        assert!(!g.try_place(a.translate(vec2(50.0, 5.0))));
        assert!(g.try_place(a.translate(vec2(0.0, 30.0))));
        // Off the grid's edges still works (clamped to the border cells).
        assert!(g.try_place(Rect::from_min_size(pos2(-50.0, 280.0), vec2(30.0, 40.0))));
        assert_eq!(g.placed(), 3);
        g.reset(Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0)));
        assert!(g.try_place(a));
    }

    #[test]
    fn township_labels_are_dpips_baked_points() {
        let towns = town_labels();
        assert_eq!(towns.len(), 368);
        let zhongzheng = towns.iter().find(|t| t.0 == 100).unwrap();
        assert_eq!(zhongzheng.1, "中正區");
        assert!((zhongzheng.2 - 25.04021).abs() < 1e-4);
        // Every point is in or around Taiwan, Penghu, Kinmen or Matsu.
        assert!(
            towns
                .iter()
                .all(|t| (21.0..27.0).contains(&t.2) && (118.0..123.0).contains(&t.3))
        );
    }
}
