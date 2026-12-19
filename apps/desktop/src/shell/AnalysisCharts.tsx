import { useCallback, useEffect, useRef } from "react"

import {
  linearTicks,
  logTicks,
  maxTicksFor,
  placeHorizontal,
  placeVertical,
  placeVerticalRanked,
  TICK_GAP_PX,
  timeTicks,
  type Tick,
} from "@/lib/chartAxis.ts"
import { useDocumentDensity } from "@/lib/density.ts"
import {
  SCALE_RING,
  scaleNeedsRing,
  type ScaleStyle,
} from "@/lib/intensityScale.ts"
import { hexRgba, token, tokenCss, type ThemeName } from "@/lib/tokens.ts"
import {
  canvasFont,
  fontStack,
  uiFontPx,
  type FontKind,
  type UiFontSize,
} from "@/lib/uiFont.ts"
import { cn } from "cn"
import {
  formatPlain,
  type AmplitudePanel,
  type ChartPanel,
  type ChartPeak,
  type ClassBand,
  type CurveColor,
  type HusidPanel,
  type LpgmPanel,
  type SpectrumPanel,
  type TimeAxis,
  type TriaxialPanel,
} from "./analysisView.ts"

/**
 * The analysis charts, drawn by one set of functions for the window's
 * canvases and the share image (`analysisShareImage.ts`), to the chart
 * standard (docs/CHARTS.md): what a chart shows comes from its panel in the
 * view model (`analysisView.ts`), its colours from the theme's tokens
 * (`analysisPalette`), its ticks from `lib/chartAxis.ts`, its type from the
 * page's font stacks at the sizes the caller's `ChartFonts` gives (the
 * page's density in the window, fixed sizes in the image).
 */

/** Each chart's canvas height in the window, in CSS pixels; the share image keeps their proportions. */
export const CHART_HEIGHT_PX = {
  triaxial: 236,
  amplitude: 152,
  fourier: 290,
  response: 290,
  engineering: 270,
} as const

/** The analysis views' colours for one theme, from the page's tokens. */
export interface AnalysisPalette {
  /** The page behind the panels (the share image's background). */
  page: string
  /** A panel and the charts on it. */
  panel: string
  /** A raised surface: a neutral badge, a table cell. */
  raised: string
  /** A panel's outline. */
  line: string
  /** Gridlines (`--chart-grid`). */
  grid: string
  /** Minor log gridlines: the grid at half opacity. */
  gridMinor: string
  /** Axis lines, plot frames and zero lines (`--chart-axis`). */
  axis: string
  text: string
  muted: string
  /** The waveform ink and a single series. */
  wave: string
  ns: string
  ew: string
  ud: string
  /** A resultant drawn with the components (`--foreground`, 2 px). */
  horizontal: string
  /** Reference lines and their labels. */
  reference: string
  /** The fill under a scalar series (~10 %). */
  area: string
  /** Husid's D₅₋₉₅ window. */
  window: string
  /** The 1.5 px ring of a class mark below 3:1 on its surface. */
  ring: string
  /** Selection and the brand: picture chrome only, never data. */
  accent: string
  /** Text on `accent`. */
  accentText: string
  ok: string
  warn: string
  /** The opacity of a class band's scale colour (at most 8 %). */
  bandAlpha: number
}

/**
 * The theme's analysis colours, all tokens of `src/index.css`. The window's
 * charts and the share image both draw with this, so a theme looks the same
 * in both.
 */
export function analysisPalette(theme: ThemeName): AnalysisPalette {
  return {
    page: token(theme, "--background"),
    panel: token(theme, "--panel"),
    raised: token(theme, "--raised"),
    line: token(theme, "--border"),
    grid: token(theme, "--chart-grid"),
    gridMinor: tokenCss(theme, "--chart-grid", 0.5),
    axis: token(theme, "--chart-axis"),
    text: token(theme, "--foreground"),
    muted: token(theme, "--muted-foreground"),
    wave: token(theme, "--trace"),
    ns: token(theme, "--comp-ns"),
    ew: token(theme, "--comp-ew"),
    ud: token(theme, "--comp-ud"),
    horizontal: token(theme, "--foreground"),
    reference: token(theme, "--muted-foreground"),
    area: tokenCss(theme, "--foreground", 0.1),
    window: tokenCss(theme, "--foreground", 0.06),
    ring: tokenCss(theme, "--foreground", SCALE_RING.alpha),
    accent: token(theme, "--accent"),
    accentText: token(theme, "--accent-foreground"),
    ok: token(theme, "--ok"),
    warn: token(theme, "--warn"),
    bandAlpha: 0.08,
  }
}

/** `#rrggbb` at `alpha`, as a canvas colour; anything else as written. */
export function withAlpha(color: string, alpha: number): string {
  const rgba = hexRgba(color)
  if (!rgba) {
    return color
  }
  const byte = (v: number) => Math.round(v * 255)
  return `rgba(${byte(rgba[0])}, ${byte(rgba[1])}, ${byte(rgba[2])}, ${alpha})`
}

export function curveColor(pal: AnalysisPalette, color: CurveColor): string {
  switch (color) {
    case "ns":
      return pal.ns
    case "ew":
      return pal.ew
    case "ud":
      return pal.ud
    case "horizontal":
      return pal.horizontal
    case "trace":
      return pal.wave
  }
}

/** The type a chart's labels use: CSS pixels and a canvas font per semantic size. */
export interface ChartFonts {
  px: (size: UiFontSize) => number
  font: (size: UiFontSize, kind: FontKind, weight?: number) => string
}

/** The window's type: the page's density (`--ui-font-*`), read at each draw. */
const WINDOW_FONTS: ChartFonts = {
  px: uiFontPx,
  font: (size, kind, weight) => canvasFont(size, fontStack(kind), weight),
}

/** `text` cut with an ellipsis to fit `maxWidth` in the context's font. */
export function fitText(
  ctx: CanvasRenderingContext2D,
  text: string,
  maxWidth: number
): string {
  if (ctx.measureText(text).width <= maxWidth) {
    return text
  }
  let lo = 0
  let hi = text.length
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1
    if (ctx.measureText(`${text.slice(0, mid)}…`).width <= maxWidth) {
      lo = mid
    } else {
      hi = mid - 1
    }
  }
  return lo > 0 ? `${text.slice(0, lo)}…` : ""
}

