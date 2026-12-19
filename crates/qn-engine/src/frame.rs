//! Binary viewport frames.
//!
//! A frame is little-endian and versioned. Layout of version 1:
//!
//! ```text
//! offset  size  field
//! 0       4     magic b"QNFR"
//! 4       2     version (u16, currently 1)
//! 6       2     reserved (u16, zero)
//! 8       4     json_len (u32)
//! 12      json_len   UTF-8 JSON metadata
//!         0–3   zero padding so the payload starts on a 4-byte boundary
//!         …     raw f32 payload, row by row
//! ```
//!
//! JSON fields, in order: `viewport`, `now`, `t0`, `t1`, `dt`, `k0`, `rows`,
//! `ticks`, and, only on a helicorder frame, `helicorder`. Each row has
//! `label`, `rate`, `y_min`, `y_max`, `latency_s`, `mode` (`"columns"`,
//! `"polyline"`, `"spectrogram"`, or `"xy"`), `count`, and `coverage`
//! (`state`, `t0`, `t1`). A row may also carry `picks` (`phase`, `time`,
//! `polarity`, `weight`) and `arrivals` (`phase`, `time`) for that station.
//! Empty lists are omitted so a frame written before those fields still
//! matches. `helicorder`, a row's `grid`, and a row's `xy` are omitted when
//! absent, so a wave frame stays byte-identical to `tests/fixtures/frame_v1.bin`.
//!
//! Frame `dt` and `k0` come from the first wave row (`"columns"` or
//! `"polyline"`). A viewport with no wave row uses that viewport's wave `dt`
//! and `k0 = 0`. A spectrogram, spectra, or particle-motion row carries its
//! own axes and does not set those frame fields.
//!
//! Column `k` of a wave row covers `[k·dt, (k+1)·dt)`. `k0` is the first
//! column in that row's payload. The payload is `count` pairs of `lo, hi`
//! (`f32`). A polyline row instead stores `count` pairs of `(t - t0, value)`
//! as `f32`; `t0` is the viewport start, so the time fits in `f32`.
//!
//! A spectrogram row sets `grid` to `{k0, dt, cols, bins, f_max, db_min,
//! db_max, has_payload, freq_ticks}`. `freq_ticks` is `[{f, label}]`: a 1-2-5
//! ladder of three to five frequencies, none above `f_max`. Column `k0 + i`
//! covers `[(k0+i)·dt, (k0+i+1)·dt)`. Bin `j`, counting from the bottom, is at
//! `(j+1) · f_max / bins`, so the top bin is exactly `f_max` (Nyquist). The
//! payload columns are the row's cached grid, `[k0, k0+cols)`.
//!
//! That payload is present only when `has_payload` is true. It is `cols·bins`
//! `f32` values, column by column, bottom bin first. `count` is then
//! `cols·bins / 2`, so every decoder still slices the row as `count` pairs
//! (`payload_len = count · 2`). When `has_payload` is false, `count` is 0 and
//! the row adds no samples; the previous payload stays in use. `db_min` and
//! `db_max` are the colour scale in dB.
//!
//! A payload may be a patch: the grid also sets `patch_k0` and `patch_cols`,
//! and the payload is only columns `[patch_k0, patch_k0 + patch_cols)`,
//! `patch_cols·bins` values, so `count` is `patch_cols·bins / 2`. Every other
//! column is unchanged since the payload before, which had the same `k0`,
//! `cols`, `bins` and `dt`: the page writes the patch over the grid it holds.
//! A viewport spec change, a new layout, and the first payload of a grid are
//! always whole. [`fill_spectro_patches`] rebuilds the whole grid for a frame
//! that has to stand alone. Both fields are omitted on a whole grid.
//!
//! An `xy` row is a spectra or particle-motion polyline. It sets `xy` to
//! `{kind, x_min, x_max, y_min, y_max, x_log, x_label, y_label, units,
//! missing}` and, when known, `t0`, `t1`, `channels`, `filter`, `welch`,
//! `response`, `peak`, `references` and `event` ([`XyMeta`]). `kind` is
//! `"spectra"` or `"particle"`. `x_label` and `y_label` are message keys
//! that carry the unit. `missing` lists particle-motion components that have
//! no samples. The page lays out its own ticks. The payload is `count` pairs
//! of `(x, y)` as `f32`, the same layout as a polyline. `count` is 0 when
//! the row has nothing to draw.
//!
//! A helicorder wave line the engine already sent unchanged is `kept`: the
//! row has `kept: true` and `count` 0, adds no samples, and the page keeps
//! drawing that row's previous payload. Every other field of the row is sent
//! as usual. A frame keeps a row only when the frame sent just before it for
//! the same viewport had the same line in the same row. [`fill_kept_rows`]
//! puts the payload back, for a frame that has to stand alone (a replay to a
//! page that subscribes later, a recording). `kept` is omitted when false.
//!
//! The TypeScript decoder will use the same `tests/fixtures/frame_v1.bin`.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::store::Coverage;

