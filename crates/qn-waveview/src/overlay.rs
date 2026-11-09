//! Drawing helpers shared by the widgets: time axis, grid, pick and arrival
//! markers, cursor readouts and tooltips. Everything here is egui painting
//! on top of (or under) the GPU traces.

use crate::style::WaveStyle;
use crate::time_axis::{TickSet, TimeTransform};
use egui::{
    Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2,
    pos2, vec2,
};
use qn_core::{Epoch, Pick, PickSource, Polarity};
use serde::{Deserialize, Serialize};

/// A predicted (theoretical) arrival drawn as a dashed line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TheoreticalArrival {
    /// Phase name shown at the line (`"P"`, `"Sg"`, `"Pn"`…).
    pub label: String,
    pub time: Epoch,
    /// Overrides [`WaveStyle::theoretical_color`].
    pub color: Option<Color32>,
}

impl TheoreticalArrival {
    pub fn new(label: impl Into<String>, time: Epoch) -> Self {
        Self {
            label: label.into(),
            time,
            color: None,
        }
    }
}

/// Black or white, whichever reads better on `bg`.
pub fn contrast_text(bg: Color32) -> Color32 {
    let l = 0.2126 * bg.r() as f32 + 0.7152 * bg.g() as f32 + 0.0722 * bg.b() as f32;
    if l > 140.0 {
        Color32::from_rgb(14, 17, 22)
    } else {
        Color32::WHITE
    }
}

/// Snaps a coordinate to the centre of a physical pixel (crisp 1-px lines).
pub fn crisp(v: f32, ppp: f32) -> f32 {
    ((v * ppp).floor() + 0.5) / ppp
}

/// Vertical grid lines at the ticks, inside `plot`.
pub fn draw_grid(
    painter: &Painter,
    plot: Rect,
    tr: &TimeTransform,
    ticks: &TickSet,
    style: &WaveStyle,
) {
    let ppp = painter.pixels_per_point();
    let w = 1.0 / ppp;
    for t in &ticks.ticks {
        let x = crisp(tr.time_to_x(t.t), ppp);
        if x < plot.left() || x > plot.right() {
            continue;
        }
        let c = if t.major {
            style.grid_major
        } else {
            style.grid_minor
        };
        painter.vline(x, plot.y_range(), Stroke::new(w, c));
    }
}

/// The time axis strip: tick marks and monospace labels (labels are kept
/// inside `axis` and skipped where they would overlap).
pub fn draw_time_axis(
    painter: &Painter,
    axis: Rect,
    tr: &TimeTransform,
    ticks: &TickSet,
    style: &WaveStyle,
) {
    let ppp = painter.pixels_per_point();
    let w = 1.0 / ppp;
    let font = style.axis_font();
    let mut last_right = f32::NEG_INFINITY;
    for t in &ticks.ticks {
        let x = crisp(tr.time_to_x(t.t), ppp);
        if x < axis.left() - 0.5 || x > axis.right() + 0.5 {
            continue;
        }
        let len = if t.major { 5.0 } else { 3.0 };
        painter.vline(
            x,
            axis.top()..=axis.top() + len,
            Stroke::new(w, style.axis_tick),
        );
        if let Some(label) = &t.label {
            let galley = painter.layout_no_wrap(label.clone(), font.clone(), style.axis_text);
            let half = galley.size().x * 0.5;
            let left = (x - half).clamp(
                axis.left() + 2.0,
                (axis.right() - 2.0 - galley.size().x).max(axis.left()),
            );
            if left < last_right + 6.0 {
                continue;
            }
            let pos = pos2(left, axis.top() + len + 2.0);
            last_right = left + galley.size().x;
            painter.galley(pos, galley, style.axis_text);
        }
    }
}

/// A rounded "pill" with text, e.g. the cursor time on the axis.
pub fn pill(
    painter: &Painter,
    anchor: Pos2,
    align: Align2,
    text: &str,
    font: FontId,
    bg: Color32,
    fg: Color32,
) -> Rect {
    let galley = painter.layout_no_wrap(text.to_string(), font, fg);
    let size = galley.size() + vec2(10.0, 4.0);
    let rect = align.anchor_size(anchor, size);
    painter.rect_filled(
        rect,
        CornerRadius::same((size.y * 0.5).min(255.0) as u8),
        bg,
    );
    painter.galley(rect.min + vec2(5.0, 2.0), galley, fg);
    rect
}

