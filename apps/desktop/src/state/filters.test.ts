import { expect, it } from "vitest"

import { translate } from "@/i18n/index.ts"
import { FILTER_PRESETS, filterChipText, filterLabel } from "./filters.ts"

it("labels every preset with its corners", () => {
  const t = (key: string) => translate("zh-TW", key)
  expect(FILTER_PRESETS.map((item) => filterLabel(item, t))).toEqual([
    "不濾波",
    "高通 1 Hz",
    "高通 2 Hz",
    "帶通 1–10 Hz",
    "帶通 2–8 Hz",
    "帶通 0.5–5 Hz",
    "低通 5 Hz",
  ])
  const en = (key: string) => translate("en", key)
  expect(
    filterLabel({ kind: "bandpass", low_hz: 0.25, high_hz: 12.5 }, en)
  ).toBe("Band-pass 0.25–12.5 Hz")
})

it("writes the plot's filter chip with its order and direction", () => {
  const t = (key: string) => translate("zh-TW", key)
  const en = (key: string) => translate("en", key)
  expect(filterChipText({ kind: "none" }, t)).toBe("不濾波")
  expect(filterChipText({ kind: "bandpass", low_hz: 1, high_hz: 10 }, t)).toBe(
    "帶通 1–10 Hz · 4 階 · 單向"
  )
  expect(
    filterChipText(
      { kind: "highpass", low_hz: 2, order: 6, zero_phase: true },
      en
    )
  ).toBe("High-pass 2 Hz · O6 · 2-way")
  // A live window runs a two-way filter one-way.
  expect(
    filterChipText({ kind: "lowpass", high_hz: 5, zero_phase: true }, en, false)
  ).toBe("Low-pass 5 Hz · O4 · 1-way")
})
