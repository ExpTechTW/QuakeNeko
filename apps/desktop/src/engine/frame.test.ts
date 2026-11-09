import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, it } from "vitest"

import { coverageSeconds, decodeFrame } from "./frame.ts"

const fixturePath = resolve(
  dirname(fileURLToPath(import.meta.url)),
  "../../../../crates/qn-engine/tests/fixtures/frame_v1.bin"
)

function alignedFixture(): ArrayBuffer {
  const file = readFileSync(fixturePath)
  const copy = new ArrayBuffer(file.byteLength)
  new Uint8Array(copy).set(file)
  return copy
}

it("decodes the golden frame field for field without copying samples", () => {
  const buffer = alignedFixture()
  const frame = decodeFrame(buffer)

  expect(frame.viewport).toBe("main")
  expect(frame.now).toBe(1000)
  expect(frame.t0).toBe(900)
  expect(frame.t1).toBe(1000)
  expect(frame.dt).toBe(1)
  expect(frame.k0).toBe(900)
  expect(frame.ticks).toEqual([
    { t: 960, major: true, label: "00:16:00" },
  ])

  expect(frame.rows).toHaveLength(1)
  const row = frame.rows[0]
  expect(row.label).toBe("TW.NACB..BHZ")
  expect(row.rate).toBe(20)
  expect(row.yMin).toBe(-2)
  expect(row.yMax).toBe(2)
  expect(row.latencyS).toBe(1.5)
  expect(row.mode).toBe("columns")
  expect(row.count).toBe(2)
  expect(row.coverage).toEqual([{ state: "held", t0: 900, t1: 1000 }])
  expect(Array.from(row.samples)).toEqual([1, 2.5, -3, 4])
  expect(row.samples.buffer).toBe(buffer)
  expect(coverageSeconds(row, "held")).toBe(100)
  expect(coverageSeconds(row, "empty")).toBe(0)
})
