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
//! always whole. [`HeldFrame`] keeps the whole grid for a frame that has to
//! stand alone. Both fields are omitted on a whole grid.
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
//! the same viewport had the same line in the same row. [`HeldFrame`] puts the
//! payload back, for a frame that has to stand alone (a replay to a page that
//! subscribes later, a recording). `kept` is omitted when false.
//!
//! The TypeScript decoder is tested on the same `tests/fixtures/frame_v1.bin`.

use std::collections::{HashMap, VecDeque};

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

/// The metadata of a frame, and the payload bytes of each row.
type Parts = (FrameMeta, Vec<Vec<u8>>);

/// The latest frame of one viewport, completed so that it stands alone: what
/// a page that subscribes later, or a recording, gets.
///
/// A sent frame may leave out what its page already holds: a kept helicorder
/// line, a withheld spectrogram grid, or every column but a patch.
/// [`Self::apply`] takes only what a frame brings and leaves the rest in
/// place, and [`Self::to_bytes`] builds the whole frame when one is asked for.
#[derive(Debug, Default)]
pub struct HeldFrame {
    /// The latest frame as it was sent, when it was not completed: it stands
    /// alone, is malformed, or keeps lines that were not held.
    sent: Vec<u8>,
    /// The latest frame completed. `sent` is then empty.
    completed: Option<Parts>,
}

impl HeldFrame {
    /// Holds `bytes`, the viewport's next frame, in place of the one before.
    ///
    /// A kept line takes its payload from the same row of the frame before
    /// when that one has the same helicorder lines. If any line cannot, the
    /// frame is held as it was sent.
    ///
    /// In a frame of any other kind, a patch is written over the grid held
    /// for its row and a withheld grid stays as it is held, when its layout
    /// is the same. Rows are matched by label (and, for a label shown twice,
    /// by its place among the spectrogram rows with that label). A patch
    /// without such a grid becomes a row without a payload, never a grid
    /// with columns missing.
    pub fn apply(&mut self, bytes: &[u8]) {
        self.completed = if leaves_out(bytes) {
            self.complete(bytes)
        } else {
            None
        };
        self.sent = if self.completed.is_some() {
            Vec::new()
        } else {
            bytes.to_vec()
        };
    }

    /// The held frame, whole. Empty before the first [`Self::apply`].
    pub fn to_bytes(&self) -> Vec<u8> {
        let Some((meta, rows)) = &self.completed else {
            return self.sent.clone();
        };
        let mut out = frame_header(meta, rows.iter().map(Vec::len).sum())
            .expect("metadata read from a frame can be written to one");
        for row in rows {
            out.extend_from_slice(row);
        }
        out
    }

    /// `bytes` with what it leaves out taken from the held frame, which is
    /// used up. `None` when `bytes` has to be held as it was sent.
    fn complete(&mut self, bytes: &[u8]) -> Option<Parts> {
        let (mut meta, at) = read_meta(bytes).ok()?;
        let (own, rest) = row_payloads(&meta, &bytes[at..])?;
        if !rest.is_empty() {
            return None;
        }
        let fills = |old: &FrameMeta| {
            old.viewport == meta.viewport && old.helicorder.is_some() == meta.helicorder.is_some()
        };
        let held = match self.completed.take() {
            Some(held) => Some(held).filter(|(old, _)| fills(old)),
            None => match read_meta(&self.sent) {
                Ok((old, at)) if fills(&old) => {
                    let (rows, rest) = row_payloads(&old, &self.sent[at..])?;
                    if old.helicorder.is_some() && !rest.is_empty() {
                        return None;
                    }
                    let rows = rows.into_iter().map(<[u8]>::to_vec).collect();
                    Some((old, rows))
                }
                _ => None,
            },
        };
        let rows = if meta.helicorder.is_some() {
            fill_lines(&mut meta, own, held?)?
        } else {
            fill_grids(&mut meta, own, held)
        };
        Some((meta, rows))
    }
}

