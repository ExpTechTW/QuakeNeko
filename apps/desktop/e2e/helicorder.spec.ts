import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import {
  clock,
  encodeFrame,
  event,
  heliView,
  mainView,
  openApp,
  origin,
  persisted,
  pushEvent,
  pushFrame,
  pushStations,
  reference,
  secondsOfDay,
  setClock,
  shotsDir,
  SIZES,
  type OpenOptions,
} from "./helpers-event.ts"
import { assertLayout } from "./overlap.ts"

/**
 * 連續記錄圖 (docs/DESIGN.md, "Top pane"): toolbar, click and drag to the wave
 * window, the wave window band, event ticks, keys, wheel, empty state.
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
/** The wave window the tests start with (`?span=120`, live). */
const WAVE_SPAN = 120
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

function helicorderFrame(): Buffer {
  const lines = Array.from(
    { length: LINES },
    (_, index) => START + index * LINE_S
  )
  const samples: number[] = []
  for (let line = 0; line < LINES; line += 1) {
    for (let col = 0; col < COLS; col += 1) {
      if (col >= 8 && col < 16) {
        samples.push(Number.NaN, Number.NaN)
        continue
      }
      const x = col / COLS
      const mid = Math.sin(x * Math.PI * 5 + line * 0.7) * 0.28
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

/** Opens the app with a live 120 s wave window and the helicorder frame drawn. */
async function openHeli(page: Page, options: OpenOptions = {}) {
  await openApp(page, { size: BIG, query: `span=${WAVE_SPAN}`, ...options })
  await expect(page.locator("[data-heli]")).toBeVisible()
  await setClock(page, NOW)
  await pushFrame(page, HELI_FRAME)
  await expect(page.locator("[data-heli]")).not.toHaveAttribute(
    "data-arrived",
    "0"
  )
  await expect(page.locator("[data-heli] [data-plot]")).toBeVisible()
}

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

async function fixedWindow(page: Page): Promise<{ t0: number; t1: number }> {
  const view = await mainView(page)
  if (!view || view.window.kind !== "fixed") {
    throw new Error(`wave window is not fixed: ${JSON.stringify(view?.window)}`)
  }
  return view.window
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

test("the toolbar sends channel, line length, span and filter, and remembers them", async ({
  page,
}) => {
  await openHeli(page)
  await expect
    .poll(() => heliView(page), { timeout: 15_000 })
    .toMatchObject({
      nslc: "TW.KMNB..BHZ",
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
  await expect(page.locator("[data-heli-follow]")).toBeChecked()
  await expect(page.locator("[data-heli-choice=line]")).toHaveText("15 分鐘")
  await expect(page.locator("[data-heli-choice=span]")).toHaveText("12 小時")
  await expect(page.locator("[data-heli-filter]")).toHaveText("不濾波")

  await pushStations(page)
  await page.locator("[data-heli-channel]").click()
  await page.locator('[data-heli-channel-item="TW.NACB..BHN"]').click()
  await expect(page.locator("[data-heli-channel]")).toHaveText("TW.NACB BHN")
  await expect(page.locator("[data-heli-follow]")).not.toBeChecked()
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
      filter: { kind: "bandpass", low_hz: 1, high_hz: 10 },
    })
  // The helicorder filter is its own: the wave pane stays unfiltered.
  expect((await mainView(page))?.filter).toEqual({ kind: "none" })

  expect((await persisted(page)).heli).toEqual({
    nslc: "TW.NACB..BHN",
    follow: false,
    line_s: 1800,
    span_h: 6,
    filter: { kind: "bandpass", low_hz: 1, high_hz: 10 },
  })
  await page.reload()
  await expect(page.locator("[data-heli-channel]")).toHaveText("TW.NACB BHN")
  await expect
    .poll(() => heliView(page), { timeout: 15_000 })
    .toMatchObject({
      nslc: "TW.NACB..BHN",
      line_s: 1800,
      lines: 12,
      end: null,
      filter: { kind: "bandpass", low_hz: 1, high_hz: 10 },
    })
})

test("following the selection shows the first selected wave row", async ({
  page,
}) => {
  await openHeli(page)
  await expect
    .poll(() => heliView(page))
    .toMatchObject({
      nslc: "TW.KMNB..BHZ",
    })
  await page.locator('[data-row="TW.NACB..BHZ"]').click()
  await expect
    .poll(() => heliView(page))
    .toMatchObject({
      nslc: "TW.NACB..BHZ",
    })
  await expect(page.locator("[data-heli-channel]")).toHaveText("TW.NACB BHZ")
  await page.locator('[data-row="TW.YULB..BHZ"]').click()
  await expect
    .poll(() => heliView(page))
    .toMatchObject({
      nslc: "TW.YULB..BHZ",
    })

  // Turning follow off keeps the followed channel and stops following.
  await page.locator("[data-heli-follow]").uncheck()
  await page.locator('[data-row="TW.SSLB..BHZ"]').click()
  await page.waitForTimeout(300)
  expect((await heliView(page))?.nslc).toBe("TW.YULB..BHZ")
  await expect(page.locator("[data-heli-channel]")).toHaveText("TW.YULB BHZ")

  await page.locator("[data-heli-follow]").check()
  await expect
    .poll(() => heliView(page))
    .toMatchObject({
      nslc: "TW.SSLB..BHZ",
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

  // Keys go to the helicorder once the pointer is over it.
  const at = await pointAt(page, 10, 0.5)
  await page.mouse.move(at.x, at.y)
  await expect(page.locator("[data-pane=top]")).toHaveAttribute(
    "data-active",
    "true"
  )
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
  // The helicorder's keys did not move the wave pane.
  expect((await mainView(page))?.window).toEqual({
    kind: "live",
    span_s: WAVE_SPAN,
  })

  // Over the wave pane, ← pans the waves and leaves the helicorder alone.
  const wave = await page.locator("[data-pane=wave] [data-plot]").boundingBox()
  if (!wave) {
    throw new Error("missing wave plot")
  }
  await page.mouse.move(wave.x + wave.width / 2, wave.y + wave.height / 2)
  await expect(page.locator("[data-pane=wave]")).toHaveAttribute(
    "data-active",
    "true"
  )
  await page.keyboard.press("ArrowLeft")
  await expect
    .poll(async () => (await mainView(page))?.window.kind)
    .toBe("fixed")
  expect((await heliView(page))?.end).toBeNull()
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

test("a click opens a fixed wave window with the time at 25%, keeps the top pane, and is undone by back", async ({
  page,
}) => {
  await openHeli(page)
  const tolerance = (await pixelSeconds(page)) * 2
  const t = timeAt(20, 0.4)
  const at = await pointAt(page, 20, 0.4)
  await page.mouse.click(at.x, at.y)
  await expect
    .poll(async () => (await mainView(page))?.window.kind)
    .toBe("fixed")
  const window = await fixedWindow(page)
  expect(window.t1 - window.t0).toBeCloseTo(WAVE_SPAN, 6)
  expect(Math.abs(window.t0 + 0.25 * WAVE_SPAN - t)).toBeLessThan(tolerance)

  await expect(page.locator("[data-heli]")).toBeVisible()
  await expect(page.locator("[data-top-tab=helicorder]")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await expect(page.locator("[data-go-live]")).toBeVisible()
  await expect(page.locator("[data-live]")).toHaveCount(0)

  // The wave window is drawn back as one band on line 20.
  await expect.poll(() => bands(page)).toHaveLength(1)
  const [band] = await bands(page)
  expect(band?.line).toBe(20)
  const startPct = ((window.t0 - timeAt(20, 0)) / LINE_S) * 100
  expect(Math.abs((band?.left ?? 0) - startPct)).toBeLessThan(0.05)
  expect(
    Math.abs((band?.width ?? 0) - (WAVE_SPAN / LINE_S) * 100)
  ).toBeLessThan(0.05)

  // The click went on the history: back returns to the live window.
  await page.locator("[data-history-back]").click()
  await expect
    .poll(async () => (await mainView(page))?.window)
    .toEqual({ kind: "live", span_s: WAVE_SPAN })
})

test("a drag along the lines moves the wave window continuously without adding history", async ({
  page,
}) => {
  await openHeli(page)
  const tolerance = (await pixelSeconds(page)) * 2
  const from = await pointAt(page, 20, 0.2)
  const mid = await pointAt(page, 20, 0.4)
  const to = await pointAt(page, 21, 0.7)
  await page.mouse.move(from.x, from.y)
  await page.mouse.down()
  await expect
    .poll(async () => (await mainView(page))?.window.kind)
    .toBe("fixed")
  await page.mouse.move(mid.x, mid.y, { steps: 8 })
  // Still dragging: the window already follows the pointer.
  await expect
    .poll(async () => {
      const window = await fixedWindow(page)
      return Math.abs(window.t0 + 0.25 * WAVE_SPAN - timeAt(20, 0.4))
    })
    .toBeLessThan(tolerance)
  await page.mouse.move(to.x, to.y, { steps: 8 })
  await page.mouse.up()
  await expect
    .poll(async () => {
      const window = await fixedWindow(page)
      return Math.abs(window.t0 + 0.25 * WAVE_SPAN - timeAt(21, 0.7))
    })
    .toBeLessThan(tolerance)
  const window = await fixedWindow(page)
  expect(window.t1 - window.t0).toBeCloseTo(WAVE_SPAN, 6)
  await expect
    .poll(async () => (await bands(page)).map((b) => b.line))
    .toEqual([21])

  // Only the press went on the history.
  await page.locator("[data-history-back]").click()
  await expect
    .poll(async () => (await mainView(page))?.window)
    .toEqual({ kind: "live", span_s: WAVE_SPAN })
  await expect(page.locator("[data-history-back]")).toBeDisabled()
})

test("the wave window band follows a live window and crosses line breaks", async ({
  page,
}) => {
  await openHeli(page)
  // Live: the last 120 s before now, on the now line.
  await expect
    .poll(async () => (await bands(page)).map((b) => b.line))
    .toEqual([NOW_LINE])
  const [live] = await bands(page)
  const liveStart = ((NOW_OFFSET - WAVE_SPAN) / LINE_S) * 100
  expect(live?.left ?? 0).toBeGreaterThan(liveStart - 0.5)
  expect(live?.left ?? 0).toBeLessThan(liveStart + 3)
  expect(
    Math.abs((live?.width ?? 0) - (WAVE_SPAN / LINE_S) * 100)
  ).toBeLessThan(0.05)

  // A window that starts near the end of line 10 is drawn on 10 and 11.
  const at = await pointAt(page, 10, 0.97)
  await page.mouse.click(at.x, at.y)
  await expect
    .poll(async () => (await mainView(page))?.window.kind)
    .toBe("fixed")
  await expect
    .poll(async () => (await bands(page)).map((b) => b.line))
    .toEqual([10, 11])
  const window = await fixedWindow(page)
  const [head, tail] = await bands(page)
  const headStart = ((window.t0 - timeAt(10, 0)) / LINE_S) * 100
  expect(Math.abs((head?.left ?? 0) - headStart)).toBeLessThan(0.05)
  expect(Math.abs((head?.left ?? 0) + (head?.width ?? 0) - 100)).toBeLessThan(
    0.05
  )
  expect(tail?.left ?? -1).toBeCloseTo(0, 6)
  const tailEnd = ((window.t1 - timeAt(11, 0)) / LINE_S) * 100
  expect(Math.abs((tail?.width ?? 0) - tailEnd)).toBeLessThan(0.05)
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
  const tolerance = (await pixelSeconds(page)) * 2
  const at = await pointAt(page, 5, 0.5)
  await page.mouse.move(at.x, at.y)
  const readout = page.locator("[data-readout=status]")
  await expect(readout).toBeVisible()
  const text = (await readout.textContent()) ?? ""
  const expected = secondsOfDay(clock(timeAt(5, 0.5)))
  expect(Math.abs(secondsOfDay(text) - expected), text).toBeLessThan(tolerance)

  const heliBefore = await heliView(page)
  const waveBefore = await mainView(page)
  await page.mouse.wheel(0, 400)
  await page.mouse.wheel(0, -400)
  await page.mouse.wheel(400, 0)
  await page.keyboard.down("Control")
  await page.mouse.wheel(0, 400)
  await page.keyboard.up("Control")
  await page.waitForTimeout(400)
  expect(await heliView(page)).toEqual(heliBefore)
  expect(await mainView(page)).toEqual(waveBefore)
  await expect(page.locator("[data-heli-now]")).toHaveCount(0)
})

test("without a channel the helicorder asks for one", async ({ page }) => {
  await openApp(page, { size: BIG, query: "rows=0" })
  await expect(page.locator("[data-heli-empty]")).toHaveText("選一個頻道。")
  await expect(page.locator("[data-heli-channel]")).toHaveText("選頻道")
  await page.waitForTimeout(300)
  expect(await heliView(page)).toBeNull()

  await pushStations(page)
  await page.locator("[data-heli-channel]").click()
  await page.locator('[data-heli-channel-item="TW.NACB..BHZ"]').click()
  await expect(page.locator("[data-heli-empty]")).toHaveCount(0)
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
  await openHeli(page)
  await page.locator("[data-filter-trigger]").click()
  await expect(
    page.locator("[data-filter-menu] [data-filter]").first()
  ).toBeVisible()
  const wave = await page
    .locator("[data-filter-menu] [role=menuitemradio]")
    .allTextContents()
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-filter-menu]")).toHaveCount(0)
  await page.locator("[data-heli-filter]").click()
  await expect(page.locator("[data-heli-filter-item]").first()).toBeVisible()
  const heli = await page
    .locator("[data-heli-filter-menu] [role=menuitemradio]")
    .allTextContents()
  const names = (items: string[]) =>
    items.map((item) => item.replace("✓", "").trim())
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
