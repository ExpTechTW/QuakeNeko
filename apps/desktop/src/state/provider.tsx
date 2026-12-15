import {
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react"

import type {
  AutoEventItem,
  EngineClient,
  EngineNotice,
  EventCommand,
} from "@/engine/client.ts"
import { decodeFrame, type Frame, type Row } from "@/engine/frame.ts"
import { applySavedNtpHost } from "@/engine/ntp.ts"
import { reportToEngine } from "@/engine/report.ts"
import { alertRouter } from "@/engine/session.ts"
import {
  inferSubscriptionsFromRows,
  readSavedSubscriptions,
  readSources,
  startupSourcesOf,
  writeSavedSubscriptions,
  type DataSourceConfig,
} from "@/engine/sources.ts"
import {
  configureCommand,
  readMonitorSettings,
  sameMonitorSettings,
  startMonitorOnce,
  writeMonitorSettings,
} from "@/monitor/settings.ts"
import {
  readLocale,
  translate,
  writeLocale,
  type Locale,
} from "@/i18n/index.ts"
import {
  EngineContext,
  EventActionsContext,
  FramesContext,
  KeysContext,
  LoadContext,
  LocaleContext,
  ModeContext,
  MonitorContext,
  NowContext,
  SessionStoreContext,
  StoreContext,
  type EventActions,
  type LocaleState,
  type MonitorState,
} from "./contexts.ts"
import { KeyRegistry, type PaneKeyHandler } from "./keys.ts"
import { initialPage, reducePage, type PageSession } from "./page.ts"
import { versionLabel } from "./updater.ts"
import {
  activeRowKind,
  commandFor,
  defaultWorkspace,
  groupStationRows,
  loadWorkspace,
  nslcKey,
  WorkspaceStore,
  type BoundActions,
  type ConfirmAction,
  type KeyValueStore,
  type OpenAction,
  type PaneId,
  type WorkspaceState,
} from "./workspace.ts"

export type AppMode = "live" | "manual" | "helicorder"

export {
  savedEventsOf,
  type PageSession,
  type SavedEventsView,
} from "./page.ts"

export interface FrameSlot {
  frame: Frame | null
  arrivedAt: number
}

const EMPTY_SLOT: FrameSlot = { frame: null, arrivedAt: 0 }

/**
 * When a newly arrived frame overwrites an un-painted previous frame before the
 * next `requestAnimationFrame` (e.g. a background live tick landing right after
 * a `SetViewport` spec change in a paused fixed window), carry forward any
 * unconsumed spectrogram sample payloads whose grid dimensions still match so
 * the renderer never misses a `hasPayload` upload.
 */
export function mergeCoalescedSpectroPayloads(prev: Frame, next: Frame): Frame {
  if (prev.helicorder || next.helicorder) {
    return next
  }
  let prevByLabel: Map<string, Row> | null = null
  for (const row of prev.rows) {
    if (
      row.mode === "spectrogram" &&
      row.grid?.hasPayload &&
      row.grid.cols > 0 &&
      row.grid.bins > 0 &&
      row.samples.length >= row.grid.cols * row.grid.bins
    ) {
      if (!prevByLabel) {
        prevByLabel = new Map()
      }
      prevByLabel.set(row.label, row)
    }
  }
  if (!prevByLabel) {
    return next
  }
  let changed = false
  const rows = next.rows.map((row) => {
    if (row.mode !== "spectrogram" || !row.grid || row.grid.hasPayload) {
      return row
    }
    const carry = prevByLabel.get(row.label)
    const cg = carry?.grid
    if (
      !carry ||
      !cg ||
      cg.cols !== row.grid.cols ||
      cg.bins !== row.grid.bins ||
      cg.k0 !== row.grid.k0 ||
      cg.dt !== row.grid.dt
    ) {
      return row
    }
    changed = true
    return {
      ...row,
      samples: carry.samples,
      grid: { ...row.grid, hasPayload: true },
    }
  })
  return changed ? { ...next, rows } : next
}

/** Latest wave and helicorder frames, outside React state so only panes re-render. */
export class FrameStore {
  wave: FrameSlot = EMPTY_SLOT
  heli: FrameSlot = EMPTY_SLOT
  private waveSynced = true
  private readonly waveListeners = new Set<() => void>()
  private readonly heliListeners = new Set<() => void>()

  subscribeWave = (listener: () => void): (() => void) => {
    this.waveListeners.add(listener)
    return () => {
      this.waveListeners.delete(listener)
    }
  }

  subscribeHeli = (listener: () => void): (() => void) => {
    this.heliListeners.add(listener)
    return () => {
      this.heliListeners.delete(listener)
    }
  }

  markSynced(kind: "wave" | "heli", frame: Frame): void {
    if (kind === "wave" && this.wave.frame === frame) {
      this.waveSynced = true
    }
  }

  set(kind: "wave" | "heli", frame: Frame): void {
    if (kind === "wave") {
      const merged =
        !this.waveSynced && this.wave.frame
          ? mergeCoalescedSpectroPayloads(this.wave.frame, frame)
          : frame
      this.wave = { frame: merged, arrivedAt: performance.now() }
      this.waveSynced = false
      for (const listener of this.waveListeners) {
        listener()
      }
    } else {
      this.heli = { frame, arrivedAt: performance.now() }
      for (const listener of this.heliListeners) {
        listener()
      }
    }
  }
}

/**
 * Engine session state outside React state so 1 Hz stats updates only re-render
 * components subscribed to those slices, not the entire workspace tree.
 */
export class SessionStore {
  private state: PageSession = initialPage
  private readonly listeners = new Set<() => void>()

  getState = (): PageSession => this.state

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }

  update(fn: (state: PageSession) => PageSession): PageSession {
    const next = fn(this.state)
    if (Object.is(next, this.state)) {
      return this.state
    }
    this.state = next
    for (const listener of this.listeners) {
      listener()
    }
    return next
  }
}

