import { describe, expect, it } from "vitest"

import { keptTickLabels } from "@/wave/interact.ts"
import {
  clockChars,
  clockLabel,
  dateLabel,
  formatLogTick,
  formatTick,
  linearTicks,
  logTicks,
  maxTicksFor,
  MONO_CHAR_EM,
  placeHorizontal,
  placeVertical,
  placeVerticalRanked,
  powerOfTen,
  stepDecimals,
  TICK_GAP_PX,
  TIME_STEPS_S,
  timeStep,
  timeTicks,
} from "./chartAxis.ts"

const TAIPEI = 8 * 3600
/** 2026-12-19 12:00:00 in Taipei (04:00:00 UTC). */
const NOON = Date.UTC(2026, 11, 19, 4, 0, 0) / 1000
/** 2026-12-20 00:00:00 in Taipei. */
const MIDNIGHT = Date.UTC(2026, 11, 19, 16, 0, 0) / 1000
const CHAR = 10 * MONO_CHAR_EM

describe("linear ticks", () => {
  it("fits 2 to 7 ticks to the axis length", () => {
    expect(maxTicksFor(1000, 10)).toBe(7)
    expect(maxTicksFor(100, 25)).toBe(5)
    expect(maxTicksFor(30, 25)).toBe(2)
    expect(maxTicksFor(0, 25)).toBe(2)
    expect(maxTicksFor(100, 0)).toBe(2)
  })

  it("steps by 1, 2 or 5 × 10ⁿ with one decimal count per axis", () => {
    expect(linearTicks(0, 10)).toEqual({
      step: 2,
      ticks: [0, 2, 4, 6, 8, 10].map((v) => ({ value: v, label: String(v) })),
    })
    const small = linearTicks(0, 0.0123)
    expect(small.step).toBe(0.002)
    expect(small.ticks.map((t) => t.label)).toEqual([
      "0.000",
      "0.002",
      "0.004",
      "0.006",
      "0.008",
      "0.010",
      "0.012",
    ])
    // Clean values: 3 × 0.1 is 0.3.
    expect(linearTicks(0, 0.6, 7).ticks.map((t) => t.value)).toEqual([
      0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6,
    ])
    expect(linearTicks(1.6, 7.8).ticks.map((t) => t.label)).toEqual([
      "2",
      "3",
      "4",
      "5",
      "6",
      "7",
    ])
    expect(linearTicks(0, 250, 6).ticks.map((t) => t.label)).toEqual([
      "0",
      "50",
      "100",
      "150",
      "200",
      "250",
    ])
  })

  it("labels a symmetric strip with a true minus and no −0", () => {
    expect(linearTicks(-12, 12, 3).ticks).toEqual([
      { value: -10, label: "\u221210" },
      { value: 0, label: "0" },
      { value: 10, label: "10" },
    ])
    expect(linearTicks(-0.25, 0.25, 3).ticks.map((t) => t.label)).toEqual([
      "\u22120.2",
      "0.0",
      "0.2",
    ])
    expect(formatTick(-0.0001, 1)).toBe("0.0")
    expect(formatTick(-2.5, 1)).toBe("\u22122.5")
    expect(formatTick(3, 0)).toBe("3")
  })

  it("keeps a whole-number axis whole with a minimum step", () => {
    expect(linearTicks(0, 4, 7, 1).ticks.map((t) => t.value)).toEqual([
      0, 1, 2, 3, 4,
    ])
    expect(linearTicks(0, 7, 4, 1).ticks.map((t) => t.value)).toEqual([
      0, 2, 4, 6,
    ])
  })

  it("reads the decimals off the step", () => {
    expect([1, 2, 5, 20, 0.5, 0.2, 0.05, 0.001].map(stepDecimals)).toEqual([
      0, 0, 0, 0, 1, 1, 2, 3,
    ])
    expect(stepDecimals(0)).toBe(0)
  })

  it("never gives more ticks than asked, and never fewer than two in room", () => {
    for (const span of [0.00037, 0.0123, 0.7, 3, 13, 99, 1234, 98765]) {
      for (const lo of [0, -span / 2, span * 3]) {
        for (const max of [3, 5, 7]) {
          const { step, ticks } = linearTicks(lo, lo + span, max)
          expect(ticks.length, `${lo} ${span} ${max}`).toBeLessThanOrEqual(max)
          expect(ticks.length, `${lo} ${span} ${max}`).toBeGreaterThanOrEqual(
            max >= 5 ? 2 : 1
          )
          const mantissa = Number(
            (step / 10 ** Math.floor(Math.log10(step) + 1e-9)).toPrecision(3)
          )
          expect([1, 2, 5]).toContain(mantissa)
          for (const tick of ticks) {
            expect(tick.value).toBeGreaterThanOrEqual(lo - 1e-9)
            expect(tick.value).toBeLessThanOrEqual(lo + span + 1e-9)
            expect(
              Math.abs(tick.value / step - Math.round(tick.value / step))
            ).toBeLessThan(1e-6)
          }
          // One decimal count for the whole axis.
          const decimals = new Set(
            ticks.map((t) => (t.label.split(".")[1] ?? "").length)
          )
          expect(decimals.size).toBe(1)
        }
      }
    }
  })

  it("gives nothing for an empty or broken range", () => {
    expect(linearTicks(5, 5).ticks).toEqual([])
    expect(linearTicks(5, 1).ticks).toEqual([])
    expect(linearTicks(Number.NaN, 1).ticks).toEqual([])
  })
})

