import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import { HELICORDER_ID } from "../src/engine/client.ts"
import { assertLayout } from "./overlap.ts"

const START = 1_700_000_000
const LINE_S = 900
const LINES = 48
const COLS = 32
const NOW_LINE = 47
const NOW_OFFSET = 300

const shots =
  "/private/tmp/claude-501/-Users-yuyu1015-Documents-GitHub-QuakeNeko/e005810c-34fb-477f-9d2b-fc1e6d2350dd/scratchpad/shots-heli"

const stations = [
  {
    id: { net: "TW", sta: "KMNB" },
    name: "Kinmen",
    channels: [
      { loc: "", cha: "BHE" },
      { loc: "", cha: "BHN" },
    ],
  },
  {
    id: { net: "TW", sta: "NACB" },
    name: "Nanao",
    channels: [
      { loc: "", cha: "BHZ" },
      { loc: "", cha: "BHN" },
    ],
  },
]

function lineLabel(index: number): string {
  const minute = (8 * 60 + index * 15) % (24 * 60)
  const hour = Math.floor(minute / 60)
  const mins = minute % 60
  const clock = `${String(hour).padStart(2, "0")}:${String(mins).padStart(2, "0")}`
  return index === 0 ? `11-08 ${clock}` : clock
}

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
    coverage:
      index === 0
        ? [{ state: "loading", t0: 0, t1: 70 }]
        : index === 3
          ? [{ state: "empty", t0: 520, t1: 640 }]
          : index === 6
            ? [{ state: "failed", t0: 700, t1: 820 }]
            : [],
  }))
  return encodeFrame(
    {
      viewport: HELICORDER_ID,
      now: START + NOW_LINE * LINE_S + NOW_OFFSET,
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

const framePayload = helicorderFrame().toString("base64")

async function openHelicorder(
  page: Page,
  size: { width: number; height: number },
  theme: string
) {
  await page.setViewportSize(size)
  await page.goto(
    `/harness.html?theme=${theme}&locale=en&frame=live&fixed=1&readback=1`
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await page.evaluate((list) => {
    window.__QN_ENGINE?.pushEvent({ type: "stations", stations: list })
  }, stations)
  await page.getByRole("button", { name: "Helicorder", exact: true }).click()
  await expect(
    page.getByRole("button", { name: "15 min", exact: true })
  ).toBeVisible()
}

async function pushHelicorder(page: Page) {
  await page.evaluate((encoded) => {
    const binary = atob(encoded)
    const bytes = new Uint8Array(binary.length)
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i)
    }
    window.__QN_ENGINE?.pushFrame(bytes.buffer)
  }, framePayload)
}

async function traceInk(page: Page): Promise<string> {
  return page.evaluate(({ cols, nan0, nan1 }) => {
    const canvas = document.querySelector("[data-heli] canvas")
    if (!(canvas instanceof HTMLCanvasElement)) {
      return "no canvas"
    }
    const gl = (canvas as HTMLCanvasElement & { __qnGl?: WebGL2RenderingContext })
      .__qnGl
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
    const n = 48
    if (height < n) {
      return "short plot"
    }
    const inkX = Math.min(width - 1, Math.floor((2.5 / cols) * width))
    const nanX = Math.min(width - 1, Math.floor(((nan0 + nan1) / 2 / cols) * width))
    const problems: string[] = []
    const lit = (x: number, y: number) => pixels[(y * width + x) * 4 + 3] > 128
    for (let row = 0; row < n; row += 1) {
      const yLo = Math.floor(height * (1 - (row + 1) / n))
      const yHi = Math.floor(height * (1 - row / n))
      let ink = false
      let hole = false
      for (let y = yLo; y < yHi; y += 1) {
        if (lit(inkX, y)) {
          ink = true
        }
        if (lit(nanX, y)) {
          hole = true
        }
      }
      if (!ink) {
        problems.push(`row ${row} has no ink`)
      }
      if (hole) {
        problems.push(`row ${row} has ink in a NaN column`)
      }
    }
    return problems.length === 0 ? "ok" : problems.slice(0, 6).join("; ")
  }, { cols: COLS, nan0: 8, nan1: 16 })
}

test("helicorder builds, draws, and opens the clicked line in waves", async ({
  page,
}) => {
  await openHelicorder(page, { width: 1280, height: 800 }, "dark")
  await expect
    .poll(
      () =>
        page.evaluate((id) => {
          const spec = window.__QN_ENGINE?.helicorders.get(id)
          if (!spec) {
            return "missing"
          }
          const dpr = window.devicePixelRatio || 1
          const axis = spec.display.axis_px_width ?? 0
          if (spec.line_s !== 900 || spec.lines !== 48) {
            return `size ${spec.line_s} ${spec.lines}`
          }
          if (spec.end !== null || spec.id !== id) {
            return "identity"
          }
          if (
            spec.nslc.net !== "TW" ||
            spec.nslc.sta !== "NACB" ||
            spec.nslc.loc !== "" ||
            spec.nslc.cha !== "BHZ"
          ) {
            return "channel"
          }
          if (!(spec.px_width > 64)) {
            return "px"
          }
          if (Math.abs(spec.px_width - axis * dpr) > 1.5) {
            return `axis ${axis} px ${spec.px_width}`
          }
          return "ok"
        }, HELICORDER_ID),
      { timeout: 15_000 }
    )
    .toBe("ok")

  await pushHelicorder(page)
  await expect.poll(() => traceInk(page), { timeout: 15_000 }).toBe("ok")

  await page.waitForFunction(
    (lineS) => {
      const root = document.querySelector("[data-heli]")
      const plot = document.querySelector("[data-heli] [data-plot]")
      const arrived = Number(root?.getAttribute("data-arrived"))
      if (!(plot instanceof HTMLElement) || !(arrived > 0)) {
        return false
      }
      const width = plot.getBoundingClientRect().width
      const elapsed = (performance.now() - arrived) / 1000
      return (elapsed / lineS) * width > 4
    },
    LINE_S,
    { timeout: 15_000 }
  )
  const nowPlace = await page.evaluate(
    ({ lineS, offset, row, n }) => {
      const root = document.querySelector("[data-heli]")
      const plot = document.querySelector("[data-heli] [data-plot]")
      const mark = document.querySelector("[data-heli] [data-now]")
      if (
        !(plot instanceof HTMLElement) ||
        !(mark instanceof HTMLElement) ||
        !(root instanceof HTMLElement)
      ) {
        return "missing"
      }
      const arrived = Number(root.getAttribute("data-arrived"))
      const elapsed = (performance.now() - arrived) / 1000
      const plotBox = plot.getBoundingClientRect()
      const markBox = mark.getBoundingClientRect()
      const expected = Math.min(lineS, offset + elapsed)
      const x = plotBox.left + (expected / lineS) * plotBox.width
      const y = plotBox.top + (row / n) * plotBox.height
      const dx = Math.abs(markBox.left - x)
      const dy = Math.abs(markBox.top - y)
      const dh = Math.abs(markBox.height - plotBox.height / n)
      if (dx > 1.5 || dy > 2 || dh > 2) {
        return `dx ${dx.toFixed(2)} dy ${dy.toFixed(2)} dh ${dh.toFixed(2)}`
      }
      return "ok"
    },
    { lineS: LINE_S, offset: NOW_OFFSET, row: NOW_LINE, n: LINES }
  )
  expect(nowPlace).toBe("ok")

  await page.getByRole("button", { name: "15 min", exact: true }).click()
  await page.getByRole("menuitem", { name: "30 min", exact: true }).click()
  await expect(page.getByRole("menuitem", { name: "30 min" })).toBeHidden()
  await expect
    .poll(
      () =>
        page.evaluate((id) => {
          const spec = window.__QN_ENGINE?.helicorders.get(id)
          if (!spec) {
            return "missing"
          }
          return spec.line_s === 1800 && spec.lines === 24 ? "ok" : `${spec.line_s} ${spec.lines}`
        }, HELICORDER_ID),
      { timeout: 15_000 }
    )
    .toBe("ok")

  const removedBefore = await page.evaluate(
    (id) => window.__QN_ENGINE?.removed.filter((item) => item === id).length ?? 0,
    HELICORDER_ID
  )
  const plot = page.locator("[data-heli] [data-plot]")
  const box = await plot.boundingBox()
  if (!box) {
    throw new Error("missing helicorder plot")
  }
  const row = 3
  const fraction = 0.12
  const time = START + row * LINE_S + fraction * LINE_S
  await page.mouse.click(
    box.x + fraction * box.width,
    box.y + ((row + 0.5) * box.height) / LINES
  )
  await expect(
    page.getByRole("button", { name: "Waves", exact: true })
  ).toHaveAttribute("aria-pressed", "true")
  await expect
    .poll(
      () =>
        page.evaluate(
          ({ id, before, expected }) => {
            const engine = window.__QN_ENGINE
            const removed =
              engine?.removed.filter((item) => item === id).length ?? 0
            if (!(removed > before) || engine?.helicorders.has(id) !== false) {
              return "still mounted"
            }
            const spec = engine?.viewports.get("main")
            if (!spec || spec.window.kind !== "fixed") {
              return "no window"
            }
            if (Math.abs(spec.window.t0 - (expected - 60)) > 2) {
              return `t0 ${spec.window.t0}`
            }
            if (Math.abs(spec.window.t1 - (expected + 60)) > 2) {
              return `t1 ${spec.window.t1}`
            }
            return "ok"
          },
          { id: HELICORDER_ID, before: removedBefore, expected: time }
        ),
      { timeout: 15_000 }
    )
    .toBe("ok")
})

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`helicorder fits ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await openHelicorder(
      page,
      { width: item.width, height: item.height },
      item.theme
    )
    await pushHelicorder(page)
    await expect.poll(() => traceInk(page), { timeout: 15_000 }).toBe("ok")
    await expect(page.getByText("11-08 08:00")).toBeVisible()
    await expect(page.locator("[data-now]")).toBeVisible()
    await assertLayout(page)
    await page.screenshot({
      path: `${shots}/${item.width}-${item.theme}.png`,
    })
  })
}
