import { afterEach, beforeEach, expect, it, vi } from "vitest"

import type { Frame, Row } from "@/engine/frame.ts"
import {
  applySpectroPatches,
  FrameStore,
  fillKeptRows,
  type HeldGrids,
  mergeCoalescedSpectroPayloads,
} from "./frames.ts"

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

/** Same values, NaN included. */
function same(row: Row, values: number[]): boolean {
  return (
    row.samples.length === values.length &&
    values.every((value, i) => Object.is(row.samples[i], Math.fround(value)))
  )
}

it("a patch is written over the grid held for its row; every reader sees it whole", () => {
  const held: HeldGrids = new Map()
  const a = gridValues(0, 3)
  const b = written(a, gridValues(20), 1, 2)
  const whole = spectroFrame(a)
  expect(applySpectroPatches(held, whole)).toBe(whole)
  const patched = rowOf(
    applySpectroPatches(held, spectroFrame(b, { first: 1, cols: 2 }))
  )
  expect(same(patched, b)).toBe(true)
  expect(patched.count).toBe((COLS * BINS) / 2)
  expect(patched.grid).toMatchObject({
    hasPayload: true,
    patchK0: 11,
    patchCols: 2,
  })
  // The renderer may upload just the patch over exactly this array.
  expect(patched.grid?.patchBase).toBe(rowOf(whole).samples)

  // A frame without a payload changes nothing held; the next patch goes over `b`.
  const withheld = spectroFrame(null)
  expect(applySpectroPatches(held, withheld)).toBe(withheld)
  const c = written(b, gridValues(40), 3, 1)
  const again = rowOf(
    applySpectroPatches(held, spectroFrame(c, { first: 3, cols: 1 }))
  )
  expect(same(again, c)).toBe(true)
  expect(again.grid?.patchBase).toBe(patched.samples)
})

it("a patch over no grid, or another layout, is a row without a payload", () => {
  const a = gridValues(0)
  const patch = spectroFrame(written(a, gridValues(20), 1, 1), {
    first: 1,
    cols: 1,
  })
  const empty = (frame: Frame) => {
    const row = rowOf(frame)
    return [
      row.grid?.hasPayload,
      row.count,
      row.samples.length,
      row.grid?.patchK0,
    ]
  }
  expect(empty(applySpectroPatches(new Map(), patch))).toEqual([
    false,
    0,
    0,
    undefined,
  ])
  for (const before of [
    spectroFrame(a, undefined, K0 + 1),
    spectroFrame(a, undefined, K0, "other"),
  ]) {
    const held: HeldGrids = new Map()
    applySpectroPatches(held, before)
    expect(empty(applySpectroPatches(held, patch))).toEqual([
      false,
      0,
      0,
      undefined,
    ])
  }
  // A patch that runs past the grid is not written either, and the grid it
  // missed is dropped: only a whole one starts again.
  const held: HeldGrids = new Map()
  applySpectroPatches(held, spectroFrame(a))
  const past = spectroFrame([...a, 1, 2], { first: 3, cols: 2 })
  expect(empty(applySpectroPatches(held, past))).toEqual([
    false,
    0,
    0,
    undefined,
  ])
  expect(empty(applySpectroPatches(held, patch))).toEqual([
    false,
    0,
    0,
    undefined,
  ])
  // A row that went away drops its grid.
  applySpectroPatches(held, spectroFrame(a))
  applySpectroPatches(held, { ...spectroFrame(a), rows: [] })
  expect(empty(applySpectroPatches(held, patch))).toEqual([
    false,
    0,
    0,
    undefined,
  ])
})

it("patches coalesced between paints grow into one patch over the grid last drawn", () => {
  const store = new FrameStore()
  const a = gridValues(0, 2)
  store.set("wave", spectroFrame(a))
  const drawn = store.wave.frame!
  store.markSynced("wave", drawn)
  // Two patches and a frame without a payload land before the next paint.
  const b = written(a, gridValues(20), 1, 1)
  const c = written(b, gridValues(40), 3, 1)
  store.set("wave", spectroFrame(b, { first: 1, cols: 1 }))
  store.set("wave", spectroFrame(c, { first: 3, cols: 1 }))
  store.set("wave", spectroFrame(null))
  const row = rowOf(store.wave.frame)
  expect(same(row, c)).toBe(true)
  expect(row.grid).toMatchObject({
    hasPayload: true,
    patchK0: 11,
    patchCols: 3,
  })
  expect(row.grid?.patchBase).toBe(rowOf(drawn).samples)

  // Drawn: the next patch is over the grid just drawn.
  store.markSynced("wave", store.wave.frame!)
  const d = written(c, gridValues(60), 0, 1)
  store.set("wave", spectroFrame(d, { first: 0, cols: 1 }))
  const next = rowOf(store.wave.frame)
  expect(same(next, d)).toBe(true)
  expect(next.grid).toMatchObject({ patchK0: 10, patchCols: 1 })
  expect(next.grid?.patchBase).toBe(row.samples)
})

