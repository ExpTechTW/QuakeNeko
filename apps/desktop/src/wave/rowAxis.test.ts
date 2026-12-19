import { expect, it } from "vitest"

import type { Row } from "@/engine/frame.ts"
import {
  AMPLITUDE_LABEL_MIN_PX,
  amplitudeTicks,
  isTimeSeries,
  rowMeta,
  scaleOwnLine,
  scaleTick,
  traceInsetPx,
  valueY,
  ZERO_LINE_MIN_PX,
  zeroLineY,
} from "./rowAxis.ts"

type AxisRow = Pick<Row, "mode" | "rate" | "yMin" | "yMax">

function row(yMin: number, yMax: number, mode: Row["mode"] = "columns") {
  return { mode, rate: 100, yMin, yMax } satisfies AxisRow
}

it("knows which rows plot samples against time", () => {
  expect(isTimeSeries(row(0, 1))).toBe(true)
  expect(isTimeSeries(row(0, 1, "polyline"))).toBe(true)
  expect(isTimeSeries(row(0, 1, "spectrogram"))).toBe(false)
  expect(isTimeSeries(row(0, 1, "xy"))).toBe(false)
})

it("keeps the renderers' margin: 3 device pixels, at most a tenth of the row", () => {
  expect(traceInsetPx(100)).toBe(3)
  expect(traceInsetPx(100, 2)).toBe(1.5)
  expect(traceInsetPx(20)).toBe(2)
  expect(traceInsetPx(100, 0)).toBe(3)
})

it("maps a value into the row inside its margin", () => {
  const r = row(-100, 100)
  expect(valueY(r, 100, 106, 3)).toBe(3)
  expect(valueY(r, -100, 106, 3)).toBe(103)
  expect(valueY(r, 0, 106, 3)).toBe(53)
  expect(valueY(r, 101, 106, 3)).toBeNull()
  expect(valueY(row(5, 5), 5, 106, 3)).toBeNull()
})

it("draws a zero line only where zero is on a tall enough time series", () => {
  expect(ZERO_LINE_MIN_PX).toBe(40)
  expect(zeroLineY(row(-50, 150), 46, 3)).toBe(3 + 0.75 * 40)
  expect(zeroLineY(row(-50, 150), 39, 3)).toBeNull()
  // A raw trace on its offset: zero is not on the plot.
  expect(zeroLineY(row(9000, 16000), 100, 3)).toBeNull()
  expect(zeroLineY(row(0, 100), 100, 3)).toBeNull()
  expect(zeroLineY(row(-1, 1, "spectrogram"), 100, 3)).toBeNull()
})

it("writes scale ticks with a true minus sign", () => {
  expect(scaleTick(3520)).toBe("3.5k")
  expect(scaleTick(-3520)).toBe("\u22123.5k")
  expect(scaleTick(0)).toBe("0")
  expect(scaleTick(-12)).toBe("\u221212")
})

it("labels the limits and zero at the right edge of a tall row", () => {
  expect(AMPLITUDE_LABEL_MIN_PX).toBe(60)
  const r = row(-3400, 3600)
  const ticks = amplitudeTicks(r, 100, 3, 13)
  expect(ticks.map((tick) => tick.text)).toEqual(["3.6k", "0", "\u22123.4k"])
  // Each label stays inside the row, nudged off its edge by half a label.
  expect(ticks[0]?.center).toBe(6.5)
  expect(ticks[2]?.center).toBe(93.5)
  expect(ticks[1]?.center).toBeCloseTo(3 + (3600 / 7000) * 94, 6)
  // Short rows have none; spectrograms and spectra have their own axes.
  expect(amplitudeTicks(r, 59, 3, 13)).toEqual([])
  expect(amplitudeTicks(row(-1, 1, "spectrogram"), 100, 3, 13)).toEqual([])
  expect(amplitudeTicks(row(1, 1), 100, 3, 13)).toEqual([])
  // Without zero (a warning sits at the row's middle), and when zero would
  // land on a limit's label it gives way to the limit.
  expect(amplitudeTicks(r, 100, 3, 13, false).map((tick) => tick.text)).toEqual(
    ["3.6k", "\u22123.4k"]
  )
  expect(
    amplitudeTicks(row(-100, 9900), 100, 3, 13).map((tick) => tick.text)
  ).toEqual(["9.9k", "\u2212100"])
})

it("puts the unit beside the scale, before the rate", () => {
  expect(rowMeta(row(-3500, 3500), "counts")).toEqual({
    scale: "±3.5k counts",
    rate: "100 Hz",
    text: "±3.5k counts · 100 Hz",
  })
  expect(rowMeta({ ...row(0, 100), rate: 20 }, "counts").text).toBe(
    "±50 counts · 20 Hz"
  )
  expect(rowMeta(row(0, 1, "spectrogram"), "counts")).toEqual({
    scale: null,
    rate: "100 Hz",
    text: "100 Hz",
  })
  expect(rowMeta({ ...row(0, 1, "xy"), rate: 0 }, "counts").text).toBe("— Hz")
})

it("gives the scale a line of its own once the row has room for three", () => {
  // Compact (12 / 10 px): 16.2 + 26 + 8 = 50.2 px.
  expect(scaleOwnLine(48, 12, 10)).toBe(false)
  expect(scaleOwnLine(50, 12, 10)).toBe(false)
  expect(scaleOwnLine(51, 12, 10)).toBe(true)
  // Standard and spacious: their shortest rows (64, 80 px) already have room.
  expect(scaleOwnLine(64, 13, 11)).toBe(true)
  expect(scaleOwnLine(80, 15, 12)).toBe(true)
  expect(scaleOwnLine(59, 15, 12)).toBe(false)
})
