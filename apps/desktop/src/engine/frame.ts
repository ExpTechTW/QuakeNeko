/** Version-1 viewport frame. The layout matches `qn-engine`'s `frame` module. */

import type { WaveFilter } from "./client.ts"

export interface CoverageSpan {
  state: string
  t0: number
  t1: number
}

export interface Tick {
  t: number
  major: boolean
  label: string | null
}

export interface PickMark {
  phase: string
  time: number
  polarity: string
  weight: number
}

export interface ArrivalMark {
  phase: string
  time: number
}

export interface FreqTick {
  f: number
  label: string
}

/** A Welch estimate: Hann windows of `segmentS` s, overlapping by `overlap` (a fraction), `segments` averaged. */
export interface XyWelch {
  segmentS: number
  overlap: number
  segments: number
}

/** A named reference curve (NLNM, NHNM): `[x, y]` points joined by straight lines on the row's axes. */
export interface XyCurve {
  name: string
  points: [number, number][]
}

/** The current event seen from a particle-motion row's station. */
export interface XyEvent {
  backAzimuthDeg: number
  distanceKm: number
}

/** Why a spectrum is or is not in acceleration (`qn-engine` `XyMeta::response`). */
export type XyResponse = "removed" | "missing" | "out_of_range" | "unsupported"

/**
 * Spectra or particle-motion axes. `xLabel` and `yLabel` are message keys
 * that name the unit. The rest says what the row was drawn from, for the
 * chart's metadata line; each is absent when the engine does not know it.
 */
export interface XyAxes {
  /** `"spectra"` or `"particle"`. */
  kind: string
  xMin: number
  xMax: number
  yMin: number
  yMax: number
  xLog: boolean
  xLabel: string
  yLabel: string
  /** `"counts"`, or `"acceleration"` for a spectrum in (m/s²)²/Hz. */
  units: string
  missing: string[]
  /** UTC epoch seconds of the first and last sample drawn. */
  t0: number | null
  t1: number | null
  channels: string[]
  filter: WaveFilter | null
  welch: XyWelch | null
  response: XyResponse | null
  /** A spectrum's highest point, `[x, y]`. */
  peak: [number, number] | null
  references: XyCurve[]
  event: XyEvent | null
}

const xyPayloads = new WeakMap<XyAxes, Float32Array>()

/**
 * The `[x, y]` pairs of the row these axes came with, so a readout given only
 * the axes can read the curve under the pointer.
 */
export function xyPayload(xy: XyAxes): Float32Array | null {
  return xyPayloads.get(xy) ?? null
}

/** Spectrogram geometry. `cols` and `bins` describe the cached grid, not a new one. */
export interface SpectroGrid {
  k0: number
  dt: number
  cols: number
  bins: number
  fMin: number
  fMax: number
  fNyq: number
  dbMin: number
  dbMax: number
  hasPayload: boolean
  freqTicks: FreqTick[]
  /**
   * Set when the payload changed only columns `[patchK0, patchK0 + patchCols)`
   * of a grid with the same `k0`, `cols`, `bins` and `dt`. As decoded, the
   * row's samples are just those columns. `FrameStore` writes them over the
   * grid it holds, so every reader sees the whole grid, and keeps these
   * fields as a hint for the renderer.
   */
  patchK0?: number
  patchCols?: number
  /**
   * Set by `FrameStore` on a patched row: the whole grid the patch was
   * written over. A renderer that uploaded exactly this array may upload
   * only the patch columns.
   */
  patchBase?: Float32Array
}

export interface Row {
  label: string
  rate: number
  yMin: number
  yMax: number
  latencyS: number | null
  mode: "columns" | "polyline" | "spectrogram" | "xy"
  count: number
  coverage: CoverageSpan[]
  picks: PickMark[]
  arrivals: ArrivalMark[]
  /** Present on spectrogram rows. The colour scale and ticks come from here. */
  grid?: SpectroGrid
  /** Present on spectra and particle-motion rows. */
  xy?: XyAxes
  /**
   * A helicorder wave line the engine sent unchanged before: the frame holds
   * no samples for it (`count` 0) and the previous frame's samples still
   * apply. `FrameStore` puts them back (`fillKeptRows`) and leaves this set,
   * so `WaveResources.sync` can keep the uploaded buffer.
   */
  kept?: boolean
  /** `count` pairs. A view of the frame buffer, not a copy. */
  samples: Float32Array
}

