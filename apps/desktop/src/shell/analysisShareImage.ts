import type {
  ChannelAnalysisReport,
  GroundMotionAnalysis,
  ReportTheme,
} from "@/engine/client.ts"
import { localClock, localStamp } from "@/event/format.ts"
import type { Locale } from "@/i18n/index.ts"
import { fill, translate } from "@/i18n/index.ts"
import { formatSignificant } from "@/lib/significant.ts"
import { COMPONENT_COLORS } from "./AnalysisCharts.tsx"

export const ANALYSIS_SHARE_WIDTH = 2400
export const ANALYSIS_SHARE_HEIGHT = 1760

interface Palette {
  bg: string
  card: string
  cardAlt: string
  plotBg: string
  border: string
  grid: string
  zero: string
  ink: string
  muted: string
  accent: string
  ns: string
  ew: string
  ud: string
  horizon: string
  traceMain: string
  traceFill: string
  husidFill: string
  bandAlpha: number
}

/**
 * The share image's colours per theme. NS / EW / UD are the analysis
 * window's own (`COMPONENT_COLORS`), so the picture matches the window.
 */
export function paletteFor(theme: ReportTheme): Palette {
  if (theme === "light") {
    return {
      bg: "#f4f6f9",
      card: "#ffffff",
      cardAlt: "#f8fafc",
      plotBg: "#ffffff",
      border: "#d5dce6",
      grid: "rgba(15, 23, 42, 0.10)",
      zero: "rgba(15, 23, 42, 0.30)",
      ink: "#0f172a",
      muted: "#475569",
      accent: "#d97706",
      ...COMPONENT_COLORS.light,
      horizon: "#0f172a",
      traceMain: "#0f172a",
      traceFill: "rgba(15, 23, 42, 0.14)",
      husidFill: "rgba(217, 119, 6, 0.18)",
      bandAlpha: 0.42,
    }
  }
  return {
    bg: "#0b0e14",
    card: "#121722",
    cardAlt: "#161d2b",
    plotBg: "#0e131c",
    border: "#253044",
    grid: "rgba(226, 232, 240, 0.09)",
    zero: "rgba(226, 232, 240, 0.28)",
    ink: "#eef2f8",
    muted: "#94a3b8",
    accent: "#f59e0b",
    ...COMPONENT_COLORS.dark,
    horizon: "#f8fafc",
    traceMain: "#f1f5f9",
    traceFill: "rgba(241, 245, 249, 0.14)",
    husidFill: "rgba(245, 158, 11, 0.22)",
    bandAlpha: 0.24,
  }
}

const SANS =
  '-apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang TC", "Noto Sans TC", "Hiragino Sans", sans-serif'
const MONO =
  'ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, "Liberation Mono", monospace'

function fmtNum(v: number, digits = 2): string {
  if (!Number.isFinite(v)) {
    return "—"
  }
  const abs = Math.abs(v)
  if (abs >= 1000) {
    return v.toFixed(0)
  }
  if (abs >= 100) {
    return v.toFixed(Math.min(digits, 1))
  }
  if (abs > 0 && abs < 0.01) {
    return v.toExponential(2)
  }
  return v.toFixed(digits)
}

function niceCeil(v: number): number {
  if (!Number.isFinite(v) || v <= 0) {
    return 1
  }
  const exp = Math.floor(Math.log10(v))
  const pow = 10 ** exp
  const f = v / pow
  const step = f <= 1 ? 1 : f <= 2 ? 2 : f <= 5 ? 5 : 10
  return step * pow
}

function cwaStyle(label: string): { bg: string; fg: string } {
  switch (label) {
    case "0":
      return { bg: "#64748b", fg: "#ffffff" }
    case "1":
      return { bg: "#38bdf8", fg: "#0f172a" }
    case "2":
      return { bg: "#4ade80", fg: "#0f172a" }
    case "3":
      return { bg: "#facc15", fg: "#0f172a" }
    case "4":
      return { bg: "#fb923c", fg: "#0f172a" }
    case "5-":
      return { bg: "#f97316", fg: "#ffffff" }
    case "5+":
      return { bg: "#ef4444", fg: "#ffffff" }
    case "6-":
      return { bg: "#dc2626", fg: "#ffffff" }
    case "6+":
      return { bg: "#991b1b", fg: "#ffffff" }
    case "7":
      return { bg: "#a855f7", fg: "#ffffff" }
    default:
      return { bg: "#64748b", fg: "#ffffff" }
  }
}

function jmaStyle(label: string): { bg: string; fg: string } {
  switch (label) {
    case "0":
      return { bg: "#64748b", fg: "#ffffff" }
    case "1":
      return { bg: "#94a3b8", fg: "#0f172a" }
    case "2":
      return { bg: "#38bdf8", fg: "#0f172a" }
    case "3":
      return { bg: "#22c55e", fg: "#0f172a" }
    case "4":
      return { bg: "#facc15", fg: "#0f172a" }
    case "5-":
      return { bg: "#fb923c", fg: "#0f172a" }
    case "5+":
      return { bg: "#f97316", fg: "#ffffff" }
    case "6-":
      return { bg: "#ef4444", fg: "#ffffff" }
    case "6+":
      return { bg: "#b91c1c", fg: "#ffffff" }
    case "7":
      return { bg: "#9333ea", fg: "#ffffff" }
    default:
      return { bg: "#64748b", fg: "#ffffff" }
  }
}

function lpgmStyle(cls: number): { bg: string; fg: string } {
  switch (cls) {
    case 1:
      return { bg: "#38bdf8", fg: "#0f172a" }
    case 2:
      return { bg: "#facc15", fg: "#0f172a" }
    case 3:
      return { bg: "#f97316", fg: "#ffffff" }
    case 4:
      return { bg: "#dc2626", fg: "#ffffff" }
    default:
      return { bg: "#64748b", fg: "#ffffff" }
  }
}

function romanScaleStyle(level: number): { bg: string; fg: string } {
  if (level <= 1) {
    return { bg: "#64748b", fg: "#ffffff" }
  }
  if (level <= 3) {
    return { bg: "#38bdf8", fg: "#0f172a" }
  }
  if (level === 4) {
    return { bg: "#4ade80", fg: "#0f172a" }
  }
  if (level === 5) {
    return { bg: "#facc15", fg: "#0f172a" }
  }
  if (level === 6) {
    return { bg: "#fb923c", fg: "#0f172a" }
  }
  if (level === 7) {
    return { bg: "#f97316", fg: "#ffffff" }
  }
  if (level === 8) {
    return { bg: "#ef4444", fg: "#ffffff" }
  }
  if (level === 9) {
    return { bg: "#b91c1c", fg: "#ffffff" }
  }
  return { bg: "#9333ea", fg: "#ffffff" }
}

function roundRectPath(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  r: number
) {
  const rad = Math.min(r, w / 2, h / 2)
  ctx.beginPath()
  ctx.moveTo(x + rad, y)
  ctx.arcTo(x + w, y, x + w, y + h, rad)
  ctx.arcTo(x + w, y + h, x, y + h, rad)
  ctx.arcTo(x, y + h, x, y, rad)
  ctx.arcTo(x, y, x + w, y, rad)
  ctx.closePath()
}

function fillStrokeCard(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  fill: string,
  stroke: string,
  r = 8
) {
  roundRectPath(ctx, x, y, w, h, r)
  ctx.fillStyle = fill
  ctx.fill()
  ctx.strokeStyle = stroke
  ctx.lineWidth = 1.5
  ctx.stroke()
}

function truncateText(
  ctx: CanvasRenderingContext2D,
  text: string,
  maxWidth: number
): string {
  if (ctx.measureText(text).width <= maxWidth) {
    return text
  }
  let lo = 0
  let hi = text.length
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1
    if (ctx.measureText(`${text.slice(0, mid)}…`).width <= maxWidth) {
      lo = mid
    } else {
      hi = mid - 1
    }
  }
  return `${text.slice(0, lo)}…`
}

function formatTickVal(v: number): string {
  if (v >= 1000) {
    return `${v / 1000}k`
  }
  if (v >= 1) {
    return String(v)
  }
  return String(Number(v.toPrecision(2)))
}

interface BandSpec {
  lo: number
  hi: number
  color: string
  label?: string
}

