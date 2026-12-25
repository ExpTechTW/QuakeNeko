import { loadedSpan } from "@/state/page.ts"
import {
  useActions,
  useEngineNow,
  useEventActions,
  useSessionStore,
} from "@/state/provider.tsx"
import { eventFocusWindow, type EventListRow } from "./list.ts"

type Row = Pick<EventListRow, "id" | "time" | "current">

/** How every list of the workspace's events moves from one to another. */
export function useGoToEvent() {
  const actions = useActions()
  const events = useEventActions()
  const now = useEngineNow()
  const sessions = useSessionStore()

  /** Moves the wave pane to the event's window within the loaded data. */
  const focusWave = (row: Row) => {
    const span = eventFocusWindow(row.time, loadedSpan(sessions.getState()))
    if (span) {
      actions.enterEventWindow(
        { kind: "fixed", ...span },
        { push: true, now: now() }
      )
    }
  }

  /** Makes the event the current one and moves the wave pane to it. */
  const goTo = (row: Row) => {
    if (!row.current) {
      events.command({ type: "select_event", id: row.id })
    }
    focusWave(row)
  }

  /** Goes `delta` rows on from the current one, round the ends. */
  const step = (rows: readonly Row[], delta: number) => {
    const at = Math.max(
      0,
      rows.findIndex((row) => row.current)
    )
    const next = rows[(at + delta + rows.length) % rows.length]
    if (next && rows.length > 1) {
      goTo(next)
    }
  }

  return { focusWave, goTo, step }
}
