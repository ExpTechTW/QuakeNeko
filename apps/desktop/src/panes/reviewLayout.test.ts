import { expect, it } from "vitest"

import {
  revealScrollTop,
  REVIEW_SECTIONS,
  sectionNumber,
} from "./reviewLayout.ts"

it("the four sections are numbered 1 摘要, 2 規模, 3 挑選, 4 定位", () => {
  expect(REVIEW_SECTIONS).toEqual(["summary", "magnitude", "picks", "locate"])
  expect(REVIEW_SECTIONS.map(sectionNumber)).toEqual([1, 2, 3, 4])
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
