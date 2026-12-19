import { readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"
import { describe, expect, it } from "vitest"

import { analysisPalette } from "@/shell/AnalysisCharts.tsx"
import { ARRIVAL_OPACITY } from "@/wave/marks.ts"
import {
  intensityStepStyle,
  lpgmClassStyle,
  romanLevelStyle,
  scaleNeedsRing,
} from "./intensityScale.ts"
import { hexRgba, parseThemeTokens, type ThemeName } from "./tokens.ts"

/**
 * WCAG 2.x contrast of the colour tokens (docs/UI_REDESIGN.md section 4),
 * computed from `src/index.css` itself so the values cannot drift: text
 * 4.5:1, UI parts and marks 3:1, in both themes.
 */

const SRC_ROOT = dirname(dirname(fileURLToPath(import.meta.url)))
const TOKENS = parseThemeTokens(
  readFileSync(join(SRC_ROOT, "index.css"), "utf8")
)
const THEMES: ThemeName[] = ["dark", "light"]

/**
 * The four phase colours (docs/DESIGN.md, "Phase colours"): picked P and S,
 * theoretical P and S. Each has its own hue in each theme.
 */
const PHASES = [
  "--phase-p",
  "--phase-s",
  "--phase-p-pred",
  "--phase-s-pred",
] as const

function rgb(theme: ThemeName, name: string): [number, number, number] {
  const value = TOKENS[theme][name]
  const parsed = value === undefined ? null : hexRgba(value)
  if (!parsed) {
    throw new Error(`${theme} ${name} is not a hex colour: ${value}`)
  }
  return [parsed[0], parsed[1], parsed[2]]
}

/** A `#rrggbb` that is not a token (a scale colour, the share image). */
function hexRgb(value: string): [number, number, number] {
  const parsed = hexRgba(value)
  if (!parsed) {
    throw new Error(`not a hex colour: ${value}`)
  }
  return [parsed[0], parsed[1], parsed[2]]
}

function luminance([r, g, b]: [number, number, number]): number {
  const lin = (c: number) =>
    c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

function contrast(
  a: [number, number, number],
  b: [number, number, number]
): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x)
  return (hi! + 0.05) / (lo! + 0.05)
}

/** `fg` at `alpha` over `bg`. */
function over(
  fg: [number, number, number],
  bg: [number, number, number],
  alpha: number
): [number, number, number] {
  return [0, 1, 2].map((i) => fg[i]! * alpha + bg[i]! * (1 - alpha)) as [
    number,
    number,
    number,
  ]
}

function hue([r, g, b]: [number, number, number]): number {
  const max = Math.max(r, g, b)
  const min = Math.min(r, g, b)
  const d = max - min
  if (d === 0) {
    return 0
  }
  const h =
    max === r
      ? ((g - b) / d) % 6
      : max === g
        ? (b - r) / d + 2
        : (r - g) / d + 4
  return (h * 60 + 360) % 360
}

/** Readable text: 4.5:1 on the surfaces it sits on. */
const TEXT: { fg: string; on: string[] }[] = [
  ...[
    "--foreground",
    "--muted-foreground",
    "--accent",
    "--ok",
    "--live",
    "--warn",
    "--danger",
  ].map((fg) => ({ fg, on: ["--panel", "--background"] })),
  // The four phase colours label picks, arrivals (`~P`), the pick tools and
  // the wave legend, which also sits in the toolbar's ⋯ menu (`--raised`).
  ...PHASES.map((fg) => ({ fg, on: ["--panel", "--background", "--raised"] })),
  // Menus, hovered and selected rows, a pressed button's accent text.
  { fg: "--foreground", on: ["--raised"] },
  { fg: "--muted-foreground", on: ["--raised"] },
  { fg: "--accent", on: ["--raised"] },
  // A primary button; a filled pick label (`--background` on its phase).
  { fg: "--accent-foreground", on: ["--accent"] },
  { fg: "--background", on: ["--phase-p", "--phase-s"] },
]

