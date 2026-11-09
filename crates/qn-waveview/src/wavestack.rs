//! `WaveStack`: vertically stacked channels on a shared time axis — Swarm's
//! "wave clipboard", modernised — with GPU traces and a picking overlay.
//!
//! The widget owns only view state (time window, gain, selection, follow
//! mode, decimation caches). Everything the user does is reported as
//! [`WaveEvent`]s; the app owns channel order and picks and applies the
//! events itself.
//!
//! | input | effect |
//! |---|---|
//! | wheel | zoom time about the cursor (about the right edge in follow mode) |
//! | Shift/Ctrl/⌘ + wheel | amplitude gain |
//! | horizontal wheel / trackpad swipe, drag | pan (drag leaves follow mode) |
//! | Shift-drag or right-drag | box zoom |
//! | double-click plot | reset to the data extent, gain 1 |
//! | click / Ctrl-click / Shift-click label | select / toggle / range-select |
//! | drag label | reorder ([`WaveEvent::Reorder`]) |
//! | double-click label | [`WaveEvent::ChannelActivated`] |
//! | F | toggle follow-latest · Home: reset · +/−: gain · ←/→: pan |
//! | P, S, U, D, N, 0–4, Del, Esc, drag/Alt-drag marker | picking, see [`crate::picking`] |

use crate::colormap::ColorMap;
use crate::geometry::{BandMapping, SegmentInstance, TraceDraw, push_columns, push_line_runs};
use crate::gpu::{RenderBackend, paint_segments};
use crate::overlay::{
    PickMarker, TheoreticalArrival, contrast_text, draw_arrival, draw_grid, draw_pick,
    draw_time_axis, pill, source_name, tooltip,
};
use crate::picking::{PickAction, PickController, PickInput, PickPointer, PickScene};
use crate::pyramid::{ColumnGrid, EnvelopeCache, MinMaxPyramid, value_at};
use crate::scale::{AmplitudeScale, AmplitudeTransform, ScaleInputs, format_amplitude};
use crate::spectrogram::{FreqScale, SpectrogramGrid, SpectrogramView};
use crate::style::WaveStyle;
use crate::time_axis::{
    TickConfig, TimeTransform, TimeView, ViewLimits, format_duration, format_time, time_ticks,
};
use egui::{
    Align2, Color32, CornerRadius, Event, FontId, IdSalt, Key, Modifiers, MouseWheelUnit,
    PointerButton, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use qn_core::{Epoch, Nslc, Pick, TraceBuffer};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;

/// Stable identity of a displayed channel (survives reordering).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
pub struct ChannelKey(pub u64);

impl ChannelKey {
    /// FNV-1a of `NET.STA.LOC.CHA` — stable across runs.
    pub fn of(nslc: &Nslc) -> Self {
        Self::from_text(&format!(
            "{}.{}.{}.{}",
            nslc.net, nslc.sta, nslc.loc, nslc.cha
        ))
    }

    /// FNV-1a of arbitrary text.
    pub fn from_text(s: &str) -> Self {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in s.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        Self(h)
    }

    /// A derived key, e.g. for the same stream shown twice with different filters.
    pub fn with_tag(self, tag: &str) -> Self {
        let t = Self::from_text(tag).0;
        Self(self.0.rotate_left(17) ^ t)
    }
}

/// Status badges shown under a channel label.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChannelBadges<'a> {
    /// Sample rate, Hz.
    pub rate: Option<f64>,
    /// Data latency (now − newest sample), seconds.
    pub latency: Option<f64>,
    /// Active filter, e.g. `"BP 1–10 Hz"`.
    pub filter: Option<&'a str>,
    /// Units, e.g. `"counts"`.
    pub units: Option<&'a str>,
}

/// One channel to draw this frame.
#[derive(Clone, Copy, Debug)]
pub struct WaveChannel<'a> {
    pub key: ChannelKey,
    /// Label, usually the NSLC (`TW.NACB..HHZ`).
    pub label: &'a str,
    pub buffer: &'a TraceBuffer,
    pub badges: ChannelBadges<'a>,
    /// Trace colour (default: the style palette by index).
    pub color: Option<Color32>,
    /// Overrides [`WaveStack::scale`].
    pub scale: Option<AmplitudeScale>,
    /// Per-channel gain multiplier (× the stack gain).
    pub gain: f32,
    pub invert: bool,
    pub picks: &'a [Pick],
    pub arrivals: &'a [TheoreticalArrival],
    /// Hatch or caption drawn over a hole (a fetch in flight, or a known-empty range).
    pub notes: &'a [RowNote<'a>],
    /// What this row draws. Waveforms are the default.
    pub content: RowContent<'a>,
}

/// A caption drawn on a hole in a wave row.
#[derive(Clone, Copy, Debug)]
pub struct RowNote<'a> {
    /// Inclusive start, seconds.
    pub start: f64,
    /// Exclusive end, seconds.
    pub end: f64,
    /// Shown when the span is wide enough.
    pub label: &'a str,
    /// Diagonal hatch. A known-empty range is the label alone.
    pub hatch: bool,
}

/// Pixel span of `[start, end]` inside a plot that runs from `t0` to `t1`.
/// `None` when the interval misses the plot.
pub fn note_x_span(
    t0: f64,
    t1: f64,
    left: f32,
    width: f32,
    start: f64,
    end: f64,
) -> Option<(f32, f32)> {
    if !t0.is_finite() || !t1.is_finite() || !start.is_finite() || !end.is_finite() {
        return None;
    }
    if t1 <= t0 || width <= 0.0 || end <= start {
        return None;
    }
    let x = |t: f64| left + ((t - t0) / (t1 - t0)) as f32 * width;
    let x0 = x(start).max(left);
    let x1 = x(end).min(left + width);
    (x1 - x0 > 1.0).then_some((x0, x1))
}

/// Spectrogram drawn inside one row, aligned to the stack's time axis.
#[derive(Clone, Copy, Debug)]
pub struct SpectroRow<'a> {
    /// Grid, when one has been computed.
    pub grid: Option<SpectrogramGrid<'a>>,
    /// Shown until [`Self::grid`] arrives.
    pub hint: Option<&'a str>,
    /// Accessibility name of the row.
    pub caption: Option<&'a str>,
    /// Colour scale, dB.
    pub db: (f32, f32),
    /// Displayed frequency range, Hz.
    pub freq: Option<(f64, f64)>,
    /// Colour map.
    pub colormap: ColorMap,
    /// Tooltip reports dB. When false it reports linear power.
    pub log_power: bool,
}

/// What a stack row draws besides its label.
#[derive(Clone, Copy, Debug, Default)]
pub enum RowContent<'a> {
    /// The waveform.
    #[default]
    Wave,
    /// A spectrogram in the band. Picks are drawn on top.
    Spectrogram(SpectroRow<'a>),
    /// The host paints the band. Picks are not drawn.
    Custom,
}

/// Wave rows shade gaps and draw a zero line. Spectrogram rows leave gaps as
/// the band background, so a sample join is not a contrasting stripe.
fn row_draws_trace_decorations(content: &RowContent<'_>) -> bool {
    matches!(content, RowContent::Wave)
}

impl<'a> WaveChannel<'a> {
    /// A channel with default badges, colour and scaling and no picks.
    pub fn new(key: ChannelKey, label: &'a str, buffer: &'a TraceBuffer) -> Self {
        Self {
            key,
            label,
            buffer,
            badges: ChannelBadges {
                rate: buffer.rate(),
                ..Default::default()
            },
            color: None,
            scale: None,
            gain: 1.0,
            invert: false,
            picks: &[],
            arrivals: &[],
            notes: &[],
            content: RowContent::Wave,
        }
    }

    /// A spectra or particle-motion row. The host paints the band.
    pub fn custom(mut self) -> Self {
        self.content = RowContent::Custom;
        self
    }

    /// A spectrogram row.
    pub fn spectrogram(mut self, row: SpectroRow<'a>) -> Self {
        self.content = RowContent::Spectrogram(row);
        self
    }

    pub fn picks(mut self, picks: &'a [Pick]) -> Self {
        self.picks = picks;
        self
    }

    pub fn arrivals(mut self, arrivals: &'a [TheoreticalArrival]) -> Self {
        self.arrivals = arrivals;
        self
    }

    pub fn notes(mut self, notes: &'a [RowNote<'a>]) -> Self {
        self.notes = notes;
        self
    }

    pub fn badges(mut self, badges: ChannelBadges<'a>) -> Self {
        self.badges = badges;
        self
    }

    pub fn color(mut self, color: Color32) -> Self {
        self.color = Some(color);
        self
    }

    pub fn scale(mut self, scale: AmplitudeScale) -> Self {
        self.scale = Some(scale);
        self
    }

    pub fn gain(mut self, gain: f32) -> Self {
        self.gain = gain;
        self
    }

    pub fn invert(mut self, invert: bool) -> Self {
        self.invert = invert;
        self
    }
}

/// Per-frame inputs that are not channel data.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameInput {
    /// Wall-clock time for follow mode (default: the newest sample).
    pub now: Option<Epoch>,
    /// A cursor time from another widget to show as a linked crosshair.
    pub linked_cursor: Option<Epoch>,
}

/// Why the view changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewCause {
    Zoom,
    Pan,
    BoxZoom,
    Reset,
    Keyboard,
}

/// Something the user did.
#[derive(Clone, Debug, PartialEq)]
pub enum WaveEvent {
    /// The time window changed (not reported for follow-mode scrolling).
    ViewChanged {
        view: TimeView,
        cause: ViewCause,
    },
    FollowChanged(bool),
    /// The stack gain changed.
    GainChanged(f32),
    SelectionChanged(Vec<ChannelKey>),
    /// Move channel `from` so it ends up at index `to`.
    Reorder {
        from: usize,
        to: usize,
    },
    ChannelClicked {
        index: usize,
        key: ChannelKey,
        time: Epoch,
        modifiers: Modifiers,
    },
    /// Double-click on a label (e.g. open it in a helicorder).
    ChannelActivated {
        index: usize,
        key: ChannelKey,
    },
    /// A picking action; indices refer to this frame's channel slice.
    Pick {
        key: ChannelKey,
        action: PickAction,
    },
    /// Shift-drag on the time axis: analyze exactly this range.
    AnalyzeRange {
        t0: Epoch,
        t1: Epoch,
    },
}

/// What is under the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaveHover {
    pub channel: usize,
    pub key: ChannelKey,
    pub time: Epoch,
    /// Interpolated raw sample value at `time`.
    pub value: Option<f32>,
}

/// Result of [`WaveStack::show`].
pub struct WaveStackResponse {
    pub response: Response,
    pub events: Vec<WaveEvent>,
    pub hover: Option<WaveHover>,
    /// Time under the pointer, for linking other widgets' cursors.
    pub cursor_time: Option<Epoch>,
    /// Plot area of each band, in the same order as the channels. The host paints
    /// custom rows here.
    pub row_plots: Vec<Rect>,
}

/// Pure layout of the widget.
#[derive(Clone, Debug, PartialEq)]
pub struct StackLayout {
    pub rect: Rect,
    /// Label gutter left of the plot.
    pub labels: Rect,
    /// Trace area.
    pub plot: Rect,
    /// Time axis strip under the plot.
    pub axis: Rect,
    /// One band per channel, top to bottom (scrolled bands may lie outside the plot).
    pub bands: Vec<Rect>,
    /// Height of all bands with their gaps (more than the plot's when the stack scrolls).
    pub content_height: f32,
    /// How far the bands are scrolled up, points.
    pub scroll: f32,
}

impl StackLayout {
    /// Splits `rect` into gutter, plot, axis and `n` bands separated by `gap`.
    pub fn new(rect: Rect, label_width: f32, axis_height: f32, n: usize, gap: f32) -> Self {
        Self::fit(rect, label_width, axis_height, n, gap, 0.0, 0.0)
    }

    /// Like [`Self::new`], but bands are never shorter than `min_band`: when `n` of them do
    /// not fit the plot, they keep that height and are scrolled up by `scroll` (clamped to
    /// the overflow). The rect, the plot and the axis never grow.
    pub fn fit(
        rect: Rect,
        label_width: f32,
        axis_height: f32,
        n: usize,
        gap: f32,
        min_band: f32,
        scroll: f32,
    ) -> Self {
        let mut l = Self::fill(rect, label_width, axis_height, n, gap);
        let band_h = l.bands.first().map_or(0.0, |b| b.height());
        if n == 0 || band_h >= min_band {
            return l;
        }
        let gap = gap.max(0.0);
        let content = n as f32 * min_band + (n - 1) as f32 * gap;
        let scroll = scroll.clamp(0.0, (content - l.plot.height()).max(0.0));
        l.bands = (0..n)
            .map(|i| {
                let top = l.plot.top() - scroll + i as f32 * (min_band + gap);
                Rect::from_min_max(
                    pos2(l.plot.left(), top),
                    pos2(l.plot.right(), top + min_band),
                )
            })
            .collect();
        l.content_height = content;
        l.scroll = scroll;
        l
    }

    /// Whether the bands overflow the plot (the stack scrolls).
    pub fn scrolls(&self) -> bool {
        self.content_height > self.plot.height() + 0.5
    }

    /// Whether band `i` is at least partly inside the plot.
    pub fn band_visible(&self, i: usize) -> bool {
        self.bands
            .get(i)
            .is_some_and(|b| b.bottom() > self.plot.top() && b.top() < self.plot.bottom())
    }

    /// The scroll that brings band `i` fully into view (the current one if it is).
    pub fn scroll_to(&self, i: usize) -> f32 {
        let Some(b) = self.bands.get(i) else {
            return self.scroll;
        };
        let (top, bottom) = (b.top() + self.scroll, b.bottom() + self.scroll);
        let view = self.plot.height();
        let rel_top = top - self.plot.top();
        let rel_bottom = bottom - self.plot.top();
        if rel_top < self.scroll {
            rel_top
        } else if rel_bottom > self.scroll + view {
            rel_bottom - view
        } else {
            self.scroll
        }
    }

