import { mkdirSync, readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, test, type Page } from "@playwright/test"

import type { MockEngine } from "../src/engine/client.ts"
import {
  bandColours,
  bandInk,
  canvasHash,
  keepLines,
  mapLine,
  mapSpectroColumns,
  openWave,
  PLOT,
  pushClock,
  pushFrame,
  recordTexUploads,
  setPageHidden,
  shownWindow,
  spectroGrid,
  spectroPatch,
  texUploads,
  withholdGrids,
} from "./helpers-wave.ts"

// Frames recorded from EarthScope with QN_RECORD=1 (fixtures/README.md),
// drawn through the real decoder and WebGL renderer in both themes.
const here = dirname(fileURLToPath(import.meta.url))
const shots = `${process.env.QN_SHOTS_DIR ?? resolve(here, "../test-results/shots")}/real`

const HELI_LINES = 24
const WAVE = `${PLOT} canvas`

function fixture(name: string): Buffer {
  return readFileSync(resolve(here, "fixtures", name))
}

/** `now`, `t0` and `t1` from a recorded frame's header. */
function header(frame: Buffer): { now: number; t0: number; t1: number } {
  const length = frame.readUInt32LE(8)
  return JSON.parse(frame.subarray(12, 12 + length).toString("utf8"))
}

async function shoot(page: Page, name: string) {
  mkdirSync(shots, { recursive: true })
  await page.screenshot({ path: `${shots}/${name}.png` })
}

/**
 * Opens the helicorder window's page (`?mode=helicorder`, the page
 * src/main.tsx opens for `engine.openHelicorderWindow`) on the recorded
 * channel, and waits until the harness has pushed its own clock and frame.
 */
async function openHeliWindow(page: Page, theme: "dark" | "light") {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.route(
    (url) => url.hostname !== "127.0.0.1" && url.hostname !== "localhost",
    (route) => route.abort()
  )
  await page.goto(
    `/harness.html?theme=${theme}&locale=en&readback=1&mode=helicorder&nslc=TW.NACB..BHZ`
  )
  await page.waitForFunction(
    () => {
      const engine = window.__QN_ENGINE as MockEngine | undefined
      return (
        engine !== undefined &&
        engine["lastFrame"] !== null &&
        engine["notices"].some((notice) => notice.type === "stats")
      )
    },
    null,
    { timeout: 20_000 }
  )
  await expect(page.locator("[data-heli]")).toBeVisible()
}

function median(values: number[]): number {
  const sorted = [...values].sort((a, b) => a - b)
  return sorted[Math.floor(sorted.length / 2)] ?? 0
}

