import type { EventView, RowKind, Station } from "@/engine/client.ts"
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