    fn fill(rect: Rect, label_width: f32, axis_height: f32, n: usize, gap: f32) -> Self {
        let lw = label_width.clamp(0.0, rect.width() * 0.5);
        let ah = axis_height.clamp(0.0, rect.height() * 0.5);
        let plot = Rect::from_min_max(
            pos2(rect.left() + lw, rect.top()),
            pos2(rect.right(), rect.bottom() - ah),
        );
        let labels = Rect::from_min_max(rect.min, pos2(plot.left(), plot.bottom()));
        let axis = Rect::from_min_max(pos2(plot.left(), plot.bottom()), rect.max);
        let gap = if n > 1 {
            gap.clamp(0.0, plot.height() / n as f32 * 0.5)
        } else {
            0.0
        };
        let band_h = if n == 0 {
            0.0
        } else {
            ((plot.height() - gap * (n - 1) as f32) / n as f32).max(1.0)
        };
        let bands = (0..n)
            .map(|i| {
                let top = plot.top() + i as f32 * (band_h + gap);
                Rect::from_min_max(pos2(plot.left(), top), pos2(plot.right(), top + band_h))
            })
            .collect();
        Self {
            rect,
            labels,
            plot,
            axis,
            bands,
            content_height: plot.height(),
            scroll: 0.0,
        }
    }

    /// The band containing `y` (gaps belong to the band above).
    pub fn band_at(&self, y: f32) -> Option<usize> {
        if self.bands.is_empty() || y < self.plot.top() || y > self.plot.bottom() {
            return None;
        }
        let i = self.bands.partition_point(|b| b.top() <= y);
        Some(i.saturating_sub(1).min(self.bands.len() - 1))
    }

    /// The insertion slot (0..=n) nearest to `y`, for drag reordering.
    pub fn insertion_slot(&self, y: f32) -> usize {
        self.bands.iter().filter(|b| b.center().y < y).count()
    }

    /// The final index of a channel dragged from `from` to insertion slot `slot`.
    pub fn reorder_target(from: usize, slot: usize) -> usize {
        if slot > from { slot - 1 } else { slot }
    }
}

/// Applies a label click to a selection: plain click selects only `index`,
/// Ctrl/⌘ toggles it, Shift selects the range from the anchor. Returns
/// whether the selection changed.
pub fn apply_selection_click(
    selection: &mut Vec<ChannelKey>,
    anchor: &mut Option<usize>,
    keys: &[ChannelKey],
    index: usize,
    modifiers: Modifiers,
) -> bool {
    let Some(&key) = keys.get(index) else {
        return false;
    };
    let before = selection.clone();
    if modifiers.shift
        && let Some(a) = anchor.filter(|&a| a < keys.len())
    {
        let (lo, hi) = (a.min(index), a.max(index));
        selection.clear();
        selection.extend_from_slice(&keys[lo..=hi]);
    } else if modifiers.command || modifiers.ctrl || modifiers.mac_cmd {
        match selection.iter().position(|k| *k == key) {
            Some(p) => {
                selection.remove(p);
            }
            None => selection.push(key),
        }
        *anchor = Some(index);
    } else {
        selection.clear();
        selection.push(key);
        *anchor = Some(index);
    }
    *selection != before
}

/// Zoom factor for a wheel delta of `points` (positive = zoom in).
pub fn wheel_zoom_factor(points: f32, speed: f32) -> f64 {
    (points as f64 * 0.004 * speed as f64).exp()
}

/// Relative step of the column-width ladder (one 48th of an octave, about 1.5%).
const DT_LADDER: f64 = std::f64::consts::LN_2 / 48.0;

/// Snaps `dt` onto a geometric ladder so neighbouring pixel widths share a grid.
pub fn quantize_dt(dt: f64) -> f64 {
    if !(dt.is_finite() && dt > 0.0) {
        return dt;
    }
    ((dt.ln() / DT_LADDER).round() * DT_LADDER).exp()
}

/// The column width to use. A change of at most 2% (a few pixels of width, or
/// the same zoom) keeps `previous`, so the envelope cache is not rebuilt.
/// Anything further snaps onto [`quantize_dt`]'s ladder instead of the exact
/// `span / width`.
pub fn stable_dt(dt: f64, previous: Option<f64>) -> f64 {
    match previous {
        Some(p) if p > 0.0 && dt.is_finite() && (p - dt).abs() <= 0.02 * dt.abs() => p,
        _ => quantize_dt(dt),
    }
}

/// Text of the in-plot live pill, if it should be drawn.
/// The badge is opt-in (`show_live_badge`); following alone does not draw it.
pub fn live_badge_text(show_live_badge: bool, follow: bool) -> Option<&'static str> {
    (show_live_badge && follow).then_some("● LIVE")
}

/// When a following stack wants its next frame: after `1 / hz` while the followed edge
/// moved since the previous frame (or on the first), never while it stands still.
pub fn follow_repaint_delay(
    previous: Option<Epoch>,
    end: Option<Epoch>,
    hz: f32,
) -> Option<std::time::Duration> {
    let moved = match (previous, end) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(a), Some(b)) => a != b,
    };
    moved.then(|| std::time::Duration::from_secs_f32(1.0 / hz.clamp(1.0, 240.0)))
}

/// Wheel delta converted to points.
fn wheel_points(unit: MouseWheelUnit, delta: Vec2, page: f32) -> Vec2 {
    match unit {
        MouseWheelUnit::Point => delta,
        MouseWheelUnit::Line => delta * 40.0,
        MouseWheelUnit::Page => delta * page,
    }
}

/// The scrollbar of an overflowing stack: the track along the plot's right edge and the
/// thumb for the visible part.
struct Scrollbar {
    track: Rect,
    thumb: Rect,
}

fn scrollbar_rect(layout: &StackLayout) -> Scrollbar {
    let plot = layout.plot;
    let track = Rect::from_min_max(pos2(plot.right() - 8.0, plot.top()), plot.right_bottom());
    let content = layout.content_height.max(plot.height()).max(1.0);
    let h = (plot.height() * plot.height() / content)
        .max(16.0)
        .min(plot.height());
    let top =
        plot.top() + (plot.height() - h) * (layout.scroll / (content - plot.height()).max(1.0));
    let thumb = Rect::from_min_size(pos2(track.left() + 2.0, top), vec2(4.0, h));
    Scrollbar { track, thumb }
}

fn draw_scrollbar(painter: &egui::Painter, layout: &StackLayout, style: &WaveStyle) {
    let bar = scrollbar_rect(layout);
    painter.rect_filled(
        bar.thumb,
        CornerRadius::same(2),
        style.label_dim.gamma_multiply(0.6),
    );
}

