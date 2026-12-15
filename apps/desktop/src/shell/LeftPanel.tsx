import { useState } from "react"
import {
  ChevronLeftIcon,
  ChevronRightIcon,
  ListTreeIcon,
  MapIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { MapStage } from "@/map/MapStage.tsx"
import {
  useActions,
  useLocale,
  useWorkspace,
} from "@/state/provider.tsx"
import type { LeftTab } from "@/state/workspace.ts"
import { cn } from "cn"
import { ChannelsTab } from "./ChannelsTab.tsx"
import { useSideWidth } from "./useSideWidth.ts"

const TABS: { id: Exclude<LeftTab, "log">; label: string; Icon: typeof MapIcon }[] = [
  { id: "channels", label: "panel.channels", Icon: ListTreeIcon },
  { id: "map", label: "panel.map", Icon: MapIcon },
]

const WIDTH = {
  defaultPx: 320,
  minPx: 240,
  maxPx: 680,
  edge: "right",
} as const

/**
 * Full-height left column: 頻道 · 地圖 on the same tab bar, with a resizable
 * right edge and a 28 px collapsed icon rail.
 */
export function LeftPanel() {
  const { t } = useLocale()
  const actions = useActions()
  const left = useWorkspace((state) => state.left)
  const activeTab: Exclude<LeftTab, "log"> =
    left.tab === "map" ? "map" : "channels"

  const { width, panelRef, dragging, handle } = useSideWidth(WIDTH)
  // MapLibre (WebGL context, worker, style and tiles) is built the first time
  // the map tab shows, then kept mounted so it retains its context and camera
  // across tab switches.
  const mapVisible = !left.collapsed && activeTab === "map"
  const [mapMounted, setMapMounted] = useState(mapVisible)
  if (mapVisible && !mapMounted) {
    setMapMounted(true)
  }

  if (left.collapsed) {
    return (
      <aside
        data-left-panel
        data-panel-collapsed="true"
        className="flex w-7 shrink-0 flex-col items-center gap-0.5 border-r bg-panel py-1"
      >
        <Button
          data-ui="control"
          data-panel-toggle
          size="icon"
          variant="ghost"
          aria-label={t("panel.expand")}
          onClick={() => actions.setLeft({ collapsed: false })}
        >
          <ChevronRightIcon />
        </Button>
        {TABS.map(({ id, label, Icon }) => (
          <Button
            key={id}
            data-ui="control"
            data-tab={id}
            size="icon"
            variant="ghost"
            aria-label={t(label)}
            title={t(label)}
            className="relative"
            onClick={() => actions.setLeft({ tab: id, collapsed: false })}
          >
            <Icon className="size-3.5" />
          </Button>
        ))}
      </aside>
    )
  }

  return (
    <aside
      ref={panelRef}
      data-left-panel
      data-panel-collapsed="false"
      className="relative flex min-h-0 shrink-0 flex-col border-r bg-panel"
      style={{ width }}
    >
      <div className="flex h-[30px] shrink-0 items-center gap-0.5 border-b px-1">
        {TABS.map(({ id, label }) => (
          <Button
            key={id}
            data-ui="control"
            data-tab={id}
            size="xs"
            variant={activeTab === id ? "secondary" : "ghost"}
            aria-pressed={activeTab === id}
            onClick={() => actions.setLeft({ tab: id, collapsed: false })}
          >
            {t(label)}
          </Button>
        ))}
        <div className="min-w-0 flex-1" />
        <Button
          data-ui="control"
          data-panel-toggle
          size="icon"
          variant="ghost"
          aria-label={t("panel.collapse")}
          onClick={() => actions.setLeft({ collapsed: true })}
        >
          <ChevronLeftIcon />
        </Button>
      </div>

      <div
        data-panel="map"
        className={
          activeTab === "map" ? "flex min-h-0 flex-1 flex-col" : "hidden"
        }
      >
        {mapMounted ? <MapStage visible={mapVisible} /> : null}
      </div>
      {activeTab === "channels" ? (
        <div data-panel="channels" className="flex min-h-0 flex-1 flex-col">
          <ChannelsTab />
        </div>
      ) : null}

      {/* Right-edge column width resize handle */}
      <div
        role="separator"
        aria-orientation="vertical"
        data-left-splitter
        className={cn(
          "absolute inset-y-0 -right-[2px] z-20 w-[5px] cursor-col-resize hover:bg-accent/50",
          dragging && "bg-accent"
        )}
        {...handle}
      />
    </aside>
  )
}
