import { mkdirSync, readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, test, type Page } from "@playwright/test"

import { decodeFrame } from "../src/engine/frame.ts"
import { assertLayout } from "./overlap.ts"

/** Per row, held intervals as fractions of the recorded 120 s window. */
const liveHeld = (() => {
  const file = readFileSync(
    resolve(dirname(fileURLToPath(import.meta.url)), "fixtures/live-120s.bin")
  )
  const frame = decodeFrame(file)
  const span = frame.t1 - frame.t0
  return frame.rows.map((row) => {
    const ranges: number[] = []
    for (const coverage of row.coverage) {
      if (coverage.state !== "held" || !(coverage.t1 > coverage.t0)) {
        continue
      }
      const start = Math.max(0, (coverage.t0 - frame.t0) / span)
      const end = Math.min(1, (coverage.t1 - frame.t0) / span)
      if (end > start) {
        ranges.push(start, end)
      }
    }
    return ranges
  })
})()

const shots =
  `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-m3a`

const cases = [
  { width: 1280, height: 800, theme: "dark", locale: "zh-TW" },
  { width: 1280, height: 800, theme: "light", locale: "zh-TW" },
  { width: 1280, height: 800, theme: "dark", locale: "en" },
  { width: 1280, height: 800, theme: "light", locale: "en" },
  { width: 1920, height: 1080, theme: "dark", locale: "zh-TW" },
  { width: 1920, height: 1080, theme: "light", locale: "zh-TW" },
  { width: 1920, height: 1080, theme: "dark", locale: "en" },
  { width: 1920, height: 1080, theme: "light", locale: "en" },
]

/** Tick labels sit in the strip under the plot, clear of every row band. */
async function assertAxisClearOfRows(page: Page) {
  const problems = await page.evaluate(() => {
    const plot = document.querySelector("[data-plot]")
    if (!(plot instanceof HTMLElement)) {
      return ["missing plot"]
    }
    const plotRect = plot.getBoundingClientRect()
    const rows = Math.max(1, document.querySelectorAll("[data-row]").length)
    const rowHeight = plotRect.height / rows
    const found: string[] = []
    for (const label of document.querySelectorAll<HTMLElement>("[data-tick]")) {
      const rect = label.getBoundingClientRect()
      if (rect.width < 1 || rect.height < 1) {
        continue
      }
      for (let i = 0; i < rows; i += 1) {
        const top = plotRect.top + i * rowHeight
        const bottom = top + rowHeight
        const x =
          Math.min(rect.right, plotRect.right) -
          Math.max(rect.left, plotRect.left)
        const y = Math.min(rect.bottom, bottom) - Math.max(rect.top, top)
        if (x > 1 && y > 1) {
          found.push(
            `tick ${label.textContent?.trim() ?? ""} overlaps row ${i}`
          )
        }
      }
    }
    return found
  })
  expect(problems).toEqual([])
}

/** A coverage caption is omitted unless its box sits fully inside the plot. */
async function assertCoverageLabelsInsidePlot(page: Page) {
  const problems = await page.evaluate(() => {
    const plot = document.querySelector("[data-plot]")
    if (!(plot instanceof HTMLElement)) {
      return ["missing plot"]
    }
    const plotRect = plot.getBoundingClientRect()
    const found: string[] = []
    for (const label of document.querySelectorAll<HTMLElement>(
      "[data-coverage-label]"
    )) {
      const rect = label.getBoundingClientRect()
      if (rect.width < 1 || rect.height < 1) {
        continue
      }
      if (
        rect.left < plotRect.left - 1 ||
        rect.right > plotRect.right + 1 ||
        rect.top < plotRect.top - 1 ||
        rect.bottom > plotRect.bottom + 1
      ) {
        found.push(`coverage ${label.textContent?.trim() ?? ""} outside plot`)
      }
    }
    return found
  })
  expect(problems).toEqual([])
}

/** Trace ink from the preserved WebGL bitmap. Coverage hatch stays under alpha 128. */
async function assertWaveInk(page: Page) {
  await expect
    .poll(
      async () => {
        return page.evaluate(() => {
          const gl = (window as unknown as { __QN_GL?: WebGL2RenderingContext })
            .__QN_GL
          const canvas = gl?.canvas
          if (!gl || !(canvas instanceof HTMLCanvasElement)) {
            return "no gl"
          }
          const width = canvas.width
          const height = canvas.height
          if (width < 2 || height < 2) {
            return "empty canvas"
          }
          const pixels = new Uint8Array(width * height * 4)
          gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
          const rows = document.querySelectorAll("[data-row]").length
          const bands = rows > 0 ? rows : 8
          const rowHeight = Math.floor(height / bands)
          if (rowHeight < 4) {
            return "short rows"
          }
          const problems: string[] = []
          for (let row = 0; row < bands; row += 1) {
            const y0 = height - (row + 1) * rowHeight + 2
            const y1 = height - row * rowHeight - 2
            const band = y1 - y0
            let ink = 0
            let run = 0
            let widest = 0
            for (let x = 1; x < width - 1; x += 1) {
              let lit = 0
              for (let y = y0; y < y1; y += 1) {
                if (pixels[(y * width + x) * 4 + 3] > 128) {
                  lit += 1
                }
              }
              if (lit > 0) {
                ink += 1
              }
              if (lit > band * 0.7) {
                run += 1
                widest = Math.max(widest, run)
              } else {
                run = 0
              }
            }
            const plot = width - 2
            if (ink < plot * 0.5) {
              problems.push(`row ${row} ink ${ink}/${plot}`)
            }
            if (widest > 8) {
              problems.push(`row ${row} block ${widest}px`)
            }
          }
          return problems.length === 0 ? "ok" : problems.join("; ")
        })
      },
      { timeout: 15_000 }
    )
    .toBe("ok")
}

