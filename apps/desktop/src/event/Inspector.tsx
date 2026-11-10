import { Fragment, useState, type ReactNode } from "react"
import { Menu } from "@base-ui/react/menu"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { EventCommand, EventView } from "@/engine/client.ts"
import { fill, translate, type Locale } from "@/i18n/index.ts"
import { formatClock } from "@/wave/interact.ts"
import { fixed, originTime, qualityText, signed } from "./format.ts"
import { PickList } from "./PickList.tsx"
import {
  actionReason,
  defaultOpenStep,
  magnitudeResultLine,
  originResultParts,
  pickResultLine,
  stepDots,
  type StepDot,
  type StepId,
} from "./steps.ts"

const MODELS: { value: string; label: string }[] = [
  { value: "taiwan_h14_1d", label: "Taiwan H14 1-D" },
  { value: "taiwan_1d", label: "Taiwan 1-D" },
  { value: "swarm_default", label: "Swarm default" },
  { value: "tw_ps_h14", label: "TW-PS-H14 3-D" },
]

const METHODS: { value: string; label: string }[] = [
  { value: "phasenet", label: "PhaseNet" },
  { value: "sta_lta", label: "STA/LTA" },
]

const TERM_MODELS = new Set(["taiwan_h14_1d", "tw_ps_h14"])

const STEPS: { id: StepId; index: number; titleKey: string }[] = [
  { id: "pick", index: 1, titleKey: "inspector.step_pick" },
  { id: "locate", index: 2, titleKey: "inspector.step_locate" },
  { id: "magnitude", index: 3, titleKey: "inspector.step_magnitude" },
]

type Choice = StepId | "closed" | null

