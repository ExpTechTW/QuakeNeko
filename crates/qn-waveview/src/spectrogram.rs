//! `SpectrogramView`: a precomputed time × frequency dB grid drawn as a GPU
//! texture aligned to the shared time axis, with colour map, dB range and
//! linear/log frequency controls.
//!
//! The grid is row-major `[time][freq]`: time row `i` covers
//! `[t0 + i·dt, t0 + (i+1)·dt)`, frequency bin `j` is centred at `f0 + j·df`.
//! Non-finite cells are "no data" and left transparent.
//!
//! Uploads are incremental: if only `version` changed (same `t0`, `dt`,
//! `n_freq` and no fewer rows), rows from the previous end are uploaded.
//! Call [`SpectrogramView::invalidate`] if earlier rows changed in place.

use crate::colormap::ColorMap;
use crate::gpu::{RenderBackend, SpectroCallback, SpectroData, SpectroDraw};
use crate::overlay::{crisp, draw_time_axis, pill, tooltip};
use crate::scale::nice_ticks;
use crate::style::WaveStyle;
use crate::time_axis::{TickConfig, TimeTransform, TimeView, format_time, time_ticks};
use egui::{
    Align2, Color32, ColorImage, CornerRadius, FontId, IdSalt, Mesh, Pos2, Rect, Response, Sense,
    Shape, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, pos2, vec2,
};
use qn_core::Epoch;
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// A precomputed spectrogram (borrowed from the app).
#[derive(Clone, Copy, Debug)]
pub struct SpectrogramGrid<'a> {
    /// Start of time row 0.
    pub t0: Epoch,
    /// Time step between rows, seconds.
    pub dt: f64,
    /// Centre frequency of bin 0, Hz.
    pub f0: f64,
    /// Bin spacing, Hz.
    pub df: f64,
    pub n_time: usize,
    pub n_freq: usize,
    /// `n_time × n_freq` dB values, row-major `[time][freq]`.
    pub data: &'a [f32],
    /// Bump whenever `data` changes.
    pub version: u64,
}

impl SpectrogramGrid<'_> {
    /// Whether the dimensions are usable.
    pub fn is_valid(&self) -> bool {
        self.n_time > 0
            && self.n_freq > 0
            && self.data.len() >= self.n_time * self.n_freq
            && self.dt > 0.0
            && self.df > 0.0
            && self.t0.is_finite()
            && self.f0.is_finite()
    }

    /// End of the last row.
    pub fn t_end(&self) -> Epoch {
        self.t0 + self.n_time as f64 * self.dt
    }

    /// Centre frequency of the last bin.
    pub fn f_last(&self) -> f64 {
        self.f0 + (self.n_freq.max(1) - 1) as f64 * self.df
    }

    /// The `(row, bin)` cell at time `t` and frequency `f` (nearest bin centre).
    pub fn cell(&self, t: Epoch, f: f64) -> Option<(usize, usize)> {
        if !self.is_valid() {
            return None;
        }
        let r = ((t - self.t0) / self.dt).floor();
        let b = ((f - self.f0) / self.df).round();
        if !(r >= 0.0 && b >= 0.0) || r >= self.n_time as f64 || b >= self.n_freq as f64 {
            return None;
        }
        Some((r as usize, b as usize))
    }

    /// The dB value at `(t, f)`, if finite.
    pub fn value(&self, t: Epoch, f: f64) -> Option<f32> {
        let (r, b) = self.cell(t, f)?;
        Some(self.data[r * self.n_freq + b]).filter(|v| v.is_finite())
    }
}

/// Frequency axis scaling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FreqScale {
    #[default]
    Linear,
    Log,
}

/// Maps frequency `f` to `0` (bottom, `fmin`) … `1` (top, `fmax`).
pub fn freq_to_unit(f: f64, scale: FreqScale, fmin: f64, fmax: f64) -> f64 {
    match scale {
        FreqScale::Linear => (f - fmin) / (fmax - fmin),
        FreqScale::Log => (f / fmin).ln() / (fmax / fmin).ln(),
    }
}

/// Inverse of [`freq_to_unit`].
pub fn unit_to_freq(u: f64, scale: FreqScale, fmin: f64, fmax: f64) -> f64 {
    match scale {
        FreqScale::Linear => fmin + u * (fmax - fmin),
        FreqScale::Log => fmin * (fmax / fmin).powf(u),
    }
}

/// The displayed frequency range: `range` or the grid's, made valid for
/// `scale` (log needs `fmin > 0`).
pub fn display_freq_range(
    grid: &SpectrogramGrid<'_>,
    range: Option<(f64, f64)>,
    scale: FreqScale,
) -> (f64, f64) {
    let (mut lo, mut hi) = range.unwrap_or((grid.f0, grid.f_last()));
    if !(lo.is_finite() && hi.is_finite()) || hi <= lo {
        lo = grid.f0;
        hi = grid.f_last().max(grid.f0 + grid.df);
    }
    if scale == FreqScale::Log && lo <= 0.0 {
        lo = grid.df.min(hi * 0.5).max(hi * 1e-4);
    }
    (lo, hi.max(lo * (1.0 + 1e-9)))
}

