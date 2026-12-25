import { expect, it } from "vitest"

import { SpectroCells } from "@/engine/cells.ts"
import type { SpectroGrid } from "@/engine/frame.ts"
import { GrowFloats } from "./grow.ts"
import {
  colourBarLines,
  DEFAULT_SPECTRO_DB,
  freqAxisWidthPx,
  freqLabelLeftPx,
  freqTitleCentrePx,
  freqTickPlaces,
  freqTitleFits,
  labelWidthPx,
  normalizeSpectroDb,
  resolveSpectroDb,
  ROW_HANDLE_PX,
  sanitizeSpectroForGpu,
  SPECTRO_MISSING_CUTOFF,
  SPECTRO_MISSING_SENTINEL,
  SPECTRO_PALETTES,
  spectroAxisLayout,
  spectroCell,
  spectroGradient,
  spectroPaletteIndex,
  spectroSourceRows,
} from "./spectro.ts"
import { evalSpectroColormap } from "./renderer.ts"

/** A grid from column 100, one second a column, and the cells that hold it. */
function gridOf(
  cols: number,
  bins: number,
  band: { fMin: number; fMax: number; fNyq: number },
  values: number[]
): [SpectroGrid, SpectroCells] {
  const grid: SpectroGrid = {
    k0: 100,
    dt: 1,
    cols,
    bins,
    ...band,
    dbMin: 0,
    dbMax: 80,
    hasPayload: true,
    freqTicks: [],
  }
  const cells = new SpectroCells()
  cells.receive(grid, Float32Array.from(values))
  return [grid, cells]
}

const TO_40 = { fMin: 0, fMax: 40, fNyq: 40 }

it("reads the nearest spectrogram cell, including the end bins", () => {
  const values = [
    1, 2, 3, 4,
    10, 20, 30, 40,
    0, 0, 0, 0,
  ]
  const [grid, cells] = gridOf(3, 4, TO_40, values)
  expect(spectroCell(grid, cells, 100.2, 0)).toEqual({ hz: 0, db: 1 })
  expect(spectroCell(grid, cells, 100.2, 1)).toEqual({ hz: 40, db: 4 })
  expect(spectroCell(grid, cells, 101.9, 0.5)).toEqual({ hz: 20, db: 20 })
  expect(spectroCell(grid, cells, 99.9, 0.5)).toEqual({ hz: 20, db: null })
  expect(spectroCell(grid, cells, 103, 1)).toEqual({ hz: 40, db: null })
  expect(spectroCell(grid, cells, Number.NaN, 1)).toEqual({ hz: 40, db: null })
  cells.samples[1] = Number.NaN
  expect(spectroCell(grid, cells, 100.2, 0.5)).toEqual({ hz: 20, db: null })
  // No grid received yet: the frequency alone.
  for (const none of [undefined, new SpectroCells()]) {
    expect(spectroCell(grid, none, 100.2, 0.5)).toEqual({ hz: 20, db: null })
  }
  // A frame without a band (no data in the window).
  const blank = { fMin: 0, fMax: 0, fNyq: 0 }
  expect(spectroCell(blank, cells, 100.2, 0.5)).toEqual({ hz: 0, db: null })
})

it("places frequency ticks inside the row and marks only the top one", () => {
  const placed = freqTickPlaces(
    [
      { f: 10, label: "10" },
      { f: 20, label: "20" },
      { f: 50, label: "50" },
    ],
    50,
    100,
    10
  )
  expect(placed.map((tick) => tick.text)).toEqual(["50 Hz", "20", "10"])
  expect(placed[0]?.top).toBeCloseTo(0.05)
  expect(placed[1]?.top).toBeCloseTo(0.6)
  expect(placed[2]?.top).toBeCloseTo(0.8)
})