export function Inspector({
  event,
  locale,
  locked,
  onEvent,
}: {
  event: EventView
  locale: Locale
  locked: boolean
  onEvent: (cmd: EventCommand) => void
}) {
  const t = (key: string) => translate(locale, key)
  const [model, setModel] = useState("taiwan_h14_1d")
  const [method, setMethod] = useState("phasenet")
  const [stationTerms, setStationTerms] = useState(true)
  const picks = pickKey(event)
  const origin = originKey(event)
  const pending = event.pending
  const [sticky, setSticky] = useState<{
    picks: string
    origin: string
    pending: string | null
    choice: Choice
  }>({ picks, origin, pending, choice: null })
  const jobStarted = pending !== null && pending !== sticky.pending
  let view = sticky
  if (sticky.picks !== picks || sticky.origin !== origin || jobStarted) {
    view = { picks, origin, pending, choice: null }
    setSticky(view)
  } else if (sticky.pending !== pending) {
    view = { ...sticky, pending }
    setSticky(view)
  }

  const dots = stepDots(event)
  const openId =
    view.choice === null
      ? defaultOpenStep(dots)
      : view.choice === "closed"
        ? null
        : view.choice
  const toggle = (id: StepId) => {
    setSticky((current) => ({
      ...current,
      choice: openId === id ? "closed" : id,
    }))
  }
  const originParts = originResultParts(event.origin, t)
  const results: Record<StepId, { line: string; quality: string }> = {
    pick: { line: pickResultLine(event.picks, t), quality: "" },
    locate: originParts,
    magnitude: { line: magnitudeResultLine(event.magnitudes), quality: "" },
  }
  const modelLabel = MODELS.find((item) => item.value === model)?.label ?? model
  const methodLabel = METHODS.find((item) => item.value === method)?.label ?? method
  const termsModel = TERM_MODELS.has(model)
  const pendingJob = pending !== null
  const locateReason = actionReason(event.prerequisites.locate, t)
  const pickReason = actionReason(event.prerequisites.autopick, t)
  const magnitudeReason = actionReason(event.prerequisites.magnitudes, t)

  return (
    <aside
      data-inspector
      data-scroll
      className="flex w-80 min-w-0 shrink-0 flex-col overflow-y-auto border-l bg-panel"
    >
      <div className="flex items-center justify-between gap-2 border-b px-3 py-2">
        <h2 className="text-[12px] font-medium">{t("inspector.title")}</h2>
        <Button
          size="xs"
          variant="outline"
          data-ui="control"
          disabled={locked}
          onClick={() => onEvent({ type: "close_event" })}
        >
          {t("inspector.close")}
        </Button>
      </div>
      {event.message ? (
        <p data-event-message data-ui="label" className="border-b px-3 py-2 text-[12px]">
          {fill(t(event.message.key), event.message.args)}
        </p>
      ) : null}
      {STEPS.map((step) => (
        <Step
          key={step.id}
          id={step.id}
          index={step.index}
          title={t(step.titleKey)}
          result={results[step.id] ?? { line: "", quality: "" }}
          dot={dots[step.id]}
          open={openId === step.id}
          onToggle={() => toggle(step.id)}
        >
          {step.id === "pick" ? (
            <>
              <p
                data-ui="label"
                data-pick-help
                className="text-[12px] break-words text-muted-foreground"
              >
                {t("inspector.pick_help")}
              </p>
              <PickList
                picks={event.picks}
                t={t}
                locked={locked}
                onDelete={(nslc, phase) =>
                  onEvent({ type: "delete_pick", nslc, phase })
                }
              />
              <div className="flex flex-wrap items-center gap-2">
                <span data-ui="label" className="text-[12px] text-muted-foreground">
                  {t("inspector.auto_method")}
                </span>
                <Menu.Root>
                  <Menu.Trigger
                    data-ui="control"
                    data-pick-method={method}
                    disabled={locked}
                    className={buttonVariants({ variant: "outline", size: "xs" })}
                  >
                    {methodLabel}
                  </Menu.Trigger>
                  <Menu.Portal>
                    <Menu.Positioner>
                      <Menu.Popup className="z-50 min-w-36 rounded-lg border bg-popover p-1 text-popover-foreground shadow-md">
                        {METHODS.map((item) => (
                          <Menu.Item
                            key={item.value}
                            className="cursor-default rounded-md px-2 py-1.5 text-sm outline-none data-highlighted:bg-muted"
                            onClick={() => setMethod(item.value)}
                          >
                            {item.label}
                          </Menu.Item>
                        ))}
                      </Menu.Popup>
                    </Menu.Positioner>
                  </Menu.Portal>
                </Menu.Root>
              </div>
              <BlockedButton
                label={t("inspector.run_auto")}
                reason={pickReason}
                disabled={locked || pendingJob || event.prerequisites.autopick !== null}
                primary={dots.pick !== "done"}
                onClick={() => onEvent({ type: "auto_pick", method })}
              />
            </>
          ) : null}
          {step.id === "locate" ? (
            <>
              <div className="flex flex-wrap items-center gap-2">
                <span data-ui="label" className="text-[12px] text-muted-foreground">
                  {t("inspector.model")}
                </span>
                <Menu.Root>
                  <Menu.Trigger
                    data-ui="control"
                    disabled={locked}
                    className={buttonVariants({ variant: "outline", size: "xs" })}
                  >
                    {modelLabel}
                  </Menu.Trigger>
                  <Menu.Portal>
                    <Menu.Positioner>
                      <Menu.Popup className="z-50 min-w-36 rounded-lg border bg-popover p-1 text-popover-foreground shadow-md">
                        {MODELS.map((item) => (
                          <Menu.Item
                            key={item.value}
                            className="cursor-default rounded-md px-2 py-1.5 text-sm outline-none data-highlighted:bg-muted"
                            onClick={() => setModel(item.value)}
                          >
                            {item.label}
                          </Menu.Item>
                        ))}
                      </Menu.Popup>
                    </Menu.Positioner>
                  </Menu.Portal>
                </Menu.Root>
              </div>
              {termsModel ? (
                <label data-ui="control" className="flex items-center gap-2 text-[12px]">
                  <input
                    type="checkbox"
                    data-station-terms
                    className="size-3.5 shrink-0 accent-primary"
                    checked={stationTerms}
                    disabled={locked}
                    onChange={(change) => setStationTerms(change.target.checked)}
                  />
                  {t("inspector.station_terms")}
                </label>
              ) : null}
              {model === "tw_ps_h14" ? (
                <>
                  {event.tables.requested > 0 ? (
                    <p className="text-[12px]">
                      {fill(t("inspector.tables_progress"), {
                        ready: String(event.tables.ready),
                        requested: String(event.tables.requested),
                      })}
                    </p>
                  ) : (
                    <p className="text-[12px] text-muted-foreground">
                      {t("inspector.tables_needed")}
                    </p>
                  )}
                  {event.tables.requested > 0 && event.tables.failed > 0 ? (
                    <p className="text-[12px] text-destructive">
                      {fill(t("inspector.tables_failed"), {
                        failed: String(event.tables.failed),
                      })}
                    </p>
                  ) : null}
                  <Button
                    size="xs"
                    variant="outline"
                    data-ui="control"
                    disabled={
                      locked ||
                      pendingJob ||
                      event.tables.pending + event.tables.building > 0
                    }
                    onClick={() => onEvent({ type: "build_tables3d" })}
                  >
                    {t("inspector.build_tables")}
                  </Button>
                </>
              ) : null}
              <BlockedButton
                label={t("inspector.run_locate")}
                reason={locateReason}
                disabled={locked || pendingJob || event.prerequisites.locate !== null}
                primary={dots.locate !== "done"}
                onClick={() =>
                  onEvent({
                    type: "locate",
                    model,
                    station_terms: termsModel && stationTerms,
                  })
                }
              />
            </>
          ) : null}
          {step.id === "magnitude" ? (
            <BlockedButton
              label={t("inspector.run_magnitude")}
              reason={magnitudeReason}
              disabled={
                locked || pendingJob || event.prerequisites.magnitudes !== null
              }
              primary={dots.magnitude !== "done"}
              onClick={() => onEvent({ type: "compute_magnitudes" })}
            />
          ) : null}
        </Step>
      ))}
      {event.origin ? <OriginResult event={event} t={t} /> : null}
    </aside>
  )
}

