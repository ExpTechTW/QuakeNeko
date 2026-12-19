import {
  isQcFault,
  type AutoEventItem,
  type CatalogItem,
  type EventView,
  type MonitorCirclesView,
  type Station,
  type WorkspaceEvent,
} from "@/engine/client.ts"
import { stationId, stationOf } from "@/engine/nslc.ts"
import type { StatusLevel } from "@/lib/status.ts"
import { instrumentsOf } from "@/shell/channels.ts"

// `stationClickChannels` lives in `shell/channels.ts`; re-exported for existing
// importers.
export { stationClickChannels } from "@/shell/channels.ts"

type Point = [number, number]
type Ring = Point[]

export type StationStatus = "unused" | "used" | "mag" | "anomaly"

export interface StationCollection {
  type: "FeatureCollection"
  features: {
    type: "Feature"
    geometry: { type: "Point"; coordinates: Point }
    /**
     * `code` is `NET.STA`; `shown` is true when any of its channels is a wave
     * row (the dot is filled); `health` is the station's status level (the
     * dot's ring); `mag` is true when the station participated in the active
     * event's magnitude calculation, `located` when it participated in its
     * location only (a halo and a ring); `anomaly` is true when basic waveform QC
     * flagged and excluded the station; `status` orders the dots and colours
     * the station codes.
     */
    properties: {
      code: string
      shown: boolean
      health: StatusLevel
      mag: boolean
      located: boolean
      anomaly: boolean
      status: StationStatus
    }
  }[]
}

function finite(value: number | null | undefined): value is number {
  return typeof value === "number" && Number.isFinite(value)
}

/** `NET.STA` of every station that has a wave row. */
export function shownStations(rows: { nslc: string }[]): Set<string> {
  return new Set(rows.map((row) => stationOf(row.nslc)))
}

/**
 * `NET.STA` codes of stations that participated in the active event's location
 * (used arrivals, or picks when no arrivals are listed, or monitor arrival circles).
 */
export function locateStations(
  event: Pick<EventView, "origin" | "picks"> | null,
  monitorCircles: MonitorCirclesView | null
): Set<string> {
  const origin = event?.origin
  if (origin && finite(origin.lat) && finite(origin.lon)) {
    const out = new Set<string>()
    if (origin.arrivals.length > 0) {
      for (const a of origin.arrivals) {
        if (a.used) {
          out.add(stationOf(a.nslc))
        }
      }
    } else {
      for (const p of event?.picks ?? []) {
        out.add(stationOf(p.nslc))
      }
    }
    return out
  }
  const out = new Set<string>()
  for (const c of monitorCircles?.circles ?? []) {
    out.add(c.station)
  }
  return out
}

/**
 * `NET.STA` codes of stations that participated in the active event's
 * magnitude calculation: uses the current workspace event's preferred (ML, else
 * first finite) magnitude when located, otherwise falls back to the newest
 * automatic monitor event's magnitude stations.
 */
export function magnitudeStations(
  event: Pick<EventView, "origin" | "magnitudes"> | null,
  monitorCircles: MonitorCirclesView | null
): Set<string> {
  const origin = event?.origin
  if (origin && finite(origin.lat) && finite(origin.lon)) {
    const mags = event?.magnitudes ?? []
    const preferred =
      mags.find((m) => m.mag_type.toUpperCase() === "ML" && finite(m.value)) ??
      mags.find((m) => finite(m.value))
    if (preferred?.stations && preferred.stations.length > 0) {
      return new Set(preferred.stations)
    }
    const union = new Set<string>()
    for (const m of mags) {
      if (!finite(m.value) || !m.stations) {
        continue
      }
      for (const sta of m.stations) {
        union.add(sta)
      }
    }
    return union
  }
  return new Set(monitorCircles?.magnitude_stations ?? [])
}

const STATUS_Z: Record<StationStatus, number> = {
  unused: 0,
  used: 1,
  mag: 2,
  anomaly: 3,
}