/// Bytes at the start of every frame.
pub const FRAME_MAGIC: &[u8; 4] = b"QNFR";
/// Layout version described in this module.
pub const FRAME_VERSION: u16 = 1;

/// JSON metadata at the front of a frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameMeta {
    pub viewport: String,
    pub now: f64,
    pub t0: f64,
    pub t1: f64,
    pub dt: f64,
    pub k0: i64,
    pub rows: Vec<RowMeta>,
    pub ticks: Vec<TickMeta>,
    /// Present on helicorder frames. Omitted on wave frames.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helicorder: Option<HelicorderMeta>,
}

/// Layout of a helicorder frame. Times in `lines` are UTC epoch seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HelicorderMeta {
    pub line_s: f64,
    /// Line starts, oldest first, one per row.
    pub lines: Vec<f64>,
    /// Row that contains `now`, when the helicorder follows now.
    pub now_line: Option<usize>,
    /// Seconds from that line's start to `now`.
    pub now_offset_s: Option<f64>,
    /// Half-range shared by every line.
    pub half: f64,
}

/// One row inside [`FrameMeta`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RowMeta {
    pub label: String,
    pub rate: f64,
    #[serde(rename = "y_min")]
    pub y_min: f64,
    #[serde(rename = "y_max")]
    pub y_max: f64,
    pub latency_s: Option<f64>,
    /// `"columns"`, `"polyline"`, `"spectrogram"`, or `"xy"`.
    pub mode: String,
    /// Pairs in this row's payload. A spectrogram row uses `cols * bins / 2`
    /// while `grid.has_payload` is set (`patch_cols * bins / 2` for a patch),
    /// and 0 when the payload is withheld.
    /// An `xy` row uses one pair per point, and 0 when it has nothing to draw.
    pub count: usize,
    pub coverage: Vec<SpanMeta>,
    /// Picks on this row's station. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub picks: Vec<PickMark>,
    /// Theoretical arrivals on this row's station. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arrivals: Vec<ArrivalMark>,
    /// Spectrogram columns. Omitted on wave rows and on older frames.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid: Option<GridMeta>,
    /// Spectra or particle-motion axes. Omitted on wave and spectrogram rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xy: Option<XyMeta>,
    /// A helicorder wave line unchanged since the viewport's previous frame:
    /// `count` is 0 and the previous payload stays in use. Omitted when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub kept: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Axes and labels for one spectra or particle-motion row.
///
/// `kind` is `"spectra"` or `"particle"`. `x_label` and `y_label` are message
/// keys, each naming its unit. `missing` lists NSLCs a particle-motion row
/// needs but has no samples for. The other fields say what the row was drawn
/// from, for the chart's metadata line, and are left out when unknown.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct XyMeta {
    pub kind: String,
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
    pub x_log: bool,
    pub x_label: String,
    pub y_label: String,
    /// `"counts"`, or `"acceleration"` for a spectrum in (m/s²)²/Hz after
    /// the instrument response came off.
    pub units: String,
    #[serde(default)]
    pub missing: Vec<String>,
    /// UTC epoch seconds of the first and of the last sample drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t0: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t1: Option<f64>,
    /// The channels read: the spectrum's own, or particle motion's north and
    /// east (`1` and `2` on a station without `N` and `E`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<String>,
    /// The display filter the samples went through. Omitted when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<crate::viewport::WaveFilter>,
    /// How a spectrum was estimated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub welch: Option<WelchMeta>,
    /// A spectrum's instrument response: `"removed"`, or why the spectrum
    /// stays in counts: `"missing"` (no epoch for the channel),
    /// `"out_of_range"` (none in force at the window), `"unsupported"` (the
    /// epoch does not turn counts into ground motion).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<String>,
    /// A spectrum's highest point, `[x, y]` in the row's axes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak: Option<[f64; 2]>,
    /// Reference curves in the row's axes: Peterson's NLNM and NHNM on a
    /// spectrum in acceleration.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<XyCurve>,
    /// The current event seen from a particle-motion row's station.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<XyEvent>,
}

/// A Welch estimate: Hann windows of `segment_s` seconds overlapping by
/// `overlap` (a fraction), `segments` of them averaged.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WelchMeta {
    pub segment_s: f64,
    pub overlap: f64,
    pub segments: usize,
}

/// A named reference curve: `[x, y]` points, joined by straight lines on
/// the row's axes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct XyCurve {
    pub name: String,
    pub points: Vec<[f64; 2]>,
}

/// Where the current event's epicentre lies from a station: the back
/// azimuth, degrees clockwise from north, and the epicentral distance, km.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct XyEvent {
    pub back_azimuth_deg: f64,
    pub distance_km: f64,
}

