import { mkdirSync } from "node:fs"

import { expect, test, type Locator, type Page } from "@playwright/test"

import type { EventView, MockEngine } from "../src/engine/client.ts"
import {
  BUSY,
  clock,
  commandsOf,
  distanceKm,
  event,
  eventItem,
  LIVE_T0,
  LIVE_T1,
  mainView,
  nslcOf,
  openApp,
  origin,
  persisted,
  pick,
  primaryActions,
  pushCatalog,
  pushEvent,
  pushStations,
  READY,
  reference,
  shotsDir,
  SIZES,
  SPOTS,
  type OpenOptions,
} from "./helpers-event.ts"
import { assertLayout } from "./overlap.ts"

/**
 * Event panel (docs/DESIGN.md, "Event panel (right)"), the confirm-discard
 * modal, and the engine contract as the page sees it: header chip, ⋯ menu
 * (new, save, export, open saved), the reference block, sections that only
 * the user folds, one suggested action, locate controls, stale banners,
 * messages, running jobs, and the event load that replaces the wave rows.
 */

const shots = shotsDir("shots-event")
/** The stale banners (the origin block also carries `data-stale`, as true or false). */
const BANNERS = "[data-stale=origin], [data-stale=magnitudes]"

const PICKS = [
  pick("TW.NACB..BHZ", "P", LIVE_T0 + 12.345, { polarity: "up" }),
  pick("TW.NACB..BHN", "S", LIVE_T0 + 19.5, { weight: 2, source: "phasenet" }),
  pick("TW.YULB..BHZ", "P", LIVE_T0 + 14.2, {
    polarity: "down",
    weight: 1,
    source: "phasenet",
  }),
  pick("IU.TATO.00.BHZ", "P", LIVE_T0 + 16.75, { source: "sta_lta" }),
]

const MAGNITUDES = [
  { mag_type: "ML", value: 4.52, uncertainty: 0.18, n_used: 7 },
  { mag_type: "Mw", value: 4.31, uncertainty: 0.22, n_used: 5 },
]

const ARRIVALS = [
  {
    nslc: "TW.NACB..BHZ",
    phase: "P",
    distance_km: 24.1,
    azimuth: 12,
    residual: 0.21,
    weight: 1,
    used: true,
  },
  {
    nslc: "TW.NACB..BHN",
    phase: "S",
    distance_km: 24.1,
    azimuth: 12,
    residual: -0.18,
    weight: 0.5,
    used: true,
  },
  {
    nslc: "TW.YULB..BHZ",
    phase: "P",
    distance_km: 63.5,
    azimuth: 205,
    residual: null,
    weight: null,
    used: false,
  },
]

const SCOPE_CHANNELS = SPOTS.slice(0, 8).flatMap((item) =>
  ["E", "N", "Z"].map((component) => nslcOf(item.sta, component))
)

/** Rows a loaded event shows: each station's BHZ, nearest the epicentre first. */
function nearestFirst(lat: number, lon: number): string[] {
  return SPOTS.slice(0, 8)
    .sort(
      (a, b) =>
        distanceKm(lat, lon, a.lat, a.lon) - distanceKm(lat, lon, b.lat, b.lon)
    )
    .map((item) => nslcOf(item.sta))
}

/** `YYYYMMDDTHHMMSSZ` in UTC, as saved event files are named. */
function utcName(epoch: number): string {
  return new Date(Math.floor(epoch) * 1000)
    .toISOString()
    .replace(/\.\d{3}Z$/, "Z")
    .replaceAll("-", "")
    .replaceAll(":", "")
}

async function open(page: Page, options: OpenOptions = {}) {
  await openApp(page, { query: "span=120", ...options })
}

function panel(page: Page): Locator {
  return page.locator("[data-event-panel]")
}

function section(
  page: Page,
  id: "events" | "picks" | "locate" | "magnitude"
): Locator {
  return page.locator(`[data-event-panel] [data-section=${id}]`)
}

/** A row of the 挑選 table, by station (`NET.STA`) and phase. */
function pickRow(page: Page, station: string, phase: "P" | "S"): Locator {
  return page.locator(
    `[data-pick-row][data-station='${station}'][data-phase=${phase}]`
  )
}

async function openStates(page: Page): Promise<Record<string, string | null>> {
  return page
    .locator("[data-section]")
    .evaluateAll((nodes) =>
      Object.fromEntries(
        nodes
          .filter((node) => node.closest("[data-event-panel]"))
          .map((node) => [
            node.getAttribute("data-section"),
            node.getAttribute("data-section-open"),
          ])
      )
    )
}

async function menuItem(page: Page, id: string): Promise<Locator> {
  const popup = page.locator("[data-event-menu-popup]")
  if (!(await popup.isVisible())) {
    await page.locator("[data-event-menu]").click()
  }
  await expect(popup).toBeVisible()
  return popup.locator(`[data-menu=${id}]`)
}

