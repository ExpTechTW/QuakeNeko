import { expect, it } from "vitest"

import {
  XY_INSET,
  axisTickMarks,
  xFraction,
  xyFromPointer,
  xyPlotRect,
  yFraction,
  type XyScale,
} from "./xy.ts"

const logScale: XyScale = {
  xMin: 1,
  xMax: 100,
  yMin: -40,
  yMax: 0,
  xLog: true,
}

const linear: XyScale = {
  xMin: -10,
  xMax: 10,
  yMin: 0,
  yMax: 100,
  xLog: false,
}

it("maps linear axes and log10 frequency", () => {
  expect(xFraction(-10, linear)).toBeCloseTo(0)
  expect(xFraction(0, linear)).toBeCloseTo(0.5)
  expect(xFraction(10, linear)).toBeCloseTo(1)
  expect(yFraction(0, linear)).toBeCloseTo(0)
  expect(yFraction(100, linear)).toBeCloseTo(1)
  expect(yFraction(50, linear)).toBeCloseTo(0.5)

  expect(xFraction(1, logScale)).toBeCloseTo(0)
  expect(xFraction(10, logScale)).toBeCloseTo(0.5)
  expect(xFraction(100, logScale)).toBeCloseTo(1)
  expect(xFraction(0, logScale)).toBeNull()
  expect(xFraction(-3, logScale)).toBeNull()
  expect(yFraction(-40, logScale)).toBeCloseTo(0)
  expect(yFraction(0, logScale)).toBeCloseTo(1)
})

it("reads the pointer back through the same mapping", () => {
  const rect = xyPlotRect("spectra", 400, 120)
  const mid = xyFromPointer(
    rect.left + rect.width / 2,
    rect.top + rect.height / 2,
    rect,
    logScale
  )
  expect(mid?.x).toBeCloseTo(10)
  expect(mid?.y).toBeCloseTo(-20)
  expect(
    xyFromPointer(rect.left - 2, rect.top, rect, logScale)
  ).toBeNull()
  const corner = xyFromPointer(rect.left, rect.top + rect.height, rect, linear)
  expect(corner?.x).toBeCloseTo(-10)
  expect(corner?.y).toBeCloseTo(0)
})

it("gives spectra the row width and particle motion a centred square", () => {
  const spectra = xyPlotRect("spectra", 400, 120)
  expect(spectra.left).toBe(XY_INSET.left)
  expect(spectra.top).toBe(XY_INSET.top)
  expect(spectra.width).toBe(400 - XY_INSET.left - XY_INSET.right)
  expect(spectra.height).toBe(120 - XY_INSET.top - XY_INSET.bottom)

  const particle = xyPlotRect("particle", 400, 120)
  expect(particle.width).toBeCloseTo(particle.height)
  expect(particle.width).toBeLessThan(100)
  expect(particle.width).toBeCloseTo(120 - 14 - 14)
  expect(particle.left).toBeCloseTo((400 - particle.width) / 2)
  expect(particle.top).toBeCloseTo(14)

  const tall = xyPlotRect("particle", 800, 200)
  expect(tall.width).toBeGreaterThanOrEqual(100)
  expect(tall.width).toBeCloseTo(200 - XY_INSET.top - XY_INSET.bottom)
  expect(tall.top).toBeCloseTo(XY_INSET.top)
})

it("drops tick labels that would cover a neighbour", () => {
  const rect = xyPlotRect("spectra", 400, 160)
  const kept = axisTickMarks(
    [
      { v: 1, label: "1" },
      { v: 10, label: "10" },
      { v: 100, label: "100" },
    ],
    "x",
    rect,
    logScale,
    400,
    160
  )
  expect(kept.map((tick) => tick.text)).toEqual(["1", "10", "100"])

  const crowded = axisTickMarks(
    [
      { v: 0, label: "low" },
      { v: 0.2, label: "next" },
      { v: 10, label: "high" },
    ],
    "x",
    rect,
    linear,
    400,
    160
  )
  expect(crowded.map((tick) => tick.text)).toEqual(["low", "high"])
})

it("keeps both end y ticks clear of the titles and the x labels", () => {
  const rect = xyPlotRect("spectra", 400, 160)
  const marks = axisTickMarks(
    [
      { v: -40, label: "-40" },
      { v: 0, label: "0" },
    ],
    "y",
    rect,
    logScale,
    400,
    160
  )
  expect(marks.map((tick) => tick.text).sort()).toEqual(["-40", "0"])
  const top = marks.find((tick) => tick.text === "0")
  const bottom = marks.find((tick) => tick.text === "-40")
  expect(top && top.y - 6).toBeGreaterThanOrEqual(14)
  expect(bottom && bottom.y + 6).toBeLessThanOrEqual(rect.top + rect.height)
  expect(bottom && bottom.y).toBeLessThan(rect.top + rect.height)
})

it("hides particle tick labels when the square is under 100 px", () => {
  const rect = xyPlotRect("particle", 400, 90)
  expect(rect.width).toBeLessThan(100)
  const scale = { xMin: -10, xMax: 10, yMin: -10, yMax: 10, xLog: false }
  expect(
    axisTickMarks([{ v: 0, label: "0" }], "x", rect, scale, 400, 90, "particle")
  ).toEqual([])
  expect(
    axisTickMarks(
      [{ v: -7423, label: "-7423" }],
      "y",
      rect,
      scale,
      400,
      90,
      "particle"
    )
  ).toEqual([])
})

it("keeps only the end spectra labels on a short row, and never stacks long ones", () => {
  const short = xyPlotRect("spectra", 400, 64)
  const ends = axisTickMarks(
    [
      { v: -40, label: "-40" },
      { v: -20, label: "-20" },
      { v: 0, label: "0" },
    ],
    "y",
    short,
    logScale,
    400,
    64,
    "spectra"
  )
  expect(ends.every((tick) => tick.text !== "-20")).toBe(true)

  const rect = xyPlotRect("spectra", 400, 160)
  const piled = axisTickMarks(
    [
      { v: 50, label: "-7423" },
      { v: 52, label: "7423" },
    ],
    "y",
    rect,
    linear,
    400,
    160,
    "spectra"
  )
  expect(piled).toHaveLength(1)
})
