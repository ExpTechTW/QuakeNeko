//! The maps of the picture and the keys to their colours.

use tiny_skia::{Color, PathBuilder, Pixmap};

use super::super::{alpha, kept_tick_labels};
use super::canvas::{Box4, Canvas, Look, dashed, grown, inside, polyline, solid};
use super::colour::{
    COAST_CLASSES, COAST_LIMITS, Ramp, SPEED_KNOTS, Stops, coast_class, coast_colour, field_colour,
    height_knots, knot_position, ramp_at, stops,
};
use super::field::{Net, Raster, Thin, Where, bounds, length};
use super::view::{
    Bounds, View, auxiliary_plane, double_couple, draw_coastlines, draw_land, fault_corners,
    graticule, near, scale_bar, top_depth_km,
};
use super::words;
use super::{Facts, TsunamiGridInput, TsunamiReportInput};
use crate::basemap::Basemap;
use crate::beachball::draw_beachball;
use crate::render::rects_overlap;
use crate::text::{Align, Style};

/// The sizes of everything on a map: the main one is also read when the picture
/// is shown small.
#[derive(Clone, Copy)]
struct Sizes {
    label: f32,
    degree: f32,
    line: f32,
    /// Radius of a coast mark of the lowest class, and what each class adds.
    coast: (f32, f32),
    star: f32,
    tooth: f32,
}

const MAIN: Sizes = Sizes {
    label: 24.0,
    degree: 19.0,
    line: 2.0,
    coast: (2.4, 1.15),
    star: 20.0,
    tooth: 12.0,
};
const SMALL: Sizes = Sizes {
    label: 18.0,
    degree: 16.0,
    line: 1.5,
    coast: (2.2, 0.9),
    star: 14.0,
    tooth: 8.0,
};

/// Boxes that are taken, so that labels keep clear of each other.
struct Taken {
    boxes: Vec<Box4>,
    frame: Box4,
    /// Squares of [`COAST_SQUARE`] pixels with a coast mark, row by row: names go
    /// there last.
    coast: Vec<bool>,
    columns: usize,
}

const COAST_SQUARE: f32 = 10.0;

impl Taken {
    fn free(&self, b: Box4) -> bool {
        inside(b, self.frame) && !self.boxes.iter().any(|&o| rects_overlap(b, o))
    }

    fn take(&mut self, b: Box4) {
        self.boxes.push(b);
    }

    fn mark_coast(&mut self, points: &[(f32, f32)]) {
        let rows = (self.frame[3] / COAST_SQUARE) as usize + 2;
        self.columns = (self.frame[2] / COAST_SQUARE) as usize + 2;
        self.coast = vec![false; rows * self.columns];
        for &(x, y) in points {
            let k = (y / COAST_SQUARE) as usize * self.columns + (x / COAST_SQUARE) as usize;
            if let Some(square) = self.coast.get_mut(k) {
                *square = true;
            }
        }
    }

    fn on_coast(&self, b: Box4) -> bool {
        let square = |v: f32| (v.max(0.0) / COAST_SQUARE) as usize;
        (square(b[1])..=square(b[3])).any(|j| {
            (square(b[0])..=square(b[2])).any(|i| {
                let k = j * self.columns + i;
                i < self.columns && self.coast.get(k).copied().unwrap_or(false)
            })
        })
    }
}

/// One map while it is drawn.
struct Map<'a, 'c> {
    c: Canvas<'c>,
    input: &'a TsunamiReportInput<'a>,
    view: View,
    size: Sizes,
    taken: Taken,
    /// Texts of the graticule and where they start; drawn last.
    degrees: Vec<(String, f32, f32, Align)>,
}

/// A contour line with its level.
type Traced<'l> = (&'l Level, Vec<(f32, f32)>);

const EDGE: f32 = 8.0;

impl<'a, 'c> Map<'a, 'c> {
    fn new(look: Look<'c>, input: &'a TsunamiReportInput<'a>, view: View, size: Sizes) -> Self {
        let frame = view.frame();
        Self {
            c: Canvas::new(look, view.w, view.h),
            input,
            view,
            size,
            taken: Taken {
                boxes: Vec::new(),
                frame: grown(frame, -EDGE),
                coast: Vec::new(),
                columns: 0,
            },
            degrees: Vec::new(),
        }
    }

