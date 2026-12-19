import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import type { MockEngine } from "../src/engine/client.ts"
import { blockExternal, setClock } from "./helpers-event.ts"
import { storeSettings } from "./helpers-prefs.ts"
import {
  buildFrame,
  encodeFrame,
  eventView,
  openWave,
  origin,
  pick,
  pushEvent,
  pushFrame,
  toolbarControl,
  type FrameRow,
} from "./helpers-wave.ts"

/**
 * Pictures of the wave pane's rows, a spectrogram row and the helicorder, to
 * look at before a chart change is done (docs/CHARTS.md section 6); there are
 * no pixel assertions. The wave pane is the manual window on a synthetic
 * local event: four traces with picks and theoretical arrivals, one
 * spectrogram row, a band-pass filter, over a 2-minute window that crosses
 * local midnight (the date is written under the first tick and again at the
 * crossing). The helicorder is its own window on 48 lines of 15 minutes.
 * The row labels are shot again at compact's shortest rows, with long
 * station codes, and at spacious. Two layout checks ride along: every scale
 * shows whole with its unit, and the spectrogram's turned title keeps clear
 * of its tick labels.
 */

const SHOTS = `${process.env.QN_SHOTS_DIR ?? "test-results"}/wave-charts`

const THEMES = ["dark", "light"] as const
type Theme = (typeof THEMES)[number]

const LOCALE = "zh-TW"
const TAIPEI_S = 8 * 3600

/** Two frames: a resize or a click has been laid out and every canvas redrawn. */
async function settle(page: Page) {
  await page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        requestAnimationFrame(() => requestAnimationFrame(() => resolve()))
      })
  )
}

/** A repeatable noise in [0, 1). */
function noise(a: number, b: number): number {
  const x = Math.sin(a * 12.9898 + b * 78.233) * 43758.5453
  return x - Math.floor(x)
}

function pad(value: number): string {
  return String(value).padStart(2, "0")
}

/** `HH:MM:SS` in Taipei, the engine's wave-pane tick label. */
function clockLabel(epoch: number): string {
  const sod = (((epoch + TAIPEI_S) % 86400) + 86400) % 86400
  return `${pad(Math.floor(sod / 3600))}:${pad(Math.floor((sod % 3600) / 60))}:${pad(Math.floor(sod % 60))}`
}

// ------------------------------------------------------------- wave pane

/** 23:59:00 Taipei: the 2-minute window crosses local midnight. */
const T0 = 1_800_028_740
const SPAN = 120
const T1 = T0 + SPAN
const COLS = 600
const ORIGIN_T = T0 + 30

const TRACES = [
  { label: "TW.KMNB..BHZ", peak: 3500, p: 38, s: 47 },
  { label: "TW.NACB..BHZ", peak: 2600, p: 41, s: 52 },
  { label: "TW.SSLB..BHZ", peak: 4200, p: 44, s: 57 },
  { label: "TW.TPUB..BHZ", peak: 1800, p: 48, s: 64 },
] as const
const SPECTRO = "TW.YHNB..BHZ"

/** Min/max columns of a local event: noise, then the P and S codas. */
function eventColumns(index: number, peak: number, p: number, s: number) {
  const dt = SPAN / COLS
  const out: number[] = []
  for (let col = 0; col < COLS; col += 1) {
    const t = (col + 0.5) * dt
    const pEnv = t >= p ? 0.4 * peak * Math.exp(-(t - p) / 5) : 0
    const sEnv = t >= s ? 0.9 * peak * Math.exp(-(t - s) / 9) : 0
    const floor = 0.03 * peak
    const amp =
      (floor + pEnv + sEnv) * (0.45 + 0.55 * noise(col, index + 1)) +
      floor * noise(index, col)
    const mid = 0.08 * peak * Math.sin(col / 23 + index)
    out.push(mid - amp, mid + amp)
  }
  return out
}

const BINS = 32
const F_MAX = 10
const DB_MIN = 30
const DB_MAX = 110

