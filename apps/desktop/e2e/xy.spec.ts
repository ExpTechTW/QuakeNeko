import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import {
  PARTICLE_TICK_MIN_PX,
  xyLayout,
  xyPlotRect,
  type PlotRect,
} from "../src/wave/xy.ts"
import {
  assertWaveLayout,
  BHZ,
  buildFrame,
  drag,
  eventView,
  kinds,
  openWave,
  pick,
  PLOT,
  plotBox,
  pushEvent,
  pushFrame,
  rowMidY,
  sent,
  shownWindow,
  type FrameRow,
} from "./helpers-wave.ts"

// docs/DESIGN.md, "Wave pane": spectra and particle-motion rows replace the
// trace in their row, read out x and y in the status bar, and refuse time
// actions (box zoom, pan, picks) because they have no time axis.

// The harness opens `&fixed&span=16` on the window 0..16 s; the frames below
// cover exactly that window, one column per second.
const SPAN = 16
const WINDOW = { kind: "fixed", t0: 0, t1: SPAN }
const shots = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-xy`
const xy8 = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-xy8`

/** `uiFontPx("micro")` at the harness's compact density: what the layout is built from. */
const MICRO = 10

function diagonal(
  x0: number,
  x1: number,
  y0: number,
  y1: number,
  log: boolean
): number[] {
  const steps = 48
  const out: number[] = []
  for (let i = 0; i < steps; i += 1) {
    const fraction = i / (steps - 1)
    const x = log ? x0 * (x1 / x0) ** fraction : x0 + fraction * (x1 - x0)
    out.push(x, y0 + fraction * (y1 - y0))
  }
  return out
}

function xyMeta(
  kind: "spectra" | "particle",
  range: [number, number, number, number],
  missing: string[] = []
) {
  return {
    kind,
    x_min: range[0],
    x_max: range[1],
    y_min: range[2],
    y_max: range[3],
    x_log: kind === "spectra",
    x_label: kind === "particle" ? "axis.east_counts" : "axis.frequency_hz",
    y_label: kind === "particle" ? "axis.north_counts" : "axis.psd_counts",
    units: "counts",
    missing,
  }
}

/**
 * A row with an S arrival at 8 s, like every row here. Pick markers come
 * from the event view (`PICKS_AT_4`), not from the frame.
 */
function xyRow(label: string, extra: Partial<FrameRow>): FrameRow {
  return {
    label,
    rate: 40,
    yMin: -1,
    yMax: 1,
    arrivals: [{ phase: "S", time: 8 }],
    ...extra,
  }
}

/** A P pick at 4 s on each of the three rows' stations. */
const PICKS_AT_4 = ["TW.KMNB..BHZ", "TW.NACB..BHZ", "TW.SSLB..BHZ"].map(
  (nslc) => pick(nslc, "P", 4, { polarity: "up", weight: 1 })
)

function waveRow(label: string): FrameRow {
  const samples: number[] = []
  for (let col = 0; col < SPAN; col += 1) {
    samples.push(-0.6, 0.6)
  }
  return xyRow(label, { mode: "columns", samples })
}

function spectraRow(label: string, xMax: number): FrameRow {
  return xyRow(label, {
    mode: "xy",
    samples: diagonal(1, 100, -40, 0, true),
    coverage: [{ state: "empty", t0: 0, t1: SPAN }],
    xy: xyMeta("spectra", [1, xMax, -40, 0]),
  })
}

function particleRow(label: string, amp = 1): FrameRow {
  return xyRow(label, {
    mode: "xy",
    samples: diagonal(-amp, amp, -amp, amp, false),
    xy: xyMeta("particle", [-amp, amp, -amp, amp]),
  })
}

function frame(rows: FrameRow[]): Buffer {
  return buildFrame({
    t0: 0,
    t1: SPAN,
    dt: 1,
    k0: 0,
    rows,
    ticks: [{ t: 0, major: true, label: "start" }],
  })
}

