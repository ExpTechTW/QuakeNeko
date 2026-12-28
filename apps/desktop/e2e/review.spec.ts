import { expect, test, type Page } from "@playwright/test"

import type {
  AutoEventItem,
  ConfigCommand,
  ManualWindowOptions,
  MockEngine,
  ReviewRef,
  Station,
} from "../src/engine/client.ts"
import { seedStore, storedSettings } from "./helpers-prefs.ts"
import {
  blockExternal,
  commands,
  FIXTURE_NOW,
  openShell,
  origin,
  pick,
  pushCatalog,
  pushEvent,
  pushNotice,
  pushSaved,
  pushStations,
  showEventGroup,
  TAIPEI,
} from "./helpers-shell.ts"
import {
  BHZ,
  buildFrame,
  eventItem,
  openWave,
  plotBox,
  pushFrame,
  rowMidY,
  sent,
  xAt,
} from "./helpers-wave.ts"

// The review hand-off (docs/DESIGN.md, "Review hand-off"; src/state/review.ts):
// the live window hands an event to the review desk (the manual window) in one
// action, `open_manual_window{event}`; the desk loads the event's data
// scope, origin − 30 s to + 150 s on the stations of its picks, through the
// History query's fetch. The shell decides between focusing an open desk and
// opening one (src-tauri/src/review.rs, Rust tests): here the mock records
// the call, and a desk gets the reference from its init params or a
// `review` notice. The event's own picks and origin open once the scope
// fetch has landed (`loadReview`): an automatic event by id, which a manual
// engine reads from the live engine's file (qn-engine tests), a saved one
// by file. The history query then shows the scope, its range and the
// event's stations, until the user changes it; a catalogue earthquake is
// kept as the desk's reference for the distance sort and the role chip. The
// mock records the command; the test plays the engine's history notices.

/** An automatic event's origin time, well before the fixture's clock. */
const T = FIXTURE_NOW - 1800
const ES = "earthscope-tw-fdsn"

const AUTO: ReviewRef = {
  kind: "auto",
  id: "qn-a",
  time: T,
  stations: ["TW.NACB", "TW.SSLB"],
}

const PICKS = [
  pick("TW.NACB..BHZ", "P", T + 5),
  pick("TW.NACB..BHZ", "S", T + 9),
  pick("TW.SSLB..BHZ", "P", T + 7),
]

const manualWindows = (page: Page) =>
  page.evaluate(
    () =>
      (window.__QN_ENGINE as MockEngine)
        .manualWindows as (ManualWindowOptions | null)[]
  )

const historyFetches = (page: Page) =>
  page.evaluate(() => (window.__QN_ENGINE as MockEngine).historyFetches)

/** The engine reports the history fetch over `t0`–`t1` in `state`. */
const historyState = (
  page: Page,
  state: "loading" | "ready",
  t0: number,
  t1: number
) =>
  pushNotice(page, {
    type: "history",
    history: { state, t0, t1, channels: [], traces: 0, error: null },
  })

/** The engine reports the fetch over `t0`–`t1` started, then landed. */
async function fetchLands(page: Page, t0: number, t1: number) {
  await historyState(page, "loading", t0, t1)
  await historyState(page, "ready", t0, t1)
}

/** Every `set{stations}` patch the page sent, in order. */
const stationSets = (page: Page) =>
  page.evaluate(() =>
    (window.__QN_ENGINE as MockEngine).configCommands.flatMap(
      (cmd: ConfigCommand) =>
        cmd.type === "set" && cmd.section === "stations" ? [cmd.patch] : []
    )
  )

/**
 * A review desk (`?mode=manual`) opened by `open_manual_window`: its init
 * params (`window.__QN_WINDOW_PARAMS__`) carry `event` when one was handed.
 */
async function openDesk(
  page: Page,
  event: ReviewRef | null,
  selection: string[] = []
) {
  await blockExternal(page)
  await seedStore(page, {
    config: [
      {
        type: "set",
        section: "stations",
        patch: { history_selection: selection, picker_mode: "list" },
      },
    ],
  })
  await page.addInitScript((value) => {
    ;(
      window as unknown as { __QN_WINDOW_PARAMS__: unknown }
    ).__QN_WINDOW_PARAMS__ = {
      mode: "manual",
      tab: value ? "history" : null,
      t0: null,
      t1: null,
      event: value,
    }
  }, event)
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto("/harness.html?mode=manual&theme=dark&locale=en")
  await expect(page.locator("[data-history-fetch]")).toBeVisible({
    timeout: 15_000,
  })
}

