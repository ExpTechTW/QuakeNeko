import * as React from "react"

import { useGeneral } from "@/state/config.ts"
import { useSetGeneral } from "@/state/prefs.ts"

export type TimeZone = "utc" | "taipei"

const TAIPEI_OFFSET_S = 8 * 3600
const ZONES: TimeZone[] = ["utc", "taipei"]

type TimeZoneState = {
  zone: TimeZone
  offsetSeconds: number
  setZone: (zone: TimeZone) => void
}

export function isTimeZone(value: string | null): value is TimeZone {
  return value !== null && ZONES.includes(value as TimeZone)
}

/** Seconds east of UTC. Taipei is the default zone. */
export function offsetSeconds(zone: TimeZone): number {
  return zone === "utc" ? 0 : TAIPEI_OFFSET_S
}

/**
 * The display timezone of every time label: `general.timezone` from the
 * engine's store, the same in every window (docs/STATE.md P18), or the boot
 * cache's until the store's view arrives. `setZone` stores it for every
 * window; it does nothing in a window without an engine.
 */
export function useTimeZone(): TimeZoneState {
  const zone = useGeneral().timezone
  const setGeneral = useSetGeneral()
  return React.useMemo(
    () => ({
      zone,
      offsetSeconds: offsetSeconds(zone),
      setZone: (next: TimeZone) => setGeneral({ timezone: next }),
    }),
    [zone, setGeneral]
  )
}