async function accentColor(page: Page): Promise<string> {
  return page.evaluate(() => {
    const probe = document.createElement("span")
    probe.style.color = "var(--accent)"
    document.body.append(probe)
    const color = getComputedStyle(probe).color
    probe.remove()
    return color
  })
}

async function dangerColor(page: Page): Promise<string> {
  return page.evaluate(() => {
    const probe = document.createElement("span")
    probe.style.color = "var(--danger)"
    document.body.append(probe)
    const color = getComputedStyle(probe).color
    probe.remove()
    return color
  })
}

async function selectedText(page: Page, target: Locator): Promise<string> {
  await target.click({ clickCount: 3 })
  return page.evaluate(() => window.getSelection()?.toString() ?? "")
}

const DIRTY = event({ revision: 2, dirty: true, picks: PICKS.slice(0, 1) })

test("the header chip says 空白, 未儲存 ● or 已儲存 with the file name", async ({
  page,
}) => {
  await open(page)
  const chip = panel(page).locator("[data-event-state]")
  // Before the engine's first event the panel still shows an empty event.
  await expect(chip).toHaveAttribute("data-event-state", "empty")
  await expect(chip).toHaveText("空白")
  await expect(section(page, "picks")).toBeVisible()

  await pushEvent(page, event())
  await expect(chip).toHaveText("空白")

  await pushEvent(page, event({ dirty: true, picks: PICKS }))
  await expect(chip).toHaveAttribute("data-event-state", "dirty")
  await expect(chip).toHaveText("未儲存")
  const accent = await accentColor(page)
  const dot = await chip.evaluate((node) => {
    const last = node.lastElementChild
    return last ? getComputedStyle(last).backgroundColor : ""
  })
  expect(dot).toBe(accent)

  const file = "20261110T022251Z_us7000qn1a.json"
  await pushEvent(page, event({ path: file, picks: PICKS }))
  await expect(chip).toHaveAttribute("data-event-state", "saved")
  await expect(chip).toHaveText(`已儲存${file}`)
  const name = chip.locator(".font-mono")
  await expect(name).toHaveText(file)
  expect(
    await name.evaluate((node) => {
      const style = getComputedStyle(node)
      return style.userSelect || style.webkitUserSelect
    })
  ).toBe("text")

  // Edits after a save: unsaved again, with the file in the tooltip.
  await pushEvent(page, event({ path: file, dirty: true, picks: PICKS }))
  await expect(chip).toHaveAttribute("data-event-state", "dirty")
  await expect(chip).toHaveAttribute("title", file)
})

test("⋯ 新事件 adds an empty event at once, and keeps an unsaved one in the list", async ({
  page,
}) => {
  await open(page)
  await pushEvent(page, event({ picks: PICKS, path: "kept.json" }))
  const items = page.locator("[data-event-menu-popup] [data-menu]")
  await page.locator("[data-event-menu]").click()
  await expect(items).toHaveText([
    /^新事件.N$/,
    /^儲存.S$/,
    "匯出",
    "開啟已儲存…",
  ])
  await (await menuItem(page, "new")).click()
  await expect.poll(() => commandsOf(page, "new_event")).toHaveLength(1)
  await expect(page.locator("[data-modal=confirm]")).toHaveCount(0)
  await expect(panel(page).locator("[data-event-state]")).toHaveText("空白")
  // The saved event stays in the workspace; the new one is current.
  const rows = panel(page).locator("[data-event-row]")
  await expect(rows).toHaveCount(2)
  await expect(rows.nth(0)).toHaveAttribute("data-current", "false")
  await expect(rows.nth(1)).toHaveAttribute("data-current", "true")

  // Unsaved edits do not stop it either: nothing is discarded, so no dialog.
  await pushEvent(page, DIRTY)
  await expect(rows).toHaveCount(1)
  await expect(panel(page).locator("[data-event-state]")).toHaveText("未儲存")
  await (await menuItem(page, "new")).click()
  await expect.poll(() => commandsOf(page, "new_event")).toHaveLength(2)
  await expect(page.locator("[data-confirm]")).toHaveCount(0)
  await expect(panel(page).locator("[data-event-state]")).toHaveText("空白")
  await expect(rows).toHaveCount(2)
  await expect(rows.nth(0)).toHaveAttribute("data-dirty", "true")
  await expect(rows.nth(0)).toHaveAttribute("data-current", "false")
  expect(await commandsOf(page, "save_event")).toHaveLength(0)
})