/** UI parts and marks: 3:1 on what they are drawn over. */
const UI: { fg: string; on: string[] }[] = [
  { fg: "--input", on: ["--panel", "--background"] },
  { fg: "--ring", on: ["--panel", "--background"] },
  { fg: "--live", on: ["--panel", "--background"] },
  ...["--ok", "--warn", "--danger"].map((fg) => ({
    fg,
    on: ["--panel", "--background"],
  })),
  // Pick and arrival lines on the plot; legend and map-legend swatches on
  // the panels.
  ...PHASES.map((fg) => ({ fg, on: ["--background", "--panel"] })),
  { fg: "--trace", on: ["--background"] },
  // Chart marks (docs/CHARTS.md section 1.1): the NS / EW / UD components
  // on the charts' panel and the page, the helicorder's alternate line and
  // the synthetic waveform on the plot.
  ...["--comp-ns", "--comp-ew", "--comp-ud"].map((fg) => ({
    fg,
    on: ["--panel", "--background"],
  })),
  { fg: "--trace-alt", on: ["--background", "--panel"] },
  { fg: "--chart-model", on: ["--background", "--panel"] },
]

describe.each(THEMES)("%s theme", (theme) => {
  it.each(TEXT.flatMap(({ fg, on }) => on.map((bg) => [fg, bg] as const)))(
    "text %s on %s reaches 4.5:1",
    (fg, bg) => {
      expect(contrast(rgb(theme, fg), rgb(theme, bg))).toBeGreaterThanOrEqual(
        4.5
      )
    }
  )

  it.each(UI.flatMap(({ fg, on }) => on.map((bg) => [fg, bg] as const)))(
    "mark %s on %s reaches 3:1",
    (fg, bg) => {
      expect(contrast(rgb(theme, fg), rgb(theme, bg))).toBeGreaterThanOrEqual(3)
    }
  )

  it("picked P, picked S, theoretical P and theoretical S are four distinct colours", () => {
    const values = PHASES.map((name) => TOKENS[theme][name])
    expect(new Set(values).size).toBe(PHASES.length)
    // Not only different strings: at least 20° apart in hue, pairwise.
    for (const [i, a] of PHASES.entries()) {
      for (const b of PHASES.slice(i + 1)) {
        const d = Math.abs(hue(rgb(theme, a)) - hue(rgb(theme, b)))
        expect(Math.min(d, 360 - d), `${a} ${b}`).toBeGreaterThanOrEqual(20)
      }
    }
  })

  it("S is purple and red is the danger token only", () => {
    const s = hue(rgb(theme, "--phase-s"))
    expect(s).toBeGreaterThan(250)
    expect(s).toBeLessThan(300)
    const danger = hue(rgb(theme, "--danger"))
    expect(danger < 15 || danger > 345).toBe(true)
    for (const name of [
      "--phase-p",
      "--phase-p-pred",
      "--phase-s-pred",
      "--accent",
      "--warn",
      "--ok",
    ]) {
      const h = hue(rgb(theme, name))
      expect(h > 15 && h < 345, name).toBe(true)
    }
  })

  it("ok is the live green", () => {
    expect(TOKENS[theme]["--ok"]).toBe(TOKENS[theme]["--live"])
  })

  // The analysis charts' NS / EW / UD are the `--comp-*` tokens, read by
  // the one palette the window and the share image draw with, on the
  // charts' `--panel`; none of them is red (red is `--danger` only), and
  // they stay far apart in hue.
  it.each(["ns", "ew", "ud"] as const)(
    "component %s is the --comp token in the charts' palette, 3:1 on its panel, and not red",
    (component) => {
      const name = `--comp-${component}`
      const pal = analysisPalette(theme)
      expect(pal[component]).toBe(TOKENS[theme][name])
      const color = rgb(theme, name)
      expect(contrast(color, hexRgb(pal.panel))).toBeGreaterThanOrEqual(3)
      const h = hue(color)
      expect(h > 15 && h < 345).toBe(true)
    }
  )

  it("NS, EW and UD are three distinct hues, at least 30° apart", () => {
    const hues = ["--comp-ns", "--comp-ew", "--comp-ud"].map((name) =>
      hue(rgb(theme, name))
    )
    for (const [i, a] of hues.entries()) {
      for (const b of hues.slice(i + 1)) {
        const d = Math.abs(a - b)
        expect(Math.min(d, 360 - d)).toBeGreaterThanOrEqual(30)
      }
    }
  })

  it("the chart grid is quieter than the axis, and the axis is the border", () => {
    expect(TOKENS[theme]["--chart-axis"]).toBe(TOKENS[theme]["--border"])
    const panel = rgb(theme, "--panel")
    const grid = contrast(rgb(theme, "--chart-grid"), panel)
    expect(grid).toBeGreaterThan(1)
    expect(grid).toBeLessThan(contrast(rgb(theme, "--chart-axis"), panel))
  })

  // Class colours stay as published; where one is below 3:1 on the surface
  // it sits on, its mark gets a ring (docs/CHARTS.md section 1.3).
  it("rings exactly the class colours below 3:1 on the panel", () => {
    const panel = TOKENS[theme]["--panel"] ?? ""
    const styles = [
      ...["0", "1", "2", "3", "4", "5-", "5+", "6-", "6+", "7"].map(
        intensityStepStyle
      ),
      ...[0, 1, 2, 3, 4].map(lpgmClassStyle),
      ...[1, 2, 4, 6, 8, 10, 12].map(romanLevelStyle),
    ]
    for (const style of styles) {
      expect(scaleNeedsRing(style.bg, panel), style.bg).toBe(
        contrast(hexRgb(style.bg), rgb(theme, "--panel")) < 3
      )
    }
  })

  // A theoretical arrival is drawn dashed at ARRIVAL_OPACITY
  // (src/wave/marks.ts): 60% in dark (3.3–4.3:1), 70% in light (3.1–3.6:1),
  // where 60% gave about 2.6:1. The quieter line is still a mark: 3:1 on the
  // plot.
  it("a theoretical arrival at its theme's opacity reaches 3:1 on the plot", () => {
    const bg = rgb(theme, "--background")
    const alpha = ARRIVAL_OPACITY[theme]
    expect(alpha).toBeLessThan(1)
    for (const name of ["--phase-p-pred", "--phase-s-pred"]) {
      expect(
        contrast(over(rgb(theme, name), bg, alpha), bg),
        name
      ).toBeGreaterThanOrEqual(3)
    }
  })
})

