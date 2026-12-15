import { createElement } from "react"
import { renderToString } from "react-dom/server"
import { afterEach, beforeEach, expect, it, vi } from "vitest"

import {
  isDocumentVisible,
  subscribeVisibility,
  useDocumentVisible,
  visibleInterval,
} from "./visibility.ts"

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
  vi.useFakeTimers()
})

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

it("is visible unless the page is hidden, and without a document", () => {
  expect(isDocumentVisible()).toBe(true)
  doc.set("hidden")
  expect(isDocumentVisible()).toBe(false)
  doc.set("visible")
  expect(isDocumentVisible()).toBe(true)
  vi.stubGlobal("document", undefined)
  expect(isDocumentVisible()).toBe(true)
  expect(() => subscribeVisibility(() => {})()).not.toThrow()
})

it("reports every change until unsubscribed", () => {
  const seen: boolean[] = []
  const unsubscribe = subscribeVisibility(() => seen.push(isDocumentVisible()))
  doc.set("hidden")
  doc.set("visible")
  unsubscribe()
  doc.set("hidden")
  expect(seen).toEqual([false, true])
})

it("the hook reads the page's visibility", () => {
  const Probe = () => (useDocumentVisible() ? "visible" : "hidden")
  expect(renderToString(createElement(Probe))).toBe("visible")
  doc.set("hidden")
  expect(renderToString(createElement(Probe))).toBe("hidden")
})

it("fires no timer while hidden, catches up once when shown", () => {
  const tick = vi.fn()
  const stop = visibleInterval(tick, 100)
  vi.advanceTimersByTime(1_000)
  expect(tick).toHaveBeenCalledTimes(10)

  doc.set("hidden")
  expect(vi.getTimerCount()).toBe(0)
  vi.advanceTimersByTime(60_000)
  expect(tick).toHaveBeenCalledTimes(10)

  // Hidden twice in a row changes nothing.
  doc.set("hidden")
  expect(vi.getTimerCount()).toBe(0)

  doc.set("visible")
  expect(tick).toHaveBeenCalledTimes(11)
  vi.advanceTimersByTime(300)
  expect(tick).toHaveBeenCalledTimes(14)

  // Shown while already running does not start a second timer.
  doc.set("visible")
  expect(tick).toHaveBeenCalledTimes(14)
  expect(vi.getTimerCount()).toBe(1)

  stop()
  expect(vi.getTimerCount()).toBe(0)
  doc.set("hidden")
  doc.set("visible")
  vi.advanceTimersByTime(1_000)
  expect(tick).toHaveBeenCalledTimes(14)
})

it("starts paused on a hidden page", () => {
  doc.set("hidden")
  const tick = vi.fn()
  const stop = visibleInterval(tick, 100)
  vi.advanceTimersByTime(1_000)
  expect(tick).not.toHaveBeenCalled()
  expect(vi.getTimerCount()).toBe(0)
  doc.set("visible")
  expect(tick).toHaveBeenCalledTimes(1)
  stop()
})
