import { useEffect, useMemo, useRef, useState } from "react"

import {
  TauriEngine,
  taiwanBhzRows,
  type EngineClient,
  type EngineNotice,
  type EventCommand,
  type EventView,
  type Nslc,
  type RowSpec,
  type TimeWindow,
  type WaveFilter,
} from "@/engine/client.ts"
import { decodeFrame, type Frame } from "@/engine/frame.ts"
import { reportToEngine } from "@/engine/report.ts"
import {
  addRow,
  initialSession,
  reduceNotice,
  removeRow,
  sameNslc,
  type SessionState,
} from "@/engine/session.ts"
import { isLocale, readLocale, type Locale } from "@/i18n/index.ts"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Inspector } from "@/event/Inspector.tsx"
import { applySavedNtpHost, writeNtpHost } from "@/engine/ntp.ts"
import { MapStage } from "@/map/MapStage.tsx"
import { JobBar } from "@/shell/JobBar.tsx"
import { Shell, type StageView } from "@/shell/Shell.tsx"
import { HelicorderStage } from "@/wave/HelicorderStage.tsx"
import { WaveStage } from "@/wave/WaveStage.tsx"
import { cn } from "cn"

const VIEWPORT = "main"
// Real traces lag by about a minute, so two minutes leaves the right half blank.
const LIVE_SPAN_S = 300
const MIN_QUERY_SPAN_S = 5

function selectionAfterRemoval(
  selected: number | null,
  removed: number,
  nextLength: number
): number | null {
  if (nextLength <= 0 || selected === null) {
    return null
  }
  if (selected > removed) {
    return selected - 1
  }
  if (selected === removed) {
    return Math.min(removed, nextLength - 1)
  }
  return selected
}

function useDebounced(value: number, delay: number): number {
  const [debounced, setDebounced] = useState(value)
  useEffect(() => {
    const id = window.setTimeout(() => setDebounced(value), delay)
    return () => window.clearTimeout(id)
  }, [delay, value])
  return debounced
}

