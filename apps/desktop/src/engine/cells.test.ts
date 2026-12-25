import { expect, it } from "vitest"

import { SpectroCells } from "./cells.ts"
import type { SpectroGrid } from "./frame.ts"

/** Five columns of two bins from column 10. */
const GRID: SpectroGrid = {
  k0: 10,
  dt: 2,
  cols: 5,
  bins: 2,
  fMin: 0,
  fMax: 10,
  fNyq: 10,
  dbMin: 0,
  dbMax: 80,
  hasPayload: true,
  freqTicks: [],
}

const WHOLE = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]

function patch(patchK0: number, patchCols: number): SpectroGrid {
  return { ...GRID, patchK0, patchCols }
}

function filled(): SpectroCells {
  const cells = new SpectroCells()
  cells.receive(GRID, Float32Array.from(WHOLE))
  return cells
}

it("names the columns written since a version, with those between them", () => {
  const cells = filled()
  const whole = cells.version
  expect(cells.writtenSince(0)).toEqual([0, 5])
  const [first, end] = cells.writtenSince(whole)
  expect(end - first).toBe(0)

  cells.receive(patch(13, 1), Float32Array.from([60, 70]))
  const one = cells.version
  expect(cells.writtenSince(whole)).toEqual([3, 4])
  cells.receive(patch(11, 1), Float32Array.from([20, 30]))
  expect(cells.writtenSince(whole)).toEqual([1, 4])
  expect(cells.writtenSince(one)).toEqual([1, 2])
  expect(Array.from(cells.samples)).toEqual([0, 1, 20, 30, 4, 5, 60, 70, 8, 9])

  // Another whole grid: every column.
  cells.receive(GRID, Float32Array.from(WHOLE))
  expect(cells.writtenSince(cells.version - 1)).toEqual([0, 5])
})

it("a patch that does not fit writes nothing, and none is taken until a whole grid", () => {
  const good = patch(11, 1)
  const values = Float32Array.from([20, 30])
  const empty = new SpectroCells()
  empty.receive(good, values)
  expect([empty.version, empty.cols, empty.samples.length]).toEqual([0, 0, 0])

  const wrong: [SpectroGrid, number][] = [
    [{ ...good, k0: 11 }, 2],
    [{ ...good, dt: 1 }, 2],
    [{ ...good, cols: 6 }, 2],
    [{ ...good, bins: 1 }, 2],
    [patch(9, 1), 2],
    [patch(14, 2), 4],
    [patch(10.5, 1), 2],
    [patch(11, 0), 0],
    // Fewer samples than its columns need.
    [patch(11, 2), 2],
  ]
  for (const [grid, length] of wrong) {
    const cells = filled()
    const { version } = cells
    cells.receive(grid, new Float32Array(length))
    cells.receive(good, values)
    expect(cells.version).toBe(version)
    expect(Array.from(cells.samples)).toEqual(WHOLE)
    cells.receive(GRID, Float32Array.from(WHOLE))
    cells.receive(good, values)
    expect(cells.samples[2]).toBe(20)
  }

  // A whole grid with samples missing is no grid either.
  const short = filled()
  short.receive(GRID, new Float32Array(8))
  short.receive(good, values)
  expect(Array.from(short.samples)).toEqual(WHOLE)
})

it("keeps the band and colour scale of the last frame that had a grid", () => {
  const cells = filled()
  expect(cells.scale).toEqual({ yMin: 0, yMax: 1, dbMin: 0, dbMax: 80 })
  const withheld = { ...GRID, hasPayload: false }
  const none = new Float32Array(0)
  cells.receive({ ...withheld, fMin: 1, fMax: 5, dbMin: 10, dbMax: 60 }, none)
  const scale = { yMin: 0.1, yMax: 0.5, dbMin: 10, dbMax: 60 }
  expect(cells.scale).toEqual(scale)
  // No data in the window: the frame describes no grid.
  cells.receive({ ...withheld, cols: 0, bins: 0, fMax: 0, dbMax: 1 }, none)
  expect(cells.scale).toEqual(scale)
  // A range that is not a number leaves the last one.
  cells.receive({ ...withheld, dbMin: Number.NaN }, none)
  expect(cells.scale).toEqual({ yMin: 0, yMax: 1, dbMin: 10, dbMax: 60 })
})
