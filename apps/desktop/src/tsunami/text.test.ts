import { describe, expect, it } from "vitest"

import type { TsunamiParameter } from "@/engine/tsunami.ts"
import { MOCK_CATALOG } from "@/engine/tsunamiMockCatalog.ts"
import { LOCALES, translate } from "@/i18n/index.ts"
import { CAUTION_SECTION } from "./keys.ts"
import {
  afterText,
  areaText,
  cautionText,
  countedText,
  countryName,
  countText,
  durationText,
  errorText,
  etaText,
  latText,
  lonText,
  methodText,
  parameterLabel,
  parameterValue,
  placeName,
  powerText,
  provenanceMark,
  provenanceReason,
  wordText,
  type TextContext,
} from "./text.ts"

const en = (key: string) => translate("en", key)
const zh = (key: string) => translate("zh-TW", key)
const context: TextContext = {
  t: en,
  locale: "en",
  offsetSeconds: 8 * 3600,
  catalog: MOCK_CATALOG,
}

describe("times", () => {
  it("a length of time has hours once there are any", () => {
    expect(durationText(0, en)).toBe("0 s")
    expect(durationText(59.4, en)).toBe("59 s")
    expect(durationText(59.6, en)).toBe("1 min 0 s")
    expect(durationText(754, en)).toBe("12 min 34 s")
    expect(durationText(3600, en)).toBe("1 h 0 min")
    expect(durationText(3599.6, en)).toBe("1 h 0 min")
    expect(durationText(19_170, en)).toBe("5 h 20 min")
    expect(durationText(48 * 3600, en)).toBe("48 h 0 min")
    expect(durationText(-5, en)).toBe("0 s")
  })

  it("the time left says of what, and when it is not known", () => {
    expect(etaText({ eta_s: 9000, eta_of: "run" }, zh)).toBe(
      zh("tsunami.eta_run").replace("{time}", durationText(9000, zh))
    )
    expect(etaText({ eta_s: 9000, eta_of: "run" }, zh)).toContain(
      "2 小時 30 分"
    )
    expect(etaText({ eta_s: 40, eta_of: "stage" }, en)).not.toBe(
      etaText({ eta_s: 40, eta_of: "run" }, en)
    )
    expect(etaText({ eta_s: null, eta_of: "run" }, en)).toBe(
      en("tsunami.eta_unknown")
    )
  })

  it("a time after the origin is hours and minutes", () => {
    expect(afterText(0)).toBe("0:00")
    expect(afterText(65 * 60)).toBe("1:05")
    expect(afterText(29.9)).toBe("0:00")
    expect(afterText(30 * 3600)).toBe("30:00")
    expect(afterText(null)).toBe("—")
  })
})

describe("numbers and places", () => {
  it("names the hemisphere, past 180° too", () => {
    expect(latText(-12.345)).toBe("12.35°S")
    expect(lonText(121.6)).toBe("121.60°E")
    expect(lonText(200)).toBe("160.00°W")
    expect(areaText({ west: 118, east: 200, south: -5, north: 30 })).toBe(
      "118.0°E–160.0°W · 5.0°S–30.0°N"
    )
  })

  it("groups counts and writes powers of ten", () => {
    expect(countText(411_390)).toBe("411,390")
    expect(countText(999)).toBe("999")
    expect(powerText(3.98e22)).toBe("3.98×10²²")
    expect(powerText(9.999e8)).toBe("1.00×10⁹")
    expect(powerText(0)).toBe("0")
  })

  it("the progress of a stage is in its own unit", () => {
    const run = { done: 21_300_000, total: 42_600_000 }
    expect(countedText({ stage: "bathymetry", ...run }, en)).toBe(
      "21.3 / 42.6 MB"
    )
    expect(countedText({ stage: "solve", done: 10, total: 2336 }, en)).toBe(
      "10 / 2,336 steps"
    )
    expect(countedText({ stage: "source", done: 1, total: 3 }, en)).toBe(
      "1 / 3 faults"
    )
    expect(countedText({ stage: "solve", done: 0, total: 0 }, en)).toBeNull()
  })

  it("a country in the page's language; an unknown code as it is", () => {
    expect(countryName("JP", "en")).toBe("Japan")
    expect(countryName("JP", "ja")).toBe("日本")
    expect(countryName("", "en")).toBe("")
  })

  it("a local name where it can be read, else the English one", () => {
    const place = { name: "花蓮", name_en: "Hualien" }
    expect(["zh-TW", "zh-CN", "ja"].map((l) => placeName(place, l))).toEqual([
      "花蓮",
      "花蓮",
      "花蓮",
    ])
    expect(["en", "ko"].map((l) => placeName(place, l))).toEqual([
      "Hualien",
      "Hualien",
    ])
    expect(placeName({ name: "Naha", name_en: "" }, "en")).toBe("Naha")
  })
})