/** Wave, spectra and particle motion, top to bottom. */
function drawFrame(xMax = 100): Buffer {
  return frame([
    waveRow("TW.KMNB..BHZ"),
    spectraRow("TW.NACB..BHZ", xMax),
    particleRow("TW.SSLB..BHZ"),
  ])
}

function emptyFrame(): Buffer {
  const empty = (
    label: string,
    kind: "spectra" | "particle",
    missing: string[] = []
  ) =>
    xyRow(label, {
      mode: "xy",
      samples: [],
      xy: xyMeta(
        kind,
        kind === "spectra" ? [1, 100, -40, 0] : [-1, 1, -1, 1],
        missing
      ),
    })
  return frame([
    empty("TW.NACB..BHZ", "spectra"),
    empty("TW.SSLB..BHZ", "particle", ["TW.NACB..BHN", "TW.NACB..BHE"]),
    empty("TW.TPUB..BHZ", "particle"),
  ])
}

/** Eight short rows, spectra and particle motion in turn. */
function crowdedFrame(): Buffer {
  return frame(
    BHZ.map((label, index) =>
      index % 2 === 1 ? particleRow(label, 7423) : spectraRow(label, 100)
    )
  )
}

/** The fixed window, in the live window or (`manual`) the manual one. */
async function openXy(
  page: Page,
  options: {
    theme?: "dark" | "light"
    width?: number
    height?: number
    manual?: boolean
  } = {}
) {
  const { manual, ...size } = options
  await openWave(page, {
    ...size,
    query: `&fixed&span=${SPAN}`,
    manual: manual ? { t0: WINDOW.t0, t1: WINDOW.t1 } : undefined,
  })
  await expect.poll(() => shownWindow(page)).toEqual(WINDOW)
}

async function openDrawn(page: Page, height = 800, manual = false) {
  await openXy(page, { height, manual })
  await pushFrame(page, drawFrame())
  await expect(
    page.locator("[data-xy-tick='x']").filter({ hasText: "100" })
  ).toBeVisible()
}

interface Probe {
  row: "spectra" | "particle"
  x: number
  y: number
  expect: boolean
}

/**
 * Checks ink in the three-row draw frame: each probe is a point inside the
 * spectra (row 1) or particle (row 2) plot rectangle, and nothing opaque may
 * fall outside those rectangles in their rows. The canvas holds only the
 * curves: the grid and frame are DOM under it (`XyGrid`).
 */
