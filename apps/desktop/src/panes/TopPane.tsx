import { useState, type CSSProperties } from "react"
import { ChevronDownIcon, ChevronUpIcon } from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { MapStage } from "@/map/MapStage.tsx"
import {
  useActions,
  useAppMode,
  useLocale,
  useWorkspace,
} from "@/state/provider.tsx"
import type { TopTab } from "@/state/workspace.ts"
import { HelicorderStage } from "@/wave/HelicorderStage.tsx"
import { PaneFrame } from "./PaneFrame.tsx"

const TABS: { id: TopTab; label: string }[] = [
  { id: "helicorder", label: "panel.helicorder" },
  { id: "map", label: "panel.map" },
]

/**
 * 連續記錄圖 | 地圖. A segmented control picks the tab; the rest of the
 * toolbar belongs to the tab. `⌃` collapses the pane to its toolbar.
 */
export function TopPane({
  className,
  style,
}: {
  className?: string
  style?: CSSProperties
}) {
  const mode = useAppMode()
  const top = useWorkspace((state) => state.top)
  const effectiveTab: TopTab = mode !== "live" ? "map" : top.tab
  // The map is costly to build: once shown it stays mounted, hidden when unused.
  const [mapMounted, setMapMounted] = useState(
    effectiveTab === "map" && !top.collapsed
  )
  if (effectiveTab === "map" && !top.collapsed && !mapMounted) {
    setMapMounted(true)
  }
  const start = <TabSwitch />
  const end = <CollapseButton />
  return (
    <PaneFrame pane="top" className={className} style={style}>
      {top.collapsed ? (
        <div className="flex h-[30px] shrink-0 items-center gap-2 border-b bg-panel px-2">
          {start}
          <div className="min-w-0 flex-1" />
          {end}
        </div>
      ) : null}
      {!top.collapsed && effectiveTab === "helicorder" ? (
        <HelicorderStage toolbarStart={start} toolbarEnd={end} />
      ) : null}
      {mapMounted ? (
        <div
          className={
            effectiveTab === "map" && !top.collapsed
              ? "flex min-h-0 flex-1 flex-col"
              : "hidden"
          }
        >
          <MapStage
            toolbarStart={start}
            toolbarEnd={end}
            visible={effectiveTab === "map" && !top.collapsed}
          />
        </div>
      ) : null}
    </PaneFrame>
  )
}

function TabSwitch() {
  const { t } = useLocale()
  const mode = useAppMode()
  const actions = useActions()
  const top = useWorkspace((state) => state.top)
  const tabs = mode !== "live" ? TABS.filter((item) => item.id === "map") : TABS
  const activeTab: TopTab = mode !== "live" ? "map" : top.tab
  return (
    <div
      role="group"
      aria-label={t("top.tabs")}
      data-top-tabs
      className="flex shrink-0 items-center rounded-[3px] border p-px"
    >
      {tabs.map((item) => (
        <Button
          key={item.id}
          data-ui="control"
          data-top-tab={item.id}
          size="xs"
          variant={activeTab === item.id ? "secondary" : "ghost"}
          aria-pressed={activeTab === item.id}
          className="h-5"
          onClick={() => actions.setTop({ tab: item.id, collapsed: false })}
        >
          {t(item.label)}
        </Button>
      ))}
    </div>
  )
}

function CollapseButton() {
  const { t } = useLocale()
  const actions = useActions()
  const collapsed = useWorkspace((state) => state.top.collapsed)
  return (
    <Button
      data-ui="control"
      data-top-collapse
      size="icon"
      variant="ghost"
      aria-label={collapsed ? t("top.expand") : t("top.collapse")}
      title={collapsed ? t("top.expand") : t("top.collapse")}
      onClick={() => actions.setTop({ collapsed: !collapsed })}
    >
      {collapsed ? <ChevronDownIcon /> : <ChevronUpIcon />}
    </Button>
  )
}
