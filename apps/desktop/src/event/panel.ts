import type {
  EventCommand,
  EventView,
  MessageView,
  TimeWindow,
} from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { magnitudeLabel } from "@/monitor/format.ts"
import { toNslc, windowEdges } from "@/state/workspace.ts"
import {
  componentLetter,
  fixed,
  preferredMagnitude,
  stationCode,
  stationKey,
} from "./format.ts"

/**
 * Pure logic of the event panel (docs/DESIGN.md, "Event panel"). Nothing
 * here opens or folds a section: only the user does that.
 */

export type Section = "events" | "picks" | "locate" | "magnitude"

/** Where an engine message is shown: under a section, or under the header. */
export type MessagePlace = Section | "header"

/** The one action drawn as a solid accent button, if any. */
export type Suggestion = "autopick" | "locate" | "magnitude" | null

export type Translate = (key: string) => string

const DASH = "—"
const BUSY = "event.busy"

/** Velocity models the engine registers (it has no command that lists them). */
export const MODELS = [
  { value: "taiwan_h14_1d", labelKey: "event.model_taiwan_h14_1d" },
  { value: "taiwan_1d", labelKey: "event.model_taiwan_1d" },
  { value: "swarm_default", labelKey: "event.model_swarm_default" },
  { value: "tw_ps_h14", labelKey: "event.model_tw_ps_h14" },
] as const

/** The models as a menu lists them, in the page's language. */
export function modelChoices(t: Translate): { value: string; label: string }[] {
  return MODELS.map((item) => ({ value: item.value, label: t(item.labelKey) }))
}

export const METHODS = [
  { value: "phasenet", label: "AI" },
  { value: "sta_lta", label: "STA/LTA" },
] as const

/** Localized label for a pick method (hides internal ML model branding). */
export function formatPickMethod(method: string, t: Translate): string {
  const lower = method.trim().toLowerCase()
  if (lower === "phasenet" || lower.startsWith("phasenet")) {
    return t("event.method_ai")
  }
  if (lower === "manual") {
    return t("event.method_manual")
  }
  return method
}

/** The 3-D model, whose travel-time tables are built in the background. */
export const TABLE_MODEL = "tw_ps_h14"

const TERM_MODELS = new Set<string>(["taiwan_h14_1d", "tw_ps_h14"])

/** Station terms exist only for these models; the checkbox shows only for them. */
export function hasStationTerms(model: string): boolean {
  return TERM_MODELS.has(model)
}

/** A model's name, or its id when the page does not know it. */
export function modelLabel(model: string, t: Translate): string {
  const known = MODELS.find((item) => item.value === model)
  return known ? t(known.labelKey) : model
}

/** A prerequisite holds when the engine reports none, or only that a job runs. */
export function holds(message: MessageView | null): boolean {
  return message === null || message.key === BUSY
}

/**
 * Auto-pick while there are no picks; Locate when it can run and there is no
 * origin or it is stale; Compute magnitude when there is an origin and no
 * magnitudes or they are stale. Otherwise nothing is suggested.
 */
export function suggestedAction(
  event: Pick<
    EventView,
    | "picks"
    | "origin"
    | "origin_stale"
    | "magnitudes"
    | "magnitudes_stale"
    | "prerequisites"
  >
): Suggestion {
  if (event.picks.length === 0) {
    return holds(event.prerequisites.autopick) ? "autopick" : null
  }
  if (
    holds(event.prerequisites.locate) &&
    (event.origin === null || event.origin_stale)
  ) {
    return "locate"
  }
  if (
    event.origin !== null &&
    holds(event.prerequisites.magnitudes) &&
    (event.magnitudes.length === 0 || event.magnitudes_stale)
  ) {
    return "magnitude"
  }
  return null
}

/** The section whose job is running. Only `pending` decides. */
export function runningSection(pending: string | null): Section | null {
  switch (pending) {
    case "loading":
    case "picking":
      return "picks"
    case "locating":
      return "locate"
    case "magnitudes":
      return "magnitude"
    default:
      return null
  }
}

export type ChipState = "empty" | "dirty" | "saved" | "clean"

