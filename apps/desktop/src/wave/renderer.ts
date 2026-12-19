import type { Frame } from "@/engine/frame.ts"
import {
  documentTheme,
  tokenRgba,
  type Rgba,
  type ThemeName,
} from "@/lib/tokens.ts"
import type { SpectroDbRange, SpectroPalette } from "./spectro.ts"

/**
 * Wave rows of a fixed height that scroll under a viewport-sized canvas, in
 * CSS pixels. Without it, rows share the canvas height evenly.
 */
export interface RowLayout {
  rowPx: number
  scrollPx: number
}

/** Where one row lands: clip-space top and bottom, and CSS top and height. */
export interface RowBand {
  top: number
  bottom: number
  topCss: number
  rowCss: number
}

export type { Rgba }

/** Shared plot backend interface implemented by WebGL2 and Canvas 2D fallback. */
export interface PlotRenderer {
  readonly backend: "webgl2" | "canvas2d"
  resize(): { deviceWidth: number; cssWidth: number }
  sync(frame: Frame): void
  draw(
    frame: Frame,
    left: number,
    span: number,
    layout?: RowLayout,
    palette?: SpectroPalette,
    spectroDb?: SpectroDbRange,
    channelSpectroDb?: Record<string, SpectroDbRange>
  ): boolean
  drawHelicorder(
    frame: Frame,
    palette?: SpectroPalette,
    spectroDb?: SpectroDbRange
  ): boolean
  dispose(): void
}

/**
 * The plot's colours, from the page's tokens (`src/index.css`) in the theme
 * the page shows: `--trace` the waveform (the helicorder alternates it with
 * `--trace-alt` line by line), `--border` the grid and dividers, and the
 * coverage behind the traces (`--danger` a failed read, `--dim` a gap,
 * `--muted-foreground` the loading hatch).
 */
export interface PlotInk {
  theme: ThemeName
  trace: Rgba
  traceAlt: Rgba
  border: Rgba
  failed: Rgba
  gap: Rgba
  hatch: Rgba
}

const inks = new Map<ThemeName, PlotInk>()

/**
 * The plot's colours for the theme on the page's root now. One object per
 * theme, so a theme change hands back another object (callers use it as a
 * redraw key) and the tokens are read again.
 */
export function plotInk(): PlotInk {
  const theme = documentTheme()
  const known = inks.get(theme)
  if (known) {
    return known
  }
  const next: PlotInk = {
    theme,
    trace: tokenRgba(theme, "--trace"),
    traceAlt: tokenRgba(theme, "--trace-alt"),
    border: tokenRgba(theme, "--border"),
    failed: tokenRgba(theme, "--danger"),
    gap: tokenRgba(theme, "--dim"),
    hatch: tokenRgba(theme, "--muted-foreground"),
  }
  inks.set(theme, next)
  return next
}

/**
 * A helicorder line's ink: `--trace` on even lines, `--trace-alt` on odd
 * ones (docs/CHARTS.md 1.2), so neighbouring lines that overlap stay apart.
 */
export function heliLineInk(ink: PlotInk, line: number): Rgba {
  return line % 2 === 1 ? ink.traceAlt : ink.trace
}

export function rgbaToCss(color: Rgba, alphaScale = 1): string {
  const r = Math.round(color[0] * 255)
  const g = Math.round(color[1] * 255)
  const b = Math.round(color[2] * 255)
  const a = Math.max(0, Math.min(1, color[3] * alphaScale))
  return `rgba(${r}, ${g}, ${b}, ${a})`
}

export interface ClampedSpectroGrid {
  samples: Float32Array
  cols: number
  bins: number
  k0: number
  dt: number
}

/**
 * Ensures spectrogram texture dimensions never exceed `maxDim` (such as
 * `gl.MAX_TEXTURE_SIZE = 4096` on constrained GPUs / software renderers).
 * When `cols` or `bins` exceed `maxDim`, downsamples by an integer stride
 * using max-of-finite pooling so energy peaks remain visible and time/frequency
 * alignment (`k0`, `dt`) stays exact.
 */
export function clampSpectroGrid(
  samples: Float32Array,
  cols: number,
  bins: number,
  k0: number,
  dt: number,
  maxDim: number
): ClampedSpectroGrid {
  const limit = Math.max(1, Math.floor(maxDim))
  if (cols <= limit && bins <= limit) {
    return { samples, cols, bins, k0, dt }
  }
  const colStep = cols > limit ? Math.ceil(cols / limit) : 1
  const binStep = bins > limit ? Math.ceil(bins / limit) : 1
  const outCols = Math.ceil(cols / colStep)
  const outBins = Math.ceil(bins / binStep)
  const out = new Float32Array(outCols * outBins)
  for (let oc = 0; oc < outCols; oc += 1) {
    const cStart = oc * colStep
    const cEnd = Math.min(cols, cStart + colStep)
    for (let ob = 0; ob < outBins; ob += 1) {
      const bStart = ob * binStep
      const bEnd = Math.min(bins, bStart + binStep)
      let best = Number.NEGATIVE_INFINITY
      let found = false
      for (let c = cStart; c < cEnd; c += 1) {
        const base = c * bins
        for (let b = bStart; b < bEnd; b += 1) {
          const v = samples[base + b]!
          if (Number.isFinite(v) && (!found || v > best)) {
            best = v
            found = true
          }
        }
      }
      out[oc * outBins + ob] = found ? best : Number.NaN
    }
  }
  return {
    samples: out,
    cols: outCols,
    bins: outBins,
    k0: k0 / colStep,
    dt: dt * colStep,
  }
}

function clamp01(v: number): number {
  return v < 0 ? 0 : v > 1 ? 1 : v
}

