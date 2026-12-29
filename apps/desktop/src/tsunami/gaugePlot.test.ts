import { describe, expect, it } from "vitest"

import type { TsunamiGauge } from "@/engine/tsunami.ts"
import {
  afterTicks,
  gaugeOrder,
  heightRange,
  heightTicks,
  seriesPath,
} from "./gaugePlot.ts"

describe("the height axis", () => {
  it("holds zero and the whole range with some air", () => {
    const [lo, hi] = heightRange([0.2, 1.4, null, 0.6])
    expect(lo).toBeLessThan(0)
    expect(hi).toBeCloseTo(1.4 * 1.08, 10)
    expect(heightRange([-0.5, -0.1])[1]).toBeGreaterThan(0)
  })

  it("does not blow still water up to a wave", () => {
    const [lo, hi] = heightRange([0, 1e-5, -1e-5])
    expect(hi - lo).toBeCloseTo(0.02, 4)
    expect(heightRange([])).toEqual([-0.01, 0.01])
  })

  it("labels zero without decimals", () => {
    const ticks = heightTicks(-0.5, 0.6)
    expect(ticks.length).toBeLessThanOrEqual(4)
    expect(ticks.find((tick) => tick.value === 0)?.label).toBe("0")
  })
})

it("the hours have even steps that fit the width", () => {
  const labels = (duration: number, width: number) =>
    afterTicks(duration, width).map((tick) => tick.label)
  expect(labels(6 * 3600, 260)).toEqual([
    "0:00",
    "1:00",
    "2:00",
    "3:00",
    "4:00",
    "5:00",
    "6:00",
  ])
  expect(labels(6 * 3600, 130)).toEqual(["0:00", "2:00", "4:00", "6:00"])
  expect(labels(48 * 3600, 260).length).toBeLessThanOrEqual(7)
  expect(labels(48 * 3600, 260).length).toBeGreaterThan(2)
})

describe("the line", () => {
  const same = (v: number) => v

  it("keeps the peak of a pixel that holds many samples", () => {
    const eta = Array.from({ length: 1000 }, (_, i) => (i === 503 ? 9 : 0))
    const path = seriesPath(eta, 1, (s) => s / 100, same)
    expect(path).toContain(" 9.0")
    expect(path.split("L").length).toBeLessThan(40)
  })

  it("breaks where there is no value", () => {
    const path = seriesPath([1, 2, null, 3], 10, same, same)
    expect(path).toBe("M0.0 1.0L10.0 2.0M30.0 3.0")
    expect(seriesPath([], 10, same, same)).toBe("")
  })
})

it("the user's points come first, then the stations in order of arrival", () => {
  const gauge = (id: string, arrival_s: number | null) =>
    ({ id, name: id, arrival_s }) as TsunamiGauge
  const order = gaugeOrder([
    gauge("late", 900),
    gauge("never", null),
    gauge("", 5000),
    gauge("early", 60),
  ])
  expect(order.map((g) => g.id)).toEqual(["", "early", "late", "never"])
})
