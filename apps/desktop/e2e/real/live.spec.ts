import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import { blockExternal } from "../helpers-shell.ts"

// Needs QN_REAL: the URL of a desktop bridge (`QN_BRIDGE=<port>`, built with
// `--features bridge`) that is streaming live EarthScope data.

const shots = process.env.QN_SHOTS_DIR ?? "test-results/shots"

/** Share of each row's width that has to carry trace ink, not coverage hatch. */
const MIN_INK = 0.15

test("live EarthScope rows draw trace ink", async ({ page }) => {
  test.setTimeout(180_000)
  const bridge = process.env.QN_REAL
  if (!bridge) {
    throw new Error("QN_REAL is not set")
  }
  await blockExternal(page)
  // The helicorder draws with WebGL too. With the top pane folded only the
  // wave rows own the readback context this test reads.
  await page.addInitScript(() => {
    localStorage.setItem(
      "qn.workspace.v2",
      JSON.stringify({
        top: { tab: "helicorder", collapsed: true, fraction: 0.4 },
      })
    )
  })
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    `/harness.html?bridge=${encodeURIComponent(bridge)}&locale=en&theme=dark&readback=1`
  )
  await expect(page.locator("[data-led=source]")).toHaveAttribute(
    "data-state",
    "live",
    { timeout: 60_000 }
  )
  await expect(page.locator("[data-live]")).toBeVisible()
  await expect(page.locator("[data-heli]")).toHaveCount(0)
  const rows = page.locator("[data-row]")
  await expect(rows).toHaveCount(8, { timeout: 120_000 })
  await expect(rows.first()).toBeVisible()
  await expect(rows.nth(7)).toBeVisible()
  await expect.poll(async () => rowInk(page), { timeout: 120_000 }).toBe("ok")
  mkdirSync(shots, { recursive: true })
  await page.screenshot({ path: `${shots}/live.png` })
})

/** `ok`, or the per-row fraction of columns whose trace alpha is above the hatch. */
async function rowInk(page: Page): Promise<string> {
  return page.evaluate((minInk) => {
    const gl = (window as Window & { __QN_GL?: WebGL2RenderingContext }).__QN_GL
    const canvas = gl?.canvas
    if (!gl || !(canvas instanceof HTMLCanvasElement)) {
      return "no gl"
    }
    const width = canvas.width
    const height = canvas.height
    const bands = document.querySelectorAll("[data-row]").length
    if (width < 2 || height < 2 || bands !== 8) {
      return `canvas ${width}x${height} rows ${bands}`
    }
    const pixels = new Uint8Array(width * height * 4)
    gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
    const rowHeight = Math.floor(height / bands)
    if (rowHeight < 4) {
      return "short rows"
    }
    const problems: string[] = []
    for (let row = 0; row < bands; row += 1) {
      const y0 = height - (row + 1) * rowHeight + 2
      const y1 = height - row * rowHeight - 2
      let ink = 0
      const plot = width - 2
      for (let x = 1; x < width - 1; x += 1) {
        for (let y = y0; y < y1; y += 1) {
          if ((pixels[(y * width + x) * 4 + 3] ?? 0) > 128) {
            ink += 1
            break
          }
        }
      }
      if (ink < plot * minInk) {
        problems.push(`row ${row} ${(ink / plot).toFixed(3)}`)
      }
    }
    return problems.length === 0 ? "ok" : problems.join("; ")
  }, MIN_INK)
}
