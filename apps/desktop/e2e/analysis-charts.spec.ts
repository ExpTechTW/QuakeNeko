import { mkdirSync, writeFileSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import type { MockEngine } from "../src/engine/client.ts"
import { syntheticAnalysisReport } from "./helpers-analysis.ts"
import { blockExternal } from "./helpers-event.ts"
import { storeSettings } from "./helpers-prefs.ts"

/**
 * Pictures of the analysis window's charts and of its share image, to look
 * at before a chart change is done (docs/CHARTS.md section 6); there are no
 * pixel assertions. The analysis is a synthetic three-component record
 * (helpers-analysis.ts), handed to the page through the mock engine's
 * `analyzeChannel`: the harness has no analysis of its own.
 */

const SHOTS = `${process.env.QN_SHOTS_DIR ?? "test-results"}/analysis-charts`

const VARIANTS = [
  { theme: "dark", locale: "zh-TW" },
  { theme: "light", locale: "zh-TW" },
  { theme: "dark", locale: "en" },
] as const

type Theme = (typeof VARIANTS)[number]["theme"] | "light"

const WIDTH = 1600

/** Two frames: a resize or a click has been laid out and every canvas redrawn. */
async function settle(page: Page) {
  await page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        requestAnimationFrame(() => requestAnimationFrame(() => resolve()))
      })
  )
}

/** Opens the analysis window and lets it analyse the synthetic record. */
async function openAnalysis(page: Page, theme: Theme, locale: string) {
  await blockExternal(page)
  await page.setViewportSize({ width: WIDTH, height: 1000 })
  await page.goto(
    `/harness.html?mode=analysis&nslc=TW.HWA..HNZ&theme=${theme}&locale=${locale}`
  )
  // The mock has no analysis: the page shows its error and one Retry button.
  const retry = page.locator("main").getByRole("button")
  await expect(retry).toBeVisible()
  await page.evaluate((report) => {
    const engine = window.__QN_ENGINE as MockEngine
    engine.analyzeChannel = () => Promise.resolve(report as never)
  }, syntheticAnalysisReport())
  await retry.click()
  // Three waveforms, PGA/PGV/JMA, Fourier, the response spectrum, one
  // engineering panel.
  await expect(page.locator("[data-analysis-chart]")).toHaveCount(9)
  await page.evaluate(() => document.fonts.ready.then(() => undefined))
  await settle(page)
}

/** Grows the viewport to the whole scrolling report, so one picture holds it. */
async function fitReport(page: Page) {
  const height = await page.evaluate(() => {
    const main = document.querySelector("main")
    if (!main) {
      return 1000
    }
    const chrome = document.documentElement.clientHeight - main.clientHeight
    return Math.ceil(chrome + main.scrollHeight)
  })
  await page.setViewportSize({
    width: WIDTH,
    height: Math.min(Math.max(height, 1000), 8000),
  })
  await settle(page)
}

async function chartIds(page: Page): Promise<string[]> {
  return page
    .locator("[data-analysis-chart]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-analysis-chart") ?? "")
    )
}

async function shootCharts(page: Page, tag: string) {
  for (const id of await chartIds(page)) {
    await page
      .locator(`[data-analysis-chart="${id}"]`)
      .screenshot({ path: `${SHOTS}/${tag}-chart-${id}.png` })
  }
}

/** The share preview's PNG as soon as it differs from `previous`. */
async function sharePng(page: Page, previous: string): Promise<string> {
  const img = page.locator("img[data-analysis-share-preview]")
  await expect(img).toHaveClass(/opacity-100/)
  await expect
    .poll(async () => {
      const src = (await img.getAttribute("src")) ?? ""
      return src !== previous && src.startsWith("data:image/png;base64,")
    })
    .toBe(true)
  return (await img.getAttribute("src")) ?? ""
}

function writePng(path: string, src: string) {
  writeFileSync(
    path,
    Buffer.from(src.replace(/^data:image\/png;base64,/, ""), "base64")
  )
}

test.beforeAll(() => {
  mkdirSync(SHOTS, { recursive: true })
})

for (const { theme, locale } of VARIANTS) {
  test(`analysis charts and share image, ${theme} ${locale}`, async ({
    page,
  }) => {
    test.setTimeout(120_000)
    const tag = `${theme}-${locale}`
    await openAnalysis(page, theme, locale)

    // The whole window, then each chart on its own.
    await fitReport(page)
    await page.screenshot({ path: `${SHOTS}/${tag}-window.png` })
    await shootCharts(page, tag)
    await page
      .locator("[data-analysis-cards]")
      .screenshot({ path: `${SHOTS}/${tag}-cards.png` })

    // The other response spectrum and engineering panels.
    await page.locator("[data-analysis-spectrum=sa]").click()
    await expect(page.locator('[data-analysis-chart="sa"]')).toBeVisible()
    await settle(page)
    await page
      .locator('[data-analysis-chart="sa"]')
      .screenshot({ path: `${SHOTS}/${tag}-chart-sa.png` })
    for (const tab of ["hvsr", "husid"] as const) {
      await page.locator(`[data-analysis-engineering=${tab}]`).click()
      await expect(page.locator(`[data-analysis-chart="${tab}"]`)).toBeVisible()
      await settle(page)
      await page
        .locator(`[data-analysis-chart="${tab}"]`)
        .screenshot({ path: `${SHOTS}/${tag}-chart-${tab}.png` })
    }

    // The share image in both of its themes, at its own 2400 × 1760.
    await page.locator("[data-analysis-share]").click()
    const initial = await sharePng(page, "")
    const other: Theme = theme === "dark" ? "light" : "dark"
    await page.locator(`[data-analysis-share-theme=${other}]`).click()
    const flipped = await sharePng(page, initial)
    writePng(`${SHOTS}/${tag}-share-${other}.png`, flipped)
    await page.locator(`[data-analysis-share-theme=${theme}]`).click()
    writePng(
      `${SHOTS}/${tag}-share-${theme}.png`,
      await sharePng(page, flipped)
    )
    await page.keyboard.press("Escape")
    await expect(page.locator("img[data-analysis-share-preview]")).toHaveCount(
      0
    )

    // Spacious density: the charts' type follows the page's.
    if (locale === "zh-TW") {
      await storeSettings(page, {
        type: "set",
        section: "display",
        patch: { density: "spacious" },
      })
      await settle(page)
      await fitReport(page)
      await page.screenshot({ path: `${SHOTS}/${tag}-window-spacious.png` })
    }
  })
}