const PGA_BANDS: BandSpec[] = [
  { lo: 0, hi: 0.8, color: "#94a3b8" },
  { lo: 0.8, hi: 2.5, color: "#38bdf8" },
  { lo: 2.5, hi: 8.0, color: "#4ade80" },
  { lo: 8.0, hi: 25.0, color: "#facc15" },
  { lo: 25.0, hi: 80.0, color: "#fb923c" },
  { lo: 80.0, hi: 250.0, color: "#ef4444" },
  { lo: 250.0, hi: 10000, color: "#a855f7" },
]

const PGV_BANDS: BandSpec[] = [
  { lo: 0, hi: 15, color: "#fb923c" },
  { lo: 15, hi: 30, color: "#f97316" },
  { lo: 30, hi: 50, color: "#ef4444" },
  { lo: 50, hi: 80, color: "#dc2626" },
  { lo: 80, hi: 140, color: "#991b1b" },
  { lo: 140, hi: 10000, color: "#a855f7" },
]

const JMA_BANDS: BandSpec[] = [
  { lo: 0, hi: 0.5, color: "#94a3b8" },
  { lo: 0.5, hi: 1.5, color: "#38bdf8" },
  { lo: 1.5, hi: 2.5, color: "#60a5fa" },
  { lo: 2.5, hi: 3.5, color: "#4ade80" },
  { lo: 3.5, hi: 4.5, color: "#facc15" },
  { lo: 4.5, hi: 5.0, color: "#fb923c" },
  { lo: 5.0, hi: 5.5, color: "#f97316" },
  { lo: 5.5, hi: 6.0, color: "#ef4444" },
  { lo: 6.0, hi: 6.5, color: "#b91c1c" },
  { lo: 6.5, hi: 8.0, color: "#a855f7" },
]

const LPGM_BANDS: BandSpec[] = [
  { lo: 5, hi: 15, color: "#38bdf8", label: "1" },
  { lo: 15, hi: 50, color: "#facc15", label: "2" },
  { lo: 50, hi: 100, color: "#f97316", label: "3" },
  { lo: 100, hi: 10000, color: "#dc2626", label: "4" },
]

/** Builds a clean default filename for saving the analysis share PNG. */
export function buildAnalysisShareFileName(
  report: ChannelAnalysisReport,
  theme: ReportTheme,
  offsetSeconds: number
): string {
  const stamp = localStamp(report.start_epoch, offsetSeconds)
    .slice(0, 19)
    .replaceAll("-", "")
    .replaceAll(":", "")
    .replace(" ", "_")
  const ident = `${report.net}_${report.sta}${report.loc ? `_${report.loc}` : ""}_${report.band}`
  return `QuakeNeko_Analysis_${ident}_${stamp}_${theme}.png`
}

/**
 * Renders a publication-grade 2400×1760 detailed analysis share PNG onto an
 * offscreen HTMLCanvasElement and returns base64-encoded PNG bytes (without
 * the `data:image/png;base64,` prefix).
 */
