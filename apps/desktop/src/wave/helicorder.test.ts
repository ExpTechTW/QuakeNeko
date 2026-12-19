import { expect, it } from "vitest"

import type { Station } from "@/engine/client.ts"
import { translate } from "@/i18n/index.ts"
import { TICK_GAP_PX } from "@/lib/chartAxis.ts"
import {
  bandSegments,
  channelText,
  defaultChannel,
  heliChannel,
  heliHeader,
  heliSpanSeconds,
  labelStep,
  lineCount,
  lineTime,
  markAt,
  minuteAxis,
  nowOffset,
  pointerTime,
  scrollEnd,
  WAVE_ANCHOR,
  windowAt,
} from "./helicorder.ts"

it("spaces line labels by at least 14 px and always keeps the first", () => {
  expect(labelStep(28)).toBe(1)
  expect(labelStep(14)).toBe(1)
  expect(labelStep(13.9)).toBe(2)
  expect(labelStep(7)).toBe(2)
  expect(labelStep(4)).toBe(4)
  expect(labelStep(0)).toBe(Number.MAX_SAFE_INTEGER)
  expect(0 % labelStep(0)).toBe(0)
  expect(1 % labelStep(7)).not.toBe(0)
})

it("reads the hover time from the line start", () => {
  expect(lineTime(1_700_000_000, 0.25, 900)).toBe(1_700_000_225)
  expect(lineTime(100, 0, 900)).toBe(100)
  expect(lineTime(100, 1, 600)).toBe(700)
  expect(lineTime(100, 1.4, 600)).toBe(700)
  expect(lineTime(100, -0.2, 600)).toBe(100)
})

it("keeps the extrapolated now line inside the line", () => {
  expect(nowOffset(300, 10, 900)).toBe(310)
  expect(nowOffset(890, 20, 900)).toBe(900)
  expect(nowOffset(5, -10, 900)).toBe(0)
  expect(nowOffset(0, 0, 0)).toBe(0)
})

it("defaults to the first vertical channel and caps the line count", () => {
  const stations: Station[] = [
    {
      id: { net: "TW", sta: "KMNB" },
      name: "",
      channels: [
        { loc: "", cha: "BHE" },
        { loc: "", cha: "BHN" },
      ],
    },
    {
      id: { net: "TW", sta: "NACB" },
      name: "Nanao",
      channels: [
        { loc: "", cha: "BHZ" },
        { loc: "", cha: "BHN" },
      ],
    },
  ]
  expect(defaultChannel(stations)).toEqual({
    net: "TW",
    sta: "NACB",
    loc: "",
    cha: "BHZ",
  })
  expect(defaultChannel([])).toBeNull()
  expect(lineCount(12, 15)).toBe(48)
  expect(lineCount(24, 5)).toBe(288)
  expect(lineCount(48, 5)).toBe(288)
})

const LINES = [1000, 1900, 2800, 3700]

it("reads the pointer time from the line under it, clamped to the plot", () => {
  expect(pointerTime(LINES, 900, 0.5, 0.1)).toBe(1450)
  expect(pointerTime(LINES, 900, 0.25, 0.3)).toBe(2125)
  expect(pointerTime(LINES, 900, 0, 0.99)).toBe(3700)
  expect(pointerTime(LINES, 900, 1.5, 2)).toBe(4600)
  expect(pointerTime(LINES, 900, -1, -0.5)).toBe(1000)
  expect(pointerTime([], 900, 0.5, 0.5)).toBeNull()
  expect(pointerTime(LINES, 0, 0.5, 0.5)).toBeNull()
  expect(pointerTime(LINES, 900, Number.NaN, 0.5)).toBeNull()
})

