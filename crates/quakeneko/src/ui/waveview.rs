//! Wave views: the renderer boundary, the qn-waveview renderer, the basic painter
//! fallback, and the glue that connects a view to the app state.
//!
//! Everything the GUI needs from a waveform widget goes through [`WaveRenderer`]: it
//! receives a [`WaveViewInput`] (channels and the buffers to draw, picks per channel,
//! arrivals, window, style…) and reports a [`WaveViewOutput`] (hover, window changes,
//! picking actions, drops, context actions).
//!
//! - [`StackWaveRenderer`] draws with qn-waveview's [`WaveStack`],
//!   through wgpu ([`RenderBackend::Gpu`]) or egui meshes ([`RenderBackend::Cpu`]).
//! - [`PainterWaveRenderer`] is the simple egui-painter fallback ("Basic" renderer setting).
//!
//! Both run qn-waveview's [`PickController`] — the one picking state machine — and report
//! its [`PickAction`]s; [`apply_output`] turns them into undoable edits with
//! [`crate::state::picking::edits_for_action`].

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};
use qn_core::{Epoch, Nslc, Phase, Pick, Trace, TraceBuffer};
use qn_waveview::picking::{PickInput, PickPointer, PickScene};
use qn_waveview::{
    AmplitudeScale, ChannelBadges, ChannelKey, ColumnGrid, DisplayTz, FrameInput, HeldRange,
    PickAction, PickBindings, PickController, RenderBackend, RowNote, SpectroRow, TimeView,
    ViewLimits, WaveChannel, WaveEvent, WaveStack, WaveStyle, note_x_span, stable_dt,
};

use crate::app::Core;
use crate::backend::{FilterKind, SpectrogramGrid, TheoreticalArrival, TimeWindow};
use crate::config::WaveStyleConfig;
use crate::i18n::{tr, tr_args};
use crate::state::picking::{channel_picks, edits_for_action};
use crate::state::workspace::{
    ChannelView, MAX_SPAN_S, MIN_SPAN_S, SpectraOptions, SpectrogramOptions, ViewId, ViewWindow,
};
use crate::timefmt::TimeZoneChoice;

/// An empty buffer for channels without data.
pub static EMPTY_BUFFER: LazyLock<TraceBuffer> = LazyLock::new(|| TraceBuffer::new(None));

/// Everything a renderer needs to draw one view.
pub struct WaveViewInput<'a> {
    /// The view.
    pub view_id: ViewId,
    /// Channels, top to bottom.
    pub channels: &'a [Nslc],
    /// Labels (see [`channel_label`]), one per channel.
    pub labels: &'a [String],
    /// Trace colour per channel (`None` = the style's).
    pub colors: &'a [Option<Color32>],
    /// The data to draw per channel (raw, or display-filtered when [`Self::filtered`]).
    pub buffers: &'a [&'a TraceBuffer],
    /// Whether each buffer holds display-filtered data.
    pub filtered: &'a [bool],
    /// Data latency per live channel, s.
    pub latency: &'a [Option<f64>],
    /// The view's filter, e.g. `BP 1–10 Hz` (when active).
    pub filter_tag: Option<&'a str>,
    /// Picks shown on each channel (see [`channel_picks`]); pick targets index these.
    pub picks: &'a [Vec<Pick>],
    /// Predicted arrivals per channel (empty when hidden).
    pub arrivals: &'a [Vec<qn_waveview::TheoreticalArrival>],
    /// Time window.
    pub window: TimeWindow,
    /// The view follows live data.
    pub live: bool,
    /// Data is streaming (live views scroll smoothly).
    pub streaming: bool,
    /// Style.
    pub style: Arc<WaveStyle>,
    /// The app's waveform settings (for the basic renderer).
    pub wave_cfg: &'a WaveStyleConfig,
    /// Amplitude scaling.
    pub scale: AmplitudeScale,
    /// Time zone for the basic renderer's axis.
    pub tz: TimeZoneChoice,
    /// Time zone for the qn-waveview axis.
    pub display_tz: DisplayTz,
    /// Selected channel.
    pub selected: Option<&'a Nslc>,
    /// View type of each channel. Missing entries are waveforms.
    pub kinds: &'a [ChannelView],
    /// Spectrogram grid for each channel, parallel to [`Self::channels`].
    pub grids: &'a [Option<&'a SpectrogramGrid>],
    /// Hint for a spectrogram row that has no grid yet.
    pub hints: &'a [Option<&'a str>],
    /// Spectrogram colour scale and frequency window.
    pub spectro: &'a SpectrogramOptions,
    /// Spectra axis settings.
    pub spectra: &'a SpectraOptions,
    /// Other components of stations in this view, for particle-motion rows.
    pub siblings: &'a [(Nslc, &'a TraceBuffer)],
    /// Selected pick, used as the particle-motion window when it is on this station.
    pub focus_pick: Option<(Nslc, Epoch)>,
    /// Cursor time from another widget (last frame).
    pub linked_cursor: Option<Epoch>,
    /// Picking keys (from the keybinding table).
    pub pick_bindings: &'a PickBindings,
    /// A text field has keyboard focus: no picking keys.
    pub typing: bool,
    /// Accent colour.
    pub accent: Color32,
    /// The clock. Windows, cursors and ticks stay at or before this.
    pub now: Epoch,
    /// Armed mouse tool, shown on the cursor. Empty for the plain cursor.
    pub tool_note: &'a str,
    /// Loading hatch and known-empty captions, one list per channel.
    pub notes: &'a [Vec<RowNote<'a>>],
}

/// An action from a renderer's context menu.
#[derive(Clone, Debug, PartialEq)]
pub enum WaveContextAction {
    /// Pick a phase at a time on a channel.
    Pick(Phase, Nslc, Epoch),
    /// Remove a channel from the view.
    Remove(Nslc),
    /// Show a channel in the helicorder.
    Helicorder(Nslc),
    /// Move a channel up (−1) or down (+1).
    Move(Nslc, isize),
    /// Compute a spectrogram of a channel.
    Spectrogram(Nslc),
    /// Analyze the view's current window.
    Analyze,
}

/// What the user did in a view this frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaveViewOutput {
    /// Channel and time under the pointer.
    pub hover: Option<(Nslc, Epoch)>,
    /// Time under the pointer (to link other widgets' cursors).
    pub cursor_time: Option<Epoch>,
    /// A channel was clicked.
    pub clicked_channel: Option<Nslc>,
    /// A channel label was double-clicked.
    pub activated_channel: Option<Nslc>,
    /// The view's new time window.
    pub window: Option<ViewWindow>,
    /// Zoom request: factor (< 1 zooms in) about a time (basic renderer).
    pub zoom: Option<(f64, Epoch)>,
    /// Pan request, seconds (positive = later) (basic renderer).
    pub pan_s: Option<f64>,
    /// Move channel `from` so it ends up at index `to`.
    pub reorder: Option<(usize, usize)>,
    /// Picking actions; targets index [`WaveViewInput::picks`].
    pub picks: Vec<PickAction>,
    /// Channels dropped onto the view.
    pub dropped: Vec<Nslc>,
    /// Context-menu action.
    pub context: Option<WaveContextAction>,
    /// The rows selected in the stack this frame.
    pub selection: Option<Vec<Nslc>>,
    /// A range to open in Analyze (shift-drag on the time axis).
    pub analyze: Option<crate::backend::TimeWindow>,
    /// Time of a primary click, for the armed pick tool.
    pub clicked_time: Option<Epoch>,
}

/// The seam between the app and a waveform widget.
pub trait WaveRenderer {
    /// Draws the view into the available space and reports interactions.
    fn show(&mut self, ui: &mut egui::Ui, input: &WaveViewInput<'_>) -> WaveViewOutput;
}

/// The one-line label of a channel in a wave view: station, location and channel
/// (`HWA HHZ`, or `ANMO 00 BHZ` when the location is set). The full code is the tooltip.
pub fn channel_label(n: &Nslc) -> String {
    if n.loc.is_empty() || n.loc == "--" {
        format!("{} {}", n.sta, n.cha)
    } else {
        format!("{} {} {}", n.sta, n.loc, n.cha)
    }
}

/// The widget key of a channel: filtered data gets its own decimation cache.
pub fn channel_key(nslc: &Nslc, filter_tag: Option<&str>) -> ChannelKey {
    match filter_tag {
        Some(tag) => ChannelKey::of(nslc).with_tag(tag),
        None => ChannelKey::of(nslc),
    }
}

/// Label of a theoretical arrival. A prediction within a second of an observed pick
/// of the same phase on that station gets no letter (the dashed line is enough, and
/// a second "P" would sit on the pick's badge). Otherwise the letter is `P*` / `S*`
/// (a star, not a second plain "P"; the bundled mono font has no subscript).
pub fn arrival_marker_label(phase: Phase, time: Epoch, station_picks: &[Pick]) -> String {
    let on_a_pick = station_picks
        .iter()
        .any(|p| p.phase == phase && p.time.is_finite() && (p.time - time).abs() < 1.0);
    if on_a_pick {
        String::new()
    } else {
        format!("{phase}*")
    }
}

/// The predicted arrivals to draw on each channel, coloured as configured.
pub fn channel_arrivals(
    channels: &[Nslc],
    arrivals: &[TheoreticalArrival],
    picks: &[Pick],
    cfg: &WaveStyleConfig,
) -> Vec<Vec<qn_waveview::TheoreticalArrival>> {
    channels
        .iter()
        .map(|c| {
            let sid = c.station_id();
            let station_picks: Vec<Pick> = picks
                .iter()
                .filter(|p| p.nslc.station_id() == sid)
                .cloned()
                .collect();
            arrivals
                .iter()
                .filter(|a| a.station == sid)
                .map(|a| {
                    let color = if a.phase == Phase::P {
                        cfg.theoretical_p
                    } else {
                        cfg.theoretical_s
                    };
                    qn_waveview::TheoreticalArrival {
                        label: arrival_marker_label(a.phase, a.time, &station_picks),
                        time: a.time,
                        color: Some(color.to_color32()),
                    }
                })
                .collect()
        })
        .collect()
}

/// A dB range for a spectrogram: the 2nd–99.5th percentiles of its finite values.
pub fn auto_db_range(db: &[f32]) -> Option<(f32, f32)> {
    let mut v: Vec<f32> = db
        .iter()
        .copied()
        .filter(|x| x.is_finite() && *x > -299.0)
        .collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f32::total_cmp);
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    let (lo, hi) = (at(0.02), at(0.995));
    Some(if hi - lo < 1.0 {
        (lo - 0.5, lo + 0.5)
    } else {
        (lo, hi)
    })
}

/// Moves a displayed dB range part of the way toward the next percentile range
/// so a live refresh does not jump the colours.
pub fn smooth_db_range(previous: Option<(f32, f32)>, next: (f32, f32)) -> (f32, f32) {
    let Some((lo, hi)) = previous else {
        return next;
    };
    const ALPHA: f32 = 0.35;
    let nlo = lo + (next.0 - lo) * ALPHA;
    let nhi = hi + (next.1 - hi) * ALPHA;
    if (nlo - next.0).abs() < 0.05 && (nhi - next.1).abs() < 0.05 {
        next
    } else {
        (nlo, nhi)
    }
}

fn channel_db_range(
    smoothed: &mut HashMap<Nslc, (f32, f32)>,
    nslc: &Nslc,
    auto: bool,
    fixed: (f32, f32),
    db: Option<&[f32]>,
) -> (f32, f32) {
    if !auto {
        smoothed.remove(nslc);
        return fixed;
    }
    let Some(next) = db.and_then(auto_db_range) else {
        return smoothed.get(nslc).copied().unwrap_or(fixed);
    };
    let out = smooth_db_range(smoothed.get(nslc).copied(), next);
    smoothed.insert(nslc.clone(), out);
    out
}

fn grid_version(g: &SpectrogramGrid) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        g.nslc.to_string(),
        g.t0.to_bits(),
        g.dt.to_bits(),
        g.n_time,
        g.n_freq,
    )
        .hash(&mut h);
    h.finish()
}

/// Runs `f` with the frame's key events hidden while a text field has focus, so typing
/// never places picks or pans a view under the pointer.
fn hiding_keys_if<R>(typing: bool, ui: &mut egui::Ui, f: impl FnOnce(&mut egui::Ui) -> R) -> R {
    if !typing {
        return f(ui);
    }
    let ctx = ui.ctx().clone();
    let all = ctx.input_mut(|i| {
        let all = i.events.clone();
        i.events.retain(|e| !matches!(e, egui::Event::Key { .. }));
        all
    });
    let r = f(ui);
    ctx.input_mut(|i| i.events = all);
    r
}

/// Per-view widget state of [`StackWaveRenderer`].
struct StackView {
    stack: WaveStack,
    context_target: Option<(Nslc, Epoch)>,
}

impl StackView {
    fn new(id: ViewId) -> Self {
        let mut stack = WaveStack::new(("qn-wave-stack", id));
        stack.limits = ViewLimits {
            min_span: MIN_SPAN_S,
            max_span: MAX_SPAN_S,
            bounds: None,
        };
        Self {
            stack,
            context_target: None,
        }
    }
}

/// Draws views with qn-waveview's [`WaveStack`]. Spectrogram rows are drawn inside the stack;
/// spectra and particle-motion rows are painted into the band the stack reports.
pub struct StackWaveRenderer {
    backend: RenderBackend,
    views: HashMap<ViewId, StackView>,
    spectra: HashMap<Nslc, SpectrumEntry>,
    /// Per-channel colour scale, eased between spectrogram refreshes.
    smoothed_db: HashMap<Nslc, (f32, f32)>,
}

impl StackWaveRenderer {
    /// A renderer drawing through `backend`.
    pub fn new(backend: RenderBackend) -> Self {
        Self {
            backend,
            views: HashMap::new(),
            spectra: HashMap::new(),
            smoothed_db: HashMap::new(),
        }
    }

    /// The backend in use.
    pub fn backend(&self) -> RenderBackend {
        self.backend
    }
}

fn context_menu(ui: &mut egui::Ui, nslc: &Nslc, t: Epoch, out: &mut WaveViewOutput) {
    ui.label(RichText::new(format!("{nslc}")).strong());
    let items: [(&str, WaveContextAction); 8] = [
        (
            "waves.ctx_pick_p",
            WaveContextAction::Pick(Phase::P, nslc.clone(), t),
        ),
        (
            "waves.ctx_pick_s",
            WaveContextAction::Pick(Phase::S, nslc.clone(), t),
        ),
        ("waves.analyze_range", WaveContextAction::Analyze),
        (
            "waves.ctx_helicorder",
            WaveContextAction::Helicorder(nslc.clone()),
        ),
        (
            "waves.ctx_spectrogram",
            WaveContextAction::Spectrogram(nslc.clone()),
        ),
        (
            "waves.ctx_move_up",
            WaveContextAction::Move(nslc.clone(), -1),
        ),
        (
            "waves.ctx_move_down",
            WaveContextAction::Move(nslc.clone(), 1),
        ),
        ("waves.ctx_remove", WaveContextAction::Remove(nslc.clone())),
    ];
    for (i, (key, action)) in items.into_iter().enumerate() {
        if i == 3 {
            ui.separator();
        }
        if ui.button(tr(key)).clicked() {
            out.context = Some(action);
            ui.close();
        }
    }
}

