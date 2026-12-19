import type { ReportTheme } from "@/engine/client.ts"
import {
  SCALE_RING,
  scaleNeedsRing,
  type ScaleStyle,
} from "@/lib/intensityScale.ts"
import { fontStack, UI_FONT_FALLBACK_PX } from "@/lib/uiFont.ts"
import {
  analysisPalette,
  CHART_HEIGHT_PX,
  drawChartPanel,
  fitText,
  withAlpha,
  type AnalysisPalette,
  type ChartFonts,
} from "./AnalysisCharts.tsx"
import type { AnalysisView, ChartPanel, Tone } from "./analysisView.ts"

/**
 * The analysis share picture: the window's view model (`analysisView.ts`)
 * laid out on a fixed 2400×1760 canvas. Every text, number, colour and
 * panel comes from that model; the charts are drawn by the window's own
 * `drawChartPanel`, scaled, so the picture and the window cannot differ.
 * Only the layout and the picture's chrome (the brand pill, card frames)
 * are this file's.
 */

export const ANALYSIS_SHARE_WIDTH = 2400
export const ANALYSIS_SHARE_HEIGHT = 1760

/** The charts at the window's compact-density sizes, scaled up 1.2×: the same picture in every density. */
const CHART_SCALE = 1.2
const CHART_FONTS: ChartFonts = {
  px: (size) => UI_FONT_FALLBACK_PX[size],
  font: (size, kind, weight) => {
    const px = UI_FONT_FALLBACK_PX[size]
    return weight === undefined
      ? `${px}px ${fontStack(kind)}`
      : `${weight} ${px}px ${fontStack(kind)}`
  },
}

/** The page's font stacks (`--font-sans`, `--font-mono`), at the picture's own sizes. */
const SANS = fontStack("sans")
const MONO = fontStack("mono")

const PAD = 32
const FULL_W = ANALYSIS_SHARE_WIDTH - PAD * 2
const GAP = 12
const HEADER_Y = 24
const HEADER_H = 74
const BANNER_Y = 110
const BANNER_H = 44
const CARDS_Y = 166
const CARDS_H = 104
const BODY_Y = 284
/** Room for three components' response rows. */
const FOOTER_H = 156
const FOOTER_Y = ANALYSIS_SHARE_HEIGHT - 24 - FOOTER_H
const BODY_H = FOOTER_Y - 14 - BODY_Y
const LEFT_W = 1172
const COL_GAP = 20
const RIGHT_X = PAD + LEFT_W + COL_GAP
const RIGHT_W = FULL_W - LEFT_W - COL_GAP
const FOURIER_H = 280
const RESPONSE_H = 300
const ENGINEERING_H = 330

