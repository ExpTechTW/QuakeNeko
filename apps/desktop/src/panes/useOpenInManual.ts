import type { EventView, TimeWindow } from "@/engine/client.ts"
import {
  useEngine,
  useEngineNow,
  useSessionStore,
  useWorkspaceStore,
} from "@/state/provider.tsx"
import { reviewEvent, reviewRefOf, reviewWindow } from "@/state/review.ts"
import { reportOperationFailure } from "@/state/operationError.tsx"

/**
 * The range a review desk opens on for an event that names none of the
 * hand-off's references: the review window around its origin time
 * (`reviewWindow`), else the fixed window shown, else the last span of
 * 5 min to 1 h before `now`.
 */
export function manualRange(
  view: Pick<EventView, "origin">,
  win: TimeWindow,
  now: number
): { t0: number; t1: number } {
  const originTime = view.origin?.time
  if (
    originTime !== null &&
    originTime !== undefined &&
    Number.isFinite(originTime)
  ) {
    return reviewWindow(originTime)
  }
  if (win.kind === "fixed") {
    return { t0: win.t0, t1: win.t1 }
  }
  const t1 = Math.floor(now)
  return { t0: t1 - Math.min(Math.max(win.span_s, 300), 3600), t1 }
}

/**
 * Re-analyse in the review desk: an event that names itself (automatic,
 * catalogue or saved) is handed over with its scope (src/state/review.ts);
 * otherwise the desk opens on a time range (`manualRange`). The event
 * pane's 在手動模式重新分析 and the live 事件 column's 審閱 share it.
 */
export function useOpenInManual(): (view: EventView) => void {
  const engine = useEngine()
  const now = useEngineNow()
  const store = useWorkspaceStore()
  return (view) => {
    const ref = reviewRefOf(view)
    if (ref !== null) {
      void reviewEvent(engine, ref).catch((error: unknown) =>
        reportOperationFailure("open_window", error)
      )
      return
    }
    const { t0, t1 } = manualRange(view, store.getState().window, now())
    void engine
      .openManualWindow({ tab: "history", t0, t1 })
      .catch((error: unknown) =>
        reportOperationFailure("open_window", error)
      )
  }
}

/**
 * The live 事件 column's review action (`審閱 ⏎`, `Enter` on the open event's
 * row): `useOpenInManual` on the event open now, read when it runs.
 */
export function useReviewOpenEvent(): () => void {
  const sessions = useSessionStore()
  const openManual = useOpenInManual()
  return () => {
    const view = sessions.getState().event
    if (view) {
      openManual(view)
    }
  }
}