impl WaveRenderer for StackWaveRenderer {
    fn show(&mut self, ui: &mut egui::Ui, input: &WaveViewInput<'_>) -> WaveViewOutput {
        let mut out = WaveViewOutput::default();
        let row_draw: Vec<((f64, f64), (f32, f32))> = (0..input.channels.len())
            .map(|i| {
                let freq = qn_waveview::spectrogram::effective_freq_range(
                    input.spectro.fmin,
                    input.spectro.fmax,
                    input.buffers[i].rate(),
                );
                let grid = input.grids.get(i).copied().flatten();
                let db = channel_db_range(
                    &mut self.smoothed_db,
                    &input.channels[i],
                    input.spectro.auto_db,
                    (input.spectro.db_min, input.spectro.db_max),
                    grid.map(|g| g.db.as_slice()),
                );
                (freq, db)
            })
            .collect();
        let backend = self.backend;
        let sv = self
            .views
            .entry(input.view_id)
            .or_insert_with(|| StackView::new(input.view_id));
        let avail = ui.available_size();
        // The stack fits its rect itself (bands shrink, then scroll; the axis stays).
        let stack_h = avail.y.max(80.0);
        let stack = &mut sv.stack;
        stack.backend = backend;
        if !Arc::ptr_eq(&stack.style, &input.style) {
            stack.style = input.style.clone();
        }
        if stack.axis.tz != input.display_tz {
            stack.axis.tz = input.display_tz.clone();
        }
        stack.scale = input.scale;
        if stack.empty_text != tr("waves.empty") {
            stack.empty_text = tr("waves.empty").to_string();
        }
        if stack.picker.bindings != *input.pick_bindings {
            stack.picker.bindings = input.pick_bindings.clone();
        }
        // The app owns the window: live views scroll in follow mode while data streams.
        // The right bound is the clock, so a drag or zoom cannot reveal future time.
        stack.follow = input.live && input.streaming;
        stack.limits.bounds = Some((-1.0e12, input.now));
        stack.view = TimeView::new(input.window.start, input.window.end).clamped(&stack.limits);

        let keys: Vec<ChannelKey> = input
            .channels
            .iter()
            .zip(input.filtered)
            .map(|(n, f)| channel_key(n, if *f { input.filter_tag } else { None }))
            .collect();
        if let Some(i) = input
            .selected
            .and_then(|s| input.channels.iter().position(|c| c == s))
            && !stack.selection().contains(&keys[i])
        {
            stack.set_selection(vec![keys[i]]);
            stack.scroll_into_view(i);
            out.selection = Some(vec![input.channels[i].clone()]);
        }
        let captions: Vec<String> = (0..input.channels.len())
            .map(|i| {
                input
                    .grids
                    .get(i)
                    .and_then(|g| *g)
                    .map(spectrogram_caption)
                    .unwrap_or_default()
            })
            .collect();
        let chans: Vec<WaveChannel<'_>> = (0..input.channels.len())
            .map(|i| {
                let buf = input.buffers[i];
                let ch = WaveChannel::new(keys[i], &input.labels[i], buf);
                let ch = match input.colors.get(i).copied().flatten() {
                    Some(c) => ch.color(c),
                    None => ch,
                };
                let ch = ch
                    .picks(&input.picks[i])
                    .arrivals(input.arrivals.get(i).map(Vec::as_slice).unwrap_or(&[]))
                    .notes(channel_notes(input.notes, i))
                    .badges(ChannelBadges {
                        rate: buf.rate(),
                        latency: input.latency[i],
                        filter: if input.filtered[i] {
                            input.filter_tag
                        } else {
                            None
                        },
                        units: Some("counts"),
                    });
                match input.kinds.get(i).copied().unwrap_or(ChannelView::Wave) {
                    ChannelView::Wave => ch,
                    ChannelView::Spectra | ChannelView::ParticleMotion => ch.custom(),
                    ChannelView::Spectrogram => {
                        let grid = input.grids.get(i).copied().flatten();
                        let hint = input.hints.get(i).copied().flatten();
                        let (freq, (db_lo, db_hi)) = row_draw[i];
                        let widget = grid.map(|g| qn_waveview::SpectrogramGrid {
                            t0: g.t0 - g.dt / 2.0,
                            dt: g.dt,
                            f0: g.f0,
                            df: g.df,
                            n_time: g.n_time,
                            n_freq: g.n_freq,
                            data: &g.db,
                            version: grid_version(g),
                        });
                        ch.spectrogram(SpectroRow {
                            grid: widget,
                            hint,
                            caption: (!captions[i].is_empty()).then_some(captions[i].as_str()),
                            db: (db_lo, db_hi),
                            freq: Some(freq),
                            colormap: input.spectro.colormap,
                            log_power: input.spectro.log_power,
                        })
                    }
                }
            })
            .collect();

        stack.cursor_note = input.tool_note.to_string();
        let frame = FrameInput {
            now: stack.follow.then_some(input.window.end),
            linked_cursor: input.linked_cursor,
        };
        let r = hiding_keys_if(input.typing, ui, |ui| {
            ui.allocate_ui(egui::vec2(avail.x, stack_h), |ui| {
                stack.show(ui, &chans, frame)
            })
            .inner
        });

        let mut view_changed = false;
        for e in r.events {
            match e {
                WaveEvent::ViewChanged { .. } | WaveEvent::FollowChanged(_) => view_changed = true,
                WaveEvent::Reorder { from, to } => out.reorder = Some((from, to)),
                WaveEvent::ChannelClicked { index, time, .. } => {
                    out.clicked_channel = input.channels.get(index).cloned();
                    out.clicked_time = Some(time);
                }
                WaveEvent::ChannelActivated { index, .. } => {
                    out.activated_channel = input.channels.get(index).cloned()
                }
                WaveEvent::Pick { action, .. } => out.picks.push(action),
                WaveEvent::AnalyzeRange { t0, t1 } => {
                    out.analyze = Some(crate::backend::TimeWindow::new(t0.min(t1), t0.max(t1)));
                }
                WaveEvent::GainChanged(_) => {}
                WaveEvent::SelectionChanged(sel) => {
                    out.selection = Some(
                        sel.iter()
                            .filter_map(|k| {
                                keys.iter()
                                    .position(|c| c == k)
                                    .and_then(|i| input.channels.get(i).cloned())
                            })
                            .collect(),
                    );
                }
            }
        }
        if view_changed {
            let v = stack.view;
            out.window = Some(if stack.follow {
                ViewWindow::Live {
                    span_s: v.span().clamp(MIN_SPAN_S, MAX_SPAN_S),
                }
            } else {
                ViewWindow::Fixed(TimeWindow::new(v.t0, v.t1))
            });
        }
        out.hover = r
            .hover
            .and_then(|h| input.channels.get(h.channel).map(|c| (c.clone(), h.time)));
        out.cursor_time = r.cursor_time;
        if r.response.clicked()
            && let Some((n, _)) = &out.hover
        {
            out.clicked_channel = Some(n.clone());
        }
        if r.response.secondary_clicked() {
            sv.context_target = out.hover.clone();
        }
        if let Some((nslc, t)) = sv.context_target.clone() {
            r.response
                .context_menu(|ui| context_menu(ui, &nslc, t, &mut out));
        }
        if let Some(payload) = r.response.dnd_release_payload::<Vec<Nslc>>() {
            out.dropped = (*payload).clone();
        }
        if r.response.dnd_hover_payload::<Vec<Nslc>>().is_some() {
            ui.painter().rect_stroke(
                r.response.rect.shrink(2.0),
                4.0,
                Stroke::new(2.0, input.accent),
                egui::StrokeKind::Inside,
            );
        }

        let plots = r.row_plots.clone();
        for (i, kind) in input.kinds.iter().copied().enumerate() {
            let Some(rect) = plots.get(i).copied() else {
                continue;
            };
            if rect.width() < 2.0 || rect.height() < 2.0 {
                continue;
            }
            match kind {
                ChannelView::Spectra => paint_spectrum(
                    ui,
                    rect,
                    SpectrumDraw {
                        cache: &mut self.spectra,
                        nslc: &input.channels[i],
                        buffer: input.buffers[i],
                        window: input.window,
                        live: input.live,
                        opts: input.spectra,
                    },
                ),
                ChannelView::ParticleMotion => paint_particle(
                    ui,
                    rect,
                    &input.channels[i],
                    input.buffers[i],
                    input.siblings,
                    input.window,
                    input.focus_pick.as_ref(),
                ),
                ChannelView::Wave | ChannelView::Spectrogram => {}
            }
        }
        out
    }
}

/// Maps a time to an x coordinate.
fn channel_notes<'a>(notes: &'a [Vec<RowNote<'a>>], i: usize) -> &'a [RowNote<'a>] {
    notes.get(i).map(Vec::as_slice).unwrap_or(&[])
}

/// Diagonal hatch over a fetch in flight, or the known-empty caption.
fn paint_archive_notes(
    painter: &egui::Painter,
    rect: Rect,
    window: &TimeWindow,
    notes: &[RowNote<'_>],
    dark: bool,
) {
    let ink = if dark {
        Color32::from_white_alpha(48)
    } else {
        Color32::from_black_alpha(42)
    };
    let text = if dark {
        Color32::from_white_alpha(170)
    } else {
        Color32::from_black_alpha(140)
    };
    for note in notes {
        let Some((x0, x1)) = note_x_span(
            window.start,
            window.end,
            rect.left(),
            rect.width(),
            note.start,
            note.end,
        ) else {
            continue;
        };
        let area = Rect::from_x_y_ranges(x0..=x1, rect.y_range());
        let clipped = painter.with_clip_rect(area);
        if note.hatch {
            let stroke = Stroke::new(1.0, ink);
            let mut x = area.left() - area.height();
            while x < area.right() {
                clipped.line_segment(
                    [
                        Pos2::new(x, area.bottom()),
                        Pos2::new(x + area.height(), area.top()),
                    ],
                    stroke,
                );
                x += 7.0;
            }
        }
        if area.width() > 48.0 && !note.label.is_empty() {
            clipped.text(
                area.center(),
                Align2::CENTER_CENTER,
                note.label,
                FontId::proportional(11.0),
                text,
            );
        }
    }
}

pub fn time_to_x(t: Epoch, window: &TimeWindow, left: f32, width: f32) -> f32 {
    left + ((t - window.start) / window.duration().max(1e-9)) as f32 * width
}

/// Maps an x coordinate to a time.
pub fn x_to_time(x: f32, window: &TimeWindow, left: f32, width: f32) -> Epoch {
    window.start + ((x - left) / width.max(1e-6)) as f64 * window.duration()
}

/// Min/max of the samples falling in each of `ncols` equal time columns of `window`.
/// Columns without samples are `None`.
pub fn minmax_columns(
    segments: &[&Trace],
    window: &TimeWindow,
    ncols: usize,
    offset: f32,
) -> Vec<Option<(f32, f32)>> {
    let mut cols: Vec<Option<(f32, f32)>> = vec![None; ncols];
    let d = window.duration();
    if ncols == 0 || d.is_nan() || d <= 0.0 {
        return cols;
    }
    let dt_col = window.duration() / ncols as f64;
    for seg in segments {
        if seg.is_empty() || seg.end_exclusive() < window.start || seg.start > window.end {
            continue;
        }
        let i0 = (((window.start - seg.start) * seg.rate).floor().max(0.0)) as usize;
        let i1 = (((window.end - seg.start) * seg.rate).ceil().max(0.0) as usize).min(seg.len());
        for i in i0..i1 {
            let t = seg.time_at(i);
            if t < window.start || t > window.end {
                continue;
            }
            let v = seg.data[i];
            if !v.is_finite() {
                continue;
            }
            let c = (((t - window.start) / dt_col) as usize).min(ncols - 1);
            let v = v - offset;
            cols[c] = Some(match cols[c] {
                None => (v, v),
                Some((lo, hi)) => (lo.min(v), hi.max(v)),
            });
        }
    }
    cols
}

/// Mean of the finite samples inside `window` (0 if none).
pub fn visible_mean(segments: &[&Trace], window: &TimeWindow) -> f32 {
    let (mut sum, mut n) = (0.0f64, 0usize);
    for seg in segments {
        if seg.is_empty() || seg.rate.is_nan() || seg.rate <= 0.0 {
            continue;
        }
        // Only the samples inside the window (index range, no full scan).
        let i0 = ((window.start - seg.start) * seg.rate).ceil().max(0.0) as usize;
        let i1 = (((window.end - seg.start) * seg.rate).floor() + 1.0).max(0.0) as usize;
        for v in seg.data.iter().take(i1.min(seg.len())).skip(i0) {
            if v.is_finite() {
                sum += *v as f64;
                n += 1;
            }
        }
    }
    if n == 0 { 0.0 } else { (sum / n as f64) as f32 }
}

/// Grid times: multiples of `step` inside the window.
pub fn tick_times(window: &TimeWindow, step: f64) -> Vec<Epoch> {
    if step.is_nan() || step <= 0.0 {
        return Vec::new();
    }
    let first = (window.start / step).ceil() * step;
    let n = ((window.end - first) / step).floor().max(-1.0) as i64 + 1;
    (0..n.clamp(0, 1000))
        .map(|k| first + k as f64 * step)
        .filter(|t| *t <= window.end + 1e-6)
        .collect()
}

/// A tick label format suited to the step.
pub fn tick_format(step: f64) -> &'static str {
    if step < 1.0 {
        "%H:%M:%S%.3f"
    } else if step < 60.0 {
        "%H:%M:%S"
    } else if step < 86_400.0 {
        "%H:%M"
    } else {
        "%m-%d"
    }
}

/// Short label for a pick: phase, polarity arrow and weight (`P↑0`).
pub fn pick_label(p: &Pick) -> String {
    let pol = match p.polarity {
        qn_core::Polarity::Up => "↑",
        qn_core::Polarity::Down => "↓",
        qn_core::Polarity::Unknown => "",
    };
    format!("{}{pol}{}", p.phase, p.weight)
}

/// Viridis-like colour map for `t` in `[0, 1]`.
pub fn colormap(t: f32) -> Color32 {
    const STOPS: [(f32, [u8; 3]); 6] = [
        (0.0, [68, 1, 84]),
        (0.2, [65, 68, 135]),
        (0.4, [42, 120, 142]),
        (0.6, [34, 168, 132]),
        (0.8, [122, 209, 81]),
        (1.0, [253, 231, 37]),
    ];
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    for w in STOPS.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t <= t1 {
            let f = (t - t0) / (t1 - t0);
            let l = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * f).round() as u8;
            return Color32::from_rgb(l(c0[0], c1[0]), l(c0[1], c1[1]), l(c0[2], c1[2]));
        }
    }
    Color32::from_rgb(253, 231, 37)
}

/// Identity of a cached spectrogram texture: channel, start, column count, dB range.
type SpectroTexKey = (Nslc, u64, usize, u32, u32);

/// Draws traces with egui's painter: the "Basic" fallback renderer. Picking keys go through
/// the same [`PickController`] as the qn-waveview renderer.
#[derive(Default)]
pub struct PainterWaveRenderer {
    spectrogram_texture: Option<(SpectroTexKey, egui::TextureHandle)>,
    pickers: HashMap<ViewId, PickController>,
    /// Column width of the last frame. Kept while the width only jitters.
    column_dt: Option<f64>,
    held_global: HeldRange,
    held_channel: HashMap<Nslc, HeldRange>,
    spectra: HashMap<Nslc, SpectrumEntry>,
    smoothed_db: HashMap<Nslc, (f32, f32)>,
    /// Shift-drag on the time axis, in points (start, current).
    axis_drag: Option<(f32, f32)>,
}

/// Envelope columns on a grid anchored at epoch 0, so scrolling moves the
/// drawing instead of rebinning every sample into a new column.
struct AnchoredEnv {
    dt: f64,
    px: f32,
    /// Centre of column 0, in pixels from the left of the plot.
    x_first: f32,
    cols: Vec<Option<(f32, f32)>>,
}

fn anchored_columns(
    segments: &[&Trace],
    window: &TimeWindow,
    width_px: f32,
    previous_dt: Option<f64>,
    offset: f32,
) -> AnchoredEnv {
    let width = width_px.max(1.0) as f64;
    let span = window.duration().max(1e-9);
    let dt = stable_dt(span / width, previous_dt);
    let grid = ColumnGrid::new(dt);
    let k0 = grid.column_of(window.start);
    let n = (grid.column_of(window.end) + 1 - k0).clamp(0, 8_192) as usize;
    let mut cols: Vec<Option<(f32, f32)>> = vec![None; n];
    let px = (dt / span * width) as f32;
    let x_first = ((grid.start(k0) + 0.5 * dt - window.start) / span * width) as f32;
    for seg in segments {
        if seg.is_empty() || seg.end_exclusive() < window.start || seg.start > window.end {
            continue;
        }
        let i0 = (((window.start - seg.start) * seg.rate).floor().max(0.0)) as usize;
        let i1 = (((window.end - seg.start) * seg.rate).ceil().max(0.0) as usize).min(seg.len());
        for i in i0..i1 {
            let t = seg.time_at(i);
            if t < window.start || t > window.end {
                continue;
            }
            let v = seg.data[i];
            if !v.is_finite() {
                continue;
            }
            let k = grid.column_of(t);
            if k < k0 || k >= k0 + n as i64 {
                continue;
            }
            let c = (k - k0) as usize;
            let v = v - offset;
            cols[c] = Some(match cols[c] {
                None => (v, v),
                Some((lo, hi)) => (lo.min(v), hi.max(v)),
            });
        }
    }
    AnchoredEnv {
        dt,
        px,
        x_first,
        cols,
    }
}

const AXIS_H: f32 = 22.0;
/// Marker hit radius of the basic renderer, points.
const HIT_RADIUS: f32 = 6.0;

impl PainterWaveRenderer {
    fn spectrogram_texture(
        &mut self,
        ctx: &egui::Context,
        grid: &SpectrogramGrid,
        db: (f32, f32),
    ) -> egui::TextureHandle {
        let key = (
            grid.nslc.clone(),
            grid.t0.to_bits(),
            grid.n_time,
            db.0.to_bits(),
            db.1.to_bits(),
        );
        if let Some((k, tex)) = &self.spectrogram_texture
            && *k == key
        {
            return tex.clone();
        }
        let (lo, hi) = db;
        let span = (hi - lo).max(1e-3);
        let (w, h) = (grid.n_time.max(1), grid.n_freq.max(1));
        let mut pixels = vec![Color32::TRANSPARENT; w * h];
        for it in 0..grid.n_time {
            for jf in 0..grid.n_freq {
                let Some(v) = grid.get(it, jf).filter(|v| v.is_finite()) else {
                    continue;
                };
                // Row 0 at the top = highest frequency.
                pixels[(h - 1 - jf) * w + it] = colormap((v - lo) / span);
            }
        }
        let image = egui::ColorImage {
            size: [w, h],
            pixels,
            source_size: Vec2::new(w as f32, h as f32),
        };
        let tex = ctx.load_texture("wave-spectrogram", image, egui::TextureOptions::NEAREST);
        self.spectrogram_texture = Some((key, tex.clone()));
        tex
    }
}

