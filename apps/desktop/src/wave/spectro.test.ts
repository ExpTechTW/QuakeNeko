import { expect, it } from "vitest"

import type { Frame, Row } from "@/engine/frame.ts"
import { FrameStore } from "@/state/provider.tsx"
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
  rememberSpectro,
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
  type SpectroCopy,
} from "./spectro.ts"
import { evalSpectroColormap } from "./renderer.ts"

function grid(values: number[]): SpectroCopy {
  return {
    k0: 100,
    dt: 1,
    cols: 3,
    bins: 4,
    fMax: 40,
    values: Float32Array.from(values),
  }
}

it("reads the nearest spectrogram cell, including the end bins", () => {
  const values = [
    1, 2, 3, 4,
    10, 20, 30, 40,
    0, 0, 0, 0,
  ]
  const copy = grid(values)
  expect(spectroCell(copy, 100.2, 0)).toEqual({ hz: 0, db: 1 })
  expect(spectroCell(copy, 100.2, 1)).toEqual({ hz: 40, db: 4 })
  expect(spectroCell(copy, 101.9, 0.5)).toEqual({ hz: 20, db: 20 })
  expect(spectroCell(copy, 99.9, 0.5)).toEqual({ hz: 20, db: null })
  expect(spectroCell(copy, 103, 1)).toEqual({ hz: 40, db: null })
  const nan = grid(values)
  nan.values[1] = Number.NaN
  expect(spectroCell(nan, 100.2, 0.5)).toEqual({ hz: 20, db: null })
})

it("keeps a spectrogram payload until the row stops being one", () => {
  const row = {
    label: "TW.NACB..BHZ",
    rate: 80,
    yMin: 0,
    yMax: 80,
    latencyS: null,
    mode: "spectrogram",
    count: 2,
    coverage: [],
    picks: [],
    arrivals: [],
    grid: {
      k0: 10,
      dt: 1,
      cols: 1,
      bins: 2,
      fMin: 0,
      fMax: 20,
      fNyq: 20,
      dbMin: 0,
      dbMax: 80,
      hasPayload: true,
      freqTicks: [],
    },
    samples: Float32Array.from([12, 34]),
  } satisfies Row
  const kept = rememberSpectro([], [row])
  expect(kept[0]?.values[1]).toBe(34)
  const withheld = rememberSpectro(kept, [
    { ...row, grid: { ...row.grid, hasPayload: false }, samples: new Float32Array() },
  ])
  expect(withheld[0]?.values[0]).toBe(12)
  const dropped = rememberSpectro(withheld, [{ ...row, mode: "columns", grid: undefined }])
  expect(dropped).toEqual([null])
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
  const filteredCopy: SpectroCopy = {
    k0: 100,
    dt: 1,
    cols: 1,
    bins: 10,
    fMin: 1,
    fMax: 10,
    fNyq: 10,
    values: Float32Array.from([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]),
  }
  expect(spectroCell(filteredCopy, 100.2, 0)).toEqual({ hz: 1, db: 1 })
  expect(spectroCell(filteredCopy, 100.2, 1)).toEqual({ hz: 10, db: 10 })
  expect(spectroCell(filteredCopy, 100.2, 0.5)).toEqual({ hz: 5.5, db: 6 })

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
  const first = sanitizeSpectroForGpu(src)
  expect(Array.from(first.upload)).toEqual([
    -200,
    0,
    125.5,
    SPECTRO_MISSING_SENTINEL,
    SPECTRO_MISSING_SENTINEL,
    SPECTRO_MISSING_SENTINEL,
    SPECTRO_MISSING_SENTINEL,
  ])
  expect(Number.isNaN(src[3])).toBe(true)

  // Reuses scratch buffer when uploading a smaller grid.
  const smaller = Float32Array.from([42, Number.NaN])
  const second = sanitizeSpectroForGpu(smaller, first.scratch)
  expect(second.scratch).toBe(first.scratch)
  expect(Array.from(second.upload)).toEqual([42, SPECTRO_MISSING_SENTINEL])
})

