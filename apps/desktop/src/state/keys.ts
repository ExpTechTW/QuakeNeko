import type { KeybindingOverrides } from "./keybindings.ts"
import { matchesBinding } from "./keybindings.ts"
import type { PaneId } from "./workspace.ts"

/**
 * Keyboard routing (docs/DESIGN.md, "Keyboard"). One window listener, owned
 * by the provider, handles the global keys and hands everything else to the
 * active pane's handler. Panes register with `KeyRegistry.register` (or the
 * `usePaneKeys` hook). A handler returns true when it used the key.
 */
export type PaneKeyHandler = (event: KeyboardEvent) => boolean

export class KeyRegistry {
  private readonly handlers = new Map<PaneId, PaneKeyHandler[]>()
  private focusTime: (() => void) | null = null

  /** The latest registration for a pane wins; the returned function undoes it. */
  register(pane: PaneId, handler: PaneKeyHandler): () => void {
    const list = this.handlers.get(pane) ?? []
    list.push(handler)
    this.handlers.set(pane, list)
    return () => {
      const current = this.handlers.get(pane) ?? []
      const index = current.lastIndexOf(handler)
      if (index >= 0) {
        current.splice(index, 1)
      }
    }
  }

  dispatch(pane: PaneId, event: KeyboardEvent): boolean {
    const handler = this.handlers.get(pane)?.at(-1)
    return handler ? handler(event) : false
  }

  /** The top bar registers how to focus its time field (`⌘G`). */
  setTimeField(focus: (() => void) | null): void {
    this.focusTime = focus
  }

  focusTimeField(): void {
    this.focusTime?.()
  }
}

export type GlobalKey =
  | "undo"
  | "redo"
  | "save"
  | "new"
  | "goto"
  | "settings"
  | "shortcuts"
  | "escape"

export interface KeyLike {
  key: string
  metaKey: boolean
  ctrlKey: boolean
  shiftKey: boolean
  altKey: boolean
}

const GLOBAL_BINDING_MAP: readonly [
  | "global.undo"
  | "global.redo"
  | "global.save"
  | "global.new"
  | "global.goto"
  | "global.settings"
  | "global.shortcuts",
  GlobalKey,
][] = [
  ["global.undo", "undo"],
  ["global.redo", "redo"],
  ["global.save", "save"],
  ["global.new", "new"],
  ["global.goto", "goto"],
  ["global.settings", "settings"],
  ["global.shortcuts", "shortcuts"],
]

/** The global binding a key event means, or null when a pane may have it. */
export function globalKeyOf(
  event: KeyLike,
  overrides: KeybindingOverrides = {}
): GlobalKey | null {
  if (event.key === "Escape") {
    return "escape"
  }
  for (const [id, action] of GLOBAL_BINDING_MAP) {
    if (matchesBinding(id, event, overrides)) {
      return action
    }
  }
  return null
}

/** Keys are ignored while focus is in a text field. */
export function isTypingTarget(target: EventTarget | null): boolean {
  if (typeof HTMLElement === "undefined" || !(target instanceof HTMLElement)) {
    return false
  }
  if (target.isContentEditable) {
    return true
  }
  if (target instanceof HTMLInputElement) {
    return !["checkbox", "radio", "button", "submit", "range"].includes(
      target.type
    )
  }
  return target.tagName === "TEXTAREA" || target.tagName === "SELECT"
}

export type ShortcutGroup = "global" | "wave" | "helicorder"

/** True on macOS, where `Mod` is drawn as ⌘. */
export function isMac(): boolean {
  return (
    typeof navigator !== "undefined" &&
    /Mac|iPhone|iPad/.test(navigator.platform)
  )
}

/** Key caps for display: `Mod` becomes ⌘ or Ctrl, `Shift` ⇧ and `Alt` ⌥ on macOS. */
export function keyCap(cap: string, mac: boolean): string {
  if (cap === "Mod") {
    return mac ? "⌘" : "Ctrl"
  }
  if (cap === "Shift") {
    return mac ? "⇧" : "Shift"
  }
  if (cap === "Alt") {
    return mac ? "⌥" : "Alt"
  }
  return cap
}