/// One frequency tick on a spectrogram row. `f` is hertz and never above `f_max`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FreqTick {
    pub f: f64,
    pub label: String,
}

fn is_zero_f64(value: &f64) -> bool {
    *value == 0.0
}

/// Cached spectrogram geometry for one row.
///
/// When `has_payload` is set, the row's samples are `cols * bins` `f32` values,
/// column by column, lowest frequency first, or `patch_cols * bins` for a
/// patch. `count` is half of that length.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GridMeta {
    pub k0: i64,
    pub dt: f64,
    pub cols: u32,
    pub bins: u32,
    /// Lowest displayed frequency in Hz (`0` when unfiltered).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub f_min: f64,
    /// Highest displayed frequency in Hz (Nyquist when unfiltered).
    pub f_max: f64,
    /// Full Nyquist frequency of the underlying `bins` texture when `f_max` is
    /// clipped below Nyquist by a low-pass / band-pass filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub f_nyq: Option<f64>,
    pub db_min: f32,
    pub db_max: f32,
    pub has_payload: bool,
    /// First column of a patch payload. Omitted on a whole grid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_k0: Option<i64>,
    /// Columns in a patch payload. Omitted on a whole grid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_cols: Option<u32>,
    pub freq_ticks: Vec<FreqTick>,
}

impl GridMeta {
    /// Columns `[k0, k0 + cols)` when the payload is a patch.
    pub fn patch(&self) -> Option<(i64, u32)> {
        Some((self.patch_k0?, self.patch_cols?))
    }
}

/// A pick drawn on a row. `time` is UTC epoch seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PickMark {
    pub phase: String,
    pub time: f64,
    pub polarity: String,
    pub weight: u8,
}

/// A predicted arrival drawn on a row. `time` is UTC epoch seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArrivalMark {
    pub phase: String,
    pub time: f64,
}

/// One coverage span inside a row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpanMeta {
    pub state: String,
    pub t0: f64,
    pub t1: f64,
}

/// One time-axis tick inside [`FrameMeta`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TickMeta {
    pub t: f64,
    pub major: bool,
    pub label: Option<String>,
}

/// Why a frame could not be encoded or decoded.
#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    /// Not enough bytes for the header or the declared payload.
    Truncated,
    /// The first four bytes were not [`FRAME_MAGIC`].
    Magic,
    /// [`FRAME_VERSION`] does not match.
    Version(u16),
    /// The JSON metadata was not valid for this version.
    Json,
    /// The `f32` payload does not match the row counts.
    Payload,
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Truncated => f.write_str("frame is truncated"),
            Self::Magic => f.write_str("frame magic is not QNFR"),
            Self::Version(v) => write!(f, "unsupported frame version {v}"),
            Self::Json => f.write_str("frame metadata is not valid json"),
            Self::Payload => f.write_str("frame payload does not match the row counts"),
        }
    }
}

impl std::error::Error for FrameError {}

/// Coverage state names written into the JSON.
pub fn coverage_name(state: Coverage) -> &'static str {
    match state {
        Coverage::Held => "held",
        Coverage::Loading => "loading",
        Coverage::Empty => "empty",
        Coverage::Failed => "failed",
        Coverage::AwaitingLive => "awaiting",
        Coverage::Unknown => "unknown",
    }
}

/// Encode `meta` and the row-major `f32` payload.
pub fn encode_frame(meta: &FrameMeta, samples: &[f32]) -> Result<Vec<u8>, FrameError> {
    if samples.len() != payload_len(meta) {
        return Err(FrameError::Payload);
    }
    let mut out = frame_header(meta, samples.len() * 4)?;
    put_samples(&mut out, samples);
    Ok(out)
}

/// Magic, version, the JSON metadata and its padding, with room for
/// `payload_bytes` more.
fn frame_header(meta: &FrameMeta, payload_bytes: usize) -> Result<Vec<u8>, FrameError> {
    let json = serde_json::to_vec(meta).map_err(|_| FrameError::Json)?;
    let json_len = u32::try_from(json.len()).map_err(|_| FrameError::Json)?;
    let pad = (4 - (json.len() % 4)) % 4;
    let mut out = Vec::with_capacity(12 + json.len() + pad + payload_bytes);
    out.extend_from_slice(FRAME_MAGIC);
    out.extend_from_slice(&FRAME_VERSION.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&json_len.to_le_bytes());
    out.extend_from_slice(&json);
    out.extend(std::iter::repeat_n(0, pad));
    Ok(out)
}