/// The frequency range drawn for one channel. The configured maximum is capped
/// at that channel's Nyquist frequency, so a 20 Hz stream with a 0–25 Hz
/// setting fills its row with 0–10 Hz instead of leaving the top empty.
pub fn effective_freq_range(fmin: f64, fmax: f64, rate_hz: Option<f64>) -> (f64, f64) {
    let mut hi = if fmax.is_finite() { fmax } else { fmin };
    if let Some(rate) = rate_hz.filter(|r| r.is_finite() && *r > 0.0) {
        hi = hi.min(rate * 0.5);
    }
    let lo = if fmin.is_finite() { fmin.min(hi) } else { hi };
    let hi = if hi > lo { hi } else { lo + 1e-3 };
    (lo, hi)
}

/// Fractional row at the left edge of the plot, and rows per physical pixel.
/// The GPU shader and the alignment tests both use this, so they cannot drift.
pub fn spectro_mapping(view: &TimeView, grid_t0: f64, grid_dt: f64, width_px: f64) -> (f64, f64) {
    let dt = if grid_dt.is_finite() && grid_dt > 0.0 {
        grid_dt
    } else {
        1.0
    };
    let w = if width_px.is_finite() && width_px > 0.0 {
        width_px
    } else {
        1.0
    };
    let span = if view.span().is_finite() && view.span() > 0.0 {
        view.span()
    } else {
        dt
    };
    ((view.t0 - grid_t0) / dt, span / w / dt)
}

/// Horizontal padding inside a frequency chip, and the gap kept clear of the
/// row's top and bottom (the separators sit on those edges).
const FREQ_LABEL_PAD_X: f32 = 4.0;
const FREQ_LABEL_PAD_Y: f32 = 1.5;
const FREQ_LABEL_MARGIN: f32 = 2.0;
const FREQ_LABEL_LEFT: f32 = 4.0;

/// Chip rectangles for the frequency ticks, each fully inside `row`.
///
/// A tick that would be centred on the top or bottom edge is shifted in, so
/// the chip does not sit on the row separator. Ticks that cannot fit with a
/// one-pixel margin are omitted rather than clipped.
pub fn freq_label_layout(
    row: Rect,
    fmin: f64,
    fmax: f64,
    measure: impl Fn(&str) -> egui::Vec2,
) -> Vec<(String, Rect)> {
    if fmax <= fmin || row.height() < 8.0 || row.width() < 8.0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for f in freq_ticks(fmin, fmax, FreqScale::Linear, 4) {
        let u = freq_to_unit(f, FreqScale::Linear, fmin, fmax) as f32;
        if !(0.0..=1.0).contains(&u) {
            continue;
        }
        let text = format!("{} Hz", format_freq(f));
        let size = measure(&text);
        if !(size.x.is_finite() && size.y.is_finite()) || size.x <= 0.0 || size.y <= 0.0 {
            continue;
        }
        let chip = size + vec2(FREQ_LABEL_PAD_X, FREQ_LABEL_PAD_Y) * 2.0;
        let margin_y = FREQ_LABEL_MARGIN.min((row.height() - chip.y).max(0.0) * 0.5);
        let min_y = row.top() + margin_y;
        let max_y = (row.bottom() - margin_y - chip.y).max(min_y);
        let y = (row.bottom() - u * row.height() - chip.y * 0.5).clamp(min_y, max_y);
        let margin_x = FREQ_LABEL_MARGIN.min((row.width() - chip.x).max(0.0) * 0.5);
        let min_x = row.left() + margin_x;
        let max_x = (row.right() - margin_x - chip.x).max(min_x);
        let x = (row.left() + FREQ_LABEL_LEFT).clamp(min_x, max_x);
        let r = Rect::from_min_size(pos2(x, y), chip);
        if row.contains_rect(r) && r.top() >= row.top() + 1.0 && r.bottom() <= row.bottom() - 1.0 {
            out.push((text, r));
        }
    }
    out
}

/// Frequency tick labels drawn on top of a spectrogram row.
///
/// Each label sits on a small background chip, fully inside `rect`, so the
/// image underneath cannot cover the glyphs and the top and bottom chips
/// stay off the row separators.
pub fn paint_freq_labels(
    painter: &egui::Painter,
    rect: Rect,
    fmin: f64,
    fmax: f64,
    color: Color32,
    font: FontId,
    bg: Color32,
) {
    let labels = freq_label_layout(rect, fmin, fmax, |text| {
        painter
            .layout_no_wrap(text.to_owned(), font.clone(), color)
            .size()
    });
    for (text, chip) in labels {
        painter.rect_filled(chip, CornerRadius::same(3), bg);
        let galley = painter.layout_no_wrap(text, font.clone(), color);
        painter.galley(
            chip.min + vec2(FREQ_LABEL_PAD_X, FREQ_LABEL_PAD_Y),
            galley,
            color,
        );
    }
}

/// Frequency tick values: 1-2-5 for linear, 1-2-5 per decade for log.
pub fn freq_ticks(fmin: f64, fmax: f64, scale: FreqScale, max_ticks: usize) -> Vec<f64> {
    match scale {
        FreqScale::Linear => nice_ticks(fmin, fmax, max_ticks),
        FreqScale::Log => {
            if !(fmin > 0.0 && fmax > fmin) {
                return Vec::new();
            }
            let mut out = Vec::new();
            let mut e = fmin.log10().floor() as i32;
            while 10f64.powi(e) <= fmax * 1.0001 && out.len() < 64 {
                for m in [1.0, 2.0, 5.0] {
                    let f = m * 10f64.powi(e);
                    if f >= fmin * 0.9999 && f <= fmax * 1.0001 {
                        out.push(f);
                    }
                }
                e += 1;
            }
            if out.len() > max_ticks.max(2) {
                out.retain(|f| (f.log10() - f.log10().round()).abs() < 1e-9);
            }
            out
        }
    }
}

