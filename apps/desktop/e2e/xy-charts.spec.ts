import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import {
  buildFrame,
  openWave,
  pushFrame,
  shownWindow,
  type FrameRow,
} from "./helpers-wave.ts"

/**
 * Pictures of the wave pane's XY rows, a spectrum and particle motion, to
 * look at before a chart change is done (docs/CHARTS.md section 6); there
 * are no pixel assertions. The frames are synthetic, shaped like the ones
 * the engine sends (crates/qn-engine/src/xy.rs): a 100 Hz channel's Welch
 * PSD in acceleration with the Peterson (1993) NLNM and NHNM, the same
 * spectrum in counts (no response, so no noise models), and a P wave's
 * particle motion with the event's back azimuth.
 */

const SHOTS = `${process.env.QN_SHOTS_DIR ?? "test-results"}/xy-charts`

/** The harness's fixed window, `&fixed&span=16` on 0..16 s. */
const SPAN = 16

const VARIANTS = [
  { theme: "dark", locale: "en" },
  { theme: "light", locale: "en" },
  { theme: "dark", locale: "zh-TW" },
] as const

/** Wide: the particle metadata sits left of the square. Narrow: on a header line. */
const SIZES = [
  { name: "wide", width: 1600, height: 1000 },
  { name: "narrow", width: 900, height: 700 },
] as const

/** Bins of a 512-point Welch estimate at 100 Hz: 0.195 Hz to Nyquist. */
const RATE = 100
const NFFT = 512

/**
 * Peterson (1993) NLNM and NHNM over the spectrum's band as the engine
 * sends them (`noise_model.rs`): the band's ends and the model breakpoints
 * between them, frequency ascending, at most 10 Hz.
 */
const NLNM: [number, number][] = [
  [0.1953125, -142.12],
  [0.2, -141.1],
  [0.232558, -141.1],
  [0.416667, -148.65],
  [0.806452, -163.7],
  [1.25, -169.2],
  [2.5, -166.7],
  [5.88235, -166.7],
  [10, -168.0],
]
const NHNM: [number, number][] = [
  [0.1953125, -98.03],
  [0.217391, -96.5],
  [0.263158, -98.0],
  [1.25, -120.0],
  [3.125, -110.5],
  [4.54545, -97.4],
  [10, -91.5],
]

/** A quiet-site acceleration PSD in dB re 1 (m/s²)²/Hz: microseism, a 3 Hz hum, roll-off. */
function accelerationDb(f: number, k: number): number {
  const microseism = 18 * Math.exp(-((Math.log10(f / 0.25) / 0.18) ** 2))
  const hum = 10 * Math.exp(-((Math.log10(f / 3) / 0.12) ** 2))
  const rollOff = 60 * Math.max(0, Math.log10(f / 30))
  const scatter = 1.5 * Math.sin(k * 1.7) * Math.cos(k * 0.37)
  return -150 + microseism + hum - 6 * Math.log10(f) - rollOff + scatter
}

function spectrum(offsetDb: number): {
  points: number[]
  peak: [number, number]
} {
  const points: number[] = []
  let peak: [number, number] = [0, -Infinity]
  for (let k = 1; k <= NFFT / 2; k += 1) {
    const f = (k * RATE) / NFFT
    const db = accelerationDb(f, k) + offsetDb
    points.push(f, db)
    if (db > peak[1]) {
      peak = [f, db]
    }
  }
  return { points, peak }
}

function spectraRow(units: "acceleration" | "counts"): FrameRow {
  const acceleration = units === "acceleration"
  const { points, peak } = spectrum(acceleration ? 0 : 190)
  const values = points.filter((_, i) => i % 2 === 1)
  const lo = Math.min(...values)
  const hi = Math.max(...values)
  return {
    label: acceleration ? "TW.NACB..HNZ" : "TW.NACB..BHZ",
    mode: "xy",
    rate: RATE,
    samples: points,
    xy: {
      kind: "spectra",
      x_min: RATE / NFFT,
      x_max: RATE / 2,
      // The engine's range holds the spectrum and the noise models.
      y_min: acceleration ? -180 : Math.floor(lo - 5),
      y_max: acceleration ? -85 : Math.ceil(hi + 5),
      x_log: true,
      x_label: "axis.frequency_hz",
      y_label: acceleration ? "axis.psd_acceleration" : "axis.psd_counts",
      units,
      t0: 0,
      t1: SPAN - 1 / RATE,
      channels: [acceleration ? "TW.NACB..HNZ" : "TW.NACB..BHZ"],
      ...(acceleration
        ? {}
        : { filter: { kind: "highpass", low_hz: 0.5, order: 4 } }),
      welch: { segment_s: NFFT / RATE, overlap: 0.5, segments: 5 },
      response: acceleration ? "removed" : "missing",
      peak,
      references: acceleration
        ? [
            { name: "NLNM", points: NLNM },
            { name: "NHNM", points: NHNM },
          ]
        : [],
    },
  }
}

