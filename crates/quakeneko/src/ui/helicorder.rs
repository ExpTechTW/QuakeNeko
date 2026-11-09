//! The helicorder: one channel drawn as consecutive rows of N minutes.
//!
//! Drawing sits behind [`HeliRenderer`]: [`StackHeliRenderer`] uses qn-waveview's GPU
//! [`Helicorder`], [`PainterHeliRenderer`] is the "Basic" fallback.

use std::sync::Arc;

use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke};
use qn_core::{Epoch, Nslc, Pick, TraceBuffer};
use qn_waveview::{
    AmplitudeScale, DisplayTz, HeliEvent, HeliMark, Helicorder, RenderBackend, WaveStyle,
};

use crate::app::Core;
use crate::backend::TimeWindow;
use crate::config::WaveStyleConfig;
use crate::i18n::{tr, tr_args};
use crate::state::streams::StreamStore;
use crate::timefmt::TimeZoneChoice;
use crate::ui::waveview::{minmax_columns, time_to_x, visible_mean, x_to_time};

/// What a helicorder renderer needs.
pub struct HeliInput<'a> {
    /// Channel.
    pub nslc: &'a Nslc,
    /// Data (for the basic renderer).
    pub streams: &'a StreamStore,
    /// The channel's buffer, if any data is held.
    pub buffer: Option<&'a TraceBuffer>,
    /// Rows, oldest first (for the basic renderer).
    pub rows: Vec<TimeWindow>,
    /// Seconds per row.
    pub row_span: f64,
    /// Seconds shown.
    pub total_span: f64,
    /// Picks (drawn as marks).
    pub picks: &'a [Pick],
    /// Style.
    pub style: Arc<WaveStyle>,
    /// The app's waveform settings (for the basic renderer).
    pub wave_cfg: &'a WaveStyleConfig,
    /// Time zone of the row labels.
    pub tz: TimeZoneChoice,
    /// The same, for qn-waveview.
    pub display_tz: DisplayTz,
    /// Live end (newest time).
    pub now: Epoch,
    /// Cursor time from another widget (last frame).
    pub linked_cursor: Option<Epoch>,
    /// Accent colour.
    pub accent: Color32,
    /// Gaps this channel is waiting on. Drawn as a loading mark.
    pub loading: &'a [TimeWindow],
}

/// What the user did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeliOutput {
    /// A time was clicked (open it in a wave view).
    pub clicked_time: Option<Epoch>,
    /// Time under the pointer.
    pub hover_time: Option<Epoch>,
}

