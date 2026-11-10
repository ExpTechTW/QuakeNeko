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
