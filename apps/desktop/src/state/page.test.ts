import { expect, it } from "vitest"

import {
  emptyEventItem,
  emptyEventView,
  type AutoEventItem,
  type EngineNotice,
  type EventView,
  type PickItem,
  type ProgressView,
} from "@/engine/client.ts"
import {
  initialPage,
  loadedSpan,
  reducePage,
  shareEqual,
  type PageSession,
} from "./page.ts"

it("keeps the latest event view", () => {
  const event = emptyEventView({ revision: 3, dirty: true })
  const next = reducePage(initialPage, { type: "event", event })
  expect(next.event).toBe(event)
  expect(next.version).toBe("")
})

it("shares what a repeated notice repeats, and changes nothing for it", () => {
  const notices: EngineNotice[] = [
    { type: "status", source: "EarthScope", phase: "connected", detail: "" },
    {
      type: "stations",
      stations: [
        {
          id: { net: "TW", sta: "NACB" },
          name: "NACB",
          channels: [{ loc: "", cha: "BHZ" }],
        },
      ],
    },
    {
      type: "catalog",
      catalog: { state: "ready", items: [], fetched_at: 5, message: null },
    },
    { type: "saved_events", dir: "/events", items: [] },
    { type: "auto_events", items: [{ id: "auto-1" } as AutoEventItem] },
    { type: "monitor_picks", picks: [] },
    {
      type: "station_qc",
      issues: [{ station: "TW.NACB", reason: "flatline" }],
      channels: [{ nslc: "TW.NACB..BHZ", reason: "flatline" }],
    },
    { type: "sources", sources: [] },
  ]
  const first = notices.reduce(reducePage, initialPage)
  expect(first.savedEvents).toEqual({ dir: "/events", items: [] })
  expect(structuredClone(notices).reduce(reducePage, first)).toBe(first)

  // A change keeps the parts beside it.
  const next = reducePage(first, {
    type: "catalog",
    catalog: { state: "ready", items: [], fetched_at: 6, message: null },
  })
  expect(next.catalog?.fetched_at).toBe(6)
  expect(next.catalog?.items).toBe(first.catalog?.items)
  expect(next.stations).toBe(first.stations)
})

it("passes other notices to the engine reducer", () => {
  const next = reducePage(initialPage, { type: "problem", message: "boom" })
  expect(next.problems).toEqual(["boom"])
  expect(next.event).toBeNull()
})

it("records mseed_loaded summary for file mode", () => {
  expect(initialPage.mseed).toBeNull()
  const mseed = {
    files: ["gdms_m5.mseed"],
    channels: [{ net: "TW", sta: "YULB", loc: "", cha: "BHZ" }],
    t0: 100,
    t1: 220,
    traces: 1,
  }
  const next = reducePage(initialPage, { type: "mseed_loaded", mseed })
  expect(next.mseed).toEqual(mseed)
})

it("keeps the files' view when a fetch fills their gaps, drops it when it replaces them", () => {
  const mseed = {
    files: ["jma.csv"],
    channels: [{ net: "JP", sta: "ABC", loc: "", cha: "HNZ" }],
    t0: 100,
    t1: 700,
    traces: 3,
  }
  const held = reducePage(initialPage, { type: "mseed_loaded", mseed })
  const history = (state: "loading" | "ready", merged?: boolean) => ({
    type: "history" as const,
    history: {
      state,
      t0: 100,
      t1: 700,
      channels: [],
      traces: 0,
      error: null,
      ...(merged === undefined ? {} : { merged }),
    },
  })
  expect(reducePage(held, history("loading")).mseed).toBe(mseed)
  expect(reducePage(held, history("ready", true)).mseed).toBe(mseed)
  expect(reducePage(held, history("ready", false)).mseed).toBeNull()
  expect(reducePage(held, history("ready")).mseed).toBeNull()
})

function pickItem(nslc: string, time: number): PickItem {
  return {
    id: `${nslc}|P|${time}`,
    event_id: "e1",
    nslc,
    phase: "P",
    time,
    uncertainty: null,
    weight: 0,
    polarity: "up",
    source: "Manual",
    method: "manual",
    probability: null,
  }
}

