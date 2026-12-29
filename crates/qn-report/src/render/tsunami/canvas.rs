//! A list of things to draw. The height of the page is known only after its
//! blocks are laid out, so they go on a [`Canvas`] first; [`Canvas::raster`]
//! draws it in bands on several threads.

use rayon::prelude::*;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Path, PathBuilder, Pixmap, PixmapPaint, Stroke, StrokeDash,
    Transform,
};

use super::super::{Palette, Theme, paint, rounded_rect_path};
use crate::text::{Align, Fonts, Style};

/// Left, top, right, bottom.
pub(super) type Box4 = [f32; 4];

pub(super) fn grown(b: Box4, by: f32) -> Box4 {
    [b[0] - by, b[1] - by, b[2] + by, b[3] + by]
}

pub(super) fn inside(inner: Box4, outer: Box4) -> bool {
    inner[0] >= outer[0] && inner[1] >= outer[1] && inner[2] <= outer[2] && inner[3] <= outer[3]
}

enum Op {
    Fill(Path, Color, FillRule),
    Stroke(Path, Color, Stroke),
    Image(i32, i32, Pixmap),
}

/// A text as it was drawn: what the placement of map labels and the layout
/// tests look at.
#[derive(Clone, Debug)]
pub(super) struct Placed {
    pub text: String,
    pub area: Box4,
}

/// What every block needs.
#[derive(Clone, Copy)]
pub(super) struct Look<'a> {
    pub pal: &'a Palette,
    pub fonts: &'a Fonts,
    pub theme: Theme,
}

pub(super) struct Canvas<'a> {
    pub look: Look<'a>,
    pub w: f32,
    pub h: f32,
    ops: Vec<Op>,
    pub texts: Vec<Placed>,
}

pub(super) fn solid(width: f32) -> Stroke {
    Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    }
}

pub(super) fn dashed(width: f32, on: f32, off: f32) -> Stroke {
    Stroke {
        dash: StrokeDash::new(vec![on, off], 0.0),
        line_cap: LineCap::Butt,
        ..solid(width)
    }
}

/// The box of a line of text: the em square, a little more than its ink.
fn text_box(x: f32, baseline: f32, width: f32, size: f32) -> Box4 {
    [x, baseline - size * 0.88, x + width, baseline + size * 0.2]
}

impl<'a> Canvas<'a> {
    pub fn new(look: Look<'a>, w: f32, h: f32) -> Self {
        Self {
            look,
            w,
            h,
            ops: Vec::new(),
            texts: Vec::new(),
        }
    }

    pub fn fill(&mut self, path: Option<Path>, color: Color) {
        self.ops
            .extend(path.map(|p| Op::Fill(p, color, FillRule::Winding)));
    }

    pub fn fill_even_odd(&mut self, path: Option<Path>, color: Color) {
        self.ops
            .extend(path.map(|p| Op::Fill(p, color, FillRule::EvenOdd)));
    }

    pub fn stroke(&mut self, path: Option<Path>, color: Color, stroke: Stroke) {
        self.ops.extend(path.map(|p| Op::Stroke(p, color, stroke)));
    }

    pub fn rect(&mut self, b: Box4, color: Color) {
        self.fill(
            rounded_rect_path(b[0], b[1], b[2] - b[0], b[3] - b[1], 0.0),
            color,
        );
    }

    pub fn round_rect(&mut self, b: Box4, r: f32, color: Color) {
        self.fill(
            rounded_rect_path(b[0], b[1], b[2] - b[0], b[3] - b[1], r),
            color,
        );
    }

