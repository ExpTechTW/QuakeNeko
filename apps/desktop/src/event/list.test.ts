import { describe, expect, it } from "vitest"

import type { PickItem, WorkspaceEvent } from "@/engine/client.ts"
import { translate } from "@/i18n/index.ts"
import {
  dirtyEvents,
  eventChips,
  eventFocusWindow,
  eventListRows,
  locatedEventRows,
  rowDepth,
  magnitudeRowTitle,
  unassociatedRows,
} from "./list.ts"

const tw = (key: string) => translate("zh-TW", key)

function item(extra: Partial<WorkspaceEvent> = {}): WorkspaceEvent {
  return {
    id: "e1",
    number: 1,
    time: null,
    lat: null,
    lon: null,
    depth_km: null,
    depth_fixed: false,
    depth_source: "free",
    magnitude: null,
    quality: null,
    n_picks: 0,
    n_stations: 0,
    located: false,
    origin_stale: false,
    dirty: false,
    edited: false,
    reference: null,
    auto_id: null,
    path: null,
    ...extra,
  }
}

function pick(extra: Partial<PickItem> = {}): PickItem {
  return {
    id: "p1",
    event_id: null,
    nslc: "TW.NACB..BHZ",
    phase: "P",
    time: 100,
    uncertainty: null,
    weight: 0,
    polarity: "",
    source: "Automatic",
    method: "auto",
    probability: 0.87,
    ...extra,
  }
}

describe("eventChips", () => {
  it("marks an unlocated event, never also stale", () => {
    expect(eventChips(item({ origin_stale: true }))).toEqual(["unlocated"])
  })

  it("marks a located event stale only when its origin is", () => {
    expect(eventChips(item({ located: true }))).toEqual([])
    expect(eventChips(item({ located: true, origin_stale: true }))).toEqual([
      "stale",
    ])
  })

  it("draws dirty, catalogue and automatic in that order", () => {
    expect(
      eventChips(
        item({
          located: true,
          dirty: true,
          reference: "cwa2024001",
          auto_id: "a1",
        })
      )
    ).toEqual(["dirty", "catalog", "auto"])
  })
})

