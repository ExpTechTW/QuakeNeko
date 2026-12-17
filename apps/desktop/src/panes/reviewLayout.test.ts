import { expect, it } from "vitest"

import { RIGHT_WIDTH } from "@/state/workspace.ts"
import {
  revealScrollTop,
  REVIEW_SECTIONS,
  reviewColumnCount,
  reviewColumns,
  reviewColumnWidth,
  reviewWidthLimits,
  sectionNumber,
  TWO_COLUMN_MIN_PX,
  TWO_COLUMN_MIN_WINDOW_PX,
} from "./reviewLayout.ts"

it("the four sections are numbered 1 摘要, 2 規模, 3 挑選, 4 定位", () => {
  expect(REVIEW_SECTIONS).toEqual(["summary", "magnitude", "picks", "locate"])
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

it("one column holds the sections in order; two put 1 + 2 beside 3 + 4", () => {
  expect(reviewColumns(1)).toEqual([
    ["summary", "magnitude", "picks", "locate"],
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

it("revealScrollTop keeps a section in view and scrolls to the top of one that is not", () => {
  const view = { scrollTop: 100, height: 400, scrollHeight: 1200 }
  // Wholly in view, at either edge too: no scroll.
  expect(revealScrollTop(view, { top: 150, height: 200 })).toBe(100)
  expect(revealScrollTop(view, { top: 100, height: 400 })).toBe(100)
  expect(revealScrollTop(view, { top: 99.7, height: 400.5 })).toBe(100)
  // Below the view, or cut by its bottom edge: its top at the view's top.
  expect(revealScrollTop(view, { top: 700, height: 100 })).toBe(700)
  expect(revealScrollTop(view, { top: 450, height: 100 })).toBe(450)
  // Above, or cut by the top edge.
  expect(revealScrollTop(view, { top: 20, height: 40 })).toBe(20)
  expect(revealScrollTop(view, { top: 60, height: 100 })).toBe(60)
  // Taller than the view: its top at the view's top.
  expect(revealScrollTop(view, { top: 300, height: 600 })).toBe(300)
  // As far as the content scrolls (1200 − 400), never below zero.
  expect(revealScrollTop(view, { top: 1000, height: 150 })).toBe(800)
  expect(
    revealScrollTop(
      { scrollTop: 0, height: 400, scrollHeight: 300 },
      { top: 250, height: 200 }
    )
  ).toBe(0)
  expect(revealScrollTop(view, { top: -10, height: 5 })).toBe(0)
})
