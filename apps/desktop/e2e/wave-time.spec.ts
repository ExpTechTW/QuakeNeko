import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, test, type Page } from "@playwright/test"

import type { TimeWindow } from "../src/engine/client.ts"
import { decodeFrame } from "../src/engine/frame.ts"
import {
  BHZ,
  buildFrame,
  canvasHash,
  drag,
  fixedWindow,
  openWave,
  PLOT,
  plotBox,
  pushClock,
  pushFrame,
  rowMidY,
  selectedRows,
  shownWindow,
  timeAt,
  type FrameRow,
  viewportSpec,
} from "./helpers-wave.ts"

// docs/DESIGN.md, "Wave pane": the time group of the toolbar, live, history,
// box zoom, drag pan and the wheel. A window never ends past now once released.

const here = dirname(fileURLToPath(import.meta.url))
// The harness loads this recording and starts the engine clock at its `now`.
const recorded = decodeFrame(
  readFileSync(resolve(here, "fixtures/live-120s.bin"))
)
const NOW = recorded.now
// The clock keeps running while a test does; no test here takes a minute.
const SLACK = 60
// The live window opens on 10 minutes (DEFAULT_LIVE_SPAN_S); ◀ ▶ pan by 20%.
const LIVE = 600
const STEP = LIVE / 5

/** Waits until the engine is asked for a different window, and returns it. */
async function nextWindow(page: Page, previous: TimeWindow | undefined) {
  await expect
    .poll(async () => JSON.stringify(await shownWindow(page)))
    .not.toBe(JSON.stringify(previous))
  const shown = await shownWindow(page)
  if (!shown) {
    throw new Error("no window")
  }
  return shown
}

async function waitFixed(page: Page) {
  await expect.poll(async () => (await shownWindow(page))?.kind).toBe("fixed")
  return fixedWindow(page)
}

async function waitLive(page: Page, span: number) {
  await expect
    .poll(async () => {
      const shown = await shownWindow(page)
      return shown?.kind === "live" ? shown.span_s : null
    })
    .toBeCloseTo(span, 6)
}

/** Synthetic rows over `[0, span]`, drawn by a harness started on that fixed window. */
async function openFixed(page: Page, span: number) {
  await openWave(page, { query: `&fixed&span=${span}` })
  await pushFrame(page, buildFrame({ t0: 0, t1: span, rows: BHZ }))
  await expect
    .poll(async () => shownWindow(page))
    .toEqual({
      kind: "fixed",
      t0: 0,
      t1: span,
    })
}

test("◀ and ▶ pan by 20%, ▶ waits while live, and a pan stops at now", async ({
  page,
}) => {
  await openWave(page)
  await expect(page.locator("[data-live]")).toHaveText("Live")
  await expect(page.locator("[data-go-live]")).toHaveCount(0)
  const back = page.locator("[data-pan=back]")
  const forward = page.locator("[data-pan=forward]")
  await expect(back).toHaveAttribute("title", "Earlier by 20% (←)")
  await expect(forward).toBeDisabled()
  await expect(forward.locator("xpath=..")).toHaveAttribute(
    "title",
    "Live already shows now"
  )

  await back.click()
  const a = await waitFixed(page)
  expect(a.t1 - a.t0).toBeCloseTo(LIVE, 6)
  expect(a.t1 - (NOW - STEP)).toBeGreaterThanOrEqual(0)
  expect(a.t1 - (NOW - STEP)).toBeLessThan(SLACK)
  await expect(page.locator("[data-live]")).toHaveCount(0)
  await expect(page.locator("[data-go-live]")).toHaveText("Back to live")
  await expect(forward).toBeEnabled()

  await back.click()
  const b = (await nextWindow(page, a)) as typeof a
  expect(b.t0 - a.t0).toBeCloseTo(-STEP, 6)
  expect(b.t1 - a.t1).toBeCloseTo(-STEP, 6)

  await forward.click()
  const c = (await nextWindow(page, b)) as typeof a
  expect(c.t0).toBeCloseTo(a.t0, 6)
  await forward.click()
  const d = (await nextWindow(page, c)) as typeof a
  expect(d.t1 - c.t1).toBeCloseTo(STEP, 6)

  // d ends where now was a moment ago: one more step would end in the future.
  await forward.click()
  const e = (await nextWindow(page, d)) as typeof a
  expect(e.kind).toBe("fixed")
  expect(e.t1 - e.t0).toBeCloseTo(LIVE, 6)
  expect(e.t1 - d.t1).toBeGreaterThan(0)
  expect(e.t1 - d.t1).toBeLessThan(30)

  await page.mouse.move(10, 10)
  await page.locator(PLOT).hover()
  await page.keyboard.press("ArrowLeft")
  const f = (await nextWindow(page, e)) as typeof a
  expect(f.t0 - e.t0).toBeCloseTo(-STEP, 6)
  await page.keyboard.press("ArrowRight")
  const g = (await nextWindow(page, f)) as typeof a
  expect(g.t0).toBeCloseTo(e.t0, 6)
})