interface Rect {
  x: number
  y: number
  w: number
  h: number
}

/** The sizes one draw lays out with, from the caller's type. */
interface Metrics {
  fonts: ChartFonts
  /** One line of micro text. */
  line: number
  /** The title's line. */
  titleLine: number
  /** One tick-label character (mono micro), measured. */
  charPx: number
  /** A y tick label's height, for the collision filter. */
  labelH: number
}

function metrics(ctx: CanvasRenderingContext2D, fonts: ChartFonts): Metrics {
  const micro = fonts.px("micro")
  ctx.font = fonts.font("micro", "mono")
  const measured = ctx.measureText("0000000000").width / 10
  return {
    fonts,
    line: Math.ceil(micro * 1.4),
    titleLine: Math.ceil(fonts.px("sm") * 1.45),
    charPx: Math.max(micro * 0.55, measured || micro * 0.65),
    labelH: Math.ceil(micro * 1.2),
  }
}

const crisp = (v: number) => Math.round(v) + 0.5

function hLine(
  ctx: CanvasRenderingContext2D,
  x0: number,
  x1: number,
  y: number
) {
  ctx.beginPath()
  ctx.moveTo(x0, crisp(y))
  ctx.lineTo(x1, crisp(y))
  ctx.stroke()
}

function vLine(
  ctx: CanvasRenderingContext2D,
  x: number,
  y0: number,
  y1: number
) {
  ctx.beginPath()
  ctx.moveTo(crisp(x), y0)
  ctx.lineTo(crisp(x), y1)
  ctx.stroke()
}

function frameRect(
  ctx: CanvasRenderingContext2D,
  r: Rect,
  pal: AnalysisPalette
) {
  ctx.strokeStyle = pal.axis
  ctx.lineWidth = 1
  ctx.setLineDash([])
  ctx.strokeRect(
    crisp(r.x),
    crisp(r.y),
    Math.round(r.x + r.w) - Math.round(r.x),
    Math.round(r.y + r.h) - Math.round(r.y)
  )
}

/**
 * Text on a plate of the panel's colour, so a label inside the plot reads
 * over data, gridlines and dashed references alike; aligned by the
 * context's current `textAlign` and `textBaseline`.
 */
function plateText(
  ctx: CanvasRenderingContext2D,
  text: string,
  x: number,
  y: number,
  color: string,
  pal: AnalysisPalette,
  m: Metrics
) {
  const w = ctx.measureText(text).width
  const align = ctx.textAlign
  const left =
    align === "right" || align === "end"
      ? x - w
      : align === "center"
        ? x - w / 2
        : x
  const baseline = ctx.textBaseline
  const top =
    baseline === "middle"
      ? y - m.line / 2
      : baseline === "top" || baseline === "hanging"
        ? y - 1
        : y - m.line + 2
  ctx.fillStyle = withAlpha(pal.panel, 0.85)
  ctx.fillRect(left - 3, top, w + 6, m.line)
  ctx.fillStyle = color
  ctx.fillText(text, x, y)
}

/** The title and the metadata line under it (section 2.1); the y below them. */
function drawHeading(
  ctx: CanvasRenderingContext2D,
  w: number,
  title: string,
  meta: string,
  pal: AnalysisPalette,
  m: Metrics
): number {
  ctx.textAlign = "left"
  ctx.textBaseline = "top"
  ctx.font = m.fonts.font("sm", "sans", 600)
  ctx.fillStyle = pal.text
  ctx.fillText(fitText(ctx, title, w - 4), 2, 1)
  let y = 1 + m.titleLine
  if (meta) {
    ctx.font = m.fonts.font("micro", "sans")
    ctx.fillStyle = pal.muted
    ctx.fillText(fitText(ctx, meta, w - 4), 2, y)
  }
  y += m.line
  return y
}

interface LegendItem {
  label: string
  color: string
}

/** The legend row above the plot (section 2.5): 14 × 2 px keys, labels in text colour. */
function drawLegend(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  maxW: number,
  items: readonly LegendItem[],
  pal: AnalysisPalette,
  m: Metrics
) {
  ctx.font = m.fonts.font("micro", "sans")
  ctx.textAlign = "left"
  ctx.textBaseline = "middle"
  const cy = y + m.line / 2
  let lx = x
  for (const item of items) {
    const w = 18 + ctx.measureText(item.label).width
    if (lx + w > x + maxW) {
      break
    }
    ctx.fillStyle = item.color
    ctx.fillRect(lx, Math.round(cy) - 1, 14, 2)
    ctx.fillStyle = pal.text
    ctx.fillText(item.label, lx + 18, cy)
    lx += w + 14
  }
}

/**
 * The rotated y-axis title left of the tick labels, centred on the plot; a
 * title longer than the plot runs on down into the empty corner under the
 * gutter, to `floor` at most, before it is shortened.
 */
function drawYTitle(
  ctx: CanvasRenderingContext2D,
  text: string,
  x: number,
  plot: Rect,
  floor: number,
  pal: AnalysisPalette,
  m: Metrics
) {
  ctx.save()
  ctx.font = m.fonts.font("micro", "sans")
  const top = plot.y - 4
  const shown = fitText(ctx, text, Math.max(plot.h + 8, floor - top))
  const half = ctx.measureText(shown).width / 2
  const center = Math.max(plot.y + plot.h / 2, top + half)
  ctx.translate(x, center)
  ctx.rotate(-Math.PI / 2)
  ctx.textAlign = "center"
  ctx.textBaseline = "middle"
  ctx.fillStyle = pal.muted
  ctx.fillText(shown, 0, 0)
  ctx.restore()
}

/** The widest of `labels` in the mono tick font. */
function labelWidth(
  ctx: CanvasRenderingContext2D,
  labels: readonly string[],
  m: Metrics
): number {
  ctx.font = m.fonts.font("micro", "mono")
  return labels.reduce((w, s) => Math.max(w, ctx.measureText(s).width), 0)
}

