import {
  isQcFault,
  type EventView,
  type RowKind,
  type Station,
} from "@/engine/client.ts"
import type { Row } from "@/engine/frame.ts"
import { normLoc } from "@/engine/nslc.ts"
import { LIVE_CHANNEL_GRACE_S } from "@/engine/session.ts"
import { STATUS_LEVEL_STYLE, type StatusLevel } from "@/lib/status.ts"
import { stationOf, type WaveRow } from "@/state/workspace.ts"
import type { CoverageCaption } from "./interact.ts"

/** W S G O: the segmented view control, with the key each one has. */
export const VIEW_KINDS: {
  kind: RowKind
  letter: string
  key: string
  label: string
}[] = [
  { kind: "wave", letter: "W", key: "W", label: "wave.kind_wave" },
  { kind: "spectra", letter: "S", key: ".", label: "wave.kind_spectra" },
  {
    kind: "spectrogram",
    letter: "G",
    key: "G",
    label: "wave.kind_spectrogram",
  },
  {
    kind: "particle_motion",
    letter: "O",
    key: "O",
    label: "wave.kind_particle",
  },
]

/** Rows share the pane's height but never get shorter than this. */
export const ROW_MIN_PX = 48
/** Upper bound for user-selected fixed channel row height. */
export const ROW_MAX_PX = 360
/** Step size when nudging row height with `-` / `+`. */
export const ROW_STEP_PX = 16
/** Quick height presets shown in the row-height popover. */
export const ROW_HEIGHT_PRESETS = [48, 64, 96, 128, 180, 240, 320] as const

export function clampRowHeightPx(px: number): number {
  if (!Number.isFinite(px)) {
    return ROW_MIN_PX
  }
  return Math.round(Math.min(ROW_MAX_PX, Math.max(ROW_MIN_PX, px)))
}

export interface RowLayout {
  /** Height of one row in CSS pixels. */
  rowPx: number
  /** Height of all rows together; more than the viewport when it scrolls. */
  contentPx: number
  scrolls: boolean
}

export interface RowLayoutOptions {
  minPx?: number
  /** When non-null, every row uses this fixed height (clamped to `[ROW_MIN_PX, ROW_MAX_PX]`). */
  fixedPx?: number | null
}

/**
 * Rows split the viewport evenly unless a fixed height (`fixedPx`) is set.
 * Below `minPx` (or when `fixedPx * count > viewportPx`) the pane scrolls.
 */
export function rowLayout(
  count: number,
  viewportPx: number,
  minPxOrOpts: number | RowLayoutOptions = ROW_MIN_PX
): RowLayout {
  const minPx =
    typeof minPxOrOpts === "number"
      ? minPxOrOpts
      : (minPxOrOpts.minPx ?? ROW_MIN_PX)
  const fixedPx =
    typeof minPxOrOpts === "number" ? null : (minPxOrOpts.fixedPx ?? null)
  const fallbackPx =
    fixedPx !== null && Number.isFinite(fixedPx)
      ? clampRowHeightPx(fixedPx)
      : minPx
  if (count <= 0 || !(viewportPx > 0)) {
    return { rowPx: fallbackPx, contentPx: 0, scrolls: false }
  }
  if (fixedPx !== null && Number.isFinite(fixedPx)) {
    const rowPx = clampRowHeightPx(fixedPx)
    const contentPx = rowPx * count
    return { rowPx, contentPx, scrolls: contentPx > viewportPx }
  }
  const share = viewportPx / count
  if (share >= minPx) {
    return { rowPx: share, contentPx: viewportPx, scrolls: false }
  }
  return { rowPx: minPx, contentPx: minPx * count, scrolls: true }
}

/** The row at height `y` from the top of the first row, or null. */
export function rowAtY(y: number, rowPx: number, count: number): number | null {
  if (!(rowPx > 0) || count <= 0 || !Number.isFinite(y) || y < 0) {
    return null
  }
  const index = Math.floor(y / rowPx)
  return index < count ? index : null
}