/// The payloads of a helicorder frame, its kept lines filled from the frame
/// before. `None` when that one has other lines, or nothing for a kept line.
fn fill_lines(
    meta: &mut FrameMeta,
    own: Vec<&[u8]>,
    (old, mut rows): Parts,
) -> Option<Vec<Vec<u8>>> {
    let same_lines = old.helicorder.as_ref()?.lines == meta.helicorder.as_ref()?.lines;
    if !same_lines || old.rows.len() != meta.rows.len() {
        return None;
    }
    for (((row, own), before), data) in meta.rows.iter_mut().zip(own).zip(&old.rows).zip(&mut rows)
    {
        if !row.kept {
            replace(data, own);
        } else if before.kept || before.mode != row.mode {
            return None;
        } else {
            row.count = before.count;
            row.kept = false;
        }
    }
    Some(rows)
}

/// The payloads of a frame, its patches and withheld grids filled from the
/// grids held for the same rows.
fn fill_grids(meta: &mut FrameMeta, own: Vec<&[u8]>, held: Option<Parts>) -> Vec<Vec<u8>> {
    // The grids under each label, in row order.
    let mut grids: HashMap<String, VecDeque<(GridMeta, Vec<u8>)>> = HashMap::new();
    for (row, data) in held
        .into_iter()
        .flat_map(|(old, rows)| old.rows.into_iter().zip(rows))
    {
        if let Some(grid) = row.grid.filter(|_| row.mode == "spectrogram") {
            grids.entry(row.label).or_default().push_back((grid, data));
        }
    }
    let mut rows = Vec::with_capacity(own.len());
    for (row, own) in meta.rows.iter_mut().zip(own) {
        let Some(grid) = row.grid.as_mut().filter(|_| row.mode == "spectrogram") else {
            rows.push(own.to_vec());
            continue;
        };
        let (old, data) = grids
            .get_mut(&row.label)
            .and_then(VecDeque::pop_front)
            .unzip();
        let mut data = data.unwrap_or_default();
        let held = old.is_some_and(|old| holds_grid(&old, &data, grid));
        match (grid.has_payload, grid.patch()) {
            (true, Some(patch)) => {
                (grid.patch_k0, grid.patch_cols) = (None, None);
                let columns = patch_bytes(&mut data, grid, patch)
                    .filter(|columns| held && !own.is_empty() && columns.len() == own.len());
                if let Some(columns) = columns {
                    columns.copy_from_slice(own);
                } else {
                    grid.has_payload = false;
                    data.clear();
                }
                row.count = data.len() / 8;
            }
            (false, _) if held => {
                grid.has_payload = true;
                row.count = data.len() / 8;
            }
            _ => replace(&mut data, own),
        }
        rows.push(data);
    }
    rows
}

/// True when `data`, the payload of a row with the grid `old`, is a whole
/// grid with the layout of `new`.
fn holds_grid(old: &GridMeta, data: &[u8], new: &GridMeta) -> bool {
    old.has_payload
        && old.patch().is_none()
        && !data.is_empty()
        && data.len() / 4 == old.cols as usize * old.bins as usize
        && (old.k0, old.cols, old.bins, old.dt.to_bits())
            == (new.k0, new.cols, new.bins, new.dt.to_bits())
}

/// Columns `[k0, k0 + cols)` of `data`, a whole payload of `grid`.
fn patch_bytes<'a>(
    data: &'a mut [u8],
    grid: &GridMeta,
    (k0, cols): (i64, u32),
) -> Option<&'a mut [u8]> {
    let column = grid.bins as usize * 4;
    let from = usize::try_from(k0.checked_sub(grid.k0)?).ok()?;
    let to = from.checked_add(cols as usize)?;
    data.get_mut(from.checked_mul(column)?..to.checked_mul(column)?)
}

/// `data` becomes a copy of `own`, in the memory it already has.
fn replace(data: &mut Vec<u8>, own: &[u8]) {
    data.clear();
    data.extend_from_slice(own);
}

/// Each row's payload, and what follows the last one. `None` when `payload`
/// ends before a row does.
fn row_payloads<'a>(meta: &FrameMeta, mut payload: &'a [u8]) -> Option<(Vec<&'a [u8]>, &'a [u8])> {
    let mut rows = Vec::with_capacity(meta.rows.len());
    for row in &meta.rows {
        let own;
        (own, payload) = payload.split_at_checked(row.count.checked_mul(8)?)?;
        rows.push(own);
    }
    Some((rows, payload))
}

