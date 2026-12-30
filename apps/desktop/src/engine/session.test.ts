import { expect, it } from "vitest"

import type { AutoEventItem, MonitorView } from "./client.ts"
import {
  alertRouter,
  initialSession,
  monitorAlertOf,
  reduceNotice,
} from "./session.ts"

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

it("keeps the event folder listing and a later notice replaces it", () => {
  expect(initialSession.savedEvents).toBeNull()
  const item = {
    path: "20261108T135000Z_us1.json",
    name: "Hualien",
    time: 1_794_145_800,
    magnitude: 5.1,
    mag_type: "ML",
    n_picks: 12,
    located: true,
    lat: 23.85,
    lon: 121.6,
    source: { kind: "auto" as const, id: "qn-a" },
  }
  let state = reduceNotice(initialSession, {
    type: "saved_events",
    dir: "/Users/a/Documents/QuakeNeko/events",
    items: [item],
  })
  expect(state.savedEvents).toEqual({
    dir: "/Users/a/Documents/QuakeNeko/events",
    items: [item],
  })
  state = reduceNotice(state, { type: "saved_events", dir: "", items: [] })
  expect(state.savedEvents).toEqual({ dir: "", items: [] })
})

const RUNNING: MonitorView = {
  state: "running",
  stations_live: 12,
  stations_total: 18,
  last_cycle_at: 1_794_145_800,
  cycle_ms: 820,
  lag_s: 3.2,
  picks_10m: 14,
  events_today: 2,
  error: null,
  replay: null,
  teleseisms: [],
}

function autoItem(
  id: string,
  extra: Partial<AutoEventItem> = {}
): AutoEventItem {
  return {
    id,
    status: "open",
    revision: 1,
    created_at: 1_794_145_800,
    updated_at: 1_794_145_800,
    origin: {
      time: 1_794_145_780,
      lat: 23.85,
      lon: 121.6,
      depth_km: 12,
      depth_fixed: false,
      depth_source: "free",
      rms: 0.2,
      quality: "B",
    },
    magnitude: { value: 3.4, type: "ML" },
    picks: 14,
    stations: 8,
    place: null,
    path: null,
    ...extra,
  }
}

it("keeps no monitor state until the engine reports one, then the latest", () => {
  expect(initialSession.monitor).toBeNull()
  let state = reduceNotice(initialSession, {
    type: "monitor",
    monitor: RUNNING,
  })
  expect(state.monitor).toEqual(RUNNING)
  const stopped: MonitorView = {
    ...RUNNING,
    state: "stopped",
    last_cycle_at: null,
    cycle_ms: null,
    lag_s: null,
  }
  state = reduceNotice(state, { type: "monitor", monitor: stopped })
  expect(state.monitor).toEqual(stopped)
})

it("keeps the automatic events in the engine's order and replaces them", () => {
  expect(initialSession.autoEvents).toEqual([])
  const newer = autoItem("b", { origin: { ...autoItem("b").origin, time: 2 } })
  const older = autoItem("a", { status: "final" })
  let state = reduceNotice(initialSession, {
    type: "auto_events",
    items: [newer, older],
  })
  expect(state.autoEvents.map((item) => item.id)).toEqual(["b", "a"])
  state = reduceNotice(state, { type: "auto_events", items: [] })
  expect(state.autoEvents).toEqual([])
  expect(state.autoEventsSeen).toBe(true)
  expect(initialSession.autoEventsSeen).toBe(false)
  // No monitor report yet, so no baseline is frozen.
  expect(state.autoEventsBaseline).toBeNull()
})