/** First and last row (inclusive) that show in the viewport. */
export function visibleRange(
  scrollTop: number,
  viewportPx: number,
  rowPx: number,
  count: number
): { first: number; last: number } {
  if (count <= 0 || !(rowPx > 0) || !(viewportPx > 0)) {
    return { first: 0, last: -1 }
  }
  const top = Math.max(0, scrollTop)
  const first = Math.min(count - 1, Math.floor(top / rowPx))
  const last = Math.min(count - 1, Math.ceil((top + viewportPx) / rowPx) - 1)
  return { first, last: Math.max(first, last) }
}

/**
 * The view type the selected rows share; "mixed" when they differ, null when
 * nothing is selected.
 */
export function commonKind(
  rows: WaveRow[],
  selection: string[]
): RowKind | "mixed" | null {
  const chosen = new Set(selection)
  let kind: RowKind | null = null
  for (const row of rows) {
    if (!chosen.has(row.nslc)) {
      continue
    }
    if (kind === null) {
      kind = row.kind
    } else if (kind !== row.kind) {
      return "mixed"
    }
  }
  return kind
}

// ------------------------------------------------------------------ sort

export type SortOrder = "station" | "distance" | "p_time"

export interface LatLon {
  lat: number
  lon: number
}

export interface SortContext {
  stations: Station[]
  epicentre: LatLon | null
  picks: { nslc: string; phase: string; time: number }[]
}

/** The located epicentre, else the catalogue reference, else null. */
export function epicentreOf(event: EventView | null): LatLon | null {
  return (
    latLon(event?.origin?.lat, event?.origin?.lon) ??
    latLon(event?.reference?.lat, event?.reference?.lon)
  )
}

function latLon(lat: unknown, lon: unknown): LatLon | null {
  return typeof lat === "number" &&
    typeof lon === "number" &&
    Number.isFinite(lat) &&
    Number.isFinite(lon)
    ? { lat, lon }
    : null
}

/** Great-circle distance in km (spherical Earth, R = 6371 km). */
export function distanceKm(a: LatLon, b: LatLon): number {
  const rad = Math.PI / 180
  const dLat = (b.lat - a.lat) * rad
  const dLon = (b.lon - a.lon) * rad
  const h =
    Math.sin(dLat / 2) ** 2 +
    Math.cos(a.lat * rad) * Math.cos(b.lat * rad) * Math.sin(dLon / 2) ** 2
  return 2 * 6371 * Math.asin(Math.min(1, Math.sqrt(h)))
}

/** Z first, then N/1, then E/2, then anything else. */
export function componentRank(cha: string): number {
  const last = cha.at(-1)?.toUpperCase() ?? ""
  if (last === "Z") {
    return 0
  }
  if (last === "N" || last === "1") {
    return 1
  }
  if (last === "E" || last === "2") {
    return 2
  }
  return 3
}

/** `STA`, `NET`, location, band, component: the station-code order. */
function codeOrder(a: string, b: string): number {
  const [na = "", sa = "", la = "", ca = ""] = a.split(".")
  const [nb = "", sb = "", lb = "", cb = ""] = b.split(".")
  return (
    sa.localeCompare(sb) ||
    na.localeCompare(nb) ||
    la.localeCompare(lb) ||
    ca.slice(0, -1).localeCompare(cb.slice(0, -1)) ||
    componentRank(ca) - componentRank(cb) ||
    ca.localeCompare(cb)
  )
}

/** Sorts by `key` (missing keys last), then by station code. */
function byKey(
  rows: WaveRow[],
  key: (row: WaveRow) => number | null
): WaveRow[] {
  const keyed = rows.map((row) => ({ row, key: key(row) }))
  keyed.sort((a, b) => {
    if (a.key !== null && b.key !== null && a.key !== b.key) {
      return a.key - b.key
    }
    if (a.key === null && b.key !== null) {
      return 1
    }
    if (a.key !== null && b.key === null) {
      return -1
    }
    return codeOrder(a.row.nslc, b.row.nslc)
  })
  return keyed.map((item) => item.row)
}

/**
 * The rows in a new order (docs/DESIGN.md, wave toolbar sort). Components of
 * one station stay together. Rows without a distance or a P pick go last.
 */
