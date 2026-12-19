import {
  linearTicks,
  logTicks,
  maxTicksFor,
  MONO_CHAR_EM,
  placeHorizontal,
  placeVertical,
  TICK_GAP_PX,
  type Tick,
} from "@/lib/chartAxis.ts"

/**
 * Where an XY row (spectra or particle motion) puts its plot, ticks and
 * labels, to the chart standard (docs/CHARTS.md): pure functions of the
 * row's size and the page's micro type size, so that the WebGL and Canvas 2D
 * renderers draw the curve, `XyGrid` the grid and `XyChrome` the labels from
 * the same layout.
 * This module reads no stylesheet (the e2e specs import it in Node): callers
 * pass `uiFontPx("micro")`.
 */

export type XyKind = "spectra" | "particle"

/** Spectra whose labelled plot would be shorter than this put their x tick labels on the axis title's line. */
export const SPECTRA_PLOT_MIN_PX = 24

/** Particle squares smaller than this label only the outermost ticks. */
export const PARTICLE_TICK_MIN_PX = 100

/**
 * Particle squares smaller than this give their x tick labels the line
 * under the square and put the x title beside it.
 */
export const PARTICLE_MIN_SIDE_PX = 40

/** Room left of a particle square that holds the title and metadata as a block. */
export const META_SIDE_PX = 150

export interface XyScale {
  xMin: number
  xMax: number
  yMin: number
  yMax: number
  xLog: boolean
}

/** CSS pixels inside one row band. `top` is from the top of that band. */
export interface PlotRect {
  left: number
  top: number
  width: number
  height: number
}

/** The type sizes a layout is built from, in CSS pixels. */
export interface XyMetrics {
  /** One line of micro text. */
  line: number
  /** One monospace tick-label character. */
  charPx: number
  /** A tick label's height, for the collision filter. */
  labelH: number
}

export function xyMetrics(microPx: number): XyMetrics {
  const px = microPx > 0 ? microPx : 10
  return {
    line: Math.ceil(px * 1.4),
    charPx: px * MONO_CHAR_EM,
    labelH: Math.ceil(px * 1.2),
  }
}

/** Where an xy row's plot goes and how its axes are labelled. */
export interface XyLayout {
  kind: XyKind
  rect: PlotRect
  metrics: XyMetrics
  /** `ends`: only the outermost labelled ticks, for a short axis. */
  xTicks: "full" | "ends"
  yTicks: "full" | "ends"
  /**
   * Too short for a row of x tick labels and an x title under the plot:
   * spectra put their end labels on the x title's line; particle motion
   * keeps them under the square and puts the x title beside it.
   */
  compact: boolean
  /**
   * The title and metadata: one line at the top of the row (`header`), or a
   * block left of a particle square when the row is wide (`side`).
   */
  meta: "header" | "side"
}

const EMPTY: PlotRect = { left: 0, top: 0, width: 0, height: 0 }

/** The left gutter of a spectrum: dB labels such as `−120`. */
function spectraGutter(m: XyMetrics): number {
  return Math.max(44, Math.ceil(10 + 5 * m.charPx))
}

/** Room each side of a particle square for labels such as `−7500`. */
function particleGutter(m: XyMetrics): number {
  return Math.ceil(10 + 6 * m.charPx)
}

function particleSquare(
  rowWidth: number,
  rowHeight: number,
  top: number,
  bottom: number,
  gutter: number
): PlotRect {
  const room = Math.max(0, rowHeight - top - bottom)
  const side = Math.max(0, Math.min(room, rowWidth - 2 * gutter))
  return {
    left: (rowWidth - side) / 2,
    top: top + (room - side) / 2,
    width: side,
    height: side,
  }
}

/**
 * Spectra span the row inside a gutter for the dB labels, under a header
 * line (the y title, which names the quantity and unit, then the metadata)
 * and over a row of frequency labels and the x title. Particle motion uses a
 * centred square, so East and North share one scale, with the y title above
 * it and the x labels and title under it; its title and metadata go left of
 * the square when there is room, else on a header line above.
 */