/**
 * Light-theme trace ink from the same WebGL readback as `assertWaveInk`.
 * Adjacent columns that both have ink must meet vertically, and every column
 * in a held span must have ink.
 */
async function assertTraceContinuity(page: Page, held: number[][]) {
  await expect
    .poll(
      async () => {
        return page.evaluate((ranges) => {
          const gl = (window as unknown as { __QN_GL?: WebGL2RenderingContext })
            .__QN_GL
          const canvas = gl?.canvas
          if (!gl || !(canvas instanceof HTMLCanvasElement)) {
            return "no gl"
          }
          const width = canvas.width
          const height = canvas.height
          if (width < 2 || height < 2) {
            return "empty canvas"
          }
          const pixels = new Uint8Array(width * height * 4)
          gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
          const bands = ranges.length
          const rowHeight = Math.floor(height / bands)
          if (rowHeight < 4) {
            return "short rows"
          }
          const problems: string[] = []
          const dark = (x: number, y: number) => {
            const offset = (y * width + x) * 4
            return (
              pixels[offset + 3] > 128 &&
              pixels[offset] + pixels[offset + 1] + pixels[offset + 2] < 400
            )
          }
          for (let row = 0; row < bands; row += 1) {
            const y0 = height - (row + 1) * rowHeight
            const y1 = height - row * rowHeight
            const extent: ({ lo: number; hi: number } | null)[] = []
            for (let x = 0; x < width; x += 1) {
              let lo = y1
              let hi = y0 - 1
              for (let y = y0; y < y1; y += 1) {
                if (!dark(x, y)) {
                  continue
                }
                if (y < lo) {
                  lo = y
                }
                if (y > hi) {
                  hi = y
                }
              }
              extent.push(lo <= hi ? { lo, hi } : null)
            }
            for (let x = 1; x < width - 1; x += 1) {
              const left = extent[x]
              const right = extent[x + 1]
              if (!left || !right) {
                continue
              }
              const gap = Math.max(left.lo - right.hi, right.lo - left.hi)
              if (gap > 1) {
                problems.push(`row ${row} x ${x} vertical gap ${gap}px`)
              }
            }
            const span = ranges[row] ?? []
            for (let i = 0; i < span.length; i += 2) {
              const x0 = Math.max(1, Math.ceil(span[i] * width))
              const x1 = Math.min(
                width - 2,
                Math.floor(span[i + 1] * width) - 1
              )
              for (let x = x0; x <= x1; x += 1) {
                if (extent[x]) {
                  continue
                }
                const prev = extent[x - 1]
                const next = extent[x + 1]
                const seam =
                  prev &&
                  next &&
                  Math.max(prev.lo - next.hi, next.lo - prev.hi) <= 1
                if (!seam) {
                  problems.push(`row ${row} x ${x} held column has no ink`)
                }
              }
            }
          }
          if (problems.length === 0) {
            return "ok"
          }
          return problems.slice(0, 6).join("; ")
        }, held)
      },
      { timeout: 15_000 }
    )
    .toBe("ok")
}

for (const item of cases) {
  test(`shell ${item.width} ${item.theme} ${item.locale}`, async ({ page }) => {
    await page.setViewportSize({ width: item.width, height: item.height })
    await page.goto(
      `/harness.html?theme=${item.theme}&locale=${item.locale}&frame=live&fixed=1&readback=1`
    )
    await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
    await assertLayout(page)
    await assertAxisClearOfRows(page)
    await assertCoverageLabelsInsidePlot(page)
    await assertWaveInk(page)
    await page.screenshot({
      path: `${shots}/${item.width}-${item.theme}-${item.locale}.png`,
    })
  })
}