export function sortRows(
  rows: WaveRow[],
  order: SortOrder,
  context: SortContext
): WaveRow[] {
  if (order === "station") {
    return [...rows].sort((a, b) => codeOrder(a.nslc, b.nslc))
  }
  if (order === "distance") {
    const epicentre = context.epicentre
    const where = new Map<string, LatLon>()
    for (const station of context.stations) {
      const at = latLon(station.lat, station.lon)
      if (at) {
        where.set(`${station.id.net}.${station.id.sta}`, at)
      }
    }
    return byKey(rows, (row) => {
      const at = where.get(stationOf(row.nslc))
      return epicentre && at ? distanceKm(epicentre, at) : null
    })
  }
  const first = new Map<string, number>()
  for (const pick of context.picks) {
    if (pick.phase !== "P" || !Number.isFinite(pick.time)) {
      continue
    }
    const station = stationOf(pick.nslc)
    const known = first.get(station)
    if (known === undefined || pick.time < known) {
      first.set(station, pick.time)
    }
  }
  return byKey(rows, (row) => first.get(stationOf(row.nslc)) ?? null)
}

/** True when `next` is the same rows in the same order. */
export function sameOrder(a: WaveRow[], b: WaveRow[]): boolean {
  return a.length === b.length && a.every((row, index) => row === b[index])
}

// -------------------------------------------------------------- captions

const SEVERITY: Record<CoverageCaption, number> = {
  failed: 3,
  empty: 2,
  loading: 1,
}

/**
 * The coverage caption that goes on the label's second line: the most severe
 * one that did not fit its gap in the plot.
 */
export function labelCaption(
  captions: { caption: CoverageCaption; fits: boolean }[]
): CoverageCaption | null {
  let best: CoverageCaption | null = null
  for (const item of captions) {
    if (item.fits) {
      continue
    }
    if (best === null || SEVERITY[item.caption] > SEVERITY[best]) {
      best = item.caption
    }
  }
  return best
}

// ------------------------------------------------------ status indicator

export type ChannelHealthStatus =
  | "anomaly"
  | "teleseismic"
  | "no_location"
  | "no_data"
  | "incomplete_data"
  | "missing_channels"
  | "missing_response"
  | "low_sample_rate"
  | "vertical_only"
  | "ready"

export const CHANNEL_STATUS_ORDER: readonly ChannelHealthStatus[] = [
  "anomaly",
  "teleseismic",
  "no_location",
  "no_data",
  "incomplete_data",
  "missing_channels",
  "missing_response",
  "low_sample_rate",
  "vertical_only",
  "ready",
] as const

/**
 * A channel state's status level (docs/DESIGN.md, "Status and channel health"):
 * `ready` is ok, `anomaly` danger, `no_data` and `vertical_only` (an instrument
 * whose metadata lists no horizontals: nothing is missing) neutral, every other
 * state (`teleseismic` among them: a healthy instrument recording a distant
 * earthquake) warn. The monitor wall's station health
 * (`src/shell/stationHealth.ts`) folds its stations the same way.
 */
export function channelStatusLevel(status: ChannelHealthStatus): StatusLevel {
  switch (status) {
    case "ready":
      return "ok"
    case "anomaly":
      return "danger"
    case "no_data":
    case "vertical_only":
      return "none"
    default:
      return "warn"
  }
}

/**
 * How each channel state is drawn: its level's token (following the theme),
 * the 2 px bar beside the wave label, a dot, a chip. The colour only says the
 * level; the state is said in words (the label's second line, the tooltip,
 * the channel details) with the level's icon.
 */
export interface ChannelStatusStyle {
  level: StatusLevel
  /** `var(--ok)` and so on. */
  token: string
  barClass: string
  dotClass: string
  badgeClass: string
  textClass: string
}

export const CHANNEL_STATUS_META: Record<
  ChannelHealthStatus,
  ChannelStatusStyle
> = Object.fromEntries(
  CHANNEL_STATUS_ORDER.map(
    (status): [ChannelHealthStatus, ChannelStatusStyle] => {
      const level = channelStatusLevel(status)
      const style = STATUS_LEVEL_STYLE[level]
      return [
        status,
        {
          level,
          token: style.token,
          barClass: style.fill,
          dotClass: style.fill,
          badgeClass: style.chip,
          textClass: style.text,
        },
      ]
    }
  )
) as Record<ChannelHealthStatus, ChannelStatusStyle>

