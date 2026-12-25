import type { Tick } from "@/engine/frame.ts"
import { zoneLabel } from "@/event/format.ts"
import { dateLabel, placeHorizontal, type PlacedX } from "@/lib/chartAxis.ts"
import { AXIS_CHAR_PX, AXIS_GAP_PX } from "./interact.ts"

/**
 * The wave pane's time axis (docs/CHARTS.md 2.3): the engine spaces its ticks
 * on round clock steps for the axis width the page sends; this places them
 * on the plot. Every major tick is a gridline through the rows; its clock
 * label is centred under it, or starts or ends at it near an edge, through
 * the one collision filter (`placeHorizontal`). The zone is written once at
 * the right end of the clock row, and the date on a row of its own, under the
 * first tick and under each tick where the axis crosses local midnight. A
 * frame can carry more labels than fit (one made for another width, or still
 * in flight after a span change): those are dropped, and their lines stay.
 */

/** One tick line on the plot. */
export interface StripLine {
  t: number
  major: boolean
  /** CSS pixels from the strip's origin. */
  x: number
}

/** A label on the strip, with its tick's time. */
export interface StripLabel extends PlacedX {
  t: number
}

export interface TimeStrip {
  /**
   * CSS pixels from the strip's origin to the plot's left edge, on a whole
   * device pixel. Every x here counts from the origin, so what is drawn at
   * them goes into one box moved left by `shift`.
   */
  shift: number
  /** Every tick inside the plot, left to right; majors are the gridlines. */
  lines: StripLine[]
  /** The clock labels kept. */
  clocks: StripLabel[]
  /** The dates kept, on the row under the clocks. */
  dates: StripLabel[]
  /** `UTC+8` / `UTC`, right-aligned at the end of the clock row. */
  zone: string
}

/** A clock label (`HH:MM:SS`, `HH:MM`); a date-like one (`11-08`, `2026-02`) is not. */
function isClock(label: string): boolean {
  return /^\d{2}:\d{2}/.test(label)
}

/**
 * The origin a live strip counts from: the last whole multiple of the span
 * before the left edge. It stays put for a whole span, and a tick's x with
 * it, so a step of the live window changes `shift` and nothing else.
 */
export function liveOrigin(edges: { left: number; span: number }): number {
  return Math.floor(edges.left / edges.span) * edges.span
}

/**
 * The ticks of a frame on a plot `plotWidth` CSS pixels wide showing
 * `edges`, in the display zone `offsetSeconds` east of UTC. `charPx` is one
 * label character's width: `AXIS_CHAR_PX` at the compact 10 px, scaled with
 * the density's `--ui-font-micro`. `origin` is the time x counts from: the
 * plot's left edge unless given.
 */
export function timeStrip(
  ticks: readonly Tick[],
  edges: { left: number; span: number },
  plotWidth: number,
  opts: {
    offsetSeconds: number
    charPx?: number
    gapPx?: number
    origin?: number
    dpr?: number
  }
): TimeStrip {
  const zone = zoneLabel(opts.offsetSeconds)
  const charPx = opts.charPx ?? AXIS_CHAR_PX
  const gapPx = opts.gapPx ?? AXIS_GAP_PX
  if (!(edges.span > 0) || !(plotWidth > 0)) {
    return { shift: 0, lines: [], clocks: [], dates: [], zone }
  }
  const origin = opts.origin ?? edges.left
  const pxAt = (t: number) => ((t - origin) / edges.span) * plotWidth
  const shift = snapPx(pxAt(edges.left), opts.dpr ?? 1)
  const lines: StripLine[] = []
  const majors: { t: number; x: number; label: string }[] = []
  for (const tick of ticks) {
    const x = pxAt(tick.t)
    if (!Number.isFinite(x) || x < shift - 0.5 || x > shift + plotWidth + 0.5) {
      continue
    }
    lines.push({ t: tick.t, major: tick.major, x })
    if (tick.major) {
      majors.push({ t: tick.t, x, label: tick.label ?? "" })
    }
  }
  lines.sort((a, b) => a.x - b.x)
  majors.sort((a, b) => a.x - b.x)
  // The zone keeps the end of the clock row to itself.
  const reserve = zone.length * charPx + gapPx
  const timeOf = new Map(majors.map((tick) => [tick.x, tick.t]))
  const place = (items: { x: number; text: string }[], right: number) =>
    placeHorizontal(items, { left: shift, right, charPx, gapPx }).map(
      (label) => ({ ...label, t: timeOf.get(label.x) ?? label.x })
    )
  const clocks = place(
    majors.map((tick) => ({ x: tick.x, text: tick.label })),
    shift + (plotWidth - reserve)
  )
  const dates: { x: number; text: string }[] = []
  let previous: string | null = null
  for (const tick of majors) {
    if (!isClock(tick.label)) {
      continue
    }
    const date = dateLabel(tick.t, opts.offsetSeconds)
    if (date !== previous) {
      dates.push({ x: tick.x, text: date })
    }
    previous = date
  }
  return { shift, lines, clocks, dates: place(dates, shift + plotWidth), zone }
}

/** `px` moved to the nearest whole device pixel. */
function snapPx(px: number, dpr: number): number {
  const ratio = dpr > 0 && Number.isFinite(dpr) ? dpr : 1
  return Math.round(px * ratio) / ratio
}

/**
 * Where the 1 px gridlines of the major ticks go: their time and their left
 * edge, on a whole device pixel. A tick left of the plot's left edge at
 * `shift` has none.
 */
export function gridLines(
  lines: readonly { t: number; major: boolean; x: number }[],
  dpr: number,
  shift = 0
): { t: number; left: number }[] {
  return lines
    .filter((line) => line.major && line.x >= shift)
    .map((line) => ({ t: line.t, left: snapPx(line.x, dpr) }))
}

/**
 * The runs of rows with a time axis from `first` to `last`: a gridline is one
 * box down each run, and breaks where a spectrum or a particle-motion row has
 * its own grid.
 */
export function timeRowRuns(
  rows: readonly { mode: string }[],
  first: number,
  last: number
): { first: number; count: number }[] {
  const runs: { first: number; count: number }[] = []
  const end = Math.min(rows.length - 1, last)
  for (let index = Math.max(0, first); index <= end; index += 1) {
    if (rows[index]?.mode === "xy") {
      continue
    }
    const run = runs[runs.length - 1]
    if (run && run.first + run.count === index) {
      run.count += 1
    } else {
      runs.push({ first: index, count: 1 })
    }
  }
  return runs
}
