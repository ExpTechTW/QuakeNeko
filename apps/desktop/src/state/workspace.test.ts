import { describe, expect, it } from "vitest"

import {
  actions as a,
  commandFor,
  defaultWorkspace,
  DEFAULT_LAST_FILTER,
  HISTORY_MAX,
  LEGACY_PREF_KEYS,
  loadWorkspace,
  nslcKey,
  readLegacyPrefs,
  STORAGE_KEY,
  stationOf,
  toNslc,
  windowEdges,
  WorkspaceStore,
  type WorkspaceState,
} from "./workspace.ts"

const NOW = 1_800_000_000

function memoryStorage(initial: Record<string, string> = {}) {
  const data = new Map(Object.entries(initial))
  return {
    data,
    writes: 0,
    getItem(key: string) {
      return data.get(key) ?? null
    },
    setItem(key: string, value: string) {
      this.writes += 1
      data.set(key, value)
    },
  }
}

function withRows(...nslcs: string[]): WorkspaceState {
  return {
    ...defaultWorkspace(),
    rows: nslcs.map((nslc) => ({ nslc, kind: "wave" })),
  }
}

describe("defaults", () => {
  it("start with the eight BHZ rows of v1, live, unfiltered", () => {
    const state = defaultWorkspace()
    expect(state.rows.map((row) => row.nslc)).toEqual([
      "TW.KMNB..BHZ",
      "TW.NACB..BHZ",
      "TW.SSLB..BHZ",
      "TW.TPUB..BHZ",
      "TW.TWGB..BHZ",
      "TW.YHNB..BHZ",
      "TW.YULB..BHZ",
      "IU.TATO.00.BHZ",
    ])
    expect(state.window).toEqual({ kind: "live", span_s: 600 })
    expect(state.filter).toEqual({ kind: "none" })
    expect(state.top).toEqual({
      tab: "helicorder",
      collapsed: false,
      fraction: 0.4,
    })
    expect(state.modal).toBeNull()
  })

  it("nslc keys round-trip, with empty and -- locations", () => {
    const nslc = { net: "TW", sta: "NACB", loc: "", cha: "BHZ" }
    expect(nslcKey(nslc)).toBe("TW.NACB..BHZ")
    expect(toNslc("TW.NACB..BHZ")).toEqual(nslc)
    expect(toNslc("TW.NACB.--.BHZ")).toEqual(nslc)
    expect(toNslc("TW.NACB.BHZ")).toBeNull()
    expect(toNslc("TW..00.BHZ")).toBeNull()
    expect(stationOf("IU.TATO.00.BHN")).toBe("IU.TATO")
  })
})