/// Converts picking actions to events, attaching the channel key.
fn push_pick_events(
    channels: &[WaveChannel<'_>],
    actions: Vec<PickAction>,
    events: &mut Vec<WaveEvent>,
) {
    for action in actions {
        let ch = match &action {
            PickAction::Place { channel, .. } => Some(*channel),
            PickAction::Move { target, .. }
            | PickAction::SetUncertainty { target, .. }
            | PickAction::SetPolarity { target, .. }
            | PickAction::SetWeight { target, .. }
            | PickAction::Delete { target } => Some(target.channel),
            PickAction::Select(t) => t.map(|t| t.channel),
        };
        let key = ch
            .and_then(|c| channels.get(c))
            .map(|c| c.key)
            .unwrap_or_default();
        events.push(WaveEvent::Pick { key, action });
    }
}

/// The union of all channels' data, if any.
pub fn data_extent(channels: &[WaveChannel<'_>]) -> Option<(Epoch, Epoch)> {
    let s = channels
        .iter()
        .filter_map(|c| c.buffer.start())
        .reduce(f64::min)?;
    let e = channels
        .iter()
        .filter_map(|c| c.buffer.end())
        .reduce(f64::max)?;
    Some((s, e))
}

#[derive(Debug, Default)]
struct ChannelCache {
    pyramid: MinMaxPyramid,
    env: EnvelopeCache,
    /// Auto-scale remembered so a live trace does not jump every frame.
    held: crate::scale::HeldRange,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    None,
    Pan,
    BoxZoom {
        x0: f32,
        x1: f32,
    },
    /// Shift-drag along the time axis.
    Analyze {
        x0: f32,
        x1: f32,
    },
    Reorder {
        from: usize,
        y: f32,
    },
    Pick,
}

/// Per-channel values computed while drawing.
struct ChannelFrame {
    amp: AmplitudeTransform,
}

/// The wave stack widget. Keep one per view across frames.
pub struct WaveStack {
    /// Visible time window.
    pub view: TimeView,
    pub limits: ViewLimits,
    /// Keep the newest data at the right edge, scrolling smoothly.
    pub follow: bool,
    /// Empty seconds kept right of "now" in follow mode.
    pub follow_lead: f64,
    /// How often a following stack asks to be redrawn while its right edge advances
    /// (frames per second of the smooth scroll). A following stack whose edge does not
    /// move (no new data, no wall clock) asks for nothing.
    pub follow_repaint_hz: f32,
    /// Default amplitude scaling.
    pub scale: AmplitudeScale,
    /// Gain multiplier for all channels.
    pub gain: f32,
    /// Remove the view mean for display.
    pub demean: bool,
    /// Enable the picking overlay and keys.
    pub picking: bool,
    /// Picking state machine (bindings in `picker.bindings`).
    pub picker: PickController,
    /// Time axis settings (time zone, label style).
    pub axis: TickConfig,
    pub style: Arc<WaveStyle>,
    pub backend: RenderBackend,
    pub show_labels: bool,
    pub show_axis: bool,
    /// Draw a "● LIVE" pill in the plot while [`Self::follow`] is on.
    /// Off by default: a host app that already shows live/paused in its toolbar
    /// leaves this unset so the badge is not drawn twice.
    pub show_live_badge: bool,
    /// Wheel zoom sensitivity multiplier.
    pub zoom_speed: f32,
    /// Shown in the plot when there are no channels (apps put a localised hint here).
    pub empty_text: String,
    /// Extra cursor-tooltip line (the armed pick tool, for example).
    pub cursor_note: String,
    id_salt: IdSalt,
    selection: Vec<ChannelKey>,
    anchor: Option<usize>,
    caches: HashMap<ChannelKey, ChannelCache>,
    drag: Drag,
    last_grid: Option<ColumnGrid>,
    /// How far the bands are scrolled when they overflow the widget, points.
    scroll_y: f32,
    /// A channel to scroll into view on the next frame.
    reveal: Option<usize>,
    /// The right edge followed in the previous frame.
    follow_end: Option<Epoch>,
    /// One spectrogram widget per spectrogram row.
    spectro_rows: HashMap<ChannelKey, SpectrogramView>,
}

impl WaveStack {
    /// A stack identified by `id_salt` (unique per window).
    pub fn new(id_salt: impl Hash + std::fmt::Debug) -> Self {
        Self {
            view: TimeView::default(),
            limits: ViewLimits::default(),
            follow: false,
            follow_lead: 0.0,
            follow_repaint_hz: 30.0,
            scale: AmplitudeScale::AutoView,
            gain: 1.0,
            demean: true,
            picking: true,
            picker: PickController::default(),
            axis: TickConfig::default(),
            style: Arc::new(WaveStyle::default()),
            backend: RenderBackend::Gpu,
            show_labels: true,
            show_axis: true,
            show_live_badge: false,
            zoom_speed: 1.0,
            empty_text: "No channels".into(),
            cursor_note: String::new(),
            id_salt: IdSalt::new(id_salt),
            selection: Vec::new(),
            anchor: None,
            caches: HashMap::new(),
            drag: Drag::None,
            last_grid: None,
            scroll_y: 0.0,
            reveal: None,
            follow_end: None,
            spectro_rows: HashMap::new(),
        }
    }

    /// Selected channels, in click order.
    pub fn selection(&self) -> &[ChannelKey] {
        &self.selection
    }

    /// Replaces the selection.
    pub fn set_selection(&mut self, keys: Vec<ChannelKey>) {
        self.selection = keys;
    }

    /// Bytes held by the decimation pyramids.
    pub fn memory_bytes(&self) -> usize {
        self.caches.values().map(|c| c.pyramid.memory_bytes()).sum()
    }

    /// Drops all decimation caches (rebuilt on the next frame).
    pub fn clear_caches(&mut self) {
        self.caches.clear();
    }

    /// Sets the view to the data extent (or keeps it if there is no data).
    pub fn reset_view(&mut self, channels: &[WaveChannel<'_>]) {
        if let Some((s, e)) = data_extent(channels) {
            self.view = TimeView::new(s, e).clamped(&self.limits);
        }
    }

    fn set_gain(&mut self, g: f32, events: &mut Vec<WaveEvent>) {
        let g = if g.is_finite() {
            g.clamp(1e-4, 1e5)
        } else {
            1.0
        };
        if g != self.gain {
            self.gain = g;
            events.push(WaveEvent::GainChanged(g));
        }
    }

    fn set_follow(&mut self, on: bool, events: &mut Vec<WaveEvent>) {
        if self.follow != on {
            self.follow = on;
            events.push(WaveEvent::FollowChanged(on));
        }
    }

    /// Draws the stack and handles input. Channels are drawn in slice order.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        channels: &[WaveChannel<'_>],
        input: FrameInput,
    ) -> WaveStackResponse {
        let style = self.style.clone();
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let n = channels.len();
        let axis_h = if self.show_axis {
            style.axis_height
        } else {
            0.0
        };
        let label_w = if self.show_labels {
            style.label_width
        } else {
            0.0
        };
        let avail = ui.available_size_before_wrap();
        let width = if avail.x.is_finite() {
            avail.x.max(160.0)
        } else {
            800.0
        };
        // The widget takes the space it is given (in an unbounded layout, room for every
        // band at its preferred height); bands shrink to `channel_compact_height` and then
        // scroll inside it, so the time axis is always visible.
        let height = if avail.y.is_finite() {
            avail.y
        } else {
            n as f32 * (style.channel_min_height + style.channel_gap) + axis_h
        }
        .max(axis_h + 40.0);
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click_and_drag());
        let id = response.id.with_salt(self.id_salt);
        let min_band = style.channel_compact_height.max(1.0);
        let mut layout = StackLayout::fit(
            rect,
            label_w,
            axis_h,
            n,
            style.channel_gap,
            min_band,
            self.scroll_y,
        );
        self.scroll_y = layout.scroll;
        if layout.scrolls() {
            let before = self.scroll_y;
            if let Some(i) = self.reveal.take() {
                self.scroll_y = layout.scroll_to(i);
            }
            self.handle_scroll(ui, &response, &layout, id);
            if self.scroll_y != before {
                layout = StackLayout::fit(
                    rect,
                    label_w,
                    axis_h,
                    n,
                    style.channel_gap,
                    min_band,
                    self.scroll_y,
                );
                self.scroll_y = layout.scroll;
            }
        }
        let mut events = Vec::new();

        // Drop caches of channels no longer shown.
        if self.caches.len() > n {
            let keep: std::collections::HashSet<ChannelKey> =
                channels.iter().map(|c| c.key).collect();
            self.caches.retain(|k, _| keep.contains(k));
        }

        // Follow mode: keep the newest data at the right edge.
        if self.follow {
            let end = input
                .now
                .filter(|t| t.is_finite())
                .or_else(|| data_extent(channels).map(|(_, e)| e));
            if let Some(end) = end {
                // Round the span to 1 µs so it does not random-walk by an
                // ulp every frame (keeps the column grid and caches stable).
                let span = ((self.view.span() * 1e6).round() / 1e6).max(1e-6);
                self.view = TimeView::ending_at(end + self.follow_lead, span).clamped(&self.limits);
            }
            // Redraw only while the edge advances (new data, or a wall clock), at the
            // scroll cadence; an idle follow costs no frames.
            if let Some(delay) = follow_repaint_delay(self.follow_end, end, self.follow_repaint_hz)
            {
                ctx.request_repaint_after(delay);
            }
            self.follow_end = end;
        } else {
            self.follow_end = None;
        }

        let pointer = if self.drag != Drag::None {
            response.interact_pointer_pos()
        } else {
            None
        }
        .or_else(|| response.hover_pos());
        let picks: Vec<&[Pick]> = channels.iter().map(|c| c.picks).collect();

        self.handle_wheel(ui, &response, &layout, pointer, &mut events);
        self.handle_pointer(
            ui,
            &response,
            &layout,
            channels,
            &picks,
            pointer,
            &mut events,
        );
        self.handle_keys(
            ui,
            &response,
            &layout,
            channels,
            &picks,
            pointer,
            &mut events,
        );

        // ---- drawing ----
        let tr = TimeTransform::new(self.view, layout.plot.left(), layout.plot.right());
        let painter = ui.painter_at(rect);
        let plot_painter = ui.painter_at(layout.plot);
        // Bands (backgrounds and labels) are clipped above the axis when they scroll.
        let bands_painter = ui.painter_at(Rect::from_min_max(
            rect.min,
            pos2(rect.right(), layout.plot.bottom()),
        ));
        let radius = CornerRadius::same(style.corner_radius.clamp(0.0, 255.0) as u8);
        painter.rect_filled(rect, radius, style.background);
        painter.rect_filled(layout.plot.union(layout.axis), radius, style.panel);

        let hovered_band = pointer
            .filter(|p| layout.rect.contains(*p))
            .and_then(|p| layout.band_at(p.y));
        for (i, band) in layout.bands.iter().enumerate() {
            if !layout.band_visible(i) {
                continue;
            }
            let full = Rect::from_x_y_ranges(rect.left()..=rect.right(), band.y_range());
            if self.selection.contains(&channels[i].key) {
                bands_painter.rect_filled(full, 0.0, style.band_selected);
            } else if i % 2 == 1 {
                bands_painter.rect_filled(*band, 0.0, style.band_alt);
            }
            if hovered_band == Some(i) && self.drag == Drag::None {
                bands_painter.rect_filled(full, 0.0, style.band_hovered);
            }
        }
        let ticks = time_ticks(&self.view, layout.plot.width(), &self.axis);
        draw_grid(&plot_painter, layout.plot, &tr, &ticks, &style);

        // Gaps. Spectrogram rows skip these: a discarded column must show the
        // band background, not a gap stripe or the zero line.
        let hatch_ink = if ui.visuals().dark_mode {
            Color32::from_white_alpha(48)
        } else {
            Color32::from_black_alpha(42)
        };
        let note_ink = ui.visuals().weak_text_color();
        for (i, ch) in channels.iter().enumerate() {
            if !row_draws_trace_decorations(&ch.content) {
                continue;
            }
            let band = layout.bands[i];
            for g in ch.buffer.gaps() {
                if g.to < self.view.t0 || g.from > self.view.t1 {
                    continue;
                }
                let (x0, x1) = (
                    tr.time_to_x(g.from).max(band.left()),
                    tr.time_to_x(g.to).min(band.right()),
                );
                if x1 > x0 {
                    plot_painter.rect_filled(
                        Rect::from_x_y_ranges(x0..=x1, band.y_range()),
                        0.0,
                        style.gap_fill,
                    );
                }
            }
            if style.zero_line.a() > 0 {
                plot_painter.hline(
                    band.x_range(),
                    crate::overlay::crisp(band.center().y, ppp),
                    Stroke::new(1.0 / ppp, style.zero_line),
                );
            }
        }

        // Traces. Follow mode passes the view edge; otherwise egui's clock, so a
        // paused view can still ease a scale that has been too large for 5 s.
        let now = input.now.unwrap_or_else(|| ui.input(|i| i.time));
        let (instances, frames) = self.build_instances(channels, &layout, ppp, &style, now);
        paint_segments(
            &plot_painter,
            layout.plot,
            id.value(),
            instances,
            self.backend,
        );

        // Loading hatch and known-empty captions sit over the traces, only on the holes.
        for (i, ch) in channels.iter().enumerate() {
            if !row_draws_trace_decorations(&ch.content) || ch.notes.is_empty() {
                continue;
            }
            let band = layout.bands[i];
            for note in ch.notes {
                let Some((x0, x1)) = note_x_span(
                    self.view.t0,
                    self.view.t1,
                    layout.plot.left(),
                    layout.plot.width(),
                    note.start,
                    note.end,
                ) else {
                    continue;
                };
                let x0 = x0.max(band.left());
                let x1 = x1.min(band.right());
                if x1 - x0 <= 1.0 {
                    continue;
                }
                let area = Rect::from_x_y_ranges(x0..=x1, band.y_range());
                let clipped = plot_painter.with_clip_rect(area);
                if note.hatch {
                    let stroke = Stroke::new(1.0, hatch_ink);
                    let mut x = area.left() - area.height();
                    while x < area.right() {
                        clipped.line_segment(
                            [pos2(x, area.bottom()), pos2(x + area.height(), area.top())],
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
                        note_ink,
                    );
                }
            }
        }

        let spectro_tips = self.paint_special_rows(ui, channels, &layout, &style);

        // Arrivals and picks.
        let preview = if self.picking {
            self.picker.preview()
        } else {
            None
        };
        let selected = if self.picking {
            self.picker.selected()
        } else {
            None
        };
        for (i, ch) in channels.iter().enumerate() {
            if matches!(ch.content, RowContent::Custom) {
                continue;
            }
            let band = layout.bands[i];
            for a in ch.arrivals {
                if self.view.contains(a.time) {
                    draw_arrival(&plot_painter, &style, band, tr.time_to_x(a.time), a);
                }
            }
            for (j, p) in ch.picks.iter().enumerate() {
                let target = crate::picking::PickTarget {
                    channel: i,
                    index: j,
                };
                let pv = preview.filter(|pv| pv.target == target);
                let t = pv.and_then(|pv| pv.time).unwrap_or(p.time);
                let u = pv
                    .and_then(|pv| pv.uncertainty)
                    .unwrap_or(p.uncertainty)
                    .max(0.0);
                if t + u < self.view.t0 || t - u > self.view.t1 {
                    continue;
                }
                let m = PickMarker {
                    x: tr.time_to_x(t),
                    x_unc: (tr.time_to_x(t - u), tr.time_to_x(t + u)),
                    selected: selected == Some(target),
                    active: pv.is_some(),
                };
                draw_pick(&plot_painter, &style, band, p, &m);
            }
        }

        // Box zoom / reorder feedback.
        match self.drag {
            Drag::Analyze { x0, x1 } => {
                let r = Rect::from_x_y_ranges(x0.min(x1)..=x0.max(x1), layout.axis.y_range());
                painter.rect_filled(r, 0.0, style.box_zoom_fill);
            }
            Drag::BoxZoom { x0, x1 } => {
                let r = Rect::from_x_y_ranges(x0.min(x1)..=x0.max(x1), layout.plot.y_range());
                plot_painter.rect(
                    r,
                    0.0,
                    style.box_zoom_fill,
                    Stroke::new(1.0, style.box_zoom_stroke),
                    StrokeKind::Inside,
                );
            }
            Drag::Reorder { y, .. } => {
                let slot = layout.insertion_slot(y);
                let yy = match layout.bands.get(slot) {
                    Some(b) => b.top() - style.channel_gap * 0.5,
                    None => layout.plot.bottom(),
                };
                painter.hline(rect.x_range(), yy, Stroke::new(2.0, style.accent));
            }
            _ => {}
        }

        // Cursor.
        let in_plot = pointer.filter(|p| layout.plot.contains(*p));
        let cursor_time = in_plot.map(|p| tr.x_to_time(p.x).min(self.view.t1));
        let shown_cursor = cursor_time.or(input.linked_cursor);
        let mut hover = None;
        if let Some(t) = shown_cursor.filter(|t| self.view.contains(*t)) {
            let x = crate::overlay::crisp(tr.time_to_x(t), ppp);
            plot_painter.vline(
                x,
                layout.plot.y_range(),
                Stroke::new(style.crosshair_width, style.crosshair),
            );
            if self.show_axis {
                let txt = crate::time_axis::format_time_of_day(t, &self.axis.tz, 3);
                let anchor = pos2(
                    x.clamp(layout.axis.left() + 50.0, layout.axis.right() - 50.0),
                    layout.axis.top() + 2.0,
                );
                pill(
                    &painter,
                    anchor,
                    Align2::CENTER_TOP,
                    &txt,
                    style.axis_font(),
                    style.accent,
                    contrast_text(style.accent),
                );
            }
        }
        if let (Some(p), Some(t)) = (in_plot, cursor_time)
            && let Some(i) = layout.band_at(p.y)
        {
            let ch = &channels[i];
            let value = value_at(ch.buffer, t);
            hover = Some(WaveHover {
                channel: i,
                key: ch.key,
                time: t,
                value,
            });
            plot_painter.hline(
                layout.bands[i].x_range(),
                crate::overlay::crisp(p.y, ppp),
                Stroke::new(1.0 / ppp, style.crosshair.gamma_multiply(0.5)),
            );
            if self.drag == Drag::None || self.drag == Drag::Pick {
                let mut lines = vec![
                    (ch.label.to_string(), style.tooltip_text),
                    (
                        format!(
                            "{} {}",
                            format_time(t, &self.axis.tz, 3),
                            self.axis.tz.label()
                        ),
                        style.tooltip_text,
                    ),
                ];
                if let Some(tip) = spectro_tips.iter().find(|(idx, _)| *idx == i) {
                    lines.push((tip.1.clone(), style.accent));
                } else if let Some(v) = value {
                    let units = ch.badges.units.unwrap_or("");
                    lines.push((
                        format!("{} {units}", format_amplitude(v as f64)),
                        style.accent,
                    ));
                }
                let target = PickScene {
                    picks: &picks,
                    px_per_sec: tr.px_per_sec(),
                    hit_radius: style.pick_hit_radius,
                }
                .hit_test(&PickPointer {
                    channel: Some(i),
                    time: t,
                    x: p.x,
                });
                if let Some(pk) = target.and_then(|tg| channels[tg.channel].picks.get(tg.index)) {
                    lines.push((
                        format!(
                            "{} · {} · ±{}",
                            pk.remark().trim(),
                            source_name(&pk.source),
                            format_duration(pk.uncertainty)
                        ),
                        style.phase_color(pk.phase),
                    ));
                }
                if !self.cursor_note.is_empty() {
                    lines.push((self.cursor_note.clone(), style.accent));
                }
                tooltip(&painter, p, rect, &lines, &style);
            }
        }

        // Labels.
        if self.show_labels {
            self.draw_labels(
                &bands_painter,
                &layout,
                channels,
                &frames,
                &style,
                hovered_band,
            );
        }
        if layout.scrolls() {
            draw_scrollbar(&painter, &layout, &style);
        }
        if self.show_axis {
            draw_time_axis(&painter, layout.axis, &tr, &ticks, &style);
            let ctx_rect = Rect::from_min_max(
                pos2(rect.left(), layout.axis.top()),
                pos2(layout.axis.left(), rect.bottom()),
            );
            painter.text(
                ctx_rect.left_center() + vec2(8.0, 0.0),
                Align2::LEFT_CENTER,
                &ticks.context,
                style.badge_font(),
                style.label_dim,
            );
        }
        if let Some(text) = live_badge_text(self.show_live_badge, self.follow) {
            pill(
                &painter,
                layout.plot.right_top() + vec2(-8.0, 6.0),
                Align2::RIGHT_TOP,
                text,
                style.badge_font(),
                style.accent.gamma_multiply(0.85),
                contrast_text(style.accent),
            );
        }
        if n == 0 {
            painter.text(
                layout.plot.center(),
                Align2::CENTER_CENTER,
                &self.empty_text,
                style.label_font(),
                style.label_dim,
            );
        }
        painter.rect_stroke(
            layout.plot.union(layout.axis),
            radius,
            Stroke::new(1.0, style.panel_border),
            StrokeKind::Inside,
        );

        let row_plots = layout
            .bands
            .iter()
            .map(|b| {
                Rect::from_min_max(
                    pos2(layout.plot.left(), b.top()),
                    pos2(layout.plot.right(), b.bottom()),
                )
                .intersect(layout.plot)
            })
            .collect();
        WaveStackResponse {
            response,
            events,
            hover,
            cursor_time,
            row_plots,
        }
    }

    /// Draws spectrogram rows into their bands and returns hover text (frequency and power).
    fn paint_special_rows(
        &mut self,
        ui: &mut Ui,
        channels: &[WaveChannel<'_>],
        layout: &StackLayout,
        style: &WaveStyle,
    ) -> Vec<(usize, String)> {
        let mut tips = Vec::new();
        for (i, ch) in channels.iter().enumerate() {
            let RowContent::Spectrogram(row) = ch.content else {
                continue;
            };
            if !layout.band_visible(i) {
                continue;
            }
            let band = layout.bands[i];
            let plot_band = Rect::from_min_max(
                pos2(layout.plot.left(), band.top().max(layout.plot.top())),
                pos2(layout.plot.right(), band.bottom().min(layout.plot.bottom())),
            );
            if plot_band.width() < 2.0 || plot_band.height() < 2.0 {
                continue;
            }
            let key = ch.key;
            let view = self.view;
            let backend = self.backend;
            let style_arc = Arc::clone(&self.style);
            let spectro = self.spectro_rows.entry(key).or_insert_with(|| {
                let mut s = SpectrogramView::new(("qn-row-spectro", key.0));
                s.show_controls = false;
                s.show_axis = false;
                s.show_colorbar = false;
                s.gutter = Some(0.0);
                s
            });
            spectro.backend = backend;
            spectro.style = style_arc;
            spectro.db_range = row.db;
            spectro.freq_range = row.freq;
            spectro.colormap = row.colormap;
            spectro.freq_scale = FreqScale::Linear;
            spectro.show_controls = false;
            spectro.show_axis = false;
            spectro.show_colorbar = false;
            spectro.gutter = Some(0.0);
            spectro.chromeless = true;
            let selected = self.selection.contains(&key);
            let hovered = ui
                .input(|i| i.pointer.hover_pos())
                .is_some_and(|p| plot_band.contains(p));
            // Cover time-grid lines so a transparent column is the row, not a tick.
            {
                let cover = ui.painter().with_clip_rect(plot_band);
                cover.rect_filled(plot_band, 0.0, style.panel);
                if !selected && i % 2 == 1 {
                    cover.rect_filled(plot_band, 0.0, style.band_alt);
                }
            }
            if let Some(grid) = row.grid {
                let response = ui
                    .scope_builder(egui::UiBuilder::new().max_rect(plot_band), |ui| {
                        spectro.show(ui, &grid, &view, None)
                    })
                    .inner;
                if let Some(caption) = row.caption {
                    response.response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Label, true, caption.to_string())
                    });
                }
                if let Some(h) = response.hover {
                    let power = match h.db {
                        Some(db) if row.log_power => format!("{db:.0} dB"),
                        Some(db) => format!("{:.3}", 10f32.powf(db / 10.0)),
                        None => "—".into(),
                    };
                    tips.push((i, format!("{:.2} Hz  {power}", h.freq)));
                }
                if selected {
                    ui.painter()
                        .rect_filled(plot_band, 0.0, style.band_selected);
                } else if hovered {
                    ui.painter().rect_filled(plot_band, 0.0, style.band_hovered);
                }
                if let Some((fmin, fmax)) = row.freq {
                    crate::spectrogram::paint_freq_labels(
                        ui.painter(),
                        plot_band,
                        fmin,
                        fmax,
                        style.label_dim,
                        style.badge_font(),
                        style.panel,
                    );
                }
            } else if let Some(hint) = row.hint {
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(plot_band).layout(
                    egui::Layout::centered_and_justified(egui::Direction::TopDown),
                ));
                let label = child.label(egui::RichText::new(hint).color(style.tooltip_text));
                label.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Label, true, hint.to_string())
                });
            }
        }
        tips
    }

    /// Scrolls overflowing bands: the wheel over the label gutter, or dragging the
    /// scrollbar at the plot's right edge.
    fn handle_scroll(&mut self, ui: &Ui, response: &Response, layout: &StackLayout, id: egui::Id) {
        let max = (layout.content_height - layout.plot.height()).max(0.0);
        let bar = scrollbar_rect(layout);
        let r = ui.interact(bar.track, id.with("vscroll"), Sense::drag());
        if r.dragged() {
            let per_px = layout.content_height / layout.plot.height().max(1.0);
            self.scroll_y = (self.scroll_y + r.drag_delta().y * per_px).clamp(0.0, max);
        }
        let over_labels = response
            .hover_pos()
            .is_some_and(|p| layout.labels.contains(p) || bar.track.contains(p));
        if over_labels {
            let page = layout.plot.height();
            let dy: f32 = ui.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        Event::MouseWheel {
                            unit,
                            delta,
                            modifiers,
                            ..
                        } if !(modifiers.shift || modifiers.ctrl || modifiers.command) => {
                            Some(wheel_points(*unit, *delta, page).y)
                        }
                        _ => None,
                    })
                    .sum()
            });
            if dy != 0.0 {
                self.scroll_y = (self.scroll_y - dy).clamp(0.0, max);
            }
        }
    }

    /// Scrolls so channel `index` is fully visible (e.g. after keyboard selection).
    pub fn scroll_into_view(&mut self, index: usize) {
        self.reveal = Some(index);
    }

    fn handle_wheel(
        &mut self,
        ui: &Ui,
        response: &Response,
        layout: &StackLayout,
        pointer: Option<Pos2>,
        events: &mut Vec<WaveEvent>,
    ) {
        let Some(p) = pointer.filter(|p| layout.rect.contains(*p)) else {
            return;
        };
        if !response.contains_pointer() {
            return;
        }
        // Over the gutter or the scrollbar of an overflowing stack the wheel scrolls bands.
        if layout.scrolls()
            && (layout.labels.contains(p) || scrollbar_rect(layout).track.contains(p))
        {
            return;
        }
        let page = layout.plot.height();
        let (wheels, pinch): (Vec<(Vec2, Modifiers)>, f32) = ui.input(|i| {
            let mut w = Vec::new();
            let mut z = 1.0;
            for e in &i.events {
                match e {
                    Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } => w.push((wheel_points(*unit, *delta, page), *modifiers)),
                    Event::Zoom(f) => z *= f,
                    _ => {}
                }
            }
            (w, z)
        });
        if wheels.is_empty() && pinch == 1.0 {
            return;
        }
        let tr = TimeTransform::new(self.view, layout.plot.left(), layout.plot.right());
        let anchor = if self.follow {
            self.view.t1
        } else {
            tr.x_to_time(p.x.clamp(layout.plot.left(), layout.plot.right()))
        };
        let before = self.view;
        let mut gain = self.gain;
        let mut panned = false;
        for (d, m) in wheels {
            if m.shift || m.ctrl || m.command || m.mac_cmd {
                let amount = if d.y.abs() >= d.x.abs() { d.y } else { d.x };
                gain *= (amount as f64 * 0.004).exp() as f32;
            } else if d.x.abs() > d.y.abs() {
                self.view = self.view.pan(-d.x as f64 * tr.sec_per_px(), &self.limits);
                panned = true;
            } else {
                self.view = self.view.zoom_about(
                    anchor,
                    wheel_zoom_factor(d.y, self.zoom_speed),
                    &self.limits,
                );
            }
        }
        if pinch != 1.0 && pinch.is_finite() && pinch > 0.0 {
            self.view = self.view.zoom_about(anchor, pinch as f64, &self.limits);
        }
        self.set_gain(gain, events);
        if self.view != before {
            if panned {
                self.set_follow(false, events);
            }
            let cause = if panned {
                ViewCause::Pan
            } else {
                ViewCause::Zoom
            };
            events.push(WaveEvent::ViewChanged {
                view: self.view,
                cause,
            });
        }
        ui.ctx().input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_pointer(
        &mut self,
        ui: &Ui,
        response: &Response,
        layout: &StackLayout,
        channels: &[WaveChannel<'_>],
        picks: &[&[Pick]],
        pointer: Option<Pos2>,
        events: &mut Vec<WaveEvent>,
    ) {
        let tr = TimeTransform::new(self.view, layout.plot.left(), layout.plot.right());
        let scene = PickScene {
            picks,
            px_per_sec: tr.px_per_sec(),
            hit_radius: self.style.pick_hit_radius,
        };
        if self.picking {
            self.picker.sync(&scene);
        }
        let pick_ptr = |p: Pos2| PickPointer {
            channel: if layout.plot.contains(p) {
                layout.band_at(p.y)
            } else {
                None
            },
            time: tr.x_to_time(p.x),
            x: p.x,
        };
        let (pressed, released, modifiers, origin) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_released(),
                i.modifiers,
                i.pointer.press_origin(),
            )
        });
        // Picking presses take priority over panning.
        if self.picking
            && pressed
            && response.contains_pointer()
            && self.drag == Drag::None
            && let Some(p) = pointer.filter(|p| layout.plot.contains(*p))
        {
            let out = self.picker.handle(
                &scene,
                &PickInput::Press {
                    pointer: pick_ptr(p),
                    modifiers,
                },
            );
            if out.consumed {
                self.drag = Drag::Pick;
            }
            push_pick_events(channels, out.actions, events);
        }
        if self.drag == Drag::Pick {
            if let Some(p) = pointer {
                let out = self.picker.handle(
                    &scene,
                    &PickInput::Drag {
                        pointer: pick_ptr(p),
                    },
                );
                push_pick_events(channels, out.actions, events);
            }
            if released || !ui.input(|i| i.pointer.primary_down()) {
                let p = pointer.unwrap_or_default();
                let out = self.picker.handle(
                    &scene,
                    &PickInput::Release {
                        pointer: pick_ptr(p),
                    },
                );
                push_pick_events(channels, out.actions, events);
                self.drag = Drag::None;
            }
        }

        if response.drag_started() && self.drag == Drag::None {
            let o = origin.or(pointer).unwrap_or_default();
            let secondary = response.drag_started_by(PointerButton::Secondary);
            let primary = response.drag_started_by(PointerButton::Primary);
            if primary && layout.labels.contains(o) {
                if let Some(from) = layout.band_at(o.y) {
                    self.drag = Drag::Reorder { from, y: o.y };
                }
            } else if primary && modifiers.shift && layout.axis.contains(o) {
                self.drag = Drag::Analyze { x0: o.x, x1: o.x };
            } else if layout.plot.contains(o) {
                if secondary || (primary && modifiers.shift) {
                    self.drag = Drag::BoxZoom { x0: o.x, x1: o.x };
                } else if primary {
                    self.drag = Drag::Pan;
                }
            }
        }
        match self.drag {
            Drag::Pan if response.dragged() => {
                let dx = response.drag_delta().x;
                if dx != 0.0 {
                    self.view = self.view.pan(-dx as f64 * tr.sec_per_px(), &self.limits);
                    self.set_follow(false, events);
                    events.push(WaveEvent::ViewChanged {
                        view: self.view,
                        cause: ViewCause::Pan,
                    });
                }
            }
            Drag::Analyze { x0, .. } if response.dragged() => {
                if let Some(p) = pointer {
                    self.drag = Drag::Analyze {
                        x0,
                        x1: p.x.clamp(layout.axis.left(), layout.axis.right()),
                    };
                }
            }
            Drag::BoxZoom { x0, .. } if response.dragged() => {
                if let Some(p) = pointer {
                    self.drag = Drag::BoxZoom {
                        x0,
                        x1: p.x.clamp(layout.plot.left(), layout.plot.right()),
                    };
                }
            }
            Drag::Reorder { from, .. } if response.dragged() => {
                if let Some(p) = pointer {
                    self.drag = Drag::Reorder { from, y: p.y };
                }
            }
            _ => {}
        }
        if response.drag_stopped() {
            match self.drag {
                Drag::Analyze { x0, x1 } if (x1 - x0).abs() >= 4.0 => {
                    events.push(WaveEvent::AnalyzeRange {
                        t0: tr.x_to_time(x0),
                        t1: tr.x_to_time(x1),
                    });
                }
                Drag::BoxZoom { x0, x1 } if (x1 - x0).abs() >= 4.0 => {
                    self.view =
                        TimeView::new(tr.x_to_time(x0), tr.x_to_time(x1)).clamped(&self.limits);
                    self.set_follow(false, events);
                    events.push(WaveEvent::ViewChanged {
                        view: self.view,
                        cause: ViewCause::BoxZoom,
                    });
                }
                Drag::Reorder { from, y } => {
                    let to = StackLayout::reorder_target(from, layout.insertion_slot(y))
                        .min(channels.len().saturating_sub(1));
                    if to != from {
                        events.push(WaveEvent::Reorder { from, to });
                    }
                }
                _ => {}
            }
            if self.drag != Drag::Pick {
                self.drag = Drag::None;
            }
        }

        // Clicks.
        if response.clicked()
            && let Some(p) = pointer
        {
            if layout.labels.contains(p) {
                if let Some(i) = layout.band_at(p.y) {
                    let keys: Vec<ChannelKey> = channels.iter().map(|c| c.key).collect();
                    if apply_selection_click(
                        &mut self.selection,
                        &mut self.anchor,
                        &keys,
                        i,
                        modifiers,
                    ) {
                        events.push(WaveEvent::SelectionChanged(self.selection.clone()));
                    }
                }
            } else if layout.plot.contains(p) {
                if self.picking {
                    let out = self.picker.handle(
                        &scene,
                        &PickInput::Click {
                            pointer: pick_ptr(p),
                        },
                    );
                    push_pick_events(channels, out.actions, events);
                }
                if let Some(i) = layout.band_at(p.y) {
                    events.push(WaveEvent::ChannelClicked {
                        index: i,
                        key: channels[i].key,
                        time: tr.x_to_time(p.x),
                        modifiers,
                    });
                }
            }
        }
        if response.double_clicked()
            && let Some(p) = pointer
        {
            if layout.labels.contains(p) {
                if let Some(i) = layout.band_at(p.y) {
                    events.push(WaveEvent::ChannelActivated {
                        index: i,
                        key: channels[i].key,
                    });
                }
            } else if layout.plot.contains(p) {
                self.reset(channels, events);
            }
        }
    }

    fn reset(&mut self, channels: &[WaveChannel<'_>], events: &mut Vec<WaveEvent>) {
        let before = self.view;
        self.reset_view(channels);
        self.set_follow(false, events);
        self.set_gain(1.0, events);
        if self.view != before {
            events.push(WaveEvent::ViewChanged {
                view: self.view,
                cause: ViewCause::Reset,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_keys(
        &mut self,
        ui: &Ui,
        response: &Response,
        layout: &StackLayout,
        channels: &[WaveChannel<'_>],
        picks: &[&[Pick]],
        pointer: Option<Pos2>,
        events: &mut Vec<WaveEvent>,
    ) {
        if !response.contains_pointer() && self.drag == Drag::None {
            return;
        }
        let keys: Vec<(Key, Modifiers)> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => Some((*key, *modifiers)),
                    _ => None,
                })
                .collect()
        });
        if keys.is_empty() {
            return;
        }
        let tr = TimeTransform::new(self.view, layout.plot.left(), layout.plot.right());
        for (key, modifiers) in keys {
            if self.picking {
                let scene = PickScene {
                    picks,
                    px_per_sec: tr.px_per_sec(),
                    hit_radius: self.style.pick_hit_radius,
                };
                let ptr = pointer.map(|p| PickPointer {
                    channel: if layout.plot.contains(p) {
                        layout.band_at(p.y)
                    } else {
                        None
                    },
                    time: tr.x_to_time(p.x),
                    x: p.x,
                });
                let out = self.picker.handle(
                    &scene,
                    &PickInput::Key {
                        key,
                        modifiers,
                        pointer: ptr,
                    },
                );
                push_pick_events(channels, out.actions, events);
                if out.consumed {
                    if self.drag == Drag::Pick && !self.picker.is_active() {
                        self.drag = Drag::None;
                    }
                    continue;
                }
            }
            if modifiers.ctrl || modifiers.command || modifiers.alt {
                continue;
            }
            let before = self.view;
            match key {
                Key::F => {
                    let on = !self.follow;
                    self.set_follow(on, events);
                }
                Key::Home => self.reset(channels, events),
                Key::Plus | Key::Equals => self.set_gain(self.gain * 1.25, events),
                Key::Minus => self.set_gain(self.gain / 1.25, events),
                Key::ArrowLeft => self.view = self.view.pan(-0.1 * self.view.span(), &self.limits),
                Key::ArrowRight => self.view = self.view.pan(0.1 * self.view.span(), &self.limits),
                Key::ArrowUp => {
                    self.view = self.view.zoom_about(self.view.center(), 1.25, &self.limits)
                }
                Key::ArrowDown => {
                    self.view = self.view.zoom_about(self.view.center(), 0.8, &self.limits)
                }
                Key::Escape
                    if matches!(
                        self.drag,
                        Drag::BoxZoom { .. } | Drag::Analyze { .. } | Drag::Reorder { .. }
                    ) =>
                {
                    self.drag = Drag::None
                }
                _ => {}
            }
            if self.view != before && key != Key::Home {
                if matches!(key, Key::ArrowLeft | Key::ArrowRight) {
                    self.set_follow(false, events);
                }
                events.push(WaveEvent::ViewChanged {
                    view: self.view,
                    cause: ViewCause::Keyboard,
                });
            }
        }
    }

    fn build_instances(
        &mut self,
        channels: &[WaveChannel<'_>],
        layout: &StackLayout,
        ppp: f32,
        style: &WaveStyle,
        now: f64,
    ) -> (Vec<SegmentInstance>, Vec<ChannelFrame>) {
        let view = self.view;
        let x0_px = (layout.plot.left() * ppp) as f64;
        let w_px = (layout.plot.width() * ppp).max(1.0) as f64;
        let dt = stable_dt(view.span() / w_px, self.last_grid.map(|g| g.dt));
        let grid = ColumnGrid::new(dt);
        let sec_to_px = w_px / view.span().max(1e-9);
        let k0 = grid.column_of(view.t0) - 1;
        let k1 = grid.column_of(view.t1) + 2;
        // A new grid (zoom, resize, first frame) invalidates every column:
        // decimate the channels in parallel before building geometry.
        if self.last_grid != Some(grid) && channels.len() >= 4 {
            self.prefetch_parallel(channels, grid, k0, k1, style.line_mode_threshold as f64);
        }
        self.last_grid = Some(grid);
        let mut out = Vec::new();
        let mut frames = Vec::with_capacity(channels.len());
        for (i, ch) in channels.iter().enumerate() {
            let band = layout.bands[i];
            if !matches!(ch.content, RowContent::Wave) {
                frames.push(ChannelFrame {
                    amp: AmplitudeTransform::default(),
                });
                continue;
            }
            if !layout.band_visible(i) {
                frames.push(ChannelFrame {
                    amp: AmplitudeTransform::default(),
                });
                continue;
            }
            let cache = self.caches.entry(ch.key).or_default();
            let ChannelCache { pyramid, env, held } = cache;
            pyramid.sync(ch.buffer);
            let Some(pv) = pyramid.view(ch.buffer) else {
                frames.push(ChannelFrame {
                    amp: AmplitudeTransform::default(),
                });
                continue;
            };
            let scale = ch.scale.unwrap_or(self.scale);
            let stats = pv.range_stats(view.t0, view.t1);
            let all = if scale == AmplitudeScale::AutoAll {
                pv.full_stats()
            } else {
                None
            };
            let inputs = ScaleInputs {
                view_range: stats.map(|s| (s.min, s.max)),
                all_range: all.map(|s| (s.min, s.max)),
                view_mean: stats.map(|s| s.mean()),
            };
            let gain = {
                let g = (self.gain * ch.gain) as f64;
                if g.is_finite() && g > 0.0 { g } else { 1.0 }
            };
            // Hold the data half-range, then apply gain, so the gain knob is immediate.
            let mut amp = AmplitudeTransform::compute(scale, &inputs, self.demean, 1.0, ch.invert);
            if matches!(scale, AmplitudeScale::AutoView | AmplitudeScale::AutoAll) {
                let (center, half) = held.update(amp.center, amp.half_range, now);
                amp.center = center;
                amp.half_range = half;
            } else {
                held.reset();
            }
            amp.half_range /= gain;
            frames.push(ChannelFrame { amp });
            let pad = style.band_padding.min(band.height() * 0.25);
            let bm = BandMapping {
                y_center: band.center().y * ppp,
                half_height: ((band.height() * 0.5 - pad) * ppp).max(1.0),
                clip_y: [band.top() * ppp, band.bottom() * ppp],
                amp,
            };
            let draw = TraceDraw {
                color: ch.color.unwrap_or_else(|| style.trace_color(i)),
                half_width: style.trace_width * 0.5,
                envelope: style.envelope,
                fill_alpha: style.fill_alpha,
                clip_color: style.show_clipping.then_some(style.clip_color),
                sample_dots_min_px: style.sample_dots_min_px,
            };
            let rate = ch.buffer.rate().unwrap_or(1.0);
            if dt * rate < style.line_mode_threshold as f64 {
                let runs = pv.line_runs(view.t0, view.t1);
                let t0 = view.t0;
                push_line_runs(
                    &mut out,
                    &runs,
                    |t| (x0_px + (t - t0) * sec_to_px) as f32,
                    &bm,
                    &draw,
                );
            } else {
                let cols = env.columns(&pv, grid, k0, k1);
                let px = (dt * sec_to_px) as f32;
                let x_first = (x0_px + (grid.start(k0) + 0.5 * dt - view.t0) * sec_to_px) as f32;
                push_columns(&mut out, cols, x_first, px, &bm, &draw);
            }
        }
        (out, frames)
    }

    /// Syncs pyramids and fills envelope caches for `channels` on all cores.
    fn prefetch_parallel(
        &mut self,
        channels: &[WaveChannel<'_>],
        grid: ColumnGrid,
        k0: i64,
        k1: i64,
        line_threshold: f64,
    ) {
        for ch in channels {
            self.caches.entry(ch.key).or_default();
        }
        let mut by_key: HashMap<ChannelKey, &mut ChannelCache> =
            self.caches.iter_mut().map(|(k, v)| (*k, v)).collect();
        // Duplicate keys share a cache; only the first occurrence is prefetched.
        let mut work: Vec<(&WaveChannel<'_>, &mut ChannelCache)> = channels
            .iter()
            .filter_map(|ch| by_key.remove(&ch.key).map(|c| (ch, c)))
            .collect();
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 16)
            .min(work.len().max(1));
        let per = work.len().div_ceil(threads).max(1);
        std::thread::scope(|s| {
            for chunk in work.chunks_mut(per) {
                s.spawn(move || {
                    for (ch, cache) in chunk.iter_mut() {
                        let ChannelCache { pyramid, env, .. } = &mut **cache;
                        pyramid.sync(ch.buffer);
                        let rate = ch.buffer.rate().unwrap_or(1.0);
                        if grid.dt * rate >= line_threshold
                            && let Some(pv) = pyramid.view(ch.buffer)
                        {
                            env.columns(&pv, grid, k0, k1);
                        }
                    }
                });
            }
        });
    }

    fn draw_labels(
        &self,
        painter: &egui::Painter,
        layout: &StackLayout,
        channels: &[WaveChannel<'_>],
        frames: &[ChannelFrame],
        style: &WaveStyle,
        hovered: Option<usize>,
    ) {
        let lab = layout.labels;
        for (i, ch) in channels.iter().enumerate() {
            if !layout.band_visible(i) {
                continue;
            }
            let detailed =
                !style.compact_labels || hovered == Some(i) || self.selection.contains(&ch.key);
            let band = layout.bands[i];
            let row = Rect::from_x_y_ranges(lab.left() + 10.0..=lab.right() - 6.0, band.y_range());
            let lp = painter.with_clip_rect(row);
            let color = ch.color.unwrap_or_else(|| style.trace_color(i));
            // Colour chip.
            let chip = Rect::from_min_size(
                pos2(lab.left() + 3.0, band.top() + 4.0),
                vec2(3.0, (band.height() - 8.0).max(2.0)),
            );
            painter.rect_filled(
                chip,
                CornerRadius::same(2),
                if self.selection.contains(&ch.key) {
                    style.accent
                } else {
                    color.gamma_multiply(0.8)
                },
            );
            let compact = band.height() < 34.0 || !detailed;
            let name_pos = if compact {
                pos2(row.left(), band.center().y)
            } else {
                pos2(row.left(), band.top() + 4.0)
            };
            let align = if compact {
                Align2::LEFT_CENTER
            } else {
                Align2::LEFT_TOP
            };
            let name_rect = lp.text(
                name_pos,
                align,
                ch.label,
                style.label_font(),
                style.label_text,
            );
            if compact {
                continue;
            }
            // Badges.
            let mut x = row.left();
            let y = name_rect.bottom() + 3.0;
            let bfont = style.badge_font();
            let badge = |text: &str, bg: Color32, fg: Color32, x: &mut f32| {
                let r = pill(
                    &lp,
                    pos2(*x, y),
                    Align2::LEFT_TOP,
                    text,
                    bfont.clone(),
                    bg,
                    fg,
                );
                *x = r.right() + 4.0;
            };
            match &ch.content {
                RowContent::Wave => {
                    if let Some(r) = ch.badges.rate.filter(|r| r.is_finite() && *r > 0.0) {
                        let t = if (r - r.round()).abs() < 1e-6 {
                            format!("{r:.0} Hz")
                        } else {
                            format!("{r:.2} Hz")
                        };
                        badge(&t, style.badge_bg, style.badge_text, &mut x);
                    }
                    if let Some(l) = ch.badges.latency {
                        let c = style.latency_color(l);
                        badge(
                            &format!("● {}", format_duration(l.max(0.0))),
                            style.badge_bg,
                            c,
                            &mut x,
                        );
                    }
                    if let Some(f) = ch.badges.filter {
                        badge(f, style.filter_badge_bg, style.badge_text, &mut x);
                    }
                    // Scale readout at the bottom.
                    if band.height() >= 56.0
                        && let Some(fr) = frames.get(i)
                    {
                        let units = ch.badges.units.unwrap_or("");
                        lp.text(
                            pos2(row.left(), band.bottom() - 3.0),
                            Align2::LEFT_BOTTOM,
                            format!("±{} {units}", format_amplitude(fr.amp.half_range)),
                            bfont.clone(),
                            style.label_dim,
                        );
                    }
                }
                RowContent::Spectrogram(spec) => {
                    if let Some((lo, hi)) = spec.freq {
                        badge(
                            &format!(
                                "{}-{} Hz",
                                crate::spectrogram::format_freq(lo),
                                crate::spectrogram::format_freq(hi)
                            ),
                            style.badge_bg,
                            style.badge_text,
                            &mut x,
                        );
                    }
                }
                RowContent::Custom => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, PointerButton, RawInput, TouchPhase};
    use qn_core::{Phase, Trace};

    fn rect(w: f32, h: f32) -> Rect {
        Rect::from_min_size(Pos2::ZERO, vec2(w, h))
    }

    #[test]
    fn spectrogram_rows_skip_gap_and_zero_line() {
        assert!(row_draws_trace_decorations(&RowContent::Wave));
        assert!(!row_draws_trace_decorations(&RowContent::Custom));
        let row = SpectroRow {
            grid: None,
            hint: None,
            caption: None,
            db: (0.0, 1.0),
            freq: Some((0.0, 10.0)),
            colormap: ColorMap::Viridis,
            log_power: true,
        };
        assert!(!row_draws_trace_decorations(&RowContent::Spectrogram(row)));
    }

    #[test]
    fn channel_keys_are_stable_and_distinct() {
        let a = ChannelKey::of(&Nslc::new("TW", "NACB", "", "HHZ"));
        assert_eq!(a, ChannelKey::of(&Nslc::new("TW", "NACB", "--", "HHZ")));
        assert_ne!(a, ChannelKey::of(&Nslc::new("TW", "NACB", "", "HHN")));
        assert_eq!(a, ChannelKey::from_text("TW.NACB..HHZ"));
        assert_ne!(a.with_tag("bp"), a);
        assert_eq!(a.with_tag("bp"), a.with_tag("bp"));
        assert_eq!(ChannelKey::from_text(""), ChannelKey(0xcbf2_9ce4_8422_2325));
    }

    #[test]
    fn layout_splits_rect() {
        let l = StackLayout::new(rect(1000.0, 430.0), 150.0, 30.0, 4, 2.0);
        assert_eq!(
            l.plot,
            Rect::from_min_max(pos2(150.0, 0.0), pos2(1000.0, 400.0))
        );
        assert_eq!(
            l.labels,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(150.0, 400.0))
        );
        assert_eq!(
            l.axis,
            Rect::from_min_max(pos2(150.0, 400.0), pos2(1000.0, 430.0))
        );
        assert_eq!(l.bands.len(), 4);
        assert_eq!(l.bands[0].height(), 98.5);
        assert_eq!(l.bands[1].top(), 100.5);
        assert_eq!(l.bands[3].bottom(), 400.0);
        assert_eq!(l.band_at(50.0), Some(0));
        assert_eq!(l.band_at(99.5), Some(0), "gap belongs to the band above");
        assert_eq!(l.band_at(399.0), Some(3));
        assert_eq!(l.band_at(-1.0), None);
        assert_eq!(l.band_at(401.0), None);
        assert_eq!(l.insertion_slot(10.0), 0);
        assert_eq!(l.insertion_slot(60.0), 1);
        assert_eq!(l.insertion_slot(1000.0), 4);
        let empty = StackLayout::new(rect(100.0, 100.0), 500.0, 500.0, 0, 2.0);
        assert!(empty.bands.is_empty() && empty.band_at(10.0).is_none());
        assert_eq!(
            empty.labels.width(),
            50.0,
            "gutter is at most half the width"
        );
    }

    #[test]
    fn fit_compresses_then_scrolls_inside_the_rect() {
        let r = rect(1000.0, 430.0);
        // 4 bands fit: same as `new`.
        let l = StackLayout::fit(r, 150.0, 30.0, 4, 2.0, 16.0, 50.0);
        assert_eq!(l, StackLayout::new(r, 150.0, 30.0, 4, 2.0));
        assert!(!l.scrolls());
        // 20 bands: 400 / 20 = 18.1 ≥ 16, compressed but no scroll.
        let l = StackLayout::fit(r, 150.0, 30.0, 20, 2.0, 16.0, 0.0);
        assert!(!l.scrolls());
        assert!(
            l.bands
                .iter()
                .all(|b| b.height() >= 16.0 && b.height() < 42.0)
        );
        assert_eq!(l.bands[19].bottom(), 400.0);
        // 40 bands: 16 pt each, scrolled; the axis keeps its place.
        let l = StackLayout::fit(r, 150.0, 30.0, 40, 2.0, 16.0, 100.0);
        assert!(l.scrolls());
        assert_eq!(
            l.axis,
            Rect::from_min_max(pos2(150.0, 400.0), pos2(1000.0, 430.0))
        );
        assert!(l.bands.iter().all(|b| b.height() == 16.0));
        assert_eq!(l.content_height, 40.0 * 16.0 + 39.0 * 2.0);
        assert_eq!(l.scroll, 100.0);
        assert_eq!(l.bands[0].top(), -100.0);
        assert!(!l.band_visible(0) && l.band_visible(10) && !l.band_visible(39));
        assert_eq!(
            l.band_at(1.0),
            Some(5),
            "the band under the pointer, scrolled"
        );
        // Scroll is clamped to the overflow; scroll_to reveals a band.
        let max = l.content_height - 400.0;
        let end = StackLayout::fit(r, 150.0, 30.0, 40, 2.0, 16.0, 1e6);
        assert_eq!(end.scroll, max);
        assert_eq!(end.bands[39].bottom(), 400.0);
        assert_eq!(l.scroll_to(0), 0.0);
        assert_eq!(l.scroll_to(10), l.scroll, "already visible");
        assert_eq!(l.scroll_to(39), max);
    }

    #[test]
    fn many_channels_keep_the_time_axis_visible() {
        let mut h = Harness::new(40);
        let mut rects = Vec::new();
        for _ in 0..2 {
            let (rect, _) = h.frame_rect(vec![], Modifiers::NONE);
            rects.push(rect);
        }
        assert_eq!(
            rects[1],
            rect(1000.0, 600.0),
            "the widget stays in its rect"
        );
        assert_eq!(h.stack.scroll_y, 0.0);
        // The wheel over the label gutter scrolls the bands (over the plot it zooms time).
        let view = h.stack.view;
        let p = pos2(60.0, 300.0);
        h.frame_rect(vec![mv(p)], Modifiers::NONE);
        h.frame_rect(vec![mv(p), wheel(-200.0, Modifiers::NONE)], Modifiers::NONE);
        assert!(h.stack.scroll_y > 100.0, "{}", h.stack.scroll_y);
        assert_eq!(h.stack.view, view, "no time zoom");
        // Revealing the last channel scrolls to the end.
        h.stack.scroll_into_view(39);
        h.idle();
        let l = StackLayout::fit(
            rect(1000.0, 600.0),
            h.stack.style.label_width,
            h.stack.style.axis_height,
            40,
            h.stack.style.channel_gap,
            h.stack.style.channel_compact_height,
            h.stack.scroll_y,
        );
        assert_eq!(l.bands[39].bottom(), l.plot.bottom());
    }

    #[test]
    fn reorder_targets() {
        assert_eq!(StackLayout::reorder_target(0, 0), 0);
        assert_eq!(StackLayout::reorder_target(0, 2), 1);
        assert_eq!(StackLayout::reorder_target(3, 1), 1);
        assert_eq!(StackLayout::reorder_target(1, 2), 1);
    }

    #[test]
    fn selection_clicks() {
        let keys: Vec<ChannelKey> = (0..5).map(ChannelKey).collect();
        let mut sel = Vec::new();
        let mut anchor = None;
        assert!(apply_selection_click(
            &mut sel,
            &mut anchor,
            &keys,
            1,
            Modifiers::NONE
        ));
        assert_eq!(sel, vec![ChannelKey(1)]);
        assert!(
            !apply_selection_click(&mut sel, &mut anchor, &keys, 1, Modifiers::NONE),
            "no change"
        );
        assert!(apply_selection_click(
            &mut sel,
            &mut anchor,
            &keys,
            3,
            Modifiers::COMMAND
        ));
        assert_eq!(sel, vec![ChannelKey(1), ChannelKey(3)]);
        assert!(apply_selection_click(
            &mut sel,
            &mut anchor,
            &keys,
            1,
            Modifiers::CTRL
        ));
        assert_eq!(sel, vec![ChannelKey(3)]);
        assert!(apply_selection_click(
            &mut sel,
            &mut anchor,
            &keys,
            0,
            Modifiers::SHIFT
        ));
        assert_eq!(
            sel,
            (0..=1).map(ChannelKey).collect::<Vec<_>>(),
            "range from anchor 1"
        );
        assert!(
            !apply_selection_click(&mut sel, &mut anchor, &keys, 9, Modifiers::NONE),
            "out of range"
        );
    }

    #[test]
    fn stable_dt_ignores_jitter() {
        let q = quantize_dt(0.1);
        assert_eq!(stable_dt(0.1, None), q);
        assert_eq!(stable_dt(0.1 + 1e-12, Some(0.1)), 0.1);
        assert_eq!(stable_dt(0.11, Some(0.1)), quantize_dt(0.11));
        assert_eq!(stable_dt(0.1, Some(0.0)), q);
        // A one-pixel width change (800 → 801) does not pick a new column width.
        let span = 120.0;
        let a = stable_dt(span / 800.0, None);
        assert_eq!(stable_dt(span / 801.0, Some(a)), a);
        assert_eq!(quantize_dt(span / 800.0), quantize_dt(span / 801.0));
    }

    #[test]
    fn follow_mode_keeps_the_column_grid_stable() {
        // Present-day epochs: t1 - t0 jitters by an ulp (~2e-7 s) frame to frame.
        let t0 = 1_762_500_000.0;
        let mut h = Harness::at(4, t0);
        h.stack.follow = true;
        h.stack.view = TimeView::ending_at(t0 + 590.0, 300.123_456_789);
        let mut grids = Vec::new();
        for f in 0..120 {
            h.frame_with(
                vec![],
                Modifiers::NONE,
                FrameInput {
                    now: Some(t0 + 590.0 + f as f64 / 60.0 + 0.123),
                    linked_cursor: None,
                },
            );
            grids.push(h.stack.last_grid.unwrap());
        }
        assert!(
            grids.windows(2).all(|w| w[0] == w[1]),
            "grid changed while following"
        );
        assert!((h.stack.view.span() - 300.123_457).abs() < 1e-6);
        assert!((h.stack.view.t1 - (t0 + 590.0 + 119.0 / 60.0 + 0.123)).abs() < 1e-6);
    }

    #[test]
    fn live_badge_is_opt_in() {
        assert_eq!(live_badge_text(false, true), None);
        assert_eq!(live_badge_text(false, false), None);
        assert_eq!(live_badge_text(true, false), None);
        assert_eq!(live_badge_text(true, true), Some("● LIVE"));
        assert!(!WaveStack::new("t").show_live_badge);
    }

    #[test]
    fn follow_repaints_only_while_the_edge_moves() {
        use std::time::Duration;
        let d = follow_repaint_delay(Some(10.0), Some(10.5), 30.0);
        assert!(d.is_some_and(|d| (d.as_secs_f64() - 1.0 / 30.0).abs() < 1e-6));
        assert_eq!(
            follow_repaint_delay(Some(10.0), Some(10.0), 30.0),
            None,
            "idle"
        );
        assert_eq!(follow_repaint_delay(None, None, 30.0), None, "no data");
        assert!(
            follow_repaint_delay(None, Some(1.0), 30.0).is_some(),
            "first frame"
        );
        assert_eq!(
            follow_repaint_delay(Some(1.0), Some(2.0), 0.0),
            Some(Duration::from_secs(1)),
            "clamped"
        );
        // Through egui: a following stack over static data stops asking for frames.
        let mut h = Harness::new(3);
        h.stack.follow = true;
        let ask = |h: &mut Harness, now: Option<f64>| -> bool {
            h.time += 1.0;
            let input = RawInput {
                screen_rect: Some(rect(1000.0, 600.0)),
                time: Some(h.time),
                ..Default::default()
            };
            let channels: Vec<WaveChannel<'_>> = h
                .bufs
                .iter()
                .zip(&h.labels)
                .enumerate()
                .map(|(i, (b, l))| WaveChannel::new(ChannelKey(i as u64), l, b))
                .collect();
            let stack = &mut h.stack;
            let mut out = h.ctx.run_ui(input, |ui| {
                stack.show(
                    ui,
                    &channels,
                    FrameInput {
                        now,
                        linked_cursor: None,
                    },
                );
            });
            out.textures_delta.clear();
            out.viewport_output[&egui::ViewportId::ROOT].repaint_delay < Duration::from_secs(1)
        };
        // egui itself repaints during its first frames; let them pass.
        for _ in 0..4 {
            ask(&mut h, None);
        }
        assert!(!ask(&mut h, None), "data unchanged: no repaint");
        assert!(!ask(&mut h, None));
        assert!(ask(&mut h, Some(2000.0)), "the clock moved");
        assert!(ask(&mut h, Some(2000.1)));
        assert!(!ask(&mut h, Some(2000.1)));
    }

    #[test]
    fn wheel_factor_and_units() {
        assert_eq!(wheel_zoom_factor(0.0, 1.0), 1.0);
        assert!(wheel_zoom_factor(40.0, 1.0) > 1.1);
        assert!((wheel_zoom_factor(40.0, 1.0) * wheel_zoom_factor(-40.0, 1.0) - 1.0).abs() < 1e-12);
        assert!(wheel_zoom_factor(40.0, 2.0) > wheel_zoom_factor(40.0, 1.0));
        assert_eq!(
            wheel_points(MouseWheelUnit::Line, vec2(0.0, 1.0), 300.0),
            vec2(0.0, 40.0)
        );
        assert_eq!(
            wheel_points(MouseWheelUnit::Page, vec2(0.0, 1.0), 300.0),
            vec2(0.0, 300.0)
        );
        assert_eq!(
            wheel_points(MouseWheelUnit::Point, vec2(2.0, 1.0), 300.0),
            vec2(2.0, 1.0)
        );
    }

    // ---- interaction tests through a real egui context ----

    struct Harness {
        ctx: Context,
        time: f64,
        stack: WaveStack,
        bufs: Vec<TraceBuffer>,
        picks: Vec<Vec<Pick>>,
        labels: Vec<String>,
    }

    impl Harness {
        fn new(n: usize) -> Self {
            Self::at(n, 1000.0)
        }

        /// `n` channels of 600 s at 100 Hz starting at `t0`; view = first 100 s.
        fn at(n: usize, t0: f64) -> Self {
            let mut bufs = Vec::new();
            for c in 0..n {
                let mut b = TraceBuffer::new(None);
                let data: Vec<f32> = (0..60_000)
                    .map(|i| ((i as f32) * 0.05 + c as f32).sin() * 100.0)
                    .collect();
                b.insert(Trace::new(
                    Nslc::new("XX", &format!("S{c}"), "", "HHZ"),
                    t0,
                    100.0,
                    data,
                ));
                bufs.push(b);
            }
            let mut stack = WaveStack::new("test");
            stack.backend = RenderBackend::Cpu;
            stack.view = TimeView::new(t0, t0 + 100.0);
            Self {
                ctx: Context::default(),
                time: 0.0,
                stack,
                bufs,
                picks: vec![Vec::new(); n],
                labels: (0..n).map(|c| format!("XX.S{c}..HHZ")).collect(),
            }
        }

        /// Runs one frame with `events`, returns the widget's events and hover.
        fn frame(
            &mut self,
            events: Vec<Event>,
            modifiers: Modifiers,
        ) -> (Vec<WaveEvent>, Option<WaveHover>) {
            self.frame_with(events, modifiers, FrameInput::default())
        }

        fn frame_with(
            &mut self,
            events: Vec<Event>,
            modifiers: Modifiers,
            frame_input: FrameInput,
        ) -> (Vec<WaveEvent>, Option<WaveHover>) {
            self.time += 1.0 / 60.0;
            let mut all = vec![Event::ModifiersChanged(modifiers)];
            all.extend(events);
            let input = RawInput {
                screen_rect: Some(rect(1000.0, 600.0)),
                time: Some(self.time),
                events: all,
                ..Default::default()
            };
            let mut result = (Vec::new(), None);
            let channels: Vec<WaveChannel<'_>> = self
                .bufs
                .iter()
                .zip(&self.labels)
                .zip(&self.picks)
                .enumerate()
                .map(|(i, ((b, l), p))| WaveChannel::new(ChannelKey(i as u64), l, b).picks(p))
                .collect();
            let stack = &mut self.stack;
            self.ctx
                .run_ui(input, |ui| {
                    let r = stack.show(ui, &channels, frame_input);
                    result = (r.events, r.hover);
                })
                .drop_without_applying_deltas();
            result
        }

        fn idle(&mut self) {
            self.frame(vec![], Modifiers::NONE);
        }

        /// One frame; returns the widget's rect and events.
        fn frame_rect(
            &mut self,
            events: Vec<Event>,
            modifiers: Modifiers,
        ) -> (Rect, Vec<WaveEvent>) {
            self.time += 1.0 / 60.0;
            let mut all = vec![Event::ModifiersChanged(modifiers)];
            all.extend(events);
            let input = RawInput {
                screen_rect: Some(rect(1000.0, 600.0)),
                time: Some(self.time),
                events: all,
                ..Default::default()
            };
            let channels: Vec<WaveChannel<'_>> = self
                .bufs
                .iter()
                .zip(&self.labels)
                .enumerate()
                .map(|(i, (b, l))| WaveChannel::new(ChannelKey(i as u64), l, b))
                .collect();
            let stack = &mut self.stack;
            let mut out = (Rect::NOTHING, Vec::new());
            self.ctx
                .run_ui(input, |ui| {
                    let r = stack.show(ui, &channels, FrameInput::default());
                    out = (r.response.rect, r.events);
                })
                .drop_without_applying_deltas();
            out
        }

        fn apply_picks(&mut self, events: &[WaveEvent]) {
            for e in events {
                if let WaveEvent::Pick { action, .. } = e {
                    match *action {
                        PickAction::Place {
                            channel,
                            phase,
                            time,
                        } => self.picks[channel].push(Pick::manual(
                            Nslc::new("XX", "S", "", "HHZ"),
                            phase,
                            time,
                        )),
                        PickAction::Move { target, time } => {
                            self.picks[target.channel][target.index].time = time
                        }
                        PickAction::Delete { target } => {
                            self.picks[target.channel].remove(target.index);
                        }
                        PickAction::SetPolarity { target, polarity } => {
                            self.picks[target.channel][target.index].polarity = polarity
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn mv(p: Pos2) -> Event {
        Event::PointerMoved(p)
    }

    fn btn(p: Pos2, button: PointerButton, pressed: bool, modifiers: Modifiers) -> Event {
        Event::PointerButton {
            pos: p,
            button,
            pressed,
            modifiers,
        }
    }

    fn key(k: Key) -> Event {
        Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn wheel(dy: f32, modifiers: Modifiers) -> Event {
        Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0.0, dy),
            phase: TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers,
        }
    }

    /// Plot x for a time in the harness layout (plot spans 150..1000 px at 1 ppp).
    fn x_of(h: &Harness, t: f64) -> f32 {
        let l = StackLayout::new(
            rect(1000.0, 600.0),
            h.stack.style.label_width,
            h.stack.style.axis_height,
            h.bufs.len(),
            h.stack.style.channel_gap,
        );
        TimeTransform::new(h.stack.view, l.plot.left(), l.plot.right()).time_to_x(t)
    }

    #[test]
    fn wheel_zooms_about_cursor_and_shift_wheel_sets_gain() {
        let mut h = Harness::new(3);
        h.idle();
        let p = pos2(x_of(&h, 1025.0), 100.0);
        h.frame(vec![mv(p)], Modifiers::NONE);
        let (ev, hover) = h.frame(vec![mv(p), wheel(100.0, Modifiers::NONE)], Modifiers::NONE);
        let v = h.stack.view;
        assert!(v.span() < 100.0, "zoomed in: {v:?}");
        assert!(
            (v.fraction(1025.0) - 0.25).abs() < 1e-3,
            "cursor time stays put"
        );
        assert!(ev.iter().any(|e| matches!(
            e,
            WaveEvent::ViewChanged {
                cause: ViewCause::Zoom,
                ..
            }
        )));
        let hv = hover.unwrap();
        assert_eq!(hv.channel, 0);
        assert!((hv.time - 1025.0).abs() < 0.2);
        assert!(hv.value.is_some());
        let (ev, _) = h.frame(
            vec![mv(p), wheel(100.0, Modifiers::SHIFT)],
            Modifiers::SHIFT,
        );
        assert!(h.stack.gain > 1.0);
        assert!(ev.iter().any(|e| matches!(e, WaveEvent::GainChanged(_))));
        assert_eq!(h.stack.view, v, "gain does not zoom");
    }

    #[test]
    fn drag_pans_and_leaves_follow() {
        let mut h = Harness::new(2);
        h.stack.follow = true;
        h.idle();
        let span = h.stack.view.span();
        assert!(
            (h.stack.view.t1 - 1600.0).abs() < 1e-6,
            "follow puts the newest data at the right edge"
        );
        let a = pos2(600.0, 100.0);
        h.frame(
            vec![mv(a), btn(a, PointerButton::Primary, true, Modifiers::NONE)],
            Modifiers::NONE,
        );
        let mut all = Vec::new();
        for k in 1..=10 {
            let (ev, _) = h.frame(vec![mv(a + vec2(10.0 * k as f32, 0.0))], Modifiers::NONE);
            all.extend(ev);
        }
        let (ev, _) = h.frame(
            vec![btn(
                a + vec2(100.0, 0.0),
                PointerButton::Primary,
                false,
                Modifiers::NONE,
            )],
            Modifiers::NONE,
        );
        all.extend(ev);
        assert!(all.contains(&WaveEvent::FollowChanged(false)));
        assert!(!h.stack.follow);
        assert!((h.stack.view.span() - span).abs() < 1e-9);
        assert!(
            h.stack.view.t1 < 1600.0 - 5.0,
            "dragged right = earlier: {:?}",
            h.stack.view
        );
    }

    #[test]
    fn box_zoom_with_shift_drag() {
        let mut h = Harness::new(2);
        h.idle();
        let (a, b) = (pos2(x_of(&h, 1020.0), 100.0), pos2(x_of(&h, 1040.0), 100.0));
        h.frame(
            vec![
                mv(a),
                btn(a, PointerButton::Primary, true, Modifiers::SHIFT),
            ],
            Modifiers::SHIFT,
        );
        for k in 1..=8 {
            h.frame(vec![mv(a.lerp(b, k as f32 / 8.0))], Modifiers::SHIFT);
        }
        let (ev, _) = h.frame(
            vec![btn(b, PointerButton::Primary, false, Modifiers::SHIFT)],
            Modifiers::SHIFT,
        );
        assert!(
            ev.iter().any(|e| matches!(
                e,
                WaveEvent::ViewChanged {
                    cause: ViewCause::BoxZoom,
                    ..
                }
            )),
            "{ev:?}"
        );
        assert!(
            (h.stack.view.t0 - 1020.0).abs() < 0.3 && (h.stack.view.t1 - 1040.0).abs() < 0.3,
            "{:?}",
            h.stack.view
        );
    }

    #[test]
    fn keyboard_picking_round_trip() {
        let mut h = Harness::new(3);
        h.idle();
        // Hover channel 1 at t = 1050 and press P.
        let p = pos2(x_of(&h, 1050.0), 250.0);
        h.frame(vec![mv(p)], Modifiers::NONE);
        let (ev, _) = h.frame(vec![mv(p), key(Key::P)], Modifiers::NONE);
        let place = ev.iter().find_map(|e| match e {
            WaveEvent::Pick {
                key,
                action:
                    PickAction::Place {
                        channel,
                        phase,
                        time,
                    },
            } => Some((*key, *channel, *phase, *time)),
            _ => None,
        });
        let (k, ch, phase, t) = place.expect("place event");
        assert_eq!((k, ch, phase), (ChannelKey(1), 1, Phase::P));
        assert!((t - 1050.0).abs() < 0.2);
        h.apply_picks(&ev);
        h.idle();
        assert_eq!(
            h.stack.picker.selected(),
            Some(crate::picking::PickTarget {
                channel: 1,
                index: 0
            })
        );
        // U sets polarity on the selected pick.
        let (ev, _) = h.frame(vec![mv(p), key(Key::U)], Modifiers::NONE);
        h.apply_picks(&ev);
        assert_eq!(h.picks[1][0].polarity, qn_core::Polarity::Up);
        // Drag the marker 50 px to the right.
        let m = pos2(x_of(&h, h.picks[1][0].time), 250.0);
        h.frame(
            vec![mv(m), btn(m, PointerButton::Primary, true, Modifiers::NONE)],
            Modifiers::NONE,
        );
        let view_before = h.stack.view;
        let mut all = Vec::new();
        for k in 1..=5 {
            let (ev, _) = h.frame(vec![mv(m + vec2(10.0 * k as f32, 0.0))], Modifiers::NONE);
            all.extend(ev);
        }
        let (ev, _) = h.frame(
            vec![btn(
                m + vec2(50.0, 0.0),
                PointerButton::Primary,
                false,
                Modifiers::NONE,
            )],
            Modifiers::NONE,
        );
        all.extend(ev);
        assert_eq!(h.stack.view, view_before, "a marker drag does not pan");
        let moved = all.iter().find_map(|e| match e {
            WaveEvent::Pick {
                action: PickAction::Move { time, .. },
                ..
            } => Some(*time),
            _ => None,
        });
        let dt = 50.0 * h.stack.view.span() / 850.0;
        assert!((moved.expect("move") - (t + dt)).abs() < 0.05);
        h.apply_picks(&all);
        // Delete removes it.
        let (ev, _) = h.frame(vec![mv(p), key(Key::Delete)], Modifiers::NONE);
        h.apply_picks(&ev);
        assert!(h.picks[1].is_empty());
    }

    #[test]
    fn label_clicks_select_and_drag_reorders() {
        let mut h = Harness::new(4);
        h.idle();
        let l = StackLayout::new(
            rect(1000.0, 600.0),
            h.stack.style.label_width,
            h.stack.style.axis_height,
            4,
            h.stack.style.channel_gap,
        );
        let p = pos2(60.0, l.bands[2].center().y);
        h.frame(vec![mv(p)], Modifiers::NONE);
        h.frame(
            vec![btn(p, PointerButton::Primary, true, Modifiers::NONE)],
            Modifiers::NONE,
        );
        let (ev, _) = h.frame(
            vec![btn(p, PointerButton::Primary, false, Modifiers::NONE)],
            Modifiers::NONE,
        );
        assert!(
            ev.contains(&WaveEvent::SelectionChanged(vec![ChannelKey(2)])),
            "{ev:?}"
        );
        assert_eq!(h.stack.selection(), &[ChannelKey(2)]);
        // Drag channel 0's label below channel 2.
        let a = pos2(60.0, l.bands[0].center().y);
        let b = pos2(60.0, l.bands[2].center().y + 5.0);
        for _ in 0..30 {
            h.idle(); // let the double-click window pass
        }
        h.frame(
            vec![mv(a), btn(a, PointerButton::Primary, true, Modifiers::NONE)],
            Modifiers::NONE,
        );
        for k in 1..=10 {
            h.frame(vec![mv(a.lerp(b, k as f32 / 10.0))], Modifiers::NONE);
        }
        let (ev, _) = h.frame(
            vec![btn(b, PointerButton::Primary, false, Modifiers::NONE)],
            Modifiers::NONE,
        );
        assert!(
            ev.contains(&WaveEvent::Reorder { from: 0, to: 2 }),
            "{ev:?}"
        );
    }

    #[test]
    fn double_click_resets_and_keys_toggle_follow() {
        let mut h = Harness::new(2);
        h.stack.gain = 3.0;
        h.idle();
        let p = pos2(500.0, 100.0);
        h.frame(vec![mv(p)], Modifiers::NONE);
        let mut all = Vec::new();
        for pressed in [true, false, true, false] {
            let (ev, _) = h.frame(
                vec![btn(p, PointerButton::Primary, pressed, Modifiers::NONE)],
                Modifiers::NONE,
            );
            all.extend(ev);
        }
        assert!(
            all.iter().any(|e| matches!(
                e,
                WaveEvent::ViewChanged {
                    cause: ViewCause::Reset,
                    ..
                }
            )),
            "{all:?}"
        );
        assert_eq!(h.stack.gain, 1.0);
        assert!((h.stack.view.t0 - 1000.0).abs() < 1e-6 && (h.stack.view.t1 - 1600.0).abs() < 1e-6);
        let (ev, _) = h.frame(vec![mv(p), key(Key::F)], Modifiers::NONE);
        assert!(ev.contains(&WaveEvent::FollowChanged(true)));
        let (ev, _) = h.frame(vec![mv(p), key(Key::Equals)], Modifiers::NONE);
        assert!(ev.contains(&WaveEvent::GainChanged(1.25)));
        let (ev, _) = h.frame(vec![mv(p), key(Key::ArrowLeft)], Modifiers::NONE);
        assert!(ev.contains(&WaveEvent::FollowChanged(false)));
    }

    #[test]
    fn empty_and_gappy_channels_do_not_panic() {
        let mut h = Harness::new(0);
        h.idle();
        let mut h = Harness::new(2);
        h.bufs[1] = TraceBuffer::new(None);
        h.bufs[0].insert(Trace::new(
            Nslc::default(),
            2000.0,
            100.0,
            vec![f32::NAN; 100],
        ));
        h.stack.view = TimeView::new(990.0, 2010.0);
        h.idle();
        // Extreme zoom in and out.
        h.stack.view = TimeView::new(1000.0, 1000.02);
        h.idle();
        h.stack.view = TimeView::new(0.0, 1e9);
        h.idle();
        assert!(h.stack.memory_bytes() > 0);
        h.stack.clear_caches();
        assert_eq!(h.stack.memory_bytes(), 0);
    }

    #[test]
    fn a_loading_note_covers_the_left_half_of_the_plot() {
        let span = note_x_span(0.0, 100.0, 10.0, 200.0, 0.0, 50.0).unwrap();
        assert!((span.0 - 10.0).abs() < 1e-3);
        assert!((span.1 - 110.0).abs() < 1e-3);
        assert!(note_x_span(0.0, 100.0, 0.0, 100.0, -40.0, -1.0).is_none());
    }

    #[test]
    fn instances_switch_between_columns_and_lines() {
        let mut h = Harness::new(1);
        let ch = [WaveChannel::new(ChannelKey(0), "a", &h.bufs[0])];
        let layout = StackLayout::new(rect(1000.0, 300.0), 150.0, 26.0, 1, 2.0);
        let style = WaveStyle::default();
        // 100 s over 850 px at 100 Hz: ~12 samples per column → one bar per column.
        h.stack.view = TimeView::new(1000.0, 1100.0);
        let (inst, frames) = h.stack.build_instances(&ch, &layout, 1.0, &style, 0.0);
        assert!(inst.len() >= 850 && inst.len() <= 900, "{}", inst.len());
        assert!(inst.iter().all(|i| i.p0[0] == i.p1[0]), "vertical bars");
        assert_eq!(frames.len(), 1);
        // 2 s over 850 px: < 1 sample per px → polyline through 201 samples.
        h.stack.view = TimeView::new(1000.0, 1002.0);
        let (inst, _) = h.stack.build_instances(&ch, &layout, 1.0, &style, 0.0);
        assert!(
            (199..=210).contains(&inst.iter().filter(|i| i.p0 != i.p1).count()),
            "{}",
            inst.len()
        );
        // HiDPI doubles the columns.
        h.stack.view = TimeView::new(1000.0, 1100.0);
        let (inst2, _) = h.stack.build_instances(&ch, &layout, 2.0, &style, 0.0);
        assert!(inst2.len() >= 1600, "{}", inst2.len());
        assert!(
            inst2
                .iter()
                .all(|i| i.p0[1] >= 0.0 && i.p1[1] <= 2.0 * 274.0 + 4.0)
        );
    }

    #[test]
    fn a_custom_row_adds_no_trace_and_a_spectrogram_row_keeps_the_band() {
        let mut h = Harness::new(2);
        h.stack.view = TimeView::new(1000.0, 1100.0);
        let layout = StackLayout::new(rect(1000.0, 300.0), 150.0, 26.0, 2, 2.0);
        let style = WaveStyle::default();
        let wave = WaveChannel::new(ChannelKey(0), "wave", &h.bufs[0]);
        let custom = WaveChannel::new(ChannelKey(1), "spec", &h.bufs[1]).custom();
        let (only, frames) =
            h.stack
                .build_instances(std::slice::from_ref(&wave), &layout, 1.0, &style, 0.0);
        let mixed = [
            wave,
            custom,
            WaveChannel::new(ChannelKey(2), "gram", &h.bufs[0]).spectrogram(SpectroRow {
                grid: None,
                hint: Some("computing"),
                caption: None,
                db: (20.0, 120.0),
                freq: Some((0.0, 25.0)),
                colormap: crate::ColorMap::Viridis,
                log_power: true,
            }),
        ];
        let layout3 = StackLayout::new(rect(1000.0, 400.0), 150.0, 26.0, 3, 2.0);
        let (inst, frames3) = h.stack.build_instances(&mixed, &layout3, 1.0, &style, 0.0);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames3.len(), 3);
        assert_eq!(
            inst.len(),
            only.len(),
            "only the waveform row emits segments"
        );
        h.idle();
    }

    /// Min/max of `samples` (100 Hz, starting at 0) inside `[a, b)`.
    fn span_minmax(samples: &[f32], a: f64, b: f64) -> Option<(f32, f32)> {
        let i0 = (a * 100.0).floor().max(0.0) as usize;
        let i1 = (b * 100.0).ceil().max(0.0) as usize;
        let mut lo = f32::MAX;
        let mut hi = f32::MIN;
        for v in samples.iter().take(i1.min(samples.len())).skip(i0) {
            lo = lo.min(*v);
            hi = hi.max(*v);
        }
        (lo <= hi).then_some((lo, hi))
    }

    /// y of a window-locked column (the previous binning) at absolute time `t`.
    fn legacy_y(
        samples: &[f32],
        view: TimeView,
        width: f64,
        t: f64,
        y_center: f32,
        half_px: f32,
    ) -> Option<(f32, f32)> {
        let dt = view.span() / width;
        let c = ((t - view.t0) / dt).floor();
        let (lo, hi) = span_minmax(samples, view.t0 + c * dt, view.t0 + (c + 1.0) * dt)?;
        let (vlo, vhi) = span_minmax(samples, view.t0, view.t1)?;
        let center = 0.5 * (vlo as f64 + vhi as f64);
        let half = (0.5 * (vhi as f64 - vlo as f64)).max(1e-6);
        let y = |v: f32| (y_center as f64 - (v as f64 - center) / half * half_px as f64) as f32;
        Some((y(lo).min(y(hi)), y(lo).max(y(hi))))
    }

    #[test]
    fn streamed_frames_keep_trace_pixels() {
        // 100 Hz sine, full scale in every 20 s window. Each frame appends a packet
        // and the view scrolls by 1/60 s — a fraction of a column, which is what
        // made window-locked bins shimmer.
        let rate = 100.0;
        let amp = 1000.0_f32;
        let mut samples: Vec<f32> = (0..6_000)
            .map(|i| ((i as f64 / rate) * 3.0).sin() as f32 * amp)
            .collect();
        let nslc = Nslc::new("TW", "NACB", "", "BHZ");
        let mut buf = TraceBuffer::new(None);
        buf.insert(Trace::new(nslc.clone(), 0.0, rate, samples.clone()));
        let layout = StackLayout::new(rect(1000.0, 300.0), 150.0, 26.0, 1, 2.0);
        let style = WaveStyle::default();
        let mut gpu = WaveStack::new("flicker-gpu");
        let mut cpu = WaveStack::new("flicker-cpu");
        cpu.backend = RenderBackend::Cpu;
        let span = 20.0;
        for s in [&mut gpu, &mut cpu] {
            s.view = TimeView::new(10.0, 10.0 + span);
            s.demean = false;
        }
        let band = layout.bands[0];
        let pad = style.band_padding.min(band.height() * 0.25);
        let half_px = (band.height() * 0.5 - pad).max(1.0);
        let y_center = band.center().y;
        let width = layout.plot.width() as f64;
        let mut prev_bars: Vec<(f64, f32, f32)> = Vec::new();
        let mut prev_old: Vec<(f64, f32, f32)> = Vec::new();
        let mut new_diff = 0.0_f32;
        let mut old_diff = 0.0_f32;
        let mut scale_jumps = 0;
        let mut prev_half: Option<f64> = None;
        for frame in 0..120 {
            for stack in [&mut gpu, &mut cpu] {
                let ch = [WaveChannel::new(ChannelKey(1), "TW.NACB..BHZ", &buf)];
                let (inst, frames) =
                    stack.build_instances(&ch, &layout, 1.0, &style, stack.view.t1);
                assert!(!inst.is_empty(), "frame {frame} drew a blank row");
                let mesh = crate::geometry::instances_to_mesh(&inst, 1.0);
                assert!(
                    !mesh.vertices.is_empty(),
                    "CPU mesh dropped the trace on frame {frame}"
                );
                let (iy0, iy1) = inst.iter().fold((f32::MAX, f32::MIN), |(a, b), s| {
                    (a.min(s.p0[1]).min(s.p1[1]), b.max(s.p0[1]).max(s.p1[1]))
                });
                let (my0, my1) = mesh
                    .vertices
                    .iter()
                    .fold((f32::MAX, f32::MIN), |(a, b), v| {
                        (a.min(v.pos.y), b.max(v.pos.y))
                    });
                assert!(
                    (iy0 - my0).abs() < 1.0 && (iy1 - my1).abs() < 1.0,
                    "CPU and GPU geometry diverged"
                );
                if stack.backend == RenderBackend::Gpu {
                    let half = frames[0].amp.half_range;
                    if let Some(p) = prev_half
                        && (half - p).abs() > 0.02 * p
                    {
                        scale_jumps += 1;
                    }
                    prev_half = Some(half);
                    let dt = stack.last_grid.map(|g| g.dt).unwrap_or(span / width);
                    let bars: Vec<(f64, f32, f32)> = inst
                        .iter()
                        .filter(|s| (s.p0[0] - s.p1[0]).abs() < 0.5)
                        .map(|s| {
                            let t = stack.view.t0
                                + (s.p0[0] as f64 - layout.plot.left() as f64) / width * span;
                            (t, s.p0[1].min(s.p1[1]), s.p0[1].max(s.p1[1]))
                        })
                        .collect();
                    let old: Vec<(f64, f32, f32)> = (0..16)
                        .map(|i| {
                            let t = 14.0 + i as f64;
                            let y = legacy_y(&samples, stack.view, width, t, y_center, half_px)
                                .unwrap_or((0.0, 0.0));
                            (t, y.0, y.1)
                        })
                        .collect();
                    if frame > 0 {
                        for (t, y0, y1) in &bars {
                            if *t < stack.view.t0 + 2.0 * dt || *t > stack.view.t1 - 2.0 * dt {
                                continue;
                            }
                            if let Some((pt, py0, py1)) = prev_bars
                                .iter()
                                .min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs()))
                                && (pt - t).abs() < dt * 0.51
                            {
                                new_diff = new_diff.max((y0 - py0).abs()).max((y1 - py1).abs());
                            }
                        }
                        for (t, y0, y1) in &old {
                            if let Some((pt, py0, py1)) = prev_old
                                .iter()
                                .min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs()))
                                && (pt - t).abs() < 0.05
                            {
                                old_diff = old_diff.max((y0 - py0).abs()).max((y1 - py1).abs());
                            }
                        }
                    }
                    prev_bars = bars;
                    prev_old = old;
                }
            }
            let end = buf.end().unwrap();
            let extra: Vec<f32> = (0..4)
                .map(|i| ((end + i as f64 / rate) * 3.0).sin() as f32 * amp)
                .collect();
            samples.extend_from_slice(&extra);
            buf.insert(Trace::new(nslc.clone(), end, rate, extra));
            for s in [&mut gpu, &mut cpu] {
                s.view = TimeView::new(s.view.t0 + 1.0 / 60.0, s.view.t1 + 1.0 / 60.0);
            }
        }
        eprintln!(
            "flicker frame-diff px: window-locked bins {old_diff:.2}, anchored columns + held scale {new_diff:.2}; auto-scale jumps >2% on stationary sine: {scale_jumps}"
        );
        assert!(
            new_diff <= 1.0,
            "trace pixels moved {new_diff:.2} px between frames (legacy binning moved {old_diff:.2} px)"
        );
        assert_eq!(scale_jumps, 0, "stationary sine retuned the scale");
        assert!(
            old_diff > 1.0,
            "the legacy measurement should still show the shimmer this fixes"
        );
    }
}
