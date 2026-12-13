import { expect, it } from "vitest"

import {
  clockMs,
  componentLetter,
  fixed,
  localClock,
  localStamp,
  originTime,
  parseNslc,
  preferredMagnitude,
  qualityText,
  signed,
  stationCode,
  stationKey,
  utcStamp,
} from "./format.ts"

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

it("stamps known UTC epochs, including a leap day", () => {
  expect(utcStamp(null)).toBe("\u2014")
  expect(utcStamp(Number.NaN)).toBe("\u2014")
  expect(utcStamp(0)).toBe("1970-01-01 00:00:00.000 UTC")
  expect(utcStamp(1_709_164_800)).toBe("2024-02-29 00:00:00.000 UTC")
  expect(utcStamp(1_794_145_828.031)).toBe("2026-11-08 13:50:28.031 UTC")
})

it("parses a dotted NSLC, including an empty location", () => {
  expect(parseNslc("TW.NACB..BHZ")).toEqual({
    net: "TW",
    sta: "NACB",
    loc: "",
    cha: "BHZ",
  })
  expect(parseNslc("IU.TATO.00.BHZ")).toEqual({
    net: "IU",
    sta: "TATO",
    loc: "00",
    cha: "BHZ",
  })
  expect(parseNslc("TW.NACB.--.BHZ")).toEqual({
    net: "TW",
    sta: "NACB",
    loc: "",
    cha: "BHZ",
  })
  expect(parseNslc("  TW.NACB..BHN  ")).toEqual({
    net: "TW",
    sta: "NACB",
    loc: "",
    cha: "BHN",
  })
  expect(parseNslc("TW.NACB.BHZ")).toBeNull()
  expect(parseNslc("TW..00.BHZ")).toBeNull()
  expect(parseNslc("")).toBeNull()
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
