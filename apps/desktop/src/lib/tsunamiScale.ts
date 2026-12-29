/**
 * The colours of the tsunami maps in one place (docs/CHARTS.md section 1.4):
 * the picture (`qn-report`) draws with the same values.
 *
 * The scales are fixed, not fitted to a run: one colour is one height in every
 * simulation, so two of them can be compared. Every ramp has one direction in
 * lightness, with the strong end farthest from the map in both themes. Heights
 * go by the steps of the coast classes, which are not the colours of a warning.
 */

import type { ThemeName } from "./tokens.ts"

type Ramp = readonly string[]
type RampName = "height" | "down" | "up" | "arrival" | "depth"

/** Eight stops each, evenly spaced, weak to strong. */
const RAMPS: Record<ThemeName, Record<RampName, Ramp>> = {
  dark: {
    height: [
      "#23304f",
      "#2f4a7c",
      "#35689a",
      "#3488a8",
      "#3fa9ad",
      "#69c8ad",
      "#a5e3ba",
      "#e6f8e4",
    ],
    down: [
      "#2a3a4e",
      "#2c4d73",
      "#2f639a",
      "#357abd",
      "#4d93d6",
      "#73ade6",
      "#9cc7f2",
      "#c9e2fb",
    ],
    up: [
      "#4a352c",
      "#6b4229",
      "#8f5127",
      "#b36228",
      "#d17837",
      "#e6945a",
      "#f4b487",
      "#fcd7ba",
    ],
    arrival: [
      "#f1e6fa",
      "#dcc3f2",
      "#c39fe8",
      "#a97bdb",
      "#8c5cc6",
      "#6d43a4",
      "#50327d",
      "#372758",
    ],
    depth: [
      "#a8c3cf",
      "#8aaabb",
      "#6e92a7",
      "#567a92",
      "#43637b",
      "#334e63",
      "#273b4d",
      "#1d2b3a",
    ],
  },
  light: {
    height: [
      "#cfe9dc",
      "#9fd6c0",
      "#69bdb0",
      "#429fa6",
      "#357e9b",
      "#345d8b",
      "#2f3f70",
      "#1f1f45",
    ],
    down: [
      "#c3d6ea",
      "#9dbfe1",
      "#76a6d5",
      "#5089c5",
      "#336caf",
      "#205292",
      "#143b72",
      "#0c2850",
    ],
    up: [
      "#efd2bd",
      "#e8b48f",
      "#dd9463",
      "#cb743c",
      "#b0571f",
      "#8e4112",
      "#6b2f0c",
      "#4a2008",
    ],
    arrival: [
      "#33115f",
      "#4d1f86",
      "#6936a6",
      "#8653bf",
      "#a175d1",
      "#bb98e0",
      "#d2bbec",
      "#e6daf5",
    ],
    depth: [
      "#e4eff2",
      "#cbdfe7",
      "#afcbd8",
      "#92b5c7",
      "#769eb4",
      "#5c869e",
      "#476e87",
      "#365870",
    ],
  },
}

/** Values at the eight stops: metres, metres per second, metres of depth. */
export const HEIGHT_KNOTS = [0.01, 0.05, 0.2, 1, 3, 5, 10, 20] as const
export const SPEED_KNOTS = [0.01, 0.05, 0.1, 0.5, 1, 2, 5, 10] as const
export const DEPTH_KNOTS = [0, 50, 200, 1000, 2000, 4000, 6000, 8000] as const

/** Heights when no water rises 5 cm: the usual knots would leave the map empty. */
export const SMALL_HEIGHT_KNOTS = [
  0.0005, 0.002, 0.005, 0.01, 0.02, 0.03, 0.05, 0.1,
] as const
const SMALL_BELOW_M = 0.05

/** How opaque a field is where it is strong; the map stays readable below. */
const OPACITY = 0.92

export type Rgb = [number, number, number]

function rgbOf(hex: string): Rgb {
  return [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)) as Rgb
}

/** The colour at `position` (0–1) of a ramp, 0–255 per channel. */
export function rampRgb(
  theme: ThemeName,
  ramp: RampName,
  position: number
): Rgb {
  const stops = RAMPS[theme][ramp]
  const x = Math.min(1, Math.max(0, position)) * (stops.length - 1)
  const i = Math.min(stops.length - 2, Math.floor(x))
  const a = rgbOf(stops[i]!)
  const b = rgbOf(stops[i + 1]!)
  return a.map((v, k) => Math.round(v + (b[k]! - v) * (x - i))) as Rgb
}

export function rgbCss(rgb: Rgb): string {
  return `rgb(${rgb.join(" ")})`
}

/**
 * Where `value` lies among `knots` spread evenly over 0–1: linear in the
 * logarithm between two knots, or in the value when the scale starts at 0.
 * Below 0 for a value under the first knot.
 */
