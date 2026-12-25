import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"

import {
  defaultConfigView,
  type ConfigView,
  type WaveFilter,
} from "@/engine/client.ts"
import { BOOT_CACHE_KEY, ConfigMirror, readBootCache } from "./config.ts"
import {
  bootLayout,
  holdLayoutForImport,
  LAYOUT_SAVE_DELAY_MS,
  layoutFromSection,
  layoutSection,
  syncLayout,
  workspaceRevision,
} from "./layout.ts"
import {
  defaultLayout,
  defaultWorkspace,
  withLayout,
  WorkspaceStore,
  type KeyValueStore,
} from "./workspace.ts"

class MemoryStorage implements KeyValueStore {
  readonly items = new Map<string, string>()
  getItem(key: string): string | null {
    return this.items.get(key) ?? null
  }
  setItem(key: string, value: string): void {
    this.items.set(key, value)
  }
}

function view(revision: number, patch: Partial<ConfigView> = {}): ConfigView {
  return structuredClone({
    ...defaultConfigView(),
    revision,
    ...patch,
  })
}

/** The engine's stored layout: one spectrogram row and a bandpass. */
const STORED = layoutSection({
  ...defaultLayout(),
  rows: [{ nslc: "TW.SSLB..BHZ", kind: "spectrogram" }],
  filter: { kind: "bandpass", low_hz: 1, high_hz: 10 },
  liveSpan: 300,
})

/** The boot cache's layout: one wave row. */
const CACHED = layoutSection({
  ...defaultLayout(),
  rows: [{ nslc: "TW.NACB..BHZ", kind: "wave" }],
})

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (error: unknown) => void
  const promise = new Promise<T>((ok, fail) => {
    resolve = ok
    reject = fail
  })
  return { promise, resolve, reject }
}

/** A main window with the boot cache, its mirror and a fake engine. */
function setup(boot: Record<string, unknown> | null = CACHED) {
  const storage = new MemoryStorage()
  if (boot) {
    storage.setItem(
      BOOT_CACHE_KEY,
      JSON.stringify({
        revision: 1,
        general: { locale: "en", timezone: "utc", theme: "dark" },
        workspace: boot,
      })
    )
  }
  const mirror = new ConfigMirror(() => storage)
  const layout = bootLayout(mirror.boot)
  const base = defaultWorkspace()
  const store = new WorkspaceStore(layout ? withLayout(base, layout) : base)
  const gets: ReturnType<typeof deferred<ConfigView>>[] = []
  const sets: Record<string, unknown>[] = []
  /** The `base_revision` of each save, beside `sets`. */
  const bases: number[] = []
  const config = {
    get: vi.fn((include?: "workspace"[]) => {
      expect(include).toEqual(["workspace"])
      const reply = deferred<ConfigView>()
      gets.push(reply)
      return reply.promise
    }),
    setWorkspace: vi.fn(
      (patch: Record<string, unknown>, baseRevision: number) => {
        sets.push(patch)
        bases.push(baseRevision)
        return Promise.resolve(view(9, { workspace: patch }))
      }
    ),
  }
  return { storage, mirror, store, config, gets, sets, bases }
}

const BANDPASS = (high: number): WaveFilter => ({
  kind: "bandpass",
  low_hz: 1,
  high_hz: high,
})

beforeEach(() => {
  vi.useFakeTimers()
})

afterEach(() => {
  vi.useRealTimers()
})

