import type { EventView } from "@/engine/client.ts"
import {
  useEngine,
  useEngineNow,
  useSessionStore,
  useWorkspaceStore,
} from "@/state/provider.tsx"
import { reviewEvent, reviewRefOf } from "@/state/review.ts"

/**
 * Re-analyse in the review desk: an event that names itself (automatic,
 * catalogue or saved) is handed over with its scope (src/state/review.ts);
 * otherwise the desk opens on a time range: the origin's, else the shown
 * window's. The event pane's 在手動模式重新分析 and the live 事件 column's
 * 審閱 share it.
 */
export function useOpenInManual(): (view: EventView) => void {
  const engine = useEngine()
  const now = useEngineNow()
  const store = useWorkspaceStore()
  return (view) => {
    const ref = reviewRefOf(view)
    if (ref !== null) {
      void reviewEvent(engine, ref).catch(() => undefined)
      return
    }
    const originTime = view.origin?.time
    if (
      originTime !== null &&
      originTime !== undefined &&
      Number.isFinite(originTime)
    ) {
      void engine
        .openManualWindow({
          tab: "history",
          t0: originTime - 60,
          t1: originTime + 240,
        })
        .catch(() => undefined)
      return
    }
    const win = store.getState().window
    if (win.kind === "fixed") {
      void engine
        .openManualWindow({ tab: "history", t0: win.t0, t1: win.t1 })
        .catch(() => undefined)
      return
    }
    const t1 = Math.floor(now())
    const t0 = t1 - Math.min(Math.max(win.span_s, 300), 3600)
    void engine
      .openManualWindow({ tab: "history", t0, t1 })
      .catch(() => undefined)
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
