import { expect, it } from "vitest"

import { arrivalScale, heightScale } from "@/lib/tsunamiScale.ts"
import { classLabel, legendTicks } from "./Legend.tsx"

const texts = (scale: Parameters<typeof legendTicks>[0]) =>
  legendTicks(scale).map((tick) => tick.text)

it("names every knot, and the last as open above", () => {
  expect(texts(heightScale("height", 3))).toEqual([
    "0.01",
    "0.05",
    "0.2",
    "1",
    "3",
    "5",
    "10",
    "≥20",
  ])
  expect(texts({ kind: "speed" }).at(-1)).toBe("≥10")
})

it("both arms of a signed scale have the same labels around zero", () => {
  const ticks = legendTicks(heightScale("signed", 3))
  const middle = ticks.findIndex((tick) => tick.text === "0")
  expect(ticks[middle]!.at).toBe(0.5)
  expect(middle * 2 + 1).toBe(ticks.length)
  ticks.slice(middle + 1).forEach((tick, i) => {
    const mirror = ticks[middle - 1 - i]!
    expect(mirror.text).toBe(`\u2212${tick.text}`)
    expect(mirror.at).toBeCloseTo(1 - tick.at, 12)
  })
})

it("no two labels touch on any scale", () => {
  const scales = [
    heightScale("height", 3),
    heightScale("height", 0.01),
    heightScale("signed", 3),
    heightScale("signed", 0.01),
    { kind: "speed" } as const,
    { kind: "depth" } as const,
    arrivalScale(600),
    arrivalScale(7200),
    arrivalScale(24 * 3600),
  ]
  for (const scale of scales) {
    const ticks = legendTicks(scale)
    expect(ticks.length).toBeGreaterThan(1)
    for (const [i, tick] of ticks.slice(1).entries()) {
      const before = ticks[i]!
      const room = (tick.at - before.at) * 256
      const need = ((tick.text.length + before.text.length) / 2) * 6.7
      expect([scale.kind, before.text, tick.text, room > need]).toEqual([
        scale.kind,
        before.text,
        tick.text,
        true,
      ])
    }
  }
})

it("the classes of the coast read as heights", () => {
  expect([0, 1, 2, 3, 4, 5].map(classLabel)).toEqual([
    "<0.2",
    "0.2–1",
    "1–3",
    "3–5",
    "5–10",
    ">10",
  ])
})