export const MIN_AI_PICK_RATE_HZ = 20

/**
 * Whole seconds since a live row's newest sample when its data has stopped
 * (older than the live grace window, `LIVE_CHANNEL_GRACE_S`), else null.
 * `latencyS` is the frame row's `now − end of buffer`; null without data.
 */
export function stoppedForS(latencyS: number | null): number | null {
  if (
    latencyS === null ||
    !Number.isFinite(latencyS) ||
    latencyS <= LIVE_CHANNEL_GRACE_S
  ) {
    return null
  }
  return Math.round(latencyS)
}

function channelHasResponse(ch: Station["channels"][number]): boolean {
  return (
    (typeof ch.sensitivity === "number" &&
      Number.isFinite(ch.sensitivity) &&
      ch.sensitivity !== 0) ||
    ch.paz != null
  )
}

export function stationHasResponse(
  station: Station | undefined,
  nslc: string
): boolean {
  if (!station || station.channels.length === 0) {
    return false
  }
  const segs = nslc.split(".")
  const loc = normLoc(segs[2] ?? "")
  const cha = (segs[3] ?? "").trim().toUpperCase()
  if (cha) {
    const exact = station.channels.filter(
      (ch) => normLoc(ch.loc) === loc && ch.cha.trim().toUpperCase() === cha
    )
    if (exact.length > 0) {
      return exact.some(channelHasResponse)
    }
    const band = cha.slice(0, 2)
    const sameBand = station.channels.filter(
      (ch) =>
        normLoc(ch.loc) === loc && ch.cha.trim().toUpperCase().startsWith(band)
    )
    if (sameBand.length > 0) {
      return sameBand.some(channelHasResponse)
    }
  }
  return station.channels.some(channelHasResponse)
}

/**
 * Whether `station` has a complete 3-component instrument (`Z` + `N`/`E` or
 * `Z` + `1`/`2`) eligible for live auto-location (mirrors `monitor_instruments`
 * + `live_count` in `qn-engine/src/monitor.rs`). When `liveChannels` is
 * non-null (after the first `stats` tick), all 3 components must also have
 * live data within the monitor's grace window.
 */
export function stationCanAutoLocate(
  station: Station | undefined,
  liveChannels: ReadonlySet<string> | null
): boolean {
  if (!station || station.channels.length === 0) {
    return false
  }
  const net = station.id.net.trim().toUpperCase()
  const sta = station.id.sta.trim().toUpperCase()
  const groups = new Map<string, { loc: string; chas: Set<string> }>()
  for (const ch of station.channels) {
    const cha = ch.cha.trim().toUpperCase()
    if (cha.length !== 3) {
      continue
    }
    const loc = normLoc(ch.loc)
    const key = `${loc}|${cha.slice(0, 2)}`
    let group = groups.get(key)
    if (!group) {
      group = { loc, chas: new Set() }
      groups.set(key, group)
    }
    group.chas.add(cha)
  }
  for (const { loc, chas } of groups.values()) {
    const arr = [...chas]
    const findComp = (suffix: string) => arr.find((c) => c.endsWith(suffix))
    const z = findComp("Z")
    if (!z) {
      continue
    }
    const n = findComp("N")
    const e = findComp("E")
    const c1 = findComp("1")
    const c2 = findComp("2")
    const triplets: [string, string, string][] = []
    if (n && e) {
      triplets.push([z, n, e])
    }
    if (c1 && c2) {
      triplets.push([z, c1, c2])
    }
    for (const triplet of triplets) {
      if (liveChannels === null) {
        return true
      }
      if (
        triplet.every((cha) => liveChannels.has(`${net}.${sta}.${loc}.${cha}`))
      ) {
        return true
      }
    }
  }
  return false
}

/**
 * Whether `nslc`'s own instrument `(loc, band)` on `station` (or from
 * `siblingChannels`) has a complete 3-component triplet (`Z+N+E` or `Z+1+2`).
 * When `liveChannels` is non-null, all 3 components must also be live.
 */
