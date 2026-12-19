import type { CmtFitView } from "@/engine/client.ts"
import type { StatusLevel } from "@/lib/status.ts"
import { TIME_STEPS_S } from "@/lib/chartAxis.ts"

/**
 * The CMT waveform-fit traces (`WaveformFitCard`): each station's observed
 * and synthetic displacement, three components, on one amplitude scale per
 * station (normalised to the station's largest sample), with a time scale
 * bar and the per-station labels.
 */

/** The largest absolute sample of a station's observed and synthetic traces; 0 when there is none. */
export function fitPeak(fit: Pick<CmtFitView, "obs" | "syn">): number {
  let peak = 0
  for (let c = 0; c < 3; c += 1) {
    for (const trace of [fit.obs[c], fit.syn[c]]) {
      if (!trace) {
        continue
      }
      for (const v of trace) {
        const a = Math.abs(v)
        if (Number.isFinite(a) && a > peak) {
          peak = a
        }
      }
    }
  }
  return peak
}

/** Of the plot's half height, the share the station's peak reaches. */
const PEAK_SHARE = 0.84

/**
 * `samples` as SVG polyline points across `w` × `h`, the zero line at mid
 * height and `peak` at 0.84 of the half height; "" for fewer than two
 * samples or no peak. A non-finite sample is drawn at zero.
 */
export function fitPolyline(
  samples: readonly number[],
  peak: number,
  w: number,
  h: number
): string {
  if (samples.length < 2 || !(peak > 0)) {
    return ""
  }
  const mid = h / 2
  const scale = (mid * PEAK_SHARE) / peak
  const denom = samples.length - 1
  const pts: string[] = []
  for (let i = 0; i < samples.length; i += 1) {
    const v = samples[i] ?? 0
    const x = (i / denom) * w
    const y = mid - (Number.isFinite(v) ? v : 0) * scale
    pts.push(`${x.toFixed(1)},${y.toFixed(1)}`)
  }
  return pts.join(" ")
}

/**
 * The length of the time scale bar for a window of `windowS` seconds: the
 * longest round step (`TIME_STEPS_S`) no longer than a third of the window,
 * so the bar and its label stay inside one trace; null without a window.
 */
export function scaleBarSeconds(windowS: number): number | null {
  if (!(windowS > 0) || !Number.isFinite(windowS)) {
    return null
  }
  let best: number | null = null
  for (const step of TIME_STEPS_S) {
    if (step <= windowS / 3) {
      best = step
    }
  }
  return best ?? TIME_STEPS_S[0] ?? null
}

/**
 * The one window length every fit shares (within 1 %), so one scale bar
 * serves the card; null when they differ or there is none, and each station
 * gets its own.
 */
export function sharedWindowS(
  fits: readonly Pick<CmtFitView, "window_len_s">[]
): number | null {
  const first = fits[0]?.window_len_s
  if (first === undefined || !(first > 0)) {
    return null
  }
  return fits.every((fit) => Math.abs(fit.window_len_s - first) <= first * 0.01)
    ? first
    : null
}

/** A distance, km: one decimal under 100 km, whole above (docs/CHARTS.md section 4). */
export function distanceText(km: number): string {
  if (!Number.isFinite(km)) {
    return "—"
  }
  return km < 100 ? km.toFixed(1) : String(Math.round(km))
}

/** A time shift with its sign and one decimal, `+1.2`; `0.0` for none. */
export function shiftText(shiftS: number): string {
  if (!Number.isFinite(shiftS) || Math.abs(shiftS) < 0.05) {
    return "0.0"
  }
  return `${shiftS > 0 ? "+" : "\u2212"}${Math.abs(shiftS).toFixed(1)}`
}

/** CC from this up fits well; below the fair threshold it fits poorly. */
export const CC_GOOD = 0.6
export const CC_FAIR = 0.3

/**
 * How well a component fits, as a status level shown with its icon
 * (docs/CHARTS.md section 1.2): ok from 0.6, warn from 0.3, danger below,
 * neutral without a correlation.
 */
export function ccLevel(cc: number | null): StatusLevel {
  if (cc === null || !Number.isFinite(cc)) {
    return "none"
  }
  return cc >= CC_GOOD ? "ok" : cc >= CC_FAIR ? "warn" : "danger"
}

/** A correlation coefficient with two decimals, `0.87`; `—` without one. */
export function ccText(cc: number | null): string {
  return cc === null || !Number.isFinite(cc) ? "—" : cc.toFixed(2)
}