/// Keeps `r` inside `bounds` by shifting it (no resizing).
pub fn keep_inside(r: Rect, bounds: Rect) -> Rect {
    let mut d = Vec2::ZERO;
    if r.right() > bounds.right() {
        d.x = bounds.right() - r.right();
    }
    if r.left() + d.x < bounds.left() {
        d.x = bounds.left() - r.left();
    }
    if r.bottom() > bounds.bottom() {
        d.y = bounds.bottom() - r.bottom();
    }
    if r.top() + d.y < bounds.top() {
        d.y = bounds.top() - r.top();
    }
    r.translate(d)
}

/// A small multi-line tooltip box placed near `at`, kept inside `bounds`.
pub fn tooltip(
    painter: &Painter,
    at: Pos2,
    bounds: Rect,
    lines: &[(String, Color32)],
    style: &WaveStyle,
) {
    if lines.is_empty() {
        return;
    }
    let font = style.badge_font();
    let galleys: Vec<_> = lines
        .iter()
        .map(|(t, c)| painter.layout_no_wrap(t.clone(), font.clone(), *c))
        .collect();
    let w = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max) + 14.0;
    let h = galleys.iter().map(|g| g.size().y + 2.0).sum::<f32>() + 8.0;
    let rect = keep_inside(
        Rect::from_min_size(at + vec2(14.0, 14.0), vec2(w, h)),
        bounds,
    );
    painter.rect(
        rect,
        CornerRadius::same(6),
        style.tooltip_bg,
        Stroke::new(1.0, style.tooltip_border),
        StrokeKind::Inside,
    );
    let mut y = rect.top() + 4.0;
    for g in galleys {
        let gh = g.size().y;
        painter.galley(pos2(rect.left() + 7.0, y), g, Color32::WHITE);
        y += gh + 2.0;
    }
}

/// Screen geometry of one pick marker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickMarker {
    pub x: f32,
    /// Uncertainty band `[x(t - u), x(t + u)]`.
    pub x_unc: (f32, f32),
    pub selected: bool,
    /// Being dragged (drawn emphasised).
    pub active: bool,
}

/// Draws a pick: uncertainty band, line, phase+weight tag, polarity arrow and
/// a source glyph (● manual, □ STA/LTA, ◆ ML with probability).
pub fn draw_pick(painter: &Painter, style: &WaveStyle, band: Rect, pick: &Pick, m: &PickMarker) {
    let color = style.phase_color(pick.phase);
    let ppp = painter.pixels_per_point();
    if m.x_unc.1 > m.x_unc.0 {
        let r = Rect::from_x_y_ranges(m.x_unc.0..=m.x_unc.1, band.y_range());
        painter.rect_filled(r, 0.0, color.gamma_multiply(style.uncertainty_alpha));
    }
    let x = crisp(m.x, ppp);
    if m.selected || m.active {
        painter.vline(
            x,
            band.y_range(),
            Stroke::new(style.pick_width + 4.0, style.pick_selected),
        );
    }
    painter.vline(x, band.y_range(), Stroke::new(style.pick_width, color));
    // Tag: the phase (and the weight when asked for).
    let text = if style.pick_tag_weight {
        format!("{}{}", pick.phase.as_char(), pick.weight.min(4))
    } else {
        pick.phase.as_char().to_string()
    };
    let galley = painter.layout_no_wrap(text, style.pick_font(), contrast_text(color));
    let tag = Rect::from_min_size(
        pos2(x + 2.0, band.top() + 2.0),
        galley.size() + vec2(6.0, 2.0),
    );
    painter.rect_filled(tag, CornerRadius::same(3), color);
    painter.galley(tag.min + vec2(3.0, 1.0), galley, contrast_text(color));
    let mut cx = tag.right() + 5.0;
    let cy = tag.center().y;
    match pick.polarity {
        Polarity::Up => {
            painter.add(Shape::convex_polygon(
                vec![
                    pos2(cx, cy - 3.5),
                    pos2(cx + 3.5, cy + 2.5),
                    pos2(cx - 3.5, cy + 2.5),
                ],
                color,
                Stroke::NONE,
            ));
            cx += 9.0;
        }
        Polarity::Down => {
            painter.add(Shape::convex_polygon(
                vec![
                    pos2(cx - 3.5, cy - 2.5),
                    pos2(cx + 3.5, cy - 2.5),
                    pos2(cx, cy + 3.5),
                ],
                color,
                Stroke::NONE,
            ));
            cx += 9.0;
        }
        Polarity::Unknown => {}
    }
    if !style.pick_source_glyph {
        return;
    }
    let glyph = style.label_dim;
    match &pick.source {
        PickSource::Manual => {
            painter.circle_filled(pos2(cx, cy), 2.5, glyph);
        }
        PickSource::StaLta => {
            painter.rect_stroke(
                Rect::from_center_size(pos2(cx, cy), vec2(6.0, 6.0)),
                0.0,
                Stroke::new(1.2, glyph),
                StrokeKind::Inside,
            );
        }
        PickSource::Ml(_) => {
            painter.add(Shape::convex_polygon(
                vec![
                    pos2(cx, cy - 4.0),
                    pos2(cx + 4.0, cy),
                    pos2(cx, cy + 4.0),
                    pos2(cx - 4.0, cy),
                ],
                glyph,
                Stroke::NONE,
            ));
            if let Some(p) = pick.probability {
                painter.text(
                    pos2(cx + 6.0, cy),
                    Align2::LEFT_CENTER,
                    format!("{:.0}%", (p * 100.0).clamp(0.0, 100.0)),
                    style.badge_font(),
                    glyph,
                );
            }
        }
    }
}

