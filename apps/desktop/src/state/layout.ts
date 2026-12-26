import { isStaleRevision, type ConfigView } from "@/engine/client.ts"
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
 * (docs/STATE.md, "The main window's layout"). The window draws its first frame
 * from the boot cache, loads the section once the engine's first view came, and
 * then saves each change with `set{workspace}`, 1 s after the last one. Other
 * windows never persist.
 *
 * A settings import can replace the section (docs/STATE.md,
 * "The main window's layout"), and no `config` notice carries it. The window
 * then loads it again, dropping a change still waiting to be saved, so that
 * save cannot put the old layout back: when a view shows a `workspace` revision
 * newer than the window's own (an import from any window), and when an import
 * from this webview says it wrote the section (`holdLayoutForImport`). A save
 * already on its way when another window imports carries the revision it was
 * made on (`base_revision`): the engine refuses it, and the window loads again.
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

/** The store revision of the `workspace` section a view was read at; 0 before it was stored. */
export function workspaceRevision(view: ConfigView): number {
  return view.section_revisions.workspace ?? 0
}

/** What a settings import in this webview tells the main window's layout. */
interface ImportHook {
  hold(): void
  release(imported: boolean): void
}

const importHooks = new Set<ImportHook>()

/**
 * Brackets a settings import in this webview (docs/STATE.md,
 * "The main window's layout"): the main window's layout saves nothing until the
 * returned function is called, so a change still waiting for its debounce
 * cannot overwrite what the import writes. Call it once the import is over:
 * with `true` when the import wrote `workspace`, the waiting change is dropped
 * and the store's layout loaded; with `false`, the change is saved as usual. In
 * a webview without the main window's layout (a file window) it does nothing;
 * that window relies on the `workspace` revision of the next view.
 */
