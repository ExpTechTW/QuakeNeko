import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import {
  emptyEventItem,
  type CatalogItem,
  type EventView,
} from "../src/engine/client.ts"
import {
  assertShellLayout,
  blockExternal,
  commands,
  commandTypes,
  modal,
  openShell,
  origin,
  pick,
  pushCatalog,
  pushEvent,
  pushSaved,
  SHOTS,
  SIZES,
  THEMES,
  viewportWindow,
} from "./helpers-shell.ts"

// The right column's 定位 tab: its 目錄 (catalogue) and 已儲存 (saved events)
// sections, both folded until opened. Opening either never asks first: the
// workspace keeps the current event, unsaved edits and all. In the live window
// a catalogue row loads the earthquake; in the manual window it sets the 歷史
// source's time and opens its station picker instead.

const shots = `${SHOTS}/shots-events-v2`

/** 2024-02-29 00:00:00 UTC, 08:00:00 in Taipei. */
const EARLY = 1_709_164_800
const LATER = EARLY + 86_400

function quake(
  id: string,
  time: number,
  place: string,
  magnitude: number | null,
  depth: number | null
): CatalogItem {
  return {
    id,
    time,
    lat: 23.5,
    lon: 121.4,
    depth_km: depth,
    magnitude,
    mag_type: magnitude === null ? null : "mb",
    place,
  }
}

const hualien = quake("early", EARLY, "Hualien, Taiwan", 4.2, 12.5)
const taitung = quake("late", LATER, "Taitung, Taiwan", null, null)
const LONG_PLACE =
  "124 km ESE of Hualien City, Taiwan, where the Philippine Sea plate meets the Ryukyu trench and the written place keeps going"

const ready = (items: CatalogItem[]) => ({
  state: "ready",
  items,
  fetched_at: EARLY,
  message: null,
})

/** The event the engine reports after loading the `early` catalogue entry. */
function loaded(extra: Partial<EventView> = {}): Partial<EventView> {
  return {
    revision: 3,
    reference: {
      catalog_id: "early",
      time: EARLY,
      lat: 23.5,
      lon: 121.4,
      depth_km: 12.5,
      magnitude: 4.2,
      mag_type: "mb",
      place: "Hualien, Taiwan",
    },
    scope: {
      t0: EARLY - 30,
      t1: EARLY + 150,
      channels: ["TW.NACB..BHZ", "TW.NACB..BHN", "TW.NACB..BHE"],
    },
    ...extra,
  }
}

/** A located event with picks: what a save writes to the event folder. */
function located(dirty: boolean): Partial<EventView> {
  return loaded({
    revision: 9,
    dirty,
    picks: [
      pick("TW.NACB..BHZ", "P", EARLY + 5),
      pick("TW.NACB..BHZ", "S", EARLY + 9),
    ],
    origin: origin({ time: EARLY + 1 }),
    magnitudes: [{ mag_type: "ML", value: 4.6, uncertainty: 0.2, n_used: 1 }],
  })
}

/** Opens the right column's tab: 定位 (`locate`) or 事件 (`event`). */
async function rightTab(page: Page, tab: "locate" | "event") {
  const button = page.locator(`[data-event-panel] [data-right-tab=${tab}]`)
  await expect(button).toBeVisible()
  if ((await button.getAttribute("aria-selected")) !== "true") {
    await button.click()
  }
  await expect(button).toHaveAttribute("aria-selected", "true")
}

/** Unfolds the 定位 tab's 目錄 or 已儲存 section (each starts folded). */
async function openSection(page: Page, name: "catalog" | "saved") {
  const section = page.locator(`[data-section=${name}]`)
  await expect(section).toBeVisible()
  if ((await section.getAttribute("data-open")) !== "true") {
    await section.locator("button[aria-expanded]").first().click()
  }
  await expect(section).toHaveAttribute("data-open", "true")
}

/** Opens a sub-tab of the 事件 tab: 挑選 (`picks`) or 清單 (`events`). */
async function subTab(page: Page, tab: "picks" | "events") {
  await rightTab(page, "event")
  const button = page.locator(`[data-event-panel] [data-event-subtab=${tab}]`)
  await expect(button).toBeVisible()
  if ((await button.getAttribute("aria-selected")) !== "true") {
    await button.click()
  }
  await expect(button).toHaveAttribute("aria-selected", "true")
}

/** The 定位 tab with the given sections unfolded. */
async function openLocate(
  page: Page,
  sections: ("catalog" | "saved")[] = ["catalog", "saved"]
) {
  await rightTab(page, "locate")
  for (const name of sections) {
    await openSection(page, name)
  }
}

