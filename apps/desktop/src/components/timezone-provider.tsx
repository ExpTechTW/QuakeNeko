import * as React from "react"

export type TimeZone = "utc" | "taipei"

const STORAGE_KEY = "timezone"
const TAIPEI_OFFSET_S = 8 * 3600
const ZONES: TimeZone[] = ["utc", "taipei"]

type Store = Pick<Storage, "getItem" | "setItem">

type TimeZoneState = {
  zone: TimeZone
  offsetSeconds: number
  setZone: (zone: TimeZone) => void
}

const TimeZoneContext: React.Context<TimeZoneState | undefined> = (() => {
  if (import.meta.env.DEV) {
    const bag = globalThis as Record<string, unknown>
    const existing = bag.__QN_TZ_CTX__ as
      | React.Context<TimeZoneState | undefined>
      | undefined
    if (existing) {
      return existing
    }
    const created = React.createContext<TimeZoneState | undefined>(undefined)
    bag.__QN_TZ_CTX__ = created
    return created
  }
  return React.createContext<TimeZoneState | undefined>(undefined)
})()

export function isTimeZone(value: string | null): value is TimeZone {
  return value !== null && ZONES.includes(value as TimeZone)
}

/** Seconds east of UTC. Taipei is the default zone. */
export function offsetSeconds(zone: TimeZone): number {
  return zone === "utc" ? 0 : TAIPEI_OFFSET_S
}

export function readTimeZone(storage: Store | null): TimeZone {
  if (!storage) {
    return "taipei"
  }
  try {
    const stored = storage.getItem(STORAGE_KEY)
    return isTimeZone(stored) ? stored : "taipei"
  } catch {
    return "taipei"
  }
}

export function writeTimeZone(storage: Store | null, zone: TimeZone): void {
  if (!storage) {
    return
  }
  try {
    storage.setItem(STORAGE_KEY, zone)
  } catch {
    // Private mode and blocked storage still keep the choice in memory.
  }
}

function browserStorage(): Store | null {
  try {
    return localStorage
  } catch {
    return null
  }
}

export function TimeZoneProvider({
  children,
}: {
  children: React.ReactNode
}) {
  const [zone, setZoneState] = React.useState<TimeZone>(() =>
    readTimeZone(browserStorage())
  )

  const setZone = React.useCallback((next: TimeZone) => {
    writeTimeZone(browserStorage(), next)
    setZoneState(next)
  }, [])

  React.useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key !== STORAGE_KEY) {
        return
      }
      setZoneState(isTimeZone(event.newValue) ? event.newValue : "taipei")
    }
    window.addEventListener("storage", onStorage)
    return () => window.removeEventListener("storage", onStorage)
  }, [])

  const value = React.useMemo(
    () => ({ zone, offsetSeconds: offsetSeconds(zone), setZone }),
    [zone, setZone]
  )

  return (
    <TimeZoneContext.Provider value={value}>{children}</TimeZoneContext.Provider>
  )
}

export function useTimeZone(): TimeZoneState {
  const context = React.useContext(TimeZoneContext)
  if (context === undefined) {
    throw new Error("useTimeZone must be used within a TimeZoneProvider")
  }
  return context
}
