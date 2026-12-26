import { isQcFault, type Station } from "@/engine/client.ts"
import { liveChannelKey, toNslc } from "@/engine/nslc.ts"
import type { StatusLevel } from "@/lib/status.ts"
import {
  CHANNEL_STATUS_ORDER,
  channelStatusLevel,
  evaluateChannelStatus,
  type ChannelHealthStatus,
} from "@/wave/rows.ts"
import { instrumentsOf, stationId } from "./channels.ts"

/**
 * Station health on the monitor wall's 測站 tab and on the map
 * (docs/DESIGN.md, "Left panel" and "Status and channel health"): the wave
 * rows' ten channel states (`evaluateChannelStatus`), folded to the three
 * status levels plus neutral as the wave labels fold them
 * (`channelStatusLevel`), and drawn with the same tokens
 * (`STATUS_LEVEL_STYLE`): `ready` is ok (✓ `--ok`), `anomaly` danger (✕
 * `--danger`), `no_data` neutral (– `--muted-foreground`), every other state
 * warn (⚠ `--warn`), `teleseismic` (a healthy instrument recording a distant
 * earthquake) among them. One state folds otherwise: a station whose best
 * instrument is a vertical alone (`vertical_only`) is ok, a healthy station,
 * where neutral here means no data.
 */
export type HealthLevel = StatusLevel

/** The levels in the order the summary lists them. */
export const HEALTH_LEVELS: readonly HealthLevel[] = [
  "ok",
  "warn",
  "danger",
  "none",
]

export function healthLevel(status: ChannelHealthStatus): HealthLevel {
  return status === "vertical_only" ? "ok" : channelStatusLevel(status)
}

/** What the live window knows about its stations besides their metadata. */
export interface HealthContext {
  /** Channels with data in the monitor's grace window; null before any `stats`. */
  liveChannels: ReadonlySet<string> | null
  /** `NET.STA` → QC reason. */
  stationQc: Readonly<Record<string, string>>
  /** `NET.STA.LOC.CHA` → QC reason. */
  channelQc: Readonly<Record<string, string>>
}

export interface StationHealth {
  level: HealthLevel
  /** The state shown: the best instrument's primary state. */
  status: ChannelHealthStatus
  /** That instrument's issues, in priority order (empty when ready). */
  issues: ChannelHealthStatus[]
}

const RANK = new Map(CHANNEL_STATUS_ORDER.map((status, i) => [status, i]))

/**
 * The health of a live station: each instrument (location + band) is judged
 * as a wave row of its vertical would be, from what the station list knows
 * (coordinates, responses, components, live channels, QC), and the station
 * takes its best instrument. There is no frame here, so coverage gaps and the
 * sample rate are not judged. No data means none of the instrument's
 * channels is live.
 */
export function stationHealth(
  station: Station,
  context: HealthContext
): StationHealth {
  const sid = stationId(station)
  let best: StationHealth | null = null
  for (const instrument of instrumentsOf(station)) {
    const nslcs = instrument.components.map((item) => item.nslc)
    const vertical =
      instrument.components.find((item) => item.code === "Z")?.nslc ?? nslcs[0]
    if (vertical === undefined) {
      continue
    }
    const live = context.liveChannels
    const noData =
      live !== null &&
      !nslcs.some((key) => {
        const nslc = toNslc(key)
        return nslc !== null && live.has(liveChannelKey(nslc))
      })
    // A fault on any channel (or the station) outranks teleseismic waves.
    const reasons = [
      ...nslcs.map((key) => context.channelQc[key]),
      context.stationQc[sid],
    ].filter((reason): reason is string => Boolean(reason))
    const qcReason = reasons.find(isQcFault) ?? reasons[0] ?? null
    const result = evaluateChannelStatus({
      mode: "live",
      station,
      nslc: vertical,
      liveChannels: live,
      qcReason,
      rate: Number.NaN,
      noData,
      hasGaps: false,
      latencyS: null,
    })
    if (
      best === null ||
      (RANK.get(result.primary) ?? 0) > (RANK.get(best.status) ?? 0)
    ) {
      best = {
        level: healthLevel(result.primary),
        status: result.primary,
        issues: result.issues,
      }
    }
  }
  return best ?? { level: "none", status: "no_data", issues: ["no_data"] }
}

/** The health of every station, by `NET.STA`. */
export function healthByStation(
  stations: readonly Station[],
  context: HealthContext
): Map<string, StationHealth> {
  return new Map(
    stations.map((station) => [
      stationId(station),
      stationHealth(station, context),
    ])
  )
}

/** How many stations are at each level. */
export function healthCounts(
  health: ReadonlyMap<string, Pick<StationHealth, "level">>
): Record<HealthLevel, number> {
  const counts: Record<HealthLevel, number> = {
    ok: 0,
    warn: 0,
    danger: 0,
    none: 0,
  }
  for (const item of health.values()) {
    counts[item.level] += 1
  }
  return counts
}

/** A click on a count: filter by its level, or clear when it is the filter. */
export function toggleHealthFilter(
  current: HealthLevel | null,
  level: HealthLevel
): HealthLevel | null {
  return current === level ? null : level
}

/** The stations at `filter`, all of them without one. */
export function filterByHealth<T extends Pick<Station, "id">>(
  stations: readonly T[],
  health: ReadonlyMap<string, Pick<StationHealth, "level">>,
  filter: HealthLevel | null
): T[] {
  if (filter === null) {
    return [...stations]
  }
  return stations.filter(
    (station) => health.get(stationId(station))?.level === filter
  )
}
