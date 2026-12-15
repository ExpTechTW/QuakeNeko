import { memo, useEffect, useRef } from "react"

import { useAutoLocate } from "@/event/useAutoLocate.ts"
import { useEventLoad } from "@/event/useEventLoad.ts"
import { syncBackgroundRun } from "@/monitor/alert.ts"
import { monitorActive } from "@/monitor/format.ts"
import { RightColumn as RightColumnPane } from "@/panes/RightColumn.tsx"
import { WavePane as WavePaneView } from "@/panes/WavePane.tsx"
import { monitorLayoutPatch, useCompactViewport } from "@/shell/layout.ts"
import { LeftPanel as LeftPanelView } from "@/shell/LeftPanel.tsx"
import { Modals as ModalsView } from "@/shell/Modals.tsx"
import { MonitorAlerts as MonitorAlertsView } from "@/shell/MonitorAlerts.tsx"
import { StatusBar as StatusBarView } from "@/shell/StatusBar.tsx"
import { TopBar as TopBarView } from "@/shell/TopBar.tsx"
import { GlobalKeys as GlobalKeysView } from "@/state/GlobalKeys.tsx"
import type { PageSession } from "@/state/page.ts"
import {
  useActions,
  useAppMode,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"

// App's children take no props (WavePane only `compact`) and read what they
// draw from the stores themselves, so an App re-render (mode, compact,
// monitor state) need not redraw them.
const TopBar = memo(TopBarView)
const LeftPanel = memo(LeftPanelView)
const WavePane = memo(WavePaneView)
const RightColumn = memo(RightColumnPane)
const StatusBar = memo(StatusBarView)
const Modals = memo(ModalsView)
const MonitorAlerts = memo(MonitorAlertsView)
const GlobalKeys = memo(GlobalKeysView)

/** True when the event has picks, an origin or a running job. */
function hasEvent(state: PageSession): boolean {
  const event = state.event
  return (
    event !== null &&
    (event.picks.length > 0 || event.origin !== null || event.pending !== null)
  )
}

/**
 * The page's reactions to the current event: the event load, auto-location,
 * and in the manual window unfolding the 事件 tab and showing a new location
 * on the map. They read the whole event, which changes with every edit, job
 * start and job result, so they live in this leaf that draws nothing instead
 * of in `App`, whose re-render would redraw the whole page.
 * It is App's last child, so its effects still run after the panes' and
 * before App's own, as when they were App's.
 */
function EventEffects() {
  useEventLoad()
  useAutoLocate()
  const mode = useAppMode()
  const actions = useActions()
  const manualHasEvent = useSessionSelector(hasEvent)
  const manualEvent = useSessionSelector((state) => state.event)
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
