import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import { gunzipSync } from "node:zlib"

import { expect, it } from "vitest"

import {
  BUILTIN_SOURCES,
  BUNDLED_VELOCITY_MODELS,
  defaultConfigView,
  emptyEventItem,
  emptyEventView,
  FrameDrawnReports,
  isStaleRevision,
  MockEngine,
  STALE_REVISION,
  taiwanBhzRows,
  withCurrentEvent,
  type BackupReply,
  type ConfigView,
  type EngineNotice,
  type SettingsArchive,
  type SetSection,
  type EventCommand,
  type EventView,
  type PickItem,
  type ProgressRow,
  type SavedEvent,
  type WorkspaceEvent,
} from "./client.ts"
import { decodeFrame } from "./frame.ts"

it("replays frames and remembers the viewport", async () => {
  const engine = new MockEngine()
  const got: ArrayBuffer[] = []
  await engine.subscribeFrames((bytes) => {
    got.push(bytes)
  })
  const file = readFileSync(
    resolve(
      dirname(fileURLToPath(import.meta.url)),
      "../../../../crates/qn-engine/tests/fixtures/frame_v1.bin"
    )
  )
  const bytes = new ArrayBuffer(file.byteLength)
  new Uint8Array(bytes).set(file)
  engine.pushFrame(bytes)
  expect(got).toEqual([bytes])

  await engine.setViewport({
    id: "main",
    rows: taiwanBhzRows(),
    window: { kind: "live", span_s: 120 },
    px_width: 800,
    display: { utc_offset_secs: 28800 },
  })
  expect(engine.viewports.get("main")?.rows).toHaveLength(8)
  expect(engine.viewports.get("main")?.px_width).toBe(800)

  const frame = decodeFrame(bytes)
  await engine.frameDrawn(frame)
  expect(engine.drawn).toHaveLength(1)
  await engine.config({ type: "sources_apply" })
  expect(engine.connected).toBe(true)
  await engine.config({ type: "sources_disconnect_all" })
  expect(engine.connected).toBe(false)
  await engine.removeViewport("main")
  expect(engine.viewports.has("main")).toBe(false)
})

it("reports a viewport's first drawn frame at once, then at most once a second", async () => {
  const file = readFileSync(
    resolve(
      dirname(fileURLToPath(import.meta.url)),
      "../../../../crates/qn-engine/tests/fixtures/frame_v1.bin"
    )
  )
  const bytes = new ArrayBuffer(file.byteLength)
  new Uint8Array(bytes).set(file)
  const engine = new MockEngine()
  let clock = 0
  const reports = new FrameDrawnReports(
    (drawn) => void engine.frameDrawn(drawn),
    1000,
    () => clock
  )
  // 100 frames at 5 Hz per viewport would be 20 s; pushed within a second
  // they report at most twice.
  for (let index = 0; index < 100; index += 1) {
    reports.drawn(decodeFrame(bytes))
    clock += 10
  }
  expect(engine.drawn.length).toBeGreaterThanOrEqual(1)
  expect(engine.drawn.length).toBeLessThanOrEqual(2)

  // Another viewport's first frame goes out at once.
  const other = { ...decodeFrame(bytes), viewport: "other" }
  const before = engine.drawn.length
  reports.drawn(other)
  expect(engine.drawn.length).toBe(before + 1)
  expect(engine.drawn.at(-1)).toBe(other)

  // A steady 5 Hz stream reports once a second.
  const steady = new FrameDrawnReports(
    (drawn) => void engine.frameDrawn(drawn),
    1000,
    () => clock
  )
  engine.drawn.length = 0
  for (let index = 0; index < 100; index += 1) {
    steady.drawn(other)
    clock += 200
  }
  expect(engine.drawn).toHaveLength(20)
})

it("records an event command", async () => {
  const engine = new MockEngine()
  const nslc = { net: "TW", sta: "NACB", loc: "", cha: "BHZ" }
  await engine.event({ type: "load_catalog_event", id: "us1" })
  await engine.event({
    type: "auto_pick",
    channels: [nslc],
    t0: 10,
    t1: 20,
  })
  await engine.event({ type: "add_global_stations" })
  await engine.event({ type: "cancel_job" })
  expect(engine.events).toEqual([
    { type: "load_catalog_event", id: "us1" },
    { type: "auto_pick", channels: [nslc], t0: 10, t1: 20 },
    { type: "add_global_stations" },
    { type: "cancel_job" },
  ])
})

it("saves, lists, opens and exports through the mock event folder", async () => {
  const engine = new MockEngine()
  const seen: EngineNotice[] = []
  await engine.subscribeEvents((notice) => {
    seen.push(notice)
  })
  const lastEvent = (): EventView | undefined =>
    seen.findLast((notice) => notice.type === "event")?.event as
      EventView | undefined
  const lastSaved = () =>
    seen.findLast((notice) => notice.type === "saved_events")

  await engine.event({ type: "list_saved_events" })
  expect(lastSaved()).toEqual({
    type: "saved_events",
    dir: engine.savedDir,
    items: [],
  })

  const pick: PickItem = {
    id: "k1",
    event_id: "e1",
    nslc: "TW.NACB..BHZ",
    phase: "P",
    time: 1_794_145_810.5,
    uncertainty: null,
    weight: 0,
    polarity: "Unknown",
    source: "manual",
    method: "manual",
    probability: null,
  }
  engine.pushEvent({
    type: "event",
    event: emptyEventView({ revision: 4, dirty: true, picks: [pick] }),
  })
  await engine.event({ type: "save_event" })
  const saved = lastEvent()
  expect(saved?.dirty).toBe(false)
  expect(saved?.revision).toBe(5)
  expect(saved?.path).toBe("20261108T135010Z_event.json")
  expect(saved?.message?.key).toBe("event.saved")
  expect(saved?.events).toMatchObject([
    {
      id: "e1",
      dirty: false,
      edited: true,
      path: "20261108T135010Z_event.json",
    },
  ])
  expect(lastSaved()).toMatchObject({
    items: [
      {
        path: "20261108T135010Z_event.json",
        time: pick.time,
        n_picks: 1,
        located: false,
        magnitude: null,
      },
    ],
  })

  await engine.event({ type: "export_event", format: "quakeml" })
  expect(lastEvent()?.message).toEqual({
    key: "event.exported",
    args: {
      format: "quakeml",
      path: `${engine.savedDir}/20261108T135010Z_event.xml`,
    },
  })

  await engine.event({ type: "new_event" })
  expect(lastEvent()).toMatchObject({
    picks: [],
    other_picks: [pick],
    path: null,
    dirty: false,
    current_id: "e2",
  })
  expect(lastEvent()?.revision).toBe(7)

  // The saved event is still in the workspace: opening its file selects it.
  await engine.event({
    type: "open_event",
    path: "20261108T135010Z_event.json",
  })
  expect(lastEvent()?.current_id).toBe("e1")
  expect(lastEvent()?.picks).toEqual([pick])
  expect(lastEvent()?.events).toHaveLength(2)
  expect(lastEvent()?.message?.key).toBe("event.opened")
  await engine.event({ type: "open_event", path: "../x.json" })
  expect(lastEvent()?.message?.key).toBe("event.open_failed")
  expect(lastEvent()?.picks).toEqual([pick])
})

