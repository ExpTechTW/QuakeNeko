import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import { XY_INSET } from "../src/wave/xy.ts"
import { assertLayout } from "./overlap.ts"

const shots = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-xy`

const T0 = 1_700_000_000

function encodeFrame(meta: object, samples: number[]): Buffer {
  const json = Buffer.from(JSON.stringify(meta))
  const pad = (4 - (json.length % 4)) % 4
  const header = Buffer.alloc(12)
  header.write("QNFR", 0, "ascii")
  header.writeUInt16LE(1, 4)
  header.writeUInt32LE(json.length, 8)
  const payload = Buffer.alloc(samples.length * 4)
  const view = new DataView(
    payload.buffer,
    payload.byteOffset,
    payload.byteLength
  )
  for (let i = 0; i < samples.length; i += 1) {
    view.setFloat32(i * 4, samples[i] ?? 0, true)
  }
  return Buffer.concat([header, json, Buffer.alloc(pad), payload])
}

function waveSamples(): number[] {
  const out: number[] = []
  for (let col = 0; col < 16; col += 1) {
    out.push(-0.6, 0.6)
  }
  return out
}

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
    const y = y0 + fraction * (y1 - y0)
    out.push(x, y)
  }
  return out
}

function row(label: string, mode: string, count: number, extra: object) {
  return {
    label,
    rate: 40,
    y_min: -1,
    y_max: 1,
    latency_s: null,
    mode,
    count,
    coverage: [],
    picks: [{ phase: "P", time: T0 + 4, polarity: "up", weight: 1 }],
    arrivals: [{ phase: "S", time: T0 + 8 }],
    ...extra,
  }
}

function xyMeta(
  kind: string,
  xMin: number,
  xMax: number,
  yMin: number,
  yMax: number,
  xLog: boolean,
  xTicks: { v: number; label: string }[],
  yTicks: { v: number; label: string }[],
  missing: string[] = []
) {
  return {
    kind,
    x_min: xMin,
    x_max: xMax,
    y_min: yMin,
    y_max: yMax,
    x_log: xLog,
    x_ticks: xTicks,
    y_ticks: yTicks,
    x_label: kind === "particle" ? "axis.east" : "axis.frequency_hz",
    y_label: kind === "particle" ? "axis.north" : "axis.power_db",
    missing,
  }
}

function drawFrame(xMax = 100): Buffer {
  const log = true
  const spectra = diagonal(1, 100, -40, 0, log)
  const particle = diagonal(-1, 1, -1, 1, false)
  const xTicks =
    xMax === 100
      ? [
          { v: 1, label: "1" },
          { v: 10, label: "10" },
          { v: 100, label: "100" },
        ]
      : [
          { v: 1, label: "1" },
          { v: xMax, label: String(xMax) },
        ]
  return encodeFrame(
    {
      viewport: "main",
      now: T0 + 16,
      t0: T0,
      t1: T0 + 16,
      dt: 1,
      k0: T0,
      rows: [
        row("TW.KMNB..BHZ", "columns", 16, {}),
        row("TW.NACB..BHZ", "xy", spectra.length / 2, {
          coverage: [{ state: "empty", t0: T0, t1: T0 + 16 }],
          xy: xyMeta(
            "spectra",
            1,
            xMax,
            -40,
            0,
            true,
            xTicks,
            [
              { v: -40, label: "-40" },
              { v: 0, label: "0" },
            ]
          ),
        }),
        row("TW.SSLB..BHZ", "xy", particle.length / 2, {
          xy: xyMeta(
            "particle",
            -1,
            1,
            -1,
            1,
            false,
            [
              { v: -1, label: "-1" },
              { v: 0, label: "0" },
              { v: 1, label: "1" },
            ],
            [
              { v: -1, label: "-1" },
              { v: 0, label: "0" },
              { v: 1, label: "1" },
            ]
          ),
        }),
      ],
      ticks: [{ t: T0, major: true, label: "start" }],
    },
    [...waveSamples(), ...spectra, ...particle]
  )
}

function emptyFrame(): Buffer {
  return encodeFrame(
    {
      viewport: "main",
      now: T0 + 16,
      t0: T0,
      t1: T0 + 16,
      dt: 1,
      k0: T0,
      rows: [
        row("TW.NACB..BHZ", "xy", 0, {
          xy: xyMeta("spectra", 1, 100, -40, 0, true, [], []),
        }),
        row("TW.SSLB..BHZ", "xy", 0, {
          xy: xyMeta(
            "particle",
            -1,
            1,
            -1,
            1,
            false,
            [],
            [],
            ["TW.NACB..BHN", "TW.NACB..BHE"]
          ),
        }),
        row("TW.TPUB..BHZ", "xy", 0, {
          xy: xyMeta("particle", -1, 1, -1, 1, false, [], []),
        }),
      ],
      ticks: [],
    },
    []
  )
}

function crowdedFrame(): Buffer {
  const spectra = diagonal(1, 100, -40, 0, true)
  const particle = diagonal(-7423, 7423, -7423, 7423, false)
  const stations = ["KMNB", "NACB", "SSLB", "TPUB", "TWGB", "YHNB", "YULB", "TATO"]
  const yTicks = [-40, -30, -20, -10, 0].map((v) => ({ v, label: String(v) }))
  const particleTicks = [-7423, -3711, 0, 3711, 7423].map((v) => ({
    v,
    label: String(v),
  }))
  const rows = []
  const samples: number[] = []
  for (let index = 0; index < stations.length; index += 1) {
    const sta = stations[index] ?? "STA"
    const particleRow = index % 2 === 1
    if (particleRow) {
      rows.push(
        row(`TW.${sta}..BHZ`, "xy", particle.length / 2, {
          xy: xyMeta(
            "particle",
            -7423,
            7423,
            -7423,
            7423,
            false,
            particleTicks,
            particleTicks
          ),
        })
      )
      samples.push(...particle)
      continue
    }
    rows.push(
      row(`TW.${sta}..BHZ`, "xy", spectra.length / 2, {
        xy: xyMeta(
          "spectra",
          1,
          100,
          -40,
          0,
          true,
          [
            { v: 1, label: "1" },
            { v: 10, label: "10" },
            { v: 100, label: "100" },
          ],
          yTicks
        ),
      })
    )
    samples.push(...spectra)
  }
  return encodeFrame(
    {
      viewport: "main",
      now: T0 + 16,
      t0: T0,
      t1: T0 + 16,
      dt: 1,
      k0: T0,
      rows,
      ticks: [{ t: T0, major: true, label: "start" }],
    },
    samples
  )
}

const drawn = drawFrame(100).toString("base64")
const widened = drawFrame(10_000).toString("base64")
const empty = emptyFrame().toString("base64")
const crowded = crowdedFrame().toString("base64")
const xy8 = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-xy8`

