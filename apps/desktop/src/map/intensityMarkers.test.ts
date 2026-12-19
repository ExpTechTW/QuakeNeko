import { expect, it } from "vitest"

import {
  BELOW_SCALE_STYLE,
  intensityStepStyle,
  romanLevelStyle,
  SCALE_RING,
} from "@/lib/intensityScale.ts"
import { tokenCss } from "@/lib/tokens.ts"
import { markNeedsRing, markShadow } from "./intensityMarkers.ts"
import { basemapSurfaces, OVERLAY_COLORS } from "./style.ts"

// docs/CHARTS.md section 1.3: a class colour below 3:1 on the surface it is
// drawn on keeps its colour and gets a 1.5 px --foreground ring at 60 %.

it("rings CWA 1 on the dark basemap and the pale MMI levels on the light one", () => {
  expect(markNeedsRing(intensityStepStyle("1").bg, "dark")).toBe(true)
  expect(markNeedsRing(romanLevelStyle(2).bg, "light")).toBe(true)
  expect(markNeedsRing(romanLevelStyle(2).bg, "dark")).toBe(false)
  // Yellow 4 reads on the dark land, not on the light grey one.
  expect(markNeedsRing(intensityStepStyle("4").bg, "dark")).toBe(false)
  expect(markNeedsRing(intensityStepStyle("4").bg, "light")).toBe(true)
  // The grey below-scale dot vanishes on the light land.
  expect(markNeedsRing(BELOW_SCALE_STYLE.bg, "light")).toBe(true)
})

it("checks both the sea and the land of the basemap", () => {
  for (const theme of ["dark", "light"] as const) {
    expect(basemapSurfaces(theme)).toHaveLength(2)
    for (const surface of basemapSurfaces(theme)) {
      // A mark the colour of a surface always needs the ring.
      expect(markNeedsRing(surface, theme)).toBe(true)
    }
  }
})

it("outlines a ringed mark in the foreground ring, the others in a background keyline", () => {
  const ring = tokenCss("dark", "--foreground", SCALE_RING.alpha)
  expect(markShadow(intensityStepStyle("1").bg, "dark")).toBe(
    `0 0 0 1.5px ${ring}, 0 1px 2px rgb(0 0 0 / 0.45)`
  )
  expect(markShadow(intensityStepStyle("4").bg, "dark")).toBe(
    `0 0 0 1px ${OVERLAY_COLORS.dark.background}, 0 1px 2px rgb(0 0 0 / 0.45)`
  )
})
