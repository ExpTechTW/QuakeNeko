import { cn } from "cn"
import { expect, it } from "vitest"

import { cn as local, UI_TEXT_SIZES } from "./cn.ts"

it("the bare `cn` import is the local one", () => {
  expect(cn).toBe(local)
})

it("keeps a semantic size next to a text colour", () => {
  for (const size of UI_TEXT_SIZES) {
    expect(cn(`text-${size} font-medium text-muted-foreground`)).toBe(
      `text-${size} font-medium text-muted-foreground`
    )
    expect(cn(`text-${size}`, "text-danger")).toBe(`text-${size} text-danger`)
  }
})

it("a later size replaces an earlier one, semantic or not", () => {
  expect(cn("text-ui", "text-ui-sm")).toBe("text-ui-sm")
  expect(cn("text-micro", "text-[11px]")).toBe("text-[11px]")
  expect(cn("text-[12px]", "text-ui-lg")).toBe("text-ui-lg")
  expect(cn("text-xs", "text-ui")).toBe("text-ui")
})

it("still merges colours and everything else as before", () => {
  expect(cn("text-accent", "text-accent-foreground")).toBe(
    "text-accent-foreground"
  )
  expect(cn("h-(--control-h) px-2", "h-5")).toBe("px-2 h-5")
  // A size offset from a density variable replaces the variant's.
  expect(
    cn("h-(--control-h) gap-1 px-1.5", "h-[calc(var(--control-h)-2px)]")
  ).toBe("gap-1 px-1.5 h-[calc(var(--control-h)-2px)]")
  expect(cn("size-(--control-h)", "size-[calc(var(--control-h)-2px)]")).toBe(
    "size-[calc(var(--control-h)-2px)]"
  )
  expect(cn("px-2", false, { "text-white": true }, ["py-1"])).toBe(
    "px-2 text-white py-1"
  )
})