test("⋯ 儲存 and 匯出 ▸ show the written path under the header, selectable", async ({
  page,
}) => {
  await open(page)
  const loaded = event({
    dirty: true,
    reference: reference(),
    scope: { t0: LIVE_T0, t1: LIVE_T1, channels: SCOPE_CHANNELS },
    picks: PICKS,
  })
  await pushEvent(page, loaded)
  const stem = `${utcName(Math.min(...PICKS.map((item) => item.time)))}_us7000qn1a`
  const dir = "/mock/QuakeNeko/events"

  await (await menuItem(page, "save")).click()
  await expect.poll(() => commandsOf(page, "save_event")).toHaveLength(1)
  const chip = panel(page).locator("[data-event-state]")
  await expect(chip).toHaveAttribute("data-event-state", "saved")
  await expect(chip).toContainText(`${stem}.json`)
  const saved = panel(page).locator("[data-event-message='event.saved']")
  await expect(saved).toHaveText(`已儲存：${dir}/${stem}.json`)
  await expect(saved).toHaveAttribute("data-failed", "false")
  // Under the header, not inside a section.
  expect(
    await saved.evaluate((node) => node.closest("[data-section]"))
  ).toBeNull()
  expect(await selectedText(page, saved)).toContain(`${dir}/${stem}.json`)

  for (const [format, label, extension] of [
    ["hypo71", "HYPO71", "hypo71"],
    ["quakeml", "QuakeML", "xml"],
    ["json", "JSON", "json"],
  ] as const) {
    await (await menuItem(page, "export")).hover()
    const choices = page.locator("[data-export]")
    await expect(choices).toHaveText(["HYPO71", "QuakeML", "JSON"])
    await page.locator(`[data-export=${format}]`).click()
    await expect
      .poll(async () => (await commandsOf(page, "export_event")).at(-1))
      .toEqual({ type: "export_event", format })
    const line = panel(page).locator("[data-event-message='event.exported']")
    await expect(line).toContainText(`${dir}/${stem}.${extension}`)
    expect(await selectedText(page, line)).toContain(
      `${dir}/${stem}.${extension}`
    )
    expect(label.length).toBeGreaterThan(0)
  }
})

test("⋯ 開啟已儲存… shows the saved list; opening a file sends at once, then shows its stations nearest first", async ({
  page,
}) => {
  await open(page)
  await pushStations(page)
  const path = "20261110T022300Z_us7000qzzz.json"
  const where = reference({ catalog_id: "us7000qzzz", lat: 23.39, lon: 121.3 })
  const stored: EventView = event({
    path,
    reference: where,
    scope: { t0: LIVE_T0 - 10, t1: LIVE_T1 + 10, channels: SCOPE_CHANNELS },
    picks: PICKS,
    origin: origin({ lat: 23.39, lon: 121.3 }),
    magnitudes: MAGNITUDES,
  })
  await page.evaluate(
    ({ path, view }) => {
      const engine = window.__QN_ENGINE as MockEngine | undefined
      engine?.saved.set(path, view)
      void engine?.event({ type: "list_saved_events" })
    },
    { path, view: stored }
  )
  await pushEvent(page, DIRTY)

  await page.locator("[data-left-panel] [data-panel-toggle]").click()
  await expect(page.locator("[data-left-panel]")).toHaveAttribute(
    "data-panel-collapsed",
    "true"
  )
  await (await menuItem(page, "open-saved")).click()
  await expect(page.locator("[data-left-panel]")).toHaveAttribute(
    "data-panel-collapsed",
    "false"
  )
  await expect(
    page.locator("[data-left-panel] [data-tab=events]")
  ).toHaveAttribute("aria-pressed", "true")
  const row = page.locator(`[data-saved='${path}']`)
  await expect(row).toBeVisible()

  const before = await mainView(page)
  // The current event is dirty, but opening discards nothing: no dialog.
  await row.click()
  await expect
    .poll(() => commandsOf(page, "open_event"))
    .toEqual([{ type: "open_event", path }])
  await expect(page.locator("[data-confirm]")).toHaveCount(0)
  expect(await commandsOf(page, "save_event")).toHaveLength(0)

  // The dirty event stays in the workspace next to the opened one.
  const rows = panel(page).locator("[data-event-row]")
  await expect(rows).toHaveCount(2)
  await expect(rows.nth(0)).toHaveAttribute("data-dirty", "true")
  await expect(rows.nth(1)).toHaveAttribute("data-current", "true")
  const chip = panel(page).locator("[data-event-state]")
  await expect(chip).toHaveAttribute("data-event-state", "saved")
  await expect(chip).toContainText(path)
  await expect(
    panel(page).locator("[data-event-message='event.opened']")
  ).toHaveText(`已開啟 ${path}`)
  await expect
    .poll(async () => (await mainView(page))?.rows)
    .toEqual(nearestFirst(where.lat, where.lon))
  expect(before?.rows).not.toEqual(nearestFirst(where.lat, where.lon))
  expect((await mainView(page))?.window).toEqual({
    kind: "fixed",
    t0: LIVE_T0 - 10,
    t1: LIVE_T1 + 10,
  })
  await expect(row).toHaveAttribute("data-current", "true")
})

