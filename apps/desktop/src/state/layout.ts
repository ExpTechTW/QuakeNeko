import type { ConfigView } from "@/engine/client.ts"
import { reportToEngine } from "@/engine/report.ts"
import {
  configMirror,
  writeBootWorkspace,
  type BootCache,
  type ConfigActions,
  type ConfigMirror,
} from "./config.ts"
import { fromSection, toSection, type WorkspaceLayout } from "./sections.ts"
import {
  DEFAULT_LIVE_SPAN_S,
  LAYOUT_SLICES,
  layoutOf,
  readLayout,
  withLayout,
  type LayoutSlice,
  type WorkspaceState,
  type WorkspaceStore,
} from "./workspace.ts"

/**
 * The main window's layout: the `workspace` section of the engine's store
 * (docs/STATE.md 3.6, P18). The window draws its first frame from the boot
 * cache, loads the section once the engine's view no longer waits for its
 * legacy import, and then saves each change with `set{workspace}`, 1 s
 * after the last one. Other windows never persist.
 */

/** How long the main window waits after a change before it saves the layout. */
export const LAYOUT_SAVE_DELAY_MS = 1000

/** A `workspace` section document (possibly from another build, or broken) as a layout. */
export function layoutFromSection(doc: unknown): WorkspaceLayout {
  const section =
    typeof doc === "object" && doc !== null && !Array.isArray(doc)
      ? (doc as Record<string, unknown>)
      : {}
  return readLayout(fromSection("workspace", section))
}

/** The layout as the section keeps it (snake_case). */
export function layoutSection(
  layout: WorkspaceLayout
): Record<string, unknown> {
  return { ...toSection("workspace", layout) }
}

/** The layout of the boot cache, or null when the cache holds none. */
export function bootLayout(boot: BootCache | null): WorkspaceLayout | null {
  return boot?.workspace ? layoutFromSection(boot.workspace) : null
}

function sameSlices(a: WorkspaceLayout, b: WorkspaceLayout): boolean {
  return LAYOUT_SLICES.every(
    (slice) => JSON.stringify(a[slice]) === JSON.stringify(b[slice])
  )
}

export interface LayoutSyncOptions {
  store: WorkspaceStore
  config: Pick<ConfigActions, "get" | "set">
  mirror?: ConfigMirror
  /**
   * Slices the window set itself (the browser harness's overrides): the
   * engine's layout does not replace them.
   */
  keep?: readonly LayoutSlice[]
  delayMs?: number
}

/**
 * Loads and saves the main window's layout until the returned function is
 * called, which saves a change still waiting.
 *
 * The engine's layout replaces each slice the window still shows as it
 * first drew it; a slice changed before the engine answered (by the user,
 * or the monitor's layout) stays and is saved. Nothing is saved before the
 * engine's layout arrives, so a first frame drawn from a stale cache never
 * overwrites the store.
 */
export function syncLayout(options: LayoutSyncOptions): () => void {
  const { store, config, keep = [] } = options
  const mirror = options.mirror ?? configMirror
  const delay = options.delayMs ?? LAYOUT_SAVE_DELAY_MS
  const first = store.getState()
  let previous = first
  let liveSpan =
    first.window.kind === "live" ? first.window.span_s : DEFAULT_LIVE_SPAN_S
  let loaded = false
  let loading = false
  let stopped = false
  let timer: ReturnType<typeof setTimeout> | null = null

  const cache = (doc: Record<string, unknown>, view: ConfigView) => {
    writeBootWorkspace(mirror.bootStorage(), doc, view)
  }

  const save = () => {
    timer = null
    const doc = layoutSection(layoutOf(store.getState(), liveSpan))
    config.set("workspace", doc).then(
      (view) => cache(doc, view),
      (error: unknown) => {
        reportToEngine("error", `workspace: ${String(error)}`)
      }
    )
  }

  const schedule = () => {
    if (!loaded || stopped) {
      return
    }
    if (timer !== null) {
      clearTimeout(timer)
    }
    timer = setTimeout(save, delay)
  }

  const stopStore = store.subscribe(() => {
    const next = store.getState()
    let changed =
      next.savedRows !== previous.savedRows ||
      LAYOUT_SLICES.some((slice) => next[slice] !== previous[slice])
    if (next.window.kind === "live" && next.window.span_s !== liveSpan) {
      liveSpan = next.window.span_s
      changed = true
    }
    previous = next
    if (changed) {
      schedule()
    }
  })

  const apply = (view: ConfigView) => {
    const engine = layoutFromSection(view.workspace)
    const replace = LAYOUT_SLICES.filter(
      (slice: LayoutSlice) =>
        !keep.includes(slice) && store.getState()[slice] === first[slice]
    )
    store.update((state: WorkspaceState) =>
      replace.length > 0 ? withLayout(state, engine, replace) : state
    )
    loaded = true
    const shown = layoutOf(store.getState(), liveSpan)
    cache(layoutSection(shown), view)
    if (!sameSlices(shown, engine)) {
      schedule()
    }
  }

  const load = () => {
    if (loaded || loading || stopped) {
      return
    }
    const state = mirror.getState()
    if (!state.ready || state.view.legacy_pending.includes("workspace")) {
      return
    }
    loading = true
    config.get(["workspace"]).then(
      (view) => {
        loading = false
        if (!stopped) {
          apply(view)
        }
      },
      (error: unknown) => {
        // Tried again with the next view.
        loading = false
        reportToEngine("error", `workspace: ${String(error)}`)
      }
    )
  }

  const stopMirror = mirror.subscribe(load)
  load()

  const flush = () => {
    if (timer !== null) {
      clearTimeout(timer)
      save()
    }
  }
  const target = typeof window === "undefined" ? null : window
  target?.addEventListener("pagehide", flush)

  return () => {
    flush()
    stopped = true
    target?.removeEventListener("pagehide", flush)
    stopStore()
    stopMirror()
  }
}
