import { expect, it } from "vitest"

import { translate } from "@/i18n/index.ts"
import { FILTER_PRESETS, filterLabel } from "@/state/filters.ts"
import { customFilter, filterInputs, isPreset } from "./filter.ts"

it("reads the custom inputs as high-pass, low-pass or band-pass", () => {
  expect(customFilter("1", "")).toEqual({
    filter: { kind: "highpass", low_hz: 1 },
  })
  expect(customFilter("", " 5 ")).toEqual({
    filter: { kind: "lowpass", high_hz: 5 },
  })
  expect(customFilter("0.5", "12.5")).toEqual({
    filter: { kind: "bandpass", low_hz: 0.5, high_hz: 12.5 },
  })
  expect(customFilter("0,5", "")).toEqual({
    filter: { kind: "highpass", low_hz: 0.5 },
  })
})

it("refuses empty, non-positive and reversed corners", () => {
  expect(customFilter("", "")).toEqual({ error: "empty" })
  expect(customFilter("abc", "")).toEqual({ error: "number" })
  expect(customFilter("0", "5")).toEqual({ error: "number" })
  expect(customFilter("-1", "")).toEqual({ error: "number" })
  expect(customFilter("8", "2")).toEqual({ error: "order" })
  expect(customFilter("2", "2")).toEqual({ error: "order" })
})

it("knows the presets and labels a custom filter with its corners", () => {
  expect(FILTER_PRESETS.every(isPreset)).toBe(true)
  expect(isPreset({ kind: "bandpass", low_hz: 0.2, high_hz: 3 })).toBe(false)
  const t = (key: string) => translate("zh-TW", key)
  expect(filterLabel({ kind: "bandpass", low_hz: 0.2, high_hz: 3 }, t)).toBe(
    "帶通 0.2–3 Hz"
  )
  expect(filterInputs({ kind: "bandpass", low_hz: 0.2, high_hz: 3 })).toEqual({
    low: "0.2",
    high: "3",
  })
  expect(filterInputs({ kind: "highpass", low_hz: 2 })).toEqual({
    low: "2",
    high: "",
  })
  expect(filterInputs({ kind: "lowpass", high_hz: 5 })).toEqual({
    low: "",
    high: "5",
  })
  expect(filterInputs({ kind: "none" })).toEqual({ low: "", high: "" })
})
