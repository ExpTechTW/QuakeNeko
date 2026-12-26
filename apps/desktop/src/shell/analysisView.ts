import type {
  AxisPeaks,
  ChannelAnalysisReport,
  ComponentCalibrationInfo,
  GroundMotionAnalysis,
} from "@/engine/client.ts"
import { localClock, localStamp, zoneLabel } from "@/event/format.ts"
import { fill } from "@/i18n/index.ts"
import {
  cwaOldStyle,
  intensityStepStyle,
  lpgmClassStyle,
  romanLevelStyle,
  type ScaleStyle,
} from "@/lib/intensityScale.ts"
import { formatSignificant } from "@/lib/significant.ts"

/**
 * What the analysis window and its share image show, derived once from the
 * engine's analysis and the window's own choices (which response spectrum,
 * which engineering tab). Every label, number, unit, scale colour, axis
 * range and which rows or panels exist is decided here; the window's React
 * and the share image's canvas only lay it out, and both draw the charts
 * with the same functions (`drawChartPanel` in `AnalysisCharts.tsx`). Colours
 * that follow the theme are roles (`CurveColor`, `Tone`), resolved by the
 * theme's `analysisPalette`; intensity colours come from
 * `lib/intensityScale.ts` and are the same in both themes.
 */

/** The window's choices that change what is shown. */
export interface AnalysisUiState {
  /** Which response spectrum the response-spectra panel shows. */
  spectrum: ResponseSpectrumMode
  /** Which engineering panel is open. */
  engineering: EngineeringTab
}

type ResponseSpectrumMode = "sv" | "sa"
type EngineeringTab = "lpgm" | "hvsr" | "husid"

export const DEFAULT_ANALYSIS_UI: AnalysisUiState = {
  spectrum: "sv",
  engineering: "lpgm",
}

/** What the view is built with: the window's language and display zone. */
interface AnalysisViewContext {
  t: (key: string) => string
  offsetSeconds: number
}

/** A status colour role: the theme's `--ok` or `--warn`. */
export type Tone = "ok" | "warn"

/** A curve's colour role, resolved by the theme's palette. */
export type CurveColor = "ns" | "ew" | "ud" | "horizontal" | "trace"

/** Where a time axis starts and how its clock labels read. */
export interface TimeAxis {
  startEpoch: number
  durationS: number
  offsetSeconds: number
}

/**
 * A class of an intensity scale on a chart (docs/CHARTS.md section 2.8): a
 * reference region on the chart's own scale, from `lo` to `hi` (`Infinity`
 * when the class has no top), drawn as boundary lines, a fill of at most 8 %
 * and a chip in the class's colour. Class 0 is never one.
 */
export interface ClassBand {
  lo: number
  hi: number
  /** The class as the chip reads it: `3`, `5-`. */
  label: string
  style: ScaleStyle
}

/** The value a chart is about: a ringed marker and its label (section 2.6). */
export interface ChartPeak {
  /** Seconds from the window's start on a time axis; Hz or s on a spectrum. */
  x: number
  y: number
  /** What the marker reads; empty for a marker another label names. */
  label: string
  color: CurveColor
}

/** Three stacked strips (NS / EW / UD) on one symmetric scale. */
export interface TriaxialPanel {
  kind: "triaxial"
  id: "acc" | "vel" | "disp"
  title: string
  /** The metadata line under the title (section 2.1). */
  meta: string
  /** The y axis title with its unit: `Acceleration (gal)`. */
  yTitle: string
  unit: string
  time: TimeAxis
  t_s: number[]
  rows: {
    label: "NS" | "EW" | "UD"
    color: "ns" | "ew" | "ud"
    values: number[]
    /** The strip's largest absolute value, or none on a flat strip. */
    peak: ChartPeak | null
  }[]
  /** The strips run from −yLimit to +yLimit. */
  yLimit: number
}

/** One scalar series over an intensity scale's classes. */
export interface AmplitudePanel {
  kind: "amplitude"
  id: "pga" | "pgv" | "jma"
  title: string
  meta: string
  yTitle: string
  /** The boundary labels' unit; empty for an intensity. */
  unit: string
  time: TimeAxis
  t_s: number[]
  values: number[]
  bands: ClassBand[]
  yMax: number
  /** Whole-number ticks only (an intensity axis). */
  integerTicks: boolean
  peak: ChartPeak | null
  note: string | null
}

interface SpectrumCurve {
  label: string
  values: number[]
  color: CurveColor
  width: number
}

/** A spectrum over a log x axis (Fourier, Sv / Sa, H/V). */
export interface SpectrumPanel {
  kind: "spectrum"
  id: "fourier" | "sv" | "sa" | "hvsr"
  title: string
  meta: string
  xTitle: string
  yTitle: string
  x: number[]
  xMin: number
  xMax: number
  yLog: boolean
  yLo: number
  yHi: number
  curves: SpectrumCurve[]
  /** The extreme the chart is about, labelled with its x and value. */
  peak: ChartPeak | null
  /** A vertical reference line (HVSR f₀) with its label. */
  reference: { x: number; label: string } | null
  note: string | null
}

