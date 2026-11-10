import { expect, it } from "vitest"

import { addRow, initialSession, reduceNotice, removeRow } from "./session.ts"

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
  expect(state.ntp).toEqual({
    synced: true,
    offset_s: 0.01,
    server: "time.exptech.com.tw",
  })
  state = reduceNotice(state, {
    type: "stats",
    packets_per_s: 12.5,
    median_latency_s: 1.5,
    now: 1_700_000_000,
    ntp: { synced: false, offset_s: -0.015, server: "pool.ntp.org" },
    latency: [],
  })
  expect(state.ntp).toEqual({
    synced: false,
    offset_s: -0.015,
    server: "pool.ntp.org",
  })
  expect(state.stations).toHaveLength(1)
})

it("stores the catalogue and a later notice replaces it", () => {
  const first = {
    id: "us1",
    time: 1_700_000_000,
    lat: 23,
    lon: 121,
    depth_km: 10,
    magnitude: 4.2,
    mag_type: "mb",
    place: "Hualien",
  }
  const second = {
    ...first,
    id: "us2",
    magnitude: null,
    depth_km: null,
    mag_type: null,
    place: "Taitung",
  }
  let state = reduceNotice(initialSession, {
    type: "catalog",
    catalog: {
      state: "ready",
      items: [first],
      fetched_at: 1_700_000_100,
      message: null,
    },
  })
  expect(state.catalog?.items.map((item) => item.id)).toEqual(["us1"])
  state = reduceNotice(state, {
    type: "catalog",
    catalog: {
      state: "failed",
      items: [second, first],
      fetched_at: 1_700_000_100,
      message: { key: "catalog.fetch_failed", args: { text: "down" } },
    },
  })
  expect(state.catalog?.state).toBe("failed")
  expect(state.catalog?.items.map((item) => item.id)).toEqual(["us2", "us1"])
  expect(state.catalog?.message?.key).toBe("catalog.fetch_failed")
})

it("adds a channel once", () => {
  const nslc = { net: "TW", sta: "NACB", loc: "", cha: "BHZ" }
  const once = addRow([], nslc)
  const twice = addRow(once, nslc)
  expect(once).toHaveLength(1)
  expect(twice).toBe(once)
})

it("removes the matching row and ignores an unknown channel", () => {
  const nacb = { net: "TW", sta: "NACB", loc: "", cha: "BHZ" }
  const kmnb = { net: "TW", sta: "KMNB", loc: "", cha: "BHZ" }
  const rows = [
    { nslc: nacb, kind: "wave" as const },
    { nslc: kmnb, kind: "spectrogram" as const },
  ]
  const removed = removeRow(rows, nacb)
  expect(removed).toEqual([{ nslc: kmnb, kind: "spectrogram" }])
  expect(removeRow(removed, nacb)).toBe(removed)
  expect(removeRow(rows, { net: "IU", sta: "TATO", loc: "00", cha: "BHZ" })).toBe(
    rows
  )
})
