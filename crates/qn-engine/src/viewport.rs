//! Viewports: which channels are on screen, and the time window each one uses.
//!
//! The engine derives [`VisibleWindow`]s from these. A live window ends at the
//! clock's now. A fixed window that would end later is shifted back, keeping
//! its span, so nothing asks for samples past now.
//!
//! Wave rows fetch that window plus about one screen of margin. Spectrogram
//! rows fetch the same window widened by 8 s on each side, still clamped to
//! now. Spectra rows fetch the view itself. A particle-motion row fetches its
//! Z, N and E components over the view, shortened to the newest 300 s. The
//! wave filter applies only to wave rows.

use qn_core::{Epoch, Nslc, TraceBuffer};
use serde::{Deserialize, Serialize};

use crate::frame::FreqTick;
use crate::pyramid::{ColumnGrid, EnvelopeCache, MinMaxPyramid, RangeStats};
use crate::scale::{AmplitudeScale, AmplitudeTransform, HeldRange, ScaleInputs};
use crate::spectro::{PayloadChoice, SpectroCache};
use crate::store::{ChannelStore, VisibleWindow};
use crate::time_axis::{DisplayTz, TickConfig, TimeView, ViewLimits, time_ticks};

/// Relative step of the column-width ladder (one 48th of an octave, about 1.5%).
const DT_LADDER: f64 = std::f64::consts::LN_2 / 48.0;

/// Viewport identifier. The same string is the [`VisibleWindow::viewer`].
pub type ViewportId = String;

/// What a row will draw. Spectra and particle motion carry their own axes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowKind {
    #[default]
    Wave,
    Spectrogram,
    Spectra,
    ParticleMotion,
}

/// One row. Further view types hang off [`RowKind`] without changing the command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowSpec {
    pub nslc: Nslc,
    pub kind: RowKind,
}

/// The time span a viewport follows.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TimeWindow {
    /// `[now - span_s, now]`. `span_s` stays put as the clock moves.
    Live { span_s: f64 },
    /// `[t0, t1]` in UTC epoch seconds. Clamped so `t1 ≤ now`.
    Fixed { t0: Epoch, t1: Epoch },
}

/// Presets applied before a wave row is drawn. `None` keeps the raw samples.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaveFilter {
    #[default]
    None,
    /// 1 Hz high-pass, Butterworth order 4, causal.
    Highpass,
    /// 1–10 Hz band-pass, Butterworth order 4, causal.
    Bandpass,
}

/// Options the frame renderer reads. Ticks use the UTC offset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DisplayOptions {
    /// Seconds east of UTC. `0` is UTC. No daylight-saving rules.
    pub utc_offset_secs: i32,
    /// Missing on older clients, which means [`WaveFilter::None`].
    #[serde(default)]
    pub filter: WaveFilter,
    /// Plot width in CSS pixels. Tick spacing uses this when it is greater
    /// than 0; otherwise ticks use [`ViewportSpec::px_width`].
    #[serde(default)]
    pub axis_px_width: f32,
}

/// One on-screen waveform stack.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewportSpec {
    pub id: ViewportId,
    pub rows: Vec<RowSpec>,
    pub window: TimeWindow,
    pub px_width: f32,
    pub display: DisplayOptions,
}

/// How a row is packed into a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrawMode {
    /// Envelope columns on the absolute grid.
    Columns,
    /// One point per sample. Used when a column is narrower than one sample.
    Polyline,
    /// Spectrogram columns. The payload lives in [`SpectroDraw`].
    Spectrogram,
    /// Spectra or particle-motion polyline. The payload lives in [`XyDraw`].
    Xy,
}

/// Spectrogram columns for one row. `values` is the cached grid, bottom bin first.
#[derive(Clone, Debug)]
pub(crate) struct SpectroDraw {
    pub k0: i64,
    pub dt: f64,
    pub bins: u32,
    pub f_max: f64,
    pub db_min: f32,
    pub db_max: f32,
    pub freq_ticks: Vec<FreqTick>,
    /// Cached column count. Present even when `values` is empty.
    pub cols: u32,
    /// Column-major samples. Filled only when this frame sends the payload.
    pub values: Vec<f32>,
    pub has_payload: bool,
}

/// One row after a draw. `lo_hi` is the cached column range, wider than the view.
#[derive(Clone, Debug)]
pub(crate) struct RowDraw {
    pub nslc: Nslc,
    pub mode: DrawMode,
    pub dt: f64,
    /// First cached column. Column `k` covers `[k·dt, (k+1)·dt)`.
    pub k0: i64,
    pub lo_hi: Vec<(i64, f32, f32)>,
    /// `(time, value)` when [`DrawMode::Polyline`].
    pub points: Vec<(f64, f32)>,
    /// Columns computed by this draw (0 when a scroll stays inside the margin).
    pub recomputed: usize,
    pub y_min: f64,
    pub y_max: f64,
    /// True while the auto-scale is easing toward a smaller range.
    pub easing: bool,
    pub spectro: Option<SpectroDraw>,
    pub xy: Option<XyDraw>,
}

/// Spectra or particle-motion polyline for one row.
#[derive(Clone, Debug)]
pub(crate) struct XyDraw {
    pub meta: crate::frame::XyMeta,
    pub points: Vec<f32>,
}

/// One viewport after a draw.
#[derive(Clone, Debug)]
pub(crate) struct ViewportDraw {
    pub id: ViewportId,
    pub view: TimeView,
    pub dt: f64,
    pub rows: Vec<RowDraw>,
    pub ticks: Vec<TickMark>,
}

/// One time-axis tick. `t` is UTC epoch seconds and is never past now.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TickMark {
    pub t: Epoch,
    pub major: bool,
    pub label: Option<String>,
}

#[derive(Debug)]
struct RowCache {
    nslc: Nslc,
    kind: RowKind,
    pyramid: MinMaxPyramid,
    env: EnvelopeCache,
    held: HeldRange,
    last_half: Option<f64>,
    spectro: SpectroCache,
    xy: crate::xy::XyCache,
}

impl RowCache {
    fn new(row: &RowSpec) -> Self {
        Self {
            nslc: row.nslc.clone(),
            kind: row.kind,
            pyramid: MinMaxPyramid::new(),
            env: EnvelopeCache::new(),
            held: HeldRange::default(),
            last_half: None,
            spectro: SpectroCache::new(),
            xy: crate::xy::XyCache::new(),
        }
    }
}

#[derive(Debug)]
struct Slot {
    spec: ViewportSpec,
    rows: Vec<RowCache>,
    dt: Option<f64>,
    spec_dirty: bool,
    last_emit: Option<Epoch>,
    emitted_view: Option<TimeView>,
    pending_emit: bool,
    easing: bool,
}

/// The viewports the engine is tracking. The actor is the only writer.
#[derive(Debug, Default)]
pub(crate) struct Viewports {
    slots: Vec<Slot>,
    /// Sample ranges inserted since the last [`Viewports::draw`].
    pending: Vec<(Nslc, Epoch, Epoch)>,
    coverage_pending: bool,
    event_pending: bool,
}

impl Viewports {
    pub(crate) fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Inserts or replaces `spec`. Returns false when the spec cannot be drawn.
    pub(crate) fn set(&mut self, spec: ViewportSpec) -> bool {
        if !spec_ok(&spec) {
            return false;
        }
        if let Some(slot) = self.slots.iter_mut().find(|s| s.spec.id == spec.id) {
            let filter_changed = slot.spec.display.filter != spec.display.filter;
            let jumped = window_jumped(slot, spec.window);
            let mut old = std::mem::take(&mut slot.rows);
            slot.rows = spec
                .rows
                .iter()
                .map(|row| {
                    old.iter()
                        .position(|c| c.nslc == row.nslc && c.kind == row.kind)
                        .map(|i| old.swap_remove(i))
                        .unwrap_or_else(|| RowCache::new(row))
                })
                .collect();
            slot.spec = spec;
            if jumped {
                for row in &mut slot.rows {
                    row.held = HeldRange::default();
                    row.last_half = None;
                }
            }
            if filter_changed {
                for row in &mut slot.rows {
                    row.env = EnvelopeCache::new();
                }
            }
            slot.spec_dirty = true;
        } else {
            let rows = spec.rows.iter().map(RowCache::new).collect();
            self.slots.push(Slot {
                spec,
                rows,
                dt: None,
                spec_dirty: true,
                last_emit: None,
                emitted_view: None,
                pending_emit: false,
                easing: false,
            });
        }
        true
    }

    pub(crate) fn remove(&mut self, id: &str) -> bool {
        let before = self.slots.len();
        self.slots.retain(|s| s.spec.id != id);
        self.slots.len() != before
    }

    pub(crate) fn resolved(&self, id: &str, now: Epoch) -> Option<TimeView> {
        let slot = self.slots.iter().find(|s| s.spec.id == id)?;
        resolve_window(slot.spec.window, now)
    }

    /// Fetch windows for every row. Wave rows add about one screen of margin.
    /// Spectrogram rows are already widened by 8 s and are not padded again.
    /// A particle-motion row emits one window for each of Z, N and E.
    /// Every window still ends at or before `now`.
    pub(crate) fn visible_windows(&self, now: Epoch) -> Vec<VisibleWindow> {
        let mut out = Vec::new();
        for slot in &self.slots {
            let Some(view) = resolve_window(slot.spec.window, now) else {
                continue;
            };
            for row in &slot.spec.rows {
                let span = row_window(row.kind, view);
                let push = |out: &mut Vec<VisibleWindow>, nslc: &Nslc, t0: Epoch, t1: Epoch| {
                    out.push(VisibleWindow {
                        viewer: slot.spec.id.clone(),
                        nslc: nslc.clone(),
                        t0,
                        t1: t1.min(now),
                    });
                };
                match row.kind {
                    RowKind::Wave => {
                        let padded = pad_time(span);
                        push(&mut out, &row.nslc, padded.t0, padded.t1);
                    }
                    RowKind::Spectrogram | RowKind::Spectra => {
                        push(&mut out, &row.nslc, span.t0, span.t1);
                    }
                    RowKind::ParticleMotion => {
                        for nslc in crate::xy::candidates(&row.nslc) {
                            push(&mut out, &nslc, span.t0, span.t1);
                        }
                    }
                }
            }
        }
        out
    }

    /// Remember that samples landed in `[t0, t1)` so the next draw recomputes
    /// only the columns that overlap that range.
    pub(crate) fn note_samples(&mut self, nslc: &Nslc, t0: Epoch, t1: Epoch) {
        if nslc_range_ok(t0, t1) {
            self.pending.push((nslc.clone(), t0, t1));
        }
    }

    /// Builds each viewport's columns (or polyline points) from `store`.
    pub(crate) fn draw(&mut self, store: &ChannelStore, now: Epoch) -> Vec<ViewportDraw> {
        let pending = std::mem::take(&mut self.pending);
        let mut out = Vec::with_capacity(self.slots.len());
        for slot in &mut self.slots {
            let Some(view) = resolve_window(slot.spec.window, now) else {
                continue;
            };
            let raw = view.span() / f64::from(slot.spec.px_width);
            let dt = stable_dt(raw, slot.dt);
            slot.dt = Some(dt);
            let grid = ColumnGrid::new(dt);
            let (vk0, vk1) = view_columns(grid, view);
            let (pk0, pk1) = padded_columns(vk0, vk1);
            let geom = DrawGeom {
                grid,
                dt,
                view,
                now,
                vk0,
                vk1,
                pk0,
                pk1,
            };
            let filter = slot.spec.display.filter;
            let mut rows = Vec::with_capacity(slot.rows.len());
            for row in &mut slot.rows {
                let ranges: Vec<(Epoch, Epoch)> = pending
                    .iter()
                    .filter(|(n, _, _)| row_watches(row.kind, &row.nslc, n))
                    .map(|(_, a, b)| (*a, *b))
                    .collect();
                let samples_changed = !ranges.is_empty();
                let buf = store.buffer(&row.nslc);
                rows.push(match row.kind {
                    RowKind::Wave => draw_row(row, buf, &geom, &ranges, filter),
                    RowKind::Spectrogram => draw_spectro(row, buf, view, now, &ranges),
                    RowKind::Spectra => draw_spectra(row, buf, view, samples_changed),
                    RowKind::ParticleMotion => {
                        let names =
                            crate::xy::components(&row.nslc, |nslc| store.buffer(nslc).is_some());
                        let bufs = [
                            store.buffer(&names[0]),
                            store.buffer(&names[1]),
                            store.buffer(&names[2]),
                        ];
                        draw_particle(row, &names, &bufs, view, samples_changed)
                    }
                });
            }
            let axis_px = slot.spec.display.axis_px_width;
            let ticks = axis_ticks(
                view,
                if axis_px > 0.0 {
                    axis_px
                } else {
                    slot.spec.px_width
                },
                slot.spec.display.utc_offset_secs,
                now,
            );
            out.push(ViewportDraw {
                id: slot.spec.id.clone(),
                view,
                dt,
                rows,
                ticks,
            });
        }
        out
    }

