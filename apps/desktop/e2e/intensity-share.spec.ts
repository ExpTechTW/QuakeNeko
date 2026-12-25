import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import type {
  IntensityPngRequest,
  MockEngine,
  ScaleReading,
  StationIntensity,
  StationScales,
} from "../src/engine/client.ts"
import {
  LIVE_T0,
  openApp,
  pushStations,
  shotsDir,
  SPOTS,
} from "./helpers-event.ts"

/**
 * 分享震度圖 (the map's 震度 mode): the toolbar button waits for a reading
 * that measured a station, and its dialog draws, copies and saves the map
 * through the engine (`renderIntensityPng` / `saveIntensityPng`) with the
 * scale and window the map shows. The mock engine draws a 1×1 placeholder
 * per theme and records every request; the first reading is held back so
 * the button can be seen before it.
 */

const shots = shotsDir("intensity-share")
const BIG = { width: 1600, height: 1000 }

const TIP_READING = "震度還在計算中，有測站測得震度後才能分享"
const TIP_EMPTY = "這個時間窗沒有測站測得震度"
const TIP_READY = "將目前顯示的震度分布圖輸出成 1920×1080 圖片分享"
const COPIED = "已複製 1920×1080 震度分布圖到剪貼簿。"
const SAVED = "已儲存震度分布圖。"

test.beforeAll(() => {
  mkdirSync(shots, { recursive: true })
})

function reading(value: number, cls: string, level: number): ScaleReading {
  return { value, class: cls, level }
}

function scales(cls: string, level: number, value: number): StationScales {
  return {
    cwa: reading(value, cls, level),
    cwa_old: reading(value, String(Math.min(7, level)), Math.min(7, level)),
    jma: reading(value, cls, level),
    lpgm: reading(0.5, "0", 0),
    mmi: reading(level + 1, "III", level + 1),
    csis: reading(level + 1, "III", level + 1),
    pga_gal: 2 ** level,
    pga_axis_gal: 1.5 * 2 ** level,
    pgv_cm_s: 0.2 * 2 ** level,
  }
}

const READINGS: [string, string, number, number][] = [
  ["NACB", "4", 4, 4.2],
  ["HWAB", "3", 3, 3.1],
  ["YULB", "2", 2, 2.3],
]

function stations(status: StationIntensity["status"]): StationIntensity[] {
  return READINGS.flatMap(([sta, cls, level, value]) => {
    const spot = SPOTS.find((s) => s.sta === sta)
    if (!spot) {
      return []
    }
    return [
      {
        station: `${spot.net}.${spot.sta}`,
        name: spot.name,
        lat: spot.lat,
        lon: spot.lon,
        instrument: `${spot.net}.${spot.sta}..HN`,
        status,
        start: LIVE_T0,
        end: LIVE_T0 + 120,
        triaxial: true,
        scales: status === "ok" ? scales(cls, level, value) : null,
      },
    ]
  })
}

interface HeldWindow {
  __releaseIntensity?: () => void
  __copiedPngs?: string[]
}

/**
 * Answers `intensityMap` with `list`, the first reading held until
 * `releaseReading`; the rest answer at once.
 */
async function holdFirstReading(page: Page, list: StationIntensity[]) {
  await page.evaluate((items) => {
    const engine = window.__QN_ENGINE as MockEngine
    const held = window as unknown as HeldWindow
    engine.intensityStations = items
    let release = () => {}
    const gate = new Promise<void>((resolve) => {
      release = resolve
    })
    held.__releaseIntensity = release
    const answer = engine.intensityMap.bind(engine)
    let first = true
    engine.intensityMap = (t0: number, t1: number) => {
      if (first) {
        first = false
        return gate.then(() => answer(t0, t1))
      }
      return answer(t0, t1)
    }
  }, list)
}

async function releaseReading(page: Page) {
  await page.evaluate(() => {
    ;(window as unknown as HeldWindow).__releaseIntensity?.()
  })
}