export function renderAnalysisSharePng(opts: {
  report: ChannelAnalysisReport
  analysis: GroundMotionAnalysis
  theme: ReportTheme
  locale: Locale
  offsetSeconds: number
  tzLabel: string
}): string {
  const { report, analysis: a, theme, locale, offsetSeconds, tzLabel } = opts
  const t = (key: string) => translate(locale, key)
  const pal = paletteFor(theme)

  const canvas = document.createElement("canvas")
  canvas.width = ANALYSIS_SHARE_WIDTH
  canvas.height = ANALYSIS_SHARE_HEIGHT
  const ctx = canvas.getContext("2d")
  if (!ctx) {
    throw new Error("Canvas 2D context unavailable")
  }

  // Background
  ctx.fillStyle = pal.bg
  ctx.fillRect(0, 0, ANALYSIS_SHARE_WIDTH, ANALYSIS_SHARE_HEIGHT)

  const pad = 32
  const fullW = ANALYSIS_SHARE_WIDTH - pad * 2

  // -------------------------------------------------------------------------
  // 1. Header Banner (y = 24..96)
  // -------------------------------------------------------------------------
  const hdrY = 24
  const hdrH = 74
  fillStrokeCard(ctx, pad, hdrY, fullW, hdrH, pal.card, pal.border, 10)

  // Brand pill
  roundRectPath(ctx, pad + 18, hdrY + 18, 152, 38, 6)
  ctx.fillStyle = pal.accent
  ctx.fill()
  ctx.fillStyle = "#0b0e14"
  ctx.font = `700 20px ${SANS}`
  ctx.textBaseline = "middle"
  ctx.textAlign = "center"
  ctx.fillText("QuakeNeko", pad + 18 + 76, hdrY + 37)

  // Station title
  const ident = `${report.net}.${report.sta}${report.loc ? `.${report.loc}` : ""} ${report.band}`
  ctx.textAlign = "left"
  ctx.fillStyle = pal.ink
  ctx.font = `700 28px ${MONO}`
  ctx.fillText(ident, pad + 188, hdrY + 32)
  const identW = ctx.measureText(ident).width

  // Station name + coords + triaxial badge
  const coordStr =
    report.lat !== null && report.lon !== null
      ? `${report.lat.toFixed(3)}°N, ${report.lon.toFixed(3)}°E`
      : ""
  const subParts = [
    report.station_name,
    coordStr,
    a.triaxial ? t("analysis.badge_3comp") : t("analysis.badge_1comp"),
  ].filter(Boolean)
  ctx.fillStyle = pal.muted
  ctx.font = `500 17px ${SANS}`
  ctx.fillText(subParts.join("  ·  "), pad + 188, hdrY + 57)

  // Mode badge next to ident
  const modeLabel =
    report.calibration_mode === "gdms"
      ? t("analysis.cal_gdms")
      : t("analysis.cal_auto")
  ctx.font = `600 14px ${SANS}`
  const badgeW = ctx.measureText(modeLabel).width + 20
  roundRectPath(ctx, pad + 188 + identW + 16, hdrY + 18, badgeW, 26, 4)
  ctx.fillStyle =
    theme === "light" ? "rgba(16, 185, 129, 0.14)" : "rgba(16, 185, 129, 0.18)"
  ctx.fill()
  ctx.strokeStyle = "rgba(16, 185, 129, 0.55)"
  ctx.lineWidth = 1
  ctx.stroke()
  ctx.fillStyle = theme === "light" ? "#047857" : "#34d399"
  ctx.textAlign = "center"
  ctx.fillText(modeLabel, pad + 188 + identW + 16 + badgeW / 2, hdrY + 31)

  // Right side of header: time span + sampling info
  const spanStr = `${localStamp(report.start_epoch, offsetSeconds)} ~ ${localClock(report.end_epoch, offsetSeconds)} (${tzLabel})`
  ctx.textAlign = "right"
  ctx.fillStyle = pal.ink
  ctx.font = `600 20px ${MONO}`
  ctx.fillText(spanStr, pad + fullW - 20, hdrY + 30)
  ctx.fillStyle = pal.muted
  ctx.font = `500 15px ${MONO}`
  ctx.fillText(
    `${a.sample_rate.toFixed(0)} Hz  ·  ${a.duration_s.toFixed(1)} s  ·  ${fill(t("analysis.sample_count"), { n: a.sample_count.toLocaleString() })}`,
    pad + fullW - 20,
    hdrY + 55
  )

  // -------------------------------------------------------------------------
  // 2. Multi-Country Intensity Strip (y = 112..216, 5 cards)
  // -------------------------------------------------------------------------
  const cardsY = 112
  const cardsH = 104
  const cardGap = 14
  const cardW = (fullW - cardGap * 4) / 5

  const intensityCards = [
    {
      title: t("analysis.scale_cwa"),
      badge: a.cwa.class_label,
      style: cwaStyle(a.cwa.class_label),
      primary: `${a.cwa.intensity.toFixed(2)}`,
      sub: `PGA ${fmtNum(a.cwa.pga_gal, 1)} gal · PGV ${fmtNum(a.cwa.pgv_cm_s, 1)} cm/s`,
    },
    {
      title: t("analysis.scale_jma"),
      badge: a.jma.class_label,
      style: jmaStyle(a.jma.class_label),
      primary: `${a.jma.intensity.toFixed(2)}`,
      sub: `a(0.3s) ${fmtNum(a.jma.feature_acc_gal, 1)} gal`,
    },
    {
      title: t("analysis.scale_lpgm"),
      badge: String(a.lpgm.class_level),
      style: lpgmStyle(a.lpgm.class_level),
      primary: fill(t("analysis.lpgm_class"), {
        n: String(a.lpgm.class_level),
      }),
      sub: fill(t("analysis.peak_value"), {
        value: `Sva ${fmtNum(a.lpgm.max_sva_cm_s, 1)} cm/s`,
      }),
    },
    {
      title: t("analysis.scale_csis"),
      badge: a.csis.available ? a.csis.roman : "—",
      style: a.csis.available
        ? romanScaleStyle(a.csis.level)
        : { bg: "#475569", fg: "#e2e8f0" },
      primary: a.csis.available
        ? `Is ${a.csis.intensity.toFixed(2)}`
        : t("analysis.rate_too_low"),
      sub: a.csis.available
        ? `PGA ${fmtNum(a.csis.pga_m_s2, 2)} m/s² · PGV ${fmtNum(a.csis.pgv_m_s, 3)} m/s`
        : "GB/T 17742-2020",
    },
    {
      title: t("analysis.scale_mmi"),
      badge: a.mmi.roman,
      style: romanScaleStyle(a.mmi.level),
      primary: `MMI ${a.mmi.intensity.toFixed(2)}`,
      sub: `PGA ${a.mmi.from_pga.toFixed(1)} · PGV ${a.mmi.from_pgv.toFixed(1)}`,
    },
  ]

  intensityCards.forEach((c, idx) => {
    const cx = pad + idx * (cardW + cardGap)
    fillStrokeCard(ctx, cx, cardsY, cardW, cardsH, pal.card, pal.border, 8)
    const boxSize = 70
    const bx = cx + 16
    const by = cardsY + (cardsH - boxSize) / 2
    roundRectPath(ctx, bx, by, boxSize, boxSize, 8)
    ctx.fillStyle = c.style.bg
    ctx.fill()

    ctx.fillStyle = c.style.fg
    ctx.textAlign = "center"
    ctx.textBaseline = "middle"
    const badgeFontSize = c.badge.length >= 4 ? 19 : c.badge.length >= 3 ? 22 : 28
    ctx.font = `700 ${badgeFontSize}px ${MONO}`
    ctx.fillText(c.badge, bx + boxSize / 2, by + boxSize / 2 + 1)

    const tx = bx + boxSize + 14
    const maxTw = cx + cardW - tx - 12
    ctx.textAlign = "left"
    ctx.fillStyle = pal.muted
    ctx.font = `600 14px ${SANS}`
    ctx.fillText(truncateText(ctx, c.title, maxTw), tx, cardsY + 25)

    ctx.fillStyle = pal.ink
    ctx.font = `700 25px ${MONO}`
    ctx.fillText(truncateText(ctx, c.primary, maxTw), tx, cardsY + 55)

    ctx.fillStyle = pal.muted
    ctx.font = `500 13px ${MONO}`
    ctx.fillText(truncateText(ctx, c.sub, maxTw), tx, cardsY + 83)
  })

  // -------------------------------------------------------------------------
  // 3. Main 2-Column Body (y = 230..1674, h = 1444)
  // -------------------------------------------------------------------------
  const bodyY = 230
  const bodyH = 1444
  const colGap = 20
  const leftW = 1172
  const rightW = fullW - leftW - colGap
  const leftX = pad
  const rightX = pad + leftW + colGap

  // === LEFT COLUMN: 3-Component Time-Series Stack + PGA/PGV/JMA RT ===
  const leftGap = 12
  // 3 triple-waveform panels (274 each = 822) + 3 amplitude/intensity panels (194 each = 582) + 5*12 = 60 => 1464? Let's fit 1444:
  const triH = 266
  const ampH = 195
  let ly = bodyY

  drawTriaxialPanel(ctx, {
    t,
    x: leftX,
    y: ly,
    w: leftW,
    h: triH,
    title: `${t("analysis.acc")} (gal)`,
    unit: "gal",
    tArr: a.acc_plot.t_s,
    ns: a.acc_plot.ns,
    ew: a.acc_plot.ew,
    ud: a.acc_plot.ud,
    startEpoch: report.start_epoch,
    offsetSeconds,
    showTopTimeTicks: true,
    showBottomTimeTicks: false,
    pal,
  })
  ly += triH + leftGap

  drawTriaxialPanel(ctx, {
    t,
    x: leftX,
    y: ly,
    w: leftW,
    h: triH,
    title: `${t("analysis.vel")} (cm/s)`,
    unit: "cm/s",
    tArr: a.vel_plot.t_s,
    ns: a.vel_plot.ns,
    ew: a.vel_plot.ew,
    ud: a.vel_plot.ud,
    startEpoch: report.start_epoch,
    offsetSeconds,
    showTopTimeTicks: false,
    showBottomTimeTicks: false,
    pal,
  })
  ly += triH + leftGap

  drawTriaxialPanel(ctx, {
    t,
    x: leftX,
    y: ly,
    w: leftW,
    h: triH,
    title: `${t("analysis.disp")} (cm)`,
    unit: "cm",
    tArr: a.disp_plot.t_s,
    ns: a.disp_plot.ns,
    ew: a.disp_plot.ew,
    ud: a.disp_plot.ud,
    startEpoch: report.start_epoch,
    offsetSeconds,
    showTopTimeTicks: false,
    showBottomTimeTicks: false,
    pal,
  })
  ly += triH + leftGap

  drawAmplitudeBandPanel(ctx, {
    x: leftX,
    y: ly,
    w: leftW,
    h: ampH,
    title: t("analysis.pga_series_title"),
    unit: "gal",
    tArr: a.pga_plot.t_s,
    values: a.pga_plot.values,
    bands: PGA_BANDS,
    fixedMax: null,
    peakText: `PGA ${fmtNum(a.cwa.pga_gal, 2)} gal @ ${localClock(report.start_epoch + a.cwa.pga_time_s, offsetSeconds)}`,
    startEpoch: report.start_epoch,
    offsetSeconds,
    showBottomTimeTicks: false,
    pal,
  })
  ly += ampH + leftGap

  drawAmplitudeBandPanel(ctx, {
    x: leftX,
    y: ly,
    w: leftW,
    h: ampH,
    title: t("analysis.pgv_series_title"),
    unit: "cm/s",
    tArr: a.pgv_plot.t_s,
    values: a.pgv_plot.values,
    bands: PGV_BANDS,
    fixedMax: null,
    peakText: `PGV ${fmtNum(a.cwa.pgv_cm_s, 2)} cm/s @ ${localClock(report.start_epoch + a.cwa.pgv_time_s, offsetSeconds)}`,
    startEpoch: report.start_epoch,
    offsetSeconds,
    showBottomTimeTicks: false,
    pal,
  })
  ly += ampH + leftGap

  const lastAmpH = bodyY + bodyH - ly
  drawAmplitudeBandPanel(ctx, {
    x: leftX,
    y: ly,
    w: leftW,
    h: lastAmpH,
    title: t("analysis.jma_rt_title"),
    unit: "I",
    tArr: a.jma_rt_plot.t_s,
    values: a.jma_rt_plot.values,
    bands: JMA_BANDS,
    fixedMax: Math.max(5.5, Math.ceil(a.jma.intensity + 0.8)),
    peakText: `JMA ${a.jma.class_label} (${a.jma.intensity.toFixed(2)}) · CWA ${a.cwa.class_label} (${a.cwa.intensity.toFixed(2)})`,
    startEpoch: report.start_epoch,
    offsetSeconds,
    showBottomTimeTicks: true,
    pal,
  })

  // === RIGHT COLUMN: Spectra, HVSR, Husid, LPGM, Engineering Summary ===
  const rightGap = 12
  let ry = bodyY
  const specH = 264

  drawLogSpectrumPanel(ctx, {
    x: rightX,
    y: ry,
    w: rightW,
    h: specH,
    title: `${t("analysis.fourier_title")} (0.4 Hz Parzen)`,
    xLabel: t("axis.frequency_hz"),
    yLabel: "gal·s",
    xs: a.fourier.freq_hz,
    series: [
      { label: "NS", color: pal.ns, ys: a.fourier.ns, width: 1.8 },
      { label: "EW", color: pal.ew, ys: a.fourier.ew, width: 1.8 },
      { label: "UD", color: pal.ud, ys: a.fourier.ud, width: 1.8 },
    ],
    xMin: 0.1,
    xMax: Math.min(50, a.sample_rate * 0.48),
    pal,
  })
  ry += specH + rightGap

  drawLogSpectrumPanel(ctx, {
    x: rightX,
    y: ry,
    w: rightW,
    h: specH,
    title: `${t("analysis.sv_title")} (h = 5%)`,
    xLabel: t("axis.period_s"),
    yLabel: "Sv (cm/s)",
    xs: a.response_spectra.periods_s,
    series: [
      { label: "NS", color: pal.ns, ys: a.response_spectra.sv_ns, width: 1.6 },
      { label: "EW", color: pal.ew, ys: a.response_spectra.sv_ew, width: 1.6 },
      { label: "UD", color: pal.ud, ys: a.response_spectra.sv_ud, width: 1.6 },
      {
        label: t("analysis.horizontal"),
        color: pal.horizon,
        ys: a.response_spectra.sv_h,
        width: 2.6,
      },
    ],
    xMin: 0.05,
    xMax: 20,
    pal,
  })
  ry += specH + rightGap

  drawLogSpectrumPanel(ctx, {
    x: rightX,
    y: ry,
    w: rightW,
    h: specH,
    title: `${t("analysis.sa_title")} (h = 5%)`,
    xLabel: t("axis.period_s"),
    yLabel: "Sa (gal)",
    xs: a.response_spectra.periods_s,
    series: [
      {
        label: "NS",
        color: pal.ns,
        ys: a.response_spectra.sa_ns_gal,
        width: 1.6,
      },
      {
        label: "EW",
        color: pal.ew,
        ys: a.response_spectra.sa_ew_gal,
        width: 1.6,
      },
      {
        label: "UD",
        color: pal.ud,
        ys: a.response_spectra.sa_ud_gal,
        width: 1.6,
      },
      {
        label: t("analysis.horizontal"),
        color: pal.horizon,
        ys: a.response_spectra.sa_h_gal,
        width: 2.6,
      },
    ],
    xMin: 0.05,
    xMax: 20,
    pal,
  })
  ry += specH + rightGap

  // 2-up Mini Plots: HVSR + Husid
  const miniH = 212
  const miniGap = 12
  const miniW = (rightW - miniGap) / 2
  const hvsrTag =
    a.engineering.hvsr_f0_hz !== null && a.engineering.hvsr_a0 !== null
      ? `f₀ = ${fmtNum(a.engineering.hvsr_f0_hz, 2)} Hz · A₀ = ${fmtNum(a.engineering.hvsr_a0, 2)}`
      : ""

  drawLogSpectrumPanel(ctx, {
    x: rightX,
    y: ry,
    w: miniW,
    h: miniH,
    title: t("analysis.hvsr_title"),
    subtitle: hvsrTag,
    xLabel: t("axis.frequency_hz"),
    yLabel: "H/V",
    xs: a.fourier.freq_hz,
    series: [{ label: "H/V", color: pal.accent, ys: a.fourier.hvsr, width: 2.2 }],
    xMin: 0.1,
    xMax: 20,
    vMarker: a.engineering.hvsr_f0_hz ?? undefined,
    pal,
  })

  drawHusidPanel(ctx, {
    x: rightX + miniW + miniGap,
    y: ry,
    w: miniW,
    h: miniH,
    title: t("analysis.husid_title"),
    subtitle: `D5-95 = ${fmtNum(a.engineering.d_5_95_s, 1)} s · D5-75 = ${fmtNum(a.engineering.d_5_75_s, 1)} s`,
    tArr: a.husid_plot.t_s,
    values: a.husid_plot.values,
    t5: a.engineering.t_5_s,
    t75: a.engineering.t_75_s,
    t95: a.engineering.t_95_s,
    pal,
  })
  ry += miniH + rightGap

  // LPGM Spectrum
  const lpgmH = 186
  drawLpgmPanel(ctx, {
    t,
    x: rightX,
    y: ry,
    w: rightW,
    h: lpgmH,
    title: `${t("analysis.scale_lpgm")} (1.6 – 7.8 s)`,
    periods: a.lpgm.periods_s,
    sva: a.lpgm.sva_cm_s,
    classLevel: a.lpgm.class_level,
    maxSva: a.lpgm.max_sva_cm_s,
    svaByBand: a.lpgm.sva_by_band,
    classByBand: a.lpgm.class_by_band,
    pal,
  })
  ry += lpgmH + rightGap

  // Engineering & Ground-Motion Summary Table
  const summaryH = bodyY + bodyH - ry
  drawSummaryTablePanel(ctx, {
    x: rightX,
    y: ry,
    w: rightW,
    h: summaryH,
    a,
    t,
    pal,
  })

  // -------------------------------------------------------------------------
  // 4. Footer: Response Provenance & Watermark (y = 1688..1738)
  // -------------------------------------------------------------------------
  const footY = 1688
  const footH = 48
  fillStrokeCard(ctx, pad, footY, fullW, footH, pal.card, pal.border, 8)

  const provParts = report.components
    .filter((c) => c.status !== "absent")
    .map((c) => {
      const epStr =
        c.epoch_start !== null
          ? ` [${localStamp(c.epoch_start, 0).slice(0, 10)}~${c.epoch_end !== null ? localStamp(c.epoch_end, 0).slice(0, 10) : t("cd.resp_open_end")}]`
          : ""
      return `${c.axis}: ${c.nslc} (${c.format}${c.source_file ? ` · ${c.source_file}` : ""}${epStr})`
    })
  const firstComp = report.components.find((c) => c.status !== "absent")
  const deconvMeta = firstComp
    ? `  |  ${fill(t("analysis.deconv_params"), {
        pre_filt: firstComp.pre_filt.map((f) => fmtNum(f, 2)).join(", "),
        water_level: firstComp.water_level_db.toFixed(0),
      })}`
    : ""

  const watermark = t("analysis.share_watermark")
  ctx.font = `600 14px ${SANS}`
  const watermarkW = ctx.measureText(watermark).width

  ctx.textAlign = "left"
  ctx.textBaseline = "middle"
  ctx.fillStyle = pal.muted
  ctx.font = `500 13px ${MONO}`
  ctx.fillText(
    truncateText(
      ctx,
      provParts.join("   ") + deconvMeta,
      fullW - watermarkW - 56
    ),
    pad + 16,
    footY + footH / 2
  )

  ctx.textAlign = "right"
  ctx.fillStyle = pal.ink
  ctx.font = `600 14px ${SANS}`
  ctx.fillText(watermark, pad + fullW - 16, footY + footH / 2)

  const dataUrl = canvas.toDataURL("image/png")
  const comma = dataUrl.indexOf(",")
  return comma >= 0 ? dataUrl.slice(comma + 1) : dataUrl
}

