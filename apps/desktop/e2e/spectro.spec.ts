import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import { assertLayout } from "./overlap.ts"

const T0 = 1_700_000_000
const COLS = 32
const BINS = 16
const NAN0 = 10
const NAN1 = 18
const SHIFT = 8
const DB_MIN = 0
const DB_MAX = 80

const shots =
  `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-spectro`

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
    view.setFloat32(i * 4, samples[i] ?? Number.NaN, true)
  }
  return Buffer.concat([header, json, Buffer.alloc(pad), payload])
}

function waveSamples(): number[] {
  const out: number[] = []
  for (let col = 0; col < COLS; col += 1) {
    const mid = Math.sin(col / 3) * 0.2
    out.push(mid - 0.55, mid + 0.55)
  }
  return out
}

function spectroSamples(): number[] {
  const out: number[] = []
  for (let col = 0; col < COLS; col += 1) {
    for (let bin = 0; bin < BINS; bin += 1) {
      if (col >= NAN0 && col < NAN1) {
        out.push(Number.NaN)
        continue
      }
      out.push(DB_MIN + (bin / (BINS - 1)) * (DB_MAX - DB_MIN))
    }
  }
  return out
}

function grid(hasPayload: boolean, k0: number) {
  return {
    k0,
    dt: 1,
    cols: COLS,
    bins: BINS,
    f_max: 40,
    db_min: DB_MIN,
    db_max: DB_MAX,
    has_payload: hasPayload,
    freq_ticks: hasPayload
      ? [
          { f: 10, label: "10" },
          { f: 20, label: "20" },
          { f: 40, label: "40" },
        ]
      : [],
  }
}

function row(
  label: string,
  mode: string,
  count: number,
  extra: object
): object {
  return {
    label,
    rate: 80,
    y_min: mode === "spectrogram" ? DB_MIN : -1,
    y_max: mode === "spectrogram" ? DB_MAX : 1,
    latency_s: null,
    mode,
    count,
    coverage: [],
    ...extra,
  }
}

/** `shift` moves the view later. The withheld grid advertises that newer origin. */
function spectroFrame(shift: number): Buffer {
  const view = T0 + shift
  const wave = waveSamples()
  const samples = shift === 0 ? [...wave, ...spectroSamples()] : wave
  return encodeFrame(
    {
      viewport: "main",
      now: view + COLS,
      t0: view,
      t1: view + COLS,
      dt: 1,
      k0: T0,
      rows: [
        row("TW.KMNB..BHZ", "columns", COLS, {}),
        row("TW.NACB..BHZ", "spectrogram", shift === 0 ? (COLS * BINS) / 2 : 0, {
          grid: grid(shift === 0, shift === 0 ? T0 : view),
        }),
        row("TW.SSLB..BHZ", "spectrogram", 0, {
          grid: grid(false, T0),
        }),
      ],
      ticks: [
        { t: view, major: true, label: "start" },
        { t: view + COLS / 2, major: true, label: "mid" },
      ],
    },
    samples
  )
}

const firstFrame = spectroFrame(0).toString("base64")
const shiftedFrame = spectroFrame(SHIFT).toString("base64")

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

