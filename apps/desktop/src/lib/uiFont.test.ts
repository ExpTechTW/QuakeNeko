import { afterEach, expect, it, vi } from "vitest"

import { readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"

import {
  canvasFont,
  fontStack,
  parseFontStack,
  UI_FONT_FALLBACK_PX,
  uiFontPx,
  uiFontVar,
} from "./uiFont.ts"

const CSS = readFileSync(
  join(dirname(dirname(fileURLToPath(import.meta.url))), "index.css"),
  "utf8"
)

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

it("gives canvas text the stylesheet's own font stacks", () => {
  expect(fontStack("sans")).toBe(
    '-apple-system, "PingFang TC", "Noto Sans TC", sans-serif'
  )
  expect(fontStack("mono")).toBe('ui-monospace, "SF Mono", Menlo, monospace')
  expect(fontStack("sans")).toBe(parseFontStack(CSS, "sans"))
  expect(fontStack("mono")).toBe(parseFontStack(CSS, "mono"))
  // Not `--font-heading: var(--font-sans)`, and comments are skipped.
  expect(
    parseFontStack(
      "/* --font-mono: x; */ --font-heading: var(--font-sans); --font-sans: A, B;",
      "sans"
    )
  ).toBe("A, B")
  expect(parseFontStack("", "mono")).toBe("monospace")
  expect(canvasFont("micro", fontStack("mono"), 600)).toBe(
    '600 10px ui-monospace, "SF Mono", Menlo, monospace'
  )
})
