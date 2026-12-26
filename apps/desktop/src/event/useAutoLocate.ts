import { useEffect, useState, useSyncExternalStore } from "react"

import {
  autoLocateStore,
  driveAutoLocate,
  LOCATE_SETTLE_MS,
  nextTickMs,
  secondsLeft,
} from "@/event/autoLocate.ts"
import {
  useConfigState,
  useSection,
  useVelocityModels,
} from "@/state/config.ts"
import {
  useAppMode,
  useEventActions,
  useSessionSelector,
} from "@/state/provider.tsx"

/**
 * Event-driven auto-location for Manual mode: locates by itself when the
 * picks change (manual pick/move/delete/weight/phase or after auto-pick) or
 * the velocity model or station terms change, once the inputs have stayed
 * unchanged for `LOCATE_SETTLE_MS` (src/event/autoLocate.ts). Never while a
 * job runs; never immediately.
 */
export function useAutoLocate(): void {
  const mode = useAppMode()
  const events = useEventActions()
  const event = useSessionSelector((state) => state.event)
  // The engine's `locate` section (docs/STATE.md, "Settings sections"). Until
  // its first view arrives the window would locate with the defaults.
  const { model, station_terms: stationTerms } = useSection("locate")
  const models = useVelocityModels()
  const ready = useConfigState((state) => state.ready)

  // A change with the same inputs keeps the waiting deadline, so this
  // effect does not stop the timer when it runs again.
  useEffect(() => {
    driveAutoLocate(
      autoLocateStore,
      {
        active: mode === "manual" && ready,
        event,
        model,
        stationTerms,
        models,
      },
      (cmd) => events.command(cmd)
    )
  }, [event, events, mode, model, models, ready, stationTerms])

  useEffect(() => () => autoLocateStore.cancel(), [])
}

const readDeadline = () => autoLocateStore.deadline()

/**
 * Whole seconds until the waiting automatic locate is sent, rounded up and
 * redrawn once per second in step with its deadline; null when none waits.
 */
export function useAutoLocateCountdown(): number | null {
  const deadline = useSyncExternalStore(
    autoLocateStore.subscribe,
    readDeadline,
    readDeadline
  )
  const [now, setNow] = useState(() => performance.now())

  useEffect(() => {
    if (deadline === null) {
      return undefined
    }
    let timer = 0
    const tick = () => {
      const at = performance.now()
      setNow(at)
      timer = window.setTimeout(tick, nextTickMs(deadline, at))
    }
    tick()
    return () => window.clearTimeout(timer)
  }, [deadline])

  if (deadline === null) {
    return null
  }
  // A deadline newer than the last tick: the wait began at most then, so the
  // first draw never shows more than the full settle.
  return secondsLeft(deadline, Math.max(now, deadline - LOCATE_SETTLE_MS))
}
