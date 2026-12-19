import { fill } from "@/i18n/fill.ts"

// `stationKey` lives in `engine/nslc.ts`; re-exported for existing importers.
export { stationKey } from "@/engine/nslc.ts"

const DASH = "\u2014"
const MINUS = "\u2212"

const MAGNITUDE_ORDER = ["ML", "ML*", "Mw", "Mw*", "Mpd", "Md", "Mj"]

/** The IASPEI teleseismic scales, in their order below magnitude 6. */
const TELESEISMIC_ORDER = ["mb", "mB_BB", "Ms_BB", "Ms_20"]

/** From this mB_BB or Ms_BB up the broadband scales lead: mb saturates. */
const TELESEISMIC_BROADBAND_FROM = 6

/** The deepest focus, km, the surface-wave magnitudes are measured for. */
const SURFACE_WAVE_MAX_DEPTH_KM = 60

/**
 * The teleseismic scales in the order a headline prefers them (as the
 * engine's `teleseismic_preference`): when the larger of mB_BB and Ms_BB is
 * at least 6, Ms_BB first if the focus is at most 60 km deep (or of unknown
 * depth) and it was determined, else mB_BB; then, and otherwise, mb, mB_BB,
 * Ms_BB, Ms_20. `value` gives a scale's finite value, or null.
 */
export function teleseismicOrder(
  value: (magType: string) => number | null,
  depthKm: number | null
): string[] {
  const large = ["mB_BB", "Ms_BB"].some((type) => {
    const v = value(type)
    return v !== null && v >= TELESEISMIC_BROADBAND_FROM
  })
  if (!large) {
    return [...TELESEISMIC_ORDER]
  }
  const shallow =
    depthKm === null ||
    !Number.isFinite(depthKm) ||
    depthKm <= SURFACE_WAVE_MAX_DEPTH_KM
  const first = shallow && value("Ms_BB") !== null ? "Ms_BB" : "mB_BB"
  return [first, ...TELESEISMIC_ORDER.filter((type) => type !== first)]
}

/**
 * ML (Taiwan CWA), then ML*, Mw, Mw*, Mpd, Md, Mj, then the teleseismic
 * scales ({@link teleseismicOrder}, for a focus `depthKm` deep), otherwise
 * the first finite one. A chosen lower bound (`≥6.9`) gives way to a
 * determined Mj inside Japan, which reads the size of a large regional
 * event, else to the first determined teleseismic scale. The row itself
 * comes back, so its flags (`lower_bound`) come along.
 */
export function preferredMagnitude<
  M extends {
    mag_type: string
    value: number | null
    lower_bound?: boolean
    out_of_region?: boolean
  },
>(
  magnitudes: readonly M[],
  depthKm: number | null = null
): (M & { value: number }) | null {
  const finite = magnitudes.filter(
    (mag): mag is M & { value: number } =>
      mag.value !== null && Number.isFinite(mag.value)
  )
  const find = (type: string) => finite.find((mag) => mag.mag_type === type)
  const tele = teleseismicOrder((type) => find(type)?.value ?? null, depthKm)
  const chosen =
    [...MAGNITUDE_ORDER, ...tele].map(find).find((mag) => mag !== undefined) ??
    finite[0] ??
    null
  if (chosen?.lower_bound === true) {
    const definite = ["Mj", ...tele]
      .filter((type) => type !== chosen.mag_type)
      .map(find)
      .find(
        (mag) =>
          mag !== undefined &&
          mag.lower_bound !== true &&
          mag.out_of_region !== true
      )
    if (definite) {
      return definite
    }
  }
  return chosen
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
 * `text` (a {@link depthKm}) marked as held fixed — `33 km（固定）`
 * (`eventpanel.depth_fixed`) — when `depthFixed`; unchanged otherwise or
 * when it is the em dash.
 */
export function markHeldDepth(
  text: string,
  depthFixed: boolean,
  t: (key: string) => string
): string {
  return depthFixed && text !== DASH
    ? fill(t("eventpanel.depth_fixed"), { depth: text })
    : text
}

/**
 * The one way a hypocentre depth is written: `14.6 km`, `33 km（固定）`
 * for a depth the locator held fixed, or an em dash. A held depth has no
 * depth error: see {@link depthErrorKm}.
 */
export function depthText(
  km: number | null,
  depthFixed: boolean,
  digits: number,
  t: (key: string) => string
): string {
  return markHeldDepth(depthKm(km, depthFixed, digits), depthFixed, t)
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