async function chooseKind(page: Page, row: number, kind: string) {
  await page.locator("[data-row]").nth(row).click({ button: "right" })
  await page.locator(`[data-row-menu] [data-kind=${kind}]`).click()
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

async function spectroPixels(page: Page, shift: number): Promise<string> {
  return page.evaluate(
    ({ cols, nan0, nan1, moved, rows, spectroRow, waveRow, emptyRow }) => {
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
      if (width < 2 || height < 2) {
        return "empty canvas"
      }
      const pixels = new Uint8Array(width * height * 4)
      gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
      const xOf = (col: number) => {
        const fraction = (col + 0.5 - moved) / cols
        return Math.min(width - 1, Math.max(0, Math.floor(fraction * width)))
      }
      const yIn = (row: number, fromBottom: number) => {
        const y0 = Math.floor(height * (1 - (row + 1) / rows))
        const y1 = Math.floor(height * (1 - row / rows))
        return Math.min(
          height - 1,
          Math.max(0, Math.floor(y0 + fromBottom * (y1 - y0)))
        )
      }
      const at = (x: number, y: number) => {
        const index = (y * width + x) * 4
        return {
          r: pixels[index] ?? 0,
          g: pixels[index + 1] ?? 0,
          b: pixels[index + 2] ?? 0,
          a: pixels[index + 3] ?? 0,
        }
      }
      const low = at(xOf(4), yIn(spectroRow, 0.12))
      const high = at(xOf(4), yIn(spectroRow, 0.88))
      const gap = at(xOf((nan0 + nan1) / 2 - 0.5), yIn(spectroRow, 0.5))
      const stayed = at(xOf((nan0 + nan1) / 2 - 0.5 + moved), yIn(spectroRow, 0.5))
      const wave = at(Math.floor(width / 2), yIn(waveRow, 0.5))
      const empty = at(Math.floor(width / 2), yIn(emptyRow, 0.5))
      const problems: string[] = []
      if (low.a < 200 || high.a < 200) {
        problems.push(`gradient alpha ${low.a} ${high.a}`)
      }
      const lowSum = low.r + low.g + low.b
      const highSum = high.r + high.g + high.b
      if (highSum < lowSum + 40) {
        problems.push(`flat ${lowSum} -> ${highSum}`)
      }
      if (gap.a > 8) {
        problems.push(`nan alpha ${gap.a}`)
      }
      if (moved > 0 && stayed.a < 200) {
        problems.push(`picture did not move alpha ${stayed.a}`)
      }
      if (wave.a < 128) {
        problems.push(`wave alpha ${wave.a}`)
      }
      if (empty.a > 8) {
        problems.push(`empty alpha ${empty.a}`)
      }
      return problems.length === 0 ? "ok" : problems.join("; ")
    },
    {
      cols: COLS,
      nan0: NAN0,
      nan1: NAN1,
      moved: shift,
      rows: 3,
      spectroRow: 1,
      waveRow: 0,
      emptyRow: 2,
    }
  )
}

test("spectrogram control, keys, and pixels", async ({ page }) => {
  const errors: string[] = []
  page.on("pageerror", (error) => errors.push(String(error)))
  await openWaves(page, { width: 1280, height: 800 }, "dark")
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(expectKinds("wave"))

  await chooseKind(page, 0, "spectrogram")
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(onlyFirst("spectrogram"))

  await page.locator("[data-row]").first().click({ button: "right" })
  await expect(page.locator("[data-row-menu] [data-kind=spectrogram]")).toHaveAttribute(
    "aria-checked",
    "true"
  )
  await expect(page.locator("[data-row-menu] [data-kind=wave]")).toHaveAttribute(
    "aria-checked",
    "false"
  )
  await page.locator("[data-kind-all]").click()
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(
    expectKinds("spectrogram")
  )

  await chooseKind(page, 0, "wave")
  await page.locator("[data-row]").first().click({ button: "right" })
  await page.locator("[data-kind-all]").click()
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(expectKinds("wave"))
  await page.locator("[data-row]").first().click()
  await chooseKind(page, 0, "spectrogram")
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(onlyFirst("spectrogram"))

  await page.keyboard.press(",")
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(onlyFirst("wave"))
  await page.keyboard.press("/")
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(onlyFirst("spectrogram"))
  await page.keyboard.press("w")
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(onlyFirst("wave"))
  await page.keyboard.press("g")
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(onlyFirst("spectrogram"))

  const beforeDot = await page.evaluate(
    () => window.__QN_ENGINE?.events.length ?? 0
  )
  await page.keyboard.press(".")
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(onlyFirst("spectra"))
  const afterDot = await page.evaluate(
    () => window.__QN_ENGINE?.events.length ?? 0
  )
  expect(afterDot).toBe(beforeDot)
  await page.keyboard.press("/")
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(onlyFirst("spectrogram"))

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
  await page.evaluate(
    () => new Promise((resolve) => requestAnimationFrame(() => resolve(null)))
  )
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
  await expect.poll(() => kinds(page), { timeout: 15_000 }).toBe(onlyFirst("spectrogram"))

  await pushFrame(page, firstFrame)
  await expect(page.locator("[data-freq]").filter({ hasText: "40 Hz" })).toBeVisible()
  await expect.poll(() => spectroPixels(page, 0), { timeout: 15_000 }).toBe("ok")
  const readout = page.locator("[data-readout]")
  const midY = box.y + box.height * 0.5
  await page.mouse.move(box.x + box.width * 0.2, midY)
  await expect(readout).toBeVisible()
  await expect(readout).toHaveText(/^\d{2}:\d{2}:\d{2} 20\.00 Hz 37\.3 dB$/)
  await page.mouse.move(box.x + box.width * (14.5 / COLS), midY)
  await expect(readout).toHaveText(/^\d{2}:\d{2}:\d{2} 20\.00 Hz \u2014$/)

  await pushFrame(page, shiftedFrame)
  await expect.poll(() => spectroPixels(page, SHIFT), { timeout: 15_000 }).toBe("ok")
  await page.mouse.move(box.x + box.width * 0.05, midY)
  await expect(readout).toHaveText(/^\d{2}:\d{2}:\d{2} 20\.00 Hz 37\.3 dB$/)
  expect(errors).toEqual([])
})

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`spectrogram fits ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await openWaves(page, { width: item.width, height: item.height }, item.theme)
    await pushFrame(page, firstFrame)
    await expect(page.locator("[data-freq]").filter({ hasText: "40 Hz" })).toBeVisible()
    await expect.poll(() => spectroPixels(page, 0), { timeout: 15_000 }).toBe("ok")
    await assertLayout(page)
    await page.screenshot({
      path: `${shots}/${item.width}-${item.theme}.png`,
    })
  })
}