test("the live window hands the open event to the review desk in one action", async ({
  page,
}) => {
  await openShell(page)
  await pushEvent(page, {
    auto_id: "qn-a",
    origin: origin({ time: T }),
    picks: PICKS,
  })
  // The live 事件 column's summary card: 審閱 ⏎.
  await page.locator("[data-event-summary] [data-reanalyze-manual]").click()
  await expect
    .poll(() => manualWindows(page))
    .toEqual([{ tab: "history", event: AUTO }])

  // The card's ⋯ menu's re-analyse item is the same action.
  await page.locator("[data-event-summary] [data-event-menu]").click()
  await page.locator("[data-event-menu-popup] [data-menu=open-manual]").click()
  await expect
    .poll(() => manualWindows(page))
    .toEqual([
      { tab: "history", event: AUTO },
      { tab: "history", event: AUTO },
    ])

  // A catalogue earthquake goes by its catalogue id and time; its stations
  // are not known from picks.
  await pushEvent(page, {
    reference: {
      catalog_id: "us7000abcd",
      time: T - 60,
      lat: 23.5,
      lon: 121.4,
      depth_km: 12,
      magnitude: 4.2,
      mag_type: "mb",
      place: "Hualien, Taiwan",
    },
  })
  await page.locator("[data-event-summary] [data-reanalyze-manual]").click()
  await expect
    .poll(async () => (await manualWindows(page)).at(-1))
    .toEqual({
      tab: "history",
      event: { kind: "catalog", id: "us7000abcd", time: T - 60, stations: [] },
    })

  // The top bar's button stays a plain open.
  await page.locator("header [data-open-manual-window]").click()
  await expect.poll(async () => (await manualWindows(page)).at(-1)).toBeNull()
  expect(await manualWindows(page)).toHaveLength(4)
})

/** The monitor's row for an automatic event at `time`. */
function autoRow(id: string, time: number): AutoEventItem {
  return {
    id,
    status: "open",
    revision: 3,
    created_at: time + 20,
    updated_at: time + 40,
    origin: {
      time,
      lat: 23.85,
      lon: 121.6,
      depth_km: 12,
      rms: 0.2,
      quality: "B",
    },
    magnitude: { value: 3.4, type: "ML" },
    picks: 14,
    stations: 8,
    place: "花蓮縣秀林鄉",
    path: `/mock/QuakeNeko/events/auto/${id}.xml`,
  }
}

test("the live summary card shows the open event and its 審閱 hands it over", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  await pushNotice(page, {
    type: "auto_events",
    items: [autoRow("qn-a", T), autoRow("qn-b", T - 600)],
  })
  await pushEvent(page, {
    auto_id: "qn-a",
    origin: origin({ time: T }),
    picks: PICKS,
  })
  // What the monitor's row says: magnitude, status, time, place, depth,
  // quality and picks.
  const card = page.locator("[data-event-panel] [data-event-summary]")
  await expect(card).toHaveAttribute("data-source", "auto")
  await expect(card.locator("[data-summary-magnitude]")).toHaveText("ML 3.4")
  await expect(card.locator("[data-summary-status=open]")).toHaveText(
    "更新中 r3"
  )
  await expect(card.locator("[data-summary-where]")).toContainText(
    "花蓮縣秀林鄉"
  )
  await expect(card.locator("[data-summary-facts]")).toHaveText(
    "12.0 km·B·14/8"
  )
  const review = card.locator("[data-reanalyze-manual]")
  await expect(review).toHaveText("審閱⏎")
  await review.click()
  await expect
    .poll(() => manualWindows(page))
    .toEqual([{ tab: "history", event: AUTO }])
  // Nothing was loaded or opened in the live engine.
  expect(
    (await commands(page)).filter((cmd) => cmd.type !== "list_saved_events")
  ).toEqual([])
})

test("Enter on the open event's row reviews it; on another row it opens that one", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  await pushNotice(page, {
    type: "auto_events",
    items: [autoRow("qn-a", T), autoRow("qn-b", T - 600)],
  })
  await pushEvent(page, {
    auto_id: "qn-a",
    origin: origin({ time: T }),
    picks: PICKS,
  })
  const opened = page.locator("[data-auto=qn-a]")
  await expect(opened).toHaveAttribute("data-opened", "true")
  await opened.focus()
  await page.keyboard.press("Enter")
  await expect
    .poll(() => manualWindows(page))
    .toEqual([{ tab: "history", event: AUTO }])
  // Enter reviewed it instead of opening it again.
  const opens = async () =>
    (await commands(page)).filter((cmd) => cmd.type === "open_auto_event")
  expect(await opens()).toEqual([])

  // Another row: Enter opens it, as a click does, and hands over nothing.
  await page.locator("[data-auto=qn-b]").focus()
  await page.keyboard.press("Enter")
  await expect.poll(opens).toEqual([{ type: "open_auto_event", id: "qn-b" }])
  expect(await manualWindows(page)).toHaveLength(1)

  // A catalogue row and a saved row: Enter on the open one reviews it.
  await pushCatalog(page, {
    state: "ready",
    items: [
      {
        id: "us7000abcd",
        time: T - 60,
        lat: 23.5,
        lon: 121.4,
        depth_km: 12,
        magnitude: 4.2,
        mag_type: "mb",
        place: "Hualien, Taiwan",
      },
    ],
    fetched_at: T,
    message: null,
  })
  await pushEvent(page, {
    reference: {
      catalog_id: "us7000abcd",
      time: T - 60,
      lat: 23.5,
      lon: 121.4,
      depth_km: 12,
      magnitude: 4.2,
      mag_type: "mb",
      place: "Hualien, Taiwan",
    },
  })
  await showEventGroup(page, "catalog")
  const quake = page.locator("[data-catalog=us7000abcd]")
  await expect(quake).toHaveAttribute("data-loaded", "true")
  await quake.focus()
  await page.keyboard.press("Enter")
  await expect
    .poll(async () => (await manualWindows(page)).at(-1))
    .toEqual({
      tab: "history",
      event: { kind: "catalog", id: "us7000abcd", time: T - 60, stations: [] },
    })

  const name = "20240229T000001Z_early.json"
  await pushSaved(page, "/mock/QuakeNeko/events", [
    {
      path: name,
      name: "Hualien, Taiwan",
      time: T + 1,
      magnitude: 4.6,
      mag_type: "ML",
      n_picks: 3,
      located: true,
    },
  ])
  await pushEvent(page, {
    path: name,
    origin: origin({ time: T }),
    picks: PICKS,
  })
  await showEventGroup(page, "saved")
  const file = page.locator(`[data-saved='${name}']`)
  await expect(file).toHaveAttribute("data-current", "true")
  await file.focus()
  await page.keyboard.press("Enter")
  await expect
    .poll(async () => (await manualWindows(page)).at(-1))
    .toEqual({
      tab: "history",
      event: {
        kind: "saved",
        id: name,
        time: T,
        stations: ["TW.NACB", "TW.SSLB"],
      },
    })
  expect(await manualWindows(page)).toHaveLength(3)
  // No row Enter loaded or opened anything else.
  expect(
    (await commands(page)).filter(
      (cmd) => cmd.type === "load_catalog_event" || cmd.type === "open_event"
    )
  ).toEqual([])
})

