/**
 * The local drafts of Settings → Sources: the edit dialog's source and the
 * order of a drag in progress. The engine owns the saved list; a draft
 * becomes a `source_upsert` or a `source_move` when it is done.
 */

import type { ConfigSource } from "@/engine/client.ts"
import {
  normalizeSource,
  SOURCE_PRESETS,
  type DataSourceConfig,
  type SourceProtocol,
} from "@/engine/sources.ts"

let draftSeq = 1

/** A new source id, unique in this page, within the engine's id rules. */
export function nextSourceId(prefix: string): string {
  draftSeq += 1
  const slug = prefix.replace(/[^A-Za-z0-9._-]/g, "-").slice(0, 32) || "custom"
  return `src-${slug}-${Math.round(performance.now()).toString(36)}-${draftSeq}`
}

/** The dialog's first draft for a new source of `protocol`. */
export function emptyDraft(
  protocol: SourceProtocol = "seedlink"
): DataSourceConfig {
  return {
    id: nextSourceId("custom"),
    name: "",
    protocol,
    enabled: true,
    auto_connect: true,
    endpoint:
      protocol === "fdsn"
        ? "https://"
        : protocol === "seedlink"
          ? "127.0.0.1:18000"
          : "127.0.0.1:16022",
    fdsn: "",
    discover_taiwan: false,
    filter: "",
    poll_secs: protocol === "fdsn" ? 15 : 10,
    use_seedlink: protocol === "seedlink",
    use_fdsn: protocol === "fdsn",
  }
}

/** A new, enabled source from a preset, ready to save. */
export function presetSource(
  preset: (typeof SOURCE_PRESETS)[number]
): ConfigSource {
  const slug = preset.name
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "")
  return {
    ...preset,
    id: nextSourceId(slug || "preset"),
    enabled: true,
    auto_connect: true,
    use_seedlink: preset.protocol === "seedlink",
    use_fdsn: preset.protocol === "fdsn" || preset.fdsn.trim() !== "",
    streams: [],
  }
}

/** What a connection test checks: a change to any of these needs a new test. */
export function probeKey(src: DataSourceConfig): string {
  return [
    src.protocol,
    src.endpoint,
    src.fdsn,
    src.filter,
    src.discover_taiwan ? "1" : "0",
    src.use_seedlink ? "1" : "0",
    src.use_fdsn ? "1" : "0",
  ].join("|")
}

/**
 * Whether saving `draft` must pass a connection test first: a new source,
 * changed connection parameters, or an enabled source. `originalKey` is the
 * `probeKey` of the saved source the dialog opened with.
 */
export function needsProbe(
  draft: DataSourceConfig,
  isNew: boolean,
  originalKey: string | null
): boolean {
  return isNew || originalKey !== probeKey(draft) || draft.enabled
}

/**
 * The source to save from the dialog's `draft`: normalised, keeping the
 * streams of the saved source with its id (the dialog has no streams
 * field). Null when the draft has no endpoint.
 */
export function savedSource(
  draft: DataSourceConfig,
  saved: readonly ConfigSource[]
): ConfigSource | null {
  const norm = normalizeSource(draft, draft.id)
  if (!norm) {
    return null
  }
  const streams = saved.find((s) => s.id === norm.id)?.streams ?? []
  return { ...norm, streams: [...streams] }
}

/**
 * The enabled sources in display order: the drag's `order` while one is in
 * progress (ids it does not know keep their saved place after it), else the
 * saved order.
 */
export function enabledInOrder<T extends DataSourceConfig>(
  sources: readonly T[],
  order: readonly string[] | null
): T[] {
  const enabled = sources.filter((s) => s.enabled)
  if (order === null) {
    return enabled
  }
  const byId = new Map(enabled.map((s) => [s.id, s]))
  const ordered = order.flatMap((id) => {
    const source = byId.get(id)
    return source ? [source] : []
  })
  const known = new Set(order)
  return [...ordered, ...enabled.filter((s) => !known.has(s.id))]
}

/**
 * The `source_move` that gives the enabled sources the drag's `order`:
 * `id` goes before the next enabled source, or last. Null when the drag
 * left `id` where it was.
 */
export function dropMove(
  sources: readonly DataSourceConfig[],
  order: readonly string[],
  id: string
): { id: string; before: string | null } | null {
  const enabled = sources.filter((s) => s.enabled).map((s) => s.id)
  const at = order.indexOf(id)
  if (at < 0 || order.join("\n") === enabled.join("\n")) {
    return null
  }
  return { id, before: order[at + 1] ?? null }
}