export function xyLayout(
  kind: XyKind,
  rowWidth: number,
  rowHeight: number,
  microPx: number
): XyLayout {
  const m = xyMetrics(microPx)
  if (!(rowWidth > 0) || !(rowHeight > 0)) {
    return {
      kind,
      rect: EMPTY,
      metrics: m,
      xTicks: "ends",
      yTicks: "ends",
      compact: true,
      meta: "header",
    }
  }
  if (kind === "particle") {
    const gutter = particleGutter(m)
    const titleTop = m.line + 6
    const bottom = 2 * m.line + 4
    const first = particleSquare(rowWidth, rowHeight, titleTop, bottom, gutter)
    const meta =
      (rowWidth - first.width) / 2 - gutter - 12 >= META_SIDE_PX
        ? "side"
        : "header"
    const top = meta === "header" ? titleTop + m.line : titleTop
    const labelled = particleSquare(rowWidth, rowHeight, top, bottom, gutter)
    if (labelled.width >= PARTICLE_MIN_SIDE_PX) {
      const ends = labelled.width < PARTICLE_TICK_MIN_PX ? "ends" : "full"
      return {
        kind,
        rect: labelled,
        metrics: m,
        xTicks: ends,
        yTicks: ends,
        compact: false,
        meta,
      }
    }
    const compactTop = top - 2
    return {
      kind,
      rect: particleSquare(rowWidth, rowHeight, compactTop, m.line + 4, gutter),
      metrics: m,
      xTicks: "ends",
      yTicks: "ends",
      compact: true,
      meta,
    }
  }
  const left = spectraGutter(m)
  const right = 12
  const width = Math.max(0, rowWidth - left - right)
  const top = m.line + 6
  const bottom = 2 * m.line + 4
  const labelled = rowHeight - top - bottom
  if (labelled >= SPECTRA_PLOT_MIN_PX) {
    return {
      kind,
      rect: { left, top, width, height: labelled },
      metrics: m,
      xTicks: "full",
      yTicks: "full",
      compact: false,
      meta: "header",
    }
  }
  const compactTop = m.line + 4
  return {
    kind,
    rect: {
      left,
      top: compactTop,
      width,
      height: Math.max(0, rowHeight - compactTop - (m.line + 2)),
    },
    metrics: m,
    xTicks: "ends",
    yTicks: "ends",
    compact: true,
    meta: "header",
  }
}

/** The plot rectangle of {@link xyLayout}. */
export function xyPlotRect(
  kind: XyKind,
  rowWidth: number,
  rowHeight: number,
  microPx: number
): PlotRect {
  return xyLayout(kind, rowWidth, rowHeight, microPx).rect
}

/** 0 at `xMin` (left), 1 at `xMax` (right). Log10 when `xLog`. */
export function xFraction(value: number, scale: XyScale): number | null {
  if (scale.xLog) {
    if (!(value > 0) || !(scale.xMin > 0) || !(scale.xMax > scale.xMin)) {
      return null
    }
    const start = Math.log10(scale.xMin)
    const span = Math.log10(scale.xMax) - start
    return (Math.log10(value) - start) / span
  }
  const span = scale.xMax - scale.xMin
  if (!Number.isFinite(value) || !(span > 0)) {
    return null
  }
  return (value - scale.xMin) / span
}

/** 0 at `yMin` (bottom), 1 at `yMax` (top). */
export function yFraction(value: number, scale: XyScale): number | null {
  const span = scale.yMax - scale.yMin
  if (!Number.isFinite(value) || !(Math.abs(span) > 0)) {
    return null
  }
  return (value - scale.yMin) / span
}

/** `[x, y]` in the row's CSS pixels, or null when the value has no place on the axes. */
export function xyToPixel(
  x: number,
  y: number,
  rect: PlotRect,
  scale: XyScale
): [number, number] | null {
  const fx = xFraction(x, scale)
  const fy = yFraction(y, scale)
  if (fx === null || fy === null) {
    return null
  }
  return [rect.left + fx * rect.width, rect.top + (1 - fy) * rect.height]
}