describe("the main window's layout (docs/STATE.md P18)", () => {
  it("reads a section field by field and writes it in snake_case", () => {
    expect(layoutFromSection(null)).toEqual(defaultLayout())
    expect(layoutFromSection([1, 2])).toEqual(defaultLayout())
    const layout = layoutFromSection(STORED)
    expect(layout.rows).toEqual([{ nslc: "TW.SSLB..BHZ", kind: "spectrogram" }])
    expect(layout.liveSpan).toBe(300)
    expect(STORED).toMatchObject({ live_span_s: 300, event_panel: {} })
    expect(STORED).not.toHaveProperty("liveSpan")
    expect(layoutFromSection({ ...STORED, rows: "broken" }).rows).toEqual(
      defaultLayout().rows
    )
    expect(bootLayout(null)).toBeNull()
  })

  it("draws the boot cache first, then the engine's layout once its view came", async () => {
    const { storage, mirror, store, config, gets, sets } = setup()
    expect(store.getState().rows).toEqual([
      { nslc: "TW.NACB..BHZ", kind: "wave" },
    ])
    const stop = syncLayout({ store, config, mirror })

    // No view yet: nothing is asked.
    expect(config.get).not.toHaveBeenCalled()
    mirror.receive({ type: "config", config: view(2) })
    expect(config.get).toHaveBeenCalledTimes(1)
    // Another view while the reply is on its way asks nothing more.
    mirror.receive({ type: "config", config: view(3) })
    expect(config.get).toHaveBeenCalledTimes(1)

    gets[0]?.resolve(view(3, { workspace: STORED }))
    await vi.runAllTimersAsync()
    expect(store.getState().rows).toEqual([
      { nslc: "TW.SSLB..BHZ", kind: "spectrogram" },
    ])
    expect(store.getState().filter).toEqual(BANDPASS(10))
    // The engine's layout is what the next start draws first.
    expect(bootLayout(readBootCache(storage))?.rows).toEqual(
      store.getState().rows
    )
    // Nothing to save: the window shows what the store holds.
    expect(sets).toEqual([])
    stop()
    expect(sets).toEqual([])
  })

  it("saves once, 1 s after the last change", async () => {
    const { mirror, store, config, gets, sets, storage } = setup()
    const stop = syncLayout({ store, config, mirror })
    mirror.receive({ type: "config", config: view(2) })
    gets[0]?.resolve(view(2, { workspace: STORED }))
    await vi.runAllTimersAsync()

    store.actions.setFilter(BANDPASS(5))
    await vi.advanceTimersByTimeAsync(500)
    store.actions.setFilter(BANDPASS(6))
    await vi.advanceTimersByTimeAsync(400)
    store.actions.setLeft({ collapsed: true })
    await vi.advanceTimersByTimeAsync(LAYOUT_SAVE_DELAY_MS - 1)
    expect(sets).toEqual([])
    await vi.advanceTimersByTimeAsync(1)
    expect(sets).toHaveLength(1)
    expect(sets[0]).toMatchObject({
      filter: BANDPASS(6),
      left: { collapsed: true },
      live_span_s: 600,
      rows: [{ nslc: "TW.SSLB..BHZ", kind: "spectrogram" }],
    })
    expect(readBootCache(storage)?.workspace).toEqual(sets[0])

    // A change that is not part of the layout saves nothing.
    store.actions.select("TW.SSLB..BHZ", "only")
    await vi.advanceTimersByTimeAsync(2 * LAYOUT_SAVE_DELAY_MS)
    expect(sets).toHaveLength(1)
    // Changing the live span does.
    store.actions.setWindow({ kind: "live", span_s: 120 })
    await vi.advanceTimersByTimeAsync(LAYOUT_SAVE_DELAY_MS)
    expect(sets).toHaveLength(2)
    expect(sets[1]).toMatchObject({ live_span_s: 120 })
    stop()
  })

  it("saves nothing before the engine's layout arrives, and keeps a change made meanwhile", async () => {
    const { mirror, store, config, gets, sets } = setup()
    const stop = syncLayout({ store, config, mirror })
    mirror.receive({ type: "config", config: view(2) })

    // The user changes a slice before the reply.
    store.actions.setLeft({ tab: "channels" })
    await vi.advanceTimersByTimeAsync(5 * LAYOUT_SAVE_DELAY_MS)
    expect(sets).toEqual([])

    gets[0]?.resolve(view(2, { workspace: STORED }))
    await vi.advanceTimersByTimeAsync(0)
    expect(store.getState().left.tab).toBe("channels")
    expect(store.getState().rows).toEqual([
      { nslc: "TW.SSLB..BHZ", kind: "spectrogram" },
    ])
    // The store does not hold the change yet: saved after the delay.
    expect(sets).toEqual([])
    await vi.advanceTimersByTimeAsync(LAYOUT_SAVE_DELAY_MS)
    expect(sets).toHaveLength(1)
    expect(sets[0]).toMatchObject({
      left: { tab: "channels" },
      filter: BANDPASS(10),
    })
    stop()
  })

  it("keeps the side column widths: the engine's are loaded, and a drag is saved", async () => {
    const { mirror, store, config, gets, sets } = setup()
    const stop = syncLayout({ store, config, mirror })
    expect([
      store.getState().leftWidthPx,
      store.getState().rightWidthPx,
    ]).toEqual([320, 340])
    mirror.receive({ type: "config", config: view(2) })
    gets[0]?.resolve(
      view(2, {
        workspace: { ...STORED, left_width_px: 455, right_width_px: 612 },
      })
    )
    await vi.runAllTimersAsync()
    expect([
      store.getState().leftWidthPx,
      store.getState().rightWidthPx,
    ]).toEqual([455, 612])
    expect(sets).toEqual([])

    store.actions.setRightWidth(500)
    await vi.advanceTimersByTimeAsync(LAYOUT_SAVE_DELAY_MS)
    expect(sets).toHaveLength(1)
    expect(sets[0]).toMatchObject({ left_width_px: 455, right_width_px: 500 })
    stop()
  })

  it("leaves the slices the window set itself", async () => {
    const { mirror, store, config, gets } = setup(null)
    const stop = syncLayout({ store, config, mirror, keep: ["rows"] })
    mirror.receive({ type: "config", config: view(2) })
    gets[0]?.resolve(view(2, { workspace: STORED }))
    await vi.runAllTimersAsync()
    expect(store.getState().rows).toEqual(defaultWorkspace().rows)
    expect(store.getState().filter).toEqual(BANDPASS(10))
    stop()
  })

  it("asks again with the next view when the engine fails", async () => {
    const { mirror, store, config, gets, sets } = setup()
    const stop = syncLayout({ store, config, mirror })
    mirror.receive({ type: "config", config: view(2) })
    gets[0]?.reject(new Error("busy"))
    await vi.advanceTimersByTimeAsync(0)
    store.actions.setFilter(BANDPASS(7))
    await vi.advanceTimersByTimeAsync(2 * LAYOUT_SAVE_DELAY_MS)
    expect(sets).toEqual([])

    mirror.receive({ type: "config", config: view(3) })
    expect(config.get).toHaveBeenCalledTimes(2)
    gets[1]?.resolve(view(3, { workspace: STORED }))
    await vi.advanceTimersByTimeAsync(LAYOUT_SAVE_DELAY_MS)
    expect(store.getState().filter).toEqual(BANDPASS(7))
    expect(sets).toHaveLength(1)
    expect(sets[0]).toMatchObject({ filter: BANDPASS(7) })
    stop()
  })

  it("saves a waiting change when it stops, then nothing more", async () => {
    const { mirror, store, config, gets, sets } = setup()
    const stop = syncLayout({ store, config, mirror })
    mirror.receive({ type: "config", config: view(2) })
    gets[0]?.resolve(view(2, { workspace: STORED }))
    await vi.runAllTimersAsync()
    store.actions.setFilter(BANDPASS(8))
    expect(sets).toEqual([])
    stop()
    expect(sets).toHaveLength(1)
    expect(sets[0]).toMatchObject({ filter: BANDPASS(8) })
    store.actions.setFilter(BANDPASS(9))
    await vi.advanceTimersByTimeAsync(2 * LAYOUT_SAVE_DELAY_MS)
    expect(sets).toHaveLength(1)
  })

  it("does not load after it stopped", async () => {
    const { mirror, store, config, gets } = setup()
    const stop = syncLayout({ store, config, mirror })
    mirror.receive({ type: "config", config: view(2) })
    stop()
    gets[0]?.resolve(view(2, { workspace: STORED }))
    await vi.runAllTimersAsync()
    expect(store.getState().rows).toEqual([
      { nslc: "TW.NACB..BHZ", kind: "wave" },
    ])
    mirror.receive({ type: "config", config: view(3) })
    expect(config.get).toHaveBeenCalledTimes(1)
  })
})

