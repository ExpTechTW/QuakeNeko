import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import type {
  CatalogItem,
  EventView,
  MockEngine,
  WorkspaceEvent,
} from "../src/engine/client.ts"
import {
  clock,
  commandsOf,
  DEFAULT_ROWS,
  event,
  LIVE_T0,
  mainView,
  notice,
  openApp,
  origin,
  pick,
  pushCatalog,
  pushEvent,
  pushStations,
  reference,
  shotsDir,
  SIZES,
  spot,
  SPOTS,
  stationList,
  type OpenOptions,
} from "./helpers-event.ts"
import {
  keepStoreAcrossReloads,
  settingsSent,
  storeSettings,
  storedLayout,
  storedSettings,
} from "./helpers-prefs.ts"
import { assertLayout } from "./overlap.ts"

/**
 * 地圖, the left panel's default tab (docs/DESIGN.md, "Left panel"), kept
 * mounted behind 頻道: base, fits, toggles, station dots and their clicks and
 * menu, catalogue circles (load at once, loaded ring), the workspace events
 * (current in accent, `#n` labels, click selects), the origin star, its ERH
 * circle and the reference circle. ExpTech tiles are answered with empty bodies
 * (`blockExternal`).
 */

const BIG = { width: 1600, height: 1000 }
const shots = shotsDir("shots-map-ui")

function quake(
  id: string,
  lat: number,
  lon: number,
  magnitude: number | null,
  time: number,
  place: string
): CatalogItem {
  return {
    id,
    time,
    lat,
    lon,
    depth_km: 12,
    magnitude,
    mag_type: magnitude === null ? null : "mb",
    place,
  }
}

const QUAKES = [
  quake("quake-a", 23.7, 121.8, 4.6, LIVE_T0 + 19, "Off Hualien, Taiwan"),
  quake("quake-b", 23.25, 121.62, 4.1, LIVE_T0 - 3600, "Chenggong, Taiwan"),
  quake(
    "quake-c",
    24.05,
    122.2,
    5.2,
    LIVE_T0 - 86_400,
    "East of Yilan, Taiwan"
  ),
]

/** A workspace event as the engine lists it in `events[]`; unplaced by default. */
function workspaceEvent(
  id: string,
  number: number,
  extra: Partial<WorkspaceEvent> = {}
): WorkspaceEvent {
  return {
    id,
    number,
    time: LIVE_T0 + 10 * number,
    lat: null,
    lon: null,
    depth_km: null,
    magnitude: null,
    quality: null,
    n_picks: 0,
    n_stations: 0,
    located: false,
    origin_stale: false,
    dirty: false,
    edited: false,
    reference: null,
    auto_id: null,
    path: null,
    ...extra,
  }
}

/** Two located events (#1 current, #3) and #2 without a location, apart from stations and circles. */
const MINE = {
  one: { lat: 23.45, lon: 122.05 },
  three: { lat: 23.6, lon: 121.2 },
}

function workspaceEvents(): WorkspaceEvent[] {
  return [
    workspaceEvent("e1", 1, {
      ...MINE.one,
      located: true,
      depth_km: 10.2,
      magnitude: { value: 3.8, type: "ML" },
      quality: "B",
      n_picks: 9,
      n_stations: 5,
    }),
    workspaceEvent("e2", 2, { n_picks: 3, n_stations: 3 }),
    workspaceEvent("e3", 3, {
      ...MINE.three,
      located: true,
      depth_km: 21.4,
      magnitude: { value: 2.5, type: "ML" },
      quality: "C",
      n_picks: 6,
      n_stations: 4,
    }),
  ]
}

/**
 * The view with `current` as the current event of `workspaceEvents()`. Its
 * origin and ML match its list entry, as the engine's do: `event()` rebuilds
 * the current event's entry from the view.
 */
function workspaceView(
  current: "e1" | "e3",
  extra: Partial<EventView> = {}
): EventView {
  const events = workspaceEvents()
  const item = events.find((entry) => entry.id === current)
  if (!item) {
    throw new Error(`unknown workspace event ${current}`)
  }
  return event({
    events,
    current_id: current,
    origin: origin({
      time: item.time,
      lat: item.lat,
      lon: item.lon,
      depth_km: item.depth_km,
      quality: item.quality ?? "",
    }),
    magnitudes: item.magnitude
      ? [
          {
            mag_type: item.magnitude.type,
            value: item.magnitude.value,
            uncertainty: null,
            n_used: item.n_stations,
          },
        ]
      : [],
    ...extra,
  })
}

function quakeAt(id: string): CatalogItem {
  const found = QUAKES.find((item) => item.id === id)
  if (!found) {
    throw new Error(`unknown quake ${id}`)
  }
  return found
}

async function openMap(page: Page, options: OpenOptions = {}) {
  await page.emulateMedia({ reducedMotion: "reduce" })
  await openApp(page, { size: BIG, ...options })
  await pushStations(page)
  await pushCatalog(page, QUAKES)
  await mapTab(page).click()
  await expect(mapTab(page)).toHaveAttribute("aria-selected", "true")
  await mapReady(page)
}

/** The left panel's 地圖 tab (the map's home, and the default left tab). */
function mapTab(page: Page) {
  return page.locator("[data-left-panel] [data-tab=map]")
}

async function mapReady(page: Page) {
  await expect(page.locator("[data-map] canvas")).toBeVisible()
  await page.waitForFunction(
    () => window.__QN_MAP?.isStyleLoaded() === true,
    null,
    {
      timeout: 20_000,
    }
  )
  await expect
    .poll(() => renderedCount(page, "stations"), { timeout: 15_000 })
    .toBeGreaterThan(0)
}

async function renderedCount(page: Page, layer: string): Promise<number> {
  return page.evaluate((id) => {
    const map = window.__QN_MAP
    if (!map?.getLayer(id)) {
      return -1
    }
    return map.queryRenderedFeatures({ layers: [id] }).length
  }, layer)
}

/** Ids (`code` or `id`) drawn on a layer. */
async function renderedIds(page: Page, layer: string): Promise<string[]> {
  return page.evaluate((id) => {
    const map = window.__QN_MAP
    if (!map?.getLayer(id)) {
      return []
    }
    const ids = map
      .queryRenderedFeatures({ layers: [id] })
      .map((feature) =>
        String(feature.properties?.code ?? feature.properties?.id ?? "")
      )
    return [...new Set(ids)].sort()
  }, layer)
}

