import { useEffect, useRef, useState } from "react"
import {
  ChevronLeftIcon,
  ChevronRightIcon,
  FolderOpenIcon,
  ListTreeIcon,
  MapIcon,
  ScrollTextIcon,
  ZapIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { MapStage } from "@/map/MapStage.tsx"
import { unreadAutoCount } from "@/monitor/unread.ts"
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
import { EventsTab } from "./EventsTab.tsx"

const TABS: { id: LeftTab; label: string; Icon: typeof ListTreeIcon }[] = [
  { id: "channels", label: "panel.channels", Icon: ListTreeIcon },
  { id: "map", label: "panel.map", Icon: MapIcon },
  { id: "events", label: "panel.events", Icon: ZapIcon },
  { id: "log", label: "panel.log", Icon: ScrollTextIcon },
]

const LEFT_DEFAULT_PX = 320
const LEFT_MIN_PX = 240
const LEFT_MAX_PX = 680

/** 頻道 · 地圖 · 事件 · 紀錄, resizable left panel, collapsible to a 28 px strip. */
export function LeftPanel() {
  const { t } = useLocale()
  const actions = useActions()
  const left = useWorkspace((state) => state.left)
  const logSeen = useWorkspace((state) => state.logSeen)
  const autoSeen = useWorkspace((state) => state.autoSeen)
  const problems = useSessionSelector((state) => state.problems)
  const autoEvents = useSessionSelector((state) => state.autoEvents)
  const [width, setWidth] = useState(LEFT_DEFAULT_PX)
  const [dragging, setDragging] = useState(false)
  const dragRef = useRef<{ startX: number; startW: number } | null>(null)
  // Keep MapStage mounted once shown so switching 頻道 ↔ 地圖 is instant.
  const [mapMounted, setMapMounted] = useState(
    left.tab === "map" && !left.collapsed
  )
  if (left.tab === "map" && !left.collapsed && !mapMounted) {
    setMapMounted(true)
  }

  const unread = unreadCount(problems.length, logSeen)
  // The 事件 tab marks what it shows as seen while it is open, so its badge
  // never shows there (not even for the frame before that runs).
  const eventsOpen = left.tab === "events" && !left.collapsed
  const autoUnread = eventsOpen ? 0 : unreadAutoCount(autoEvents, autoSeen)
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
            {id === "events" && autoUnread > 0 ? (
              <span
                data-auto-badge
                className="absolute top-0.5 right-0.5 size-1.5 rounded-full bg-accent"
              />
            ) : null}
          </Button>
        ))}
      </aside>
    )
  }

  return (
    <div className="relative flex shrink-0" style={{ width }}>
      <aside
        data-left-panel
        data-panel-collapsed="false"
        className="flex min-w-0 flex-1 flex-col overflow-hidden border-r bg-panel"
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
              onClick={() => actions.setLeft({ tab: id })}
            >
              {t(label)}
              {id === "events" && autoUnread > 0 ? (
                <span
                  data-auto-badge
                  className="ml-0.5 inline-flex h-3.5 min-w-3.5 items-center justify-center rounded-full bg-accent px-1 font-mono text-[10px] leading-none text-accent-foreground"
                >
                  {autoUnread > 99 ? "99+" : autoUnread}
                </span>
              ) : null}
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
        <div data-panel={left.tab} className="flex min-h-0 flex-1 flex-col">
          {left.tab === "channels" ? <ChannelsTab /> : null}
          {mapMounted ? (
            <div
              className={
                left.tab === "map"
                  ? "flex min-h-0 flex-1 flex-col"
                  : "hidden"
              }
            >
              <MapStage visible={left.tab === "map" && !left.collapsed} />
            </div>
          ) : null}
          {left.tab === "events" ? <EventsTab /> : null}
          {left.tab === "log" ? <LogTab /> : null}
        </div>
      </aside>
      <div
        role="separator"
        aria-orientation="vertical"
        data-left-splitter
        className={cn(
          "absolute inset-y-0 -right-[2px] z-20 w-[5px] cursor-col-resize hover:bg-accent/50",
          dragging && "bg-accent"
        )}
        onDoubleClick={() => setWidth(LEFT_DEFAULT_PX)}
        onPointerDown={(e) => {
          if (e.button !== 0) {
            return
          }
          e.currentTarget.setPointerCapture(e.pointerId)
          dragRef.current = { startX: e.clientX, startW: width }
          setDragging(true)
        }}
        onPointerMove={(e) => {
          const d = dragRef.current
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
          dragRef.current = null
          setDragging(false)
        }}
        onPointerCancel={() => {
          dragRef.current = null
          setDragging(false)
        }}
      />
    </div>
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
