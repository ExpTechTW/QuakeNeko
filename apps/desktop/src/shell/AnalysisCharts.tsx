import { useCallback, useEffect, useRef } from "react"

import { localClock } from "@/event/format.ts"
import type { ScaleStyle } from "@/lib/intensityScale.ts"
import { hexRgba, token, tokenCss, type ThemeName } from "@/lib/tokens.ts"
import { uiFontPx, type UiFontSize } from "@/lib/uiFont.ts"
import { cn } from "cn"
import {
  formatPlain,
  type AmplitudePanel,
  type ChartPanel,
  type CurveColor,
  type HusidPanel,
  type LpgmPanel,
  type SpectrumPanel,
  type TimeAxis,
  type TriaxialPanel,
} from "./analysisView.ts"

/**
 * The analysis charts, drawn by one set of functions for the window's
 * canvases and the share image (`analysisShareImage.ts`): what a chart
 * shows comes from its panel in the view model (`analysisView.ts`), its
 * colours from the theme's `analysisPalette`, its type sizes from the
 * `ChartFonts` the caller passes (the page's density in the window, fixed
 * sizes in the image).
 */

const CHART_MONO = "ui-monospace, SFMono-Regular, monospace"
const CHART_SANS = "system-ui, sans-serif"

/**
 * The NS / EW / UD component colours, one set per theme: the Okabe–Ito
 * colour-blind-safe orange / bluish green / blue, chosen so that no
 * component is red (red is `--danger`, errors only). Each is at least 4:1
 * on the charts' `--panel` (`src/lib/contrast.test.ts`), which the share
 * image draws on too.
 */
export const COMPONENT_COLORS = {
  dark: { ns: "#e69f00", ew: "#009e73", ud: "#56b4e9" },
  light: { ns: "#a36200", ew: "#00805c", ud: "#0072b2" },
} as const satisfies Record<ThemeName, { ns: string; ew: string; ud: string }>

/** The analysis views' colours for one theme, from the page's tokens. */
export interface AnalysisPalette {
  /** The page behind the panels (the share image's background). */
  page: string
  /** A panel and the charts on it. */
  panel: string
  /** A raised surface: a neutral badge, a table cell. */
  raised: string
  /** A panel's outline. */
  line: string
  grid: string
  /** A plot's frame. */
  frame: string
  text: string
  muted: string
  /** The waveform ink. */
  wave: string
  zero: string
  ns: string
  ew: string
  ud: string
  /** The horizontal response spectrum. */
  horizontal: string
  /** The value picked out: a peak, a marker, the brand. */
  peak: string
  /** Text on `peak`. */
  peakText: string
  halo: string
  reference: string
  /** The fill under a scalar series. */
  area: string
  /** Husid's D₅₋₉₅ window. */
  window: string
  ok: string
  warn: string
  /** The opacity of an intensity tier band's scale colour. */
  bandAlpha: number
}

/**
 * The theme's analysis colours: the page's tokens (`src/index.css`) and the
 * component colours. The window's charts and the share image both draw
 * with this, so a theme looks the same in both.
 */
export function analysisPalette(theme: ThemeName): AnalysisPalette {
  return {
    page: token(theme, "--background"),
    panel: token(theme, "--panel"),
    raised: token(theme, "--raised"),
    line: token(theme, "--border"),
    grid: tokenCss(theme, "--muted-foreground", 0.2),
    frame: tokenCss(theme, "--muted-foreground", 0.4),
    text: token(theme, "--foreground"),
    muted: token(theme, "--muted-foreground"),
    wave: token(theme, "--trace"),
    zero: tokenCss(theme, "--muted-foreground", 0.45),
    ns: COMPONENT_COLORS[theme].ns,
    ew: COMPONENT_COLORS[theme].ew,
    ud: COMPONENT_COLORS[theme].ud,
    horizontal: token(theme, "--foreground"),
    peak: token(theme, "--accent"),
    peakText: token(theme, "--accent-foreground"),
    halo: token(theme, "--background"),
    reference: token(theme, "--muted-foreground"),
    area: tokenCss(theme, "--foreground", theme === "dark" ? 0.12 : 0.1),
    window: tokenCss(theme, "--accent", 0.16),
    ok: token(theme, "--ok"),
    warn: token(theme, "--warn"),
    bandAlpha: theme === "dark" ? 0.28 : 0.22,
  }
}

