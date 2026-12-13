import type { RowKind } from "@/engine/client.ts"
import type { KeyLike } from "@/state/keys.ts"
import type { Phase } from "@/state/workspace.ts"

/** What a wave-pane key means (docs/DESIGN.md, "Keyboard", wave rows). */
export type WaveKeyAction =
  | { kind: "escape" }
  | { kind: "pan"; fraction: number }
  | { kind: "zoom"; factor: number }
  | { kind: "back" }
  | { kind: "live" }
  | { kind: "view"; rowKind: RowKind }
  | { kind: "filter" }
  | { kind: "place"; phase: Phase }
  | { kind: "polarity"; polarity: "Up" | "Down" | "Unknown" }
  | { kind: "weight"; weight: number }
  | { kind: "delete" }
  | { kind: "associate" }
  | { kind: "unassociate" }
  | { kind: "nudge"; deltaS: number }
  | { kind: "select"; step: -1 | 1 }
  | { kind: "select_all" }

/** Swarm's view keys. `S` is pick-S, so spectra is `.`. */
const VIEW_KEYS: Record<string, RowKind> = {
  w: "wave",
  ",": "wave",
  ".": "spectra",
  g: "spectrogram",
  "/": "spectrogram",
  o: "particle_motion",
  ";": "particle_motion",
}

/**
 * The wave action a key event stands for, or null when the wave pane does not
 * use it. `Esc` is always the escape chain, whatever modifiers are held (an
 * `⌥`-drag pan holds `⌥` while it runs). `⌘` is Cmd or Ctrl; with it only `⌘A`
 * is a wave key. Other keys with `⌥` are left alone.
 */
export function waveKeyAction(event: KeyLike): WaveKeyAction | null {
  if (event.key === "Escape") {
    return { kind: "escape" }
  }
  if (event.metaKey || event.ctrlKey) {
    return event.key.toLowerCase() === "a" && !event.shiftKey && !event.altKey
      ? { kind: "select_all" }
      : null
  }
  if (event.altKey) {
    return null
  }
  switch (event.key) {
    case "ArrowLeft":
      return { kind: "pan", fraction: -0.2 }
    case "ArrowRight":
      return { kind: "pan", fraction: 0.2 }
    case "=":
    case "+":
      return { kind: "zoom", factor: 0.5 }
    case "-":
    case "_":
      return { kind: "zoom", factor: 2 }
    case "Backspace":
      return { kind: "back" }
    case "End":
      return { kind: "live" }
    case "ArrowUp":
      return { kind: "select", step: -1 }
    case "ArrowDown":
      return { kind: "select", step: 1 }
    case "Delete":
      return { kind: "delete" }
    default:
      break
  }
  if (event.key.length !== 1) {
    return null
  }
  const key = event.key.toLowerCase()
  const view = VIEW_KEYS[key]
  if (view) {
    return { kind: "view", rowKind: view }
  }
  switch (key) {
    case "f":
      return { kind: "filter" }
    case "p":
      return { kind: "place", phase: "P" }
    case "s":
      return { kind: "place", phase: "S" }
    case "a":
      return { kind: "associate" }
    case "u":
      return { kind: "unassociate" }
    // `U` is unassociate now (docs/DESIGN.md, "Workspace"), so polarity up
    // is `C`, the compression of HYPO71's C/D.
    case "c":
      return { kind: "polarity", polarity: "Up" }
    case "d":
      return { kind: "polarity", polarity: "Down" }
    case "n":
      return { kind: "polarity", polarity: "Unknown" }
    case "x":
      return { kind: "delete" }
    case "[":
      return { kind: "nudge", deltaS: -0.05 }
    case "]":
      return { kind: "nudge", deltaS: 0.05 }
    case "{":
      return { kind: "nudge", deltaS: -0.2 }
    case "}":
      return { kind: "nudge", deltaS: 0.2 }
    default:
      break
  }
  if (key >= "0" && key <= "4") {
    return { kind: "weight", weight: Number(key) }
  }
  return null
}
