import { useEffect, useRef } from "react"

import { localClock } from "@/event/format.ts"
import { token, tokenCss, type ThemeName } from "@/lib/tokens.ts"
import { canvasFont } from "@/lib/uiFont.ts"

/**
 * The charts' label faces. Sizes are the page's semantic ones
 * (`canvasFont`, `--ui-font-*`), read at each draw, so they follow the
 * density.
 */
const CHART_MONO = "ui-monospace, SFMono-Regular, monospace"
const CHART_SANS = "system-ui, sans-serif"

/**
 * The NS / EW / UD component colours, one set per theme: the Okabe–Ito
 * colour-blind-safe orange / bluish green / blue, chosen so that no
 * component is red (red is `--danger`, errors only). Each is at least 4:1
 * on the charts' `--panel` and on the share image's plot
 * (`src/lib/contrast.test.ts`). The share image draws the same set.
 */
export const COMPONENT_COLORS = {
  dark: { ns: "#e69f00", ew: "#009e73", ud: "#56b4e9" },
  light: { ns: "#a36200", ew: "#00805c", ud: "#0072b2" },
} as const satisfies Record<ThemeName, { ns: string; ew: string; ud: string }>

/** CWA intensity levels 0–7 as plot-band tints, dark theme (the scale's hues). */
const INTENSITY_BAND_COLORS_DARK = [
  "rgba(148,163,184,0.06)",
  "rgba(96,165,250,0.10)",
  "rgba(59,130,246,0.14)",
  "rgba(34,197,94,0.14)",
  "rgba(250,204,21,0.16)",
  "rgba(251,146,60,0.18)",
  "rgba(249,115,22,0.20)",
  "rgba(239,68,68,0.20)",
  "rgba(220,38,38,0.24)",
  "rgba(192,132,252,0.24)",
]

/** CWA intensity levels 0–7 as plot-band tints, light theme (the scale's hues). */
const INTENSITY_BAND_COLORS_LIGHT = [
  "#f0f0f0",
  "#e8eef6",
  "#dce9f7",
  "#e3f2e3",
  "#fff4cc",
  "#ffe6cc",
  "#ffd9cc",
  "#ffcccc",
  "#f2cccc",
  "#ecd6f2",
]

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

function niceMax(v: number): number {
  if (!Number.isFinite(v) || v <= 0) {
    return 1
  }
  const exp = Math.floor(Math.log10(v))
  const mag = 10 ** exp
  const norm = v / mag
  const step =
    norm <= 1.2 ? 1.2 : norm <= 2 ? 2 : norm <= 2.5 ? 2.5 : norm <= 5 ? 5 : 10
  return step * mag
}

