import { expect, it } from "vitest"

import {
  actionReason,
  defaultOpenStep,
  magnitudeResultLine,
  originResultLine,
  pickResultLine,
  stepDots,
  type StepDot,
  type StepId,
} from "./steps.ts"

const t = (key: string) =>
  ({
    "inspector.result_picks": "{picks} picks · {stations} stations",
    "inspector.result_origin": "{lat} N {lon} E · {depth} km deep",
    "event.need_picks": "needs {picks} on {stations}",
  })[key] ?? key

function dots(event: {
  picks?: unknown[]
  origin?: unknown
  magnitudes?: unknown[]
  pending?: string | null
}): Record<StepId, StepDot> {
  return stepDots({
    picks: event.picks ?? [],
    origin: event.origin ?? null,
    magnitudes: event.magnitudes ?? [],
    pending: event.pending ?? null,
  })
}

it("marks a step done from picks, an origin, and a magnitude", () => {
  expect(dots({})).toEqual({ pick: "empty", locate: "empty", magnitude: "empty" })
  expect(dots({ picks: [{}] }).pick).toBe("done")
  expect(dots({ origin: {} }).locate).toBe("done")
  expect(dots({ magnitudes: [{ mag_type: "ML", value: null }] }).magnitude).toBe(
    "done"
  )
})

it("spins the step that owns the pending job, ahead of done", () => {
  expect(dots({ pending: "loading" }).pick).toBe("run")
  expect(dots({ picks: [{}], pending: "picking" }).pick).toBe("run")
  expect(dots({ pending: "locating" }).locate).toBe("run")
  expect(dots({ origin: {}, pending: "locating" }).locate).toBe("run")
  expect(dots({ pending: "magnitudes" }).magnitude).toBe("run")
  expect(dots({ pending: "model" })).toEqual({
    pick: "empty",
    locate: "empty",
    magnitude: "empty",
  })
})

it("opens the running step, otherwise the first step that is not done", () => {
  const empty = dots({})
  expect(defaultOpenStep(empty)).toBe("pick")
  expect(defaultOpenStep(dots({ picks: [{}] }))).toBe("locate")
  expect(defaultOpenStep(dots({ picks: [{}], origin: {} }))).toBe("magnitude")
  expect(
    defaultOpenStep(dots({ picks: [{}], origin: {}, magnitudes: [{}] }))
  ).toBeNull()
  expect(defaultOpenStep(dots({ picks: [{}], pending: "picking" }))).toBe("pick")
  expect(defaultOpenStep(dots({ pending: "locating" }))).toBe("locate")
  expect(defaultOpenStep(dots({ pending: "magnitudes" }))).toBe("magnitude")
})

it("formats the collapsed result lines and uses a dash when a value is missing", () => {
  expect(
    pickResultLine(
      [{ nslc: "TW.NACB..BHZ" }, { nslc: "TW.NACB..BHN" }, { nslc: "IU.TATO.00.BHZ" }],
      t
    )
  ).toBe("3 picks · 2 stations")
  expect(pickResultLine([], t)).toBe("0 picks · 0 stations")
  expect(
    originResultLine(
      {
        lat: 22.32,
        lon: 121.39,
        depth_km: 2.7,
        quality: "C",
        quality_fit: "B",
        quality_geometry: "C",
      },
      t
    )
  ).toBe("22.32 N 121.39 E · 2.7 km deep · C (BC)")
  expect(
    originResultLine(
      {
        lat: null,
        lon: null,
        depth_km: null,
        quality: "",
        quality_fit: "",
        quality_geometry: "",
      },
      t
    )
  ).toBe("\u2014 N \u2014 E · \u2014 km deep")
  expect(originResultLine(null, t)).toBe("\u2014 N \u2014 E · \u2014 km deep")
  expect(
    magnitudeResultLine([
      { mag_type: "Mpd", value: 4, uncertainty: null, n_used: 1 },
      { mag_type: "ML", value: 4.94, uncertainty: 0.1, n_used: 5 },
    ])
  ).toBe("ML 4.9")
  expect(magnitudeResultLine([])).toBe("\u2014")
  expect(
    magnitudeResultLine([
      { mag_type: "ML", value: null, uncertainty: null, n_used: 0 },
    ])
  ).toBe("\u2014")
})

it("hides a busy reason and keeps any other", () => {
  expect(actionReason(null, t)).toBeNull()
  expect(actionReason({ key: "event.busy", args: {} }, t)).toBeNull()
  expect(
    actionReason(
      { key: "event.need_picks", args: { picks: "1", stations: "2" } },
      t
    )
  ).toBe("needs 1 on 2")
})
