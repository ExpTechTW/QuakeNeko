import type { RowKind } from "@/engine/client.ts"
import {
  matchesBinding,
  type BindingId,
  type KeybindingOverrides,
} from "@/state/keybindings.ts"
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

const WAVE_BINDING_MAP: readonly [BindingId, WaveKeyAction][] = [
  ["wave.select_all", { kind: "select_all" }],
  ["wave.pan_left", { kind: "pan", fraction: -0.2 }],
  ["wave.pan_right", { kind: "pan", fraction: 0.2 }],
  ["wave.zoom_in", { kind: "zoom", factor: 0.5 }],
  ["wave.zoom_out", { kind: "zoom", factor: 2 }],
  ["wave.back", { kind: "back" }],
  ["wave.live", { kind: "live" }],
  ["wave.select_up", { kind: "select", step: -1 }],
  ["wave.select_down", { kind: "select", step: 1 }],
  ["wave.view_wave", { kind: "view", rowKind: "wave" }],
  ["wave.view_spectra", { kind: "view", rowKind: "spectra" }],
  ["wave.view_spectrogram", { kind: "view", rowKind: "spectrogram" }],
  ["wave.view_particle", { kind: "view", rowKind: "particle_motion" }],
  ["wave.filter", { kind: "filter" }],
  ["wave.pick_p", { kind: "place", phase: "P" }],
  ["wave.pick_s", { kind: "place", phase: "S" }],
  ["wave.associate", { kind: "associate" }],
  ["wave.unassociate", { kind: "unassociate" }],
  ["wave.polarity_up", { kind: "polarity", polarity: "Up" }],
  ["wave.polarity_down", { kind: "polarity", polarity: "Down" }],
  ["wave.polarity_unknown", { kind: "polarity", polarity: "Unknown" }],
  ["wave.delete", { kind: "delete" }],
]

/**
 * The wave action a key event stands for, or null when the wave pane does not
 * use it. `Esc` is always the escape chain, whatever modifiers are held (an
 * `⌥`-drag pan holds `⌥` while it runs).
 */
export function waveKeyAction(
  event: KeyLike,
  overrides: KeybindingOverrides = {}
): WaveKeyAction | null {
  if (event.key === "Escape") {
    return { kind: "escape" }
  }
  for (const [id, action] of WAVE_BINDING_MAP) {
    if (matchesBinding(id, event, overrides)) {
      return action
    }
  }
  if (event.metaKey || event.ctrlKey || event.altKey) {
    return null
  }
  if (event.key.length !== 1) {
    return null
  }
  switch (event.key) {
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
  if (event.key >= "0" && event.key <= "4") {
    return { kind: "weight", weight: Number(event.key) }
  }
  return null
}
