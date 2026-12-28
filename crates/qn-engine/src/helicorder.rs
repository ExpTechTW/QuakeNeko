//! Helicorder frames. One absolute column grid covers every line, so a sample
//! on a line boundary belongs to exactly one column.
//!
//! The actor is the only writer. A helicorder fetches one unpadded window and
//! emits at most twice a second: when its spec, samples, or coverage change,
//! or when the last line's index rolls. A clock tick by itself does not emit.
//!
//! With a display filter each line is filtered on its own, from a warm-up
//! stretch before it, and its columns are cached until samples land in that
//! line or its warm-up. New live samples only refilter the newest line.
//!
//! A wave line that comes out bit for bit as the previous frame sent it is
//! sent `kept` (no samples; the page keeps its copy), so a live frame carries
//! only the lines that changed, usually the newest. A spec change, a line
//! roll and a new `half` send every line again, as does the first frame.

use std::collections::{BTreeMap, BTreeSet};
use std::mem::take;

use qn_core::{Epoch, Nslc, TraceBuffer};
use serde::{Deserialize, Serialize};

use crate::frame::{
    FrameMeta, GridMeta, HelicorderMeta, RowMeta, SpanMeta, TickMeta, coverage_name, encode_frame,
};
use crate::memory::{DrawingMemory, list_bytes};
use crate::pyramid::{Column, ColumnGrid, Dirty, EnvelopeCache, MinMaxPyramid};
use crate::spectro::{
    SpectroCache, next_pow2_seconds, normalize_spectro_window_s, spectro_window_sizes,
};
use crate::store::{ChannelStore, VisibleWindow};
use crate::time_axis::{CivilTime, TimeView};
use crate::viewport::{
    DisplayBand, DisplayOptions, RowKind, ViewportId, WaveFilter, apply_band, buffer_ids,
    checked_band,
};
use crate::xy::{self, XyCache};

/// At most two helicorder frames per second of engine time.
const MIN_EMIT_DT: f64 = 0.5;

const LINE_SECONDS: [f64; 5] = [300.0, 600.0, 900.0, 1800.0, 3600.0];
const MIN_COLUMNS: f32 = 64.0;
const MAX_COLUMNS_PX: f32 = 4096.0;

/// One helicorder. `end` of `None` follows now; a fixed end is clamped to now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HelicorderSpec {
    pub id: ViewportId,
    pub nslc: Nslc,
    /// One of 300, 600, 900, 1800, 3600.
    pub line_s: f64,
    /// Line count, `1..=288`.
    pub lines: u32,
    pub end: Option<Epoch>,
    pub px_width: f32,
    pub display: DisplayOptions,
    /// Display mode (`wave`, `spectrogram`, `spectra`, `particle_motion`).
    #[serde(default)]
    pub kind: RowKind,
    /// Optional STFT window duration in seconds when `kind == RowKind::Spectrogram`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spectro_window_s: Option<f64>,
}

#[derive(Default)]
pub(crate) struct Helicorders {
    slots: Vec<HelicorderSlot>,
    pending: Vec<(Nslc, Epoch, Epoch)>,
    /// Lines for the log, taken by [`Helicorders::take_problems`].
    problems: Vec<String>,
}

/// What the filtered line cache was computed for.
#[derive(Clone, Debug, PartialEq)]
struct FilterKey {
    filter: WaveFilter,
    nslc: Nslc,
    line_s: f64,
    cols: i64,
    offset: i32,
}

struct HelicorderSlot {
    spec: HelicorderSpec,
    /// The buffers behind the caches below, see [`buffer_ids`].
    buffers: Vec<Option<u64>>,
    pyramid: MinMaxPyramid,
    env: EnvelopeCache,
    half: Option<f64>,
    spec_dirty: bool,
    coverage_dirty: bool,
    pending_emit: bool,
    last_emit: Option<Epoch>,
    last_line: Option<i64>,
    /// Filtered columns per line index, valid for `filter_key`.
    filtered: BTreeMap<i64, Vec<Column>>,
    filter_key: Option<FilterKey>,
    /// Pyramid generation the filtered lines were last checked against, so
    /// samples removed from the buffer (a clear, the retention trim, an
    /// eviction) also drop the lines that showed them.
    filter_generation: u64,
    /// Filter problems already reported for the current filter.
    filter_reported: BTreeSet<String>,
    /// Incremental spectrogram cache covering the full helicorder span.
    spectro: SpectroCache,
    /// Line indices whose spectrogram textures have already been sent to the frontend.
    spectro_sent_lines: BTreeSet<i64>,
    /// Sample ranges accumulated for this slot since its last emitted frame
    /// (preserved across the 0.5 s emit throttle so archive chunks are never dropped).
    pending_ranges: Vec<(Epoch, Epoch)>,
    /// Spectra / particle-motion cache for XY helicorder views.
    xy: XyCache,
    /// The wave lines as the last wave frame left them on the page.
    wave_sent: Option<SentWave>,
}

/// Every wave line the page holds after the last wave frame, so a line that
/// comes out the same goes out `kept`.
struct SentWave {
    l_first: i64,
    cols: usize,
    half: f64,
    /// `lo, hi` pairs, `cols` per line, oldest line first.
    samples: Vec<f32>,
}

impl SentWave {
    /// True when line `i` of `samples` is bit for bit what the page holds.
    fn holds(&self, i: usize, line: &[f32]) -> bool {
        let at = i * self.cols * 2;
        self.samples.get(at..at + line.len()).is_some_and(|sent| {
            sent.iter()
                .zip(line)
                .all(|(a, b)| a.to_bits() == b.to_bits())
        })
    }
}

impl HelicorderSlot {
    /// Drops everything drawn from the channel's samples.
    fn forget_samples(&mut self) {
        self.pyramid = MinMaxPyramid::new();
        self.env = EnvelopeCache::new();
        self.filtered.clear();
        self.spectro = SpectroCache::new();
        self.spectro_sent_lines.clear();
        self.xy = XyCache::new();
    }

    /// Drops cached filtered lines whose span or warm-up overlaps `ranges`.
    fn invalidate_lines(&mut self, layout: &Layout, ranges: &[(Epoch, Epoch)]) {
        if self.filtered.is_empty() {
            return;
        }
        let pad = warmup_s(self.spec.display.filter);
        self.filtered.retain(|line, _| {
            let k = layout.k_of(*line);
            let t0 = k as f64 * layout.dt - pad;
            let t1 = (k + layout.cols) as f64 * layout.dt;
            !ranges.iter().any(|(a, b)| *a < t1 && *b > t0)
        });
    }
}

struct Layout {
    line_s: f64,
    cols: i64,
    dt: f64,
    shift: i64,
    l_first: i64,
    l_last: i64,
    offset: i32,
    follows_now: bool,
}

impl Layout {
    fn t_of(&self, line: i64) -> f64 {
        line as f64 * self.line_s - f64::from(self.offset)
    }

    fn k_of(&self, line: i64) -> i64 {
        line.saturating_mul(self.cols).saturating_add(self.shift)
    }
}

