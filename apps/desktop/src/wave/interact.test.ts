import { expect, it } from "vitest"

import { decodeFrame, type Row } from "@/engine/frame.ts"
import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import {
  analyzeSelection,
  captionFits,
  clampEdgesToNow,
  coverageCaption,
  formatClock,
  keptTickLabels,
  liveEdgesAt,
  markerLayout,
  nearestPick,
  rowAt,
  rowLabel,
  rowParts,
  sampleValue,
} from "./interact.ts"

it("accepts a Shift-drag that covers a second and 4 pixels, earlier time first", () => {
  expect(analyzeSelection(20, 10, 80, 20)).toEqual({ t0: 10, t1: 20 })
  expect(analyzeSelection(10, 11, 0, 4)).toEqual({ t0: 10, t1: 11 })
  expect(analyzeSelection(10, 10.9, 0, 40)).toBeNull()
  expect(analyzeSelection(0, 30, 0, 3.9)).toBeNull()
})

it("drops tick labels that would land on the previous one", () => {
  const wide = [
    { x: 0, text: "03:43:00" },
    { x: 60, text: "03:43:05" },
    { x: 120, text: "03:43:10" },
  ]
  expect(keptTickLabels(wide)).toEqual([true, true, true])
  const tight = [
    { x: 0, text: "03:43:00" },
    { x: 30, text: "03:43:05" },
    { x: 60, text: "03:43:10" },
  ]
  expect(keptTickLabels(tight)).toEqual([true, false, true])
  expect(keptTickLabels([{ x: 0, text: "" }])).toEqual([false])
})

it("never lets a view end past now, keeping its span", () => {
  expect(clampEdgesToNow({ left: 950, span: 100 }, 1000)).toEqual({
    left: 900,
    span: 100,
  })
  expect(clampEdgesToNow({ left: 800, span: 100 }, 1000)).toEqual({
    left: 800,
    span: 100,
  })
  expect(clampEdgesToNow({ left: 900, span: 100 }, 1000)).toEqual({
    left: 900,
    span: 100,
  })
  expect(clampEdgesToNow({ left: 950, span: 100 }, Number.NaN)).toEqual({
    left: 950,
    span: 100,
  })
})

it("finds the row under a pointer height", () => {
  expect(rowAt(100, 100, 400, 4)).toBe(0)
  expect(rowAt(299.9, 100, 400, 4)).toBe(1)
  expect(rowAt(499.9, 100, 400, 4)).toBe(3)
  expect(rowAt(500, 100, 400, 4)).toBeNull()
  expect(rowAt(99, 100, 400, 4)).toBeNull()
  expect(rowAt(200, 100, 0, 4)).toBeNull()
  expect(rowAt(200, 100, 400, 0)).toBeNull()
})

it("labels a channel on one line", () => {
  expect(rowParts("TW.NACB..BHZ")).toEqual({ station: "NACB", channel: "BHZ" })
  expect(rowParts("IU.TATO.00.BHZ")).toEqual({
    station: "TATO",
    channel: "BHZ",
  })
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

function markedRow(
  picks: Row["picks"],
  arrivals: Row["arrivals"]
): Row {
  return {
    label: "TW.NACB..BHZ",
    rate: 20,
    yMin: -1,
    yMax: 1,
    latencyS: null,
    mode: "columns",
    count: 0,
    coverage: [],
    picks,
    arrivals,
    samples: new Float32Array(),
  }
}

it("lays out picks and arrivals that fall inside the view", () => {
  const edges = { left: 1000, span: 100 }
  const laid = markerLayout(
    markedRow(
      [
        { phase: "P", time: 1050, polarity: "up", weight: 1 },
        { phase: "S", time: 990, polarity: "down", weight: 0 },
        { phase: "S", time: 999, polarity: "up", weight: 1 },
        { phase: "P", time: 1100, polarity: "unknown", weight: 1 },
      ],
      [
        { phase: "S", time: 1000 },
        { phase: "P", time: 1050.5 },
        { phase: "P", time: 1051 },
        { phase: "S", time: 1060 },
        { phase: "P", time: 1080 },
        { phase: "S", time: 1200 },
      ]
    ),
    edges
  )
  expect(laid).toEqual([
    {
      kind: "pick",
      phase: "P",
      leftPercent: 50,
      polarity: "up",
      showLabel: true,
    },
    {
      kind: "pick",
      phase: "P",
      leftPercent: 100,
      polarity: "unknown",
      showLabel: true,
    },
    {
      kind: "arrival",
      phase: "S",
      leftPercent: 0,
      polarity: "",
      showLabel: false,
    },
    {
      kind: "arrival",
      phase: "P",
      leftPercent: 50.5,
      polarity: "",
      showLabel: false,
    },
    {
      kind: "arrival",
      phase: "P",
      leftPercent: 51,
      polarity: "",
      showLabel: false,
    },
    {
      kind: "arrival",
      phase: "S",
      leftPercent: 60,
      polarity: "",
      showLabel: true,
    },
    {
      kind: "arrival",
      phase: "P",
      leftPercent: 80,
      polarity: "",
      showLabel: true,
    },
  ])
  expect(markerLayout(markedRow([], []), { left: 0, span: 0 })).toEqual([])
})

it("chooses the nearest pick inside the pixel window", () => {
  const row = markedRow(
    [
      { phase: "P", time: 100, polarity: "up", weight: 1 },
      { phase: "S", time: 101, polarity: "down", weight: 1 },
    ],
    []
  )
  expect(nearestPick(row, 100.2, 10)).toMatchObject({ phase: "P", time: 100 })
  expect(nearestPick(row, 100.8, 10)).toMatchObject({ phase: "S", time: 101 })
  expect(nearestPick(row, 104, 10)).toBeNull()
  expect(nearestPick(markedRow([], []), 100, 10)).toBeNull()
})

it("draws a coverage caption only when the visible span holds it", () => {
  expect(captionFits(1, 200, "Loading…")).toBe(true)
  expect(captionFits(0.05, 200, "Loading…")).toBe(false)
  expect(captionFits(1, 0, "載入中…")).toBe(false)
})