test("3h frame is a waveform, not columns", async ({ page }) => {
  await page.setViewportSize({ width: 1920, height: 1080 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=3h&span=10800&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await assertLayout(page)
  await assertAxisClearOfRows(page)
  await assertCoverageLabelsInsidePlot(page)
  await assertWaveInk(page)
  await page.screenshot({ path: `${shots}/1920-dark-en-3h.png` })
})

test("live 120s light traces are continuous", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=light&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await assertTraceContinuity(page, liveHeld)
})

/** Header JSON plus the original sample payload, with marks on row 0. */
function withRowMarks(file: Buffer): Buffer {
  const view = new DataView(file.buffer, file.byteOffset, file.byteLength)
  const jsonLen = view.getUint32(8, true)
  const json = JSON.parse(file.subarray(12, 12 + jsonLen).toString("utf8")) as {
    t0: number
    rows: Record<string, unknown>[]
  }
  json.rows[0].picks = [
    { phase: "P", time: json.t0 + 20, polarity: "up", weight: 1 },
    { phase: "S", time: json.t0 + 40, polarity: "down", weight: 1 },
  ]
  json.rows[0].arrivals = [
    { phase: "P", time: json.t0 + 30 },
    { phase: "S", time: json.t0 + 70 },
  ]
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

test("picks and arrivals sit in the first row", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=light&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  const file = readFileSync(
    resolve(dirname(fileURLToPath(import.meta.url)), "fixtures/live-120s.bin")
  )
  const payload = withRowMarks(file).toString("base64")
  await page.evaluate((encoded) => {
    const binary = atob(encoded)
    const bytes = new Uint8Array(binary.length)
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i)
    }
    window.__QN_ENGINE?.pushFrame(bytes.buffer)
  }, payload)
  await expect(page.locator("[data-pick='P']")).toHaveCount(1)
  await expect(page.locator("[data-pick='S']")).toHaveCount(1)
  await expect(page.locator("[data-arrival='P']")).toHaveCount(1)
  await expect(page.locator("[data-arrival='S']")).toHaveCount(1)
  const problems = await page.evaluate(() => {
    const plot = document.querySelector("[data-plot]")
    if (!(plot instanceof HTMLElement)) {
      return ["missing plot"]
    }
    const rows = Math.max(1, document.querySelectorAll("[data-row]").length)
    const plotRect = plot.getBoundingClientRect()
    const bandBottom = plotRect.top + plotRect.height / rows
    const found: string[] = []
    for (const mark of document.querySelectorAll<HTMLElement>(
      "[data-pick], [data-arrival]"
    )) {
      const rect = mark.getBoundingClientRect()
      if (
        rect.top < plotRect.top - 1 ||
        rect.bottom > bandBottom + 1 ||
        rect.left < plotRect.left - 1 ||
        rect.right > plotRect.right + 1 ||
        rect.height < 1
      ) {
        found.push(
          `${mark.dataset.pick ? "pick" : "arrival"} ${
            mark.dataset.pick ?? mark.dataset.arrival ?? ""
          } outside row 0`
        )
      }
    }
    return found
  })
  expect(problems).toEqual([])
})

test("analyze freezes the visible window", async ({ page }) => {
  const file = readFileSync(
    resolve(dirname(fileURLToPath(import.meta.url)), "fixtures/live-120s.bin")
  )
  const frame = decodeFrame(file)
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await page.getByRole("button", { name: "Analyze", exact: true }).click()
  const sent = await page.evaluate(() => {
    const engine = window.__QN_ENGINE
    const command = engine?.events.find(
      (item) => item.type === "analyze_window"
    )
    if (!command || command.type !== "analyze_window") {
      return null
    }
    return {
      channels: command.channels.length,
      t0: command.t0,
      t1: command.t1,
    }
  })
  expect(sent?.channels).toBe(8)
  expect(sent?.t0).toBeCloseTo(frame.t0, 3)
  expect(sent?.t1).toBeCloseTo(frame.t1, 3)

  const frozen = { t0: 1_700_000_000, t1: 1_700_000_090 }
  await page.evaluate((windowSpan) => {
    window.__QN_ENGINE?.pushEvent({
      type: "event",
      event: {
        mode: "analyze",
        window: windowSpan,
        channels: [],
        picks: [],
        origin: null,
        magnitudes: [],
        start: null,
        prerequisites: { locate: null, autopick: null, magnitudes: null },
        pending: null,
        message: null,
        rejected: null,
        associated: null,
        tables: {
          requested: 0,
          ready: 0,
          pending: 0,
          building: 0,
          failed: 0,
        },
        fallback_1d: false,
      },
    })
  }, frozen)
  await expect(
    page.getByRole("button", { name: "Analyze", exact: true })
  ).toHaveAttribute("aria-pressed", "true")
  await expect(page.getByRole("button", { name: "Back to live" })).toHaveCount(0)
  await expect(page.getByText("Live", { exact: true })).toHaveCount(0)
  await expect
    .poll(
      async () => {
        return page.evaluate(() => {
          const spec = window.__QN_ENGINE?.viewports.get("main")
          return spec?.window ?? null
        })
      },
      { timeout: 15_000 }
    )
    .toEqual({ kind: "fixed", t0: frozen.t0, t1: frozen.t1 })

  await page.getByRole("button", { name: "Monitor", exact: true }).click()
  await expect
    .poll(async () => {
      return page.evaluate(() =>
        window.__QN_ENGINE?.events.some((item) => item.type === "close_event")
      )
    })
    .toBe(true)
})

async function openInspector(
  page: Page,
  options: {
    message?: { key: string; args: Record<string, string> } | null
    locate?: { key: string; args: Record<string, string> } | null
  } = {}
) {
  await page.evaluate((options) => {
    window.__QN_ENGINE?.pushEvent({
      type: "event",
      event: {
        mode: "analyze",
        window: { t0: 1_700_000_000, t1: 1_700_000_120 },
        channels: [],
        picks: [],
        origin: null,
        magnitudes: [],
        start: null,
        prerequisites: {
          locate: options.locate ?? null,
          autopick: null,
          magnitudes: null,
        },
        pending: null,
        message: options.message ?? null,
        rejected: null,
        associated: null,
        tables: {
          requested: 0,
          ready: 0,
          pending: 0,
          building: 0,
          failed: 0,
        },
        fallback_1d: false,
      },
    })
  }, options)
  await expect(page.locator("[data-inspector]")).toBeVisible()
}

