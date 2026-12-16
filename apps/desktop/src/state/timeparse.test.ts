import { describe, expect, it } from "vitest"

import {
  dateTimeLocalToEpoch,
  dateTimePartsToEpoch,
  epochToDateTimeLocal,
  epochToDateTimeParts,
  isNowInput,
  parseTimeInput,
} from "./timeparse.ts"

// 2026-11-10 03:43:20 UTC
const T = 1_794_282_200
const TAIPEI = 8 * 3600

describe("parseTimeInput", () => {
  it("reads full dates in the display zone", () => {
    expect(parseTimeInput("2026-11-10 03:43:20", T + 3600, 0)).toBe(T)
    expect(parseTimeInput("2026-11-10 03:43", T + 3600, 0)).toBe(T - 20)
    expect(parseTimeInput("2026-11-10 11:43:20", T + 3600, TAIPEI)).toBe(T)
    expect(parseTimeInput("2026/11/10T03:43:20.25", T + 3600, 0)).toBe(T + 0.25)
    expect(parseTimeInput(" 2026-1-5 00:00 ", T, 0)).toBe(
      Date.UTC(2026, 0, 5) / 1000
    )
  })

  it("reads a clock time as today in the display zone", () => {
    // 01:00 Taipei on 11-11 is 17:00 UTC on 11-10.
    const now = T + 13.25 * 3600
    expect(parseTimeInput("03:43:20", now, 0)).toBe(T)
    expect(parseTimeInput("03:43", now, 0)).toBe(T - 20)
    // In Taipei it is already 11-11, so 00:30 means 11-11 00:30 +08.
    expect(parseTimeInput("00:30", now, TAIPEI)).toBe(
      Date.UTC(2026, 10, 10, 16, 30) / 1000
    )
  })

  it("reads offsets back from now and now itself", () => {
    expect(parseTimeInput("-10m", T, 0)).toBe(T - 600)
    expect(parseTimeInput("-2h", T, TAIPEI)).toBe(T - 7200)
    expect(parseTimeInput("-30s", T, 0)).toBe(T - 30)
    expect(parseTimeInput("- 1.5 d", T, 0)).toBe(T - 1.5 * 86400)
    expect(parseTimeInput("now", T, TAIPEI)).toBe(T)
    expect(parseTimeInput(" NOW ", T, 0)).toBe(T)
  })

  it("rejects anything else", () => {
    for (const text of [
      "",
      "yesterday",
      "10m",
      "-10x",
      "2026-13-01 00:00",
      "2026-02-29 00:00",
      "2026-11-31 00:00",
      "24:00",
      "12:60",
      "12:00:61",
      "2026-11-10",
    ]) {
      expect(parseTimeInput(text, T, 0), text).toBeNull()
    }
    expect(parseTimeInput("now", Number.NaN, 0)).toBeNull()
  })

  it("reads a full date in the zone it names", () => {
    // The display zone is ignored when the text names one.
    for (const text of [
      "2026-11-10T03:43:20Z",
      "2026-11-10 03:43:20 z",
      "2026-11-10 03:43:20 UTC",
      "2026-11-10T11:43:20+08:00",
      "2026-11-10 11:43:20 +0800",
      "2026-11-10 11:43:20 UTC+8",
      "2026-11-10 11:43:20 utc+08:00",
      "2026-11-09T22:43:20-05:00",
      "2026-11-10 09:13:20 UTC+5:30",
    ]) {
      expect(parseTimeInput(text, T + 3600, TAIPEI), text).toBe(T)
      expect(parseTimeInput(text, T + 3600, 0), text).toBe(T)
    }
    expect(parseTimeInput("2026-11-10T03:43:20.5Z", T, TAIPEI)).toBe(T + 0.5)
    for (const text of [
      "2026-11-10 03:43:20 +15:00",
      "2026-11-10 03:43:20 +08:60",
      "2026-11-10 03:43:20 +8",
      "2026-11-10 03:43:20 GMT",
      "03:43:20Z",
    ]) {
      expect(parseTimeInput(text, T, 0), text).toBeNull()
    }
  })

  it("reads a full date without a clock; the forms that need now do not", () => {
    expect(parseTimeInput("2026-11-10 03:43:20", Number.NaN, 0)).toBe(T)
    expect(parseTimeInput("2026-11-10T03:43:20Z", Number.NaN, TAIPEI)).toBe(T)
    expect(parseTimeInput("-10m", Number.NaN, 0)).toBeNull()
    expect(parseTimeInput("03:43", Number.NaN, 0)).toBeNull()
    expect(parseTimeInput("2026-11-10 03:43:20", T, Number.NaN)).toBeNull()
  })

  it("reads a clock time on the day it is given", () => {
    // Two days before now: the clock time falls on that day, not today.
    const day = T - 2 * 86400 + 600
    expect(parseTimeInput("03:43:20", T + 3600, 0, day)).toBe(T - 2 * 86400)
    // The day is the display zone's: 2026-11-10 03:43:20 UTC is 11:43 in
    // Taipei on 11-10, so 00:30 Taipei is 2026-11-09 16:30 UTC.
    expect(parseTimeInput("00:30", T + 86400, TAIPEI, T)).toBe(
      Date.UTC(2026, 10, 9, 16, 30) / 1000
    )
    // Without a usable day, today.
    expect(parseTimeInput("03:43:20", T + 3600, 0, Number.NaN)).toBe(T)
    expect(parseTimeInput("03:43:20", Number.NaN, 0, T)).toBe(T)
    // The day changes nothing else.
    expect(parseTimeInput("-10m", T, 0, T - 86400)).toBe(T - 600)
    expect(parseTimeInput("now", T, 0, T - 86400)).toBe(T)
  })

  it("accepts leap days", () => {
    expect(parseTimeInput("2028-02-29 12:00", T, 0)).toBe(
      Date.UTC(2028, 1, 29, 12) / 1000
    )
  })

  it("isNowInput", () => {
    expect(isNowInput(" Now")).toBe(true)
    expect(isNowInput("-0s")).toBe(false)
  })
})