    /// The field with its contour lines, the land over them, what is drawn on
    /// land, the graticule and the scale bar.
    fn ground(
        &mut self,
        field: Option<Pixmap>,
        lines: &[Traced<'_>],
        on_land: Option<Pixmap>,
    ) -> Result<(), String> {
        let map = Basemap::embedded()?;
        if let Some(image) = field {
            self.c.image(0, 0, image);
        }
        let lines_on_land = on_land.is_some();
        if !lines_on_land {
            self.lines(lines);
        }
        draw_land(&mut self.c, map, &self.view);
        if let Some(image) = on_land {
            self.c.image(0, 0, image);
        }
        if lines_on_land {
            self.lines(lines);
        }
        draw_coastlines(&mut self.c, map, &self.view);

        let pal = self.c.look.pal;
        let (w, h) = (self.view.w, self.view.h);
        let g = graticule(&self.view, f64::from(self.size.label) * 7.0);
        let ink = alpha(pal.fg, 0.16);
        for (x, _) in &g.meridians {
            self.c.line((*x, 0.0), (*x, h), ink, solid(1.0));
        }
        for (y, _) in &g.parallels {
            self.c.line((0.0, *y), (w, *y), ink, solid(1.0));
        }
        // The scale bar needs its corner; the degrees keep clear of it.
        self.scale();
        let st = Style::new(self.size.degree, pal.map_text);
        let base = EDGE + st.size;
        for (y, text) in &g.parallels {
            let area = self
                .c
                .text_area(text, EDGE + 2.0, y - 5.0, Align::Left, &st);
            if self.taken.free(area) && area[1] > base + 8.0 {
                self.degrees
                    .push((text.clone(), EDGE + 2.0, y - 5.0, Align::Left));
                self.taken.take(grown(area, 3.0));
            }
        }
        for (x, text) in &g.meridians {
            let area = self.c.text_area(text, *x, base, Align::Center, &st);
            if self.taken.free(area) {
                self.degrees.push((text.clone(), *x, base, Align::Center));
                self.taken.take(grown(area, 3.0));
            }
        }
        Ok(())
    }

    /// The scale bar with north, in the lower left corner.
    fn scale(&mut self) {
        let pal = self.c.look.pal;
        let b = self.view.bounds();
        let (_, lat) = self.view.lonlat(self.view.w * 0.5, self.view.h * 0.5);
        let most = (self.view.w * 0.2).min(300.0);
        let (km, px) = scale_bar(&self.view, lat, most);
        let mut text = format!("{} km", words::grouped(km as u64));
        // Mercator: one bar cannot hold for a map from the tropics to the pole.
        if b.north - b.south > 15.0 {
            let side = if lat < 0.0 { 'S' } else { 'N' };
            text = format!("{text}（{:.0}°{side} 處）", lat.abs());
        }
        let st = Style::new(self.size.degree, pal.fg);
        let north = 30.0;
        let plate_w = north + px.max(self.c.measure(&text, &st)) + 28.0;
        let plate_h = st.size + 32.0;
        let bottom = self.view.h - EDGE;
        let plate = [EDGE, bottom - plate_h, EDGE + plate_w, bottom];
        self.c.round_rect(plate, 4.0, alpha(pal.panel, 0.86));
        let x = plate[0] + 14.0 + north;
        let y = plate[3] - 14.0;
        self.c.rect([x, y - 4.0, x + px, y + 4.0], pal.fg);
        self.c
            .rect([x + px * 0.5, y - 2.0, x + px - 2.0, y + 2.0], pal.panel);
        self.c.text(&text, x, y - 12.0, Align::Left, &st);
        let ax = plate[0] + 12.0 + north * 0.35;
        let arrow = [
            (ax, y - 16.0),
            (ax + 8.0, y + 5.0),
            (ax, y - 1.0),
            (ax - 8.0, y + 5.0),
        ];
        self.c.fill(polyline(&arrow, true), pal.fg);
        self.c.text(
            "N",
            ax,
            y - 20.0,
            Align::Center,
            &Style::new(self.size.degree * 0.85, pal.fg).bold(),
        );
        self.taken.take(grown(plate, 4.0));
    }

    /// The outlines of the grids; the outer one only when its edge is in sight.
    fn grids(&mut self) {
        let pal = self.c.look.pal;
        for (_, b) in self.grid_outlines() {
            let corners = [(b[0], b[1]), (b[2], b[1]), (b[2], b[3]), (b[0], b[3])];
            let path = polyline(&corners, true);
            self.c
                .stroke(path.clone(), alpha(pal.halo, 0.7), solid(4.0));
            self.c.stroke(path, pal.map_text, dashed(1.8, 12.0, 7.0));
        }
    }

    fn grid_outlines(&self) -> Vec<(u32, Box4)> {
        let edge = grown(self.view.frame(), -3.0);
        self.input
            .grids
            .iter()
            .map(|g| (g.cells_per_degree, self.view.outline(&bounds(g))))
            .filter(|(_, b)| !inside(edge, *b))
            .collect()
    }

    /// The cell size beside each outline.
    fn grid_names(&mut self) {
        let st = Style::new(self.size.degree, self.c.look.pal.map_text).bold();
        for (per_degree, b) in self.grid_outlines() {
            let (up, down) = (b[1] - 7.0, b[3] + st.size + 3.0);
            let spots = [
                (b[0] + 4.0, up, Align::Left),
                (b[2] - 4.0, up, Align::Right),
                (b[0] + 4.0, down, Align::Left),
                (b[2] - 4.0, down, Align::Right),
                (b[2] - 8.0, b[1] + st.size + 5.0, Align::Right),
                (b[0] + 8.0, b[3] - 8.0, Align::Left),
            ];
            self.label(&words::cell(per_degree), &spots, &st);
        }
    }

    /// Draws a text at the first free spot, on the coast only when there is no
    /// other; whether there was one.
    fn label(&mut self, text: &str, spots: &[(f32, f32, Align)], st: &Style) -> bool {
        for coast in [false, true] {
            for &(x, y, align) in spots {
                let area = self.c.text_area(text, x, y, align, st);
                if self.taken.free(area) && (coast || !self.taken.on_coast(area)) {
                    self.c.halo(text, x, y, align, st);
                    self.taken.take(grown(area, 4.0));
                    return true;
                }
            }
        }
        false
    }

    fn lines(&mut self, lines: &[Traced<'_>]) {
        let pal = self.c.look.pal;
        for (level, line) in lines {
            let width = self.size.line * level.weight;
            let path = polyline(line, false);
            self.c
                .stroke(path.clone(), alpha(pal.halo, 0.55), solid(width + 2.2));
            let stroke = if level.dashed {
                dashed(width, 8.0, 5.0)
            } else {
                solid(width)
            };
            self.c.stroke(path, alpha(pal.map_text, 0.92), stroke);
        }
    }

    /// Names the lines where there is room; after everything that takes room.
    fn line_names(&mut self, lines: &[Traced<'_>]) {
        let st = Style::new(self.size.label, self.c.look.pal.map_text).bold();
        for (level, line) in lines {
            self.name_line(&level.text, line, &st);
        }
    }

    /// Writes `text` on a line, again every 900 pixels.
    fn name_line(&mut self, text: &str, line: &[(f32, f32)], st: &Style) {
        let whole = length(line);
        let half = self.c.measure(text, st) * 0.5;
        // The middle first, then outwards.
        let mut stops: Vec<f32> = (0..((whole / 24.0) as usize).min(400))
            .map(|k| k as f32 * 24.0 + 12.0)
            .collect();
        stops.sort_by(|a, b| (a - whole * 0.5).abs().total_cmp(&(b - whole * 0.5).abs()));
        let mut named: Vec<f32> = Vec::new();
        for s in stops {
            if named.iter().any(|n| (n - s).abs() < 900.0) {
                continue;
            }
            let Some((x, y)) = along(line, s) else {
                continue;
            };
            let area = [x - half, y - st.size * 0.55, x + half, y + st.size * 0.55];
            if self.taken.free(grown(area, 6.0)) && !self.taken.on_coast(area) {
                self.c.halo(text, x, y + st.size * 0.36, Align::Center, st);
                self.taken.take(grown(area, 14.0));
                named.push(s);
            }
        }
    }

    /// The coast in classes, higher ones on top. Points that fall on one spot
    /// show the highest.
    fn coast(&mut self) -> Vec<(f32, f32)> {
        let pal = self.c.look.pal;
        let gap = self.size.coast.0 * 1.6;
        let columns = (self.view.w / gap).ceil() as usize + 1;
        let rows = (self.view.h / gap).ceil() as usize + 1;
        let mut spots: Vec<Option<(f32, f32, f32)>> = vec![None; columns * rows];
        for p in &self.input.coast {
            let (x, y) = self.view.px(p.lon, p.lat);
            if !p.height_m.is_finite() || !self.view.shows((x, y), 0.0) {
                continue;
            }
            let k = (y / gap) as usize * columns + (x / gap) as usize;
            if spots[k].is_none_or(|s| s.2 < p.height_m) {
                spots[k] = Some((x, y, p.height_m));
            }
        }
        let mut classes: Vec<Vec<(f32, f32)>> = vec![Vec::new(); COAST_CLASSES];
        for (x, y, h) in spots.into_iter().flatten() {
            classes[coast_class(f64::from(h))].push((x, y));
        }
        for (class, points) in classes.iter().enumerate() {
            let r = self.size.coast.0 + self.size.coast.1 * class as f32;
            let dots = |r: f32| {
                let mut pb = PathBuilder::new();
                for &(x, y) in points {
                    pb.push_circle(x, y, r);
                }
                pb.finish()
            };
            match coast_colour(class, self.c.look.theme) {
                Some(color) => {
                    self.c.fill(dots(r + 1.3), alpha(pal.fg, 0.6));
                    self.c.fill(dots(r), color);
                }
                None => {
                    self.c.fill(dots(r), pal.sea);
                    self.c.stroke(dots(r), pal.muted, solid(1.2));
                }
            }
        }
        let points: Vec<(f32, f32)> = classes.into_iter().flatten().collect();
        self.taken.mark_coast(&points);
        points
    }

    /// The fault as seen from above; the upper edge is thick and has teeth on the
    /// side to which the fault dips.
    fn fault(&mut self) {
        let accent = self.c.look.pal.accent;
        let halo = alpha(self.c.look.pal.halo, 0.85);
        let few = self.input.faults.len() <= 4;
        let mut tops = Vec::new();
        for f in &self.input.faults {
            let corners = fault_corners(f).map(|(lon, lat)| self.view.px(lon, lat));
            let path = polyline(&corners, true);
            let width = self.size.line * if few { 1.0 } else { 0.6 };
            self.c
                .fill(path.clone(), alpha(accent, if few { 0.10 } else { 0.05 }));
            self.c.stroke(path.clone(), halo, solid(width + 3.0));
            self.c.stroke(path, accent, solid(width));
            tops.push(corners);
        }
        for c in tops {
            let edge = polyline(&c[..2], false);
            let width = self.size.line * if few { 2.4 } else { 1.4 };
            self.c.stroke(edge.clone(), halo, solid(width + 3.0));
            self.c.stroke(edge, accent, solid(width));
            if few {
                self.teeth(c);
            }
        }
    }

    fn teeth(&mut self, c: [(f32, f32); 4]) {
        let (dx, dy) = (c[1].0 - c[0].0, c[1].1 - c[0].1);
        let long = dx.hypot(dy);
        let deep = (c[3].0 - c[0].0).hypot(c[3].1 - c[0].1);
        let size = self.size.tooth.min(long / 5.0);
        if size < 2.0 {
            return;
        }
        let (ux, uy) = (dx / long, dy / long);
        // A vertical fault has no other side on the map; its teeth are left out.
        if deep < 1.0 {
            return;
        }
        let (vx, vy) = ((c[3].0 - c[0].0) / deep, (c[3].1 - c[0].1) / deep);
        let n = ((long / (size * 4.5)) as usize).max(2);
        for k in 0..n {
            let s = (k as f32 + 0.5) / n as f32 * long;
            let (x, y) = (c[0].0 + ux * s, c[0].1 + uy * s);
            let tooth = [
                (x - ux * size * 0.6, y - uy * size * 0.6),
                (x + ux * size * 0.6, y + uy * size * 0.6),
                (x + vx * size, y + vy * size),
            ];
            let accent = self.c.look.pal.accent;
            self.c.fill(polyline(&tooth, true), accent);
        }
    }

    fn star(&mut self) {
        let (x, y) = self.view.px(self.input.event.lon, self.input.event.lat);
        if !self.view.shows((x, y), 4.0) {
            return;
        }
        let r = self.size.star;
        star(&mut self.c, x, y, r);
        self.taken.take([x - r, y - r, x + r, y + r]);
    }

    /// The numbered gauges, and the others as plain marks.
    fn gauges(&mut self, numbered: &[usize], coast: &[(f32, f32)], plain: bool) {
        let pal = self.c.look.pal;
        let st = Style::new(self.size.label * 0.84, pal.fg).bold();
        let mark = self.size.label * 0.26;
        if plain {
            for (k, g) in self.input.gauges.iter().enumerate() {
                let p = self.view.px(g.lon, g.lat);
                if !numbered.contains(&k) && self.view.shows(p, 4.0) {
                    self.c.circle(p.0, p.1, mark * 0.8 + 1.5, pal.fg);
                    self.c.circle(p.0, p.1, mark * 0.8 - 0.5, pal.background);
                }
            }
        }
        let places: Vec<(usize, (f32, f32))> = numbered
            .iter()
            .enumerate()
            .map(|(n, &k)| {
                let g = &self.input.gauges[k];
                (n + 1, self.view.px(g.lon, g.lat))
            })
            .filter(|(_, p)| self.view.shows(*p, 4.0))
            .collect();
        for &(_, (x, y)) in &places {
            self.taken.take([x - mark, y - mark, x + mark, y + mark]);
        }
        let mut tags = Vec::new();
        for &(n, (x, y)) in &places {
            let text = n.to_string();
            let (w, h) = (self.c.measure(&text, &st) + 14.0, st.size + 9.0);
            let mut best: Option<(f32, Box4)> = None;
            for ring in 0..9 {
                let far = 24.0 + ring as f32 * 17.0;
                for step in 0..16 {
                    let a = std::f32::consts::TAU * (step as f32 + 0.5) / 16.0;
                    let (cx, cy) = (x + a.cos() * (far + w * 0.3), y + a.sin() * far);
                    let area = [cx - w * 0.5, cy - h * 0.5, cx + w * 0.5, cy + h * 0.5];
                    if !self.taken.free(grown(area, 2.0)) {
                        continue;
                    }
                    let covered = coast
                        .iter()
                        .filter(|p| {
                            p.0 > area[0] && p.0 < area[2] && p.1 > area[1] && p.1 < area[3]
                        })
                        .count();
                    let cost = far + covered as f32 * 9.0;
                    if best.is_none_or(|b| cost < b.0) {
                        best = Some((cost, area));
                    }
                }
            }
            if let Some((_, area)) = best {
                self.taken.take(area);
                tags.push((text, (x, y), area));
            }
        }
        for (_, (x, y), area) in &tags {
            let to = ((area[0] + area[2]) * 0.5, (area[1] + area[3]) * 0.5);
            self.c.line((*x, *y), to, pal.halo, solid(4.0));
            self.c.line((*x, *y), to, pal.fg, solid(1.6));
        }
        for &(_, (x, y)) in &places {
            self.c.circle(x, y, mark + 2.0, pal.background);
            self.c.circle(x, y, mark, pal.fg);
        }
        for (text, _, area) in tags {
            number_tag(&mut self.c, area, &text, &st);
        }
    }

    /// The mechanism beside the source, where it hides least of the coast.
    fn beachball(&mut self, coast: &[(f32, f32)]) {
        let Some((tensor, planes)) = mechanism(self.input) else {
            return;
        };
        let at = self.view.px(self.input.event.lon, self.input.event.lat);
        if !self.view.shows(at, 4.0) {
            return;
        }
        let corners: Vec<(f32, f32)> = self
            .input
            .faults
            .iter()
            .flat_map(fault_corners)
            .map(|(lon, lat)| self.view.px(lon, lat))
            .collect();
        let r = 44.0;
        let mut best: Option<(f32, (f32, f32))> = None;
        for ring in 0..8 {
            let far = r + 50.0 + ring as f32 * 34.0;
            for step in 0..24 {
                let a = std::f32::consts::TAU * step as f32 / 24.0;
                let (x, y) = (at.0 + a.cos() * far, at.1 + a.sin() * far);
                let area = [x - r, y - r, x + r, y + r];
                if !self.taken.free(grown(area, 6.0)) {
                    continue;
                }
                let covered = coast
                    .iter()
                    .filter(|p| (p.0 - x).hypot(p.1 - y) < r + 8.0)
                    .count();
                let on_fault = self
                    .input
                    .faults
                    .iter()
                    .enumerate()
                    .filter(|(k, _)| covers(&corners[k * 4..k * 4 + 4], (x, y), r))
                    .count();
                let cost = far + covered as f32 * 12.0 + on_fault.min(1) as f32 * 220.0;
                if best.is_none_or(|b| cost < b.0) {
                    best = Some((cost, (x, y)));
                }
            }
        }
        let Some((_, (x, y))) = best else {
            return;
        };
        let pal = self.c.look.pal;
        // From the rim of the star, which is drawn already.
        let far = (x - at.0).hypot(y - at.1);
        let f = self.size.star / far;
        let rim = (at.0 + (x - at.0) * f, at.1 + (y - at.1) * f);
        self.c.line(rim, (x, y), pal.halo, solid(5.0));
        self.c.line(rim, (x, y), pal.accent, solid(2.0));
        ball(&mut self.c, x, y, r, tensor, planes);
        self.taken.take([x - r, y - r, x + r, y + r]);
    }

    /// A ring round a place and its value.
    fn peak(&mut self, at: (f64, f64), text: &str) {
        let (x, y) = self.view.px(at.0, at.1);
        if !self.view.shows((x, y), 6.0) {
            return;
        }
        let pal = self.c.look.pal;
        let r = self.size.label * 0.5;
        let ring = || PathBuilder::from_circle(x, y, r);
        self.c.stroke(ring(), pal.halo, solid(5.0));
        self.c.stroke(ring(), pal.fg, solid(2.2));
        let st = Style::new(self.size.label, pal.map_text).bold();
        let (dx, dy) = (r + 8.0, st.size * 0.36);
        let mut spots = Vec::new();
        for up in [0.0, -1.0, 1.0, -2.0, 2.0, -3.0, 3.0] {
            let y = y + dy + up * st.size * 1.25;
            spots.push((x + dx, y, Align::Left));
            spots.push((x - dx, y, Align::Right));
        }
        self.label(text, &spots, &st);
        self.taken.take([x - r, y - r, x + r, y + r]);
    }

    /// Why the map shows nothing.
    fn empty(&mut self, text: &str) {
        let pal = self.c.look.pal;
        let st = Style::new(self.size.label, pal.fg).bold();
        let (x, y) = (self.view.w * 0.5, self.view.h * 0.25);
        let area = self.c.text_area(text, x, y, Align::Center, &st);
        self.c
            .round_rect(grown(area, 9.0), 4.0, alpha(pal.panel, 0.86));
        self.c.text(text, x, y, Align::Center, &st);
        self.taken.take(grown(area, 9.0));
    }

    fn finish(mut self) -> Canvas<'c> {
        let st = Style::new(self.size.degree, self.c.look.pal.map_text);
        for (text, x, y, align) in &self.degrees {
            self.c.halo(text, *x, *y, *align, &st);
        }
        let frame = self.view.frame();
        let border = self.c.look.pal.border;
        self.c.frame(frame, 0.0, border, 1.0);
        self.c
    }
}

struct Level {
    value: f32,
    text: String,
    weight: f32,
    dashed: bool,
}

/// The lines of a net at some levels, long ones first: they are the ones a
/// reader follows. Those shorter than `shortest` pixels are left out.
fn trace<'l>(net: &Net, levels: &'l [Level], shortest: f32) -> Vec<Traced<'l>> {
    let mut out: Vec<Traced<'l>> = levels
        .iter()
        .flat_map(|level| {
            net.contour(level.value)
                .into_iter()
                .map(move |l| (level, l))
        })
        .filter(|(_, line)| length(line) >= shortest)
        .collect();
    out.sort_by(|a, b| length(&b.1).total_cmp(&length(&a.1)));
    out
}

