import type { Frame, Row } from "@/engine/frame.ts"

export const MIN_SPAN_S = 0.05
export const MAX_SPAN_S = 400 * 86400

export function clampSpan(span: number): number {
  if (!Number.isFinite(span)) {
    return 120
  }
  return Math.min(MAX_SPAN_S, Math.max(MIN_SPAN_S, span))
}

/** Shifts a view back so it ends at or before `now`, keeping its span. */
export function clampEdgesToNow(
  edges: { left: number; span: number },
  now: number
): { left: number; span: number } {
  if (!Number.isFinite(now) || edges.left + edges.span <= now) {
    return edges
  }
  return { left: now - edges.span, span: edges.span }
}

/**
 * A Shift-drag in Monitor. Times may arrive in either order. The drag has to
 * cover a second and 4 CSS pixels, otherwise it is not a selection.
 */
export function analyzeSelection(
  startTime: number,
  endTime: number,
  startX: number,
  endX: number
): { t0: number; t1: number } | null {
  if (
    !Number.isFinite(startTime) ||
    !Number.isFinite(endTime) ||
    !(Math.abs(endX - startX) >= 4) ||
    !(Math.abs(endTime - startTime) >= 1)
  ) {
    return null
  }
  return {
    t0: Math.min(startTime, endTime),
    t1: Math.max(startTime, endTime),
  }
}

/** The row under a pointer height, or null outside the rows. */
export function rowAt(
  y: number,
  top: number,
  height: number,
  rows: number
): number | null {
  if (!(height > 0) || rows <= 0 || y < top || y >= top + height) {
    return null
  }
  return Math.min(rows - 1, Math.floor(((y - top) / height) * rows))
}

/** Moves the window by `delta` seconds. Positive delta looks later. */
export function panBy(
  left: number,
  span: number,
  delta: number
): { left: number; span: number } {
  return { left: left + delta, span }
}

/** Station code and channel from `NET.STA.LOC.CHA`. */
export function rowParts(label: string): { station: string; channel: string } {
  const parts = label.split(".")
  if (parts.length < 2) {
    return { station: label, channel: "" }
  }
  return {
    station: parts[1] || label,
    channel: parts[parts.length - 1] || "",
  }
}

/** `TW.NACB..BHZ` becomes `NACB BHZ`. */
export function rowLabel(label: string): string {
  const { station, channel } = rowParts(label)
  if (!channel) {
    return station
  }
  return `${station} ${channel}`
}

/**
 * Value at `time` from the frame. Columns use the midpoint of the lo/hi pair.
 * Polyline points are seconds relative to `frame.t0`.
 */
export function sampleValue(frame: Frame, row: Row, time: number): number | null {
  if (row.mode === "spectrogram" || row.mode === "xy") {
    return null
  }
  if (row.mode === "polyline") {
    let best: number | null = null
    let bestDist = Infinity
    const target = time - frame.t0
    for (let i = 0; i < row.count; i += 1) {
      const t = row.samples[i * 2]
      const value = row.samples[i * 2 + 1]
      if (!Number.isFinite(t) || !Number.isFinite(value)) {
        continue
      }
      const dist = Math.abs(t - target)
      if (dist < bestDist) {
        bestDist = dist
        best = value
      }
    }
    return best
  }
  if (!Number.isFinite(frame.dt) || frame.dt === 0) {
    return null
  }
  const index = Math.floor(time / frame.dt) - frame.k0
  if (index < 0 || index >= row.count) {
    return null
  }
  const lo = row.samples[index * 2]
  const hi = row.samples[index * 2 + 1]
  if (!Number.isFinite(lo) || !Number.isFinite(hi)) {
    return null
  }
  return (lo + hi) / 2
}

export function formatValue(value: number): string {
  if (!Number.isFinite(value)) {
    return "—"
  }
  const abs = Math.abs(value)
  if (abs >= 1000 || (abs > 0 && abs < 0.01)) {
    return value.toExponential(2)
  }
  return value.toFixed(2)
}

/**
 * Which tick labels fit on one line. `x` is the label's left edge in pixels.
 * A label that would land on the previous kept label is dropped.
 */
