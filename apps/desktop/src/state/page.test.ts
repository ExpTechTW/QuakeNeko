import { expect, it } from "vitest"

import { emptyEventView, type EventView } from "@/engine/client.ts"
import {
  initialPage,
  reducePage,
  savedEventsOf,
  workspaceView,
} from "./page.ts"

it("keeps the latest event view", () => {
  const event = emptyEventView({ revision: 3, dirty: true })
  const next = reducePage(initialPage, { type: "event", event })
  expect(next.event).toBe(event)
  expect(next.version).toBe("")
})

it("fills the workspace fields an older sender leaves out", () => {
  const { other_picks, events, current_id, unassociated, ...old } =
    emptyEventView({
      revision: 4,
      dirty: true,
      picks: [
        {
          nslc: "TW.NACB..BHZ",
          phase: "P",
          time: 12.5,
          uncertainty: null,
          weight: 0,
          polarity: "up",
          source: "manual",
        } as EventView["picks"][number],
      ],
    })
  void [other_picks, events, current_id, unassociated]
  const view = workspaceView(old as EventView)
  expect(view.other_picks).toEqual([])
  expect(view.unassociated).toBe(0)
  expect(view.current_id).toBe("current")
  expect(view.picks[0]).toMatchObject({
    id: "TW.NACB..BHZ|P|12.5",
    event_id: "current",
  })
  expect(view.events).toHaveLength(1)
  expect(view.events[0]).toMatchObject({
    id: "current",
    number: 1,
    n_picks: 1,
    n_stations: 1,
    dirty: true,
    located: false,
  })
  // A complete view is kept as it is.
  expect(workspaceView(view)).toBe(view)
})

it("counts unassociated picks when the sender does not", () => {
  const view = workspaceView({
    ...emptyEventView(),
    other_picks: [
      { nslc: "TW.A..BHZ", phase: "P", time: 1, event_id: null },
      { nslc: "TW.B..BHZ", phase: "S", time: 2, event_id: "e2" },
    ],
    unassociated: undefined,
  } as unknown as EventView)
  expect(view.unassociated).toBe(1)
  expect(view.other_picks.map((pick) => pick.id)).toEqual([
    "TW.A..BHZ|P|1",
    "TW.B..BHZ|S|2",
  ])
})

it("folds saved_events and reads it defensively", () => {
  expect(savedEventsOf(initialPage)).toBeNull()
  const next = reducePage(initialPage, {
    type: "saved_events",
    dir: "/Users/x/Documents/QuakeNeko/events",
    items: [],
  })
  expect(savedEventsOf(next)).toEqual({
    dir: "/Users/x/Documents/QuakeNeko/events",
    items: [],
  })
  const broken = { ...initialPage, savedEvents: { dir: "x" } } as never
  expect(savedEventsOf(broken)).toBeNull()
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
