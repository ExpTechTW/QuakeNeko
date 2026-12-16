import { useState } from "react"
import {
  ChevronLeftIcon,
  ChevronRightIcon,
  FileTextIcon,
  ListIcon,
  XIcon,
  ZapIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Tabs, TabsList, TabsPanel, TabsTab } from "@/components/ui/tabs.tsx"
import { unreadAutoCount } from "@/monitor/unread.ts"
import {
  EventGroupFilter,
  EventsTab,
  LiveEventLists,
} from "@/shell/EventsTab.tsx"
import { useSideWidth } from "@/shell/useSideWidth.ts"
import {
  useActions,
  useAppMode,
  useEventActions,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import { RIGHT_WIDTH, type RightTab } from "@/state/workspace.ts"
import { cn } from "cn"
import { EventPane } from "./EventPane.tsx"
import { EventSummarySlot } from "./EventSummaryCard.tsx"
import type { EventGroup } from "./eventSummary.ts"

const TABS: { id: RightTab; label: string; Icon: typeof ZapIcon }[] = [
  { id: "locate", label: "panel.locate", Icon: ZapIcon },
  { id: "event", label: "eventpanel.title", Icon: FileTextIcon },
]

const WIDTH = { ...RIGHT_WIDTH, edge: "left" } as const

/**
 * Full-height right column with a resizable left edge (the width is the
 * workspace's `rightWidthPx`) and a 28 px collapsed icon rail. The live
 * window shows one 事件 column (`LiveRightColumn`); the manual window keeps
 * its 定位 · 事件 tabs (`ManualRightColumn`).
 */
export function RightColumn() {
  const mode = useAppMode()
  return mode === "live" ? <LiveRightColumn /> : <ManualRightColumn />
}

/**
 * The monitor wall's 事件 column (docs/UI_REDESIGN.md 3.1), no tabs: the
 * segmented filter `自動 n │ 目錄 n │ 已存 n` on top, the chosen group's list
 * (a group's failure on the filter's or the list's header, with 重試), and
 * the open event's summary card at the bottom. Only the user changes the
 * group, the fold and `▸ 詳情`; both outlive a fold.
 */
function LiveRightColumn() {
  const { t } = useLocale()
  const actions = useActions()
  const collapsed = useWorkspace((state) => state.eventPanel.collapsed)
  const autoSeen = useWorkspace((state) => state.autoSeen)
  const autoEvents = useSessionSelector((state) => state.autoEvents)
  const width = useWorkspace((state) => state.rightWidthPx)
  const { panelRef, dragging, handle } = useSideWidth(
    WIDTH,
    width,
    actions.setRightWidth
  )
  const [group, setGroup] = useState<EventGroup>("auto")
  const [details, setDetails] = useState(false)
  const expand = () => actions.setEventPanel({ collapsed: false })

  if (collapsed) {
    const unread = unreadAutoCount(autoEvents, autoSeen)
    return (
      <aside
        data-right-column
        data-event-panel
        data-live-events
        data-panel-collapsed="true"
        className="flex w-7 shrink-0 flex-col items-center gap-0.5 border-l bg-panel py-1"
      >
        <Button
          data-ui="control"
          data-event-toggle
          size="icon"
          variant="ghost"
          aria-label={t("eventpanel.expand")}
          onClick={expand}
        >
          <ChevronLeftIcon />
        </Button>
        <Button
          data-ui="control"
          data-events-rail
          size="icon"
          variant="ghost"
          aria-label={t("eventpanel.title")}
          title={t("eventpanel.title")}
          className="relative"
          onClick={expand}
        >
          <ListIcon className="size-3.5 text-muted-foreground" />
          {unread > 0 ? (
            <span
              data-auto-badge
              className="absolute top-0.5 right-0.5 size-1.5 rounded-full bg-accent"
            />
          ) : null}
        </Button>
      </aside>
    )
  }

  return (
    <aside
      ref={panelRef}
      data-right-column
      data-event-panel
      data-live-events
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
          dragging && "bg-accent"
        )}
        {...handle}
      />

      {/* 事件 and its filter: 自動 n │ 目錄 n │ 已存 n */}
      <div className="flex h-[30px] shrink-0 items-center gap-1.5 border-b pr-1 pl-2">
        <h2
          data-ui="label"
          className="min-w-0 truncate text-[12px] font-medium text-foreground"
        >
          {t("eventpanel.title")}
        </h2>
        <EventGroupFilter group={group} onChange={setGroup} />
        <div className="min-w-0 flex-1" />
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

      <LiveEventLists group={group} />
      <EventSummarySlot
        details={details}
        onDetails={setDetails}
        onOpenSaved={() => setGroup("saved")}
      />
    </aside>
  )
}

/**
 * The manual window's column: 定位 (detected/catalog/saved events) and 事件
 * (picking, locate, magnitude, CMT beachball) on the same tab bar.
 */
function ManualRightColumn() {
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
  // Primitives only: the event view is a new object on every event notice.
  const dirty = useSessionSelector((state) => state.event?.dirty ?? false)
  const hasOpenedEvent = useSessionSelector((state) => {
    const event = state.event
    return (
      event !== null &&
      (event.origin !== null ||
        event.picks.length > 0 ||
        event.auto_id !== null ||
        event.reference !== null ||
        event.path !== null)
    )
  })
  const eventHasSource = useSessionSelector((state) => {
    const event = state.event
    return (
      event !== null &&
      (event.auto_id !== null ||
        event.reference !== null ||
        event.path !== null)
    )
  })

  const width = useWorkspace((state) => state.rightWidthPx)
  const { panelRef, dragging, handle } = useSideWidth(
    WIDTH,
    width,
    actions.setRightWidth
  )
  const showEventTab = mode === "manual" || hasOpenedEvent
  const visibleTabs = showEventTab
    ? TABS
    : TABS.filter((item) => item.id === "locate")
  const activeTab: RightTab = showEventTab ? tab : "locate"
  const autoUnread =
    collapsed || activeTab !== "locate"
      ? unreadAutoCount(autoEvents, autoSeen)
      : 0

  const canExitEvent = hasSavedEvent || eventHasSource

  const selectTab = (id: RightTab) => {
    actions.setEventPanel({ tab: id, collapsed: false })
    if (id === "locate") {
      actions.showOnMap()
    }
  }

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
            onClick={() => selectTab(id)}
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
    <Tabs
      value={activeTab}
      onValueChange={(id: RightTab) => selectTab(id)}
      render={<aside ref={panelRef} />}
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
          dragging && "bg-accent"
        )}
        {...handle}
      />

      {/* Same-level tab bar: 定位 · 事件 */}
      <div className="flex h-[30px] shrink-0 items-center gap-0.5 border-b px-1">
        <TabsList className="flex items-center gap-0.5">
          {visibleTabs.map(({ id, label }) => (
            <TabsTab
              key={id}
              look="bar"
              value={id}
              data-ui="control"
              data-right-tab={id}
              onClick={
                // A click on the selected tab changes no value; 定位 still
                // shows the map, as before.
                id === activeTab ? () => selectTab(id) : undefined
              }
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
            </TabsTab>
          ))}
        </TabsList>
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
        <TabsPanel
          key="locate"
          value="locate"
          data-panel="locate"
          className="flex min-h-0 flex-1 flex-col"
        >
          <EventsTab />
        </TabsPanel>
      ) : (
        <TabsPanel
          key="event"
          value="event"
          className="flex min-h-0 flex-1 flex-col"
        >
          <EventPane />
        </TabsPanel>
      )}
    </Tabs>
  )
}
