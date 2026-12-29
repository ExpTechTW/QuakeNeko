import type { TsunamiGauge } from "@/engine/tsunami.ts"
import {
  formatTick,
  linearTicks,
  TIME_STEPS_S,
  type Tick,
} from "@/lib/chartAxis.ts"
import { afterText } from "./text.ts"

/** The geometry of the small waveform charts, apart from their drawing. */

/** The least height an axis spans, m: still water is a line, not noise. */
const LEAST_SPAN_M = 0.02

/** Bottom and top of a gauge's axis: its range with zero in it and some air. */
export function heightRange(eta: readonly (number | null)[]): [number, number] {
  let lo = 0
  let hi = 0
  for (const v of eta) {
    if (v !== null) {
      lo = Math.min(lo, v)
      hi = Math.max(hi, v)
    }
  }
  const pad = Math.max((hi - lo) * 0.08, (LEAST_SPAN_M - (hi - lo)) / 2, 0)
  return [lo - pad, hi + pad]
}

/** Ticks of the height, at most `max`, with one count of decimals. */
export function heightTicks(lo: number, hi: number, max = 4): Tick[] {
  return linearTicks(lo, hi, max).ticks.map(({ value, label }) => ({
    value,
    // Zero is a line of its own: its label needs no decimals.
    label: value === 0 ? formatTick(0, 0) : label,
  }))
}

/** Ticks of the time after the origin, `0:30`, at least `apart` px between. */
export function afterTicks(
  duration: number,
  width: number,
  apart = 42
): Tick[] {
  const most = Math.max(1, Math.floor(width / apart))
  const step =
    TIME_STEPS_S.find((s) => s >= 60 && duration / s <= most) ??
    Math.ceil(duration / most / 86_400) * 86_400
  return Array.from(
    { length: Math.floor(duration / step + 1e-9) + 1 },
    (_, i) => ({ value: i * step, label: afterText(i * step) })
  )
}

/**
 * The path of a series sampled every `step` seconds: at most the lowest and
 * highest value of each pixel column, in their order, so no peak is lost.
 */
export function seriesPath(
  eta: readonly (number | null)[],
  step: number,
  x: (seconds: number) => number,
  y: (value: number) => number
): string {
  const parts: string[] = []
  let pen = false
  let column = Number.NaN
  let low: [number, number] | null = null
  let high: [number, number] | null = null
  const point = ([at, value]: [number, number]) => {
    parts.push(`${pen ? "L" : "M"}${at.toFixed(1)} ${y(value).toFixed(1)}`)
    pen = true
  }
  const flush = () => {
    if (low === null || high === null) {
      return
    }
    const [first, second] = low[0] <= high[0] ? [low, high] : [high, low]
    point(first)
    if (second[0] !== first[0] || second[1] !== first[1]) {
      point(second)
    }
    low = null
    high = null
  }
  eta.forEach((value, i) => {
    if (value === null) {
      flush()
      pen = false
      return
    }
    const at = x(i * step)
    if (Math.floor(at) !== column) {
      flush()
      column = Math.floor(at)
    }
    if (low === null || value < low[1]) {
      low = [at, value]
    }
    if (high === null || value > high[1]) {
      high = [at, value]
    }
  })
  flush()
  return parts.join("")
}

/** The user's own points first, then the stations as the wave reaches them. */
export function gaugeOrder(gauges: readonly TsunamiGauge[]): TsunamiGauge[] {
  const rank = (g: TsunamiGauge) => g.arrival_s ?? Number.POSITIVE_INFINITY
  return gauges.toSorted((a, b) => {
    if ((a.id === "") !== (b.id === "")) {
      return a.id === "" ? -1 : 1
    }
    const [x, y] = [rank(a), rank(b)]
    return x === y ? 0 : x - y
  })
}
