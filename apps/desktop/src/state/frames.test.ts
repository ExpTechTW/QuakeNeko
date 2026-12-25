import { afterEach, beforeEach, expect, it, vi } from "vitest"

import type { SpectroCells } from "@/engine/cells.ts"
import type { Frame, Row } from "@/engine/frame.ts"
import { FrameStore, fillKeptRows } from "./frames.ts"

/** A document that only knows its visibility, like the page's. */
class FakeDocument extends EventTarget {
  visibilityState: "visible" | "hidden" = "visible"

  set(state: "visible" | "hidden") {
    this.visibilityState = state
    this.dispatchEvent(new Event("visibilitychange"))
  }
}

let doc: FakeDocument

beforeEach(() => {
  doc = new FakeDocument()
  vi.stubGlobal("document", doc)
})

afterEach(() => {
  vi.unstubAllGlobals()
})

function frame(now: number, helicorder = false): Frame {
  return {
    viewport: helicorder ? "helicorder" : "main",
    now,
    t0: now - 600,
    t1: now,
    dt: 1,
    k0: now - 600,
    rows: [],
    ticks: [],
    helicorder: helicorder
      ? { lineS: 900, lines: [], nowLine: null, nowOffsetS: null, half: 1 }
      : undefined,
  }
}

it("stores frames while hidden and tells the panes once when shown", () => {
  const store = new FrameStore()
  const wave = vi.fn()
  const heli = vi.fn()
  store.subscribeWave(wave)
  store.subscribeHeli(heli)

  store.set("wave", frame(1))
  expect(wave).toHaveBeenCalledTimes(1)

  doc.set("hidden")
  for (let index = 0; index < 50; index += 1) {
    store.set("wave", frame(100 + index))
  }
  expect(wave).toHaveBeenCalledTimes(1)
  // The latest frame is kept, ready for the first paint.
  expect(store.wave.frame?.now).toBe(149)

  doc.set("visible")
  expect(wave).toHaveBeenCalledTimes(2)
  // Nothing arrived for the helicorder, so it is not told.
  expect(heli).not.toHaveBeenCalled()

  // Visible again: every frame is told at once, and showing twice adds nothing.
  store.set("wave", frame(200))
  expect(wave).toHaveBeenCalledTimes(3)
  doc.set("visible")
  expect(wave).toHaveBeenCalledTimes(3)
})

it("tells each kind that changed while hidden, and only those", () => {
  const store = new FrameStore()
  const wave = vi.fn()
  const heli = vi.fn()
  store.subscribeWave(wave)
  store.subscribeHeli(heli)

  doc.set("hidden")
  store.set("heli", frame(1, true))
  store.set("heli", frame(2, true))
  doc.set("hidden")
  expect(heli).not.toHaveBeenCalled()
  doc.set("visible")
  expect(heli).toHaveBeenCalledTimes(1)
  expect(wave).not.toHaveBeenCalled()
  expect(store.heli.frame?.now).toBe(2)

  // Hidden and shown with nothing new tells nobody.
  doc.set("hidden")
  doc.set("visible")
  expect(heli).toHaveBeenCalledTimes(1)
  expect(wave).not.toHaveBeenCalled()
})

/** A helicorder line of two columns; a kept one has no samples. */
function line(value: number, kept = false): Row {
  return {
    label: `line ${value}`,
    rate: 20,
    yMin: -1,
    yMax: 1,
    latencyS: null,
    mode: "columns",
    count: kept ? 0 : 2,
    coverage: [],
    picks: [],
    arrivals: [],
    kept,
    samples: kept
      ? new Float32Array(0)
      : Float32Array.from([value, value, value, value]),
  }
}

function heli(rows: Row[], lines?: number[], viewport = "helicorder"): Frame {
  return {
    ...frame(1_000, true),
    viewport,
    rows,
    helicorder: {
      lineS: 900,
      lines: lines ?? rows.map((_, index) => index * 900),
      nowLine: rows.length - 1,
      nowOffsetS: 10,
      half: 1,
    },
  }
}

