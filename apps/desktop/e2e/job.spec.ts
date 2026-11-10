import { mkdirSync, readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, test, type Page } from "@playwright/test"

import { decodeFrame } from "../src/engine/frame.ts"
import { assertLayout } from "./overlap.ts"

const shots = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-redesign2`

const STAGES = [
  "loading",
  "model",
  "picking",
  "associating",
  "locating",
  "magnitudes",
] as const

const enStage: Record<(typeof STAGES)[number], string> = {
  loading: "Loading waveforms",
  model: "Loading the PhaseNet model",
  picking: "Auto-picking",
  associating: "Associating picks",
  locating: "Locating",
  magnitudes: "Computing magnitudes",
}

const zhStage: Record<(typeof STAGES)[number], string> = {
  loading: "載入波形資料",
  model: "載入 PhaseNet 模型",
  picking: "自動挑選中",
  associating: "關聯事件中",
  locating: "定位中",
  magnitudes: "計算規模中",
}

const busy = { key: "event.busy", args: {} }

function analyze(extra: Record<string, unknown> = {}) {
  return {
    mode: "analyze",
    window: { t0: 1_700_000_000, t1: 1_700_000_120 },
    channels: [],
    picks: [],
    origin: null,
    magnitudes: [],
    start: null,
    prerequisites: { locate: null, autopick: null, magnitudes: null },
    pending: null,
    progress: null,
    message: null,
    rejected: null,
    associated: null,
    tables: { requested: 0, ready: 0, pending: 0, building: 0, failed: 0 },
    fallback_1d: false,
    ...extra,
  }
}

function pendingFor(stage: string): string {
  if (stage === "locating" || stage === "magnitudes" || stage === "loading") {
    return stage
  }
  return "picking"
}

function running(stage: string, done: number, total: number) {
  return analyze({
    pending: pendingFor(stage),
    progress: { stage, done, total },
    prerequisites: { locate: busy, autopick: busy, magnitudes: busy },
  })
}

async function open(
  page: Page,
  options: {
    theme?: string
    locale?: string
    fixed?: boolean
    width?: number
    height?: number
  } = {}
) {
  const theme = options.theme ?? "dark"
  const locale = options.locale ?? "en"
  const fixed = options.fixed === false ? "" : "&fixed=1"
  await page.setViewportSize({
    width: options.width ?? 1280,
    height: options.height ?? 800,
  })
  await page.goto(
    `/harness.html?theme=${theme}&locale=${locale}&frame=live${fixed}&readback=1`
  )
  await expect(page.getByText("NACB BHZ").first()).toBeVisible({
    timeout: 15_000,
  })
}

async function show(page: Page, event: Record<string, unknown>) {
  await page.evaluate((value) => {
    window.__QN_ENGINE?.pushEvent({ type: "event", event: value })
  }, event)
}

async function barSettled(page: Page) {
  const bar = page.locator("[data-job-bar]")
  await expect(bar).toBeVisible()
  await expect
    .poll(async () =>
      bar.evaluate((el) => el.getBoundingClientRect().height >= 23.5)
    )
    .toBe(true)
}

async function fraction(page: Page): Promise<number> {
  const track = await page.locator("[data-job-track]").boundingBox()
  const fill = await page.locator("[data-job-fraction]").boundingBox()
  if (!track || !fill || !(track.width > 0)) {
    throw new Error("missing fraction")
  }
  return fill.width / track.width
}

test("the job bar is absent until the engine reports progress", async ({
  page,
}) => {
  await open(page)
  await expect(page.locator("[data-job-bar]")).toHaveCount(0)
  await expect(page.locator("[data-scan]")).toHaveCount(0)
})

test("each stage shows its text, count and fraction", async ({ page }) => {
  await open(page)
  const plot = page.locator("[data-plot]")
  const before = await plot.boundingBox()
  if (!before) {
    throw new Error("missing plot")
  }
  for (const stage of STAGES) {
    await show(page, running(stage, 3, 8))
    await expect(page.locator("[data-job-stage]")).toHaveText(enStage[stage])
    if (stage === "loading") {
      await expect(page.locator("[data-job-count]")).toHaveText("3 / 8 channels")
    } else if (stage === "picking") {
      await expect(page.locator("[data-job-count]")).toHaveText("3 / 8 stations")
    } else {
      await expect(page.locator("[data-job-count]")).toHaveCount(0)
    }
    await expect(page.locator("[data-job-indeterminate]")).toHaveCount(0)
    expect(await fraction(page)).toBeCloseTo(3 / 8, 1)
    const step =
      stage === "locating"
        ? "locate"
        : stage === "magnitudes"
          ? "magnitude"
          : "pick"
    await expect(page.locator(`[data-step=${step}] [data-spinner]`)).toBeVisible()
    await expect(page.locator("[data-inspector] [data-spinner]")).toHaveCount(1)
  }
  const during = await plot.boundingBox()
  if (!during) {
    throw new Error("missing plot")
  }
  expect(before.height - during.height).toBeGreaterThan(20)
  expect(before.height - during.height).toBeLessThan(30)

  for (const stage of STAGES) {
    await show(page, running(stage, 0, 0))
    await expect(page.locator("[data-job-stage]")).toHaveText(enStage[stage])
    await expect(page.locator("[data-job-count]")).toHaveCount(0)
    await expect(page.locator("[data-job-fraction]")).toHaveCount(0)
    await expect(page.locator("[data-job-indeterminate]")).toBeVisible()
  }
})

test("cancel sends cancel_job", async ({ page }) => {
  await open(page)
  await show(page, running("locating", 0, 0))
  await page.getByRole("button", { name: "Cancel", exact: true }).click()
  const sent = await page.evaluate(() =>
    (window.__QN_ENGINE?.events ?? []).flatMap((item) =>
      item.type === "cancel_job" ? [item] : []
    )
  )
  expect(sent).toEqual([{ type: "cancel_job" }])
})

test("a running job locks picks and the inspector, and leaves pan and zoom", async ({
  page,
}) => {
  const file = readFileSync(
    resolve(dirname(fileURLToPath(import.meta.url)), "fixtures/live-120s.bin")
  )
  const frame = decodeFrame(file)
  const span = frame.t1 - frame.t0
  await open(page)
  const payload = withRowMarks(file).toString("base64")
  await page.evaluate((encoded) => {
    const binary = atob(encoded)
    const bytes = new Uint8Array(binary.length)
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i)
    }
    window.__QN_ENGINE?.pushFrame(bytes.buffer)
  }, payload)
  await show(
    page,
    analyze({
      picks: [
        {
          nslc: "TW.NACB..BHZ",
          phase: "P",
          time: frame.t0 + 20,
          uncertainty: null,
          weight: 1,
          polarity: "unknown",
          source: "manual",
        },
      ],
    })
  )
  await expect(page.locator("[data-pick='P']")).toHaveCount(1)
  const cursor = await page
    .locator("[data-pick-tool=cursor]")
    .evaluate((el) => getComputedStyle(el).color)
  const idleP = await page
    .locator("[data-pick-tool=P]")
    .evaluate((el) => getComputedStyle(el).color)
  expect(idleP).toBe("rgb(82, 92, 102)")
  expect(cursor).not.toBe(idleP)
  await page.locator("[data-pick-tool=P]").click()
  await expect(page.locator("[data-pick-tool=P]")).toHaveCSS(
    "color",
    "rgb(229, 162, 58)"
  )

  await show(page, {
    ...running("picking", 5, 8),
    picks: [
      {
        nslc: "TW.NACB..BHZ",
        phase: "P",
        time: frame.t0 + 20,
        uncertainty: null,
        weight: 1,
        polarity: "unknown",
        source: "manual",
      },
    ],
  })
  await expect(page.locator("[data-pick-tool=P]")).toBeDisabled()
  await expect(page.locator("[data-pick-tool=S]")).toBeDisabled()
  await expect(page.locator("[data-pick-tool=cursor]")).toBeEnabled()
  await expect(page.locator("[data-plot]")).toHaveCSS("cursor", "progress")
  await expect(page.locator("[data-plot] canvas")).toHaveCSS("opacity", "0.7")
  await expect(page.locator("[data-scan]")).toBeVisible()

  const plot = await page.locator("[data-plot]").boundingBox()
  if (!plot) {
    throw new Error("missing plot")
  }
  const rowCount = await page.locator("[data-row]").count()
  const y = plot.y + (0.5 / rowCount) * plot.height
  await page.mouse.click(plot.x + plot.width * 0.4, y)
  await page.mouse.move(plot.x + plot.width * 0.55, y)
  await page.keyboard.press("p")
  await page.keyboard.press("u")
  await page.keyboard.press("2")
  await page.keyboard.press("Delete")
  await page.keyboard.press("Meta+z")
  await page.keyboard.press("Meta+Shift+Z")

  await page.locator("[data-pick-tool=cursor]").click()
  const pickX = plot.x + (20 / span) * plot.width
  const ticksBefore = await tickXs(page)
  await page.mouse.move(pickX, y)
  await page.mouse.down()
  await page.mouse.move(pickX + 36, y, { steps: 4 })
  await page.mouse.up()
  const ticksHeld = await tickXs(page)
  expect(ticksHeld).toHaveLength(ticksBefore.length)
  for (let i = 0; i < ticksBefore.length; i += 1) {
    expect(Math.abs((ticksHeld[i] ?? 0) - (ticksBefore[i] ?? 0))).toBeLessThanOrEqual(1)
  }

  await page.mouse.move(plot.x + plot.width * 0.72, plot.y + plot.height * 0.45)
  await page.mouse.down()
  await page.mouse.move(plot.x + plot.width * 0.5, plot.y + plot.height * 0.45, {
    steps: 5,
  })
  await page.mouse.up()
  await expect
    .poll(async () => {
      const next = await tickXs(page)
      return next.some((x, i) => Math.abs(x - (ticksHeld[i] ?? x)) > 2)
    })
    .toBe(true)

  const spanBefore = await page.locator("[data-span]").innerText()
  await page.getByRole("button", { name: "Zoom in", exact: true }).click()
  await expect(page.locator("[data-span]")).not.toHaveText(spanBefore)
  await expect(page.getByRole("button", { name: "Zoom out", exact: true })).toBeEnabled()

  const buttons = page.locator("[data-inspector] button:not([data-step-header])")
  const count = await buttons.count()
  expect(count).toBeGreaterThan(2)
  for (let i = 0; i < count; i += 1) {
    await expect(buttons.nth(i)).toBeDisabled()
  }
  await expect(page.locator("[data-step=pick] [data-spinner]")).toBeVisible()
  await expect(page.locator("[data-inspector] [data-spinner]")).toHaveCount(1)
  await expect(page.locator("[data-blocked-reason]")).toHaveCount(0)
  await expect(page.locator("[data-inspector]")).not.toContainText(
    "Wait until the current step finishes"
  )

  const edits = await page.evaluate(() =>
    (window.__QN_ENGINE?.events ?? []).flatMap((item) => {
      if (
        item.type === "place_pick" ||
        item.type === "move_pick" ||
        item.type === "set_polarity" ||
        item.type === "set_weight" ||
        item.type === "delete_pick" ||
        item.type === "undo" ||
        item.type === "redo"
      ) {
        return [item.type]
      }
      return []
    })
  )
  expect(edits).toEqual([])
})

test("the result message shows for a moment and the bar collapses", async ({
  page,
}) => {
  await open(page)
  await show(page, running("magnitudes", 1, 2))
  await expect(page.locator("[data-job-stage]")).toHaveText("Computing magnitudes")
  await show(
    page,
    analyze({
      message: { key: "event.cancelled", args: {} },
    })
  )
  await expect(page.locator("[data-job-message]")).toHaveText(
    "Cancelled. Picks and the origin are unchanged."
  )
  await expect(page.locator("[data-job-cancel]")).toHaveCount(0)
  await expect(page.locator("[data-scan]")).toHaveCount(0)
  await expect(page.locator("[data-job-bar]")).toHaveCount(0, { timeout: 6000 })
})

test("reduced motion keeps the dim and hides the scan line", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" })
  await open(page)
  await show(page, running("model", 0, 0))
  await expect(page.locator("[data-plot] canvas")).toHaveCSS("opacity", "0.7")
  await expect(page.locator("[data-scan]")).toBeAttached()
  await expect(page.locator("[data-scan]")).toBeHidden()
})

test("the tool strip shows the span and the zoom buttons change it", async ({
  page,
}) => {
  await open(page, { fixed: false })
  const span = page.locator("[data-span]")
  await expect(span).toHaveText("5 min")
  const zoomOut = page.getByRole("button", { name: "Zoom out", exact: true })
  const zoomIn = page.getByRole("button", { name: "Zoom in", exact: true })
  const filter = page.getByRole("button", { name: "No filter", exact: true })
  const live = page.getByText("Live", { exact: true })
  const xs = await Promise.all(
    [zoomOut, span, zoomIn, filter, live].map(async (item) => {
      const box = await item.boundingBox()
      return box?.x ?? 0
    })
  )
  expect(xs[0]).toBeLessThan(xs[1] ?? 0)
  expect(xs[1]).toBeLessThan(xs[2] ?? 0)
  expect(xs[2]).toBeLessThan(xs[3] ?? 0)
  expect(xs[3]).toBeLessThan(xs[4] ?? 0)
  await zoomIn.click()
  await expect(span).toHaveText("2.5 min")
  await zoomOut.click()
  await expect(span).toHaveText("5 min")
  await zoomOut.click()
  await expect(span).toHaveText("10 min")
})

test("row labels keep station and channel on one line, with an accent when selected", async ({
  page,
}) => {
  await open(page)
  const column = page.locator("[data-row-column]")
  const width = await column.evaluate((el) => el.getBoundingClientRect().width)
  expect(Math.round(width)).toBe(112)
  const station = page.locator("[data-row-station]").first()
  const font = await station.evaluate((el) => getComputedStyle(el).fontFamily)
  expect(font.toLowerCase()).toMatch(/mono|menlo/)
  const channel = page.locator("[data-row-channel]").first()
  await expect(channel).toHaveCSS("color", "rgb(82, 92, 102)")
  const stationRight = await station.evaluate((el) => el.getBoundingClientRect().right)
  const channelLeft = await channel.evaluate((el) => el.getBoundingClientRect().left)
  expect(channelLeft - stationRight).toBeGreaterThan(2)
  const row = page.locator("[data-row='TW.NACB..BHZ']")
  await expect(row).toHaveAttribute(
    "title",
    "Right-click to switch between wave, spectrogram, spectra and particle motion"
  )
  await expect(row.locator("[data-row-meta]")).toHaveCount(0)
  await row.hover()
  await expect(row.locator("[data-row-meta]")).toBeVisible()
  await row.click()
  await expect(row.locator("[data-row-accent]")).toBeVisible()
  const accent = await row
    .locator("[data-row-accent]")
    .evaluate((el) => el.getBoundingClientRect().width)
  expect(accent).toBeCloseTo(2, 0)
  const background = await row.evaluate((el) => getComputedStyle(el).backgroundColor)
  expect(background === "rgba(0, 0, 0, 0)" || background === "transparent").toBe(
    true
  )
  await row.click({ button: "right" })
  await expect(page.locator("[data-row-menu]")).toBeVisible()
})

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`job bar layout ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await open(page, {
      theme: item.theme,
      width: item.width,
      height: item.height,
    })
    await show(page, running("picking", 5, 8))
    await expect(page.locator("[data-job-count]")).toHaveText("5 / 8 stations")
    await barSettled(page)
    await page.locator("[data-row]").first().click()
    await expect(page.locator("[data-row-accent]")).toBeVisible()
    await page.screenshot({
      path: `${shots}/layout-${item.width}-${item.theme}.png`,
    })
    await assertLayout(page)
  })
}

