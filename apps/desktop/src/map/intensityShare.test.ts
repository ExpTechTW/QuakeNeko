import { expect, it } from "vitest"

import { MockEngine } from "@/engine/client.ts"
import {
  intensityShareFileName,
  intensityShareState,
} from "./intensityShare.ts"

it("shares once the shown reading measured a station", () => {
  expect(intensityShareState({ measured: 1 }, false, null)).toBe("ready")
  expect(intensityShareState({ measured: 12 }, false, null)).toBe("ready")
  // A newer reading running, or failing, leaves the shown one shareable.
  expect(intensityShareState({ measured: 3 }, true, null)).toBe("ready")
  expect(intensityShareState({ measured: 3 }, false, "window_too_long")).toBe(
    "ready"
  )
})

it("says it is still reading until a reading measured a station", () => {
  expect(intensityShareState(null, true, null)).toBe("reading")
  expect(intensityShareState({ measured: 0 }, true, null)).toBe("reading")
  // Before the first request: a fixed window settles first.
  expect(intensityShareState(null, false, null)).toBe("reading")
  // A retry running after a failure.
  expect(intensityShareState(null, true, "boom")).toBe("reading")
})

it("says no station was measured when the reading found none", () => {
  expect(intensityShareState({ measured: 0 }, false, null)).toBe("empty")
  expect(intensityShareState({ measured: 0 }, false, "boom")).toBe("empty")
  // The request failed before any reading answered.
  expect(intensityShareState(null, false, "window_too_long")).toBe("empty")
})

it("names the file by the window's end in the display time zone", () => {
  // 2026-12-22 01:02:03 UTC.
  const t1 = Date.UTC(2026, 11, 22, 1, 2, 3) / 1000
  expect(intensityShareFileName(t1, 0)).toBe(
    "quakeneko-intensity-20261222-010203.png"
  )
  // UTC+8 (Taipei) and UTC-5 cross midnight both ways.
  expect(intensityShareFileName(t1, 8 * 3600)).toBe(
    "quakeneko-intensity-20261222-090203.png"
  )
  expect(intensityShareFileName(t1, -5 * 3600)).toBe(
    "quakeneko-intensity-20261221-200203.png"
  )
})

it("rounds the stamp down to whole seconds", () => {
  const t1 = Date.UTC(2026, 0, 2, 3, 4, 5) / 1000 + 0.999
  expect(intensityShareFileName(t1, 0)).toBe(
    "quakeneko-intensity-20260102-030405.png"
  )
  // Before the epoch, down is earlier: 0.5 s before is 23:59:59.
  expect(intensityShareFileName(-0.5, 0)).toBe(
    "quakeneko-intensity-19691231-235959.png"
  )
  expect(intensityShareFileName(0, 8 * 3600)).toBe(
    "quakeneko-intensity-19700101-080000.png"
  )
})

it("falls back to a plain name when the window's end is not a time", () => {
  expect(intensityShareFileName(Number.NaN, 0)).toBe("quakeneko-intensity.png")
  expect(intensityShareFileName(Number.POSITIVE_INFINITY, 0)).toBe(
    "quakeneko-intensity.png"
  )
  expect(intensityShareFileName(1e20, 0)).toBe("quakeneko-intensity.png")
})

it("the mock engine records each intensity image with its scale and window", async () => {
  const engine = new MockEngine()
  const dark = await engine.renderIntensityPng("dark", 28800, "jma", 10, 70)
  const light = await engine.renderIntensityPng("light", 28800, "jma", 10, 70)
  expect(dark).not.toBe(light)
  expect(atob(dark).startsWith("\x89PNG\r\n\x1a\n")).toBe(true)
  expect(atob(light).startsWith("\x89PNG\r\n\x1a\n")).toBe(true)
  const saved = await engine.saveIntensityPng(
    "light",
    28800,
    "jma",
    10,
    70,
    "quakeneko-intensity-19700101-080110.png"
  )
  expect(saved).toBe("quakeneko-intensity-19700101-080110.png")
  expect(engine.intensityPngRequests).toEqual([
    {
      op: "render",
      theme: "dark",
      tzOffsetSecs: 28800,
      scale: "jma",
      t0: 10,
      t1: 70,
      defaultName: null,
    },
    {
      op: "render",
      theme: "light",
      tzOffsetSecs: 28800,
      scale: "jma",
      t0: 10,
      t1: 70,
      defaultName: null,
    },
    {
      op: "save",
      theme: "light",
      tzOffsetSecs: 28800,
      scale: "jma",
      t0: 10,
      t1: 70,
      defaultName: "quakeneko-intensity-19700101-080110.png",
    },
  ])
})