/** The saved PNG's default name: the view's stem and the picture's theme. */
export function buildAnalysisShareFileName(
  view: AnalysisView,
  theme: ReportTheme
): string {
  return `${view.header.fileStem}_${theme}.png`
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

function fillStroke(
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

function card(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  pal: AnalysisPalette,
  r = 8
) {
  fillStroke(ctx, x, y, w, h, pal.panel, pal.line, r)
}

/** One line of text, vertically centred on `y`, cut to `maxWidth` when given. */
function text(
  ctx: CanvasRenderingContext2D,
  value: string,
  x: number,
  y: number,
  font: string,
  color: string,
  align: CanvasTextAlign = "left",
  maxWidth?: number
) {
  ctx.font = font
  ctx.fillStyle = color
  ctx.textAlign = align
  ctx.textBaseline = "middle"
  ctx.fillText(
    maxWidth === undefined ? value : fitText(ctx, value, maxWidth),
    x,
    y
  )
}

function toneColor(pal: AnalysisPalette, tone: Tone): string {
  return tone === "ok" ? pal.ok : pal.warn
}

/** A small rounded label; returns where it ends. */
function pill(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  label: string,
  ink: string,
  fill: string,
  stroke: string
): number {
  ctx.font = `600 14px ${SANS}`
  const w = ctx.measureText(label).width + 20
  roundRectPath(ctx, x, y, w, 26, 4)
  ctx.fillStyle = fill
  ctx.fill()
  ctx.strokeStyle = stroke
  ctx.lineWidth = 1
  ctx.stroke()
  text(ctx, label, x + w / 2, y + 13, `600 14px ${SANS}`, ink, "center")
  return x + w
}

/** A pill coloured by a status tone (the window's `border-ok/50 bg-ok/10`). */
function tonePill(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  label: string,
  tone: Tone,
  pal: AnalysisPalette
): number {
  const c = toneColor(pal, tone)
  return pill(ctx, x, y, label, pal.text, withAlpha(c, 0.12), withAlpha(c, 0.5))
}

/**
 * A scale level in its colour; neutral (raised) for a scale with no value.
 * On `surface`, a class colour below 3:1 gets the 1.5 px ring
 * (docs/CHARTS.md section 1.3), as in the window.
 */
function scaleBadge(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  style: ScaleStyle | null,
  label: string,
  fontPx: number,
  pal: AnalysisPalette,
  surface: string
) {
  roundRectPath(ctx, x, y, w, h, Math.min(8, h / 4))
  ctx.fillStyle = style ? style.bg : pal.raised
  ctx.fill()
  if (style && scaleNeedsRing(style.bg, surface)) {
    ctx.strokeStyle = pal.ring
    ctx.lineWidth = SCALE_RING.widthPx * CHART_SCALE
    ctx.stroke()
  }
  text(
    ctx,
    label,
    x + w / 2,
    y + h / 2 + 1,
    `700 ${fontPx}px ${MONO}`,
    style ? style.fg : pal.text,
    "center"
  )
}

/** A chart panel, drawn by the window's own function at `CHART_SCALE`. */
function chart(
  ctx: CanvasRenderingContext2D,
  panel: ChartPanel,
  x: number,
  y: number,
  w: number,
  h: number,
  pal: AnalysisPalette
) {
  ctx.save()
  ctx.translate(x, y)
  ctx.scale(CHART_SCALE, CHART_SCALE)
  drawChartPanel(ctx, w / CHART_SCALE, h / CHART_SCALE, panel, pal, CHART_FONTS)
  ctx.restore()
}

function drawHeader(
  ctx: CanvasRenderingContext2D,
  view: AnalysisView,
  pal: AnalysisPalette
) {
  const { header } = view
  card(ctx, PAD, HEADER_Y, FULL_W, HEADER_H, pal, 10)

  roundRectPath(ctx, PAD + 18, HEADER_Y + 18, 152, 38, 6)
  ctx.fillStyle = pal.accent
  ctx.fill()
  ctx.fillStyle = pal.accentText
  ctx.font = `700 20px ${SANS}`
  ctx.textAlign = "center"
  ctx.textBaseline = "middle"
  ctx.fillText("QuakeNeko", PAD + 18 + 76, HEADER_Y + 37)

  const identX = PAD + 188
  ctx.textAlign = "left"
  ctx.fillStyle = pal.text
  ctx.font = `700 28px ${MONO}`
  ctx.fillText(header.ident, identX, HEADER_Y + 30)
  let x = identX + ctx.measureText(header.ident).width + 16
  x = pill(ctx, x, HEADER_Y + 17, header.mode, pal.muted, pal.raised, pal.line)
  tonePill(
    ctx,
    x + 10,
    HEADER_Y + 17,
    header.components.label,
    header.components.tone,
    pal
  )

  ctx.font = `500 18px ${MONO}`
  const samplingW = ctx.measureText(header.sampling).width
  text(
    ctx,
    header.sampling,
    PAD + FULL_W - 20,
    HEADER_Y + HEADER_H / 2,
    `500 18px ${MONO}`,
    pal.muted,
    "right"
  )

  const station = [header.stationName, header.coords]
    .filter((part): part is string => Boolean(part))
    .join("  ·  ")
  text(
    ctx,
    station,
    identX,
    HEADER_Y + 57,
    `500 17px ${SANS}`,
    pal.muted,
    "left",
    PAD + FULL_W - 40 - samplingW - identX
  )
}

/** The window's status banner: calibration, the span, the engine's warnings. */
function drawBanner(
  ctx: CanvasRenderingContext2D,
  view: AnalysisView,
  pal: AnalysisPalette
) {
  const { header } = view
  const tone = toneColor(pal, header.status.tone)
  const cy = BANNER_Y + BANNER_H / 2
  fillStroke(ctx, PAD, BANNER_Y, FULL_W, BANNER_H, pal.panel, pal.line, 8)
  fillStroke(
    ctx,
    PAD,
    BANNER_Y,
    FULL_W,
    BANNER_H,
    withAlpha(tone, 0.1),
    withAlpha(tone, 0.4),
    8
  )
  ctx.beginPath()
  ctx.arc(PAD + 24, cy, 7, 0, Math.PI * 2)
  ctx.fillStyle = tone
  ctx.fill()

  let x = PAD + 42
  text(ctx, header.status.label, x, cy, `600 17px ${SANS}`, pal.text)
  x += ctx.measureText(header.status.label).width + 18
  text(ctx, header.span, x, cy, `500 15px ${MONO}`, pal.muted)
  x += ctx.measureText(header.span).width + 24
  if (header.warnings.length > 0) {
    text(
      ctx,
      header.warnings.join(" · "),
      x,
      cy,
      `500 15px ${SANS}`,
      pal.warn,
      "left",
      PAD + FULL_W - 16 - x
    )
  }
}

function drawCards(
  ctx: CanvasRenderingContext2D,
  view: AnalysisView,
  pal: AnalysisPalette
) {
  const count = view.cards.length
  const cardGap = 14
  const cardW = (FULL_W - cardGap * (count - 1)) / count
  view.cards.forEach((c, idx) => {
    const cx = PAD + idx * (cardW + cardGap)
    card(ctx, cx, CARDS_Y, cardW, CARDS_H, pal)
    const box = 70
    const bx = cx + 16
    const by = CARDS_Y + (CARDS_H - box) / 2
    const badgePx = c.badge.length >= 4 ? 19 : c.badge.length >= 3 ? 22 : 28
    scaleBadge(ctx, bx, by, box, box, c.style, c.badge, badgePx, pal, pal.panel)

    const tx = bx + box + 14
    const maxW = cx + cardW - tx - 12
    text(
      ctx,
      c.title,
      tx,
      CARDS_Y + 25,
      `600 14px ${SANS}`,
      pal.muted,
      "left",
      maxW
    )
    text(
      ctx,
      c.primary,
      tx,
      CARDS_Y + 55,
      `700 25px ${MONO}`,
      pal.text,
      "left",
      maxW
    )
    text(
      ctx,
      c.sub,
      tx,
      CARDS_Y + 83,
      `500 13px ${MONO}`,
      pal.muted,
      "left",
      maxW
    )
  })
}

/** Acceleration, velocity, displacement, PGA, PGV, JMA realtime: the window's left column. */
function drawLeftColumn(
  ctx: CanvasRenderingContext2D,
  view: AnalysisView,
  pal: AnalysisPalette
) {
  card(ctx, PAD, BODY_Y, LEFT_W, BODY_H, pal)
  const inner = 12
  const gap = 10
  const panels: ChartPanel[] = [...view.waveforms, ...view.amplitudes]
  // The window's canvas heights, in proportion.
  const weights = panels.map((p) =>
    p.kind === "triaxial" ? CHART_HEIGHT_PX.triaxial : CHART_HEIGHT_PX.amplitude
  )
  const total = weights.reduce((sum, w) => sum + w, 0)
  const avail = BODY_H - inner * 2 - gap * (panels.length - 1)
  let y = BODY_Y + inner
  panels.forEach((panel, i) => {
    const h = (avail * (weights[i] ?? 0)) / total
    chart(ctx, panel, PAD + inner, y, LEFT_W - inner * 2, h, pal)
    y += h + gap
  })
}

function drawLpgmBands(
  ctx: CanvasRenderingContext2D,
  bands: NonNullable<AnalysisView["engineering"]["lpgmBands"]>,
  x: number,
  y: number,
  w: number,
  h: number,
  pal: AnalysisPalette
) {
  const gap = 8
  const cellW = (w - gap * (bands.length - 1)) / bands.length
  bands.forEach((band, i) => {
    const cx = x + i * (cellW + gap)
    fillStroke(ctx, cx, y, cellW, h, pal.page, pal.line, 4)
    scaleBadge(
      ctx,
      cx + 8,
      y + (h - 26) / 2,
      26,
      26,
      band.style,
      String(band.cls),
      14,
      pal,
      pal.page
    )
    text(ctx, band.label, cx + 42, y + h / 2, `600 13px ${MONO}`, pal.muted)
    text(
      ctx,
      band.value,
      cx + cellW - 8,
      y + h / 2,
      `600 14px ${MONO}`,
      pal.text,
      "right",
      cellW - 80
    )
  })
}

/** The peaks table, the engineering metrics and the tier durations. */
function drawTables(
  ctx: CanvasRenderingContext2D,
  view: AnalysisView,
  x: number,
  y: number,
  w: number,
  h: number,
  pal: AnalysisPalette
) {
  card(ctx, x, y, w, h, pal)
  const half = Math.round(w * 0.52)

  // Peaks: label, NS, EW, UD, vector (right-aligned).
  text(ctx, view.peaks.title, x + 16, y + 20, `700 15px ${SANS}`, pal.text)
  const valueRight = [x + 300, x + 390, x + 480, x + half - 20]
  view.peaks.columns.forEach((column, i) => {
    if (i === 0) {
      text(
        ctx,
        column,
        x + 16,
        y + 42,
        `600 12px ${SANS}`,
        pal.muted,
        "left",
        190
      )
    } else {
      text(
        ctx,
        column,
        valueRight[i - 1] ?? x,
        y + 42,
        `600 12px ${SANS}`,
        pal.muted,
        "right",
        84
      )
    }
  })
  view.peaks.rows.forEach((row, r) => {
    const ry = y + 64 + r * 22
    ctx.strokeStyle = pal.grid
    ctx.lineWidth = 1
    ctx.beginPath()
    ctx.moveTo(x + 16, ry - 11)
    ctx.lineTo(x + half - 20, ry - 11)
    ctx.stroke()
    text(ctx, row.label, x + 16, ry, `500 13px ${SANS}`, pal.muted, "left", 200)
    row.values.forEach((value, i) => {
      text(
        ctx,
        value,
        valueRight[i] ?? x,
        ry,
        i === 3 ? `700 13px ${MONO}` : `500 13px ${MONO}`,
        i === 3 ? pal.text : pal.muted,
        "right",
        84
      )
    })
  })

  const durTop = y + h - 88
  ctx.strokeStyle = pal.line
  ctx.lineWidth = 1
  ctx.beginPath()
  ctx.moveTo(x + half, y + 12)
  ctx.lineTo(x + half, durTop - 12)
  ctx.stroke()

  // Engineering metrics, two columns.
  const rx = x + half + 16
  text(ctx, view.metrics.title, rx, y + 20, `700 15px ${SANS}`, pal.text)
  const colW = (x + w - 14 - rx) / 2
  view.metrics.items.forEach((item, i) => {
    const kx = rx + (i % 2) * colW
    const ky = y + 44 + Math.floor(i / 2) * 44
    text(
      ctx,
      item.key,
      kx,
      ky,
      `500 12px ${SANS}`,
      pal.muted,
      "left",
      colW - 10
    )
    text(
      ctx,
      item.value,
      kx,
      ky + 18,
      `600 13px ${MONO}`,
      pal.text,
      "left",
      colW - 10
    )
  })

  // Tier durations: every level, as the window lists them.
  text(ctx, view.durations.title, x + 16, durTop, `700 15px ${SANS}`, pal.text)
  const items = view.durations.items
  const gap = 6
  const cellY = durTop + 14
  const cellH = h - (cellY - y) - 10
  const cellW =
    (w - 28 - gap * Math.max(0, items.length - 1)) / Math.max(1, items.length)
  items.forEach((d, i) => {
    const cx = x + 14 + i * (cellW + gap)
    fillStroke(ctx, cx, cellY, cellW, cellH, pal.page, pal.line, 4)
    scaleBadge(
      ctx,
      cx + 6,
      cellY + 6,
      30,
      20,
      d.style,
      d.level,
      12,
      pal,
      pal.page
    )
    text(
      ctx,
      d.cwa,
      cx + 6,
      cellY + 36,
      `500 12px ${MONO}`,
      pal.muted,
      "left",
      cellW - 10
    )
    text(
      ctx,
      d.jma,
      cx + 6,
      cellY + 52,
      `500 12px ${MONO}`,
      pal.muted,
      "left",
      cellW - 10
    )
  })
}

/** Fourier, the chosen response spectrum, the open engineering panel, the tables. */
function drawRightColumn(
  ctx: CanvasRenderingContext2D,
  view: AnalysisView,
  pal: AnalysisPalette
) {
  const inner = 12
  const chartW = RIGHT_W - inner * 2
  let y = BODY_Y

  card(ctx, RIGHT_X, y, RIGHT_W, FOURIER_H, pal)
  chart(
    ctx,
    view.fourier,
    RIGHT_X + inner,
    y + inner,
    chartW,
    FOURIER_H - inner * 2,
    pal
  )
  y += FOURIER_H + GAP

  card(ctx, RIGHT_X, y, RIGHT_W, RESPONSE_H, pal)
  text(
    ctx,
    view.response.heading,
    RIGHT_X + 16,
    y + 23,
    `600 15px ${SANS}`,
    pal.muted
  )
  const mode = view.response.options.find((o) => o.id === view.response.mode)
  if (mode) {
    ctx.font = `600 14px ${SANS}`
    const modeW = ctx.measureText(mode.label).width + 20
    pill(
      ctx,
      RIGHT_X + RIGHT_W - 14 - modeW,
      y + 10,
      mode.label,
      pal.text,
      pal.raised,
      pal.line
    )
  }
  chart(
    ctx,
    view.response.panel,
    RIGHT_X + inner,
    y + 40,
    chartW,
    RESPONSE_H - 40 - inner,
    pal
  )
  y += RESPONSE_H + GAP

  card(ctx, RIGHT_X, y, RIGHT_W, ENGINEERING_H, pal)
  const tab = view.engineering.tabs.find((o) => o.id === view.engineering.tab)
  if (tab) {
    pill(ctx, RIGHT_X + 14, y + 10, tab.label, pal.text, pal.raised, pal.line)
  }
  const bands = view.engineering.lpgmBands
  const stripH = bands ? 44 : 0
  const chartH = ENGINEERING_H - 42 - inner - (bands ? stripH + 8 : 0)
  chart(
    ctx,
    view.engineering.panel,
    RIGHT_X + inner,
    y + 42,
    chartW,
    chartH,
    pal
  )
  if (bands) {
    drawLpgmBands(
      ctx,
      bands,
      RIGHT_X + inner,
      y + ENGINEERING_H - inner - stripH,
      chartW,
      stripH,
      pal
    )
  }
  y += ENGINEERING_H + GAP

  drawTables(ctx, view, RIGHT_X, y, RIGHT_W, BODY_Y + BODY_H - y, pal)
}

/** The window's response audit: deconvolution settings and one row per component. */
function drawResponses(
  ctx: CanvasRenderingContext2D,
  view: AnalysisView,
  pal: AnalysisPalette
) {
  const { responses } = view
  card(ctx, PAD, FOOTER_Y, FULL_W, FOOTER_H, pal)
  const x0 = PAD + 16
  const right = PAD + FULL_W - 16

  text(
    ctx,
    view.header.watermark,
    right,
    FOOTER_Y + 22,
    `600 14px ${SANS}`,
    pal.text,
    "right"
  )
  const watermarkW = ctx.measureText(view.header.watermark).width
  text(ctx, responses.title, x0, FOOTER_Y + 22, `700 15px ${SANS}`, pal.text)
  const titleW = ctx.measureText(responses.title).width
  if (responses.deconv) {
    const dx = x0 + titleW + 20
    text(
      ctx,
      responses.deconv,
      dx,
      FOOTER_Y + 22,
      `500 13px ${MONO}`,
      pal.muted,
      "left",
      right - watermarkW - 24 - dx
    )
  }

  const cols = [0, 70, 300, 600, 1300, 1840].map((dx) => x0 + dx)
  const colEnd = (i: number) => (cols[i + 1] ?? right) - 12
  responses.columns.forEach((column, i) => {
    if (i === 6) {
      text(
        ctx,
        column,
        right,
        FOOTER_Y + 48,
        `600 12px ${SANS}`,
        pal.muted,
        "right"
      )
    } else {
      text(
        ctx,
        column,
        cols[i] ?? x0,
        FOOTER_Y + 48,
        `600 12px ${SANS}`,
        pal.muted,
        "left",
        colEnd(i) - (cols[i] ?? x0)
      )
    }
  })
  responses.rows.forEach((row, r) => {
    const ry = FOOTER_Y + 74 + r * 26
    const cell = (i: number, value: string, color: string, weight = 500) =>
      text(
        ctx,
        value,
        cols[i] ?? x0,
        ry,
        `${weight} 13px ${MONO}`,
        color,
        "left",
        colEnd(i) - (cols[i] ?? x0)
      )
    cell(0, row.axis, pal.text, 700)
    cell(1, row.nslc, pal.text)
    let sx = tonePill(ctx, cols[2] ?? x0, ry - 13, row.status, row.tone, pal)
    if (row.temporary) {
      sx = pill(
        ctx,
        sx + 6,
        ry - 13,
        row.temporary,
        pal.text,
        withAlpha(pal.accent, 0.1),
        withAlpha(pal.accent, 0.5)
      )
    }
    cell(3, row.file, pal.muted)
    cell(4, row.epoch, pal.muted)
    cell(5, row.units, pal.text)
    text(ctx, row.sensitivity, right, ry, `500 13px ${MONO}`, pal.text, "right")
  })
}

/**
 * Draws the share picture of `view` onto a 2400×1760 context in `pal`'s
 * theme. Exported apart from the PNG encoding so a test can read what it
 * draws.
 */
export function drawAnalysisShare(
  ctx: CanvasRenderingContext2D,
  view: AnalysisView,
  pal: AnalysisPalette
) {
  ctx.fillStyle = pal.page
  ctx.fillRect(0, 0, ANALYSIS_SHARE_WIDTH, ANALYSIS_SHARE_HEIGHT)
  drawHeader(ctx, view, pal)
  drawBanner(ctx, view, pal)
  drawCards(ctx, view, pal)
  drawLeftColumn(ctx, view, pal)
  drawRightColumn(ctx, view, pal)
  drawResponses(ctx, view, pal)
}

/**
 * Renders the share picture of `view` (the window's current view model)
 * offscreen and returns the PNG's base64 bytes, without the
 * `data:image/png;base64,` prefix.
 */
export function renderAnalysisSharePng(opts: {
  view: AnalysisView
  theme: ReportTheme
}): string {
  const canvas = document.createElement("canvas")
  canvas.width = ANALYSIS_SHARE_WIDTH
  canvas.height = ANALYSIS_SHARE_HEIGHT
  const ctx = canvas.getContext("2d")
  if (!ctx) {
    throw new Error("Canvas 2D context unavailable")
  }
  drawAnalysisShare(ctx, opts.view, analysisPalette(opts.theme))
  const dataUrl = canvas.toDataURL("image/png")
  const comma = dataUrl.indexOf(",")
  return comma >= 0 ? dataUrl.slice(comma + 1) : dataUrl
}
