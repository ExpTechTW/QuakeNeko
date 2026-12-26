import { useState } from "react"
import {
  ChevronLeftIcon,
  ChevronRightIcon,
  FileTextIcon,
  ListIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { unreadAutoCount } from "@/monitor/unread.ts"
import { EventGroupFilter, LiveEventLists } from "@/shell/EventsTab.tsx"
import { useSideWidth } from "@/shell/useSideWidth.ts"
import {
  useActions,
  useAppMode,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import { RIGHT_WIDTH } from "@/state/workspace.ts"
import { cn } from "cn"
import { EventPane } from "./EventPane.tsx"
import { EventSummarySlot } from "./EventSummaryCard.tsx"
import type { EventGroup } from "./eventSummary.ts"

const WIDTH = { ...RIGHT_WIDTH, edge: "left" } as const

/**
 * Full-height right column with a resizable left edge (the width is the
 * workspace's `rightWidthPx`), folded to a 28 px icon rail. Neither window's
 * column has tabs.
 *
 * The monitor wall's is the 事件 column (docs/DESIGN.md, "事件 column"): the
 * segmented filter `自動 n │ 目錄 n │ 已存 n` on top, the chosen group's list
 * (a group's failure on the filter's or the list's header, with 重試), and
 * the open event's summary card at the bottom. Only the user changes the
 * group, the fold and `▸ 詳情`; both outlive a fold.
 *
 * The review desk's (3.2) is the review inspector (`EventPane`): four
 * numbered sections in one scrolling column and the event lists.
 */
export function RightColumn() {
  const { t } = useLocale()
  const live = useAppMode() === "live"
  const actions = useActions()
  const collapsed = useWorkspace((state) => state.eventPanel.collapsed)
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
    return (
      <aside
        data-right-column
        data-event-panel
        data-live-events={live || undefined}
        data-panel-collapsed="true"
        className="flex w-[calc(var(--control-h)+6px)] shrink-0 flex-col items-center gap-0.5 border-l bg-panel py-1"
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
        <RailButton live={live} onClick={expand} />
      </aside>
    )
  }

  return (
    <aside
      ref={panelRef}
      data-right-column
      data-event-panel
      data-live-events={live || undefined}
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
      {live ? (
        <>
          {/* 事件 and its filter: 自動 n │ 目錄 n │ 已存 n */}
          <div
            data-tab-bar
            className="flex h-(--toolbar-h) shrink-0 items-center gap-1.5 border-b pr-1 pl-2"
          >
            {/* The title shows whole or not at all: short of room (a larger
                density, a long locale) it wraps onto a line the box clips, so
                the group filter never leaves it a lone letter. The heading
                stays for screen readers. */}
            <div
              data-ui="label"
              className="flex h-[1.5em] min-w-0 flex-wrap content-start overflow-hidden text-ui"
            >
              {/* A full-height first line for the title to wrap off. */}
              <span className="h-full w-0" />
              <h2 className="shrink-0 leading-[1.5em] font-medium text-foreground">
                {t("eventpanel.title")}
              </h2>
            </div>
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
        </>
      ) : (
        <EventPane />
      )}
    </aside>
  )
}

/** The rail's 事件 button; its dot is for unseen detections, at the desk for unsaved edits. */
function RailButton({ live, onClick }: { live: boolean; onClick: () => void }) {
  const { t } = useLocale()
  const autoSeen = useWorkspace((state) => state.autoSeen)
  const dot = useSessionSelector((state) =>
    live
      ? unreadAutoCount(state.autoEvents, autoSeen) > 0
      : (state.event?.dirty ?? false)
  )
  const Icon = live ? ListIcon : FileTextIcon
  return (
    <Button
      data-ui="control"
      data-events-rail={live || undefined}
      data-review-rail={!live || undefined}
      size="icon"
      variant="ghost"
      aria-label={t("eventpanel.title")}
      title={t("eventpanel.title")}
      className="relative"
      onClick={onClick}
    >
      <Icon className="size-3.5 text-muted-foreground" />
      {dot ? (
        <span
          data-auto-badge={live || undefined}
          className="absolute top-0.5 right-0.5 size-1.5 rounded-full bg-accent"
        />
      ) : null}
    </Button>
  )
}
