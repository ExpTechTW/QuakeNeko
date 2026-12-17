import type { EventSection } from "@/state/workspace.ts"

/**
 * The review inspector (docs/UI_REDESIGN.md 3.2): the manual window's right
 * column, four numbered sections in this order, one under another in one
 * scrolling column at every window width, no sub-tabs.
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