/** Catches what the page copies: each PNG as base64. */
async function stubClipboard(page: Page) {
  await page.evaluate(() => {
    const held = window as unknown as HeldWindow
    held.__copiedPngs = []
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        write: async (items: ClipboardItem[]) => {
          for (const item of items) {
            const blob = await item.getType("image/png")
            const bytes = new Uint8Array(await blob.arrayBuffer())
            let bin = ""
            for (const byte of bytes) {
              bin += String.fromCharCode(byte)
            }
            held.__copiedPngs?.push(btoa(bin))
          }
        },
      },
    })
  })
}

async function pngRequests(page: Page): Promise<IntensityPngRequest[]> {
  return page.evaluate(() =>
    (window.__QN_ENGINE as MockEngine).intensityPngRequests.map((r) => ({
      ...r,
    }))
  )
}

async function lastWindow(page: Page): Promise<{ t0: number; t1: number }> {
  const asked = await page.evaluate(() => {
    const requests = (window.__QN_ENGINE as MockEngine).intensityRequests
    return requests.at(-1) ?? null
  })
  if (!asked) {
    throw new Error("no intensity reading was asked for")
  }
  return asked
}

async function openIntensityMode(page: Page) {
  await pushStations(page)
  await page.locator("[data-left-panel] [data-tab=map]").click()
  await expect(page.locator("[data-map] canvas")).toBeVisible()
  await page.locator("[data-map-mode-item=intensity]").click()
  await expect(page.locator("[data-map]")).toHaveAttribute(
    "data-map-mode",
    "intensity"
  )
}

/** The span around the button carries its tooltip, also while disabled. */
function shareTip(page: Page) {
  return page.locator("span:has(> [data-map-share-intensity])")
}

/** `quakeneko-intensity-YYYYMMDD-HHMMSS.png` at `t1`, `offset` s east of UTC. */
function expectedName(t1: number, offset: number): string {
  const at = new Date(Math.floor(t1 + offset) * 1000)
  const pad = (n: number) => String(n).padStart(2, "0")
  return `quakeneko-intensity-${at.getUTCFullYear()}${pad(at.getUTCMonth() + 1)}${pad(at.getUTCDate())}-${pad(at.getUTCHours())}${pad(at.getUTCMinutes())}${pad(at.getUTCSeconds())}.png`
}