/** The left gutter: the rotated title, the tick labels (at least `minChars` wide). */
function gutter(
  ctx: CanvasRenderingContext2D,
  labels: readonly string[],
  minChars: number,
  m: Metrics
): number {
  return (
    4 + m.line + Math.max(minChars * m.charPx, labelWidth(ctx, labels, m)) + 6
  )
}

/** Horizontal gridlines at `ys`, inside `plot`. */
function drawHGrid(
  ctx: CanvasRenderingContext2D,
  ys: readonly number[],
  plot: Rect,
  color: string
) {
  ctx.strokeStyle = color
  ctx.lineWidth = 1
  ctx.setLineDash([])
  for (const y of ys) {
    if (y > plot.y + 0.5 && y < plot.y + plot.h - 0.5) {
      hLine(ctx, plot.x, plot.x + plot.w, y)
    }
  }
}

/** Vertical gridlines at `xs`, from `top` to `bottom`. */
function drawVGrid(
  ctx: CanvasRenderingContext2D,
  xs: readonly number[],
  plot: Rect,
  top: number,
  bottom: number,
  color: string
) {
  ctx.strokeStyle = color
  ctx.lineWidth = 1
  ctx.setLineDash([])
  for (const x of xs) {
    if (x > plot.x + 0.5 && x < plot.x + plot.w - 0.5) {
      vLine(ctx, x, top, bottom)
    }
  }
}

/**
 * The y tick labels that fit, right-aligned left of the plot, reaching at
 * most `overhang` px past its top and bottom (0 for stacked strips, whose
 * labels must not meet their neighbours').
 */
function drawYLabels(
  ctx: CanvasRenderingContext2D,
  ticks: readonly { y: number; text: string }[],
  plot: Rect,
  pal: AnalysisPalette,
  m: Metrics,
  overhang = 3
) {
  const kept = placeVertical(ticks, {
    top: plot.y - overhang,
    bottom: plot.y + plot.h + overhang,
    heightPx: m.labelH,
  })
  ctx.font = m.fonts.font("micro", "mono")
  ctx.fillStyle = pal.muted
  ctx.textAlign = "right"
  ctx.textBaseline = "middle"
  for (const label of kept) {
    ctx.fillText(label.text, plot.x - 4, label.center)
  }
}

/** The x tick labels that fit, under the plot; `reserveRight` keeps the axis end free. */
function drawXLabels(
  ctx: CanvasRenderingContext2D,
  ticks: readonly { x: number; text: string }[],
  plot: Rect,
  y: number,
  reserveRight: number,
  pal: AnalysisPalette,
  m: Metrics
) {
  const kept = placeHorizontal(ticks, {
    left: plot.x - 2,
    right: plot.x + plot.w + 2 - reserveRight,
    charPx: m.charPx,
  })
  ctx.font = m.fonts.font("micro", "mono")
  ctx.fillStyle = pal.muted
  ctx.textAlign = "left"
  ctx.textBaseline = "top"
  for (const label of kept) {
    ctx.fillText(label.text, label.left, y)
  }
}

/** The clock axis of a time chart: tick positions and labels, the zone at the end. */
function timeAxis(time: TimeAxis, plot: Rect, m: Metrics) {
  const dur = Math.max(time.durationS, 1e-3)
  const axis = timeTicks(time.startEpoch, time.startEpoch + dur, {
    lengthPx: plot.w,
    offsetSeconds: time.offsetSeconds,
    charPx: m.charPx,
  })
  return {
    zone: axis.zone,
    ticks: axis.ticks.map((tick) => ({
      x: plot.x + ((tick.epoch - time.startEpoch) / dur) * plot.w,
      text: tick.label,
      date: tick.date,
    })),
  }
}

/** The height under a time chart's plot: the clock row and the date row. */
function timeAxisHeight(m: Metrics): number {
  return 2 * m.line + 4
}

/**
 * Draws a time axis's labels under the plot: the clocks, the zone written
 * once at the end of their row, and on the row below the date under the
 * first tick and under any tick where the axis crosses midnight.
 */
function drawTimeLabels(
  ctx: CanvasRenderingContext2D,
  axis: ReturnType<typeof timeAxis>,
  plot: Rect,
  pal: AnalysisPalette,
  m: Metrics
) {
  const y = plot.y + plot.h + 3
  ctx.font = m.fonts.font("micro", "mono")
  ctx.fillStyle = pal.muted
  ctx.textAlign = "right"
  ctx.textBaseline = "top"
  ctx.fillText(axis.zone, plot.x + plot.w, y)
  const zoneW = ctx.measureText(axis.zone).width
  drawXLabels(ctx, axis.ticks, plot, y, zoneW + TICK_GAP_PX + 2, pal, m)
  const dates = axis.ticks.flatMap((tick) =>
    tick.date ? [{ x: tick.x, text: tick.date }] : []
  )
  drawXLabels(ctx, dates, plot, y + m.line, 0, pal, m)
}

/** The ringed marker of a peak and its label inside the plot, away from the edges (section 2.6). */
function drawPeak(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  peak: ChartPeak,
  plot: Rect,
  pal: AnalysisPalette,
  m: Metrics
) {
  ctx.setLineDash([])
  ctx.beginPath()
  ctx.arc(x, y, 4, 0, Math.PI * 2)
  ctx.fillStyle = curveColor(pal, peak.color)
  ctx.fill()
  ctx.strokeStyle = pal.panel
  ctx.lineWidth = 2
  ctx.stroke()
  if (!peak.label) {
    return
  }
  ctx.font = m.fonts.font("micro", "mono", 600)
  ctx.textBaseline = "middle"
  ctx.textAlign = "left"
  const w = ctx.measureText(peak.label).width
  const inset = 6
  const onLeft = x > plot.x + plot.w / 2
  const want = onLeft ? x - 9 - w : x + 9
  const tx = Math.max(
    plot.x + inset,
    Math.min(plot.x + plot.w - inset - w, want)
  )
  // Off the curve: above a marker in the plot's upper half (a maximum's
  // neighbours lie below it), below one in the lower half; level with the
  // marker when that side has no room.
  const half = m.line / 2
  const minY = plot.y + half + 1
  const maxY = plot.y + plot.h - half - 1
  const upper = y < plot.y + plot.h / 2
  const away = upper ? y - 6 - half : y + 6 + half
  const ty =
    away >= minY && away <= maxY ? away : Math.max(minY, Math.min(maxY, y))
  plateText(ctx, peak.label, tx, ty, pal.text, pal, m)
}

