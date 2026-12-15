import { useRef, useState } from "react"
import {
  ChevronLeftIcon,
  ChevronRightIcon,
  FileTextIcon,
  XIcon,
  ZapIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { unreadAutoCount } from "@/monitor/unread.ts"
import { EventsTab } from "@/shell/EventsTab.tsx"
import {
  useActions,
  useAppMode,
  useEventActions,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import type { RightTab } from "@/state/workspace.ts"
import { cn } from "cn"
import { EventPane } from "./EventPane.tsx"

const TABS: { id: RightTab; label: string; Icon: typeof ZapIcon }[] = [
  { id: "locate", label: "panel.locate", Icon: ZapIcon },
  { id: "event", label: "eventpanel.title", Icon: FileTextIcon },
]

const RIGHT_DEFAULT_PX = 340
const RIGHT_MIN_PX = 280
const RIGHT_MAX_PX = 720

/**
 * Full-height right column: 定位 (auto/catalog/saved events) and 事件 (picking,
 * locate, magnitude, CMT beachball) on the same tab bar, with a resizable left
 * edge and a 28 px collapsed icon rail.
 */
export function RightColumn() {
  const { t } = useLocale()
  const mode = useAppMode()
  const actions = useActions()
  const events = useEventActions()
  const tab = useWorkspace((state) => state.eventPanel.tab)
  const collapsed = useWorkspace((state) => state.eventPanel.collapsed)
  const hasSavedEvent = useWorkspace(
    (state) => state.savedRows !== null || state.savedWindow !== null
  )
  const autoSeen = useWorkspace((state) => state.autoSeen)
  const autoEvents = useSessionSelector((state) => state.autoEvents)
  const event = useSessionSelector((state) => state.event)

  const [width, setWidth] = useState(RIGHT_DEFAULT_PX)
  const [draggingW, setDraggingW] = useState(false)
  const widthDragRef = useRef<{ startX: number; startW: number } | null>(null)

  const dirty = event?.dirty ?? false
  const hasOpenedEvent =
    event !== null &&
    (event.origin !== null ||
      event.picks.length > 0 ||
      event.auto_id !== null ||
      event.reference !== null ||
      event.path !== null)
  const showEventTab = mode === "manual" || hasOpenedEvent
  const visibleTabs = showEventTab
    ? TABS
    : TABS.filter((item) => item.id === "locate")
  const activeTab: RightTab = showEventTab ? tab : "locate"
  const autoUnread =
    collapsed || activeTab !== "locate"
      ? unreadAutoCount(autoEvents, autoSeen)
      : 0

  const canExitEvent =
    hasSavedEvent ||
    (event !== null &&
      (event.auto_id !== null ||
        event.reference !== null ||
        event.path !== null))

  const exitEvent = () => {
    if (mode === "live") {
      events.returnToLive()
    } else {
      events.open({ kind: "new_event" })
    }
  }

  if (collapsed) {
    return (
      <aside
        data-right-column
        data-event-panel
        data-panel-collapsed="true"
        className="flex w-7 shrink-0 flex-col items-center gap-0.5 border-l bg-panel py-1"
      >
        <Button
          data-ui="control"
          data-event-toggle
          size="icon"
          variant="ghost"
          aria-label={t("eventpanel.expand")}
          onClick={() => actions.setEventPanel({ collapsed: false })}
        >
          <ChevronLeftIcon />
        </Button>
        {visibleTabs.map(({ id, label, Icon }) => (
          <Button
            key={id}
            data-ui="control"
            data-right-tab={id}
            size="icon"
            variant="ghost"
            aria-label={t(label)}
            title={t(label)}
            className="relative"
            onClick={() => {
              actions.setEventPanel({ tab: id, collapsed: false })
              if (id === "locate") {
                actions.showOnMap()
              }
            }}
          >
            <Icon className="size-3.5 text-muted-foreground" />
            {id === "locate" && autoUnread > 0 ? (
              <span
                data-auto-badge
                className="absolute top-0.5 right-0.5 size-1.5 rounded-full bg-accent"
              />
            ) : null}
            {id === "event" && dirty ? (
              <span className="absolute top-0.5 right-0.5 size-1.5 rounded-full bg-accent" />
            ) : null}
          </Button>
        ))}
      </aside>
    )
  }

  return (
    <aside
      data-right-column
      data-event-panel
      data-panel-collapsed="false"
      className="relative flex min-h-0 shrink-0 flex-col border-l bg-panel"
      style={{ width }}
    >
      {/* Left-edge column width resize handle */}
      <div
        role="separator"
        aria-orientation="vertical"
        data-right-splitter
        className={cn(
          "absolute inset-y-0 -left-[2px] z-20 w-[5px] cursor-col-resize hover:bg-accent/50",
          draggingW && "bg-accent"
        )}
        onDoubleClick={() => setWidth(RIGHT_DEFAULT_PX)}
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
            RIGHT_MAX_PX,
            Math.max(RIGHT_MIN_PX, d.startW - (e.clientX - d.startX))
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

      {/* Same-level tab bar: 定位 · 事件 */}
      <div className="flex h-[30px] shrink-0 items-center gap-0.5 border-b px-1">
        {visibleTabs.map(({ id, label }) => (
          <Button
            key={id}
            data-ui="control"
            data-right-tab={id}
            size="xs"
            variant={activeTab === id ? "secondary" : "ghost"}
            aria-pressed={activeTab === id}
            onClick={() => {
              actions.setEventPanel({ tab: id, collapsed: false })
              if (id === "locate") {
                actions.showOnMap()
              }
            }}
          >
            {t(label)}
            {id === "locate" && autoUnread > 0 ? (
              <span
                data-auto-badge
                className="ml-0.5 inline-flex h-3.5 min-w-3.5 items-center justify-center rounded-full bg-accent px-1 font-mono text-[10px] leading-none text-accent-foreground"
              >
                {autoUnread > 99 ? "99+" : autoUnread}
              </span>
            ) : null}
            {id === "event" && dirty ? (
              <span className="ml-0.5 size-1.5 shrink-0 rounded-full bg-accent" />
            ) : null}
          </Button>
        ))}
        <div className="min-w-0 flex-1" />
        {canExitEvent ? (
          <Button
            data-ui="control"
            data-exit-event
            size="xs"
            variant="ghost"
            className="h-5 gap-0.5 px-1.5 text-[11px] text-muted-foreground hover:text-foreground"
            title={t("eventpanel.exit_tip")}
            onClick={exitEvent}
          >
            <XIcon className="size-3" />
            <span>{t("eventpanel.exit")}</span>
          </Button>
        ) : null}
        <Button
          data-ui="control"
          data-event-toggle
          size="icon"
          variant="ghost"
          aria-label={t("eventpanel.collapse")}
          onClick={() => actions.setEventPanel({ collapsed: true })}
        >
          <ChevronRightIcon />
        </Button>
      </div>

      {activeTab === "locate" ? (
        <div data-panel="locate" className="flex min-h-0 flex-1 flex-col">
          <EventsTab />
        </div>
      ) : (
        <EventPane />
      )}
    </aside>
  )
}