/** `#rrggbb` at `alpha`, as a canvas colour; anything else as written. */
export function withAlpha(color: string, alpha: number): string {
  const rgba = hexRgba(color)
  if (!rgba) {
    return color
  }
  const byte = (v: number) => Math.round(v * 255)
  return `rgba(${byte(rgba[0])}, ${byte(rgba[1])}, ${byte(rgba[2])}, ${alpha})`
}

/** A scale step's colour as a translucent plot band. */
export function bandTint(style: ScaleStyle, pal: AnalysisPalette): string {
  return withAlpha(style.bg, pal.bandAlpha)
}

export function curveColor(pal: AnalysisPalette, color: CurveColor): string {
  switch (color) {
    case "ns":
      return pal.ns
    case "ew":
      return pal.ew
    case "ud":
      return pal.ud
    case "horizontal":
      return pal.horizontal
    case "trace":
      return pal.wave
  }
}

/** The type sizes a chart's labels use, in CSS pixels per semantic size. */
export interface ChartFonts {
  px: (size: UiFontSize) => number
}

/** The window's sizes: the page's density (`--ui-font-*`), read at each draw. */
const WINDOW_FONTS: ChartFonts = { px: uiFontPx }

function chartFont(
  fonts: ChartFonts,
  size: UiFontSize,
  family: string,
  weight?: number
): string {
  const px = fonts.px(size)
  return weight === undefined
    ? `${px}px ${family}`
    : `${weight} ${px}px ${family}`
}

function fmtLogTick(v: number): string {
  if (v >= 1 && v < 1000 && Math.abs(v - Math.round(v)) < 1e-6) {
    return String(Math.round(v))
  }
  if (v >= 0.01 && v < 1) {
    return String(Number(v.toPrecision(2)))
  }
  const exp = Math.round(Math.log10(v))
  return `1e${exp}`
}

function drawTimeTicks(
  ctx: CanvasRenderingContext2D,
  time: TimeAxis,
  padL: number,
  plotW: number,
  y: number,
  baseline: CanvasTextBaseline,
  pal: AnalysisPalette,
  fonts: ChartFonts
) {
  const dur = Math.max(time.durationS, 1e-3)
  ctx.font = chartFont(fonts, "micro", CHART_MONO)
  ctx.fillStyle = pal.muted
  ctx.textAlign = "center"
  ctx.textBaseline = baseline
  const nTicks = Math.max(3, Math.min(6, Math.floor(plotW / 95)))
  for (let i = 0; i <= nTicks; i++) {
    const frac = i / nTicks
    ctx.fillText(
      localClock(time.startEpoch + frac * dur, time.offsetSeconds),
      padL + frac * plotW,
      y
    )
  }
}

function drawRotatedLabel(
  ctx: CanvasRenderingContext2D,
  text: string,
  y: number,
  pal: AnalysisPalette,
  fonts: ChartFonts
) {
  ctx.save()
  ctx.translate(11, y)
  ctx.rotate(-Math.PI / 2)
  ctx.textAlign = "center"
  ctx.textBaseline = "middle"
  ctx.fillStyle = pal.muted
  ctx.font = chartFont(fonts, "micro", CHART_SANS)
  ctx.fillText(text, 0, 0)
  ctx.restore()
}

