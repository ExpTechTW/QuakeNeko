import { mkdirSync } from "node:fs"
import { isDeepStrictEqual } from "node:util"

import { expect, test, type Locator, type Page } from "@playwright/test"

import type {
  EventCommand,
  EventView,
  MockEngine,
} from "../src/engine/client.ts"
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
  notice,
  nslcOf,
  openApp,
  origin,
  pick,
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
import {
  expectMapCentre,
  showEventDetails,
  showEventGroup,
} from "./helpers-shell.ts"
import { assertLayout } from "./overlap.ts"
import {
  seedStore,
  settingsSent,
  storedSettings,
  storeSettings,
} from "./helpers-prefs.ts"

/**
 * The manual window's review inspector (src/panes/EventPane.tsx), the
 * confirm-discard modal, and the engine contract as the page sees it: header
 * chip, ⋯ menu (new, save, export, open saved), the message banner above the
 * numbered sections (1 摘要 · 2 規模 · 3 挑選 · 4 定位, then the event lists),
 * the origin card with its reference line and stale banners, the locate
 * settings, running jobs, and the event load that replaces the wave rows.
 * e2e/inspector.spec.ts covers the sections' order, the one column and the folds.
 *
 * Picks are edited, events listed and locating runs by itself in the manual
 * window only (79ac7c9, 1853d34); the live window has no tabs: its 事件
 * column shows an opened event read only on its summary card
 * (src/panes/EventSummaryCard.tsx), the same cards under its ▸ 詳情.
 */

const shots = shotsDir("shots-event")
/** The stale banners (the origin block also carries `data-stale`, as true or false). */
const BANNERS = "[data-stale=origin], [data-stale=magnitudes]"