test("the span menu lists the presets; − and + step by two", async ({
  page,
}) => {
  await openWave(page)
  const span = page.locator("[data-span]")
  await expect(span).toHaveText("10 min")
  await expect(span).toHaveAttribute("title", "Time span")
  await span.click()
  await expect(
    page.locator("[data-span-menu] [data-span-preset] .font-mono")
  ).toHaveText([
    "10 s",
    "30 s",
    "1 min",
    "2 min",
    "5 min",
    "10 min",
    "30 min",
    "1 h",
    "2 h",
    "6 h",
  ])
  await expect(page.locator("[data-span-preset='600']")).toHaveAttribute(
    "aria-checked",
    "true"
  )
  await expect(page.locator("[data-span-preset='60']")).toHaveAttribute(
    "aria-checked",
    "false"
  )
  await page.locator("[data-span-preset='60']").click()
  await expect(page.locator("[data-span-menu]")).toHaveCount(0)
  await expect(span).toHaveText("1 min")
  await waitLive(page, 60)

  const zoomIn = page.locator("[data-zoom=in]")
  const zoomOut = page.locator("[data-zoom=out]")
  await expect(zoomIn).toHaveAttribute("title", "Half the time span (=)")
  await expect(zoomOut).toHaveAttribute("title", "Twice the time span (-)")
  await zoomIn.click()
  await expect(span).toHaveText("30 s")
  await waitLive(page, 30)
  await zoomOut.click()
  await zoomOut.click()
  await expect(span).toHaveText("2 min")
  await waitLive(page, 120)
  await page.keyboard.press("=")
  await expect(span).toHaveText("1 min")
  await page.keyboard.press("-")
  await page.keyboard.press("-")
  await page.keyboard.press("-")
  await expect(span).toHaveText("8 min")
  await waitLive(page, 480)
  // 8 min is not a preset: nothing in the menu is checked.
  await span.click()
  await expect(page.locator("[data-span-preset='480']")).toHaveCount(0)
  await expect(page.locator("[data-span-menu] [data-span-preset]")).toHaveCount(
    10
  )
  await expect(
    page.locator("[data-span-menu] [data-span-preset][aria-checked='true']")
  ).toHaveCount(0)
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-span-menu]")).toHaveCount(0)

  // On a fixed window the span changes around the centre.
  await page.keyboard.press("ArrowLeft")
  await page.keyboard.press("ArrowLeft")
  await page.keyboard.press("ArrowLeft")
  await page.keyboard.press("ArrowLeft")
  await page.keyboard.press("ArrowLeft")
  const fixed = await waitFixed(page)
  expect(fixed.t1 - fixed.t0).toBeCloseTo(480, 6)
  const centre = (fixed.t0 + fixed.t1) / 2
  await span.click()
  await page.locator("[data-span-preset='600']").click()
  const wider = (await nextWindow(page, fixed)) as typeof fixed
  expect(wider.t1 - wider.t0).toBeCloseTo(600, 6)
  expect((wider.t0 + wider.t1) / 2).toBeCloseTo(centre, 6)
  await zoomIn.click()
  const narrow = (await nextWindow(page, wider)) as typeof fixed
  expect(narrow.t1 - narrow.t0).toBeCloseTo(300, 6)
  expect((narrow.t0 + narrow.t1) / 2).toBeCloseTo(centre, 6)

  // Twice 1200 s around a centre 20 min back would end in the future.
  await zoomOut.click()
  await zoomOut.click()
  await zoomOut.click()
  await expect(span).toHaveText("40 min")
  await expect
    .poll(async () => {
      const shown = await fixedWindow(page)
      return shown.t1 - shown.t0
    })
    .toBeCloseTo(2400, 6)
  const clamped = await fixedWindow(page)
  expect(clamped.t1).toBeLessThan(centre + 1200 - 60)
  expect(clamped.t1).toBeLessThan(NOW + SLACK)
})

test("⟲ and Backspace step back through the window history", async ({
  page,
}) => {
  await openWave(page)
  const history = page.locator("[data-history-back]")
  await expect(history).toBeDisabled()
  await expect(history.locator("xpath=..")).toHaveAttribute(
    "title",
    "No previous window"
  )
  await page.locator("[data-span]").click()
  await page.locator("[data-span-preset='60']").click()
  await waitLive(page, 60)
  await expect(history).toBeEnabled()
  await expect(history).toHaveAttribute("title", "Previous window (Backspace)")
  await page.locator("[data-pan=back]").click()
  const first = await waitFixed(page)
  await page.locator("[data-pan=back]").click()
  const second = (await nextWindow(page, first)) as typeof first
  expect(second.t0 - first.t0).toBeCloseTo(-12, 6)

  await page.keyboard.press("Backspace")
  expect(await nextWindow(page, second)).toEqual(first)
  await history.click()
  await waitLive(page, 60)
  await expect(page.locator("[data-live]")).toBeVisible()
  await page.keyboard.press("Backspace")
  await waitLive(page, LIVE)
  await expect(history).toBeDisabled()
  // Nothing left: another Backspace changes nothing.
  await page.keyboard.press("Backspace")
  await page.waitForTimeout(200)
  expect(await shownWindow(page)).toEqual({ kind: "live", span_s: LIVE })
})

