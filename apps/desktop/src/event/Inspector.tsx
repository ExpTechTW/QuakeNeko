import { Fragment, useState } from "react"
import { Menu } from "@base-ui/react/menu"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { EventCommand, EventView, MessageView } from "@/engine/client.ts"
import { fill, translate, type Locale } from "@/i18n/index.ts"
import { formatClock } from "@/wave/interact.ts"
import { fixed, originTime, qualityText, signed } from "./format.ts"
import { PickList } from "./PickList.tsx"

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
  const modelLabel = MODELS.find((item) => item.value === model)?.label ?? model
  const methodLabel = METHODS.find((item) => item.value === method)?.label ?? method
  const termsModel = TERM_MODELS.has(model)
  const pending = event.pending !== null
  const running = runningStep(event, locked)
  const busyTitle = locked ? t("event.busy") : undefined

  return (
    <aside
      data-inspector
      className="flex w-80 min-w-0 shrink-0 flex-col gap-3 overflow-y-auto border-l bg-panel p-3"
    >
      <div className="flex items-center justify-between gap-2">
        <h2 className="text-sm font-medium">{t("inspector.title")}</h2>
        <Button
          size="xs"
          variant="outline"
          data-ui="control"
          disabled={locked}
          title={busyTitle}
          onClick={() => onEvent({ type: "close_event" })}
        >
          {t("inspector.close")}
        </Button>
      </div>
      {event.message ? (
        <p data-event-message className="text-sm">
          {fill(t(event.message.key), event.message.args)}
        </p>
      ) : null}
      <div className="flex min-w-0 flex-col gap-1">
        <h3 data-ui="label" className="text-sm font-medium">
          1. {t("inspector.step_pick")}
        </h3>
        <p
          data-ui="label"
          data-pick-help
          className="text-xs break-words text-muted-foreground"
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
      </div>
      <div className="flex min-w-0 flex-col items-start gap-2">
        <h3 data-ui="label" className="text-sm font-medium">
          2. {t("inspector.step_auto")}
        </h3>
        <div className="flex flex-wrap items-center gap-2">
          <span data-ui="label" className="text-xs text-muted-foreground">
            {t("inspector.auto_method")}
          </span>
          <Menu.Root>
            <Menu.Trigger
              data-ui="control"
              data-pick-method={method}
              disabled={locked}
              title={busyTitle}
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
          step="auto"
          label={t("inspector.run_auto")}
          reason={shownReason(t, event.prerequisites.autopick, locked)}
          disabled={locked || pending || event.prerequisites.autopick !== null}
          busy={running === "auto"}
          onClick={() => onEvent({ type: "auto_pick", method })}
        />
      </div>
      <div className="flex min-w-0 flex-col items-start gap-2">
        <h3 data-ui="label" className="text-sm font-medium">
          3. {t("inspector.step_locate")}
        </h3>
        <div className="flex flex-wrap items-center gap-2">
          <span data-ui="label" className="text-xs text-muted-foreground">
            {t("inspector.model")}
          </span>
          <Menu.Root>
            <Menu.Trigger
              data-ui="control"
              disabled={locked}
              title={busyTitle}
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
          <label
            data-ui="control"
            className="flex items-center gap-2 text-xs"
          >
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
              <p className="text-xs">
                {fill(t("inspector.tables_progress"), {
                  ready: String(event.tables.ready),
                  requested: String(event.tables.requested),
                })}
              </p>
            ) : (
              <p className="text-xs text-muted-foreground">
                {t("inspector.tables_needed")}
              </p>
            )}
            {event.tables.requested > 0 && event.tables.failed > 0 ? (
              <p className="text-xs text-destructive">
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
                pending ||
                event.tables.pending + event.tables.building > 0
              }
              title={busyTitle}
              onClick={() => onEvent({ type: "build_tables3d" })}
            >
              {t("inspector.build_tables")}
            </Button>
          </>
        ) : null}
        <BlockedButton
          step="locate"
          label={t("inspector.run_locate")}
          reason={shownReason(t, event.prerequisites.locate, locked)}
          disabled={locked || pending || event.prerequisites.locate !== null}
          busy={running === "locate"}
          onClick={() =>
            onEvent({
              type: "locate",
              model,
              station_terms: termsModel && stationTerms,
            })
          }
        />
      </div>
      <div className="flex min-w-0 flex-col items-start gap-2">
        <h3 data-ui="label" className="text-sm font-medium">
          4. {t("inspector.step_magnitude")}
        </h3>
        <BlockedButton
          step="magnitude"
          label={t("inspector.run_magnitude")}
          reason={shownReason(t, event.prerequisites.magnitudes, locked)}
          disabled={
            locked || pending || event.prerequisites.magnitudes !== null
          }
          busy={running === "magnitude"}
          onClick={() => onEvent({ type: "compute_magnitudes" })}
        />
      </div>
      {event.origin ? <OriginResult event={event} t={t} /> : null}
    </aside>
  )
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
    <div className="flex min-w-0 flex-col gap-2">
      {origin.unreliable ? (
        <p data-origin-warning className="text-sm text-destructive">
          {origin.rms !== null && origin.rms > 3
            ? t("inspector.unreliable_rms")
            : t("inspector.unreliable_errors")}
        </p>
      ) : null}
      <h3 className="text-sm font-medium">{t("inspector.origin")}</h3>
      <dl
        data-origin
        className="grid min-w-0 grid-cols-[minmax(0,1fr)_minmax(0,max-content)] items-baseline gap-x-2 gap-y-1 text-xs"
      >
        {rows.map((row) => (
          <Fragment key={row.label}>
            <dt className="text-muted-foreground">{row.label}</dt>
            <dd
              title={row.value}
              className="min-w-0 truncate text-right font-mono tabular-nums whitespace-nowrap"
            >
              {row.value}
            </dd>
          </Fragment>
        ))}
      </dl>
      {event.magnitudes.length > 0 ? (
        <div className="flex min-w-0 flex-col gap-1">
          <h3 className="text-sm font-medium">{t("inspector.magnitudes")}</h3>
          {event.magnitudes.map((mag) => {
            const line = `${mag.mag_type} ${fixed(mag.value, 2)} ± ${fixed(mag.uncertainty, 2)} (n = ${mag.n_used})`
            return (
              <p
                key={line}
                title={line}
                className="truncate font-mono text-xs tabular-nums whitespace-nowrap"
              >
                {line}
              </p>
            )
          })}
        </div>
      ) : null}
      {origin.arrivals.length > 0 ? (
        <div className="flex min-w-0 flex-col gap-1">
          <h3 className="text-sm font-medium">{t("inspector.arrivals")}</h3>
          <div className="min-w-0 overflow-x-auto">
            <table data-arrivals className="w-max min-w-full text-xs">
              <thead>
                <tr className="text-muted-foreground">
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
                    <td className="px-1 py-0.5 text-right font-mono tabular-nums whitespace-nowrap">
                      {arrivalTime(event, arrival.nslc, arrival.phase)}
                    </td>
                    <td className="px-1 py-0.5 text-right font-mono tabular-nums whitespace-nowrap">
                      {signed(arrival.residual, 2)}
                    </td>
                    <td className="px-1 py-0.5 text-right font-mono tabular-nums whitespace-nowrap">
                      {fixed(arrival.weight, 2)}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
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

function reasonText(
  t: (key: string) => string,
  message: MessageView | null
): string | null {
  if (!message) {
    return null
  }
  return fill(t(message.key), message.args)
}

function shownReason(
  t: (key: string) => string,
  message: MessageView | null,
  locked: boolean
): string | null {
  const text = reasonText(t, message)
  if (locked) {
    return text ?? t("event.busy")
  }
  return text
}

/** Which step button shows the spinner. The stage string comes from the engine. */
function runningStep(
  event: EventView,
  locked: boolean
): "auto" | "locate" | "magnitude" | null {
  if (!locked) {
    return null
  }
  const stage = event.progress?.stage ?? event.pending
  if (stage === "locating") {
    return "locate"
  }
  if (stage === "magnitudes") {
    return "magnitude"
  }
  if (
    stage === "loading" ||
    stage === "model" ||
    stage === "picking" ||
    stage === "associating"
  ) {
    return "auto"
  }
  return null
}

function BlockedButton({
  step,
  label,
  reason,
  disabled,
  busy = false,
  onClick,
}: {
  step: string
  label: string
  reason: string | null
  disabled: boolean
  busy?: boolean
  onClick: () => void
}) {
  const showReason = disabled && reason !== null && reason !== ""
  const button = (
    <Button
      size="xs"
      variant="outline"
      data-ui="control"
      data-step={step}
      disabled={disabled}
      title={showReason ? reason : undefined}
      className={busy ? "disabled:opacity-100" : undefined}
      onClick={onClick}
    >
      {busy ? <Spinner /> : null}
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
        className="max-w-full text-xs break-words text-muted-foreground"
      >
        {reason}
      </p>
    </span>
  )
}
