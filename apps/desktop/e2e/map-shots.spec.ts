import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import type { MockEngine } from "../src/engine/client.ts"
import {
  event,
  origin,
  pushCatalog,
  pushEvent,
  pushStations,
  reference,
  shotsDir,
} from "./helpers-event.ts"

/**
 * Screenshots of the map with the real ExpTech, terrain and street tiles.
 * It needs the network and reaches production tile servers, so the config
 * runs it only with MAP_SHOTS=1; every other map spec blocks those requests.
 */

const shots = shotsDir("shots-map")

async function waitUntilIdle(page: Page) {
  await expect
    .poll(
      () =>
        page.evaluate(() => {
          const map = window.__QN_MAP
          if (!map?.isStyleLoaded()) {
            return "loading"
          }
          const count = (layer: string) =>
            map.getLayer(layer)
              ? map.queryRenderedFeatures({ layers: [layer] }).length
              : 0
          const stations = count("stations")
          const origin = count("origin")
          const catalog = count("catalog")
          const codes = document.querySelectorAll("[data-station-code]").length
          const tiles = map.areTilesLoaded()
          if (
            tiles &&
            !map.isMoving() &&
            stations >= 3 &&
            origin >= 1 &&
            catalog >= 1 &&
            codes >= 3
          ) {
            return "ready"
          }
          return `tiles=${tiles} drawn=${stations}/${origin}/${catalog} codes=${codes}`
        }),
      { timeout: 30_000 }
    )
    .toBe("ready")
}

test("real tiles for each base", async ({ page }) => {
  test.setTimeout(180_000)
  mkdirSync(shots, { recursive: true })
  await page.addInitScript(() => {
    localStorage.removeItem("qn.workspace.v2")
  })
  await page.setViewportSize({ width: 1280, height: 800 })
  for (const theme of ["dark", "light"] as const) {
    await page.goto(`/harness.html?theme=${theme}&locale=zh-TW&frame=live`)
    await page.waitForFunction(
      () => {
        const engine = window.__QN_ENGINE as MockEngine | undefined
        return engine !== undefined && engine["lastFrame"] !== null
      },
      null,
      { timeout: 20_000 }
    )
    await pushStations(page)
    await pushCatalog(page, [
      {
        id: "hualien",
        time: 1_794_253_390,
        lat: 23.9,
        lon: 121.6,
        depth_km: 10,
        magnitude: 5.4,
        mag_type: "mb",
        place: "Hualien, Taiwan",
      },
    ])
    await pushEvent(
      page,
      event({
        reference: reference({ catalog_id: "hualien", lat: 23.9, lon: 121.6 }),
        origin: origin({ lat: 23.78, lon: 121.4, erh_km: 6 }),
      })
    )
    await page.locator("[data-top-tab=map]:visible").click()
    for (const base of ["standard", "terrain", "streets"] as const) {
      await page.locator(`[data-base=${base}]`).click()
      await expect(page.locator(`[data-base=${base}]`)).toHaveAttribute(
        "aria-pressed",
        "true"
      )
      await page.locator("[data-map-fit=stations]").click()
      await waitUntilIdle(page)
      await page.locator("[data-map]").screenshot({
        path: `${shots}/${base}-${theme}.png`,
      })
    }
  }
})
