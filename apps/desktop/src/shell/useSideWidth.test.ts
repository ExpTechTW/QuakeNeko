import { expect, it } from "vitest"

import { LEFT_WIDTH, RIGHT_WIDTH } from "@/state/workspace.ts"
import { dragWidth } from "./useSideWidth.ts"

const LEFT = { ...LEFT_WIDTH, edge: "right" } as const
const RIGHT = { ...RIGHT_WIDTH, edge: "left" } as const

it("the columns' limits are the workspace's, which the engine checks", () => {
  expect(LEFT_WIDTH).toEqual({ defaultPx: 320, minPx: 240, maxPx: 680 })
  expect(RIGHT_WIDTH).toEqual({ defaultPx: 340, minPx: 280, maxPx: 720 })
})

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

it("gives whole pixels, as the workspace stores them", () => {
  expect(dragWidth(320, 12.4, LEFT)).toBe(332)
  expect(dragWidth(320, 12.6, LEFT)).toBe(333)
  expect(dragWidth(340, -0.5, RIGHT)).toBe(341)
  expect(Number.isInteger(dragWidth(320, 99.99, LEFT))).toBe(true)
})
