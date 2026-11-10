import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import { assertLayout } from "./overlap.ts"

const shots = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-catalog`

const EARLY = 1_709_164_800
const LATER = EARLY + 86_400

const channels = [
  "TW.KMNB..BHZ",
  "TW.NACB..BHZ",
  "TW.SSLB..BHZ",
  "TW.TPUB..BHZ",
  "TW.TWGB..BHZ",
  "TW.YHNB..BHZ",
  "TW.YULB..BHZ",
  "IU.TATO.00.BHZ",
].join(",")

function item(
  id: string,
  time: number,
  place: string,
  magnitude: number | null,
  depth: number | null
) {
  return {
    id,
    time,
    lat: 23.5,
    lon: 121.4,
    depth_km: depth,
    magnitude,
    mag_type: magnitude === null ? null : "mb",
    place,
  }
}

const hualien = item("early", EARLY, "Hualien, Taiwan", 4.2, 12.5)
const taitung = item("late", LATER, "Taitung, Taiwan", null, null)
const longPlace = item(
  "long",
  EARLY,
  "124 km ESE of Hualien City, Taiwan, where the Philippine Sea plate meets the Ryukyu trench and the written place keeps going",
  5.6,
  18
)

async function openApp(page: Page, theme: string, rows: string) {
  await page.goto(
    `/harness.html?theme=${theme}&locale=en&frame=live&fixed=1&readback=1${rows}`
  )
  if (rows.includes("rows=0")) {
    await expect(page.locator("[data-waves-empty]")).toBeVisible({
      timeout: 15_000,
    })
  } else {
    await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  }
}

async function publish(
  page: Page,
  catalog: {
    state: string
    items: ReturnType<typeof item>[]
    fetched_at: number | null
    message: { key: string; args: Record<string, string> } | null
  }
) {
  await page.evaluate((body) => {
    window.__QN_ENGINE?.pushEvent({ type: "catalog", catalog: body })
  }, catalog)
}

async function openCatalog(page: Page) {
  await page.locator("[data-tab=catalog]").click()
  await expect(page.locator("[data-panel=catalog]")).toBeVisible()
}

test("catalogue rows, refresh, failure, and the empty list", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await openApp(page, "dark", "")
  await publish(page, {
    state: "ready",
    items: [hualien, taitung],
    fetched_at: EARLY,
    message: null,
  })
  await openCatalog(page)
  await expect(page.locator("[data-catalog-status]")).toHaveText(
    "Updated 2024-02-29 08:00:00"
  )
  const ids = await page
    .locator("[data-catalog]")
    .evaluateAll((nodes) => nodes.map((node) => node.getAttribute("data-catalog")))
  expect(ids).toEqual(["early", "late"])
  await expect(page.locator("[data-catalog=early]")).toContainText("M4.2")
  await expect(page.locator("[data-catalog=early]")).toContainText(
    "2024-02-29 08:00:00"
  )
  await expect(page.locator("[data-catalog=early]")).toContainText("Hualien, Taiwan")
  await expect(page.locator("[data-catalog=early]")).toContainText("Depth 12.5 km")
  const late = await page.locator("[data-catalog=late]").innerText()
  expect(late).toContain("2024-03-01 08:00:00")
  expect(late).toContain("Taitung, Taiwan")
  expect(late).toContain("\u2014")
  expect(late).not.toContain("M")
  expect(late).not.toContain("Depth")

  await page.locator("[data-catalog=early]").click()
  await expect(page.locator("[data-panel=catalog]")).toBeVisible()
  await expect
    .poll(
      () =>
        page.evaluate(() => {
          const command = window.__QN_ENGINE?.events.find(
            (item) => item.type === "analyze_catalog_event"
          )
          if (!command || command.type !== "analyze_catalog_event") {
            return "missing"
          }
          const names = command.channels
            .map((channel) =>
              `${channel.net}.${channel.sta}.${channel.loc}.${channel.cha}`
            )
            .join(",")
          return `${command.id} ${names}`
        }),
      { timeout: 15_000 }
    )
    .toBe(`early ${channels}`)

  await page.evaluate((event) => {
    window.__QN_ENGINE?.pushEvent({ type: "event", event })
  }, {
    mode: "analyze",
    window: { t0: EARLY, t1: EARLY + 120 },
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
  })
  await expect(
    page.getByRole("button", { name: "Waves", exact: true })
  ).toHaveAttribute("aria-pressed", "true")
  await expect(page.locator("[data-panel=catalog]")).toBeVisible()
  await expect(page.locator("[data-overlay=drawer]")).toHaveCount(0)

  await openCatalog(page)
  await page.getByRole("button", { name: "Refresh", exact: true }).click()
  await expect
    .poll(
      () =>
        page.evaluate(
          () =>
            window.__QN_ENGINE?.events.filter((item) => item.type === "refresh_catalog")
              .length ?? 0
        ),
      { timeout: 15_000 }
    )
    .toBe(1)
  await publish(page, {
    state: "loading",
    items: [hualien, taitung],
    fetched_at: EARLY,
    message: null,
  })
  await expect(page.getByRole("button", { name: "Refresh", exact: true })).toBeDisabled()

  await publish(page, {
    state: "failed",
    items: [hualien, taitung],
    fetched_at: EARLY,
    message: { key: "catalog.fetch_failed", args: { text: "down" } },
  })
  await expect(page.locator("[data-catalog-status]")).toHaveText(
    "Could not update the catalogue: down"
  )
  await expect(page.locator("[data-catalog=early]")).toBeVisible()
  await expect(page.locator("[data-catalog=late]")).toBeVisible()
  await expect(page.getByRole("button", { name: "Refresh", exact: true })).toBeEnabled()

  await publish(page, {
    state: "ready",
    items: [],
    fetched_at: EARLY,
    message: null,
  })
  await expect(page.getByText("No M3+ earthquakes in the last 7 days")).toBeVisible()
  await expect(page.locator("[data-catalog]")).toHaveCount(0)
})

test("catalogue rows stay disabled until a channel exists", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await openApp(page, "dark", "&rows=0")
  await publish(page, {
    state: "ready",
    items: [hualien],
    fetched_at: EARLY,
    message: null,
  })
  await openCatalog(page)
  const row = page.locator("[data-catalog=early]")
  await expect(row).toBeDisabled()
  await expect(row.locator("xpath=..")).toHaveAttribute(
    "title",
    "Add a channel first"
  )
})

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`catalogue fits ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await page.setViewportSize({ width: item.width, height: item.height })
    await openApp(page, item.theme, "")
    await publish(page, {
      state: "ready",
      items: [longPlace, taitung],
      fetched_at: EARLY,
      message: null,
    })
    await openCatalog(page)
    await expect(page.locator("[data-catalog=long]")).toBeVisible()
    await assertLayout(page)
    await page.screenshot({
      path: `${shots}/${item.width}-${item.theme}.png`,
    })
  })
}