/// The point `s` pixels along a line.
fn along(line: &[(f32, f32)], s: f32) -> Option<(f32, f32)> {
    let mut left = s;
    for w in line.windows(2) {
        let d = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
        if left <= d && d > 0.0 {
            let f = left / d;
            return Some((
                w[0].0 + (w[1].0 - w[0].0) * f,
                w[0].1 + (w[1].1 - w[0].1) * f,
            ));
        }
        left -= d;
    }
    None
}

/// Whether a disc touches a four-cornered area.
fn covers(corners: &[(f32, f32)], (x, y): (f32, f32), r: f32) -> bool {
    let n = corners.len();
    let mut within = true;
    let mut sign = 0.0f32;
    for k in 0..n {
        let (a, b) = (corners[k], corners[(k + 1) % n]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let long = dx.hypot(dy).max(1e-3);
        let side = (dx * (y - a.1) - dy * (x - a.0)) / long;
        if sign == 0.0 {
            sign = 1.0f32.copysign(side);
        } else if side * sign < 0.0 {
            within = false;
        }
        let t = (((x - a.0) * dx + (y - a.1) * dy) / (long * long)).clamp(0.0, 1.0);
        if (x - a.0 - dx * t).hypot(y - a.1 - dy * t) < r {
            return true;
        }
    }
    within
}

/// Strike and dip of two nodal planes.
type Planes = [(f64, f64); 2];

/// The moment tensor of all faults together, and the nodal planes when there is
/// one mechanism.
pub(super) fn mechanism(input: &TsunamiReportInput<'_>) -> Option<([f64; 6], Option<Planes>)> {
    let first = input.faults.first()?;
    let mut sum = [0.0; 6];
    for f in &input.faults {
        let m0 = f.length_km * f.width_km * f.slip_m;
        for (s, m) in sum.iter_mut().zip(double_couple(f.strike, f.dip, f.rake)) {
            *s += m * m0;
        }
    }
    let one = input
        .faults
        .iter()
        .all(|f| (f.strike, f.dip, f.rake) == (first.strike, first.dip, first.rake));
    let planes = one.then(|| {
        [
            (first.strike, first.dip),
            auxiliary_plane(first.strike, first.dip, first.rake),
        ]
    });
    let usable = sum.iter().all(|v| v.is_finite()) && sum.iter().any(|v| v.abs() > 0.0);
    usable.then_some((sum, planes))
}

fn ball(c: &mut Canvas<'_>, x: f32, y: f32, r: f32, tensor: [f64; 6], planes: Option<Planes>) {
    let size = (r * 2.0 + 8.0).ceil();
    let Some(mut image) = Pixmap::new(size as u32, size as u32) else {
        return;
    };
    let middle = size * 0.5;
    draw_beachball(
        &mut image,
        middle,
        middle,
        r,
        tensor,
        planes.map(|p| p[0]),
        planes.map(|p| p[1]),
        &c.look.pal.beachball(),
    );
    c.circle(x, y, r + 2.5, c.look.pal.panel);
    c.image(
        (x - middle).round() as i32,
        (y - middle).round() as i32,
        image,
    );
}

fn star(c: &mut Canvas<'_>, x: f32, y: f32, r: f32) {
    let points: Vec<(f32, f32)> = (0..10)
        .map(|k| {
            let r = if k % 2 == 0 { r } else { r * 0.45 };
            let a = std::f32::consts::PI * (k as f32 / 5.0 - 0.5);
            (x + r * a.cos(), y + r * a.sin())
        })
        .collect();
    let path = polyline(&points, true);
    c.stroke(path.clone(), c.look.pal.background, solid(r * 0.3 + 1.0));
    c.fill(path, c.look.pal.accent);
}

/// The plate with the number of a gauge.
pub(super) fn number_tag(c: &mut Canvas<'_>, b: Box4, text: &str, st: &Style) {
    let pal = c.look.pal;
    let r = (b[3] - b[1]) * 0.5;
    c.round_rect(grown(b, 1.5), r + 1.5, pal.background);
    c.round_rect(b, r, pal.raised);
    c.frame(b, r, pal.fg, 1.6);
    let y = (b[1] + b[3]) * 0.5 + st.size * 0.36;
    c.text(text, (b[0] + b[2]) * 0.5, y, Align::Center, st);
}

// =============================================================================
// Which map shows what
// =============================================================================

/// The part of the sea that the main map shows: the outer grid.
pub(super) fn whole(input: &TsunamiReportInput<'_>) -> Bounds {
    match input.grids.first() {
        Some(g) => bounds(g),
        None => Bounds::point(input.event.lon, input.event.lat).around(3.0),
    }
}

/// The main map.
pub(super) fn main_map<'c>(
    look: Look<'c>,
    input: &TsunamiReportInput<'_>,
    facts: &Facts,
    w: f32,
    h: f32,
) -> Result<Canvas<'c>, String> {
    let view = View::fit(&whole(input), w, h, 0.0);
    let mut m = Map::new(look, input, view, MAIN);
    let height = Raster::new(
        &input.grids,
        |g| g.max_eta,
        &view,
        Thin::Strongest,
        Where::Sea,
    );
    let ramp = stops(Ramp::Height, look.theme);
    let knots = facts.height_knots;
    let image = height.paint(&view, |v| {
        Some(field_colour(&ramp, knot_position(knots, f64::from(v))?))
    });
    let arrival = Raster::new(
        &input.grids,
        |g| g.arrival_s,
        &view,
        Thin::Earliest,
        Where::Sea,
    );
    let levels = isochrones(facts);
    let lines = trace(&arrival.net(&view, 5.0, 3), &levels, 90.0);
    m.ground(image, &lines, None)?;
    m.grids();
    let coast = m.coast();
    m.fault();
    m.star();
    m.gauges(&facts.numbered, &coast, true);
    m.beachball(&coast);
    if let Some(p) = facts.highest_coast.map(|k| &input.coast[k]) {
        let text = format!("{} m", words::figures(f64::from(p.height_m)));
        m.peak((p.lon, p.lat), &text);
    }
    m.grid_names();
    m.line_names(&lines);
    Ok(m.finish())
}