it("draws the wave window on every line it touches, across line breaks", () => {
  // Inside one line.
  expect(bandSegments(LINES, 900, 1225, 1450)).toEqual([
    { line: 0, x0: 0.25, x1: 0.5 },
  ])
  // Across the break between line 1 and line 2.
  expect(bandSegments(LINES, 900, 2575, 3025)).toEqual([
    { line: 1, x0: 0.75, x1: 1 },
    { line: 2, x0: 0, x1: 0.25 },
  ])
  // Longer than a line: the middle line is covered whole.
  expect(bandSegments(LINES, 900, 1450, 3250)).toEqual([
    { line: 0, x0: 0.5, x1: 1 },
    { line: 1, x0: 0, x1: 1 },
    { line: 2, x0: 0, x1: 0.5 },
  ])
  // Partly before the first line or after the last.
  expect(bandSegments(LINES, 900, 500, 1090)).toEqual([
    { line: 0, x0: 0, x1: 0.1 },
  ])
  expect(bandSegments(LINES, 900, 4510, 9000)).toEqual([
    { line: 3, x0: 0.9, x1: 1 },
  ])
  // Off the plot, empty or reversed.
  expect(bandSegments(LINES, 900, 0, 1000)).toEqual([])
  expect(bandSegments(LINES, 900, 4600, 5000)).toEqual([])
  expect(bandSegments(LINES, 900, 2000, 2000)).toEqual([])
  expect(bandSegments(LINES, 900, 2100, 2000)).toEqual([])
  expect(bandSegments(LINES, 0, 1000, 2000)).toEqual([])
})

it("places event ticks on the line holding the time", () => {
  expect(markAt(LINES, 900, 1000)).toEqual({ line: 0, x: 0 })
  expect(markAt(LINES, 900, 2125)).toEqual({ line: 1, x: 0.25 })
  // A line's end belongs to the next line.
  expect(markAt(LINES, 900, 1900)).toEqual({ line: 1, x: 0 })
  expect(markAt(LINES, 900, 4600)).toBeNull()
  expect(markAt(LINES, 900, 999)).toBeNull()
  expect(markAt(LINES, 900, null)).toBeNull()
  expect(markAt(LINES, 900, undefined)).toBeNull()
  expect(markAt(LINES, 900, Number.NaN)).toBeNull()
})

it("turns a click or drag into a window of the same span with t at 25%", () => {
  expect(WAVE_ANCHOR).toBe(0.25)
  expect(windowAt(2000, 120, 10_000)).toEqual({
    kind: "fixed",
    t0: 1970,
    t1: 2090,
  })
  // A drag keeps the span and follows the pointer.
  expect(windowAt(2600, 120, 10_000)).toEqual({
    kind: "fixed",
    t0: 2570,
    t1: 2690,
  })
  // Near now the window is shifted back so it does not end in the future.
  expect(windowAt(9990, 120, 10_000)).toEqual({
    kind: "fixed",
    t0: 9880,
    t1: 10_000,
  })
  // Without a clock it is not clamped.
  expect(windowAt(9990, 120, Number.NaN)).toEqual({
    kind: "fixed",
    t0: 9960,
    t1: 10_080,
  })
  expect(windowAt(2000, 120, 10_000, 0.5)).toEqual({
    kind: "fixed",
    t0: 1940,
    t1: 2060,
  })
  expect(windowAt(Number.NaN, 120, 10_000)).toBeNull()
  expect(windowAt(2000, 0, 10_000)).toBeNull()
})

it("scrolls a quarter span and follows now again on reaching it", () => {
  const span = heliSpanSeconds(12, 900)
  expect(span).toBe(43_200)
  // Back from following now.
  expect(scrollEnd(null, 100_000, span, -1)).toBe(89_200)
  // Further back, then forward again.
  expect(scrollEnd(89_200, 100_000, span, -1)).toBe(78_400)
  expect(scrollEnd(78_400, 100_000, span, 1)).toBe(89_200)
  // Forward onto or past now follows now.
  expect(scrollEnd(89_200, 100_000, span, 1)).toBeNull()
  expect(scrollEnd(95_000, 100_000, span, 1)).toBeNull()
  expect(scrollEnd(null, 100_000, span, 1)).toBeNull()
  // Back, then forward after the clock has moved on: follows now again.
  expect(scrollEnd(89_200, 100_500, span, 1)).toBeNull()
  // More than half a step short of now still stays fixed.
  expect(scrollEnd(78_400, 100_000 + 1_000, span, 1)).toBe(89_200)
  // Without a clock, "follows now" cannot move and a fixed end moves freely.
  expect(scrollEnd(null, Number.NaN, span, -1)).toBeNull()
  expect(scrollEnd(50_000, Number.NaN, span, 1)).toBe(60_800)
})

