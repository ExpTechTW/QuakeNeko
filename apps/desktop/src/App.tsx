import { useEffect, useMemo, useState } from "react"

import {
  TauriEngine,
  taiwanBhzRows,
  type EngineClient,
  type EngineNotice,
  type RowSpec,
  type TimeWindow,
  type WaveFilter,
} from "@/engine/client.ts"
import { decodeFrame, type Frame } from "@/engine/frame.ts"
import { reportToEngine } from "@/engine/report.ts"
import { addRow, initialSession, reduceNotice, type SessionState } from "@/engine/session.ts"
import { isLocale, readLocale, type Locale } from "@/i18n/index.ts"
import { Shell } from "@/shell/Shell.tsx"
import { WaveStage } from "@/wave/WaveStage.tsx"

const VIEWPORT = "main"
const LIVE_SPAN_S = 120
const MIN_QUERY_SPAN_S = 5
const TAIWAN_OFFSET_S = 8 * 3600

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
  const [locale, setLocale] = useState<Locale>(
    () => forcedLocale ?? readLocale()
  )
  const [session, setSession] = useState<SessionState>(initialSession)
  const [clockAt, setClockAt] = useState(0)
  const [frame, setFrame] = useState<Frame | null>(null)
  const [arrivedAt, setArrivedAt] = useState(0)
  const [width, setWidth] = useState(0)
  const [rows, setRows] = useState<RowSpec[]>(() => taiwanBhzRows())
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
  const pxWidth = useDebounced(width, 80)

  useEffect(() => {
    if (forcedLocale && isLocale(forcedLocale)) {
      setLocale(forcedLocale)
    }
  }, [forcedLocale])

  useEffect(() => {
    document.documentElement.lang = locale
  }, [locale])

  useEffect(() => {
    void engine.engineInfo().then(setVersion).catch(() => undefined)
  }, [engine])

  useEffect(() => {
    let cancelled = false
    void engine.subscribeFrames((bytes) => {
      if (cancelled) {
        return
      }
      try {
        const next = decodeFrame(bytes)
        setFrame(next)
        setArrivedAt(performance.now())
      } catch (error) {
        reportToEngine("error", String(error))
      }
    })
    void engine.subscribeEvents((event: EngineNotice) => {
      if (cancelled) {
        return
      }
      setSession((state) => reduceNotice(state, event))
      if (event.type === "stats") {
        setClockAt(performance.now())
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
        window: timeWindow,
        px_width: pxWidth,
        display: {
          utc_offset_secs: TAIWAN_OFFSET_S,
          filter,
          axis_px_width: pxWidth / (window.devicePixelRatio || 1),
        },
      })
    }, 40)
    return () => window.clearTimeout(id)
  }, [engine, filter, pxWidth, rows, timeWindow])

  useEffect(() => {
    return () => {
      void engine.removeViewport(VIEWPORT)
    }
  }, [engine])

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
      onLive={() => setTimeWindow({ kind: "live", span_s: LIVE_SPAN_S })}
      onAddChannel={(nslc) => setRows((current) => addRow(current, nslc))}
    >
      <WaveStage
        engine={engine}
        frame={frame}
        arrivedAt={arrivedAt}
        locale={locale}
        filter={filter}
        onFilter={setFilter}
        timeWindow={timeWindow}
        onTimeWindow={setTimeWindow}
        onWidth={setWidth}
      />
    </Shell>
  )
}

export default App