async function ink(page: Page, probes: Probe[]): Promise<string> {
  const size = await page.evaluate((selector) => {
    const canvas = document.querySelector(selector)
    return canvas instanceof HTMLCanvasElement
      ? { width: canvas.clientWidth, height: canvas.clientHeight }
      : null
  }, `${PLOT} canvas`)
  if (!size || size.width < 2 || size.height < 2) {
    return "no canvas"
  }
  const rowH = size.height / 3
  const rects = {
    spectra: xyPlotRect("spectra", size.width, rowH, MICRO),
    particle: xyPlotRect("particle", size.width, rowH, MICRO),
  }
  return page.evaluate(
    ({ selector, rects, rowH, probes }) => {
      const canvas = document.querySelector(selector)
      if (!(canvas instanceof HTMLCanvasElement)) {
        return "no canvas"
      }
      const gl = (
        canvas as HTMLCanvasElement & { __qnGl?: WebGL2RenderingContext }
      ).__qnGl
      if (!gl) {
        return "no gl"
      }
      const { width, height } = canvas
      const pixels = new Uint8Array(width * height * 4)
      gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
      const dprX = width / canvas.clientWidth
      const dprY = height / canvas.clientHeight
      const alphaAt = (cssX: number, cssY: number) => {
        let best = 0
        const cx = Math.round(cssX * dprX)
        const cy = Math.round(height - cssY * dprY)
        for (let dy = -3; dy <= 3; dy += 1) {
          for (let dx = -3; dx <= 3; dx += 1) {
            const x = cx + dx
            const y = cy + dy
            if (x >= 0 && y >= 0 && x < width && y < height) {
              best = Math.max(best, pixels[(y * width + x) * 4 + 3] ?? 0)
            }
          }
        }
        return best
      }
      const problems: string[] = []
      for (const item of probes) {
        const band = rects[item.row]
        const rowTop = (item.row === "spectra" ? 1 : 2) * rowH
        const alpha = alphaAt(
          band.left + item.x * band.width,
          rowTop + band.top + (1 - item.y) * band.height
        )
        if (item.expect && alpha < 180) {
          problems.push(
            `missing ${item.row} ${item.x},${item.y} alpha ${alpha}`
          )
        }
        if (!item.expect && alpha > 40) {
          problems.push(`stray ${item.row} ${item.x},${item.y} alpha ${alpha}`)
        }
      }
      const particle = rects.particle
      const outside = alphaAt(
        particle.left - 24,
        2 * rowH + particle.top + particle.height / 2
      )
      if (outside > 40) {
        problems.push(`outside square alpha ${outside}`)
      }
      const brightOutside = (rowIndex: number, band: PlotRect) => {
        const y0 = Math.floor(height - (rowIndex + 1) * rowH * dprY)
        const y1 = Math.floor(height - rowIndex * rowH * dprY)
        const left = Math.floor(band.left * dprX) - 2
        const right = Math.ceil((band.left + band.width) * dprX) + 2
        const bottom =
          Math.floor(
            height - (rowIndex * rowH + band.top + band.height) * dprY
          ) - 2
        const top = Math.ceil(height - (rowIndex * rowH + band.top) * dprY) + 2
        // Row separators are opaque, so the edges of the band are left out.
        for (let y = y0 + 3; y < y1 - 3; y += 2) {
          for (let x = 0; x < width; x += 2) {
            if ((pixels[(y * width + x) * 4 + 3] ?? 0) < 180) {
              continue
            }
            if (x < left || x > right || y < bottom || y > top) {
              return `${rowIndex} pixel ${x},${y}`
            }
          }
        }
        return ""
      }
      const spectraOut = brightOutside(1, rects.spectra)
      const particleOut = brightOutside(2, rects.particle)
      if (spectraOut) {
        problems.push(`spectra ink ${spectraOut}`)
      }
      if (particleOut) {
        problems.push(`particle ink ${particleOut}`)
      }
      return problems.length === 0 ? "ok" : problems.join("; ")
    },
    { selector: `${PLOT} canvas`, rects, rowH, probes }
  )
}

const allWave = BHZ.map(() => "wave")

/** Escape closes the innermost menu first; close them all. */
async function closeMenus(page: Page) {
  for (let i = 0; i < 3; i += 1) {
    if ((await page.locator("[role=menu]").count()) === 0) {
      return
    }
    await page.keyboard.press("Escape")
    await page.waitForTimeout(100)
  }
  await expect(page.locator("[role=menu]")).toHaveCount(0)
}

