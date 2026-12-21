import type {
  DepthSource,
  EventView,
  MessageView,
  WorkspaceEvent,
} from "@/engine/client.ts"
import { LOWER_BOUND, magnitudeLabel } from "@/monitor/format.ts"
import { componentLetter, depthKm, markDepth, stationCode } from "./format.ts"
import { magnitudeWarnings } from "./panel.ts"

/**
 * Pure models of the event panel's 0 事件清單 (docs/DESIGN.md, "Workspace",
 * Display): one row per workspace event, and the unassociated picks table.
 */

/** A row's chips, in the order they are drawn. */
export type EventChip = "unlocated" | "stale" | "dirty" | "catalog" | "auto"

export interface EventListRow {
  id: string
  /** `#3`. */
  label: string
  number: number
  /** Origin time, else first pick time; null for an empty event. */
  time: number | null
  lat: number | null
  lon: number | null
  /** `ML 4.6` (ML when measured; `Mw ≥6.6` for a lower bound), or an em dash. */
  magnitude: string
  /** `ML 4.62` (`Mw ≥6.58`) for the tooltip, or null. */
  magnitudeTitle: string | null
  /** The magnitude is a lower bound: the method saturates. */
  magnitudeLowerBound: boolean
  /** Why the magnitude may be inaccurate (the engine's); empty when none. */
  magnitudeWarnings: MessageView[]
  /** `14 km`, or an em dash ({@link depthKm}); see {@link rowDepth}. */
  depth: string
  /** The locator held the depth fixed: drawn `33 km（固定）`. */
  depthFixed: boolean
  /** What decided the depth: the mark after it ({@link rowDepth}). */
  depthSource: DepthSource
  /** HYPO71 quality A–D, or an em dash. */
  quality: string
  picks: number
  stations: number
  located: boolean
  unreliable: boolean
  chips: EventChip[]
  current: boolean
  dirty: boolean
}

const DASH = "—"

/** The chips of one event: 未定位, 過期, 未儲存 ●, 目錄, 自動. */
export function eventChips(item: WorkspaceEvent): EventChip[] {
  const chips: EventChip[] = []
  if (!item.located) {
    chips.push("unlocated")
  } else if (item.origin_stale) {
    chips.push("stale")
  }
  if (item.dirty) {
    chips.push("dirty")
  }
  if (item.reference !== null) {
    chips.push("catalog")
  }
  if (item.auto_id !== null) {
    chips.push("auto")
  }
  return chips
}

/**
 * Builds a focused 150 s waveform window around an earthquake's origin/first
 * pick time (`[t - 25, t + 125]`), optionally bounded by the loaded file or
 * historical time range so the zoomed view stays inside available data.
 */
export function eventFocusWindow(
  time: number | null,
  bounds: { t0: number; t1: number } | null = null
): { t0: number; t1: number } | null {
  if (time === null || !Number.isFinite(time)) {
    return null
  }
  const pre = 25
  const post = 125
  let t0 = time - pre
  let t1 = time + post
  if (
    bounds &&
    Number.isFinite(bounds.t0) &&
    Number.isFinite(bounds.t1) &&
    bounds.t1 > bounds.t0
  ) {
    const maxSpan = bounds.t1 - bounds.t0
    if (maxSpan <= pre + post) {
      return { t0: bounds.t0, t1: bounds.t1 }
    }
    if (t0 < bounds.t0) {
      t0 = bounds.t0
      t1 = Math.min(bounds.t1, t0 + pre + post)
    }
    if (t1 > bounds.t1) {
      t1 = bounds.t1
      t0 = Math.max(bounds.t0, t1 - (pre + post))
    }
  }
  return t1 > t0 ? { t0, t1 } : null
}

