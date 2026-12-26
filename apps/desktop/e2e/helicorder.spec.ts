import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import type { MockEngine } from "../src/engine/client.ts"
import {
  blockExternal,
  clock,
  encodeFrame,
  event,
  heliView,
  openApp,
  origin,
  pushEvent,
  pushFrame,
  pushStations,
  reference,
  secondsOfDay,
  setClock,
  shotsDir,
  SIZES,
} from "./helpers-event.ts"
import { seedStore, settingsSent, storeSettings } from "./helpers-prefs.ts"
import {
  canvasHash,
  keepLines,
  recordTexUploads,
  setPageHidden,
  texUploads,
} from "./helpers-wave.ts"
import { assertLayout } from "./overlap.ts"

/**
 * 連續記錄圖 window (`?mode=helicorder`, the page src/main.tsx opens for
 * `engine.openHelicorderWindow`): toolbar, click and double-click to pick a
 * window for the manual window, the picked window's band, event ticks, keys,
 * wheel, empty state.
 */

const START = 1_699_999_200
const LINE_S = 900
const LINES = 48
const COLS = 32
const NOW_LINE = 47
const NOW_OFFSET = 300
/** The engine clock while the helicorder frame is shown. */
const NOW = START + NOW_LINE * LINE_S + NOW_OFFSET
const SPAN_S = LINES * LINE_S
/** A click picks this window: 60 s before the time to 240 s after it. */
const PICK_BEFORE = 60
const PICK_SPAN = 300
const CHANNEL = "TW.KMNB..BHZ"
const BIG = { width: 1600, height: 1000 }

const shots = shotsDir("shots-heli")

function lineLabel(index: number): string {
  const at = new Date((START + index * LINE_S + 8 * 3600) * 1000)
  const two = (n: number) => String(n).padStart(2, "0")
  const time = `${two(at.getUTCHours())}:${two(at.getUTCMinutes())}`
  return index === 0
    ? `${two(at.getUTCMonth() + 1)}-${two(at.getUTCDate())} ${time}`
    : time
}

/** The helicorder frame; `newest` shifts the phase of the newest line. */
function helicorderFrame(newest = 0): Buffer {
  const lines = Array.from(
    { length: LINES },
    (_, index) => START + index * LINE_S
  )
  const samples: number[] = []
  for (let line = 0; line < LINES; line += 1) {
    const shift = line === LINES - 1 ? newest : 0
    for (let col = 0; col < COLS; col += 1) {
      if (col >= 8 && col < 16) {
        samples.push(Number.NaN, Number.NaN)
        continue
      }
      const x = col / COLS
      const mid = Math.sin(x * Math.PI * 5 + line * 0.7 + shift) * 0.28
      const amp = 0.05 + 0.42 * Math.abs(Math.sin(x * Math.PI * 9 + line * 0.4))
      samples.push(mid - amp, mid + amp)
    }
  }
  const rows = lines.map((_, index) => ({
    label: lineLabel(index),
    rate: 40,
    y_min: -1,
    y_max: 1,
    latency_s: null,
    mode: "columns",
    count: COLS,
    coverage: index === 3 ? [{ state: "empty", t0: 520, t1: 640 }] : [],
  }))
  return encodeFrame(
    {
      viewport: "helicorder",
      now: NOW,
      t0: 0,
      t1: LINE_S,
      dt: LINE_S / COLS,
      k0: 0,
      rows,
      ticks: [
        { t: 0, major: true, label: "0" },
        { t: 300, major: true, label: "5" },
        { t: 600, major: true, label: "10" },
      ],
      helicorder: {
        line_s: LINE_S,
        lines,
        now_line: NOW_LINE,
        now_offset_s: NOW_OFFSET,
        half: 1,
      },
    },
    samples
  )
}

const HELI_FRAME = helicorderFrame()

function timeAt(line: number, fraction: number): number {
  return START + line * LINE_S + fraction * LINE_S
}

interface HeliWindowOptions {
  theme?: "dark" | "light"
  size?: { width: number; height: number }
  /** The window's initial channel (`&nslc=`); null opens it without one. */
  nslc?: string | null
}

/**
 * Opens the helicorder window's page and waits until the harness has pushed
 * its own clock and frame.
 */