test("the reference block shows the catalogue earthquake in the display zone", async ({
  page,
}) => {
  await open(page)
  await expect(panel(page).locator("[data-reference]")).toHaveCount(0)
  const time = 1_794_253_380
  await pushEvent(page, event({ reference: reference({ time }) }))
  const block = panel(page).locator("[data-reference]")
  await expect(block).toHaveText(
    `目錄參考 M4.6 · ${clock(time).slice(0, 8)} · 13 km SSE of Hualien City, Taiwan · 深 14 km`
  )
  await pushEvent(
    page,
    event({
      reference: reference({
        time,
        magnitude: null,
        depth_km: null,
        place: "Taiwan",
      }),
    })
  )
  await expect(block).toHaveText(
    `目錄參考 M— · ${clock(time).slice(0, 8)} · Taiwan`
  )
})

test("sections fold only when the user folds them, and stay folded after a reload", async ({
  page,
}) => {
  await open(page)
  const all = {
    events: "true",
    picks: "true",
    locate: "true",
    magnitude: "true",
  }
  expect(await openStates(page)).toEqual(all)

  const states: EventView[] = [
    event({ picks: PICKS }),
    event({ picks: PICKS, prerequisites: READY, origin: origin() }),
    event({
      picks: PICKS,
      prerequisites: READY,
      origin: origin(),
      magnitudes: MAGNITUDES,
    }),
    event({
      picks: PICKS,
      pending: "picking",
      progress: { stage: "picking", done: 1, total: 4, rows: [] },
      prerequisites: { locate: BUSY, autopick: BUSY, magnitudes: BUSY },
    }),
    event({
      picks: PICKS,
      pending: "locating",
      progress: { stage: "locating", done: 0, total: 0, rows: [] },
      prerequisites: { locate: BUSY, autopick: BUSY, magnitudes: BUSY },
    }),
    event({
      picks: PICKS,
      origin: origin(),
      pending: "magnitudes",
      progress: { stage: "magnitudes", done: 0, total: 0, rows: [] },
      prerequisites: { locate: BUSY, autopick: BUSY, magnitudes: BUSY },
    }),
    event({
      picks: PICKS,
      origin: origin(),
      origin_stale: true,
      message: {
        key: "event.auto_result",
        args: { events: "1", associated: "4", unassociated: "0" },
      },
    }),
    event({
      picks: PICKS,
      current_id: "e2",
      events: [eventItem("e1", 1, { dirty: true, n_picks: 3 })],
    }),
  ]
  for (const state of states) {
    await pushEvent(page, state)
    expect(await openStates(page)).toEqual(all)
  }

  await page.locator("[data-section-header=events]").click()
  await page.locator("[data-section-header=picks]").click()
  await page.locator("[data-section-header=magnitude]").click()
  const folded = {
    events: "false",
    picks: "false",
    locate: "true",
    magnitude: "false",
  }
  expect(await openStates(page)).toEqual(folded)
  for (const state of states) {
    await pushEvent(page, state)
    expect(await openStates(page)).toEqual(folded)
  }
  // Folded headers keep their summaries.
  await pushEvent(
    page,
    event({ picks: PICKS, origin: origin(), magnitudes: MAGNITUDES })
  )
  await expect(
    section(page, "events").locator("[data-section-summary]")
  ).toHaveText("1 個事件")
  await expect(
    section(page, "picks").locator("[data-section-summary]")
  ).toHaveText("4 筆 · 3 站")
  await expect(
    section(page, "magnitude").locator("[data-section-summary]")
  ).toHaveText("ML 4.5")
  await page.locator("[data-section-header=locate]").click()
  await expect(
    section(page, "locate").locator("[data-section-summary]")
  ).toHaveText("23.95 N 121.60 E · 深 14.6 km · B")
  expect((await persisted(page)).eventPanel?.open).toEqual({
    events: false,
    picks: false,
    locate: false,
    magnitude: false,
  })

  await page.locator("[data-section-header=locate]").click()
  await page.reload()
  await expect(panel(page)).toBeVisible()
  expect(await openStates(page)).toEqual(folded)
})

test("at most one action is solid accent: the suggested next step", async ({
  page,
}) => {
  await open(page)
  expect(await primaryActions(page)).toEqual(["autopick"])
  const accent = await accentColor(page)
  expect(
    await page
      .locator("[data-action=autopick]")
      .evaluate((node) => getComputedStyle(node).backgroundColor)
  ).toBe(accent)

  const cases: [string, EventView, string[]][] = [
    ["empty", event(), ["autopick"]],
    [
      "picks, cannot locate yet",
      event({
        picks: PICKS.slice(0, 2),
        prerequisites: {
          locate: {
            key: "event.need_picks",
            args: { picks: "2", stations: "1" },
          },
          autopick: null,
          magnitudes: { key: "event.locate_first", args: {} },
        },
      }),
      [],
    ],
    [
      "picks, can locate",
      event({
        picks: PICKS,
        prerequisites: {
          locate: null,
          autopick: null,
          magnitudes: { key: "event.locate_first", args: {} },
        },
      }),
      ["locate"],
    ],
    [
      "located",
      event({ picks: PICKS, prerequisites: READY, origin: origin() }),
      ["magnitude"],
    ],
    [
      "located, stale",
      event({
        picks: PICKS,
        prerequisites: READY,
        origin: origin(),
        origin_stale: true,
      }),
      ["relocate"],
    ],
    [
      "magnitudes current",
      event({
        picks: PICKS,
        prerequisites: READY,
        origin: origin(),
        magnitudes: MAGNITUDES,
      }),
      [],
    ],
    [
      "magnitudes stale",
      event({
        picks: PICKS,
        prerequisites: READY,
        origin: origin(),
        magnitudes: MAGNITUDES,
        magnitudes_stale: true,
      }),
      ["magnitude"],
    ],
  ]
  for (const [name, state, expected] of cases) {
    await pushEvent(page, state)
    await expect
      .poll(() => primaryActions(page), { message: name })
      .toEqual(expected)
  }
  // The locate button itself is not solid while the banner offers 重新定位.
  await pushEvent(page, cases[4]?.[1] ?? event())
  await expect(page.locator("[data-action=locate]")).not.toHaveAttribute(
    "data-primary",
    ""
  )
})