/** The event list, in the engine's `number` order; the current row marked. */
export function eventListRows(
  view: Pick<EventView, "events" | "current_id">
): EventListRow[] {
  return [...view.events]
    .sort((a, b) => a.number - b.number)
    .map((item) => {
      const magnitude = item.magnitude
      const value =
        magnitude !== null && Number.isFinite(magnitude.value)
          ? magnitude.value
          : null
      const lowerBound = value !== null && magnitude?.lower_bound === true
      return {
        id: item.id,
        label: `#${item.number}`,
        number: item.number,
        time: item.time,
        lat: item.lat !== null && Number.isFinite(item.lat) ? item.lat : null,
        lon: item.lon !== null && Number.isFinite(item.lon) ? item.lon : null,
        magnitude: magnitudeLabel(value, magnitude?.type, lowerBound),
        magnitudeTitle:
          value === null || magnitude === null
            ? null
            : `${magnitude.type} ${lowerBound ? LOWER_BOUND : ""}${value.toFixed(2)}`,
        magnitudeLowerBound: lowerBound,
        magnitudeWarnings: magnitudeWarnings(magnitude),
        depth: depthKm(item.depth_km, item.depth_fixed, 0),
        depthFixed: item.depth_fixed,
        depthSource: item.depth_source,
        quality: item.quality && item.quality !== "" ? item.quality : DASH,
        picks: item.n_picks,
        stations: item.n_stations,
        located: item.located,
        unreliable: item.unreliable ?? false,
        chips: eventChips(item),
        current: item.id === view.current_id,
        dirty: item.dirty,
      }
    })
}

/**
 * A row's magnitude tooltip: `Mw ≥6.58`, and for a lower bound a line saying
 * the method saturates; null without a magnitude.
 */
export function magnitudeRowTitle(
  row: Pick<EventListRow, "magnitudeTitle" | "magnitudeLowerBound">,
  t: (key: string) => string
): string | null {
  if (row.magnitudeTitle === null) {
    return null
  }
  return row.magnitudeLowerBound
    ? `${row.magnitudeTitle}\n${t("event.mag_lower_bound")}`
    : row.magnitudeTitle
}

/**
 * A row's depth as drawn: `14 km`; when held `33 km（固定）`,
 * `49 km（區域歷史深度）` and the like ({@link markDepth}); or a dash.
 */
export function rowDepth(
  row: Pick<EventListRow, "depth" | "depthFixed" | "depthSource">,
  t: (key: string) => string
): string {
  return markDepth(row.depth, row.depthFixed, row.depthSource, t)
}

/**
 * Only events with a valid origin that passed quality checks — excludes blank
 * placeholders, unassociated pick groups, and unreliable solutions from
 * multi-event summary strips and detection lists.
 */
export function locatedEventRows(
  view: Pick<EventView, "events" | "current_id">
): EventListRow[] {
  return eventListRows(view).filter((row) => row.located && !row.unreliable)
}

export interface UnassociatedRow {
  id: string
  nslc: string
  code: string
  component: string
  phase: string
  time: number
  method: string
  probability: number | null
}

/** Picks that belong to no event, earliest first. */
export function unassociatedRows(
  view: Pick<EventView, "other_picks">
): UnassociatedRow[] {
  return view.other_picks
    .filter((pick) => pick.event_id === null)
    .map((pick, index) => ({
      index,
      row: {
        id: pick.id,
        nslc: pick.nslc,
        code: stationCode(pick.nslc),
        component: componentLetter(pick.nslc),
        phase: pick.phase,
        time: pick.time,
        method: pick.method,
        probability: pick.probability,
      },
    }))
    .sort(
      (a, b) =>
        (Number.isFinite(a.row.time) ? a.row.time : Infinity) -
          (Number.isFinite(b.row.time) ? b.row.time : Infinity) ||
        a.index - b.index
    )
    .map((item) => item.row)
}

/** The event numbers `#n` that removing (or clearing) would lose edits of. */
export function dirtyNumbers(
  view: Pick<EventView, "events" | "current_id" | "dirty"> | null,
  ids: string[] | null
): number[] {
  if (!view) {
    return []
  }
  return [...view.events]
    .filter(
      (item) =>
        (ids === null || ids.includes(item.id)) &&
        (item.dirty || (item.id === view.current_id && view.dirty))
    )
    .sort((a, b) => a.number - b.number)
    .map((item) => item.number)
}