/**
 * Header chip: `未儲存 ●` when there are unsaved edits, `已儲存 <file>` after a
 * save or open, `空白` without picks; `clean` is an unsaved event that has
 * picks but no edits (shown as `未儲存` without the dot).
 */
export function headerChip(
  event: Pick<EventView, "dirty" | "path" | "picks"> | null
): { state: ChipState; name: string | null } {
  if (event?.dirty) {
    return { state: "dirty", name: event.path }
  }
  if (event?.path) {
    return { state: "saved", name: event.path }
  }
  if (!event || event.picks.length === 0) {
    return { state: "empty", name: null }
  }
  return { state: "clean", name: null }
}

export function stationCount(picks: { nslc: string }[]): number {
  return new Set(picks.map((pick) => stationKey(pick.nslc))).size
}

/** `14 筆 · 8 站`. */
export function pickSummary(picks: { nslc: string }[], t: Translate): string {
  return fill(t("inspector.result_picks"), {
    picks: String(picks.length),
    stations: String(stationCount(picks)),
  })
}

/** `23.95 N 121.60 E · 深 14.6 km · B`, or an em dash without an origin. */
export function originSummary(
  origin: Pick<
    NonNullable<EventView["origin"]>,
    "lat" | "lon" | "depth_km" | "quality"
  > | null,
  t: Translate
): string {
  if (!origin) {
    return DASH
  }
  const line = fill(t("inspector.result_origin"), {
    lat: fixed(origin.lat, 2),
    lon: fixed(origin.lon, 2),
    depth: fixed(origin.depth_km, 1),
  })
  return origin.quality === "" ? line : `${line} · ${origin.quality}`
}

/** `ML 4.5` (the preferred magnitude), or an em dash. */
export function magnitudeSummary(magnitudes: EventView["magnitudes"]): string {
  const chosen = preferredMagnitude(magnitudes)
  return chosen ? magnitudeLabel(chosen.value, chosen.mag_type) : DASH
}

/** Which out-of-date banners to show. A banner needs a result to be stale. */
export function staleBanners(
  event: Pick<
    EventView,
    "origin" | "origin_stale" | "magnitudes" | "magnitudes_stale"
  >
): { origin: boolean; magnitudes: boolean } {
  return {
    origin: event.origin !== null && event.origin_stale,
    magnitudes: event.magnitudes.length > 0 && event.magnitudes_stale,
  }
}

const HEADER_KEYS = new Set([
  "event.saved",
  "event.save_failed",
  "event.opened",
  "event.open_failed",
  "event.exported",
  "event.export_failed",
  "event.no_events_dir",
  "event.unknown_catalog_id",
])

const EVENTS_KEYS = new Set(["event.no_such_event"])

const PICK_KEYS = new Set([
  "event.auto_result",
  "event.auto_result_missing",
  "event.no_earthquake",
  "event.no_earthquake_missing",
  "event.loading",
  "event.no_channels",
  "event.no_data",
  "event.picker_not_built",
  "event.phasenet_model",
  "event.no_such_pick",
  "event.nothing_to_undo",
  "event.nothing_to_redo",
  "event.open_analyze_window",
])

const LOCATE_KEYS = new Set([
  "event.fallback_1d",
  "event.unknown_model",
  "event.building_tables",
  "event.no_stations_for_tables",
  "event.need_picks",
])

const MAGNITUDE_KEYS = new Set(["event.no_magnitude", "event.locate_first"])

/**
 * Where the engine's message for the last action goes. Keys that belong to
 * one place go there; the rest (errors, cancel) go under the section of the
 * last action or job, `fallback`.
 */
export function messagePlace(
  key: string,
  fallback: MessagePlace
): MessagePlace {
  if (HEADER_KEYS.has(key)) {
    return "header"
  }
  if (EVENTS_KEYS.has(key)) {
    return "events"
  }
  if (PICK_KEYS.has(key)) {
    return "picks"
  }
  if (LOCATE_KEYS.has(key)) {
    return "locate"
  }
  if (MAGNITUDE_KEYS.has(key)) {
    return "magnitude"
  }
  return fallback
}

