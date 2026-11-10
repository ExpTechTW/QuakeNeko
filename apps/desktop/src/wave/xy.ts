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

/**
 * Spectra use the row width inside the label insets. Particle motion uses a
 * centred square so East and North share one scale. The side is the row
 * height minus the insets, limited by the width.
 */
export function xyPlotRect(
  kind: "spectra" | "particle",
  rowWidth: number,
  rowHeight: number
): PlotRect {
  const { top, bottom, left, right } = XY_INSET
  if (!(rowWidth > 0) || !(rowHeight > 0)) {
    return { left: 0, top: 0, width: 0, height: 0 }
  }
  if (kind === "particle") {
    const side = Math.min(
      Math.max(0, rowHeight - top - bottom),
      Math.max(0, rowWidth - 4)
    )
    return {
      left: (rowWidth - side) / 2,
      top: top + (rowHeight - top - bottom - side) / 2,
      width: side,
      height: side,
    }
  }
  return {
    left,
    top,
    width: Math.max(0, rowWidth - left - right),
    height: Math.max(0, rowHeight - top - bottom),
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
 * X labels sit just under the plot. Y labels sit just left of it.
 */
export function axisTickMarks(
  ticks: { v: number; label: string }[],
  axis: "x" | "y",
  rect: PlotRect,
  scale: XyScale,
  rowWidth: number,
  rowHeight: number
): AxisTickMark[] {
  if (!(rect.width > 0) || !(rect.height > 0)) {
    return []
  }
  const placed: { text: string; x: number; y: number; edge: number }[] = []
  for (const tick of ticks) {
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
      text: axis === "y" ? "x" : tick.text,
    })),
    axis === "y" ? LABEL_PX : CHAR_PX
  )
  return placed
    .filter((_, index) => keep[index] === true)
    .map(({ text, x, y }) => ({ text, x, y }))
}