async function openHeliWindow(page: Page, options: HeliWindowOptions = {}) {
  await blockExternal(page)
  await page.setViewportSize(options.size ?? BIG)
  const nslc = options.nslc === undefined ? CHANNEL : options.nslc
  const query = [
    `theme=${options.theme ?? "dark"}`,
    "locale=zh-TW",
    "frame=live",
    "readback=1",
    "mode=helicorder",
    ...(nslc ? [`nslc=${nslc}`] : []),
  ].join("&")
  await page.goto(`/harness.html?${query}`)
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

/** Opens the helicorder window on `TW.KMNB..BHZ` with the helicorder frame drawn. */
async function openHeli(page: Page, options: HeliWindowOptions = {}) {
  await openHeliWindow(page, options)
  await setClock(page, NOW)
  await pushFrame(page, HELI_FRAME)
  await expect(page.locator("[data-heli]")).not.toHaveAttribute(
    "data-arrived",
    "0"
  )
  await expect(page.locator("[data-heli] [data-plot]")).toBeVisible()
}

/**
 * Replaces the mock engine's `openManualWindow` with one that records the
 * options each call passes.
 */
async function recordManualWindows(page: Page) {
  await page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    if (!engine) {
      return
    }
    const calls: unknown[] = []
    ;(window as unknown as { __qnManualWindows: unknown[] }).__qnManualWindows =
      calls
    engine.openManualWindow = (opts) => {
      calls.push(opts ?? null)
      return Promise.resolve()
    }
  })
}

interface ManualWindow {
  tab?: string
  t0?: number
  t1?: number
}

const manualWindows = (page: Page) =>
  page.evaluate(
    () =>
      ((window as unknown as { __qnManualWindows?: unknown[] })
        .__qnManualWindows ?? []) as ManualWindow[]
  )

async function plotBox(page: Page) {
  const box = await page.locator("[data-heli] [data-plot]").boundingBox()
  if (!box) {
    throw new Error("missing helicorder plot")
  }
  return box
}

async function pointAt(page: Page, line: number, fraction: number) {
  const box = await plotBox(page)
  return {
    x: box.x + fraction * box.width,
    y: box.y + ((line + 0.5) * box.height) / LINES,
  }
}

/** Seconds per CSS pixel along a line, the tolerance for pointer times. */
async function pixelSeconds(page: Page): Promise<number> {
  const box = await plotBox(page)
  return LINE_S / box.width
}

async function bands(page: Page) {
  return page.locator("[data-heli-band]").evaluateAll((nodes) =>
    nodes.map((node) => {
      const style = (node as HTMLElement).style
      return {
        line: Number(node.getAttribute("data-heli-band")),
        left: Number.parseFloat(style.left),
        width: Number.parseFloat(style.width),
      }
    })
  )
}

async function traceInk(page: Page): Promise<string> {
  return page.evaluate(
    ({ cols, nan0, nan1, n }) => {
      const canvas = document.querySelector("[data-heli] canvas")
      if (!(canvas instanceof HTMLCanvasElement)) {
        return "no canvas"
      }
      const gl = (
        canvas as HTMLCanvasElement & { __qnGl?: WebGL2RenderingContext }
      ).__qnGl
      if (!gl) {
        return "no gl"
      }
      const width = canvas.width
      const height = canvas.height
      if (width < 2 || height < n) {
        return "empty canvas"
      }
      const pixels = new Uint8Array(width * height * 4)
      gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
      const inkX = Math.min(width - 1, Math.floor((2.5 / cols) * width))
      const nanX = Math.min(
        width - 1,
        Math.floor(((nan0 + nan1) / 2 / cols) * width)
      )
      const lit = (x: number, y: number) =>
        (pixels[(y * width + x) * 4 + 3] ?? 0) > 128
      const problems: string[] = []
      for (let row = 0; row < n; row += 1) {
        const yLo = Math.floor(height * (1 - (row + 1) / n))
        const yHi = Math.floor(height * (1 - row / n))
        let ink = false
        let hole = false
        for (let y = yLo; y < yHi; y += 1) {
          ink ||= lit(inkX, y)
          hole ||= lit(nanX, y)
        }
        if (!ink) {
          problems.push(`row ${row} has no ink`)
        }
        if (hole) {
          problems.push(`row ${row} has ink in a NaN column`)
        }
      }
      return problems.length === 0 ? "ok" : problems.slice(0, 6).join("; ")
    },
    { cols: COLS, nan0: 8, nan1: 16, n: LINES }
  )
}