async function openWaves(
  page: Page,
  size: { width: number; height: number },
  theme: string
) {
  await page.setViewportSize(size)
  await page.goto(
    `/harness.html?theme=${theme}&locale=en&frame=live&fixed=1&readback=1`
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
}

async function pushFrame(page: Page, encoded: string) {
  await page.evaluate((payload) => {
    const binary = atob(payload)
    const bytes = new Uint8Array(binary.length)
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i)
    }
    window.__QN_ENGINE?.pushFrame(bytes.buffer)
  }, encoded)
}

async function kinds(page: Page): Promise<string> {
  return page.evaluate(() => {
    const rows = window.__QN_ENGINE?.viewports.get("main")?.rows ?? []
    return rows.map((row) => row.kind).join(",")
  })
}

function expectKinds(all: string): string {
  return Array.from({ length: 8 }, () => all).join(",")
}

function onlyFirst(kind: string): string {
  return [kind, ...Array.from({ length: 7 }, () => "wave")].join(",")
}

async function ink(page: Page, probe: { x: number; y: number; expect: boolean }[]) {
  return page.evaluate(
    ({ inset, probes }) => {
      const canvas = document.querySelector("[data-plot] canvas")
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
      const cssW = canvas.clientWidth
      const cssH = canvas.clientHeight
      if (width < 2 || height < 2 || cssW < 2 || cssH < 2) {
        return "empty canvas"
      }
      const pixels = new Uint8Array(width * height * 4)
      gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
      const rows = 3
      const rowH = cssH / rows
      const plot = (kind: "spectra" | "particle") => {
        if (kind === "particle") {
          const side = Math.min(
            Math.max(0, rowH - inset.top - inset.bottom),
            Math.max(0, cssW - 4)
          )
          return {
            left: (cssW - side) / 2,
            top: inset.top + (rowH - inset.top - inset.bottom - side) / 2,
            width: side,
            height: side,
          }
        }
        return {
          left: inset.left,
          top: inset.top,
          width: Math.max(0, cssW - inset.left - inset.right),
          height: Math.max(0, rowH - inset.top - inset.bottom),
        }
      }
      const spectra = plot("spectra")
      const particle = plot("particle")
      const dprX = width / cssW
      const dprY = height / cssH
      const alphaAt = (cssX: number, cssY: number) => {
        let best = 0
        const cx = Math.round(cssX * dprX)
        const cy = Math.round(height - cssY * dprY)
        for (let dy = -3; dy <= 3; dy += 1) {
          for (let dx = -3; dx <= 3; dx += 1) {
            const x = cx + dx
            const y = cy + dy
            if (x < 0 || y < 0 || x >= width || y >= height) {
              continue
            }
            best = Math.max(best, pixels[(y * width + x) * 4 + 3] ?? 0)
          }
        }
        return best
      }
      const problems: string[] = []
      for (const item of probes) {
        const band = item.row === "spectra" ? spectra : particle
        const rowTop = (item.row === "spectra" ? 1 : 2) * rowH
        const cssX = band.left + item.x * band.width
        const cssY = rowTop + band.top + (1 - item.y) * band.height
        const alpha = alphaAt(cssX, cssY)
        if (item.expect && alpha < 180) {
          problems.push(`missing ${item.row} ${item.x},${item.y} alpha ${alpha}`)
        }
        if (!item.expect && alpha > 40) {
          problems.push(`stray ${item.row} ${item.x},${item.y} alpha ${alpha}`)
        }
      }
      const outside = alphaAt(
        particle.left - 24,
        2 * rowH + particle.top + particle.height / 2
      )
      if (outside > 40) {
        problems.push(`outside square alpha ${outside}`)
      }
      const brightOutside = (rowIndex: number, band: typeof spectra) => {
        const y0 = Math.floor(height - ((rowIndex + 1) * rowH) * dprY)
        const y1 = Math.floor(height - rowIndex * rowH * dprY)
        const left = Math.floor(band.left * dprX) - 2
        const right = Math.ceil((band.left + band.width) * dprX) + 2
        const bottom = Math.floor(height - (rowIndex * rowH + band.top + band.height) * dprY) - 2
        const top = Math.ceil(height - (rowIndex * rowH + band.top) * dprY) + 2
        // Row separators are opaque, so the edges of the band are left out.
        for (let y = y0 + 3; y < y1 - 3; y += 2) {
          for (let x = 0; x < width; x += 2) {
            const alpha = pixels[(y * width + x) * 4 + 3] ?? 0
            if (alpha < 180) {
              continue
            }
            if (x < left || x > right || y < bottom || y > top) {
              return `${rowIndex} pixel ${x},${y}`
            }
          }
        }
        return ""
      }
      const spectraOut = brightOutside(1, spectra)
      const particleOut = brightOutside(2, particle)
      if (spectraOut) {
        problems.push(`spectra ink ${spectraOut}`)
      }
      if (particleOut) {
        problems.push(`particle ink ${particleOut}`)
      }
      return problems.length === 0 ? "ok" : problems.join("; ")
    },
    { inset: XY_INSET, probes: probe }
  )
}