function fmtVal(v: number): string {
  const a = Math.abs(v)
  if (a === 0) {
    return "0"
  }
  if (a >= 100) {
    return v.toFixed(0)
  }
  if (a >= 10) {
    return v.toFixed(1)
  }
  if (a >= 1) {
    return v.toFixed(2)
  }
  if (a >= 0.01) {
    return v.toFixed(3)
  }
  return v.toExponential(1)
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

/**
 * The charts' colours from the page's tokens: the panel they sit on, text,
 * the waveform ink, grid lines from the muted token. The peak and a marker
 * are the accent (the value picked out), reference lines muted.
 */
function themeColors(dark: boolean) {
  const theme: ThemeName = dark ? "dark" : "light"
  return {
    bg: token(theme, "--panel"),
    grid: tokenCss(theme, "--muted-foreground", 0.2),
    border: tokenCss(theme, "--muted-foreground", 0.4),
    text: token(theme, "--foreground"),
    muted: token(theme, "--muted-foreground"),
    wave: token(theme, "--trace"),
    zero: tokenCss(theme, "--muted-foreground", 0.45),
    ns: COMPONENT_COLORS[theme].ns,
    ew: COMPONENT_COLORS[theme].ew,
    ud: COMPONENT_COLORS[theme].ud,
    horizon: token(theme, "--foreground"),
    peak: token(theme, "--accent"),
    halo: token(theme, "--background"),
    reference: token(theme, "--muted-foreground"),
    bands: dark ? INTENSITY_BAND_COLORS_DARK : INTENSITY_BAND_COLORS_LIGHT,
  }
}

function useRedraw(
  canvasRef: React.RefObject<HTMLCanvasElement | null>,
  draw: () => void
) {
  useEffect(() => {
    draw()
    const el = canvasRef.current
    if (!el) {
      return undefined
    }
    const ro = new ResizeObserver(() => draw())
    ro.observe(el)
    return () => ro.disconnect()
  }, [canvasRef, draw])
}

/** 3 stacked waveform strips (NS / EW / UD) with shared symmetric Y-scale (`analysis.jpg` style). */
export function TriaxialWaveformCanvas({
  title,
  unit,
  series,
  startEpoch,
  durationS,
  tzOffsetSeconds,
  dark,
  showTopTicks = false,
}: {
  title: string
  unit: string
  series: { t_s: number[]; ns: number[]; ew: number[]; ud: number[] }
  startEpoch: number
  durationS: number
  tzOffsetSeconds: number
  dark: boolean
  showTopTicks?: boolean
}) {
  const ref = useRef<HTMLCanvasElement | null>(null)
  useRedraw(ref, () => {
    const canvas = ref.current
    if (!canvas) {
      return
    }
    const g = setupCanvas(canvas)
    if (!g) {
      return
    }
    const { ctx, w, h } = g
    const c = themeColors(dark)
    const padL = 56
    const padR = 12
    const padT = showTopTicks ? 22 : 8
    const padB = 8
    const plotW = Math.max(1, w - padL - padR)
    const plotH = Math.max(1, h - padT - padB)
    const rowH = plotH / 3
    const dur = Math.max(durationS, 1e-3)

    let peak = 0
    for (const arr of [series.ns, series.ew, series.ud]) {
      for (const v of arr) {
        const a = Math.abs(v)
        if (a > peak) {
          peak = a
        }
      }
    }
    const ylim = niceMax(peak * 1.1)

    ctx.fillStyle = c.bg
    ctx.fillRect(0, 0, w, h)

    // Top clock ticks
    if (showTopTicks) {
      ctx.font = canvasFont("micro", CHART_MONO)
      ctx.fillStyle = c.muted
      ctx.textAlign = "center"
      ctx.textBaseline = "bottom"
      const nTicks = Math.max(3, Math.min(6, Math.floor(plotW / 95)))
      for (let i = 0; i <= nTicks; i++) {
        const frac = i / nTicks
        const x = padL + frac * plotW
        const label = localClock(startEpoch + frac * dur, tzOffsetSeconds)
        ctx.fillText(label, x, padT - 4)
      }
    }

    const rows: [string, number[], string][] = [
      [`${title} NS`, series.ns, c.ns],
      ["EW", series.ew, c.ew],
      ["UD", series.ud, c.ud],
    ]

    for (let r = 0; r < 3; r++) {
      const [label, data, accent] = rows[r]!
      const yTop = padT + r * rowH
      const yMid = yTop + rowH * 0.5

      ctx.strokeStyle = c.border
      ctx.lineWidth = 1
      ctx.strokeRect(padL, yTop, plotW, rowH)

      // Zero line
      ctx.strokeStyle = c.zero
      ctx.beginPath()
      ctx.moveTo(padL, yMid)
      ctx.lineTo(padL + plotW, yMid)
      ctx.stroke()

      // Waveform
      if (data.length > 1) {
        ctx.save()
        ctx.beginPath()
        ctx.rect(padL, yTop, plotW, rowH)
        ctx.clip()
        ctx.strokeStyle = c.wave
        ctx.lineWidth = 1
        ctx.beginPath()
        for (let i = 0; i < data.length; i++) {
          const x = padL + ((series.t_s[i] ?? 0) / dur) * plotW
          const y = yMid - (data[i]! / ylim) * (rowH * 0.46)
          if (i === 0) {
            ctx.moveTo(x, y)
          } else {
            ctx.lineTo(x, y)
          }
        }
        ctx.stroke()
        ctx.restore()
      }

      // Y ticks
      ctx.font = canvasFont("micro", CHART_MONO)
      ctx.fillStyle = c.muted
      ctx.textAlign = "right"
      ctx.textBaseline = "top"
      ctx.fillText(fmtVal(ylim), padL - 4, yTop + 2)
      ctx.textBaseline = "middle"
      ctx.fillText("0", padL - 4, yMid)
      ctx.textBaseline = "bottom"
      ctx.fillText(fmtVal(-ylim), padL - 4, yTop + rowH - 2)

      // Channel label badge
      ctx.textAlign = "left"
      ctx.textBaseline = "top"
      ctx.fillStyle = accent
      ctx.fillRect(padL + 5, yTop + 5, 3, 10)
      ctx.fillStyle = c.text
      ctx.font = canvasFont("micro", CHART_SANS, 600)
      ctx.fillText(label, padL + 11, yTop + 4)

      if (r === 1) {
        ctx.save()
        ctx.translate(11, yMid)
        ctx.rotate(-Math.PI / 2)
        ctx.textAlign = "center"
        ctx.textBaseline = "middle"
        ctx.fillStyle = c.muted
        ctx.font = canvasFont("micro", CHART_SANS)
        ctx.fillText(unit, 0, 0)
        ctx.restore()
      }
    }
  })

  return <canvas ref={ref} className="block h-[168px] w-full" />
}

export interface TierBand {
  lo: number
  hi: number
  label: string
  colorIdx: number
}

/** Single scalar time series with CWA/JMA intensity tier bands and peak marker. */
export function AmplitudeBandCanvas({
  title,
  peakLabel,
  unit,
  series,
  durationS,
  startEpoch,
  tzOffsetSeconds,
  bands,
  fixedYMax,
  dark,
  showBottomTicks = false,
  note,
}: {
  title: string
  peakLabel: string
  unit: string
  series: { t_s: number[]; values: number[] }
  durationS: number
  startEpoch: number
  tzOffsetSeconds: number
  bands: readonly TierBand[]
  fixedYMax?: number
  dark: boolean
  showBottomTicks?: boolean
  note?: string
}) {
  const ref = useRef<HTMLCanvasElement | null>(null)
  useRedraw(ref, () => {
    const canvas = ref.current
    if (!canvas) {
      return
    }
    const g = setupCanvas(canvas)
    if (!g) {
      return
    }
    const { ctx, w, h } = g
    const c = themeColors(dark)
    const padL = 56
    const padR = 36
    const padT = 20
    const padB = showBottomTicks ? 22 : 8
    const plotW = Math.max(1, w - padL - padR)
    const plotH = Math.max(1, h - padT - padB)
    const dur = Math.max(durationS, 1e-3)

    let peakVal = 0
    let peakIdx = 0
    for (let i = 0; i < series.values.length; i++) {
      if (series.values[i]! > peakVal) {
        peakVal = series.values[i]!
        peakIdx = i
      }
    }
    const ymax = fixedYMax ?? niceMax(Math.max(peakVal, 1e-4) * 1.15)
    const yOf = (v: number) =>
      padT + plotH - (Math.min(Math.max(v, 0), ymax) / ymax) * plotH

    ctx.fillStyle = c.bg
    ctx.fillRect(0, 0, w, h)

    // Header
    ctx.font = canvasFont("sm", CHART_SANS, 600)
    ctx.fillStyle = c.text
    ctx.textAlign = "left"
    ctx.textBaseline = "bottom"
    ctx.fillText(title, padL, padT - 4)

    ctx.font = canvasFont("sm", CHART_MONO, 600)
    ctx.fillStyle = c.peak
    ctx.textAlign = "right"
    ctx.fillText(peakLabel, padL + plotW, padT - 4)

    // Tier bands
    for (const band of bands) {
      const lo = Math.max(band.lo, 0)
      const hi = Math.min(band.hi, ymax)
      if (hi <= lo) {
        continue
      }
      const y1 = yOf(hi)
      const y2 = yOf(lo)
      if (band.colorIdx >= 0 && band.colorIdx < c.bands.length) {
        ctx.fillStyle = c.bands[band.colorIdx]!
        ctx.fillRect(padL, y1, plotW, y2 - y1)
      }
      if (y2 - y1 >= 12 && band.label) {
        ctx.font = canvasFont("micro", CHART_SANS)
        ctx.fillStyle = c.muted
        ctx.textAlign = "left"
        ctx.textBaseline = "middle"
        ctx.fillText(band.label, padL + plotW + 4, (y1 + y2) * 0.5)
      }
    }

    // Horizontal grid + Y ticks
    const ySteps = fixedYMax ? Math.round(fixedYMax) : 4
    ctx.font = canvasFont("micro", CHART_MONO)
    ctx.textAlign = "right"
    ctx.textBaseline = "middle"
    for (let i = 0; i <= ySteps; i++) {
      const v = (ymax * i) / ySteps
      const y = yOf(v)
      ctx.strokeStyle = c.grid
      ctx.lineWidth = 0.75
      ctx.beginPath()
      ctx.moveTo(padL, y)
      ctx.lineTo(padL + plotW, y)
      ctx.stroke()
      ctx.fillStyle = c.muted
      ctx.fillText(fixedYMax ? String(i) : fmtVal(v), padL - 4, y)
    }

    // Fill + line
    if (series.values.length > 1) {
      ctx.save()
      ctx.beginPath()
      ctx.rect(padL, padT, plotW, plotH)
      ctx.clip()

      ctx.beginPath()
      ctx.moveTo(padL, padT + plotH)
      for (let i = 0; i < series.values.length; i++) {
        const x = padL + ((series.t_s[i] ?? 0) / dur) * plotW
        const y = yOf(series.values[i]!)
        ctx.lineTo(x, y)
      }
      ctx.lineTo(padL + plotW, padT + plotH)
      ctx.closePath()
      ctx.fillStyle = dark ? "rgba(226,232,240,0.12)" : "rgba(15,23,42,0.10)"
      ctx.fill()

      ctx.beginPath()
      for (let i = 0; i < series.values.length; i++) {
        const x = padL + ((series.t_s[i] ?? 0) / dur) * plotW
        const y = yOf(series.values[i]!)
        if (i === 0) {
          ctx.moveTo(x, y)
        } else {
          ctx.lineTo(x, y)
        }
      }
      ctx.strokeStyle = c.wave
      ctx.lineWidth = 1.2
      ctx.stroke()

      if (!fixedYMax && peakVal > 0) {
        const px = padL + ((series.t_s[peakIdx] ?? 0) / dur) * plotW
        const py = yOf(peakVal)
        ctx.beginPath()
        ctx.arc(px, py, 3.8, 0, Math.PI * 2)
        ctx.fillStyle = c.peak
        ctx.fill()
        ctx.strokeStyle = c.halo
        ctx.lineWidth = 1.2
        ctx.stroke()
      }
      ctx.restore()
    }

    // Note badge
    if (note) {
      ctx.font = canvasFont("micro", CHART_SANS)
      ctx.fillStyle = c.muted
      ctx.textAlign = "left"
      ctx.textBaseline = "top"
      ctx.fillText(note, padL + 6, padT + 4)
    }

    // Border
    ctx.strokeStyle = c.border
    ctx.lineWidth = 1
    ctx.strokeRect(padL, padT, plotW, plotH)

    // Y unit
    ctx.save()
    ctx.translate(11, padT + plotH * 0.5)
    ctx.rotate(-Math.PI / 2)
    ctx.textAlign = "center"
    ctx.textBaseline = "middle"
    ctx.fillStyle = c.muted
    ctx.font = canvasFont("micro", CHART_SANS)
    ctx.fillText(unit, 0, 0)
    ctx.restore()

    if (showBottomTicks) {
      ctx.font = canvasFont("micro", CHART_MONO)
      ctx.fillStyle = c.muted
      ctx.textAlign = "center"
      ctx.textBaseline = "top"
      const nTicks = Math.max(3, Math.min(6, Math.floor(plotW / 95)))
      for (let i = 0; i <= nTicks; i++) {
        const frac = i / nTicks
        const x = padL + frac * plotW
        ctx.fillText(
          localClock(startEpoch + frac * dur, tzOffsetSeconds),
          x,
          padT + plotH + 4
        )
      }
    }
  })

  return <canvas ref={ref} className="block h-[116px] w-full" />
}

export interface LogCurve {
  label: string
  values: number[]
  color: string
  width?: number
}

/** Log-log chart for Fourier Amplitude Spectrum, Response Spectra (Sv/Sa), and HVSR. */
export function LogSpectrumCanvas({
  title,
  subtitle,
  xLabel,
  yLabel,
  xValues,
  curves,
  xMin,
  xMax,
  yLog = true,
  markerX,
  markerLabel,
  dark,
  heightClass = "h-[240px]",
}: {
  title: string
  subtitle?: string
  xLabel: string
  yLabel: string
  xValues: number[]
  curves: readonly LogCurve[]
  xMin: number
  xMax: number
  yLog?: boolean
  markerX?: number | null
  markerLabel?: string
  dark: boolean
  heightClass?: string
}) {
  const ref = useRef<HTMLCanvasElement | null>(null)
  useRedraw(ref, () => {
    const canvas = ref.current
    if (!canvas) {
      return
    }
    const g = setupCanvas(canvas)
    if (!g) {
      return
    }
    const { ctx, w, h } = g
    const c = themeColors(dark)
    const padL = 56
    const padR = 14
    const padT = 24
    const padB = 34
    const plotW = Math.max(1, w - padL - padR)
    const plotH = Math.max(1, h - padT - padB)

    ctx.fillStyle = c.bg
    ctx.fillRect(0, 0, w, h)

    // Title
    ctx.font = canvasFont("ui", CHART_SANS, 600)
    ctx.fillStyle = c.text
    ctx.textAlign = "left"
    ctx.textBaseline = "bottom"
    ctx.fillText(title, padL, padT - 6)
    if (subtitle) {
      ctx.font = canvasFont("micro", CHART_MONO)
      ctx.fillStyle = c.muted
      ctx.textAlign = "right"
      ctx.fillText(subtitle, padL + plotW, padT - 6)
    }

    let yLo = Infinity
    let yHi = -Infinity
    for (const curve of curves) {
      for (const v of curve.values) {
        if (Number.isFinite(v) && (yLog ? v > 0 : v >= 0)) {
          if (v < yLo) {
            yLo = v
          }
          if (v > yHi) {
            yHi = v
          }
        }
      }
    }
    if (!Number.isFinite(yLo) || !Number.isFinite(yHi) || yHi <= 0) {
      yLo = yLog ? 1e-3 : 0
      yHi = 1
    } else if (yLog) {
      yLo = 10 ** Math.floor(Math.log10(Math.max(yLo, yHi * 1e-5)))
      yHi = 10 ** Math.ceil(Math.log10(yHi * 1.15))
      if (yHi <= yLo) {
        yHi = yLo * 10
      }
    } else {
      yLo = 0
      yHi = niceMax(yHi * 1.15)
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

    // X log grid
    const minExpX = Math.floor(logX0)
    const maxExpX = Math.ceil(logX1)
    ctx.font = canvasFont("micro", CHART_MONO)
    for (let e = minExpX; e <= maxExpX; e++) {
      for (let m = 1; m < 10; m++) {
        const v = m * 10 ** e
        if (v < xMin * 0.999 || v > xMax * 1.001) {
          continue
        }
        const x = xOf(v)
        ctx.strokeStyle = m === 1 ? c.border : c.grid
        ctx.lineWidth = m === 1 ? 0.8 : 0.45
        ctx.beginPath()
        ctx.moveTo(x, padT)
        ctx.lineTo(x, padT + plotH)
        ctx.stroke()
        if (m === 1 || m === 2 || m === 5) {
          ctx.fillStyle = c.muted
          ctx.textAlign = "center"
          ctx.textBaseline = "top"
          ctx.fillText(fmtLogTick(v), x, padT + plotH + 3)
        }
      }
    }

    // Y grid
    if (yLog) {
      const minExpY = Math.round(Math.log10(yLo))
      const maxExpY = Math.round(Math.log10(yHi))
      for (let e = minExpY; e <= maxExpY; e++) {
        const v = 10 ** e
        const y = yOf(v)
        ctx.strokeStyle = c.border
        ctx.lineWidth = 0.75
        ctx.beginPath()
        ctx.moveTo(padL, y)
        ctx.lineTo(padL + plotW, y)
        ctx.stroke()
        ctx.fillStyle = c.muted
        ctx.textAlign = "right"
        ctx.textBaseline = "middle"
        ctx.fillText(fmtLogTick(v), padL - 4, y)
      }
    } else {
      for (let i = 0; i <= 4; i++) {
        const v = (yHi * i) / 4
        const y = yOf(v)
        ctx.strokeStyle = c.grid
        ctx.lineWidth = 0.75
        ctx.beginPath()
        ctx.moveTo(padL, y)
        ctx.lineTo(padL + plotW, y)
        ctx.stroke()
        ctx.fillStyle = c.muted
        ctx.textAlign = "right"
        ctx.textBaseline = "middle"
        ctx.fillText(fmtVal(v), padL - 4, y)
      }
    }

    // Curves
    ctx.save()
    ctx.beginPath()
    ctx.rect(padL, padT, plotW, plotH)
    ctx.clip()
    for (const curve of curves) {
      ctx.strokeStyle = curve.color
      ctx.lineWidth = curve.width ?? 1.25
      ctx.beginPath()
      let started = false
      for (let i = 0; i < xValues.length && i < curve.values.length; i++) {
        const xv = xValues[i]!
        const yv = curve.values[i]!
        if (
          xv < xMin ||
          xv > xMax ||
          !Number.isFinite(yv) ||
          (yLog && yv <= 0)
        ) {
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

    if (markerX && markerX >= xMin && markerX <= xMax) {
      const mx = xOf(markerX)
      ctx.strokeStyle = c.peak
      ctx.setLineDash([4, 3])
      ctx.lineWidth = 1.2
      ctx.beginPath()
      ctx.moveTo(mx, padT)
      ctx.lineTo(mx, padT + plotH)
      ctx.stroke()
      ctx.setLineDash([])
      if (markerLabel) {
        ctx.fillStyle = c.peak
        ctx.font = canvasFont("micro", CHART_MONO, 600)
        ctx.textAlign = mx > padL + plotW * 0.75 ? "right" : "left"
        ctx.textBaseline = "top"
        ctx.fillText(
          markerLabel,
          mx + (mx > padL + plotW * 0.75 ? -4 : 4),
          padT + 4
        )
      }
    }
    ctx.restore()

    // Legend inside bottom-left
    let lx = padL + 8
    const ly = padT + plotH - 12
    ctx.font = canvasFont("micro", CHART_SANS)
    ctx.textAlign = "left"
    ctx.textBaseline = "middle"
    for (const curve of curves) {
      ctx.strokeStyle = curve.color
      ctx.lineWidth = (curve.width ?? 1.25) + 0.5
      ctx.beginPath()
      ctx.moveTo(lx, ly)
      ctx.lineTo(lx + 14, ly)
      ctx.stroke()
      ctx.fillStyle = c.text
      ctx.fillText(curve.label, lx + 18, ly)
      lx += 24 + ctx.measureText(curve.label).width
    }

    ctx.strokeStyle = c.border
    ctx.lineWidth = 1
    ctx.strokeRect(padL, padT, plotW, plotH)

    // Axis titles
    ctx.fillStyle = c.muted
    ctx.font = canvasFont("micro", CHART_SANS)
    ctx.textAlign = "center"
    ctx.textBaseline = "bottom"
    ctx.fillText(xLabel, padL + plotW * 0.5, h - 2)

    ctx.save()
    ctx.translate(11, padT + plotH * 0.5)
    ctx.rotate(-Math.PI / 2)
    ctx.textAlign = "center"
    ctx.textBaseline = "middle"
    ctx.fillText(yLabel, 0, 0)
    ctx.restore()
  })

  return <canvas ref={ref} className={`block w-full ${heightClass}`} />
}

/** Husid cumulative normalized Arias energy plot (0–100%) with D_5-95 window shaded. */
export function HusidCanvas({
  title,
  series,
  durationS,
  t5,
  t75,
  t95,
  dark,
}: {
  title: string
  series: { t_s: number[]; values: number[] }
  durationS: number
  t5: number
  t75: number
  t95: number
  dark: boolean
}) {
  const ref = useRef<HTMLCanvasElement | null>(null)
  useRedraw(ref, () => {
    const canvas = ref.current
    if (!canvas) {
      return
    }
    const g = setupCanvas(canvas)
    if (!g) {
      return
    }
    const { ctx, w, h } = g
    const c = themeColors(dark)
    const padL = 48
    const padR = 14
    const padT = 22
    const padB = 26
    const plotW = Math.max(1, w - padL - padR)
    const plotH = Math.max(1, h - padT - padB)
    const dur = Math.max(durationS, 1e-3)
    const xOf = (t: number) => padL + (t / dur) * plotW
    const yOf = (p: number) =>
      padT + plotH - (Math.min(Math.max(p, 0), 100) / 100) * plotH

    ctx.fillStyle = c.bg
    ctx.fillRect(0, 0, w, h)

    ctx.font = canvasFont("sm", CHART_SANS, 600)
    ctx.fillStyle = c.text
    ctx.textAlign = "left"
    ctx.textBaseline = "bottom"
    ctx.fillText(title, padL, padT - 5)

    // Shaded D_5-95 band
    if (t95 > t5) {
      ctx.fillStyle = "rgba(245,158,11,0.16)"
      ctx.fillRect(xOf(t5), padT, xOf(t95) - xOf(t5), plotH)
    }

    // Horizontal reference lines (5%, 75%, 95%)
    for (const p of [5, 50, 75, 95, 100]) {
      const y = yOf(p)
      ctx.strokeStyle = c.grid
      ctx.lineWidth = 0.7
      ctx.beginPath()
      ctx.moveTo(padL, y)
      ctx.lineTo(padL + plotW, y)
      ctx.stroke()
      ctx.font = canvasFont("micro", CHART_MONO)
      ctx.fillStyle = c.muted
      ctx.textAlign = "right"
      ctx.textBaseline = "middle"
      ctx.fillText(`${p}%`, padL - 4, y)
    }

    // Vertical markers t5, t75, t95
    for (const [tv, lbl] of [
      [t5, "5%"],
      [t75, "75%"],
      [t95, "95%"],
    ] as const) {
      if (tv <= 0) {
        continue
      }
      const x = xOf(tv)
      ctx.strokeStyle = c.reference
      ctx.setLineDash([3, 3])
      ctx.lineWidth = 1
      ctx.beginPath()
      ctx.moveTo(x, padT)
      ctx.lineTo(x, padT + plotH)
      ctx.stroke()
      ctx.setLineDash([])
      ctx.fillStyle = c.reference
      ctx.font = canvasFont("micro", CHART_MONO)
      ctx.textAlign = "center"
      ctx.textBaseline = "top"
      ctx.fillText(lbl, x, padT + 3)
    }

    // Curve
    if (series.values.length > 1) {
      ctx.strokeStyle = c.wave
      ctx.lineWidth = 1.6
      ctx.beginPath()
      for (let i = 0; i < series.values.length; i++) {
        const x = xOf(series.t_s[i] ?? 0)
        const y = yOf(series.values[i]!)
        if (i === 0) {
          ctx.moveTo(x, y)
        } else {
          ctx.lineTo(x, y)
        }
      }
      ctx.stroke()
    }

    ctx.strokeStyle = c.border
    ctx.lineWidth = 1
    ctx.strokeRect(padL, padT, plotW, plotH)

    ctx.fillStyle = c.muted
    ctx.font = canvasFont("micro", CHART_MONO)
    ctx.textAlign = "center"
    ctx.textBaseline = "top"
    for (let i = 0; i <= 4; i++) {
      const t = (dur * i) / 4
      ctx.fillText(`${t.toFixed(0)}s`, xOf(t), padT + plotH + 4)
    }
  })

  return <canvas ref={ref} className="block h-[220px] w-full" />
}

/** LPGM 1.6–7.8 s Sva curve with JMA LPGM Class 1–4 threshold lines. */
export function LpgmSpectrumCanvas({
  title,
  periods,
  sva,
  dark,
  classLabel,
}: {
  title: string
  periods: number[]
  sva: number[]
  dark: boolean
  /** The label of LPGM class `level` (1–4) on its band. */
  classLabel: (level: number) => string
}) {
  const ref = useRef<HTMLCanvasElement | null>(null)
  useRedraw(ref, () => {
    const canvas = ref.current
    if (!canvas) {
      return
    }
    const g = setupCanvas(canvas)
    if (!g) {
      return
    }
    const { ctx, w, h } = g
    const c = themeColors(dark)
    const padL = 50
    const padR = 34
    const padT = 22
    const padB = 28
    const plotW = Math.max(1, w - padL - padR)
    const plotH = Math.max(1, h - padT - padB)

    ctx.fillStyle = c.bg
    ctx.fillRect(0, 0, w, h)

    ctx.font = canvasFont("sm", CHART_SANS, 600)
    ctx.fillStyle = c.text
    ctx.textAlign = "left"
    ctx.textBaseline = "bottom"
    ctx.fillText(title, padL, padT - 5)

    const peak = sva.reduce((m, v) => Math.max(m, v), 0)
    const ymax = niceMax(Math.max(peak * 1.15, 16))
    const xOf = (p: number) => padL + ((p - 1.6) / (7.8 - 1.6)) * plotW
    const yOf = (v: number) => padT + plotH - (Math.min(v, ymax) / ymax) * plotH

    const lpgmTiers = [
      { lo: 5, hi: 15, level: 1, col: "rgba(96,165,250,0.12)" },
      { lo: 15, hi: 50, level: 2, col: "rgba(250,204,21,0.16)" },
      { lo: 50, hi: 100, level: 3, col: "rgba(249,115,22,0.18)" },
      { lo: 100, hi: 1e6, level: 4, col: "rgba(239,68,68,0.22)" },
    ]
    for (const tier of lpgmTiers) {
      const lo = Math.min(tier.lo, ymax)
      const hi = Math.min(tier.hi, ymax)
      if (hi <= lo) {
        continue
      }
      ctx.fillStyle = tier.col
      ctx.fillRect(padL, yOf(hi), plotW, yOf(lo) - yOf(hi))
      if (yOf(lo) - yOf(hi) >= 12) {
        ctx.fillStyle = c.muted
        ctx.font = canvasFont("micro", CHART_SANS)
        ctx.textAlign = "left"
        ctx.textBaseline = "middle"
        ctx.fillText(
          classLabel(tier.level),
          padL + plotW + 4,
          (yOf(lo) + yOf(hi)) * 0.5
        )
      }
    }

    for (let i = 0; i <= 4; i++) {
      const v = (ymax * i) / 4
      const y = yOf(v)
      ctx.strokeStyle = c.grid
      ctx.lineWidth = 0.7
      ctx.beginPath()
      ctx.moveTo(padL, y)
      ctx.lineTo(padL + plotW, y)
      ctx.stroke()
      ctx.fillStyle = c.muted
      ctx.font = canvasFont("micro", CHART_MONO)
      ctx.textAlign = "right"
      ctx.textBaseline = "middle"
      ctx.fillText(fmtVal(v), padL - 4, y)
    }

    if (periods.length > 1) {
      ctx.strokeStyle = c.wave
      ctx.lineWidth = 2
      ctx.beginPath()
      for (let i = 0; i < periods.length; i++) {
        const x = xOf(periods[i]!)
        const y = yOf(sva[i] ?? 0)
        if (i === 0) {
          ctx.moveTo(x, y)
        } else {
          ctx.lineTo(x, y)
        }
      }
      ctx.stroke()
    }

    ctx.strokeStyle = c.border
    ctx.lineWidth = 1
    ctx.strokeRect(padL, padT, plotW, plotH)

    ctx.fillStyle = c.muted
    ctx.font = canvasFont("micro", CHART_MONO)
    ctx.textAlign = "center"
    ctx.textBaseline = "top"
    for (const p of [2, 3, 4, 5, 6, 7]) {
      ctx.fillText(`${p}s`, xOf(p), padT + plotH + 4)
    }
  })

  return <canvas ref={ref} className="block h-[220px] w-full" />
}
