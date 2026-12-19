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
  markHeldDepth,
  originTime,
  preferredMagnitude,
  qualityText,
  signed,
  stationCode,
  stationKey,
  teleseismicOrder,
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

it("prefers ML, then Mw, then the first finite magnitude", () => {
  expect(preferredMagnitude([])).toBeNull()
  expect(
    preferredMagnitude([
      { mag_type: "Mpd", value: 4 },
      { mag_type: "ML", value: 5 },
    ])?.mag_type
  ).toBe("ML")
  expect(
    preferredMagnitude([
      { mag_type: "Mw", value: 5.2 },
      { mag_type: "ML", value: 5 },
    ])?.value
  ).toBe(5)
  expect(
    preferredMagnitude([
      { mag_type: "mb", value: null },
      { mag_type: "mb", value: 3.4 },
    ])?.value
  ).toBe(3.4)
})

it("takes a determined Mj in Japan over a lower bound", () => {
  const mw = { mag_type: "Mw", value: 6.91, lower_bound: true }
  const mj = (flags: { lower_bound?: boolean; out_of_region?: boolean }) => ({
    mag_type: "Mj",
    value: 7.47,
    ...flags,
  })
  expect(preferredMagnitude([mw, mj({})])?.mag_type).toBe("Mj")
  expect(preferredMagnitude([mw, mj({ out_of_region: true })])?.mag_type).toBe(
    "Mw"
  )
  expect(preferredMagnitude([mw, mj({ lower_bound: true })])?.mag_type).toBe(
    "Mw"
  )
  expect(
    preferredMagnitude([{ mag_type: "Md", value: 4.1 }, mj({})])?.mag_type
  ).toBe("Md")
  expect(preferredMagnitude([mj({})])?.mag_type).toBe("Mj")
})

it("orders the teleseismic scales by size and depth", () => {
  const values =
    (v: Record<string, number>) =>
    (type: string): number | null =>
      v[type] ?? null
  expect(teleseismicOrder(values({ mb: 5.4, mB_BB: 5.7 }), 10)).toEqual([
    "mb",
    "mB_BB",
    "Ms_BB",
    "Ms_20",
  ])
  const large = values({ mb: 6.2, mB_BB: 6.9, Ms_BB: 7.1 })
  expect(teleseismicOrder(large, 30)[0]).toBe("Ms_BB")
  expect(teleseismicOrder(large, null)[0]).toBe("Ms_BB")
  expect(teleseismicOrder(large, Number.NaN)[0]).toBe("Ms_BB")
  expect(teleseismicOrder(large, 60)[0]).toBe("Ms_BB")
  expect(teleseismicOrder(large, 61)).toEqual(["mB_BB", "mb", "Ms_BB", "Ms_20"])
  // Ms_BB undetermined: mB_BB leads even when shallow.
  expect(teleseismicOrder(values({ mB_BB: 6.4 }), 10)[0]).toBe("mB_BB")
})

it("falls back to the teleseismic scales after the regional ones", () => {
  const tele = [
    { mag_type: "mb", value: 6.2, lower_bound: true },
    { mag_type: "Ms_20", value: 7 },
    { mag_type: "mB_BB", value: 6.9 },
    { mag_type: "Ms_BB", value: 7.1 },
  ]
  expect(preferredMagnitude(tele, 20)?.mag_type).toBe("Ms_BB")
  expect(preferredMagnitude(tele, 120)?.mag_type).toBe("mB_BB")
  expect(
    preferredMagnitude([
      { mag_type: "Ms_BB", value: 5.3 },
      { mag_type: "mb", value: 5.5 },
    ])?.mag_type
  ).toBe("mb")
  // A saturated ML gives way to a determined teleseismic scale…
  expect(
    preferredMagnitude(
      [{ mag_type: "ML", value: 7.4, lower_bound: true }, ...tele],
      20
    )?.mag_type
  ).toBe("Ms_BB")
  // …and a lone mb lower bound stays.
  expect(
    preferredMagnitude([{ mag_type: "mb", value: 6.3, lower_bound: true }])
      ?.mag_type
  ).toBe("mb")
  // A determined ML stays first.
  expect(
    preferredMagnitude([{ mag_type: "ML", value: 5.9 }, ...tele], 20)?.mag_type
  ).toBe("ML")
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
  expect(depthText(33, true, 1, t("zh-TW"))).toBe("33 km（固定）")
  expect(depthText(33, true, 1, t("zh-CN"))).toBe("33 km（固定）")
  expect(depthText(33, true, 1, t("ja"))).toBe("33 km（固定）")
  expect(depthText(33, true, 1, t("en"))).toBe("33 km (fixed)")
  // A measured depth, or none, carries no mark.
  expect(depthText(14.56, false, 1, t("zh-TW"))).toBe("14.6 km")
  expect(depthText(null, true, 1, t("en"))).toBe("\u2014")
  expect(markHeldDepth("14 km", false, t("en"))).toBe("14 km")
  expect(markHeldDepth("33 km", true, t("en"))).toBe("33 km (fixed)")
  expect(markHeldDepth("\u2014", true, t("en"))).toBe("\u2014")
})

it("has no depth error for a held depth", () => {
  expect(depthErrorKm(2.6, false)).toBe(2.6)
  expect(depthErrorKm(0, true)).toBeNull()
  expect(depthErrorKm(2.6, true)).toBeNull()
  expect(depthErrorKm(null, false)).toBeNull()
  expect(depthErrorKm(Number.NaN, false)).toBeNull()
})