it("lists the automatic event a saved event was reviewed from, as the engine does", async () => {
  const engine = new MockEngine()
  const seen: EngineNotice[] = []
  await engine.subscribeEvents((notice) => {
    seen.push(notice)
  })
  const lastSaved = () =>
    seen.findLast((notice) => notice.type === "saved_events")
  const pick = pickItem("k1", "e1", "TW.NACB..BHZ", "P", 1_794_145_810.5)

  // Opened from the monitor (`auto_id`) and located: the listing names it.
  engine.pushEvent({
    type: "event",
    event: emptyEventView({
      auto_id: "qn-a",
      dirty: true,
      picks: [pick],
      origin: ORIGIN,
    }),
  })
  await engine.event({ type: "save_event" })
  const path = "19700101T000139Z_event.json"
  expect(lastSaved()).toMatchObject({
    items: [{ path, source: { kind: "auto", id: "qn-a" }, lat: 24.1 }],
  })

  // Its file reopened (a path, no `auto_id`): a save keeps the source.
  engine.pushEvent({
    type: "event",
    event: emptyEventView({ path, auto_id: null, picks: [pick] }),
  })
  await engine.event({ type: "save_event" })
  expect(lastSaved()).toMatchObject({
    items: [
      { path, source: { kind: "auto", id: "qn-a" }, lat: null, lon: null },
    ],
  })

  // A new event of its own has none.
  engine.pushEvent({
    type: "event",
    event: emptyEventView({
      picks: [pickItem("k2", "e1", "TW.SSLB..BHZ", "P", 1_794_145_900)],
    }),
  })
  await engine.event({ type: "save_event" })
  const items = (lastSaved() as { items: SavedEvent[] } | undefined)?.items
  expect(items?.map((item) => [item.path, item.source])).toEqual([
    ["20261108T135140Z_event.json", null],
    [path, { kind: "auto", id: "qn-a" }],
  ])
})

it("saves the events asked for and stays at the current one", async () => {
  const engine = new MockEngine()
  let seen: EventView | null = null
  await engine.subscribeEvents((notice) => {
    if (notice.type === "event") {
      seen = notice.event
    }
  })
  engine.pushEvent({
    type: "event",
    event: emptyEventView({
      dirty: true,
      picks: [
        pickItem("k1", "e1", "TW.NACB..BHZ", "P", 100),
        pickItem("k2", "e2", "TW.SSLB..BHZ", "P", 900),
      ],
      events: [
        { ...emptyEventItem("e1", 1), dirty: true },
        { ...emptyEventItem("e2", 2), dirty: true },
        { ...emptyEventItem("e3", 3), dirty: true },
      ],
    }),
  })
  await engine.event({ type: "save_events", ids: ["e1", "e2", "e9"] })
  expect(seen).toMatchObject({
    current_id: "e1",
    dirty: false,
    events: [
      { id: "e1", dirty: false },
      { id: "e2", dirty: false },
      { id: "e3", dirty: true },
    ],
  })
})

it("publishes job progress for the page to draw", async () => {
  const engine = new MockEngine()
  const seen: EventView[] = []
  await engine.subscribeEvents((notice) => {
    if (notice.type === "event") {
      seen.push(notice.event)
    }
  })
  const rows: ProgressRow[] = [
    { station: "TW.NACB", state: "running", t: 30, error: null },
    { station: "TW.SSLB", state: "failed", t: null, error: "no data" },
    { station: "TW.YULB", state: "waiting", t: null, error: null },
  ]
  const event = blankEvent({
    pending: "picking",
    progress: { stage: "picking", done: 2, total: 8, rows },
  })
  engine.pushEvent({ type: "event", event })
  expect(seen.at(-1)?.progress).toEqual({
    stage: "picking",
    done: 2,
    total: 8,
    rows,
  })
  expect(seen.at(-1)?.pending).toBe("picking")
})

function blankEvent(extra: Partial<EventView>): EventView {
  return emptyEventView({
    scope: { t0: 0, t1: 120, channels: [] },
    prerequisites: { locate: null, autopick: null, magnitudes: null },
    ...extra,
  })
}

// ------------------------------------------------------------- workspace

type Origin = NonNullable<EventView["origin"]>

function pickItem(
  id: string,
  event_id: string | null,
  nslc: string,
  phase: string,
  time: number,
  extra: Partial<PickItem> = {}
): PickItem {
  return {
    id,
    event_id,
    nslc,
    phase,
    time,
    uncertainty: null,
    weight: 0,
    polarity: "unknown",
    source: "Automatic",
    method: "auto",
    probability: 0.9,
    ...extra,
  }
}

function summary(extra: Partial<WorkspaceEvent>): WorkspaceEvent {
  return { ...emptyEventView().events[0]!, ...extra }
}

const ORIGIN: Origin = {
  time: 99,
  lat: 24.1,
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
  n_stations: 2,
  n_p: 2,
  n_s: 1,
  velocity_model: "taiwan_h14_1d",
  unreliable: false,
  arrivals: [],
}

const REFERENCE: NonNullable<EventView["reference"]> = {
  catalog_id: "us1",
  time: 99,
  lat: 24,
  lon: 121.5,
  depth_km: 12,
  magnitude: 3.3,
  mag_type: "mb",
  place: "Hualien",
}

/**
 * Two events and two unassociated picks. `ev1` (current, #1) is located with
 * an ML and a catalogue reference; `ev2` (#2) is known only from its summary.
 */
function workspace(): EventView {
  return withCurrentEvent(
    emptyEventView({
      revision: 10,
      current_id: "ev1",
      origin: ORIGIN,
      magnitudes: [{ mag_type: "ML", value: 3.1, uncertainty: 0.2, n_used: 2 }],
      reference: REFERENCE,
      scope: { t0: 90, t1: 400, channels: ["TW.NACB..BHZ"] },
      tables: { requested: 3, ready: 3, pending: 0, building: 0, failed: 0 },
      picks: [
        pickItem("a1", "ev1", "TW.NACB..BHZ", "P", 100),
        pickItem("a2", "ev1", "TW.NACB..BHN", "S", 105),
        pickItem("a3", "ev1", "TW.SSLB..BHZ", "P", 101),
      ],
      other_picks: [
        pickItem("b1", "ev2", "TW.NACB..BHZ", "P", 300),
        pickItem("b2", "ev2", "TW.YULB..BHZ", "P", 302),
        pickItem("u1", null, "TW.SSLB..BHZ", "P", 301.5),
        pickItem("u2", null, "TW.TPUB..BHZ", "S", 400),
      ],
      events: [
        summary({ id: "ev1", number: 1 }),
        summary({
          id: "ev2",
          number: 2,
          time: 299,
          lat: 23.5,
          lon: 121,
          depth_km: 12,
          magnitude: { value: 2.4, type: "ML" },
          quality: "C",
          n_picks: 2,
          n_stations: 2,
          located: true,
          dirty: true,
          edited: true,
          path: "x.json",
        }),
      ],
      unassociated: 2,
    })
  )
}