describe("where a value comes from", () => {
  const parameter = (
    provenance: TsunamiParameter["provenance"],
    method = ""
  ) => ({ provenance, method })

  it("has a word for each kind", () => {
    const kinds = [
      "entered",
      { event: "cmt" },
      "derived",
      "default",
      "assumed",
      "missing",
      "unused",
    ] as const
    expect(kinds.map((kind) => provenanceMark(kind, zh).label)).toEqual([
      "填寫",
      "事件解算",
      "推導",
      "預設",
      "假設",
      "未填",
      "此模式不用",
    ])
  })

  it("says who gave an event's value and how a derived one was found", () => {
    expect(provenanceReason(parameter({ event: "held_depth" }), en)).toBe(
      en("tsunami.giver_held_depth")
    )
    expect(provenanceReason(parameter("derived", "slab"), en)).toBe(
      en("tsunami.method_slab")
    )
    expect(
      provenanceReason(parameter({ event: "cmt" }, "plane_low_dip"), en)
    ).toBe(`${en("tsunami.giver_cmt")} · ${en("tsunami.method_plane_low_dip")}`)
    expect(provenanceReason(parameter("entered"), en)).toBe("")
  })
})

describe("the engine's names", () => {
  it("an unknown name shows itself, never nothing", () => {
    expect(parameterLabel("new_thing", en)).toBe("new_thing")
    expect(methodText("new_rule", en)).toBe("new_rule")
    expect(cautionText({ key: "new_caution", values: [] }, en)).toBe(
      "new_caution"
    )
    expect(wordText("new_word", context)).toBe("new_word")
    expect(
      provenanceReason(
        { provenance: { event: "tide" as "cmt" }, method: "" },
        en
      )
    ).toBe("tide")
  })

  it("names of models and relations come from the catalogue", () => {
    expect(wordText("jagurs", context)).toBe("JAGURS")
    // One paper gives a relation for the interface and one for the slab.
    expect(wordText("strasser_interface", context)).toBe(
      "Strasser et al. (2010) · plate interface"
    )
    expect(wordText("strasser_intraslab", context)).toBe(
      "Strasser et al. (2010) · inside the slab"
    )
    expect(wordText("jagurs", { ...context, catalog: null })).toBe("jagurs")
    expect(wordText("interface", context)).toBe("Plate interface")
  })

  it("a repeated parameter says which grid it is about", () => {
    expect(parameterLabel("grid_cell", en, 2)).toBe("Grid 2: cell")
  })

  it("every caution fills its places in every language", () => {
    for (const locale of LOCALES) {
      const t = (key: string) => translate(locale, key)
      for (const key of Object.keys(CAUTION_SECTION)) {
        const text = cautionText({ key, values: [12.5, 40, 3] }, t)
        expect([locale, key, /[{}]/.test(text)]).toEqual([locale, key, false])
      }
    }
  })

  it("numbers in a caution have the decimals they need", () => {
    const text = (values: number[]) =>
      cautionText({ key: "moment_mismatch", values }, en)
    expect(text([7.42, 8])).toBe(
      "The fault size and slip make Mw 8, not 7.42. The size and slip are used."
    )
    expect(text([7.5, 7.1])).toContain("Mw 7.1, not 7.5")
  })
})

describe("a parameter's value", () => {
  const show = (value: TsunamiParameter["value"], decimals = 0, key = "x") =>
    parameterValue({ key, value, decimals }, context)

  it("shows each type as it reads", () => {
    expect(show({ type: "number", value: 23.836 }, 3)).toBe("23.836")
    expect(show({ type: "number", value: 411_390 })).toBe("411,390")
    expect(show({ type: "number", value: 1.7e20 }, 2, "m0")).toBe("1.70×10²⁰")
    expect(show({ type: "flag", value: false })).toBe("No")
    expect(show({ type: "text", value: "630 × 525" })).toBe("630 × 525")
    expect(show({ type: "time", value: 1_712_102_289 })).toBe(
      "2024-04-03 07:58:09 UTC+8"
    )
    expect(show({ type: "none" })).toBe("—")
  })
})

it("an error names the field it is about", () => {
  const error = (key: string, what: string | null, message: string) =>
    errorText({ key, what, message }, zh)
  expect(error("missing", "lat", "lat is not usable: missing")).toBe(
    "請填寫「震央緯度」。"
  )
  expect(
    error("input", "dip", "dip is not usable: 95 is not between 0 and 90")
  ).toBe("「傾角」必須介於 0 到 90 之間。")
  expect(error("input", "faults", "faults is not usable: no fault slips")).toBe(
    "「多片斷層的震源模型」的值無法使用（no fault slips）"
  )
  expect(
    error("bathymetry", null, "a data file is damaged: gebco.pack")
  ).toMatch(/：gebco\.pack$/)
  expect(error("data", null, "timed out")).toContain("timed out")
  expect(error("start", null, "no such command")).toBe(
    "模擬無法開始：no such command"
  )
  expect(error("something", null, "plain text")).toBe("plain text")
})
