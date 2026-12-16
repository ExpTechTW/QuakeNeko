import { expect, test, type Page } from "@playwright/test"

import type {
  AutoEventItem,
  ConfigCommand,
  ManualWindowOptions,
  MockEngine,
  ReviewRef,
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
  showEventGroup,
} from "./helpers-shell.ts"

// The review hand-off (docs/UI_REDESIGN.md 3.2, src/state/review.ts): the
// live window hands an event to the review desk (the manual window) in one
// action, `open_manual_window{event}`; the desk loads the event's data
// scope, origin − 30 s to + 150 s on the stations of its picks, through the
// History query's fetch. The shell decides between focusing an open desk and
// opening one (src-tauri/src/review.rs, Rust tests): here the mock records
// the call, and a desk gets the reference from its init params or a
// `review` notice. The event's own picks and origin open once the scope
// fetch has landed (`loadReview`): an automatic event by id, which a manual
// engine reads from the live engine's file (qn-engine tests), a saved one
// by file. The mock records the command; the test plays the engine's
// history notices.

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
  // shared by every manual window, is not written, and the query keeps
  // showing the user's own station.
  expect(await stationSets(page)).toEqual([])
  expect((await storedSettings(page)).stations.history_selection).toEqual([
    `${ES}|TW.YULB`,
  ])
  await expect(page.locator("[data-history-stations-trigger]")).toHaveText(
    "Stations · 1"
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