async function shownStations(page: Page): Promise<Record<string, boolean>> {
  return page.evaluate(() => {
    const map = window.__QN_MAP
    const out: Record<string, boolean> = {}
    for (const feature of map?.querySourceFeatures("stations") ?? []) {
      const code = feature.properties?.code
      if (typeof code === "string") {
        out[code] = feature.properties?.shown === true
      }
    }
    return out
  })
}

async function eventKinds(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const map = window.__QN_MAP
    const kinds = (map?.querySourceFeatures("origin") ?? []).map((feature) =>
      String(feature.properties?.kind ?? "")
    )
    return [...new Set(kinds)].sort()
  })
}

async function jumpTo(page: Page, lon: number, lat: number, zoom: number) {
  await page.evaluate(
    ({ lon, lat, zoom }) => {
      window.__QN_MAP?.jumpTo({ center: [lon, lat], zoom })
    },
    { lon, lat, zoom }
  )
  await idle(page)
}

/** Waits until the map has stopped moving and drawn a frame since. */
async function idle(page: Page) {
  await page.waitForFunction(() => {
    const map = window.__QN_MAP
    return map !== undefined && !map.isMoving()
  })
  await page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        requestAnimationFrame(() => requestAnimationFrame(() => resolve()))
      })
  )
}

async function center(page: Page): Promise<{ lon: number; lat: number }> {
  return page.evaluate(() => {
    const value = window.__QN_MAP?.getCenter()
    return { lon: value?.lng ?? Number.NaN, lat: value?.lat ?? Number.NaN }
  })
}

/** The canvas point of a feature on `layer` whose code or id is `id`, once it is drawn there. */
async function featurePoint(
  page: Page,
  layer: string,
  id: string,
  lon: number,
  lat: number
): Promise<{ x: number; y: number }> {
  await page.waitForFunction(
    ({ layer, id, lon, lat }) => {
      const map = window.__QN_MAP
      if (!map?.getLayer(layer)) {
        return false
      }
      const at = map.project([lon, lat])
      return map
        .queryRenderedFeatures([at.x, at.y], { layers: [layer] })
        .some(
          (feature) =>
            feature.properties?.code === id || feature.properties?.id === id
        )
    },
    { layer, id, lon, lat },
    { timeout: 15_000 }
  )
  const point = await page.evaluate(
    ({ lon, lat }) => {
      const at = window.__QN_MAP?.project([lon, lat])
      return at ? { x: at.x, y: at.y } : null
    },
    { lon, lat }
  )
  if (!point) {
    throw new Error(`no point for ${id}`)
  }
  return point
}

async function stationPoint(page: Page, sta: string) {
  const item = spot(sta)
  return featurePoint(
    page,
    "stations",
    `${item.net}.${item.sta}`,
    item.lon,
    item.lat
  )
}

async function quakePoint(page: Page, id: string) {
  const item = quakeAt(id)
  return featurePoint(page, "catalog", id, item.lon, item.lat)
}

function canvas(page: Page) {
  return page.locator("[data-map] canvas")
}

/** Page coordinates of a map point (`map.project` is relative to the canvas). */
async function onPage(page: Page, point: { x: number; y: number }) {
  const box = await canvas(page).boundingBox()
  if (!box) {
    throw new Error("missing map canvas")
  }
  if (
    point.x < 4 ||
    point.y < 4 ||
    point.x > box.width - 4 ||
    point.y > box.height - 4
  ) {
    throw new Error(
      `map point ${Math.round(point.x)},${Math.round(point.y)} is outside the ${Math.round(box.width)}×${Math.round(box.height)} canvas`
    )
  }
  return { x: box.x + point.x, y: box.y + point.y }
}

/**
 * One click at a map point. Waits first so that two clicks in a row are not
 * a double-click (which MapLibre turns into a zoom).
 */
async function clickMap(
  page: Page,
  point: { x: number; y: number },
  button: "left" | "right" = "left"
) {
  await page.waitForTimeout(600)
  await idle(page)
  const at = await onPage(page, point)
  await page.mouse.click(at.x, at.y, { button })
}

/** The screen colour (r, g, b) at a map point, read back from a screenshot. */
async function dotCentre(
  page: Page,
  point: { x: number; y: number }
): Promise<number[]> {
  await page.waitForTimeout(600)
  await idle(page)
  const at = await onPage(page, point)
  const png = await page.screenshot({
    clip: { x: Math.floor(at.x), y: Math.floor(at.y), width: 1, height: 1 },
  })
  return page.evaluate(async (encoded) => {
    const image = new Image()
    image.src = `data:image/png;base64,${encoded}`
    await image.decode()
    const canvas = document.createElement("canvas")
    canvas.width = image.width
    canvas.height = image.height
    const context = canvas.getContext("2d")
    context?.drawImage(image, 0, 0)
    return Array.from(context?.getImageData(0, 0, 1, 1).data ?? []).slice(0, 3)
  }, png.toString("base64"))
}

async function hoverMap(page: Page, point: { x: number; y: number }) {
  const at = await onPage(page, point)
  await page.mouse.move(at.x, at.y)
}

/**
 * The helicorder is its own window: records the channels the page asks
 * `engine.openHelicorderWindow` to open (MockEngine itself records nothing).
 */
async function recordHelicorderWindows(page: Page) {
  await page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine & { heliWindows?: string[] }
    const opened: string[] = []
    engine.heliWindows = opened
    engine.openHelicorderWindow = (nslc?: string) => {
      opened.push(nslc ?? "")
      return Promise.resolve()
    }
  })
}

async function heliWindows(page: Page): Promise<string[]> {
  return page.evaluate(
    () =>
      (window.__QN_ENGINE as MockEngine & { heliWindows?: string[] })
        .heliWindows ?? []
  )
}

/** A view of eastern Taiwan where the stations and circles are apart. */
async function closeUp(page: Page) {
  await jumpTo(page, 121.6, 23.64, 7)
}