export function keptTickLabels(
  ticks: { x: number; text: string }[],
  charPx = 5.8,
  gapPx = 2
): boolean[] {
  const keep: boolean[] = []
  let right = Number.NEGATIVE_INFINITY
  for (const tick of ticks) {
    if (tick.text === "") {
      keep.push(false)
      continue
    }
    const width = tick.text.length * charPx
    if (tick.x >= right + gapPx) {
      keep.push(true)
      right = tick.x + width
    } else {
      keep.push(false)
    }
  }
  return keep
}

/** `HH:MM:SS` from an epoch plus a fixed offset. No wall clock. */
export function formatClock(epoch: number, offsetSeconds: number): string {
  if (!Number.isFinite(epoch)) {
    return "—"
  }
  const whole = Math.floor(epoch + offsetSeconds)
  const sod = ((whole % 86400) + 86400) % 86400
  const h = Math.floor(sod / 3600)
  const m = Math.floor((sod % 3600) / 60)
  const s = sod % 60
  const pad = (n: number) => (n < 10 ? `0${n}` : String(n))
  return `${pad(h)}:${pad(m)}:${pad(s)}`
}

/** Live right edge is the frame's now plus seconds since the frame arrived. */
export function liveEdgesAt(
  now: number,
  elapsedS: number,
  span: number
): { left: number; span: number } {
  const width = clampSpan(span)
  const right = now + elapsedS
  return { left: right - width, span: width }
}

export type CoverageCaption = "loading" | "empty" | "failed"

/** Held and awaiting draw nothing. */
export function coverageCaption(state: string): CoverageCaption | null {
  if (state === "loading" || state === "empty" || state === "failed") {
    return state
  }
  return null
}

export interface MarkerPlacement {
  kind: "pick" | "arrival"
  phase: string
  leftPercent: number
  polarity: string
  showLabel: boolean
}

/** Marks whose time falls inside `[left, left + span]`. */
export function markerLayout(
  row: Row,
  edges: { left: number; span: number }
): MarkerPlacement[] {
  if (row.mode === "xy" || !(edges.span > 0)) {
    return []
  }
  const right = edges.left + edges.span
  const placed: MarkerPlacement[] = []
  for (const pick of row.picks) {
    if (!inside(pick.time, edges.left, right)) {
      continue
    }
    placed.push({
      kind: "pick",
      phase: pick.phase,
      leftPercent: percent(pick.time, edges.left, edges.span),
      polarity: pick.polarity,
      showLabel: true,
    })
  }
  for (const arrival of row.arrivals) {
    if (!inside(arrival.time, edges.left, right)) {
      continue
    }
    const nearPick = row.picks.some(
      (pick) =>
        pick.phase === arrival.phase && Math.abs(pick.time - arrival.time) <= 1
    )
    placed.push({
      kind: "arrival",
      phase: arrival.phase,
      leftPercent: percent(arrival.time, edges.left, edges.span),
      polarity: "",
      showLabel: !nearPick,
    })
  }
  return placed
}

function inside(time: number, left: number, right: number): boolean {
  return Number.isFinite(time) && time >= left && time <= right
}

function percent(time: number, left: number, span: number): number {
  return ((time - left) / span) * 100
}

/** The pick closest to `time`, when it is within `maxPixels` on screen. */
export function nearestPick(
  row: Row,
  time: number,
  pixelsPerSecond: number,
  maxPixels = 12
): Row["picks"][number] | null {
  if (!(pixelsPerSecond > 0) || !Number.isFinite(time)) {
    return null
  }
  const limit = maxPixels / pixelsPerSecond
  let best: Row["picks"][number] | null = null
  let bestDist = Infinity
  for (const pick of row.picks) {
    const dist = Math.abs(pick.time - time)
    if (dist < bestDist) {
      best = pick
      bestDist = dist
    }
  }
  if (!best || bestDist > limit) {
    return null
  }
  return best
}

/** The visible span is wide enough for the whole caption, including padding. */
export function captionFits(
  visibleFraction: number,
  plotWidthPx: number,
  text: string
): boolean {
  return visibleFraction * plotWidthPx >= text.length * 11 + 16
}