function located(lat: number): NonNullable<EventView["origin"]> {
  return {
    time: 100,
    lat,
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
    n_stations: 4,
    n_p: 4,
    n_s: 0,
    velocity_model: "1d",
    unreliable: false,
    arrivals: [
      {
        nslc: "TW.NACB..BHZ",
        phase: "P",
        distance_km: 10,
        azimuth: 45,
        residual: 0.1,
        weight: 1,
        used: true,
      },
    ],
  }
}

function step(done: number, total = 10): ProgressView {
  return {
    stage: "picking",
    done,
    total,
    rows: [
      { station: "TW.NACB", state: "running", t: 100 + done, error: null },
    ],
  }
}

/** A job's view as the engine resends it with each progress step. */
function running(
  progress: ProgressView | null,
  extra: Partial<EventView> = {}
) {
  return emptyEventView({
    revision: 1,
    picks: [pickItem("TW.NACB..BHZ", 100), pickItem("TW.YULB..BHZ", 101)],
    origin: located(23.9),
    pending: "picking",
    progress,
    ...extra,
  })
}

function folded(view: EventView, state: PageSession = initialPage) {
  return reducePage(state, { type: "event", event: view })
}

it("keeps the event's identity when only progress changes", () => {
  const first = folded(running(step(1)))
  expect(first.jobProgress).toEqual(step(1))

  const next = folded(running(step(2)), first)
  expect(next.event).toBe(first.event)
  expect(next.jobProgress).toEqual(step(2))
  expect(next.jobProgress).not.toBe(first.jobProgress)
  // The kept view's progress lags; `jobProgress` is the live one.
  expect(next.event?.progress).toEqual(step(1))

  // The same view again changes nothing at all.
  expect(folded(running(step(2)), next)).toBe(next)

  // A progress that disappears reaches `jobProgress` too.
  const idle = folded(running(null), next)
  expect(idle.event).toBe(first.event)
  expect(idle.jobProgress).toBeNull()
})

it("keeps the progress's identity when only the rest of the event changes", () => {
  const first = folded(running(step(1)))
  const next = folded(running(step(1), { revision: 2 }), first)
  expect(next.event).not.toBe(first.event)
  expect(next.jobProgress).toBe(first.jobProgress)
})

/** A changed value for every field of the event view except `progress`. */
const CHANGED: { [K in keyof EventView]-?: EventView[K] } = {
  revision: 2,
  dirty: true,
  path: "2026-12-16T00-00-00.json",
  auto_id: "auto-7",
  scope: { t0: 0, t1: 60, channels: ["TW.NACB..BHZ"] },
  reference: {
    catalog_id: "quake-a",
    time: 100,
    lat: 23.7,
    lon: 121.8,
    depth_km: 12,
    magnitude: 4.6,
    mag_type: "mb",
    place: "Off Hualien, Taiwan",
  },
  origin_stale: true,
  magnitudes_stale: true,
  picks: [pickItem("TW.NACB..BHZ", 100)],
  other_picks: [{ ...pickItem("TW.SSLB..BHZ", 99), event_id: null }],
  events: [emptyEventItem("e1", 1), emptyEventItem("e2", 2)],
  current_id: "e2",
  unassociated: 1,
  origin: located(24.1),
  magnitudes: [{ mag_type: "ML", value: 3.2, uncertainty: 0.1, n_used: 4 }],
  magnitude_diagnostics: [
    { mag_type: "Mw", reason: "no_response", n_valid: 0, min_stations: 3 },
  ],
  cmt: null,
  wphase: null,
  prerequisites: {
    locate: null,
    autopick: { key: "event.busy", args: {} },
    magnitudes: null,
  },
  global_stations: {
    block: { key: "event.global_stations_all_in_scope", args: {} },
    suggested: true,
  },
  pending: "locating",
  progress: step(9),
  saves: 1,
  save_failure: { key: "event.save_failed", args: { text: "full" } },
  measuring: { stage: "magnitudes", done: 0, total: 0, rows: [] },
  message: { key: "event.cancelled", args: {} },
  rejected: 2,
  associated: 1,
  tables: { requested: 5, ready: 1, pending: 4, building: 0, failed: 0 },
  fallback_1d: true,
}

