import { describe, expect, it } from "vitest"

import { basemapSurfaces } from "@/map/style.ts"
import type { ThemeName } from "./tokens.ts"
import {
  arrivalScale,
  bandRgb,
  COAST_CLASS_EDGES,
  coastClass,
  coastClassColour,
  DEPTH_KNOTS,
  HEIGHT_KNOTS,
  heightScale,
  knotPosition,
  paintField,
  rampRgb,
  scaleGradient,
  scaleKnots,
  SMALL_HEIGHT_KNOTS,
  SPEED_KNOTS,
  zoneClass,
  type FieldScale,
  type Rgb,
} from "./tsunamiScale.ts"

const THEMES: ThemeName[] = ["dark", "light"]
const STOPS = [0, 1, 2, 3, 4, 5, 6, 7].map((i) => i / 7)

function rgbOf(hex: string): Rgb {
  return [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)) as Rgb
}

const linear = (v: number) => {
  const c = v / 255
  return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4
}

/** OKLab of linear RGB (Ottosson, 2020). */
function oklab([r, g, b]: readonly number[]): [number, number, number] {
  const l = Math.cbrt(0.4122214708 * r! + 0.5363325363 * g! + 0.0514459929 * b!)
  const m = Math.cbrt(0.2119034982 * r! + 0.6806995451 * g! + 0.1073969566 * b!)
  const s = Math.cbrt(0.0883024619 * r! + 0.2817188376 * g! + 0.6299787005 * b!)
  return [
    0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
  ]
}

/** What a colour looks like without the red or green cones (Machado, 2009). */
const VISION = {
  protanopia: [
    [0.152286, 1.052583, -0.204868],
    [0.114503, 0.786281, 0.099216],
    [-0.003882, -0.048116, 1.051998],
  ],
  deuteranopia: [
    [0.367322, 0.860646, -0.227968],
    [0.280085, 0.672501, 0.047413],
    [-0.01182, 0.04294, 0.968881],
  ],
}

function seen(rgb: Rgb, matrix: number[][]): [number, number, number] {
  const c = rgb.map(linear)
  return oklab(
    matrix.map((row) =>
      Math.min(
        1,
        Math.max(
          0,
          row.reduce((sum, v, i) => sum + v * c[i]!, 0)
        )
      )
    )
  )
}

/** The difference of two colours, OKLab × 100, for the worse of the two. */
function apart(a: Rgb, b: Rgb): number {
  return Math.min(
    ...Object.values(VISION).map((matrix) => {
      const [x, y] = [seen(a, matrix), seen(b, matrix)]
      return 100 * Math.hypot(...x.map((v, i) => v - y[i]!))
    })
  )
}

const lightness = (rgb: Rgb) => oklab(rgb.map(linear))[0]

describe("the ramps", () => {
  const RAMPS = ["height", "down", "up", "arrival", "depth"] as const

  it("change evenly in lightness and stay apart without red or green", () => {
    for (const theme of THEMES) {
      for (const ramp of RAMPS) {
        const stops = STOPS.map((at) => rampRgb(theme, ramp, at))
        const steps = stops
          .slice(1)
          .map((rgb, i) => lightness(rgb) - lightness(stops[i]!))
        const sign = Math.sign(steps[0]!)
        expect([theme, ramp, steps.every((v) => v * sign > 0.02)]).toEqual([
          theme,
          ramp,
          true,
        ])
        for (const [i, rgb] of stops.slice(1).entries()) {
          expect(apart(rgb, stops[i]!)).toBeGreaterThan(4.9)
        }
      }
    }
  })

  it("the strongest is the farthest from the map", () => {
    for (const theme of THEMES) {
      const sea = lightness(rgbOf(basemapSurfaces(theme)[0]!))
      for (const ramp of ["height", "down", "up"] as const) {
        const far = STOPS.map((at) =>
          Math.abs(lightness(rampRgb(theme, ramp, at)) - sea)
        )
        expect(Math.max(...far)).toBe(far[7])
      }
    }
  })

  it("the two arms of a signed field cannot be mixed up", () => {
    for (const theme of THEMES) {
      for (const at of STOPS.slice(1)) {
        const [down, up] = [
          rampRgb(theme, "down", at),
          rampRgb(theme, "up", at),
        ]
        expect(apart(down, up)).toBeGreaterThan(8)
      }
    }
  })
})

describe("the knots", () => {
  it("lie evenly along the bar", () => {
    for (const knots of [
      HEIGHT_KNOTS,
      SMALL_HEIGHT_KNOTS,
      SPEED_KNOTS,
      DEPTH_KNOTS,
    ]) {
      knots.forEach((value, i) => {
        expect(knotPosition(knots, value)).toBeCloseTo(i / 7, 12)
      })
    }
  })

  it("are logarithmic between, or linear for depths", () => {
    expect(knotPosition(HEIGHT_KNOTS, Math.sqrt(0.2 * 1))).toBeCloseTo(
      2.5 / 7,
      12
    )
    expect(knotPosition(DEPTH_KNOTS, 25)).toBeCloseTo(0.5 / 7, 12)
    expect(knotPosition(HEIGHT_KNOTS, 0.009)).toBe(-1)
    expect(knotPosition(HEIGHT_KNOTS, Number.NaN)).toBe(-1)
    expect(knotPosition(HEIGHT_KNOTS, 35)).toBe(1)
  })

  it("those of small waves come in below 5 cm only", () => {
    const knots = (limit: number) => scaleKnots(heightScale("height", limit))
    expect(knots(0.049)).toBe(SMALL_HEIGHT_KNOTS)
    expect(knots(-0.049)).toBe(SMALL_HEIGHT_KNOTS)
    expect(knots(0.05)).toBe(HEIGHT_KNOTS)
    expect(knots(12)).toBe(HEIGHT_KNOTS)
  })
})

