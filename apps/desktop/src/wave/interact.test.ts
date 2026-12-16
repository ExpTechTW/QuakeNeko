import { expect, it } from "vitest"

import { decodeFrame, type Row } from "@/engine/frame.ts"
import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import {
  AXIS_CHAR_PX,
  AXIS_GAP_PX,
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
  timeAxisTicks,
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

/** `HH:MM:SS` labels every `step` seconds over `[0, span]`. */
function clockTicks(span: number, step: number) {
  const ticks = []
  for (let t = 0; t <= span + 1e-9; t += step) {
    ticks.push({ t, major: true, label: formatClock(t, 3 * 3600 + 43 * 60) })
  }
  return ticks
}

it("spaces time-axis labels by the width the mono glyphs really take", () => {
  // SF Mono at 10 px advances 6.2 px; a 46.4 px estimate let labels touch.
  expect(AXIS_CHAR_PX).toBeGreaterThanOrEqual(6.2)
  // A 120 s recording labelled every 5 s, shown in a 5-minute window on a
  // 1280 px screen's plot.
  for (const plotWidth of [560, 700, 1340]) {
    for (const span of [30, 60, 120, 300, 600, 1800, 3600, 7200, 21600]) {
      const shown = timeAxisTicks(
        clockTicks(span, span / 240),
        { left: 0, span },
        plotWidth
      ).filter((tick) => tick.showLabel)
      expect(shown.length).toBeGreaterThanOrEqual(2)
      for (let i = 1; i < shown.length; i += 1) {
        const before = shown[i - 1]
        const after = shown[i]
        if (!before || !after) {
          continue
        }
        const gap =
          ((after.at - before.at) / 100) * plotWidth -
          before.label.length * AXIS_CHAR_PX
        expect(gap).toBeGreaterThanOrEqual(AXIS_GAP_PX)
      }
      for (const tick of shown) {
        expect(
          (tick.at / 100) * plotWidth + 4 + tick.label.length * AXIS_CHAR_PX
        ).toBeLessThanOrEqual(plotWidth)
      }
    }
  }
})

it("spaces time-axis labels for the density's text size", () => {
  // Spacious draws the axis at 12 px: 1.2 × the compact glyph width.
  const charPx = (AXIS_CHAR_PX * 12) / 10
  const ticks = clockTicks(600, 15)
  const compact = timeAxisTicks(ticks, { left: 0, span: 600 }, 700)
  const spacious = timeAxisTicks(ticks, { left: 0, span: 600 }, 700, charPx)
  const shown = (list: typeof compact) => list.filter((t) => t.showLabel)
  expect(shown(spacious).length).toBeLessThan(shown(compact).length)
  expect(shown(spacious).length).toBeGreaterThanOrEqual(2)
  const kept = shown(spacious)
  for (let i = 1; i < kept.length; i += 1) {
    const gap =
      ((kept[i]!.at - kept[i - 1]!.at) / 100) * 700 -
      kept[i - 1]!.label.length * charPx
    expect(gap).toBeGreaterThanOrEqual(AXIS_GAP_PX)
  }
  // The default is the compact width.
  expect(
    timeAxisTicks(ticks, { left: 0, span: 600 }, 700, AXIS_CHAR_PX)
  ).toEqual(compact)
})

it("keeps every label the engine spaced for the plot, and every tick line", () => {
  // The engine leaves at least 7 px per character plus 18 px between labels.
  const ticks = clockTicks(300, 60)
  const placed = timeAxisTicks(ticks, { left: 0, span: 300 }, 600)
  expect(placed.map((tick) => tick.at)).toEqual([0, 20, 40, 60, 80, 100])
  expect(placed.map((tick) => tick.showLabel)).toEqual([
    true,
    true,
    true,
    true,
    true,
    false,
  ])
  expect(placed[1]?.label).toBe("03:44:00")
  // Minor ticks have no label; ticks outside the view are dropped.
  const minor = timeAxisTicks(
    [
      { t: -5, major: true, label: "early" },
      { t: 10, major: false, label: null },
      { t: 400, major: true, label: "late" },
    ],
    { left: 0, span: 300 },
    600
  )
  expect(minor).toEqual([
    { t: 10, major: false, at: (10 / 300) * 100, label: "", showLabel: false },
  ])
  expect(timeAxisTicks(ticks, { left: 0, span: 0 }, 600)).toEqual([])
  expect(
    timeAxisTicks(ticks, { left: 0, span: 300 }, 0).some(
      (tick) => tick.showLabel
    )
  ).toBe(false)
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
      showLabel: true,
    },
    {
      kind: "arrival",
      phase: "P",
      time: 1050.5,
      leftPercent: 50.5,
      showLabel: false,
    },
    {
      kind: "arrival",
      phase: "P",
      time: 1051,
      leftPercent: 51,
      showLabel: false,
    },
    // Only the current event's picks hide an arrival's label.
    {
      kind: "arrival",
      phase: "S",
      time: 1060,
      leftPercent: 60,
      showLabel: true,
    },
    {
      kind: "arrival",
      phase: "P",
      time: 1099.5,
      leftPercent: 99.5,
      showLabel: true,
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