    pub fn frame(&mut self, b: Box4, r: f32, color: Color, width: f32) {
        let half = width * 0.5;
        let path = rounded_rect_path(
            b[0] + half,
            b[1] + half,
            b[2] - b[0] - width,
            b[3] - b[1] - width,
            r,
        );
        self.stroke(
            path,
            color,
            Stroke {
                width,
                ..Stroke::default()
            },
        );
    }

    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), color: Color, stroke: Stroke) {
        self.stroke(polyline(&[a, b], false), color, stroke);
    }

    pub fn hline(&mut self, x0: f32, x1: f32, y: f32, color: Color) {
        self.rect([x0, y, x1, y + 1.0], color);
    }

    pub fn circle(&mut self, x: f32, y: f32, r: f32, color: Color) {
        self.fill(PathBuilder::from_circle(x, y, r), color);
    }

    pub fn image(&mut self, x: i32, y: i32, image: Pixmap) {
        self.ops.push(Op::Image(x, y, image));
    }

    pub fn measure(&self, text: &str, style: &Style) -> f32 {
        measure(self.look.fonts, text, style)
    }

    /// The box `text` takes when it is drawn.
    pub fn text_area(
        &self,
        text: &str,
        x: f32,
        baseline: f32,
        align: Align,
        style: &Style,
    ) -> Box4 {
        let w = self.measure(text, style);
        text_box(left_of(x, w, align), baseline, w, style.size)
    }

    /// Draws `text` on a baseline and returns its width.
    pub fn text(&mut self, text: &str, x: f32, baseline: f32, align: Align, style: &Style) -> f32 {
        self.place(text, x, baseline, align, style, None)
    }

    /// As [`Self::text`], over a halo.
    pub fn halo(&mut self, text: &str, x: f32, baseline: f32, align: Align, style: &Style) -> f32 {
        self.place(text, x, baseline, align, style, Some(self.look.pal.halo))
    }

    fn place(
        &mut self,
        text: &str,
        x: f32,
        baseline: f32,
        align: Align,
        style: &Style,
        halo: Option<Color>,
    ) -> f32 {
        let width = self.measure(text, style);
        let path = outline(
            self.look.fonts,
            text,
            left_of(x, width, align),
            baseline,
            style,
        );
        if let (Some(p), Some(color)) = (&path, halo) {
            self.stroke(Some(p.clone()), color, solid(style.size * 0.24));
        }
        self.fill(path, style.color);
        if !text.trim().is_empty() {
            self.texts.push(Placed {
                text: text.to_string(),
                area: text_box(left_of(x, width, align), baseline, width, style.size),
            });
        }
        width
    }

    /// Puts a finished canvas at (`x`, `y`) as a picture, its texts too.
    pub fn insert(
        &mut self,
        x: f32,
        y: f32,
        part: &Canvas<'_>,
        ground: Color,
    ) -> Result<(), String> {
        let (x, y) = (x.round(), y.round());
        self.image(x as i32, y as i32, part.raster(ground)?);
        self.texts.extend(part.texts.iter().map(|t| Placed {
            text: t.text.clone(),
            area: [t.area[0] + x, t.area[1] + y, t.area[2] + x, t.area[3] + y],
        }));
        Ok(())
    }

    /// Draws everything on `ground`.
    pub fn raster(&self, ground: Color) -> Result<Pixmap, String> {
        const BAND: usize = 128;
        let (w, h) = (self.w.ceil() as u32, self.h.ceil() as u32);
        let mut whole = Pixmap::new(w, h).ok_or("the picture has no size")?;
        let bounds: Vec<(f32, f32)> = self.ops.iter().map(Op::rows).collect();
        let row = w as usize * 4;
        whole
            .data_mut()
            .par_chunks_mut(row * BAND)
            .enumerate()
            .try_for_each(|(k, out)| {
                let y0 = (k * BAND) as f32;
                let rows = (out.len() / row) as u32;
                let mut band = Pixmap::new(w, rows).ok_or("no memory for the picture")?;
                band.fill(ground);
                for (op, &(top, bottom)) in self.ops.iter().zip(&bounds) {
                    if bottom >= y0 && top <= y0 + rows as f32 {
                        op.draw(&mut band, -y0);
                    }
                }
                out.copy_from_slice(band.data());
                Ok::<(), String>(())
            })?;
        Ok(whole)
    }
}

impl Op {
    /// First and last row it can touch.
    fn rows(&self) -> (f32, f32) {
        match self {
            Op::Fill(p, ..) => (p.bounds().top() - 1.0, p.bounds().bottom() + 1.0),
            Op::Stroke(p, _, s) => {
                // A mitre reaches further than half the width.
                let by = s.width * 2.0 + 1.0;
                (p.bounds().top() - by, p.bounds().bottom() + by)
            }
            Op::Image(_, y, i) => (*y as f32, *y as f32 + i.height() as f32),
        }
    }

    fn draw(&self, to: &mut Pixmap, dy: f32) {
        let at = Transform::from_translate(0.0, dy);
        match self {
            Op::Fill(p, c, rule) => to.fill_path(p, &paint(*c), *rule, at, None),
            Op::Stroke(p, c, s) => to.stroke_path(p, &paint(*c), s, at, None),
            Op::Image(x, y, i) => to.draw_pixmap(
                *x,
                *y + dy as i32,
                i.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            ),
        }
    }
}

