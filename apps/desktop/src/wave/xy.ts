import { keptTickLabels } from "./interact.ts"

/** CSS pixels kept clear for axis titles and tick labels. */
export const XY_INSET = {
  top: 22,
  bottom: 32,
  left: 44,
  right: 12,
} as const

const LABEL_PX = 12
const CHAR_PX = 5.8

/** Particle squares smaller than this keep the axis titles and drop tick labels. */
export const PARTICLE_TICK_MIN_PX = 100

/**
 * Spectra whose labelled plot would be shorter than this use the compact
 * layout: the plot fills the space between the axis titles and the x tick
 * labels are dropped.
 */
export const SPECTRA_PLOT_MIN_PX = 24

/** Spectra rows shorter than this keep only the lowest and highest y labels. */
export const SPECTRA_Y_ENDS_PX = 70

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

/** Room for the axis titles alone, when there is no room for tick labels. */
const TITLE_INSET = { top: 14, bottom: 14 } as const

/** Where an xy row's plot goes, and which axes have room for tick labels. */
export interface XyLayout {
  rect: PlotRect
  xTicks: boolean
  yTicks: boolean
}

/**
 * Spectra use the row width inside the label insets; when that leaves under
 * {@link SPECTRA_PLOT_MIN_PX} of height the plot fills the space between the
 * axis titles and keeps only its y tick labels. Particle motion uses a centred
 * square so East and North share one scale. A square that would be under
 * {@link PARTICLE_TICK_MIN_PX} drops the tick labels and fills the space
 * between the axis titles.
 */
export function xyLayout(
  kind: "spectra" | "particle",
  rowWidth: number,
  rowHeight: number
): XyLayout {
  const { top, bottom, left, right } = XY_INSET
  if (!(rowWidth > 0) || !(rowHeight > 0)) {
    return {
      rect: { left: 0, top: 0, width: 0, height: 0 },
      xTicks: false,
      yTicks: false,
    }
  }
  if (kind === "particle") {
    const labelled = particleSquare(rowWidth, rowHeight, top, bottom)
    if (labelled.width >= PARTICLE_TICK_MIN_PX) {
      return { rect: labelled, xTicks: true, yTicks: true }
    }
    return {
      rect: particleSquare(
        rowWidth,
        rowHeight,
        TITLE_INSET.top,
        TITLE_INSET.bottom
      ),
      xTicks: false,
      yTicks: false,
    }
  }
  const width = Math.max(0, rowWidth - left - right)
  const labelled = rowHeight - top - bottom
  if (labelled >= SPECTRA_PLOT_MIN_PX) {
    return {
      rect: { left, top, width, height: labelled },
      xTicks: true,
      yTicks: true,
    }
  }
  return {
    rect: {
      left,
      top: TITLE_INSET.top,
      width,
      height: Math.max(0, rowHeight - TITLE_INSET.top - TITLE_INSET.bottom),
    },
    xTicks: false,
    yTicks: true,
  }
}

/** The plot rectangle of {@link xyLayout}. */
export function xyPlotRect(
  kind: "spectra" | "particle",
  rowWidth: number,
  rowHeight: number
): PlotRect {
  return xyLayout(kind, rowWidth, rowHeight).rect
}

function particleSquare(
  rowWidth: number,
  rowHeight: number,
  top: number,
  bottom: number
): PlotRect {
  const side = Math.min(
    Math.max(0, rowHeight - top - bottom),
    Math.max(0, rowWidth - 4)
  )
  return {
    left: (rowWidth - side) / 2,
    top: top + Math.max(0, rowHeight - top - bottom - side) / 2,
    width: side,
    height: side,
  }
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

export interface AxisTickMark {
  text: string
  /** CSS pixels from the left of the row. X ticks are centred; Y ticks end here. */
  x: number
  /** CSS pixels from the top of the row. X ticks are the label top; Y ticks are centred. */
  y: number
}

/**
 * Tick labels that fit without covering each other or leaving the row.
 * X labels sit just under the plot. Y labels sit just left of it. None on an
 * axis that {@link xyLayout} gives no room for tick labels.
 */
export function axisTickMarks(
  ticks: { v: number; label: string }[],
  axis: "x" | "y",
  rect: PlotRect,
  scale: XyScale,
  rowWidth: number,
  rowHeight: number,
  kind: "spectra" | "particle" = "spectra"
): AxisTickMark[] {
  if (!(rect.width > 0) || !(rect.height > 0)) {
    return []
  }
  // A plot that fell back to the titles-only layout has no room for these.
  const layout = xyLayout(kind, rowWidth, rowHeight)
  if (!(axis === "x" ? layout.xTicks : layout.yTicks)) {
    return []
  }
  const source =
    kind === "spectra" && axis === "y" && rowHeight < SPECTRA_Y_ENDS_PX
      ? endTicks(ticks)
      : ticks
  const placed: { text: string; x: number; y: number; edge: number }[] = []
  for (const tick of source) {
    const fraction =
      axis === "x" ? xFraction(tick.v, scale) : yFraction(tick.v, scale)
    if (fraction === null || fraction < -1e-6 || fraction > 1 + 1e-6) {
      continue
    }
    const clamped = Math.min(1, Math.max(0, fraction))
    if (axis === "x") {
      const center = rect.left + clamped * rect.width
      const width = tick.label.length * CHAR_PX
      const left = center - width / 2
      if (left < 0 || left + width > rowWidth) {
        continue
      }
      placed.push({
        text: tick.label,
        x: center,
        y: rect.top + rect.height + 4,
        edge: left,
      })
      continue
    }
    const half = LABEL_PX / 2
    const width = tick.label.length * CHAR_PX
    const left = rect.left - 4 - width
    const natural = rect.top + (1 - clamped) * rect.height
    // Stay below the axis title and above the x-tick row.
    const minCenter = 14 + half
    const maxCenter = rect.top + rect.height - half
    if (left < 0 || minCenter > maxCenter) {
      continue
    }
    const center = Math.min(maxCenter, Math.max(minCenter, natural))
    if (center + half > rowHeight - 2) {
      continue
    }
    placed.push({
      text: tick.label,
      x: rect.left - 4,
      y: center,
      edge: center - half,
    })
  }
  placed.sort((a, b) => a.edge - b.edge)
  const keep = keptTickLabels(
    placed.map((tick) => ({
      x: tick.edge,
      text: collisionText(tick.text, axis),
    }))
  )
  return placed
    .filter((_, index) => keep[index] === true)
    .map(({ text, x, y }) => ({ text, x, y }))
}

/** Lowest and highest values, so a short spectra row does not stack the middle. */
function endTicks(
  ticks: { v: number; label: string }[]
): { v: number; label: string }[] {
  const first = ticks[0]
  if (!first || ticks.length <= 2) {
    return ticks
  }
  let lo = first
  let hi = first
  for (const tick of ticks) {
    if (tick.v < lo.v) {
      lo = tick
    }
    if (tick.v > hi.v) {
      hi = tick
    }
  }
  return lo.v === hi.v ? [lo] : [lo, hi]
}

/**
 * Horizontal labels use their own text width. Vertical labels reserve at least
 * one line, and a longer string reserves its text width so `-7423` cannot sit
 * on `7423`.
 */
function collisionText(text: string, axis: "x" | "y"): string {
  if (axis === "x" || text.length * CHAR_PX >= LABEL_PX) {
    return text
  }
  return text.padEnd(Math.ceil(LABEL_PX / CHAR_PX), "0")
}
