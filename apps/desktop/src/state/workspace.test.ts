import { describe, expect, it } from "vitest"

import {
  actions as a,
  clampSideWidth,
  commandFor,
  defaultWorkspace,
  DEFAULT_LAST_FILTER,
  defaultLayout,
  HISTORY_MAX,
  layoutOf,
  LEFT_WIDTH,
  nslcKey,
  readLayout,
  RIGHT_WIDTH,
  settingsOpen,
  withLayout,
  stationOf,
  toNslc,
  windowEdges,
  WorkspaceStore,
  type WorkspaceState,
} from "./workspace.ts"

const NOW = 1_800_000_000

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
    expect(a.setLeft(state, { tab: "log" }).left).toEqual({
      tab: "log",
      collapsed: false,
    })
    const panel = a.setEventPanel(state, { open: { locate: false } })
    expect(panel.eventPanel.open).toEqual({
      summary: true,
      events: true,
      picks: true,
      locate: false,
      magnitude: true,
    })
    expect(a.setEventPanel(panel, { open: { locate: false } })).toBe(panel)
    expect(a.setHeli(state, { follow: false }).heli.follow).toBe(false)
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

  it("modals are one at a time: an open one is neither covered nor replaced", () => {
    const details = {
      kind: "channel_details",
      nslc: "TW.NACB..BHZ",
      t0: 10,
      t1: 70,
    } as const
    const settings = a.openModal(defaultWorkspace(), { kind: "settings" })
    expect(settings.modal).toEqual({ kind: "settings" })
    expect(a.openModal(settings, details)).toBe(settings)
    expect(a.openModal(settings, { kind: "shortcuts" })).toBe(settings)
    const closed = a.closeModal(settings)
    expect(closed.modal).toBeNull()

    const shown = a.openModal(closed, details)
    expect(shown.modal).toEqual(details)
    expect(a.openModal(shown, { kind: "settings" })).toBe(shown)
    expect(a.closeModal(shown).modal).toBeNull()
  })

  it("dropped response files are asked about now, or once the open modal closes", () => {
    const asked = a.askResponses(defaultWorkspace(), [
      "/r/a.xml",
      "/r/a.xml",
      "",
    ])
    expect(asked.modal).toEqual({
      kind: "response_import",
      paths: ["/r/a.xml"],
    })
    expect(asked.pendingResponses).toEqual([])
    expect(a.askResponses(defaultWorkspace(), [""]).modal).toBeNull()

    // A second drop while the dialog is open waits for it; a file it already
    // asks about is not asked about twice.
    const queued = a.askResponses(asked, ["/r/a.xml", "/r/b.xml"])
    expect(queued.modal).toBe(asked.modal)
    expect(queued.pendingResponses).toEqual(["/r/b.xml"])
    expect(a.askResponses(queued, ["/r/b.xml"])).toBe(queued)
    const next = a.closeModal(queued)
    expect(next.modal).toEqual({ kind: "response_import", paths: ["/r/b.xml"] })
    expect(next.pendingResponses).toEqual([])
    expect(a.closeModal(next).modal).toBeNull()

    // Another modal keeps its slot until it closes.
    const details = a.openModal(defaultWorkspace(), {
      kind: "channel_details",
      nslc: "TW.NACB..BHZ",
      t0: 10,
      t1: 70,
    })
    const waiting = a.askResponses(details, ["/r/c.xml"])
    expect(waiting.modal).toBe(details.modal)
    expect(a.closeModal(waiting).modal).toEqual({
      kind: "response_import",
      paths: ["/r/c.xml"],
    })
  })

  it("Settings owns drops while it is open, on any tab", () => {
    const state = defaultWorkspace()
    expect(settingsOpen(state)).toBe(false)
    expect(settingsOpen(a.openModal(state, { kind: "settings" }))).toBe(true)
    expect(
      settingsOpen(a.openModal(state, { kind: "settings", tab: "responses" }))
    ).toBe(true)
    expect(settingsOpen(a.openModal(state, { kind: "shortcuts" }))).toBe(true)
    expect(settingsOpen(a.askResponses(state, ["/r/a.xml"]))).toBe(false)
  })

  it("the side column widths are clamped to whole pixels within their limits", () => {
    const state = defaultWorkspace()
    expect([state.leftWidthPx, state.rightWidthPx]).toEqual([
      LEFT_WIDTH.defaultPx,
      RIGHT_WIDTH.defaultPx,
    ])
    expect(a.setLeftWidth(state, 320)).toBe(state)
    expect(a.setRightWidth(state, 340)).toBe(state)
    expect(a.setLeftWidth(state, 455.4).leftWidthPx).toBe(455)
    expect(a.setLeftWidth(state, 10).leftWidthPx).toBe(LEFT_WIDTH.minPx)
    expect(a.setLeftWidth(state, 9999).leftWidthPx).toBe(LEFT_WIDTH.maxPx)
    expect(a.setLeftWidth(state, Number.NaN).leftWidthPx).toBe(320)
    expect(a.setRightWidth(state, 612).rightWidthPx).toBe(612)
    expect(a.setRightWidth(state, 0).rightWidthPx).toBe(RIGHT_WIDTH.minPx)
    expect(a.setRightWidth(state, 721).rightWidthPx).toBe(RIGHT_WIDTH.maxPx)
    expect(a.setRightWidth(state, 612).leftWidthPx).toBe(320)
    expect(clampSideWidth(300.5, LEFT_WIDTH)).toBe(301)
  })

  it("showOnMap switches and expands the map tab", () => {
    const collapsed = a.setLeft(defaultWorkspace(), {
      tab: "channels",
      collapsed: true,
    })
    const map = a.showOnMap(collapsed, { lat: 24, lon: 121 })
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

  it("showAutoPickLayout shows 地圖 and 4 定位, keeping the other folds", () => {
    const base = defaultWorkspace()
    const folded = a.setEventPanel(
      a.setLeft(base, { tab: "data", collapsed: true }),
      {
        collapsed: true,
        open: { summary: false, picks: true, locate: false, events: true },
      }
    )
    const shown = a.showAutoPickLayout(folded)
    expect(shown.left).toEqual({ tab: "map", collapsed: false })
    expect(shown.eventPanel).toEqual({
      ...folded.eventPanel,
      collapsed: false,
      open: {
        summary: false,
        picks: true,
        locate: true,
        magnitude: true,
        events: true,
      },
    })
    expect(shown.inspectorReveal).toEqual({ section: "locate", seq: 1 })
    // Nothing else moves: rows, window, map camera, widths.
    expect(shown.rows).toBe(folded.rows)
    expect(shown.window).toBe(folded.window)
    expect(shown.mapFocus).toBeNull()
    expect(shown.rightWidthPx).toBe(folded.rightWidthPx)
    // Again: a new request; the layout is already there.
    const again = a.showAutoPickLayout(shown)
    expect(again.left).toBe(shown.left)
    expect(again.eventPanel).toBe(shown.eventPanel)
    expect(again.inspectorReveal).toEqual({ section: "locate", seq: 2 })
  })

  it("revealSection asks once; clearReveal ends only the request it names", () => {
    expect(defaultWorkspace().inspectorReveal).toBeNull()
    const base = a.setEventPanel(defaultWorkspace(), {
      collapsed: true,
      open: { magnitude: false, picks: false },
    })
    const asked = a.revealSection(base, "magnitude")
    expect(asked.eventPanel.collapsed).toBe(false)
    expect(asked.eventPanel.open).toEqual({
      ...base.eventPanel.open,
      magnitude: true,
    })
    expect(asked.left).toBe(base.left)
    expect(asked.inspectorReveal).toEqual({ section: "magnitude", seq: 1 })
    const next = a.revealSection(asked, "locate")
    expect(next.inspectorReveal).toEqual({ section: "locate", seq: 2 })
    // A stale clear leaves the newer request.
    expect(a.clearReveal(next, 1)).toBe(next)
    expect(a.clearReveal(next, 2).inspectorReveal).toBeNull()
    expect(a.clearReveal(base, 1)).toBe(base)
  })

  it("saves user channels on event open, keeps them across event hops, and restores on exit", () => {
    const base = defaultWorkspace()
    const customRows = [
      { nslc: "TW.NACB..BHZ", kind: "wave" as const },
      { nslc: "TW.YULB..BHZ", kind: "spectrogram" as const },
    ]
    const store = new WorkspaceStore({ ...base, rows: customRows })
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

    // The persisted layout still holds customRows instead of the temporary event rows.
    expect(layoutOf(store.getState(), 600).rows).toEqual(customRows)

    // Going back to live restores customRows with their exact per-row view kinds.
    store.actions.goLive()
    expect(store.getState().rows).toEqual(customRows)
    expect(store.getState().savedRows).toBeNull()
    expect(store.getState().savedWindow).toBeNull()
  })

  it("exiting an event restores the exact pre-event spectrogram live span", () => {
    const base = defaultWorkspace()
    const customRows = [
      { nslc: "TW.NACB..BHZ", kind: "spectrogram" as const },
      { nslc: "TW.YULB..BHZ", kind: "spectrogram" as const },
    ]
    const store = new WorkspaceStore({
      ...base,
      rows: customRows,
      window: { kind: "live", span_s: 3600 },
    })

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

  it("what was seen is part of the layout", () => {
    const store = new WorkspaceStore(defaultWorkspace())
    store.actions.markAutoSeen([{ id: "a", revision: 3 }])
    const layout = layoutOf(store.getState(), 600)
    expect(layout.autoSeen).toEqual({ a: 3 })
    expect(readLayout(layout).autoSeen).toEqual({ a: 3 })
    expect(readLayout({ autoSeen: [1, 2] }).autoSeen).toEqual({})
  })
})

describe("the map legend", () => {
  it("starts collapsed in both map modes and keeps the user's toggle with the layout", () => {
    const base = defaultWorkspace()
    expect(base.mapLegend).toEqual({ locate: false, intensity: false })
    const store = new WorkspaceStore(base)
    store.actions.setMapLegend({ locate: true })
    expect(store.getState().mapLegend).toEqual({
      locate: true,
      intensity: false,
    })
    const layout = layoutOf(store.getState(), 600)
    expect(layout.mapLegend).toEqual({ locate: true, intensity: false })
    expect(readLayout(layout).mapLegend).toEqual({
      locate: true,
      intensity: false,
    })
    expect(withLayout(defaultWorkspace(), layout).mapLegend).toEqual({
      locate: true,
      intensity: false,
    })
    // The same value again changes nothing.
    const state = store.getState()
    expect(a.setMapLegend(state, { locate: true })).toBe(state)
  })

  it("reads each mode's flag on its own, falling back to collapsed", () => {
    expect(readLayout({}).mapLegend).toEqual({
      locate: false,
      intensity: false,
    })
    expect(
      readLayout({ mapLegend: { locate: "no", intensity: true } }).mapLegend
    ).toEqual({ locate: false, intensity: true })
    expect(readLayout({ mapLegend: 3 }).mapLegend).toEqual({
      locate: false,
      intensity: false,
    })
  })
})

describe("the layout the workspace section keeps (docs/STATE.md P18)", () => {
  it("the dead top slice, the map and the shell prefs are gone from the state", () => {
    const state = defaultWorkspace()
    expect(Object.keys(state)).not.toContain("top")
    expect(Object.keys(state)).not.toContain("map")
    expect(Object.keys(state)).not.toContain("prefs")
    expect(Object.keys(a)).not.toContain("setTop")
    expect(Object.keys(a)).not.toContain("setMap")
    expect(Object.keys(a)).not.toContain("setPrefs")
  })

  it("a missing or broken layout gives the defaults", () => {
    const base = defaultLayout()
    expect(readLayout(null)).toEqual(base)
    expect(readLayout([1, 2])).toEqual(base)
    expect(readLayout("{not json")).toEqual(base)
    expect(layoutOf(defaultWorkspace(), 600)).toEqual(base)
  })

  it("each broken field falls back on its own", () => {
    const layout = readLayout({
      rows: [{ nslc: "A.B..Z", kind: "spectra" }],
      liveSpan: "long",
      filter: { kind: "bandpass", low_hz: 5, high_hz: 1 },
      top: { tab: "map", collapsed: "yes", fraction: 0.6 },
      heli: { nslc: "bad", follow: false, line_s: 7, span_h: 24 },
      eventPanel: { open: { events: "no", summary: 0, picks: false } },
      leftWidthPx: 239,
      rightWidthPx: "wide",
    })
    expect(layout.rows).toEqual([{ nslc: "A.B..Z", kind: "spectra" }])
    expect(layout.liveSpan).toBe(600)
    expect(layout.filter).toEqual({ kind: "none" })
    expect(layout.heli).toEqual({
      nslc: null,
      follow: false,
      line_s: 900,
      span_h: 24,
      filter: { kind: "none" },
      kind: "wave",
    })
    expect(layout.eventPanel.open.events).toBe(true)
    expect(layout.eventPanel.open.summary).toBe(true)
    expect(layout.eventPanel.open.picks).toBe(false)
    expect(layout.leftWidthPx).toBe(320)
    expect(layout.rightWidthPx).toBe(340)
    expect(Object.keys(layout)).not.toContain("top")
  })

  it("a side column width reads back only as a whole pixel count within its limits", () => {
    const widths = (leftWidthPx: unknown, rightWidthPx: unknown) => {
      const layout = readLayout({ leftWidthPx, rightWidthPx })
      return [layout.leftWidthPx, layout.rightWidthPx]
    }
    expect(widths(240, 720)).toEqual([240, 720])
    expect(widths(680, 280)).toEqual([680, 280])
    expect(widths(455, 612)).toEqual([455, 612])
    expect(widths(681, 279)).toEqual([320, 340])
    expect(widths(455.5, null)).toEqual([320, 340])
    expect(widths("455", undefined)).toEqual([320, 340])
  })

  it("an unknown left.tab falls back, and per-row views are kept", () => {
    const layout = readLayout({
      left: { tab: "events", collapsed: false },
      eventPanel: { tab: "bogus", collapsed: false },
      rows: [
        { nslc: "A.B..Z", kind: "wave" },
        { nslc: "A.C..Z", kind: "spectrogram" },
        { nslc: "A.D..Z", kind: "spectrogram" },
      ],
    })
    expect(layout.left).toEqual({ tab: "map", collapsed: false })
    expect(layout.eventPanel.tab).toBe("locate")
    expect(layout.rows.map((row) => row.kind)).toEqual([
      "wave",
      "spectrogram",
      "spectrogram",
    ])
  })

  it("the layout of a state reads back into the same state, never the transient parts", () => {
    const store = new WorkspaceStore(defaultWorkspace())
    store.actions.setAllKind("spectrogram")
    store.actions.addRows(["X.Y..BHZ"])
    store.actions.setFilter({ kind: "highpass", low_hz: 2 })
    store.actions.setEventPanel({ tab: "event", open: { events: false } })
    store.actions.setLeft({ tab: "channels" })
    store.actions.setLeftWidth(455)
    store.actions.setRightWidth(612)
    store.actions.setHeli({ end: 123, line_s: 600 })
    store.actions.setSelectedPick("p9")
    store.actions.select("X.Y..BHZ", "only")
    const layout = layoutOf(store.getState(), 300)
    expect(layout.liveSpan).toBe(300)
    expect(layout.heli).not.toHaveProperty("end")
    expect(readLayout(JSON.parse(JSON.stringify(layout)))).toEqual(layout)

    const back = withLayout(defaultWorkspace(), layout)
    expect(back.rows.at(-1)).toEqual({ nslc: "X.Y..BHZ", kind: "spectrogram" })
    expect(back.rows.every((row) => row.kind === "spectrogram")).toBe(true)
    expect(back.filter).toEqual({ kind: "highpass", low_hz: 2 })
    expect(back.lastFilter).toEqual({ kind: "highpass", low_hz: 2 })
    expect(back.eventPanel.open.events).toBe(false)
    expect(back.left).toEqual({ tab: "channels", collapsed: false })
    expect([back.leftWidthPx, back.rightWidthPx]).toEqual([455, 612])
    expect(back.heli).toMatchObject({ line_s: 600, end: null })
    expect(back.window).toEqual({ kind: "live", span_s: 600 })
    expect(back.selectedPick).toBeNull()
    expect(back.selection).toEqual([])
  })

  it("withLayout replaces only the slices it is given, and drops a selection of rows that are gone", () => {
    const state = a.select(withRows("A.B..Z", "A.C..Z"), "A.C..Z", "only")
    const layout = {
      ...defaultLayout(),
      rows: [{ nslc: "A.B..Z", kind: "wave" as const }],
    }
    const left = withLayout(state, layout, ["left"])
    expect(left.rows).toBe(state.rows)
    const wide = withLayout(
      state,
      { ...layout, leftWidthPx: 500, rightWidthPx: 600 },
      ["leftWidthPx"]
    )
    expect([wide.leftWidthPx, wide.rightWidthPx]).toEqual([500, 340])
    expect(left.selection).toEqual(["A.C..Z"])
    const rows = withLayout(state, layout, ["rows"])
    expect(rows.rows).toEqual(layout.rows)
    expect(rows.selection).toEqual([])
    expect(rows.anchor).toBeNull()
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
