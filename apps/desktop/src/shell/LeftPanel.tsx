import { useRef, useState } from "react"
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

const TABS: { id: Exclude<LeftTab, "log">; label: string; Icon: typeof MapIcon }[] = [
  { id: "channels", label: "panel.channels", Icon: ListTreeIcon },
  { id: "map", label: "panel.map", Icon: MapIcon },
]

const LEFT_DEFAULT_PX = 320
const LEFT_MIN_PX = 240
const LEFT_MAX_PX = 680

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

  const [width, setWidth] = useState(LEFT_DEFAULT_PX)
  const [draggingW, setDraggingW] = useState(false)
  const widthDragRef = useRef<{ startX: number; startW: number } | null>(null)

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

      {/* Keep MapStage mounted so MapLibre retains WebGL context & camera across tab switches. */}
      <div
        data-panel="map"
        className={
          activeTab === "map" ? "flex min-h-0 flex-1 flex-col" : "hidden"
        }
      >
        <MapStage visible={!left.collapsed && activeTab === "map"} />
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
          draggingW && "bg-accent"
        )}
        onDoubleClick={() => setWidth(LEFT_DEFAULT_PX)}
        onPointerDown={(e) => {
          if (e.button !== 0) {
            return
          }
          e.currentTarget.setPointerCapture(e.pointerId)
          widthDragRef.current = { startX: e.clientX, startW: width }
          setDraggingW(true)
        }}
        onPointerMove={(e) => {
          const d = widthDragRef.current
          if (!d) {
            return
          }
          const next = Math.min(
            LEFT_MAX_PX,
            Math.max(LEFT_MIN_PX, d.startW + (e.clientX - d.startX))
          )
          setWidth(next)
        }}
        onPointerUp={() => {
          widthDragRef.current = null
          setDraggingW(false)
        }}
        onPointerCancel={() => {
          widthDragRef.current = null
          setDraggingW(false)
        }}
      />
    </aside>
  )
}