const FAILURE_KEYS = new Set([
  "event.error",
  "event.no_such_event",
  "event.no_such_pick",
  "event.save_failed",
  "event.open_failed",
  "event.export_failed",
  "event.no_events_dir",
  "event.unknown_catalog_id",
  "event.unknown_model",
  "event.phasenet_model",
  "event.picker_not_built",
  "event.no_data",
  "event.no_channels",
  "event.no_station_coordinates",
  "event.no_stations_for_tables",
  "event.no_magnitude",
])

/** Failures are drawn in `--danger`. */
export function isFailure(key: string): boolean {
  return FAILURE_KEYS.has(key)
}

/** A message as text, or null when it has none. */
export function messageText(
  message: MessageView | null,
  t: Translate
): string | null {
  if (!message) {
    return null
  }
  const text = fill(t(message.key), message.args)
  return text === "" ? null : text
}

/**
 * Why a section's action is disabled, as text. While a job runs every
 * section but the running one says to wait; the running one shows its
 * spinner instead. Otherwise the engine's prerequisite, else `local`.
 */
export function disabledReason(
  section: Section,
  pending: string | null,
  prerequisite: MessageView | null,
  t: Translate,
  local: MessageView | null = null
): string | null {
  if (pending !== null) {
    return runningSection(pending) === section ? null : t(BUSY)
  }
  if (prerequisite && prerequisite.key !== BUSY) {
    return messageText(prerequisite, t)
  }
  return messageText(local, t)
}

// ------------------------------------------------------------------ picks

export type Polarity = "up" | "down" | "unknown"
export type Phase = "P" | "S"

export function polarityOf(text: string): Polarity {
  const lower = text.toLowerCase()
  return lower === "up" || lower === "down" ? lower : "unknown"
}

/** Click order ▲ → ▼ → ? → ▲, in the casing `set_polarity` expects. */
export function nextPolarity(current: string): "Up" | "Down" | "Unknown" {
  switch (polarityOf(current)) {
    case "up":
      return "Down"
    case "down":
      return "Unknown"
    case "unknown":
      return "Up"
  }
}

export function polarityGlyph(current: string): string {
  switch (polarityOf(current)) {
    case "up":
      return "▲"
    case "down":
      return "▼"
    case "unknown":
      return "?"
  }
}

/** Click order 0 → 1 → 2 → 3 → 4 → 0. */
export function nextWeight(current: number): number {
  const whole = Number.isFinite(current) ? Math.round(current) : 0
  return whole >= 4 || whole < 0 ? 0 : whole + 1
}

export interface PickRow {
  /** The pick's workspace id: the row key, and what pick commands take. */
  id: string
  nslc: string
  station: string
  code: string
  component: string
  phase: string
  time: number
  polarity: Polarity
  weight: number
  /** From the origin's arrival for this station and phase; null without one. */
  residual: number | null
  source: string
  method: string
  probability: number | null
}

/** "Manual" from the engine, "manual" from older senders. */
export function isManual(pick: { source: string }): boolean {
  return pick.source.toLowerCase() === "manual"
}

export function isPhase(phase: string): phase is Phase {
  return phase === "P" || phase === "S"
}

/**
 * The pick table: stations in the order of their first pick, P before S
 * within a station, each with its residual from the origin.
 */
