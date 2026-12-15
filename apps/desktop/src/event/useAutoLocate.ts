import { useEffect, useRef } from "react"

import type { EventView } from "@/engine/client.ts"
import { hasStationTerms } from "@/event/panel.ts"
import { useConfigState, useSection } from "@/state/config.ts"
import {
  useAppMode,
  useEventActions,
  useSessionSelector,
} from "@/state/provider.tsx"

/** Minimum interval between automatic event-driven locate runs (5 seconds). */
export const LOCATE_RATE_LIMIT_MS = 5_000

/**
 * Deterministic fingerprint of every input that affects `locate`:
 * current event id, solver model, station terms flag, and all associated picks.
 */
export function locateInputKey(
  event: EventView,
  model: string,
  stationTerms: boolean
): string {
  const pickSig = event.picks
    .map(
      (p) => `${p.id}:${p.nslc}:${p.phase}:${p.time.toFixed(4)}:${p.weight}`
    )
    .sort()
    .join(",")
  const terms = hasStationTerms(model) && stationTerms ? "1" : "0"
  return `${event.current_id}|${model}|${terms}|${pickSig}`
}

/**
 * True when Manual mode should automatically trigger `locate` for `event`.
 * Avoids re-running on already-located clean events or retrying unchanged inputs
 * after a failed locate attempt.
 */
export function shouldAutoLocate(
  event: EventView | null,
  model: string,
  stationTerms: boolean,
  lastAttemptKey: string | null
): { run: false } | { run: true; key: string; stationTerms: boolean } {
  if (!event || event.pending !== null || event.prerequisites.locate !== null) {
    return { run: false }
  }
  const effectiveTerms = hasStationTerms(model) && stationTerms
  const solverChanged =
    event.origin !== null && event.origin.velocity_model !== model
  const needsLocate =
    event.origin === null || event.origin_stale || solverChanged
  if (!needsLocate) {
    return { run: false }
  }
  const key = locateInputKey(event, model, effectiveTerms)
  if (key === lastAttemptKey) {
    return { run: false }
  }
  return { run: true, key, stationTerms: effectiveTerms }
}

/**
 * Event-driven auto-location for Manual mode: automatically locates whenever
 * picks change (manual pick/move/delete/weight/phase or after auto-pick) or
 * velocity model changes, rate-limited to at most once every 5 seconds.
 */
export function useAutoLocate(): void {
  const mode = useAppMode()
  const events = useEventActions()
  const event = useSessionSelector((state) => state.event)
  // The engine's `locate` section (docs/STATE.md P12). Until its first
  // view arrives the window would locate with the defaults (D23).
  const { model, station_terms: stationTerms } = useSection("locate")
  const ready = useConfigState((state) => state.ready)
  const lastLocateAtRef = useRef(0)
  const lastAttemptKeyRef = useRef<string | null>(null)
  const timerRef = useRef(0)

  useEffect(() => {
    window.clearTimeout(timerRef.current)
    timerRef.current = 0
    if (mode !== "manual" || !ready) {
      return undefined
    }
    const decision = shouldAutoLocate(
      event,
      model,
      stationTerms,
      lastAttemptKeyRef.current
    )
    if (!decision.run) {
      return undefined
    }

    const fire = () => {
      timerRef.current = 0
      lastAttemptKeyRef.current = decision.key
      lastLocateAtRef.current = performance.now()
      events.command({
        type: "locate",
        model,
        station_terms: decision.stationTerms,
      })
    }

    const nowMs = performance.now()
    const elapsed =
      lastLocateAtRef.current === 0
        ? LOCATE_RATE_LIMIT_MS
        : nowMs - lastLocateAtRef.current
    const waitMs = Math.max(0, LOCATE_RATE_LIMIT_MS - elapsed)

    if (waitMs === 0) {
      fire()
      return undefined
    }
    timerRef.current = window.setTimeout(fire, waitMs)
    return () => {
      window.clearTimeout(timerRef.current)
      timerRef.current = 0
    }
  }, [event, events, mode, model, ready, stationTerms])
}
