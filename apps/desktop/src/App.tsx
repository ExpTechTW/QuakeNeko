import { memo, useEffect, useRef } from "react"

import { useAutoLocate } from "@/event/useAutoLocate.ts"
import { useEventLoad } from "@/event/useEventLoad.ts"
import { RightColumn as RightColumnPane } from "@/panes/RightColumn.tsx"
import { WavePane as WavePaneView } from "@/panes/WavePane.tsx"
import { AppShell } from "@/shell/AppShell.tsx"
import { LeftPanel as LeftPanelView } from "@/shell/LeftPanel.tsx"
import { Modals as ModalsView } from "@/shell/Modals.tsx"
import { MonitorAlerts as MonitorAlertsView } from "@/shell/MonitorAlerts.tsx"
import { StatusBar as StatusBarView } from "@/shell/StatusBar.tsx"
import { TopBar as TopBarView } from "@/shell/TopBar.tsx"
import { GlobalKeys as GlobalKeysView } from "@/state/GlobalKeys.tsx"
import { OperationErrorBanner } from "@/state/operationError.tsx"
import {
  useActions,
  useAppMode,
  useSessionSelector,
} from "@/state/provider.tsx"

// App's children take no props (WavePane only `compact`) and read what they
// draw from the stores themselves, so an App re-render (mode, compact) need
// not redraw them.
const TopBar = memo(TopBarView)
const LeftPanel = memo(LeftPanelView)
const WavePane = memo(WavePaneView)
const RightColumn = memo(RightColumnPane)
const StatusBar = memo(StatusBarView)
const Modals = memo(ModalsView)
const MonitorAlerts = memo(MonitorAlertsView)
const GlobalKeys = memo(GlobalKeysView)

/**
 * The page's reactions to the current event: the event load, auto-location,
 * and in the manual window pointing the map's camera at a new location. The
 * panels are left alone: the left tab, the right column and every fold are
 * the user's (docs/DESIGN.md principle 5), so 地圖 shows the location when
 * the user opens it. They read the whole event, which changes
 * with every edit, job start and job result, so they live in this leaf that
 * draws nothing instead of in `App`, whose re-render would redraw the whole
 * page.
 * It is App's last child, so its effects still run after the panes' and
 * before App's own, as when they were App's.
 */
function EventEffects() {
  useEventLoad()
  useAutoLocate()
  const mode = useAppMode()
  const actions = useActions()
  const manualEvent = useSessionSelector((state) => state.event)
  const prevLocatedKey = useRef<string | null>(null)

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
        actions.focusMap({ lat: origin.lat, lon: origin.lon })
      }
    } else if (!origin) {
      prevLocatedKey.current = null
    }
  }, [actions, manualEvent, mode])

  return null
}

/**
 * The page: the shared frame (`AppShell`: top bar, left panel, wave pane,
 * right column, status bar) with this window's parts. The panels change
 * only when the user changes them: starting or stopping the monitor leaves
 * their tabs, folds and widths alone.
 */
export function App() {
  const mode = useAppMode()

  return (
    <AppShell
      topBar={<TopBar />}
      left={<LeftPanel />}
      centre={<WavePane />}
      compactCentre={<WavePane compact />}
      right={<RightColumn />}
      statusBar={<StatusBar />}
    >
      <Modals />
      {mode === "live" ? <MonitorAlerts /> : null}
      <GlobalKeys />
      <OperationErrorBanner />
      <EventEffects />
    </AppShell>
  )
}

export default App
