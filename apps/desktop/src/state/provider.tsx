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
import { decodeFrame } from "@/engine/frame.ts"
import { reportToEngine } from "@/engine/report.ts"
import { alertRouter } from "@/engine/session.ts"
import { configureCommand, sameMonitorSettings } from "@/monitor/settings.ts"
import { translate } from "@/i18n/index.ts"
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
import {
  attachConfigMirror,
  configActions,
  configMirror,
  useGeneral,
  useSection,
} from "./config.ts"
import { FrameStore, type FrameSlot } from "./frames.ts"
import { noticeHub } from "./hub.ts"
import { KeyRegistry, type PaneKeyHandler } from "./keys.ts"
import { bootLayout, syncLayout } from "./layout.ts"
import { initialPage, reducePage, type PageSession } from "./page.ts"
import { prefsActions, startupSpanOf } from "./prefs.ts"
import { routeWindowDrop } from "./responseDrops.ts"
import type { WorkspaceLayout } from "./sections.ts"
import { versionLabel } from "./updater.ts"
import {
  activeRowKind,
  commandFor,
  defaultWorkspace,
  groupStationRows,
  LAYOUT_SLICES,
  nslcKey,
  settingsOpen,
  withLayout,
  WorkspaceStore,
  type BoundActions,
  type ConfirmAction,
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
export {
  FrameStore,
  mergeCoalescedSpectroPayloads,
  type FrameSlot,
} from "./frames.ts"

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

/**
 * The layout the main window draws its first frame with, and a new
 * helicorder window seeds its view from (docs/STATE.md 3.6): the boot
 * cache's, written by the main window from the engine's replies. Null when
 * the cache holds none (the defaults are drawn until the store's layout
 * loads).
 */
export function firstLayout(boot = configMirror.boot): WorkspaceLayout | null {
  return bootLayout(boot)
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
  initial,
  children,
}: {
  engine: EngineClient
  mode?: AppMode
  /** Overrides on top of the persisted workspace (the browser harness uses it). */
  initial?: Partial<WorkspaceState>
  children: ReactNode
}) {
  // Every window reads the engine's `locate`, `display` and `channel_prefs`
  // sections itself (docs/STATE.md P12, D22, D23): no store holds a copy.
  const [store] = useState(() => {
    if (mode === "manual") {
      // The review desk opens on 資料, where its data loads (a history
      // query within three actions); the right column folded.
      const base = defaultWorkspace()
      return new WorkspaceStore({
        ...base,
        rows: [],
        left: { ...base.left, tab: "data", collapsed: false },
        // The review inspector's event lists start folded under its sections.
        eventPanel: {
          ...base.eventPanel,
          tab: "event",
          collapsed: true,
          open: { ...base.eventPanel.open, events: false },
        },
        ...initial,
      })
    }
    const base = defaultWorkspace()
    const layout = firstLayout()
    if (mode === "helicorder") {
      // Its own view, seeded from the main window's; never persisted.
      return new WorkspaceStore({
        ...base,
        rows: [],
        heli: {
          ...(layout ? { ...layout.heli, end: null } : base.heli),
          follow: false,
          ...initial?.heli,
        },
        ...initial,
      })
    }
    return new WorkspaceStore({
      ...(layout ? withLayout(base, layout) : base),
      ...initial,
    })
  })
  // The main window opens live on the engine's `display.startup_span_s`
  // once its view holds that section; the harness may choose a window.
  const [seedsStartupSpan] = useState(
    () => mode === "live" && initial?.window === undefined
  )
  const [frames] = useState(() => new FrameStore())
  const [keys] = useState(() => new KeyRegistry())
  const [sessions] = useState(() => new SessionStore())
  // The engine's `general` (docs/STATE.md P18): every window shows the
  // same language and follows a change made in any of them (X3).
  const { locale } = useGeneral()
  // The provider sits above its own EngineContext, so it writes through
  // the `engine` prop rather than `useSetGeneral`.
  const general = useMemo(() => prefsActions(engine), [engine])
  const intent = useRef<OpenAction | null>(null)
  const [load, setLoad] = useState<LoadSignal | null>(null)
  // The engine owns the monitor's settings (docs/STATE.md P11): every
  // window reads the same stored copy.
  const monitorSettings = useSection("monitor")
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
    document.documentElement.lang = locale
  }, [locale])

  useEffect(() => {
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

  // Manual mode: files dropped on the window. Waveforms load at once;
  // response files open a dialog asking how to use them. While Settings is
  // open it owns the drop (its responses panel saves them) and this does
  // nothing: decided when the drop comes, from the one modal slot.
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
          void routeWindowDrop(ev.payload.paths, {
            engine,
            owned: settingsOpen(store.getState()),
            append: sessions.getState().mseed !== null,
            askResponses: (paths) => store.actions.askResponses(paths),
            report: (error) => {
              reportToEngine("error", `importMseedPaths: ${String(error)}`)
            },
          })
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
  }, [engine, mode, sessions, store])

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
    // The webview's one notice subscription (state/hub.ts). Listeners added
    // before the first `start` get what the engine sends at subscribe; on a
    // re-run they get the hub's replay, as a new subscription would.
    const hub = noticeHub(engine)
    const stopSession = hub.listen((notice: EngineNotice) => {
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
              answered = event.path !== null && wanted.path.endsWith(event.path)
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
      routeAlert(notice)
    })
    const stopConfig = attachConfigMirror(hub)
    // The engine runs its startup steps itself when it starts, from the
    // store: the saved sources (docs/STATE.md P9), the pins (P10), the NTP
    // server and the monitor, configured and started when autostart is set
    // (P11). Once per engine, so a page that loads again sends nothing (D7).
    void hub.start().catch((error: unknown) => {
      reportToEngine("error", `notices: ${String(error)}`)
    })
    return () => {
      cancelled = true
      stopSession()
      stopConfig()
    }
  }, [engine, frames, mode, routeAlert, sessions, store])

  // Only the main window persists its layout, through the engine's store.
  // The slices the harness set itself stay as it set them.
  const [keepSlices] = useState(() =>
    LAYOUT_SLICES.filter(
      (slice) => initial !== undefined && Object.hasOwn(initial, slice)
    )
  )
  useEffect(() => {
    if (mode !== "live") {
      return undefined
    }
    return syncLayout({
      store,
      config: configActions(engine),
      keep: keepSlices,
    })
  }, [engine, keepSlices, mode, store])

  useEffect(() => {
    if (!seedsStartupSpan) {
      return undefined
    }
    // A one-time seed of this window's view: skipped once the user moved
    // the window before the engine's view arrived.
    const first = store.getState().window
    const seed = (): boolean => {
      const span = startupSpanOf(configMirror.getState())
      if (span === null) {
        return false
      }
      store.update((state) =>
        state.window === first &&
        state.window.kind === "live" &&
        state.window.span_s !== span
          ? { ...state, window: { kind: "live", span_s: span } }
          : state
      )
      return true
    }
    if (seed()) {
      return undefined
    }
    const stop = configMirror.subscribe(() => {
      if (seed()) {
        stop()
      }
    })
    return stop
  }, [seedsStartupSpan, store])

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
    // The user starts an automatic pick in this review desk: the desk shows
    // 地圖 and 4 定位 as the command goes (docs/UI_REDESIGN.md, decision 7).
    // Only here; the monitor picks inside the engine and sends nothing.
    const sending = (cmd: EventCommand) => {
      if (mode === "manual" && cmd.type === "auto_pick") {
        store.actions.showAutoPickLayout()
      }
    }
    const command = (cmd: EventCommand) => {
      sending(cmd)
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
          sending(cmd)
          await engine.event(cmd).catch(() => undefined)
        }
      },
    }
  }, [engine, mode, sessions, store])

  const monitor = useMemo<MonitorState>(
    () => ({
      settings: monitorSettings,
      // Only sends: the shell validates and stores the settings, then every
      // window gets them back in its `config` notice (docs/STATE.md P11).
      setSettings: (next) => {
        if (sameMonitorSettings(monitorSettings, next)) {
          return
        }
        engine.monitor(configureCommand(next)).catch((error: unknown) => {
          reportToEngine("error", `monitor settings: ${String(error)}`)
        })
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
        void general.setGeneral({ locale: next })
      },
      t: (key) => translate(locale, key),
    }),
    [general, locale]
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