async function assertInspectorInside(page: Page) {
  const problems = await page.evaluate(() => {
    const inspector = document.querySelector("[data-inspector]")
    if (!(inspector instanceof HTMLElement)) {
      return ["missing inspector"]
    }
    const box = inspector.getBoundingClientRect()
    const found: string[] = []
    for (const label of inspector.querySelectorAll<HTMLElement>(
      "h2, h3, p, button, span, [data-event-message]"
    )) {
      const rect = label.getBoundingClientRect()
      if (rect.width < 1 || rect.height < 1) {
        continue
      }
      if (
        rect.left < box.left - 1 ||
        rect.right > box.right + 1 ||
        rect.top < box.top - 1 ||
        rect.bottom > box.bottom + 1
      ) {
        found.push(`outside ${label.textContent?.trim().slice(0, 40)}`)
      }
    }
    const waves = [...document.querySelectorAll("button")].find(
      (button) => button.textContent?.trim() === "Waves"
    )
    const toolbar = waves?.parentElement
    if (!toolbar) {
      found.push("missing toolbar")
    } else {
      const bar = toolbar.getBoundingClientRect()
      const x = Math.min(bar.right, box.right) - Math.max(bar.left, box.left)
      const y = Math.min(bar.bottom, box.bottom) - Math.max(bar.top, box.top)
      if (x > 1 && y > 1) {
        found.push("toolbar intersects inspector")
      }
    }
    return found
  })
  expect(problems).toEqual([])
}

for (const width of [1280, 1920]) {
  test(`inspector fits the wave view at ${width}`, async ({ page }) => {
    await page.setViewportSize({ width, height: width === 1280 ? 800 : 1080 })
    await page.goto(
      "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
    )
    await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
    await openInspector(page, {
      message: { key: "event.loading", args: {} },
    })
    await assertInspectorInside(page)
  })
}

test("a blocked locate button shows the translated reason", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await openInspector(page, {
    locate: { key: "event.need_picks", args: { picks: "1", stations: "2" } },
  })
  await page.locator("[data-step-header=locate]").click()
  const locate = page.getByRole("button", { name: "Locate", exact: true })
  await expect(locate).toBeDisabled()
  await expect(locate.locator("..")).toHaveAttribute(
    "title",
    "Locating needs at least 4 picks on 3 stations (now 1 picks on 2)"
  )
})

test("inspector auto-pick and close send engine commands", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await openInspector(page)
  await page.getByRole("button", { name: "Auto-pick", exact: true }).click()
  await page.getByRole("button", { name: "Close event" }).click()
  const sent = await page.evaluate(() =>
    window.__QN_ENGINE?.events.map((item) =>
      item.type === "auto_pick" ? `auto_pick:${item.method}` : item.type
    )
  )
  expect(sent).toEqual(["auto_pick:phasenet", "close_event"])
})

test("the top bar has no command palette", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await expect(page.getByText("Type a command…")).toHaveCount(0)
  await expect(page.locator("[data-modal=palette]")).toHaveCount(0)
  await expect(
    page.getByRole("button", { name: "Settings", exact: true })
  ).toHaveCount(1)
  await expect(
    page.getByRole("button", { name: "Analyze", exact: true })
  ).toHaveAttribute(
    "title",
    "Analyze the time on screen, or hold Shift and drag on the waves to choose a range"
  )
  await expect(page.locator("[data-panel=stations]")).toBeVisible()
  await expect(page.getByRole("button", { name: "About", exact: true })).toHaveCount(
    0
  )
  await page.keyboard.press("Control+k")
  await page.keyboard.press("Meta+k")
  await expect(page.locator("[data-panel=stations]")).toBeVisible()
  await expect(page.locator("[data-overlay=modal]")).toHaveCount(0)
  await expect(
    page.getByRole("button", { name: "Settings", exact: true })
  ).toHaveCount(1)
  await page.getByRole("button", { name: "Settings", exact: true }).click()
  await expect(page.locator("[data-overlay=modal]")).toHaveCount(1)
  await expect(page.locator("[data-modal=settings]")).toBeVisible()
  await expect(page.locator("[data-modal=about]")).toHaveCount(0)
  await expect(page.locator("[data-modal=settings]")).toContainText(
    "About QuakeNeko"
  )
})

test("entering Analyze from the map shows the waves", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await page.getByRole("button", { name: "Map", exact: true }).click()
  await expect(
    page.getByRole("button", { name: "Map", exact: true })
  ).toHaveAttribute("aria-pressed", "true")
  await page.locator("[data-tab=catalog]").click()
  await expect(page.locator("[data-panel=catalog]")).toBeVisible()
  await page.getByRole("button", { name: "Analyze", exact: true }).click()
  await expect(
    page.getByRole("button", { name: "Map", exact: true })
  ).toHaveAttribute("aria-pressed", "true")
  await expect(page.locator("[data-panel=catalog]")).toBeVisible()
  await page.evaluate((event) => {
    window.__QN_ENGINE?.pushEvent({ type: "event", event })
  }, blankAnalyze({ t0: 1_700_000_000, t1: 1_700_000_120 }))
  await expect(
    page.getByRole("button", { name: "Waves", exact: true })
  ).toHaveAttribute("aria-pressed", "true")
  await expect(page.locator("[data-overlay=drawer]")).toHaveCount(0)
  await expect(page.locator("[data-plot]")).toBeVisible()
})

