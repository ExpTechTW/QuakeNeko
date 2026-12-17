import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, type Page } from "@playwright/test"

import {
  emptyEventView,
  withCurrentEvent,
  type CatalogView,
  type EngineNotice,
  type EventCommand,
  type EventView,
  type MockEngine,
  type MockStoreSeed,
  type SavedEvent,
  type Station,
  type TimeWindow,
} from "../src/engine/client.ts"
import { decodeFrame } from "../src/engine/frame.ts"
import { seedStore } from "./helpers-prefs.ts"
import { assertLayout } from "./overlap.ts"

/**
 * Helpers for the shell specs (top bar, left panel, status bar, modals,
 * global keys, persistence). They drive the browser harness and its
 * `MockEngine`; nothing here talks to a real service.
 */

const here = dirname(fileURLToPath(import.meta.url))

/** `now` of the recorded live frame: 2026-11-10 03:48:54 in Taipei. */
export const FIXTURE_NOW = (() => {
  const file = readFileSync(resolve(here, "fixtures/live-120s.bin"))
  const bytes = file.buffer.slice(
    file.byteOffset,
    file.byteOffset + file.byteLength
  )
  return decodeFrame(bytes).now
})()

export const TAIPEI = 8 * 3600

/** The eight default wave rows, in order. */
export const DEFAULT_ROWS = [
  "TW.KMNB..BHZ",
  "TW.NACB..BHZ",
  "TW.SSLB..BHZ",
  "TW.TPUB..BHZ",
  "TW.TWGB..BHZ",
  "TW.YHNB..BHZ",
  "TW.YULB..BHZ",
  "IU.TATO.00.BHZ",
]

export const LOCALES = ["zh-TW", "zh-CN", "en", "ja"] as const
export type TestLocale = (typeof LOCALES)[number]

export const SIZES = [
  { width: 1280, height: 800 },
  { width: 1920, height: 1080 },
] as const

export const THEMES = ["dark", "light"] as const

export const SHOTS = process.env.QN_SHOTS_DIR ?? "test-results/shots"

const LOCAL_HOSTS = new Set(["127.0.0.1", "localhost", "[::1]"])
const EXPTECH = "static.lb.exptech.dev"

/**
 * Keeps the page off every remote host. ExpTech map tiles answer empty
 * (as `map.spec.ts` does) so MapLibre settles; anything else is aborted.
 */
export async function blockExternal(page: Page): Promise<void> {
  await page.route(
    (url) => url.hostname === EXPTECH,
    (route) =>
      route.fulfill({
        status: 200,
        body: "",
        contentType: "application/octet-stream",
      })
  )
  await page.route(
    (url) =>
      url.protocol.startsWith("http") &&
      !LOCAL_HOSTS.has(url.hostname) &&
      url.hostname !== EXPTECH,
    (route) => route.abort()
  )
}

export interface OpenOptions {
  width?: number
  height?: number
  theme?: "dark" | "light"
  locale?: TestLocale
  /** Start without wave rows (`?rows=0`). */
  noRows?: boolean
  /** The store as an earlier session left it (e2e/helpers-prefs.ts `seedStore`). */
  store?: MockStoreSeed
}

/**
 * `assertLayout` for the workbench chrome. Station-code markers on the map
 * are map content: they pan with the map and may lie outside its visible
 * part, so they are left out here and judged by the map's own specs.
 */
export async function assertShellLayout(page: Page): Promise<void> {
  await page.evaluate(() => {
    for (const node of document.querySelectorAll<HTMLElement>(
      "[data-map] [data-station-code][data-ui]"
    )) {
      node.dataset.uiAside = node.dataset.ui ?? ""
      delete node.dataset.ui
    }
  })
  try {
    await assertLayout(page)
  } finally {
    await page.evaluate(() => {
      for (const node of document.querySelectorAll<HTMLElement>(
        "[data-ui-aside]"
      )) {
        node.dataset.ui = node.dataset.uiAside ?? ""
        delete node.dataset.uiAside
      }
    })
  }
}

/** The `--accent` token as the page computes it, for the theme shown. */
export async function accentColor(page: Page): Promise<string> {
  return page.evaluate(() => {
    const probe = document.createElement("span")
    probe.style.color = "var(--accent)"
    document.body.append(probe)
    const color = getComputedStyle(probe).color
    probe.remove()
    return color
  })
}

/** Opens the harness on the recorded live frame and waits for its clock. */
export async function openShell(
  page: Page,
  options: OpenOptions = {}
): Promise<void> {
  await blockExternal(page)
  if (options.store) {
    await seedStore(page, options.store)
  }
  await page.setViewportSize({
    width: options.width ?? 1280,
    height: options.height ?? 800,
  })
  const params = new URLSearchParams({
    theme: options.theme ?? "dark",
    locale: options.locale ?? "en",
    frame: "live",
  })
  if (options.noRows) {
    params.set("rows", "0")
  }
  await page.goto(`/harness.html?${params.toString()}`)
  await waitReady(page, options.noRows ?? false)
}