export function App({
  client,
  locale: forcedLocale,
}: {
  client?: EngineClient
  locale?: Locale
}) {
  const engine = useMemo(() => client ?? new TauriEngine(), [client])
  const { offsetSeconds } = useTimeZone()
  const [locale, setLocale] = useState<Locale>(
    () => forcedLocale ?? readLocale()
  )
  const [session, setSession] = useState<SessionState>(initialSession)
  const [clockAt, setClockAt] = useState(0)
  const [frame, setFrame] = useState<Frame | null>(null)
  const [arrivedAt, setArrivedAt] = useState(0)
  const [heliFrame, setHeliFrame] = useState<Frame | null>(null)
  const [heliArrivedAt, setHeliArrivedAt] = useState(0)
  const [width, setWidth] = useState(0)
  const [rows, setRows] = useState<RowSpec[]>(() => {
    const params = new URLSearchParams(location.search)
    return params.get("rows") === "0" ? [] : taiwanBhzRows()
  })
  const [selected, setSelected] = useState<number | null>(null)
  const [heliPick, setHeliPick] = useState<Nslc | null>(null)
  const [filter, setFilter] = useState<WaveFilter>("none")
  const [timeWindow, setTimeWindow] = useState<TimeWindow>(() => {
    const params = new URLSearchParams(location.search)
    const span = Number(params.get("span"))
    const width =
      Number.isFinite(span) && span >= MIN_QUERY_SPAN_S ? span : LIVE_SPAN_S
    if (params.has("fixed")) {
      return { kind: "fixed", t0: 0, t1: width }
    }
    return { kind: "live", span_s: width }
  })
  const [version, setVersion] = useState("")
  const [event, setEvent] = useState<EventView | null>(null)
  const [view, setView] = useState<StageView>("waves")
  const [mapMounted, setMapMounted] = useState(false)
  const visibleEdges = useRef({ left: 0, span: LIVE_SPAN_S })
  const eventMode = useRef<string | null>(null)
  const pxWidth = useDebounced(width, 80)
  const analyzing = event?.mode === "analyze"
  const locked = event?.pending != null
  const shownWindow = useMemo<TimeWindow>(() => {
    if (analyzing && event?.window) {
      return { kind: "fixed", t0: event.window.t0, t1: event.window.t1 }
    }
    return timeWindow
  }, [analyzing, event, timeWindow])

  useEffect(() => {
    if (forcedLocale && isLocale(forcedLocale)) {
      setLocale(forcedLocale)
    }
  }, [forcedLocale])

  useEffect(() => {
    document.documentElement.lang = locale
  }, [locale])

  useEffect(() => {
    void engine
      .engineInfo()
      .then(setVersion)
      .catch(() => undefined)
  }, [engine])

  useEffect(() => {
    applySavedNtpHost(engine)
  }, [engine])

  useEffect(() => {
    let cancelled = false
    void engine.subscribeFrames((bytes) => {
      if (cancelled) {
        return
      }
      try {
        const next = decodeFrame(bytes)
        // The engine keeps its own viewport to fetch an event's window. Only
        // the main viewport is on screen.
        if (next.viewport === "analyze") {
          return
        }
        if (next.helicorder) {
          setHeliFrame(next)
          setHeliArrivedAt(performance.now())
        } else {
          setFrame(next)
          setArrivedAt(performance.now())
        }
      } catch (error) {
        reportToEngine("error", String(error))
      }
    })
    void engine.subscribeEvents((notice: EngineNotice) => {
      if (cancelled) {
        return
      }
      setSession((state) => reduceNotice(state, notice))
      if (notice.type === "stats") {
        setClockAt(performance.now())
      }
      if (notice.type === "event") {
        if (
          notice.event.mode === "analyze" &&
          eventMode.current !== "analyze"
        ) {
          setView("waves")
        }
        eventMode.current = notice.event.mode
        setEvent(notice.event)
      }
    })
    return () => {
      cancelled = true
    }
  }, [engine])

  useEffect(() => {
    if (pxWidth <= 0) {
      return undefined
    }
    const id = window.setTimeout(() => {
      void engine.setViewport({
        id: VIEWPORT,
        rows,
        window: shownWindow,
        px_width: pxWidth,
        display: {
          utc_offset_secs: offsetSeconds,
          filter,
          axis_px_width: pxWidth / (window.devicePixelRatio || 1),
        },
      })
    }, 40)
    return () => window.clearTimeout(id)
  }, [engine, filter, offsetSeconds, pxWidth, rows, shownWindow])

  useEffect(() => {
    return () => {
      void engine.removeViewport(VIEWPORT)
    }
  }, [engine])

  function dropChannel(nslc: Nslc) {
    const index = rows.findIndex((row) => sameNslc(row.nslc, nslc))
    setRows((current) => removeRow(current, nslc))
    if (index >= 0) {
      setSelected((current) =>
        selectionAfterRemoval(current, index, rows.length - 1)
      )
    }
  }

  const followed =
    (selected !== null ? rows[selected]?.nslc : undefined) ??
    rows[0]?.nslc ??
    null
  const heliChannel = heliPick ?? followed
  const jobBar = (
    <JobBar
      event={event}
      locale={locale}
      onCancel={() => {
        void engine.event({ type: "cancel_job" })
      }}
    />
  )

  return (
    <Shell
      session={session}
      clockAt={clockAt}
      locale={locale}
      onLocale={setLocale}
      version={version}
      onConnect={() => {
        void engine.connect()
      }}
      onDisconnect={() => {
        void engine.disconnect()
      }}
      onQuit={() => {
        void engine.quit()
      }}
      onAddChannel={(nslc) => setRows((current) => addRow(current, nslc))}
      onRemoveChannel={dropChannel}
      channels={rows.map((row) => row.nslc)}
      onEvent={(command: EventCommand) => {
        void engine.event(command)
      }}
      onSetNtp={async (host) => {
        const trimmed = host.trim()
        await engine.setNtpServer(trimmed)
        writeNtpHost(trimmed)
      }}
      mode={analyzing ? "analyze" : "monitor"}
      event={event}
      onMonitor={() => {
        void engine.event({ type: "close_event" })
      }}
      onAnalyze={() => {
        const { left, span } = visibleEdges.current
        void engine.event({
          type: "analyze_window",
          channels: rows.map((row) => row.nslc),
          t0: left,
          t1: left + span,
        })
      }}
      view={view}
      onView={(next) => {
        if (next === "map") {
          setMapMounted(true)
        }
        setView(next)
      }}
    >
      <div className="flex min-h-0 min-w-0 flex-1">
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          <div className="relative min-h-0 flex-1">
            <div
              className={cn(
                "absolute inset-0 flex min-h-0 flex-col",
                view !== "waves" && "hidden"
              )}
            >
              <WaveStage
                engine={engine}
                frame={frame}
                arrivedAt={arrivedAt}
                locale={locale}
                filter={filter}
                onFilter={setFilter}
                timeWindow={shownWindow}
                onTimeWindow={setTimeWindow}
                onWidth={setWidth}
                analyzing={analyzing}
                visibleEdgesRef={visibleEdges}
                onAnalyzeWindow={(t0, t1) => {
                  void engine.event({
                    type: "analyze_window",
                    channels: rows.map((row) => row.nslc),
                    t0,
                    t1,
                  })
                }}
                onPlacePick={(row, phase, time) => {
                  const r = rows[row]
                  if (r) {
                    void engine.event({
                      type: "place_pick",
                      nslc: r.nslc,
                      phase,
                      time,
                    })
                  }
                }}
                onEditPick={(row, command) => {
                  const r = rows[row]
                  if (r) {
                    void engine.event({ ...command, nslc: r.nslc })
                  }
                }}
                onEventCommand={(command) => {
                  void engine.event(command)
                }}
                kinds={rows.map((row) => row.kind)}
                selected={selected}
                onSelect={setSelected}
                onOpenHelicorder={(index) => {
                  const row = rows[index]
                  if (!row) {
                    return
                  }
                  setHeliPick(row.nslc)
                  setView("helicorder")
                }}
                onRemoveRow={(index) => {
                  const row = rows[index]
                  if (row) {
                    dropChannel(row.nslc)
                  }
                }}
                active={view === "waves"}
                onRowKind={(index, kind) => {
                  setRows((current) =>
                    current.map((row, rowIndex) =>
                      index === null || rowIndex === index
                        ? { ...row, kind }
                        : row
                    )
                  )
                }}
                locked={locked}
                jobBar={view === "waves" ? jobBar : null}
              />
            </div>
            {mapMounted ? (
              <div
                className={cn("absolute inset-0", view !== "map" && "hidden")}
              >
                <MapStage
                  locale={locale}
                  stations={session.stations}
                  origin={event?.origin ?? null}
                  catalog={session.catalog?.items ?? []}
                  channels={rows.map((row) => row.nslc)}
                  visible={view === "map"}
                  jobBar={view === "map" ? jobBar : null}
                  onAnalyzeCatalog={(id) => {
                    const next = rows.map((row) => row.nslc)
                    if (next.length === 0) {
                      return
                    }
                    void engine.event({
                      type: "analyze_catalog_event",
                      id,
                      channels: next,
                    })
                    setView("waves")
                  }}
                />
              </div>
            ) : null}
            {view === "helicorder" ? (
              <div className="absolute inset-0">
                <HelicorderStage
                  engine={engine}
                  frame={heliFrame}
                  arrivedAt={heliArrivedAt}
                  locale={locale}
                  stations={session.stations}
                  channel={heliChannel}
                  onPick={setHeliPick}
                  onOpenWaves={(t) => {
                    setTimeWindow({ kind: "fixed", t0: t - 60, t1: t + 60 })
                    setView("waves")
                  }}
                  jobBar={view === "helicorder" ? jobBar : null}
                />
              </div>
            ) : null}
          </div>
        </div>
        {analyzing && event ? (
          <Inspector
            event={event}
            locale={locale}
            locked={locked}
            onEvent={(cmd) => {
              void engine.event(cmd)
            }}
          />
        ) : null}
      </div>
    </Shell>
  )
}

export default App