/// True when a row of the frame leaves out payload its page already holds:
/// the JSON has `"kept":true`, a patch, or a withheld grid. Serde writes these
/// only for such a row (inside a string the quotes would be escaped). Cheaper
/// than parsing every frame.
fn leaves_out(bytes: &[u8]) -> bool {
    const MARKS: [&[u8]; 3] = [
        br#""has_payload":false"#,
        br#""patch_k0":"#,
        br#""kept":true"#,
    ];
    meta_json(bytes).is_some_and(|json| MARKS.iter().any(|mark| contains(json, mark)))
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

    /// What is held after `frames`, in order.
    fn held(frames: &[&[u8]]) -> Vec<u8> {
        let mut held = HeldFrame::default();
        for frame in frames {
            held.apply(frame);
        }
        held.to_bytes()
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
        assert_eq!(
            held(&[&previous, &next]),
            heli("helicorder", LINES, [false, false], AFTER)
        );
        // A frame that keeps no row already stands alone.
        assert_eq!(held(&[&next, &previous]), previous);
        assert_eq!(held(&[&previous]), previous);
        assert!(held(&[]).is_empty());
    }

    #[test]
    fn only_the_same_viewport_on_the_same_lines_fills_a_kept_row() {
        let next = heli("helicorder", LINES, [true, false], AFTER);
        let whole =
            |viewport: &str, lines: [f64; 2], kept: [bool; 2]| heli(viewport, lines, kept, BEFORE);
        assert_eq!(held(&[&next]), next);
        let (mut meta, samples) = canonical();
        meta.viewport = "helicorder".into();
        for previous in [
            b"nope".to_vec(),
            whole("helicorder-2", LINES, [false, false]),
            whole("helicorder", [900.0, 1_200.0], [false, false]),
            whole("helicorder", LINES, [true, false]),
            encode_frame(&meta, &samples).unwrap(),
        ] {
            assert_eq!(held(&[&previous, &next]), next);
        }
    }

    #[test]
    fn a_wave_frame_has_no_kept_field_and_a_label_cannot_fake_one() {
        let (mut meta, samples) = canonical();
        let bytes = encode_frame(&meta, &samples).unwrap();
        assert!(!leaves_out(&bytes));
        assert!(!String::from_utf8_lossy(&bytes).contains("kept"));
        meta.rows[0].label = r#""kept":true"#.into();
        let bytes = encode_frame(&meta, &samples).unwrap();
        assert!(!leaves_out(&bytes));
        assert_eq!(decode_frame(&bytes).unwrap().0, meta);
        meta.rows[0].kept = true;
        meta.rows[0].count = 0;
        let bytes = encode_frame(&meta, &[]).unwrap();
        assert!(leaves_out(&bytes));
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
        let patched = spectro("main", 10, Sent::Whole(&PATCHED));
        assert_eq!(held(&[&whole, &patch]), patched);
        // A frame that withholds the grid leaves it held, so the frame after
        // it can still be patched.
        let withheld = spectro("main", 10, Sent::Withheld);
        assert_eq!(held(&[&whole, &patch, &withheld]), patched);
        assert_eq!(held(&[&whole, &withheld, &patch]), patched);
        // A whole grid already stands alone, as does a withheld one with nothing before.
        assert_eq!(held(&[&whole, &patched]), patched);
        assert_eq!(held(&[&withheld]), withheld);
        assert_eq!(held(&[b"nope", &withheld]), withheld);
    }

    #[test]
    fn a_patch_the_grid_before_cannot_fill_is_held_without_a_payload() {
        let patch = patch_frame("main");
        let withheld = spectro("main", 10, Sent::Withheld);
        let whole = |viewport: &str, k0: i64| spectro(viewport, k0, Sent::Whole(&GRID));
        assert_eq!(held(&[&patch]), withheld);
        for previous in [
            b"nope".to_vec(),
            whole("analyze", 10),
            whole("main", 11),
            withheld.clone(),
            heli("main", LINES, [false, false], BEFORE),
        ] {
            assert_eq!(held(&[&previous, &patch]), withheld);
        }
        // A patch that runs past the grid is not written over it.
        let past = spectro("main", 10, Sent::Patch(12, 3, &PATCHED[..6]));
        assert_eq!(held(&[&whole("main", 10), &past]), withheld);
    }

    #[test]
    fn a_patch_and_a_whole_grid_reuse_the_memory_of_the_grid_held() {
        let mut held = HeldFrame::default();
        held.apply(&spectro("main", 10, Sent::Whole(&GRID)));
        held.apply(&patch_frame("main"));
        let grid = |held: &HeldFrame| held.completed.as_ref().unwrap().1[1].as_ptr();
        let at = grid(&held);
        held.apply(&patch_frame("main"));
        assert_eq!(grid(&held), at);
        // The wave row's label is on a second spectrogram row, withheld, so
        // the frame is completed and the whole grid replaces the one held.
        let (mut meta, samples) =
            decode_frame(&spectro("main", 20, Sent::Whole(&PATCHED))).unwrap();
        let mut other = meta.rows[1].clone();
        other.count = 0;
        other.grid.as_mut().unwrap().has_payload = false;
        meta.rows.push(other);
        let next = encode_frame(&meta, &samples).unwrap();
        held.apply(&next);
        assert_eq!(grid(&held), at);
        assert_eq!(held.to_bytes(), next);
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

    /// [`HeldFrame`] as a function of two whole frames: the frame held after
    /// `next`, with every payload copied. The reference for the comparison
    /// below.
    fn whole_frame(previous: &[u8], next: &[u8]) -> Vec<u8> {
        fill_kept_rows(Some(previous), next)
            .or_else(|| fill_spectro_patches(Some(previous), next))
            .unwrap_or_else(|| next.to_vec())
    }

    fn keeps_rows(bytes: &[u8]) -> bool {
        const KEPT: &[u8] = br#""kept":true"#;
        meta_json(bytes).is_some_and(|json| contains(json, KEPT))
    }

    fn fill_kept_rows(previous: Option<&[u8]>, next: &[u8]) -> Option<Vec<u8>> {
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

    fn fill_spectro_patches(previous: Option<&[u8]>, next: &[u8]) -> Option<Vec<u8>> {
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
                if grid.has_payload && grid.patch().is_none() && row.count * 2 == whole && whole > 0
                {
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

    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
            self.0 >> 16
        }

        fn pick(&mut self, n: u64) -> u64 {
            (self.next() >> 8) % n
        }

        /// True once in `n` draws on average.
        fn rarely(&mut self, n: u64) -> bool {
            self.pick(n) == 0
        }

        fn epoch(&mut self) -> f64 {
            self.next() as f64 / 7.0e4
        }
    }

    /// One row of a random frame, its samples appended to `samples`. Its
    /// layout is mostly the same, so most patches and kept lines can be filled.
    fn random_row(rng: &mut Lcg, i: usize, heli: bool, samples: &mut Vec<f32>) -> RowMeta {
        let modes = if heli {
            ["columns", "columns", "polyline", "spectrogram"]
        } else {
            ["spectrogram", "columns", "spectrogram", "spectrogram"]
        };
        let mode = modes[if rng.rarely(12) {
            rng.pick(4) as usize
        } else {
            i
        }];
        let kept = rng.pick(3) > 0 && (heli || rng.rarely(20));
        let mut len = if kept { 0 } else { 2 * rng.pick(4) as usize };
        let mut grid = None;
        if mode == "spectrogram" && !rng.rarely(30) || rng.rarely(30) {
            let cols = if rng.rarely(12) { rng.pick(6) } else { 4 } as u32;
            let bins = if rng.rarely(12) { rng.pick(4) } else { 2 } as u32;
            let k0 = if rng.rarely(12) { 11 } else { 10 };
            let has_payload = rng.pick(5) > 1;
            let patch = (if has_payload {
                rng.pick(4) > 0
            } else {
                rng.rarely(20)
            })
            .then(|| {
                (
                    k0 + rng.pick(5) as i64 - i64::from(rng.rarely(8)),
                    rng.pick(4) as u32,
                )
            });
            if !kept {
                let columns = patch.map_or(cols, |(_, cols)| cols);
                // A row without a payload always has a count of 0.
                len = match has_payload {
                    true if rng.rarely(20) => len,
                    true => (columns * bins) as usize / 2 * 2,
                    false => 0,
                };
            }
            grid = Some(GridMeta {
                k0,
                dt: if rng.rarely(15) { 2.1 } else { 2.0 },
                cols,
                bins,
                f_min: rng.pick(2) as f64 * 0.1,
                f_max: rng.epoch(),
                f_nyq: rng.rarely(2).then_some(50.0),
                db_min: rng.epoch() as f32,
                db_max: 80.1,
                has_payload,
                patch_k0: patch.filter(|_| !rng.rarely(30)).map(|(k0, _)| k0),
                patch_cols: patch.map(|(_, cols)| cols),
                freq_ticks: Vec::new(),
            });
        }
        samples.extend((0..len).map(|_| f32::from_bits(rng.next() as u32)));
        RowMeta {
            // The first and the third row share a label.
            label: ["a", "b", "a", "c"][if rng.rarely(25) {
                rng.pick(4) as usize
            } else {
                i
            }]
            .into(),
            rate: rng.epoch(),
            y_min: -rng.epoch(),
            y_max: rng.epoch(),
            latency_s: rng.rarely(2).then(|| rng.epoch()),
            mode: mode.into(),
            count: len / 2,
            coverage: vec![SpanMeta {
                state: "held".into(),
                t0: rng.epoch(),
                t1: rng.epoch(),
            }],
            picks: Vec::new(),
            arrivals: Vec::new(),
            grid,
            xy: None,
            kept,
        }
    }

    /// A frame of up to four rows, now and then of another viewport or kind,
    /// or malformed.
    fn random_frame(rng: &mut Lcg, heli: bool) -> Vec<u8> {
        let heli = heli != rng.rarely(25);
        let mut samples = Vec::new();
        let count = if rng.rarely(12) { rng.pick(5) } else { 4 } as usize;
        let rows = (0..count)
            .map(|i| random_row(rng, i, heli, &mut samples))
            .collect();
        let meta = FrameMeta {
            viewport: if rng.rarely(25) { "other" } else { "main" }.into(),
            // Not a number is written as null, which no reader takes.
            now: if rng.rarely(40) {
                f64::NAN
            } else {
                rng.epoch()
            },
            t0: rng.epoch(),
            t1: rng.epoch(),
            dt: rng.epoch(),
            k0: rng.next() as i64,
            rows,
            ticks: Vec::new(),
            helicorder: heli.then(|| HelicorderMeta {
                line_s: 300.0,
                lines: vec![if rng.rarely(12) { 600.0 } else { 300.1 }, 900.7],
                now_line: Some(1),
                now_offset_s: Some(rng.epoch()),
                half: rng.epoch(),
            }),
        };
        let mut bytes = encode_frame(&meta, &samples).unwrap();
        match rng.pick(100) {
            0 => bytes.truncate(rng.pick(bytes.len() as u64) as usize),
            1 | 2 => bytes.truncate(bytes.len() - bytes.len().min(4)),
            3 | 4 => bytes.extend_from_slice(&[0; 8]),
            5 => bytes[4] = 9,
            _ => {}
        }
        bytes
    }

    #[test]
    fn random_frames_are_held_as_the_reference_completes_them() {
        let mut rng = Lcg(20_260_101);
        let (mut lines, mut grids, mut without_grid, mut malformed) = (0, 0, 0, 0);
        for sequence in 0..600 {
            let mut held = HeldFrame::default();
            let mut whole = Vec::new();
            for step in 0..40 {
                let frame = random_frame(&mut rng, sequence % 3 == 0);
                whole = whole_frame(&whole, &frame);
                held.apply(&frame);
                assert_eq!(held.to_bytes(), whole, "sequence {sequence} step {step}");
                match (decode_frame(&frame), decode_frame(&whole)) {
                    (Ok((sent, _)), Ok((full, _))) => {
                        let completed = usize::from(full != sent);
                        if full.helicorder.is_some() {
                            lines += completed;
                        } else {
                            grids += completed;
                        }
                        without_grid +=
                            usize::from(sent.rows.iter().zip(&full.rows).any(|(sent, full)| {
                                let has = |row: &RowMeta| {
                                    row.grid.as_ref().is_some_and(|grid| grid.has_payload)
                                };
                                has(sent) && !has(full)
                            }));
                    }
                    _ => malformed += 1,
                }
            }
        }
        // Every rule had its share of the frames.
        for count in [lines, grids, without_grid, malformed] {
            assert!(count > 500, "{lines} {grids} {without_grid} {malformed}");
        }
    }
}