/** The first frame is drawn (or the empty wave pane shows) and stats arrived. */
export async function waitReady(page: Page, empty = false): Promise<void> {
  if (empty) {
    await expect(page.locator("[data-waves-empty]")).toBeVisible({
      timeout: 15_000,
    })
  } else {
    await expect(page.locator("[data-row='TW.NACB..BHZ']")).toBeVisible({
      timeout: 15_000,
    })
  }
  await expect(page.locator("[data-clock=utc]")).not.toContainText("—", {
    timeout: 15_000,
  })
}

/** Sends one engine notice through the mock engine. */
export async function pushNotice(
  page: Page,
  notice: EngineNotice
): Promise<void> {
  await page.evaluate((value) => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    engine?.pushEvent(value)
  }, notice)
}

/**
 * An `EventView` as the engine sends it, with `extra` on top of an empty one.
 * `picks` belong to the current event (`current_id`, default `e1`), and the
 * current event's `events[]` entry is summarised from the view, so the event
 * list shows its picks and dirty flag. Other events go in `extra.events`.
 */
export function eventView(extra: Partial<EventView> = {}): EventView {
  const base = emptyEventView({
    prerequisites: { locate: null, autopick: null, magnitudes: null },
    ...extra,
  })
  return withCurrentEvent({
    ...base,
    picks: base.picks.map((item) => ({ ...item, event_id: base.current_id })),
    unassociated:
      extra.unassociated ??
      base.other_picks.filter((item) => item.event_id === null).length,
  })
}

export async function pushEvent(
  page: Page,
  extra: Partial<EventView> = {}
): Promise<void> {
  await pushNotice(page, { type: "event", event: eventView(extra) })
}

export type PickView = EventView["picks"][number]

/**
 * A manual pick of the current event, with the id `NET.STA.LOC.CHA|phase|time`
 * (`eventView` sets `event_id` to the view's current event). Picks for
 * `other_picks` set `event_id` themselves (null = unassociated).
 */
export function pick(
  nslc: string,
  phase: "P" | "S",
  time: number,
  extra: Partial<PickView> = {}
): PickView {
  return {
    id: `${nslc}|${phase}|${time}`,
    event_id: "e1",
    nslc,
    phase,
    time,
    uncertainty: null,
    weight: 0,
    polarity: "Unknown",
    source: "Manual",
    method: "manual",
    probability: null,
    ...extra,
  }
}

/** A located origin at 23.95N 121.60E, 14.6 km, quality B. */
export function origin(
  extra: Partial<NonNullable<EventView["origin"]>> = {}
): NonNullable<EventView["origin"]> {
  return {
    time: FIXTURE_NOW - 600,
    lat: 23.95,
    lon: 121.6,
    depth_km: 14.6,
    rms: 0.21,
    erh_km: 1.2,
    erz_km: 2.3,
    gap_deg: 80,
    dmin_km: 12,
    quality: "B",
    quality_fit: "B",
    quality_geometry: "B",
    n_stations: 5,
    n_p: 5,
    n_s: 3,
    velocity_model: "taiwan_h14_1d",
    unreliable: false,
    arrivals: [],
    ...extra,
  }
}

export async function pushStations(
  page: Page,
  stations: Station[]
): Promise<void> {
  await pushNotice(page, { type: "stations", stations })
}

export async function pushCatalog(
  page: Page,
  catalog: CatalogView
): Promise<void> {
  await pushNotice(page, { type: "catalog", catalog })
}

export async function pushSaved(
  page: Page,
  dir: string,
  items: SavedEvent[]
): Promise<void> {
  await pushNotice(page, { type: "saved_events", dir, items })
}

export async function pushStatus(
  page: Page,
  phase: string,
  detail = ""
): Promise<void> {
  await pushNotice(page, {
    type: "status",
    source: "EarthScope",
    phase,
    detail,
  })
}

export async function pushProblem(page: Page, message: string): Promise<void> {
  await pushNotice(page, { type: "problem", message })
}

/** Every event command the page has sent, oldest first. */
export async function commands(page: Page): Promise<EventCommand[]> {
  return page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    return engine ? [...engine.events] : []
  })
}

/** Only the `type` of every event command, oldest first. */
export async function commandTypes(page: Page): Promise<string[]> {
  return (await commands(page)).map((cmd) => cmd.type)
}

/** The wave viewport's window as last sent to the engine. */
export async function viewportWindow(page: Page): Promise<TimeWindow | null> {
  return page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    return engine?.viewports.get("main")?.window ?? null
  })
}

