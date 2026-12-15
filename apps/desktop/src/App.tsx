import { useEffect, useRef } from "react"

import { useAutoLocate } from "@/event/useAutoLocate.ts"
import { useEventLoad } from "@/event/useEventLoad.ts"
import { syncBackgroundRun } from "@/monitor/alert.ts"
import { monitorActive } from "@/monitor/format.ts"
import { RightColumn } from "@/panes/RightColumn.tsx"
import { WavePane } from "@/panes/WavePane.tsx"
import { monitorLayoutPatch, useCompactViewport } from "@/shell/layout.ts"
import { LeftPanel } from "@/shell/LeftPanel.tsx"
import { Modals } from "@/shell/Modals.tsx"
import { MonitorAlerts } from "@/shell/MonitorAlerts.tsx"
import { StatusBar } from "@/shell/StatusBar.tsx"
import { TopBar } from "@/shell/TopBar.tsx"
import { GlobalKeys } from "@/state/GlobalKeys.tsx"
import {
  useActions,
  useAppMode,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"

/**
 * The page's reactions to the current event: the event load, auto-location,
 * and in the manual window unfolding the 事件 tab and showing a new location
 * on the map. They read the whole event, which changes with every event
 * notice (job progress up to 10 Hz), so they live in this leaf that draws
 * nothing instead of in `App`, whose re-render would redraw the whole page.
 * It is App's last child, so its effects still run after the panes' and
 * before App's own, as when they were App's.
 */
function EventEffects() {
  useEventLoad()
  useAutoLocate()
  const mode = useAppMode()
  const actions = useActions()
  const manualEvent = useSessionSelector((state) => state.event)
  const manualHasEvent =
    manualEvent !== null &&
    (manualEvent.picks.length > 0 ||
      manualEvent.origin !== null ||
      manualEvent.pending !== null)
  const prevManualHasEvent = useRef(false)
  const prevLocatedKey = useRef<string | null>(null)

  useEffect(() => {
    if (mode !== "manual") {
      return
    }
    if (manualHasEvent && !prevManualHasEvent.current) {
      actions.setEventPanel({ tab: "event", collapsed: false })
    }
    prevManualHasEvent.current = manualHasEvent
  }, [actions, manualHasEvent, mode])

  useEffect(() => {
    if (mode !== "manual") {
      return
    }
    const origin = manualEvent?.origin ?? null
    if (
      origin &&
      origin.lat !== null &&
      origin.lon !== null &&
      Number.isFinite(origin.lat) &&
      Number.isFinite(origin.lon) &&
      manualEvent?.pending === null
    ) {
      const timeKey =
        origin.time !== null && Number.isFinite(origin.time)
          ? origin.time.toFixed(3)
          : ""
      const key = `${manualEvent.current_id}:${timeKey}:${origin.lat.toFixed(4)}:${origin.lon.toFixed(4)}`
      if (prevLocatedKey.current !== key) {
        prevLocatedKey.current = key
        actions.showOnMap({ lat: origin.lat, lon: origin.lon })
      }
    } else if (!origin) {
      prevLocatedKey.current = null
    }
  }, [actions, manualEvent, mode])

  return null
}

/**
 * 3-column layout: LeftPanel (頻道 · 地圖 · 紀錄), Centre (WavePane),
 * RightColumn (定位 · 事件). When the window shrinks below the threshold
 * needed for side panels, collapses into a clean full-window waveform monitor.
 */
export function App() {
  const mode = useAppMode()
  const actions = useActions()
  const compact = useCompactViewport()
  const runInBackground = useWorkspace((state) => state.prefs.runInBackground)
  const monitorState = useSessionSelector(
    (state) => state.monitor?.state ?? null
  )
  const prevMonitorActive = useRef<boolean | null>(null)

  useEffect(() => {
    if (mode === "live") {
      syncBackgroundRun(runInBackground)
    }
  }, [mode, runInBackground])

  useEffect(() => {
    if (mode !== "live" || monitorState === null) {
      return
    }
    const active = monitorActive(monitorState)
    if (prevMonitorActive.current === active) {
      return
    }
    prevMonitorActive.current = active
    const patch = monitorLayoutPatch(active)
    actions.setLeft(patch.left)
    actions.setEventPanel(patch.eventPanel)
  }, [actions, mode, monitorState])

  return (
    <div
      data-app-mode={mode}
      data-compact={compact ? "true" : "false"}
      className="flex h-svh flex-col overflow-hidden bg-background text-[12px] text-foreground"
    >
      {compact ? (
        <main className="flex min-h-0 min-w-0 flex-1 flex-col">
          <WavePane compact />
        </main>
      ) : (
        <>
          <TopBar />
          <div className="flex min-h-0 flex-1">
            <LeftPanel />
            <main className="flex min-h-0 min-w-0 flex-1 flex-col">
              <WavePane />
            </main>
            <RightColumn />
          </div>
          <StatusBar />
        </>
      )}
      <Modals />
      {mode === "live" ? <MonitorAlerts /> : null}
      <GlobalKeys />
      <EventEffects />
    </div>
  )
}

export default App
