//! `Helicorder`: a drum plot — one stream wrapped into rows of `row_span`
//! seconds covering `total_span`, newest row at the bottom — drawn through the
//! same GPU segment path as the wave stack.
//!
//! Rows are aligned to multiples of `row_span` in the display time zone, so a
//! 15-minute helicorder always starts rows at :00, :15, :30, :45 local time.
//! Columns are cached per row grid; streaming data only recomputes the few
//! columns at the end of the newest row.

use crate::geometry::{BandMapping, SegmentInstance, TraceDraw, push_columns, push_line_runs};
use crate::gpu::{RenderBackend, paint_segments};
use crate::overlay::{crisp, pill, tooltip};
use crate::pyramid::{Column, ColumnGrid, EnvelopeCache, MinMaxPyramid, value_at};
use crate::scale::{AmplitudeScale, AmplitudeTransform, format_amplitude, nice_step};
use crate::style::{EnvelopeStyle, WaveStyle};
use crate::time_axis::{DisplayTz, format_time, format_time_of_day};
use egui::{
    Align2, Color32, CornerRadius, IdSalt, Modifiers, Pos2, Rect, Response, Sense, Stroke,
    StrokeKind, Ui, pos2, vec2,
};
use qn_core::{Epoch, Pick, TraceBuffer};
use std::hash::Hash;
use std::sync::Arc;

/// Most rows a helicorder will lay out.
pub const MAX_ROWS: usize = 2000;

/// Row geometry in time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeliLayout {
    /// Start of the top (oldest) row.
    pub first_row_start: Epoch,
    pub row_span: f64,
    pub rows: usize,
}

impl HeliLayout {
    /// Rows of `row_span` s covering `total_span` s, the last containing
    /// `end_time`, aligned to `row_span` in local time. `None` for
    /// non-finite input.
    pub fn new(end_time: Epoch, row_span: f64, total_span: f64, tz: &DisplayTz) -> Option<Self> {
        if !(end_time.is_finite() && row_span.is_finite() && total_span.is_finite()) {
            return None;
        }
        let row_span = row_span.max(1.0);
        let rows = ((total_span.max(row_span) / row_span).ceil() as usize).clamp(1, MAX_ROWS);
        let local = tz.to_local(end_time);
        let last = (local / row_span).floor() * row_span;
        let first_row_start = tz.from_local(last - (rows - 1) as f64 * row_span);
        Some(Self {
            first_row_start,
            row_span,
            rows,
        })
    }

    /// Start time of row `i`.
    pub fn row_start(&self, i: usize) -> Epoch {
        self.first_row_start + i as f64 * self.row_span
    }

    /// End of the last row.
    pub fn end(&self) -> Epoch {
        self.row_start(self.rows)
    }

    /// The row and fraction across it of time `t`, if displayed.
    pub fn locate(&self, t: Epoch) -> Option<(usize, f64)> {
        let x = (t - self.first_row_start) / self.row_span;
        if x.is_nan() || x < 0.0 || x >= self.rows as f64 {
            return None;
        }
        let row = x.floor() as usize;
        Some((row, x - row as f64))
    }

    /// The time at `frac` (0–1) across row `row`.
    pub fn time_at(&self, row: usize, frac: f64) -> Epoch {
        self.row_start(row) + frac.clamp(0.0, 1.0) * self.row_span
    }
}

/// The median of `values` (finite ones), as a robust scale for quiet days
/// with one big event.
pub fn robust_half_range(values: &[f64]) -> Option<f64> {
    let mut v: Vec<f64> = values
        .iter()
        .copied()
        .filter(|x| x.is_finite() && *x > 0.0)
        .collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    Some(if n % 2 == 1 {
        v[n / 2]
    } else {
        0.5 * (v[n / 2 - 1] + v[n / 2])
    })
}

/// A highlighted time or span (event, pick, alarm).
#[derive(Clone, Debug, PartialEq)]
pub struct HeliMark {
    pub start: Epoch,
    /// `None` = an instant, drawn as a line.
    pub end: Option<Epoch>,
    pub color: Color32,
    pub label: Option<String>,
}

