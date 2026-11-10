import { mkdirSync, readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, test, type Page } from "@playwright/test"

// Frames recorded from EarthScope with QN_RECORD=1. See fixtures/README.md.
const here = dirname(fileURLToPath(import.meta.url))
const shots = process.env.QN_SHOTS_DIR ?? resolve(here, "../test-results/shots/real")

const HELI_LINES = 24

const stations = [
  {
    id: { net: "TW", sta: "NACB" },
    name: "Nanao",
    channels: [{ loc: "", cha: "BHZ" }],
  },
]

function fixture(name: string): string {
  return readFileSync(resolve(here, "fixtures", name)).toString("base64")
}

async function openHarness(page: Page, theme: string) {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(`/harness.html?theme=${theme}&locale=en&frame=live&fixed=1&readback=1`)
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
}

async function push(page: Page, encoded: string) {
  await page.evaluate((payload) => {
    const binary = atob(payload)
    const bytes = new Uint8Array(binary.length)
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i)
    }
    window.__QN_ENGINE?.pushFrame(bytes.buffer)
  }, encoded)
}

/** Fraction of each horizontal band that has any ink, top band first. */
async function bandInk(page: Page, selector: string, bands: number): Promise<number[]> {
  return page.evaluate(
    ({ selector, bands }) => {
      const canvas = document.querySelector(selector)
      if (!(canvas instanceof HTMLCanvasElement)) {
        return []
      }
      const gl = (canvas as HTMLCanvasElement & { __qnGl?: WebGL2RenderingContext }).__qnGl
      if (!gl || canvas.width < 2 || canvas.height < bands) {
        return []
      }
      const { width, height } = canvas
      const pixels = new Uint8Array(width * height * 4)
      gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
      const counts = Array.from({ length: bands }, () => 0)
      for (let y = 0; y < height; y += 1) {
        const band = bands - 1 - Math.floor((y / height) * bands)
        for (let x = 0; x < width; x += 1) {
          if ((pixels[(y * width + x) * 4 + 3] ?? 0) > 0) {
            counts[band] = (counts[band] ?? 0) + 1
          }
        }
      }
      return counts.map((count) => count / ((width * height) / bands))
    },
    { selector, bands }
  )
}

/** Distinct colours in one horizontal band, quantised to 5 bits per channel. */
async function bandColours(page: Page, selector: string, bands: number, band: number): Promise<number> {
  return page.evaluate(
    ({ selector, bands, band }) => {
      const canvas = document.querySelector(selector)
      if (!(canvas instanceof HTMLCanvasElement)) {
        return 0
      }
      const gl = (canvas as HTMLCanvasElement & { __qnGl?: WebGL2RenderingContext }).__qnGl
      if (!gl) {
        return 0
      }
      const { width, height } = canvas
      const pixels = new Uint8Array(width * height * 4)
      gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
      const y0 = Math.floor(height * (1 - (band + 1) / bands))
      const y1 = Math.floor(height * (1 - band / bands))
      const seen = new Set<number>()
      for (let y = y0; y < y1; y += 1) {
        for (let x = 0; x < width; x += 1) {
          const i = (y * width + x) * 4
          if ((pixels[i + 3] ?? 0) > 0) {
            seen.add(
              (((pixels[i] ?? 0) >> 3) << 10) |
                (((pixels[i + 1] ?? 0) >> 3) << 5) |
                ((pixels[i + 2] ?? 0) >> 3)
            )
          }
        }
      }
      return seen.size
    },
    { selector, bands, band }
  )
}

for (const theme of ["dark", "light"]) {
  test(`a real helicorder frame draws every line (${theme})`, async ({ page }) => {
    await openHarness(page, theme)
    await page.evaluate((list) => {
      window.__QN_ENGINE?.pushEvent({ type: "stations", stations: list })
    }, stations)
    await page.getByRole("button", { name: "Helicorder", exact: true }).click()
    await expect(page.getByRole("button", { name: "15 min", exact: true })).toBeVisible()
    await push(page, fixture("heli-6h.bin"))

    await expect
      .poll(async () => (await bandInk(page, "[data-heli] canvas", HELI_LINES)).length)
      .toBe(HELI_LINES)
    await expect
      .poll(async () => {
        const ink = await bandInk(page, "[data-heli] canvas", HELI_LINES)
        return Math.min(...ink.slice(0, HELI_LINES - 1))
      })
      .toBeGreaterThan(0.03)

    const ink = await bandInk(page, "[data-heli] canvas", HELI_LINES)
    const sorted = [...ink].sort((a, b) => a - b)
    const median = sorted[Math.floor(sorted.length / 2)] ?? 0
    expect(median).toBeLessThan(0.75)

    mkdirSync(shots, { recursive: true })
    await page.screenshot({ path: `${shots}/heli-${theme}.png` })
  })

  test(`a real spectrogram frame fills its row (${theme})`, async ({ page }) => {
    await openHarness(page, theme)
    await push(page, fixture("spectro-30m.bin"))

    await expect
      .poll(async () => (await bandInk(page, "[data-plot] canvas", 2))[0] ?? 0)
      .toBeGreaterThan(0.5)
    expect(await bandColours(page, "[data-plot] canvas", 2, 0)).toBeGreaterThan(40)
    expect((await bandInk(page, "[data-plot] canvas", 2))[1] ?? 0).toBeGreaterThan(0.02)

    mkdirSync(shots, { recursive: true })
    await page.screenshot({ path: `${shots}/spectro-${theme}.png` })
  })

  test(`real spectra and particle motion draw (${theme})`, async ({ page }) => {
    await openHarness(page, theme)
    await push(page, fixture("xy-30m.bin"))

    await expect
      .poll(async () => {
        const ink = await bandInk(page, "[data-plot] canvas", 2)
        return Math.min(ink[0] ?? 0, ink[1] ?? 0)
      })
      .toBeGreaterThan(0.002)
    await expect(page.getByText("Frequency (Hz)", { exact: true })).toBeVisible()
    await expect(page.getByText("East", { exact: true })).toBeVisible()
    await expect(page.getByText("North", { exact: true })).toBeVisible()

    mkdirSync(shots, { recursive: true })
    await page.screenshot({ path: `${shots}/xy-${theme}.png` })
  })
}
