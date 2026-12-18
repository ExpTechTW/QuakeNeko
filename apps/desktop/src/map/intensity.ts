import type {
  IntensityMapView,
  IntensityScaleId,
  MapMode,
  ScaleReading,
  StationIntensity,
  TimeWindow,
} from "@/engine/client.ts"
import {
  BELOW_SCALE_STYLE,
  cwaOldStyle,
  INTENSITY_STEPS,
  intensityStepIndex,
  intensityStepStyle,
  lpgmClassStyle,
  romanLevelStyle,
  type ScaleStyle,
} from "@/lib/intensityScale.ts"
import type {
  AutoCollection,
  Bounds,
  CatalogCollection,
  CircleCollection,
  EventCollection,
  StationCollection,
  WorkspaceCollection,
} from "./overlay.ts"

/**
 * The map's 震度 mode: which mark each station gets on the selected scale,
 * the legend's steps, the layers the mode hides, and when to ask the engine
 * again. The engine reads the intensities (`intensityMap`); this only
 * decides how they are drawn.
 */

/** The scales the mode offers, in the selector's order. */
export const INTENSITY_SCALES: readonly IntensityScaleId[] = [
  "cwa",
  "cwa_old",
  "jma",
  "lpgm",
  "mmi",
  "csis",
]

/** Each scale's name key, as the selector and the caption show it. */
export const SCALE_LABEL_KEYS: Record<IntensityScaleId, string> = {
  cwa: "map.scale_cwa",
  cwa_old: "map.scale_cwa_old",
  jma: "map.scale_jma",
  lpgm: "map.scale_lpgm",
  mmi: "map.scale_mmi",
  csis: "map.scale_csis",
}

/** A station's reading on `scale`; null when it was not read on it. */
export function scaleReading(
  station: StationIntensity,
  scale: IntensityScaleId
): ScaleReading | null {
  if (station.status !== "ok" || !station.scales) {
    return null
  }
  return station.scales[scale] ?? null
}

/**
 * A class label as TREM draws it on a badge: `5-` `5+` `6-` `6+` become
 * 5⁻ 5⁺ 6⁻ 6⁺; anything else is unchanged.
 */
export function badgeLabel(label: string): string {
  return label.replace(/^([56])-$/, "$1⁻").replace(/^([56])\+$/, "$1⁺")
}

/** What a station gets on the map. */
export type IntensityMark =
  /** A ball filled with the level's colour, the level inside. */
  | { kind: "ball"; label: string; style: ScaleStyle; rank: number }
  /** Measured something, but below the scale's first felt step. */
  | { kind: "dot"; style: ScaleStyle; rank: -1 }

/**
 * The mark of a reading on `scale`, or null for none (not measured, or
 * nothing at all). A grey dot when the station measured something above
 * zero that stays under the first step: CWA (2020 or pre-2020) or JMA
 * class 0 with an instrumental intensity above 0, LPGM class 0 with `Sva`
 * above 0, MMI or CSIS level I. `rank` orders the marks: higher levels
 * drawn on top.
 */
export function intensityMark(
  reading: ScaleReading | null,
  scale: IntensityScaleId
): IntensityMark | null {
  if (!reading || !Number.isFinite(reading.value)) {
    return null
  }
  const dot: IntensityMark = { kind: "dot", style: BELOW_SCALE_STYLE, rank: -1 }
  switch (scale) {
    case "cwa":
    case "jma": {
      const step = intensityStepIndex(reading.class)
      if (step === null) {
        return null
      }
      if (step === 0) {
        return reading.value > 0 ? dot : null
      }
      return {
        kind: "ball",
        label: badgeLabel(reading.class),
        style: intensityStepStyle(reading.class),
        rank: step,
      }
    }
    case "cwa_old": {
      const cls = /^[0-7]$/.test(reading.class.trim())
        ? Number(reading.class.trim())
        : null
      if (cls === null) {
        return null
      }
      if (cls === 0) {
        return reading.value > 0 ? dot : null
      }
      return {
        kind: "ball",
        label: String(cls),
        style: cwaOldStyle(cls),
        rank: cls,
      }
    }
    case "lpgm": {
      const cls = Math.round(reading.level)
      if (cls <= 0) {
        return reading.value > 0 ? dot : null
      }
      return {
        kind: "ball",
        label: String(Math.min(4, cls)),
        style: lpgmClassStyle(cls),
        rank: cls,
      }
    }
    case "mmi":
    case "csis": {
      const level = Math.round(reading.level)
      if (level < 1) {
        return null
      }
      if (level === 1) {
        return dot
      }
      return {
        kind: "ball",
        label: reading.class,
        style: romanLevelStyle(level),
        rank: level,
      }
    }
  }
}