/** Three stacked strips (NS / EW / UD) on a shared symmetric scale. */
function drawTriaxial(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  p: TriaxialPanel,
  pal: AnalysisPalette,
  fonts: ChartFonts
) {
  const padL = 56
  const padR = 12
  const padT = p.topTicks ? 22 : 8
  const padB = 8
  const plotW = Math.max(1, w - padL - padR)
  const plotH = Math.max(1, h - padT - padB)
  const rowH = plotH / 3
  const dur = Math.max(p.time.durationS, 1e-3)
  const ylim = p.yLimit

  ctx.fillStyle = pal.panel
  ctx.fillRect(0, 0, w, h)

  if (p.topTicks) {
    drawTimeTicks(ctx, p.time, padL, plotW, padT - 4, "bottom", pal, fonts)
  }

  p.rows.forEach((row, r) => {
    const yTop = padT + r * rowH
    const yMid = yTop + rowH * 0.5

    ctx.strokeStyle = pal.frame
    ctx.lineWidth = 1
    ctx.strokeRect(padL, yTop, plotW, rowH)

    ctx.strokeStyle = pal.zero
    ctx.beginPath()
    ctx.moveTo(padL, yMid)
    ctx.lineTo(padL + plotW, yMid)
    ctx.stroke()

    if (row.values.length > 1) {
      ctx.save()
      ctx.beginPath()
      ctx.rect(padL, yTop, plotW, rowH)
      ctx.clip()
      ctx.strokeStyle = pal.wave
      ctx.lineWidth = 1
      ctx.beginPath()
      for (let i = 0; i < row.values.length; i++) {
        const x = padL + ((p.t_s[i] ?? 0) / dur) * plotW
        const y = yMid - ((row.values[i] ?? 0) / ylim) * (rowH * 0.46)
        if (i === 0) {
          ctx.moveTo(x, y)
        } else {
          ctx.lineTo(x, y)
        }
      }
      ctx.stroke()
      ctx.restore()
    }

    ctx.font = chartFont(fonts, "micro", CHART_MONO)
    ctx.fillStyle = pal.muted
    ctx.textAlign = "right"
    ctx.textBaseline = "top"
    ctx.fillText(formatPlain(ylim), padL - 4, yTop + 2)
    ctx.textBaseline = "middle"
    ctx.fillText("0", padL - 4, yMid)
    ctx.textBaseline = "bottom"
    ctx.fillText(formatPlain(-ylim), padL - 4, yTop + rowH - 2)

    ctx.textAlign = "left"
    ctx.textBaseline = "top"
    ctx.fillStyle = curveColor(pal, row.color)
    ctx.fillRect(padL + 5, yTop + 5, 3, 10)
    ctx.fillStyle = pal.text
    ctx.font = chartFont(fonts, "micro", CHART_SANS, 600)
    ctx.fillText(row.label, padL + 11, yTop + 4)

    if (r === 1) {
      drawRotatedLabel(ctx, p.unit, yMid, pal, fonts)
    }
  })
}