describe("log ticks", () => {
  it("writes 0.01 to 1000 out and powers of ten outside", () => {
    expect(
      [0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1, 2, 5, 10, 20, 50, 100, 1000].map(
        formatLogTick
      )
    ).toEqual([
      "0.01",
      "0.02",
      "0.05",
      "0.1",
      "0.2",
      "0.5",
      "1",
      "2",
      "5",
      "10",
      "20",
      "50",
      "100",
      "1000",
    ])
    expect(formatLogTick(0.001)).toBe("10\u207b\u00b3")
    expect(formatLogTick(1e-4)).toBe("10\u207b\u2074")
    expect(formatLogTick(2e-4)).toBe("2\u00d710\u207b\u2074")
    expect(formatLogTick(5000)).toBe("5\u00d710\u00b3")
    expect(formatLogTick(1e6)).toBe("10\u2076")
    expect(formatLogTick(0)).toBe("\u2014")
    expect(powerOfTen(-12)).toBe("10\u207b\u00b9\u00b2")
  })

  it("never mixes 1e-3 notation with decimals", () => {
    for (let e = -9; e <= 9; e += 1) {
      for (const m of [1, 2, 5]) {
        expect(formatLogTick(m * 10 ** e)).not.toMatch(/e[+-]?\d/)
      }
    }
  })

  it("adds 2 and 5 when a decade has room for them", () => {
    const wide = logTicks(0.1, 40, 400, 30)
    expect(wide.major.map((t) => t.label)).toEqual([
      "0.1",
      "0.2",
      "0.5",
      "1",
      "2",
      "5",
      "10",
      "20",
    ])
    expect(wide.minor).toEqual([
      0.3, 0.4, 0.6, 0.7, 0.8, 0.9, 3, 4, 6, 7, 8, 9, 30, 40,
    ])
    const narrow = logTicks(0.1, 40, 100, 30)
    expect(narrow.major.map((t) => t.value)).toEqual([0.1, 1, 10])
    expect(narrow.minor).toContain(0.2)
    expect(narrow.minor).toContain(40)
  })

  it("labels a many-decade amplitude axis by decade, out of range in powers", () => {
    const ticks = logTicks(1e-5, 10, 140, 14)
    expect(ticks.major.map((t) => t.label)).toEqual([
      "10\u207b\u2075",
      "10\u207b\u2074",
      "10\u207b\u00b3",
      "0.01",
      "0.1",
      "1",
      "10",
    ])
  })

  it("falls back to 2 and 5, then every multiple, under a decade", () => {
    expect(logTicks(1.6, 7.8, 40, 30).major.map((t) => t.value)).toEqual([2, 5])
    expect(logTicks(2.1, 4.5, 300, 30).major.map((t) => t.value)).toEqual([
      3, 4,
    ])
    expect(logTicks(2.1, 2.9, 300, 30).major).toEqual([])
  })

  it("keeps minor ticks apart from the labelled ones", () => {
    const ticks = logTicks(0.05, 20, 300, 24)
    const major = new Set(ticks.major.map((t) => t.value))
    expect(ticks.minor.some((v) => major.has(v))).toBe(false)
    const values = ticks.major.map((t) => t.value)
    expect([...values].sort((a, b) => a - b)).toEqual(values)
    expect(logTicks(0, 10, 100, 10)).toEqual({ major: [], minor: [] })
  })
})

