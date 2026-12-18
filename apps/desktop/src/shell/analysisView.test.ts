import { readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"
import { createElement } from "react"
import { renderToStaticMarkup } from "react-dom/server"
import { describe, expect, it } from "vitest"

import type {
  AxisPeaks,
  ChannelAnalysisReport,
  ComponentCalibrationInfo,
  GroundMotionAnalysis,
} from "@/engine/client.ts"
import { localClock, localStamp } from "@/event/format.ts"
import { LOCALES, translate } from "@/i18n/index.ts"
import {
  cwaOldStyle,
  INTENSITY_STEPS,
  intensityStepStyle,
  lpgmClassStyle,
  romanLevelStyle,
} from "@/lib/intensityScale.ts"
import { formatSignificant } from "@/lib/significant.ts"
import { analysisPalette } from "./AnalysisCharts.tsx"
import {
  ANALYSIS_SHARE_HEIGHT,
  ANALYSIS_SHARE_WIDTH,
  buildAnalysisShareFileName,
  drawAnalysisShare,
} from "./analysisShareImage.ts"
import {
  analysisIdent,
  buildAnalysisView,
  CWA_PGA_BANDS,
  CWA_PGV_BANDS,
  DEFAULT_ANALYSIS_UI,
  floor1,
  formatPlain,
  niceMax,
  spectrumRange,
  type AnalysisUiState,
  type AnalysisView,
} from "./analysisView.ts"
import { AnalysisReportBody } from "./AnalysisWindow.tsx"

const t = (key: string) => translate("en", key)
const OFFSET = 8 * 3600
const START = 1_765_000_000

function peaks(ns: number, ew: number, ud: number): AxisPeaks {
  return { ns, ew, ud }
}

function range(n: number, f: (i: number) => number): number[] {
  return Array.from({ length: n }, (_, i) => f(i))
}

function logspace(lo: number, hi: number, n: number): number[] {
  return range(n, (i) => lo * (hi / lo) ** (i / (n - 1)))
}

/** A small analysis with every field the views read. */
function fixtureAnalysis(
  over: Partial<GroundMotionAnalysis> = {}
): GroundMotionAnalysis {
  const n = 51
  const t_s = range(n, (i) => i * 0.2)
  const wave = (amp: number, phase: number) =>
    range(n, (i) => amp * Math.sin(i / 3 + phase))
  const freq = logspace(0.05, 50, 40)
  const periods = logspace(0.02, 20, 40)
  const lpgmPeriods = range(32, (i) => 1.6 + (i * 6.2) / 31)
  return {
    sample_rate: 100,
    duration_s: 10,
    sample_count: 1000,
    triaxial: true,
    cwa: {
      intensity: 3.47,
      class_label: "3",
      pga_gal: 12.3456,
      pgv_cm_s: 0.81234,
      pgd_cm: 0.0512,
      pga_time_s: 4.2,
      pgv_time_s: 4.6,
      pgd_time_s: 5,
      max_acc: peaks(12.3456, 10.5, 4.25),
      max_vel: peaks(0.81234, 0.7, 0.3),
      max_disp: peaks(0.0512, 0.04, 0.0009391),
      uses_pgv: false,
    },
    cwa_old: {
      intensity: 2.883,
      class_label: "3",
      pga_gal: 12.3456,
    },
    jma: {
      intensity: 2.98,
      class_label: "3",
      feature_acc_gal: 9.87654,
      pga_gal: 12.9,
      pgv_cm_s: 0.85,
      pgd_cm: 0.061,
      max_acc: peaks(12.9, 11.1, 4.4),
      max_vel: peaks(0.85, 0.71, 0.31),
      max_disp: peaks(0.061, 0.05, 0.002),
    },
    lpgm: {
      max_sva_cm_s: 6.2,
      class_level: 1,
      periods_s: lpgmPeriods,
      sva_cm_s: lpgmPeriods.map((p) => 6.2 / p),
      sva_by_band: [6.2, 3.1, 2.07, 1.55, 1.24, 1.03, 0.886],
      class_by_band: [1, 0, 0, 0, 0, 0, 0],
    },
    csis: {
      available: true,
      intensity: 4.21,
      level: 4,
      roman: "IV",
      pga_m_s2: 0.123,
      pgv_m_s: 0.0081,
      max_acc_m_s2: peaks(0.123, 0.105, 0.0425),
      max_vel_m_s: peaks(0.0081, 0.007, 0.003),
    },
    nied: {
      pga_gal: 12.9,
      pgv_cm_s: 0.85,
      max_acc: peaks(12.9, 11.1, 4.4),
      max_vel: peaks(0.85, 0.71, 0.31),
    },
    mmi: {
      intensity: 3.62,
      level: 4,
      roman: "IV",
      from_pga: 3.8,
      from_pgv: 3.4,
    },
    durations: INTENSITY_STEPS.map((level, i) => ({
      level,
      cwa_s: Math.max(0, 10 - i * 3.5),
      jma_s: Math.max(0, 9.5 - i * 3.25),
    })),
    engineering: {
      arias_total_m_s: 0.0012345,
      arias_axis_m_s: peaks(0.0007, 0.0004, 0.0001),
      cav_cm_s: 45.678,
      cav_g_s: 0.04657,
      cav_axis_cm_s: peaks(20, 18, 7),
      d_5_95_s: 3.21,
      t_5_s: 3.5,
      t_75_s: 5,
      t_95_s: 6.71,
      d_5_75_s: 1.5,
      bracketed_5gal_s: 2.01,
      bracketed_005g_s: 0,
      rms_acc_gal: 3.4567,
      dominant_freq_hz: peaks(2.5, 3.1, 4),
      hvsr_f0_hz: 2.5,
      hvsr_a0: 3.1,
    },
    acc_plot: { t_s, ns: wave(12, 0), ew: wave(10, 1), ud: wave(4, 2) },
    vel_plot: { t_s, ns: wave(0.8, 0), ew: wave(0.7, 1), ud: wave(0.3, 2) },
    disp_plot: { t_s, ns: wave(0.05, 0), ew: wave(0.04, 1), ud: wave(0.01, 2) },
    pga_plot: { t_s, values: range(n, (i) => (i === 21 ? 12.3456 : i / 5)) },
    pgv_plot: { t_s, values: range(n, (i) => (i === 23 ? 0.81234 : i / 100)) },
    jma_rt_plot: { t_s, values: range(n, (i) => Math.min(2.98, i / 10)) },
    husid_plot: { t_s, values: range(n, (i) => (i / (n - 1)) * 100) },
    fourier: {
      freq_hz: freq,
      ns: freq.map((f) => 10 / (1 + f)),
      ew: freq.map((f) => 8 / (1 + f)),
      ud: freq.map((f) => 3 / (1 + f)),
      hvsr: freq.map((f) => 1 + 2 * Math.exp(-((f - 2.5) ** 2))),
    },
    response_spectra: {
      periods_s: periods,
      sv_ns: periods.map((p) => 5 * p),
      sv_ew: periods.map((p) => 4 * p),
      sv_ud: periods.map((p) => 2 * p),
      sv_h: periods.map((p) => 4.5 * p),
      sa_ns_gal: periods.map((p) => 30 / p),
      sa_ew_gal: periods.map((p) => 25 / p),
      sa_ud_gal: periods.map((p) => 10 / p),
      sa_h_gal: periods.map((p) => 28 / p),
    },
    ...over,
  }
}

function component(
  axis: string,
  over: Partial<ComponentCalibrationInfo> = {}
): ComponentCalibrationInfo {
  return {
    axis,
    nslc: `TW.ABCD.10.HN${axis}`,
    status: "applied",
    calibrated: true,
    source_file: "RESP.TW.ABCD.10.HN",
    format: "RESP",
    input_units: "M/S**2",
    sensitivity: 4.2e5,
    stage_count: 3,
    epoch_start: START - 86_400 * 400,
    epoch_end: null,
    pre_filt: [0.01, 0.02, 40, 45],
    water_level_db: 60,
    available_epochs: [],
    note: "",
    temporary_response: false,
    ...over,
  }
}

function fixtureReport(
  analysis: GroundMotionAnalysis = fixtureAnalysis(),
  over: Partial<ChannelAnalysisReport> = {}
): ChannelAnalysisReport {
  return {
    requested_nslc: "TW.ABCD.10.HNZ",
    net: "TW",
    sta: "ABCD",
    loc: "10",
    band: "HN",
    station_name: "Test Station",
    lat: 23.5,
    lon: 121.25,
    start_epoch: START,
    end_epoch: START + 10,
    calibration_mode: "auto",
    calibrated: true,
    warnings: [],
    components: [
      component("Z"),
      component("N", { temporary_response: true }),
      component("E", {
        epoch_end: START + 86_400,
        sensitivity: 1234.5,
      }),
      component("X", { status: "absent", calibrated: false }),
    ],
    analysis,
    ...over,
  }
}

function view(
  ui: Partial<AnalysisUiState> = {},
  analysis: GroundMotionAnalysis = fixtureAnalysis(),
  over: Partial<ChannelAnalysisReport> = {}
): AnalysisView {
  return buildAnalysisView(
    fixtureReport(analysis, over),
    analysis,
    { ...DEFAULT_ANALYSIS_UI, ...ui },
    { t, offsetSeconds: OFFSET }
  )
}

/** Every string a value in `v` holds, at any depth. */
function strings(v: unknown, out: string[] = []): string[] {
  if (typeof v === "string") {
    out.push(v)
  } else if (Array.isArray(v)) {
    for (const item of v) {
      strings(item, out)
    }
  } else if (v && typeof v === "object") {
    for (const item of Object.values(v)) {
      strings(item, out)
    }
  }
  return out
}

describe("the analysis view model", () => {
  it("names the station, its position, span and sampling", () => {
    const v = view()
    expect(v.header.ident).toBe("TW.ABCD.10.HN")
    expect(analysisIdent({ net: "TW", sta: "X", loc: "", band: "BH" })).toBe(
      "TW.X.BH"
    )
    expect(v.header.coords).toBe("23.500°N, 121.250°E")
    expect(
      view({}, fixtureAnalysis(), { lat: -33.9, lon: -70.6 }).header.coords
    ).toBe("33.900°S, 70.600°W")
    expect(view({}, fixtureAnalysis(), { lat: null }).header.coords).toBeNull()
    expect(v.header.span).toBe(
      `${localStamp(START, OFFSET)} ~ ${localClock(START + 10, OFFSET)} (UTC+8)`
    )
    expect(v.header.sampling).toBe("100 Hz · 10 s · 1,000 samples")
    expect(v.header.mode).toBe(t("analysis.cal_auto"))
    expect(v.header.status).toEqual({
      label: t("analysis.status_calibrated"),
      tone: "ok",
    })
    expect(v.header.components).toEqual({
      label: t("analysis.badge_3comp"),
      tone: "ok",
    })
    expect(buildAnalysisShareFileName(v, "light")).toBe(
      `QuakeNeko_Analysis_TW_ABCD_10_HN_${localStamp(START, OFFSET)
        .replaceAll("-", "")
        .replaceAll(":", "")
        .replace(" ", "_")}_light.png`
    )
    const uncal = view({}, fixtureAnalysis(), {
      calibrated: false,
      calibration_mode: "gdms",
      warnings: ["a", "b"],
    })
    expect(uncal.header.status.tone).toBe("warn")
    expect(uncal.header.mode).toBe(t("analysis.cal_gdms"))
    expect(uncal.header.warnings).toEqual(["a", "b"])
  })

  it("colours every intensity card from the shared scale palette", () => {
    const v = view()
    const byId = Object.fromEntries(v.cards.map((c) => [c.id, c]))
    expect(v.cards.map((c) => c.id)).toEqual([
      "cwa",
      "cwa_old",
      "jma",
      "lpgm",
      "csis",
      "mmi",
    ])
    expect(byId.cwa).toMatchObject({
      badge: "3",
      style: intensityStepStyle("3"),
      primary: "3.4",
      sub: "PGA 12.35 gal",
    })
    expect(byId.cwa_old).toMatchObject({
      title: t("analysis.scale_cwa_old"),
      badge: "3",
      style: cwaOldStyle(3),
      primary: "2.8",
      sub: "PGA 12.35 gal",
    })
    expect(byId.jma).toMatchObject({
      style: intensityStepStyle("3"),
      primary: "2.9",
      sub: "a₀.₃ = 9.877 gal",
    })
    expect(byId.lpgm).toMatchObject({
      badge: "1",
      style: lpgmClassStyle(1),
      primary: "6.200 cm/s",
    })
    expect(byId.csis).toMatchObject({
      badge: "IV",
      style: romanLevelStyle(4),
      primary: "4.2 (4)",
      sub: "PGA 0.1230 m/s²",
    })
    expect(byId.mmi).toMatchObject({
      badge: "IV",
      style: romanLevelStyle(4),
      primary: "3.6",
      sub: "PGA 3.8 / PGV 3.4",
    })

    const strong = fixtureAnalysis()
    strong.cwa = { ...strong.cwa, uses_pgv: true, class_label: "5-" }
    strong.csis = { ...strong.csis, available: false }
    strong.cwa_old = { intensity: 5.654, class_label: "6", pga_gal: 301.23 }
    const s = view({}, strong)
    expect(s.cards[0]).toMatchObject({
      style: intensityStepStyle("5-"),
      sub: "PGV 0.8123 cm/s",
    })
    // The old scale stays on PGA: class 6 in the new scale's 6- colour.
    expect(s.cards[1]).toMatchObject({
      id: "cwa_old",
      badge: "6",
      style: intensityStepStyle("6-"),
      primary: "5.6",
      sub: "PGA 301.2 gal",
    })
    expect(s.cards[4]).toMatchObject({
      badge: "—",
      style: null,
      primary: t("analysis.rate_too_low"),
    })
  })

  it("decides the tier bands, axes and peaks of the amplitude panels", () => {
    const v = view()
    const [pga, pgv, jma] = v.amplitudes
    expect(pga?.bands).toEqual(CWA_PGA_BANDS)
    for (const band of CWA_PGA_BANDS) {
      expect(band.style).toEqual(
        band.label === "PGV" ? null : intensityStepStyle(band.label)
      )
    }
    expect(pga?.yMax).toBe(niceMax(12.3456 * 1.15))
    expect(pga?.peak).toEqual({ t: 21 * 0.2, value: 12.3456 })
    expect(pga?.peakLabel).toBe(
      `PGA 12.35 gal  ${localClock(START + 4.2, OFFSET)}`
    )
    // PGA under 80 gal: no PGV tiers, the note says why.
    expect(pgv?.bands).toEqual([])
    expect(pgv?.note).toBe(t("analysis.pgv_note_under_80"))
    expect(jma).toMatchObject({
      yMax: 7,
      integerTicks: true,
      peak: null,
      bottomTicks: true,
      peakLabel: "JMA 2.9 [3]",
    })

    const strong = fixtureAnalysis()
    strong.cwa = { ...strong.cwa, uses_pgv: true }
    const s = view({}, strong)
    expect(s.amplitudes[1]?.bands).toEqual(CWA_PGV_BANDS)
    expect(s.amplitudes[1]?.note).toBeNull()
  })

  it("puts the waveforms on one symmetric scale per panel", () => {
    const v = view()
    expect(v.waveforms.map((p) => p.id)).toEqual(["acc", "vel", "disp"])
    const acc = v.waveforms[0]
    expect(acc?.rows.map((r) => r.label)).toEqual([
      `${t("analysis.acc")} NS`,
      "EW",
      "UD",
    ])
    const peak = Math.max(...fixtureAnalysis().acc_plot.ns.map(Math.abs))
    expect(acc?.yLimit).toBe(niceMax(peak * 1.1))
    expect(acc?.topTicks).toBe(true)
    expect(v.waveforms[1]?.topTicks).toBe(false)
  })

  it("shows the response spectrum the window chose", () => {
    const sv = view({ spectrum: "sv" }).response
    expect(sv.mode).toBe("sv")
    expect(sv.panel.id).toBe("sv")
    expect(sv.panel.title).toBe(t("analysis.sv_title"))
    expect(sv.panel.yLabel).toBe("cm/s")
    expect(sv.panel.curves.map((c) => c.values)).toEqual([
      fixtureAnalysis().response_spectra.sv_ns,
      fixtureAnalysis().response_spectra.sv_ew,
      fixtureAnalysis().response_spectra.sv_ud,
      fixtureAnalysis().response_spectra.sv_h,
    ])
    const sa = view({ spectrum: "sa" }).response
    expect(sa.panel.id).toBe("sa")
    expect(sa.panel.title).toBe(t("analysis.sa_title"))
    expect(sa.panel.yLabel).toBe("gal")
    expect(sa.panel.curves[3]).toMatchObject({
      label: t("analysis.horizontal"),
      color: "horizontal",
      values: fixtureAnalysis().response_spectra.sa_h_gal,
    })
  })

  it("shows the engineering panel the window chose", () => {
    const lpgm = view({ engineering: "lpgm" }).engineering
    expect(lpgm.panel.kind).toBe("lpgm")
    expect(lpgm.lpgmBands?.map((b) => [b.label, b.cls, b.value])).toEqual([
      ["1s", 1, "6.200"],
      ["2s", 0, "3.100"],
      ["3s", 0, "2.070"],
      ["4s", 0, "1.550"],
      ["5s", 0, "1.240"],
      ["6s", 0, "1.030"],
      ["7s", 0, "0.8860"],
    ])
    expect(lpgm.lpgmBands?.[0]?.style).toEqual(lpgmClassStyle(1))
    if (lpgm.panel.kind === "lpgm") {
      expect(lpgm.panel.tiers.map((tier) => [tier.lo, tier.label])).toEqual([
        [5, "Class 1"],
        [15, "Class 2"],
        [50, "Class 3"],
        [100, "Class 4"],
      ])
      expect(lpgm.panel.tiers.map((tier) => tier.style)).toEqual(
        [1, 2, 3, 4].map(lpgmClassStyle)
      )
    }

    const hvsr = view({ engineering: "hvsr" }).engineering
    expect(hvsr.lpgmBands).toBeNull()
    expect(hvsr.panel).toMatchObject({
      kind: "spectrum",
      id: "hvsr",
      yLog: false,
      subtitle: "f₀ = 2.500 Hz (A₀ = 3.100)",
      marker: { x: 2.5, label: "f₀ 2.500 Hz" },
    })

    const husid = view({ engineering: "husid" }).engineering
    expect(husid.panel).toMatchObject({
      kind: "husid",
      title: `${t("analysis.husid_title")} · D₅₋₉₅ = 3.210 s`,
      t5: 3.5,
      t95: 6.71,
    })
  })

  it("lists the peaks, metrics and durations with four significant digits", () => {
    const v = view()
    expect(v.peaks.columns).toEqual([
      t("analysis.col_standard"),
      "NS",
      "EW",
      "UD",
      t("analysis.col_vector"),
    ])
    expect(v.peaks.rows.map((r) => r.label)).toEqual([
      "CWA PGA (gal)",
      "CWA PGV (cm/s)",
      "CWA PGD (cm)",
      "JMA / NIED PGA (gal)",
      "JMA / NIED PGV (cm/s)",
      "JMA PGD (cm)",
      "CSIS PGA (m/s²)",
      "CSIS PGV (m/s)",
    ])
    expect(v.peaks.rows[0]?.values).toEqual([
      "12.35",
      "10.50",
      "4.250",
      "12.35",
    ])
    expect(v.peaks.rows[2]?.values[2]).toBe(formatSignificant(0.0009391))

    const noCsis = fixtureAnalysis()
    noCsis.csis = { ...noCsis.csis, available: false }
    expect(view({}, noCsis).peaks.rows).toHaveLength(6)

    expect(v.metrics.items).toContainEqual({
      key: "CAV",
      value: "45.68 cm/s (0.04657 g·s)",
    })
    expect(v.metrics.items).toContainEqual({
      key: `${t("analysis.bracketed_duration")} ≥ 0.05g`,
      value: "0 s",
    })
    expect(v.durations.items).toHaveLength(10)
    expect(v.durations.items[0]).toEqual({
      level: "0",
      style: intensityStepStyle("0"),
      cwa: "CWA 10.00 s",
      jma: "JMA 9.500 s",
    })
    expect(v.durations.items[9]?.style).toEqual(intensityStepStyle("7"))

    // Never a bare 0.00: zero is "0", small values keep their digits.
    for (const s of strings(v)) {
      expect(s).not.toMatch(/(^|[^\d.])0\.0+(?![\d])/)
    }
  })

  it("audits the responses applied, without the absent axis", () => {
    const v = view()
    expect(v.responses.deconv).toBe(
      "pre_filt = [0.01, 0.02, 40, 45] Hz · water_level = 60 dB"
    )
    expect(v.responses.rows.map((r) => r.axis)).toEqual(["Z", "N", "E"])
    const [z, n, e] = v.responses.rows
    expect(z?.epoch).toBe(
      `${localStamp(START - 86_400 * 400, OFFSET)} ~ ${t("responses.epoch_open")}`
    )
    expect(e?.epoch).toBe(
      `${localStamp(START - 86_400 * 400, OFFSET)} ~ ${localStamp(START + 86_400, OFFSET)}`
    )
    expect(z?.sensitivity).toBe("4.200e+5")
    expect(e?.sensitivity).toBe("1235")
    expect(z?.temporary).toBeNull()
    expect(n?.temporary).toBe(t("responses.temporary_response"))
    expect(z?.file).toBe("RESP.TW.ABCD.10.HN (RESP, 3 stages)")
    expect(z?.tone).toBe("ok")
  })

  it("formats intensities and settings as the scales do", () => {
    expect(floor1(4.48)).toBe("4.4")
    expect(floor1(4.499999)).toBe("4.5")
    expect(floor1(Number.NaN)).toBe("—")
    expect(formatPlain(0.01)).toBe("0.01")
    expect(formatPlain(45)).toBe("45")
    expect(formatPlain(119.99)).toBe("120")
    expect(formatPlain(12345)).toBe("12345")
    expect(niceMax(13)).toBe(20)
    expect(niceMax(0)).toBe(1)
    expect(
      spectrumRange([1, 10, 100], [{ values: [5, 50, 1e-9] }], 1, 10, true)
    ).toEqual({
      yLo: 1,
      yHi: 100,
    })
  })
})

/** A 2D context that records the text drawn and the fills used. */
function recordingContext() {
  const texts: string[] = []
  const fills: string[] = []
  const state: Record<string | symbol, unknown> = {
    measureText: (s: string) => ({ width: s.length * 7 }),
    fillText: (s: string) => {
      texts.push(s)
    },
  }
  const ctx = new Proxy(state, {
    get(target, key) {
      return key in target ? target[key] : () => undefined
    },
    set(target, key, value) {
      if (key === "fillStyle" && typeof value === "string") {
        fills.push(value)
      }
      target[key] = value
      return true
    },
  })
  return { ctx: ctx as unknown as CanvasRenderingContext2D, texts, fills }
}

/**
 * A context that measures text by its font size: a CJK character is one em
 * wide, any other three fifths of one (a little wider than the monospace
 * fonts the picture uses), so text cut to fit here fits the real fonts.
 */
function measuringContext() {
  const texts: string[] = []
  const state: Record<string | symbol, unknown> = {
    font: "10px sans-serif",
    measureText: (s: string) => {
      const px = Number(/(\d+(?:\.\d+)?)px/.exec(String(state.font))?.[1] ?? 10)
      let width = 0
      for (const ch of s) {
        width += (ch.codePointAt(0) ?? 0) >= 0x2e80 ? px : px * 0.62
      }
      return { width }
    },
    fillText: (s: string) => {
      texts.push(s)
    },
  }
  const ctx = new Proxy(state, {
    get(target, key) {
      return key in target ? target[key] : () => undefined
    },
    set(target, key, value) {
      target[key] = value
      return true
    },
  })
  return { ctx: ctx as unknown as CanvasRenderingContext2D, texts }
}

function drawn(v: AnalysisView) {
  const rec = recordingContext()
  drawAnalysisShare(rec.ctx, v, analysisPalette("dark"))
  return rec
}

/** The text nodes of server-rendered markup, entities decoded. */
function textNodes(html: string): string[] {
  return html
    .split(/<[^>]*>/)
    .map((s) =>
      s
        .replaceAll("&lt;", "<")
        .replaceAll("&gt;", ">")
        .replaceAll("&quot;", '"')
        .replaceAll("&#x27;", "'")
        .replaceAll("&amp;", "&")
    )
    .filter((s) => s.length > 0)
}

function windowMarkup(v: AnalysisView): string {
  return renderToStaticMarkup(
    createElement(AnalysisReportBody, { view: v, dark: true, onUi: () => {} })
  )
}

/** What the window's report body shows as text: every one of these is in both views. */
function bodyStrings(v: AnalysisView): string[] {
  const out = [
    v.header.status.label,
    v.header.span,
    ...v.cards.flatMap((c) => [c.title, c.badge, c.primary, c.sub]),
    v.response.heading,
    ...v.response.options
      .filter((o) => o.id === v.response.mode)
      .map((o) => o.label),
    ...v.engineering.tabs
      .filter((o) => o.id === v.engineering.tab)
      .map((o) => o.label),
    ...(v.engineering.lpgmBands ?? []).flatMap((b) => [
      b.label,
      String(b.cls),
      b.value,
    ]),
    v.peaks.title,
    ...v.peaks.columns,
    ...v.peaks.rows.flatMap((r) => [r.label, ...r.values]),
    v.metrics.title,
    ...v.metrics.items.flatMap((i) => [i.key, i.value]),
    v.durations.title,
    ...v.durations.items.flatMap((d) => [d.level, d.cwa, d.jma]),
    v.responses.title,
    ...(v.responses.deconv ? [v.responses.deconv] : []),
    ...v.responses.columns,
    ...v.responses.rows.flatMap((r) => [
      r.axis,
      r.nslc,
      r.status,
      r.file,
      r.epoch,
      r.units,
      r.sensitivity,
      ...(r.temporary ? [r.temporary] : []),
    ]),
  ]
  return out
}

describe("the share image and the window draw the same model", () => {
  it("draws a 2400×1760 picture", () => {
    expect([ANALYSIS_SHARE_WIDTH, ANALYSIS_SHARE_HEIGHT]).toEqual([2400, 1760])
  })

  it.each<Partial<AnalysisUiState>>([
    { spectrum: "sv", engineering: "lpgm" },
    { spectrum: "sa", engineering: "hvsr" },
    { spectrum: "sv", engineering: "husid" },
  ])("every text the window shows is in the picture (%o)", (ui) => {
    const v = view(ui)
    const nodes = textNodes(windowMarkup(v))
    const { texts } = drawn(v)
    for (const s of bodyStrings(v)) {
      expect(nodes, `window: ${s}`).toContain(s)
      expect(texts, `image: ${s}`).toContain(s)
    }
    // The window's toolbar line and the picture's header read the same.
    for (const s of [
      v.header.ident,
      v.header.mode,
      v.header.components.label,
      v.header.sampling,
      v.header.watermark,
    ]) {
      expect(texts).toContain(s)
    }
  })

  it("fits the six intensity cards in one row, no card text cut, in every language", () => {
    const worst = fixtureAnalysis()
    worst.csis = { ...worst.csis, available: false }
    worst.cwa = { ...worst.cwa, uses_pgv: true, pgv_cm_s: 123.456 }
    worst.lpgm = { ...worst.lpgm, max_sva_cm_s: 1234.5, class_level: 4 }
    worst.mmi = { ...worst.mmi, from_pga: 10, from_pgv: 10, roman: "VIII" }
    for (const locale of LOCALES) {
      for (const analysis of [fixtureAnalysis(), worst]) {
        const v = buildAnalysisView(
          fixtureReport(analysis),
          analysis,
          DEFAULT_ANALYSIS_UI,
          { t: (key) => translate(locale, key), offsetSeconds: OFFSET }
        )
        expect(v.cards).toHaveLength(6)
        const rec = measuringContext()
        drawAnalysisShare(rec.ctx, v, analysisPalette("light"))
        for (const c of v.cards) {
          for (const s of [c.title, c.badge, c.primary, c.sub]) {
            expect(rec.texts, `${locale} ${c.id}: ${s}`).toContain(s)
          }
        }
      }
    }
  })

  it("draws the window's charts, the chosen spectrum and panel only", () => {
    const sv = drawn(view({ spectrum: "sv", engineering: "lpgm" })).texts
    expect(sv).toContain(t("analysis.sv_title"))
    expect(sv).not.toContain(t("analysis.sa_title"))
    expect(sv).toContain(`${t("analysis.scale_lpgm")} Sva (1.6–7.8 s, h = 5%)`)
    expect(sv).not.toContain(t("analysis.hvsr_title"))

    const v = view({ spectrum: "sa", engineering: "husid" })
    const sa = drawn(v).texts
    expect(sa).toContain(t("analysis.sa_title"))
    expect(sa).not.toContain(t("analysis.sv_title"))
    expect(sa).toContain(v.engineering.panel.title)
    expect(sa).not.toContain("1s")
    // Every panel the window charts is in the picture, from the same draw.
    for (const p of v.amplitudes) {
      expect(sa).toContain(p.title)
      expect(sa).toContain(p.peakLabel)
    }
    for (const p of v.waveforms) {
      expect(sa).toContain(p.rows[0]?.label)
      expect(sa).toContain(p.unit)
    }
    expect(sa).toContain(v.fourier.title)

    const ids = [
      ...windowMarkup(v).matchAll(/data-analysis-chart="([a-z]+)"/g),
    ].map((m) => m[1])
    expect(ids).toEqual([
      "acc",
      "vel",
      "disp",
      "pga",
      "pgv",
      "jma",
      "fourier",
      "sa",
      "husid",
    ])
  })

  it("paints the scale colours of the model in both", () => {
    const v = view()
    const { fills } = drawn(v)
    const html = windowMarkup(v)
    const styles = [
      ...v.cards.flatMap((c) => (c.style ? [c.style] : [])),
      ...v.durations.items.map((d) => d.style),
      ...(v.engineering.lpgmBands ?? []).map((b) => b.style),
    ]
    for (const style of styles) {
      expect(fills).toContain(style.bg)
      expect(fills).toContain(style.fg)
      expect(html).toContain(`background-color:${style.bg};color:${style.fg}`)
    }
  })

  it("keeps no colour of its own in the model or the picture", () => {
    const dir = dirname(fileURLToPath(import.meta.url))
    for (const file of ["analysisView.ts", "analysisShareImage.ts"]) {
      const source = readFileSync(join(dir, file), "utf8")
      expect(source, file).not.toMatch(/#[0-9a-fA-F]{6}\b|#[0-9a-fA-F]{3}\b/)
    }
  })
})
