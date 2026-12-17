import { afterEach, beforeEach, expect, it, vi } from "vitest"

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