describe("picker date/time helpers", () => {
  it("round-trips epoch and date/time parts in UTC and Taipei", () => {
    expect(epochToDateTimeParts(T, 0)).toEqual({
      date: "2026-11-10",
      time: "03:43:20",
    })
    expect(epochToDateTimeParts(T, TAIPEI)).toEqual({
      date: "2026-11-10",
      time: "11:43:20",
    })
    expect(dateTimePartsToEpoch("2026-11-10", "03:43:20", 0)).toBe(T)
    expect(dateTimePartsToEpoch("2026-11-10", "11:43:20", TAIPEI)).toBe(T)
    expect(dateTimePartsToEpoch("2026-11-10", "03:43", 0)).toBe(T - 20)
  })

  it("round-trips `YYYY-MM-DDTHH:MM:SS` strings", () => {
    expect(epochToDateTimeLocal(T, 0)).toBe("2026-11-10T03:43:20")
    expect(epochToDateTimeLocal(T, TAIPEI)).toBe("2026-11-10T11:43:20")
    expect(dateTimeLocalToEpoch("2026-11-10T03:43:20", 0)).toBe(T)
    expect(dateTimeLocalToEpoch("2026-11-10T11:43:20", TAIPEI)).toBe(T)
    expect(dateTimeLocalToEpoch("2026-11-10T03:43", 0)).toBe(T - 20)
  })

  it("rejects invalid or empty picker strings", () => {
    expect(epochToDateTimeParts(Number.NaN, 0)).toBeNull()
    expect(epochToDateTimeLocal(Number.POSITIVE_INFINITY, 0)).toBe("")
    expect(dateTimePartsToEpoch("", "12:00:00", 0)).toBeNull()
    expect(dateTimePartsToEpoch("2026-02-29", "12:00:00", 0)).toBeNull()
    expect(dateTimePartsToEpoch("2026-11-10", "25:00:00", 0)).toBeNull()
    expect(dateTimeLocalToEpoch("", 0)).toBeNull()
    expect(dateTimeLocalToEpoch("2026-11-10 12:00:00", 0)).toBeNull()
  })
})
