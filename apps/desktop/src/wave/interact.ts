import type { Frame, Row, Tick } from "@/engine/frame.ts"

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

/** A box zoom must cover this much time and this many CSS pixels (Swarm). */
export const BOX_MIN_S = 0.5
export const BOX_MIN_PX = 4
/** A pick marker this close to the pointer is the one under it. */
export const HIT_PX = 8

/**
 * The range a left-drag zooms to. Times may arrive in either order. The drag
 * has to cover half a second and 4 CSS pixels, otherwise it is not a box.
 */
export function boxZoomRange(
  startTime: number,
  endTime: number,
  startX: number,
  endX: number
): { t0: number; t1: number } | null {
  if (
    !Number.isFinite(startTime) ||
    !Number.isFinite(endTime) ||
    !(Math.abs(endX - startX) >= BOX_MIN_PX) ||
    !(Math.abs(endTime - startTime) >= BOX_MIN_S)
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
export function sampleValue(
  frame: Frame,
  row: Row,
  time: number
): number | null {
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

const SCALE_UNITS = [
  [1e9, "G"],
  [1e6, "M"],
  [1e3, "k"],
] as const

function shortNumber(value: number): string {
  return Math.abs(value) >= 99.5
    ? value.toFixed(0)
    : String(Number(value.toPrecision(2)))
}

/**
 * A row's scale in at most five characters for the label column: two
 * significant digits with a k / M / G suffix, so `3520` reads `3.5k`.
 */
export function formatScale(value: number): string {
  if (!Number.isFinite(value)) {
    return "—"
  }
  const abs = Math.abs(value)
  if (abs === 0) {
    return "0"
  }
  for (const [unit, suffix] of SCALE_UNITS) {
    if (abs >= unit * 0.9995) {
      return `${shortNumber(value / unit)}${suffix}`
    }
  }
  if (abs < 0.01) {
    return value.toExponential(1)
  }
  return shortNumber(value)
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

/**
 * Width of one character of a time-axis label (10 px mono), rounded up: SF
 * Mono advances 6.2 px and Menlo 6.0. The default 5.8 of
 * {@link keptTickLabels} is narrower than the real glyphs, so kept labels
 * touched (`03:44:0003:44:25`).
 */
export const AXIS_CHAR_PX = 6.5
/** Clear space kept between two time-axis labels. */
export const AXIS_GAP_PX = 8
/** A time-axis label starts this far right of its tick line (`left-1`). */
export const AXIS_LABEL_INSET_PX = 4

export interface TimeAxisTick {
  t: number
  major: boolean
  /** Percent of the plot width from its left edge. */
  at: number
  label: string
  showLabel: boolean
}

/**
 * The frame's ticks placed on a plot `plotWidth` CSS pixels wide showing
 * `edges`. The engine spaces its labels for the axis width the page sends,
 * but a frame can carry more labels than fit (one made for another width, or
 * still in flight after a span change), so labels that would land on the
 * previous one, or run past the plot's right edge, are hidden. Tick lines
 * stay.
 */
export function timeAxisTicks(
  ticks: Tick[],
  edges: { left: number; span: number },
  plotWidth: number
): TimeAxisTick[] {
  if (!(edges.span > 0)) {
    return []
  }
  const placed = ticks.flatMap((tick) => {
    const at = ((tick.t - edges.left) / edges.span) * 100
    if (!Number.isFinite(at) || at < 0 || at > 100) {
      return []
    }
    const label = tick.label ?? ""
    const x = (at / 100) * plotWidth + AXIS_LABEL_INSET_PX
    const fits = x + label.length * AXIS_CHAR_PX <= plotWidth
    return [{ tick, at, label, x, fits }]
  })
  const keep =
    plotWidth > 0
      ? keptTickLabels(
          placed.map((item) => ({
            x: item.x,
            text: item.fits ? item.label : "",
          })),
          AXIS_CHAR_PX,
          AXIS_GAP_PX
        )
      : placed.map(() => false)
  return placed.map((item, index) => ({
    t: item.tick.t,
    major: item.tick.major,
    at: item.at,
    label: item.label,
    showLabel: keep[index] === true,
  }))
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

/** The pick fields a placement needs (a `WaveMark` from `marks.ts` fits). */
export interface PlacedPick {
  id: string
  nslc: string
  phase: string
  time: number
  owner: "current" | "other" | "unassociated"
}

export type MarkerPlacement<P extends PlacedPick = PlacedPick> =
  | {
      kind: "pick"
      pick: P
      leftPercent: number
      /** Filled on the channel the pick was made on, outlined on the others. */
      ink: "filled" | "outlined"
    }
  | {
      kind: "arrival"
      phase: string
      time: number
      leftPercent: number
      /** False next to the current event's pick of the same phase (within 1 s). */
      showLabel: boolean
    }

/**
 * The station's picks (`picks`, every owner) and the row's theoretical
 * arrivals whose time falls inside `[left, left + span]`, picks first.
 */
export function markerLayout<P extends PlacedPick>(
  row: Row,
  picks: P[],
  edges: { left: number; span: number }
): MarkerPlacement<P>[] {
  if (row.mode === "xy" || !(edges.span > 0)) {
    return []
  }
  const right = edges.left + edges.span
  const placed: MarkerPlacement<P>[] = []
  for (const pick of picks) {
    if (!inside(pick.time, edges.left, right)) {
      continue
    }
    placed.push({
      kind: "pick",
      pick,
      leftPercent: percent(pick.time, edges.left, edges.span),
      ink: pick.nslc === row.label ? "filled" : "outlined",
    })
  }
  for (const arrival of row.arrivals) {
    if (!inside(arrival.time, edges.left, right)) {
      continue
    }
    const nearPick = picks.some(
      (pick) =>
        pick.owner === "current" &&
        pick.phase === arrival.phase &&
        Math.abs(pick.time - arrival.time) <= 1
    )
    placed.push({
      kind: "arrival",
      phase: arrival.phase,
      time: arrival.time,
      leftPercent: percent(arrival.time, edges.left, edges.span),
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

/** `up` / `down` / anything else, whatever case the engine used. */
export function polarityOf(text: string): "Up" | "Down" | "Unknown" {
  const value = text.trim().toLowerCase()
  if (value === "up" || value === "u" || value === "c" || value === "+") {
    return "Up"
  }
  if (value === "down" || value === "d" || value === "-") {
    return "Down"
  }
  return "Unknown"
}

/** The marker label: `P▲`, `P▼2`, `S`, `S1`. The weight shows when above 0. */
export function pickLabel(
  phase: string,
  polarity: string,
  weight: number
): string {
  const sense = polarityOf(polarity)
  const arrow = sense === "Up" ? "▲" : sense === "Down" ? "▼" : ""
  const suffix =
    Number.isFinite(weight) && weight > 0 ? String(Math.round(weight)) : ""
  return `${phase}${arrow}${suffix}`
}

/** The visible span is wide enough for the whole caption, including padding. */
export function captionFits(
  visibleFraction: number,
  plotWidthPx: number,
  text: string
): boolean {
  return visibleFraction * plotWidthPx >= text.length * 11 + 16
}
