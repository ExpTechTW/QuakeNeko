import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, it } from "vitest"

import { decodeFrame, type Frame } from "@/engine/frame.ts"
import { fillKeptRows } from "@/state/frames.ts"
import {
  DrawGate,
  WaveResources,
  columnPlacement,
  coverageFloats,
  coverageInstances,
  liveEdges,
  livePixel,
  snapLeft,
  type BufferDevice,
  type BufferHandle,
} from "./geometry.ts"

class FakeDevice implements BufferDevice {
  created = 0
  deleted = 0
  uploads = 0
  /** Floats reserved for each live buffer, and how many times it was reserved. */
  readonly room = new Map<number, number>()
  readonly reserves = new Map<number, number>()
  private next = 1

  createBuffer(): BufferHandle {
    this.created += 1
    const id = this.next
    this.next += 1
    this.room.set(id, 0)
    return { id }
  }

  deleteBuffer(buffer: BufferHandle): void {
    this.deleted += 1
    this.room.delete(buffer.id)
  }

  reserve(buffer: BufferHandle, floats: number): void {
    this.room.set(buffer.id, floats)
    this.reserves.set(buffer.id, (this.reserves.get(buffer.id) ?? 0) + 1)
  }

  /** What each buffer holds: the last data written into it. */
  readonly contents = new Map<number, number[]>()

  upload(buffer: BufferHandle, data: Float32Array): void {
    this.uploads += 1
    // As bufferSubData: the data must fit what was reserved.
    expect(data.length).toBeLessThanOrEqual(this.room.get(buffer.id) ?? -1)
    this.contents.set(buffer.id, Array.from(data))
  }
}

function golden(): ReturnType<typeof decodeFrame> {
  const file = readFileSync(
    resolve(
      dirname(fileURLToPath(import.meta.url)),
      "../../../../crates/qn-engine/tests/fixtures/frame_v1.bin"
    )
  )
  const copy = new ArrayBuffer(file.byteLength)
  new Uint8Array(copy).set(file)
  return decodeFrame(copy)
}

it("keeps the same buffers when the next frame has the same shape", () => {
  const device = new FakeDevice()
  const resources = new WaveResources()
  const frame = golden()
  resources.sync(device, frame)
  const first = resources.rowBuffer(0)?.id
  const created = device.created

  resources.sync(device, frame)
  expect(resources.rowBuffer(0)?.id).toBe(first)
  expect(device.created).toBe(created)
  expect(device.deleted).toBe(0)

  const scrolled = liveEdges(frame, 1_000, 1_500)
  expect(scrolled.span).toBe(100)
  expect(scrolled.left).toBe(900.5)
  const placed = columnPlacement(900, 1, 900, 100)
  expect(placed.col0).toBeCloseTo(-1)
  expect(placed.colW).toBeCloseTo(0.02)
  expect(device.created).toBe(created)
})

/** A frame whose rows each hold `columns` envelope columns and a coverage list `spans` long. */
function columnsFrame(columns: number, rows = 3, spans = 1) {
  return {
    viewport: "main",
    now: 100,
    t0: 0,
    t1: 100,
    dt: 1,
    k0: 0,
    ticks: [],
    rows: Array.from({ length: rows }, (_, index) => ({
      label: `TW.STA${index}..BHZ`,
      rate: 100,
      yMin: -1,
      yMax: 1,
      latencyS: null,
      mode: "columns" as const,
      count: columns,
      coverage: Array.from({ length: spans }, (_, k) => ({
        state: "empty",
        t0: k * 10,
        t1: k * 10 + 5,
      })),
      picks: [],
      arrivals: [],
      samples: new Float32Array(columns * 2).fill(index),
    })),
  }
}

it("grows each row's buffer only when a frame needs more room", () => {
  const device = new FakeDevice()
  const resources = new WaveResources()
  const ids: number[][] = []
  for (const columns of [1000, 1001, 999, 1002]) {
    resources.sync(device, columnsFrame(columns))
    ids.push([0, 1, 2].map((index) => resources.rowBuffer(index)?.id ?? -1))
  }
  // Three rows and the coverage, each created once and never deleted.
  expect(device.created).toBe(4)
  expect(device.deleted).toBe(0)
  for (const frameIds of ids) {
    expect(frameIds).toEqual(ids[0])
  }
  for (const id of ids[0]) {
    // The first reservation, plus at most one reallocation.
    expect(device.reserves.get(id)).toBeLessThanOrEqual(2)
    expect(device.room.get(id)).toBeGreaterThanOrEqual(2004)
  }
  expect(device.uploads).toBe(16)

  // Fewer columns and quads reuse the room; more coverage grows its buffer.
  const coverage = resources.coverageBuffer()?.id ?? -1
  resources.sync(device, columnsFrame(10, 3, 40))
  resources.sync(device, columnsFrame(10, 3, 1))
  expect(resources.coverageCount()).toBe(3)
  expect(resources.coverageBuffer()?.id).toBe(coverage)
  expect(device.reserves.get(coverage)).toBe(2)
  expect(device.created).toBe(4)

  // Rows that go away, or become spectrograms, free their buffers.
  resources.sync(device, columnsFrame(10, 1))
  expect(device.deleted).toBe(2)
  resources.dispose(device)
  expect(device.room.size).toBe(0)
})

