import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, test, type Page } from "@playwright/test"

import { decodeFrame } from "../src/engine/frame.ts"

// `now` in this recording is four minutes after the end of its 120 s window.
const frame = decodeFrame(
  readFileSync(resolve(dirname(fileURLToPath(import.meta.url)), "fixtures/live-120s.bin"))
)
const span = frame.t1 - frame.t0
// The clock keeps running from the recorded `now` while the test does.
const latestNow = frame.now + 60

async function open(page: Page, query: string) {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(`/harness.html?theme=dark&locale=en&frame=live${query}&readback=1`)
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await expect.poll(() => shownWindow(page)).toBeTruthy()
}

async function plotBox(page: Page) {
  const box = await page.locator("[data-plot]").boundingBox()
  if (!box) {
    throw new Error("missing plot")
  }
  return box
}

async function shownWindow(page: Page) {
  return page.evaluate(() => window.__QN_ENGINE?.viewports.get("main")?.window)
}

/** The engine sees a window a moment after the control changes it. */
async function fixedWithSpan(page: Page, expected: number) {
  await expect
    .poll(async () => {
      const shown = await shownWindow(page)
      return shown?.kind === "fixed" ? shown.t1 - shown.t0 : 0
    })
    .toBeCloseTo(expected, 3)
  const shown = await shownWindow(page)
  if (shown?.kind !== "fixed") {
    throw new Error("expected a fixed window")
  }
  return shown
}

async function dragAcross(page: Page, fromX: number, toX: number, y: number) {
  await page.mouse.move(fromX, y)
  await page.mouse.down()
  await page.mouse.move(toX, y, { steps: 6 })
  await page.mouse.up()
}

test("dragging toward the present stops at now", async ({ page }) => {
  await open(page, "&fixed=1")
  const box = await plotBox(page)
  const y = box.y + box.height / 2
  for (let i = 0; i < 4; i += 1) {
    await dragAcross(page, box.x + box.width - 10, box.x + 10, y)
  }
  await expect
    .poll(async () => {
      const shown = await shownWindow(page)
      return shown?.kind === "fixed" ? shown.t1 : 0
    })
    .toBeGreaterThan(frame.now - 1)
  const shown = await shownWindow(page)
  if (shown?.kind !== "fixed") {
    throw new Error("expected a fixed window")
  }
  expect(shown.t1).toBeLessThanOrEqual(latestNow)
  expect(shown.t1 - shown.t0).toBeCloseTo(span, 3)
})

test("the zoom buttons keep the view at or before now", async ({ page }) => {
  await open(page, "&fixed=1")
  const box = await plotBox(page)
  const y = box.y + box.height / 2
  for (let i = 0; i < 4; i += 1) {
    await dragAcross(page, box.x + box.width - 10, box.x + 10, y)
  }
  const zoomOut = page.getByRole("button", { name: "Zoom out", exact: true })
  const zoomIn = page.getByRole("button", { name: "Zoom in", exact: true })

  await zoomOut.click()
  const wider = await fixedWithSpan(page, span * 2)
  expect(wider.t1).toBeLessThanOrEqual(latestNow)

  await zoomIn.click()
  const narrower = await fixedWithSpan(page, span)
  expect(narrower.t1).toBeLessThanOrEqual(latestNow)
})

test("the plus and minus buttons zoom the expected way", async ({ page }) => {
  await open(page, "")
  const before = await shownWindow(page)
  if (before?.kind !== "live") {
    throw new Error("expected a live window")
  }
  await page.getByRole("button", { name: "Zoom in", exact: true }).click()
  await expect
    .poll(async () => {
      const shown = await shownWindow(page)
      return shown?.kind === "live" ? shown.span_s : 0
    })
    .toBeCloseTo(before.span_s / 2, 3)
  await expect(page.getByRole("button", { name: "Zoom in", exact: true })).toHaveText("+")
  await expect(page.getByRole("button", { name: "Zoom out", exact: true })).toHaveText("−")
})

test("the wheel no longer zooms", async ({ page }) => {
  await open(page, "&fixed=1")
  const box = await plotBox(page)
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2)
  const before = await shownWindow(page)
  await page.mouse.wheel(0, -600)
  await page.mouse.wheel(0, 600)
  await page.waitForTimeout(300)
  expect(await shownWindow(page)).toEqual(before)
})

test("following live survives a drag toward the present", async ({ page }) => {
  await open(page, "")
  const box = await plotBox(page)
  const y = box.y + box.height / 2
  await dragAcross(page, box.x + box.width - 10, box.x + 10, y)
  expect((await shownWindow(page))?.kind).toBe("live")

  await dragAcross(page, box.x + 10, box.x + box.width - 10, y)
  await expect.poll(async () => (await shownWindow(page))?.kind).toBe("fixed")
})
