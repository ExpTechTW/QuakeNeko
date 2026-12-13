import { expect, it } from "vitest"

import { translate } from "@/i18n/index.ts"
import { FILTER_PRESETS, filterLabel } from "./filters.ts"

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