test("job bar screenshots in zh-TW", async ({ page }) => {
  mkdirSync(shots, { recursive: true })
  await open(page, { locale: "zh-TW" })
  const shotsFor: { stage: (typeof STAGES)[number]; done: number; total: number }[] =
    [
      { stage: "loading", done: 3, total: 8 },
      { stage: "model", done: 0, total: 0 },
      { stage: "picking", done: 5, total: 8 },
      { stage: "associating", done: 0, total: 0 },
      { stage: "locating", done: 0, total: 0 },
      { stage: "magnitudes", done: 0, total: 0 },
    ]
  for (const item of shotsFor) {
    await show(page, running(item.stage, item.done, item.total))
    await expect(page.locator("[data-job-stage]")).toHaveText(zhStage[item.stage])
    if (item.stage === "loading") {
      await expect(page.locator("[data-job-count]")).toHaveText("3 / 8 頻道")
    }
    if (item.stage === "picking") {
      await expect(page.locator("[data-job-count]")).toHaveText("5 / 8 站")
    }
    await barSettled(page)
    await page.screenshot({ path: `${shots}/${item.stage}-zh-dark.png` })
  }
  await assertLayout(page)
  await show(
    page,
    analyze({ message: { key: "event.cancelled", args: {} } })
  )
  await expect(page.locator("[data-job-message]")).toHaveText(
    "已取消，挑選與震源沒有變更"
  )
  await barSettled(page)
  await page.screenshot({ path: `${shots}/message-zh-dark.png` })
})

async function tickXs(page: Page) {
  return page
    .locator("[data-tick]")
    .evaluateAll((nodes) => nodes.map((node) => node.getBoundingClientRect().x))
}

function withRowMarks(file: Buffer) {
  const view = new DataView(file.buffer, file.byteOffset, file.byteLength)
  const jsonLen = view.getUint32(8, true)
  const json = JSON.parse(file.subarray(12, 12 + jsonLen).toString("utf8")) as {
    t0: number
    rows: Record<string, unknown>[]
  }
  const row = json.rows[0]
  if (!row) {
    throw new Error("fixture has no rows")
  }
  row.picks = [{ phase: "P", time: json.t0 + 20, polarity: "up", weight: 1 }]
  const encoded = Buffer.from(JSON.stringify(json), "utf8")
  const pad = (4 - (encoded.length % 4)) % 4
  const oldPad = (4 - (jsonLen % 4)) % 4
  const payload = file.subarray(12 + jsonLen + oldPad)
  const header = Buffer.alloc(12)
  header.write("QNFR", 0, "ascii")
  header.writeUInt16LE(1, 4)
  header.writeUInt32LE(encoded.length, 8)
  return Buffer.concat([header, encoded, Buffer.alloc(pad), payload])
}