impl WaveRenderer for PainterWaveRenderer {
    fn show(&mut self, ui: &mut egui::Ui, input: &WaveViewInput<'_>) -> WaveViewOutput {
        let mut out = WaveViewOutput::default();
        let style = input.wave_cfg;
        let visuals = ui.visuals().clone();
        let bg = style
            .background
            .map(|c| c.to_color32())
            .unwrap_or(visuals.extreme_bg_color);
        let avail = ui.available_size();
        let plot_h = (avail.y - AXIS_H).max(40.0);
        let n = input.channels.len().max(1);
        let row_h = (plot_h / n as f32).max(style.row_height.min(plot_h));
        let total_h = row_h * n as f32;
        let (outer, response) =
            ui.allocate_exact_size(Vec2::new(avail.x, plot_h), Sense::click_and_drag());
        let painter = ui.painter_at(outer);
        painter.rect_filled(outer, 4.0, bg);
        let w = outer.width();
        let window = input.window;
        // Vertical scrolling when rows overflow: offset kept in egui memory.
        let scroll_id = ui.scope_id().with(("wave-scroll", input.view_id));
        let mut scroll: f32 = ui.data(|d| d.get_temp(scroll_id)).unwrap_or(0.0);
        let max_scroll = (total_h - plot_h).max(0.0);
        let (zoom_delta, scroll_delta, modifiers) =
            ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta, i.modifiers));
        let hover_pos = response.hover_pos();
        if hover_pos.is_some() {
            if zoom_delta != 1.0 {
                if let Some(p) = hover_pos {
                    out.zoom = Some((
                        1.0 / zoom_delta as f64,
                        x_to_time(p.x, &window, outer.left(), w),
                    ));
                }
            } else if scroll_delta.x.abs() > 0.0 || (modifiers.shift && scroll_delta.y.abs() > 0.0)
            {
                let dx = if scroll_delta.x.abs() > 0.0 {
                    scroll_delta.x
                } else {
                    scroll_delta.y
                };
                out.pan_s = Some(-(dx / w) as f64 * window.duration());
            } else if scroll_delta.y.abs() > 0.0 {
                scroll = (scroll - scroll_delta.y).clamp(0.0, max_scroll);
            }
        }
        scroll = scroll.clamp(0.0, max_scroll);
        ui.data_mut(|d| d.insert_temp(scroll_id, scroll));
        if response.dragged() {
            let d = response.drag_delta();
            if d.x.abs() > 0.0 {
                out.pan_s = Some(-(d.x / w) as f64 * window.duration());
            }
        }

        // Grid.
        let step = crate::timefmt::nice_time_step(window.duration(), (w / 110.0).max(2.0) as f64);
        let ticks = tick_times(&window, step);
        if style.show_grid {
            for &t in &ticks {
                let x = time_to_x(t, &window, outer.left(), w);
                painter.line_segment(
                    [Pos2::new(x, outer.top()), Pos2::new(x, outer.bottom())],
                    Stroke::new(1.0, style.grid.to_color32()),
                );
            }
        }

        // Common scale when not normalising per trace. Columns stay on a fixed
        // time grid; the scale grows at once and shrinks only after it has been
        // too large for a few seconds.
        let now = ui.input(|i| i.time);
        let mut offsets = Vec::with_capacity(input.channels.len());
        let mut global_amp = 0.0f32;
        for (i, _) in input.channels.iter().enumerate() {
            let segs: Vec<&Trace> = input.buffers[i]
                .segments()
                .iter()
                .filter(|s| s.start <= window.end && s.end_exclusive() >= window.start)
                .collect();
            let mean = if input.filtered[i] {
                0.0
            } else {
                visible_mean(&segs, &window)
            };
            let env = anchored_columns(&segs, &window, w, self.column_dt, 0.0);
            self.column_dt = Some(env.dt);
            let amp = env
                .cols
                .iter()
                .flatten()
                .map(|(lo, hi)| (lo - mean).abs().max((hi - mean).abs()))
                .fold(0.0f32, f32::max);
            global_amp = global_amp.max(amp);
            offsets.push((segs, env, amp, mean));
        }
        let (_, global_half) = self
            .held_global
            .update(0.0, (global_amp as f64).max(1e-6), now);
        self.held_channel.retain(|k, _| input.channels.contains(k));

        let trace_color = style.trace.to_color32();
        let label_font = FontId::proportional(11.5);
        let pointer_row =
            hover_pos.map(|p| ((p.y - outer.top() + scroll) / row_h).floor() as isize);
        for (row, (nslc, (segs, env, amp, mean))) in
            input.channels.iter().zip(offsets.iter()).enumerate()
        {
            let top = outer.top() + row as f32 * row_h - scroll;
            let rect = Rect::from_min_size(Pos2::new(outer.left(), top), Vec2::new(w, row_h));
            if rect.bottom() < outer.top() || rect.top() > outer.bottom() {
                continue;
            }
            let rp = painter.with_clip_rect(if style.clip {
                rect.intersect(outer)
            } else {
                outer
            });
            if input.selected == Some(nslc) {
                rp.rect_filled(rect, 0.0, style.selection.to_color32());
            } else if row % 2 == 1 {
                rp.rect_filled(rect, 0.0, visuals.faint_bg_color.gamma_multiply(0.5));
            }
            rp.line_segment(
                [
                    Pos2::new(rect.left(), rect.bottom()),
                    Pos2::new(rect.right(), rect.bottom()),
                ],
                Stroke::new(1.0, style.grid.to_color32()),
            );
            let kind = input.kinds.get(row).copied().unwrap_or(ChannelView::Wave);
            if kind != ChannelView::Wave {
                paint_special_row(ui, self, input, row, kind, rect, &window);
            }
            let (center, channel_half) = self.held_channel.entry(nslc.clone()).or_default().update(
                *mean as f64,
                (*amp as f64).max(1e-6),
                now,
            );
            let value_half = if style.normalize_per_trace {
                channel_half
            } else {
                global_half
            };
            let half_px = row_h * 0.45;
            let k = (half_px as f64 / value_half) as f32;
            let cy = rect.center().y;
            if kind == ChannelView::Wave {
                let samples_per_col = segs.first().map(|s| s.rate * env.dt).unwrap_or(0.0);
                let stroke = Stroke::new(style.trace_width.min(3.0), trace_color);
                if samples_per_col >= 1.5 {
                    // Envelope zig-zag through column minima/maxima; break the line at gaps.
                    let mut pts: Vec<Pos2> = Vec::new();
                    for (c, v) in env.cols.iter().enumerate() {
                        match v {
                            Some((lo, hi)) => {
                                let x = outer.left() + env.x_first + c as f32 * env.px;
                                let y = |v: f32| cy - (v - center as f32) * k;
                                pts.push(Pos2::new(x, y(*lo)));
                                pts.push(Pos2::new(x, y(*hi)));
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
                } else {
                    for seg in segs {
                        let pts: Vec<Pos2> = seg
                            .data
                            .iter()
                            .enumerate()
                            .filter_map(|(i, v)| {
                                let t = seg.time_at(i);
                                (v.is_finite()
                                    && t >= window.start - seg.delta()
                                    && t <= window.end + seg.delta())
                                .then(|| {
                                    Pos2::new(
                                        time_to_x(t, &window, outer.left(), w),
                                        cy - (v - center as f32) * k,
                                    )
                                })
                            })
                            .collect();
                        if pts.len() > 1 {
                            rp.add(Shape::line(pts, stroke));
                        }
                    }
                }
                if segs.is_empty() {
                    rp.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        tr("waves.no_data"),
                        label_font.clone(),
                        visuals.weak_text_color(),
                    );
                }
                paint_archive_notes(
                    &rp,
                    rect,
                    &window,
                    channel_notes(input.notes, row),
                    visuals.dark_mode,
                );
            }

            // Picks on a waveform or a spectrogram. Spectra and particle rows have no time picks.
            if matches!(kind, ChannelView::Wave | ChannelView::Spectrogram) {
                let selected_pick = self
                    .pickers
                    .get(&input.view_id)
                    .and_then(PickController::selected);
                for (j, p) in input.picks[row].iter().enumerate() {
                    if !window.contains(p.time) {
                        continue;
                    }
                    let x = time_to_x(p.time, &window, outer.left(), w);
                    let base = if p.phase == Phase::P {
                        style.pick_p.to_color32()
                    } else {
                        style.pick_s.to_color32()
                    };
                    let own = p.nslc == *nslc;
                    let color = if own { base } else { base.gamma_multiply(0.45) };
                    let is_selected =
                        selected_pick.is_some_and(|t| t.channel == row && t.index == j);
                    rp.line_segment(
                        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                        Stroke::new(
                            if is_selected {
                                3.0
                            } else if own {
                                2.0
                            } else {
                                1.0
                            },
                            color,
                        ),
                    );
                    if own {
                        let txt = pick_label(p);
                        let galley = rp.layout_no_wrap(
                            txt,
                            FontId::monospace(11.0),
                            crate::theme::contrast_text(base),
                        );
                        let r = Rect::from_min_size(
                            Pos2::new(x + 2.0, rect.top() + 2.0),
                            galley.size() + Vec2::new(6.0, 2.0),
                        );
                        rp.rect_filled(r, 3.0, base);
                        rp.galley(r.min + Vec2::new(3.0, 1.0), galley, color);
                    }
                }
                for a in input.arrivals.get(row).map(Vec::as_slice).unwrap_or(&[]) {
                    if !window.contains(a.time) {
                        continue;
                    }
                    let x = time_to_x(a.time, &window, outer.left(), w);
                    let color = a.color.unwrap_or(style.theoretical_p.to_color32());
                    rp.extend(Shape::dashed_line(
                        &[Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                        Stroke::new(1.0, color),
                        4.0,
                        3.0,
                    ));
                    rp.text(
                        Pos2::new(x + 2.0, rect.bottom() - 2.0),
                        Align2::LEFT_BOTTOM,
                        a.label.to_lowercase(),
                        FontId::monospace(10.0),
                        color,
                    );
                }
            }
            // Channel label.
            let label = format!("{} {}", nslc.sta, nslc.cha);
            let galley = rp.layout_no_wrap(label, label_font.clone(), visuals.text_color());
            let lr = Rect::from_min_size(
                rect.min + Vec2::new(4.0, 3.0),
                galley.size() + Vec2::new(8.0, 2.0),
            );
            rp.rect_filled(lr, 3.0, bg.gamma_multiply(0.85));
            rp.galley(lr.min + Vec2::new(4.0, 1.0), galley, visuals.text_color());
            let mut extra = nslc.net.clone();
            if !nslc.loc.is_empty() {
                extra.push('.');
                extra.push_str(&nslc.loc);
            }
            match kind {
                ChannelView::Wave => {
                    if input.filtered[row]
                        && let Some(tag) = input.filter_tag
                    {
                        extra.push_str(" · ");
                        extra.push_str(tag);
                    }
                    if let Some(l) = input.latency[row] {
                        extra.push_str(&format!(" · {}", crate::timefmt::latency_text(l)));
                    }
                }
                ChannelView::Spectrogram => {
                    let (lo, hi) = qn_waveview::spectrogram::effective_freq_range(
                        input.spectro.fmin,
                        input.spectro.fmax,
                        input.buffers[row].rate(),
                    );
                    extra = format!(
                        "{}-{} Hz",
                        qn_waveview::spectrogram::format_freq(lo),
                        qn_waveview::spectrogram::format_freq(hi)
                    );
                }
                ChannelView::Spectra | ChannelView::ParticleMotion => extra.clear(),
            }
            if !extra.is_empty() {
                rp.text(
                    Pos2::new(lr.right() + 4.0, lr.center().y),
                    Align2::LEFT_CENTER,
                    extra,
                    FontId::proportional(10.0),
                    visuals.weak_text_color(),
                );
            }

            if pointer_row == Some(row as isize)
                && let Some(p) = hover_pos
            {
                out.hover = Some((nslc.clone(), x_to_time(p.x, &window, outer.left(), w)));
            }
        }
        if input.channels.is_empty() {
            painter.text(
                outer.center(),
                Align2::CENTER_CENTER,
                tr("waves.empty"),
                FontId::proportional(14.0),
                visuals.weak_text_color(),
            );
        }

        // Picking keys through the shared state machine.
        let picker = self.pickers.entry(input.view_id).or_default();
        if picker.bindings != *input.pick_bindings {
            picker.bindings = input.pick_bindings.clone();
        }
        let lists: Vec<&[Pick]> = input.picks.iter().map(Vec::as_slice).collect();
        let scene = PickScene {
            picks: &lists,
            px_per_sec: w as f64 / window.duration().max(1e-9),
            hit_radius: HIT_RADIUS,
        };
        picker.sync(&scene);
        if !input.typing
            && let Some(p) = hover_pos
        {
            let pointer = PickPointer {
                channel: pointer_row
                    .filter(|r| *r >= 0 && (*r as usize) < input.channels.len())
                    .map(|r| r as usize),
                time: x_to_time(p.x, &window, outer.left(), w),
                x: p.x,
            };
            let keys: Vec<(egui::Key, egui::Modifiers)> = ui.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } => Some((*key, *modifiers)),
                        _ => None,
                    })
                    .collect()
            });
            for (key, modifiers) in keys {
                let o = picker.handle(
                    &scene,
                    &PickInput::Key {
                        key,
                        modifiers,
                        pointer: Some(pointer),
                    },
                );
                out.picks.extend(o.actions);
            }
            if response.clicked() {
                let o = picker.handle(&scene, &PickInput::Click { pointer });
                out.picks.extend(o.actions);
            }
        }

        // Cursor line and time readout.
        let cursor_x = hover_pos.map(|p| p.x).or_else(|| {
            input
                .linked_cursor
                .filter(|t| window.contains(*t))
                .map(|t| time_to_x(t, &window, outer.left(), w))
        });
        if let Some(x) = cursor_x {
            let cursor = style.cursor.to_color32();
            painter.line_segment(
                [Pos2::new(x, outer.top()), Pos2::new(x, outer.bottom())],
                Stroke::new(1.0, cursor),
            );
            let t = x_to_time(x, &window, outer.left(), w).min(input.now);
            if hover_pos.is_some() {
                out.cursor_time = Some(t);
            }
            let txt = if input.tool_note.is_empty() {
                input.tz.format(t, "%H:%M:%S%.3f")
            } else {
                format!(
                    "{}  {}",
                    input.tz.format(t, "%H:%M:%S%.3f"),
                    input.tool_note
                )
            };
            let galley = painter.layout_no_wrap(
                txt,
                FontId::monospace(11.0),
                crate::theme::contrast_text(cursor),
            );
            let x = (x + 4.0).min(outer.right() - galley.size().x - 8.0);
            let r = Rect::from_min_size(
                Pos2::new(x, outer.top() + 2.0),
                galley.size() + Vec2::new(6.0, 2.0),
            );
            painter.rect_filled(r, 3.0, cursor);
            painter.galley(r.min + Vec2::new(3.0, 1.0), galley, cursor);
        }
        if response.clicked() || response.secondary_clicked() {
            out.clicked_channel = out.hover.as_ref().map(|h| h.0.clone());
            if response.clicked() {
                out.clicked_time = out.hover.as_ref().map(|h| h.1);
            }
        }
        if let Some((nslc, t)) = out.hover.clone() {
            response.context_menu(|ui| context_menu(ui, &nslc, t, &mut out));
        }
        if let Some(payload) = response.dnd_release_payload::<Vec<Nslc>>() {
            out.dropped = (*payload).clone();
        }
        if response.dnd_hover_payload::<Vec<Nslc>>().is_some() {
            painter.rect_stroke(
                outer.shrink(2.0),
                4.0,
                Stroke::new(2.0, input.accent),
                egui::StrokeKind::Inside,
            );
        }

        // Time axis.
        let (axis, axis_resp) =
            ui.allocate_exact_size(Vec2::new(avail.x, AXIS_H), Sense::click_and_drag());
        let shift = ui.input(|i| i.modifiers.shift);
        if axis_resp.drag_started_by(egui::PointerButton::Primary)
            && shift
            && let Some(p) = axis_resp.interact_pointer_pos()
        {
            self.axis_drag = Some((p.x, p.x));
        }
        if let Some((x0, _)) = self.axis_drag
            && axis_resp.dragged()
            && let Some(p) = axis_resp.interact_pointer_pos()
        {
            let x1 = p.x.clamp(axis.left(), axis.right());
            self.axis_drag = Some((x0, x1));
            ui.painter().rect_filled(
                Rect::from_min_max(
                    Pos2::new(x0.min(x1), axis.top()),
                    Pos2::new(x0.max(x1), axis.bottom()),
                ),
                0.0,
                input.accent.gamma_multiply(0.25),
            );
        }
        if axis_resp.drag_stopped()
            && let Some((x0, x1)) = self.axis_drag.take()
            && (x1 - x0).abs() >= 4.0
        {
            let t0 = x_to_time(x0, &window, axis.left(), w);
            let t1 = x_to_time(x1, &window, axis.left(), w);
            out.analyze = Some(crate::backend::TimeWindow::new(t0.min(t1), t0.max(t1)));
        }
        let ap = ui.painter_at(axis);
        let fmt = tick_format(step);
        for &t in &ticks {
            let x = time_to_x(t, &window, axis.left(), w);
            ap.line_segment(
                [Pos2::new(x, axis.top()), Pos2::new(x, axis.top() + 4.0)],
                Stroke::new(1.0, visuals.weak_text_color()),
            );
            ap.text(
                Pos2::new(x, axis.top() + 5.0),
                Align2::CENTER_TOP,
                input.tz.format(t, fmt),
                FontId::monospace(10.5),
                visuals.weak_text_color(),
            );
        }

        out
    }
}

/// Caption painted on a spectrogram row, also its accessibility name.
fn spectrogram_caption(grid: &SpectrogramGrid) -> String {
    format!(
        "{} · {:.1}–{:.1} Hz",
        grid.nslc,
        grid.f0,
        grid.f0 + grid.df * grid.n_freq as f64
    )
}