test("a review desk given an event fetches its scope at once on the stations of its picks", async ({
  page,
}) => {
  await openDesk(page, AUTO, [`${ES}|TW.YULB`])
  await expect
    .poll(() => historyFetches(page))
    .toEqual([
      {
        t0: T - 30,
        t1: T + 150,
        targets: [{ source_id: ES, channels: ["TW.NACB.*.*", "TW.SSLB.*.*"] }],
      },
    ])
  // The event's stations are a one-off target list: the stored selection,
  // shared by every manual window, is not written. The query shows the
  // scope's stations, the event's two, not the user's own one.
  expect(await stationSets(page)).toEqual([])
  expect((await storedSettings(page)).stations.history_selection).toEqual([
    `${ES}|TW.YULB`,
  ])
  await expect(page.locator("[data-history-stations-trigger]")).toHaveText(
    "Stations · 2"
  )
  // No progress until the engine reports one: the button only says Fetch.
  await expect(page.locator("[data-history-fetch]")).toHaveText("Fetch")
  await expect(page.locator("[data-history-stations-popover]")).toHaveCount(0)
  // The automatic event's picks and origin wait for the data: opened before
  // the fetch lands, they would be cleared with the workspace.
  expect(await commands(page)).toEqual([])
  await historyState(page, "loading", T - 30, T + 150)
  expect(await commands(page)).toEqual([])
  await historyState(page, "ready", T - 30, T + 150)
  await expect
    .poll(() => commands(page))
    .toEqual([{ type: "open_auto_event", id: "qn-a" }])
})

test("an event handed to an open review desk loads its scope, and a saved one opens", async ({
  page,
}) => {
  await openDesk(page, null)
  // On 檔案, the hand-off shows 歷史查詢 again.
  await page.locator("[data-manual-source=file]").click()
  await pushNotice(page, { type: "review", event: AUTO })
  await expect(page.locator("[data-manual-source=history]")).toHaveAttribute(
    "aria-selected",
    "true"
  )
  await expect
    .poll(() => historyFetches(page))
    .toEqual([
      {
        t0: T - 30,
        t1: T + 150,
        targets: [{ source_id: ES, channels: ["TW.NACB.*.*", "TW.SSLB.*.*"] }],
      },
    ])
  // Its picks and origin open on the data once it landed.
  await fetchLands(page, T - 30, T + 150)
  const auto = { type: "open_auto_event", id: "qn-a" }
  await expect.poll(() => commands(page)).toEqual([auto])

  // A saved event loads its scope, then opens through the saved-event path.
  const saved: ReviewRef = {
    kind: "saved",
    id: "20240229T000001Z_early.json",
    time: T + 600,
    stations: ["TW.HUAL"],
  }
  await pushNotice(page, { type: "review", event: saved })
  await expect
    .poll(async () => (await historyFetches(page)).at(-1))
    .toEqual({
      t0: T + 570,
      t1: T + 750,
      targets: [{ source_id: ES, channels: ["TW.HUAL.*.*"] }],
    })
  expect(await historyFetches(page)).toHaveLength(2)
  expect(await commands(page)).toEqual([auto])
  await fetchLands(page, T + 570, T + 750)
  await expect
    .poll(() => commands(page))
    .toEqual([auto, { type: "open_event", path: saved.id }])
  // Neither hand-off touched the stored selection.
  expect(await stationSets(page)).toEqual([])
  expect((await storedSettings(page)).stations.history_selection).toEqual([])

  // Switching sources again loads nothing twice.
  await page.locator("[data-manual-source=file]").click()
  await page.locator("[data-manual-source=history]").click()
  await expect(page.locator("[data-history-fetch]")).toBeVisible()
  expect(await historyFetches(page)).toHaveLength(2)
  expect(await commands(page)).toHaveLength(2)
})

