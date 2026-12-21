//! Pure-Rust TrueType glyph outline renderer onto [`tiny_skia::Pixmap`] using
//! a fallback chain of `ttf-parser` faces (no C dependencies).

use tiny_skia::{Color, FillRule, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};
use ttf_parser::{Face, GlyphId, OutlineBuilder};

/// Owned TrueType / OpenType font bytes (`Send + Sync`) with one fallback
/// chain per [`Weight`]: a character is drawn from the first face of the
/// style's chain that has it.
pub struct Fonts {
    faces: Vec<Vec<u8>>,
    /// `faces[..n_regular]` are the regular faces, the rest the bold ones.
    n_regular: usize,
    /// Face indices in fallback order for [`Weight::Regular`].
    regular: Vec<usize>,
    /// Face indices in fallback order for [`Weight::Bold`].
    bold: Vec<usize>,
}

/// The weight a [`Style`] asks for: regular for body text, bold for titles
/// and headline numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Weight {
    #[default]
    Regular,
    Bold,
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
    pub weight: Weight,
    pub tracking: f32,
}

impl Style {
    /// Regular text of `size` px in `color`.
    pub fn new(size: f32, color: Color) -> Self {
        Self {
            size,
            color,
            weight: Weight::Regular,
            tracking: 0.0,
        }
    }

    /// The same style in bold.
    pub fn bold(mut self) -> Self {
        self.weight = Weight::Bold;
        self
    }

    pub fn tracking(mut self, px: f32) -> Self {
        self.tracking = px;
        self
    }
}

impl Fonts {
    /// One fallback chain, `faces` in priority order, for both weights.
    pub fn new(faces: Vec<Vec<u8>>) -> Result<Self, String> {
        Self::with_weights(Vec::new(), faces)
    }

    /// Regular faces for body text and bold faces for titles, each in
    /// priority order. Either list may be empty: a weight with no face of
    /// its own uses the other's. A character missing from every face of a
    /// weight falls back to the other weight's faces.
    pub fn with_weights(regular: Vec<Vec<u8>>, bold: Vec<Vec<u8>>) -> Result<Self, String> {
        let valid = |list: Vec<Vec<u8>>| -> Vec<Vec<u8>> {
            list.into_iter()
                .filter(|b| Face::parse(b, 0).is_ok())
                .collect()
        };
        let regular = valid(regular);
        let bold = valid(bold);
        if regular.is_empty() && bold.is_empty() {
            return Err("no valid TrueType fonts supplied".into());
        }
        let n_regular = regular.len();
        let n_bold = bold.len();
        let regular_idx: Vec<usize> = (0..n_regular).collect();
        let bold_idx: Vec<usize> = (n_regular..n_regular + n_bold).collect();
        let mut faces = regular;
        faces.extend(bold);
        Ok(Self {
            faces,
            n_regular,
            regular: regular_idx.iter().chain(&bold_idx).copied().collect(),
            bold: bold_idx.iter().chain(&regular_idx).copied().collect(),
        })
    }

    /// Whether `weight` has a face of its own, not only the other weight's
    /// faces as fallback.
    pub fn has_own(&self, weight: Weight) -> bool {
        match weight {
            Weight::Regular => self.n_regular > 0,
            Weight::Bold => self.faces.len() > self.n_regular,
        }
    }

    /// Whether the first face of `weight`'s chain has a glyph for `ch`.
    pub fn covers(&self, weight: Weight, ch: char) -> bool {
        let faces = self.parse_faces();
        let chain = self.chain(weight);
        chain
            .first()
            .is_some_and(|&i| glyph_id_at(&faces, i, ch).is_some())
    }

    fn chain(&self, weight: Weight) -> &[usize] {
        match weight {
            Weight::Regular => &self.regular,
            Weight::Bold => &self.bold,
        }
    }