/** The layout a settings archive brings: two spectrogram rows, a highpass. */
const IMPORTED = layoutSection({
  ...defaultLayout(),
  rows: [
    { nslc: "TW.YULB..BHZ", kind: "spectrogram" },
    { nslc: "TW.YULB..BHN", kind: "spectrogram" },
  ],
  filter: { kind: "highpass", low_hz: 2 },
  left: { collapsed: true, tab: "channels" },
  liveSpan: 300,
})

/**
 * A main window whose engine numbers its writes as the store does: each
 * `set{workspace}` is a compare-and-set on the stored `workspace` revision
 * (refused with `stale_revision` when it differs), gets the next revision,
 * and its reply, the view of its own commit, reaches the mirror before the
 * caller sees it (`configActions`). `importLayout` stands for an import
 * elsewhere: the store's section changes under a new revision that only the
 * next view shows. `stored()` is the store's layout.
 */
function numberedSetup() {
  const base = setup()
  let revision = 2
  let workspace: Record<string, unknown> = STORED
  const current = () =>
    view(revision, {
      section_revisions: { workspace: revision, general: 1 },
      workspace,
    })
  const commit = (patch: Record<string, unknown>, baseRevision: number) => {
    base.sets.push(patch)
    base.bases.push(baseRevision)
    if (baseRevision !== revision) {
      return Promise.reject(
        new Error(
          `stale_revision: section "workspace" is at revision ${revision}, not ${baseRevision}; load it again`
        )
      )
    }
    revision += 1
    workspace = patch
    const reply = current()
    base.mirror.receiveView(reply)
    return Promise.resolve(reply)
  }
  base.config.get.mockImplementation((include?: "workspace"[]) => {
    expect(include).toEqual(["workspace"])
    const reply = deferred<ConfigView>()
    base.gets.push(reply)
    return reply.promise
  })
  base.config.setWorkspace.mockImplementation(commit)
  return {
    ...base,
    current,
    commit,
    stored: () => workspace,
    importLayout(doc: Record<string, unknown>) {
      revision += 1
      workspace = doc
    },
    /** A `config` notice of the store as it is now (without the workspace). */
    notice() {
      base.mirror.receive({ type: "config", config: current() })
    },
  }
}

