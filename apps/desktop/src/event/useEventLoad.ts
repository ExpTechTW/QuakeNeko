import { useEffect, useRef } from "react"

import {
  useEngineNow,
  useLoadSignal,
  useSessionSelector,
  useWorkspaceStore,
} from "@/state/provider.tsx"
import { eventRows, loadWindow } from "./load.ts"

interface PendingLoad {
  /** The event the open made current. */
  id: string
  windowSet: boolean
  rowsSet: boolean
}

/**
 * When the page opened an event (a catalogue earthquake, a saved file, an
 * automatic event) and the engine has answered, shows its vertical channels
 * nearest first and fixes the wave window on its scope, pushing the previous
 * window on the history. Runs once per open: selecting another workspace
 * event, pick edits, saves and job results never touch the rows. A catalogue
 * event opened before station metadata has no channels yet; the rows follow
 * once the engine fills them in, unless another event becomes current first.
 *
 * The workspace has no "replace rows" action, so this goes through
 * `store.update` with `replaceRows`.
 */
export function useEventLoad(): void {
  const event = useSessionSelector((state) => state.event)
  const stations = useSessionSelector((state) => state.stations)
  const store = useWorkspaceStore()
  const now = useEngineNow()
  const signal = useLoadSignal()
  const seen = useRef(0)
  const pending = useRef<PendingLoad | null>(null)

  useEffect(() => {
    if (signal === null) {
      pending.current = null
      return
    }
    if (signal.seq !== seen.current) {
      seen.current = signal.seq
      pending.current = { id: signal.id, windowSet: false, rowsSet: false }
    }
    const load = pending.current
    if (!load || !event) {
      return
    }
    if (load.id !== event.current_id) {
      pending.current = null
      return
    }
    if (!load.windowSet) {
      const window = loadWindow(event)
      if (window) {
        load.windowSet = true
        store.actions.enterEventWindow(
          { kind: "fixed", t0: window.t0, t1: window.t1 },
          { push: true, now: now() }
        )
      }
    }
    if (!load.rowsSet) {
      const rows = eventRows(event, stations)
      if (rows.length > 0) {
        load.rowsSet = true
        store.actions.enterEventRows(rows)
      }
    }
    if (load.windowSet && load.rowsSet) {
      pending.current = null
    }
  }, [event, signal, stations, store, now])
}
