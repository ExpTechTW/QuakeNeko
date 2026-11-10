import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import { assertLayout } from "./overlap.ts"

const shots = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-inspector`

const EPOCH = 1_794_145_828.031

function analyze(extra: Record<string, unknown> = {}) {
  return {
    mode: "analyze",
    window: { t0: EPOCH - 30, t1: EPOCH + 90 },
    channels: [],
    picks: [
      {
        nslc: "IU.TATO.00.BHZ",
        phase: "P",
        time: EPOCH,
        uncertainty: null,
        weight: 1,
        polarity: "up",
        source: "manual",
      },
      {
        nslc: "TW.NACB..BHZ",
        phase: "S",
        time: EPOCH + 12.5,
        uncertainty: null,
        weight: 1,
        polarity: "down",
        source: "manual",
      },
    ],
    origin: null,
    magnitudes: [],
    start: null,
    prerequisites: {
      locate: { key: "event.need_picks", args: { picks: "1", stations: "2" } },
      autopick: null,
      magnitudes: { key: "event.locate_first", args: {} },
    },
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
    ...extra,
  }
}

async function openApp(
  page: Page,
  theme = "dark",
  size: { width: number; height: number } = { width: 1280, height: 800 }
) {
  await page.setViewportSize(size)
  await page.goto(
    `/harness.html?theme=${theme}&locale=en&frame=live&fixed=1&readback=1`
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
}

async function show(page: Page, event: Record<string, unknown>) {
  await page.evaluate((next) => {
    window.__QN_ENGINE?.pushEvent({ type: "event", event: next })
  }, event)
  await expect(page.locator("[data-inspector]")).toBeVisible()
}

test("the pick step says how to place a pick", async ({ page }) => {
  await openApp(page)
  await show(page, analyze())
  await expect(page.locator("[data-pick-help]")).toHaveText(
    "Choose P or S in the toolbar and click a trace, or hover a trace and press P or S. Drag a marker to adjust it."
  )
  await expect(page.getByRole("heading", { name: "1. Pick P and S" })).toBeVisible()
})

test("a disabled locate and magnitude show why, until they can run", async ({
  page,
}) => {
  await openApp(page)
  await show(page, analyze())
  const locate = page.getByRole("button", { name: "Locate", exact: true })
  const magnitude = page.getByRole("button", {
    name: "Compute magnitude",
    exact: true,
  })
  const locateReason =
    "Locating needs at least 4 picks on 3 stations (now 1 picks on 2)"
  const magnitudeReason = "Locate the event first"
  await expect(locate).toBeDisabled()
  await expect(magnitude).toBeDisabled()
  await expect(locate).toHaveAttribute("title", locateReason)
  await expect(magnitude).toHaveAttribute("title", magnitudeReason)
  await expect(page.locator("[data-blocked-reason]")).toHaveText([
    locateReason,
    magnitudeReason,
  ])
  await expect(locateReasonLine(page, locateReason)).toBeVisible()
  await expect(locateReasonLine(page, magnitudeReason)).toBeVisible()

  await show(page, analyze({
    prerequisites: { locate: null, autopick: null, magnitudes: null },
  }))
  await expect(locate).toBeEnabled()
  await expect(magnitude).toBeEnabled()
  await expect(page.locator("[data-blocked-reason]")).toHaveCount(0)
})

function locateReasonLine(page: Page, text: string) {
  return page.locator("[data-blocked-reason]", { hasText: text })
}

test("origin time follows the time zone", async ({ page }) => {
  await openApp(page)
  await show(
    page,
    analyze({
      origin: {
        time: EPOCH,
        lat: 22.8882,
        lon: 121.3958,
        depth_km: 13.31,
        rms: 0.006,
        erh_km: null,
        erz_km: 1.25,
        gap_deg: 180,
        dmin_km: 12.4,
        quality: "C",
        quality_fit: "B",
        quality_geometry: "C",
        n_stations: 5,
        n_p: 6,
        n_s: 2,
        velocity_model: "taiwan_h14_1d",
        unreliable: false,
        arrivals: [],
      },
      prerequisites: { locate: null, autopick: null, magnitudes: null },
    })
  )
  await expect(page.locator("[data-origin]")).toContainText(
    "2026-11-08 21:50:28.031 UTC+8"
  )
  await page.getByRole("button", { name: "Settings", exact: true }).click()
  await page.getByRole("button", { name: "UTC", exact: true }).click()
  await expect(page.locator("[data-origin]")).toContainText(
    "2026-11-08 13:50:28.031 UTC"
  )
  await expect(page.locator("[data-origin]")).not.toContainText("UTC+8")
  await page.getByRole("button", { name: "UTC+8 (Taipei)" }).click()
  await expect(page.locator("[data-origin]")).toContainText(
    "2026-11-08 21:50:28.031 UTC+8"
  )
})

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`inspector copy fits ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await openApp(page, item.theme, {
      width: item.width,
      height: item.height,
    })
    await show(page, analyze())
    await expect(page.locator("[data-pick-help]")).toBeVisible()
    await expect(page.locator("[data-blocked-reason]")).toHaveCount(2)
    await page.screenshot({
      path: `${shots}/${item.width}-${item.theme}.png`,
    })
    await assertLayout(page)
  })
}