test("the left panel collapses and the plot grows", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  const plot = page.locator("[data-plot]")
  const before = await plot.boundingBox()
  expect(before).toBeTruthy()
  await page.locator("[data-panel-toggle]").click()
  await expect(page.locator("[data-panel-collapsed]")).toHaveAttribute(
    "data-panel-collapsed",
    "true"
  )
  await expect
    .poll(async () => (await plot.boundingBox())?.width ?? 0)
    .toBeGreaterThan((before?.width ?? 0) + 180)
  await page.locator("[data-panel-toggle]").click()
  await expect(page.locator("[data-panel-collapsed]")).toHaveAttribute(
    "data-panel-collapsed",
    "false"
  )
  await expect
    .poll(async () => Math.abs(((await plot.boundingBox())?.width ?? 0) - (before?.width ?? 0)))
    .toBeLessThan(4)
})

test("sources has one connect button for both link states", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.locator("[data-led=source]")).toHaveAttribute(
    "data-state",
    "live",
    { timeout: 15_000 }
  )
  const panel = page.locator("[data-panel=stations]")
  const disconnect = panel.getByRole("button", {
    name: "Disconnect",
    exact: true,
  })
  const connect = panel.getByRole("button", { name: "Connect", exact: true })
  await expect(disconnect).toHaveCount(1)
  await expect(connect).toHaveCount(0)
  for (const phase of ["connecting", "reconnecting"]) {
    await setPhase(page, phase)
    await expect(disconnect).toHaveCount(1)
    await expect(connect).toHaveCount(0)
  }
  for (const phase of ["disconnected", "error", "starting"]) {
    await setPhase(page, phase)
    await expect(connect).toHaveCount(1)
    await expect(disconnect).toHaveCount(0)
  }
  await connect.click()
  await expect
    .poll(() =>
      page.evaluate(() => {
        const engine = window.__QN_ENGINE
        return engine && "connected" in engine ? engine.connected : null
      })
    )
    .toBe(true)
  await setPhase(page, "connected")
  await expect(disconnect).toHaveCount(1)
  await disconnect.click()
  await expect
    .poll(() =>
      page.evaluate(() => {
        const engine = window.__QN_ENGINE
        return engine && "connected" in engine ? engine.connected : null
      })
    )
    .toBe(false)
})

test("live is a label and paused offers back to live", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto("/harness.html?theme=dark&locale=en&frame=live&readback=1")
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await expect(page.getByText("Live", { exact: true })).toBeVisible()
  await expect(
    page.getByRole("button", { name: "Live", exact: true })
  ).toHaveCount(0)
  await expect(
    page.getByRole("button", { name: "Back to live", exact: true })
  ).toHaveCount(0)

  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await expect(page.getByText("Live", { exact: true })).toHaveCount(0)
  const back = page.getByRole("button", { name: "Back to live", exact: true })
  await expect(back).toBeVisible()
  await back.click()
  await expect(page.getByText("Live", { exact: true })).toBeVisible()
  await expect(back).toHaveCount(0)
  await expect
    .poll(() =>
      page.evaluate(
        () => window.__QN_ENGINE?.viewports.get("main")?.window?.kind ?? ""
      )
    )
    .toBe("live")
})

test("the first live viewport spans five minutes", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto("/harness.html?theme=dark&locale=en&frame=live&readback=1")
  await expect
    .poll(() =>
      page.evaluate(() => {
        const shown = window.__QN_ENGINE?.viewports.get("main")?.window
        return shown?.kind === "live" ? shown.span_s : 0
      })
    )
    .toBe(300)
})

function blankAnalyze(windowSpan: { t0: number; t1: number }) {
  return {
    mode: "analyze",
    window: windowSpan,
    channels: [],
    picks: [],
    origin: null,
    magnitudes: [],
    start: null,
    prerequisites: { locate: null, autopick: null, magnitudes: null },
    pending: null,
    message: null,
    rejected: null,
    associated: null,
    tables: {
      requested: 0,
      ready: 0,
      pending: 0,
      building: 0,
      failed: 0,
    },
    fallback_1d: false,
  }
}

function setPhase(page: Page, phase: string) {
  return page.evaluate((phase) => {
    window.__QN_ENGINE?.pushEvent({
      type: "status",
      source: "EarthScope",
      phase,
      detail: "",
    })
  }, phase)
}

const ORIGIN_EPOCH = 1_794_145_828.031

function locatedEvent(
  options: { unreliable?: boolean; rms?: number | null } = {}
) {
  const stations = [
    "KMNB",
    "NACB",
    "SSLB",
    "TPUB",
    "TWGB",
    "YHNB",
    "YULB",
    "MASB",
  ]
  return {
    mode: "analyze",
    window: { t0: ORIGIN_EPOCH - 30, t1: ORIGIN_EPOCH + 90 },
    channels: [],
    picks: stations.slice(0, 7).map((sta, index) => ({
      nslc: `TW.${sta}..BHZ`,
      phase: index % 5 === 0 ? "S" : "P",
      time: ORIGIN_EPOCH + index,
      uncertainty: null,
      weight: 1,
      polarity: "unknown",
      source: "manual",
    })),
    origin: {
      time: ORIGIN_EPOCH,
      lat: 22.8882,
      lon: 121.3958,
      depth_km: 13.31,
      rms: options.rms === undefined ? 0.006 : options.rms,
      erh_km: null,
      erz_km: 1.25,
      gap_deg: 180,
      dmin_km: 12.4,
      quality: "C",
      quality_fit: "B",
      quality_geometry: "C",
      n_stations: 5,
      n_p: 6,
      n_s: 2,
      velocity_model: "taiwan_h14_1d",
      unreliable: options.unreliable ?? false,
      arrivals: stations.map((sta, index) => ({
        nslc: `TW.${sta}..BHZ`,
        phase: index % 5 === 0 ? "S" : "P",
        distance_km: 20 + index,
        azimuth: 10 * index,
        residual: index === 3 ? null : (index - 3) * 0.05,
        weight: index === 3 ? null : 1,
        used: true,
      })),
    },
    magnitudes: [{ mag_type: "ML", value: 4.21, uncertainty: 0.12, n_used: 5 }],
    start: null,
    prerequisites: { locate: null, autopick: null, magnitudes: null },
    pending: null,
    message: null,
    rejected: null,
    associated: null,
    tables: { requested: 0, ready: 0, pending: 0, building: 0, failed: 0 },
    fallback_1d: false,
  }
}