/** One scalar series over intensity tier bands, with its peak. */
function drawAmplitude(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  p: AmplitudePanel,
  pal: AnalysisPalette,
  fonts: ChartFonts
) {
  const padL = 56
  const padR = 36
  const padT = 20
  const padB = p.bottomTicks ? 22 : 8
  const plotW = Math.max(1, w - padL - padR)
  const plotH = Math.max(1, h - padT - padB)
  const dur = Math.max(p.time.durationS, 1e-3)
  const ymax = p.yMax
  const yOf = (v: number) =>
    padT + plotH - (Math.min(Math.max(v, 0), ymax) / ymax) * plotH
  const xOf = (t: number) => padL + (t / dur) * plotW

  ctx.fillStyle = pal.panel
  ctx.fillRect(0, 0, w, h)

  ctx.font = chartFont(fonts, "sm", CHART_SANS, 600)
  ctx.fillStyle = pal.text
  ctx.textAlign = "left"
  ctx.textBaseline = "bottom"
  ctx.fillText(p.title, padL, padT - 4)

  ctx.font = chartFont(fonts, "sm", CHART_MONO, 600)
  ctx.fillStyle = pal.peak
  ctx.textAlign = "right"
  ctx.fillText(p.peakLabel, padL + plotW, padT - 4)

  for (const band of p.bands) {
    const lo = Math.max(band.lo, 0)
    const hi = Math.min(band.hi, ymax)
    if (hi <= lo) {
      continue
    }
    const y1 = yOf(hi)
    const y2 = yOf(lo)
    if (band.style) {
      ctx.fillStyle = bandTint(band.style, pal)
      ctx.fillRect(padL, y1, plotW, y2 - y1)
    }
    if (y2 - y1 >= 12 && band.label) {
      ctx.font = chartFont(fonts, "micro", CHART_SANS)
      ctx.fillStyle = pal.muted
      ctx.textAlign = "left"
      ctx.textBaseline = "middle"
      ctx.fillText(band.label, padL + plotW + 4, (y1 + y2) * 0.5)
    }
  }

  const ySteps = p.integerTicks ? Math.round(ymax) : 4
  ctx.font = chartFont(fonts, "micro", CHART_MONO)
  ctx.textAlign = "right"
  ctx.textBaseline = "middle"
  for (let i = 0; i <= ySteps; i++) {
    const v = (ymax * i) / ySteps
    const y = yOf(v)
    ctx.strokeStyle = pal.grid
    ctx.lineWidth = 0.75
    ctx.beginPath()
    ctx.moveTo(padL, y)
    ctx.lineTo(padL + plotW, y)
    ctx.stroke()
    ctx.fillStyle = pal.muted
    ctx.fillText(p.integerTicks ? String(i) : formatPlain(v), padL - 4, y)
  }

  if (p.values.length > 1) {
    ctx.save()
    ctx.beginPath()
    ctx.rect(padL, padT, plotW, plotH)
    ctx.clip()

    ctx.beginPath()
    ctx.moveTo(padL, padT + plotH)
    for (let i = 0; i < p.values.length; i++) {
      ctx.lineTo(xOf(p.t_s[i] ?? 0), yOf(p.values[i] ?? 0))
    }
    ctx.lineTo(padL + plotW, padT + plotH)
    ctx.closePath()
    ctx.fillStyle = pal.area
    ctx.fill()

    ctx.beginPath()
    for (let i = 0; i < p.values.length; i++) {
      const x = xOf(p.t_s[i] ?? 0)
      const y = yOf(p.values[i] ?? 0)
      if (i === 0) {
        ctx.moveTo(x, y)
      } else {
        ctx.lineTo(x, y)
      }
    }
    ctx.strokeStyle = pal.wave
    ctx.lineWidth = 1.2
    ctx.stroke()

    if (p.peak) {
      ctx.beginPath()
      ctx.arc(xOf(p.peak.t), yOf(p.peak.value), 3.8, 0, Math.PI * 2)
      ctx.fillStyle = pal.peak
      ctx.fill()
      ctx.strokeStyle = pal.halo
      ctx.lineWidth = 1.2
      ctx.stroke()
    }
    ctx.restore()
  }

  if (p.note) {
    ctx.font = chartFont(fonts, "micro", CHART_SANS)
    ctx.fillStyle = pal.muted
    ctx.textAlign = "left"
    ctx.textBaseline = "top"
    ctx.fillText(p.note, padL + 6, padT + 4)
  }

  ctx.strokeStyle = pal.frame
  ctx.lineWidth = 1
  ctx.strokeRect(padL, padT, plotW, plotH)

  drawRotatedLabel(ctx, p.unit, padT + plotH * 0.5, pal, fonts)

  if (p.bottomTicks) {
    drawTimeTicks(ctx, p.time, padL, plotW, padT + plotH + 4, "top", pal, fonts)
  }
}