it("crops the canvas2d image so each bin sits where the shader and readout put it", () => {
  const bins = 8
  const full = spectroSourceRows(bins, 0, 1)
  expect(full).toEqual({ sy: 0.5, sh: bins })
  // Bin j is centered at (j + 1)·df: image row bins-1-j, at its middle, and
  // the readout names the same bin there.
  const copy: SpectroCopy = {
    k0: 0,
    dt: 1,
    cols: 1,
    bins,
    fMax: 40,
    values: Float32Array.from({ length: bins }, (_, j) => j),
  }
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
    expect(spectroCell(copy, 0.5, (j + 1) / bins).db).toBe(j)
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

function spectroRow(
  label: string,
  values: number[],
  hasPayload: boolean
): Row {
  return {
    label,
    mode: "spectrogram",
    rate: 20,
    latencyS: null,
    count: hasPayload ? values.length : 0,
    yMin: 10,
    yMax: 160,
    samples: hasPayload ? Float32Array.from(values) : new Float32Array(0),
    grid: {
      k0: 100,
      dt: 1,
      cols: 2,
      bins: 2,
      fMin: 1,
      fMax: 10,
      fNyq: 10,
      dbMin: 10,
      dbMax: 160,
      hasPayload,
      freqTicks: [],
    },
    picks: [],
    arrivals: [],
    coverage: [],
  }
}

function spectroFrame(rows: Row[]): Frame {
  return {
    viewport: "main",
    t0: 100,
    t1: 700,
    now: 800,
    dt: 1,
    k0: 100,
    rows,
    ticks: [],
  }
}

it("preserves spectrogram copies by channel label when rows reorder without payloads", () => {
  const initial = rememberSpectro([], [
    spectroRow("JP.YOJ..BHZ", [11, 12, 13, 14], true),
    spectroRow("TW.YULB..BHZ", [21, 22, 23, 24], true),
  ])
  const reordered = rememberSpectro(initial, [
    spectroRow("TW.YULB..BHZ", [], false),
    spectroRow("JP.YOJ..BHZ", [], false),
  ])
  expect(Array.from(reordered[0]?.values ?? [])).toEqual([21, 22, 23, 24])
  expect(Array.from(reordered[1]?.values ?? [])).toEqual([11, 12, 13, 14])
})

it("carries unconsumed spectrogram payloads across coalesced frames until synced", () => {
  const store = new FrameStore()
  const withPayloads = spectroFrame([
    spectroRow("TW.YULB..BHZ", [21, 22, 23, 24], true),
    spectroRow("JP.YOJ..BHZ", [11, 12, 13, 14], true),
  ])
  store.set("wave", withPayloads)
  // A follow-up frame arrives before rAF paints the previous frame and omits payloads.
  const withoutPayloads = spectroFrame([
    spectroRow("TW.YULB..BHZ", [], false),
    spectroRow("JP.YOJ..BHZ", [], false),
  ])
  store.set("wave", withoutPayloads)
  const coalesced = store.wave.frame!
  expect(coalesced.rows[0]?.grid?.hasPayload).toBe(true)
  expect(Array.from(coalesced.rows[0]?.samples ?? [])).toEqual([21, 22, 23, 24])
  expect(coalesced.rows[1]?.grid?.hasPayload).toBe(true)
  expect(Array.from(coalesced.rows[1]?.samples ?? [])).toEqual([11, 12, 13, 14])

  // Once the renderer marks the frame synced, subsequent payload-less frames stay lightweight.
  store.markSynced("wave", coalesced)
  store.set("wave", withoutPayloads)
  expect(store.wave.frame?.rows[0]?.grid?.hasPayload).toBe(false)
})

it("rewrites each label's spectrogram copy in place, frame after frame", () => {
  /** A payload row of `cols` columns × 4 bins, every cell `fill`. */
  const payload = (label: string, cols: number, fill: number): Row => {
    const values = Array.from({ length: cols * 4 }, () => fill)
    const row = spectroRow(label, values, true)
    return { ...row, grid: { ...row.grid!, cols, bins: 4, k0: 100 + fill } }
  }
  let copies = rememberSpectro([], [payload("TW.NACB..BHZ", 1000, 0)])
  const buffer = copies[0]!.values.buffer
  const other = rememberSpectro([], [payload("TW.NACB..BHZ", 1000, 0)])
  expect(other[0]!.values.buffer).not.toBe(buffer)
  for (let index = 1; index <= 20; index += 1) {
    // Columns wobble as the window scrolls; every third frame withholds it.
    const cols = 1000 + (index % 3) - 1
    const row =
      index % 3 === 0
        ? spectroRow("TW.NACB..BHZ", [], false)
        : payload("TW.NACB..BHZ", cols, index)
    copies = rememberSpectro(copies, [row])
    const copy = copies[0]!
    expect(copy.values.buffer).toBe(buffer)
    if (index % 3 !== 0) {
      expect(copy.cols).toBe(cols)
      expect(copy.k0).toBe(100 + index)
      expect(copy.values.length).toBe(cols * 4)
      expect(copy.values[0]).toBe(index)
      expect(copy.values[cols * 4 - 1]).toBe(index)
    }
  }

  // The same label twice in one frame: each row gets its own values.
  const twice = rememberSpectro(copies, [
    payload("TW.NACB..BHZ", 2, 7),
    payload("TW.NACB..BHZ", 2, 8),
  ])
  expect(twice[0]!.values.buffer).toBe(buffer)
  expect(twice[1]!.values.buffer).not.toBe(buffer)
  expect(Array.from(twice[0]!.values)).toEqual([7, 7, 7, 7, 7, 7, 7, 7])
  expect(Array.from(twice[1]!.values)).toEqual([8, 8, 8, 8, 8, 8, 8, 8])

  // A copy that rememberSpectro did not make is never written into.
  const foreign = Float32Array.from([1, 2, 3, 4, 5, 6, 7, 8])
  const given = rememberSpectro(
    [{ ...twice[0]!, values: foreign }],
    [payload("TW.NACB..BHZ", 2, 9)]
  )
  expect(Array.from(foreign)).toEqual([1, 2, 3, 4, 5, 6, 7, 8])
  expect(given[0]!.values.buffer).not.toBe(foreign.buffer)
})

// R10: patches the page writes over the grid it holds give every reader the
// whole grid, and the texels of a patch are those of the same columns of the
// whole grid.
it("the CPU copy and the readout follow patches as they follow whole grids", () => {
  const label = "TW.NACB..BHZ"
  /** Two columns of two bins; `patch` names one column to send alone. */
  const sent = (values: number[], patch?: number): Row => {
    const row = spectroRow(
      label,
      patch === undefined ? values : values.slice(patch * 2, patch * 2 + 2),
      true
    )
    return patch === undefined
      ? row
      : { ...row, grid: { ...row.grid!, patchK0: 100 + patch, patchCols: 1 } }
  }
  const store = new FrameStore()
  let copies: (SpectroCopy | null)[] = []
  const take = (row: Row) => {
    store.set("wave", spectroFrame([row]))
    copies = rememberSpectro(copies, store.wave.frame!.rows)
    store.markSynced("wave", store.wave.frame!)
    return copies[0]!
  }
  take(sent([1, 2, Number.NaN, Number.NaN]))
  let copy = take(sent([1, 2, 30, 40], 1))
  expect(Array.from(copy.values)).toEqual([1, 2, 30, 40])
  copy = take(sent([-5, -6, 30, 40], 0))
  expect(Array.from(copy.values)).toEqual([-5, -6, 30, 40])
  // Column 101 now reads what the patch wrote.
  expect(spectroCell(copy, 101.5, 0.9).db).toBe(40)
  expect(spectroCell(copy, 100.5, 0.9).db).toBe(-6)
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
  const all = Array.from(sanitizeSpectroForGpu(whole).upload)
  for (const [first, cols] of [
    [0, 1],
    [1, 2],
    [3, 1],
  ] as const) {
    // A scratch already holding a longer upload, as the renderer reuses it.
    const scratch = new Float32Array(16).fill(99)
    const part = sanitizeSpectroForGpu(
      whole.subarray(first * 2, (first + cols) * 2),
      scratch
    ).upload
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