/**
 * One dot per station that has coordinates (docs/UI_REDESIGN.md section 4):
 * filled while it has a wave row, ringed in its health (`health`, the
 * monitor wall's station health; neutral when unknown). `status` orders the
 * dots and colours their codes:
 * - `anomaly`: a basic waveform QC fault excluded it (health danger); a
 *   station recording teleseismic waves is not excluded (health warn).
 * - `mag`: participated in the active event's magnitude (a halo).
 * - `used`: participated in the active event's location (a ring), or
 *   has a wave row when no event is active.
 * - `unused`: not used by the active event (or not shown when idle).
 */
export function stationCollection(
  stations: Station[],
  shown: ReadonlySet<string> = new Set(),
  magUsed: ReadonlySet<string> = new Set(),
  locateUsed?: ReadonlySet<string>,
  qcIssues?: Readonly<Record<string, string>>,
  health?: ReadonlyMap<string, { level: StatusLevel }>
): StationCollection {
  const hasActiveEvent = (locateUsed?.size ?? 0) > 0 || magUsed.size > 0
  const features = stations.flatMap((station) => {
    if (!finite(station.lat) || !finite(station.lon)) {
      return []
    }
    const code = stationId(station)
    // Only a fault excludes; teleseismic waves leave the station in use
    // (its health ring says warn).
    const isAnomaly = isQcFault(qcIssues?.[code])
    const isMag = !isAnomaly && magUsed.has(code)
    const isShown = shown.has(code)
    const isUsed =
      !isAnomaly &&
      !isMag &&
      (hasActiveEvent ? (locateUsed?.has(code) ?? false) : isShown)
    const status: StationStatus = isAnomaly
      ? "anomaly"
      : isMag
        ? "mag"
        : isUsed
          ? "used"
          : "unused"
    return [
      {
        type: "Feature" as const,
        geometry: {
          type: "Point" as const,
          coordinates: [station.lon, station.lat] as Point,
        },
        properties: {
          code,
          shown: isShown,
          health: health?.get(code)?.level ?? "none",
          mag: isMag,
          located: hasActiveEvent && !isAnomaly && !isMag && isUsed,
          anomaly: isAnomaly,
          status,
        },
      },
    ]
  })
  // Draw unused at bottom, then used, then mag, then anomaly on top.
  features.sort(
    (a, b) => STATUS_Z[a.properties.status] - STATUS_Z[b.properties.status]
  )
  return {
    type: "FeatureCollection",
    features,
  }
}

/** Hover text: `TW.NACB`, the name, and instruments as `BH ZNE · HH ZNE`. */
export function stationTip(station: Station): {
  code: string
  name: string
  channels: string
} {
  return {
    code: stationId(station),
    name: station.name === station.id.sta ? "" : station.name,
    channels: instrumentsOf(station)
      .map(
        (instrument) =>
          `${instrument.label} ${instrument.components.map((item) => item.code).join("")}`
      )
      .join(" · "),
  }
}

/**
 * Circle radius in CSS pixels. `4 + 3·(M − 3)`, clamped to 4..18.
 * A missing magnitude is the minimum.
 */
export function catalogRadius(magnitude: number | null): number {
  if (magnitude === null || !Number.isFinite(magnitude)) {
    return 4
  }
  return Math.min(18, Math.max(4, 4 + 3 * (magnitude - 3)))
}

/**
 * The magnitudes of the legend's size key, on the `catalogRadius` scale
 * that catalogue, automatic and workspace events share: M3 is the smallest
 * circle (4 px, as is anything below), M5 10 px, M7 16 px (18 px is reached
 * at M7.7).
 */
export const MAGNITUDE_KEY = [3, 5, 7] as const

export interface CatalogCollection {
  type: "FeatureCollection"
  features: {
    type: "Feature"
    geometry: { type: "Point"; coordinates: Point }
    properties: {
      id: string
      magnitude: number | null
      time: number
      place: string
      radius: number
      /** The current event was loaded from this earthquake (accent ring). */
      loaded: boolean
    }
  }[]
}

