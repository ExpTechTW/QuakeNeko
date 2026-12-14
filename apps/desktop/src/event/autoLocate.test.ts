import { describe, expect, it } from "vitest"

import { emptyEventView, type PickItem } from "@/engine/client.ts"
import { locateInputKey, shouldAutoLocate } from "./useAutoLocate.ts"

function pick(id: string, sta: string, phase: "P" | "S", time: number): PickItem {
  return {
    id,
    event_id: "e1",
    nslc: `TW.${sta}..BHZ`,
    phase,
    time,
    uncertainty: null,
    weight: 0,
    polarity: "Unknown",
    source: "Manual",
    method: "manual",
    probability: null,
  }
}

describe("useAutoLocate helpers", () => {
  it("runs when unlocated event meets prerequisites", () => {
    const ev = emptyEventView({
      current_id: "e1",
      picks: [
        pick("p1", "KMNB", "P", 100),
        pick("p2", "NACB", "P", 102),
        pick("p3", "SSLB", "P", 104),
        pick("p4", "KMNB", "S", 110),
      ],
      prerequisites: { locate: null, autopick: null, magnitudes: null },
    })
    const res = shouldAutoLocate(ev, "taiwan_h14_1d", true, null)
    expect(res.run).toBe(true)
    if (res.run) {
      // Does not loop if the same inputs were already attempted (e.g. failed locate)
      expect(shouldAutoLocate(ev, "taiwan_h14_1d", true, res.key).run).toBe(
        false
      )
    }
  })

  it("re-runs when a pick changes or moves", () => {
    const base = emptyEventView({
      current_id: "e1",
      picks: [
        pick("p1", "KMNB", "P", 100),
        pick("p2", "NACB", "P", 102),
        pick("p3", "SSLB", "P", 104),
        pick("p4", "KMNB", "S", 110),
      ],
      origin_stale: true,
      prerequisites: { locate: null, autopick: null, magnitudes: null },
    })
    const k1 = locateInputKey(base, "taiwan_h14_1d", true)
    const moved = {
      ...base,
      picks: [
        pick("p1", "KMNB", "P", 100.5),
        pick("p2", "NACB", "P", 102),
        pick("p3", "SSLB", "P", 104),
        pick("p4", "KMNB", "S", 110),
      ],
    }
    expect(shouldAutoLocate(moved, "taiwan_h14_1d", true, k1).run).toBe(true)
  })

  it("stays idle while pending, blocked by prerequisites, or already clean", () => {
    const clean = emptyEventView({
      current_id: "e1",
      picks: [pick("p1", "KMNB", "P", 100)],
      origin: {
        time: 95,
        lat: 24,
        lon: 121,
        depth_km: 10,
        rms: 0.1,
        erh_km: 1,
        erz_km: 2,
        gap_deg: 90,
        dmin_km: 10,
        quality: "A",
        quality_fit: "A",
        quality_geometry: "A",
        n_stations: 3,
        n_p: 3,
        n_s: 1,
        velocity_model: "taiwan_h14_1d",
        unreliable: false,
        arrivals: [],
      },
      origin_stale: false,
      prerequisites: { locate: null, autopick: null, magnitudes: null },
    })
    expect(shouldAutoLocate(clean, "taiwan_h14_1d", true, null).run).toBe(false)
    // Changing velocity model triggers re-locate even when origin_stale is false
    expect(shouldAutoLocate(clean, "iasp91", false, null).run).toBe(true)
    expect(
      shouldAutoLocate(
        { ...clean, pending: "autopick", origin_stale: true },
        "taiwan_h14_1d",
        true,
        null
      ).run
    ).toBe(false)
    expect(
      shouldAutoLocate(
        {
          ...clean,
          origin: null,
          prerequisites: {
            locate: { key: "event.need_picks", args: {} },
            autopick: null,
            magnitudes: null,
          },
        },
        "taiwan_h14_1d",
        true,
        null
      ).run
    ).toBe(false)
  })
})