/** Every view the mock pushes must describe one consistent workspace. */
function expectConsistent(view: EventView): void {
  const all = [...view.picks, ...view.other_picks]
  expect(view.picks.every((pick) => pick.event_id === view.current_id)).toBe(
    true
  )
  expect(
    view.other_picks.every((pick) => pick.event_id !== view.current_id)
  ).toBe(true)
  expect(new Set(all.map((pick) => pick.id)).size).toBe(all.length)
  expect(view.unassociated).toBe(
    all.filter((pick) => pick.event_id === null).length
  )
  const numbers = view.events.map((item) => item.number)
  expect(numbers).toEqual([...numbers].sort((a, b) => a - b))
  expect(
    view.events.filter((item) => item.id === view.current_id)
  ).toHaveLength(1)
  for (const pick of all) {
    if (pick.event_id !== null) {
      expect(view.events.map((item) => item.id)).toContain(pick.event_id)
    }
  }
  for (const item of view.events) {
    const own = all.filter((pick) => pick.event_id === item.id)
    expect(item.n_picks).toBe(own.length)
    expect(item.n_stations).toBe(
      new Set(own.map((pick) => pick.nslc.split(".").slice(0, 2).join(".")))
        .size
    )
  }
}

/** A mock started from `start`; `run` sends a command and returns the new view. */
async function driven(start: EventView = workspace()) {
  const engine = new MockEngine()
  const views: EventView[] = []
  await engine.subscribeEvents((notice) => {
    if (notice.type === "event") {
      views.push(notice.event)
    }
  })
  engine.pushEvent({ type: "event", event: start })
  const run = async (cmd: EventCommand): Promise<EventView> => {
    const before = views.length
    await engine.event(cmd)
    expect(views).toHaveLength(before + 1)
    const view = views.at(-1)!
    expect(view.revision).toBe(views.at(-2)!.revision + 1)
    expectConsistent(view)
    return view
  }
  return { engine, run }
}

const byId = (view: EventView, id: string): PickItem | undefined =>
  [...view.picks, ...view.other_picks].find((pick) => pick.id === id)
const eventOf = (view: EventView, id: string): WorkspaceEvent | undefined =>
  view.events.find((item) => item.id === id)
const NACB_E = { net: "TW", sta: "NACB", loc: "", cha: "BHE" }
const YULB_Z = { net: "TW", sta: "YULB", loc: "", cha: "BHZ" }

it("places a new pick for the current event, or moves its pick of that station and phase", async () => {
  const { run } = await driven()
  let view = await run({
    type: "place_pick",
    nslc: YULB_Z,
    phase: "P",
    time: 102,
  })
  expect(view.picks).toHaveLength(4)
  expect(view.picks.at(-1)).toEqual({
    id: "p1",
    event_id: "ev1",
    nslc: "TW.YULB..BHZ",
    phase: "P",
    time: 102,
    uncertainty: null,
    weight: 0,
    polarity: "unknown",
    source: "Manual",
    method: "manual",
    probability: null,
  })
  // Another event's pick at that station is left alone.
  expect(byId(view, "b2")).toMatchObject({ event_id: "ev2", time: 302 })
  expect(view).toMatchObject({
    dirty: true,
    origin_stale: true,
    magnitudes_stale: true,
    message: null,
  })
  expect(eventOf(view, "ev1")).toMatchObject({ dirty: true, edited: true })

  view = await run({ type: "place_pick", nslc: NACB_E, phase: "P", time: 99 })
  expect(view.picks).toHaveLength(4)
  expect(byId(view, "a1")).toMatchObject({
    event_id: "ev1",
    nslc: "TW.NACB..BHE",
    time: 99,
    source: "Manual",
    method: "manual",
    probability: null,
  })
  expect(byId(view, "b1")?.time).toBe(300)
})

it("edits picks by id, in the current event, another event or none", async () => {
  const { run } = await driven()
  let view = await run({ type: "move_pick", id: "b1", time: 299.5 })
  expect(byId(view, "b1")).toMatchObject({
    event_id: "ev2",
    time: 299.5,
    source: "Manual",
    method: "manual",
  })
  expect(view.dirty).toBe(false)
  expect(eventOf(view, "ev1")?.dirty).toBe(false)
  expect(eventOf(view, "ev2")).toMatchObject({ dirty: true, edited: true })

  view = await run({ type: "set_polarity", id: "a3", polarity: "Up" })
  expect(byId(view, "a3")).toMatchObject({
    polarity: "up",
    source: "Automatic",
  })
  expect(view).toMatchObject({ dirty: true, origin_stale: true })

  view = await run({ type: "set_weight", id: "b2", weight: 2 })
  expect(byId(view, "b2")?.weight).toBe(2)
  view = await run({ type: "set_uncertainty", id: "u1", uncertainty: 0.1 })
  expect(byId(view, "u1")).toMatchObject({ uncertainty: 0.1, event_id: null })

  view = await run({ type: "move_pick", id: "nope", time: 1 })
  expect(view.message).toEqual({ key: "event.no_such_pick", args: {} })
})

it("changes a phase, displacing the event's other pick of that phase", async () => {
  const { run } = await driven()
  const view = await run({ type: "set_phase", id: "a2", phase: "P" })
  expect(byId(view, "a2")).toMatchObject({ phase: "P", event_id: "ev1" })
  expect(byId(view, "a1")?.event_id).toBeNull()
  expect(view.unassociated).toBe(3)
  expect(view.picks.map((pick) => pick.id)).toEqual(["a2", "a3"])
})

it("deletes a pick and marks its event", async () => {
  const { run } = await driven()
  let view = await run({ type: "delete_pick", id: "b2" })
  expect(byId(view, "b2")).toBeUndefined()
  expect(eventOf(view, "ev2")).toMatchObject({ n_picks: 1, dirty: true })
  view = await run({ type: "delete_pick", id: "u2" })
  expect(view.unassociated).toBe(1)
  expect(view.dirty).toBe(false)
})

it("associates a pick with the current event and unassociates it again", async () => {
  const { run } = await driven()
  let view = await run({ type: "associate_pick", id: "u1" })
  expect(byId(view, "u1")?.event_id).toBe("ev1")
  expect(byId(view, "a3")?.event_id).toBeNull()
  expect(view.unassociated).toBe(2)
  expect(view.dirty).toBe(true)

  view = await run({ type: "associate_pick", id: "b1" })
  expect(byId(view, "b1")?.event_id).toBe("ev1")
  expect(byId(view, "a1")?.event_id).toBeNull()
  expect(eventOf(view, "ev2")).toMatchObject({
    n_picks: 1,
    dirty: true,
    edited: true,
  })

  view = await run({ type: "unassociate_pick", id: "a2" })
  expect(byId(view, "a2")?.event_id).toBeNull()
  expect(view.picks.map((pick) => pick.id).sort()).toEqual(["b1", "u1"])
  // a1, a2, a3 and u2.
  expect(view.unassociated).toBe(4)
})