/** The STFT window the helicorder last asked the engine for. */
const heliSpectroWindow = (page: Page) =>
  page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    const spec = engine?.helicorders.get("helicorder")
    return spec?.kind === "spectrogram" ? (spec.spectro_window_s ?? null) : null
  })

// The helicorder window kept its own copy of the prefs, so a channel's
// spectrogram window set in the main window never reached it. Both now read
// the engine's `display` and `channel_prefs` (docs/STATE.md,
// "Settings sections").
test("the helicorder spectrogram uses the engine's channel and global windows, and follows a change from another window", async ({
  page,
}) => {
  await seedStore(page, {
    config: [
      { type: "set", section: "display", patch: { spectro_window_s: 2 } },
      { type: "channel_prefs_set", nslc: CHANNEL, spectro_window_s: 10 },
    ],
  })
  await openHeli(page)
  await page.locator("[data-heli-kind=spectrogram]").click()
  await expect.poll(() => heliSpectroWindow(page)).toBe(10)

  await storeSettings(page, {
    type: "channel_prefs_set",
    nslc: CHANNEL,
    spectro_window_s: 4,
  })
  await expect.poll(() => heliSpectroWindow(page)).toBe(4)
  await storeSettings(page, {
    type: "channel_prefs_set",
    nslc: CHANNEL,
    spectro_window_s: null,
  })
  await expect.poll(() => heliSpectroWindow(page)).toBe(2)

  // The helicorder's own control writes the same setting.
  await page.locator("[data-spectro-db-trigger]").click()
  await page
    .locator(
      "[data-spectro-db-menu] [data-spectro-window-editor=global] [data-spectro-window-preset='5']"
    )
    .click()
  await expect.poll(() => heliSpectroWindow(page)).toBe(5)
  expect(await settingsSent(page, "display")).toEqual([{ spectro_window_s: 5 }])
})

test("the toolbar sends channel, line length, span and filter", async ({
  page,
}) => {
  await openHeli(page)
  await expect
    .poll(() => heliView(page), { timeout: 15_000 })
    .toMatchObject({
      nslc: CHANNEL,
      line_s: 900,
      lines: 48,
      end: null,
      filter: { kind: "none" },
    })
  const first = await heliView(page)
  const dpr = await page.evaluate(() => window.devicePixelRatio || 1)
  expect(first?.px_width ?? 0).toBeGreaterThan(64)
  expect(
    Math.abs((first?.px_width ?? 0) - (first?.axis_px_width ?? 0) * dpr)
  ).toBeLessThan(1.5)

  await expect(page.locator("[data-heli-channel]")).toHaveText("TW.KMNB BHZ")
  await expect(page.locator("[data-heli-choice=line]")).toHaveText("15 分鐘")
  await expect(page.locator("[data-heli-choice=span]")).toHaveText("12 小時")
  await expect(page.locator("[data-heli-filter]")).toHaveText("不濾波")

  await pushStations(page)
  await page.locator("[data-heli-channel]").click()
  await page.locator('[data-heli-channel-item="TW.NACB..BHN"]').click()
  await expect(page.locator("[data-heli-channel]")).toHaveText("TW.NACB BHN")
  await expect
    .poll(() => heliView(page))
    .toMatchObject({ nslc: "TW.NACB..BHN" })

  await page.locator("[data-heli-choice=line]").click()
  await page.locator('[data-heli-choice-item="1800"]').click()
  await expect
    .poll(() => heliView(page))
    .toMatchObject({
      line_s: 1800,
      lines: 24,
    })
  await page.locator("[data-heli-choice=span]").click()
  await page.locator('[data-heli-choice-item="6"]').click()
  await expect
    .poll(() => heliView(page))
    .toMatchObject({
      line_s: 1800,
      lines: 12,
    })
  await expect(page.locator("[data-heli-choice=line]")).toHaveText("30 分鐘")
  await expect(page.locator("[data-heli-choice=span]")).toHaveText("6 小時")

  await page.locator("[data-heli-filter]").click()
  await page.locator('[data-heli-filter-item="帶通 1–10 Hz"]').click()
  await expect(page.locator("[data-heli-filter]")).toHaveText("帶通 1–10 Hz")
  await expect
    .poll(() => heliView(page))
    .toMatchObject({
      nslc: "TW.NACB..BHN",
      line_s: 1800,
      lines: 12,
      filter: { kind: "bandpass", low_hz: 1, high_hz: 10 },
    })
})

