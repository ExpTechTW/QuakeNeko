import { describe, expect, it } from "vitest"

import {
  emptyEventView,
  MockEngine,
  type CatalogItem,
  type EventView,
  type HistoryView,
  type PickItem,
  type ReviewRef,
} from "@/engine/client.ts"
import type { HistorySourceOption } from "@/engine/sources.ts"
import { buildHistoryTargets } from "@/shell/historyTargets.ts"
import { noticeHub } from "./hub.ts"
import {
  initialDesk,
  loadReview,
  parseReviewRef,
  ReviewDesk,
  reviewDesk,
  pickStations,
  REVIEW_LEAD_S,
  REVIEW_TAIL_S,
  reviewEvent,
  reviewOpen,
  reviewRefOf,
  reviewScope,
  reviewWindow,
  scopeKeys,
  scopeQuery,
  type ScopeFetch,
} from "./review.ts"
import { commandFor } from "./workspace.ts"

const T = 1_709_164_800.25

function pick(nslc: string, time: number): PickItem {
  return {
    id: `${nslc}|${time}`,
    event_id: "e1",
    nslc,
    phase: "P",
    time,
    uncertainty: null,
    weight: 0,
    polarity: "Unknown",
    source: "Automatic",
    method: "auto",
    probability: null,
  }
}

const PICKS = [
  pick("TW.SSLB..HHZ", T + 9),
  pick("TW.NACB..BHZ", T + 5),
  pick("TW.NACB..BHN", T + 7),
  pick("TW.YULB.00.HHZ", T + 12),
]

function origin(time: number | null): NonNullable<EventView["origin"]> {
  return {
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
  }
}

const REFERENCE: NonNullable<EventView["reference"]> = {
  catalog_id: "us7000abcd",
  time: T - 1,
  lat: 23.5,
  lon: 121.4,
  depth_km: 12,
  magnitude: 4.2,
  mag_type: "mb",
  place: "Hualien",
}

function source(
  id: string,
  protocol: HistorySourceOption["protocol"]
): HistorySourceOption {
  return { id, name: id, protocol, endpoint: `${id}.example`, filter: "" }
}

describe("pickStations", () => {
  it("lists each pick's NET.STA once, in first-seen order", () => {
    expect(pickStations(PICKS)).toEqual(["TW.SSLB", "TW.NACB", "TW.YULB"])
  })

  it("skips what is no station code", () => {
    expect(
      pickStations([pick("NACB", T), pick("", T), pick(" TW.HUAL..HHZ ", T)])
    ).toEqual(["TW.HUAL"])
  })
})

describe("reviewWindow", () => {
  it("is the one review window: origin − 30 s to origin + 150 s", () => {
    expect(REVIEW_LEAD_S).toBe(30)
    expect(REVIEW_TAIL_S).toBe(150)
    expect(reviewWindow(T)).toEqual({ t0: T - 30, t1: T + 150 })
    expect(reviewWindow(0)).toEqual({ t0: -30, t1: 150 })
  })
})

describe("reviewScope", () => {
  it("spans origin − 30 s to origin + 150 s on the picks' stations", () => {
    expect(REVIEW_LEAD_S).toBe(30)
    expect(REVIEW_TAIL_S).toBe(150)
    const stations = pickStations(PICKS)
    expect(
      reviewScope({ kind: "auto", id: "qn-a", time: T, stations })
    ).toEqual({ t0: T - 30, t1: T + 150, stations })
  })

  it("keeps an empty station list when the picks are unknown", () => {
    expect(
      reviewScope({ kind: "catalog", id: "us1", time: T, stations: [] })
    ).toEqual({ t0: T - 30, t1: T + 150, stations: [] })
  })

  it("has no scope without an origin time", () => {
    expect(
      reviewScope({ kind: "saved", id: "a.json", time: null, stations: [] })
    ).toBeNull()
  })
})

