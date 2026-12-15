import type { ConfigView, EngineClient, SectionName } from "@/engine/client.ts"
import { reportToEngine } from "@/engine/report.ts"
import { configActions, configMirror, type ConfigMirror } from "../config.ts"
import type { NoticeHub } from "../hub.ts"
import type { KeyValueStore } from "../workspace.ts"

/**
 * The one-time import of settings from `localStorage` into the engine's
 * store (docs/STATE.md 3.4). Each phase that moves a section adds one
 * `<section>.section.ts` file here, whose default export is a
 * `LegacySection`; this module finds them, so no shared list is edited.
 */

/** One `*.section.ts`: reads the legacy keys of a section. */
export interface LegacySection {
  section: SectionName
  /**
   * The section's data in its stored shape (snake_case, see `sections.ts`),
   * read with the existing readers. Missing keys give the defaults.
   */
  collect(storage: KeyValueStore | null): Record<string, unknown>
}

/** Modules as `import.meta.glob` gives them, keyed by path. */
export type LegacyModules = Record<string, { default?: unknown }>

function isLegacySection(value: unknown): value is LegacySection {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as LegacySection).section === "string" &&
    typeof (value as LegacySection).collect === "function"
  )
}

/**
 * The default export of each module, in path order. A module without a
 * `LegacySection` default export, or two files for one section, are
 * programmer errors.
 */
export function legacySectionsOf(modules: LegacyModules): LegacySection[] {
  const seen = new Set<SectionName>()
  return Object.keys(modules)
    .sort()
    .map((path) => {
      const entry = modules[path]?.default
      if (!isLegacySection(entry)) {
        throw new Error(`${path}: the default export is not a LegacySection`)
      }
      if (seen.has(entry.section)) {
        throw new Error(`${path}: a second file for "${entry.section}"`)
      }
      seen.add(entry.section)
      return entry
    })
}

/** Every section this build imports. */
export const LEGACY_SECTIONS: readonly LegacySection[] = legacySectionsOf(
  import.meta.glob<{ default?: unknown }>("./*.section.ts", { eager: true })
)

/**
 * What to send for `view`: the sections it still waits for that `sections`
 * know, read from `storage`. Empty when there is nothing to import.
 */
export function legacyImportOf(
  view: ConfigView,
  sections: readonly LegacySection[],
  storage: KeyValueStore | null
): { section: SectionName; data: Record<string, unknown> }[] {
  const pending = new Set(view.legacy_pending)
  return sections
    .filter((entry) => pending.has(entry.section))
    .map((entry) => ({ section: entry.section, data: entry.collect(storage) }))
}

function browserStorage(): KeyValueStore | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage
  } catch {
    return null
  }
}

/** Engines this webview has sent its import to. */
const imported = new WeakSet<EngineClient>()

/**
 * Sends one `import_legacy` on the first `config` notice that waits for a
 * section this build knows. The engine keeps the first import of each
 * section and ignores later ones, from any window. A failed import is tried
 * again on the next notice.
 */
export function connectLegacyImport(
  hub: NoticeHub,
  sections: readonly LegacySection[] = LEGACY_SECTIONS,
  storage: () => KeyValueStore | null = browserStorage,
  mirror: ConfigMirror = configMirror
): () => void {
  const engine = hub.engine
  return hub.listen((notice) => {
    if (notice.type !== "config" || imported.has(engine)) {
      return
    }
    const batch = legacyImportOf(notice.config, sections, storage())
    if (batch.length === 0) {
      return
    }
    imported.add(engine)
    configActions(engine, mirror)
      .importLegacy(batch)
      .catch((error: unknown) => {
        imported.delete(engine)
        reportToEngine("error", `legacy import: ${String(error)}`)
      })
  })
}
