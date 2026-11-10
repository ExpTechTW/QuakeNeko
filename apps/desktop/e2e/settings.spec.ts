import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import { NTP_HOST_KEY } from "../src/engine/ntp.ts"
import { assertLayout } from "./overlap.ts"

const shots = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-settings`

const EPOCH = 1_709_164_800

async function openApp(page: Page, theme = "dark") {
  await page.goto(
    `/harness.html?theme=${theme}&locale=en&frame=live&fixed=1&readback=1`
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
}

async function openSettings(page: Page) {
  await page.getByRole("button", { name: "Settings", exact: true }).click()
  await expect(page.locator("[data-modal=settings]")).toBeVisible()
}

async function offset(page: Page, kind: "viewport" | "helicorder") {
  return page.evaluate((which) => {
    const engine = window.__QN_ENGINE
    if (which === "viewport") {
      return engine?.viewports.get("main")?.display.utc_offset_secs ?? null
    }
    return engine?.helicorders.get("helicorder")?.display.utc_offset_secs ?? null
  }, kind)
}

test("time zone defaults to UTC+8 and UTC follows through the views", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await openApp(page)
  await expect
    .poll(() => offset(page, "viewport"), { timeout: 15_000 })
    .toBe(28_800)
  await expect(page.locator("[data-clock=local]")).toBeVisible()
  await expect(page.locator("[data-clock=utc]")).toBeVisible()

  await page.evaluate((time) => {
    window.__QN_ENGINE?.pushEvent({
      type: "event",
      event: {
        mode: "analyze",
        window: { t0: time - 30, t1: time + 150 },
        channels: [],
        picks: [
          {
            nslc: "TW.NACB..BHZ",
            phase: "P",
            time,
            uncertainty: null,
            weight: 0,
            polarity: "unknown",
            source: "manual",
          },
        ],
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
    window.__QN_ENGINE?.pushEvent({
      type: "catalog",
      catalog: {
        state: "ready",
        items: [
          {
            id: "early",
            time,
            lat: 23.5,
            lon: 121.4,
            depth_km: 10,
            magnitude: 4.2,
            mag_type: "mb",
            place: "Hualien, Taiwan",
          },
        ],
        fetched_at: time,
        message: null,
      },
    })
    window.__QN_ENGINE?.pushEvent({
      type: "stations",
      stations: [
        {
          id: { net: "TW", sta: "NACB" },
          name: "Nanao",
          channels: [{ loc: "", cha: "BHZ" }],
        },
      ],
    })
  }, EPOCH)
  await expect(page.locator("[data-pick-row]")).toContainText("08:00:00.00")
  // The catalog drawer covers the view switch, so open the helicorder first.
  await page.getByRole("button", { name: "Helicorder", exact: true }).click()
  await expect
    .poll(() => offset(page, "helicorder"), { timeout: 15_000 })
    .toBe(28_800)
  await page.locator("[data-rail=catalog]").click()
  await expect(page.locator("[data-catalog=early]")).toContainText(
    "2024-02-29 08:00:00"
  )

  await expect(page.getByRole("button", { name: "Settings", exact: true })).toHaveCount(
    1
  )
  await openSettings(page)
  const taipei = page.getByRole("button", { name: "UTC+8 (Taipei)" })
  const utc = page.getByRole("button", { name: "UTC", exact: true })
  await expect(page.locator("[data-timezone]")).toHaveAttribute(
    "data-timezone",
    "taipei"
  )
  await expect(taipei).toHaveAttribute("aria-pressed", "true")
  await expect(utc).toHaveAttribute("aria-pressed", "false")
  await utc.click()
  await expect(utc).toHaveAttribute("aria-pressed", "true")
  await expect(taipei).toHaveAttribute("aria-pressed", "false")
  await expect(page.locator("[data-timezone]")).toHaveAttribute(
    "data-timezone",
    "utc"
  )
  await expect
    .poll(() => offset(page, "viewport"), { timeout: 15_000 })
    .toBe(0)
  await expect
    .poll(() => offset(page, "helicorder"), { timeout: 15_000 })
    .toBe(0)
  await expect(page.locator("[data-pick-row]")).toContainText("00:00:00.00")
  await expect(page.locator("[data-pick-row]")).not.toContainText("08:00:00.00")
  // Opening settings closes the drawer, so the row is checked after reopening.
  await page.getByRole("button", { name: "Close", exact: true }).click()
  await page.locator("[data-rail=catalog]").click()
  await expect(page.locator("[data-catalog=early]")).toContainText(
    "2024-02-29 00:00:00"
  )
  await expect(page.locator("[data-catalog=early]")).not.toContainText(
    "2024-02-29 08:00:00"
  )
  await expect(page.locator("[data-clock=local]")).toHaveCount(0)
  await expect(page.locator("[data-clock=utc]")).toBeVisible()

  await page.reload()
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await expect
    .poll(() => offset(page, "viewport"), { timeout: 15_000 })
    .toBe(0)
  await expect(page.locator("[data-clock=local]")).toHaveCount(0)
  await openSettings(page)
  await expect(page.getByRole("button", { name: "UTC", exact: true })).toHaveAttribute(
    "aria-pressed",
    "true"
  )
})

test("NTP shows the server in use and Set applies a trimmed host", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await openApp(page)
  await openSettings(page)
  const input = page.locator("[data-ntp-host]")
  const set = page.getByRole("button", { name: "Set", exact: true })
  await expect(input).toHaveValue("time.exptech.com.tw")
  await expect(set).toBeDisabled()
  await expect(page.locator("[data-ntp-status]")).toHaveText(
    "Synced, offset +2 ms"
  )

  await page.evaluate(() => {
    window.__QN_ENGINE?.pushEvent({
      type: "stats",
      packets_per_s: 42,
      median_latency_s: 1.2,
      now: 1_700_000_000,
      ntp: { synced: false, offset_s: 0, server: "time.exptech.com.tw" },
      latency: [],
    })
  })
  await expect(page.locator("[data-ntp-status]")).toHaveText("Not synced")

  await page.evaluate(() => {
    window.__QN_ENGINE?.pushEvent({
      type: "stats",
      packets_per_s: 42,
      median_latency_s: 1.2,
      now: 1_700_000_000,
      ntp: { synced: true, offset_s: -0.015, server: "time.exptech.com.tw" },
      latency: [],
    })
  })
  await expect(page.locator("[data-ntp-status]")).toHaveText(
    "Synced, offset \u221215 ms"
  )

  await input.fill("")
  await expect(set).toBeDisabled()
  await input.fill("  pool.ntp.org  ")
  await expect(set).toBeEnabled()
  await set.click()
  await expect
    .poll(() => page.evaluate(() => window.__QN_ENGINE?.ntpServers ?? []))
    .toEqual(["pool.ntp.org"])

  await page.evaluate(() => {
    const engine = window.__QN_ENGINE
    if (engine) {
      engine.rejectNtp = true
    }
  })
  await input.fill("bad.example")
  await set.click()
  await expect(page.locator("[data-ntp-error]")).toHaveText("Invalid server name")
  await expect
    .poll(() => page.evaluate(() => window.__QN_ENGINE?.ntpServers ?? []))
    .toEqual(["pool.ntp.org", "bad.example"])
})

test("a saved NTP host is applied at startup", async ({ page }) => {
  await page.addInitScript((key) => {
    localStorage.setItem(key, "pool.ntp.org")
  }, NTP_HOST_KEY)
  await page.setViewportSize({ width: 1280, height: 800 })
  await openApp(page)
  await expect
    .poll(() => offset(page, "viewport"), { timeout: 15_000 })
    .toBe(28_800)
  await expect
    .poll(() => page.evaluate(() => window.__QN_ENGINE?.ntpServers ?? []))
    .toEqual(["pool.ntp.org"])
})

test("startup leaves NTP alone when nothing was saved", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await openApp(page)
  await expect
    .poll(() => offset(page, "viewport"), { timeout: 15_000 })
    .toBe(28_800)
  expect(await page.evaluate(() => window.__QN_ENGINE?.ntpServers ?? [])).toEqual(
    []
  )
})

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`settings fit ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await page.setViewportSize({ width: item.width, height: item.height })
    await openApp(page, item.theme)
    await openSettings(page)
    await expect(page.locator("[data-ntp-status]")).toBeVisible()
    await page.screenshot({
      path: `${shots}/${item.width}-${item.theme}.png`,
    })
    await assertLayout(page)
  })
}
