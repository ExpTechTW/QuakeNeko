import { expect, it } from "vitest"

import {
  offsetSeconds,
  type TimeZone,
} from "@/components/timezone-provider.tsx"
import { translate } from "@/i18n/index.ts"
import {
  civilFromDays,
  clockMs,
  componentLetter,
  depthErrorKm,
  depthKm,
  depthText,
  fixed,
  localClock,
  localStamp,
  depthHint,
  depthMark,
  markDepth,
  originTime,
  preferredMagnitude,
  qualityText,
  signed,
  stationCode,
  stationKey,
  utcStamp,
  zoneLabel,
} from "./format.ts"

it("turns a day count since 1970 into a proleptic Gregorian date", () => {
  expect(civilFromDays(0)).toEqual({ y: 1970, m: 1, d: 1 })
  expect(civilFromDays(-1)).toEqual({ y: 1969, m: 12, d: 31 })
  expect(civilFromDays(11_016)).toEqual({ y: 2000, m: 2, d: 29 })
  expect(civilFromDays(20_803)).toEqual({ y: 2026, m: 12, d: 16 })
  expect(civilFromDays(-719_468)).toEqual({ y: 0, m: 3, d: 1 })
})

it("takes the headline row the engine marks, never choosing itself", () => {
  expect(preferredMagnitude([])).toBeNull()
  type Row = {
    mag_type: string
    value: number | null
    preferred?: boolean
    lower_bound?: boolean
  }
  const ml: Row = { mag_type: "ML", value: 6.6, preferred: false }
  const mj: Row = { mag_type: "Mj", value: 7.51, preferred: false }
  const mwp: Row = { mag_type: "Mwp", value: 7.15, preferred: true }
  // The 2026-12-18 Hokkaido event: the engine headlines Mwp 7.15.
  expect(preferredMagnitude([ml, mj, mwp])).toBe(mwp)
  // A saturated Mwp keeps its lower-bound flag: the row itself comes back.
  const saturated = { ...mwp, value: 7.6, lower_bound: true }
  expect(preferredMagnitude([mj, saturated])?.lower_bound).toBe(true)
  // A marked row without a finite value, or none marked: no headline.
  expect(
    preferredMagnitude([
      { ...mwp, value: null },
      { ...ml, value: 5.2 },
    ])
  ).toBeNull()
  expect(preferredMagnitude([ml, mj])).toBeNull()
})

it("takes the first finite row from a payload without the flag", () => {
  expect(
    preferredMagnitude([
      { mag_type: "mb", value: null },
      { mag_type: "Mw", value: 5.2 },
      { mag_type: "ML", value: 5 },
    ])?.mag_type
  ).toBe("Mw")
  expect(preferredMagnitude([{ mag_type: "mb", value: null }])).toBeNull()
})

it("formats determined numbers and leaves the rest as an em dash", () => {
  expect(fixed(1.234, 2)).toBe("1.23")
  expect(fixed(13.31, 1)).toBe("13.3")
  expect(fixed(null, 2)).toBe("\u2014")
  expect(fixed(Number.NaN, 1)).toBe("\u2014")
  expect(fixed(Number.POSITIVE_INFINITY, 0)).toBe("\u2014")
})

it("signs a residual with a plus or a real minus", () => {
  expect(signed(0.25, 2)).toBe("+0.25")
  expect(signed(-1.5, 2)).toBe("\u22121.50")
  expect(signed(-0.004, 2)).toBe("\u22120.00")
  expect(signed(null, 2)).toBe("\u2014")
  expect(signed(Number.NaN, 1)).toBe("\u2014")
})

it("stamps an origin in UTC and in UTC+8, and leaves a missing time blank", () => {
  const epoch = 1_794_145_828.031
  expect(originTime(epoch, 0)).toBe("2026-11-08 13:50:28.031 UTC")
  expect(originTime(epoch, 8 * 3600)).toBe("2026-11-08 21:50:28.031 UTC+8")
  expect(originTime(0, 8 * 3600)).toBe("1970-01-01 08:00:00.000 UTC+8")
  expect(originTime(null, 0)).toBe("\u2014")
  expect(originTime(null, 8 * 3600)).toBe("\u2014")
  expect(originTime(Number.NaN, 8 * 3600)).toBe("\u2014")
  expect(originTime(epoch, Number.NaN)).toBe("\u2014")
})

it("labels a display zone by its offset", () => {
  expect(zoneLabel(0)).toBe("UTC")
  expect(zoneLabel(-0)).toBe("UTC")
  expect(zoneLabel(8 * 3600)).toBe("UTC+8")
  expect(zoneLabel(8 * 3600 + 0.4)).toBe("UTC+8")
  expect(zoneLabel(9 * 3600)).toBe("UTC+9")
  expect(zoneLabel(-5 * 3600)).toBe("UTC-5")
  expect(zoneLabel(5.5 * 3600)).toBe("UTC+5:30")
  expect(zoneLabel(-(3 * 3600 + 30 * 60))).toBe("UTC-3:30")
  expect(zoneLabel(12 * 3600 + 45 * 60)).toBe("UTC+12:45")
})