test("回到即時 and End follow now again; Backspace returns to the fixed window", async ({
  page,
}) => {
  await openWave(page, { locale: "zh-TW" })
  await expect(page.locator("[data-live]")).toHaveText("即時")
  await expect(page.locator("[data-live]")).toHaveAttribute(
    "title",
    "跟隨現在時間"
  )
  const led = page.locator("[data-live] > span").first()
  await expect(led).toHaveCSS("background-color", "rgb(62, 207, 126)")
  await page.locator("[data-pan=back]").click()
  const fixed = await waitFixed(page)
  const goLive = page.locator("[data-go-live]")
  await expect(goLive).toHaveText("回到即時")
  await expect(goLive).toHaveAttribute("title", "回到即時（End）")
  await goLive.click()
  await waitLive(page, LIVE)
  await expect(page.locator("[data-live]")).toHaveText("即時")
  await page.keyboard.press("Backspace")
  expect(await waitFixed(page)).toEqual(fixed)

  await page.locator(PLOT).hover()
  await page.keyboard.press("End")
  await waitLive(page, LIVE)
  await page.keyboard.press("Backspace")
  expect(await waitFixed(page)).toEqual(fixed)
})

test("the history keeps the last 50 windows", async ({ page }) => {
  await openWave(page)
  await page.locator(PLOT).hover()
  await page.keyboard.press("ArrowLeft")
  const first = await waitFixed(page)
  for (let i = 1; i < 55; i += 1) {
    await page.keyboard.press("ArrowLeft")
  }
  await expect
    .poll(async () => (await fixedWindow(page)).t0 - first.t0)
    .toBeCloseTo(-54 * STEP, 4)
  for (let i = 0; i < 50; i += 1) {
    await page.keyboard.press("Backspace")
  }
  await expect(page.locator("[data-history-back]")).toBeDisabled()
  await expect
    .poll(async () => (await fixedWindow(page)).t0 - first.t0)
    .toBeCloseTo(-4 * STEP, 4)
})

test("a left drag box-zooms to the band, either direction", async ({
  page,
}) => {
  await openFixed(page, 120)
  const plot = await plotBox(page)
  const y = await rowMidY(page, 2)
  const x0 = plot.x + plot.width * 0.2
  const x1 = plot.x + plot.width * 0.6
  await page.mouse.move(x0, y)
  await page.mouse.down()
  await page.mouse.move(x1, y, { steps: 6 })
  const band = page.locator("[data-box]")
  await expect(band).toBeVisible()
  const shown = await band.boundingBox()
  if (!shown) {
    throw new Error("missing band")
  }
  expect(Math.abs(shown.x - x0)).toBeLessThanOrEqual(2)
  expect(Math.abs(shown.x + shown.width - x1)).toBeLessThanOrEqual(2)
  expect(Math.abs(shown.height - plot.height)).toBeLessThanOrEqual(2)
  await page.mouse.up()
  await expect(band).toHaveCount(0)

  const slop = 120 / plot.width
  const start = { kind: "fixed" as const, t0: 0, t1: 120 }
  const zoomed = (await nextWindow(page, start)) as typeof start
  expect(Math.abs(zoomed.t0 - timeAt(plot, start, x0))).toBeLessThanOrEqual(
    slop
  )
  expect(Math.abs(zoomed.t1 - timeAt(plot, start, x1))).toBeLessThanOrEqual(
    slop
  )
  await expect(page.locator("[data-history-back]")).toBeEnabled()
  // A drag is not a click: no row was selected.
  expect(await selectedRows(page)).toEqual([])

  const right = plot.x + plot.width * 0.8
  const left = plot.x + plot.width * 0.35
  await drag(page, { x: right, y }, { x: left, y })
  const again = (await nextWindow(page, zoomed)) as typeof zoomed
  const slop2 = (zoomed.t1 - zoomed.t0) / plot.width
  expect(Math.abs(again.t0 - timeAt(plot, zoomed, left))).toBeLessThanOrEqual(
    slop2
  )
  expect(Math.abs(again.t1 - timeAt(plot, zoomed, right))).toBeLessThanOrEqual(
    slop2
  )
  await page.keyboard.press("Backspace")
  expect(await nextWindow(page, again)).toEqual(zoomed)
})

test("a box under 4 px or 0.5 s, or one cancelled with Esc, does not zoom", async ({
  page,
}) => {
  await openFixed(page, 300)
  let plot = await plotBox(page)
  const y = await rowMidY(page, 3)
  const x = plot.x + plot.width * 0.4
  const start = await fixedWindow(page)

  // 3 px is more than 0.5 s here, but no box.
  expect(3 * (300 / plot.width)).toBeGreaterThan(0.5)
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + 3, y)
  await expect(page.locator("[data-box]")).toHaveCount(0)
  await page.mouse.up()
  await page.waitForTimeout(200)
  expect(await shownWindow(page)).toEqual(start)

  // Zoom in until a few pixels are less than half a second.
  await page.locator("[data-zoom=in]").click()
  await page.locator("[data-zoom=in]").click()
  await page.locator("[data-zoom=in]").click()
  await expect(page.locator("[data-span]")).toHaveText("37.5 s")
  await expect
    .poll(async () => {
      const shown = await fixedWindow(page)
      return shown.t1 - shown.t0
    })
    .toBeCloseTo(37.5, 6)
  const narrow = await fixedWindow(page)
  plot = await plotBox(page)
  const spp = (narrow.t1 - narrow.t0) / plot.width
  const px = Math.floor(0.45 / spp)
  expect(px).toBeGreaterThanOrEqual(4)
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + px, y, { steps: 3 })
  await expect(page.locator("[data-box]")).toBeVisible()
  await page.mouse.up()
  await expect(page.locator("[data-box]")).toHaveCount(0)
  await page.waitForTimeout(200)
  expect(await shownWindow(page)).toEqual(narrow)

  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + plot.width * 0.3, y, { steps: 4 })
  await expect(page.locator("[data-box]")).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-box]")).toHaveCount(0)
  await page.mouse.up()
  await page.waitForTimeout(200)
  expect(await shownWindow(page)).toEqual(narrow)

  // Long enough in time and in pixels: it zooms.
  const enough = Math.ceil(0.6 / spp) + 1
  await drag(page, { x, y }, { x: x + enough, y }, { steps: 3 })
  const zoomed = (await nextWindow(page, narrow)) as typeof narrow
  expect(zoomed.t1 - zoomed.t0).toBeGreaterThanOrEqual(0.5)
})

