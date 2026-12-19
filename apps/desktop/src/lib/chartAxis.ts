import { civilFromDays, zoneLabel } from "@/event/format.ts"
import { keptTickLabels } from "@/wave/interact.ts"

/**
 * The tick rules every chart shares (docs/CHARTS.md section 2.3), pure so
 * that a canvas, an SVG and a test read the same ticks: nice linear steps,
 * log decades, round clock steps, and the placement of their labels through
 * the one collision filter (`keptTickLabels`). Nothing here draws; a chart
 * passes its axis length in CSS pixels and the size of one label character.
 */

/**
 * One monospace digit's advance in em, rounded up the way `AXIS_CHAR_PX`
 * (`wave/interact.ts`) is: SF Mono and Menlo advance 0.60–0.62 em, and a
 * label measured narrower than its glyphs touches its neighbour.
 */
export const MONO_CHAR_EM = 0.65

/** Clear space kept between two tick labels, in CSS pixels. */
export const TICK_GAP_PX = 8

/** A tick: its value on the axis and its label. */
export interface Tick {
  value: number
  label: string
}

/** The minus sign tick labels use (U+2212), as wide as a digit in a mono font. */
const MINUS = "\u2212"

/** `value` rounded to 12 significant digits, so `3 × 0.1` is 0.3. */
function clean(value: number): number {
  return Number(value.toPrecision(12))
}

/**
 * How many ticks fit along `lengthPx` with `spacingPx` between them: at least
 * 2, at most 7 (the 4–7 of section 2.3 when there is room).
 */
export function maxTicksFor(lengthPx: number, spacingPx: number): number {
  if (!(lengthPx > 0) || !(spacingPx > 0)) {
    return 2
  }
  return Math.min(7, Math.max(2, Math.floor(lengthPx / spacingPx) + 1))
}

/** The decimals a linear step of 1, 2 or 5 × 10ⁿ needs: one count per axis. */
export function stepDecimals(step: number): number {
  if (!(step > 0) || !Number.isFinite(step)) {
    return 0
  }
  return Math.max(0, -Math.floor(Math.log10(step) + 1e-9))
}

/** `value` with `decimals` decimals, `−` for negatives and never `−0`. */
export function formatTick(value: number, decimals: number): string {
  const text = value.toFixed(Math.min(20, Math.max(0, decimals)))
  if (Number(text) === 0) {
    return text.replace("-", "")
  }
  return text.startsWith("-") ? `${MINUS}${text.slice(1)}` : text
}

/**
 * Linear ticks over `[lo, hi]`: the smallest step of 1, 2 or 5 × 10ⁿ (at
 * least `minStep`) that gives no more than `maxTicks` ticks, each a multiple
 * of the step, labelled with the step's decimals.
 */
export function linearTicks(
  lo: number,
  hi: number,
  maxTicks = 7,
  minStep = 0
): { step: number; ticks: Tick[] } {
  if (!Number.isFinite(lo) || !Number.isFinite(hi) || !(hi > lo)) {
    return { step: 0, ticks: [] }
  }
  const max = Math.max(2, Math.floor(maxTicks))
  let exponent = Math.floor(Math.log10((hi - lo) / max)) - 1
  for (let guard = 0; guard < 40; guard += 1, exponent += 1) {
    for (const mantissa of [1, 2, 5]) {
      const step = clean(mantissa * 10 ** exponent)
      if (step < minStep) {
        continue
      }
      const first = Math.ceil(lo / step - 1e-9)
      const last = Math.floor(hi / step + 1e-9)
      if (last - first + 1 <= max) {
        const decimals = stepDecimals(step)
        const ticks: Tick[] = []
        for (let k = first; k <= last; k += 1) {
          const value = clean(k * step)
          ticks.push({ value, label: formatTick(value, decimals) })
        }
        return { step, ticks }
      }
    }
  }
  return { step: 0, ticks: [] }
}