describe("reviewRefOf", () => {
  it("names an automatic event by id, with its origin time and stations", () => {
    const view = emptyEventView({
      auto_id: "qn-a",
      origin: origin(T),
      picks: PICKS,
    })
    expect(reviewRefOf(view)).toEqual({
      kind: "auto",
      id: "qn-a",
      time: T,
      stations: ["TW.SSLB", "TW.NACB", "TW.YULB"],
    })
  })

  it("names a catalogue earthquake by id, at its catalogue time without an origin", () => {
    const view = emptyEventView({ reference: REFERENCE })
    expect(reviewRefOf(view)).toEqual({
      kind: "catalog",
      id: "us7000abcd",
      time: T - 1,
      stations: [],
    })
  })

  it("prefers the saved file, which the review desk can open", () => {
    const view = emptyEventView({
      path: "20240229T000000Z_qn-a.json",
      auto_id: "qn-a",
      reference: REFERENCE,
      origin: origin(T),
      picks: PICKS,
    })
    expect(reviewRefOf(view)).toMatchObject({
      kind: "saved",
      id: "20240229T000000Z_qn-a.json",
      time: T,
    })
  })

  it("falls back to the earliest pick time", () => {
    const view = emptyEventView({
      path: "x.json",
      origin: origin(null),
      picks: PICKS,
    })
    expect(reviewRefOf(view)?.time).toBe(T + 5)
  })

  it("names nothing for an event from nowhere", () => {
    expect(reviewRefOf(emptyEventView({ picks: PICKS }))).toBeNull()
  })
})

describe("scopeKeys", () => {
  it("puts each station on the first FDSN archive", () => {
    expect(
      scopeKeys(
        [
          source("winston", "winston"),
          source("es", "fdsn"),
          source("backup", "fdsn"),
        ],
        ["TW.NACB", "TW.SSLB"]
      )
    ).toEqual(["es|TW.NACB", "es|TW.SSLB"])
  })

  it("is a one-off target list: the fetch names the event's stations only", () => {
    const sources = [source("es", "fdsn"), source("backup", "fdsn")]
    const keys = scopeKeys(sources, ["TW.NACB", "TW.SSLB"])
    expect(buildHistoryTargets(sources, new Map(), new Set(keys))).toEqual([
      { source_id: "es", channels: ["TW.NACB.*.*", "TW.SSLB.*.*"] },
    ])
  })

  it("is empty without an FDSN archive or without stations", () => {
    expect(scopeKeys([source("w", "winston")], ["TW.NACB"])).toEqual([])
    expect(scopeKeys([source("es", "fdsn")], [])).toEqual([])
  })
})

describe("scopeQuery", () => {
  const SOURCES = [source("winston", "winston"), source("es", "fdsn")]

  it("shows the scope's real range and the event's stations as targets", () => {
    const ref: ReviewRef = {
      kind: "auto",
      id: "qn-a",
      time: T,
      stations: ["TW.NACB", "TW.SSLB"],
    }
    expect(scopeQuery(ref, SOURCES)).toEqual({
      ref,
      t0: T - 30,
      t1: T + 150,
      // The start in whole seconds; the span as fetched, not a listed one.
      start: Math.floor(T - 30),
      span: 180,
      keys: ["es|TW.NACB", "es|TW.SSLB"],
    })
  })

  it("keeps the user's selection as targets without stations or an FDSN archive", () => {
    const catalog: ReviewRef = {
      kind: "catalog",
      id: "us1",
      time: T,
      stations: [],
    }
    expect(scopeQuery(catalog, SOURCES)?.keys).toBeNull()
    const auto: ReviewRef = { ...catalog, kind: "auto", stations: ["TW.NACB"] }
    expect(scopeQuery(auto, [source("w", "winston")])?.keys).toBeNull()
  })

  it("has none without an origin time", () => {
    expect(
      scopeQuery({ kind: "saved", id: "a.json", time: null, stations: [] }, [])
    ).toBeNull()
  })
})

describe("parseReviewRef", () => {
  it("reads what the shell sends", () => {
    expect(
      parseReviewRef({
        kind: "auto",
        id: " qn-a ",
        time: T,
        stations: ["TW.NACB", "TW.NACB", "bad", 7, "TW.SSLB"],
      })
    ).toEqual({
      kind: "auto",
      id: "qn-a",
      time: T,
      stations: ["TW.NACB", "TW.SSLB"],
    })
    expect(parseReviewRef({ kind: "saved", id: "a.json" })).toEqual({
      kind: "saved",
      id: "a.json",
      time: null,
      stations: [],
    })
  })

  it("refuses what is no reference", () => {
    for (const raw of [
      null,
      undefined,
      "qn-a",
      {},
      { kind: "monitor", id: "x" },
      { kind: "auto" },
      { kind: "auto", id: "  " },
    ]) {
      expect(parseReviewRef(raw)).toBeNull()
    }
  })
})

describe("reviewEvent", () => {
  it("opens the review desk on the history source with the reference", async () => {
    const engine = new MockEngine()
    const ref = {
      kind: "auto" as const,
      id: "qn-a",
      time: T,
      stations: ["TW.NACB"],
    }
    await reviewEvent(engine, ref)
    expect(engine.manualWindows).toEqual([{ tab: "history", event: ref }])
  })
})