test("a hand-off replaced before its data lands opens only the new event", async ({
  page,
}) => {
  await openDesk(page, AUTO)
  await expect.poll(async () => (await historyFetches(page)).length).toBe(1)
  // Another automatic event comes before the first one's data has.
  const next: ReviewRef = {
    kind: "auto",
    id: "qn-b",
    time: T + 300,
    stations: ["TW.HUAL"],
  }
  await pushNotice(page, { type: "review", event: next })
  await expect.poll(async () => (await historyFetches(page)).length).toBe(2)
  // The engine starts the first fetch, then the second, which supersedes
  // it: the first never lands, and its event does not open.
  await historyState(page, "loading", T - 30, T + 150)
  await fetchLands(page, T + 270, T + 450)
  await expect
    .poll(() => commands(page))
    .toEqual([{ type: "open_auto_event", id: "qn-b" }])
})

const CATALOG: ReviewRef = {
  kind: "catalog",
  id: "us7000abcd",
  time: T,
  stations: [],
}

test("a catalogue event without picks fetches its scope on the selection", async ({
  page,
}) => {
  await openDesk(page, CATALOG, [`${ES}|TW.YULB`])
  await expect
    .poll(() => historyFetches(page))
    .toEqual([
      {
        t0: T - 30,
        t1: T + 150,
        targets: [{ source_id: ES, channels: ["TW.YULB.*.*"] }],
      },
    ])
  // The selection stays as a catalogue row leaves it.
  expect(await stationSets(page)).toEqual([])
  expect((await storedSettings(page)).stations.history_selection).toEqual([
    `${ES}|TW.YULB`,
  ])
  // A catalogue earthquake has no picks to open: its data is the review.
  // Notices reach the page's listeners before pushNotice returns.
  await fetchLands(page, T - 30, T + 150)
  expect(await commands(page)).toEqual([])
})

test("a catalogue event without picks and no station chosen opens the station picker", async ({
  page,
}) => {
  await openDesk(page, CATALOG, [])
  // As a catalogue row in the manual window does: the time is set, the
  // picker asks for stations, and nothing is fetched yet.
  await expect(page.locator("[data-history-stations-popover]")).toBeVisible()
  expect(await historyFetches(page)).toEqual([])
})

/** `HH:MM:SS` of an epoch in Taipei, the harness's display zone. */
function taipeiClock(epoch: number): string {
  return new Date(Math.round(epoch + 8 * 3600) * 1000)
    .toISOString()
    .slice(11, 19)
}

/** One BHZ channel per station, as a landed fetch lists them. */
const channelsOf = (...stations: string[]) =>
  stations.map((sta) => ({ net: "TW", sta, loc: "", cha: "BHZ" }))

test("the scope chip names the handed-off event and shows only the engine's real progress", async ({
  page,
}) => {
  await openDesk(page, AUTO, [`${ES}|TW.YULB`])
  const chip = page.locator("header [data-scope-chip]")
  const label = chip.locator("[data-scope-label]")
  const status = chip.locator("[data-scope-status]")
  const bar = chip.locator("[data-scope-progress]")
  const track = chip.locator("[data-scope-track]")
  const range = `${taipeiClock(T - 30)}–${taipeiClock(T + 150)}`
  // The event's own stations, not the stored selection.
  await expect(chip).toHaveAttribute("data-scope-kind", "auto")
  await expect(label).toHaveText(`Auto event qn-a · 2 stations · ${range}`)
  // Asked for, not reported by the engine yet: no status, no bar.
  await expect(chip).toHaveAttribute("data-scope-state", "requested")
  await expect(status).toHaveCount(0)
  await expect(bar).toHaveCount(0)
  await expect(track).toHaveCount(0)

  // Loading without a total: it says so, without a number or a fill; the
  // shared bar's track only pulses.
  await historyState(page, "loading", T - 30, T + 150)
  await expect(chip).toHaveAttribute("data-scope-state", "loading")
  await expect(status).toHaveText("Fetching…")
  await expect(bar).toHaveCount(0)
  await expect(track.locator("[data-progress-indeterminate]")).toHaveCount(1)
  // With the engine's count: the progress label pattern, and a bar that long.
  await pushNotice(page, {
    type: "history",
    history: {
      state: "loading",
      t0: T - 30,
      t1: T + 150,
      channels: [],
      traces: 0,
      error: null,
      progress: {
        stage: "waveforms",
        done: 3,
        total: 8,
        elapsed_s: 2,
        eta_s: 4,
      },
    },
  })
  await expect(status).toHaveText("Fetching 3 / 8 · 38%")
  await expect(bar).toHaveAttribute("data-scope-progress", "38")
  await expect(track.locator("[data-progress-indeterminate]")).toHaveCount(0)

  // Landed: the stations that loaded, and nothing more to report.
  await pushNotice(page, {
    type: "history",
    history: {
      state: "ready",
      t0: T - 30,
      t1: T + 150,
      channels: channelsOf("NACB"),
      traces: 1,
      error: null,
    },
  })
  await expect(chip).toHaveAttribute("data-scope-state", "ready")
  await expect(label).toHaveText(`Auto event qn-a · 1 stations · ${range}`)
  await expect(status).toHaveCount(0)
  await expect(bar).toHaveCount(0)

  // A click shows 資料, where the data changes.
  const dataTab = page.locator("[data-left-panel] [data-tab=data]")
  await page.locator("[data-left-panel] [data-tab=channels]").click()
  await expect(dataTab).toHaveAttribute("aria-selected", "false")
  await chip.click()
  await expect(dataTab).toHaveAttribute("aria-selected", "true")
  await expect(page.locator("[data-history-fetch]")).toBeVisible()
})

