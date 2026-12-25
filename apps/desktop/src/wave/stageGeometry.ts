import type { Station, TimeWindow } from "@/engine/client.ts"
import type { Frame } from "@/engine/frame.ts"
import type { SelectMode } from "@/state/workspace.ts"
import { liveEdgesAt, type CoverageCaption } from "./interact.ts"

/**
 * Pure helpers of the wave stage (`WaveStage.tsx`) and its row components:
 * label placement, selection modifiers, row text and the drawn time range.
 */

export type Edges = { left: number; span: number }

/** The drawn range of the wave plot, with where the clock has its left edge. */
export interface LiveEdges extends Edges {
  /**
   * What `left` is taken from. On a live window `left` can be ahead of it
   * (`heldEdges`) and is moved to a whole device pixel, as the canvas moves
   * it, so that the canvas and what lies over it show the same instant.
   */
  clockLeft: number
}

/** Coverage captions, in the plot and on the row label. */
export const CAPTION_KEY: Record<CoverageCaption, string> = {
  loading: "waves.archive_loading",
  empty: "waves.archive_empty",
  failed: "waves.failed",
}

/** Positions a floating label near `(x, y)` while flipping inside the plot bounds. */
export function tipStyle(
  x: number,
  y: number,
  plotWidth: number,
  contentPx: number,
  gap = 12
): { left?: number; right?: number; top?: number; bottom?: number } {
  const flipX = plotWidth > 0 && x > plotWidth - 200
  const flipY = contentPx > 0 && y > contentPx - 48
  return {
    ...(flipX
      ? { right: Math.max(4, plotWidth - x + gap) }
      : { left: x + gap }),
    ...(flipY
      ? { bottom: Math.max(4, contentPx - y + gap) }
      : { top: y + gap }),
  }
}

export function selectMode(event: {
  metaKey: boolean
  ctrlKey: boolean
  shiftKey: boolean
}): SelectMode {
  return event.shiftKey
    ? "range"
    : event.metaKey || event.ctrlKey
      ? "toggle"
      : "only"
}

export function rateText(rate: number): string {
  if (!Number.isFinite(rate) || rate <= 0) {
    return "—"
  }
  return Number.isInteger(rate) ? String(rate) : rate.toFixed(1)
}

export function stationCoords(
  station: Station | undefined
): { lat: number; lon: number } | null {
  if (
    !station ||
    typeof station.lat !== "number" ||
    typeof station.lon !== "number" ||
    !Number.isFinite(station.lat) ||
    !Number.isFinite(station.lon)
  ) {
    return null
  }
  return { lat: station.lat, lon: station.lon }
}

/** The drawn time range: a live window ends at the frame's now plus the time since it arrived. */
export function edgesOf(
  window: TimeWindow,
  frame: Frame | null,
  arrivedAt: number,
  clock: number
): Edges {
  if (window.kind === "live") {
    if (frame) {
      const elapsed =
        arrivedAt === 0 ? 0 : (performance.now() - arrivedAt) / 1000
      return liveEdgesAt(frame.now, elapsed, window.span_s)
    }
    return { left: clock - window.span_s, span: window.span_s }
  }
  return { left: window.t0, span: Math.max(window.t1 - window.t0, 1e-3) }
}

/**
 * Live scroll stays monotonic across small IPC delivery jitter: a right edge
 * less than 0.5 s behind the last one (`prev`) holds there, so a newly
 * arrived frame never steps the traces backwards. Null when it moves on.
 */
export function heldEdges(
  raw: Edges,
  prev: { span: number; right: number } | null
): Edges | null {
  const right = raw.left + raw.span
  if (
    prev &&
    prev.span === raw.span &&
    right < prev.right &&
    prev.right - right < 0.5
  ) {
    return { left: prev.right - raw.span, span: raw.span }
  }
  return null
}