/** dB cells, column-major from 0 Hz: a falling noise floor and the event. */
function spectroCells(): number[] {
  const out: number[] = []
  for (let col = 0; col < SPAN; col += 1) {
    for (let bin = 0; bin < BINS; bin += 1) {
      const f = (bin / (BINS - 1)) * F_MAX
      const floor = 62 - 2.2 * f + 6 * noise(col, bin)
      const p = col >= 51 ? 34 * Math.exp(-(col - 51) / 6) : 0
      const s = col >= 66 ? 44 * Math.exp(-(col - 66) / 12) : 0
      const band = Math.exp(-((f - 3.5) ** 2) / 6)
      out.push(Math.min(DB_MAX, floor + (p + s) * band))
    }
  }
  return out
}

function waveFrame(): Buffer {
  const rows: FrameRow[] = TRACES.map((trace, index) => {
    const limit = Math.round((trace.peak * 1.1) / 100) * 100
    return {
      label: trace.label,
      samples: eventColumns(index, trace.peak, trace.p, trace.s),
      yMin: -limit,
      yMax: limit,
      // The theoretical times sit a little off the picks, as they do.
      arrivals: [
        { phase: "P", time: T0 + trace.p + 0.6 },
        { phase: "S", time: T0 + trace.s - 0.9 },
      ],
    }
  })
  rows.push({
    label: SPECTRO,
    mode: "spectrogram",
    samples: spectroCells(),
    count: (SPAN * BINS) / 2,
    yMin: DB_MIN,
    yMax: DB_MAX,
    arrivals: [
      { phase: "P", time: T0 + 51.4 },
      { phase: "S", time: T0 + 65.3 },
    ],
    grid: {
      k0: T0,
      dt: 1,
      cols: SPAN,
      bins: BINS,
      f_max: F_MAX,
      db_min: DB_MIN,
      db_max: DB_MAX,
      has_payload: true,
      freq_ticks: [2, 4, 6, 8, 10].map((f) => ({ f, label: String(f) })),
    },
  })
  const ticks = []
  for (let t = T0; t <= T1; t += 2) {
    const major = (t - T0) % 10 === 0
    ticks.push({ t, major, label: major ? clockLabel(t) : null })
  }
  return buildFrame({ t0: T0, t1: T1, cols: COLS, rows, ticks })
}

async function openWaveCharts(page: Page, theme: Theme) {
  await openWave(page, {
    theme,
    locale: LOCALE,
    width: 1600,
    height: 1000,
    query: `&fixed&span=${SPAN}`,
    manual: {
      t0: T0,
      t1: T1,
      channels: [...TRACES.map((trace) => trace.label), SPECTRO],
    },
  })
  await pushFrame(page, waveFrame())
  await expect(page.locator("[data-row]")).toHaveCount(TRACES.length + 1)
  // Picks on three stations, the S on two; TPUB has the theoretical marks
  // only.
  await pushEvent(
    page,
    eventView({
      origin: origin({ time: ORIGIN_T }),
      picks: [
        pick("TW.KMNB..BHZ", "P", T0 + 38),
        pick("TW.KMNB..BHZ", "S", T0 + 47),
        pick("TW.NACB..BHZ", "P", T0 + 41),
        pick("TW.NACB..BHZ", "S", T0 + 52),
        pick("TW.SSLB..BHZ", "P", T0 + 44),
      ],
    })
  )
  await expect(page.locator("[data-arrival]").first()).toBeVisible()
  // Band-pass 1–10 Hz, so the chip says what the rows show.
  const trigger = await toolbarControl(page, "[data-filter-trigger]")
  await trigger.click()
  await page.locator('[data-filter="帶通 1–10 Hz"]').click()
  await expect(page.locator("[data-filter-chip=bandpass]")).toBeVisible()
  await page.mouse.move(2, 2)
  await page.evaluate(() => document.fonts.ready.then(() => undefined))
  await settle(page)
}

// ------------------------------------------------------------ helicorder

const START = 1_699_999_200
const LINE_S = 900
const LINES = 48
const HELI_COLS = 240
const NOW_LINE = 47
const NOW_OFFSET = 300
const NOW = START + NOW_LINE * LINE_S + NOW_OFFSET
const HALF = 1200
const EVENT_LINE = 40