impl HeliMark {
    /// A mark for a pick, coloured by phase.
    pub fn pick(p: &Pick, style: &WaveStyle) -> Self {
        Self {
            start: p.time,
            end: None,
            color: style.phase_color(p.phase),
            label: Some(p.phase.to_string()),
        }
    }

    /// A span mark.
    pub fn span(start: Epoch, end: Epoch, color: Color32, label: impl Into<String>) -> Self {
        Self {
            start,
            end: Some(end),
            color,
            label: Some(label.into()),
        }
    }
}

/// Something the user did.
#[derive(Clone, Debug, PartialEq)]
pub enum HeliEvent {
    TimeClicked { time: Epoch, modifiers: Modifiers },
    TimeDoubleClicked { time: Epoch },
}

/// What is under the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeliHover {
    pub row: usize,
    pub time: Epoch,
    pub value: Option<f32>,
}

/// Result of [`Helicorder::show`].
pub struct HelicorderResponse {
    pub response: Response,
    pub events: Vec<HeliEvent>,
    pub hover: Option<HeliHover>,
    pub cursor_time: Option<Epoch>,
}

/// The helicorder widget. Keep one per stream across frames.
pub struct Helicorder {
    /// Seconds per row (e.g. 900, 1800, 3600).
    pub row_span: f64,
    /// Seconds shown (e.g. 86 400).
    pub total_span: f64,
    /// `AutoView` = robust (median of per-row peaks), `Normalized` = largest
    /// peak, `AutoAll` = full buffer range, `Fixed` = given.
    pub scale: AmplitudeScale,
    pub gain: f32,
    pub demean: bool,
    /// Clip traces to their row (± `overlap`).
    pub clip: bool,
    /// How far a trace may reach, in row half-heights (1 = its own row).
    pub overlap: f32,
    pub tz: DisplayTz,
    pub style: Arc<WaveStyle>,
    pub backend: RenderBackend,
    /// A cursor time from another widget.
    pub linked_cursor: Option<Epoch>,
    /// Width of the row-time gutter, points.
    pub gutter: f32,
    id_salt: IdSalt,
    pyramid: MinMaxPyramid,
    env: EnvelopeCache,
}

impl Helicorder {
    pub fn new(id_salt: impl Hash + std::fmt::Debug) -> Self {
        Self {
            row_span: 900.0,
            total_span: 86_400.0,
            scale: AmplitudeScale::AutoView,
            gain: 1.0,
            demean: true,
            clip: true,
            overlap: 1.6,
            tz: DisplayTz::UTC,
            style: Arc::new(WaveStyle::default()),
            backend: RenderBackend::Gpu,
            linked_cursor: None,
            gutter: 64.0,
            id_salt: IdSalt::new(id_salt),
            pyramid: MinMaxPyramid::new(),
            env: EnvelopeCache::new(),
        }
    }

    /// Bytes held by the decimation pyramid.
    pub fn memory_bytes(&self) -> usize {
        self.pyramid.memory_bytes()
    }

