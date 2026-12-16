import { describe, expect, it } from "vitest"

import {
  emptyEventView,
  MockEngine,
  type EventView,
  type PickItem,
} from "@/engine/client.ts"
import type { HistorySourceOption } from "@/engine/sources.ts"
import { buildHistoryTargets } from "@/shell/historyTargets.ts"
import {
  parseReviewRef,
  pickStations,
  REVIEW_LEAD_S,
  REVIEW_TAIL_S,
  reviewEvent,
  reviewRefOf,
  reviewScope,
  scopeKeys,
} from "./review.ts"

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
    method: "PhaseNet",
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