it("counts the same coverage instances it uploads, with xy rows present", () => {
  const span = { state: "loading", t0: 0, t1: 1 }
  const row = (mode: string, coverage: (typeof span)[]) => ({ mode, coverage })
  const frame = {
    t0: 0,
    rows: [
      row("columns", [span, { ...span, state: "held" }]),
      row("xy", [span, span]),
      row("spectrogram", [span]),
    ],
  } as unknown as Parameters<typeof coverageFloats>[0]
  expect(coverageInstances(frame)).toBe(2)
  expect(coverageFloats(frame).length / 4).toBe(coverageInstances(frame))
})

it("coalesces fragmented spectrogram coverage gaps into one smooth quad", () => {
  const frame = {
    t0: 0,
    t1: 600,
    rows: [
      {
        mode: "spectrogram",
        coverage: [
          { state: "unknown", t0: 10, t1: 11 },
          { state: "held", t0: 11, t1: 12 },
          { state: "unknown", t0: 12, t1: 13 },
          { state: "held", t0: 13, t1: 14 },
          { state: "unknown", t0: 14, t1: 15 },
          // Distant gap (> 8s held between them) stays separate.
          { state: "held", t0: 15, t1: 40 },
          { state: "unknown", t0: 40, t1: 45 },
        ],
      },
    ],
  } as unknown as Parameters<typeof coverageFloats>[0]
  const floats = Array.from(coverageFloats(frame))
  expect(coverageInstances(frame)).toBe(2)
  expect(floats).toEqual([10, 15, 0, 0, 40, 45, 0, 0])
})

it("snaps the left edge to whole device pixels so columns scroll rigidly", () => {
  const span = 100
  const devicePx = 1000 // 0.1 s per device pixel
  expect(snapLeft(10.04, span, devicePx)).toBeCloseTo(10.0, 12)
  expect(snapLeft(10.06, span, devicePx)).toBeCloseTo(10.1, 12)
  expect(snapLeft(10.04, 0, devicePx)).toBe(10.04)
  expect(snapLeft(10.04, span, 0)).toBe(10.04)
  // Column k keeps the same subpixel phase at every scroll position.
  const dt = 0.37
  const phase = (left: number) => {
    const x = (5 * dt - snapLeft(left, span, devicePx)) / (span / devicePx)
    return x - Math.floor(x)
  }
  const first = phase(0.013)
  for (const left of [0.21, 0.5, 3.333, 17.08]) {
    expect(phase(left)).toBeCloseTo(first, 6)
  }
})

it("livePixel is the device pixel snapLeft snaps to", () => {
  const cases: [number, number, number][] = [
    [10.04, 100, 1000],
    [10.06, 100, 1000],
    [1794253491.805142, 600, 1336],
    [1794253491.805142, 10, 977],
    [-3.3, 120, 701],
    [0, 21600, 2880],
  ]
  for (const [left, span, devicePx] of cases) {
    const pixel = livePixel(left, span, devicePx)
    expect(Number.isInteger(pixel)).toBe(true)
    expect(snapLeft(left, span, devicePx)).toBe(pixel * (span / devicePx))
    // Never more than half a device pixel from the unsnapped edge.
    expect(
      Math.abs(snapLeft(left, span, devicePx) - left) / (span / devicePx)
    ).toBeLessThanOrEqual(0.5 + 1e-6)
  }
  // Without a pixel grid it hands back the edge, so every change still shows.
  expect(livePixel(10.04, 0, 1000)).toBe(10.04)
  expect(livePixel(10.04, 100, 0)).toBe(10.04)
  expect(livePixel(Number.NaN, 100, 1000)).toBeNaN()
})

/** The live loop of WaveCanvas: one call per vsync, a draw only when the key changed. */
function liveLoop(gate: DrawGate) {
  let draws = 0
  const vsync = (key: readonly unknown[], ok = true) => {
    if (gate.unchanged(key)) {
      return
    }
    draws += 1
    gate.drawn(ok ? key : null)
  }
  return { vsync, draws: () => draws }
}