/** Inverse of the plot mapping. Null when the pointer is outside the plot. */
export function xyFromPointer(
  localX: number,
  localY: number,
  rect: PlotRect,
  scale: XyScale
): { x: number; y: number } | null {
  if (!(rect.width > 0) || !(rect.height > 0)) {
    return null
  }
  const fx = (localX - rect.left) / rect.width
  const fromTop = (localY - rect.top) / rect.height
  if (fx < 0 || fx > 1 || fromTop < 0 || fromTop > 1) {
    return null
  }
  const x = scale.xLog
    ? 10 **
      (Math.log10(scale.xMin) +
        fx * (Math.log10(scale.xMax) - Math.log10(scale.xMin)))
    : scale.xMin + fx * (scale.xMax - scale.xMin)
  const y = scale.yMin + (1 - fromTop) * (scale.yMax - scale.yMin)
  if (!Number.isFinite(x) || !Number.isFinite(y)) {
    return null
  }
  return { x, y }
}

/** The ticks of one XY plot: where the gridlines go and what the labels say. */
export interface XyTicks {
  x: Tick[]
  /** Log minor ticks (the 2–9 of each decade left unlabelled), for the grid only. */
  xMinor: number[]
  y: Tick[]
}

/**
 * Ticks from the shared rules (docs/CHARTS.md 2.3): a spectrum's frequency
 * axis is log (decades, plus 2 and 5 when there is room, minor 2–9), its dB
 * axis linear; particle motion has the same nice linear ticks on both axes,
 * which share one scale.
 */
export function xyTicks(scale: XyScale, layout: XyLayout): XyTicks {
  const { rect, metrics: m } = layout
  if (!(rect.width > 0) || !(rect.height > 0)) {
    return { x: [], xMinor: [], y: [] }
  }
  // At least three, so that a short axis whose labels shrink to its two
  // ends still has two ends to label (two would often give one tick).
  const most = (length: number, spacing: number) =>
    Math.max(3, maxTicksFor(length, spacing))
  if (layout.kind === "particle") {
    const spacing = Math.max(6 * m.charPx + TICK_GAP_PX, m.labelH * 2.2)
    const ticks = linearTicks(
      scale.xMin,
      scale.xMax,
      most(rect.width, spacing)
    ).ticks
    return { x: ticks, xMinor: [], y: ticks }
  }
  const y = linearTicks(
    scale.yMin,
    scale.yMax,
    most(rect.height, m.labelH * 2.2)
  ).ticks
  if (scale.xLog) {
    const log = logTicks(
      scale.xMin,
      scale.xMax,
      rect.width,
      4 * m.charPx + TICK_GAP_PX
    )
    return { x: log.major, xMinor: log.minor, y }
  }
  const x = linearTicks(
    scale.xMin,
    scale.xMax,
    maxTicksFor(rect.width, 6 * m.charPx + TICK_GAP_PX)
  ).ticks
  return { x, xMinor: [], y }
}

/** The lowest and highest of `ticks`, so a short axis still says its range. */
function endTicks(ticks: Tick[]): Tick[] {
  if (ticks.length <= 2) {
    return ticks
  }
  const first = ticks[0]
  const last = ticks[ticks.length - 1]
  return first && last ? [first, last] : ticks
}

export interface AxisTickMark {
  text: string
  /**
   * CSS pixels from the row's left where the label is anchored: an x label
   * starts, is centred on or ends at it (`anchor`); a y label ends at it.
   */
  x: number
  /** CSS pixels from the row's top: an x label's top, a y label's centre. */
  y: number
  anchor: "start" | "middle" | "end"
}

/**
 * The tick labels drawn, placed through the shared collision filter
 * (`placeHorizontal` / `placeVertical`). A short axis labels its two
 * outermost ticks rather than none. X labels sit under the plot (on the x
 * title's line in a compact spectrum); y labels end just left of it.
 */