test("◀ ▶ scroll a quarter span through end, 現在 returns to now, and the keys do the same", async ({
  page,
}) => {
  await openHeli(page)
  const quarter = SPAN_S / 4
  const back = page.locator("[data-heli-scroll=back]")
  const forward = page.locator("[data-heli-scroll=forward]")
  const nowButton = page.locator("[data-heli-now]")
  await expect.poll(() => heliView(page)).toMatchObject({ end: null })
  await expect(forward).toBeDisabled()
  await expect(
    page.locator("span:has(> [data-heli-scroll=forward])")
  ).toHaveAttribute("title", "已經是最新的時間")
  await expect(nowButton).toHaveCount(0)

  await back.click()
  await expect
    .poll(async () => (await heliView(page))?.end ?? null)
    .not.toBeNull()
  const first = (await heliView(page))?.end ?? Number.NaN
  // From "follows now" the scroll starts at the engine's now.
  expect(first).toBeGreaterThanOrEqual(NOW - quarter)
  expect(first).toBeLessThan(NOW - quarter + 60)
  await expect(nowButton).toBeVisible()
  await expect(forward).toBeEnabled()

  await back.click()
  await expect
    .poll(async () => (await heliView(page))?.end)
    .toBeCloseTo(first - quarter, 3)
  await forward.click()
  await expect
    .poll(async () => (await heliView(page))?.end)
    .toBeCloseTo(first, 3)
  await nowButton.click()
  await expect.poll(() => heliView(page)).toMatchObject({ end: null })
  await expect(nowButton).toHaveCount(0)

  // The window sends its keys to the helicorder.
  const at = await pointAt(page, 10, 0.5)
  await page.mouse.move(at.x, at.y)
  await page.keyboard.press("ArrowLeft")
  await expect
    .poll(async () => (await heliView(page))?.end ?? null)
    .not.toBeNull()
  const keyed = (await heliView(page))?.end ?? Number.NaN
  expect(keyed).toBeGreaterThanOrEqual(NOW - quarter)
  expect(keyed).toBeLessThan(NOW - quarter + 60)
  await page.keyboard.press("ArrowLeft")
  await expect
    .poll(async () => (await heliView(page))?.end)
    .toBeCloseTo(keyed - quarter, 3)
  await page.keyboard.press("ArrowRight")
  await expect
    .poll(async () => (await heliView(page))?.end)
    .toBeCloseTo(keyed, 3)
  await page.keyboard.press("End")
  await expect.poll(() => heliView(page)).toMatchObject({ end: null })
  // The keys scroll only: no window was picked.
  await expect(page.locator("[data-heli-band]")).toHaveCount(0)
})

test("◀ then ▶ follows now again", async ({ page }) => {
  await openHeli(page)
  await page.locator("[data-heli-scroll=back]").click()
  await expect
    .poll(async () => (await heliView(page))?.end ?? null)
    .not.toBeNull()
  await page.locator("[data-heli-scroll=forward]").click()
  await expect.poll(() => heliView(page)).toMatchObject({ end: null })
  await expect(page.locator("[data-heli-now]")).toHaveCount(0)
  await expect(page.locator("[data-heli-scroll=forward]")).toBeDisabled()
})

