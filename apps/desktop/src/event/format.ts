import type { Nslc } from "@/engine/client.ts"

const DASH = "\u2014"
const MINUS = "\u2212"

const MAGNITUDE_ORDER = ["ML", "Mw", "Md", "Mpd"]

/** ML (the local scale in Taiwan), then Mw, Md, Mpd, otherwise the first finite one. */
export function preferredMagnitude(
  magnitudes: { mag_type: string; value: number | null }[]
): { mag_type: string; value: number } | null {
  const finite = magnitudes.filter(
    (mag): mag is { mag_type: string; value: number } =>
      mag.value !== null && Number.isFinite(mag.value)
  )
  for (const type of MAGNITUDE_ORDER) {
    const found = finite.find((mag) => mag.mag_type === type)
    if (found) {
      return found
    }
  }
  return finite[0] ?? null
}

/** Fixed-point, or an em dash when the number was not determined. */
export function fixed(value: number | null, digits: number): string {
  if (value === null || !Number.isFinite(value)) {
    return DASH
  }
  return value.toFixed(digits)
}

/** Like `fixed`, with a leading `+` or a real minus sign. */
export function signed(value: number | null, digits: number): string {
  if (value === null || !Number.isFinite(value)) {
    return DASH
  }
  const text = Math.abs(value).toFixed(digits)
  return value < 0 ? `${MINUS}${text}` : `+${text}`
}

/** `NET.STA.LOC.CHA`. An empty or `--` location becomes `""`. */
export function parseNslc(text: string): Nslc | null {
  const parts = text.trim().split(".")
  if (parts.length !== 4) {
    return null
  }
  const net = parts[0]?.trim() ?? ""
  const sta = parts[1]?.trim() ?? ""
  const loc = parts[2]?.trim() ?? ""
  const cha = parts[3]?.trim() ?? ""
  if (sta === "" || cha === "") {
    return null
  }
  return { net, sta, loc: loc === "--" ? "" : loc, cha }
}

/** `HH:MM:SS.ss` at a fixed offset from UTC, or an em dash. */
export function localClock(epoch: number, offsetSeconds: number): string {
  if (!Number.isFinite(epoch) || !Number.isFinite(offsetSeconds)) {
    return DASH
  }
  let centis = Math.round((epoch + offsetSeconds) * 100)
  const day = 8_640_000
  let days = Math.floor(centis / day)
  let sod = centis - days * day
  if (sod < 0) {
    days -= 1
    sod += day
  }
  const cs = sod % 100
  const secs = Math.floor(sod / 100)
  const ss = secs % 60
  const mm = Math.floor(secs / 60) % 60
  const hh = Math.floor(secs / 3600)
  const pad = (n: number, width: number) => String(n).padStart(width, "0")
  return `${pad(hh, 2)}:${pad(mm, 2)}:${pad(ss, 2)}.${pad(cs, 2)}`
}

/** `YYYY-MM-DD HH:MM:SS` at a fixed offset from UTC, or an em dash. */
export function localStamp(epoch: number | null, offsetSeconds: number): string {
  if (
    epoch === null ||
    !Number.isFinite(epoch) ||
    !Number.isFinite(offsetSeconds)
  ) {
    return DASH
  }
  let seconds = Math.round(epoch + offsetSeconds)
  const day = 86_400
  let days = Math.floor(seconds / day)
  let sod = seconds - days * day
  if (sod < 0) {
    days -= 1
    sod += day
  }
  const date = civilFromDays(days)
  const ss = sod % 60
  const mm = Math.floor(sod / 60) % 60
  const hh = Math.floor(sod / 3600)
  const pad = (n: number, width: number) => String(n).padStart(width, "0")
  return `${pad(date.y, 4)}-${pad(date.m, 2)}-${pad(date.d, 2)} ${pad(hh, 2)}:${pad(mm, 2)}:${pad(ss, 2)}`
}

/**
 * `YYYY-MM-DD HH:MM:SS.sss UTC+8` at a fixed offset from UTC, or an em dash.
 * A zero offset is labelled `UTC`.
 */
export function originTime(epoch: number | null, offsetSeconds: number): string {
  if (
    epoch === null ||
    !Number.isFinite(epoch) ||
    !Number.isFinite(offsetSeconds)
  ) {
    return DASH
  }
  let millis = Math.round((epoch + offsetSeconds) * 1000)
  const day = 86_400_000
  let days = Math.floor(millis / day)
  millis -= days * day
  if (millis < 0) {
    days -= 1
    millis += day
  }
  const date = civilFromDays(days)
  const milli = millis % 1000
  const secs = Math.floor(millis / 1000)
  const ss = secs % 60
  const mm = Math.floor(secs / 60) % 60
  const hh = Math.floor(secs / 3600)
  const pad = (n: number, width: number) => String(n).padStart(width, "0")
  return `${pad(date.y, 4)}-${pad(date.m, 2)}-${pad(date.d, 2)} ${pad(hh, 2)}:${pad(mm, 2)}:${pad(ss, 2)}.${pad(milli, 3)} ${zoneLabel(offsetSeconds)}`
}

/** `YYYY-MM-DD HH:MM:SS.sss UTC` from a UTC epoch, or an em dash. */
export function utcStamp(epoch: number | null): string {
  return originTime(epoch, 0)
}

function zoneLabel(offsetSeconds: number): string {
  const whole = Math.round(offsetSeconds)
  if (whole === 0) {
    return "UTC"
  }
  const sign = whole > 0 ? "+" : "-"
  const abs = Math.abs(whole)
  const hours = Math.floor(abs / 3600)
  const minutes = Math.floor((abs % 3600) / 60)
  if (minutes === 0) {
    return `UTC${sign}${hours}`
  }
  return `UTC${sign}${hours}:${String(minutes).padStart(2, "0")}`
}

/** Quality letter, plus `(fit geometry)` when both are A–D. */
export function qualityText(origin: {
  quality: string
  quality_fit: string
  quality_geometry: string
}): string {
  if (isGrade(origin.quality_fit) && isGrade(origin.quality_geometry)) {
    return `${origin.quality} (${origin.quality_fit}${origin.quality_geometry})`
  }
  return origin.quality
}

function isGrade(letter: string): boolean {
  return letter.length === 1 && letter >= "A" && letter <= "D"
}

/** Howard Hinnant's civil_from_days. `days` is the UTC day count since 1970-01-01. */
function civilFromDays(days: number): { y: number; m: number; d: number } {
  const z = days + 719468
  const era = Math.trunc((z >= 0 ? z : z - 146096) / 146097)
  const doe = z - era * 146097
  const yoe = Math.floor(
    (doe - Math.floor(doe / 1460) + Math.floor(doe / 36524) - Math.floor(doe / 146096)) /
      365
  )
  const y = yoe + era * 400
  const doy = doe - (365 * yoe + Math.floor(yoe / 4) - Math.floor(yoe / 100))
  const mp = Math.floor((5 * doy + 2) / 153)
  const d = doy - Math.floor((153 * mp + 2) / 5) + 1
  const m = mp + (mp < 10 ? 3 : -9)
  return { y: y + (m <= 2 ? 1 : 0), m, d }
}