describe("eventListRows", () => {
  it("orders rows by number and marks the current one", () => {
    const rows = eventListRows({
      current_id: "e2",
      events: [
        item({ id: "e3", number: 3 }),
        item({ id: "e1", number: 1 }),
        item({ id: "e2", number: 2, dirty: true }),
      ],
    })
    expect(rows.map((row) => row.label)).toEqual(["#1", "#2", "#3"])
    expect(rows.map((row) => row.current)).toEqual([false, true, false])
    expect(rows[1]?.dirty).toBe(true)
  })

  it("formats magnitude, depth, quality and counts", () => {
    const [row] = eventListRows({
      current_id: "e1",
      events: [
        item({
          time: 1_700_000_000,
          located: true,
          depth_km: 14.4,
          magnitude: { value: 4.624, type: "ML" },
          quality: "B",
          n_picks: 12,
          n_stations: 7,
        }),
      ],
    })
    expect(row).toMatchObject({
      time: 1_700_000_000,
      magnitude: "ML 4.6",
      magnitudeTitle: "ML 4.62",
      depth: "14 km",
      depthFixed: false,
      depthSource: "free",
      quality: "B",
      picks: 12,
      stations: 7,
      chips: [],
    })
    expect(rowDepth(row!, tw)).toBe("14 km")
  })

  it("draws a held depth as fixed", () => {
    const [held, none] = eventListRows({
      current_id: "e1",
      events: [
        item({
          located: true,
          depth_km: 33,
          depth_fixed: true,
          depth_source: "conventional",
        }),
        item({ id: "e2", depth_km: null }),
      ],
    })
    expect(held).toMatchObject({ depth: "33 km", depthFixed: true })
    expect(rowDepth(held!, tw)).toBe("33 km（固定）")
    expect(rowDepth(none!, tw)).toBe("\u2014")
  })

  it("says where a held depth came from", () => {
    const [prior, user] = eventListRows({
      current_id: "e1",
      events: [
        item({
          located: true,
          depth_km: 48.6,
          depth_fixed: true,
          depth_source: "seismicity_prior",
        }),
        item({
          id: "e2",
          located: true,
          depth_km: 10,
          depth_fixed: true,
          depth_source: "user",
        }),
      ],
    })
    expect(prior).toMatchObject({ depthSource: "seismicity_prior" })
    expect(rowDepth(prior!, tw)).toBe("49 km（區域歷史深度）")
    expect(rowDepth(user!, tw)).toBe("10 km（手動固定）")
  })

  it("shows dashes for what the event does not have yet", () => {
    const [row] = eventListRows({
      current_id: "e1",
      events: [
        item({ magnitude: { value: Number.NaN, type: "ML" }, quality: "" }),
      ],
    })
    expect(row).toMatchObject({
      time: null,
      magnitude: "—",
      magnitudeTitle: null,
      magnitudeLowerBound: false,
      depth: "—",
      quality: "—",
      chips: ["unlocated"],
    })
    expect(magnitudeRowTitle(row!, tw)).toBeNull()
  })

  it("glues ≥ to a lower-bound magnitude and says why in the tooltip", () => {
    const [bound, plain, legacy] = eventListRows({
      current_id: "e1",
      events: [
        item({
          id: "e1",
          number: 1,
          located: true,
          magnitude: { value: 6.58, type: "Mw", lower_bound: true },
        }),
        item({
          id: "e2",
          number: 2,
          located: true,
          magnitude: { value: 6.58, type: "Mw", lower_bound: false },
        }),
        // An older payload without the flag.
        item({
          id: "e3",
          number: 3,
          located: true,
          magnitude: { value: 6.58, type: "Mw" },
        }),
      ],
    })
    expect(bound).toMatchObject({
      magnitude: "Mw ≥6.6",
      magnitudeTitle: "Mw ≥6.58",
      magnitudeLowerBound: true,
    })
    expect(magnitudeRowTitle(bound!, tw)).toBe(
      "Mw ≥6.58\n下限值：此規模在大地震時會飽和，實際規模可能更大"
    )
    for (const row of [plain, legacy]) {
      expect(row).toMatchObject({
        magnitude: "Mw 6.6",
        magnitudeTitle: "Mw 6.58",
        magnitudeLowerBound: false,
      })
      expect(magnitudeRowTitle(row!, tw)).toBe("Mw 6.58")
    }
  })
})

describe("event list warnings", () => {
  it("carries the headline's warnings for a magnitude it shows", () => {
    const few = { key: "event.mag_warning.few_stations", args: { n: "2" } }
    const [flagged, bound, plain, unshown] = eventListRows({
      current_id: "e1",
      events: [
        item({
          id: "e1",
          number: 1,
          magnitude: { value: 4.62, type: "ML", warnings: [few] },
        }),
        item({
          id: "e2",
          number: 2,
          magnitude: {
            value: 6.58,
            type: "Mw",
            lower_bound: true,
            warnings: [few],
          },
        }),
        item({ id: "e3", number: 3, magnitude: { value: 3.1, type: "ML" } }),
        item({
          id: "e4",
          number: 4,
          magnitude: { value: Number.NaN, type: "ML", warnings: [few] },
        }),
      ],
    })
    expect(flagged?.magnitudeWarnings).toEqual([few])
    // A lower bound flagged too: both marks.
    expect(bound).toMatchObject({
      magnitude: "Mw ≥6.6",
      magnitudeLowerBound: true,
      magnitudeWarnings: [few],
    })
    expect(plain?.magnitudeWarnings).toEqual([])
    expect(unshown).toMatchObject({ magnitude: "—", magnitudeWarnings: [] })
    // The tooltip of the value itself is unchanged.
    expect(magnitudeRowTitle(flagged!, tw)).toBe("ML 4.62")
  })
})