/** One station drawn in the 震度 mode. */
export interface IntensityPoint {
  code: string
  lng: number
  lat: number
  mark: IntensityMark
}

/**
 * The stations of `view` that get a mark on `scale`, lowest first so the
 * higher levels are drawn on top. Stations with no mark are left out.
 */
export function intensityPoints(
  view: IntensityMapView | null,
  scale: IntensityScaleId
): IntensityPoint[] {
  if (!view) {
    return []
  }
  const points: IntensityPoint[] = []
  for (const station of view.stations) {
    if (!Number.isFinite(station.lat) || !Number.isFinite(station.lon)) {
      continue
    }
    const mark = intensityMark(scaleReading(station, scale), scale)
    if (mark) {
      points.push({
        code: station.station,
        lng: station.lon,
        lat: station.lat,
        mark,
      })
    }
  }
  return points.sort((a, b) => a.mark.rank - b.mark.rank)
}

const ROMAN = [
  "",
  "I",
  "II",
  "III",
  "IV",
  "V",
  "VI",
  "VII",
  "VIII",
  "IX",
  "X",
  "XI",
  "XII",
] as const

/** One step of the legend: its label and colours. */
export interface LegendStep {
  label: string
  style: ScaleStyle
}

/**
 * The legend's felt steps of `scale`, lowest first (the legend draws them
 * top down from the highest, as TREM's does): 1 … 7 for CWA and JMA, the
 * CWA pre-2020 classes 1–7, the long-period classes 1–4, MMI II–X (the
 * reading stops at X), CSIS II–XII. Level 0 / I is the grey dot's entry,
 * not a step.
 */
export function legendSteps(scale: IntensityScaleId): LegendStep[] {
  switch (scale) {
    case "cwa":
    case "jma":
      return INTENSITY_STEPS.slice(1).map((step) => ({
        label: badgeLabel(step),
        style: intensityStepStyle(step),
      }))
    case "cwa_old":
      return [1, 2, 3, 4, 5, 6, 7].map((cls) => ({
        label: String(cls),
        style: cwaOldStyle(cls),
      }))
    case "lpgm":
      return [1, 2, 3, 4].map((cls) => ({
        label: String(cls),
        style: lpgmClassStyle(cls),
      }))
    case "mmi":
    case "csis": {
      const top = scale === "mmi" ? 10 : 12
      const steps: LegendStep[] = []
      for (let level = 2; level <= top; level += 1) {
        steps.push({ label: ROMAN[level] ?? "", style: romanLevelStyle(level) })
      }
      return steps
    }
  }
}

/** What the overlay sources draw: one collection per GeoJSON source. */
export interface MapOverlays {
  stations: StationCollection
  catalog: CatalogCollection
  origin: EventCollection
  circles: CircleCollection
  auto: AutoCollection
  workspace: WorkspaceCollection
}

const EMPTY_OVERLAYS: Omit<MapOverlays, "origin"> = {
  stations: { type: "FeatureCollection", features: [] },
  catalog: { type: "FeatureCollection", features: [] },
  circles: { type: "FeatureCollection", features: [] },
  auto: { type: "FeatureCollection", features: [] },
  workspace: { type: "FeatureCollection", features: [] },
}

/** The sources 震度 empties: every overlay but the selected event's epicentre. */
export const LOCATE_ONLY_SOURCES = Object.keys(EMPTY_OVERLAYS) as readonly (
  "stations" | "catalog" | "circles" | "auto" | "workspace"
)[]

/**
 * What the overlay sources draw in `mode`. 定位 draws `all`, the very
 * objects given. 震度 keeps the map clean: no stations (so no rings or
 * codes), events, automatic events, catalogue or arrival circles, and of
 * the current event only its epicentre (the origin star, or the catalogue
 * reference), without the error circle. The user's toggles (定位圓, 目錄地震,
 * 測站代碼) shape `all` and are never changed here, so switching back to 定位
 * draws exactly what was drawn before.
 */
export function overlaysForMode(mode: MapMode, all: MapOverlays): MapOverlays {
  if (mode === "locate") {
    return all
  }
  const epicentre = all.origin.features.filter(
    (feature) => feature.properties.kind !== "erh"
  )
  return {
    ...EMPTY_OVERLAYS,
    origin:
      epicentre.length === all.origin.features.length
        ? all.origin
        : { type: "FeatureCollection", features: epicentre },
  }
}