/// A raised or lowered character in plain ones, and how far it is raised in
/// parts of the size. The faces have only some of these.
pub(super) fn script(ch: char) -> Option<(String, f32)> {
    const UP: f32 = 0.36;
    const DOWN: f32 = -0.14;
    let digit = |zero: char| char::from_digit(u32::from(ch) - u32::from(zero), 10);
    let (plain, rise) = match ch {
        '¹' => ('1', UP),
        '²' => ('2', UP),
        '³' => ('3', UP),
        '⁰' | '⁴'..='⁹' => (digit('⁰')?, UP),
        '⁻' => ('−', UP),
        '₀'..='₉' => (digit('₀')?, DOWN),
        '⅓' => return Some(("1/3".into(), UP)),
        _ => return None,
    };
    Some((plain.into(), rise))
}

/// `text` in runs that are drawn alike: the characters, the raise and whether
/// they are small. `m^⅓` needs no caret when the exponent is raised.
fn runs(text: &str) -> Vec<(String, f32, bool)> {
    let mut out: Vec<(String, f32, bool)> = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '^' && chars.peek().is_some_and(|c| script(*c).is_some()) {
            continue;
        }
        let small = script(ch);
        let is_small = small.is_some();
        let (plain, rise) = small.unwrap_or((ch.into(), 0.0));
        match out.last_mut() {
            Some(last) if last.1 == rise && last.2 == is_small => last.0.push_str(&plain),
            _ => out.push((plain, rise, is_small)),
        }
    }
    out
}

/// The style of a run.
fn run_style(style: &Style, small: bool) -> Style {
    Style {
        size: style.size * if small { 0.66 } else { 1.0 },
        ..*style
    }
}

/// Width of `text` with its raised and lowered characters.
pub(super) fn measure(fonts: &Fonts, text: &str, style: &Style) -> f32 {
    runs(text)
        .iter()
        .map(|(run, _, small)| fonts.measure(run, &run_style(style, *small)))
        .sum()
}

fn outline(fonts: &Fonts, text: &str, left: f32, baseline: f32, style: &Style) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let mut x = left;
    for (run, rise, small) in runs(text) {
        let y = baseline - rise * style.size;
        let (width, path) = fonts.outline(&run, x, y, Align::Left, &run_style(style, small));
        if let Some(path) = path {
            pb.push_path(&path);
        }
        x += width;
    }
    pb.finish()
}

fn left_of(x: f32, width: f32, align: Align) -> f32 {
    match align {
        Align::Left => x,
        Align::Center => x - width * 0.5,
        Align::Right => x - width,
    }
}

pub(super) fn polyline(points: &[(f32, f32)], close: bool) -> Option<Path> {
    let (first, rest) = points.split_first()?;
    let mut pb = PathBuilder::new();
    pb.move_to(first.0, first.1);
    for p in rest {
        pb.line_to(p.0, p.1);
    }
    if close {
        pb.close();
    }
    pb.finish()
}

/// `text` in lines no wider than `width`: breaks after spaces and between
/// ideographs, never before closing punctuation nor after an opening bracket. A
/// word wider than the line is cut in pieces; nothing is left out. A newline
/// always breaks.
pub(super) fn wrap(fonts: &Fonts, text: &str, width: f32, style: &Style) -> Vec<String> {
    text.split('\n')
        .flat_map(|part| wrap_line(fonts, part, width, style))
        .collect()
}

fn wrap_line(fonts: &Fonts, text: &str, width: f32, style: &Style) -> Vec<String> {
    const NO_START: &str = "，。、；：！？）」』】》〉％%)]},.;:!?″′°…·×–—~";
    const NO_END: &str = "（「『【《〈([{±≥≤";
    // Pieces that stay together.
    let mut pieces: Vec<String> = Vec::new();
    let mut last: Option<char> = None;
    for ch in text.chars() {
        let joins = last.is_some_and(|l| {
            NO_START.contains(ch)
                || NO_END.contains(l)
                || (!is_wide(l) && !is_wide(ch) && !l.is_whitespace())
                || ch.is_whitespace()
        });
        match pieces.last_mut() {
            Some(p) if joins => p.push(ch),
            _ => pieces.push(ch.to_string()),
        }
        last = Some(ch);
    }
    let fits = |s: &str| measure(fonts, s.trim_end(), style) <= width;
    let mut lines = Vec::new();
    let mut line = String::new();
    for piece in pieces {
        let joined = format!("{line}{piece}");
        if fits(&joined) {
            line = joined;
            continue;
        }
        if !line.trim().is_empty() {
            lines.push(std::mem::take(&mut line).trim_end().to_string());
        }
        line.clear();
        for ch in piece.chars() {
            line.push(ch);
            if !fits(&line) && line.chars().count() > 1 {
                line.pop();
                lines.push(std::mem::take(&mut line));
                line.push(ch);
            }
        }
    }
    if !line.trim().is_empty() || lines.is_empty() {
        lines.push(line.trim_end().to_string());
    }
    lines
}