it("labels the two app zones as the time labels always wrote them", () => {
  const written: Record<TimeZone, string> = { utc: "UTC", taipei: "UTC+8" }
  for (const zone of ["utc", "taipei"] as const) {
    expect(zoneLabel(offsetSeconds(zone))).toBe(written[zone])
  }
})

it("stamps known UTC epochs, including a leap day", () => {
  expect(utcStamp(null)).toBe("\u2014")
  expect(utcStamp(Number.NaN)).toBe("\u2014")
  expect(utcStamp(0)).toBe("1970-01-01 00:00:00.000 UTC")
  expect(utcStamp(1_709_164_800)).toBe("2024-02-29 00:00:00.000 UTC")
  expect(utcStamp(1_794_145_828.031)).toBe("2026-11-08 13:50:28.031 UTC")
})

it("formats a local clock to the hundredth of a second", () => {
  expect(localClock(Number.NaN, 0)).toBe("\u2014")
  expect(localClock(1_709_164_800, 8 * 3600)).toBe("08:00:00.00")
  expect(localClock(1_709_164_800 + 10.5, 8 * 3600)).toBe("08:00:10.50")
  expect(localClock(1_709_164_800 + 3661.125, 8 * 3600)).toBe("09:01:01.13")
  expect(localClock(1_794_145_828.031, 8 * 3600)).toBe("21:50:28.03")
  expect(localClock(0.995, 0)).toBe("00:00:01.00")
})

it("stamps local time with a fixed offset", () => {
  expect(localStamp(null, 0)).toBe("\u2014")
  expect(localStamp(Number.NaN, 0)).toBe("\u2014")
  expect(localStamp(0, 0)).toBe("1970-01-01 00:00:00")
  expect(localStamp(1_709_164_800, 8 * 3600)).toBe("2024-02-29 08:00:00")
  expect(localStamp(1_794_145_828.031, 8 * 3600)).toBe("2026-11-08 21:50:28")
})

it("appends fit and geometry only when both are A–D", () => {
  expect(
    qualityText({ quality: "C", quality_fit: "B", quality_geometry: "C" })
  ).toBe("C (BC)")
  expect(
    qualityText({ quality: "D", quality_fit: "AA", quality_geometry: "B" })
  ).toBe("D")
  expect(
    qualityText({ quality: "C", quality_fit: "A", quality_geometry: "" })
  ).toBe("C")
  expect(
    qualityText({ quality: "B", quality_fit: "a", quality_geometry: "A" })
  ).toBe("B")
})

it("shows pick and arrival times in the display zone to the millisecond", () => {
  const epoch = 1_794_145_828.031
  expect(clockMs(epoch, 0)).toBe("13:50:28.031")
  expect(clockMs(epoch, 8 * 3600)).toBe("21:50:28.031")
  // Crossing midnight in the display zone wraps the clock, not the date.
  expect(clockMs(1_709_164_800 - 0.5, 8 * 3600)).toBe("07:59:59.500")
  expect(clockMs(1_709_164_800 + 16 * 3600 + 0.0004, 8 * 3600)).toBe(
    "00:00:00.000"
  )
  expect(clockMs(0.9996, 0)).toBe("00:00:01.000")
  expect(clockMs(-0.25, 0)).toBe("23:59:59.750")
  expect(clockMs(null, 0)).toBe("\u2014")
  expect(clockMs(Number.NaN, 0)).toBe("\u2014")
  expect(clockMs(epoch, Number.NaN)).toBe("\u2014")
})

it("splits a dotted NSLC into station key, code and component", () => {
  expect(stationKey("TW.NACB..BHZ")).toBe("TW.NACB")
  expect(stationKey("IU.TATO.00.BH1")).toBe("IU.TATO")
  expect(stationKey("TATO")).toBe("TATO")
  expect(stationCode("TW.NACB..BHZ")).toBe("NACB")
  expect(stationCode("TATO")).toBe("TATO")
  expect(componentLetter("TW.NACB..BHN")).toBe("N")
  expect(componentLetter("IU.TATO.00.BH1")).toBe("1")
  expect(componentLetter("TW.NACB")).toBe("")
})

it("writes a measured depth to the digits asked, a held one as held", () => {
  expect(depthKm(14.56, false, 1)).toBe("14.6 km")
  expect(depthKm(14.56, false, 0)).toBe("15 km")
  expect(depthKm(33, false, 1)).toBe("33.0 km")
  // Held: a convention, not a measurement, so no trailing zeros.
  expect(depthKm(33, true, 1)).toBe("33 km")
  expect(depthKm(33, true, 0)).toBe("33 km")
  expect(depthKm(7.5, true, 1)).toBe("7.5 km")
  expect(depthKm(null, false, 1)).toBe("\u2014")
  expect(depthKm(Number.NaN, true, 1)).toBe("\u2014")
})