    /// The coverage picture changed, so the next frame should include it.
    pub(crate) fn note_coverage(&mut self) {
        self.coverage_pending = true;
    }

    /// Picks or theoretical arrivals changed, so the next frame should include them.
    pub(crate) fn note_event(&mut self) {
        self.event_pending = true;
    }

    /// Frames for viewports that changed, capped at 30 Hz (4 Hz while only the
    /// auto-scale is easing). Idle viewports produce nothing.
    pub(crate) fn poll_frames(
        &mut self,
        store: &ChannelStore,
        now: Epoch,
        overlay: &crate::event::FrameOverlay,
    ) -> Vec<Vec<u8>> {
        if !now.is_finite() || self.slots.is_empty() {
            return Vec::new();
        }
        let pending = self.pending.clone();
        let coverage = self.coverage_pending;
        let event = self.event_pending;
        let easing_only: Vec<Option<bool>> = self
            .slots
            .iter()
            .map(|slot| slot_reason(slot, &pending, coverage, event, now))
            .collect();
        if easing_only.iter().all(Option::is_none) {
            return Vec::new();
        }
        let mut drawn = self.draw(store, now);
        self.coverage_pending = false;
        self.event_pending = false;
        let mut out = Vec::new();
        for (slot, reason) in self.slots.iter_mut().zip(easing_only) {
            let Some(pos) = drawn.iter().position(|draw| draw.id == slot.spec.id) else {
                continue;
            };
            let mut draw = drawn.swap_remove(pos);
            let easing = draw.rows.iter().any(|row| row.easing);
            let _recomputed: usize = draw.rows.iter().map(|row| row.recomputed).sum();
            slot.easing = easing;
            let Some(easing_only) = reason else {
                continue;
            };
            if !emit_due(slot, now, easing_only) {
                if !easing_only || !easing {
                    slot.pending_emit = true;
                }
                continue;
            }
            let defer_payload = assign_payloads(slot, &mut draw, now);
            let bytes = encode_draw(&draw, store, now, overlay);
            slot.last_emit = Some(now);
            slot.pending_emit = defer_payload;
            slot.spec_dirty = false;
            slot.emitted_view = Some(draw.view);
            out.push(bytes);
        }
        out
    }
}

/// Moving between following live and a fixed window far from it, such as
/// entering or leaving Analyze. The old amplitude says nothing about the new view.
fn window_jumped(slot: &Slot, next: TimeWindow) -> bool {
    if std::mem::discriminant(&slot.spec.window) == std::mem::discriminant(&next) {
        return false;
    }
    let (Some(previous), Some(at)) = (slot.emitted_view, slot.last_emit) else {
        return false;
    };
    resolve_window(next, at).is_some_and(|view| view.t1 < previous.t0 || view.t0 > previous.t1)
}

const FRAME_MIN_DT: f64 = 1.0 / 30.0;
const EASE_MIN_DT: f64 = 0.25;

fn slot_reason(
    slot: &Slot,
    pending: &[(Nslc, Epoch, Epoch)],
    coverage: bool,
    event: bool,
    now: Epoch,
) -> Option<bool> {
    let view = resolve_window(slot.spec.window, now)?;
    let data = pending.iter().any(|(nslc, _, _)| {
        slot.spec
            .rows
            .iter()
            .any(|row| row_watches(row.kind, &row.nslc, nslc))
    });
    let moved = match slot.emitted_view {
        None => true,
        Some(prev) => (prev.t0 - view.t0).abs() > 1e-6 || (prev.t1 - view.t1).abs() > 1e-6,
    };
    let hard = slot.spec_dirty
        || slot.pending_emit
        || data
        || coverage
        || event
        || moved
        || columns_missing(slot, view);
    if hard {
        Some(false)
    } else if slot.easing || slot.rows.iter().any(|row| row.held.wants_ease(now)) {
        Some(true)
    } else {
        None
    }
}

fn columns_missing(slot: &Slot, view: TimeView) -> bool {
    let Some(dt) = slot.dt else {
        return true;
    };
    let grid = ColumnGrid::new(dt);
    let (k0, k1) = view_columns(grid, view);
    // A spectrogram row keeps its own cache. Its unused wave envelope would
    // otherwise look missing and the viewport would emit on every poll.
    slot.rows
        .iter()
        .any(|row| row.kind == RowKind::Wave && !row.env.covers(grid, k0, k1))
}

/// Decides which spectrogram rows attach their grid on this frame.
/// A deferred row stays unsent and asks for another frame.
fn assign_payloads(slot: &mut Slot, draw: &mut ViewportDraw, now: Epoch) -> bool {
    let force = slot.spec_dirty;
    let mut defer = false;
    for (cache, drawn) in slot.rows.iter_mut().zip(draw.rows.iter_mut()) {
        if cache.kind != RowKind::Spectrogram {
            continue;
        }
        let Some(spec) = drawn.spectro.as_mut() else {
            continue;
        };
        match cache.spectro.payload(now, force) {
            PayloadChoice::Send => {
                spec.has_payload = true;
                spec.values = cache.spectro.values().to_vec();
            }
            PayloadChoice::Defer => {
                spec.has_payload = false;
                defer = true;
            }
            PayloadChoice::Skip => spec.has_payload = false,
        }
    }
    defer
}

fn emit_due(slot: &Slot, now: Epoch, easing_only: bool) -> bool {
    let Some(prev) = slot.last_emit else {
        return true;
    };
    // A large epoch makes `now + gap - now` miss `gap` by an ulp.
    now - prev + 1e-6
        >= if easing_only {
            EASE_MIN_DT
        } else {
            FRAME_MIN_DT
        }
}

fn encode_draw(
    draw: &ViewportDraw,
    store: &ChannelStore,
    now: Epoch,
    overlay: &crate::event::FrameOverlay,
) -> Vec<u8> {
    let mut samples = Vec::new();
    let mut rows = Vec::with_capacity(draw.rows.len());
    for row in &draw.rows {
        let buf = store.buffer(&row.nslc);
        let coverage = store
            .coverage(&row.nslc, draw.view.t0, draw.view.t1, now)
            .into_iter()
            .map(|span| crate::frame::SpanMeta {
                state: crate::frame::coverage_name(span.state).to_string(),
                t0: span.t0,
                t1: span.t1,
            })
            .collect();
        let (mode, count, pairs, grid, xy) = match row.mode {
            DrawMode::Columns => {
                let pairs: Vec<f32> = row
                    .lo_hi
                    .iter()
                    .flat_map(|(_, lo, hi)| [*lo, *hi])
                    .collect();
                ("columns", row.lo_hi.len(), pairs, None, None)
            }
            DrawMode::Polyline => {
                let pairs: Vec<f32> = row
                    .points
                    .iter()
                    .flat_map(|(t, value)| [(*t - draw.view.t0) as f32, *value])
                    .collect();
                ("polyline", row.points.len(), pairs, None, None)
            }
            DrawMode::Spectrogram => {
                let (mode, count, pairs, grid) = spectro_payload(row.spectro.as_ref());
                (mode, count, pairs, grid, None)
            }
            DrawMode::Xy => {
                let drawn = row.xy.as_ref();
                let pairs = drawn.map(|item| item.points.clone()).unwrap_or_default();
                let count = pairs.len() / 2;
                let meta = drawn.map(|item| item.meta.clone());
                ("xy", count, pairs, None, meta)
            }
        };
        samples.extend(pairs);
        let station = row.nslc.station_id().to_string();
        rows.push(crate::frame::RowMeta {
            label: row.nslc.to_string(),
            rate: buf.and_then(qn_core::TraceBuffer::rate).unwrap_or(0.0),
            y_min: row.y_min,
            y_max: row.y_max,
            latency_s: buf.and_then(qn_core::TraceBuffer::end).map(|end| now - end),
            mode: mode.to_string(),
            count,
            coverage,
            picks: overlay
                .picks
                .iter()
                .filter(|(id, _)| id == &station)
                .map(|(_, mark)| mark.clone())
                .collect(),
            arrivals: overlay
                .arrivals
                .iter()
                .filter(|(id, _)| id == &station)
                .map(|(_, mark)| mark.clone())
                .collect(),
            grid,
            xy,
        });
    }
    let wave = draw
        .rows
        .iter()
        .find(|row| matches!(row.mode, DrawMode::Columns | DrawMode::Polyline));
    let meta = crate::frame::FrameMeta {
        viewport: draw.id.clone(),
        now,
        t0: draw.view.t0,
        t1: draw.view.t1,
        dt: wave.map(|row| row.dt).unwrap_or(draw.dt),
        k0: wave.map(|row| row.k0).unwrap_or(0),
        rows,
        ticks: draw
            .ticks
            .iter()
            .map(|tick| crate::frame::TickMeta {
                t: tick.t,
                major: tick.major,
                label: tick.label.clone(),
            })
            .collect(),
        helicorder: None,
    };
    crate::frame::encode_frame(&meta, &samples).expect("frame payload matches the row counts")
}

fn nslc_range_ok(t0: Epoch, t1: Epoch) -> bool {
    t0.is_finite() && t1.is_finite() && t1 > t0
}

struct DrawGeom {
    grid: ColumnGrid,
    dt: f64,
    view: TimeView,
    now: Epoch,
    vk0: i64,
    vk1: i64,
    pk0: i64,
    pk1: i64,
}

fn draw_row(
    row: &mut RowCache,
    buf: Option<&TraceBuffer>,
    geom: &DrawGeom,
    ranges: &[(Epoch, Epoch)],
    filter: WaveFilter,
) -> RowDraw {
    let Some(buf) = buf else {
        return empty_row(&row.nslc, geom.dt, geom.pk0);
    };
    if filter != WaveFilter::None {
        return draw_filtered(row, buf, geom, filter);
    }
    let RowCache {
        nslc,
        pyramid,
        env,
        held,
        last_half,
        ..
    } = row;
    pyramid.sync(buf);
    let rate = buf.rate().unwrap_or(1.0);
    let polyline = geom.dt * rate < 1.0;
    let query = if env.covers(geom.grid, geom.vk0, geom.vk1) {
        env.cached_span().unwrap_or((geom.pk0, geom.pk1))
    } else {
        (geom.pk0, geom.pk1)
    };
    let (lo_hi, recomputed) = {
        let Some(pyramid_view) = pyramid.view(buf) else {
            return empty_row(nslc, geom.dt, geom.pk0);
        };
        let lo_hi = {
            let cols = if ranges.is_empty() {
                env.columns(&pyramid_view, geom.grid, query.0, query.1)
            } else {
                env.columns_overlapping(&pyramid_view, geom.grid, query.0, query.1, ranges)
            };
            cols.iter()
                .enumerate()
                .map(|(i, c)| (query.0 + i as i64, c.lo, c.hi))
                .collect::<Vec<_>>()
        };
        (lo_hi, env.last_computed())
    };
    let stats = pyramid
        .view(buf)
        .and_then(|v| v.range_stats(geom.view.t0, geom.view.t1));
    let (y_min, y_max, easing) = held_scale(held, last_half, stats, geom.now);
    let k0 = lo_hi.first().map(|(k, _, _)| *k).unwrap_or(query.0);
    let points = if polyline {
        polyline_points(buf, pad_time(geom.view))
    } else {
        Vec::new()
    };
    RowDraw {
        nslc: nslc.clone(),
        mode: if polyline {
            DrawMode::Polyline
        } else {
            DrawMode::Columns
        },
        dt: geom.dt,
        k0,
        lo_hi,
        points,
        recomputed,
        y_min,
        y_max,
        easing,
        spectro: None,
        xy: None,
    }
}