test("a saved or catalogue hand-off and a query of the user's own name their data", async ({
  page,
}) => {
  await openDesk(page, null, [`${ES}|TW.YULB`])
  const chip = page.locator("header [data-scope-chip]")
  const label = chip.locator("[data-scope-label]")
  await expect(chip).toHaveAttribute("data-scope-kind", "none")
  await expect(label).toHaveText("No data loaded")

  const saved: ReviewRef = {
    kind: "saved",
    id: "20240229T000001Z_early.json",
    time: T + 600,
    stations: ["TW.HUAL"],
  }
  await pushNotice(page, { type: "review", event: saved })
  await expect(label).toHaveText(
    `Saved event ${saved.id} · 1 stations · ${taipeiClock(T + 570)}–${taipeiClock(T + 750)}`
  )
  await pushNotice(page, { type: "review", event: CATALOG })
  await expect(label).toHaveText(
    `Catalogue quake us7000abcd · 1 stations · ${taipeiClock(T - 30)}–${taipeiClock(T + 150)}`
  )

  // 撈取歷史 unchanged fetches the hand-off's scope again: still its name.
  await page.locator("[data-history-fetch]").click()
  await expect.poll(async () => (await historyFetches(page)).length).toBe(3)
  await expect(chip).toHaveAttribute("data-scope-kind", "catalog")
  // The user's own query: the time moved, then 撈取歷史 with the stored
  // selection.
  await page.locator("[data-history-time-prev]").click()
  await page.locator("[data-history-fetch]").click()
  await expect(chip).toHaveAttribute("data-scope-kind", "query")
  await expect(label).toContainText("History query · 1 stations · ")
})

/** `MM-DD HH:MM:SS` of an epoch's whole second in Taipei. */
function taipeiStamp(epoch: number): string {
  const iso = new Date((Math.floor(epoch) + TAIPEI) * 1000).toISOString()
  return `${iso.slice(5, 10)} ${iso.slice(11, 19)}`
}

/** A station with coordinates, one BHZ channel. */
const station = (net: string, sta: string, lat: number, lon: number) => ({
  id: { net, sta },
  name: sta,
  lat,
  lon,
  channels: [{ loc: "", cha: "BHZ" }],
})

test("after a hand-off the history query shows the scope's range and stations, and 撈取 fetches that scope again", async ({
  page,
}) => {
  await openDesk(page, AUTO, [`${ES}|TW.YULB`])
  const scope = {
    t0: T - 30,
    t1: T + 150,
    targets: [{ source_id: ES, channels: ["TW.NACB.*.*", "TW.SSLB.*.*"] }],
  }
  await expect.poll(() => historyFetches(page)).toEqual([scope])
  // The scope's real range: its start and 180 s, not the nearest listed
  // span (5 min), and the event's two stations.
  const time = page.locator("[data-history-time-trigger]")
  const stations = page.locator("[data-history-stations-trigger]")
  const start = Math.floor(T - 30)
  await expect(time).toContainText(taipeiStamp(start))
  await expect(time).toContainText("3 min")
  await expect(time).toHaveAttribute(
    "title",
    new RegExp(` ${taipeiStamp(start + 180).slice(6)} \\(`)
  )
  await expect(stations).toHaveText("Stations · 2")
  await fetchLands(page, T - 30, T + 150)
  const auto = { type: "open_auto_event", id: "qn-a" }
  await expect.poll(() => commands(page)).toEqual([auto])

  // 撈取 fetches the same scope again, which names the event, and the
  // event opens again on the data that replaced the workspace.
  await page.locator("[data-history-fetch]").click()
  await expect.poll(() => historyFetches(page)).toEqual([scope, scope])
  const chip = page.locator("header [data-scope-chip]")
  await expect(chip).toHaveAttribute("data-scope-kind", "auto")
  await fetchLands(page, T - 30, T + 150)
  await expect.poll(() => commands(page)).toEqual([auto, auto])
  // Neither fetch wrote the stored selection.
  expect(await stationSets(page)).toEqual([])

  // The user moves the time: the scope ends, its span stays, and the
  // stored selection shows and is fetched again.
  await page.locator("[data-history-time-prev]").click()
  await expect(time).toContainText(taipeiStamp(start - 90))
  await expect(time).toContainText("3 min")
  await expect(stations).toHaveText("Stations · 1")
  await page.locator("[data-history-fetch]").click()
  await expect
    .poll(async () => (await historyFetches(page)).at(-1))
    .toEqual({
      t0: start - 90,
      t1: start + 90,
      targets: [{ source_id: ES, channels: ["TW.YULB.*.*"] }],
    })
  await expect(chip).toHaveAttribute("data-scope-kind", "query")
  expect(await stationSets(page)).toEqual([])
  expect(await commands(page)).toEqual([auto, auto])
})