// ---------------------------------------------------------------------------
// Sub-plot renderers
// ---------------------------------------------------------------------------

function drawTriaxialPanel(
  ctx: CanvasRenderingContext2D,
  opts: {
    t: (key: string) => string
    x: number
    y: number
    w: number
    h: number
    title: string
    unit: string
    tArr: number[]
    ns: number[]
    ew: number[]
    ud: number[]
    startEpoch: number
    offsetSeconds: number
    showTopTimeTicks: boolean
    showBottomTimeTicks: boolean
    pal: Palette
  }
) {
  const {
    t,
    x,
    y,
    w,
    h,
    title,
    tArr,
    ns,
    ew,
    ud,
    startEpoch,
    offsetSeconds,
    showTopTimeTicks,
    showBottomTimeTicks,
    pal,
  } = opts
  fillStrokeCard(ctx, x, y, w, h, pal.card, pal.border, 8)

  const topPad = showTopTimeTicks ? 42 : 28
  const botPad = showBottomTimeTicks ? 24 : 10
  const leftPad = 68
  const rightPad = 14
  const plotW = w - leftPad - rightPad
  const plotH = h - topPad - botPad
  const rowH = plotH / 3

  // Panel title
  ctx.textAlign = "left"
  ctx.textBaseline = "middle"
  ctx.fillStyle = pal.ink
  ctx.font = `700 14px ${SANS}`
  ctx.fillText(title, x + 14, y + 15)

  const tMax = tArr.length > 0 ? Math.max(tArr[tArr.length - 1] ?? 1, 1e-6) : 1
  let peakAll = 0
  for (const arr of [ns, ew, ud]) {
    for (let i = 0; i < arr.length; i += 1) {
      const av = Math.abs(arr[i] ?? 0)
      if (av > peakAll) {
        peakAll = av
      }
    }
  }
  const ylim = niceCeil(Math.max(peakAll * 1.08, 1e-6))

  // Shared vertical time ticks
  const tickCount = 6
  if (showTopTimeTicks) {
    ctx.fillStyle = pal.muted
    ctx.font = `500 11px ${MONO}`
    ctx.textAlign = "center"
    for (let i = 0; i <= tickCount; i += 1) {
      const frac = i / tickCount
      const tx = x + leftPad + frac * plotW
      const clock = localClock(startEpoch + frac * tMax, offsetSeconds)
      ctx.fillText(clock, tx, y + 31)
    }
  }

  const rows = [
    { name: "NS", color: pal.ns, data: ns },
    { name: "EW", color: pal.ew, data: ew },
    { name: "UD", color: pal.ud, data: ud },
  ]

  rows.forEach((row, rIdx) => {
    const ry = y + topPad + rIdx * rowH
    ctx.fillStyle = pal.plotBg
    ctx.fillRect(x + leftPad, ry, plotW, rowH)

    // Gridlines
    ctx.strokeStyle = pal.grid
    ctx.lineWidth = 1
    for (let i = 1; i < tickCount; i += 1) {
      const gx = x + leftPad + (i / tickCount) * plotW
      ctx.beginPath()
      ctx.moveTo(gx, ry)
      ctx.lineTo(gx, ry + rowH)
      ctx.stroke()
    }

    // Zero line
    const midY = ry + rowH / 2
    ctx.strokeStyle = pal.zero
    ctx.beginPath()
    ctx.moveTo(x + leftPad, midY)
    ctx.lineTo(x + leftPad + plotW, midY)
    ctx.stroke()

    // Waveform polyline
    let rowPeak = 0
    if (tArr.length > 1 && row.data.length === tArr.length) {
      ctx.save()
      ctx.beginPath()
      ctx.rect(x + leftPad, ry, plotW, rowH)
      ctx.clip()
      ctx.strokeStyle = row.color
      ctx.lineWidth = 1.35
      ctx.beginPath()
      for (let i = 0; i < tArr.length; i += 1) {
        const px = x + leftPad + ((tArr[i] ?? 0) / tMax) * plotW
        const v = row.data[i] ?? 0
        if (Math.abs(v) > rowPeak) {
          rowPeak = Math.abs(v)
        }
        const py = midY - (v / ylim) * (rowH * 0.45)
        if (i === 0) {
          ctx.moveTo(px, py)
        } else {
          ctx.lineTo(px, py)
        }
      }
      ctx.stroke()
      ctx.restore()
    }

    // Border around sub-row
    ctx.strokeStyle = pal.border
    ctx.lineWidth = 1
    ctx.strokeRect(x + leftPad, ry, plotW, rowH)

    // Y ticks
    ctx.fillStyle = pal.muted
    ctx.font = `500 10.5px ${MONO}`
    ctx.textAlign = "right"
    ctx.textBaseline = "middle"
    ctx.fillText(`+${fmtNum(ylim, 1)}`, x + leftPad - 6, ry + 11)
    ctx.fillText("0", x + leftPad - 6, midY)
    ctx.fillText(`-${fmtNum(ylim, 1)}`, x + leftPad - 6, ry + rowH - 11)

    // Axis badge + peak pill inside top-left / top-right
    ctx.textAlign = "left"
    ctx.fillStyle = row.color
    ctx.font = `700 12px ${MONO}`
    ctx.fillText(row.name, x + leftPad + 8, ry + 13)

    ctx.textAlign = "right"
    ctx.fillStyle = pal.muted
    ctx.font = `500 11px ${MONO}`
    ctx.fillText(
      fill(t("analysis.peak_value"), { value: fmtNum(rowPeak, 2) }),
      x + leftPad + plotW - 8,
      ry + 13
    )
  })
}