/** One circle per catalogue earthquake that has a finite position. */
export function catalogCollection(
  items: CatalogItem[],
  loadedId: string | null = null
): CatalogCollection {
  return {
    type: "FeatureCollection",
    features: items.flatMap((item) => {
      if (!finite(item.lat) || !finite(item.lon)) {
        return []
      }
      const magnitude = finite(item.magnitude) ? item.magnitude : null
      return [
        {
          type: "Feature" as const,
          geometry: {
            type: "Point" as const,
            coordinates: [item.lon, item.lat] as Point,
          },
          properties: {
            id: item.id,
            magnitude,
            time: item.time,
            place: item.place,
            radius: catalogRadius(magnitude),
            loaded: loadedId !== null && item.id === loadedId,
          },
        },
      ]
    }),
  }
}

/** How far back the map draws automatic events (DESIGN.md: the last 24 h). */
export const AUTO_MAP_WINDOW_S = 86_400

export interface AutoCollection {
  type: "FeatureCollection"
  features: {
    type: "Feature"
    geometry: { type: "Point"; coordinates: Point }
    properties: {
      id: string
      magnitude: number | null
      time: number
      radius: number
      /** `open` is drawn outlined, `final` solid. Withdrawn events are left out. */
      status: "open" | "final"
      /** The newest drawn event: a halo around it. */
      newest: boolean
      /** The current event was opened from this one (accent ring). */
      opened: boolean
    }
  }[]
}

/**
 * The automatic events of the 24 h before `now` (the engine's clock, or the
 * replay clock during a replay), oldest first so the newest is drawn on top.
 * Withdrawn events and events without a position are left out. When `now` is
 * unknown nothing is drawn: the window cannot be placed.
 */
export function autoCollection(
  items: AutoEventItem[],
  now: number,
  openedId: string | null = null
): AutoCollection {
  if (!Number.isFinite(now)) {
    return { type: "FeatureCollection", features: [] }
  }
  const shown = items.filter(
    (item) =>
      item.status !== "withdrawn" &&
      finite(item.origin.lat) &&
      finite(item.origin.lon) &&
      finite(item.origin.time) &&
      item.origin.time >= now - AUTO_MAP_WINDOW_S
  )
  shown.sort((a, b) => a.origin.time - b.origin.time)
  const newest = shown.at(-1)?.id ?? null
  return {
    type: "FeatureCollection",
    features: shown.map((item) => {
      const value = item.magnitude?.value
      const magnitude = finite(value) ? value : null
      return {
        type: "Feature" as const,
        geometry: {
          type: "Point" as const,
          coordinates: [item.origin.lon, item.origin.lat] as Point,
        },
        properties: {
          id: item.id,
          magnitude,
          time: item.origin.time,
          radius: catalogRadius(magnitude),
          status: item.status === "final" ? "final" : "open",
          newest: item.id === newest,
          opened: openedId !== null && item.id === openedId,
        },
      }
    }),
  }
}

export interface WorkspaceCollection {
  type: "FeatureCollection"
  features: {
    type: "Feature"
    geometry: { type: "Point"; coordinates: Point }
    properties: {
      id: string
      number: number
      /** `#n`, drawn beside the circle. */
      label: string
      /** The current event (accent); the others are muted. */
      current: boolean
      radius: number
    }
  }[]
}

/**
 * Every workspace event that has a position (docs/DESIGN.md, "Workspace",
 * *Display* → *Map*), one circle each sized by magnitude like the catalogue.
 * The other events come first in list order and the current one last, so it
 * is drawn on top.
 */
export function workspaceCollection(
  events: WorkspaceEvent[],
  currentId: string | null
): WorkspaceCollection {
  const placed = events.filter((item) => finite(item.lat) && finite(item.lon))
  const ordered = [
    ...placed.filter((item) => item.id !== currentId),
    ...placed.filter((item) => item.id === currentId),
  ]
  return {
    type: "FeatureCollection",
    features: ordered.map((item) => {
      const value = item.magnitude?.value
      return {
        type: "Feature" as const,
        geometry: {
          type: "Point" as const,
          coordinates: [item.lon ?? 0, item.lat ?? 0] as Point,
        },
        properties: {
          id: item.id,
          number: item.number,
          label: `#${item.number}`,
          current: item.id === currentId,
          radius: catalogRadius(finite(value) ? value : null),
        },
      }
    }),
  }
}