describe("the main window loads an imported layout again (docs/STATE.md P20)", () => {
  it("knows the revision of each view", () => {
    expect(workspaceRevision(view(3))).toBe(0)
    expect(
      workspaceRevision(view(3, { section_revisions: { workspace: 7 } }))
    ).toBe(7)
  })

  it("its own saves never reload it", async () => {
    const { mirror, store, config, gets, sets, current, notice } =
      numberedSetup()
    const stop = syncLayout({ store, config, mirror })
    notice()
    gets[0]?.resolve(current())
    await vi.runAllTimersAsync()

    store.actions.setFilter(BANDPASS(5))
    await vi.advanceTimersByTimeAsync(LAYOUT_SAVE_DELAY_MS)
    expect(sets).toHaveLength(1)
    // The engine echoes the next change of another section with the
    // window's own workspace revision.
    notice()
    await vi.runAllTimersAsync()
    expect(config.get).toHaveBeenCalledTimes(1)
    expect(store.getState().filter).toEqual(BANDPASS(5))
    stop()
  })

  it("a newer workspace revision drops the waiting change and loads the store's layout", async () => {
    const { mirror, store, config, gets, sets, current, notice, importLayout } =
      numberedSetup()
    const stop = syncLayout({ store, config, mirror })
    notice()
    gets[0]?.resolve(current())
    await vi.runAllTimersAsync()

    // A change waits for its save when another window imports a layout.
    store.actions.setFilter(BANDPASS(5))
    importLayout(IMPORTED)
    notice()
    expect(config.get).toHaveBeenCalledTimes(2)
    await vi.advanceTimersByTimeAsync(2 * LAYOUT_SAVE_DELAY_MS)
    // The old layout was not saved over the import while the reply was on
    // its way.
    expect(sets).toEqual([])
    gets[1]?.resolve(current())
    await vi.advanceTimersByTimeAsync(0)
    expect(store.getState().rows).toEqual([
      { nslc: "TW.YULB..BHZ", kind: "spectrogram" },
      { nslc: "TW.YULB..BHN", kind: "spectrogram" },
    ])
    expect(store.getState().filter).toEqual({ kind: "highpass", low_hz: 2 })
    expect(store.getState().left).toEqual({ collapsed: true, tab: "channels" })
    // Loading it saves nothing back.
    await vi.advanceTimersByTimeAsync(2 * LAYOUT_SAVE_DELAY_MS)
    expect(sets).toEqual([])

    // The next change is saved on top of the imported layout.
    store.actions.setLeft({ tab: "map" })
    await vi.advanceTimersByTimeAsync(LAYOUT_SAVE_DELAY_MS)
    expect(sets).toHaveLength(1)
    expect(sets[0]).toMatchObject({
      rows: IMPORTED.rows,
      filter: { kind: "highpass", low_hz: 2 },
      left: { collapsed: true, tab: "map" },
    })
    expect(config.get).toHaveBeenCalledTimes(2)
    stop()
  })

  it("an import in this webview holds the saves, then loads what it wrote", async () => {
    const { mirror, store, config, gets, sets, current, notice, importLayout } =
      numberedSetup()
    const stop = syncLayout({ store, config, mirror })
    notice()
    gets[0]?.resolve(current())
    await vi.runAllTimersAsync()

    store.actions.setFilter(BANDPASS(5))
    const release = holdLayoutForImport()
    await vi.advanceTimersByTimeAsync(2 * LAYOUT_SAVE_DELAY_MS)
    expect(sets).toEqual([])
    // Changes during the import wait too.
    store.actions.setFilter(BANDPASS(6))
    await vi.advanceTimersByTimeAsync(2 * LAYOUT_SAVE_DELAY_MS)
    expect(sets).toEqual([])

    // The import wrote only the workspace: no notice says so.
    importLayout(IMPORTED)
    release(true)
    release(true)
    expect(config.get).toHaveBeenCalledTimes(2)
    gets[1]?.resolve(current())
    await vi.advanceTimersByTimeAsync(2 * LAYOUT_SAVE_DELAY_MS)
    expect(store.getState().filter).toEqual({ kind: "highpass", low_hz: 2 })
    expect(sets).toEqual([])
    stop()
    expect(sets).toEqual([])
  })

  it("an import that did not write the workspace saves the waiting change", async () => {
    const { mirror, store, config, gets, sets, current, notice } =
      numberedSetup()
    const stop = syncLayout({ store, config, mirror })
    notice()
    gets[0]?.resolve(current())
    await vi.runAllTimersAsync()

    store.actions.setFilter(BANDPASS(5))
    const release = holdLayoutForImport()
    await vi.advanceTimersByTimeAsync(2 * LAYOUT_SAVE_DELAY_MS)
    expect(sets).toEqual([])
    release(false)
    await vi.advanceTimersByTimeAsync(LAYOUT_SAVE_DELAY_MS)
    expect(sets).toHaveLength(1)
    expect(sets[0]).toMatchObject({ filter: BANDPASS(5) })
    expect(config.get).toHaveBeenCalledTimes(1)
    stop()
  })

  it("a second save waits for the first one's reply and is made on its revision", async () => {
    const t = numberedSetup()
    const { mirror, store, config, gets, sets, bases, current, notice } = t
    let release = () => {}
    // The first save commits at once; its reply comes when released.
    config.setWorkspace.mockImplementationOnce(
      (patch: Record<string, unknown>, baseRevision: number) => {
        const done = t.commit(patch, baseRevision)
        return new Promise<ConfigView>((resolve, reject) => {
          release = () => {
            done.then(resolve, reject)
          }
        })
      }
    )
    const stop = syncLayout({ store, config, mirror })
    notice()
    gets[0]?.resolve(current())
    await vi.runAllTimersAsync()

    store.actions.setFilter(BANDPASS(5))
    await vi.advanceTimersByTimeAsync(LAYOUT_SAVE_DELAY_MS)
    expect(bases).toEqual([2])
    store.actions.setFilter(BANDPASS(6))
    await vi.advanceTimersByTimeAsync(2 * LAYOUT_SAVE_DELAY_MS)
    expect(sets).toHaveLength(1)
    release()
    await vi.runAllTimersAsync()
    // Sent after the first reply, from the revision it carried: accepted.
    expect(bases).toEqual([2, 3])
    expect(t.stored()).toMatchObject({ filter: BANDPASS(6) })
    expect(config.get).toHaveBeenCalledTimes(1)
    stop()
  })

  it("a save whose reply comes after an import's commit still reloads: the reply is its own commit", async () => {
    // The engine reads the reply inside the save's write; an import from
    // another window commits right after it, and the hub then sends every
    // window the view (crates/qn-engine/src/config.rs, `set`).
    const t = numberedSetup()
    const { mirror, store, config, gets, current, notice } = t
    config.setWorkspace.mockImplementation(
      (patch: Record<string, unknown>, baseRevision: number) => {
        const reply = t.commit(patch, baseRevision)
        t.importLayout(IMPORTED)
        return reply
      }
    )
    const stop = syncLayout({ store, config, mirror })
    notice()
    gets[0]?.resolve(current())
    await vi.runAllTimersAsync()

    store.actions.setFilter(BANDPASS(5))
    await vi.advanceTimersByTimeAsync(LAYOUT_SAVE_DELAY_MS)
    notice()
    expect(config.get).toHaveBeenCalledTimes(2)
    gets[1]?.resolve(current())
    await vi.runAllTimersAsync()
    expect(store.getState().filter).toEqual({ kind: "highpass", low_hz: 2 })
    expect(t.stored()).toEqual(IMPORTED)
    stop()
  })

  it("a save on its way when another window imports is refused, and the window loads the import", async () => {
    const t = numberedSetup()
    const { mirror, store, config, gets, sets, bases, current, notice } = t
    config.setWorkspace.mockImplementation(
      (patch: Record<string, unknown>, baseRevision: number) => {
        // The import commits first; its notice comes after the reply.
        t.importLayout(IMPORTED)
        const importNotice = current()
        queueMicrotask(() =>
          mirror.receive({ type: "config", config: importNotice })
        )
        return t.commit(patch, baseRevision)
      }
    )
    const stop = syncLayout({ store, config, mirror })
    notice()
    gets[0]?.resolve(current())
    await vi.runAllTimersAsync()

    store.actions.setFilter(BANDPASS(5))
    await vi.advanceTimersByTimeAsync(LAYOUT_SAVE_DELAY_MS)
    await vi.advanceTimersByTimeAsync(0)
    // Refused: the store keeps the import, and the window loads it.
    expect(bases).toEqual([2])
    expect(t.stored()).toEqual(IMPORTED)
    expect(config.get).toHaveBeenCalledTimes(2)
    gets[1]?.resolve(current())
    await vi.runAllTimersAsync()
    expect(store.getState().filter).toEqual({ kind: "highpass", low_hz: 2 })
    expect(store.getState().rows).toEqual(IMPORTED.rows)
    // Loading it saves nothing back; the next change saves on top of it.
    expect(sets).toHaveLength(1)
    config.setWorkspace.mockImplementation(t.commit)
    store.actions.setLeft({ tab: "map" })
    await vi.advanceTimersByTimeAsync(LAYOUT_SAVE_DELAY_MS)
    expect(bases).toEqual([2, 3])
    expect(t.stored()).toMatchObject({
      filter: { kind: "highpass", low_hz: 2 },
      left: { collapsed: true, tab: "map" },
    })
    stop()
  })

  it("a refused save loads the store's layout even when no view says it changed", async () => {
    // Another writer of the store (another process on the same file) whose
    // change of the workspace alone sends no notice.
    const t = numberedSetup()
    const { mirror, store, config, gets, bases, current, notice } = t
    config.setWorkspace.mockImplementationOnce(
      (patch: Record<string, unknown>, baseRevision: number) => {
        t.importLayout(IMPORTED)
        return t.commit(patch, baseRevision)
      }
    )
    const stop = syncLayout({ store, config, mirror })
    notice()
    gets[0]?.resolve(current())
    await vi.runAllTimersAsync()

    store.actions.setFilter(BANDPASS(5))
    await vi.advanceTimersByTimeAsync(LAYOUT_SAVE_DELAY_MS)
    expect(bases).toEqual([2])
    expect(config.get).toHaveBeenCalledTimes(2)
    gets[1]?.resolve(current())
    await vi.runAllTimersAsync()
    expect(store.getState().filter).toEqual({ kind: "highpass", low_hz: 2 })
    expect(t.stored()).toEqual(IMPORTED)
    stop()
  })

  it("a stopped window takes no import", async () => {
    const { mirror, store, config, gets, current, notice, importLayout } =
      numberedSetup()
    const stop = syncLayout({ store, config, mirror })
    notice()
    gets[0]?.resolve(current())
    await vi.runAllTimersAsync()
    stop()
    importLayout(IMPORTED)
    notice()
    holdLayoutForImport()(true)
    expect(config.get).toHaveBeenCalledTimes(1)
  })
})
