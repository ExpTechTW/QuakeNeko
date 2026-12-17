import type { Frame } from "@/engine/frame.ts"
import { GrowFloats, grownCapacity } from "./grow.ts"

/** A GPU buffer the plot can keep and refill. */
export interface BufferHandle {
  readonly id: number
}

export interface BufferDevice {
  createBuffer(): BufferHandle
  deleteBuffer(buffer: BufferHandle): void
  /** Gives `buffer` room for `floats` floats. What it held is lost. */
  reserve(buffer: BufferHandle, floats: number): void
  /** Writes `data` from the start of `buffer`, which has room for it. */
  upload(buffer: BufferHandle, data: Float32Array): void
}

/** A GPU buffer that only grows: `capacity` floats reserved so far. */
interface GrowBuffer {
  buffer: BufferHandle
  capacity: number
  /** The array last written into it. */
  data: Float32Array | null
}

/** Writes `data` into `slot`, reserving more room first only when it does not fit. */
function fill(
  device: BufferDevice,
  slot: GrowBuffer,
  data: Float32Array
): void {
  if (data.length > slot.capacity) {
    slot.capacity = grownCapacity(slot.capacity, data.length)
    device.reserve(slot.buffer, slot.capacity)
  }
  if (data.length > 0) {
    device.upload(slot.buffer, data)
  }
  slot.data = data
}

function growBuffer(device: BufferDevice): GrowBuffer {
  return { buffer: device.createBuffer(), capacity: 0, data: null }
}

/**
 * GPU buffers for one viewport. A buffer only grows (see `grownCapacity`) and
 * a new frame rewrites the start of it; the draws read `row.count` and
 * `coverageCount()` items, never the rest. The time offset is not stored
 * here: scrolling only changes a uniform.
 *
 * A kept helicorder line (`row.kept`) carries the previous frame's samples
 * array (`fillKeptRows`). When this buffer was last written from that same
 * array, it already holds the line and is not uploaded again. Any other
 * array uploads: the frame that changed the line was never synced (a hidden
 * page, two frames before one paint), or the buffer is new.
 */
export class WaveResources {
  private rows: (GrowBuffer | null)[] = []
  private coverage: GrowBuffer | null = null
  private coverageCountValue = 0
  /** Coverage quads are built here, then copied to the GPU at once. */
  private readonly coverageScratch = new GrowFloats()

  sync(device: BufferDevice, frame: Frame): { created: number } {
    let created = 0
    const next: (GrowBuffer | null)[] = []
    for (let index = 0; index < frame.rows.length; index += 1) {
      const row = frame.rows[index]
      const existing = this.rows[index] ?? null
      // Spectrogram rows render from R32F textures and never bind a VBO.
      if (row.mode === "spectrogram") {
        if (existing) {
          device.deleteBuffer(existing.buffer)
        }
        next.push(null)
        continue
      }
      let slot = existing
      if (!slot) {
        slot = growBuffer(device)
        created += 1
      }
      if (!(row.kept && slot.data === row.samples)) {
        fill(device, slot, row.samples)
      }
      next.push(slot)
    }
    for (let index = frame.rows.length; index < this.rows.length; index += 1) {
      const old = this.rows[index]
      if (old) {
        device.deleteBuffer(old.buffer)
      }
    }
    this.rows = next

    const coverage = coverageFloats(frame, this.coverageScratch)
    this.coverageCountValue = coverage.length / 4
    if (!this.coverage) {
      this.coverage = growBuffer(device)
      created += 1
    }
    fill(device, this.coverage, coverage)
    return { created }
  }

  rowBuffer(index: number): BufferHandle | null {
    return this.rows[index]?.buffer ?? null
  }

  coverageBuffer(): BufferHandle | null {
    return this.coverage?.buffer ?? null
  }

  coverageCount(): number {
    return this.coverageCountValue
  }

  dispose(device: BufferDevice): void {
    for (const row of this.rows) {
      if (row) {
        device.deleteBuffer(row.buffer)
      }
    }
    if (this.coverage) {
      device.deleteBuffer(this.coverage.buffer)
    }
    this.rows = []
    this.coverage = null
    this.coverageCountValue = 0
  }
}

/**
 * Coverage quads in seconds relative to `frame.t0`, so the buffer stays put
 * while the view scrolls. Each quad is `rel0, rel1, kind, row`.
 * Held and awaiting spans draw nothing.
 *
 * Fragmented same-kind spans separated by tiny held islands (e.g. intermittent
 * 1 s packets that cannot form a 5-6 s spectrogram FFT window) are coalesced
 * into one smooth quad so gaps never alias into a vertical barcode. On
 * spectrogram rows `drawSpectro` paints opaquely on top of any valid pixels, so
 * coalescing across short bridges never obscures real spectrogram data.
 */
const SPECTRO_COVERAGE_BRIDGE_S = 8.0

function rowCoverageBridgeS(frame: Frame, mode: string): number {
  if (mode === "spectrogram") {
    return SPECTRO_COVERAGE_BRIDGE_S
  }
  const span = Number.isFinite(frame.t1 - frame.t0) ? frame.t1 - frame.t0 : 0
  return span > 0 ? Math.min(0.5, span / 400) : 0
}

