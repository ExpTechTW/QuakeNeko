import { cleanOverrides, type KeybindingOverrides } from "../keybindings.ts"
import { toSection } from "../sections.ts"
import type { KeyValueStore } from "../workspace.ts"
import type { LegacySection } from "./index.ts"

/** Where the page kept its shortcut overrides before the engine's store (docs/STATE.md P18). */
export const KEYBINDINGS_STORAGE_KEY = "qn.keybindings.v1"

/**
 * The saved overrides, without unknown ids and invalid combinations; none
 * when nothing was saved or it is broken.
 */
export function readKeybindingOverrides(
  storage: KeyValueStore | null
): KeybindingOverrides {
  try {
    const raw = storage?.getItem(KEYBINDINGS_STORAGE_KEY)
    return raw ? cleanOverrides(JSON.parse(raw)) : {}
  } catch {
    return {}
  }
}

/** `qn.keybindings.v1` → the `keybindings` section. */
const section: LegacySection = {
  section: "keybindings",
  keys: [KEYBINDINGS_STORAGE_KEY],
  collect: (storage: KeyValueStore | null) =>
    toSection("keybindings", { overrides: readKeybindingOverrides(storage) }),
}

export default section