export function axisTickMarks(
  ticks: XyTicks,
  axis: "x" | "y",
  layout: XyLayout,
  scale: XyScale,
  rowWidth: number
): AxisTickMark[] {
  const { rect, metrics: m } = layout
  if (!(rect.width > 0) || !(rect.height > 0)) {
    return []
  }
  if (axis === "x") {
    const source = layout.xTicks === "ends" ? endTicks(ticks.x) : ticks.x
    const items = source.flatMap((tick) => {
      const fraction = xFraction(tick.value, scale)
      return fraction === null || fraction < -1e-6 || fraction > 1 + 1e-6
        ? []
        : [{ x: rect.left + fraction * rect.width, text: tick.label }]
    })
    // A particle square's labels may spread into the gutters beside it; a
    // spectrum's stay clear of the dB labels.
    const reach = layout.kind === "particle" ? particleGutter(m) : 2
    const top = rect.top + rect.height + (layout.compact ? 2 : 3)
    return placeHorizontal(items, {
      left: Math.max(0, rect.left - reach),
      right: Math.min(rowWidth, rect.left + rect.width + reach),
      charPx: m.charPx,
    }).map((label) => {
      const width = label.text.length * m.charPx
      const anchor: AxisTickMark["anchor"] =
        Math.abs(label.left - label.x) < 0.5
          ? "start"
          : Math.abs(label.left + width - label.x) < 0.5
            ? "end"
            : "middle"
      return { text: label.text, x: label.x, y: top, anchor }
    })
  }
  const source = layout.yTicks === "ends" ? endTicks(ticks.y) : ticks.y
  const items = source.flatMap((tick) => {
    const fraction = yFraction(tick.value, scale)
    return fraction === null || fraction < -1e-6 || fraction > 1 + 1e-6
      ? []
      : [{ y: rect.top + (1 - fraction) * rect.height, text: tick.label }]
  })
  // A spectrum's labels may reach a little past the plot; a particle
  // square's and a compact spectrum's stay inside its height, clear of the
  // titles above and the labels below.
  const overhang = layout.kind === "particle" || layout.compact ? 0 : 3
  const h = m.labelH
  const top = rect.top - overhang
  const bottom = rect.top + rect.height + overhang
  const toMark = (text: string, center: number): AxisTickMark => ({
    text,
    x: rect.left - 4,
    y: center,
    anchor: "end",
  })
  const placed = placeVertical(items, { top, bottom, heightPx: h })
  const [upper, lower] = [...items].sort((a, b) => a.y - b.y)
  if (layout.yTicks !== "ends" || items.length !== 2 || placed.length === 2) {
    return placed.map((label) => toMark(label.text, label.center))
  }
  // Two end labels too tall for the plot side by side: the upper one keeps
  // its place and the lower one hangs below its tick, at most a label's
  // height away. A compact spectrum has the gutter of its x label line for
  // it (its x labels start at the plot's left edge).
  if (!upper || !lower) {
    return placed.map((label) => toMark(label.text, label.center))
  }
  const room =
    layout.kind === "spectra" && layout.compact
      ? rect.top + rect.height + m.line
      : bottom
  const high = Math.min(bottom - h / 2, Math.max(top + h / 2, upper.y))
  const low = Math.max(lower.y, high + h + 2)
  if (low - lower.y > h || low + h / 2 > room) {
    return placed.map((label) => toMark(label.text, label.center))
  }
  return [toMark(upper.text, high), toMark(lower.text, low)]
}

/** Where the titles go, in CSS pixels from the row's top-left. */
export interface XyTitlePlaces {
  /** The y title's left edge and top. On a spectrum it opens the header line. */
  y: { left: number; top: number }
  /**
   * The x title: centred on `center` under the plot, or, beside a compact
   * particle square, starting at `left` level with its middle.
   */
  x:
    | { align: "center"; center: number; top: number; maxWidth: number }
    | { align: "left"; left: number; top: number; maxWidth: number }
  /** The header line's top, when the title and metadata go on one. */
  header: number | null
  /** The title and metadata block left of a particle square. */
  side: { left: number; top: number; width: number; height: number } | null
}

