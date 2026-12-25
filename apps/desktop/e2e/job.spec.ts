import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import {
  assertWaveLayout,
  BHZ,
  buildFrame,
  eventItem,
  eventView,
  fixedWindow,
  openWave,
  pick,
  picking,
  PICK_EDITS,
  PLOT,
  plotBox,
  pushEvent,
  pushFrame,
  readRow,
  rowMidY,
  running,
  sent,
  shownWindow,
  xAt,
  type Box,
  type FrameRow,
} from "./helpers-wave.ts"

// docs/DESIGN.md, "Job bar": 24 px, stage, count and %, Cancel, the shared
// 3 px progress bar (no spinner); the final message stays in the event panel
// and the bar collapses after 3 s. "Read heads (true scan)": while locked, each row shows
// what the engine reports for its station in `progress.rows` and nothing
// else: unread parts at 70%, a 1 px accent line at the reported `t`.

const shots = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-job`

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
  model: "Loading picker model",
  picking: "Auto-picking",
  associating: "Associating picks",
  locating: "Locating",
  magnitudes: "Computing magnitudes",
}

const zhStage: Record<(typeof STAGES)[number], string> = {
  loading: "載入波形資料",
  model: "載入自動挑選模型",
  picking: "自動挑選中",
  associating: "關聯事件中",
  locating: "定位中",
  magnitudes: "計算規模中",
}

const cancelled = { key: "event.cancelled", args: {} }
const CANVAS = `${PLOT} canvas`
const HEADS = `${PLOT} [data-read-head]`
const ACCENT = "rgb(229, 162, 58)"
/** `--foreground` (dark): the shared progress bar's fill. */
const FOREGROUND = "rgb(214, 221, 228)"
const DANGER = "rgb(240, 86, 74)"

/** The overlay of the row labelled `label`. */
function overlay(page: Page, label: string) {
  return page.locator(`${PLOT} [data-read-row='${label}']`)
}

/** Every row is dimmed whole: what a locked plot without rows looks like. */
async function allDimmed(page: Page) {
  const labels = await page
    .locator("[data-row]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-row") ?? "")
    )
  const plot = await plotBox(page)
  for (const label of labels) {
    const dims = overlay(page, label).locator("[data-read-dim]")
    await expect(dims).toHaveCount(1)
    const box = await dims.boundingBox()
    expect(box?.width).toBeCloseTo(plot.width, 0)
  }
}

async function barSettled(page: Page) {
  const bar = page.locator("[data-job-bar]")
  await expect(bar).toBeVisible()
  await expect
    .poll(async () => bar.evaluate((el) => el.getBoundingClientRect().height))
    .toBeCloseTo(24, 0)
}

/** How much of the track is filled, both widths read at the same moment. */
async function fraction(page: Page): Promise<number> {
  return page.locator("[data-job-track]").evaluate((track) => {
    const width = (el: Element | null) =>
      el?.getBoundingClientRect().width ?? NaN
    return width(track.querySelector("[data-job-fraction]")) / width(track)
  })
}

/**
 * Unfolds a part of the review inspector: 3 挑選 (`picks`) or the event
 * lists with 清單 (`events`). Both start open and fold only on a click.
 */
async function showPart(page: Page, part: "picks" | "events") {
  const panel = page.locator("[data-event-panel]")
  const block = panel.locator(
    part === "picks" ? "[data-review-section=picks]" : "[data-review-events]"
  )
  if ((await block.getAttribute("data-open")) !== "true") {
    await block.locator("[data-review-toggle]").click()
  }
  await expect(block).toHaveAttribute("data-open", "true")
}

async function rowsHeight(page: Page): Promise<number> {
  return page.locator("[data-wave-rows]").evaluate((el) => el.clientHeight)
}

test("the job bar is absent until the engine reports progress", async ({
  page,
}) => {
  await openWave(page)
  await pushEvent(page, eventView())
  await expect(page.locator("[data-job-bar]")).toHaveCount(0)
  await expect(page.locator(HEADS)).toHaveCount(0)
  await expect(page.locator(`${PLOT} [data-row-state]`)).toHaveCount(0)
  await expect(page.locator(PLOT)).toHaveAttribute("data-locked", "false")
  await expect(page.locator(CANVAS)).toHaveCSS("opacity", "1")
})

test("each stage shows its text, count, percentage and fraction in a 24 px bar", async ({
  page,
}) => {
  await openWave(page)
  const before = await rowsHeight(page)
  for (const stage of STAGES) {
    await pushEvent(page, running(stage, 3, 8))
    await expect(page.locator("[data-job-stage]")).toHaveText(enStage[stage])
    if (stage === "loading") {
      await expect(page.locator("[data-job-count]")).toHaveText(
        "3 / 8 channels"
      )
    } else if (stage === "picking") {
      await expect(page.locator("[data-job-count]")).toHaveText(
        "3 / 8 stations"
      )
    } else {
      // The shared label pattern: a bare count once the total is known.
      await expect(page.locator("[data-job-count]")).toHaveText("3 / 8")
    }
    await expect(page.locator("[data-job-percent]")).toHaveText("38%")
    await expect(page.locator("[data-job-indeterminate]")).toHaveCount(0)
    await expect.poll(() => fraction(page)).toBeCloseTo(3 / 8, 1)
    await expect(page.locator("[data-job-bar] [data-job-cancel]")).toHaveText(
      "Cancel"
    )
    // The bar is the only indicator: no spinner beside it.
    await expect(page.locator("[data-job-bar] [data-spinner]")).toHaveCount(0)
  }
  await barSettled(page)
  const track = await page.locator("[data-job-track]").boundingBox()
  expect(track?.height).toBeCloseTo(3, 0)
  await expect(page.locator("[data-job-fraction]")).toHaveCSS(
    "background-color",
    FOREGROUND
  )
  await expect(page.locator("[data-job-bar]")).toHaveCSS(
    "transition-duration",
    "0.12s"
  )
  expect(before - (await rowsHeight(page))).toBeCloseTo(24, 0)

  for (const stage of STAGES) {
    await pushEvent(page, running(stage, 0, 0))
    await expect(page.locator("[data-job-stage]")).toHaveText(enStage[stage])
    await expect(page.locator("[data-job-count]")).toHaveCount(0)
    await expect(page.locator("[data-job-percent]")).toHaveCount(0)
    await expect(page.locator("[data-job-fraction]")).toHaveCount(0)
    // The whole track pulses in opacity; nothing slides along it.
    const pulse = page.locator("[data-job-indeterminate]")
    await expect(pulse).toBeVisible()
    await expect(pulse).toHaveCSS("animation-name", "qn-progress-pulse")
    expect((await pulse.boundingBox())?.width ?? 0).toBeCloseTo(
      (await page.locator("[data-job-track]").boundingBox())?.width ?? -1,
      0
    )
  }
})

test("Cancel sends cancel_job", async ({ page }) => {
  await openWave(page)
  await pushEvent(page, running("locating", 0, 0))
  await page.getByRole("button", { name: "Cancel", exact: true }).click()
  expect(await sent(page, "cancel_job")).toEqual([{ type: "cancel_job" }])
})

test("a running job locks pick edits and leaves time navigation alone", async ({
  page,
}) => {
  // Picks are edited in the manual window only.
  await openWave(page, {
    query: "&fixed&span=120",
    manual: { t0: 0, t1: 120 },
  })
  await pushFrame(page, buildFrame({ t0: 0, t1: 120, rows: BHZ }))
  const picks = [pick("TW.NACB..BHZ", "P", 30, { polarity: "up", weight: 1 })]
  // A second workspace event, so the 事件 tab's 清單 sub-tab shows.
  const events = [eventItem("e2", 2)]
  await pushEvent(page, eventView({ picks, events }))
  await expect(page.locator("[data-pick=P]")).toHaveCount(1)
  const p = page.locator("[data-pick-tool=P]")
  const s = page.locator("[data-pick-tool=S]")
  await expect(p).toBeEnabled()

  await pushEvent(page, { ...running("picking", 5, 8, { events }), picks })
  await expect(p).toBeDisabled()
  await expect(s).toBeDisabled()
  await expect(p.locator("xpath=../..")).toHaveAttribute(
    "title",
    "A job is running"
  )
  await expect(page.locator(PLOT)).toHaveAttribute("data-locked", "true")
  // No station rows in this notice: every row stays dimmed, and no head
  // claims a position the engine did not report.
  await expect(page.locator(HEADS)).toHaveCount(0)
  await expect(page.locator(`${PLOT} [data-row-state=untouched]`)).toHaveCount(
    BHZ.length
  )
  await allDimmed(page)
  // Every event action waits, except a new event: it cancels the job. The
  // actions sit in the review inspector: undo/redo in 3 挑選, 重新定位 in
  // 4 定位, 加入全球測站 in 2 規模, the event steps and New in 清單 under them,
  // the rest in the event menu.
  const actions = page.locator(
    "[data-event-panel] [data-action]:not([data-action=new-event])"
  )
  let waiting = 0
  for (const tab of ["picks", "events"] as const) {
    await showPart(page, tab)
    waiting += await actions.count()
    for (const action of await actions.all()) {
      await expect(action).toBeDisabled()
    }
  }
  expect(waiting).toBeGreaterThan(2)
  await expect(
    page.locator("[data-event-panel] [data-action=new-event]")
  ).toBeEnabled()
  await page.locator("[data-event-panel] [data-event-menu]").click()
  const eventMenu = page.locator("[data-event-menu-popup]")
  await expect(eventMenu).toBeVisible()
  for (const item of [
    "save",
    "export",
    "remove-keep",
    "remove-all",
    "clear-workspace",
  ]) {
    await expect(eventMenu.locator(`[data-menu=${item}]`)).toHaveAttribute(
      "data-disabled",
      ""
    )
  }
  await expect(eventMenu.locator("[data-menu=new]")).not.toHaveAttribute(
    "data-disabled"
  )
  await page.keyboard.press("Escape")
  await expect(eventMenu).toHaveCount(0)

  const window = { t0: 0, t1: 120 }
  const plot = await plotBox(page)
  const y = await rowMidY(page, 1)
  const px = xAt(plot, window, 30)
  await page.mouse.move(px + 30, y)
  await expect(page.locator(PLOT)).toHaveCSS("cursor", "progress")
  await page.keyboard.press("p")
  await page.keyboard.press("s")
  await page.mouse.move(px + 2, y)
  await expect(page.locator(PLOT)).toHaveCSS("cursor", "progress")
  for (const key of [
    "c",
    "2",
    "a",
    "u",
    "x",
    "Delete",
    "Meta+z",
    "Meta+Shift+Z",
  ]) {
    await page.keyboard.press(key)
  }
  await page.mouse.click(px + 2, y, { button: "right" })
  const pickMenu = page.locator("[data-pick-menu]")
  await expect(pickMenu).toBeVisible()
  await expect(pickMenu.locator("[data-menu=delete-pick]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  await expect(pickMenu.locator("[data-menu=polarity]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  await page.keyboard.press("Escape")
  await expect(pickMenu).toHaveCount(0)
  await page.mouse.click(px + 100, y, { button: "right" })
  const rowMenu = page.locator("[data-row-menu]")
  await expect(rowMenu.locator("[data-menu=place-P]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  await page.keyboard.press("Escape")
  await expect(rowMenu).toHaveCount(0)
  // Pressing the pick still selects it; the keys then find the selected
  // pick and are refused all the same.
  const mark = page.locator("[data-pick=P]")
  await expect(mark).toHaveAttribute("data-selected", "false")
  await page.mouse.click(Math.round(px), y)
  await expect(mark).toHaveAttribute("data-selected", "true")
  await page.mouse.move(5, 5)
  for (const key of ["c", "3", "u", "x"]) {
    await page.keyboard.press(key)
  }
  // A drag that starts on the pick does not move it.
  await page.mouse.move(Math.round(px), y)
  await page.mouse.down()
  await page.mouse.move(Math.round(px) + 40, y, { steps: 5 })
  await page.mouse.up()

  await page.waitForTimeout(200)
  expect(await sent(page, ...PICK_EDITS)).toEqual([])
  await page.keyboard.press("Backspace")
  await expect
    .poll(async () => shownWindow(page))
    .toEqual({ kind: "fixed", ...window })

  // Navigation still works while the job runs.
  const start = await fixedWindow(page)
  await page.locator("[data-pan=back]").click()
  await expect.poll(async () => (await fixedWindow(page)).t0).not.toBe(start.t0)
  const panned = await fixedWindow(page)
  await page.locator("[data-zoom=in]").click()
  await expect
    .poll(async () => {
      const shown = await fixedWindow(page)
      return shown.t1 - shown.t0
    })
    .toBeCloseTo((panned.t1 - panned.t0) / 2, 6)
  const zoomed = await fixedWindow(page)
  await page.mouse.move(plot.x + plot.width * 0.2, await rowMidY(page, 4))
  await page.mouse.down()
  await page.mouse.move(plot.x + plot.width * 0.7, await rowMidY(page, 4), {
    steps: 5,
  })
  await page.mouse.up()
  await expect
    .poll(
      async () => (await fixedWindow(page)).t1 - (await fixedWindow(page)).t0
    )
    .toBeLessThan((zoomed.t1 - zoomed.t0) * 0.6)
  expect(await sent(page, ...PICK_EDITS)).toEqual([])
})

test("the result shows for a moment, the bar collapses, and the message stays in the event panel", async ({
  page,
}) => {
  // The live window's 事件 tab only shows an opened event; the manual
  // window's always shows the event, message banner included.
  await openWave(page, {
    query: "&fixed&span=120",
    manual: { t0: 0, t1: 120 },
  })
  await pushEvent(page, running("magnitudes", 1, 2))
  await expect(page.locator("[data-job-stage]")).toHaveText(
    "Computing magnitudes"
  )
  await page.waitForTimeout(800)
  await pushEvent(page, eventView({ message: cancelled }))
  const message = page.locator("[data-job-message]")
  await expect(message).toHaveText(
    "Cancelled. Picks and the origin are unchanged."
  )
  await expect(page.locator("[data-job-cancel]")).toHaveCount(0)
  await expect(page.locator(HEADS)).toHaveCount(0)
  await expect(page.locator(`${PLOT} [data-row-state]`)).toHaveCount(0)
  await expect(page.locator(PLOT)).toHaveAttribute("data-locked", "false")
  await expect(page.locator(CANVAS)).toHaveCSS("opacity", "1")
  await page.waitForTimeout(2000)
  await expect(message).toBeVisible()
  await expect(page.locator("[data-job-bar]")).toHaveCount(0, { timeout: 4000 })
  await expect(
    page.locator("[data-event-panel] [data-review-inspector]")
  ).toBeVisible()
  await expect(
    page.locator("[data-event-panel] [data-event-message='event.cancelled']")
  ).toHaveText("Cancelled. Picks and the origin are unchanged.")
})

test("the result names the velocity models in the page's language, as the event panel does", async ({
  page,
}) => {
  await openWave(page, {
    locale: "zh-TW",
    query: "&fixed&span=120",
    manual: { t0: 0, t1: 120 },
  })
  await pushEvent(page, running("locating", 0, 0))
  await pushEvent(
    page,
    eventView({
      message: {
        key: "event.global_model",
        args: {
          model: "AK135",
          misfit: "0.81",
          regional: "Taiwan H14 1-D + station terms",
          regional_misfit: "1.31",
        },
      },
    })
  )
  const text =
    "改以全球走時表 AK135 定位，它更符合這些挑選：誤差 0.81 s（台灣 H14 1-D + 測站校正 1.31 s）"
  await expect(page.locator("[data-job-message]")).toHaveText(text)
  await expect(
    page.locator("[data-event-panel] [data-event-message='event.global_model']")
  ).toHaveText(text)
})

test("a job that ends at once still shows its stage before the result", async ({
  page,
}) => {
  await openWave(page)
  // The stage is on screen for only the short handover, so record every
  // painted state of the job bar instead of racing it with a poll.
  await page.evaluate(() => {
    const seen: string[] = []
    ;(window as unknown as { __jobSeen: string[] }).__jobSeen = seen
    const record = () => {
      const stage = document.querySelector("[data-job-stage]")?.textContent
      const message = document.querySelector("[data-job-message]")?.textContent
      const state = stage
        ? `stage:${stage}`
        : message
          ? `message:${message}`
          : ""
      if (state && seen[seen.length - 1] !== state) seen.push(state)
    }
    new MutationObserver(record).observe(document.body, {
      subtree: true,
      childList: true,
      characterData: true,
    })
  })
  await pushEvent(page, running("locating", 0, 0))
  await pushEvent(page, eventView({ message: cancelled }))
  await expect(page.locator("[data-job-message]")).toHaveText(
    "Cancelled. Picks and the origin are unchanged."
  )
  const seen = await page.evaluate(
    () => (window as unknown as { __jobSeen: string[] }).__jobSeen
  )
  const stage = seen.indexOf("stage:Locating")
  expect(stage).toBeGreaterThanOrEqual(0)
  expect(
    seen.indexOf("message:Cancelled. Picks and the origin are unchanged.")
  ).toBeGreaterThan(stage)
})

test("reduced motion keeps the dim and stops the motion", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" })
  await openWave(page)
  await pushEvent(page, running("model", 0, 0))
  await expect(page.locator("[data-job-stage]")).toHaveText(
    "Loading picker model"
  )
  await allDimmed(page)
  const bar = await page
    .locator("[data-job-bar]")
    .evaluate((el) => parseFloat(getComputedStyle(el).transitionDuration))
  expect(bar).toBeLessThan(0.001)
  await expect(page.locator("[data-job-indeterminate]")).toHaveCSS(
    "animation-iteration-count",
    "1"
  )
})

// ------------------------------------------------------------- read heads

const WINDOW = { t0: 0, t1: 120 }
const SCOPE = { ...WINDOW, channels: [] }

/** Wave rows of four stations, NACB with two components, and a spectra row. */
const HEAD_ROWS: (string | FrameRow)[] = [
  "TW.NACB..BHZ",
  "TW.NACB..BHE",
  {
    label: "TW.NACB..BHN",
    mode: "xy",
    rate: 40,
    yMin: -1,
    yMax: 1,
    samples: [1, -40, 10, -20, 100, 0],
    xy: {
      kind: "spectra",
      x_min: 1,
      x_max: 100,
      y_min: -40,
      y_max: 0,
      x_log: true,
      x_label: "axis.frequency_hz",
      y_label: "axis.psd_counts",
      units: "counts",
      missing: [],
    },
  },
  "TW.SSLB..BHZ",
  "TW.YULB..BHZ",
  "TW.KMNB..BHZ",
  "IU.TATO.00.BHZ",
]

const REFUSED =
  "unsupported sample rate 10 Hz (need a finite rate of at least 20 Hz)"

async function openHeads(page: Page) {
  await openWave(page, { query: "&fixed&span=120" })
  await pushFrame(page, buildFrame({ t0: 0, t1: 120, rows: HEAD_ROWS }))
  await expect(page.locator("[data-row]")).toHaveCount(HEAD_ROWS.length)
}

async function headXs(page: Page, station: string): Promise<number[]> {
  const boxes = await page
    .locator(`${HEADS}[data-station='${station}']`)
    .evaluateAll((nodes) => nodes.map((node) => node.getBoundingClientRect().x))
  return boxes
}

async function expectHeadsAt(
  page: Page,
  plot: Box,
  station: string,
  t: number
) {
  const want = xAt(plot, WINDOW, t)
  await expect
    .poll(async () => {
      const xs = await headXs(page, station)
      return xs.length > 0 && xs.every((x) => Math.abs(x - want) <= 1)
    })
    .toBe(true)
}

async function dimSpans(page: Page, label: string) {
  return overlay(page, label)
    .locator("[data-read-dim]")
    .evaluateAll((nodes) =>
      nodes.map((node) => {
        const box = node.getBoundingClientRect()
        return { x: box.x, right: box.right }
      })
    )
}

test("read heads sit where the engine has read, on every row of that station", async ({
  page,
}) => {
  await openHeads(page)
  const plot = await plotBox(page)
  const rows = [
    readRow("TW.NACB", "running", 30),
    readRow("TW.SSLB", "done", 119.99),
    readRow("TW.YULB", "waiting"),
    readRow("TW.KMNB", "failed", null, REFUSED),
  ]
  await pushEvent(page, picking(2, 5, rows, { scope: SCOPE }))
  await expect(page.locator(PLOT)).toHaveAttribute("data-locked", "true")
  // One head per time row of the running station; none on its spectra row.
  await expect(page.locator(HEADS)).toHaveCount(2)
  await expect(
    overlay(page, "TW.NACB..BHN").locator("[data-read-head]")
  ).toHaveCount(0)
  await expectHeadsAt(page, plot, "TW.NACB", 30)
  const head = page.locator(HEADS).first()
  await expect(head).toHaveCSS("width", "1px")
  await expect(head).toHaveCSS("background-color", ACCENT)
  await expect(page.locator(CANVAS)).toHaveCSS("opacity", "1")

  const states: Record<string, string> = {
    "TW.NACB..BHZ": "running",
    "TW.NACB..BHE": "running",
    "TW.NACB..BHN": "running",
    "TW.SSLB..BHZ": "done",
    "TW.YULB..BHZ": "waiting",
    "TW.KMNB..BHZ": "failed",
    "IU.TATO.00.BHZ": "untouched",
  }
  for (const [label, state] of Object.entries(states)) {
    await expect(overlay(page, label)).toHaveAttribute("data-row-state", state)
  }
  // Read: bright up to t, dimmed after it.
  for (const label of ["TW.NACB..BHZ", "TW.NACB..BHE"]) {
    const spans = await dimSpans(page, label)
    expect(spans).toHaveLength(1)
    expect(
      Math.abs((spans[0]?.x ?? 0) - xAt(plot, WINDOW, 30))
    ).toBeLessThanOrEqual(1)
    expect(spans[0]?.right).toBeCloseTo(plot.x + plot.width, 0)
  }
  // Done and the spectra row are bright; waiting, failed and untouched are dimmed.
  for (const label of ["TW.SSLB..BHZ", "TW.NACB..BHN"]) {
    expect(await dimSpans(page, label)).toEqual([])
  }
  for (const label of ["TW.YULB..BHZ", "TW.KMNB..BHZ", "IU.TATO.00.BHZ"]) {
    const spans = await dimSpans(page, label)
    expect(spans).toHaveLength(1)
    expect(spans[0]?.x).toBeCloseTo(plot.x, 0)
    expect(spans[0]?.right).toBeCloseTo(plot.x + plot.width, 0)
  }
  const dim = overlay(page, "TW.YULB..BHZ").locator("[data-read-dim]")
  await expect(dim).toHaveCSS("opacity", "0.3")
  await expect(dim).toHaveCSS("background-color", "rgb(10, 12, 14)")
  // A failed station: its label in --danger, the error as tooltip.
  await expect(
    page.locator("[data-row='TW.KMNB..BHZ'] [data-row-station]")
  ).toHaveCSS("color", DANGER)
  await expect(page.locator("[data-row='TW.KMNB..BHZ']")).toHaveAttribute(
    "title",
    REFUSED
  )
  await expect(
    page.locator("[data-row='TW.YULB..BHZ'] [data-row-station]")
  ).not.toHaveCSS("color", DANGER)
  // Running without a position the row can draw: a spinner in the label.
  await expect(
    page.locator("[data-row='TW.NACB..BHN'] [data-spinner]")
  ).toBeVisible()
  await expect(
    page.locator("[data-row='TW.NACB..BHZ'] [data-spinner]")
  ).toHaveCount(0)

  mkdirSync(shots, { recursive: true })
  await page.screenshot({ path: `${shots}/read-heads-dark.png` })

  // Nothing moves until a notice moves it.
  const before = await headXs(page, "TW.NACB")
  await page.waitForTimeout(600)
  expect(await headXs(page, "TW.NACB")).toEqual(before)
  expect(
    await page
      .locator(HEADS)
      .evaluateAll((nodes) =>
        nodes.reduce((sum, node) => sum + node.getAnimations().length, 0)
      )
  ).toBe(0)
  await pushEvent(
    page,
    picking(2, 5, [readRow("TW.NACB", "running", 45), ...rows.slice(1)], {
      scope: SCOPE,
    })
  )
  await expectHeadsAt(page, plot, "TW.NACB", 45)
  // Another station starting does not move it; it gets a spinner, no head.
  await pushEvent(
    page,
    picking(
      2,
      5,
      [
        readRow("TW.NACB", "running", 45),
        readRow("TW.SSLB", "done", 119.99),
        readRow("TW.YULB", "running"),
        readRow("TW.KMNB", "failed", null, REFUSED),
      ],
      { scope: SCOPE }
    )
  )
  await expect(
    page.locator("[data-row='TW.YULB..BHZ'] [data-spinner]")
  ).toBeVisible()
  await expect(overlay(page, "TW.YULB..BHZ")).toHaveAttribute(
    "data-row-state",
    "running"
  )
  expect(await dimSpans(page, "TW.YULB..BHZ")).toEqual([])
  await expect(page.locator(HEADS)).toHaveCount(2)
  await expectHeadsAt(page, plot, "TW.NACB", 45)

  // Done: no head, nothing dimmed on its rows.
  await pushEvent(
    page,
    picking(3, 5, [readRow("TW.NACB", "done", 119.99), ...rows.slice(1)], {
      scope: SCOPE,
    })
  )
  await expect(page.locator(HEADS)).toHaveCount(0)
  for (const label of ["TW.NACB..BHZ", "TW.NACB..BHE"]) {
    await expect(overlay(page, label)).toHaveAttribute("data-row-state", "done")
    expect(await dimSpans(page, label)).toEqual([])
  }
  // A stage without station rows dims every row again; the end clears it all.
  await pushEvent(page, running("associating", 0, 0, { scope: SCOPE }))
  await expect(page.locator(`${PLOT} [data-row-state=untouched]`)).toHaveCount(
    HEAD_ROWS.length
  )
  await pushEvent(page, eventView({ scope: SCOPE }))
  await expect(page.locator(`${PLOT} [data-row-state]`)).toHaveCount(0)
  await expect(page.locator(HEADS)).toHaveCount(0)
  await expect(page.locator(CANVAS)).toHaveCSS("opacity", "1")
})

test("a head starts at scope.t0 and is drawn only inside the window", async ({
  page,
}) => {
  await openHeads(page)
  const plot = await plotBox(page)
  const scope = { t0: 30, t1: 90, channels: [] }
  await pushEvent(
    page,
    picking(0, 1, [readRow("TW.NACB", "running", 60)], { scope })
  )
  await expectHeadsAt(page, plot, "TW.NACB", 60)
  const spans = await dimSpans(page, "TW.NACB..BHZ")
  expect(spans).toHaveLength(2)
  expect(spans[0]?.x).toBeCloseTo(plot.x, 0)
  expect(
    Math.abs((spans[0]?.right ?? 0) - xAt(plot, WINDOW, 30))
  ).toBeLessThanOrEqual(1)
  expect(
    Math.abs((spans[1]?.x ?? 0) - xAt(plot, WINDOW, 60))
  ).toBeLessThanOrEqual(1)
  // Panned so the reported position is off to the right: no head is drawn,
  // and the shown part of the scope before it is bright.
  for (let click = 0; click < 6; click += 1) {
    const shown = await fixedWindow(page)
    if (shown.t1 < 60) {
      break
    }
    await page.locator("[data-pan=back]").click()
    await expect
      .poll(async () => (await fixedWindow(page)).t1)
      .toBeLessThan(shown.t1)
  }
  const shown = await fixedWindow(page)
  expect(shown.t1).toBeLessThan(60)
  await expect(page.locator(HEADS)).toHaveCount(0)
  // The view moved, so the overlay follows the traces at once (no slide).
  const panned = await dimSpans(page, "TW.NACB..BHZ")
  expect(panned).toHaveLength(1)
  expect(panned[0]?.x).toBeCloseTo(plot.x, 0)
  expect(
    Math.abs((panned[0]?.right ?? 0) - xAt(plot, shown, 30))
  ).toBeLessThanOrEqual(1)
  await expect(page.locator(HEADS)).toHaveCount(0)
})

test("read heads slide for 120 ms, and not at all under reduced motion", async ({
  page,
}) => {
  await openHeads(page)
  await pushEvent(
    page,
    picking(0, 1, [readRow("TW.NACB", "running", 30)], { scope: SCOPE })
  )
  const head = page.locator(HEADS).first()
  await expect(head).toHaveCSS("transition-duration", "0.12s")
  await expect(head).toHaveCSS("animation-name", "none")
  await page.emulateMedia({ reducedMotion: "reduce" })
  await expect
    .poll(async () =>
      head.evaluate((el) => {
        const style = getComputedStyle(el)
        return (
          style.transitionProperty === "none" ||
          parseFloat(style.transitionDuration) < 0.001
        )
      })
    )
    .toBe(true)
  const dims = overlay(page, "TW.NACB..BHZ").locator("[data-read-dim]")
  expect(
    await dims.evaluateAll((nodes) =>
      nodes.every((node) => {
        const style = getComputedStyle(node)
        return (
          style.transitionProperty === "none" ||
          parseFloat(style.transitionDuration) < 0.001
        )
      })
    )
  ).toBe(true)
})

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
] as const) {
  test(`job bar layout ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await openWave(page, {
      theme: item.theme,
      width: item.width,
      height: item.height,
    })
    await pushEvent(page, running("picking", 5, 8))
    await expect(page.locator("[data-job-count]")).toHaveText("5 / 8 stations")
    await barSettled(page)
    await page.locator("[data-row]").first().click()
    await expect(page.locator("[data-row-accent]")).toBeVisible()
    await page.screenshot({
      path: `${shots}/layout-${item.width}-${item.theme}.png`,
    })
    await assertWaveLayout(page)
  })
}