/**
 * The manual window (`?mode=manual`): its wave pane stays empty until a file
 * or a history fetch loads, the 歷史 source shows, and the right column
 * starts folded.
 */
async function openManualWindow(page: Page) {
  await blockExternal(page)
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto("/harness.html?mode=manual&theme=dark&locale=en")
  await expect(page.locator("[data-manual-empty]")).toBeVisible({
    timeout: 15_000,
  })
  await expect(page.locator("[data-history-fetch]")).toBeVisible()
  await expect(page.locator("[data-clock=utc]")).not.toContainText("—", {
    timeout: 15_000,
  })
  const panel = page.locator("[data-event-panel]")
  if ((await panel.getAttribute("data-panel-collapsed")) === "true") {
    await panel.locator("[data-event-toggle]").click()
  }
  await expect(panel).toHaveAttribute("data-panel-collapsed", "false")
}

test("catalogue rows, refresh, failure with retry, and the empty list", async ({
  page,
}) => {
  await openShell(page)
  await pushCatalog(page, ready([hualien, taitung]))
  await openLocate(page, ["catalog"])
  await expect(page.locator("[data-catalog-status]")).toHaveText(
    "Updated 2024-02-29 08:00:00"
  )
  const ids = await page
    .locator("[data-catalog]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-catalog"))
    )
  expect(ids).toEqual(["early", "late"])
  const early = page.locator("[data-catalog=early]")
  await expect(early).toContainText("M4.2")
  await expect(early).toContainText("02-29 08:00:00")
  await expect(early).toContainText("12.5 km")
  await expect(early).toContainText("Hualien, Taiwan")
  const late = await page.locator("[data-catalog=late]").innerText()
  expect(late).toContain("03-01 08:00:00")
  expect(late).toContain("Taitung, Taiwan")
  expect(late).toContain("—")
  expect(late).not.toContain("km")

  const refresh = page.locator("[data-catalog-refresh]")
  await refresh.click()
  await expect.poll(() => commandTypes(page)).toContain("refresh_catalog")
  await pushCatalog(page, { ...ready([hualien, taitung]), state: "loading" })
  await expect(refresh).toBeDisabled()

  await pushCatalog(page, {
    ...ready([hualien, taitung]),
    state: "failed",
    message: { key: "catalog.fetch_failed", args: { text: "down" } },
  })
  const status = page.locator("[data-catalog-status]")
  await expect(status).toHaveText("Could not update the catalogue: down")
  await expect(status).toHaveClass(/text-danger/)
  await expect(page.locator("[data-catalog=early]")).toBeVisible()
  await expect(refresh).toBeEnabled()
  await page.locator("[data-catalog-retry]").click()
  await expect
    .poll(
      async () =>
        (await commandTypes(page)).filter((type) => type === "refresh_catalog")
          .length
    )
    .toBe(2)

  await pushCatalog(page, ready([]))
  await expect(page.locator("[data-catalog-retry]")).toHaveCount(0)
  await expect(
    page.getByText("No M3+ earthquakes in the last 7 days")
  ).toBeVisible()
  await expect(page.locator("[data-catalog]")).toHaveCount(0)
})

test("a click loads the catalogue earthquake at once when the event is clean", async ({
  page,
}) => {
  await openShell(page)
  await pushCatalog(page, ready([hualien, taitung]))
  await openLocate(page, ["catalog"])
  await page.locator("[data-catalog=early]").click()
  await expect(modal(page, "confirm")).toHaveCount(0)
  await expect
    .poll(async () =>
      (await commands(page)).filter((cmd) => cmd.type !== "list_saved_events")
    )
    .toEqual([{ type: "load_catalog_event", id: "early" }])

  await pushEvent(page, loaded())
  const row = page.locator("[data-catalog=early]")
  await expect(row).toHaveAttribute("data-loaded", "true")
  await expect(page.locator("[data-catalog=late]")).toHaveAttribute(
    "data-loaded",
    "false"
  )
  // The wave pane moves to the event's window and leaves live.
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "fixed",
      t0: EARLY - 30,
      t1: EARLY + 150,
    })
  await expect(page.locator("[data-go-live]")).toBeVisible()
  // The tab stays where it was; the opened event gets its 事件 tab.
  await expect(
    page.locator("[data-event-panel] [data-right-tab=locate]")
  ).toHaveAttribute("aria-selected", "true")
  await expect(
    page.locator("[data-event-panel] [data-right-tab=event]")
  ).toBeVisible()
  await expect(row).toBeVisible()
  // Once located, the event names its catalogue reference.
  await pushEvent(page, located(false))
  await rightTab(page, "event")
  await expect(page.locator("[data-reference=early]")).toContainText(
    "Catalogue reference M4.2"
  )
})