const AUTO: ReviewRef = {
  kind: "auto",
  id: "qn-a",
  time: T,
  stations: ["TW.NACB"],
}
const SAVED: ReviewRef = {
  kind: "saved",
  id: "20240229T000000Z_qn-a.json",
  time: T,
  stations: ["TW.NACB"],
}
const CATALOG: ReviewRef = {
  kind: "catalog",
  id: "us7000abcd",
  time: T,
  stations: [],
}

describe("reviewOpen", () => {
  it("opens an automatic event by id and a saved one by file", () => {
    expect(reviewOpen(AUTO)).toEqual({ kind: "open_auto_event", id: "qn-a" })
    expect(reviewOpen(SAVED)).toEqual({
      kind: "open_event",
      path: "20240229T000000Z_qn-a.json",
    })
  })

  it("has nothing to open for a catalogue earthquake", () => {
    expect(reviewOpen(CATALOG)).toBeNull()
  })
})

describe("loadReview", () => {
  const T0 = T - 30
  const T1 = T + 150

  function history(
    state: HistoryView["state"],
    t0: number | null = T0,
    t1: number | null = T1
  ): { type: "history"; history: HistoryView } {
    return {
      type: "history",
      history: { state, t0, t1, channels: [], traces: 0, error: null },
    }
  }

  /** A review desk's engine, its notices flowing; opens go to the engine. */
  async function desk() {
    const engine = new MockEngine()
    await noticeHub(engine).start()
    const open = (action: Parameters<typeof commandFor>[0]) => {
      void engine.event(commandFor(action))
    }
    const scopeFetch = (t0 = T0, t1 = T1): ScopeFetch => ({
      t0,
      t1,
      run: () => engine.fetchHistory(t0, t1, []),
    })
    return { engine, open, scopeFetch }
  }

  it("sends open_auto_event for an automatic event once its scope fetch lands", async () => {
    const { engine, open, scopeFetch } = await desk()
    await loadReview(engine, AUTO, open, scopeFetch())
    expect(engine.historyFetches).toHaveLength(1)
    // Opened before the data landed, the picks would be cleared with the
    // workspace: nothing is sent until the engine says the fetch is done.
    expect(engine.events).toEqual([])
    engine.pushEvent(history("loading"))
    expect(engine.events).toEqual([])
    engine.pushEvent(history("ready"))
    expect(engine.events).toEqual([{ type: "open_auto_event", id: "qn-a" }])
    // Once.
    engine.pushEvent(history("loading"))
    engine.pushEvent(history("ready"))
    expect(engine.events).toHaveLength(1)
  })

  it("never sends open_auto_event for a catalogue or a saved hand-off", async () => {
    const catalog = await desk()
    await loadReview(
      catalog.engine,
      CATALOG,
      catalog.open,
      catalog.scopeFetch()
    )
    catalog.engine.pushEvent(history("loading"))
    catalog.engine.pushEvent(history("ready"))
    expect(catalog.engine.historyFetches).toHaveLength(1)
    expect(catalog.engine.events).toEqual([])

    const saved = await desk()
    await loadReview(saved.engine, SAVED, saved.open, saved.scopeFetch())
    saved.engine.pushEvent(history("loading"))
    expect(saved.engine.events).toEqual([])
    saved.engine.pushEvent(history("ready"))
    expect(saved.engine.events).toEqual([
      { type: "open_event", path: "20240229T000000Z_qn-a.json" },
    ])
  })

  it("opens without waveforms when the fetch fails or is refused", async () => {
    const failed = await desk()
    await loadReview(failed.engine, AUTO, failed.open, failed.scopeFetch())
    failed.engine.pushEvent(history("loading"))
    failed.engine.pushEvent(history("error"))
    expect(failed.engine.events).toEqual([
      { type: "open_auto_event", id: "qn-a" },
    ])

    // Refused by the engine before it started: an error without loading.
    const early = await desk()
    await loadReview(early.engine, AUTO, early.open, early.scopeFetch())
    early.engine.pushEvent(history("error"))
    expect(early.engine.events).toEqual([
      { type: "open_auto_event", id: "qn-a" },
    ])

    // Refused by the shell: the caller gets the refusal to report.
    const refused = await desk()
    const run = () => Promise.reject(new Error("not an enabled source"))
    await expect(
      loadReview(refused.engine, AUTO, refused.open, { t0: T0, t1: T1, run })
    ).rejects.toThrow("not an enabled source")
    expect(refused.engine.events).toEqual([
      { type: "open_auto_event", id: "qn-a" },
    ])
  })

  it("opens at once without a fetch", async () => {
    const { engine, open } = await desk()
    await loadReview(engine, AUTO, open, null)
    expect(engine.events).toEqual([{ type: "open_auto_event", id: "qn-a" }])
    await loadReview(engine, CATALOG, open, null)
    expect(engine.events).toHaveLength(1)
  })

  it("waits for this fetch: what came before it does not count", async () => {
    const { engine, open, scopeFetch } = await desk()
    // The same window already loaded: the hub replays it to new listeners.
    engine.pushEvent(history("loading"))
    engine.pushEvent(history("ready"))
    await loadReview(engine, AUTO, open, scopeFetch())
    expect(engine.events).toEqual([])
    // A ready without its loading is an old answer too.
    engine.pushEvent(history("ready"))
    expect(engine.events).toEqual([])
    engine.pushEvent(history("loading"))
    engine.pushEvent(history("ready"))
    expect(engine.events).toEqual([{ type: "open_auto_event", id: "qn-a" }])
  })

  it("ignores an earlier fetch still starting on another window", async () => {
    const { engine, open, scopeFetch } = await desk()
    await loadReview(engine, AUTO, open, scopeFetch())
    // The engine superseded it with this one: it never lands.
    engine.pushEvent(history("loading", T0 + 600, T1 + 600))
    engine.pushEvent(history("loading"))
    engine.pushEvent(history("ready"))
    expect(engine.events).toEqual([{ type: "open_auto_event", id: "qn-a" }])
  })

  it("drops the open when a later fetch replaces the workspace first", async () => {
    const { engine, open, scopeFetch } = await desk()
    await loadReview(engine, AUTO, open, scopeFetch())
    engine.pushEvent(history("loading"))
    engine.pushEvent(history("loading", T0 + 600, T1 + 600))
    engine.pushEvent(history("ready"))
    expect(engine.events).toEqual([])

    // The next hand-off replaces a waiting one, even on the same window.
    await loadReview(engine, AUTO, open, scopeFetch())
    await loadReview(engine, SAVED, open, scopeFetch())
    engine.pushEvent(history("loading"))
    engine.pushEvent(history("ready"))
    expect(engine.events).toEqual([
      { type: "open_event", path: "20240229T000000Z_qn-a.json" },
    ])
  })
})