it("a patch then a reset, or a reset then a patch, is drawn whole", () => {
  const a = gridValues(0)
  const b = written(a, gridValues(20), 2, 1)
  const reset = gridValues(100, 1)
  const c = written(reset, gridValues(120), 0, 2)

  const store = new FrameStore()
  store.set("wave", spectroFrame(a))
  store.markSynced("wave", store.wave.frame!)
  store.set("wave", spectroFrame(b, { first: 2, cols: 1 }))
  // The grid moved: whole, on the new columns, and no patch is left.
  store.set("wave", spectroFrame(reset, undefined, K0 + 2))
  let row = rowOf(store.wave.frame)
  expect(same(row, reset)).toBe(true)
  expect(row.grid?.k0).toBe(K0 + 2)
  expect(row.grid?.patchK0).toBeUndefined()

  // A patch over that whole grid before anything drew it: drawn whole too.
  store.set("wave", spectroFrame(c, { first: 0, cols: 2 }, K0 + 2))
  row = rowOf(store.wave.frame)
  expect(same(row, c)).toBe(true)
  expect(row.grid?.hasPayload).toBe(true)
  expect(row.grid?.patchK0).toBeUndefined()
  expect(row.grid?.patchBase).toBeUndefined()
})

it("a payload carried past a frame without one keeps its patch", () => {
  const a = gridValues(0)
  const b = written(a, gridValues(20), 1, 1)
  const held: HeldGrids = new Map()
  const first = applySpectroPatches(held, spectroFrame(a))
  const patched = applySpectroPatches(
    held,
    spectroFrame(b, { first: 1, cols: 1 })
  )
  const merged = mergeCoalescedSpectroPayloads(patched, spectroFrame(null))
  const row = rowOf(merged)
  expect(row.samples).toBe(rowOf(patched).samples)
  expect(row.count).toBe((COLS * BINS) / 2)
  expect(row.grid).toMatchObject({
    hasPayload: true,
    patchK0: 11,
    patchCols: 1,
  })
  expect(row.grid?.patchBase).toBe(rowOf(first).samples)
  // Another layout, or another viewport, carries nothing.
  const moved = spectroFrame(null, undefined, K0 + 1)
  expect(mergeCoalescedSpectroPayloads(patched, moved)).toBe(moved)
  const other = spectroFrame(null, undefined, K0, "other")
  expect(mergeCoalescedSpectroPayloads(patched, other)).toBe(other)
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

it("a helicorder spectrogram line sent in a frame nobody drew is drawn from the next", () => {
  const store = new FrameStore()
  store.set("heli", heli([spectroLine(1), spectroLine(2, 2)]))
  store.markSynced("heli", store.heli.frame!)
  doc.set("hidden")
  // The newest line changes in a frame the hidden window never draws, and
  // the frame after sends no line at all.
  store.set("heli", heli([spectroLine(null), spectroLine(3, 2)]))
  store.set("heli", heli([spectroLine(null), spectroLine(null, 2)]))
  doc.set("visible")
  const shown = store.heli.frame!
  expect(shown.rows.map((row) => row.grid?.hasPayload)).toEqual([false, true])
  expect(Array.from(shown.rows[1]?.samples ?? [])).toEqual([3, 3, 3, 3])

  // Once drawn, a frame without payloads uploads nothing again.
  store.markSynced("heli", shown)
  store.set("heli", heli([spectroLine(null), spectroLine(null, 2)]))
  expect(store.heli.frame?.rows.map((row) => row.grid?.hasPayload)).toEqual([
    false,
    false,
  ])
  // A line that rolled, or another grid, carries nothing.
  const prev = heli([spectroLine(4), spectroLine(5, 2)])
  const rolled = heli([spectroLine(null), spectroLine(null, 2)], [900, 1_800])
  expect(mergeCoalescedSpectroPayloads(prev, rolled)).toBe(rolled)
  const moved = heli([spectroLine(null, 1), spectroLine(null, 3)])
  expect(mergeCoalescedSpectroPayloads(prev, moved)).toBe(moved)
})