function lineLabel(index: number): string {
  const at = new Date((START + index * LINE_S + TAIPEI_S) * 1000)
  const time = `${pad(at.getUTCHours())}:${pad(at.getUTCMinutes())}`
  return index === 0
    ? `${pad(at.getUTCMonth() + 1)}-${pad(at.getUTCDate())} ${time}`
    : time
}

/** 48 lines of noise, an event on line 40 that clips, and a gap on line 3. */
function heliFrame(): Buffer {
  const lines = Array.from({ length: LINES }, (_, i) => START + i * LINE_S)
  const samples: number[] = []
  for (let line = 0; line < LINES; line += 1) {
    for (let col = 0; col < HELI_COLS; col += 1) {
      if (line > NOW_LINE || (line === NOW_LINE && col > HELI_COLS / 3)) {
        samples.push(Number.NaN, Number.NaN)
        continue
      }
      const x = col / HELI_COLS
      let amp = HALF * (0.18 + 0.22 * noise(line, col))
      if (line === EVENT_LINE && x > 0.42) {
        amp += 3.4 * HALF * Math.exp(-(x - 0.42) * 14)
      }
      // The engine clips a line at three times its half-height.
      amp = Math.min(amp, 3 * HALF)
      const mid = 0.1 * HALF * Math.sin(x * 40 + line)
      samples.push(mid - amp, mid + amp)
    }
  }
  const rows = lines.map((_, index) => ({
    label: lineLabel(index),
    rate: 100,
    y_min: -HALF,
    y_max: HALF,
    latency_s: null,
    mode: "columns",
    count: HELI_COLS,
    coverage: index === 3 ? [{ state: "empty", t0: 520, t1: 640 }] : [],
  }))
  const ticks = Array.from({ length: LINE_S / 60 }, (_, minute) => ({
    t: minute * 60,
    major: true,
    label: String(minute),
  }))
  return encodeFrame(
    {
      viewport: "helicorder",
      now: NOW,
      t0: 0,
      t1: LINE_S,
      dt: LINE_S / HELI_COLS,
      k0: 0,
      rows,
      ticks,
      helicorder: {
        line_s: LINE_S,
        lines,
        now_line: NOW_LINE,
        now_offset_s: NOW_OFFSET,
        half: HALF,
      },
    },
    samples
  )
}