it("a kept line takes the previous frame's samples and count, and stays kept", () => {
  const prev = heli([line(1), line(2), line(3)])
  const next = heli([line(0, true), line(0, true), line(4)])
  const filled = fillKeptRows(prev, next)
  expect(filled.rows.map((row) => row.count)).toEqual([2, 2, 2])
  expect(filled.rows.map((row) => row.kept)).toEqual([true, true, false])
  // The very arrays of `prev`, so the GPU buffers that hold them are kept.
  expect(filled.rows[0]?.samples).toBe(prev.rows[0]?.samples)
  expect(filled.rows[1]?.samples).toBe(prev.rows[1]?.samples)
  expect(filled.rows[2]?.samples).toBe(next.rows[2]?.samples)
  // Everything else is the new frame's.
  expect(filled.rows[0]?.label).toBe("line 0")
  expect(filled.now).toBe(next.now)

  // Nothing kept, or not a helicorder: the frame as it came.
  const whole = heli([line(5), line(6), line(7)])
  expect(fillKeptRows(prev, whole)).toBe(whole)
  const wave = { ...frame(1_000), rows: [line(0, true)] }
  expect(fillKeptRows(prev, wave)).toBe(wave)
})

it("a kept line stays empty when the previous frame cannot fill it", () => {
  const next = heli([line(0, true), line(4)])
  const others = [
    null,
    heli([line(1), line(2)], undefined, "helicorder-2"),
    heli([line(1), line(2)], [900, 1_800]),
    heli([line(1), line(2), line(3)]),
  ]
  for (const prev of others) {
    const filled = fillKeptRows(prev, next)
    expect(filled.rows[0]?.count).toBe(0)
    expect(filled.rows[0]?.samples).toHaveLength(0)
  }
})

it("helicorder frames fill as they arrive, even one that is never drawn", () => {
  const store = new FrameStore()
  store.set("heli", heli([line(1), line(2)]))
  doc.set("hidden")
  // The newest line changes in a frame nobody draws, then nothing changes.
  store.set("heli", heli([line(0, true), line(3)]))
  store.set("heli", heli([line(0, true), line(0, true)]))
  doc.set("visible")
  const shown = store.heli.frame
  expect(shown?.rows.map((row) => Array.from(row.samples))).toEqual([
    [1, 1, 1, 1],
    [3, 3, 3, 3],
  ])
})

// R10: a live spectrogram row sends only the columns that changed (a patch)
// over the grid the page holds. Four columns of two bins from column 10.
const COLS = 4
const BINS = 2
const K0 = 10

/** Column `col` of a grid whose every value is `base + col`, NaN on `gap`. */
function gridValues(base: number, gap = -1): number[] {
  const out: number[] = []
  for (let col = 0; col < COLS; col += 1) {
    for (let bin = 0; bin < BINS; bin += 1) {
      out.push(col === gap ? Number.NaN : base + col + bin / 10)
    }
  }
  return out
}

/** `values` with columns `[first, first + cols)` taken from `over`. */
function written(
  values: number[],
  over: number[],
  first: number,
  cols: number
) {
  const out = [...values]
  for (let i = first * BINS; i < (first + cols) * BINS; i += 1) {
    out[i] = over[i]!
  }
  return out
}

/**
 * A wave frame with one spectrogram row: the whole grid, a patch of columns
 * `[K0 + first, K0 + first + cols)` cut from `values`, or (`values` null)
 * no payload. `k0` moves the grid.
 */
