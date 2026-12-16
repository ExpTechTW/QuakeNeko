import { afterEach, beforeEach, expect, it, vi } from "vitest"

import type { Frame } from "@/engine/frame.ts"
import { FrameStore } from "./frames.ts"

/** A document that only knows its visibility, like the page's. */
class FakeDocument extends EventTarget {
  visibilityState: "visible" | "hidden" = "visible"

  set(state: "visible" | "hidden") {
    this.visibilityState = state
    this.dispatchEvent(new Event("visibilitychange"))
  }
}

let doc: FakeDocument

beforeEach(() => {
  doc = new FakeDocument()
  vi.stubGlobal("document", doc)
})

afterEach(() => {
  vi.unstubAllGlobals()
})

function frame(now: number, helicorder = false): Frame {
  return {
    viewport: helicorder ? "helicorder" : "main",
    now,
    t0: now - 600,
    t1: now,
    dt: 1,
    k0: now - 600,
    rows: [],
    ticks: [],
    helicorder: helicorder
      ? { lineS: 900, lines: [], nowLine: null, nowOffsetS: null, half: 1 }
      : undefined,
  }
}

it("stores frames while hidden and tells the panes once when shown", () => {
  const store = new FrameStore()
  const wave = vi.fn()
  const heli = vi.fn()
  store.subscribeWave(wave)
  store.subscribeHeli(heli)

  store.set("wave", frame(1))
  expect(wave).toHaveBeenCalledTimes(1)

  doc.set("hidden")
  for (let index = 0; index < 50; index += 1) {
    store.set("wave", frame(100 + index))
  }
  expect(wave).toHaveBeenCalledTimes(1)
  // The latest frame is kept, ready for the first paint.
  expect(store.wave.frame?.now).toBe(149)

  doc.set("visible")
  expect(wave).toHaveBeenCalledTimes(2)
  // Nothing arrived for the helicorder, so it is not told.
  expect(heli).not.toHaveBeenCalled()

  // Visible again: every frame is told at once, and showing twice adds nothing.
  store.set("wave", frame(200))
  expect(wave).toHaveBeenCalledTimes(3)
  doc.set("visible")
  expect(wave).toHaveBeenCalledTimes(3)
})

it("tells each kind that changed while hidden, and only those", () => {
  const store = new FrameStore()
  const wave = vi.fn()
  const heli = vi.fn()
  store.subscribeWave(wave)
  store.subscribeHeli(heli)

  doc.set("hidden")
  store.set("heli", frame(1, true))
  store.set("heli", frame(2, true))
  doc.set("hidden")
  expect(heli).not.toHaveBeenCalled()
  doc.set("visible")
  expect(heli).toHaveBeenCalledTimes(1)
  expect(wave).not.toHaveBeenCalled()
  expect(store.heli.frame?.now).toBe(2)

  // Hidden and shown with nothing new tells nobody.
  doc.set("hidden")
  doc.set("visible")
  expect(heli).toHaveBeenCalledTimes(1)
  expect(wave).not.toHaveBeenCalled()
})
