import { describe, expect, it } from "vitest"

import { emptyEventView, type EventView } from "@/engine/client.ts"
import { REVIEW_LEAD_S, REVIEW_TAIL_S } from "@/state/review.ts"
import { manualRange } from "./useOpenInManual.ts"

const T = 1_709_164_800.25
const NOW = 1_709_200_000.6

function located(time: number | null): Pick<EventView, "origin"> {
  return {
    origin: {
      time,
      lat: 23.9,
      lon: 121.6,
      depth_km: 10,
      depth_fixed: false,
      depth_source: "free",
      rms: 0.2,
      erh_km: 1,
      erz_km: 2,
      gap_deg: 90,
      dmin_km: 5,
      quality: "B",
      quality_fit: "B",
      quality_geometry: "B",
      n_stations: 3,
      n_p: 3,
      n_s: 0,
      velocity_model: "h14",
      unreliable: false,
      arrivals: [],
    },
  }
}

describe("manualRange", () => {
  const live = { kind: "live" as const, span_s: 600 }

  it("opens on the review window around the origin time", () => {
    expect(manualRange(located(T), live, NOW)).toEqual({
      t0: T - REVIEW_LEAD_S,
      t1: T + REVIEW_TAIL_S,
    })
    expect(manualRange(located(T), live, NOW)).toEqual({
      t0: T - 30,
      t1: T + 150,
    })
  })

  it("without an origin time, opens on the fixed window shown", () => {
    const fixed = { kind: "fixed" as const, t0: T, t1: T + 120 }
    expect(manualRange(located(null), fixed, NOW)).toEqual({
      t0: T,
      t1: T + 120,
    })
    expect(manualRange(emptyEventView(), fixed, NOW)).toEqual({
      t0: T,
      t1: T + 120,
    })
  })

  it("else on the last span, 5 min to 1 h, before now", () => {
    const end = Math.floor(NOW)
    expect(manualRange(emptyEventView(), live, NOW)).toEqual({
      t0: end - 600,
      t1: end,
    })
    expect(
      manualRange(emptyEventView(), { kind: "live", span_s: 30 }, NOW)
    ).toEqual({ t0: end - 300, t1: end })
    expect(
      manualRange(emptyEventView(), { kind: "live", span_s: 86_400 }, NOW)
    ).toEqual({ t0: end - 3600, t1: end })
  })
})
