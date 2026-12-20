import { useId, useLayoutEffect, useRef, type ReactNode } from "react"
import { Menu } from "@base-ui/react/menu"
import {
  ChevronDownIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  EllipsisIcon,
  GlobeIcon,
  RefreshCwIcon,
  XIcon,
} from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import { SectionLabel } from "@/components/ui/section-label.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import {
  emptyEventView,
  type EventCommand,
  type EventView,
} from "@/engine/client.ts"
import { autoLocateStore, locateNow } from "@/event/autoLocate.ts"
import { MessageLine } from "@/event/controls.tsx"
import { EventsTabView } from "@/event/EventsSection.tsx"
import {
  eventFocusWindow,
  eventListRows,
  unassociatedRows,
} from "@/event/list.ts"
import {
  ArrivalTableView,
  LocateDetailsCard,
  OriginHeroCard,
  OriginStaleBanner,
  UnlocatedStatus,
} from "@/event/LocateSection.tsx"
import {
  FocalMechanismCard,
  MagnitudeCard,
  WaveformFitCard,
} from "@/event/MagnitudeSection.tsx"
import {
  disabledReason,
  globalStationsAction,
  headerChip,
  runningSection,
  type Section,
  type Translate,
} from "@/event/panel.ts"
import { PicksTabView } from "@/event/PicksSection.tsx"
import { EventsTab } from "@/shell/EventsTab.tsx"
import { jobText, type JobProgress } from "@/shell/job.ts"
import { MENU_ITEM, MENU_POPUP, MENU_SEPARATOR } from "@/shell/menu.ts"
import { useSection, useVelocityModels } from "@/state/config.ts"
import { isMac, keyCap } from "@/state/keys.ts"
import {
  useActions,
  useEngineNow,
  useEventActions,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import type { EventSection } from "@/state/workspace.ts"
import { cn } from "cn"
import {
  revealScrollTop,
  REVIEW_SECTIONS,
  sectionNumber,
  type ReviewSection,
} from "./reviewLayout.ts"

const EXPORTS = [
  { format: "hypo71", label: "HYPO71" },
  { format: "quakeml", label: "QuakeML" },
  { format: "json", label: "JSON" },
] as const

/** Stands in until the engine's first event notice, so the panel is always ready. */
const WAITING: EventView = emptyEventView({
  prerequisites: {
    locate: { key: "event.need_picks", args: { picks: "0", stations: "0" } },
    autopick: null,
    magnitudes: { key: "event.locate_first", args: {} },
  },
})

/** The header title of each numbered section. */
const SECTION_TITLE: Record<ReviewSection, string> = {
  summary: "review.inspector.summary",
  picks: "inspector.step_pick",
  locate: "inspector.step_locate",
  magnitude: "inspector.step_magnitude",
}

/**
 * The review inspector (docs/UI_REDESIGN.md 3.2), the manual window's right
 * column under its header (state chip, `‹ #n ›`, 退出事件, `⋯`, fold):
 *   1 摘要: magnitude, quality, depth, RMS, GAP, P/S counts (the origin card);
 *   2 規模: 加入全球測站, the magnitudes (the engine measures them again
 *     whenever their inputs change), focal mechanism and waveform fit;
 *   3 挑選: the picks table with undo/redo and the auto-pick method;
 *   4 定位: the velocity model, 重新定位, the stale banner, 加入全球測站's
 *     offer after a location in a global table, details, arrivals.
 * Always in this order and all at once, one under another in one column
 * that scrolls, at every window width. Under them, at the bottom of the
 * column with their own scrolling, the event lists (the workspace's events,
 * 本次偵測, 目錄, 已儲存). Each folds by its header; the folds are the
 * workspace's `eventPanel.open` and change only on the user's click, or
 * when the user starts an automatic pick (4 定位 opens and scrolls into
 * view: `showAutoPickLayout`, `inspectorReveal`).
 */
export function EventPane() {
  const { t } = useLocale()
  const actions = useActions()
  const events = useEventActions()
  const now = useEngineNow()
  const event = useSessionSelector((state) => state.event)
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
  const open = useWorkspace((state) => state.eventPanel.open)
  const reveal = useWorkspace((state) => state.inspectorReveal)
  const hasSavedEvent = useWorkspace(
    (state) => state.savedRows !== null || state.savedWindow !== null
  )
  const view = event ?? WAITING
  const models = useVelocityModels()
  const scrollRef = useRef<HTMLDivElement>(null)

  // A one-shot request to show a section (an auto-pick's 4 定位): once it is
  // drawn open, scroll it into view and mark the request done so a later
  // remount does not scroll again.
  useLayoutEffect(() => {
    if (reveal === null) {
      return
    }
    const scroller = scrollRef.current
    const target = scroller?.querySelector(
      `[data-review-section="${reveal.section}"]`
    )
    if (scroller && target) {
      const top = scroller.getBoundingClientRect().top + scroller.clientTop
      const box = target.getBoundingClientRect()
      scroller.scrollTop = revealScrollTop(
        {
          scrollTop: scroller.scrollTop,
          height: scroller.clientHeight,
          scrollHeight: scroller.scrollHeight,
        },
        { top: box.top - top + scroller.scrollTop, height: box.height }
      )
    }
    actions.clearReveal(reveal.seq)
  }, [actions, reveal])

  const hasOrigin = view.origin !== null
  const eventRows = eventListRows(view)
  const looseCount = Math.max(view.unassociated, unassociatedRows(view).length)
  const showEventList = eventRows.length > 1 || looseCount > 0
  const eventHasSource =
    view.auto_id !== null || view.reference !== null || view.path !== null
  const canExitEvent = hasSavedEvent || eventHasSource

  const send = (_section: Section, cmd: EventCommand) => {
    events.command(cmd)
  }

  const toggle = (section: EventSection) =>
    actions.setEventPanel({ open: { [section]: !open[section] } })

  // `#n/m` and 開啟已儲存… unfold the event lists: the user asked for them.
  const showLists = () =>
    actions.setEventPanel({ collapsed: false, open: { events: true } })

  const activeRun = runningSection(view.pending)
  const locating = activeRun === "locate" || activeRun === "magnitude"
  const locked = view.pending !== null
  const locateHint =
    !locked &&
    !hasOrigin &&
    view.picks.length > 0 &&
    view.prerequisites.locate !== null
      ? disabledReason("locate", view.pending, view.prerequisites.locate, t)
      : null

  const bounds =
    history?.state === "ready" && history.t0 !== null && history.t1 !== null
      ? { t0: history.t0, t1: history.t1 }
      : mseed && mseed.t0 !== null && mseed.t1 !== null
        ? { t0: mseed.t0, t1: mseed.t1 }
        : null

  const currentIdx = eventRows.findIndex((r) => r.current)
  const stepEvent = (delta: number) => {
    if (locked || eventRows.length <= 1) {
      return
    }
    const base = currentIdx < 0 ? 0 : currentIdx
    const next = eventRows[(base + delta + eventRows.length) % eventRows.length]
    if (!next) {
      return
    }
    if (!next.current) {
      send("events", { type: "select_event", id: next.id })
    }
    const win = eventFocusWindow(next.time, bounds)
    if (win) {
      actions.enterEventWindow(
        { kind: "fixed", t0: win.t0, t1: win.t1 },
        { push: true, now: now() }
      )
    }
  }

  const body: Record<ReviewSection, ReactNode> = {
    summary: hasOrigin ? (
      <div className="pb-2">
        <OriginHeroCard event={view} t={t} showStale={false} />
      </div>
    ) : (
      <p
        data-ui="label"
        data-summary-empty
        className="px-2.5 pb-2 text-ui-sm text-muted-foreground"
      >
        {t("review.inspector.no_origin")}
      </p>
    ),
    picks: (
      <div className="flex max-h-[50vh] flex-col">
        <PicksTabView event={view} t={t} send={send} />
      </div>
    ),
    locate: <LocateBody event={view} t={t} send={send} />,
    magnitude: <MagnitudeBody event={view} t={t} />,
  }

  const section = (id: ReviewSection) => (
    <InspectorSection
      key={id}
      id={id}
      number={sectionNumber(id)}
      title={t(SECTION_TITLE[id])}
      count={id === "picks" ? view.picks.length : undefined}
      open={open[id]}
      onToggle={() => toggle(id)}
    >
      {body[id]}
    </InspectorSection>
  )

  return (
    <div
      data-panel="event"
      data-review-inspector
      className="flex min-h-0 flex-1 flex-col overflow-hidden bg-panel"
    >
      {/* Header: save state, event switcher, exit, menu, fold */}
      <div
        data-inspector-header
        className="flex h-(--toolbar-h) shrink-0 items-center gap-1 border-b pr-1 pl-2"
      >
        <StateChip event={event} t={t} />
        {eventRows.length > 1 ? (
          <div className="flex shrink-0 items-center rounded-[3px] border bg-raised/60 font-mono text-micro tabular-nums">
            <button
              type="button"
              tabIndex={0}
              data-ui="control"
              disabled={locked}
              aria-label={t("events.prev_event")}
              title={t("events.prev_event")}
              className="inline-flex h-[18px] w-4 items-center justify-center text-muted-foreground hover:text-foreground disabled:opacity-40"
              onClick={() => stepEvent(-1)}
            >
              <ChevronLeftIcon className="size-3" />
            </button>
            <button
              type="button"
              tabIndex={0}
              data-ui="control"
              data-event-switcher
              className="px-1 text-foreground hover:text-accent"
              title={t("events.list")}
              onClick={showLists}
            >
              #{Math.max(1, currentIdx + 1)}/{eventRows.length}
            </button>
            <button
              type="button"
              tabIndex={0}
              data-ui="control"
              disabled={locked}
              aria-label={t("events.next_event")}
              title={t("events.next_event")}
              className="inline-flex h-[18px] w-4 items-center justify-center text-muted-foreground hover:text-foreground disabled:opacity-40"
              onClick={() => stepEvent(1)}
            >
              <ChevronRightIcon className="size-3" />
            </button>
          </div>
        ) : null}
        <div className="min-w-0 flex-1" />
        {canExitEvent ? (
          <Button
            data-ui="control"
            data-exit-event
            size="xs"
            variant="ghost"
            className="h-[calc(var(--control-h)-2px)] gap-0.5 px-1.5 text-ui-sm text-muted-foreground hover:text-foreground"
            title={t("eventpanel.exit_tip")}
            onClick={() => events.open({ kind: "new_event" })}
          >
            <XIcon className="size-3" />
            <span>{t("eventpanel.exit")}</span>
          </Button>
        ) : null}
        <EventMenu
          currentEventId={event?.current_id ?? null}
          locked={locked}
          hasOrigin={hasOrigin}
          isManual
          // The manual menu offers 新事件 instead of re-analysing.
          onOpenManual={() => undefined}
          onOpenSaved={showLists}
          t={t}
        />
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

      {/* The running location, or what it still needs */}
      {locating ? (
        <div
          data-auto-locate-status
          className="flex shrink-0 items-center gap-1.5 border-b bg-accent/10 px-2.5 py-1.5 text-ui-sm text-accent"
        >
          <Spinner className="size-3 shrink-0" />
          <span>{t("event.auto_locating")}</span>
        </div>
      ) : locateHint ? (
        <div
          data-workflow-hint
          className="shrink-0 border-b bg-panel px-2.5 py-1.5 text-ui-sm leading-tight text-muted-foreground"
        >
          {locateHint}
        </div>
      ) : null}

      {/* The engine's last message, above every section so it is never missed */}
      {view.message ? (
        <div className="shrink-0 border-b bg-raised/35 px-2.5 py-1.5">
          <MessageLine message={view.message} t={t} models={models} />
        </div>
      ) : null}

      <div
        ref={scrollRef}
        data-scroll
        className="min-h-0 flex-1 overflow-y-auto"
      >
        <div className="flex min-w-0 flex-col">
          {REVIEW_SECTIONS.map(section)}
        </div>
      </div>

      <InspectorSection
        id="events"
        title={t("events.list")}
        count={eventRows.length > 1 ? eventRows.length : undefined}
        open={open.events}
        onToggle={() => toggle("events")}
        className={cn(
          "shrink-0 border-t border-b-0",
          open.events && "max-h-[40vh] min-h-0"
        )}
        bodyClassName="min-h-0 flex-1"
      >
        {showEventList ? (
          <div
            data-review-event-list
            className="flex min-h-0 shrink flex-col border-b"
          >
            <EventsTabView event={view} t={t} send={send} />
          </div>
        ) : null}
        <div className="flex min-h-0 shrink flex-col">
          <EventsTab />
        </div>
      </InspectorSection>
    </div>
  )
}

/**
 * One foldable block of the inspector: a full-width header button (number,
 * title, count) and its body while open. The four numbered sections carry
 * `data-review-section`; the event lists, without a number,
 * `data-review-events`.
 */
function InspectorSection({
  id,
  number,
  title,
  count,
  open,
  onToggle,
  className,
  bodyClassName,
  children,
}: {
  id: EventSection
  number?: number
  title: string
  count?: number
  open: boolean
  onToggle: () => void
  className?: string
  bodyClassName?: string
  children: ReactNode
}) {
  const bodyId = useId()
  const Chevron = open ? ChevronDownIcon : ChevronRightIcon
  return (
    <section
      data-review-section={number !== undefined ? id : undefined}
      data-review-events={number === undefined ? "" : undefined}
      data-open={open ? "true" : "false"}
      className={cn("flex min-w-0 flex-col border-b", className)}
    >
      <h3 className="shrink-0">
        {/* An explicit tab index: WebKit skips plain buttons on Tab. */}
        <button
          type="button"
          tabIndex={0}
          data-ui="control"
          data-review-toggle={id}
          aria-expanded={open}
          aria-controls={open ? bodyId : undefined}
          className={cn(
            "flex h-[calc(var(--control-h)+6px)] w-full min-w-0 items-center gap-1.5 px-2 text-left text-ui-sm font-medium text-foreground hover:bg-raised",
            FOCUS_RING
          )}
          onClick={onToggle}
        >
          <Chevron className="size-3 shrink-0 text-muted-foreground" />
          {number !== undefined ? (
            <span className="shrink-0 font-mono text-muted-foreground tabular-nums">
              {number}
            </span>
          ) : null}
          <span className="min-w-0 truncate">{title}</span>
          {count !== undefined ? (
            <span className="inline-flex h-3.5 min-w-3.5 shrink-0 items-center justify-center rounded-full bg-raised px-1 font-mono text-micro leading-none text-muted-foreground tabular-nums">
              {count}
            </span>
          ) : null}
        </button>
      </h3>
      {open ? (
        <div
          id={bodyId}
          data-review-body
          className={cn("flex min-w-0 flex-col", bodyClassName)}
        >
          {children}
        </div>
      ) : null}
    </section>
  )
}

/**
 * 4 定位: the velocity model (with station terms and 3-D tables), 重新定位,
 * the stale banner after a pick edit (or, before the first location, its
 * countdown), 加入全球測站's offer after a location in a global table, then
 * the details and arrivals of the location.
 */
function LocateBody({
  event,
  t,
  send,
}: {
  event: EventView
  t: Translate
  send: (section: Section, cmd: EventCommand) => void
}) {
  const events = useEventActions()
  // The engine keeps them for every window (docs/STATE.md P12).
  const { model, station_terms: stationTerms } = useSection("locate")
  const models = useVelocityModels()
  const locked = event.pending !== null
  const blocked = event.prerequisites.locate
  const reason = disabledReason("locate", event.pending, blocked, t)
  // Now, not after the automatic locate's settle, which it cancels: the
  // inputs it sends count as attempted (src/event/autoLocate.ts).
  const relocate = () =>
    locateNow(autoLocateStore, event, model, stationTerms, models, (cmd) =>
      events.command(cmd)
    )
  return (
    <div className="flex min-w-0 flex-col gap-2 px-2 pb-2">
      <LocateDetailsCard
        event={event}
        t={t}
        showDetails={false}
        showSolver
        send={send}
      />
      <div className="flex min-w-0 items-center gap-1.5">
        <Button
          data-ui="control"
          data-action="relocate"
          size="xs"
          variant="outline"
          disabled={locked || blocked !== null}
          title={reason ?? t("event.relocate")}
          onClick={relocate}
        >
          <RefreshCwIcon className="size-3" />
          {t("event.relocate")}
        </Button>
      </div>
      <OriginStaleBanner event={event} t={t} />
      {globalStationsAction(event, t).suggest ? (
        <div
          data-global-stations-offer
          className="flex min-w-0 flex-wrap items-center gap-1.5 rounded-[5px] border bg-raised/35 px-2.5 py-1.5"
        >
          <p
            data-ui="label"
            className="min-w-0 flex-1 text-ui-sm leading-tight text-muted-foreground"
          >
            {t("event.global_stations_suggest")}
          </p>
          <GlobalStationsButton event={event} t={t} place="locate" />
        </div>
      ) : null}
      <UnlocatedStatus event={event} t={t} />
      <LocateDetailsCard event={event} t={t} showSolver={false} send={send} />
      {event.origin !== null ? (
        <section className="flex max-h-[40vh] min-w-0 flex-col rounded-[5px] border bg-panel">
          <SectionLabel as="h4" className="shrink-0 px-2.5 pt-2">
            {t("eventpanel.tab_arrivals")}
          </SectionLabel>
          <ArrivalTableView event={event} t={t} />
        </section>
      ) : null}
    </div>
  )
}

/**
 * 2 規模: 加入全球測站, then the magnitudes, focal mechanism and waveform
 * fit. No button measures them: the engine does whenever their inputs
 * change (the origin, the picks, the scope's responses and data). While it
 * does, the section says so (the engine's stage and count, nothing timed);
 * the run locks nothing, so no control waits for it.
 */
function MagnitudeBody({ event, t }: { event: EventView; t: Translate }) {
  const { offsetSeconds } = useTimeZone()
  const hasOrigin = event.origin !== null
  return (
    <div className="flex min-w-0 flex-col gap-2 px-2 pb-2">
      <div className="flex min-w-0 flex-wrap items-center gap-1.5">
        <GlobalStationsButton event={event} t={t} place="magnitude" />
      </div>
      {event.measuring ? (
        <MeasuringStatus progress={event.measuring} t={t} />
      ) : null}
      {!hasOrigin && event.magnitudes.length === 0 ? (
        <p data-ui="label" className="text-ui-sm text-muted-foreground">
          {t("event.locate_first")}
        </p>
      ) : null}
      <MagnitudeCard event={event} t={t} offsetSeconds={offsetSeconds} />
      <FocalMechanismCard event={event} t={t} />
      <WaveformFitCard event={event} t={t} />
    </div>
  )
}

/** The magnitude run's stage and, once the engine counts, its count. */
function MeasuringStatus({
  progress,
  t,
}: {
  progress: JobProgress
  t: Translate
}) {
  const text = jobText(progress, t)
  return (
    <p
      data-ui="label"
      data-magnitudes-running={progress.stage}
      className="flex min-w-0 items-center gap-1.5 text-ui-sm text-muted-foreground"
    >
      <Spinner className="size-3 shrink-0" />
      <span className="truncate">
        {text.count === null ? text.stage : `${text.stage} ${text.count}`}
      </span>
    </p>
  )
}

/**
 * 加入全球測站 (`add_global_stations`): the engine lists the global stations,
 * adds them to the scope and computes the magnitudes. Disabled with the
 * reason as its tooltip ([`globalStationsAction`]); a spinner while it runs.
 * `place` tells the 2 規模 button from the 4 定位 offer's.
 */
function GlobalStationsButton({
  event,
  t,
  place,
}: {
  event: EventView
  t: Translate
  place: "magnitude" | "locate"
}) {
  const events = useEventActions()
  const action = globalStationsAction(event, t)
  return (
    <Button
      data-ui="control"
      data-action="add-global-stations"
      data-place={place}
      data-running={action.running ? "" : undefined}
      size="xs"
      variant="outline"
      disabled={action.disabled}
      title={action.title}
      onClick={() => events.command({ type: "add_global_stations" })}
    >
      {action.running ? (
        <Spinner className="size-3" />
      ) : (
        <GlobeIcon className="size-3" />
      )}
      {t("event.add_global_stations")}
    </Button>
  )
}

/** The event's save state: 空白, 未儲存 ●, or 已儲存 with the file name. */
export function StateChip({
  event,
  t,
}: {
  event: EventView | null
  t: Translate
}) {
  const chip = headerChip(event)
  const base =
    "flex min-w-0 shrink items-center gap-1 rounded-[3px] bg-raised px-1.5 text-ui-sm leading-[18px]"
  switch (chip.state) {
    case "dirty":
      return (
        <span
          data-event-state="dirty"
          title={chip.name ?? undefined}
          className={cn(base, "shrink-0")}
        >
          {t("eventpanel.unsaved")}
          <span className="size-1.5 shrink-0 rounded-full bg-accent" />
        </span>
      )
    case "saved":
      return (
        <span
          data-event-state="saved"
          title={chip.name ?? undefined}
          className={cn(base, "text-muted-foreground")}
        >
          <span className="shrink-0">{t("eventpanel.saved")}</span>
          <span className="min-w-0 truncate font-mono select-text">
            {chip.name}
          </span>
        </span>
      )
    case "clean":
      return (
        <span
          data-event-state="clean"
          className={cn(base, "text-muted-foreground")}
        >
          {t("eventpanel.unsaved")}
        </span>
      )
    case "empty":
      return (
        <span
          data-event-state="empty"
          className={cn(base, "text-muted-foreground")}
        >
          {t("eventpanel.empty")}
        </span>
      )
  }
}

/**
 * The event's ⋯ menu. `onOpenSaved` replaces 開啟已儲存…'s default, which
 * shows the right column's 定位 tab.
 */
export function EventMenu({
  currentEventId,
  locked,
  hasOrigin,
  isManual,
  onOpenManual,
  onOpenSaved,
  t,
}: {
  currentEventId: string | null
  locked: boolean
  hasOrigin: boolean
  isManual: boolean
  onOpenManual: () => void
  onOpenSaved?: () => void
  t: Translate
}) {
  const actions = useActions()
  const events = useEventActions()
  const mod = keyCap("Mod", isMac())
  const busy = locked ? t("event.busy") : undefined
  return (
    <Menu.Root>
      <Menu.Trigger
        data-ui="control"
        data-event-menu
        aria-label={t("eventpanel.menu")}
        title={t("eventpanel.menu")}
        className="inline-flex size-(--control-h) items-center justify-center rounded-[3px] hover:bg-raised data-popup-open:bg-raised"
      >
        <EllipsisIcon className="size-3.5" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="z-50" align="end" sideOffset={4}>
          <Menu.Popup data-event-menu-popup className={MENU_POPUP}>
            {isManual ? (
              <Menu.Item
                data-menu="new"
                className={MENU_ITEM}
                onClick={() => events.open({ kind: "new_event" })}
              >
                <span className="flex-1">{t("eventpanel.new")}</span>
                <span className="pl-4 font-mono text-muted-foreground">
                  {mod}N
                </span>
              </Menu.Item>
            ) : (
              <Menu.Item
                data-menu="open-manual"
                className={MENU_ITEM}
                onClick={onOpenManual}
              >
                <span className="flex-1">{t("mode.analyze_in_manual")}</span>
              </Menu.Item>
            )}
            <Menu.Item
              data-menu="save"
              className={MENU_ITEM}
              disabled={locked}
              title={busy}
              onClick={() => events.command({ type: "save_event" })}
            >
              <span className="flex-1">{t("eventpanel.save")}</span>
              <span className="pl-4 font-mono text-muted-foreground">
                {mod}S
              </span>
            </Menu.Item>
            <Menu.SubmenuRoot>
              <Menu.SubmenuTrigger
                data-menu="export"
                className={cn(MENU_ITEM, "justify-between")}
                disabled={locked}
                title={busy}
              >
                {t("eventpanel.export")}
                <ChevronRightIcon className="size-3 text-muted-foreground" />
              </Menu.SubmenuTrigger>
              <Menu.Portal>
                <Menu.Positioner className="z-50" sideOffset={2}>
                  <Menu.Popup className={MENU_POPUP}>
                    {EXPORTS.map((item) => (
                      <Menu.Item
                        key={item.format}
                        data-export={item.format}
                        className={MENU_ITEM}
                        onClick={() =>
                          events.command({
                            type: "export_event",
                            format: item.format,
                          })
                        }
                      >
                        {item.label}
                      </Menu.Item>
                    ))}
                  </Menu.Popup>
                </Menu.Positioner>
              </Menu.Portal>
            </Menu.SubmenuRoot>
            <Menu.Item
              data-menu="share-image"
              className={MENU_ITEM}
              disabled={!hasOrigin}
              title={!hasOrigin ? t("share.locate_first") : undefined}
              onClick={() => actions.openModal({ kind: "share_report" })}
            >
              <span className="flex-1">{t("share.button")}</span>
            </Menu.Item>
            <Menu.Separator className={MENU_SEPARATOR} />
            <Menu.Item
              data-menu="open-saved"
              className={MENU_ITEM}
              onClick={
                onOpenSaved ??
                (() =>
                  actions.setEventPanel({ tab: "locate", collapsed: false }))
              }
            >
              {t("eventpanel.open_saved")}
            </Menu.Item>
            {isManual && currentEventId ? (
              <>
                <Menu.Separator className={MENU_SEPARATOR} />
                <Menu.Item
                  data-menu="remove-keep"
                  className={MENU_ITEM}
                  disabled={locked}
                  title={busy}
                  onClick={() =>
                    events.run({
                      kind: "remove_event",
                      id: currentEventId,
                      keep_picks: true,
                    })
                  }
                >
                  {t("events.remove_keep")}
                </Menu.Item>
                <Menu.Item
                  data-menu="remove-all"
                  className={cn(MENU_ITEM, "text-danger")}
                  disabled={locked}
                  title={busy}
                  onClick={() =>
                    events.run({
                      kind: "remove_event",
                      id: currentEventId,
                      keep_picks: false,
                    })
                  }
                >
                  {t("events.remove_all")}
                </Menu.Item>
              </>
            ) : null}
            {isManual ? (
              <>
                <Menu.Separator className={MENU_SEPARATOR} />
                <Menu.Item
                  data-menu="clear-workspace"
                  className={cn(MENU_ITEM, "text-danger")}
                  disabled={locked}
                  title={busy}
                  onClick={() => events.run({ kind: "clear_workspace" })}
                >
                  {t("events.clear")}
                </Menu.Item>
              </>
            ) : null}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  )
}
