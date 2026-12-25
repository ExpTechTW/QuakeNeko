import { expect, it } from "vitest"

import type { Tick } from "@/engine/frame.ts"
import { snapLeft } from "./geometry.ts"
import { AXIS_CHAR_PX, AXIS_GAP_PX, formatClock } from "./interact.ts"
import { gridLines, liveOrigin, timeRowRuns, timeStrip } from "./timeStrip.ts"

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
  ).toEqual({ shift: 0, lines: [], clocks: [], dates: [], zone: "UTC+8" })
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

it("puts each gridline on a whole device pixel, from the plot's left edge on", () => {
  const major = (x: number) => ({ t: x, major: true, x })
  expect(gridLines([], 2)).toEqual([])
  expect(
    gridLines(
      [major(-0.2), major(10.3), { t: 20, major: false, x: 20 }, major(50.8)],
      2
    )
  ).toEqual([
    { t: 10.3, left: 10.5 },
    { t: 50.8, left: 51 },
  ])
  expect(gridLines([major(10.3)], 1)).toEqual([{ t: 10.3, left: 10 }])
  // A ratio that is none counts as 1.
  expect(gridLines([major(10.3)], 0)).toEqual([{ t: 10.3, left: 10 }])
  // From an origin, "left of the plot" is left of the shift.
  expect(gridLines([major(99.9), major(100)], 1, 100)).toEqual([
    { t: 100, left: 100 },
  ])
})

it("breaks the gridlines at rows without a time axis", () => {
  const rows = ["wave", "spectrogram", "xy", "xy", "wave", "wave", "xy"].map(
    (mode) => ({ mode })
  )
  expect(timeRowRuns(rows, 0, 6)).toEqual([
    { first: 0, count: 2 },
    { first: 4, count: 2 },
  ])
  // Only the visible rows, and never past the last one.
  expect(timeRowRuns(rows, 1, 4)).toEqual([
    { first: 1, count: 1 },
    { first: 4, count: 1 },
  ])
  expect(timeRowRuns(rows, -3, 40)).toEqual(timeRowRuns(rows, 0, 6))
  expect(timeRowRuns(rows, 2, 3)).toEqual([])
  expect(timeRowRuns([], 0, -1)).toEqual([])
})

it("a live strip only shifts from one device pixel to the next", () => {
  // Every pixel of 90 s at 600 s on 1336 device pixels, over a midnight.
  const span = 600
  const [plotWidth, dpr] = [668, 2]
  const px = span / (plotWidth * dpr)
  const from = Date.UTC(2026, 10, 7, 15, 58) / 1000
  const ticks = clockTicks(1200, 60, from - 300)
  let last: ReturnType<typeof timeStrip> | null = null
  let moved = 0
  for (let step = 0; step * px < 90; step += 1) {
    const left = snapLeft(from + step * px, span, plotWidth * dpr)
    const edges = { left, span }
    const opts = { offsetSeconds: TAIPEI, dpr }
    const strip = timeStrip(ticks, edges, plotWidth, {
      ...opts,
      origin: liveOrigin(edges),
    })
    // The same ticks and labels at the same places as a strip counted from
    // the plot's left edge.
    const plain = timeStrip(ticks, edges, plotWidth, opts)
    expect(plain.shift).toBe(0)
    expect(strip.lines.map((line) => line.t)).toEqual(
      plain.lines.map((line) => line.t)
    )
    for (const [k, line] of strip.lines.entries()) {
      expect(line.x - strip.shift).toBeCloseTo(plain.lines[k]!.x, 4)
    }
    for (const name of ["clocks", "dates"] as const) {
      expect(strip[name].map((label) => [label.t, label.text])).toEqual(
        plain[name].map((label) => [label.t, label.text])
      )
      for (const [k, label] of strip[name].entries()) {
        expect(label.left - strip.shift).toBeCloseTo(plain[name][k]!.left, 4)
      }
    }
    // The gridlines sit on device pixels, where the canvas puts their time.
    for (const line of gridLines(strip.lines, dpr, strip.shift)) {
      const device = (line.left - strip.shift) * dpr
      expect(device).toBeCloseTo(Math.round(device), 6)
      expect(Math.abs(device - (line.t - left) / px)).toBeLessThan(0.501)
    }
    if (last !== null) {
      expect((strip.shift - last.shift) * dpr).toBeCloseTo(1, 6)
      const before = new Map(last.lines.map((line) => [line.t, line.x]))
      for (const line of strip.lines) {
        expect(before.get(line.t) ?? line.x).toBe(line.x)
      }
      const lefts = new Map(last.clocks.map((label) => [label.t, label.left]))
      moved += strip.clocks.filter(
        (label) => (lefts.get(label.t) ?? label.left) !== label.left
      ).length
    }
    last = strip
  }
  // A clock label itself moves only when it stops or starts being centred.
  expect(moved).toBeGreaterThan(0)
  expect(moved).toBeLessThanOrEqual(6)
})

it("counts a live strip from a time that stays for a whole span", () => {
  expect(liveOrigin({ left: 1_250, span: 600 })).toBe(1_200)
  expect(liveOrigin({ left: 1_799.9, span: 600 })).toBe(1_200)
  expect(liveOrigin({ left: 1_800, span: 600 })).toBe(1_800)
})