const EARTH_KM = 6371

/**
 * A closed ring of `steps` points at `radiusKm` around a point (great-circle
 * destination), first point repeated at the end, coordinates `[lon, lat]`.
 */
export function circleRing(
  lat: number,
  lon: number,
  radiusKm: number,
  steps = 64
): Ring {
  const angular = radiusKm / EARTH_KM
  const phi = (lat * Math.PI) / 180
  const lambda = (lon * Math.PI) / 180
  // Loop invariants, hoisted: the same calls on the same arguments, and the
  // same products in the same order, so every point is bit for bit the same.
  const sinPhi = Math.sin(phi)
  const cosPhi = Math.cos(phi)
  const sinAngular = Math.sin(angular)
  const cosAngular = Math.cos(angular)
  const ring: Ring = []
  for (let i = 0; i < steps; i += 1) {
    const bearing = (2 * Math.PI * i) / steps
    const phi2 = Math.asin(
      sinPhi * cosAngular + cosPhi * sinAngular * Math.cos(bearing)
    )
    const lambda2 =
      lambda +
      Math.atan2(
        Math.sin(bearing) * sinAngular * cosPhi,
        cosAngular - sinPhi * Math.sin(phi2)
      )
    ring.push([(lambda2 * 180) / Math.PI, (phi2 * 180) / Math.PI])
  }
  const first = ring[0]
  if (first) {
    ring.push([first[0], first[1]])
  }
  return ring
}

export type EventFeature =
  | {
      type: "Feature"
      geometry: { type: "Polygon"; coordinates: Ring[] }
      properties: { kind: "erh"; radius_km: number }
    }
  | {
      type: "Feature"
      geometry: { type: "Point"; coordinates: Point }
      properties: { kind: "origin" | "reference" }
    }

export interface EventCollection {
  type: "FeatureCollection"
  features: EventFeature[]
}

type EventPlaces = Pick<EventView, "origin" | "reference">

/**
 * The current event on the map: the ERH circle (when the origin has a
 * horizontal error), the reference hypocentre (hollow circle) and the origin
 * (star), in drawing order.
 */
export function eventCollection(event: EventPlaces | null): EventCollection {
  const features: EventFeature[] = []
  const origin = event?.origin
  const reference = event?.reference
  const located =
    origin && finite(origin.lat) && finite(origin.lon) ? origin : null
  if (located && finite(located.erh_km) && located.erh_km > 0) {
    features.push({
      type: "Feature",
      geometry: {
        type: "Polygon",
        coordinates: [
          circleRing(located.lat ?? 0, located.lon ?? 0, located.erh_km),
        ],
      },
      properties: { kind: "erh", radius_km: located.erh_km },
    })
  }
  if (reference && finite(reference.lat) && finite(reference.lon)) {
    features.push({
      type: "Feature",
      geometry: { type: "Point", coordinates: [reference.lon, reference.lat] },
      properties: { kind: "reference" },
    })
  }
  if (located) {
    features.push({
      type: "Feature",
      geometry: {
        type: "Point",
        coordinates: [located.lon ?? 0, located.lat ?? 0],
      },
      properties: { kind: "origin" },
    })
  }
  return { type: "FeatureCollection", features }
}

export type CircleFeature =
  | {
      type: "Feature"
      geometry: { type: "LineString"; coordinates: Ring }
      properties: {
        kind: "arrival"
        phase: "P" | "S"
        station: string
        radius_km: number
        /** True when > 25 circles: draw thinner & fainter so dense bundles stay legible. */
        dense: boolean
      }
    }
  | {
      type: "Feature"
      geometry: { type: "LineString"; coordinates: Ring }
      properties: {
        kind: "erh"
        radius_km: number
      }
    }

export interface CircleCollection {
  type: "FeatureCollection"
  features: CircleFeature[]
}

const CIRCLE_STEPS = 128
const DENSE_CIRCLES = 25

