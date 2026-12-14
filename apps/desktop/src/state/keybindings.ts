import { useSyncExternalStore } from "react"

import type { KeyLike, ShortcutGroup } from "./keys.ts"
import { keyCap } from "./keys.ts"

/**
 * One key combination (canonical `key` plus modifiers).
 * `mod` represents Cmd on macOS and Ctrl elsewhere.
 */
export interface KeyCombo {
  key: string
  mod?: boolean
  shift?: boolean
  alt?: boolean
  /**
   * When true, an unmodified letter matches even if Shift/CapsLock is held
   * (used for built-in single-letter wave defaults). Recorded combos never set
   * this so `Shift+X` and `X` stay distinct when explicitly customised.
   */
  anyShift?: boolean
}

export type BindingId =
  | "global.undo"
  | "global.redo"
  | "global.save"
  | "global.new"
  | "global.goto"
  | "global.settings"
  | "global.shortcuts"
  | "wave.pan_left"
  | "wave.pan_right"
  | "wave.zoom_in"
  | "wave.zoom_out"
  | "wave.back"
  | "wave.live"
  | "wave.view_wave"
  | "wave.view_spectra"
  | "wave.view_spectrogram"
  | "wave.view_particle"
  | "wave.filter"
  | "wave.pick_p"
  | "wave.pick_s"
  | "wave.polarity_up"
  | "wave.polarity_down"
  | "wave.polarity_unknown"
  | "wave.associate"
  | "wave.unassociate"
  | "wave.delete"
  | "wave.select_up"
  | "wave.select_down"
  | "wave.select_all"
  | "heli.scroll_left"
  | "heli.scroll_right"
  | "heli.now"

export interface BindingDef {
  id: BindingId
  group: ShortcutGroup
  /** i18n key of the action description. */
  label: string
  /** Built-in default combos (first is the primary display combo). */
  defaults: KeyCombo[]
}

export type KeybindingOverrides = Partial<Record<BindingId, KeyCombo>>

export const KEYBINDINGS_STORAGE_KEY = "qn.keybindings.v1"