function drawAmplitudeBandPanel(
  ctx: CanvasRenderingContext2D,
  opts: {
    x: number
    y: number
    w: number
    h: number
    title: string
    unit: string
    tArr: number[]
    values: number[]
    bands: BandSpec[]
    fixedMax: number | null
    peakText: string
    startEpoch: number
    offsetSeconds: number
    showBottomTimeTicks: boolean
    pal: Palette
  }
) {
  const {
    x,
    y,
    w,
    h,
    title,
    tArr,
    values,
    bands,
    fixedMax,
    peakText,
    startEpoch,
    offsetSeconds,
    showBottomTimeTicks,
    pal,
  } = opts
  fillStrokeCard(ctx, x, y, w, h, pal.card, pal.border, 8)

  const topPad = 28
  const botPad = showBottomTimeTicks ? 26 : 12
  const leftPad = 68
  const rightPad = 14
  const plotW = w - leftPad - rightPad
  const plotH = h - topPad - botPad

  ctx.textAlign = "left"
  ctx.textBaseline = "middle"
  ctx.fillStyle = pal.ink
  ctx.font = `700 14px ${SANS}`
  ctx.fillText(title, x + 14, y + 15)

  ctx.textAlign = "right"
  ctx.fillStyle = pal.accent
  ctx.font = `600 12.5px ${MONO}`
  ctx.fillText(peakText, x + w - 14, y + 15)

  const tMax = tArr.length > 0 ? Math.max(tArr[tArr.length - 1] ?? 1, 1e-6) : 1
  let vMax = 0
  let peakIdx = 0
  for (let i = 0; i < values.length; i += 1) {
    const v = values[i] ?? 0
    if (v > vMax) {
      vMax = v
      peakIdx = i
    }
  }
  const yMax = fixedMax ?? niceCeil(Math.max(vMax * 1.15, 0.1))

  const py0 = y + topPad
  ctx.fillStyle = pal.plotBg
  ctx.fillRect(x + leftPad, py0, plotW, plotH)

  // Tier color bands
  ctx.save()
  ctx.beginPath()
  ctx.rect(x + leftPad, py0, plotW, plotH)
  ctx.clip()
  for (const b of bands) {
    const lo = Math.max(0, b.lo)
    const hi = Math.min(yMax, b.hi)
    if (hi <= lo) {
      continue
    }
    const yTop = py0 + (1 - hi / yMax) * plotH
    const yBot = py0 + (1 - lo / yMax) * plotH
    ctx.globalAlpha = pal.bandAlpha
    ctx.fillStyle = b.color
    ctx.fillRect(x + leftPad, yTop, plotW, yBot - yTop)
  }
  ctx.globalAlpha = 1

  // Vertical grid
  const tickCount = 6
  ctx.strokeStyle = pal.grid
  ctx.lineWidth = 1
  for (let i = 1; i < tickCount; i += 1) {
    const gx = x + leftPad + (i / tickCount) * plotW
    ctx.beginPath()
    ctx.moveTo(gx, py0)
    ctx.lineTo(gx, py0 + plotH)
    ctx.stroke()
  }

  // Filled curve + trace
  if (tArr.length > 1 && values.length === tArr.length) {
    ctx.beginPath()
    for (let i = 0; i < tArr.length; i += 1) {
      const px = x + leftPad + ((tArr[i] ?? 0) / tMax) * plotW
      const py =
        py0 + (1 - Math.max(0, Math.min(yMax, values[i] ?? 0)) / yMax) * plotH
      if (i === 0) {
        ctx.moveTo(px, py)
      } else {
        ctx.lineTo(px, py)
      }
    }
    ctx.strokeStyle = pal.traceMain
    ctx.lineWidth = 1.8
    ctx.stroke()

    ctx.lineTo(x + leftPad + plotW, py0 + plotH)
    ctx.lineTo(x + leftPad, py0 + plotH)
    ctx.closePath()
    ctx.fillStyle = pal.traceFill
    ctx.fill()

    // Peak dot
    const pkX = x + leftPad + ((tArr[peakIdx] ?? 0) / tMax) * plotW
    const pkY = py0 + (1 - Math.max(0, Math.min(yMax, vMax)) / yMax) * plotH
    ctx.beginPath()
    ctx.arc(pkX, pkY, 4.5, 0, Math.PI * 2)
    ctx.fillStyle = pal.accent
    ctx.fill()
  }
  ctx.restore()

  ctx.strokeStyle = pal.border
  ctx.lineWidth = 1
  ctx.strokeRect(x + leftPad, py0, plotW, plotH)

  // Y ticks
  ctx.fillStyle = pal.muted
  ctx.font = `500 10.5px ${MONO}`
  ctx.textAlign = "right"
  ctx.textBaseline = "middle"
  for (const frac of [0, 0.5, 1]) {
    const val = frac * yMax
    const ty = py0 + (1 - frac) * plotH
    ctx.fillText(fmtNum(val, 1), x + leftPad - 6, ty)
  }

  if (showBottomTimeTicks) {
    ctx.textAlign = "center"
    ctx.fillStyle = pal.muted
    ctx.font = `500 11px ${MONO}`
    for (let i = 0; i <= tickCount; i += 1) {
      const frac = i / tickCount
      const tx = x + leftPad + frac * plotW
      ctx.fillText(
        localClock(startEpoch + frac * tMax, offsetSeconds),
        tx,
        py0 + plotH + 14
      )
    }
  }
}

