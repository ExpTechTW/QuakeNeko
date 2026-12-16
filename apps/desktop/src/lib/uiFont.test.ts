import { afterEach, expect, it, vi } from "vitest"

import {
  canvasFont,
  UI_FONT_FALLBACK_PX,
  uiFontPx,
  uiFontVar,
} from "./uiFont.ts"

afterEach(() => {
  vi.unstubAllGlobals()
})

/** A root whose computed style answers `vars`. */
function stubRoot(vars: Record<string, string>) {
  vi.stubGlobal("document", { documentElement: {} })
  vi.stubGlobal("getComputedStyle", () => ({
    getPropertyValue: (name: string) => vars[name] ?? "",
  }))
}

it("falls back to compact's sizes without a document", () => {
  expect(uiFontPx("lg")).toBe(13)
  expect(uiFontPx("ui")).toBe(12)
  expect(uiFontPx("sm")).toBe(11)
  expect(uiFontPx("micro")).toBe(10)
  expect(canvasFont("micro", "monospace")).toBe("10px monospace")
})

it("reads the root's variables, so a density's sizes reach the canvas", () => {
  stubRoot({ "--ui-font": " 15px", "--ui-font-micro": "12px" })
  expect(uiFontPx("ui")).toBe(15)
  expect(uiFontPx("micro")).toBe(12)
  expect(canvasFont("micro", "system-ui, sans-serif", 600)).toBe(
    "600 12px system-ui, sans-serif"
  )
  // A variable the stylesheet does not set falls back.
  expect(uiFontPx("sm")).toBe(UI_FONT_FALLBACK_PX.sm)
})

it("ignores a value that is not a size", () => {
  stubRoot({ "--ui-font-lg": "large" })
  expect(uiFontPx("lg")).toBe(13)
})

it("names the variable for an inline style", () => {
  expect(uiFontVar("micro")).toBe("var(--ui-font-micro)")
  expect(uiFontVar("lg")).toBe("var(--ui-font-lg)")
})