test("a station edit after a hand-off starts from the scope's stations and becomes the user's selection", async ({
  page,
}) => {
  await openDesk(page, AUTO, [`${ES}|TW.YULB`])
  await expect.poll(async () => (await historyFetches(page)).length).toBe(1)
  // The archive lists NACB and HUAL in the window.
  await page.evaluate(
    ({ es, stations }) => {
      const engine = window.__QN_ENGINE as MockEngine
      const probe = engine.probeHistoryRegion.bind(engine)
      engine.probeHistoryRegion = async (params) =>
        (await probe(params)).map((catalog) =>
          catalog.id === es ? { ...catalog, stations } : catalog
        )
    },
    {
      es: ES,
      stations: [
        station("TW", "NACB", 24.08, 121.6),
        station("TW", "HUAL", 23.98, 121.6),
      ],
    }
  )
  await page.locator("[data-history-stations-trigger]").click()
  const popover = page.locator("[data-history-stations-popover]")
  const item = (code: string) =>
    popover.locator(`[data-history-station-item="${ES}|${code}"] input`)
  // What the query shows: the event's stations.
  await expect(item("TW.NACB")).toBeChecked()
  await expect(item("TW.HUAL")).not.toBeChecked()
  await item("TW.HUAL").check()
  await expect
    .poll(() => stationSets(page))
    .toEqual([
      {
        history_selection: [`${ES}|TW.NACB`, `${ES}|TW.SSLB`, `${ES}|TW.HUAL`],
      },
    ])
  await expect(page.locator("[data-history-stations-trigger]")).toHaveText(
    "Stations · 3"
  )
  // The scope ended: 撈取 is the user's own query now.
  await page.keyboard.press("Escape")
  await page.locator("[data-history-fetch]").click()
  await expect(page.locator("header [data-scope-chip]")).toHaveAttribute(
    "data-scope-kind",
    "query"
  )
})

test("a catalogue hand-off keeps its earthquake as a reference: 測站 sorts by distance, the role chip shows its magnitude", async ({
  page,
}) => {
  await openDesk(page, CATALOG, [`${ES}|TW.YULB`])
  await expect.poll(async () => (await historyFetches(page)).length).toBe(1)
  const stations: Station[] = [
    station("IU", "TATO", 24.975, 121.497),
    station("TW", "SSLB", 23.88, 121.53),
    station("TW", "NACB", 24.08, 121.6),
  ]
  await pushStations(page, stations)
  await fetchLands(page, T - 30, T + 150)
  const tab = page.locator("[data-left-panel] [data-tab=channels]")
  await tab.click()
  // Before the mirrored catalogue lists the earthquake: no epicentre yet.
  await expect(page.locator("[data-station-sort=distance]")).toHaveCount(0)
  await expect(page.locator("header [data-role-chip=review]")).toHaveText(
    "Review"
  )
  // The catalogue comes after the hand-off, as in a newly opened desk.
  await pushCatalog(page, {
    state: "ready",
    fetched_at: FIXTURE_NOW,
    message: null,
    items: [
      {
        id: CATALOG.id,
        time: T,
        lat: 24.0,
        lon: 121.6,
        depth_km: 12,
        magnitude: 5.62,
        mag_type: "mww",
        place: "Hualien",
      },
    ],
  })
  const list = page.locator("[data-station-sort=distance] [data-station]")
  await expect(list).toHaveCount(3)
  expect(
    await list.evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-station"))
    )
  ).toEqual(["TW.NACB", "TW.SSLB", "IU.TATO"])
  await expect(list.first().locator("[data-station-distance]")).toHaveText(
    "9 km"
  )
  // The role chip's magnitude is the catalogue's, marked as a reference.
  const role = page.locator("header [data-role-chip=review]")
  await expect(role).toHaveText("Review mww 5.6")
  await expect(role.locator("[data-role-magnitude]")).toHaveAttribute(
    "data-role-magnitude",
    "reference"
  )
  // A reference only: no event was opened or made.
  expect(await commands(page)).toEqual([])
})

