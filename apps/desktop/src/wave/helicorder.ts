import type { Nslc, RowKind, Station, TimeWindow } from "@/engine/client.ts"
import type { Tick } from "@/engine/frame.ts"
import { zoneLabel } from "@/event/format.ts"
import { fill } from "@/i18n/fill.ts"
import { placeHorizontal, TICK_GAP_PX, type PlacedX } from "@/lib/chartAxis.ts"
import { fixedAt, toNslc } from "@/state/workspace.ts"
import { formatScale } from "./interact.ts"

/** A helicorder click puts its time this far from the wave window's left edge. */
export const WAVE_ANCHOR = 0.25

/** Smallest step whose labels are at least 14 px apart. The first line is always included. */
export function labelStep(lineHeightPx: number): number {
  if (!(lineHeightPx > 0)) {
    return Number.MAX_SAFE_INTEGER
  }
  return Math.max(1, Math.ceil(14 / lineHeightPx))
}

/** Time under the pointer: the line start plus a fraction of the line. */
export function lineTime(
  lineStart: number,
  fraction: number,
  lineS: number
): number {
  const clamped = Math.min(1, Math.max(0, fraction))
  return lineStart + clamped * lineS
}

/**
 * Time under a pointer at `fx`, `fy` (0..1 of the plot's width and height).
 * Lines share the height evenly; a pointer above or below the plot reads the
 * first or last line. Null without lines.
 */
export function pointerTime(
  lines: number[],
  lineS: number,
  fx: number,
  fy: number
): number | null {
  const count = lines.length
  if (
    count === 0 ||
    !(lineS > 0) ||
    !Number.isFinite(fx) ||
    !Number.isFinite(fy)
  ) {
    return null
  }
  const row = Math.min(count - 1, Math.max(0, Math.floor(fy * count)))
  const start = lines[row]
  return start === undefined ? null : lineTime(start, fx, lineS)
}

/** Now-line offset, extrapolated and kept inside the line. */
export function nowOffset(
  offsetS: number,
  elapsedS: number,
  lineS: number
): number {
  if (!(lineS > 0)) {
    return 0
  }
  const next = offsetS + elapsedS
  if (next <= 0) {
    return 0
  }
  if (next >= lineS) {
    return lineS
  }
  return next
}

/** Line count for a span, capped at 288. */
export function lineCount(spanHours: number, lineMinutes: number): number {
  const count = (spanHours * 60) / lineMinutes
  if (!Number.isFinite(count) || count <= 0) {
    return 1
  }
  return Math.min(288, Math.round(count))
}

/** Seconds the helicorder shows: the (capped) line count times the line length. */
export function heliSpanSeconds(
  spanHours: number,
  lineSeconds: number
): number {
  if (!(lineSeconds > 0)) {
    return 0
  }
  return lineCount(spanHours, lineSeconds / 60) * lineSeconds
}

/**
 * The helicorder's `end` after scrolling a quarter of its span: `-1` back,
 * `+1` forward. Scrolling from "follows now" starts at `now`; reaching `now`
 * follows now again (null), also when the clock has moved on by less than
 * half a step. Without a clock nothing moves.
 */
export function scrollEnd(
  end: number | null,
  now: number,
  spanS: number,
  direction: -1 | 1
): number | null {
  const base = end ?? now
  if (!Number.isFinite(base) || !(spanS > 0)) {
    return end
  }
  const step = spanS / 4
  const next = base + direction * step
  // `now` has moved on since the step back, so landing exactly on it is
  // unlikely: within half a step of now counts as back at now.
  if (Number.isFinite(now) && next >= now - step / 2) {
    return null
  }
  return next
}

/**
 * The fixed wave window a helicorder click or drag at `t` asks for: the wave
 * pane's span, `t` at `at` from the left edge, shifted back so it never ends
 * after `now`.
 */
export function windowAt(
  t: number,
  span: number,
  now: number,
  at = WAVE_ANCHOR
): TimeWindow | null {
  if (!Number.isFinite(t) || !(span > 0)) {
    return null
  }
  const t0 = t - at * span
  return fixedAt(t0, t0 + span, now)
}

/** One line's share of a time band, as fractions of the line (0..1). */
export interface BandSegment {
  line: number
  x0: number
  x1: number
}

/**
 * Where `[t0, t1]` falls on the helicorder: one segment per line it touches,
 * so a window that crosses a line break is drawn on both lines.
 */
export function bandSegments(
  lines: number[],
  lineS: number,
  t0: number,
  t1: number
): BandSegment[] {
  if (
    !(lineS > 0) ||
    !Number.isFinite(t0) ||
    !Number.isFinite(t1) ||
    !(t1 > t0)
  ) {
    return []
  }
  const segments: BandSegment[] = []
  lines.forEach((start, line) => {
    const a = Math.max(t0, start)
    const b = Math.min(t1, start + lineS)
    if (b > a) {
      segments.push({ line, x0: (a - start) / lineS, x1: (b - start) / lineS })
    }
  })
  return segments
}