test("分享震度圖 waits for a reading, then draws, copies and saves the shown map", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" })
  await openApp(page, { size: BIG, locale: "zh-TW", query: "fixed&span=120" })
  await holdFirstReading(page, stations("ok"))
  await openIntensityMode(page)
  // Not the default scale, so the image is seen to follow the selector.
  await page.locator("[data-map-scale]").selectOption("jma")

  // Before the reading: disabled, saying it is still reading.
  const button = page.locator("[data-map-share-intensity]")
  await expect(button).toBeVisible()
  await expect(button).toBeDisabled()
  await expect(button).toHaveAttribute("data-map-share-intensity", "reading")
  await expect(button).toHaveText("分享震度圖")
  await expect(shareTip(page)).toHaveAttribute("title", TIP_READING)
  await expect(page.locator("[data-intensity-progress]")).toBeVisible()
  await page
    .locator("[data-map]")
    .screenshot({ path: `${shots}/button-reading.png` })
  // A click on the disabled button opens nothing.
  await button.click({ force: true })
  await expect(page.locator("[data-modal=share_intensity]")).toHaveCount(0)

  // After it: enabled.
  await releaseReading(page)
  await expect(page.locator("[data-intensity-measured]")).toHaveAttribute(
    "data-intensity-measured",
    "3/3"
  )
  await expect(button).toBeEnabled()
  await expect(button).toHaveAttribute("data-map-share-intensity", "ready")
  await expect(shareTip(page)).toHaveAttribute("title", TIP_READY)
  const shown = await lastWindow(page)
  expect(shown.t1).toBeGreaterThan(shown.t0)
  await page
    .locator("[data-map]")
    .screenshot({ path: `${shots}/button-ready.png` })
  expect(await pngRequests(page)).toEqual([])

  // The dialog opens with a preview drawn for the scale and window shown.
  await button.click()
  const modal = page.locator("[data-modal=share_intensity]")
  await expect(modal).toBeVisible()
  await expect(modal).toContainText("分享震度分布圖")
  const preview = modal.locator("[data-share-preview]")
  await expect(preview).toBeVisible()
  await expect(modal.locator("[data-share-copy]")).toBeEnabled()
  const darkSrc = await preview.getAttribute("src")
  expect(darkSrc).toMatch(/^data:image\/png;base64,/)
  // Every draw so far is dark (StrictMode mounts the dialog twice in dev).
  const opened = await pngRequests(page)
  expect(opened.length).toBeGreaterThan(0)
  for (const request of opened) {
    expect(request).toMatchObject({
      op: "render",
      theme: "dark",
      scale: "jma",
      t0: shown.t0,
      t1: shown.t1,
    })
  }
  await modal.screenshot({ path: `${shots}/modal-dark.png` })

  // The theme toggle draws it again, in the other theme.
  await modal.locator("[data-share-theme=light]").click()
  await expect
    .poll(async () => (await pngRequests(page)).length)
    .toBeGreaterThan(opened.length)
  await expect(preview).not.toHaveAttribute("src", darkSrc ?? "")
  const lightSrc = await preview.getAttribute("src")
  const toggled = (await pngRequests(page)).slice(opened.length)
  expect(toggled).toEqual([
    {
      op: "render",
      theme: "light",
      tzOffsetSecs: opened[0]?.tzOffsetSecs,
      scale: "jma",
      t0: shown.t0,
      t1: shown.t1,
      defaultName: null,
    },
  ])
  await expect(modal.locator("[data-share-copy]")).toBeEnabled()
  await modal.screenshot({ path: `${shots}/modal-light.png` })

  // 複製圖片 copies the image drawn for that scale and window.
  await stubClipboard(page)
  await modal.locator("[data-share-copy]").click()
  await expect(modal.locator("[data-share-status]")).toHaveText(COPIED)
  const copied = await page.evaluate(
    () => (window as unknown as HeldWindow).__copiedPngs ?? []
  )
  expect(copied).toEqual([lightSrc?.replace("data:image/png;base64,", "")])

  // 儲存 PNG… saves it through the engine, with the scale, the window and
  // the default name.
  await modal.locator("[data-share-save]").click()
  await expect(modal.locator("[data-share-status]")).toHaveText(SAVED)
  const saves = (await pngRequests(page)).filter((r) => r.op === "save")
  expect(saves).toHaveLength(1)
  const save = saves[0] as IntensityPngRequest
  expect(save).toMatchObject({
    op: "save",
    theme: "light",
    scale: "jma",
    t0: shown.t0,
    t1: shown.t1,
  })
  expect(save.defaultName).toMatch(/^quakeneko-intensity-\d{8}-\d{6}\.png$/)
  expect(save.defaultName).toBe(expectedName(shown.t1, save.tzOffsetSecs))
  await modal.screenshot({ path: `${shots}/modal-saved.png` })
  // Every draw and the save used the scale and window the map showed.
  for (const request of await pngRequests(page)) {
    expect(request).toMatchObject({
      scale: "jma",
      t0: shown.t0,
      t1: shown.t1,
    })
  }

  await page.keyboard.press("Escape")
  await expect(modal).toHaveCount(0)
})

test("分享震度圖 stays disabled when the reading measured no station", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" })
  await openApp(page, { size: BIG, locale: "zh-TW", query: "fixed&span=120" })
  await holdFirstReading(page, stations("no_data"))
  await openIntensityMode(page)
  const button = page.locator("[data-map-share-intensity]")
  await expect(button).toHaveAttribute("data-map-share-intensity", "reading")
  await releaseReading(page)
  await expect(page.locator("[data-intensity-measured]")).toHaveAttribute(
    "data-intensity-measured",
    "0/3"
  )
  await expect(button).toBeDisabled()
  await expect(button).toHaveAttribute("data-map-share-intensity", "empty")
  await expect(shareTip(page)).toHaveAttribute("title", TIP_EMPTY)
  await page
    .locator("[data-map]")
    .screenshot({ path: `${shots}/button-empty.png` })
  expect(await pngRequests(page)).toEqual([])
})