/// Draws a theoretical arrival: dashed line and a label at the band bottom.
pub fn draw_arrival(
    painter: &Painter,
    style: &WaveStyle,
    band: Rect,
    x: f32,
    a: &TheoreticalArrival,
) {
    let color = a.color.unwrap_or(style.theoretical_color);
    let ppp = painter.pixels_per_point();
    let x = crisp(x, ppp);
    painter.extend(Shape::dashed_line(
        &[pos2(x, band.top()), pos2(x, band.bottom())],
        Stroke::new(1.0, color),
        style.theoretical_dash,
        style.theoretical_gap,
    ));
    // The letter sits above and to the left of the line. An observed pick's badge
    // sits to the right of its solid line, so the two never stack. An empty label
    // (a prediction that lands on a pick) draws the dashed line only.
    if !a.label.is_empty() {
        painter.text(
            pos2(x - 3.0, band.top() + 2.0),
            Align2::RIGHT_TOP,
            &a.label,
            style.badge_font(),
            color.gamma_multiply(0.75),
        );
    }
}

/// Human-readable pick source.
pub fn source_name(s: &PickSource) -> String {
    match s {
        PickSource::Manual => "manual".into(),
        PickSource::StaLta => "STA/LTA".into(),
        PickSource::Ml(m) => format!("ML ({m})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_picks_readable_text() {
        assert_eq!(contrast_text(Color32::WHITE), Color32::from_rgb(14, 17, 22));
        assert_eq!(contrast_text(Color32::from_rgb(10, 10, 40)), Color32::WHITE);
    }

    #[test]
    fn crisp_snaps_to_pixel_centres() {
        assert_eq!(crisp(10.2, 1.0), 10.5);
        assert_eq!(crisp(10.2, 2.0), 10.25);
        assert_eq!(crisp(-0.1, 1.0), -0.5);
    }

    #[test]
    fn keep_inside_shifts_rects() {
        let b = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0));
        let r = Rect::from_min_size(pos2(90.0, 95.0), vec2(20.0, 10.0));
        assert_eq!(
            keep_inside(r, b),
            Rect::from_min_size(pos2(80.0, 90.0), vec2(20.0, 10.0))
        );
        let r = Rect::from_min_size(pos2(-5.0, -5.0), vec2(20.0, 10.0));
        assert_eq!(keep_inside(r, b).min, pos2(0.0, 0.0));
        let inside = Rect::from_min_size(pos2(10.0, 10.0), vec2(5.0, 5.0));
        assert_eq!(keep_inside(inside, b), inside);
    }

    #[test]
    fn source_names() {
        assert_eq!(source_name(&PickSource::Manual), "manual");
        assert_eq!(source_name(&PickSource::StaLta), "STA/LTA");
        assert_eq!(
            source_name(&PickSource::Ml("PhaseNet".into())),
            "ML (PhaseNet)"
        );
        let a = TheoreticalArrival::new("Pn", 5.0);
        assert_eq!((a.label.as_str(), a.time, a.color), ("Pn", 5.0, None));
    }
}