it("a live loop draws nothing more while no input changes", () => {
  const frame = {}
  const span = 600
  const width = 1336
  const px = span / width
  const loop = liveLoop(new DrawGate())
  const key = (left: number) => [
    frame,
    width,
    800,
    48,
    0,
    span,
    livePixel(left, span, width),
    "inferno",
  ]
  const left = 1794253000 + 0.1 * px
  for (let vsync = 0; vsync < 60; vsync += 1) {
    loop.vsync(key(left))
  }
  expect(loop.draws()).toBe(1)
  // Moving inside the same device pixel draws nothing either.
  for (let vsync = 0; vsync < 60; vsync += 1) {
    loop.vsync(key(left + (vsync / 60) * 0.3 * px))
  }
  expect(loop.draws()).toBe(1)
})

it("a live loop draws once per device pixel step", () => {
  const frame = {}
  const span = 600
  const width = 1336
  const loop = liveLoop(new DrawGate())
  const right0 = 1794253491.805142
  // One second of 60 Hz vsyncs while now advances 1 s: 1336 / 600 px.
  for (let vsync = 0; vsync <= 60; vsync += 1) {
    const left = right0 + vsync / 60 - span
    loop.vsync([frame, width, 800, 48, 0, span, livePixel(left, span, width)])
  }
  const steps =
    livePixel(right0 + 1 - span, span, width) -
    livePixel(right0 - span, span, width)
  expect(steps).toBeGreaterThanOrEqual(2)
  expect(loop.draws()).toBe(1 + steps)

  // A short span moves several pixels a vsync: every vsync draws.
  const fast = liveLoop(new DrawGate())
  for (let vsync = 0; vsync < 60; vsync += 1) {
    const left = right0 + vsync / 60 - 10
    fast.vsync([frame, width, 800, 48, 0, 10, livePixel(left, 10, width)])
  }
  expect(fast.draws()).toBe(60)
})

it("any other input change draws at once, and a failed draw is tried again", () => {
  const gate = new DrawGate()
  const loop = liveLoop(gate)
  const base = [{}, 1336, 800, 48, 0, 600, 4000, "inferno", undefined, {}]
  loop.vsync(base)
  expect(loop.draws()).toBe(1)
  for (let index = 0; index < base.length; index += 1) {
    const changed = [...base]
    changed[index] = index === 8 ? { dbMin: -10, dbMax: 40 } : Symbol(index)
    loop.vsync(changed)
    expect(loop.draws()).toBe(2 + index * 2)
    loop.vsync(base)
    expect(loop.draws()).toBe(3 + index * 2)
  }
  const drawn = loop.draws()
  // A draw that found no pixels is not remembered.
  loop.vsync([...base, "resized"], false)
  loop.vsync([...base, "resized"])
  expect(loop.draws()).toBe(drawn + 2)
  // NaN equals NaN, as React compares props.
  const nan = [...base, Number.NaN]
  loop.vsync(nan)
  loop.vsync([...base, Number.NaN])
  expect(loop.draws()).toBe(drawn + 3)
})

/** `coverageFloats` as it was, with a growing `number[]`: the parity reference. */
function coverageReference(frame: Parameters<typeof coverageFloats>[0]) {
  const values: number[] = []
  for (let index = 0; index < frame.rows.length; index += 1) {
    const row = frame.rows[index]
    if (row.mode === "xy") {
      continue
    }
    const span = Number.isFinite(frame.t1 - frame.t0) ? frame.t1 - frame.t0 : 0
    const bridgeS =
      row.mode === "spectrogram" ? 8 : span > 0 ? Math.min(0.5, span / 400) : 0
    let curStart = 0
    let curEnd = 0
    let curKind = -1
    const flush = () => {
      if (curKind >= 0) {
        values.push(curStart - frame.t0, curEnd - frame.t0, curKind, index)
        curKind = -1
      }
    }
    for (const item of row.coverage) {
      if (item.state === "held" || item.state === "awaiting") {
        continue
      }
      const kind =
        item.state === "failed" ? 1 : item.state === "loading" ? 2 : 0
      if (curKind === kind && item.t0 - curEnd <= bridgeS + 1e-6) {
        curEnd = Math.max(curEnd, item.t1)
      } else {
        flush()
        curStart = item.t0
        curEnd = item.t1
        curKind = kind
      }
    }
    flush()
  }
  return new Float32Array(values)
}