/** Event commands other than the saved-list refresh a section mount may ask for. */
async function edits(page: Page) {
  return (await commands(page)).filter(
    (cmd) => cmd.type !== "list_saved_events"
  )
}

test("a click loads the catalogue earthquake at once even when the event is dirty", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  await pushCatalog(page, ready([hualien]))
  await pushEvent(page, located(true))
  await rightTab(page, "event")
  await expect(page.locator("[data-event-state=dirty]")).toBeVisible()
  await openLocate(page, ["catalog"])
  const row = page.locator("[data-catalog=early]")

  // Nothing is discarded, so there is no dialog and nothing is saved.
  await row.click()
  await expect
    .poll(() => edits(page))
    .toEqual([{ type: "load_catalog_event", id: "early" }])
  await expect(page.locator("[data-confirm]")).toHaveCount(0)
  await expect(modal(page, "confirm")).toHaveCount(0)

  // The engine answers with the earthquake as a new current event (the
  // edited one stays in the workspace; the live window has no event list).
  await pushEvent(
    page,
    loaded({
      current_id: "e2",
      events: [{ ...emptyEventItem("e1", 1), dirty: true, n_picks: 2 }],
    })
  )
  await expect(row).toHaveAttribute("data-loaded", "true")
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({ kind: "fixed", t0: EARLY - 30, t1: EARLY + 150 })
  expect(await commandTypes(page)).not.toContain("save_event")
})

test("in the manual window a catalogue row opens the history station picker and keeps the workspace", async ({
  page,
}) => {
  await openManualWindow(page)
  await pushCatalog(page, ready([hualien]))
  await pushEvent(page, {
    ...located(true),
    current_id: "e2",
    events: [{ ...emptyEventItem("e1", 1), dirty: true, n_picks: 2 }],
  })
  await subTab(page, "events")
  const list = page.locator(
    "[data-event-panel] [data-event-list] [data-event-row]"
  )
  await expect(list).toHaveCount(2)
  await expect(list.nth(0)).toHaveAttribute("data-dirty", "true")
  await expect(list.nth(1)).toHaveAttribute("data-current", "true")

  await openLocate(page, ["catalog"])
  await page.locator("[data-catalog=early]").click()
  // The row picks the 歷史 source's time and opens its station picker; it
  // loads nothing, asks nothing and saves nothing.
  await expect(page.locator("[data-history-stations-popover]")).toBeVisible()
  await expect(modal(page, "confirm")).toHaveCount(0)
  expect(await edits(page)).toEqual([])
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-history-stations-popover]")).toBeHidden()

  await subTab(page, "events")
  await expect(list).toHaveCount(2)
  await expect(list.nth(0)).toHaveAttribute("data-dirty", "true")
  await expect(list.nth(1)).toHaveAttribute("data-current", "true")
})

test("saved events list the event folder and open on click", async ({
  page,
}) => {
  await openShell(page)
  await openLocate(page, ["saved"])
  await expect(page.locator("[data-section=saved]")).toContainText(
    "No saved events yet."
  )
  const dir = page.locator("[data-saved-dir]")
  await expect(dir).toHaveText("/mock/QuakeNeko/events")
  await expect(dir).toHaveAttribute("title", "/mock/QuakeNeko/events")

  await pushEvent(page, located(true))
  await page.keyboard.press("ControlOrMeta+s")
  const name = "20240229T000001Z_early.json"
  const row = page.locator(`[data-saved='${name}']`)
  await expect(row).toBeVisible()
  await expect(row).toContainText("ML4.6")
  await expect(row).toContainText("02-29 08:00:01")
  await expect(row).toContainText("2 picks")
  await expect(row).toContainText("Hualien, Taiwan")
  await expect(row).toHaveAttribute("data-current", "true")

  // Leaving the saved event returns to live (the live window has no ⌘N);
  // the 事件 tab goes with it.
  await page.locator("[data-event-panel] [data-exit-event]").click()
  await expect(modal(page, "confirm")).toHaveCount(0)
  await expect(
    page.locator("[data-event-panel] [data-right-tab=event]")
  ).toHaveCount(0)
  await expect(row).toHaveAttribute("data-current", "false")

  await row.click()
  await expect(modal(page, "confirm")).toHaveCount(0)
  await expect
    .poll(async () => (await commands(page)).at(-1))
    .toEqual({ type: "open_event", path: name })
  await expect(row).toHaveAttribute("data-current", "true")
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "fixed",
      t0: EARLY - 30,
      t1: EARLY + 150,
    })
  await rightTab(page, "event")
  await expect(page.locator("[data-event-state=saved]")).toContainText(name)
  await subTab(page, "picks")
  await expect(page.locator("[data-event-panel] [data-pick-row]")).toHaveCount(
    2
  )
})