describe("rows", () => {
  it("add skips channels already shown and keeps order", () => {
    const state = withRows("A.B..Z")
    const next = a.addRows(state, ["A.B..Z", "A.C..Z", "A.C..Z", "A.D..Z"])
    expect(next.rows.map((row) => row.nslc)).toEqual([
      "A.B..Z",
      "A.C..Z",
      "A.D..Z",
    ])
    expect(a.addRows(next, ["A.C..Z"])).toBe(next)
  })

  it("add groups three components of the same station together in Z/N/E order", () => {
    let state = withRows("TW.KMNB..BHZ", "TW.NACB..BHZ", "TW.SSLB..BHZ")
    // Adding E then N for NACB inserts them right beside NACB BHZ in Z -> N -> E order.
    state = a.addRows(state, ["TW.NACB..BHE"])
    expect(state.rows.map((row) => row.nslc)).toEqual([
      "TW.KMNB..BHZ",
      "TW.NACB..BHZ",
      "TW.NACB..BHE",
      "TW.SSLB..BHZ",
    ])
    state = a.addRows(state, ["TW.NACB..BHN"])
    expect(state.rows.map((row) => row.nslc)).toEqual([
      "TW.KMNB..BHZ",
      "TW.NACB..BHZ",
      "TW.NACB..BHN",
      "TW.NACB..BHE",
      "TW.SSLB..BHZ",
    ])
    // Adding 2, 1, Z for a new station (TATO) groups them as Z -> 1 -> 2.
    state = a.addRows(state, [
      "IU.TATO.00.BH2",
      "IU.TATO.00.BH1",
      "IU.TATO.00.BHZ",
    ])
    expect(state.rows.map((row) => row.nslc)).toEqual([
      "TW.KMNB..BHZ",
      "TW.NACB..BHZ",
      "TW.NACB..BHN",
      "TW.NACB..BHE",
      "TW.SSLB..BHZ",
      "IU.TATO.00.BHZ",
      "IU.TATO.00.BH1",
      "IU.TATO.00.BH2",
    ])
  })

  it("add uses the given kind or inherits the active unified kind", () => {
    const next = a.addRows(withRows(), ["A.B..Z"], "spectrogram")
    expect(next.rows).toEqual([{ nslc: "A.B..Z", kind: "spectrogram" }])
    const inherited = a.addRows(next, ["A.C..Z"])
    expect(inherited.rows).toEqual([
      { nslc: "A.B..Z", kind: "spectrogram" },
      { nslc: "A.C..Z", kind: "spectrogram" },
    ])
  })

  it("remove drops rows, their selection and anchor, and keeps the selected pick", () => {
    let state = withRows("A.B..Z", "A.C..Z", "A.D..Z")
    state = a.select(state, "A.C..Z", "only")
    state = a.setSelectedPick(state, "p3")
    const next = a.removeRows(state, ["A.C..Z"])
    expect(next.rows.map((row) => row.nslc)).toEqual(["A.B..Z", "A.D..Z"])
    expect(next.selection).toEqual([])
    expect(next.anchor).toBeNull()
    expect(next.selectedPick).toBe("p3")
    expect(a.removeRows(next, ["X.Y..Z"])).toBe(next)
  })

  it("toggle removes when all are shown, else adds the missing", () => {
    const state = withRows("A.B..Z")
    const added = a.toggleRows(state, ["A.B..Z", "A.B..N"])
    expect(added.rows.map((row) => row.nslc)).toEqual(["A.B..Z", "A.B..N"])
    const removed = a.toggleRows(added, ["A.B..Z", "A.B..N"])
    expect(removed.rows).toEqual([])
    expect(a.toggleRows(state, [])).toBe(state)
  })

  it("move stops at the ends and keeps the selection in row order", () => {
    let state = withRows("A.A..Z", "A.B..Z", "A.C..Z")
    state = a.select(state, "A.A..Z", "only")
    state = a.select(state, "A.C..Z", "toggle")
    const moved = a.moveRow(state, "A.C..Z", -2)
    expect(moved.rows.map((row) => row.nslc)).toEqual([
      "A.C..Z",
      "A.A..Z",
      "A.B..Z",
    ])
    expect(moved.selection).toEqual(["A.C..Z", "A.A..Z"])
    expect(a.moveRow(moved, "A.C..Z", -1)).toBe(moved)
    expect(a.moveRow(moved, "X.X..Z", 1)).toBe(moved)
  })

  it("reorderRow places a row at any target index and clamps out-of-bounds", () => {
    let state = withRows("A.A..Z", "A.B..Z", "A.C..Z", "A.D..Z")
    state = a.select(state, "A.A..Z", "only")
    state = a.select(state, "A.D..Z", "toggle")
    const down = a.reorderRow(state, "A.A..Z", 2)
    expect(down.rows.map((r) => r.nslc)).toEqual([
      "A.B..Z",
      "A.C..Z",
      "A.A..Z",
      "A.D..Z",
    ])
    expect(down.selection).toEqual(["A.A..Z", "A.D..Z"])
    const top = a.reorderRow(down, "A.D..Z", -5)
    expect(top.rows.map((r) => r.nslc)).toEqual([
      "A.D..Z",
      "A.B..Z",
      "A.C..Z",
      "A.A..Z",
    ])
    expect(top.selection).toEqual(["A.D..Z", "A.A..Z"])
    expect(a.reorderRow(top, "A.D..Z", 0)).toBe(top)
  })

  it("setKind changes only the named rows", () => {
    const state = withRows("A.B..Z", "A.C..Z")
    const next = a.setKind(state, ["A.C..Z"], "spectra")
    expect(next.rows.map((row) => row.kind)).toEqual(["wave", "spectra"])
    expect(a.setKind(next, ["A.C..Z"], "spectra")).toBe(next)
  })

  it("setAllKind unifies every row to the same view kind", () => {
    const state = a.setKind(withRows("A.B..Z", "A.C..Z"), ["A.C..Z"], "spectra")
    const next = a.setAllKind(state, "spectrogram")
    expect(next.rows.map((row) => row.kind)).toEqual([
      "spectrogram",
      "spectrogram",
    ])
    expect(a.setAllKind(next, "spectrogram")).toBe(next)
  })
})

