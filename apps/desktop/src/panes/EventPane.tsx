import { useState } from "react"
import { Menu } from "@base-ui/react/menu"
import {
  ChevronLeftIcon,
  ChevronRightIcon,
  CrosshairIcon,
  EllipsisIcon,
  SlidersHorizontalIcon,
  SparklesIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import {
  emptyEventView,
  type EventCommand,
  type EventView,
} from "@/engine/client.ts"
import { MessageLine } from "@/event/controls.tsx"
import { EventsTabView } from "@/event/EventsSection.tsx"
import { eventFocusWindow, eventListRows, unassociatedRows } from "@/event/list.ts"
import {
  ArrivalTableView,
  LocateDetailsCard,
  OriginHeroCard,
} from "@/event/LocateSection.tsx"
import { MagnitudeCard } from "@/event/MagnitudeSection.tsx"
import {
  autoPickCommand,
  disabledReason,
  hasStationTerms,
  headerChip,
  runningSection,
  suggestedAction,
  type Section,
  type Translate,
} from "@/event/panel.ts"
import { PicksTabView } from "@/event/PicksSection.tsx"
import { fill } from "@/i18n/index.ts"
import { MENU_ITEM, MENU_POPUP, MENU_SEPARATOR } from "@/shell/menu.ts"
import { isMac, keyCap } from "@/state/keys.ts"
import {
  useActions,
  useAppMode,
  useEngine,
  useEngineNow,
  useEventActions,
  useLocale,
  useSessionSelector,
  useWorkspace,
  useWorkspaceStore,
} from "@/state/provider.tsx"
import { cn } from "cn"

const EXPORTS = [
  { format: "hypo71", label: "HYPO71" },
  { format: "quakeml", label: "QuakeML" },
  { format: "json", label: "JSON" },
] as const

type SubTab = "overview" | "picks" | "arrivals" | "events"

/** Stands in until the engine's first event notice, so the panel is always ready. */
const WAITING: EventView = emptyEventView({
  prerequisites: {
    locate: { key: "event.need_picks", args: { picks: "0", stations: "0" } },
    autopick: null,
    magnitudes: { key: "event.locate_first", args: {} },
  },
})

/**
 * Clean, calm, high-density event inspector inside RightColumn's 事件 tab:
 *   1. Single-line status bar (StateChip + inline multi-event switcher + menu)
 *   2. Pinned OriginHeroCard when located (magnitude, quality, quick share/map/copy, KPIs)
 *   3. Equal-width workflow action dock (自動挑選 · 定位 · 計算規模)
 *   4. Focused sub-tabs (概覽 · 挑選 · 到時 · 清單) so every table gets full height
 */
export function EventPane() {
  const { t } = useLocale()
  const mode = useAppMode()
  const isManual = mode === "manual"
  const engine = useEngine()
  const actions = useActions()
  const events = useEventActions()
  const now = useEngineNow()
  const store = useWorkspaceStore()
  const event = useSessionSelector((state) => state.event)
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
  const view = event ?? WAITING

  const hasOrigin = view.origin !== null
  const eventRows = eventListRows(view)
  const looseCount = Math.max(view.unassociated, unassociatedRows(view).length)
  const showEventsTab = isManual && (eventRows.length > 1 || looseCount > 0)

  const openInManual = () => {
    const originTime = view.origin?.time
    if (originTime !== null && originTime !== undefined && Number.isFinite(originTime)) {
      void engine
        .openManualWindow({
          tab: "history",
          t0: originTime - 60,
          t1: originTime + 240,
        })
        .catch(() => undefined)
      return
    }
    const win = store.getState().window
    if (win.kind === "fixed") {
      void engine
        .openManualWindow({ tab: "history", t0: win.t0, t1: win.t1 })
        .catch(() => undefined)
      return
    }
    const t1 = Math.floor(now())
    const t0 = t1 - Math.min(Math.max(win.span_s, 300), 3600)
    void engine
      .openManualWindow({ tab: "history", t0, t1 })
      .catch(() => undefined)
  }

  // Auto mode without an opened event: guide users cleanly to Manual mode.
  if (!isManual && !hasOrigin && view.picks.length === 0) {
    return (
      <div
        data-panel="event"
        className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 overflow-hidden bg-panel px-5 text-center"
      >
        <SlidersHorizontalIcon className="size-6 text-muted-foreground" />
        <p className="text-[13px] font-medium text-foreground">
          {t("mode.auto_only_title")}
        </p>
        <p className="max-w-[260px] text-[11px] leading-relaxed text-muted-foreground">
          {t("mode.auto_only_hint")}
        </p>
        <Button
          data-ui="control"
          data-guide-manual
          size="sm"
          variant="default"
          className="mt-1 gap-1.5"
          onClick={openInManual}
        >
          <SlidersHorizontalIcon className="size-3.5" />
          {t("mode.open_manual")}
        </Button>
      </div>
    )
  }

  // Auto-select Overview when opening or finishing a location, and Picks when blank.
  const contextKey = `${view.current_id}:${hasOrigin ? "1" : "0"}`
  const [tabState, setTabState] = useState<{ key: string; tab: SubTab }>(() => ({
    key: contextKey,
    tab: hasOrigin ? "overview" : "picks",
  }))

  let activeTab: SubTab =
    tabState.key === contextKey
      ? tabState.tab
      : hasOrigin
        ? "overview"
        : "picks"
  if (activeTab === "arrivals" && !hasOrigin) {
    activeTab = "picks"
  }
  if (activeTab === "events" && !showEventsTab) {
    activeTab = hasOrigin ? "overview" : "picks"
  }

  const selectTab = (tab: SubTab) => setTabState({ key: contextKey, tab })

  const send = (_section: Section, cmd: EventCommand) => {
    events.command(cmd)
  }

  const showAutoPick =
    isManual && (mseed !== null || history?.state === "ready")
  const suggestion = suggestedAction(view)
  const locked = view.pending !== null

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

  const tabs: { id: SubTab; label: string; count?: number }[] = [
    { id: "overview", label: t("eventpanel.tab_overview") },
    {
      id: "picks",
      label: t("eventpanel.tab_picks"),
      count: view.picks.length,
    },
    ...(hasOrigin
      ? [
          {
            id: "arrivals" as const,
            label: t("eventpanel.tab_arrivals"),
            count: view.origin?.arrivals.length ?? 0,
          },
        ]
      : []),
    ...(showEventsTab
      ? [
          {
            id: "events" as const,
            label: t("eventpanel.tab_events"),
            count: eventRows.length,
          },
        ]
      : []),
  ]

  return (
    <div
      data-panel="event"
      className="flex min-h-0 flex-1 flex-col overflow-hidden bg-panel"
    >
      {/* Compact single-line status bar */}
      <div className="flex h-7 shrink-0 items-center gap-1.5 border-b px-2">
        <StateChip event={event} t={t} />
        {isManual && eventRows.length > 1 ? (
          <div className="flex shrink-0 items-center rounded-[3px] border bg-raised/60 font-mono text-[10px] tabular-nums">
            <button
              type="button"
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
              data-ui="control"
              className="px-1 text-foreground hover:text-accent"
              title={t("events.list")}
              onClick={() => selectTab("events")}
            >
              #{Math.max(1, currentIdx + 1)}/{eventRows.length}
            </button>
            <button
              type="button"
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
        <EventMenu
          currentEventId={event?.current_id ?? null}
          locked={locked}
          hasOrigin={hasOrigin}
          isManual={isManual}
          onOpenManual={openInManual}
          t={t}
        />
      </div>

      {/* Pinned earthquake hero summary when located */}
      {hasOrigin ? (
        <OriginHeroCard
          event={view}
          t={t}
          primary={suggestion === "locate"}
          readOnly={!isManual}
          send={send}
        />
      ) : null}

      {/* Manual mode: workflow action dock; Auto mode: guide to Manual mode */}
      {isManual ? (
        <WorkflowActionDock
          event={view}
          t={t}
          showAutoPick={showAutoPick}
          suggestion={suggestion}
          send={send}
        />
      ) : (
        <div className="shrink-0 border-b bg-panel px-2 py-2">
          <Button
            data-ui="control"
            data-reanalyze-manual
            size="sm"
            variant="outline"
            className="h-7 w-full justify-center gap-1.5 text-[11px] font-medium"
            onClick={openInManual}
          >
            <SlidersHorizontalIcon className="size-3 shrink-0" />
            <span className="truncate">{t("mode.analyze_in_manual")}</span>
          </Button>
        </div>
      )}

      {/* Unified feedback / error banner so messages are never lost across tabs */}
      {view.message ? (
        <div className="shrink-0 border-b bg-raised/35 px-2.5 py-1.5">
          <MessageLine message={view.message} t={t} />
        </div>
      ) : null}

      {/* Clean segmented sub-tabs */}
      <div
        role="tablist"
        className="flex h-8 shrink-0 items-stretch gap-1 border-b px-2"
      >
        {tabs.map((item) => {
          const active = activeTab === item.id
          return (
            <button
              key={item.id}
              type="button"
              role="tab"
              aria-selected={active}
              data-ui="control"
              data-event-subtab={item.id}
              className={cn(
                "relative flex items-center gap-1 border-b-2 px-1.5 text-[11px] font-medium transition-colors",
                active
                  ? "border-accent text-foreground"
                  : "border-transparent text-muted-foreground hover:text-foreground"
              )}
              onClick={() => selectTab(item.id)}
            >
              <span>{item.label}</span>
              {item.count !== undefined ? (
                <span
                  className={cn(
                    "inline-flex h-3.5 min-w-3.5 items-center justify-center rounded-full px-1 font-mono text-[10px] leading-none tabular-nums",
                    active
                      ? "bg-accent/15 text-accent"
                      : "bg-raised text-muted-foreground"
                  )}
                >
                  {item.count}
                </span>
              ) : null}
            </button>
          )
        })}
      </div>

      {/* Focused sub-tab content gets full remaining height */}
      {activeTab === "overview" ? (
        <div
          data-event-overview
          data-scroll
          className="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto p-2"
        >
          <MagnitudeCard event={view} t={t} />
          <LocateDetailsCard
            event={view}
            t={t}
            showSolver={isManual}
            send={send}
          />
        </div>
      ) : activeTab === "picks" ? (
        <PicksTabView event={view} t={t} send={send} />
      ) : activeTab === "arrivals" ? (
        <ArrivalTableView event={view} t={t} />
      ) : (
        <EventsTabView event={view} t={t} send={send} />
      )}
    </div>
  )
}

/**
 * Fixed, aligned workflow action bar: equal-width 28 px buttons for
 * 自動挑選 (file/history) · 定位 (computes hypocenter, magnitudes & CMT).
 */
function WorkflowActionDock({
  event,
  t,
  showAutoPick,
  suggestion,
  send,
}: {
  event: EventView
  t: Translate
  showAutoPick: boolean
  suggestion: ReturnType<typeof suggestedAction>
  send: (section: Section, cmd: EventCommand) => void
}) {
  const store = useWorkspaceStore()
  const now = useEngineNow()
  const waveRows = useWorkspace((state) => state.rows)
  const waveWindow = useWorkspace((state) => state.window)
  const prefs = useWorkspace((state) => state.prefs)
  const locked = event.pending !== null
  const activeRun = runningSection(event.pending)
  const terms = hasStationTerms(prefs.model)

  const auto = autoPickCommand(
    { rows: waveRows, window: waveWindow },
    prefs.method,
    now()
  )
  const autoReason = disabledReason(
    "picks",
    event.pending,
    event.prerequisites.autopick,
    t,
    "reason" in auto ? auto.reason : null
  )
  const autoDisabled =
    locked || event.prerequisites.autopick !== null || "reason" in auto

  const locateReason = disabledReason(
    "locate",
    event.pending,
    event.prerequisites.locate,
    t
  )
  const locateDisabled = locked || event.prerequisites.locate !== null

  const runAutoPick = () => {
    const next = autoPickCommand(
      store.getState(),
      store.getState().prefs.method,
      now()
    )
    if ("cmd" in next) {
      send("picks", next.cmd)
    }
  }

  const runLocate = () => {
    send("locate", {
      type: "locate",
      model: prefs.model,
      station_terms: terms && prefs.stationTerms,
    })
  }

  const autoPrimary = showAutoPick && suggestion === "autopick"
  const locatePrimary =
    suggestion === "locate" || suggestion === "magnitude"
  const locating = activeRun === "locate" || activeRun === "magnitude"

  const hint =
    !locked &&
    (autoPrimary && autoDisabled
      ? autoReason
      : locateDisabled && !showAutoPick && event.origin === null
        ? locateReason
        : locatePrimary && locateDisabled
          ? locateReason
          : null)

  return (
    <div
      data-workflow-dock
      className="flex shrink-0 flex-col gap-1.5 border-b bg-panel px-2 py-2"
    >
      <div
        className={cn(
          "grid gap-1.5",
          showAutoPick ? "grid-cols-2" : "grid-cols-1"
        )}
      >
        {showAutoPick ? (
          <Button
            data-ui="control"
            data-action="autopick"
            data-primary={autoPrimary ? "" : undefined}
            data-running={activeRun === "picks" ? "" : undefined}
            size="sm"
            variant={autoPrimary ? "default" : "outline"}
            disabled={autoDisabled}
            title={
              autoDisabled && autoReason
                ? autoReason
                : fill(t("event.autopick_hint"), {
                    rows: String(waveRows.length),
                  })
            }
            className="h-7 w-full justify-center gap-1.5 px-2 text-[11px] font-medium"
            onClick={runAutoPick}
          >
            {activeRun === "picks" ? (
              <Spinner className="size-3 shrink-0" />
            ) : (
              <SparklesIcon className="size-3 shrink-0" />
            )}
            <span className="truncate">{t("inspector.run_auto")}</span>
          </Button>
        ) : null}
        <Button
          data-ui="control"
          data-action="locate"
          data-primary={locatePrimary ? "" : undefined}
          data-running={locating ? "" : undefined}
          size="sm"
          variant={locatePrimary ? "default" : "outline"}
          disabled={locateDisabled}
          title={locateDisabled && locateReason ? locateReason : undefined}
          className="h-7 w-full justify-center gap-1.5 px-2 text-[11px] font-medium"
          onClick={runLocate}
        >
          {locating ? (
            <Spinner className="size-3 shrink-0" />
          ) : (
            <CrosshairIcon className="size-3 shrink-0" />
          )}
          <span className="truncate">{t("inspector.run_locate")}</span>
        </Button>
      </div>
      {hint ? (
        <p
          data-ui="label"
          data-workflow-hint
          className="text-[11px] leading-tight break-words text-muted-foreground"
        >
          {hint}
        </p>
      ) : null}
    </div>
  )
}

function StateChip({ event, t }: { event: EventView | null; t: Translate }) {
  const chip = headerChip(event)
  const base =
    "flex min-w-0 shrink items-center gap-1 rounded-[3px] bg-raised px-1.5 text-[11px] leading-[18px]"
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

function EventMenu({
  currentEventId,
  locked,
  hasOrigin,
  isManual,
  onOpenManual,
  t,
}: {
  currentEventId: string | null
  locked: boolean
  hasOrigin: boolean
  isManual: boolean
  onOpenManual: () => void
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
        className="inline-flex size-[22px] items-center justify-center rounded-[3px] hover:bg-raised data-popup-open:bg-raised"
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
                <span className="pl-4 font-mono text-dim">{mod}N</span>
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
              <span className="pl-4 font-mono text-dim">{mod}S</span>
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
            {isManual ? (
              <Menu.Item
                data-menu="recompute-magnitude"
                className={MENU_ITEM}
                disabled={locked || !hasOrigin}
                title={
                  busy ?? (!hasOrigin ? t("event.locate_first") : undefined)
                }
                onClick={() => events.command({ type: "compute_magnitudes" })}
              >
                <span className="flex-1">{t("inspector.run_magnitude")}</span>
              </Menu.Item>
            ) : null}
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
              onClick={() =>
                actions.setEventPanel({ tab: "locate", collapsed: false })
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