test("the row menu is exclusive and the keys stay on their jobs", async ({ page }) => {
  await openWaves(page, { width: 1280, height: 800 }, "dark")
  await expect(page.locator("[data-kind]")).toHaveCount(0)
  await page.locator("[data-row]").first().click({ button: "right" })
  const items = page.locator("[data-row-menu] [data-kind]")
  await expect(items).toHaveCount(4)
  expect(
    await items.evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-kind"))
    )
  ).toEqual(["wave", "spectrogram", "spectra", "particle_motion"])
  await expect(page.locator("[data-row-menu] [data-kind=wave]")).toHaveAttribute(
    "aria-checked",
    "true"
  )
  await expect(page.locator("[data-row-menu] [data-kind=spectra]")).toHaveAttribute(
    "aria-checked",
    "false"
  )
  await page.keyboard.press("Escape")
  await expect(items).toHaveCount(0)
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(expectKinds("wave"))

  await page.keyboard.press(".")
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(
    expectKinds("spectra")
  )
  await page.keyboard.press(";")
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(
    expectKinds("particle_motion")
  )
  await page.keyboard.press(",")
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(expectKinds("wave"))

  await page.locator("[data-row]").first().click()
  await page.keyboard.press(".")
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(onlyFirst("spectra"))
  await page.keyboard.press("O")
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(
    onlyFirst("particle_motion")
  )

  // A right-click on the plot picks the row under the pointer, not the selected one.
  const plotArea = await page.locator("[data-plot]").boundingBox()
  if (!plotArea) {
    throw new Error("missing plot")
  }
  await page.mouse.click(
    plotArea.x + plotArea.width / 2,
    plotArea.y + (plotArea.height / 8) * 1.5,
    { button: "right" }
  )
  await page.locator("[data-row-menu] [data-kind=spectra]").click()
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(
    ["particle_motion", "spectra", ...Array.from({ length: 6 }, () => "wave")].join(
      ","
    )
  )

  await page.evaluate((span) => {
    window.__QN_ENGINE?.pushEvent({
      type: "event",
      event: {
        mode: "analyze",
        window: span,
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
  }, { kind: "fixed" as const, t0: T0, t1: T0 + 120 })
  await expect(page.locator("[data-pick-tool=S]")).toBeVisible()
  const plot = page.locator("[data-plot]")
  const box = await plot.boundingBox()
  if (!box) {
    throw new Error("missing plot")
  }
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2)
  await page.keyboard.press("s")
  await expect
    .poll(
      () =>
        page.evaluate(() => {
          const hit = window.__QN_ENGINE?.events.find(
            (item) => item.type === "place_pick"
          )
          return hit && "phase" in hit ? hit.phase : ""
        }),
      { timeout: 15_000 }
    )
    .toBe("S")
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(
    ["particle_motion", "spectra", ...Array.from({ length: 6 }, () => "wave")].join(
      ","
    )
  )
})

test("spectra and particle rows draw, redraw, and read out x and y", async ({
  page,
}) => {
  const errors: string[] = []
  page.on("pageerror", (error) => errors.push(String(error)))
  await openWaves(page, { width: 1280, height: 800 }, "dark")
  await pushFrame(page, drawn)
  await expect(page.locator("[data-xy-tick='x']").filter({ hasText: "100" })).toBeVisible()
  await expect(page.locator("[data-xy-title='y']").filter({ hasText: "Power (dB)" })).toBeVisible()
  await expect(page.locator("[data-xy-title='x']").filter({ hasText: "East" })).toBeVisible()
  const plot = page.locator("[data-plot]")
  const box = await plot.boundingBox()
  if (!box) {
    throw new Error("missing plot")
  }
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
  await expect(page.locator("[data-pick]")).toHaveCount(1)
  await expect(page.locator("[data-arrival]")).toHaveCount(1)
  await expect(page.locator("[data-coverage-label]")).toHaveCount(0)

  await expect
    .poll(
      () =>
        ink(page, [
          { row: "spectra", x: 0.75, y: 0.75, expect: true },
          { row: "spectra", x: 0.75, y: 0.15, expect: false },
          { row: "particle", x: 0.3, y: 0.3, expect: true },
          { row: "particle", x: 0.3, y: 0.85, expect: false },
        ]),
      { timeout: 15_000 }
    )
    .toBe("ok")

  await pushFrame(page, widened)
  await expect
    .poll(
      () =>
        ink(page, [
          { row: "spectra", x: 0.3, y: 0.6, expect: true },
          { row: "spectra", x: 0.75, y: 0.75, expect: false },
        ]),
      { timeout: 15_000 }
    )
    .toBe("ok")

  await pushFrame(page, drawn)
  const readout = page.locator("[data-readout]")
  await page.mouse.move(box.x + box.width * 0.5, box.y + rowH * 0.5)
  await expect(readout).toBeVisible()
  await expect(readout).toHaveText(/^\d{2}:\d{2}:\d{2}/)
  await expect(readout).not.toContainText("Frequency")

  await page.mouse.move(
    box.x + box.width * 0.55,
    box.y + rowH + rowH * 0.45
  )
  await expect(readout).toContainText("Frequency (Hz)")
  await expect(readout).toContainText("Power (dB)")
  await expect(readout).not.toHaveText(/\d{2}:\d{2}:\d{2}/)

  await page.mouse.move(box.x + box.width * 0.5, box.y + rowH * 2 + rowH * 0.5)
  await expect(readout).toContainText("East")
  await expect(readout).toContainText("North")
  await expect(readout).not.toHaveText(/\d{2}:\d{2}:\d{2}/)

  await pushFrame(page, empty)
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

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`xy rows fit ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await openWaves(page, { width: item.width, height: item.height }, item.theme)
    await pushFrame(page, drawn)
    await expect(page.locator("[data-xy-tick='x']").filter({ hasText: "100" })).toBeVisible()
    await page.screenshot({
      path: `${shots}/${item.width}-${item.theme}.png`,
    })
    await assertLayout(page)
  })
}

test("eight short xy rows keep tick labels from covering each other", async ({
  page,
}) => {
  await openWaves(page, { width: 1280, height: 800 }, "dark")
  await pushFrame(page, crowded)
  const plot = page.locator("[data-plot]")
  const box = await plot.boundingBox()
  if (!box) {
    throw new Error("missing plot")
  }
  const rowH = box.height / 8
  const labelledSide = Math.min(
    Math.max(0, rowH - XY_INSET.top - XY_INSET.bottom),
    Math.max(0, box.width - 4)
  )
  expect(labelledSide).toBeLessThan(100)
  for (const index of [1, 3, 5, 7]) {
    await expect(
      page.locator(`[data-xy-tick][data-xy-row="${index}"]`)
    ).toHaveCount(0)
    await expect(
      page.locator(`[data-xy-title="y"][data-xy-row="${index}"]`)
    ).toHaveText("North")
    await expect(
      page.locator(`[data-xy-title="x"][data-xy-row="${index}"]`)
    ).toHaveText("East")
  }
  await expect(page.locator("[data-xy-tick='y']").first()).toBeVisible()
  const ticks = await page.locator("[data-xy-tick]").all()
  const tickBoxes = []
  for (const tick of ticks) {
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
      const x =
        Math.min(a.x + a.width, b.x + b.width) - Math.max(a.x, b.x)
      const y =
        Math.min(a.y + a.height, b.y + b.height) - Math.max(a.y, b.y)
      if (x > 1 && y > 1) {
        piled.push(`${i} over ${j}`)
      }
    }
  }
  expect(piled).toEqual([])
})

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`eight xy rows fit ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(xy8, { recursive: true })
    await openWaves(page, { width: item.width, height: item.height }, item.theme)
    await pushFrame(page, crowded)
    await expect(page.locator("[data-xy-title='x']").filter({ hasText: "East" }).first()).toBeVisible()
    await page.screenshot({
      path: `${xy8}/${item.width}-${item.theme}.png`,
    })
    await assertLayout(page)
  })
}
