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
//! display filter applies to all row kinds.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use qn_core::{Epoch, Nslc, Trace, TraceBuffer};
use serde::{Deserialize, Serialize};

use crate::frame::FreqTick;
use crate::memory::{DrawingMemory, list_bytes};
use crate::pyramid::{ColumnGrid, Dirty, EnvelopeCache, MinMaxPyramid, RangeStats};
use crate::scale::{HeldRange, fit_range};
use crate::spectro::{GridLayout, PayloadChoice, SpectroCache};
use crate::store::{ChannelStore, CoverageSpan, VisibleWindow};
use crate::time_axis::{Tick, TimeView, ViewLimits, time_ticks};

/// Relative step of the column-width ladder (one 48th of an octave, about 1.5%).
const DT_LADDER: f64 = std::f64::consts::LN_2 / 48.0;

/// Seconds added on each side of the samples a row read, on top of two columns
/// and two samples, before new or removed samples are compared with them. It
/// covers the half-sample tolerance of inserts, the column after an insert that
/// [`EnvelopeCache`] also refreshes, and the 1 s drift a spectra or
/// particle-motion row reuses its last result across.
const DEPS_MARGIN_S: f64 = 2.0;

/// How often an idle viewport compares its rows' coverage with the last frame
/// when no packet arrived for them. Coverage also changes with time alone (a
/// recent empty answer stops showing as loading), which needs no finer step.
const COVERAGE_RECHECK_S: f64 = 1.0;

/// Smallest right margin of a live frame, in seconds. See [`live_right_margin_s`].
const LIVE_MARGIN_MIN_S: f64 = 2.0;

/// Right margin of a live frame as a share of the span. See [`live_right_margin_s`].
const LIVE_MARGIN_SHARE: f64 = 0.05;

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
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RowSpec {
    pub nslc: Nslc,
    pub kind: RowKind,
    /// Per-row spectrogram STFT window length in seconds (default 2.0 s).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spectro_window_s: Option<f64>,
}

impl RowSpec {
    /// Creates a row with default per-row display options.
    pub fn new(nslc: Nslc, kind: RowKind) -> Self {
        Self {
            nslc,
            kind,
            spectro_window_s: None,
        }
    }

    /// Resolved spectrogram window length (seconds), clamped to `[0.25, 64.0]`.
    pub(crate) fn effective_spectro_window_s(&self) -> f64 {
        crate::spectro::normalize_spectro_window_s(self.spectro_window_s)
    }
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

/// Default Butterworth order of display filters.
pub const WAVE_FILTER_ORDER: usize = 4;
/// Minimum allowed custom Butterworth order.
pub const WAVE_FILTER_MIN_ORDER: usize = 1;
/// Maximum allowed custom Butterworth order.
pub const WAVE_FILTER_MAX_ORDER: usize = 20;

const fn default_filter_order() -> usize {
    WAVE_FILTER_ORDER
}

fn is_default_order(order: &usize) -> bool {
    *order == WAVE_FILTER_ORDER
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Resolved display filter parameters ready for `qn_dsp::butter`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DisplayBand {
    pub band: qn_dsp::butter::Band,
    pub order: usize,
    pub zero_phase: bool,
}

impl DisplayBand {
    /// Applies this Butterworth filter in place to `samples` sampled at `rate`.
    pub(crate) fn apply(self, samples: &mut [f64], rate: f64) {
        let Ok(sos) = qn_dsp::butter::butter(self.order, self.band, rate) else {
            return;
        };
        self.apply_sos(&sos, samples);
    }

    /// Applies pre-designed second-order sections in place (causal or zero-phase).
    pub(crate) fn apply_sos(self, sos: &[qn_dsp::Sos], samples: &mut [f64]) {
        if self.zero_phase {
            qn_dsp::filter::sosfiltfilt_steady(sos, samples);
        } else {
            qn_dsp::filter::sosfilt_steady(sos, samples);
        }
    }

    /// Like [`DisplayBand::apply_sos`], but each finite run is filtered on
    /// its own and non-finite samples stay as they are.
    pub(crate) fn apply_sos_finite(self, sos: &[qn_dsp::Sos], samples: &mut [f64]) {
        let mut i = 0;
        while i < samples.len() {
            if !samples[i].is_finite() {
                i += 1;
                continue;
            }
            let j = samples[i..]
                .iter()
                .position(|v| !v.is_finite())
                .map_or(samples.len(), |p| i + p);
            self.apply_sos(sos, &mut samples[i..j]);
            i = j;
        }
    }

    /// Right-side settle padding (seconds) needed for zero-phase backward pass.
    pub(crate) fn tail_settle_s(self) -> f64 {
        if self.zero_phase {
            filter_settle_s(self.band)
        } else {
            0.0
        }
    }
}

/// The display filter applied before a row or a helicorder is drawn:
/// Butterworth of configurable order (default 4), causal (`sosfilt_steady`) or
/// zero-phase (`sosfiltfilt_steady`, available on static/historical windows),
/// corners in Hz. `None` keeps the raw samples.
///
/// Serialized as `{"kind": "highpass", "low_hz": 1.0}` (with optional `"order"`
/// and `"zero_phase"` when non-default); only that tagged form is read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WaveFilter {
    #[default]
    None,
    /// Passes above `low_hz`.
    Highpass {
        low_hz: f64,
        #[serde(
            default = "default_filter_order",
            skip_serializing_if = "is_default_order"
        )]
        order: usize,
        #[serde(default, skip_serializing_if = "is_false")]
        zero_phase: bool,
    },
    /// Passes below `high_hz`.
    Lowpass {
        high_hz: f64,
        #[serde(
            default = "default_filter_order",
            skip_serializing_if = "is_default_order"
        )]
        order: usize,
        #[serde(default, skip_serializing_if = "is_false")]
        zero_phase: bool,
    },
    /// Passes between `low_hz` and `high_hz`.
    Bandpass {
        low_hz: f64,
        high_hz: f64,
        #[serde(
            default = "default_filter_order",
            skip_serializing_if = "is_default_order"
        )]
        order: usize,
        #[serde(default, skip_serializing_if = "is_false")]
        zero_phase: bool,
    },
}

impl WaveFilter {
    /// Default order-4 causal high-pass filter.
    pub const fn highpass(low_hz: f64) -> Self {
        Self::Highpass {
            low_hz,
            order: WAVE_FILTER_ORDER,
            zero_phase: false,
        }
    }

    /// Default order-4 causal low-pass filter.
    pub const fn lowpass(high_hz: f64) -> Self {
        Self::Lowpass {
            high_hz,
            order: WAVE_FILTER_ORDER,
            zero_phase: false,
        }
    }

    /// Default order-4 causal band-pass filter.
    pub const fn bandpass(low_hz: f64, high_hz: f64) -> Self {
        Self::Bandpass {
            low_hz,
            high_hz,
            order: WAVE_FILTER_ORDER,
            zero_phase: false,
        }
    }

    /// Configured Butterworth order (4 for `None`).
    pub const fn order(&self) -> usize {
        match *self {
            Self::None => WAVE_FILTER_ORDER,
            Self::Highpass { order, .. }
            | Self::Lowpass { order, .. }
            | Self::Bandpass { order, .. } => order,
        }
    }

    /// Whether zero-phase (forward–backward) filtering was requested.
    pub const fn zero_phase(&self) -> bool {
        match *self {
            Self::None => false,
            Self::Highpass { zero_phase, .. }
            | Self::Lowpass { zero_phase, .. }
            | Self::Bandpass { zero_phase, .. } => zero_phase,
        }
    }

    /// The pass band for a channel sampled at `rate` Hz. `Ok(None)` draws raw
    /// samples. Corners must be finite and above 0, order in `1..=20`, and a
    /// band-pass needs `low_hz < high_hz`. When a band-pass's upper corner
    /// reaches or exceeds Nyquist (`low_hz < nyquist <= high_hz`, e.g. `1–10 Hz`
    /// on a 20 Hz channel), it degrades cleanly to a `low_hz` high-pass filter;
    /// a low-pass at or above Nyquist passes the whole band (`Ok(None)`).
    pub fn band(&self, rate: f64) -> Result<Option<qn_dsp::butter::Band>, String> {
        use qn_dsp::butter::Band;
        let nyquist = (rate.is_finite() && rate > 0.0).then_some(rate / 2.0);
        if *self != Self::None {
            let ord = self.order();
            if !(WAVE_FILTER_MIN_ORDER..=WAVE_FILTER_MAX_ORDER).contains(&ord) {
                return Err(format!(
                    "{} needs order in {WAVE_FILTER_MIN_ORDER}–{WAVE_FILTER_MAX_ORDER}",
                    self.label()
                ));
            }
        }
        match *self {
            Self::None => Ok(None),
            Self::Highpass { low_hz, .. } => {
                if !(low_hz.is_finite() && low_hz > 0.0) {
                    return Err(format!("{} needs corners above 0 Hz", self.label()));
                }
                if let Some(nyq) = nyquist
                    && low_hz >= nyq
                {
                    return Err(format!(
                        "{} is not below the {nyq} Hz Nyquist frequency of a {rate} Hz channel",
                        self.label()
                    ));
                }
                Ok(Some(Band::Highpass(low_hz)))
            }
            Self::Lowpass { high_hz, .. } => {
                if !(high_hz.is_finite() && high_hz > 0.0) {
                    return Err(format!("{} needs corners above 0 Hz", self.label()));
                }
                if let Some(nyq) = nyquist
                    && high_hz >= nyq
                {
                    return Ok(None);
                }
                Ok(Some(Band::Lowpass(high_hz)))
            }
            Self::Bandpass {
                low_hz, high_hz, ..
            } => {
                if !(low_hz.is_finite() && low_hz > 0.0 && high_hz.is_finite() && high_hz > 0.0) {
                    return Err(format!("{} needs corners above 0 Hz", self.label()));
                }
                if low_hz >= high_hz {
                    return Err(format!(
                        "{} needs a low corner below the high corner",
                        self.label()
                    ));
                }
                if let Some(nyq) = nyquist {
                    if low_hz >= nyq {
                        return Err(format!(
                            "{} is not below the {nyq} Hz Nyquist frequency of a {rate} Hz channel",
                            self.label()
                        ));
                    }
                    if high_hz >= nyq {
                        return Ok(Some(Band::Highpass(low_hz)));
                    }
                }
                Ok(Some(Band::Bandpass(low_hz, high_hz)))
            }
        }
    }

    /// Resolves this filter into a [`DisplayBand`] for `rate` Hz. Zero-phase is
    /// only honoured when `allow_zero_phase` is true (fixed/historical windows).
    pub(crate) fn display_band(
        &self,
        rate: f64,
        allow_zero_phase: bool,
    ) -> Result<Option<DisplayBand>, String> {
        Ok(self.band(rate)?.map(|band| DisplayBand {
            band,
            order: self.order(),
            zero_phase: allow_zero_phase && self.zero_phase(),
        }))
    }

    /// Short English name for the log, such as `band-pass 1–10 Hz`.
    pub fn label(&self) -> String {
        let base = match *self {
            Self::None => return "no filter".into(),
            Self::Highpass { low_hz, .. } => format!("high-pass {low_hz} Hz"),
            Self::Lowpass { high_hz, .. } => format!("low-pass {high_hz} Hz"),
            Self::Bandpass {
                low_hz, high_hz, ..
            } => format!("band-pass {low_hz}–{high_hz} Hz"),
        };
        let ord = self.order();
        let zp = self.zero_phase();
        match (ord != WAVE_FILTER_ORDER, zp) {
            (false, false) => base,
            (true, false) => format!("{base} (order {ord})"),
            (false, true) => format!("{base} (zero-phase)"),
            (true, true) => format!("{base} (order {ord}, zero-phase)"),
        }
    }
}

/// Causal Butterworth settle prefix in seconds for a display band.
pub(crate) fn filter_settle_s(band: qn_dsp::butter::Band) -> f64 {
    use qn_dsp::butter::Band;
    let f = match band {
        Band::Highpass(lo) | Band::Bandpass(lo, _) | Band::Bandstop(lo, _) => lo,
        Band::Lowpass(hi) => hi,
    };
    if f.is_finite() && f > 0.0 {
        (10.0 / f).clamp(2.0, 20.0)
    } else {
        5.0
    }
}

/// The band to draw `nslc` with, or `None` for raw samples. An invalid filter
/// is drawn raw and reported once per `(filter, reason)` in `reported`.
pub(crate) fn checked_band(
    filter: WaveFilter,
    rate: Option<f64>,
    allow_zero_phase: bool,
    owner: (&str, &str),
    nslc: &Nslc,
    reported: &mut std::collections::BTreeSet<String>,
    problems: &mut Vec<String>,
) -> Option<DisplayBand> {
    if filter == WaveFilter::None {
        return None;
    }
    match filter.display_band(rate.unwrap_or(f64::NAN), allow_zero_phase) {
        Ok(band) => band,
        Err(why) => {
            if reported.insert(why.clone()) {
                let (kind, id) = owner;
                problems.push(format!("{kind} {id}, {nslc}: {why}; drawn unfiltered"));
            }
            None
        }
    }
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
    pub f_min: f64,
    pub f_max: f64,
    pub f_nyq: f64,
    pub db_min: f32,
    pub db_max: f32,
    pub freq_ticks: Vec<FreqTick>,
    /// Cached column count. Present even when `values` is empty.
    pub cols: u32,
    /// Column-major samples. Filled only when this frame sends the payload:
    /// the whole grid, or the columns `patch` names.
    pub values: Vec<f32>,
    pub has_payload: bool,
    /// `(first column, columns)` when `values` is a patch over the grid the
    /// page holds, `None` when it is the whole grid.
    pub patch: Option<(i64, u32)>,
}

/// One row after a draw. `lo_hi` is the cached column range, wider than the view.
#[derive(Clone, Debug)]
pub(crate) struct RowDraw {
    pub nslc: Nslc,
    pub mode: DrawMode,
    pub dt: f64,
    /// First cached column. Column `k` covers `[k·dt, (k+1)·dt)`.
    pub k0: i64,
    pub lo_hi: Arc<Vec<(i64, f32, f32)>>,
    /// `(time, value)` when [`DrawMode::Polyline`].
    pub points: Vec<(f64, f32)>,
    /// Columns computed by this draw (0 when a scroll stays inside the margin).
    #[cfg_attr(not(test), allow(dead_code))]
    pub recomputed: usize,
    pub y_min: f64,
    pub y_max: f64,
    /// True while the auto-scale is easing toward a smaller range.
    pub easing: bool,
    pub spectro: Option<SpectroDraw>,
    pub xy: Option<XyDraw>,
    /// Time range of the samples this draw read (the display filter's settle
    /// time is added by the caller).
    pub deps: (Epoch, Epoch),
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
    /// Time-axis ticks, none past now.
    pub ticks: Vec<Tick>,
}

/// Cached output of a display-filtered wave row, valid while the filter band,
/// column spacing `dt`, buffer version, and visible range remain covered.
#[derive(Debug)]
struct FilteredCache {
    band: DisplayBand,
    version: u64,
    /// The row's pyramid generation, when the pyramid mirrored the buffer at
    /// that draw: its log then says what changed since.
    generation: Option<u64>,
    dt: f64,
    pk0: i64,
    pk1: i64,
    /// The time window the samples were filtered over, before the settle time.
    window: TimeView,
    polyline: bool,
    lo_hi: Arc<Vec<(i64, f32, f32)>>,
    points: Vec<(f64, f32)>,
}

impl FilteredCache {
    fn covers(&self, band: DisplayBand, version: u64, dt: f64, vk0: i64, vk1: i64) -> bool {
        self.band == band
            && self.version == version
            && self.dt == dt
            && self.pk0 <= vk0
            && self.pk1 >= vk1
    }
}