test("the view radio, the view keys on every row or the selection, and a right-click on the row under the pointer", async ({
  page,
}) => {
  await openXy(page)
  const menu = page.locator("[data-row-menu]")
  await page.locator("[data-row]").first().click({ button: "right" })
  await expect(menu).toBeVisible()
  await menu.locator("[data-menu=view]").hover()
  const radios = page.locator("[role=menuitemradio][data-kind]")
  await expect(radios).toHaveCount(4)
  expect(
    await radios.evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-kind"))
    )
  ).toEqual(["wave", "spectra", "spectrogram", "particle_motion"])
  await expect(page.locator("[data-kind=wave]")).toHaveAttribute(
    "aria-checked",
    "true"
  )
  await expect(page.locator("[data-kind=spectra]")).toHaveAttribute(
    "aria-checked",
    "false"
  )
  await closeMenus(page)
  await expect(radios).toHaveCount(0)

  // Without a selection the view keys act on every row (c269eb2).
  await page.mouse.move((await plotBox(page)).x + 200, await rowMidY(page, 4))
  await page.keyboard.press(".")
  await expect.poll(() => kinds(page)).toEqual(allWave.map(() => "spectra"))
  await page.keyboard.press(",")
  await expect.poll(() => kinds(page)).toEqual(allWave)

  await page.locator("[data-row]").first().click()
  await page.keyboard.press(".")
  await expect.poll(() => kinds(page)).toEqual(["spectra", ...allWave.slice(1)])
  await page.keyboard.press("O")
  await expect
    .poll(() => kinds(page))
    .toEqual(["particle_motion", ...allWave.slice(1)])
  await page.keyboard.press(",")
  await expect.poll(() => kinds(page)).toEqual(allWave)
  await page.keyboard.press(";")
  await expect
    .poll(() => kinds(page))
    .toEqual(["particle_motion", ...allWave.slice(1)])

  // A right-click on the plot acts on the row under the pointer, not on the
  // selected one.
  const plot = await plotBox(page)
  await page.mouse.click(plot.x + plot.width / 2, await rowMidY(page, 1), {
    button: "right",
  })
  await expect(menu.locator(":scope > div").first()).toHaveText("NACB BHZ")
  await menu.locator("[data-menu=view]").hover()
  await page.locator("[data-kind=spectra]").click()
  await expect
    .poll(() => kinds(page))
    .toEqual(["particle_motion", "spectra", ...allWave.slice(2)])
  expect(await page.locator("[data-row][data-selected='true']").count()).toBe(1)
})

test("spectra and particle rows draw, redraw and read out x and y", async ({
  page,
}) => {
  const errors: string[] = []
  page.on("pageerror", (error) => errors.push(String(error)))
  // Rows of 130 px (1280 x 800) hit the particle tick bug pinned below.
  await openDrawn(page, 1000)
  await expect(
    page
      .locator("[data-xy-title='y']")
      .filter({ hasText: "PSD (dB re 1 count²/Hz)" })
  ).toBeVisible()
  await expect(
    page.locator("[data-xy-title='x']").filter({ hasText: "Frequency (Hz)" })
  ).toBeVisible()
  await expect(
    page.locator("[data-xy-title='x']").filter({ hasText: "East (counts)" })
  ).toBeVisible()
  await expect(
    page.locator("[data-xy-title='y']").filter({ hasText: "North (counts)" })
  ).toBeVisible()
  // The direction of time: a hollow start and a filled end on the square.
  await expect(page.locator("[data-xy-start]")).toHaveCount(1)
  await expect(page.locator("[data-xy-end]")).toHaveCount(1)
  await expect(page.locator("[data-xy-legend]")).toHaveCount(1)
  // The grid and frame are DOM under the canvas (as on time rows), so the
  // canvas probes below see only the curves.
  await expect(page.locator("[data-xy-grid]")).toHaveCount(2)
  const box = await plotBox(page)
  const rowH = box.height / 3
  for (const tick of await page.locator("[data-xy-tick]").all()) {
    const tickBox = await tick.boundingBox()
    if (!tickBox) {
      throw new Error("tick has no box")
    }
    const row = Number(await tick.getAttribute("data-xy-row"))
    expect(tickBox.y).toBeGreaterThanOrEqual(box.y + row * rowH - 1)
    expect(tickBox.y + tickBox.height).toBeLessThanOrEqual(
      box.y + (row + 1) * rowH + 1
    )
    expect(tickBox.x).toBeGreaterThanOrEqual(box.x - 1)
    expect(tickBox.x + tickBox.width).toBeLessThanOrEqual(box.x + box.width + 1)
  }
  // Picks, arrivals and coverage captions belong to the time row only.
  await pushEvent(page, eventView({ picks: PICKS_AT_4 }))
  await expect(page.locator("[data-pick]")).toHaveCount(1)
  await expect(page.locator("[data-arrival]")).toHaveCount(1)
  await expect(page.locator("[data-coverage-label]")).toHaveCount(0)

  await expect
    .poll(() =>
      ink(page, [
        { row: "spectra", x: 0.75, y: 0.75, expect: true },
        { row: "spectra", x: 0.75, y: 0.15, expect: false },
        { row: "particle", x: 0.3, y: 0.3, expect: true },
        { row: "particle", x: 0.3, y: 0.85, expect: false },
      ])
    )
    .toBe("ok")

  // A wider frequency range redraws the same spectrum further left.
  await pushFrame(page, drawFrame(10_000))
  await expect
    .poll(() =>
      ink(page, [
        { row: "spectra", x: 0.3, y: 0.6, expect: true },
        { row: "spectra", x: 0.75, y: 0.75, expect: false },
      ])
    )
    .toBe("ok")

  await pushFrame(page, drawFrame())
  const readout = page.locator("[data-readout=status]")
  const detail = readout.locator("[data-readout-detail]")
  await page.mouse.move(box.x + box.width * 0.5, box.y + rowH * 0.5)
  await expect(readout).toContainText(/^\d{2}:\d{2}:\d{2}\.\d{3}KMNB BHZ/)
  await expect(detail).toHaveCount(0)

  await page.mouse.move(box.x + box.width * 0.55, box.y + rowH * 1.45)
  await expect(readout).toContainText("NACB BHZ")
  // The frequency in significant digits with its period, the spectrum's dB.
  await expect(detail).toContainText(/\d Hz \([\d.]+ s\)\s+\u2212?\d+\.\d dB/)
  await expect(readout).not.toContainText(/\d{2}:\d{2}:\d{2}/)
  // The crosshair is a time line, so an xy row has none.
  await expect(page.locator("[data-crosshair]")).toHaveCount(0)

  await page.mouse.move(box.x + box.width * 0.5, box.y + rowH * 2.5)
  await expect(readout).toContainText("SSLB BHZ")
  await expect(detail).toContainText("East (counts)")
  await expect(detail).toContainText("North (counts)")
  await expect(readout).not.toContainText(/\d{2}:\d{2}:\d{2}/)
  await expect(page.locator("[role=tooltip]")).toHaveCount(0)

  await pushFrame(page, emptyFrame())
  await expect(page.locator("[data-xy-message=spectra]")).toHaveText(
    "Not enough samples"
  )
  await expect(page.locator("[data-xy-message=particle]").first()).toHaveText(
    "Missing components: TW.NACB..BHN, TW.NACB..BHE"
  )
  await expect(page.locator("[data-xy-message=particle]").nth(1)).toHaveText(
    "Not enough samples"
  )
  expect(errors).toEqual([])
})