test("a hand-off unfolds both side panels of the review desk, the left one on 資料", async ({
  page,
}) => {
  const left = page.locator("[data-left-panel]")
  const right = page.locator("[data-event-panel]")
  const dataTab = page.locator("[data-left-panel] [data-tab=data]")

  // A desk opened without an event: 資料 shows, the right column is folded.
  await openDesk(page, null)
  await expect(left).toHaveAttribute("data-panel-collapsed", "false")
  await expect(dataTab).toHaveAttribute("aria-selected", "true")
  await expect(right).toHaveAttribute("data-panel-collapsed", "true")

  // The user folds the left panel; a hand-off unfolds both, on 資料, and
  // loads its scope though 資料 was folded when it came.
  await left.locator("[data-panel-toggle]").click()
  await expect(left).toHaveAttribute("data-panel-collapsed", "true")
  await pushNotice(page, { type: "review", event: AUTO })
  await expect(left).toHaveAttribute("data-panel-collapsed", "false")
  await expect(dataTab).toHaveAttribute("aria-selected", "true")
  await expect(right).toHaveAttribute("data-panel-collapsed", "false")
  await expect.poll(async () => (await historyFetches(page)).length).toBe(1)

  // On 頻道 with the right column folded: the next hand-off again.
  await page.locator("[data-left-panel] [data-tab=channels]").click()
  await right.locator("[data-event-toggle]").click()
  await expect(right).toHaveAttribute("data-panel-collapsed", "true")
  await pushNotice(page, {
    type: "review",
    event: { ...AUTO, id: "qn-b", time: T + 300 },
  })
  await expect(dataTab).toHaveAttribute("aria-selected", "true")
  await expect(right).toHaveAttribute("data-panel-collapsed", "false")
  await expect.poll(async () => (await historyFetches(page)).length).toBe(2)

  // Data landing changes neither panel: only the user and a hand-off do.
  await page.locator("[data-left-panel] [data-tab=channels]").click()
  await fetchLands(page, T + 270, T + 450)
  await page.waitForTimeout(300)
  await expect(dataTab).toHaveAttribute("aria-selected", "false")
})

test("a desk opened with an event opens both side panels at once", async ({
  page,
}) => {
  await openDesk(page, AUTO)
  await expect(page.locator("[data-left-panel]")).toHaveAttribute(
    "data-panel-collapsed",
    "false"
  )
  await expect(
    page.locator("[data-left-panel] [data-tab=data]")
  ).toHaveAttribute("aria-selected", "true")
  await expect(page.locator("[data-event-panel]")).toHaveAttribute(
    "data-panel-collapsed",
    "false"
  )
})

test("the role chip names the desk, the event's magnitude, and an unsaved edit until 儲存", async ({
  page,
}) => {
  await page.addInitScript(() => {
    ;(
      window as unknown as { __QN_WINDOW_PARAMS__: unknown }
    ).__QN_WINDOW_PARAMS__ = { mode: "manual", label: "manual-2" }
  })
  const span = { t0: 0, t1: 120 }
  await openWave(page, { query: "&fixed&span=120", manual: span })
  await pushFrame(page, buildFrame({ ...span, rows: BHZ }))
  const chip = page.locator("header [data-role-chip=review]")
  // No event yet: the window alone.
  await expect(chip).toHaveText("Review #2")

  // A saved event with ML 3.4: clean.
  await pushEvent(page, {
    path: "early.json",
    picks: [pick("TW.NACB..BHZ", "P", 30)],
    origin: origin({ time: 10 }),
    magnitudes: [{ mag_type: "ML", value: 3.42, uncertainty: 0.2, n_used: 4 }],
  })
  await expect(chip).toHaveText("Review #2 ML 3.4")
  await expect(chip).toHaveAttribute("data-dirty", "false")
  await expect(chip.locator("[data-role-unsaved]")).toHaveCount(0)

  // An edit: P, then a click on a row.
  await page.locator("[data-pick-tool=P]").click()
  const plot = await plotBox(page)
  await page.mouse.click(
    Math.round(xAt(plot, span, 60)),
    await rowMidY(page, 3)
  )
  await expect.poll(() => sent(page, "place_pick")).toHaveLength(1)
  await expect(chip).toHaveAttribute("data-dirty", "true")
  await expect(chip.locator("[data-role-unsaved]")).toHaveText("● Unsaved")
  await expect(chip).toContainText("Review #2")

  // ⟲ and ⟳ in the top bar send undo and redo; 儲存 saves.
  await page.locator("header [data-top-action=undo]").click()
  await page.locator("header [data-top-action=redo]").click()
  await expect
    .poll(async () => (await sent(page, "undo", "redo")).map((cmd) => cmd.type))
    .toEqual(["undo", "redo"])
  await page.locator("header [data-top-action=save]").click()
  await expect.poll(() => sent(page, "save_event")).toHaveLength(1)
  await expect(chip).toHaveAttribute("data-dirty", "false")
  await expect(chip.locator("[data-role-unsaved]")).toHaveCount(0)
})