it("measures the shown span from the capped line count", () => {
  expect(heliSpanSeconds(2, 300)).toBe(7200)
  expect(heliSpanSeconds(48, 3600)).toBe(172_800)
  // 48 h of 5-minute lines is capped at 288 lines (24 h).
  expect(heliSpanSeconds(48, 300)).toBe(86_400)
  expect(heliSpanSeconds(12, 0)).toBe(0)
})

it("follows the first selected row, else the chosen channel, else the first row", () => {
  const rows = [{ nslc: "TW.KMNB..BHZ" }, { nslc: "TW.NACB..BHZ" }]
  const chosen = "IU.TATO.00.BHZ"
  expect(
    heliChannel({ nslc: chosen, follow: true }, ["TW.NACB..BHZ"], rows)
  ).toBe("TW.NACB..BHZ")
  expect(
    heliChannel({ nslc: chosen, follow: false }, ["TW.NACB..BHZ"], rows)
  ).toBe(chosen)
  expect(heliChannel({ nslc: chosen, follow: true }, [], rows)).toBe(chosen)
  expect(heliChannel({ nslc: null, follow: true }, [], rows)).toBe(
    "TW.KMNB..BHZ"
  )
  expect(heliChannel({ nslc: null, follow: false }, [], [])).toBeNull()
})

it("names a channel NET.STA LOC CHA", () => {
  expect(channelText("TW.NACB..BHZ")).toBe("TW.NACB BHZ")
  expect(channelText("IU.TATO.00.BHZ")).toBe("IU.TATO 00 BHZ")
  expect(channelText("broken")).toBe("broken")
})

it("places the minute labels through the collision filter, clear of the axis title", () => {
  const ticks = [0, 300, 600].map((t) => ({
    t,
    major: true,
    label: String(t / 60),
  }))
  const axis = minuteAxis(
    [...ticks, { t: 60, major: false, label: null }],
    900,
    600,
    {
      charPx: 6.5,
      reservePx: 20,
    }
  )
  expect(axis.lines.map((line) => [line.x, line.major])).toEqual([
    [0, true],
    [40, false],
    [200, true],
    [400, true],
  ])
  expect(axis.labels.map((label) => [label.text, label.left])).toEqual([
    ["0", 0],
    ["5", 200 - 6.5 / 2],
    ["10", 400 - 6.5],
  ])
  // A label that would reach the title is dropped, not squeezed.
  // 14.5 min sits at 580 px: ending there it still crosses 600 − 20 − gap.
  const tight = minuteAxis([{ t: 870, major: true, label: "14" }], 900, 600, {
    charPx: 6.5,
    reservePx: 20,
  })
  expect(tight.lines).toHaveLength(1)
  expect(580 - 13).toBeLessThan(600 - 20 - TICK_GAP_PX)
  expect(580).toBeGreaterThan(600 - 20 - TICK_GAP_PX)
  expect(tight.labels).toEqual([])
  expect(minuteAxis(ticks, 0, 600, { charPx: 6.5, reservePx: 0 })).toEqual({
    lines: [],
    labels: [],
  })
})

it("writes the helicorder's header: amplitude and clip with the unit, period, zone, filter", () => {
  const en = (key: string) => translate("en", key)
  expect(
    heliHeader(en, {
      kind: "wave",
      half: 1200,
      db: null,
      lineS: 900,
      offsetSeconds: 8 * 3600,
      filter: "Band-pass 1–10 Hz · O4 · 1-way",
    })
  ).toEqual([
    "Amplitude ±1.2k counts per line, clipped at ±3.6k",
    "15 min per line",
    "UTC+8",
    "Band-pass 1–10 Hz · O4 · 1-way",
  ])
  const zh = (key: string) => translate("zh-TW", key)
  expect(
    heliHeader(zh, {
      kind: "spectrogram",
      half: 1,
      db: { min: -120.4, max: -20 },
      lineS: 600,
      offsetSeconds: 0,
      filter: "",
    })
  ).toEqual(["dB re 1 count²/Hz -120–-20 dB", "每行 10 分鐘", "UTC"])
  // Before a frame: no amplitude yet.
  expect(
    heliHeader(en, {
      kind: "wave",
      half: null,
      db: null,
      lineS: 300,
      offsetSeconds: 0,
      filter: "No filter",
    })
  ).toEqual(["5 min per line", "UTC", "No filter"])
})
