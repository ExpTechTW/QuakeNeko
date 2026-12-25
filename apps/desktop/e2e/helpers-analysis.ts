import type {
  AxisPeaks,
  ChannelAnalysisReport,
  ComponentCalibrationInfo,
  GroundMotionAnalysis,
} from "../src/engine/client.ts"

/**
 * A synthetic but plausible channel analysis for the analysis window's
 * screenshots (e2e/analysis-charts.spec.ts): a 90 s, 100 Hz three-component
 * strong-motion record of a moderate local earthquake (P at 12 s, S at
 * 19 s), with every series the window draws computed from it the way
 * `qn_dsp::intensity` shapes them (min/max decimation, vector peaks, Husid,
 * the JMA realtime curve), and spectra from smooth source models. It is
 * code rather than a recorded file: deterministic, offline, small. The
 * numbers look like an analysis; they are not one.
 */

const FS = 100
const DURATION_S = 90
/** 2026-11-10 03:43:50 in Taipei. */
export const ANALYSIS_START = Date.UTC(2026, 10, 9, 19, 43, 50) / 1000

/** A seeded PRNG (mulberry32), so every run draws the same record. */
function prng(seed: number): () => number {
  let a = seed >>> 0
  return () => {
    a = (a + 0x6d2b79f5) >>> 0
    let t = a
    t = Math.imul(t ^ (t >>> 15), t | 1)
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61)
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

function range(n: number, f: (i: number) => number): number[] {
  return Array.from({ length: n }, (_, i) => f(i))
}

function logspace(lo: number, hi: number, n: number): number[] {
  return range(n, (i) => lo * (hi / lo) ** (i / (n - 1)))
}

/** A wave packet's envelope: rises from `t0` over `rise` s, decays with `tau`. */
function envelope(t: number, t0: number, rise: number, tau: number): number {
  if (t < t0) {
    return 0
  }
  const x = t - t0
  return x < rise ? x / rise : Math.exp(-(x - rise) / tau)
}

/** One acceleration component in gal. */
function component(seed: number, pAmp: number, sAmp: number): number[] {
  const rand = prng(seed)
  const phase = range(6, () => rand() * Math.PI * 2)
  return range(FS * DURATION_S, (i) => {
    const t = i / FS
    const p =
      pAmp *
      envelope(t, 12, 0.6, 2.4) *
      (Math.sin(2 * Math.PI * 6.2 * t + (phase[0] ?? 0)) +
        0.6 * Math.sin(2 * Math.PI * 9.1 * t + (phase[1] ?? 0)))
    const s =
      sAmp *
      envelope(t, 19, 1.2, 5.5) *
      (Math.sin(2 * Math.PI * 2.4 * t + (phase[2] ?? 0)) +
        0.7 * Math.sin(2 * Math.PI * 4.1 * t + (phase[3] ?? 0)) +
        0.35 * Math.sin(2 * Math.PI * 1.1 * t + (phase[4] ?? 0)))
    const noise = (rand() - 0.5) * 0.12
    return p + s + noise
  })
}

/** The running integral of `x` (trapezoid), with its linear trend removed. */
function integrate(x: readonly number[]): number[] {
  const out = Array.from({ length: x.length }, () => 0)
  let sum = 0
  for (let i = 0; i < x.length; i += 1) {
    sum += ((x[i - 1] ?? x[i] ?? 0) + (x[i] ?? 0)) / 2 / FS
    out[i] = sum
  }
  const n = out.length
  const first = out[0] ?? 0
  const last = out[n - 1] ?? 0
  return out.map((v, i) => v - (first + ((last - first) * i) / (n - 1)))
}

/** `qn_dsp::intensity::downsample_triaxial`: min and max per bucket. */
function triaxialPlot(ns: number[], ew: number[], ud: number[], maxPts = 1600) {
  const n = ns.length
  const buckets = maxPts / 2
  const plot = {
    t_s: [] as number[],
    ns: [] as number[],
    ew: [] as number[],
    ud: [] as number[],
  }
  for (let b = 0; b < buckets; b += 1) {
    const i0 = Math.floor((b * n) / buckets)
    const i1 = Math.min(
      n,
      Math.max(i0 + 1, Math.floor(((b + 1) * n) / buckets))
    )
    const lo = { ns: Infinity, ew: Infinity, ud: Infinity }
    const hi = { ns: -Infinity, ew: -Infinity, ud: -Infinity }
    for (let i = i0; i < i1; i += 1) {
      for (const [key, src] of [
        ["ns", ns],
        ["ew", ew],
        ["ud", ud],
      ] as const) {
        const v = src[i] ?? 0
        lo[key] = Math.min(lo[key], v)
        hi[key] = Math.max(hi[key], v)
      }
    }
    plot.t_s.push(i0 / FS, (i1 - 1) / FS)
    plot.ns.push(lo.ns, hi.ns)
    plot.ew.push(lo.ew, hi.ew)
    plot.ud.push(lo.ud, hi.ud)
  }
  return plot
}

/** `downsample_scalar_max`: the largest value per bucket, at its time. */
function scalarMax(x: readonly number[], maxPts: number) {
  const n = x.length
  const t_s: number[] = []
  const values: number[] = []
  for (let b = 0; b < maxPts; b += 1) {
    const i0 = Math.floor((b * n) / maxPts)
    const i1 = Math.min(n, Math.max(i0 + 1, Math.floor(((b + 1) * n) / maxPts)))
    let peak = x[i0] ?? 0
    let at = i0
    for (let i = i0; i < i1; i += 1) {
      if ((x[i] ?? 0) > peak) {
        peak = x[i] ?? 0
        at = i
      }
    }
    t_s.push(at / FS)
    values.push(peak)
  }
  return { t_s, values }
}

function vector(a: number[], b: number[], c: number[]): number[] {
  return a.map((v, i) => Math.hypot(v, b[i] ?? 0, c[i] ?? 0))
}

function absMax(x: readonly number[]): number {
  return x.reduce((m, v) => Math.max(m, Math.abs(v)), 0)
}

function argMax(x: readonly number[]): number {
  let best = 0
  for (let i = 1; i < x.length; i += 1) {
    if ((x[i] ?? 0) > (x[best] ?? 0)) {
      best = i
    }
  }
  return best
}

function peaks(ns: number[], ew: number[], ud: number[]): AxisPeaks {
  return { ns: absMax(ns), ew: absMax(ew), ud: absMax(ud) }
}

/** The CWA 2020 class of a PGV in cm/s (≥ 80 gal PGA). */
function cwaPgvClass(pgv: number): string {
  return pgv >= 140
    ? "7"
    : pgv >= 80
      ? "6+"
      : pgv >= 50
        ? "6-"
        : pgv >= 30
          ? "5+"
          : pgv >= 15
            ? "5-"
            : "4"
}

function calibration(axis: string, nslc: string): ComponentCalibrationInfo {
  return {
    axis,
    nslc,
    status: "matched",
    calibrated: true,
    source_file: "RESP.TW.HWA..HN",
    format: "RESP",
    input_units: "M/S**2",
    sensitivity: 4.0789e5,
    stage_count: 3,
    epoch_start: ANALYSIS_START - 86_400 * 900,
    epoch_end: null,
    pre_filt: [0.01, 0.02, 40, 45],
    water_level_db: 60,
    available_epochs: [],
    note: "",
    temporary_response: false,
  }
}

/** The synthetic analysis of `TW.HWA..HN` (see the file's comment). */
export function syntheticAnalysis(): GroundMotionAnalysis {
  const ns = component(11, 9, 92)
  const ew = component(23, 7, 74)
  const ud = component(37, 14, 31)
  const vns = integrate(ns)
  const vew = integrate(ew)
  const vud = integrate(ud)
  const dns = integrate(vns)
  const dew = integrate(vew)
  const dud = integrate(vud)
  const accVec = vector(ns, ew, ud)
  const velVec = vector(vns, vew, vud)
  const dispVec = vector(dns, dew, dud)
  const n = ns.length
  const pgaAt = argMax(accVec)
  const pgvAt = argMax(velVec)
  const pga = accVec[pgaAt] ?? 0
  const pgv = velVec[pgvAt] ?? 0
  const pgd = absMax(dispVec)

  // Husid: cumulative a², normalised.
  const energy: number[] = []
  let total = 0
  for (const a of accVec) {
    total += a * a
    energy.push(total)
  }
  const husid = energy.map((e) => (e / total) * 100)
  const cross = (pct: number) => husid.findIndex((v) => v >= pct) / FS
  const t5 = cross(5)
  const t75 = cross(75)
  const t95 = cross(95)

  // JMA realtime: a 60 s running intensity of the vector, every 0.2 s.
  const rt = { t_s: [] as number[], values: [] as number[] }
  let running = 0
  for (let i = 0; i < n; i += 20) {
    running = Math.max(running * 0.995, (accVec[i] ?? 0) * 0.62)
    rt.t_s.push(i / FS)
    rt.values.push(
      running > 0 ? Math.max(0, 2 * Math.log10(running) + 0.94) : 0
    )
  }
  const jma = rt.values.reduce((m, v) => Math.max(m, v), 0)

  const freq = logspace(0.05, 50, 240)
  const fourier = (k: number) =>
    freq.map(
      (f) =>
        ((k * f * f) / (1 + (f / 2.2) ** 2) / (1 + (0.12 / f) ** 2)) *
        Math.exp(-0.11 * f) *
        (1 + 0.18 * Math.sin(3.1 * Math.log(f)))
    )
  const periods = logspace(0.02, 20, 120)
  const sa = (k: number) =>
    periods.map(
      (p) =>
        ((pga * k * (1 + 1.7 * Math.exp(-(Math.log(p / 0.24) ** 2) / 0.7))) /
          (1 + (p / 0.9) ** 1.7)) *
        (1 + 0.08 * Math.sin(5 * Math.log(p)))
    )
  const saNs = sa(0.92)
  const saEw = sa(0.78)
  const saUd = sa(0.41)
  const saH = saNs.map((v, i) => Math.max(v, saEw[i] ?? 0) * 0.97)
  const sv = (values: number[]) =>
    values.map((v, i) => (v * (periods[i] ?? 0)) / (2 * Math.PI))

  const lpgmPeriods = range(32, (i) => 1.6 + i * 0.2)
  const sva = lpgmPeriods.map((p) => 21 / (1 + (p / 1.7) ** 1.8))
  const svaBands = [1, 2, 3, 4, 5, 6, 7].map((s) => 21 / (1 + (s / 1.7) ** 1.8))
  const lpgmClass = (v: number) =>
    v >= 100 ? 4 : v >= 50 ? 3 : v >= 15 ? 2 : v >= 5 ? 1 : 0

  const accPeaks = peaks(ns, ew, ud)
  const pgaAxis = Math.max(accPeaks.ns, accPeaks.ew, accPeaks.ud)
  const velPeaks = peaks(vns, vew, vud)
  const dispPeaks = peaks(dns, dew, dud)
  const arias = ((Math.PI / (2 * 9.81)) * (total / 1e4)) / FS
  const cav = accVec.reduce((s, a) => s + a, 0) / FS
  return {
    sample_rate: FS,
    duration_s: DURATION_S,
    sample_count: n,
    triaxial: true,
    cwa: {
      intensity: 5.21,
      class_label: cwaPgvClass(pgv),
      pga_gal: pga,
      pgv_cm_s: pgv,
      pgd_cm: pgd,
      pga_time_s: pgaAt / FS,
      pgv_time_s: pgvAt / FS,
      pgd_time_s: argMax(dispVec) / FS,
      max_acc: accPeaks,
      max_vel: velPeaks,
      max_disp: dispPeaks,
      uses_pgv: pga >= 80,
    },
    cwa_old: {
      intensity: Math.max(0, 2 * Math.log10(pgaAxis) + 0.7),
      class_label: pgaAxis >= 80 ? "5" : "4",
      pga_gal: pgaAxis,
    },
    jma: {
      intensity: jma,
      class_label: jma >= 5 ? "5+" : jma >= 4.5 ? "5-" : "4",
      feature_acc_gal: pga * 0.62,
      pga_gal: pga * 1.02,
      pgv_cm_s: pgv * 1.03,
      pgd_cm: pgd,
      max_acc: accPeaks,
      max_vel: velPeaks,
      max_disp: dispPeaks,
    },
    lpgm: {
      max_sva_cm_s: Math.max(...sva),
      class_level: lpgmClass(Math.max(...sva)),
      periods_s: lpgmPeriods,
      sva_cm_s: sva,
      sva_by_band: svaBands,
      class_by_band: svaBands.map(lpgmClass),
    },
    csis: {
      available: true,
      intensity: 6.62,
      level: 7,
      roman: "VII",
      pga_m_s2: pga / 100,
      pgv_m_s: pgv / 100,
      max_acc_m_s2: {
        ns: accPeaks.ns / 100,
        ew: accPeaks.ew / 100,
        ud: accPeaks.ud / 100,
      },
      max_vel_m_s: {
        ns: velPeaks.ns / 100,
        ew: velPeaks.ew / 100,
        ud: velPeaks.ud / 100,
      },
    },
    nied: {
      pga_gal: pga * 1.02,
      pgv_cm_s: pgv * 1.03,
      max_acc: accPeaks,
      max_vel: velPeaks,
    },
    mmi: {
      intensity: 6.4,
      level: 6,
      roman: "VI",
      from_pga: 6.6,
      from_pgv: 6.2,
    },
    durations: [
      ["0", 90, 90],
      ["1", 41.2, 39.5],
      ["2", 28.6, 27.1],
      ["3", 17.3, 16.2],
      ["4", 8.41, 7.92],
      ["5-", 2.3, 2.05],
      ["5+", 0, 0],
      ["6-", 0, 0],
      ["6+", 0, 0],
      ["7", 0, 0],
    ].map(([level, cwa, jmaS]) => ({
      level: String(level),
      cwa_s: Number(cwa),
      jma_s: Number(jmaS),
    })),
    engineering: {
      arias_total_m_s: arias,
      arias_axis_m_s: { ns: arias * 0.52, ew: arias * 0.34, ud: arias * 0.14 },
      cav_cm_s: cav,
      cav_g_s: cav / 981,
      cav_axis_cm_s: { ns: cav * 0.6, ew: cav * 0.5, ud: cav * 0.3 },
      d_5_95_s: t95 - t5,
      t_5_s: t5,
      t_75_s: t75,
      t_95_s: t95,
      d_5_75_s: t75 - t5,
      bracketed_5gal_s: 21.4,
      bracketed_005g_s: 6.12,
      rms_acc_gal: Math.sqrt(total / n),
      dominant_freq_hz: { ns: 2.4, ew: 2.4, ud: 6.2 },
      hvsr_f0_hz: 2.31,
      hvsr_a0: 3.42,
    },
    acc_plot: triaxialPlot(ns, ew, ud),
    vel_plot: triaxialPlot(vns, vew, vud),
    disp_plot: triaxialPlot(dns, dew, dud),
    pga_plot: scalarMax(accVec, 1200),
    pgv_plot: scalarMax(velVec, 1200),
    jma_rt_plot: rt,
    husid_plot: scalarMax(husid, 600),
    fourier: {
      freq_hz: freq,
      ns: fourier(9.5),
      ew: fourier(7.7),
      ud: fourier(4.1),
      hvsr: freq.map(
        (f) => 1 + 2.42 * Math.exp(-(Math.log(f / 2.31) ** 2) / 0.09)
      ),
    },
    response_spectra: {
      periods_s: periods,
      sv_ns: sv(saNs),
      sv_ew: sv(saEw),
      sv_ud: sv(saUd),
      sv_h: sv(saH),
      sa_ns_gal: saNs,
      sa_ew_gal: saEw,
      sa_ud_gal: saUd,
      sa_h_gal: saH,
    },
  }
}

/** The report the analysis window gets for `TW.HWA..HNZ`: calibrated, three components. */
export function syntheticAnalysisReport(): ChannelAnalysisReport {
  return {
    requested_nslc: "TW.HWA..HNZ",
    net: "TW",
    sta: "HWA",
    loc: "",
    band: "HN",
    station_name: "Hualien",
    lat: 23.9751,
    lon: 121.6132,
    start_epoch: ANALYSIS_START,
    end_epoch: ANALYSIS_START + DURATION_S,
    calibration_mode: "auto",
    calibrated: true,
    warnings: [],
    components: [
      calibration("Z", "TW.HWA..HNZ"),
      calibration("N", "TW.HWA..HNN"),
      calibration("E", "TW.HWA..HNE"),
    ],
    analysis: syntheticAnalysis(),
  }
}