fn isochrones(facts: &Facts) -> Vec<Level> {
    let step = facts.arrival_step;
    (1..)
        .map(|k| f64::from(k) * step)
        .take_while(|t| *t < facts.latest_arrival)
        .map(|t| Level {
            value: t as f32,
            text: words::after(t),
            // Whole hours stand out among shorter steps.
            weight: if step < 3600.0 && (t / 3600.0).fract().abs() < 1e-6 {
                1.5
            } else {
                0.9
            },
            dashed: false,
        })
        .collect()
}

/// A small map with its title and its key.
pub(super) struct Panel {
    pub title: &'static str,
    pub note: String,
    pub kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Uplift,
    Initial,
    Arrival,
    Speed,
    Coast,
}

/// The small maps this run has something for, the ones beside a narrow main map
/// first.
pub(super) fn panels(input: &TsunamiReportInput<'_>, facts: &Facts) -> Vec<Panel> {
    if input.grids.is_empty() {
        return Vec::new();
    }
    let extremes = |r: (f64, f64)| {
        format!(
            "最高 {} m，最低 {} m",
            words::signed(r.1),
            words::signed(r.0)
        )
    };
    let mut out = vec![Panel {
        title: words::UPLIFT,
        note: extremes(facts.uplift),
        kind: Kind::Uplift,
    }];
    if let Some((g, _)) = facts.coast_view {
        let cell = words::cell(input.grids[g].cells_per_degree);
        out.push(Panel {
            title: words::COAST,
            note: format!("網格 {cell}"),
            kind: Kind::Coast,
        });
    }
    out.push(Panel {
        title: words::INITIAL,
        note: extremes(facts.initial),
        kind: Kind::Initial,
    });
    out.push(Panel {
        title: words::ARRIVAL,
        note: format!("水位變化首次達 {} m", words::knot(input.arrival_m)),
        kind: Kind::Arrival,
    });
    out.push(Panel {
        title: words::SPEED,
        note: format!("最大 {} m/s", words::figures(facts.fastest)),
        kind: Kind::Speed,
    });
    out
}

