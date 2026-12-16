import { toSection, type WorkspaceLayout } from "../sections.ts"
import { readLayout, type KeyValueStore } from "../workspace.ts"
import type { LegacySection } from "./index.ts"
import { readLegacyWorkspace, WORKSPACE_STORAGE_KEY } from "./storage.ts"

/**
 * The main window's layout as `qn.workspace.v2` kept it, read with the
 * page's own field checks; null when nothing was saved or it is broken.
 * The dead `top` slice and the parts that went to `general`, `locate`,
 * `display`, `channel_prefs` and `map` are left out.
 */
export function readLegacyLayout(
  storage: KeyValueStore | null
): WorkspaceLayout | null {
  const raw = readLegacyWorkspace(storage)
  return raw === null ? null : readLayout(raw)
}

/** `qn.workspace.v2` → the `workspace` section (docs/STATE.md P18, format 4.12). */
const section: LegacySection = {
  section: "workspace",
  keys: [WORKSPACE_STORAGE_KEY],
  collect: (storage: KeyValueStore | null) => ({
    ...toSection("workspace", readLegacyLayout(storage) ?? readLayout(null)),
  }),
}

export default section
