import { METHODS, MODELS } from "@/event/panel.ts"
import { toSection, type LocatePrefs } from "../sections.ts"
import type { KeyValueStore } from "../workspace.ts"
import type { LegacySection } from "./index.ts"
import {
  readLegacyPrefs,
  WORKSPACE_STORAGE_KEY,
  type LegacyPrefs,
} from "./storage.ts"

/** `locate` as the page read it from `qn.workspace.v2` before P12. */
export const DEFAULT_LOCATE: LocatePrefs = {
  method: "phasenet",
  model: "taiwan_h14_1d",
  stationTerms: true,
}

/**
 * The pick method, velocity model and station terms the page kept in
 * `qn.workspace.v2` (`prefs`), each falling back on its own. The page took
 * any non-empty text; the engine refuses a method or model it does not know
 * (format 4.7), which would refuse the whole section, so those fall back
 * too, as the engine's own port of this reader does.
 */
export function readLocatePrefs(prefs: LegacyPrefs): LocatePrefs {
  const known = (choices: readonly { value: string }[], value: unknown) =>
    typeof value === "string" && choices.some((item) => item.value === value)
  return {
    method: known(METHODS, prefs.method)
      ? (prefs.method as string)
      : DEFAULT_LOCATE.method,
    model: known(MODELS, prefs.model)
      ? (prefs.model as string)
      : DEFAULT_LOCATE.model,
    stationTerms:
      typeof prefs.stationTerms === "boolean"
        ? prefs.stationTerms
        : DEFAULT_LOCATE.stationTerms,
  }
}

/** `qn.workspace.v2` → the `locate` section (docs/STATE.md P12). */
const section: LegacySection = {
  section: "locate",
  keys: [WORKSPACE_STORAGE_KEY],
  collect: (storage: KeyValueStore | null) =>
    toSection("locate", readLocatePrefs(readLegacyPrefs(storage))),
}

export default section