async function showLocated(
  page: Page,
  options?: { unreliable?: boolean; rms?: number | null }
) {
  const event = locatedEvent(options)
  await page.evaluate((event) => {
    window.__QN_ENGINE?.pushEvent({ type: "event", event })
  }, event)
  await expect(page.locator("[data-origin]")).toBeVisible()
}

async function assertOriginInside(page: Page) {
  const problems = await page.evaluate(() => {
    const inspector = document.querySelector("[data-inspector]")
    if (!(inspector instanceof HTMLElement)) {
      return ["missing inspector"]
    }
    const box = inspector.getBoundingClientRect()
    const found: string[] = []
    const nodes = inspector.querySelectorAll<HTMLElement>(
      "[data-origin] dt, [data-origin] dd, [data-origin-warning], [data-arrivals] th, [data-arrivals] td, h3, p"
    )
    for (const node of nodes) {
      const rect = node.getBoundingClientRect()
      if (rect.width < 1 || rect.height < 1) {
        continue
      }
      // The inspector scrolls vertically, so only its width can clip content.
      if (rect.left < box.left - 1 || rect.right > box.right + 1) {
        found.push(`outside ${node.textContent?.trim().slice(0, 40)}`)
      }
    }
    inspector.scrollTop = inspector.scrollHeight
    const lastRow = [
      ...inspector.querySelectorAll<HTMLElement>("[data-arrivals] tbody tr"),
    ].at(-1)
    if (lastRow && lastRow.getBoundingClientRect().bottom > box.bottom + 1) {
      found.push("last arrival cannot be scrolled into view")
    }
    inspector.scrollTop = 0
    const rows = [
      ...document.querySelectorAll<HTMLElement>("[data-arrivals] tbody tr"),
    ]
    if (rows.length !== 8) {
      found.push(`arrival rows ${rows.length}`)
    }
    for (const row of rows) {
      const height = row.getBoundingClientRect().height
      const cell = row.querySelector("td")
      const line = cell
        ? Number.parseFloat(getComputedStyle(cell).lineHeight)
        : 16
      if (!Number.isFinite(line) || height > line + 12) {
        found.push(`row taller than one line (${height})`)
      }
    }
    return found
  })
  expect(problems).toEqual([])
}

for (const width of [1280, 1860]) {
  test(`origin result fits the inspector at ${width}`, async ({ page }) => {
    await page.setViewportSize({ width, height: 1100 })
    await page.goto(
      "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
    )
    await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
    await showLocated(page)
    await expect(page.locator("[data-origin]")).toContainText(
      "2026-11-08 21:50:28.031 UTC+8"
    )
    await expect(page.locator("[data-arrivals] tbody tr")).toHaveCount(8)
    const erh = page
      .locator("[data-origin] dt", { hasText: "ERH (horizontal error)" })
      .locator("xpath=following-sibling::dd[1]")
    await expect(erh).toHaveText("\u2014")
    const missingTime = page
      .locator("[data-arrivals] tbody tr")
      .nth(7)
      .locator("td")
      .nth(2)
    await expect(missingTime).toHaveText("\u2014")
    const missingResidual = page
      .locator("[data-arrivals] tbody tr")
      .nth(3)
      .locator("td")
      .nth(3)
    await expect(missingResidual).toHaveText("\u2014")
    await assertOriginInside(page)
    if (width === 1280) {
      const shotDir =
        `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-inspector`
      mkdirSync(shotDir, { recursive: true })
      await page.locator("[data-inspector]").screenshot({
        path: `${shotDir}/origin-1280.png`,
      })
    }
  })
}

test("an unreliable origin shows the warning", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 1100 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await showLocated(page, { unreliable: true, rms: 4.2 })
  await expect(page.locator("[data-origin-warning]")).toHaveText(
    "Unreliable location: RMS too large"
  )
  await showLocated(page, { unreliable: true, rms: null })
  await expect(page.locator("[data-origin-warning]")).toHaveText(
    "Unreliable location: errors undetermined"
  )
})

async function placePicks(page: Page) {
  return page.evaluate(() =>
    (window.__QN_ENGINE?.events ?? []).flatMap((item) =>
      item.type === "place_pick" ? [item] : []
    )
  )
}

async function tickXs(page: Page) {
  return page
    .locator("[data-tick]")
    .evaluateAll((nodes) => nodes.map((node) => node.getBoundingClientRect().x))
}

