import type { EventView, Station } from "@/engine/client.ts"
import { reviewWindow } from "@/state/review.ts"
import {
  activeRowKind,
  type WaveRow,
  type WorkspaceState,
} from "@/state/workspace.ts"
import { stationKey } from "./format.ts"

/**
 * What the wave pane shows when another event is loaded (a catalogue
 * earthquake or an opened file): the vertical channels of the event's
 * stations, nearest first, over the event's scope.
 */

/**
 * One channel per instrument (`NET.STA.LOC` plus band and instrument code):
 * its `Z` component, else its first channel. Instruments keep the order in
 * which they first appear.
 */
export function verticalChannels(channels: string[]): string[] {
  const order: string[] = []
  const chosen = new Map<string, string>()
  for (const nslc of channels) {
    const parts = nslc.split(".")
    if (parts.length !== 4 || !parts[1] || !parts[3]) {
      continue
    }
    const cha = parts[3]
    const instrument = `${parts[0]}.${parts[1]}.${parts[2]}.${cha.slice(0, -1)}`
    const current = chosen.get(instrument)
    if (current === undefined) {
      order.push(instrument)
      chosen.set(instrument, nslc)
    } else if (!current.endsWith("Z") && cha.endsWith("Z")) {
      chosen.set(instrument, nslc)
    }
  }
  return order.flatMap((instrument) => {
    const nslc = chosen.get(instrument)
    return nslc === undefined ? [] : [nslc]
  })
}

/** The catalogue hypocentre, else the located origin, else null. */
export function epicentreOf(
  event: Pick<EventView, "reference" | "origin">
): { lat: number; lon: number } | null {
  const reference = event.reference
  if (
    reference &&
    Number.isFinite(reference.lat) &&
    Number.isFinite(reference.lon)
  ) {
    return { lat: reference.lat, lon: reference.lon }
  }
  const origin = event.origin
  if (
    origin &&
    origin.lat !== null &&
    origin.lon !== null &&
    Number.isFinite(origin.lat) &&
    Number.isFinite(origin.lon)
  ) {
    return { lat: origin.lat, lon: origin.lon }
  }
  return null
}

/** Great-circle distance in km (haversine, mean Earth radius). */
export function distanceKm(
  lat1: number,
  lon1: number,
  lat2: number,
  lon2: number
): number {
  const rad = Math.PI / 180
  const dLat = (lat2 - lat1) * rad
  const dLon = (lon2 - lon1) * rad
  const a =
    Math.sin(dLat / 2) ** 2 +
    Math.cos(lat1 * rad) * Math.cos(lat2 * rad) * Math.sin(dLon / 2) ** 2
  return 2 * 6371 * Math.asin(Math.min(1, Math.sqrt(a)))
}

/**
 * Channels sorted by their station's distance from `epicentre`. Without an
 * epicentre, by the station's first pick time. Stations with neither go last
 * in their given order.
 */
export function sortChannels(
  channels: string[],
  stations: Station[],
  epicentre: { lat: number; lon: number } | null,
  picks: { nslc: string; time: number }[] = []
): string[] {
  const rank = new Map<string, number>()
  if (epicentre) {
    for (const station of stations) {
      if (
        station.lat !== undefined &&
        station.lon !== undefined &&
        Number.isFinite(station.lat) &&
        Number.isFinite(station.lon)
      ) {
        rank.set(
          `${station.id.net}.${station.id.sta}`,
          distanceKm(epicentre.lat, epicentre.lon, station.lat, station.lon)
        )
      }
    }
  } else {
    for (const pick of picks) {
      if (Number.isFinite(pick.time)) {
        const key = stationKey(pick.nslc)
        rank.set(key, Math.min(rank.get(key) ?? Infinity, pick.time))
      }
    }
  }
  return channels
    .map((nslc, index) => ({
      nslc,
      index,
      rank: rank.get(stationKey(nslc)) ?? Infinity,
    }))
    .sort((a, b) =>
      a.rank < b.rank ? -1 : a.rank > b.rank ? 1 : a.index - b.index
    )
    .map((item) => item.nslc)
}

/** The wave rows for a loaded event, nearest first; empty without scope channels. */
export function eventRows(
  event: Pick<EventView, "scope" | "reference" | "origin" | "picks">,
  stations: Station[]
): string[] {
  const channels = event.scope?.channels ?? []
  return sortChannels(
    verticalChannels(channels),
    stations,
    epicentreOf(event),
    event.picks
  )
}

/**
 * The window an opened event fixes the wave pane on: its scope, else the
 * review window around the catalogue time (`reviewWindow`, 30 s before to
 * 150 s after), else null (nothing to show yet).
 */
export function loadWindow(
  event: Pick<EventView, "scope" | "reference">
): { t0: number; t1: number } | null {
  const scope = event.scope
  if (scope && scope.t1 > scope.t0) {
    return { t0: scope.t0, t1: scope.t1 }
  }
  const reference = event.reference
  if (reference && Number.isFinite(reference.time)) {
    return reviewWindow(reference.time)
  }
  return null
}

/**
 * Replaces the wave rows with `nslcs` (deduplicated, in order). Every row
 * shares the workspace's active view kind so the wave pane never mixes
 * waveforms and spectrograms; selection and anchor drop what is gone.
 * Returns `state` when nothing changes.
 */
export function replaceRows(
  state: WorkspaceState,
  nslcs: string[]
): WorkspaceState {
  const kind = activeRowKind(state.rows)
  const seen = new Set<string>()
  const rows: WaveRow[] = []
  for (const nslc of nslcs) {
    if (!seen.has(nslc)) {
      seen.add(nslc)
      rows.push({ nslc, kind })
    }
  }
  const same =
    rows.length === state.rows.length &&
    rows.every(
      (row, index) =>
        row.nslc === state.rows[index]?.nslc &&
        row.kind === state.rows[index]?.kind
    )
  if (same) {
    return state
  }
  const selection = rows
    .filter((row) => state.selection.includes(row.nslc))
    .map((row) => row.nslc)
  return {
    ...state,
    rows,
    selection,
    anchor:
      state.anchor !== null && seen.has(state.anchor) ? state.anchor : null,
  }
}