export function pickRows(
  event: Pick<EventView, "picks" | "origin">
): PickRow[] {
  const residuals = new Map<string, number | null>()
  for (const arrival of event.origin?.arrivals ?? []) {
    if (arrival.phase) {
      residuals.set(
        `${stationKey(arrival.nslc)}\t${arrival.phase}`,
        arrival.residual
      )
    }
  }
  const first = new Map<string, number>()
  for (const pick of event.picks) {
    const station = stationKey(pick.nslc)
    const time = Number.isFinite(pick.time) ? pick.time : Infinity
    first.set(station, Math.min(first.get(station) ?? Infinity, time))
  }
  const rows = event.picks.map((pick, index) => {
    const station = stationKey(pick.nslc)
    return {
      index,
      row: {
        id: pick.id,
        nslc: pick.nslc,
        station,
        code: stationCode(pick.nslc),
        component: componentLetter(pick.nslc),
        phase: pick.phase,
        time: pick.time,
        polarity: polarityOf(pick.polarity),
        weight: pick.weight,
        residual: residuals.get(`${station}\t${pick.phase}`) ?? null,
        source: pick.source,
        method: pick.method,
        probability: pick.probability,
      },
    }
  })
  const phaseRank = (phase: string) =>
    phase === "P" ? 0 : phase === "S" ? 1 : 2
  rows.sort((a, b) => {
    const byStation = compare(
      first.get(a.row.station) ?? Infinity,
      first.get(b.row.station) ?? Infinity
    )
    if (byStation !== 0) {
      return byStation
    }
    if (a.row.station !== b.row.station) {
      return a.row.station < b.row.station ? -1 : 1
    }
    return phaseRank(a.row.phase) - phaseRank(b.row.phase) || a.index - b.index
  })
  return rows.map((item) => item.row)
}

/**
 * The wave row that shows a pick: its own channel, else the first row of the
 * same station, else null (the station has no row).
 */
export function rowForPick(rows: string[], nslc: string): string | null {
  if (rows.includes(nslc)) {
    return nslc
  }
  const station = stationKey(nslc)
  return rows.find((row) => stationKey(row) === station) ?? null
}

export interface ArrivalRow {
  key: string
  code: string
  component: string
  phase: string
  /** The pick time of this station and phase; null when there is none. */
  time: number | null
  distance_km: number | null
  azimuth: number | null
  residual: number | null
  weight: number | null
  used: boolean
}

/** The origin's arrivals by distance, with the pick time to show in the display zone. */
export function arrivalRows(
  event: Pick<EventView, "picks" | "origin">
): ArrivalRow[] {
  const times = new Map<string, number>()
  for (const pick of event.picks) {
    times.set(`${stationKey(pick.nslc)}\t${pick.phase}`, pick.time)
  }
  const rows = (event.origin?.arrivals ?? []).map((arrival, index) => ({
    index,
    row: {
      key: `${arrival.nslc}\t${arrival.phase ?? ""}\t${index}`,
      code: stationCode(arrival.nslc),
      component: componentLetter(arrival.nslc),
      phase: arrival.phase ?? DASH,
      time: arrival.phase
        ? (times.get(`${stationKey(arrival.nslc)}\t${arrival.phase}`) ?? null)
        : null,
      distance_km: arrival.distance_km,
      azimuth: arrival.azimuth,
      residual: arrival.residual,
      weight: arrival.weight,
      used: arrival.used,
    },
  }))
  const distance = (value: number | null) =>
    value !== null && Number.isFinite(value) ? value : Infinity
  rows.sort(
    (a, b) =>
      compare(distance(a.row.distance_km), distance(b.row.distance_km)) ||
      a.index - b.index
  )
  return rows.map((item) => item.row)
}

/** -1, 0 or 1; works with infinities, unlike subtraction. */
function compare(a: number, b: number): number {
  return a < b ? -1 : a > b ? 1 : 0
}

// --------------------------------------------------------------- commands

/**
 * `auto_pick` over the wave rows and window on screen. A live window is
 * resolved with the engine's `now`. Returns a reason instead when it cannot
 * be built.
 */
export function autoPickCommand(
  view: { rows: { nslc: string }[]; window: TimeWindow },
  method: string,
  now: number
): { cmd: EventCommand } | { reason: MessageView } {
  const channels = view.rows.flatMap((row) => {
    const nslc = toNslc(row.nslc)
    return nslc ? [nslc] : []
  })
  if (channels.length === 0) {
    return { reason: { key: "event.autopick_no_rows", args: {} } }
  }
  if (view.window.kind === "live" && !Number.isFinite(now)) {
    return { reason: { key: "event.autopick_no_clock", args: {} } }
  }
  const { t0, t1 } = windowEdges(view.window, now)
  return { cmd: { type: "auto_pick", method, channels, t0, t1 } }
}