    fn parse_faces(&self) -> Vec<Option<Face<'_>>> {
        self.faces.iter().map(|b| Face::parse(b, 0).ok()).collect()
    }

    pub fn measure(&self, text: &str, style: &Style) -> f32 {
        let faces = self.parse_faces();
        walk(
            &faces,
            self.chain(style.weight),
            text,
            0.0,
            0.0,
            style,
            None,
        )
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
        let width = walk(
            &faces,
            self.chain(style.weight),
            text,
            0.0,
            0.0,
            style,
            None,
        );
        if let Some(path) = outline_at(
            &faces,
            self.chain(style.weight),
            text,
            anchor_x(x, width, align),
            baseline,
            style,
        ) {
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
        let cap = cap_height_of(&faces, self.chain(style.weight), style);
        let baseline = mid_y + cap * 0.5;
        let width = walk(
            &faces,
            self.chain(style.weight),
            text,
            0.0,
            0.0,
            style,
            None,
        );
        if let Some(path) = outline_at(
            &faces,
            self.chain(style.weight),
            text,
            anchor_x(x, width, align),
            baseline,
            style,
        ) {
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

    /// The outline of `text` placed as [`Self::draw_mid`] places it, for a
    /// caller that fills or strokes it under a transform of its own (a
    /// rotated stamp), and its width. `None` when nothing has an outline.
    pub fn outline_mid(
        &self,
        text: &str,
        x: f32,
        mid_y: f32,
        align: Align,
        style: &Style,
    ) -> Option<(Path, f32)> {
        let faces = self.parse_faces();
        let chain = self.chain(style.weight);
        let cap = cap_height_of(&faces, chain, style);
        let width = walk(&faces, chain, text, 0.0, 0.0, style, None);
        let path = outline_at(
            &faces,
            chain,
            text,
            anchor_x(x, width, align),
            mid_y + cap * 0.5,
            style,
        )?;
        Some((path, width))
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
        let width = walk(
            &faces,
            self.chain(style.weight),
            text,
            0.0,
            0.0,
            style,
            None,
        );
        if let Some(path) = outline_at(
            &faces,
            self.chain(style.weight),
            text,
            anchor_x(x, width, align),
            baseline,
            style,
        ) {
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

fn glyph_id_at(faces: &[Option<Face<'_>>], index: usize, ch: char) -> Option<GlyphId> {
    let face = faces.get(index)?.as_ref()?;
    let id = face.glyph_index(ch)?;
    (id.0 != 0).then_some(id)
}

fn find_glyph(faces: &[Option<Face<'_>>], chain: &[usize], ch: char) -> Option<(usize, GlyphId)> {
    chain
        .iter()
        .find_map(|&idx| glyph_id_at(faces, idx, ch).map(|id| (idx, id)))
}

fn em_scale(face: &Face<'_>, size: f32) -> f32 {
    size / f32::from(face.units_per_em())
}

fn cap_height_of(faces: &[Option<Face<'_>>], chain: &[usize], style: &Style) -> f32 {
    let Some(face) = chain
        .first()
        .and_then(|&p| faces.get(p))
        .and_then(|s| s.as_ref())
    else {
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
    chain: &[usize],
    text: &str,
    left: f32,
    baseline: f32,
    style: &Style,
) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let _ = walk(faces, chain, text, left, baseline, style, Some(&mut pb));
    pb.finish()
}

fn walk(
    faces: &[Option<Face<'_>>],
    chain: &[usize],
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
        let adv = match find_glyph(faces, chain, ch) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn font(name: &str) -> Vec<u8> {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/fonts")
            .join(name);
        std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
    }

    /// Each weight draws from its own faces first and falls back to the
    /// other weight's for a character it lacks.
    #[test]
    fn each_weight_draws_from_its_own_faces_first() {
        let fonts = Fonts::with_weights(
            vec![font("NotoSansCJKtc-Regular-subset.otf")],
            vec![font("mplus-2p-bold.ttf")],
        )
        .expect("fonts");
        assert!(fonts.has_own(Weight::Regular) && fonts.has_own(Weight::Bold));
        let regular = Style::new(20.0, Color::BLACK);
        let bold = Style::new(20.0, Color::BLACK).bold();
        assert_eq!(bold.weight, Weight::Bold);
        assert_eq!(regular.weight, Weight::Regular);
        // Different faces: the same text measures differently.
        assert!((fonts.measure("5.2 km", &regular) - fonts.measure("5.2 km", &bold)).abs() > 0.5);
        assert!(fonts.covers(Weight::Regular, '震'));
        assert!(fonts.covers(Weight::Bold, '震'));
        assert!(!fonts.covers(Weight::Regular, '\u{1F600}'));
        // Kana are not in the regular subset: both weights take M+ 2p's.
        assert!(!fonts.covers(Weight::Regular, 'あ'));
        assert_eq!(fonts.measure("あ", &regular), fonts.measure("あ", &bold));
    }

    /// One chain serves both weights; no valid face is an error.
    #[test]
    fn one_chain_serves_both_weights() {
        let fonts = Fonts::new(vec![font("mplus-2p-bold.ttf")]).expect("fonts");
        assert!(!fonts.has_own(Weight::Regular));
        assert!(fonts.has_own(Weight::Bold));
        let regular = Style::new(18.0, Color::BLACK);
        assert_eq!(
            fonts.measure("ML 5.2", &regular),
            fonts.measure("ML 5.2", &regular.bold())
        );
        assert!(Fonts::new(vec![b"not a font".to_vec()]).is_err());
        assert!(Fonts::with_weights(Vec::new(), Vec::new()).is_err());
    }

    /// `outline_mid` lays text out as `draw_mid` does: the same width, a box
    /// round the middle line, and nothing for blank text.
    #[test]
    fn outline_mid_places_text_as_draw_mid_does() {
        let fonts = Fonts::new(vec![font("mplus-2p-bold.ttf")]).expect("fonts");
        let st = Style::new(40.0, Color::BLACK);
        let (path, width) = fonts
            .outline_mid("ABC", 100.0, 50.0, Align::Center, &st)
            .expect("an outline");
        assert_eq!(width, fonts.measure("ABC", &st));
        let b = path.bounds();
        assert!((b.left() + b.width() * 0.5 - 100.0).abs() < 4.0, "{b:?}");
        assert!(b.top() < 50.0 && b.bottom() > 50.0, "{b:?}");
        assert!(
            fonts
                .outline_mid("  ", 0.0, 0.0, Align::Left, &st)
                .is_none()
        );
    }

    /// `fit_text` keeps text that fits and cuts the rest with `…`.
    #[test]
    fn fit_text_cuts_with_an_ellipsis() {
        let fonts = Fonts::new(vec![font("mplus-2p-bold.ttf")]).expect("fonts");
        let st = Style::new(16.0, Color::BLACK);
        assert_eq!(fonts.fit_text("NACB", 200.0, &st), "NACB");
        let cut = fonts.fit_text("TW-PS-H14 3-D regional model", 80.0, &st);
        assert!(cut.ends_with('…'));
        assert!(fonts.measure(&cut, &st) <= 80.0);
    }
}
