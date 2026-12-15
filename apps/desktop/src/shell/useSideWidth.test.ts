import { expect, it } from "vitest"

import { dragWidth } from "./useSideWidth.ts"

const LEFT = { defaultPx: 320, minPx: 240, maxPx: 680, edge: "right" } as const
const RIGHT = { defaultPx: 340, minPx: 280, maxPx: 720, edge: "left" } as const

it("a handle on the right edge widens the column when dragged right", () => {
  expect(dragWidth(320, 120, LEFT)).toBe(440)
  expect(dragWidth(320, -50, LEFT)).toBe(270)
  expect(dragWidth(320, 0, LEFT)).toBe(320)
})

it("a handle on the left edge widens the column when dragged left", () => {
  expect(dragWidth(340, -100, RIGHT)).toBe(440)
  expect(dragWidth(340, 40, RIGHT)).toBe(300)
})

it("clamps the width to the limits", () => {
  expect(dragWidth(320, -400, LEFT)).toBe(240)
  expect(dragWidth(320, 1000, LEFT)).toBe(680)
  expect(dragWidth(340, 400, RIGHT)).toBe(280)
  expect(dragWidth(340, -1000, RIGHT)).toBe(720)
})
