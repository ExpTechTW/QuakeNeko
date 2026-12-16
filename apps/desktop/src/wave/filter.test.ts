import { expect, it } from "vitest"

import { translate } from "@/i18n/index.ts"
import { FILTER_PRESETS, filterLabel } from "@/state/filters.ts"
import { readFilter, sameFilter } from "@/state/workspace.ts"
import {
  customFilter,
  filterFormState,
  filterInputs,
  isPreset,
} from "./filter.ts"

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

it("supports explicit kind, custom Butterworth order and zero-phase direction", () => {
  expect(
    customFilter("0.5", "10", {
      kind: "highpass",
      orderText: "2",
      zeroPhase: true,
    })
  ).toEqual({
    filter: { kind: "highpass", low_hz: 0.5, order: 2, zero_phase: true },
  })
  expect(
    customFilter("1", "8", {
      kind: "lowpass",
      orderText: "6",
      zeroPhase: false,
    })
  ).toEqual({
    filter: { kind: "lowpass", high_hz: 8, order: 6 },
  })
  expect(
    customFilter("1", "10", {
      kind: "bandpass",
      orderText: "4",
      zeroPhase: true,
    })
  ).toEqual({
    filter: { kind: "bandpass", low_hz: 1, high_hz: 10, zero_phase: true },
  })
  expect(customFilter("1", "10", { kind: "bandpass", orderText: "0" })).toEqual({
    error: "filter_order",
  })
  expect(
    customFilter("1", "10", { kind: "bandpass", orderText: "20" })
  ).toEqual({
    filter: { kind: "bandpass", low_hz: 1, high_hz: 10, order: 20 },
  })
  expect(
    customFilter("1", "10", { kind: "bandpass", orderText: "21" })
  ).toEqual({
    error: "filter_order",
  })
  expect(
    customFilter("1", "10", { kind: "bandpass", orderText: "2.5" })
  ).toEqual({
    error: "filter_order",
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

it("knows the presets, labels custom order/direction, and persists extras", () => {
  expect(FILTER_PRESETS.every(isPreset)).toBe(true)
  expect(isPreset({ kind: "bandpass", low_hz: 0.2, high_hz: 3 })).toBe(false)
  expect(
    isPreset({ kind: "bandpass", low_hz: 1, high_hz: 10, order: 2 })
  ).toBe(false)
  expect(
    isPreset({ kind: "bandpass", low_hz: 1, high_hz: 10, zero_phase: true })
  ).toBe(false)

  const t = (key: string) => translate("zh-TW", key)
  expect(filterLabel({ kind: "bandpass", low_hz: 0.2, high_hz: 3 }, t)).toBe(
    "帶通 0.2–3 Hz"
  )
  expect(
    filterLabel(
      { kind: "bandpass", low_hz: 1, high_hz: 10, order: 2, zero_phase: true },
      t
    )
  ).toBe("帶通 1–10 Hz · 2 階 · 雙向")
  expect(
    sameFilter(
      { kind: "highpass", low_hz: 1, order: 4, zero_phase: false },
      { kind: "highpass", low_hz: 1 }
    )
  ).toBe(true)
  expect(
    readFilter({
      kind: "bandpass",
      low_hz: 0.5,
      high_hz: 8,
      order: 6,
      zero_phase: true,
    })
  ).toEqual({
    kind: "bandpass",
    low_hz: 0.5,
    high_hz: 8,
    order: 6,
    zero_phase: true,
  })
  expect(
    filterFormState({
      kind: "highpass",
      low_hz: 2,
      order: 6,
      zero_phase: true,
    })
  ).toEqual({
    kind: "highpass",
    low: "2",
    high: "10",
    order: "6",
    zeroPhase: true,
  })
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
