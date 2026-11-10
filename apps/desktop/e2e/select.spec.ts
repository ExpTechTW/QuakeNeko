import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, test, type Page } from "@playwright/test"

import { decodeFrame } from "../src/engine/frame.ts"

const file = readFileSync(
  resolve(dirname(fileURLToPath(import.meta.url)), "fixtures/live-120s.bin")
)
const frame = decodeFrame(file)
const span = frame.t1 - frame.t0

const channels = [
  ["KMNB", ""],
  ["NACB", ""],
  ["SSLB", ""],
  ["TPUB", ""],
  ["TWGB", ""],
  ["YHNB", ""],
  ["YULB", ""],
  ["TATO", "00"],
].map(([sta, loc]) => ({
  net: sta === "TATO" ? "IU" : "TW",
  sta,
  loc,
  cha: "BHZ",
}))

async function openWaves(page: Page) {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
}

async function plotBox(page: Page) {
  const box = await page.locator("[data-plot]").boundingBox()
  if (!box) {
    throw new Error("missing plot")
  }
  return box
}

async function analyzeCommands(page: Page) {
  return page.evaluate(() =>
    (window.__QN_ENGINE?.events ?? []).flatMap((item) =>
      item.type === "analyze_window" ? [item] : []
    )
  )
}

async function tickXs(page: Page) {
  return page
    .locator("[data-tick]")
    .evaluateAll((nodes) => nodes.map((node) => node.getBoundingClientRect().x))
}

function timeAt(x: number, plot: { x: number; width: number }) {
  return frame.t0 + ((x - plot.x) / plot.width) * span
}

test("Shift-drag sends the dragged window, either direction", async ({ page }) => {
  await openWaves(page)
  await expect(
    page.getByRole("button", { name: "Analyze", exact: true })
  ).toHaveAttribute(
    "title",
    "Analyze the time on screen, or hold Shift and drag on the waves to choose a range"
  )
  const plot = await plotBox(page)
  const y = plot.y + plot.height * 0.45
  const held = await tickXs(page)
  expect(held.length).toBeGreaterThan(0)

  const x0 = plot.x + plot.width * 0.2
  const x1 = plot.x + plot.width * 0.62
  await page.keyboard.down("Shift")
  await page.mouse.move(x0, y)
  await page.mouse.down()
  await page.mouse.move(x1, y, { steps: 6 })
  const band = page.locator("[data-select]")
  await expect(band).toBeVisible()
  const shown = await band.boundingBox()
  if (!shown) {
    throw new Error("missing selection")
  }
  expect(Math.abs(shown.x - x0)).toBeLessThanOrEqual(2)
  expect(Math.abs(shown.x + shown.width - x1)).toBeLessThanOrEqual(2)
  expect(Math.abs(shown.height - plot.height)).toBeLessThanOrEqual(2)
  await page.mouse.up()
  await expect(band).toHaveCount(0)
  await page.keyboard.up("Shift")

  const forward = await analyzeCommands(page)
  expect(forward).toHaveLength(1)
  expect(forward[0]?.channels).toEqual(channels)
  const slop = span / plot.width
  expect(Math.abs((forward[0]?.t0 ?? 0) - timeAt(x0, plot))).toBeLessThanOrEqual(slop)
  expect(Math.abs((forward[0]?.t1 ?? 0) - timeAt(x1, plot))).toBeLessThanOrEqual(slop)

  const right = plot.x + plot.width * 0.8
  const left = plot.x + plot.width * 0.35
  await page.keyboard.down("Shift")
  await page.mouse.move(right, y)
  await page.mouse.down()
  await page.mouse.move(left, y, { steps: 6 })
  await expect(band).toBeVisible()
  await page.mouse.up()
  await page.keyboard.up("Shift")
  await expect(band).toHaveCount(0)

  const both = await analyzeCommands(page)
  expect(both).toHaveLength(2)
  expect(Math.abs((both[1]?.t0 ?? 0) - timeAt(left, plot))).toBeLessThanOrEqual(slop)
  expect(Math.abs((both[1]?.t1 ?? 0) - timeAt(right, plot))).toBeLessThanOrEqual(slop)
  const after = await tickXs(page)
  expect(after).toEqual(held)
})

test("a short Shift-drag and Escape send nothing", async ({ page }) => {
  await openWaves(page)
  const plot = await plotBox(page)
  const y = plot.y + plot.height * 0.45
  const x = plot.x + plot.width * 0.4
  await page.keyboard.down("Shift")
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + 2, y)
  await page.mouse.up()
  expect(await analyzeCommands(page)).toEqual([])

  const pxPerSec = plot.width / span
  const shortPx = Math.max(4, Math.floor(pxPerSec - 1))
  expect(shortPx / pxPerSec).toBeLessThan(1)
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + shortPx, y)
  await page.mouse.up()
  expect(await analyzeCommands(page)).toEqual([])

  const far = x + plot.width * 0.3
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(far, y, { steps: 4 })
  await expect(page.locator("[data-select]")).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-select]")).toHaveCount(0)
  await page.mouse.up()
  await page.keyboard.up("Shift")
  expect(await analyzeCommands(page)).toEqual([])
})

test("a plain drag pans and does not analyze", async ({ page }) => {
  await openWaves(page)
  const plot = await plotBox(page)
  const y = plot.y + plot.height * 0.45
  const x = plot.x + plot.width * 0.55
  const before = await tickXs(page)
  expect(before.length).toBeGreaterThan(0)
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + 60, y, { steps: 4 })
  await page.mouse.up()
  const after = await tickXs(page)
  const moved = before.some((tick, index) => Math.abs((after[index] ?? 0) - tick) > 15)
  expect(moved).toBe(true)
  expect(await analyzeCommands(page)).toEqual([])
})

test("Shift-drag in Analyze does not open another window", async ({ page }) => {
  await openWaves(page)
  await page.evaluate(
    (windowSpan) => {
      window.__QN_ENGINE?.pushEvent({
        type: "event",
        event: {
          mode: "analyze",
          window: windowSpan,
          channels: [],
          picks: [],
          origin: null,
          magnitudes: [],
          start: null,
          prerequisites: { locate: null, autopick: null, magnitudes: null },
          pending: null,
          message: null,
          rejected: null,
          associated: null,
          tables: {
            requested: 0,
            ready: 0,
            pending: 0,
            building: 0,
            failed: 0,
          },
          fallback_1d: false,
        },
      })
    },
    { t0: frame.t0, t1: frame.t1 }
  )
  await expect(
    page.getByRole("button", { name: "Analyze", exact: true })
  ).toHaveAttribute("aria-pressed", "true")
  await expect(page.locator("[data-analyze-window]")).toHaveCount(0)
  const plot = await plotBox(page)
  const y = plot.y + plot.height * 0.45
  const x = plot.x + plot.width * 0.3
  const before = await tickXs(page)
  await page.keyboard.down("Shift")
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + 70, y, { steps: 5 })
  await expect(page.locator("[data-select]")).toHaveCount(0)
  await page.mouse.up()
  await page.keyboard.up("Shift")
  expect(await analyzeCommands(page)).toEqual([])
  const after = await tickXs(page)
  const moved = before.some((tick, index) => Math.abs((after[index] ?? 0) - tick) > 15)
  expect(moved).toBe(true)
})