/// The seam between the app and a helicorder widget.
pub trait HeliRenderer {
    /// Draws the helicorder and reports interactions.
    fn show(&mut self, ui: &mut egui::Ui, input: &HeliInput<'_>) -> HeliOutput;
}

/// Row windows ending at the row containing `end`: `hours` of rows of `row_minutes`, oldest first.
/// Rows are aligned to multiples of the row length.
pub fn heli_rows(end: Epoch, hours: f64, row_minutes: f64) -> Vec<TimeWindow> {
    let row = (row_minutes * 60.0).max(10.0);
    let n = ((hours * 3600.0) / row).ceil().max(1.0) as usize;
    let last_start = (end / row).floor() * row;
    (0..n)
        .rev()
        .map(|k| last_start - k as f64 * row)
        .map(|s| TimeWindow::new(s, s + row))
        .collect()
}

/// The marks a helicorder shows for the station's picks.
pub fn pick_marks(nslc: &Nslc, picks: &[Pick], style: &WaveStyle) -> Vec<HeliMark> {
    let sid = nslc.station_id();
    picks
        .iter()
        .filter(|p| p.nslc.station_id() == sid)
        .map(|p| HeliMark::pick(p, style))
        .collect()
}

/// Draws with qn-waveview's [`Helicorder`] (wgpu or egui meshes).
pub struct StackHeliRenderer {
    backend: RenderBackend,
    heli: Option<(Nslc, Helicorder)>,
}

impl StackHeliRenderer {
    /// A renderer drawing through `backend`.
    pub fn new(backend: RenderBackend) -> Self {
        Self {
            backend,
            heli: None,
        }
    }
}

impl HeliRenderer for StackHeliRenderer {
    fn show(&mut self, ui: &mut egui::Ui, input: &HeliInput<'_>) -> HeliOutput {
        // One widget (and decimation pyramid) per stream.
        if self.heli.as_ref().is_none_or(|(n, _)| n != input.nslc) {
            self.heli = Some((
                input.nslc.clone(),
                Helicorder::new(("qn-helicorder", input.nslc.to_string())),
            ));
        }
        let Some((_, heli)) = self.heli.as_mut() else {
            return HeliOutput::default();
        };
        heli.backend = self.backend;
        heli.row_span = input.row_span;
        heli.total_span = input.total_span;
        heli.scale = AmplitudeScale::AutoView;
        heli.clip = input.wave_cfg.clip;
        if heli.tz != input.display_tz {
            heli.tz = input.display_tz.clone();
        }
        if !Arc::ptr_eq(&heli.style, &input.style) {
            heli.style = input.style.clone();
        }
        heli.linked_cursor = input.linked_cursor;
        let mut marks = pick_marks(input.nslc, input.picks, &input.style);
        let loading_label = tr("heli.loading").to_string();
        for w in input.loading {
            marks.push(HeliMark::span(
                w.start,
                w.end,
                input.accent.gamma_multiply(0.35),
                loading_label.clone(),
            ));
        }
        let buffer = input.buffer.unwrap_or(&crate::ui::waveview::EMPTY_BUFFER);
        let r = heli.show(ui, buffer, input.now, &marks);
        let mut out = HeliOutput {
            hover_time: r.hover.map(|h| h.time).or(r.cursor_time),
            ..Default::default()
        };
        for e in r.events {
            match e {
                HeliEvent::TimeClicked { time, .. } | HeliEvent::TimeDoubleClicked { time } => {
                    out.clicked_time = Some(time)
                }
            }
        }
        if input.buffer.is_none_or(TraceBuffer::is_empty) {
            ui.painter().text(
                r.response.rect.center(),
                Align2::CENTER_CENTER,
                tr(if input.loading.is_empty() {
                    "heli.no_data"
                } else {
                    "heli.loading"
                }),
                FontId::proportional(14.0),
                input.style.label_dim,
            );
        }
        out
    }
}

/// Draws rows with egui's painter (the "Basic" fallback).
#[derive(Default)]
pub struct PainterHeliRenderer;

impl HeliRenderer for PainterHeliRenderer {
    fn show(&mut self, ui: &mut egui::Ui, input: &HeliInput<'_>) -> HeliOutput {
        let mut out = HeliOutput::default();
        let avail = ui.available_size();
        let (rect, response) = ui.allocate_exact_size(avail, Sense::click());
        let painter = ui.painter_at(rect);
        let visuals = ui.visuals();
        let cfg = input.wave_cfg;
        let bg = cfg
            .background
            .map(|c| c.to_color32())
            .unwrap_or(visuals.extreme_bg_color);
        painter.rect_filled(rect, 4.0, bg);
        let label_w = 64.0;
        let plot = Rect::from_min_max(Pos2::new(rect.left() + label_w, rect.top()), rect.max);
        let n = input.rows.len().max(1);
        let row_h = plot.height() / n as f32;
        // A common amplitude scale over all rows (clipped at 3 rows of overlap).
        let segs_all = input.streams.segments(
            input.nslc,
            input.rows.first().map(|r| r.start).unwrap_or(0.0),
            input.rows.last().map(|r| r.end).unwrap_or(0.0),
        );
        let mean = visible_mean(
            &segs_all,
            &TimeWindow::new(
                input.rows.first().map(|r| r.start).unwrap_or(0.0),
                input.now,
            ),
        );
        let cols_per_row = plot.width().max(1.0) as usize;
        let rows_cols: Vec<_> = input
            .rows
            .iter()
            .map(|w| {
                let mut cols = minmax_columns(&segs_all, w, cols_per_row, mean);
                let dt = w.duration() / cols_per_row.max(1) as f64;
                for (c, col) in cols.iter_mut().enumerate() {
                    if w.start + c as f64 * dt >= input.now {
                        *col = None;
                    }
                }
                cols
            })
            .collect();
        let mut amps: Vec<f32> = rows_cols
            .iter()
            .flat_map(|c| c.iter().flatten().map(|(lo, hi)| lo.abs().max(hi.abs())))
            .collect();
        amps.sort_by(f32::total_cmp);
        // Robust scale: the 95th percentile of column amplitudes.
        let scale = amps
            .get(amps.len() * 95 / 100)
            .copied()
            .unwrap_or(1.0)
            .max(1e-6);
        let k = row_h * 0.9 / scale;
        let colors = [
            cfg.trace.to_color32(),
            crate::theme::mix(cfg.trace.to_color32(), input.accent, 0.7),
        ];
        for (i, (w, cols)) in input.rows.iter().zip(rows_cols.iter()).enumerate() {
            let cy = plot.top() + (i as f32 + 0.5) * row_h;
            painter.text(
                Pos2::new(rect.left() + 4.0, cy),
                Align2::LEFT_CENTER,
                input.tz.format(w.start, "%H:%M"),
                FontId::monospace(10.5),
                visuals.weak_text_color(),
            );
            let clip = Rect::from_min_max(
                Pos2::new(plot.left(), cy - row_h * 1.5),
                Pos2::new(plot.right(), cy + row_h * 1.5),
            )
            .intersect(plot);
            let rp = painter.with_clip_rect(clip);
            let stroke = Stroke::new(cfg.trace_width.min(1.2), colors[i % 2]);
            let mut pts = Vec::new();
            for (c, v) in cols.iter().enumerate() {
                match v {
                    Some((lo, hi)) => {
                        let x = plot.left() + c as f32 + 0.5;
                        pts.push(Pos2::new(x, cy - lo * k));
                        pts.push(Pos2::new(x, cy - hi * k));
                    }
                    None => {
                        if pts.len() > 1 {
                            rp.add(Shape::line(std::mem::take(&mut pts), stroke));
                        }
                        pts.clear();
                    }
                }
            }
            if pts.len() > 1 {
                rp.add(Shape::line(pts, stroke));
            }
            for p in input
                .picks
                .iter()
                .filter(|p| p.nslc.station_id() == input.nslc.station_id() && w.contains(p.time))
            {
                let x = time_to_x(p.time, w, plot.left(), plot.width());
                let color = if p.phase == qn_core::Phase::P {
                    cfg.pick_p
                } else {
                    cfg.pick_s
                };
                painter.line_segment(
                    [
                        Pos2::new(x, cy - row_h * 0.5),
                        Pos2::new(x, cy + row_h * 0.5),
                    ],
                    Stroke::new(2.0, color.to_color32()),
                );
            }
            if let Some(hole) = input.loading.iter().find(|h| w.overlaps(h)) {
                let x0 = time_to_x(hole.start.max(w.start), w, plot.left(), plot.width());
                let x1 = time_to_x(hole.end.min(w.end), w, plot.left(), plot.width());
                painter.text(
                    Pos2::new((x0 + x1) * 0.5, cy),
                    Align2::CENTER_CENTER,
                    tr("heli.loading"),
                    FontId::proportional(11.0),
                    visuals.weak_text_color(),
                );
            }
            if w.start <= input.now && input.now < w.end {
                let x = time_to_x(input.now, w, plot.left(), plot.width());
                painter.vline(
                    x,
                    cy - row_h * 0.5..=cy + row_h * 0.5,
                    Stroke::new(1.5, input.accent),
                );
            }
        }
        if let Some(p) = response.hover_pos()
            && plot.contains(p)
        {
            let i = (((p.y - plot.top()) / row_h) as usize).min(n - 1);
            if let Some(w) = input.rows.get(i) {
                let t = x_to_time(p.x, w, plot.left(), plot.width()).min(input.now);
                out.hover_time = Some(t);
                painter.line_segment(
                    [
                        Pos2::new(p.x, plot.top() + i as f32 * row_h),
                        Pos2::new(p.x, plot.top() + (i + 1) as f32 * row_h),
                    ],
                    Stroke::new(1.0, cfg.cursor.to_color32()),
                );
                if response.clicked() {
                    out.clicked_time = Some(t.min(input.now));
                }
            }
        }
        if segs_all.is_empty() {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                tr(if input.loading.is_empty() {
                    "heli.no_data"
                } else {
                    "heli.loading"
                }),
                FontId::proportional(14.0),
                visuals.weak_text_color(),
            );
        }
        out
    }
}