test("locate remembers the model, shows station terms for models that have them, and builds 3-D tables inline", async ({
  page,
}) => {
  await open(page)
  await pushEvent(page, event({ picks: PICKS, prerequisites: READY }))
  const model = page.locator("[data-choice=model]")
  const terms = page.locator("[data-station-terms]")
  const locate = page.locator("[data-action=locate]")
  const choose = async (value: string) => {
    await model.click()
    await page.locator(`[data-choice-item=${value}]`).click()
    await expect(model).toHaveAttribute("data-value", value)
  }
  await expect(model).toHaveText("Taiwan H14 1-D")
  await expect(terms).toBeChecked()
  await expect(page.locator("[data-tables]")).toHaveCount(0)
  await locate.click()
  await terms.uncheck()
  await locate.click()

  await choose("taiwan_1d")
  await expect(terms).toHaveCount(0)
  await locate.click()
  await choose("swarm_default")
  await expect(terms).toHaveCount(0)
  await expect(page.locator("[data-tables]")).toHaveCount(0)
  await locate.click()

  await choose("tw_ps_h14")
  await expect(terms).toBeVisible()
  await expect(terms).not.toBeChecked()
  await terms.check()
  const tables = page.locator("[data-tables]")
  await expect(tables).toContainText("尚未建立走時表，定位會以 1-D 模型代替")
  const build = page.locator("[data-action=build-tables]")
  await expect(build).toHaveText("建立")
  await build.click()
  await expect.poll(() => commandsOf(page, "build_tables3d")).toHaveLength(1)
  await expect(tables).toContainText("走時表 0/5 站完成")
  await expect(build).toBeDisabled()
  await locate.click()

  expect(await commandsOf(page, "locate")).toEqual([
    { type: "locate", model: "taiwan_h14_1d", station_terms: true },
    { type: "locate", model: "taiwan_h14_1d", station_terms: false },
    { type: "locate", model: "taiwan_1d", station_terms: false },
    { type: "locate", model: "swarm_default", station_terms: false },
    { type: "locate", model: "tw_ps_h14", station_terms: true },
  ])
  expect((await persisted(page)).prefs).toMatchObject({
    model: "tw_ps_h14",
    stationTerms: true,
  })

  await pushEvent(
    page,
    event({
      picks: PICKS,
      prerequisites: READY,
      tables: { requested: 8, ready: 6, pending: 0, building: 0, failed: 2 },
    })
  )
  await expect(tables).toContainText("走時表 6/8 站完成")
  const failed = tables.locator(".text-danger")
  await expect(failed).toContainText("2 站建立失敗")
  expect(await failed.evaluate((node) => getComputedStyle(node).color)).toBe(
    await dangerColor(page)
  )
  await expect(build).toBeEnabled()

  await page.reload()
  await pushEvent(page, event({ picks: PICKS, prerequisites: READY }))
  await expect(model).toHaveAttribute("data-value", "tw_ps_h14")
  await expect(terms).toBeChecked()
})

test("stale banners: 挑選已變更 offers 重新定位, and stale magnitudes are flagged", async ({
  page,
}) => {
  await open(page)
  const located = event({
    picks: PICKS,
    prerequisites: READY,
    origin: origin(),
    magnitudes: MAGNITUDES,
  })
  await pushEvent(page, located)
  await expect(page.locator(BANNERS)).toHaveCount(0)
  await expect(page.locator("[data-origin]")).toHaveAttribute(
    "data-stale",
    "false"
  )

  await pushEvent(page, {
    ...located,
    origin_stale: true,
    magnitudes_stale: true,
  })
  const banner = page.locator("[data-stale=origin]")
  await expect(banner).toContainText("挑選已變更，結果可能過時")
  await expect(banner.locator("[data-action=relocate]")).toHaveText("重新定位")
  await expect(page.locator("[data-origin]")).toHaveAttribute(
    "data-stale",
    "true"
  )
  await expect(page.locator("[data-stale=magnitudes]")).toHaveText(
    "震源或挑選已變更，規模可能過時"
  )
  await expect(
    section(page, "magnitude").locator("[data-stale=magnitudes]")
  ).toHaveCount(1)
  await banner.locator("[data-action=relocate]").click()
  await expect
    .poll(() => commandsOf(page, "locate"))
    .toEqual([{ type: "locate", model: "taiwan_h14_1d", station_terms: true }])

  // A flag without a result shows no banner.
  await pushEvent(
    page,
    event({ picks: PICKS, origin_stale: true, magnitudes_stale: true })
  )
  await expect(page.locator(BANNERS)).toHaveCount(0)
})

