//! Pure-Rust TrueType glyph outline renderer onto [`tiny_skia::Pixmap`] using
//! a fallback chain of `ttf-parser` faces (no C dependencies).

use tiny_skia::{Color, FillRule, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};
use ttf_parser::{Face, GlyphId, OutlineBuilder};

/// Owned TrueType font bytes in fallback priority order (`Send + Sync`).
pub struct Fonts {
    faces: Vec<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub size: f32,
    pub color: Color,
    pub primary: usize,
    pub tracking: f32,
}

impl Style {
    pub fn new(size: f32, color: Color) -> Self {
        Self {
            size,
            color,
            primary: 0,
            tracking: 0.0,
        }
    }

    pub fn primary(mut self, idx: usize) -> Self {
        self.primary = idx;
        self
    }

    pub fn tracking(mut self, px: f32) -> Self {
        self.tracking = px;
        self
    }
}

impl Fonts {
    pub fn new(faces: Vec<Vec<u8>>) -> Result<Self, String> {
        let valid: Vec<Vec<u8>> = faces
            .into_iter()
            .filter(|b| Face::parse(b, 0).is_ok())
            .collect();
        if valid.is_empty() {
            return Err("no valid TrueType fonts supplied".into());
        }
        Ok(Self { faces: valid })
    }

    fn parse_faces(&self) -> Vec<Option<Face<'_>>> {
        self.faces.iter().map(|b| Face::parse(b, 0).ok()).collect()
    }

    pub fn measure(&self, text: &str, style: &Style) -> f32 {
        let faces = self.parse_faces();
        walk(&faces, text, 0.0, 0.0, style, None)
    }

    /// Truncates `text` with `…` so its rendered width does not exceed `max_w`.
    pub fn fit_text(&self, text: &str, max_w: f32, style: &Style) -> String {
        if self.measure(text, style) <= max_w {
            return text.to_string();
        }
        let mut out = String::new();
        for ch in text.chars() {
            let mut trial = out.clone();
            trial.push(ch);
            trial.push('…');
            if self.measure(&trial, style) > max_w {
                break;
            }
            out.push(ch);
        }
        out.push('…');
        out
    }

    pub fn draw(
        &self,
        pixmap: &mut Pixmap,
        text: &str,
        x: f32,
        baseline: f32,
        align: Align,
        style: &Style,
    ) -> f32 {
        let faces = self.parse_faces();
        let width = walk(&faces, text, 0.0, 0.0, style, None);
        if let Some(path) = outline_at(&faces, text, anchor_x(x, width, align), baseline, style) {
            let mut paint = Paint::default();
            paint.set_color(style.color);
            paint.anti_alias = true;
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        width
    }

    pub fn draw_mid(
        &self,
        pixmap: &mut Pixmap,
        text: &str,
        x: f32,
        mid_y: f32,
        align: Align,
        style: &Style,
    ) -> f32 {
        let faces = self.parse_faces();
        let cap = cap_height_of(&faces, style);
        let baseline = mid_y + cap * 0.5;
        let width = walk(&faces, text, 0.0, 0.0, style, None);
        if let Some(path) = outline_at(&faces, text, anchor_x(x, width, align), baseline, style) {
            let mut paint = Paint::default();
            paint.set_color(style.color);
            paint.anti_alias = true;
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        width
    }

    /// Draws text with a crisp halo stroke underneath (great for map station labels).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_halo(
        &self,
        pixmap: &mut Pixmap,
        text: &str,
        x: f32,
        baseline: f32,
        align: Align,
        style: &Style,
        halo: Color,
        halo_width: f32,
    ) -> f32 {
        let faces = self.parse_faces();
        let width = walk(&faces, text, 0.0, 0.0, style, None);
        if let Some(path) = outline_at(&faces, text, anchor_x(x, width, align), baseline, style) {
            let mut hp = Paint::default();
            hp.set_color(halo);
            hp.anti_alias = true;
            let stroke = Stroke {
                width: halo_width,
                line_join: tiny_skia::LineJoin::Round,
                line_cap: tiny_skia::LineCap::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &hp, &stroke, Transform::identity(), None);

            let mut fp = Paint::default();
            fp.set_color(style.color);
            fp.anti_alias = true;
            pixmap.fill_path(&path, &fp, FillRule::Winding, Transform::identity(), None);
        }
        width
    }
}