export function knotPosition(knots: readonly number[], value: number): number {
  const last = knots.length - 1
  if (!(value >= knots[0]!)) {
    return -1
  }
  if (value >= knots[last]!) {
    return 1
  }
  let i = 0
  while (value >= knots[i + 1]!) {
    i += 1
  }
  const a = knots[i]!
  const b = knots[i + 1]!
  const part =
    knots[0]! > 0
      ? Math.log(value / a) / Math.log(b / a)
      : (value - a) / (b - a)
  return (i + part) / last
}

/** How a field is coloured. `small`: with the knots of small waves. */
export type FieldScale =
  | { kind: "signed"; small: boolean }
  | { kind: "height"; small: boolean }
  | { kind: "speed" }
  | { kind: "depth" }
  /** Bands of `step` seconds, `count` of them. */
  | { kind: "arrival"; step: number; count: number }

/** Heights whose largest is `limit`, signed or not. */
export function heightScale(
  kind: "signed" | "height",
  limit: number
): FieldScale & { kind: "signed" | "height" } {
  return { kind, small: Math.abs(limit) < SMALL_BELOW_M }
}

/** The values at the stops of a scale. */
export function scaleKnots(
  scale: Exclude<FieldScale, { kind: "arrival" }>
): readonly number[] {
  switch (scale.kind) {
    case "speed":
      return SPEED_KNOTS
    case "depth":
      return DEPTH_KNOTS
    default:
      return scale.small ? SMALL_HEIGHT_KNOTS : HEIGHT_KNOTS
  }
}

const BAND_STEPS_S = [600, 900, 1800, 3600, 7200, 10800, 21600] as const
const MAX_BANDS = 12

/** The bands of a run whose waves arrive within `latest` seconds. */
export function arrivalScale(latest: number): FieldScale & { kind: "arrival" } {
  const end = Math.max(latest, BAND_STEPS_S[0])
  const step =
    BAND_STEPS_S.find((s) => Math.ceil(end / s) <= MAX_BANDS) ??
    BAND_STEPS_S[BAND_STEPS_S.length - 1]!
  return { kind: "arrival", step, count: Math.ceil(end / step) }
}

/** The colour of band `i` of `count`, early to late. */
export function bandRgb(theme: ThemeName, i: number, count: number): Rgb {
  return rampRgb(theme, "arrival", count > 1 ? i / (count - 1) : 0)
}

const LEVELS = 512

/** RGBA at every level of a ramp; the first interval fades in from nothing. */
function levels(theme: ThemeName, ramp: RampName, fade: boolean): Uint8Array {
  const out = new Uint8Array(LEVELS * 4)
  for (let i = 0; i < LEVELS; i += 1) {
    const position = i / (LEVELS - 1)
    out.set(rampRgb(theme, ramp, position), i * 4)
    const strength = fade ? Math.min(1, position * 7) : 1
    out[i * 4 + 3] = Math.round(255 * OPACITY * strength)
  }
  return out
}

/** A table from |value| to a level, fine enough that no knot is lost. */
const TABLE = 4096
function levelTable(knots: readonly number[]): {
  levels: Int16Array
  at: (value: number) => number
} {
  const log = knots[0]! > 0
  const lo = log ? Math.log2(knots[0]!) : 0
  const hi = log ? Math.log2(knots[7]!) : knots[7]!
  const table = new Int16Array(TABLE + 1)
  for (let i = 0; i <= TABLE; i += 1) {
    const v = lo + ((hi - lo) * i) / TABLE
    table[i] = Math.round(
      Math.max(0, knotPosition(knots, log ? 2 ** v : v)) * (LEVELS - 1)
    )
  }
  const scale = TABLE / (hi - lo)
  return {
    levels: table,
    at: (value) => {
      if (!(value >= knots[0]!)) {
        return -1
      }
      const v = log ? Math.log2(value) : value
      return table[Math.min(TABLE, Math.round((v - lo) * scale))]!
    },
  }
}

/**
 * Paints `data` (rows of `width`) into `out`, 4 bytes per value. A value that
 * is not finite, or too small to show, stays transparent.
 */
export function paintField(
  data: Float32Array,
  width: number,
  scale: FieldScale,
  theme: ThemeName,
  out: Uint8ClampedArray
): void {
  out.fill(0)
  if (scale.kind === "arrival") {
    paintBands(data, width, scale, theme, out)
    return
  }
  const { at } = levelTable(scaleKnots(scale))
  const strong = levels(
    theme,
    scale.kind === "depth"
      ? "depth"
      : scale.kind === "signed"
        ? "up"
        : "height",
    scale.kind !== "depth"
  )
  const down = scale.kind === "signed" ? levels(theme, "down", true) : null
  for (let i = 0; i < data.length; i += 1) {
    const value = data[i]!
    const table = value < 0 ? down : strong
    const level = table === null ? -1 : at(Math.abs(value))
    if (table === null || level < 0) {
      continue
    }
    const from = level * 4
    const to = i * 4
    out[to] = table[from]!
    out[to + 1] = table[from + 1]!
    out[to + 2] = table[from + 2]!
    out[to + 3] = table[from + 3]!
  }
}

