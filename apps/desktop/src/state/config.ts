import { useEffect, useMemo, useSyncExternalStore } from "react"

import {
  defaultConfigView,
  type ConfigCommand,
  type ConfigSource,
  type ConfigView,
  type EngineClient,
  type EngineNotice,
  type GeneralSettings,
  type ResponseInventorySummary,
  type SectionName,
  type SetSection,
} from "@/engine/client.ts"
import type {
  DataSourceConfig,
  HistorySourceOption,
  SourceStatusView,
} from "@/engine/sources.ts"
import type { SpectroDbRange } from "@/wave/spectro.ts"
import type { NoticeHub } from "./hub.ts"
import type { KeyValueStore } from "./workspace.ts"

/** The `status` notice: the live engine's overall connection state. */
export interface AggregateStatus {
  source: string
  phase: string
  detail: string
}

/** What the mirror holds (docs/STATE.md 3.6). */
export interface ConfigState {
  /** False until the engine's first view; `view` holds the defaults until then. */
  ready: boolean
  /** The engine's latest view, without `workspace`. */
  view: ConfigView
  /** The latest `sources` notice: one status per source the engine runs. */
  statuses: SourceStatusView[]
  /** The latest `status` notice. */
  status: AggregateStatus | null
  /** The latest `responses` notice; null before the first (P15). */
  responses: ResponsesState | null
}

/** The responses summary the mirror holds. */
export interface ResponsesState {
  summary: ResponseInventorySummary
  /** The store revision it was read at; null for one fetched before any notice. */
  revision: number | null
}

/** The sections a `ConfigView` carries. */
export type ViewSection = Exclude<
  SectionName,
  "workspace" | "window" | "responses"
>

/**
 * The section each part of the view comes from. A part keeps its object
 * while its section's revision stays. `history_sources`, `builtin_ids` and
 * `needs_apply` are derived from `sources`; the engine bumps that section
 * when they change (`record_applied`).
 */
const PART_SECTION: Partial<Record<keyof ConfigView, ViewSection>> = {
  general: "general",
  time: "time",
  sources: "sources",
  builtin_ids: "sources",
  needs_apply: "sources",
  history_sources: "sources",
  subscriptions: "subscriptions",
  stations: "stations",
  monitor: "monitor",
  locate: "locate",
  display: "display",
  channel_prefs: "channel_prefs",
  map: "map",
  keybindings: "keybindings",
}

function sameJson(a: unknown, b: unknown): boolean {
  return a === b || JSON.stringify(a) === JSON.stringify(b)
}

/**
 * `next` with every part whose section did not change taken from `prev`,
 * so selectors of those parts do not re-render. The other parts
 * (`revision`, `legacy_pending`, `limits`…) are kept when they are equal.
 * Returns `prev` itself when nothing changed. `workspace` is dropped: only
 * the main window fetches it.
 */
export function mergeView(
  prev: ConfigView | null,
  next: ConfigView
): ConfigView {
  const { workspace: _workspace, ...view } = next
  if (prev === null) {
    return view
  }
  const merged = view as Record<string, unknown>
  const old = prev as unknown as Record<string, unknown>
  let changed = false
  for (const key of Object.keys(merged)) {
    const section = PART_SECTION[key as keyof ConfigView]
    const keep =
      section === undefined
        ? sameJson(old[key], merged[key])
        : prev.section_revisions[section] === next.section_revisions[section]
    if (keep) {
      merged[key] = old[key]
    } else {
      changed = true
    }
  }
  return changed || Object.keys(old).length !== Object.keys(merged).length
    ? view
    : prev
}

/** The first-paint cache (docs/STATE.md 3.6). A cache, never an owner. */
export const BOOT_CACHE_KEY = "qn.boot.v1"

export interface BootCache {
  revision: number
  general: Pick<GeneralSettings, "locale" | "timezone" | "theme">
  /** Written by the main window from its workspace replies. */
  workspace?: Record<string, unknown>
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
}

/** Writes the cache from `view`, keeping the workspace already in it. */
export function writeBootCache(
  storage: KeyValueStore | null,
  view: ConfigView
): void {
  if (!storage) {
    return
  }
  try {
    let workspace: Record<string, unknown> | undefined
    try {
      const old: unknown = JSON.parse(storage.getItem(BOOT_CACHE_KEY) ?? "")
      if (isRecord(old) && isRecord(old.workspace)) {
        workspace = old.workspace
      }
    } catch {
      workspace = undefined
    }
    const { locale, timezone, theme } = view.general
    const cache: BootCache = {
      revision: view.revision,
      general: { locale, timezone, theme },
      ...(workspace ? { workspace } : {}),
    }
    storage.setItem(BOOT_CACHE_KEY, JSON.stringify(cache))
  } catch {
    // A full or blocked storage only costs the first frame's theme.
  }
}