const PANEL_TITLE: f32 = 24.0;
const PANEL_HEAD: f32 = 42.0;
pub(super) const KEY_H: f32 = 84.0;

/// Draws a small map of `w` × `h` pixels in all.
pub(super) fn panel<'c>(
    look: Look<'c>,
    input: &TsunamiReportInput<'_>,
    facts: &Facts,
    panel: &Panel,
    w: f32,
    h: f32,
) -> Result<Canvas<'c>, String> {
    let mut c = Canvas::new(look, w, h);
    let pal = look.pal;
    let title = Style::new(PANEL_TITLE, pal.fg).bold();
    let x = c.text(panel.title, 0.0, 26.0, Align::Left, &title) + 16.0;
    c.text(
        &panel.note,
        x,
        26.0,
        Align::Left,
        &Style::new(18.0, pal.muted),
    );

    let map_h = h - PANEL_HEAD - KEY_H;
    let map = small_map(look, input, facts, panel.kind, w, map_h)?;
    c.insert(0.0, PANEL_HEAD, &map, pal.sea)?;
    let key = match panel.kind {
        Kind::Uplift => Key::sides(words::KEY_UPLIFT, facts.uplift),
        Kind::Initial => Key::sides(words::KEY_INITIAL, facts.initial),
        Kind::Arrival => Key::Bands {
            step: facts.arrival_step,
            count: bands(facts),
            last: facts.last_arrival,
        },
        Kind::Speed => Key::Knots {
            title: words::KEY_SPEED,
            note: words::KEY_NOTE_SPEED,
            knots: &SPEED_KNOTS,
            highest: facts.fastest,
        },
        Kind::Coast => Key::height(facts),
    };
    key.draw(&mut c, 0.0, h - KEY_H + 6.0, w);
    Ok(c)
}