export function channelHasComplete3c(
  station: Station | undefined,
  nslc: string,
  liveChannels: ReadonlySet<string> | null,
  siblingChannels?: readonly string[]
): boolean {
  const segs = nslc.split(".")
  const net = (segs[0] ?? station?.id.net ?? "").trim().toUpperCase()
  const sta = (segs[1] ?? station?.id.sta ?? "").trim().toUpperCase()
  const targetLoc = normLoc(segs[2] ?? "")
  const targetCha = (segs[3] ?? "").trim().toUpperCase()

  if (targetCha.length !== 3) {
    return stationCanAutoLocate(station, liveChannels)
  }
  const targetBand = targetCha.slice(0, 2)
  const chas = new Set<string>()
  if (station && station.channels.length > 0) {
    for (const ch of station.channels) {
      const cha = ch.cha.trim().toUpperCase()
      if (
        cha.length === 3 &&
        normLoc(ch.loc) === targetLoc &&
        cha.slice(0, 2) === targetBand
      ) {
        chas.add(cha)
      }
    }
  } else if (siblingChannels && siblingChannels.length > 0) {
    for (const raw of siblingChannels) {
      const parts = raw.split(".")
      const loc = normLoc(parts[0] ?? "")
      const cha = (parts[1] ?? raw).trim().toUpperCase()
      if (
        cha.length === 3 &&
        loc === targetLoc &&
        cha.slice(0, 2) === targetBand
      ) {
        chas.add(cha)
      }
    }
  }
  const arr = [...chas]
  const findComp = (suffix: string) => arr.find((c) => c.endsWith(suffix))
  const z = findComp("Z")
  if (!z) {
    return false
  }
  const n = findComp("N")
  const e = findComp("E")
  const c1 = findComp("1")
  const c2 = findComp("2")
  const triplets: [string, string, string][] = []
  if (n && e) {
    triplets.push([z, n, e])
  }
  if (c1 && c2) {
    triplets.push([z, c1, c2])
  }
  for (const triplet of triplets) {
    if (liveChannels === null) {
      return true
    }
    if (
      triplet.every((cha) =>
        liveChannels.has(`${net}.${sta}.${targetLoc}.${cha}`)
      )
    ) {
      return true
    }
  }
  return false
}

/**
 * Whether `station`'s metadata lists `nslc`'s own instrument (loc, band) as
 * a vertical alone: its Z and no horizontal (N, E, 1, 2), as for the
 * vertical-only stations 加入全球測站 adds. Without metadata for the
 * instrument nothing is known: false.
 */
export function metadataListsVerticalOnly(
  station: Station | undefined,
  nslc: string
): boolean {
  const segs = nslc.split(".")
  const loc = normLoc(segs[2] ?? "")
  const cha = (segs[3] ?? "").trim().toUpperCase()
  if (cha.length !== 3 || !station) {
    return false
  }
  const band = cha.slice(0, 2)
  const listed = station.channels
    .map((ch) => ({ loc: normLoc(ch.loc), cha: ch.cha.trim().toUpperCase() }))
    .filter((ch) => ch.cha.length === 3 && ch.loc === loc)
    .filter((ch) => ch.cha.slice(0, 2) === band)
    .map((ch) => ch.cha[2])
  return listed.includes("Z") && !listed.some((c) => "NE12".includes(c))
}

/**
 * Summarizes whether a rendered frame row has no data or gaps/incomplete
 * coverage. A gap is missing data between two held spans, or a fetch that
 * failed or is still loading. What lies before the first held sample or
 * after the last one is outside the record, not a gap: triggered records
 * (JMA strong-motion CSV, event files) start and end at their own times.
 */
