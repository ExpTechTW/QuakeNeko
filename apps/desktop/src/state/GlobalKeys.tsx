import { useEffect } from "react"

import { getKeybindingOverrides } from "./keybindings.ts"
import { reportOperationFailure } from "./operationError.tsx"
import { globalKeyOf, isTypingTarget } from "./keys.ts"
import {
  useAppMode,
  useEngine,
  useEventActions,
  useKeyRegistry,
  useSessionStore,
  useWorkspaceStore,
} from "./provider.tsx"

/** True while a base-ui menu or context menu is open; it handles its own keys. */
function menuOpen(): boolean {
  return document.querySelector('[role="menu"]') !== null
}

/**
 * True while a `Dialog` is open, `workspace.modal` or not. It owns the keys:
 * it closes on `Esc` and stops the key, so nothing behind it acts on one.
 */
function dialogOpen(): boolean {
  return document.querySelector('[data-slot="dialog"]') !== null
}

/**
 * The one window key listener. Global keys first, then the active pane's
 * handler. `Esc` goes innermost first: a dialog or menu closes itself → the
 * active pane (drag, armed pick) → clear the row and pick selection.
 */
export function GlobalKeys() {
  const mode = useAppMode()
  const engine = useEngine()
  const store = useWorkspaceStore()
  const keys = useKeyRegistry()
  const events = useEventActions()
  const sessions = useSessionStore()

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing) {
        return
      }
      if (isTypingTarget(event.target)) {
        if (event.key === "Escape" && event.target instanceof HTMLElement) {
          event.target.blur()
        }
        return
      }
      const state = store.getState()
      if (state.modal || dialogOpen() || menuOpen()) {
        return
      }
      const { actions } = store
      const global = globalKeyOf(event, getKeybindingOverrides())
      const locked = sessions.getState().event?.pending != null
      switch (global) {
        case "undo":
        case "redo":
          if (mode !== "manual") {
            return
          }
          event.preventDefault()
          if (!locked) {
            void engine
              .event({ type: global })
              .catch((error: unknown) =>
                reportOperationFailure("event_command", error)
              )
          }
          return
        case "save":
          event.preventDefault()
          if (!locked) {
            void engine
              .event({ type: "save_event" })
              .catch((error: unknown) =>
                reportOperationFailure("event_command", error)
              )
          }
          return
        case "new":
          if (mode !== "manual") {
            return
          }
          // A new event cancels a running job (the engine's rule).
          event.preventDefault()
          events.open({ kind: "new_event" })
          return
        case "goto":
          // Both windows: the top bar's 跳到時間 field.
          event.preventDefault()
          keys.focusTimeField()
          return
        case "settings":
          event.preventDefault()
          actions.openModal({ kind: "settings" })
          return
        case "shortcuts":
          event.preventDefault()
          actions.openModal({ kind: "settings", tab: "shortcuts" })
          return
        case "escape":
          if (keys.dispatch(state.activePane, event)) {
            event.preventDefault()
            return
          }
          if (state.armed) {
            actions.setArmed(null)
          } else {
            actions.clearSelection()
            actions.setSelectedPick(null)
          }
          return
        default:
          break
      }
      if (keys.dispatch(state.activePane, event)) {
        event.preventDefault()
      }
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [engine, events, keys, mode, sessions, store])

  return null
}
