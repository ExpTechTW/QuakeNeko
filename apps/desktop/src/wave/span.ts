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
export function formatSpan(seconds: number, t: (key: string) => string): string {
  const span = Number.isFinite(seconds) ? Math.abs(seconds) : 0
  if (span >= 3600 * (1 - CLOSE)) {
    return fill(t("heli.hours"), { n: formatCount(span / 3600) })
  }
  if (span >= 60 * (1 - CLOSE)) {
    return fill(t("heli.minutes"), { n: formatCount(span / 60) })
  }
  return fill(t("wave.seconds"), { n: formatCount(span) })
}
