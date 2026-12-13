/**
 * The top bar's time field. Accepts
 *   `2026-11-10 03:43`, `2026-11-10 03:43:20(.5)` (also with `T` or `/`),
 *   `03:43`, `03:43:20` (today in the display zone),
 *   `-10m`, `-2h`, `-30s`, `-1d` (back from now), and `now`.
 * Returns the epoch the wave window should centre on, or null.
 * `now` is the engine's clock; the page has no wall clock of its own.
 */
export function parseTimeInput(
  text: string,
  now: number,
  offsetSeconds: number
): number | null {
  const input = text.trim().toLowerCase()
  if (
    input === "" ||
    !Number.isFinite(now) ||
    !Number.isFinite(offsetSeconds)
  ) {
    return null
  }
  if (isNowInput(input)) {
    return now
  }
  const relative = /^-\s*(\d+(?:\.\d+)?)\s*([smhd])$/.exec(input)
  if (relative) {
    const amount = Number(relative[1])
    const unit = UNIT_SECONDS[relative[2] ?? ""] ?? 0
    return unit > 0 && Number.isFinite(amount) ? now - amount * unit : null
  }
  const full =
    /^(\d{4})[-/](\d{1,2})[-/](\d{1,2})[ t]+(\d{1,2}):(\d{2})(?::(\d{2})(\.\d+)?)?$/.exec(
      input
    )
  if (full) {
    const [, y, mo, d, h, mi, s, frac] = full
    const day = civilDay(Number(y), Number(mo), Number(d))
    const sod = secondOfDay(Number(h), Number(mi), Number(s ?? 0), frac)
    return day === null || sod === null
      ? null
      : day * 86400 + sod - offsetSeconds
  }
  const clock = /^(\d{1,2}):(\d{2})(?::(\d{2})(\.\d+)?)?$/.exec(input)
  if (clock) {
    const [, h, mi, s, frac] = clock
    const sod = secondOfDay(Number(h), Number(mi), Number(s ?? 0), frac)
    if (sod === null) {
      return null
    }
    const today = Math.floor((now + offsetSeconds) / 86400)
    return today * 86400 + sod - offsetSeconds
  }
  return null
}

/** `now` means "follow now" rather than a fixed window around it. */
export function isNowInput(text: string): boolean {
  return text.trim().toLowerCase() === "now"
}

const UNIT_SECONDS: Record<string, number> = {
  s: 1,
  m: 60,
  h: 3600,
  d: 86400,
}

function secondOfDay(
  h: number,
  m: number,
  s: number,
  fraction: string | undefined
): number | null {
  if (h > 23 || m > 59 || s > 59) {
    return null
  }
  return h * 3600 + m * 60 + s + (fraction ? Number(fraction) : 0)
}

/** Days since 1970-01-01 for a proleptic Gregorian date, or null. */
function civilDay(y: number, m: number, d: number): number | null {
  if (m < 1 || m > 12 || d < 1 || d > daysInMonth(y, m)) {
    return null
  }
  // Howard Hinnant's days_from_civil.
  const yy = m <= 2 ? y - 1 : y
  const era = Math.floor(yy / 400)
  const yoe = yy - era * 400
  const mp = (m + 9) % 12
  const doy = Math.floor((153 * mp + 2) / 5) + d - 1
  const doe = yoe * 365 + Math.floor(yoe / 4) - Math.floor(yoe / 100) + doy
  return era * 146097 + doe - 719468
}

function daysInMonth(y: number, m: number): number {
  if (m === 2) {
    const leap = (y % 4 === 0 && y % 100 !== 0) || y % 400 === 0
    return leap ? 29 : 28
  }
  return [4, 6, 9, 11].includes(m) ? 30 : 31
}
