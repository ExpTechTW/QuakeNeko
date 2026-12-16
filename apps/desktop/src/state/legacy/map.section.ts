import { toSection } from "../sections.ts"
import type { KeyValueStore, MapBase, MapState } from "../workspace.ts"
import type { LegacySection } from "./index.ts"
import { readLegacyWorkspace, WORKSPACE_STORAGE_KEY } from "./storage.ts"

/** The map toggles for an empty storage: the store's defaults (format 4.10). */
export const DEFAULT_MAP: MapState = {
  base: "standard",
  showCatalog: true,
  showLabels: true,
  showCircles: true,
}

const BASES: readonly MapBase[] = ["standard", "terrain", "streets"]

/** The `map` slice of `qn.workspace.v2`, each field falling back on its own. */
export function readMap(value: unknown): MapState {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return DEFAULT_MAP
  }
  const raw = value as Record<string, unknown>
  const flag = (key: "showCatalog" | "showLabels" | "showCircles") =>
    typeof raw[key] === "boolean" ? raw[key] : DEFAULT_MAP[key]
  return {
    base: BASES.includes(raw.base as MapBase)
      ? (raw.base as MapBase)
      : DEFAULT_MAP.base,
    showCatalog: flag("showCatalog"),
    showLabels: flag("showLabels"),
    showCircles: flag("showCircles"),
  }
}

/** `qn.workspace.v2` → the `map` section (docs/STATE.md P18). */
const section: LegacySection = {
  section: "map",
  keys: [WORKSPACE_STORAGE_KEY],
  collect: (storage: KeyValueStore | null) =>
    toSection("map", readMap(readLegacyWorkspace(storage)?.map)),
}

export default section