test("a box zoom over the live edge never ends in the future", async ({
  page,
}) => {
  await openWave(page)
  // The live window is drawn from the frame; let the clock lag it by two
  // minutes so the last part of the plot lies past now.
  await pushClock(page, NOW - 120)
  const plot = await plotBox(page)
  const y = await rowMidY(page, 1)
  await drag(
    page,
    { x: plot.x + plot.width * 0.5, y },
    { x: plot.x + plot.width - 1, y }
  )
  const zoomed = await waitFixed(page)
  expect(zoomed.t1).toBeLessThan(NOW - 120 + SLACK)
  expect(zoomed.t1 - zoomed.t0).toBeGreaterThan(
    LIVE / 2 - (LIVE / plot.width) * 3
  )
  expect(zoomed.t1 - zoomed.t0).toBeLessThan(LIVE / 2 + (LIVE / plot.width) * 3)
})

test("⌥-drag pans freely and is clamped to now on release", async ({
  page,
}) => {
  await openWave(page)
  await page.locator("[data-pan=back]").click()
  const start = await waitFixed(page)
  const plot = await plotBox(page)
  const y = await rowMidY(page, 4)
  const from = Math.round(plot.x + plot.width * 0.8)
  const to = Math.round(plot.x + plot.width * 0.2)
  const shift = ((from - to) / plot.width) * LIVE

  await page.keyboard.down("Alt")
  await page.mouse.move(from, y)
  await page.mouse.down()
  await page.mouse.move(to, y, { steps: 8 })
  await expect(page.locator(PLOT)).toHaveAttribute("data-pointer", "pan")
  await expect(page.locator("[data-box]")).toHaveCount(0)
  // While dragging the window may end past now.
  await expect
    .poll(async () => (await fixedWindow(page)).t1 - start.t1)
    .toBeCloseTo(shift, 1)
  expect((await fixedWindow(page)).t1).toBeGreaterThan(NOW + 60)
  await page.mouse.up()
  await page.keyboard.up("Alt")
  await expect
    .poll(async () => (await fixedWindow(page)).t1 - start.t1)
    .toBeLessThan(STEP + 30)
  const released = await fixedWindow(page)
  expect(released.t1 - start.t1).toBeGreaterThanOrEqual(STEP)
  expect(released.t1 - released.t0).toBeCloseTo(LIVE, 6)
  expect(await selectedRows(page)).toEqual([])
})

test("Esc while ⌥ is still held cancels an ⌥-drag pan", async ({ page }) => {
  await openWave(page)
  await page.locator("[data-pan=back]").click()
  const start = await waitFixed(page)
  const plot = await plotBox(page)
  const y = await rowMidY(page, 4)
  await page.keyboard.down("Alt")
  await page.mouse.move(plot.x + plot.width * 0.3, y)
  await page.mouse.down()
  await page.mouse.move(plot.x + plot.width * 0.6, y, { steps: 5 })
  await expect
    .poll(async () => (await fixedWindow(page)).t0)
    .toBeLessThan(start.t0 - 60)
  await page.keyboard.press("Escape")
  await page.mouse.up()
  await page.keyboard.up("Alt")
  await expect.poll(async () => shownWindow(page)).toEqual(start)
})

test("a middle-button drag pans, and Esc during the drag undoes it", async ({
  page,
}) => {
  await openFixed(page, 120)
  const plot = await plotBox(page)
  const y = await rowMidY(page, 0)
  const from = Math.round(plot.x + plot.width * 0.3)
  const to = Math.round(plot.x + plot.width * 0.6)
  const start = { kind: "fixed" as const, t0: 0, t1: 120 }
  await drag(page, { x: from, y }, { x: to, y }, { button: "middle" })
  const moved = (await nextWindow(page, start)) as typeof start
  expect(moved.t0).toBeCloseTo(-((to - from) / plot.width) * 120, 1)
  expect(moved.t1 - moved.t0).toBeCloseTo(120, 6)
  await expect(page.locator("[data-box]")).toHaveCount(0)
  expect(await selectedRows(page)).toEqual([])

  await page.mouse.move(from, y)
  await page.mouse.down({ button: "middle" })
  await page.mouse.move(to, y, { steps: 5 })
  await expect(page.locator(PLOT)).toHaveAttribute("data-pointer", "pan")
  await expect
    .poll(async () => (await fixedWindow(page)).t0)
    .toBeLessThan(moved.t0 - 20)
  await page.keyboard.press("Escape")
  await page.mouse.up({ button: "middle" })
  await expect.poll(async () => shownWindow(page)).toEqual(moved)
})