/** Bands of equal time, with a line where one ends. */
function paintBands(
  data: Float32Array,
  width: number,
  scale: FieldScale & { kind: "arrival" },
  theme: ThemeName,
  out: Uint8ClampedArray
): void {
  const colours = Array.from({ length: scale.count }, (_, i) =>
    bandRgb(theme, i, scale.count)
  )
  const line: Rgb = theme === "dark" ? [10, 12, 14] : [246, 247, 248]
  const band = (i: number) => {
    const v = data[i]!
    return v >= 0 ? Math.min(scale.count - 1, Math.floor(v / scale.step)) : -1
  }
  for (let i = 0; i < data.length; i += 1) {
    const here = band(i)
    if (here < 0) {
      continue
    }
    const right = i % width < width - 1 ? band(i + 1) : here
    const below = i + width < data.length ? band(i + width) : here
    const edge =
      (right >= 0 && right !== here) || (below >= 0 && below !== here)
    const [r, g, b] = edge ? line : colours[here]!
    const to = i * 4
    out[to] = r
    out[to + 1] = g
    out[to + 2] = b
    out[to + 3] = Math.round(255 * OPACITY)
  }
}

/** The scale's colours over a surface, as a CSS gradient from left to right. */
export function scaleGradient(
  scale: Exclude<FieldScale, { kind: "arrival" }>,
  theme: ThemeName
): string {
  const ramp = (name: RampName, reverse = false) => {
    const stops = RAMPS[theme][name].map((hex, i) =>
      i === 0 && name !== "depth" ? `${hex}00` : hex
    )
    return reverse ? stops.reverse() : stops
  }
  const stops =
    scale.kind === "signed"
      ? [...ramp("down", true), ...ramp("up").slice(1)]
      : ramp(scale.kind === "depth" ? "depth" : "height")
  return `linear-gradient(to right, ${stops.join(", ")})`
}

/** Lower edges of the coast classes, m: the steps in which JMA gives heights. */
export const COAST_CLASS_EDGES = [0, 0.2, 1, 3, 5, 10] as const

/**
 * Classes 1–5. Warm, where the height of the open water is cool: a coast mark
 * lies on that field, and its height (taken to 1 m of depth) is another
 * quantity. Class 0 has no colour, it is a hollow ring.
 */
const COAST_CLASSES: Record<ThemeName, readonly string[]> = {
  dark: ["#bd373f", "#e85a13", "#fa9116", "#ffc65a", "#fff6b7"],
  light: ["#f2b036", "#d97c00", "#b84b03", "#960708", "#5b001d"],
}

/** The class (0–5) of a height at the coast; from 1 m a limit belongs below. */
export function coastClass(heightM: number): number {
  const reached = (edge: number) =>
    edge < 1 ? heightM >= edge : heightM > edge
  let i = COAST_CLASS_EDGES.length - 1
  while (i > 0 && !reached(COAST_CLASS_EDGES[i]!)) {
    i -= 1
  }
  return i
}

/**
 * The classes of a zone (`qn_tsunami::coast::height_class`), on the scale of
 * Japan or of Taiwan: the colour class each is drawn as, and its heights in m.
 */
const ZONE_CLASSES: Readonly<Record<string, readonly [number, string]>> = {
  jp_under_0_2: [0, "<0.2"],
  jp_0_2_to_1: [1, "0.2–1"],
  jp_1_to_3: [2, "1–3"],
  jp_3_to_5: [3, "3–5"],
  jp_5_to_10: [4, "5–10"],
  jp_over_10: [5, ">10"],
  tw_under_0_3: [0, "<0.3"],
  tw_0_3_to_1: [1, "0.3–1"],
  tw_1_to_3: [2, "1–3"],
  tw_over_3: [3, "≥3"],
}

/** How a zone's class is drawn and written; an unknown one shows its key. */
export function zoneClass(zone: { class: string; height_m: number }): {
  cls: number
  label: string
} {
  const known = ZONE_CLASSES[zone.class]
  return known === undefined
    ? { cls: coastClass(zone.height_m), label: zone.class }
    : { cls: known[0], label: known[1] }
}

/** A class's colour, or null for class 0. */
export function coastClassColour(theme: ThemeName, cls: number): string | null {
  return COAST_CLASSES[theme][cls - 1] ?? null
}