describe("time ticks", () => {
  it("lists round steps from 0.1 s to 12 h, each dividing a day", () => {
    expect(TIME_STEPS_S).toEqual([
      0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600,
      7200, 10800, 21600, 43200,
    ])
    for (const step of TIME_STEPS_S) {
      const perDay = 86_400 / step
      expect(Math.abs(perDay - Math.round(perDay))).toBeLessThan(1e-9)
    }
    expect(clockChars(0.5)).toBe(10)
    expect(clockChars(1)).toBe(8)
  })

  it("labels HH:MM:SS in the zone, a decimal only below 1 s", () => {
    expect(clockLabel(NOON, TAIPEI, 1)).toBe("12:00:00")
    expect(clockLabel(NOON, 0, 10)).toBe("04:00:00")
    expect(clockLabel(NOON + 0.2, TAIPEI, 0.2)).toBe("12:00:00.2")
    expect(clockLabel(NOON + 0.2, TAIPEI, 1)).toBe("12:00:00")
    expect(clockLabel(MIDNIGHT - 0.04, TAIPEI, 0.1)).toBe("00:00:00.0")
    expect(dateLabel(NOON, TAIPEI)).toBe("2026-12-19")
    expect(dateLabel(MIDNIGHT, TAIPEI)).toBe("2026-12-20")
    expect(dateLabel(MIDNIGHT, 0)).toBe("2026-12-19")
  })

  it("picks the smallest round step whose labels fit", () => {
    // 60 s over 600 px: 10 px/s, a label needs 8 × 6.5 + 8 = 60 px.
    expect(timeStep(60, 600, CHAR)).toBe(10)
    // 2 s over 600 px: 300 px/s, a fractional label needs 73 px.
    expect(timeStep(2, 600, CHAR)).toBe(0.5)
    expect(timeStep(86_400, 800, CHAR)).toBe(7200)
    expect(timeStep(10 * 86_400, 100, CHAR)).toBe(43200)
    expect(timeStep(0, 100, CHAR)).toBe(43200)
  })

  it("puts the date on the first tick only and the zone at the end", () => {
    const axis = timeTicks(NOON + 3, NOON + 63, {
      lengthPx: 600,
      offsetSeconds: TAIPEI,
      charPx: CHAR,
    })
    expect(axis.step).toBe(10)
    expect(axis.zone).toBe("UTC+8")
    expect(axis.ticks.map((t) => t.label)).toEqual([
      "12:00:10",
      "12:00:20",
      "12:00:30",
      "12:00:40",
      "12:00:50",
      "12:01:00",
    ])
    expect(axis.ticks.map((t) => t.date)).toEqual([
      "2026-12-19",
      null,
      null,
      null,
      null,
      null,
    ])
    expect(axis.ticks[0]?.label).toBe("12:00:10")
    expect(axis.ticks[0]?.date).toBe("2026-12-19")
    expect(axis.ticks[1]?.label).toBe("12:00:20")
    expect(axis.ticks[1]?.date).toBeNull()
    expect(axis.ticks[0]?.epoch).toBe(NOON + 10)
  })

  it("follows the app's zone: UTC shifts every label, not the ticks", () => {
    const opts = { lengthPx: 600, charPx: CHAR }
    const utc = timeTicks(NOON + 3, NOON + 63, { ...opts, offsetSeconds: 0 })
    const taipei = timeTicks(NOON + 3, NOON + 63, {
      ...opts,
      offsetSeconds: TAIPEI,
    })
    expect(utc.zone).toBe("UTC")
    expect(utc.ticks.map((t) => t.epoch)).toEqual(
      taipei.ticks.map((t) => t.epoch)
    )
    expect(utc.ticks[0]?.date).toBe("2026-12-19")
    expect(utc.ticks[0]?.label).toBe("04:00:10")
  })

  it("dates the tick where the axis crosses midnight", () => {
    const axis = timeTicks(MIDNIGHT - 30, MIDNIGHT + 40, {
      lengthPx: 700,
      offsetSeconds: TAIPEI,
      charPx: CHAR,
    })
    expect(axis.step).toBe(10)
    const dated = axis.ticks.filter((t) => t.date !== null)
    expect(dated.map((t) => [t.label, t.date])).toEqual([
      ["23:59:30", "2026-12-19"],
      ["00:00:00", "2026-12-20"],
    ])
    // In UTC the same span is mid-afternoon: one date.
    const utc = timeTicks(MIDNIGHT - 30, MIDNIGHT + 40, {
      lengthPx: 700,
      offsetSeconds: 0,
      charPx: CHAR,
    })
    expect(utc.ticks.filter((t) => t.date !== null)).toHaveLength(1)
  })

  it("gives fractional labels on a sub-second step", () => {
    const axis = timeTicks(NOON, NOON + 2, {
      lengthPx: 600,
      offsetSeconds: TAIPEI,
      charPx: CHAR,
    })
    expect(axis.step).toBe(0.5)
    expect(axis.ticks.map((t) => t.label)).toEqual([
      "12:00:00.0",
      "12:00:00.5",
      "12:00:01.0",
      "12:00:01.5",
      "12:00:02.0",
    ])
  })

  it("gives no ticks for an empty span", () => {
    expect(
      timeTicks(NOON, NOON, { lengthPx: 600, offsetSeconds: 0, charPx: CHAR })
        .ticks
    ).toEqual([])
  })
})

