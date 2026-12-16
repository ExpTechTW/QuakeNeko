import { afterEach, expect, it, vi } from "vitest"

import type { Station } from "@/engine/client.ts"
import type { Frame } from "@/engine/frame.ts"
import {
  CAPTION_KEY,
  edgesOf,
  heldEdges,
  rateText,
  selectMode,
  stationCoords,
  tipStyle,
} from "./stageGeometry.ts"

afterEach(() => {
  vi.restoreAllMocks()
})

function station(coords: { lat?: number; lon?: number }): Station {
  return {
    id: { net: "TW", sta: "NACB" },
    name: "NACB",
    channels: [],
    ...coords,
  }
}

function frameAt(now: number): Frame {
  return { now } as Frame
}

it("names a caption key for each coverage caption", () => {
  expect(CAPTION_KEY).toEqual({
    loading: "waves.archive_loading",
    empty: "waves.archive_empty",
    failed: "waves.failed",
  })
})

it("places a tip below right of the pointer, flipping near the far edges", () => {
  expect(tipStyle(100, 50, 1000, 500)).toEqual({ left: 112, top: 62 })
  expect(tipStyle(100, 50, 1000, 500, 8)).toEqual({ left: 108, top: 58 })
  // Within 200 px of the right edge it hangs left of the pointer.
  expect(tipStyle(800, 50, 1000, 500)).toEqual({ left: 812, top: 62 })
  expect(tipStyle(900, 50, 1000, 500)).toEqual({ right: 112, top: 62 })
  // Within 48 px of the bottom it sits above the pointer.
  expect(tipStyle(100, 452, 1000, 500)).toEqual({ left: 112, top: 464 })
  expect(tipStyle(100, 470, 1000, 500)).toEqual({ left: 112, bottom: 42 })
  // A flipped side never comes closer than 4 px to the edge.
  expect(tipStyle(1010, 510, 1000, 500)).toEqual({ right: 4, bottom: 4 })
  // Before the plot is measured nothing flips.
  expect(tipStyle(500, 500, 0, 0)).toEqual({ left: 512, top: 512 })
})

it("selects range with Shift, toggles with Cmd or Ctrl, else only", () => {
  const keys = { metaKey: false, ctrlKey: false, shiftKey: false }
  expect(selectMode(keys)).toBe("only")
  expect(selectMode({ ...keys, shiftKey: true })).toBe("range")
  expect(selectMode({ ...keys, metaKey: true })).toBe("toggle")
  expect(selectMode({ ...keys, ctrlKey: true })).toBe("toggle")
  expect(selectMode({ metaKey: true, ctrlKey: true, shiftKey: true })).toBe(
    "range"
  )
})

it("writes a whole rate as is, a fractional one with one decimal", () => {
  expect(rateText(100)).toBe("100")
  expect(rateText(1)).toBe("1")
  expect(rateText(12.5)).toBe("12.5")
  expect(rateText(33.333)).toBe("33.3")
  expect(rateText(19.96)).toBe("20.0")
  expect(rateText(0)).toBe("—")
  expect(rateText(-20)).toBe("—")
  expect(rateText(Number.NaN)).toBe("—")
  expect(rateText(Number.POSITIVE_INFINITY)).toBe("—")
})

it("takes a station's coordinates only when both are finite numbers", () => {
  expect(stationCoords(station({ lat: 23.5, lon: 121.25 }))).toEqual({
    lat: 23.5,
    lon: 121.25,
  })
  expect(stationCoords(station({ lat: 0, lon: 0 }))).toEqual({
    lat: 0,
    lon: 0,
  })
  expect(stationCoords(undefined)).toBeNull()
  expect(stationCoords(station({}))).toBeNull()
  expect(stationCoords(station({ lat: 23.5 }))).toBeNull()
  expect(stationCoords(station({ lon: 121.25 }))).toBeNull()
  expect(stationCoords(station({ lat: Number.NaN, lon: 121 }))).toBeNull()
  expect(
    stationCoords(station({ lat: 23, lon: Number.POSITIVE_INFINITY }))
  ).toBeNull()
})

it("draws a fixed window as it is, at least a millisecond wide", () => {
  const fixed = { kind: "fixed", t0: 100, t1: 160 } as const
  expect(edgesOf(fixed, null, 0, 0)).toEqual({ left: 100, span: 60 })
  expect(edgesOf(fixed, frameAt(9_999), 1, 5_000)).toEqual({
    left: 100,
    span: 60,
  })
  expect(edgesOf({ kind: "fixed", t0: 100, t1: 100 }, null, 0, 0)).toEqual({
    left: 100,
    span: 1e-3,
  })
  expect(edgesOf({ kind: "fixed", t0: 100, t1: 90 }, null, 0, 0)).toEqual({
    left: 100,
    span: 1e-3,
  })
})

it("ends a live window at the clock before a frame, then at the frame's now", () => {
  const live = { kind: "live", span_s: 60 } as const
  expect(edgesOf(live, null, 0, 1_000)).toEqual({ left: 940, span: 60 })
  expect(edgesOf(live, frameAt(5_000), 0, 1_000)).toEqual({
    left: 4_940,
    span: 60,
  })
  // The span is clamped as the store clamps it.
  expect(
    edgesOf({ kind: "live", span_s: 0.01 }, frameAt(5_000), 0, 0).span
  ).toBe(0.05)
})

it("advances a live window by the time since its frame arrived", () => {
  vi.spyOn(performance, "now").mockReturnValue(2_500)
  const edges = edgesOf({ kind: "live", span_s: 60 }, frameAt(5_000), 1_000, 0)
  expect(edges).toEqual({ left: 4_941.5, span: 60 })
})

it("holds a live right edge that steps back less than half a second", () => {
  const raw = { left: 940, span: 60 }
  expect(heldEdges(raw, null)).toBeNull()
  // 0.25 s behind the last edge: held there.
  expect(heldEdges(raw, { span: 60, right: 1_000.25 })).toEqual({
    left: 940.25,
    span: 60,
  })
  // Level with or ahead of the last edge, half a second or more behind it,
  // or at another span: it moves on.
  expect(heldEdges(raw, { span: 60, right: 1_000 })).toBeNull()
  expect(heldEdges(raw, { span: 60, right: 999 })).toBeNull()
  expect(heldEdges(raw, { span: 60, right: 1_000.5 })).toBeNull()
  expect(heldEdges(raw, { span: 60, right: 1_002 })).toBeNull()
  expect(heldEdges(raw, { span: 30, right: 1_000.25 })).toBeNull()
})