const SUPERSCRIPT: Record<string, string> = {
  "-": "\u207b",
  "0": "\u2070",
  "1": "\u00b9",
  "2": "\u00b2",
  "3": "\u00b3",
  "4": "\u2074",
  "5": "\u2075",
  "6": "\u2076",
  "7": "\u2077",
  "8": "\u2078",
  "9": "\u2079",
}

/** `10⁻⁴`, `10³`: a power of ten in superscript digits. */
export function powerOfTen(exponent: number): string {
  const digits = String(Math.round(exponent))
    .split("")
    .map((c) => SUPERSCRIPT[c] ?? c)
    .join("")
  return `10${digits}`
}

/**
 * A log-axis label: written out from 0.01 to 1000 (`0.05`, `2`, `1000`),
 * `10⁻⁴` / `2×10⁻⁴` outside that range.
 */
export function formatLogTick(value: number): string {
  if (!(value > 0) || !Number.isFinite(value)) {
    return "\u2014"
  }
  if (value >= 0.01 * (1 - 1e-9) && value <= 1000 * (1 + 1e-9)) {
    return String(Number(value.toPrecision(3)))
  }
  let exponent = Math.floor(Math.log10(value) + 1e-9)
  let mantissa = Number((value / 10 ** exponent).toPrecision(2))
  if (mantissa >= 10) {
    mantissa /= 10
    exponent += 1
  }
  const power = powerOfTen(exponent)
  return mantissa === 1 ? power : `${mantissa}\u00d7${power}`
}

/** Major (labelled) and minor (grid only) ticks of a log axis. */
export interface LogTicks {
  major: Tick[]
  minor: number[]
}

/**
 * Log ticks over `[lo, hi]` along `lengthPx`: one per decade, plus 2 and 5
 * when the tightest of their gaps (1 → 2, 0.3 of a decade) still holds a
 * label of `labelExtentPx` (its width on an x axis, its height on a y
 * axis, gap included); every 1–9 multiple when the axis spans less than two
 * of them. The other multiples of 2–9 are minor ticks, for the grid.
 * Overlaps left over are for `placeHorizontal` / `placeVertical`.
 */
export function logTicks(
  lo: number,
  hi: number,
  lengthPx: number,
  labelExtentPx: number
): LogTicks {
  if (!(lo > 0) || !(hi > lo) || !Number.isFinite(hi)) {
    return { major: [], minor: [] }
  }
  const low = Math.floor(Math.log10(lo) + 1e-9)
  const high = Math.ceil(Math.log10(hi) - 1e-9)
  const inside = (v: number) => v >= lo * (1 - 1e-9) && v <= hi * (1 + 1e-9)
  const multiples = (mantissas: readonly number[]) => {
    const out: number[] = []
    for (let e = low; e <= high && out.length < 2000; e += 1) {
      for (const m of mantissas) {
        const v = clean(m * 10 ** e)
        if (inside(v)) {
          out.push(v)
        }
      }
    }
    return out
  }
  const all = multiples([1, 2, 3, 4, 5, 6, 7, 8, 9])
  const pxPerDecade = lengthPx / (Math.log10(hi) - Math.log10(lo))
  let values = multiples(
    pxPerDecade * Math.log10(2) >= labelExtentPx ? [1, 2, 5] : [1]
  )
  if (values.length < 2) {
    values = multiples([1, 2, 5])
  }
  if (values.length < 2) {
    values = all
  }
  const major = new Set(values)
  return {
    major: values.map((value) => ({ value, label: formatLogTick(value) })),
    minor: all.filter((v) => !major.has(v)),
  }
}

/**
 * Round clock steps in seconds (section 2.3): 0.1 s … 30 s, 1 … 30 min,
 * 1 … 12 h. Each divides a day, so ticks fall on the same clock times
 * every day in any zone.
 */
export const TIME_STEPS_S: readonly number[] = [
  0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200,
  10800, 21600, 43200,
]