test("job bar screenshots in zh-TW", async ({ page }) => {
  mkdirSync(shots, { recursive: true })
  await openWave(page, { locale: "zh-TW" })
  const shotsFor: {
    stage: (typeof STAGES)[number]
    done: number
    total: number
  }[] = [
    { stage: "loading", done: 3, total: 8 },
    { stage: "model", done: 0, total: 0 },
    { stage: "picking", done: 5, total: 8 },
    { stage: "associating", done: 0, total: 0 },
    { stage: "locating", done: 0, total: 0 },
    { stage: "magnitudes", done: 0, total: 0 },
  ]
  for (const item of shotsFor) {
    await pushEvent(page, running(item.stage, item.done, item.total))
    await expect(page.locator("[data-job-stage]")).toHaveText(
      zhStage[item.stage]
    )
    if (item.stage === "loading") {
      await expect(page.locator("[data-job-count]")).toHaveText("3 / 8 頻道")
    }
    if (item.stage === "picking") {
      await expect(page.locator("[data-job-count]")).toHaveText("5 / 8 站")
    }
    await expect(page.locator("[data-job-cancel]")).toHaveText("取消")
    await barSettled(page)
    await page.screenshot({ path: `${shots}/${item.stage}-zh-dark.png` })
  }
  await assertWaveLayout(page)
  await pushEvent(page, eventView({ message: cancelled }))
  await expect(page.locator("[data-job-message]")).toHaveText(
    "已取消，挑選與震源沒有變更"
  )
  await barSettled(page)
  await page.screenshot({ path: `${shots}/message-zh-dark.png` })
  expect(await shownWindow(page)).toEqual({ kind: "live", span_s: 600 })
})