/**
 * An open the engine has answered: `seq` counts them, `id` is the event it
 * made current. The event panel moves the wave pane to it once.
 */
export interface LoadSignal {
  seq: number
  id: string
}

/** True when removing (or clearing) would lose unsaved edits. */
export function losesEdits(
  event: PageSession["event"],
  action: ConfirmAction
): boolean {
  if (!event) {
    return false
  }
  if (action.kind === "clear_workspace") {
    return event.dirty || event.events.some((item) => item.dirty)
  }
  const item = event.events.find((entry) => entry.id === action.id)
  return (
    (item?.dirty ?? false) || (action.id === event.current_id && event.dirty)
  )
}

const startedSources = new WeakSet<EngineClient>()
const migratedLegacySubs = new WeakSet<EngineClient>()

/** Connects the persisted source list once per engine instance on startup. */
function connectSourcesOnce(
  engine: EngineClient,
  sources: DataSourceConfig[]
): Promise<void> {
  if (startedSources.has(engine)) {
    return Promise.resolve()
  }
  startedSources.add(engine)
  return engine
    .connectSources(sources)
    .then(() => {
      const savedSubs = readSavedSubscriptions()
      if (savedSubs && savedSubs.length > 0) {
        return engine.subscribeChannels(savedSubs)
      }
      return undefined
    })
    .catch((error: unknown) => {
      startedSources.delete(engine)
      throw error
    })
}

function browserStorage(): KeyValueStore | null {
  try {
    return localStorage
  } catch {
    return null
  }
}

function need<T>(value: T | null, name: string): T {
  if (value === null) {
    throw new Error(`${name} must be used inside WorkspaceProvider`)
  }
  return value
}

