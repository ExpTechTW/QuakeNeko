import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import { assertLayout } from "./overlap.ts"

const shots = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-finish`

const STATIONS = ["KMNB", "NACB", "SSLB", "TPUB", "TWGB", "YHNB", "YULB", "TATO"]

function event(extra: Record<string, unknown>) {
  return {
    mode: "analyze",
    window: { t0: 1_700_000_000, t1: 1_700_000_120 },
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
    tables: { requested: 0, ready: 0, pending: 0, building: 0, failed: 0 },
    fallback_1d: false,
    ...extra,
  }
}

function pick(index: number) {
  return {
    nslc: "TW.NACB..BHZ",
    phase: "P",
    time: 1_700_000_000 + index,
    uncertainty: null,
    weight: 1,
    polarity: "",
    source: "manual",
  }
}

const origin = {
  time: 1_700_000_010,
  lat: 23.5,
  lon: 121.5,
  depth_km: 10,
  rms: 0.2,
  erh_km: 1,
  erz_km: 2,
  gap_deg: 80,
  dmin_km: 12,
  quality: "A",
  quality_fit: "A",
  quality_geometry: "A",
  n_stations: 4,
  n_p: 4,
  n_s: 2,
  velocity_model: "CWB",
  unreliable: false,
  arrivals: [],
}

async function openWaves(
  page: Page,
  size: { width: number; height: number },
  theme: string,
  hint: boolean
) {
  await page.setViewportSize(size)
  const flag = hint ? "&hint=1" : ""
  await page.goto(
    `/harness.html?theme=${theme}&locale=en&frame=live&fixed=1&readback=1${flag}`
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
}

async function pushEvent(page: Page, body: Record<string, unknown>) {
  await page.evaluate((value) => {
    window.__QN_ENGINE?.pushEvent({ type: "event", event: value })
  }, body)
}

test("status summary grows only while analyzing", async ({ page }) => {
  await openWaves(page, { width: 1280, height: 800 }, "dark", false)
  await expect(page.locator("[data-event-summary]")).toHaveCount(0)
  const picks = [pick(0), pick(1)]
  await pushEvent(page, event({ picks }))
  const summary = page.locator("[data-event-summary]")
  await expect(summary).toHaveText("2 picks")
  await pushEvent(
    page,
    event({
      picks,
      magnitudes: [{ mag_type: "ML", value: 4, uncertainty: 0.1, n_used: 2 }],
    })
  )
  await expect(summary).toHaveText("2 picks · M4.0")
  await pushEvent(
    page,
    event({
      picks,
      magnitudes: [
        { mag_type: "ML", value: 4, uncertainty: 0.1, n_used: 2 },
        { mag_type: "Mw", value: 5.2, uncertainty: 0.2, n_used: 2 },
      ],
      origin,
    })
  )
  await expect(summary).toHaveText("2 picks · M4.0 · 23.50, 121.50, depth 10.0 km")
  const clocks = page.locator("[data-clock=utc]")
  const summaryBox = await summary.boundingBox()
  const clockBox = await clocks.boundingBox()
  if (!summaryBox || !clockBox) {
    throw new Error("missing status bar")
  }
  expect(summaryBox.x + summaryBox.width).toBeLessThanOrEqual(clockBox.x + 1)
})

test("the first-run hint dismisses without covering rows", async ({ page }) => {
  await openWaves(page, { width: 1280, height: 800 }, "dark", true)
  const hint = page.locator("[data-hint]")
  await expect(hint).toBeVisible()
  await expect(hint).toHaveAttribute("title", /How to locate an earthquake/)
  await expect(page.locator("[data-row]")).toHaveCount(STATIONS.length)
  for (const station of STATIONS) {
    await expect(page.getByText(`${station} BHZ`).first()).toBeVisible()
  }
  await page.getByRole("button", { name: "Got it" }).click()
  await expect(hint).toHaveCount(0)
  await page.reload()
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await expect(hint).toHaveCount(0)
  await expect(page.locator("[data-row]")).toHaveCount(STATIONS.length)
})

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`finishing layout ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await openWaves(page, { width: item.width, height: item.height }, item.theme, true)
    await pushEvent(
      page,
      event({
        picks: [pick(0), pick(1)],
        magnitudes: [
          { mag_type: "ML", value: 4, uncertainty: 0.1, n_used: 8 },
          { mag_type: "Mw", value: 5.2, uncertainty: 0.2, n_used: 8 },
        ],
        origin,
      })
    )
    const summary = page.locator("[data-event-summary]")
    await expect(summary).toContainText("M4.0")
    await expect(summary).toContainText("depth 10.0 km")
    await expect(page.locator("[data-hint]")).toBeVisible()
    const hint = page.locator("[data-hint]")
    const box = await hint.boundingBox()
    if (!box) {
      throw new Error("missing hint")
    }
    expect(box.height).toBeLessThan(40)
    await page.screenshot({
      path: `${shots}/${item.width}-${item.theme}.png`,
    })
    await assertLayout(page)
  })
}
