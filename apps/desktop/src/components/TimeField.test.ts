import { describe, expect, it } from "vitest"

import { translate } from "@/i18n/index.ts"
import {
  formatTimeField,
  snapTimeField,
  TIME_FIELD_ERROR_KEY,
  timeFieldOutcome,
  type TimeFieldContext,
  type TimeFieldEntry,
} from "./TimeField.tsx"

// 2026-11-10 03:43:20 UTC, 11:43:20 in Taipei.
const T = 1_794_282_200
const TAIPEI = 8 * 3600
const NOW = T + 3600

const ZONES = [
  { name: "UTC", offset: 0 },
  { name: "Taipei", offset: TAIPEI },
] as const

/** `T + delta` as the field shows it in the zone. */
function stamp(delta: number, offset: number): string {
  return formatTimeField(T + delta, offset)
}

function typed(text: string, value: number | null = T): TimeFieldEntry {
  return { text, dirty: true, value }
}

function context(
  offsetSeconds: number,
  extra: Partial<TimeFieldContext> = {}
): TimeFieldContext {
  return { now: NOW, offsetSeconds, ...extra }
}

describe("formatTimeField", () => {
  it("shows 24 h ISO in the zone, whole seconds", () => {
    expect(formatTimeField(T, 0)).toBe("2026-11-10 03:43:20")
    expect(formatTimeField(T, TAIPEI)).toBe("2026-11-10 11:43:20")
    expect(formatTimeField(T + 0.9, 0)).toBe("2026-11-10 03:43:20")
    // An afternoon time is 15:…, never 3 PM.
    expect(formatTimeField(T + 12 * 3600, 0)).toBe("2026-11-10 15:43:20")
    expect(formatTimeField(null, 0)).toBe("")
    expect(formatTimeField(Number.NaN, 0)).toBe("")
  })
})

describe("timeFieldOutcome reads every DESIGN.md time-entry format", () => {
  for (const { name, offset } of ZONES) {
    it(`in ${name}`, () => {
      const commit = (epoch: number, now = false) => ({
        kind: "commit",
        epoch,
        now,
      })
      const read = (text: string, value: number | null = T) =>
        timeFieldOutcome(typed(text, value), "enter", context(offset))
      const day = stamp(0, offset).slice(0, 10)
      const clock = stamp(0, offset).slice(11)
      // A full stamp in the display zone, with or without seconds, a
      // fraction, `T` or `/`.
      expect(read(stamp(0, offset))).toEqual(commit(T))
      expect(read(`${day} ${clock.slice(0, 5)}`)).toEqual(commit(T - 20))
      expect(read(`${day}T${clock}.25`)).toEqual(commit(T + 0.25))
      expect(read(`${day.replaceAll("-", "/")} ${clock}`)).toEqual(commit(T))
      // The zone a stamp names wins over the display zone.
      expect(read("2026-11-10T03:43:20Z")).toEqual(commit(T))
      expect(read("2026-11-10 03:43:20 UTC")).toEqual(commit(T))
      expect(read("2026-11-10 11:43:20 UTC+8")).toEqual(commit(T))
      expect(read("2026-11-10T11:43:20+08:00")).toEqual(commit(T))
      expect(read("2026-11-10 11:43:20 +0800")).toEqual(commit(T))
      // A clock time falls on the day of the value…
      expect(read(clock)).toEqual(commit(T))
      expect(read(clock.slice(0, 5))).toEqual(commit(T - 20))
      expect(read(clock, T - 86400)).toEqual(commit(T - 86400))
      // …or on today without one.
      expect(read(clock, null)).toEqual(commit(T))
      // Back from now, and now itself (follow now).
      expect(read("-10m")).toEqual(commit(NOW - 600))
      expect(read("-30s")).toEqual(commit(NOW - 30))
      expect(read("-2h")).toEqual(commit(NOW - 7200))
      expect(read("-1d")).toEqual(commit(NOW - 86400))
      expect(read("now")).toEqual(commit(NOW, true))
      expect(read(" NOW ")).toEqual(commit(NOW, true))
    })
  }

  it("refuses what it cannot read, and 12 h or native-picker forms", () => {
    for (const text of [
      "yesterday",
      "10m",
      "-10x",
      "2026-13-01 00:00",
      "2026-02-29 00:00",
      "24:00",
      "12:60",
      "2026-11-10",
      "11/10/2026 03:43",
      "3:43 PM",
      "2026-11-10 03:43 PM",
    ]) {
      for (const { offset } of ZONES) {
        expect(
          timeFieldOutcome(typed(text), "enter", context(offset)),
          text
        ).toEqual({ kind: "error", error: "invalid" })
      }
    }
  })

  it("names a message for every error", () => {
    for (const key of Object.values(TIME_FIELD_ERROR_KEY)) {
      expect(translate("en", key)).not.toBe(key)
    }
  })
})