/** Every customisable shortcut across global, wave and helicorder scopes. */
export const BINDINGS: BindingDef[] = [
  // Global
  {
    id: "global.undo",
    group: "global",
    label: "keys.undo",
    defaults: [{ key: "z", mod: true }],
  },
  {
    id: "global.redo",
    group: "global",
    label: "keys.redo",
    defaults: [
      { key: "z", mod: true, shift: true },
      { key: "y", mod: true },
    ],
  },
  {
    id: "global.save",
    group: "global",
    label: "keys.save",
    defaults: [{ key: "s", mod: true }],
  },
  {
    id: "global.new",
    group: "global",
    label: "keys.new",
    defaults: [{ key: "n", mod: true }],
  },
  {
    id: "global.goto",
    group: "global",
    label: "keys.goto",
    defaults: [{ key: "g", mod: true }],
  },
  {
    id: "global.settings",
    group: "global",
    label: "keys.settings",
    defaults: [{ key: ",", mod: true }],
  },
  {
    id: "global.shortcuts",
    group: "global",
    label: "keys.shortcuts",
    defaults: [{ key: "?" }],
  },
  // Wave pane
  {
    id: "wave.pan_left",
    group: "wave",
    label: "keys.pan_left",
    defaults: [{ key: "ArrowLeft" }],
  },
  {
    id: "wave.pan_right",
    group: "wave",
    label: "keys.pan_right",
    defaults: [{ key: "ArrowRight" }],
  },
  {
    id: "wave.zoom_in",
    group: "wave",
    label: "keys.zoom_in",
    defaults: [{ key: "=" }, { key: "+" }],
  },
  {
    id: "wave.zoom_out",
    group: "wave",
    label: "keys.zoom_out",
    defaults: [{ key: "-" }, { key: "_" }],
  },
  {
    id: "wave.back",
    group: "wave",
    label: "keys.back",
    defaults: [{ key: "Backspace" }],
  },
  {
    id: "wave.live",
    group: "wave",
    label: "keys.live",
    defaults: [{ key: "End" }],
  },
  {
    id: "wave.view_wave",
    group: "wave",
    label: "keys.kind_wave",
    defaults: [{ key: "w", anyShift: true }, { key: "," }],
  },
  {
    id: "wave.view_spectra",
    group: "wave",
    label: "keys.kind_spectra",
    defaults: [{ key: "." }],
  },
  {
    id: "wave.view_spectrogram",
    group: "wave",
    label: "keys.kind_spectrogram",
    defaults: [{ key: "g", anyShift: true }, { key: "/" }],
  },
  {
    id: "wave.view_particle",
    group: "wave",
    label: "keys.kind_particle",
    defaults: [{ key: "o", anyShift: true }, { key: ";" }],
  },
  {
    id: "wave.filter",
    group: "wave",
    label: "keys.filter",
    defaults: [{ key: "f", anyShift: true }],
  },
  {
    id: "wave.pick_p",
    group: "wave",
    label: "keys.pick_p",
    defaults: [{ key: "p", anyShift: true }],
  },
  {
    id: "wave.pick_s",
    group: "wave",
    label: "keys.pick_s",
    defaults: [{ key: "s", anyShift: true }],
  },
  {
    id: "wave.polarity_up",
    group: "wave",
    label: "keys.polarity_up",
    defaults: [{ key: "c", anyShift: true }],
  },
  {
    id: "wave.polarity_down",
    group: "wave",
    label: "keys.polarity_down",
    defaults: [{ key: "d", anyShift: true }],
  },
  {
    id: "wave.polarity_unknown",
    group: "wave",
    label: "keys.polarity_unknown",
    defaults: [{ key: "n", anyShift: true }],
  },
  {
    id: "wave.associate",
    group: "wave",
    label: "keys.associate",
    defaults: [{ key: "a", anyShift: true }],
  },
  {
    id: "wave.unassociate",
    group: "wave",
    label: "keys.unassociate",
    defaults: [{ key: "u", anyShift: true }],
  },
  {
    id: "wave.delete",
    group: "wave",
    label: "keys.delete",
    defaults: [{ key: "x", anyShift: true }, { key: "Delete" }],
  },
  {
    id: "wave.select_up",
    group: "wave",
    label: "keys.select_up",
    defaults: [{ key: "ArrowUp" }],
  },
  {
    id: "wave.select_down",
    group: "wave",
    label: "keys.select_down",
    defaults: [{ key: "ArrowDown" }],
  },
  {
    id: "wave.select_all",
    group: "wave",
    label: "keys.select_all",
    defaults: [{ key: "a", mod: true }],
  },
  // Helicorder
  {
    id: "heli.scroll_left",
    group: "helicorder",
    label: "keys.heli_scroll_left",
    defaults: [{ key: "ArrowLeft" }],
  },
  {
    id: "heli.scroll_right",
    group: "helicorder",
    label: "keys.heli_scroll_right",
    defaults: [{ key: "ArrowRight" }],
  },
  {
    id: "heli.now",
    group: "helicorder",
    label: "keys.heli_now",
    defaults: [{ key: "End" }],
  },
]

const BY_ID = new Map<BindingId, BindingDef>(BINDINGS.map((b) => [b.id, b]))

const IGNORED_KEYS = new Set([
  "Shift",
  "Control",
  "Meta",
  "Alt",
  "AltGraph",
  "CapsLock",
  "NumLock",
  "ScrollLock",
  "Dead",
  "Process",
  "Unidentified",
  "Escape",
])