test("a live window only pans into the past", async ({ page }) => {
  await openWave(page)
  const plot = await plotBox(page)
  const y = await rowMidY(page, 1)
  const left = plot.x + plot.width * 0.2
  const right = plot.x + plot.width * 0.8
  await drag(page, { x: right, y }, { x: left, y }, { hold: "Alt" })
  await page.waitForTimeout(200)
  expect(await shownWindow(page)).toEqual({ kind: "live", span_s: LIVE })
  await expect(page.locator("[data-live]")).toBeVisible()

  await drag(page, { x: left, y }, { x: right, y }, { hold: "Alt" })
  const fixed = await waitFixed(page)
  expect(fixed.t1).toBeLessThan(NOW + SLACK - 150)
  await expect(page.locator("[data-go-live]")).toBeVisible()
})

test("a horizontal wheel pans; a vertical wheel never zooms", async ({
  page,
}) => {
  await openFixed(page, 300)
  const plot = await plotBox(page)
  await page.mouse.move(plot.x + plot.width / 2, await rowMidY(page, 3))
  const start = await fixedWindow(page)

  await page.mouse.wheel(0, -600)
  await page.mouse.wheel(0, 600)
  await page.waitForTimeout(500)
  expect(await shownWindow(page)).toEqual(start)
  expect(
    await page.locator("[data-wave-rows]").evaluate((el) => el.scrollTop)
  ).toBe(0)

  await page.mouse.wheel(120, 0)
  const later = (await nextWindow(page, start)) as typeof start
  expect(later.t0).toBeGreaterThan(start.t0)
  expect(later.t1 - later.t0).toBeCloseTo(300, 6)
  await page.waitForTimeout(500)

  // One burst of wheel events is one history entry.
  await page.mouse.wheel(-80, 0)
  await page.mouse.wheel(-80, 0)
  await page.mouse.wheel(-80, 0)
  await expect
    .poll(async () => (await fixedWindow(page)).t0)
    .toBeLessThan(later.t0)
  await page.waitForTimeout(200)
  const earlier = await fixedWindow(page)
  expect(earlier.t1 - earlier.t0).toBeCloseTo(300, 6)
  await page.keyboard.press("Backspace")
  expect(await nextWindow(page, earlier)).toEqual(later)
})

test("a live window ignores a wheel toward the future", async ({ page }) => {
  await openWave(page)
  const plot = await plotBox(page)
  await page.mouse.move(plot.x + plot.width / 2, await rowMidY(page, 2))
  await page.mouse.wheel(150, 0)
  await page.waitForTimeout(500)
  expect(await shownWindow(page)).toEqual({ kind: "live", span_s: LIVE })
  await page.mouse.wheel(-150, 0)
  const fixed = await waitFixed(page)
  expect(fixed.t1 - fixed.t0).toBeCloseTo(LIVE, 6)
  expect(fixed.t1).toBeLessThan(NOW + SLACK)
})

// The main window has no top pane any more (the helicorder has its own
// window), so eight rows overflow only on a window just above the compact
// threshold (COMPACT_MIN_HEIGHT, 440 px).
test("rows keep 48 px and scroll with the vertical wheel when they overflow", async ({
  page,
}) => {
  await openWave(page, { height: 460 })
  const rows = page.locator("[data-wave-rows]")
  await expect(rows).toHaveAttribute("data-scroll", "true")
  const heights = await page
    .locator("[data-row]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getBoundingClientRect().height)
    )
  expect(heights).toHaveLength(8)
  for (const height of heights) {
    expect(height).toBeCloseTo(48, 0)
  }
  await expect
    .poll(async () => shownWindow(page))
    .toEqual({
      kind: "live",
      span_s: LIVE,
    })
  const firstTop = await rowMidY(page, 0)
  const plot = await plotBox(page)
  await page.mouse.move(plot.x + plot.width / 2, firstTop + 10)
  await page.mouse.wheel(0, 120)
  await expect
    .poll(async () => rows.evaluate((el) => el.scrollTop))
    .toBeGreaterThan(0)
  const scrolled = await rows.evaluate((el) => el.scrollTop)
  expect(firstTop - (await rowMidY(page, 0))).toBeCloseTo(scrolled, 0)
  await page.waitForTimeout(300)
  expect(await shownWindow(page)).toEqual({ kind: "live", span_s: LIVE })
})

test("rows that fit share the height and the vertical wheel does nothing", async ({
  page,
}) => {
  await openWave(page, { height: 900 })
  const rows = page.locator("[data-wave-rows]")
  await expect(rows).toHaveAttribute("data-scroll", "false")
  const pane = await rows.evaluate((el) => el.clientHeight)
  const heights = await page
    .locator("[data-row]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getBoundingClientRect().height)
    )
  for (const height of heights) {
    expect(height).toBeGreaterThanOrEqual(48)
    expect(height).toBeCloseTo(pane / 8, 0)
  }
  const plot = await plotBox(page)
  await page.mouse.move(plot.x + plot.width / 2, await rowMidY(page, 4))
  await page.mouse.wheel(0, 200)
  await page.waitForTimeout(300)
  expect(await rows.evaluate((el) => el.scrollTop)).toBe(0)
  expect(await shownWindow(page)).toEqual({ kind: "live", span_s: LIVE })
})

// ---------------------------------------------------------------- time axis

