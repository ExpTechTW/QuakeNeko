import type { Frame } from "@/engine/frame.ts"

/** A GPU buffer the plot can keep and refill. */
export interface BufferHandle {
  readonly id: number
}

export interface BufferDevice {
  createBuffer(): BufferHandle
  deleteBuffer(buffer: BufferHandle): void
  upload(buffer: BufferHandle, data: Float32Array): void
}

interface RowBuffer {
  buffer: BufferHandle
  samples: number
}

/**
 * GPU buffers for one viewport. A new frame refills buffers of the same
 * size. The time offset is not stored here: scrolling only changes a uniform.
 */
export class WaveResources {
  private rows: (RowBuffer | null)[] = []
  private coverage: BufferHandle | null = null
  private coverageFloats = 0
  private coverageCountValue = 0

  sync(device: BufferDevice, frame: Frame): { created: number } {
    let created = 0
    const next: (RowBuffer | null)[] = []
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
      const samples = row.samples
      if (existing && existing.samples === samples.length) {
        device.upload(existing.buffer, samples)
        next.push(existing)
        continue
      }
      if (existing) {
        device.deleteBuffer(existing.buffer)
      }
      const buffer = device.createBuffer()
      created += 1
      device.upload(buffer, samples)
      next.push({ buffer, samples: samples.length })
    }
    for (let index = frame.rows.length; index < this.rows.length; index += 1) {
      const old = this.rows[index]
      if (old) {
        device.deleteBuffer(old.buffer)
      }
    }
    this.rows = next

    const coverage = coverageFloats(frame)
    this.coverageCountValue = coverage.length / 4
    if (this.coverage && this.coverageFloats === coverage.length) {
      device.upload(this.coverage, coverage)
    } else {
      if (this.coverage) {
        device.deleteBuffer(this.coverage)
      }
      this.coverage = device.createBuffer()
      created += 1
      device.upload(this.coverage, coverage)
      this.coverageFloats = coverage.length
    }
    return { created }
  }

  rowBuffer(index: number): BufferHandle | null {
    return this.rows[index]?.buffer ?? null
  }

  coverageBuffer(): BufferHandle | null {
    return this.coverage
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
      device.deleteBuffer(this.coverage)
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

/** The quads counted first, then written straight into the upload buffer. */
export function coverageFloats(frame: Frame): Float32Array {
  const out = new Float32Array(coverageInstances(frame) * 4)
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