export function rowCoverageFlags(
  row: Pick<Row, "coverage" | "count" | "rate">,
  readFailed: boolean
): { noData: boolean; hasGaps: boolean } {
  const held = row.coverage.filter((s) => s.state === "held")
  const noData =
    readFailed ||
    (row.coverage.length > 0
      ? held.length === 0 && row.count === 0
      : row.count === 0 && (!Number.isFinite(row.rate) || row.rate <= 0))
  if (noData) {
    return { noData: true, hasGaps: false }
  }
  const first = held.length > 0 ? Math.min(...held.map((s) => s.t0)) : NaN
  const last = held.length > 0 ? Math.max(...held.map((s) => s.t1)) : NaN
  const spans = [...held].sort((a, b) => a.t0 - b.t0)
  const sampleS =
    Number.isFinite(row.rate) && row.rate > 0 ? 1.5 / row.rate : 0.05
  const split = spans.some(
    (s, i) => i > 0 && s.t0 - (spans[i - 1]?.t1 ?? s.t0) > sampleS
  )
  const hasGaps =
    split ||
    row.coverage.some(
      (s) =>
        s.state === "failed" ||
        s.state === "loading" ||
        ((s.state === "empty" || s.state === "unknown") &&
          s.t1 - s.t0 > 5 &&
          s.t0 >= first &&
          s.t1 <= last)
    )
  return { noData: false, hasGaps }
}

export interface ChannelStatusInput {
  mode: string
  station: Station | undefined
  nslc: string
  liveChannels: ReadonlySet<string> | null
  qcReason: string | null
  rate: number
  noData: boolean
  hasGaps: boolean
  latencyS: number | null
  hasLocationOverride?: boolean
  responseStatus?: string
  siblingChannels?: readonly string[]
}

export interface ChannelStatusEvaluation {
  primary: ChannelHealthStatus
  /** Every active issue in priority order (empty when `primary === "ready"`). */
  issues: ChannelHealthStatus[]
  qcReason: string | null
  hasGaps: boolean
  responseOutOfRange: boolean
  lowSampleRateHz: number | null
}

/**
 * Unified 10-state channel readiness evaluator used identically in Auto (live)
 * and Manual (history/file) modes across both the waveform sidebar and the
 * Channel Details modal.
 */
export function evaluateChannelStatus(
  input: ChannelStatusInput
): ChannelStatusEvaluation {
  const issues: ChannelHealthStatus[] = []
  const qcReason = input.qcReason
  if (qcReason) {
    issues.push(isQcFault(qcReason) ? "anomaly" : "teleseismic")
  }

  const hasLocation =
    input.hasLocationOverride !== undefined
      ? input.hasLocationOverride
      : input.station !== undefined &&
        typeof input.station.lat === "number" &&
        typeof input.station.lon === "number" &&
        Number.isFinite(input.station.lat) &&
        Number.isFinite(input.station.lon)
  if (!hasLocation) {
    issues.push("no_location")
  }

  if (input.noData) {
    issues.push("no_data")
  }

  const hasGaps = !input.noData && input.hasGaps
  if (hasGaps) {
    issues.push("incomplete_data")
  }

  const effectiveLive = input.mode === "live" ? input.liveChannels : null
  // An instrument listed as a vertical alone misses nothing: it is said
  // last, neutrally, after any real issue.
  let verticalOnly = false
  if (
    !channelHasComplete3c(
      input.station,
      input.nslc,
      effectiveLive,
      input.siblingChannels
    )
  ) {
    verticalOnly = metadataListsVerticalOnly(input.station, input.nslc)
    if (!verticalOnly) {
      issues.push("missing_channels")
    }
  }

  const responseOutOfRange = input.responseStatus === "out_of_range"
  const hasResponse =
    input.responseStatus !== undefined
      ? input.responseStatus === "matched_db" ||
        input.responseStatus === "matched_metadata"
      : stationHasResponse(input.station, input.nslc)
  if (!hasResponse) {
    issues.push("missing_response")
  }

  const lowSampleRateHz =
    !input.noData &&
    Number.isFinite(input.rate) &&
    input.rate > 0 &&
    input.rate < MIN_AI_PICK_RATE_HZ
      ? input.rate
      : null
  if (lowSampleRateHz !== null) {
    issues.push("low_sample_rate")
  }
  if (verticalOnly) {
    issues.push("vertical_only")
  }

  return {
    primary: issues[0] ?? "ready",
    issues,
    qcReason,
    hasGaps,
    responseOutOfRange,
    lowSampleRateHz,
  }
}