describe("painting a field", () => {
  const paint = (
    values: number[],
    scale: FieldScale,
    width = values.length
  ) => {
    const out = new Uint8ClampedArray(values.length * 4).fill(9)
    paintField(new Float32Array(values), width, scale, "dark", out)
    return Array.from({ length: values.length }, (_, i) =>
      Array.from(out.slice(i * 4, i * 4 + 4))
    )
  }

  it("leaves dry land and still water clear", () => {
    const pixels = paint([Number.NaN, 0, 0.005, 3], heightScale("height", 3))
    expect(pixels.slice(0, 3).map((p) => p[3])).toEqual([0, 0, 0])
    expect(pixels[3]![3]).toBe(235)
  })

  it("gives a height the colour of the legend", () => {
    const pixels = paint([1, 5, 40], heightScale("height", 40))
    const wanted = [3 / 7, 5 / 7, 1].map((at) => rampRgb("dark", "height", at))
    pixels.forEach((pixel, i) => {
      wanted[i]!.forEach((v, k) => {
        expect(Math.abs(pixel[k]! - v)).toBeLessThanOrEqual(2)
      })
    })
  })

  it("paints a trough and a crest of one height in the two arms", () => {
    const [trough, crest] = paint([-3, 3], heightScale("signed", 3))
    const near = (pixel: number[], rgb: Rgb) =>
      rgb.every((v, k) => Math.abs(pixel[k]! - v) <= 2)
    expect(near(trough!, rampRgb("dark", "down", 4 / 7))).toBe(true)
    expect(near(crest!, rampRgb("dark", "up", 4 / 7))).toBe(true)
  })

  it("draws arrivals in bands with a line between them", () => {
    const scale: FieldScale = { kind: "arrival", step: 600, count: 2 }
    const pixels = paint([0, 599, 600, 900, Number.NaN], scale)
    expect(pixels[0]!.slice(0, 3)).toEqual(bandRgb("dark", 0, 2))
    // The last pixel of the first band is the line.
    expect(pixels[1]!.slice(0, 3)).not.toEqual(bandRgb("dark", 0, 2))
    expect(pixels[3]!.slice(0, 3)).toEqual(bandRgb("dark", 1, 2))
    expect(pixels[4]![3]).toBe(0)
  })
})

it("arrival bands are round and at most twelve", () => {
  expect(arrivalScale(100)).toEqual({ kind: "arrival", step: 600, count: 1 })
  expect(arrivalScale(7200)).toEqual({ kind: "arrival", step: 600, count: 12 })
  expect(arrivalScale(7300)).toMatchObject({ step: 900, count: 9 })
  expect(arrivalScale(24 * 3600)).toMatchObject({ step: 7200, count: 12 })
  expect(arrivalScale(48 * 3600)).toMatchObject({ step: 21_600, count: 8 })
})

it("a legend's gradient has the ramp's colours, a signed one both arms'", () => {
  const stops = (scale: Parameters<typeof scaleGradient>[0]) =>
    scaleGradient(scale, "light").match(/#[0-9a-f]+/g)
  expect(stops({ kind: "height", small: false })).toHaveLength(8)
  expect(stops({ kind: "signed", small: false })).toHaveLength(15)
})

describe("the classes of heights at the coast", () => {
  it("have the limits of the engine's", () => {
    const heights = [0, 0.19, 0.2, 1, 1.01, 3, 5, 5.1, 10, 10.1]
    expect(heights.map(coastClass)).toEqual([0, 0, 1, 1, 2, 2, 3, 4, 4, 5])
    expect(coastClass(Number.NaN)).toBe(0)
  })

  it("a zone keeps the class of its country's scale", () => {
    expect(zoneClass({ class: "jp_over_10", height_m: 12 })).toEqual({
      cls: 5,
      label: ">10",
    })
    expect(zoneClass({ class: "tw_0_3_to_1", height_m: 0.9 })).toEqual({
      cls: 1,
      label: "0.3–1",
    })
    expect(zoneClass({ class: "tw_over_3", height_m: 12 }).label).toBe("≥3")
    // A class of another scale is drawn by its height and named by its key.
    expect(zoneClass({ class: "cl_1_to_3", height_m: 2 })).toEqual({
      cls: 2,
      label: "cl_1_to_3",
    })
  })

  it("have colours that stay apart without red or green", () => {
    for (const theme of THEMES) {
      expect(coastClassColour(theme, 0)).toBeNull()
      const colours = COAST_CLASS_EDGES.slice(1).map((_, i) =>
        rgbOf(coastClassColour(theme, i + 1)!)
      )
      for (const [i, colour] of colours.slice(1).entries()) {
        expect(apart(colour, colours[i]!)).toBeGreaterThan(8)
      }
    }
  })
})
