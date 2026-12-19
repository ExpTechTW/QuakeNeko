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
  /** CSS pixels from the plot's left edge. */
  x: number
}

export interface TimeStrip {
  /** Every tick inside the plot, left to right; majors are the gridlines. */
  lines: StripLine[]
  /** The clock labels kept. */
  clocks: PlacedX[]
  /** The dates kept, on the row under the clocks. */
  dates: PlacedX[]
  /** `UTC+8` / `UTC`, right-aligned at the end of the clock row. */
  zone: string
}

/** A clock label (`HH:MM:SS`, `HH:MM`); a date-like one (`11-08`, `2026-02`) is not. */
function isClock(label: string): boolean {
  return /^\d{2}:\d{2}/.test(label)
}

/**
 * The ticks of a frame on a plot `plotWidth` CSS pixels wide showing
 * `edges`, in the display zone `offsetSeconds` east of UTC. `charPx` is one
 * label character's width: `AXIS_CHAR_PX` at the compact 10 px, scaled with
 * the density's `--ui-font-micro`.
 */
export function timeStrip(
  ticks: readonly Tick[],
  edges: { left: number; span: number },
  plotWidth: number,
  opts: { offsetSeconds: number; charPx?: number; gapPx?: number }
): TimeStrip {
  const zone = zoneLabel(opts.offsetSeconds)
  const charPx = opts.charPx ?? AXIS_CHAR_PX
  const gapPx = opts.gapPx ?? AXIS_GAP_PX
  if (!(edges.span > 0) || !(plotWidth > 0)) {
    return { lines: [], clocks: [], dates: [], zone }
  }
  const lines: StripLine[] = []
  const majors: { t: number; x: number; label: string }[] = []
  for (const tick of ticks) {
    const x = ((tick.t - edges.left) / edges.span) * plotWidth
    if (!Number.isFinite(x) || x < -0.5 || x > plotWidth + 0.5) {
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
  const clocks = placeHorizontal(
    majors.map((tick) => ({ x: tick.x, text: tick.label })),
    { left: 0, right: plotWidth - reserve, charPx, gapPx }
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
  return {
    lines,
    clocks,
    dates: placeHorizontal(dates, {
      left: 0,
      right: plotWidth,
      charPx,
      gapPx,
    }),
    zone,
  }
}

/**
 * The CSS background that draws 1 px gridlines at `xs` (CSS pixels from the
 * box's left), each starting on a whole device pixel: one box per row instead
 * of a box per line. Null when there are none.
 */
export function gridBackground(
  xs: readonly number[],
  color: string,
  dpr = 1
): {
  backgroundImage: string
  backgroundSize: string
  backgroundPosition: string
  backgroundRepeat: string
} | null {
  const ratio = dpr > 0 && Number.isFinite(dpr) ? dpr : 1
  const at = xs.filter((x) => Number.isFinite(x) && x >= 0)
  if (at.length === 0) {
    return null
  }
  const line = `linear-gradient(${color}, ${color})`
  return {
    backgroundImage: at.map(() => line).join(", "),
    backgroundSize: "1px 100%",
    backgroundPosition: at
      .map((x) => `${Math.round(x * ratio) / ratio}px 0`)
      .join(", "),
    backgroundRepeat: "no-repeat",
  }
}