it("adds an empty current event and keeps the others", async () => {
  const { run } = await driven()
  const view = await run({ type: "new_event" })
  expect(view.current_id).toBe("e1")
  expect(view).toMatchObject({
    picks: [],
    origin: null,
    magnitudes: [],
    reference: null,
    scope: null,
    dirty: false,
    path: null,
    tables: { requested: 3, ready: 3 },
    prerequisites: emptyEventView().prerequisites,
  })
  expect(view.other_picks).toHaveLength(7)
  expect(view.events.map((item) => [item.id, item.number])).toEqual([
    ["ev1", 1],
    ["ev2", 2],
    ["e1", 3],
  ])
  expect(eventOf(view, "e1")).toMatchObject({ dirty: false, edited: false })
  expect(eventOf(view, "ev1")).toMatchObject({
    located: true,
    magnitude: { value: 3.1, type: "ML" },
    reference: "us1",
    n_picks: 3,
  })
})

it("adds an event in place of a completely blank current one", async () => {
  const { run } = await driven()
  let view = await run({ type: "new_event" })
  expect(view.current_id).toBe("e1")
  view = await run({ type: "new_event" })
  expect(view.current_id).toBe("e2")
  expect(view.events.map((item) => [item.id, item.number])).toEqual([
    ["ev1", 1],
    ["ev2", 2],
    ["e2", 3],
  ])
  // A blank event with a pick is no longer blank: it stays.
  view = await run({
    type: "place_pick",
    nslc: YULB_Z,
    phase: "P",
    time: 40,
  })
  view = await run({ type: "new_event" })
  expect(view.events.map((item) => item.id)).toEqual(["ev1", "ev2", "e2", "e3"])
})

it("refuses event switches and pick edits while a job runs; adding cancels it", async () => {
  const start = workspace()
  const { engine, run } = await driven({
    ...start,
    pending: "picking",
    progress: { stage: "picking", done: 1, total: 3, rows: [] },
  })
  const refused: EventCommand[] = [
    { type: "select_event", id: "ev2" },
    { type: "remove_event", id: "ev2", keep_picks: true },
    { type: "move_pick", id: "a1", time: 1 },
    { type: "delete_pick", id: "a1" },
    { type: "associate_pick", id: "u1" },
    { type: "unassociate_pick", id: "a1" },
    { type: "place_pick", nslc: YULB_Z, phase: "P", time: 40 },
  ]
  const pushed: EventView[] = []
  await engine.subscribeEvents((notice) => {
    if (notice.type === "event") {
      pushed.push(notice.event)
    }
  })
  pushed.length = 0
  for (const cmd of refused) {
    await engine.event(cmd)
  }
  expect(pushed).toEqual([])
  expect(engine.events.slice(-refused.length)).toEqual(refused)

  const view = await run({ type: "new_event" })
  expect(view).toMatchObject({ pending: null, progress: null })
  expect(view.global_stations).toEqual(emptyEventView().global_stations)
  expect(view.current_id).toBe("e1")
})

it("selects events and keeps each event's fields across the switch", async () => {
  const { run } = await driven()
  let view = await run({ type: "select_event", id: "ev2" })
  expect(view.current_id).toBe("ev2")
  expect(view.picks.map((pick) => pick.id)).toEqual(["b1", "b2"])
  // Known only from its summary: a minimal origin and magnitude from it.
  expect(view.origin).toMatchObject({
    time: 299,
    lat: 23.5,
    lon: 121,
    depth_km: 12,
    quality: "C",
  })
  expect(view.magnitudes).toEqual([
    {
      mag_type: "ML",
      value: 2.4,
      uncertainty: null,
      n_used: 0,
      lower_bound: false,
      preferred: true,
    },
  ])
  expect(view).toMatchObject({ dirty: true, path: "x.json", reference: null })
  expect(eventOf(view, "ev2")).toMatchObject({ located: true, dirty: true })

  view = await run({ type: "select_event", id: "ev1" })
  expect(view).toMatchObject({
    current_id: "ev1",
    origin: ORIGIN,
    magnitudes: [{ mag_type: "ML", value: 3.1, uncertainty: 0.2, n_used: 2 }],
    reference: REFERENCE,
    scope: { t0: 90, t1: 400, channels: ["TW.NACB..BHZ"] },
    dirty: false,
    origin_stale: false,
  })

  view = await run({ type: "select_event", id: "nope" })
  expect(view.current_id).toBe("ev1")
  expect(view.message).toEqual({
    key: "event.no_such_event",
    args: { id: "nope" },
  })
})

it("keeps the catalogue id of an event known only from its summary", async () => {
  const start = workspace()
  const { run } = await driven({
    ...start,
    events: [
      ...start.events,
      summary({
        id: "ev3",
        number: 3,
        time: 500,
        lat: 22.9,
        lon: 120.5,
        depth_km: 8,
        magnitude: { value: 4.1, type: "Mw" },
        located: true,
        reference: "us9",
      }),
    ],
  })
  const view = await run({ type: "select_event", id: "ev3" })
  expect(view.reference).toEqual({
    catalog_id: "us9",
    time: 500,
    lat: 22.9,
    lon: 120.5,
    depth_km: 8,
    magnitude: 4.1,
    mag_type: "Mw",
    place: "",
  })
  expect(eventOf(view, "ev3")?.reference).toBe("us9")
})

it("keeps an edited non-current event's stale flags until it is current again", async () => {
  const { run } = await driven()
  await run({ type: "select_event", id: "ev2" })
  await run({ type: "new_event" })
  // ev1 is not current: editing its pick marks it, nothing else.
  let view = await run({ type: "move_pick", id: "a1", time: 100.2 })
  expect(eventOf(view, "ev1")).toMatchObject({
    dirty: true,
    edited: true,
    origin_stale: true,
  })
  expect(view.dirty).toBe(false)
  view = await run({ type: "select_event", id: "ev1" })
  expect(view).toMatchObject({
    origin: ORIGIN,
    reference: REFERENCE,
    dirty: true,
    origin_stale: true,
    magnitudes_stale: true,
  })
})

it("removes events, keeping or deleting their picks", async () => {
  let { run } = await driven()
  let view = await run({ type: "remove_event", id: "ev2", keep_picks: true })
  expect(view.events.map((item) => item.id)).toEqual(["ev1"])
  expect(byId(view, "b1")?.event_id).toBeNull()
  expect(view.unassociated).toBe(4)
  expect(view.current_id).toBe("ev1")

  ;({ run } = await driven())
  view = await run({ type: "remove_event", id: "ev2", keep_picks: false })
  expect(byId(view, "b1")).toBeUndefined()
  expect(byId(view, "b2")).toBeUndefined()
  expect(view.other_picks.map((pick) => pick.id)).toEqual(["u1", "u2"])

  view = await run({ type: "remove_event", id: "nope", keep_picks: true })
  expect(view.message).toEqual({
    key: "event.no_such_event",
    args: { id: "nope" },
  })
})