/// A character of the width of an ideograph, between two of which a line may
/// break.
fn is_wide(c: char) -> bool {
    matches!(c, '\u{2E80}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{F900}'..='\u{FAFF}' | '\u{FF00}'..='\u{FF60}')
}

#[cfg(test)]
mod tests {
    use super::super::tests::fonts;
    use super::*;

    #[test]
    fn wrapping_keeps_every_character_and_the_width() {
        let fonts = fonts();
        let st = Style::new(20.0, Color::BLACK);
        let text = "以震源為斷層中心：破裂方向未知（Strasser et al., 2010）；μ·L·W·D 等於地震矩，誤差 ±0.3。";
        for width in [90.0, 160.0, 333.0, 2000.0] {
            let lines = wrap(&fonts, text, width, &st);
            let strip = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
            assert_eq!(strip(&lines.concat()), strip(text));
            for l in &lines {
                assert!(measure(&fonts, l, &st) <= width, "{l}");
                assert!(!l.starts_with(['，', '。', '）', '；']), "{l}");
                assert!(!l.ends_with('（'), "{l}");
            }
        }
        assert_eq!(wrap(&fonts, text, 2000.0, &st).len(), 1);
        assert_eq!(wrap(&fonts, "", 100.0, &st), [""]);
        // One long word is cut, not lost.
        let word = "a".repeat(80);
        assert_eq!(wrap(&fonts, &word, 100.0, &st).concat(), word);
    }

    /// The bands are drawn apart and must not show.
    #[test]
    fn bands_join_without_a_seam() {
        let (fonts, pal) = (fonts(), Palette::new(Theme::Dark));
        let look = Look {
            pal: &pal,
            fonts: &fonts,
            theme: Theme::Dark,
        };
        let mut c = Canvas::new(look, 300.0, 400.0);
        c.line((10.0, 5.0), (280.0, 390.0), pal.fg, dashed(7.0, 20.0, 9.0));
        c.text("海嘯", 100.0, 135.0, Align::Left, &Style::new(40.0, pal.fg));
        let banded = c.raster(pal.panel).expect("a picture");
        let mut whole = Pixmap::new(300, 400).expect("a pixmap");
        whole.fill(pal.panel);
        for op in &c.ops {
            op.draw(&mut whole, 0.0);
        }
        // An edge may fall on the other side of one of the 16 samples of a pixel.
        let apart: Vec<u8> = banded
            .data()
            .iter()
            .zip(whole.data())
            .map(|(a, b)| a.abs_diff(*b))
            .filter(|d| *d > 0)
            .collect();
        assert!(apart.iter().all(|d| *d <= 16), "{apart:?}");
        assert!(apart.len() < 100, "{} of 480000", apart.len());
    }

    /// Powers and indices are drawn although no face has all of them.
    #[test]
    fn raised_characters_are_drawn_small() {
        let fonts = fonts();
        let st = Style::new(40.0, Palette::new(Theme::Dark).fg);
        for (text, plain) in [("10⁻⁵", "10−5"), ("M₀", "M0"), ("s/m^⅓", "s/m1/3")] {
            let w = measure(&fonts, text, &st);
            assert!(w < fonts.measure(plain, &st), "{text}");
            let path = outline(&fonts, text, 0.0, 100.0, &st).expect("an outline");
            assert!(path.bounds().right() <= w + 1.0);
        }
        let top = |t: &str| outline(&fonts, t, 0.0, 100.0, &st).map(|p| p.bounds().top());
        assert!(top("²") < top("2"), "{:?} {:?}", top("²"), top("2"));
        assert!(top("₀") > top("0"));
    }
}