it("rings CWA 0 on the dark panel and the pale MMI levels on the light one", () => {
  const dark = TOKENS.dark["--panel"] ?? ""
  const light = TOKENS.light["--panel"] ?? ""
  expect(scaleNeedsRing(intensityStepStyle("0").bg, dark)).toBe(true)
  expect(scaleNeedsRing(intensityStepStyle("4").bg, dark)).toBe(false)
  expect(scaleNeedsRing(romanLevelStyle(1).bg, light)).toBe(true)
  expect(scaleNeedsRing(romanLevelStyle(2).bg, light)).toBe(true)
  expect(scaleNeedsRing(intensityStepStyle("0").bg, light)).toBe(false)
  expect(scaleNeedsRing("not a colour", light)).toBe(false)
})

it("a theoretical arrival stays at 60% in the dark theme", () => {
  expect(ARRIVAL_OPACITY.dark).toBe(0.6)
})

it("parses both themes from the stylesheet, aliases resolved", () => {
  for (const theme of THEMES) {
    expect(TOKENS[theme]["--card"]).toBe(TOKENS[theme]["--panel"])
    expect(TOKENS[theme]["--destructive"]).toBe(TOKENS[theme]["--danger"])
    expect(TOKENS[theme]["--chart-3"]).toBe(TOKENS[theme]["--phase-s"])
  }
  expect(TOKENS.dark["--background"]).not.toBe(TOKENS.light["--background"])
})