const PICKS = [
  pick("TW.NACB..BHZ", "P", LIVE_T0 + 12.345, { polarity: "up" }),
  pick("TW.NACB..BHN", "S", LIVE_T0 + 19.5, { weight: 2, source: "Automatic" }),
  pick("TW.YULB..BHZ", "P", LIVE_T0 + 14.2, {
    polarity: "down",
    weight: 1,
    source: "Automatic",
  }),
  pick("IU.TATO.00.BHZ", "P", LIVE_T0 + 16.75, { source: "Automatic" }),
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

/** The live window on a 120 s span. */
async function open(page: Page, options: OpenOptions = {}) {
  await openApp(page, { query: "span=120", ...options })
}

/**
 * The manual window (`?mode=manual`), where events are edited. It shows no
 * rows until a file is loaded: this loads one over the live frame's window
 * with the eight BHZ channels, so the wave pane has rows and the toolbar
 * offers 自動挑選, then unfolds the right column (folded until the user
 * opens it), the review inspector.
 */
async function openManual(page: Page, options: OpenOptions = {}) {
  await openApp(page, {
    ...options,
    query: ["mode=manual", options.query].filter(Boolean).join("&"),
  })
  await expect(page.locator("[data-manual-empty]")).toBeVisible()
  const channels = SPOTS.slice(0, 8).map((item) => ({
    net: item.net,
    sta: item.sta,
    loc: item.loc,
    cha: "BHZ",
  }))
  await notice(page, {
    type: "mseed_loaded",
    mseed: {
      files: ["e2e.mseed"],
      channels,
      t0: LIVE_T0,
      t1: LIVE_T1,
      traces: channels.length,
    },
  })
  await expect(page.locator("[data-row='TW.NACB..BHZ']").first()).toBeVisible()
  const column = panel(page)
  if ((await column.getAttribute("data-panel-collapsed")) === "true") {
    await column.locator("[data-event-toggle]").click()
  }
  await expect(column).toHaveAttribute("data-panel-collapsed", "false")
  await expect(inspector(page)).toBeVisible()
}

function panel(page: Page): Locator {
  return page.locator("[data-event-panel]")
}

/** The review inspector: the manual window's right column, no tabs. */
function inspector(page: Page): Locator {
  return panel(page).locator("[data-review-inspector]")
}

type SectionId = "summary" | "picks" | "locate" | "magnitude"

const SECTIONS: SectionId[] = ["summary", "magnitude", "picks", "locate"]

/** A numbered section of the inspector: 1 摘要, 3 挑選, 4 定位 or 2 規模. */
function section(page: Page, id: SectionId): Locator {
  return panel(page).locator(`[data-review-section=${id}]`)
}

/**
 * Unfolds a section of the inspector. They start open and fold only on the
 * user's click, so this clicks only when a test folded it.
 */
async function showSection(page: Page, id: SectionId) {
  const part = section(page, id)
  if ((await part.getAttribute("data-open")) !== "true") {
    await part.locator("[data-review-toggle]").click()
  }
  await expect(part).toHaveAttribute("data-open", "true")
}

/** The inspector's event lists: 清單, 本次偵測, 目錄 and 已儲存 (folded at first). */
function lists(page: Page): Locator {
  return panel(page).locator("[data-review-events]")
}

/** Unfolds the event lists, which start folded under the sections. */
async function showLists(page: Page) {
  const part = lists(page)
  if ((await part.getAttribute("data-open")) !== "true") {
    await part.locator("[data-review-toggle]").click()
  }
  await expect(part).toHaveAttribute("data-open", "true")
}

/** 清單, the workspace's events: there with two events or unassociated picks. */
function eventList(page: Page): Locator {
  return panel(page).locator("[data-review-event-list]")
}

/** A row of the 挑選 table, by station (`NET.STA`) and phase. */
function pickRow(page: Page, station: string, phase: "P" | "S"): Locator {
  return page.locator(
    `[data-pick-row][data-station='${station}'][data-phase=${phase}]`
  )
}

/** Opens a folded section of the inspector's event lists (目錄 or 已儲存). */
async function unfold(page: Page, id: "catalog" | "saved"): Promise<Locator> {
  const part = panel(page).locator(`[data-section=${id}]`)
  await expect(part).toHaveAttribute("data-open", "false")
  await part.locator("button[aria-expanded]").click()
  await expect(part).toHaveAttribute("data-open", "true")
  return part
}

/**
 * The `data-action` of every button filled with the accent in the wave
 * toolbar and the inspector.
 */
async function solidActions(page: Page): Promise<string[]> {
  const accent = await accentColor(page)
  return page
    .locator(
      "[data-wave-toolbar] [data-slot=button], [data-event-panel] [data-slot=button]"
    )
    .evaluateAll(
      (nodes, fill) =>
        nodes
          .filter((node) => getComputedStyle(node).backgroundColor === fill)
          .map((node) => node.getAttribute("data-action") ?? ""),
      accent
    )
}

/** The last `locate` the page sent. */
async function lastLocate(page: Page) {
  return (await commandsOf(page, "locate")).at(-1)
}

/**
 * How long the review desk waits after the last change of the locate inputs
 * before it locates by itself (`LOCATE_SETTLE_MS`, src/event/autoLocate.ts).
 */
const SETTLE_MS = 5_000

/**
 * Jumps the page clock (installed with `page.clock.install()` before the
 * page opens) over the automatic locate's settle until `expected` is the
 * last `locate` sent: no real 5 s waits.
 */
async function settledLocate(page: Page, expected: EventCommand) {
  await expect
    .poll(async () => {
      const last = await lastLocate(page)
      if (!isDeepStrictEqual(last, expected)) {
        await page.clock.fastForward(SETTLE_MS)
      }
      return last
    })
    .toEqual(expected)
}

/**
 * Stops the page clock where it is: timers, the automatic locate's and its
 * countdown's included, run only with `page.clock.runFor`.
 *
 * The installed clock keeps running until it is paused, and `pauseAt`
 * refuses a time it has already passed, so it aims a few milliseconds
 * ahead of the page's clock and reads the clock again when the round trip
 * took longer than that.
 */
async function pauseClock(page: Page) {
  for (let attempt = 1; ; attempt += 1) {
    const now = await page.evaluate(() => Date.now())
    try {
      await page.clock.pauseAt(now + PAUSE_AHEAD_MS)
      return
    } catch (error) {
      const passed = String(error).includes("Cannot fast-forward to the past")
      if (!passed || attempt >= PAUSE_ATTEMPTS) throw error
    }
  }
}

/** How far ahead of the page's clock {@link pauseClock} pauses it. */
const PAUSE_AHEAD_MS = 5
/** How often {@link pauseClock} tries before it gives up. */
const PAUSE_ATTEMPTS = 5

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
  await openManual(page)
  const chip = panel(page).locator("[data-event-state]")
  // Before the engine's first event the panel still shows an empty event,
  // its 3 挑選 with the getting-started hint.
  await expect(chip).toHaveAttribute("data-event-state", "empty")
  await expect(chip).toHaveText("空白")
  await expect(section(page, "picks")).toHaveAttribute("data-open", "true")
  await expect(
    section(page, "picks").locator("[data-picks-empty]")
  ).toBeVisible()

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
  await openManual(page)
  await pushEvent(page, event({ picks: PICKS, path: "kept.json" }))
  const items = page.locator("[data-event-menu-popup] [data-menu]")
  await page.locator("[data-event-menu]").click()
  await expect(items).toHaveText([
    /^新事件.N$/,
    /^儲存.S$/,
    "匯出",
    "分享定位圖片…",
    "海嘯模擬…",
    "開啟已儲存…",
    "移除事件（挑選改為未關聯）",
    "移除事件與挑選",
    "清空工作區",
  ])
  await (await menuItem(page, "new")).click()
  await expect.poll(() => commandsOf(page, "new_event")).toHaveLength(1)
  await expect(page.locator("[data-modal=confirm]")).toHaveCount(0)
  await expect(panel(page).locator("[data-event-state]")).toHaveText("空白")
  // The saved event stays in the workspace; the new one is current. 清單,
  // in the event lists under the sections, lists them once there is more
  // than one.
  await showLists(page)
  await expect(eventList(page)).toBeVisible()
  const rows = panel(page).locator("[data-event-row]")
  await expect(rows).toHaveCount(2)
  await expect(rows.nth(0)).toHaveAttribute("data-current", "false")
  await expect(rows.nth(1)).toHaveAttribute("data-current", "true")

  // Unsaved edits do not stop it either: nothing is discarded, so no dialog.
  await pushEvent(page, DIRTY)
  await expect(eventList(page)).toHaveCount(0)
  await expect(panel(page).locator("[data-event-state]")).toHaveText("未儲存")
  await (await menuItem(page, "new")).click()
  await expect.poll(() => commandsOf(page, "new_event")).toHaveLength(2)
  await expect(page.locator("[data-confirm]")).toHaveCount(0)
  await expect(panel(page).locator("[data-event-state]")).toHaveText("空白")
  await expect(eventList(page)).toBeVisible()
  await expect(rows).toHaveCount(2)
  await expect(rows.nth(0)).toHaveAttribute("data-dirty", "true")
  await expect(rows.nth(0)).toHaveAttribute("data-current", "false")
  expect(await commandsOf(page, "save_event")).toHaveLength(0)
})