/** Calls `emit(rel0, rel1, kind, row)` for each coverage quad, in upload order. */
function eachCoverageQuad(
  frame: Frame,
  emit: (rel0: number, rel1: number, kind: number, row: number) => void
): void {
  for (let index = 0; index < frame.rows.length; index += 1) {
    const row = frame.rows[index]
    if (row.mode === "xy") {
      continue
    }
    const bridgeS = rowCoverageBridgeS(frame, row.mode)
    let curStart = 0
    let curEnd = 0
    let curKind = -1
    for (const span of row.coverage) {
      if (span.state === "held" || span.state === "awaiting") {
        continue
      }
      const kind = coverageKind(span.state)
      if (curKind === kind && span.t0 - curEnd <= bridgeS + 1e-6) {
        curEnd = Math.max(curEnd, span.t1)
      } else {
        if (curKind >= 0) {
          emit(curStart - frame.t0, curEnd - frame.t0, curKind, index)
        }
        curStart = span.t0
        curEnd = span.t1
        curKind = kind
      }
    }
    if (curKind >= 0) {
      emit(curStart - frame.t0, curEnd - frame.t0, curKind, index)
    }
  }
}

/** Instances in {@link coverageFloats}. The two must count the same rows. */
export function coverageInstances(frame: Frame): number {
  let count = 0
  eachCoverageQuad(frame, () => {
    count += 1
  })
  return count
}

/**
 * The quads counted first, then written straight into the upload buffer:
 * `scratch` when given (the result is then a view of it, valid until its next
 * use), else a new array.
 */
export function coverageFloats(
  frame: Frame,
  scratch?: GrowFloats
): Float32Array {
  const length = coverageInstances(frame) * 4
  const out = scratch ? scratch.take(length) : new Float32Array(length)
  let at = 0
  eachCoverageQuad(frame, (rel0, rel1, kind, row) => {
    out[at] = rel0
    out[at + 1] = rel1
    out[at + 2] = kind
    out[at + 3] = row
    at += 4
  })
  return out
}

/** Clip-space x of column `k0` and the width of one column. */
export function columnPlacement(
  k0: number,
  dt: number,
  left: number,
  span: number
): { col0: number; colW: number } {
  const width = span === 0 ? 1 : span
  return {
    col0: ((k0 * dt - left) / width) * 2 - 1,
    colW: (dt / width) * 2,
  }
}

/**
 * `left` moved to the nearest whole device pixel of a plot `devicePx` wide.
 * Cached columns then keep one subpixel phase and translate rigidly while
 * scrolling, instead of changing width by a pixel from frame to frame.
 */
export function snapLeft(left: number, span: number, devicePx: number): number {
  if (!(span > 0) || !(devicePx > 0) || !Number.isFinite(left)) {
    return left
  }
  return livePixel(left, span, devicePx) * (span / devicePx)
}

/**
 * The whole device pixel `left` snaps to: `snapLeft` is `livePixel` times
 * `span / devicePx`. Columns, spectrograms, coverage and polylines are all
 * placed from the snapped edge, so two draws with the same pixel (and the
 * same other inputs) are identical. Without a pixel grid it returns `left`
 * itself, so a caller comparing pixels still sees every change.
 */
export function livePixel(
  left: number,
  span: number,
  devicePx: number
): number {
  if (!(span > 0) || !(devicePx > 0) || !Number.isFinite(left)) {
    return left
  }
  return Math.round(left / (span / devicePx))
}

/**
 * Skips a redraw whose inputs equal the last drawn ones. The live loop asks
 * on every vsync, but at the default 600 s span the plot moves about 2.5
 * device pixels a second; the key holds `livePixel` instead of the edge, so
 * only a whole-pixel step (or a real input change) draws.
 */
export class DrawGate {
  private last: readonly unknown[] | null = null

  /** True when `key` equals the last drawn key, item by item (`Object.is`). */
  unchanged(key: readonly unknown[]): boolean {
    const last = this.last
    if (last === null || last.length !== key.length) {
      return false
    }
    for (let index = 0; index < key.length; index += 1) {
      if (!Object.is(key[index], last[index])) {
        return false
      }
    }
    return true
  }

  /** Remembers `key` as drawn; `null` forgets, so the next call draws. */
  drawn(key: readonly unknown[] | null): void {
    this.last = key
  }
}

/** Clip-space map for times stored relative to `frameT0`. */
export function relativePlacement(
  frameT0: number,
  left: number,
  span: number
): { origin: number; scale: number } {
  const width = span === 0 ? 1 : span
  return {
    origin: ((frameT0 - left) / width) * 2 - 1,
    scale: 2 / width,
  }
}

function coverageKind(state: string): number {
  if (state === "failed") {
    return 1
  }
  if (state === "loading") {
    return 2
  }
  return 0
}

/**
 * Live scroll. The right edge is the frame's `now` plus the time since the
 * frame arrived. `nowMs` is `performance.now()`.
 */
export function liveEdges(
  frame: Frame,
  arrivedAt: number,
  nowMs: number
): { left: number; span: number } {
  const span = frame.t1 - frame.t0
  const right = frame.now + (nowMs - arrivedAt) / 1000
  return { left: right - span, span }
}