it("changes the event's identity when any other field changes", () => {
  const fields = Object.keys(CHANGED).filter((key) => key !== "progress")
  for (const key of Object.keys(running(step(1)))) {
    expect(Object.keys(CHANGED)).toContain(key)
  }
  const first = folded(running(step(1)))
  for (const key of fields) {
    const view = running(step(1), { [key]: CHANGED[key as keyof EventView] })
    const next = folded(view, first)
    expect(next.event, key).not.toBe(first.event)
    expect(next.event, key).toEqual(view)
  }
  // So does a change deep inside a field, and with the progress.
  const moved = located(23.9)
  moved.arrivals[0].residual = 0.4
  for (const view of [
    running(step(1), { origin: moved }),
    running(step(2), {
      picks: [pickItem("TW.NACB..BHZ", 100), pickItem("TW.YULB..BHZ", 102)],
    }),
  ]) {
    const next = folded(view, first)
    expect(next.event).not.toBe(first.event)
    expect(next.event).toEqual(view)
    expect(next.jobProgress).toEqual(view.progress)
  }
})

it("shares the parts of a changed event that did not change", () => {
  const first = folded(running(step(1)))
  const before = first.event as EventView
  const next = folded(
    running(step(1), {
      picks: [pickItem("TW.NACB..BHZ", 100), pickItem("TW.YULB..BHZ", 102)],
    }),
    first
  ).event as EventView
  expect(next.origin).toBe(before.origin)
  expect(next.prerequisites).toBe(before.prerequisites)
  expect(next.events).toBe(before.events)
  expect(next.picks).not.toBe(before.picks)
  expect(next.picks[0]).toBe(before.picks[0])
  expect(next.picks[1]).not.toBe(before.picks[1])
  expect(next.picks[1].time).toBe(102)
})

it("shareEqual keeps equal values and rebuilds only what changed", () => {
  const prev = { a: [1, { b: 2 }], c: { d: "x" }, e: null as number | null }
  expect(shareEqual(prev, structuredClone(prev))).toBe(prev)

  const grown = shareEqual(prev, { ...structuredClone(prev), e: 3 })
  expect(grown).toEqual({ ...prev, e: 3 })
  expect(grown.a).toBe(prev.a)
  expect(grown.c).toBe(prev.c)

  // Longer, shorter and reordered arrays; added and removed keys.
  const longer = shareEqual(prev.a, [1, { b: 2 }, 3])
  expect(longer).toEqual([1, { b: 2 }, 3])
  expect(longer[1]).toBe(prev.a[1])
  expect(shareEqual(prev.a, [1])).toEqual([1])
  expect(shareEqual(prev.a, [{ b: 2 }, 1])).toEqual([{ b: 2 }, 1])
  const added = shareEqual<Record<string, unknown>>(prev.c, { d: "x", f: 1 })
  expect(added).toEqual({ d: "x", f: 1 })
  const wider: Record<string, unknown> = { d: "x", f: 1 }
  expect(shareEqual(wider, { d: "x" })).toEqual({ d: "x" })
  expect(shareEqual<Record<string, unknown>>({ d: undefined }, {})).toEqual({})

  // Values of other kinds are compared by identity.
  const day = new Date(0)
  expect(shareEqual({ day }, { day: new Date(0) }).day).not.toBe(day)
  expect(shareEqual<unknown>([1], { 0: 1 })).toEqual({ 0: 1 })
  expect(shareEqual<unknown>(null, {})).toEqual({})
})

it("takes the loaded span from a finished fetch, else from the files", () => {
  const span = (history: object | null, mseed: object | null) =>
    loadedSpan({ history, mseed } as Pick<PageSession, "history" | "mseed">)
  const ready = { state: "ready", t0: 10, t1: 20 }
  const files = { t0: 1, t1: 2 }
  expect(span(ready, files)).toEqual({ t0: 10, t1: 20 })
  expect(span({ ...ready, state: "loading" }, files)).toEqual(files)
  expect(span({ ...ready, t1: null }, files)).toEqual(files)
  expect(span(null, { t0: 1, t1: null })).toBeNull()
  expect(span(null, null)).toBeNull()
})