/// Compact frequency text: `0.5`, `12`, `1.5k`.
pub fn format_freq(f: f64) -> String {
    if f >= 1000.0 {
        format!("{}k", trim(f / 1000.0))
    } else {
        trim(f)
    }
}

fn trim(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Something the user did.
#[derive(Clone, Debug, PartialEq)]
pub enum SpectroEvent {
    DbRangeChanged(f32, f32),
    ColorMapChanged(ColorMap),
    FreqScaleChanged(FreqScale),
    TimeClicked(Epoch),
}

/// What is under the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpectroHover {
    pub time: Epoch,
    pub freq: f64,
    pub db: Option<f32>,
}

/// Result of [`SpectrogramView::show`].
pub struct SpectrogramResponse {
    pub response: Response,
    pub events: Vec<SpectroEvent>,
    pub hover: Option<SpectroHover>,
    pub cursor_time: Option<Epoch>,
}

/// The spectrogram widget.
pub struct SpectrogramView {
    pub colormap: ColorMap,
    /// dB mapped to the bottom and top of the colour map.
    pub db_range: (f32, f32),
    pub freq_scale: FreqScale,
    /// Displayed frequency range (default: the grid's).
    pub freq_range: Option<(f64, f64)>,
    /// Bilinear interpolation between cells.
    pub smooth: bool,
    /// Show the colour-map / dB / scale controls above the plot.
    pub show_controls: bool,
    pub show_colorbar: bool,
    pub show_axis: bool,
    pub axis: TickConfig,
    pub style: Arc<WaveStyle>,
    pub backend: RenderBackend,
    /// Width of the frequency-label gutter (match the wave stack's
    /// `label_width` to align the time axes).
    pub gutter: Option<f32>,
    /// Image only: no panel, border, axes or tooltip. The host clips to the
    /// row and draws frequency labels.
    pub chromeless: bool,
    id_salt: IdSalt,
    epoch: u64,
    shared: Option<SpectroData>,
    cpu: Option<(u64, TextureHandle)>,
}

impl SpectrogramView {
    pub fn new(id_salt: impl Hash + std::fmt::Debug) -> Self {
        Self {
            colormap: ColorMap::Viridis,
            db_range: (-160.0, -60.0),
            freq_scale: FreqScale::Linear,
            freq_range: None,
            smooth: false,
            show_controls: true,
            show_colorbar: true,
            show_axis: true,
            axis: TickConfig::default(),
            style: Arc::new(WaveStyle::default()),
            backend: RenderBackend::Gpu,
            gutter: None,
            chromeless: false,
            id_salt: IdSalt::new(id_salt),
            epoch: 0,
            shared: None,
            cpu: None,
        }
    }

    /// Forces a full re-upload on the next frame.
    pub fn invalidate(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.shared = None;
        self.cpu = None;
    }