describe("selection", () => {
  const rows = ["A.A..Z", "A.B..Z", "A.C..Z", "A.D..Z"]

  it("only, toggle and range", () => {
    let state = withRows(...rows)
    state = a.select(state, "A.B..Z", "only")
    expect(state.selection).toEqual(["A.B..Z"])
    state = a.select(state, "A.D..Z", "toggle")
    expect(state.selection).toEqual(["A.B..Z", "A.D..Z"])
    state = a.select(state, "A.B..Z", "toggle")
    expect(state.selection).toEqual(["A.D..Z"])
    state = a.select(state, "A.A..Z", "range")
    expect(state.selection).toEqual(["A.A..Z", "A.B..Z"])
    expect(state.anchor).toBe("A.B..Z")
    state = a.select(state, "A.D..Z", "range")
    expect(state.selection).toEqual(["A.B..Z", "A.C..Z", "A.D..Z"])
  })

  it("range without an anchor selects just the row", () => {
    const state = a.select(withRows(...rows), "A.C..Z", "range")
    expect(state.selection).toEqual(["A.C..Z"])
    expect(state.anchor).toBe("A.C..Z")
  })

  it("unknown rows and repeats change nothing", () => {
    const state = a.select(withRows(...rows), "A.B..Z", "only")
    expect(a.select(state, "X.X..Z", "only")).toBe(state)
    expect(a.select(state, "A.B..Z", "only")).toBe(state)
  })

  it("all, clear, previous and next", () => {
    let state = withRows(...rows)
    expect(a.selectNext(state).selection).toEqual(["A.A..Z"])
    expect(a.selectPrev(state).selection).toEqual(["A.D..Z"])
    state = a.select(state, "A.B..Z", "only")
    expect(a.selectNext(state).selection).toEqual(["A.C..Z"])
    expect(a.selectPrev(state).selection).toEqual(["A.A..Z"])
    const last = a.select(state, "A.D..Z", "only")
    expect(a.selectNext(last)).toBe(last)
    expect(a.selectAll(state).selection).toEqual(rows)
    expect(a.clearSelection(a.selectAll(state)).selection).toEqual([])
    expect(a.selectNext(withRows())).toEqual(withRows())
  })
})

describe("window", () => {
  const live = defaultWorkspace()
  const fixed = (t0: number, t1: number): WorkspaceState => ({
    ...live,
    window: { kind: "fixed", t0, t1 },
  })

  it("setWindow pushes only when asked and clamps to now", () => {
    const pushed = a.setWindow(
      live,
      { kind: "fixed", t0: NOW - 50, t1: NOW + 50 },
      { push: true, now: NOW }
    )
    expect(pushed.window).toEqual({ kind: "fixed", t0: NOW - 100, t1: NOW })
    expect(pushed.history).toEqual([live.window])
    const quiet = a.setWindow(live, { kind: "fixed", t0: 0, t1: 10 })
    expect(quiet.history).toEqual([])
    expect(a.setWindow(live, { kind: "fixed", t0: 10, t1: 10 })).toBe(live)
    expect(a.setWindow(live, { kind: "live", span_s: 600 })).toBe(live)
  })

  it("history keeps the last 50 windows and back pops them", () => {
    let state = live
    for (let i = 0; i < 60; i += 1) {
      state = a.setWindow(
        state,
        { kind: "fixed", t0: i, t1: i + 10 },
        { push: true }
      )
    }
    expect(state.history).toHaveLength(HISTORY_MAX)
    expect(state.history.at(-1)).toEqual({ kind: "fixed", t0: 58, t1: 68 })
    const back = a.back(state)
    expect(back.window).toEqual({ kind: "fixed", t0: 58, t1: 68 })
    expect(back.history).toHaveLength(HISTORY_MAX - 1)
    expect(a.back(live)).toBe(live)
  })

  it("goLive keeps the span and pushes the fixed window", () => {
    const state = fixed(NOW - 700, NOW - 100)
    const next = a.goLive(state)
    expect(next.window).toEqual({ kind: "live", span_s: 600 })
    expect(next.history).toEqual([state.window])
    expect(a.back(next).window).toEqual(state.window)
    expect(a.goLive(live)).toBe(live)
  })

  it("pan: live cannot go later; earlier fixes the window", () => {
    expect(a.pan(live, 0.2, NOW)).toBe(live)
    expect(a.pan(live, -0.2, Number.NaN)).toBe(live)
    const next = a.pan(live, -0.2, NOW)
    expect(next.window).toEqual({ kind: "fixed", t0: NOW - 720, t1: NOW - 120 })
    expect(next.history).toEqual([live.window])
  })

  it("pan never ends after now", () => {
    const state = fixed(NOW - 150, NOW - 50)
    expect(a.pan(state, 1, NOW).window).toEqual({
      kind: "fixed",
      t0: NOW - 100,
      t1: NOW,
    })
    const atNow = fixed(NOW - 100, NOW)
    expect(a.pan(atNow, 0.2, NOW)).toBe(atNow)
  })

  it("zoom keeps live live and zooms fixed windows around the centre", () => {
    expect(a.zoom(live, 0.5, NOW).window).toEqual({ kind: "live", span_s: 300 })
    const state = fixed(NOW - 1000, NOW - 800)
    expect(a.zoom(state, 0.5, NOW).window).toEqual({
      kind: "fixed",
      t0: NOW - 950,
      t1: NOW - 850,
    })
    const out = a.zoom(fixed(NOW - 100, NOW), 2, NOW)
    expect(out.window).toEqual({ kind: "fixed", t0: NOW - 200, t1: NOW })
    expect(out.history).toHaveLength(1)
  })

  it("zoom clamps the span", () => {
    const tiny = a.zoom(
      { ...live, window: { kind: "live", span_s: 0.5 } },
      0.5,
      NOW
    )
    expect(tiny.window).toEqual({ kind: "live", span_s: 0.5 })
  })

  it("boxZoom orders the edges, ignores short boxes, clamps to now", () => {
    const next = a.boxZoom(live, NOW - 10, NOW - 40, NOW)
    expect(next.window).toEqual({ kind: "fixed", t0: NOW - 40, t1: NOW - 10 })
    expect(next.history).toEqual([live.window])
    expect(a.boxZoom(live, NOW - 10, NOW - 10.2, NOW)).toBe(live)
    expect(a.boxZoom(live, NOW - 5, NOW + 5, NOW).window).toEqual({
      kind: "fixed",
      t0: NOW - 10,
      t1: NOW,
    })
  })

  it("goTo keeps the span and places t at the given fraction", () => {
    const centred = a.goTo(live, NOW - 1000, NOW)
    expect(centred.window).toEqual({
      kind: "fixed",
      t0: NOW - 1300,
      t1: NOW - 700,
    })
    const quarter = a.goTo(live, NOW - 1000, NOW, 0.25)
    expect(quarter.window).toEqual({
      kind: "fixed",
      t0: NOW - 1150,
      t1: NOW - 550,
    })
    expect(a.goTo(live, NOW, NOW).window).toEqual({
      kind: "fixed",
      t0: NOW - 600,
      t1: NOW,
    })
  })

  it("windowEdges ends a live window at now", () => {
    expect(windowEdges(live.window, NOW)).toEqual({ t0: NOW - 600, t1: NOW })
  })
})

