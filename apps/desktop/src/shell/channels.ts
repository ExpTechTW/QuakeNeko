import type { SourceStatusView, Station } from "@/engine/client.ts"
import { nslcKey, type WaveRow } from "@/state/workspace.ts"

export interface Component {
  /** The last letter of the channel code: Z, N, E, 1, 2… */
  code: string
  nslc: string
}

/** One sensor of a station: location plus band and instrument code. */
export interface Instrument {
  loc: string
  band: string
  /** `00 BH`, or `HH` for an empty location. */
  label: string
  components: Component[]
}

const COMPONENT_ORDER = ["Z", "N", "E", "1", "2", "3"]

function componentRank(code: string): number {
  const index = COMPONENT_ORDER.indexOf(code)
  return index < 0 ? COMPONENT_ORDER.length : index
}

export function stationId(station: Station): string {
  return `${station.id.net}.${station.id.sta}`
}

/** Instruments in the order the station lists them; components Z N E 1 2 first. */
export function instrumentsOf(station: Station): Instrument[] {
  const found = new Map<string, Instrument>()
  for (const channel of station.channels) {
    const band = channel.cha.slice(0, 2)
    const key = `${channel.loc}.${band}`
    let instrument = found.get(key)
    if (!instrument) {
      instrument = {
        loc: channel.loc,
        band,
        label: channel.loc ? `${channel.loc} ${band}` : band,
        components: [],
      }
      found.set(key, instrument)
    }
    const nslc = nslcKey({
      net: station.id.net,
      sta: station.id.sta,
      loc: channel.loc,
      cha: channel.cha,
    })
    if (!instrument.components.some((item) => item.nslc === nslc)) {
      instrument.components.push({ code: channel.cha.slice(2) || "?", nslc })
    }
  }
  const list = [...found.values()]
  for (const instrument of list) {
    instrument.components.sort(
      (a, b) => componentRank(a.code) - componentRank(b.code)
    )
  }
  return list
}

/** The vertical channel of the first instrument that has one. */
export function verticalsOf(station: Station): string[] {
  for (const instrument of instrumentsOf(station)) {
    const vertical = instrument.components.find((item) => item.code === "Z")
    if (vertical) {
      return [vertical.nslc]
    }
  }
  return []
}

/** Every component of the first instrument. */
export function threeComponentsOf(station: Station): string[] {
  return instrumentsOf(station)[0]?.components.map((item) => item.nslc) ?? []
}

/** Every channel of the station. */
export function channelsOf(station: Station): string[] {
  return instrumentsOf(station).flatMap((instrument) =>
    instrument.components.map((item) => item.nslc)
  )
}

/** Every unique channel across all stations, ordered per station (Z, N, E). */
export function allChannelsOf(stations: readonly Station[]): string[] {
  const seen = new Set<string>()
  const out: string[] = []
  for (const station of stations) {
    for (const nslc of channelsOf(station)) {
      if (!seen.has(nslc)) {
        seen.add(nslc)
        out.push(nslc)
      }
    }
  }
  return out
}

/** One vertical (`Z`) channel per station (falling back to first channel). */
export function allVerticalsOf(stations: readonly Station[]): string[] {
  const seen = new Set<string>()
  const out: string[] = []
  for (const station of stations) {
    const verts = verticalsOf(station)
    const chosen = verts.length > 0 ? verts : channelsOf(station).slice(0, 1)
    for (const nslc of chosen) {
      if (!seen.has(nslc)) {
        seen.add(nslc)
        out.push(nslc)
      }
    }
  }
  return out
}

/** True when every available station channel is currently displayed in `rows`. */
export function allChannelsShown(
  rows: readonly WaveRow[],
  stations: readonly Station[]
): boolean {
  const all = allChannelsOf(stations)
  if (all.length === 0) {
    return false
  }
  const shown = new Set(rows.map((row) => row.nslc))
  return all.every((nslc) => shown.has(nslc))
}

/** Stations grouped by network, networks in first-seen order. */
export function networksOf(
  stations: Station[]
): { net: string; stations: Station[] }[] {
  const groups = new Map<string, Station[]>()
  for (const station of stations) {
    const list = groups.get(station.id.net) ?? []
    list.push(station)
    groups.set(station.id.net, list)
  }
  return [...groups.entries()].map(([net, list]) => ({ net, stations: list }))
}

export interface SourceStationGroup {
  id: string
  name: string
  phase?: SourceStatusView["phase"]
  stations: Station[]
}

/**
 * Groups stations by live data source (top-level classification). Each source
 * keeps only the channels it actually streams, preserving station metadata
 * (coordinates, site name) merged from `stations`. Returns an empty array when
 * no source carries stream assignments (e.g. offline File / History mode).
 */
export function sourcesOf(
  stations: Station[],
  sources: readonly SourceStatusView[]
): SourceStationGroup[] {
  const withStreams = sources.filter((src) => (src.streams?.length ?? 0) > 0)
  if (withStreams.length === 0 || stations.length === 0) {
    return []
  }
  const claimed = new Set<string>()
  const groups: SourceStationGroup[] = []
  for (const source of sources) {
    const allowed = new Set(source.streams ?? [])
    if (allowed.size === 0) {
      continue
    }
    const list: Station[] = []
    for (const station of stations) {
      const matched = station.channels.filter((ch) =>
        allowed.has(
          nslcKey({
            net: station.id.net,
            sta: station.id.sta,
            loc: ch.loc,
            cha: ch.cha,
          })
        )
      )
      if (matched.length > 0) {
        for (const ch of matched) {
          claimed.add(
            nslcKey({
              net: station.id.net,
              sta: station.id.sta,
              loc: ch.loc,
              cha: ch.cha,
            })
          )
        }
        list.push({ ...station, channels: matched })
      }
    }
    if (list.length > 0) {
      groups.push({
        id: source.id,
        name: source.name,
        phase: source.phase,
        stations: list,
      })
    }
  }
  if (groups.length === 0) {
    return []
  }
  // Keep any stations/channels not yet claimed by a source status snapshot so
  // nothing ever disappears from the channel tree.
  const leftover: Station[] = []
  for (const station of stations) {
    const rest = station.channels.filter(
      (ch) =>
        !claimed.has(
          nslcKey({
            net: station.id.net,
            sta: station.id.sta,
            loc: ch.loc,
            cha: ch.cha,
          })
        )
    )
    if (rest.length > 0) {
      leftover.push({ ...station, channels: rest })
    }
  }
  if (leftover.length > 0 && groups[0]) {
    const first = groups[0]
    const byKey = new Map(first.stations.map((s) => [stationId(s), s]))
    for (const extra of leftover) {
      const existing = byKey.get(stationId(extra))
      if (existing) {
        existing.channels = [...existing.channels, ...extra.channels]
      } else {
        first.stations.push(extra)
      }
    }
  }
  return groups
}

/** Matches `NET.STA`, the station name, or a channel code. */
export function filterStations(stations: Station[], query: string): Station[] {
  const needle = query.trim().toLowerCase()
  if (!needle) {
    return stations
  }
  return stations.filter((station) => {
    const id = stationId(station).toLowerCase()
    if (id.includes(needle) || station.name.toLowerCase().includes(needle)) {
      return true
    }
    return station.channels.some(
      (channel) =>
        channel.cha.toLowerCase().includes(needle) ||
        `${channel.loc} ${channel.cha}`.toLowerCase().includes(needle)
    )
  })
}