/** A spectrum on a log x axis (log or linear y). */
function drawSpectrum(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  p: SpectrumPanel,
  pal: AnalysisPalette,
  fonts: ChartFonts
) {
  const padL = 56
  const padR = 14
  const padT = 24
  const padB = 34
  const plotW = Math.max(1, w - padL - padR)
  const plotH = Math.max(1, h - padT - padB)
  const { xMin, xMax, yLo, yHi, yLog } = p

  ctx.fillStyle = pal.panel
  ctx.fillRect(0, 0, w, h)

  ctx.font = chartFont(fonts, "ui", CHART_SANS, 600)
  ctx.fillStyle = pal.text
  ctx.textAlign = "left"
  ctx.textBaseline = "bottom"
  ctx.fillText(p.title, padL, padT - 6)
  if (p.subtitle) {
    ctx.font = chartFont(fonts, "micro", CHART_MONO)
    ctx.fillStyle = pal.muted
    ctx.textAlign = "right"
    ctx.fillText(p.subtitle, padL + plotW, padT - 6)
  }

  const logX0 = Math.log10(xMin)
  const logX1 = Math.log10(xMax)
  const xOf = (x: number) =>
    padL +
    ((Math.log10(Math.max(x, xMin * 0.1)) - logX0) / (logX1 - logX0)) * plotW
  const yOf = (y: number) =>
    yLog
      ? padT +
        plotH -
        ((Math.log10(Math.max(y, yLo * 0.1)) - Math.log10(yLo)) /
          (Math.log10(yHi) - Math.log10(yLo))) *
          plotH
      : padT + plotH - ((y - yLo) / (yHi - yLo)) * plotH

  ctx.font = chartFont(fonts, "micro", CHART_MONO)
  for (let e = Math.floor(logX0); e <= Math.ceil(logX1); e++) {
    for (let m = 1; m < 10; m++) {
      const v = m * 10 ** e
      if (v < xMin * 0.999 || v > xMax * 1.001) {
        continue
      }
      const x = xOf(v)
      ctx.strokeStyle = m === 1 ? pal.frame : pal.grid
      ctx.lineWidth = m === 1 ? 0.8 : 0.45
      ctx.beginPath()
      ctx.moveTo(x, padT)
      ctx.lineTo(x, padT + plotH)
      ctx.stroke()
      if (m === 1 || m === 2 || m === 5) {
        ctx.fillStyle = pal.muted
        ctx.textAlign = "center"
        ctx.textBaseline = "top"
        ctx.fillText(fmtLogTick(v), x, padT + plotH + 3)
      }
    }
  }

  if (yLog) {
    const minExpY = Math.round(Math.log10(yLo))
    const maxExpY = Math.round(Math.log10(yHi))
    for (let e = minExpY; e <= maxExpY; e++) {
      const v = 10 ** e
      const y = yOf(v)
      ctx.strokeStyle = pal.frame
      ctx.lineWidth = 0.75
      ctx.beginPath()
      ctx.moveTo(padL, y)
      ctx.lineTo(padL + plotW, y)
      ctx.stroke()
      ctx.fillStyle = pal.muted
      ctx.textAlign = "right"
      ctx.textBaseline = "middle"
      ctx.fillText(fmtLogTick(v), padL - 4, y)
    }
  } else {
    for (let i = 0; i <= 4; i++) {
      const v = yLo + ((yHi - yLo) * i) / 4
      const y = yOf(v)
      ctx.strokeStyle = pal.grid
      ctx.lineWidth = 0.75
      ctx.beginPath()
      ctx.moveTo(padL, y)
      ctx.lineTo(padL + plotW, y)
      ctx.stroke()
      ctx.fillStyle = pal.muted
      ctx.textAlign = "right"
      ctx.textBaseline = "middle"
      ctx.fillText(formatPlain(v), padL - 4, y)
    }
  }

  ctx.save()
  ctx.beginPath()
  ctx.rect(padL, padT, plotW, plotH)
  ctx.clip()
  for (const curve of p.curves) {
    ctx.strokeStyle = curveColor(pal, curve.color)
    ctx.lineWidth = curve.width
    ctx.beginPath()
    let started = false
    for (let i = 0; i < p.x.length && i < curve.values.length; i++) {
      const xv = p.x[i] ?? 0
      const yv = curve.values[i] ?? 0
      if (xv < xMin || xv > xMax || !Number.isFinite(yv) || (yLog && yv <= 0)) {
        started = false
        continue
      }
      const x = xOf(xv)
      const y = yOf(yv)
      if (!started) {
        ctx.moveTo(x, y)
        started = true
      } else {
        ctx.lineTo(x, y)
      }
    }
    ctx.stroke()
  }

  if (p.marker && p.marker.x >= xMin && p.marker.x <= xMax) {
    const mx = xOf(p.marker.x)
    const right = mx > padL + plotW * 0.75
    ctx.strokeStyle = pal.peak
    ctx.setLineDash([4, 3])
    ctx.lineWidth = 1.2
    ctx.beginPath()
    ctx.moveTo(mx, padT)
    ctx.lineTo(mx, padT + plotH)
    ctx.stroke()
    ctx.setLineDash([])
    ctx.fillStyle = pal.peak
    ctx.font = chartFont(fonts, "micro", CHART_MONO, 600)
    ctx.textAlign = right ? "right" : "left"
    ctx.textBaseline = "top"
    ctx.fillText(p.marker.label, mx + (right ? -4 : 4), padT + 4)
  }
  ctx.restore()

  let lx = padL + 8
  const ly = padT + plotH - 12
  ctx.font = chartFont(fonts, "micro", CHART_SANS)
  ctx.textAlign = "left"
  ctx.textBaseline = "middle"
  for (const curve of p.curves) {
    ctx.strokeStyle = curveColor(pal, curve.color)
    ctx.lineWidth = curve.width + 0.5
    ctx.beginPath()
    ctx.moveTo(lx, ly)
    ctx.lineTo(lx + 14, ly)
    ctx.stroke()
    ctx.fillStyle = pal.text
    ctx.fillText(curve.label, lx + 18, ly)
    lx += 24 + ctx.measureText(curve.label).width
  }

  ctx.strokeStyle = pal.frame
  ctx.lineWidth = 1
  ctx.strokeRect(padL, padT, plotW, plotH)

  ctx.fillStyle = pal.muted
  ctx.font = chartFont(fonts, "micro", CHART_SANS)
  ctx.textAlign = "center"
  ctx.textBaseline = "bottom"
  ctx.fillText(p.xLabel, padL + plotW * 0.5, h - 2)
  drawRotatedLabel(ctx, p.yLabel, padT + plotH * 0.5, pal, fonts)
}