/** Husid's normalised Arias energy (percent) on the clock, with D₅, D₇₅, D₉₅. */
export interface HusidPanel {
  kind: "husid"
  id: "husid"
  title: string
  meta: string
  yTitle: string
  time: TimeAxis
  t_s: number[]
  /** Percent, 0–100. */
  values: number[]
  /** D₅, D₇₅, D₉₅: seconds from the start, labelled with their clock times. */
  marks: { t: number; label: string }[]
  /** The D₅–D₉₅ duration between its bounds. */
  span: { t0: number; t1: number; label: string } | null
}

/** The long-period Sva curve over the LPGM classes. */
export interface LpgmPanel {
  kind: "lpgm"
  id: "lpgm"
  title: string
  meta: string
  xTitle: string
  yTitle: string
  unit: string
  periods: number[]
  sva: number[]
  pMin: number
  pMax: number
  yMax: number
  bands: ClassBand[]
  peak: ChartPeak | null
}

export type ChartPanel =
  TriaxialPanel | AmplitudePanel | SpectrumPanel | HusidPanel | LpgmPanel

export interface IntensityCardView {
  id: "cwa" | "cwa_old" | "jma" | "lpgm" | "csis" | "mmi"
  title: string
  badge: string
  /** The scale's colour; none for a scale with no value (drawn neutral). */
  style: ScaleStyle | null
  primary: string
  sub: string
}

export interface AnalysisView {
  header: {
    ident: string
    stationName: string
    coords: string | null
    components: { label: string; tone: Tone }
    sampling: string
    mode: string
    status: { label: string; tone: Tone }
    span: string
    warnings: string[]
    watermark: string
    /** The share PNG's file name without the theme and extension. */
    fileStem: string
  }
  cards: IntensityCardView[]
  waveforms: TriaxialPanel[]
  amplitudes: AmplitudePanel[]
  fourier: SpectrumPanel
  response: {
    heading: string
    mode: ResponseSpectrumMode
    options: { id: ResponseSpectrumMode; label: string }[]
    panel: SpectrumPanel
  }
  engineering: {
    tab: EngineeringTab
    tabs: { id: EngineeringTab; label: string }[]
    panel: LpgmPanel | SpectrumPanel | HusidPanel
    /** The 1 s … 7 s period bands under the LPGM chart; only on that tab. */
    lpgmBands:
      { label: string; cls: number; style: ScaleStyle; value: string }[] | null
  }
  peaks: {
    title: string
    columns: string[]
    rows: { label: string; values: [string, string, string, string] }[]
  }
  metrics: { title: string; items: { key: string; value: string }[] }
  durations: {
    title: string
    items: { level: string; style: ScaleStyle; cwa: string; jma: string }[]
  }
  responses: {
    title: string
    deconv: string | null
    columns: string[]
    rows: {
      axis: string
      nslc: string
      status: string
      tone: Tone
      temporary: string | null
      file: string
      epoch: string
      units: string
      sensitivity: string
    }[]
  }
}

/** `NET.STA[.LOC].BAND`, the station's instrument as the window names it. */
export function analysisIdent(
  report: Pick<ChannelAnalysisReport, "net" | "sta" | "loc" | "band">
): string {
  return `${report.net}.${report.sta}${report.loc ? `.${report.loc}` : ""}.${report.band}`
}

/**
 * An intensity cut (not rounded) to one decimal, as JMA publishes it and as
 * the engine's class is taken (`jma_class`): 4.48 reads 4.4.
 */
export function floor1(v: number): string {
  if (!Number.isFinite(v)) {
    return "—"
  }
  return (Math.floor(Math.round(v * 100) / 10) / 10).toFixed(1)
}

/**
 * A setting or axis value with up to four significant digits and no
 * trailing zeros (`formatSignificant` trimmed): 0.01, 45, 2.5.
 */
export function formatPlain(v: number): string {
  const s = formatSignificant(v)
  return s.includes(".") ? s.replace(/\.?0+$/, "") : s
}