/** A polyline of `values` against `xs`, skipping non-finite points. */
function strokeSeries(
  ctx: CanvasRenderingContext2D,
  n: number,
  xAt: (i: number) => number,
  yAt: (i: number) => number | null
) {
  ctx.beginPath()
  let started = false
  for (let i = 0; i < n; i += 1) {
    const y = yAt(i)
    if (y === null || !Number.isFinite(y)) {
      started = false
      continue
    }
    const x = xAt(i)
    if (started) {
      ctx.lineTo(x, y)
    } else {
      ctx.moveTo(x, y)
      started = true
    }
  }
  ctx.stroke()
}

/** A reference line (section 2.7): 1.5 px, 6 on / 4 off, muted. */
function referenceStroke(ctx: CanvasRenderingContext2D, pal: AnalysisPalette) {
  ctx.strokeStyle = pal.reference
  ctx.lineWidth = 1.5
  ctx.setLineDash([6, 4])
}

/** A class band's fill at the palette's band opacity (at most 8 %). */
export function bandTint(style: ScaleStyle, pal: AnalysisPalette): string {
  return withAlpha(style.bg, pal.bandAlpha)
}

/** The bands' fills, under the data (section 2.8). */
function drawBandFills(
  ctx: CanvasRenderingContext2D,
  bands: readonly ClassBand[],
  plot: Rect,
  yMax: number,
  yOf: (v: number) => number,
  pal: AnalysisPalette
) {
  for (const band of bands) {
    const lo = Math.max(band.lo, 0)
    const hi = Math.min(band.hi, yMax)
    if (hi <= lo) {
      continue
    }
    ctx.fillStyle = bandTint(band.style, pal)
    ctx.fillRect(plot.x, yOf(hi), plot.w, yOf(lo) - yOf(hi))
  }
}

/** The values where a class starts or the classes stop, inside the plot. */
function bandBoundaries(
  bands: readonly ClassBand[],
  yMax: number
): { value: number; band: ClassBand | null }[] {
  const out: { value: number; band: ClassBand | null }[] = []
  for (const band of bands) {
    if (band.lo > 0 && band.lo < yMax) {
      out.push({ value: band.lo, band })
    }
  }
  const last = bands[bands.length - 1]
  if (
    last &&
    Number.isFinite(last.hi) &&
    last.hi < yMax &&
    !bands.some((b) => b.lo === last.hi)
  ) {
    out.push({ value: last.hi, band: null })
  }
  return out
}

/**
 * A scale's class marks over the data (sections 2.7, 2.8): at the plot's
 * right edge, each class's chip sits on the line where the class starts,
 * with that line's value beside it; the open top of the classes (PGA's
 * 80 gal) gets its value only, and a class starting at zero its chip at the
 * bottom. Crowded marks go through the collision filter, the class `peak`
 * is in first, then the boundary above it, then the higher classes; a line
 * whose label is dropped is not drawn (a reference line ends in its label),
 * the band fills still show every class. Draws the plot's frame between the
 * lines and the labels.
 */
function drawBandMarks(
  ctx: CanvasRenderingContext2D,
  bands: readonly ClassBand[],
  unit: string,
  plot: Rect,
  yMax: number,
  yOf: (v: number) => number,
  peak: number | null,
  pal: AnalysisPalette,
  m: Metrics
) {
  const h = m.line
  const items = [
    ...bandBoundaries(bands, yMax).map(({ value, band }) => ({
      at: value,
      line: true,
      y: yOf(value) - h / 2 - 1,
      band,
      value: `${formatPlain(value)}${unit ? ` ${unit}` : ""}`,
    })),
    ...bands
      .filter((band) => band.lo <= 0 && band.hi > 0)
      .map((band) => ({
        at: 0,
        line: false,
        y: plot.y + plot.h - h / 2 - 2,
        band: band as ClassBand | null,
        value: "",
      })),
  ].sort((a, b) => b.at - a.at)
  const home =
    peak === null
      ? undefined
      : items.find(
          (item) => item.band && peak >= item.band.lo && peak < item.band.hi
        )
  const above =
    peak === null
      ? undefined
      : items
          .filter((item) => item.line && item.at > peak)
          .reduce<(typeof items)[number] | undefined>(
            (best, item) => (best && best.at <= item.at ? best : item),
            undefined
          )
  const ranked = [
    ...(home ? [home] : []),
    ...(above && above !== home ? [above] : []),
    ...items.filter((item) => item !== home && item !== above),
  ]
  const kept = placeVerticalRanked(
    ranked.map((item) => ({ y: item.y, text: String(items.indexOf(item)) })),
    { top: plot.y + 1, bottom: plot.y + plot.h - 1, heightPx: h, gapPx: 1 }
  ).flatMap((label) => {
    const item = items[Number(label.text)]
    return item ? [{ item, center: label.center }] : []
  })

  referenceStroke(ctx, pal)
  for (const { item } of kept) {
    if (item.line) {
      hLine(ctx, plot.x, plot.x + plot.w, yOf(item.at))
    }
  }
  ctx.setLineDash([])
  frameRect(ctx, plot, pal)

  const right = plot.x + plot.w - 4
  for (const { item, center } of kept) {
    const chipW = item.band
      ? drawChip(
          ctx,
          right,
          center,
          h,
          item.band.style,
          item.band.label,
          pal,
          m
        )
      : 0
    if (item.value) {
      ctx.font = m.fonts.font("micro", "mono")
      ctx.textAlign = "right"
      ctx.textBaseline = "middle"
      plateText(
        ctx,
        item.value,
        right - chipW - (chipW > 0 ? 4 : 0),
        center,
        pal.reference,
        pal,
        m
      )
    }
  }
}

/**
 * A class chip in its scale colour, ringed where it is below 3:1 on the
 * panel (section 1.3); returns its width.
 */