fn anchor_x(x: f32, width: f32, align: Align) -> f32 {
    match align {
        Align::Left => x,
        Align::Center => x - width * 0.5,
        Align::Right => x - width,
    }
}

fn resolved_primary(len: usize, primary: usize) -> usize {
    if primary < len { primary } else { 0 }
}

fn glyph_id_at(faces: &[Option<Face<'_>>], index: usize, ch: char) -> Option<GlyphId> {
    let face = faces.get(index)?.as_ref()?;
    let id = face.glyph_index(ch)?;
    (id.0 != 0).then_some(id)
}

fn find_glyph(faces: &[Option<Face<'_>>], ch: char, primary: usize) -> Option<(usize, GlyphId)> {
    let len = faces.len();
    if len == 0 {
        return None;
    }
    let p = resolved_primary(len, primary);
    if let Some(id) = glyph_id_at(faces, p, ch) {
        return Some((p, id));
    }
    for idx in 0..len {
        if idx != p
            && let Some(id) = glyph_id_at(faces, idx, ch)
        {
            return Some((idx, id));
        }
    }
    None
}

fn em_scale(face: &Face<'_>, size: f32) -> f32 {
    size / f32::from(face.units_per_em())
}

fn cap_height_of(faces: &[Option<Face<'_>>], style: &Style) -> f32 {
    let p = resolved_primary(faces.len(), style.primary);
    let Some(face) = faces.get(p).and_then(|s| s.as_ref()) else {
        return style.size * 0.72;
    };
    let scale = em_scale(face, style.size);
    if let Some(h) = face.capital_height()
        && h > 0
    {
        return f32::from(h) * scale;
    }
    style.size * 0.72
}

fn outline_at(
    faces: &[Option<Face<'_>>],
    text: &str,
    left: f32,
    baseline: f32,
    style: &Style,
) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let _ = walk(faces, text, left, baseline, style, Some(&mut pb));
    pb.finish()
}

fn walk(
    faces: &[Option<Face<'_>>],
    text: &str,
    left: f32,
    baseline: f32,
    style: &Style,
    mut pb: Option<&mut PathBuilder>,
) -> f32 {
    let mut pen = left;
    let mut width = 0.0;
    let mut started = false;
    for ch in text.chars() {
        if matches!(ch, '\u{FE00}'..='\u{FE0F}' | '\u{200B}'..='\u{200D}') {
            continue;
        }
        if started {
            pen += style.tracking;
            width += style.tracking;
        }
        started = true;
        let adv = match find_glyph(faces, ch, style.primary) {
            Some((idx, gid)) => {
                if let Some(face) = faces.get(idx).and_then(|s| s.as_ref()) {
                    let scale = em_scale(face, style.size);
                    if !ch.is_whitespace()
                        && let Some(builder) = pb.as_deref_mut()
                    {
                        let mut sink = OutlineSink {
                            builder,
                            scale,
                            origin_x: pen,
                            baseline,
                        };
                        let _ = face.outline_glyph(gid, &mut sink);
                    }
                    face.glyph_hor_advance(gid)
                        .map(|u| f32::from(u) * scale)
                        .unwrap_or(0.0)
                } else {
                    style.size * 0.5
                }
            }
            None => style.size * 0.5,
        };
        pen += adv;
        width += adv;
    }
    width
}

struct OutlineSink<'a> {
    builder: &'a mut PathBuilder,
    scale: f32,
    origin_x: f32,
    baseline: f32,
}

impl OutlineSink<'_> {
    fn pt(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.origin_x + x * self.scale,
            self.baseline - y * self.scale,
        )
    }
}

impl OutlineBuilder for OutlineSink<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (px, py) = self.pt(x, y);
        self.builder.move_to(px, py);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let (px, py) = self.pt(x, y);
        self.builder.line_to(px, py);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (cx, cy) = self.pt(x1, y1);
        let (px, py) = self.pt(x, y);
        self.builder.quad_to(cx, cy, px, py);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (c1x, c1y) = self.pt(x1, y1);
        let (c2x, c2y) = self.pt(x2, y2);
        let (px, py) = self.pt(x, y);
        self.builder.cubic_to(c1x, c1y, c2x, c2y, px, py);
    }

    fn close(&mut self) {
        self.builder.close();
    }
}
