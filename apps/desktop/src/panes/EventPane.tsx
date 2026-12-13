import { useState } from "react"
import { Menu } from "@base-ui/react/menu"
import {
  ActivityIcon,
  ChevronRightIcon,
  CrosshairIcon,
  EllipsisIcon,
  Share2Icon,
  SparklesIcon,
} from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import {
  emptyEventView,
  type EventCommand,
  type EventView,
} from "@/engine/client.ts"
import { MessageLine } from "@/event/controls.tsx"
import { EventsSection } from "@/event/EventsSection.tsx"
import { fixed, localStamp } from "@/event/format.ts"
import { LocateSection } from "@/event/LocateSection.tsx"
import { MagnitudeSection } from "@/event/MagnitudeSection.tsx"
import {
  autoPickCommand,
  disabledReason,
  hasStationTerms,
  headerChip,
  messagePlace,
  runningSection,
  suggestedAction,
  type MessagePlace,
  type Section,
  type Translate,
} from "@/event/panel.ts"
import { PicksSection } from "@/event/PicksSection.tsx"
import { fill } from "@/i18n/index.ts"
import { MENU_ITEM, MENU_POPUP, MENU_SEPARATOR } from "@/shell/menu.ts"
import { isMac, keyCap } from "@/state/keys.ts"
import {
  useActions,
  useAppMode,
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

/** Stands in until the engine's first event notice, so the sections are always there. */
const WAITING: EventView = emptyEventView({
  prerequisites: {
    locate: { key: "event.need_picks", args: { picks: "0", stations: "0" } },
    autopick: null,
    magnitudes: { key: "event.locate_first", args: {} },
  },
})

/**
 * The active event inspector (picking, locate, magnitude, CMT beachball),
 * hosted inside RightColumn's 事件 tab.
 *
 * The primary workflow buttons live in a pinned, equal-width ActionDock at the
 * top so their position and size never shift as pick or arrival tables grow.
 */
export function EventPane() {
  const { t } = useLocale()
  const mode = useAppMode()
  const actions = useActions()
  const open = useWorkspace((state) => state.eventPanel.open)
  const events = useEventActions()
  const event = useSessionSelector((state) => state.event)
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
  const view = event ?? WAITING

  // The section of the last action or job: where a message that does not
  // name its section (an error, a cancel) is shown.
  const [lastPlace, setLastPlace] = useState<MessagePlace>("picks")
  const running = runningSection(view.pending)
  if (running !== null && running !== lastPlace) {
    setLastPlace(running)
  }

  const send = (section: Section, cmd: EventCommand) => {
    setLastPlace(section)
    events.command(cmd)
  }

  const showAutoPick =
    (mode === "file" && mseed !== null) ||
    (mode === "history" && history?.state === "ready")
  const suggestion = suggestedAction(view)
  const message = view.message
  const place = message ? messagePlace(message.key, lastPlace) : null
  const messageAt = (at: MessagePlace) => (place === at ? message : null)
  const locked = view.pending !== null

  return (
    <div
      data-panel="event"
      className="flex min-h-0 flex-1 flex-col overflow-hidden bg-panel"
    >
      <div className="flex h-7 shrink-0 items-center gap-1 border-b px-2">
        <StateChip event={event} t={t} />
        <div className="min-w-0 flex-1" />
        <Button
          data-ui="control"
          data-event-share
          size="xs"
          variant="ghost"
          className="h-5 gap-1 px-1.5 text-[11px]"
          disabled={view.origin === null}
          title={
            view.origin === null ? t("share.locate_first") : t("share.button")
          }
          onClick={() => actions.openModal({ kind: "share_report" })}
        >
          <Share2Icon className="size-3" />
          <span>{t("share.button_short")}</span>
        </Button>
        <EventMenu
          locked={locked}
          hasOrigin={view.origin !== null}
          t={t}
          onHeader={() => setLastPlace("header")}
        />
      </div>
      <WorkflowActionDock
        event={view}
        t={t}
        showAutoPick={showAutoPick}
        suggestion={suggestion}
        send={send}
      />
      {view.reference ? <ReferenceLine event={view} t={t} /> : null}
      {messageAt("header") ? (
        <div className="shrink-0 border-b px-2 py-1">
          <MessageLine message={messageAt("header")} t={t} />
        </div>
      ) : null}
      <div
        data-event-sections
        data-scroll
        className="flex min-h-0 flex-1 flex-col overflow-y-auto"
      >
        <EventsSection
          event={view}
          t={t}
          open={open.events}
          message={messageAt("events")}
          send={send}
        />
        <PicksSection
          event={view}
          t={t}
          open={open.picks}
          message={messageAt("picks")}
          send={send}
        />
        <LocateSection
          event={view}
          t={t}
          open={open.locate}
          primary={suggestion === "locate"}
          message={messageAt("locate")}
          send={send}
        />
        <MagnitudeSection
          event={view}
          t={t}
          open={open.magnitude}
          message={messageAt("magnitude")}
          send={send}
        />
      </div>
    </div>
  )
}

/**
 * Fixed, aligned workflow action bar pinned above the scrollable sections:
 * equal-width 32 px buttons for 自動挑選 (file/history) · 定位 · 計算規模.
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

  const magReason = disabledReason(
    "magnitude",
    event.pending,
    event.prerequisites.magnitudes,
    t
  )
  const magDisabled = locked || event.prerequisites.magnitudes !== null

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

  const runMagnitude = () => {
    send("magnitude", { type: "compute_magnitudes" })
  }

  const autoPrimary = showAutoPick && suggestion === "autopick"
  const locatePrimary = suggestion === "locate"
  const magPrimary = suggestion === "magnitude"

  // Show the single most relevant prerequisite hint under the bar without jitter.
  const hint =
    !locked &&
    (autoPrimary && autoDisabled
      ? autoReason
      : locateDisabled && !showAutoPick
        ? locateReason
        : locatePrimary && locateDisabled
          ? locateReason
          : magPrimary && magDisabled
            ? magReason
            : null)

  return (
    <div
      data-workflow-dock
      className="flex shrink-0 flex-col gap-1.5 border-b bg-panel px-2 py-2"
    >
      <div
        className={cn(
          "grid gap-1.5",
          showAutoPick ? "grid-cols-3" : "grid-cols-2"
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
            className="h-8 w-full justify-center gap-1.5 px-2 text-[12px] font-medium"
            onClick={runAutoPick}
          >
            {activeRun === "picks" ? (
              <Spinner className="size-3.5 shrink-0" />
            ) : (
              <SparklesIcon className="size-3.5 shrink-0" />
            )}
            <span className="truncate">{t("inspector.run_auto")}</span>
          </Button>
        ) : null}
        <Button
          data-ui="control"
          data-action="locate"
          data-primary={locatePrimary ? "" : undefined}
          data-running={activeRun === "locate" ? "" : undefined}
          size="sm"
          variant={locatePrimary ? "default" : "outline"}
          disabled={locateDisabled}
          title={locateDisabled && locateReason ? locateReason : undefined}
          className="h-8 w-full justify-center gap-1.5 px-2 text-[12px] font-medium"
          onClick={runLocate}
        >
          {activeRun === "locate" ? (
            <Spinner className="size-3.5 shrink-0" />
          ) : (
            <CrosshairIcon className="size-3.5 shrink-0" />
          )}
          <span className="truncate">{t("inspector.run_locate")}</span>
        </Button>
        <Button
          data-ui="control"
          data-action="magnitude"
          data-primary={magPrimary ? "" : undefined}
          data-running={activeRun === "magnitude" ? "" : undefined}
          size="sm"
          variant={magPrimary ? "default" : "outline"}
          disabled={magDisabled}
          title={magDisabled && magReason ? magReason : undefined}
          className="h-8 w-full justify-center gap-1.5 px-2 text-[12px] font-medium"
          onClick={runMagnitude}
        >
          {activeRun === "magnitude" ? (
            <Spinner className="size-3.5 shrink-0" />
          ) : (
            <ActivityIcon className="size-3.5 shrink-0" />
          )}
          <span className="truncate">{t("inspector.run_magnitude")}</span>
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
  locked,
  hasOrigin,
  t,
  onHeader,
}: {
  locked: boolean
  hasOrigin: boolean
  t: Translate
  onHeader: () => void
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
            {/* A new event cancels a running job, so it stays enabled. */}
            <Menu.Item
              data-menu="new"
              className={MENU_ITEM}
              onClick={() => {
                onHeader()
                events.open({ kind: "new_event" })
              }}
            >
              <span className="flex-1">{t("eventpanel.new")}</span>
              <span className="pl-4 font-mono text-dim">{mod}N</span>
            </Menu.Item>
            <Menu.Item
              data-menu="save"
              className={MENU_ITEM}
              disabled={locked}
              title={busy}
              onClick={() => {
                onHeader()
                events.command({ type: "save_event" })
              }}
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
                        onClick={() => {
                          onHeader()
                          events.command({
                            type: "export_event",
                            format: item.format,
                          })
                        }}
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
              onClick={() =>
                actions.setEventPanel({ tab: "locate", collapsed: false })
              }
            >
              {t("eventpanel.open_saved")}
            </Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  )
}

/** `目錄參考 M4.6 · 03:43:24 · 13 km SSE of Hualien · 深 14 km`. */
function ReferenceLine({ event, t }: { event: EventView; t: Translate }) {
  const { offsetSeconds } = useTimeZone()
  const reference = event.reference
  if (!reference) {
    return null
  }
  const magnitude =
    reference.magnitude === null || !Number.isFinite(reference.magnitude)
      ? "M—"
      : `M${reference.magnitude.toFixed(1)}`
  const parts = [
    magnitude,
    localStamp(reference.time, offsetSeconds).slice(11),
    reference.place,
  ]
  if (reference.depth_km !== null && Number.isFinite(reference.depth_km)) {
    parts.push(
      fill(t("eventpanel.depth"), { km: fixed(reference.depth_km, 0) })
    )
  }
  const text = `${t("eventpanel.reference")} ${parts.join(" · ")}`
  return (
    <p
      data-reference={reference.catalog_id}
      title={text}
      className="shrink-0 truncate border-b px-2 py-1 text-[11px] text-muted-foreground"
    >
      {text}
    </p>
  )
}