function drawChip(
  ctx: CanvasRenderingContext2D,
  right: number,
  cy: number,
  h: number,
  style: ScaleStyle,
  label: string,
  pal: AnalysisPalette,
  m: Metrics
): number {
  ctx.font = m.fonts.font("micro", "mono", 700)
  const w = Math.max(h, ctx.measureText(label).width + 8)
  const x = right - w
  const y = cy - h / 2
  ctx.fillStyle = style.bg
  ctx.fillRect(x, y, w, h)
  if (scaleNeedsRing(style.bg, pal.panel)) {
    ctx.strokeStyle = pal.ring
    ctx.lineWidth = SCALE_RING.widthPx
    ctx.setLineDash([])
    ctx.strokeRect(x, y, w, h)
  }
  ctx.fillStyle = style.fg
  ctx.textAlign = "center"
  ctx.textBaseline = "middle"
  ctx.fillText(label, x + w / 2, cy + 0.5)
  return w
}

/** Fills the box and returns the metrics of this draw. */
function begin(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  pal: AnalysisPalette,
  fonts: ChartFonts
): Metrics {
  ctx.setLineDash([])
  ctx.fillStyle = pal.panel
  ctx.fillRect(0, 0, w, h)
  return metrics(ctx, fonts)
}

/** Three stacked strips (NS / EW / UD) on a shared symmetric scale and one clock axis. */
function drawTriaxial(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  p: TriaxialPanel,
  pal: AnalysisPalette,
  fonts: ChartFonts
) {
  const m = begin(ctx, w, h, pal, fonts)
  const head = drawHeading(ctx, w, p.title, p.meta, pal, m)
  const legendY = head
  const top = legendY + m.line + 4
  const bottom = h - timeAxisHeight(m)
  const gap = 3
  const stripH = Math.max(6, (bottom - top - gap * 2) / 3)
  // At least the strip's limits and zero; the collision filter thins them.
  const ticks = linearTicks(
    -p.yLimit,
    p.yLimit,
    Math.max(3, maxTicksFor(stripH, m.labelH * 2))
  ).ticks
  const left = gutter(
    ctx,
    ticks.map((t) => t.label),
    7,
    m
  )
  const plot: Rect = {
    x: left,
    y: top,
    w: Math.max(1, w - left - 12),
    h: bottom - top,
  }
  const dur = Math.max(p.time.durationS, 1e-3)
  const xOf = (t: number) => plot.x + (t / dur) * plot.w
  const axis = timeAxis(p.time, plot, m)

  drawLegend(
    ctx,
    plot.x,
    legendY,
    plot.w,
    p.rows.map((row) => ({
      label: row.label,
      color: curveColor(pal, row.color),
    })),
    pal,
    m
  )

  p.rows.forEach((row, r) => {
    const strip: Rect = {
      x: plot.x,
      y: top + r * (stripH + gap),
      w: plot.w,
      h: stripH,
    }
    const mid = strip.y + strip.h / 2
    const yOf = (v: number) => mid - (v / p.yLimit) * (strip.h / 2)
    drawHGrid(
      ctx,
      ticks.filter((t) => t.value !== 0).map((t) => yOf(t.value)),
      strip,
      pal.grid
    )
    drawVGrid(
      ctx,
      axis.ticks.map((t) => t.x),
      strip,
      strip.y,
      strip.y + strip.h,
      pal.grid
    )
    ctx.strokeStyle = pal.axis
    ctx.lineWidth = 1
    hLine(ctx, strip.x, strip.x + strip.w, mid)

    if (row.values.length > 1) {
      ctx.save()
      ctx.beginPath()
      ctx.rect(strip.x, strip.y, strip.w, strip.h)
      ctx.clip()
      ctx.strokeStyle = curveColor(pal, row.color)
      ctx.lineWidth = 1
      strokeSeries(
        ctx,
        row.values.length,
        (i) => xOf(p.t_s[i] ?? 0),
        (i) => yOf(row.values[i] ?? 0)
      )
      ctx.restore()
    }
    frameRect(ctx, strip, pal)
    if (row.peak) {
      drawPeak(ctx, xOf(row.peak.x), yOf(row.peak.y), row.peak, strip, pal, m)
    }
    drawYLabels(
      ctx,
      ticks.map((t) => ({ y: yOf(t.value), text: t.label })),
      strip,
      pal,
      m,
      0
    )
  })

  drawYTitle(ctx, p.yTitle, 4 + m.line / 2, plot, h - 2, pal, m)
  const last: Rect = {
    x: plot.x,
    y: top + 2 * (stripH + gap),
    w: plot.w,
    h: stripH,
  }
  drawTimeLabels(ctx, axis, last, pal, m)
}