/** A chart's round upper limit at or above `v`: 1.2, 2, 2.5, 5 or 10 times a power of ten. */
export function niceMax(v: number): number {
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

function stepBand(lo: number, hi: number, label: string): ClassBand {
  return { lo, hi, label, style: intensityStepStyle(label) }
}

/**
 * CWA 2020 PGA classes 1–4 (gal, `qn_dsp::intensity::CWA_PGA_BOUNDS`); from
 * 80 gal the class is read from PGV, so the PGA chart's classes stop there.
 */
export const CWA_PGA_BANDS: readonly ClassBand[] = [
  stepBand(0.8, 2.5, "1"),
  stepBand(2.5, 8, "2"),
  stepBand(8, 25, "3"),
  stepBand(25, 80, "4"),
]

/** CWA 2020 PGV classes (cm/s, `CWA_PGV_BOUNDS`), used once PGA reaches 80 gal. */
export const CWA_PGV_BANDS: readonly ClassBand[] = [
  stepBand(0, 15, "4"),
  stepBand(15, 30, "5-"),
  stepBand(30, 50, "5+"),
  stepBand(50, 80, "6-"),
  stepBand(80, 140, "6+"),
  stepBand(140, Number.POSITIVE_INFINITY, "7"),
]

/** JMA instrumental intensity classes 1–7 (`JMA_LOWER_BOUNDS`). */
export const JMA_BANDS: readonly ClassBand[] = [
  stepBand(0.5, 1.5, "1"),
  stepBand(1.5, 2.5, "2"),
  stepBand(2.5, 3.5, "3"),
  stepBand(3.5, 4.5, "4"),
  stepBand(4.5, 5, "5-"),
  stepBand(5, 5.5, "5+"),
  stepBand(5.5, 6, "6-"),
  stepBand(6, 6.5, "6+"),
  stepBand(6.5, Number.POSITIVE_INFINITY, "7"),
]

/** JMA LPGM classes 1–4 (Sva cm/s, `lpgm_class`). */
export const LPGM_BANDS: readonly ClassBand[] = [
  { lo: 5, hi: 15, label: "1", style: lpgmClassStyle(1) },
  { lo: 15, hi: 50, label: "2", style: lpgmClassStyle(2) },
  { lo: 50, hi: 100, label: "3", style: lpgmClassStyle(3) },
  {
    lo: 100,
    hi: Number.POSITIVE_INFINITY,
    label: "4",
    style: lpgmClassStyle(4),
  },
]

/** The NS / EW / UD order of the component axes (`1`, `2`, `3` for unoriented ones). */
const AXIS_ORDER = ["N", "1", "E", "2", "Z", "3"]

/**
 * The channels the analysis read, in NS / EW / UD order: `HNN/HNE/HNZ`.
 * Empty without any.
 */
export function analysisChannels(
  components: readonly Pick<ComponentCalibrationInfo, "axis" | "nslc">[]
): string {
  const rank = (axis: string) => {
    const i = AXIS_ORDER.indexOf(axis.toUpperCase())
    return i < 0 ? AXIS_ORDER.length : i
  }
  return [...components]
    .sort((a, b) => rank(a.axis) - rank(b.axis))
    .map((c) => c.nslc.split(".").pop() ?? "")
    .filter((code) => code !== "")
    .join("/")
}

/**
 * The deconvolution's pre-filter, when a response was actually removed:
 * `pre_filt 0.01/0.02–40/45 Hz` (taper and pass corners). Pre-calibrated
 * data (GDMS, a header in gal) is only scaled, so it has none.
 */
export function analysisFilter(
  components: readonly Pick<
    ComponentCalibrationInfo,
    "status" | "format" | "pre_filt"
  >[]
): string | null {
  const used = components.find(
    (c) =>
      (c.status === "matched" ||
        c.status === "fdsn_paz" ||
        c.status === "applied") &&
      !c.format.startsWith("Pre-calibrated")
  )
  if (!used) {
    return null
  }
  const [f1, f2, f3, f4] = used.pre_filt.map(formatPlain)
  return `pre_filt ${f1}/${f2}–${f3}/${f4} Hz`
}

/** The metadata line of a chart: the items known, joined (section 2.1). */
function metaLine(items: readonly (string | null | undefined)[]): string {
  return items.filter((item): item is string => Boolean(item)).join(" · ")
}

/** `±ddd.ddd°N, ddd.ddd°E`, or null without a position. */
function formatCoords(lat: number | null, lon: number | null): string | null {
  if (lat === null || lon === null) {
    return null
  }
  const ns = lat >= 0 ? "N" : "S"
  const ew = lon >= 0 ? "E" : "W"
  return `${Math.abs(lat).toFixed(3)}°${ns}, ${Math.abs(lon).toFixed(3)}°${ew}`
}

/** A sensitivity: four significant digits, in powers of ten when very large or small. */
function formatSensitivity(v: number | null): string {
  if (v === null || !Number.isFinite(v) || v === 0) {
    return "—"
  }
  return Math.abs(v) >= 1e5 || Math.abs(v) < 1e-2
    ? v.toExponential(3)
    : formatSignificant(v)
}

/** The y range of a spectrum: the curves' values inside the x range. */
export function spectrumRange(
  x: readonly number[],
  curves: readonly { values: readonly number[] }[],
  xMin: number,
  xMax: number,
  yLog: boolean
): { yLo: number; yHi: number } {
  let lo = Number.POSITIVE_INFINITY
  let hi = Number.NEGATIVE_INFINITY
  for (const curve of curves) {
    for (let i = 0; i < x.length && i < curve.values.length; i += 1) {
      const xv = x[i] ?? 0
      const v = curve.values[i] ?? 0
      if (xv < xMin || xv > xMax || !Number.isFinite(v)) {
        continue
      }
      if (yLog ? v > 0 : v >= 0) {
        lo = Math.min(lo, v)
        hi = Math.max(hi, v)
      }
    }
  }
  if (!Number.isFinite(lo) || !Number.isFinite(hi) || hi <= 0) {
    return yLog ? { yLo: 1e-3, yHi: 1 } : { yLo: 0, yHi: 1 }
  }
  if (!yLog) {
    return { yLo: 0, yHi: niceMax(hi * 1.15) }
  }
  const yLo = 10 ** Math.floor(Math.log10(Math.max(lo, hi * 1e-5)))
  const top = 10 ** Math.ceil(Math.log10(hi * 1.15))
  return { yLo, yHi: top > yLo ? top : yLo * 10 }
}

function spectrumPanel(
  p: Omit<SpectrumPanel, "kind" | "yLo" | "yHi">
): SpectrumPanel {
  return {
    kind: "spectrum",
    ...p,
    ...spectrumRange(p.x, p.curves, p.xMin, p.xMax, p.yLog),
  }
}

/**
 * The highest point of `values` against `x` inside `[xMin, xMax]`, or null
 * when nothing there is above zero.
 */
export function curvePeak(
  x: readonly number[],
  values: readonly number[],
  xMin: number,
  xMax: number
): { x: number; y: number } | null {
  let best: { x: number; y: number } | null = null
  for (let i = 0; i < x.length && i < values.length; i += 1) {
    const xv = x[i] ?? 0
    const v = values[i] ?? 0
    if (xv < xMin || xv > xMax || !Number.isFinite(v) || v <= 0) {
      continue
    }
    if (!best || v > best.y) {
      best = { x: xv, y: v }
    }
  }
  return best
}

/**
 * A spectrum's peak marker: the highest curve's highest point, labelled
 * `NS 3.210 cm/s · 2.5 Hz` (`xUnit` Hz or s). With `only`, that curve's.
 */
function spectrumPeak(
  x: readonly number[],
  curves: readonly SpectrumCurve[],
  xMin: number,
  xMax: number,
  unit: string,
  xUnit: string,
  only?: CurveColor
): ChartPeak | null {
  let best: ChartPeak | null = null
  for (const curve of curves) {
    if (only && curve.color !== only) {
      continue
    }
    const peak = curvePeak(x, curve.values, xMin, xMax)
    if (peak && (!best || peak.y > best.y)) {
      best = {
        x: peak.x,
        y: peak.y,
        label: `${curve.label} ${formatSignificant(peak.y)} ${unit} · ${formatPlain(peak.x)} ${xUnit}`,
        color: curve.color,
      }
    }
  }
  return best
}

function peakRow(
  label: string,
  peaks: AxisPeaks,
  vector: number
): { label: string; values: [string, string, string, string] } {
  return {
    label,
    values: [
      formatSignificant(peaks.ns),
      formatSignificant(peaks.ew),
      formatSignificant(peaks.ud),
      formatSignificant(vector),
    ],
  }
}

/** The intensity cards: CWA 2020, CWA pre-2020, JMA, LPGM, CSIS, MMI. */
function intensityCards(
  a: GroundMotionAnalysis,
  t: (key: string) => string
): IntensityCardView[] {
  return [
    {
      id: "cwa",
      title: t("analysis.scale_cwa"),
      badge: a.cwa.class_label,
      style: intensityStepStyle(a.cwa.class_label),
      primary: floor1(a.cwa.intensity),
      sub: a.cwa.uses_pgv
        ? `PGV ${formatSignificant(a.cwa.pgv_cm_s)} cm/s`
        : `PGA ${formatSignificant(a.cwa.pga_gal)} gal`,
    },
    {
      id: "cwa_old",
      title: t("analysis.scale_cwa_old"),
      badge: a.cwa_old.class_label,
      style: cwaOldStyle(Number(a.cwa_old.class_label)),
      primary: floor1(a.cwa_old.intensity),
      sub: fill(t("analysis.pga_single_axis"), {
        pga: formatSignificant(a.cwa_old.pga_gal),
      }),
    },
    {
      id: "jma",
      title: t("analysis.scale_jma"),
      badge: a.jma.class_label,
      style: intensityStepStyle(a.jma.class_label),
      primary: floor1(a.jma.intensity),
      sub: `a₀.₃ = ${formatSignificant(a.jma.feature_acc_gal)} gal`,
    },
    {
      id: "lpgm",
      title: t("analysis.scale_lpgm"),
      badge: String(a.lpgm.class_level),
      style: lpgmClassStyle(a.lpgm.class_level),
      primary: `${formatSignificant(a.lpgm.max_sva_cm_s)} cm/s`,
      sub: "1.6–7.8 s Sva",
    },
    {
      id: "csis",
      title: t("analysis.scale_csis"),
      badge: a.csis.available ? a.csis.roman : "—",
      style: a.csis.available ? romanLevelStyle(a.csis.level) : null,
      primary: a.csis.available
        ? `${a.csis.intensity.toFixed(1)} (${a.csis.level})`
        : t("analysis.rate_too_low"),
      sub: a.csis.available
        ? `PGA ${formatSignificant(a.csis.pga_m_s2)} m/s²`
        : "fs > 20 Hz",
    },
    {
      id: "mmi",
      title: t("analysis.scale_mmi"),
      badge: a.mmi.available ? a.mmi.roman : "—",
      style: a.mmi.available ? romanLevelStyle(a.mmi.level) : null,
      primary: a.mmi.available
        ? a.mmi.intensity.toFixed(1)
        : t("analysis.no_horizontal"),
      sub: a.mmi.available
        ? `PGA ${a.mmi.from_pga.toFixed(1)} / PGV ${a.mmi.from_pgv.toFixed(1)}`
        : "N / E",
    },
  ]
}

/** The time and value of `values`' largest absolute sample, or null when all are 0. */
function absPeak(
  t_s: readonly number[],
  values: readonly number[]
): { t: number; value: number } | null {
  let best: { t: number; value: number } | null = null
  for (let i = 0; i < values.length; i += 1) {
    const v = values[i] ?? 0
    if (
      Number.isFinite(v) &&
      v !== 0 &&
      (!best || Math.abs(v) > Math.abs(best.value))
    ) {
      best = { t: t_s[i] ?? 0, value: v }
    }
  }
  return best
}

/** What every chart's metadata line and peak labels are built from. */
interface ChartContext {
  t: (key: string) => string
  startEpoch: number
  offsetSeconds: number
  /** `NET.STA[.LOC].BAND · HNN/HNE/HNZ`, the items every metadata line starts with. */
  source: string[]
  filter: string | null
  window: string
}

/** `HH:MM:SS.ss` of `t` seconds after the window's start, in the display zone. */
function clockAt(c: ChartContext, t: number): string {
  return localClock(c.startEpoch + t, c.offsetSeconds)
}

function triaxialPanel(
  id: TriaxialPanel["id"],
  title: string,
  unit: string,
  plot: GroundMotionAnalysis["acc_plot"],
  time: TimeAxis,
  c: ChartContext
): TriaxialPanel {
  const rows: TriaxialPanel["rows"] = (
    [
      ["NS", "ns", plot.ns],
      ["EW", "ew", plot.ew],
      ["UD", "ud", plot.ud],
    ] as const
  ).map(([label, color, values]) => {
    const peak = absPeak(plot.t_s, values)
    return {
      label,
      color,
      values,
      peak: peak
        ? {
            x: peak.t,
            y: peak.value,
            label: `${label} ${formatSignificant(Math.abs(peak.value))} ${unit} · ${clockAt(c, peak.t)}`,
            color,
          }
        : null,
    }
  })
  let peak = 0
  for (const row of rows) {
    for (const v of row.values) {
      peak = Math.max(peak, Math.abs(v))
    }
  }
  return {
    kind: "triaxial",
    id,
    title,
    meta: metaLine([...c.source, c.filter, c.window]),
    yTitle: `${title} (${unit})`,
    unit,
    time,
    t_s: plot.t_s,
    rows,
    yLimit: niceMax(peak * 1.1),
  }
}

function amplitudePanel(p: {
  id: AmplitudePanel["id"]
  title: string
  yTitle: string
  unit: string
  series: { t_s: number[]; values: number[] }
  time: TimeAxis
  bands: readonly ClassBand[]
  /** The peak the label names: the engine's value and time, else the series'. */
  peak: { t: number; value: number; label: string } | null
  /** An intensity axis: whole-number ticks, 0 to this or less. */
  intensityMax: number | null
  note: string | null
  c: ChartContext
}): AmplitudePanel {
  const top = p.series.values.reduce(
    (m, v) => (Number.isFinite(v) ? Math.max(m, v) : m),
    p.peak?.value ?? 0
  )
  const yMax =
    p.intensityMax !== null
      ? Math.min(p.intensityMax, Math.max(3, Math.ceil(top + 0.5)))
      : niceMax(Math.max(top, 1e-4) * 1.15)
  return {
    kind: "amplitude",
    id: p.id,
    title: p.title,
    meta: metaLine([...p.c.source, p.c.filter, p.c.window]),
    yTitle: p.yTitle,
    unit: p.unit,
    time: p.time,
    t_s: p.series.t_s,
    values: p.series.values,
    bands: [...p.bands],
    yMax,
    integerTicks: p.intensityMax !== null,
    peak:
      p.peak && p.peak.value > 0
        ? { x: p.peak.t, y: p.peak.value, label: p.peak.label, color: "trace" }
        : null,
    note: p.note,
  }
}

function engineeringPanel(
  a: GroundMotionAnalysis,
  tab: EngineeringTab,
  time: TimeAxis,
  c: ChartContext
): AnalysisView["engineering"]["panel"] {
  const { t } = c
  const eng = a.engineering
  if (tab === "hvsr") {
    const f0 = eng.hvsr_f0_hz
    const a0 = eng.hvsr_a0
    return spectrumPanel({
      id: "hvsr",
      title: t("analysis.hvsr_title"),
      meta: metaLine([...c.source, t("analysis.parzen_smoothing"), c.window]),
      xTitle: t("axis.frequency_hz"),
      yTitle: "H/V",
      x: a.fourier.freq_hz,
      xMin: 0.1,
      xMax: Math.min(25, Math.max(2, 0.4 * a.sample_rate)),
      yLog: false,
      curves: [
        { label: "H/V", values: a.fourier.hvsr, color: "trace", width: 1.5 },
      ],
      peak:
        f0 !== null && a0 !== null
          ? { x: f0, y: a0, label: "", color: "trace" }
          : null,
      reference:
        f0 !== null
          ? {
              x: f0,
              label: `f₀ = ${formatSignificant(f0)} Hz${a0 !== null ? ` · A₀ = ${formatSignificant(a0)}` : ""}`,
            }
          : null,
      note: f0 === null ? t("analysis.hvsr_need_3comp") : null,
    })
  }
  if (tab === "husid") {
    const known = eng.d_5_95_s > 0
    return {
      kind: "husid",
      id: "husid",
      title: t("analysis.husid_title"),
      meta: metaLine([
        ...c.source,
        `Iₐ = ${formatSignificant(eng.arias_total_m_s)} m/s`,
        c.window,
      ]),
      yTitle: t("analysis.axis_arias_percent"),
      time,
      t_s: a.husid_plot.t_s,
      values: a.husid_plot.values,
      marks: known
        ? (
            [
              ["D₅", eng.t_5_s],
              ["D₇₅", eng.t_75_s],
              ["D₉₅", eng.t_95_s],
            ] as const
          ).map(([name, at]) => ({ t: at, label: `${name} ${clockAt(c, at)}` }))
        : [],
      span: known
        ? {
            t0: eng.t_5_s,
            t1: eng.t_95_s,
            label: `D₅₋₉₅ = ${formatSignificant(eng.d_5_95_s)} s`,
          }
        : null,
    }
  }
  const peak = curvePeak(
    a.lpgm.periods_s,
    a.lpgm.sva_cm_s,
    Number.NEGATIVE_INFINITY,
    Number.POSITIVE_INFINITY
  )
  return {
    kind: "lpgm",
    id: "lpgm",
    title: `${t("analysis.scale_lpgm")} Sva (1.6–7.8 s)`,
    meta: metaLine([
      ...c.source,
      fill(t("analysis.meta_damping"), { h: "5%" }),
      c.window,
    ]),
    xTitle: t("axis.period_s"),
    yTitle: "Sva (cm/s)",
    unit: "cm/s",
    periods: a.lpgm.periods_s,
    sva: a.lpgm.sva_cm_s,
    pMin: 1.6,
    pMax: 7.8,
    yMax: niceMax(Math.max((peak?.y ?? 0) * 1.15, 16)),
    bands: [...LPGM_BANDS],
    peak: peak
      ? {
          x: peak.x,
          y: peak.y,
          label: `Sva ${formatSignificant(peak.y)} cm/s · ${formatPlain(peak.x)} s · ${fill(t("analysis.lpgm_class"), { n: String(a.lpgm.class_level) })}`,
          color: "trace",
        }
      : null,
  }
}

function responseEpoch(
  c: ComponentCalibrationInfo,
  offsetSeconds: number,
  open: string
): string {
  if (c.epoch_start !== null) {
    const end =
      c.epoch_end !== null ? localStamp(c.epoch_end, offsetSeconds) : open
    return `${localStamp(c.epoch_start, offsetSeconds)} ~ ${end}`
  }
  if (c.available_epochs.length > 0) {
    return c.available_epochs
      .slice(0, 2)
      .map((e) => {
        const end = e.end !== null ? localStamp(e.end, offsetSeconds) : open
        return `${localStamp(e.start, offsetSeconds)} ~ ${end}`
      })
      .join("; ")
  }
  return "—"
}

/**
 * The analysis as the window and the share image show it. `analysis` is
 * `report.analysis`, passed apart so a caller has checked it is there.
 */
export function buildAnalysisView(
  report: ChannelAnalysisReport,
  analysis: GroundMotionAnalysis,
  ui: AnalysisUiState,
  ctx: AnalysisViewContext
): AnalysisView {
  const a = analysis
  const { t, offsetSeconds } = ctx
  const ident = analysisIdent(report)
  const stamp = localStamp(report.start_epoch, offsetSeconds)
    .slice(0, 19)
    .replaceAll("-", "")
    .replaceAll(":", "")
    .replace(" ", "_")
  const time: TimeAxis = {
    startEpoch: report.start_epoch,
    durationS: a.duration_s,
    offsetSeconds,
  }
  const eng = a.engineering
  const rs = a.response_spectra
  const sv = ui.spectrum === "sv"
  const components = report.components.filter((c) => c.status !== "absent")
  const first = components[0]
  const open = t("responses.epoch_open")
  const chart: ChartContext = {
    t,
    startEpoch: report.start_epoch,
    offsetSeconds,
    source: [ident, analysisChannels(components)].filter((s) => s !== ""),
    filter: analysisFilter(components),
    window: fill(t("analysis.meta_window"), {
      start: localClock(report.start_epoch, offsetSeconds),
      end: localClock(report.start_epoch + a.duration_s, offsetSeconds),
      dur: formatPlain(a.duration_s),
    }),
  }
  const damping = fill(t("analysis.meta_damping"), { h: "5%" })

  return {
    header: {
      ident,
      stationName: report.station_name,
      coords: formatCoords(report.lat, report.lon),
      components: {
        label: a.triaxial
          ? t("analysis.badge_3comp")
          : t("analysis.badge_1comp"),
        tone: a.triaxial ? "ok" : "warn",
      },
      sampling: `${formatPlain(a.sample_rate)} Hz · ${formatPlain(a.duration_s)} s · ${fill(
        t("analysis.sample_count"),
        { n: a.sample_count.toLocaleString("en-US") }
      )}`,
      mode:
        report.calibration_mode === "gdms"
          ? t("analysis.cal_gdms")
          : t("analysis.cal_auto"),
      status: {
        label: report.calibrated
          ? t("analysis.status_calibrated")
          : t("analysis.status_uncalibrated"),
        tone: report.calibrated ? "ok" : "warn",
      },
      span: `${localStamp(report.start_epoch, offsetSeconds)} ~ ${localClock(report.end_epoch, offsetSeconds)} (${zoneLabel(offsetSeconds)})`,
      warnings: report.warnings,
      watermark: t("analysis.share_watermark"),
      fileStem: `QuakeNeko_Analysis_${ident.replaceAll(".", "_")}_${stamp}`,
    },
    cards: intensityCards(a, t),
    waveforms: [
      triaxialPanel("acc", t("analysis.acc"), "gal", a.acc_plot, time, chart),
      triaxialPanel("vel", t("analysis.vel"), "cm/s", a.vel_plot, time, chart),
      triaxialPanel("disp", t("analysis.disp"), "cm", a.disp_plot, time, chart),
    ],
    amplitudes: [
      amplitudePanel({
        id: "pga",
        title: t("analysis.pga_series_title"),
        yTitle: "PGA (gal)",
        unit: "gal",
        series: a.pga_plot,
        time,
        bands: CWA_PGA_BANDS,
        peak: {
          t: a.cwa.pga_time_s,
          value: a.cwa.pga_gal,
          label: `PGA ${formatSignificant(a.cwa.pga_gal)} gal · ${clockAt(chart, a.cwa.pga_time_s)}`,
        },
        intensityMax: null,
        note: null,
        c: chart,
      }),
      amplitudePanel({
        id: "pgv",
        title: t("analysis.pgv_series_title"),
        yTitle: "PGV (cm/s)",
        unit: "cm/s",
        series: a.pgv_plot,
        time,
        bands: a.cwa.uses_pgv ? CWA_PGV_BANDS : [],
        peak: {
          t: a.cwa.pgv_time_s,
          value: a.cwa.pgv_cm_s,
          label: `PGV ${formatSignificant(a.cwa.pgv_cm_s)} cm/s · ${clockAt(chart, a.cwa.pgv_time_s)}`,
        },
        intensityMax: null,
        note: a.cwa.uses_pgv ? null : t("analysis.pgv_note_under_80"),
        c: chart,
      }),
      (() => {
        const rt = absPeak(a.jma_rt_plot.t_s, a.jma_rt_plot.values)
        return amplitudePanel({
          id: "jma",
          title: t("analysis.jma_rt_title"),
          yTitle: t("analysis.axis_jma_intensity"),
          unit: "",
          series: a.jma_rt_plot,
          time,
          bands: JMA_BANDS,
          peak: rt
            ? {
                t: rt.t,
                value: rt.value,
                label: `JMA ${floor1(a.jma.intensity)} [${a.jma.class_label}] · ${clockAt(chart, rt.t)}`,
              }
            : null,
          intensityMax: 7,
          note: null,
          c: chart,
        })
      })(),
    ],
    fourier: (() => {
      const xMax = Math.min(40, Math.max(2, 0.4 * a.sample_rate))
      const curves: SpectrumCurve[] = [
        { label: "NS", values: a.fourier.ns, color: "ns", width: 1.5 },
        { label: "EW", values: a.fourier.ew, color: "ew", width: 1.5 },
        { label: "UD", values: a.fourier.ud, color: "ud", width: 1.5 },
      ]
      return spectrumPanel({
        id: "fourier",
        title: t("analysis.fourier_title"),
        meta: metaLine([
          ...chart.source,
          chart.filter,
          t("analysis.parzen_smoothing"),
          chart.window,
        ]),
        xTitle: t("axis.frequency_hz"),
        yTitle: `${t("analysis.axis_fourier_amplitude")} (cm/s)`,
        x: a.fourier.freq_hz,
        xMin: 0.1,
        xMax,
        yLog: true,
        curves,
        peak: spectrumPeak(a.fourier.freq_hz, curves, 0.1, xMax, "cm/s", "Hz"),
        reference: null,
        note: null,
      })
    })(),
    response: ((): AnalysisView["response"] => {
      const unit = sv ? "cm/s" : "gal"
      const curves: SpectrumCurve[] = [
        {
          label: "NS",
          values: sv ? rs.sv_ns : rs.sa_ns_gal,
          color: "ns",
          width: 1.5,
        },
        {
          label: "EW",
          values: sv ? rs.sv_ew : rs.sa_ew_gal,
          color: "ew",
          width: 1.5,
        },
        {
          label: "UD",
          values: sv ? rs.sv_ud : rs.sa_ud_gal,
          color: "ud",
          width: 1.5,
        },
        {
          label: t("analysis.horizontal"),
          values: sv ? rs.sv_h : rs.sa_h_gal,
          color: "horizontal",
          width: 2,
        },
      ]
      return {
        heading: t("analysis.response_spectra_heading"),
        mode: ui.spectrum,
        options: [
          { id: "sv", label: "Sv (cm/s)" },
          { id: "sa", label: "Sa (gal)" },
        ],
        panel: spectrumPanel({
          id: ui.spectrum,
          title: sv ? t("analysis.sv_title") : t("analysis.sa_title"),
          meta: metaLine([
            ...chart.source,
            chart.filter,
            damping,
            chart.window,
          ]),
          xTitle: t("axis.period_s"),
          yTitle: sv ? "Sv (cm/s)" : "Sa (gal)",
          x: rs.periods_s,
          xMin: 0.05,
          xMax: 20,
          yLog: true,
          curves,
          peak: spectrumPeak(
            rs.periods_s,
            curves,
            0.05,
            20,
            unit,
            "s",
            "horizontal"
          ),
          reference: null,
          note: null,
        }),
      }
    })(),
    engineering: {
      tab: ui.engineering,
      tabs: [
        { id: "lpgm", label: t("analysis.tab_lpgm") },
        { id: "hvsr", label: t("analysis.tab_hvsr") },
        { id: "husid", label: t("analysis.tab_husid") },
      ],
      panel: engineeringPanel(a, ui.engineering, time, chart),
      lpgmBands:
        ui.engineering === "lpgm"
          ? a.lpgm.sva_by_band.map((value, i) => {
              const cls = a.lpgm.class_by_band[i] ?? 0
              return {
                label: `${i + 1}s`,
                cls,
                style: lpgmClassStyle(cls),
                value: formatSignificant(value),
              }
            })
          : null,
    },
    peaks: {
      title: t("analysis.gm_table_title"),
      columns: [
        t("analysis.col_standard"),
        "NS",
        "EW",
        "UD",
        t("analysis.col_vector"),
      ],
      rows: [
        peakRow("CWA PGA (gal)", a.cwa.max_acc, a.cwa.pga_gal),
        peakRow("CWA PGV (cm/s)", a.cwa.max_vel, a.cwa.pgv_cm_s),
        peakRow("CWA PGD (cm)", a.cwa.max_disp, a.cwa.pgd_cm),
        peakRow("JMA / NIED PGA (gal)", a.jma.max_acc, a.jma.pga_gal),
        peakRow("JMA / NIED PGV (cm/s)", a.jma.max_vel, a.jma.pgv_cm_s),
        peakRow("JMA PGD (cm)", a.jma.max_disp, a.jma.pgd_cm),
        ...(a.csis.available
          ? [
              peakRow("CSIS PGA (m/s²)", a.csis.max_acc_m_s2, a.csis.pga_m_s2),
              peakRow("CSIS PGV (m/s)", a.csis.max_vel_m_s, a.csis.pgv_m_s),
            ]
          : []),
      ],
    },
    metrics: {
      title: t("analysis.eng_table_title"),
      items: [
        {
          key: t("analysis.arias_intensity"),
          value: `${formatSignificant(eng.arias_total_m_s)} m/s`,
        },
        {
          key: "CAV",
          value: `${formatSignificant(eng.cav_cm_s)} cm/s (${formatSignificant(eng.cav_g_s)} g·s)`,
        },
        {
          key: "D₅₋₉₅ / D₅₋₇₅",
          value: `${formatSignificant(eng.d_5_95_s)} s / ${formatSignificant(eng.d_5_75_s)} s`,
        },
        {
          key: t("analysis.rms_acc"),
          value: `${formatSignificant(eng.rms_acc_gal)} gal`,
        },
        {
          key: `${t("analysis.bracketed_duration")} ≥ 5 gal`,
          value: `${formatSignificant(eng.bracketed_5gal_s)} s`,
        },
        {
          key: `${t("analysis.bracketed_duration")} ≥ 0.05g`,
          value: `${formatSignificant(eng.bracketed_005g_s)} s`,
        },
        {
          key: `${t("analysis.dominant_freq")} (NS/EW/UD)`,
          value: `${formatSignificant(eng.dominant_freq_hz.ns)} / ${formatSignificant(eng.dominant_freq_hz.ew)} / ${formatSignificant(eng.dominant_freq_hz.ud)} Hz`,
        },
        {
          key: "HVSR f₀ / A₀",
          value:
            eng.hvsr_f0_hz !== null
              ? `${formatSignificant(eng.hvsr_f0_hz)} Hz / ${formatSignificant(eng.hvsr_a0 ?? 0)}`
              : "—",
        },
      ],
    },
    durations: {
      title: t("analysis.duration_table_title"),
      items: a.durations.map((d) => ({
        level: d.level,
        style: intensityStepStyle(d.level),
        cwa: `CWA ${formatSignificant(d.cwa_s)} s`,
        jma: `JMA ${formatSignificant(d.jma_s)} s`,
      })),
    },
    responses: {
      title: t("analysis.resp_table_title"),
      deconv: first
        ? fill(t("analysis.deconv_params"), {
            pre_filt: first.pre_filt.map(formatPlain).join(", "),
            water_level: formatPlain(first.water_level_db),
          })
        : null,
      columns: [
        t("analysis.resp_col_axis"),
        "NSLC",
        t("analysis.resp_col_status"),
        t("analysis.resp_col_file"),
        t("analysis.resp_col_epoch"),
        t("analysis.resp_col_units"),
        t("analysis.resp_col_sensitivity"),
      ],
      rows: components.map((c) => ({
        axis: c.axis,
        nslc: c.nslc,
        status: c.status,
        tone: c.calibrated ? "ok" : "warn",
        temporary: c.temporary_response
          ? t("responses.temporary_response")
          : null,
        file: c.source_file
          ? fill(t("analysis.resp_file_stages"), {
              file: c.source_file,
              format: c.format,
              n: String(c.stage_count),
            })
          : "—",
        epoch: responseEpoch(c, offsetSeconds, open),
        units: c.input_units || "—",
        sensitivity: formatSensitivity(c.sensitivity),
      })),
    },
  }
}