function browserStorage(): KeyValueStore | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage
  } catch {
    return null
  }
}

/**
 * The webview's copy of the engine's settings, fed by the notice hub and by
 * the replies to `config_command`. It drops a view older than the one it
 * holds and replaces only the sections that changed.
 */
export class ConfigMirror {
  private state: ConfigState = {
    ready: false,
    view: defaultConfigView(),
    statuses: [],
    status: null,
    responses: null,
  }
  private readonly listeners = new Set<() => void>()
  private readonly storage: () => KeyValueStore | null

  constructor(storage: () => KeyValueStore | null = browserStorage) {
    this.storage = storage
  }

  getState = (): ConfigState => this.state

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }

  /** A hub listener: takes `config`, `responses`, `sources` and `status` notices. */
  receive = (notice: EngineNotice): void => {
    switch (notice.type) {
      case "config":
        this.receiveView(notice.config)
        break
      case "responses":
        this.receiveResponses(notice.summary, notice.revision)
        break
      case "sources":
        if (!sameJson(this.state.statuses, notice.sources)) {
          this.set({ ...this.state, statuses: notice.sources })
        }
        break
      case "status": {
        const { source, phase, detail } = notice
        const old = this.state.status
        if (
          old === null ||
          old.source !== source ||
          old.phase !== phase ||
          old.detail !== detail
        ) {
          this.set({ ...this.state, status: { source, phase, detail } })
        }
        break
      }
    }
  }

  /** Takes `view` unless the mirror holds a newer one, and caches its general part. */
  receiveView(view: ConfigView): void {
    const { ready, view: held } = this.state
    if (ready && view.revision < held.revision) {
      return
    }
    const merged = mergeView(ready ? held : null, view)
    if (!ready || merged !== held) {
      this.set({ ...this.state, ready: true, view: merged })
    }
    writeBootCache(this.storage(), merged)
  }

  /**
   * Takes a responses summary at store `revision` unless the mirror holds a
   * newer one. One without a revision (fetched before any notice came) only
   * fills an empty mirror: a notice is never replaced by it.
   */
  receiveResponses(
    summary: ResponseInventorySummary,
    revision: number | null
  ): void {
    const held = this.state.responses
    if (held !== null) {
      if (revision === null) {
        return
      }
      if (held.revision !== null && revision < held.revision) {
        return
      }
      if (held.revision === revision && sameJson(held.summary, summary)) {
        return
      }
    }
    this.set({ ...this.state, responses: { summary, revision } })
  }

  private set(next: ConfigState): void {
    this.state = next
    for (const listener of this.listeners) {
      listener()
    }
  }
}

/** The webview's mirror. */
export const configMirror = new ConfigMirror()

/** Feeds `mirror` from `hub` until the returned function is called. */
export function attachConfigMirror(
  hub: NoticeHub,
  mirror: ConfigMirror = configMirror
): () => void {
  return hub.listen(mirror.receive)
}

/** A slice of the mirror. The selector must return state it was given. */
export function useConfigState<T>(
  selector: (state: ConfigState) => T,
  mirror: ConfigMirror = configMirror
): T {
  const read = () => selector(mirror.getState())
  return useSyncExternalStore(mirror.subscribe, read, read)
}

/** A slice of the settings view. The selector must return state it was given. */
export function useConfig<T>(
  selector: (view: ConfigView) => T,
  mirror: ConfigMirror = configMirror
): T {
  return useConfigState((state) => selector(state.view), mirror)
}

/** One section of the view; it keeps its object until that section changes. */
export function useSection<K extends ViewSection>(
  name: K,
  mirror: ConfigMirror = configMirror
): ConfigView[K] {
  return useConfig((view) => view[name], mirror)
}

/**
 * The summary of the response epochs in the store (docs/STATE.md 3.6,
 * P15): the latest `responses` notice, which every window gets after each
 * import, download, delete or clear anywhere. Until the first one comes,
 * what `engine` answers. Null while neither has arrived.
 */
export function useResponsesSummary(
  engine?: EngineClient | null,
  mirror: ConfigMirror = configMirror
): ResponseInventorySummary | null {
  const held = useConfigState((state) => state.responses, mirror)
  const missing = held === null
  useEffect(() => {
    if (!missing || !engine) {
      return
    }
    let live = true
    engine
      .getResponsesSummary()
      .then((summary) => {
        if (live) {
          mirror.receiveResponses(summary, null)
        }
      })
      .catch(() => undefined)
    return () => {
      live = false
    }
  }, [engine, missing, mirror])
  return held?.summary ?? null
}

