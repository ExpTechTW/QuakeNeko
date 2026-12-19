import { expect, it } from "vitest"

import { decodeFrame, type Row } from "@/engine/frame.ts"
import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import {
  BOX_MIN_PX,
  BOX_MIN_S,
  boxZoomRange,
  captionFits,
  coverageCaption,
  formatClock,
  formatScale,
  keptTickLabels,
  liveEdgesAt,
  markerLayout,
  pickLabel,
  polarityOf,
  rowLabel,
  rowParts,
  sampleValue,
} from "./interact.ts"

it("box-zooms a drag of at least half a second and 4 pixels, earlier time first", () => {
  expect(BOX_MIN_S).toBe(0.5)
  expect(BOX_MIN_PX).toBe(4)
  expect(boxZoomRange(20, 10, 80, 20)).toEqual({ t0: 10, t1: 20 })
  expect(boxZoomRange(10, 10.5, 0, 4)).toEqual({ t0: 10, t1: 10.5 })
  expect(boxZoomRange(10.5, 10, 4, 0)).toEqual({ t0: 10, t1: 10.5 })
  expect(boxZoomRange(10, 10.49, 0, 400)).toBeNull()
  expect(boxZoomRange(0, 30, 0, 3.9)).toBeNull()
  expect(boxZoomRange(Number.NaN, 30, 0, 40)).toBeNull()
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

function markedRow(picks: Row["picks"], arrivals: Row["arrivals"]): Row {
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

function placed(
  id: string,
  nslc: string,
  phase: string,
  time: number,
  owner: "current" | "other" | "unassociated" = "current"
) {
  return { id, nslc, phase, time, owner }
}

it("lays out the station's picks and the row's arrivals that fall inside the view", () => {
  const edges = { left: 1000, span: 100 }
  const p1 = placed("p1", "TW.NACB..BHZ", "P", 1050)
  const p2 = placed("p2", "TW.NACB..BHE", "S", 990)
  const p3 = placed("p3", "TW.NACB..BHN", "P", 1100, "other")
  const p4 = placed("p4", "TW.NACB..BHZ", "S", 1060.5, "unassociated")
  const laid = markerLayout(
    markedRow(
      [],
      [
        { phase: "S", time: 1000 },
        { phase: "P", time: 1050.5 },
        { phase: "P", time: 1051 },
        { phase: "S", time: 1060 },
        { phase: "P", time: 1099.5 },
        { phase: "S", time: 1200 },
      ]
    ),
    [p1, p2, p3, p4],
    edges
  )
  expect(laid).toEqual([
    { kind: "pick", pick: p1, leftPercent: 50, ink: "filled" },
    { kind: "pick", pick: p3, leftPercent: 100, ink: "outlined" },
    { kind: "pick", pick: p4, leftPercent: 60.5, ink: "filled" },
    {
      kind: "arrival",
      phase: "S",
      time: 1000,
      leftPercent: 0,
    },
    {
      kind: "arrival",
      phase: "P",
      time: 1050.5,
      leftPercent: 50.5,
    },
    {
      kind: "arrival",
      phase: "P",
      time: 1051,
      leftPercent: 51,
    },
    // Every arrival keeps its label, beside a pick of its phase too.
    {
      kind: "arrival",
      phase: "S",
      time: 1060,
      leftPercent: 60,
    },
    {
      kind: "arrival",
      phase: "P",
      time: 1099.5,
      leftPercent: 99.5,
    },
  ])
  expect(markerLayout(markedRow([], []), [p1], { left: 0, span: 0 })).toEqual(
    []
  )
})

it("labels picks with polarity and a weight above 0", () => {
  expect(pickLabel("P", "up", 0)).toBe("P▲")
  expect(pickLabel("P", "Down", 2)).toBe("P▼2")
  expect(pickLabel("S", "unknown", 0)).toBe("S")
  expect(pickLabel("S", "", 1)).toBe("S1")
  expect(polarityOf("UP")).toBe("Up")
  expect(polarityOf("down")).toBe("Down")
  expect(polarityOf("?")).toBe("Unknown")
})

it("draws a coverage caption only when the visible span holds it", () => {
  expect(captionFits(1, 200, "Loading…")).toBe(true)
  expect(captionFits(0.05, 200, "Loading…")).toBe(false)
  expect(captionFits(1, 0, "載入中…")).toBe(false)
})

it("formatScale fits a row's scale in five characters", () => {
  expect(formatScale(3520)).toBe("3.5k")
  expect(formatScale(-3520)).toBe("-3.5k")
  expect(formatScale(1_234_567)).toBe("1.2M")
  expect(formatScale(2.5e9)).toBe("2.5G")
  expect(formatScale(999_600)).toBe("1M")
  expect(formatScale(999.7)).toBe("1k")
  expect(formatScale(352.4)).toBe("352")
  expect(formatScale(12.34)).toBe("12")
  expect(formatScale(1.234)).toBe("1.2")
  expect(formatScale(0.0123)).toBe("0.012")
  expect(formatScale(0.0042)).toBe("4.2e-3")
  expect(formatScale(0)).toBe("0")
  expect(formatScale(Number.NaN)).toBe("—")
})