/** Present only on helicorder frames. Times in `lines` are UTC epoch seconds. */
export interface HelicorderLayout {
  lineS: number
  lines: number[]
  nowLine: number | null
  nowOffsetS: number | null
  half: number
}

export interface Frame {
  viewport: string
  now: number
  t0: number
  t1: number
  dt: number
  k0: number
  rows: Row[]
  ticks: Tick[]
  helicorder?: HelicorderLayout
}

interface RowJson {
  label: string
  rate: number
  y_min: number
  y_max: number
  latency_s: number | null
  mode: string
  count: number
  coverage: CoverageSpan[]
  picks?: PickMark[]
  arrivals?: ArrivalMark[]
  grid?: GridJson | null
  xy?: XyJson | null
  kept?: boolean
}

interface XyJson {
  kind: string
  x_min: number
  x_max: number
  y_min: number
  y_max: number
  x_log: boolean
  x_label: string
  y_label: string
  units: string
  missing?: string[]
  t0?: number
  t1?: number
  channels?: string[]
  filter?: WaveFilter
  welch?: { segment_s: number; overlap: number; segments: number }
  response?: XyResponse
  peak?: [number, number]
  references?: { name: string; points: [number, number][] }[]
  event?: { back_azimuth_deg: number; distance_km: number }
}

interface GridJson {
  k0: number
  dt: number
  cols: number
  bins: number
  f_min?: number
  f_max: number
  f_nyq?: number
  db_min: number
  db_max: number
  has_payload: boolean
  patch_k0?: number
  patch_cols?: number
  freq_ticks?: { f: number; label: string }[]
}

interface TickJson {
  t: number
  major: boolean
  label: string | null
}

interface HelicorderJson {
  line_s: number
  lines: number[]
  now_line: number | null
  now_offset_s: number | null
  half: number
}

interface MetaJson {
  viewport: string
  now: number
  t0: number
  t1: number
  dt: number
  k0: number
  rows: RowJson[]
  ticks: TickJson[]
  helicorder?: HelicorderJson | null
}

const MAGIC = "QNFR"
const VERSION = 1
const TEXT_DECODER = new TextDecoder()

export type FrameInput = ArrayBuffer | Uint8Array | number[]

function asBytes(input: FrameInput): {
  buffer: ArrayBuffer
  offset: number
  length: number
} {
  if (input instanceof ArrayBuffer) {
    return { buffer: input, offset: 0, length: input.byteLength }
  }
  if (ArrayBuffer.isView(input)) {
    if (input.buffer instanceof ArrayBuffer) {
      return {
        buffer: input.buffer,
        offset: input.byteOffset,
        length: input.byteLength,
      }
    }
    const copy = new Uint8Array(input.byteLength)
    copy.set(new Uint8Array(input.buffer, input.byteOffset, input.byteLength))
    return { buffer: copy.buffer, offset: 0, length: copy.byteLength }
  }
  if (Array.isArray(input)) {
    const copy = Uint8Array.from(input)
    return { buffer: copy.buffer, offset: 0, length: copy.byteLength }
  }
  if (
    typeof input === "object" &&
    input !== null &&
    typeof (input as ArrayBufferLike).byteLength === "number"
  ) {
    const copy = new Uint8Array(input as ArrayBufferLike).slice()
    return { buffer: copy.buffer, offset: 0, length: copy.byteLength }
  }
  throw new Error(
    `unexpected frame payload (${input === null ? "null" : typeof input})`
  )
}

