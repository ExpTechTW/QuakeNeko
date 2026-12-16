import { expect, it } from "vitest"

import {
  fitToolbar,
  TOOLBAR_PRIORITY,
  type ToolbarGroupId,
} from "./toolbarFit.ts"

/** Widths like the review desk's in English at 1x (time and `⋯`: 213). */
const MANUAL: Partial<Record<ToolbarGroupId, number>> = {
  live: 77,
  picks: 152,
  filter: 88,
  view: 144,
  pickDisplay: 72,
  sort: 65,
  rowHeight: 110,
  channels: 115,
  legend: 140,
}

const LIVE: Partial<Record<ToolbarGroupId, number>> = {
  live: 58,
  filter: 88,
  view: 144,
  pickDisplay: 72,
  sort: 65,
  rowHeight: 110,
  channels: 115,
}

it("keeps the priority order fixed, most essential first", () => {
  expect(TOOLBAR_PRIORITY).toEqual([
    "live",
    "picks",
    "filter",
    "view",
    "spectro",
    "pickDisplay",
    "sort",
    "rowHeight",
    "channels",
    "legend",
  ])
})

it("shows every group when the line is wide enough", () => {
  const all = fitToolbar({ available: 2000, fixed: 221, widths: LIVE })
  expect(all.shown).toEqual([
    "live",
    "filter",
    "view",
    "pickDisplay",
    "sort",
    "rowHeight",
    "channels",
  ])
  expect(all.moved).toEqual([])
})

it("moves groups into the overflow from the least essential end", () => {
  // 602 px of line: 389 after time and ⋯.
  const manual = fitToolbar({ available: 602, fixed: 213, widths: MANUAL })
  expect(manual.shown).toEqual(["live", "picks", "filter"])
  expect(manual.moved).toEqual([
    "view",
    "pickDisplay",
    "sort",
    "rowHeight",
    "channels",
    "legend",
  ])
  const live = fitToolbar({ available: 602, fixed: 221, widths: LIVE })
  expect(live.shown).toEqual(["live", "filter", "view", "pickDisplay"])
  expect(live.moved).toEqual(["sort", "rowHeight", "channels"])
})

it("never lets a smaller, less essential group jump ahead of one that did not fit", () => {
  // view (144) does not fit in the 100 px left; sort (20) would, but stays
  // in the overflow behind it.
  const fit = fitToolbar({
    available: 400,
    fixed: 100,
    widths: { live: 100, filter: 100, view: 144, sort: 20 },
  })
  expect(fit.shown).toEqual(["live", "filter"])
  expect(fit.moved).toEqual(["view", "sort"])
})

it("moves everything but time and the overflow when only those fit", () => {
  const narrow = fitToolbar({ available: 222, fixed: 219, widths: MANUAL })
  expect(narrow.shown).toEqual([])
  expect(narrow.moved).toEqual([
    "live",
    "picks",
    "filter",
    "view",
    "pickDisplay",
    "sort",
    "rowHeight",
    "channels",
    "legend",
  ])
  // Even narrower than the fixed part: nothing else is offered on the line.
  expect(
    fitToolbar({ available: 100, fixed: 219, widths: { live: 1 } }).moved
  ).toEqual(["live"])
})

it("fits a group exactly as wide as the room left, despite sub-pixel sums", () => {
  const exact = fitToolbar({
    available: 300.3,
    fixed: 100.1,
    widths: { live: 100.1, filter: 100.1 },
  })
  expect(exact.shown).toEqual(["live", "filter"])
  const over = fitToolbar({
    available: 300,
    fixed: 100,
    widths: { live: 100, filter: 100.5 },
  })
  expect(over.moved).toEqual(["filter"])
})

it("skips groups the window does not offer, whatever their priority", () => {
  const live = fitToolbar({
    available: 500,
    fixed: 200,
    widths: { live: 50, filter: 100, view: 140 },
  })
  expect(live.shown).toEqual(["live", "filter", "view"])
  expect(live.shown).not.toContain("picks")
  expect(live.moved).toEqual([])
})

it("shows the status label only in the room the controls leave", () => {
  const roomy = fitToolbar({
    available: 600,
    fixed: 200,
    widths: { live: 100, picks: 150 },
    status: 90,
  })
  expect(roomy.status).toBe(true)
  const tight = fitToolbar({
    available: 500,
    fixed: 200,
    widths: { live: 100, picks: 150 },
    status: 90,
  })
  // The controls stay; only the status is left out.
  expect(tight.shown).toEqual(["live", "picks"])
  expect(tight.status).toBe(false)
  // After a group moved, the status may still use the room left.
  const after = fitToolbar({
    available: 500,
    fixed: 200,
    widths: { live: 100, picks: 150, filter: 200 },
    status: 40,
  })
  expect(after.moved).toEqual(["filter"])
  expect(after.status).toBe(true)
  expect(fitToolbar({ available: 900, fixed: 0, widths: {} }).status).toBe(
    false
  )
})