export function WorkspaceProvider({
  engine,
  mode = "live",
  locale: forcedLocale,
  initial,
  children,
}: {
  engine: EngineClient
  mode?: AppMode
  locale?: Locale
  /** Overrides on top of the persisted workspace (the browser harness uses it). */
  initial?: Partial<WorkspaceState>
  children: ReactNode
}) {
  const [store] = useState(() => {
    if (mode === "manual") {
      const base = defaultWorkspace()
      return new WorkspaceStore(
        {
          ...base,
          rows: [],
          top: { ...base.top, tab: "map", collapsed: false },
          left: { ...base.left, tab: "channels", collapsed: true },
          eventPanel: { ...base.eventPanel, tab: "event", collapsed: true },
          ...initial,
        },
        null
      )
    }
    const storage = browserStorage()
    if (mode === "helicorder") {
      const saved = loadWorkspace(storage)
      const base = defaultWorkspace()
      return new WorkspaceStore(
        {
          ...base,
          rows: [],
          prefs: saved.prefs,
          heli: {
            ...saved.heli,
            follow: false,
            ...initial?.heli,
          },
          ...initial,
        },
        null
      )
    }
    return new WorkspaceStore(
      { ...loadWorkspace(storage), ...initial },
      storage
    )
  })
  const [frames] = useState(() => new FrameStore())
  const [keys] = useState(() => new KeyRegistry())
  const [sessions] = useState(() => new SessionStore())
  const [locale, setLocaleState] = useState<Locale>(
    () => forcedLocale ?? readLocale()
  )
  const intent = useRef<OpenAction | null>(null)
  const [load, setLoad] = useState<LoadSignal | null>(null)
  const [monitorSettings, setMonitorSettingsState] = useState(() =>
    readMonitorSettings()
  )
  const monitorRef = useRef(monitorSettings)
  const [alertHandlers] = useState(
    () => new Set<(event: AutoEventItem) => void>()
  )
  const [routeAlert] = useState(() =>
    alertRouter((item) => {
      for (const handler of alertHandlers) {
        handler(item)
      }
    })
  )

  useEffect(() => {
    if (forcedLocale) {
      setLocaleState(forcedLocale)
    }
  }, [forcedLocale])

  useEffect(() => {
    document.documentElement.lang = locale
  }, [locale])

  useEffect(() => {
    if (mode === "live") {
      applySavedNtpHost(engine)
    }
    void engine
      .engineInfo()
      .then((version) => {
        sessions.update((state) => ({ ...state, version }))
        const label = version ? versionLabel(version) : ""
        const base = label ? `QuakeNeko • ${label}` : "QuakeNeko"
        const suffix =
          mode === "manual"
            ? ` — ${translate(locale, "mode.manual")}`
            : mode === "helicorder"
              ? ` — ${translate(locale, "panel.helicorder")}`
              : ""
        const title = `${base}${suffix}`
        document.title = title
        void import("@tauri-apps/api/window")
          .then(({ getCurrentWindow }) => getCurrentWindow().setTitle(title))
          .catch(() => undefined)
      })
      .catch(() => undefined)
  }, [engine, locale, mode, sessions])

  // Manual mode: accept drag-and-drop of seismic waveform files directly onto the window.
  useEffect(() => {
    if (mode !== "manual") {
      return undefined
    }
    let active = true
    let unlisten: (() => void) | null = null
    void import("@tauri-apps/api/webview")
      .then(({ getCurrentWebview }) =>
        getCurrentWebview().onDragDropEvent((ev) => {
          if (!active || ev.payload.type !== "drop") {
            return
          }
          const paths = ev.payload.paths.filter((p) => p.trim().length > 0)
          if (paths.length > 0) {
            const append = sessions.getState().mseed !== null
            void engine.importMseedPaths(paths, append).catch((error: unknown) => {
              reportToEngine("error", `importMseedPaths: ${String(error)}`)
            })
          }
        })
      )
      .then((fn) => {
        if (active) {
          unlisten = fn
        } else {
          fn()
        }
      })
      .catch(() => undefined)
    return () => {
      active = false
      unlisten?.()
    }
  }, [engine, mode, sessions])

  useEffect(() => {
    let cancelled = false
    void engine.subscribeFrames((bytes) => {
      if (cancelled) {
        return
      }
      try {
        const next = decodeFrame(bytes)
        // The engine keeps its own viewport to load the event scope. Only the
        // page's viewports are drawn.
        if (next.viewport === "analyze") {
          return
        }
        frames.set(next.helicorder ? "heli" : "wave", next)
      } catch (error) {
        reportToEngine("error", String(error))
      }
    })
    void engine
      .subscribeEvents((notice: EngineNotice) => {
        if (cancelled) {
          return
        }
        const prevEvent = sessions.getState().event
        const next = sessions.update((state) => {
          const reduced = reducePage(state, notice)
          return notice.type === "stats"
            ? { ...reduced, clockAt: performance.now() }
            : reduced
        })
        if (mode !== "helicorder" && notice.type === "mseed_loaded") {
          const { channels, t0, t1 } = notice.mseed
          const verticals = channels.filter((c) =>
            c.cha.toUpperCase().endsWith("Z")
          )
          const chosen = verticals.length > 0 ? verticals : channels
          const keys = chosen.map((c) => nslcKey(c))
          store.update((state) => {
            const kind = activeRowKind(state.rows)
            const rows = groupStationRows(keys.map((nslc) => ({ nslc, kind })))
            return {
              ...state,
              rows,
              selection: rows.length > 0 ? [rows[0].nslc] : [],
              anchor: rows[0]?.nslc ?? null,
              left: { ...state.left, collapsed: false },
              window:
                Number.isFinite(t0) && Number.isFinite(t1) && t1 > t0
                  ? { kind: "fixed", t0, t1 }
                  : state.window,
              history: [],
            }
          })
        } else if (
          mode !== "helicorder" &&
          notice.type === "history" &&
          notice.history.state === "ready"
        ) {
          const { channels, t0, t1 } = notice.history
          const verticals = channels.filter((c) =>
            c.cha.toUpperCase().endsWith("Z")
          )
          const chosen = verticals.length > 0 ? verticals : channels
          const keys = chosen.map((c) => nslcKey(c))
          store.update((state) => {
            const kind = activeRowKind(state.rows)
            const rows = groupStationRows(keys.map((nslc) => ({ nslc, kind })))
            return {
              ...state,
              rows,
              selection: rows.length > 0 ? [rows[0].nslc] : [],
              anchor: rows[0]?.nslc ?? null,
              left: { ...state.left, collapsed: false },
              window:
                t0 !== null &&
                t1 !== null &&
                Number.isFinite(t0) &&
                Number.isFinite(t1) &&
                t1 > t0
                  ? { kind: "fixed", t0, t1 }
                  : state.window,
              history: [],
            }
          })
        }
        // An open the engine has answered becomes a load signal: the event
        // panel then moves the wave pane to the event's scope, once.
        const wanted = intent.current
        const event = next.event
        if (wanted && event && event !== prevEvent) {
          if (wanted.kind === "new_event") {
            intent.current = null
          } else {
            let answered = false
            switch (wanted.kind) {
              case "load_catalog_event":
                answered = event.reference?.catalog_id === wanted.id
                break
              case "open_event":
                answered =
                  event.path !== null && wanted.path.endsWith(event.path)
                break
              case "open_auto_event":
                answered = event.auto_id === wanted.id
                break
            }
            if (answered) {
              intent.current = null
              setLoad((previous) => ({
                seq: (previous?.seq ?? 0) + 1,
                id: event.current_id,
              }))
            }
          }
        }
        if (
          mode === "live" &&
          notice.type === "sources" &&
          !migratedLegacySubs.has(engine) &&
          readSavedSubscriptions() === null &&
          notice.sources.some((s) => (s.available_stations ?? 0) > 0)
        ) {
          migratedLegacySubs.add(engine)
          void engine
            .listAvailableStations()
            .then((available) => {
              if (cancelled || available.length === 0) {
                return
              }
              const rowNslcs = store.getState().rows.map((row) => row.nslc)
              const inferred = inferSubscriptionsFromRows(rowNslcs, available)
              writeSavedSubscriptions(inferred)
              if (inferred.length > 0) {
                return engine.subscribeChannels(inferred)
              }
              return undefined
            })
            .catch(() => {
              migratedLegacySubs.delete(engine)
            })
        }
        routeAlert(notice)
      })
      .then(() => {
        if (cancelled || mode !== "live") {
          return
        }
        const savedSources = readSources()
        const startupSources = startupSourcesOf(savedSources)
        if (startupSources.length > 0) {
          void connectSourcesOnce(engine, startupSources).catch(
            (error: unknown) =>
              reportToEngine("error", `sources startup: ${String(error)}`)
          )
        }
        // DESIGN.md "Auto monitor", Contract: configure at startup, then
        // start when autostart is set. Once per engine.
        return startMonitorOnce(engine, monitorRef.current)
      })
      .catch((error: unknown) => {
        reportToEngine("error", `monitor startup: ${String(error)}`)
      })
    return () => {
      cancelled = true
    }
  }, [engine, frames, mode, routeAlert, sessions, store])

  const now = useCallback((): number => {
    const current = sessions.getState()
    if (current.now !== null) {
      const elapsed =
        current.clockAt === 0 ? 0 : (performance.now() - current.clockAt) / 1000
      return current.now + elapsed
    }
    const wave = frames.wave
    if (wave.frame) {
      return wave.frame.now + (performance.now() - wave.arrivedAt) / 1000
    }
    const heli = frames.heli
    if (heli.frame) {
      return heli.frame.now + (performance.now() - heli.arrivedAt) / 1000
    }
    return Number.NaN
  }, [frames, sessions])

  const eventActions = useMemo<EventActions>(() => {
    const command = (cmd: EventCommand) => {
      void engine.event(cmd).catch(() => undefined)
    }
    const send = (action: ConfirmAction) => {
      const cur = sessions.getState().event
      if (
        action.kind === "clear_workspace" ||
        (action.kind === "remove_event" && cur?.current_id === action.id)
      ) {
        store.actions.restoreSavedRows()
      }
      command(commandFor(action))
    }
    return {
      open: (action) => {
        intent.current = action
        if (action.kind === "new_event") {
          setLoad(null)
          store.actions.restoreSavedRows()
        }
        command(commandFor(action))
      },
      send,
      run: (action) => {
        if (losesEdits(sessions.getState().event, action)) {
          // `then` is the field name DESIGN.md gives; it is data, not a promise.
          // oxlint-disable-next-line unicorn/no-thenable
          store.actions.openModal({ kind: "confirm", then: action })
          return
        }
        send(action)
      },
      command,
      returnToLive: () => {
        const cur = sessions.getState().event
        const ws = store.getState()
        const inEvent =
          ws.savedRows !== null ||
          ws.savedWindow !== null ||
          (cur !== null &&
            (cur.auto_id !== null ||
              cur.reference !== null ||
              cur.path !== null ||
              cur.origin !== null ||
              cur.picks.length > 0 ||
              cur.events.length > 1))
        setLoad(null)
        if (inEvent && cur !== null) {
          const anyDirty = cur.events.some((ev) => ev.dirty)
          if (!anyDirty) {
            intent.current = null
            command({ type: "clear_workspace" })
          } else if (
            !cur.dirty &&
            (cur.auto_id !== null ||
              cur.reference !== null ||
              cur.path !== null)
          ) {
            intent.current = null
            command({
              type: "remove_event",
              id: cur.current_id,
              keep_picks: false,
            })
          } else {
            intent.current = { kind: "new_event" }
            command({ type: "new_event" })
          }
        }
        store.actions.goLive()
      },
      sequence: async (cmds) => {
        for (const cmd of cmds) {
          await engine.event(cmd).catch(() => undefined)
        }
      },
    }
  }, [engine, sessions, store])

  const monitor = useMemo<MonitorState>(
    () => ({
      settings: monitorSettings,
      setSettings: (next) => {
        if (sameMonitorSettings(monitorRef.current, next)) {
          return
        }
        monitorRef.current = next
        setMonitorSettingsState(next)
        writeMonitorSettings(next)
        void engine.monitor(configureCommand(next)).catch(() => undefined)
      },
      onAlert: (handler) => {
        alertHandlers.add(handler)
        return () => {
          alertHandlers.delete(handler)
        }
      },
    }),
    [alertHandlers, engine, monitorSettings]
  )

  const localeState = useMemo<LocaleState>(
    () => ({
      locale,
      setLocale: (next) => {
        writeLocale(next)
        setLocaleState(next)
      },
      t: (key) => translate(locale, key),
    }),
    [locale]
  )

  return (
    <ModeContext.Provider value={mode}>
      <EngineContext.Provider value={engine}>
        <StoreContext.Provider value={store}>
          <FramesContext.Provider value={frames}>
            <KeysContext.Provider value={keys}>
              <LocaleContext.Provider value={localeState}>
                <NowContext.Provider value={now}>
                  <EventActionsContext.Provider value={eventActions}>
                    <MonitorContext.Provider value={monitor}>
                      <LoadContext.Provider value={load}>
                        <SessionStoreContext.Provider value={sessions}>
                          {children}
                        </SessionStoreContext.Provider>
                      </LoadContext.Provider>
                    </MonitorContext.Provider>
                  </EventActionsContext.Provider>
                </NowContext.Provider>
              </LocaleContext.Provider>
            </KeysContext.Provider>
          </FramesContext.Provider>
        </StoreContext.Provider>
      </EngineContext.Provider>
    </ModeContext.Provider>
  )
}

