import type { KeyValueStore } from "../workspace.ts"
import type { LegacySection } from "./index.ts"

/**
 * The history picker's choices the manual window saved before the engine
 * kept them (docs/STATE.md P13): `<source id>|<NET.STA>` keys, and the
 * picker mode.
 */
export const HISTORY_SELECTION_KEY = "qn.history.selection.v1"
export const PICKER_MODE_KEY = "qn.history.pickerMode.v2"

function read(storage: KeyValueStore | null, key: string): string | null {
  try {
    return storage?.getItem(key) ?? null
  } catch {
    return null
  }
}

/**
 * True for a key the engine accepts: a source id, `|`, and `NET.STA`
 * without spaces. A key the engine would refuse would refuse the whole
 * section.
 */
export function isHistoryKey(key: string): boolean {
  const bar = key.indexOf("|")
  if (bar <= 0) {
    return false
  }
  const station = key.slice(bar + 1)
  if (/\s/.test(station)) {
    return false
  }
  const dot = station.indexOf(".")
  const sta = station.slice(dot + 1)
  return dot > 0 && sta !== "" && !sta.includes(".")
}

/** The saved keys the engine accepts, de-duplicated, in saved order. */
export function readHistorySelection(storage: KeyValueStore | null): string[] {
  const raw = read(storage, HISTORY_SELECTION_KEY)
  if (raw === null) {
    return []
  }
  let parsed: unknown
  try {
    parsed = JSON.parse(raw)
  } catch {
    return []
  }
  if (!Array.isArray(parsed)) {
    return []
  }
  const keys = new Set<string>()
  for (const item of parsed) {
    if (typeof item === "string" && isHistoryKey(item)) {
      keys.add(item)
    }
  }
  return [...keys]
}

/**
 * `qn.history.selection.v1` and `qn.history.pickerMode.v2` → the `stations`
 * section. The engine drops keys whose source does not exist.
 */
const section: LegacySection = {
  section: "stations",
  keys: [HISTORY_SELECTION_KEY, PICKER_MODE_KEY],
  collect: (storage) => ({
    history_selection: readHistorySelection(storage),
    picker_mode: read(storage, PICKER_MODE_KEY) === "list" ? "list" : "map",
    favourites: [],
  }),
}

export default section