/** One scalar series over a scale's classes (section 2.8), with its peak. */
function drawAmplitude(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  p: AmplitudePanel,
  pal: AnalysisPalette,
  fonts: ChartFonts
) {
  const m = begin(ctx, w, h, pal, fonts)
  const top = drawHeading(ctx, w, p.title, p.meta, pal, m) + 4
  const bottom = h - timeAxisHeight(m)
  const plotH = Math.max(1, bottom - top)
  const ticks = linearTicks(
    0,
    p.yMax,
    maxTicksFor(plotH, m.labelH * 2),
    p.integerTicks ? 1 : 0
  ).ticks
  const left = gutter(
    ctx,
    ticks.map((t) => t.label),
    7,
    m
  )
  const plot: Rect = {
    x: left,
    y: top,
    w: Math.max(1, w - left - 12),
    h: plotH,
  }
  const dur = Math.max(p.time.durationS, 1e-3)
  const xOf = (t: number) => plot.x + (t / dur) * plot.w
  const yOf = (v: number) =>
    plot.y + plot.h - (Math.min(Math.max(v, 0), p.yMax) / p.yMax) * plot.h
  const axis = timeAxis(p.time, plot, m)

  drawBandFills(ctx, p.bands, plot, p.yMax, yOf, pal)
  drawHGrid(
    ctx,
    ticks.map((t) => yOf(t.value)),
    plot,
    pal.grid
  )
  drawVGrid(
    ctx,
    axis.ticks.map((t) => t.x),
    plot,
    plot.y,
    plot.y + plot.h,
    pal.grid
  )

  if (p.values.length > 1) {
    ctx.save()
    ctx.beginPath()
    ctx.rect(plot.x, plot.y, plot.w, plot.h)
    ctx.clip()
    ctx.beginPath()
    ctx.moveTo(xOf(p.t_s[0] ?? 0), plot.y + plot.h)
    for (let i = 0; i < p.values.length; i += 1) {
      ctx.lineTo(xOf(p.t_s[i] ?? 0), yOf(p.values[i] ?? 0))
    }
    ctx.lineTo(xOf(p.t_s[p.values.length - 1] ?? 0), plot.y + plot.h)
    ctx.closePath()
    ctx.fillStyle = pal.area
    ctx.fill()
    ctx.strokeStyle = pal.wave
    ctx.lineWidth = 1.5
    strokeSeries(
      ctx,
      p.values.length,
      (i) => xOf(p.t_s[i] ?? 0),
      (i) => yOf(p.values[i] ?? 0)
    )
    ctx.restore()
  }

  drawBandMarks(
    ctx,
    p.bands,
    p.unit,
    plot,
    p.yMax,
    yOf,
    p.peak?.y ?? null,
    pal,
    m
  )

  if (p.note) {
    ctx.font = m.fonts.font("micro", "sans")
    ctx.textAlign = "left"
    ctx.textBaseline = "top"
    plateText(
      ctx,
      fitText(ctx, p.note, plot.w * 0.6),
      plot.x + 6,
      plot.y + 4,
      pal.muted,
      pal,
      m
    )
  }
  if (p.peak) {
    drawPeak(ctx, xOf(p.peak.x), yOf(p.peak.y), p.peak, plot, pal, m)
  }

  drawYLabels(
    ctx,
    ticks.map((t) => ({ y: yOf(t.value), text: t.label })),
    plot,
    pal,
    m
  )
  drawYTitle(ctx, p.yTitle, 4 + m.line / 2, plot, h - 2, pal, m)
  drawTimeLabels(ctx, axis, plot, pal, m)
}

/** A log axis's position function over `[lo, hi]` along `[a, b]` (`b` < `a` for y). */
function logScale(lo: number, hi: number, a: number, b: number) {
  const l0 = Math.log10(lo)
  const l1 = Math.log10(hi)
  return (v: number) =>
    a + ((Math.log10(Math.max(v, lo * 1e-3)) - l0) / (l1 - l0)) * (b - a)
}

/** A spectrum on a log x axis (log or linear y), legend above, peak labelled. */
function drawSpectrum(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  p: SpectrumPanel,
  pal: AnalysisPalette,
  fonts: ChartFonts
) {
  const m = begin(ctx, w, h, pal, fonts)
  const head = drawHeading(ctx, w, p.title, p.meta, pal, m)
  const legend = p.curves.length >= 2
  const top = head + (legend ? m.line : 0) + 6
  const bottom = h - (m.line * 2 + 4)
  const plotH = Math.max(1, bottom - top)
  const { xMin, xMax, yLo, yHi, yLog } = p

  let yTicks: Tick[]
  let yMinor: number[] = []
  if (yLog) {
    // 2 and 5 only with room to spare: a clamped end label would otherwise
    // knock out its neighbour and leave uneven gaps.
    const ticks = logTicks(yLo, yHi, plotH, m.labelH * 2)
    yTicks = ticks.major
    yMinor = ticks.minor
  } else {
    yTicks = linearTicks(yLo, yHi, maxTicksFor(plotH, m.labelH * 2.2)).ticks
  }
  const left = gutter(
    ctx,
    yTicks.map((t) => t.label),
    3,
    m
  )
  const plot: Rect = {
    x: left,
    y: top,
    w: Math.max(1, w - left - 14),
    h: plotH,
  }
  const xOf = logScale(xMin, xMax, plot.x, plot.x + plot.w)
  const yOf = yLog
    ? logScale(yLo, yHi, plot.y + plot.h, plot.y)
    : (v: number) => plot.y + plot.h - ((v - yLo) / (yHi - yLo)) * plot.h
  const xTicks = logTicks(xMin, xMax, plot.w, 4 * m.charPx + TICK_GAP_PX)

  if (legend) {
    drawLegend(
      ctx,
      plot.x,
      head,
      plot.w,
      p.curves.map((c) => ({
        label: c.label,
        color: curveColor(pal, c.color),
      })),
      pal,
      m
    )
  }

  drawVGrid(
    ctx,
    xTicks.minor.map(xOf),
    plot,
    plot.y,
    plot.y + plot.h,
    pal.gridMinor
  )
  drawHGrid(ctx, yMinor.map(yOf), plot, pal.gridMinor)
  drawVGrid(
    ctx,
    xTicks.major.map((t) => xOf(t.value)),
    plot,
    plot.y,
    plot.y + plot.h,
    pal.grid
  )
  drawHGrid(
    ctx,
    yTicks.map((t) => yOf(t.value)),
    plot,
    pal.grid
  )

  ctx.save()
  ctx.beginPath()
  ctx.rect(plot.x, plot.y, plot.w, plot.h)
  ctx.clip()
  for (const curve of p.curves) {
    ctx.strokeStyle = curveColor(pal, curve.color)
    ctx.lineWidth = curve.width
    strokeSeries(
      ctx,
      Math.min(p.x.length, curve.values.length),
      (i) => xOf(p.x[i] ?? xMin),
      (i) => {
        const xv = p.x[i] ?? 0
        const yv = curve.values[i] ?? 0
        if (xv < xMin || xv > xMax || (yLog && yv <= 0)) {
          return null
        }
        return yOf(yv)
      }
    )
  }
  ctx.restore()

  if (p.reference && p.reference.x >= xMin && p.reference.x <= xMax) {
    const rx = xOf(p.reference.x)
    referenceStroke(ctx, pal)
    vLine(ctx, rx, plot.y, plot.y + plot.h)
    ctx.setLineDash([])
    ctx.font = m.fonts.font("micro", "mono", 600)
    ctx.textBaseline = "top"
    ctx.textAlign = "left"
    const tw = ctx.measureText(p.reference.label).width
    const onLeft = rx + 5 + tw > plot.x + plot.w - 4
    const tx = onLeft ? Math.max(plot.x + 4, rx - 5 - tw) : rx + 5
    plateText(ctx, p.reference.label, tx, plot.y + 4, pal.text, pal, m)
  }
  frameRect(ctx, plot, pal)
  if (p.peak && p.peak.x >= xMin && p.peak.x <= xMax) {
    drawPeak(ctx, xOf(p.peak.x), yOf(p.peak.y), p.peak, plot, pal, m)
  }
  if (p.note) {
    ctx.font = m.fonts.font("micro", "sans")
    ctx.textAlign = "left"
    ctx.textBaseline = "top"
    plateText(
      ctx,
      fitText(ctx, p.note, plot.w - 12),
      plot.x + 6,
      plot.y + 4,
      pal.muted,
      pal,
      m
    )
  }

  drawYLabels(
    ctx,
    yTicks.map((t) => ({ y: yOf(t.value), text: t.label })),
    plot,
    pal,
    m
  )
  drawXLabels(
    ctx,
    xTicks.major.map((t) => ({ x: xOf(t.value), text: t.label })),
    plot,
    plot.y + plot.h + 3,
    0,
    pal,
    m
  )
  ctx.font = m.fonts.font("micro", "sans")
  ctx.fillStyle = pal.muted
  ctx.textAlign = "center"
  ctx.textBaseline = "top"
  ctx.fillText(
    fitText(ctx, p.xTitle, plot.w),
    plot.x + plot.w / 2,
    plot.y + plot.h + 3 + m.line
  )
  drawYTitle(ctx, p.yTitle, 4 + m.line / 2, plot, h - 2, pal, m)
}

