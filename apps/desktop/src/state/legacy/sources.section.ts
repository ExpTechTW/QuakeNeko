import { normalizeSource, type DataSourceConfig } from "@/engine/sources.ts"
import type { KeyValueStore } from "../workspace.ts"
import type { LegacySection } from "./index.ts"

/** The source list the page kept before the engine did (docs/STATE.md P9). */
export const SOURCES_STORAGE_KEY = "qn.sources.v1"

/** The ids the engine accepts (docs/SETTINGS_FORMAT.md, `sources`). */
const ID_CHARS = /[^A-Za-z0-9._-]/g
const ID_MAX = 64
const NAME_MAX = 100

/** `id` as the engine accepts it, or `fallback` when nothing is left. */
function storedId(id: string, fallback: string): string {
  const clean = id.replace(ID_CHARS, "-").slice(0, ID_MAX)
  return clean === "" ? fallback : clean
}

function storedName(name: string): string {
  const chars = Array.from(name)
  return chars.length > NAME_MAX ? chars.slice(0, NAME_MAX).join("") : name
}

/**
 * The sources of `qn.sources.v1`, read as the page used to read them and
 * shaped so the engine accepts the whole list: ids within the id rules and
 * unique, names of at most 100 characters. Entries without an endpoint are
 * dropped. Null when the key is missing, unreadable or holds no source; the
 * engine then keeps its defaults. The engine adds back a missing built-in.
 */
export function legacySources(
  storage: KeyValueStore | null
): DataSourceConfig[] | null {
  let parsed: unknown
  try {
    const text = storage?.getItem(SOURCES_STORAGE_KEY)
    if (!text) {
      return null
    }
    parsed = JSON.parse(text)
  } catch {
    return null
  }
  if (!Array.isArray(parsed)) {
    return null
  }
  const seen = new Set<string>()
  const out: DataSourceConfig[] = []
  parsed.forEach((item: unknown, i) => {
    if (!item || typeof item !== "object") {
      return
    }
    const fallback = `src-${i + 1}`
    const norm = normalizeSource(item as Partial<DataSourceConfig>, fallback)
    if (!norm) {
      return
    }
    let id = storedId(norm.id, fallback)
    if (seen.has(id)) {
      const suffix = `-${i + 1}`
      id = `${id.slice(0, ID_MAX - suffix.length)}${suffix}`
    }
    if (seen.has(id)) {
      return
    }
    seen.add(id)
    out.push({ ...norm, id, name: storedName(norm.name) })
  })
  return out.length > 0 ? out : null
}

/** `qn.sources.v1` → the `sources` section (docs/STATE.md P9). */
const section: LegacySection = {
  section: "sources",
  keys: [SOURCES_STORAGE_KEY],
  collect: (storage) => {
    const sources = legacySources(storage)
    return sources ? { sources } : {}
  },
}

export default section