    /// Draws `buffer` with the newest row containing `end_time` (usually now).
    pub fn show(
        &mut self,
        ui: &mut Ui,
        buffer: &TraceBuffer,
        end_time: Epoch,
        marks: &[HeliMark],
    ) -> HelicorderResponse {
        let style = self.style.clone();
        let ppp = ui.ctx().pixels_per_point();
        let avail = ui.available_size_before_wrap();
        let size = vec2(
            if avail.x.is_finite() {
                avail.x.max(200.0)
            } else {
                800.0
            },
            if avail.y.is_finite() {
                avail.y.max(120.0)
            } else {
                600.0
            },
        );
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let id = response.id.with_salt(self.id_salt);
        let mut events = Vec::new();
        let axis_h = style.axis_height;
        let gutter = self.gutter.clamp(0.0, rect.width() * 0.3);
        let plot = Rect::from_min_max(
            pos2(rect.left() + gutter, rect.top()),
            pos2(rect.right() - 8.0, rect.bottom() - axis_h),
        );
        let painter = ui.painter_at(rect);
        let radius = CornerRadius::same(style.corner_radius.clamp(0.0, 255.0) as u8);
        painter.rect_filled(rect, radius, style.background);
        painter.rect_filled(plot, radius, style.panel);
        let Some(layout) = HeliLayout::new(end_time, self.row_span, self.total_span, &self.tz)
        else {
            painter.text(
                plot.center(),
                Align2::CENTER_CENTER,
                "No time",
                style.label_font(),
                style.label_dim,
            );
            return HelicorderResponse {
                response,
                events,
                hover: None,
                cursor_time: None,
            };
        };
        let row_h = plot.height() / layout.rows as f32;
        let row_rect = |r: usize| {
            Rect::from_min_max(
                pos2(plot.left(), plot.top() + r as f32 * row_h),
                pos2(plot.right(), plot.top() + (r + 1) as f32 * row_h),
            )
        };
        for r in (1..layout.rows).step_by(2) {
            painter.rect_filled(row_rect(r), 0.0, style.heli_row_alt);
        }
        // Minute grid.
        let step_min = nice_step(self.row_span / 60.0, 8).max(1.0 / 60.0);
        let n_grid = ((self.row_span / 60.0) / step_min).floor() as usize;
        let font = style.axis_font();
        for k in 0..=n_grid {
            let frac = (k as f64 * step_min * 60.0 / self.row_span) as f32;
            let x = crisp(plot.left() + frac * plot.width(), ppp);
            painter.vline(x, plot.y_range(), Stroke::new(1.0 / ppp, style.grid_major));
            if k == 0 {
                continue;
            }
            // The axis is shared by every row. A mark that falls after the clock
            // on the last row is a future time, so it is not labelled.
            let on_last = layout.row_start(layout.rows - 1) + k as f64 * step_min * 60.0;
            if on_last > end_time + 1e-3 {
                continue;
            }
            let label = if step_min >= 1.0 {
                format!("{}", (k as f64 * step_min).round())
            } else {
                format!("{:.1}", k as f64 * step_min)
            };
            let galley = painter.layout_no_wrap(label, font.clone(), style.axis_text);
            let left = (x - galley.size().x * 0.5).min(rect.right() - galley.size().x - 2.0);
            painter.galley(pos2(left, plot.bottom() + 4.0), galley, style.axis_text);
        }
        painter.text(
            pos2(plot.left() - 6.0, plot.bottom() + 4.0),
            Align2::RIGHT_TOP,
            format!("min · {}", self.tz.label()),
            style.badge_font(),
            style.label_dim,
        );

        // Traces.
        self.pyramid.sync(buffer);
        let mut instances: Vec<SegmentInstance> = Vec::new();
        let mut amp_used = AmplitudeTransform::default();
        if let Some(pv) = self.pyramid.view(buffer) {
            let cpr = (plot.width() * ppp).round().max(10.0) as usize;
            let dt = self.row_span / cpr as f64;
            let grid = ColumnGrid {
                origin: layout.first_row_start,
                dt,
            };
            let total = layout.rows * cpr;
            let mut cols = self.env.columns(&pv, grid, 0, total as i64).to_vec();
            // A row stays aligned past the clock; that part is empty.
            blank_columns_after(&mut cols, layout.first_row_start, dt, end_time);
            // Scale.
            let stats = pv.range_stats(layout.first_row_start, layout.end());
            let mean = if self.demean {
                stats.map(|s| s.mean()).unwrap_or(0.0)
            } else {
                0.0
            };
            let peaks: Vec<f64> = cols.chunks(cpr).map(|row| row_peak(row, mean)).collect();
            let half = match self.scale {
                AmplitudeScale::AutoView => robust_half_range(&peaks),
                AmplitudeScale::Normalized => peaks
                    .iter()
                    .copied()
                    .filter(|p| p.is_finite())
                    .reduce(f64::max),
                AmplitudeScale::AutoAll => pv
                    .full_stats()
                    .map(|s| ((s.max as f64 - mean).abs()).max((s.min as f64 - mean).abs())),
                AmplitudeScale::Fixed { half_range } => Some(half_range.abs() as f64),
            }
            .filter(|h| *h > 0.0)
            .unwrap_or(1.0);
            let gain = if self.gain.is_finite() && self.gain > 0.0 {
                self.gain as f64
            } else {
                1.0
            };
            amp_used = AmplitudeTransform {
                center: mean,
                half_range: half / gain,
                invert: false,
            };
            let x0 = plot.left() * ppp;
            let col_w = plot.width() * ppp / cpr as f32;
            let lw = style.heli_line_width * 0.5;
            let spc = dt * buffer.rate().unwrap_or(1.0);
            for r in 0..layout.rows {
                let rr = row_rect(r);
                let reach = if self.clip {
                    rr.height() * 0.5 * self.overlap.max(0.1)
                } else {
                    plot.height()
                };
                let clip_y = [
                    (rr.center().y - reach).max(plot.top()) * ppp,
                    (rr.center().y + reach).min(plot.bottom()) * ppp,
                ];
                let band = BandMapping {
                    y_center: rr.center().y * ppp,
                    half_height: (rr.height() * 0.5 * ppp).max(0.5),
                    clip_y,
                    amp: amp_used,
                };
                let draw = TraceDraw {
                    color: style.heli_color(r),
                    half_width: lw,
                    envelope: EnvelopeStyle::Solid,
                    fill_alpha: 0.0,
                    clip_color: (self.clip && style.show_clipping).then_some(style.clip_color),
                    sample_dots_min_px: 0.0,
                };
                if spc < style.line_mode_threshold as f64 {
                    let t0 = layout.row_start(r);
                    let t1 = (t0 + self.row_span).min(end_time);
                    let runs = if t1 > t0 {
                        pv.line_runs(t0, t1)
                    } else {
                        Vec::new()
                    };
                    let px_per_s = (plot.width() * ppp) as f64 / self.row_span;
                    push_line_runs(
                        &mut instances,
                        &runs,
                        |t| (x0 as f64 + (t - t0) * px_per_s) as f32,
                        &band,
                        &draw,
                    );
                } else {
                    let row_cols = &cols[r * cpr..(r + 1) * cpr];
                    push_columns(
                        &mut instances,
                        row_cols,
                        x0 + 0.5 * col_w,
                        col_w,
                        &band,
                        &draw,
                    );
                }
            }
        }
        paint_segments(
            &ui.painter_at(plot),
            plot,
            id.value(),
            instances,
            self.backend,
        );

        // Row labels (every row if room, else every n-th).
        let label_every = ((14.0 / row_h).ceil() as usize).max(1);
        for r in (0..layout.rows).step_by(label_every) {
            let t = layout.row_start(r);
            if t > end_time {
                continue;
            }
            let txt = format_time_of_day(t, &self.tz, 0);
            painter.text(
                pos2(plot.left() - 6.0, row_rect(r).center().y),
                Align2::RIGHT_CENTER,
                &txt[..5.min(txt.len())],
                style.axis_font(),
                style.axis_text,
            );
        }

        // Marks.
        for m in marks {
            let end = m.end.unwrap_or(m.start);
            if end < layout.first_row_start || m.start > layout.end() {
                continue;
            }
            let color = m.color;
            let (mut t, mut first) = (m.start.max(layout.first_row_start), true);
            while t <= end.min(layout.end() - 1e-9) {
                let Some((r, f)) = layout.locate(t) else {
                    break;
                };
                let row_end = layout.row_start(r + 1);
                let seg_end = end.min(row_end);
                let rr = row_rect(r);
                let xa = plot.left() + f as f32 * plot.width();
                if m.end.is_some() {
                    let xb = plot.left()
                        + ((seg_end - layout.row_start(r)) / self.row_span) as f32 * plot.width();
                    painter.rect_filled(
                        Rect::from_x_y_ranges(xa..=xb.max(xa + 1.0), rr.y_range()),
                        0.0,
                        color.gamma_multiply(style.heli_mark_alpha),
                    );
                } else {
                    painter.vline(crisp(xa, ppp), rr.y_range(), Stroke::new(1.5, color));
                }
                if first && let Some(l) = &m.label {
                    painter.text(
                        pos2(xa + 3.0, rr.top()),
                        Align2::LEFT_TOP,
                        l,
                        style.badge_font(),
                        color,
                    );
                }
                first = false;
                if m.end.is_none() || seg_end >= end {
                    break;
                }
                t = row_end;
            }
        }

        // Hover and clicks.
        let pointer = response.hover_pos().filter(|p| plot.contains(*p));
        let time_at = |p: Pos2| -> Option<(usize, Epoch)> {
            let r = (((p.y - plot.top()) / row_h).floor().max(0.0) as usize).min(layout.rows - 1);
            let f = ((p.x - plot.left()) / plot.width()) as f64;
            Some((r, layout.time_at(r, f)))
        };
        let mut hover = None;
        let mut cursor_time = None;
        if let Some((r, t)) = pointer.and_then(time_at) {
            let t = t.min(end_time);
            cursor_time = Some(t);
            let value = value_at(buffer, t);
            hover = Some(HeliHover {
                row: r,
                time: t,
                value,
            });
            let p = pointer.unwrap_or_default();
            painter.vline(
                crisp(p.x, ppp),
                row_rect(r).y_range(),
                Stroke::new(style.crosshair_width, style.crosshair),
            );
            let mut lines = vec![(
                format!("{} {}", format_time(t, &self.tz, 2), self.tz.label()),
                style.tooltip_text,
            )];
            if let Some(v) = value {
                lines.push((format_amplitude(v as f64), style.accent));
            }
            tooltip(&painter, p, rect, &lines, &style);
        } else if let Some((r, f)) = self.linked_cursor.and_then(|t| layout.locate(t)) {
            let x = crisp(plot.left() + f as f32 * plot.width(), ppp);
            painter.vline(
                x,
                row_rect(r).y_range(),
                Stroke::new(style.crosshair_width + 1.0, style.accent),
            );
        }
        let modifiers = ui.input(|i| i.modifiers);
        if let Some(p) = response
            .interact_pointer_pos()
            .filter(|p| plot.contains(*p))
        {
            if response.double_clicked() {
                if let Some((_, t)) = time_at(p) {
                    events.push(HeliEvent::TimeDoubleClicked {
                        time: t.min(end_time),
                    });
                }
            } else if response.clicked()
                && let Some((_, t)) = time_at(p)
            {
                events.push(HeliEvent::TimeClicked {
                    time: t.min(end_time),
                    modifiers,
                });
            }
        }
        // Scale readout and newest-data marker.
        pill(
            &painter,
            plot.right_top() + vec2(-6.0, 6.0),
            Align2::RIGHT_TOP,
            &format!("±{}", format_amplitude(amp_used.half_range)),
            style.badge_font(),
            style.badge_bg,
            style.badge_text,
        );
        if let Some((r, f)) = layout.locate(end_time) {
            let x = crisp(plot.left() + f as f32 * plot.width(), ppp);
            let rr = row_rect(r);
            if f < 0.999 {
                painter.rect_filled(
                    Rect::from_min_max(pos2(x, rr.top()), rr.max),
                    0.0,
                    style.panel,
                );
            }
            painter.vline(x, rr.y_range(), Stroke::new(1.5, style.accent));
        }
        if let Some(e) = buffer.end().filter(|e| *e <= end_time)
            && let Some((r, f)) = layout.locate(e)
        {
            let c = pos2(
                plot.left() + f as f32 * plot.width(),
                row_rect(r).center().y,
            );
            painter.circle_filled(c, 3.0, style.accent);
            painter.circle_stroke(c, 5.5, Stroke::new(1.0, style.accent.gamma_multiply(0.5)));
        }
        painter.rect_stroke(
            plot,
            radius,
            Stroke::new(1.0, style.panel_border),
            StrokeKind::Inside,
        );
        HelicorderResponse {
            response,
            events,
            hover,
            cursor_time,
        }
    }
}