function spectroFrame(
  values: number[] | null,
  patch?: { first: number; cols: number },
  k0 = K0,
  viewport = "main"
): Frame {
  const sent = values
    ? patch
      ? values.slice(patch.first * BINS, (patch.first + patch.cols) * BINS)
      : values
    : []
  return {
    ...frame(1_000),
    viewport,
    rows: [
      {
        label: "TW.NACB..BHZ",
        rate: 20,
        yMin: 0,
        yMax: 80,
        latencyS: null,
        mode: "spectrogram",
        count: sent.length / 2,
        coverage: [],
        picks: [],
        arrivals: [],
        grid: {
          k0,
          dt: 2,
          cols: COLS,
          bins: BINS,
          fMin: 0,
          fMax: 10,
          fNyq: 10,
          dbMin: 0,
          dbMax: 80,
          hasPayload: values !== null,
          freqTicks: [],
          ...(patch
            ? { patchK0: k0 + patch.first, patchCols: patch.cols }
            : {}),
        },
        samples: Float32Array.from(sent),
      },
    ],
  }
}

function rowOf(frame: Frame | null): Row {
  const row = frame?.rows[0]
  if (!row) {
    throw new Error("no row")
  }
  return row
}

/** The cells the store gave the row of its last wave frame. */
function cellsOf(store: FrameStore): SpectroCells {
  const cells = rowOf(store.wave.frame).cells
  if (!cells) {
    throw new Error("no cells")
  }
  return cells
}

it("a patch is written into the one buffer every frame's row shares", () => {
  const store = new FrameStore()
  const a = gridValues(0, 3)
  const whole = spectroFrame(a)
  const buffer = rowOf(whole).samples
  store.set("wave", whole)
  expect(store.wave.frame).toBe(whole)
  const cells = cellsOf(store)
  // Not copied: the frame's own samples.
  expect(cells.samples).toBe(buffer)
  const drawn = cells.version

  const b = written(a, gridValues(20), 1, 2)
  store.set("wave", spectroFrame(b, { first: 1, cols: 2 }))
  expect(cellsOf(store)).toBe(cells)
  expect(cells.samples).toBe(buffer)
  expect(cells.samples).toEqual(Float32Array.from(b))
  expect(cells.writtenSince(drawn)).toEqual([1, 3])

  // A frame without the grid changes nothing, and the row still has it.
  const patched = cells.version
  store.set("wave", spectroFrame(null))
  expect(cellsOf(store)).toBe(cells)
  expect(cells.version).toBe(patched)

  // A new whole grid is another buffer; the old frame's is left alone.
  const c = gridValues(60)
  store.set("wave", spectroFrame(c, undefined, K0 + 2))
  expect(cellsOf(store)).toBe(cells)
  expect(cells.samples).toEqual(Float32Array.from(c))
  expect(cells.k0).toBe(K0 + 2)
  expect(buffer).toEqual(Float32Array.from(b))
  expect(cells.writtenSince(patched)).toEqual([0, COLS])
})

it("patches received while the page is hidden are all in the grid it shows", () => {
  const store = new FrameStore()
  const a = gridValues(0, 2)
  store.set("wave", spectroFrame(a))
  const drawn = cellsOf(store).version
  doc.set("hidden")
  const b = written(a, gridValues(20), 1, 1)
  const c = written(b, gridValues(40), 3, 1)
  store.set("wave", spectroFrame(b, { first: 1, cols: 1 }))
  store.set("wave", spectroFrame(c, { first: 3, cols: 1 }))
  store.set("wave", spectroFrame(null))
  doc.set("visible")
  const cells = cellsOf(store)
  expect(cells.samples).toEqual(Float32Array.from(c))
  expect(cells.writtenSince(drawn)).toEqual([1, 4])
})