test("a click picks a five-minute window drawn as a band, 分析 opens it in the manual window, and ✕ clears it", async ({
  page,
}) => {
  await openHeli(page)
  await recordManualWindows(page)
  const tolerance = (await pixelSeconds(page)) * 2
  const t = timeAt(20, 0.4)
  await expect(page.locator("[data-heli-band]")).toHaveCount(0)
  await expect(page.locator("[data-heli-analyze]")).toHaveCount(0)

  const at = await pointAt(page, 20, 0.4)
  await page.mouse.click(at.x, at.y)
  const analyze = page.locator("[data-heli-analyze]")
  await expect(analyze).toBeVisible()
  // The button names the clicked time (whole seconds).
  const label = (await analyze.textContent()) ?? ""
  expect(label).toContain("在手動模式分析")
  expect(
    Math.abs(secondsOfDay(label) - secondsOfDay(clock(t))),
    label
  ).toBeLessThan(tolerance + 1)
  // Clicking does not open the manual window yet.
  expect(await manualWindows(page)).toEqual([])

  await analyze.click()
  await expect.poll(() => manualWindows(page)).toHaveLength(1)
  const [picked] = await manualWindows(page)
  expect(picked?.tab).toBe("history")
  const t0 = picked?.t0 ?? Number.NaN
  const t1 = picked?.t1 ?? Number.NaN
  expect(t1 - t0).toBeCloseTo(PICK_SPAN, 6)
  expect(Math.abs(t0 + PICK_BEFORE - t)).toBeLessThan(tolerance)

  // The picked window is drawn back as one band on line 20.
  await expect.poll(() => bands(page)).toHaveLength(1)
  const [band] = await bands(page)
  expect(band?.line).toBe(20)
  const startPct = ((t0 - timeAt(20, 0)) / LINE_S) * 100
  expect(Math.abs((band?.left ?? 0) - startPct)).toBeLessThan(0.05)
  expect(
    Math.abs((band?.width ?? 0) - (PICK_SPAN / LINE_S) * 100)
  ).toBeLessThan(0.05)

  // ✕ drops the picked window.
  await page
    .locator("[data-heli]")
    .getByRole("button", { name: "關閉" })
    .click()
  await expect(page.locator("[data-heli-band]")).toHaveCount(0)
  await expect(analyze).toHaveCount(0)
})

test("a double click opens the manual window on the picked window", async ({
  page,
}) => {
  await openHeli(page)
  await recordManualWindows(page)
  const tolerance = (await pixelSeconds(page)) * 2
  const t = timeAt(12, 0.6)
  const at = await pointAt(page, 12, 0.6)
  await page.mouse.dblclick(at.x, at.y)
  await expect.poll(() => manualWindows(page)).toHaveLength(1)
  const [picked] = await manualWindows(page)
  expect(picked?.tab).toBe("history")
  const t0 = picked?.t0 ?? Number.NaN
  const t1 = picked?.t1 ?? Number.NaN
  expect(t1 - t0).toBeCloseTo(PICK_SPAN, 6)
  expect(Math.abs(t0 + PICK_BEFORE - t)).toBeLessThan(tolerance)
  await expect
    .poll(async () => (await bands(page)).map((b) => b.line))
    .toEqual([12])
})

test("the picked window's band crosses line breaks", async ({ page }) => {
  await openHeli(page)
  const tolerance = (await pixelSeconds(page)) * 2
  // Following now draws no band: nothing is picked yet.
  await expect(page.locator("[data-heli-band]")).toHaveCount(0)

  // A window that starts near the end of line 10 is drawn on 10 and 11.
  const t = timeAt(10, 0.97)
  const at = await pointAt(page, 10, 0.97)
  await page.mouse.click(at.x, at.y)
  await expect
    .poll(async () => (await bands(page)).map((b) => b.line))
    .toEqual([10, 11])
  const [head, tail] = await bands(page)
  const headStart = ((t - PICK_BEFORE - timeAt(10, 0)) / LINE_S) * 100
  const pct = (tolerance / LINE_S) * 100
  expect(Math.abs((head?.left ?? 0) - headStart)).toBeLessThan(pct)
  expect(Math.abs((head?.left ?? 0) + (head?.width ?? 0) - 100)).toBeLessThan(
    0.05
  )
  expect(tail?.left ?? -1).toBeCloseTo(0, 6)
  // Together the two segments are the whole picked window.
  expect(
    Math.abs(
      (head?.width ?? 0) + (tail?.width ?? 0) - (PICK_SPAN / LINE_S) * 100
    )
  ).toBeLessThan(0.05)
  await expect(page.locator("[data-heli-band]").first()).toBeVisible()
})