test("armed P places a pick without panning, and keys follow the crosshair", async ({
  page,
}) => {
  const file = readFileSync(
    resolve(dirname(fileURLToPath(import.meta.url)), "fixtures/live-120s.bin")
  )
  const frame = decodeFrame(file)
  const span = frame.t1 - frame.t0
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await openInspector(page)
  await page.locator("[data-pick-tool=P]").click()
  await expect(page.locator("[data-pick-tool=P]")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  const plot = await page.locator("[data-plot]").boundingBox()
  if (!plot) {
    throw new Error("missing plot")
  }
  const rowCount = await page.locator("[data-row]").count()
  const x = plot.x + plot.width * 0.4
  const y = plot.y + ((2 + 0.5) / rowCount) * plot.height
  const before = await tickXs(page)
  expect(before.length).toBeGreaterThan(0)
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + 70, y, { steps: 4 })
  await page.mouse.up()
  const after = await tickXs(page)
  expect(after).toHaveLength(before.length)
  for (let i = 0; i < before.length; i += 1) {
    expect(Math.abs((after[i] ?? 0) - (before[i] ?? 0))).toBeLessThanOrEqual(1)
  }
  const placed = await placePicks(page)
  expect(placed).toHaveLength(1)
  expect(placed[0]?.phase).toBe("P")
  expect(placed[0]?.nslc).toEqual({
    net: "TW",
    sta: "SSLB",
    loc: "",
    cha: "BHZ",
  })
  const expected = frame.t0 + ((x - plot.x) / plot.width) * span
  expect(Math.abs((placed[0]?.time ?? 0) - expected)).toBeLessThanOrEqual(
    span / plot.width
  )

  await page.keyboard.press("Escape")
  await expect(page.locator("[data-pick-tool=cursor]")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await page.mouse.click(x, y)
  expect(await placePicks(page)).toHaveLength(1)

  const xS = plot.x + plot.width * 0.62
  const yS = plot.y + ((3 + 0.5) / rowCount) * plot.height
  await page.mouse.move(xS, yS)
  await page.evaluate(
    () =>
      new Promise((resolve) => requestAnimationFrame(() => resolve(undefined)))
  )
  await page.keyboard.press("s")
  const picks = await placePicks(page)
  expect(picks).toHaveLength(2)
  expect(picks[1]?.phase).toBe("S")
  expect(picks[1]?.nslc).toEqual({
    net: "TW",
    sta: "TPUB",
    loc: "",
    cha: "BHZ",
  })
  const expectedS = frame.t0 + ((xS - plot.x) / plot.width) * span
  expect(Math.abs((picks[1]?.time ?? 0) - expectedS)).toBeLessThanOrEqual(
    span / plot.width
  )
})

test("monitor has no pick tools and p does not place", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await expect(page.locator("[data-pick-tool]")).toHaveCount(0)
  const plot = await page.locator("[data-plot]").boundingBox()
  if (!plot) {
    throw new Error("missing plot")
  }
  const rowCount = await page.locator("[data-row]").count()
  await page.mouse.move(
    plot.x + plot.width * 0.4,
    plot.y + ((2 + 0.5) / rowCount) * plot.height
  )
  await page.keyboard.press("p")
  expect(await placePicks(page)).toEqual([])
})

test("keys edit the pick under the crosshair", async ({ page }) => {
  const file = readFileSync(
    resolve(dirname(fileURLToPath(import.meta.url)), "fixtures/live-120s.bin")
  )
  const frame = decodeFrame(file)
  const span = frame.t1 - frame.t0
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await openInspector(page)
  const payload = withRowMarks(file).toString("base64")
  await page.evaluate((encoded) => {
    const binary = atob(encoded)
    const bytes = new Uint8Array(binary.length)
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i)
    }
    window.__QN_ENGINE?.pushFrame(bytes.buffer)
  }, payload)
  await expect(page.locator("[data-pick='P']")).toHaveCount(1)
  const plot = await page.locator("[data-plot]").boundingBox()
  if (!plot) {
    throw new Error("missing plot")
  }
  const rowCount = await page.locator("[data-row]").count()
  const y = plot.y + (0.5 / rowCount) * plot.height
  const pickX = plot.x + (20 / span) * plot.width
  await page.mouse.move(pickX + 4, y)
  await page.keyboard.press("u")
  await page.keyboard.press("2")
  await page.keyboard.press("Delete")
  await page.mouse.move(plot.x + plot.width * 0.9, y)
  await page.keyboard.press("u")
  await page.keyboard.press("Meta+z")
  await page.keyboard.press("Meta+Shift+Z")
  const nslc = { net: "TW", sta: "KMNB", loc: "", cha: "BHZ" }
  const edits = await page.evaluate(() =>
    (window.__QN_ENGINE?.events ?? []).flatMap((item) => {
      if (
        item.type === "set_polarity" ||
        item.type === "set_weight" ||
        item.type === "delete_pick" ||
        item.type === "undo" ||
        item.type === "redo"
      ) {
        return [item]
      }
      return []
    })
  )
  expect(edits).toEqual([
    { type: "set_polarity", nslc, phase: "P", polarity: "Up" },
    { type: "set_weight", nslc, phase: "P", weight: 2 },
    { type: "delete_pick", nslc, phase: "P" },
    { type: "undo" },
    { type: "redo" },
  ])
})

async function movePicks(page: Page) {
  return page.evaluate(() =>
    (window.__QN_ENGINE?.events ?? []).flatMap((item) =>
      item.type === "move_pick" ? [item] : []
    )
  )
}