it("a grid belongs to its viewport and row, and goes with the row", () => {
  const store = new FrameStore()
  const a = gridValues(0)
  store.set("wave", spectroFrame(a))
  const cells = cellsOf(store)
  store.set("wave", spectroFrame(null, undefined, K0, "other"))
  expect(cellsOf(store).cols).toBe(0)
  store.set("wave", spectroFrame(null))
  expect(cellsOf(store)).toBe(cells)

  // The same label twice, in another order: each row keeps its own grid.
  const two = (first: number[] | null, second: number[] | null): Frame => {
    const frame = spectroFrame(first)
    return { ...frame, rows: [rowOf(frame), rowOf(spectroFrame(second))] }
  }
  store.set("wave", two(gridValues(1), gridValues(2)))
  store.set("wave", two(null, null))
  expect(
    store.wave.frame?.rows.map((row) => Array.from(row.cells?.samples ?? []))
  ).toEqual(
    [gridValues(1), gridValues(2)].map((values) =>
      Array.from(Float32Array.from(values))
    )
  )

  store.set("wave", { ...spectroFrame(a), rows: [] })
  store.set("wave", spectroFrame(null))
  expect(cellsOf(store).cols).toBe(0)
})

/** A helicorder spectrogram line of two columns of two bins. */
function spectroLine(value: number | null, k0 = 0): Row {
  return {
    ...line(0),
    mode: "spectrogram",
    count: value === null ? 0 : 2,
    samples:
      value === null
        ? new Float32Array(0)
        : Float32Array.from([value, value, value, value]),
    grid: {
      k0,
      dt: 450,
      cols: 2,
      bins: 2,
      fMin: 0,
      fMax: 10,
      fNyq: 10,
      dbMin: 0,
      dbMax: 80,
      hasPayload: value !== null,
      freqTicks: [],
    },
  }
}

it("a helicorder spectrogram line keeps its grid until it is sent again or rolls off", () => {
  const store = new FrameStore()
  const values = () =>
    store.heli.frame?.rows.map((row) => row.cells?.samples[0] ?? null)
  store.set("heli", heli([spectroLine(1), spectroLine(2, 2)]))
  const drawn = store.heli.frame!.rows.map((row) => row.cells!.version)
  doc.set("hidden")
  // The newest line changes in a frame the hidden window never draws, and
  // the frame after sends no line at all.
  store.set("heli", heli([spectroLine(null), spectroLine(3, 2)]))
  store.set("heli", heli([spectroLine(null), spectroLine(null, 2)]))
  doc.set("visible")
  expect(values()).toEqual([1, 3])
  // Only the line that was sent is uploaded again.
  expect(
    store.heli.frame!.rows.map((row, i) => row.cells!.writtenSince(drawn[i]!))
  ).toEqual([
    [2, 2],
    [0, 2],
  ])
  // The lines roll up by one: a grid stays with its line's start.
  store.set(
    "heli",
    heli([spectroLine(null), spectroLine(null, 4)], [900, 1_800])
  )
  expect(store.heli.frame?.rows.map((row) => row.cells?.samples[0])).toEqual([
    3,
    undefined,
  ])
})

it("a helicorder line of a channel without samples shows nothing of the one before", () => {
  const store = new FrameStore()
  const values = () =>
    store.heli.frame?.rows.map((row) => Array.from(row.cells?.samples ?? []))
  const none = (): Row => {
    const row = spectroLine(null)
    return { ...row, grid: { ...row.grid!, cols: 0, bins: 0, fMax: 0 } }
  }
  store.set("heli", heli([spectroLine(1), spectroLine(2, 2)]))
  const drawn = store.heli.frame!.rows.map((row) => row.cells)
  // Another channel over the same time: the lines start where they did.
  store.set("heli", heli([none(), none()]))
  expect(values()).toEqual([[], []])
  // Other cells, so nothing a renderer made of the old ones is drawn.
  expect(store.heli.frame!.rows.some((row) => drawn.includes(row.cells))).toBe(
    false
  )
  store.set("heli", heli([none(), none()], [900, 1_800]))
  expect(values()).toEqual([[], []])
  // Its samples arrive for one line.
  store.set("heli", heli([none(), spectroLine(3, 2)], [900, 1_800]))
  expect(values()).toEqual([[], [3, 3, 3, 3]])
})
