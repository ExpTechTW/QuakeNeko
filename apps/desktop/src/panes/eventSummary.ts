import type {
  AutoEventItem,
  CatalogView,
  DepthSource,
  EventView,
  MessageView,
  MonitorView,
} from "@/engine/client.ts"
import { preferredMagnitude } from "@/event/format.ts"
import { magnitudeWarnings, stationCount } from "@/event/panel.ts"
import { latLonText, magnitudeBadge, statusChip } from "@/monitor/format.ts"

/**
 * The live window's 事件 column (docs/DESIGN.md, "事件 column"): the groups of
 * its segmented filter, their counts and failures, and the summary of the event
 * the column has open. Every value comes from the engine's notices.
 */

/** 自動 (the monitor's events), 目錄 (the catalogue) and 已存 (the event folder). */
export type EventGroup = "auto" | "catalog" | "saved"

export const EVENT_GROUPS: readonly EventGroup[] = ["auto", "catalog", "saved"]

/** How many rows each group lists; a list not received yet counts 0. */
export function groupCounts(lists: {
  autoEvents: readonly unknown[]
  catalog: { items: readonly unknown[] } | null
  saved: { items: readonly unknown[] } | null
}): Record<EventGroup, number> {
  return {
    auto: lists.autoEvents.length,
    catalog: lists.catalog?.items.length ?? 0,
    saved: lists.saved?.items.length ?? 0,
  }
}

/** A group's failure: the engine's message, else its raw text. */
export interface GroupError {
  message: MessageView | null
  text: string | null
}

/** The monitor's error text in its error state (it may be empty), else null. */
export function monitorFailure(
  monitor: Pick<MonitorView, "state" | "error"> | null
): string | null {
  return monitor?.state === "error" ? (monitor.error?.trim() ?? "") : null
}

/**
 * The groups that failed: the catalogue fetch (its message; 重試 refreshes
 * it) and the auto monitor (`monitorFailure`). The saved list has no failure
 * of its own.
 */
export function groupErrors(
  catalog: Pick<CatalogView, "message"> | null,
  failure: string | null
): Partial<Record<EventGroup, GroupError>> {
  const out: Partial<Record<EventGroup, GroupError>> = {}
  if (failure !== null) {
    out.auto = { message: null, text: failure || null }
  }
  if (catalog?.message) {
    out.catalog = { message: catalog.message, text: null }
  }
  return out
}

/**
 * True when the live window has an event open: one opened from a group
 * (automatic, catalogue or saved), or one with an origin or picks.
 */
export function hasOpenedEvent(
  view: Pick<
    EventView,
    "origin" | "picks" | "auto_id" | "reference" | "path"
  > | null
): boolean {
  return (
    view !== null &&
    (view.origin !== null ||
      view.picks.length > 0 ||
      view.auto_id !== null ||
      view.reference !== null ||
      view.path !== null)
  )
}

/** Where the open event came from, in `reviewRefOf`'s order. */
type SummarySource = EventGroup

/** What the summary card shows of the open event. */
interface EventSummary {
  source: SummarySource | null
  /** `ML 3.4` (`Mw ≥6.6` for a lower bound), or an em dash. */
  magnitude: string
  /** The magnitude is a lower bound: the method saturates. */
  magnitudeLowerBound: boolean
  /** Why the magnitude may be inaccurate (the engine's); empty when none. */
  magnitudeWarnings: MessageView[]
  /**
   * The status chip: `更新中 r3`, `定案` or `撤銷` for an automatic event,
   * `目錄` or `已存` for the others; null when unknown.
   */
  status: MessageView | null
  /** The automatic event's status, for the chip's look. */
  autoStatus: AutoEventItem["status"] | null
  time: number | null
  /** The place name, else the epicentre as lat/lon, else an em dash. */
  place: string
  depthKm: number | null
  /** The origin's depth was held fixed: drawn `33 km（固定）`. */
  depthFixed: boolean
  /** What decided the depth (`48.6 km（區域歷史深度）` and the like). */
  depthSource: DepthSource
  quality: string | null
  picks: number | null
  stations: number | null
}

