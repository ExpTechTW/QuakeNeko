import type { Frame, Row } from "@/engine/frame.ts"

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

/** Latest wave and helicorder frames, outside React state so only panes re-render. */
export class FrameStore {
  wave: FrameSlot = EMPTY_SLOT
  heli: FrameSlot = EMPTY_SLOT
  private waveSynced = true
  private readonly waveListeners = new Set<() => void>()
  private readonly heliListeners = new Set<() => void>()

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

  markSynced(kind: "wave" | "heli", frame: Frame): void {
    if (kind === "wave" && this.wave.frame === frame) {
      this.waveSynced = true
    }
  }

  set(kind: "wave" | "heli", frame: Frame): void {
    if (kind === "wave") {
      const merged =
        !this.waveSynced && this.wave.frame
          ? mergeCoalescedSpectroPayloads(this.wave.frame, frame)
          : frame
      this.wave = { frame: merged, arrivedAt: performance.now() }
      this.waveSynced = false
      for (const listener of this.waveListeners) {
        listener()
      }
    } else {
      this.heli = { frame, arrivedAt: performance.now() }
      for (const listener of this.heliListeners) {
        listener()
      }
    }
  }
}