fn small_map<'c>(
    look: Look<'c>,
    input: &TsunamiReportInput<'_>,
    facts: &Facts,
    kind: Kind,
    w: f32,
    h: f32,
) -> Result<Canvas<'c>, String> {
    let theme = look.theme;
    let height = stops(Ramp::Height, theme);
    match kind {
        Kind::Uplift | Kind::Initial => {
            let view = View::fit(&facts.source_view, w, h, 20.0);
            let grids = &input.grids;
            // The ground moves under land too; the surface is that of the sea.
            let floor = kind == Kind::Uplift;
            let (raster, range) = if floor {
                let r = Raster::new(
                    grids,
                    |g| g.uplift,
                    &view,
                    Thin::Strongest,
                    Where::Everywhere,
                );
                (r, facts.uplift)
            } else {
                let r = Raster::new(grids, |g| g.initial, &view, Thin::Strongest, Where::Sea);
                (r, facts.initial)
            };
            let knots = height_knots(range.1.max(-range.0));
            let (up, down) = (stops(Ramp::Up, theme), stops(Ramp::Down, theme));
            let image = raster.paint(&view, |v| {
                let t = knot_position(knots, f64::from(v.abs()))?;
                Some(field_colour(if v > 0.0 { &up } else { &down }, t))
            });
            let (under, over) = if floor { (None, image) } else { (image, None) };
            let mut m = Map::new(look, input, view, SMALL);
            let levels = heights(range);
            let lines = trace(&raster.net(&view, 4.0, 1), &levels, 60.0);
            m.ground(under, &lines, over)?;
            m.fault();
            m.star();
            m.edge_depths();
            m.line_names(&lines);
            Ok(m.finish())
        }
        Kind::Arrival => {
            let view = View::fit(&whole(input), w, h, 0.0);
            let raster = Raster::new(
                &input.grids,
                |g| g.arrival_s,
                &view,
                Thin::Earliest,
                Where::Sea,
            );
            let ramp = stops(Ramp::Arrival, theme);
            let n = bands(facts);
            let image = raster.paint(&view, |v| {
                Some(band_colour(&ramp, f64::from(v), facts.arrival_step, n))
            });
            let mut m = Map::new(look, input, view, SMALL);
            let levels = isochrones(facts);
            let lines = trace(&raster.net(&view, 4.0, 2), &levels, 70.0);
            m.ground(image, &lines, None)?;
            m.grids();
            m.star();
            m.line_names(&lines);
            if !input.grids[0].arrival_s.iter().any(|v| v.is_finite()) {
                m.empty(&format!("沒有格點達 {} m", words::knot(input.arrival_m)));
            }
            Ok(m.finish())
        }
        Kind::Speed => {
            let view = View::fit(&whole(input), w, h, 0.0);
            let raster = Raster::new(
                &input.grids,
                |g| g.max_speed,
                &view,
                Thin::Strongest,
                Where::Sea,
            );
            let image = raster.paint(&view, |v| {
                Some(field_colour(
                    &height,
                    knot_position(&SPEED_KNOTS, f64::from(v))?,
                ))
            });
            let mut m = Map::new(look, input, view, SMALL);
            m.ground(image, &[], None)?;
            m.grids();
            m.star();
            if facts.fastest < SPEED_KNOTS[0] {
                m.empty(&format!("全部低於 {} m/s", words::knot(SPEED_KNOTS[0])));
            }
            Ok(m.finish())
        }
        Kind::Coast => {
            let area = facts.coast_view.map_or(facts.source_view, |v| v.1);
            let view = View::fit(&area, w, h, 0.0);
            let knots = facts.height_knots;
            let paint = |place: Where| {
                Raster::new(&input.grids, |g| g.max_eta, &view, Thin::Strongest, place)
                    .paint(&view, |v| {
                        Some(field_colour(&height, knot_position(knots, f64::from(v))?))
                    })
            };
            let flooded = input.model.inundation.then(|| paint(Where::Land)).flatten();
            let mut m = Map::new(look, input, view, SMALL);
            m.ground(paint(Where::Sea), &[], flooded)?;
            m.grids();
            let coast = m.coast();
            m.star();
            m.gauges(&facts.numbered, &coast, true);
            if let Some(p) = facts.highest_coast.map(|k| &input.coast[k]) {
                let text = format!("{} m", words::figures(f64::from(p.height_m)));
                m.peak((p.lon, p.lat), &text);
            }
            Ok(m.finish())
        }
    }
}

impl Map<'_, '_> {
    /// How deep the upper and the lower edge of the fault are.
    fn edge_depths(&mut self) {
        let [f] = self.input.faults[..] else {
            return;
        };
        let c = fault_corners(&f).map(|(lon, lat)| self.view.px(lon, lat));
        let top = top_depth_km(&f);
        let bottom = top + f.width_km * f.dip.to_radians().sin();
        let st = Style::new(self.size.degree + 1.0, self.c.look.pal.map_text).bold();
        let middle = |a: usize, b: usize| ((c[a].0 + c[b].0) * 0.5, (c[a].1 + c[b].1) * 0.5);
        let (up, low) = (middle(0, 1), middle(2, 3));
        let far = (low.0 - up.0).hypot(low.1 - up.1).max(1.0);
        let (dx, dy) = ((low.0 - up.0) / far, (low.1 - up.1) / far);
        for (at, side, text) in [
            (up, -1.0, format!("上緣深 {} km", words::number(top, 1))),
            (low, 1.0, format!("下緣深 {} km", words::number(bottom, 1))),
        ] {
            let align = if dx * side > 0.35 {
                Align::Left
            } else if dx * side < -0.35 {
                Align::Right
            } else {
                Align::Center
            };
            let spots: Vec<(f32, f32, Align)> = [14.0, 26.0, 40.0, 60.0]
                .iter()
                .map(|d| {
                    let y = at.1 + dy * side * (d + st.size * 0.4) + st.size * 0.36;
                    (at.0 + dx * side * d, y, align)
                })
                .collect();
            self.label(&text, &spots, &st);
        }
    }
}

/// Levels of the contour lines of a height between `low` and `high`: round
/// steps, at most seven to a side.
fn heights((low, high): (f64, f64)) -> Vec<Level> {
    let most = high.max(-low);
    if !(most.is_finite() && most > 1e-4) {
        return Vec::new();
    }
    let step = round_step(most / 7.0);
    let decimals = (-step.log10().floor()).max(0.0) as usize;
    let count = (most / step).ceil() as i32;
    (-count..=count)
        .filter(|&k| k != 0)
        .map(|k| f64::from(k) * step)
        .filter(|v| *v > low && *v < high)
        .map(|v| Level {
            value: v as f32,
            text: if v > 0.0 {
                format!("+{v:.decimals$}")
            } else {
                words::number(v, decimals)
            },
            weight: 1.0,
            dashed: v < 0.0,
        })
        .collect()
}

/// The next step of 1, 2 or 5 times a power of ten that is not below `v`.
pub(super) fn round_step(v: f64) -> f64 {
    let ten = 10f64.powf(v.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|k| k * ten)
        .find(|s| *s >= v * (1.0 - 1e-9))
        .unwrap_or(10.0 * ten)
}

/// Bands of the map of arrivals.
fn bands(facts: &Facts) -> usize {
    ((facts.latest_arrival / facts.arrival_step).ceil() as usize).max(1)
}

fn band_colour(ramp: &Stops, seconds: f64, step: f64, count: usize) -> Color {
    let k = ((seconds / step).max(0.0) as usize).min(count - 1);
    let mut c = ramp_at(ramp, k as f64 / (count - 1).max(1) as f64);
    c.set_alpha(0.92);
    c
}