it("skips ticks that would not fit the row", () => {
  const ticks = [
    { f: 10, label: "10" },
    { f: 20, label: "20" },
    { f: 40, label: "40" },
  ]
  expect(freqTickPlaces(ticks, 40, 8, 10)).toEqual([])
  expect(freqTickPlaces(ticks, 40, 30, 16).map((tick) => tick.text)).toEqual([
    "40 Hz",
  ])
  expect(freqTickPlaces([], 40, 80)).toEqual([])
  expect(freqTickPlaces(ticks, 0, 80)).toEqual([])
  expect(
    freqTickPlaces([{ f: Number.NaN, label: "no" }, { f: 80, label: "80" }], 40, 80).map(
      (tick) => tick.text
    )
  ).toEqual([])
})

it("maps filtered spectrogram frequency bounds and keeps passband edge ticks", () => {
  const [grid, cells] = gridOf(
    1,
    10,
    { fMin: 1, fMax: 10, fNyq: 10 },
    [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
  )
  expect(spectroCell(grid, cells, 100.2, 0)).toEqual({ hz: 1, db: 1 })
  expect(spectroCell(grid, cells, 100.2, 1)).toEqual({ hz: 10, db: 10 })
  expect(spectroCell(grid, cells, 100.2, 0.5)).toEqual({ hz: 5.5, db: 6 })

  // Even on a tight 90 px row, filtered 1–10 Hz keeps both 10 Hz (top) and 1 (bottom)
  // and drops anything below fMin (such as 0.5 Hz).
  const placed = freqTickPlaces(
    [
      { f: 0.5, label: "0.5" },
      { f: 1, label: "1" },
      { f: 2, label: "2" },
      { f: 5, label: "5" },
      { f: 10, label: "10" },
    ],
    10,
    90,
    12,
    1
  )
  expect(placed.map((tick) => tick.text)).toEqual(["10 Hz", "5", "1"])
})

it("leaves the unit to the axis title when the row holds one", () => {
  const ticks = [
    { f: 10, label: "10" },
    { f: 20, label: "20" },
    { f: 40, label: "40" },
  ]
  expect(
    freqTickPlaces(ticks, 40, 200, 12, 0, false).map((tick) => tick.text)
  ).toEqual(["40", "20", "10"])
  // The collision filter keeps a gap: labels 12 px tall need 14 px apart.
  // On an 80 px row 40 Hz sits at 6 px, 30.5 Hz at 19 px, 30 Hz at 20 px.
  const pair = (f: number) =>
    freqTickPlaces(
      [
        { f: 40, label: "40" },
        { f, label: String(f) },
      ],
      40,
      80,
      12,
      0,
      false
    ).map((tick) => tick.text)
  expect(pair(30.5)).toEqual(["40"])
  expect(pair(30)).toEqual(["40", "30"])
})

it("measures titles wide enough in every script, and fits the title only in a tall row", () => {
  expect(labelWidthPx("Hz", 6.5)).toBe(13)
  expect(labelWidthPx("頻率（Hz）", 6.5)).toBeCloseTo(4 * 6.5 * 1.55 + 13, 6)
  expect(freqTitleFits("Frequency (Hz)", 14 * 6.5 + 16, 6.5)).toBe(true)
  expect(freqTitleFits("Frequency (Hz)", 14 * 6.5 + 15, 6.5)).toBe(false)
  expect(freqTitleFits("", 500, 6.5)).toBe(false)
  // The turned title spans 2 to 2 + 13 px; the labels start 4 px past it,
  // at every density's line height.
  expect(freqTitleCentrePx(13)).toBe(8.5)
  expect(freqLabelLeftPx(true, 13)).toBe(19)
  expect(freqLabelLeftPx(false, 13)).toBe(4)
  for (const line of [13, 14.3, 15, 15.6, 16]) {
    const titleRight = freqTitleCentrePx(line) + line / 2
    expect(freqLabelLeftPx(true, line) - titleRight).toBeGreaterThanOrEqual(4)
  }
  // Title, then the widest label on its plate.
  expect(freqAxisWidthPx(["40", "20", "100"], true, 6.5, 13)).toBe(
    19 + 3 * 6.5 + 4
  )
  expect(freqAxisWidthPx([], false, 6.5, 13)).toBe(4)
})

it("maps every spectrogram palette to a distinct shader index and gradient", () => {
  const indices = SPECTRO_PALETTES.map((p) => spectroPaletteIndex(p))
  expect(indices).toEqual([0, 1, 2, 3, 4, 5, 6])
  expect(spectroPaletteIndex("swarm")).toBe(1)
  expect(spectroGradient("swarm", "to right")).toContain("#000080")
  expect(spectroGradient("swarm", "to right")).toContain("#00ffff")
  expect(spectroGradient("swarm", "to right")).toContain("#800000")
  for (const palette of SPECTRO_PALETTES) {
    expect(spectroGradient(palette, "to bottom")).toMatch(
      /^linear-gradient\(to bottom,/
    )
    expect(spectroGradient(palette, "to right")).toMatch(
      /^linear-gradient\(to right,/
    )
  }
})

it("resolves and normalizes spectrogram dB ranges safely", () => {
  expect(resolveSpectroDb(12, 88, { mode: "auto", min: 0, max: 100 })).toEqual({
    dbMin: 12,
    dbMax: 88,
  })
  expect(
    resolveSpectroDb(12, 88, { mode: "manual", min: -20, max: 60 })
  ).toEqual({
    dbMin: -20,
    dbMax: 60,
  })
  // Invalid inverted manual bounds fall back to auto range.
  expect(
    resolveSpectroDb(12, 88, { mode: "manual", min: 80, max: 40 })
  ).toEqual({
    dbMin: 12,
    dbMax: 88,
  })
  expect(
    normalizeSpectroDb({ mode: "manual", min: -500, max: 500 })
  ).toEqual({
    mode: "manual",
    min: -240,
    max: 240,
  })
  expect(
    normalizeSpectroDb({ mode: "manual", min: 50, max: 50 }, DEFAULT_SPECTRO_DB)
  ).toEqual({
    mode: "manual",
    min: 0,
    max: 100,
  })
})

it("replaces non-finite spectrogram cells with a finite GPU sentinel without mutating source", () => {
  const src = Float32Array.from([
    -200,
    0,
    125.5,
    Number.NaN,
    Number.NEGATIVE_INFINITY,
    Number.POSITIVE_INFINITY,
    SPECTRO_MISSING_CUTOFF,
  ])
  const scratch = new GrowFloats()
  const first = sanitizeSpectroForGpu(src, scratch)
  expect(Array.from(first)).toEqual([
    -200,
    0,
    125.5,
    SPECTRO_MISSING_SENTINEL,
    SPECTRO_MISSING_SENTINEL,
    SPECTRO_MISSING_SENTINEL,
    SPECTRO_MISSING_SENTINEL,
  ])
  expect(Number.isNaN(src[3])).toBe(true)

  // A smaller grid is written into the same scratch.
  const smaller = Float32Array.from([42, Number.NaN])
  const second = sanitizeSpectroForGpu(smaller, scratch)
  expect(second.buffer).toBe(first.buffer)
  expect(Array.from(second)).toEqual([42, SPECTRO_MISSING_SENTINEL])
})

it("crops the canvas2d image so each bin sits where the shader and readout put it", () => {
  const bins = 8
  const full = spectroSourceRows(bins, 0, 1)
  expect(full).toEqual({ sy: 0.5, sh: bins })
  // Bin j is centered at (j + 1)·df: image row bins-1-j, at its middle, and
  // the readout names the same bin there.
  const [grid, cells] = gridOf(
    1,
    bins,
    TO_40,
    Array.from({ length: bins }, (_, j) => j)
  )
  for (const [yMin, yMax] of [
    [0, 1],
    [0.25, 0.75],
  ] as const) {
    const { sy, sh } = spectroSourceRows(bins, yMin, yMax)
    for (let j = 0; j < bins; j += 1) {
      const f = (j + 1) / bins
      if (f < yMin || f > yMax) {
        continue
      }
      const imageY = sy + ((yMax - f) / (yMax - yMin)) * sh
      expect(imageY).toBeCloseTo(bins - 1 - j + 0.5, 9)
    }
  }
  for (let j = 0; j < bins; j += 1) {
    expect(spectroCell(grid, cells, 100.5, (j + 1) / bins).db).toBe(j)
  }
})

it("samples the legend gradient from the colormap the cells use", () => {
  const hex = (t: number) =>
    "#" +
    evalSpectroColormap("inferno", t)
      .map((v) => Math.round(v * 255).toString(16).padStart(2, "0"))
      .join("")
  const right = spectroGradient("inferno", "to right")
  expect(right.startsWith(`linear-gradient(to right, ${hex(0)},`)).toBe(true)
  expect(right.endsWith(`, ${hex(1)})`)).toBe(true)
  expect(right).toContain(hex(0.5))
  const down = spectroGradient("inferno", "to bottom")
  expect(down.startsWith(`linear-gradient(to bottom, ${hex(1)},`)).toBe(true)
})

it("a patch sanitised alone gives the texels of those columns of the whole grid", () => {
  const whole = Float32Array.from([
    1,
    Number.NaN,
    3,
    Number.POSITIVE_INFINITY,
    -2e9,
    6,
    7,
    8,
  ])
  const all = Array.from(sanitizeSpectroForGpu(whole, new GrowFloats()))
  for (const [first, cols] of [
    [0, 1],
    [1, 2],
    [3, 1],
  ] as const) {
    // A scratch already holding a longer upload, as the renderer reuses it.
    const scratch = new GrowFloats()
    scratch.take(16).fill(99)
    const part = sanitizeSpectroForGpu(
      whole.subarray(first * 2, (first + cols) * 2),
      scratch
    )
    expect(Array.from(part)).toEqual(all.slice(first * 2, (first + cols) * 2))
  }
})

it("fits the colour bar's labels to the row, clear of the height handle", () => {
  // The bar's inside: the row less its border, 3 px above, the 5 px handle
  // and 1 px below, 2 px padding a side.
  expect(ROW_HANDLE_PX).toBe(5)
  expect(colourBarLines(48, 10)).toBe(3)
  expect(colourBarLines(48, 11)).toBe(3)
  // Spacious type in a row dragged down to 48 px: top and bottom only.
  expect(colourBarLines(48, 12)).toBe(2)
  expect(colourBarLines(64, 11)).toBe(4)
  expect(colourBarLines(80, 12)).toBe(5)
  expect(colourBarLines(30, 12)).toBe(1)
  expect(colourBarLines(10, 10)).toBe(0)
  expect(colourBarLines(Number.NaN, 10)).toBe(0)
})

it("lays out a spectrogram's frequency axis: title, ticks and the room they take", () => {
  const grid = {
    freqTicks: [
      { f: 10, label: "10" },
      { f: 20, label: "20" },
      { f: 40, label: "40" },
    ],
    fMax: 40,
    fMin: 0,
  }
  const tall = spectroAxisLayout(grid, 200, "Frequency (Hz)", 6.5, 13)
  expect(tall.hasTitle).toBe(true)
  expect(tall.places.map((place) => place.text)).toEqual(["40", "20", "10"])
  expect(tall.labelLeft).toBe(19)
  expect(tall.titleCentre).toBe(8.5)
  expect(tall.width).toBe(19 + 2 * 6.5 + 4)
  const short = spectroAxisLayout(grid, 60, "Frequency (Hz)", 6.5, 13)
  expect(short.hasTitle).toBe(false)
  expect(short.places[0]?.text).toBe("40 Hz")
  expect(short.labelLeft).toBe(4)
  expect(short.width).toBe(4 + 5 * 6.5 + 4)
  // No payload yet, no ticks: no title either.
  const bare = spectroAxisLayout(
    { ...grid, freqTicks: [] },
    200,
    "Frequency (Hz)",
    6.5,
    13
  )
  expect(bare.hasTitle).toBe(false)
  expect(bare.places).toEqual([])
})
