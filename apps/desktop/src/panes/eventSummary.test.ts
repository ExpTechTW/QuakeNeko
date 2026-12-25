import { expect, it } from "vitest"

import {
  emptyEventView,
  type AutoEventItem,
  type EventView,
  type PickItem,
} from "@/engine/client.ts"
import { fill, translate } from "@/i18n/index.ts"
import {
  EVENT_GROUPS,
  eventSummary,
  groupCounts,
  groupErrors,
  hasOpenedEvent,
  monitorFailure,
} from "./eventSummary.ts"

/** 2026-11-10 03:43:20 in Taipei. */
const AT = Date.UTC(2026, 10, 9, 19, 43, 20) / 1000

function auto(id: string, extra: Partial<AutoEventItem> = {}): AutoEventItem {
  return {
    id,
    status: "open",
    revision: 3,
    created_at: AT + 30,
    updated_at: AT + 60,
    origin: {
      time: AT,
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
    path: `/mock/QuakeNeko/events/auto/${id}.xml`,
    ...extra,
  }
}

function pick(nslc: string, phase: string, time: number): PickItem {
  return {
    id: `${nslc}|${phase}|${time}`,
    event_id: "e1",
    nslc,
    phase,
    time,
    uncertainty: null,
    weight: 0,
    polarity: "unknown",
    source: "Manual",
    method: "manual",
    probability: null,
  }
}

type Origin = NonNullable<EventView["origin"]>

function origin(extra: Partial<Origin> = {}): Origin {
  return {
    time: AT + 1,
    lat: 23.952,
    lon: 121.604,
    depth_km: 14.6,
    depth_fixed: false,
    depth_source: "free",
    rms: 0.14,
    erh_km: 1.8,
    erz_km: 2.6,
    gap_deg: 142,
    dmin_km: 12,
    quality: "B",
    quality_fit: "A",
    quality_geometry: "B",
    n_stations: 2,
    n_p: 2,
    n_s: 1,
    velocity_model: "taiwan_h14_1d",
    unreliable: false,
    arrivals: [],
    ...extra,
  }
}

const REFERENCE: NonNullable<EventView["reference"]> = {
  catalog_id: "us7000abcd",
  time: AT - 60,
  lat: 23.5,
  lon: 121.4,
  depth_km: 12.5,
  magnitude: 4.2,
  mag_type: "mb",
  place: "Hualien, Taiwan",
}

const PICKS = [
  pick("TW.NACB..BHZ", "P", AT + 5),
  pick("TW.NACB..BHZ", "S", AT + 9),
  pick("TW.SSLB..BHZ", "P", AT + 7),
]

const statusText = (key: string, args: Record<string, string>) =>
  fill(translate("zh-TW", key), args)

it("counts each group's rows, 0 for a list not received yet", () => {
  expect(groupCounts({ autoEvents: [], catalog: null, saved: null })).toEqual({
    auto: 0,
    catalog: 0,
    saved: 0,
  })
  expect(
    groupCounts({
      autoEvents: [auto("a"), auto("b", { status: "withdrawn" }), auto("c")],
      catalog: { items: [1, 2, 3, 4, 5] },
      saved: { items: [1, 2] },
    })
  ).toEqual({ auto: 3, catalog: 5, saved: 2 })
  expect(EVENT_GROUPS).toEqual(["auto", "catalog", "saved"])
})

it("a failed catalogue fetch and a monitor in error are group errors", () => {
  expect(groupErrors(null, null)).toEqual({})
  expect(monitorFailure(null)).toBeNull()
  expect(monitorFailure({ state: "running", error: null })).toBeNull()
  expect(groupErrors({ message: null }, null)).toEqual({})
  const message = { key: "catalog.fetch_failed", args: { text: "HTTP 502" } }
  expect(
    groupErrors(
      { message },
      monitorFailure({ state: "error", error: " boom " })
    )
  ).toEqual({
    auto: { message: null, text: "boom" },
    catalog: { message, text: null },
  })
  // An error state without its text still counts; the page words it.
  expect(
    groupErrors(null, monitorFailure({ state: "error", error: null }))
  ).toEqual({
    auto: { message: null, text: null },
  })
  // A stale error text outside the error state does not.
  expect(monitorFailure({ state: "stopped", error: "old" })).toBeNull()
})

it("an event is open once it has a source, an origin or picks", () => {
  expect(hasOpenedEvent(null)).toBe(false)
  expect(hasOpenedEvent(emptyEventView())).toBe(false)
  expect(hasOpenedEvent(emptyEventView({ auto_id: "a" }))).toBe(true)
  expect(hasOpenedEvent(emptyEventView({ reference: REFERENCE }))).toBe(true)
  expect(hasOpenedEvent(emptyEventView({ path: "x.json" }))).toBe(true)
  expect(hasOpenedEvent(emptyEventView({ origin: origin() }))).toBe(true)
  expect(hasOpenedEvent(emptyEventView({ picks: PICKS.slice(0, 1) }))).toBe(
    true
  )
})

it("an automatic event reads its row: magnitude, status, place and counts", () => {
  const items = [
    auto("a", { revision: 3 }),
    auto("b", {
      status: "final",
      place: "花蓮縣秀林鄉",
      magnitude: { value: 4.1, type: "ML" },
    }),
    auto("c", { status: "withdrawn", magnitude: null }),
  ]
  // The view's own origin and picks differ: the card says what the row says.
  const view = emptyEventView({
    auto_id: "a",
    origin: origin({ depth_km: 30 }),
    picks: PICKS,
  })
  const summary = eventSummary(view, items)
  expect(summary).toEqual({
    source: "auto",
    magnitude: "ML 3.4",
    magnitudeLowerBound: false,
    magnitudeWarnings: [],
    status: { key: "monitor.status_open", args: { revision: "3" } },
    autoStatus: "open",
    time: AT,
    place: "23.85°N 121.60°E",
    depthKm: 12,
    depthFixed: false,
    depthSource: "free",
    quality: "B",
    picks: 14,
    stations: 8,
  })
  expect(
    statusText(summary.status?.key ?? "", summary.status?.args ?? {})
  ).toBe("更新中 r3")

  const final = eventSummary(emptyEventView({ auto_id: "b" }), items)
  expect(final.place).toBe("花蓮縣秀林鄉")
  expect(final.magnitude).toBe("ML 4.1")
  expect(statusText(final.status?.key ?? "", final.status?.args ?? {})).toBe(
    "定案"
  )
  const withdrawn = eventSummary(emptyEventView({ auto_id: "c" }), items)
  expect(withdrawn.magnitude).toBe("—")
  expect(withdrawn.autoStatus).toBe("withdrawn")
  expect(
    statusText(withdrawn.status?.key ?? "", withdrawn.status?.args ?? {})
  ).toBe("撤銷")
})

it("an automatic event whose row is not listed reads the event view", () => {
  const view = emptyEventView({
    auto_id: "gone",
    origin: origin(),
    picks: PICKS,
    magnitudes: [
      {
        mag_type: "Mw",
        value: 3.9,
        uncertainty: null,
        n_used: 2,
        preferred: false,
      },
      {
        mag_type: "ML",
        value: 3.62,
        uncertainty: 0.2,
        n_used: 3,
        preferred: true,
      },
    ],
  })
  expect(eventSummary(view, [auto("a")])).toEqual({
    source: "auto",
    magnitude: "ML 3.6",
    magnitudeLowerBound: false,
    magnitudeWarnings: [],
    status: null,
    autoStatus: null,
    time: AT + 1,
    place: "23.95°N 121.60°E",
    depthKm: 14.6,
    depthFixed: false,
    depthSource: "free",
    quality: "B",
    picks: 3,
    stations: 2,
  })
  // The engine's headline, whichever row it marks: a saturated Mwp too.
  const mwp = emptyEventView({
    auto_id: "gone",
    origin: origin(),
    magnitudes: [
      {
        mag_type: "Mj",
        value: 7.9,
        uncertainty: null,
        n_used: 20,
        preferred: false,
      },
      {
        mag_type: "Mwp",
        value: 7.62,
        uncertainty: 0.1,
        n_used: 30,
        lower_bound: true,
        bound_reason: "mwp_saturation",
        preferred: true,
      },
    ],
  })
  const large = eventSummary(mwp, [auto("a")])
  expect([large.magnitude, large.magnitudeLowerBound]).toEqual([
    "Mwp ≥7.6",
    true,
  ])
})

it("a catalogue earthquake reads its reference until it is located", () => {
  const loaded = eventSummary(emptyEventView({ reference: REFERENCE }), [])
  expect(loaded).toEqual({
    source: "catalog",
    magnitude: "mb 4.2",
    magnitudeLowerBound: false,
    magnitudeWarnings: [],
    status: { key: "events.catalog", args: {} },
    autoStatus: null,
    time: AT - 60,
    place: "Hualien, Taiwan",
    depthKm: 12.5,
    depthFixed: false,
    depthSource: "free",
    quality: null,
    picks: null,
    stations: null,
  })
  expect(statusText("events.catalog", {})).toBe("目錄")

  const located = eventSummary(
    emptyEventView({
      reference: REFERENCE,
      origin: origin(),
      picks: PICKS,
      magnitudes: [{ mag_type: "ML", value: 4.6, uncertainty: 0.2, n_used: 1 }],
    }),
    []
  )
  expect(located.magnitude).toBe("ML 4.6")
  expect(located.time).toBe(AT + 1)
  expect(located.depthKm).toBe(14.6)
  // The catalogue's place name stays the place.
  expect(located.place).toBe("Hualien, Taiwan")
  expect([located.picks, located.stations]).toEqual([3, 2])

  // Without a magnitude, a depth or a place: em dashes and lat/lon.
  const bare = eventSummary(
    emptyEventView({
      reference: {
        ...REFERENCE,
        magnitude: null,
        depth_km: null,
        place: " ",
      },
    }),
    []
  )
  expect(bare.magnitude).toBe("—")
  expect(bare.depthKm).toBeNull()
  expect(bare.place).toBe("23.50°N 121.40°E")
})

it("a depth the locator held is the origin's, marked fixed", () => {
  const held = eventSummary(
    emptyEventView({
      reference: REFERENCE,
      origin: origin({ depth_km: 33, depth_fixed: true }),
    }),
    []
  )
  expect([held.depthKm, held.depthFixed]).toEqual([33, true])
  // Without the origin's depth, the catalogue's is shown as given.
  const fallback = eventSummary(
    emptyEventView({
      reference: REFERENCE,
      origin: origin({ depth_km: null, depth_fixed: true }),
    }),
    []
  )
  expect([fallback.depthKm, fallback.depthFixed]).toEqual([12.5, false])
})

it("a saved event says 已存, before its automatic or catalogue source", () => {
  const view = emptyEventView({
    path: "20240229T000001Z_early.json",
    auto_id: "a",
    reference: REFERENCE,
    origin: origin(),
    picks: PICKS,
  })
  const summary = eventSummary(view, [auto("a")])
  expect(summary.source).toBe("saved")
  expect(summary.status).toEqual({ key: "live.events.group_saved", args: {} })
  expect(statusText("live.events.group_saved", {})).toBe("已存")
  // It reads the saved event, not the monitor's row.
  expect(summary.picks).toBe(3)
  expect(summary.magnitude).toBe("mb 4.2")
})

it("an event without a source has no status and the epicentre as its place", () => {
  const summary = eventSummary(
    emptyEventView({ origin: origin({ quality: " " }), picks: PICKS }),
    []
  )
  expect(summary.source).toBeNull()
  expect(summary.status).toBeNull()
  expect(summary.quality).toBeNull()
  expect(summary.place).toBe("23.95°N 121.60°E")
  expect(eventSummary(emptyEventView(), []).place).toBe("—")
})

it("carries the headline magnitude's warnings, with a lower bound too", () => {
  const few = { key: "event.mag_warning.few_stations", args: { n: "2" } }
  const mismatch = {
    key: "event.mag_warning.moment_mismatch",
    args: { median: "6.68", diff: "0.38", count: "2" },
  }
  // An automatic event: its row's.
  const flagged = auto("a", {
    magnitude: { value: 6.3, type: "Mw", lower_bound: true, warnings: [few] },
  })
  const fromRow = eventSummary(emptyEventView({ auto_id: "a" }), [flagged])
  expect(fromRow.magnitude).toBe("Mw ≥6.3")
  expect(fromRow.magnitudeLowerBound).toBe(true)
  expect(fromRow.magnitudeWarnings).toEqual([few])
  expect(
    eventSummary(emptyEventView({ auto_id: "a" }), [auto("a")])
      .magnitudeWarnings
  ).toEqual([])
  // Any other event: the engine's headline row's, not another row's.
  const view = emptyEventView({
    origin: origin(),
    magnitudes: [
      {
        mag_type: "Mw",
        value: 6.3,
        uncertainty: null,
        n_used: 4,
        warnings: [mismatch],
        preferred: true,
      },
      {
        mag_type: "Mpd",
        value: 6.1,
        uncertainty: null,
        n_used: 3,
        warnings: [few],
        preferred: false,
      },
    ],
  })
  expect(eventSummary(view, []).magnitudeWarnings).toEqual([mismatch])
  // A catalogue reference's magnitude carries none.
  expect(
    eventSummary(emptyEventView({ reference: REFERENCE }), []).magnitudeWarnings
  ).toEqual([])
})