/// Appends the samples as the payload stores them: little-endian `f32`, in one copy.
#[cfg(target_endian = "little")]
fn put_samples(out: &mut Vec<u8>, samples: &[f32]) {
    // SAFETY: an `f32` has no padding and every byte of it is initialised, a
    // `u8` has no alignment requirement and accepts any value, and the slice
    // covers exactly the `size_of_val(samples)` bytes `samples` owns for the
    // same lifetime. On a little-endian target these bytes are what
    // `f32::to_le_bytes` writes for each sample.
    let bytes = unsafe {
        std::slice::from_raw_parts(
            samples.as_ptr().cast::<u8>(),
            std::mem::size_of_val(samples),
        )
    };
    out.extend_from_slice(bytes);
}

/// Appends the samples as the payload stores them: little-endian `f32`.
#[cfg(not(target_endian = "little"))]
fn put_samples(out: &mut Vec<u8>, samples: &[f32]) {
    out.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
}

/// Read only the `viewport` field from a version-1 frame header without
/// decoding the `f32` sample payload.
pub fn frame_viewport_id(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 12 || bytes[0..4] != *FRAME_MAGIC {
        return None;
    }
    if u16::from_le_bytes([bytes[4], bytes[5]]) != FRAME_VERSION {
        return None;
    }
    let json_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let json_end = 12usize.checked_add(json_len)?;
    if bytes.len() < json_end {
        return None;
    }
    #[derive(Deserialize)]
    struct HeaderOnly {
        viewport: String,
    }
    serde_json::from_slice::<HeaderOnly>(&bytes[12..json_end])
        .ok()
        .map(|h| h.viewport)
}

/// Decode a version-1 frame into metadata and the `f32` payload.
pub fn decode_frame(bytes: &[u8]) -> Result<(FrameMeta, Vec<f32>), FrameError> {
    let (meta, payload_at) = read_meta(bytes)?;
    let rest = &bytes[payload_at..];
    if !rest.len().is_multiple_of(4) {
        return Err(FrameError::Payload);
    }
    let mut samples = Vec::with_capacity(rest.len() / 4);
    for chunk in rest.as_chunks::<4>().0 {
        samples.push(f32::from_le_bytes(*chunk));
    }
    if samples.len() != payload_len(&meta) {
        return Err(FrameError::Payload);
    }
    Ok((meta, samples))
}

