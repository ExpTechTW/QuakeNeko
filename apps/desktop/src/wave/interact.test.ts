import { expect, it } from "vitest"

import { decodeFrame } from "@/engine/frame.ts"
import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import {
  captionFits,
  coverageCaption,
  formatClock,
  liveEdgesAt,
  rowLabel,
  sampleValue,
  zoomAbout,
} from "./interact.ts"

it("zooms about the cursor and labels a channel on one line", () => {
  const next = zoomAbout(900, 100, 960, 2)
  expect(next.span).toBe(50)
  expect(next.left).toBeCloseTo(930)
  expect(rowLabel("TW.NACB..BHZ")).toBe("NACB BHZ")
  expect(rowLabel("IU.TATO.00.BHZ")).toBe("TATO BHZ")
})

it("reads the column under the cursor and formats the clock from an epoch", () => {
  const file = readFileSync(
    resolve(
      dirname(fileURLToPath(import.meta.url)),
      "../../../../crates/qn-engine/tests/fixtures/frame_v1.bin"
    )
  )
  const bytes = new ArrayBuffer(file.byteLength)
  new Uint8Array(bytes).set(file)
  const frame = decodeFrame(bytes)
  const row = frame.rows[0]
  expect(sampleValue(frame, row, 900.5)).toBeCloseTo((1 + 2.5) / 2)
  expect(formatClock(1_700_000_000, 8 * 3600)).toBe(
    formatClock(1_700_000_000 + 8 * 3600, 0)
  )
  expect(formatClock(0, 0)).toBe("00:00:00")
  const live = liveEdgesAt(1_000, 0.5, 100)
  expect(live.span).toBe(100)
  expect(live.left).toBeCloseTo(900.5)
})

it("labels loading, empty and failed, and skips the live tail", () => {
  expect(coverageCaption("loading")).toBe("loading")
  expect(coverageCaption("empty")).toBe("empty")
  expect(coverageCaption("failed")).toBe("failed")
  expect(coverageCaption("awaiting")).toBeNull()
  expect(coverageCaption("held")).toBeNull()
})

it("draws a coverage caption only when the visible span holds it", () => {
  expect(captionFits(1, 200, "Loading…")).toBe(true)
  expect(captionFits(0.05, 200, "Loading…")).toBe(false)
  expect(captionFits(1, 0, "載入中…")).toBe(false)
})