/// Names the strip so a headless UI test can find it.
fn label_spectrogram_strip(response: &egui::Response, caption: &str) {
    let caption = caption.to_string();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, caption.clone()));
}

/// A centred hint on a row whose spectrogram is not ready yet.
fn show_spectrogram_hint(ui: &mut egui::Ui, rect: Rect, hint: &str) {
    ui.painter_at(rect).rect_filled(rect, 4.0, Color32::BLACK);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(
        egui::Layout::centered_and_justified(egui::Direction::TopDown),
    ));
    child.label(RichText::new(hint).color(Color32::from_gray(220)));
}

/// One cached amplitude spectrum.
struct SpectrumEntry {
    end: f64,
    span: f64,
    live: bool,
    log_freq: bool,
    log_power: bool,
    freqs: Vec<f64>,
    amps: Vec<f64>,
}

/// Samples of the longest segment that overlaps `window`, and its sample rate.
fn window_samples(buffer: &TraceBuffer, window: &TimeWindow) -> Option<(Vec<f64>, f64)> {
    let seg = buffer
        .segments()
        .iter()
        .filter(|s| s.start < window.end && s.end_exclusive() > window.start)
        .max_by_key(|s| s.len())?;
    let mut x = Vec::new();
    for (i, v) in seg.data.iter().enumerate() {
        let t = seg.time_at(i);
        if t >= window.start && t <= window.end && v.is_finite() {
            x.push(*v as f64);
        }
    }
    (x.len() >= 8 && seg.rate.is_finite() && seg.rate > 0.0).then_some((x, seg.rate))
}

fn spectrum_entry<'a>(
    cache: &'a mut HashMap<Nslc, SpectrumEntry>,
    nslc: &Nslc,
    buffer: &TraceBuffer,
    window: TimeWindow,
    live: bool,
    opts: &SpectraOptions,
) -> Option<&'a SpectrumEntry> {
    let fresh = cache.get(nslc).is_some_and(|e| {
        e.log_freq == opts.log_freq
            && e.log_power == opts.log_power
            && if live {
                e.live
                    && (window.end - e.end) < SPECTROGRAM_REFRESH_S
                    && (window.duration() - e.span).abs() < 1.0
            } else {
                !e.live
                    && (window.start - (e.end - e.span)).abs() < 1e-3
                    && (window.end - e.end).abs() < 1e-3
            }
    });
    if !fresh {
        let (x, fs) = window_samples(buffer, &window)?;
        let (amps, df) = qn_dsp::amplitude_spectrum(&x, fs);
        let freqs: Vec<f64> = (0..amps.len()).map(|k| k as f64 * df).collect();
        cache.insert(
            nslc.clone(),
            SpectrumEntry {
                end: window.end,
                span: window.duration(),
                live,
                log_freq: opts.log_freq,
                log_power: opts.log_power,
                freqs,
                amps,
            },
        );
    }
    cache.get(nslc)
}

struct SpectrumDraw<'a> {
    cache: &'a mut HashMap<Nslc, SpectrumEntry>,
    nslc: &'a Nslc,
    buffer: &'a TraceBuffer,
    window: TimeWindow,
    live: bool,
    opts: &'a SpectraOptions,
}

fn paint_spectrum(ui: &mut egui::Ui, rect: Rect, draw: SpectrumDraw<'_>) {
    let SpectrumDraw {
        cache,
        nslc,
        buffer,
        window,
        live,
        opts,
    } = draw;
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, Color32::from_black_alpha(40));
    let Some(entry) = spectrum_entry(cache, nslc, buffer, window, live, opts) else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            tr("waves.no_data"),
            FontId::proportional(12.0),
            Color32::from_gray(180),
        );
        return;
    };
    let f: Vec<(f64, f64)> = entry
        .freqs
        .iter()
        .zip(entry.amps.iter())
        .filter(|(f, a)| **f > 0.0 && a.is_finite() && **a > 0.0)
        .map(|(f, a)| (*f, *a))
        .collect();
    if f.len() < 2 {
        return;
    }
    let (f0, f1) = if opts.log_freq {
        (f.first().unwrap().0.log10(), f.last().unwrap().0.log10())
    } else {
        (0.0, f.last().unwrap().0)
    };
    let amps: Vec<f64> = f
        .iter()
        .map(|(_, a)| if opts.log_power { a.log10() } else { *a })
        .collect();
    let lo = amps.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = amps.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span_a = (hi - lo).max(1e-9);
    let span_f = (f1 - f0).max(1e-9);
    let pts: Vec<Pos2> = f
        .iter()
        .zip(amps.iter())
        .map(|((freq, _), amp)| {
            let xf = if opts.log_freq { freq.log10() } else { *freq };
            let x = rect.left() + ((xf - f0) / span_f) as f32 * rect.width();
            let y = rect.bottom() - ((amp - lo) / span_a) as f32 * rect.height();
            Pos2::new(x, y)
        })
        .collect();
    painter.add(Shape::line(
        pts,
        Stroke::new(1.25, Color32::from_rgb(120, 190, 255)),
    ));
    let axis = Color32::from_gray(170);
    let font = FontId::monospace(10.0);
    painter.text(
        Pos2::new(rect.left() + 4.0, rect.bottom() - 2.0),
        Align2::LEFT_BOTTOM,
        format!("{:.2} Hz", f.first().unwrap().0),
        font.clone(),
        axis,
    );
    painter.text(
        Pos2::new(rect.right() - 4.0, rect.bottom() - 2.0),
        Align2::RIGHT_BOTTOM,
        format!("{:.1} Hz", f.last().unwrap().0),
        font,
        axis,
    );
    let resp = ui.interact(
        rect,
        ui.scope_id()
            .with(("spectrum", nslc.sta.clone(), nslc.cha.clone())),
        Sense::hover(),
    );
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Label, true, format!("Spectrum {nslc}"))
    });
    if let Some(p) = resp.hover_pos() {
        let xf = f0 + ((p.x - rect.left()) / rect.width().max(1.0)) as f64 * span_f;
        let freq = if opts.log_freq { 10f64.powf(xf) } else { xf };
        let nearest = f
            .iter()
            .min_by(|a, b| (a.0 - freq).abs().total_cmp(&(b.0 - freq).abs()));
        if let Some((hz, amp)) = nearest {
            resp.on_hover_text(format!("{hz:.3} Hz  {amp:.3}"));
        }
    }
}

fn component_kind(cha: &str) -> Option<u8> {
    match cha.as_bytes().last()? {
        b'Z' => Some(0),
        b'N' | b'1' => Some(1),
        b'E' | b'2' => Some(2),
        _ => None,
    }
}

fn find_component<'a>(
    nslc: &Nslc,
    kind: u8,
    own: &'a TraceBuffer,
    siblings: &'a [(Nslc, &'a TraceBuffer)],
) -> Option<&'a TraceBuffer> {
    if component_kind(&nslc.cha) == Some(kind) {
        return Some(own);
    }
    let same_loc = siblings.iter().find(|(n, _)| {
        n.net == nslc.net
            && n.sta == nslc.sta
            && n.loc == nslc.loc
            && component_kind(&n.cha) == Some(kind)
    });
    let any = siblings.iter().find(|(n, _)| {
        n.net == nslc.net && n.sta == nslc.sta && component_kind(&n.cha) == Some(kind)
    });
    same_loc.or(any).map(|(_, b)| *b)
}

fn component_series(buffer: &TraceBuffer, window: &TimeWindow) -> Vec<(f64, f32)> {
    let mut out = Vec::new();
    for seg in buffer.segments() {
        for (i, v) in seg.data.iter().enumerate() {
            let t = seg.time_at(i);
            if t >= window.start && t <= window.end && v.is_finite() {
                out.push((t, *v));
            }
        }
    }
    out
}

fn paint_particle(
    ui: &mut egui::Ui,
    rect: Rect,
    nslc: &Nslc,
    own: &TraceBuffer,
    siblings: &[(Nslc, &TraceBuffer)],
    window: TimeWindow,
    focus: Option<&(Nslc, Epoch)>,
) {
    let painter = ui.painter_at(rect);
    let win = focus
        .filter(|(n, _)| n.station_id() == nslc.station_id())
        .map(|(_, t)| TimeWindow::new((t - 2.0).max(window.start), (t + 2.0).min(window.end)))
        .filter(|w| w.duration() > 0.2)
        .unwrap_or(window);
    let z = find_component(nslc, 0, own, siblings);
    let n = find_component(nslc, 1, own, siblings);
    let e = find_component(nslc, 2, own, siblings);
    let resp = ui.interact(
        rect,
        ui.scope_id()
            .with(("particle", nslc.sta.clone(), nslc.cha.clone())),
        Sense::hover(),
    );
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Label, true, format!("Particle {nslc}"))
    });
    let Some((z, n, e)) = z.zip(n).zip(e).map(|((z, n), e)| (z, n, e)) else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            tr("waves.particle_missing"),
            FontId::proportional(12.0),
            Color32::from_gray(180),
        );
        return;
    };
    let series = [
        component_series(z, &win),
        component_series(n, &win),
        component_series(e, &win),
    ];
    let pairs = [
        (&series[0], &series[1], "Z-N"),
        (&series[0], &series[2], "Z-E"),
        (&series[1], &series[2], "N-E"),
    ];
    let gap = 4.0;
    let side = ((rect.width() - gap * 2.0) / 3.0)
        .min(rect.height() - 14.0)
        .max(8.0);
    for (i, (a, b, name)) in pairs.iter().enumerate() {
        let left = rect.left() + i as f32 * (side + gap);
        let square = Rect::from_min_size(Pos2::new(left, rect.top() + 2.0), Vec2::splat(side));
        painter.rect_stroke(
            square,
            2.0,
            Stroke::new(1.0, Color32::from_gray(80)),
            egui::StrokeKind::Inside,
        );
        let pts = paired(a, b);
        if pts.len() > 1 {
            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
            for (x, y) in &pts {
                lo = lo.min(x.min(*y));
                hi = hi.max(x.max(*y));
            }
            let span = (hi - lo).max(1e-6);
            let poly: Vec<Pos2> = pts
                .iter()
                .map(|(x, y)| {
                    Pos2::new(
                        square.left() + (x - lo) / span * square.width(),
                        square.bottom() - (y - lo) / span * square.height(),
                    )
                })
                .collect();
            painter.add(Shape::line(
                poly,
                Stroke::new(1.0, Color32::from_rgb(255, 180, 80)),
            ));
        }
        painter.text(
            Pos2::new(square.center().x, rect.bottom() - 1.0),
            Align2::CENTER_BOTTOM,
            *name,
            FontId::proportional(10.0),
            Color32::from_gray(180),
        );
    }
    resp.on_hover_text(tr("tip.view_particle"));
}

/// Pairs two time series by walking the slower one and taking the nearest sample of the other.
fn paired(a: &[(f64, f32)], b: &[(f64, f32)]) -> Vec<(f32, f32)> {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let (slow, fast) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let swapped = a.len() > b.len();
    let mut out = Vec::with_capacity(slow.len());
    let mut j = 0usize;
    for (t, v) in slow {
        while j + 1 < fast.len() && (fast[j + 1].0 - t).abs() <= (fast[j].0 - t).abs() {
            j += 1;
        }
        if (fast[j].0 - t).abs() > 0.05 {
            continue;
        }
        out.push(if swapped {
            (fast[j].1, *v)
        } else {
            (*v, fast[j].1)
        });
    }
    out
}

fn paint_special_row(
    ui: &mut egui::Ui,
    renderer: &mut PainterWaveRenderer,
    input: &WaveViewInput<'_>,
    row: usize,
    kind: ChannelView,
    rect: Rect,
    window: &TimeWindow,
) {
    match kind {
        ChannelView::Spectrogram => {
            if let Some(grid) = input.grids.get(row).copied().flatten() {
                let db = channel_db_range(
                    &mut renderer.smoothed_db,
                    &input.channels[row],
                    input.spectro.auto_db,
                    (input.spectro.db_min, input.spectro.db_max),
                    Some(grid.db.as_slice()),
                );
                let painter = ui.painter_at(rect);
                let tex = renderer.spectrogram_texture(ui.ctx(), grid, db);
                let t0 = grid.t0 - grid.dt / 2.0;
                let t1 = grid.t0 + grid.dt * (grid.n_time as f64 - 0.5);
                let x0 = time_to_x(t0, window, rect.left(), rect.width());
                let x1 = time_to_x(t1, window, rect.left(), rect.width());
                painter.image(
                    tex.id(),
                    Rect::from_x_y_ranges(x0..=x1, rect.y_range()),
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
                let (flo, fhi) = qn_waveview::spectrogram::effective_freq_range(
                    input.spectro.fmin,
                    input.spectro.fmax,
                    input.buffers[row].rate(),
                );
                qn_waveview::spectrogram::paint_freq_labels(
                    &painter,
                    rect,
                    flo,
                    fhi,
                    ui.visuals().weak_text_color(),
                    FontId::proportional(10.0),
                    ui.visuals().panel_fill,
                );
                let caption = spectrogram_caption(grid);
                let resp = ui.interact(
                    rect,
                    ui.scope_id().with(("spectro-row", input.view_id, row)),
                    Sense::hover(),
                );
                label_spectrogram_strip(&resp, &caption);
            } else if let Some(hint) = input.hints.get(row).copied().flatten() {
                show_spectrogram_hint(ui, rect, hint);
            }
        }
        ChannelView::Spectra => paint_spectrum(
            ui,
            rect,
            SpectrumDraw {
                cache: &mut renderer.spectra,
                nslc: &input.channels[row],
                buffer: input.buffers[row],
                window: *window,
                live: input.live,
                opts: input.spectra,
            },
        ),
        ChannelView::ParticleMotion => paint_particle(
            ui,
            rect,
            &input.channels[row],
            input.buffers[row],
            input.siblings,
            *window,
            input.focus_pick.as_ref(),
        ),
        ChannelView::Wave => {}
    }
}

/// How often a following view recomputes its spectrogram, seconds.
pub const SPECTROGRAM_REFRESH_S: f64 = 2.0;
/// An unanswered spectrogram request stops blocking a new one after this, seconds.
pub const SPECTROGRAM_TIMEOUT_S: f64 = 10.0;
/// Wait after the channel, the covered window, or the zoom changes before requesting, seconds.
pub const SPECTROGRAM_DEBOUNCE_S: f64 = 0.3;
/// Recompute when the visible length changes by more than this factor.
pub const SPECTROGRAM_ZOOM_FACTOR: f64 = 2.0;
/// A window this close to the grid's span still counts as covered, seconds.
const SPECTROGRAM_COVERAGE_EPS_S: f64 = 1e-3;

/// The grid a spectrogram decision is compared against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpectroGridRef<'a> {
    /// Channel the grid belongs to.
    pub nslc: &'a Nslc,
    /// Start of the window the grid was computed for.
    pub t0: Epoch,
    /// End of that window.
    pub t1: Epoch,
    /// Length of that window, s.
    pub window_len: f64,
}

/// A spectrogram request that has not been answered yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpectroInFlight {
    /// Request id.
    pub id: u64,
    /// When it was sent.
    pub sent_at: Epoch,
}

/// What was wrong with the current grid, and since when.
#[derive(Clone, Debug, PartialEq)]
pub struct SpectroMismatch {
    /// When this target was first observed.
    pub since: Epoch,
    /// Channel to compute.
    pub nslc: Nslc,
    /// The view was following live data. Its edges move, so only the length is part of the target.
    pub live: bool,
    /// Visible window start. Compared for static views.
    pub start: Epoch,
    /// Visible window end. Compared for static views.
    pub end: Epoch,
}

/// Inputs of [`spectrogram_refresh`].
#[derive(Clone, Copy, Debug)]
pub struct SpectroQuery<'a> {
    /// Current time.
    pub now: Epoch,
    /// The view follows live data.
    pub live: bool,
    /// Selected channel. Nothing is requested without one.
    pub selected: Option<&'a Nslc>,
    /// Last grid held for this view.
    pub grid: Option<SpectroGridRef<'a>>,
    /// The view's in-flight request.
    pub pending: Option<SpectroInFlight>,
    /// When this view last sent a request.
    pub last_request_at: Option<Epoch>,
    /// Visible window.
    pub window: TimeWindow,
    /// Debounce memory from the previous call.
    pub mismatch: Option<&'a SpectroMismatch>,
}

/// Whether to request a new grid, and the debounce memory to store.
#[derive(Clone, Debug, PartialEq)]
pub struct SpectroDecision {
    /// Window to compute. `None` means wait.
    pub request: Option<TimeWindow>,
    /// Debounce memory for the next call (`None` when the grid is current or a request was made).
    pub mismatch: Option<SpectroMismatch>,
}

fn spectrogram_blocking(pending: Option<SpectroInFlight>, now: Epoch) -> bool {
    pending.is_some_and(|p| {
        let age = now - p.sent_at;
        age.is_finite() && age < SPECTROGRAM_TIMEOUT_S
    })
}

fn same_spectrogram_target(
    remembered: &SpectroMismatch,
    nslc: &Nslc,
    live: bool,
    window: &TimeWindow,
) -> bool {
    if remembered.nslc != *nslc || remembered.live != live {
        return false;
    }
    if live {
        (remembered.end - remembered.start) == window.duration()
    } else {
        remembered.start == window.start && remembered.end == window.end
    }
}