#[derive(Debug)]
struct RowCache {
    nslc: Nslc,
    kind: RowKind,
    /// The buffers behind everything below, see [`buffer_ids`].
    buffers: Vec<Option<u64>>,
    pyramid: MinMaxPyramid,
    env: EnvelopeCache,
    filtered: Option<FilteredCache>,
    held: HeldRange,
    last_half: Option<f64>,
    spectro_window_s: f64,
    spectro: SpectroCache,
    xy: crate::xy::XyCache,
    /// What the last draw read. `None` until the row is drawn.
    deps: Option<RowDeps>,
}

/// The samples a row's last draw read: `[t0, t1]` of the buffers it watches.
/// New or removed samples outside that range leave its frame as it was.
#[derive(Clone, Copy, Debug, PartialEq)]
struct RowDeps {
    t0: Epoch,
    t1: Epoch,
    /// [`samples_key`] over `[t0, t1]` at that draw.
    key: u64,
}

impl RowCache {
    /// What the row keeps.
    fn memory(&self) -> DrawingMemory {
        let filtered = self
            .filtered
            .as_ref()
            .map_or(0, |f| list_bytes(&f.lo_hi) + list_bytes(&f.points));
        DrawingMemory {
            rows: 1,
            levels: self.pyramid.bytes(),
            columns: self.env.bytes() + filtered,
            spectra: self.spectro.bytes() + self.xy.bytes(),
        }
    }

    fn new(row: &RowSpec) -> Self {
        Self {
            nslc: row.nslc.clone(),
            kind: row.kind,
            buffers: Vec::new(),
            pyramid: MinMaxPyramid::new(),
            env: EnvelopeCache::new(),
            filtered: None,
            held: HeldRange::default(),
            last_half: None,
            spectro_window_s: row.effective_spectro_window_s(),
            spectro: SpectroCache::new(),
            xy: crate::xy::XyCache::new(),
            deps: None,
        }
    }

    /// Drops what was drawn from the row's samples.
    fn forget_drawn(&mut self) {
        self.env = EnvelopeCache::new();
        self.filtered = None;
        self.spectro = SpectroCache::new();
        self.xy = crate::xy::XyCache::new();
    }