it("hands the current event over when it is removed, and keeps one event", async () => {
  const { run } = await driven()
  await run({ type: "new_event" })
  await run({ type: "select_event", id: "ev1" })
  // #1 removed: the next higher number becomes current.
  let view = await run({ type: "remove_event", id: "ev1", keep_picks: false })
  expect(view.current_id).toBe("ev2")
  expect(view.origin?.lat).toBe(23.5)
  expect(byId(view, "a1")).toBeUndefined()
  // #3 is the highest; removing it falls back to the highest left.
  await run({ type: "select_event", id: "e1" })
  view = await run({ type: "remove_event", id: "e1", keep_picks: true })
  expect(view.current_id).toBe("ev2")
  // The last event: a new empty one takes its place.
  view = await run({ type: "remove_event", id: "ev2", keep_picks: true })
  expect(view.events).toHaveLength(1)
  expect(view.current_id).toBe("e2")
  expect(view.events[0]).toMatchObject({ number: 1, n_picks: 0 })
  expect(view).toMatchObject({ picks: [], origin: null, dirty: false })
  expect(view.other_picks.map((pick) => pick.id).sort()).toEqual([
    "b1",
    "b2",
    "u1",
    "u2",
  ])
  expect(view.unassociated).toBe(4)
})

it("clears the workspace down to one new empty event", async () => {
  const { run } = await driven()
  await run({ type: "new_event" })
  const view = await run({ type: "clear_workspace" })
  expect(view).toMatchObject({
    picks: [],
    other_picks: [],
    unassociated: 0,
    current_id: "e2",
    origin: null,
    magnitudes: [],
    dirty: false,
  })
  expect(view.events).toEqual([summary({ id: "e2", number: 1, edited: false })])
})

it("opens a saved event as a new current event, reusing identical unassociated picks", async () => {
  const { engine, run } = await driven()
  const stored = emptyEventView({
    origin: { ...ORIGIN, time: 300, lat: 23 },
    magnitudes: [{ mag_type: "ML", value: 2, uncertainty: null, n_used: 3 }],
    picks: [
      pickItem("s1", "e1", "TW.SSLB..BHZ", "P", 301.5004),
      pickItem("s2", "e1", "TW.SSLB..BHN", "S", 304),
      pickItem("s3", "e1", "TW.TPUB..BHZ", "S", 400.01),
    ],
  })
  engine.saved.set("old.json", stored)

  let view = await run({ type: "open_event", path: "old.json" })
  expect(view.current_id).toBe("e1")
  expect(view.message).toEqual({
    key: "event.opened",
    args: { name: "old.json" },
  })
  expect(view).toMatchObject({
    origin: { time: 300, lat: 23 },
    path: "old.json",
    dirty: false,
    auto_id: null,
  })
  // u1 is within 1 ms: reused. u2 is 10 ms off: a new pick.
  expect(view.picks.map((pick) => pick.id)).toEqual(["u1", "p1", "p2"])
  expect(byId(view, "u1")?.time).toBe(301.5)
  expect(byId(view, "u2")?.event_id).toBeNull()
  expect(view.unassociated).toBe(1)
  expect(eventOf(view, "e1")).toMatchObject({
    number: 3,
    edited: true,
    dirty: false,
    path: "old.json",
  })
  expect(view.other_picks).toHaveLength(6)

  // Opening it again only selects it.
  await run({ type: "select_event", id: "ev1" })
  view = await run({ type: "open_event", path: "old.json" })
  expect(view.current_id).toBe("e1")
  expect(view.events).toHaveLength(3)
})

it("starts from a pushed view without the workspace fields", async () => {
  const bare = {
    ...emptyEventView({
      revision: 3,
      picks: [
        {
          nslc: "TW.NACB..BHZ",
          phase: "P",
          time: 30,
          uncertainty: null,
          weight: 0,
          polarity: "unknown",
          source: "manual",
        } as unknown as PickItem,
      ],
    }),
  } as Partial<EventView>
  delete bare.other_picks
  delete bare.events
  delete bare.current_id
  delete bare.unassociated
  delete bare.auto_id
  const { run } = await driven(bare as EventView)

  let view = await run({ type: "select_event", id: "current" })
  expect(view.revision).toBe(4)
  expect(view.current_id).toBe("current")
  expect(view.picks).toMatchObject([
    { id: "TW.NACB..BHZ|P|30", event_id: "current" },
  ])
  expect(view.other_picks).toEqual([])
  expect(view.unassociated).toBe(0)
  expect(view.events).toMatchObject([
    { id: "current", number: 1, n_picks: 1, edited: false, auto_id: null },
  ])

  view = await run({
    type: "place_pick",
    nslc: { net: "TW", sta: "SSLB", loc: "", cha: "BHZ" },
    phase: "S",
    time: 35,
  })
  expect(view.picks.map((pick) => pick.id)).toEqual(["TW.NACB..BHZ|P|30", "p1"])
  expect(view.events[0]).toMatchObject({ n_picks: 2, edited: true })

  view = await run({ type: "new_event" })
  expect(view.events.map((item) => [item.id, item.number])).toEqual([
    ["current", 1],
    ["e1", 2],
  ])
})

/**
 * Every `[[model]]` of the bundled travel-time catalogue
 * (`assets/traveltime/catalog.toml`): the fields the engine lists.
 */
function catalogModels(): Record<string, string | boolean>[] {
  const text = readFileSync(
    resolve(
      dirname(fileURLToPath(import.meta.url)),
      "../../../../assets/traveltime/catalog.toml"
    ),
    "utf8"
  )
  return text
    .split(/^\[\[model\]\]$/m)
    .slice(1)
    .map((block) => {
      const field = (name: string) =>
        new RegExp(`^${name} = "([^"]*)"`, "m").exec(block)?.[1] ?? null
      return {
        id: field("id") ?? "",
        name: field("name") ?? "",
        scope: field("scope") ?? "",
        region: field("region") ?? "",
        kind: field("kind") ?? "",
        locatable: field("scope") !== "global",
        station_terms: field("station_terms") !== null,
      }
    })
}

it("the first frame's velocity models are the engine's catalogue", () => {
  const catalogue = catalogModels()
  expect(catalogue.length).toBeGreaterThan(10)
  expect(BUNDLED_VELOCITY_MODELS).toEqual(catalogue)
  expect(defaultConfigView().velocity_models).toEqual(catalogue)
})

function settingsFixture(): Record<
  string,
  { schema: number; data: Record<string, unknown> }
> {
  const text = readFileSync(
    resolve(
      dirname(fileURLToPath(import.meta.url)),
      "../../../../crates/qn-engine/tests/fixtures/settings/defaults-v1.json"
    ),
    "utf8"
  )
  return (
    JSON.parse(text) as {
      sections: Record<
        string,
        { schema: number; data: Record<string, unknown> }
      >
    }
  ).sections
}

