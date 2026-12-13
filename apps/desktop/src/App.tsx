import { RightColumn } from "@/panes/RightColumn.tsx"
import { WavePane } from "@/panes/WavePane.tsx"
import { LeftPanel } from "@/shell/LeftPanel.tsx"
import { Modals } from "@/shell/Modals.tsx"
import { MonitorAlerts } from "@/shell/MonitorAlerts.tsx"
import { StatusBar } from "@/shell/StatusBar.tsx"
import { TopBar } from "@/shell/TopBar.tsx"
import { GlobalKeys } from "@/state/GlobalKeys.tsx"
import { useAppMode } from "@/state/provider.tsx"

/**
 * 3-column layout: LeftPanel (頻道 · 地圖 · 紀錄), Centre (WavePane),
 * RightColumn (定位 · 事件).
 */
export function App() {
  const mode = useAppMode()
  return (
    <div
      data-app-mode={mode}
      className="flex h-svh flex-col overflow-hidden bg-background text-[12px] text-foreground"
    >
      <TopBar />
      <div className="flex min-h-0 flex-1">
        <LeftPanel />
        <main className="flex min-h-0 min-w-0 flex-1 flex-col">
          <WavePane />
        </main>
        <RightColumn />
      </div>
      <StatusBar />
      <Modals />
      {mode === "live" ? <MonitorAlerts /> : null}
      <GlobalKeys />
    </div>
  )
}

export default App
