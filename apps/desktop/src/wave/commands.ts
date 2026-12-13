import { useMemo, useRef } from "react"

import type { EventCommand } from "@/engine/client.ts"
import {
  useActions,
  useEngine,
  useEngineNow,
  useSessionSelector,
  useWorkspaceStore,
} from "@/state/provider.tsx"
import { toNslc, windowEdges, type Phase } from "@/state/workspace.ts"

export interface PickCommands {
  /** A job is running: pick edits are refused until it ends. */
  locked: boolean
  /**
   * Places a pick for the current event (moves its pick of that phase at
   * that station when it has one). While live, first freezes the window at
   * what is on screen.
   */
  place: (nslc: string, phase: Phase, time: number) => void
  /** Pick edits by id (docs/DESIGN.md, "Workspace", Contract). */
  move: (id: string, time: number) => void
  phase: (id: string, phase: Phase) => void
  polarity: (id: string, polarity: "Up" | "Down" | "Unknown") => void
  weight: (id: string, weight: number) => void
  remove: (id: string) => void
  /** Into the current event (its other pick of that phase at that station is let go). */
  associate: (id: string) => void
  /** Out of its event; the pick stays in the workspace. */
  unassociate: (id: string) => void
}

/** Pick edits from the wave pane: toolbar, plot, menus and keys share these. */
export function usePickCommands(): PickCommands {
  const engine = useEngine()
  const store = useWorkspaceStore()
  const actions = useActions()
  const now = useEngineNow()
  const locked = useSessionSelector((state) => state.event?.pending != null)
  const lockedRef = useRef(locked)
  lockedRef.current = locked

  return useMemo<PickCommands>(() => {
    const send = (cmd: EventCommand) => {
      void engine.event(cmd).catch(() => undefined)
    }
    /** Sends the edit unless a job runs or there is no pick id. */
    const edit = (id: string, cmd: EventCommand) => {
      if (!lockedRef.current && id !== "") {
        send(cmd)
      }
    }
    return {
      locked,
      place: (nslc, phase, time) => {
        const channel = lockedRef.current ? null : toNslc(nslc)
        if (!channel || !Number.isFinite(time)) {
          return
        }
        const state = store.getState()
        if (state.window.kind === "live") {
          const clock = now()
          if (Number.isFinite(clock)) {
            const { t0, t1 } = windowEdges(state.window, clock)
            actions.setWindow(
              { kind: "fixed", t0, t1 },
              { push: true, now: clock }
            )
          }
        }
        actions.setArmed(null)
        send({ type: "place_pick", nslc: channel, phase, time })
      },
      move: (id, time) => {
        if (Number.isFinite(time)) {
          edit(id, { type: "move_pick", id, time })
        }
      },
      phase: (id, phase) => edit(id, { type: "set_phase", id, phase }),
      polarity: (id, polarity) =>
        edit(id, { type: "set_polarity", id, polarity }),
      weight: (id, weight) => edit(id, { type: "set_weight", id, weight }),
      remove: (id) => edit(id, { type: "delete_pick", id }),
      associate: (id) => edit(id, { type: "associate_pick", id }),
      unassociate: (id) => edit(id, { type: "unassociate_pick", id }),
    }
  }, [actions, engine, locked, now, store])
}