test("an unreliable location is flagged in the danger colour", async ({
  page,
}) => {
  await open(page)
  const warning = page.locator("[data-origin-warning]")
  await pushEvent(page, event({ picks: PICKS, origin: origin() }))
  await expect(warning).toHaveCount(0)
  await pushEvent(
    page,
    event({ picks: PICKS, origin: origin({ unreliable: true, rms: 3.4 }) })
  )
  await expect(warning).toHaveText("定位不可靠：RMS 過大")
  expect(await warning.evaluate((node) => getComputedStyle(node).color)).toBe(
    await dangerColor(page)
  )
  await pushEvent(
    page,
    event({
      picks: PICKS,
      origin: origin({
        unreliable: true,
        rms: 0.3,
        erh_km: null,
        erz_km: null,
      }),
    })
  )
  await expect(warning).toHaveText("定位不可靠：誤差無法求出")
  await expect(page.locator("[data-origin]")).toContainText("—")
})

test("origin, pick and arrival times are in the display zone", async ({
  page,
}) => {
  const originTime = LIVE_T0 + 8.007
  const located = event({
    picks: PICKS,
    origin: origin({ time: originTime, arrivals: ARRIVALS }),
  })
  const check = async (offset: number, zone: string) => {
    await pushEvent(page, located)
    await expect(page.locator("[data-origin]")).toContainText(
      `${clock(originTime, offset)} ${zone}`
    )
    const arrivals = page.locator("[data-arrivals] tbody tr")
    await expect(arrivals).toHaveCount(3)
    await expect(arrivals.nth(0)).toContainText(
      clock(PICKS[0]?.time ?? 0, offset)
    )
    await expect(arrivals.nth(1)).toContainText(
      clock(PICKS[1]?.time ?? 0, offset)
    )
    await expect(arrivals.nth(2)).toContainText(
      clock(PICKS[2]?.time ?? 0, offset)
    )
    await expect(pickRow(page, "TW.NACB", "P")).toContainText(
      clock(PICKS[0]?.time ?? 0, offset)
    )
  }
  await open(page)
  await check(8 * 3600, "UTC+8")
  const arrivals = page.locator("[data-arrivals] tbody tr")
  await expect(arrivals.nth(0)).toContainText("NACBZ")
  await expect(arrivals.nth(0)).toContainText("24.1")
  await expect(arrivals.nth(0)).toContainText("+0.21")
  await expect(arrivals.nth(1)).toContainText("−0.18")
  await expect(arrivals.nth(2)).toHaveAttribute("data-used", "false")
  await expect(arrivals.nth(2)).toContainText("—")

  await page.evaluate(() => localStorage.setItem("timezone", "utc"))
  await page.reload()
  await expect(panel(page)).toBeVisible()
  await check(0, "UTC")
})

test("the engine's message stays under the section it concerns until the next one", async ({
  page,
}) => {
  await open(page)
  const base = { picks: PICKS, prerequisites: READY, origin: origin() }
  await pushEvent(
    page,
    event({
      ...base,
      message: {
        key: "event.auto_result",
        args: { events: "2", associated: "4", unassociated: "3" },
      },
    })
  )
  const kept = section(page, "picks").locator(
    "[data-event-message='event.auto_result']"
  )
  await expect(kept).toHaveText("2 個事件 · 4 筆已關聯 · 3 筆未關聯")
  await page.waitForTimeout(3500)
  await expect(kept).toBeVisible()

  // The other auto-pick results also go under 挑選.
  for (const [key, args, text] of [
    [
      "event.auto_result_missing",
      {
        events: "1",
        associated: "5",
        unassociated: "0",
        channels: "TW.KMNB..BHZ",
      },
      "1 個事件 · 5 筆已關聯 · 0 筆未關聯；這些頻道沒有資料：TW.KMNB..BHZ",
    ],
    [
      "event.no_earthquake",
      { rejected: "3" },
      "此時段未偵測到地震（3 筆挑選未關聯）",
    ],
  ] as const) {
    await pushEvent(page, event({ ...base, message: { key, args } }))
    await expect(
      section(page, "picks").locator(`[data-event-message='${key}']`)
    ).toHaveText(text)
  }
  await pushEvent(
    page,
    event({
      ...base,
      message: {
        key: "event.auto_result",
        args: { events: "2", associated: "4", unassociated: "3" },
      },
    })
  )
  await expect(kept).toBeVisible()

  await pushEvent(
    page,
    event({ ...base, message: { key: "event.fallback_1d", args: {} } })
  )
  await expect(kept).toHaveCount(0)
  await expect(
    section(page, "locate").locator("[data-event-message='event.fallback_1d']")
  ).toHaveText("3-D 走時表尚未就緒，這次以 1-D 模型定位")

  await pushEvent(
    page,
    event({ ...base, message: { key: "event.no_magnitude", args: {} } })
  )
  const none = section(page, "magnitude").locator(
    "[data-event-message='event.no_magnitude']"
  )
  await expect(none).toHaveAttribute("data-failed", "true")
  expect(await none.evaluate((node) => getComputedStyle(node).color)).toBe(
    await dangerColor(page)
  )

  // A message that names no section goes under the last action's section.
  const error = { key: "event.error", args: { text: "boom" } }
  await page.locator("[data-action=locate]").click()
  await pushEvent(page, event({ ...base, message: error }))
  await expect(
    section(page, "locate").locator("[data-event-message='event.error']")
  ).toHaveText("發生錯誤：boom")
  await page.locator("[data-action=magnitude]").click()
  await pushEvent(
    page,
    event({ ...base, message: { ...error, args: { text: "bang" } } })
  )
  await expect(
    section(page, "magnitude").locator("[data-event-message='event.error']")
  ).toHaveText("發生錯誤：bang")
  await expect(
    section(page, "locate").locator("[data-event-message]")
  ).toHaveCount(0)

  await pushEvent(page, event({ ...base, message: null }))
  await expect(panel(page).locator("[data-event-message]")).toHaveCount(0)
})