/** Boxes of the time-axis labels, left to right. */
async function tickLabelBoxes(page: Page) {
  const boxes = await page
    .locator("[data-pane=wave] [data-tick]")
    .evaluateAll((nodes) =>
      nodes.map((node) => {
        const rect = node.getBoundingClientRect()
        return {
          text: node.textContent ?? "",
          left: rect.left,
          right: rect.right,
        }
      })
    )
  return boxes.sort((a, b) => a.left - b.left)
}

/** Labels keep a visible gap and stay inside the plot's width. */
async function expectTickLabelsApart(page: Page, context: string) {
  const plot = await plotBox(page)
  const boxes = await tickLabelBoxes(page)
  expect(boxes.length, context).toBeGreaterThanOrEqual(2)
  for (let i = 1; i < boxes.length; i += 1) {
    const before = boxes[i - 1]
    const after = boxes[i]
    if (!before || !after) {
      continue
    }
    expect(
      after.left - before.right,
      `${context}: ${before.text} | ${after.text}`
    ).toBeGreaterThanOrEqual(4)
  }
  for (const box of boxes) {
    expect(box.left, `${context}: ${box.text}`).toBeGreaterThanOrEqual(
      plot.x - 1
    )
    expect(box.right, `${context}: ${box.text}`).toBeLessThanOrEqual(
      plot.x + plot.width + 1
    )
  }
}

function pad(value: number, width = 2): string {
  return String(value).padStart(width, "0")
}

/**
 * Labelled ticks far denser than the engine ever spaces them (a frame from a
 * narrower viewport, or one still in flight after a span change): one every
 * `span / 240`, in the engine's label formats.
 */
function denseTicks(t0: number, span: number) {
  const step = span / 240
  return Array.from({ length: 241 }, (_, k) => {
    const t = t0 + k * step
    const sod = ((t % 86400) + 86400) % 86400
    const clock = `${pad(Math.floor(sod / 3600))}:${pad(Math.floor((sod % 3600) / 60))}`
    const seconds = sod % 60
    // The wave pane's axis is always to the second (`HH:MM:SS`), and to the
    // tenth below a 1 s step.
    const label =
      step >= 1
        ? `${clock}:${pad(Math.floor(seconds))}`
        : `${clock}:${seconds.toFixed(1).padStart(4, "0")}`
    return { t, major: true, label }
  })
}

test("the recorded frame's time labels keep apart at 1280 px with a 5-minute window", async ({
  page,
}) => {
  // The harness draws a 120 s recording whose labels come every 5 s into the
  // live 5-minute window: far more labels than fit.
  await openWave(page, { width: 1280, query: "&span=300" })
  await expect(
    page.locator("[data-pane=wave] [data-tick]").first()
  ).toBeVisible()
  await expectTickLabelsApart(page, "live 300 s")
})

for (const width of [1280, 1920]) {
  test(`time labels never overlap at ${width} px from 30 s to 6 h`, async ({
    page,
  }) => {
    for (const span of [30, 60, 120, 300, 600, 1800, 3600, 7200, 21600]) {
      await openWave(page, { width, query: `&fixed&span=${span}` })
      await expect
        .poll(async () => shownWindow(page))
        .toEqual({ kind: "fixed", t0: 0, t1: span })
      // The engine spaces its ticks for the axis width the page sends, which
      // must be the plot's width in CSS pixels.
      const plot = await plotBox(page)
      await expect
        .poll(async () => (await viewportSpec(page))?.display?.axis_px_width)
        .toBeCloseTo(plot.width, 0)
      await pushFrame(
        page,
        buildFrame({ t0: 0, t1: span, rows: BHZ, ticks: denseTicks(0, span) })
      )
      await expect
        .poll(async () => (await tickLabelBoxes(page))[0]?.text)
        .toBe(denseTicks(0, span)[0]?.label)
      await expectTickLabelsApart(page, `${width} px, ${span} s`)
    }
  })
}

test("a gridline is one box per major tick down each run of time rows", async ({
  page,
}) => {
  await openWave(page, { query: "&fixed&span=120" })
  const rows: FrameRow[] = BHZ.map((label, index) =>
    index === 2 ? { label, mode: "xy", samples: [] } : { label }
  )
  const ticks = Array.from({ length: 13 }, (_, k) => ({
    t: k * 10,
    major: k % 3 === 1,
    label: k % 3 === 1 ? `00:00:${k * 10}` : null,
  }))
  await pushFrame(page, buildFrame({ t0: 0, t1: 120, rows, ticks }))
  const lines = page.locator(`${PLOT} [data-time-grid] > div`)
  // 10, 40, 70 and 100 s, above and below the row without a time axis.
  await expect(lines).toHaveCount(8)
  const plot = await plotBox(page)
  const rowPx = plot.height / BHZ.length
  const boxes = await lines.evaluateAll((nodes) =>
    nodes.map((node) => {
      const { x, y, width, height } = node.getBoundingClientRect()
      return { x, y, width, height }
    })
  )
  for (const [k, box] of boxes.entries()) {
    const x = ((10 + 30 * (k % 4)) / 120) * plot.width
    expect(box.x - plot.x).toBeCloseTo(Math.round(x), 1)
    expect(box.width).toBe(1)
    expect(box.y - plot.y).toBeCloseTo(k < 4 ? 0 : 3 * rowPx, 0)
    expect(box.height).toBeCloseTo((k < 4 ? 2 : 5) * rowPx, 0)
  }
})