test("the live card's ⋯ 儲存 and 匯出 ▸ show the written path on the card, selectable", async ({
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
  await showEventDetails(page)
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
  // On the summary card above its details, so it shows folded or not.
  expect(
    await saved.evaluate((node) => {
      const card = document.querySelector("[data-event-summary]")
      const details = document.querySelector("[data-event-details]")
      return card !== null &&
        details !== null &&
        card.contains(node) &&
        !details.contains(node)
        ? Boolean(
            node.compareDocumentPosition(details) &
            Node.DOCUMENT_POSITION_FOLLOWING
          )
        : false
    })
  ).toBe(true)
  expect(await selectedText(page, saved)).toContain(`${dir}/${stem}.json`)

  for (const [format, extension] of [
    ["hypo71", "hypo71"],
    ["quakeml", "xml"],
    ["json", "json"],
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
  }
})

test("⋯ 開啟已儲存… shows the saved list; opening a file sends at once, then shows its stations nearest first", async ({
  page,
}) => {
  await openManual(page)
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

  // The saved list is in the inspector's event lists, section 已儲存 (folded
  // until the user opens it). The lists start folded; the menu item unfolds
  // them: the user asked for them.
  await expect(lists(page)).toHaveAttribute("data-open", "false")
  await (await menuItem(page, "open-saved")).click()
  await expect(panel(page)).toHaveAttribute("data-panel-collapsed", "false")
  await expect(lists(page)).toHaveAttribute("data-open", "true")
  await unfold(page, "saved")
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
  await expect(eventList(page)).toBeVisible()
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
  // The lists stayed as they were, 已儲存 open: the opened file is current.
  await expect(panel(page).locator("[data-section=saved]")).toHaveAttribute(
    "data-open",
    "true"
  )
  await expect(row).toHaveAttribute("data-current", "true")
})

test("the reference block shows the catalogue earthquake in the display zone", async ({
  page,
}) => {
  await open(page)
  // The block is the last line of the origin card.
  const located = { picks: PICKS, origin: origin() }
  await pushEvent(page, event(located))
  await showEventDetails(page)
  await expect(panel(page).locator("[data-origin-hero]")).toBeVisible()
  await expect(panel(page).locator("[data-reference]")).toHaveCount(0)
  const time = 1_794_253_380
  await pushEvent(page, event({ ...located, reference: reference({ time }) }))
  const block = panel(page).locator("[data-origin-hero] [data-reference]")
  await expect(block).toHaveText(
    `目錄參考 mb 4.6 · ${clock(time).slice(0, 8)} · 13 km SSE of Hualien City, Taiwan · 深 14 km`
  )
  await pushEvent(
    page,
    event({
      ...located,
      reference: reference({
        time,
        magnitude: null,
        depth_km: null,
        place: "Taiwan",
      }),
    })
  )
  await expect(block).toHaveText(
    `目錄參考 — · ${clock(time).slice(0, 8)} · Taiwan`
  )
})

// The live 事件 column shows a summary card for a loaded catalogue
// earthquake (reference only), and its ▸ 詳情 the event pane's read-only
// cards. EventPane used to return its guide before its useState, so the
// first origin or pick threw "Rendered more hooks than during the previous
// render" and unmounted the app (an empty #root); the card must survive the
// same turns.
test("the live summary card survives a loaded catalogue earthquake turning into a located event", async ({
  page,
}) => {
  const errors: string[] = []
  page.on("pageerror", (error) => errors.push(error.message))
  await open(page)
  const card = panel(page).locator("[data-event-summary]")
  await pushEvent(page, event({ reference: reference() }))
  await expect(card).toHaveAttribute("data-source", "catalog")
  await showEventDetails(page)
  await expect(panel(page).locator("[data-event-details]")).toBeVisible()
  await expect(panel(page).locator("[data-origin-hero]")).toHaveCount(0)
  await pushEvent(
    page,
    event({ picks: PICKS, origin: origin(), reference: reference() })
  )
  await expect(
    panel(page).locator("[data-origin-hero] [data-reference]")
  ).toBeVisible()
  await expect(panel(page).locator("[data-event-overview]")).toBeVisible()
  // And back: another catalogue earthquake, not located yet.
  await pushEvent(
    page,
    event({ reference: reference({ catalog_id: "us7000west" }) })
  )
  await expect(card).toBeVisible()
  await expect(panel(page).locator("[data-event-details]")).toBeVisible()
  await expect(panel(page).locator("[data-origin-hero]")).toHaveCount(0)
  // Picks without an origin: the picks card lists them, the arrivals card
  // waits for a location.
  await pushEvent(
    page,
    event({ picks: PICKS, reference: reference({ catalog_id: "us7000west" }) })
  )
  await expect(
    panel(page).locator("[data-event-detail=picks] [data-pick-row]")
  ).toHaveCount(PICKS.length)
  await expect(
    panel(page).locator("[data-event-detail=arrivals] [data-arrivals]")
  ).toHaveCount(0)
  expect(errors).toEqual([])
})

test("the manual window's picks leave the folded column and sections alone, and each new location moves the map's camera once, never the left tab", async ({
  page,
}) => {
  await openManual(page)
  const leftTab = (tab: "channels" | "map") =>
    page.locator(`[data-left-panel] [data-tab=${tab}]`)
  const showChannels = async () => {
    await leftTab("channels").click()
    await expect(leftTab("channels")).toHaveAttribute("aria-selected", "true")
  }
  const fold = async () => {
    await page.locator("[data-event-panel] [data-event-toggle]").click()
    await expect(panel(page)).toHaveAttribute("data-panel-collapsed", "true")
  }
  // A quiet moment, for steps that must change nothing.
  const settle = () => page.waitForTimeout(400)

  // The user folds 3 挑選, then the column: the event's first pick unfolds
  // neither (it used to unfold the column on 事件).
  await section(page, "picks").locator("[data-review-toggle]").click()
  await expect(section(page, "picks")).toHaveAttribute("data-open", "false")
  await fold()
  await pushEvent(page, event({ picks: PICKS.slice(0, 1) }))
  await settle()
  await expect(panel(page)).toHaveAttribute("data-panel-collapsed", "true")
  // More picks leave the column as the user set it.
  await pushEvent(page, event({ picks: PICKS }))
  await settle()
  await expect(panel(page)).toHaveAttribute("data-panel-collapsed", "true")
  // Empty, then picks again: still folded.
  await pushEvent(page, event())
  await settle()
  await expect(panel(page)).toHaveAttribute("data-panel-collapsed", "true")
  await pushEvent(page, event({ picks: PICKS }))
  await settle()
  await expect(panel(page)).toHaveAttribute("data-panel-collapsed", "true")
  // Unfolded by the user, the column shows 3 挑選 as the user left it.
  await page.locator("[data-event-panel] [data-event-toggle]").click()
  await expect(panel(page)).toHaveAttribute("data-panel-collapsed", "false")
  await expect(section(page, "picks")).toHaveAttribute("data-open", "false")
  await expect(section(page, "summary")).toHaveAttribute("data-open", "true")

  // A finished location points the map's camera at it and leaves the left
  // column as the user left it: 地圖 shows the location when opened.
  const showMap = async () => {
    await leftTab("map").click()
    await expect(leftTab("map")).toHaveAttribute("aria-selected", "true")
    await expect(
      page.locator("[data-panel=map] [data-map] canvas")
    ).toBeVisible()
  }
  const onChannels = async () => {
    await expect(leftTab("channels")).toHaveAttribute("aria-selected", "true")
    await expect(page.locator("[data-left-panel]")).toHaveAttribute(
      "data-panel-collapsed",
      "false"
    )
  }
  const moveCamera = (lat: number, lon: number) =>
    page.evaluate(
      ([lat, lon]) => window.__QN_MAP?.jumpTo({ center: [lon, lat] }),
      [lat, lon]
    )
  // Within 0.02° of the point, once the camera has stopped.
  const expectCentre = (lat: number, lon: number) =>
    expect
      .poll(() =>
        page.evaluate(
          ([lat, lon]) => {
            const map = window.__QN_MAP
            if (!map || map.isMoving()) {
              return false
            }
            const at = map.getCenter()
            return (
              Math.abs(at.lat - lat) < 0.02 && Math.abs(at.lng - lon) < 0.02
            )
          },
          [lat, lon]
        )
      )
      .toBe(true)
  await showChannels()
  const located = { picks: PICKS, prerequisites: READY, origin: origin() }
  await pushEvent(page, event(located))
  await expect(
    section(page, "summary").locator("[data-origin-hero]")
  ).toBeVisible()
  await settle()
  await onChannels()
  await showMap()
  await expectCentre(23.952, 121.604)
  // The user moves the map; the location's magnitudes leave the camera and
  // the tab alone.
  await moveCamera(22.5, 120.5)
  await showChannels()
  await pushEvent(page, event({ ...located, magnitudes: MAGNITUDES }))
  await settle()
  await onChannels()
  await showMap()
  await expectCentre(22.5, 120.5)
  // A location still running waits; its result moves the camera, not the tab.
  await showChannels()
  const moved = { ...located, origin: origin({ lat: 24.1 }) }
  await pushEvent(page, event({ ...moved, pending: "locating" }))
  await settle()
  await onChannels()
  await pushEvent(page, event(moved))
  await settle()
  await onChannels()
  await showMap()
  await expectCentre(24.1, 121.604)
  // Losing the origin forgets it: the same location points the camera again.
  await moveCamera(22.5, 120.5)
  await showChannels()
  await pushEvent(page, event({ picks: PICKS }))
  await settle()
  await pushEvent(page, event(moved))
  await settle()
  await onChannels()
  await showMap()
  await expectCentre(24.1, 121.604)
})

test("a 本次偵測 row selects its event and moves the map's camera, never the left tab or its fold", async ({
  page,
}) => {
  await openManual(page)
  const left = page.locator("[data-left-panel]")
  const leftTab = (tab: "channels" | "map") => left.locator(`[data-tab=${tab}]`)
  const showTab = async (tab: "channels" | "map") => {
    await leftTab(tab).click()
    await expect(leftTab(tab)).toHaveAttribute("aria-selected", "true")
  }
  const toggleLeft = async (collapsed: "true" | "false") => {
    await left.locator("[data-panel-toggle]").click()
    await expect(left).toHaveAttribute("data-panel-collapsed", collapsed)
  }
  // A quiet moment, for steps that must change nothing.
  const settle = () => page.waitForTimeout(400)
  const selected = async () =>
    (await commandsOf(page, "select_event")).map((cmd) => cmd.id)

  // openManual unfolded the column.
  await showLists(page)
  await showTab("channels")
  await pushEvent(
    page,
    event({
      picks: PICKS,
      prerequisites: READY,
      origin: origin(),
      events: [
        eventItem("e2", 2, {
          time: LIVE_T0 + 60,
          lat: 22.7,
          lon: 120.9,
          located: true,
          n_picks: 2,
          n_stations: 2,
        }),
      ],
    })
  )
  const row = (id: string) => lists(page).locator(`[data-detected=${id}]`)
  await expect(row("e1")).toHaveAttribute("data-current", "true")
  await expect(row("e2")).toHaveAttribute("data-current", "false")

  // On 測站: the row selects #2; the left tab stays.
  await row("e2").click()
  await expect.poll(selected).toEqual(["e2"])
  await expect(row("e2")).toHaveAttribute("data-current", "true")
  await settle()
  await expect(leftTab("channels")).toHaveAttribute("aria-selected", "true")
  await expect(left).toHaveAttribute("data-panel-collapsed", "false")
  await showTab("map")
  await expectMapCentre(page, 22.7, 120.9)

  // Folded: #1's row leaves it folded; unfolded by the user it is still on
  // 測站, and 地圖 shows #1.
  await showTab("channels")
  await toggleLeft("true")
  await row("e1").click()
  await expect.poll(selected).toEqual(["e2", "e1"])
  await settle()
  await expect(left).toHaveAttribute("data-panel-collapsed", "true")
  await toggleLeft("false")
  await expect(leftTab("channels")).toHaveAttribute("aria-selected", "true")
  await showTab("map")
  await expectMapCentre(page, 23.952, 121.604)
})

test("自動挑選 is the review desk's one solid accent action, whatever the event's state", async ({
  page,
}) => {
  // 自動挑選 is the review desk's primary action (docs/DESIGN.md,
  // "Decisions to keep"): solid accent always, not only as the suggested next
  // step. Locating and magnitudes run by themselves: the inspector has no solid
  // action of its own.
  await openManual(page)
  await expect.poll(() => solidActions(page)).toEqual(["autopick"])
  const accent = await accentColor(page)
  expect(
    await page
      .locator("[data-action=autopick]")
      .evaluate((node) => getComputedStyle(node).backgroundColor)
  ).toBe(accent)

  const needPicks = {
    key: "event.need_picks",
    args: { picks: "2", stations: "1" },
  }
  const locateFirst = { key: "event.locate_first", args: {} }
  const cases: [string, EventView][] = [
    ["empty", event()],
    [
      "picks, cannot locate yet",
      event({
        picks: PICKS.slice(0, 2),
        prerequisites: {
          locate: needPicks,
          autopick: null,
          magnitudes: locateFirst,
        },
      }),
    ],
    [
      "located",
      event({ picks: PICKS, prerequisites: READY, origin: origin() }),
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
    ],
    [
      "auto-pick held",
      event({
        prerequisites: {
          locate: needPicks,
          autopick: { key: "event.no_channels", args: {} },
          magnitudes: locateFirst,
        },
      }),
    ],
  ]
  for (const [name, state] of cases) {
    await pushEvent(page, state)
    await expect
      .poll(() => solidActions(page), { message: name })
      .toEqual(["autopick"])
  }
  // Held, it stays accent, disabled.
  await expect(page.locator("[data-action=autopick]")).toBeDisabled()
})

test("locating follows the model and station terms, shows terms for models that have them, and builds 3-D tables inline", async ({
  page,
}) => {
  await page.clock.install()
  await openManual(page)
  // Locating runs by itself when the picks allow it and whenever the model
  // or station terms change, 5 s after the last change (src/event/autoLocate.ts).
  await pushEvent(page, event({ picks: PICKS, prerequisites: READY }))
  await settledLocate(page, {
    type: "locate",
    model: "taiwan_h14_1d",
    station_terms: true,
  })
  // The settings are in 4 定位.
  await showSection(page, "locate")
  const model = page.locator("[data-choice=model]")
  const terms = page.locator("[data-station-terms]")
  const tables = page.locator("[data-tables]")
  const choose = async (value: string) => {
    await model.click()
    await page.locator(`[data-choice-item=${value}]`).click()
    await expect(model).toHaveAttribute("data-value", value)
  }
  const relocated = (value: string, stationTerms: boolean) =>
    settledLocate(page, {
      type: "locate",
      model: value,
      station_terms: stationTerms,
    })
  await expect(model).toHaveText("台灣 H14 1-D")
  // The menu is the engine's travel-time catalogue, grouped by region
  // (`config.velocity_models`, src/event/panel.ts `modelGroups`).
  await model.click()
  const groups = page.locator("[data-choice-group]")
  await expect(groups).toHaveCount(6)
  await expect(groups.nth(0)).toContainText("台灣")
  await expect(groups.nth(1)).toContainText("日本")
  await expect(groups.nth(2)).toContainText("美國")
  await expect(groups.nth(5)).toContainText("通用")
  await expect(groups.nth(1).locator("[data-choice-item=jma2001]")).toHaveText(
    "JMA2001"
  )
  await expect(groups.nth(1).locator("[data-choice-item=jma2020c]")).toHaveText(
    "JMA2020C 南海海槽"
  )
  await expect(
    groups.nth(5).locator("[data-choice-item=swarm_default]")
  ).toHaveText("Swarm 預設")
  await page.keyboard.press("Escape")
  await expect(groups).toHaveCount(0)
  await expect(terms).toBeChecked()
  await expect(tables).toHaveCount(0)
  await terms.uncheck()
  await relocated("taiwan_h14_1d", false)

  // Taiwan 1-D has the Taiwan station terms too (the catalogue's).
  await choose("taiwan_1d")
  await expect(terms).toBeVisible()
  await expect(terms).not.toBeChecked()
  await relocated("taiwan_1d", false)
  await choose("swarm_default")
  await expect(terms).toHaveCount(0)
  await expect(tables).toHaveCount(0)
  await relocated("swarm_default", false)

  await choose("tw_ps_h14")
  await expect(terms).toBeVisible()
  await expect(terms).not.toBeChecked()
  await terms.check()
  await expect(tables).toContainText("尚未建立走時表，定位會以 1-D 模型代替")
  const build = page.locator("[data-action=build-tables]")
  await expect(build).toHaveText("建立")
  await build.click()
  await expect.poll(() => commandsOf(page, "build_tables3d")).toHaveLength(1)
  // While the tables build, the line shows progress instead of the button.
  await expect(tables).toContainText("走時表 0/5 站完成")
  await expect(build).toHaveCount(0)
  await relocated("tw_ps_h14", true)
  expect((await commandsOf(page, "locate")).slice(0, 4)).toEqual([
    { type: "locate", model: "taiwan_h14_1d", station_terms: true },
    { type: "locate", model: "taiwan_h14_1d", station_terms: false },
    { type: "locate", model: "taiwan_1d", station_terms: false },
    { type: "locate", model: "swarm_default", station_terms: false },
  ])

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
})

// The velocity model and station terms are the engine's `locate` settings,
// which every window shares and which outlive them (docs/STATE.md,
// "Settings sections"). Only the manual window offers the model
// (src/panes/EventPane.tsx, `showSolver={isManual}`); a new manual window
// starts from the stored choice, and auto-location uses the same station terms.
test("the manual window remembers the velocity model and station terms", async ({
  page,
}) => {
  // A choice an earlier session stored.
  await seedStore(page, {
    config: [
      {
        type: "set",
        section: "locate",
        patch: { model: "taiwan_h14_1d", station_terms: false },
      },
    ],
  })
  await page.clock.install()
  await openManual(page)
  await pushEvent(page, event({ picks: PICKS, prerequisites: READY }))
  await showSection(page, "locate")
  const model = page.locator("[data-choice=model]")
  const terms = page.locator("[data-station-terms]")
  await expect(model).toHaveAttribute("data-value", "taiwan_h14_1d")
  await expect(terms).not.toBeChecked()
  await settledLocate(page, {
    type: "locate",
    model: "taiwan_h14_1d",
    station_terms: false,
  })

  // A change is a command; the store holds it.
  await model.click()
  await page.locator("[data-choice-item=tw_ps_h14]").click()
  await expect(model).toHaveAttribute("data-value", "tw_ps_h14")
  await terms.check()
  await expect(terms).toBeChecked()
  expect(await settingsSent(page, "locate")).toEqual([
    { model: "tw_ps_h14" },
    { station_terms: true },
  ])
  const saved = (await storedSettings(page)).locate
  expect(saved).toEqual({ model: "tw_ps_h14", station_terms: true })

  // The next manual window gets the stored settings from the shell.
  await openManual(page)
  await storeSettings(page, { type: "set", section: "locate", patch: saved })
  await pushEvent(page, event({ picks: PICKS, prerequisites: READY }))
  await showSection(page, "locate")
  await expect(model).toHaveAttribute("data-value", "tw_ps_h14")
  await expect(terms).toBeChecked()
  await settledLocate(page, {
    type: "locate",
    model: "tw_ps_h14",
    station_terms: true,
  })
})

test("stale banners: 挑選已變更 counts down to the automatic relocation, a spinner only while it runs, and stale magnitudes are flagged", async ({
  page,
}) => {
  await page.clock.install()
  await openManual(page)
  const located = event({
    picks: PICKS,
    prerequisites: READY,
    origin: origin(),
    magnitudes: MAGNITUDES,
  })
  await pushEvent(page, located)
  // A located event: every section shows, as before; nothing switched.
  for (const id of SECTIONS) {
    await expect(section(page, id)).toHaveAttribute("data-open", "true")
  }
  await expect(page.locator(BANNERS)).toHaveCount(0)
  await expect(page.locator("[data-origin]")).toHaveAttribute(
    "data-stale",
    "false"
  )
  expect(await commandsOf(page, "locate")).toEqual([])

  // Time moves only when the test says, so the countdown reads exactly.
  await pauseClock(page)
  const stale = { ...located, origin_stale: true, magnitudes_stale: true }
  await pushEvent(page, stale)
  // The banner sits in 4 定位, beside 重新定位, not on the origin card.
  const banner = section(page, "locate").locator("[data-stale=origin]")
  await expect(banner).toContainText("挑選已變更，結果可能過時")
  await expect(
    page.locator("[data-origin-hero] [data-stale=origin]")
  ).toHaveCount(0)
  // The relocation waits for the picks to settle: a countdown from its real
  // deadline, and no spinner, since nothing runs yet.
  const waiting = banner.locator("[data-auto-relocate=waiting]")
  const running = banner.locator("[data-auto-relocate=running]")
  await expect(waiting).toHaveText("5 秒後自動重新定位")
  await expect(banner.locator("[data-spinner]")).toHaveCount(0)
  await expect(page.locator("[data-origin]")).toHaveAttribute(
    "data-stale",
    "true"
  )
  await expect(page.locator("[data-origin-hero]")).toHaveAttribute(
    "data-stale",
    "true"
  )
  await expect(page.locator("[data-stale=magnitudes]")).toHaveText(
    "震源或挑選已變更，規模可能過時"
  )
  expect(await commandsOf(page, "locate")).toEqual([])
  await page.clock.runFor(SETTLE_MS)
  await expect
    .poll(() => commandsOf(page, "locate"))
    .toEqual([{ type: "locate", model: "taiwan_h14_1d", station_terms: true }])
  await expect(waiting).toHaveCount(0)

  // While the engine's locate job runs: a spinner and 定位中….
  await pushEvent(page, { ...stale, pending: "locating" })
  await expect(running).toHaveText("定位中…")
  await expect(running.locator("[data-spinner]")).toBeVisible()
  await expect(waiting).toHaveCount(0)

  // When the picks no longer allow a location, it does not promise one.
  await pushEvent(page, {
    ...located,
    origin_stale: true,
    prerequisites: {
      ...READY,
      locate: { key: "event.need_picks", args: { picks: "3", stations: "2" } },
    },
  })
  await expect(banner).toContainText("挑選已變更，結果可能過時")
  await expect(banner).not.toContainText("自動重新定位")
  await expect(running).toHaveCount(0)
  await page.clock.runFor(SETTLE_MS * 2)
  expect(await commandsOf(page, "locate")).toHaveLength(1)

  // A flag without a result shows no banner.
  await pushEvent(
    page,
    event({ picks: PICKS, origin_stale: true, magnitudes_stale: true })
  )
  await expect(page.locator(BANNERS)).toHaveCount(0)
})

// The automatic location waits until the picks have stayed unchanged for
// 5 s (src/event/autoLocate.ts), so quick edits locate once, after the last;
// 重新定位 locates at once and ends the wait (docs/DESIGN.md, "Relocation").
test("the first location and a pick edit's relocation come 5 s after the last change, counting down in 4 定位; 重新定位 does not wait", async ({
  page,
}) => {
  await page.clock.install()
  await openManual(page)
  const LOCATE = {
    type: "locate",
    model: "taiwan_h14_1d",
    station_terms: true,
  } as const
  const locates = () => commandsOf(page, "locate")
  const unlocated = section(page, "locate").locator("[data-locate-unlocated]")
  const banner = section(page, "locate").locator("[data-stale=origin]")
  const waiting = banner.locator("[data-auto-relocate=waiting]")
  await pauseClock(page)

  // The first picks, no origin yet: 4 定位 counts down to the first location,
  // without a spinner (nothing runs yet).
  await pushEvent(page, event({ picks: PICKS, prerequisites: READY }))
  await expect(pickRow(page, "TW.NACB", "P")).toBeVisible()
  const first = unlocated.locator("[data-auto-relocate=waiting]")
  await expect(first).toHaveText("5 秒後自動定位")
  await expect(unlocated.locator("[data-spinner]")).toHaveCount(0)
  await page.clock.runFor(4_000)
  await expect(first).toHaveText("1 秒後自動定位")
  expect(await locates()).toEqual([])
  await page.clock.runFor(1_000)
  await expect.poll(locates).toEqual([LOCATE])
  await expect(unlocated).toHaveCount(0)
  // While the engine's locate job runs: a spinner and 定位中….
  await pushEvent(
    page,
    event({ picks: PICKS, prerequisites: READY, pending: "locating" })
  )
  const running = unlocated.locator("[data-auto-relocate=running]")
  await expect(running).toHaveText("定位中…")
  await expect(running.locator("[data-spinner]")).toBeVisible()
  // The location lands: nothing waits or runs any more.
  await pushEvent(
    page,
    event({ picks: PICKS, prerequisites: READY, origin: origin() })
  )
  await expect(unlocated).toHaveCount(0)
  await expect(banner).toHaveCount(0)
  await page.clock.runFor(SETTLE_MS * 2)
  expect(await locates()).toEqual([LOCATE])
  const edits = async () => (await commandsOf(page, "set_weight")).length

  // The user changes a pick's weight in 3 挑選: nothing locates yet.
  await pickRow(page, "TW.NACB", "P").locator("[data-weight]").click()
  await expect.poll(edits).toBe(1)
  await expect(waiting).toHaveText("5 秒後自動重新定位")
  await expect(unlocated).toHaveCount(0)
  await page.clock.runFor(2_000)
  await expect(waiting).toHaveText("3 秒後自動重新定位")

  // Another edit 2 s later starts the wait again.
  await pickRow(page, "TW.YULB", "P").locator("[data-weight]").click()
  await expect.poll(edits).toBe(2)
  await expect(waiting).toHaveText("5 秒後自動重新定位")
  await page.clock.runFor(4_000)
  await expect(waiting).toHaveText("1 秒後自動重新定位")
  expect(await locates()).toEqual([LOCATE])

  // 5 s after the last edit: exactly one more locate, and the countdown ends.
  await page.clock.runFor(1_000)
  await expect.poll(locates).toEqual([LOCATE, LOCATE])
  await expect(waiting).toHaveCount(0)
  await page.clock.runFor(SETTLE_MS * 2)
  expect(await locates()).toHaveLength(2)

  // 重新定位 locates at once and stops the countdown of a newer edit.
  await pickRow(page, "TW.NACB", "P").locator("[data-weight]").click()
  await expect.poll(edits).toBe(3)
  await expect(waiting).toHaveText("5 秒後自動重新定位")
  await section(page, "locate").locator("[data-action=relocate]").click()
  await expect.poll(async () => (await locates()).length).toBe(3)
  await expect(waiting).toHaveCount(0)
  await page.clock.runFor(SETTLE_MS * 2)
  expect(await locates()).toHaveLength(3)
})

test("an unreliable location is flagged in the danger colour", async ({
  page,
}) => {
  await open(page)
  const warning = page.locator("[data-origin-warning]")
  await pushEvent(page, event({ picks: PICKS, origin: origin() }))
  await showEventDetails(page)
  await expect(page.locator("[data-origin-hero]")).toBeVisible()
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
  const arrivals = page.locator("[data-arrivals] tbody tr")
  // The live card's details show the origin, the arrivals and the picks.
  const check = async (offset: number, zone: string) => {
    await pushEvent(page, located)
    await showEventDetails(page)
    await expect(page.locator("[data-origin-hero]")).toContainText(
      `${clock(originTime, offset)} ${zone}`
    )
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
  await expect(arrivals.nth(0)).toContainText("NACBZ")
  await expect(arrivals.nth(0)).toContainText("24.1")
  await expect(arrivals.nth(0)).toContainText("+0.21")
  await expect(arrivals.nth(1)).toContainText("−0.18")
  await expect(arrivals.nth(2)).toHaveAttribute("data-used", "false")
  await expect(arrivals.nth(2)).toContainText("—")

  // The zone is the store's (`general.timezone`), from any window.
  await storeSettings(page, {
    type: "set",
    section: "general",
    patch: { timezone: "utc" },
  })
  await check(0, "UTC")
})

test("the engine's message stays on the live summary card until the next one", async ({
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
  const kept = panel(page).locator(
    "[data-event-summary] [data-event-message='event.auto_result']"
  )
  await expect(kept).toHaveText("2 個事件 · 4 筆已關聯 · 3 筆未關聯")
  await page.waitForTimeout(3500)
  await expect(kept).toBeVisible()
  // The card shows it with its details unfolded too.
  await showEventDetails(page)
  await expect(kept).toBeVisible()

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
      "此時間窗未偵測到地震（3 筆挑選未關聯）",
    ],
    ["event.fallback_1d", {}, "3-D 走時表尚未就緒，這次以 1-D 模型定位"],
    ["event.error", { text: "boom" }, "發生錯誤：boom"],
  ] as const) {
    await pushEvent(page, event({ ...base, message: { key, args } }))
    await expect(kept).toHaveCount(0)
    const line = panel(page).locator(`[data-event-message='${key}']`)
    await expect(line).toHaveText(text)
    await expect(panel(page).locator("[data-event-message]")).toHaveCount(1)
  }

  await pushEvent(
    page,
    event({ ...base, message: { key: "event.no_magnitude", args: {} } })
  )
  const none = panel(page).locator("[data-event-message='event.no_magnitude']")
  await expect(none).toHaveAttribute("data-failed", "true")
  expect(await none.evaluate((node) => getComputedStyle(node).color)).toBe(
    await dangerColor(page)
  )

  await pushEvent(page, event({ ...base, message: null }))
  await expect(panel(page).locator("[data-event-message]")).toHaveCount(0)
})

test("a running job spins its action, locks edits, and leaves 新事件 enabled", async ({
  page,
}) => {
  await openManual(page)
  const job = (pending: string) =>
    event({
      picks: PICKS,
      origin: origin(),
      events: [eventItem("e2", 2, { n_picks: 2, n_stations: 1 })],
      pending,
      progress: { stage: pending, done: 0, total: 0, rows: [] },
      prerequisites: { locate: BUSY, autopick: BUSY, magnitudes: BUSY },
    })
  const autopick = page.locator("[data-action=autopick]")
  const status = panel(page).locator("[data-auto-locate-status]")

  await pushEvent(page, job("picking"))
  await expect(autopick).toHaveAttribute("data-running", "")
  await expect(autopick).toBeDisabled()
  await expect(status).toHaveCount(0)
  await showSection(page, "picks")
  const row = pickRow(page, "TW.NACB", "P")
  await expect(row.locator("[data-polarity]")).toBeDisabled()
  await expect(row.locator("[data-weight]")).toBeDisabled()
  await expect(row.locator("[data-pick-delete]")).toBeDisabled()
  await expect(page.locator("[data-action=undo]")).toBeDisabled()
  await expect(page.locator("[data-action=redo]")).toBeDisabled()
  await showSection(page, "locate")
  await expect(page.locator("[data-choice=model]")).toBeDisabled()
  await expect(page.locator("[data-station-terms]")).toBeDisabled()
  await expect(page.locator("[data-action=relocate]")).toBeDisabled()
  await showSection(page, "magnitude")
  await expect(
    page.locator("[data-action=add-global-stations][data-place=magnitude]")
  ).toBeDisabled()
  // A new event cancels the job (the engine's rule): it stays enabled.
  await showLists(page)
  await expect(page.locator("[data-action=new-event]")).toBeEnabled()
  await expect(page.locator("[data-action=new-event]")).toHaveAttribute(
    "title",
    /^新事件/
  )
  for (const id of ["save", "export"]) {
    await expect(await menuItem(page, id)).toHaveAttribute("data-disabled", "")
  }
  await expect(await menuItem(page, "new")).not.toHaveAttribute(
    "data-disabled",
    ""
  )
  await page.keyboard.press("Escape")

  // Locating runs by itself: the panel and the toolbar say so, and
  // 自動挑選 waits.
  await pushEvent(page, job("locating"))
  await expect(status).toHaveText("定位中…")
  await expect(page.locator("[data-auto-locating]")).toHaveText("定位中…")
  await expect(autopick).not.toHaveAttribute("data-running", "")
  await expect(autopick).toBeDisabled()

  // The magnitude run locks nothing: 2 規模 says it measures, and the
  // edits, 自動挑選 and 重新定位 stay available.
  await pushEvent(
    page,
    event({
      picks: PICKS,
      prerequisites: READY,
      origin: origin(),
      measuring: { stage: "magnitudes", done: 0, total: 0, rows: [] },
    })
  )
  await showSection(page, "magnitude")
  await expect(page.locator("[data-magnitudes-running]")).toHaveText(
    "計算規模中"
  )
  await expect(status).toHaveCount(0)
  await expect(page.locator("[data-auto-locating]")).toHaveCount(0)
  await expect(autopick).toBeEnabled()
  await expect(
    page.locator("[data-action=add-global-stations][data-place=magnitude]")
  ).not.toHaveAttribute("title", "請先等目前的步驟完成")
  await showSection(page, "locate")
  await expect(page.locator("[data-action=relocate]")).toBeEnabled()
  await showSection(page, "picks")
  await expect(row.locator("[data-polarity]")).toBeEnabled()
  await expect(page.locator("[data-action=undo]")).toBeEnabled()

  await pushEvent(
    page,
    event({ picks: PICKS, prerequisites: READY, origin: origin() })
  )
  await expect(page.locator("[data-running]")).toHaveCount(0)
  await expect(status).toHaveCount(0)
  await expect(page.locator("[data-auto-locating]")).toHaveCount(0)
  await expect(autopick).toBeEnabled()
  await showSection(page, "picks")
  await expect(row.locator("[data-polarity]")).toBeEnabled()
  await expect(page.locator("[data-action=undo]")).toBeEnabled()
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
  // 目錄 is a group of the live 事件 column.
  await showEventGroup(page, "catalog")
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

  // The user removes a row (row menu ▸ 移除); edits, saves and job results
  // leave the rows alone.
  await page
    .locator("[data-row='TW.NACB..BHZ']")
    .first()
    .click({ button: "right" })
  await page.locator("[data-row-menu] [data-menu=remove]").click()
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
    await openManual(page, {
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
    // Every section at once: the origin card, both banners (4 定位 and
    // 2 規模), magnitudes and details. The magnitude table lists the scales
    // it could not compute too.
    await expect(page.locator(BANNERS)).toHaveCount(2)
    await expect(
      page.locator("[data-magnitudes] [data-magnitude]")
    ).toHaveCount(2)
    await page.screenshot({ path: `${shots}/${item.width}-${item.theme}.png` })
    await assertLayout(page)
    // 到時: the arrivals table in 4 定位, scrolled into view.
    await section(page, "locate")
      .locator("[data-arrivals]")
      .scrollIntoViewIfNeeded()
    await expect(page.locator("[data-arrivals] tbody tr")).toHaveCount(3)
    await page.screenshot({
      path: `${shots}/${item.width}-${item.theme}-arrivals.png`,
    })
    await assertLayout(page)
  })
}