/** The wave viewport's rows (NSLC keys) as last sent to the engine. */
export async function viewportRows(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    const spec = engine?.viewports.get("main")
    return (
      spec?.rows.map(
        (row) =>
          `${row.nslc.net}.${row.nslc.sta}.${row.nslc.loc}.${row.nslc.cha}`
      ) ?? []
    )
  })
}

/** The helicorder's channel as last sent to the engine, or "". */
export async function heliChannel(page: Page): Promise<string> {
  return page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    const spec = engine?.helicorders.get("helicorder")
    return spec
      ? `${spec.nslc.net}.${spec.nslc.sta}.${spec.nslc.loc}.${spec.nslc.cha}`
      : ""
  })
}

/** UTC offset the wave viewport (or the helicorder) was last sent with. */
export async function displayOffset(
  page: Page,
  which: "viewport" | "helicorder"
): Promise<number | null> {
  return page.evaluate((kind) => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    const spec =
      kind === "viewport"
        ? engine?.viewports.get("main")
        : engine?.helicorders.get("helicorder")
    return spec?.display.utc_offset_secs ?? null
  }, which)
}

/** Epoch seconds of a wall-clock time in a zone `offset` seconds east of UTC. */
export function zoned(
  offset: number,
  y: number,
  mo: number,
  d: number,
  h: number,
  mi: number,
  s = 0
): number {
  return Date.UTC(y, mo - 1, d, h, mi, s) / 1000 - offset
}

/** The open modal, by its `data-modal` kind. */
export function modal(page: Page, kind: string) {
  return page.locator(`[data-modal=${kind}]`)
}

/** Left panel tab buttons (expanded or collapsed strip). */
export function leftTab(page: Page, tab: "channels" | "events" | "log") {
  return page.locator(`[data-left-panel] [data-tab=${tab}]`)
}

/**
 * The top pane's tab button. The map stays mounted (hidden) once shown, with
 * its own copy of the tab switch, so only the visible one counts.
 */
export function topTab(page: Page, tab: "helicorder" | "map") {
  return page.locator(`[data-top-tab=${tab}]`).filter({ visible: true })
}

/** Centre of the plot band of a wave row, in page coordinates. */
export async function rowPoint(
  page: Page,
  nslc: string,
  fraction = 0.5
): Promise<{ x: number; y: number }> {
  const label = await page.locator(`[data-row='${nslc}']`).boundingBox()
  const plot = await page.locator("[data-plot]").first().boundingBox()
  if (!label || !plot) {
    throw new Error(`row ${nslc} is not on screen`)
  }
  return {
    x: plot.x + plot.width * fraction,
    y: label.y + label.height / 2,
  }
}

/** A group of the live window's 事件 column: 自動, 目錄 or 已存. */
export type EventGroup = "auto" | "catalog" | "saved"

/** The live 事件 column's filter button for `group`. */
export function eventGroup(page: Page, group: EventGroup) {
  return page.locator(`[data-event-panel] [data-event-group=${group}]`)
}

/**
 * Shows `group` in the live window's 事件 column (docs/UI_REDESIGN.md 3.1):
 * one column with a segmented filter instead of tabs and folded sections.
 */
export async function showEventGroup(
  page: Page,
  group: EventGroup
): Promise<void> {
  const button = eventGroup(page, group)
  await expect(button).toBeVisible()
  if ((await button.getAttribute("aria-pressed")) !== "true") {
    await button.click()
  }
  await expect(button).toHaveAttribute("aria-pressed", "true")
  await expect(page.locator(`[data-section=${group}]`)).toBeVisible()
}

/**
 * Unfolds `▸ 詳情` on the live 事件 column's summary card: the read-only
 * overview, picks and arrivals of the open event.
 */
export async function showEventDetails(page: Page): Promise<void> {
  const toggle = page.locator("[data-event-summary] [data-summary-details]")
  await expect(toggle).toBeVisible()
  if ((await toggle.getAttribute("aria-expanded")) !== "true") {
    await toggle.click()
  }
  await expect(toggle).toHaveAttribute("aria-expanded", "true")
  await expect(page.locator("[data-event-details]")).toBeVisible()
}

/**
 * Waits for the map's camera to stop within 0.02° of `lat`, `lon`. The map
 * must be on screen (the left panel's 地圖 tab).
 */
export async function expectMapCentre(
  page: Page,
  lat: number,
  lon: number
): Promise<void> {
  await expect
    .poll(() =>
      page.evaluate(
        ([lat, lon]) => {
          const map = window.__QN_MAP
          if (!map || map.isMoving()) {
            return false
          }
          const at = map.getCenter()
          return Math.abs(at.lat - lat) < 0.02 && Math.abs(at.lng - lon) < 0.02
        },
        [lat, lon]
      )
    )
    .toBe(true)
}