/**
 * gdms-eq style arrival location circles (P solid, S dashed, centered at each
 * used station with radius `dist_km + residual / dtdd`): uses the current
 * workspace event when located, otherwise falls back to the live monitor's
 * newest automatic event. S circles are emitted first so P sits on top.
 */
export function arrivalCirclesCollection(
  origin: EventView["origin"] | null,
  stationsByCode: ReadonlyMap<string, Station>,
  monitorCircles: MonitorCirclesView | null,
  show: boolean
): CircleCollection {
  if (!show) {
    return { type: "FeatureCollection", features: [] }
  }
  const hasOrigin = origin !== null && finite(origin.lat) && finite(origin.lon)
  const items: {
    station: string
    lat: number
    lon: number
    phase: "P" | "S"
    radius_km: number
  }[] = []
  let fallbackErh: { lat: number; lon: number; radius_km: number } | null = null

  if (hasOrigin) {
    const seen = new Set<string>()
    for (const arrival of origin.arrivals) {
      if (!arrival.used) {
        continue
      }
      if (arrival.phase !== "P" && arrival.phase !== "S") {
        continue
      }
      const radius =
        finite(arrival.radius_km) && arrival.radius_km > 0
          ? arrival.radius_km
          : finite(arrival.distance_km) && arrival.distance_km > 0
            ? arrival.distance_km
            : null
      if (radius === null) {
        continue
      }
      const code = stationOf(arrival.nslc)
      const key = `${code}|${arrival.phase}`
      if (seen.has(key)) {
        continue
      }
      const station = stationsByCode.get(code)
      if (!station || !finite(station.lat) || !finite(station.lon)) {
        continue
      }
      seen.add(key)
      items.push({
        station: code,
        lat: station.lat,
        lon: station.lon,
        phase: arrival.phase,
        radius_km: radius,
      })
    }
  } else if (monitorCircles) {
    for (const c of monitorCircles.circles) {
      if (
        (c.phase !== "P" && c.phase !== "S") ||
        !finite(c.lat) ||
        !finite(c.lon) ||
        !finite(c.radius_km) ||
        c.radius_km <= 0
      ) {
        continue
      }
      items.push({
        station: c.station,
        lat: c.lat,
        lon: c.lon,
        phase: c.phase,
        radius_km: c.radius_km,
      })
    }
    if (
      finite(monitorCircles.lat) &&
      finite(monitorCircles.lon) &&
      finite(monitorCircles.erh_km) &&
      monitorCircles.erh_km > 0
    ) {
      fallbackErh = {
        lat: monitorCircles.lat,
        lon: monitorCircles.lon,
        radius_km: monitorCircles.erh_km,
      }
    }
  }

  // S first so P circles sit on top (gdms-eq convention).
  items.sort((a, b) => {
    const ra = a.phase === "S" ? 0 : 1
    const rb = b.phase === "S" ? 0 : 1
    return ra - rb || a.station.localeCompare(b.station)
  })
  const dense = items.length > DENSE_CIRCLES
  const features: CircleFeature[] = items.map((item) => ({
    type: "Feature",
    geometry: {
      type: "LineString",
      coordinates: circleRing(item.lat, item.lon, item.radius_km, CIRCLE_STEPS),
    },
    properties: {
      kind: "arrival",
      phase: item.phase,
      station: item.station,
      radius_km: item.radius_km,
      dense,
    },
  }))
  if (fallbackErh) {
    features.push({
      type: "Feature",
      geometry: {
        type: "LineString",
        coordinates: circleRing(
          fallbackErh.lat,
          fallbackErh.lon,
          fallbackErh.radius_km,
          64
        ),
      },
      properties: { kind: "erh", radius_km: fallbackErh.radius_km },
    })
  }
  return { type: "FeatureCollection", features }
}

/** `[[west, south], [east, north]]`. */
export type Bounds = [Point, Point]

function boundsOf(points: Point[]): Bounds | null {
  if (points.length === 0) {
    return null
  }
  let west = Infinity
  let south = Infinity
  let east = -Infinity
  let north = -Infinity
  for (const [lon, lat] of points) {
    west = Math.min(west, lon)
    east = Math.max(east, lon)
    south = Math.min(south, lat)
    north = Math.max(north, lat)
  }
  return [
    [west, south],
    [east, north],
  ]
}