test("a running job spins its action, gives the others a reason, and locks edits", async ({
  page,
}) => {
  await open(page)
  const job = (pending: string) =>
    event({
      picks: PICKS,
      origin: origin(),
      pending,
      progress: { stage: pending, done: 0, total: 0, rows: [] },
      prerequisites: { locate: BUSY, autopick: BUSY, magnitudes: BUSY },
    })

  await pushEvent(page, job("picking"))
  await expect(page.locator("[data-action=autopick]")).toHaveAttribute(
    "data-running",
    ""
  )
  await expect(page.locator("[data-action=autopick]")).toBeDisabled()
  await expect(page.locator("[data-disabled-reason=autopick]")).toHaveCount(0)
  for (const id of ["locate", "magnitude"]) {
    await expect(page.locator(`[data-action=${id}]`)).toBeDisabled()
    await expect(page.locator(`[data-disabled-reason=${id}]`)).toHaveText(
      "請等目前的步驟完成"
    )
  }
  const row = pickRow(page, "TW.NACB", "P")
  await expect(row.locator("[data-polarity]")).toBeDisabled()
  await expect(row.locator("[data-weight]")).toBeDisabled()
  await expect(row.locator("[data-pick-delete]")).toBeDisabled()
  await expect(page.locator("[data-action=undo]")).toBeDisabled()
  await expect(page.locator("[data-action=redo]")).toBeDisabled()
  // A new event cancels the job (the engine's rule): it stays enabled.
  await expect(page.locator("[data-action=new-event]")).toBeEnabled()
  await expect(page.locator("[data-action=new-event]")).toHaveAttribute(
    "title",
    /^新事件/
  )
  await expect(page.locator("[data-choice=method]")).toBeDisabled()
  await expect(page.locator("[data-choice=model]")).toBeDisabled()
  await expect(page.locator("[data-station-terms]")).toBeDisabled()
  for (const id of ["save", "export"]) {
    await expect(await menuItem(page, id)).toHaveAttribute("data-disabled", "")
  }
  await expect(await menuItem(page, "new")).not.toHaveAttribute(
    "data-disabled",
    ""
  )
  await page.keyboard.press("Escape")

  await pushEvent(page, job("locating"))
  await expect(page.locator("[data-action=locate]")).toHaveAttribute(
    "data-running",
    ""
  )
  await expect(page.locator("[data-action=autopick]")).not.toHaveAttribute(
    "data-running",
    ""
  )
  await expect(page.locator("[data-disabled-reason=autopick]")).toHaveText(
    "請等目前的步驟完成"
  )
  await expect(page.locator("[data-disabled-reason=locate]")).toHaveCount(0)

  await pushEvent(page, job("magnitudes"))
  await expect(page.locator("[data-action=magnitude]")).toHaveAttribute(
    "data-running",
    ""
  )
  await expect(page.locator("[data-disabled-reason=magnitude]")).toHaveCount(0)

  await pushEvent(
    page,
    event({ picks: PICKS, prerequisites: READY, origin: origin() })
  )
  await expect(page.locator("[data-running]")).toHaveCount(0)
  await expect(row.locator("[data-polarity]")).toBeEnabled()
  await expect(page.locator("[data-action=undo]")).toBeEnabled()
  await expect(page.locator("[data-action=locate]")).toBeEnabled()
})

