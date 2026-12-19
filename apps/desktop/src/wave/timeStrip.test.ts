import { expect, it } from "vitest"

import type { Tick } from "@/engine/frame.ts"
import { AXIS_CHAR_PX, AXIS_GAP_PX, formatClock } from "./interact.ts"
import { gridBackground, timeStrip } from "./timeStrip.ts"

const TAIPEI = 8 * 3600

/** `HH:MM:SS` labels every `step` seconds over `[t0, t0 + span]`, Taipei time. */
function clockTicks(span: number, step: number, t0 = 0): Tick[] {
  const ticks: Tick[] = []
  for (let k = 0; t0 + k * step <= t0 + span + 1e-9; k += 1) {
    const t = t0 + k * step
    ticks.push({ t, major: true, label: formatClock(t, TAIPEI) })
  }
  return ticks
}

/** Kept labels keep the gap between them and the zone's end of the row to itself. */
function expectApart(
  strip: ReturnType<typeof timeStrip>,
  plotWidth: number,
  charPx = AXIS_CHAR_PX
) {
  const reserve = strip.zone.length * charPx + AXIS_GAP_PX
  for (let i = 1; i < strip.clocks.length; i += 1) {
    const before = strip.clocks[i - 1]!
    const after = strip.clocks[i]!
    expect(
      after.left - (before.left + before.text.length * charPx)
    ).toBeGreaterThanOrEqual(AXIS_GAP_PX)
  }
  for (const label of strip.clocks) {
    expect(label.left).toBeGreaterThanOrEqual(-0.5)
    expect(label.left + label.text.length * charPx).toBeLessThanOrEqual(
      plotWidth - reserve + 0.5
    )
  }
}

it("keeps time-axis labels apart, inside the plot and clear of the zone", () => {
  // SF Mono at 10 px advances 6.2 px; a narrower estimate let labels touch.
  expect(AXIS_CHAR_PX).toBeGreaterThanOrEqual(6.2)
  // Far denser labels than the engine spaces: a frame made for another width.
  for (const plotWidth of [560, 700, 1340]) {
    for (const span of [30, 60, 120, 300, 600, 1800, 3600, 7200, 21600]) {
      const strip = timeStrip(
        clockTicks(span, span / 240),
        { left: 0, span },
        plotWidth,
        { offsetSeconds: TAIPEI }
      )
      expect(strip.clocks.length).toBeGreaterThanOrEqual(2)
      expect(strip.lines).toHaveLength(241)
      expectApart(strip, plotWidth)
    }
  }
})

it("spaces the labels for the density's text size", () => {
  // Spacious draws the axis at 12 px: 1.2 × the compact glyph width.
  const charPx = (AXIS_CHAR_PX * 12) / 10
  const ticks = clockTicks(600, 15)
  const compact = timeStrip(ticks, { left: 0, span: 600 }, 700, {
    offsetSeconds: TAIPEI,
  })
  const spacious = timeStrip(ticks, { left: 0, span: 600 }, 700, {
    offsetSeconds: TAIPEI,
    charPx,
  })
  expect(spacious.clocks.length).toBeLessThan(compact.clocks.length)
  expect(spacious.clocks.length).toBeGreaterThanOrEqual(2)
  expectApart(spacious, 700, charPx)
  // The default is the compact width.
  expect(
    timeStrip(ticks, { left: 0, span: 600 }, 700, {
      offsetSeconds: TAIPEI,
      charPx: AXIS_CHAR_PX,
    })
  ).toEqual(compact)
})

it("centres each label under its gridline, and keeps every tick line", () => {
  // The engine leaves at least 7 px per character plus 18 px between labels.
  const ticks: Tick[] = [
    ...clockTicks(300, 60),
    { t: 10, major: false, label: null },
    { t: -5, major: true, label: "early" },
    { t: 400, major: true, label: "late" },
  ]
  const strip = timeStrip(ticks, { left: 0, span: 300 }, 600, {
    offsetSeconds: TAIPEI,
  })
  expect(strip.lines.map((line) => [line.x, line.major])).toEqual([
    [0, true],
    [20, false],
    [120, true],
    [240, true],
    [360, true],
    [480, true],
    [600, true],
  ])
  const width = 8 * AXIS_CHAR_PX
  expect(strip.clocks.map((label) => [label.text, label.left])).toEqual([
    // The first starts at its tick: centred it would cross the plot's edge.
    ["08:00:00", 0],
    ["08:01:00", 120 - width / 2],
    ["08:02:00", 240 - width / 2],
    ["08:03:00", 360 - width / 2],
    ["08:04:00", 480 - width / 2],
    // 08:05:00 at the right edge would run into the zone.
  ])
  expect(strip.zone).toBe("UTC+8")
  expect(
    timeStrip(ticks, { left: 0, span: 300 }, 600, { offsetSeconds: 0 })
  ).toMatchObject({ zone: "UTC" })
  expect(
    timeStrip(ticks, { left: 0, span: 0 }, 600, { offsetSeconds: TAIPEI })
  ).toEqual({ lines: [], clocks: [], dates: [], zone: "UTC+8" })
  expect(
    timeStrip(ticks, { left: 0, span: 300 }, 0, { offsetSeconds: TAIPEI })
      .clocks
  ).toEqual([])
})

it("writes the date under the first tick and where the axis crosses midnight", () => {
  // 23:58 to 00:04 Taipei time on 2026-11-07/08 (15:58 UTC).
  const t0 = Date.UTC(2026, 10, 7, 15, 58) / 1000
  const strip = timeStrip(
    clockTicks(360, 60, t0),
    { left: t0, span: 360 },
    720,
    { offsetSeconds: TAIPEI }
  )
  expect(strip.dates.map((date) => [date.text, date.x])).toEqual([
    ["2026-11-07", 0],
    ["2026-11-08", 240],
  ])
  // In UTC the same window is one day: one date.
  expect(
    timeStrip(clockTicks(360, 60, t0), { left: t0, span: 360 }, 720, {
      offsetSeconds: 0,
    }).dates.map((date) => date.text)
  ).toEqual(["2026-11-07"])
  // Day and month steps carry their dates in the labels already.
  const days: Tick[] = [
    { t: t0 + 2 * 3600, major: true, label: "11-08" },
    { t: t0 + 26 * 3600, major: true, label: "11-09" },
  ]
  expect(
    timeStrip(days, { left: t0, span: 30 * 3600 }, 720, {
      offsetSeconds: TAIPEI,
    }).dates
  ).toEqual([])
})

it("draws gridlines as one background per row, each on a whole device pixel", () => {
  expect(gridBackground([], "var(--chart-grid)")).toBeNull()
  expect(gridBackground([10.3, 50.8, -2], "var(--chart-grid)", 2)).toEqual({
    backgroundImage:
      "linear-gradient(var(--chart-grid), var(--chart-grid)), linear-gradient(var(--chart-grid), var(--chart-grid))",
    backgroundSize: "1px 100%",
    backgroundPosition: "10.5px 0, 51px 0",
    backgroundRepeat: "no-repeat",
  })
  expect(gridBackground([10.3], "red")?.backgroundPosition).toBe("10px 0")
})