/** A clock tick: when, its `HH:MM:SS` label, and its date when it carries one. */
export interface TimeTick {
  epoch: number
  label: string
  /**
   * `YYYY-MM-DD` on the first tick and where the axis crosses midnight, else
   * null; charts print it on a row of its own under the clock labels, so a
   * dated tick is no wider than the others.
   */
  date: string | null
}

export interface TimeTicks {
  step: number
  ticks: TimeTick[]
  /** `UTC+8` / `UTC`: written once, at the end of the axis. */
  zone: string
}

function pad(value: number, width: number): string {
  return String(value).padStart(width, "0")
}

/** Characters of a clock label at `step`: `HH:MM:SS`, plus `.s` below 1 s. */
export function clockChars(step: number): number {
  return step < 1 ? 10 : 8
}

/**
 * `HH:MM:SS` of `epoch` in the zone `offsetSeconds` east of UTC, with one
 * decimal (`HH:MM:SS.s`) when `step` is below a second.
 */
export function clockLabel(
  epoch: number,
  offsetSeconds: number,
  step: number
): string {
  const tenths = step < 1
  const scale = tenths ? 10 : 1
  const total = Math.round((epoch + offsetSeconds) * scale)
  const perDay = 86_400 * scale
  const sod = ((total % perDay) + perDay) % perDay
  const secs = Math.floor(sod / scale)
  const clock = `${pad(Math.floor(secs / 3600), 2)}:${pad(Math.floor(secs / 60) % 60, 2)}:${pad(secs % 60, 2)}`
  return tenths ? `${clock}.${sod % scale}` : clock
}

/** The local day number of `epoch` (days since 1970-01-01 in the zone). */
function localDay(epoch: number, offsetSeconds: number): number {
  return Math.floor((epoch + offsetSeconds + 1e-6) / 86_400)
}

/** `YYYY-MM-DD` of `epoch` in the zone `offsetSeconds` east of UTC. */
export function dateLabel(epoch: number, offsetSeconds: number): string {
  const { y, m, d } = civilFromDays(localDay(epoch, offsetSeconds))
  return `${pad(y, 4)}-${pad(m, 2)}-${pad(d, 2)}`
}

/**
 * The smallest round step whose labels (`clockChars` × `charPx`, plus
 * `gapPx`) fit between two ticks along `lengthPx` showing `spanS` seconds;
 * the largest step when none does.
 */
export function timeStep(
  spanS: number,
  lengthPx: number,
  charPx: number,
  gapPx = TICK_GAP_PX
): number {
  const last = TIME_STEPS_S[TIME_STEPS_S.length - 1] ?? 43200
  if (!(spanS > 0) || !(lengthPx > 0)) {
    return last
  }
  const pxPerS = lengthPx / spanS
  for (const step of TIME_STEPS_S) {
    if (step * pxPerS >= clockChars(step) * charPx + gapPx) {
      return step
    }
  }
  return last
}

/**
 * Clock ticks over `[t0, t1]` (epoch seconds) along `lengthPx`, on round
 * steps of the display zone `offsetSeconds` east of UTC (the app's time-zone
 * setting): `HH:MM:SS` labels (a decimal only below 1 s steps), the date on
 * the first tick and at each midnight crossed, and the zone label for the
 * axis's end.
 */
export function timeTicks(
  t0: number,
  t1: number,
  opts: {
    lengthPx: number
    offsetSeconds: number
    charPx: number
    gapPx?: number
  }
): TimeTicks {
  const zone = zoneLabel(opts.offsetSeconds)
  if (!Number.isFinite(t0) || !Number.isFinite(t1) || !(t1 > t0)) {
    return { step: 0, ticks: [], zone }
  }
  const step = timeStep(t1 - t0, opts.lengthPx, opts.charPx, opts.gapPx)
  const off = opts.offsetSeconds
  const first = Math.ceil((t0 + off) / step - 1e-6)
  const last = Math.floor((t1 + off) / step + 1e-6)
  const ticks: TimeTick[] = []
  let previousDay: number | null = null
  for (let k = first; k <= last && ticks.length < 1000; k += 1) {
    const epoch = clean(k * step - off)
    const day = localDay(epoch, off)
    const date =
      previousDay === null || day !== previousDay ? dateLabel(epoch, off) : null
    previousDay = day
    const label = clockLabel(epoch, off, step)
    ticks.push({ epoch, label, date })
  }
  return { step, ticks, zone }
}