async function openHelicorder(page: Page, theme: Theme) {
  await blockExternal(page)
  await page.setViewportSize({ width: 1600, height: 1000 })
  const query = [
    `theme=${theme}`,
    `locale=${LOCALE}`,
    "frame=live",
    "readback=1",
    "mode=helicorder",
    "nslc=TW.KMNB..BHZ",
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
  await setClock(page, NOW)
  await pushFrame(page, heliFrame())
  await expect(page.locator("[data-heli]")).not.toHaveAttribute(
    "data-arrived",
    "0"
  )
  await expect(page.locator("[data-heli] [data-plot]")).toBeVisible()
  await page.locator("[data-heli-filter]").click()
  await page.locator('[data-heli-filter-item="帶通 1–10 Hz"]').click()
  await expect(page.locator("[data-heli-filter]")).toHaveText("帶通 1–10 Hz")
  await expect(page.locator("[data-heli-header]")).toBeVisible()
  await page.mouse.move(2, 2)
  await page.evaluate(() => document.fonts.ready.then(() => undefined))
  await settle(page)
}

// ---------------------------------------------------------------- checks

/** Every row's scale reads whole, unit included, inside its label. */
async function expectScalesWhole(page: Page) {
  const scales = await page.locator("[data-row-scale]").evaluateAll((nodes) =>
    nodes.map((node) => {
      const label = node.closest("[data-row]")
      const own = node.getBoundingClientRect()
      const box = label?.getBoundingClientRect()
      return {
        text: node.textContent ?? "",
        cut: node.scrollWidth - node.clientWidth,
        inside:
          box !== undefined &&
          own.left >= box.left - 0.5 &&
          own.right <= box.right + 0.5 &&
          own.top >= box.top - 0.5 &&
          own.bottom <= box.bottom + 0.5,
      }
    })
  )
  expect(scales.length).toBeGreaterThan(0)
  for (const scale of scales) {
    expect(scale.text).toMatch(/^±\S+ counts$/)
    expect(scale.cut, scale.text).toBeLessThanOrEqual(0)
    expect(scale.inside, scale.text).toBe(true)
  }
}

/** The spectrogram's turned title, when shown, is clear of its tick labels. */
async function expectFreqTitleClear(page: Page) {
  const title = page.locator("[data-freq-title]")
  if ((await title.count()) === 0) {
    return
  }
  const box = await title.first().boundingBox()
  const lefts = await page
    .locator("[data-freq]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getBoundingClientRect().left)
    )
  expect(box).not.toBeNull()
  expect(Math.min(...lefts)).toBeGreaterThanOrEqual(
    (box?.x ?? 0) + (box?.width ?? 0) + 2
  )
}

// ----------------------------------------------------------------- shots

for (const theme of THEMES) {
  test(`wave pane rows, picks, arrivals and a spectrogram (${theme})`, async ({
    page,
  }) => {
    mkdirSync(SHOTS, { recursive: true })
    await openWaveCharts(page, theme)
    await expectScalesWhole(page)
    await expectFreqTitleClear(page)
    await page.screenshot({ path: `${SHOTS}/wave-${theme}.png` })
    await page
      .locator("[data-pane=wave]")
      .screenshot({ path: `${SHOTS}/wave-pane-${theme}.png` })
  })

  test(`helicorder (${theme})`, async ({ page }) => {
    mkdirSync(SHOTS, { recursive: true })
    await openHelicorder(page, theme)
    await page.screenshot({ path: `${SHOTS}/helicorder-${theme}.png` })
  })
}

/** Long station codes (five letters, a location code) among the traces. */
const LONG_CODES = [
  "TW.WTP01..HLZ",
  "AM.R7B2C.00.EHZ",
  "TW.KMNB..BHZ",
  "TW.NACB..BHZ",
  "TW.SSLB..BHZ",
  "TW.TPUB..BHZ",
  "TW.TWGB..BHZ",
  "TW.YHNB..BHZ",
  "TW.YULB..BHZ",
  "IU.TATO.00.BHZ",
  "TW.ELDB..HHZ",
  "TW.SML01..HHZ",
]

test("row labels at compact's shortest rows and at spacious, long station codes", async ({
  page,
}) => {
  mkdirSync(SHOTS, { recursive: true })
  // Twelve rows in 640 px: each at compact's 48 px minimum, the pane
  // scrolling. No station metadata, so every row also says it has no
  // coordinates.
  await openWave(page, {
    locale: LOCALE,
    width: 1280,
    height: 640,
    query: `&fixed&span=${SPAN}`,
    manual: { t0: T0, t1: T1, channels: LONG_CODES },
  })
  await pushFrame(
    page,
    buildFrame({
      t0: T0,
      t1: T1,
      cols: COLS,
      rows: LONG_CODES.map((label, index) => {
        const trace = TRACES[index % TRACES.length] ?? TRACES[0]
        const limit = Math.round((trace.peak * 1.1) / 100) * 100
        return {
          label,
          samples: eventColumns(index, trace.peak, trace.p, trace.s),
          yMin: -limit,
          yMax: limit,
        }
      }),
    })
  )
  await expect(page.locator("[data-row]")).toHaveCount(LONG_CODES.length)
  await page.evaluate(() => document.fonts.ready.then(() => undefined))
  await settle(page)
  // Too short for a third line: the scale follows the state's icon.
  await expect(
    page.locator("[data-row-reason][data-icon-only=true]").first()
  ).toBeVisible()
  await expectScalesWhole(page)
  await page.screenshot({ path: `${SHOTS}/labels-compact-min.png` })

  for (const density of ["standard", "spacious"] as const) {
    await storeSettings(page, {
      type: "set",
      section: "display",
      patch: { density },
    })
    await expect(page.locator("html")).toHaveAttribute("data-density", density)
    await settle(page)
    // Every density's shortest row has room for the scale's own line.
    await expect(page.locator("[data-row-reason][data-icon-only]")).toHaveCount(
      0
    )
    await expectScalesWhole(page)
    await page.screenshot({ path: `${SHOTS}/labels-${density}.png` })
  }
})