it("MockEngine starts from the settings store's defaults", async () => {
  const sections = settingsFixture()
  const data = (name: string) => sections[name]?.data
  const engine = new MockEngine()
  const view = await engine.config({ type: "get" })
  expect(view).toEqual(defaultConfigView())
  expect(view.revision).toBe(0)
  expect(view.workspace).toBeUndefined()
  for (const name of [
    "general",
    "time",
    "subscriptions",
    "stations",
    "monitor",
    "locate",
    "display",
    "map",
    "keybindings",
  ] as const) {
    expect(view[name], name).toEqual(data(name))
  }
  expect(view.sources).toEqual(data("sources")?.sources)
  expect(view.channel_prefs).toEqual(data("channel_prefs")?.channels)
  expect(view.builtin_ids).toEqual(["earthscope-tw", "exptech-studio"])
})

it("MockEngine config() echoes each change as a notice with a new revision", async () => {
  const engine = new MockEngine()
  const seen: EngineNotice[] = []
  await engine.subscribeEvents((notice) => seen.push(notice))
  const configs = () =>
    seen.flatMap((notice) => (notice.type === "config" ? [notice.config] : []))

  // Reading changes nothing.
  const first = await engine.config({ type: "get" })
  expect(seen).toEqual([])

  const map = await engine.config({
    type: "set",
    section: "map",
    patch: { show_labels: false },
  })
  expect(map.revision).toBe(first.revision + 1)
  expect(map.map).toEqual({ ...first.map, show_labels: false })
  expect(map.section_revisions).toEqual({ map: 1 })
  expect(seen).toEqual([{ type: "config", config: map }])

  const prefs = await engine.config({
    type: "channel_prefs_set",
    nslc: "tw.nacb..bhz",
    spectro_window_s: 4,
  })
  expect(prefs.revision).toBe(2)
  expect(prefs.channel_prefs).toEqual({
    "TW.NACB.--.BHZ": { spectro_window_s: 4 },
  })
  const cleared = await engine.config({
    type: "channel_prefs_set",
    nslc: "TW.NACB.--.BHZ",
    spectro_window_s: null,
  })
  expect(cleared.channel_prefs).toEqual({})
  expect(configs().map((view) => view.revision)).toEqual([1, 2, 3])

  // The workspace bumps the revision without a notice, and is read back
  // only on request. Emptying the caches changes no setting.
  const workspace = await engine.config({
    type: "set",
    section: "workspace",
    patch: { live_span_s: 120 },
    base_revision: 0,
  })
  expect(workspace.revision).toBe(4)
  expect(workspace.workspace).toBeUndefined()
  expect(configs()).toHaveLength(3)
  const read = await engine.config({ type: "get", include: ["workspace"] })
  expect(read.workspace).toEqual({ live_span_s: 120 })
  // A save from an older workspace revision is refused, as the engine does.
  const stale = engine.config({
    type: "set",
    section: "workspace",
    patch: { live_span_s: 60 },
    base_revision: 0,
  })
  await expect(stale).rejects.toThrow(STALE_REVISION)
  expect(isStaleRevision(await stale.catch((e: unknown) => e))).toBe(true)
  expect(isStaleRevision(new Error("busy"))).toBe(false)
  expect(
    (await engine.config({ type: "get", include: ["workspace"] })).workspace
  ).toEqual({ live_span_s: 120 })
  const caches = await engine.config({ type: "clear_caches" })
  expect(caches.revision).toBe(4)
  expect(configs()).toHaveLength(3)

  const time = await engine.config({
    type: "set",
    section: "time",
    patch: { ntp_server: "ntp.example" },
  })
  expect(time.revision).toBe(5)
  expect(time.time.ntp_server).toBe("ntp.example")
  expect(time.section_revisions.time).toBe(5)
  expect(configs().at(-1)).toEqual(time)

  // Sections with their own writers are refused, and nothing changes.
  await expect(
    engine.config({
      type: "set",
      section: "sources" as unknown as Exclude<SetSection, "workspace">,
      patch: {},
    })
  ).rejects.toThrow("cannot be changed with set")
  expect((await engine.config({ type: "get" })).revision).toBe(5)

  // A window that subscribes later gets the latest view in the replay.
  const late: ConfigView[] = []
  await engine.subscribeEvents((notice) => {
    if (notice.type === "config") {
      late.push(notice.config)
    }
  })
  expect(late.at(-1)).toEqual(time)
  expect(engine.configCommands).toHaveLength(12)
})

it("MockEngine runs the source commands as the engine does", async () => {
  const engine = new MockEngine()
  const local = {
    ...BUILTIN_SOURCES[0]!,
    id: "local",
    name: "Local",
    endpoint: "127.0.0.1:18000",
    fdsn: "",
    auto_connect: false,
  }
  // Nothing was applied yet: an edit does not wait for Apply.
  let view = await engine.config({ type: "source_upsert", source: local })
  expect(view.sources.map((s) => s.id)).toEqual([
    "earthscope-tw",
    "exptech-studio",
    "local",
  ])
  expect(view.sources[2]?.streams).toEqual([])
  expect(view.needs_apply).toBe(false)
  expect(engine.connected).toBe(false)

  // The startup starts the sources with auto-connect, once, and records
  // them as applied.
  for (const builtin of BUILTIN_SOURCES) {
    view = await engine.config({
      type: "source_upsert",
      source: { ...builtin, enabled: false },
    })
  }
  engine.runStartupSteps()
  expect(engine.connected).toBe(false)
  expect(view.needs_apply).toBe(false)
  view = await engine.config({
    type: "source_upsert",
    source: { ...local, filter: "TW.*.*.BHZ" },
  })
  expect(view.needs_apply).toBe(true)
  view = await engine.config({ type: "sources_apply" })
  expect(view.needs_apply).toBe(false)
  expect(engine.connected).toBe(true)
  expect(engine.connectedSources.at(-1)?.map((s) => s.id)).toEqual(["local"])

  // Connect and disconnect change no settings.
  const revision = view.revision
  view = await engine.config({ type: "source_disconnect", id: "local" })
  expect(engine.connected).toBe(false)
  view = await engine.config({ type: "source_connect", id: "local" })
  expect(engine.connected).toBe(true)
  await expect(
    engine.config({ type: "source_connect", id: "earthscope-tw" })
  ).rejects.toThrow("not an enabled source")
  await engine.config({ type: "sources_disconnect_all" })
  expect(engine.connected).toBe(false)
  view = await engine.config({ type: "sources_connect_all" })
  expect(engine.connected).toBe(true)
  expect(view.revision).toBe(revision)

  // Built-ins stay; others move and go.
  await expect(
    engine.config({ type: "source_remove", id: "exptech-studio" })
  ).rejects.toThrow("built in")
  view = await engine.config({
    type: "source_move",
    id: "local",
    before: "earthscope-tw",
  })
  expect(view.sources.map((s) => s.id)).toEqual([
    "local",
    "earthscope-tw",
    "exptech-studio",
  ])
  view = await engine.config({ type: "source_move", id: "local", before: null })
  expect(view.sources.at(-1)?.id).toBe("local")
  view = await engine.config({ type: "source_remove", id: "local" })
  expect(view.sources.map((s) => s.id)).toEqual([
    "earthscope-tw",
    "exptech-studio",
  ])
})