/** Husid's cumulative normalised Arias energy (0–100 %) with D₅₋₉₅ shaded. */
function drawHusid(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  p: HusidPanel,
  pal: AnalysisPalette,
  fonts: ChartFonts
) {
  const padL = 48
  const padR = 14
  const padT = 22
  const padB = 26
  const plotW = Math.max(1, w - padL - padR)
  const plotH = Math.max(1, h - padT - padB)
  const dur = Math.max(p.durationS, 1e-3)
  const xOf = (t: number) => padL + (t / dur) * plotW
  const yOf = (pct: number) =>
    padT + plotH - (Math.min(Math.max(pct, 0), 100) / 100) * plotH

  ctx.fillStyle = pal.panel
  ctx.fillRect(0, 0, w, h)

  ctx.font = chartFont(fonts, "sm", CHART_SANS, 600)
  ctx.fillStyle = pal.text
  ctx.textAlign = "left"
  ctx.textBaseline = "bottom"
  ctx.fillText(p.title, padL, padT - 5)

  if (p.t95 > p.t5) {
    ctx.fillStyle = pal.window
    ctx.fillRect(xOf(p.t5), padT, xOf(p.t95) - xOf(p.t5), plotH)
  }

  for (const pct of [5, 50, 75, 95, 100]) {
    const y = yOf(pct)
    ctx.strokeStyle = pal.grid
    ctx.lineWidth = 0.7
    ctx.beginPath()
    ctx.moveTo(padL, y)
    ctx.lineTo(padL + plotW, y)
    ctx.stroke()
    ctx.font = chartFont(fonts, "micro", CHART_MONO)
    ctx.fillStyle = pal.muted
    ctx.textAlign = "right"
    ctx.textBaseline = "middle"
    ctx.fillText(`${pct}%`, padL - 4, y)
  }

  for (const [tv, label] of [
    [p.t5, "5%"],
    [p.t75, "75%"],
    [p.t95, "95%"],
  ] as const) {
    if (tv <= 0) {
      continue
    }
    const x = xOf(tv)
    ctx.strokeStyle = pal.reference
    ctx.setLineDash([3, 3])
    ctx.lineWidth = 1
    ctx.beginPath()
    ctx.moveTo(x, padT)
    ctx.lineTo(x, padT + plotH)
    ctx.stroke()
    ctx.setLineDash([])
    ctx.fillStyle = pal.reference
    ctx.font = chartFont(fonts, "micro", CHART_MONO)
    ctx.textAlign = "center"
    ctx.textBaseline = "top"
    ctx.fillText(label, x, padT + 3)
  }

  if (p.values.length > 1) {
    ctx.strokeStyle = pal.wave
    ctx.lineWidth = 1.6
    ctx.beginPath()
    for (let i = 0; i < p.values.length; i++) {
      const x = xOf(p.t_s[i] ?? 0)
      const y = yOf(p.values[i] ?? 0)
      if (i === 0) {
        ctx.moveTo(x, y)
      } else {
        ctx.lineTo(x, y)
      }
    }
    ctx.stroke()
  }

  ctx.strokeStyle = pal.frame
  ctx.lineWidth = 1
  ctx.strokeRect(padL, padT, plotW, plotH)

  ctx.fillStyle = pal.muted
  ctx.font = chartFont(fonts, "micro", CHART_MONO)
  ctx.textAlign = "center"
  ctx.textBaseline = "top"
  for (let i = 0; i <= 4; i++) {
    const t = (dur * i) / 4
    ctx.fillText(`${t.toFixed(0)}s`, xOf(t), padT + plotH + 4)
  }
}