export function useAppMode(): AppMode {
  return useContext(ModeContext)
}

/**
 * A slice of the workspace. The selector must return state it was given (or
 * a primitive), not a new object, or the component re-renders forever.
 */
export function useWorkspace<T>(selector: (state: WorkspaceState) => T): T {
  const store = need(useContext(StoreContext), "useWorkspace")
  return useSyncExternalStore(store.subscribe, () => selector(store.getState()))
}

export function useActions(): BoundActions {
  return need(useContext(StoreContext), "useActions").actions
}

/** The store itself, for reading the latest state inside handlers. */
export function useWorkspaceStore(): WorkspaceStore {
  return need(useContext(StoreContext), "useWorkspaceStore")
}

export function useSessionStore(): SessionStore {
  return need(useContext(SessionStoreContext), "useSessionStore")
}

/**
 * A slice of the engine session. The selector must return state it was given
 * (or a primitive), not a new object, so unrelated notices do not re-render
 * the caller.
 */
export function useSessionSelector<T>(selector: (state: PageSession) => T): T {
  const store = useContext(SessionStoreContext)
  return useSyncExternalStore(store ? store.subscribe : noopSubscribe, () =>
    selector(store ? store.getState() : initialPage)
  )
}

function noopSubscribe(): () => void {
  return () => {}
}

