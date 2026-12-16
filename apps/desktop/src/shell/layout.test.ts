import { describe, expect, it } from "vitest"

import * as layout from "./layout.ts"
import {
  COMPACT_MIN_HEIGHT,
  COMPACT_MIN_WIDTH,
  isCompactViewport,
} from "./layout.ts"

describe("isCompactViewport", () => {
  it("stays full layout at or above the compact thresholds", () => {
    expect(isCompactViewport(COMPACT_MIN_WIDTH, COMPACT_MIN_HEIGHT)).toBe(false)
    expect(isCompactViewport(1280, 800)).toBe(false)
  })

  it("switches to clean waveform mode when width or height is too small", () => {
    expect(isCompactViewport(COMPACT_MIN_WIDTH - 1, 800)).toBe(true)
    expect(isCompactViewport(1280, COMPACT_MIN_HEIGHT - 1)).toBe(true)
    expect(isCompactViewport(520, 360)).toBe(true)
  })

  it("ignores unmeasured zero viewports", () => {
    expect(isCompactViewport(0, 0)).toBe(false)
    expect(isCompactViewport(0, 800)).toBe(false)
  })
})

// Nothing reorganises itself (docs/DESIGN.md, principle 5): the monitor's
// layout patch is gone, and starting or stopping the monitor moves no panel
// (e2e/monitor.spec.ts checks the panels).
describe("the shell layout", () => {
  it("holds no automatic layout patch", () => {
    expect(layout).not.toHaveProperty("monitorLayoutPatch")
  })
})