/** The LPGM Sva curve over the class 1–4 bands. */
function drawLpgm(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  p: LpgmPanel,
  pal: AnalysisPalette,
  fonts: ChartFonts
) {
  const padL = 50
  const padR = 34
  const padT = 22
  const padB = 28
  const plotW = Math.max(1, w - padL - padR)
  const plotH = Math.max(1, h - padT - padB)
  const ymax = p.yMax
  const xOf = (period: number) =>
    padL + ((period - p.pMin) / (p.pMax - p.pMin)) * plotW
  const yOf = (v: number) => padT + plotH - (Math.min(v, ymax) / ymax) * plotH

  ctx.fillStyle = pal.panel
  ctx.fillRect(0, 0, w, h)

  ctx.font = chartFont(fonts, "sm", CHART_SANS, 600)
  ctx.fillStyle = pal.text
  ctx.textAlign = "left"
  ctx.textBaseline = "bottom"
  ctx.fillText(p.title, padL, padT - 5)

  for (const tier of p.tiers) {
    const lo = Math.min(tier.lo, ymax)
    const hi = Math.min(tier.hi, ymax)
    if (hi <= lo) {
      continue
    }
    if (tier.style) {
      ctx.fillStyle = bandTint(tier.style, pal)
      ctx.fillRect(padL, yOf(hi), plotW, yOf(lo) - yOf(hi))
    }
    if (yOf(lo) - yOf(hi) >= 12) {
      ctx.fillStyle = pal.muted
      ctx.font = chartFont(fonts, "micro", CHART_SANS)
      ctx.textAlign = "left"
      ctx.textBaseline = "middle"
      ctx.fillText(tier.label, padL + plotW + 4, (yOf(lo) + yOf(hi)) * 0.5)
    }
  }

  for (let i = 0; i <= 4; i++) {
    const v = (ymax * i) / 4
    const y = yOf(v)
    ctx.strokeStyle = pal.grid
    ctx.lineWidth = 0.7
    ctx.beginPath()
    ctx.moveTo(padL, y)
    ctx.lineTo(padL + plotW, y)
    ctx.stroke()
    ctx.fillStyle = pal.muted
    ctx.font = chartFont(fonts, "micro", CHART_MONO)
    ctx.textAlign = "right"
    ctx.textBaseline = "middle"
    ctx.fillText(formatPlain(v), padL - 4, y)
  }

  if (p.periods.length > 1) {
    ctx.strokeStyle = pal.wave
    ctx.lineWidth = 2
    ctx.beginPath()
    for (let i = 0; i < p.periods.length; i++) {
      const x = xOf(p.periods[i] ?? p.pMin)
      const y = yOf(p.sva[i] ?? 0)
      if (i === 0) {
        ctx.moveTo(x, y)
      } else {
        ctx.lineTo(x, y)
      }
    }
    ctx.stroke()
  }

  ctx.strokeStyle = pal.frame
  ctx.lineWidth = 1
  ctx.strokeRect(padL, padT, plotW, plotH)

  ctx.fillStyle = pal.muted
  ctx.font = chartFont(fonts, "micro", CHART_MONO)
  ctx.textAlign = "center"
  ctx.textBaseline = "top"
  for (const period of p.xTicks) {
    ctx.fillText(`${period}s`, xOf(period), padT + plotH + 4)
  }
}

