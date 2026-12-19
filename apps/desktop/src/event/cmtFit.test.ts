import { expect, it } from "vitest"

import {
  ccLevel,
  ccText,
  distanceText,
  fitPeak,
  fitPolyline,
  scaleBarSeconds,
  sharedWindowS,
  shiftText,
} from "./cmtFit.ts"

it("normalises a station by its largest observed or synthetic sample", () => {
  expect(
    fitPeak({
      obs: [[1, -3], null, [2]],
      syn: [[0.5], [Number.NaN, -4], null],
    })
  ).toBe(4)
  expect(fitPeak({ obs: [null, null, null], syn: [null, null, null] })).toBe(0)
})

it("draws a trace about mid height with the peak at 0.84 of the half height", () => {
  expect(fitPolyline([0, 1, -1], 1, 100, 40)).toBe(
    "0.0,20.0 50.0,3.2 100.0,36.8"
  )
  // A gap is drawn at zero; too few samples or no peak draws nothing.
  expect(fitPolyline([Number.NaN, 0], 1, 10, 10)).toBe("0.0,5.0 10.0,5.0")
  expect(fitPolyline([1], 1, 10, 10)).toBe("")
  expect(fitPolyline([1, 2], 0, 10, 10)).toBe("")
})

it("sizes the time scale bar to a round step within a third of the window", () => {
  expect(scaleBarSeconds(150)).toBe(30)
  expect(scaleBarSeconds(60)).toBe(15)
  expect(scaleBarSeconds(200)).toBe(60)
  expect(scaleBarSeconds(0.2)).toBe(0.1)
  expect(scaleBarSeconds(0)).toBeNull()
  expect(scaleBarSeconds(Number.NaN)).toBeNull()
})

it("shares one window when every fit's is within 1 %", () => {
  expect(sharedWindowS([{ window_len_s: 150 }, { window_len_s: 150.9 }])).toBe(
    150
  )
  expect(
    sharedWindowS([{ window_len_s: 150 }, { window_len_s: 120 }])
  ).toBeNull()
  expect(sharedWindowS([])).toBeNull()
})

it("writes distance, shift and correlation as the chart standard says", () => {
  expect(distanceText(45.26)).toBe("45.3")
  expect(distanceText(123.6)).toBe("124")
  expect(shiftText(1.24)).toBe("+1.2")
  expect(shiftText(-0.86)).toBe("\u22120.9")
  expect(shiftText(0.02)).toBe("0.0")
  expect(ccText(0.871)).toBe("0.87")
  expect(ccText(null)).toBe("—")
  expect(ccLevel(0.6)).toBe("ok")
  expect(ccLevel(0.45)).toBe("warn")
  expect(ccLevel(0.1)).toBe("danger")
  expect(ccLevel(null)).toBe("none")
})
