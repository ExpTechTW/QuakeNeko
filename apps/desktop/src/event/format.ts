import type { DepthPhasesSummary, DepthSource } from "@/engine/client.ts"
import { fill } from "@/i18n/fill.ts"

// `stationKey` lives in `engine/nslc.ts`; re-exported for existing importers.
export { stationKey } from "@/engine/nslc.ts"

const DASH = "\u2014"
const MINUS = "\u2212"

/**
 * The event's headline magnitude: the row the engine marks `preferred`
 * (its one rule, `qn_core::headline_magnitude`), when its value is finite.
 * The page never chooses for itself; a payload with no row marked (older
 * engines) gives the first finite row. The row itself comes back, so its
 * flags (`lower_bound`) come along.
 */
export function preferredMagnitude<
  M extends {
    value: number | null
    preferred?: boolean
  },
>(magnitudes: readonly M[]): (M & { value: number }) | null {
  const finite = magnitudes.filter(
    (mag): mag is M & { value: number } =>
      mag.value !== null && Number.isFinite(mag.value)
  )
  if (magnitudes.some((mag) => mag.preferred !== undefined)) {
    return finite.find((mag) => mag.preferred === true) ?? null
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

/**
 * A hypocentre depth with its unit: `14.6 km` to `digits` decimals; a
 * depth the locator held fixed (`depth_fixed`) as held, without trailing
 * zeros (`33 km`: a convention, not a measurement); an em dash when not
 * determined. {@link depthText} adds the fixed mark.
 */
export function depthKm(
  km: number | null,
  depthFixed: boolean,
  digits: number
): string {
  if (km === null || !Number.isFinite(km)) {
    return DASH
  }
  return `${depthFixed ? String(Number(km.toFixed(digits))) : km.toFixed(digits)} km`
}

/**
 * A depth's mark ({@link markDepth}), its short form and its tooltip
 * ({@link depthHint}).
 */
export interface DepthMark {
  /** `{depth}（區域歷史深度）` and the like. */
  key: string
  /** `區域歷史深度` and the like, where the depth is shown beside it. */
  short: string
  /** Why the depth is what it is. */
  hint: string
}

/**
 * The messages that say where a depth came from: for a held one
 * (`depthFixed`) `eventpanel.depth_prior` (the median depth of past
 * earthquakes there), `eventpanel.depth_user` (fixed by hand) or
 * `eventpanel.depth_fixed` (the conventional 33 km, or held for a reason
 * not recorded); `eventpanel.depth_phases` for one from depth phases; null
 * for a solved depth.
 */
export function depthMark(
  depthFixed: boolean,
  source: DepthSource | undefined
): DepthMark | null {
  if (depthFixed) {
    switch (source) {
      case "seismicity_prior":
        return {
          key: "eventpanel.depth_prior",
          short: "eventpanel.depth_prior_short",
          hint: "eventpanel.depth_prior_hint",
        }
      case "user":
        return {
          key: "eventpanel.depth_user",
          short: "eventpanel.depth_user_short",
          hint: "eventpanel.depth_user_hint",
        }
      default:
        return {
          key: "eventpanel.depth_fixed",
          short: "eventpanel.depth_fixed_short",
          hint: "eventpanel.depth_fixed_hint",
        }
    }
  }
  return source === "depth_phases"
    ? {
        key: "eventpanel.depth_phases",
        short: "eventpanel.depth_phases_short",
        hint: "eventpanel.depth_phases_hint",
      }
    : null
}

/**
 * `text` (a {@link depthKm}) marked with where the depth came from —
 * `33 km（固定）`, `48.6 km（區域歷史深度）`, `20 km（手動固定）`,
 * `35.0 km（深度相位）` ({@link depthMark}); unchanged for a solved depth
 * or the em dash.
 */
export function markDepth(
  text: string,
  depthFixed: boolean,
  source: DepthSource | undefined,
  t: (key: string) => string
): string {
  const mark = depthMark(depthFixed, source)
  return mark !== null && text !== DASH
    ? fill(t(mark.key), { depth: text })
    : text
}

/**
 * The tooltip that explains a marked depth ({@link depthMark}), or
 * undefined for a solved one. With the depth-phase step's `summary`
 * (`origin.depth_phases`): a depth from depth phases says how many
 * stations measured it and its error (`由 20 站遠地測站的 pP、sP 深度相位測得，±11 km`);
 * a held depth the step could not measure adds why on a second line
 * (`深度相位：無法判定（沒有清楚的峰值）`).
 */
export function depthHint(
  depthFixed: boolean,
  source: DepthSource | undefined,
  t: (key: string) => string,
  summary?: DepthPhasesSummary
): string | undefined {
  const mark = depthMark(depthFixed, source)
  if (mark === null) {
    return undefined
  }
  if (summary === undefined) {
    return t(mark.hint)
  }
  if (source === "depth_phases" && "n_stations" in summary) {
    return fill(t("eventpanel.depth_phases_measured_hint"), {
      count: String(summary.n_stations),
      error: summary.uncertainty_km.toFixed(0),
    })
  }
  if (
    depthFixed &&
    (source === "seismicity_prior" || source === "conventional") &&
    "reason" in summary
  ) {
    return `${t(mark.hint)}\n${fill(t(summary.reason.key), summary.reason.args)}`
  }
  return t(mark.hint)
}

/**
 * The one way a hypocentre depth is written: `14.6 km`; a held one as held
 * with where it came from (`33 km（固定）`, `48.6 km（區域歷史深度）`), one
 * from depth phases marked so ({@link markDepth}); or an em dash. A held
 * depth has no depth error: see {@link depthErrorKm}.
 */
export function depthText(
  km: number | null,
  depthFixed: boolean,
  source: DepthSource | undefined,
  digits: number,
  t: (key: string) => string
): string {
  return markDepth(depthKm(km, depthFixed, digits), depthFixed, source, t)
}

/**
 * The depth error (ERZ), km, or null where there is none to show: not
 * determined, or the depth was held fixed (the locator reports 0 then).
 */
export function depthErrorKm(
  erzKm: number | null,
  depthFixed: boolean
): number | null {
  return depthFixed || erzKm === null || !Number.isFinite(erzKm) ? null : erzKm
}

/** Like `fixed`, with a leading `+` or a real minus sign. */
export function signed(value: number | null, digits: number): string {
  if (value === null || !Number.isFinite(value)) {
    return DASH
  }
  const text = Math.abs(value).toFixed(digits)
  return value < 0 ? `${MINUS}${text}` : `+${text}`
}

function pad(n: number, width: number): string {
  return String(n).padStart(width, "0")
}

interface TimeParts {
  days: number
  hh: number
  mm: number
  ss: number
  frac: number
}

function splitEpoch(
  epoch: number | null,
  offsetSeconds: number,
  scale: number
): TimeParts | null {
  if (
    epoch === null ||
    !Number.isFinite(epoch) ||
    !Number.isFinite(offsetSeconds)
  ) {
    return null
  }
  const dayUnits = 86_400 * scale
  const total = Math.round((epoch + offsetSeconds) * scale)
  const days = Math.floor(total / dayUnits)
  const sod = total - days * dayUnits
  const secs = Math.floor(sod / scale)
  return {
    days,
    hh: Math.floor(secs / 3600),
    mm: Math.floor(secs / 60) % 60,
    ss: secs % 60,
    frac: sod - secs * scale,
  }
}

/** `HH:MM:SS.ss` at a fixed offset from UTC, or an em dash. */
export function localClock(epoch: number, offsetSeconds: number): string {
  const parts = splitEpoch(epoch, offsetSeconds, 100)
  if (!parts) {
    return DASH
  }
  return `${pad(parts.hh, 2)}:${pad(parts.mm, 2)}:${pad(parts.ss, 2)}.${pad(parts.frac, 2)}`
}

/** `HH:MM:SS.sss` at a fixed offset from UTC (the display zone), or an em dash. */
export function clockMs(epoch: number | null, offsetSeconds: number): string {
  const parts = splitEpoch(epoch, offsetSeconds, 1000)
  if (!parts) {
    return DASH
  }
  return `${pad(parts.hh, 2)}:${pad(parts.mm, 2)}:${pad(parts.ss, 2)}.${pad(parts.frac, 3)}`
}

/** The station code (`STA`) of a dotted NSLC. */
export function stationCode(nslc: string): string {
  return nslc.split(".")[1] || nslc
}

/** The component letter (last character of the channel code), or `""`. */
export function componentLetter(nslc: string): string {
  const parts = nslc.split(".")
  const cha = parts.length === 4 ? (parts[3] ?? "") : ""
  return cha.slice(-1)
}

/** `YYYY-MM-DD HH:MM:SS` at a fixed offset from UTC, or an em dash. */
export function localStamp(
  epoch: number | null,
  offsetSeconds: number
): string {
  const parts = splitEpoch(epoch, offsetSeconds, 1)
  if (!parts) {
    return DASH
  }
  const date = civilFromDays(parts.days)
  return `${pad(date.y, 4)}-${pad(date.m, 2)}-${pad(date.d, 2)} ${pad(parts.hh, 2)}:${pad(parts.mm, 2)}:${pad(parts.ss, 2)}`
}

/**
 * `YYYY-MM-DD HH:MM:SS.sss UTC+8` at a fixed offset from UTC, or an em dash.
 * A zero offset is labelled `UTC`.
 */
export function originTime(
  epoch: number | null,
  offsetSeconds: number
): string {
  const parts = splitEpoch(epoch, offsetSeconds, 1000)
  if (!parts) {
    return DASH
  }
  const date = civilFromDays(parts.days)
  return `${pad(date.y, 4)}-${pad(date.m, 2)}-${pad(date.d, 2)} ${pad(parts.hh, 2)}:${pad(parts.mm, 2)}:${pad(parts.ss, 2)}.${pad(parts.frac, 3)} ${zoneLabel(offsetSeconds)}`
}

/** `YYYY-MM-DD HH:MM:SS.sss UTC` from a UTC epoch, or an em dash. */
export function utcStamp(epoch: number | null): string {
  return originTime(epoch, 0)
}

/**
 * The label of a display zone from its offset east of UTC, the one every time
 * label uses: `UTC` for zero, else `UTC+8`, `UTC-5`, `UTC+5:30`. The two app
 * zones give `UTC` and `UTC+8`.
 */
export function zoneLabel(offsetSeconds: number): string {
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

/**
 * Howard Hinnant's civil_from_days: the proleptic Gregorian date of `days`,
 * an integer count of days since 1970-01-01. Callers round the epoch and
 * check the year range themselves.
 */
export function civilFromDays(days: number): {
  y: number
  m: number
  d: number
} {
  const z = days + 719468
  const era = Math.trunc((z >= 0 ? z : z - 146096) / 146097)
  const doe = z - era * 146097
  const yoe = Math.floor(
    (doe -
      Math.floor(doe / 1460) +
      Math.floor(doe / 36524) -
      Math.floor(doe / 146096)) /
      365
  )
  const y = yoe + era * 400
  const doy = doe - (365 * yoe + Math.floor(yoe / 4) - Math.floor(yoe / 100))
  const mp = Math.floor((5 * doy + 2) / 153)
  const d = doy - Math.floor((153 * mp + 2) / 5) + 1
  const m = mp + (mp < 10 ? 3 : -9)
  return { y: y + (m <= 2 ? 1 : 0), m, d }
}