// =============================================================================
// Keys
// =============================================================================

/// What the colours of a map mean.
pub(super) enum Key {
    /// One arm of knots, `highest` the highest value of the field.
    Knots {
        title: &'static str,
        note: &'static str,
        knots: &'static [f64; 8],
        highest: f64,
    },
    /// Down and up from zero.
    Sides {
        title: &'static str,
        note: &'static str,
        knots: &'static [f64; 8],
        range: (f64, f64),
    },
    Bands {
        step: f64,
        count: usize,
        /// The latest arrival; the last band holds what is later than its end.
        last: f64,
    },
}

impl Key {
    pub fn height(facts: &Facts) -> Self {
        Key::Knots {
            title: words::KEY_HEIGHT,
            note: words::knots_note(facts.height_knots),
            knots: facts.height_knots,
            highest: facts.highest_sea.map_or(0.0, |h| h.0),
        }
    }

    fn sides(title: &'static str, range: (f64, f64)) -> Self {
        let knots = height_knots(range.1.max(-range.0));
        Key::Sides {
            title,
            note: words::knots_note(knots),
            knots,
            range,
        }
    }

    /// Draws the key over `w` pixels, [`KEY_H`] high at most.
    pub fn draw(&self, c: &mut Canvas<'_>, x: f32, y: f32, w: f32) {
        let pal = c.look.pal;
        let (title, note) = match self {
            Key::Knots { title, note, .. } | Key::Sides { title, note, .. } => (*title, *note),
            Key::Bands { .. } => (words::KEY_ARRIVAL, words::KEY_NOTE_ARRIVAL),
        };
        let st = Style::new(18.0, pal.fg);
        let small = Style::new(16.0, pal.muted);
        let used = c.text(title, x, y + 16.0, Align::Left, &st);
        let room = w - used - 24.0;
        if c.measure(note, &small) <= room {
            c.text(note, x + w, y + 16.0, Align::Right, &small);
        } else {
            let short = note.split('；').next().unwrap_or(note);
            if c.measure(short, &small) <= room {
                c.text(short, x + w, y + 16.0, Align::Right, &small);
            }
        }
        // (colour at the left end, at the right end, label at the left end)
        let theme = c.look.theme;
        let bar = [x, y + 26.0, x + w, y + 46.0];
        let base = bar[3] + 20.0;
        let mut ticks: Vec<(f32, String)> = Vec::new();
        match self {
            Key::Knots { knots, highest, .. } => {
                let ramp = stops(Ramp::Height, theme);
                let n = shown(knots, *highest);
                let cell = w / (n as f32 + 0.6);
                let x0 = x + cell * 0.6;
                c.rect([x, bar[1], x0, bar[3]], pal.sea);
                gradient(c, [x0, bar[1], bar[2], bar[3]], |t| {
                    field_colour(&ramp, t * n as f64 / 7.0)
                });
                ticks.push((x + cell * 0.3, format!("< {}", words::knot(knots[0]))));
                for (k, v) in knots.iter().enumerate().take(n + 1).skip(1) {
                    ticks.push((x0 + cell * k as f32, words::knot(*v)));
                }
                if *highest > knots[7]
                    && let Some(last) = ticks.last_mut()
                {
                    last.1 = format!("≥ {}", words::knot(knots[7]));
                }
            }
            Key::Sides { knots, range, .. } => {
                let (up, down) = (stops(Ramp::Up, theme), stops(Ramp::Down, theme));
                let (lo, hi) = (shown(knots, -range.0), shown(knots, range.1));
                let cell = w / (lo + hi + 1) as f32;
                let (a, b) = (x + cell * lo as f32, x + cell * (lo + 1) as f32);
                gradient(c, [x, bar[1], a, bar[3]], |t| {
                    field_colour(&down, (1.0 - t) * lo as f64 / 7.0)
                });
                c.rect([a, bar[1], b, bar[3]], pal.sea);
                gradient(c, [b, bar[1], bar[2], bar[3]], |t| {
                    field_colour(&up, t * hi as f64 / 7.0)
                });
                for k in (1..=lo).rev() {
                    ticks.push((a - cell * k as f32, format!("−{}", words::knot(knots[k]))));
                }
                ticks.push(((a + b) * 0.5, format!("±{}", words::knot(knots[0]))));
                for k in 1..=hi {
                    ticks.push((b + cell * k as f32, format!("+{}", words::knot(knots[k]))));
                }
            }
            Key::Bands { step, count, last } => {
                let ramp = stops(Ramp::Arrival, theme);
                // Room for half of the last label.
                let cell = (w - 26.0) / *count as f32;
                for k in 0..*count {
                    let left = x + cell * k as f32;
                    let color = band_colour(&ramp, k as f64 * step, *step, *count);
                    c.rect([left, bar[1], left + cell - 1.0, bar[3]], color);
                }
                for k in 0..=*count {
                    let minutes = (k as f64 * step / 60.0).round() as u64;
                    let more = if k == *count && *last > k as f64 * step {
                        "+"
                    } else {
                        ""
                    };
                    let text = format!("{}:{:02}{more}", minutes / 60, minutes % 60);
                    ticks.push((x + cell * k as f32, text));
                }
            }
        }
        c.frame(bar, 0.0, pal.axis, 1.0);
        let st = Style::new(17.0, pal.fg);
        // Labels stay inside the key and clear of each other.
        let spans: Vec<(f32, f32)> = ticks
            .iter()
            .map(|(at, text)| {
                let width = c.measure(text, &st);
                ((at - width * 0.5).clamp(x, x + w - width), width)
            })
            .collect();
        let kept = kept_tick_labels(&spans, 8.0);
        for (((at, text), (left, _)), keep) in ticks.iter().zip(&spans).zip(kept) {
            if keep {
                let at = at.clamp(bar[0] + 0.5, bar[2] - 0.5);
                c.rect([at - 0.5, bar[3], at + 0.5, bar[3] + 5.0], pal.muted);
                c.text(text, *left, base, Align::Left, &st);
            }
        }
    }
}

/// Intervals of a scale that a key shows: up to the knot above `highest`, two at
/// least.
fn shown(knots: &[f64; 8], highest: f64) -> usize {
    knots
        .iter()
        .position(|k| *k >= highest)
        .unwrap_or(knots.len() - 1)
        .max(2)
}

fn gradient(c: &mut Canvas<'_>, b: Box4, colour: impl Fn(f64) -> Color) {
    let ground = c.look.pal.sea;
    let b = b.map(f32::round);
    c.rect(b, ground);
    let n = (b[2] - b[0]).max(1.0) as usize;
    let Some(mut row) = Pixmap::new(n as u32, (b[3] - b[1]).max(1.0) as u32) else {
        return;
    };
    for (k, px) in row.pixels_mut().iter_mut().enumerate() {
        let t = ((k % n) as f64 + 0.5) / n as f64;
        *px = colour(t).premultiply().to_color_u8();
    }
    c.image(b[0] as i32, b[1] as i32, row);
}