    /// Starts over when `buffers` are not the ones drawn last: a channel was
    /// dropped, and what came back may be other samples at the same times.
    fn follow_buffers(&mut self, buffers: Vec<Option<u64>>) {
        if self.buffers != buffers {
            self.buffers = buffers;
            self.pyramid = MinMaxPyramid::new();
            self.forget_drawn();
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
    /// Filter problems already reported for the current filter.
    filter_reported: std::collections::BTreeSet<String>,
    /// Coverage of each row in the last frame sent, in row order.
    emitted_coverage: Vec<Vec<CoverageSpan>>,
    /// When `emitted_coverage` was last compared with the store's.
    coverage_checked: Option<Epoch>,
    /// Loaded and never drawn ([`Viewports::set_hidden`]).
    hidden: bool,
}

/// The viewports the engine is tracking. The actor is the only writer.
#[derive(Debug, Default)]
pub(crate) struct Viewports {
    slots: Vec<Slot>,
    /// Sample ranges inserted since the last [`Viewports::draw`].
    pending: Vec<(Nslc, Epoch, Epoch)>,
    coverage_pending: bool,
    event_pending: bool,
    /// Lines for the log, taken by [`Viewports::take_problems`].
    problems: Vec<String>,
}

impl Viewports {
    /// What the rows of every viewport keep.
    pub(crate) fn memory(&self) -> DrawingMemory {
        let mut sum = DrawingMemory::default();
        for row in self.slots.iter().flat_map(|slot| &slot.rows) {
            sum += row.memory();
        }
        sum
    }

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
                    let mut cache = old
                        .iter()
                        .position(|c| c.nslc == row.nslc && c.kind == row.kind)
                        .map(|i| old.swap_remove(i))
                        .unwrap_or_else(|| RowCache::new(row));
                    cache.spectro_window_s = row.effective_spectro_window_s();
                    cache
                })
                .collect();
            slot.spec = spec;
            slot.hidden = false;
            if jumped {
                for row in &mut slot.rows {
                    row.held = HeldRange::default();
                    row.last_half = None;
                }
            }
            if filter_changed {
                for row in &mut slot.rows {
                    row.forget_drawn();
                    row.held = HeldRange::default();
                    row.last_half = None;
                }
                slot.filter_reported.clear();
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
                filter_reported: std::collections::BTreeSet::new(),
                emitted_coverage: Vec::new(),
                coverage_checked: None,
                hidden: false,
            });
        }
        true
    }

    /// Like [`Self::set`], for a viewport nobody looks at: what it shows is
    /// loaded, and nothing is drawn or kept for it.
    pub(crate) fn set_hidden(&mut self, spec: ViewportSpec) -> bool {
        let id = spec.id.clone();
        let set = self.set(spec);
        if let Some(slot) = self.slots.iter_mut().find(|s| set && s.spec.id == id) {
            slot.hidden = true;
            slot.rows.clear();
        }
        set
    }

    /// Problems found while drawing (an invalid filter), each reported once.
    pub(crate) fn take_problems(&mut self) -> Vec<String> {
        std::mem::take(&mut self.problems)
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
                let span = row_window(row, view);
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

    /// Builds one viewport slot's columns (or polyline points) from `store`.
    fn draw_slot(
        slot: &mut Slot,
        problems: &mut Vec<String>,
        store: &ChannelStore,
        now: Epoch,
        pending: &[(Nslc, Epoch, Epoch)],
    ) -> Option<ViewportDraw> {
        let view = resolve_window(slot.spec.window, now)?;
        let raw = view.span() / f64::from(slot.spec.px_width);
        let dt = stable_dt(raw, slot.dt);
        slot.dt = Some(dt);
        let grid = ColumnGrid::new(dt);
        let (vk0, vk1) = view_columns(grid, view);
        let (pad, pk0, pk1) = padding(slot.spec.window, view, dt, vk0, vk1);
        let geom = DrawGeom {
            grid,
            dt,
            view,
            pad,
            now,
            vk0,
            vk1,
            pk0,
            pk1,
        };
        let filter = slot.spec.display.filter;
        let allow_zero_phase = matches!(slot.spec.window, TimeWindow::Fixed { .. });
        let mut rows = Vec::with_capacity(slot.rows.len());
        for row in &mut slot.rows {
            row.follow_buffers(buffer_ids(store, row.kind, &row.nslc));
            // Its columns may be of samples that others have replaced since.
            let shortened_at = store.shortened_at(&row.nslc);
            row.filtered.take_if(|c| c.version < shortened_at);
            let ranges: Vec<(Epoch, Epoch)> = pending
                .iter()
                .filter(|(n, _, _)| row_watches(row.kind, &row.nslc, n))
                .map(|(_, a, b)| (*a, *b))
                .collect();
            let samples_changed = !ranges.is_empty();
            let buf = store.buffer(&row.nslc);
            let band = checked_band(
                filter,
                buf.and_then(TraceBuffer::rate),
                allow_zero_phase,
                ("viewport", &slot.spec.id),
                &row.nslc,
                &mut slot.filter_reported,
                problems,
            );
            let (drawn, used_band) = match row.kind {
                RowKind::Wave => (draw_row(row, buf, &geom, &ranges, band), band),
                RowKind::Spectrogram => (draw_spectro(row, buf, view, now, &ranges, band), band),
                RowKind::Spectra => (draw_spectra(row, buf, view, samples_changed, band), band),
                RowKind::ParticleMotion => {
                    let names =
                        crate::xy::components(&row.nslc, |nslc| store.buffer(nslc).is_some());
                    let bufs = [
                        store.buffer(&names[0]),
                        store.buffer(&names[1]),
                        store.buffer(&names[2]),
                    ];
                    let pm_band = checked_band(
                        filter,
                        bufs[0].and_then(TraceBuffer::rate),
                        allow_zero_phase,
                        ("viewport", &slot.spec.id),
                        &row.nslc,
                        &mut slot.filter_reported,
                        problems,
                    );
                    (
                        draw_particle(row, &names, &bufs, view, samples_changed, pm_band),
                        pm_band,
                    )
                }
            };
            row.deps = Some(row_deps(row, &drawn, buf, used_band, store));
            rows.push(drawn);
        }
        let axis_px = slot.spec.display.axis_px_width;
        let mut ticks = time_ticks(
            &view,
            if axis_px > 0.0 {
                axis_px
            } else {
                slot.spec.px_width
            },
            slot.spec.display.utc_offset_secs,
        );
        ticks.retain(|tick| tick.t <= now + 1e-3);
        Some(ViewportDraw {
            id: slot.spec.id.clone(),
            view,
            dt,
            rows,
            ticks,
        })
    }

    /// Builds each viewport's columns (or polyline points) from `store`.
    #[cfg(test)]
    pub(crate) fn draw(&mut self, store: &ChannelStore, now: Epoch) -> Vec<ViewportDraw> {
        let pending = std::mem::take(&mut self.pending);
        let mut out = Vec::with_capacity(self.slots.len());
        for slot in &mut self.slots {
            if let Some(drawn) = Self::draw_slot(slot, &mut self.problems, store, now, &pending) {
                out.push(drawn);
            }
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
        if !now.is_finite() {
            return Vec::new();
        }
        if self.slots.is_empty() {
            // No cache to refresh, and a new viewport draws from scratch.
            self.pending.clear();
            return Vec::new();
        }
        let coverage = self.coverage_pending;
        let event = self.event_pending;
        let pending = &self.pending;
        let easing_only: Vec<Option<bool>> = self
            .slots
            .iter_mut()
            .map(|slot| slot_reason(slot, pending, coverage, event, now, store))
            .collect();
        if easing_only.iter().all(Option::is_none) {
            // Every slot checked these ranges against the samples it last
            // read and none of them overlap, so no cache needs them later.
            self.pending.clear();
            return Vec::new();
        }
        let pending = std::mem::take(&mut self.pending);
        self.coverage_pending = false;
        self.event_pending = false;
        let mut out = Vec::new();
        for (slot, reason) in self.slots.iter_mut().zip(easing_only) {
            let Some(easing_only) = reason else {
                continue;
            };
            let Some(mut draw) = Self::draw_slot(slot, &mut self.problems, store, now, &pending)
            else {
                continue;
            };
            let easing = draw.rows.iter().any(|row| row.easing);
            slot.easing = easing;
            if !emit_due(slot, now, easing_only) {
                if !easing_only || !easing {
                    slot.pending_emit = true;
                }
                continue;
            }
            let defer_payload = assign_payloads(slot, &mut draw, now);
            let coverage = draw_coverage(&draw, store, now);
            let bytes = encode_draw(&draw, &coverage, store, now, overlay);
            slot.last_emit = Some(now);
            slot.pending_emit = defer_payload;
            slot.spec_dirty = false;
            slot.emitted_view = Some(draw.view);
            slot.emitted_coverage = coverage;
            slot.coverage_checked = Some(now);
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

/// Why `slot` needs a frame: `Some(false)` for a change on screen, `Some(true)`
/// when only the auto-scale is easing, `None` when its last frame still holds.
///
/// A row's samples count as changed only inside the range its last draw read
/// (see [`RowDeps`]), and its coverage only inside the view, so packets for
/// other times or other channels leave an idle window alone.
fn slot_reason(
    slot: &mut Slot,
    pending: &[(Nslc, Epoch, Epoch)],
    coverage: bool,
    event: bool,
    now: Epoch,
    store: &ChannelStore,
) -> Option<bool> {
    if slot.hidden {
        return None;
    }
    let view = resolve_window(slot.spec.window, now)?;
    let moved = match slot.emitted_view {
        None => true,
        Some(prev) => (prev.t0 - view.t0).abs() > 1e-6 || (prev.t1 - view.t1).abs() > 1e-6,
    };
    let hard = slot.spec_dirty
        || slot.pending_emit
        || coverage
        || event
        || moved
        || samples_changed(slot, pending, store)
        || columns_missing(slot, view, store)
        || (coverage_due(slot, pending, now) && coverage_changed(slot, view, now, store));
    if hard {
        Some(false)
    } else if slot.easing || slot.rows.iter().any(|row| row.held.wants_ease(now)) {
        Some(true)
    } else {
        None
    }
}

/// Whether any row's samples changed inside the range its last draw read:
/// a noted insert overlaps it, or its [`samples_key`] moved (a removal, or a
/// buffer that appeared). A filtered row whose buffer changed only elsewhere
/// keeps its cached columns: its version is moved up to the buffer's.
fn samples_changed(
    slot: &mut Slot,
    pending: &[(Nslc, Epoch, Epoch)],
    store: &ChannelStore,
) -> bool {
    let mut changed = false;
    for row in &mut slot.rows {
        let Some(deps) = row.deps else {
            changed = true;
            continue;
        };
        let noted = pending.iter().any(|(nslc, a, b)| {
            row_watches(row.kind, &row.nslc, nslc) && *a <= deps.t1 && *b >= deps.t0
        });
        if noted || samples_key(store, row.kind, &row.nslc, deps.t0, deps.t1) != deps.key {
            changed = true;
            continue;
        }
        if let (Some(cache), Some(buf)) = (row.filtered.as_mut(), store.buffer(&row.nslc)) {
            cache.version = buf.version();
        }
    }
    changed
}

/// Whether to compare coverage on this check: a packet arrived for one of the
/// slot's rows (it may end a tail or a gap), or [`COVERAGE_RECHECK_S`] passed.
/// Archive answers and visibility changes mark coverage for every viewport.
fn coverage_due(slot: &Slot, pending: &[(Nslc, Epoch, Epoch)], now: Epoch) -> bool {
    let timed = slot
        .coverage_checked
        .is_none_or(|at| now < at || now - at >= COVERAGE_RECHECK_S);
    timed
        || pending.iter().any(|(nslc, _, _)| {
            slot.rows
                .iter()
                .any(|row| row_watches(row.kind, &row.nslc, nslc))
        })
}

/// Whether a row's coverage over the view differs from the last frame's. The
/// archive ledger and time itself change it (a near-now empty answer turns
/// from loading to empty), not only samples.
fn coverage_changed(slot: &mut Slot, view: TimeView, now: Epoch, store: &ChannelStore) -> bool {
    slot.coverage_checked = Some(now);
    slot.emitted_coverage.len() != slot.rows.len()
        || slot
            .rows
            .iter()
            .zip(&slot.emitted_coverage)
            .any(|(row, sent)| store.coverage(&row.nslc, view.t0, view.t1, now) != *sent)
}

/// Each row's coverage over the drawn view, as the frame carries it.
fn draw_coverage(draw: &ViewportDraw, store: &ChannelStore, now: Epoch) -> Vec<Vec<CoverageSpan>> {
    draw.rows
        .iter()
        .map(|row| store.coverage(&row.nslc, draw.view.t0, draw.view.t1, now))
        .collect()
}

/// What `row`'s draw read, widened by [`DEPS_MARGIN_S`], two columns, two
/// samples and the display filter's settle time on both sides.
fn row_deps(
    row: &RowCache,
    drawn: &RowDraw,
    buf: Option<&TraceBuffer>,
    band: Option<DisplayBand>,
    store: &ChannelStore,
) -> RowDeps {
    let rate = buf
        .and_then(TraceBuffer::rate)
        .filter(|rate| rate.is_finite() && *rate > 0.0)
        .unwrap_or(1.0);
    let settle = band.map_or(0.0, |band| filter_settle_s(band.band));
    let column = if drawn.dt.is_finite() {
        drawn.dt.max(0.0)
    } else {
        0.0
    };
    let widen = DEPS_MARGIN_S + 2.0 * column + (2.0 / rate).min(60.0) + settle;
    let (t0, t1) = (drawn.deps.0 - widen, drawn.deps.1 + widen);
    RowDeps {
        t0,
        t1,
        key: samples_key(store, row.kind, &row.nslc, t0, t1),
    }
}

/// The [`ChannelStore::buffer_id`] of every channel a row of `kind` for `nslc`
/// may read.
pub(crate) fn buffer_ids(store: &ChannelStore, kind: RowKind, nslc: &Nslc) -> Vec<Option<u64>> {
    match kind {
        RowKind::ParticleMotion => crate::xy::candidates(nslc)
            .iter()
            .map(|name| store.buffer_id(name))
            .collect(),
        _ => vec![store.buffer_id(nslc)],
    }
}

/// Fingerprint of what the buffers `kind` and `nslc` read hold over `[t0, t1]`
/// (a particle-motion row reads every component it may use).
fn samples_key(store: &ChannelStore, kind: RowKind, nslc: &Nslc, t0: Epoch, t1: Epoch) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    buffer_ids(store, kind, nslc).hash(&mut hasher);
    match kind {
        RowKind::ParticleMotion => {
            for name in crate::xy::candidates(nslc) {
                hash_samples(store.buffer(&name), t0, t1, &mut hasher);
            }
        }
        _ => hash_samples(store.buffer(nslc), t0, t1, &mut hasher),
    }
    hasher.finish()
}

/// Feeds `hasher` the newest rate of `buf` (a frame reports it), and for each
/// segment overlapping `[t0, t1]` its rate, the time of its first sample in
/// range (to the microsecond) and how many samples fall in range. Samples are
/// never rewritten in place: an insert only fills empty time and a removal
/// drops samples, so for one buffer the same fingerprint means the same
/// samples.
fn hash_samples(buf: Option<&TraceBuffer>, t0: Epoch, t1: Epoch, hasher: &mut impl Hasher) {
    let Some(buf) = buf else {
        return;
    };
    buf.rate().map(f64::to_bits).hash(hasher);
    let segments = buf.segments();
    let first = segments.partition_point(|seg| seg.end_exclusive() < t0);
    for seg in &segments[first..] {
        if seg.start > t1 {
            break;
        }
        let Some((i0, i1)) = samples_within(seg, t0, t1) else {
            continue;
        };
        seg.rate.to_bits().hash(hasher);
        ((seg.time_at(i0) * 1e6).round() as i64).hash(hasher);
        (i1 - i0).hash(hasher);
    }
}

/// Indices `i0..i1` of the samples of `seg` at times within `[t0, t1]`, or
/// `None` when there are none.
fn samples_within(seg: &Trace, t0: Epoch, t1: Epoch) -> Option<(usize, usize)> {
    if seg.is_empty() || !(seg.rate.is_finite() && seg.rate > 0.0) {
        return None;
    }
    let len = seg.len() as f64;
    let a = ((t0 - seg.start) * seg.rate).ceil().clamp(0.0, len);
    let b = (((t1 - seg.start) * seg.rate).floor() + 1.0).clamp(0.0, len);
    if !(a.is_finite() && b.is_finite()) || b <= a {
        return None;
    }
    Some((a as usize, b as usize))
}

fn columns_missing(slot: &Slot, view: TimeView, store: &ChannelStore) -> bool {
    let Some(dt) = slot.dt else {
        return true;
    };
    let grid = ColumnGrid::new(dt);
    let (k0, k1) = view_columns(grid, view);
    let filter = slot.spec.display.filter;
    let allow_zero_phase = matches!(slot.spec.window, TimeWindow::Fixed { .. });
    // Spectrogram rows keep their own cache; filtered wave rows check their
    // own `FilteredCache` so a fixed filtered viewport stays idle instead of
    // refiltering on every tick.
    slot.rows.iter().any(|row| {
        if row.kind != RowKind::Wave {
            return false;
        }
        let Some(buf) = store.buffer(&row.nslc) else {
            return false;
        };
        // The band the draw used: `checked_band` reads a buffer with no
        // samples, and so no rate, as NaN Hz.
        if filter != WaveFilter::None
            && let Ok(Some(band)) =
                filter.display_band(buf.rate().unwrap_or(f64::NAN), allow_zero_phase)
        {
            return !row
                .filtered
                .as_ref()
                .is_some_and(|c| c.covers(band, buf.version(), dt, k0, k1));
        }
        !row.env.covers(grid, k0, k1)
    })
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
        let bins = spec.bins as usize;
        let whole = bins.saturating_mul(spec.cols as usize);
        let values = cache.spectro.values();
        if whole == 0 || !bins.is_multiple_of(2) || values.len() != whole {
            // No grid to send: whatever the page held, the next one goes whole.
            cache.spectro.forget_sent();
            spec.has_payload = false;
            continue;
        }
        let layout = GridLayout {
            k0: spec.k0,
            cols: spec.cols,
            bins: spec.bins,
            dt: spec.dt,
        };
        match cache.spectro.payload(now, force, layout) {
            PayloadChoice::Send => {
                spec.has_payload = true;
                spec.values = cache.spectro.values().to_vec();
            }
            PayloadChoice::Patch { k0, cols } => {
                let from = usize::try_from(k0 - spec.k0).unwrap_or(0) * bins;
                let to = from + cols as usize * bins;
                spec.has_payload = true;
                spec.values = cache.spectro.values()[from..to].to_vec();
                spec.patch = Some((k0, cols));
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
    coverage: &[Vec<CoverageSpan>],
    store: &ChannelStore,
    now: Epoch,
    overlay: &crate::event::FrameOverlay,
) -> Vec<u8> {
    let wave = draw
        .rows
        .iter()
        .find(|row| matches!(row.mode, DrawMode::Columns | DrawMode::Polyline));
    // Every `Columns` row in a frame shares the single `FrameMeta::k0`, so
    // align all column rows onto one canonical `frame_k0` even when rows
    // refreshed their caches on different ticks (e.g. per-row filtered caches).
    let frame_k0 = draw
        .rows
        .iter()
        .find(|row| row.mode == DrawMode::Columns && !row.lo_hi.is_empty())
        .or_else(|| draw.rows.iter().find(|row| row.mode == DrawMode::Columns))
        .or(wave)
        .map(|row| row.k0)
        .unwrap_or(0);
    let columns: usize = draw.rows.iter().map(|row| row.lo_hi.len()).sum();
    let mut samples: Vec<f32> = Vec::with_capacity(2 * columns);
    let mut rows = Vec::with_capacity(draw.rows.len());
    for (index, row) in draw.rows.iter().enumerate() {
        let buf = store.buffer(&row.nslc);
        let coverage = coverage
            .get(index)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|span| crate::frame::SpanMeta {
                state: crate::frame::coverage_name(span.state).to_string(),
                t0: span.t0,
                t1: span.t1,
            })
            .collect();
        let at = samples.len();
        let (mode, grid, xy) = match row.mode {
            DrawMode::Columns => {
                if !row.lo_hi.is_empty() {
                    let pad = usize::try_from(row.k0 - frame_k0).unwrap_or(0);
                    let skip = usize::try_from(frame_k0 - row.k0).unwrap_or(0);
                    let held = row.lo_hi.get(skip..).unwrap_or_default();
                    let first = at + 2 * pad;
                    samples.resize(first + 2 * held.len(), f32::NAN);
                    let pairs = samples[first..].as_chunks_mut::<2>().0;
                    for (pair, &(_, lo, hi)) in pairs.iter_mut().zip(held) {
                        *pair = [lo, hi];
                    }
                }
                ("columns", None, None)
            }
            DrawMode::Polyline => {
                let pair = |&(t, value): &(f64, f32)| [(t - draw.view.t0) as f32, value];
                samples.extend(row.points.iter().flat_map(pair));
                ("polyline", None, None)
            }
            DrawMode::Spectrogram => {
                let (values, grid) = spectro_payload(row.spectro.as_ref());
                samples.extend_from_slice(values);
                ("spectrogram", grid, None)
            }
            DrawMode::Xy => {
                let drawn = row.xy.as_ref();
                if let Some(item) = drawn {
                    samples.extend_from_slice(&item.points);
                }
                let bearing = overlay.bearing(&row.nslc.station_id());
                let meta = drawn.map(|item| item.meta.clone().with_event(bearing));
                ("xy", None, meta)
            }
        };
        let count = (samples.len() - at) / 2;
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
            kept: false,
        });
    }
    let meta = crate::frame::FrameMeta {
        viewport: draw.id.clone(),
        now,
        t0: draw.view.t0,
        t1: draw.view.t1,
        dt: wave.map(|row| row.dt).unwrap_or(draw.dt),
        k0: frame_k0,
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
    /// The time drawn around the view: [`padding`].
    pad: TimeView,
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
    band: Option<DisplayBand>,
) -> RowDraw {
    let Some(buf) = buf else {
        return empty_row(&row.nslc, geom.dt, geom.pk0, geom.pad);
    };
    if let Some(band) = band {
        return draw_filtered(row, buf, geom, band);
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
            return empty_row(nslc, geom.dt, geom.pk0, geom.pad);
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
        (Arc::new(lo_hi), env.last_computed())
    };
    let stats = pyramid
        .view(buf)
        .and_then(|v| v.range_stats(geom.view.t0, geom.view.t1));
    let (y_min, y_max, easing) = held_scale(held, last_half, stats, geom.now);
    let k0 = lo_hi.first().map(|(k, _, _)| *k).unwrap_or(query.0);
    let points = if polyline {
        polyline_points(buf, geom.pad)
    } else {
        Vec::new()
    };
    let deps = (
        geom.pad.t0.min(geom.grid.start(query.0)),
        geom.pad.t1.max(geom.grid.start(query.1)),
    );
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
        deps,
    }
}

struct SamplePoint {
    t: f64,
    v: f64,
}

/// Butterworth filter over the padded window, cached across draws while
/// the buffer version, band, spacing, and visible span stay covered.
fn draw_filtered(
    row: &mut RowCache,
    buf: &TraceBuffer,
    geom: &DrawGeom,
    band: DisplayBand,
) -> RowDraw {
    let version = buf.version();
    let cache_hit = row
        .filtered
        .as_ref()
        .is_some_and(|c| c.covers(band, version, geom.dt, geom.vk0, geom.vk1));
    let recomputed = if cache_hit {
        0
    } else {
        let window = geom.pad;
        let polyline = geom.dt * buf.rate().unwrap_or(1.0) < 1.0;
        let mut lo_hi = Vec::new();
        let (mut k, mut t0) = (geom.pk0, window.t0);
        let mut start = window.t0 - filter_settle_s(band.band);
        // A causal filter carries a change forward only, so columns before
        // the first change can stay.
        let kept = row.filtered.take().filter(|cache| {
            let columns = !polyline && !cache.polyline;
            columns && !band.zero_phase && cache.band == band && cache.dt == geom.dt
        });
        if let Some(cache) = kept
            && let Some((from, begin)) =
                unchanged_columns(&cache, &mut row.pyramid, buf, geom, band)
        {
            lo_hi = Arc::unwrap_or_clone(cache.lo_hi);
            lo_hi.truncate((from - cache.pk0) as usize);
            lo_hi.drain(..(geom.pk0 - cache.pk0) as usize);
            // From a column earlier, for the point before `from`.
            (k, start, t0) = (from, begin, geom.grid.start(from - 1));
        }
        let points = filtered_points(buf, start, t0, window.t1, band);
        let mut line = Vec::new();
        let mut n = 0;
        if polyline {
            line.reserve(points.len());
            for point in &points {
                if point.v.is_finite() {
                    line.push((point.t, point.v as f32));
                } else {
                    push_pen_up(&mut line, point.t);
                }
            }
        } else {
            push_filtered_columns(&points, geom.dt, k..geom.pk1, &mut lo_hi);
            n = (geom.pk1 - k).max(0) as usize;
        }
        row.filtered = Some(FilteredCache {
            band,
            version,
            generation: (row.pyramid.view(buf).is_some()).then(|| row.pyramid.generation()),
            dt: geom.dt,
            pk0: geom.pk0,
            pk1: geom.pk1,
            window,
            polyline,
            lo_hi: Arc::new(lo_hi),
            points: line,
        });
        n
    };
    let cached = row.filtered.as_ref().expect("filtered cache populated");
    let stats = if cached.polyline {
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        let mut sum = 0.0;
        let mut count = 0usize;
        for &(t, v) in &cached.points {
            if t >= geom.view.t0 && t < geom.view.t1 && v.is_finite() {
                min = min.min(v);
                max = max.max(v);
                sum += f64::from(v);
                count += 1;
            }
        }
        (count > 0).then_some(RangeStats {
            min,
            max,
            sum,
            count,
        })
    } else {
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        let mut sum = 0.0;
        let mut count = 0usize;
        for &(k, lo, hi) in cached.lo_hi.iter() {
            if k >= geom.vk0 && k < geom.vk1 && lo.is_finite() && hi.is_finite() {
                min = min.min(lo);
                max = max.max(hi);
                sum += 0.5 * (f64::from(lo) + f64::from(hi));
                count += 1;
            }
        }
        (count > 0).then_some(RangeStats {
            min,
            max,
            sum,
            count,
        })
    };
    let (y_min, y_max, easing) = held_scale(&mut row.held, &mut row.last_half, stats, geom.now);
    let k0 = cached
        .lo_hi
        .first()
        .map(|(k, _, _)| *k)
        .unwrap_or(cached.pk0);
    let grid = ColumnGrid::new(cached.dt);
    let deps = (
        cached
            .window
            .t0
            .min(grid.start(cached.pk0))
            .min(geom.pad.t0),
        cached
            .window
            .t1
            .max(grid.start(cached.pk1))
            .max(geom.pad.t1),
    );
    RowDraw {
        nslc: row.nslc.clone(),
        mode: if cached.polyline {
            DrawMode::Polyline
        } else {
            DrawMode::Columns
        },
        dt: geom.dt,
        k0,
        lo_hi: Arc::clone(&cached.lo_hi),
        points: cached.points.clone(),
        recomputed,
        y_min,
        y_max,
        easing,
        spectro: None,
        xy: None,
        deps,
    }
}

/// The columns `[geom.pk0, k)` of `cache` that a new pass would only repeat,
/// as `k`, and the time to start the filter for the ones from `k` on. `None`
/// when all have to be computed. `cache` is of the same causal `band` and
/// column spacing.
///
/// The columns before the first change hold. The later ones need the
/// filter's state at `k`, and that is whatever start it had once the start
/// is forgotten ([`filter_memory_s`]). What stays different, besides the last
/// bit of the `f32` drawn, is the rounding of the filter's `f64` state. It
/// follows the size of the samples and not that of the filtered trace, and
/// stays under 1e-9 of the largest sample: a trace as small as 1e-6 of its
/// channel's offset moves by at most 0.03 px on a row 60 px high. The
/// filtered trace of a constant channel is nothing but such rounding, and
/// moves with it.
///
/// `pyramid` is brought up to date only when its change log decides: a row
/// that never keeps columns (a file, a zoom to single samples, a filter with
/// a memory longer than the window) needs none.
fn unchanged_columns(
    cache: &FilteredCache,
    pyramid: &mut MinMaxPyramid,
    buf: &TraceBuffer,
    geom: &DrawGeom,
    band: DisplayBand,
) -> Option<(i64, Epoch)> {
    let full_start = geom.pad.t0 - filter_settle_s(band.band);
    // Each segment is filtered at its own rate, and a slower one may
    // remember for longer.
    let (mut memory, mut rate) = (0.0f64, None);
    for seg in buf.segments() {
        if seg.end_exclusive() >= full_start && rate.replace(seg.rate) != Some(seg.rate) {
            let sos = qn_dsp::butter::butter(band.order, band.band, seg.rate).ok()?;
            memory = memory.max(filter_memory_s(&sos, seg.rate));
        }
    }
    let kept_until = |change: Epoch| {
        let k = geom.grid.column_of(change).min(cache.pk1);
        // Column `k` may take the last point before a gap, which lies up to
        // a column earlier and needs a settled filter as well.
        let start = geom.grid.start(k - 1) - memory;
        let shorter = cache.pk0 <= geom.pk0 && k > geom.pk0 && start > full_start;
        shorter.then_some((k, start))
    };
    let mut change = cache.window.t1;
    kept_until(change)?;
    if cache.version != buf.version() {
        pyramid.sync(buf);
        match pyramid.dirty_since(cache.generation?) {
            Dirty::Clean => {}
            Dirty::All => return None,
            Dirty::Ranges(ranges) => {
                for (a, b) in ranges {
                    // Samples no pass over this window reads, such as those
                    // the buffer drops at its old end.
                    if b >= full_start {
                        change = change.min(a);
                    }
                }
            }
        }
    }
    let (k, start) = kept_until(change)?;
    // A missing sample is filtered as the last one before it, which a pass
    // that starts on the missing sample does not know.
    let starts_on_missing = |from: Epoch| {
        crate::pyramid::stitched_runs(buf, from, geom.grid.start(k))
            .first()
            .and_then(|run| run.values().next())
            .is_some_and(|v| !v.is_finite())
    };
    if starts_on_missing(start) || starts_on_missing(full_start) {
        return None;
    }
    Some((k, start))
}

/// Seconds after which the filter `sos` at `rate` Hz has forgotten where it
/// started: its slowest pole has then decayed to 2⁻⁶⁴, below the rounding
/// of its `f64` state.
fn filter_memory_s(sos: &[qn_dsp::Sos], rate: f64) -> f64 {
    let radius = sos
        .iter()
        .map(|s| {
            let (half, a2) = (0.5 * s.a[1], s.a[2]);
            let disc = half * half - a2;
            if disc > 0.0 {
                half.abs() + disc.sqrt()
            } else {
                a2.sqrt()
            }
        })
        .fold(0.0, f64::max);
    if radius < 1.0 {
        64.0 * std::f64::consts::LN_2 / (-radius.ln() * rate)
    } else {
        f64::INFINITY
    }
}

/// Appends the min and max of `points` (in time order) in each of the
/// `columns` to `out`. A non-empty column also takes the point just before
/// its first one, so neighbouring columns meet, unless that is a pen-up point
/// (a gap between runs, or a missing sample).
fn push_filtered_columns(
    points: &[SamplePoint],
    dt: f64,
    columns: std::ops::Range<i64>,
    out: &mut Vec<(i64, f32, f32)>,
) {
    out.reserve((columns.end - columns.start).max(0) as usize);
    let mut i = 0usize;
    for k in columns {
        let a = k as f64 * dt;
        let b = (k + 1) as f64 * dt;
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
            if prev.v.is_finite() {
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
}

/// The display-filtered samples over `[t0, t1]`, in time order, with the
/// filter started at `start`, before `t0`. It runs continuously through each
/// stitched run (clock-tear seams included) and restarts after a real gap. A
/// `NaN` point separates runs and stands in for a non-finite input sample
/// (held at the last value for the filter).
fn filtered_points(
    buf: &TraceBuffer,
    start: Epoch,
    t0: Epoch,
    t1: Epoch,
    display: DisplayBand,
) -> Vec<SamplePoint> {
    let tail = display.tail_settle_s();
    let mut out: Vec<SamplePoint> = Vec::new();
    let mut cached_sos: Option<(f64, Vec<qn_dsp::Sos>)> = None;
    for run in crate::pyramid::stitched_runs(buf, start, t1 + tail) {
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
        let sos = match &cached_sos {
            Some((r, s)) if (*r - run.rate).abs() <= 1e-9 => Some(s.as_slice()),
            _ => {
                cached_sos = qn_dsp::butter::butter(display.order, display.band, run.rate)
                    .ok()
                    .map(|s| (run.rate, s));
                cached_sos.as_ref().map(|(_, s)| s.as_slice())
            }
        };
        if let Some(sos) = sos {
            display.apply_sos(sos, &mut data);
        }
        let keep_from = t0 - 1.5 / run.rate;
        let keep_to = t1 + 1.5 / run.rate;
        out.reserve(data.len() + 1);
        let mut i = 0usize;
        for piece in &run.pieces {
            for j in 0..piece.data.len() {
                let t = piece.time_at(j);
                if t >= keep_from && (!display.zero_phase || t <= keep_to) {
                    if let Some(prev) = out.last()
                        && prev.v.is_finite()
                        && prev.t < run.start()
                    {
                        // Strictly between the runs, out of the column `t` starts.
                        out.push(SamplePoint {
                            t: 0.5 * (prev.t + run.start()),
                            v: f64::NAN,
                        });
                    }
                    let v = if missing[i] { f64::NAN } else { data[i] };
                    out.push(SamplePoint { t, v });
                }
                i += 1;
            }
        }
    }
    out
}

/// Applies `display` in place. A run whose rate cannot carry the band is left
/// as it is.
pub(crate) fn apply_band(samples: &mut [f64], rate: f64, display: DisplayBand) {
    display.apply(samples, rate);
}

fn held_scale(
    held: &mut HeldRange,
    last_half: &mut Option<f64>,
    stats: Option<RangeStats>,
    now: Epoch,
) -> (f64, f64, bool) {
    let (center, half) = match stats {
        Some(s) => fit_range(s.min, s.max),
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

fn empty_row(nslc: &Nslc, dt: f64, k0: i64, pad: TimeView) -> RowDraw {
    RowDraw {
        nslc: nslc.clone(),
        mode: DrawMode::Columns,
        dt,
        k0,
        lo_hi: Arc::default(),
        points: Vec::new(),
        recomputed: 0,
        y_min: -1.0,
        y_max: 1.0,
        easing: false,
        spectro: None,
        xy: None,
        deps: (pad.t0, pad.t1),
    }
}

fn draw_spectro(
    row: &mut RowCache,
    buf: Option<&TraceBuffer>,
    view: TimeView,
    now: Epoch,
    ranges: &[(Epoch, Epoch)],
    band: Option<DisplayBand>,
) -> RowDraw {
    let reach = spectro_reach_s(row.spectro_window_s);
    let Some(buf) = buf.filter(|buf| {
        buf.rate()
            .is_some_and(|rate| rate.is_finite() && rate > 0.0)
    }) else {
        return empty_spectro(&row.nslc, view, reach);
    };
    let grid = row
        .spectro
        .update_filtered(buf, view, now, ranges, band, row.spectro_window_s);
    let (mut a, mut b) = (view.t0, view.t1);
    if grid.dt.is_finite() && grid.dt > 0.0 {
        a = a.min(grid.k0 as f64 * grid.dt);
        b = b.max((grid.k0 + i64::from(grid.cols)) as f64 * grid.dt);
    }
    let deps = (a - reach, b + reach);
    RowDraw {
        nslc: row.nslc.clone(),
        mode: DrawMode::Spectrogram,
        dt: grid.dt,
        k0: grid.k0,
        lo_hi: Arc::default(),
        points: Vec::new(),
        recomputed: grid.recomputed,
        y_min: f64::from(grid.db_min),
        y_max: f64::from(grid.db_max),
        easing: false,
        spectro: Some(SpectroDraw {
            k0: grid.k0,
            dt: grid.dt,
            bins: grid.bins,
            f_min: grid.f_min,
            f_max: grid.f_max,
            f_nyq: grid.f_nyq,
            db_min: grid.db_min,
            db_max: grid.db_max,
            freq_ticks: grid.freq_ticks,
            cols: grid.cols,
            values: Vec::new(),
            has_payload: false,
            patch: None,
        }),
        xy: None,
        deps,
    }
}

/// Seconds a spectrogram column's FFT window may reach past the column, and
/// more: the cache recomputes columns whose window touches new samples.
fn spectro_reach_s(window_s: f64) -> f64 {
    let window = if window_s.is_finite() { window_s } else { 0.0 };
    4.0 * window.max(8.0)
}

fn empty_spectro(nslc: &Nslc, view: TimeView, reach: f64) -> RowDraw {
    let dt = crate::spectro::spectro_dt(view.span(), 0.0);
    RowDraw {
        nslc: nslc.clone(),
        mode: DrawMode::Spectrogram,
        dt,
        k0: 0,
        lo_hi: Arc::default(),
        points: Vec::new(),
        recomputed: 0,
        y_min: 0.0,
        y_max: 1.0,
        easing: false,
        spectro: Some(SpectroDraw {
            k0: 0,
            dt,
            bins: 0,
            f_min: 0.0,
            f_max: 0.0,
            f_nyq: 0.0,
            db_min: 0.0,
            db_max: 1.0,
            freq_ticks: Vec::new(),
            cols: 0,
            values: Vec::new(),
            has_payload: false,
            patch: None,
        }),
        xy: None,
        deps: (view.t0 - reach, view.t1 + reach),
    }
}

fn spectro_payload(spec: Option<&SpectroDraw>) -> (&[f32], Option<crate::frame::GridMeta>) {
    let Some(spec) = spec else {
        return (&[], None);
    };
    let bins = spec.bins as usize;
    let cols = spec.cols as usize;
    let sent_cols = spec.patch.map_or(cols, |(_, patch)| patch as usize);
    let expected = sent_cols.checked_mul(bins).unwrap_or(0);
    let aligned = bins > 0 && spec.values.len() == expected && expected.is_multiple_of(2);
    let send = spec.has_payload && aligned;
    let values: &[f32] = if send { &spec.values } else { &[] };
    let patch = spec.patch.filter(|_| send);
    let grid = crate::frame::GridMeta {
        k0: spec.k0,
        dt: spec.dt,
        cols: cols as u32,
        bins: spec.bins,
        f_min: spec.f_min,
        f_max: spec.f_max,
        f_nyq: (spec.f_nyq > spec.f_max + 1e-9).then_some(spec.f_nyq),
        db_min: spec.db_min,
        db_max: spec.db_max,
        has_payload: send,
        patch_k0: patch.map(|(k0, _)| k0),
        patch_cols: patch.map(|(_, cols)| cols),
        freq_ticks: spec.freq_ticks.clone(),
    };
    (values, Some(grid))
}

/// Polyline samples over `window`. A clock-tear seam stays joined (see
/// [`qn_core::STITCH_TOLERANCE_SAMPLES`]); a real gap or a non-finite
/// sample becomes one `NaN` value, where the shaders and the canvas fallback
/// lift the pen instead of drawing a straight line across the gap.
fn polyline_points(buf: &TraceBuffer, window: TimeView) -> Vec<(f64, f32)> {
    let mut out = Vec::new();
    for run in crate::pyramid::stitched_runs(buf, window.t0, window.t1) {
        push_pen_up(&mut out, run.start());
        for piece in &run.pieces {
            for (i, &v) in piece.data.iter().enumerate() {
                let t = piece.time_at(i);
                if v.is_finite() {
                    out.push((t, v));
                } else {
                    push_pen_up(&mut out, t);
                }
            }
        }
    }
    out
}

/// Appends a pen-up point (`NaN` value) between the last point and `t`,
/// unless the line is empty or already up. Placing it strictly between the
/// two keeps it out of the column that `t` starts.
fn push_pen_up(out: &mut Vec<(f64, f32)>, t: f64) {
    if let Some(&(last, v)) = out.last()
        && v.is_finite()
    {
        out.push((0.5 * (last + t), f32::NAN));
    }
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

/// The columns `[pk0, pk1)` and the time drawn around a view whose columns
/// are `[vk0, vk1)`: one extra screen on each side, except right of a live
/// view. That side is the future, where the page only scrolls into the time
/// that passes before the next frame, so it gets [`live_right_margin_s`].
fn padding(
    window: TimeWindow,
    view: TimeView,
    dt: f64,
    vk0: i64,
    vk1: i64,
) -> (TimeView, i64, i64) {
    let n = (vk1 - vk0).max(1);
    let pk0 = vk0.saturating_sub(n);
    let mut pad = pad_time(view);
    let right = match window {
        TimeWindow::Live { .. } => {
            let margin = live_right_margin_s(view.span());
            pad.t1 = view.t1 + margin;
            let cols = (margin / dt).ceil();
            if cols.is_finite() && cols >= 1.0 {
                (cols as i64).min(n)
            } else {
                1
            }
        }
        TimeWindow::Fixed { .. } => n,
    };
    (pad, pk0, vk1.saturating_add(right))
}

/// Seconds of columns kept right of a live view's `now`: 5% of the span and
/// at least 2 s, never more than the span. Frames come every tick (200 ms),
/// so the page scrolls far less than this before the next one replaces it.
fn live_right_margin_s(span: f64) -> f64 {
    if !(span.is_finite() && span > 0.0) {
        return LIVE_MARGIN_MIN_S;
    }
    (LIVE_MARGIN_SHARE * span).max(LIVE_MARGIN_MIN_S).min(span)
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
fn row_window(row: &RowSpec, view: TimeView) -> TimeView {
    match row.kind {
        RowKind::Wave | RowKind::Spectra => view,
        RowKind::Spectrogram => {
            let pad = row.effective_spectro_window_s().max(8.0);
            TimeView {
                t0: view.t0 - pad,
                t1: view.t1 + pad,
            }
        }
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
    band: Option<DisplayBand>,
) -> RowDraw {
    let prepared = row.xy.spectra_filtered(buf, view, samples_changed, band);
    xy_row(&row.nslc, prepared, view)
}

fn draw_particle(
    row: &mut RowCache,
    names: &[Nslc; 3],
    bufs: &[Option<&TraceBuffer>; 3],
    view: TimeView,
    samples_changed: bool,
    band: Option<DisplayBand>,
) -> RowDraw {
    let prepared = row
        .xy
        .particle_filtered(names, bufs, view, samples_changed, band);
    xy_row(&row.nslc, prepared, view)
}

/// `view` is what the row reads: spectra use all of it, particle motion its
/// newest part.
fn xy_row(nslc: &Nslc, prepared: crate::xy::XyPrepared, view: TimeView) -> RowDraw {
    RowDraw {
        nslc: nslc.clone(),
        mode: DrawMode::Xy,
        dt: 0.0,
        k0: 0,
        lo_hi: Arc::default(),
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
        deps: (view.t0, view.t1),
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
    const HP1: WaveFilter = WaveFilter::highpass(1.0);
    const BP1_10: WaveFilter = WaveFilter::bandpass(1.0, 10.0);

    /// The display filter before it took corners: the 1 Hz high-pass and the
    /// 1–10 Hz band-pass presets, Butterworth order 4 from a steady state.
    fn preset_points(
        buf: &qn_core::TraceBuffer,
        t0: f64,
        t1: f64,
        band: qn_dsp::butter::Band,
    ) -> Vec<(f64, f64)> {
        let mut out = Vec::new();
        for run in crate::pyramid::line_runs(buf, t0, t1) {
            let mut data: Vec<f64> = run.data.iter().map(|v| f64::from(*v)).collect();
            let mut last = 0.0;
            for sample in &mut data {
                if sample.is_finite() {
                    last = *sample;
                } else {
                    *sample = last;
                }
            }
            if let Ok(sos) = qn_dsp::butter::butter(4, band, run.rate) {
                qn_dsp::filter::sosfilt_steady(&sos, &mut data);
            }
            for (i, v) in data.iter().enumerate() {
                out.push((run.time_at(i), *v));
            }
        }
        out
    }

    #[test]
    fn presets_draw_exactly_as_before() {
        let mut store = ChannelStore::new();
        let rate = 40.0;
        let data: Vec<f32> = (0..40 * 120)
            .map(|i| {
                let t = i as f64 / rate;
                (3.0 + 50.0 * (0.2 * t).sin() + 4.0 * (2.0 * std::f64::consts::PI * 3.0 * t).sin())
                    as f32
            })
            .collect();
        put(&mut store, 0.0, rate, data);
        let buf = store.buffer(&nslc("BHZ")).unwrap();
        for (filter, band) in [
            (HP1, qn_dsp::butter::Band::Highpass(1.0)),
            (BP1_10, qn_dsp::butter::Band::Bandpass(1.0, 10.0)),
        ] {
            let got = filtered_series(buf, 20.0, 80.0, filter);
            let pad = super::pad_time(crate::time_axis::TimeView::new(20.0, 80.0));
            let want = preset_points(buf, pad.t0, pad.t1, band);
            assert_eq!(got.len(), want.len());
            assert!(!got.is_empty());
            for (a, (t, v)) in got.iter().zip(&want) {
                assert_eq!(a.t.to_bits(), t.to_bits());
                assert_eq!(a.v.to_bits(), v.to_bits(), "{filter:?} at {t}");
            }
        }
    }

    #[test]
    fn wave_filter_json_is_kind_tagged_only() {
        for (json, want) in [
            (r#"{"kind":"none"}"#, WaveFilter::None),
            (
                r#"{"kind":"highpass","low_hz":2.0}"#,
                WaveFilter::highpass(2.0),
            ),
            (
                r#"{"kind":"lowpass","high_hz":5.0}"#,
                WaveFilter::lowpass(5.0),
            ),
            (
                r#"{"kind":"bandpass","low_hz":0.5,"high_hz":5.0}"#,
                WaveFilter::bandpass(0.5, 5.0),
            ),
            (
                r#"{"kind":"bandpass","low_hz":1.0,"high_hz":10.0,"order":2,"zero_phase":true}"#,
                WaveFilter::Bandpass {
                    low_hz: 1.0,
                    high_hz: 10.0,
                    order: 2,
                    zero_phase: true,
                },
            ),
        ] {
            let got: WaveFilter = serde_json::from_str(json).unwrap();
            assert_eq!(got, want, "{json}");
        }
        assert_eq!(
            serde_json::to_string(&BP1_10).unwrap(),
            r#"{"kind":"bandpass","low_hz":1.0,"high_hz":10.0}"#
        );
        assert_eq!(
            serde_json::to_string(&WaveFilter::Highpass {
                low_hz: 0.5,
                order: 6,
                zero_phase: true,
            })
            .unwrap(),
            r#"{"kind":"highpass","low_hz":0.5,"order":6,"zero_phase":true}"#
        );
        assert_eq!(
            serde_json::to_string(&WaveFilter::None).unwrap(),
            r#"{"kind":"none"}"#
        );
        for bare in [r#""none""#, r#""highpass""#, r#""bandpass""#, r#""notch""#] {
            assert!(serde_json::from_str::<WaveFilter>(bare).is_err(), "{bare}");
        }
        assert!(serde_json::from_str::<WaveFilter>(r#"{"kind":"highpass"}"#).is_err());
    }

    #[test]
    fn corners_are_checked_against_the_channel_rate() {
        use qn_dsp::butter::Band;
        assert_eq!(WaveFilter::None.band(40.0), Ok(None));
        assert_eq!(HP1.band(40.0), Ok(Some(Band::Highpass(1.0))));
        assert_eq!(
            WaveFilter::lowpass(5.0).band(40.0),
            Ok(Some(Band::Lowpass(5.0)))
        );
        assert_eq!(BP1_10.band(40.0), Ok(Some(Band::Bandpass(1.0, 10.0))));
        assert_eq!(
            BP1_10.band(20.0),
            Ok(Some(Band::Highpass(1.0))),
            "1–10 Hz at 20 Hz (Nyquist 10 Hz) degrades cleanly to 1 Hz high-pass"
        );
        assert_eq!(
            WaveFilter::lowpass(10.0).band(20.0),
            Ok(None),
            "low-pass at Nyquist passes full band"
        );
        assert!(
            WaveFilter::bandpass(12.0, 18.0).band(20.0).is_err(),
            "low corner above Nyquist is still invalid"
        );
        assert!(WaveFilter::highpass(0.0).band(40.0).is_err());
        assert!(WaveFilter::highpass(-1.0).band(40.0).is_err());
        assert!(WaveFilter::lowpass(f64::NAN).band(40.0).is_err());
        assert!(WaveFilter::bandpass(5.0, 2.0).band(40.0).is_err());
        assert!(WaveFilter::bandpass(2.0, 2.0).band(40.0).is_err());
        assert!(WaveFilter::highpass(25.0).band(40.0).is_err());
        assert!(
            WaveFilter::Highpass {
                low_hz: 1.0,
                order: 0,
                zero_phase: false,
            }
            .band(40.0)
            .is_err()
        );
        assert!(
            WaveFilter::Highpass {
                low_hz: 1.0,
                order: 20,
                zero_phase: false,
            }
            .band(40.0)
            .is_ok()
        );
        assert!(
            WaveFilter::Highpass {
                low_hz: 1.0,
                order: 21,
                zero_phase: false,
            }
            .band(40.0)
            .is_err()
        );
        assert_eq!(BP1_10.label(), "band-pass 1–10 Hz");
        // Live window forces zero_phase = false, static fixed window keeps zero_phase = true.
        let zp = WaveFilter::Bandpass {
            low_hz: 1.0,
            high_hz: 10.0,
            order: 2,
            zero_phase: true,
        };
        assert!(!zp.display_band(40.0, false).unwrap().unwrap().zero_phase);
        assert!(zp.display_band(40.0, true).unwrap().unwrap().zero_phase);
        assert_eq!(zp.display_band(40.0, true).unwrap().unwrap().order, 2);
    }

    #[test]
    fn an_invalid_filter_draws_raw_and_is_reported_once() {
        let mut store = ChannelStore::new();
        let rate = 40.0;
        let data: Vec<f32> = (0..40 * 60)
            .map(|i| (5.0 + (i as f64 * 0.37).sin()) as f32)
            .collect();
        put(&mut store, 0.0, rate, data);
        let window = TimeWindow::Fixed { t0: 10.0, t1: 40.0 };
        let mut plain = Viewports::default();
        plain.set(one_row(window, 200.0));
        let raw = plain.draw(&store, 10_000.0);
        for bad in [
            WaveFilter::highpass(-1.0),
            WaveFilter::lowpass(f64::NAN),
            WaveFilter::bandpass(5.0, 2.0),
            WaveFilter::highpass(30.0),
        ] {
            let mut ports = Viewports::default();
            let mut spec = one_row(window, 200.0);
            spec.display.filter = bad;
            ports.set(spec.clone());
            let first = ports.draw(&store, 10_000.0);
            let _second = ports.draw(&store, 10_000.0);
            assert_eq!(first[0].rows[0].mode, raw[0].rows[0].mode);
            assert_eq!(first[0].rows[0].lo_hi.len(), raw[0].rows[0].lo_hi.len());
            for (a, b) in first[0].rows[0]
                .lo_hi
                .iter()
                .zip(raw[0].rows[0].lo_hi.iter())
            {
                assert_eq!(a.0, b.0);
                assert!(eq_sample(a.1, b.1) && eq_sample(a.2, b.2), "{bad:?}");
            }
            let problems = ports.take_problems();
            assert_eq!(problems.len(), 1, "{bad:?}: {problems:?}");
            assert!(problems[0].contains("TW.NACB..BHZ"), "{}", problems[0]);
            assert!(ports.take_problems().is_empty());
            // A new filter may be reported again.
            spec.display.filter = WaveFilter::highpass(50.0);
            ports.set(spec);
            ports.draw(&store, 10_000.0);
            assert_eq!(ports.take_problems().len(), 1);
        }
        let mut good = Viewports::default();
        let mut spec = one_row(window, 200.0);
        spec.display.filter = HP1;
        good.set(spec);
        good.draw(&store, 10_000.0);
        assert!(good.take_problems().is_empty());
    }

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
                    spectro_window_s: None,
                },
                RowSpec {
                    nslc: nslc("BHN"),
                    kind: RowKind::Wave,
                    spectro_window_s: None,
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
            r#"{"id":"main","rows":[],"window":{"kind":"live","span_s":60.0},"px_width":100.0,"display":{"utc_offset_secs":0,"filter":{"kind":"bandpass","low_hz":1.0,"high_hz":10.0}}}"#,
        )
        .expect("filter json");
        assert_eq!(filtered.display.filter, WaveFilter::bandpass(1.0, 10.0));
        let spectro: ViewportSpec = serde_json::from_str(
            r#"{"id":"main","rows":[{"nslc":{"net":"TW","sta":"NACB","loc":"","cha":"BHZ"},"kind":"spectrogram","spectro_window_s":4.0}],"window":{"kind":"live","span_s":60.0},"px_width":100.0,"display":{"utc_offset_secs":0}}"#,
        )
        .expect("spectrogram json");
        assert_eq!(spectro.rows[0].kind, RowKind::Spectrogram);
        assert_eq!(spectro.rows[0].spectro_window_s, Some(4.0));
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

        spec.display.filter = HP1;
        ports.set(spec.clone());
        let highpass = ports.draw(&store, 10_000.0);
        assert!(finite_near(&highpass[0].rows[0], 0.0));

        spec.display.filter = BP1_10;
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
            spectro_window_s: None,
        });
        let geom = super::DrawGeom {
            grid: crate::pyramid::ColumnGrid::new(dt),
            dt,
            view,
            pad: super::pad_time(view),
            now: 10_000.0,
            vk0: k0,
            vk1: k1,
            pk0: k0,
            pk1: k1,
        };
        let band = filter
            .display_band(buf.rate().unwrap_or(f64::NAN), true)
            .unwrap()
            .unwrap();
        super::draw_filtered(&mut row, buf, &geom, band)
    }

    fn filtered_series(
        buf: &qn_core::TraceBuffer,
        t0: f64,
        t1: f64,
        filter: WaveFilter,
    ) -> Vec<super::SamplePoint> {
        let view = crate::time_axis::TimeView::new(t0, t1);
        let pad = super::pad_time(view);
        let band = filter
            .display_band(buf.rate().unwrap_or(f64::NAN), true)
            .unwrap()
            .unwrap();
        let start = pad.t0 - super::filter_settle_s(band.band);
        super::filtered_points(buf, start, pad.t0, pad.t1, band)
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
        let filter = HP1;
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

    /// A row that keeps its unchanged columns draws what a viewport that has
    /// drawn nothing yet draws, but for the rounding `unchanged_columns`
    /// states: through packets that append, fill, leave gaps, tear the clock
    /// or miss samples, a store that drops the oldest or replaces them all, a
    /// constant channel, and a window that slides, live or fixed, at small
    /// and at present-day times. Most packets cost only their own columns; a
    /// zero-phase filter keeps none.
    #[test]
    fn kept_filtered_columns_match_a_full_pass_to_rounding() {
        let mut rng = Rng(0x51de_f11e);
        let (mut draws, mut short) = (0usize, 0usize);
        // On the ladder of spacings no sample of these falls on a column's
        // edge, where the rounding of its time would choose its column.
        for round in 0..84 {
            let rate = [20.0, 50.0, 100.0][round % 3];
            let span = [60.0, 150.0, 400.0][round / 7 % 3];
            let (filter, fixed) = [
                (HP1, false),
                (BP1_10, false),
                (WaveFilter::highpass(0.05), false),
                (WaveFilter::lowpass(2.0), false),
                (WaveFilter::bandpass(0.05, 0.35), false),
                (HP1, true),
                (BP1_10_ZERO_PHASE, true),
            ][round % 7];
            let zero_phase = filter == BP1_10_ZERO_PHASE;
            let mut end = [10_000.0, 1.7e9 + 1e5 * rng.f()][round % 2];
            let offset = (rng.f() - 0.5) * 2e5;
            let swing = if round % 5 == 0 { 0.0 } else { 900.0 };
            let mut store = ChannelStore::new();
            let insert = |store: &mut ChannelStore, at: f64, data: Vec<f32>| {
                store.insert_live(qn_core::Trace::new(nslc("BHZ"), at, rate, data), at);
            };
            let mut kept = Viewports::default();
            let mut missing: Vec<(f64, usize)> = Vec::new();
            for step in 0..80 {
                let n = if step == 0 {
                    (2.2 * span * rate) as usize
                } else {
                    (rate * (0.5 + 4.0 * rng.f())) as usize
                };
                let mut start = end;
                match (rng.f() * 14.0) as usize {
                    // Packets lost for now, a clock tear, or a real gap.
                    0 if step > 0 => {
                        missing.push((end, n));
                        end += n as f64 / rate;
                        start = end;
                    }
                    1 => start += 0.45 / rate,
                    2 => start += 5.0 * rng.f(),
                    // A lost packet comes after all.
                    3 if !missing.is_empty() => {
                        let i = (rng.f() * missing.len() as f64) as usize;
                        let (at, n) = missing.swap_remove(i);
                        let late = (0..n).map(|_| (offset + swing * rng.f()) as f32).collect();
                        insert(&mut store, at, late);
                    }
                    // Other samples at the same times, in as many pieces or not.
                    4 if step > 0 => {
                        let old = store.buffer(&nslc("BHZ")).unwrap().segments().to_vec();
                        if rng.f() < 0.5 {
                            store.clear();
                        } else {
                            store.remove(&nslc("BHZ"));
                        }
                        let pieces = 1 + (rng.f() * 2.0) as usize;
                        for seg in old {
                            let len = seg.len().div_ceil(pieces);
                            for i in (0..seg.len()).step_by(len) {
                                let n = len.min(seg.len() - i);
                                let other = (0..n).map(|_| (offset - swing * rng.f()) as f32);
                                insert(&mut store, seg.time_at(i), other.collect());
                            }
                        }
                    }
                    5 => {
                        let shown = kept.visible_windows(end);
                        store.set_visible(shown);
                        store.evict(store.stored_bytes() * 9 / 10, end);
                    }
                    // Dropped, and filled with other samples before a draw.
                    6 if step > 0 => {
                        let old = store.buffer(&nslc("BHZ")).unwrap().segments().to_vec();
                        store.set_visible(Vec::new());
                        store.evict(store.stored_bytes() / 4, end);
                        for seg in old {
                            let other = seg.data.iter().map(|_| (offset - swing * rng.f()) as f32);
                            insert(&mut store, seg.start, other.collect());
                        }
                    }
                    _ => {}
                }
                // In the history, longer than any filter's memory.
                let (chance, missing_len) = if step == 0 { (0.5, n / 2) } else { (0.1, 7) };
                let hole = (rng.f() < chance).then(|| (rng.f() * n as f64) as usize);
                // Each packet at a height of its own, so a line drawn from
                // the one before shows in the column it reaches.
                let level = offset + 9.0 * swing * rng.f();
                let data = (0..n)
                    .map(|i| match hole {
                        Some(from) if (from..from + missing_len).contains(&i) => f32::NAN,
                        _ => (level + swing * rng.f()) as f32,
                    })
                    .collect();
                insert(&mut store, start, data);
                end = start + n as f64 / rate;

                let now = end + 1.0 + 2.0 * rng.f();
                let window = if fixed {
                    TimeWindow::Fixed {
                        t0: now - span,
                        t1: now,
                    }
                } else {
                    TimeWindow::Live { span_s: span }
                };
                let mut spec = one_row(window, 460.0);
                spec.display.filter = filter;
                let mut fresh = Viewports::default();
                assert!(kept.set(spec.clone()) && fresh.set(spec));
                let got = kept.draw(&store, now).remove(0);
                let want = fresh.draw(&store, now).remove(0);
                assert_eq!((got.view, got.dt), (want.view, want.dt));
                let (got, want) = (&got.rows[0], &want.rows[0]);
                assert_eq!(got.mode, DrawMode::Columns);
                assert_eq!((got.k0, got.lo_hi.len()), (want.k0, want.lo_hi.len()));
                assert_eq!(want.recomputed, want.lo_hi.len());
                if zero_phase {
                    assert_eq!(got.recomputed, want.recomputed);
                } else {
                    draws += 1;
                    short += usize::from(got.recomputed * 10 < want.recomputed);
                }

                let buf = store.buffer(&nslc("BHZ")).unwrap();
                let samples = buf.segments().iter().flat_map(|seg| &seg.data);
                let largest = samples
                    .filter(|v| v.is_finite())
                    .fold(0.0f32, |a, v| a.max(v.abs()));
                let first_shown = ((now - span) / want.dt).floor() as i64;
                let shown = |c: &&(i64, f32, f32)| c.0 >= first_shown;
                let want_shown = want.lo_hi.iter().filter(shown);
                for (g, w) in got.lo_hi.iter().filter(shown).zip(want_shown) {
                    assert_eq!(g.0, w.0);
                    let same = |g: f32, w: f32| {
                        let rounding = f32::EPSILON * w.abs() + 1e-9 * largest;
                        (g.is_nan() && w.is_nan()) || (g - w).abs() <= rounding
                    };
                    assert!(
                        same(g.1, w.1) && same(g.2, w.2),
                        "round {round} step {step}: {g:?} for {w:?}, samples to {largest}"
                    );
                }
            }
        }
        assert!(
            short * 10 > draws * 3,
            "{short} of {draws} draws were short"
        );
    }

    /// The line from the last sample before a gap to a column after it, where
    /// the columns are longer than the filter's memory.
    #[test]
    fn a_column_after_a_gap_is_reached_from_the_sample_before_it() {
        let window = TimeWindow::Fixed {
            t0: 1_000.0,
            t1: 1_400.0,
        };
        let mut spec = one_row(window, 60.0);
        spec.display.filter = WaveFilter::lowpass(9.0);
        let mut store = ChannelStore::new();
        put(&mut store, 700.0, 50.0, vec![100.0; 400 * 50]);
        let mut kept = Viewports::default();
        assert!(kept.set(spec.clone()));
        let dt = kept.draw(&store, 1_100.0)[0].dt;
        let edge = (1_200.0 / dt).ceil() * dt;
        put(
            &mut store,
            1_100.0,
            50.0,
            vec![100.0; ((edge - 2.5 - 1_100.0) * 50.0) as usize],
        );
        kept.draw(&store, edge);
        put(&mut store, edge + 3.5, 50.0, vec![5.0; 100]);
        let mut fresh = Viewports::default();
        assert!(fresh.set(spec));
        let got = &kept.draw(&store, edge + 6.0)[0].rows[0];
        let want = &fresh.draw(&store, edge + 6.0)[0].rows[0];
        assert!(got.recomputed < want.recomputed);
        let (lo, hi) = want
            .lo_hi
            .iter()
            .find(|c| c.0 as f64 * dt >= edge - 0.5 * dt)
            .map(|c| (c.1, c.2))
            .unwrap();
        assert!(lo < 10.0 && hi > 99.0, "{lo} {hi}");
        for (g, w) in got.lo_hi.iter().zip(want.lo_hi.iter()) {
            let near = |g: f32, w: f32| (g.is_nan() && w.is_nan()) || (g - w).abs() < 1e-4;
            assert!(near(g.1, w.1) && near(g.2, w.2), "{g:?} for {w:?}");
        }
    }

    /// A channel that went from 20 to 100 Hz, with the filter's corner close
    /// to the Nyquist frequency of the slower part, where the filter remembers
    /// for longer than in the faster one. A late packet in the slower part
    /// leaves nothing of an unsettled start.
    #[test]
    fn a_late_packet_before_a_change_of_rate_starts_the_filter_early_enough() {
        let sine = |t0: f64, rate: f64, n: usize| -> Vec<f32> {
            let sample = |i| 1_000.0 * (std::f64::consts::TAU * 9.9 * (t0 + i as f64 / rate)).sin();
            (0..n).map(|i| sample(i) as f32).collect()
        };
        let window = TimeWindow::Fixed {
            t0: 1_300.0,
            t1: 1_500.0,
        };
        let mut spec = one_row(window, 460.0);
        spec.display.filter = WaveFilter::highpass(9.6);
        let mut store = ChannelStore::new();
        put(&mut store, 1_000.0, 20.0, sine(1_000.0, 20.0, 420 * 20));
        put(&mut store, 1_430.0, 100.0, sine(1_430.0, 100.0, 7_000));
        let mut kept = Viewports::default();
        assert!(kept.set(spec.clone()));
        // Columns are kept from the draw after the first change on.
        kept.draw(&store, 1_500.0);
        put(&mut store, 1_500.0, 100.0, sine(1_500.0, 100.0, 100));
        kept.draw(&store, 1_500.5);
        put(&mut store, 1_420.0, 20.0, sine(1_420.0, 20.0, 200));
        let mut fresh = Viewports::default();
        assert!(fresh.set(spec));
        let got = &kept.draw(&store, 1_501.0)[0].rows[0];
        let want = &fresh.draw(&store, 1_501.0)[0].rows[0];
        assert!(got.recomputed < want.recomputed, "{}", got.recomputed);
        assert_eq!(got.lo_hi.len(), want.lo_hi.len());
        for (g, w) in got.lo_hi.iter().zip(want.lo_hi.iter()) {
            let near = |g: f32, w: f32| (g.is_nan() && w.is_nan()) || (g - w).abs() < 1e-3;
            assert!(near(g.1, w.1) && near(g.2, w.2), "{g:?} for {w:?}");
        }
    }

    /// Another file with the same channel over the same times: nothing of the
    /// first one stays on the row, in however many pieces the two came.
    #[test]
    fn a_replaced_channel_is_drawn_like_a_new_one() {
        let wave = |freq: f64, amp: f64| -> Vec<f32> {
            let sample =
                |i| (amp * (std::f64::consts::TAU * freq * f64::from(i) / 50.0).sin()) as f32;
            (0..30_000).map(sample).collect()
        };
        let load = |store: &mut ChannelStore, data: &[f32], pieces: usize| {
            let len = data.len() / pieces;
            for (i, part) in data.chunks(len).enumerate() {
                put(
                    store,
                    1_000.0 + (i * len) as f64 / 50.0,
                    50.0,
                    part.to_vec(),
                );
            }
        };
        let (first, second) = (wave(3.0, 100.0), wave(2.0, 5.0));
        let window = TimeWindow::Fixed {
            t0: 1_200.0,
            t1: 1_400.0,
        };
        for kind in [
            RowKind::Wave,
            RowKind::Spectrogram,
            RowKind::Spectra,
            RowKind::ParticleMotion,
        ] {
            for filter in [WaveFilter::None, BP1_10, BP1_10_ZERO_PHASE] {
                for (before, after) in [(1, 1), (1, 2), (2, 1), (2, 2)] {
                    for clear in [true, false] {
                        let mut spec = one_row(window, 900.0);
                        spec.rows[0].kind = kind;
                        spec.display.filter = filter;
                        let what = format!("{kind:?} {filter:?} {before} then {after} pieces");
                        let mut store = ChannelStore::new();
                        load(&mut store, &first, before);
                        let mut kept = Viewports::default();
                        assert!(kept.set(spec.clone()));
                        let old = kept.poll_frames(&store, 10_000.0, &no_overlay());
                        assert_eq!(old.len(), 1, "{what}");

                        if clear {
                            store.clear();
                        } else {
                            store.remove(&nslc("BHZ"));
                        }
                        load(&mut store, &second, after);
                        let got = kept.poll_frames(&store, 10_001.0, &no_overlay());
                        let mut fresh = Viewports::default();
                        assert!(fresh.set(spec));
                        let want = fresh.poll_frames(&store, 10_001.0, &no_overlay());
                        assert_eq!((got.len(), want.len()), (1, 1), "{what}");
                        let (_, got) = crate::frame::decode_frame(&got[0]).unwrap();
                        let (_, want) = crate::frame::decode_frame(&want[0]).unwrap();
                        let same = got.len() == want.len()
                            && got.iter().zip(&want).all(|(a, b)| eq_sample(*a, *b));
                        assert!(same, "{what}");
                    }
                }
            }
        }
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
        let filter = HP1;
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
        let filter = HP1;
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

    /// 50 Hz, a 2 Hz sine of `amp`, and the same samples with the second
    /// minute stamped 11 ms late (a clock tear: the samples continue, only the
    /// timestamp jumps).
    fn torn_and_whole_sine(amp: f64) -> (qn_core::TraceBuffer, qn_core::TraceBuffer) {
        let rate = 50.0;
        let s = |i0: usize, n: usize| -> Vec<f32> {
            (i0..i0 + n)
                .map(|i| (amp * (std::f64::consts::TAU * 2.0 * i as f64 / rate).sin()) as f32)
                .collect()
        };
        let mut torn = qn_core::TraceBuffer::new(None);
        torn.insert(qn_core::Trace::new(nslc("BHZ"), 0.0, rate, s(0, 3000)));
        torn.insert(qn_core::Trace::new(
            nslc("BHZ"),
            60.011,
            rate,
            s(3000, 3000),
        ));
        assert_eq!(torn.segments().len(), 2, "the buffer splits at the tear");
        let mut whole = qn_core::TraceBuffer::new(None);
        whole.insert(qn_core::Trace::new(nslc("BHZ"), 0.0, rate, s(0, 6000)));
        (torn, whole)
    }

    #[test]
    fn polylines_lift_the_pen_at_gaps_and_missing_samples_but_not_at_clock_tears() {
        let (torn, _) = torn_and_whole_sine(1000.0);
        let window = crate::time_axis::TimeView::new(59.0, 61.0);
        let pts = super::polyline_points(&torn, window);
        assert!(
            pts.iter().all(|(_, v)| v.is_finite()),
            "a tear stays joined"
        );
        assert!(
            pts.iter().any(|&(t, _)| (t - 60.011).abs() < 1e-9),
            "samples keep their own segment's time"
        );

        let mut gap = qn_core::TraceBuffer::new(None);
        gap.insert(qn_core::Trace::new(nslc("BHZ"), 0.0, 10.0, vec![1.0; 20]));
        gap.insert(qn_core::Trace::new(
            nslc("BHZ"),
            5.0,
            10.0,
            vec![2.0, f32::NAN, f32::NAN, 3.0, 4.0],
        ));
        let pts = super::polyline_points(&gap, crate::time_axis::TimeView::new(0.0, 6.0));
        let ups: Vec<f64> = pts
            .iter()
            .filter(|(_, v)| v.is_nan())
            .map(|&(t, _)| t)
            .collect();
        assert_eq!(ups.len(), 2, "one pen-up per gap: {pts:?}");
        assert!(ups[0] > 1.9 && ups[0] < 5.0, "{}", ups[0]);
        assert!(ups[1] > 5.0 && ups[1] < 5.1, "{}", ups[1]);
        assert_eq!(pts.iter().filter(|(_, v)| v.is_finite()).count(), 23);
        assert!(pts.first().is_some_and(|(_, v)| v.is_finite()));
    }

    #[test]
    fn the_display_filter_runs_through_a_clock_tear() {
        let (torn, whole) = torn_and_whole_sine(1000.0);
        let a = filtered_series(&torn, 55.0, 65.0, HP1);
        let b = filtered_series(&whole, 55.0, 65.0, HP1);
        assert!(a.iter().all(|p| p.v.is_finite()), "no pen-up at a tear");
        // The filter sees the same sample sequence, so the values match one for
        // one; a filter restarted at the seam would ring for seconds after it.
        let mut compared = 0;
        for (p, q) in a.iter().zip(&b) {
            if q.t >= 55.0 && q.t <= 65.0 {
                assert!((p.v - q.v).abs() < 1.0, "t {}: {} vs {}", q.t, p.v, q.v);
                compared += 1;
            }
        }
        assert!(compared >= 500, "{compared}");
        // Envelope columns meet across the seam.
        let dt = 0.1;
        let (k0, k1) = ((55.0 / dt) as i64, (65.0 / dt) as i64);
        let drawn = draw_filtered_row(&torn, dt, 55.0, 65.0, k0, k1, HP1);
        for pair in drawn.lo_hi.windows(2) {
            let ((ka, alo, ahi), (_, blo, bhi)) = (pair[0], pair[1]);
            assert!(alo.is_finite() && blo.is_finite(), "column {ka}");
            assert!(ranges_touch(alo, ahi, blo, bhi), "columns {ka}, {}", ka + 1);
        }
    }

    fn finite_near(row: &RowDraw, value: f32) -> bool {
        let mut saw = false;
        for (_, lo, hi) in row.lo_hi.iter() {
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
                spectro_window_s: None,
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
                spectro_window_s: None,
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
        for (k, lo, hi) in row.lo_hi.iter() {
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
        for (k, lo, hi) in row.lo_hi.iter() {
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
            for (k, lo, hi) in row.lo_hi.iter() {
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

    const BP1_10_ZERO_PHASE: WaveFilter = WaveFilter::Bandpass {
        low_hz: 1.0,
        high_hz: 10.0,
        order: WAVE_FILTER_ORDER,
        zero_phase: true,
    };

    fn no_overlay() -> crate::event::FrameOverlay {
        crate::event::FrameOverlay::default()
    }

    fn noise(seed: u64, n: usize) -> Vec<f32> {
        let mut rng = Rng(seed);
        (0..n).map(|_| (rng.f() * 2.0 - 1.0) as f32).collect()
    }

    /// One fixed wave row over `[0, 50]` (frame columns about `[-51, 101]`)
    /// with 20 Hz samples over `[0, 100)`, after its first frame. Returns the
    /// clock reading for the next poll.
    fn idle_fixed_row(filter: WaveFilter) -> (ChannelStore, Viewports, f64) {
        let mut store = ChannelStore::new();
        put(&mut store, 0.0, 20.0, noise(5, 2_000));
        let mut spec = one_row(TimeWindow::Fixed { t0: 0.0, t1: 50.0 }, 100.0);
        spec.display.filter = filter;
        let mut ports = Viewports::default();
        ports.set(spec);
        let now = 10_000.0;
        assert_eq!(ports.poll_frames(&store, now, &no_overlay()).len(), 1);
        assert!(
            ports
                .poll_frames(&store, now + 0.2, &no_overlay())
                .is_empty(),
            "{filter:?}: idle"
        );
        (store, ports, now + 0.4)
    }

    #[test]
    fn packets_outside_a_fixed_window_send_no_frame() {
        for filter in [WaveFilter::None, BP1_10, BP1_10_ZERO_PHASE] {
            let (mut store, mut ports, mut now) = idle_fixed_row(filter);
            // Live packets keep coming on the row's own channel, long after
            // the window, its margin and the filter's settle time.
            for i in 0..5 {
                let start = 5_000.0 + 2.0 * f64::from(i);
                put(&mut store, start, 20.0, vec![3.0; 40]);
                ports.note_samples(&nslc("BHZ"), start, start + 2.0);
                assert!(
                    ports.poll_frames(&store, now, &no_overlay()).is_empty(),
                    "{filter:?}: packet at {start}"
                );
                now += 0.2;
            }
            // A packet on a channel no row shows.
            store.insert_live(
                qn_core::Trace::new(nslc("BHE"), 20.0, 20.0, vec![1.0; 40]),
                10_000.0,
            );
            ports.note_samples(&nslc("BHE"), 20.0, 22.0);
            assert!(
                ports.poll_frames(&store, now, &no_overlay()).is_empty(),
                "{filter:?}: another channel"
            );
            // Samples the store already holds change nothing and are not noted.
            put(&mut store, 10.0, 20.0, vec![9.0; 40]);
            assert!(
                ports
                    .poll_frames(&store, now + 0.2, &no_overlay())
                    .is_empty(),
                "{filter:?}: a repeated packet"
            );
            // The idle row still answers a real change at once.
            ports.note_event();
            assert_eq!(
                ports.poll_frames(&store, now + 0.4, &no_overlay()).len(),
                1,
                "{filter:?}: picks changed"
            );
        }
    }

    #[test]
    fn samples_inside_a_fixed_window_send_a_frame() {
        for filter in [WaveFilter::None, BP1_10, BP1_10_ZERO_PHASE] {
            // A hole over [20, 30) inside the window [0, 50].
            let mut store = ChannelStore::new();
            put(&mut store, 0.0, 20.0, noise(1, 400));
            put(&mut store, 30.0, 20.0, noise(2, 1_400));
            let mut spec = one_row(TimeWindow::Fixed { t0: 0.0, t1: 50.0 }, 100.0);
            spec.display.filter = filter;
            let mut ports = Viewports::default();
            ports.set(spec);
            let now = 10_000.0;
            let first = ports.poll_frames(&store, now, &no_overlay());
            assert_eq!(first.len(), 1);
            let (meta, _) = crate::frame::decode_frame(&first[0]).unwrap();
            assert!(
                meta.rows[0].coverage.iter().any(|s| s.state != "held"),
                "{filter:?}: the hole shows"
            );
            assert!(
                ports
                    .poll_frames(&store, now + 0.2, &no_overlay())
                    .is_empty()
            );

            // An archive reply fills the hole.
            put(&mut store, 20.0, 20.0, noise(3, 200));
            ports.note_samples(&nslc("BHZ"), 20.0, 30.0);
            let filled = ports.poll_frames(&store, now + 0.4, &no_overlay());
            assert_eq!(filled.len(), 1, "{filter:?}");
            let (meta, samples) = crate::frame::decode_frame(&filled[0]).unwrap();
            assert!(
                meta.rows[0].coverage.iter().all(|s| s.state == "held"),
                "{filter:?}: {:?}",
                meta.rows[0].coverage
            );
            let k = ((25.0 / meta.dt).floor() as i64 - meta.k0) as usize;
            assert!(samples[2 * k].is_finite(), "{filter:?}: column at 25 s");
        }
    }

    #[test]
    fn samples_inside_the_zero_phase_settle_time_send_a_frame() {
        // Samples over [0, 105); the frame's columns end near 101 s.
        let mut store = ChannelStore::new();
        put(&mut store, 0.0, 20.0, noise(8, 2_100));
        let mut spec = one_row(TimeWindow::Fixed { t0: 0.0, t1: 50.0 }, 100.0);
        spec.display.filter = BP1_10_ZERO_PHASE;
        let mut ports = Viewports::default();
        ports.set(spec);
        let now = 10_000.0;
        let first = ports.poll_frames(&store, now, &no_overlay());
        let (meta, before) = crate::frame::decode_frame(&first[0]).unwrap();
        let end = (meta.k0 + meta.rows[0].count as i64) as f64 * meta.dt;
        assert!(end < 104.0, "columns end at {end}");

        // More samples at [105, 108): past every column, but the backward
        // pass of the zero-phase filter now starts from 108 s.
        put(&mut store, 105.0, 20.0, noise(9, 60));
        ports.note_samples(&nslc("BHZ"), 105.0, 108.0);
        let next = ports.poll_frames(&store, now + 0.2, &no_overlay());
        assert_eq!(next.len(), 1, "a change inside the settle time is sent");
        let (meta2, after) = crate::frame::decode_frame(&next[0]).unwrap();
        assert_eq!(meta2.k0, meta.k0);
        assert!(
            before.iter().zip(&after).any(|(a, b)| !eq_sample(*a, *b)),
            "the filtered columns moved"
        );

        // The same packet leaves an unfiltered row alone: it is past its columns.
        let (mut store, mut ports, now) = idle_fixed_row(WaveFilter::None);
        put(&mut store, 110.0, 20.0, noise(9, 60));
        ports.note_samples(&nslc("BHZ"), 110.0, 113.0);
        assert!(ports.poll_frames(&store, now, &no_overlay()).is_empty());
    }

    #[test]
    fn samples_removed_from_a_fixed_frame_send_a_frame() {
        let (mut store, mut ports, now) = idle_fixed_row(WaveFilter::None);
        // Only the view itself is protected, so eviction takes the samples
        // the right margin's columns showed. Nothing is noted for a removal.
        store.set_visible(vec![VisibleWindow {
            viewer: "main".into(),
            nslc: nslc("BHZ"),
            t0: 0.0,
            t1: 50.0,
        }]);
        store.evict(0, now);
        let end = store
            .buffer(&nslc("BHZ"))
            .and_then(TraceBuffer::end)
            .unwrap();
        assert!(end < 51.0, "samples end at {end}");
        let frames = ports.poll_frames(&store, now, &no_overlay());
        assert_eq!(frames.len(), 1);
        let (meta, samples) = crate::frame::decode_frame(&frames[0]).unwrap();
        let k = ((75.0 / meta.dt).floor() as i64 - meta.k0) as usize;
        assert!(
            samples[2 * k].is_nan(),
            "the margin column at 75 s is empty"
        );
        assert!(
            ports
                .poll_frames(&store, now + 0.2, &no_overlay())
                .is_empty()
        );
    }

    #[test]
    fn a_row_with_no_samples_stays_idle_in_a_filtered_fixed_window() {
        let now = 100_000.0;
        let (t0, t1) = (now - 1_800.0, now - 1_200.0);
        let mut store = ChannelStore::new();
        store.set_visible(vec![VisibleWindow {
            viewer: "main".into(),
            nslc: nslc("BHZ"),
            t0,
            t1,
        }]);
        for request in store.next_requests(now, &crate::store::FetchLimits::default()) {
            store.apply_fetch_reply(request.id, Vec::new(), now);
        }
        let buf = store
            .buffer(&nslc("BHZ"))
            .expect("the archive answer made a buffer");
        assert!(buf.segments().is_empty() && buf.rate().is_none());
        for filter in [WaveFilter::None, BP1_10, BP1_10_ZERO_PHASE] {
            let mut spec = one_row(TimeWindow::Fixed { t0, t1 }, 100.0);
            spec.display.filter = filter;
            let mut ports = Viewports::default();
            ports.set(spec);
            assert_eq!(ports.poll_frames(&store, now, &no_overlay()).len(), 1);
            for tick in 1..5 {
                assert!(
                    ports
                        .poll_frames(&store, now + 0.2 * f64::from(tick), &no_overlay())
                        .is_empty(),
                    "{filter:?}: tick {tick}"
                );
            }
        }
    }

    #[test]
    fn an_idle_window_compares_coverage_each_second_or_on_a_packet_for_its_rows() {
        let (store, mut ports, now) = idle_fixed_row(WaveFilter::None);
        let checked = ports.slots[0].coverage_checked.expect("checked when idle");
        let slot = &ports.slots[0];
        let own = [(nslc("BHZ"), 5_000.0, 5_002.0)];
        let other = [(nslc("BHE"), 20.0, 22.0)];
        assert!(!coverage_due(slot, &[], checked + 0.5));
        assert!(!coverage_due(slot, &other, checked + 0.5));
        assert!(coverage_due(slot, &own, checked + 0.5));
        assert!(coverage_due(slot, &[], checked + COVERAGE_RECHECK_S));
        assert!(
            coverage_due(slot, &[], checked - 10.0),
            "the clock went back"
        );
        assert!(ports.poll_frames(&store, now, &no_overlay()).is_empty());
    }

    #[test]
    fn a_coverage_change_inside_a_fixed_window_sends_a_frame() {
        let now = 100_000.0;
        let (t0, t1) = (now - 700.0, now - 100.0);
        let mut store = ChannelStore::new();
        // A live channel: samples arrived after the window, so a recent empty
        // there is the archive lag.
        store.insert_live(
            qn_core::Trace::new(nslc("BHZ"), t1, 1.0, vec![1.0; 50]),
            now,
        );
        store.set_visible(vec![VisibleWindow {
            viewer: "main".into(),
            nslc: nslc("BHZ"),
            t0,
            t1,
        }]);
        let limits = crate::store::FetchLimits::default();
        let requests = store.next_requests(now, &limits);
        assert!(!requests.is_empty());
        for request in requests {
            store.apply_fetch_reply(request.id, Vec::new(), now);
        }
        let mut ports = Viewports::default();
        ports.set(one_row(TimeWindow::Fixed { t0, t1 }, 100.0));
        let first = ports.poll_frames(&store, now, &no_overlay());
        let (meta, _) = crate::frame::decode_frame(&first[0]).unwrap();
        assert!(
            meta.rows[0].coverage.iter().all(|s| s.state == "loading"),
            "an empty answer this recent may still fill: {:?}",
            meta.rows[0].coverage
        );
        assert!(
            ports
                .poll_frames(&store, now + 1.0, &no_overlay())
                .is_empty()
        );
        // Fifteen minutes on, with no packet and no reply, the same answer
        // is final: the page must stop showing it as loading.
        let later = now + limits.empty_near_secs + 1.0;
        let frames = ports.poll_frames(&store, later, &no_overlay());
        assert_eq!(frames.len(), 1);
        let (meta, _) = crate::frame::decode_frame(&frames[0]).unwrap();
        assert!(
            meta.rows[0].coverage.iter().all(|s| s.state == "empty"),
            "{:?}",
            meta.rows[0].coverage
        );
        assert!(
            ports
                .poll_frames(&store, later + 1.0, &no_overlay())
                .is_empty()
        );
    }

    #[test]
    fn a_live_frame_keeps_a_short_right_margin_and_the_same_columns() {
        let now = 10_000.0;
        let mut store = ChannelStore::new();
        put(&mut store, now - 300.0, 20.0, noise(4, 300 * 20));
        let span = 100.0;
        let mut live = Viewports::default();
        live.set(one_row(TimeWindow::Live { span_s: span }, 200.0));
        let frames = live.poll_frames(&store, now, &no_overlay());
        let (meta, samples) = crate::frame::decode_frame(&frames[0]).unwrap();
        let count = meta.rows[0].count as i64;
        let start = meta.k0 as f64 * meta.dt;
        let end = (meta.k0 + count) as f64 * meta.dt;
        // One screen of history on the left, as before.
        assert!(start <= meta.t0 - span + meta.dt, "starts at {start}");
        // On the right only the margin the page scrolls into before the next frame.
        let margin = live_right_margin_s(span);
        assert!((margin - 5.0).abs() < 1e-9);
        assert!(
            end >= now + margin && end <= now + margin + 2.0 * meta.dt,
            "ends at {end}, now {now}"
        );

        // The same view as a fixed window draws a screen on each side; every
        // column the live frame has is the same, and the ones it left out
        // are empty.
        let mut fixed = Viewports::default();
        fixed.set(one_row(
            TimeWindow::Fixed {
                t0: now - span,
                t1: now,
            },
            200.0,
        ));
        let frames = fixed.poll_frames(&store, now, &no_overlay());
        let (fixed_meta, fixed_samples) = crate::frame::decode_frame(&frames[0]).unwrap();
        assert_eq!(fixed_meta.k0, meta.k0);
        assert_eq!(fixed_meta.dt, meta.dt);
        assert!(fixed_meta.rows[0].count > meta.rows[0].count);
        for (i, value) in fixed_samples.iter().enumerate() {
            match samples.get(i) {
                Some(live) => assert!(eq_sample(*live, *value), "column {}", i / 2),
                None => assert!(value.is_nan(), "column {} is past now", i / 2),
            }
        }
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
                spectro_window_s: None,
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
    fn wave_filter_changes_spectrogram_and_attenuates_stopband() {
        let mut store = ChannelStore::new();
        let rate = 20.0;
        // Mix a strong 0.3 Hz microseism with a 5 Hz signal.
        let data: Vec<f32> = (0..20 * 80)
            .map(|i| {
                let t = i as f64 / rate;
                (50.0 * (2.0 * std::f64::consts::PI * 0.3 * t).sin()
                    + (2.0 * std::f64::consts::PI * 5.0 * t).sin()) as f32
            })
            .collect();
        put(&mut store, 0.0, rate, data);
        let window = TimeWindow::Fixed { t0: 20.0, t1: 50.0 };
        let overlay = crate::event::FrameOverlay::default();
        let mut plain = Viewports::default();
        plain.set(spectro_spec(window));
        let mut filtered = Viewports::default();
        let mut spec = spectro_spec(window);
        spec.display.filter = BP1_10;
        filtered.set(spec);
        let now = 1_000.0;
        let raw = plain.poll_frames(&store, now, &overlay);
        let high = filtered.poll_frames(&store, now, &overlay);
        let (raw_meta, raw_samples) = crate::frame::decode_frame(&raw[0]).unwrap();
        let (high_meta, high_samples) = crate::frame::decode_frame(&high[0]).unwrap();
        assert!(filtered.take_problems().is_empty());
        assert_eq!(raw_samples.len(), high_samples.len());
        let raw_grid = raw_meta.rows[0].grid.as_ref().unwrap();
        let high_grid = high_meta.rows[0].grid.as_ref().unwrap();
        let bins = raw_grid.bins as usize;
        assert_eq!(bins, high_grid.bins as usize);
        assert_eq!(raw_grid.f_min, 0.0);
        assert_eq!(raw_grid.f_max, 10.0);
        assert_eq!(high_grid.f_min, 1.0);
        assert_eq!(high_grid.f_max, 10.0);
        assert_eq!(high_grid.freq_ticks.first().unwrap().f, 1.0);
        assert!(high_grid.freq_ticks.iter().all(|t| t.f >= 1.0));
        // Bin 1 (~0.31 Hz) must be strongly attenuated by 1–10 Hz filter.
        let mid_col = (raw_samples.len() / bins) / 2;
        let low_raw = raw_samples[mid_col * bins + 1];
        let low_filt = high_samples[mid_col * bins + 1];
        assert!(
            low_filt < low_raw - 20.0,
            "low-freq microseism must drop by >20 dB: raw={low_raw}, filt={low_filt}"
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
                    spectro_window_s: None,
                },
                RowSpec {
                    nslc: nslc("BHZ"),
                    kind: RowKind::Wave,
                    spectro_window_s: None,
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
        let (_, pk0, _) = padding(
            TimeWindow::Fixed { t0, t1 },
            TimeView { t0, t1 },
            wave_dt,
            vk0,
            vk1,
        );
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

    /// The grid a page holds for one spectrogram row: a whole payload
    /// replaces it, a patch is written over it.
    #[derive(Default)]
    struct PageGrid {
        layout: Option<(i64, u32, u32, u64)>,
        values: Vec<f32>,
    }

    #[derive(Debug, PartialEq)]
    enum Got {
        Whole,
        Patch(u32),
        Nothing,
    }

    impl PageGrid {
        /// Takes row `row` of `frame` and says what it carried.
        fn take(&mut self, frame: &[u8], row: usize) -> Got {
            let (meta, samples) = crate::frame::decode_frame(frame).unwrap();
            let at: usize = meta.rows[..row].iter().map(|r| r.count * 2).sum();
            let payload = &samples[at..at + meta.rows[row].count * 2];
            let grid = meta.rows[row].grid.as_ref().unwrap();
            if !grid.has_payload {
                assert!(payload.is_empty() && grid.patch().is_none());
                return Got::Nothing;
            }
            let bins = grid.bins as usize;
            let layout = (grid.k0, grid.cols, grid.bins, grid.dt.to_bits());
            match grid.patch() {
                None => {
                    assert_eq!(payload.len(), grid.cols as usize * bins);
                    self.layout = Some(layout);
                    self.values = payload.to_vec();
                    Got::Whole
                }
                Some((k0, cols)) => {
                    assert_eq!(
                        self.layout,
                        Some(layout),
                        "a patch needs the grid it was cut from"
                    );
                    assert!(cols > 0 && cols < grid.cols);
                    assert_eq!(payload.len(), cols as usize * bins);
                    let from = usize::try_from(k0 - grid.k0).unwrap() * bins;
                    self.values[from..from + payload.len()].copy_from_slice(payload);
                    Got::Patch(cols)
                }
            }
        }
    }

    fn same_bits(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
    }

    fn tone(t0: f64, rate: f64, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| {
                let t = t0 + i as f64 / rate;
                (100.0 * (std::f64::consts::TAU * 3.0 * t).sin()) as f32
            })
            .collect()
    }

    /// The grid the engine holds for row 0 of the first viewport.
    fn engine_grid(ports: &Viewports) -> &[f32] {
        ports.slots[0].rows[0].spectro.values()
    }

    /// The R10 measurement: one live spectrogram row on the default 600 s
    /// span, 1 s packets, polled every 0.1 s. A packet rewrites the columns
    /// at the live edge, and the payload carries those columns only. The
    /// page, writing each patch over the grid it holds, and the shell's
    /// whole frame for a page that subscribes later both end on the engine's
    /// grid, bit for bit, after every payload. "Whole" is that stored frame:
    /// what the payload frame was before R10.
    #[test]
    fn a_live_spectrogram_payload_carries_only_the_columns_that_changed() {
        let overlay = crate::event::FrameOverlay::default();
        for (rate, bins) in [(20.0, 64u32), (40.0, 128), (100.0, 256)] {
            let start = 10_000.0;
            let now0 = start + 700.0;
            let mut store = ChannelStore::new();
            put(
                &mut store,
                start,
                rate,
                tone(start, rate, (700.0 * rate) as usize),
            );
            let mut ports = Viewports::default();
            let mut spec = spectro_spec(TimeWindow::Live { span_s: 600.0 });
            spec.px_width = 1600.0;
            ports.set(spec);
            let first = ports.poll_frames(&store, now0, &overlay);
            assert_eq!(first.len(), 1);
            let mut page = PageGrid::default();
            assert_eq!(page.take(&first[0], 0), Got::Whole);
            let mut stored = crate::frame::HeldFrame::default();
            stored.apply(&first[0]);
            let (mut frames, mut payloads, mut patches, mut columns) = (0, 0, 0, 0);
            let (mut sent_bytes, mut whole_bytes, mut other_bytes) = (0, 0, 0);
            for tick in 1..=600 {
                let now = now0 + f64::from(tick) * 0.1;
                if tick % 10 == 0 {
                    let t0 = now - 1.0;
                    put(&mut store, t0, rate, tone(t0, rate, rate as usize));
                    ports.note_samples(&nslc("BHZ"), t0, now);
                }
                for frame in ports.poll_frames(&store, now, &overlay) {
                    frames += 1;
                    stored.apply(&frame);
                    let got = page.take(&frame, 0);
                    if got == Got::Nothing {
                        other_bytes += frame.len();
                        continue;
                    }
                    payloads += 1;
                    if let Got::Patch(cols) = got {
                        patches += 1;
                        columns += cols as usize;
                    }
                    sent_bytes += frame.len();
                    let whole = stored.to_bytes();
                    whole_bytes += whole.len();
                    let engine = engine_grid(&ports);
                    assert!(same_bits(&page.values, engine), "{rate} Hz tick {tick}");
                    let mut later = PageGrid::default();
                    assert_eq!(later.take(&whole, 0), Got::Whole);
                    assert!(same_bits(&later.values, engine), "{rate} Hz tick {tick}");
                }
            }
            let cols = page.values.len() / bins as usize;
            println!(
                "live spectrogram {rate} Hz, {bins} bins, {cols} columns, 60 s: {frames} frames, \
                 {payloads} payloads ({patches} patches of {} columns on average) at {} bytes \
                 each ({} bytes/s), whole grid {} bytes each ({} bytes/s); {} bytes per frame \
                 without a payload",
                columns / patches.max(1),
                sent_bytes / payloads.max(1),
                sent_bytes / 60,
                whole_bytes / payloads.max(1),
                whole_bytes / 60,
                other_bytes / (frames - payloads).max(1),
            );
            // One payload per packet: the 0.5 s pacing never holds a 1 s packet back.
            assert!(
                (55..=61).contains(&payloads),
                "{rate} Hz: {payloads} payloads"
            );
            // Only a scroll past the padding sends the grid whole again.
            assert!(
                patches + 2 >= payloads,
                "{rate} Hz: {patches} of {payloads}"
            );
            assert!(
                sent_bytes * 20 < whole_bytes,
                "{rate} Hz: {sent_bytes} of {whole_bytes}"
            );
        }
    }

    /// Polls once at `now` and takes row 0 of each frame.
    fn take_all(
        ports: &mut Viewports,
        store: &ChannelStore,
        now: f64,
        page: &mut PageGrid,
    ) -> Vec<Got> {
        let overlay = crate::event::FrameOverlay::default();
        ports
            .poll_frames(store, now, &overlay)
            .iter()
            .map(|frame| page.take(frame, 0))
            .collect()
    }

    /// Every reset sends the grid whole: the first payload, a spec change
    /// (what each page sends when it opens, so also a page that subscribes
    /// later), a zoom, a filter, another window length, and a scroll that
    /// moves the cached columns. Between resets a packet sends a patch.
    #[test]
    fn a_reset_always_sends_the_whole_grid() {
        let rate = 20.0;
        let start = 10_000.0;
        let mut now = start + 700.0;
        let mut store = ChannelStore::new();
        put(
            &mut store,
            start,
            rate,
            tone(start, rate, (700.0 * rate) as usize),
        );
        let spec = |span_s: f64, filter: WaveFilter, window_s: Option<f64>| {
            let mut spec = spectro_spec(TimeWindow::Live { span_s });
            spec.px_width = 1600.0;
            spec.display.filter = filter;
            spec.rows[0].spectro_window_s = window_s;
            spec
        };
        let mut ports = Viewports::default();
        let mut page = PageGrid::default();
        let packet = |store: &mut ChannelStore, ports: &mut Viewports, now: f64| {
            let t0 = now - 1.0;
            put(store, t0, rate, tone(t0, rate, rate as usize));
            ports.note_samples(&nslc("BHZ"), t0, now);
        };
        let steps: [(&str, ViewportSpec); 5] = [
            ("first", spec(600.0, WaveFilter::None, None)),
            ("same spec again", spec(600.0, WaveFilter::None, None)),
            ("zoom", spec(300.0, WaveFilter::None, None)),
            ("filter", spec(300.0, WaveFilter::bandpass(1.0, 8.0), None)),
            (
                "window",
                spec(300.0, WaveFilter::bandpass(1.0, 8.0), Some(2.0)),
            ),
        ];
        let mut bins = Vec::new();
        for (what, spec) in steps {
            ports.set(spec);
            // The spec change goes out at once, inside the 0.5 s gap.
            now += 0.05;
            assert_eq!(
                take_all(&mut ports, &store, now, &mut page),
                [Got::Whole],
                "{what}"
            );
            assert!(same_bits(&page.values, engine_grid(&ports)), "{what}");
            bins.push(page.layout.unwrap().2);
            now += 1.0;
            packet(&mut store, &mut ports, now);
            let got = take_all(&mut ports, &store, now, &mut page);
            assert!(matches!(got[..], [Got::Patch(_)]), "{what}: {got:?}");
            assert!(same_bits(&page.values, engine_grid(&ports)), "{what}");
        }
        assert_ne!(bins[3], bins[4], "a shorter window has fewer bins");

        // Live time runs on until the cached columns move: that payload is
        // whole, every one before it on the same columns a patch.
        let k0 = page.layout.unwrap().0;
        let mut moved = false;
        for _ in 0..400 {
            now += 1.0;
            packet(&mut store, &mut ports, now);
            for got in take_all(&mut ports, &store, now, &mut page) {
                let same = page.layout.unwrap().0 == k0;
                match got {
                    Got::Whole => {
                        assert!(!same, "a whole grid with nothing moved");
                        moved = true;
                    }
                    Got::Patch(_) => assert!(same),
                    Got::Nothing => {}
                }
                assert!(same_bits(&page.values, engine_grid(&ports)));
            }
            if moved {
                break;
            }
        }
        assert!(moved, "the live edge never left the padding");
        now += 1.0;
        packet(&mut store, &mut ports, now);
        let got = take_all(&mut ports, &store, now, &mut page);
        assert!(matches!(got[..], [Got::Patch(_)]), "{got:?}");
    }

    /// Packets closer together than the 0.5 s pacing, and a gap filled far
    /// behind the live edge: the patches the page gets, written in order,
    /// still give the engine's grid after every payload.
    #[test]
    fn patches_applied_in_order_give_the_whole_grid() {
        let rate = 40.0;
        let start = 10_000.0;
        let mut now = start + 400.0;
        let mut store = ChannelStore::new();
        let hole = (start + 200.0, start + 230.0);
        put(
            &mut store,
            start,
            rate,
            tone(start, rate, ((hole.0 - start) * rate) as usize),
        );
        put(
            &mut store,
            hole.1,
            rate,
            tone(hole.1, rate, ((now - hole.1) * rate) as usize),
        );
        let mut ports = Viewports::default();
        let mut spec = spectro_spec(TimeWindow::Live { span_s: 600.0 });
        spec.px_width = 1600.0;
        ports.set(spec);
        let mut page = PageGrid::default();
        assert_eq!(take_all(&mut ports, &store, now, &mut page), [Got::Whole]);
        let mut patches = 0;
        let mut deferred = 0;
        for step in 0..40 {
            now += 0.3;
            let t0 = now - 0.3;
            put(&mut store, t0, rate, tone(t0, rate, (0.3 * rate) as usize));
            ports.note_samples(&nslc("BHZ"), t0, now);
            if step == 20 {
                let n = ((hole.1 - hole.0) * rate) as usize;
                put(&mut store, hole.0, rate, tone(hole.0, rate, n));
                ports.note_samples(&nslc("BHZ"), hole.0, hole.1);
            }
            let got = take_all(&mut ports, &store, now, &mut page);
            for item in &got {
                match item {
                    Got::Patch(_) => patches += 1,
                    Got::Nothing => deferred += 1,
                    Got::Whole => panic!("step {step}: nothing moved the grid"),
                }
            }
            if got.iter().any(|item| matches!(item, Got::Patch(_))) {
                assert!(same_bits(&page.values, engine_grid(&ports)), "step {step}");
            }
        }
        assert!(patches >= 15, "{patches} patches");
        assert!(deferred >= 5, "{deferred} frames held their payload back");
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
                spectro_window_s: None,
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
                spectro_window_s: None,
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
                spectro_window_s: None,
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
                    spectro_window_s: None,
                },
                RowSpec {
                    nslc: nslc("BHZ"),
                    kind: RowKind::Spectrogram,
                    spectro_window_s: None,
                },
                RowSpec {
                    nslc: nslc("BHZ"),
                    kind: RowKind::Spectra,
                    spectro_window_s: None,
                },
                RowSpec {
                    nslc: nslc("BHZ"),
                    kind: RowKind::ParticleMotion,
                    spectro_window_s: None,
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
        let (_, pk0, _) = padding(
            TimeWindow::Fixed { t0, t1 },
            TimeView { t0, t1 },
            wave_dt,
            vk0,
            vk1,
        );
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
                spectro_window_s: None,
            },
            RowSpec {
                nslc: nslc("BHZ"),
                kind: RowKind::ParticleMotion,
                spectro_window_s: None,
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
    fn wave_filter_changes_spectra_and_particle_motion() {
        let mut store = ChannelStore::new();
        // Mix a strong 0.25 Hz microseism + 4 Hz wave.
        let sig = |amp: f64| -> Vec<f32> {
            (0..20 * 80)
                .map(|i| {
                    let t = i as f64 / 20.0;
                    (amp * 40.0 * (2.0 * std::f64::consts::PI * 0.25 * t).sin()
                        + amp * (2.0 * std::f64::consts::PI * 4.0 * t).sin())
                        as f32
                })
                .collect()
        };
        put_cha(&mut store, "BHZ", 0.0, 20.0, sig(1.0));
        put_cha(&mut store, "BHN", 0.0, 20.0, sig(0.4));
        put_cha(&mut store, "BHE", 0.0, 20.0, sig(0.8));
        let rows = vec![
            RowSpec {
                nslc: nslc("BHZ"),
                kind: RowKind::Spectra,
                spectro_window_s: None,
            },
            RowSpec {
                nslc: nslc("BHZ"),
                kind: RowKind::ParticleMotion,
                spectro_window_s: None,
            },
        ];
        let window = TimeWindow::Fixed { t0: 25.0, t1: 55.0 };
        let overlay = crate::event::FrameOverlay::default();
        let mut plain = Viewports::default();
        plain.set(xy_spec(rows.clone(), window));
        let mut filtered = Viewports::default();
        let mut spec = xy_spec(rows, window);
        spec.display.filter = HP1;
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
                .any(|(a, b)| (a - b).abs() > 1.0),
            "display filter must update spectra and particle motion"
        );
    }

    #[test]
    fn filtered_multi_row_frame_aligns_columns_to_shared_k0() {
        let mut store = ChannelStore::new();
        let rate = 20.0;
        // Put an identical pulse at t = 250 s on both BHZ and BHN.
        let pulse = |len_s: usize| -> Vec<f32> {
            (0..len_s * 20)
                .map(|i| {
                    let t = i as f64 / rate;
                    if (t - 250.0).abs() < 1.0 {
                        (100.0 * (2.0 * std::f64::consts::PI * 3.0 * t).sin()) as f32
                    } else {
                        0.0
                    }
                })
                .collect()
        };
        put_cha(&mut store, "BHZ", 0.0, rate, pulse(300));
        put_cha(&mut store, "BHN", 0.0, rate, pulse(300));
        let mut ports = Viewports::default();
        ports.set(ViewportSpec {
            id: "main".into(),
            rows: vec![
                RowSpec {
                    nslc: nslc("BHZ"),
                    kind: RowKind::Wave,
                    spectro_window_s: None,
                },
                RowSpec {
                    nslc: nslc("BHN"),
                    kind: RowKind::Wave,
                    spectro_window_s: None,
                },
            ],
            window: TimeWindow::Live { span_s: 120.0 },
            px_width: 240.0,
            display: DisplayOptions {
                utc_offset_secs: 0,
                filter: BP1_10,
                axis_px_width: 240.0,
            },
        });
        let overlay = crate::event::FrameOverlay::default();
        // First draw caches both rows around t = [180, 300].
        let _ = ports.poll_frames(&store, 300.0, &overlay);
        // Advance time by 20 s and append data ONLY to BHN, forcing BHN's
        // FilteredCache to rebuild with a newer pk0 while BHZ hits its old cache.
        put_cha(&mut store, "BHN", 300.0, rate, vec![0.0; 20 * 20]);
        ports.note_samples(&nslc("BHN"), 300.0, 320.0);
        let frames = ports.poll_frames(&store, 320.0, &overlay);
        assert_eq!(frames.len(), 1);
        let (meta, samples) = crate::frame::decode_frame(&frames[0]).unwrap();
        let c0 = meta.rows[0].count;
        let c1 = meta.rows[1].count;
        let row0 = &samples[0..c0 * 2];
        let row1 = &samples[c0 * 2..(c0 + c1) * 2];
        let peak_idx = |slice: &[f32]| -> usize {
            slice
                .as_chunks::<2>()
                .0
                .iter()
                .enumerate()
                .filter(|(_, [lo, hi])| lo.is_finite() && hi.is_finite())
                .max_by(|(_, a), (_, b)| (a[1] - a[0]).total_cmp(&(b[1] - b[0])))
                .map(|(i, _)| i)
                .unwrap()
        };
        let i0 = peak_idx(row0);
        let i1 = peak_idx(row1);
        assert_eq!(
            i0, i1,
            "both rows must place the t=250 s pulse at the exact same column index relative to meta.k0={}",
            meta.k0
        );
    }
}