export function holdLayoutForImport(): (imported: boolean) => void {
  const hooks = [...importHooks]
  for (const hook of hooks) {
    hook.hold()
  }
  let released = false
  return (imported) => {
    if (released) {
      return
    }
    released = true
    for (const hook of hooks) {
      hook.release(imported)
    }
  }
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

interface LayoutSyncOptions {
  store: WorkspaceStore
  config: Pick<ConfigActions, "get" | "setWorkspace">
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
 * first drew it; a slice the user changed before the engine answered stays
 * and is saved. Nothing is saved before the
 * engine's layout arrives, so a first frame drawn from a stale cache never
 * overwrites the store.
 *
 * Afterwards the window knows the `workspace` revision of its last load or
 * save, and each save is a compare-and-set on it: one save at a time, and
 * the engine refuses one whose revision is no longer the stored one. A view
 * with a newer revision, or a refused save, means another writer replaced
 * the section (a settings import): the window drops a change still waiting
 * and loads the store's layout into every slice but `keep`, without saving
 * it back.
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
  /** The `workspace` revision of the window's last load or save. */
  let known = 0
  /** A save was sent and not answered yet: its reply carries a newer revision. */
  let saving = false
  /** A change came while a save was on its way: saved after its reply. */
  let saveAfter = false
  /** Imports in this webview that hold the saves (`holdLayoutForImport`). */
  let held = 0
  /** A change made while saves were held, not saved yet. */
  let dirty = false
  /** A reload was asked for while one was on its way. */
  let reloadAgain = false
  /** True while the window replaces its slices with the store's. */
  let replacing = false

  const cache = (doc: Record<string, unknown>, view: ConfigView) => {
    writeBootWorkspace(mirror.bootStorage(), doc, view)
  }

  const learn = (view: ConfigView) => {
    known = Math.max(known, workspaceRevision(view))
  }

  /**
   * Sends the layout over the revision the window knows. A second save
   * waits for the first one's reply, whose revision it is made on.
   */
  const save = () => {
    timer = null
    dirty = false
    if (saving) {
      saveAfter = true
      return
    }
    saveAfter = false
    const doc = layoutSection(layoutOf(store.getState(), liveSpan))
    saving = true
    config.setWorkspace(doc, known).then(
      (view) => {
        saving = false
        learn(view)
        cache(doc, view)
        if (saveAfter) {
          save()
        } else {
          check()
        }
      },
      (error: unknown) => {
        saving = false
        if (isStaleRevision(error)) {
          // Another window replaced the layout since the window loaded or
          // saved it: the store's layout wins, this change is dropped.
          reportToEngine("info", `workspace: ${String(error)}`)
          reload()
          return
        }
        reportToEngine("error", `workspace: ${String(error)}`)
        if (saveAfter) {
          save()
        } else {
          check()
        }
      }
    )
  }

  const cancelSave = () => {
    if (timer !== null) {
      clearTimeout(timer)
      timer = null
    }
    dirty = false
    saveAfter = false
  }

  const schedule = () => {
    if (!loaded || stopped) {
      return
    }
    if (held > 0) {
      dirty = true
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
    if (changed && !replacing) {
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
    learn(view)
    const shown = layoutOf(store.getState(), liveSpan)
    cache(layoutSection(shown), view)
    if (!sameSlices(shown, engine)) {
      schedule()
    }
  }

  /**
   * The store's layout replaces every slice but `keep`, and a change made
   * while it was on its way; nothing is saved.
   */
  const replaceAll = (view: ConfigView) => {
    const engine = layoutFromSection(view.workspace)
    const slices = LAYOUT_SLICES.filter((slice) => !keep.includes(slice))
    cancelSave()
    replacing = true
    try {
      store.update((state: WorkspaceState) => withLayout(state, engine, slices))
    } finally {
      replacing = false
    }
    learn(view)
    cache(layoutSection(layoutOf(store.getState(), liveSpan)), view)
  }

  const load = () => {
    if (loaded || loading || stopped) {
      return
    }
    const state = mirror.getState()
    if (!state.ready) {
      return
    }
    loading = true
    config.get(["workspace"]).then(
      (view) => {
        loading = false
        if (!stopped) {
          apply(view)
          check()
        }
      },
      (error: unknown) => {
        // Tried again with the next view.
        loading = false
        reportToEngine("error", `workspace: ${String(error)}`)
      }
    )
  }

  /** Loads the store's layout again, dropping a change not saved yet. */
  const reload = () => {
    if (stopped) {
      return
    }
    cancelSave()
    if (loading) {
      reloadAgain = true
      return
    }
    loading = true
    reloadAgain = false
    config.get(["workspace"]).then(
      (view) => {
        loading = false
        if (stopped) {
          return
        }
        replaceAll(view)
        if (reloadAgain) {
          reload()
        } else {
          check()
        }
      },
      (error: unknown) => {
        // Tried again with the next view, whose revision is still newer.
        loading = false
        reportToEngine("error", `workspace: ${String(error)}`)
        if (reloadAgain) {
          reload()
        }
      }
    )
  }

  /** Reloads when the mirror holds a `workspace` revision newer than the window's. */
  function check() {
    if (!loaded || loading || stopped || saving) {
      return
    }
    if (workspaceRevision(mirror.getState().view) > known) {
      reload()
    }
  }

  const stopMirror = mirror.subscribe(() => {
    load()
    check()
  })
  load()

  const hook: ImportHook = {
    hold: () => {
      held += 1
      if (timer !== null) {
        clearTimeout(timer)
        timer = null
        dirty = true
      }
    },
    release: (imported) => {
      held = Math.max(0, held - 1)
      if (imported) {
        if (loaded) {
          reload()
        } else {
          // The first load reads the imported layout.
          cancelSave()
        }
      } else if (dirty && held === 0) {
        schedule()
      }
    },
  }
  importHooks.add(hook)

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
    importHooks.delete(hook)
    target?.removeEventListener("pagehide", flush)
    stopStore()
    stopMirror()
  }
}