test("a catalogue event opened from 目錄 shows its stations' verticals nearest first, once", async ({
  page,
}) => {
  await open(page)
  await pushStations(page)
  const where = reference({ lat: 23.96, lon: 121.61 })
  const west = reference({ catalog_id: "us7000west", lat: 24.4, lon: 118.5 })
  const scope = { t0: LIVE_T0, t1: LIVE_T1, channels: SCOPE_CHANNELS }
  await pushCatalog(
    page,
    [where, west].map((item) => ({
      id: item.catalog_id,
      time: item.time,
      lat: item.lat,
      lon: item.lon,
      depth_km: item.depth_km,
      magnitude: item.magnitude,
      mag_type: item.mag_type,
      place: item.place,
    }))
  )
  await page.locator("[data-left-panel] [data-tab=events]").click()
  const before = SPOTS.slice(0, 8).map((item) => nslcOf(item.sta))
  await expect.poll(async () => (await mainView(page))?.rows).toEqual(before)
  const expected = nearestFirst(where.lat, where.lon)
  expect(expected).not.toEqual(before)

  await page.locator(`[data-catalog='${where.catalog_id}']`).click()
  await expect
    .poll(() => commandsOf(page, "load_catalog_event"))
    .toEqual([{ type: "load_catalog_event", id: where.catalog_id }])
  // The wave pane waits for the engine's answer.
  await page.waitForTimeout(200)
  expect((await mainView(page))?.rows).toEqual(before)
  await pushEvent(page, event({ reference: where, scope }))
  await expect.poll(async () => (await mainView(page))?.rows).toEqual(expected)
  expect((await mainView(page))?.window).toEqual({
    kind: "fixed",
    t0: LIVE_T0,
    t1: LIVE_T1,
  })

  // The user removes a row; edits, saves and job results leave the rows alone.
  const label = page.locator("[data-row='TW.NACB..BHZ']")
  await label.hover()
  await label.locator("[data-row-remove]").click()
  const edited = expected.filter((row) => row !== "TW.NACB..BHZ")
  await expect.poll(async () => (await mainView(page))?.rows).toEqual(edited)
  const wider = { ...scope, t0: LIVE_T0 - 60, t1: LIVE_T1 + 120 }
  const saved = { reference: where, scope: wider, picks: PICKS }
  for (const next of [
    event({ ...saved, revision: 2, dirty: true }),
    event({
      ...saved,
      revision: 3,
      path: "x.json",
      message: { key: "event.saved", args: { path: "/mock/x.json" } },
    }),
    event({ ...saved, revision: 4, origin: origin(), path: "x.json" }),
    // A view that merely names another earthquake (another workspace event
    // selected) does not move the wave pane either: only an open does.
    event({
      revision: 5,
      current_id: "e2",
      events: [eventItem("e1", 1, { reference: where.catalog_id })],
      reference: west,
      scope,
    }),
  ]) {
    await pushEvent(page, next)
    await page.waitForTimeout(200)
    expect((await mainView(page))?.rows).toEqual(edited)
    expect((await mainView(page))?.window).toEqual({
      kind: "fixed",
      t0: LIVE_T0,
      t1: LIVE_T1,
    })
  }

  // Opening a catalogue earthquake replaces them again once the engine has
  // answered with it as the current event (here it selects the event that
  // already has it).
  await page.locator(`[data-catalog='${west.catalog_id}']`).click()
  await expect
    .poll(async () => (await commandsOf(page, "load_catalog_event")).length)
    .toBe(2)
  expect((await commandsOf(page, "load_catalog_event"))[1]).toEqual({
    type: "load_catalog_event",
    id: west.catalog_id,
  })
  await pushEvent(
    page,
    event({
      revision: 6,
      current_id: "e2",
      events: [eventItem("e1", 1, { reference: where.catalog_id })],
      reference: west,
      scope,
    })
  )
  await expect
    .poll(async () => (await mainView(page))?.rows)
    .toEqual(nearestFirst(west.lat, west.lon))
  expect((await mainView(page))?.rows[0]).toBe("TW.KMNB..BHZ")
})

for (const item of SIZES) {
  test(`event panel fits ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await open(page, {
      size: { width: item.width, height: item.height },
      theme: item.theme,
    })
    await pushEvent(
      page,
      event({
        dirty: true,
        path: "20261110T022251Z_us7000qn1a.json",
        reference: reference(),
        picks: PICKS,
        prerequisites: READY,
        origin: origin({ arrivals: ARRIVALS, unreliable: true, rms: 3.2 }),
        origin_stale: true,
        magnitudes: MAGNITUDES,
        magnitudes_stale: true,
        message: {
          key: "event.auto_result",
          args: { events: "2", associated: "4", unassociated: "3" },
        },
      })
    )
    await expect(page.locator(BANNERS)).toHaveCount(2)
    await expect(page.locator("[data-arrivals] tbody tr")).toHaveCount(3)
    await expect(page.locator("[data-magnitudes] tbody tr")).toHaveCount(2)
    await page.screenshot({ path: `${shots}/${item.width}-${item.theme}.png` })
    await assertLayout(page)
  })
}