/// Draws the helicorder panel and applies clicks (open the clicked time in the active view).
/// Station channels for the helicorder menu: vertical components first, then name.
pub fn helicorder_choices(
    stations: &std::collections::BTreeMap<qn_core::StationId, qn_core::Station>,
) -> Vec<Nslc> {
    let mut chans: Vec<Nslc> = stations.values().flat_map(|s| s.nslcs()).collect();
    chans.sort_by(|a, b| b.is_vertical().cmp(&a.is_vertical()).then(a.cmp(b)));
    chans
}

/// The channel menu. Shown even when nothing is selected, so an empty helicorder
/// can still be pointed at a station.
fn channel_picker(ui: &mut egui::Ui, core: &mut Core) {
    let current = core.state.workspace.helicorder.clone();
    let mut choices = helicorder_choices(&core.state.stations);
    if let Some(cur) = &current
        && !choices.contains(cur)
    {
        choices.insert(0, cur.clone());
    }
    let text = current
        .as_ref()
        .map(|n| n.to_string())
        .unwrap_or_else(|| tr("heli.channel").to_string());
    // A collapsing header stays in the normal widget tree (a combo popup does not),
    // so the menu can be driven and still searched.
    egui::CollapsingHeader::new(text)
        .id_salt("heli-channel")
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut core.ui.heli_search)
                    .hint_text(tr("heli.search"))
                    .desired_width(220.0),
            );
            let q = core.ui.heli_search.to_ascii_lowercase();
            egui::ScrollArea::vertical()
                .id_salt("heli-channel-scroll")
                .max_height(260.0)
                .show(ui, |ui| {
                    let mut shown = 0;
                    for n in &choices {
                        if !q.is_empty() && !n.to_string().to_ascii_lowercase().contains(&q) {
                            continue;
                        }
                        if shown == 200 {
                            break;
                        }
                        shown += 1;
                        if ui.button(n.to_string()).clicked() {
                            core.state.workspace.helicorder = Some(n.clone());
                        }
                    }
                });
        });
}