function evalPoly6(
  t: number,
  c0: readonly [number, number, number],
  c1: readonly [number, number, number],
  c2: readonly [number, number, number],
  c3: readonly [number, number, number],
  c4: readonly [number, number, number],
  c5: readonly [number, number, number],
  c6: readonly [number, number, number]
): [number, number, number] {
  return [
    clamp01(
      c0[0] +
        t *
          (c1[0] +
            t * (c2[0] + t * (c3[0] + t * (c4[0] + t * (c5[0] + t * c6[0])))))
    ),
    clamp01(
      c0[1] +
        t *
          (c1[1] +
            t * (c2[1] + t * (c3[1] + t * (c4[1] + t * (c5[1] + t * c6[1])))))
    ),
    clamp01(
      c0[2] +
        t *
          (c1[2] +
            t * (c2[2] + t * (c3[2] + t * (c4[2] + t * (c5[2] + t * c6[2])))))
    ),
  ]
}

/** Evaluates a spectrogram colormap at `t ∈ [0, 1]`, matching `SPECTRO_FS` exactly. */
export function evalSpectroColormap(
  palette: SpectroPalette,
  rawT: number
): [number, number, number] {
  const t = clamp01(rawT)
  switch (palette) {
    case "swarm":
      return [
        clamp01(Math.min(4 * t - 1.5, -4 * t + 4.5)),
        clamp01(Math.min(4 * t - 0.5, -4 * t + 3.5)),
        clamp01(Math.min(4 * t + 0.5, -4 * t + 2.5)),
      ]
    case "viridis":
      return evalPoly6(
        t,
        [0.2777273272234177, 0.005407344544966578, 0.3340998053353061],
        [0.1050930431085774, 1.404613529898575, 1.384590162594685],
        [-0.3308618287255563, 0.214847559468213, 0.09509516302823659],
        [-4.634230498983486, -5.799100973351585, -19.33244095627987],
        [6.228269936347081, 14.17993336680509, 56.69055260068105],
        [4.776384997670288, -13.74514537774601, -65.35303263337234],
        [-5.435455855934631, 4.645852612178535, 26.3124352495832]
      )
    case "magma":
      return evalPoly6(
        t,
        [-0.002136485053939582, -0.000749655052795221, -0.005386127855323933],
        [0.2516605407371642, 0.6775232436837668, 2.494026599312351],
        [8.353717279216625, -3.577719514958484, 0.3144679030132573],
        [-27.66873308576866, 14.26473078096533, -13.64921318813922],
        [52.17613981234068, -27.94360607168351, 12.94416944238394],
        [-50.76852536473588, 29.04658282127291, 4.23415299384598],
        [18.65570506591883, -11.48977351997711, -5.601961508734096]
      )
    case "plasma":
      return evalPoly6(
        t,
        [0.05873234392399702, 0.02333670892565664, 0.5433401826748754],
        [2.176514634195958, 0.2383834171260182, 0.7539604599784036],
        [-2.689460476452034, -7.455851135738909, 3.110799939717086],
        [6.130348345893603, 42.3461881477227, -28.51885465332158],
        [-11.10743619062271, -82.66631109428045, 60.13984767418263],
        [10.02306557647065, 71.41361770095349, -54.07218655560067],
        [-3.658713842777788, -22.93153465461149, 18.19190778539828]
      )
    case "turbo": {
      const t2 = t * t
      const t3 = t2 * t
      const t4 = t2 * t2
      const t5 = t3 * t2
      return [
        clamp01(
          0.13572138 +
            4.6153926 * t -
            42.66032258 * t2 +
            132.13108234 * t3 -
            152.94239396 * t4 +
            59.28637943 * t5
        ),
        clamp01(
          0.09140261 +
            2.19418839 * t +
            4.84296658 * t2 -
            14.18503333 * t3 +
            4.27729857 * t4 +
            2.82956604 * t5
        ),
        clamp01(
          0.1066733 +
            12.64194608 * t -
            60.58204836 * t2 +
            110.36276771 * t3 -
            89.90310912 * t4 +
            27.34824973 * t5
        ),
      ]
    }
    case "grayscale": {
      const g = 0.04 + 0.92 * t
      return [g, g, g]
    }
    default:
      return evalPoly6(
        t,
        [0.0002189403691192265, 0.001651004631001012, -0.01948089843709184],
        [0.1065134194856116, 0.5639564367884091, 3.932712388889277],
        [11.60249308247187, -3.972853965665698, -15.9423941062914],
        [-41.70399613139459, 17.43639888205313, 44.35414519872813],
        [77.162935699427, -33.40235894210092, -81.80730925738993],
        [-71.31942824499214, 32.62606426397723, 73.20951985803202],
        [25.13112622477341, -12.24266895238567, -23.07032500287172]
      )
  }
}

const LUT_CACHE = new Map<SpectroPalette, Uint8ClampedArray>()

/** Cached 256-entry RGBA lookup table for the Canvas 2D spectrogram fallback. */
export function spectroPaletteLut(palette: SpectroPalette): Uint8ClampedArray {
  const cached = LUT_CACHE.get(palette)
  if (cached) {
    return cached
  }
  const lut = new Uint8ClampedArray(256 * 4)
  for (let i = 0; i < 256; i += 1) {
    const [r, g, b] = evalSpectroColormap(palette, i / 255)
    lut[i * 4] = Math.round(r * 255)
    lut[i * 4 + 1] = Math.round(g * 255)
    lut[i * 4 + 2] = Math.round(b * 255)
    lut[i * 4 + 3] = 255
  }
  LUT_CACHE.set(palette, lut)
  return lut
}
