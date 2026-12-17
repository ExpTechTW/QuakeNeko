import { useEffect, useState } from "react"

import {
  clampSideWidth,
  RIGHT_WIDTH,
  type EventSection,
  type SideWidthLimits,
} from "@/state/workspace.ts"

/**
 * The review inspector (docs/UI_REDESIGN.md 3.2): the manual window's right
 * column, four numbered sections in this order, no sub-tabs.
 */
export const REVIEW_SECTIONS = [
  "summary",
  "magnitude",
  "picks",
  "locate",
] as const satisfies readonly EventSection[]

export type ReviewSection = (typeof REVIEW_SECTIONS)[number]

/** A section's number in its header: 1 摘要, 2 規模, 3 挑選, 4 定位. */
export function sectionNumber(section: ReviewSection): number {
  return REVIEW_SECTIONS.indexOf(section) + 1
}

/** From this window width (CSS px) on, the inspector has two columns. */
export const TWO_COLUMN_MIN_WINDOW_PX = 1680

/**
 * The column's narrowest width with two columns: the picks table beside the
 * summary's three tiles.
 */
export const TWO_COLUMN_MIN_PX = 600

export type ReviewColumnCount = 1 | 2

/** Two columns at `TWO_COLUMN_MIN_WINDOW_PX` and wider, else one. */
export function reviewColumnCount(windowWidth: number): ReviewColumnCount {
  return windowWidth >= TWO_COLUMN_MIN_WINDOW_PX ? 2 : 1
}

/**
 * The sections of each column, top to bottom: one column holds all four in
 * order; two put 1 摘要 + 2 規模 beside 3 挑選 + 4 定位.
 */
export function reviewColumns(count: ReviewColumnCount): ReviewSection[][] {
  return count === 2
    ? [
        ["summary", "magnitude"],
        ["picks", "locate"],
      ]
    : [[...REVIEW_SECTIONS]]
}

/**
 * The column's drag limits: with two columns it cannot be narrower than
 * `TWO_COLUMN_MIN_PX`.
 */
export function reviewWidthLimits(count: ReviewColumnCount): SideWidthLimits {
  return count === 2
    ? { ...RIGHT_WIDTH, minPx: Math.min(TWO_COLUMN_MIN_PX, RIGHT_WIDTH.maxPx) }
    : RIGHT_WIDTH
}

/**
 * The width the column is drawn at: the stored `rightWidthPx`, widened to
 * the two-column minimum while there are two columns. The stored width is
 * left as the user set it.
 */
export function reviewColumnWidth(
  count: ReviewColumnCount,
  widthPx: number
): number {
  return clampSideWidth(widthPx, reviewWidthLimits(count))
}

/** The inspector's scrolling area: offset, visible height, content height (CSS px). */
export interface ScrollView {
  scrollTop: number
  height: number
  scrollHeight: number
}

/**
 * The scroll offset that brings a section (`top` within the scrolled
 * content, and `height`) into the inspector's view: the same offset when
 * the section is wholly in view already; otherwise the section's top at
 * the top of the view, as far as the content scrolls.
 */
export function revealScrollTop(
  view: ScrollView,
  section: { top: number; height: number }
): number {
  // Box edges are fractional; half a pixel is still in view.
  const slack = 0.5
  const inView =
    section.top >= view.scrollTop - slack &&
    section.top + section.height <= view.scrollTop + view.height + slack
  if (inView) {
    return view.scrollTop
  }
  const max = Math.max(0, view.scrollHeight - view.height)
  return Math.min(max, Math.max(0, section.top))
}

function readCount(): ReviewColumnCount {
  return typeof window === "undefined"
    ? 1
    : reviewColumnCount(window.innerWidth)
}

/** `reviewColumnCount` of the window, following its resizes. */
export function useReviewColumnCount(): ReviewColumnCount {
  const [count, setCount] = useState(readCount)
  useEffect(() => {
    const update = () => setCount(readCount())
    update()
    window.addEventListener("resize", update)
    return () => window.removeEventListener("resize", update)
  }, [])
  return count
}
