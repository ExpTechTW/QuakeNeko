import { useState } from "react"
import { Menu } from "@base-ui/react/menu"
import {
  ChevronLeftIcon,
  ChevronRightIcon,
  EllipsisIcon,
  FileTextIcon,
} from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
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
  headerChip,
  messagePlace,
  runningSection,
  suggestedAction,
  type MessagePlace,
  type Section,
  type Translate,
} from "@/event/panel.ts"
import { PicksSection } from "@/event/PicksSection.tsx"
import { useEventLoad } from "@/event/useEventLoad.ts"
import { fill } from "@/i18n/index.ts"
import { MENU_ITEM, MENU_POPUP, MENU_SEPARATOR } from "@/shell/menu.ts"
import { isMac, keyCap } from "@/state/keys.ts"
import {
  useActions,
  useAppMode,
  useEventActions,
  useLocale,
  useSessionSelector,
  useWorkspace,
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
 * The current event (docs/DESIGN.md, "Event panel"): 320 px, collapsible to
 * a 28 px strip. Also owns the event-load behaviour: a newly loaded event
 * replaces the wave rows and window once.
 */
export function EventPane() {
  useEventLoad()
  const { t } = useLocale()
  const mode = useAppMode()
  const actions = useActions()
  const collapsed = useWorkspace((state) => state.eventPanel.collapsed)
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

  if (collapsed) {
    return (
      <aside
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
        <span className="relative mt-1" title={t("eventpanel.title")}>
          <FileTextIcon className="size-3.5 text-muted-foreground" />
          {event?.dirty ? (
            <span className="absolute -top-0.5 -right-0.5 size-1.5 rounded-full bg-accent" />
          ) : null}
        </span>
      </aside>
    )
  }

  const suggestion = suggestedAction(view)
  const message = view.message
  const place = message ? messagePlace(message.key, lastPlace) : null
  const messageAt = (at: MessagePlace) => (place === at ? message : null)
  const locked = view.pending !== null

  return (
    <aside
      data-event-panel
      data-panel-collapsed="false"
      className="flex w-80 shrink-0 flex-col overflow-hidden border-l bg-panel"
    >
      <div className="flex h-[30px] shrink-0 items-center gap-1.5 border-b px-2">
        <h2 className="shrink-0 font-medium">{t("eventpanel.title")}</h2>
        <StateChip event={event} t={t} />
        <div className="min-w-0 flex-1" />
        <EventMenu
          locked={locked}
          t={t}
          onHeader={() => setLastPlace("header")}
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
          primary={
            ((mode === "file" && mseed !== null) ||
              (mode === "history" && history?.state === "ready")) &&
            suggestion === "autopick"
          }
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
          primary={suggestion === "magnitude"}
          message={messageAt("magnitude")}
          send={send}
        />
      </div>
    </aside>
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
  t,
  onHeader,
}: {
  locked: boolean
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
            <Menu.Separator className={MENU_SEPARATOR} />
            <Menu.Item
              data-menu="open-saved"
              className={MENU_ITEM}
              onClick={() =>
                actions.setLeft({ tab: "events", collapsed: false })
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
