import type { Frame, Row } from "@/engine/frame.ts"
import { isDocumentVisible, subscribeVisibility } from "@/lib/visibility.ts"

export interface FrameSlot {
  frame: Frame | null
  arrivedAt: number
}

const EMPTY_SLOT: FrameSlot = { frame: null, arrivedAt: 0 }

/**
 * When a newly arrived frame overwrites an un-painted previous frame before the
 * next `requestAnimationFrame` (e.g. a background live tick landing right after
 * a `SetViewport` spec change in a paused fixed window), carry forward any
 * unconsumed spectrogram sample payloads whose grid dimensions still match so
 * the renderer never misses a `hasPayload` upload.
 */
export function mergeCoalescedSpectroPayloads(prev: Frame, next: Frame): Frame {
  if (prev.helicorder || next.helicorder) {
    return next
  }
  let prevByLabel: Map<string, Row> | null = null
  for (const row of prev.rows) {
    if (
      row.mode === "spectrogram" &&
      row.grid?.hasPayload &&
      row.grid.cols > 0 &&
      row.grid.bins > 0 &&
      row.samples.length >= row.grid.cols * row.grid.bins
    ) {
      if (!prevByLabel) {
        prevByLabel = new Map()
      }
      prevByLabel.set(row.label, row)
    }
  }
  if (!prevByLabel) {
    return next
  }
  let changed = false
  const rows = next.rows.map((row) => {
    if (row.mode !== "spectrogram" || !row.grid || row.grid.hasPayload) {
      return row
    }
    const carry = prevByLabel.get(row.label)
    const cg = carry?.grid
    if (
      !carry ||
      !cg ||
      cg.cols !== row.grid.cols ||
      cg.bins !== row.grid.bins ||
      cg.k0 !== row.grid.k0 ||
      cg.dt !== row.grid.dt
    ) {
      return row
    }
    changed = true
    return {
      ...row,
      samples: carry.samples,
      grid: { ...row.grid, hasPayload: true },
    }
  })
  return changed ? { ...next, rows } : next
}

/**
 * `next` with each kept helicorder line (`row.kept`, sent with no samples)
 * given the samples and count it had in `prev`, so the WebGL buffers, the
 * canvas 2D fallback and any other reader see every line whole. Such a row
 * keeps `kept` and the very samples array of `prev`, which is what lets
 * `WaveResources.sync` skip its upload. The engine keeps a line only when
 * the frame before had the same line in the same row; a row `prev` cannot
 * fill (no previous frame, another viewport or other lines) stays empty.
 */
export function fillKeptRows(prev: Frame | null, next: Frame): Frame {
  const lines = next.helicorder?.lines
  if (!lines || !next.rows.some((row) => row.kept)) {
    return next
  }
  const prevLines = prev?.helicorder?.lines
  if (
    !prev ||
    !prevLines ||
    prev.viewport !== next.viewport ||
    prev.rows.length !== next.rows.length
  ) {
    return next
  }
  let changed = false
  const rows = next.rows.map((row, index) => {
    const old = prev.rows[index]
    if (
      !row.kept ||
      !old ||
      old.mode !== row.mode ||
      prevLines[index] !== lines[index]
    ) {
      return row
    }
    changed = true
    return { ...row, count: old.count, samples: old.samples }
  })
  return changed ? { ...next, rows } : next
}

type FrameKind = "wave" | "heli"

/**
 * Latest wave and helicorder frames, outside React state so only panes
 * re-render. While the page is hidden nothing is drawn, so frames are stored
 * without telling the panes; showing the page tells each kind that changed
 * once.
 */
export class FrameStore {
  wave: FrameSlot = EMPTY_SLOT
  heli: FrameSlot = EMPTY_SLOT
  private waveSynced = true
  private readonly waveListeners = new Set<() => void>()
  private readonly heliListeners = new Set<() => void>()
  /** Kinds stored while hidden and not told yet. */
  private readonly unseen = new Set<FrameKind>()
  /** Set while `unseen` waits for the page to show. */
  private stopWaiting: (() => void) | null = null

  subscribeWave = (listener: () => void): (() => void) => {
    this.waveListeners.add(listener)
    return () => {
      this.waveListeners.delete(listener)
    }
  }

  subscribeHeli = (listener: () => void): (() => void) => {
    this.heliListeners.add(listener)
    return () => {
      this.heliListeners.delete(listener)
    }
  }

  markSynced(kind: FrameKind, frame: Frame): void {
    if (kind === "wave" && this.wave.frame === frame) {
      this.waveSynced = true
    }
  }

  set(kind: FrameKind, frame: Frame): void {
    if (kind === "wave") {
      const merged =
        !this.waveSynced && this.wave.frame
          ? mergeCoalescedSpectroPayloads(this.wave.frame, frame)
          : frame
      this.wave = { frame: merged, arrivedAt: performance.now() }
      this.waveSynced = false
    } else {
      // Filled on arrival, hidden or not, so a frame that is never drawn
      // still passes its lines on to the next one.
      this.heli = {
        frame: fillKeptRows(this.heli.frame, frame),
        arrivedAt: performance.now(),
      }
    }
    if (isDocumentVisible()) {
      this.notify(kind)
      return
    }
    this.unseen.add(kind)
    this.stopWaiting ??= subscribeVisibility(this.onVisibility)
  }

  private readonly onVisibility = (): void => {
    if (!isDocumentVisible()) {
      return
    }
    this.stopWaiting?.()
    this.stopWaiting = null
    const kinds = [...this.unseen]
    this.unseen.clear()
    for (const kind of kinds) {
      this.notify(kind)
    }
  }

  private notify(kind: FrameKind): void {
    for (const listener of kind === "wave"
      ? this.waveListeners
      : this.heliListeners) {
      listener()
    }
  }
}
