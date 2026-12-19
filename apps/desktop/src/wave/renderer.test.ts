import { expect, it } from "vitest"

import { tokenRgba } from "@/lib/tokens.ts"
import {
  clampSpectroGrid,
  evalSpectroColormap,
  heliLineInk,
  plotInk,
  spectroPaletteLut,
} from "./renderer.ts"
import {
  COLUMN_VS,
  COVER_FS,
  SEGMENT_VS,
  SPECTRO_FS,
  XY_SEGMENT_VS,
} from "./shaders.ts"
import { SPECTRO_PALETTES } from "./spectro.ts"

it("clamps oversized spectrogram grids to MAX_TEXTURE_SIZE with peak pooling", () => {
  // Already within bounds -> returned untouched.
  const small = Float32Array.from([10, 20, 30, 40])
  const same = clampSpectroGrid(small, 2, 2, 100, 0.5, 4096)
  expect(same.samples).toBe(small)
  expect(same.cols).toBe(2)
  expect(same.bins).toBe(2)
  expect(same.k0).toBe(100)
  expect(same.dt).toBe(0.5)

  // Oversized cols (5 cols > maxDim 3 -> colStep = 2, outCols = 3).
  // Col 0: [10, 20], Col 1: [50, NaN] -> pooled [50, 20]
  // Col 2: [NaN, NaN], Col 3: [NaN, NaN] -> pooled [NaN, NaN]
  // Col 4: [7, 8] -> pooled [7, 8]
  const wide = Float32Array.from([
    10,
    20,
    50,
    Number.NaN,
    Number.NaN,
    Number.NaN,
    Number.NaN,
    Number.NaN,
    7,
    8,
  ])
  const clamped = clampSpectroGrid(wide, 5, 2, 200, 0.25, 3)
  expect(clamped.cols).toBe(3)
  expect(clamped.bins).toBe(2)
  // Time origin k0 * dt stays identical.
  expect(clamped.k0 * clamped.dt).toBeCloseTo(200 * 0.25)
  expect(clamped.dt).toBeCloseTo(0.5)
  expect(clamped.samples[0]).toBe(50)
  expect(clamped.samples[1]).toBe(20)
  expect(Number.isNaN(clamped.samples[2])).toBe(true)
  expect(Number.isNaN(clamped.samples[3])).toBe(true)
  expect(clamped.samples[4]).toBe(7)
  expect(clamped.samples[5]).toBe(8)
})

it("evaluates all spectrogram palettes and caches 256-entry RGBA LUTs", () => {
  for (const palette of SPECTRO_PALETTES) {
    const lut = spectroPaletteLut(palette)
    expect(lut.length).toBe(256 * 4)
    expect(spectroPaletteLut(palette)).toBe(lut)
    for (let i = 0; i < 256; i += 1) {
      expect(lut[i * 4 + 3]).toBe(255)
    }
    const lo = evalSpectroColormap(palette, 0)
    const hi = evalSpectroColormap(palette, 1)
    for (const c of [...lo, ...hi]) {
      expect(c).toBeGreaterThanOrEqual(0)
      expect(c).toBeLessThanOrEqual(1)
    }
  }
  // Swarm/Jet endpoints match #000080 and #800000.
  const swarm = spectroPaletteLut("swarm")
  expect([swarm[0], swarm[1], swarm[2]]).toEqual([0, 0, 128])
  expect([swarm[255 * 4], swarm[255 * 4 + 1], swarm[255 * 4 + 2]]).toEqual([
    128, 0, 0,
  ])
})

it("enforces cross-platform GLSL hygiene across all shaders", () => {
  const allShaders = [
    COLUMN_VS,
    SPECTRO_FS,
    SEGMENT_VS,
    XY_SEGMENT_VS,
    COVER_FS,
  ]
  for (const src of allShaders) {
    // Built-in `isnan()` is optimized away by FXC/ANGLE D3D11 on Windows.
    expect(src).not.toMatch(/\bisnan\s*\(/)
  }
  expect(SPECTRO_FS).toContain("precision highp sampler2D;")
  expect(SPECTRO_FS).toContain("discard;")
  expect(COVER_FS).toContain("uniform float uDpr;")
  expect(SEGMENT_VS).toContain("uniform float uHalfWidthPx;")
  expect(XY_SEGMENT_VS).toContain("uniform float uHalfWidthPx;")
})

it("reads the plot's colours from the page tokens, one object per theme", () => {
  // No document here: the dark theme.
  const ink = plotInk()
  expect(ink.theme).toBe("dark")
  expect(ink.trace).toEqual(tokenRgba("dark", "--trace"))
  expect(ink.traceAlt).toEqual(tokenRgba("dark", "--trace-alt"))
  expect(ink.border).toEqual(tokenRgba("dark", "--border"))
  expect(ink.failed).toEqual(tokenRgba("dark", "--danger"))
  expect(ink.gap).toEqual(tokenRgba("dark", "--dim"))
  expect(ink.hatch).toEqual(tokenRgba("dark", "--muted-foreground"))
  expect(plotInk()).toBe(ink)
  // The coverage shader takes them as uniforms instead of its own colours.
  for (const name of ["uHatch", "uFailed", "uGap"]) {
    expect(COVER_FS).toContain(`uniform vec3 ${name};`)
  }
  expect(COVER_FS).not.toMatch(/vec4\(\s*\d*\.\d+\s*,/)
})

it("alternates helicorder lines between --trace and --trace-alt", () => {
  const ink = plotInk()
  expect(heliLineInk(ink, 0)).toBe(ink.trace)
  expect(heliLineInk(ink, 1)).toBe(ink.traceAlt)
  expect(heliLineInk(ink, 46)).toBe(ink.trace)
  expect(heliLineInk(ink, 47)).toBe(ink.traceAlt)
  expect(ink.traceAlt).not.toEqual(ink.trace)
})