/** Seconds between two readings of a live window. */
export const LIVE_REFRESH_S = 5
/** Seconds a fixed window must stay put before it is read. */
export const SETTLE_S = 0.3

/** The window the 震度 mode reads: what the waveform panel shows now. */
export function measuredWindow(
  window: TimeWindow,
  now: number
): { t0: number; t1: number; live: boolean } | null {
  if (window.kind === "fixed") {
    return window.t1 > window.t0
      ? { t0: window.t0, t1: window.t1, live: false }
      : null
  }
  if (!Number.isFinite(now) || !(window.span_s > 0)) {
    return null
  }
  return { t0: now - window.span_s, t1: now, live: true }
}

/** What the request scheduler remembers between its checks. */
export interface ScheduleState {
  /** The window last asked for; null before any. */
  asked: { t0: number; t1: number } | null
  /** When it was asked (ms, `performance.now()`). */
  askedAt: number
  /** A request is still running. */
  pending: boolean
  /** A fixed window seen and since when (ms), while it settles. */
  seen: { t0: number; t1: number; at: number } | null
}

export const SCHEDULE_START: ScheduleState = {
  asked: null,
  askedAt: Number.NEGATIVE_INFINITY,
  pending: false,
  seen: null,
}

function sameWindow(
  a: { t0: number; t1: number } | null,
  b: { t0: number; t1: number }
): boolean {
  return a !== null && a.t0 === b.t0 && a.t1 === b.t1
}

/**
 * Whether to ask for `wanted` at `nowMs`, and the state after. A live
 * window is read at most every {@link LIVE_REFRESH_S} s, and never while a
 * reading still runs (each would replace the last, and none would finish).
 * A fixed window is read once it has stayed put for {@link SETTLE_S} s,
 * replacing a reading of an older window; the same window is read again
 * every {@link LIVE_REFRESH_S} s for data that arrived since (the engine
 * answers from its cache when none did).
 */
export function scheduleRequest(
  state: ScheduleState,
  wanted: { t0: number; t1: number; live: boolean } | null,
  nowMs: number
): { ask: boolean; state: ScheduleState } {
  if (!wanted) {
    return { ask: false, state: { ...state, seen: null } }
  }
  const window = { t0: wanted.t0, t1: wanted.t1 }
  const stale = nowMs - state.askedAt >= LIVE_REFRESH_S * 1000
  const ask = (): { ask: boolean; state: ScheduleState } => ({
    ask: true,
    state: { asked: window, askedAt: nowMs, pending: true, seen: null },
  })
  if (wanted.live) {
    return !state.pending && stale ? ask() : { ask: false, state }
  }
  if (sameWindow(state.asked, window)) {
    return !state.pending && stale
      ? ask()
      : { ask: false, state: { ...state, seen: null } }
  }
  if (!state.seen || !sameWindow(state.seen, window)) {
    return { ask: false, state: { ...state, seen: { ...window, at: nowMs } } }
  }
  return nowMs - state.seen.at >= SETTLE_S * 1000
    ? ask()
    : { ask: false, state }
}

/**
 * Where the 震度 mode frames the map: the box around the stations the
 * engine measured (status ok, finite coordinates), and a key naming that
 * set of stations. The map frames once per key, so a live recompute or a
 * scale change on the same stations leaves the user's pan alone, while new
 * data elsewhere (an import of another region) frames again. Null when
 * nothing was measured.
 */
export function intensityFrame(
  view: IntensityMapView | null
): { key: string; bounds: Bounds } | null {
  if (!view) {
    return null
  }
  const placed = view.stations.filter(
    (item) =>
      item.status === "ok" &&
      Number.isFinite(item.lat) &&
      Number.isFinite(item.lon)
  )
  if (placed.length === 0) {
    return null
  }
  let west = Infinity
  let south = Infinity
  let east = -Infinity
  let north = -Infinity
  for (const item of placed) {
    west = Math.min(west, item.lon)
    east = Math.max(east, item.lon)
    south = Math.min(south, item.lat)
    north = Math.max(north, item.lat)
  }
  const key = placed
    .map((item) => item.station)
    .sort()
    .join(",")
  return {
    key,
    bounds: [
      [west, south],
      [east, north],
    ],
  }
}