export function xyTitlePlaces(
  layout: XyLayout,
  rowWidth: number,
  rowHeight: number
): XyTitlePlaces {
  const { rect, metrics: m } = layout
  const below = rect.top + rect.height
  if (layout.kind === "spectra") {
    return {
      y: { left: 4, top: 2 },
      x: {
        align: "center",
        center: rect.left + rect.width / 2,
        top: layout.compact ? below + 2 : below + 3 + m.line,
        maxWidth: Math.max(0, rect.width - 12 * m.charPx),
      },
      header: 2,
      side: null,
    }
  }
  const gutter = particleGutter(m)
  const beside = rect.left + rect.width + gutter / 2
  const x: XyTitlePlaces["x"] = layout.compact
    ? {
        align: "left",
        left: beside,
        top: rect.top + rect.height / 2 - m.line / 2,
        maxWidth: Math.max(0, rowWidth - beside - 4),
      }
    : {
        align: "center",
        center: rect.left + rect.width / 2,
        top: below + 3 + m.line,
        maxWidth: rect.width + gutter,
      }
  const titleTop = rect.top - m.line - 2
  const sideTop = Math.max(2, titleTop)
  return {
    y: { left: rect.left, top: titleTop },
    x,
    header: layout.meta === "header" ? 2 : null,
    side:
      layout.meta === "side"
        ? {
            left: 8,
            top: sideTop,
            width: Math.max(0, rect.left - gutter - 16),
            height: Math.max(0, rowHeight - sideTop),
          }
        : null,
  }
}

/**
 * The value at `x` of the line through `points` (`[x, y]` pairs, x
 * ascending), straight between points (in log x when `xLog`); null outside
 * it. Reads a spectrum's flat payload and a reference curve alike.
 */
export function polylineAt(
  points: ArrayLike<number>,
  x: number,
  xLog: boolean
): number | null {
  const n = Math.floor(points.length / 2)
  if (n < 1 || !Number.isFinite(x)) {
    return null
  }
  const px = (i: number) => points[i * 2] ?? Number.NaN
  const py = (i: number) => points[i * 2 + 1] ?? Number.NaN
  if (!(x >= px(0) && x <= px(n - 1))) {
    return null
  }
  let lo = 0
  let hi = n - 1
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1
    if (px(mid) <= x) {
      lo = mid
    } else {
      hi = mid
    }
  }
  const xa = px(lo)
  const xb = px(hi)
  if (hi === lo || xb === xa) {
    return Number.isFinite(py(lo)) ? py(lo) : null
  }
  const map = (v: number) => (xLog ? Math.log10(v) : v)
  const f = (map(x) - map(xa)) / (map(xb) - map(xa))
  const y = py(lo) + f * (py(hi) - py(lo))
  return Number.isFinite(y) ? y : null
}

/** An XY plot's lines as fractions of it (0 at the left or bottom, 1 at the right or top). */
export interface XyGridLines {
  /** Log minor gridlines: `--chart-grid` at half opacity. */
  minorX: number[]
  /** Gridlines at the ticks: `--chart-grid`. */
  majorX: number[]
  majorY: number[]
  /** The plot's frame and a particle plot's zero lines: `--chart-axis`. */
  axisX: number[]
  axisY: number[]
}

/** Where `XyGrid` draws an XY plot's grid and frame. */
export function xyGridLines(scale: XyScale, layout: XyLayout): XyGridLines {
  const ticks = xyTicks(scale, layout)
  const inner = (fractions: (number | null)[]) =>
    fractions.filter((f): f is number => f !== null && f > 1e-3 && f < 1 - 1e-3)
  const fx = (value: number) => xFraction(value, scale)
  const fy = (value: number) => yFraction(value, scale)
  const zero = layout.kind === "particle"
  return {
    minorX: inner(ticks.xMinor.map(fx)),
    majorX: inner(ticks.x.map((tick) => fx(tick.value))),
    majorY: inner(ticks.y.map((tick) => fy(tick.value))),
    axisX: [0, 1, ...(zero ? inner([fx(0)]) : [])],
    axisY: [0, 1, ...(zero ? inner([fy(0)]) : [])],
  }
}