/** The box around every located station, or null when none has a position. */
export function stationBounds(stations: Station[]): Bounds | null {
  return boundsOf(
    stations.flatMap((station) =>
      finite(station.lat) && finite(station.lon)
        ? [[station.lon, station.lat] as Point]
        : []
    )
  )
}

/** Where the 事件 button and the automatic fit go. */
export interface EventFocus {
  lat: number
  lon: number
  radiusKm: number
}

/** The smallest box a fit shows around the event, so it never zooms to a point. */
export const FOCUS_MIN_KM = 25

/** The located origin (with its ERH), else the reference hypocentre, else null. */
export function eventFocus(event: EventPlaces | null): EventFocus | null {
  const origin = event?.origin
  if (origin && finite(origin.lat) && finite(origin.lon)) {
    const erh = finite(origin.erh_km) && origin.erh_km > 0 ? origin.erh_km : 0
    return {
      lat: origin.lat,
      lon: origin.lon,
      radiusKm: Math.max(FOCUS_MIN_KM, erh),
    }
  }
  const reference = event?.reference
  if (reference && finite(reference.lat) && finite(reference.lon)) {
    return { lat: reference.lat, lon: reference.lon, radiusKm: FOCUS_MIN_KM }
  }
  return null
}

/** The box around a focus: its circle's extent. */
export function focusBounds(focus: EventFocus): Bounds {
  const bounds = boundsOf(circleRing(focus.lat, focus.lon, focus.radiusKm, 16))
  return (
    bounds ?? [
      [focus.lon, focus.lat],
      [focus.lon, focus.lat],
    ]
  )
}

/** What the automatic fit has seen: the active event key, catalogue id, and whether an origin existed. */
export interface FitMemo {
  eventKey: string | null
  catalogId: string | null
  located: boolean
}

export const FIT_START: FitMemo = {
  eventKey: null,
  catalogId: null,
  located: false,
}

export type FitEvent = EventPlaces & {
  current_id?: string | null
  auto_id?: string | null
  path?: string | null
}

/**
 * Decides when the map should auto-focus:
 * - `fit`: when switching to another event, loading a catalogue earthquake, or
 *   when an origin first appears on the current event. Relocating or editing
 *   picks on the same event does not refit.
 * - `exited`: when leaving a located/catalogue event back to an empty event so
 *   the map can focus back to the latest automatic event.
 */
export function fitTrigger(
  memo: FitMemo,
  event: FitEvent | null
): { memo: FitMemo; fit: boolean; exited: boolean } {
  const catalogId = event?.reference?.catalog_id ?? null
  const origin = event?.origin
  const located = Boolean(origin && finite(origin.lat) && finite(origin.lon))
  const hasFocus = eventFocus(event ?? null) !== null
  const eventKey = hasFocus
    ? (event?.auto_id ?? event?.path ?? catalogId ?? event?.current_id ?? null)
    : null
  const next: FitMemo = { eventKey, catalogId, located }
  const switched = eventKey !== null && eventKey !== memo.eventKey
  const loaded = catalogId !== null && catalogId !== memo.catalogId
  const appeared = located && !memo.located
  const exited = (memo.located || memo.catalogId !== null) && !hasFocus
  const unchanged =
    next.eventKey === memo.eventKey &&
    next.catalogId === memo.catalogId &&
    next.located === memo.located
  return {
    memo: unchanged ? memo : next,
    fit: (switched || loaded || appeared) && hasFocus,
    exited,
  }
}

/** A star's outline: `points` tips at `outer`, notches at `inner`, first tip up. */
export function starPoints(
  cx: number,
  cy: number,
  outer: number,
  inner: number,
  points = 5
): Point[] {
  const out: Point[] = []
  for (let i = 0; i < points * 2; i += 1) {
    const radius = i % 2 === 0 ? outer : inner
    const angle = -Math.PI / 2 + (Math.PI * i) / points
    out.push([cx + radius * Math.cos(angle), cy + radius * Math.sin(angle)])
  }
  return out
}