pub fn show(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    show_with(ui, core, now, &mut |_, _| {});
}

/// [`show`] with `header` drawn at the start of the toolbar row.
pub fn show_with(
    ui: &mut egui::Ui,
    core: &mut Core,
    now: Epoch,
    header: &mut dyn FnMut(&mut egui::Ui, &mut Core),
) {
    ui.horizontal(|ui| {
        header(ui, core);
        channel_picker(ui, core);
        if core.state.workspace.helicorder.is_none() {
            return;
        }
        ui.label(
            RichText::new(tr_args(
                "heli.span",
                &[
                    ("hours", &core.config.data.helicorder_hours),
                    ("minutes", &core.config.data.helicorder_row_minutes),
                ],
            ))
            .small()
            .weak(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut changed = false;
            changed |= ui
                .add(
                    egui::DragValue::new(&mut core.config.data.helicorder_row_minutes)
                        .range(1.0..=60.0)
                        .suffix(" min"),
                )
                .on_hover_text(tr("tip.heli_row"))
                .changed();
            changed |= ui
                .add(
                    egui::DragValue::new(&mut core.config.data.helicorder_hours)
                        .range(0.25..=48.0)
                        .speed(0.25)
                        .suffix(" h"),
                )
                .on_hover_text(tr("tip.heli_hours"))
                .changed();
            if changed {
                core.config_changed();
            }
        });
    });
    let Some(nslc) = core.state.workspace.helicorder.clone() else {
        crate::ui::widgets::empty_state(ui, "☰", tr("heli.empty"));
        return;
    };
    let end = core.live_end(now);
    core.backfill_helicorder(now);
    let loading = core.helicorder_loading(&nslc);
    let d = &core.config.data;
    let rows = heli_rows(end, d.helicorder_hours, d.helicorder_row_minutes);
    let (row_span, total_span) = (d.helicorder_row_minutes * 60.0, d.helicorder_hours * 3600.0);
    let dark = ui.visuals().dark_mode;
    let style = core
        .ui
        .wave_styles
        .get(&core.config.appearance, &core.config.waveform, dark);
    let first = rows.first().map(|r| r.start).unwrap_or(end);
    let input = HeliInput {
        nslc: &nslc,
        streams: &core.state.streams,
        buffer: core.state.streams.display_buffer(&nslc, first, end),
        rows,
        row_span,
        total_span,
        picks: &core.state.event.picks,
        style,
        wave_cfg: &core.config.waveform,
        tz: core.config.general.time_zone,
        display_tz: crate::ui::wavestyle::display_tz(core.config.general.time_zone, now),
        now: end,
        linked_cursor: core.ui.linked_cursor,
        accent: crate::theme::accent(&core.config.appearance),
        loading: &loading,
    };
    let out = core.ui.heli_renderer.show(ui, &input);
    if out.hover_time.is_some() {
        core.ui.cursor_time = out.hover_time;
    }
    if let Some(t) = out.clicked_time {
        let t = t.min(now);
        let span = core.config.data.live_span_s;
        let v = core.state.workspace.active_mut();
        v.window = crate::state::workspace::ViewWindow::Fixed(
            TimeWindow::new(t - span * 0.25, t + span * 0.75).not_after(now),
        );
        let id = v.id;
        v.add_channels(std::slice::from_ref(&nslc));
        core.dock_requests
            .push(crate::app::DockRequest::Focus(crate::ui::Pane::Waves(id)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_aligned_and_cover_the_span() {
        let rows = heli_rows(1000.0 * 60.0 + 30.0, 1.0, 10.0);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows.last().unwrap().start, 60_000.0);
        assert!(rows.last().unwrap().contains(60_030.0));
        for w in rows.windows(2) {
            assert_eq!(w[0].end, w[1].start);
        }
        assert_eq!(rows[0].duration(), 600.0);
        assert_eq!(heli_rows(0.0, 0.0, 0.0).len(), 1);
        let now = 1000.0 * 60.0 + 30.0;
        assert!(rows.iter().all(|r| r.start <= now));
        assert!(rows.last().unwrap().contains(now));
        assert!(rows.last().unwrap().end > now, "alignment may pass now");
    }

    #[test]
    fn marks_are_the_stations_picks() {
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        let picks = vec![
            Pick::manual(Nslc::new("TW", "HWA", "", "HHE"), qn_core::Phase::S, 5.0),
            Pick::manual(Nslc::new("TW", "TTN", "", "HHZ"), qn_core::Phase::P, 3.0),
        ];
        let style = WaveStyle::dark();
        let m = pick_marks(&z, &picks, &style);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].color, style.s_color);
    }

    #[test]
    fn choices_list_verticals_first() {
        let mut nacb = qn_core::Station::new("TW", "NACB", 25.0, 121.0, 10.0);
        nacb.channels.push(qn_core::ChannelInfo {
            cha: "BHE".into(),
            ..Default::default()
        });
        nacb.channels.push(qn_core::ChannelInfo {
            cha: "BHZ".into(),
            ..Default::default()
        });
        let mut yulb = qn_core::Station::new("TW", "YULB", 22.0, 121.0, 10.0);
        yulb.channels.push(qn_core::ChannelInfo {
            cha: "BHZ".into(),
            ..Default::default()
        });
        let mut stations = std::collections::BTreeMap::new();
        stations.insert(nacb.id.clone(), nacb);
        stations.insert(yulb.id.clone(), yulb);
        let c = helicorder_choices(&stations);
        assert_eq!(c[0], Nslc::new("TW", "NACB", "", "BHZ"));
        assert_eq!(c[1], Nslc::new("TW", "YULB", "", "BHZ"));
        assert_eq!(c[2].cha, "BHE");
    }

    fn drive(r: &mut dyn HeliRenderer, buffer: Option<&TraceBuffer>) -> Vec<HeliOutput> {
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        let streams = StreamStore::default();
        let cfg = WaveStyleConfig::default();
        let outs = std::cell::RefCell::new(Vec::new());
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(800.0, 400.0))
            .build_ui(|ui| {
                let input = HeliInput {
                    nslc: &z,
                    streams: &streams,
                    buffer,
                    rows: heli_rows(3600.0, 1.0, 10.0),
                    row_span: 600.0,
                    total_span: 3600.0,
                    picks: &[],
                    style: Arc::new(WaveStyle::dark()),
                    wave_cfg: &cfg,
                    tz: TimeZoneChoice::Utc,
                    display_tz: DisplayTz::UTC,
                    now: 3500.0,
                    linked_cursor: Some(100.0),
                    accent: Color32::RED,
                    loading: &[],
                };
                outs.borrow_mut().push(r.show(ui, &input));
            });
        let pos = egui::pos2(400.0, 200.0);
        harness.hover_at(pos);
        harness.run();
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            harness.run();
        }
        drop(harness);
        outs.into_inner()
    }

    #[test]
    fn both_renderers_report_hover_and_clicks() {
        let mut b = TraceBuffer::new(None);
        b.insert(qn_core::Trace::new(
            Nslc::new("TW", "HWA", "", "HHZ"),
            0.0,
            10.0,
            (0..36_000).map(|i| (i as f32 * 0.1).sin()).collect(),
        ));
        let mut gpu = StackHeliRenderer::new(RenderBackend::Cpu);
        let outs = drive(&mut gpu, Some(&b));
        assert!(outs.iter().any(|o| o.hover_time.is_some()));
        let t = outs.iter().find_map(|o| o.clicked_time).expect("clicked");
        assert!((0.0..3600.0).contains(&t), "{t}");
        let mut basic = PainterHeliRenderer;
        let outs = drive(&mut basic, None);
        assert!(outs.iter().any(|o| o.hover_time.is_some()));
    }
}