/** Husid's cumulative Arias energy on the clock, with D₅, D₇₅, D₉₅ and the D₅₋₉₅ span. */
function drawHusid(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  p: HusidPanel,
  pal: AnalysisPalette,
  fonts: ChartFonts
) {
  const m = begin(ctx, w, h, pal, fonts)
  const top = drawHeading(ctx, w, p.title, p.meta, pal, m) + 6
  const bottom = h - timeAxisHeight(m)
  const plotH = Math.max(1, bottom - top)
  const ticks = linearTicks(0, 100, maxTicksFor(plotH, m.labelH * 2.2)).ticks
  const left = gutter(
    ctx,
    ticks.map((t) => t.label),
    3,
    m
  )
  const plot: Rect = {
    x: left,
    y: top,
    w: Math.max(1, w - left - 14),
    h: plotH,
  }
  const dur = Math.max(p.time.durationS, 1e-3)
  const xOf = (t: number) =>
    plot.x + (Math.min(Math.max(t, 0), dur) / dur) * plot.w
  const yOf = (pct: number) =>
    plot.y + plot.h - (Math.min(Math.max(pct, 0), 100) / 100) * plot.h
  const axis = timeAxis(p.time, plot, m)

  if (p.span && p.span.t1 > p.span.t0) {
    ctx.fillStyle = pal.window
    ctx.fillRect(
      xOf(p.span.t0),
      plot.y,
      xOf(p.span.t1) - xOf(p.span.t0),
      plot.h
    )
  }
  drawHGrid(
    ctx,
    ticks.map((t) => yOf(t.value)),
    plot,
    pal.grid
  )
  drawVGrid(
    ctx,
    axis.ticks.map((t) => t.x),
    plot,
    plot.y,
    plot.y + plot.h,
    pal.grid
  )

  if (p.values.length > 1) {
    ctx.save()
    ctx.beginPath()
    ctx.rect(plot.x, plot.y, plot.w, plot.h)
    ctx.clip()
    ctx.strokeStyle = pal.wave
    ctx.lineWidth = 1.5
    strokeSeries(
      ctx,
      p.values.length,
      (i) => xOf(p.t_s[i] ?? 0),
      (i) => yOf(p.values[i] ?? 0)
    )
    ctx.restore()
  }

  // D₅, D₇₅, D₉₅: reference lines, labels at the top in up to three rows.
  ctx.font = m.fonts.font("micro", "mono")
  ctx.textBaseline = "top"
  ctx.textAlign = "left"
  const rows: { left: number; right: number }[][] = [[], [], []]
  for (const mark of p.marks) {
    const x = xOf(mark.t)
    referenceStroke(ctx, pal)
    vLine(ctx, x, plot.y, plot.y + plot.h)
    ctx.setLineDash([])
    const tw = ctx.measureText(mark.label).width
    const tx =
      x + 4 + tw <= plot.x + plot.w - 4
        ? x + 4
        : Math.max(plot.x + 4, x - 4 - tw)
    const row = rows.findIndex((placed) =>
      placed.every((r) => tx > r.right + 6 || tx + tw < r.left - 6)
    )
    if (row < 0) {
      continue
    }
    rows[row]?.push({ left: tx, right: tx + tw })
    plateText(ctx, mark.label, tx, plot.y + 3 + row * m.line, pal.text, pal, m)
  }

  // The D₅–D₉₅ duration, a bracket near the bottom.
  if (p.span && p.span.t1 > p.span.t0) {
    const x0 = xOf(p.span.t0)
    const x1 = xOf(p.span.t1)
    const y = plot.y + plot.h - m.line / 2 - 4
    ctx.strokeStyle = pal.reference
    ctx.lineWidth = 1
    hLine(ctx, x0, x1, y)
    vLine(ctx, x0, y - 3, y + 3)
    vLine(ctx, x1, y - 3, y + 3)
    ctx.font = m.fonts.font("micro", "mono", 600)
    ctx.textBaseline = "bottom"
    ctx.textAlign = "left"
    const tw = ctx.measureText(p.span.label).width
    const tx = Math.max(
      plot.x + 4,
      Math.min(plot.x + plot.w - 4 - tw, (x0 + x1) / 2 - tw / 2)
    )
    plateText(ctx, p.span.label, tx, y - 2, pal.text, pal, m)
  }

  frameRect(ctx, plot, pal)
  drawYLabels(
    ctx,
    ticks.map((t) => ({ y: yOf(t.value), text: t.label })),
    plot,
    pal,
    m
  )
  drawYTitle(ctx, p.yTitle, 4 + m.line / 2, plot, h - 2, pal, m)
  drawTimeLabels(ctx, axis, plot, pal, m)
}

