import { expect, it } from "vitest"

import { BADGE_PATH, isMarkImage, originStar } from "./marks.ts"
import { HEALTH_BADGES, MARKS, ORIGIN_STAR } from "./style.ts"

it("draws the origin star in its square: five points, 1 px below centre", () => {
  const points = originStar()
  const size = MARKS.star.size
  expect(points).toHaveLength(10)
  // The first point is the top tip, the outer radius above the centre.
  expect(points[0]?.[0]).toBeCloseTo(size / 2, 6)
  expect(points[0]?.[1]).toBeCloseTo(size / 2 + 1 - (size / 2 - 2), 6)
  for (const [x, y] of points) {
    expect(x).toBeGreaterThanOrEqual(0)
    expect(x).toBeLessThanOrEqual(size)
    expect(y).toBeGreaterThanOrEqual(0)
    expect(y).toBeLessThanOrEqual(size)
  }
})

it("keeps the badges inside their square and knows its own images", () => {
  for (const path of Object.values(BADGE_PATH)) {
    for (const value of path.match(/\d+(?:\.\d+)?/g) ?? []) {
      expect(Number(value)).toBeLessThanOrEqual(MARKS.badge.size)
    }
  }
  expect(isMarkImage(ORIGIN_STAR)).toBe(true)
  expect(isMarkImage(HEALTH_BADGES.warn)).toBe(true)
  expect(isMarkImage(HEALTH_BADGES.danger)).toBe(true)
  expect(isMarkImage("other")).toBe(false)
})