/** A label on a plate inside the plot, in CSS pixels from the row's top-left. */
export interface XyLabel {
  text: string
  left: number
  top: number
  width: number
  height: number
}

type Box = Omit<XyLabel, "text">

/** A one-line monospace label's plate: 3 px each side of the text. */
function plate(text: string, m: XyMetrics): { width: number; height: number } {
  return { width: text.length * m.charPx + 6, height: m.line }
}

function overlaps(a: Box, b: Box): boolean {
  return (
    Math.min(a.left + a.width, b.left + b.width) - Math.max(a.left, b.left) >
      0 &&
    Math.min(a.top + a.height, b.top + b.height) - Math.max(a.top, b.top) > 0
  )
}

function inside(box: Box, rect: PlotRect): boolean {
  return (
    box.left >= rect.left + 1 &&
    box.top >= rect.top + 1 &&
    box.left + box.width <= rect.left + rect.width - 1 &&
    box.top + box.height <= rect.top + rect.height - 1
  )
}

/** The first of `candidates` inside `rect` that covers none of `taken`. */
export function freeBox(
  candidates: readonly Box[],
  taken: readonly Box[],
  rect: PlotRect
): Box | null {
  return (
    candidates.find(
      (box) =>
        inside(box, rect) && taken.every((other) => !overlaps(box, other))
    ) ?? null
  )
}

/** A reference curve drawn on a spectrum: its path and its name at its end. */
export interface ReferenceMark {
  name: string
  /** CSS pixels from the row's top-left. */
  path: [number, number][]
  label: XyLabel | null
}

/** What a spectrum draws over its curve, in CSS pixels from the row's top-left. */
export interface SpectraMarks {
  references: ReferenceMark[]
  peak: { at: [number, number]; label: XyLabel | null } | null
}

/**
 * A spectrum's reference curves (docs/CHARTS.md 2.7), each named at its
 * right-hand end, above the line for the uppermost curve and below it for
 * the others so the spectrum between them stays clear; and its peak marker
 * (2.6) with `peakText` beside it, off the curve and clear of the reference
 * names. A reference name that leaves the peak no room gives way to it.
 */
export function spectraMarks(
  scale: XyScale,
  layout: XyLayout,
  references: readonly { name: string; points: readonly [number, number][] }[],
  peak: [number, number] | null,
  peakText: string
): SpectraMarks {
  const { rect, metrics: m } = layout
  if (!(rect.width > 0) || !(rect.height > 0)) {
    return { references: [], peak: null }
  }
  const paths = references.flatMap((curve) => {
    const path = curve.points.flatMap(([x, y]) => {
      const at = xyToPixel(x, y, rect, scale)
      return at ? [at] : []
    })
    return path.length >= 2 ? [{ name: curve.name, path }] : []
  })
  const ends = paths.map((item) => item.path[item.path.length - 1]!)
  const highest = ends.reduce(
    (best, end, i) => (end[1] < (ends[best]?.[1] ?? Infinity) ? i : best),
    0
  )
  const right = rect.left + rect.width
  const marks: ReferenceMark[] = []
  paths.forEach((item, i) => {
    const [ex, ey] = ends[i]!
    const size = plate(item.name, m)
    const left = ex + 4 + size.width <= right - 1 ? ex + 4 : ex - 4 - size.width
    const above = { left, top: ey - 2 - size.height, ...size }
    const below = { left, top: ey + 2, ...size }
    const taken = marks.flatMap((mark) => (mark.label ? [mark.label] : []))
    const box = freeBox(
      i === highest ? [above, below] : [below, above],
      taken,
      rect
    )
    marks.push({
      name: item.name,
      path: item.path,
      label: box ? { text: item.name, ...box } : null,
    })
  })
  const at = peak ? xyToPixel(peak[0], peak[1], rect, scale) : null
  if (!at || peakText === "") {
    return { references: marks, peak: at ? { at, label: null } : null }
  }
  const size = plate(peakText, m)
  const [px, py] = at
  const leftSide = px > rect.left + rect.width / 2
  const sides = leftSide
    ? [px - 9 - size.width, px + 9]
    : [px + 9, px - 9 - size.width]
  const upper = py < rect.top + rect.height / 2
  const levels = upper
    ? [py - 6 - size.height, py + 6, py - size.height / 2]
    : [py + 6, py - 6 - size.height, py - size.height / 2]
  const candidates = levels.flatMap((top) =>
    sides.map((left) => ({ left, top, ...size }))
  )
  const taken = marks.flatMap((mark) => (mark.label ? [mark.label] : []))
  const free = freeBox(candidates, taken, rect)
  if (free) {
    return {
      references: marks,
      peak: { at, label: { text: peakText, ...free } },
    }
  }
  // Nowhere clear of the reference names: the peak keeps its first place
  // that fits the plot, and the names under it give way.
  const fallback = freeBox(candidates, [], rect)
  if (!fallback) {
    return { references: marks, peak: { at, label: null } }
  }
  return {
    references: marks.map((mark) =>
      mark.label && overlaps(mark.label, fallback)
        ? { ...mark, label: null }
        : mark
    ),
    peak: { at, label: { text: peakText, ...fallback } },
  }
}