/// The metadata of a version-1 frame and the offset its payload starts at.
fn read_meta(bytes: &[u8]) -> Result<(FrameMeta, usize), FrameError> {
    if bytes.len() < 12 {
        return Err(FrameError::Truncated);
    }
    if bytes[0..4] != *FRAME_MAGIC {
        return Err(FrameError::Magic);
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != FRAME_VERSION {
        return Err(FrameError::Version(version));
    }
    let json_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let json_end = 12usize.checked_add(json_len).ok_or(FrameError::Truncated)?;
    if bytes.len() < json_end {
        return Err(FrameError::Truncated);
    }
    let meta: FrameMeta =
        serde_json::from_slice(&bytes[12..json_end]).map_err(|_| FrameError::Json)?;
    let pad = (4 - (json_len % 4)) % 4;
    let payload_at = json_end + pad;
    if bytes.len() < payload_at {
        return Err(FrameError::Truncated);
    }
    Ok((meta, payload_at))
}

/// True when the frame's metadata has a kept row: its JSON holds
/// `"kept":true`, which serde writes only for a kept row (inside a string the
/// quotes would be escaped). Cheaper than parsing every frame.
fn keeps_rows(bytes: &[u8]) -> bool {
    const KEPT: &[u8] = br#""kept":true"#;
    meta_json(bytes).is_some_and(|json| contains(json, KEPT))
}

/// `next` with each kept row's payload taken from the same row of
/// `previous`, the whole frame last sent for the same viewport, so the result
/// stands alone: no row is kept and every decoder reads it as a full frame.
///
/// `None` when `next` keeps no rows (it already stands alone), and when
/// `previous` cannot fill them: it is missing or not a frame, belongs to
/// another viewport, has other helicorder lines or another row count, or has
/// a kept row of its own or a row of another mode where `next` keeps one.
pub fn fill_kept_rows(previous: Option<&[u8]>, next: &[u8]) -> Option<Vec<u8>> {
    if !keeps_rows(next) {
        return None;
    }
    let previous = previous?;
    let (mut meta, next_at) = read_meta(next).ok()?;
    let (old, old_at) = read_meta(previous).ok()?;
    let same_lines = match (&meta.helicorder, &old.helicorder) {
        (Some(new), Some(old)) => new.lines == old.lines,
        _ => false,
    };
    if old.viewport != meta.viewport || old.rows.len() != meta.rows.len() || !same_lines {
        return None;
    }
    let mut payload = Vec::new();
    let (mut at_new, mut at_old) = (next_at, old_at);
    for (row, before) in meta.rows.iter_mut().zip(&old.rows) {
        let new_len = row.count.checked_mul(8)?;
        let old_len = before.count.checked_mul(8)?;
        if row.kept {
            if before.kept || before.mode != row.mode {
                return None;
            }
            payload.extend_from_slice(previous.get(at_old..at_old.checked_add(old_len)?)?);
            row.count = before.count;
            row.kept = false;
        } else {
            payload.extend_from_slice(next.get(at_new..at_new.checked_add(new_len)?)?);
        }
        at_new += new_len;
        at_old += old_len;
    }
    if at_new != next.len() || at_old != previous.len() {
        return None;
    }
    let mut out = frame_header(&meta, payload.len()).ok()?;
    out.extend_from_slice(&payload);
    Some(out)
}

/// `next` with each spectrogram grid whole, so the result stands alone: a
/// patch is written over the grid `previous` (the whole frame last sent for
/// the same viewport) holds for that row, and a grid `next` withholds is
/// carried over from `previous` when its layout is the same. A patch that
/// `previous` cannot fill becomes a row without a payload, never a grid with
/// columns missing.
///
/// Rows are matched by label (and, for a label shown twice, by its place
/// among the spectrogram rows with that label). Helicorder frames are left
/// alone.
///
/// `None` when nothing changes: `next` has no patch and no withheld grid
/// that `previous` can fill.
pub fn fill_spectro_patches(previous: Option<&[u8]>, next: &[u8]) -> Option<Vec<u8>> {
    const PATCH: &[u8] = br#""patch_k0":"#;
    const WITHHELD: &[u8] = br#""has_payload":false"#;
    let json = meta_json(next)?;
    let patched = contains(json, PATCH);
    if !patched && !contains(json, WITHHELD) {
        return None;
    }
    let (mut meta, next_at) = read_meta(next).ok()?;
    if meta.helicorder.is_some() {
        return None;
    }
    let old = previous.and_then(|bytes| {
        let (meta, at) = read_meta(bytes).ok()?;
        (meta.helicorder.is_none()).then_some((meta, at, bytes))
    });
    let mut grids: HashMap<(String, usize), (&GridMeta, &[u8])> = HashMap::new();
    if let Some((old, old_at, bytes)) = &old
        && old.viewport == meta.viewport
    {
        let mut at = *old_at;
        let mut seen: HashMap<&str, usize> = HashMap::new();
        for row in &old.rows {
            let len = row.count.checked_mul(8)?;
            let payload = bytes.get(at..at.checked_add(len)?)?;
            at += len;
            let Some(grid) = row.grid.as_ref().filter(|_| row.mode == "spectrogram") else {
                continue;
            };
            let nth = seen.entry(row.label.as_str()).or_default();
            let key = (row.label.clone(), *nth);
            *nth += 1;
            let whole = (grid.cols as usize).checked_mul(grid.bins as usize)?;
            if grid.has_payload && grid.patch().is_none() && row.count * 2 == whole && whole > 0 {
                grids.insert(key, (grid, payload));
            }
        }
    } else if !patched {
        return None;
    }
    let same_layout = |a: &GridMeta, b: &GridMeta| {
        a.k0 == b.k0 && a.cols == b.cols && a.bins == b.bins && a.dt.to_bits() == b.dt.to_bits()
    };
    let mut payload = Vec::with_capacity(next.len() - next_at);
    let mut at = next_at;
    let mut changed = false;
    let mut seen: HashMap<String, usize> = HashMap::new();
    for row in &mut meta.rows {
        let len = row.count.checked_mul(8)?;
        let own = next.get(at..at.checked_add(len)?)?;
        at += len;
        let spectro = row.mode == "spectrogram";
        let Some(grid) = row.grid.as_mut().filter(|_| spectro) else {
            payload.extend_from_slice(own);
            continue;
        };
        let nth = seen.entry(row.label.clone()).or_default();
        let key = (row.label.clone(), *nth);
        *nth += 1;
        let base = grids
            .get(&key)
            .filter(|(old, _)| same_layout(old, grid))
            .map(|(_, bytes)| *bytes);
        let bins = grid.bins as usize;
        match (grid.has_payload, grid.patch()) {
            (true, None) => payload.extend_from_slice(own),
            (true, Some((k0, cols))) => {
                changed = true;
                let start = usize::try_from(k0 - grid.k0).ok();
                let fits = start.is_some_and(|start| {
                    cols > 0
                        && start + cols as usize <= grid.cols as usize
                        && own.len() == cols as usize * bins * 4
                });
                grid.patch_k0 = None;
                grid.patch_cols = None;
                match (base, start) {
                    (Some(base), Some(start)) if fits => {
                        let from = payload.len();
                        payload.extend_from_slice(base);
                        let offset = from + start * bins * 4;
                        payload[offset..offset + own.len()].copy_from_slice(own);
                        row.count = base.len() / 8;
                    }
                    _ => {
                        grid.has_payload = false;
                        row.count = 0;
                    }
                }
            }
            (false, _) => {
                if let Some(base) = base {
                    changed = true;
                    payload.extend_from_slice(base);
                    grid.has_payload = true;
                    row.count = base.len() / 8;
                }
            }
        }
    }
    if !changed || at != next.len() {
        return None;
    }
    let mut out = frame_header(&meta, payload.len()).ok()?;
    out.extend_from_slice(&payload);
    Some(out)
}

/// The JSON metadata of a frame, unparsed.
fn meta_json(bytes: &[u8]) -> Option<&[u8]> {
    let len = u32::from_le_bytes(bytes.get(8..12)?.try_into().ok()?) as usize;
    bytes.get(12..12usize.checked_add(len)?)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn payload_len(meta: &FrameMeta) -> usize {
    meta.rows
        .iter()
        .map(|row| row.count.saturating_mul(2))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canonical() -> (FrameMeta, Vec<f32>) {
        let meta = FrameMeta {
            viewport: "main".into(),
            now: 1_000.0,
            t0: 900.0,
            t1: 1_000.0,
            dt: 1.0,
            k0: 900,
            rows: vec![RowMeta {
                label: "TW.NACB..BHZ".into(),
                rate: 20.0,
                y_min: -2.0,
                y_max: 2.0,
                latency_s: Some(1.5),
                mode: "columns".into(),
                count: 2,
                coverage: vec![SpanMeta {
                    state: "held".into(),
                    t0: 900.0,
                    t1: 1_000.0,
                }],
                picks: Vec::new(),
                arrivals: Vec::new(),
                grid: None,
                xy: None,
                kept: false,
            }],
            ticks: vec![TickMeta {
                t: 960.0,
                major: true,
                label: Some("00:16:00".into()),
            }],
            helicorder: None,
        };
        let samples = vec![1.0, 2.5, -3.0, 4.0];
        (meta, samples)
    }

    #[test]
    fn round_trip_keeps_metadata_and_samples() {
        let (meta, samples) = canonical();
        let bytes = encode_frame(&meta, &samples).unwrap();
        let (back, values) = decode_frame(&bytes).unwrap();
        assert_eq!(back, meta);
        assert_eq!(values, samples);
        assert_eq!(&bytes[0..4], b"QNFR");
        assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), FRAME_VERSION);
    }

    #[test]
    fn golden_frame_matches_the_fixture() {
        let (meta, samples) = canonical();
        let bytes = encode_frame(&meta, &samples).unwrap();
        let stored = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/frame_v1.bin"
        ));
        assert_eq!(bytes.as_slice(), stored.as_slice());
    }

    /// Two helicorder lines of two columns. Row `i` is left out when `kept[i]`.
    fn heli(viewport: &str, lines: [f64; 2], kept: [bool; 2], samples: [[f32; 4]; 2]) -> Vec<u8> {
        let rows = (0..2)
            .map(|i| RowMeta {
                label: format!("{:02}:00", 8 + i),
                rate: 20.0,
                y_min: -2.0,
                y_max: 2.0,
                latency_s: None,
                mode: "columns".into(),
                count: if kept[i] { 0 } else { 2 },
                coverage: vec![SpanMeta {
                    state: "held".into(),
                    t0: 0.0,
                    t1: 300.0,
                }],
                picks: Vec::new(),
                arrivals: Vec::new(),
                grid: None,
                xy: None,
                kept: kept[i],
            })
            .collect();
        let meta = FrameMeta {
            viewport: viewport.into(),
            now: 1_000.0,
            t0: 0.0,
            t1: 300.0,
            dt: 150.0,
            k0: 0,
            rows,
            ticks: Vec::new(),
            helicorder: Some(HelicorderMeta {
                line_s: 300.0,
                lines: lines.to_vec(),
                now_line: Some(1),
                now_offset_s: Some(100.0),
                half: 2.0,
            }),
        };
        let payload: Vec<f32> = (0..2)
            .filter(|i| !kept[*i])
            .flat_map(|i| samples[i])
            .collect();
        encode_frame(&meta, &payload).unwrap()
    }

    const LINES: [f64; 2] = [600.0, 900.0];
    const BEFORE: [[f32; 4]; 2] = [[1.0, 2.0, 3.0, 4.0], [5.0, 6.0, f32::NAN, f32::NAN]];
    const AFTER: [[f32; 4]; 2] = [[1.0, 2.0, 3.0, 4.0], [5.0, 6.0, -7.0, 8.0]];

    #[test]
    fn a_kept_row_has_no_samples_and_fills_from_the_previous_frame() {
        let previous = heli("helicorder", LINES, [false, false], BEFORE);
        let next = heli("helicorder", LINES, [true, false], AFTER);
        let (meta, samples) = decode_frame(&next).unwrap();
        assert!(meta.rows[0].kept && meta.rows[0].count == 0);
        assert!(!meta.rows[1].kept && meta.rows[1].count == 2);
        assert_eq!(samples, AFTER[1]);
        let filled = fill_kept_rows(Some(&previous), &next).expect("filled");
        assert_eq!(filled, heli("helicorder", LINES, [false, false], AFTER));
        // A frame that keeps no row already stands alone.
        assert_eq!(fill_kept_rows(Some(&previous), &previous), None);
        assert_eq!(fill_kept_rows(None, &previous), None);
    }

    #[test]
    fn only_the_same_viewport_on_the_same_lines_fills_a_kept_row() {
        let next = heli("helicorder", LINES, [true, false], AFTER);
        let whole =
            |viewport: &str, lines: [f64; 2], kept: [bool; 2]| heli(viewport, lines, kept, BEFORE);
        assert_eq!(fill_kept_rows(None, &next), None);
        assert_eq!(fill_kept_rows(Some(b"nope"), &next), None);
        let other = whole("helicorder-2", LINES, [false, false]);
        assert_eq!(fill_kept_rows(Some(&other), &next), None);
        let rolled = whole("helicorder", [900.0, 1_200.0], [false, false]);
        assert_eq!(fill_kept_rows(Some(&rolled), &next), None);
        let partial = whole("helicorder", LINES, [true, false]);
        assert_eq!(fill_kept_rows(Some(&partial), &next), None);
        let (mut meta, samples) = canonical();
        meta.viewport = "helicorder".into();
        let wave = encode_frame(&meta, &samples).unwrap();
        assert_eq!(fill_kept_rows(Some(&wave), &next), None);
    }

    #[test]
    fn a_wave_frame_has_no_kept_field_and_a_label_cannot_fake_one() {
        let (mut meta, samples) = canonical();
        let bytes = encode_frame(&meta, &samples).unwrap();
        assert!(!keeps_rows(&bytes));
        assert!(!String::from_utf8_lossy(&bytes).contains("kept"));
        meta.rows[0].label = r#""kept":true"#.into();
        let bytes = encode_frame(&meta, &samples).unwrap();
        assert!(!keeps_rows(&bytes));
        assert_eq!(decode_frame(&bytes).unwrap().0, meta);
        meta.rows[0].kept = true;
        meta.rows[0].count = 0;
        let bytes = encode_frame(&meta, &[]).unwrap();
        assert!(keeps_rows(&bytes));
        assert_eq!(decode_frame(&bytes).unwrap().0, meta);
    }

    #[test]
    fn golden_kept_frame_matches_the_fixture() {
        let bytes = heli("helicorder", LINES, [true, false], AFTER);
        let stored = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/frame_v1_kept.bin"
        ));
        assert_eq!(bytes.as_slice(), stored.as_slice());
    }

    /// What a test spectrogram row sends.
    enum Sent<'a> {
        Withheld,
        Whole(&'a [f32]),
        /// `(first column, columns, values)`.
        Patch(i64, u32, &'a [f32]),
    }

    /// The canonical wave row on `viewport`, then a spectrogram row of four
    /// columns of two bins from column `k0`, on the same label.
    fn spectro(viewport: &str, k0: i64, sent: Sent<'_>) -> Vec<u8> {
        let (mut meta, mut samples) = canonical();
        meta.viewport = viewport.into();
        let (has_payload, patch, values) = match sent {
            Sent::Withheld => (false, None, &[][..]),
            Sent::Whole(values) => (true, None, values),
            Sent::Patch(first, cols, values) => (true, Some((first, cols)), values),
        };
        meta.rows.push(RowMeta {
            label: "TW.NACB..BHZ".into(),
            rate: 20.0,
            y_min: 0.0,
            y_max: 80.0,
            latency_s: None,
            mode: "spectrogram".into(),
            count: values.len() / 2,
            coverage: Vec::new(),
            picks: Vec::new(),
            arrivals: Vec::new(),
            grid: Some(GridMeta {
                k0,
                dt: 2.0,
                cols: 4,
                bins: 2,
                f_min: 0.0,
                f_max: 10.0,
                f_nyq: None,
                db_min: 0.0,
                db_max: 80.0,
                has_payload,
                patch_k0: patch.map(|(k0, _)| k0),
                patch_cols: patch.map(|(_, cols)| cols),
                freq_ticks: vec![FreqTick {
                    f: 10.0,
                    label: "10".into(),
                }],
            }),
            xy: None,
            kept: false,
        });
        samples.extend_from_slice(values);
        encode_frame(&meta, &samples).unwrap()
    }

    /// Columns 10 to 13, two bins each.
    const GRID: [f32; 8] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, f32::NAN, f32::NAN];
    /// `GRID` with columns 11 and 12 written again.
    const PATCHED: [f32; 8] = [1.0, 2.0, 30.0, -40.0, f32::NAN, 60.0, f32::NAN, f32::NAN];

    fn patch_frame(viewport: &str) -> Vec<u8> {
        spectro(viewport, 10, Sent::Patch(11, 2, &PATCHED[2..6]))
    }

    #[test]
    fn a_patch_fills_from_the_grid_before_and_a_withheld_grid_carries_over() {
        let whole = spectro("main", 10, Sent::Whole(&GRID));
        let patch = patch_frame("main");
        let (meta, samples) = decode_frame(&patch).unwrap();
        let grid = meta.rows[1].grid.as_ref().unwrap();
        assert_eq!((grid.has_payload, grid.patch()), (true, Some((11, 2))));
        assert_eq!(meta.rows[1].count, 2);
        assert!(same_bits(&samples[4..], &PATCHED[2..6]));
        let filled = fill_spectro_patches(Some(&whole), &patch).expect("filled");
        let patched = spectro("main", 10, Sent::Whole(&PATCHED));
        assert_eq!(filled, patched);
        // A frame that withholds the grid takes the one before, so the frame
        // after it can still be patched.
        let withheld = spectro("main", 10, Sent::Withheld);
        assert_eq!(
            fill_spectro_patches(Some(&filled), &withheld).as_ref(),
            Some(&patched)
        );
        // A whole grid already stands alone, as does a withheld one with nothing before.
        assert_eq!(fill_spectro_patches(Some(&whole), &patched), None);
        assert_eq!(fill_spectro_patches(None, &withheld), None);
        assert_eq!(fill_spectro_patches(Some(b"nope"), &withheld), None);
    }

    #[test]
    fn a_patch_the_grid_before_cannot_fill_goes_out_without_a_payload() {
        let patch = patch_frame("main");
        let withheld = spectro("main", 10, Sent::Withheld);
        let whole = |viewport: &str, k0: i64| spectro(viewport, k0, Sent::Whole(&GRID));
        assert_eq!(fill_spectro_patches(None, &patch).as_ref(), Some(&withheld));
        assert_eq!(
            fill_spectro_patches(Some(b"nope"), &patch).as_ref(),
            Some(&withheld)
        );
        for previous in [
            whole("analyze", 10),
            whole("main", 11),
            withheld.clone(),
            heli("main", LINES, [false, false], BEFORE),
        ] {
            assert_eq!(
                fill_spectro_patches(Some(&previous), &patch).as_ref(),
                Some(&withheld)
            );
        }
        // A patch that runs past the grid is not written over it.
        let past = spectro("main", 10, Sent::Patch(12, 3, &PATCHED[..6]));
        assert_eq!(
            fill_spectro_patches(Some(&whole("main", 10)), &past).as_ref(),
            Some(&withheld)
        );
        // Helicorder frames are left alone.
        let line = heli("helicorder", LINES, [false, false], BEFORE);
        assert_eq!(fill_spectro_patches(Some(&line), &line), None);
    }

    #[test]
    fn a_whole_grid_has_no_patch_fields() {
        let whole = spectro("main", 10, Sent::Whole(&GRID));
        assert!(!String::from_utf8_lossy(&whole).contains("patch"));
        let withheld = spectro("main", 10, Sent::Withheld);
        assert!(!String::from_utf8_lossy(&withheld).contains("patch"));
    }

    #[test]
    fn golden_patch_frame_matches_the_fixture() {
        let stored = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/frame_v1_patch.bin"
        ));
        assert_eq!(patch_frame("main").as_slice(), stored.as_slice());
    }

    fn same_bits(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
    }

    #[test]
    fn payload_is_each_sample_little_endian() {
        let (mut meta, _) = canonical();
        let samples = vec![
            f32::NAN,
            f32::from_bits(0x7fc0_1234),
            -0.0,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::MIN_POSITIVE / 8.0,
            f32::MAX,
            -1.5e-7,
        ];
        meta.rows[0].count = samples.len() / 2;
        let bytes = encode_frame(&meta, &samples).unwrap();
        let expected: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
        assert_eq!(&bytes[bytes.len() - expected.len()..], expected.as_slice());
        let (_, back) = decode_frame(&bytes).unwrap();
        let bits = |values: &[f32]| values.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&back), bits(&samples));
    }

    #[test]
    fn rejects_a_bad_frame() {
        assert_eq!(decode_frame(b"nope"), Err(FrameError::Truncated));
        assert_eq!(decode_frame(&[0; 12]), Err(FrameError::Magic));
        let (meta, samples) = canonical();
        let mut bytes = encode_frame(&meta, &samples).unwrap();
        bytes[4] = 99;
        assert!(matches!(decode_frame(&bytes), Err(FrameError::Version(99))));
        let mut short = encode_frame(&meta, &samples).unwrap();
        short.pop();
        assert_eq!(decode_frame(&short), Err(FrameError::Payload));
        assert_eq!(encode_frame(&meta, &[1.0]), Err(FrameError::Payload));
    }
}