// Live redraws (frontend audit R1). The plot is placed from its left edge
// snapped to a whole device pixel, so a live window draws only when that
// pixel steps or an input changes, and nothing while the page is hidden.

/** Counts clears of the wave plot's canvas, WebGL2 or the Canvas 2D fallback. */
async function countPlotClears(page: Page) {
  await page.addInitScript(() => {
    const counter = window as unknown as { __qnPlotClears: number }
    counter.__qnPlotClears = 0
    const onPlot = (canvas: unknown) =>
      canvas instanceof HTMLCanvasElement &&
      canvas.closest("[data-pane=wave] [data-plot]") !== null
    const clear = WebGL2RenderingContext.prototype.clear
    WebGL2RenderingContext.prototype.clear = function (mask: number) {
      if (onPlot(this.canvas)) {
        counter.__qnPlotClears += 1
      }
      clear.call(this, mask)
    }
    const clearRect = CanvasRenderingContext2D.prototype.clearRect
    CanvasRenderingContext2D.prototype.clearRect = function (
      x: number,
      y: number,
      w: number,
      h: number
    ) {
      if (onPlot(this.canvas)) {
        counter.__qnPlotClears += 1
      }
      clearRect.call(this, x, y, w, h)
    }
  })
}

/** Plot draws counted over the next `ms` milliseconds. */
async function plotClearsOver(page: Page, ms: number) {
  return page.evaluate(async (wait) => {
    const counter = window as unknown as { __qnPlotClears: number }
    const from = counter.__qnPlotClears
    await new Promise((resolve) => setTimeout(resolve, wait))
    return counter.__qnPlotClears - from
  }, ms)
}

/** Hides or shows the page the way minimising the window does. */
async function setPageHidden(page: Page, hidden: boolean) {
  await page.evaluate((value) => {
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      get: () => (value ? "hidden" : "visible"),
    })
    Object.defineProperty(document, "hidden", {
      configurable: true,
      get: () => value,
    })
    document.dispatchEvent(new Event("visibilitychange"))
  }, hidden)
}

test("a live window redraws once per device pixel it moves, not on every vsync", async ({
  page,
}) => {
  await countPlotClears(page)
  await openWave(page)
  await waitLive(page, LIVE)
  const devicePx = await page
    .locator(`${PLOT} canvas`)
    .evaluate((canvas) => (canvas as HTMLCanvasElement).width)
  // 10 minutes across the plot: the traces move devicePx / 600 px a second.
  const draws = await plotClearsOver(page, 3000)
  expect(draws).toBeLessThanOrEqual(3 * (devicePx / LIVE) + 3)
  expect(draws).toBeGreaterThan(0)
})

test("a live window asks for no animation frame between two steps", async ({
  page,
}) => {
  await page.addInitScript(() => {
    const counter = window as unknown as { __qnFrames: number }
    counter.__qnFrames = 0
    const request = window.requestAnimationFrame.bind(window)
    window.requestAnimationFrame = (run) => {
      counter.__qnFrames += 1
      return request(run)
    }
  })
  await openWave(page)
  await waitLive(page, LIVE)
  await page.waitForTimeout(500)
  const plot = await plotBox(page)
  const frames = await page.evaluate(async () => {
    const counter = window as unknown as { __qnFrames: number }
    const from = counter.__qnFrames
    await new Promise((resolve) => setTimeout(resolve, 3000))
    return counter.__qnFrames - from
  })
  expect(frames).toBeGreaterThan(0)
  // One a step, and one more where a timer fired early.
  expect(frames).toBeLessThanOrEqual(2 * (3 * (plot.width / LIVE) + 2))
})

test("the grid and the time axis move together, right after the canvas", async ({
  page,
}) => {
  await page.addInitScript(() => {
    const seen = window as unknown as { __qnClearedAt: number }
    seen.__qnClearedAt = 0
    const clear = WebGL2RenderingContext.prototype.clear
    WebGL2RenderingContext.prototype.clear = function (mask: number) {
      const { canvas } = this
      if (
        canvas instanceof HTMLCanvasElement &&
        canvas.closest("[data-pane=wave] [data-plot]")
      ) {
        seen.__qnClearedAt = performance.now()
      }
      clear.call(this, mask)
    }
  })
  await openWave(page)
  await waitLive(page, LIVE)
  await expect(
    page.locator("[data-pane=wave] [data-tick]").first()
  ).toBeVisible()
  const moves = await page.evaluate(async () => {
    const seen = window as unknown as { __qnClearedAt: number }
    const grid = document.querySelector<HTMLElement>("[data-time-grid]")
    const axis = document.querySelector(
      "[data-pane=wave] [data-tick]"
    )?.parentElement
    if (!grid || !axis) {
      throw new Error("no grid or axis")
    }
    const out: { grid: string; axis: string; after: number }[] = []
    const observer = new MutationObserver(() => {
      out.push({
        grid: grid.style.transform,
        axis: axis.style.transform,
        after: performance.now() - seen.__qnClearedAt,
      })
    })
    observer.observe(axis, { attributes: true, attributeFilter: ["style"] })
    await new Promise((resolve) => setTimeout(resolve, 3000))
    observer.disconnect()
    return out
  })
  expect(moves.length).toBeGreaterThan(1)
  for (const move of moves) {
    expect(move.grid).toMatch(/^translateX\(-\d+px\)$/)
    expect(move.axis).toBe(move.grid)
    // Drawn in the same animation frame.
    expect(move.after).toBeLessThan(16)
  }
})