    fn layout_key(&self, g: &SpectrogramGrid<'_>) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            g.t0.to_bits(),
            g.dt.to_bits(),
            g.f0.to_bits(),
            g.df.to_bits(),
            g.n_freq,
            self.epoch,
        )
            .hash(&mut h);
        h.finish()
    }

    /// The grid shared with the GPU, copied only when it changed.
    fn shared(&mut self, g: &SpectrogramGrid<'_>) -> SpectroData {
        let key = self.layout_key(g);
        let n = g.n_time * g.n_freq;
        let fresh = match &self.shared {
            Some(s) => {
                s.key != key
                    || s.version != g.version
                    || s.n_time != g.n_time
                    || s.n_freq != g.n_freq
            }
            None => true,
        };
        if fresh {
            self.shared = Some(SpectroData {
                key,
                version: g.version,
                n_time: g.n_time,
                n_freq: g.n_freq,
                data: Arc::new(g.data[..n.min(g.data.len())].to_vec()),
            });
        }
        self.shared.clone().unwrap_or(SpectroData {
            key,
            version: 0,
            n_time: 0,
            n_freq: 0,
            data: Arc::new(Vec::new()),
        })
    }

    /// Draws `grid` over the time window `view` (share it with the wave stack).
    pub fn show(
        &mut self,
        ui: &mut Ui,
        grid: &SpectrogramGrid<'_>,
        view: &TimeView,
        linked_cursor: Option<Epoch>,
    ) -> SpectrogramResponse {
        let style = self.style.clone();
        let mut events = Vec::new();
        if self.show_controls {
            self.controls(ui, &mut events);
        }
        let ppp = ui.ctx().pixels_per_point();
        let avail = ui.available_size_before_wrap();
        let size = if self.chromeless {
            vec2(
                if avail.x.is_finite() && avail.x > 1.0 {
                    avail.x
                } else {
                    1.0
                },
                if avail.y.is_finite() && avail.y > 1.0 {
                    avail.y
                } else {
                    1.0
                },
            )
        } else {
            vec2(
                if avail.x.is_finite() {
                    avail.x.max(200.0)
                } else {
                    800.0
                },
                if avail.y.is_finite() {
                    avail.y.max(80.0)
                } else {
                    240.0
                },
            )
        };
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let id = response.id.with_salt(self.id_salt);
        let axis_h = if self.show_axis {
            style.axis_height
        } else {
            0.0
        };
        let gutter = self
            .gutter
            .unwrap_or(style.label_width)
            .clamp(0.0, rect.width() * 0.4);
        let bar_w = if self.show_colorbar {
            style.colorbar_width + 44.0
        } else {
            0.0
        };
        let plot = Rect::from_min_max(
            pos2(rect.left() + gutter, rect.top()),
            pos2(rect.right() - bar_w, rect.bottom() - axis_h),
        );
        let painter = ui.painter_at(rect);
        let radius = CornerRadius::same(if self.chromeless {
            0
        } else {
            style.corner_radius.clamp(0.0, 255.0) as u8
        });
        if !self.chromeless {
            painter.rect_filled(rect, radius, style.background);
            painter.rect_filled(plot, radius, style.panel);
        }
        let tr = TimeTransform::new(*view, plot.left(), plot.right());
        let (fmin, fmax) = display_freq_range(grid, self.freq_range, self.freq_scale);
        let (db_lo, db_hi) = (
            self.db_range.0.min(self.db_range.1),
            self.db_range
                .0
                .max(self.db_range.1)
                .max(self.db_range.0.min(self.db_range.1) + 1e-3),
        );

        if grid.is_valid() && plot.width() > 1.0 && plot.height() > 1.0 {
            match self.backend {
                RenderBackend::Gpu => {
                    let data = self.shared(grid);
                    let w_px = (plot.width() * ppp) as f64;
                    let (row_at_x0, rows_per_px) = spectro_mapping(view, grid.t0, grid.dt, w_px);
                    let draw = SpectroDraw {
                        rect_px: [
                            plot.left() * ppp,
                            plot.top() * ppp,
                            plot.right() * ppp,
                            plot.bottom() * ppp,
                        ],
                        row_at_x0,
                        rows_per_px,
                        fmin,
                        fmax,
                        f0: grid.f0,
                        df: grid.df,
                        db_min: db_lo,
                        db_max: db_hi,
                        log_freq: self.freq_scale == FreqScale::Log,
                        smooth: self.smooth,
                        colormap: self.colormap,
                        corner_px: if self.chromeless {
                            0.0
                        } else {
                            style.corner_radius * ppp
                        },
                    };
                    let frame = ui.ctx().cumulative_frame_nr();
                    ui.painter_at(plot)
                        .add(egui_wgpu::Callback::new_paint_callback(
                            plot,
                            SpectroCallback {
                                id: id.value(),
                                frame,
                                data,
                                draw,
                            },
                        ));
                }
                RenderBackend::Cpu => {
                    let img_w = ((plot.width() * ppp) as usize).clamp(1, 2048);
                    let img_h = ((plot.height() * ppp) as usize).clamp(1, 1024);
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    (
                        self.layout_key(grid),
                        grid.version,
                        view.t0.to_bits(),
                        view.t1.to_bits(),
                        img_w,
                        img_h,
                    )
                        .hash(&mut h);
                    (
                        db_lo.to_bits(),
                        db_hi.to_bits(),
                        self.colormap,
                        self.freq_scale,
                        fmin.to_bits(),
                        fmax.to_bits(),
                    )
                        .hash(&mut h);
                    let key = h.finish();
                    if self.cpu.as_ref().is_none_or(|(k, _)| *k != key) {
                        let img = render_cpu(
                            grid,
                            view,
                            img_w,
                            img_h,
                            (fmin, fmax),
                            self.freq_scale,
                            (db_lo, db_hi),
                            self.colormap,
                        );
                        let tex =
                            ui.ctx()
                                .load_texture("qn_spectrogram", img, TextureOptions::NEAREST);
                        self.cpu = Some((key, tex));
                    }
                    if let Some((_, tex)) = &self.cpu {
                        painter.image(
                            tex.id(),
                            plot,
                            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                }
            }
        } else {
            painter.text(
                plot.center(),
                Align2::CENTER_CENTER,
                "No spectrogram",
                style.label_font(),
                style.label_dim,
            );
        }

        // Frequency axis. A row inside the wave stack draws its own labels.
        if !self.chromeless {
            for f in freq_ticks(
                fmin,
                fmax,
                self.freq_scale,
                ((plot.height() / 28.0) as usize).max(2),
            ) {
                let u = freq_to_unit(f, self.freq_scale, fmin, fmax) as f32;
                if !(0.0..=1.0).contains(&u) {
                    continue;
                }
                let y = crisp(plot.bottom() - u * plot.height(), ppp);
                painter.hline(
                    plot.left() - 4.0..=plot.left(),
                    y,
                    Stroke::new(1.0, style.axis_tick),
                );
                painter.hline(plot.x_range(), y, Stroke::new(1.0 / ppp, style.grid_minor));
                // Keep the end labels inside the widget (the top tick sits on its edge).
                let half = style.axis_font_size * 0.6;
                let ly = y.clamp(rect.top() + half, rect.bottom() - half);
                painter.text(
                    pos2(plot.left() - 6.0, ly),
                    Align2::RIGHT_CENTER,
                    format_freq(f),
                    style.axis_font(),
                    style.axis_text,
                );
            }
            painter.text(
                pos2(rect.left() + 6.0, plot.top() + 4.0),
                Align2::LEFT_TOP,
                "Hz",
                style.badge_font(),
                style.label_dim,
            );
        }

        // Time axis.
        let ticks = time_ticks(view, plot.width(), &self.axis);
        if self.show_axis {
            let axis = Rect::from_min_max(
                pos2(plot.left(), plot.bottom()),
                pos2(plot.right(), rect.bottom()),
            );
            draw_time_axis(&painter, axis, &tr, &ticks, &style);
        }

        // Colour bar.
        if self.show_colorbar {
            let bar = Rect::from_min_max(
                pos2(plot.right() + 10.0, plot.top() + 6.0),
                pos2(
                    plot.right() + 10.0 + style.colorbar_width,
                    plot.bottom() - 6.0,
                ),
            );
            painter.add(Shape::mesh(colorbar_mesh(bar, self.colormap, 64)));
            painter.rect_stroke(
                bar,
                CornerRadius::same(3),
                Stroke::new(1.0, style.panel_border),
                StrokeKind::Outside,
            );
            for (v, y) in [
                (db_hi, bar.top()),
                (0.5 * (db_lo + db_hi), bar.center().y),
                (db_lo, bar.bottom()),
            ] {
                painter.text(
                    pos2(bar.right() + 4.0, y),
                    Align2::LEFT_CENTER,
                    format!("{v:.0}"),
                    style.badge_font(),
                    style.axis_text,
                );
            }
            painter.text(
                pos2(bar.center().x, rect.bottom() - 4.0),
                Align2::CENTER_BOTTOM,
                "dB",
                style.badge_font(),
                style.label_dim,
            );
        }

        // Cursor. Time, frequency and dB. The stack also lists the channel when
        // it still owns the pointer; this tooltip covers the row itself.
        let pointer = response.hover_pos().filter(|p| plot.contains(*p));
        let mut hover = None;
        let cursor_time = pointer.map(|p| tr.x_to_time(p.x));
        if let Some(t) = cursor_time.or(linked_cursor).filter(|t| view.contains(*t)) {
            let x = crisp(tr.time_to_x(t), ppp);
            painter.vline(
                x,
                plot.y_range(),
                Stroke::new(style.crosshair_width, style.crosshair),
            );
        }
        if let (Some(p), Some(t)) = (pointer, cursor_time) {
            let u = ((plot.bottom() - p.y) / plot.height()) as f64;
            let f = unit_to_freq(u, self.freq_scale, fmin, fmax);
            let db = grid.value(t, f);
            hover = Some(SpectroHover {
                time: t,
                freq: f,
                db,
            });
            let mut lines = vec![
                (
                    format!(
                        "{} {}",
                        format_time(t, &self.axis.tz, 2),
                        self.axis.tz.label()
                    ),
                    style.tooltip_text,
                ),
                (format!("{} Hz", format_freq(f)), style.tooltip_text),
            ];
            if let Some(d) = db {
                lines.push((format!("{d:.1} dB"), style.accent));
            }
            tooltip(&painter, p, rect, &lines, &style);
            if response.clicked() {
                events.push(SpectroEvent::TimeClicked(t));
            }
        }
        if !self.chromeless {
            if !grid.is_valid() {
                pill(
                    &painter,
                    plot.right_top() + vec2(-6.0, 6.0),
                    Align2::RIGHT_TOP,
                    "empty",
                    style.badge_font(),
                    style.badge_bg,
                    style.badge_text,
                );
            }
            painter.rect_stroke(
                plot,
                radius,
                Stroke::new(1.0, style.panel_border),
                StrokeKind::Inside,
            );
        }
        SpectrogramResponse {
            response,
            events,
            hover,
            cursor_time,
        }
    }

    fn controls(&mut self, ui: &mut Ui, events: &mut Vec<SpectroEvent>) {
        ui.horizontal(|ui| {
            let before = self.colormap;
            egui::ComboBox::from_id_salt(("qn_spectro_cmap", self.id_salt.value()))
                .selected_text(self.colormap.name())
                .show_ui(ui, |ui| {
                    for m in ColorMap::ALL {
                        ui.selectable_value(&mut self.colormap, m, m.name());
                    }
                });
            if self.colormap != before {
                events.push(SpectroEvent::ColorMapChanged(self.colormap));
            }
            ui.label("dB");
            let (mut lo, mut hi) = self.db_range;
            let a = ui.add(
                egui::DragValue::new(&mut lo)
                    .speed(0.5)
                    .range(-400.0..=hi - 1.0),
            );
            let b = ui.add(
                egui::DragValue::new(&mut hi)
                    .speed(0.5)
                    .range(lo + 1.0..=400.0),
            );
            if (a.changed() || b.changed()) && (lo, hi) != self.db_range {
                self.db_range = (lo, hi);
                events.push(SpectroEvent::DbRangeChanged(lo, hi));
            }
            let log = self.freq_scale == FreqScale::Log;
            if ui.selectable_label(!log, "lin").clicked() && log {
                self.freq_scale = FreqScale::Linear;
                events.push(SpectroEvent::FreqScaleChanged(self.freq_scale));
            }
            if ui.selectable_label(log, "log").clicked() && !log {
                self.freq_scale = FreqScale::Log;
                events.push(SpectroEvent::FreqScaleChanged(self.freq_scale));
            }
            ui.checkbox(&mut self.smooth, "smooth");
        });
    }
}

/// A vertical colour-bar mesh (bottom = low).
pub fn colorbar_mesh(r: Rect, map: ColorMap, steps: usize) -> Mesh {
    let steps = steps.clamp(2, 256);
    let mut mesh = Mesh::default();
    for i in 0..=steps {
        let u = i as f32 / steps as f32;
        let y = r.bottom() - u * r.height();
        let c = map.sample_smooth(u);
        mesh.colored_vertex(pos2(r.left(), y), c);
        mesh.colored_vertex(pos2(r.right(), y), c);
        if i > 0 {
            let b = (2 * i) as u32;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b + 1, b);
        }
    }
    mesh
}