describe("ReviewDesk", () => {
  const PARAMS = {
    source: "history" as const,
    range: null,
    event: null,
    label: "manual-2",
  }

  it("starts from the window's params: its opening event is the first hand-off", () => {
    expect(initialDesk(PARAMS)).toEqual({
      source: "history",
      range: null,
      rangeDone: false,
      seq: 0,
      request: null,
      pickTime: null,
      scope: null,
      query: null,
      reference: null,
      label: "manual-2",
    })
    const opened = initialDesk({
      ...PARAMS,
      source: "history",
      range: { t0: T, t1: T + 600 },
      event: AUTO,
    })
    expect(opened.seq).toBe(1)
    expect(opened.request).toEqual({ seq: 1, ref: AUTO })
    expect(opened.range).toEqual({ t0: T, t1: T + 600 })
  })

  it("keeps a hand-off until it is loaded, and shows 歷史 for it", () => {
    const desk = new ReviewDesk({ ...PARAMS, source: "file" })
    let calls = 0
    const stop = desk.subscribe(() => {
      calls += 1
    })
    desk.request(AUTO)
    expect(desk.getState()).toMatchObject({
      seq: 1,
      request: { seq: 1, ref: AUTO },
      source: "history",
    })
    // The same event asked again is a new request.
    desk.request(AUTO)
    expect(desk.getState().request).toEqual({ seq: 2, ref: AUTO })
    // An older request's done changes nothing; the current one's clears it.
    desk.done(1)
    expect(desk.getState().request?.seq).toBe(2)
    desk.done(2)
    expect(desk.getState().request).toBeNull()
    expect(desk.getState().seq).toBe(2)
    expect(calls).toBe(3)
    stop()
    desk.request(SAVED)
    expect(calls).toBe(3)
  })

  it("holds a catalogue row's time, the scope and the opening range's fetch", () => {
    const desk = new ReviewDesk(PARAMS)
    desk.pickTime(T, T + 300)
    desk.pickTime(T + 60, T + 360)
    expect(desk.getState().pickTime).toEqual({
      seq: 2,
      t0: T + 60,
      t1: T + 360,
    })
    desk.pickTimeDone(1)
    expect(desk.getState().pickTime).not.toBeNull()
    desk.pickTimeDone(2)
    expect(desk.getState().pickTime).toBeNull()

    const scope = { kind: "query" as const, t0: T, t1: T + 600, stations: 3 }
    desk.setScope(scope)
    expect(desk.getState().scope).toBe(scope)
    desk.rangeFetched()
    expect(desk.getState().rangeDone).toBe(true)
    // Nothing changed: no new state.
    const before = desk.getState()
    desk.setScope(scope)
    desk.setSource("history")
    expect(desk.getState()).toBe(before)
  })

  it("keeps a hand-off's query until the next hand-off or the user ends it", () => {
    const desk = new ReviewDesk(PARAMS)
    desk.request(AUTO)
    const query = scopeQuery(AUTO, [source("es", "fdsn")])
    desk.setQuery(query)
    expect(desk.getState().query).toBe(query)
    // The next hand-off replaces it (its query bar sets its own).
    desk.request(SAVED)
    expect(desk.getState().query).toBeNull()
    desk.setQuery(query)
    desk.setQuery(null)
    expect(desk.getState().query).toBeNull()
  })

  const QUAKE: CatalogItem = {
    id: CATALOG.id,
    time: T - 1,
    lat: 23.5,
    lon: 121.4,
    depth_km: 12,
    magnitude: 4.2,
    mag_type: "mb",
    place: "Hualien",
  }
  const QUAKE_ORIGIN = {
    time: T - 1,
    lat: 23.5,
    lon: 121.4,
    depth_km: 12,
    magnitude: 4.2,
    mag_type: "mb",
  }

  it("keeps a catalogue hand-off's earthquake as a reference, once the catalogue lists it", () => {
    const desk = new ReviewDesk(PARAMS)
    desk.request(CATALOG)
    expect(desk.getState().reference).toEqual({
      id: CATALOG.id,
      time: T,
      origin: null,
    })
    // The mirrored catalogue may come after the hand-off.
    desk.resolveReference([{ ...QUAKE, id: "other" }])
    expect(desk.getState().reference?.origin).toBeNull()
    desk.resolveReference([{ ...QUAKE, id: "other" }, QUAKE])
    expect(desk.getState().reference?.origin).toEqual(QUAKE_ORIGIN)
    // Resolved once: a later catalogue without it changes nothing.
    const kept = desk.getState()
    desk.resolveReference([])
    expect(desk.getState()).toBe(kept)
    // The same earthquake handed again keeps what is known.
    desk.request(CATALOG)
    expect(desk.getState().reference?.origin).toEqual(QUAKE_ORIGIN)
    // An automatic or saved hand-off keeps no reference.
    desk.request(AUTO)
    expect(desk.getState().reference).toBeNull()
    desk.request(CATALOG)
    desk.request(SAVED)
    expect(desk.getState().reference).toBeNull()
  })

  it("opens with a catalogue earthquake's reference from its params", () => {
    expect(initialDesk({ ...PARAMS, event: CATALOG }).reference).toEqual({
      id: CATALOG.id,
      time: T,
      origin: null,
    })
    expect(initialDesk({ ...PARAMS, event: AUTO }).reference).toBeNull()
  })

  it("drops the reference for a history query over a window without its time", () => {
    const desk = new ReviewDesk(PARAMS)
    desk.request(CATALOG)
    desk.resolveReference([QUAKE])
    // The hand-off's own scope, and a query around the earthquake, keep it.
    desk.setScope({
      kind: "catalog",
      id: CATALOG.id,
      t0: T - 30,
      t1: T + 150,
      stations: 1,
    })
    desk.setScope({ kind: "query", t0: T - 600, t1: T + 600, stations: 2 })
    desk.setScope({ kind: "file" })
    expect(desk.getState().reference?.origin).toEqual(QUAKE_ORIGIN)
    // Another window: the earthquake is no longer what the desk shows.
    desk.setScope({ kind: "query", t0: T + 3600, t1: T + 4200, stations: 2 })
    expect(desk.getState().reference).toBeNull()
  })

  it("is one desk per engine, made from the params once", () => {
    const engine = new MockEngine()
    let reads = 0
    const params = () => {
      reads += 1
      return PARAMS
    }
    const desk = reviewDesk(engine, params)
    expect(reviewDesk(engine, params)).toBe(desk)
    expect(reads).toBe(1)
    expect(reviewDesk(new MockEngine(), params)).not.toBe(desk)
  })
})