/// Clears columns whose start is at or after `now`, so a row aligned past the
/// clock draws nothing in that part.
pub fn blank_columns_after(cols: &mut [Column], origin: Epoch, dt: f64, now: Epoch) {
    if !(dt.is_finite() && dt > 0.0 && now.is_finite()) {
        return;
    }
    for (i, col) in cols.iter_mut().enumerate() {
        let t = origin + i as f64 * dt;
        if t >= now {
            *col = Column::EMPTY;
        }
    }
}

/// Largest |value − mean| over a row's columns (NaN for an empty row).
fn row_peak(cols: &[Column], mean: f64) -> f64 {
    cols.iter()
        .filter(|c| !c.is_empty())
        .map(|c| (c.hi as f64 - mean).abs().max((c.lo as f64 - mean).abs()))
        .fold(f64::NAN, |a, b| if a.is_nan() { b } else { a.max(b) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, PointerButton, RawInput};
    use qn_core::time::from_ymdhms;
    use qn_core::{Nslc, Phase, Trace};

    #[test]
    fn layout_aligns_rows_in_local_time() {
        let end = from_ymdhms(2026, 11, 7, 12, 7, 30.0);
        let l = HeliLayout::new(end, 900.0, 86_400.0, &DisplayTz::UTC).unwrap();
        assert_eq!(l.rows, 96);
        assert_eq!(l.row_start(95), from_ymdhms(2026, 11, 7, 12, 0, 0.0));
        assert_eq!(l.first_row_start, from_ymdhms(2026, 11, 6, 12, 15, 0.0));
        assert_eq!(l.end(), from_ymdhms(2026, 11, 7, 12, 15, 0.0));
        // UTC+05:30 hour rows start at local :00 = UTC :30.
        let tz = DisplayTz::fixed(5 * 3600 + 1800);
        let l = HeliLayout::new(end, 3600.0, 6.0 * 3600.0, &tz).unwrap();
        assert_eq!(l.rows, 6);
        assert_eq!(l.row_start(5), from_ymdhms(2026, 11, 7, 11, 30, 0.0));
        assert!(HeliLayout::new(f64::NAN, 900.0, 3600.0, &DisplayTz::UTC).is_none());
        // The last row contains now, no row starts after it, and the aligned
        // end may fall later.
        let l = HeliLayout::new(end, 300.0, 3600.0, &DisplayTz::UTC).unwrap();
        assert!(l.row_start(l.rows - 1) <= end);
        assert!(l.end() >= end);
        for i in 0..l.rows {
            assert!(l.row_start(i) <= end, "row {i} starts in the future");
        }
        // Degenerate spans are repaired / capped.
        let l = HeliLayout::new(end, 0.0, 1e12, &DisplayTz::UTC).unwrap();
        assert_eq!((l.row_span, l.rows), (1.0, MAX_ROWS));
        let l = HeliLayout::new(end, 900.0, 10.0, &DisplayTz::UTC).unwrap();
        assert_eq!(l.rows, 1);
    }

    #[test]
    fn columns_at_or_after_now_are_blank() {
        let sample = || Column {
            lo: 1.0,
            hi: 2.0,
            first: 1.0,
            last: 2.0,
            count: 4,
        };
        let mut cols = vec![sample(), sample(), sample(), sample()];
        blank_columns_after(&mut cols, 1000.0, 10.0, 1020.0);
        assert!(!cols[0].is_empty() && !cols[1].is_empty());
        assert!(cols[2].is_empty() && cols[3].is_empty());
        assert_eq!(cols[2].count, 0);
    }

    #[test]
    fn locate_and_time_at_round_trip() {
        let l = HeliLayout {
            first_row_start: 1000.0,
            row_span: 100.0,
            rows: 4,
        };
        assert_eq!(l.locate(1000.0), Some((0, 0.0)));
        assert_eq!(l.locate(1250.0), Some((2, 0.5)));
        assert_eq!(l.locate(1399.0).map(|x| x.0), Some(3));
        assert_eq!(l.locate(1400.0), None);
        assert_eq!(l.locate(999.0), None);
        assert_eq!(l.locate(f64::NAN), None);
        assert_eq!(l.time_at(2, 0.5), 1250.0);
        assert_eq!(l.time_at(1, 7.0), 1200.0, "fraction clamped");
    }

    #[test]
    fn robust_scale_ignores_one_big_event() {
        assert_eq!(robust_half_range(&[1.0, 2.0, 100.0]), Some(2.0));
        assert_eq!(robust_half_range(&[1.0, 3.0]), Some(2.0));
        assert_eq!(robust_half_range(&[f64::NAN, 0.0, -1.0]), None);
        assert_eq!(robust_half_range(&[]), None);
        let cols = [
            Column {
                lo: -3.0,
                hi: 1.0,
                first: 0.0,
                last: 0.0,
                count: 2,
            },
            Column::EMPTY,
            Column {
                lo: 0.0,
                hi: 2.0,
                first: 0.0,
                last: 0.0,
                count: 2,
            },
        ];
        assert_eq!(row_peak(&cols, 0.0), 3.0);
        assert_eq!(row_peak(&cols, 1.0), 4.0);
        assert!(row_peak(&[Column::EMPTY], 0.0).is_nan());
    }

    #[test]
    fn marks() {
        let s = WaveStyle::default();
        let p = Pick::manual(Nslc::default(), Phase::S, 5.0);
        let m = HeliMark::pick(&p, &s);
        assert_eq!(
            (m.start, m.end, m.color, m.label.as_deref()),
            (5.0, None, s.s_color, Some("S"))
        );
        let m = HeliMark::span(1.0, 2.0, Color32::RED, "M5.1");
        assert_eq!(m.end, Some(2.0));
    }

    fn run(
        ctx: &Context,
        h: &mut Helicorder,
        buf: &TraceBuffer,
        end: Epoch,
        marks: &[HeliMark],
        events: Vec<Event>,
        t: f64,
    ) -> HelicorderResponse {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
            time: Some(t),
            events,
            ..Default::default()
        };
        let mut out = None;
        ctx.run_ui(input, |ui| out = Some(h.show(ui, buf, end, marks)))
            .drop_without_applying_deltas();
        out.unwrap()
    }

    #[test]
    fn renders_hovers_and_clicks() {
        let mut buf = TraceBuffer::new(None);
        let start = 1_700_000_000.0;
        let data: Vec<f32> = (0..360_000)
            .map(|i| ((i as f32) * 0.01).sin() * 50.0)
            .collect(); // 1 h at 100 Hz
        buf.insert(Trace::new(Nslc::default(), start, 100.0, data));
        let mut h = Helicorder::new("heli");
        h.backend = RenderBackend::Cpu;
        h.total_span = 3600.0;
        h.row_span = 600.0;
        let ctx = Context::default();
        let end = start + 3599.0;
        let marks = [
            HeliMark::span(start + 100.0, start + 1300.0, Color32::RED, "quake"),
            HeliMark::pick(
                &Pick::manual(Nslc::default(), Phase::P, start + 50.0),
                &WaveStyle::default(),
            ),
        ];
        run(&ctx, &mut h, &buf, end, &marks, vec![], 0.0);
        assert!(h.memory_bytes() > 0);
        let p = pos2(500.0, 300.0);
        let r = run(
            &ctx,
            &mut h,
            &buf,
            end,
            &marks,
            vec![Event::PointerMoved(p)],
            0.1,
        );
        let hv = r.hover.expect("hover");
        let layout = HeliLayout::new(end, 600.0, 3600.0, &DisplayTz::UTC).unwrap();
        assert!(layout.locate(hv.time).is_some());
        assert_eq!(r.cursor_time, Some(hv.time));
        run(
            &ctx,
            &mut h,
            &buf,
            end,
            &marks,
            vec![Event::PointerButton {
                pos: p,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
            0.2,
        );
        let r = run(
            &ctx,
            &mut h,
            &buf,
            end,
            &marks,
            vec![Event::PointerButton {
                pos: p,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
            0.25,
        );
        assert!(
            matches!(r.events[..], [HeliEvent::TimeClicked { time, .. }] if (time - hv.time).abs() < 1.0),
            "{:?}",
            r.events
        );
        // Fixed / normalised / all scales and no clipping render too.
        for scale in [
            AmplitudeScale::Fixed { half_range: 10.0 },
            AmplitudeScale::Normalized,
            AmplitudeScale::AutoAll,
        ] {
            h.scale = scale;
            h.clip = false;
            run(&ctx, &mut h, &buf, end, &marks, vec![], 1.0);
        }
        // Empty buffer and bad end time.
        let empty = TraceBuffer::new(None);
        run(&ctx, &mut h, &empty, end, &[], vec![], 2.0);
        let r = run(&ctx, &mut h, &buf, f64::NAN, &[], vec![], 3.0);
        assert!(r.hover.is_none());
        // Tiny rows (line mode).
        h.row_span = 5.0;
        h.total_span = 20.0;
        run(&ctx, &mut h, &buf, end, &marks, vec![], 4.0);
    }
}
