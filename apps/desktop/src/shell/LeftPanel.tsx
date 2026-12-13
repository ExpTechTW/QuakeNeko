import { useEffect, useRef, useState } from "react"
import {
  ChevronLeftIcon,
  ChevronRightIcon,
  FolderOpenIcon,
  ListTreeIcon,
  MapIcon,
  ScrollTextIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { MapStage } from "@/map/MapStage.tsx"
import { unreadCount } from "@/state/readout.ts"
import {
  useActions,
  useEngine,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import type { LeftTab } from "@/state/workspace.ts"
import { cn } from "cn"
import { ChannelsTab } from "./ChannelsTab.tsx"

const TABS: { id: LeftTab; label: string; Icon: typeof MapIcon }[] = [
  { id: "channels", label: "panel.channels", Icon: ListTreeIcon },
  { id: "map", label: "panel.map", Icon: MapIcon },
  { id: "log", label: "panel.log", Icon: ScrollTextIcon },
]

const LEFT_DEFAULT_PX = 320
const LEFT_MIN_PX = 240
const LEFT_MAX_PX = 680

/**
 * Full-height left column: 頻道 · 地圖 · 紀錄 on the same tab bar, with a
 * resizable right edge and a 28 px collapsed icon rail.
 */
export function LeftPanel() {
  const { t } = useLocale()
  const actions = useActions()
  const left = useWorkspace((state) => state.left)
  const logSeen = useWorkspace((state) => state.logSeen)
  const problems = useSessionSelector((state) => state.problems)

  const [width, setWidth] = useState(LEFT_DEFAULT_PX)
  const [draggingW, setDraggingW] = useState(false)
  const widthDragRef = useRef<{ startX: number; startW: number } | null>(null)

  const unread = unreadCount(problems.length, logSeen)
  const logOpen = left.tab === "log" && !left.collapsed

  useEffect(() => {
    if (logOpen && problems.length !== logSeen) {
      actions.setLogSeen(problems.length)
    }
  }, [actions, logOpen, logSeen, problems.length])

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
            {id === "log" && unread > 0 ? (
              <span className="absolute top-0.5 right-0.5 size-1.5 rounded-full bg-danger" />
            ) : null}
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
            variant={left.tab === id ? "secondary" : "ghost"}
            aria-pressed={left.tab === id}
            onClick={() => actions.setLeft({ tab: id, collapsed: false })}
          >
            {t(label)}
            {id === "log" && unread > 0 ? (
              <span
                data-unread
                className="ml-0.5 inline-flex h-3.5 min-w-3.5 items-center justify-center rounded-full bg-danger px-1 font-mono text-[10px] leading-none text-white"
              >
                {unread > 99 ? "99+" : unread}
              </span>
            ) : null}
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
          left.tab === "map" ? "flex min-h-0 flex-1 flex-col" : "hidden"
        }
      >
        <MapStage visible={!left.collapsed && left.tab === "map"} />
      </div>
      {left.tab === "channels" ? (
        <div data-panel="channels" className="flex min-h-0 flex-1 flex-col">
          <ChannelsTab />
        </div>
      ) : null}
      {left.tab === "log" ? (
        <div data-panel="log" className="flex min-h-0 flex-1 flex-col">
          <LogTab />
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

function LogTab() {
  const { t } = useLocale()
  const engine = useEngine()
  const problems = useSessionSelector((state) => state.problems)
  const newest = [...problems].reverse()
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex h-7 shrink-0 items-center justify-between border-b px-2">
        <span className="text-[11px] font-medium text-muted-foreground">
          {t("log.header")}
        </span>
        <Button
          data-ui="control"
          data-log-open-dir
          size="icon-xs"
          variant="ghost"
          aria-label={t("log.open_folder")}
          title={t("log.open_folder")}
          onClick={() => {
            void engine.openLogDir().catch(() => undefined)
          }}
        >
          <FolderOpenIcon className="size-3.5" />
        </Button>
      </div>
      {problems.length === 0 ? (
        <p className="flex flex-1 items-center justify-center px-3 text-center text-muted-foreground">
          {t("log.empty")}
        </p>
      ) : (
        <div data-scroll className="min-h-0 flex-1 overflow-y-auto">
          {newest.map((message, index) => (
            <p
              key={`${problems.length - index}-${message}`}
              data-log-line
              className={cn("border-b px-2 py-1 break-words")}
            >
              {message}
            </p>
          ))}
        </div>
      )}
    </div>
  )
}