/**
 * A P wave arriving at 4 s from the back azimuth `baz`: motion mostly along
 * it, a little across it, over noise; East and North in counts.
 */
function particleRow(baz: number): FrameRow {
  const theta = (baz * Math.PI) / 180
  const points: number[] = []
  let peak = 0
  const t0 = 3.2
  const t1 = 9.2
  const n = 600
  for (let i = 0; i < n; i += 1) {
    const t = t0 + ((t1 - t0) * i) / (n - 1)
    const since = t - 4
    const wave =
      since > 0
        ? 2400 * Math.exp(-since / 3) * Math.sin(2 * Math.PI * 1.5 * since)
        : 0
    const across =
      since > 0
        ? 500 * Math.exp(-since / 2.5) * Math.cos(2 * Math.PI * 1.5 * since)
        : 0
    const noiseE = 60 * Math.sin(i * 2.3) * Math.cos(i * 0.7)
    const noiseN = 60 * Math.cos(i * 1.9) * Math.sin(i * 0.4)
    const east = wave * Math.sin(theta) + across * Math.cos(theta) + noiseE
    const north = wave * Math.cos(theta) - across * Math.sin(theta) + noiseN
    points.push(east, north)
    peak = Math.max(peak, Math.abs(east), Math.abs(north))
  }
  const h = 1.05 * peak
  return {
    label: "TW.SSLB..BHZ",
    mode: "xy",
    rate: RATE,
    samples: points,
    xy: {
      kind: "particle",
      x_min: -h,
      x_max: h,
      y_min: -h,
      y_max: h,
      x_log: false,
      x_label: "axis.east_counts",
      y_label: "axis.north_counts",
      units: "counts",
      missing: [],
      t0,
      t1,
      channels: ["TW.SSLB..BHN", "TW.SSLB..BHE"],
      filter: { kind: "bandpass", low_hz: 1, high_hz: 10, order: 4 },
      event: { back_azimuth_deg: baz, distance_km: 56.7 },
    },
  }
}

/** Two frames: the frame has been laid out and every canvas redrawn. */
async function settle(page: Page) {
  await page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        requestAnimationFrame(() => requestAnimationFrame(() => resolve()))
      })
  )
}

for (const size of SIZES) {
  for (const variant of VARIANTS) {
    const name = `${size.name}-${variant.theme}-${variant.locale}`
    test(`xy charts ${name}`, async ({ page }) => {
      mkdirSync(SHOTS, { recursive: true })
      await openWave(page, {
        theme: variant.theme,
        locale: variant.locale,
        width: size.width,
        height: size.height,
        query: `&fixed&span=${SPAN}`,
      })
      await expect
        .poll(() => shownWindow(page))
        .toEqual({ kind: "fixed", t0: 0, t1: SPAN })
      await pushFrame(
        page,
        buildFrame({
          t0: 0,
          t1: SPAN,
          dt: 1,
          k0: 0,
          rows: [
            spectraRow("acceleration"),
            spectraRow("counts"),
            particleRow(123.4),
          ],
          ticks: [{ t: 0, major: true, label: "start" }],
        })
      )
      await expect(page.locator("[data-xy-title='y']")).toHaveCount(3)
      await expect(page.locator("[data-xy-reference]")).toHaveCount(2)
      await expect(page.locator("[data-xy-baz]")).toHaveCount(1)
      await page.evaluate(() => document.fonts.ready.then(() => undefined))
      await settle(page)
      await page
        .locator("[data-pane=wave]")
        .screenshot({ path: `${SHOTS}/${name}.png` })
    })
  }
}