/// The held grid still describes `selected` over `window`.
fn spectrogram_current(q: &SpectroQuery<'_>, selected: &Nslc) -> bool {
    let Some(grid) = q.grid else {
        return false;
    };
    if grid.nslc != selected {
        return false;
    }
    let len = q.window.duration();
    let base = grid.window_len;
    if !(len.is_finite() && len > 0.0 && base.is_finite() && base > 0.0) {
        return false;
    }
    // More than 2× longer or shorter than the grid's window.
    if len / base > SPECTROGRAM_ZOOM_FACTOR || base / len > SPECTROGRAM_ZOOM_FACTOR {
        return false;
    }
    if !q.live {
        let eps = SPECTROGRAM_COVERAGE_EPS_S;
        if q.window.start < grid.t0 - eps || q.window.end > grid.t1 + eps {
            return false;
        }
    }
    true
}

/// Decides whether a view should request a spectrogram of its visible window.
///
/// A following view refreshes every [`SPECTROGRAM_REFRESH_S`] while nothing is in flight.
/// A changed channel, a static window that has left the grid, or a zoom of more than
/// [`SPECTROGRAM_ZOOM_FACTOR`] waits [`SPECTROGRAM_DEBOUNCE_S`]. A request older than
/// [`SPECTROGRAM_TIMEOUT_S`] no longer blocks. Live views ignore coverage: the cadence
/// owns the moving window, so a grid sliding along the axis is not itself a new target.
pub fn spectrogram_refresh(q: &SpectroQuery<'_>) -> SpectroDecision {
    let Some(selected) = q.selected else {
        return SpectroDecision {
            request: None,
            mismatch: None,
        };
    };
    let blocking = spectrogram_blocking(q.pending, q.now);
    if !spectrogram_current(q, selected) {
        let since = q
            .mismatch
            .filter(|m| same_spectrogram_target(m, selected, q.live, &q.window))
            .map(|m| m.since)
            .unwrap_or(q.now);
        if !blocking && q.now - since >= SPECTROGRAM_DEBOUNCE_S {
            return SpectroDecision {
                request: Some(q.window),
                mismatch: None,
            };
        }
        return SpectroDecision {
            request: None,
            mismatch: Some(SpectroMismatch {
                since,
                nslc: selected.clone(),
                live: q.live,
                start: q.window.start,
                end: q.window.end,
            }),
        };
    }
    let due = q.live
        && !blocking
        && q.last_request_at
            .is_none_or(|t| q.now - t >= SPECTROGRAM_REFRESH_S);
    SpectroDecision {
        request: due.then_some(q.window),
        mismatch: None,
    }
}

/// The grid to draw for this view: its own last result for the selected channel, or the
/// latest grid stored for that channel.
fn displayed_spectrogram<'a>(
    state: &'a crate::state::AppState,
    view_id: ViewId,
    nslc: &Nslc,
) -> Option<&'a SpectrogramGrid> {
    if let Some(held) = state.view_spectrograms.get(&(view_id, nslc.clone())) {
        return Some(&held.grid);
    }
    state.spectrograms.get(nslc)
}

/// Requests a new grid for each spectrogram row when the pure decision says so.
fn refresh_spectrogram(core: &mut Core, view: &crate::state::workspace::WaveView, now: Epoch) {
    let targets: Vec<Nslc> = view
        .channels
        .iter()
        .enumerate()
        .filter(|(i, _)| view.view_at(*i) == ChannelView::Spectrogram)
        .map(|(_, n)| n.clone())
        .collect();
    if targets.is_empty() {
        return;
    }
    let view_id = view.id;
    let window = view.resolve(core.live_end(now));
    let dirty = core.ui.spectro_dirty.contains(&view_id);
    core.ui.spectrogram_params = view.spectrogram.params();
    let mut sent = false;
    for nslc in targets {
        let key = (view_id, nslc.clone());
        let decision = {
            let held = core.state.view_spectrograms.get(&key);
            let grid = if dirty {
                None
            } else {
                held.map(|g| SpectroGridRef {
                    nslc: &g.grid.nslc,
                    t0: g.t0,
                    t1: g.t1,
                    window_len: g.window_len,
                })
            };
            let pending = core
                .state
                .spectrogram_pending
                .get(&key)
                .map(|p| SpectroInFlight {
                    id: p.id,
                    sent_at: p.sent_at,
                });
            spectrogram_refresh(&SpectroQuery {
                now,
                live: view.is_live(),
                selected: Some(&nslc),
                grid,
                pending,
                last_request_at: core.ui.spectrogram_requested.get(&key).copied(),
                window,
                mismatch: core.ui.spectrogram_mismatch.get(&key),
            })
        };
        let SpectroDecision { request, mismatch } = decision;
        match mismatch {
            Some(m) => {
                core.ui.spectrogram_mismatch.insert(key, m);
            }
            None => {
                core.ui.spectrogram_mismatch.remove(&key);
            }
        }
        if let Some(window) = request {
            core.request_spectrogram(view_id, nslc, window, now);
            sent = true;
        }
    }
    if sent && dirty {
        core.ui.spectro_dirty.remove(&view_id);
    }
}

/// Width reserved for the "More" overflow button when any group leaves the row.
const TOOLBAR_OVERFLOW_W: f32 = 84.0;
/// The zoom cluster (`−`, the span, `+`) gets this slot so the span cannot paint
/// into the overflow button.
const TOOLBAR_ZOOM_W: f32 = 168.0;

/// Which wave-toolbar groups fit in `rest` points (the width left after the canvas switcher).
///
/// Text labels become icons first. After that, the least-used groups drop off the row
/// (they move into the overflow menu): the event title, view settings, the theoretical
/// toggle, the first-run hint, fit-to-picks, the view-type control, then the filter.
/// Zoom stays as long as anything does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolbarPlan {
    pub icons: bool,
    pub live: bool,
    pub analyze: bool,
    pub hint: bool,
    pub zoom: bool,
    pub fit: bool,
    pub title: bool,
    pub pick: bool,
    pub filter: bool,
    pub theo: bool,
    pub views: bool,
    pub settings: bool,
}

impl ToolbarPlan {
    /// Something that belongs on this row did not fit.
    pub fn overflows(self, analyze_mode: bool, channels: bool, want_hint: bool) -> bool {
        ((!self.live || !self.analyze) && !analyze_mode)
            || (!self.hint && want_hint && !analyze_mode)
            || !self.zoom
            || (!self.fit && analyze_mode)
            || (!self.title && analyze_mode)
            || (!self.pick && analyze_mode)
            || !self.filter
            || !self.theo
            || (!self.views && channels)
            || (!self.settings && channels)
    }

    fn width(self) -> f32 {
        let mut w = 0.0;
        let mut n = 0u32;
        let mut add = |x: f32| {
            w += x;
            n += 1;
        };
        if self.live {
            add(120.0);
        }
        if self.analyze {
            add(230.0);
        }
        if self.hint {
            add(72.0);
        }
        if self.zoom {
            add(TOOLBAR_ZOOM_W);
        }
        if self.fit {
            add(if self.icons { 40.0 } else { 130.0 });
        }
        if self.title {
            add(160.0);
        }
        if self.pick {
            add(200.0);
        }
        if self.filter {
            add(140.0);
        }
        if self.theo {
            add(40.0);
        }
        if self.views {
            add(if self.icons { 168.0 } else { 400.0 });
        }
        if self.settings {
            add(if self.icons { 40.0 } else { 88.0 });
        }
        w + n as f32 * 6.0
    }
}

pub fn plan_toolbar_rest(
    rest: f32,
    analyze_mode: bool,
    channels: bool,
    want_hint: bool,
) -> ToolbarPlan {
    let mut plan = ToolbarPlan {
        icons: false,
        live: !analyze_mode,
        analyze: !analyze_mode,
        hint: !analyze_mode && want_hint,
        zoom: true,
        fit: analyze_mode,
        title: analyze_mode,
        pick: analyze_mode,
        filter: true,
        theo: true,
        views: channels,
        settings: channels,
    };
    loop {
        let extra = if plan.overflows(analyze_mode, channels, want_hint) {
            TOOLBAR_OVERFLOW_W
        } else {
            0.0
        };
        if plan.width() + extra <= rest {
            break;
        }
        if !plan.icons {
            plan.icons = true;
            continue;
        }
        if plan.title {
            plan.title = false;
            continue;
        }
        if plan.settings {
            plan.settings = false;
            continue;
        }
        if plan.theo {
            plan.theo = false;
            continue;
        }
        if plan.hint {
            plan.hint = false;
            continue;
        }
        if plan.fit {
            plan.fit = false;
            continue;
        }
        if plan.views {
            plan.views = false;
            continue;
        }
        if plan.filter {
            plan.filter = false;
            continue;
        }
        if plan.pick {
            plan.pick = false;
            continue;
        }
        if plan.analyze {
            plan.analyze = false;
            continue;
        }
        if plan.live {
            plan.live = false;
            continue;
        }
        plan.zoom = false;
        break;
    }
    plan
}

/// True when another `width` points still ends at or before `right`.
fn toolbar_room(ui: &egui::Ui, right: f32, width: f32) -> bool {
    ui.cursor().min.x + width <= right + 0.5
}

/// The Cursor / P / S control. `id_salt` keeps the toolbar and the guide distinct.
pub fn pick_tool_control(ui: &mut egui::Ui, tool: &mut crate::ui::PickTool, id_salt: &str) {
    let cursor = tr("waves.tool_cursor").to_string();
    let tip_c = tr("tip.tool_cursor").to_string();
    let tip_p = tr("tip.tool_p").to_string();
    let tip_s = tr("tip.tool_s").to_string();
    let items = [
        (crate::ui::PickTool::Cursor, cursor.as_str(), tip_c.as_str()),
        (crate::ui::PickTool::P, "P", tip_p.as_str()),
        (crate::ui::PickTool::S, "S", tip_s.as_str()),
    ];
    crate::ui::widgets::segmented(ui, id_salt, tool, &items);
}

/// Draws one wave view (toolbar + renderer) and applies what the user did.
pub fn show(ui: &mut egui::Ui, core: &mut Core, view_id: ViewId, now: Epoch) {
    show_with(ui, core, view_id, now, &mut |_, _| {});
}