/** What a particle-motion square draws over its trajectory, in CSS pixels from the row's top-left. */
export interface ParticleMarks {
  /** The first and last points drawn: the direction of time. */
  start: [number, number] | null
  end: [number, number] | null
  /**
   * The event's back azimuth as a line through the origin across the
   * square, named at the end that points to the epicentre.
   */
  baz: {
    from: [number, number]
    to: [number, number]
    label: XyLabel | null
  } | null
}

/**
 * The start and end of a particle-motion trajectory (`count` `[east,
 * north]` pairs in `samples`) and, when `bazDeg` is set, the back-azimuth
 * line: degrees clockwise from north, so it points up the North axis at 0°
 * and along East at 90°. Its label sits inside the square near the
 * epicentre's end, or is left out when the square is too small for it.
 */
export function particleMarks(
  scale: XyScale,
  layout: XyLayout,
  samples: ArrayLike<number>,
  count: number,
  bazDeg: number | null,
  bazText: string
): ParticleMarks {
  const { rect, metrics: m } = layout
  if (!(rect.width > 0) || !(rect.height > 0)) {
    return { start: null, end: null, baz: null }
  }
  const point = (i: number) => {
    const x = samples[i * 2]
    const y = samples[i * 2 + 1]
    return x === undefined || y === undefined
      ? null
      : xyToPixel(x, y, rect, scale)
  }
  const n = Math.min(count, Math.floor(samples.length / 2))
  const start = n >= 1 ? point(0) : null
  const end = n >= 2 ? point(n - 1) : null
  const centre = xyToPixel(0, 0, rect, scale)
  if (bazDeg === null || !Number.isFinite(bazDeg) || !centre) {
    return { start, end, baz: null }
  }
  const theta = (bazDeg * Math.PI) / 180
  const dx = Math.sin(theta)
  const dy = -Math.cos(theta)
  const reach = rect.width / 2 / Math.max(Math.abs(dx), Math.abs(dy))
  const from: [number, number] = [
    centre[0] - dx * reach,
    centre[1] - dy * reach,
  ]
  const to: [number, number] = [centre[0] + dx * reach, centre[1] + dy * reach]
  const size = plate(bazText, m)
  // Back from the edge along the line by half the plate's diagonal, then
  // held inside the square.
  const back = Math.hypot(size.width, size.height) / 2 + 4
  const cx = to[0] - dx * back
  const cy = to[1] - dy * back
  const left = Math.min(
    rect.left + rect.width - 2 - size.width,
    Math.max(rect.left + 2, cx - size.width / 2)
  )
  const top = Math.min(
    rect.top + rect.height - 2 - size.height,
    Math.max(rect.top + 2, cy - size.height / 2)
  )
  const box = { left, top, ...size }
  const label =
    bazText !== "" && inside(box, rect) ? { text: bazText, ...box } : null
  return { start, end, baz: { from, to, label } }
}