impl Helicorders {
    /// What the drum records keep.
    pub(crate) fn memory(&self) -> DrawingMemory {
        let mut sum = DrawingMemory::default();
        for slot in &self.slots {
            let filtered: usize = slot.filtered.values().map(list_bytes).sum();
            let sent = slot
                .wave_sent
                .as_ref()
                .map_or(0, |s| list_bytes(&s.samples));
            sum += DrawingMemory {
                rows: 1,
                levels: slot.pyramid.bytes(),
                columns: slot.env.bytes() + filtered + sent,
                spectra: slot.spectro.bytes() + slot.xy.bytes(),
            };
        }
        sum
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Inserts or replaces `spec`. Returns false when the spec cannot be drawn.
    pub(crate) fn set(&mut self, spec: HelicorderSpec) -> bool {
        if !spec_ok(&spec) {
            return false;
        }
        if let Some(slot) = self.slots.iter_mut().find(|s| s.spec.id == spec.id) {
            let same_channel = slot.spec.nslc == spec.nslc;
            let same_kind = slot.spec.kind == spec.kind;
            let grid_changed = (slot.spec.line_s - spec.line_s).abs() > 1e-9
                || column_count(slot.spec.px_width) != column_count(spec.px_width);
            let filter_changed = slot.spec.display.filter != spec.display.filter;
            if !same_channel {
                slot.forget_samples();
                slot.pending_ranges.clear();
                slot.half = None;
            } else {
                if grid_changed {
                    slot.env.invalidate();
                    slot.spectro_sent_lines.clear();
                    slot.half = None;
                }
                if !same_kind {
                    slot.spectro = SpectroCache::new();
                    slot.spectro_sent_lines.clear();
                    slot.pending_ranges.clear();
                    slot.xy = XyCache::new();
                }
            }
            if filter_changed || slot.spec.spectro_window_s != spec.spectro_window_s {
                slot.half = None;
                slot.filter_reported.clear();
                slot.spectro_sent_lines.clear();
            }
            slot.spec = spec;
            slot.spec_dirty = true;
        } else {
            self.slots.push(HelicorderSlot {
                spec,
                buffers: Vec::new(),
                pyramid: MinMaxPyramid::new(),
                env: EnvelopeCache::new(),
                half: None,
                spec_dirty: true,
                coverage_dirty: false,
                pending_emit: false,
                last_emit: None,
                last_line: None,
                filtered: BTreeMap::new(),
                filter_key: None,
                filter_generation: 0,
                filter_reported: BTreeSet::new(),
                spectro: SpectroCache::new(),
                spectro_sent_lines: BTreeSet::new(),
                pending_ranges: Vec::new(),
                xy: XyCache::new(),
                wave_sent: None,
            });
        }
        true
    }

    /// Problems found while drawing (an invalid filter), each reported once.
    pub(crate) fn take_problems(&mut self) -> Vec<String> {
        take(&mut self.problems)
    }

    pub(crate) fn remove(&mut self, id: &str) -> bool {
        let before = self.slots.len();
        self.slots.retain(|s| s.spec.id != id);
        self.slots.len() != before
    }

    /// One unpadded window per helicorder: the first line through `min(now, last line end)`.
    pub(crate) fn visible_windows(&self, now: Epoch) -> Vec<VisibleWindow> {
        let mut out = Vec::new();
        for slot in &self.slots {
            let Some(layout) = layout(&slot.spec, now) else {
                continue;
            };
            let t0 = layout.t_of(layout.l_first);
            let t1 = now.min(layout.t_of(layout.l_last) + layout.line_s);
            if t0.is_finite() && t1.is_finite() && t1 > t0 {
                out.push(VisibleWindow {
                    viewer: slot.spec.id.clone(),
                    nslc: slot.spec.nslc.clone(),
                    t0,
                    t1,
                });
                if slot.spec.kind == RowKind::ParticleMotion {
                    let pv = xy::particle_window(TimeView { t0, t1 });
                    for cand in xy::candidates(&slot.spec.nslc) {
                        if cand != slot.spec.nslc {
                            out.push(VisibleWindow {
                                viewer: slot.spec.id.clone(),
                                nslc: cand,
                                t0: pv.t0,
                                t1: pv.t1,
                            });
                        }
                    }
                }
            }
        }
        out
    }

    pub(crate) fn note_samples(&mut self, nslc: &Nslc, t0: Epoch, t1: Epoch) {
        if t0.is_finite() && t1.is_finite() && t1 > t0 {
            self.pending.push((nslc.clone(), t0, t1));
        }
    }

    /// Coverage for every helicorder changed (an archive reply with no samples).
    pub(crate) fn note_coverage(&mut self) {
        for slot in &mut self.slots {
            slot.coverage_dirty = true;
        }
    }

    pub(crate) fn poll_frames(&mut self, store: &ChannelStore, now: Epoch) -> Vec<Vec<u8>> {
        if !now.is_finite() {
            return Vec::new();
        }
        let pending = take(&mut self.pending);
        let mut out = Vec::new();
        for slot in &mut self.slots {
            let new_ranges: Vec<(Epoch, Epoch)> = pending
                .iter()
                .filter(|(nslc, _, _)| match slot.spec.kind {
                    RowKind::ParticleMotion => {
                        xy::candidates(&slot.spec.nslc).iter().any(|c| c == nslc)
                    }
                    _ => nslc == &slot.spec.nslc,
                })
                .map(|(_, t0, t1)| (*t0, *t1))
                .collect();
            if !new_ranges.is_empty() {
                slot.pending_ranges.extend(new_ranges);
                slot.pending_emit = true;
            }
            let Some(layout) = layout(&slot.spec, now) else {
                continue;
            };
            let line_changed = slot.last_line != Some(layout.l_last);
            let reason =
                slot.spec_dirty || slot.pending_emit || slot.coverage_dirty || line_changed;
            if !reason {
                continue;
            }
            if !emit_due(slot.last_emit, now) {
                slot.pending_emit = true;
                continue;
            }
            let ranges = take(&mut slot.pending_ranges);
            if !ranges.is_empty() {
                slot.invalidate_lines(&layout, &ranges);
            }
            out.push(render(
                slot,
                store,
                now,
                &layout,
                &ranges,
                &mut self.problems,
            ));
            slot.spec_dirty = false;
            slot.pending_emit = false;
            slot.coverage_dirty = false;
            slot.last_emit = Some(now);
            slot.last_line = Some(layout.l_last);
        }
        out
    }
}

fn spec_ok(spec: &HelicorderSpec) -> bool {
    LINE_SECONDS
        .iter()
        .any(|line| (spec.line_s - line).abs() < 1e-9)
        && (1..=288).contains(&spec.lines)
        && spec.px_width.is_finite()
        && spec.px_width > 0.0
        && spec.end.is_none_or(|t| t.is_finite())
}

fn column_count(px_width: f32) -> i64 {
    let n = px_width.ceil().clamp(MIN_COLUMNS, MAX_COLUMNS_PX);
    n as i64
}

fn layout(spec: &HelicorderSpec, now: Epoch) -> Option<Layout> {
    if !now.is_finite() || !spec_ok(spec) {
        return None;
    }
    let cols = column_count(spec.px_width);
    let dt = spec.line_s / cols as f64;
    if !(dt.is_finite() && dt > 0.0) {
        return None;
    }
    let anchor = match spec.end {
        Some(t) => t.min(now),
        None => now,
    };
    let offset = spec.display.utc_offset_secs;
    let l_last = line_index(anchor, spec.line_s, offset);
    let l_first = l_last - i64::from(spec.lines) + 1;
    let shift = ((-f64::from(offset)) / dt).floor() as i64;
    Some(Layout {
        line_s: spec.line_s,
        cols,
        dt,
        shift,
        l_first,
        l_last,
        offset,
        follows_now: spec.end.is_none_or(|t| t >= now),
    })
}

fn line_index(t: f64, line_s: f64, offset: i32) -> i64 {
    ((t + f64::from(offset)) / line_s).floor() as i64
}

fn emit_due(last: Option<Epoch>, now: Epoch) -> bool {
    match last {
        None => true,
        Some(prev) => now - prev + 1e-6 >= MIN_EMIT_DT,
    }
}

fn render(
    slot: &mut HelicorderSlot,
    store: &ChannelStore,
    now: Epoch,
    layout: &Layout,
    ranges: &[(Epoch, Epoch)],
    problems: &mut Vec<String>,
) -> Vec<u8> {
    let nslc = slot.spec.nslc.clone();
    let id = slot.spec.id.clone();
    let axis = axis_px(&slot.spec);
    // A channel that was dropped and came back may hold other samples at the
    // same times.
    let buffers = buffer_ids(store, slot.spec.kind, &nslc);
    if slot.buffers != buffers {
        slot.buffers = buffers;
        slot.forget_samples();
    }
    let buf = store.buffer(&nslc);
    let rate = buf.and_then(TraceBuffer::rate).unwrap_or(0.0);
    let n_lines = (layout.l_last - layout.l_first + 1) as usize;
    let band = checked_band(
        slot.spec.display.filter,
        buf.and_then(TraceBuffer::rate),
        slot.spec.end.is_some(),
        ("helicorder", &id),
        &nslc,
        &mut slot.filter_reported,
        problems,
    );

    match slot.spec.kind {
        RowKind::Spectrogram => {
            slot.wave_sent = None;
            return render_spectrogram(slot, store, now, layout, ranges, band, rate, axis);
        }
        RowKind::Spectra | RowKind::ParticleMotion => {
            slot.wave_sent = None;
            return render_xy(slot, store, now, layout, ranges, band, rate);
        }
        RowKind::Wave => {}
    }

    let cols = layout.cols as usize;
    let k0 = layout.k_of(layout.l_first);
    let k1 = k0 + (n_lines * cols) as i64;
    let raw = match (band, buf) {
        (Some(band), Some(buf)) => filtered_columns(slot, buf, layout, band),
        _ => read_columns(
            &mut slot.pyramid,
            &mut slot.env,
            buf,
            ColumnGrid::new(layout.dt),
            k0,
            k1,
        ),
    };

    let mut prepared = Vec::with_capacity(n_lines);
    let mut epochs = Vec::with_capacity(n_lines);
    for i in 0..n_lines {
        let line = layout.l_first + i as i64;
        let t_line = layout.t_of(line);
        epochs.push(t_line);
        let k_line = layout.k_of(line);
        let mut pairs = Vec::with_capacity(cols);
        for c in 0..cols {
            let column = raw.get(i * cols + c).copied().unwrap_or(Column::EMPTY);
            let start = (k_line + c as i64) as f64 * layout.dt;
            if !start.is_finite() || start >= now || column.is_empty() {
                pairs.push((f32::NAN, f32::NAN));
            } else {
                pairs.push((column.lo, column.hi));
            }
        }
        demean(&mut pairs);
        prepared.push(pairs);
    }

    let mut peaks = Vec::new();
    for pairs in &prepared {
        if let Some(peak) = line_peak(pairs) {
            peaks.push(peak);
        }
    }
    let half = if peaks.is_empty() {
        1.0
    } else {
        hold_half(slot.half, 2.0 * median(&mut peaks))
    };
    slot.half = Some(half);
    for pairs in &mut prepared {
        clamp_line(pairs, half);
    }

    let mut lines = Vec::with_capacity(n_lines * cols * 2);
    for pairs in &prepared {
        for (lo, hi) in pairs {
            lines.push(*lo);
            lines.push(*hi);
        }
    }
    // What the page holds, unless this frame has to send every line again: a
    // spec change (window, span, channel, filter, kind, width; also how a page
    // that subscribes later gets them all), a line roll, a new `half`.
    let sent = take(&mut slot.wave_sent).filter(|sent| {
        !slot.spec_dirty
            && sent.l_first == layout.l_first
            && sent.cols == cols
            && sent.half.to_bits() == half.to_bits()
            && sent.samples.len() == lines.len()
    });
    let mut samples = Vec::new();
    let mut rows = Vec::with_capacity(n_lines);
    for (i, line) in lines.chunks_exact(cols * 2).enumerate() {
        let kept = sent.as_ref().is_some_and(|sent| sent.holds(i, line));
        if !kept {
            samples.extend_from_slice(line);
        }
        let t_line = epochs[i];
        rows.push(RowMeta {
            label: line_label(t_line, layout.offset, i == 0),
            rate,
            y_min: -half,
            y_max: half,
            latency_s: None,
            mode: "columns".to_string(),
            count: if kept { 0 } else { cols },
            coverage: line_coverage(store, &nslc, t_line, layout.line_s, now),
            picks: Vec::new(),
            arrivals: Vec::new(),
            grid: None,
            xy: None,
            kept,
        });
    }
    slot.wave_sent = Some(SentWave {
        l_first: layout.l_first,
        cols,
        half,
        samples: lines,
    });

    let t_last = epochs.last().copied().unwrap_or(now);
    let follows = layout.follows_now;
    let meta = FrameMeta {
        viewport: id,
        now,
        t0: 0.0,
        t1: layout.line_s,
        dt: layout.dt,
        k0: 0,
        rows,
        ticks: minute_ticks(layout.line_s, axis),
        helicorder: Some(HelicorderMeta {
            line_s: layout.line_s,
            lines: epochs,
            now_line: follows.then_some(n_lines.saturating_sub(1)),
            now_offset_s: follows.then_some(now - t_last),
            half,
        }),
    };
    encode_frame(&meta, &samples).expect("helicorder payload matches the row counts")
}

#[allow(clippy::too_many_arguments)]
fn render_spectrogram(
    slot: &mut HelicorderSlot,
    store: &ChannelStore,
    now: Epoch,
    layout: &Layout,
    ranges: &[(Epoch, Epoch)],
    band: Option<DisplayBand>,
    rate: f64,
    axis: f32,
) -> Vec<u8> {
    /// Target horizontal columns per helicorder line (same density as WavePane).
    const HELI_SPECTRO_COLS_PER_LINE: f64 = 1024.0;
    /// Cap total spectrogram floats across all helicorder lines (~8 MiB max even on 24h @ 100 Hz).
    const HELI_SPECTRO_MAX_FLOATS: f64 = 2_000_000.0;

    let nslc = slot.spec.nslc.clone();
    let id = slot.spec.id.clone();
    let n_lines = (layout.l_last - layout.l_first + 1) as usize;
    let epochs: Vec<Epoch> = (0..n_lines)
        .map(|i| layout.t_of(layout.l_first + i as i64))
        .collect();
    let t_first = epochs.first().copied().unwrap_or(now - layout.line_s);
    let t_last = epochs.last().copied().unwrap_or(now);
    let t_end = now.min(t_last + layout.line_s).max(t_first + 1.0);
    let window_s = normalize_spectro_window_s(slot.spec.spectro_window_s);

    let line_rolled = slot.last_line != Some(layout.l_last);
    if slot.spec_dirty || line_rolled {
        slot.spectro_sent_lines.clear();
    }

    let grid_opt = store.buffer(&nslc).map(|buf| {
        let dt_override = buf.rate().filter(|r| r.is_finite() && *r > 0.0).map(|r| {
            let (nperseg, nfft) = spectro_window_sizes(r, window_s);
            let bins = (nfft / 2).max(1);
            let w = nperseg as f64 / r;
            let total_span = (t_end - t_first).max(layout.line_s);
            let from_line = layout.line_s / HELI_SPECTRO_COLS_PER_LINE;
            let from_budget = (total_span * bins as f64) / HELI_SPECTRO_MAX_FLOATS;
            next_pow2_seconds(from_line.max(from_budget).max(w / 8.0))
        });
        slot.spectro.update_with_dt(
            buf,
            TimeView {
                t0: t_first,
                t1: t_end,
            },
            now,
            ranges,
            band,
            window_s,
            dt_override,
        )
    });

    let mut samples = Vec::new();
    let mut rows = Vec::with_capacity(n_lines);
    let all_values = slot.spectro.values();
    let pad_s = window_s.max(layout.dt);
    for (i, &t_line) in epochs.iter().enumerate() {
        let line_idx = layout.l_first + i as i64;
        let t_line_end = t_line + layout.line_s;
        let touched = ranges
            .iter()
            .any(|(a, b)| *a < t_line_end + pad_s && *b > t_line - pad_s);
        let want_payload =
            !slot.spectro_sent_lines.contains(&line_idx) || touched || slot.spec_dirty;
        let (line_count, grid_meta) = if let Some(grid) = grid_opt.as_ref()
            && grid.cols > 0
            && grid.bins > 0
            && grid.dt > 0.0
        {
            let bins = grid.bins as usize;
            let total_cols = grid.cols as i64;
            let c_start = ((t_line / grid.dt).floor() as i64 - grid.k0).clamp(0, total_cols);
            let c_end = ((t_line_end / grid.dt).ceil() as i64 - grid.k0).clamp(c_start, total_cols);
            let start_idx = (c_start as usize).saturating_mul(bins);
            let end_idx = (c_end as usize).saturating_mul(bins).min(all_values.len());
            let actual_cols = if bins > 0 && end_idx > start_idx {
                (end_idx - start_idx) / bins
            } else {
                0
            };
            let n_floats = actual_cols.saturating_mul(bins);
            let aligned = actual_cols > 0 && n_floats.is_multiple_of(2);
            let send = want_payload && aligned;
            if send {
                samples.extend_from_slice(&all_values[start_idx..start_idx + n_floats]);
                slot.spectro_sent_lines.insert(line_idx);
            }
            (
                if send { n_floats / 2 } else { 0 },
                GridMeta {
                    k0: grid.k0 + c_start,
                    dt: grid.dt,
                    cols: if aligned { actual_cols as u32 } else { 0 },
                    bins: grid.bins,
                    f_min: grid.f_min,
                    f_max: grid.f_max,
                    f_nyq: (grid.f_nyq > grid.f_max + 1e-9).then_some(grid.f_nyq),
                    db_min: grid.db_min,
                    db_max: grid.db_max,
                    freq_ticks: grid.freq_ticks.clone(),
                    has_payload: send,
                    patch_k0: None,
                    patch_cols: None,
                },
            )
        } else {
            (
                0,
                GridMeta {
                    k0: 0,
                    dt: 1.0,
                    cols: 0,
                    bins: 0,
                    f_min: 0.0,
                    f_max: 0.0,
                    f_nyq: None,
                    db_min: 0.0,
                    db_max: 0.0,
                    freq_ticks: Vec::new(),
                    has_payload: false,
                    patch_k0: None,
                    patch_cols: None,
                },
            )
        };
        rows.push(RowMeta {
            label: line_label(t_line, layout.offset, i == 0),
            rate,
            y_min: 0.0,
            y_max: 0.0,
            latency_s: None,
            mode: "spectrogram".to_string(),
            count: line_count,
            coverage: line_coverage(store, &nslc, t_line, layout.line_s, now),
            picks: Vec::new(),
            arrivals: Vec::new(),
            grid: Some(grid_meta),
            xy: None,
            kept: false,
        });
    }

    let follows = layout.follows_now;
    let meta = FrameMeta {
        viewport: id,
        now,
        t0: 0.0,
        t1: layout.line_s,
        dt: layout.dt,
        k0: 0,
        rows,
        ticks: minute_ticks(layout.line_s, axis),
        helicorder: Some(HelicorderMeta {
            line_s: layout.line_s,
            lines: epochs,
            now_line: follows.then_some(n_lines.saturating_sub(1)),
            now_offset_s: follows.then_some(now - t_last),
            half: 1.0,
        }),
    };
    encode_frame(&meta, &samples).expect("helicorder spectrogram payload matches the row counts")
}

fn render_xy(
    slot: &mut HelicorderSlot,
    store: &ChannelStore,
    now: Epoch,
    layout: &Layout,
    ranges: &[(Epoch, Epoch)],
    band: Option<DisplayBand>,
    rate: f64,
) -> Vec<u8> {
    let nslc = slot.spec.nslc.clone();
    let id = slot.spec.id.clone();
    let t_first = layout.t_of(layout.l_first);
    let t_last = layout.t_of(layout.l_last);
    let t_end = now.min(t_last + layout.line_s).max(t_first + 1.0);
    let view = TimeView {
        t0: t_first,
        t1: t_end,
    };
    let samples_changed = !ranges.is_empty() || slot.spec_dirty;
    let prepared = match slot.spec.kind {
        RowKind::ParticleMotion => {
            let names = xy::components(&nslc, |n| store.buffer(n).is_some());
            let bufs = [
                store.buffer(&names[0]),
                store.buffer(&names[1]),
                store.buffer(&names[2]),
            ];
            slot.xy
                .particle_filtered(&names, &bufs, view, samples_changed, band)
        }
        _ => slot
            .xy
            .spectra_filtered(store.buffer(&nslc), view, samples_changed, band),
    };
    let count = prepared.points.len() / 2;
    let rows = vec![RowMeta {
        label: nslc.to_string(),
        rate,
        y_min: prepared.meta.y_min,
        y_max: prepared.meta.y_max,
        latency_s: None,
        mode: "xy".to_string(),
        count,
        coverage: Vec::new(),
        picks: Vec::new(),
        arrivals: Vec::new(),
        grid: None,
        xy: Some(prepared.meta),
        kept: false,
    }];
    let meta = FrameMeta {
        viewport: id,
        now,
        t0: 0.0,
        t1: layout.line_s,
        dt: layout.dt,
        k0: 0,
        rows,
        ticks: Vec::new(),
        helicorder: Some(HelicorderMeta {
            line_s: layout.line_s,
            lines: vec![t_first],
            now_line: None,
            now_offset_s: None,
            half: 1.0,
        }),
    };
    encode_frame(&meta, &prepared.points).expect("helicorder xy payload matches the row counts")
}

fn read_columns(
    pyramid: &mut MinMaxPyramid,
    env: &mut EnvelopeCache,
    buf: Option<&TraceBuffer>,
    grid: ColumnGrid,
    k0: i64,
    k1: i64,
) -> Vec<Column> {
    let n = (k1.saturating_sub(k0)).max(0) as usize;
    let Some(buf) = buf else {
        return vec![Column::EMPTY; n];
    };
    pyramid.sync(buf);
    let Some(view) = pyramid.view(buf) else {
        return vec![Column::EMPTY; n];
    };
    let cols = env.columns(&view, grid, k0, k1);
    let mut out = cols.to_vec();
    if out.len() < n {
        out.resize(n, Column::EMPTY);
    }
    out
}

/// Seconds of samples filtered before a line so its start has settled:
/// twenty periods of the low corner, between 30 s and 10 min.
fn warmup_s(filter: WaveFilter) -> f64 {
    let low = match filter {
        WaveFilter::Highpass { low_hz, .. } | WaveFilter::Bandpass { low_hz, .. } => low_hz,
        WaveFilter::None | WaveFilter::Lowpass { .. } => return 30.0,
    };
    if low.is_finite() && low > 0.0 {
        (20.0 / low).clamp(30.0, 600.0)
    } else {
        30.0
    }
}

/// Filtered columns of every line, `lines × cols` long, from the cache where
/// it is still valid.
fn filtered_columns(
    slot: &mut HelicorderSlot,
    buf: &TraceBuffer,
    layout: &Layout,
    band: DisplayBand,
) -> Vec<Column> {
    let key = FilterKey {
        filter: slot.spec.display.filter,
        nslc: slot.spec.nslc.clone(),
        line_s: layout.line_s,
        cols: layout.cols,
        offset: layout.offset,
    };
    if slot.filter_key.as_ref() != Some(&key) {
        slot.filtered.clear();
        slot.filter_key = Some(key);
    }
    // Inserts are dropped through `invalidate_lines`; removals only show in
    // the buffer itself.
    slot.pyramid.sync(buf);
    match slot.pyramid.removed_since(slot.filter_generation) {
        Dirty::Clean => {}
        Dirty::All => slot.filtered.clear(),
        Dirty::Ranges(removed) => slot.invalidate_lines(layout, &removed),
    }
    slot.filter_generation = slot.pyramid.generation();
    slot.filtered
        .retain(|line, _| (layout.l_first..=layout.l_last).contains(line));
    let pad = warmup_s(slot.spec.display.filter);
    let cols = layout.cols as usize;
    let mut out = Vec::with_capacity((layout.l_last - layout.l_first + 1) as usize * cols);
    for line in layout.l_first..=layout.l_last {
        let columns = slot
            .filtered
            .entry(line)
            .or_insert_with(|| filtered_line(buf, layout, line, band, pad));
        out.extend_from_slice(columns);
    }
    out
}

/// One line's columns from samples filtered over `[line start − pad, line end)`.
fn filtered_line(
    buf: &TraceBuffer,
    layout: &Layout,
    line: i64,
    band: DisplayBand,
    pad: f64,
) -> Vec<Column> {
    let cols = layout.cols as usize;
    let grid = ColumnGrid::new(layout.dt);
    let k_line = layout.k_of(line);
    let t0 = grid.start(k_line);
    let t1 = grid.start(k_line + layout.cols);
    let tail = if band.zero_phase { pad } else { 0.0 };
    let mut out = vec![Column::EMPTY; cols];
    // The filter runs through each stitched run (clock-tear seams included) and
    // restarts after a real gap; every sample keeps its own segment's time.
    for run in crate::pyramid::stitched_runs(buf, t0 - pad, t1 + tail) {
        if run.is_empty() || !run.rate.is_finite() || run.rate <= 0.0 {
            continue;
        }
        let mut data: Vec<f64> = run.values().map(f64::from).collect();
        let missing: Vec<bool> = data.iter().map(|v| !v.is_finite()).collect();
        let mut last = data.iter().copied().find(|v| v.is_finite()).unwrap_or(0.0);
        for sample in &mut data {
            if sample.is_finite() {
                last = *sample;
            } else {
                *sample = last;
            }
        }
        apply_band(&mut data, run.rate, band);
        // As in the pyramid's columns, a column's first sample also folds the
        // sample just before it into `lo`/`hi`, so neighbouring columns meet.
        let mut prev: Option<f32> = None;
        let mut i = 0usize;
        for piece in &run.pieces {
            for j in 0..piece.data.len() {
                let t = piece.time_at(j);
                let (value, gone) = (data[i], missing[i]);
                i += 1;
                if gone || !value.is_finite() {
                    prev = None;
                    continue;
                }
                let v = value as f32;
                let column = (t >= t0 && t < t1)
                    .then(|| usize::try_from(grid.column_of(t) - k_line).ok())
                    .flatten()
                    .and_then(|index| out.get_mut(index));
                if let Some(column) = column {
                    if column.count == 0 {
                        let (lo, hi) = prev.map_or((v, v), |p| (v.min(p), v.max(p)));
                        *column = Column {
                            lo,
                            hi,
                            first: v,
                            last: v,
                            count: 1,
                        };
                    } else {
                        column.lo = column.lo.min(v);
                        column.hi = column.hi.max(v);
                        column.last = v;
                        column.count = column.count.saturating_add(1);
                    }
                }
                prev = Some(v);
            }
        }
    }
    out
}

fn demean(pairs: &mut [(f32, f32)]) {
    let mut sum = 0.0;
    let mut n = 0usize;
    for &(lo, hi) in pairs.iter() {
        if lo.is_finite() && hi.is_finite() {
            sum += (f64::from(lo) + f64::from(hi)) * 0.5;
            n += 1;
        }
    }
    if n == 0 {
        return;
    }
    let mean = sum / n as f64;
    for (lo, hi) in pairs.iter_mut() {
        if lo.is_finite() && hi.is_finite() {
            *lo = (f64::from(*lo) - mean) as f32;
            *hi = (f64::from(*hi) - mean) as f32;
        }
    }
}

fn line_peak(pairs: &[(f32, f32)]) -> Option<f64> {
    let mut peak = 0.0f64;
    let mut any = false;
    for &(lo, hi) in pairs {
        if lo.is_finite() && hi.is_finite() {
            peak = peak.max(f64::from(lo).abs()).max(f64::from(hi).abs());
            any = true;
        }
    }
    any.then_some(peak)
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;
    if values.len().is_multiple_of(2) {
        0.5 * (values[mid - 1] + values[mid])
    } else {
        values[mid]
    }
}

fn hold_half(previous: Option<f64>, new_half: f64) -> f64 {
    match previous {
        Some(prev) if prev.is_finite() && prev > 0.0 && (new_half - prev).abs() <= 0.2 * prev => {
            prev
        }
        _ => new_half,
    }
}

fn clamp_line(pairs: &mut [(f32, f32)], half: f64) {
    let limit = (3.0 * half) as f32;
    if !limit.is_finite() {
        return;
    }
    for (lo, hi) in pairs.iter_mut() {
        if lo.is_finite() && hi.is_finite() {
            *lo = lo.clamp(-limit, limit);
            *hi = hi.clamp(-limit, limit);
        }
    }
}

fn line_label(t_line: f64, offset: i32, first: bool) -> String {
    let Some(civil) = CivilTime::from_local(t_line + f64::from(offset), 0) else {
        return String::new();
    };
    let clock = format!("{:02}:{:02}", civil.hour, civil.minute);
    if first || (civil.hour == 0 && civil.minute == 0) {
        format!("{:02}-{:02} {clock}", civil.month, civil.day)
    } else {
        clock
    }
}

fn line_coverage(
    store: &ChannelStore,
    nslc: &Nslc,
    t_line: f64,
    line_s: f64,
    now: Epoch,
) -> Vec<SpanMeta> {
    let end = (t_line + line_s).min(now);
    if end <= t_line {
        return Vec::new();
    }
    store
        .coverage(nslc, t_line, end, now)
        .into_iter()
        .filter_map(|span| {
            let t0 = span.t0 - t_line;
            let t1 = span.t1.min(now) - t_line;
            (t1 > t0).then(|| SpanMeta {
                state: coverage_name(span.state).to_string(),
                t0,
                t1,
            })
        })
        .collect()
}

fn axis_px(spec: &HelicorderSpec) -> f32 {
    if spec.display.axis_px_width > 0.0 {
        spec.display.axis_px_width
    } else {
        spec.px_width
    }
}

/// Minutes from a line's start. Every line spans the same axis, so these are
/// not limited by now.
fn minute_ticks(line_s: f64, axis_px: f32) -> Vec<TickMeta> {
    if !(line_s.is_finite() && line_s > 0.0 && axis_px.is_finite() && axis_px > 0.0) {
        return Vec::new();
    }
    const MINUTES: [i64; 12] = [1, 2, 5, 10, 15, 30, 60, 120, 180, 240, 360, 720];
    let px_per_sec = f64::from(axis_px) / line_s;
    let mut step = MINUTES[MINUTES.len() - 1] * 60;
    for &mins in &MINUTES {
        let candidate = mins * 60;
        let spacing = candidate as f64 * px_per_sec;
        let label_w = widest_label(candidate, line_s) as f64 * 7.0 + 18.0;
        if spacing >= 70.0 && spacing >= label_w {
            step = candidate;
            break;
        }
    }
    let mut ticks = Vec::new();
    for n in 0..10_000 {
        let t = n as f64 * step as f64;
        if t >= line_s - 1e-9 {
            break;
        }
        let mins = (t / 60.0).round() as i64;
        ticks.push(TickMeta {
            t,
            major: true,
            label: Some(mins.to_string()),
        });
    }
    ticks
}

fn widest_label(step_s: i64, line_s: f64) -> usize {
    let step = step_s as f64;
    if step <= 0.0 {
        return 1;
    }
    let mut widest = 1usize;
    let mut t = 0.0;
    while t < line_s - 1e-9 {
        widest = widest.max(((t / 60.0).round() as i64).to_string().len());
        t += step;
    }
    widest
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{HeldFrame, decode_frame};
    use qn_core::Trace;

    fn nslc() -> Nslc {
        Nslc::new("TW", "NACB", "", "BHZ")
    }

    fn spec(line_s: f64, lines: u32, offset: i32, end: Option<f64>, px: f32) -> HelicorderSpec {
        HelicorderSpec {
            id: "heli".into(),
            nslc: nslc(),
            line_s,
            lines,
            end,
            px_width: px,
            display: DisplayOptions {
                utc_offset_secs: offset,
                ..DisplayOptions::default()
            },
            kind: RowKind::Wave,
            spectro_window_s: None,
        }
    }

    fn with_axis(mut spec: HelicorderSpec, axis: f32) -> HelicorderSpec {
        spec.display.axis_px_width = axis;
        spec
    }

    fn poll(h: &mut Helicorders, store: &ChannelStore, now: f64) -> (FrameMeta, Vec<f32>) {
        let frames = h.poll_frames(store, now);
        assert_eq!(frames.len(), 1, "expected one frame at {now}");
        decode_frame(&frames[0]).unwrap()
    }

    fn line_of(t: f64, line_s: f64, offset: i32) -> i64 {
        ((t + f64::from(offset)) / line_s).floor() as i64
    }

    fn t_of(line: i64, line_s: f64, offset: i32) -> f64 {
        line as f64 * line_s - f64::from(offset)
    }

    /// Two samples of opposite sign in every column, so each column's midpoint is 0.
    fn fill_line(
        store: &mut ChannelStore,
        line: i64,
        line_s: f64,
        cols: i64,
        offset: i32,
        amp: f32,
        now: f64,
    ) {
        let dt = line_s / cols as f64;
        let shift = ((-f64::from(offset)) / dt).floor() as i64;
        let k = line * cols + shift;
        let start = k as f64 * dt + dt * 0.25;
        let rate = 2.0 / dt;
        let n = (cols as usize) * 2;
        let mut data = Vec::with_capacity(n);
        for i in 0..n {
            let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
            data.push(amp * sign);
        }
        if data.is_empty() {
            return;
        }
        store.insert_live(Trace::new(nslc(), start, rate, data), now.max(start + 1.0));
    }

    fn fill_constant(store: &mut ChannelStore, line: i64, now: f64, value: f32) {
        let line_s = 300.0;
        let cols = 64i64;
        let dt = line_s / cols as f64;
        let start = (line * cols) as f64 * dt + dt * 0.25;
        let rate = 2.0 / dt;
        let data = vec![value; (cols as usize) * 2];
        store.insert_live(Trace::new(nslc(), start, rate, data), now);
    }

    fn row(samples: &[f32], line: usize, cols: usize) -> &[f32] {
        let at = line * cols * 2;
        &samples[at..at + cols * 2]
    }

    fn finite_columns(samples: &[f32], line: usize, cols: usize) -> Vec<usize> {
        row(samples, line, cols)
            .chunks(2)
            .enumerate()
            .filter(|(_, pair)| pair[0].is_finite() && pair[1].is_finite())
            .map(|(i, _)| i)
            .collect()
    }

    /// ±`amp` at 20 Hz over `[t0, t1)`, so every column's midpoint is 0.
    fn square(store: &mut ChannelStore, t0: f64, t1: f64, amp: f32) {
        let n = ((t1 - t0) * 20.0).round() as usize;
        let data: Vec<f32> = (0..n)
            .map(|i| if i % 2 == 0 { amp } else { -amp })
            .collect();
        store.insert_live(Trace::new(nslc(), t0, 20.0, data), t1);
    }

    fn one_frame(h: &mut Helicorders, store: &ChannelStore, now: f64) -> Vec<u8> {
        let mut frames = h.poll_frames(store, now);
        assert_eq!(frames.len(), 1, "expected one frame at {now}");
        frames.remove(0)
    }

    /// Polls both at `now`. `whole` first forgets what it sent, so it sends
    /// every line, as every frame did before kept lines.
    fn poll_both(
        delta: &mut Helicorders,
        whole: &mut Helicorders,
        store: &ChannelStore,
        now: f64,
    ) -> (Vec<u8>, Vec<u8>) {
        whole.slots[0].wave_sent = None;
        (one_frame(delta, store, now), one_frame(whole, store, now))
    }

    /// The same metadata and bit-identical samples, then the same bytes.
    fn assert_same_frame(a: &[u8], b: &[u8], what: &str) {
        let (meta_a, samples_a) = decode_frame(a).unwrap();
        let (meta_b, samples_b) = decode_frame(b).unwrap();
        assert_eq!(meta_a, meta_b, "{what}");
        assert_eq!(samples_a.len(), samples_b.len(), "{what}");
        assert!(
            samples_a
                .iter()
                .zip(&samples_b)
                .all(|(x, y)| x.to_bits() == y.to_bits()),
            "{what}"
        );
        assert_eq!(a, b, "{what}");
    }

    fn kept_rows(frame: &[u8]) -> Vec<bool> {
        let (meta, _) = decode_frame(frame).unwrap();
        meta.rows.iter().map(|row| row.kept).collect()
    }

    /// Every row sent in full, `cols` pairs each.
    fn sends_every_line(frame: &[u8], cols: usize) -> bool {
        let (meta, samples) = decode_frame(frame).unwrap();
        meta.rows.iter().all(|row| !row.kept && row.count == cols)
            && samples.len() == meta.rows.len() * cols * 2
    }

    #[test]
    fn a_live_frame_sends_only_the_lines_that_changed() {
        let (line_s, cols) = (300.0, 64usize);
        // Lines 5 to 10; line 10 starts at 3000 s and holds 100 s so far.
        let mut store = ChannelStore::new();
        square(&mut store, 1_500.0, 3_100.0, 3.0);
        let mut delta = Helicorders::default();
        let mut whole = Helicorders::default();
        assert!(delta.set(spec(line_s, 6, 0, None, cols as f32)));
        assert!(whole.set(spec(line_s, 6, 0, None, cols as f32)));
        let mut now = 3_100.0;
        let (first, reference) = poll_both(&mut delta, &mut whole, &store, now);
        assert!(sends_every_line(&first, cols), "the first frame");
        assert_same_frame(&first, &reference, "the first frame");

        // What a page holds after applying every frame in order.
        let mut page = HeldFrame::default();
        page.apply(&first);
        for step in 1..=8 {
            // Five seconds is more than one 4.7 s column: the newest line changes.
            let next = now + 5.0;
            square(&mut store, now, next, 3.0);
            delta.note_samples(&nslc(), now, next);
            whole.note_samples(&nslc(), now, next);
            now = next;
            let (frame, reference) = poll_both(&mut delta, &mut whole, &store, now);
            let (meta, samples) = decode_frame(&frame).unwrap();
            let newest = meta.rows.len() - 1;
            for (i, row) in meta.rows.iter().enumerate() {
                if i == newest {
                    assert!(!row.kept && row.count == cols, "step {step}: newest line");
                } else {
                    assert!(row.kept && row.count == 0, "step {step}: line {i} is kept");
                }
            }
            assert_eq!(samples.len(), cols * 2, "step {step}: one line of samples");
            page.apply(&frame);
            assert_same_frame(&page.to_bytes(), &reference, &format!("step {step}"));
        }

        // Coverage changed and no line did: every line is kept.
        delta.note_coverage();
        whole.note_coverage();
        let (frame, reference) = poll_both(&mut delta, &mut whole, &store, now + 1.0);
        assert_eq!(kept_rows(&frame), vec![true; 6]);
        assert!(decode_frame(&frame).unwrap().1.is_empty());
        page.apply(&frame);
        assert_same_frame(&page.to_bytes(), &reference, "coverage only");
    }

    #[test]
    fn a_spec_change_a_new_half_or_a_line_roll_sends_every_line() {
        let cols = 64usize;
        // Line 9 whole and 100 s of line 10.
        let mut store = ChannelStore::new();
        square(&mut store, 2_700.0, 3_100.0, 3.0);
        let mut h = Helicorders::default();
        assert!(h.set(spec(300.0, 2, 0, None, 64.0)));
        assert!(sends_every_line(&one_frame(&mut h, &store, 3_100.0), cols));
        // No column starts between 3100 s and 3102 s, so no line changes.
        h.note_coverage();
        assert_eq!(kept_rows(&one_frame(&mut h, &store, 3_101.0)), [true, true]);

        // The same spec again, as a page that subscribes later sends it.
        assert!(h.set(spec(300.0, 2, 0, None, 64.0)));
        assert!(
            sends_every_line(&one_frame(&mut h, &store, 3_102.0), cols),
            "a spec change"
        );

        // A loud newest line moves the median from 3 to 16.5: line 9 has the
        // same samples but a new `half`.
        square(&mut store, 3_100.0, 3_110.0, 30.0);
        h.note_samples(&nslc(), 3_100.0, 3_110.0);
        let louder = one_frame(&mut h, &store, 3_110.0);
        assert_eq!(
            decode_frame(&louder).unwrap().0.helicorder.unwrap().half,
            33.0
        );
        assert!(sends_every_line(&louder, cols), "a new half");

        // Line 11 begins: each row shows another line than before.
        square(&mut store, 3_110.0, 3_305.0, 30.0);
        h.note_samples(&nslc(), 3_110.0, 3_305.0);
        let rolled = one_frame(&mut h, &store, 3_305.0);
        assert_eq!(
            decode_frame(&rolled).unwrap().0.helicorder.unwrap().lines[0],
            3_000.0
        );
        assert!(sends_every_line(&rolled, cols), "a line roll");
        h.note_coverage();
        assert_eq!(kept_rows(&one_frame(&mut h, &store, 3_306.0)), [true, true]);

        // Another kind, then waves again: every line once more.
        let mut other = spec(300.0, 2, 0, None, 64.0);
        other.kind = RowKind::Spectrogram;
        assert!(h.set(other));
        let _ = one_frame(&mut h, &store, 3_307.0);
        assert!(h.slots[0].wave_sent.is_none());
        assert!(h.set(spec(300.0, 2, 0, None, 64.0)));
        assert!(sends_every_line(&one_frame(&mut h, &store, 3_308.0), cols));
    }

    /// The R11 measurement: one channel, 96 lines of 15 min (24 h), 2048
    /// columns a line (a 1024 px plot at 2x), 1 s live packets.
    #[test]
    fn a_steady_live_frame_of_96_lines_carries_one_line() {
        let (line_s, lines, cols) = (900.0, 96u32, 2048usize);
        let start = 1_699_999_200.0;
        let now0 = start + 95.0 * line_s + 400.0;
        let mut store = ChannelStore::new();
        square(&mut store, start, now0, 3.0);
        let mut delta = Helicorders::default();
        let mut whole = Helicorders::default();
        assert!(delta.set(spec(line_s, lines, 0, None, cols as f32)));
        assert!(whole.set(spec(line_s, lines, 0, None, cols as f32)));
        let (first, _) = poll_both(&mut delta, &mut whole, &store, now0);
        assert!(sends_every_line(&first, cols));
        let mut now = now0;
        let (mut before, mut after) = (Vec::new(), Vec::new());
        let mut page = HeldFrame::default();
        page.apply(&first);
        for _ in 0..10 {
            square(&mut store, now, now + 1.0, 3.0);
            delta.note_samples(&nslc(), now, now + 1.0);
            whole.note_samples(&nslc(), now, now + 1.0);
            now += 1.0;
            let (frame, reference) = poll_both(&mut delta, &mut whole, &store, now);
            before.push(reference.len());
            after.push(frame.len());
            page.apply(&frame);
            assert_same_frame(&page.to_bytes(), &reference, "steady state");
        }
        let mean = |sizes: &[usize]| sizes.iter().sum::<usize>() / sizes.len();
        let (before, after) = (mean(&before), mean(&after));
        println!(
            "helicorder 96 lines x {cols} columns, steady live: \
             {before} bytes a frame with every line, {after} with kept lines"
        );
        assert!(before > 96 * cols * 8, "every line: {before}");
        // One line of samples plus the metadata of all 96 rows.
        assert!(after < cols * 8 + 40_000, "kept lines: {after}");
    }

    #[test]
    fn line_starts_are_round_in_local_time() {
        for offset in [0, 28_800] {
            let now = 1_700_000_000.0;
            let mut h = Helicorders::default();
            assert!(h.set(spec(300.0, 6, offset, None, 64.0)));
            let (meta, samples) = poll(&mut h, &ChannelStore::new(), now);
            let heli = meta.helicorder.clone().unwrap();
            assert_eq!(heli.lines.len(), meta.rows.len());
            assert_eq!(heli.lines.len(), 6);
            assert_eq!(heli.half, 1.0);
            let mut prev = f64::NEG_INFINITY;
            for t_line in &heli.lines {
                let local = t_line + f64::from(offset);
                assert!(
                    local.rem_euclid(300.0) < 1e-6,
                    "offset {offset} local {local}"
                );
                assert!(*t_line > prev);
                prev = *t_line;
            }
            let last = *heli.lines.last().unwrap();
            assert!(last <= now && now < last + 300.0);
            assert_eq!(heli.now_line, Some(5));
            let off = heli.now_offset_s.unwrap();
            assert!((0.0..300.0).contains(&off));
            assert!((off - (now - last)).abs() < 1e-6);
            assert_eq!(meta.t0, 0.0);
            assert_eq!(meta.t1, 300.0);
            assert_eq!(meta.k0, 0);
            assert!((meta.dt - 300.0 / 64.0).abs() < 1e-12);
            assert!(meta.rows.iter().all(|row| {
                row.mode == "columns" && row.count == 64 && row.latency_s.is_none()
            }));
            let again = encode_frame(&meta, &samples).unwrap();
            let (back, values) = decode_frame(&again).unwrap();
            assert_eq!(back, meta);
            assert_eq!(values.len(), samples.len());
            for (a, b) in samples.iter().zip(&values) {
                assert_eq!(a.to_bits(), b.to_bits());
            }
        }
    }

    #[test]
    fn nothing_is_past_now() {
        for offset in [0, 28_800] {
            let now = 1_000.0;
            let mut store = ChannelStore::new();
            let line = line_of(now, 300.0, offset);
            fill_line(&mut store, line, 300.0, 64, offset, 3.0, now);
            let mut h = Helicorders::default();
            assert!(h.set(spec(300.0, 2, offset, None, 64.0)));
            let (meta, samples) = poll(&mut h, &store, now);
            let heli = meta.helicorder.unwrap();
            let last = *heli.lines.last().unwrap();
            assert!(last <= now && now < last + 300.0);
            let off = heli.now_offset_s.unwrap();
            assert!(off < 300.0);
            let cols = 64usize;
            let row = row(&samples, heli.lines.len() - 1, cols);
            let mut saw_future = false;
            let mut saw_now = false;
            for (i, pair) in row.chunks(2).enumerate() {
                let start = last + i as f64 * meta.dt;
                if start >= now {
                    assert!(pair[0].is_nan() && pair[1].is_nan(), "col {i} at {start}");
                    saw_future = true;
                } else if pair[0].is_finite() {
                    saw_now = true;
                }
            }
            assert!(saw_future && saw_now);
            for (t_line, row_meta) in heli.lines.iter().zip(&meta.rows) {
                for span in &row_meta.coverage {
                    assert!(
                        *t_line + span.t1 <= now + 1e-4,
                        "coverage ends at {} now {now}",
                        *t_line + span.t1
                    );
                }
            }
        }
    }

    #[test]
    fn past_end_has_no_now_line_and_future_end_is_clamped() {
        let now = 1_000.0;
        let mut past = Helicorders::default();
        assert!(past.set(spec(300.0, 3, 0, Some(500.0), 64.0)));
        let (meta, _) = poll(&mut past, &ChannelStore::new(), now);
        let heli = meta.helicorder.unwrap();
        assert!(heli.now_line.is_none());
        assert!(heli.now_offset_s.is_none());
        let last = *heli.lines.last().unwrap();
        assert!(last <= 500.0 && 500.0 < last + 300.0);
        let wins = past.visible_windows(now);
        assert_eq!(wins.len(), 1);
        assert!((wins[0].t0 - heli.lines[0]).abs() < 1e-6);
        assert!((wins[0].t1 - (last + 300.0)).abs() < 1e-6);
        assert!(wins[0].t1 < now);

        let mut future = Helicorders::default();
        let end = now + 10_000.0;
        assert!(future.set(spec(300.0, 3, 0, Some(end), 64.0)));
        let (meta, _) = poll(&mut future, &ChannelStore::new(), now);
        let heli = meta.helicorder.unwrap();
        let last = *heli.lines.last().unwrap();
        assert!(last <= now && now < last + 300.0);
        assert_eq!(heli.now_line, Some(heli.lines.len() - 1));
        let wins = future.visible_windows(now);
        assert!((wins[0].t1 - now).abs() < 1e-6);
        assert!(wins[0].t1 < end);
    }

    #[test]
    fn spike_lands_in_one_line_and_column() {
        for offset in [0, 28_800] {
            let now = 1_000.0;
            let line = line_of(now, 300.0, offset);
            let spike_t = t_of(line, 300.0, offset);
            let mut store = ChannelStore::new();
            store.insert_live(Trace::new(nslc(), spike_t, 1.0, vec![42.0]), now);
            let mut h = Helicorders::default();
            assert!(h.set(spec(300.0, 2, offset, None, 64.0)));
            let (meta, samples) = poll(&mut h, &store, now);
            let heli = meta.helicorder.unwrap();
            assert!((heli.lines[1] - heli.lines[0] - 300.0).abs() < 1e-6);
            let hit = heli
                .lines
                .iter()
                .position(|t| (*t - spike_t).abs() < 1e-6)
                .expect("spike line");
            assert_eq!(finite_columns(&samples, hit, 64), vec![0]);
            let other = 1 - hit;
            assert!(finite_columns(&samples, other, 64).is_empty());
            let pair = &row(&samples, hit, 64)[0..2];
            assert!(pair[0].abs() < 1e-4 && pair[1].abs() < 1e-4);
        }
    }

    #[test]
    fn constant_offset_demeans_to_zero() {
        let now = 299.0;
        let mut store = ChannelStore::new();
        fill_constant(&mut store, 0, now, 5.0);
        let mut h = Helicorders::default();
        assert!(h.set(spec(300.0, 1, 0, None, 64.0)));
        let (meta, samples) = poll(&mut h, &store, now);
        assert!(samples.iter().any(|v| v.is_finite()));
        assert!(samples.iter().all(|v| v.is_nan() || *v == 0.0));
        assert_eq!(meta.helicorder.unwrap().half, 0.0);
    }

    #[test]
    fn median_scale_and_clamp() {
        let now = 10_000.0;
        let mut store = ChannelStore::new();
        for (line, amp) in [(0i64, 2.0f32), (1, 4.0), (2, 8.0)] {
            fill_line(&mut store, line, 300.0, 64, 0, amp, now);
        }
        let mut h = Helicorders::default();
        assert!(h.set(spec(300.0, 3, 0, Some(899.0), 64.0)));
        let (meta, samples) = poll(&mut h, &store, now);
        let heli = meta.helicorder.unwrap();
        assert_eq!(heli.half, 8.0);
        let mid = row(&samples, 1, 64);
        assert!((mid[64] + 4.0).abs() < 1e-3 && (mid[65] - 4.0).abs() < 1e-3);

        let mut loud = ChannelStore::new();
        for (line, amp) in [(0i64, 1.0f32), (1, 1.0), (2, 100.0)] {
            fill_line(&mut loud, line, 300.0, 64, 0, amp, now);
        }
        let mut h = Helicorders::default();
        assert!(h.set(spec(300.0, 3, 0, Some(899.0), 64.0)));
        let (meta, samples) = poll(&mut h, &loud, now);
        assert_eq!(meta.helicorder.unwrap().half, 2.0);
        let quiet = row(&samples, 0, 64);
        let hot = row(&samples, 2, 64);
        assert!((quiet[64] + 1.0).abs() < 1e-3 && (quiet[65] - 1.0).abs() < 1e-3);
        assert!((hot[64] + 6.0).abs() < 1e-3 && (hot[65] - 6.0).abs() < 1e-3);
    }

    #[test]
    fn half_holds_within_twenty_percent() {
        assert_eq!(hold_half(None, 20.0), 20.0);
        assert_eq!(hold_half(Some(20.0), 22.0), 20.0);
        assert_eq!(hold_half(Some(20.0), 24.0), 20.0);
        assert_eq!(hold_half(Some(20.0), 16.0), 20.0);
        assert_eq!(hold_half(Some(20.0), 24.0 + 1e-6), 24.0 + 1e-6);
        assert_eq!(hold_half(Some(20.0), 15.0), 15.0);

        let mut store = ChannelStore::new();
        for (line, amp) in [(0i64, 10.0f32), (1, 11.0), (2, 40.0)] {
            fill_line(&mut store, line, 300.0, 64, 0, amp, 900.0);
        }
        let mut h = Helicorders::default();
        assert!(h.set(spec(300.0, 1, 0, None, 64.0)));
        let (meta, _) = poll(&mut h, &store, 299.0);
        assert_eq!(meta.helicorder.unwrap().half, 20.0);
        let (meta, _) = poll(&mut h, &store, 599.0);
        assert_eq!(meta.helicorder.unwrap().half, 20.0);
        let (meta, _) = poll(&mut h, &store, 899.0);
        assert_eq!(meta.helicorder.unwrap().half, 80.0);
    }

    #[test]
    fn fetch_window_is_the_unpadded_span() {
        let now = 1_700_000_000.0;
        let mut h = Helicorders::default();
        assert!(h.set(spec(300.0, 6, 0, None, 800.0)));
        let (meta, _) = poll(&mut h, &ChannelStore::new(), now);
        let t_first = meta.helicorder.unwrap().lines[0];
        let wins = h.visible_windows(now);
        assert_eq!(wins.len(), 1);
        assert_eq!(wins[0].nslc, nslc());
        assert!((wins[0].t0 - t_first).abs() < 1e-6);
        assert!((wins[0].t1 - now).abs() < 1e-6);
    }

    #[test]
    fn cadence_follows_data_and_line_rolls_not_the_clock() {
        let mut h = Helicorders::default();
        assert!(h.set(spec(300.0, 2, 0, None, 64.0)));
        let store = ChannelStore::new();
        assert_eq!(h.poll_frames(&store, 1_000.0).len(), 1);
        assert!(h.poll_frames(&store, 1_100.0).is_empty());
        assert_eq!(h.poll_frames(&store, 1_200.0).len(), 1);

        let mut h = Helicorders::default();
        assert!(h.set(spec(300.0, 1, 0, None, 64.0)));
        assert_eq!(h.poll_frames(&store, 0.0).len(), 1);
        let mut emitted = vec![0.0];
        for i in 1..40 {
            let t = i as f64 * 0.1;
            h.note_samples(&nslc(), 0.0, 1.0);
            if !h.poll_frames(&store, t).is_empty() {
                emitted.push(t);
            }
        }
        assert!(emitted.len() > 2, "{emitted:?}");
        for pair in emitted.windows(2) {
            assert!(pair[1] - pair[0] >= 0.5 - 1e-6, "{emitted:?}");
        }
    }

    #[test]
    fn throttled_samples_from_both_lines_survive() {
        // One sample outside the lines makes the first frame fill the column
        // cache. The two archive chunks then have to refresh those columns.
        let mut store = ChannelStore::new();
        store.insert_live(Trace::new(nslc(), -10.0, 1.0, vec![1.0]), 1_000.0);
        let mut h = Helicorders::default();
        assert!(h.set(spec(300.0, 2, 0, Some(599.0), 64.0)));
        assert_eq!(h.poll_frames(&store, 1_000.0).len(), 1);

        fill_line(&mut store, 0, 300.0, 64, 0, 4.0, 1_000.0);
        h.note_samples(&nslc(), 0.0, 300.0);
        assert!(h.poll_frames(&store, 1_000.2).is_empty());

        fill_line(&mut store, 1, 300.0, 64, 0, 6.0, 1_000.0);
        h.note_samples(&nslc(), 300.0, 600.0);
        let frames = h.poll_frames(&store, 1_000.7);
        assert_eq!(frames.len(), 1);
        let (_, samples) = decode_frame(&frames[0]).unwrap();
        assert!(!finite_columns(&samples, 0, 64).is_empty());
        assert!(!finite_columns(&samples, 1, 64).is_empty());
    }

    #[test]
    fn bad_specs_are_rejected() {
        let mut h = Helicorders::default();
        assert!(!h.set(spec(299.0, 4, 0, None, 100.0)));
        assert!(!h.set(spec(300.0, 0, 0, None, 100.0)));
        assert!(!h.set(spec(300.0, 289, 0, None, 100.0)));
        assert!(!h.set(spec(300.0, 4, 0, None, 0.0)));
        assert!(!h.set(spec(300.0, 4, 0, None, f32::NAN)));
        assert!(!h.set(spec(300.0, 4, 0, None, f32::NEG_INFINITY)));
        assert!(!h.set(spec(300.0, 4, 0, Some(f64::NAN), 100.0)));
        assert!(h.is_empty());
        assert!(h.set(spec(600.0, 4, 0, None, 100.0)));
        assert!(!h.set(spec(299.0, 1, 0, None, 100.0)));
        let (meta, _) = poll(&mut h, &ChannelStore::new(), 1_000.0);
        assert_eq!(meta.helicorder.unwrap().line_s, 600.0);
        assert!(h.set(spec(300.0, 1, 0, None, 64.0)));
        assert!(h.set(spec(900.0, 288, 0, None, 64.0)));
        assert!(h.set(spec(1800.0, 2, 0, Some(10.0), 0.4)));
        assert!(h.set(spec(3600.0, 12, 0, None, 8_000.0)));
        assert!(h.remove("heli"));
        assert!(h.visible_windows(1_000.0).is_empty());
        assert!(!h.remove("heli"));
    }

    #[test]
    fn line_labels_use_local_time() {
        let mut h = Helicorders::default();
        assert!(h.set(spec(3600.0, 3, 0, None, 64.0)));
        let (meta, _) = poll(&mut h, &ChannelStore::new(), 86_500.0);
        let labels: Vec<_> = meta.rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(labels, ["01-01 22:00", "23:00", "01-02 00:00"]);

        let mut local = Helicorders::default();
        assert!(local.set(spec(3600.0, 2, 28_800, None, 64.0)));
        let (meta, _) = poll(&mut local, &ChannelStore::new(), 58_000.0);
        let labels: Vec<_> = meta.rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(labels, ["01-01 23:00", "01-02 00:00"]);
    }

    #[test]
    fn minute_ticks_follow_the_axis() {
        let mut wide = Helicorders::default();
        assert!(wide.set(with_axis(spec(300.0, 1, 0, None, 64.0), 2_000.0)));
        let (meta, _) = poll(&mut wide, &ChannelStore::new(), 250.0);
        let times: Vec<_> = meta.ticks.iter().map(|tick| tick.t).collect();
        assert_eq!(times, vec![0.0, 60.0, 120.0, 180.0, 240.0]);
        assert!(meta.ticks.iter().all(|tick| {
            let mins = ((tick.t / 60.0).round() as i64).to_string();
            tick.major && tick.label.as_deref() == Some(mins.as_str())
        }));

        let mut coarse = Helicorders::default();
        assert!(coarse.set(with_axis(spec(3600.0, 1, 0, None, 64.0), 500.0)));
        let (meta, _) = poll(&mut coarse, &ChannelStore::new(), 89_900.0);
        let times: Vec<_> = meta.ticks.iter().map(|tick| tick.t).collect();
        assert_eq!(times, vec![0.0, 600.0, 1_200.0, 1_800.0, 2_400.0, 3_000.0]);
        assert!(meta.ticks.iter().all(|tick| tick.t < 3600.0));

        // The axis spans the whole line even when the newest line has just begun.
        let mut fresh = Helicorders::default();
        assert!(fresh.set(with_axis(spec(300.0, 1, 0, None, 64.0), 2_000.0)));
        let (meta, _) = poll(&mut fresh, &ChannelStore::new(), 310.0);
        let times: Vec<_> = meta.ticks.iter().map(|tick| tick.t).collect();
        assert_eq!(times, vec![0.0, 60.0, 120.0, 180.0, 240.0]);
    }

    /// A 0.05 Hz swing of ±100 with a 5 Hz ripple of ±1, 20 Hz, over `[t0, t1)`.
    fn swing_with_ripple(store: &mut ChannelStore, t0: f64, t1: f64, now: f64) {
        let rate = 20.0;
        let n = ((t1 - t0) * rate) as usize;
        let data: Vec<f32> = (0..n)
            .map(|i| {
                let t = t0 + i as f64 / rate;
                let tau = std::f64::consts::TAU;
                (100.0 * (tau * 0.05 * t).sin() + (tau * 5.0 * t).sin()) as f32
            })
            .collect();
        store.insert_live(Trace::new(nslc(), t0, rate, data), now);
    }

    fn filtered(mut spec: HelicorderSpec, filter: WaveFilter) -> HelicorderSpec {
        spec.display.filter = filter;
        spec
    }

    #[test]
    fn the_filter_and_end_shape_the_lines() {
        let now = 3_000.0;
        let mut store = ChannelStore::new();
        swing_with_ripple(&mut store, 0.0, now, now);
        let end = Some(1_000.0);
        let mut raw = Helicorders::default();
        assert!(raw.set(spec(300.0, 3, 0, end, 300.0)));
        let (raw_meta, _) = poll(&mut raw, &store, now);
        let raw_heli = raw_meta.helicorder.unwrap();
        assert!(raw_heli.half > 50.0, "raw half {}", raw_heli.half);
        assert_eq!(raw_heli.lines, vec![300.0, 600.0, 900.0], "ends at `end`");
        assert!(raw_heli.now_line.is_none());

        let mut high = Helicorders::default();
        let hp = WaveFilter::highpass(1.0);
        assert!(high.set(filtered(spec(300.0, 3, 0, end, 300.0), hp)));
        let (meta, samples) = poll(&mut high, &store, now);
        let heli = meta.helicorder.unwrap();
        assert_eq!(heli.lines, raw_heli.lines);
        assert!(
            heli.half > 0.5 && heli.half < 3.0,
            "high-pass leaves the ripple: half {}",
            heli.half
        );
        assert!(samples.iter().any(|v| v.is_finite()));
        assert!(high.take_problems().is_empty());

        // Moving `end` keeps the filter and redraws the other lines.
        assert!(high.set(filtered(spec(300.0, 3, 0, Some(2_000.0), 300.0), hp)));
        let (moved, _) = poll(&mut high, &store, now + 1.0);
        let moved = moved.helicorder.unwrap();
        assert_eq!(moved.lines, vec![1_200.0, 1_500.0, 1_800.0]);
        assert!(moved.half < 3.0);
    }

    #[test]
    fn a_filtered_line_is_cached_until_its_samples_change() {
        let now = 1_000.0;
        let mut store = ChannelStore::new();
        swing_with_ripple(&mut store, 0.0, 950.0, now);
        let mut h = Helicorders::default();
        let hp = WaveFilter::highpass(1.0);
        assert!(h.set(filtered(spec(300.0, 3, 0, None, 64.0), hp)));
        let _ = poll(&mut h, &store, now);
        assert_eq!(h.slots[0].filtered.len(), 3);
        let lines: Vec<i64> = h.slots[0].filtered.keys().copied().collect();
        assert_eq!(lines, vec![1, 2, 3]);
        // A sample in the newest line drops only that line.
        let t = 960.0;
        store.insert_live(Trace::new(nslc(), t, 20.0, vec![0.0; 20]), now);
        h.note_samples(&nslc(), t, t + 1.0);
        let _ = poll(&mut h, &store, now + 1.0);
        assert_eq!(
            h.slots[0].filtered.len(),
            3,
            "the newest line is refiltered"
        );
        let at = layout(&h.slots[0].spec, now + 1.0).unwrap();
        h.slots[0].invalidate_lines(&at, &[(901.0, 902.0)]);
        let after: Vec<i64> = h.slots[0].filtered.keys().copied().collect();
        assert_eq!(after, vec![1, 2], "line 3 starts at 900 s");
        h.slots[0].spec_dirty = true;
        let _ = poll(&mut h, &store, now + 2.0);
        assert_eq!(h.slots[0].filtered.len(), 3);
        // 880 s is in line 2 and in the 30 s warm-up before line 3.
        h.slots[0].invalidate_lines(&at, &[(880.0, 881.0)]);
        let after: Vec<i64> = h.slots[0].filtered.keys().copied().collect();
        assert_eq!(after, vec![1]);
        // Another filter starts a fresh cache.
        let lowpass = WaveFilter::lowpass(2.0);
        assert!(h.set(filtered(spec(300.0, 3, 0, None, 64.0), lowpass)));
        let _ = poll(&mut h, &store, now + 3.0);
        assert_eq!(
            h.slots[0].filter_key.as_ref().map(|key| key.filter),
            Some(lowpass)
        );
        assert_eq!(h.slots[0].filtered.len(), 3);
    }

    #[test]
    fn filtered_lines_forget_samples_the_buffer_dropped() {
        let now = 1_000.0;
        let mut store = ChannelStore::new();
        swing_with_ripple(&mut store, 0.0, 950.0, now);
        let mut h = Helicorders::default();
        assert!(h.set(filtered(
            spec(300.0, 3, 0, None, 64.0),
            WaveFilter::highpass(1.0)
        )));
        let _ = poll(&mut h, &store, now);
        assert!(h.slots[0].filtered[&1].iter().any(|c| !c.is_empty()));
        // The store is cleared and refilled with the newest line only.
        store.clear();
        swing_with_ripple(&mut store, 900.0, 950.0, now);
        h.note_samples(&nslc(), 900.0, 950.0);
        let _ = poll(&mut h, &store, now + 1.0);
        assert!(h.slots[0].filtered[&1].iter().all(Column::is_empty));
        assert!(h.slots[0].filtered[&2].iter().all(Column::is_empty));
        assert!(h.slots[0].filtered[&3].iter().any(|c| !c.is_empty()));
    }

    /// Another file with the same channel over the same times, in as many
    /// pieces: nothing of the first one stays on the lines.
    #[test]
    fn a_replaced_channel_is_drawn_like_a_new_one() {
        let now = 1_000.0;
        let load = |store: &mut ChannelStore, freq: f64| {
            let sample = |i| (std::f64::consts::TAU * freq * f64::from(i) / 20.0).sin() as f32;
            let data = (0..18_000).map(sample).collect();
            store.insert_live(Trace::new(nslc(), 0.0, 20.0, data), now);
        };
        for filter in [WaveFilter::None, WaveFilter::highpass(1.0)] {
            for kind in [RowKind::Wave, RowKind::Spectrogram, RowKind::Spectra] {
                let mut spec = filtered(spec(300.0, 3, 0, None, 300.0), filter);
                spec.kind = kind;
                let mut store = ChannelStore::new();
                load(&mut store, 2.0);
                let mut kept = Helicorders::default();
                assert!(kept.set(spec.clone()));
                let _ = poll(&mut kept, &store, now);
                store.clear();
                load(&mut store, 0.13);
                // Setting the view again has every line sent.
                let mut fresh = Helicorders::default();
                assert!(kept.set(spec.clone()) && fresh.set(spec));
                let (_, got) = poll(&mut kept, &store, now + 1.0);
                let (_, want) = poll(&mut fresh, &store, now + 1.0);
                let bits =
                    |samples: &[f32]| samples.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
                assert!(bits(&got) == bits(&want), "{kind:?} {filter:?}");
            }
        }
    }

    #[test]
    fn an_invalid_helicorder_filter_draws_raw_and_is_reported_once() {
        let now = 3_000.0;
        let mut store = ChannelStore::new();
        swing_with_ripple(&mut store, 0.0, now, now);
        let mut raw = Helicorders::default();
        assert!(raw.set(spec(300.0, 3, 0, Some(1_000.0), 300.0)));
        let (_, raw_samples) = poll(&mut raw, &store, now);
        let mut bad = Helicorders::default();
        // Both corners are above the 10 Hz Nyquist frequency of the 20 Hz channel.
        let filter = WaveFilter::bandpass(12.0, 18.0);
        assert!(bad.set(filtered(spec(300.0, 3, 0, Some(1_000.0), 300.0), filter)));
        let (_, samples) = poll(&mut bad, &store, now);
        assert_eq!(samples.len(), raw_samples.len());
        assert!(
            samples
                .iter()
                .zip(&raw_samples)
                .all(|(a, b)| a.to_bits() == b.to_bits())
        );
        let problems = bad.take_problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].starts_with("helicorder heli"),
            "{}",
            problems[0]
        );
        bad.slots[0].spec_dirty = true;
        let _ = poll(&mut bad, &store, now + 1.0);
        assert!(bad.take_problems().is_empty(), "reported once");
    }

    #[test]
    fn spectrogram_and_spectra_helicorders_encode_valid_frames() {
        let now = 3_600.0;
        let mut store = ChannelStore::new();
        swing_with_ripple(&mut store, 0.0, now, now);

        let mut h = Helicorders::default();
        let mut s = spec(600.0, 4, 0, Some(now), 600.0);
        s.kind = RowKind::Spectrogram;
        s.spectro_window_s = Some(5.0);
        assert!(h.set(s));
        let (meta, samples) = poll(&mut h, &store, now);
        assert_eq!(meta.rows.len(), 4);
        assert!(meta.rows.iter().all(|r| r.mode == "spectrogram"));
        assert!(
            meta.rows
                .iter()
                .all(|r| r.grid.as_ref().is_some_and(|g| g.has_payload))
        );
        // Line-based resolution (600 s / 1024 -> 1 s) instead of coarse full-span dt.
        let dt0 = meta.rows[0].grid.as_ref().unwrap().dt;
        assert!(dt0 <= 2.0, "expected crisp line-level dt, got {dt0}");
        let db0 = meta.rows[0].grid.as_ref().unwrap().db_min;
        assert!(
            meta.rows
                .iter()
                .all(|r| r.grid.as_ref().unwrap().db_min == db0)
        );
        assert!(!samples.is_empty());

        let mut xy_spec = spec(600.0, 4, 0, Some(now), 600.0);
        xy_spec.kind = RowKind::Spectra;
        assert!(h.set(xy_spec));
        let (xy_meta, xy_samples) = poll(&mut h, &store, now + 1.0);
        assert_eq!(xy_meta.rows.len(), 1);
        assert_eq!(xy_meta.rows[0].mode, "xy");
        assert!(xy_meta.rows[0].xy.is_some());
        assert!(!xy_samples.is_empty());
    }

    #[test]
    fn throttled_archive_chunk_is_not_lost_on_spectrogram_helicorder() {
        let now = 3_600.0;
        let mut store = ChannelStore::new();
        // Start with only the newest line populated; earlier lines are empty.
        swing_with_ripple(&mut store, 3_000.0, 3_600.0, now);

        let mut h = Helicorders::default();
        let mut s = spec(600.0, 4, 0, Some(now), 600.0);
        s.kind = RowKind::Spectrogram;
        assert!(h.set(s));
        let (first_meta, _) = poll(&mut h, &store, now);
        assert_eq!(first_meta.rows.len(), 4);

        // An archive chunk lands on line 1 (1800..2400) inside the 0.5 s emit throttle.
        swing_with_ripple(&mut store, 1_800.0, 2_400.0, now + 0.1);
        h.note_samples(&nslc(), 1_800.0, 2_400.0);
        assert!(h.poll_frames(&store, now + 0.1).is_empty());

        // Once the throttle elapses, line 1 must be recomputed and sent with finite values.
        let (next_meta, next_samples) = poll(&mut h, &store, now + 0.6);
        assert!(
            next_meta.rows[1]
                .grid
                .as_ref()
                .is_some_and(|g| g.has_payload),
            "throttled archive chunk on line 1 must emit payload"
        );
        assert!(
            next_samples.iter().any(|v| v.is_finite()),
            "line 1 must contain finite spectrogram values, not black NaNs"
        );
    }
}
