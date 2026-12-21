import type { ReactNode } from "react"
import { ChevronDownIcon, ChevronRightIcon, XIcon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { SectionLabel } from "@/components/ui/section-label.tsx"
import type { EventCommand, EventView } from "@/engine/client.ts"
import { MessageLine } from "@/event/controls.tsx"
import { MagnitudeWarning } from "@/event/MagnitudeWarning.tsx"
import {
  ArrivalTableView,
  LocateDetailsCard,
  OriginHeroCard,
} from "@/event/LocateSection.tsx"
import {
  FocalMechanismCard,
  MagnitudeCard,
  WaveformFitCard,
} from "@/event/MagnitudeSection.tsx"
import { depthText } from "@/event/format.ts"
import type { Section } from "@/event/panel.ts"
import { PicksTabView } from "@/event/PicksSection.tsx"
import { fill } from "@/i18n/index.ts"
import { countText, originStamp } from "@/monitor/format.ts"
import { statusChipClass } from "@/shell/EventsTab.tsx"
import { useVelocityModels } from "@/state/config.ts"
import {
  useEventActions,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import { cn } from "cn"
import { EventMenu, StateChip } from "./EventPane.tsx"
import { eventSummary, hasOpenedEvent } from "./eventSummary.ts"
import { useOpenInManual } from "./useOpenInManual.ts"

/**
 * The bottom of the live window's 事件 column (docs/UI_REDESIGN.md 3.1): the
 * summary card of the open event, or a hint when none is open. The slot is
 * always there, so the column never rearranges itself; `details` (▸ 詳情)
 * stays as the user left it from one event to the next.
 */
export function EventSummarySlot({
  details,
  onDetails,
  onOpenSaved,
}: {
  details: boolean
  onDetails: (open: boolean) => void
  onOpenSaved: () => void
}) {
  const { t } = useLocale()
  const event = useSessionSelector((state) => state.event)
  if (!event || !hasOpenedEvent(event)) {
    return (
      <p
        data-ui="label"
        data-event-summary-empty
        className="shrink-0 border-t px-3 py-2 text-ui-sm text-muted-foreground"
      >
        {t("live.events.none_selected")}
      </p>
    )
  }
  return (
    <EventSummaryCard
      event={event}
      details={details}
      onDetails={onDetails}
      onOpenSaved={onOpenSaved}
    />
  )
}

/**
 * The read-only summary of the open event: magnitude, status (更新中 r3 /
 * 定案 / 撤銷, else where it came from), time, place, depth, quality and
 * picks, with `審閱 ⏎`, which hands it to the review desk
 * (`src/state/review.ts`). `▸ 詳情` unfolds today's read-only cards: the
 * overview (origin, magnitudes, focal mechanism, waveform fit, location
 * details), the picks and the arrivals.
 */
export function EventSummaryCard({
  event,
  details,
  onDetails,
  onOpenSaved,
}: {
  event: EventView
  details: boolean
  onDetails: (open: boolean) => void
  onOpenSaved: () => void
}) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const events = useEventActions()
  const items = useSessionSelector((state) => state.autoEvents)
  const hasSavedEvent = useWorkspace(
    (state) => state.savedRows !== null || state.savedWindow !== null
  )
  const openManual = useOpenInManual()
  const models = useVelocityModels()
  const summary = eventSummary(event, items)
  const review = () => openManual(event)
  const canExit =
    hasSavedEvent ||
    event.auto_id !== null ||
    event.reference !== null ||
    event.path !== null
  const facts = [
    depthText(summary.depthKm, summary.depthFixed, summary.depthSource, 1, t),
    summary.quality ?? "—",
    `${countText(summary.picks)}/${countText(summary.stations)}`,
  ]

  return (
    <section
      data-event-summary
      data-source={summary.source ?? "none"}
      data-details={details ? "true" : "false"}
      className={cn(
        "flex flex-col border-t bg-panel",
        details ? "min-h-0 flex-[2]" : "shrink-0"
      )}
    >
      <div className="flex shrink-0 flex-col gap-1 px-2.5 py-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <span
            data-ui="label"
            data-summary-magnitude
            title={
              summary.magnitudeLowerBound
                ? t("event.mag_lower_bound")
                : undefined
            }
            className="shrink-0 font-mono text-[15px] leading-none font-semibold tabular-nums"
          >
            {summary.magnitude}
          </span>
          <MagnitudeWarning warnings={summary.magnitudeWarnings} t={t} />
          {summary.status ? (
            <span
              data-ui="label"
              data-summary-status={summary.autoStatus ?? summary.source ?? ""}
              className={cn(
                "inline-flex h-4 shrink-0 items-center rounded-[2px] border px-1 text-ui-sm whitespace-nowrap",
                statusChipClass(summary.autoStatus)
              )}
            >
              {fill(t(summary.status.key), summary.status.args)}
            </span>
          ) : null}
          <div className="min-w-0 flex-1" />
          <EventMenu
            currentEventId={event.current_id}
            locked={event.pending !== null}
            hasOrigin={event.origin !== null}
            isManual={false}
            onOpenManual={review}
            onOpenSaved={onOpenSaved}
            t={t}
          />
          {canExit ? (
            <Button
              data-ui="control"
              data-exit-event
              size="icon-xs"
              variant="ghost"
              aria-label={t("eventpanel.exit")}
              title={t("eventpanel.exit_tip")}
              className="text-muted-foreground hover:text-foreground"
              onClick={() => events.returnToLive()}
            >
              <XIcon className="size-3.5" />
            </Button>
          ) : null}
        </div>
        <div
          data-ui="label"
          data-summary-where
          className="flex min-w-0 items-center gap-1.5 text-ui-sm"
        >
          <span className="shrink-0 font-mono whitespace-nowrap text-muted-foreground tabular-nums">
            {originStamp(summary.time, offsetSeconds)}
          </span>
          <span className="min-w-0 truncate" title={summary.place}>
            {summary.place}
          </span>
        </div>
        <div
          data-ui="label"
          data-summary-facts
          className="flex min-w-0 items-center gap-1.5 font-mono text-ui-sm text-muted-foreground tabular-nums"
        >
          {facts.map((fact, index) => (
            <span key={index} className="flex shrink-0 items-center gap-1.5">
              {index > 0 ? <span className="text-dim">·</span> : null}
              <span>{fact}</span>
            </span>
          ))}
        </div>
        {event.message ? (
          <div className="min-w-0">
            <MessageLine message={event.message} t={t} models={models} />
          </div>
        ) : null}
        <div className="mt-0.5 flex min-w-0 items-center gap-1.5">
          <Button
            data-ui="control"
            data-reanalyze-manual
            size="xs"
            variant="default"
            title={t("live.events.review_tip")}
            onClick={review}
          >
            <span>{t("live.events.review")}</span>
            <span aria-hidden className="font-mono text-ui-sm opacity-80">
              ⏎
            </span>
          </Button>
          <div className="min-w-0 flex-1" />
          <Button
            data-ui="control"
            data-summary-details
            size="xs"
            variant="ghost"
            aria-expanded={details}
            className="gap-0.5 text-muted-foreground"
            onClick={() => onDetails(!details)}
          >
            {details ? (
              <ChevronDownIcon className="size-3" />
            ) : (
              <ChevronRightIcon className="size-3" />
            )}
            <span>{t("live.events.details")}</span>
          </Button>
        </div>
      </div>
      {details ? <EventDetails event={event} /> : null}
    </section>
  )
}

/** The read-only cards under `▸ 詳情`, in one scroll region. */
function EventDetails({ event }: { event: EventView }) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const events = useEventActions()
  // Read-only: nothing here edits, but the shared cards take a sender.
  const send = (_section: Section, cmd: EventCommand) => {
    events.command(cmd)
  }
  return (
    <div
      data-event-details
      data-scroll
      className="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto border-t px-2 pt-1 pb-2"
    >
      <DetailCard id="overview" title={t("eventpanel.tab_overview")}>
        <div className="flex min-w-0 items-center px-2 pt-1.5">
          <StateChip event={event} t={t} />
        </div>
        {event.origin !== null ? (
          <OriginHeroCard event={event} t={t} readOnly />
        ) : null}
        <div data-event-overview className="flex flex-col gap-2 p-2">
          <MagnitudeCard event={event} t={t} offsetSeconds={offsetSeconds} />
          <FocalMechanismCard event={event} t={t} />
          <WaveformFitCard event={event} t={t} />
          <LocateDetailsCard
            event={event}
            t={t}
            showSolver={false}
            send={send}
          />
        </div>
      </DetailCard>
      <DetailCard
        id="picks"
        title={t("eventpanel.tab_picks")}
        count={event.picks.length}
      >
        <PicksTabView event={event} t={t} send={send} />
      </DetailCard>
      <DetailCard
        id="arrivals"
        title={t("eventpanel.tab_arrivals")}
        count={event.origin?.arrivals.length ?? 0}
      >
        <ArrivalTableView event={event} t={t} />
      </DetailCard>
    </div>
  )
}

function DetailCard({
  id,
  title,
  count,
  children,
}: {
  id: "overview" | "picks" | "arrivals"
  title: string
  count?: number
  children: ReactNode
}) {
  return (
    <section
      data-event-detail={id}
      className="flex shrink-0 flex-col rounded-[5px] border bg-panel"
    >
      <div className="flex h-6 shrink-0 items-center gap-1.5 border-b px-2">
        <SectionLabel as="h3" className="shrink-0">
          {title}
        </SectionLabel>
        {count !== undefined ? (
          <span className="font-mono text-micro text-muted-foreground tabular-nums">
            {count}
          </span>
        ) : null}
      </div>
      {children}
    </section>
  )
}
