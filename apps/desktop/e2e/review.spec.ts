import { expect, test, type Page } from "@playwright/test"

import type {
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
  pushEvent,
  pushNotice,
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

/** Shows the live window's 事件 tab, listed once an event is open. */
async function showEventTab(page: Page) {
  const tab = page.locator("[data-event-panel] [data-right-tab=event]")
  await tab.click()
  await expect(tab).toHaveAttribute("aria-selected", "true")
}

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
  await showEventTab(page)
  await page.locator("[data-event-panel] [data-reanalyze-manual]").click()
  await expect
    .poll(() => manualWindows(page))
    .toEqual([{ tab: "history", event: AUTO }])

  // The ⋯ menu's re-analyse item is the same action.
  await page.locator("[data-event-panel] [data-event-menu]").click()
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
  await page.locator("[data-event-panel] [data-guide-manual]").click()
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