function Step({
  id,
  index,
  title,
  result,
  dot,
  open,
  onToggle,
  children,
}: {
  id: StepId
  index: number
  title: string
  result: { line: string; quality: string }
  dot: StepDot
  open: boolean
  onToggle: () => void
  children: ReactNode
}) {
  return (
    <section
      data-step={id}
      data-step-open={open ? "true" : "false"}
      className="border-b border-border"
    >
      <button
        type="button"
        data-step-header={id}
        data-ui="control"
        aria-expanded={open}
        className="flex h-[22px] w-full min-w-0 items-center gap-2 px-3 text-left text-[12px]"
        onClick={onToggle}
      >
        <StepMark state={dot} />
        <span data-ui="label" className="shrink-0 whitespace-nowrap">
          {index} {title}
        </span>
        {open ? null : (
          <span
            data-ui="label"
            data-step-result
            title={
              result.quality === "" ? result.line : `${result.line} · ${result.quality}`
            }
            className="ml-auto flex min-w-0 justify-end font-mono text-muted-foreground tabular-nums"
          >
            <span className="min-w-0 truncate">{result.line}</span>
            {result.quality === "" ? null : (
              <span className="shrink-0">{` · ${result.quality}`}</span>
            )}
          </span>
        )}
      </button>
      {open ? (
        <div className="flex flex-col items-start gap-2 pt-1 pr-3 pb-2 pl-8">
          {children}
        </div>
      ) : null}
    </section>
  )
}