function drawLogSpectrumPanel(
  ctx: CanvasRenderingContext2D,
  opts: {
    x: number
    y: number
    w: number
    h: number
    title: string
    subtitle?: string
    xLabel: string
    yLabel: string
    xs: number[]
    series: { label: string; color: string; ys: number[]; width: number }[]
    xMin: number
    xMax: number
    vMarker?: number
    pal: Palette
  }
) {
  const {
    x,
    y,
    w,
    h,
    title,
    subtitle,
    xLabel,
    yLabel,
    xs,
    series,
    xMin,
    xMax,
    vMarker,
    pal,
  } = opts
  fillStrokeCard(ctx, x, y, w, h, pal.card, pal.border, 8)

  const topPad = 30
  const botPad = 34
  const leftPad = 62
  const rightPad = 16
  const plotW = w - leftPad - rightPad
  const plotH = h - topPad - botPad
  const px0 = x + leftPad
  const py0 = y + topPad

  ctx.textAlign = "left"
  ctx.textBaseline = "middle"
  ctx.fillStyle = pal.ink
  ctx.font = `700 14px ${SANS}`
  ctx.fillText(title, x + 14, y + 16)

  if (subtitle) {
    ctx.textAlign = "right"
    ctx.fillStyle = pal.accent
    ctx.font = `600 12px ${MONO}`
    ctx.fillText(subtitle, x + w - 14, y + 16)
  } else if (series.length > 1) {
    // Legend at top right
    let lx = x + w - 14
    ctx.textAlign = "right"
    ctx.font = `600 12px ${MONO}`
    for (let i = series.length - 1; i >= 0; i -= 1) {
      const s = series[i]
      if (!s) {
        continue
      }
      ctx.fillStyle = pal.muted
      ctx.fillText(s.label, lx, y + 16)
      const lw = ctx.measureText(s.label).width
      ctx.strokeStyle = s.color
      ctx.lineWidth = s.width + 0.8
      ctx.beginPath()
      ctx.moveTo(lx - lw - 18, y + 16)
      ctx.lineTo(lx - lw - 5, y + 16)
      ctx.stroke()
      lx -= lw + 32
    }
  }

  let minY = Number.POSITIVE_INFINITY
  let maxY = 0
  for (const s of series) {
    for (let i = 0; i < xs.length; i += 1) {
      const xv = xs[i] ?? 0
      if (xv < xMin || xv > xMax) {
        continue
      }
      const yv = s.ys[i] ?? 0
      if (Number.isFinite(yv) && yv > 0) {
        if (yv < minY) {
          minY = yv
        }
        if (yv > maxY) {
          maxY = yv
        }
      }
    }
  }
  if (!Number.isFinite(minY) || maxY <= 0) {
    minY = 0.01
    maxY = 10
  }
  const logYMax = Math.ceil(Math.log10(maxY * 1.4))
  const logYMin = Math.max(Math.floor(Math.log10(minY * 0.7)), logYMax - 4)
  const logXMin = Math.log10(xMin)
  const logXMax = Math.log10(xMax)

  ctx.fillStyle = pal.plotBg
  ctx.fillRect(px0, py0, plotW, plotH)

  // Log gridlines X
  ctx.strokeStyle = pal.grid
  ctx.lineWidth = 1
  const xDecMin = Math.floor(logXMin)
  const xDecMax = Math.ceil(logXMax)
  const xTickVals: number[] = []
  for (let d = xDecMin; d <= xDecMax; d += 1) {
    for (const m of [1, 2, 5]) {
      const val = m * 10 ** d
      if (val >= xMin * 0.999 && val <= xMax * 1.001) {
        const gx = px0 + ((Math.log10(val) - logXMin) / (logXMax - logXMin)) * plotW
        ctx.beginPath()
        ctx.moveTo(gx, py0)
        ctx.lineTo(gx, py0 + plotH)
        ctx.stroke()
        if (m === 1 || m === 2 || m === 5) {
          xTickVals.push(val)
        }
      }
    }
  }

  // Log gridlines Y
  for (let d = logYMin; d <= logYMax; d += 1) {
    const gy = py0 + (1 - (d - logYMin) / Math.max(1, logYMax - logYMin)) * plotH
    ctx.beginPath()
    ctx.moveTo(px0, gy)
    ctx.lineTo(px0 + plotW, gy)
    ctx.stroke()

    ctx.fillStyle = pal.muted
    ctx.font = `500 10.5px ${MONO}`
    ctx.textAlign = "right"
    ctx.textBaseline = "middle"
    ctx.fillText(formatTickVal(10 ** d), px0 - 6, gy)
  }

  // Curves
  ctx.save()
  ctx.beginPath()
  ctx.rect(px0, py0, plotW, plotH)
  ctx.clip()

  if (vMarker && vMarker >= xMin && vMarker <= xMax) {
    const mx =
      px0 + ((Math.log10(vMarker) - logXMin) / (logXMax - logXMin)) * plotW
    ctx.save()
    ctx.setLineDash([5, 4])
    ctx.strokeStyle = pal.accent
    ctx.lineWidth = 1.5
    ctx.beginPath()
    ctx.moveTo(mx, py0)
    ctx.lineTo(mx, py0 + plotH)
    ctx.stroke()
    ctx.restore()
  }

  for (const s of series) {
    ctx.strokeStyle = s.color
    ctx.lineWidth = s.width
    ctx.beginPath()
    let started = false
    for (let i = 0; i < xs.length; i += 1) {
      const xv = xs[i] ?? 0
      const yv = s.ys[i] ?? 0
      if (xv < xMin || xv > xMax || !Number.isFinite(yv) || yv <= 0) {
        started = false
        continue
      }
      const px = px0 + ((Math.log10(xv) - logXMin) / (logXMax - logXMin)) * plotW
      const py =
        py0 +
        (1 -
          (Math.log10(yv) - logYMin) / Math.max(1, logYMax - logYMin)) *
          plotH
      if (!started) {
        ctx.moveTo(px, py)
        started = true
      } else {
        ctx.lineTo(px, py)
      }
    }
    ctx.stroke()
  }
  ctx.restore()

  ctx.strokeStyle = pal.border
  ctx.lineWidth = 1
  ctx.strokeRect(px0, py0, plotW, plotH)

  // X tick labels (spaced so they never overlap)
  ctx.fillStyle = pal.muted
  ctx.font = `500 10.5px ${MONO}`
  ctx.textAlign = "center"
  ctx.textBaseline = "top"
  let lastLabelX = -1000
  for (const val of xTickVals) {
    const gx = px0 + ((Math.log10(val) - logXMin) / (logXMax - logXMin)) * plotW
    if (gx - lastLabelX >= 36) {
      ctx.fillText(formatTickVal(val), gx, py0 + plotH + 4)
      lastLabelX = gx
    }
  }

  // Axis labels
  ctx.fillStyle = pal.muted
  ctx.font = `600 11px ${SANS}`
  ctx.textAlign = "right"
  ctx.textBaseline = "bottom"
  ctx.fillText(xLabel, px0 + plotW, y + h - 4)

  ctx.textAlign = "left"
  ctx.textBaseline = "top"
  ctx.fillText(yLabel, px0 + 6, py0 + 5)
}

