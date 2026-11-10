import { expect, it } from "vitest"

import { freqTickPlaces } from "./spectro.ts"

it("places frequency ticks inside the row and marks only the top one", () => {
  const placed = freqTickPlaces(
    [
      { f: 10, label: "10" },
      { f: 20, label: "20" },
      { f: 50, label: "50" },
    ],
    50,
    100,
    10
  )
  expect(placed.map((tick) => tick.text)).toEqual(["50 Hz", "20", "10"])
  expect(placed[0]?.top).toBeCloseTo(0.05)
  expect(placed[1]?.top).toBeCloseTo(0.6)
  expect(placed[2]?.top).toBeCloseTo(0.8)
})

it("skips ticks that would not fit the row", () => {
  const ticks = [
    { f: 10, label: "10" },
    { f: 20, label: "20" },
    { f: 40, label: "40" },
  ]
  expect(freqTickPlaces(ticks, 40, 8, 10)).toEqual([])
  expect(freqTickPlaces(ticks, 40, 30, 16).map((tick) => tick.text)).toEqual([
    "40 Hz",
  ])
  expect(freqTickPlaces([], 40, 80)).toEqual([])
  expect(freqTickPlaces(ticks, 0, 80)).toEqual([])
  expect(
    freqTickPlaces([{ f: Number.NaN, label: "no" }, { f: 80, label: "80" }], 40, 80).map(
      (tick) => tick.text
    )
  ).toEqual([])
})