test("the current event's reference and origin times are short ticks", async ({
  page,
}) => {
  await openHeli(page)
  await expect(page.locator("[data-heli-tick]")).toHaveCount(0)
  await pushEvent(
    page,
    event({
      reference: reference({ time: timeAt(30, 0.5) }),
      origin: origin({ time: timeAt(30, 0.75) }),
    })
  )
  const box = await plotBox(page)
  for (const [kind, fraction] of [
    ["reference", 0.5],
    ["origin", 0.75],
  ] as const) {
    const tick = page.locator(`[data-heli-tick=${kind}]`)
    await expect(tick).toBeVisible()
    const place = await tick.boundingBox()
    if (!place) {
      throw new Error(`missing ${kind} tick`)
    }
    expect(
      Math.abs(place.x + place.width / 2 - (box.x + fraction * box.width))
    ).toBeLessThan(1.5)
    expect(
      Math.abs(place.y - (box.y + (30 * box.height) / LINES))
    ).toBeLessThan(1.5)
  }

  // Times off the plot draw no tick.
  await pushEvent(
    page,
    event({
      reference: reference({ time: START - 3600 }),
      origin: origin({ time: NOW + 3600 }),
    })
  )
  await expect(page.locator("[data-heli-tick]")).toHaveCount(0)
})

test("hover shows the time in the status bar, and the wheel does nothing", async ({
  page,
}) => {
  await openHeli(page)
  await expect.poll(() => heliView(page)).toMatchObject({ end: null })
  const readout = page.locator("footer .tabular-nums")
  await expect(readout).toHaveCount(0)
  await expect(page.locator("footer")).toContainText("點一下標記時間")
  // The readout shows whole seconds.
  const tolerance = (await pixelSeconds(page)) * 2 + 0.5
  const at = await pointAt(page, 5, 0.5)
  await page.mouse.move(at.x, at.y)
  await expect(readout).toBeVisible()
  const text = (await readout.textContent()) ?? ""
  expect(text).toContain("UTC+8")
  const expected = secondsOfDay(clock(timeAt(5, 0.5)))
  expect(Math.abs(secondsOfDay(text) - expected), text).toBeLessThan(tolerance)

  const heliBefore = await heliView(page)
  await page.mouse.wheel(0, 400)
  await page.mouse.wheel(0, -400)
  await page.mouse.wheel(400, 0)
  await page.keyboard.down("Control")
  await page.mouse.wheel(0, 400)
  await page.keyboard.up("Control")
  await page.waitForTimeout(400)
  expect(await heliView(page)).toEqual(heliBefore)
  await expect(page.locator("[data-heli-now]")).toHaveCount(0)
  await expect(page.locator("[data-heli-band]")).toHaveCount(0)
})

/** The now line's place along its line, in percent. */
const nowLeft = (page: Page) =>
  page
    .locator("[data-now]")
    .evaluate((node) => Number.parseFloat((node as HTMLElement).style.left))

/** Where the now line belongs at this moment, in percent. */
const nowExpected = (page: Page) =>
  page.evaluate(
    ({ offset, lineS }) => {
      const heli = document.querySelector<HTMLElement>("[data-heli]")
      const arrived = Number(heli?.dataset.arrived ?? 0)
      const elapsed = arrived === 0 ? 0 : (performance.now() - arrived) / 1000
      return ((offset + elapsed) / lineS) * 100
    },
    { offset: NOW_OFFSET, lineS: LINE_S }
  )

test("the now line moves with the clock twice a second, stops while the window is hidden, and catches up when shown", async ({
  page,
}) => {
  await openHeli(page)
  await expect(page.locator("[data-now]")).toBeVisible()
  // Half a second of clock is 0.056 % of a 15-minute line.
  const halfSecond = (0.5 / LINE_S) * 100
  const seen = await page.evaluate(async () => {
    const node = document.querySelector<HTMLElement>("[data-now]")
    const values = new Set<string>()
    const until = performance.now() + 2100
    while (performance.now() < until) {
      values.add(node?.style.left ?? "")
      await new Promise((resolve) => setTimeout(resolve, 40))
    }
    return values.size
  })
  expect(seen).toBeGreaterThanOrEqual(4)
  expect(
    Math.abs((await nowLeft(page)) - (await nowExpected(page)))
  ).toBeLessThanOrEqual(halfSecond * 1.5)

  await setPageHidden(page, true)
  await page.waitForTimeout(100)
  const hiddenAt = await nowLeft(page)
  await page.waitForTimeout(1600)
  expect(await nowLeft(page)).toBe(hiddenAt)

  await setPageHidden(page, false)
  await expect
    .poll(async () => (await nowLeft(page)) - hiddenAt)
    .toBeGreaterThan(halfSecond * 2)
  expect(
    Math.abs((await nowLeft(page)) - (await nowExpected(page)))
  ).toBeLessThanOrEqual(halfSecond * 1.5)
})