describe("label placement through the one collision filter", () => {
  it("drops a horizontal label that lands on the one kept before it", () => {
    const items = [0, 40, 80, 120, 160].map((x) => ({ x, text: "12:00:00" }))
    const kept = placeHorizontal(items, {
      left: 0,
      right: 400,
      charPx: CHAR,
    })
    // 52 px labels with an 8 px gap: the first starts at its tick.
    expect(kept.map((k) => k.x)).toEqual([0, 120])
    expect(kept[0]?.left).toBe(0)
    expect(kept[1]?.left).toBe(120 - 26)
    // The same verdicts as keptTickLabels on the placed edges.
    expect(
      keptTickLabels(
        [0, 14, 54, 94, 134].map((x) => ({ x, text: "12:00:00" })),
        CHAR,
        TICK_GAP_PX
      )
    ).toEqual([true, false, false, true, false])
  })

  it("ends a label at its tick on the right edge, drops one that cannot fit", () => {
    const kept = placeHorizontal(
      [
        { x: 10, text: "1" },
        { x: 200, text: "1000" },
      ],
      { left: 0, right: 200, charPx: 6 }
    )
    expect(kept.map((k) => [k.x, k.left])).toEqual([
      [10, 7],
      [200, 176],
    ])
    expect(
      placeHorizontal([{ x: 50, text: "a very long label" }], {
        left: 0,
        right: 60,
        charPx: 6,
      })
    ).toEqual([])
    expect(
      placeHorizontal([{ x: 50, text: "" }], { left: 0, right: 600, charPx: 6 })
    ).toEqual([])
  })

  it("keeps clear of a reserved right end (the zone label)", () => {
    const zoneLeft = 300 - 5 * CHAR - TICK_GAP_PX
    const kept = placeHorizontal(
      [
        { x: 100, text: "12:00:10" },
        { x: 290, text: "12:00:20" },
      ],
      { left: 0, right: zoneLeft, charPx: CHAR }
    )
    expect(kept.map((k) => k.text)).toEqual(["12:00:10"])
  })

  it("stacks vertical labels top down, inside the plot", () => {
    const kept = placeVertical(
      [100, 75, 50, 25, 0].map((y) => ({ y, text: String(y) })),
      { top: 0, bottom: 100, heightPx: 12 }
    )
    expect(kept.map((k) => k.text)).toEqual(["0", "25", "50", "75", "100"])
    expect(kept[0]?.center).toBe(6)
    expect(kept[4]?.center).toBe(94)
    const crowded = placeVertical(
      [0, 5, 10, 30].map((y) => ({ y, text: String(y) })),
      { top: 0, bottom: 100, heightPx: 12 }
    )
    expect(crowded.map((k) => k.text)).toEqual(["0", "30"])
    expect(
      placeVertical([{ y: -20, text: "x" }], {
        top: 0,
        bottom: 100,
        heightPx: 12,
      })
    ).toEqual([])
  })

  it("keeps the labels that matter first on a crowded vertical axis", () => {
    const opts = { top: 0, bottom: 100, heightPx: 12 }
    const items = [0, 5, 10, 30].map((y) => ({ y, text: String(y) }))
    // Top down, "0" wins; ranked, the label asked for first wins instead.
    expect(placeVertical(items, opts).map((k) => k.text)).toEqual(["0", "30"])
    const ranked = placeVerticalRanked(
      [items[2], items[3], items[0], items[1]].flatMap((i) => (i ? [i] : [])),
      opts
    )
    expect(ranked.map((k) => k.text)).toEqual(["10", "30"])
    // Whatever is kept passes the plain filter unchanged.
    const again = placeVertical(
      ranked.map((k) => ({ y: k.y, text: k.text })),
      opts
    )
    expect(again).toEqual(ranked)
    expect(placeVerticalRanked([], opts)).toEqual([])
  })
})
