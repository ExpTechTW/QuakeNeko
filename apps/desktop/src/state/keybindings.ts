import { useSyncExternalStore } from "react"

import type { ConfigView, EngineClient } from "@/engine/client.ts"
import { reportToEngine } from "@/engine/report.ts"
import { configActions, configMirror, type ConfigMirror } from "./config.ts"
import type { KeyLike, ShortcutGroup } from "./keys.ts"
import { keyCap } from "./keys.ts"
import { fromSection, toSection, type StoreShape } from "./sections.ts"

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
// The `keybindings` section of the engine's store (docs/STATE.md P18)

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

/**
 * `raw` (binding id → combo) without unknown ids and invalid combinations,
 * each combo reduced to its key and the modifiers that are on (format 4.11:
 * the app validates the section when it loads it).
 */
export function cleanOverrides(raw: unknown): KeybindingOverrides {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    return {}
  }
  const out: KeybindingOverrides = {}
  for (const [k, v] of Object.entries(raw as Record<string, unknown>)) {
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
}

const pageOverrides = new WeakMap<object, KeybindingOverrides>()

/**
 * The section's overrides as the page uses them (`cleanOverrides`). Cached
 * per section object, so the map keeps its identity until the section
 * changes.
 */
export function overridesOf(section: ConfigView["keybindings"]): KeybindingOverrides {
  const cached = pageOverrides.get(section)
  if (cached) {
    return cached
  }
  const page = fromSection(
    "keybindings",
    section as Partial<StoreShape<"keybindings">>
  )
  const out = cleanOverrides(page.overrides)
  pageOverrides.set(section, out)
  return out
}

/** The overrides every window uses now: the latest view of `mirror`. */
export function getKeybindingOverrides(
  mirror: ConfigMirror = configMirror
): KeybindingOverrides {
  return overridesOf(mirror.getState().view.keybindings)
}

/** The overrides; re-renders when another window changes them too. */
export function useKeybindings(
  mirror: ConfigMirror = configMirror
): KeybindingOverrides {
  const read = () => getKeybindingOverrides(mirror)
  return useSyncExternalStore(mirror.subscribe, read, read)
}

/**
 * `overrides` with `combo` for `id`. A combo equal to the sole default
 * clears the override, so the reset state stays clean.
 */
export function withKeybinding(
  overrides: KeybindingOverrides,
  id: BindingId,
  combo: KeyCombo
): KeybindingOverrides {
  const def = BY_ID.get(id)
  const next: KeybindingOverrides = { ...overrides }
  if (def && def.defaults.length === 1 && sameCombo(def.defaults[0], combo)) {
    delete next[id]
  } else {
    next[id] = combo
  }
  return next
}

/** Changes the overrides in the store; every window gets them back. */
export interface KeybindingActions {
  set(id: BindingId, combo: KeyCombo): Promise<void>
  reset(id: BindingId): Promise<void>
  resetAll(): Promise<void>
}

export function keybindingActions(
  engine: EngineClient,
  mirror: ConfigMirror = configMirror
): KeybindingActions {
  const config = configActions(engine, mirror)
  const store = (next: KeybindingOverrides): Promise<void> =>
    config
      .set("keybindings", {
        overrides: toSection("keybindings", { overrides: next }).overrides ?? {},
      })
      .then(
        () => undefined,
        (error: unknown) => {
          reportToEngine("error", `keybindings: ${String(error)}`)
        }
      )
  return {
    set: (id, combo) => {
      const current = getKeybindingOverrides(mirror)
      const next = withKeybinding(current, id, combo)
      return sameOverrides(current, next) ? Promise.resolve() : store(next)
    },
    reset: (id) => {
      const current = getKeybindingOverrides(mirror)
      if (!(id in current)) {
        return Promise.resolve()
      }
      const next: KeybindingOverrides = { ...current }
      delete next[id]
      return store(next)
    },
    resetAll: () =>
      Object.keys(getKeybindingOverrides(mirror)).length === 0
        ? Promise.resolve()
        : store({}),
  }
}

function sameOverrides(a: KeybindingOverrides, b: KeybindingOverrides): boolean {
  const ids = Object.keys(a) as BindingId[]
  return (
    ids.length === Object.keys(b).length &&
    ids.every((id) => {
      const x = a[id]
      const y = b[id]
      return x !== undefined && y !== undefined && sameCombo(x, y)
    })
  )
}