struct SamplePoint {
    t: f64,
    v: f64,
}

/// Causal Butterworth preset over the padded window, then columns from that series.
fn draw_filtered(
    row: &mut RowCache,
    buf: &TraceBuffer,
    geom: &DrawGeom,
    filter: WaveFilter,
) -> RowDraw {
    let window = pad_time(geom.view);
    let points = filtered_points(buf, window.t0, window.t1, filter);
    let rate = buf.rate().unwrap_or(1.0);
    let polyline = geom.dt * rate < 1.0;
    let mut lo_hi = Vec::new();
    let mut recomputed = 0usize;
    if !polyline {
        lo_hi.reserve((geom.pk1 - geom.pk0).max(0) as usize);
        // Points are in time order. A non-empty column also takes the sample
        // just before its first point when that step is at most 1.5 samples.
        // A wider step is a gap and stays open.
        let max_step = 1.5 / rate;
        let mut i = 0usize;
        for k in geom.pk0..geom.pk1 {
            let a = k as f64 * geom.dt;
            let b = (k + 1) as f64 * geom.dt;
            while i < points.len() && points[i].t < a {
                i += 1;
            }
            let first = i;
            let mut lo = f32::INFINITY;
            let mut hi = f32::NEG_INFINITY;
            while i < points.len() && points[i].t < b {
                if points[i].v.is_finite() {
                    let v = points[i].v as f32;
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
                i += 1;
            }
            if lo.is_finite() && first > 0 {
                let prev = &points[first - 1];
                if prev.v.is_finite() && points[first].t - prev.t <= max_step {
                    let v = prev.v as f32;
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            if lo.is_finite() {
                lo_hi.push((k, lo, hi));
            } else {
                lo_hi.push((k, f32::NAN, f32::NAN));
            }
        }
        recomputed = lo_hi.len();
    }
    let line: Vec<(f64, f32)> = if polyline {
        points
            .iter()
            .filter(|point| point.v.is_finite())
            .map(|point| (point.t, point.v as f32))
            .collect()
    } else {
        Vec::new()
    };
    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    let mut sum = 0.0;
    let mut count = 0usize;
    for point in &points {
        if point.t >= geom.view.t0 && point.t < geom.view.t1 && point.v.is_finite() {
            let v = point.v as f32;
            min = min.min(v);
            max = max.max(v);
            sum += point.v;
            count += 1;
        }
    }
    let stats = if count == 0 {
        None
    } else {
        Some(RangeStats {
            min,
            max,
            sum,
            count,
        })
    };
    let (y_min, y_max, easing) = held_scale(&mut row.held, &mut row.last_half, stats, geom.now);
    let k0 = lo_hi.first().map(|(k, _, _)| *k).unwrap_or(geom.pk0);
    RowDraw {
        nslc: row.nslc.clone(),
        mode: if polyline {
            DrawMode::Polyline
        } else {
            DrawMode::Columns
        },
        dt: geom.dt,
        k0,
        lo_hi,
        points: line,
        recomputed,
        y_min,
        y_max,
        easing,
        spectro: None,
        xy: None,
    }
}

fn filtered_points(
    buf: &TraceBuffer,
    t0: Epoch,
    t1: Epoch,
    filter: WaveFilter,
) -> Vec<SamplePoint> {
    let mut out = Vec::new();
    for run in crate::pyramid::line_runs(buf, t0, t1) {
        if run.data.is_empty() || !run.rate.is_finite() || run.rate <= 0.0 {
            continue;
        }
        let mut data: Vec<f64> = run.data.iter().map(|v| f64::from(*v)).collect();
        let mut last = 0.0;
        for sample in &mut data {
            if sample.is_finite() {
                last = *sample;
            } else {
                *sample = last;
            }
        }
        apply_wave_filter(&mut data, run.rate, filter);
        for (i, v) in data.iter().enumerate() {
            out.push(SamplePoint {
                t: run.time_at(i),
                v: *v,
            });
        }
    }
    out
}

fn apply_wave_filter(samples: &mut [f64], rate: f64, filter: WaveFilter) {
    let band = match filter {
        WaveFilter::None => return,
        WaveFilter::Highpass => qn_dsp::butter::Band::Highpass(1.0),
        WaveFilter::Bandpass => qn_dsp::butter::Band::Bandpass(1.0, 10.0),
    };
    let Ok(sos) = qn_dsp::butter::butter(4, band, rate) else {
        return;
    };
    qn_dsp::filter::sosfilt_steady(&sos, samples);
}

fn held_scale(
    held: &mut HeldRange,
    last_half: &mut Option<f64>,
    stats: Option<RangeStats>,
    now: Epoch,
) -> (f64, f64, bool) {
    let (center, half) = match stats {
        Some(s) => {
            let inputs = ScaleInputs {
                view_range: Some((s.min, s.max)),
                all_range: None,
                view_mean: Some(s.mean()),
            };
            let amp =
                AmplitudeTransform::compute(AmplitudeScale::AutoView, &inputs, false, 1.0, false);
            (amp.center, amp.half_range)
        }
        None => (f64::NAN, f64::NAN),
    };
    let (c, h) = held.update(center, half, now);
    let easing = last_half.is_some_and(|prev| {
        (h - prev).abs() > 1e-6 * prev.abs().max(1.0)
            && half.is_finite()
            && (h - half).abs() > 1e-3 * half.abs().max(1.0)
    });
    *last_half = Some(h);
    (c - h, c + h, easing)
}

fn axis_ticks(view: TimeView, px_width: f32, utc_offset_secs: i32, now: Epoch) -> Vec<TickMark> {
    let cfg = TickConfig {
        tz: DisplayTz::fixed(utc_offset_secs),
        ..TickConfig::default()
    };
    time_ticks(&view, px_width, &cfg)
        .ticks
        .into_iter()
        .filter(|tick| tick.t <= now + 1e-3)
        .map(|tick| TickMark {
            t: tick.t,
            major: tick.major,
            label: tick.label,
        })
        .collect()
}

fn empty_row(nslc: &Nslc, dt: f64, k0: i64) -> RowDraw {
    RowDraw {
        nslc: nslc.clone(),
        mode: DrawMode::Columns,
        dt,
        k0,
        lo_hi: Vec::new(),
        points: Vec::new(),
        recomputed: 0,
        y_min: -1.0,
        y_max: 1.0,
        easing: false,
        spectro: None,
        xy: None,
    }
}

fn draw_spectro(
    row: &mut RowCache,
    buf: Option<&TraceBuffer>,
    view: TimeView,
    now: Epoch,
    ranges: &[(Epoch, Epoch)],
) -> RowDraw {
    let Some(buf) = buf.filter(|buf| {
        buf.rate()
            .is_some_and(|rate| rate.is_finite() && rate > 0.0)
    }) else {
        return empty_spectro(&row.nslc, view);
    };
    let grid = row.spectro.update(buf, view, now, ranges);
    RowDraw {
        nslc: row.nslc.clone(),
        mode: DrawMode::Spectrogram,
        dt: grid.dt,
        k0: grid.k0,
        lo_hi: Vec::new(),
        points: Vec::new(),
        recomputed: grid.recomputed,
        y_min: f64::from(grid.db_min),
        y_max: f64::from(grid.db_max),
        easing: false,
        spectro: Some(SpectroDraw {
            k0: grid.k0,
            dt: grid.dt,
            bins: grid.bins,
            f_max: grid.f_max,
            db_min: grid.db_min,
            db_max: grid.db_max,
            freq_ticks: grid.freq_ticks,
            cols: grid.cols,
            values: Vec::new(),
            has_payload: false,
        }),
        xy: None,
    }
}

fn empty_spectro(nslc: &Nslc, view: TimeView) -> RowDraw {
    let dt = crate::spectro::spectro_dt(view.span(), 0.0);
    RowDraw {
        nslc: nslc.clone(),
        mode: DrawMode::Spectrogram,
        dt,
        k0: 0,
        lo_hi: Vec::new(),
        points: Vec::new(),
        recomputed: 0,
        y_min: 0.0,
        y_max: 1.0,
        easing: false,
        spectro: Some(SpectroDraw {
            k0: 0,
            dt,
            bins: 0,
            f_max: 0.0,
            db_min: 0.0,
            db_max: 1.0,
            freq_ticks: Vec::new(),
            cols: 0,
            values: Vec::new(),
            has_payload: false,
        }),
        xy: None,
    }
}

fn spectro_payload(
    spec: Option<&SpectroDraw>,
) -> (
    &'static str,
    usize,
    Vec<f32>,
    Option<crate::frame::GridMeta>,
) {
    let Some(spec) = spec else {
        return ("spectrogram", 0, Vec::new(), None);
    };
    let bins = spec.bins as usize;
    let cols = spec.cols as usize;
    let expected = cols.checked_mul(bins).unwrap_or(0);
    let aligned = bins > 0 && spec.values.len() == expected && expected.is_multiple_of(2);
    let send = spec.has_payload && aligned;
    let count = if send { spec.values.len() / 2 } else { 0 };
    let pairs = if send {
        spec.values.clone()
    } else {
        Vec::new()
    };
    let grid = crate::frame::GridMeta {
        k0: spec.k0,
        dt: spec.dt,
        cols: cols as u32,
        bins: spec.bins,
        f_max: spec.f_max,
        db_min: spec.db_min,
        db_max: spec.db_max,
        has_payload: send,
        freq_ticks: spec.freq_ticks.clone(),
    };
    ("spectrogram", count, pairs, Some(grid))
}

fn polyline_points(buf: &TraceBuffer, window: TimeView) -> Vec<(f64, f32)> {
    crate::pyramid::line_runs(buf, window.t0, window.t1)
        .into_iter()
        .flat_map(|run| {
            (0..run.data.len()).filter_map(move |i| {
                let v = run.data[i];
                v.is_finite().then_some((run.time_at(i), v))
            })
        })
        .collect()
}

/// Snaps `dt` onto a geometric ladder so neighbouring pixel widths share a grid.
pub fn quantize_dt(dt: f64) -> f64 {
    if !(dt.is_finite() && dt > 0.0) {
        return dt;
    }
    ((dt.ln() / DT_LADDER).round() * DT_LADDER).exp()
}

/// Keeps `previous` when `dt` is within 2%, so a 1 px resize does not rebin.
pub fn stable_dt(dt: f64, previous: Option<f64>) -> f64 {
    match previous {
        Some(prev) if prev > 0.0 && dt.is_finite() && (prev - dt).abs() <= 0.02 * dt.abs() => prev,
        _ => quantize_dt(dt),
    }
}

fn view_columns(grid: ColumnGrid, view: TimeView) -> (i64, i64) {
    let k0 = grid.column_of(view.t0);
    let k1 = grid.column_of(view.t1).max(k0) + 1;
    (k0, k1)
}

/// One extra screen of columns on each side of the view.
fn padded_columns(k0: i64, k1: i64) -> (i64, i64) {
    let n = (k1 - k0).max(1);
    (k0.saturating_sub(n), k1.saturating_add(n))
}

fn pad_time(view: TimeView) -> TimeView {
    let span = view.span();
    TimeView {
        t0: view.t0 - span,
        t1: view.t1 + span,
    }
}

fn spec_ok(spec: &ViewportSpec) -> bool {
    spec.px_width.is_finite() && spec.px_width > 0.0 && window_ok(spec.window)
}

fn window_ok(window: TimeWindow) -> bool {
    match window {
        TimeWindow::Live { span_s } => span_s.is_finite() && span_s > 0.0,
        TimeWindow::Fixed { t0, t1 } => t0.is_finite() && t1.is_finite() && (t1 - t0).abs() > 1e-9,
    }
}

/// Wave and spectra rows fetch the viewport window; the caller then pads waves.
/// A spectrogram row widens by 8 s on each side and is not padded again.
/// Particle motion uses the newest 300 s of the view. The caller still clamps
/// the end to now.
fn row_window(kind: RowKind, view: TimeView) -> TimeView {
    match kind {
        RowKind::Wave | RowKind::Spectra => view,
        RowKind::Spectrogram => TimeView {
            t0: view.t0 - 8.0,
            t1: view.t1 + 8.0,
        },
        RowKind::ParticleMotion => crate::xy::particle_window(view),
    }
}

fn row_watches(kind: RowKind, row: &Nslc, sample: &Nslc) -> bool {
    match kind {
        RowKind::ParticleMotion => crate::xy::candidates(row).iter().any(|nslc| nslc == sample),
        _ => row == sample,
    }
}

fn draw_spectra(
    row: &mut RowCache,
    buf: Option<&TraceBuffer>,
    view: TimeView,
    samples_changed: bool,
) -> RowDraw {
    let prepared = row.xy.spectra(buf, view, samples_changed);
    xy_row(&row.nslc, prepared)
}

fn draw_particle(
    row: &mut RowCache,
    names: &[Nslc; 3],
    bufs: &[Option<&TraceBuffer>; 3],
    view: TimeView,
    samples_changed: bool,
) -> RowDraw {
    let prepared = row.xy.particle(names, bufs, view, samples_changed);
    xy_row(&row.nslc, prepared)
}

fn xy_row(nslc: &Nslc, prepared: crate::xy::XyPrepared) -> RowDraw {
    RowDraw {
        nslc: nslc.clone(),
        mode: DrawMode::Xy,
        dt: 0.0,
        k0: 0,
        lo_hi: Vec::new(),
        points: Vec::new(),
        recomputed: usize::from(prepared.recomputed),
        y_min: prepared.meta.y_min,
        y_max: prepared.meta.y_max,
        easing: false,
        spectro: None,
        xy: Some(XyDraw {
            meta: prepared.meta,
            points: prepared.points,
        }),
    }
}

/// Pan and zoom limits whose right edge is `now`.
fn limits_through(now: Epoch) -> ViewLimits {
    let mut limits = ViewLimits::default();
    limits.bounds = Some((now - limits.max_span, now));
    limits
}

/// Shifts `view` so `t1 ≤ now`, keeping the span. A view already ending at or
/// before `now` is unchanged.
pub fn clamp_to_now(view: TimeView, now: Epoch) -> TimeView {
    if !now.is_finite() || !view.t0.is_finite() || !view.t1.is_finite() {
        return view;
    }
    let (t0, t1) = if view.t0 <= view.t1 {
        (view.t0, view.t1)
    } else {
        (view.t1, view.t0)
    };
    let span = (t1 - t0).max(1e-3);
    if t1 <= now {
        return TimeView { t0, t1 };
    }
    TimeView {
        t0: now - span,
        t1: now,
    }
}

/// The window to draw at `now`. Live windows end exactly at `now`.
pub fn resolve_window(window: TimeWindow, now: Epoch) -> Option<TimeView> {
    if !now.is_finite() || !window_ok(window) {
        return None;
    }
    match window {
        TimeWindow::Live { span_s } => Some(TimeView {
            t0: now - span_s,
            t1: now,
        }),
        TimeWindow::Fixed { t0, t1 } => {
            let (a, b) = if t0 <= t1 { (t0, t1) } else { (t1, t0) };
            Some(clamp_to_now(TimeView { t0: a, t1: b }, now))
        }
    }
}

/// Pans by `dt` seconds (positive = later) and clamps so the result ends at
/// or before `now`. The result is a fixed window: a pan leaves live-follow.
pub fn pan_window(window: TimeWindow, dt: f64, now: Epoch) -> Option<TimeWindow> {
    let view = resolve_window(window, now)?;
    let panned = clamp_to_now(view.pan(dt, &limits_through(now)), now);
    Some(TimeWindow::Fixed {
        t0: panned.t0,
        t1: panned.t1,
    })
}

/// Zooms about `anchor` (`factor > 1` zooms in) and clamps to `now`.
pub fn zoom_window(
    window: TimeWindow,
    anchor: Epoch,
    factor: f64,
    now: Epoch,
) -> Option<TimeWindow> {
    let view = resolve_window(window, now)?;
    let zoomed = clamp_to_now(view.zoom_about(anchor, factor, &limits_through(now)), now);
    Some(TimeWindow::Fixed {
        t0: zoomed.t0,
        t1: zoomed.t1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nslc(cha: &str) -> Nslc {
        Nslc::new("TW", "NACB", "", cha)
    }

    fn spec(window: TimeWindow) -> ViewportSpec {
        ViewportSpec {
            id: "main".into(),
            rows: vec![
                RowSpec {
                    nslc: nslc("BHZ"),
                    kind: RowKind::Wave,
                },
                RowSpec {
                    nslc: nslc("BHN"),
                    kind: RowKind::Wave,
                },
            ],
            window,
            px_width: 800.0,
            display: DisplayOptions::default(),
        }
    }

    #[test]
    fn viewport_spec_deserializes_the_shell_command() {
        let spec: ViewportSpec = serde_json::from_str(
            r#"{"id":"main","rows":[{"nslc":{"net":"TW","sta":"NACB","loc":"","cha":"BHZ"},"kind":"wave"}],"window":{"kind":"live","span_s":120.0},"px_width":800.0,"display":{"utc_offset_secs":28800}}"#,
        )
        .expect("viewport json");
        assert_eq!(spec.id, "main");
        assert_eq!(spec.px_width, 800.0);
        assert_eq!(spec.display.utc_offset_secs, 28_800);
        assert_eq!(spec.rows[0].kind, RowKind::Wave);
        assert!(matches!(
            spec.window,
            TimeWindow::Live { span_s } if (span_s - 120.0).abs() < 1e-9
        ));
        assert_eq!(spec.display.filter, WaveFilter::None);
        let filtered: ViewportSpec = serde_json::from_str(
            r#"{"id":"main","rows":[],"window":{"kind":"live","span_s":60.0},"px_width":100.0,"display":{"utc_offset_secs":0,"filter":"bandpass"}}"#,
        )
        .expect("filter json");
        assert_eq!(filtered.display.filter, WaveFilter::Bandpass);
        let spectro: ViewportSpec = serde_json::from_str(
            r#"{"id":"main","rows":[{"nslc":{"net":"TW","sta":"NACB","loc":"","cha":"BHZ"},"kind":"spectrogram"}],"window":{"kind":"live","span_s":60.0},"px_width":100.0,"display":{"utc_offset_secs":0}}"#,
        )
        .expect("spectrogram json");
        assert_eq!(spectro.rows[0].kind, RowKind::Spectrogram);
        let kinds: ViewportSpec = serde_json::from_str(
            r#"{"id":"main","rows":[{"nslc":{"net":"TW","sta":"NACB","loc":"","cha":"BHZ"},"kind":"spectra"},{"nslc":{"net":"TW","sta":"NACB","loc":"","cha":"BHN"},"kind":"particle_motion"}],"window":{"kind":"live","span_s":60.0},"px_width":100.0,"display":{"utc_offset_secs":0}}"#,
        )
        .expect("spectra json");
        assert_eq!(kinds.rows[0].kind, RowKind::Spectra);
        assert_eq!(kinds.rows[1].kind, RowKind::ParticleMotion);
    }

    #[test]
    fn highpass_removes_a_constant_and_changing_filter_rebuilds_columns() {
        let mut store = ChannelStore::new();
        put(&mut store, 0.0, 40.0, vec![8.0; 1_600]);
        let mut ports = Viewports::default();
        let mut spec = one_row(TimeWindow::Fixed { t0: 10.0, t1: 30.0 }, 40.0);
        ports.set(spec.clone());
        let raw = ports.draw(&store, 10_000.0);
        assert!(raw[0].rows[0].recomputed > 0);
        assert!(finite_near(&raw[0].rows[0], 8.0));
        let cached = ports.draw(&store, 10_000.0);
        assert_eq!(cached[0].rows[0].recomputed, 0);

        spec.display.filter = WaveFilter::Highpass;
        ports.set(spec.clone());
        let highpass = ports.draw(&store, 10_000.0);
        assert!(finite_near(&highpass[0].rows[0], 0.0));

        spec.display.filter = WaveFilter::Bandpass;
        ports.set(spec.clone());
        let bandpass = ports.draw(&store, 10_000.0);
        assert!(finite_near(&bandpass[0].rows[0], 0.0));

        spec.display.filter = WaveFilter::None;
        ports.set(spec);
        let rebuilt = ports.draw(&store, 10_000.0);
        assert!(
            rebuilt[0].rows[0].recomputed > 0,
            "filter change drops the column cache"
        );
        assert!(finite_near(&rebuilt[0].rows[0], 8.0));
    }

    fn draw_filtered_row(
        buf: &qn_core::TraceBuffer,
        dt: f64,
        t0: f64,
        t1: f64,
        k0: i64,
        k1: i64,
        filter: WaveFilter,
    ) -> RowDraw {
        let view = crate::time_axis::TimeView::new(t0, t1);
        let mut row = super::RowCache::new(&RowSpec {
            nslc: nslc("BHZ"),
            kind: RowKind::Wave,
        });
        let geom = super::DrawGeom {
            grid: crate::pyramid::ColumnGrid::new(dt),
            dt,
            view,
            now: 10_000.0,
            vk0: k0,
            vk1: k1,
            pk0: k0,
            pk1: k1,
        };
        super::draw_filtered(&mut row, buf, &geom, filter)
    }

    fn filtered_series(
        buf: &qn_core::TraceBuffer,
        t0: f64,
        t1: f64,
        filter: WaveFilter,
    ) -> Vec<super::SamplePoint> {
        let view = crate::time_axis::TimeView::new(t0, t1);
        let pad = super::pad_time(view);
        super::filtered_points(buf, pad.t0, pad.t1, filter)
    }

    /// Nested scan of the same rule the forward pass implements.
    fn brute_filtered_columns(
        points: &[super::SamplePoint],
        dt: f64,
        k0: i64,
        k1: i64,
        rate: f64,
    ) -> Vec<(i64, f32, f32)> {
        let max_step = 1.5 / rate;
        let mut out = Vec::new();
        for k in k0..k1 {
            let a = k as f64 * dt;
            let b = (k + 1) as f64 * dt;
            let mut lo = f32::INFINITY;
            let mut hi = f32::NEG_INFINITY;
            let mut first = None;
            for (i, point) in points.iter().enumerate() {
                if point.t >= a && point.t < b {
                    if first.is_none() {
                        first = Some(i);
                    }
                    if point.v.is_finite() {
                        let v = point.v as f32;
                        lo = lo.min(v);
                        hi = hi.max(v);
                    }
                }
            }
            if lo.is_finite()
                && let Some(first) = first
                && first > 0
            {
                let prev = &points[first - 1];
                if prev.v.is_finite() && points[first].t - prev.t <= max_step {
                    let v = prev.v as f32;
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            if lo.is_finite() {
                out.push((k, lo, hi));
            } else {
                out.push((k, f32::NAN, f32::NAN));
            }
        }
        out
    }

    fn assert_lo_hi_eq(got: &[(i64, f32, f32)], want: &[(i64, f32, f32)]) {
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(want) {
            assert_eq!(g.0, w.0);
            assert!(
                eq_sample(g.1, w.1) && eq_sample(g.2, w.2),
                "column {}: got ({}, {}) want ({}, {})",
                g.0,
                g.1,
                g.2,
                w.1,
                w.2
            );
        }
    }

    fn ranges_touch(a_lo: f32, a_hi: f32, b_lo: f32, b_hi: f32) -> bool {
        a_lo <= b_hi && b_lo <= a_hi
    }

    #[test]
    fn filtered_columns_match_brute_force_across_a_gap() {
        let mut rng = Rng(0x5eed_f11e);
        let rate = 20.0;
        let left: Vec<f32> = (0..600).map(|_| ((rng.f() - 0.5) * 400.0) as f32).collect();
        let right: Vec<f32> = (0..600).map(|_| ((rng.f() - 0.5) * 400.0) as f32).collect();
        let mut buf = qn_core::TraceBuffer::new(None);
        buf.insert(qn_core::Trace::new(nslc("BHZ"), 0.0, rate, left));
        buf.insert(qn_core::Trace::new(nslc("BHZ"), 40.0, rate, right));
        let dt = 0.25;
        let (t0, t1) = (0.0, 70.0);
        let (k0, k1) = (-2, 283);
        let filter = WaveFilter::Highpass;
        let drawn = draw_filtered_row(&buf, dt, t0, t1, k0, k1, filter);
        assert_eq!(drawn.mode, DrawMode::Columns);
        let want = brute_filtered_columns(&filtered_series(&buf, t0, t1, filter), dt, k0, k1, rate);
        assert_lo_hi_eq(&drawn.lo_hi, &want);
        let col = |k: i64| {
            drawn
                .lo_hi
                .iter()
                .find(|(kk, _, _)| *kk == k)
                .copied()
                .unwrap()
        };
        assert!(col(119).1.is_finite(), "last column of the first segment");
        assert!(col(140).1.is_nan(), "the gap stays empty");
        assert!(col(160).1.is_finite(), "first column of the second segment");
    }

    #[test]
    fn filtered_steep_sine_columns_touch() {
        let rate = 100.0;
        let n = 800;
        let data: Vec<f32> = (0..n)
            .map(|i| (i as f64 * 0.25).sin() as f32 * 4_000.0)
            .collect();
        let mut buf = qn_core::TraceBuffer::new(None);
        buf.insert(qn_core::Trace::new(nslc("BHZ"), 0.0, rate, data));
        let dt = 2.0 / rate;
        let t1 = n as f64 / rate;
        let k1 = n as i64 / 2;
        let filter = WaveFilter::Highpass;
        let drawn = draw_filtered_row(&buf, dt, 0.0, t1, 0, k1, filter);
        assert_eq!(drawn.mode, DrawMode::Columns);
        let mut pairs = 0usize;
        let mut steep = false;
        for w in drawn.lo_hi.windows(2) {
            if !w[0].1.is_finite() || !w[1].1.is_finite() || w[1].0 != w[0].0 + 1 {
                continue;
            }
            pairs += 1;
            assert!(
                ranges_touch(w[0].1, w[0].2, w[1].1, w[1].2),
                "columns {} and {} do not meet: {:?} {:?}",
                w[0].0,
                w[1].0,
                (w[0].1, w[0].2),
                (w[1].1, w[1].2)
            );
        }
        let points = filtered_series(&buf, 0.0, t1, filter);
        for w in drawn.lo_hi.windows(2) {
            if !w[0].1.is_finite() || !w[1].1.is_finite() {
                continue;
            }
            let own = |k: i64| {
                let a = k as f64 * dt;
                let b = (k + 1) as f64 * dt;
                let mut lo = f32::INFINITY;
                let mut hi = f32::NEG_INFINITY;
                for point in &points {
                    if point.t >= a && point.t < b && point.v.is_finite() {
                        let v = point.v as f32;
                        lo = lo.min(v);
                        hi = hi.max(v);
                    }
                }
                (lo, hi)
            };
            let (left_lo, left_hi) = own(w[0].0);
            let (right_lo, right_hi) = own(w[1].0);
            if left_hi < right_lo || right_hi < left_lo {
                steep = true;
                break;
            }
        }
        assert!(pairs > 50, "adjacent columns: {pairs}");
        assert!(steep, "expected a slope the overlap has to bridge");
        assert!(drawn.lo_hi.iter().any(|(_, _, hi)| hi.abs() > 500.0));
    }

    #[test]
    fn filtered_columns_do_not_touch_across_a_gap() {
        let rate = 80.0;
        let dt = 2.0 / rate;
        // 8 Hz, so a 2-sample column near the peak stays positive and large.
        let n = 104;
        let left: Vec<f32> = (0..n)
            .map(|i| (std::f64::consts::TAU * 8.0 * i as f64 / rate).sin() as f32 * 5_000.0)
            .collect();
        let right: Vec<f32> = (0..n)
            .map(|i| (std::f64::consts::TAU * 8.0 * i as f64 / rate).sin() as f32)
            .collect();
        let mut buf = qn_core::TraceBuffer::new(None);
        buf.insert(qn_core::Trace::new(nslc("BHZ"), 0.0, rate, left));
        buf.insert(qn_core::Trace::new(nslc("BHZ"), 4.0, rate, right));
        let filter = WaveFilter::Highpass;
        let k1 = (6.0 / dt) as i64 + 2;
        let drawn = draw_filtered_row(&buf, dt, 0.0, 6.0, 0, k1, filter);
        let col = |k: i64| {
            drawn
                .lo_hi
                .iter()
                .find(|(kk, _, _)| *kk == k)
                .copied()
                .unwrap()
        };
        // Samples 102 and 103 (phase 72° and 108°) share column 51. The next
        // segment starts at t = 4, column 160, after a gap much wider than 1.5 samples.
        let before = col(50);
        let edge = col(51);
        let across = col(160);
        assert!(before.1.is_finite() && edge.1.is_finite() && across.1.is_finite());
        assert!(
            ranges_touch(before.1, before.2, edge.1, edge.2),
            "continuous neighbours should meet: {before:?} {edge:?}"
        );
        assert!(
            !ranges_touch(edge.1, edge.2, across.1, across.2),
            "gap columns should stay apart: {edge:?} {across:?}"
        );
        assert!(col(100).1.is_nan(), "columns inside the gap stay empty");
    }

    fn finite_near(row: &RowDraw, value: f32) -> bool {
        let mut saw = false;
        for (_, lo, hi) in &row.lo_hi {
            if !lo.is_finite() || !hi.is_finite() {
                continue;
            }
            saw = true;
            if (lo - value).abs() > 0.05 || (hi - value).abs() > 0.05 {
                return false;
            }
        }
        saw
    }

    #[test]
    fn live_window_ends_at_now_as_the_clock_advances() {
        let mut ports = Viewports::default();
        assert!(ports.set(spec(TimeWindow::Live { span_s: 120.0 })));
        let first = ports.resolved("main", 1_000.0).unwrap();
        assert_eq!((first.t0, first.t1), (880.0, 1_000.0));
        let later = ports.resolved("main", 1_050.0).unwrap();
        assert_eq!(later.t1, 1_050.0);
        assert!((later.span() - 120.0).abs() < 1e-9);
        let windows = ports.visible_windows(1_050.0);
        assert_eq!(windows.len(), 2);
        // The fetch window keeps one screen of history so a pan has samples,
        // and it still ends at now.
        assert!(windows.iter().all(|w| w.t1 == 1_050.0 && w.t0 == 810.0));
        assert_eq!(windows[0].nslc.cha, "BHZ");
        assert_eq!(windows[1].viewer, "main");
    }

    #[test]
    fn fixed_future_window_shifts_back_keeping_its_span() {
        let now = 5_000.0;
        let view = resolve_window(
            TimeWindow::Fixed {
                t0: 8_000.0,
                t1: 8_400.0,
            },
            now,
        )
        .unwrap();
        assert_eq!(view.t1, now);
        assert!((view.span() - 400.0).abs() < 1e-9);
        assert_eq!(view.t0, now - 400.0);
        let past = resolve_window(
            TimeWindow::Fixed {
                t0: 100.0,
                t1: 200.0,
            },
            now,
        )
        .unwrap();
        assert_eq!((past.t0, past.t1), (100.0, 200.0));
        let swapped = resolve_window(
            TimeWindow::Fixed {
                t0: 200.0,
                t1: 100.0,
            },
            now,
        )
        .unwrap();
        assert_eq!((swapped.t0, swapped.t1), (100.0, 200.0));
    }

    #[test]
    fn pan_and_zoom_cannot_pass_now() {
        let now = 10_000.0;
        let live = TimeWindow::Live { span_s: 100.0 };
        let panned = pan_window(live, 80.0, now).unwrap();
        let TimeWindow::Fixed { t0, t1 } = panned else {
            panic!("pan leaves live-follow");
        };
        assert!((t1 - now).abs() < 1e-6);
        assert!((t1 - t0 - 100.0).abs() < 1e-6);

        let back = pan_window(live, -40.0, now).unwrap();
        let TimeWindow::Fixed { t0, t1 } = back else {
            panic!("pan leaves live-follow");
        };
        assert!((t1 - (now - 40.0)).abs() < 1e-6);
        assert!((t1 - t0 - 100.0).abs() < 1e-6);
        assert!(t1 <= now);

        let wide = zoom_window(
            TimeWindow::Fixed {
                t0: 9_800.0,
                t1: 10_000.0,
            },
            9_900.0,
            0.5,
            now,
        )
        .unwrap();
        let TimeWindow::Fixed { t0, t1 } = wide else {
            panic!("zoom leaves a fixed window");
        };
        assert!(t1 <= now + 1e-6);
        assert!((t1 - t0 - 400.0).abs() < 1e-4, "span {t0}..{t1}");

        let into = zoom_window(
            TimeWindow::Fixed {
                t0: 9_000.0,
                t1: 9_800.0,
            },
            9_400.0,
            2.0,
            now,
        )
        .unwrap();
        let TimeWindow::Fixed { t0, t1 } = into else {
            panic!("zoom leaves a fixed window");
        };
        assert!(t1 <= now);
        assert!((t1 - t0 - 400.0).abs() < 1e-4, "zoomed span {t0}..{t1}");
    }

    #[test]
    fn invalid_specs_are_rejected_and_remove_clears_windows() {
        let mut ports = Viewports::default();
        assert!(!ports.set(spec(TimeWindow::Live { span_s: 0.0 })));
        assert!(!ports.set(spec(TimeWindow::Live { span_s: f64::NAN })));
        assert!(!ports.set(spec(TimeWindow::Fixed { t0: 1.0, t1: 1.0 })));
        let mut bad = spec(TimeWindow::Live { span_s: 10.0 });
        bad.px_width = 0.0;
        assert!(!ports.set(bad));
        assert!(ports.is_empty());
        assert!(ports.set(spec(TimeWindow::Live { span_s: 10.0 })));
        assert!(ports.remove("main"));
        assert!(ports.visible_windows(100.0).is_empty());
        assert!(ports.resolved("main", 100.0).is_none());
        assert!(!ports.remove("main"));
    }

    struct Rng(u64);
    impl Rng {
        fn f(&mut self) -> f64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            let bits = self.0.wrapping_mul(0x2545_f491_4f6c_dd1d);
            (bits >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    fn eq_sample(a: f32, b: f32) -> bool {
        a == b || (a.is_nan() && b.is_nan())
    }

    fn one_row(window: TimeWindow, px: f32) -> ViewportSpec {
        ViewportSpec {
            id: "main".into(),
            rows: vec![RowSpec {
                nslc: nslc("BHZ"),
                kind: RowKind::Wave,
            }],
            window,
            px_width: px,
            display: DisplayOptions::default(),
        }
    }

    fn spectro_spec(window: TimeWindow) -> ViewportSpec {
        ViewportSpec {
            id: "main".into(),
            rows: vec![RowSpec {
                nslc: nslc("BHZ"),
                kind: RowKind::Spectrogram,
            }],
            window,
            px_width: 200.0,
            display: DisplayOptions::default(),
        }
    }

    fn put(store: &mut ChannelStore, start: f64, rate: f64, data: Vec<f32>) {
        store.insert_live(
            qn_core::Trace::new(nslc("BHZ"), start, rate, data),
            10_000.0,
        );
    }

    fn brute_lo_hi(buf: &qn_core::TraceBuffer, dt: f64, k: i64) -> (f32, f32) {
        let grid = ColumnGrid::new(dt);
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        let mut any = false;
        for seg in buf.segments() {
            let (ia, ib) = grid.sample_range(seg, k);
            if ib > ia && ia > 0 {
                let prev = seg.data[ia - 1];
                if prev.is_finite() {
                    lo = lo.min(prev);
                    hi = hi.max(prev);
                    any = true;
                }
            }
            for &v in &seg.data[ia..ib] {
                if v.is_finite() {
                    lo = lo.min(v);
                    hi = hi.max(v);
                    any = true;
                }
            }
        }
        if any { (lo, hi) } else { (f32::NAN, f32::NAN) }
    }

    fn overlaps_insert(k: i64, dt: f64, t0: f64, t1: f64) -> bool {
        let c0 = k as f64 * dt;
        c0 <= t1 && c0 + dt >= t0
    }

    #[test]
    fn one_pixel_stays_on_the_same_column_grid() {
        let dt = quantize_dt(1.0);
        assert_eq!(stable_dt(1000.0 / 1001.0, Some(dt)), dt);
        assert_ne!(stable_dt(1000.0 / 800.0, Some(dt)), dt);
    }

    #[test]
    fn scroll_inside_the_margin_recomputes_nothing() {
        let mut store = ChannelStore::new();
        let mut rng = Rng(7);
        put(
            &mut store,
            0.0,
            20.0,
            (0..5_000).map(|_| rng.f() as f32).collect(),
        );
        let mut ports = Viewports::default();
        let mut spec = one_row(TimeWindow::Fixed { t0: 0.0, t1: 100.0 }, 100.0);
        ports.set(spec.clone());
        let first = ports.draw(&store, 10_000.0);
        assert_eq!(first[0].id, "main");
        assert!((first[0].view.t1 - 100.0).abs() < 1e-9);
        assert_eq!(first[0].rows[0].nslc.cha, "BHZ");
        assert!(first[0].rows[0].k0 < 0, "margin starts before the view");
        let before = first[0].rows[0].lo_hi.clone();
        assert!(first[0].rows[0].recomputed > 0);
        assert_eq!(first[0].rows[0].mode, DrawMode::Columns);
        spec.window = TimeWindow::Fixed {
            t0: 20.0,
            t1: 120.0,
        };
        ports.set(spec.clone());
        let second = ports.draw(&store, 10_000.0);
        let row = &second[0].rows[0];
        assert_eq!(row.recomputed, 0, "scroll stayed inside the cached margin");
        assert_eq!(row.dt, first[0].rows[0].dt);
        for (k, lo, hi) in &row.lo_hi {
            let old = before.iter().find(|(kk, _, _)| kk == k).unwrap();
            assert!(eq_sample(old.1, *lo) && eq_sample(old.2, *hi), "column {k}");
        }
        spec.px_width = 101.0;
        ports.set(spec);
        let resized = ports.draw(&store, 10_000.0);
        assert_eq!(resized[0].rows[0].dt, row.dt);
        assert_eq!(resized[0].rows[0].recomputed, 0);
    }

    #[test]
    fn archive_fill_on_the_left_recomputes_only_the_overlap() {
        let mut rng = Rng(11);
        let rate = 20.0;
        let right: Vec<f32> = (0..2_000).map(|_| (rng.f() * 1000.0) as f32).collect();
        let left: Vec<f32> = (0..2_000).map(|_| (rng.f() * 1000.0) as f32).collect();
        let mut store = ChannelStore::new();
        put(&mut store, 100.0, rate, right);
        let mut ports = Viewports::default();
        ports.set(one_row(TimeWindow::Fixed { t0: 0.0, t1: 200.0 }, 200.0));
        let first = ports.draw(&store, 10_000.0);
        let before = first[0].rows[0].lo_hi.clone();
        let dt = first[0].dt;
        let mut pyr = MinMaxPyramid::build(store.buffer(&nslc("BHZ")).unwrap());
        put(&mut store, 0.0, rate, left);
        let started = std::time::Instant::now();
        let outcome = pyr.sync(store.buffer(&nslc("BHZ")).unwrap());
        eprintln!(
            "left-half pyramid sync {outcome:?} in {:?}",
            started.elapsed()
        );
        assert!(
            matches!(outcome, crate::pyramid::SyncOutcome::Rebuilt),
            "a left fill may rebuild the pyramid; the column cache must stay local"
        );
        let buf_now = store.buffer(&nslc("BHZ")).unwrap();
        ports.note_samples(&nslc("BHZ"), 0.0, 100.0);
        let second = ports.draw(&store, 10_000.0);
        let row = &second[0].rows[0];
        let overlap = row
            .lo_hi
            .iter()
            .filter(|(k, _, _)| overlaps_insert(*k, dt, 0.0, 100.0))
            .count();
        // Column k+1 borrows column k's last sample, so the refresh extends
        // one column past the insert.
        let refreshed = row
            .lo_hi
            .iter()
            .filter(|(k, _, _)| {
                overlaps_insert(*k, dt, 0.0, 100.0) || overlaps_insert(*k - 1, dt, 0.0, 100.0)
            })
            .count();
        assert_eq!(row.recomputed, refreshed);
        assert!(refreshed > overlap);
        assert!(
            refreshed < row.lo_hi.len() / 2,
            "refreshed {refreshed} of {}",
            row.lo_hi.len()
        );
        for (k, lo, hi) in &row.lo_hi {
            if !overlaps_insert(*k, dt, 0.0, 100.0) {
                let old = before.iter().find(|(kk, _, _)| kk == k).unwrap();
                assert!(eq_sample(old.1, *lo) && eq_sample(old.2, *hi), "column {k}");
            }
            let (want_lo, want_hi) = brute_lo_hi(buf_now, dt, *k);
            assert!(
                eq_sample(*lo, want_lo) && eq_sample(*hi, want_hi),
                "column {k}"
            );
        }
    }

    #[test]
    fn columns_match_brute_force_across_gaps_and_rates() {
        let mut rng = Rng(99);
        for rate in [5.0, 25.0, 80.0] {
            let mut store = ChannelStore::new();
            let mut t = 1_000.0;
            for piece in 0..6 {
                let n = 40 + (rng.f() * 80.0) as usize;
                let data: Vec<f32> = (0..n).map(|_| (rng.f() - 0.5) as f32 * 50.0).collect();
                put(&mut store, t, rate, data);
                t += n as f64 / rate;
                if piece % 2 == 0 {
                    t += 3.5;
                }
            }
            let mut ports = Viewports::default();
            ports.set(one_row(TimeWindow::Fixed { t0: 1_000.0, t1: t }, 80.0));
            let drawn = ports.draw(&store, 10_000.0);
            let row = &drawn[0].rows[0];
            assert_eq!(row.mode, DrawMode::Columns, "rate {rate}");
            let buf = store.buffer(&nslc("BHZ")).unwrap();
            for (k, lo, hi) in &row.lo_hi {
                let (want_lo, want_hi) = brute_lo_hi(buf, row.dt, *k);
                assert!(
                    eq_sample(*lo, want_lo) && eq_sample(*hi, want_hi),
                    "rate {rate} column {k}"
                );
            }
        }
    }

    #[test]
    fn zoomed_in_row_is_a_polyline_of_the_samples() {
        let mut store = ChannelStore::new();
        let data: Vec<f32> = (0..40).map(|i| i as f32 * 0.5).collect();
        put(&mut store, 10.0, 10.0, data);
        let mut ports = Viewports::default();
        ports.set(one_row(TimeWindow::Fixed { t0: 10.0, t1: 11.0 }, 400.0));
        let drawn = ports.draw(&store, 10_000.0);
        let row = &drawn[0].rows[0];
        assert_eq!(row.mode, DrawMode::Polyline);
        assert!(row.dt * 10.0 < 1.0);
        let buf = store.buffer(&nslc("BHZ")).unwrap();
        for seg in buf.segments() {
            for i in 0..seg.len() {
                let t = seg.time_at(i);
                if !(10.0..11.0).contains(&t) {
                    continue;
                }
                let found = row.points.iter().find(|(pt, _)| (*pt - t).abs() < 1e-9);
                let Some((_, v)) = found else {
                    panic!("missing sample at {t}");
                };
                assert_eq!(*v, seg.data[i]);
            }
        }
        assert!(row.points.windows(2).all(|w| w[0].0 <= w[1].0));
    }

    fn half_range(row: &RowDraw) -> f64 {
        (row.y_max - row.y_min) * 0.5
    }

    #[test]
    fn leaving_a_loud_event_for_live_resets_the_scale_at_once() {
        let mut store = ChannelStore::new();
        put(
            &mut store,
            0.0,
            20.0,
            (0..200)
                .map(|i| if i % 2 == 0 { -80.0 } else { 80.0 })
                .collect(),
        );
        put(
            &mut store,
            900.0,
            20.0,
            (0..2_000)
                .map(|i| if i % 2 == 0 { -1.0 } else { 1.0 })
                .collect(),
        );
        let overlay = crate::event::FrameOverlay::default();
        let mut ports = Viewports::default();
        let mut spec = one_row(TimeWindow::Fixed { t0: 0.0, t1: 10.0 }, 100.0);
        ports.set(spec.clone());
        assert_eq!(ports.poll_frames(&store, 1_000.0, &overlay).len(), 1);

        spec.window = TimeWindow::Live { span_s: 60.0 };
        ports.set(spec);
        let quiet = &ports.draw(&store, 1_000.1)[0].rows[0];
        assert!(half_range(quiet) < 5.0, "{}", half_range(quiet));
    }

    #[test]
    fn held_scale_grows_immediately_and_eases_after_five_seconds() {
        let mut store = ChannelStore::new();
        put(
            &mut store,
            0.0,
            20.0,
            (0..200)
                .map(|i| if i % 2 == 0 { -80.0 } else { 80.0 })
                .collect(),
        );
        put(
            &mut store,
            20.0,
            20.0,
            (0..200)
                .map(|i| if i % 2 == 0 { -1.0 } else { 1.0 })
                .collect(),
        );
        let mut ports = Viewports::default();
        let mut spec = one_row(TimeWindow::Fixed { t0: 20.0, t1: 30.0 }, 100.0);
        ports.set(spec.clone());
        let quiet = &ports.draw(&store, 1_000.0)[0].rows[0];
        assert!(half_range(quiet) < 5.0, "{}", half_range(quiet));

        spec.window = TimeWindow::Fixed { t0: 0.0, t1: 10.0 };
        ports.set(spec.clone());
        let grown = &ports.draw(&store, 1_000.1)[0].rows[0];
        let wide = half_range(grown);
        assert!(wide > 40.0, "{wide}");
        assert!(!grown.easing);

        spec.window = TimeWindow::Fixed { t0: 20.0, t1: 30.0 };
        ports.set(spec);
        let hold = &ports.draw(&store, 1_001.0)[0].rows[0];
        assert!((half_range(hold) - wide).abs() < 1e-6);
        let still = &ports.draw(&store, 1_005.9)[0].rows[0];
        assert!((half_range(still) - wide).abs() < 1e-3);
        assert!(!still.easing);
        let eased = &ports.draw(&store, 1_006.0)[0].rows[0];
        let mid = half_range(eased);
        assert!(mid < wide && mid > 1.0, "{mid}");
        assert!(eased.easing);
    }

    #[test]
    fn ticks_across_scales_never_pass_now() {
        let now = 1_700_003_600.0;
        for span in [0.05, 1.0, 30.0, 600.0, 3_600.0, 86_400.0] {
            let mut ports = Viewports::default();
            let mut spec = one_row(
                TimeWindow::Fixed {
                    t0: now - span,
                    t1: now,
                },
                900.0,
            );
            spec.display.utc_offset_secs = 8 * 3600;
            ports.set(spec);
            let ticks = ports.draw(&ChannelStore::new(), now)[0].ticks.clone();
            assert!(ticks.iter().all(|tick| tick.t <= now + 1e-3), "span {span}");
            assert!(
                ticks
                    .iter()
                    .any(|tick| tick.major && tick.label.as_ref().is_some_and(|s| !s.is_empty())),
                "span {span}"
            );
        }
        let labels = |offset: i32| {
            let mut ports = Viewports::default();
            let mut spec = one_row(
                TimeWindow::Fixed {
                    t0: now - 3_600.0,
                    t1: now,
                },
                800.0,
            );
            spec.display.utc_offset_secs = offset;
            ports.set(spec);
            ports.draw(&ChannelStore::new(), now)[0]
                .ticks
                .iter()
                .filter_map(|tick| tick.label.clone())
                .collect::<Vec<_>>()
        };
        assert_ne!(labels(0), labels(8 * 3600));
    }

    #[test]
    fn axis_px_width_matches_css_ticks_and_keeps_column_width() {
        let window = TimeWindow::Fixed {
            t0: 1_000.0,
            t1: 1_100.0,
        };
        let now = 10_000.0;
        let draw = |px: f32, axis: f32| {
            let mut spec = one_row(window, px);
            spec.display.axis_px_width = axis;
            let mut ports = Viewports::default();
            assert!(ports.set(spec));
            ports.draw(&ChannelStore::new(), now).remove(0)
        };
        let retina = draw(2_000.0, 1_000.0);
        let css = draw(1_000.0, 0.0);
        let device = draw(2_000.0, 0.0);
        assert!(!retina.ticks.is_empty());
        assert_eq!(retina.ticks, css.ticks);
        assert_ne!(device.ticks, css.ticks);
        assert_eq!(retina.dt, device.dt);
        assert_ne!(retina.dt, css.dt);
    }

    #[test]
    fn frames_are_pushed_only_on_change_and_stay_under_thirty_hertz() {
        let mut store = ChannelStore::new();
        put(&mut store, 0.0, 20.0, vec![1.0; 2_000]);
        let mut ports = Viewports::default();
        ports.set(one_row(TimeWindow::Fixed { t0: 0.0, t1: 50.0 }, 100.0));
        let now = 10_000.0;
        let first = ports.poll_frames(&store, now, &crate::event::FrameOverlay::default());
        assert_eq!(first.len(), 1);
        let (meta, _) = crate::frame::decode_frame(&first[0]).unwrap();
        let spans = store.coverage(&nslc("BHZ"), meta.t0, meta.t1, now);
        assert_eq!(meta.rows[0].coverage.len(), spans.len());
        for (got, want) in meta.rows[0].coverage.iter().zip(&spans) {
            assert_eq!(got.state, crate::frame::coverage_name(want.state));
            assert!((got.t0 - want.t0).abs() < 1e-6 && (got.t1 - want.t1).abs() < 1e-6);
        }
        assert!(
            ports
                .poll_frames(&store, now, &crate::event::FrameOverlay::default())
                .is_empty(),
            "idle"
        );
        assert!(
            ports
                .poll_frames(&store, now + 30.0, &crate::event::FrameOverlay::default())
                .is_empty(),
            "a fixed window does not track the clock"
        );

        ports.note_samples(&nslc("BHZ"), 0.0, 1.0);
        assert!(
            ports
                .poll_frames(&store, now, &crate::event::FrameOverlay::default())
                .is_empty(),
            "a second frame at the same timestamp waits for the cap"
        );
        assert_eq!(
            ports
                .poll_frames(
                    &store,
                    now + 1.0 / 30.0,
                    &crate::event::FrameOverlay::default()
                )
                .len(),
            1
        );

        let mut live = Viewports::default();
        live.set(one_row(TimeWindow::Live { span_s: 50.0 }, 100.0));
        let mut frames = 0usize;
        for step in 0..100 {
            frames += live
                .poll_frames(
                    &store,
                    20_000.0 + step as f64 * 0.01,
                    &crate::event::FrameOverlay::default(),
                )
                .len();
        }
        assert!(
            frames <= 30 && frames > 10,
            "frames in one second: {frames}"
        );
    }

    #[test]
    fn easing_scale_sends_frames_at_a_low_rate() {
        let mut store = ChannelStore::new();
        put(
            &mut store,
            0.0,
            20.0,
            (0..200)
                .map(|i| if i % 2 == 0 { -80.0 } else { 80.0 })
                .collect(),
        );
        put(
            &mut store,
            20.0,
            20.0,
            (0..200)
                .map(|i| if i % 2 == 0 { -1.0 } else { 1.0 })
                .collect(),
        );
        let mut ports = Viewports::default();
        let mut spec = one_row(TimeWindow::Fixed { t0: 0.0, t1: 10.0 }, 100.0);
        ports.set(spec.clone());
        assert_eq!(
            ports
                .poll_frames(&store, 1_000.0, &crate::event::FrameOverlay::default())
                .len(),
            1
        );
        spec.window = TimeWindow::Fixed { t0: 20.0, t1: 30.0 };
        ports.set(spec);
        assert_eq!(
            ports
                .poll_frames(&store, 1_001.0, &crate::event::FrameOverlay::default())
                .len(),
            1
        );
        let mut frames = 0usize;
        let mut t = 1_006.0;
        while t <= 1_007.0 {
            frames += ports
                .poll_frames(&store, t, &crate::event::FrameOverlay::default())
                .len();
            t += 0.05;
        }
        assert!(
            (2..=6).contains(&frames),
            "ease frames over one second: {frames}"
        );
    }

    /// Release timing for a day of 30 channels. Run with
    /// `cargo test -p qn-engine --release --lib frame_timing -- --ignored --nocapture`.
    #[test]
    #[ignore = "release timing: 30 channels x 24 h x 100 Hz"]
    fn frame_timing_thirty_channels_one_day() {
        const RATE: f64 = 100.0;
        const DAY: usize = 24 * 3_600;
        const SAMPLES: usize = DAY * 100;
        let now = DAY as f64;
        let mut store = ChannelStore::new();
        let mut rows = Vec::with_capacity(30);
        for index in 0..30 {
            let nslc = Nslc::new("TW", &format!("S{index:02}"), "", "BHZ");
            store.insert_live(
                qn_core::Trace::new(nslc.clone(), 0.0, RATE, vec![1.0; SAMPLES]),
                now,
            );
            rows.push(RowSpec {
                nslc,
                kind: RowKind::Wave,
            });
        }
        let mut ports = Viewports::default();
        ports.set(ViewportSpec {
            id: "main".into(),
            rows,
            window: TimeWindow::Live { span_s: now },
            px_width: 1_600.0,
            display: DisplayOptions::default(),
        });
        let started = std::time::Instant::now();
        let full = ports.poll_frames(&store, now, &crate::event::FrameOverlay::default());
        let full_s = started.elapsed().as_secs_f64();
        assert_eq!(full.len(), 1);
        eprintln!(
            "full frame 30 x 24 h x 100 Hz: {full_s:.3} s, {} bytes",
            full[0].len()
        );

        for index in 0..30 {
            let nslc = Nslc::new("TW", &format!("S{index:02}"), "", "BHZ");
            store.insert_live(
                qn_core::Trace::new(nslc.clone(), now, RATE, vec![1.0; 100]),
                now + 1.0,
            );
            ports.note_samples(&nslc, now, now + 1.0);
        }
        let started = std::time::Instant::now();
        let tail = ports.poll_frames(&store, now + 1.0, &crate::event::FrameOverlay::default());
        let tail_s = started.elapsed().as_secs_f64();
        assert_eq!(tail.len(), 1);
        eprintln!("live tail frame (1 s appended on 30 channels): {tail_s:.3} s");

        let fill = Nslc::new("XX", "FILL", "", "BHZ");
        let half = SAMPLES / 2;
        let mut one = ChannelStore::new();
        one.insert_live(
            qn_core::Trace::new(fill.clone(), now / 2.0, RATE, vec![1.0; half]),
            now,
        );
        let mut pyramid = MinMaxPyramid::build(one.buffer(&fill).unwrap());
        one.insert_live(
            qn_core::Trace::new(fill.clone(), 0.0, RATE, vec![1.0; half]),
            now,
        );
        let started = std::time::Instant::now();
        let outcome = pyramid.sync(one.buffer(&fill).unwrap());
        eprintln!(
            "left-half pyramid rebuild of 24 h @ 100 Hz: {outcome:?} in {:.3} s",
            started.elapsed().as_secs_f64()
        );
    }

    #[test]
    fn spectrogram_fetch_widens_by_eight_seconds_and_stops_at_now() {
        let mut ports = Viewports::default();
        ports.set(spectro_spec(TimeWindow::Fixed {
            t0: 100.0,
            t1: 140.0,
        }));
        let wins = ports.visible_windows(200.0);
        assert_eq!(wins.len(), 1);
        assert!((wins[0].t0 - 92.0).abs() < 1e-9);
        assert!((wins[0].t1 - 148.0).abs() < 1e-9);

        ports.set(spectro_spec(TimeWindow::Live { span_s: 40.0 }));
        let live = ports.visible_windows(200.0);
        assert!((live[0].t0 - 152.0).abs() < 1e-9);
        assert!((live[0].t1 - 200.0).abs() < 1e-9);

        ports.set(one_row(
            TimeWindow::Fixed {
                t0: 100.0,
                t1: 140.0,
            },
            100.0,
        ));
        let wave = ports.visible_windows(200.0);
        assert!((wave[0].t0 - 60.0).abs() < 1e-9);
        assert!((wave[0].t1 - 180.0).abs() < 1e-9);
    }

    #[test]
    fn wave_filter_does_not_change_a_spectrogram() {
        let mut store = ChannelStore::new();
        let rate = 20.0;
        let data: Vec<f32> = (0..20 * 80)
            .map(|i| {
                let t = i as f64 / rate;
                (2.0 * std::f64::consts::PI * 5.0 * t).sin() as f32
            })
            .collect();
        put(&mut store, 0.0, rate, data);
        let window = TimeWindow::Fixed { t0: 10.0, t1: 40.0 };
        let overlay = crate::event::FrameOverlay::default();
        let mut plain = Viewports::default();
        plain.set(spectro_spec(window));
        let mut filtered = Viewports::default();
        let mut spec = spectro_spec(window);
        spec.display.filter = WaveFilter::Highpass;
        filtered.set(spec);
        let now = 1_000.0;
        let raw = plain.poll_frames(&store, now, &overlay);
        let high = filtered.poll_frames(&store, now, &overlay);
        let (_, raw_samples) = crate::frame::decode_frame(&raw[0]).unwrap();
        let (_, high_samples) = crate::frame::decode_frame(&high[0]).unwrap();
        assert!(raw_samples.iter().any(|v| v.is_finite()));
        assert_eq!(raw_samples.len(), high_samples.len());
        assert!(
            raw_samples
                .iter()
                .zip(&high_samples)
                .all(|(a, b)| a.to_bits() == b.to_bits())
        );
    }

    #[test]
    fn mixed_wave_and_spectrogram_frame_round_trips() {
        let mut store = ChannelStore::new();
        put(&mut store, 900.0, 20.0, vec![0.0; 20 * 400]);
        let t0 = 1_000.0;
        let t1 = 1_040.0;
        let now = 2_000.0;
        let mut ports = Viewports::default();
        ports.set(ViewportSpec {
            id: "main".into(),
            rows: vec![
                RowSpec {
                    nslc: nslc("BHZ"),
                    kind: RowKind::Spectrogram,
                },
                RowSpec {
                    nslc: nslc("BHZ"),
                    kind: RowKind::Wave,
                },
            ],
            window: TimeWindow::Fixed { t0, t1 },
            px_width: 100.0,
            display: DisplayOptions::default(),
        });
        let frames = ports.poll_frames(&store, now, &crate::event::FrameOverlay::default());
        assert_eq!(frames.len(), 1);
        let (meta, samples) = crate::frame::decode_frame(&frames[0]).unwrap();
        let wave_dt = stable_dt((t1 - t0) / 100.0, None);
        assert!((meta.dt - wave_dt).abs() < 1e-9);
        let (vk0, vk1) = view_columns(ColumnGrid::new(wave_dt), TimeView { t0, t1 });
        let (pk0, _) = padded_columns(vk0, vk1);
        assert_eq!(meta.k0, pk0);
        assert_eq!(meta.rows[0].mode, "spectrogram");
        assert_eq!(meta.rows[1].mode, "columns");
        assert!(meta.rows[1].grid.is_none());
        let grid = meta.rows[0].grid.as_ref().unwrap();
        assert!(grid.has_payload);
        assert!((grid.dt - meta.dt).abs() > 1e-6);
        assert_ne!(grid.k0, meta.k0);
        assert_eq!(
            meta.rows[0].count * 2,
            grid.cols as usize * grid.bins as usize
        );
        assert_eq!(
            samples.len(),
            meta.rows.iter().map(|row| row.count * 2).sum::<usize>()
        );
        let again = crate::frame::encode_frame(&meta, &samples).unwrap();
        let (back, values) = crate::frame::decode_frame(&again).unwrap();
        assert_eq!(back, meta);
        assert!(
            samples
                .iter()
                .zip(&values)
                .all(|(a, b)| a.to_bits() == b.to_bits())
        );
        assert!(samples.iter().any(|sample| sample.is_finite()));
    }

    #[test]
    fn spectrogram_payload_cadence() {
        let mut store = ChannelStore::new();
        put(&mut store, 0.0, 20.0, vec![0.0; 20 * 90]);
        let mut ports = Viewports::default();
        ports.set(spectro_spec(TimeWindow::Live { span_s: 32.0 }));
        let overlay = crate::event::FrameOverlay::default();

        let first = ports.poll_frames(&store, 100.1, &overlay);
        assert_eq!(first.len(), 1);
        let (meta, samples) = crate::frame::decode_frame(&first[0]).unwrap();
        assert!(meta.rows[0].grid.as_ref().unwrap().has_payload);
        assert!(samples.iter().any(|sample| sample.is_finite()));

        assert!(ports.poll_frames(&store, 100.1, &overlay).is_empty());

        let scrolled = ports.poll_frames(&store, 100.15, &overlay);
        assert_eq!(scrolled.len(), 1);
        let (meta, samples) = crate::frame::decode_frame(&scrolled[0]).unwrap();
        assert!(!meta.rows[0].grid.as_ref().unwrap().has_payload);
        assert!(samples.is_empty());
        assert_eq!(meta.rows[0].count, 0);

        ports.set(spectro_spec(TimeWindow::Live { span_s: 32.0 }));
        let forced = ports.poll_frames(&store, 100.25, &overlay);
        assert_eq!(forced.len(), 1);
        let (meta, samples) = crate::frame::decode_frame(&forced[0]).unwrap();
        assert!(meta.rows[0].grid.as_ref().unwrap().has_payload);
        assert!(!samples.is_empty());

        put(&mut store, 90.0, 20.0, vec![0.0; 20 * 70]);
        ports.note_samples(&nslc("BHZ"), 90.0, 160.0);
        let early = ports.poll_frames(&store, 100.35, &overlay);
        assert_eq!(early.len(), 1);
        let (meta, samples) = crate::frame::decode_frame(&early[0]).unwrap();
        assert!(!meta.rows[0].grid.as_ref().unwrap().has_payload);
        assert!(samples.is_empty());

        let later = ports.poll_frames(&store, 100.9, &overlay);
        assert_eq!(later.len(), 1);
        let (meta, samples) = crate::frame::decode_frame(&later[0]).unwrap();
        assert!(meta.rows[0].grid.as_ref().unwrap().has_payload);
        assert!(samples.iter().any(|sample| sample.is_finite()));
    }

    fn put_cha(store: &mut ChannelStore, cha: &str, start: f64, rate: f64, data: Vec<f32>) {
        store.insert_live(qn_core::Trace::new(nslc(cha), start, rate, data), 10_000.0);
    }

    fn sine_cha(amp: f32) -> Vec<f32> {
        let rate = 20.0;
        (0..20 * 80)
            .map(|i| {
                let t = i as f64 / rate;
                (f64::from(amp) * (2.0 * std::f64::consts::PI * t).sin()) as f32
            })
            .collect()
    }

    fn xy_spec(rows: Vec<RowSpec>, window: TimeWindow) -> ViewportSpec {
        ViewportSpec {
            id: "main".into(),
            rows,
            window,
            px_width: 100.0,
            display: DisplayOptions::default(),
        }
    }

    #[test]
    fn particle_fetch_covers_every_component_name_ending_at_now() {
        let mut ports = Viewports::default();
        ports.set(xy_spec(
            vec![RowSpec {
                nslc: Nslc::new("IU", "TATO", "00", "BHN"),
                kind: RowKind::ParticleMotion,
            }],
            TimeWindow::Fixed {
                t0: 0.0,
                t1: 5_000.0,
            },
        ));
        let now = 1_000.0;
        let wins = ports.visible_windows(now);
        assert_eq!(wins.len(), 5);
        for (win, cha) in wins.iter().zip(["BHZ", "BHN", "BHE", "BH1", "BH2"]) {
            assert_eq!(win.nslc, Nslc::new("IU", "TATO", "00", cha));
            assert!(win.t1 <= now + 1e-9);
            assert!((win.t0 - (now - 300.0)).abs() < 1e-6);
            assert!((win.t1 - now).abs() < 1e-6);
        }
    }

    #[test]
    fn spectra_fetch_is_the_view_clamped_to_now() {
        let mut ports = Viewports::default();
        ports.set(xy_spec(
            vec![RowSpec {
                nslc: nslc("BHZ"),
                kind: RowKind::Spectra,
            }],
            TimeWindow::Fixed {
                t0: 100.0,
                t1: 180.0,
            },
        ));
        let held = ports.visible_windows(1_000.0);
        assert_eq!(held.len(), 1);
        assert!((held[0].t0 - 100.0).abs() < 1e-9);
        assert!((held[0].t1 - 180.0).abs() < 1e-9);

        ports.set(xy_spec(
            vec![RowSpec {
                nslc: nslc("BHZ"),
                kind: RowKind::Spectra,
            }],
            TimeWindow::Fixed {
                t0: 100.0,
                t1: 2_000.0,
            },
        ));
        let clamped = ports.visible_windows(1_000.0);
        assert_eq!(clamped.len(), 1);
        assert!((clamped[0].t0 - (-900.0)).abs() < 1e-6);
        assert!((clamped[0].t1 - 1_000.0).abs() < 1e-6);
    }

    #[test]
    fn mixed_frame_round_trips_spectra_and_particle_rows() {
        let mut store = ChannelStore::new();
        put_cha(&mut store, "BHZ", 980.0, 20.0, sine_cha(1.0));
        put_cha(&mut store, "BHN", 980.0, 20.0, sine_cha(0.5));
        put_cha(&mut store, "BHE", 980.0, 20.0, sine_cha(2.0));
        let t0 = 1_000.0;
        let t1 = 1_040.0;
        let now = 2_000.0;
        let mut ports = Viewports::default();
        ports.set(xy_spec(
            vec![
                RowSpec {
                    nslc: nslc("BHZ"),
                    kind: RowKind::Wave,
                },
                RowSpec {
                    nslc: nslc("BHZ"),
                    kind: RowKind::Spectrogram,
                },
                RowSpec {
                    nslc: nslc("BHZ"),
                    kind: RowKind::Spectra,
                },
                RowSpec {
                    nslc: nslc("BHZ"),
                    kind: RowKind::ParticleMotion,
                },
            ],
            TimeWindow::Fixed { t0, t1 },
        ));
        let frames = ports.poll_frames(&store, now, &crate::event::FrameOverlay::default());
        assert_eq!(frames.len(), 1);
        let (meta, samples) = crate::frame::decode_frame(&frames[0]).unwrap();
        let wave_dt = stable_dt((t1 - t0) / 100.0, None);
        assert!((meta.dt - wave_dt).abs() < 1e-9);
        let (vk0, vk1) = view_columns(ColumnGrid::new(wave_dt), TimeView { t0, t1 });
        let (pk0, _) = padded_columns(vk0, vk1);
        assert_eq!(meta.k0, pk0);
        assert_eq!(meta.rows[0].mode, "columns");
        assert!(meta.rows[0].grid.is_none());
        assert!(meta.rows[0].xy.is_none());
        assert_eq!(meta.rows[1].mode, "spectrogram");
        assert!(meta.rows[1].xy.is_none());
        assert!(meta.rows[1].grid.as_ref().unwrap().has_payload);
        let spectra = meta.rows[2].xy.as_ref().unwrap();
        assert_eq!(meta.rows[2].mode, "xy");
        assert!(meta.rows[2].grid.is_none());
        assert_eq!(spectra.kind, "spectra");
        assert!(spectra.x_log);
        assert!(meta.rows[2].count > 0);
        let particle = meta.rows[3].xy.as_ref().unwrap();
        assert_eq!(particle.kind, "particle");
        assert!(!particle.x_log);
        assert!(particle.missing.is_empty());
        assert!(meta.rows[3].count > 0);
        assert_eq!(
            samples.len(),
            meta.rows.iter().map(|row| row.count * 2).sum::<usize>()
        );
        let again = crate::frame::encode_frame(&meta, &samples).unwrap();
        let (back, values) = crate::frame::decode_frame(&again).unwrap();
        assert_eq!(back, meta);
        assert!(
            samples
                .iter()
                .zip(&values)
                .all(|(a, b)| a.to_bits() == b.to_bits())
        );
    }

    #[test]
    fn xy_rows_reuse_until_the_window_moves_a_second() {
        let mut store = ChannelStore::new();
        let seconds = 40.0;
        let n = (20.0 * seconds) as usize;
        for (cha, amp) in [("BHZ", 1.0f32), ("BHN", 0.5), ("BHE", -0.5)] {
            let data: Vec<f32> = (0..n)
                .map(|i| {
                    (f64::from(amp) * (2.0 * std::f64::consts::PI * i as f64 / 20.0).sin()) as f32
                })
                .collect();
            put_cha(&mut store, cha, 0.0, 20.0, data);
        }
        let rows = vec![
            RowSpec {
                nslc: nslc("BHZ"),
                kind: RowKind::Spectra,
            },
            RowSpec {
                nslc: nslc("BHZ"),
                kind: RowKind::ParticleMotion,
            },
        ];
        let mut ports = Viewports::default();
        let mut spec = xy_spec(rows, TimeWindow::Fixed { t0: 0.0, t1: 20.0 });
        ports.set(spec.clone());
        let first = ports.draw(&store, 10_000.0);
        assert!(first[0].rows.iter().all(|row| row.recomputed > 0));
        let saved: Vec<Vec<f32>> = first[0]
            .rows
            .iter()
            .map(|row| row.xy.as_ref().unwrap().points.clone())
            .collect();
        assert!(saved.iter().all(|points| !points.is_empty()));

        spec.window = TimeWindow::Fixed { t0: 0.4, t1: 20.4 };
        ports.set(spec.clone());
        let slid = ports.draw(&store, 10_000.0);
        assert!(slid[0].rows.iter().all(|row| row.recomputed == 0));
        for (row, prev) in slid[0].rows.iter().zip(&saved) {
            assert_eq!(&row.xy.as_ref().unwrap().points, prev);
        }

        ports.note_samples(&nslc("BHN"), 0.0, 1.0);
        spec.window = TimeWindow::Fixed { t0: 0.5, t1: 20.5 };
        ports.set(spec.clone());
        let touched = ports.draw(&store, 10_000.0);
        assert_eq!(touched[0].rows[0].recomputed, 0);
        assert_eq!(touched[0].rows[1].recomputed, 1);
        assert_eq!(&touched[0].rows[0].xy.as_ref().unwrap().points, &saved[0]);

        spec.window = TimeWindow::Fixed { t0: 1.0, t1: 21.0 };
        ports.set(spec.clone());
        let boundary = ports.draw(&store, 10_000.0);
        assert_eq!(boundary[0].rows[0].recomputed, 1);
        assert_eq!(boundary[0].rows[1].recomputed, 0);
    }

    #[test]
    fn wave_filter_does_not_change_spectra_or_particle_motion() {
        let mut store = ChannelStore::new();
        put_cha(&mut store, "BHZ", 0.0, 20.0, sine_cha(1.0));
        put_cha(&mut store, "BHN", 0.0, 20.0, sine_cha(0.4));
        put_cha(&mut store, "BHE", 0.0, 20.0, sine_cha(0.8));
        let rows = vec![
            RowSpec {
                nslc: nslc("BHZ"),
                kind: RowKind::Spectra,
            },
            RowSpec {
                nslc: nslc("BHZ"),
                kind: RowKind::ParticleMotion,
            },
        ];
        let window = TimeWindow::Fixed { t0: 5.0, t1: 25.0 };
        let overlay = crate::event::FrameOverlay::default();
        let mut plain = Viewports::default();
        plain.set(xy_spec(rows.clone(), window));
        let mut filtered = Viewports::default();
        let mut spec = xy_spec(rows, window);
        spec.display.filter = WaveFilter::Highpass;
        filtered.set(spec);
        let now = 1_000.0;
        let raw = plain.poll_frames(&store, now, &overlay);
        let high = filtered.poll_frames(&store, now, &overlay);
        let (_, raw_samples) = crate::frame::decode_frame(&raw[0]).unwrap();
        let (_, high_samples) = crate::frame::decode_frame(&high[0]).unwrap();
        assert!(raw_samples.iter().any(|sample| sample.is_finite()));
        assert_eq!(raw_samples.len(), high_samples.len());
        assert!(
            raw_samples
                .iter()
                .zip(&high_samples)
                .all(|(a, b)| a.to_bits() == b.to_bits())
        );
    }
}
