import { describe, expect, it } from "vitest"

import {
  COMPACT_MIN_HEIGHT,
  COMPACT_MIN_WIDTH,
  isCompactViewport,
  monitorLayoutPatch,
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

describe("monitorLayoutPatch", () => {
  it("expands 定位 and selects 地圖 when auto-monitor turns on", () => {
    expect(monitorLayoutPatch(true)).toEqual({
      left: { tab: "map", collapsed: false },
      eventPanel: { tab: "locate", collapsed: false },
    })
  })

  it("collapses 定位 and selects 頻道 when auto-monitor turns off", () => {
    expect(monitorLayoutPatch(false)).toEqual({
      left: { tab: "channels", collapsed: false },
      eventPanel: { collapsed: true },
    })
  })
})