test("opening a saved event sends at once when the current one is dirty", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  await openLocate(page, ["saved"])
  await pushSaved(page, "/mock/QuakeNeko/events", [
    {
      path: "20240229T000001Z_early.json",
      name: "Hualien, Taiwan",
      time: EARLY + 1,
      magnitude: 4.6,
      mag_type: "ML",
      n_picks: 2,
      located: true,
    },
  ])
  await pushEvent(page, {
    revision: 2,
    dirty: true,
    picks: [pick("TW.NACB..BHZ", "P", EARLY + 300)],
  })
  await page.locator("[data-saved='20240229T000001Z_early.json']").click()
  await expect
    .poll(async () => (await commands(page)).at(-1))
    .toEqual({ type: "open_event", path: "20240229T000001Z_early.json" })
  await expect(page.locator("[data-confirm]")).toHaveCount(0)
  expect(await commandTypes(page)).not.toContain("save_event")
})

test("catalogue and saved rows still open while a job runs: opening cancels it", async ({
  page,
}) => {
  await openShell(page)
  await pushCatalog(page, ready([hualien]))
  await openLocate(page)
  await pushSaved(page, "/mock/QuakeNeko/events", [
    {
      path: "a.json",
      name: "a",
      time: EARLY,
      magnitude: null,
      mag_type: null,
      n_picks: 0,
      located: false,
    },
  ])
  await pushEvent(page, {
    revision: 4,
    pending: "autopick",
    progress: { stage: "picking", done: 2, total: 8, rows: [] },
  })
  for (const selector of ["[data-catalog=early]", "[data-saved='a.json']"]) {
    const row = page.locator(selector)
    await expect(row).toBeEnabled()
    await expect(row).not.toHaveAttribute(
      "title",
      "Wait until the current step finishes"
    )
  }
  await page.locator("[data-catalog=early]").click()
  await expect
    .poll(async () => (await commands(page)).at(-1))
    .toEqual({ type: "load_catalog_event", id: "early" })
  await page.locator("[data-saved='a.json']").click()
  await expect
    .poll(async () => (await commands(page)).at(-1))
    .toEqual({ type: "open_event", path: "a.json" })
})

for (const size of SIZES) {
  for (const theme of THEMES) {
    test(`定位 tab catalogue and saved sections fit ${size.width} ${theme}`, async ({
      page,
    }) => {
      mkdirSync(shots, { recursive: true })
      await openShell(page, { ...size, theme, locale: "zh-TW" })
      await openLocate(page)
      await pushCatalog(page, {
        state: "failed",
        items: [quake("long", EARLY, LONG_PLACE, 5.6, 18), taitung],
        fetched_at: EARLY,
        message: {
          key: "catalog.fetch_failed",
          args: {
            text: "error sending request for url (https://earthquake.usgs.gov/fdsnws/event/1/query?format=geojson&minmagnitude=3): operation timed out",
          },
        },
      })
      await pushSaved(
        page,
        "/Users/someone/Documents/QuakeNeko/events/with/a/very/deep/folder/path",
        [
          {
            path: "20240229T000001Z_long.json",
            name: LONG_PLACE,
            time: EARLY,
            magnitude: 5.4,
            mag_type: "ML",
            n_picks: 128,
            located: true,
          },
        ]
      )
      await pushEvent(page, {
        revision: 2,
        reference: {
          catalog_id: "long",
          time: EARLY,
          lat: 23.5,
          lon: 121.4,
          depth_km: 18,
          magnitude: 5.6,
          mag_type: "mb",
          place: LONG_PLACE,
        },
      })
      await expect(page.locator("[data-catalog=long]")).toHaveAttribute(
        "data-loaded",
        "true"
      )
      await expect(page.locator("[data-catalog-retry]")).toBeVisible()
      await assertShellLayout(page)
      await page.screenshot({
        path: `${shots}/${size.width}-${theme}.png`,
      })
    })
  }
}
