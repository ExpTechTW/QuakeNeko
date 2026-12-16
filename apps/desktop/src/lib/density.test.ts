import css from "@/index.css?raw"
import { describe, expect, it } from "vitest"

import {
  DENSITIES,
  densityOf,
  documentDensity,
  parsePx,
  rootPx,
  type Density,
} from "./density.ts"

/** docs/UI_REDESIGN.md section 5, in CSS px. */
const TABLE: Record<Density, Record<string, number>> = {
  compact: {
    "--ui-font-lg": 13,
    "--ui-font": 12,
    "--ui-font-sm": 11,
    "--ui-font-micro": 10,
    "--control-h": 22,
    "--toolbar-h": 30,
    "--list-row": 24,
    "--label-col": 112,
    "--row-min": 48,
  },
  standard: {
    "--ui-font-lg": 14,
    "--ui-font": 13,
    "--ui-font-sm": 12,
    "--ui-font-micro": 11,
    "--control-h": 26,
    "--toolbar-h": 32,
    "--list-row": 26,
    "--label-col": 136,
    "--row-min": 64,
  },
  spacious: {
    "--ui-font-lg": 16,
    "--ui-font": 15,
    "--ui-font-sm": 13,
    "--ui-font-micro": 12,
    "--control-h": 32,
    "--toolbar-h": 38,
    "--list-row": 32,
    "--label-col": 168,
    "--row-min": 80,
  },
}

/** The px custom properties of the rule whose selector is exactly `selector`. */
function block(selector: string): Record<string, number> {
  const text = css.replace(/\/\*[\s\S]*?\*\//g, "")
  const at = text.search(
    new RegExp(`(^|\\n)${selector.replace(/[[\]]/g, "\\$&")}\\s*\\{`)
  )
  expect(at, selector).toBeGreaterThanOrEqual(0)
  const open = text.indexOf("{", at)
  const body = text.slice(open + 1, text.indexOf("}", open))
  const out: Record<string, number> = {}
  for (const match of body.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)) {
    out[match[1]!] = parsePx(match[2], Number.NaN)
  }
  return out
}

describe("the stylesheet", () => {
  it("compact is the root's default, the others override every variable", () => {
    expect(block(":root")).toEqual(TABLE.compact)
    expect(block(':root[data-density="standard"]')).toEqual(TABLE.standard)
    expect(block(':root[data-density="spacious"]')).toEqual(TABLE.spacious)
  })

  it("never shrinks from one density to the next", () => {
    for (const name of Object.keys(TABLE.compact)) {
      const values = DENSITIES.map((density) => TABLE[density][name]!)
      expect(
        [...values].sort((a, b) => a - b),
        name
      ).toEqual(values)
    }
  })

  it("body text follows the density", () => {
    expect(css).toMatch(/font-size:\s*var\(--ui-font\);/)
  })
})

it("reads data-density, compact when missing or unknown", () => {
  expect(densityOf("standard")).toBe("standard")
  expect(densityOf("spacious")).toBe("spacious")
  expect(densityOf("compact")).toBe("compact")
  expect(densityOf(null)).toBe("compact")
  expect(densityOf(undefined)).toBe("compact")
  expect(densityOf("Spacious")).toBe("compact")
  expect(densityOf("")).toBe("compact")
})

it("parses px lengths and falls back on anything else", () => {
  expect(parsePx("112px", 0)).toBe(112)
  expect(parsePx(" 48px ", 0)).toBe(48)
  expect(parsePx("13", 0)).toBe(13)
  expect(parsePx("12.5px", 0)).toBe(12.5)
  expect(parsePx("", 7)).toBe(7)
  expect(parsePx(null, 7)).toBe(7)
  expect(parsePx(undefined, 7)).toBe(7)
  expect(parsePx("2rem", 7)).toBe(7)
  expect(parsePx("var(--x)", 7)).toBe(7)
  expect(parsePx("0px", 7)).toBe(7)
  expect(parsePx("-4px", 7)).toBe(7)
})

it("outside a page, the root reads as compact and every variable as its fallback", () => {
  expect(documentDensity()).toBe("compact")
  expect(rootPx("--row-min", 48)).toBe(48)
})