it("fills the coverage quads straight into a Float32Array, as before", () => {
  const t0 = 1794253371.805142
  const states = ["loading", "empty", "failed", "held", "awaiting", "unknown"]
  const modes = ["columns", "polyline", "spectrogram", "xy", "columns"]
  const rows = modes.map((mode, index) => ({
    mode,
    coverage: Array.from({ length: 40 }, (_, k) => {
      const start = t0 + k * 3.1 + index * 0.37
      return {
        state: states[(k * (index + 1) + (k >> 2)) % states.length],
        t0: start,
        t1: start + 1.3 + (k % 3) * 0.9,
      }
    }),
  }))
  const frame = { t0, t1: t0 + 120, rows } as unknown as Parameters<
    typeof coverageFloats
  >[0]
  const floats = coverageFloats(frame)
  expect(floats).toBeInstanceOf(Float32Array)
  expect(Array.from(floats)).toEqual(Array.from(coverageReference(frame)))
  expect(floats.length).toBeGreaterThan(40)
  expect(coverageInstances(frame)).toBe(floats.length / 4)
  const recorded = golden()
  expect(Array.from(coverageFloats(recorded))).toEqual(
    Array.from(coverageReference(recorded))
  )
})

/**
 * A helicorder frame with one line per value, two columns a line. A kept
 * line has no samples, as the engine sends it. Every sync uploads the one
 * coverage quad.
 */
function heliFrame(values: number[], kept: boolean[] = []): Frame {
  return {
    viewport: "helicorder",
    now: 1_000,
    t0: 0,
    t1: 300,
    dt: 150,
    k0: 0,
    ticks: [],
    rows: values.map((value, index) => ({
      label: `line ${index}`,
      rate: 20,
      yMin: -1,
      yMax: 1,
      latencyS: null,
      mode: "columns" as const,
      count: kept[index] ? 0 : 2,
      // The newest line is still loading its end: one coverage quad.
      coverage:
        index === values.length - 1
          ? [{ state: "loading", t0: 200, t1: 300 }]
          : [],
      picks: [],
      arrivals: [],
      kept: kept[index] ?? false,
      samples: kept[index]
        ? new Float32Array(0)
        : Float32Array.from([value, value + 1, value + 2, value + 3]),
    })),
    helicorder: {
      lineS: 300,
      lines: values.map((_, index) => index * 300),
      nowLine: values.length - 1,
      nowOffsetS: 100,
      half: 1,
    },
  }
}

/** What each row's buffer holds. */
function held(device: FakeDevice, resources: WaveResources, rows: number) {
  return Array.from({ length: rows }, (_, index) =>
    device.contents.get(resources.rowBuffer(index)?.id ?? -1)
  )
}

it("a kept helicorder line keeps its buffer and data instead of uploading again", () => {
  const device = new FakeDevice()
  const resources = new WaveResources()
  const line = (value: number) => [value, value + 1, value + 2, value + 3]
  const first = heliFrame([10, 20, 30])
  resources.sync(device, first)
  expect(device.uploads).toBe(4)
  const ids = [0, 1, 2].map((index) => resources.rowBuffer(index)?.id)

  // Only the newest line changed: it and the coverage upload, nothing else.
  const second = fillKeptRows(first, heliFrame([10, 20, 31], [true, true]))
  expect(second.rows.map((row) => row.count)).toEqual([2, 2, 2])
  resources.sync(device, second)
  expect(device.uploads).toBe(6)
  expect([0, 1, 2].map((index) => resources.rowBuffer(index)?.id)).toEqual(ids)
  expect(held(device, resources, 3)).toEqual([line(10), line(20), line(31)])

  // Every line kept: only the coverage uploads.
  resources.sync(
    device,
    fillKeptRows(second, heliFrame([10, 20, 31], [true, true, true]))
  )
  expect(device.uploads).toBe(7)
  expect(held(device, resources, 3)).toEqual([line(10), line(20), line(31)])
  expect(device.created).toBe(4)
})

it("a kept line uploads when the frame that changed it was never synced", () => {
  const device = new FakeDevice()
  const resources = new WaveResources()
  const line = (value: number) => [value, value + 1, value + 2, value + 3]
  const first = heliFrame([10, 20, 30])
  resources.sync(device, first)
  // Two frames before one paint (or a hidden page): the newest line changed
  // in the frame that is skipped and is kept in the one that is drawn.
  const skipped = fillKeptRows(first, heliFrame([10, 20, 32], [true, true]))
  const drawn = fillKeptRows(
    skipped,
    heliFrame([10, 20, 32], [true, true, true])
  )
  expect(drawn.rows.every((row) => row.kept)).toBe(true)
  resources.sync(device, drawn)
  // The newest line and the coverage; the other two lines stay.
  expect(device.uploads).toBe(6)
  expect(held(device, resources, 3)).toEqual([line(10), line(20), line(32)])

  // New buffers (a lost context, another renderer) get every line whole.
  const fresh = new FakeDevice()
  const again = new WaveResources()
  again.sync(fresh, drawn)
  expect(fresh.uploads).toBe(4)
  expect(held(fresh, again, 3)).toEqual([line(10), line(20), line(32)])
})