/// [`show`] with `header` drawn at the start of the view's toolbar row (the clean layout's
/// canvas switcher goes there, so the canvas has one toolbar row).
pub fn show_with(
    ui: &mut egui::Ui,
    core: &mut Core,
    view_id: ViewId,
    now: Epoch,
    header: &mut dyn FnMut(&mut egui::Ui, &mut Core),
) {
    if core.ui.pick_tool != crate::ui::PickTool::Cursor
        && ui.input(|i| i.key_pressed(egui::Key::Escape))
    {
        core.ui.pick_tool = crate::ui::PickTool::Cursor;
    }
    let live_end = core.live_end(now);
    let Some(view) = core.state.workspace.view(view_id).cloned() else {
        ui.label(tr("waves.closed"));
        return;
    };
    let window = view.resolve(live_end);
    let mut filter_changed = false;
    let mut want_analyze = false;
    let mut dismiss_hint = false;
    let selected_rows = core
        .ui
        .wave_selection
        .get(&view_id)
        .cloned()
        .unwrap_or_default();
    let shown = view.uniform_view(&selected_rows);
    let mut set_kind: Option<ChannelView> = None;
    let mut spectro_edit = view.spectrogram;
    let mut spectra_edit = view.spectra;
    let mut opts_changed = false;
    let bar = ui
        .allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 36.0),
            egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(false),
            |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let row_w = ui.available_width();
                // set_max_width resets the cursor to the left of the row. Call it once,
                // before anything is placed, so later groups stay to the right of the header.
                ui.set_max_width(row_w);
                let origin = ui.cursor().min;
                let row = egui::Rect::from_min_size(origin, egui::vec2(row_w, 40.0));
                ui.set_clip_rect(row);
                header(ui, core);
                let analyze = core.config.layout.mode == crate::config::LayoutMode::Clean
                    && core.config.layout.workspace == crate::config::WorkspaceMode::Analyze;
                let want_hint = !analyze && !core.config.general.analyze_hint_dismissed;
                let plan = plan_toolbar_rest(
                    ui.available_width(),
                    analyze,
                    !view.channels.is_empty(),
                    want_hint,
                );
                let overflow = plan.overflows(analyze, !view.channels.is_empty(), want_hint);
                let content_right =
                    origin.x + row_w - if overflow { TOOLBAR_OVERFLOW_W } else { 0.0 };
                // Keep the groups out of the overflow slot. set_max_width would snap the
                // cursor back to the left and draw them on top of the header.
                ui.set_clip_rect(egui::Rect::from_min_max(
                    origin,
                    egui::pos2(content_right, origin.y + 40.0),
                ));
                let live = view.is_live();
                let fit_window = analyze.then(|| {
                    let times: Vec<f64> = core.state.event.picks.iter().map(|p| p.time).collect();
                    crate::ui::clean::fit_to_picks_window(&times)
                });
                let event_title = analyze.then(|| crate::ui::clean::event_title(core));
                let ws = &mut core.state.workspace;
                if plan.live && toolbar_room(ui, content_right, 120.0) {
                    // One control: Live resumes following, Paused freezes the window in place.
                    let label = if live {
                        format!("● {}", tr("waves.live"))
                    } else {
                        format!("⏸ {}", tr("waves.fixed"))
                    };
                    let color = if live {
                        crate::theme::status::OK
                    } else {
                        ui.visuals().weak_text_color()
                    };
                    if ui
                        .add(
                            egui::Button::new(RichText::new(label).color(color))
                                .frame_when_inactive(false),
                        )
                        .on_hover_text(tr("tip.follow_live"))
                        .clicked()
                        && let Some(v) = ws.view_mut(view_id)
                    {
                        if v.is_live() {
                            let w = v.resolve(live_end);
                            v.window = ViewWindow::Fixed(w);
                        } else {
                            v.follow_live(live_end);
                        }
                    }
                    if plan.analyze
                        && toolbar_room(ui, content_right, 230.0)
                        && ui
                            .button(format!("🔍 {}", tr("waves.analyze_window")))
                            .on_hover_text(tr("tip.analyze_window"))
                            .clicked()
                    {
                        want_analyze = true;
                    }
                    if plan.hint && toolbar_room(ui, content_right, 72.0) {
                        let hint = tr("waves.analyze_hint");
                        ui.allocate_ui_with_layout(
                            egui::vec2(48.0, ui.spacing().interact_size.y),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_max_width(48.0);
                                ui.add(
                                    egui::Label::new(RichText::new(hint).small().weak()).truncate(),
                                )
                                .widget_info(|| {
                                    egui::WidgetInfo::labeled(egui::Role::Label, false, hint)
                                });
                            },
                        );
                        if ui
                            .small_button("x")
                            .on_hover_text(tr("waves.dismiss_hint"))
                            .clicked()
                        {
                            dismiss_hint = true;
                        }
                    }
                }
                if plan.zoom && toolbar_room(ui, content_right, TOOLBAR_ZOOM_W) {
                    let span = crate::timefmt::duration(window.duration());
                    ui.allocate_ui_with_layout(
                        egui::vec2(TOOLBAR_ZOOM_W, ui.spacing().interact_size.y),
                        egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(false),
                        |ui| {
                            let slot = ui.max_rect();
                            ui.set_max_width(TOOLBAR_ZOOM_W);
                            ui.set_clip_rect(slot);
                            if ui
                                .add(egui::Button::new("−").frame_when_inactive(false))
                                .on_hover_text(tr("action.zoom_out"))
                                .clicked()
                                && let Some(v) = ws.view_mut(view_id)
                            {
                                v.zoom(2.0, None, live_end);
                            }
                            let label_w = (TOOLBAR_ZOOM_W - 72.0).max(36.0);
                            ui.allocate_ui_with_layout(
                                egui::vec2(label_w, ui.spacing().interact_size.y),
                                egui::Layout::left_to_right(egui::Align::Center)
                                    .with_main_wrap(false),
                                |ui| {
                                    ui.set_max_width(label_w);
                                    ui.set_clip_rect(ui.max_rect());
                                    ui.add(
                                        egui::Label::new(RichText::new(&span).monospace())
                                            .truncate()
                                            .wrap_mode(egui::TextWrapMode::Truncate),
                                    )
                                    .on_hover_text(tr("tip.span"))
                                    .widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::Role::Label,
                                            false,
                                            span.clone(),
                                        )
                                    });
                                },
                            );
                            if ui
                                .add(egui::Button::new("+").frame_when_inactive(false))
                                .on_hover_text(tr("action.zoom_in"))
                                .clicked()
                                && let Some(v) = ws.view_mut(view_id)
                            {
                                v.zoom(0.5, None, live_end);
                            }
                        },
                    );
                }
                if plan.fit
                    && toolbar_room(ui, content_right, if plan.icons { 40.0 } else { 130.0 })
                    && ui
                        .button(if plan.icons {
                            "<>".to_string()
                        } else {
                            tr("event.fit_picks").to_string()
                        })
                        .on_hover_text(tr("tip.fit_picks"))
                        .clicked()
                    && let Some(window) = fit_window.flatten()
                    && let Some(v) = ws.view_mut(view_id)
                {
                    v.window = ViewWindow::Fixed(window.not_after(live_end));
                }
                if plan.title
                    && toolbar_room(ui, content_right, 160.0)
                    && let Some(title) = &event_title
                {
                    ui.allocate_ui_with_layout(
                        egui::vec2(160.0, ui.spacing().interact_size.y),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_max_width(160.0);
                            ui.add(
                                egui::Label::new(RichText::new(title).small())
                                    .truncate()
                                    .wrap_mode(egui::TextWrapMode::Truncate),
                            )
                            .on_hover_text(title);
                        },
                    );
                }
                if plan.pick && toolbar_room(ui, content_right, 200.0) {
                    pick_tool_control(ui, &mut core.ui.pick_tool, "pick-tool-bar");
                }
                if plan.filter && toolbar_room(ui, content_right, 140.0) {
                    ui.separator();
                    let mut f = view.filter;
                    egui::ComboBox::from_id_salt(("filter", view_id))
                        .selected_text(tr(f.kind.i18n_key()))
                        .width(90.0)
                        .show_ui(ui, |ui| {
                            for k in FilterKind::ALL {
                                ui.selectable_value(&mut f.kind, k, tr(k.i18n_key()));
                            }
                        })
                        .response
                        .on_hover_text(tr("tip.filter"));
                    if matches!(f.kind, FilterKind::Bandpass | FilterKind::Highpass) {
                        ui.add(
                            egui::DragValue::new(&mut f.low_hz)
                                .range(0.01..=50.0)
                                .speed(0.05)
                                .suffix(" Hz"),
                        )
                        .on_hover_text(tr("tip.filter_low"));
                    }
                    if matches!(f.kind, FilterKind::Bandpass | FilterKind::Lowpass) {
                        ui.add(
                            egui::DragValue::new(&mut f.high_hz)
                                .range(0.02..=50.0)
                                .speed(0.05)
                                .suffix(" Hz"),
                        )
                        .on_hover_text(tr("tip.filter_high"));
                    }
                    if f.is_active() {
                        ui.toggle_value(&mut f.zero_phase, tr("waves.zero_phase"))
                            .on_hover_text(tr("tip.zero_phase"));
                    }
                    if f != view.filter
                        && let Some(v) = ws.view_mut(view_id)
                    {
                        v.filter = f;
                        filter_changed = true;
                    }
                }
                if plan.theo && toolbar_room(ui, content_right, 40.0) {
                    ui.separator();
                    let mut theo = view.show_theoretical;
                    if ui
                        .toggle_value(&mut theo, "⏱")
                        .on_hover_text(format!(
                            "{} — {}",
                            tr("waves.theoretical"),
                            tr("tip.theoretical")
                        ))
                        .changed()
                        && let Some(v) = ws.view_mut(view_id)
                    {
                        v.show_theoretical = theo;
                    }
                }
                if !view.channels.is_empty()
                    && ((plan.views
                        && toolbar_room(ui, content_right, if plan.icons { 168.0 } else { 400.0 }))
                        || (plan.settings
                            && toolbar_room(
                                ui,
                                content_right,
                                if plan.icons { 40.0 } else { 88.0 },
                            )))
                {
                    let mut current = shown;
                    let items: Vec<(Option<ChannelView>, String, String)> = ChannelView::ALL
                        .into_iter()
                        .map(|k| {
                            let label = if plan.icons {
                                match k {
                                    ChannelView::Wave => "〰",
                                    ChannelView::Spectra => "Hz",
                                    ChannelView::Spectrogram => "Sg",
                                    ChannelView::ParticleMotion => "Pm",
                                }
                                .to_string()
                            } else {
                                tr(k.i18n_key()).to_string()
                            };
                            (Some(k), label, tr(k.tip_key()).to_string())
                        })
                        .collect();
                    let views_w = if plan.icons { 168.0 } else { 400.0 };
                    if plan.views
                        && toolbar_room(ui, content_right, views_w)
                        && crate::ui::widgets::segmented(ui, "channel-view", &mut current, &items)
                    {
                        set_kind = current;
                        ws.active_view = Some(view_id);
                    }
                    if plan.settings
                        && toolbar_room(ui, content_right, if plan.icons { 40.0 } else { 88.0 })
                    {
                        ui.menu_button(
                            if plan.icons {
                                "⚙"
                            } else {
                                tr("waves.view_settings")
                            },
                            |ui| match shown {
                                Some(ChannelView::Spectrogram) | None
                                    if view.channel_views.contains(&ChannelView::Spectrogram) =>
                                {
                                    let was_auto = spectro_edit.auto_db;
                                    let db_before = (spectro_edit.db_min, spectro_edit.db_max);
                                    ui.checkbox(&mut spectro_edit.auto_db, tr("waves.db_auto"));
                                    if was_auto && !spectro_edit.auto_db {
                                        spectro_edit.db_range_custom = true;
                                    }
                                    ui.add_enabled_ui(!spectro_edit.auto_db, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                egui::DragValue::new(&mut spectro_edit.db_min)
                                                    .range(-40.0..=200.0)
                                                    .suffix(" dB"),
                                            );
                                            ui.add(
                                                egui::DragValue::new(&mut spectro_edit.db_max)
                                                    .range(-40.0..=200.0)
                                                    .suffix(" dB"),
                                            );
                                        });
                                    });
                                    if (spectro_edit.db_min, spectro_edit.db_max) != db_before {
                                        spectro_edit.db_range_custom = true;
                                    }
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::DragValue::new(&mut spectro_edit.fmin)
                                                .range(0.0..=50.0)
                                                .suffix(" Hz"),
                                        );
                                        ui.add(
                                            egui::DragValue::new(&mut spectro_edit.fmax)
                                                .range(0.1..=50.0)
                                                .suffix(" Hz"),
                                        );
                                    });
                                    ui.add(
                                        egui::DragValue::new(&mut spectro_edit.overlap)
                                            .range(0.0..=0.95)
                                            .speed(0.01),
                                    );
                                    ui.checkbox(&mut spectro_edit.log_power, tr("waves.log_power"));
                                    egui::ComboBox::from_id_salt("spectro-cmap")
                                        .selected_text(spectro_edit.colormap.name())
                                        .show_ui(ui, |ui| {
                                            for c in qn_waveview::ColorMap::ALL {
                                                ui.selectable_value(
                                                    &mut spectro_edit.colormap,
                                                    c,
                                                    c.name(),
                                                );
                                            }
                                        });
                                    opts_changed = spectro_edit != view.spectrogram;
                                }
                                Some(ChannelView::Spectra) => {
                                    ui.checkbox(&mut spectra_edit.log_freq, tr("waves.log_freq"));
                                    ui.checkbox(&mut spectra_edit.log_power, tr("waves.log_power"));
                                    opts_changed = spectra_edit != view.spectra;
                                }
                                _ => {
                                    ui.label(if shown.is_none() && !view.channels.is_empty() {
                                        tr("waves.view_mixed")
                                    } else {
                                        tr("waves.view_wave")
                                    });
                                }
                            },
                        );
                    }
                }
                if overflow {
                    // Its own rectangle, to the right of every other group. Placing it in the
                    // flow let a wrapped span share that rectangle. The parent clip must be the
                    // full row before new_child, which inherits that clip.
                    ui.set_clip_rect(row);
                    let slot = egui::Rect::from_min_max(
                        egui::pos2(origin.x + row_w - TOOLBAR_OVERFLOW_W, origin.y),
                        egui::pos2(origin.x + row_w, origin.y + 36.0),
                    );
                    let mut slot_ui = ui.new_child(egui::UiBuilder::new().max_rect(slot).layout(
                        egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(false),
                    ));
                    slot_ui.set_clip_rect(slot);
                    slot_ui
                        .menu_button(tr("waves.overflow"), |ui| {
                            if analyze
                                && !plan.fit
                                && ui.button(tr("event.fit_picks")).clicked()
                                && let Some(window) = fit_window.flatten()
                                && let Some(v) = ws.view_mut(view_id)
                            {
                                v.window = ViewWindow::Fixed(window.not_after(live_end));
                            }
                            if analyze
                                && !plan.title
                                && let Some(title) = &event_title
                            {
                                ui.label(RichText::new(title).small());
                            }
                            if !plan.theo {
                                let mut theo = view.show_theoretical;
                                if ui.checkbox(&mut theo, tr("waves.theoretical")).changed()
                                    && let Some(v) = ws.view_mut(view_id)
                                {
                                    v.show_theoretical = theo;
                                }
                            }
                            if want_hint && !plan.hint {
                                ui.label(tr("waves.analyze_hint"));
                                if ui.button(tr("waves.dismiss_hint")).clicked() {
                                    dismiss_hint = true;
                                }
                            }
                            if analyze && !plan.pick {
                                pick_tool_control(ui, &mut core.ui.pick_tool, "pick-tool-menu");
                            }
                            if !analyze
                                && !plan.analyze
                                && ui.button(tr("waves.analyze_window")).clicked()
                            {
                                want_analyze = true;
                            }
                            if !plan.views && !view.channels.is_empty() {
                                let mut current = shown;
                                let items: Vec<(Option<ChannelView>, String, String)> =
                                    ChannelView::ALL
                                        .into_iter()
                                        .map(|k| {
                                            let label = match k {
                                                ChannelView::Wave => "〰",
                                                ChannelView::Spectra => "Hz",
                                                ChannelView::Spectrogram => "Sg",
                                                ChannelView::ParticleMotion => "Pm",
                                            }
                                            .to_string();
                                            (Some(k), label, tr(k.tip_key()).to_string())
                                        })
                                        .collect();
                                if crate::ui::widgets::segmented(
                                    ui,
                                    "channel-view-menu",
                                    &mut current,
                                    &items,
                                ) {
                                    set_kind = current;
                                    ws.active_view = Some(view_id);
                                }
                            }
                            if !plan.zoom {
                                if ui
                                    .button("−")
                                    .on_hover_text(tr("action.zoom_out"))
                                    .clicked()
                                    && let Some(v) = ws.view_mut(view_id)
                                {
                                    v.zoom(2.0, None, live_end);
                                }
                                ui.label(
                                    RichText::new(crate::timefmt::duration(window.duration()))
                                        .monospace(),
                                );
                                if ui.button("+").on_hover_text(tr("action.zoom_in")).clicked()
                                    && let Some(v) = ws.view_mut(view_id)
                                {
                                    v.zoom(0.5, None, live_end);
                                }
                            }
                            if !plan.filter {
                                let mut f = view.filter;
                                egui::ComboBox::from_id_salt(("filter-menu", view_id))
                                    .selected_text(tr(f.kind.i18n_key()))
                                    .show_ui(ui, |ui| {
                                        for k in FilterKind::ALL {
                                            ui.selectable_value(&mut f.kind, k, tr(k.i18n_key()));
                                        }
                                    });
                                if f != view.filter
                                    && let Some(v) = ws.view_mut(view_id)
                                {
                                    v.filter = f;
                                    filter_changed = true;
                                }
                            }
                        })
                        .response
                        .on_hover_text(tr("waves.overflow"));
                    ui.expand_to_include_rect(slot);
                }
                // The channel count stays in the content area, clear of the overflow slot.
                if toolbar_room(ui, content_right, 80.0) {
                    ui.label(
                        RichText::new(tr_args("waves.channels", &[("n", &view.channels.len())]))
                            .small()
                            .weak(),
                    );
                }
            },
        )
        .response
        .rect;
    core.ui.toolbar_rect = bar;
    if let Some(kind) = set_kind {
        core.state.workspace.active_view = Some(view_id);
        core.apply_channel_view(kind, now);
    }
    if opts_changed {
        if let Some(v) = core.state.workspace.view_mut(view_id) {
            v.spectrogram = spectro_edit;
            v.spectra = spectra_edit;
        }
        core.ui.spectro_dirty.insert(view_id);
    }
    let view = core.state.workspace.view(view_id).cloned().unwrap_or(view);
    if filter_changed {
        core.state.workspace.active_view = Some(view_id);
        let cmd = core.state.cmd_filter_active_view(now);
        core.send(cmd);
        core.ui.filter_requested.insert(view_id, now);
    }
    // Live filtered views: the backend keeps filtering live packets, or the UI refreshes the
    // filtered window every 2 s.
    if view.filter.is_active()
        && view.is_live()
        && !view.channels.is_empty()
        && !core.live_filtering()
    {
        let last = core
            .ui
            .filter_requested
            .get(&view_id)
            .copied()
            .unwrap_or(0.0);
        if now - last > 2.0 && core.state.workspace.active().map(|v| v.id) == Some(view_id) {
            let cmd = core.state.cmd_filter_active_view(now);
            core.send(cmd);
            core.ui.filter_requested.insert(view_id, now);
        }
    }
    let grids: Vec<Option<&SpectrogramGrid>> = view
        .channels
        .iter()
        .enumerate()
        .map(|(i, n)| {
            (view.view_at(i) == ChannelView::Spectrogram)
                .then(|| displayed_spectrogram(&core.state, view_id, n))
                .flatten()
        })
        .collect();
    let hints: Vec<Option<&str>> = view
        .channels
        .iter()
        .enumerate()
        .map(|(i, _)| {
            (view.view_at(i) == ChannelView::Spectrogram && grids[i].is_none())
                .then_some(tr("waves.spectrogram_computing"))
        })
        .collect();
    let focus_pick = core.ui.selected_pick.as_ref().and_then(|(sta, phase)| {
        core.state
            .event
            .picks
            .iter()
            .find(|k| &k.nslc.station_id() == sta && k.phase == *phase)
            .map(|k| (k.nslc.clone(), k.time))
    });
    let sibling_list: Vec<(Nslc, &TraceBuffer)> =
        if view.channel_views.contains(&ChannelView::ParticleMotion) {
            let stations: Vec<_> = view.channels.iter().map(|n| n.station_id()).collect();
            core.state
                .streams
                .channels()
                .into_iter()
                .filter(|n| stations.iter().any(|s| s == &n.station_id()))
                .filter_map(|n| {
                    core.state
                        .streams
                        .display_buffer(&n, window.start, window.end)
                        .map(|b| (n, b))
                })
                .collect()
        } else {
            Vec::new()
        };
    let dark = ui.visuals().dark_mode;
    let style = core
        .ui
        .wave_styles
        .get(&core.config.appearance, &core.config.waveform, dark);
    let filter_tag = view.filter.is_active().then(|| view.filter.short_label());
    let picks = channel_picks(&view.channels, &core.state.event.picks);
    let arrivals = if view.show_theoretical {
        channel_arrivals(
            &view.channels,
            &core.state.theoretical,
            &core.state.event.picks,
            &core.config.waveform,
        )
    } else {
        Vec::new()
    };
    let streams = &core.state.streams;
    let mut buffers: Vec<&TraceBuffer> = Vec::with_capacity(view.channels.len());
    let mut filtered = Vec::with_capacity(view.channels.len());
    for nslc in &view.channels {
        match core.state.filtered.get(nslc) {
            Some(f) if view.filter.is_active() && f.filter == view.filter => {
                buffers.push(&f.buffer);
                filtered.push(true);
            }
            _ => {
                buffers.push(
                    streams
                        .display_buffer(nslc, window.start, window.end)
                        .unwrap_or(&EMPTY_BUFFER),
                );
                filtered.push(false);
            }
        }
    }
    let labels: Vec<String> = view.channels.iter().map(channel_label).collect();
    let colors: Vec<Option<Color32>> = match core.config.waveform.trace_colors {
        crate::config::TraceColors::Component => {
            let neutral = style.trace_color(0);
            view.channels
                .iter()
                .map(|n| crate::ui::wavestyle::component_color(&n.cha, neutral, dark))
                .collect()
        }
        _ => vec![None; view.channels.len()],
    };
    let latency: Vec<Option<f64>> = view
        .channels
        .iter()
        .map(|n| {
            streams
                .is_live(n, now)
                .then(|| streams.latency(n, now))
                .flatten()
        })
        .collect();
    let pick_bindings = core.keys.pick_bindings();
    let loading_label = tr("waves.archive_loading");
    let empty_label = tr("waves.archive_empty");
    let archive_notes: Vec<Vec<RowNote>> = view
        .channels
        .iter()
        .map(|n| {
            let (loading, empty) = core.wave_archive_marks(n, &window);
            let mut notes = Vec::new();
            for w in loading {
                notes.push(RowNote {
                    start: w.start,
                    end: w.end,
                    label: loading_label,
                    hatch: true,
                });
            }
            for w in empty {
                notes.push(RowNote {
                    start: w.start,
                    end: w.end,
                    label: empty_label,
                    hatch: false,
                });
            }
            notes
        })
        .collect();
    let input = WaveViewInput {
        view_id,
        channels: &view.channels,
        labels: &labels,
        colors: &colors,
        buffers: &buffers,
        filtered: &filtered,
        latency: &latency,
        filter_tag: filter_tag.as_deref(),
        picks: &picks,
        arrivals: &arrivals,
        window,
        live: view.is_live(),
        streaming: streams.is_streaming(now),
        style,
        wave_cfg: &core.config.waveform,
        scale: crate::ui::wavestyle::amplitude_scale(&core.config.waveform),
        tz: core.config.general.time_zone,
        display_tz: crate::ui::wavestyle::display_tz(core.config.general.time_zone, now),
        selected: core.state.workspace.selected.as_ref(),
        kinds: &view.channel_views,
        grids: &grids,
        hints: &hints,
        spectro: &view.spectrogram,
        spectra: &view.spectra,
        siblings: &sibling_list,
        focus_pick,
        linked_cursor: core.ui.linked_cursor.map(|t| t.min(now)),
        pick_bindings: &pick_bindings,
        typing: ui.ctx().egui_wants_keyboard_input(),
        accent: crate::theme::accent(&core.config.appearance),
        now,
        tool_note: match core.ui.pick_tool {
            crate::ui::PickTool::P => "P",
            crate::ui::PickTool::S => "S",
            crate::ui::PickTool::Cursor => "",
        },
        notes: &archive_notes,
    };
    let out = core.ui.wave_renderer.show(ui, &input);
    apply_output(core, view_id, &view.channels, &picks, out, live_end, now);
    if dismiss_hint {
        core.config.general.analyze_hint_dismissed = true;
        core.config_changed();
    }
    if want_analyze {
        crate::ui::clean::analyze_visible(core, view_id, now);
    }
    // After this frame's pan, zoom, and selection, so a new target is what gets requested.
    if let Some(view) = core.state.workspace.view(view_id).cloned() {
        refresh_spectrogram(core, &view, now);
    }
}