/** A label kept on a horizontal axis: its text, its tick's x and its left edge. */
export interface PlacedX {
  text: string
  x: number
  left: number
}

/**
 * Which labels of a horizontal axis are drawn, and where: each is centred
 * on its tick `x`, or starts or ends at it when centring would cross
 * `left` / `right`; one that fits neither way, or would land on the label
 * kept before it, is dropped (`keptTickLabels`). `items` run left to right;
 * a label is `text.length × charPx` wide.
 */
export function placeHorizontal(
  items: readonly { x: number; text: string }[],
  opts: { left: number; right: number; charPx: number; gapPx?: number }
): PlacedX[] {
  const gap = opts.gapPx ?? TICK_GAP_PX
  const placed = items.map((item) => {
    const width = item.text.length * opts.charPx
    let edge = item.x - width / 2
    if (edge < opts.left) {
      edge = item.x
    }
    if (edge + width > opts.right) {
      edge = item.x - width
    }
    const fits =
      item.text !== "" &&
      Number.isFinite(item.x) &&
      edge >= opts.left - 0.5 &&
      edge + width <= opts.right + 0.5
    return { text: item.text, x: item.x, left: edge, fits }
  })
  const keep = keptTickLabels(
    placed.map((p) => ({ x: p.left, text: p.fits ? p.text : "" })),
    opts.charPx,
    gap
  )
  return placed
    .filter((_, i) => keep[i] === true)
    .map(({ text, x, left }) => ({ text, x, left }))
}

/** A label kept on a vertical axis: its text, its tick's y and its centre. */
export interface PlacedY {
  text: string
  y: number
  center: number
}

/**
 * Which labels of a vertical axis are drawn, and where: each is centred on
 * its tick `y`, moved by up to half its height to stay inside
 * `[top, bottom]`; one further out is dropped, and so is one that would
 * land on the label kept above it (`keptTickLabels`, run top to bottom with
 * one label-high cell per label).
 */
export function placeVertical(
  items: readonly { y: number; text: string }[],
  opts: { top: number; bottom: number; heightPx: number; gapPx?: number }
): PlacedY[] {
  const h = opts.heightPx
  const gap = opts.gapPx ?? 2
  const placed = items
    .map((item) => {
      const center = Math.min(
        opts.bottom - h / 2,
        Math.max(opts.top + h / 2, item.y)
      )
      const fits =
        item.text !== "" &&
        Number.isFinite(item.y) &&
        Math.abs(center - item.y) <= h / 2 + 0.5
      return { text: item.text, y: item.y, center, fits }
    })
    .sort((a, b) => a.center - b.center)
  const keep = keptTickLabels(
    placed.map((p) => ({ x: p.center - h / 2, text: p.fits ? "|" : "" })),
    h,
    gap
  )
  return placed
    .filter((_, i) => keep[i] === true)
    .map(({ text, y, center }) => ({ text, y, center }))
}

/**
 * `placeVertical` for labels of unequal worth, given most important first:
 * each is kept when it and every label kept before it still all fit (the
 * same collision filter decides), so a crowded axis keeps the labels that
 * matter rather than the topmost ones.
 */
export function placeVerticalRanked(
  items: readonly { y: number; text: string }[],
  opts: { top: number; bottom: number; heightPx: number; gapPx?: number }
): PlacedY[] {
  let kept: { y: number; text: string }[] = []
  for (const item of items) {
    const trial = [...kept, item]
    if (placeVertical(trial, opts).length === trial.length) {
      kept = trial
    }
  }
  return placeVertical(kept, opts)
}