/// CPU rendering of the spectrogram at `w × h` pixels (top row = `fmax`),
/// the same mapping as the GPU shader. No-data cells are transparent.
#[allow(clippy::too_many_arguments)]
pub fn render_cpu(
    grid: &SpectrogramGrid<'_>,
    view: &TimeView,
    w: usize,
    h: usize,
    freq: (f64, f64),
    scale: FreqScale,
    db: (f32, f32),
    map: ColorMap,
) -> ColorImage {
    let mut img = ColorImage::filled([w.max(1), h.max(1)], Color32::TRANSPARENT);
    if !grid.is_valid() {
        return img;
    }
    let lut = map.lut_rgba8();
    let span = (db.1 - db.0).max(1e-6);
    let bins: Vec<Option<usize>> = (0..h)
        .map(|y| {
            let u = 1.0 - (y as f64 + 0.5) / h as f64;
            let f = unit_to_freq(u, scale, freq.0, freq.1);
            let b = ((f - grid.f0) / grid.df).round();
            (b >= 0.0 && b < grid.n_freq as f64).then_some(b as usize)
        })
        .collect();
    for x in 0..w {
        let t = view.t0 + (x as f64 + 0.5) / w as f64 * view.span();
        let r = ((t - grid.t0) / grid.dt).floor();
        if !(r >= 0.0 && r < grid.n_time as f64) {
            continue;
        }
        let row = &grid.data[r as usize * grid.n_freq..(r as usize + 1) * grid.n_freq];
        for (y, b) in bins.iter().enumerate() {
            if let Some(b) = b
                && row[*b].is_finite()
            {
                let i = crate::colormap::lut_index((row[*b] - db.0) / span);
                let [cr, cg, cb, _] = lut[i];
                img.pixels[y * w + x] = Color32::from_rgb(cr, cg, cb);
            }
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, RawInput};

    fn grid(data: &[f32], n_time: usize, n_freq: usize) -> SpectrogramGrid<'_> {
        SpectrogramGrid {
            t0: 100.0,
            dt: 1.0,
            f0: 0.0,
            df: 0.5,
            n_time,
            n_freq,
            data,
            version: 1,
        }
    }

    #[test]
    fn grid_cells_and_values() {
        let data: Vec<f32> = (0..12).map(|i| i as f32).collect();
        let g = grid(&data, 3, 4);
        assert!(g.is_valid());
        assert_eq!(g.t_end(), 103.0);
        assert_eq!(g.f_last(), 1.5);
        assert_eq!(g.cell(100.0, 0.0), Some((0, 0)));
        assert_eq!(g.cell(101.9, 0.7), Some((1, 1)));
        assert_eq!(g.cell(102.5, 1.5), Some((2, 3)));
        assert_eq!(g.cell(99.9, 0.0), None);
        assert_eq!(g.cell(103.0, 0.0), None);
        assert_eq!(g.cell(100.0, 1.8), None);
        assert_eq!(g.cell(100.0, f64::NAN), None);
        assert_eq!(g.value(101.5, 1.0), Some(6.0));
        let mut nan = data.clone();
        nan[6] = f32::NAN;
        assert_eq!(grid(&nan, 3, 4).value(101.5, 1.0), None);
        assert!(!grid(&data, 4, 4).is_valid(), "too little data");
        assert!(!grid(&data, 0, 4).is_valid());
        assert_eq!(grid(&data, 4, 4).cell(100.0, 0.0), None);
    }

    #[test]
    fn freq_mapping_round_trips() {
        for scale in [FreqScale::Linear, FreqScale::Log] {
            for u in [0.0, 0.25, 0.5, 1.0] {
                let f = unit_to_freq(u, scale, 0.5, 50.0);
                assert!((freq_to_unit(f, scale, 0.5, 50.0) - u).abs() < 1e-12);
            }
        }
        assert_eq!(unit_to_freq(0.5, FreqScale::Linear, 0.0, 10.0), 5.0);
        assert!((unit_to_freq(0.5, FreqScale::Log, 1.0, 100.0) - 10.0).abs() < 1e-9);
    }

    #[test]
    fn display_range_is_valid_for_log() {
        let data = vec![0.0; 8];
        let g = grid(&data, 2, 4);
        assert_eq!(display_freq_range(&g, None, FreqScale::Linear), (0.0, 1.5));
        let (lo, hi) = display_freq_range(&g, None, FreqScale::Log);
        assert!(lo > 0.0 && hi == 1.5);
        assert_eq!(
            display_freq_range(&g, Some((0.2, 1.0)), FreqScale::Log),
            (0.2, 1.0)
        );
        assert_eq!(
            display_freq_range(&g, Some((5.0, 1.0)), FreqScale::Linear),
            (0.0, 1.5)
        );
        assert_eq!(
            display_freq_range(&g, Some((f64::NAN, 1.0)), FreqScale::Linear),
            (0.0, 1.5)
        );
    }

    #[test]
    fn frequency_ticks_and_labels() {
        assert_eq!(
            freq_ticks(0.0, 50.0, FreqScale::Linear, 5),
            vec![0.0, 10.0, 20.0, 30.0, 40.0, 50.0]
        );
        assert_eq!(
            freq_ticks(0.5, 50.0, FreqScale::Log, 20),
            vec![0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0]
        );
        assert_eq!(
            freq_ticks(0.05, 500.0, FreqScale::Log, 4),
            vec![0.1, 1.0, 10.0, 100.0]
        );
        assert!(freq_ticks(0.0, 50.0, FreqScale::Log, 5).is_empty());
        assert_eq!(format_freq(0.5), "0.5");
        assert_eq!(format_freq(12.0), "12");
        assert_eq!(format_freq(1500.0), "1.5k");
    }

    #[test]
    fn cpu_render_matches_mapping() {
        // 2 rows × 2 bins; row 1 bin 1 = top of the dB range.
        let data = [0.0, 0.0, 0.0, 100.0];
        let g = SpectrogramGrid {
            t0: 0.0,
            dt: 1.0,
            f0: 0.0,
            df: 1.0,
            n_time: 2,
            n_freq: 2,
            data: &data,
            version: 1,
        };
        let img = render_cpu(
            &g,
            &TimeView::new(0.0, 2.0),
            4,
            2,
            (-0.5, 1.5),
            FreqScale::Linear,
            (0.0, 100.0),
            ColorMap::Grayscale,
        );
        assert_eq!(img.size, [4, 2]);
        assert_eq!(img.pixels[3], Color32::WHITE, "top-right = row 1, bin 1");
        assert_eq!(img.pixels[0], Color32::BLACK);
        assert_eq!(img.pixels[4 + 3], Color32::BLACK);
        // Outside the grid in time: transparent.
        let img = render_cpu(
            &g,
            &TimeView::new(-2.0, 0.0),
            2,
            2,
            (-0.5, 1.5),
            FreqScale::Linear,
            (0.0, 100.0),
            ColorMap::Grayscale,
        );
        assert!(img.pixels.iter().all(|p| *p == Color32::TRANSPARENT));
        let bad = SpectrogramGrid { n_time: 0, ..g };
        let img = render_cpu(
            &bad,
            &TimeView::new(0.0, 2.0),
            2,
            2,
            (0.0, 1.0),
            FreqScale::Log,
            (0.0, 1.0),
            ColorMap::Viridis,
        );
        assert!(img.pixels.iter().all(|p| *p == Color32::TRANSPARENT));
    }

    #[test]
    fn drawn_image_does_not_include_columns_after_the_view() {
        // Columns 0..9 are dark; column 15 (entirely after the view) is white.
        let mut data = vec![0.0f32; 20];
        data[15] = 100.0;
        let g = SpectrogramGrid {
            t0: 0.0,
            dt: 1.0,
            f0: 0.0,
            df: 1.0,
            n_time: 20,
            n_freq: 1,
            data: &data,
            version: 1,
        };
        let now = 10.0;
        let view = TimeView::new(0.0, now);
        let img = render_cpu(
            &g,
            &view,
            40,
            1,
            (0.0, 1.0),
            FreqScale::Linear,
            (0.0, 100.0),
            ColorMap::Grayscale,
        );
        assert!(
            img.pixels.iter().all(|p| p.r() < 250),
            "a column after now is not drawn"
        );
        let (row0, per_px) = spectro_mapping(&view, g.t0, g.dt, 40.0);
        let right = g.t0 + (row0 + per_px * 40.0) * g.dt;
        assert!((right - now).abs() < 1e-6, "the image's right edge is now");
    }

    #[test]
    fn colorbar_has_quads() {
        let m = colorbar_mesh(
            Rect::from_min_size(Pos2::ZERO, vec2(10.0, 100.0)),
            ColorMap::Magma,
            8,
        );
        assert_eq!(m.vertices.len(), 18);
        assert_eq!(m.indices.len(), 8 * 6);
        assert_eq!(m.vertices[0].color, ColorMap::Magma.sample_smooth(0.0));
    }

    #[test]
    fn widget_runs_and_reports_hover() {
        let data: Vec<f32> = (0..60 * 32)
            .map(|i| -150.0 + (i % 32) as f32 * 2.0)
            .collect();
        let g = SpectrogramGrid {
            t0: 0.0,
            dt: 1.0,
            f0: 0.0,
            df: 1.0,
            n_time: 60,
            n_freq: 32,
            data: &data,
            version: 1,
        };
        let ctx = Context::default();
        let mut v = SpectrogramView::new("spec");
        v.backend = RenderBackend::Cpu;
        let view = TimeView::new(0.0, 60.0);
        let run = |v: &mut SpectrogramView, events: Vec<Event>, t: f64| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 400.0))),
                time: Some(t),
                events,
                ..Default::default()
            };
            let mut out = None;
            ctx.run_ui(input, |ui| out = Some(v.show(ui, &g, &view, None)))
                .drop_without_applying_deltas();
            out.unwrap()
        };
        run(&mut v, vec![], 0.0);
        let r = run(&mut v, vec![Event::PointerMoved(pos2(500.0, 200.0))], 0.1);
        let hv = r.hover.expect("hover");
        assert!(hv.time > 0.0 && hv.time < 60.0);
        assert!(hv.freq >= 0.0 && hv.freq <= 31.0);
        assert!(hv.db.is_some());
        v.freq_scale = FreqScale::Log;
        v.show_controls = false;
        run(&mut v, vec![], 0.2);
        v.invalidate();
        // Gpu backend path (no renderer installed: the callback is just recorded).
        v.backend = RenderBackend::Gpu;
        run(&mut v, vec![], 0.3);
        let shared = v.shared.clone().unwrap();
        assert_eq!(
            (shared.n_time, shared.n_freq, shared.data.len()),
            (60, 32, 60 * 32)
        );
        let key = shared.key;
        run(&mut v, vec![], 0.4);
        assert!(
            Arc::ptr_eq(&shared.data, &v.shared.clone().unwrap().data),
            "no copy when unchanged"
        );
        v.invalidate();
        run(&mut v, vec![], 0.5);
        assert_ne!(v.shared.clone().unwrap().key, key);
        // Invalid grid draws a placeholder.
        let empty = SpectrogramGrid { n_time: 0, ..g };
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 400.0))),
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            v.show(ui, &empty, &view, Some(30.0));
        })
        .drop_without_applying_deltas();
    }

    #[test]
    fn nyquist_caps_the_displayed_range_and_fills_the_row() {
        // 20 Hz, nfft 64: bins 0..=32, last centre exactly at Nyquist (10 Hz).
        let df = 20.0_f64 / 64.0;
        let n_freq = 33;
        assert!((df * 32.0 - 10.0).abs() < 1e-9);
        let (lo, hi) = effective_freq_range(0.0, 25.0, Some(20.0));
        assert!((lo - 0.0).abs() < 1e-12 && (hi - 10.0).abs() < 1e-12);
        assert_eq!(
            effective_freq_range(0.0, 25.0, Some(40.0)),
            effective_freq_range(0.0, 20.0, Some(40.0))
        );
        let data = vec![80.0f32; n_freq];
        let grid = SpectrogramGrid {
            t0: 0.0,
            dt: 1.0,
            f0: 0.0,
            df,
            n_time: 1,
            n_freq,
            data: &data,
            version: 1,
        };
        let view = TimeView::new(0.0, 1.0);
        let full = render_cpu(
            &grid,
            &view,
            8,
            40,
            (lo, hi),
            FreqScale::Linear,
            (0.0, 100.0),
            ColorMap::Grayscale,
        );
        assert!(
            full.pixels.iter().all(|p| p.a() == 255),
            "0–10 Hz on a 20 Hz channel paints every row of the image"
        );
        let uncapped = render_cpu(
            &grid,
            &view,
            8,
            40,
            (0.0, 25.0),
            FreqScale::Linear,
            (0.0, 100.0),
            ColorMap::Grayscale,
        );
        assert_eq!(uncapped.pixels[0].a(), 0, "above Nyquist stays empty");
        assert_eq!(uncapped.pixels[uncapped.pixels.len() - 1].a(), 255);
    }

    #[test]
    fn frequency_tick_labels_sit_inside_the_row() {
        let row = Rect::from_min_max(pos2(100.0, 50.0), pos2(900.0, 250.0));
        // 0, 5 and 10 Hz. The 0 Hz and 10 Hz ticks are centred on the row edges
        // before the layout shifts them in.
        let labels = freq_label_layout(row, 0.0, 10.0, |text| vec2(text.len() as f32 * 6.5, 12.0));
        let texts: Vec<&str> = labels.iter().map(|(t, _)| t.as_str()).collect();
        assert!(texts.contains(&"0 Hz"), "{texts:?}");
        assert!(texts.contains(&"10 Hz"), "{texts:?}");
        assert!(texts.contains(&"5 Hz"), "{texts:?}");
        assert!(!labels.is_empty());
        for (text, r) in &labels {
            assert!(row.contains_rect(*r), "{text} {r:?} is outside {row:?}");
            assert!(
                r.top() >= row.top() + 1.0,
                "{text} overlaps the top separator"
            );
            assert!(
                r.bottom() <= row.bottom() - 1.0,
                "{text} overlaps the bottom separator"
            );
            assert!(
                (r.height() - (12.0 + FREQ_LABEL_PAD_Y * 2.0)).abs() < 1e-3,
                "{text} chip does not hold the full glyph box"
            );
        }
        let top = labels.iter().find(|(t, _)| t == "10 Hz").unwrap().1;
        let bottom = labels.iter().find(|(t, _)| t == "0 Hz").unwrap().1;
        assert!(
            top.top() < row.top() + 8.0,
            "10 Hz should stay near the top"
        );
        assert!(
            bottom.bottom() > row.bottom() - 8.0,
            "0 Hz should stay near the bottom"
        );
    }
}