function drawHusidPanel(
  ctx: CanvasRenderingContext2D,
  opts: {
    x: number
    y: number
    w: number
    h: number
    title: string
    subtitle: string
    tArr: number[]
    values: number[]
    t5: number
    t75: number
    t95: number
    pal: Palette
  }
) {
  const { x, y, w, h, title, subtitle, tArr, values, t5, t75, t95, pal } = opts
  fillStrokeCard(ctx, x, y, w, h, pal.card, pal.border, 8)

  const topPad = 30
  const botPad = 34
  const leftPad = 52
  const rightPad = 14
  const plotW = w - leftPad - rightPad
  const plotH = h - topPad - botPad
  const px0 = x + leftPad
  const py0 = y + topPad

  ctx.textAlign = "left"
  ctx.textBaseline = "middle"
  ctx.fillStyle = pal.ink
  ctx.font = `700 14px ${SANS}`
  ctx.fillText(title, x + 14, y + 16)

  ctx.textAlign = "right"
  ctx.fillStyle = pal.accent
  ctx.font = `600 11.5px ${MONO}`
  ctx.fillText(subtitle, x + w - 14, y + 16)

  const tMax = tArr.length > 0 ? Math.max(tArr[tArr.length - 1] ?? 1, 1e-6) : 1
  ctx.fillStyle = pal.plotBg
  ctx.fillRect(px0, py0, plotW, plotH)

  ctx.save()
  ctx.beginPath()
  ctx.rect(px0, py0, plotW, plotH)
  ctx.clip()

  // D5-95 & D5-75 shading
  const x5 = px0 + (t5 / tMax) * plotW
  const x75 = px0 + (t75 / tMax) * plotW
  const x95 = px0 + (t95 / tMax) * plotW
  ctx.fillStyle = pal.husidFill
  ctx.fillRect(x5, py0, Math.max(1, x95 - x5), plotH)
  ctx.fillStyle =
    pal.bandAlpha > 0.3 ? "rgba(217, 119, 6, 0.20)" : "rgba(245, 158, 11, 0.16)"
  ctx.fillRect(x5, py0, Math.max(1, x75 - x5), plotH)

  // Horizontal grid
  ctx.strokeStyle = pal.grid
  ctx.lineWidth = 1
  for (const pct of [0.25, 0.5, 0.75, 0.95]) {
    const gy = py0 + (1 - pct) * plotH
    ctx.beginPath()
    ctx.moveTo(px0, gy)
    ctx.lineTo(px0 + plotW, gy)
    ctx.stroke()
  }

  // Curve
  if (tArr.length > 1 && values.length === tArr.length) {
    ctx.strokeStyle = pal.accent
    ctx.lineWidth = 2.2
    ctx.beginPath()
    for (let i = 0; i < tArr.length; i += 1) {
      const px = px0 + ((tArr[i] ?? 0) / tMax) * plotW
      const py = py0 + (1 - Math.max(0, Math.min(1, values[i] ?? 0))) * plotH
      if (i === 0) {
        ctx.moveTo(px, py)
      } else {
        ctx.lineTo(px, py)
      }
    }
    ctx.stroke()
  }
  ctx.restore()

  ctx.strokeStyle = pal.border
  ctx.lineWidth = 1
  ctx.strokeRect(px0, py0, plotW, plotH)

  // Y ticks
  ctx.fillStyle = pal.muted
  ctx.font = `500 10.5px ${MONO}`
  ctx.textAlign = "right"
  ctx.textBaseline = "middle"
  for (const pct of [0, 0.5, 1]) {
    ctx.fillText(`${Math.round(pct * 100)}%`, px0 - 6, py0 + (1 - pct) * plotH)
  }

  // X ticks
  ctx.textAlign = "center"
  ctx.textBaseline = "top"
  for (let i = 0; i <= 4; i += 1) {
    const frac = i / 4
    ctx.fillText(`${(frac * tMax).toFixed(0)}s`, px0 + frac * plotW, py0 + plotH + 4)
  }
}

function drawLpgmPanel(
  ctx: CanvasRenderingContext2D,
  opts: {
    t: (key: string) => string
    x: number
    y: number
    w: number
    h: number
    title: string
    periods: number[]
    sva: number[]
    classLevel: number
    maxSva: number
    svaByBand: number[]
    classByBand: number[]
    pal: Palette
  }
) {
  const {
    t,
    x,
    y,
    w,
    h,
    title,
    periods,
    sva,
    classLevel,
    maxSva,
    svaByBand,
    classByBand,
    pal,
  } = opts
  fillStrokeCard(ctx, x, y, w, h, pal.card, pal.border, 8)

  const topPad = 30
  const botPad = 48
  const leftPad = 62
  const rightPad = 16
  const plotW = w - leftPad - rightPad
  const plotH = h - topPad - botPad
  const px0 = x + leftPad
  const py0 = y + topPad

  ctx.textAlign = "left"
  ctx.textBaseline = "middle"
  ctx.fillStyle = pal.ink
  ctx.font = `700 14px ${SANS}`
  ctx.fillText(title, x + 14, y + 16)

  ctx.textAlign = "right"
  ctx.fillStyle = pal.accent
  ctx.font = `600 12px ${MONO}`
  ctx.fillText(
    `${fill(t("analysis.lpgm_class"), { n: String(classLevel) })}  ·  ${fill(t("analysis.peak_value"), { value: `Sva ${fmtNum(maxSva, 1)} cm/s` })}`,
    x + w - 14,
    y + 16
  )

  const pMin = 1.5
  const pMax = 8.0
  const yMax = niceCeil(Math.max(maxSva * 1.25, 20))

  ctx.fillStyle = pal.plotBg
  ctx.fillRect(px0, py0, plotW, plotH)

  ctx.save()
  ctx.beginPath()
  ctx.rect(px0, py0, plotW, plotH)
  ctx.clip()

  for (const b of LPGM_BANDS) {
    const lo = Math.max(0, b.lo)
    const hi = Math.min(yMax, b.hi)
    if (hi <= lo) {
      continue
    }
    const yTop = py0 + (1 - hi / yMax) * plotH
    const yBot = py0 + (1 - lo / yMax) * plotH
    ctx.globalAlpha = pal.bandAlpha
    ctx.fillStyle = b.color
    ctx.fillRect(px0, yTop, plotW, yBot - yTop)
    ctx.globalAlpha = 1
    if (b.label) {
      ctx.fillStyle = pal.muted
      ctx.font = `600 10px ${MONO}`
      ctx.textAlign = "right"
      ctx.textBaseline = "top"
      ctx.fillText(
        fill(t("analysis.lpgm_class"), { n: b.label }),
        px0 + plotW - 6,
        yTop + 3
      )
    }
  }

  // Spectrum curve
  if (periods.length > 1 && sva.length === periods.length) {
    ctx.strokeStyle = pal.traceMain
    ctx.lineWidth = 2.4
    ctx.beginPath()
    for (let i = 0; i < periods.length; i += 1) {
      const px = px0 + (((periods[i] ?? pMin) - pMin) / (pMax - pMin)) * plotW
      const py = py0 + (1 - Math.min(yMax, sva[i] ?? 0) / yMax) * plotH
      if (i === 0) {
        ctx.moveTo(px, py)
      } else {
        ctx.lineTo(px, py)
      }
    }
    ctx.stroke()
  }
  ctx.restore()

  ctx.strokeStyle = pal.border
  ctx.lineWidth = 1
  ctx.strokeRect(px0, py0, plotW, plotH)

  // Y ticks
  ctx.fillStyle = pal.muted
  ctx.font = `500 10.5px ${MONO}`
  ctx.textAlign = "right"
  ctx.textBaseline = "middle"
  for (const frac of [0, 0.5, 1]) {
    ctx.fillText(fmtNum(frac * yMax, 0), px0 - 6, py0 + (1 - frac) * plotH)
  }

  // Per-band (1s..7s) summary strip below plot
  const bandLabels = ["1s", "2s", "3s", "4s", "5s", "6s", "7s"]
  const pillGap = 8
  const pillW = (plotW - pillGap * (bandLabels.length - 1)) / bandLabels.length
  const pillY = py0 + plotH + 10
  const pillH = 28
  bandLabels.forEach((lbl, idx) => {
    const px = px0 + idx * (pillW + pillGap)
    const cls = classByBand[idx] ?? 0
    const val = svaByBand[idx] ?? 0
    const st = lpgmStyle(cls)
    fillStrokeCard(ctx, px, pillY, pillW, pillH, pal.cardAlt, pal.border, 4)
    roundRectPath(ctx, px + 4, pillY + 4, 20, 20, 3)
    ctx.fillStyle = st.bg
    ctx.fill()
    ctx.fillStyle = st.fg
    ctx.textAlign = "center"
    ctx.textBaseline = "middle"
    ctx.font = `700 11px ${MONO}`
    ctx.fillText(String(cls), px + 14, pillY + 14)

    ctx.textAlign = "left"
    ctx.fillStyle = pal.muted
    ctx.font = `600 10.5px ${MONO}`
    ctx.fillText(lbl, px + 29, pillY + 14)

    ctx.textAlign = "right"
    ctx.fillStyle = pal.ink
    ctx.font = `600 11px ${MONO}`
    ctx.fillText(`${fmtNum(val, 1)}`, px + pillW - 6, pillY + 14)
  })
}