it("MockEngine stores monitor settings and runs the monitor startup once, as the engine does", async () => {
  const engine = new MockEngine()
  const notices: EngineNotice[] = []
  await engine.subscribeEvents((notice) => notices.push(notice))
  const base = defaultConfigView().monitor

  // A configure is stored in its normal form and echoed to every window.
  await engine.monitor({
    type: "monitor_configure",
    ...base,
    step_s: 600,
    exclude: [" tw.nacb ", "TW.NACB"],
  })
  let view = await engine.config({ type: "get" })
  expect(view.monitor).toEqual({ ...base, step_s: 600, exclude: ["TW.NACB"] })
  expect(view.section_revisions.monitor).toBe(view.revision)
  expect(notices.at(-1)).toEqual({ type: "config", config: view })

  // Outside the engine's limits: refused, nothing stored.
  for (const bad of [
    { step_s: 0 },
    { window_s: 3601 },
    { notify_magnitude: 10.5 },
  ]) {
    await expect(
      engine.monitor({ type: "monitor_configure", ...base, ...bad })
    ).rejects.toThrow("invalid settings")
  }
  expect((await engine.config({ type: "get" })).revision).toBe(view.revision)
  await engine.monitor({ type: "monitor_start" })
  expect(engine.monitorCommands.map((cmd) => cmd.type)).toEqual([
    "monitor_configure",
    "monitor_configure",
    "monitor_configure",
    "monitor_configure",
    "monitor_start",
  ])
  expect(engine.monitorStartup).toEqual([])

  // The startup runs with the stored settings, once.
  const saved = { ...base, notify_magnitude: 4, autostart: true }
  await engine.monitor({ type: "monitor_configure", ...saved })
  view = await engine.config({ type: "get" })
  expect(view.monitor).toEqual(saved)
  engine.runStartupSteps()
  expect(engine.monitorStartup).toEqual([
    { type: "monitor_configure", ...saved },
    { type: "monitor_start" },
  ])
  engine.runStartupSteps()
  expect(engine.monitorStartup).toHaveLength(2)

  // Without autostart it only configures; a manual window's engine never
  // runs it.
  const quiet = new MockEngine()
  await quiet.monitor({
    type: "monitor_configure",
    ...base,
    autostart: false,
  })
  quiet.runStartupSteps()
  expect(quiet.monitorStartup.map((cmd) => cmd.type)).toEqual([
    "monitor_configure",
  ])
  const manual = new MockEngine()
  manual.manual = true
  manual.runStartupSteps()
  expect(manual.monitorStartup).toEqual([])
})

it("MockEngine refuses the time settings while rejectNtp is set", async () => {
  const engine = new MockEngine()
  const view = await engine.config({
    type: "set",
    section: "time",
    patch: { ntp_server: "ntp.example" },
  })
  expect(view.time.ntp_server).toBe("ntp.example")
  engine.rejectNtp = true
  await expect(
    engine.config({
      type: "set",
      section: "time",
      patch: { ntp_server: "bad.example" },
    })
  ).rejects.toThrow("invalid settings")
  expect((await engine.config({ type: "get" })).time.ntp_server).toBe(
    "ntp.example"
  )
})

it("MockEngine pins on subscribe and unpins on unsubscribe, as the live engine does", async () => {
  const engine = new MockEngine()
  const notices: EngineNotice[] = []
  await engine.subscribeEvents((notice) => notices.push(notice))
  const start = (await engine.config({ type: "get" })).revision

  await engine.subscribeChannels(["JP.YOJ..BHZ", "tw.nacb.--.bhe"])
  let view = await engine.config({ type: "get" })
  expect(view.subscriptions).toEqual({
    pinned: ["JP.YOJ.--.BHZ", "TW.NACB.--.BHE"],
    unpinned: [],
  })
  expect(view.revision).toBe(start + 1)
  expect(notices.at(-1)).toEqual({ type: "config", config: view })

  // One state per channel: unsubscribing moves it to the unpinned set.
  await engine.unsubscribeChannels(["JP.YOJ..BHZ", "TW.YULB..BHZ"])
  view = await engine.config({ type: "get" })
  expect(view.subscriptions).toEqual({
    pinned: ["TW.NACB.--.BHE"],
    unpinned: ["JP.YOJ.--.BHZ", "TW.YULB.--.BHZ"],
  })

  // Nothing changes, nothing is written.
  const revision = view.revision
  await engine.unsubscribeChannels(["JP.YOJ.--.BHZ"])
  expect((await engine.config({ type: "get" })).revision).toBe(revision)
  expect(engine.subscribeCalls).toEqual([["JP.YOJ..BHZ", "tw.nacb.--.bhe"]])
  expect(engine.unsubscribeCalls).toHaveLength(2)
})

it("MockEngine as a manual window's engine leaves the settings alone", async () => {
  const engine = new MockEngine()
  engine.manual = true
  const before = await engine.config({ type: "get" })
  await engine.subscribeChannels(["JP.YOJ..BHZ"])
  await engine.unsubscribeChannels(["TW.NACB..BHZ"])
  const after = await engine.config({ type: "get" })
  expect(after.revision).toBe(before.revision)
  expect(after.subscriptions).toEqual({ pinned: [], unpinned: [] })
  expect(engine.subscribeCalls).toEqual([["JP.YOJ..BHZ"]])
  expect(engine.unsubscribeCalls).toEqual([["TW.NACB..BHZ"]])
})

/** `reply` narrowed to `type`, or the test fails. */
function replyOf<T extends BackupReply["type"]>(
  reply: BackupReply,
  type: T
): Extract<BackupReply, { type: T }> {
  expect(reply.type).toBe(type)
  return reply as Extract<BackupReply, { type: T }>
}