test("the base is one segmented control in the toolbar, bound to the store and remembered", async ({
  page,
}) => {
  // The map toggles are the engine's `map` section (docs/STATE.md,
  // "Settings sections").
  await keepStoreAcrossReloads(page)
  await openMap(page)
  const pressed = page.locator("[data-base][aria-pressed=true]")
  await expect(pressed).toHaveCount(1)
  await expect(page.locator("[data-base=standard]")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await expect(page.locator("[data-base]")).toHaveText(["標準", "地形", "街道"])
  const sources = () =>
    page.evaluate(() => Object.keys(window.__QN_MAP?.getStyle()?.sources ?? {}))

  await page.locator("[data-base=terrain]").click()
  await expect(pressed).toHaveCount(1)
  await expect(page.locator("[data-base=terrain]")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await expect.poll(sources).toContain("terrain")
  await expect.poll(sources).not.toContain("gsi")
  expect((await storedSettings(page)).map.base).toBe("terrain")

  await page.locator("[data-base=streets]").click()
  await page.locator("[data-base=streets]").click()
  await expect(pressed).toHaveCount(1)
  await expect.poll(sources).toContain("gsi")
  await expect.poll(sources).not.toContain("terrain")
  expect((await storedSettings(page)).map.base).toBe("streets")
  // The second click on the pressed base sends nothing.
  expect(await settingsSent(page, "map")).toEqual([
    { base: "terrain" },
    { base: "streets" },
  ])

  // Every toolbar control sits above the map; nothing floats over it but
  // the legend, which is drawn in the map's corner on purpose.
  const map = await canvas(page).boundingBox()
  if (!map) {
    throw new Error("missing map canvas")
  }
  const toolbar = await page
    .locator("[data-map] [data-ui=control]")
    .evaluateAll((nodes, top) => {
      const controls = nodes.filter(
        (node) => node.closest("[data-map-legend]") === null
      )
      return {
        count: controls.length,
        floating: controls.flatMap((node) => {
          const box = node.getBoundingClientRect()
          return box.width > 0 && box.bottom > top + 0.5
            ? [`${node.textContent?.trim() ?? ""} ${box.bottom}`]
            : []
        }),
      }
    }, map.y)
  expect(toolbar.count).toBeGreaterThan(0)
  expect(toolbar.floating).toEqual([])

  await page.reload()
  await pushStations(page)
  await mapReady(page)
  await expect(page.locator("[data-base=streets]")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await expect.poll(sources).toContain("gsi")
})

test("全部測站 fits every station; 事件 waits for an origin or reference and says why", async ({
  page,
}) => {
  await openMap(page)
  const fitEvent = page.locator("[data-map-fit=event]")
  await expect(fitEvent).toBeDisabled()
  await expect(
    page.locator("span:has(> [data-map-fit=event])")
  ).toHaveAttribute("title", "還沒有震源或目錄參考")

  await jumpTo(page, 124, 27, 8)
  await page.locator("[data-map-fit=stations]").click()
  await idle(page)
  const outside = await page.evaluate((spots) => {
    const bounds = window.__QN_MAP?.getBounds()
    return spots.flatMap((item) =>
      bounds?.contains([item.lon, item.lat]) ? [] : [item.sta]
    )
  }, SPOTS)
  expect(outside).toEqual([])

  const where = reference({ catalog_id: "quake-a", lat: 23.7, lon: 121.8 })
  await pushEvent(page, event({ reference: where }))
  await expect(fitEvent).toBeEnabled()
  await expect(
    page.locator("span:has(> [data-map-fit=event])")
  ).toHaveAttribute("title", "移到震源，沒有震源時移到目錄參考")
  await jumpTo(page, 119, 22, 6)
  await fitEvent.click()
  await idle(page)
  const at = await center(page)
  expect(Math.abs(at.lon - where.lon)).toBeLessThan(0.05)
  expect(Math.abs(at.lat - where.lat)).toBeLessThan(0.05)
})

test("目錄地震 and 測站代碼 toggle the overlays and are remembered", async ({
  page,
}) => {
  await keepStoreAcrossReloads(page)
  await openMap(page)
  await expect
    .poll(() => renderedIds(page, "catalog"))
    .toEqual(["quake-a", "quake-b", "quake-c"])
  await expect(page.locator("[data-station-code]")).toHaveCount(SPOTS.length)
  await expect(page.locator("[data-station-code='TW.NACB']")).toHaveText("NACB")

  await page.locator("[data-map-toggle=catalog]").uncheck()
  await expect.poll(() => renderedCount(page, "catalog")).toBe(0)
  await page.locator("[data-map-toggle=labels]").uncheck()
  await expect(page.locator("[data-station-code]")).toHaveCount(0)
  // The stations themselves stay.
  expect(await renderedCount(page, "stations")).toBeGreaterThan(0)
  // 定位圓 (showCircles) is not touched and stays on.
  expect((await storedSettings(page)).map).toEqual({
    base: "standard",
    intensity_scale: "cwa",
    mode: "locate",
    show_catalog: false,
    show_circles: true,
    show_labels: false,
  })

  await page.reload()
  await pushStations(page)
  await pushCatalog(page, QUAKES)
  await mapReady(page)
  await expect(page.locator("[data-map-toggle=catalog]")).not.toBeChecked()
  await expect(page.locator("[data-map-toggle=labels]")).not.toBeChecked()
  await expect(page.locator("[data-station-code]")).toHaveCount(0)
  expect(await renderedCount(page, "catalog")).toBe(0)

  await page.locator("[data-map-toggle=catalog]").check()
  await page.locator("[data-map-toggle=labels]").check()
  await expect.poll(() => renderedCount(page, "catalog")).toBe(3)
  await expect(page.locator("[data-station-code]")).toHaveCount(SPOTS.length)

  // Another window turns the codes off again: this one follows at once.
  await storeSettings(page, {
    type: "set",
    section: "map",
    patch: { show_labels: false },
  })
  await expect(page.locator("[data-map-toggle=labels]")).not.toBeChecked()
  await expect(page.locator("[data-station-code]")).toHaveCount(0)
})

test("a station dot is filled while it has a wave row, and a click toggles its vertical channel", async ({
  page,
}) => {
  await openMap(page)
  const expected = Object.fromEntries(
    SPOTS.map((item) => [
      `${item.net}.${item.sta}`,
      !["HWAB", "CHGB", "LYUB"].includes(item.sta),
    ])
  )
  await expect.poll(() => shownStations(page)).toEqual(expected)
  // The code beside a filled dot is drawn in the foreground, the others
  // muted; the accent is the current event's alone (docs/CHARTS.md 1.2).
  const colors = await page.evaluate(() => {
    // A fresh probe per token: WebKit can hand back a reused probe's first
    // colour after its style changes.
    const tokenColor = (name: string) => {
      const probe = document.createElement("span")
      probe.style.color = `var(${name})`
      document.body.append(probe)
      const value = getComputedStyle(probe).color
      probe.remove()
      return value
    }
    const foreground = tokenColor("--foreground")
    const accent = tokenColor("--accent")
    const color = (code: string) => {
      const node = document.querySelector(`[data-station-code='${code}']`)
      return node ? getComputedStyle(node).color : ""
    }
    return {
      foreground,
      accent,
      shown: color("TW.NACB"),
      outlined: color("TW.HWAB"),
    }
  })
  expect(colors.shown).toBe(colors.foreground)
  expect(colors.outlined).not.toBe(colors.foreground)
  expect(colors.shown).not.toBe(colors.accent)

  await closeUp(page)
  const hwab = await stationPoint(page, "HWAB")
  // The dot itself, as drawn: filled in the foreground with a wave row,
  // hollow (the basemap through its centre) without one. The legend starts
  // collapsed, so it cannot sit over either dot.
  await expect(page.locator("[data-map-legend]")).toHaveAttribute(
    "data-map-legend-open",
    "false"
  )
  const foreground = colors.foreground.match(/\d+/g)?.map(Number) ?? []
  const isForeground = (pixel: number[]) =>
    pixel.length === 3 &&
    pixel.every((value, index) => Math.abs(value - foreground[index]) <= 24)
  expect(
    isForeground(await dotCentre(page, await stationPoint(page, "NACB")))
  ).toBe(true)
  expect(isForeground(await dotCentre(page, hwab))).toBe(false)

  await clickMap(page, hwab)
  await expect
    .poll(async () => (await mainView(page))?.rows)
    .toEqual([...DEFAULT_ROWS, "TW.HWAB..BHZ"])
  await expect
    .poll(async () => (await shownStations(page))["TW.HWAB"])
    .toBe(true)

  await clickMap(page, hwab)
  await expect
    .poll(async () => (await mainView(page))?.rows)
    .toEqual(DEFAULT_ROWS)
  await expect
    .poll(async () => (await shownStations(page))["TW.HWAB"])
    .toBe(false)

  const nacb = await stationPoint(page, "NACB")
  await clickMap(page, nacb)
  await expect
    .poll(async () => (await mainView(page))?.rows)
    .toEqual(DEFAULT_ROWS.filter((row) => row !== "TW.NACB..BHZ"))
  await expect
    .poll(async () => (await shownStations(page))["TW.NACB"])
    .toBe(false)
})

test("a station hover shows its code, name and channels", async ({ page }) => {
  await openMap(page)
  await closeUp(page)
  const hwab = await stationPoint(page, "HWAB")
  await hoverMap(page, hwab)
  const tip = page.locator("[data-map-tip=station]")
  await expect(tip).toBeVisible()
  await expect(tip).toContainText("TW.HWAB")
  await expect(tip).toContainText("Hualien")
  await expect(tip).toContainText("BH ZNE")
  expect(
    await canvas(page).evaluate((node) => getComputedStyle(node).cursor)
  ).toBe("pointer")
})

test("a right-click on a station opens the station menu; elsewhere nothing opens", async ({
  page,
}) => {
  await openMap(page)
  await closeUp(page)
  const chgb = await stationPoint(page, "CHGB")
  await clickMap(page, chgb, "right")
  const menu = page.locator("[data-station-menu]")
  await expect(menu).toBeVisible()
  await expect(menu).toContainText("TW.CHGB")
  // CHGB has one instrument (BH): one analysis item. The harness has no live
  // source, so the last item removes the station from the workspace.
  await expect(menu.locator("[data-menu]")).toHaveText([
    "加入垂直分量",
    "加入三分量",
    "從波形列移除",
    "進階地動與震度分析（新視窗）",
    "在連續記錄圖顯示",
    "在地圖上顯示",
    "從工作區移除此測站",
  ])
  await expect(menu.locator("[data-menu=remove-all]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  await menu.locator("[data-menu=add-three]").click()
  await expect(menu).toBeHidden()
  await expect
    .poll(async () => (await mainView(page))?.rows)
    .toEqual([...DEFAULT_ROWS, "TW.CHGB..BHZ", "TW.CHGB..BHN", "TW.CHGB..BHE"])

  await clickMap(page, chgb, "right")
  await expect(menu).toBeVisible()
  await menu.locator("[data-menu=remove-all]").click()
  await expect
    .poll(async () => (await mainView(page))?.rows)
    .toEqual(DEFAULT_ROWS)

  // Open water: no station, no menu.
  const water = await page.evaluate(() => {
    const at = window.__QN_MAP?.project([122.4, 23.3])
    return at ? { x: at.x, y: at.y } : null
  })
  if (!water) {
    throw new Error("no water point")
  }
  await clickMap(page, water, "right")
  await page.waitForTimeout(300)
  await expect(menu).toHaveCount(0)

  // 在連續記錄圖顯示 opens the helicorder window on that station's vertical.
  await recordHelicorderWindows(page)
  await clickMap(page, chgb, "right")
  await menu.locator("[data-menu=helicorder]").click()
  await expect.poll(() => heliWindows(page)).toEqual(["TW.CHGB..BHZ"])
})

test("a catalogue circle loads the earthquake at once, never asking, even with unsaved edits", async ({
  page,
}) => {
  await openMap(page)
  await closeUp(page)
  const a = await quakePoint(page, "quake-a")
  await hoverMap(page, a)
  const tip = page.locator("[data-map-tip=catalog]")
  await expect(tip).toContainText("mb 4.6")
  await expect(tip).toContainText("Off Hualien, Taiwan")
  await expect(tip).toContainText("點一下載入這個地震")

  const modal = page.locator("[data-modal=confirm]")
  await clickMap(page, a)
  await expect
    .poll(() => commandsOf(page, "load_catalog_event"))
    .toEqual([{ type: "load_catalog_event", id: "quake-a" }])
  await expect(modal).toHaveCount(0)

  // Unsaved edits: loading adds an event and discards nothing, so it does not ask.
  await pushEvent(
    page,
    event({
      dirty: true,
      events: [workspaceEvent("e1", 1, { dirty: true, edited: true })],
      current_id: "e1",
    })
  )
  const b = await quakePoint(page, "quake-b")
  await clickMap(page, b)
  await expect
    .poll(async () => (await commandsOf(page, "load_catalog_event")).at(-1))
    .toEqual({ type: "load_catalog_event", id: "quake-b" })
  await page.waitForTimeout(300)
  await expect(modal).toHaveCount(0)
  expect(await commandsOf(page, "load_catalog_event")).toHaveLength(2)
  expect(await commandsOf(page, "save_event")).toHaveLength(0)

  // While a job runs a circle still loads: loading cancels the job.
  await pushEvent(
    page,
    event({
      pending: "picking",
      progress: { stage: "picking", done: 0, total: 0, rows: [] },
    })
  )
  await hoverMap(page, a)
  await expect(tip).toContainText("點一下載入這個地震")
  await clickMap(page, a)
  await expect
    .poll(() => commandsOf(page, "load_catalog_event"))
    .toHaveLength(3)
  await expect(modal).toHaveCount(0)
})

test("every located workspace event is drawn with its #n, the current one in the accent", async ({
  page,
}) => {
  await openMap(page)
  await closeUp(page)
  await pushEvent(page, workspaceView("e1"))
  await expect.poll(() => renderedIds(page, "workspace")).toEqual(["e3"])
  await expect
    .poll(() => renderedIds(page, "workspace-current"))
    .toEqual(["e1"])

  // Labels: the unlocated #2 has none; the current one is drawn last, on top.
  const labels = page.locator("[data-workspace-label]")
  await expect(labels).toHaveText(["#3", "#1"])
  await expect(page.locator("[data-workspace-label=e1]")).toHaveAttribute(
    "data-current",
    "true"
  )
  await expect(page.locator("[data-workspace-label=e3]")).toHaveAttribute(
    "data-current",
    "false"
  )
  await expect(page.locator("[data-workspace-label=e2]")).toHaveCount(0)
  const colors = await page.evaluate(() => {
    const probe = document.createElement("span")
    probe.style.color = "var(--accent)"
    document.body.append(probe)
    const accent = getComputedStyle(probe).color
    probe.remove()
    const color = (id: string) => {
      const node = document.querySelector(`[data-workspace-label='${id}']`)
      return node ? getComputedStyle(node).color : ""
    }
    return { accent, current: color("e1"), other: color("e3") }
  })
  expect(colors.current).toBe(colors.accent)
  expect(colors.other).not.toBe(colors.accent)
  expect(colors.other).not.toBe("")

  // The labels do not follow 測站代碼.
  await page.locator("[data-map-toggle=labels]").uncheck()
  await expect(page.locator("[data-station-code]")).toHaveCount(0)
  await expect(labels).toHaveCount(2)

  // Another current event moves the accent.
  await pushEvent(page, workspaceView("e3", { revision: 2 }))
  await expect.poll(() => renderedIds(page, "workspace")).toEqual(["e1"])
  await expect
    .poll(() => renderedIds(page, "workspace-current"))
    .toEqual(["e3"])
  await expect(labels).toHaveText(["#1", "#3"])
  await expect(page.locator("[data-workspace-label=e3]")).toHaveAttribute(
    "data-current",
    "true"
  )
})

test("a click on another workspace event makes it current; the current one only says so", async ({
  page,
}) => {
  await openMap(page)
  await closeUp(page)
  await pushEvent(page, workspaceView("e1"))
  const three = await featurePoint(
    page,
    "workspace",
    "e3",
    MINE.three.lon,
    MINE.three.lat
  )
  await hoverMap(page, three)
  const tip = page.locator("[data-map-tip=workspace]")
  await expect(tip).toBeVisible()
  await expect(tip).toContainText("#3")
  await expect(tip).toContainText("ML 2.5")
  await expect(tip).toContainText("深 21.4 km")
  await expect(tip).toContainText(clock(Math.round(LIVE_T0 + 30)).slice(0, 8))
  await expect(tip).toContainText("點一下設為目前事件")

  const one = await featurePoint(
    page,
    "workspace-current",
    "e1",
    MINE.one.lon,
    MINE.one.lat
  )
  await hoverMap(page, one)
  await expect(tip).toContainText("#1")
  await expect(tip).toContainText("ML 3.8")
  await expect(tip).toContainText("目前事件")
  await expect(tip).not.toContainText("點一下")
  // The current one is current already: a click sends nothing.
  await clickMap(page, one)
  await page.waitForTimeout(300)
  expect(await commandsOf(page, "select_event")).toEqual([])

  await clickMap(page, three)
  await expect
    .poll(() => commandsOf(page, "select_event"))
    .toEqual([{ type: "select_event", id: "e3" }])
  await expect(page.locator("[data-modal=confirm]")).toHaveCount(0)
  expect(await commandsOf(page, "load_catalog_event")).toEqual([])
  expect(await commandsOf(page, "open_auto_event")).toEqual([])
  // The engine's answer makes #3 the accent one.
  await expect
    .poll(() => renderedIds(page, "workspace-current"))
    .toEqual(["e3"])
})

test("while a job runs, a workspace event click sends nothing", async ({
  page,
}) => {
  await openMap(page)
  await closeUp(page)
  await pushEvent(
    page,
    workspaceView("e1", {
      pending: "picking",
      progress: { stage: "picking", done: 0, total: 0, rows: [] },
    })
  )
  const three = await featurePoint(
    page,
    "workspace",
    "e3",
    MINE.three.lon,
    MINE.three.lat
  )
  await hoverMap(page, three)
  await expect(page.locator("[data-map-tip=workspace]")).toContainText(
    "工作進行中"
  )
  await clickMap(page, three)
  await page.waitForTimeout(300)
  expect(await commandsOf(page, "select_event")).toEqual([])
})

// The legend keys every mark (with the magnitude sizes), starts collapsed,
// and remembers the user's toggle; a metric scale bar.
test("the legend starts collapsed, opens to the size key, its toggle is kept with the layout, and the map has a scale bar", async ({
  page,
}) => {
  await openMap(page)
  const legend = page.locator("[data-map-legend]")
  const toggle = page.locator("[data-map-legend-toggle]")
  await expect(legend).toHaveAttribute("data-map-legend-open", "false")
  await expect(toggle).toHaveAttribute("aria-expanded", "false")
  await expect(legend.locator("[data-map-legend-body]")).toHaveCount(0)
  const scale = page.locator("[data-map] .maplibregl-ctrl-scale")
  await expect(scale).toBeVisible()
  await expect(scale).toHaveText(/\d+\s*(km|m)$/)

  await toggle.click()
  await expect(legend).toHaveAttribute("data-map-legend-open", "true")
  await expect(toggle).toHaveAttribute("aria-expanded", "true")
  await expect(
    legend.locator("[data-map-legend-size] [data-map-legend-magnitude]")
  ).toHaveCount(3)
  await expect(legend.locator("[data-map-legend-health]")).toHaveCount(4)
  // The key only: it takes no clicks, the map under it does.
  await expect(legend.locator("[data-map-legend-body]")).toHaveCSS(
    "pointer-events",
    "none"
  )
  await expect
    .poll(async () => (await storedLayout(page))?.map_legend)
    .toEqual({ locate: true, intensity: false })

  await toggle.click()
  await expect(legend).toHaveAttribute("data-map-legend-open", "false")
  await expect(legend.locator("[data-map-legend-body]")).toHaveCount(0)
  await expect
    .poll(async () => (await storedLayout(page))?.map_legend)
    .toEqual({ locate: false, intensity: false })
})

test("the loaded earthquake has an accent ring", async ({ page }) => {
  await openMap(page)
  await expect.poll(() => renderedIds(page, "catalog-loaded")).toEqual([])
  await pushEvent(
    page,
    event({
      reference: reference({ catalog_id: "quake-b", lat: 23.25, lon: 121.62 }),
    })
  )
  await expect
    .poll(() => renderedIds(page, "catalog-loaded"))
    .toEqual(["quake-b"])
  await pushEvent(
    page,
    event({
      reference: reference({ catalog_id: "quake-c", lat: 24.05, lon: 122.2 }),
    })
  )
  await expect
    .poll(() => renderedIds(page, "catalog-loaded"))
    .toEqual(["quake-c"])
})

test("the origin is a star with its ERH circle, the reference a hollow circle, and each fits the map once", async ({
  page,
}) => {
  await openMap(page)
  await expect.poll(() => eventKinds(page)).toEqual([])
  const where = reference({ catalog_id: "quake-a", lat: 23.7, lon: 121.8 })

  // A loaded catalogue event: the reference circle, and one fit to it.
  await pushEvent(page, event({ reference: where }))
  await expect.poll(() => eventKinds(page)).toEqual(["reference"])
  await idle(page)
  let at = await center(page)
  expect(Math.abs(at.lon - where.lon)).toBeLessThan(0.05)
  expect(Math.abs(at.lat - where.lat)).toBeLessThan(0.05)
  await expect.poll(() => renderedCount(page, "reference")).toBeGreaterThan(0)

  // An edit of the same event does not fit again.
  await jumpTo(page, 120.2, 22.4, 7)
  await pushEvent(
    page,
    event({
      revision: 2,
      reference: where,
      dirty: true,
      picks: [pick("TW.NACB..BHZ", "P", LIVE_T0 + 30)],
    })
  )
  await page.waitForTimeout(300)
  at = await center(page)
  expect(Math.abs(at.lon - 120.2)).toBeLessThan(0.01)

  // The first origin: star and ERH circle, and one fit to it.
  const located = origin({ lat: 23.952, lon: 121.604, erh_km: 5 })
  await pushEvent(
    page,
    event({ revision: 3, reference: where, origin: located })
  )
  await expect
    .poll(() => eventKinds(page))
    .toEqual(["erh", "origin", "reference"])
  await idle(page)
  at = await center(page)
  expect(Math.abs(at.lon - 121.604)).toBeLessThan(0.05)
  expect(Math.abs(at.lat - 23.952)).toBeLessThan(0.05)
  await expect.poll(() => renderedCount(page, "origin")).toBeGreaterThan(0)
  await expect.poll(() => renderedCount(page, "origin-erh")).toBeGreaterThan(0)
  await expect.poll(() => renderedCount(page, "reference")).toBeGreaterThan(0)

  // A relocation does not fit again.
  await jumpTo(page, 120.2, 22.4, 7)
  await pushEvent(
    page,
    event({ revision: 4, reference: where, origin: { ...located, lat: 23.9 } })
  )
  await page.waitForTimeout(300)
  at = await center(page)
  expect(Math.abs(at.lon - 120.2)).toBeLessThan(0.01)
  // Without ERH there is no circle.
  await pushEvent(
    page,
    event({
      revision: 5,
      reference: where,
      origin: { ...located, erh_km: null },
    })
  )
  await expect.poll(() => eventKinds(page)).toEqual(["origin", "reference"])
})

test("the map stays mounted while the left panel shows 頻道", async ({
  page,
}) => {
  await openMap(page)
  await canvas(page).evaluate((node) => {
    node.dataset.token = "kept"
  })
  await page.locator("[data-left-panel] [data-tab=channels]").click()
  await expect(page.locator("[data-map]")).toBeHidden()
  await expect(page.locator("[data-panel=channels]")).toBeVisible()
  await mapTab(page).click()
  await expect(canvas(page)).toBeVisible()
  await expect(canvas(page)).toHaveAttribute("data-token", "kept")
})

/** Codes of the station-code labels, in DOM order. */
async function codeOrder(page: Page): Promise<string[]> {
  return page
    .locator("[data-map] [data-station-code]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-station-code") ?? "")
    )
}

/**
 * The labels' order as drawn: unused stations at the bottom, then used, each
 * in station-list order (`stationCollection`).
 */
function expectedCodeOrder(used: (code: string) => boolean): string[] {
  const codes = SPOTS.map((item) => `${item.net}.${item.sta}`)
  return [
    ...codes.filter((code) => !used(code)),
    ...codes.filter((code) => used(code)),
  ]
}

/** Gives every station-code label a token, to tell kept nodes from new ones. */
async function tokenCodes(page: Page, token: string) {
  await page
    .locator("[data-map] [data-station-code]")
    .evaluateAll((nodes, value) => {
      for (const node of nodes) {
        ;(node as HTMLElement).dataset.token = value
      }
    }, token)
}

async function codeTokens(page: Page): Promise<Record<string, string>> {
  return page
    .locator("[data-map] [data-station-code]")
    .evaluateAll((nodes) =>
      Object.fromEntries(
        nodes.map((node) => [
          node.getAttribute("data-station-code") ?? "",
          (node as HTMLElement).dataset.token ?? "",
        ])
      )
    )
}

/** Counts `setData` on every GeoJSON source of the map from now on. */
async function countSetData(page: Page) {
  await page.evaluate(() => {
    const map = window.__QN_MAP
    const box = window as unknown as { __qnSetData: number }
    box.__qnSetData = 0
    if (!map) {
      return
    }
    for (const id of Object.keys(map.getStyle().sources)) {
      const source = map.getSource(id) as
        | { setData?: (...args: unknown[]) => unknown; __qnCounted?: boolean }
        | undefined
      if (!source?.setData || source.__qnCounted) {
        continue
      }
      const write = source.setData.bind(source)
      source.setData = (...args: unknown[]) => {
        box.__qnSetData += 1
        return write(...args)
      }
      source.__qnCounted = true
    }
  })
}

const setDataCount = (page: Page) =>
  page.evaluate(
    () => (window as unknown as { __qnSetData: number }).__qnSetData
  )

test("a station hover tip follows the pointer and goes when the pointer leaves the station", async ({
  page,
}) => {
  await openMap(page)
  await closeUp(page)
  const hwab = await stationPoint(page, "HWAB")
  await hoverMap(page, hwab)
  const tip = page.locator("[data-map-tip=station]")
  await expect(tip).toBeVisible()
  await expect(tip).toContainText("TW.HWAB")
  // The tip keeps 12 px from the pointer, flipped near the right and bottom
  // edges (mapTipStyle), and moves with it.
  const size = await canvas(page).evaluate((node) => ({
    width: node.clientWidth,
    height: node.clientHeight,
  }))
  const expected = (x: number, y: number) => {
    const flipX = x > size.width - 220
    const flipY = y > size.height - 84
    return [
      flipX ? null : x + 12,
      flipX ? Math.max(4, size.width - x + 12) : null,
      flipY ? null : y + 12,
      flipY ? Math.max(4, size.height - y + 12) : null,
    ].map((value) => (value === null ? null : Math.round(value * 100) / 100))
  }
  const placed = () =>
    tip.evaluate((node) => {
      const style = (node as HTMLElement).style
      return [style.left, style.right, style.top, style.bottom].map((value) =>
        value === "" ? null : Math.round(Number.parseFloat(value) * 100) / 100
      )
    })
  // The pointer lands on whole page pixels.
  const box = await canvas(page).boundingBox()
  if (!box) {
    throw new Error("missing map canvas")
  }
  const pointer = async (x: number, y: number) => {
    const px = Math.round(box.x + x)
    const py = Math.round(box.y + y)
    await page.mouse.move(px, py)
    return { x: px - box.x, y: py - box.y }
  }
  const at = await pointer(hwab.x, hwab.y)
  await expect.poll(placed).toEqual(expected(at.x, at.y))
  const moved = await pointer(hwab.x + 2, hwab.y + 1)
  await expect.poll(placed).toEqual(expected(moved.x, moved.y))
  await expect(tip).toContainText("TW.HWAB")

  // Another station swaps the text.
  const nacb = await stationPoint(page, "NACB")
  await hoverMap(page, nacb)
  await expect(tip).toContainText("TW.NACB")
  await expect(tip).toContainText("Nanao")

  // Off every feature the tip and the pointer cursor go.
  await hoverMap(page, { x: nacb.x + 60, y: nacb.y - 60 })
  await expect(page.locator("[data-map-tip]")).toHaveCount(0)
  expect(
    await canvas(page).evaluate((node) => getComputedStyle(node).cursor)
  ).not.toBe("pointer")
})

test("station codes keep their order and nodes, and redraw when their stations change", async ({
  page,
}) => {
  await openMap(page)
  const unshown = new Set(["TW.HWAB", "TW.CHGB", "TW.LYUB"])
  await expect
    .poll(() => codeOrder(page))
    .toEqual(expectedCodeOrder((code) => !unshown.has(code)))

  // A notice that changes no label keeps every label node.
  await tokenCodes(page, "a")
  await pushEvent(page, event({ revision: 2 }))
  await pushCatalog(page, QUAKES.slice(0, 2))
  await page.waitForTimeout(300)
  expect(Object.values(await codeTokens(page))).toEqual(SPOTS.map(() => "a"))

  // A wave row change recolours and reorders the labels.
  await closeUp(page)
  await clickMap(page, await stationPoint(page, "HWAB"))
  await expect
    .poll(() => codeOrder(page))
    .toEqual(
      expectedCodeOrder((code) => code === "TW.HWAB" || !unshown.has(code))
    )

  // A new station gets a label; a dropped one loses it.
  const more = [
    ...SPOTS.filter((item) => item.sta !== "KMNB"),
    { net: "TW", sta: "NEWB", loc: "", lat: 23.5, lon: 121.4, name: "New" },
  ]
  await notice(page, { type: "stations", stations: stationList(more) })
  await expect(page.locator("[data-station-code='TW.NEWB']")).toHaveText("NEWB")
  await expect(page.locator("[data-station-code='TW.KMNB']")).toHaveCount(0)
  await expect(page.locator("[data-station-code]")).toHaveCount(more.length)
})

test("station codes sit 8 px right of their dots and follow a pan", async ({
  page,
}) => {
  await openMap(page)
  await closeUp(page)
  const placed = async () => {
    const box = await canvas(page).boundingBox()
    return page.evaluate(
      ({ x0, y0, spots }) => {
        const map = window.__QN_MAP
        return spots.map(({ code, lon, lat }) => {
          const at = map?.project([lon, lat])
          const node = document.querySelector(`[data-station-code='${code}']`)
          const rect = node?.getBoundingClientRect()
          return {
            code,
            dx: rect && at ? rect.left - (x0 + at.x) : Number.NaN,
            dy:
              rect && at
                ? rect.top + rect.height / 2 - (y0 + at.y)
                : Number.NaN,
          }
        })
      },
      {
        x0: box?.x ?? 0,
        y0: box?.y ?? 0,
        spots: ["NACB", "HWAB", "YULB"].map((sta) => {
          const item = spot(sta)
          return {
            code: `${item.net}.${item.sta}`,
            lon: item.lon,
            lat: item.lat,
          }
        }),
      }
    )
  }
  const check = (items: { code: string; dx: number; dy: number }[]) => {
    for (const item of items) {
      expect(Math.abs(item.dx - 8), item.code).toBeLessThanOrEqual(1)
      expect(Math.abs(item.dy), item.code).toBeLessThanOrEqual(1)
    }
  }
  check(await placed())
  await jumpTo(page, 121.3, 23.5, 7.4)
  check(await placed())
})

test("a hidden map writes nothing to its sources and catches up when shown", async ({
  page,
}) => {
  await openMap(page)
  await page.locator("[data-left-panel] [data-tab=channels]").click()
  await expect(page.locator("[data-panel=channels]")).toBeVisible()
  await countSetData(page)

  const more = [
    ...SPOTS,
    { net: "TW", sta: "NEWB", loc: "", lat: 23.5, lon: 121.4, name: "New" },
  ]
  await notice(page, { type: "stations", stations: stationList(more) })
  await pushEvent(page, event({ revision: 2, origin: origin() }))
  await pushCatalog(page, QUAKES.slice(0, 1))
  await page.waitForTimeout(300)
  expect(await setDataCount(page)).toBe(0)
  await expect(page.locator("[data-station-code='TW.NEWB']")).toHaveCount(0)

  await mapTab(page).click()
  await expect(canvas(page)).toBeVisible()
  await expect(page.locator("[data-station-code='TW.NEWB']")).toHaveText("NEWB")
  await expect.poll(() => eventKinds(page)).toContain("origin")
  await expect.poll(() => renderedIds(page, "catalog")).toEqual(["quake-a"])
  expect(await setDataCount(page)).toBeGreaterThan(0)

  // Hiding and showing it again with nothing new writes nothing.
  const written = await setDataCount(page)
  await page.locator("[data-left-panel] [data-tab=channels]").click()
  await expect(page.locator("[data-panel=channels]")).toBeVisible()
  await mapTab(page).click()
  await expect(canvas(page)).toBeVisible()
  await page.waitForTimeout(300)
  expect(await setDataCount(page)).toBe(written)
})

test("a view that changes only the job progress writes nothing to the map and keeps its nodes", async ({
  page,
}) => {
  await openMap(page)
  // A job on a located workspace: stations, workspace events and the origin
  // are all drawn, and the engine resends the whole view with each progress.
  const job = (done: number, extra: Partial<EventView> = {}) =>
    workspaceView("e1", {
      revision: 2,
      pending: "picking",
      progress: { stage: "picking", done, total: 10, rows: [] },
      ...extra,
    })
  await pushEvent(page, job(1))
  await expect
    .poll(() => renderedIds(page, "workspace-current"))
    .toEqual(["e1"])
  await expect(page.locator("[data-workspace-label]")).toHaveText(["#3", "#1"])
  await expect.poll(() => eventKinds(page)).toContain("origin")
  await page.waitForTimeout(300)
  await tokenCodes(page, "kept")
  await page
    .locator("[data-workspace-label]")
    .evaluateAll((nodes) =>
      nodes.forEach((node) => ((node as HTMLElement).dataset.token = "kept"))
    )
  await countSetData(page)

  await pushEvent(page, job(2))
  await pushEvent(page, job(3))
  // The job bar draws the last count, so both views arrived.
  await expect(page.locator("[data-job-count]")).toContainText("3 / 10")
  await page.waitForTimeout(300)
  expect(await setDataCount(page)).toBe(0)
  expect(Object.values(await codeTokens(page))).toEqual(SPOTS.map(() => "kept"))
  expect(
    await page
      .locator("[data-workspace-label]")
      .evaluateAll((nodes) =>
        nodes.map((node) => (node as HTMLElement).dataset.token ?? "")
      )
  ).toEqual(["kept", "kept"])

  // Any other change still redraws: the origin moves with the next progress.
  const moved = origin({ lat: 23.3, lon: 121.9, quality: "B" })
  await pushEvent(page, job(4, { origin: moved }))
  await expect.poll(() => setDataCount(page)).toBeGreaterThan(0)
})

test("a station click fills an empty wave pane", async ({ page }) => {
  await openMap(page, { query: "rows=0" })
  await expect(page.locator("[data-waves-empty]")).toHaveText(
    "在左側「測站」點分量，或在地圖上點測站，把波形加進來。"
  )
  await expect
    .poll(() => shownStations(page))
    .toMatchObject({
      "TW.NACB": false,
    })
  await closeUp(page)
  const nacb = await stationPoint(page, "NACB")
  await clickMap(page, nacb)
  await expect
    .poll(async () => (await storedLayout(page))?.rows)
    .toEqual([{ nslc: "TW.NACB..BHZ", kind: "wave" }])
  await expect
    .poll(async () => (await mainView(page))?.rows)
    .toEqual(["TW.NACB..BHZ"])
  await expect(page.locator("[data-waves-empty]")).toHaveCount(0)
  await expect
    .poll(async () => (await shownStations(page))["TW.NACB"])
    .toBe(true)
})

for (const item of SIZES) {
  test(`map layout holds at ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await openMap(page, {
      size: { width: item.width, height: item.height },
      theme: item.theme,
    })
    await pushEvent(
      page,
      event({
        reference: reference({ catalog_id: "quake-a", lat: 23.7, lon: 121.8 }),
        origin: origin({ erh_km: 4 }),
      })
    )
    await expect.poll(() => renderedCount(page, "origin")).toBeGreaterThan(0)
    await expect(page.locator("[data-station-code]")).toHaveCount(SPOTS.length)
    await expect(page.locator("[data-map-fit=event]")).toBeEnabled()
    await idle(page)
    await page.screenshot({ path: `${shots}/${item.width}-${item.theme}.png` })
    // Zoomed to the event, most station codes sit off the map, clipped away.
    expect((await leaveOffMapCodes(page)).length).toBeGreaterThan(0)
    await assertLayout(page)

    // Fitted to every station, every station dot and code is on the map.
    await page.locator("[data-map-fit=stations]").click()
    await idle(page)
    await page.waitForTimeout(300)
    await restoreCodes(page)
    expect(await stationsOffMap(page)).toEqual([])
    expect(await leaveOffMapCodes(page)).toEqual([])
    await page.screenshot({
      path: `${shots}/${item.width}-${item.theme}-stations.png`,
    })
    await assertLayout(page)
  })
}

// Every code is drawn 8 px right of its dot and is about 25 px wide. In the
// 320 px left panel the fit is bound by the width, so with a flat padding the
// easternmost codes (HWAB, NACB, LYUB) stuck 1-5 px out of the map's right
// edge. 全部測站 pads its right side for the offset and the widest code.
test("全部測站 leaves every station code wholly on the map", async ({
  page,
}) => {
  await openMap(page)
  await page.locator("[data-map-fit=stations]").click()
  await idle(page)
  expect(await leaveOffMapCodes(page)).toEqual([])
})

/** Stations whose dot `map.project` puts outside the map canvas. */
async function stationsOffMap(page: Page): Promise<string[]> {
  return page.evaluate((spots) => {
    const map = window.__QN_MAP
    if (!map) {
      throw new Error("missing map")
    }
    const { clientWidth: width, clientHeight: height } = map.getCanvas()
    return spots.flatMap((item) => {
      const at = map.project([item.lon, item.lat])
      return at.x >= 0 && at.x <= width && at.y >= 0 && at.y <= height
        ? []
        : [item.sta]
    })
  }, SPOTS)
}

/**
 * Drops station codes that are not wholly on the map from the layout check:
 * the map clips them, and panning a map cuts labels at its edge by design.
 * Returns the codes it dropped, each with how far (px) it sticks out.
 */
async function leaveOffMapCodes(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const map = document
      .querySelector("[data-map] canvas")
      ?.getBoundingClientRect()
    if (!map) {
      throw new Error("missing map canvas")
    }
    const dropped: string[] = []
    for (const node of document.querySelectorAll<HTMLElement>(
      "[data-station-code]"
    )) {
      const rect = node.getBoundingClientRect()
      const out = Math.max(
        map.left - rect.left,
        rect.right - map.right,
        map.top - rect.top,
        rect.bottom - map.bottom
      )
      if (out > 0) {
        node.removeAttribute("data-ui")
        dropped.push(`${node.dataset.stationCode ?? ""} ${out.toFixed(1)}`)
      }
    }
    return dropped
  })
}

async function restoreCodes(page: Page) {
  await page.evaluate(() => {
    for (const node of document.querySelectorAll<HTMLElement>(
      "[data-station-code]"
    )) {
      node.setAttribute("data-ui", "label")
    }
  })
}
