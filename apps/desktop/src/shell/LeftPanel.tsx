import { useState } from "react"
import {
  ChevronLeftIcon,
  ChevronRightIcon,
  DatabaseIcon,
  ListTreeIcon,
  MapIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Tabs, TabsList, TabsPanel, TabsTab } from "@/components/ui/tabs.tsx"
import { MapStage } from "@/map/MapStage.tsx"
import {
  useActions,
  useAppMode,
  useLocale,
  useWorkspace,
} from "@/state/provider.tsx"
import { LEFT_WIDTH, type LeftTab } from "@/state/workspace.ts"
import { cn } from "cn"
import { ChannelsTab } from "./ChannelsTab.tsx"
import { ManualSourceBar } from "./ManualSourceBar.tsx"
import { useSideWidth } from "./useSideWidth.ts"

type ShownTab = Exclude<LeftTab, "log">

interface TabDef {
  id: ShownTab
  label: string
  Icon: typeof MapIcon
}

const CHANNELS: TabDef = {
  id: "channels",
  label: "panel.channels",
  Icon: ListTreeIcon,
}
const MAP: TabDef = { id: "map", label: "panel.map", Icon: MapIcon }
const DATA: TabDef = {
  id: "data",
  label: "review.shell.data_tab",
  Icon: DatabaseIcon,
}

/** The live window: 頻道 · 地圖. */
const LIVE_TABS = [CHANNELS, MAP]
/** The review desk: 資料 (history query, file import) first. */
const DESK_TABS = [DATA, CHANNELS, MAP]

const WIDTH = { ...LEFT_WIDTH, edge: "right" } as const

/**
 * Full-height left column, with a resizable right edge (the width is the
 * workspace's `leftWidthPx`) and a 28 px collapsed icon rail. The live
 * window shows 頻道 · 地圖; the review desk 資料 · 頻道 · 地圖, where 資料
 * holds its history query and file import (`ManualSourceBar`).
 */
export function LeftPanel() {
  const { t } = useLocale()
  const actions = useActions()
  const desk = useAppMode() === "manual"
  const TABS = desk ? DESK_TABS : LIVE_TABS
  const left = useWorkspace((state) => state.left)
  const activeTab: ShownTab =
    left.tab === "map"
      ? "map"
      : left.tab === "data" && desk
        ? "data"
        : "channels"

  const width = useWorkspace((state) => state.leftWidthPx)
  const { panelRef, dragging, handle } = useSideWidth(
    WIDTH,
    width,
    actions.setLeftWidth
  )
  // MapLibre (WebGL context, worker, style and tiles) is built the first time
  // the map tab shows, then kept mounted so it retains its context and camera
  // across tab switches.
  const mapVisible = !left.collapsed && activeTab === "map"
  const [mapMounted, setMapMounted] = useState(mapVisible)
  if (mapVisible && !mapMounted) {
    setMapMounted(true)
  }
  // 資料 keeps its panel, hidden, once shown too: the query being typed
  // stays while 頻道 or 地圖 shows. What must outlive a fold (a hand-off,
  // a fetch already made) is the desk's (src/state/review.ts).
  const dataVisible = !left.collapsed && activeTab === "data"
  const [dataMounted, setDataMounted] = useState(dataVisible)
  if (dataVisible && !dataMounted) {
    setDataMounted(true)
  }

  const selectTab = (tab: ShownTab) =>
    actions.setLeft({ tab, collapsed: false })

  if (left.collapsed) {
    return (
      <aside
        data-left-panel
        data-panel-collapsed="true"
        className="flex w-[calc(var(--control-h)+6px)] shrink-0 flex-col items-center gap-0.5 border-r bg-panel py-1"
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
            onClick={() => selectTab(id)}
          >
            <Icon className="size-3.5" />
          </Button>
        ))}
      </aside>
    )
  }

  return (
    <Tabs
      value={activeTab}
      onValueChange={(tab: ShownTab) => selectTab(tab)}
      render={<aside ref={panelRef} />}
      data-left-panel
      data-panel-collapsed="false"
      className="relative flex min-h-0 shrink-0 flex-col border-r bg-panel"
      style={{ width }}
    >
      <div
        data-tab-bar
        className="flex h-(--toolbar-h) shrink-0 items-center gap-0.5 border-b px-1"
      >
        <TabsList className="flex items-center gap-0.5">
          {TABS.map(({ id, label }) => (
            <TabsTab
              key={id}
              look="bar"
              value={id}
              data-ui="control"
              data-tab={id}
              onClick={
                // A click on the selected tab changes no value; it still
                // stores the tab, as before.
                id === activeTab ? () => selectTab(id) : undefined
              }
            >
              {t(label)}
            </TabsTab>
          ))}
        </TabsList>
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

      {desk ? (
        <TabsPanel
          value="data"
          keepMounted
          data-panel="data"
          className={
            activeTab === "data" ? "flex min-h-0 flex-1 flex-col" : "hidden"
          }
        >
          {dataMounted ? <ManualSourceBar /> : null}
        </TabsPanel>
      ) : null}
      {/* The map keeps its panel, hidden, once built (see above). */}
      <TabsPanel
        value="map"
        keepMounted
        data-panel="map"
        className={
          activeTab === "map" ? "flex min-h-0 flex-1 flex-col" : "hidden"
        }
      >
        {mapMounted ? <MapStage visible={mapVisible} /> : null}
      </TabsPanel>
      {activeTab === "channels" ? (
        <TabsPanel
          value="channels"
          data-panel="channels"
          className="flex min-h-0 flex-1 flex-col"
        >
          <ChannelsTab />
        </TabsPanel>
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
    </Tabs>
  )
}
