import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import {
  assertWaveLayout,
  BHZ,
  encodeFrame,
  kinds,
  openWave,
  PLOT,
  plotBox,
  pushFrame,
  rowMidY,
  sent,
  shownWindow,
  timeAt,
  viewportSpec,
} from "./helpers-wave.ts"
import {
  seedStore,
  settingsSent,
  storedSettings,
  storeSettings,
} from "./helpers-prefs.ts"

// docs/DESIGN.md, "Wave pane" and ARCHITECTURE.md "Channel view types": the
// spectrogram replaces the trace in its row, capped at Nyquist, auto dB
// range, frequency ticks, edge to edge, and reads out Hz and dB.

// One column per second over a 40 s fixed window starting at 0, which is the
// window the harness opens with `&fixed&span=40`.
const COLS = 40
const BINS = 16
const NAN0 = 12
const NAN1 = 22
// ▶ pans by 20% of the span.
const SHIFT = 8
const DB_MIN = 0
const DB_MAX = 80

const shots = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-spectro`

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

/**
 * The view starting at `shift`. A later frame withholds the spectrogram
 * payload and advertises the newer origin; the page keeps the grid it has.
 */
function spectroFrame(shift: number): Buffer {
  const view = shift
  const wave = waveSamples()
  const samples = shift === 0 ? [...wave, ...spectroSamples()] : wave
  return encodeFrame(
    {
      viewport: "main",
      now: 1_800_000_000,
      t0: view,
      t1: view + COLS,
      dt: 1,
      k0: view,
      rows: [
        row("TW.KMNB..BHZ", "columns", COLS, {}),
        row(
          "TW.NACB..BHZ",
          "spectrogram",
          shift === 0 ? (COLS * BINS) / 2 : 0,
          {
            grid: grid(shift === 0, view),
          }
        ),
        row("TW.SSLB..BHZ", "spectrogram", 0, { grid: grid(false, 0) }),
      ],
      ticks: [
        { t: view, major: true, label: "start" },
        { t: view + COLS / 2, major: true, label: "mid" },
      ],
    },
    samples
  )
}

const firstFrame = spectroFrame(0)
const shiftedFrame = spectroFrame(SHIFT)

async function openSpectro(
  page: Page,
  options: {
    width?: number
    height?: number
    theme?: "dark" | "light"
    manual?: boolean
  } = {}
) {
  const { manual, ...size } = options
  await openWave(page, {
    ...size,
    query: `&fixed&span=${COLS}`,
    manual: manual ? { t0: 0, t1: COLS } : undefined,
  })
  await pushFrame(page, firstFrame)
  await expect(page.locator("[data-row]")).toHaveCount(3)
  // The axis title carries the unit; the ticks are plain numbers.
  await expect(page.locator("[data-freq-title]")).toHaveText("Frequency (Hz)")
  await expect(
    page.locator("[data-freq]").filter({ hasText: /^40$/ })
  ).toBeVisible()
}

async function spectroPixels(page: Page, shift: number): Promise<string> {
  return page.evaluate(
    ({
      selector,
      cols,
      nan0,
      nan1,
      moved,
      rows,
      spectroRow,
      waveRow,
      emptyRow,
    }) => {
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
      const low = at(xOf(moved + 2), yIn(spectroRow, 0.12))
      const high = at(xOf(moved + 2), yIn(spectroRow, 0.88))
      const gap = at(xOf((nan0 + nan1) / 2 - 0.5), yIn(spectroRow, 0.5))
      const stayed = at(
        xOf((nan0 + nan1) / 2 - 0.5 + moved),
        yIn(spectroRow, 0.5)
      )
      const wave = at(Math.floor(width / 2), yIn(waveRow, 0.5))
      const empty = at(Math.floor(width / 2), yIn(emptyRow, 0.5))
      const edge = at(1, yIn(spectroRow, 0.5))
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
      if (edge.a < 200) {
        problems.push(`not edge to edge alpha ${edge.a}`)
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
      selector: `${PLOT} canvas`,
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

test("a spectrogram row: ticks, gradient, gaps, Hz dB readout, and it pans with the pane", async ({
  page,
}) => {
  const errors: string[] = []
  page.on("pageerror", (error) => errors.push(String(error)))
  await openSpectro(page)
  await expect(page.locator("[data-freq]")).toHaveText(["40", "20", "10"])
  // The turned title stays in its gutter, clear of the tick labels.
  const title = await page.locator("[data-freq-title]").boundingBox()
  const tickLefts = await page
    .locator("[data-freq]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getBoundingClientRect().left)
    )
  expect(title).not.toBeNull()
  expect(Math.min(...tickLefts)).toBeGreaterThanOrEqual(
    (title?.x ?? 0) + (title?.width ?? 0) + 2
  )
  // The colour scale's reference, on the plot and on the label column's bar.
  await expect(page.locator("[data-spectro-ref]")).toHaveText(
    "dB re 1 count²/Hz"
  )
  await expect(
    page.locator("[data-channel-spectro-db='TW.NACB..BHZ'] [data-spectro-unit]")
  ).toHaveText("dB")
  await expect.poll(() => spectroPixels(page, 0)).toBe("ok")

  const box = await plotBox(page)
  const midY = box.y + box.height * 0.5
  const readout = page.locator("[data-readout=status]")
  const detail = page.locator("[data-readout-detail]")
  await page.mouse.move(box.x + box.width * 0.2, midY)
  await expect(readout).toBeVisible()
  await expect(readout).toContainText("NACB BHZ")
  await expect(readout).toHaveText(/^08:00:0[78]\.\d{3}/)
  // Mid-row is 20 Hz; the pointer lands on a whole pixel, a fraction of a Hz off.
  await expect(detail).toHaveText(/^(19|20)\.\d{2} Hz 37\.3 dB$/)
  // The spectrogram has a time axis: the crosshair crosses it like any row.
  await expect(page.locator("[data-crosshair]")).toHaveCount(3)
  await page.mouse.move(box.x + box.width * ((NAN0 + NAN1) / 2 / COLS), midY)
  await expect(detail).toHaveText(/^(19|20)\.\d{2} Hz —$/)
  await page.mouse.move(box.x + box.width * 0.2, await rowMidY(page, 0))
  await expect(detail).toHaveCount(0)
  await expect(readout).toContainText("KMNB BHZ")

  await page.locator("[data-pan=forward]").click()
  await expect
    .poll(async () => shownWindow(page))
    .toEqual({
      kind: "fixed",
      t0: SHIFT,
      t1: SHIFT + COLS,
    })
  await pushFrame(page, shiftedFrame)
  await expect.poll(() => spectroPixels(page, SHIFT)).toBe("ok")
  await page.mouse.move(box.x + box.width * 0.05, midY)
  await expect(detail).toHaveText(/^(19|20)\.\d{2} Hz 37\.3 dB$/)
  expect(errors).toEqual([])
})

// Picks are placed in the manual window only (79ac7c9). W S G O switch every
// row when none is selected (c269eb2), the selected rows otherwise.
test("S over a spectrogram row places S; the view keys act on the selection, else on every row", async ({
  page,
}) => {
  // Wide enough for W S G O on the review desk's toolbar line (at 1280 px
  // they wait in ⋯, docs/UI_REDESIGN.md 3.1).
  await openSpectro(page, { manual: true, width: 1920, height: 1080 })
  const box = await plotBox(page)
  const x = Math.round(box.x + box.width * 0.3)
  await page.mouse.move(x, await rowMidY(page, 1))
  await page.keyboard.press("s")
  await expect.poll(() => sent(page, "place_pick")).toHaveLength(1)
  const placed = (await sent(page, "place_pick"))[0]
  if (placed?.type !== "place_pick") {
    throw new Error("no place_pick")
  }
  expect(placed.phase).toBe("S")
  expect(placed.nslc).toEqual({ net: "TW", sta: "NACB", loc: "", cha: "BHZ" })
  expect(
    Math.abs(placed.time - timeAt(box, { t0: 0, t1: COLS }, x))
  ).toBeLessThanOrEqual(COLS / box.width)
  expect(await kinds(page)).toEqual(Array(8).fill("wave"))

  await page.keyboard.press("g")
  await expect.poll(() => kinds(page)).toEqual(Array(8).fill("spectrogram"))
  await page.keyboard.press("w")
  await expect.poll(() => kinds(page)).toEqual(Array(8).fill("wave"))
  await page.locator("[data-row]").nth(1).click()
  await page.keyboard.press("g")
  await expect
    .poll(() => kinds(page))
    .toEqual(["wave", "spectrogram", ...Array(6).fill("wave")])
  await expect(page.locator("[data-view-kind=spectrogram]")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await page.locator("[data-row]").nth(1).click({ button: "right" })
  await page.locator("[data-row-menu] [data-menu=view]").hover()
  await expect(
    page.locator("[role=menuitemradio][data-kind=spectrogram]")
  ).toHaveAttribute("aria-checked", "true")
  await expect(
    page.locator("[role=menuitemradio][data-kind=wave]")
  ).toHaveAttribute("aria-checked", "false")
  await page.locator("[role=menuitemradio][data-kind=wave]").click()
  await expect.poll(() => kinds(page)).toEqual(BHZ.map(() => "wave"))
})

/** Each row's STFT window in the viewport the page last sent, by NSLC. */
async function windowsSent(page: Page): Promise<Record<string, number | null>> {
  const spec = await viewportSpec(page)
  return Object.fromEntries(
    (spec?.rows ?? []).map((row) => [
      `${row.nslc.net}.${row.nslc.sta}.${row.nslc.loc}.${row.nslc.cha}`,
      row.spectro_window_s ?? null,
    ])
  )
}

// The spectrogram window, dB range and per-channel overrides are the
// engine's `display` and `channel_prefs` settings: the same in every window
// (docs/STATE.md P12, decision C6). The store keys a channel with an empty
// location `NET.STA.--.CHA`; the page's rows key it `NET.STA..CHA`.
test("spectrogram settings are the engine's: a stored override reaches its row, and each change is a command", async ({
  page,
}) => {
  await seedStore(page, {
    config: [
      { type: "set", section: "display", patch: { spectro_window_s: 2 } },
      {
        type: "channel_prefs_set",
        nslc: "TW.NACB..BHZ",
        spectro_window_s: 10,
        spectro_db: { mode: "manual", min: -10, max: 60 },
      },
    ],
  })
  // Wide enough for the dB control on the toolbar line: at 1280 px it waits
  // in ⋯ and opens its popover there (toolbar.spec covers that).
  await openSpectro(page, { width: 1920, height: 1080 })
  expect(Object.keys((await storedSettings(page)).channel_prefs)).toEqual([
    "TW.NACB.--.BHZ",
  ])
  await page.keyboard.press("g")
  await expect.poll(() => kinds(page)).toEqual(Array(8).fill("spectrogram"))
  await expect
    .poll(async () => (await windowsSent(page))["TW.NACB..BHZ"])
    .toBe(10)
  expect((await windowsSent(page))["TW.KMNB..BHZ"]).toBe(2)
  const scale = page.locator("[data-channel-spectro-db='TW.NACB..BHZ']")
  await expect(scale).toHaveAttribute("data-custom", "true")
  await expect(scale).toContainText("60")
  await expect(scale).toContainText("-10")

  await page.locator("[data-spectro-db-trigger]").click()
  const menu = page.locator("[data-spectro-db-menu]")
  await expect(menu).toBeVisible()
  await expect(
    page.locator("[data-spectro-db-trigger] [data-spectro-db-solo-count]")
  ).toHaveAttribute("data-spectro-db-solo-count", "1")
  // The global window: one `set`; the overridden row keeps its own.
  await menu
    .locator(
      "[data-spectro-window-editor=global] [data-spectro-window-preset='5']"
    )
    .click()
  await expect
    .poll(async () => (await windowsSent(page))["TW.KMNB..BHZ"])
    .toBe(5)
  expect((await windowsSent(page))["TW.NACB..BHZ"]).toBe(10)
  expect(await settingsSent(page, "display")).toEqual([{ spectro_window_s: 5 }])
  // 手動 is a `set` of the global range.
  await menu.locator("[data-spectro-db-mode=manual]").click()
  await expect
    .poll(async () => (await storedSettings(page)).display.spectro_db.mode)
    .toBe("manual")
  const sent = await settingsSent(page, "display")
  expect(sent).toHaveLength(2)
  expect(sent[1]).toMatchObject({ spectro_db: { mode: "manual" } })

  // A change made in another window reaches this one.
  await storeSettings(page, {
    type: "channel_prefs_set",
    nslc: "TW.KMNB..BHZ",
    spectro_window_s: 20,
  })
  await expect
    .poll(async () => (await windowsSent(page))["TW.KMNB..BHZ"])
    .toBe(20)
  await expect(
    page.locator("[data-spectro-db-trigger] [data-spectro-db-solo-count]")
  ).toHaveAttribute("data-spectro-db-solo-count", "2")

  // Resetting the channels clears every override, both fields at once.
  await menu.locator("[data-spectro-db-reset-all]").first().click()
  await expect
    .poll(async () => (await storedSettings(page)).channel_prefs)
    .toEqual({})
  expect(
    (await settingsSent(page, "channel_prefs"))
      .slice(1)
      .map((cmd) => cmd.nslc)
      .sort()
  ).toEqual(["TW.KMNB.--.BHZ", "TW.NACB.--.BHZ"])
  await expect
    .poll(async () => (await windowsSent(page))["TW.NACB..BHZ"])
    .toBe(5)
  await expect(scale).toHaveAttribute("data-custom", "false")
})

test("Settings → 顯示 writes the palette and startup span to the engine, and the main window opens on the stored span", async ({
  page,
}) => {
  await seedStore(page, {
    config: [
      {
        type: "set",
        section: "display",
        patch: { startup_span_s: 1800, spectro_palette: "viridis" },
      },
    ],
  })
  await openWave(page)
  // The startup span arrives with the engine's view (docs/STATE.md P12).
  await expect
    .poll(() => shownWindow(page))
    .toEqual({ kind: "live", span_s: 1800 })
  await page.keyboard.press("?")
  const settings = page.locator("[data-modal=settings]")
  await expect(settings).toBeVisible()
  await settings.locator("[data-settings-tab=display]").click()
  await expect(
    settings.locator("[data-spectro-palette=viridis]")
  ).toHaveAttribute("aria-pressed", "true")
  await expect(settings.locator("[data-startup-span]")).toHaveAttribute(
    "data-startup-span",
    "1800"
  )
  await settings.locator("[data-spectro-palette=swarm]").click()
  await expect(
    settings.locator("[data-spectro-palette=swarm]")
  ).toHaveAttribute("aria-pressed", "true")
  await settings.locator("[data-startup-span-opt='300']").click()
  await expect(settings.locator("[data-startup-span]")).toHaveAttribute(
    "data-startup-span",
    "300"
  )
  // The live window follows at once.
  await expect
    .poll(() => shownWindow(page))
    .toEqual({ kind: "live", span_s: 300 })
  expect(await settingsSent(page, "display")).toEqual([
    { spectro_palette: "swarm" },
    { startup_span_s: 300 },
  ])
})

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
] as const) {
  test(`spectrogram fits ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await openSpectro(page, item)
    await expect.poll(() => spectroPixels(page, 0)).toBe("ok")
    await assertWaveLayout(page)
    await page.screenshot({ path: `${shots}/${item.width}-${item.theme}.png` })
  })
}