function finite(value: number | null | undefined): value is number {
  return typeof value === "number" && Number.isFinite(value)
}

function sourceOf(
  view: Pick<EventView, "path" | "auto_id" | "reference">
): SummarySource | null {
  if (view.path) {
    return "saved"
  }
  if (view.auto_id) {
    return "auto"
  }
  if (view.reference) {
    return "catalog"
  }
  return null
}

/**
 * The summary of `view`. An automatic event reads the monitor's own row
 * (`items`), so the card says what its row says; any other event, or an
 * automatic one whose row is not listed, reads the event view: its origin,
 * else its catalogue reference.
 */
export function eventSummary(
  view: Pick<
    EventView,
    "path" | "auto_id" | "reference" | "origin" | "magnitudes" | "picks"
  >,
  items: readonly AutoEventItem[]
): EventSummary {
  const source = sourceOf(view)
  const item =
    source === "auto"
      ? (items.find((entry) => entry.id === view.auto_id) ?? null)
      : null
  if (item) {
    return {
      source,
      magnitude: magnitudeBadge(item),
      magnitudeLowerBound: item.magnitude?.lower_bound === true,
      magnitudeWarnings: magnitudeWarnings(item.magnitude),
      status: statusChip(item),
      autoStatus: item.status,
      time: finite(item.origin.time) ? item.origin.time : null,
      place: item.place?.trim()
        ? item.place.trim()
        : latLonText(item.origin.lat, item.origin.lon),
      depthKm: finite(item.origin.depth_km) ? item.origin.depth_km : null,
      depthFixed: finite(item.origin.depth_km) && item.origin.depth_fixed,
      depthSource: item.origin.depth_source,
      quality: item.origin.quality?.trim() ? item.origin.quality.trim() : null,
      picks: item.picks,
      stations: item.stations,
    }
  }

  const origin = view.origin
  const reference = view.reference
  const preferred = preferredMagnitude(view.magnitudes)
  const magnitude = preferred
    ? magnitudeBadge({
        magnitude: {
          value: preferred.value,
          type: preferred.mag_type,
          lower_bound: preferred.lower_bound === true,
        },
      })
    : reference && finite(reference.magnitude)
      ? magnitudeBadge({
          magnitude: {
            value: reference.magnitude,
            type: reference.mag_type ?? "M",
          },
        })
      : magnitudeBadge({ magnitude: null })
  const time = finite(origin?.time)
    ? origin.time
    : reference && finite(reference.time)
      ? reference.time
      : null
  const referencePlace = reference?.place.trim() ?? ""
  const place = referencePlace
    ? referencePlace
    : origin && finite(origin.lat) && finite(origin.lon)
      ? latLonText(origin.lat, origin.lon)
      : reference
        ? latLonText(reference.lat, reference.lon)
        : latLonText(null, null)
  const depthKm = finite(origin?.depth_km)
    ? origin.depth_km
    : reference && finite(reference.depth_km)
      ? reference.depth_km
      : null
  const counted = origin !== null || view.picks.length > 0
  const status: MessageView | null =
    source === "saved"
      ? { key: "live.events.group_saved", args: {} }
      : source === "catalog"
        ? { key: "events.catalog", args: {} }
        : null
  return {
    source,
    magnitude,
    magnitudeLowerBound: preferred?.lower_bound === true,
    // The catalogue's magnitude carries no warning: only the engine's can.
    magnitudeWarnings: magnitudeWarnings(preferred),
    status,
    autoStatus: null,
    time,
    place,
    depthKm,
    // Only the origin's own depth can be held; a catalogue one is as given.
    depthFixed: finite(origin?.depth_km) && origin.depth_fixed,
    // A catalogue depth is as the catalogue gives it.
    depthSource: finite(origin?.depth_km) ? origin.depth_source : "free",
    quality: origin?.quality.trim() ? origin.quality.trim() : null,
    picks: counted ? view.picks.length : null,
    stations: counted ? stationCount(view.picks) : null,
  }
}