describe("filter", () => {
  const band = { kind: "bandpass", low_hz: 2, high_hz: 8 } as const

  it("set remembers the last non-none filter", () => {
    const state = a.setFilter(defaultWorkspace(), band)
    expect(state.filter).toEqual(band)
    expect(state.lastFilter).toEqual(band)
    const off = a.setFilter(state, { kind: "none" })
    expect(off.lastFilter).toEqual(band)
    expect(a.setFilter(off, { kind: "none" })).toBe(off)
  })

  it("F toggles between none and the last filter", () => {
    const on = a.setFilter(defaultWorkspace(), band)
    const off = a.toggleFilter(on)
    expect(off.filter).toEqual({ kind: "none" })
    expect(a.toggleFilter(off).filter).toEqual(band)
    expect(a.toggleFilter(defaultWorkspace()).filter).toEqual(
      DEFAULT_LAST_FILTER
    )
  })
})

describe("panels and transient state", () => {
  it("setters merge and return the same state when nothing changes", () => {
    const state = defaultWorkspace()
    expect(a.setTop(state, { tab: "helicorder" })).toBe(state)
    expect(a.setTop(state, { fraction: 2 }).top.fraction).toBe(0.85)
    expect(a.setTop(state, { fraction: 0 }).top.fraction).toBe(0.15)
    expect(a.setLeft(state, { tab: "log" }).left).toEqual({
      tab: "log",
      collapsed: false,
    })
    const panel = a.setEventPanel(state, { open: { locate: false } })
    expect(panel.eventPanel.open).toEqual({
      events: true,
      picks: true,
      locate: false,
      magnitude: true,
    })
    expect(a.setEventPanel(panel, { open: { locate: false } })).toBe(panel)
    expect(a.setHeli(state, { follow: false }).heli.follow).toBe(false)
    expect(a.setMap(state, { base: "terrain" }).map.base).toBe("terrain")
    expect(
      a.setPrefs(state, { runInBackground: false }).prefs.runInBackground
    ).toBe(false)
    expect(a.setPrefs(state, { runInBackground: true })).toBe(state)
    expect(a.setArmed(state, null)).toBe(state)
    expect(a.setArmed(state, "P").armed).toBe("P")
    expect(a.setActivePane(state, "wave")).toBe(state)
  })

  it("cursor compares by value; the selected pick is an id or null", () => {
    const state = a.setCursor(defaultWorkspace(), { t: 5, nslc: "A.B..Z" })
    expect(a.setCursor(state, { t: 5, nslc: "A.B..Z" })).toBe(state)
    expect(a.setCursor(state, null).cursor).toBeNull()
    expect(defaultWorkspace().selectedPick).toBeNull()
    const picked = a.setSelectedPick(state, "p7")
    expect(picked.selectedPick).toBe("p7")
    expect(a.setSelectedPick(picked, "p7")).toBe(picked)
    expect(a.setSelectedPick(picked, null).selectedPick).toBeNull()
  })

  it("modals are one at a time", () => {
    const settings = a.openModal(defaultWorkspace(), { kind: "settings" })
    const sheet = a.openModal(settings, { kind: "shortcuts" })
    expect(sheet.modal).toEqual({ kind: "shortcuts" })
    expect(a.closeModal(sheet).modal).toBeNull()
  })

  it("showInHelicorder and showOnMap switch and expand their panels", () => {
    const collapsed = a.setLeft(
      a.setTop(defaultWorkspace(), {
        collapsed: true,
        tab: "map",
      }),
      { tab: "channels", collapsed: true }
    )
    const heli = a.showInHelicorder(collapsed, "A.B..Z")
    expect(heli.top).toMatchObject({ tab: "helicorder", collapsed: false })
    expect(heli.heli).toMatchObject({ nslc: "A.B..Z", follow: false })
    const map = a.showOnMap(heli, { lat: 24, lon: 121 })
    expect(map.left).toEqual({ tab: "map", collapsed: false })
    expect(map.mapFocus).toEqual({ lat: 24, lon: 121, seq: 1 })
    expect(a.showOnMap(map, { lat: 24, lon: 121 }).mapFocus?.seq).toBe(2)
    expect(a.openLog(defaultWorkspace()).left).toEqual({
      tab: "log",
      collapsed: false,
    })
  })

  it("focusMap updates mapFocus without switching the left pane tab", () => {
    const channels = a.setLeft(defaultWorkspace(), {
      tab: "channels",
      collapsed: false,
    })
    const focused = a.focusMap(channels, { lat: 24.5, lon: 121.3 })
    expect(focused.left).toEqual({ tab: "channels", collapsed: false })
    expect(focused.mapFocus).toEqual({ lat: 24.5, lon: 121.3, seq: 1 })
    expect(a.focusMap(focused, { lat: Number.NaN, lon: 121.3 })).toBe(focused)
    expect(a.focusMap(focused, null)).toBe(focused)
    const reset = a.resetMapFocus(focused)
    expect(reset.left).toEqual({ tab: "channels", collapsed: false })
    expect(reset.mapFocus).toEqual({ reset: true, seq: 2 })
  })

  it("saves user channels on event open, keeps them across event hops, and restores on exit", () => {
    const storage = memoryStorage()
    const base = defaultWorkspace()
    const customRows = [
      { nslc: "TW.NACB..BHZ", kind: "wave" as const },
      { nslc: "TW.YULB..BHZ", kind: "spectrogram" as const },
    ]
    const store = new WorkspaceStore({ ...base, rows: customRows }, storage)
    store.actions.setWindow({ kind: "fixed", t0: 100, t1: 300 }, { push: true })

    // Opening Event A captures customRows once.
    store.actions.enterEventRows(["TW.TATO.00.BHZ", "TW.YHNB..BHZ"])
    expect(store.getState().rows.map((r) => r.nslc)).toEqual([
      "TW.TATO.00.BHZ",
      "TW.YHNB..BHZ",
    ])
    expect(store.getState().savedRows).toEqual(customRows)

    // Hopping directly to Event B keeps the original customRows (not Event A's).
    store.actions.enterEventRows(["TW.TWGB..BHZ"])
    expect(store.getState().rows.map((r) => r.nslc)).toEqual(["TW.TWGB..BHZ"])
    expect(store.getState().savedRows).toEqual(customRows)

    // Persisted workspace still holds customRows instead of the temporary event rows.
    expect(loadWorkspace(storage).rows).toEqual(customRows)

    // Going back to live restores customRows with their exact per-row view kinds.
    store.actions.goLive()
    expect(store.getState().rows).toEqual(customRows)
    expect(store.getState().savedRows).toBeNull()
    expect(store.getState().savedWindow).toBeNull()
  })

  it("exiting an event restores the exact pre-event spectrogram live span", () => {
    const storage = memoryStorage()
    const base = defaultWorkspace()
    const customRows = [
      { nslc: "TW.NACB..BHZ", kind: "spectrogram" as const },
      { nslc: "TW.YULB..BHZ", kind: "spectrogram" as const },
    ]
    const store = new WorkspaceStore(
      { ...base, rows: customRows, window: { kind: "live", span_s: 3600 } },
      storage
    )

    // Opening Event A fixes the window to a short 150s event scope.
    store.actions.enterEventWindow(
      { kind: "fixed", t0: NOW - 2000, t1: NOW - 1850 },
      { push: true, now: NOW }
    )
    store.actions.enterEventRows(["TW.TATO.00.BHZ", "TW.YHNB..BHZ"])
    expect(store.getState().window).toEqual({
      kind: "fixed",
      t0: NOW - 2000,
      t1: NOW - 1850,
    })
    expect(store.getState().savedWindow).toEqual({ kind: "live", span_s: 3600 })

    // Hopping to Event B and zooming further in still preserves the original 1h span.
    store.actions.enterEventWindow(
      { kind: "fixed", t0: NOW - 900, t1: NOW - 800 },
      { push: true, now: NOW }
    )
    store.actions.zoom(0.25, NOW)
    expect(store.getState().savedWindow).toEqual({ kind: "live", span_s: 3600 })

    // Returning to live restores the exact 1h live span and original spectrogram rows.
    store.actions.goLive()
    expect(store.getState().window).toEqual({ kind: "live", span_s: 3600 })
    expect(store.getState().rows).toEqual(customRows)
    expect(store.getState().savedWindow).toBeNull()
    expect(store.getState().savedRows).toBeNull()

    // Non-live restoreSavedRows also restores a pre-event fixed window verbatim.
    store.actions.setWindow({ kind: "fixed", t0: 1000, t1: 4600 })
    store.actions.enterEventWindow({ kind: "fixed", t0: 2000, t1: 2150 })
    store.actions.enterEventRows(["TW.TWGB..BHZ"])
    store.actions.restoreSavedRows()
    expect(store.getState().window).toEqual({
      kind: "fixed",
      t0: 1000,
      t1: 4600,
    })
    expect(store.getState().rows).toEqual(customRows)
  })

  it("open and confirm actions map to engine commands", () => {
    expect(
      commandFor({ kind: "remove_event", id: "e2", keep_picks: true })
    ).toEqual({ type: "remove_event", id: "e2", keep_picks: true })
    expect(
      commandFor({ kind: "remove_event", id: "e3", keep_picks: false })
    ).toEqual({ type: "remove_event", id: "e3", keep_picks: false })
    expect(commandFor({ kind: "clear_workspace" })).toEqual({
      type: "clear_workspace",
    })
    expect(commandFor({ kind: "new_event" })).toEqual({ type: "new_event" })
    expect(commandFor({ kind: "load_catalog_event", id: "us1" })).toEqual({
      type: "load_catalog_event",
      id: "us1",
    })
    expect(commandFor({ kind: "open_event", path: "/x/a.json" })).toEqual({
      type: "open_event",
      path: "/x/a.json",
    })
    expect(commandFor({ kind: "open_auto_event", id: "qn2026a" })).toEqual({
      type: "open_auto_event",
      id: "qn2026a",
    })
  })
})