test("dragging a pick moves it and empty plot still pans", async ({ page }) => {
  const file = readFileSync(
    resolve(dirname(fileURLToPath(import.meta.url)), "fixtures/live-120s.bin")
  )
  const frame = decodeFrame(file)
  const span = frame.t1 - frame.t0
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await openInspector(page)
  const payload = withRowMarks(file).toString("base64")
  await page.evaluate((encoded) => {
    const binary = atob(encoded)
    const bytes = new Uint8Array(binary.length)
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i)
    }
    window.__QN_ENGINE?.pushFrame(bytes.buffer)
  }, payload)
  await expect(page.locator("[data-pick='P']")).toHaveCount(1)
  const plot = await page.locator("[data-plot]").boundingBox()
  if (!plot) {
    throw new Error("missing plot")
  }
  const rowCount = await page.locator("[data-row]").count()
  const y = plot.y + (0.5 / rowCount) * plot.height
  const pickX = plot.x + (20 / span) * plot.width
  await page.mouse.move(pickX, y)
  await page.mouse.down()
  await page.mouse.up()
  expect(await movePicks(page)).toEqual([])

  const before = await tickXs(page)
  expect(before.length).toBeGreaterThan(0)
  await page.mouse.move(pickX, y)
  await page.mouse.down()
  await page.mouse.move(pickX + 40, y, { steps: 5 })
  await page.mouse.up()
  const after = await tickXs(page)
  expect(after).toHaveLength(before.length)
  for (let i = 0; i < before.length; i += 1) {
    expect(Math.abs((after[i] ?? 0) - (before[i] ?? 0))).toBeLessThanOrEqual(1)
  }
  const moved = await movePicks(page)
  expect(moved).toHaveLength(1)
  expect(moved[0]?.phase).toBe("P")
  expect(moved[0]?.nslc).toEqual({
    net: "TW",
    sta: "KMNB",
    loc: "",
    cha: "BHZ",
  })
  const dropped = frame.t0 + ((pickX + 40 - plot.x) / plot.width) * span
  expect(Math.abs((moved[0]?.time ?? 0) - dropped)).toBeLessThanOrEqual(
    span / plot.width
  )

  const emptyX = plot.x + plot.width * 0.8
  const held = await tickXs(page)
  await page.mouse.move(emptyX, y)
  await page.mouse.down()
  await page.mouse.move(emptyX + 40, y, { steps: 4 })
  await page.mouse.up()
  const panned = await tickXs(page)
  const shifted = held.some(
    (x, index) => Math.abs((panned[index] ?? x) - x) > 15
  )
  expect(shifted).toBe(true)
  expect(await movePicks(page)).toHaveLength(1)
})

test("3-D travel-time tables build from the inspector", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await openInspector(page)
  await page.locator("[data-step-header=locate]").click()
  const build = page.getByRole("button", {
    name: "Build 3-D travel-time tables",
  })
  const hint = page.getByText("No tables yet, so Locate will use the 1-D model")
  await expect(build).toHaveCount(0)
  await expect(hint).toHaveCount(0)

  await page.getByRole("button", { name: "Taiwan H14 1-D" }).click()
  await page.getByRole("menuitem", { name: "TW-PS-H14 3-D" }).click()
  await expect(hint).toBeVisible()
  await expect(build).toBeEnabled()

  await build.click()
  await expect(
    page.getByText("Travel-time tables: 0 of 5 stations ready")
  ).toBeVisible()
  await expect(hint).toHaveCount(0)
  await expect(build).toBeDisabled()
  await expect(
    page.getByRole("button", { name: "Locate", exact: true })
  ).toBeEnabled()

  await page.evaluate(() => {
    window.__QN_ENGINE?.pushEvent({
      type: "event",
      event: {
        mode: "analyze",
        window: { t0: 1_700_000_000, t1: 1_700_000_120 },
        channels: [],
        picks: [],
        origin: null,
        magnitudes: [],
        start: null,
        prerequisites: { locate: null, autopick: null, magnitudes: null },
        pending: null,
        message: null,
        rejected: null,
        associated: null,
        tables: {
          requested: 5,
          ready: 5,
          pending: 0,
          building: 0,
          failed: 0,
        },
        fallback_1d: false,
      },
    })
  })
  await expect(
    page.getByText("Travel-time tables: 5 of 5 stations ready")
  ).toBeVisible()
  await expect(build).toBeEnabled()
})

const redesign = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-redesign1`

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`workbench ${item.theme} ${item.width}`, async ({ page }) => {
    mkdirSync(redesign, { recursive: true })
    await page.setViewportSize({ width: item.width, height: item.height })
    await page.goto(
      `/harness.html?theme=${item.theme}&locale=en&frame=live&fixed=1&readback=1`
    )
    await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
    await assertLayout(page)
    await page.screenshot({
      path: `${redesign}/waves-${item.width}-${item.theme}.png`,
    })
    await page.getByRole("button", { name: "Helicorder", exact: true }).click()
    await expect(page.locator("[data-heli]")).toBeVisible()
    await assertLayout(page)
    await page.screenshot({
      path: `${redesign}/helicorder-${item.width}-${item.theme}.png`,
    })
    await page.getByRole("button", { name: "Map", exact: true }).click()
    await expect(page.locator("[data-map]")).toBeVisible()
    await assertLayout(page)
    await page.screenshot({
      path: `${redesign}/map-${item.width}-${item.theme}.png`,
    })
  })
}
