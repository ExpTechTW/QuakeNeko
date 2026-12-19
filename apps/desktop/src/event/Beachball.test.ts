import { createElement } from "react"
import { renderToStaticMarkup } from "react-dom/server"
import { expect, it } from "vitest"

import { axisOnDisk, Beachball, principalAxes } from "./Beachball.tsx"

// Moment tensors `[nn, ee, dd, ne, nd, ed]` in north-east-down.

it("finds the P and T axes of a vertical strike-slip fault", () => {
  // Right-lateral on a N–S plane (or left-lateral on E–W): Mne only.
  const axes = principalAxes([0, 0, 0, 1, 0, 0])
  expect(axes).not.toBeNull()
  expect(axes?.t.trend).toBeCloseTo(45, 6)
  expect(axes?.t.plunge).toBeCloseTo(0, 6)
  expect(axes?.p.trend).toBeCloseTo(135, 6)
  expect(axes?.p.plunge).toBeCloseTo(0, 6)
})

it("finds a vertical T and a horizontal E–W P axis for a N–S thrust", () => {
  const axes = principalAxes([0, -1, 1, 0, 0, 0])
  expect(axes?.t.plunge).toBeCloseTo(90, 6)
  expect(axes?.p.plunge).toBeCloseTo(0, 6)
  expect(axes?.p.trend).toBeCloseTo(90, 6)
  // T at the centre of the ball; P on its rim, east.
  const t = axisOnDisk(axes!.t)
  expect(t.x).toBeCloseTo(0, 6)
  expect(t.y).toBeCloseTo(0, 6)
  const p = axisOnDisk(axes!.p)
  expect(p.x).toBeCloseTo(1, 6)
  expect(p.y).toBeCloseTo(0, 6)
})

it("points every axis into the lower hemisphere, on the equal-area disk", () => {
  // Slip on a vertical N–S or a horizontal plane: T plunging 45° east, P
  // 45° west; in NED T = (0, 1, 1)/√2, P = (0, −1, 1)/√2.
  const s = Math.SQRT1_2
  const t: [number, number, number] = [0, s, s]
  const pAxis: [number, number, number] = [0, -s, s]
  const outer = (v: number[], w: number[], k: number) =>
    v.map((vi) => w.map((wj) => k * vi * wj))
  const m = [outer(t, t, 1), outer(pAxis, pAxis, -1)].reduce((acc, item) =>
    acc.map((row, i) => row.map((x, j) => x + item[i]![j]!))
  )
  const axes = principalAxes([
    m[0]![0]!,
    m[1]![1]!,
    m[2]![2]!,
    m[0]![1]!,
    m[0]![2]!,
    m[1]![2]!,
  ])
  expect(axes?.p.ned[2]).toBeGreaterThan(0)
  expect(axes?.p.plunge).toBeCloseTo(45, 6)
  expect(axes?.p.trend).toBeCloseTo(270, 6)
  expect(axes?.t.plunge).toBeCloseTo(45, 6)
  expect(axes?.t.trend).toBeCloseTo(90, 6)
  // Equal-area: radius √(1 − cos i) with cos i the downward component.
  const at = axisOnDisk(axes!.p)
  expect(Math.hypot(at.x, at.y)).toBeCloseTo(Math.sqrt(1 - s), 6)
  expect(at.x).toBeLessThan(0)
})

it("has no axes for a zero or broken tensor", () => {
  expect(principalAxes([0, 0, 0, 0, 0, 0])).toBeNull()
  expect(principalAxes([1, Number.NaN, 0, 0, 0, 0])).toBeNull()
  expect(principalAxes([1, 1, 1, 0, 0, 0])).toBeNull()
})

it("draws and labels the P and T axes beside the nodal planes", () => {
  const html = renderToStaticMarkup(
    createElement(Beachball, {
      mt: [0, 0, 0, 1, 0, 0],
      plane1: { strike: 0, dip: 90, rake: 180 },
      plane2: { strike: 90, dip: 90, rake: 0 },
      size: 72,
      label: "NP1 0/90/180",
    })
  )
  expect(html).toContain('data-cmt-axis-dot="P"')
  expect(html).toContain('data-cmt-axis-dot="T"')
  expect(html).toContain('data-cmt-axis="P"')
  expect(html).toContain('data-cmt-axis="T"')
  expect(html).toContain('data-trend="45"')
  expect(html).toContain('data-trend="135"')
  expect(html).toContain('aria-label="NP1 0/90/180"')
})