for (const theme of ["dark", "light"] as const) {
  test(`a real helicorder frame draws every line (${theme})`, async ({
    page,
  }) => {
    // The helicorder is its own window now.
    const frame = fixture("heli-6h.bin")
    await openHeliWindow(page, theme)
    await pushClock(page, header(frame).now)
    await pushFrame(page, frame)
    await expect
      .poll(
        async () =>
          (await bandInk(page, "[data-heli] canvas", HELI_LINES)).length
      )
      .toBe(HELI_LINES)
    // Every finished line has ink; the last one is still being recorded.
    await expect
      .poll(async () => {
        const ink = await bandInk(page, "[data-heli] canvas", HELI_LINES)
        return Math.min(...ink.slice(0, HELI_LINES - 1))
      })
      .toBeGreaterThan(0.03)
    // Lines are clipped to their band instead of filling the canvas.
    expect(
      median(await bandInk(page, "[data-heli] canvas", HELI_LINES))
    ).toBeLessThan(0.75)
    await shoot(page, `heli-${theme}`)
  })

  // R11: the engine sends a helicorder line the page already holds as kept,
  // with no samples. The page draws it from the previous frame, pixel for
  // pixel as a whole frame.
  test(`kept helicorder lines draw what whole frames draw (${theme})`, async ({
    page,
  }) => {
    const canvas = "[data-heli] canvas"
    const newest = HELI_LINES - 1
    const whole = fixture("heli-6h.bin")
    const changed = mapLine(whole, newest, (value) => value * 0.25)
    const allButNewest = (index: number) => index < newest
    await openHeliWindow(page, theme)
    await pushClock(page, header(whole).now)
    await pushFrame(page, whole)
    await expect
      .poll(async () => (await bandInk(page, canvas, HELI_LINES)).length)
      .toBe(HELI_LINES)
    await expect
      .poll(async () => {
        const ink = await bandInk(page, canvas, HELI_LINES)
        return Math.min(...ink.slice(0, newest))
      })
      .toBeGreaterThan(0.03)
    const before = await canvasHash(page, canvas)
    await pushFrame(page, changed)
    await expect.poll(() => canvasHash(page, canvas)).not.toBe(before)
    const after = await canvasHash(page, canvas)

    // Only the newest line travels; every other line is drawn from the
    // frame before, which held the same lines.
    const back = keepLines(whole, allButNewest)
    expect(back.length * 10).toBeLessThan(whole.length)
    await pushFrame(page, back)
    await expect.poll(() => canvasHash(page, canvas)).toBe(before)
    await pushFrame(page, keepLines(changed, allButNewest))
    await expect.poll(() => canvasHash(page, canvas)).toBe(after)
    // Every line kept: nothing moves.
    await pushFrame(
      page,
      keepLines(changed, () => true)
    )
    await page.waitForTimeout(300)
    expect(await canvasHash(page, canvas)).toBe(after)
  })

  test(`a real spectrogram frame fills its row (${theme})`, async ({
    page,
  }) => {
    const frame = fixture("spectro-30m.bin")
    const { now, t0, t1 } = header(frame)
    // A file loaded over the frame's window puts the manual window's wave
    // pane on it (the 跳到時間 field, in both windows since phase 7a, keeps
    // the span, which is not the frame's).
    await openWave(page, {
      theme,
      manual: { t0, t1, channels: ["TW.NACB..BHZ"] },
    })
    await pushClock(page, now)
    await expect
      .poll(async () => {
        const shown = await shownWindow(page)
        return shown?.kind === "fixed"
          ? Math.abs(shown.t0 - t0) + Math.abs(shown.t1 - t1)
          : 1e9
      })
      .toBeLessThan(0.01)
    await pushFrame(page, frame)
    await expect(page.locator("[data-row]")).toHaveCount(2)

    await expect
      .poll(async () => (await bandInk(page, WAVE, 2))[0] ?? 0)
      .toBeGreaterThan(0.5)
    expect(await bandColours(page, WAVE, 2, 0)).toBeGreaterThan(40)
    expect((await bandInk(page, WAVE, 2))[1] ?? 0).toBeGreaterThan(0.02)
    await shoot(page, `spectro-${theme}`)
  })

  // R10: a live spectrogram row sends only the columns that changed. The
  // page writes them over the grid it holds and uploads just those texture
  // rows, pixel for pixel what the whole grid draws, also after a hidden
  // window coalesced several patches into one paint.
  test(`patched spectrogram columns draw what the whole grid draws (${theme})`, async ({
    page,
  }) => {
    const whole = fixture("spectro-30m.bin")
    const { now, t0, t1 } = header(whole)
    await openWave(page, {
      theme,
      manual: { t0, t1, channels: ["TW.NACB..BHZ"] },
    })
    await pushClock(page, now)
    await expect
      .poll(async () => {
        const shown = await shownWindow(page)
        return shown?.kind === "fixed"
          ? Math.abs(shown.t0 - t0) + Math.abs(shown.t1 - t1)
          : 1e9
      })
      .toBeLessThan(0.01)
    const { row, k0, dt, cols } = spectroGrid(whole)
    // Columns a third and two thirds into the view, both on screen.
    const at = (fraction: number) =>
      Math.max(0, Math.floor((t0 + fraction * (t1 - t0)) / dt) - k0)
    const firstA = Math.min(at(1 / 3), cols - 40)
    const firstB = Math.min(at(2 / 3), cols - 40)
    const quieter = mapSpectroColumns(whole, row, firstA, 24, (v) => v - 30)
    const both = mapSpectroColumns(quieter, row, firstB, 16, (v) => v + 20)

    await pushFrame(page, whole)
    await expect
      .poll(async () => (await bandInk(page, WAVE, 2))[row] ?? 0)
      .toBeGreaterThan(0.5)
    const plain = await canvasHash(page, WAVE)
    for (const [frame, name] of [
      [quieter, "quieter"],
      [both, "both"],
    ] as const) {
      await pushFrame(page, frame)
      await expect.poll(() => canvasHash(page, WAVE), name).not.toBe(plain)
    }
    const wantBoth = await canvasHash(page, WAVE)
    await pushFrame(page, quieter)
    await expect.poll(() => canvasHash(page, WAVE)).not.toBe(wantBoth)
    const wantQuieter = await canvasHash(page, WAVE)
    await pushFrame(page, whole)
    await expect.poll(() => canvasHash(page, WAVE)).toBe(plain)

    // One patch, then one back: each uploads its own columns only.
    await recordTexUploads(page, WAVE)
    const patch = spectroPatch(quieter, row, firstA, 24)
    // The wave row still travels whole; the grid sends 24 of its columns.
    expect(patch.length * 5).toBeLessThan(whole.length)
    await pushFrame(page, patch)
    await expect.poll(() => canvasHash(page, WAVE)).toBe(wantQuieter)
    await pushFrame(page, spectroPatch(whole, row, firstA, 24))
    await expect.poll(() => canvasHash(page, WAVE)).toBe(plain)
    expect(await texUploads(page, WAVE)).toEqual([
      [firstA, 24],
      [firstA, 24],
    ])

    // Hidden: two patches and frames without the grid, drawn as one when
    // the window shows, over both patches' columns.
    await setPageHidden(page, true)
    await pushFrame(page, spectroPatch(quieter, row, firstA, 24))
    await pushFrame(page, withholdGrids(quieter))
    await pushFrame(page, spectroPatch(both, row, firstB, 16))
    await pushFrame(page, withholdGrids(both))
    await setPageHidden(page, false)
    await expect.poll(() => canvasHash(page, WAVE)).toBe(wantBoth)
    expect(await texUploads(page, WAVE)).toEqual([
      [firstA, firstB + 16 - firstA],
    ])
    await shoot(page, `spectro-patched-${theme}`)
  })

  test(`real spectra and particle motion draw (${theme})`, async ({ page }) => {
    await openWave(page, { theme })
    await pushFrame(page, fixture("xy-30m.bin"))
    await expect(page.locator("[data-row]")).toHaveCount(2)
    await expect
      .poll(async () => {
        const ink = await bandInk(page, WAVE, 2)
        return Math.min(ink[0] ?? 0, ink[1] ?? 0)
      })
      .toBeGreaterThan(0.002)
    await expect(
      page.getByText("Frequency (Hz)", { exact: true })
    ).toBeVisible()
    await expect(
      page.getByText("PSD (dB re 1 count²/Hz)", { exact: true })
    ).toBeVisible()
    await expect(page.getByText("East (counts)", { exact: true })).toBeVisible()
    await expect(
      page.getByText("North (counts)", { exact: true })
    ).toBeVisible()
    await shoot(page, `xy-${theme}`)
  })

  test(`real live and archive frames draw every row (${theme})`, async ({
    page,
  }) => {
    // The live recording ends 242 s before its `now`, so a 10-minute live
    // window shows it in its middle.
    await openWave(page, { theme, query: "&span=600" })
    await expect(page.locator("[data-row]")).toHaveCount(8)
    await expect
      .poll(async () => Math.min(...(await bandInk(page, WAVE, 8))))
      .toBeGreaterThan(0.01)
    await shoot(page, `live-${theme}`)

    await openWave(page, { theme, query: "&frame=3h&span=10800" })
    await expect(page.locator("[data-row]")).toHaveCount(8)
    await expect
      .poll(async () => Math.min(...(await bandInk(page, WAVE, 8))))
      .toBeGreaterThan(0.05)
    await shoot(page, `archive-${theme}`)
  })
}