/// Applies what the user did in a view: window, selection, reordering, drops, context
/// actions, and picking actions (as undoable edits).
pub fn apply_output(
    core: &mut Core,
    view_id: ViewId,
    channels: &[Nslc],
    picks: &[Vec<Pick>],
    out: WaveViewOutput,
    live_end: Epoch,
    now: Epoch,
) {
    if let Some((nslc, t)) = out.hover.clone() {
        core.ui.hover = Some((nslc, t.min(now)));
        core.ui.hover_view = Some(view_id);
    }
    if let Some(t) = out.cursor_time {
        core.ui.cursor_time = Some(t.min(now));
    }
    if let Some(c) = out.clicked_channel.clone() {
        core.state.workspace.selected = Some(c);
        core.state.workspace.active_view = Some(view_id);
    }
    if let (Some(nslc), Some(t)) = (out.clicked_channel.clone(), out.clicked_time) {
        let phase = match core.ui.pick_tool {
            crate::ui::PickTool::P => Some(Phase::P),
            crate::ui::PickTool::S => Some(Phase::S),
            crate::ui::PickTool::Cursor => None,
        };
        if let Some(phase) = phase {
            let settings = core.pick_settings();
            let pick = crate::state::picking::manual_pick(
                &nslc,
                phase,
                t.min(now),
                &settings,
                &core.state.event,
            );
            core.state
                .edit(crate::state::picking::PickEdit::Upsert(pick));
        }
    }
    if let Some(sel) = out.selection.clone() {
        core.ui.wave_selection.insert(view_id, sel);
    }
    if let Some(w) = out.analyze {
        crate::ui::clean::analyze_range(core, view_id, w, now);
    }
    if let Some(v) = core.state.workspace.view_mut(view_id) {
        if let Some(w) = out.window {
            v.window = match w {
                ViewWindow::Live { span_s } => ViewWindow::Live { span_s },
                ViewWindow::Fixed(tw) => ViewWindow::Fixed(tw.not_after(now)),
            };
        }
        if let Some((factor, about)) = out.zoom {
            v.zoom(factor, Some(about), live_end);
        }
        if let Some(dt) = out.pan_s {
            v.pan(dt, live_end);
        }
        if let Some((from, to)) = out.reorder
            && from < v.channels.len()
        {
            v.reorder(from, to.min(v.channels.len().saturating_sub(1)));
        }
    }
    if let Some(n) = out.activated_channel {
        core.state.workspace.helicorder = Some(n);
        core.dock_requests
            .push(crate::app::DockRequest::Focus(crate::ui::Pane::Helicorder));
    }
    if !out.picks.is_empty() {
        core.state.workspace.active_view = Some(view_id);
        let settings = core.pick_settings();
        for action in &out.picks {
            let o = edits_for_action(action, channels, picks, &core.state.event, &settings);
            for e in o.edits {
                core.state.edit(e);
            }
            if let Some(sel) = o.select {
                core.ui.selected_pick = sel;
            }
        }
    }
    if !out.dropped.is_empty() {
        core.state.workspace.active_view = Some(view_id);
        core.open_channels(out.dropped, now);
    }
    match out.context {
        Some(WaveContextAction::Analyze) => {
            if let Some(w) = core
                .state
                .workspace
                .view(view_id)
                .map(|v| v.resolve(live_end))
            {
                crate::ui::clean::analyze_range(core, view_id, w, now);
            }
        }
        Some(WaveContextAction::Pick(phase, nslc, t)) => {
            core.ui.hover = Some((nslc, t));
            let a = if phase == Phase::P {
                crate::actions::Action::PickP
            } else {
                crate::actions::Action::PickS
            };
            core.push_action(a);
        }
        Some(WaveContextAction::Remove(n)) => {
            if let Some(v) = core.state.workspace.view_mut(view_id) {
                v.remove_channel(&n);
            }
        }
        Some(WaveContextAction::Helicorder(n)) => {
            core.state.workspace.helicorder = Some(n);
            core.dock_requests
                .push(crate::app::DockRequest::Focus(crate::ui::Pane::Helicorder));
        }
        Some(WaveContextAction::Move(n, d)) => {
            if let Some(v) = core.state.workspace.view_mut(view_id) {
                v.move_channel(&n, d);
            }
        }
        Some(WaveContextAction::Spectrogram(n)) => {
            core.state.workspace.selected = Some(n.clone());
            core.state.workspace.active_view = Some(view_id);
            core.ui.wave_selection.insert(view_id, vec![n]);
            core.apply_channel_view(ChannelView::Spectrogram, now);
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;
    use qn_waveview::PickTarget;

    fn tr_(start: f64, data: Vec<f32>) -> Trace {
        Trace::new(Nslc::new("TW", "A", "", "HHZ"), start, 10.0, data)
    }

    #[test]
    fn spectrum_of_a_sine_peaks_at_its_frequency_and_is_cached() {
        let nslc = Nslc::new("TW", "A", "", "HHZ");
        let fs = 40.0;
        let tone = 5.0;
        let n = 400;
        let data: Vec<f32> = (0..n)
            .map(|i| (2.0 * std::f64::consts::PI * tone * i as f64 / fs).sin() as f32)
            .collect();
        let mut buffer = TraceBuffer::new(None);
        buffer.insert(Trace::new(nslc.clone(), 0.0, fs, data));
        let window = TimeWindow::new(0.0, n as f64 / fs);
        let opts = SpectraOptions::default();
        let mut cache = HashMap::new();
        let entry =
            spectrum_entry(&mut cache, &nslc, &buffer, window, false, &opts).expect("spectrum");
        assert!(entry.log_freq && entry.log_power);
        let peak = entry
            .amps
            .iter()
            .enumerate()
            .skip(1)
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        assert!(
            (entry.freqs[peak] - tone).abs() < 0.2,
            "peak at {} Hz",
            entry.freqs[peak]
        );
        let freqs = entry.freqs.clone();
        let again = spectrum_entry(&mut cache, &nslc, &buffer, window, false, &opts).unwrap();
        assert_eq!(again.freqs, freqs);
    }

    #[test]
    fn time_and_x_are_inverse() {
        let w = TimeWindow::new(100.0, 160.0);
        assert_eq!(time_to_x(100.0, &w, 10.0, 600.0), 10.0);
        assert_eq!(time_to_x(160.0, &w, 10.0, 600.0), 610.0);
        assert!((x_to_time(310.0, &w, 10.0, 600.0) - 130.0).abs() < 1e-9);
    }

    #[test]
    fn minmax_decimation() {
        // 10 Hz, 10 s of a ramp 0..99; 5 columns of 2 s → each column holds 20 samples.
        let t = tr_(0.0, (0..100).map(|i| i as f32).collect());
        let w = TimeWindow::new(0.0, 10.0);
        let cols = minmax_columns(&[&t], &w, 5, 0.0);
        assert_eq!(cols[0], Some((0.0, 19.0)));
        assert_eq!(cols[4], Some((80.0, 99.0)));
        // Offsets are subtracted; gaps give None.
        let cols = minmax_columns(&[&t], &TimeWindow::new(5.0, 25.0), 4, 50.0);
        assert_eq!(cols[0], Some((0.0, 49.0)));
        assert_eq!(cols[2], None);
        assert_eq!(cols[3], None);
        assert!(minmax_columns(&[&t], &w, 0, 0.0).is_empty());
        // NaN (gap) samples are skipped.
        let g = tr_(0.0, vec![1.0, f32::NAN, 3.0]);
        assert_eq!(
            minmax_columns(&[&g], &TimeWindow::new(0.0, 0.3), 1, 0.0)[0],
            Some((1.0, 3.0))
        );
    }

    #[test]
    fn anchored_columns_keep_their_values_as_the_window_scrolls() {
        let rate = 20.0;
        let data: Vec<f32> = (0..20 * 180)
            .map(|i| (i as f32 * 0.2).sin() * 500.0)
            .collect();
        let trace = Trace::new(Nslc::new("TW", "NACB", "", "BHZ"), 0.0, rate, data);
        let width = 400.0_f32;
        let span = 30.0;
        let mut t0 = 20.0;
        let mut prev_dt = None;
        let mut prev: Vec<(f64, f32, f32)> = Vec::new();
        let mut max_diff = 0.0_f32;
        let mut legacy_diff = 0.0_f32;
        let mut legacy_prev: Vec<(f64, f32, f32)> = Vec::new();
        for frame in 0..120 {
            let window = TimeWindow::new(t0, t0 + span);
            let env = anchored_columns(&[&trace], &window, width, prev_dt, 0.0);
            assert!(env.cols.iter().any(|c| c.is_some()), "blank frame {frame}");
            let grid = ColumnGrid::new(env.dt);
            let k0 = grid.column_of(window.start);
            let now: Vec<(f64, f32, f32)> = env
                .cols
                .iter()
                .enumerate()
                .filter_map(|(i, c)| {
                    let t = grid.start(k0 + i as i64) + 0.5 * env.dt;
                    c.map(|(lo, hi)| (t, lo, hi))
                })
                .collect();
            // The old basic renderer: one column per pixel, locked to the window edge.
            let legacy_dt = span / width as f64;
            let mut legacy = Vec::new();
            let mut col: Option<(f32, f32)> = None;
            let mut col_i = -1isize;
            for (i, v) in trace.data.iter().enumerate() {
                let t = trace.time_at(i);
                if t < window.start || t > window.end {
                    continue;
                }
                let c = ((t - window.start) / legacy_dt).floor() as isize;
                if c != col_i {
                    if let Some((lo, hi)) = col {
                        legacy.push((window.start + (col_i as f64 + 0.5) * legacy_dt, lo, hi));
                    }
                    col = Some((*v, *v));
                    col_i = c;
                } else if let Some((lo, hi)) = col.as_mut() {
                    *lo = lo.min(*v);
                    *hi = hi.max(*v);
                }
            }
            if let Some((lo, hi)) = col {
                legacy.push((window.start + (col_i as f64 + 0.5) * legacy_dt, lo, hi));
            }
            if frame > 0 {
                for (t, lo, hi) in &now {
                    if *t < t0 + env.dt * 2.0 || *t > t0 + span - env.dt * 2.0 {
                        continue;
                    }
                    if let Some((pt, plo, phi)) = prev
                        .iter()
                        .min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs()))
                        && (pt - t).abs() < env.dt * 0.51
                    {
                        max_diff = max_diff.max((lo - plo).abs()).max((hi - phi).abs());
                    }
                }
                for (t, lo, hi) in &legacy {
                    if *t < t0 + legacy_dt * 2.0 || *t > t0 + span - legacy_dt * 2.0 {
                        continue;
                    }
                    if let Some((pt, plo, phi)) = legacy_prev
                        .iter()
                        .min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs()))
                        && (pt - t).abs() < legacy_dt * 0.51
                    {
                        legacy_diff = legacy_diff.max((lo - plo).abs()).max((hi - phi).abs());
                    }
                }
            }
            prev = now;
            legacy_prev = legacy;
            prev_dt = Some(env.dt);
            t0 += 1.0 / 60.0;
        }
        // Half a 90 px band over a ±500 trace: counts → pixels.
        let to_px = |counts: f32| counts / 500.0 * 45.0;
        eprintln!(
            "basic frame-diff: window-locked bins {:.2} px, anchored columns {:.2} px",
            to_px(legacy_diff),
            to_px(max_diff)
        );
        assert!(
            max_diff <= 1e-3,
            "anchored columns moved by {max_diff} counts"
        );
        assert!(
            legacy_diff > 1.0,
            "legacy bins should still shimmer ({legacy_diff} counts)"
        );
    }

    #[test]
    fn toolbar_plan_never_exceeds_the_row() {
        for rest in [240.0, 360.0, 520.0, 640.0, 800.0, 1050.0, 1400.0] {
            for (analyze, channels, hint) in [
                (false, true, true),
                (true, true, false),
                (true, false, false),
                (false, false, false),
            ] {
                let plan = plan_toolbar_rest(rest, analyze, channels, hint);
                let extra = if plan.overflows(analyze, channels, hint) {
                    TOOLBAR_OVERFLOW_W
                } else {
                    0.0
                };
                assert!(
                    plan.width() + extra <= rest + 0.5,
                    "rest {rest} analyze {analyze} {plan:?} width {} + {extra}",
                    plan.width()
                );
            }
        }
        let narrow = plan_toolbar_rest(520.0, true, true, false);
        assert!(
            narrow.zoom && narrow.pick,
            "zoom and the pick tool stay on a 520 px row: {narrow:?}"
        );
        let wide = plan_toolbar_rest(1050.0, false, true, true);
        assert!(
            wide.analyze && wide.hint,
            "the analyze button and its hint stay on a wide monitor row: {wide:?}"
        );
    }

    #[test]
    fn mean_over_window() {
        let t = tr_(0.0, vec![1.0, 1.0, 3.0, 3.0]);
        assert_eq!(visible_mean(&[&t], &TimeWindow::new(0.0, 1.0)), 2.0);
        assert_eq!(visible_mean(&[&t], &TimeWindow::new(0.2, 1.0)), 3.0);
        assert_eq!(visible_mean(&[], &TimeWindow::new(0.0, 1.0)), 0.0);
    }

    #[test]
    fn ticks() {
        let w = TimeWindow::new(1001.0, 1060.0);
        assert_eq!(
            tick_times(&w, 10.0),
            vec![1010.0, 1020.0, 1030.0, 1040.0, 1050.0, 1060.0]
        );
        assert!(tick_times(&w, 0.0).is_empty());
        assert_eq!(tick_format(0.5), "%H:%M:%S%.3f");
        assert_eq!(tick_format(10.0), "%H:%M:%S");
        assert_eq!(tick_format(600.0), "%H:%M");
        let now = 1_000.0;
        let live = TimeWindow::ending_at(now, 120.0);
        let ticks = tick_times(&live, 10.0);
        assert!(ticks.iter().all(|t| *t <= now + 1e-6));
    }

    #[test]
    fn future_samples_are_not_drawn_past_now() {
        let now = 1_000.0;
        let window = TimeWindow::ending_at(now, 10.0);
        // 1 Hz from now-2 through now+5. The sample at now+5 must not land in a column.
        let data: Vec<f32> = (0..8).map(|i| (i + 1) as f32).collect();
        let trace = Trace::new(Nslc::new("TW", "A", "", "HHZ"), now - 2.0, 1.0, data);
        let cols = minmax_columns(&[&trace], &window, 10, 0.0);
        assert!(
            cols.iter().flatten().all(|(_, hi)| *hi <= 3.0),
            "samples after now stay out of the columns: {cols:?}"
        );
        let x = time_to_x(now + 5.0, &window, 0.0, 100.0);
        assert!(x > 100.0, "a future time maps past the right edge");
        let edge = time_to_x(now, &window, 0.0, 100.0);
        assert!((edge - 100.0).abs() < 1e-3);
    }

    #[test]
    fn labels_and_colours() {
        let mut p = Pick::manual(Nslc::new("TW", "A", "", "HHZ"), Phase::P, 0.0);
        p.polarity = qn_core::Polarity::Up;
        p.weight = 1;
        assert_eq!(pick_label(&p), "P↑1");
        assert_eq!(colormap(0.0), Color32::from_rgb(68, 1, 84));
        assert_eq!(colormap(1.0), Color32::from_rgb(253, 231, 37));
        assert_eq!(colormap(f32::NAN), colormap(0.0));
        assert_ne!(colormap(0.5), colormap(0.6));
    }

    #[test]
    fn arrivals_per_channel_and_db_range() {
        let chans = [
            Nslc::new("TW", "A", "", "HHZ"),
            Nslc::new("TW", "B", "", "HHZ"),
        ];
        let arr = vec![TheoreticalArrival {
            station: chans[1].station_id(),
            phase: Phase::S,
            time: 5.0,
        }];
        let cfg = WaveStyleConfig::default();
        let a = channel_arrivals(&chans, &arr, &[], &cfg);
        assert!(a[0].is_empty());
        assert_eq!(a[1][0].label, "S*");
        let on_pick = Pick::manual(chans[1].clone(), Phase::S, 5.2);
        let hidden = channel_arrivals(&chans, &arr, &[on_pick], &cfg);
        assert!(
            hidden[1][0].label.is_empty(),
            "a prediction on a pick draws no second letter"
        );
        assert_eq!(channel_label(&chans[0]), "A HHZ");
        assert_eq!(
            channel_label(&Nslc::new("TW", "TATO", "00", "BHZ")),
            "TATO 00 BHZ",
            "metadata from the paired archive is not written on the label"
        );
        assert_eq!(a[1][0].color, Some(cfg.theoretical_s.to_color32()));
        let db: Vec<f32> = (0..1000).map(|i| i as f32 / 10.0).collect();
        let (lo, hi) = auto_db_range(&db).unwrap();
        assert!(lo > 1.0 && lo < 3.0 && hi > 98.0, "{lo} {hi}");
        assert_eq!(auto_db_range(&[f32::NAN, -300.0]), None);
        assert_eq!(auto_db_range(&[5.0, 5.0]), Some((4.5, 5.5)));
        assert_eq!(smooth_db_range(None, (20.0, 80.0)), (20.0, 80.0));
        let eased = smooth_db_range(Some((20.0, 120.0)), (40.0, 80.0));
        assert!(eased.0 > 20.0 && eased.0 < 40.0 && eased.1 < 120.0 && eased.1 > 80.0);
        assert_eq!(
            smooth_db_range(Some((39.97, 80.03)), (40.0, 80.0)),
            (40.0, 80.0)
        );
        assert_ne!(
            channel_key(&chans[0], None),
            channel_key(&chans[0], Some("BP 1–10 Hz"))
        );
    }

    struct Fixture {
        channels: Vec<Nslc>,
        labels: Vec<String>,
        buffers: [&'static TraceBuffer; 1],
        picks: Vec<Vec<Pick>>,
        cfg: WaveStyleConfig,
        bindings: PickBindings,
        spectro: SpectrogramOptions,
        spectra: SpectraOptions,
    }

    impl Fixture {
        fn new() -> Self {
            let z = Nslc::new("TW", "A", "", "HHZ");
            let mut buffer = TraceBuffer::new(None);
            buffer.insert(tr_(0.0, (0..600).map(|i| (i as f32 * 0.3).sin()).collect()));
            Self {
                labels: vec![z.to_string()],
                picks: vec![vec![Pick::manual(z.clone(), Phase::P, 30.0)]],
                channels: vec![z],
                buffers: [Box::leak(Box::new(buffer))],
                cfg: WaveStyleConfig::default(),
                bindings: crate::keybindings::KeyBindings::default().pick_bindings(),
                spectro: SpectrogramOptions::default(),
                spectra: SpectraOptions::default(),
            }
        }

        fn input(&self) -> WaveViewInput<'_> {
            WaveViewInput {
                view_id: 1,
                channels: &self.channels,
                labels: &self.labels,
                colors: &[None],
                buffers: &self.buffers,
                filtered: &[false],
                latency: &[Some(2.0)],
                filter_tag: None,
                picks: &self.picks,
                arrivals: &[],
                window: TimeWindow::new(0.0, 60.0),
                live: false,
                streaming: false,
                style: Arc::new(WaveStyle::dark()),
                wave_cfg: &self.cfg,
                scale: AmplitudeScale::AutoView,
                tz: TimeZoneChoice::Utc,
                display_tz: DisplayTz::UTC,
                selected: None,
                kinds: &[],
                grids: &[],
                hints: &[],
                spectro: &self.spectro,
                spectra: &self.spectra,
                siblings: &[],
                focus_pick: None,
                linked_cursor: None,
                pick_bindings: &self.bindings,
                typing: false,
                accent: Color32::RED,
                now: 60.0,
                tool_note: "",
                notes: &[],
            }
        }
    }

    /// Drives a renderer headlessly: hover the middle of the plot, press keys, collect output.
    fn drive(r: &mut dyn WaveRenderer, keys: &[egui::Key]) -> Vec<WaveViewOutput> {
        let f = Fixture::new();
        let outs = std::cell::RefCell::new(Vec::new());
        let mut harness = egui_kittest::Harness::builder()
            .with_size(Vec2::new(800.0, 300.0))
            .build_ui(|ui| {
                outs.borrow_mut().push(r.show(ui, &f.input()));
            });
        harness.hover_at(Pos2::new(450.0, 100.0));
        harness.run();
        for k in keys {
            harness.key_press(*k);
            harness.run();
        }
        drop(harness);
        outs.into_inner()
    }

    #[test]
    fn painter_renderer_reports_hover_and_picks_with_the_shared_controller() {
        let mut r = PainterWaveRenderer::default();
        let outs = drive(&mut r, &[egui::Key::S, egui::Key::D]);
        let t = outs.iter().rev().find_map(|o| o.hover.clone()).unwrap().1;
        assert!(t > 20.0 && t < 40.0, "{t}");
        let actions: Vec<PickAction> = outs.into_iter().flat_map(|o| o.picks).collect();
        assert!(
            actions.iter().any(|a| matches!(
                a,
                PickAction::Place {
                    channel: 0,
                    phase: Phase::S,
                    ..
                }
            )),
            "{actions:?}"
        );
    }

    #[test]
    fn stack_renderer_reports_hover_cursor_and_picks() {
        let mut r = StackWaveRenderer::new(RenderBackend::Cpu);
        assert_eq!(r.backend(), RenderBackend::Cpu);
        let outs = drive(&mut r, &[egui::Key::P]);
        let last = outs.iter().rev().find(|o| o.hover.is_some()).unwrap();
        let (n, t) = last.hover.clone().unwrap();
        assert_eq!(n, Nslc::new("TW", "A", "", "HHZ"));
        assert!(t > 0.0 && t < 60.0, "{t}");
        assert!(last.cursor_time.is_some());
        let actions: Vec<PickAction> = outs.into_iter().flat_map(|o| o.picks).collect();
        // A P key with a P already on the channel places a new P (the app upserts it).
        assert!(
            actions.iter().any(|a| matches!(
                a,
                PickAction::Place {
                    channel: 0,
                    phase: Phase::P,
                    ..
                }
            )),
            "{actions:?}"
        );
    }

    #[test]
    fn typing_hides_picking_keys() {
        let f = Fixture::new();
        let mut r = StackWaveRenderer::new(RenderBackend::Cpu);
        let picks = std::cell::RefCell::new(Vec::new());
        let mut harness = egui_kittest::Harness::builder()
            .with_size(Vec2::new(800.0, 300.0))
            .build_ui(|ui| {
                let mut input = f.input();
                input.typing = true;
                picks.borrow_mut().extend(r.show(ui, &input).picks);
            });
        harness.hover_at(Pos2::new(450.0, 100.0));
        harness.run();
        harness.key_press(egui::Key::P);
        harness.run();
        drop(harness);
        assert!(picks.into_inner().is_empty());
    }

    #[test]
    fn pick_targets_map_to_station_picks() {
        let f = Fixture::new();
        let ev = qn_core::Event {
            picks: f.picks[0].clone(),
            ..Default::default()
        };
        let o = edits_for_action(
            &PickAction::Delete {
                target: PickTarget {
                    channel: 0,
                    index: 0,
                },
            },
            &f.channels,
            &f.picks,
            &ev,
            &Default::default(),
        );
        assert_eq!(o.edits.len(), 1);
    }

    fn sta(name: &str) -> Nslc {
        Nslc::new("TW", name, "", "HHZ")
    }

    struct Ask<'a> {
        now: f64,
        live: bool,
        selected: Option<&'a Nslc>,
        grid: Option<SpectroGridRef<'a>>,
        pending: Option<SpectroInFlight>,
        last_request_at: Option<f64>,
        window: TimeWindow,
        mismatch: Option<SpectroMismatch>,
    }

    impl<'a> Ask<'a> {
        fn at(selected: Option<&'a Nslc>, window: TimeWindow) -> Self {
            Self {
                now: 1_000.0,
                live: false,
                selected,
                grid: None,
                pending: None,
                last_request_at: None,
                window,
                mismatch: None,
            }
        }

        fn decide(&self) -> SpectroDecision {
            spectrogram_refresh(&SpectroQuery {
                now: self.now,
                live: self.live,
                selected: self.selected,
                grid: self.grid,
                pending: self.pending,
                last_request_at: self.last_request_at,
                window: self.window,
                mismatch: self.mismatch.as_ref(),
            })
        }
    }

    fn covered<'a>(n: &'a Nslc, t0: f64, t1: f64) -> SpectroGridRef<'a> {
        SpectroGridRef {
            nslc: n,
            t0,
            t1,
            window_len: t1 - t0,
        }
    }

    #[test]
    fn live_refresh_fires_on_a_two_second_cadence() {
        let n = sta("HWA");
        let window = TimeWindow::new(880.0, 1_000.0);
        let grid = covered(&n, 880.0, 1_000.0);
        let mut ask = Ask::at(Some(&n), window);
        ask.live = true;
        ask.grid = Some(grid);
        ask.last_request_at = Some(1_000.0);
        ask.now = 1_001.9;
        assert!(ask.decide().request.is_none(), "not yet two seconds");
        ask.now = 1_002.0;
        let d = ask.decide();
        assert_eq!(d.request, Some(window));
        assert!(d.mismatch.is_none());
        // A grid that already matches, but was never requested, is due immediately.
        ask.last_request_at = None;
        ask.now = 1_000.0;
        assert_eq!(ask.decide().request, Some(window));
    }

    #[test]
    fn in_flight_spectrogram_blocks_until_it_times_out() {
        let n = sta("HWA");
        let window = TimeWindow::new(880.0, 1_000.0);
        let mut ask = Ask::at(Some(&n), window);
        ask.live = true;
        ask.grid = Some(covered(&n, 880.0, 1_000.0));
        ask.last_request_at = Some(0.0);
        ask.pending = Some(SpectroInFlight {
            id: 7,
            sent_at: 0.0,
        });
        ask.now = SPECTROGRAM_TIMEOUT_S - 0.01;
        assert!(
            ask.decide().request.is_none(),
            "still in flight, even though the cadence elapsed"
        );
        ask.now = SPECTROGRAM_TIMEOUT_S;
        assert_eq!(
            ask.decide().request,
            Some(window),
            "a request older than the timeout no longer blocks"
        );
        // A lost request also lets a debounced channel change through.
        let other = sta("TTN");
        ask.selected = Some(&other);
        ask.now = 0.0;
        ask.pending = Some(SpectroInFlight {
            id: 7,
            sent_at: 0.0,
        });
        let armed = ask.decide();
        assert!(armed.request.is_none());
        ask.mismatch = armed.mismatch;
        ask.now = SPECTROGRAM_TIMEOUT_S;
        assert_eq!(ask.decide().request, Some(window));
    }

    #[test]
    fn channel_change_is_debounced_and_a_new_target_restarts_it() {
        let hwa = sta("HWA");
        let ttn = sta("TTN");
        let window = TimeWindow::new(0.0, 120.0);
        let mut ask = Ask::at(Some(&ttn), window);
        ask.live = true;
        ask.grid = Some(covered(&hwa, 0.0, 120.0));
        ask.last_request_at = Some(-10.0); // cadence would be due, but the target just changed
        ask.now = 0.0;
        let armed = ask.decide();
        assert!(armed.request.is_none());
        let since = armed.mismatch.as_ref().unwrap().since;
        assert_eq!(since, 0.0);
        ask.mismatch = armed.mismatch;
        ask.now = SPECTROGRAM_DEBOUNCE_S - 0.01;
        assert!(ask.decide().request.is_none());
        ask.now = SPECTROGRAM_DEBOUNCE_S;
        let fired = ask.decide();
        assert_eq!(fired.request, Some(window));
        assert!(fired.mismatch.is_none());

        // Panning a static view moves the target, so the wait starts over.
        let mut ask = Ask::at(Some(&hwa), TimeWindow::new(0.0, 50.0));
        ask.grid = Some(covered(&hwa, 10.0, 70.0)); // visible window starts before the grid
        ask.now = 0.0;
        let armed = ask.decide();
        assert!(armed.request.is_none());
        ask.mismatch = armed.mismatch;
        ask.window = TimeWindow::new(5.0, 55.0);
        ask.now = SPECTROGRAM_DEBOUNCE_S;
        let restarted = ask.decide();
        assert!(
            restarted.request.is_none(),
            "the new window restarts the debounce"
        );
        assert_eq!(restarted.mismatch.as_ref().unwrap().since, ask.now);
        ask.mismatch = restarted.mismatch;
        ask.now += SPECTROGRAM_DEBOUNCE_S + 1e-6;
        assert_eq!(ask.decide().request, Some(ask.window));
    }

    #[test]
    fn static_coverage_loss_is_debounced() {
        let n = sta("HWA");
        let mut ask = Ask::at(Some(&n), TimeWindow::new(0.0, 60.0));
        ask.grid = Some(covered(&n, 0.0, 60.0));
        ask.last_request_at = Some(0.0);
        ask.now = 100.0;
        assert!(
            ask.decide().request.is_none(),
            "a static view does not refresh on the live cadence"
        );
        ask.window = TimeWindow::new(10.0, 70.0); // ends past the grid
        ask.now = 100.0;
        let armed = ask.decide();
        assert!(armed.request.is_none());
        ask.mismatch = armed.mismatch;
        ask.now = 100.0 + SPECTROGRAM_DEBOUNCE_S + 1e-6;
        assert_eq!(ask.decide().request, Some(TimeWindow::new(10.0, 70.0)));
        // Still inside: no request.
        ask.window = TimeWindow::new(5.0, 55.0);
        ask.mismatch = None;
        ask.now = 200.0;
        assert!(ask.decide().request.is_none());
    }

    #[test]
    fn zoom_beyond_two_times_recomputes_exact_two_times_does_not() {
        let n = sta("HWA");
        // Coverage is wider than the length the grid was computed at, so zoom is the only trigger.
        let grid = SpectroGridRef {
            nslc: &n,
            t0: -500.0,
            t1: 500.0,
            window_len: 100.0,
        };
        let mut ask = Ask::at(Some(&n), TimeWindow::new(0.0, 100.0));
        ask.grid = Some(grid);
        ask.now = 50.0;
        assert!(ask.decide().request.is_none());
        for (start, end) in [(0.0, 200.0), (25.0, 75.0)] {
            ask.window = TimeWindow::new(start, end); // exactly 2× and ½
            assert!(
                ask.decide().request.is_none(),
                "exactly 2× ({start}..{end}) stays"
            );
        }
        ask.window = TimeWindow::new(0.0, 201.0);
        let out = ask.decide();
        assert!(out.request.is_none());
        ask.mismatch = out.mismatch;
        ask.now += SPECTROGRAM_DEBOUNCE_S + 1e-6;
        assert_eq!(ask.decide().request, Some(TimeWindow::new(0.0, 201.0)));

        // Zoom in past 2×, still covered, including on a live view.
        ask.window = TimeWindow::new(30.0, 79.0); // 49 s, just past ½ of 100
        ask.live = true;
        ask.mismatch = None;
        ask.last_request_at = Some(ask.now);
        let out = ask.decide();
        assert!(out.request.is_none());
        ask.mismatch = out.mismatch;
        ask.now += SPECTROGRAM_DEBOUNCE_S + 1e-6;
        assert_eq!(ask.decide().request, Some(ask.window));
    }

    #[test]
    fn live_view_ignores_coverage_and_a_missing_grid_waits() {
        let n = sta("HWA");
        let window = TimeWindow::new(500.0, 620.0);
        let mut ask = Ask::at(Some(&n), window);
        ask.live = true;
        ask.grid = Some(covered(&n, 0.0, 120.0)); // the live axis has moved on
        ask.grid.as_mut().unwrap().window_len = 120.0;
        ask.last_request_at = Some(1_000.0 - 0.5);
        ask.now = 1_000.0;
        assert!(
            ask.decide().request.is_none(),
            "a following view refreshes on the cadence, not because the grid slid"
        );
        // No grid at all: debounce, then one request. No channel: never.
        ask.grid = None;
        ask.last_request_at = None;
        ask.now = 0.0;
        let armed = ask.decide();
        assert!(armed.request.is_none());
        ask.mismatch = armed.mismatch;
        ask.now = SPECTROGRAM_DEBOUNCE_S;
        assert_eq!(ask.decide().request, Some(window));
        ask.selected = None;
        ask.mismatch = None;
        ask.pending = Some(SpectroInFlight {
            id: 1,
            sent_at: 0.0,
        });
        assert!(ask.decide().request.is_none());
        assert!(ask.decide().mismatch.is_none());
    }

    #[test]
    fn spectrogram_row_shows_the_hint_then_the_grid() {
        let f = Fixture::new();
        let grid = SpectrogramGrid {
            nslc: f.channels[0].clone(),
            t0: 0.0,
            dt: 1.0,
            f0: 1.0,
            df: 1.0,
            n_time: 4,
            n_freq: 2,
            db: vec![-20.0; 8],
        };
        let hint = "Computing spectrogram…";
        let kinds = [ChannelView::Spectrogram];
        for basic in [true, false] {
            let mut renderer: Box<dyn WaveRenderer> = if basic {
                Box::new(PainterWaveRenderer::default())
            } else {
                Box::new(StackWaveRenderer::new(RenderBackend::Cpu))
            };
            let mut input = f.input();
            input.kinds = &kinds;
            let hints = [Some(hint)];
            let empty: [Option<&SpectrogramGrid>; 1] = [None];
            input.hints = &hints;
            input.grids = &empty;
            {
                let mut harness = egui_kittest::Harness::builder()
                    .with_size(Vec2::new(800.0, 420.0))
                    .with_accessibility_check(false)
                    .build_ui(|ui| {
                        renderer.show(ui, &input);
                    });
                harness.run();
                let rect = harness.get_by_label(hint).rect();
                assert!(rect.height() > 20.0, "hint is the row ({basic}): {rect:?}");
            }
            let grids = [Some(&grid)];
            let no_hint: [Option<&str>; 1] = [None];
            input.grids = &grids;
            input.hints = &no_hint;
            {
                let mut harness = egui_kittest::Harness::builder()
                    .with_size(Vec2::new(800.0, 420.0))
                    .with_accessibility_check(false)
                    .build_ui(|ui| {
                        renderer.show(ui, &input);
                    });
                harness.run();
                let rect = harness.get_by_label_contains("TW.A..HHZ").rect();
                assert!(
                    rect.height() > 20.0,
                    "the spectrogram row stays ({basic}): {rect:?}"
                );
            }
        }
    }
}