describe("automatic events", () => {
  it("marks listed events seen and keeps the state when nothing changed", () => {
    const base = defaultWorkspace()
    expect(base.autoSeen).toEqual({})
    const seen = a.markAutoSeen(base, [
      { id: "a", revision: 2 },
      { id: "b", revision: 1 },
    ])
    expect(seen.autoSeen).toEqual({ a: 2, b: 1 })
    expect(a.markAutoSeen(seen, [{ id: "a", revision: 2 }])).toBe(seen)
  })

  it("persists what was seen", () => {
    const storage = memoryStorage()
    const store = new WorkspaceStore(loadWorkspace(storage), storage)
    store.actions.markAutoSeen([{ id: "a", revision: 3 }])
    expect(loadWorkspace(storage).autoSeen).toEqual({ a: 3 })
    const broken = loadWorkspace(
      memoryStorage({ [STORAGE_KEY]: JSON.stringify({ autoSeen: [1, 2] }) })
    )
    expect(broken.autoSeen).toEqual({})
  })
})

describe("persistence", () => {
  it("missing or broken storage gives defaults", () => {
    expect(loadWorkspace(null)).toEqual(defaultWorkspace())
    expect(
      loadWorkspace(memoryStorage({ [STORAGE_KEY]: "{not json" }))
    ).toEqual(defaultWorkspace())
    expect(loadWorkspace(memoryStorage({ [STORAGE_KEY]: "[1,2]" }))).toEqual(
      defaultWorkspace()
    )
    const throwing = {
      getItem(): string | null {
        throw new Error("blocked")
      },
      setItem() {
        throw new Error("blocked")
      },
    }
    expect(loadWorkspace(throwing)).toEqual(defaultWorkspace())
  })

  it("each broken field falls back on its own", () => {
    const stored = {
      rows: [{ nslc: "A.B..Z", kind: "spectra" }],
      liveSpan: "long",
      filter: { kind: "bandpass", low_hz: 5, high_hz: 1 },
      top: { tab: "map", collapsed: "yes", fraction: 0.6 },
      heli: { nslc: "bad", follow: false, line_s: 7, span_h: 24 },
      map: { base: "satellite", showLabels: false },
    }
    const state = loadWorkspace(
      memoryStorage({ [STORAGE_KEY]: JSON.stringify(stored) })
    )
    expect(state.rows).toEqual([{ nslc: "A.B..Z", kind: "spectra" }])
    expect(state.window).toEqual({ kind: "live", span_s: 600 })
    expect(state.filter).toEqual({ kind: "none" })
    expect(state.top).toEqual({ tab: "map", collapsed: false, fraction: 0.6 })
    expect(state.heli).toMatchObject({
      nslc: null,
      follow: false,
      line_s: 900,
      span_h: 24,
      end: null,
    })
    expect(state.map).toEqual({
      base: "standard",
      showCatalog: true,
      showLabels: false,
      showCircles: true,
    })
  })

  it("the store writes persisted fields and reads them back", () => {
    const storage = memoryStorage()
    const store = new WorkspaceStore(loadWorkspace(storage), storage)
    store.actions.setAllKind("spectrogram")
    store.actions.addRows(["X.Y..BHZ"])
    store.actions.setFilter({ kind: "highpass", low_hz: 2 })
    store.actions.setTop({ tab: "map", fraction: 0.3 })
    store.actions.setWindow({ kind: "live", span_s: 300 })
    store.actions.setWindow({ kind: "fixed", t0: 1, t1: 2 })
    store.actions.setHeli({ end: 123 })
    const back = loadWorkspace(storage)
    expect(back.rows.at(-1)).toEqual({ nslc: "X.Y..BHZ", kind: "spectrogram" })
    expect(back.rows.every((row) => row.kind === "spectrogram")).toBe(true)
    expect(back.filter).toEqual({ kind: "highpass", low_hz: 2 })
    expect(back.lastFilter).toEqual({ kind: "highpass", low_hz: 2 })
    expect(back.top).toEqual({ tab: "map", collapsed: false, fraction: 0.3 })
    // It opens on the default span; the engine's `display.startup_span_s`
    // replaces it once the view arrives (docs/STATE.md P12).
    expect(back.window).toEqual({ kind: "live", span_s: 600 })
    expect(back.heli.end).toBeNull()
    expect(back.selection).toEqual([])

    // Per-channel persisted views are preserved across reloads.
    const mixed = loadWorkspace(
      memoryStorage({
        [STORAGE_KEY]: JSON.stringify({
          rows: [
            { nslc: "A.B..Z", kind: "wave" },
            { nslc: "A.C..Z", kind: "spectrogram" },
            { nslc: "A.D..Z", kind: "spectrogram" },
          ],
        }),
      })
    )
    expect(mixed.rows.map((row) => row.kind)).toEqual([
      "wave",
      "spectrogram",
      "spectrogram",
    ])
  })

  it("persists the event list fold, never the selected pick", () => {
    const storage = memoryStorage()
    const store = new WorkspaceStore(loadWorkspace(storage), storage)
    store.actions.setEventPanel({ open: { events: false } })
    store.actions.setSelectedPick("p9")
    const back = loadWorkspace(storage)
    expect(back.eventPanel.open.events).toBe(false)
    expect(back.eventPanel.open.picks).toBe(true)
    expect(back.selectedPick).toBeNull()
    const broken = loadWorkspace(
      memoryStorage({
        [STORAGE_KEY]: JSON.stringify({
          eventPanel: { open: { events: "no" } },
        }),
      })
    )
    expect(broken.eventPanel.open.events).toBe(true)
  })

  it("persists left and right column tabs, and migrates legacy left.tab values", () => {
    const storage = memoryStorage()
    const store = new WorkspaceStore(loadWorkspace(storage), storage)
    store.actions.setLeft({ tab: "channels", collapsed: false })
    store.actions.setEventPanel({ tab: "event", collapsed: true })
    const back = loadWorkspace(storage)
    expect(back.left).toEqual({ tab: "channels", collapsed: false })
    expect(back.eventPanel.tab).toBe("event")
    expect(back.eventPanel.collapsed).toBe(true)

    const legacyEvents = loadWorkspace(
      memoryStorage({
        [STORAGE_KEY]: JSON.stringify({
          left: { tab: "events", collapsed: false },
          eventPanel: { tab: "bogus", collapsed: false },
        }),
      })
    )
    expect(legacyEvents.left).toEqual({ tab: "map", collapsed: false })
    expect(legacyEvents.eventPanel.tab).toBe("locate")
  })

  it("transient changes do not write", () => {
    const storage = memoryStorage()
    const store = new WorkspaceStore(loadWorkspace(storage), storage)
    store.actions.setCursor({ t: 1, nslc: null })
    store.actions.setSelectedPick("p1")
    store.actions.openModal({ kind: "settings" })
    store.actions.setActivePane("top")
    expect(storage.writes).toBe(0)
  })

  it("subscribers hear real changes only", () => {
    const store = new WorkspaceStore(defaultWorkspace())
    let calls = 0
    const stop = store.subscribe(() => {
      calls += 1
    })
    store.actions.setArmed(null)
    store.actions.setArmed("S")
    store.actions.setArmed("S")
    stop()
    store.actions.setArmed("P")
    expect(calls).toBe(1)
    expect(store.getState().armed).toBe("P")
  })
})