/** The line holding `t` and its place on that line (0..1), or null when off the plot. */
export function markAt(
  lines: number[],
  lineS: number,
  t: number | null | undefined
): { line: number; x: number } | null {
  if (typeof t !== "number" || !Number.isFinite(t) || !(lineS > 0)) {
    return null
  }
  for (let line = 0; line < lines.length; line += 1) {
    const start = lines[line]
    if (start !== undefined && t >= start && t < start + lineS) {
      return { line, x: (t - start) / lineS }
    }
  }
  return null
}

/**
 * The channel the helicorder shows: the first selected wave row while
 * following the selection, else the chosen channel, else the first wave row.
 */
export function heliChannel(
  heli: { nslc: string | null; follow: boolean },
  selection: string[],
  rows: { nslc: string }[]
): string | null {
  const followed = heli.follow ? selection[0] : undefined
  return followed ?? heli.nslc ?? rows[0]?.nslc ?? null
}

/** `NET.STA LOC CHA`, without the location when it is empty: `TW.NACB BHZ`. */
export function channelText(key: string): string {
  const nslc = toNslc(key)
  if (!nslc) {
    return key
  }
  const station = `${nslc.net}.${nslc.sta}`
  return nslc.loc
    ? `${station} ${nslc.loc} ${nslc.cha}`
    : `${station} ${nslc.cha}`
}

/** First channel whose code ends in Z, or the first channel if none does. */
export function defaultChannel(stations: Station[]): Nslc | null {
  let first: Nslc | null = null
  for (const station of stations) {
    for (const channel of station.channels) {
      const nslc: Nslc = {
        net: station.id.net,
        sta: station.id.sta,
        loc: channel.loc,
        cha: channel.cha,
      }
      if (!first) {
        first = nslc
      }
      if (channel.cha.endsWith("Z")) {
        return nslc
      }
    }
  }
  return first
}

/** A minute tick on the helicorder's axis: its offset in the line and x on the plot. */
export interface MinuteLine {
  t: number
  major: boolean
  /** CSS pixels from the plot's left edge. */
  x: number
}

/**
 * The helicorder's minute axis on a plot `plotWidth` CSS pixels wide: every
 * tick of the line (`ticks[].t` in seconds from the line's start) as a line,
 * and the labels kept by the one collision filter (`placeHorizontal`,
 * docs/CHARTS.md 2.3), clear of the axis title that takes `reservePx` at the
 * right end.
 */
export function minuteAxis(
  ticks: readonly Tick[],
  lineS: number,
  plotWidth: number,
  opts: { charPx: number; reservePx: number; gapPx?: number }
): { lines: MinuteLine[]; labels: PlacedX[] } {
  if (!(lineS > 0) || !(plotWidth > 0)) {
    return { lines: [], labels: [] }
  }
  const lines: MinuteLine[] = []
  const items: { x: number; text: string }[] = []
  for (const tick of ticks) {
    const x = (tick.t / lineS) * plotWidth
    if (!Number.isFinite(x) || x < -0.5 || x > plotWidth + 0.5) {
      continue
    }
    lines.push({ t: tick.t, major: tick.major, x })
    if (tick.major && tick.label) {
      items.push({ x, text: tick.label })
    }
  }
  lines.sort((a, b) => a.x - b.x)
  items.sort((a, b) => a.x - b.x)
  const gapPx = opts.gapPx ?? TICK_GAP_PX
  return {
    lines,
    labels: placeHorizontal(items, {
      left: 0,
      right: plotWidth - opts.reservePx - gapPx,
      charPx: opts.charPx,
      gapPx,
    }),
  }
}

/**
 * The helicorder's metadata line (docs/CHARTS.md 2.1), the parts that are
 * known: the amplitude of a line with its unit and where traces are clipped
 * (the engine draws `±half` across one line and clips at three lines), or a
 * spectrogram's colour scale with its reference; the line period; the zone;
 * the filter.
 */
export function heliHeader(
  t: (key: string) => string,
  input: {
    kind: RowKind
    /** `helicorder.half`, in counts; null before a frame. */
    half: number | null
    /** A spectrogram's dB range; null when unknown. */
    db: { min: number; max: number } | null
    lineS: number
    offsetSeconds: number
    filter: string
  }
): string[] {
  const parts: string[] = []
  if (input.kind === "wave" && input.half !== null && input.half > 0) {
    parts.push(
      fill(t("heli.header_amplitude"), {
        half: formatScale(input.half),
        unit: t("status.counts"),
        clip: formatScale(3 * input.half),
      })
    )
  }
  if (input.kind === "spectrogram") {
    const range =
      input.db && Number.isFinite(input.db.min) && Number.isFinite(input.db.max)
        ? ` ${fill(t("wave.spectro_db_range"), {
            min: String(Math.round(input.db.min)),
            max: String(Math.round(input.db.max)),
          })}`
        : ""
    parts.push(`${t("wave.spectro_db_ref")}${range}`)
  }
  if (input.lineS > 0) {
    parts.push(fill(t("heli.header_line"), { n: String(input.lineS / 60) }))
  }
  parts.push(zoneLabel(input.offsetSeconds))
  if (input.filter !== "") {
    parts.push(input.filter)
  }
  return parts
}