it("marks a held depth as fixed in every language", () => {
  const t = (locale: Parameters<typeof translate>[0]) => (key: string) =>
    translate(locale, key)
  const held = "conventional" as const
  expect(depthText(33, true, held, 1, t("zh-TW"))).toBe("33 km（固定）")
  expect(depthText(33, true, held, 1, t("zh-CN"))).toBe("33 km（固定）")
  expect(depthText(33, true, held, 1, t("ja"))).toBe("33 km（固定）")
  expect(depthText(33, true, held, 1, t("en"))).toBe("33 km (fixed)")
  // A measured depth, or none, carries no mark.
  expect(depthText(14.56, false, "free", 1, t("zh-TW"))).toBe("14.6 km")
  expect(depthText(null, true, held, 1, t("en"))).toBe("\u2014")
  expect(markDepth("14 km", false, "free", t("en"))).toBe("14 km")
  expect(markDepth("33 km", true, held, t("en"))).toBe("33 km (fixed)")
  expect(markDepth("\u2014", true, held, t("en"))).toBe("\u2014")
})

it("says where every depth came from", () => {
  const tw = (key: string) => translate("zh-TW", key)
  expect(depthText(48.6, true, "seismicity_prior", 1, tw)).toBe(
    "48.6 km（區域歷史深度）"
  )
  expect(depthText(20, true, "user", 1, tw)).toBe("20 km（手動固定）")
  expect(depthText(35, false, "depth_phases", 1, tw)).toBe(
    "35.0 km（深度相位）"
  )
  // Held for no recorded reason, or by the conventional depth: 固定.
  expect(depthText(33, true, "free", 1, tw)).toBe("33 km（固定）")
  expect(depthText(33, true, undefined, 1, tw)).toBe("33 km（固定）")
  // Solved, and the conventional source without a hold, carry no mark.
  expect(depthText(14.6, false, "conventional", 1, tw)).toBe("14.6 km")
  expect(depthMark(false, "free")).toBeNull()
  expect(depthHint(false, "free", tw)).toBeUndefined()
  expect(depthHint(true, "seismicity_prior", tw)).toBe(
    "測站離震央太遠，到時無法解出深度；採用此處歷史地震的深度中位數（ISC 預設深度法）"
  )
  expect(depthHint(false, "depth_phases", tw)).toBe(
    "由遠地測站的 pP、sP 深度相位測得深度"
  )
  expect(depthHint(true, "conventional", tw)).toBe(
    "測站離震央太遠，無法解出深度，已固定深度"
  )
  // With the depth-phase step's summary: how many stations measured it and
  // its error; why a held depth could not be measured, on a second line.
  expect(
    depthHint(false, "depth_phases", tw, {
      n_stations: 20,
      depth_km: 151.2,
      uncertainty_km: 11.4,
    })
  ).toBe("由 20 站遠地測站的 pP、sP 深度相位測得，±11 km")
  const noPeak = { reason: { key: "event.depth_phases_no_peak", args: {} } }
  expect(depthHint(true, "seismicity_prior", tw, noPeak)).toBe(
    "測站離震央太遠，到時無法解出深度；採用此處歷史地震的深度中位數（ISC 預設深度法）\n深度相位：無法判定（沒有清楚的峰值）"
  )
  const tooFew = {
    reason: {
      key: "event.depth_phases_too_few",
      args: { count: "7", min: "15" },
    },
  }
  expect(depthHint(true, "conventional", tw, tooFew)).toBe(
    "測站離震央太遠，無法解出深度，已固定深度\n深度相位：無法判定（可用測站不足（7/15））"
  )
  // A depth held by hand, or a solved one, takes no summary.
  expect(depthHint(true, "user", tw, tooFew)).toBe(
    tw("eventpanel.depth_user_hint")
  )
  expect(depthHint(false, "free", tw, tooFew)).toBeUndefined()
  expect(tw(depthMark(true, "user")?.short ?? "")).toBe("手動固定")
  const en = (key: string) => translate("en", key)
  expect(depthText(48.6, true, "seismicity_prior", 1, en)).toBe(
    "48.6 km (regional seismicity)"
  )
  expect(depthText(35, false, "depth_phases", 1, en)).toBe(
    "35.0 km (depth phases)"
  )
})

it("has no depth error for a held depth", () => {
  expect(depthErrorKm(2.6, false)).toBe(2.6)
  expect(depthErrorKm(0, true)).toBeNull()
  expect(depthErrorKm(2.6, true)).toBeNull()
  expect(depthErrorKm(null, false)).toBeNull()
  expect(depthErrorKm(Number.NaN, false)).toBeNull()
})