/**
 * Draws `panel` into the `w`×`h` box at the context's origin: the one
 * drawing of each analysis chart, for the window and the share image.
 */
export function drawChartPanel(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  panel: ChartPanel,
  pal: AnalysisPalette,
  fonts: ChartFonts
) {
  switch (panel.kind) {
    case "triaxial":
      drawTriaxial(ctx, w, h, panel, pal, fonts)
      return
    case "amplitude":
      drawAmplitude(ctx, w, h, panel, pal, fonts)
      return
    case "spectrum":
      drawSpectrum(ctx, w, h, panel, pal, fonts)
      return
    case "husid":
      drawHusid(ctx, w, h, panel, pal, fonts)
      return
    case "lpgm":
      drawLpgm(ctx, w, h, panel, pal, fonts)
      return
  }
}

function setupCanvas(canvas: HTMLCanvasElement): {
  ctx: CanvasRenderingContext2D
  w: number
  h: number
} | null {
  const rect = canvas.getBoundingClientRect()
  if (rect.width < 10 || rect.height < 10) {
    return null
  }
  const dpr = window.devicePixelRatio || 1
  const pw = Math.round(rect.width * dpr)
  const ph = Math.round(rect.height * dpr)
  if (canvas.width !== pw || canvas.height !== ph) {
    canvas.width = pw
    canvas.height = ph
  }
  const ctx = canvas.getContext("2d")
  if (!ctx) {
    return null
  }
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0)
  ctx.clearRect(0, 0, rect.width, rect.height)
  return { ctx, w: rect.width, h: rect.height }
}

/**
 * One analysis chart in the window: the panel drawn at the canvas's size
 * with the page's theme and density, again on resize.
 */
export function AnalysisChart({
  panel,
  dark,
  className,
}: {
  panel: ChartPanel
  dark: boolean
  /** The canvas's height class. */
  className: string
}) {
  const ref = useRef<HTMLCanvasElement | null>(null)
  const draw = useCallback(() => {
    const canvas = ref.current
    if (!canvas) {
      return
    }
    const g = setupCanvas(canvas)
    if (!g) {
      return
    }
    drawChartPanel(
      g.ctx,
      g.w,
      g.h,
      panel,
      analysisPalette(dark ? "dark" : "light"),
      WINDOW_FONTS
    )
  }, [panel, dark])

  useEffect(() => {
    draw()
    const el = ref.current
    if (!el) {
      return undefined
    }
    const ro = new ResizeObserver(() => draw())
    ro.observe(el)
    return () => ro.disconnect()
  }, [draw])

  return (
    <canvas
      ref={ref}
      data-analysis-chart={panel.id}
      className={cn("block w-full", className)}
    />
  )
}