/// The classes of the coast as a row of marks: its width.
pub(super) fn coast_key(c: &mut Canvas<'_>, x: f32, y: f32, w: f32, flooded: bool) {
    let pal = c.look.pal;
    let st = Style::new(18.0, pal.fg);
    let used = c.text(words::KEY_COAST, x, y + 16.0, Align::Left, &st);
    let note = if flooded {
        words::KEY_COAST_FLOODED
    } else {
        words::KEY_COAST_NOTE
    };
    let small = Style::new(16.0, pal.muted);
    if c.measure(note, &small) <= w - used - 24.0 {
        c.text(note, x + w, y + 16.0, Align::Right, &small);
    }
    let cell = w / COAST_CLASSES as f32;
    let st = Style::new(17.0, pal.fg);
    for class in 0..COAST_CLASSES {
        let cx = x + cell * (class as f32 + 0.5);
        coast_mark(
            c,
            cx,
            y + 36.0,
            class,
            MAIN.coast.0 + MAIN.coast.1 * class as f32 + 1.5,
        );
        c.text(&class_text(class), cx, y + 66.0, Align::Center, &st);
    }
}

pub(super) fn coast_mark(c: &mut Canvas<'_>, x: f32, y: f32, class: usize, r: f32) {
    let pal = c.look.pal;
    match coast_colour(class, c.look.theme) {
        Some(color) => {
            c.circle(x, y, r + 1.4, alpha(pal.fg, 0.6));
            c.circle(x, y, r, color);
        }
        None => {
            c.circle(x, y, r, pal.sea);
            c.stroke(PathBuilder::from_circle(x, y, r), pal.muted, solid(1.4));
        }
    }
}

/// `< 0.2`, `1–3`, `> 10`.
pub(super) fn class_text(class: usize) -> String {
    let limit = |k: usize| words::knot(COAST_LIMITS[k]);
    if class == 0 {
        format!("< {}", limit(0))
    } else if class == COAST_LIMITS.len() {
        format!("> {}", limit(class - 1))
    } else {
        format!("{}–{}", limit(class - 1), limit(class))
    }
}

/// A sign of the main map and its meaning.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Sign {
    Star,
    Fault,
    Faults,
    Ball,
    Isochrone,
    Gauge,
    PlainGauge,
    Grid,
    Peak,
}

impl Sign {
    /// The signs that are on the main map of this run.
    pub fn all(input: &TsunamiReportInput<'_>, facts: &Facts) -> Vec<Sign> {
        let mut out = vec![Sign::Star];
        match input.faults.len() {
            0 => {}
            1..=4 => out.push(Sign::Fault),
            _ => out.push(Sign::Faults),
        }
        if mechanism(input).is_some() {
            out.push(Sign::Ball);
        }
        if facts.latest_arrival > facts.arrival_step {
            out.push(Sign::Isochrone);
        }
        if facts.highest_coast.is_some() {
            out.push(Sign::Peak);
        }
        if !facts.numbered.is_empty() {
            out.push(Sign::Gauge);
        }
        if input.gauges.len() > facts.numbered.len() {
            out.push(Sign::PlainGauge);
        }
        // The maps that are wider than the outer grid show its edge too.
        out.push(Sign::Grid);
        out
    }

    pub fn text(self, facts: &Facts) -> String {
        match self {
            Sign::Star => words::HYPOCENTRE.into(),
            Sign::Fault => words::FAULT_TOP.into(),
            Sign::Faults => words::FAULTS_TOP.into(),
            Sign::Ball => words::MECHANISM.into(),
            Sign::Isochrone => format!(
                "{}，每 {}",
                words::ISOCHRONE,
                words::after(facts.arrival_step)
            ),
            Sign::Gauge => words::GAUGE.into(),
            Sign::PlainGauge => words::GAUGE_PLAIN.into(),
            Sign::Grid => words::GRID_OUTLINE.into(),
            Sign::Peak => words::HIGHEST_PLACE.into(),
        }
    }

    /// Draws the sign in the 44 pixels right of `x`, round the middle line `y`.
    pub fn draw(self, c: &mut Canvas<'_>, x: f32, y: f32, input: &TsunamiReportInput<'_>) {
        let pal = c.look.pal;
        let m = x + 22.0;
        match self {
            Sign::Star => star(c, m, y, 13.0),
            Sign::Fault | Sign::Faults => {
                let b = [x + 4.0, y - 9.0, x + 40.0, y + 9.0];
                c.rect(b, alpha(pal.accent, 0.10));
                c.frame(b, 0.0, pal.accent, 1.8);
                c.line((b[0], b[1]), (b[2], b[1]), pal.accent, solid(4.4));
                if self == Sign::Fault {
                    for k in 0..3 {
                        let t = b[0] + 7.0 + k as f32 * 11.0;
                        let tooth = [(t - 4.0, b[1]), (t + 4.0, b[1]), (t, b[1] + 9.0)];
                        c.fill(polyline(&tooth, true), pal.accent);
                    }
                }
            }
            Sign::Ball => {
                if let Some((tensor, planes)) = mechanism(input) {
                    ball(c, m, y, 14.0, tensor, planes);
                }
            }
            Sign::Isochrone => {
                c.line((x + 2.0, y), (x + 42.0, y), pal.halo, solid(5.0));
                c.line((x + 2.0, y), (x + 42.0, y), pal.map_text, solid(2.0));
            }
            Sign::Gauge => {
                let st = Style::new(17.0, pal.fg).bold();
                number_tag(c, [x + 9.0, y - 12.0, x + 35.0, y + 12.0], "1", &st);
            }
            Sign::PlainGauge => {
                c.circle(m, y, 6.5, pal.fg);
                c.circle(m, y, 4.5, pal.background);
            }
            Sign::Grid => {
                let b = [
                    (x + 4.0, y - 9.0),
                    (x + 40.0, y - 9.0),
                    (x + 40.0, y + 9.0),
                    (x + 4.0, y + 9.0),
                ];
                c.stroke(polyline(&b, true), pal.map_text, dashed(1.8, 7.0, 4.0));
            }
            Sign::Peak => {
                c.stroke(PathBuilder::from_circle(m, y, 10.0), pal.fg, solid(2.2));
            }
        }
    }
}

/// The place of the coast map: the finest grid, or without a nested one the
/// surroundings of the highest coast.
pub(super) fn coast_view(
    input: &TsunamiReportInput<'_>,
    highest: Option<usize>,
) -> Option<(usize, Bounds)> {
    let peak = &input.coast[highest?];
    let finest = input.grids.iter().map(|g| g.cells_per_degree).max()?;
    let holds = |g: &TsunamiGridInput<'_>| bounds(g).holds(peak.lon, peak.lat);
    let of_finest = || {
        input
            .grids
            .iter()
            .enumerate()
            .filter(|(_, g)| g.cells_per_degree == finest)
    };
    let (k, g) = of_finest()
        .find(|(_, g)| holds(g))
        .or_else(|| of_finest().next())?;
    if g.parent.is_some() {
        return Some((k, bounds(g)));
    }
    let b = bounds(g);
    let half = ((b.north - b.south) * 0.12).clamp(1.0, 6.0);
    let lon = near(peak.lon, b.middle());
    Some((k, Bounds::point(lon, peak.lat).around(half)))
}