function isAsciiLetter(ch: string): boolean {
  return ch.length === 1 && ((ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z"))
}

/** Normalises a recorded `KeyLike` into a `KeyCombo`, or `null` if modifier-only / Esc. */
export function recordCombo(event: KeyLike): KeyCombo | null {
  if (!event.key || IGNORED_KEYS.has(event.key)) {
    return null
  }
  const mod = event.metaKey || event.ctrlKey
  const alt = event.altKey
  let key = event.key
  let shift = event.shiftKey

  if (key === "Spacebar") {
    key = " "
  }
  if (isAsciiLetter(key)) {
    key = key.toLowerCase()
  } else if (key.length === 1 && key !== " " && !mod && !alt) {
    // Printable non-letter characters (`?`, `+`, `_`, `,`, `.`, `0`-`9`) already
    // encode shift in `event.key`, so drop `shift` for cross-layout stability.
    shift = false
  }

  const combo: KeyCombo = { key }
  if (mod) {
    combo.mod = true
  }
  if (shift) {
    combo.shift = true
  }
  if (alt) {
    combo.alt = true
  }
  return combo
}

/** True when `event` matches `combo`. */
export function matchesCombo(event: KeyLike, combo: KeyCombo): boolean {
  const mod = event.metaKey || event.ctrlKey
  if (Boolean(combo.mod) !== mod || Boolean(combo.alt) !== event.altKey) {
    return false
  }
  const evKey = event.key === "Spacebar" ? " " : event.key
  if (isAsciiLetter(combo.key)) {
    if (evKey.toLowerCase() !== combo.key) {
      return false
    }
    return combo.anyShift ? true : Boolean(combo.shift) === event.shiftKey
  }
  if (combo.key.length === 1 && combo.key !== " " && !combo.mod && !combo.alt) {
    return evKey === combo.key
  }
  return evKey === combo.key && Boolean(combo.shift) === event.shiftKey
}

/** Canonical equality between two combos (ignoring `anyShift`). */
export function sameCombo(a: KeyCombo, b: KeyCombo): boolean {
  return (
    a.key === b.key &&
    Boolean(a.mod) === Boolean(b.mod) &&
    Boolean(a.shift) === Boolean(b.shift) &&
    Boolean(a.alt) === Boolean(b.alt)
  )
}

/** Effective combos for `id`: the user's override if set, else its built-in defaults. */
export function activeCombos(
  id: BindingId,
  overrides: KeybindingOverrides = {}
): KeyCombo[] {
  const custom = overrides[id]
  if (custom) {
    return [custom]
  }
  return BY_ID.get(id)?.defaults ?? []
}

/** True when `event` triggers `id` under `overrides`. */
export function matchesBinding(
  id: BindingId,
  event: KeyLike,
  overrides: KeybindingOverrides = {}
): boolean {
  return activeCombos(id, overrides).some((combo) => matchesCombo(event, combo))
}

/** Whether `id` has a custom override that differs from its primary default. */
export function isCustomised(
  id: BindingId,
  overrides: KeybindingOverrides
): boolean {
  return overrides[id] !== undefined
}

/**
 * Returns the conflicting `BindingDef` if assigning `combo` to `id` collides
 * with another active binding in an overlapping scope (`global` collides with
 * every scope; pane scopes collide with `global` and themselves).
 */
export function findConflict(
  id: BindingId,
  combo: KeyCombo,
  overrides: KeybindingOverrides
): BindingDef | null {
  const target = BY_ID.get(id)
  if (!target) {
    return null
  }
  for (const def of BINDINGS) {
    if (def.id === id) {
      continue
    }
    const overlaps =
      target.group === "global" ||
      def.group === "global" ||
      target.group === def.group
    if (!overlaps) {
      continue
    }
    const combos = activeCombos(def.id, overrides)
    if (combos.some((c) => sameCombo(c, combo))) {
      return def
    }
  }
  return null
}

/** Display keycap tokens (`["Shift", "Mod", "Z"]`, `["←"]`, etc.) for a combo. */
export function comboCaps(combo: KeyCombo): string[] {
  const caps: string[] = []
  if (combo.shift) {
    caps.push("Shift")
  }
  if (combo.alt) {
    caps.push("Alt")
  }
  if (combo.mod) {
    caps.push("Mod")
  }
  caps.push(displayKeyToken(combo.key))
  return caps
}

function displayKeyToken(key: string): string {
  switch (key) {
    case "ArrowLeft":
      return "←"
    case "ArrowRight":
      return "→"
    case "ArrowUp":
      return "↑"
    case "ArrowDown":
      return "↓"
    case " ":
      return "Space"
    case "Escape":
      return "Esc"
    default:
      return isAsciiLetter(key) ? key.toUpperCase() : key
  }
}

/** Compact single-string label for tooltips (e.g. `⌘G`, `Ctrl+G`, `⇧⌘Z`). */
export function formatCombo(combo: KeyCombo, mac: boolean): string {
  const tokens = comboCaps(combo).map((cap) => keyCap(cap, mac))
  return mac ? tokens.join("") : tokens.join("+")
}

/** Compact label for the active primary binding of `id`. */
export function formatBinding(
  id: BindingId,
  mac: boolean,
  overrides: KeybindingOverrides = {}
): string {
  const primary = activeCombos(id, overrides)[0]
  return primary ? formatCombo(primary, mac) : ""
}

// ---------------------------------------------------------------------------
// Reactive localStorage store

type Store = Pick<Storage, "getItem" | "setItem" | "removeItem">

function browserStorage(): Store | null {
  try {
    return localStorage
  } catch {
    return null
  }
}

function isValidCombo(value: unknown): value is KeyCombo {
  if (!value || typeof value !== "object") {
    return false
  }
  const obj = value as Record<string, unknown>
  if (typeof obj.key !== "string" || obj.key.length === 0) {
    return false
  }
  if (IGNORED_KEYS.has(obj.key)) {
    return false
  }
  if (obj.mod !== undefined && typeof obj.mod !== "boolean") {
    return false
  }
  if (obj.shift !== undefined && typeof obj.shift !== "boolean") {
    return false
  }
  if (obj.alt !== undefined && typeof obj.alt !== "boolean") {
    return false
  }
  return true
}

export function readKeybindingOverrides(
  storage: Store | null = browserStorage()
): KeybindingOverrides {
  if (!storage) {
    return {}
  }
  try {
    const raw = storage.getItem(KEYBINDINGS_STORAGE_KEY)
    if (!raw) {
      return {}
    }
    const parsed: unknown = JSON.parse(raw)
    if (!parsed || typeof parsed !== "object") {
      return {}
    }
    const out: KeybindingOverrides = {}
    for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
      if (BY_ID.has(k as BindingId) && isValidCombo(v)) {
        const clean: KeyCombo = { key: v.key }
        if (v.mod) {
          clean.mod = true
        }
        if (v.shift) {
          clean.shift = true
        }
        if (v.alt) {
          clean.alt = true
        }
        out[k as BindingId] = clean
      }
    }
    return out
  } catch {
    return {}
  }
}

export function writeKeybindingOverrides(
  overrides: KeybindingOverrides,
  storage: Store | null = browserStorage()
): void {
  if (!storage) {
    return
  }
  try {
    if (Object.keys(overrides).length === 0) {
      storage.removeItem(KEYBINDINGS_STORAGE_KEY)
    } else {
      storage.setItem(KEYBINDINGS_STORAGE_KEY, JSON.stringify(overrides))
    }
  } catch {
    // Private/restricted storage keeps in-memory state.
  }
}

let cachedOverrides: KeybindingOverrides = readKeybindingOverrides()
const listeners = new Set<() => void>()

function emit(): void {
  for (const fn of listeners) {
    fn()
  }
}

if (typeof window !== "undefined") {
  window.addEventListener("storage", (ev) => {
    if (ev.key === KEYBINDINGS_STORAGE_KEY || ev.key === null) {
      cachedOverrides = readKeybindingOverrides()
      emit()
    }
  })
}

export function getKeybindingOverrides(): KeybindingOverrides {
  return cachedOverrides
}

/**
 * Sets a custom binding for `id`. If `combo` equals the primary default and the
 * action only has one default (or matches the first default), we clear the
 * override when it's identical to the sole default so reset state stays clean.
 */
export function setKeybinding(id: BindingId, combo: KeyCombo): void {
  const def = BY_ID.get(id)
  const next: KeybindingOverrides = { ...cachedOverrides }
  if (def && def.defaults.length === 1 && sameCombo(def.defaults[0], combo)) {
    delete next[id]
  } else {
    next[id] = combo
  }
  cachedOverrides = next
  writeKeybindingOverrides(next)
  emit()
}

export function resetKeybinding(id: BindingId): void {
  if (!(id in cachedOverrides)) {
    return
  }
  const next: KeybindingOverrides = { ...cachedOverrides }
  delete next[id]
  cachedOverrides = next
  writeKeybindingOverrides(next)
  emit()
}

export function resetAllKeybindings(): void {
  if (Object.keys(cachedOverrides).length === 0) {
    return
  }
  cachedOverrides = {}
  writeKeybindingOverrides(cachedOverrides)
  emit()
}

export function subscribeKeybindings(listener: () => void): () => void {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

export function useKeybindings(): KeybindingOverrides {
  return useSyncExternalStore(
    subscribeKeybindings,
    getKeybindingOverrides,
    getKeybindingOverrides
  )
}
