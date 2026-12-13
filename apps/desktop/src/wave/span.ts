import { fill } from "@/i18n/index.ts"

/** A value this close to a whole number of the unit is shown as that integer. */
const CLOSE = 0.05

function formatCount(value: number): string {
  const nearest = Math.round(value)
  if (Math.abs(value - nearest) <= CLOSE) {
    return String(nearest)
  }
  const tenths = Math.round(value * 10) / 10
  const text = tenths.toFixed(1)
  return text.endsWith(".0") ? text.slice(0, -2) : text
}

/**
 * Visible window length. Hours from about one hour up, then minutes, then
 * seconds. A span close to a whole unit rounds to that unit.
 */
export function formatSpan(
  seconds: number,
  t: (key: string) => string
): string {
  const span = Number.isFinite(seconds) ? Math.abs(seconds) : 0
  if (span >= 3600 * (1 - CLOSE)) {
    return fill(t("heli.hours"), { n: formatCount(span / 3600) })
  }
  if (span >= 60 * (1 - CLOSE)) {
    return fill(t("heli.minutes"), { n: formatCount(span / 60) })
  }
  return fill(t("wave.seconds"), { n: formatCount(span) })
}

/** The span select's presets in seconds (docs/DESIGN.md, wave toolbar). */
export const SPAN_PRESETS = [10, 30, 60, 120, 300, 600, 1800, 3600, 7200, 21600]

/** The preset `seconds` is (within 0.5%), or -1 when it is none of them. */
export function presetIndex(seconds: number): number {
  if (!Number.isFinite(seconds) || seconds <= 0) {
    return -1
  }
  return SPAN_PRESETS.findIndex(
    (preset) => Math.abs(preset - seconds) <= preset * 0.005
  )
}