test.describe("on a 2x display", () => {
  test.use({ deviceScaleFactor: 2 })

  // The canvas paints a resize before the page knows the new width. With the
  // clock stopped no later step hides what that paint got wrong.
  test("a resized live window is drawn for its new width", async ({ page }) => {
    await openWave(page, { query: "&span=7200" })
    await waitLive(page, 7200)
    await page.evaluate(() => {
      const stopped = performance.now()
      performance.now = () => stopped
    })
    const off: number[] = []
    for (let i = 0; i < 24; i += 1) {
      const width = 1200 + ((i * 37) % 101)
      await page.setViewportSize({ width, height: 800 })
      await page.waitForTimeout(150)
      const resized = await canvasHash(page, `${PLOT} canvas`)
      await page
        .locator("[data-wave-rows]")
        .evaluate((rows) => rows.dispatchEvent(new Event("scroll")))
      await page.waitForTimeout(50)
      if ((await canvasHash(page, `${PLOT} canvas`)) !== resized) {
        off.push(width)
      }
    }
    expect(off).toEqual([])
  })
})

test("a short live window still redraws on every vsync", async ({ page }) => {
  await countPlotClears(page)
  await openWave(page, { query: "&span=10" })
  await waitLive(page, 10)
  expect(await plotClearsOver(page, 1000)).toBeGreaterThan(20)
})

test("a still live window does not redraw, but a new frame redraws at once", async ({
  page,
}) => {
  await countPlotClears(page)
  // Six hours across the plot: under a pixel a minute, so nothing moves.
  await openWave(page, { query: "&span=21600" })
  await waitLive(page, 21600)
  await plotClearsOver(page, 300)
  expect(await plotClearsOver(page, 1500)).toBe(0)
  const clears = () =>
    page.evaluate(
      () => (window as unknown as { __qnPlotClears: number }).__qnPlotClears
    )
  const before = await clears()
  await pushFrame(page, readFileSync(resolve(here, "fixtures/live-120s.bin")))
  await expect.poll(clears, { timeout: 1000 }).toBeGreaterThan(before)
})

test("a hidden page does not draw, and draws again as soon as it is shown", async ({
  page,
}) => {
  await countPlotClears(page)
  await openWave(page, { query: "&span=10" })
  await waitLive(page, 10)
  await setPageHidden(page, true)
  await plotClearsOver(page, 100)
  expect(await plotClearsOver(page, 1000)).toBe(0)
  await setPageHidden(page, false)
  expect(await plotClearsOver(page, 500)).toBeGreaterThan(5)
})

/** Commits that moved the wave pane's time axis within the next `ms` ms. */
async function axisMoves(page: Page, ms: number) {
  return page.evaluate(async (wait) => {
    const axis = document.querySelector("[data-pane=wave] [data-tick]")
      ?.parentElement?.parentElement
    if (!axis) {
      throw new Error("no time axis")
    }
    let moves = 0
    const observer = new MutationObserver(() => {
      moves += 1
    })
    observer.observe(axis, {
      attributes: true,
      childList: true,
      subtree: true,
    })
    await new Promise((resolve) => setTimeout(resolve, wait))
    observer.disconnect()
    return moves
  }, ms)
}

test("the live time axis follows each device pixel, and holds while the page is hidden", async ({
  page,
}) => {
  await openWave(page)
  await waitLive(page, LIVE)
  await expect(
    page.locator("[data-pane=wave] [data-tick]").first()
  ).toBeVisible()
  const devicePx = await page
    .locator(`${PLOT} canvas`)
    .evaluate((canvas) => (canvas as HTMLCanvasElement).width)
  // Only whole-pixel steps move the overlays.
  const moves = await axisMoves(page, 3000)
  expect(moves).toBeLessThanOrEqual(3 * (devicePx / LIVE) + 3)
  expect(moves).toBeGreaterThan(0)

  await setPageHidden(page, true)
  expect(await axisMoves(page, 1500)).toBe(0)
  // Shown again, the axis catches up at once.
  const caughtUp = axisMoves(page, 300)
  await setPageHidden(page, false)
  expect(await caughtUp).toBeGreaterThan(0)
})

// docs/DESIGN.md, principle 7: nothing moves that does not measure progress.
// The loading hatch stands still, so a fixed window that is still loading
// draws once and then waits for the next frame.
test("a loading gap is a still hatch: a fixed window does not redraw while it loads", async ({
  page,
}) => {
  await countPlotClears(page)
  await openWave(page, { query: "&fixed&span=120" })
  await pushFrame(
    page,
    buildFrame({
      t0: 0,
      t1: 120,
      rows: BHZ.map((label) => ({
        label,
        coverage: [{ state: "loading", t0: 60, t1: 120 }],
      })),
    })
  )
  await expect(
    page.locator("[data-pane=wave] [data-coverage-label]").first()
  ).toHaveText("Loading…")
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as unknown as { __qnPlotClears: number }).__qnPlotClears
      )
    )
    .toBeGreaterThan(0)
  await plotClearsOver(page, 300)
  expect(await plotClearsOver(page, 1000)).toBe(0)
})