// R11: lines the page already holds come as kept rows with no samples. A
// frame that changes the newest line and is never drawn (the window is
// hidden) still hands that line on to the next frame, which keeps it.
test("kept lines draw what whole frames draw, even after a frame the hidden window never drew", async ({
  page,
}) => {
  const canvas = "[data-heli] canvas"
  await openHeli(page)
  await expect.poll(() => traceInk(page)).toBe("ok")
  const first = await canvasHash(page, canvas)
  const moved = helicorderFrame(1.3)
  await pushFrame(page, moved)
  await expect.poll(() => canvasHash(page, canvas)).not.toBe(first)
  const second = await canvasHash(page, canvas)
  await pushFrame(page, HELI_FRAME)
  await expect.poll(() => canvasHash(page, canvas)).toBe(first)

  const older = (index: number) => index < LINES - 1
  await setPageHidden(page, true)
  await pushFrame(page, keepLines(moved, older))
  await pushFrame(
    page,
    keepLines(moved, () => true)
  )
  await setPageHidden(page, false)
  await expect.poll(() => canvasHash(page, canvas)).toBe(second)
  expect(await traceInk(page)).toBe("ok")
})

/** Bins per helicorder spectrogram column; one column per 900 s / 32. */
const SPECTRO_BINS = 8
const SPECTRO_DT = LINE_S / COLS

/**
 * The helicorder as a spectrogram: one grid per line. A line `sent` picks
 * carries its grid, the others withhold it; `newest` shifts the newest line.
 */
function helicorderSpectroFrame(
  sent: (index: number) => boolean,
  newest = 0
): Buffer {
  const lines = Array.from(
    { length: LINES },
    (_, index) => START + index * LINE_S
  )
  const samples: number[] = []
  for (let line = 0; line < LINES; line += 1) {
    if (!sent(line)) {
      continue
    }
    const shift = line === LINES - 1 ? newest : 0
    for (let col = 0; col < COLS; col += 1) {
      for (let bin = 0; bin < SPECTRO_BINS; bin += 1) {
        samples.push(
          20 +
            (60 * bin) / (SPECTRO_BINS - 1) +
            15 * Math.sin(col / 3 + line * 0.5 + shift)
        )
      }
    }
  }
  const rows = lines.map((start, index) => ({
    label: lineLabel(index),
    rate: 40,
    y_min: 0,
    y_max: 0,
    latency_s: null,
    mode: "spectrogram",
    count: sent(index) ? (COLS * SPECTRO_BINS) / 2 : 0,
    coverage: [],
    grid: {
      k0: start / SPECTRO_DT,
      dt: SPECTRO_DT,
      cols: COLS,
      bins: SPECTRO_BINS,
      f_max: 20,
      db_min: 0,
      db_max: 100,
      has_payload: sent(index),
      freq_ticks: [],
    },
  }))
  return encodeFrame(
    {
      viewport: "helicorder",
      now: NOW,
      t0: 0,
      t1: LINE_S,
      dt: SPECTRO_DT,
      k0: 0,
      rows,
      ticks: [],
      helicorder: {
        line_s: LINE_S,
        lines,
        now_line: NOW_LINE,
        now_offset_s: NOW_OFFSET,
        half: 1,
      },
    },
    samples
  )
}