describe("unassociatedRows", () => {
  it("lists only picks without an event, earliest first", () => {
    const rows = unassociatedRows({
      other_picks: [
        pick({ id: "a", time: 30, nslc: "TW.SSLB..HHN", phase: "S" }),
        pick({ id: "b", time: 10, event_id: "e2" }),
        pick({ id: "c", time: 20, method: "manual", probability: null }),
        pick({ id: "d", time: 20, nslc: "TW.ELD..EHZ" }),
      ],
    })
    expect(rows.map((row) => row.id)).toEqual(["c", "d", "a"])
    expect(rows[0]).toEqual({
      id: "c",
      nslc: "TW.NACB..BHZ",
      code: "NACB",
      component: "Z",
      phase: "P",
      time: 20,
      method: "manual",
      probability: null,
    })
    expect(rows[2]).toMatchObject({ code: "SSLB", component: "N", phase: "S" })
  })

  it("puts picks without a finite time last", () => {
    const rows = unassociatedRows({
      other_picks: [
        pick({ id: "x", time: Number.NaN }),
        pick({ id: "y", time: 5 }),
      ],
    })
    expect(rows.map((row) => row.id)).toEqual(["y", "x"])
  })
})

describe("dirtyEvents", () => {
  const view = {
    current_id: "e1",
    dirty: true,
    events: [
      item({ id: "e3", number: 3, dirty: true }),
      item({ id: "e1", number: 1 }),
      item({ id: "e2", number: 2 }),
    ],
  }

  it("counts the view's own flag for the current event", () => {
    expect(dirtyEvents(view, null).map((item) => item.number)).toEqual([1, 3])
  })

  it("keeps to the ids asked about", () => {
    expect(dirtyEvents(view, ["e2", "e3"]).map((item) => item.number)).toEqual([
      3,
    ])
    expect(dirtyEvents(view, ["e2"]).map((item) => item.number)).toEqual([])
  })

  it("has nothing to lose without a view", () => {
    expect(dirtyEvents(null, null).map((item) => item.number)).toEqual([])
  })
})

describe("eventFocusWindow", () => {
  it("builds a 150 s window around the event time and clamps to loaded bounds", () => {
    expect(eventFocusWindow(null)).toBeNull()
    expect(eventFocusWindow(1000)).toEqual({ t0: 975, t1: 1125 })
    expect(eventFocusWindow(1000, { t0: 990, t1: 2000 })).toEqual({
      t0: 990,
      t1: 1140,
    })
    expect(eventFocusWindow(1950, { t0: 1000, t1: 2000 })).toEqual({
      t0: 1850,
      t1: 2000,
    })
    expect(eventFocusWindow(1050, { t0: 1000, t1: 1100 })).toEqual({
      t0: 1000,
      t1: 1100,
    })
  })
})

describe("locatedEventRows", () => {
  it("excludes blank, unlocated, and unreliable events from multi-event lists", () => {
    const view = {
      current_id: "e1",
      events: [
        item({
          id: "e1",
          number: 1,
          located: true,
          unreliable: false,
          n_picks: 6,
          n_stations: 4,
        }),
        item({
          id: "e2",
          number: 2,
          located: false,
          n_picks: 0,
          n_stations: 0,
          time: null,
        }),
        item({
          id: "e3",
          number: 3,
          located: false,
          n_picks: 3,
          n_stations: 3,
        }),
        item({
          id: "e4",
          number: 4,
          located: true,
          unreliable: true,
          n_picks: 4,
          n_stations: 3,
        }),
        item({
          id: "e5",
          number: 5,
          located: true,
          unreliable: false,
          n_picks: 8,
          n_stations: 5,
        }),
      ],
    }
    expect(locatedEventRows(view).map((r) => r.id)).toEqual(["e1", "e5"])
  })
})