export function useSession(): PageSession {
  return useSessionSelector((state) => state)
}

export function useFrameStore(): FrameStore {
  return need(useContext(FramesContext), "useFrameStore")
}

export function useEngine(): EngineClient {
  return need(useContext(EngineContext), "useEngine")
}

export function useLocale(): LocaleState {
  return need(useContext(LocaleContext), "useLocale")
}

export function useEventActions(): EventActions {
  return need(useContext(EventActionsContext), "useEventActions")
}

/** The last open the engine answered, or null before any. */
export function useLoadSignal(): LoadSignal | null {
  return useContext(LoadContext)
}

/** The auto monitor's settings, and the door for its alerts. */
export function useMonitor(): MonitorState {
  return need(useContext(MonitorContext), "useMonitor")
}

/** Calls the latest `handler` for every `monitor_alert` while mounted. */
export function useMonitorAlerts(
  handler: (event: AutoEventItem) => void
): void {
  const { onAlert } = useMonitor()
  const latest = useRef(handler)
  latest.current = handler
  useEffect(() => onAlert((event) => latest.current(event)), [onAlert])
}

/** The engine's now, extrapolated with `performance.now()`. NaN before any. */
export function useEngineNow(): () => number {
  return need(useContext(NowContext), "useEngineNow")
}

export function useKeyRegistry(): KeyRegistry {
  return need(useContext(KeysContext), "useKeyRegistry")
}

export function useWaveFrame(): FrameSlot {
  const frames = need(useContext(FramesContext), "useWaveFrame")
  return useSyncExternalStore(frames.subscribeWave, () => frames.wave)
}

export function useHeliFrame(): FrameSlot {
  const frames = need(useContext(FramesContext), "useHeliFrame")
  return useSyncExternalStore(frames.subscribeHeli, () => frames.heli)
}

/**
 * Registers a pane's key handler while the component is mounted. The
 * dispatcher calls it only when `pane` is the active pane and focus is not
 * in a text field. The latest handler is always used.
 */
export function usePaneKeys(
  pane: PaneId,
  handler: PaneKeyHandler,
  enabled = true
): void {
  const keys = useKeyRegistry()
  const latest = useRef(handler)
  latest.current = handler
  useEffect(() => {
    if (!enabled) {
      return undefined
    }
    return keys.register(pane, (event) => latest.current(event))
  }, [enabled, keys, pane])
}