test("closing the desk with unsaved events asks, and the answer goes to the shell", async ({
  page,
}) => {
  await openDesk(page, null)
  // Every question is taken at once (null), so the shell waits for it.
  const answers = async () => {
    const all = await page.evaluate(
      () => (window.__QN_ENGINE as MockEngine).closeAnswers
    )
    expect(all.filter((_, i) => i % 2 === 0).every((a) => a === null)).toBe(
      true
    )
    return all.filter((a) => a !== null)
  }
  const ask = () => pushNotice(page, { type: "close_requested" })
  const confirm = page.locator("[data-modal=confirm]")
  const edited = { picks: PICKS, origin: origin({ time: T }), dirty: true }

  // Nothing unsaved any more: no question.
  await ask()
  await expect.poll(answers).toEqual([true])
  await expect(confirm).toHaveCount(0)

  // 取消 and Escape keep the desk; the question takes the place of Settings.
  await pushEvent(page, edited)
  await page.keyboard.press("ControlOrMeta+,")
  await expect(page.locator("[data-modal=settings]")).toBeVisible()
  await ask()
  await expect(page.locator("[data-modal=settings]")).toHaveCount(0)
  await expect(confirm.locator("[data-confirm-text]")).toContainText("#")
  await expect(confirm.locator("[data-confirm=save]")).toHaveText(
    "Save and close"
  )
  await confirm.locator("[data-confirm=cancel]").click()
  await expect(confirm).toHaveCount(0)
  await ask()
  await expect(confirm).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(confirm).toHaveCount(0)
  expect(await answers()).toEqual([true, false, false])
  expect(await commands(page)).toEqual([])

  // 捨棄 closes at once, 儲存後關閉 once the event is saved.
  await ask()
  await confirm.locator("[data-confirm=discard]").click()
  await expect.poll(answers).toEqual([true, false, false, true])
  expect(await commands(page)).toEqual([])
  await ask()
  await confirm.locator("[data-confirm=save]").click()
  await expect.poll(answers).toEqual([true, false, false, true, true])
  expect(await commands(page)).toEqual([{ type: "save_events", ids: ["e1"] }])
  await expect(confirm).toHaveCount(0)
})

test("儲存後關閉 saves every event while an analysis runs, and says why it cannot", async ({
  page,
}) => {
  await openDesk(page, null)
  const closed = () =>
    page.evaluate(() =>
      (window.__QN_ENGINE as MockEngine).closeAnswers.includes(true)
    )
  const confirm = page.locator("[data-modal=confirm]")
  const save = confirm.locator("[data-confirm=save]")
  const discard = confirm.locator("[data-confirm=discard]")
  const failure = confirm.locator("[data-confirm-failure]")
  // The older event is not the current one, and the current one is measured.
  const two = {
    picks: PICKS,
    origin: origin({ time: T }),
    dirty: true,
    pending: "magnitude" as const,
    events: [
      eventItem("e1", 1, { dirty: true }),
      eventItem("e2", 2, { dirty: true }),
    ],
  }
  await pushEvent(page, two)
  await pushNotice(page, { type: "close_requested" })
  await expect(confirm.locator("[data-confirm-text]")).toContainText("#1")
  await expect(confirm.locator("[data-confirm-text]")).toContainText("#2")

  // The engine takes the command and cannot write.
  await page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine
    engine.event = (cmd) => {
      engine.events.push(cmd)
      return Promise.resolve()
    }
  })
  await save.click()
  await expect(save).toBeDisabled()
  await expect(discard).toBeDisabled()
  await expect(failure).toHaveCount(0)
  // Another view of the running job is no answer.
  await pushEvent(page, { ...two, revision: 7 })
  await expect(save).toBeDisabled()
  const failed = {
    ...two,
    saves: 1,
    save_failure: { key: "event.save_failed", args: { text: "disk full" } },
  }
  await pushEvent(page, { ...failed, revision: 8 })
  await expect(failure).toContainText("disk full")
  // The analysis ends: its view takes the answer back from nobody.
  await pushEvent(page, { ...failed, revision: 9, pending: null })
  await expect(failure).toContainText("disk full")
  await expect(save).toBeEnabled()
  await expect(discard).toBeEnabled()
  expect(await closed()).toBe(false)

  // Both are saved now, but the analysis has added an event of its own.
  await save.click()
  await expect(save).toBeDisabled()
  await expect(failure).toHaveCount(0)
  await pushEvent(page, {
    ...two,
    revision: 10,
    dirty: false,
    saves: 2,
    events: [
      eventItem("e1", 1),
      eventItem("e2", 2),
      eventItem("e3", 3, { dirty: true }),
    ],
  })
  await expect(confirm.locator("[data-confirm-text]")).toContainText("#3")
  await expect(confirm.locator("[data-confirm-text]")).not.toContainText("#1")
  await expect(save).toBeEnabled()
  expect(await closed()).toBe(false)

  // The same button saves that one too, and the window closes.
  await page.evaluate(() => {
    delete (window.__QN_ENGINE as Partial<MockEngine>).event
  })
  await save.click()
  await expect.poll(closed).toBe(true)
  await expect(confirm).toHaveCount(0)
  expect(await commands(page)).toEqual([
    { type: "save_events", ids: ["e1", "e2"] },
    { type: "save_events", ids: ["e1", "e2"] },
    { type: "save_events", ids: ["e3"] },
  ])
})