it("freezes the auto baseline once both startup reports arrive, in either order", () => {
  // Auto first, monitor second: the baseline is the list already held.
  let state = reduceNotice(initialSession, {
    type: "auto_events",
    items: [autoItem("a")],
  })
  expect(state.autoEventsBaseline).toBeNull()
  state = reduceNotice(state, { type: "monitor", monitor: RUNNING })
  expect(state.autoEventsBaseline).toEqual(["a"])
  // Later lists do not move the baseline.
  state = reduceNotice(state, { type: "auto_events", items: [] })
  expect(state.autoEventsBaseline).toEqual(["a"])

  // Monitor first, empty auto second: an empty baseline is still a baseline.
  state = reduceNotice(initialSession, { type: "monitor", monitor: RUNNING })
  expect(state.autoEventsBaseline).toBeNull()
  state = reduceNotice(state, { type: "auto_events", items: [] })
  expect(state.autoEventsBaseline).toEqual([])
})

it("leaves the state alone on a monitor alert and hands the event out", () => {
  const item = autoItem("a")
  const notice = { type: "monitor_alert" as const, event: item }
  expect(reduceNotice(initialSession, notice)).toBe(initialSession)
  expect(monitorAlertOf(notice)).toEqual(item)
  expect(monitorAlertOf({ type: "monitor", monitor: RUNNING })).toBeNull()
  expect(monitorAlertOf({ type: "auto_events", items: [item] })).toBeNull()
})

it("routes each alerted event once, and nothing else", () => {
  const seen: string[] = []
  const route = alertRouter((item) => seen.push(item.id))
  route({ type: "auto_events", items: [autoItem("a")] })
  route({ type: "monitor", monitor: RUNNING })
  route({ type: "problem", message: "x" })
  expect(seen).toEqual([])
  route({ type: "monitor_alert", event: autoItem("a") })
  route({ type: "monitor_alert", event: autoItem("a", { revision: 2 }) })
  route({ type: "monitor_alert", event: autoItem("b") })
  expect(seen).toEqual(["a", "b"])
})

it("stores live monitor scan read heads and picks", () => {
  expect(initialSession.monitorScan).toBeNull()
  expect(initialSession.monitorPicks).toEqual([])
  const scan = {
    t0: 100,
    t1: 200,
    rows: [
      {
        station: "TW.YULB",
        state: "running" as const,
        t: 150,
        error: null,
      },
    ],
  }
  let state = reduceNotice(initialSession, { type: "monitor_scan", scan })
  expect(state.monitorScan).toEqual(scan)
  state = reduceNotice(state, { type: "monitor_scan", scan: null })
  expect(state.monitorScan).toBeNull()

  const picks = [
    {
      id: "auto|TW.YULB..BHZ|P|150.000",
      nslc: "TW.YULB..BHZ",
      phase: "P",
      time: 150,
      probability: 0.91,
      method: "auto",
      auto_id: "20261212154449",
    },
  ]
  state = reduceNotice(state, { type: "monitor_picks", picks })
  expect(state.monitorPicks).toEqual(picks)

  const circles = {
    event_id: "20261212154449",
    lat: 23.74,
    lon: 121.81,
    depth_km: 16.9,
    erh_km: 0.7,
    circles: [
      {
        station: "TW.YULB",
        lat: 23.39,
        lon: 121.3,
        phase: "P",
        distance_km: 64,
        residual: 0.1,
        radius_km: 64.6,
      },
    ],
  }
  state = reduceNotice(state, { type: "monitor_circles", circles })
  expect(state.monitorCircles).toEqual(circles)
  state = reduceNotice(state, { type: "monitor_circles", circles: null })
  expect(state.monitorCircles).toBeNull()

  state = reduceNotice(state, {
    type: "station_qc",
    issues: [
      { station: "TW.ETLH", reason: "baseline_drift" },
      { station: "TW.EHYH", reason: "dead_channel" },
    ],
    channels: [{ nslc: "HK.HKPS..HNZ", reason: "dead_channel" }],
  })
  expect(state.stationQc).toEqual({
    "TW.ETLH": "baseline_drift",
    "TW.EHYH": "dead_channel",
  })
  expect(state.channelQc).toEqual({
    "HK.HKPS..HNZ": "dead_channel",
  })
  state = reduceNotice(state, { type: "station_qc", issues: [], channels: [] })
  expect(state.stationQc).toEqual({})
  expect(state.channelQc).toEqual({})
})
