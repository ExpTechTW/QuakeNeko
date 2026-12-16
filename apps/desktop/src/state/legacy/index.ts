import type { ConfigView, EngineClient, SectionName } from "@/engine/client.ts"
import { reportToEngine } from "@/engine/report.ts"
import { configActions, configMirror, type ConfigMirror } from "../config.ts"
import type { NoticeHub } from "../hub.ts"
import type { KeyValueStore } from "../workspace.ts"
import { legacyStorage, type LegacyStore } from "./storage.ts"

/**
 * The one-time import of settings from `localStorage` into the engine's
 * store (docs/STATE.md 3.4). Each phase that moves a section adds one
 * `<section>.section.ts` file here, whose default export is a
 * `LegacySection`; this module finds them, so no shared list is edited.
 *
 * Once the engine has stored a section, the page deletes its keys
 * (decision C7, P21): never before the engine's view says so, so a failed
 * import keeps them for the next try.
 */

/** One `*.section.ts`: reads the legacy keys of a section. */
export interface LegacySection {
  section: SectionName
  /**
   * The `localStorage` keys `collect` reads. They are deleted together with
   * those of every section that shares one of them (seven read
   * `qn.workspace.v2`), once the engine has stored all those sections.
   */
  keys: readonly string[]
  /**
   * The section's data in its stored shape (snake_case, see `sections.ts`),
   * read with the existing readers. Missing keys give the defaults.
   */
  collect(storage: KeyValueStore | null): Record<string, unknown>
  /**
   * False while the section still needs its keys after the import (the
   * row inference of `subscriptions`). Missing means it never does.
   */
  settled?(storage: KeyValueStore | null): boolean
}

/** Modules as `import.meta.glob` gives them, keyed by path. */
export type LegacyModules = Record<string, { default?: unknown }>

function isLegacySection(value: unknown): value is LegacySection {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as LegacySection).section === "string" &&
    Array.isArray((value as LegacySection).keys) &&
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

/**
 * `sections` in groups that share keys: a section with no key in common
 * with another is a group of its own.
 */
function keyGroups(sections: readonly LegacySection[]): LegacySection[][] {
  const groups: LegacySection[][] = []
  const left = new Set(sections)
  for (const first of sections) {
    if (!left.has(first)) {
      continue
    }
    left.delete(first)
    const group = [first]
    const keys = new Set(first.keys)
    for (let grew = true; grew;) {
      grew = false
      for (const entry of left) {
        if (entry.keys.some((key) => keys.has(key))) {
          left.delete(entry)
          group.push(entry)
          entry.keys.forEach((key) => keys.add(key))
          grew = true
        }
      }
    }
    groups.push(group)
  }
  return groups
}

/**
 * The keys that may be deleted after `view` (decision C7): those of each
 * group of sections that share keys, once `view` waits for none of the
 * group's sections and each of them is settled. Sorted. None while the
 * store is in memory (`store_durable` false): the import dies with the
 * process, and the next start must find the keys again.
 */
export function importedKeysOf(
  view: ConfigView,
  sections: readonly LegacySection[],
  storage: KeyValueStore | null
): string[] {
  if (view.store_durable !== true) {
    return []
  }
  const pending = new Set(view.legacy_pending)
  const keys = new Set<string>()
  for (const group of keyGroups(sections)) {
    const done = group.every(
      (entry) =>
        !pending.has(entry.section) && (entry.settled?.(storage) ?? true)
    )
    if (done) {
      group.forEach((entry) => entry.keys.forEach((key) => keys.add(key)))
    }
  }
  return [...keys].sort()
}

/**
 * Deletes from `storage` the keys `importedKeysOf` allows after `view`,
 * and returns the ones it held. A storage that refuses keeps the key for
 * the next view.
 */
export function dropImportedKeys(
  view: ConfigView,
  sections: readonly LegacySection[],
  storage: LegacyStore | null
): string[] {
  if (!storage) {
    return []
  }
  const dropped: string[] = []
  for (const key of importedKeysOf(view, sections, storage)) {
    try {
      if (storage.getItem(key) !== null) {
        storage.removeItem(key)
        dropped.push(key)
      }
    } catch {
      // Blocked storage: tried again on the next view.
    }
  }
  return dropped
}

/** Engines this webview has sent its import to. */
const imported = new WeakSet<EngineClient>()

/**
 * Sends one `import_legacy` on the first `config` notice that waits for a
 * section this build knows. The engine keeps the first import of each
 * section and ignores later ones, from any window. A failed import is tried
 * again on the next notice.
 *
 * Every `config` notice, and the reply to the import, is the engine's word
 * on what it stored: the keys of the stored sections go then
 * (`dropImportedKeys`), whichever window imported them.
 */
export function connectLegacyImport(
  hub: NoticeHub,
  sections: readonly LegacySection[] = LEGACY_SECTIONS,
  storage: () => LegacyStore | null = legacyStorage,
  mirror: ConfigMirror = configMirror
): () => void {
  const engine = hub.engine
  return hub.listen((notice) => {
    if (notice.type !== "config") {
      return
    }
    const store = storage()
    dropImportedKeys(notice.config, sections, store)
    if (imported.has(engine)) {
      return
    }
    const batch = legacyImportOf(notice.config, sections, store)
    if (batch.length === 0) {
      return
    }
    imported.add(engine)
    configActions(engine, mirror)
      .importLegacy(batch)
      .then((view) => {
        dropImportedKeys(view, sections, storage())
      })
      .catch((error: unknown) => {
        imported.delete(engine)
        reportToEngine("error", `legacy import: ${String(error)}`)
      })
  })
}