function readMeta(bytes: Uint8Array): { meta: MetaJson; payload: number } {
  if (bytes.length < 12) {
    throw new Error("truncated frame")
  }
  const magic = String.fromCharCode(bytes[0], bytes[1], bytes[2], bytes[3])
  if (magic !== MAGIC) {
    throw new Error("bad frame magic")
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  const version = view.getUint16(4, true)
  if (version !== VERSION) {
    throw new Error(`unsupported frame version ${version}`)
  }
  const jsonLen = view.getUint32(8, true)
  const jsonEnd = 12 + jsonLen
  if (jsonEnd > bytes.length) {
    throw new Error("truncated frame")
  }
  const json = TEXT_DECODER.decode(bytes.subarray(12, jsonEnd))
  const meta = JSON.parse(json) as MetaJson
  const pad = (4 - (jsonLen % 4)) % 4
  const payload = jsonEnd + pad
  if (payload > bytes.length || (bytes.byteOffset + payload) % 4 !== 0) {
    throw new Error("frame payload is not 4-byte aligned")
  }
  return { meta, payload }
}

/** Parse a version-1 frame. Sample arrays view the source buffer when possible. */
export function decodeFrame(input: FrameInput): Frame {
  const source = asBytes(input)
  if (source.offset % 4 !== 0) {
    throw new Error("frame is not 4-byte aligned")
  }
  const bytes = new Uint8Array(source.buffer, source.offset, source.length)
  const { meta, payload } = readMeta(bytes)
  const floatBytes = source.length - payload
  if (floatBytes % 4 !== 0) {
    throw new Error("truncated frame payload")
  }
  const samples = new Float32Array(
    source.buffer,
    source.offset + payload,
    floatBytes / 4
  )
  let cursor = 0
  const rows = meta.rows.map((row) => {
    const mode =
      row.mode === "polyline"
        ? "polyline"
        : row.mode === "spectrogram"
          ? "spectrogram"
          : row.mode === "xy"
            ? "xy"
            : "columns"
    const count = row.count
    const width = count * 2
    const slice = samples.subarray(cursor, cursor + width)
    cursor += width
    const grid = row.grid
    const xy = row.xy
    const axes = xy ? xyAxes(xy) : undefined
    if (axes) {
      xyPayloads.set(axes, slice)
    }
    return {
      label: row.label,
      rate: row.rate,
      yMin: row.y_min,
      yMax: row.y_max,
      latencyS: row.latency_s,
      mode,
      count,
      coverage: row.coverage,
      picks: row.picks ?? [],
      arrivals: row.arrivals ?? [],
      grid: grid
        ? {
            k0: grid.k0,
            dt: grid.dt,
            cols: grid.cols,
            bins: grid.bins,
            fMin: grid.f_min ?? 0,
            fMax: grid.f_max,
            fNyq: grid.f_nyq ?? grid.f_max,
            dbMin: grid.db_min,
            dbMax: grid.db_max,
            hasPayload: grid.has_payload,
            freqTicks: (grid.freq_ticks ?? []).map((tick) => ({
              f: tick.f,
              label: tick.label,
            })),
            ...(grid.patch_k0 !== undefined && grid.patch_cols !== undefined
              ? { patchK0: grid.patch_k0, patchCols: grid.patch_cols }
              : {}),
          }
        : undefined,
      xy: axes,
      kept: row.kept === true,
      samples: slice,
    } satisfies Row
  })
  if (cursor !== samples.length) {
    throw new Error("frame payload does not match the rows")
  }
  const frame: Frame = {
    viewport: meta.viewport,
    now: meta.now,
    t0: meta.t0,
    t1: meta.t1,
    dt: meta.dt,
    k0: meta.k0,
    rows,
    ticks: meta.ticks,
  }
  if (meta.helicorder) {
    frame.helicorder = {
      lineS: meta.helicorder.line_s,
      lines: meta.helicorder.lines,
      nowLine: meta.helicorder.now_line,
      nowOffsetS: meta.helicorder.now_offset_s,
      half: meta.helicorder.half,
    }
  }
  return frame
}

/** Seconds of one coverage state inside a row. */
export function coverageSeconds(row: Row, state: string): number {
  let total = 0
  for (const span of row.coverage) {
    if (span.state === state) {
      total += span.t1 - span.t0
    }
  }
  return total
}

function xyAxes(xy: XyJson): XyAxes {
  return {
    kind: xy.kind,
    xMin: xy.x_min,
    xMax: xy.x_max,
    yMin: xy.y_min,
    yMax: xy.y_max,
    xLog: xy.x_log,
    xLabel: xy.x_label,
    yLabel: xy.y_label,
    units: xy.units,
    missing: xy.missing ?? [],
    t0: xy.t0 ?? null,
    t1: xy.t1 ?? null,
    channels: xy.channels ?? [],
    filter: xy.filter ?? null,
    welch: xy.welch
      ? {
          segmentS: xy.welch.segment_s,
          overlap: xy.welch.overlap,
          segments: xy.welch.segments,
        }
      : null,
    response: xy.response ?? null,
    peak: xy.peak ?? null,
    references: xy.references ?? [],
    event: xy.event
      ? {
          backAzimuthDeg: xy.event.back_azimuth_deg,
          distanceKm: xy.event.distance_km,
        }
      : null,
  }
}