it("MockEngine exports, previews and imports the settings in memory", async () => {
  const engine = new MockEngine()
  const seen: EngineNotice[] = []
  await engine.subscribeEvents((notice) => seen.push(notice))
  await engine.config({
    type: "source_upsert",
    source: {
      ...BUILTIN_SOURCES[0]!,
      id: "private",
      name: "Private",
      endpoint: "user:secret@127.0.0.1:18000",
      fdsn: "https://user:secret@fdsn.example/",
    },
  })
  await engine.config({
    type: "set",
    section: "map",
    patch: { base: "terrain" },
  })

  // Every section; window and responses are not ticked by default.
  const inventory = replyOf(
    await engine.backup({ type: "inventory" }),
    "inventory"
  )
  expect(inventory.sections.map((s) => s.section)).toEqual([
    "general",
    "time",
    "sources",
    "subscriptions",
    "stations",
    "monitor",
    "locate",
    "display",
    "channel_prefs",
    "map",
    "keybindings",
    "workspace",
    "window",
    "responses",
  ])
  expect(
    inventory.sections.filter((s) => !s.default_export).map((s) => s.section)
  ).toEqual(["window", "responses"])
  expect(inventory.sections.find((s) => s.section === "sources")?.items).toBe(3)

  // Export through the save dialog: a mock:// file without the credentials.
  const exported = replyOf(
    await engine.backup({
      type: "export",
      sections: ["map", "sources", "general"],
      path: null,
    }),
    "exported"
  )
  expect(exported.sections).toEqual(["general", "sources", "map"])
  expect(exported.redacted).toEqual(["private"])
  expect(exported.path).toMatch(/^mock:\/\/quakeneko-.*\.json\.gz$/)
  const file = engine.archives.get(exported.path)
  expect(file?.format).toBe("quakeneko-settings")
  expect(JSON.stringify(file)).not.toContain("secret")

  // Change the map back; the preview of the file shows what would change.
  await engine.config({
    type: "set",
    section: "map",
    patch: { base: "standard" },
  })
  const preview = replyOf(
    await engine.backup({ type: "preview", path: exported.path }),
    "preview"
  )
  expect(preview.file.name).toBe(exported.path.split("/").pop())
  const byName = new Map(preview.sections.map((s) => [s.section, s]))
  expect([...byName.keys()]).toEqual(["general", "map", "sources"])
  expect(byName.get("map")).toMatchObject({
    diff: { fields: ["base"] },
    importable: true,
    selected: true,
    modes: ["overwrite", "skip"],
  })
  expect(byName.get("general")?.selected).toBe(false)
  // The file's private source lost its credentials, so it differs.
  expect(byName.get("sources")?.diff).toEqual({
    added: 0,
    changed: 1,
    removed: 0,
    unchanged: 2,
  })
  expect(byName.get("sources")?.default_mode).toBe("merge")

  // Apply one section: one commit, echoed to every window.
  const before = (await engine.config({ type: "get" })).revision
  const applied = replyOf(
    await engine.backup({
      type: "apply",
      token: preview.token,
      plan: { map: "overwrite", sources: "skip" },
    }),
    "applied"
  )
  expect(applied).toEqual({
    type: "applied",
    sections: [
      {
        section: "map",
        mode: "overwrite",
        added: 0,
        changed: 1,
        removed: 0,
        unchanged: 0,
        problems: [],
      },
    ],
    restart_needed: false,
  })
  const view = await engine.config({ type: "get" })
  expect(view.map.base).toBe("terrain")
  expect(view.revision).toBe(before + 1)
  expect(view.sources.find((s) => s.id === "private")?.fdsn).toBe(
    "https://user:secret@fdsn.example/"
  )
  expect(seen.at(-1)).toEqual({ type: "config", config: view })
  // The token is gone after the apply.
  await expect(
    engine.backup({
      type: "apply",
      token: preview.token,
      plan: { map: "overwrite" },
    })
  ).rejects.toThrow("preview the file again")
  // Discarding it anyway is not an error: it is the page's Cancel.
  expect(
    await engine.backup({ type: "discard", token: preview.token })
  ).toEqual({ type: "discarded" })

  // A seeded archive (the engine's every-section fixture) through the open
  // dialog; keyed sections merge, responses included.
  const fixture = JSON.parse(
    gunzipSync(
      readFileSync(
        resolve(
          dirname(fileURLToPath(import.meta.url)),
          "../../../../crates/qn-engine/tests/fixtures/settings/settings-v1-all.json.gz"
        )
      )
    ).toString("utf8")
  ) as SettingsArchive
  engine.archives.set("mock://fixture.json.gz", fixture)
  engine.backupOpenPath = "mock://fixture.json.gz"
  const seeded = replyOf(
    await engine.backup({ type: "preview", path: null }),
    "preview"
  )
  expect(seeded.file).toEqual({
    name: "fixture.json.gz",
    version: 1,
    app_version: "26.1.0-26w50a",
    created: "2026-12-15T02:36:12Z",
  })
  expect(seeded.sections).toHaveLength(14)
  expect(seeded.sections.every((s) => s.known && s.importable)).toBe(true)
  expect(seeded.sections.find((s) => s.section === "responses")?.diff).toEqual({
    added: 2,
    changed: 0,
    removed: 0,
    unchanged: 0,
  })
  const merged = replyOf(
    await engine.backup({
      type: "apply",
      token: seeded.token,
      plan: { general: "overwrite", keybindings: "merge", responses: "merge" },
    }),
    "applied"
  )
  expect(merged.sections.map((s) => s.section)).toEqual([
    "general",
    "keybindings",
    "responses",
  ])
  const after = await engine.config({ type: "get" })
  expect(after.general.theme).toBe("light")
  expect(Object.keys(after.keybindings.overrides)).toHaveLength(3)
  expect((await engine.getResponsesSummary()).epoch_count).toBe(2)
  expect(seen.at(-1)).toMatchObject({
    type: "responses",
    summary: { epoch_count: 2 },
  })
  const rows = await engine.queryResponses("TATO")
  expect(rows[0]).toMatchObject({
    net: "IU",
    sta: "TATO",
    loc: "00",
    cha: "BHZ",
    start_ms: 1199145600000,
    end: 1561939199,
    format: "SEED RESP",
  })

  // A section from a newer build is disabled and refused; an unknown one
  // is a warning.
  engine.seedArchive("mock://newer.json.gz", {
    general: { schema: 1, data: { theme: "dark" } },
    map: { schema: 2, data: { base: "streets" } },
    future_thing: { schema: 1, data: {} },
  })
  const newer = replyOf(
    await engine.backup({ type: "preview", path: "mock://newer.json.gz" }),
    "preview"
  )
  const map = newer.sections.find((s) => s.section === "map")
  expect(map).toMatchObject({ known: true, importable: false, selected: false })
  expect(map?.problems[0]).toMatchObject({
    code: "newer_schema",
    severity: "error",
  })
  expect(
    newer.sections.find((s) => s.section === "future_thing")
  ).toMatchObject({
    known: false,
    importable: false,
    problems: [{ code: "unknown_section", severity: "warning" }],
  })
  const revision = (await engine.config({ type: "get" })).revision
  await expect(
    engine.backup({
      type: "apply",
      token: newer.token,
      plan: { general: "overwrite", map: "overwrite" },
    })
  ).rejects.toThrow("newer")
  expect((await engine.config({ type: "get" })).revision).toBe(revision)
  // A stale token's discard keeps the newer preview, and discarding a used
  // token, twice, is `discarded` too.
  expect(await engine.backup({ type: "discard", token: seeded.token })).toEqual(
    { type: "discarded" }
  )
  expect(
    (
      await engine.backup({
        type: "apply",
        token: newer.token,
        plan: { general: "overwrite" },
      })
    ).type
  ).toBe("applied")
  for (let i = 0; i < 2; i += 1) {
    expect(
      await engine.backup({ type: "discard", token: newer.token })
    ).toEqual({ type: "discarded" })
  }
  await expect(
    engine.backup({ type: "preview", path: "mock://missing.json.gz" })
  ).rejects.toThrow("no such file")

  // Closing a dialog cancels.
  engine.cancelBackupSave = true
  engine.backupOpenPath = null
  expect(
    await engine.backup({ type: "export", sections: ["map"], path: null })
  ).toEqual({ type: "cancelled" })
  expect(await engine.backup({ type: "preview", path: null })).toEqual({
    type: "cancelled",
  })
  expect(engine.backupCommands).toHaveLength(17)
})
