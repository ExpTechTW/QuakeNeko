import { useEffect, useRef, useState } from "react"

import { INTENSITY_SUPERSEDED, type IntensityMapView } from "@/engine/client.ts"
import { visibleInterval } from "@/lib/visibility.ts"
import { useEngine, useEngineNow, useWorkspace } from "@/state/provider.tsx"
import { noticeHub } from "@/state/hub.ts"
import { shareEqual } from "@/state/page.ts"
import {
  measuredWindow,
  SCHEDULE_START,
  scheduleRequest,
  type ScheduleState,
} from "./intensity.ts"

/** What the 震度 mode knows of the engine's readings. */
interface IntensityState {
  /** The last reading the engine answered; null before any. */
  view: IntensityMapView | null
  /** A request is running. */
  pending: boolean
  /** Stations read of the total, from the engine's progress notices; null before the first. */
  progress: { done: number; total: number } | null
  /** The last request's error text (`window_too_long`, …); null when it answered. */
  error: string | null
}

const INITIAL: IntensityState = {
  view: null,
  pending: false,
  progress: null,
  error: null,
}

/** How often the scheduler looks at the waveform window, ms. */
const CHECK_MS = 250

/**
 * Asks the engine for the intensities of the window the waveform panel
 * shows while `enabled` (the map shows its 震度 mode): a live window at most
 * every 5 s and never over a running request, a fixed one once it settles
 * (`scheduleRequest`), and nothing while the page is hidden. The progress is
 * the engine's own count of stations read (`intensity_progress`), never a
 * timer.
 */
export function useIntensityMap(enabled: boolean): IntensityState {
  const engine = useEngine()
  const now = useEngineNow()
  const waveWindow = useWorkspace((state) => state.window)
  const windowRef = useRef(waveWindow)
  windowRef.current = waveWindow
  const nowRef = useRef(now)
  nowRef.current = now
  const [state, setState] = useState<IntensityState>(INITIAL)

  useEffect(() => {
    if (!enabled) {
      return undefined
    }
    let disposed = false
    let schedule: ScheduleState = SCHEDULE_START
    let seq = 0
    // The newest request id the engine reported on; an older one's notice is stale.
    let reportedId = 0
    const detach = noticeHub(engine).listen((notice) => {
      if (notice.type !== "intensity_progress" || notice.id < reportedId) {
        return
      }
      const fresh = notice.id > reportedId
      reportedId = notice.id
      setState((prev) => {
        if (!prev.pending) {
          return prev
        }
        const done =
          !fresh && prev.progress
            ? Math.max(prev.progress.done, notice.done)
            : notice.done
        return { ...prev, progress: { done, total: notice.total } }
      })
    })
    const check = () => {
      const wanted = measuredWindow(windowRef.current, nowRef.current())
      const step = scheduleRequest(schedule, wanted, performance.now())
      schedule = step.state
      if (!step.ask || !wanted) {
        return
      }
      seq += 1
      const mine = seq
      setState((prev) => ({ ...prev, pending: true, progress: null }))
      const settle = (next: (prev: IntensityState) => IntensityState) => {
        if (disposed || mine !== seq) {
          return
        }
        schedule = { ...schedule, pending: false }
        setState(next)
      }
      engine.intensityMap(wanted.t0, wanted.t1).then(
        (view) =>
          // The same reading again (a fixed window without new data) keeps
          // its marks.
          settle((prev) => ({
            view: shareEqual(prev.view, view),
            pending: false,
            progress: null,
            error: null,
          })),
        (failure: unknown) => {
          const message =
            failure instanceof Error ? failure.message : String(failure)
          settle((prev) =>
            message === INTENSITY_SUPERSEDED
              ? { ...prev, pending: false, progress: null }
              : { ...prev, pending: false, progress: null, error: message }
          )
        }
      )
    }
    check()
    const stop = visibleInterval(check, CHECK_MS)
    return () => {
      disposed = true
      stop()
      detach()
      setState((prev) => ({ ...prev, pending: false, progress: null }))
    }
  }, [enabled, engine])

  return state
}