/** The sources History can query, derived by the engine (decision C1). */
export function useHistorySources(
  mirror: ConfigMirror = configMirror
): HistorySourceOption[] {
  return useConfig((view) => view.history_sources, mirror)
}

/** A configured source joined with the engine's status of the same id. */
export interface SourceRow {
  id: string
  /** Null for a status whose source is not configured. */
  config: ConfigSource | null
  /** Null while the engine reports no status for it. */
  status: SourceStatusView | null
}

export interface SourceRows {
  /** The configured sources in priority order, then statuses of no configured source. */
  rows: SourceRow[]
  status: AggregateStatus | null
}

/** Joins the configured sources and the statuses by id. */
export function sourceRowsOf(
  sources: readonly ConfigSource[],
  statuses: readonly SourceStatusView[],
  status: AggregateStatus | null
): SourceRows {
  const byId = new Map(statuses.map((s) => [s.id, s]))
  const configured = new Set(sources.map((s) => s.id))
  const rows: SourceRow[] = [
    ...sources.map((config) => ({
      id: config.id,
      config,
      status: byId.get(config.id) ?? null,
    })),
    ...statuses
      .filter((s) => !configured.has(s.id))
      .map((s) => ({ id: s.id, config: null, status: s })),
  ]
  return { rows, status }
}

/** The configured sources joined with their statuses, plus the overall status. */
export function useSourceRows(mirror: ConfigMirror = configMirror): SourceRows {
  const sources = useConfig((view) => view.sources, mirror)
  const statuses = useConfigState((state) => state.statuses, mirror)
  const status = useConfigState((state) => state.status, mirror)
  return useMemo(
    () => sourceRowsOf(sources, statuses, status),
    [sources, statuses, status]
  )
}

/** `config_command` wrappers. Each reply also goes into the mirror. */
export interface ConfigActions {
  get(include?: "workspace"[]): Promise<ConfigView>
  set(section: SetSection, patch: Record<string, unknown>): Promise<ConfigView>
  /** A value sets an override, `null` clears it, a missing field keeps it. */
  setChannelPrefs(
    nslc: string,
    prefs: {
      spectro_db?: SpectroDbRange | null
      spectro_window_s?: number | null
    }
  ): Promise<ConfigView>
  importLegacy(
    sections: { section: SectionName; data: Record<string, unknown> }[]
  ): Promise<ConfigView>
  clearCaches(): Promise<ConfigView>
  /** Saves a source; it connects at the next Apply. */
  upsertSource(
    source: DataSourceConfig & { streams?: string[] }
  ): Promise<ConfigView>
  removeSource(id: string): Promise<ConfigView>
  /** Moves `id` before `before`; `null` moves it last. */
  moveSource(id: string, before: string | null): Promise<ConfigView>
  /** Connects every enabled source; clears `needs_apply`. */
  applySources(): Promise<ConfigView>
  /** The live engine's sources; the settings stay. */
  connectSource(id: string): Promise<ConfigView>
  disconnectSource(id: string): Promise<ConfigView>
  connectAllSources(): Promise<ConfigView>
  disconnectAllSources(): Promise<ConfigView>
  refreshSourceFdsn(id: string): Promise<ConfigView>
}

export function configActions(
  engine: EngineClient,
  mirror: ConfigMirror = configMirror
): ConfigActions {
  const run = async (cmd: ConfigCommand): Promise<ConfigView> => {
    const view = await engine.config(cmd)
    mirror.receiveView(view)
    return view
  }
  return {
    get: (include) => run(include ? { type: "get", include } : { type: "get" }),
    set: (section, patch) => run({ type: "set", section, patch }),
    setChannelPrefs: (nslc, prefs) =>
      run({ type: "channel_prefs_set", nslc, ...prefs }),
    importLegacy: (sections) => run({ type: "import_legacy", sections }),
    clearCaches: () => run({ type: "clear_caches" }),
    upsertSource: (source) => run({ type: "source_upsert", source }),
    removeSource: (id) => run({ type: "source_remove", id }),
    moveSource: (id, before) => run({ type: "source_move", id, before }),
    applySources: () => run({ type: "sources_apply" }),
    connectSource: (id) => run({ type: "source_connect", id }),
    disconnectSource: (id) => run({ type: "source_disconnect", id }),
    connectAllSources: () => run({ type: "sources_connect_all" }),
    disconnectAllSources: () => run({ type: "sources_disconnect_all" }),
    refreshSourceFdsn: (id) => run({ type: "source_refresh_fdsn", id }),
  }
}
