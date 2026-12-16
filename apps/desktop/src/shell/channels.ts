import type { SourceStatusView, Station } from "@/engine/client.ts"
import { nslcKey, stationId } from "@/engine/nslc.ts"
import type { WaveRow } from "@/state/workspace.ts"
import { distanceKm, type LatLon } from "@/wave/rows.ts"

// `stationId` lives in `engine/nslc.ts`; re-exported for existing importers.
export { stationId }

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

/**
 * The channels a click on a station toggles: its vertical channel, else the
 * first channel it has, so every station with channels does something.
 */
export function stationClickChannels(station: Station): string[] {
  const verticals = verticalsOf(station)
  if (verticals.length > 0) {
    return verticals
  }
  const first = instrumentsOf(station)[0]?.components[0]?.nslc
  return first ? [first] : []
}

/** Prefer broadband / short-period seismic channels when subscribing a whole station. */
export function preferredChannelsForStation(
  channels: readonly string[]
): string[] {
  const seismic = channels.filter((nslc) => {
    const cha = (nslc.split(".")[3] ?? "").toUpperCase()
    return (
      cha.length === 3 &&
      (cha[0] === "B" || cha[0] === "H" || cha[0] === "E" || cha[0] === "S") &&
      (cha[1] === "H" || cha[1] === "L" || cha[1] === "N")
    )
  })
  return seismic.length > 0 ? seismic : [...channels]
}

