import { expect, it } from "vitest"

import { RIGHT_WIDTH } from "@/state/workspace.ts"
import {
  REVIEW_SECTIONS,
  reviewColumnCount,
  reviewColumns,
  reviewColumnWidth,
  reviewWidthLimits,
  sectionNumber,
  TWO_COLUMN_MIN_PX,
  TWO_COLUMN_MIN_WINDOW_PX,
} from "./reviewLayout.ts"

it("the four sections are numbered 1 摘要, 2 挑選, 3 定位, 4 規模", () => {
  expect(REVIEW_SECTIONS).toEqual(["summary", "picks", "locate", "magnitude"])
  expect(REVIEW_SECTIONS.map(sectionNumber)).toEqual([1, 2, 3, 4])
})

it("two columns from 1680 px on, one below", () => {
  expect(TWO_COLUMN_MIN_WINDOW_PX).toBe(1680)
  expect(reviewColumnCount(1679)).toBe(1)
  expect(reviewColumnCount(1680)).toBe(2)
  expect(reviewColumnCount(1920)).toBe(2)
  expect(reviewColumnCount(1280)).toBe(1)
  expect(reviewColumnCount(0)).toBe(1)
})

it("one column holds the sections in order; two put 1 + 4 beside 2 + 3", () => {
  expect(reviewColumns(1)).toEqual([
    ["summary", "picks", "locate", "magnitude"],
  ])
  expect(reviewColumns(2)).toEqual([
    ["summary", "magnitude"],
    ["picks", "locate"],
  ])
  // Every section shows once, whatever the count.
  for (const count of [1, 2] as const) {
    expect(reviewColumns(count).flat().sort()).toEqual(
      [...REVIEW_SECTIONS].sort()
    )
  }
  // A fresh array each time: a caller may not change the order for others.
  const first = reviewColumns(1)
  first[0]?.reverse()
  expect(reviewColumns(1)[0]).toEqual([...REVIEW_SECTIONS])
})

it("two columns widen the column to their minimum and leave a wider one alone", () => {
  expect(TWO_COLUMN_MIN_PX).toBeLessThanOrEqual(RIGHT_WIDTH.maxPx)
  expect(reviewColumnWidth(1, RIGHT_WIDTH.defaultPx)).toBe(
    RIGHT_WIDTH.defaultPx
  )
  expect(reviewColumnWidth(2, RIGHT_WIDTH.defaultPx)).toBe(TWO_COLUMN_MIN_PX)
  expect(reviewColumnWidth(2, 650)).toBe(650)
  expect(reviewColumnWidth(2, RIGHT_WIDTH.maxPx + 50)).toBe(RIGHT_WIDTH.maxPx)
  expect(reviewColumnWidth(1, 650)).toBe(650)
  expect(reviewWidthLimits(1)).toEqual(RIGHT_WIDTH)
  expect(reviewWidthLimits(2)).toEqual({
    ...RIGHT_WIDTH,
    minPx: TWO_COLUMN_MIN_PX,
  })
})