// Picks are placed in the manual window only (79ac7c9).
test("spectra and particle rows refuse time actions", async ({ page }) => {
  await openDrawn(page, 800, true)
  const box = await plotBox(page)
  const plot = page.locator(PLOT)
  const spectraY = await rowMidY(page, 1)
  const particleY = await rowMidY(page, 2)
  const waveY = await rowMidY(page, 0)
  const at = (fraction: number) => Math.round(box.x + box.width * fraction)

  // A left-drag over a spectra row draws no zoom box and leaves the window.
  await page.mouse.move(at(0.3), spectraY)
  await page.mouse.down()
  await page.mouse.move(at(0.6), spectraY, { steps: 6 })
  await expect(page.locator("[data-box]")).toHaveCount(0)
  await page.mouse.up()
  // ⌥-drag and middle-drag do not pan from an xy row either.
  await drag(
    page,
    { x: at(0.6), y: particleY },
    { x: at(0.3), y: particleY },
    { hold: "Alt" }
  )
  await drag(
    page,
    { x: at(0.6), y: spectraY },
    { x: at(0.3), y: spectraY },
    { button: "middle" }
  )
  await page.waitForTimeout(150)
  expect(await shownWindow(page)).toEqual(WINDOW)
  await page.keyboard.press("Backspace")
  await page.waitForTimeout(150)
  expect(await shownWindow(page)).toEqual(WINDOW)

  // The same drag on the time row still zooms, so the refusal is per row.
  await drag(page, { x: at(0.3), y: waveY }, { x: at(0.6), y: waveY })
  await expect
    .poll(async () => {
      const shown = await shownWindow(page)
      return shown?.kind === "fixed" ? shown.t1 - shown.t0 : SPAN
    })
    .toBeLessThan(SPAN)
  await page.keyboard.press("Backspace")
  await expect.poll(() => shownWindow(page)).toEqual(WINDOW)

  // An armed pick tool says why it cannot place, and stays armed.
  const p = page.locator("[data-pick-tool=P]")
  await p.click()
  await expect(p).toHaveAttribute("aria-pressed", "true")
  await page.mouse.move(at(0.5), spectraY)
  await expect(plot).toHaveAttribute("data-pointer", "blocked")
  await expect(plot).toHaveCSS("cursor", "not-allowed")
  await expect(page.getByText("This row has no time axis")).toBeVisible()
  await expect(page.locator("[data-armed-cursor]")).toHaveCount(0)
  await page.mouse.click(at(0.5), spectraY)
  await page.mouse.move(at(0.5), particleY)
  await expect(plot).toHaveAttribute("data-pointer", "blocked")
  await page.mouse.click(at(0.5), particleY)
  await page.waitForTimeout(150)
  expect(await sent(page, "place_pick")).toEqual([])
  await expect(p).toHaveAttribute("aria-pressed", "true")
  await page.mouse.move(at(0.5), waveY)
  await expect(plot).toHaveAttribute("data-pointer", "armed")
  await expect(page.getByText("This row has no time axis")).toHaveCount(0)
  await page.keyboard.press("Escape")
  await expect(p).toHaveAttribute("aria-pressed", "false")

  // The pick keys place at the pointer only over a time row.
  await page.mouse.move(at(0.5), spectraY)
  await page.keyboard.press("p")
  await page.mouse.move(at(0.5), particleY)
  await page.keyboard.press("s")
  await page.waitForTimeout(150)
  expect(await sent(page, "place_pick")).toEqual([])
  await page.mouse.move(at(0.5), waveY)
  await page.keyboard.press("p")
  await expect.poll(async () => (await sent(page, "place_pick")).length).toBe(1)
  expect(await sent(page, "place_pick")).toMatchObject([
    { nslc: { net: "TW", sta: "KMNB", loc: "", cha: "BHZ" }, phase: "P" },
  ])

  // The row menu of an xy row has no place items. (The engine placed that
  // P at the middle of the time row: its right-click goes elsewhere.)
  const menu = page.locator("[data-row-menu]")
  await page.mouse.click(at(0.5), spectraY, { button: "right" })
  await expect(menu).toBeVisible()
  await expect(menu.locator("[data-menu=place-P]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  await expect(menu.locator("[data-menu=place-S]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  await closeMenus(page)
  await page.mouse.click(at(0.8), waveY, { button: "right" })
  await expect(menu.locator("[data-menu=place-P]")).not.toHaveAttribute(
    "data-disabled",
    ""
  )
  await closeMenus(page)
})

const SIZES = [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
] as const

for (const item of SIZES) {
  test(`xy rows fit ${item.width} ${item.theme}`, async ({ page }) => {
    // At 1280 x 800 the rows are 130 px: the particle square (side 78) is
    // under 100 px, so it labels only its two end ticks.
    mkdirSync(shots, { recursive: true })
    await openXy(page, item)
    await pushFrame(page, drawFrame())
    await expect(
      page.locator("[data-xy-tick='x']").filter({ hasText: "100" })
    ).toBeVisible()
    await page.screenshot({ path: `${shots}/${item.width}-${item.theme}.png` })
    await assertWaveLayout(page)
  })
}

test("eight short xy rows keep tick labels from covering each other", async ({
  page,
}) => {
  // Tall enough that the spectra rows keep a plot (see the 48 px test below).
  await openXy(page, { height: 1080 })
  await pushFrame(page, crowdedFrame())
  const box = await plotBox(page)
  const rowH = box.height / 8
  const side = xyLayout("particle", box.width, rowH, MICRO).rect.width
  expect(side).toBeLessThan(PARTICLE_TICK_MIN_PX)
  // A small square keeps its two end labels on each axis rather than none.
  for (const index of [1, 3, 5, 7]) {
    for (const axis of ["x", "y"]) {
      const count = await page
        .locator(`[data-xy-tick="${axis}"][data-xy-row="${index}"]`)
        .count()
      expect(count, `row ${index} ${axis}`).toBeGreaterThan(0)
      expect(count, `row ${index} ${axis}`).toBeLessThanOrEqual(2)
    }
    await expect(
      page.locator(`[data-xy-title="y"][data-xy-row="${index}"]`)
    ).toHaveText("North (counts)")
    await expect(
      page.locator(`[data-xy-title="x"][data-xy-row="${index}"]`)
    ).toHaveText("East (counts)")
  }
  await expect(page.locator("[data-xy-tick='y']").first()).toBeVisible()
  const tickBoxes = []
  for (const tick of await page.locator("[data-xy-tick]").all()) {
    const tickBox = await tick.boundingBox()
    if (!tickBox) {
      throw new Error("tick has no box")
    }
    tickBoxes.push(tickBox)
  }
  const piled: string[] = []
  for (let i = 0; i < tickBoxes.length; i += 1) {
    for (let j = i + 1; j < tickBoxes.length; j += 1) {
      const a = tickBoxes[i]
      const b = tickBoxes[j]
      if (!a || !b) {
        continue
      }
      const x = Math.min(a.x + a.width, b.x + b.width) - Math.max(a.x, b.x)
      const y = Math.min(a.y + a.height, b.y + b.height) - Math.max(a.y, b.y)
      if (x > 1 && y > 1) {
        piled.push(`${i} over ${j}`)
      }
    }
  }
  expect(piled).toEqual([])
})

test("a spectra row at the 48 px minimum still draws its spectrum", async ({
  page,
}) => {
  // A labelled spectrum keeps a header line and two label lines, more than a
  // 48 px row has room for, so a short spectra row uses the compact layout:
  // the plot fills the space between the header and the x title, whose line
  // also holds the end x labels. Without the old top pane, and with the wave
  // toolbar always one 30 px line, the rows are that short only on a window
  // about 520 px high.
  await openXy(page, { height: 520 })
  await pushFrame(page, crowdedFrame())
  await expect(
    page.locator("[data-xy-title='x']").filter({ hasText: "East" }).first()
  ).toBeVisible()
  const rows = await page
    .locator("[data-row]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getBoundingClientRect().height)
    )
  expect(Math.min(...rows)).toBeLessThan(54)
  // Opaque pixels inside each spectra row, away from its separators.
  const opaque = await page.evaluate((selector) => {
    const canvas = document.querySelector(selector)
    if (!(canvas instanceof HTMLCanvasElement)) {
      return []
    }
    const gl = (
      canvas as HTMLCanvasElement & { __qnGl?: WebGL2RenderingContext }
    ).__qnGl
    if (!gl) {
      return []
    }
    const { width, height } = canvas
    const pixels = new Uint8Array(width * height * 4)
    gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
    const band = height / 8
    return [0, 2, 4, 6].map((row) => {
      let count = 0
      const top = Math.ceil(height - (row + 1) * band) + 3
      const bottom = Math.floor(height - row * band) - 3
      for (let y = top; y < bottom; y += 1) {
        for (let x = 0; x < width; x += 1) {
          if ((pixels[(y * width + x) * 4 + 3] ?? 0) >= 180) {
            count += 1
          }
        }
      }
      return count
    })
  }, `${PLOT} canvas`)
  expect(opaque).toHaveLength(4)
  for (const count of opaque) {
    expect(count).toBeGreaterThan(100)
  }
})

for (const item of SIZES) {
  test(`eight xy rows fit ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(xy8, { recursive: true })
    await openXy(page, item)
    await pushFrame(page, crowdedFrame())
    await expect(
      page.locator("[data-xy-title='x']").filter({ hasText: "East" }).first()
    ).toBeVisible()
    await page.screenshot({ path: `${xy8}/${item.width}-${item.theme}.png` })
    await assertWaveLayout(page)
  })
}