/** A `qn.workspace.v2` written before P12, with every `prefs` field. */
const OLD_PAYLOAD = {
  rows: [
    { nslc: "TW.NACB..BHZ", kind: "spectrogram" },
    { nslc: "TW.SSLB..BHZ", kind: "wave" },
  ],
  liveSpan: 300,
  filter: { kind: "bandpass", low_hz: 1, high_hz: 10 },
  lastFilter: { kind: "highpass", low_hz: 2 },
  top: { tab: "map", collapsed: false, fraction: 0.5 },
  left: { tab: "channels", collapsed: true },
  eventPanel: {
    tab: "event",
    collapsed: false,
    open: { events: true, picks: false, locate: true, magnitude: true },
  },
  heli: {
    nslc: "TW.NACB..BHZ",
    follow: false,
    line_s: 600,
    span_h: 6,
    filter: { kind: "none" },
    kind: "spectrogram",
  },
  map: {
    base: "terrain",
    showCatalog: true,
    showLabels: false,
    showCircles: true,
  },
  prefs: {
    method: "sta_lta",
    model: "tw_ps_h14",
    stationTerms: false,
    pickDisplay: "current",
    spectroPalette: "viridis",
    spectroDb: { mode: "manual", min: -20, max: 80 },
    channelSpectroDb: { "TW.NACB..BHZ": { mode: "manual", min: -10, max: 60 } },
    spectroWindowS: 2,
    channelSpectroWindowS: { "TW.NACB..BHZ": 10 },
    rowHeightPx: 120,
    startupSpanS: 1800,
    runInBackground: false,
    hardwareAcceleration: false,
  },
  autoSeen: { "auto-1": 2 },
}