function StepMark({ state }: { state: StepDot }) {
  return (
    <span
      data-step-dot={state}
      className="flex size-3 shrink-0 items-center justify-center"
    >
      {state === "run" ? (
        <Spinner className="text-accent" />
      ) : state === "done" ? (
        <span className="size-3 rounded-full bg-accent" />
      ) : (
        <span className="size-3 rounded-full border border-dim" />
      )}
    </span>
  )
}

function pickKey(event: EventView): string {
  return event.picks
    .map((pick) => `${pick.nslc}\t${pick.phase}\t${pick.time}`)
    .join("\n")
}

function originKey(event: EventView): string {
  const origin = event.origin
  if (!origin) {
    return ""
  }
  return `${origin.time}\t${origin.lat}\t${origin.lon}\t${origin.depth_km}`
}

function OriginResult({
  event,
  t,
}: {
  event: EventView
  t: (key: string) => string
}) {
  const { offsetSeconds } = useTimeZone()
  const origin = event.origin
  if (!origin) {
    return null
  }
  const rows: { label: string; value: string }[] = [
    {
      label: t("inspector.origin_time"),
      value: originTime(origin.time, offsetSeconds),
    },
    {
      label: t("inspector.lat_lon"),
      value: `${quantity(origin.lat, 4, "°N")}  ${quantity(origin.lon, 4, "°E")}`,
    },
    { label: t("inspector.depth"), value: quantity(origin.depth_km, 1, " km") },
    { label: t("inspector.rms"), value: quantity(origin.rms, 3, " s") },
    { label: t("inspector.erh"), value: quantity(origin.erh_km, 2, " km") },
    { label: t("inspector.erz"), value: quantity(origin.erz_km, 2, " km") },
    { label: t("inspector.gap"), value: quantity(origin.gap_deg, 0, "°") },
    { label: t("inspector.dmin"), value: quantity(origin.dmin_km, 1, " km") },
    {
      label: t("inspector.phases"),
      value: `${origin.n_p} P / ${origin.n_s} S`,
    },
    { label: t("inspector.stations"), value: String(origin.n_stations) },
    { label: t("inspector.quality"), value: qualityText(origin) },
    { label: t("inspector.velocity_model"), value: origin.velocity_model },
  ]
  return (
    <div data-results className="flex min-w-0 flex-col font-mono text-[12px]">
      {origin.unreliable ? (
        <p
          data-origin-warning
          className="border-b px-3 py-2 font-sans text-[12px] text-destructive"
        >
          {origin.rms !== null && origin.rms > 3
            ? t("inspector.unreliable_rms")
            : t("inspector.unreliable_errors")}
        </p>
      ) : null}
      <section className="flex min-w-0 flex-col gap-1 border-b px-3 py-2">
        <h3 className="font-sans text-[11px] font-medium text-muted-foreground">
          {t("inspector.origin")}
        </h3>
        <dl
          data-origin
          className="grid min-w-0 grid-cols-[minmax(0,1fr)_minmax(0,max-content)] items-baseline gap-x-2 gap-y-0.5"
        >
          {rows.map((row) => (
            <Fragment key={row.label}>
              <dt className="min-w-0 font-sans text-muted-foreground">{row.label}</dt>
              <dd
                title={row.value}
                className="min-w-0 truncate text-right tabular-nums whitespace-nowrap"
              >
                {row.value}
              </dd>
            </Fragment>
          ))}
        </dl>
      </section>
      {event.magnitudes.length > 0 ? (
        <section className="flex min-w-0 flex-col gap-1 border-b px-3 py-2">
          <h3 className="font-sans text-[11px] font-medium text-muted-foreground">
            {t("inspector.magnitudes")}
          </h3>
          {event.magnitudes.map((mag) => {
            const line = `${mag.mag_type} ${fixed(mag.value, 2)} ± ${fixed(mag.uncertainty, 2)} (n = ${mag.n_used})`
            return (
              <p
                key={line}
                title={line}
                className="truncate tabular-nums whitespace-nowrap"
              >
                {line}
              </p>
            )
          })}
        </section>
      ) : null}
      {origin.arrivals.length > 0 ? (
        <section className="flex min-w-0 flex-col gap-1 px-3 py-2">
          <h3 className="font-sans text-[11px] font-medium text-muted-foreground">
            {t("inspector.arrivals")}
          </h3>
          <div className="min-w-0 overflow-x-auto">
            <table data-arrivals className="w-max min-w-full">
              <thead>
                <tr className="font-sans text-muted-foreground">
                  <th className="px-1 py-0.5 text-left font-medium whitespace-nowrap">
                    {t("inspector.col_station")}
                  </th>
                  <th className="px-1 py-0.5 text-left font-medium whitespace-nowrap">
                    {t("inspector.col_phase")}
                  </th>
                  <th className="px-1 py-0.5 text-right font-medium whitespace-nowrap">
                    {t("inspector.col_time")}
                  </th>
                  <th className="px-1 py-0.5 text-right font-medium whitespace-nowrap">
                    {t("inspector.col_residual")}
                  </th>
                  <th className="px-1 py-0.5 text-right font-medium whitespace-nowrap">
                    {t("inspector.col_weight")}
                  </th>
                </tr>
              </thead>
              <tbody>
                {origin.arrivals.map((arrival, index) => (
                  <tr key={`${arrival.nslc}-${arrival.phase ?? ""}-${index}`}>
                    <td className="px-1 py-0.5 whitespace-nowrap">
                      {stationChannel(arrival.nslc)}
                    </td>
                    <td className="px-1 py-0.5 whitespace-nowrap">
                      {arrival.phase ?? "\u2014"}
                    </td>
                    <td className="px-1 py-0.5 text-right tabular-nums whitespace-nowrap">
                      {arrivalTime(event, arrival.nslc, arrival.phase)}
                    </td>
                    <td className="px-1 py-0.5 text-right tabular-nums whitespace-nowrap">
                      {signed(arrival.residual, 2)}
                    </td>
                    <td className="px-1 py-0.5 text-right tabular-nums whitespace-nowrap">
                      {fixed(arrival.weight, 2)}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </section>
      ) : null}
    </div>
  )
}

function quantity(value: number | null, digits: number, suffix: string): string {
  const text = fixed(value, digits)
  return text === "\u2014" ? text : `${text}${suffix}`
}

function stationChannel(nslc: string): string {
  const parts = nslc.split(".")
  const sta = parts[1]
  const cha = parts[parts.length - 1]
  if (!sta || !cha) {
    return nslc
  }
  return `${sta}.${cha}`
}

function arrivalTime(
  event: EventView,
  nslc: string,
  phase: string | null
): string {
  if (!phase) {
    return "\u2014"
  }
  const pick = event.picks.find(
    (item) => item.nslc === nslc && item.phase === phase
  )
  if (!pick) {
    return "\u2014"
  }
  return formatClock(pick.time, 0)
}

function BlockedButton({
  label,
  reason,
  disabled,
  primary,
  onClick,
}: {
  label: string
  reason: string | null
  disabled: boolean
  primary: boolean
  onClick: () => void
}) {
  const showReason = disabled && reason !== null && reason !== ""
  const button = (
    <Button
      size="xs"
      variant={primary ? "default" : "outline"}
      data-ui="control"
      data-primary={primary ? "" : undefined}
      disabled={disabled}
      title={showReason ? reason : undefined}
      onClick={onClick}
    >
      {label}
    </Button>
  )
  if (!showReason) {
    return button
  }
  return (
    <span
      title={reason}
      className="inline-flex w-full max-w-full flex-col items-start gap-1"
    >
      {button}
      <p
        data-ui="label"
        data-blocked-reason
        className="max-w-full text-[12px] break-words text-muted-foreground"
      >
        {reason}
      </p>
    </span>
  )
}