/** The LPGM Sva curve over the class 1–4 references, with the class reached. */
function drawLpgm(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  p: LpgmPanel,
  pal: AnalysisPalette,
  fonts: ChartFonts
) {
  const m = begin(ctx, w, h, pal, fonts)
  const top = drawHeading(ctx, w, p.title, p.meta, pal, m) + 6
  const bottom = h - (m.line * 2 + 4)
  const plotH = Math.max(1, bottom - top)
  const yTicks = linearTicks(
    0,
    p.yMax,
    maxTicksFor(plotH, m.labelH * 2.2)
  ).ticks
  const left = gutter(
    ctx,
    yTicks.map((t) => t.label),
    3,
    m
  )
  const plot: Rect = {
    x: left,
    y: top,
    w: Math.max(1, w - left - 14),
    h: plotH,
  }
  const xOf = (period: number) =>
    plot.x + ((period - p.pMin) / (p.pMax - p.pMin)) * plot.w
  const yOf = (v: number) =>
    plot.y + plot.h - (Math.min(Math.max(v, 0), p.yMax) / p.yMax) * plot.h
  const xTicks = linearTicks(
    p.pMin,
    p.pMax,
    maxTicksFor(plot.w, 4 * m.charPx + TICK_GAP_PX)
  ).ticks

  drawBandFills(ctx, p.bands, plot, p.yMax, yOf, pal)
  drawHGrid(
    ctx,
    yTicks.map((t) => yOf(t.value)),
    plot,
    pal.grid
  )
  drawVGrid(
    ctx,
    xTicks.map((t) => xOf(t.value)),
    plot,
    plot.y,
    plot.y + plot.h,
    pal.grid
  )
  if (p.periods.length > 1) {
    ctx.save()
    ctx.beginPath()
    ctx.rect(plot.x, plot.y, plot.w, plot.h)
    ctx.clip()
    ctx.strokeStyle = pal.wave
    ctx.lineWidth = 1.5
    strokeSeries(
      ctx,
      p.periods.length,
      (i) => xOf(p.periods[i] ?? p.pMin),
      (i) => yOf(p.sva[i] ?? 0)
    )
    ctx.restore()
  }
  drawBandMarks(
    ctx,
    p.bands,
    p.unit,
    plot,
    p.yMax,
    yOf,
    p.peak?.y ?? null,
    pal,
    m
  )
  if (p.peak) {
    drawPeak(ctx, xOf(p.peak.x), yOf(p.peak.y), p.peak, plot, pal, m)
  }
  drawYLabels(
    ctx,
    yTicks.map((t) => ({ y: yOf(t.value), text: t.label })),
    plot,
    pal,
    m
  )
  drawXLabels(
    ctx,
    xTicks.map((t) => ({ x: xOf(t.value), text: t.label })),
    plot,
    plot.y + plot.h + 3,
    0,
    pal,
    m
  )
  ctx.font = m.fonts.font("micro", "sans")
  ctx.fillStyle = pal.muted
  ctx.textAlign = "center"
  ctx.textBaseline = "top"
  ctx.fillText(
    fitText(ctx, p.xTitle, plot.w),
    plot.x + plot.w / 2,
    plot.y + plot.h + 3 + m.line
  )
  drawYTitle(ctx, p.yTitle, 4 + m.line / 2, plot, h - 2, pal, m)
}

/**
 * Draws `panel` into the `w`×`h` box at the context's origin: the one
 * drawing of each analysis chart, for the window and the share image.
 */
export function drawChartPanel(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  panel: ChartPanel,
  pal: AnalysisPalette,
  fonts: ChartFonts
) {
  switch (panel.kind) {
    case "triaxial":
      drawTriaxial(ctx, w, h, panel, pal, fonts)
      return
    case "amplitude":
      drawAmplitude(ctx, w, h, panel, pal, fonts)
      return
    case "spectrum":
      drawSpectrum(ctx, w, h, panel, pal, fonts)
      return
    case "husid":
      drawHusid(ctx, w, h, panel, pal, fonts)
      return
    case "lpgm":
      drawLpgm(ctx, w, h, panel, pal, fonts)
      return
  }
}

function setupCanvas(canvas: HTMLCanvasElement): {
  ctx: CanvasRenderingContext2D
  w: number
  h: number
} | null {
  const rect = canvas.getBoundingClientRect()
  if (rect.width < 10 || rect.height < 10) {
    return null
  }
  const dpr = window.devicePixelRatio || 1
  const pw = Math.round(rect.width * dpr)
  const ph = Math.round(rect.height * dpr)
  if (canvas.width !== pw || canvas.height !== ph) {
    canvas.width = pw
    canvas.height = ph
  }
  const ctx = canvas.getContext("2d")
  if (!ctx) {
    return null
  }
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0)
  ctx.clearRect(0, 0, rect.width, rect.height)
  return { ctx, w: rect.width, h: rect.height }
}

/**
 * One analysis chart in the window: the panel drawn at the canvas's size
 * with the page's theme and density, again on resize.
 */
export function AnalysisChart({
  panel,
  dark,
  height,
  className,
}: {
  panel: ChartPanel
  dark: boolean
  /** The canvas's height in CSS pixels (`CHART_HEIGHT_PX`). */
  height: number
  className?: string
}) {
  const ref = useRef<HTMLCanvasElement | null>(null)
  const draw = useCallback(() => {
    const canvas = ref.current
    if (!canvas) {
      return
    }
    const g = setupCanvas(canvas)
    if (!g) {
      return
    }
    drawChartPanel(
      g.ctx,
      g.w,
      g.h,
      panel,
      analysisPalette(dark ? "dark" : "light"),
      WINDOW_FONTS
    )
  }, [panel, dark])
  // The labels' type is the page's density: draw again when it changes.
  const density = useDocumentDensity()

  useEffect(() => {
    draw()
    const el = ref.current
    if (!el) {
      return undefined
    }
    const ro = new ResizeObserver(() => draw())
    ro.observe(el)
    return () => ro.disconnect()
  }, [draw, density])

  return (
    <canvas
      ref={ref}
      role="img"
      aria-label={panel.title}
      data-analysis-chart={panel.id}
      className={cn("block w-full", className)}
      style={{ height }}
    />
  )
}