describe("prefs the engine keeps (docs/STATE.md P12)", () => {
  it("the locate, display and per-channel fields are gone from the prefs and from what is written", () => {
    expect(defaultWorkspace().prefs).toEqual({
      runInBackground: true,
      hardwareAcceleration: true,
    })
    const storage = memoryStorage()
    const store = new WorkspaceStore(loadWorkspace(storage), storage)
    store.actions.setPrefs({ runInBackground: false })
    const written = JSON.parse(storage.data.get(STORAGE_KEY) ?? "{}") as {
      prefs: Record<string, unknown>
    }
    expect(written.prefs).toEqual({
      runInBackground: false,
      hardwareAcceleration: true,
    })
    expect(Object.keys(a)).not.toContain("setChannelSpectroDb")
    expect(Object.keys(a)).not.toContain("setChannelSpectroWindow")
  })

  it("an old payload still loads: every other field is read, the moved prefs are not", () => {
    const state = loadWorkspace(
      memoryStorage({ [STORAGE_KEY]: JSON.stringify(OLD_PAYLOAD) })
    )
    expect(state.rows).toEqual(OLD_PAYLOAD.rows)
    expect(state.filter).toEqual(OLD_PAYLOAD.filter)
    expect(state.lastFilter).toEqual(OLD_PAYLOAD.lastFilter)
    expect(state.top).toEqual(OLD_PAYLOAD.top)
    expect(state.left).toEqual(OLD_PAYLOAD.left)
    expect(state.eventPanel).toEqual(OLD_PAYLOAD.eventPanel)
    expect(state.heli).toEqual({ ...OLD_PAYLOAD.heli, end: null })
    expect(state.map).toEqual(OLD_PAYLOAD.map)
    expect(state.autoSeen).toEqual(OLD_PAYLOAD.autoSeen)
    expect(state.prefs).toEqual({
      runInBackground: false,
      hardwareAcceleration: false,
    })
    // The startup span is the engine's now: the default until it arrives.
    expect(state.window).toEqual({ kind: "live", span_s: 600 })
  })

  it("keeps the moved prefs in storage as they were, for the legacy import (decision C7)", () => {
    const storage = memoryStorage({
      [STORAGE_KEY]: JSON.stringify(OLD_PAYLOAD),
    })
    const moved = Object.fromEntries(
      LEGACY_PREF_KEYS.map((key) => [key, OLD_PAYLOAD.prefs[key]])
    )
    expect(readLegacyPrefs(storage)).toEqual(moved)
    const store = new WorkspaceStore(loadWorkspace(storage), storage)
    store.actions.setPrefs({ hardwareAcceleration: true })
    store.actions.setLeft({ collapsed: false })
    expect(storage.writes).toBe(2)
    const written = JSON.parse(storage.data.get(STORAGE_KEY) ?? "{}") as {
      prefs: Record<string, unknown>
      left: unknown
    }
    expect(written.left).toEqual({ tab: "channels", collapsed: false })
    expect(written.prefs).toEqual({
      ...moved,
      runInBackground: false,
      hardwareAcceleration: true,
    })
    expect(readLegacyPrefs(storage)).toEqual(moved)
    // Nothing stored, or storage that throws, has no legacy prefs.
    expect(readLegacyPrefs(memoryStorage())).toEqual({})
    expect(readLegacyPrefs(null)).toEqual({})
    expect(readLegacyPrefs(memoryStorage({ [STORAGE_KEY]: "{oops" }))).toEqual(
      {}
    )
  })
})