// R10: the helicorder spectrogram sends a line's grid only when it changed.
// A frame that sends the newest line and is never drawn (the window is
// hidden) hands that line on to the frame after, which sends none.
test("a spectrogram line sent while the window is hidden is drawn when it shows", async ({
  page,
}) => {
  const canvas = "[data-heli] canvas"
  const every = () => true
  const newest = (index: number) => index === LINES - 1
  await openHeli(page)
  const wave = await canvasHash(page, canvas)
  await pushFrame(page, helicorderSpectroFrame(every))
  await expect.poll(() => canvasHash(page, canvas)).not.toBe(wave)
  const first = await canvasHash(page, canvas)
  await pushFrame(page, helicorderSpectroFrame(every, 1.3))
  await expect.poll(() => canvasHash(page, canvas)).not.toBe(first)
  const second = await canvasHash(page, canvas)
  await pushFrame(page, helicorderSpectroFrame(every))
  await expect.poll(() => canvasHash(page, canvas)).toBe(first)

  await recordTexUploads(page, canvas)
  await setPageHidden(page, true)
  await pushFrame(page, helicorderSpectroFrame(newest, 1.3))
  await pushFrame(
    page,
    helicorderSpectroFrame(() => false)
  )
  await setPageHidden(page, false)
  await expect.poll(() => canvasHash(page, canvas)).toBe(second)
  // Only the newest line was uploaded again.
  expect(await texUploads(page, canvas)).toEqual([[0, COLS]])
})

test("without a channel the helicorder asks for one until stations arrive", async ({
  page,
}) => {
  await openHeliWindow(page, { nslc: null })
  await expect(page.locator("[data-heli-empty]")).toHaveText("選一個頻道。")
  await expect(page.locator("[data-heli-channel]")).toHaveText("選頻道")
  await page.waitForTimeout(300)
  expect(await heliView(page)).toBeNull()

  // The window falls back to the first vertical channel it is told about.
  await pushStations(page)
  await expect(page.locator("[data-heli-empty]")).toHaveCount(0)
  await expect(page.locator("[data-heli-channel]")).toHaveText("TW.KMNB BHZ")
  await expect
    .poll(() => heliView(page))
    .toMatchObject({
      nslc: "TW.KMNB..BHZ",
    })

  await page.locator("[data-heli-channel]").click()
  await page.locator('[data-heli-channel-item="TW.NACB..BHZ"]').click()
  await expect(page.locator("[data-heli] [data-plot]")).toBeVisible()
  await expect
    .poll(() => heliView(page))
    .toMatchObject({
      nslc: "TW.NACB..BHZ",
    })
})

test("the helicorder filter offers the wave pane's choices", async ({
  page,
}) => {
  // The wave pane's filter lives in the main window.
  await openApp(page, { size: BIG })
  await page.locator("[data-filter-trigger]").click()
  await expect(
    page.locator("[data-filter-menu] [data-filter]").first()
  ).toBeVisible()
  const wave = await page
    .locator("[data-filter-menu] [role=menuitemradio]")
    .allTextContents()
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-filter-menu]")).toHaveCount(0)

  await openHeli(page)
  await page.locator("[data-heli-filter]").click()
  await expect(page.locator("[data-heli-filter-item]").first()).toBeVisible()
  const heli = await page
    .locator("[data-heli-filter-menu] [role=menuitemradio]")
    .allTextContents()
  const names = (items: string[]) =>
    items.map((item) => item.replace("✓", "").trim())
  expect(names(wave).length).toBeGreaterThan(1)
  expect(names(heli)).toEqual(names(wave))
})

for (const item of SIZES) {
  test(`helicorder fits ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await openHeli(page, {
      size: { width: item.width, height: item.height },
      theme: item.theme,
    })
    await expect.poll(() => traceInk(page), { timeout: 15_000 }).toBe("ok")
    await expect(page.getByText(lineLabel(0))).toBeVisible()
    await expect(page.locator("[data-now]")).toBeVisible()
    await pushEvent(
      page,
      event({
        reference: reference({ time: timeAt(40, 0.3) }),
        origin: origin({ time: timeAt(40, 0.32) }),
      })
    )
    const at = await pointAt(page, 40, 0.5)
    await page.mouse.click(at.x, at.y)
    await expect(page.locator("[data-heli-band]")).toHaveCount(1)
    await expect(page.locator("[data-heli-tick]")).toHaveCount(2)
    await assertLayout(page)
    await page.screenshot({ path: `${shots}/${item.width}-${item.theme}.png` })
  })
}