function drawSummaryTablePanel(
  ctx: CanvasRenderingContext2D,
  opts: {
    x: number
    y: number
    w: number
    h: number
    a: GroundMotionAnalysis
    t: (key: string) => string
    pal: Palette
  }
) {
  const { x, y, w, h, a, t, pal } = opts
  fillStrokeCard(ctx, x, y, w, h, pal.card, pal.border, 8)

  const midX = x + Math.round(w * 0.52)

  // Left half: Peak ground-motion table
  ctx.textAlign = "left"
  ctx.textBaseline = "middle"
  ctx.fillStyle = pal.ink
  ctx.font = `700 13.5px ${SANS}`
  ctx.fillText(t("analysis.gm_table_title"), x + 14, y + 18)

  const cols = [x + 14, x + 232, x + 324, x + 416, midX - 18]
  const headers = ["", "NS", "EW", "UD", "3D"]
  ctx.fillStyle = pal.muted
  ctx.font = `600 11px ${MONO}`
  headers.forEach((hText, idx) => {
    ctx.textAlign = idx === 0 ? "left" : "right"
    ctx.fillText(hText, cols[idx] ?? x, y + 40)
  })

  const rows = [
    {
      label: "CWA PGA (gal)",
      vals: [
        formatSignificant(a.cwa.max_acc.ns),
        formatSignificant(a.cwa.max_acc.ew),
        formatSignificant(a.cwa.max_acc.ud),
        formatSignificant(a.cwa.pga_gal),
      ],
    },
    {
      label: "CWA PGV (cm/s)",
      vals: [
        formatSignificant(a.cwa.max_vel.ns),
        formatSignificant(a.cwa.max_vel.ew),
        formatSignificant(a.cwa.max_vel.ud),
        formatSignificant(a.cwa.pgv_cm_s),
      ],
    },
    {
      label: "CWA PGD (cm)",
      vals: [
        formatSignificant(a.cwa.max_disp.ns),
        formatSignificant(a.cwa.max_disp.ew),
        formatSignificant(a.cwa.max_disp.ud),
        formatSignificant(a.cwa.pgd_cm),
      ],
    },
    {
      label: "JMA PGA (gal)",
      vals: [
        formatSignificant(a.jma.max_acc.ns),
        formatSignificant(a.jma.max_acc.ew),
        formatSignificant(a.jma.max_acc.ud),
        formatSignificant(a.jma.pga_gal),
      ],
    },
    {
      label: `${t("analysis.dominant_freq")} (Hz)`,
      vals: [
        fmtNum(a.engineering.dominant_freq_hz.ns, 2),
        fmtNum(a.engineering.dominant_freq_hz.ew, 2),
        fmtNum(a.engineering.dominant_freq_hz.ud, 2),
        "—",
      ],
    },
  ]

  const rowStart = y + 60
  const rowStep = Math.min(24, (h - 68) / rows.length)
  rows.forEach((r, idx) => {
    const ry = rowStart + idx * rowStep
    ctx.strokeStyle = pal.grid
    ctx.lineWidth = 1
    ctx.beginPath()
    ctx.moveTo(x + 14, ry - rowStep / 2)
    ctx.lineTo(midX - 18, ry - rowStep / 2)
    ctx.stroke()

    ctx.textAlign = "left"
    ctx.fillStyle = pal.muted
    ctx.font = `500 11.5px ${SANS}`
    ctx.fillText(r.label, cols[0] ?? x, ry)

    r.vals.forEach((v, cIdx) => {
      ctx.textAlign = "right"
      ctx.fillStyle = cIdx === 3 ? pal.ink : pal.muted
      ctx.font = cIdx === 3 ? `700 11.5px ${MONO}` : `500 11.5px ${MONO}`
      ctx.fillText(v, cols[cIdx + 1] ?? x, ry)
    })
  })

  // Vertical divider
  ctx.strokeStyle = pal.border
  ctx.lineWidth = 1
  ctx.beginPath()
  ctx.moveTo(midX, y + 12)
  ctx.lineTo(midX, y + h - 12)
  ctx.stroke()

  // Right half: Engineering metrics + non-zero tier durations
  const rx = midX + 16
  ctx.textAlign = "left"
  ctx.fillStyle = pal.ink
  ctx.font = `700 13.5px ${SANS}`
  ctx.fillText(t("analysis.eng_table_title"), rx, y + 18)

  const metrics: [string, string][] = [
    [t("analysis.arias_intensity"), `${fmtNum(a.engineering.arias_total_m_s, 4)} m/s`],
    ["CAV", `${fmtNum(a.engineering.cav_cm_s, 1)} cm/s (${fmtNum(a.engineering.cav_g_s, 3)} g·s)`],
    [t("analysis.rms_acc"), `${fmtNum(a.engineering.rms_acc_gal, 2)} gal`],
    [
      "D5-95 / D5-75",
      `${fmtNum(a.engineering.d_5_95_s, 1)} s / ${fmtNum(a.engineering.d_5_75_s, 1)} s`,
    ],
    [
      t("analysis.bracketed_duration"),
      `≥5gal ${fmtNum(a.engineering.bracketed_5gal_s, 1)}s · ≥0.05g ${fmtNum(a.engineering.bracketed_005g_s, 1)}s`,
    ],
    [
      "HVSR",
      a.engineering.hvsr_f0_hz !== null && a.engineering.hvsr_a0 !== null
        ? `f₀ ${fmtNum(a.engineering.hvsr_f0_hz, 2)} Hz · A₀ ${fmtNum(a.engineering.hvsr_a0, 2)}`
        : "—",
    ],
  ]

  const kvColW = (x + w - rx - 14) / 2
  metrics.forEach(([k, v], idx) => {
    const col = idx % 2
    const row = Math.floor(idx / 2)
    const kx = rx + col * kvColW
    const ky = y + 44 + row * 34
    ctx.textAlign = "left"
    ctx.fillStyle = pal.muted
    ctx.font = `500 10.5px ${SANS}`
    ctx.fillText(k, kx, ky)
    ctx.fillStyle = pal.ink
    ctx.font = `600 11.5px ${MONO}`
    ctx.fillText(truncateText(ctx, v, kvColW - 10), kx, ky + 14)
  })

  // Non-zero CWA/JMA tier duration strip at bottom right
  const activeDurs = a.durations
    .filter((d) => d.cwa_s > 0.05 || d.jma_s > 0.05)
    .map((d) => `${d.level}(CWA ${d.cwa_s.toFixed(1)}s / JMA ${d.jma_s.toFixed(1)}s)`)
  if (activeDurs.length > 0) {
    ctx.textAlign = "left"
    ctx.fillStyle = pal.muted
    ctx.font = `500 10.5px ${MONO}`
    ctx.fillText(
      truncateText(ctx, activeDurs.join(" · "), x + w - rx - 14),
      rx,
      y + h - 14
    )
  }
}
