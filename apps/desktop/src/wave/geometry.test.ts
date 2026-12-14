import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, it } from "vitest"

import { decodeFrame } from "@/engine/frame.ts"
import {
  WaveResources,
  columnPlacement,
  coverageFloats,
  coverageInstances,
  liveEdges,
  snapLeft,
  type BufferDevice,
  type BufferHandle,
} from "./geometry.ts"

class FakeDevice implements BufferDevice {
  created = 0
  deleted = 0
  uploads = 0
  private next = 1

  createBuffer(): BufferHandle {
    this.created += 1
    const id = this.next
    this.next += 1
    return { id }
  }

  deleteBuffer(): void {
    this.deleted += 1
  }

  upload(): void {
    this.uploads += 1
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
