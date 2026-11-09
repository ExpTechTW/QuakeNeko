import { expect, it } from "vitest"

import { addRow, initialSession, reduceNotice } from "./session.ts"

it("keeps status, stats and stations from engine notices", () => {
  let state = reduceNotice(initialSession, {
    type: "status",
    source: "EarthScope",
    phase: "connected",
    detail: "",
  })
  state = reduceNotice(state, {
    type: "stats",
    packets_per_s: 12.5,
    median_latency_s: 1.5,
    now: 1_700_000_000,
    ntp: { synced: true, offset_s: 0.01, server: "time.exptech.com.tw" },
    latency: [],
  })
  state = reduceNotice(state, {
    type: "stations",
    stations: [
      {
        id: { net: "TW", sta: "NACB" },
        name: "NACB",
        channels: [{ loc: "", cha: "BHZ" }],
      },
    ],
  })
  expect(state.phase).toBe("connected")
  expect(state.packetsPerS).toBe(12.5)
  expect(state.medianLatencyS).toBe(1.5)
  expect(state.now).toBe(1_700_000_000)
  expect(state.ntpSynced).toBe(true)
  expect(state.stations).toHaveLength(1)
})

it("adds a channel once", () => {
  const nslc = { net: "TW", sta: "NACB", loc: "", cha: "BHZ" }
  const once = addRow([], nslc)
  const twice = addRow(once, nslc)
  expect(once).toHaveLength(1)
  expect(twice).toBe(once)
})
