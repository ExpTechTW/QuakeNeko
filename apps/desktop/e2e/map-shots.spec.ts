import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

const shots =
  `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-map`

async function waitUntilIdle(page: Page) {
  await expect
    .poll(
      () =>
        page.evaluate(() => {
          const map = window.__QN_MAP
          if (!map?.isStyleLoaded()) {
            return "loading"
          }
          const stations = map.querySourceFeatures("stations").length
          const origin = map.querySourceFeatures("origin").length
          const catalog = map.querySourceFeatures("catalog").length
          const drawnStations = map.queryRenderedFeatures({
            layers: ["stations"],
          }).length
          const drawnOrigin = map.queryRenderedFeatures({
            layers: ["origin"],
          }).length
          const drawnCatalog = map.queryRenderedFeatures({
            layers: ["catalog"],
          }).length
          const codes = document.querySelectorAll("[data-station-code]").length
          const tiles = map.areTilesLoaded()
          if (
            tiles &&
            stations >= 3 &&
            origin >= 1 &&
            catalog >= 1 &&
            drawnStations >= 3 &&
            drawnOrigin >= 1 &&
            drawnCatalog >= 1 &&
            codes >= 3
          ) {
            return "ready"
          }
          return `tiles=${tiles} source=${stations}/${origin}/${catalog} drawn=${drawnStations}/${drawnOrigin}/${drawnCatalog} codes=${codes}`
        }),
      { timeout: 20_000 }
    )
    .toBe("ready")
}

test("real tiles for each base", async ({ page }) => {
  test.setTimeout(180_000)
  mkdirSync(shots, { recursive: true })
  await page.setViewportSize({ width: 1280, height: 800 })
  for (const theme of ["dark", "light"] as const) {
    await page.goto(`/harness.html?theme=${theme}&locale=en&frame=live&fixed=1`)
    await page.evaluate(() => localStorage.removeItem("map-base"))
    await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
    await page.evaluate(() => {
      window.__QN_ENGINE?.pushEvent({
        type: "stations",
        stations: [
          {
            id: { net: "TW", sta: "TATO" },
            name: "Taipei",
            lat: 25.02,
            lon: 121.52,
            channels: [],
          },
          {
            id: { net: "TW", sta: "TCU" },
            name: "Taichung",
            lat: 24.15,
            lon: 120.68,
            channels: [],
          },
          {
            id: { net: "TW", sta: "KAU" },
            name: "Kaohsiung",
            lat: 22.63,
            lon: 120.3,
            channels: [],
          },
        ],
      })
      window.__QN_ENGINE?.pushEvent({
        type: "event",
        event: {
          mode: "monitor",
          origin: { lat: 23.78, lon: 121.4 },
        },
      })
      window.__QN_ENGINE?.pushEvent({
        type: "catalog",
        catalog: {
          state: "ready",
          items: [
            {
              id: "hualien",
              time: 1_700_000_000,
              lat: 23.9,
              lon: 121.6,
              depth_km: 10,
              magnitude: 5.4,
              mag_type: "mb",
              place: "Hualien, Taiwan",
            },
          ],
          fetched_at: 1_700_000_000,
          message: null,
        },
      })
    })
    await page.getByRole("button", { name: "Map", exact: true }).click()
    const group = page.getByRole("group", { name: "Base map" })
    for (const base of ["standard", "terrain", "streets"] as const) {
      const label =
        base === "standard"
          ? "Standard"
          : base === "terrain"
            ? "Terrain"
            : "Streets"
      await group.getByRole("button", { name: label, exact: true }).click()
      await waitUntilIdle(page)
      await page.locator("[data-map]").screenshot({
        path: `${shots}/${base}-${theme}.png`,
      })
    }
  }
})