describe("timeFieldOutcome commit rules", () => {
  const utc = context(0)

  it("leaving an untouched field does nothing; Enter takes its value as is", () => {
    const untouched = {
      text: "2026-11-10 03:43:20",
      dirty: false,
      value: T + 0.5,
    }
    expect(timeFieldOutcome(untouched, "blur", utc)).toEqual({ kind: "keep" })
    for (const via of ["enter", "submit"] as const) {
      expect(timeFieldOutcome(untouched, via, utc)).toEqual({
        kind: "commit",
        epoch: T + 0.5,
        now: false,
      })
    }
  })

  it("Enter, leaving the field and a button commit typed text alike", () => {
    for (const via of ["enter", "blur", "submit"] as const) {
      expect(timeFieldOutcome(typed("03:43:00"), via, utc)).toEqual({
        kind: "commit",
        epoch: T - 20,
        now: false,
      })
      expect(timeFieldOutcome(typed("nonsense"), via, utc)).toEqual({
        kind: "error",
        error: "invalid",
      })
    }
  })

  it("an emptied field goes back to its value", () => {
    for (const via of ["enter", "blur"] as const) {
      expect(timeFieldOutcome(typed("   "), via, utc)).toEqual({
        kind: "revert",
      })
    }
    // With no value and nothing typed, Enter has nothing to commit.
    expect(
      timeFieldOutcome({ text: "", dirty: false, value: null }, "enter", utc)
    ).toEqual({ kind: "revert" })
  })

  it("refuses a time outside the loaded data, to the second", () => {
    const loaded = context(0, { limits: { min: T - 300.5, max: T + 60.5 } })
    const at = (text: string) =>
      timeFieldOutcome(typed(text), "enter", loaded).kind
    expect(at("03:38:19")).toBe("commit") // floor(min)
    expect(at("03:38:18")).toBe("error")
    expect(at("03:44:21")).toBe("commit") // ceil(max)
    expect(at("03:44:22")).toBe("error")
    expect(timeFieldOutcome(typed("03:30"), "enter", loaded)).toEqual({
      kind: "error",
      error: "range",
    })
    // `now` and `-10m` are times like any other there.
    expect(timeFieldOutcome(typed("now"), "enter", loaded)).toEqual({
      kind: "error",
      error: "range",
    })
    // So is an untouched value outside them.
    expect(
      timeFieldOutcome(
        { text: "", dirty: false, value: T + 3600 },
        "enter",
        loaded
      )
    ).toEqual({ kind: "error", error: "range" })
  })

  it("refuses a future time when asked; now itself is not one", () => {
    const live = context(TAIPEI, { limits: { noFuture: true } })
    expect(timeFieldOutcome(typed("-10m"), "enter", live)).toEqual({
      kind: "commit",
      epoch: NOW - 600,
      now: false,
    })
    expect(timeFieldOutcome(typed("now"), "enter", live)).toEqual({
      kind: "commit",
      epoch: NOW,
      now: true,
    })
    expect(
      timeFieldOutcome(typed(formatTimeField(NOW + 1, TAIPEI)), "enter", live)
    ).toEqual({ kind: "error", error: "future" })
    // Without a clock nothing is in the future, and a full stamp still reads.
    const noClock = context(0, { now: Number.NaN, limits: { noFuture: true } })
    expect(
      timeFieldOutcome(typed("2030-01-01 00:00:00"), "enter", noClock).kind
    ).toBe("commit")
    expect(timeFieldOutcome(typed("now"), "enter", noClock)).toEqual({
      kind: "error",
      error: "invalid",
    })
  })
})

describe("snapTimeField", () => {
  const loaded = context(0, { limits: { min: T - 300, max: T + 60 } })

  it("moves the entry to the nearest edge", () => {
    expect(snapTimeField(typed("03:30:00"), loaded)).toBe(T - 300)
    expect(snapTimeField(typed("03:47:00"), loaded)).toBe(T + 60)
    expect(snapTimeField(typed("03:43:00"), loaded)).toBe(T - 20)
  })

  it("snaps the value when the text does not read", () => {
    expect(snapTimeField(typed("nonsense", T + 999), loaded)).toBe(T + 60)
    expect(snapTimeField(typed("nonsense", null), loaded)).toBeNull()
  })
})
