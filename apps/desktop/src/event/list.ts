import type { EventView, WorkspaceEvent } from "@/engine/client.ts"
import { componentLetter, fixed, stationCode } from "./format.ts"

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
  /** `M4.6` (ML when measured), or an em dash. */
  magnitude: string
  /** `ML 4.62` for the tooltip, or null. */
  magnitudeTitle: string | null
  /** `14 km`, or an em dash. */
  depth: string
  /** HYPO71 quality A–D, or an em dash. */
  quality: string
  picks: number
  stations: number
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
      return {
        id: item.id,
        label: `#${item.number}`,
        number: item.number,
        time: item.time,
        magnitude: value === null ? DASH : `M${value.toFixed(1)}`,
        magnitudeTitle:
          value === null || magnitude === null
            ? null
            : `${magnitude.type} ${value.toFixed(2)}`,
        depth:
          item.depth_km !== null && Number.isFinite(item.depth_km)
            ? `${fixed(item.depth_km, 0)} km`
            : DASH,
        quality: item.quality && item.quality !== "" ? item.quality : DASH,
        picks: item.n_picks,
        stations: item.n_stations,
        chips: eventChips(item),
        current: item.id === view.current_id,
        dirty: item.dirty,
      }
    })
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
