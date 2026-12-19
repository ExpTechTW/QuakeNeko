import type { Row } from "@/engine/frame.ts"
import { placeVerticalRanked, type PlacedY } from "@/lib/chartAxis.ts"
import { formatScale } from "./interact.ts"
import { rateText } from "./stageGeometry.ts"

/**
 * A wave row's amplitude axis (docs/CHARTS.md 2.2–2.4): the unit beside the
 * scale in the label column, the limits and zero as tick labels at the
 * plot's right edge, and the zero line behind the trace. The wave pane
 * draws the engine's samples as they are: counts, filtered or not (the
 * engine removes no response there), so its unit is counts, like the status
 * bar's readout. Pure: the stage passes the row's height in CSS pixels.
 */

/** A row at least this tall shows its limits and zero at the right edge. */
export const AMPLITUDE_LABEL_MIN_PX = 60
/** A row at least this tall draws its zero line. */
export const ZERO_LINE_MIN_PX = 40

/** A row of samples against time (not a spectrogram, spectra or particle motion). */
export function isTimeSeries(row: Pick<Row, "mode">): boolean {
  return row.mode === "columns" || row.mode === "polyline"
}

/**
 * The margin the renderers keep at a row's top and bottom, in CSS pixels:
 * `min(3 device px, 10 % of the row)` (`glPlot.ts`), so a peak at the limit is
 * not cut by the row's edge. `yMax` sits that far below the row's top.
 */
export function traceInsetPx(rowPx: number, dpr = 1): number {
  const ratio = dpr > 0 && Number.isFinite(dpr) ? dpr : 1
  return Math.max(0, Math.min(3 / ratio, rowPx * 0.1))
}

/** Where `value` is drawn, in CSS pixels from the row's top; null off the row. */
export function valueY(
  row: Pick<Row, "yMin" | "yMax">,
  value: number,
  rowPx: number,
  insetPx: number
): number | null {
  const { yMin, yMax } = row
  if (
    !Number.isFinite(yMin) ||
    !Number.isFinite(yMax) ||
    !(yMax > yMin) ||
    !(rowPx > 0) ||
    value < yMin ||
    value > yMax
  ) {
    return null
  }
  const inner = Math.max(0, rowPx - 2 * insetPx)
  return insetPx + ((yMax - value) / (yMax - yMin)) * inner
}

/**
 * The zero line's y in CSS pixels from the row's top: on a time series at
 * least `ZERO_LINE_MIN_PX` tall whose range holds zero strictly inside it
 * (an unfiltered trace riding on its offset has no zero on the plot).
 */
export function zeroLineY(
  row: Pick<Row, "mode" | "yMin" | "yMax">,
  rowPx: number,
  insetPx: number
): number | null {
  if (
    !isTimeSeries(row) ||
    rowPx < ZERO_LINE_MIN_PX ||
    !(row.yMin < 0 && row.yMax > 0)
  ) {
    return null
  }
  return valueY(row, 0, rowPx, insetPx)
}

/** A scale value as a tick label: `3.5k`, `−3.5k` (true minus sign), `0`. */
export function scaleTick(value: number): string {
  const text = formatScale(value)
  return text.startsWith("-") ? `\u2212${text.slice(1)}` : text
}

/**
 * The amplitude tick labels of a time series at least
 * `AMPLITUDE_LABEL_MIN_PX` tall: its upper and lower limits, then zero when
 * it is inside the range and `withZero`, through the one collision filter
 * (most important first, so a crowded row keeps the limits). `labelPx` is
 * one label's height.
 */
export function amplitudeTicks(
  row: Pick<Row, "mode" | "yMin" | "yMax">,
  rowPx: number,
  insetPx: number,
  labelPx: number,
  withZero = true
): PlacedY[] {
  if (
    !isTimeSeries(row) ||
    rowPx < AMPLITUDE_LABEL_MIN_PX ||
    !Number.isFinite(row.yMin) ||
    !Number.isFinite(row.yMax) ||
    !(row.yMax > row.yMin)
  ) {
    return []
  }
  const items: { y: number; text: string }[] = []
  const top = valueY(row, row.yMax, rowPx, insetPx)
  const bottom = valueY(row, row.yMin, rowPx, insetPx)
  if (top !== null) {
    items.push({ y: top, text: scaleTick(row.yMax) })
  }
  if (bottom !== null) {
    items.push({ y: bottom, text: scaleTick(row.yMin) })
  }
  const zero = withZero ? zeroLineY(row, rowPx, insetPx) : null
  if (zero !== null) {
    items.push({ y: zero, text: "0" })
  }
  return placeVerticalRanked(items, {
    top: 0,
    bottom: rowPx,
    heightPx: labelPx,
  })
}

/** A row's scale and rate for the label column. */
export interface RowMeta {
  /** `±3.5k counts`: the scale with its unit; null without an amplitude axis. */
  scale: string | null
  /** `20 Hz`. */
  rate: string
  /** Both, for the tooltip: `±3.5k counts · 20 Hz`, or the rate alone. */
  text: string
}

/**
 * The label column's scale and rate for a row: the scale always carries its
 * unit (`±3.5k counts`), and the rate (`20 Hz`) comes after it; rows without
 * an amplitude axis have the rate alone.
 */
export function rowMeta(
  row: Pick<Row, "mode" | "rate" | "yMin" | "yMax">,
  unit: string
): RowMeta {
  const rate = `${rateText(row.rate)} Hz`
  if (!isTimeSeries(row)) {
    return { scale: null, rate, text: rate }
  }
  const half = Math.abs(row.yMax - row.yMin) / 2
  const scale = `±${formatScale(half)} ${unit}`
  return { scale, rate, text: `${scale} · ${rate}` }
}

/**
 * Whether a row label of `rowPx` has room for a third line, the scale on
 * its own (`±3.5k counts`), under the station line (`fontPx`, line height
 * 1.35) and the state line (`microPx`, 1.3), with 4 px to spare above and
 * below. Shorter, the scale shares the state line and the state shows as
 * its icon (its words in the tooltip and for screen readers), so the unit
 * is never cut off.
 */
export function scaleOwnLine(
  rowPx: number,
  fontPx: number,
  microPx: number
): boolean {
  return rowPx >= fontPx * 1.35 + 2 * microPx * 1.3 + 8
}