/** Every channel key ending in `Z` (any case), else the first channel. */
export function verticalChannelsOf(channels: readonly string[]): string[] {
  const zs = channels.filter((n) => n.toUpperCase().endsWith("Z"))
  return zs.length > 0 ? zs : channels.slice(0, 1)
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

/** Primary three components (first instrument) per station. */
export function allPrimaryThreeOf(stations: readonly Station[]): string[] {
  const seen = new Set<string>()
  const out: string[] = []
  for (const station of stations) {
    for (const nslc of threeComponentsOf(station)) {
      if (!seen.has(nslc)) {
        seen.add(nslc)
        out.push(nslc)
      }
    }
  }
  return out
}

/** All horizontal (`N`, `E`, `1`, `2`, ...) components across stations. */
export function allHorizontalsOf(stations: readonly Station[]): string[] {
  const seen = new Set<string>()
  const out: string[] = []
  for (const station of stations) {
    for (const instrument of instrumentsOf(station)) {
      for (const item of instrument.components) {
        if (item.code.toUpperCase() === "Z") {
          continue
        }
        if (!seen.has(item.nslc)) {
          seen.add(item.nslc)
          out.push(item.nslc)
        }
      }
    }
  }
  return out
}

/** Velocity channels (2nd channel code `H`, e.g. `BH?`, `HH?`, `SH?`, `EH?`). */
export function allVelocityOf(stations: readonly Station[]): string[] {
  const seen = new Set<string>()
  const out: string[] = []
  for (const station of stations) {
    for (const instrument of instrumentsOf(station)) {
      if (instrument.band[1]?.toUpperCase() !== "H") {
        continue
      }
      for (const item of instrument.components) {
        if (!seen.has(item.nslc)) {
          seen.add(item.nslc)
          out.push(item.nslc)
        }
      }
    }
  }
  return out
}

/** Accelerometer / strong-motion channels (2nd channel code `N` or `L`, e.g. `EN?`, `HN?`, `HL?`). */
export function allAccelOf(stations: readonly Station[]): string[] {
  const seen = new Set<string>()
  const out: string[] = []
  for (const station of stations) {
    for (const instrument of instrumentsOf(station)) {
      const kind = instrument.band[1]?.toUpperCase()
      if (kind !== "N" && kind !== "L") {
        continue
      }
      for (const item of instrument.components) {
        if (!seen.has(item.nslc)) {
          seen.add(item.nslc)
          out.push(item.nslc)
        }
      }
    }
  }
  return out
}

export type ChannelComponentFilter = "all" | "z" | "horizontal"
export type ChannelSensorFilter = "all" | "velocity" | "accel"
export type ChannelBandFilter = "all" | "broadband" | "high" | "short"

export interface ChannelFilterSpec {
  component: ChannelComponentFilter
  sensor: ChannelSensorFilter
  band: ChannelBandFilter
  primaryOnly: boolean
}

export const DEFAULT_CHANNEL_FILTER: ChannelFilterSpec = {
  component: "all",
  sensor: "all",
  band: "all",
  primaryOnly: false,
}

function bandCategoryOf(
  band: string
): Exclude<ChannelBandFilter, "all"> | null {
  const b = band[0]?.toUpperCase()
  if (b === "B") {
    return "broadband"
  }
  if (b === "H") {
    return "high"
  }
  if (b === "S" || b === "E") {
    return "short"
  }
  return null
}

function sensorCategoryOf(
  band: string
): Exclude<ChannelSensorFilter, "all"> | null {
  const s = band[1]?.toUpperCase()
  if (s === "H") {
    return "velocity"
  }
  if (s === "N" || s === "L") {
    return "accel"
  }
  return null
}

/**
 * Selects channels matching a composable combination of component (Z / horizontal),
 * sensor type (velocity / accelerometer), frequency band (B / H / S-E), and
 * optional single-instrument-per-station mode.
 */
export function selectChannels(
  stations: readonly Station[],
  spec: ChannelFilterSpec
): string[] {
  const seen = new Set<string>()
  const out: string[] = []
  for (const station of stations) {
    const instruments = instrumentsOf(station)
    let pickedForStation = false
    for (const instrument of instruments) {
      if (spec.primaryOnly && pickedForStation) {
        break
      }
      if (
        spec.sensor !== "all" &&
        sensorCategoryOf(instrument.band) !== spec.sensor
      ) {
        continue
      }
      if (
        spec.band !== "all" &&
        bandCategoryOf(instrument.band) !== spec.band
      ) {
        continue
      }
      let addedFromInstrument = false
      for (const item of instrument.components) {
        const isZ = item.code.toUpperCase() === "Z"
        if (spec.component === "z" && !isZ) {
          continue
        }
        if (spec.component === "horizontal" && isZ) {
          continue
        }
        if (!seen.has(item.nslc)) {
          seen.add(item.nslc)
          out.push(item.nslc)
          addedFromInstrument = true
        }
      }
      if (addedFromInstrument) {
        pickedForStation = true
      }
    }
  }
  return out
}

/** Distinct sensor categories actually present across `stations`. */
export function availableSensorsOf(
  stations: readonly Station[]
): Exclude<ChannelSensorFilter, "all">[] {
  const found = new Set<Exclude<ChannelSensorFilter, "all">>()
  for (const station of stations) {
    for (const instrument of instrumentsOf(station)) {
      const cat = sensorCategoryOf(instrument.band)
      if (cat) {
        found.add(cat)
      }
    }
  }
  return (["velocity", "accel"] as const).filter((cat) => found.has(cat))
}

/** Distinct band categories actually present across `stations`. */
export function availableBandsOf(
  stations: readonly Station[]
): Exclude<ChannelBandFilter, "all">[] {
  const found = new Set<Exclude<ChannelBandFilter, "all">>()
  for (const station of stations) {
    for (const instrument of instrumentsOf(station)) {
      const cat = bandCategoryOf(instrument.band)
      if (cat) {
        found.add(cat)
      }
    }
  }
  return (["broadband", "high", "short"] as const).filter((cat) =>
    found.has(cat)
  )
}

/** Stations that currently have at least one channel displayed in `rows`. */
export function shownStationsOf(
  rows: readonly WaveRow[],
  stations: readonly Station[]
): Station[] {
  if (rows.length === 0) {
    return []
  }
  const shown = new Set(rows.map((row) => row.nslc))
  return stations.filter((station) =>
    channelsOf(station).some((nslc) => shown.has(nslc))
  )
}

/** True when `rows` displays the exact same channel set as `target`. */
export function sameChannelSet(
  rows: readonly WaveRow[],
  target: readonly string[]
): boolean {
  if (rows.length !== target.length) {
    return false
  }
  const shown = new Set(rows.map((row) => row.nslc))
  return target.every((nslc) => shown.has(nslc))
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

/** A station and its epicentral distance, km; null without coordinates. */
export interface StationDistance {
  station: Station
  km: number | null
}

/**
 * `stations` nearest the epicentre first (the review desk's 測站 once an
 * event has an origin). Stations without coordinates come last, in the
 * order given; equal distances go by `NET.STA`.
 */
export function stationsByDistance(
  stations: readonly Station[],
  epicentre: LatLon
): StationDistance[] {
  const measured = stations.map((station, index) => {
    const { lat, lon } = station
    const km =
      typeof lat === "number" &&
      typeof lon === "number" &&
      Number.isFinite(lat) &&
      Number.isFinite(lon)
        ? distanceKm(epicentre, { lat, lon })
        : null
    return { station, km, index }
  })
  measured.sort((a, b) => {
    if (a.km === null || b.km === null) {
      return a.km === null && b.km === null
        ? a.index - b.index
        : a.km === null
          ? 1
          : -1
    }
    return (
      a.km - b.km ||
      stationId(a.station).localeCompare(stationId(b.station)) ||
      a.index - b.index
    )
  })
  return measured.map(({ station, km }) => ({ station, km }))
}

/** `9 km`, `128 km`: an epicentral distance, whole kilometres. */
export function distanceText(km: number): string {
  return `${Math.round(km)} km`
}
